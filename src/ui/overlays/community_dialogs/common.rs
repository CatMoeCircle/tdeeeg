//! 弹窗公共壳与外观：几何常量、遮罩 + 居中面板、主题颜色与文字绘制。

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Id, Margin, Pos2, Rect, RichText, Sense, Stroke,
    TextWrapMode, Ui, Vec2, WidgetText,
};

use crate::theme;

// ── 几何常量（px 当 pt）──────────────────────────────────────

/// 面板宽：w-105（105 × 4px = 420）。
pub(super) const PANEL_WIDTH: f32 = 420.0;
/// 圆角：rounded-2xl。
pub(super) const PANEL_RADIUS: u8 = 16;
/// 面板 1px 边框。
pub(super) const PANEL_STROKE: f32 = 1.0;
/// 高度上限：max-h-[90vh]。
pub(super) const MAX_PANEL_HEIGHT: f32 = 0.90;
/// 遮罩四周留白：外层 p-4。
pub(super) const SCREEN_PADDING: f32 = 16.0;
/// 详情头高度 = pt-4(16) + 头像 40 + pb-3(12)。
pub(super) const DETAIL_HEADER_HEIGHT: f32 = 68.0;
/// 设置头高度 = pt-4(16) + 按钮 32 + pb-3(12)。
pub(super) const SETTINGS_HEADER_HEIGHT: f32 = 60.0;
/// 行高 = py-2.5(10) × 2 + 头像 40。
pub(super) const ROW_HEIGHT: f32 = 60.0;
/// 社区卡圆角：rounded-xl。
pub(super) const CARD_RADIUS: u8 = 12;
/// 分段标题块高 = pt-2(8) + text-xs 行高 16 + pb-1.5(6)。
pub(super) const SECTION_TITLE_HEIGHT: f32 = 30.0;
/// 详情骨架块高 = p-2(8) × 2 + 5 行 × 60。
pub(super) const DETAIL_SKELETON_HEIGHT: f32 = 316.0;
/// 详情空态高 = py-8(32) × 2 + text-sm 行高 20。
pub(super) const EMPTY_STATE_HEIGHT: f32 = 84.0;
/// 设置页骨架行高 = p-2(8) 后每行 py-2(8) × 2 + 头像 40。
pub(super) const SETTINGS_SKELETON_ROW_HEIGHT: f32 = 56.0;
/// 设置页「更改头像」卡高 = py-3(12) × 2 + 24 图标。
pub(super) const CARD_PHOTO_HEIGHT: f32 = 48.0;
/// 设置页「社区名称」卡高 = py-3(12) + 标题 20 + mb-2(8) + 输入框 36 + py-3(12)。
pub(super) const CARD_NAME_HEIGHT: f32 = 88.0;
/// 设置页「谁可以添加聊天」卡高 = 24 + 20 + 12 + 38 + 12 + 38。
pub(super) const CARD_WHO_HEIGHT: f32 = 144.0;
/// 设置页数量卡高 = 3 行 × (py-3 24 + 图标 24)。
pub(super) const CARD_COUNTS_HEIGHT: f32 = 144.0;
/// 设置页删除卡高 = py-3(12) × 2 + 24 图标。
pub(super) const CARD_DELETE_HEIGHT: f32 = 48.0;
/// 卡片间距：mb-3 / mt-3。
pub(super) const CARD_GAP: f32 = 12.0;
/// 设置页顶部头像大小：w-24 h-24。
pub(super) const SETTINGS_AVATAR: f32 = 96.0;
/// 类型徽标的固定 sky 色（text-[#168acd]，不跟主题色走）。
const SKY_BLUE: Color32 = Color32::from_rgb(0x16, 0x8a, 0xcd);

pub(super) struct ShellInfo {
    /// 点击落在了面板外的遮罩上。
    pub(super) dim_clicked: bool,
}

/// 画遮罩 + 居中面板，面板内容由 add 填充。
///
/// 遮罩的点击命中检测在面板矩形内会被忽略，因此点面板空白处（头像边距、头部留白）
/// 不会误触发关闭；面板内容自己的可点区域仍优先拿到点击。
pub(super) fn dialog_shell(
    ui: &mut Ui,
    id: &'static str,
    initial_height: f32,
    add: impl FnOnce(&mut Ui),
) -> ShellInfo {
    let ctx = ui.ctx().clone();
    let screen = ctx.viewport_rect();

    // 遮罩：fixed inset-0 bg-black/40（egui 无后处理模糊，只压暗）。
    ui.painter()
        .rect_filled(screen, CornerRadius::ZERO, Color32::from_black_alpha(102));
    let dim = ui.interact(screen, Id::unique((id, "dim")), Sense::click());

    // 面板宽 w-105，左右各留 p-4；高度首帧用估算值，之后用上一帧真实高度居中。
    let width = PANEL_WIDTH.min((screen.width() - SCREEN_PADDING * 2.0).max(200.0));
    let max_total = (screen.height() * MAX_PANEL_HEIGHT).max(120.0);
    let cache_id = Id::unique((id, "panel_height"));
    let last_height = ctx
        .data_mut(|data| data.get_temp::<f32>(cache_id))
        .unwrap_or_else(|| initial_height.clamp(120.0, max_total));
    let panel_pos = Pos2::new(
        screen.center().x - width * 0.5,
        screen.center().y - last_height * 0.5,
    );
    let max_rect = Rect::from_min_size(panel_pos, Vec2::new(width, screen.height()));

    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(max_rect));
    let frame = egui::Frame::new()
        .fill(panel_bg())
        .stroke(Stroke::new(PANEL_STROKE, panel_border()))
        .corner_radius(CornerRadius::same(PANEL_RADIUS))
        .shadow(panel_shadow())
        .inner_margin(Margin::same(0))
        .show(&mut child, |ui| {
            ui.set_width((width - PANEL_STROKE * 2.0).max(120.0));
            add(ui);
        });
    let panel_rect = frame.response.rect;
    ctx.data_mut(|data| data.insert_temp(cache_id, panel_rect.height()));

    let dim_clicked = dim.clicked()
        && dim
            .interact_pointer_pos()
            .map_or(true, |pos| !panel_rect.contains(pos));
    ShellInfo { dim_clicked }
}

/// 面板内滚动区的最大高度：90vh − 头部高度 − 上下 1px 边框。
pub(super) fn body_max_height(ui: &Ui, header_height: f32) -> f32 {
    let screen = ui.ctx().viewport_rect();
    (screen.height() * MAX_PANEL_HEIGHT - header_height - PANEL_STROKE * 2.0).max(120.0)
}

// ── 颜色（只走 theme:: 函数，深浅两套按 的 gray 阶推导）────

/// 面板底色：bg-gray-100 dark:bg-gray-900。
pub(super) fn panel_bg() -> Color32 {
    if theme::is_dark() {
        // 深色 gray-900（#111827）比 window_bg 更暗一档，按 45% 压黑得到同档蓝灰。
        theme::blend(theme::window_bg(), Color32::BLACK, 0.45)
    } else {
        theme::window_bg()
    }
}

/// 卡片底色：bg-white dark:bg-gray-800。
pub(super) fn surface_bg() -> Color32 {
    if theme::is_dark() {
        theme::blend(theme::window_bg(), Color32::WHITE, 0.02)
    } else {
        theme::card_bg()
    }
}

/// 面板 1px 边框：border-black/10 dark:border-white/10。
pub(super) fn panel_border() -> Color32 {
    if theme::is_dark() {
        theme::blend(panel_bg(), Color32::WHITE, 0.12)
    } else {
        theme::blend(panel_bg(), Color32::BLACK, 0.10)
    }
}

/// 行 hover：hover:bg-gray-50 dark:hover:bg-gray-700/60。
pub(super) fn row_hover_bg() -> Color32 {
    if theme::is_dark() {
        theme::blend(surface_bg(), Color32::WHITE, 0.08)
    } else {
        theme::blend(surface_bg(), Color32::BLACK, 0.025)
    }
}

/// 头部圆钮 hover 圆底：hover:bg-gray-100 dark:hover:bg-gray-700。
pub(super) fn icon_hover_bg() -> Color32 {
    if theme::is_dark() {
        theme::blend(panel_bg(), Color32::WHITE, 0.12)
    } else {
        theme::hover_bg()
    }
}

/// 保存文字钮 hover：hover:bg-black/5 dark:hover:bg-white/10。
pub(super) fn save_hover_bg() -> Color32 {
    if theme::is_dark() {
        theme::blend(panel_bg(), Color32::WHITE, 0.10)
    } else {
        theme::blend(panel_bg(), Color32::BLACK, 0.05)
    }
}

/// 删除卡 hover：hover:bg-red-500/10。
pub(super) fn delete_hover_bg() -> Color32 {
    theme::blend(surface_bg(), theme::error(), 0.10)
}

/// 输入框边框：border-gray-200 dark:border-gray-700。
pub(super) fn input_border() -> Color32 {
    if theme::is_dark() {
        theme::blend(surface_bg(), Color32::WHITE, 0.18)
    } else {
        theme::blend(surface_bg(), Color32::BLACK, 0.12)
    }
}

/// 骨架条：bg-gray-200 dark:bg-gray-700。
pub(super) fn skeleton_fill(ui: &Ui) -> Color32 {
    let base = if theme::is_dark() {
        theme::blend(surface_bg(), Color32::WHITE, 0.12)
    } else {
        theme::blend(surface_bg(), theme::text_faint(), 0.16)
    };
    // animate-pulse：2s 一个来回，透明度 1 → 0.5 → 1。
    let phase = (ui.input(|input| input.time) * std::f64::consts::PI).sin() as f32;
    theme::blend(base, surface_bg(), 0.25 * (phase * 0.5 + 0.5))
}

/// 骨架块底色：bg-gray-100 dark:bg-gray-700/50。
pub(super) fn skeleton_block_bg() -> Color32 {
    if theme::is_dark() {
        theme::blend(panel_bg(), Color32::WHITE, 0.06)
    } else {
        panel_bg()
    }
}

/// 类型徽标配色：bg-sky-50 text-[#168acd] / dark:bg-sky-900/30 dark:text-sky-400。
pub(super) fn type_badge_colors() -> (Color32, Color32) {
    if theme::is_dark() {
        (
            theme::blend(SKY_BLUE, Color32::WHITE, 0.35),
            theme::blend(surface_bg(), SKY_BLUE, 0.30),
        )
    } else {
        (SKY_BLUE, theme::blend(surface_bg(), SKY_BLUE, 0.075))
    }
}

/// shadow-2xl：0 25px 50px -12px rgb(0 0 0 / 0.25)。egui 只有单层近似。
pub(super) fn panel_shadow() -> egui::epaint::Shadow {
    egui::epaint::Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(if theme::is_dark() { 112 } else { 64 }),
    }
}

// ── 文字绘制（截断 / 加粗降级 / emoji）────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TextAlignX {
    Left,
    Center,
    Right,
}

/// 排一段文字：wrap 决定截断（Truncate，带省略号）/ 不换行 / 自动换行。
pub(super) fn text_galley(
    ui: &Ui,
    text: &str,
    size: f32,
    color: Color32,
    strong: bool,
    max_width: f32,
    wrap: TextWrapMode,
) -> Arc<egui::Galley> {
    let mut rich = RichText::new(text).size(size).color(color);
    if strong {
        rich = rich.strong();
    }
    WidgetText::from(rich).into_galley(
        ui,
        Some(wrap),
        max_width.max(1.0),
        FontId::proportional(size),
    )
}

/// 画已排好的文字；semibold 用 0.4pt 偏移重绘模拟（默认字体族没有 bold 字重）。
pub(super) fn paint_galley(
    ui: &Ui,
    pos: Pos2,
    galley: &Arc<egui::Galley>,
    color: Color32,
    strong: bool,
) {
    ui.painter().galley(pos, galley.clone(), color);
    if strong {
        ui.painter()
            .galley(pos + Vec2::new(0.4, 0.0), galley.clone(), color);
    }
    crate::ui::components::emoji::overlay_galley(ui, galley.as_ref(), pos);
}

/// `draw_line` 的样式参数（参数较多，收进结构体）。
#[derive(Clone, Copy)]
pub(super) struct LineStyle {
    pub(super) strong: bool,
    pub(super) truncate: bool,
    pub(super) align: TextAlignX,
}

/// 在矩形里画单行文字（垂直居中），返回实际文字矩形。
pub(super) fn draw_line(
    ui: &Ui,
    rect: Rect,
    text: &str,
    size: f32,
    color: Color32,
    style: LineStyle,
) -> Rect {
    // 社区弹窗的标题 / 选项 / 说明都从这里画；聊天名、简介等用户数据没有译文，原样画。
    let text = if crate::i18n::has_translation(text) {
        crate::i18n::tr_owned(text)
    } else {
        text.to_string()
    };
    let LineStyle {
        strong,
        truncate,
        align,
    } = style;
    let wrap = if truncate {
        TextWrapMode::Truncate
    } else {
        TextWrapMode::Extend
    };
    let galley = text_galley(ui, &text, size, color, strong, rect.width(), wrap);
    let pos = Pos2::new(
        match align {
            TextAlignX::Left => rect.left(),
            TextAlignX::Center => rect.center().x - galley.size().x * 0.5,
            TextAlignX::Right => rect.right() - galley.size().x,
        },
        rect.center().y - galley.size().y * 0.5,
    );
    paint_galley(ui, pos, &galley, color, strong);
    Rect::from_min_size(pos, galley.size())
}
