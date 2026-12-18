//! tdeeeg-shm：tdeeeg 双进程模式（UI 进程 <-> core / decoder worker）的共享内存数据面。
//!
//! 字节契约来源：docs/multiprocess/03-shared-memory.md 的 §4-§8（以该文档为准）。本 crate 负责：
//!
//! - 128 字节、64 对齐的 header（§5）：magic / ABI / region 描述 / produced / acked / pid；
//! - 三槽帧环（§6）：生产者写、消费者读最新帧，允许丢帧、无 ack、无背压；
//! - 可选的定长槽位池 region（§7）：当前不启用，这里只做 header 与边界校验。
//!
//! 跨进程 / 跨线程唯一允许的同步手段是 header 与槽内的原子字段（produced / acked / 每槽 seq）；
//! 段内不放 std::sync::Mutex 之类的进程内原语（§9.1 明确排除）。
//!
//! 与 §5 的一处实现差异（ABI 不变）：本 crate 的 create / open 不接收 pid。
//! producer_pid 由 Publisher::new 用 CAS 从 0 绑定，consumer_pid 由 Consumer::new 同样绑定；
//! 规则与 §5「producer_pid = 0 表示未绑定，attach 时 CAS 绑定」一致，只是绑定点从建段挪到 attach。
//!
//! 槽位池（§7）的 alloc / ack 尚未实现；本 crate 只提供 arena_slots / arena_slot_bytes 与 header 边界校验。

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use memmap2::MmapMut;

/// header ABI 版本。任何字段位移 / 宽度 / 语义变化都必须 +1（契约 §5）。
pub const ABI_VERSION: u32 = 1;

/// header 固定 128 字节（§5）。
const HEADER_BYTES: usize = 128;
/// magic：8 字节字段 = 7 字节 ASCII "TDEGSHM" + 1 字节 NUL 填充，按字节比较，不做字符串解码（§5）。
const MAGIC: &[u8; 8] = b"TDEGSHM\0";
/// region_count 固定 2：0 = 帧环，1 = 槽位池（§4.2）。
const REGION_COUNT: u32 = 2;
/// 帧环槽数固定 3（§6.1）。
const FRAME_SLOTS: u32 = 3;
/// 槽头字节数：offset 0 是 AtomicU64 seq，8..16 保留，16 起才是数据（§6、§7）。
const SLOT_HEADER_BYTES: u64 = 16;
/// 单帧像素字节上限 11 MB（约 1600x1600 RGBA8，与 MAX_DIM = 1600 对齐，§11.1）。
const MAX_FRAME_PIXEL_BYTES: u32 = 11 * 1024 * 1024;
/// 段总长上限 128 MB（§11.1）。
const MAX_TOTAL_BYTES: u64 = 128 * 1024 * 1024;
/// 槽位池单槽总大小（含 16 字节槽头）上限 1 MB（§11.1）。
const MAX_ARENA_SLOT_BYTES: u64 = 1024 * 1024;
/// 槽位池槽数范围 16..=32（§11.1）。
const ARENA_SLOTS_MIN: u32 = 16;
const ARENA_SLOTS_MAX: u32 = 32;
/// produced 低 2 位存 slot（§5）。
const SLOT_MASK: u64 = 0b11;

// header 偏移（§5 表）。全部是段内绝对偏移、小端；除原子字段与 pid 外只由建段方写一次。
const OFF_MAGIC: usize = 0;
const OFF_ABI_VERSION: usize = 8;
const OFF_HEADER_BYTES: usize = 12;
const OFF_TOTAL_BYTES: usize = 16;
const OFF_EPOCH: usize = 24;
const OFF_REGION_COUNT: usize = 28;
const OFF_FRAME_OFFSET: usize = 32;
const OFF_FRAME_BYTES: usize = 40;
const OFF_FRAME_SLOTS: usize = 48;
const OFF_FRAME_PIXEL_BYTES: usize = 52;
const OFF_FRAME_SLOT_STRIDE: usize = 56;
const OFF_ARENA_OFFSET: usize = 64;
const OFF_ARENA_BYTES: usize = 72;
const OFF_ARENA_SLOTS: usize = 80;
const OFF_ARENA_SLOT_BYTES: usize = 84;
/// produced（AtomicU64）：低 2 位 = slot，高位 = frame_seq（从 1 起，§6.6）。
const OFF_PRODUCED: usize = 88;
// acked（AtomicU64，offset 96）作为槽位池 ack 水位线（§7.2），建段时为 0。
const OFF_PRODUCER_PID: usize = 112;
const OFF_CONSUMER_PID: usize = 116;

/// 字节容量按 64 对齐（§5：帧槽起点、arena 起点、slot_stride 都要求 64 对齐）。
const fn align64(value: u64) -> u64 {
    (value + 63) & !63
}

fn put_u32(buf: &mut [u8], offset: usize, value: u32) {
    buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(buf: &mut [u8], offset: usize, value: u64) {
    buf[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn get_u32(buf: &[u8], offset: usize) -> u32 {
    let mut bytes = [0u8; 4];
    bytes.copy_from_slice(&buf[offset..offset + 4]);
    u32::from_le_bytes(bytes)
}

fn get_u64(buf: &[u8], offset: usize) -> u64 {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&buf[offset..offset + 8]);
    u64::from_le_bytes(bytes)
}

/// 段布局：建段时算出、open 时从 header 解析后缓存。
///
/// 只缓存读代码真正用到的定长字段（帧环 + 池容量）；arena_offset / arena_bytes 等
/// 只在校验时用到，不缓存，避免留下没人读的字段。
#[derive(Debug, Clone, Copy)]
struct Layout {
    total_bytes: u64,
    epoch: u32,
    frame_offset: u64,
    frame_slots: u32,
    frame_pixel_bytes: u32,
    frame_slot_stride: u64,
    arena_slots: u32,
    arena_slot_bytes: u32,
}

impl Layout {
    /// 由建段参数算出布局并做 §11.1 的配额校验。
    fn for_config(cfg: SegmentConfig, epoch: u32) -> Result<Self, ShmError> {
        if cfg.frame_pixel_bytes == 0 {
            return Err(ShmError::BadLayout(
                "frame_pixel_bytes 必须大于 0".to_string(),
            ));
        }
        if cfg.frame_pixel_bytes > MAX_FRAME_PIXEL_BYTES {
            return Err(ShmError::BadLayout(format!(
                "frame_pixel_bytes = {} 超过 {} 字节配额（§11.1）",
                cfg.frame_pixel_bytes, MAX_FRAME_PIXEL_BYTES
            )));
        }
        let frame_pixel_bytes = cfg.frame_pixel_bytes;
        let frame_slot_stride = align64(SLOT_HEADER_BYTES + u64::from(frame_pixel_bytes));
        // header 128 字节本身就是 64 对齐，帧环紧接其后（§4.2：两个 region 同一段、映射一次）。
        let frame_offset = HEADER_BYTES as u64;
        let frame_bytes = frame_slot_stride * u64::from(FRAME_SLOTS);
        let frame_end = frame_offset + frame_bytes;

        let (arena_offset, arena_bytes, arena_slots, arena_slot_bytes) = if cfg.arena_slots == 0 {
            if cfg.arena_slot_bytes != 0 {
                return Err(ShmError::BadLayout(format!(
                    "arena_slots = 0（不启用槽位池）时 arena_slot_bytes 必须为 0，实际为 {}",
                    cfg.arena_slot_bytes
                )));
            }
            // §4.2：槽位池未启用时 arena_offset = arena_bytes = 0。
            (0, 0, 0, 0)
        } else {
            if !(ARENA_SLOTS_MIN..=ARENA_SLOTS_MAX).contains(&cfg.arena_slots) {
                return Err(ShmError::BadLayout(format!(
                    "arena_slots = {}，必须在 {}..={} 之间（§11.1）",
                    cfg.arena_slots, ARENA_SLOTS_MIN, ARENA_SLOTS_MAX
                )));
            }
            let slot_bytes = u64::from(cfg.arena_slot_bytes);
            if slot_bytes <= SLOT_HEADER_BYTES {
                return Err(ShmError::BadLayout(format!(
                    "arena_slot_bytes = {}，必须大于 {} 字节槽头",
                    cfg.arena_slot_bytes, SLOT_HEADER_BYTES
                )));
            }
            if slot_bytes > MAX_ARENA_SLOT_BYTES {
                return Err(ShmError::BadLayout(format!(
                    "arena_slot_bytes = {} 超过 {} 字节配额（§11.1）",
                    cfg.arena_slot_bytes, MAX_ARENA_SLOT_BYTES
                )));
            }
            if slot_bytes % 64 != 0 {
                return Err(ShmError::BadLayout(format!(
                    "arena_slot_bytes = {} 未 64 对齐（§5）",
                    cfg.arena_slot_bytes
                )));
            }
            let offset = align64(frame_end);
            let bytes = u64::from(cfg.arena_slots) * slot_bytes;
            (offset, bytes, cfg.arena_slots, cfg.arena_slot_bytes)
        };

        let total_bytes = if arena_bytes == 0 {
            frame_end
        } else {
            arena_offset + arena_bytes
        };
        if total_bytes > MAX_TOTAL_BYTES {
            return Err(ShmError::BadLayout(format!(
                "段总长 {total_bytes} 超过 {MAX_TOTAL_BYTES} 字节配额（§11.1）"
            )));
        }

        Ok(Layout {
            total_bytes,
            epoch,
            frame_offset,
            frame_slots: FRAME_SLOTS,
            frame_pixel_bytes,
            frame_slot_stride,
            arena_slots,
            arena_slot_bytes,
        })
    }

    /// 把布局编成 128 字节 header（§5）。保留区与原子字段保持 0。
    fn to_header_bytes(&self) -> [u8; HEADER_BYTES] {
        let mut header = [0u8; HEADER_BYTES];
        header[OFF_MAGIC..OFF_MAGIC + 8].copy_from_slice(MAGIC);
        put_u32(&mut header, OFF_ABI_VERSION, ABI_VERSION);
        put_u32(&mut header, OFF_HEADER_BYTES, HEADER_BYTES as u32);
        put_u64(&mut header, OFF_TOTAL_BYTES, self.total_bytes);
        put_u32(&mut header, OFF_EPOCH, self.epoch);
        put_u32(&mut header, OFF_REGION_COUNT, REGION_COUNT);
        put_u64(&mut header, OFF_FRAME_OFFSET, self.frame_offset);
        let frame_bytes = self.frame_slot_stride * u64::from(self.frame_slots);
        put_u64(&mut header, OFF_FRAME_BYTES, frame_bytes);
        put_u32(&mut header, OFF_FRAME_SLOTS, self.frame_slots);
        put_u32(&mut header, OFF_FRAME_PIXEL_BYTES, self.frame_pixel_bytes);
        put_u64(&mut header, OFF_FRAME_SLOT_STRIDE, self.frame_slot_stride);
        let (arena_offset, arena_bytes) = if self.arena_slots == 0 {
            (0, 0)
        } else {
            (
                align64(self.frame_offset + frame_bytes),
                u64::from(self.arena_slots) * u64::from(self.arena_slot_bytes),
            )
        };
        put_u64(&mut header, OFF_ARENA_OFFSET, arena_offset);
        put_u64(&mut header, OFF_ARENA_BYTES, arena_bytes);
        put_u32(&mut header, OFF_ARENA_SLOTS, self.arena_slots);
        put_u32(&mut header, OFF_ARENA_SLOT_BYTES, self.arena_slot_bytes);
        // 88..96 produced / 96..104 acked 由原子写，建段时为 0（§5、§6.6）；
        // 104..112、120..128 保留必须为 0；112 producer_pid = 0 表示未绑定；
        // 116 consumer_pid 同样由 0 起步（绑定点见 crate 文档）。
        header
    }

    /// 按 §8.1 校验 header 与 region 边界。所有越界 / 不自洽都返回错误，不 panic。
    fn parse(map: &[u8]) -> Result<Self, ShmError> {
        if map.len() < HEADER_BYTES {
            return Err(ShmError::BadHeader(format!(
                "段文件只有 {} 字节，放不下 {HEADER_BYTES} 字节 header",
                map.len()
            )));
        }
        if &map[OFF_MAGIC..OFF_MAGIC + 8] != &MAGIC[..] {
            return Err(ShmError::BadMagic);
        }
        let abi_version = get_u32(map, OFF_ABI_VERSION);
        if abi_version != ABI_VERSION {
            return Err(ShmError::BadAbi(abi_version));
        }
        let header_bytes = get_u32(map, OFF_HEADER_BYTES);
        if header_bytes as usize != HEADER_BYTES {
            return Err(ShmError::BadHeader(format!(
                "header_bytes = {header_bytes}，必须精确等于 {HEADER_BYTES}（§5：不接受更大的 header）"
            )));
        }
        let total_bytes = get_u64(map, OFF_TOTAL_BYTES);
        if total_bytes != map.len() as u64 {
            return Err(ShmError::BadHeader(format!(
                "total_bytes = {total_bytes} 与文件 / 映射长度 {} 不一致",
                map.len()
            )));
        }
        let epoch = get_u32(map, OFF_EPOCH);
        let region_count = get_u32(map, OFF_REGION_COUNT);
        if region_count != REGION_COUNT {
            return Err(ShmError::BadHeader(format!(
                "region_count = {region_count}，必须为 {REGION_COUNT}（帧环 + 槽位池）"
            )));
        }

        let frame_offset = get_u64(map, OFF_FRAME_OFFSET);
        let frame_bytes = get_u64(map, OFF_FRAME_BYTES);
        let frame_slots = get_u32(map, OFF_FRAME_SLOTS);
        let frame_pixel_bytes = get_u32(map, OFF_FRAME_PIXEL_BYTES);
        let frame_slot_stride = get_u64(map, OFF_FRAME_SLOT_STRIDE);
        let arena_offset = get_u64(map, OFF_ARENA_OFFSET);
        let arena_bytes = get_u64(map, OFF_ARENA_BYTES);
        let arena_slots = get_u32(map, OFF_ARENA_SLOTS);
        let arena_slot_bytes = get_u32(map, OFF_ARENA_SLOT_BYTES);

        if frame_slots != FRAME_SLOTS {
            return Err(ShmError::BadLayout(format!(
                "frame_slots = {frame_slots}，ABI 1 固定 {FRAME_SLOTS}（§6.1）"
            )));
        }
        if frame_pixel_bytes == 0 {
            return Err(ShmError::BadLayout(
                "frame_pixel_bytes = 0，帧槽没有像素空间".to_string(),
            ));
        }
        let expected_stride = align64(SLOT_HEADER_BYTES + u64::from(frame_pixel_bytes));
        if frame_slot_stride != expected_stride {
            return Err(ShmError::BadLayout(format!(
                "frame_slot_stride = {frame_slot_stride}，必须等于 align64(16 + {frame_pixel_bytes}) = {expected_stride}"
            )));
        }
        if frame_offset % 64 != 0 {
            return Err(ShmError::BadLayout(format!(
                "frame_offset = {frame_offset} 未 64 对齐（§5）"
            )));
        }
        if frame_offset < HEADER_BYTES as u64 {
            return Err(ShmError::BadLayout(format!(
                "frame_offset = {frame_offset} 落在 {HEADER_BYTES} 字节 header 之内"
            )));
        }
        let expected_frame_bytes = expected_stride * u64::from(FRAME_SLOTS);
        if frame_bytes != expected_frame_bytes {
            return Err(ShmError::BadLayout(format!(
                "frame_bytes = {frame_bytes}，必须等于 frame_slots * frame_slot_stride = {expected_frame_bytes}"
            )));
        }
        let frame_end = frame_offset.checked_add(frame_bytes).ok_or_else(|| {
            ShmError::BadLayout("frame_offset + frame_bytes 溢出 u64".to_string())
        })?;
        if frame_end > total_bytes {
            return Err(ShmError::BadLayout(format!(
                "帧环 [{frame_offset}, {frame_end}) 越出段长 {total_bytes}（§8.1）"
            )));
        }

        if arena_slots == 0 {
            if arena_offset != 0 || arena_bytes != 0 {
                return Err(ShmError::BadLayout(format!(
                    "arena_slots = 0（未启用）时 arena_offset / arena_bytes 必须为 0，实际 {arena_offset} / {arena_bytes}（§4.2）"
                )));
            }
        } else {
            if !(ARENA_SLOTS_MIN..=ARENA_SLOTS_MAX).contains(&arena_slots) {
                return Err(ShmError::BadLayout(format!(
                    "arena_slots = {arena_slots}，必须在 {ARENA_SLOTS_MIN}..={ARENA_SLOTS_MAX} 之间（§11.1）"
                )));
            }
            let slot_bytes = u64::from(arena_slot_bytes);
            if slot_bytes <= SLOT_HEADER_BYTES {
                return Err(ShmError::BadLayout(format!(
                    "arena_slot_bytes = {arena_slot_bytes}，必须大于 {SLOT_HEADER_BYTES} 字节槽头"
                )));
            }
            if slot_bytes > MAX_ARENA_SLOT_BYTES {
                return Err(ShmError::BadLayout(format!(
                    "arena_slot_bytes = {arena_slot_bytes} 超过 {MAX_ARENA_SLOT_BYTES} 字节配额（§11.1）"
                )));
            }
            if slot_bytes % 64 != 0 {
                return Err(ShmError::BadLayout(format!(
                    "arena_slot_bytes = {arena_slot_bytes} 未 64 对齐（§5）"
                )));
            }
            let expected_arena_bytes = u64::from(arena_slots) * slot_bytes;
            if arena_bytes != expected_arena_bytes {
                return Err(ShmError::BadLayout(format!(
                    "arena_bytes = {arena_bytes}，必须等于 arena_slots * arena_slot_bytes = {expected_arena_bytes}"
                )));
            }
            if arena_offset % 64 != 0 {
                return Err(ShmError::BadLayout(format!(
                    "arena_offset = {arena_offset} 未 64 对齐（§5）"
                )));
            }
            if arena_offset < frame_end {
                return Err(ShmError::BadLayout(format!(
                    "arena_offset = {arena_offset} 与帧环 [{frame_offset}, {frame_end}) 重叠"
                )));
            }
            let arena_end = arena_offset.checked_add(arena_bytes).ok_or_else(|| {
                ShmError::BadLayout("arena_offset + arena_bytes 溢出 u64".to_string())
            })?;
            if arena_end > total_bytes {
                return Err(ShmError::BadLayout(format!(
                    "槽位池 [{arena_offset}, {arena_end}) 越出段长 {total_bytes}（§8.1）"
                )));
            }
        }

        Ok(Layout {
            total_bytes,
            epoch,
            frame_offset,
            frame_slots,
            frame_pixel_bytes,
            frame_slot_stride,
            arena_slots,
            arena_slot_bytes,
        })
    }
}

/// 建段参数。arena_slots == 0 表示不启用槽位池（此时 arena_slot_bytes 必须为 0）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentConfig {
    /// 每帧像素字节数（不含 16 字节槽头）；首期形如 width * height * 4。
    pub frame_pixel_bytes: u32,
    /// 槽位池槽数：0 = 不启用，否则 16..=32（§11.1）。
    pub arena_slots: u32,
    /// 槽位池单槽总大小（含 16 字节槽头），64 对齐且 <= 1 MB（§11.1）。
    pub arena_slot_bytes: u32,
}

/// 数据面的错误。open() 校验失败一律返回错误，绝不 panic（§8.1、§11.3）。
#[derive(Debug)]
pub enum ShmError {
    /// 文件系统 / mmap 失败。
    Io(std::io::Error),
    /// magic 不是 TDEGSHM。
    BadMagic,
    /// abi_version 不是本 crate 支持的版本（参数是段里读到的值）。
    BadAbi(u32),
    /// header 自身不自洽（header_bytes / total_bytes / region_count）。
    BadHeader(String),
    /// region 布局越界或违反对齐 / 容量规则。
    BadLayout(String),
    /// 段 epoch 与调用方持有的 epoch 不一致（旧段，§8.3）。expected = 调用方期望值，actual = 段里读到的值。
    EpochMismatch { expected: u32, actual: u32 },
    /// header 里绑定的 pid 与调用方不一致（§5、§8.1 生产者自检）。expected = 调用方期望的绑定，actual = 段里的值。
    PidMismatch { expected: u32, actual: u32 },
}

impl fmt::Display for ShmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShmError::Io(err) => write!(f, "共享内存段 I/O 失败: {err}"),
            ShmError::BadMagic => write!(f, "共享内存段 magic 不是 TDEGSHM"),
            ShmError::BadAbi(version) => write!(
                f,
                "共享内存段 ABI 版本 {version} 不受支持（本 crate 只认 {ABI_VERSION}）"
            ),
            ShmError::BadHeader(reason) => write!(f, "共享内存段 header 不自洽: {reason}"),
            ShmError::BadLayout(reason) => write!(f, "共享内存段布局非法: {reason}"),
            ShmError::EpochMismatch { expected, actual } => {
                write!(f, "段 epoch 不匹配: expected {expected}, actual {actual}")
            }
            ShmError::PidMismatch { expected, actual } => {
                write!(f, "段 pid 绑定不匹配: expected {expected}, actual {actual}")
            }
        }
    }
}

impl std::error::Error for ShmError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ShmError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for ShmError {
    fn from(err: std::io::Error) -> Self {
        ShmError::Io(err)
    }
}

/// 一个已映射的段文件。持有 File（句柄与文件权限）与 MmapMut（全部字节）。
///
/// 生产者与消费者各自持有一份映射（同一文件、同一 page cache），这就是 §4 的 attach 语义；
/// 同进程内用 create + open 两次映射即可模拟两进程，测试也这样做。
///
/// 生命周期（§4.4）：create() 建出来的段是**创建者**，Drop 时先 unmap 再删段文件；
/// open() 只是 attach，Drop 时只 unmap、绝不删段（删除只由创建者负责）。
#[derive(Debug)]
pub struct Segment {
    // 只为持有句柄 / 文件生命周期；读写都走 mmap，不直接读 _file。
    _file: File,
    // ManuallyDrop：Drop::drop 跑在字段自动释放之前，普通 MmapMut 字段没法保证「先 unmap 再删文件」；
    // Drop 里 take() 之后映射当场释放，而字段本身不会再被自动 drop（无双重释放）。
    mmap: ManuallyDrop<MmapMut>,
    layout: Layout,
    // 段文件的所有权：create() = true（Drop 删文件），open() = false（只 attach，不删）。
    owner: bool,
    // 段文件路径：Drop 删文件与诊断（path()）用。
    path: PathBuf,
}

impl Segment {
    /// 以 create_new（O_CREAT | O_EXCL）建段并写 header（§4.2）。
    ///
    /// 目录由调用方负责（<data_dir>/ipc/，0700）。Unix 上文件权限收紧到 0600；
    /// Windows 无 chmod 语义，靠数据目录 ACL（§9）。配置越界在碰文件系统之前就拒绝，
    /// 不会留下 0 字节或半成品段文件。
    pub fn create(path: &Path, cfg: SegmentConfig, epoch: u32) -> Result<Self, ShmError> {
        let layout = Layout::for_config(cfg, epoch)?;
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)?;
        set_private_permissions(&file)?;
        file.set_len(layout.total_bytes)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&layout.to_header_bytes())?;
        // SAFETY: 段文件由 create_new 独占创建，建段期间本进程是唯一写入者；
        // set_len 之后文件长度固定为 total_bytes，映射长度与之相等。
        let mmap = unsafe { MmapMut::map_mut(&file)? };
        ensure_atomic_alignment(mmap.as_ptr())?;
        // 建段与 attach 走同一套 §8.1 校验：写坏的 header 应当在这里就暴露。
        let layout = Layout::parse(&mmap)?;
        Ok(Segment {
            _file: file,
            mmap: ManuallyDrop::new(mmap),
            layout,
            owner: true,
            path: path.to_path_buf(),
        })
    }

    /// attach 一个已存在的段（§4.4）。以读写方式打开：生产者要写帧，消费者只读。
    ///
    /// 会按 §8.1 校验 magic / ABI / header_bytes / total_bytes / region 边界与对齐，
    /// 任何一项不符都返回错误，不 panic、不 attach 半截。
    pub fn open(path: &Path) -> Result<Self, ShmError> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < HEADER_BYTES as u64 {
            return Err(ShmError::BadHeader(format!(
                "段文件长度 {file_len} 字节，放不下 {HEADER_BYTES} 字节 header"
            )));
        }
        if file_len > MAX_TOTAL_BYTES {
            return Err(ShmError::BadHeader(format!(
                "段文件长度 {file_len} 超过 {MAX_TOTAL_BYTES} 字节配额（§11.1）"
            )));
        }
        // SAFETY: attach 方只读写本段按契约校验过的 region，不修改文件长度。
        let mmap = unsafe { MmapMut::map_mut(&file)? };
        if mmap.len() as u64 != file_len {
            return Err(ShmError::BadHeader(format!(
                "映射长度 {} 与文件长度 {file_len} 不一致",
                mmap.len()
            )));
        }
        ensure_atomic_alignment(mmap.as_ptr())?;
        let layout = Layout::parse(&mmap)?;
        Ok(Segment {
            _file: file,
            mmap: ManuallyDrop::new(mmap),
            layout,
            // attach 方不是创建者：Drop 只 unmap，段文件的删除留给创建者 / 下次启动清理（§4.4）。
            owner: false,
            path: path.to_path_buf(),
        })
    }

    /// 段文件路径（create / open 的入参原样保存；SHM_ANNEX 下发与诊断用）。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 尽力删除段文件：失败静默忽略，不 panic、不阻断调用方（§4.4）。
    ///
    /// Windows 上段仍被任何进程映射时 DeleteFile 会失败（ERROR_USER_MAPPED_FILE），
    /// 这属于预期：保留给下次启动的孤儿清理，绝不为了删文件去杀进程。
    pub fn remove_file_best_effort(path: &Path) {
        let _ = std::fs::remove_file(path);
    }

    /// 段代号（§8.2）。
    pub fn epoch(&self) -> u32 {
        self.layout.epoch
    }

    /// 每槽像素字节数（不含 16 字节槽头）。
    pub fn frame_pixel_bytes(&self) -> u32 {
        self.layout.frame_pixel_bytes
    }

    /// 映射视图。ManuallyDrop 只在 Drop 里 take()，运行期恒有效。
    fn mapping(&self) -> &MmapMut {
        &self.mmap
    }

    /// header 原始字节（固定 128 字节，§5）。消费方只读；原子字段请通过 Publisher / Consumer 访问。
    pub fn header(&self) -> &[u8] {
        &self.mapping()[..HEADER_BYTES]
    }

    /// 槽位池槽数，0 = 未启用（§7）。
    // TODO(§7.2 / §7.3): 槽位池的 alloc / ack 尚未实现——生产者按
    //   allocated - acked < arena_slots 选槽（slot = allocated % arena_slots）、
    //   槽内 seq 写奇 / 偶防半写、消费者用完 acked.store(seq, Release)。
    //   当前壁纸帧只走三槽帧环（§7.5），这里只提供容量与边界信息，不留 panic 占位。
    pub fn arena_slots(&self) -> u32 {
        self.layout.arena_slots
    }

    /// 槽位池单槽总大小（含 16 字节槽头），未启用为 0（§7.1）。
    pub fn arena_slot_bytes(&self) -> u32 {
        self.layout.arena_slot_bytes
    }

    /// header 内某个 8 字节对齐位置上的 AtomicU64（produced / 槽内 seq）。
    fn atomic_u64_at(&self, offset: u64) -> &AtomicU64 {
        debug_assert_eq!(offset % 8, 0, "AtomicU64 必须 8 字节对齐");
        // SAFETY: offset 只来自已校验的 header 字段（produced = 88）或
        // frame_offset + slot * frame_slot_stride（frame_offset 与 stride 都 64 对齐）；
        // §8.1 的边界校验保证它们落在 [0, total_bytes) 内，映射长度即 total_bytes，
        // 映射基址按页对齐（另有 ensure_atomic_alignment 显式确认）→ 地址 8 字节对齐，
        // 未对齐原子访问是 UB。§5 约定这些位置只做原子访问，不与普通读写别名。
        unsafe { &*(self.mapping().as_ptr().add(offset as usize) as *const AtomicU64) }
    }

    /// header 内某个 4 字节对齐位置上的 AtomicU32（producer_pid / consumer_pid）。
    fn atomic_u32_at(&self, offset: u64) -> &AtomicU32 {
        debug_assert_eq!(offset % 4, 0, "AtomicU32 必须 4 字节对齐");
        // SAFETY: 同 atomic_u64_at：offset 是 header 里的定长字段（112 / 116），
        // 落在 [0, 128) ⊂ [0, total_bytes) 内且 4 字节对齐；这两个字段只做原子访问。
        unsafe { &*(self.mapping().as_ptr().add(offset as usize) as *const AtomicU32) }
    }

    /// produced（§5）：低 2 位 slot，高位 frame_seq。
    fn produced(&self) -> &AtomicU64 {
        self.atomic_u64_at(OFF_PRODUCED as u64)
    }
}

impl Drop for Segment {
    fn drop(&mut self) {
        // §4.4：必须先把映射交还系统（unmap），再 unlink / DeleteFile——Windows 上文件仍被映射时
        // DeleteFile 会失败（ERROR_USER_MAPPED_FILE）。Drop::drop 跑在字段自动释放之前，所以这里
        // 显式 take 出 MmapMut：语句结束即 unmap，字段是 ManuallyDrop 不会再被二次释放。
        // SAFETY: take 只在 Drop 中执行一次；执行后本对象进入销毁流程，不会再被任何方法访问。
        let mmap = unsafe { ManuallyDrop::take(&mut self.mmap) };
        drop(mmap);
        if self.owner {
            // 删除失败（Windows 上还有别的进程 / 映射持有该段）不 panic，留给下次启动清理（§4.4）。
            Self::remove_file_best_effort(&self.path);
        }
    }
}

/// 帧生产者（严格单生产者，§6）。按 §6.2 的序写槽，像素写完才 Release 发布 produced。
///
/// 与 Segment 的生命周期绑定：Publisher 存活期间 Segment 必须比它活得久。
pub struct Publisher<'a> {
    seg: &'a Segment,
    producer_pid: u32,
    epoch: u32,
    frame_offset: u64,
    frame_slot_stride: u64,
    frame_slots: u32,
    frame_pixel_bytes: u32,
}

impl<'a> Publisher<'a> {
    /// 绑定 producer_pid 并准备写帧。
    ///
    /// §5：producer_pid = 0 表示未绑定，attach 时 CAS 绑定。绑定失败（已被别的 pid 占用）
    /// 不在这里报错（签名不返回 Result），由 publish 的 §8.1 自检返回 PidMismatch。
    pub fn new(seg: &'a Segment, producer_pid: u32) -> Self {
        let _ = seg.atomic_u32_at(OFF_PRODUCER_PID as u64).compare_exchange(
            0,
            producer_pid,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        let layout = seg.layout;
        Self {
            seg,
            producer_pid,
            epoch: layout.epoch,
            frame_offset: layout.frame_offset,
            frame_slot_stride: layout.frame_slot_stride,
            frame_slots: layout.frame_slots,
            frame_pixel_bytes: layout.frame_pixel_bytes,
        }
    }

    /// 本生产者绑定时的段 epoch（§8.2）。
    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    /// 写一帧并发布，返回 frame_seq（从 1 起，§6.6）。
    ///
    /// 序：seq 加 1 变奇数（Release）→ 写像素 → seq 再加 1 变偶数（Release）→
    /// produced.store((frame_seq << 2) | slot, Release)。
    pub fn publish(&self, pixels: &[u8]) -> Result<u64, ShmError> {
        if pixels.len() != self.frame_pixel_bytes as usize {
            return Err(ShmError::BadLayout(format!(
                "publish 的像素字节数 {} != frame_pixel_bytes {}",
                pixels.len(),
                self.frame_pixel_bytes
            )));
        }
        self.check_still_current()?;

        let produced = self.seg.produced();
        let packed = produced.load(Ordering::Relaxed);
        let prev_frame_seq = packed >> 2;
        let prev_slot = (packed & SLOT_MASK) as u32;
        // 建段后第一帧固定落槽 0（produced == 0 是「还没有帧」的哨兵，没有要保护的最新槽）；
        // 之后 (last + 1) % 3，天然跳过 produced 指向的最新槽，给消费者留完整窗口（§6.6）。
        let slot = if prev_frame_seq == 0 {
            0
        } else {
            (prev_slot + 1) % self.frame_slots
        };
        let slot_base = self.frame_offset + u64::from(slot) * self.frame_slot_stride;
        let slot_seq = self.seg.atomic_u64_at(slot_base);
        // 上一任生产者可能死在写中留下奇数 seq，先归一成偶数，保证「奇 = 写入中」语义成立。
        let seq = slot_seq.load(Ordering::Relaxed) & !1;
        slot_seq.store(seq + 1, Ordering::Release);
        // SAFETY: 槽位置由 §8.1 校验过的 header 决定（slot < 3、槽头 + 像素都在帧环内，
        // 帧环不越出段长）；pixels.len() 已校验等于 frame_pixel_bytes；源在进程内、
        // 目标在映射内，两者不重叠。
        unsafe {
            std::ptr::copy_nonoverlapping(
                pixels.as_ptr(),
                self.seg
                    .mapping()
                    .as_ptr()
                    .add((slot_base + SLOT_HEADER_BYTES) as usize) as *mut u8,
                pixels.len(),
            );
        }
        slot_seq.store(seq + 2, Ordering::Release);
        let frame_seq = prev_frame_seq + 1;
        produced.store((frame_seq << 2) | u64::from(slot), Ordering::Release);
        Ok(frame_seq)
    }

    /// §8.1 生产者自检：header.epoch 与 header.producer_pid 必须仍属于本实例，否则立即停写。
    fn check_still_current(&self) -> Result<(), ShmError> {
        let header = self.seg.header();
        let epoch = get_u32(header, OFF_EPOCH);
        if epoch != self.epoch {
            return Err(ShmError::EpochMismatch {
                expected: self.epoch,
                actual: epoch,
            });
        }
        let producer_pid = get_u32(header, OFF_PRODUCER_PID);
        if producer_pid != self.producer_pid {
            return Err(ShmError::PidMismatch {
                expected: self.producer_pid,
                actual: producer_pid,
            });
        }
        Ok(())
    }
}

/// 帧消费者（严格单消费者，§6.3）。每次 latest() 都把像素直接拷进进程内 Vec；
/// 撕裂（槽 seq 奇数或拷贝前后变化）返回 None，丢帧不重试。
pub struct Consumer<'a> {
    seg: &'a Segment,
    frame_offset: u64,
    frame_slot_stride: u64,
    frame_slots: u32,
    frame_pixel_bytes: u32,
}

impl<'a> Consumer<'a> {
    /// 绑定 consumer_pid（§5：consumer_pid 由 UI 在建段 / attach 时写死，这里用 0 CAS 绑定）。
    pub fn new(seg: &'a Segment, consumer_pid: u32) -> Self {
        let _ = seg.atomic_u32_at(OFF_CONSUMER_PID as u64).compare_exchange(
            0,
            consumer_pid,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        let layout = seg.layout;
        Self {
            seg,
            frame_offset: layout.frame_offset,
            frame_slot_stride: layout.frame_slot_stride,
            frame_slots: layout.frame_slots,
            frame_pixel_bytes: layout.frame_pixel_bytes,
        }
    }

    /// 读最新帧；无帧、正在写、拷贝期间被覆盖都返回 None（§6.3、§6.4）。
    ///
    /// 是否「是新帧」由调用方比较 FrameView.seq 与上次处理过的 seq（§6.5）：
    /// 这里不做进程内去重，保证每次调用都是「当前最新帧」的确定性快照。
    pub fn latest(&self) -> Option<FrameView> {
        let packed = self.seg.produced().load(Ordering::Acquire);
        let slot = (packed & SLOT_MASK) as u32;
        let frame_seq = packed >> 2;
        // frame_seq == 0 是「还没有任何帧」的哨兵（§6.6）；slot 越界当无新帧丢弃，不 panic（§8.1）。
        if frame_seq == 0 || slot >= self.frame_slots {
            return None;
        }
        let slot_base = self.frame_offset + u64::from(slot) * self.frame_slot_stride;
        let slot_seq = self.seg.atomic_u64_at(slot_base);
        let before = slot_seq.load(Ordering::Acquire);
        if before & 1 == 1 {
            // 生产者正在写本槽。
            return None;
        }
        let pixel_offset = (slot_base + SLOT_HEADER_BYTES) as usize;
        let len = self.frame_pixel_bytes as usize;
        let mut pixels = vec![0u8; len];
        // SAFETY: slot 与像素范围已按 header 校验在段内（slot < 3、槽头 + 像素在帧环内），
        // 目标 Vec 容量恰为 len；源在映射内、目标在进程内堆上，不重叠。
        unsafe {
            std::ptr::copy_nonoverlapping(
                self.seg.mapping().as_ptr().add(pixel_offset),
                pixels.as_mut_ptr(),
                len,
            );
        }
        if slot_seq.load(Ordering::Acquire) != before {
            // 拷贝期间被覆盖：丢弃该帧，不重试（§6.4）。
            return None;
        }
        Some(FrameView {
            seq: frame_seq,
            slot,
            pixels,
        })
    }
}

/// 一次成功读取的最新帧。像素已拷进进程内 Vec，不再指向映射。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameView {
    /// 帧序号（从 1 起，§6.6）。
    pub seq: u64,
    /// 帧所在槽号（0..3）。
    pub slot: u32,
    /// 像素字节（长度 = frame_pixel_bytes）。
    pub pixels: Vec<u8>,
}

impl FrameView {
    /// 像素视图（等价于直接读 pixels，给下游按切片传参用）。
    pub fn with_pixels(&self) -> &[u8] {
        &self.pixels
    }
}

/// 段映射基址必须 8 字节对齐，否则 &AtomicU64 的地址不满足自然对齐（未对齐原子访问是 UB，§5）。
fn ensure_atomic_alignment(base: *const u8) -> Result<(), ShmError> {
    if (base as usize) % 8 != 0 {
        return Err(ShmError::BadLayout(format!(
            "段映射基址 {base:p} 未 8 字节对齐，无法承载 AtomicU64"
        )));
    }
    Ok(())
}

/// Unix 上把段文件收紧到 0600（§4.2）；Windows 没有 chmod 语义，靠数据目录 ACL（§9）。
fn set_private_permissions(file: &File) -> Result<(), ShmError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = file;
    }
    Ok(())
}
