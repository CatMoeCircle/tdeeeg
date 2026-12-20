//! 共享控件：固定装饰色（图标软底 / 状态标签 / 校验提示）与设置页局部小组件
//! （软底圆标、卡框、单选卡、开关行、输入框、标签、只读键值行）。

use crate::settings::Settings;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::option_card;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

// ── 固定色（只用于图标软底 / 状态标签 / 校验提示这类小面积装饰）──
pub(super) const GREEN: Color32 = Color32::from_rgb(0x16, 0xa3, 0x4a);
pub(super) const RED: Color32 = Color32::from_rgb(0xe1, 0x1d, 0x48);
pub(super) const CYAN: Color32 = Color32::from_rgb(0x08, 0x91, 0xb2);
pub(super) const PURPLE: Color32 = Color32::from_rgb(0x7c, 0x3a, 0xed);
pub(super) const AMBER: Color32 = Color32::from_rgb(0xd9, 0x77, 0x06);

pub(super) fn ensure_seeded(settings: &mut Settings) {
    if settings.net_extra.seeded {
        return;
    }
    let legacy = settings.proxy.proxies.clone();
    settings.net_extra.seed(&legacy);
}

pub(super) fn soft(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

pub(super) fn soft_circle(ui: &Ui, center: Pos2, diameter: f32, icon: Icon, color: Color32) {
    let alpha = if theme::is_dark() { 48 } else { 32 };
    ui.painter()
        .circle_filled(center, diameter * 0.5, soft(color, alpha));
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(center, Vec2::splat(diameter * 0.5)),
        color,
    );
}

/// 卡片半透明底色。
///
/// 只有开发者页在用：release 不编译（H8）。
#[cfg(debug_assertions)]
pub(super) fn card_soft_fill() -> Color32 {
    let c = theme::card_bg();
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 0xb3)
}

/// 行内文字标签（占位宽高，用于水平排列，替代不占位的 widgets::text）。
///
/// 只有开发者页在用：release 不编译（H8）。
#[cfg(debug_assertions)]
pub(super) fn inline_label(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let g = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(g.size().x, g.size().y.max(18.0)), Sense::hover());
    ui.painter().galley(
        Pos2::new(rect.left(), rect.center().y - g.size().y * 0.5),
        g,
        color,
    );
}

/// space-y-8：区块之间 32pt。
pub(super) fn block_gap(ui: &mut Ui) {
    ui.add_space(32.0);
}

/// border-b pb-8 + space-y-8：内容后 32pt、1px 线、再 32pt。
pub(super) fn section_sep(ui: &mut Ui) {
    ui.add_space(32.0);
    kit::divider(ui);
    ui.add_space(32.0);
}

/// 区块标题 + 一行说明（translate 页的 SectionHeader）。
pub(super) fn section_label_desc(ui: &mut Ui, label: &str, desc: &str) {
    kit::section_header(ui, label);
    paragraph(ui, desc, 12.0, theme::text_faint());
    ui.add_space(12.0);
}

/// 一整段可换行小字。
pub(super) fn paragraph(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let text = crate::i18n::tr_owned(text);
    ui.add(
        egui::Label::new(egui::RichText::new(text).size(size).color(color))
            .wrap()
            .selectable(false),
    );
}

/// 单行文本（超宽截断加省略号）。
pub(super) fn text_truncated(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
) {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w.max(8.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let g = ui.painter().layout_job(job);
    ui.painter().galley(pos, g, color);
}

/// 卡片：rounded-xl(12) + border + px-4 py-4（内边距 16）。
pub(super) fn card_frame<R>(ui: &mut Ui, selected: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    card_frame_pad(ui, selected, 16, add)
}

/// 同上，可指定内边距（参数卡 p-3 = 12，无内边距 = 0）。
pub(super) fn card_frame_pad<R>(
    ui: &mut Ui,
    selected: bool,
    pad: i8,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let width = ui.available_width();
    let fill = if selected {
        theme::brand_soft()
    } else {
        let c = theme::card_bg();
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 0xb3)
    };
    let stroke = if selected {
        Stroke::new(1.0, theme::brand())
    } else {
        Stroke::new(1.0, theme::divider())
    };
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(12))
        .stroke(stroke)
        .inner_margin(Margin::same(pad))
        .show(ui, |ui| {
            ui.set_width((width - pad as f32 * 2.0).max(80.0));
            add(ui)
        })
        .inner
}

/// 单选卡片：36px 圆标 + 标题/说明 + 右侧单选框。
pub(super) fn mode_card(
    ui: &mut Ui,
    icon: Icon,
    color: Color32,
    title: &str,
    desc: &str,
    warn: Option<&str>,
    selected: bool,
) -> bool {
    let width = ui.available_width();
    // 左 36 图标（16 边距 + 36）+ 12 间距 = 64；右侧单选圆点占 44。
    // 标题 / 说明 / 警告都按可用宽度自动换行，卡片高度随内容增长。
    let text_max = (width - 64.0 - 44.0).max(60.0);
    let title_g = widgets::wrap_galley(ui, title, 14.0, theme::text_primary(), text_max);
    let desc_g = widgets::wrap_galley(ui, desc, 12.0, theme::text_faint(), text_max);
    let warn_g = warn.map(|text| widgets::wrap_galley(ui, text, 12.0, AMBER, text_max));
    let mut text_h: f32 = title_g.size().y + 2.0 + desc_g.size().y;
    if let Some(g) = &warn_g {
        text_h += 2.0 + g.size().y;
    }
    let content_h = text_h.max(36.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, content_h + 32.0), Sense::hover());
    let resp = option_card(
        ui,
        rect,
        ui.scope_id().with(("net_mode_card", rect.top() as i32)),
        selected,
    );
    if resp.hovered() && !selected {
        ui.painter()
            .rect_filled(rect.shrink(1.5), 10.5, theme::list_hover());
    }
    let icon_center = Pos2::new(rect.left() + 16.0 + 18.0, rect.center().y);
    soft_circle(ui, icon_center, 36.0, icon, color);
    let x = icon_center.x + 18.0 + 12.0;
    let top = rect.center().y - text_h * 0.5;
    widgets::paint_wrapped(
        ui,
        Pos2::new(x, top),
        &title_g,
        theme::text_primary(),
    );
    let desc_top = top + title_g.size().y + 2.0;
    widgets::paint_wrapped(
        ui,
        Pos2::new(x, desc_top),
        &desc_g,
        theme::text_faint(),
    );
    if let Some(g) = &warn_g {
        widgets::paint_wrapped(
            ui,
            Pos2::new(x, desc_top + desc_g.size().y + 2.0),
            g,
            AMBER,
        );
    }
    paint_radio(
        ui,
        Pos2::new(rect.right() - 28.0, rect.center().y),
        selected,
    );
    resp.clicked()
}

/// 单选圆点：16px 外环 + 8px 实心。
pub(super) fn paint_radio(ui: &Ui, center: Pos2, on: bool) {
    if on {
        ui.painter()
            .circle_stroke(center, 8.0, Stroke::new(2.0, theme::brand()));
        ui.painter().circle_filled(center, 4.0, theme::brand());
    } else {
        ui.painter()
            .circle_stroke(center, 8.0, Stroke::new(2.0, theme::text_faint()));
    }
}

/// 复选框行（添加代理弹窗的「添加后立即启用」）。
pub(super) fn checkbox_row(ui: &mut Ui, label: &str, value: &mut bool) -> bool {
    // 裸 layout_no_wrap 不会自动 tr_owned（AGENTS §7.1），这里显式翻译一次。
    let label = crate::i18n::tr_owned(label);
    let g = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(14.0),
        theme::text_muted(),
    );
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 24.0, 22.0), Sense::click());
    let box_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 8.0, rect.center().y),
        Vec2::splat(16.0),
    );
    let on = *value;
    let border = if on {
        theme::brand()
    } else {
        theme::text_faint()
    };
    if on {
        ui.painter().rect_filled(box_rect, 4.0, theme::brand());
    }
    ui.painter()
        .rect_stroke(box_rect, 4.0, Stroke::new(1.0, border), StrokeKind::Inside);
    if on {
        icons::paint(ui, Icon::Check, box_rect.shrink(3.0), theme::on_brand());
    }
    ui.painter().galley(
        Pos2::new(box_rect.right() + 8.0, rect.center().y - g.size().y * 0.5),
        g,
        theme::text_muted(),
    );
    if resp.clicked() {
        *value = !*value;
        true
    } else {
        false
    }
}

/// 输入框上方的 12px 标签。
pub(super) fn field_label(ui: &mut Ui, label: &str) {
    // 裸 layout_no_wrap 不会自动 tr_owned（AGENTS §7.1），这里显式翻译一次。
    let label = crate::i18n::tr_owned(label);
    let g = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(12.0),
        theme::text_muted(),
    );
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), g.size().y + 6.0),
        Sense::hover(),
    );
    ui.painter()
        .galley(Pos2::new(rect.left(), rect.top()), g, theme::text_muted());
}

/// 输入框本体（h-38 / rounded-lg / 透明底 + 发丝描边， input 样式）。
pub(super) fn input_box(ui: &mut Ui, hint: &str, value: &mut String, secret: bool) -> bool {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 38.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, 8.0, theme::segmented_track());
    ui.painter().rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let inner = rect.shrink2(Vec2::new(12.0, 9.0));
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
    if secret {
        edit = edit.password(true);
    }
    child.add(edit).changed()
}

/// 标签在上 + 输入框在下的表单行。
pub(super) fn labeled_input(ui: &mut Ui, label: &str, hint: &str, value: &mut String) -> bool {
    field_label(ui, label);
    input_box(ui, hint, value, false)
}

/// 标签在上 + 密码框。
pub(super) fn labeled_secret(ui: &mut Ui, label: &str, hint: &str, value: &mut String) -> bool {
    field_label(ui, label);
    input_box(ui, hint, value, true)
}

/// 两列表单（服务器 / 端口、用户名 / 密码）：行高 62（标签 18 + 6 + 输入框 38）。
pub(super) fn fields_two(
    ui: &mut Ui,
    gap: f32,
    left_w: Option<f32>,
    left: impl FnOnce(&mut Ui),
    right: impl FnOnce(&mut Ui),
) {
    let width = ui.available_width();
    let l = left_w.unwrap_or((width - gap) * 0.5).min(width - 40.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 62.0), Sense::hover());
    let lrect = Rect::from_min_size(rect.min, Vec2::new(l, 62.0));
    let rrect = Rect::from_min_size(
        Pos2::new(rect.left() + l + gap, rect.top()),
        Vec2::new((width - l - gap).max(40.0), 62.0),
    );
    {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(lrect)
                .layout(Layout::top_down(Align::Min)),
        );
        left(&mut child);
    }
    {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rrect)
                .layout(Layout::top_down(Align::Min)),
        );
        right(&mut child);
    }
}

/// 空态文案（py-6 居中 text-sm text-gray-400）。
pub(super) fn empty_block(ui: &mut Ui, text: &str) {
    // 空态文案是裸 layout_no_wrap 绘制，不会自动 tr_owned（AGENTS §7.1）。
    let text = crate::i18n::tr_owned(text);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 60.0), Sense::hover());
    let g = ui.painter().layout_no_wrap(
        text.to_owned(),
        FontId::proportional(13.0),
        theme::text_muted(),
    );
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::text_muted(),
    );
}

/// 「不翻译语言」chips（每个带 × 删除）。返回被删除的语言下标。
pub(super) fn chips_remove(ui: &mut Ui, items: &[(usize, &str)]) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let width = ui.available_width();
    let start = ui.cursor().min;
    let mut x = start.x;
    let mut rows = 0usize;
    let mut removed = None;
    for (idx, label) in items {
        let g = ui.painter().layout_no_wrap(
            (*label).to_owned(),
            FontId::proportional(12.0),
            theme::text_primary(),
        );
        let w = g.size().x + 34.0;
        if rows > 0 && x + w > start.x + width {
            rows += 1;
            x = start.x;
        } else if rows == 0 {
            rows = 1;
        }
        let y = start.y + (rows.saturating_sub(1)) as f32 * 32.0;
        let chip = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, 26.0));
        ui.painter()
            .rect_filled(chip, 13.0, theme::segmented_track());
        ui.painter().galley(
            Pos2::new(chip.left() + 10.0, chip.center().y - g.size().y * 0.5),
            g,
            theme::text_primary(),
        );
        let hit = Rect::from_center_size(
            Pos2::new(chip.right() - 12.0, chip.center().y),
            Vec2::splat(18.0),
        );
        let resp = ui.interact(
            hit,
            ui.scope_id().with(("chip_remove", idx)),
            Sense::click(),
        );
        icons::paint(
            ui,
            Icon::Close,
            Rect::from_center_size(hit.center(), Vec2::splat(10.0)),
            if resp.hovered() {
                RED
            } else {
                theme::text_muted()
            },
        );
        if resp.clicked() {
            removed = Some(*idx);
        }
        x = chip.right() + 8.0;
    }
    let h = rows as f32 * 32.0 - 6.0;
    ui.allocate_exact_size(Vec2::new(width, h.max(0.0)), Sense::hover());
    removed
}

/// 语言代码（与 NetExtra::target_langs 顺序一一对应）。
pub(super) fn target_lang_code(i: usize) -> &'static str {
    const CODES: [&str; 12] = [
        "zh-CN", "zh-TW", "en", "ja", "ru", "es", "de", "fr", "ko", "it", "pt", "ar",
    ];
    CODES.get(i).copied().unwrap_or("zh-CN")
}
