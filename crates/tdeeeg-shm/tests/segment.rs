//! 同进程用 create + open 两次映射模拟「生产者进程 / 消费者进程」：
//! 段文件是真实文件（不用 Vec 假装段，§12 要求），临时文件在 std::env::temp_dir() 下
//! 按 pid + 纳秒唯一命名。
//!
//! 生命周期（§4.4）：create() 建出来的 Segment 是段文件创建者，Drop 时先 unmap 再删段文件；
//! open() 的 Segment 只 attach，Drop 只 unmap、不删段。需要「落盘一个只在测试里被打开、
//! 可以任意改写」的段时，先用 segment_bytes 抓字节快照（创建者的 Drop 会删掉原文件），
//! 再由测试自己写盘。

use std::fs;
use std::path::{Path, PathBuf};

use tdeeeg_shm::{Consumer, Publisher, Segment, SegmentConfig, ShmError, ABI_VERSION};

const HEADER_BYTES: usize = 128;
/// 槽头字节数：offset 0 是 AtomicU64 seq，16 起才是数据（§6、§7）。
const SLOT_HEADER_BYTES: u64 = 16;

/// 临时段文件路径，Drop 时删除（文件已被创建者 Drop 删掉时忽略 NotFound）。
struct TempPath {
    path: PathBuf,
}

impl TempPath {
    fn new(tag: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "tdeeeg-shm-{tag}-{}-{nanos}-{unique}.shm",
            std::process::id()
        ));
        TempPath { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn cfg(pixel_bytes: u32) -> SegmentConfig {
    SegmentConfig {
        frame_pixel_bytes: pixel_bytes,
        arena_slots: 0,
        arena_slot_bytes: 0,
    }
}

fn read_u32(buf: &[u8], offset: usize) -> u32 {
    let mut bytes = [0u8; 4];
    bytes.copy_from_slice(&buf[offset..offset + 4]);
    u32::from_le_bytes(bytes)
}

fn read_u64(buf: &[u8], offset: usize) -> u64 {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&buf[offset..offset + 8]);
    u64::from_le_bytes(bytes)
}

/// stride = align64(16 + pixel) 的测试侧实现。
fn align64(value: u64) -> u64 {
    (value + 63) & !63
}

/// 造一个可用的段并返回它（创建者 Drop 会删文件，调用方负责顺序）。
fn new_segment(path: &Path, pixel_bytes: u32, epoch: u32) -> Segment {
    Segment::create(path, cfg(pixel_bytes), epoch).expect("建段应当成功")
}

/// 合法段文件的字节快照：建段 → 拷 header / 段长 → drop（创建者的 Drop 删掉原文件）。
///
/// 测试随后可以按 §5 / §6 的偏移改字节、自己写盘，再用 Segment::open 走校验路径：
/// 这样畸形 header 用例和「创建者 Drop 删段文件」不会抢同一个路径。
fn segment_bytes(path: &Path, pixel_bytes: u32, epoch: u32) -> Vec<u8> {
    let seg = new_segment(path, pixel_bytes, epoch);
    let header = seg.header().to_vec();
    let total_bytes = fs::metadata(path).expect("段文件 metadata").len();
    drop(seg);
    assert!(!path.exists(), "创建者 Drop 必须删掉段文件（§4.4）");
    let mut bytes = vec![0u8; total_bytes as usize];
    bytes[..HEADER_BYTES].copy_from_slice(&header);
    bytes
}

/// 把字节写成段文件（给 Segment::open 的入参）。
fn write_segment(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).expect("落盘段文件");
}

#[test]
fn create_writes_valid_header_and_open_round_trips() {
    let tmp = TempPath::new("roundtrip");
    let pixel_bytes = 64u32;
    let seg = new_segment(tmp.path(), pixel_bytes, 7);
    assert_eq!(seg.path(), tmp.path(), "path() 返回建段路径");
    assert_eq!(seg.epoch(), 7);
    assert_eq!(seg.frame_pixel_bytes(), pixel_bytes);
    assert_eq!(seg.arena_slots(), 0);
    assert_eq!(seg.arena_slot_bytes(), 0);

    // 消费者 / 生产者要读写的原子字段必须 8 字节对齐（§5）。
    assert_eq!(
        seg.header().as_ptr() as usize % 8,
        0,
        "header 基址必须 8 字节对齐"
    );

    let header = seg.header();
    assert_eq!(header.len(), HEADER_BYTES, "header 固定 128 字节");
    assert_eq!(
        &header[0..8],
        b"TDEGSHM\0",
        "magic（8 字节字段，7 字节 ASCII + NUL）"
    );
    assert_eq!(read_u32(header, 8), ABI_VERSION, "abi_version");
    assert_eq!(read_u32(header, 12), HEADER_BYTES as u32, "header_bytes");
    assert_eq!(
        read_u64(header, 16),
        fs::metadata(tmp.path()).unwrap().len(),
        "total_bytes == 文件长度"
    );
    assert_eq!(read_u32(header, 24), 7, "epoch");
    assert_eq!(read_u32(header, 28), 2, "region_count");
    assert_eq!(read_u64(header, 32) % 64, 0, "frame_offset 必须 64 对齐");
    assert_eq!(
        read_u64(header, 40),
        read_u64(header, 56) * 3,
        "frame_bytes == stride * slots"
    );
    assert_eq!(read_u32(header, 48), 3, "frame_slots 固定 3");
    assert_eq!(read_u32(header, 52), pixel_bytes, "frame_pixel_bytes");
    assert_eq!(read_u64(header, 64), 0, "arena 未启用 → arena_offset = 0");
    assert_eq!(read_u64(header, 72), 0, "arena 未启用 → arena_bytes = 0");
    assert_eq!(read_u32(header, 80), 0, "arena 未启用 → arena_slots = 0");
    assert_eq!(
        read_u32(header, 84),
        0,
        "arena 未启用 → arena_slot_bytes = 0"
    );

    // 生产者通过 open 的第二次映射 attach（模拟第二个进程）。
    let producer_seg = Segment::open(tmp.path()).expect("第二次映射应当成功");
    assert_eq!(producer_seg.path(), tmp.path());
    assert_eq!(producer_seg.epoch(), 7);
    assert_eq!(producer_seg.frame_pixel_bytes(), pixel_bytes);
    assert_eq!(
        producer_seg.header(),
        header,
        "两次映射看到的 header 字节一致"
    );

    let publisher = Publisher::new(&producer_seg, 4242);
    assert_eq!(publisher.epoch(), 7);
    assert_eq!(
        read_u32(producer_seg.header(), 112),
        4242,
        "Publisher::new 把 producer_pid 从 0 绑定"
    );

    let consumer_seg = Segment::open(tmp.path()).expect("第三次映射应当成功");
    assert_eq!(
        read_u32(consumer_seg.header(), 112),
        4242,
        "producer_pid 跨映射可见"
    );
    let _consumer = Consumer::new(&consumer_seg, 5151);
    assert_eq!(
        read_u32(consumer_seg.header(), 116),
        5151,
        "Consumer::new 把 consumer_pid 从 0 绑定"
    );

    // 保留区必须为 0（§5）。
    assert!(
        header[104..112].iter().all(|b| *b == 0),
        "104..112 保留必须为 0"
    );
    assert!(
        header[120..128].iter().all(|b| *b == 0),
        "120..128 保留必须为 0"
    );
}

#[test]
fn publish_three_frames_then_latest_reads_last_frame() {
    let tmp = TempPath::new("frames");
    let pixel_bytes = 32u32;
    let seg = new_segment(tmp.path(), pixel_bytes, 11);
    let publisher = Publisher::new(&seg, 9001);

    // 消费者用自己的映射（= 另一个进程）。
    let consumer_seg = Segment::open(tmp.path()).expect("消费者映射");
    let consumer = Consumer::new(&consumer_seg, 9002);
    assert!(consumer.latest().is_none(), "produced == 0 时没有任何帧");

    let mut frames: Vec<Vec<u8>> = Vec::new();
    for index in 1..=3u8 {
        let pixels: Vec<u8> = (0..pixel_bytes as u8)
            .map(|byte| byte.wrapping_mul(3).wrapping_add(index.wrapping_mul(17)))
            .collect();
        let frame_seq = publisher.publish(&pixels).expect("publish 应当成功");
        assert_eq!(frame_seq, u64::from(index), "frame_seq 从 1 递增");
        frames.push(pixels);
    }

    let frame = consumer.latest().expect("第三帧应当可读");
    assert_eq!(frame.seq, 3, "读到的是最新帧");
    assert_eq!(frame.slot, 2, "三帧依次落在槽 0 / 1 / 2");
    assert_eq!(frame.pixels, frames[2], "像素是第三帧的内容");
    assert_eq!(frame.with_pixels(), frames[2].as_slice());
    assert_eq!(frame.pixels.len(), pixel_bytes as usize);

    // produced 高位 = frame_seq，低 2 位 = slot（§5）。
    assert_eq!(read_u64(consumer_seg.header(), 88), (3 << 2) | 2);
}

#[test]
fn slot_stride_is_align64_of_header_plus_pixels() {
    let tmp = TempPath::new("stride");
    let pixel_bytes = 1000u32;
    let seg = new_segment(tmp.path(), pixel_bytes, 3);
    let header = seg.header().to_vec();
    let file_len = fs::metadata(tmp.path()).unwrap().len();
    drop(seg);

    let stride = read_u64(&header, 56);
    assert_eq!(stride, align64(16 + u64::from(pixel_bytes)));
    assert_eq!(stride, 1024, "align64(16 + 1000) = 1024");
    assert_eq!(stride % 64, 0, "槽起点必须 64 对齐");
    assert_eq!(
        read_u64(&header, 32),
        HEADER_BYTES as u64,
        "帧环紧接 header"
    );
    assert_eq!(
        read_u64(&header, 40),
        stride * 3,
        "frame_bytes = 3 * stride"
    );
    assert_eq!(
        read_u64(&header, 16),
        read_u64(&header, 32) + read_u64(&header, 40),
        "arena 未启用时段长 = 帧环末尾"
    );
    assert_eq!(file_len, HEADER_BYTES as u64 + stride * 3);
}

#[test]
fn publish_rejects_wrong_pixel_length() {
    let tmp = TempPath::new("publish-len");
    let seg = new_segment(tmp.path(), 64, 1);
    let publisher = Publisher::new(&seg, 1);

    for wrong_len in [0usize, 63, 65] {
        let pixels = vec![0u8; wrong_len];
        match publisher.publish(&pixels) {
            Err(ShmError::BadLayout(reason)) => {
                assert!(
                    reason.contains("frame_pixel_bytes"),
                    "错误信息应指出像素字节数: {reason}"
                );
            }
            other => panic!("长度 {wrong_len} 应当被拒，实际 {other:?}"),
        }
    }
    // 失败不改变 produced（§6.6）。
    assert_eq!(read_u64(seg.header(), 88), 0);
}

#[test]
fn create_rejects_out_of_range_config() {
    let tmp = TempPath::new("bad-config");
    let cases: Vec<(&str, SegmentConfig)> = vec![
        (
            "frame_pixel_bytes = 0",
            SegmentConfig {
                frame_pixel_bytes: 0,
                arena_slots: 0,
                arena_slot_bytes: 0,
            },
        ),
        (
            "frame_pixel_bytes 超过 11 MB 配额",
            SegmentConfig {
                frame_pixel_bytes: 12 * 1024 * 1024,
                arena_slots: 0,
                arena_slot_bytes: 0,
            },
        ),
        (
            "arena_slots 不在 16..=32",
            SegmentConfig {
                frame_pixel_bytes: 64,
                arena_slots: 10,
                arena_slot_bytes: 64,
            },
        ),
        (
            "arena_slots 为 0 但给了 arena_slot_bytes",
            SegmentConfig {
                frame_pixel_bytes: 64,
                arena_slots: 0,
                arena_slot_bytes: 64,
            },
        ),
        (
            "arena_slot_bytes 未 64 对齐",
            SegmentConfig {
                frame_pixel_bytes: 64,
                arena_slots: 16,
                arena_slot_bytes: 100,
            },
        ),
        (
            "arena_slot_bytes 超过 1 MB",
            SegmentConfig {
                frame_pixel_bytes: 64,
                arena_slots: 16,
                arena_slot_bytes: 2 * 1024 * 1024,
            },
        ),
    ];

    for (label, config) in cases {
        match Segment::create(tmp.path(), config, 1) {
            Err(ShmError::BadLayout(_)) => {}
            other => panic!("{label} 应当返回 BadLayout，实际 {other:?}"),
        }
        assert!(!tmp.path().exists(), "{label} 被拒后不得留下段文件");
    }
}

#[test]
fn open_rejects_bad_magic() {
    let tmp = TempPath::new("bad-magic");
    let mut bytes = segment_bytes(tmp.path(), 64, 1);
    bytes[0..8].copy_from_slice(b"NOTSHMMG");
    write_segment(tmp.path(), &bytes);
    match Segment::open(tmp.path()) {
        Err(ShmError::BadMagic) => {}
        other => panic!("坏 magic 应当返回 BadMagic，实际 {other:?}"),
    }
}

#[test]
fn open_rejects_bad_abi() {
    let tmp = TempPath::new("bad-abi");
    let mut bytes = segment_bytes(tmp.path(), 64, 1);
    bytes[8..12].copy_from_slice(&2u32.to_le_bytes());
    write_segment(tmp.path(), &bytes);
    match Segment::open(tmp.path()) {
        Err(ShmError::BadAbi(version)) => assert_eq!(version, 2),
        other => panic!("坏 abi 应当返回 BadAbi(2)，实际 {other:?}"),
    }
}

#[test]
fn open_rejects_short_file() {
    let tmp = TempPath::new("short");
    // 64 字节：放不下 128 字节 header。
    fs::write(tmp.path(), [0u8; 64]).expect("写短文件");
    match Segment::open(tmp.path()) {
        Err(ShmError::BadHeader(reason)) => {
            assert!(reason.contains("放不下"), "错误信息: {reason}");
        }
        other => panic!("短文件应当返回 BadHeader，实际 {other:?}"),
    }

    // 空文件：同样在 mmap 之前就被拒（不能让 MmapMut 去 map 0 字节）。
    let empty = TempPath::new("empty");
    fs::write(empty.path(), []).expect("写空文件");
    match Segment::open(empty.path()) {
        Err(ShmError::BadHeader(_)) => {}
        other => panic!("空文件应当返回 BadHeader，实际 {other:?}"),
    }
}

#[test]
fn open_rejects_inconsistent_header_and_ranges() {
    // total_bytes 与文件长度不一致 → BadHeader。
    {
        let tmp = TempPath::new("bad-total");
        let mut bytes = segment_bytes(tmp.path(), 64, 1);
        let total = read_u64(&bytes, 16);
        bytes[16..24].copy_from_slice(&(total + 64).to_le_bytes());
        write_segment(tmp.path(), &bytes);
        match Segment::open(tmp.path()) {
            Err(ShmError::BadHeader(reason)) => assert!(reason.contains("total_bytes"), "{reason}"),
            other => panic!("total_bytes 不一致应当返回 BadHeader，实际 {other:?}"),
        }
    }

    // frame_slot_stride 不等于 align64(16 + pixel) → BadLayout。
    {
        let tmp = TempPath::new("bad-stride");
        let mut bytes = segment_bytes(tmp.path(), 64, 1);
        bytes[56..64].copy_from_slice(&64u64.to_le_bytes());
        write_segment(tmp.path(), &bytes);
        match Segment::open(tmp.path()) {
            Err(ShmError::BadLayout(reason)) => {
                assert!(reason.contains("frame_slot_stride"), "{reason}");
            }
            other => panic!("坏 stride 应当返回 BadLayout，实际 {other:?}"),
        }
    }

    // frame_bytes 超出段长（region 越界）→ BadLayout。
    {
        let tmp = TempPath::new("bad-frame-range");
        let mut bytes = segment_bytes(tmp.path(), 64, 1);
        bytes[40..48].copy_from_slice(&(1u64 << 40).to_le_bytes());
        write_segment(tmp.path(), &bytes);
        match Segment::open(tmp.path()) {
            Err(ShmError::BadLayout(_)) => {}
            other => panic!("帧环越界应当返回 BadLayout，实际 {other:?}"),
        }
    }

    // header_bytes 不是 128 → BadHeader。
    {
        let tmp = TempPath::new("bad-header-bytes");
        let mut bytes = segment_bytes(tmp.path(), 64, 1);
        bytes[12..16].copy_from_slice(&256u32.to_le_bytes());
        write_segment(tmp.path(), &bytes);
        match Segment::open(tmp.path()) {
            Err(ShmError::BadHeader(reason)) => {
                assert!(reason.contains("header_bytes"), "{reason}");
            }
            other => panic!("header_bytes 不符应当返回 BadHeader，实际 {other:?}"),
        }
    }

    // arena 未启用却留着 arena 字段 → BadLayout。
    {
        let tmp = TempPath::new("bad-arena");
        let mut bytes = segment_bytes(tmp.path(), 64, 1);
        bytes[72..80].copy_from_slice(&128u64.to_le_bytes());
        write_segment(tmp.path(), &bytes);
        match Segment::open(tmp.path()) {
            Err(ShmError::BadLayout(_)) => {}
            other => panic!("arena_slots = 0 但有 arena_bytes 应当返回 BadLayout，实际 {other:?}"),
        }
    }
}

#[test]
fn odd_slot_seq_is_discarded_and_even_seq_recovers() {
    let tmp = TempPath::new("odd-seq");
    let pixel_bytes = 48u32;
    // 用真实建段造 header + 段长，再按 §5 / §6 的布局把「生产者写到一半」写进文件：
    // 槽 1 的 seq 为奇数 = 写入中，consumer.latest() 必须丢弃；恢复成偶数后同一帧可读。
    let mut bytes = segment_bytes(tmp.path(), pixel_bytes, 5);
    let frame_offset = read_u64(&bytes, 32);
    let stride = read_u64(&bytes, 56);
    let slot1_base = frame_offset + stride;
    let slot1_seq_offset = slot1_base as usize;
    let slot1_pixel_offset = (slot1_base + SLOT_HEADER_BYTES) as usize;
    let pixels: Vec<u8> = (0..pixel_bytes as u8)
        .map(|byte| byte.wrapping_add(9))
        .collect();
    bytes[slot1_pixel_offset..slot1_pixel_offset + pixel_bytes as usize].copy_from_slice(&pixels);
    // produced = (frame_seq 2 << 2) | slot 1；槽 1 的 seq = 3（奇数 = 写入中）。
    bytes[88..96].copy_from_slice(&((2u64 << 2) | 1).to_le_bytes());
    bytes[slot1_seq_offset..slot1_seq_offset + 8].copy_from_slice(&3u64.to_le_bytes());
    write_segment(tmp.path(), &bytes);

    let seg_odd = Segment::open(tmp.path()).expect("attach 段");
    let consumer_odd = Consumer::new(&seg_odd, 7002);
    assert!(
        consumer_odd.latest().is_none(),
        "槽 seq 为奇数（写入中）必须丢弃，不能返回半帧"
    );
    drop(seg_odd);

    // seq 恢复成偶数（4）后同一帧重新可读，且不重试 / 不崩溃。
    let mut even = bytes.clone();
    even[slot1_seq_offset..slot1_seq_offset + 8].copy_from_slice(&4u64.to_le_bytes());
    write_segment(tmp.path(), &even);
    let seg_even = Segment::open(tmp.path()).expect("再次 attach");
    let consumer_even = Consumer::new(&seg_even, 7003);
    let frame = consumer_even.latest().expect("偶数 seq 应当可读");
    assert_eq!(frame.seq, 2);
    assert_eq!(frame.slot, 1);
    assert_eq!(frame.pixels, pixels, "读到的仍是第 2 帧的像素");
}

#[cfg(unix)]
#[test]
fn segment_file_is_private_on_unix() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempPath::new("perms");
    let _seg = new_segment(tmp.path(), 64, 1);
    let mode = fs::metadata(tmp.path())
        .expect("段文件 metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "Unix 上段文件必须是 0600（§4.2）");
}

#[test]
fn consumer_latest_on_segment_without_frames_is_none() {
    let tmp = TempPath::new("no-frames");
    let seg = new_segment(tmp.path(), 16, 2);
    let consumer = Consumer::new(&seg, 3);
    for _ in 0..4 {
        assert!(consumer.latest().is_none(), "没有帧时不返回任何内容");
    }
}

// ---------------------------------------------------------------------------
// §4.4 生命周期：创建者 Drop 删段、attach 不删、删除失败不 panic
// ---------------------------------------------------------------------------

#[test]
fn create_drop_removes_segment_file() {
    let tmp = TempPath::new("drop-create");
    let seg = new_segment(tmp.path(), 64, 1);
    assert_eq!(seg.path(), tmp.path());
    assert!(tmp.path().is_file(), "create 之后段文件必须在盘上");
    drop(seg);
    assert!(
        !tmp.path().exists(),
        "创建者 Drop：先 unmap 再删段文件（§4.4）"
    );
}

#[test]
fn open_drop_keeps_segment_file() {
    let tmp = TempPath::new("drop-open");
    let owner = new_segment(tmp.path(), 64, 1);
    let attached = Segment::open(tmp.path()).expect("attach 段");
    assert_eq!(attached.path(), tmp.path());
    drop(attached);
    assert!(
        tmp.path().is_file(),
        "open 出来的 Segment 只是 attach，Drop 不得删段（§4.4）"
    );
    drop(owner);
    assert!(!tmp.path().exists(), "段文件的删除只由创建者负责");
}

#[test]
fn remove_file_best_effort_ignores_missing_path() {
    let tmp = TempPath::new("remove-missing");
    assert!(!tmp.path().exists());
    Segment::remove_file_best_effort(tmp.path());
    assert!(!tmp.path().exists());
}

#[test]
fn remove_file_while_another_mapping_holds_is_not_panic() {
    let tmp = TempPath::new("remove-mapped");
    let owner = new_segment(tmp.path(), 64, 1);
    let attached = Segment::open(tmp.path()).expect("attach 第二份映射");
    // 创建者 Drop：本进程内还有第二份映射。§4.4 只要求「删除拿不到就留给下次启动、绝不 panic」：
    // 老 Windows 上 DeleteFile 会失败（ERROR_USER_MAPPED_FILE，删除留给下次启动）；
    // Unix 上 unlink 不依赖映射，路径立刻消失；新 Windows 的 POSIX delete 语义同样立即 unlink。
    // 两种结果都合法，测试钉住「不 panic + 已建立的映射仍然可用」。
    drop(owner);

    if tmp.path().exists() {
        assert!(
            tmp.path().is_file(),
            "删除失败时段文件必须原样保留（§4.4）"
        );
        drop(attached);
        fs::remove_file(tmp.path()).expect("最后一份映射释放后应当可以删段");
        assert!(!tmp.path().exists());
    } else {
        // 路径已消失：已建立的映射仍必须能读（unlink 只摘目录项，不动 inode / 段内容）。
        assert_eq!(
            &attached.header()[0..8],
            b"TDEGSHM\0",
            "段被 unlink 后已有映射仍可读（§4.4）"
        );
        drop(attached);
    }
}

#[test]
fn remove_file_best_effort_ignores_delete_failure() {
    let tmp = TempPath::new("remove-failure");
    let nested = tmp.path().join("not-a-file");
    fs::create_dir_all(&nested).expect("建目录");
    // remove_file 对目录在 Windows（拒绝访问）与 Unix（EISDIR）都会失败：
    // remove_file_best_effort 必须静默忽略，不 panic、不阻断调用方（§4.4）。
    Segment::remove_file_best_effort(&nested);
    assert!(nested.is_dir(), "删除失败时调用方看到的文件系统状态不变");
    fs::remove_dir_all(tmp.path()).expect("清掉测试目录");
}
