//! 播放层共享类型：视频帧、媒体类型、播放事件、字幕条目。
//!
//! 这些类型与具体解码后端无关，ffmpeg_player / playback / app::media 都从这里引用。

use std::sync::Arc;

use eframe::egui::ColorImage;

/// A CPU-side RGBA frame ready for upload to an egui texture.
///
/// Frames carry straight-alpha RGBA; opaque video frames come back with
/// alpha = 255, so the pixels are already premultiplied for egui and no per-pixel
/// alpha multiply is needed on the UI thread.
#[derive(Clone)]
pub struct VideoFrame {
    /// 像素用 `Arc` 共享：播放器留一份句柄，egui 上传完纹理放掉引用后可以原地复用
    /// 缓冲，避免每帧重新分配一块 1080p ≈ 8MB 的内存。
    pub image: Arc<ColorImage>,
    /// 这一帧是否复用了已有像素缓冲（`TD_MEDIA_PERF` 探针统计用）。
    pub buffer_reused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Video,
    Audio,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerEvent {
    EndOfStream,
    Error(String),
    Buffering(i32),
    PositionMs(i64),
    DurationMs(i64),
    VideoSize(i32, i32),
    /// 只提示、不改变播放状态的说明（例如「跳转的位置还没下载完」）。
    Notice(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleCue {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

/// ASS 字幕渲染线程产出的叠加层更新：`image = None` 表示当前时刻没有需要显示的 ASS 字幕
/// （或切到了非 ASS 轨 / 关闭字幕），查看器应把上一帧叠加层纹理撤掉。
///
/// `image` 是预乘 alpha 的 RGBA（`ColorImage` 的约定），按视频帧同样的矩形盖在画面上。
#[derive(Clone)]
pub struct SubtitleOverlayUpdate {
    pub serial: u64,
    pub image: Option<Arc<ColorImage>>,
}
/// 按播放位置挑当前该显示的字幕（纯函数，便于单测）。
pub fn active_subtitle(cues: &[SubtitleCue], position_ms: i64) -> Option<&str> {
    cues.iter()
        .rev()
        .find(|cue| {
            cue.start_ms <= position_ms && position_ms < cue.end_ms && !cue.text.trim().is_empty()
        })
        .map(|cue| cue.text.as_str())
}
