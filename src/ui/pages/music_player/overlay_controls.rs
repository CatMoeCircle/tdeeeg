//! 大播放器 overlay 的控件与配色：播放键、控制行、音量弹层、状态区与面板底色。

use super::state::MusicPlayerState;
use super::types::RepeatMode;
use super::with_alpha;
use crate::theme;
use crate::ui::components::icons;
use eframe::egui;
use eframe::egui::{Color32, Pos2, Rect, Vec2};

/// 面板玻璃面色：bg-white/85 dark:bg-gray-900/85 + backdrop-blur-2xl。
pub(super) fn overlay_panel_fill() -> Color32 {
    theme::glass_surface()
}

/// ring-1 ring-black/5 dark:ring-white/10。
pub(super) fn overlay_ring() -> Color32 {
    with_alpha(
        theme::text_primary(),
        if theme::is_dark() { 0.10 } else { 0.05 },
    )
}

/// shadow-[0_24px_64px_-16px_rgba(15,23,42,0.45)]（egui spread 不支持负值）。
pub(super) fn overlay_shadow() -> egui::epaint::Shadow {
    egui::epaint::Shadow {
        offset: [0, 24],
        blur: 64,
        spread: 0,
        color: Color32::from_black_alpha(115),
    }
}

/// 窄屏（抽屉 / 单栏）滚出原播放器后顶部紧凑条高度：44pt 封面 + 上下各 10pt。
pub(super) const NARROW_COMPACT_BAR_H: f32 = 64.0;
/// 判断整块展开控件是否已经离开顶部的容差（pt）。
const NARROW_SCROLL_TOP_EPS: f32 = 0.5;
/// 展开态给播放列表至少预留的高度（表头 41 + 约一行曲目）。
pub(super) const NARROW_MIN_LIST_H: f32 = 96.0;
/// `overlay_left` 单栏顶部内距（pt-2 = 8）。
const NARROW_LEFT_TOP_PAD: f32 = 8.0;
/// `overlay_left` 封面下方固定内容高度：mt-5(20)+标题 22+mt-1(4)+作者 18+pt-4(16)
/// +滑条 20+时间 16+pt-3(12)+控制行 64+间距 10。
const NARROW_LEFT_BELOW_COVER: f32 = 202.0;
/// 单栏大封面上下限（h-44 = 176 / 极矮窗口仍保证曲名与控制可见）。
const NARROW_COVER_MIN: f32 = 72.0;
const NARROW_COVER_MAX: f32 = 176.0;
/// 紧凑条右侧距与三个主控按钮尺寸（上一首 36 / 播放 40 / 下一首 36，间距 4）。
const NARROW_COMPACT_PAD_RIGHT: f32 = 12.0;
const NARROW_COMPACT_CONTROL_GAP: f32 = 4.0;
const NARROW_COMPACT_CONTROL_SIZES: [f32; 3] = [36.0, 40.0, 36.0];

/// 窄屏顶部播放器的两态高度与封面尺寸。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct NarrowOverlayLayout {
    pub(super) cover_size: f32,
    pub(super) expanded_h: f32,
    pub(super) collapsed_h: f32,
}

/// 窄屏布局：完整播放器作为页面头部，给下方列表留出至少 `NARROW_MIN_LIST_H`。
/// `expanded_h` 是原播放器内容的总高度，也是顶部紧凑条开始覆盖的滚动阈值。
pub(super) fn narrow_overlay_layout(
    panel_height: f32,
    header_h: f32,
    status_height: f32,
) -> NarrowOverlayLayout {
    let panel_height = panel_height.max(1.0);
    let avail_for_cover = panel_height
        - header_h
        - NARROW_LEFT_TOP_PAD
        - NARROW_LEFT_BELOW_COVER
        - status_height
        - NARROW_MIN_LIST_H;
    let cover_size = avail_for_cover.clamp(NARROW_COVER_MIN, NARROW_COVER_MAX);
    let full_expanded_h =
        header_h + NARROW_LEFT_TOP_PAD + cover_size + NARROW_LEFT_BELOW_COVER + status_height;
    // 极矮窗口下至少保留一条可滚动列表；展开内容由裁剪矩形收口，不把列表挤成 0。
    let expanded_h =
        full_expanded_h.min((panel_height - NARROW_MIN_LIST_H).max(NARROW_COMPACT_BAR_H + 1.0));
    let collapsed_h = NARROW_COMPACT_BAR_H.min(panel_height);
    NarrowOverlayLayout {
        cover_size,
        expanded_h,
        collapsed_h,
    }
}

/// 顶部紧凑条仅在原播放器整块控件都滚出顶部后出现；往回滚到它重新入画面前就隐藏。
/// 这只控制覆盖条的可见性，不改变滚动内容的高度或视口尺寸。
pub(super) fn narrow_compact_visible(scroll_offset: f32, expanded_h: f32) -> bool {
    scroll_offset.is_finite()
        && expanded_h.is_finite()
        && scroll_offset >= expanded_h.max(0.0) - NARROW_SCROLL_TOP_EPS
}

/// 紧凑条右侧三个主控按钮：上一首 / 播放暂停 / 下一首，贴右缘水平居中。
pub(super) fn narrow_compact_controls(bar: Rect) -> [Rect; 3] {
    let total = NARROW_COMPACT_CONTROL_SIZES.iter().sum::<f32>() + NARROW_COMPACT_CONTROL_GAP * 2.0;
    let mut x = bar.right() - NARROW_COMPACT_PAD_RIGHT - total;
    let center_y = bar.center().y;
    std::array::from_fn(|index| {
        let size = NARROW_COMPACT_CONTROL_SIZES[index];
        let rect = Rect::from_center_size(Pos2::new(x + size * 0.5, center_y), Vec2::splat(size));
        x += size + NARROW_COMPACT_CONTROL_GAP;
        rect
    })
}

/// 紧凑条左侧可点击展开区：封面 + 曲名 / 作者，右缘停在上一首按钮之前。
pub(super) fn narrow_compact_info_rect(bar: Rect) -> Rect {
    let controls = narrow_compact_controls(bar);
    Rect::from_min_max(
        Pos2::new(bar.left(), bar.top()),
        Pos2::new((controls[0].left() - 4.0).max(bar.left()), bar.bottom()),
    )
}

/// 左栏封面下方的状态区高度：只剩错误文案。下载进度已经并进播放进度条的缓存段，
/// 不再单独占一行，所以这里不能再为下载预留 28pt。
pub(super) fn overlay_status_height(state: &MusicPlayerState) -> f32 {
    if state.last_error.is_some() {
        30.0
    } else {
        0.0
    }
}

pub(super) fn control_buttons(row: Rect) -> [Rect; 5] {
    let sizes = [40.0, 44.0, 64.0, 44.0, 40.0];
    let mut x = row.center().x - 136.0;
    std::array::from_fn(|index| {
        let size = sizes[index];
        let button =
            Rect::from_center_size(Pos2::new(x + size * 0.5, row.center().y), Vec2::splat(size));
        x += size + 10.0;
        button
    })
}

/// 音量弹层尺寸（外框 + 116 滑条 + 百分比）：宽 148 / 首帧估算高 55。
pub(super) const VOLUME_POPUP_W: f32 = 148.0;
pub(super) const VOLUME_POPUP_H: f32 = 55.0;
/// 按钮与弹层之间的过渡带：判定 hover 时外扩，鼠标穿过缝隙不会「两边都不沾」。
const VOLUME_HOVER_PAD: f32 = 8.0;

/// 音量弹层位置：底边贴住按钮上沿（不留死区），水平以按钮为中心并夹在左栏内。
pub(super) fn volume_popup_rect(button: Rect, size: Vec2, bounds: Rect) -> Rect {
    let min_left = bounds.left() + 8.0;
    let max_left = (bounds.right() - size.x - 8.0).max(min_left);
    let x = (button.center().x - size.x * 0.5).clamp(min_left, max_left);
    // 底边 = button.top()：中间没有「按钮 hover 不到、弹层也 hover 不到」的缝隙。
    let y = button.top() - size.y;
    Rect::from_min_size(Pos2::new(x, y), size)
}

/// 音量弹层的 hover 判定区：按钮 ∪ 真实弹层 rect，并外扩 [VOLUME_HOVER_PAD]。
///
/// 5pt 处，指针移到缝里两区都不认，会立刻把 `volume_active` 置 false 把弹层关掉，
/// 音量条根本拖不到。用 union + 外扩把这条缝和斜向移动的轨迹一起包住。
pub(super) fn volume_hover_zone(button: Rect, popup: Rect) -> Rect {
    button.union(popup).expand(VOLUME_HOVER_PAD)
}

pub(super) fn overlay_time(seconds: f32) -> String {
    let seconds = seconds.max(0.0).floor() as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub(super) fn repeat_icon(mode: RepeatMode) -> icons::Icon {
    match mode {
        RepeatMode::None => icons::Icon::ListOrdered,
        RepeatMode::One => icons::Icon::Repeat1,
        RepeatMode::All => icons::Icon::Repeat,
        RepeatMode::Shuffle => icons::Icon::Shuffle,
    }
}

pub(super) fn volume_icon(volume: f32) -> icons::Icon {
    if volume <= 0.001 {
        icons::Icon::VolumeX
    } else if volume > 0.5 {
        icons::Icon::Volume2
    } else {
        icons::Icon::Volume1
    }
}
