//! 流式 seek 探针（开发自测）：用模拟 TDLib 单窗口下载的 ByteSource + 真实
//! FFmpeg，验证「seek 到未缓存位置」不会和旧 HTTP 读互相取消窗口。
//!
//!     cargo run --example stream_seek_probe -- [video.mp4]
//!
//! 不传视频时会用 FFMPEG_EXE（或 FFmpeg 开发包自带的 CLI）现场生成一段 60 秒 MP4。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tdeeeg_lib::tdlib::media::ffmpeg_player::FFmpegPlayer;
use tdeeeg_lib::tdlib::media::types::{MediaKind, PlayerEvent};
use tdeeeg_lib::tdlib::media::range_server::RangeServer;
use tdeeeg_lib::tdlib::stream_source::{ByteSource, SourceError};

/// TDLib 单次 downloadFile 的窗口上限。
const WINDOW: u64 = 8 * 1024 * 1024;
/// 模拟的 TDLib 下载带宽。
const SPEED: f64 = 24.0 * 1024.0 * 1024.0;
const STEP: Duration = Duration::from_millis(10);

struct Inner {
    /// 当前 TDLib 下载窗口 (start, len)。
    request: Option<(u64, u64)>,
    /// 从窗口起点算起的连续已下载末尾（绝对偏移）。
    available_end: u64,
    cancelled: bool,
    downloads: u64,
}

/// 模拟 TDLib 的「同一文件只有一个下载窗口」语义：新请求替换旧窗口。
struct FakeSource {
    bytes: Vec<u8>,
    state: Mutex<Inner>,
    cv: Condvar,
}

impl FakeSource {
    fn new(bytes: Vec<u8>) -> Arc<Self> {
        let source = Arc::new(Self {
            bytes,
            state: Mutex::new(Inner {
                request: None,
                available_end: 0,
                cancelled: false,
                downloads: 0,
            }),
            cv: Condvar::new(),
        });
        let worker = Arc::clone(&source);
        std::thread::spawn(move || loop {
            let mut state = worker.state.lock().unwrap();
            if state.cancelled {
                return;
            }
            let Some((start, limit)) = state.request else {
                let _ = worker
                    .cv
                    .wait_timeout(state, Duration::from_millis(20))
                    .unwrap();
                continue;
            };
            let end = (start + limit).min(worker.bytes.len() as u64);
            if state.available_end < end {
                let step = (SPEED * STEP.as_secs_f64()) as u64;
                state.available_end = (state.available_end + step).min(end);
                worker.cv.notify_all();
                drop(state);
                std::thread::sleep(STEP);
            } else {
                let _ = worker
                    .cv
                    .wait_timeout(state, Duration::from_millis(20))
                    .unwrap();
            }
        });
        source
    }

    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    /// 模拟 downloadFile(offset, limit)：替换窗口并从 offset 重新开始下载。
    fn request_window(&self, offset: u64) -> (u64, u64) {
        let mut state = self.state.lock().unwrap();
        let start = offset.min(self.len().saturating_sub(1));
        let limit = WINDOW.min(self.len() - start).max(1);
        if state.request != Some((start, limit)) {
            state.downloads += 1;
            if std::env::var_os("SEEK_PROBE_LOG").is_some() {
                eprintln!("[fake] window start={start} limit={limit}");
            }
        }
        state.request = Some((start, limit));
        state.available_end = start;
        self.cv.notify_all();
        (start, limit)
    }

    fn read_impl(
        &self,
        offset: u64,
        buf: &mut [u8],
        abandoned: Option<&AtomicBool>,
    ) -> Result<usize, SourceError> {
        if buf.is_empty() || offset >= self.len() {
            return Ok(0);
        }
        let want = buf.len().min((self.len() - offset) as usize);
        let wanted_end = offset.saturating_add(want as u64).min(self.len());
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if abandoned.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return Err(SourceError::Abandoned);
            }
            if Instant::now() >= deadline {
                return Err(SourceError::Timeout(Duration::from_secs(30)));
            }
            let mut wait = false;
            let mut need_new_window = false;
            {
                let state = self.state.lock().unwrap();
                if state.cancelled {
                    return Err(SourceError::Cancelled);
                }
                match state.request {
                    Some((start, limit))
                        if start <= offset && offset < start.saturating_add(limit) =>
                    {
                        if state.available_end >= wanted_end {
                            let ready = (state.available_end - offset) as usize;
                            let count = ready.min(want);
                            buf[..count].copy_from_slice(
                                &self.bytes[offset as usize..offset as usize + count],
                            );
                            drop(state);
                            self.cv.notify_all();
                            return Ok(count);
                        }
                        if state.available_end < start.saturating_add(limit) {
                            // 当前窗口还在下载，等它推进。
                            wait = true;
                        } else {
                            // 当前窗口已经下完但不够读：模拟 TDLib 换新窗口。
                            need_new_window = true;
                        }
                    }
                    _ => need_new_window = true,
                }
            }
            if need_new_window {
                self.request_window(offset);
                continue;
            }
            if wait {
                let state = self.state.lock().unwrap();
                let _ = self.cv.wait_timeout(state, Duration::from_millis(10));
            }
        }
    }
}

impl ByteSource for FakeSource {
    fn len(&self) -> u64 {
        self.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, SourceError> {
        self.read_impl(offset, buf, None)
    }

    fn read_at_abandonable(
        &self,
        offset: u64,
        buf: &mut [u8],
        abandoned: &AtomicBool,
    ) -> Result<usize, SourceError> {
        self.read_impl(offset, buf, Some(abandoned))
    }

    fn cancel(&self) {
        let mut state = self.state.lock().unwrap();
        state.cancelled = true;
        self.cv.notify_all();
    }

    fn is_cancelled(&self) -> bool {
        self.state.lock().unwrap().cancelled
    }
}

fn ensure_video() -> PathBuf {
    if let Some(path) = std::env::args().nth(1) {
        return PathBuf::from(path);
    }
    let path = Path::new("target").join("seek-probe.mp4");
    if path.is_file() {
        return path;
    }
    let ffmpeg = std::env::var_os("FFMPEG_EXE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target/ffmpeg-win/current/bin/ffmpeg.exe"));
    assert!(
        ffmpeg.is_file(),
        "缺少生成测试视频的 ffmpeg.exe：设置 FFMPEG_EXE（FFmpeg 开发包自带 CLI）"
    );
    let status = std::process::Command::new(&ffmpeg)
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=30",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440",
            "-t",
            "60",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "30",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
        ])
        .arg(&path)
        .status()
        .expect("运行 ffmpeg 失败");
    assert!(status.success(), "ffmpeg 生成测试视频失败");
    path
}

fn main() {
    let video = ensure_video();
    // 第二个参数 direct：不经过 RangeServer，直接播本地文件，用于区分
    // 「GStreamer/容器 seek 问题」和「模拟 TDLib 传输问题」。
    let direct = std::env::args().nth(2).as_deref() == Some("direct");
    let runtime = tdeeeg_lib::paths::media_runtime_dir();
    let mut player = FFmpegPlayer::new(MediaKind::Video, &runtime).expect("FFmpeg");
    let (_source, _server) = if direct {
        let target = video.to_string_lossy().to_string();
        println!("video={} direct", target);
        player.load(&target).expect("load");
        (None, None)
    } else {
        let bytes = std::fs::read(&video).expect("读取测试视频失败");
        println!("video={} bytes={}", video.display(), bytes.len());
        let source = FakeSource::new(bytes);
        let server = RangeServer::with_concurrency(source.clone(), 2).expect("RangeServer");
        let uri = format!("{}/media", server.url());
        player.load(&uri).expect("load");
        (Some(source), Some(server))
    };
    player.volume(0.0).expect("volume");
    player.play().expect("play");

    let opened = Instant::now();
    let mut first_frame = None;
    while opened.elapsed() < Duration::from_secs(20) {
        if player.pull_frame().is_some() && first_frame.is_none() {
            first_frame = Some(opened.elapsed());
        }
        for event in player.poll() {
            if let PlayerEvent::Error(error) = event {
                panic!("首帧前 GStreamer 错误: {error}");
            }
        }
        if first_frame.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let first_frame = first_frame.expect("20 秒内没有首帧");
    let duration = player.duration_ms();
    println!("first_frame={first_frame:?} duration_ms={duration}");
    assert!(duration > 0, "没有读到时长");

    let mut worst = Duration::ZERO;
    for ratio in [0.5f64, 0.8, 0.2, 0.65] {
        let target = (duration as f64 * ratio) as i64;
        let seek_started = Instant::now();
        player.seek_ms(target).expect("seek");
        let mut got_frame = false;
        while seek_started.elapsed() < Duration::from_secs(12) {
            if player.pull_frame().is_some() {
                got_frame = true;
                break;
            }
            for event in player.poll() {
                if let PlayerEvent::Error(error) = event {
                    panic!("seek 后 GStreamer 错误: {error}");
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let elapsed = seek_started.elapsed();
        let position = player.position_ms();
        let downloads = _source
            .as_ref()
            .map(|source| source.state.lock().unwrap().downloads)
            .unwrap_or(0);
        println!(
            "seek ratio={ratio:.2} target_ms={target} first_frame={elapsed:?} position_ms={position} windows={downloads}"
        );
        assert!(got_frame, "seek 后 12 秒没有新帧");
        assert!(
            (position - target).abs() < 2000,
            "seek 落点偏差过大: position={position} target={target}"
        );
        worst = worst.max(elapsed);
    }
    println!("worst_first_frame_after_seek={worst:?}");
    assert!(
        worst < Duration::from_secs(6),
        "seek 到未缓存位置首帧超过 6 秒: {worst:?}"
    );
    player.stop().expect("stop");
    drop(_server);
    println!("PASS");
}
