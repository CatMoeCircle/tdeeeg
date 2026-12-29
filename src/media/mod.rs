//! Playback-facing media transport adapters.
//!
//! The crate root is intentionally untouched by this port, so the module is
//! mounted as `crate::tdlib::media`. [RangeServer] is also re-exported from
//! `crate::tdlib` for backend integrations.

#[cfg(target_os = "android")]
pub mod android_surface;
mod ass_render;
pub mod avatar_video;
pub mod ffmpeg_decoder;
pub mod ffmpeg_player;
pub mod hdr;
pub mod hdr_wgpu;
pub mod playback;
pub mod range_server;
pub mod sticker_frames;
pub mod sticker_inprocess;
pub mod sticker_video;
pub mod types;
pub mod video_surface;

pub use crate::tdlib::stream_source::{ByteSource, SourceError};
pub use range_server::RangeServer;
