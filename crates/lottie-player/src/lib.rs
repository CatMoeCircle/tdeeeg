//! tlottie 播放运行时（独立实现；Lottie 格式参考 lottie-web / rlottie，MIT License，见 THIRD_PARTY.md）。
//!
//! 面向客户端（后续接入 tdeeeg）的动画播放层，负责：
//! - 内容寻址缓存：同一份 Lottie/TGS 只解析一次；已渲染帧按 (动画, 分辨率, 帧号) 缓存，
//!   带字节预算的 LRU 淘汰；渲染器（CPURenderer，含光栅化 scratch）也做小容量复用；
//! - 自动分辨率：调用方给控件逻辑尺寸 + DPI 缩放，播放器按全局最大分辨率自动吸附到 8px 网格；
//! - 全局限制：最大帧率 / 最大分辨率（AnimCache 持有，所有播放器共享）；
//! - 单帧光栅化：FrameRenderer（无播放状态，批量出图 / 缩略图 / GIF，CLI 工具复用同一实现）；
//! - 播放控制：定帧播放（按源帧量化，实时推进，受帧率上限节流）、正放/倒放、指定帧播放、
//!   停止帧、循环/单次、手动步进、单帧显示（只显示一帧，不推进时钟）。
//!
//! 设计约束：
//! - tlottie 渲染是单线程同步的，本库不做内部线程；调用方自行决定 worker 数量；
//! - AnimCache 内含 CPURenderer（tlottie 的 scratch 缓冲），不实现 Send/Sync，
//!   因此播放器按单线程 UI 使用（egui 主线程场景）；渲染出来的 FrameRef 可自由跨线程传递。
//!
//! 典型用法（egui 每帧调用）：
//! 1. cache = AnimCache::new(GlobalLimits { max_fps: 60, max_size: 512 }, 64MB);
//! 2. source = cache.load(tgs_bytes)?;
//! 3. player = Player::new(cache, source);
//! 4. player.set_display(widget_w, widget_h, pixels_per_point);
//! 5. 每帧 dt 后调用 tick = player.advance(dt)；tick.changed 时 player.render() 上传纹理。

mod cache;
pub mod decode;
mod dice;
mod pixel;
mod player;
pub mod render;
mod source;

pub use cache::{AnimCache, CacheStats, FrameRef};
pub use dice::merge_reels;
pub use player::{Player, Tick};
pub use render::{render_frame_pixels, FrameRenderer};
pub use source::{AnimSource, GlobalLimits};

/// 库统一错误类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnimError {
    /// gzip / 输入解码失败。
    Decode(String),
    /// Lottie JSON 解析失败。
    Parse(String),
    /// 渲染失败（尺寸、资源限制等）。
    Render(String),
}

impl std::fmt::Display for AnimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AnimError::Decode(message) => write!(f, "解码失败: {message}"),
            AnimError::Parse(message) => write!(f, "解析失败: {message}"),
            AnimError::Render(message) => write!(f, "渲染失败: {message}"),
        }
    }
}

impl std::error::Error for AnimError {}

pub type Result<T> = std::result::Result<T, AnimError>;
