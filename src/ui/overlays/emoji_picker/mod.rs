//! 表情 / 贴纸 / GIF 选择器（按职责拆成 metrics / model / paint / media / skin）。
//!
//! 公开路径保持不变：本模块按原路径再导出条目，
//! 因此 `crate::ui::overlays::emoji_picker::X::Foo` / `X::foo()` 照旧可用。

mod media;
mod media_gif;
mod media_sticker;
mod metrics;
mod model;
mod paint;
mod skin;
#[cfg(test)]
mod tests;

/// Sticker / GIF pane contracts (data + actions + pure layout).
///
/// 现有 picker 只画 Unicode emoji 与 custom emoji；regular sticker 和 GIF
/// (saved animations) 需要 host 侧提供 TDLib 元数据与本地文件状态。这里只定义
/// host → picker 的契约，不引用 App/Settings/Store，也不改现有 `show_overlay`
/// 行为：
///
/// 1. host 发 `getInstalledStickerSets(stickerTypeRegular)` /
///    `getTrendingStickerSets` → `Vec<StickerSetContract>`；
/// 2. host 对选中的 set 发 `getStickerSet(set_id)` → `Vec<StickerContract>`
///    （`file_id` 用于 `downloadFile` / `updateFile`，`cache` 由 host 每帧从
///    下载调度器同步）；
/// 3. host 发 `getSavedAnimations` / `searchAnimations` → `Vec<GifContract>`；
/// 4. host 实现 `MediaTileRenderer`（TGS → lottie-player，WebP → image，
///    WebM/GIF → 视频管线），picker 只负责格子布局与占位。
///
/// 等 shared wiring（app.rs 字段 / updates.rs 路由 / ui_bridge 胶水）落地后，
/// host 拿 `MediaPaneState` 逐帧调这些纯函数即可，无需再改 picker 的数据模型。
pub mod media_contract;

pub use metrics::{
    mobile_sheet_height, placement, CustomEmoji, CustomEmojiGroup, Host, Placement, TailSide,
    COLUMNS, MAX_PANEL_HEIGHT, MAX_RECENT, PANEL_PADDING, RADIUS, SEARCH_BOX_HEIGHT,
    SEARCH_DEBOUNCE, SEARCH_ROW_HEIGHT, TOOLBAR_HEIGHT,
};
pub use model::{Action, CustomEmojiRenderer, OpenAnim, PickerOptions, PickerState, SearchResults};
pub use paint::{show, show_overlay};
