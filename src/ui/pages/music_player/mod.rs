//! 纯音频音乐播放器状态与 rodio 后端。
//!
//! 这里不依赖 app/store/settings/tdlib：调用方把 TDLib 的 file 对象转换成
//! MusicTrack，并在 updateFile/file 下载完成时调用 on_file_downloaded。
//! 播放位置以 rodio 的音频时钟为准；等待下载时不会用 UI 时钟伪造进度。
//!
//! 本文件按职责拆成子模块，模块路径保持 `music_player::` 不变：
//! types（公共类型）/ state（状态机）/ entry（列表入口）/ overlay（大播放器）
//! / overlay_controls（overlay 控件与配色）/ overlay_narrow（窄屏收起态）/ overlay_playlist（播放列表）
//! / cover（封面纹理缓存与洗色）/ slider（进度与音量条）/ backend（rodio 后端）/ tests（单测）。

use eframe::egui::Color32;

mod backend;
mod background;
mod cover;
mod entry;
mod overlay;
mod overlay_controls;
mod overlay_narrow;
mod overlay_playlist;
mod slider;
mod state;
mod types;

pub use backend::RodioBackend;
pub(crate) use entry::paint_music_cover;
pub use entry::{
    entry, entry_height, show_entry, MusicEntryData, MusicEntryOutcome, MusicEntryStyle,
};
// 几何 helper / 常量只给单测用（生产代码走 `entry::` 内部的同一实现），按 H2 用 cfg 隔离。
#[cfg(test)]
pub(crate) use entry::{
    entry_hit_rect, entry_track_rect, STANDALONE_INSET, STANDALONE_RADIUS, STANDALONE_TRACK_H,
};
pub use overlay::show_overlay;
pub use state::MusicPlayerState;
// Android 后台音乐 worker / 系统媒体快照发布（桌面为空实现，见 background.rs）。
pub(crate) use background::{
    on_app_background, on_app_foreground, publish_now_playing, shutdown as shutdown_background,
    unpark as unpark_music_player, MusicParkGuard,
};
pub use types::{
    AudioBackend, AudioError, MusicContextAction, MusicDownload, MusicPlayerEvent, MusicTrack,
    RepeatMode,
};

#[cfg(test)]
mod tests;

fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8)
}
