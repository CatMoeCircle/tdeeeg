//! 群组 / 频道编辑页共用的卡片、行、输入框与反馈原语。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontId, Layout, Margin, Pos2, Rect, Sense,
    Stroke, StrokeKind, Ui, Vec2,
};

use super::motion;

pub(super) const HEADER_H: f32 = 68.0;
pub(super) const CARD_RADIUS: u8 = 16;
pub(super) const ROW_PX: f32 = 16.0;
pub(super) const CONTENT_MAX: f32 = 1040.0;

const SWITCH_SIZE: Vec2 = Vec2::new(38.0, 22.0);
const ROW_RADIUS: u8 = 12;
const ICON_BADGE: f32 = 36.0;

pub(super) fn card_fill() -> Color32 {
    theme::card_bg()
}

pub(super) fn row_hover() -> Color32 {
    theme::blend(
        theme::card_bg(),
        theme::text_primary(),
        if theme::is_dark() { 0.11 } else { 0.065 },
    )
}

pub(super) fn row_hover_on(base: Color32, amount: f32) -> Color32 {
    let strength = amount.clamp(0.0, 1.0) * if theme::is_dark() { 0.11 } else { 0.065 };
    theme::blend(base, theme::text_primary(), strength)
}

pub(super) fn field_fill() -> Color32 {
    theme::blend(
        theme::card_bg(),
        theme::text_primary(),
        if theme::is_dark() { 0.07 } else { 0.035 },
    )
}

pub(super) fn icon_badge_fill() -> Color32 {
    theme::blend(
        theme::card_bg(),
        theme::text_primary(),
        if theme::is_dark() { 0.14 } else { 0.085 },
    )
}

fn row_pressed() -> Color32 {
    theme::selected_bg()
}

pub(super) fn row_divider_color() -> Color32 {
    theme::blend(theme::divider(), theme::card_bg(), 0.35)
}

fn accent_soft() -> Color32 {
    theme::brand_soft()
}

pub(super) fn paint_row_background(ui: &Ui, rect: Rect, resp: &egui::Response, enabled: bool) {
    let hover = motion::hover_amount(ui.ctx(), resp, enabled);
    let press = motion::press_amount(ui.ctx(), resp, enabled);
    if hover > 0.005 {
        ui.painter().rect_filled(
            rect.shrink2(Vec2::new(3.0, 2.0)),
            CornerRadius::same(ROW_RADIUS),
            fade(row_hover(), hover),
        );
    }
    if press > 0.005 {
        ui.painter().rect_filled(
            rect.shrink2(Vec2::new(3.0, 2.0)),
            CornerRadius::same(ROW_RADIUS),
            fade(row_pressed(), press * 0.72),
        );
    }
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
}

pub(super) fn paint_icon_badge(ui: &Ui, center: Pos2, icon: Icon, active: bool) {
    let badge = Rect::from_center_size(center, Vec2::splat(ICON_BADGE));
    ui.painter().rect_filled(
        badge,
        CornerRadius::same(11),
        if active {
            theme::brand_soft()
        } else {
            icon_badge_fill()
        },
    );
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(center, Vec2::splat(18.0)),
        if active {
            theme::brand()
        } else {
            theme::text_muted()
        },
    );
}

pub(super) fn section_head(ui: &mut Ui, label: &str) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::hover());
    let text = crate::i18n::tr_owned(label);
    let g = ui
        .painter()
        .layout_no_wrap(text, theme::medium_font(13.0), theme::text_muted());
    let text_w = g.size().x.min(rect.width() * 0.78);
    ui.painter().galley(
        Pos2::new(rect.left(), rect.center().y - g.size().y * 0.5),
        g,
        theme::text_muted(),
    );
    let line_x = (rect.left() + text_w + 10.0).min(rect.right() - 1.0);
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(line_x, rect.center().y),
            Vec2::new((rect.right() - line_x).max(0.0), 1.0),
        ),
        0.0,
        fade(theme::divider(), 0.7),
    );
    ui.add_space(2.0);
}

pub(super) fn section_title(ui: &mut Ui, label: &str) {
    section_head(ui, label);
    ui.add_space(10.0);
}

pub(super) fn section_end(ui: &mut Ui) {
    ui.add_space(18.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, 0.0, fade(theme::divider(), 0.65));
    ui.add_space(18.0);
}

pub(super) fn row_divider(ui: &mut Ui) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
    ui.painter().rect_filled(
        Rect::from_min_max(
            Pos2::new(rect.left() + ROW_PX, rect.top()),
            Pos2::new(rect.right() - ROW_PX, rect.bottom()),
        ),
        0.0,
        row_divider_color(),
    );
}

pub(super) fn app_card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let [shadow, _] = theme::glass_shadow_layers();
    let frame = egui::Frame::new()
        .fill(card_fill())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .shadow(shadow)
        .inner_margin(Margin::same(0));
    frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub(super) fn plain_pad(ui: &mut Ui, margin: Margin, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new().inner_margin(margin).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

pub(super) fn card_pad(ui: &mut Ui, margin: Margin, add: impl FnOnce(&mut Ui)) {
    app_card(ui, |ui| plain_pad(ui, margin, add));
}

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
    let width = galley.size().x;
    ui.painter().galley(pos, galley, color);
    widgets::paint_i18n_marker(ui, pos, &text, width, font_size);
}

pub(super) fn truncate_text(ui: &Ui, pos: Pos2, text: &str, size: f32, color: Color32, max_w: f32) {
    truncate_font(ui, pos, text, FontId::proportional(size), color, max_w);
}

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
            font_id: theme::medium_font(size),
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

fn row_text(ui: &Ui, rect: Rect, x: f32, text: &str, size: f32, color: Color32, max_w: f32) {
    let g = layout_row(ui, text, size, color, max_w);
    ui.painter()
        .galley(Pos2::new(x, rect.center().y - g.size().y * 0.5), g, color);
}

fn tail_value(ui: &Ui, cy: f32, right: f32, text: &str) -> f32 {
    let g = layout_row(ui, text, 12.0, theme::text_faint(), 600.0);
    let width = g.size().x;
    let text_rect = Rect::from_min_size(Pos2::new(right - width, cy - g.size().y * 0.5), g.size());
    ui.painter().galley(text_rect.min, g, theme::text_faint());
    text_rect.left()
}

fn tail_chevron(ui: &Ui, cy: f32, right: f32) -> f32 {
    icons::paint(
        ui,
        Icon::ChevronRight,
        Rect::from_center_size(Pos2::new(right - 8.0, cy), Vec2::splat(17.0)),
        theme::text_faint(),
    );
    right - 16.0
}

pub(super) fn page_hint(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
    truncate_text(
        ui,
        Pos2::new(rect.left(), rect.top() + 2.0),
        text,
        12.0,
        theme::text_faint(),
        rect.width(),
    );
}

pub(super) fn label_text(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 17.0), Sense::hover());
    truncate_text(
        ui,
        Pos2::new(rect.left(), rect.top() + 1.0),
        text,
        12.0,
        theme::text_faint(),
        rect.width(),
    );
}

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
    let width = g.size().x + 18.0;
    let rect = Rect::from_min_max(
        Pos2::new(right - width, center_y - 11.0),
        Pos2::new(right, center_y + 11.0),
    );
    ui.painter().rect_filled(rect, 11.0, bg);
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

pub(super) fn skeleton_block(ui: &Ui, rect: Rect, radius: f32) {
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8),
        theme::divider(),
    );
}

pub(super) fn primary_button(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    let label = crate::i18n::tr_owned(label);
    let g = ui
        .painter()
        .layout_no_wrap(label, theme::medium_font(14.0), theme::on_brand());
    let size = Vec2::new((g.size().x + 34.0).max(76.0), 44.0);
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = motion::hover_amount(ui.ctx(), &resp, enabled);
    let press = motion::press_amount(ui.ctx(), &resp, enabled);
    let fill = if !enabled {
        fade(theme::brand(), 0.38)
    } else if press > 0.02 {
        theme::brand_hover()
    } else {
        theme::blend(theme::brand(), theme::brand_hover(), hover)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(12), fill);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        fade(theme::on_brand(), if enabled { 1.0 } else { 0.72 }),
    );
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    enabled && resp.clicked()
}

pub(super) fn icon_action_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    active: bool,
    enabled: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::splat(44.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = motion::hover_amount(ui.ctx(), &resp, enabled);
    let press = motion::press_amount(ui.ctx(), &resp, enabled);
    if active || hover > 0.005 || press > 0.005 {
        let alpha = if active { 1.0 } else { hover.max(press) };
        ui.painter().rect_filled(
            rect.shrink(2.0),
            CornerRadius::same(12),
            fade(
                if active || press > 0.05 {
                    accent_soft()
                } else {
                    row_hover()
                },
                alpha,
            ),
        );
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(19.0)),
        fade(
            if active {
                theme::brand()
            } else {
                theme::text_muted()
            },
            if enabled { 1.0 } else { 0.45 },
        ),
    );
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        let tip = crate::i18n::tr_owned(label);
        resp.clone().on_hover_text(tip);
    }
    enabled && resp.clicked()
}

fn row_height(subtitle: Option<&str>) -> f32 {
    if subtitle.is_some() {
        64.0
    } else {
        54.0
    }
}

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
    paint_row_background(ui, rect, &resp, true);
    let cy = rect.center().y;
    let badge_center = Pos2::new(rect.left() + ROW_PX + ICON_BADGE * 0.5, cy);
    paint_icon_badge(ui, badge_center, icon, false);
    let x = badge_center.x + ICON_BADGE * 0.5 + 12.0;
    let mut right = rect.right() - ROW_PX;
    if chevron {
        right = tail_chevron(ui, cy, right) - 10.0;
    }
    if let Some(value) = value {
        right = tail_value(ui, cy, right, value) - 10.0;
    }
    let max_w = (right - x).max(40.0);
    if let Some(subtitle) = subtitle {
        let top = cy - 19.0;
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
            Pos2::new(x, top + 21.0),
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

fn paint_animated_switch(ui: &Ui, rect: Rect, progress: f32, opacity: f32) {
    let off = theme::blend(theme::card_bg(), theme::text_faint(), 0.28);
    let track = theme::blend(off, theme::brand(), progress);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(11), fade(track, opacity));
    let radius = rect.height() * 0.5 - 2.5;
    let x = rect.left() + 2.5 + radius + progress * (rect.width() - 5.0 - radius * 2.0);
    ui.painter().circle_filled(
        Pos2::new(x, rect.center().y),
        radius,
        fade(theme::on_brand(), opacity),
    );
}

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
    paint_row_background(ui, rect, &resp, !disabled);
    let opacity = if disabled { 0.5 } else { 1.0 };
    let cy = rect.center().y;
    let switch_left = rect.right() - ROW_PX - SWITCH_SIZE.x;
    let sw = Rect::from_min_size(
        Pos2::new(switch_left, cy - SWITCH_SIZE.y * 0.5),
        SWITCH_SIZE,
    );
    let progress = motion::toggle_amount(ui.ctx(), resp.id.with("switch"), *value);
    paint_animated_switch(ui, sw, progress, opacity);
    let x = rect.left() + ROW_PX;
    let max_w = (switch_left - 12.0 - x).max(40.0);
    if let Some(subtitle) = subtitle {
        let top = cy - 19.0;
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
            Pos2::new(x, top + 21.0),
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
    paint_row_background(ui, rect, &resp, !disabled);
    let opacity = if disabled { 0.5 } else { 1.0 };
    let cy = rect.center().y;
    let badge_center = Pos2::new(rect.left() + ROW_PX + ICON_BADGE * 0.5, cy);
    paint_icon_badge(ui, badge_center, icon, false);
    let x = badge_center.x + ICON_BADGE * 0.5 + 12.0;
    let switch_left = rect.right() - ROW_PX - SWITCH_SIZE.x;
    let sw = Rect::from_min_size(
        Pos2::new(switch_left, cy - SWITCH_SIZE.y * 0.5),
        SWITCH_SIZE,
    );
    let progress = motion::toggle_amount(ui.ctx(), resp.id.with("switch"), *value);
    paint_animated_switch(ui, sw, progress, opacity);
    let max_w = (switch_left - 12.0 - x).max(40.0);
    if let Some(subtitle) = subtitle {
        let top = cy - 19.0;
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
            Pos2::new(x, top + 21.0),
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

pub(super) fn switch_flat_row(
    ui: &mut Ui,
    title: &str,
    subtitle: Option<&str>,
    disabled: bool,
    value: &mut bool,
) -> bool {
    let height = 44.0;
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
            Pos2::new(x, rect.top() + 1.0),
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
            Pos2::new(x, cy - 9.0),
            title,
            14.0,
            fade(theme::text_primary(), opacity),
            max_w,
        );
    }
    let progress = motion::toggle_amount(ui.ctx(), resp.id.with("switch"), *value);
    paint_animated_switch(ui, sw, progress, opacity);
    if !disabled && resp.clicked() {
        *value = !*value;
        return true;
    }
    false
}

pub(super) fn danger_row(ui: &mut Ui, icon: Icon, label: &str) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::click());
    let hover = motion::hover_amount(ui.ctx(), &resp, true);
    let press = motion::press_amount(ui.ctx(), &resp, true);
    let emphasis = hover.max(press * 0.8);
    let fill = theme::blend(theme::card_bg(), theme::error(), emphasis * 0.065);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(CARD_RADIUS), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(CARD_RADIUS),
        Stroke::new(
            1.0,
            theme::blend(theme::divider(), theme::error(), 0.16 + emphasis * 0.24),
        ),
        StrokeKind::Inside,
    );
    let cy = rect.center().y;
    let center = Pos2::new(rect.left() + ROW_PX + ICON_BADGE * 0.5, cy);
    ui.painter().rect_filled(
        Rect::from_center_size(center, Vec2::splat(ICON_BADGE)),
        CornerRadius::same(11),
        theme::blend(theme::card_bg(), theme::error(), 0.10),
    );
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(center, Vec2::splat(18.0)),
        theme::error(),
    );
    let x = center.x + ICON_BADGE * 0.5 + 12.0;
    row_text(
        ui,
        rect,
        x,
        label,
        14.0,
        theme::error(),
        (rect.right() - ROW_PX - x).max(40.0),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

fn paint_input_frame(ui: &Ui, rect: Rect, editable: bool) {
    let fill = if editable {
        field_fill()
    } else {
        theme::blend(field_fill(), theme::window_bg(), 0.35)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(12), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
}

fn paint_focus_border(ui: &Ui, rect: Rect) {
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.5, theme::brand()),
        StrokeKind::Inside,
    );
}

pub(super) fn single_field(
    ui: &mut Ui,
    rect: Rect,
    hint: &str,
    value: &mut String,
    editable: bool,
) -> bool {
    let hint = crate::i18n::tr_owned(hint);
    paint_input_frame(ui, rect, editable);
    let inner = rect.shrink2(Vec2::new(12.0, 7.0));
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
        paint_focus_border(ui, rect);
    }
    resp.changed()
}

pub(super) fn multiline_field(
    ui: &mut Ui,
    rect: Rect,
    hint: &str,
    value: &mut String,
    editable: bool,
) -> bool {
    let hint = crate::i18n::tr_owned(hint);
    paint_input_frame(ui, rect, editable);
    let inner = rect.shrink2(Vec2::new(12.0, 7.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(inner);
    let edit = egui::TextEdit::multiline(value)
        .frame(egui::Frame::NONE)
        .margin(Margin::same(0))
        .hint_text(hint)
        .font(FontId::proportional(14.0))
        .desired_width(inner.width())
        .desired_rows(3);
    let edit = if editable {
        edit
    } else {
        edit.interactive(false)
    };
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
        paint_focus_border(ui, rect);
    }
    changed
}

pub(super) fn search_field(
    ui: &mut Ui,
    query: &mut String,
    hint: &str,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
    paint_input_frame(ui, rect, true);
    let icon_center = Pos2::new(rect.left() + 16.0, rect.center().y);
    icons::paint(
        ui,
        Icon::Search,
        Rect::from_center_size(icon_center, Vec2::splat(18.0)),
        theme::text_faint(),
    );
    let inner = Rect::from_min_max(
        Pos2::new(icon_center.x + 15.0, rect.top() + 8.0),
        Pos2::new(rect.right() - 12.0, rect.bottom() - 8.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center))
            .id_salt(id_salt),
    );
    let resp = child.add(
        egui::TextEdit::singleline(query)
            .frame(egui::Frame::NONE)
            .margin(Margin::same(0))
            .hint_text(crate::i18n::tr_owned(hint))
            .font(FontId::proportional(14.0))
            .desired_width(inner.width()),
    );
    if resp.has_focus() {
        paint_focus_border(ui, rect);
    }
    resp.changed()
}

pub(super) fn loading_skeleton(ui: &mut Ui, rows: usize, avatar: bool) {
    let width = ui.available_width();
    if avatar {
        for n in 0..rows {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 68.0), Sense::hover());
            let cy = rect.center().y;
            ui.painter()
                .circle_filled(Pos2::new(rect.left() + 36.0, cy), 21.0, theme::divider());
            let bar_left = rect.left() + 68.0;
            let bar_w = (width - 116.0).max(40.0);
            let widths = [0.72, 0.54, 0.81, 0.63, 0.88, 0.58];
            let w0 = widths[n % widths.len()] as f32 * bar_w;
            skeleton_block(
                ui,
                Rect::from_min_size(Pos2::new(bar_left, cy - 13.0), Vec2::new(w0, 14.0)),
                5.0,
            );
            let w1 = widths[(n * 3 + 1) % widths.len()] as f32 * bar_w;
            skeleton_block(
                ui,
                Rect::from_min_size(Pos2::new(bar_left, cy + 4.0), Vec2::new(w1, 12.0)),
                5.0,
            );
        }
        return;
    }
    let widths = [0.72, 0.54, 0.81, 0.63, 0.88, 0.58];
    for n in 0..rows {
        let extra = if n % 2 == 0 { 54.0 } else { 0.0 };
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 88.0 + extra), Sense::hover());
        let left = rect.left();
        skeleton_block(
            ui,
            Rect::from_min_size(Pos2::new(left, rect.top() + 4.0), Vec2::new(112.0, 14.0)),
            5.0,
        );
        skeleton_block(
            ui,
            Rect::from_min_size(Pos2::new(left, rect.top() + 30.0), Vec2::new(width, 50.0)),
            16.0,
        );
        if extra > 0.0 {
            skeleton_block(
                ui,
                Rect::from_min_size(
                    Pos2::new(left, rect.top() + 92.0),
                    Vec2::new(width * widths[(n + 2) % widths.len()] as f32, 50.0),
                ),
                16.0,
            );
        }
    }
}

pub(super) fn error_row(ui: &mut Ui, error: &str) {
    let error = crate::i18n::tr_owned(error);
    app_card(ui, |ui| {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 104.0), Sense::hover());
        let center = Pos2::new(rect.center().x, rect.top() + 38.0);
        ui.painter().circle_filled(
            center,
            20.0,
            theme::blend(theme::card_bg(), theme::error(), 0.12),
        );
        icons::paint(
            ui,
            Icon::AlertTriangle,
            Rect::from_center_size(center, Vec2::splat(19.0)),
            theme::error(),
        );
        let g = ui
            .painter()
            .layout_no_wrap(error, theme::medium_font(13.0), theme::text_muted());
        ui.painter().galley(
            Pos2::new(rect.center().x - g.size().x * 0.5, center.y + 30.0),
            g,
            theme::text_muted(),
        );
    });
}

pub(super) fn empty_hint(ui: &mut Ui, text: &str) {
    let text = crate::i18n::tr_owned(text);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 80.0), Sense::hover());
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

pub(super) fn fade(color: Color32, opacity: f32) -> Color32 {
    let alpha = (color.a() as f32 * opacity.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

pub(super) fn unix_now() -> i32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i32::MAX as u64) as i32)
        .unwrap_or(0)
}
