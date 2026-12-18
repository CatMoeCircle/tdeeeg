//! 双进程数据面（P2）：UI 侧的共享内存帧通道。
//!
//! 设计出处：docs/multiprocess/03-shared-memory.md §4–§8（字节契约以该文档为准）。
//! 段布局 / 三槽帧环 / 撕裂检测的实现在 crates/tdeeeg-shm（Segment / Publisher / Consumer），
//! 本模块只做 UI 侧接线：目录与文件布局、几何换算（FRAME_FORMAT 参数）、以及给 UI 与
//! producer 的薄封装。
//!
//! 分工（§4.1）：**UI 进程创建并拥有段文件**，同时是消费者；生产者（decoder worker /
//! 未来的 core）只按 SHM_ANNEX 下发的绝对路径 open，不拼路径、不推导（§4.3）。
//!
//! 本模块不在 UI 主线程阻塞：create / open 各是一次建文件 + 一次 mmap，latest() 是一次
//! 定长拷贝（无锁、无等待、无重试），撕裂按 §6.4 直接丢帧。有没有新帧由调用方比较
//! FrameView.seq 与上次处理过的 seq（§6.5），本模块不做进程内去重，保证每次调用都是
//! 当前最新帧的确定性快照。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Instant, SystemTime};

use tdeeeg_shm::{Consumer, FrameView, Publisher, Segment, SegmentConfig};

/// 数据面目录：<data_dir>/ipc/（§4.2）。
const IPC_DIR: &str = "ipc";
/// 段文件后缀：<nonce>.shm（§4.2）。
const SHM_EXT: &str = "shm";
/// 帧几何长边上限：与 FRAME_FORMAT 的 MAX_DIM = 1600 对齐（§4.5、§11.1）。
const MAX_DIM: u32 = 1600;
/// 每像素字节数：首期固定 RGBA8、pitch = width * 4（§4.5、§5）。
const RGBA8_BYTES_PER_PIXEL: u32 = 4;

/// FRAME_FORMAT 的几何换算：校验 width / height 后返回 frame_pixel_bytes（§4.5）。
///
/// header 里没有 width / height（契约 B 定死 128 字节），几何只由这里换算出的
/// frame_pixel_bytes 进入段；w * h * 4 不唯一（横竖屏同字节数），所以宽高本身必须由
/// 调用方显式持有并在 open 时校验（§8.1）。
fn frame_pixel_bytes(width: u32, height: u32) -> Result<u32, String> {
    if width == 0 || height == 0 {
        return Err(format!(
            "帧尺寸非法: {width}x{height}（宽高都必须大于 0，§4.5）"
        ));
    }
    if width > MAX_DIM || height > MAX_DIM {
        return Err(format!(
            "帧尺寸 {width}x{height} 超过长边上限 MAX_DIM = {MAX_DIM}（§4.5、§11.1）"
        ));
    }
    width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(RGBA8_BYTES_PER_PIXEL))
        .ok_or_else(|| format!("帧尺寸 {width}x{height} 的像素字节数溢出 u32"))
}

/// 建 <data_dir>/ipc/ 并收紧到 0700（§4.2）。返回目录本身。
fn ensure_ipc_dir(data_dir: &Path) -> Result<PathBuf, String> {
    let dir = data_dir.join(IPC_DIR);
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("创建共享内存目录 {} 失败: {error}", dir.display()))?;
    tighten_dir_permissions(&dir)?;
    Ok(dir)
}

/// Unix 上把数据面目录收紧到 0700（§4.2）。
#[cfg(unix)]
fn tighten_dir_permissions(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| format!("收紧共享内存目录 {} 权限失败: {error}", dir.display()))
}

/// Windows 没有 chmod 语义，权限靠数据目录 ACL（§9），这里不做任何事。
#[cfg(not(unix))]
fn tighten_dir_permissions(_dir: &Path) -> Result<(), String> {
    Ok(())
}

/// 本进程「启动时刻」的一次性快照：第一次触到数据面时初始化，之后恒定。
///
/// §4.4 的清理规则只认 mtime 早于它的 .shm 文件：本进程之后建的段 mtime 一定更晚，
/// 不会被当成孤儿删掉；上一进程（含异常退出）留下的段 mtime 更早，会在本次建段前清掉。
static PROCESS_START: OnceLock<Instant> = OnceLock::new();

/// 取进程启动时刻（首次调用时初始化，之后恒定）。
fn process_start() -> Instant {
    *PROCESS_START.get_or_init(Instant::now)
}

/// 文件 mtime 是否早于进程启动时刻（§4.4）。
///
/// Instant 不能直接和 SystemTime 比较：用「文件年龄 > 进程已运行时长」等价换算
/// （now - mtime > now - start）。mtime 在未来（系统时钟回拨 / 时间戳异常）时保留：
/// 它不能被证明是「本次启动之前」留下的孤儿段。
fn mtime_precedes_process_start(modified: SystemTime, started: Instant) -> bool {
    match SystemTime::now().duration_since(modified) {
        Ok(age) => age > started.elapsed(),
        Err(_) => false,
    }
}

/// 建段前扫 <data_dir>/ipc/，删掉上一进程遗留的孤儿段（§4.4）。
///
/// 只删「普通文件 + 扩展名 .shm + mtime 早于本进程启动时刻」三者同时满足的条目；
/// 其它文件 / 子目录一律不碰。删除失败（Windows 上段仍被别的进程映射时 DeleteFile 失败）
/// 只打一行日志、不阻断建段：这些段留给下次启动，绝不为了清理去杀进程（§4.4）。
fn sweep_orphan_segments(dir: &Path) {
    let started = process_start();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            eprintln!("[ipc] 扫描共享内存目录 {} 失败: {error}", dir.display());
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                eprintln!("[ipc] 读取共享内存目录条目失败: {error}");
                continue;
            }
        };
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some(SHM_EXT) {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) => {
                eprintln!("[ipc] 读取段文件 {} 的元数据失败: {error}", path.display());
                continue;
            }
        };
        if !metadata.is_file() {
            continue;
        }
        let modified = match metadata.modified() {
            Ok(modified) => modified,
            Err(error) => {
                eprintln!("[ipc] 读取段文件 {} 的 mtime 失败: {error}", path.display());
                continue;
            }
        };
        if !mtime_precedes_process_start(modified, started) {
            continue;
        }
        if let Err(error) = std::fs::remove_file(&path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "[ipc] 删除孤儿段 {} 失败（留给下次启动清理，§4.4）: {error}",
                    path.display()
                );
            }
        }
    }
}

/// UI 侧的共享内存帧通道：段文件的创建者，同时是消费者（§4.1、§4.4）。
///
/// 一个通道对应一个段，epoch 与段一一对应（§8.2）：重建段 = 新建通道（新 epoch），
/// 旧通道 Drop 后映射释放；段文件的删除必须在 unmap 之后（§4.4，Windows 上仍被映射时
/// DeleteFile 会失败，属于预期）。
pub struct ShmFrameChannel {
    segment: Segment,
    path: PathBuf,
    width: u32,
    height: u32,
    epoch: u32,
}

impl ShmFrameChannel {
    /// 建段并作为消费者 attach（§4.4「首次需要数据面」一行）。
    ///
    /// 顺序：ipc/（0700）→ create_new（O_CREAT|O_EXCL，失败即需换 nonce 重试，§4.2）→
    /// 写 header（epoch + 几何换算出的 frame_pixel_bytes）→ mmap。
    /// 几何校验排在碰文件系统之前：坏参数不会留下 0 字节或半成品段文件。
    /// 槽位池首期不启用（§7.5），所以 arena_slots = arena_slot_bytes = 0。
    pub fn create(
        data_dir: &Path,
        nonce: u64,
        width: u32,
        height: u32,
        epoch: u32,
    ) -> Result<Self, String> {
        let pixel_bytes = frame_pixel_bytes(width, height)?;
        let dir = ensure_ipc_dir(data_dir)?;
        // §4.4：建段前先清上一进程遗留的孤儿段（只删 mtime 早于本次启动的 *.shm）。
        sweep_orphan_segments(&dir);
        let path = dir.join(format!("{nonce:016x}.{SHM_EXT}"));
        let config = SegmentConfig {
            frame_pixel_bytes: pixel_bytes,
            arena_slots: 0,
            arena_slot_bytes: 0,
        };
        let segment = Segment::create(&path, config, epoch)
            .map_err(|error| format!("建共享内存段 {} 失败: {error}", path.display()))?;
        Ok(Self {
            segment,
            path,
            width,
            height,
            epoch,
        })
    }

    /// attach 一个已存在的段（UI 重启 / 进程重建后重新接管，§4.3）。
    ///
    /// 段本身的 magic / ABI / 布局校验由 crate 按 §8.1 完成；这里补两条只有调用方知道的检查：
    /// epoch 必须等于当前段代号（不等 = 旧段，按 §8.3 丢弃），
    /// 并且 FRAME_FORMAT 声明的 width * height * 4 必须等于段的 frame_pixel_bytes（§8.1）。
    pub fn open(path: &Path, width: u32, height: u32, epoch: u32) -> Result<Self, String> {
        let pixel_bytes = frame_pixel_bytes(width, height)?;
        let segment = Segment::open(path)
            .map_err(|error| format!("attach 共享内存段 {} 失败: {error}", path.display()))?;
        if segment.epoch() != epoch {
            return Err(format!(
                "段 {} 的 epoch {} 与当前 epoch {epoch} 不一致，按旧段丢弃（§8.3）",
                path.display(),
                segment.epoch()
            ));
        }
        if segment.frame_pixel_bytes() != pixel_bytes {
            return Err(format!(
                "FRAME_FORMAT {width}x{height}（{pixel_bytes} 字节）与段的 frame_pixel_bytes {} 不一致，需重建段（§8.1）",
                segment.frame_pixel_bytes()
            ));
        }
        Ok(Self {
            segment,
            path: path.to_path_buf(),
            width,
            height,
            epoch,
        })
    }

    /// 读最新一帧：直接转发 Consumer::latest（§6.3，每渲染帧至多调用一次）。
    ///
    /// 还没有帧 / 生产者正在写本槽 / 拷贝期间被覆盖，都返回 None——丢帧是设计前提，
    /// 不重试（§6.4）：重试只会让 UI 线程更慢，下一帧 30 ms 内就到。
    pub fn latest(&self) -> Option<FrameView> {
        // Consumer 借用 Segment（自引用结构放不进字段），这里每帧现构造：它只把布局字段
        // 拷进结构体并做一次 consumer_pid 的 CAS 绑定（首次成功，之后是无害的空操作）。
        Consumer::new(&self.segment, std::process::id()).latest()
    }

    /// 段文件绝对路径：SHM_ANNEX（kind 12）下发的就是这条路径（§4.5）。
    pub fn segment_path(&self) -> &Path {
        &self.path
    }

    /// 段代号（§8.2）。
    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    /// FRAME_FORMAT 声明的几何 (width, height)（§4.5）；首期像素格式固定 RGBA8。
    ///
    /// UI 侧把 pixels 转成 ColorImage 时要用它（帧像素长度反解不出唯一宽高）。
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

impl Drop for ShmFrameChannel {
    fn drop(&mut self) {
        // §4.4 的收尾顺序：先解除数据面（Consumer / Publisher 都是每次调用现构造的借用视图，
        // 不长期持有映射；长期持有映射的只有 segment 字段），再由 Segment 的 Drop 按 owner 处理段文件：
        // create() 建出来的通道 owner = true → 先 unmap 再删段文件；
        // open() attach 的通道 owner = false → 只 unmap、不删别人的段。
        // 这里没有额外的句柄要 join；显式 Drop 把这条生命周期链钉在类型上。
    }
}

/// 帧生产者：包装 Segment + Publisher（§6.2）。单元测试与 video worker 共用这段逻辑
/// （worker 是独立进程，通过 tdeeeg_lib::ipc::shm 复用同一实现，不另抄一份）。
///
/// 生产者从不创建段（§4.1 只有 UI 创建）：跨进程时只用 open 一条 UI 下发的绝对路径（§4.3）；
/// create 只给单元测试与同进程自检用。
pub struct ShmFrameSender {
    segment: Segment,
    epoch: u32,
}

impl ShmFrameSender {
    /// 建段并作为生产者 attach。仅用于单元测试 / 同进程自检（§4.1）。
    pub fn create(path: &Path, width: u32, height: u32, epoch: u32) -> Result<Self, String> {
        let pixel_bytes = frame_pixel_bytes(width, height)?;
        let config = SegmentConfig {
            frame_pixel_bytes: pixel_bytes,
            arena_slots: 0,
            arena_slot_bytes: 0,
        };
        let segment = Segment::create(path, config, epoch)
            .map_err(|error| format!("建共享内存段 {} 失败: {error}", path.display()))?;
        Ok(Self { segment, epoch })
    }

    /// attach UI 建好的段并绑定 producer_pid（§5：producer_pid 的 CAS 绑定点在 attach）。
    ///
    /// epoch 与段 header 不一致说明拿到的是旧段，直接拒绝（§8.3）。
    pub fn open(path: &Path, epoch: u32) -> Result<Self, String> {
        let segment = Segment::open(path)
            .map_err(|error| format!("attach 共享内存段 {} 失败: {error}", path.display()))?;
        if segment.epoch() != epoch {
            return Err(format!(
                "段 {} 的 epoch {} 与当前 epoch {epoch} 不一致，按旧段丢弃（§8.3）",
                path.display(),
                segment.epoch()
            ));
        }
        Ok(Self { segment, epoch })
    }

    /// 写一帧并发布，返回 frame_seq（从 1 起，§6.6）。
    ///
    /// 帧字节数必须精确等于 frame_pixel_bytes（width * height * 4），否则 crate 返回布局错误。
    /// 每次发布都做 §8.1 的生产者自检（header.epoch / header.producer_pid 仍属于本实例），
    /// 段被判废旧时立即返回 Err，不继续写旧段。
    pub fn publish(&self, frame: &[u8]) -> Result<u64, String> {
        // Publisher 借用 Segment（同上：自引用结构放不进字段），因此每帧现构造。
        // 它只做一次 producer_pid 的 CAS 绑定（首次成功，之后是无害的空操作）与几个字段拷贝；
        // 真正的写序仍在 publish 内：seq 变奇 → 写像素 → seq 变偶 → produced Release（§6.2）。
        Publisher::new(&self.segment, std::process::id())
            .publish(frame)
            .map_err(|error| format!("发布共享内存帧失败: {error}"))
    }

    /// 段代号（§8.2）。
    pub fn epoch(&self) -> u32 {
        self.epoch
    }
}

// ---------------------------------------------------------------------------
// 单元测试：只覆盖本模块的布局 / 校验与单进程往返，不 spawn 进程、不碰 socket
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// 每个测试一个唯一临时目录；Drop 时删掉整个目录。
    ///
    /// 变量声明顺序即清理顺序：TempDir 先声明 → 最后 Drop，保证通道 / 生产者的映射
    /// 先释放再删文件（Windows 上仍被映射的文件删不掉，§4.4）。
    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let unique = format!(
                "tdeeeg-ipc-shm-{}-{}-{}",
                std::process::id(),
                tag,
                COUNTER.fetch_add(1, Ordering::Relaxed)
            );
            let path = std::env::temp_dir().join(unique);
            std::fs::create_dir_all(&path).expect("建临时目录");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    const NONCE: u64 = 0x5A5A_1234_ABCD_0001;

    #[test]
    fn latest_returns_last_published_frame() {
        let dir = TempDir::new("roundtrip");
        let channel = ShmFrameChannel::create(dir.path(), NONCE, 8, 8, 7).expect("建段");
        assert_eq!(channel.epoch(), 7);
        assert_eq!(channel.dimensions(), (8, 8));
        assert!(channel.segment_path().is_file(), "段文件应已落盘");
        assert_eq!(
            channel
                .segment_path()
                .file_name()
                .and_then(|name| name.to_str()),
            Some("5a5a1234abcd0001.shm")
        );
        assert!(channel.latest().is_none(), "还没有帧时读到 None（§6.6）");

        let sender = ShmFrameSender::open(channel.segment_path(), 7).expect("attach 段");
        assert_eq!(sender.epoch(), 7);
        for (index, value) in [0x11u8, 0x22, 0x33].into_iter().enumerate() {
            let frame = vec![value; 8 * 8 * 4];
            let seq = sender.publish(&frame).expect("发布帧");
            assert_eq!(seq, index as u64 + 1, "frame_seq 从 1 起（§6.6）");
        }

        let view = channel.latest().expect("读到最新帧");
        assert_eq!(view.seq, 3);
        assert_eq!(view.slot, 2, "第三帧落槽 2（§6.6 的 (last + 1) % 3）");
        assert_eq!(view.pixels.len(), 8 * 8 * 4);
        assert!(
            view.pixels.iter().all(|byte| *byte == 0x33),
            "读到的必须是最后一帧的像素"
        );
        assert_eq!(view.with_pixels(), &vec![0x33u8; 8 * 8 * 4][..]);
    }

    #[test]
    fn create_rejects_bad_dimensions_before_touching_disk() {
        let dir = TempDir::new("bad-dims");
        assert!(ShmFrameChannel::create(dir.path(), NONCE, 0, 8, 1).is_err());
        assert!(ShmFrameChannel::create(dir.path(), NONCE, 8, 0, 1).is_err());
        assert!(ShmFrameChannel::create(dir.path(), NONCE, 0, 0, 1).is_err());
        assert!(ShmFrameChannel::create(dir.path(), NONCE, MAX_DIM + 1, 8, 1).is_err());
        assert!(
            !dir.path().join(IPC_DIR).exists(),
            "尺寸校验排在建目录之前，坏参数不得留下 ipc/ 目录"
        );
    }

    #[test]
    fn create_reports_unusable_data_dir() {
        let dir = TempDir::new("bad-path");
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, b"x").expect("写阻塞文件");
        // 数据目录位置被一个普通文件占住：create_dir_all 失败 → Err，不 panic。
        let error = ShmFrameChannel::create(&blocker, NONCE, 8, 8, 1)
            .err()
            .expect("数据目录被文件占住时应当失败");
        assert!(
            error.contains("共享内存目录"),
            "错误信息要指出目录问题: {error}"
        );
    }

    #[test]
    fn open_rejects_missing_segment_stale_epoch_and_geometry_mismatch() {
        let dir = TempDir::new("bad-open");
        let missing = dir.path().join("nope.shm");
        assert!(ShmFrameChannel::open(&missing, 8, 8, 1).is_err());
        assert!(ShmFrameSender::open(&missing, 1).is_err());

        let channel = ShmFrameChannel::create(dir.path(), NONCE, 8, 8, 1).expect("建段");
        let path = channel.segment_path().to_path_buf();
        assert!(
            ShmFrameChannel::open(&path, 4, 8, 1).is_err(),
            "几何不符要拒绝（§8.1）"
        );
        assert!(
            ShmFrameChannel::open(&path, 8, 8, 2).is_err(),
            "旧 epoch 要拒绝（§8.3）"
        );
        assert!(
            ShmFrameSender::open(&path, 2).is_err(),
            "生产者也拒绝旧 epoch（§8.3）"
        );
        assert!(ShmFrameChannel::open(&path, 8, 8, 1).is_ok());
        assert!(ShmFrameSender::open(&path, 1).is_ok());
    }

    /// 把文件的 mtime 回拨到过去（模拟上一进程遗留的孤儿段）。
    fn backdate_mtime(path: &Path, age: std::time::Duration) {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("打开待回拨 mtime 的文件");
        let modified = std::time::SystemTime::now()
            .checked_sub(age)
            .expect("回拨时间不得下溢");
        file.set_modified(modified).expect("回拨 mtime");
    }

    #[test]
    fn create_sweeps_old_orphan_segments_and_keeps_new_ones() {
        let dir = TempDir::new("orphan");
        let ipc = dir.path().join(IPC_DIR);
        std::fs::create_dir_all(&ipc).expect("建 ipc 目录");
        // 上一进程遗留的孤儿段：mtime 早于本进程启动时刻。
        let stale = ipc.join("00000000000000aa.shm");
        std::fs::write(&stale, b"stale").expect("写孤儿段");
        backdate_mtime(&stale, std::time::Duration::from_secs(3600));
        // 非 .shm 文件与同名目录都不能被当成段清掉。
        let unrelated = ipc.join("keep.txt");
        std::fs::write(&unrelated, b"keep").expect("写非段文件");
        let dir_like = ipc.join("subdir.shm");
        std::fs::create_dir(&dir_like).expect("建同名目录");

        let channel = ShmFrameChannel::create(dir.path(), NONCE, 8, 8, 1).expect("建段");
        assert!(
            !stale.exists(),
            "mtime 早于本进程启动时刻的孤儿段必须清掉（§4.4）"
        );
        assert!(unrelated.exists(), "非 .shm 文件不得删除");
        assert!(dir_like.is_dir(), "目录不得删除");
        assert!(channel.segment_path().is_file(), "本进程新建的段不是孤儿");

        // 再建第二个段：第一个段的 mtime 晚于启动时刻，必须保留。
        let second = ShmFrameChannel::create(dir.path(), NONCE + 1, 8, 8, 1).expect("第二个段");
        assert!(
            channel.segment_path().is_file(),
            "本进程新建的段不得被当成孤儿删掉"
        );
        assert!(second.segment_path().is_file());
    }

    #[test]
    fn create_channel_drop_removes_segment_file() {
        let dir = TempDir::new("drop-create");
        let channel = ShmFrameChannel::create(dir.path(), NONCE, 8, 8, 3).expect("建段");
        let path = channel.segment_path().to_path_buf();
        assert!(path.is_file(), "create 之后段文件必须在盘上");
        drop(channel);
        assert!(!path.exists(), "创建者 Drop：先 unmap 再删段文件（§4.4）");
    }

    #[test]
    fn open_channel_never_deletes_segment_file() {
        let dir = TempDir::new("drop-open");
        let owner = ShmFrameChannel::create(dir.path(), NONCE, 8, 8, 3).expect("建段");
        let path = owner.segment_path().to_path_buf();
        let attached = ShmFrameChannel::open(&path, 8, 8, 3).expect("attach 段");
        assert_eq!(attached.segment_path(), path);
        drop(attached);
        assert!(path.is_file(), "open 出来的通道只是 attach，Drop 不得删段");
        let sender = ShmFrameSender::open(&path, 3).expect("attach 生产者");
        drop(sender);
        assert!(path.is_file(), "open 出来的生产者 Drop 不得删段");
        drop(owner);
        assert!(!path.exists(), "只有创建者 Drop 才删段文件");
    }
}
