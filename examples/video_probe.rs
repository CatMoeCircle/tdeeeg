//! 视频管线探针（仅开发自测用）：预热后统计稳态出帧率与输出尺寸。
//! `TD_GST_CPU=1` 可对比 CPU 链路与 GPU 链路的开销。
//!
//!     cargo run --example video_probe -- <video path> [seconds]

use std::path::Path;
use std::time::{Duration, Instant};

use tdeeeg_lib::tdlib::media::types::PlayerEvent;
use tdeeeg_lib::tdlib::media::playback::{MediaSession, SessionKind};

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("用法: video_probe <video> [seconds]");
    let seconds: f32 = std::env::args()
        .nth(2)
        .and_then(|value| value.parse().ok())
        .unwrap_or(6.0);
    let runtime = tdeeeg_lib::paths::media_runtime_dir();
    let mut session = MediaSession::local(
        SessionKind::Video,
        0,
        "probe".to_owned(),
        Path::new(&path),
        &runtime,
    )
    .expect("打开视频失败");
    let _ = session.set_volume(0.0);
    session.set_output_size(1650, 928);

    // 预热：等第一帧 + 尺寸重协商稳定。
    let warm = Instant::now();
    let mut size = None;
    while warm.elapsed() < Duration::from_secs(3) {
        if let Some(frame) = session.pull_frame() {
            size = Some(frame.image.resolution());
        }
        for event in session.poll() {
            if let PlayerEvent::Error(error) = event {
                eprintln!("error: {error}");
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    let start = Instant::now();
    let mut frames = 0usize;
    let mut last_poll = Instant::now();
    while start.elapsed() < Duration::from_secs_f32(seconds) {
        if let Some(frame) = session.pull_frame() {
            frames += 1;
            size = Some(frame.image.resolution());
        }
        if last_poll.elapsed() >= Duration::from_millis(250) {
            last_poll = Instant::now();
            for event in session.poll() {
                if let PlayerEvent::Error(error) = event {
                    eprintln!("error: {error}");
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let elapsed = start.elapsed().as_secs_f32();
    println!(
        "frames={frames} fps={:.1} frame={size:?} output={:?}",
        frames as f32 / elapsed,
        session.output_size(),
    );
}
