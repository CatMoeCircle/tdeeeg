//! WebM 视频贴纸 / 动态 emoji 的播放入口：**只走进程内 FFmpeg**。
//!
//! 视频文件播放（查看器 / 壁纸）另有播放后端，和贴纸无关。
//! Telegram 的视频贴纸绝大多数带 alpha（本地 1254 份样本里 1033 份，82%），
//! alpha 存在 VP9 帧的 BlockAdditional 里；`avdec_vp9` 只输出 I420，
//! alpha 平面直接丢掉，所以贴纸强制走 FFmpeg 的 `libvpx-vp9` 解码器。
//!
//! [`super::sticker_frames`] 把整段解一次 → 图集纹理 → 播放只改 UV。一屏几十上百格
//! 也零解码开销。所链接的 FFmpeg 必须带 `libvpx-vp9`（Windows / Android 的精简构建包含）；
//! 没有时 [`supported()`] 返回 false：调用方不下载 WebM 本体，停在 TDLib 缩略图。

use std::path::Path;

use eframe::egui::{Color32, Rect, Ui};

/// 本机能不能播 WebM 视频贴纸：FFmpeg 的 libvpx-vp9 解码器在位。
pub fn supported() -> bool {
    super::sticker_frames::available()
}

/// 把 WebM 贴纸画进 rect；不可播放返回 false，由调用方画缩略图 / 占位。
pub fn paint(ui: &Ui, path: &Path, rect: Rect, tint: Color32) -> bool {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return false;
    }
    // 预解码图集；`Pending` 时先画缩略图。
    match super::sticker_frames::paint(ui, path, rect, tint) {
        super::sticker_frames::FramePaint::Painted => true,
        super::sticker_frames::FramePaint::Pending
        | super::sticker_frames::FramePaint::Unavailable => false,
    }
}

/// 滚动途中：只画已经出过帧的纹理，不推进、不拉帧、不要重绘。
pub fn paint_cached(ui: &Ui, path: &Path, rect: Rect) -> bool {
    super::sticker_frames::paint_cached(ui, path, rect)
}

/// 文件被替换 / 删除 / 校验失败：丢掉图集与失败缓存。
pub fn forget(path: &Path) {
    super::sticker_frames::forget(path);
}

/// 账号切换 / 缓存重置：丢掉全部纹理。
pub fn clear() {
    super::sticker_frames::clear();
}
