//! 视频壁纸的 FFmpeg 兜底解码：进程内 libav*（Windows 为随 exe 分发的共享 DLL）。
//!
//! 之前这里起外部 `ffmpeg.exe` 子进程读 rawvideo；现在直接用与查看器相同的
//! [`FFmpegPlayer`]：解封装、选流、硬解优先（Windows D3D11VA，失败自动降级软解）、
//! 按 pts 控速和循环播放都由它负责，本文件只把最新一帧送进壁纸通道。
//!
//! Media Foundation 仍是主路径（系统解码器）；它打不开的编码 / 容器才走到这里。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::Duration;

use eframe::egui::Context;

use super::video_wallpaper::VideoMsg;
use crate::tdlib::media::ffmpeg_decoder::Demuxer;
use crate::tdlib::media::ffmpeg_player::FFmpegPlayer;
use crate::tdlib::media::hdr;
use crate::tdlib::media::types::{MediaKind, PlayerEvent};

/// 解码上限：和 Media Foundation 路径保持一致。
const MAX_DIM: u32 = 1600;

/// 没有新帧时的轮询间隔；有帧时靠 `request_repaint` 立刻返回。
const IDLE_POLL: Duration = Duration::from_millis(4);

/// FFmpeg 已经链接进主程序（Windows 是共享 DLL）：只要进程能启动，兜底链路就可用。
pub fn available() -> bool {
    true
}

/// 按源分辨率算输出尺寸：长边不超过 [MAX_DIM]，宽高取偶数（YUV 4:2:0 要求）。
fn output_size(path: &Path) -> Option<(u32, u32)> {
    let url = path.to_string_lossy();
    let demuxer = Demuxer::open(&url).ok()?;
    let index = demuxer.video_stream_index()?;
    let params = demuxer.stream_parameters(index)?;
    if params.is_null() {
        return None;
    }
    let (src_w, src_h) = unsafe { ((*params).width, (*params).height) };
    if src_w <= 0 || src_h <= 0 {
        return None;
    }
    let (src_w, src_h) = (src_w as u32, src_h as u32);
    let scale = (MAX_DIM as f32 / src_w.max(src_h) as f32).min(1.0);
    let w = (((src_w as f32 * scale) as u32) / 2 * 2).max(2);
    let h = (((src_h as f32 * scale) as u32) / 2 * 2).max(2);
    Some((w, h))
}

pub fn run(
    path: &Path,
    tx: &SyncSender<VideoMsg>,
    stop: &AtomicBool,
    ctx: &Context,
) -> Result<(), String> {
    let mut player = FFmpegPlayer::new(MediaKind::Video, Path::new(""))?;
    // 缩放交给 sws（查看器同一套输出尺寸协商）；探不出尺寸就按源码分辨率输出。
    if let Some((w, h)) = output_size(path) {
        player.set_output_size(w, h)?;
    } else if std::env::var_os("TD_TRACE").is_some() {
        eprintln!("[wallpaper] 读不出视频分辨率，按源码分辨率输出：{path:?}");
    }
    player.set_loop(true);
    player.load(&path.to_string_lossy())?;
    // 壁纸不出声：音频仍然解码（与查看器同一条管线），但增益压到 0。
    player.volume(0.0)?;
    player.play()?;

    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut failed = None;
        for event in player.poll() {
            if let PlayerEvent::Error(error) = event {
                failed = Some(error);
            }
        }
        if let Some(error) = failed {
            return Err(error);
        }

        // HDR 源帧按与查看器相同的 CPU 色调映射退回 SDR 再上普通纹理；
        // SDR 源仍走原来的直接 RGBA 帧。
        let image = if player.hdr_info().is_some() {
            player
                .take_hdr_frame()
                .map(|frame| hdr::map_frame_to_sdr(&frame))
        } else {
            player
                .pull_frame()
                .map(|frame| frame.image.as_ref().clone())
        };
        if let Some(image) = image {
            // 通道只有 2 帧深：UI 跟不上就丢帧，不阻塞解码线程。
            match tx.try_send(VideoMsg::Frame(image)) {
                Ok(()) => {
                    // 首帧已经交给壁纸 UI：此时才让播放器开始走时钟。
                    player.mark_frame_presented();
                    ctx.request_repaint();
                }
                Err(TrySendError::Full(_)) => {}
                Err(TrySendError::Disconnected(_)) => return Ok(()),
            }
        } else {
            std::thread::sleep(IDLE_POLL);
        }
    }
}
