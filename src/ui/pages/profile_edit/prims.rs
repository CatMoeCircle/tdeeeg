//! 通用行与绘制原语：几何 / 颜色按 Tailwind class 换算（px 当 pt，AGENTS §6.1）。
//!
//! 关键换算：
//! - 页头 p-4 + 36 控件 = 68；正文 p-6 = 24；
//! - 区块：标题行 20（text-sm）+ mb-1 4 + 卡片 mt-5 20；区块尾 pb-8 32 + 1px border-b，
//!   区块之间 space-y-6 24；
//! - 卡片：rounded-xl 12 + 1px 浅边 + 半透明卡面（白 70% / gray-800 70%）+ divide-y 1px；
//! - 行：px-4 16 / py-3 12，图标 20 单色灰、标题 text-sm 14、右值 text-xs 12、chevron 16；
//! - 开关：w-9 h-5 = 36x20；主按钮：px-4 py-2 rounded-lg text-sm = 36 高 / 圆角 8。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

use super::types::GroupMemberRow;

// ── 规格常量（Tailwind px → pt）──────────────────────────────
/// 页头高：p-4(16+16) + 36 控件。
pub(super) const HEADER_H: f32 = 68.0;
/// 正文内边距：p-6。
pub(super) const BODY_PAD: f32 = 24.0;
/// 卡片圆角：rounded-xl。
pub(super) const CARD_RADIUS: u8 = 12;
/// 行左右内边距：px-4。
pub(super) const ROW_PX: f32 = 16.0;
/// 行首图标：w-5 h-5。
pub(super) const ROW_ICON: f32 = 20.0;
/// 开关尺寸：w-9 h-5。
const SWITCH_SIZE: Vec2 = Vec2::new(36.0, 20.0);

/// 卡片卡面：bg-white/70 · dark:bg-gray-800/70（半透明，透出页面底色）。
pub(super) fn card_fill() -> Color32 {
    let base = theme::card_bg();
    Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 178)
}

/// 行 hover 底：hover:bg-black/5 · dark:hover:bg-white/5。
pub(super) fn row_hover() -> Color32 {
    theme::secondary_button_bg()
}

/// 卡片内 divide-y 分隔线：divide-gray-100 · dark:divide-gray-800（比卡片描边浅一档）。
pub(super) fn row_divider_color() -> Color32 {
    theme::blend(theme::divider(), theme::card_bg(), 0.5)
}

/// 单选圈未选中时的描边：border-gray-300 · dark:border-gray-600。
fn radio_off_border() -> Color32 {
    theme::blend(theme::card_bg(), theme::text_faint(), 0.45)
}

// ── 区块标题 / 区块尾 ─────────────────────────────────────

/// 区块标题行（flex items-center gap-3 mb-1）：text-sm font-semibold
/// uppercase tracking-wider 灰字 + 右侧 1px 横线（h-px flex-1）。
pub(super) fn section_head(ui: &mut Ui, label: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
    let text = crate::i18n::tr_owned(label).to_uppercase();
    let g = ui
        .painter()
        .layout_no_wrap(text, theme::bold_font(14.0), theme::text_muted());
    let text_w = g.size().x.min(rect.width() * 0.7);
    ui.painter().galley(
        Pos2::new(rect.left(), rect.center().y - g.size().y * 0.5),
        g,
        theme::text_muted(),
    );
    // h-px flex-1：标题后 gap-3 处起，到区块右边一条 1pt 横线。
    let line_x = (rect.left() + text_w + 12.0).min(rect.right() - 1.0);
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(line_x, rect.center().y),
            Vec2::new((rect.right() - line_x).max(0.0), 1.0),
        ),
        0.0,
        theme::divider(),
    );
    ui.add_space(4.0); // mb-1
}

/// 区块标题 + 卡片间距（标题行后 mb-1 4 + 卡片 mt-5 20 = 24）。
pub(super) fn section_title(ui: &mut Ui, label: &str) {
    section_head(ui, label);
    ui.add_space(20.0);
}

/// 区块结尾：pb-8 32 + 1px border-b + 下一区块 space-y-6 24。
pub(super) fn section_end(ui: &mut Ui) {
    ui.add_space(32.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::divider());
    ui.add_space(24.0);
}

/// 卡片内行分隔线（divide-y）：1px，宽度撑满卡片。
pub(super) fn row_divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, row_divider_color());
}

// ── 卡片容器 ───────────────────────────────────────────────

/// 卡片：rounded-xl + 1px 边框 + 半透明卡面。
pub(super) fn app_card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = egui::Frame::new()
        .fill(card_fill())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .inner_margin(Margin::same(0));
    frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// 纯内边距包装（不画卡片）：用于已经套在卡片里的内容。
pub(super) fn plain_pad(ui: &mut Ui, margin: Margin, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new().inner_margin(margin).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

/// 卡片 + 内边距（卡片里的 p-4 / px-4 py-3 内容块）。
pub(super) fn card_pad(ui: &mut Ui, margin: Margin, add: impl FnOnce(&mut Ui)) {
    app_card(ui, |ui| plain_pad(ui, margin, add));
}

// ── 文字助手 ───────────────────────────────────────────────

/// 单行省略文字（带字体参数，用于 semibold 标题等场景）。
pub(super) fn truncate_font(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    font: FontId,
    color: Color32,
    max_w: f32,
) {
    let text = crate::i18n::tr_owned(text);
    if max_w <= 0.0 || text.is_empty() {
        return;
    }
    let font_size = font.size;
    let mut job = egui::text::LayoutJob::single_section(
        text.clone(),
        egui::TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    let w = galley.size().x;
    ui.painter().galley(pos, galley, color);
    crate::ui::components::widgets::paint_i18n_marker(ui, pos, &text, w, font_size);
}

/// 单行省略文字（正文 14 的常用入口）。
pub(super) fn truncate_text(ui: &Ui, pos: Pos2, text: &str, size: f32, color: Color32, max_w: f32) {
    truncate_font(ui, pos, text, FontId::proportional(size), color, max_w);
}

/// 行内单行文字布局（宽度不够时省略号）。
fn layout_row(
    ui: &Ui,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
) -> std::sync::Arc<egui::Galley> {
    let text = crate::i18n::tr_owned(text);
    let mut job = egui::text::LayoutJob::single_section(
        text,
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    ui.painter().layout_job(job)
}

/// 行内单行文字：垂直居中到 rect。
fn row_text(ui: &Ui, rect: Rect, x: f32, text: &str, size: f32, color: Color32, max_w: f32) {
    let g = layout_row(ui, text, size, color, max_w);
    ui.painter()
        .galley(Pos2::new(x, rect.center().y - g.size().y * 0.5), g, color);
}

/// 右侧文字（text-xs 灰字，右边界 right）。返回文字左边界。
fn tail_value(ui: &Ui, cy: f32, right: f32, text: &str) -> f32 {
    let g = layout_row(ui, text, 12.0, theme::text_faint(), 600.0);
    let w = g.size().x;
    ui.painter().galley(
        Pos2::new(right - w, cy - g.size().y * 0.5),
        g,
        theme::text_faint(),
    );
    right - w
}

/// 右侧 chevron（w-4 h-4 = 16）。返回它的左边界。
fn tail_chevron(ui: &Ui, cy: f32, right: f32) -> f32 {
    icons::paint(
        ui,
        Icon::ChevronRight,
        Rect::from_center_size(Pos2::new(right - 8.0, cy), Vec2::splat(16.0)),
        theme::text_faint(),
    );
    right - 16.0
}

/// 区块下方说明（text-xs text-gray-400，行高 16）。
pub(super) fn page_hint(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
    widgets::text(ui, rect.min, text, 12.0, theme::text_faint());
}

/// 卡片内小标签（text-xs text-gray-400，行高 16）。
pub(super) fn label_text(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
    widgets::text(ui, rect.min, text, 12.0, theme::text_faint());
}

/// 右侧药丸（text-[11px] font-semibold px-2 py-0.5 rounded-full）。
/// right 为药丸右边缘，返回药丸左边缘。
pub(super) fn paint_pill(
    ui: &Ui,
    right: f32,
    center_y: f32,
    text: &str,
    bg: Color32,
    fg: Color32,
) -> f32 {
    let text = crate::i18n::tr_owned(text);
    let g = ui
        .painter()
        .layout_no_wrap(text, theme::medium_font(11.0), fg);
    let w = g.size().x + 16.0; // px-2
    let rect = Rect::from_min_max(
        Pos2::new(right - w, center_y - 10.0),
        Pos2::new(right, center_y + 10.0),
    );
    ui.painter().rect_filled(rect, 10.0, bg);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        fg,
    );
    rect.left()
}

/// 文字按钮（px-3 py-1.5 rounded-lg text-sm，悬停同色 10% 底）。
pub(super) fn text_button(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    label: &str,
    color: Color32,
    hover_bg: Color32,
) -> bool {
    let resp = ui.interact(
        rect,
        ui.scope_id().with(("pe_text_btn", id)),
        Sense::click(),
    );
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), hover_bg);
    }
    row_text(ui, rect, rect.left(), label, 14.0, color, rect.width());
    resp.clicked()
}

/// 骨架条（LoadingSkeleton 的灰色块）。
pub(super) fn skeleton_block(ui: &Ui, rect: Rect, radius: f32) {
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius as u8), theme::divider());
}

// ── 行 ─────────────────────────────────────────────────────

/// 行高：无副标题 py-3 + 20 = 44；有副标题 20 + mt-0.5 2 + 16 = 38 + 24 = 62。
fn row_height(subtitle: Option<&str>) -> f32 {
    if subtitle.is_some() {
        62.0
    } else {
        44.0
    }
}

/// 行底色（hover 同圆角 rect，V6）。
fn paint_row_hover(ui: &Ui, rect: Rect, hovered: bool) {
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(CARD_RADIUS), row_hover());
    }
}

/// 导航行：图标 20（灰）+ 标题 14 + 可选副标题 12 + 右侧值 12 + chevron 16。
pub(super) fn nav_row(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    subtitle: Option<&str>,
    value: Option<&str>,
    chevron: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), row_height(subtitle)),
        Sense::click(),
    );
    let cy = rect.center().y;
    paint_row_hover(ui, rect, resp.hovered());
    let mut x = rect.left() + ROW_PX;
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(Pos2::new(x + ROW_ICON * 0.5, cy), Vec2::splat(ROW_ICON)),
        theme::text_faint(),
    );
    x += ROW_ICON + 12.0;
    let mut right = rect.right() - ROW_PX;
    if chevron {
        right = tail_chevron(ui, cy, right) - 12.0;
    }
    if let Some(value) = value {
        right = tail_value(ui, cy, right, value) - 12.0;
    }
    let max_w = (right - x).max(40.0);
    if let Some(subtitle) = subtitle {
        let top = rect.center().y - 19.0;
        truncate_text(
            ui,
            Pos2::new(x, top),
            title,
            14.0,
            theme::text_primary(),
            max_w,
        );
        truncate_text(
            ui,
            Pos2::new(x, top + 22.0),
            subtitle,
            12.0,
            theme::text_faint(),
            max_w,
        );
    } else {
        row_text(ui, rect, x, title, 14.0, theme::text_primary(), max_w);
    }
    resp.clicked()
}

/// 文字开关行（无图标）：标题 14 + 可选说明 12 + 右侧开关 36x20。
pub(crate) fn switch_text_row(
    ui: &mut Ui,
    title: &str,
    subtitle: Option<&str>,
    disabled: bool,
    value: &mut bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), row_height(subtitle)),
        if disabled {
            Sense::hover()
        } else {
            Sense::click()
        },
    );
    let cy = rect.center().y;
    paint_row_hover(ui, rect, resp.hovered() && !disabled);
    let opacity = if disabled { 0.5 } else { 1.0 };
    let switch_left = rect.right() - ROW_PX - SWITCH_SIZE.x;
    let sw = Rect::from_min_size(
        Pos2::new(switch_left, cy - SWITCH_SIZE.y * 0.5),
        SWITCH_SIZE,
    );
    kit::paint_switch(ui, sw, *value, opacity);
    let x = rect.left() + ROW_PX;
    let max_w = (switch_left - 12.0 - x).max(40.0);
    if let Some(subtitle) = subtitle {
        let top = rect.center().y - 19.0;
        truncate_text(
            ui,
            Pos2::new(x, top),
            title,
            14.0,
            fade(theme::text_primary(), opacity),
            max_w,
        );
        truncate_text(
            ui,
            Pos2::new(x, top + 22.0),
            subtitle,
            12.0,
            fade(theme::text_faint(), opacity),
            max_w,
        );
    } else {
        row_text(
            ui,
            rect,
            x,
            title,
            14.0,
            fade(theme::text_primary(), opacity),
            max_w,
        );
    }
    if !disabled && resp.clicked() {
        *value = !*value;
        return true;
    }
    false
}

/// 开关行（带图标版）：图标 20 + 标题 14 + 开关 36x20。
pub(super) fn switch_row(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    subtitle: Option<&str>,
    disabled: bool,
    value: &mut bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), row_height(subtitle)),
        if disabled {
            Sense::hover()
        } else {
            Sense::click()
        },
    );
    let cy = rect.center().y;
    paint_row_hover(ui, rect, resp.hovered() && !disabled);
    let opacity = if disabled { 0.5 } else { 1.0 };
    let mut x = rect.left() + ROW_PX;
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(Pos2::new(x + ROW_ICON * 0.5, cy), Vec2::splat(ROW_ICON)),
        fade(theme::text_faint(), opacity),
    );
    x += ROW_ICON + 12.0;
    let switch_left = rect.right() - ROW_PX - SWITCH_SIZE.x;
    let sw = Rect::from_min_size(
        Pos2::new(switch_left, cy - SWITCH_SIZE.y * 0.5),
        SWITCH_SIZE,
    );
    kit::paint_switch(ui, sw, *value, opacity);
    let max_w = (switch_left - 12.0 - x).max(40.0);
    if let Some(subtitle) = subtitle {
        let top = rect.center().y - 19.0;
        truncate_text(
            ui,
            Pos2::new(x, top),
            title,
            14.0,
            fade(theme::text_primary(), opacity),
            max_w,
        );
        truncate_text(
            ui,
            Pos2::new(x, top + 22.0),
            subtitle,
            12.0,
            fade(theme::text_faint(), opacity),
            max_w,
        );
    } else {
        row_text(
            ui,
            rect,
            x,
            title,
            14.0,
            fade(theme::text_primary(), opacity),
            max_w,
        );
    }
    if !disabled && resp.clicked() {
        *value = !*value;
        return true;
    }
    false
}

/// 卡片内文字开关行：左右 16、无纵向内边距（纵向留白由外层 py-3 / p-4 提供）。
pub(super) fn switch_flat_row(
    ui: &mut Ui,
    title: &str,
    subtitle: Option<&str>,
    disabled: bool,
    value: &mut bool,
) -> bool {
    let height = if subtitle.is_some() { 38.0 } else { 20.0 };
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), height),
        if disabled {
            Sense::hover()
        } else {
            Sense::click()
        },
    );
    let cy = rect.center().y;
    let opacity = if disabled { 0.5 } else { 1.0 };
    let switch_left = rect.right() - ROW_PX - SWITCH_SIZE.x;
    let sw = Rect::from_min_size(
        Pos2::new(switch_left, cy - SWITCH_SIZE.y * 0.5),
        SWITCH_SIZE,
    );
    let x = rect.left() + ROW_PX;
    let max_w = (switch_left - 12.0 - x).max(40.0);
    if let Some(subtitle) = subtitle {
        truncate_text(
            ui,
            Pos2::new(x, rect.top()),
            title,
            14.0,
            fade(theme::text_primary(), opacity),
            max_w,
        );
        truncate_text(
            ui,
            Pos2::new(x, rect.top() + 22.0),
            subtitle,
            12.0,
            fade(theme::text_faint(), opacity),
            max_w,
        );
    } else {
        truncate_text(
            ui,
            Pos2::new(x, cy - 10.0),
            title,
            14.0,
            fade(theme::text_primary(), opacity),
            max_w,
        );
    }
    kit::paint_switch(ui, sw, *value, opacity);
    if !disabled && resp.clicked() {
        *value = !*value;
        return true;
    }
    false
}

/// 单选行：w-4 h-4 rounded-full border-2 外圈 + w-2 h-2 内点 + 标题 14 + 说明 12。
pub(super) fn radio_row(ui: &mut Ui, title: &str, subtitle: Option<&str>, selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), row_height(subtitle)),
        Sense::click(),
    );
    let cy = rect.center().y;
    paint_row_hover(ui, rect, resp.hovered());
    let center = Pos2::new(rect.left() + ROW_PX + 8.0, cy);
    ui.painter().circle_stroke(
        center,
        8.0,
        Stroke::new(
            2.0,
            if selected {
                theme::brand()
            } else {
                radio_off_border()
            },
        ),
    );
    if selected {
        ui.painter().circle_filled(center, 4.0, theme::brand());
    }
    let x = rect.left() + ROW_PX + 16.0 + 12.0;
    let max_w = (rect.right() - ROW_PX - x).max(40.0);
    if let Some(subtitle) = subtitle {
        let top = rect.center().y - 19.0;
        truncate_text(
            ui,
            Pos2::new(x, top),
            title,
            14.0,
            theme::text_primary(),
            max_w,
        );
        truncate_text(
            ui,
            Pos2::new(x, top + 22.0),
            subtitle,
            12.0,
            theme::text_faint(),
            max_w,
        );
    } else {
        row_text(ui, rect, x, title, 14.0, theme::text_primary(), max_w);
    }
    resp.clicked()
}

/// 危险动作按钮：rounded-xl border border-red-200 bg-red-50/60 px-4 py-3（44 高）。
pub(super) fn danger_row(ui: &mut Ui, icon: Icon, label: &str) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
    let dark = theme::is_dark();
    let (border, fill, hover) = if dark {
        (
            Color32::from_rgba_unmultiplied(0x7f, 0x1d, 0x1d, 128),
            Color32::from_rgba_unmultiplied(0x45, 0x0a, 0x0a, 51),
            Color32::from_rgba_unmultiplied(0x45, 0x0a, 0x0a, 102),
        )
    } else {
        (
            Color32::from_rgb(0xfe, 0xca, 0xca),
            Color32::from_rgba_unmultiplied(0xfe, 0xf2, 0xf2, 153),
            Color32::from_rgb(0xfe, 0xf2, 0xf2),
        )
    };
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(CARD_RADIUS),
        if resp.hovered() { hover } else { fill },
    );
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(CARD_RADIUS),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let cy = rect.center().y;
    let mut x = rect.left() + ROW_PX;
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(Pos2::new(x + ROW_ICON * 0.5, cy), Vec2::splat(ROW_ICON)),
        theme::error(),
    );
    x += ROW_ICON + 12.0;
    row_text(
        ui,
        rect,
        x,
        label,
        14.0,
        theme::error(),
        (rect.right() - ROW_PX - x).max(40.0),
    );
    resp.clicked()
}

/// 成员行的交互结果：整行点击（打开资料） / 右键 / 右侧「…」钮（打开同一份菜单）。
pub(super) struct MemberRowResponse {
    pub clicked: bool,
    pub secondary: bool,
    pub more_clicked: bool,
}

/// 成员行（成员 / 管理员 / 黑名单共用）：px-4 py-3 + 40 头像 + 名字 14 + 状态 12
/// + 右侧 32 菜单钮；行高 64。
pub(super) fn member_row(ui: &mut Ui, member: &GroupMemberRow) -> MemberRowResponse {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::click());
    paint_row_hover(ui, rect, resp.hovered());
    let avatar = Rect::from_center_size(
        Pos2::new(rect.left() + ROW_PX + 20.0, rect.center().y),
        Vec2::splat(40.0),
    );
    crate::ui::components::avatars::paint_account(
        ui,
        avatar,
        &member.name,
        member.accent,
        member.photo.as_ref(),
        member.deleted,
        100,
        false,
        crate::tdlib::queue::Priority::Low,
    );
    let x = avatar.right() + 12.0;
    // 右侧 32 菜单钮：w-8 h-8 rounded-lg + MoreHorizontal 16。
    let more = Rect::from_center_size(
        Pos2::new(rect.right() - ROW_PX - 16.0, rect.center().y),
        Vec2::splat(32.0),
    );
    let more_resp = ui.interact(
        more,
        ui.scope_id().with(("member_row_more", member.id)),
        Sense::click(),
    );
    if more_resp.hovered() {
        ui.painter()
            .rect_filled(more, CornerRadius::same(8), row_hover());
    }
    icons::paint(
        ui,
        Icon::MoreHorizontal,
        Rect::from_center_size(more.center(), Vec2::splat(16.0)),
        theme::text_faint(),
    );
    let text_max = (more.left() - 12.0 - x).max(24.0);
    let top = rect.center().y - 19.0;
    truncate_text(
        ui,
        Pos2::new(x, top),
        &member.name,
        14.0,
        theme::text_primary(),
        text_max,
    );
    truncate_text(
        ui,
        Pos2::new(x, top + 22.0),
        &member.status,
        12.0,
        theme::text_faint(),
        text_max,
    );
    MemberRowResponse {
        clicked: resp.clicked() && !more_resp.clicked(),
        secondary: resp.secondary_clicked() || more_resp.secondary_clicked(),
        more_clicked: more_resp.clicked(),
    }
}

// ── 输入框 ─────────────────────────────────────────────────

/// 输入框底（px-3 py-2 rounded-lg border bg-white dark:bg-gray-800）。
fn paint_input_frame(ui: &Ui, rect: Rect) {
    ui.painter()
        .rect_filled(rect, CornerRadius::same(8), theme::card_bg());
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
}

/// focus:ring-2 focus:ring-blue-500：聚焦时在边框外补 2pt 品牌色环。
fn paint_focus_ring(ui: &Ui, rect: Rect) {
    ui.painter().rect_stroke(
        rect.expand(1.0),
        CornerRadius::same(9),
        Stroke::new(2.0, theme::brand()),
        StrokeKind::Outside,
    );
}

/// 单行输入框（px-3 py-2 rounded-lg，38 高；只读时不可交互），返回是否变化。
pub(super) fn single_field(
    ui: &mut Ui,
    rect: Rect,
    hint: &str,
    value: &mut String,
    editable: bool,
) -> bool {
    let hint = crate::i18n::tr_owned(hint);
    paint_input_frame(ui, rect);
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 12.0, rect.top() + 8.0),
        Pos2::new(rect.right() - 12.0, rect.bottom() - 8.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let mut edit = egui::TextEdit::singleline(value)
        .frame(egui::Frame::NONE)
        .margin(Margin::same(0))
        .hint_text(hint)
        .font(FontId::proportional(14.0))
        .desired_width(inner.width());
    if !editable {
        edit = edit.interactive(false);
    }
    let resp = child.add(edit);
    if resp.has_focus() {
        paint_focus_ring(ui, rect);
    }
    resp.changed()
}

/// 多行输入框（textarea rows=3 leading-6，px-3 py-2 rounded-lg），返回是否变化。
pub(super) fn multiline_field(
    ui: &mut Ui,
    rect: Rect,
    hint: &str,
    value: &mut String,
    editable: bool,
) -> bool {
    let hint = crate::i18n::tr_owned(hint);
    paint_input_frame(ui, rect);
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 12.0, rect.top() + 8.0),
        Pos2::new(rect.right() - 12.0, rect.bottom() - 8.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(inner);
    let mut edit = egui::TextEdit::multiline(value)
        .frame(egui::Frame::NONE)
        .margin(Margin::same(0))
        .hint_text(hint)
        .font(FontId::proportional(14.0))
        .desired_width(inner.width())
        .desired_rows(3);
    if !editable {
        edit = edit.interactive(false);
    }
    let mut changed = false;
    let mut focused = false;
    let scroll_salt = ui.scope_id().with("group_edit_about_scroll");
    crate::ui::components::touch_scroll::prepare(&child, scroll_salt);
    crate::ui::components::touch_scroll::vertical(scroll_salt)
        .max_height(inner.height())
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            let resp = ui.add(edit);
            changed = resp.changed();
            focused = resp.has_focus();
        });
    if focused {
        paint_focus_ring(ui, rect);
    }
    changed
}

// ── 骨架 / 空态 / 错误态 ───────────────────────────────────

/// 骨架屏：form 变体 = 每段「12x3.5 小标题 + 44 高圆角块」；list 变体 = 40 头像 + 两行文字条。
pub(super) fn loading_skeleton(ui: &mut Ui, rows: usize, avatar: bool) {
    let width = ui.available_width();
    if avatar {
        for n in 0..rows {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 60.0), Sense::hover());
            let cy = rect.center().y;
            ui.painter()
                .circle_filled(Pos2::new(rect.left() + 20.0, cy), 20.0, theme::divider());
            let bar_left = rect.left() + 52.0;
            let bar_w = (width - 52.0).max(40.0);
            let widths = [0.72, 0.54, 0.81, 0.63, 0.88, 0.58];
            let w0 = widths[n % widths.len()] as f32 * bar_w;
            skeleton_block(
                ui,
                Rect::from_min_size(Pos2::new(bar_left, cy - 13.0), Vec2::new(w0, 14.0)),
                4.0,
            );
            let w1 = widths[(n * 3 + 1) % widths.len()] as f32 * bar_w;
            skeleton_block(
                ui,
                Rect::from_min_size(Pos2::new(bar_left, cy + 3.0), Vec2::new(w1, 12.0)),
                4.0,
            );
        }
        return;
    }
    let widths = [0.72, 0.54, 0.81, 0.63, 0.88, 0.58];
    for n in 0..rows {
        let extra = if n % 2 == 0 { 56.0 } else { 0.0 };
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 86.0 + extra), Sense::hover());
        let left = rect.left() + BODY_PAD;
        skeleton_block(
            ui,
            Rect::from_min_size(Pos2::new(left, rect.top() + 8.0), Vec2::new(112.0, 14.0)),
            4.0,
        );
        skeleton_block(
            ui,
            Rect::from_min_size(
                Pos2::new(left, rect.top() + 34.0),
                Vec2::new(width - BODY_PAD * 2.0, 44.0),
            ),
            12.0,
        );
        if extra > 0.0 {
            skeleton_block(
                ui,
                Rect::from_min_size(
                    Pos2::new(left, rect.top() + 34.0 + 44.0 + 12.0),
                    Vec2::new(
                        (width - BODY_PAD * 2.0) * widths[(n + 2) % widths.len()] as f32,
                        44.0,
                    ),
                ),
                12.0,
            );
        }
    }
}

/// 错误态（py-10 text-center text-sm text-red-500）。
pub(super) fn error_row(ui: &mut Ui, error: &str) {
    let error = crate::i18n::tr_owned(error);
    ui.add_space(40.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
    let g = ui
        .painter()
        .layout_no_wrap(error, FontId::proportional(14.0), theme::error());
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::error(),
    );
    ui.add_space(40.0);
}

/// 卡片内空态（px-4 py-8 text-center text-sm text-gray-400）。
pub(super) fn empty_hint(ui: &mut Ui, text: &str) {
    let text = crate::i18n::tr_owned(text);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
    let g = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(14.0), theme::text_faint());
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::text_faint(),
    );
}

/// 颜色淡化（禁用态 opacity-50 / 60）。
pub(super) fn fade(color: Color32, opacity: f32) -> Color32 {
    let a = (color.a() as f32 * opacity).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a)
}

/// 当前 Unix 秒（邀请链接有效期用；失败回退 0）。
pub(super) fn unix_now() -> i32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().min(i32::MAX as u64) as i32)
        .unwrap_or(0)
}
