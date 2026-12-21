//! Web-aligned native media viewer overlays.
//!
//! Two additive entry points share the same visual language:
//! - [`show`] draws the fullscreen video/audio stage and floating playback controls;
//!   the caller uploads GStreamer appsink frames as an egui texture.
//! - [`show_image`] draws photos with fit / zoom / pan and previous/next navigation.
//!   It is additive, so the existing video call site stays source-compatible.
//!
//! Both overlays keep the fullscreen backdrop and the 3-second idle auto-hide, and
//! consume each keyboard shortcut exactly once per frame.
//!
//! 模块按职责拆分，对外路径为 `crate::ui::overlays::media_viewer`：
//! `state` 视图快照与动作 / `paint` 舞台绘制 / `toolbar` 浮动控制条与控件 /
//! `gesture` 缩放平移手势换算 / `tests` 单测。

mod gesture;
mod immersive;
mod paint;
mod state;
mod toolbar;

pub use paint::{show, show_image};
pub use state::{
    Action, AlbumMediaKind, ImageAction, ImageAlbum, ImageAlbumItem, ImageView, ImageViewerState,
    Quality, View, ViewerState, MAX_ZOOM, MIN_ZOOM,
};
