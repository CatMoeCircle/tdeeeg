//! UI 层按职责拆分：
//!
//! - `components/`：可复用控件与绘制基元（widgets / icons / toast / emoji / 音乐 / AI 条…），不依赖页面
//! - `layout/`：窗口壳层（title_bar / side_nav / shell / splash / frost / backdrop / 视频壁纸）
//! - `overlays/`：前景层与弹窗（p0 / downloads / media_viewer / emoji_picker / account_menu / story_viewer）
//! - `pages/`：页面级 UI（message_view / chat_list / settings_* / login_* / profile / message/ 等）
//!
//! 本文件只放跨区域共享的常量与几何辅助；契约见 `docs/ui-action-contract.md`。

pub mod components;
pub mod layout;
pub mod overlays;
pub mod pages;

use eframe::egui::{self, Color32, RichText, Ui};

use crate::theme;

/// 左栏面板的右内边距（`Panel::left` 的 frame margin，分栏线前的留白）。
/// 左栏滚动区要跨过它，滚动条才贴得到分栏线。
pub const COLUMN_GAP: f32 = 4.0;

/// 内容区卡片几何与圆角：宽屏保留桌面端的右/下 4pt 分栏缝和圆角（左下小圆角、右下大圆角）；
/// 窄屏单栏是满宽页面，左右不留下边框或缝隙，顶部两角随全宽卡片收成直角。
/// `edge_bottom` = 底部被透明系统导航栏贴边（Android edge-to-edge），底角也收直角。
pub(crate) fn content_card_geometry(
    area: egui::Rect,
    narrow: bool,
    edge_bottom: bool,
    gap: f32,
) -> (egui::Rect, egui::CornerRadius) {
    let side_gap = if narrow { 0.0 } else { gap };
    let bottom_gap = if edge_bottom { 0.0 } else { gap };
    let rect = egui::Rect::from_min_max(
        area.min,
        egui::pos2(area.right() - side_gap, area.bottom() - bottom_gap),
    );
    let corners = if narrow {
        let bottom = if edge_bottom { 0 } else { 12 };
        egui::CornerRadius {
            nw: 0,
            ne: 0,
            sw: bottom,
            se: bottom,
        }
    } else {
        egui::CornerRadius {
            nw: 12,
            ne: 12,
            sw: if edge_bottom { 0 } else { 4 },
            se: if edge_bottom { 0 } else { 12 },
        }
    };
    (rect, corners)
}

/// 玻璃卡 border-gray-200/50：主题分隔线压到 50% alpha。
pub(crate) fn soft_divider() -> Color32 {
    let [r, g, b, _] = theme::divider().to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, 128)
}

/// 当前窗口是否走窄屏单栏满宽布局（与 `App::narrow_layout` 同一口径：
/// 扣掉左右刘海 / 侧边系统栏后再和 640pt 阈值比较）。
pub fn narrow_full_bleed(ctx: &egui::Context) -> bool {
    let (left, _, right, _) = crate::app_lifecycle::system_insets_points(ctx.pixels_per_point());
    crate::app::narrow::is_narrow_width(ctx.content_rect().width() - left - right)
}

/// Android 竖屏无顶部栏形态下，页面内容要让出的状态栏高度（逻辑点）；其余形态返回 0。
///
/// 只有 `Android && 窄屏单栏 && 竖屏` 返回正值。需要「状态栏透明、内容从屏幕顶边开始、
/// 页头 / 首屏内容用这个高度往下留白、滚动内容可穿到状态栏后面」的页面组件统一从这里取，
/// 不再依赖 App 逐层传参。桌面 / 横屏平板恒为 0，原有布局不变。
pub fn top_safe_inset(ctx: &egui::Context) -> f32 {
    if !cfg!(target_os = "android") {
        return 0.0;
    }
    let rect = ctx.content_rect();
    if rect.height() <= rect.width() || !narrow_full_bleed(ctx) {
        return 0.0;
    }
    crate::app_lifecycle::system_insets_points(ctx.pixels_per_point())
        .1
        .max(0.0)
}

/// 窄屏单栏没有左右外边距，也不存在分栏线：`scroll_ui_to_split` 需要额外让出的缝为 0。
fn split_gap(ui: &Ui) -> f32 {
    if narrow_full_bleed(ui.ctx()) {
        0.0
    } else {
        COLUMN_GAP
    }
}

/// 全屏浮层（故事播放器 / 媒体查看器）可交互区域：扣掉状态栏、刘海与底部手势条。
///
/// Android edge-to-edge 下窗口铺满全屏、系统栏透明，浮层必须自己让位；桌面 insets 恒为 0，
/// 返回的矩形与 `screen` 相同。顶部优先用稳定 top：媒体查看器隐藏控制 UI 时会隐藏状态栏，
/// 实时 top 会变 0，若按实时 top 布局，唤回控制 UI 的那一帧控件会先顶到状态栏里、
/// 等 Kotlin 异步恢复 insets 后才往下跳。稳定 top 为 0（未上报 / 桌面）时回落实时 top；
/// 左 / 右 / 底部用实时 inset。
pub fn safe_area_rect(ctx: &egui::Context, screen: egui::Rect) -> egui::Rect {
    let ppp = ctx.pixels_per_point();
    let insets = crate::app_lifecycle::system_insets_points(ppp);
    let stable_top = crate::app_lifecycle::stable_top_inset_points(ppp);
    safe_area_rect_with(screen, insets, stable_top)
}

/// [`safe_area_rect`] 的纯函数版本，便于单测直接喂「实际 top 清零 / 恢复」两组值。
pub(crate) fn safe_area_rect_with(
    screen: egui::Rect,
    insets: (f32, f32, f32, f32),
    stable_top: f32,
) -> egui::Rect {
    let (left, actual_top, right, bottom) = insets;
    let top = if stable_top > 0.0 {
        stable_top
    } else {
        actual_top
    };
    egui::Rect::from_min_max(
        egui::pos2(screen.left() + left, screen.top() + top),
        egui::pos2(
            (screen.right() - right).max(screen.left() + left),
            (screen.bottom() - bottom).max(screen.top() + top),
        ),
    )
}

/// 内容卡片顶部两角：宽屏是 12pt 圆角；窄屏满宽贴屏幕左右两边，改为直角。
pub(crate) fn card_top_corners(ctx: &egui::Context) -> egui::CornerRadius {
    if narrow_full_bleed(ctx) {
        egui::CornerRadius::ZERO
    } else {
        egui::CornerRadius {
            nw: 12,
            ne: 12,
            sw: 0,
            se: 0,
        }
    }
}

/// 把滚动区右缘扩到分栏线：左栏面板自己留了 [`COLUMN_GAP`] 内边距，滚动区默认只到
/// 内容右缘，滚动条就停在分栏线左侧一条灰缝里（悬停放大也还是那条灰缝）。
/// 这里只松开滚动区的「外框 + 裁切」，内容宽度用 [`keep_content_width`] 收回去，行宽不变。
/// 窄屏单栏没有分栏线也没有左右边框，此时不额外扩缝，内容直接铺满屏幕宽度。
pub fn scroll_ui_to_split(ui: &mut Ui) -> Ui {
    let gap = split_gap(ui);
    let mut rect = ui.available_rect_before_wrap();
    rect.max.x += gap;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    if gap > 0.0 {
        let mut clip = ui.clip_rect();
        clip.max.x += gap;
        child.set_clip_rect(clip);
    }
    child
}

/// 配合 [`scroll_ui_to_split`]：内容宽度收回分栏缝（宽屏 [`COLUMN_GAP`]，窄屏 0），行不会被拉宽。
pub fn keep_content_width(ui: &mut Ui) {
    let w = (ui.available_width() - split_gap(ui)).max(0.0);
    ui.set_max_width(w);
}

/// 底部手势条 / 导航栏仍压在内容可视区内的逻辑高度。
///
/// Android edge-to-edge 下背景和可滚动内容铺到屏幕底边，不再用占位面板把整个页面
/// 抬起来；只有固定在底部的交互控件（输入条等）和滚动内容末尾的留白需要让出仍压在
/// 可视区里的这一段。`screen_bottom` / `area_bottom` 都是屏幕坐标：键盘或表情抽屉
/// 已经把内容整体抬到安全区上方时，两者的落差已经覆盖 inset，这里返回 0，避免重复留白。
pub(crate) fn bottom_safe_overlap(safe_bottom: f32, screen_bottom: f32, area_bottom: f32) -> f32 {
    if !safe_bottom.is_finite() || safe_bottom <= 0.5 {
        return 0.0;
    }
    if !screen_bottom.is_finite() || !area_bottom.is_finite() {
        return 0.0;
    }
    let raised_by = (screen_bottom - area_bottom).max(0.0);
    (safe_bottom - raised_by).max(0.0)
}

/// 当前界面底边（`area_bottom`）处还需要让出的系统导航栏高度（逻辑点）。
pub fn bottom_safe_inset(ctx: &egui::Context, area_bottom: f32) -> f32 {
    let (_, _, _, safe_bottom) = crate::app_lifecycle::system_insets_points(ctx.pixels_per_point());
    // 用视口而不是 content_rect：系统栏是透明的，背景和可滚动内容本来就要铺到
    // viewport 底边；content_rect 在平台上报 safe area 时会提前扣掉那一段。
    bottom_safe_overlap(safe_bottom, ctx.viewport_rect().bottom(), area_bottom)
}

/// 滚动内容末尾的留白：最后一项可以滚到系统手势条 / 导航栏上方。
///
/// 在 `ScrollArea` 的内容闭包里调用；滚动区已经随键盘 / 表情抽屉抬到安全区上方时返回 0。
pub fn bottom_scroll_pad(ui: &Ui) -> f32 {
    let overlay = ui
        .ctx()
        .data(|data| data.get_temp::<f32>(bottom_overlay_inset_id()))
        .unwrap_or(0.0);
    bottom_safe_inset(ui.ctx(), ui.clip_rect().bottom()) + overlay.max(0.0)
}

fn bottom_overlay_inset_id() -> egui::Id {
    egui::Id::unique("bottom_nav_overlay_scroll_inset")
}

/// 屏幕底部悬浮导航 / 浮层给滚动内容额外留出的高度（逻辑点，不含系统手势区）。
///
/// 只在根页面渲染期间设置，详情页 / 浮层绘制前归零；`bottom_scroll_pad` 自动叠加，
/// 页面不用各自认识导航几何。
pub(crate) fn set_bottom_overlay_inset(ctx: &egui::Context, height: f32) {
    let height = if height.is_finite() {
        height.max(0.0)
    } else {
        0.0
    };
    ctx.data_mut(|data| data.insert_temp(bottom_overlay_inset_id(), height));
}

/// 居中的提示文案（空态、错误）。
pub fn centered_hint(ui: &mut Ui, text: impl Into<String>) {
    // 共享空态/错误出口：调用方常直接传中文常量，统一在这里过翻译表。
    let text = crate::i18n::tr_own(&text.into());
    ui.vertical_centered(|ui| {
        ui.add_space(24.0);
        ui.label(RichText::new(text).color(theme::text_muted()));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bottom_safe_overlap_only_covers_the_strip_still_on_screen() {
        // 窗口底边 800、导航栏 24：内容铺到 800 时整段都要让；
        // 抬到 776 以上（键盘 / 表情抽屉）就不再重复留白。
        assert_eq!(bottom_safe_overlap(24.0, 800.0, 800.0), 24.0);
        assert_eq!(bottom_safe_overlap(24.0, 800.0, 790.0), 14.0);
        assert_eq!(bottom_safe_overlap(24.0, 800.0, 776.0), 0.0);
        assert_eq!(bottom_safe_overlap(24.0, 800.0, 520.0), 0.0);
        // 桌面 / 没有系统栏时无论内容怎么放都不留白。
        assert_eq!(bottom_safe_overlap(0.0, 800.0, 800.0), 0.0);
        // 非法尺寸不让布局变成 NaN。
        assert_eq!(bottom_safe_overlap(f32::NAN, 800.0, 800.0), 0.0);
        assert_eq!(bottom_safe_overlap(24.0, f32::NAN, f32::NAN), 0.0);
    }

    #[test]
    fn narrow_content_card_is_full_bleed_without_side_borders() {
        let area = egui::Rect::from_min_max(egui::pos2(0.0, 64.0), egui::pos2(390.0, 860.0));
        let (card, corners) = content_card_geometry(area, true, true, 4.0);
        assert_eq!(card.left(), 0.0);
        assert_eq!(card.right(), 390.0, "窄屏右侧不能留 4pt 边框");
        assert_eq!(card.bottom(), 860.0);
        assert_eq!(
            corners,
            egui::CornerRadius::ZERO,
            "窄屏上角 / 侧角必须收成直角"
        );

        // 桌面窄窗没有系统导航栏时只保留底部 4pt 缝与底部圆角；左右仍满宽、顶部仍直角。
        let (card, corners) = content_card_geometry(area, true, false, 4.0);
        assert_eq!((card.left(), card.right()), (0.0, 390.0));
        assert_eq!((corners.nw, corners.ne), (0, 0));
        assert_eq!((corners.sw, corners.se), (12, 12));

        // 宽屏两栏完全保持原样：右侧 4pt 缝 + 12/12/4/12 圆角。
        let (card, corners) = content_card_geometry(area, false, false, 4.0);
        assert_eq!(card.right(), 386.0);
        assert_eq!(
            (corners.nw, corners.ne, corners.sw, corners.se),
            (12, 12, 4, 12)
        );
    }
}
