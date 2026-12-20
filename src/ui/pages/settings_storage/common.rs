//! 数据和存储各页共享的常量与绘制小部件（单位换算、图标、圆形底、危险按钮、确认条）。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

// ── 行内强调色（小面积：危险操作 / 设备磁贴 / 琥珀提示；和现有页面一致）──
pub(super) const RED: Color32 = Color32::from_rgb(0xef, 0x44, 0x44);
pub(super) const TEAL: Color32 = Color32::from_rgb(0x0d, 0x94, 0x88);
pub(super) const AMBER: Color32 = Color32::from_rgb(0xb4, 0x53, 0x09);

// ── 通用小部件（本文件私有）─────────────────────────────────

pub(super) fn fmt_mb(mb: u32) -> String {
    if mb >= 1024 {
        format!("{:.2} GB", mb as f32 / 1024.0)
    } else {
        format!("{mb} MB")
    }
}

/// Lucide chevron（向下/向上）：egui 侧没有 ChevronDown 图标枚举，用两段线绘制。
pub(super) fn chevron(ui: &Ui, center: Pos2, up: bool, color: Color32) {
    let (near, far) = if up { (2.6, -2.6) } else { (-2.6, 2.6) };
    let stroke = Stroke::new(1.6, color);
    ui.painter().line_segment(
        [
            Pos2::new(center.x - 4.5, center.y + near),
            Pos2::new(center.x, center.y + far),
        ],
        stroke,
    );
    ui.painter().line_segment(
        [
            Pos2::new(center.x, center.y + far),
            Pos2::new(center.x + 4.5, center.y + near),
        ],
        stroke,
    );
}

/// 圆形软底图标（设备行 / 数据位置卡）。
pub(super) fn circle_icon(
    ui: &Ui,
    center: Pos2,
    diameter: f32,
    icon: Icon,
    bg: Color32,
    fg: Color32,
) {
    ui.painter().circle_filled(center, diameter * 0.5, bg);
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(center, Vec2::splat(diameter * 0.5)),
        fg,
    );
}

/// 红色危险小按钮。
pub(super) fn red_button(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    let g =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(12.0), Color32::WHITE);
    let w = (g.size().x + 26.0).max(64.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    let fill = if !enabled {
        Color32::from_rgba_unmultiplied(0xef, 0x44, 0x44, 102)
    } else if resp.hovered() {
        Color32::from_rgb(0xdc, 0x26, 0x26)
    } else {
        RED
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        Color32::WHITE,
    );
    enabled && resp.clicked()
}

/// 红色描边全宽按钮（「终止所有其他会话」：border-red-200 text-red-500 text-xs py-1.5）。
pub(super) fn danger_outline_button(ui: &mut Ui, label: &str) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
    let fill = if resp.hovered() {
        Color32::from_rgba_unmultiplied(0xef, 0x44, 0x44, 18)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    ui.painter().rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(0xef, 0x44, 0x44, 80)),
        StrokeKind::Inside,
    );
    let g = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.0), RED);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        RED,
    );
    resp.clicked()
}

/// 有页头动作的页面内容区：页头固定、内容独立滚动（与 kit::page_scaffold 的内容区一致）。
pub(super) fn header_scroll_body(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    kit::page_body(ui, ("settings_page", title), |ui| {
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 24,
                right: 24,
                top: 8,
                bottom: 24,
            })
            .show(ui, |ui| {
                ui.add_space(8.0);
                add(ui);
                ui.add_space(24.0);
            });
    });
}

/// 扁平单行输入框（填满 rect，无边框，供外框自绘）。
pub(super) fn flat_input(ui: &mut Ui, rect: Rect, value: &mut String, hint: &str) -> bool {
    let inner = rect.shrink2(Vec2::new(8.0, 4.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child
        .add(
            egui::TextEdit::singleline(value)
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::same(0))
                .hint_text(crate::i18n::tr_owned(hint))
                .font(FontId::proportional(14.0))
                .desired_width(inner.width()),
        )
        .changed()
}

pub(super) fn paint_check(ui: &Ui, rect: Rect, checked: bool) {
    if checked {
        ui.painter().rect_filled(rect, 4.0, theme::brand());
        icons::paint(ui, Icon::Check, rect.shrink(2.0), theme::on_brand());
    } else {
        ui.painter().rect_stroke(
            rect,
            4.0,
            Stroke::new(1.5, theme::text_faint()),
            StrokeKind::Inside,
        );
    }
}

/// 行内确认条：左侧说明 + 右侧「取消 / 动作」。返回 Some(true)=确认，Some(false)=取消。
pub(super) fn confirm_strip(ui: &mut Ui, text: &str, action: &str) -> Option<bool> {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 54.0), Sense::hover());
    ui.painter().rect_filled(
        Rect::from_min_max(
            Pos2::new(rect.left(), rect.top() + 4.0),
            Pos2::new(rect.right(), rect.bottom() - 4.0),
        ),
        10.0,
        theme::segmented_track(),
    );
    widgets::text(
        ui,
        Pos2::new(rect.left() + 16.0, rect.center().y - 7.0),
        text,
        12.0,
        theme::text_muted(),
    );
    let mut result = None;
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                Pos2::new(rect.right() - 196.0, rect.top() + 10.0),
                Pos2::new(rect.right() - 8.0, rect.bottom() - 10.0),
            ))
            .layout(Layout::right_to_left(Align::Center)),
    );
    if kit::small_button(&mut child, action, true) {
        result = Some(true);
    }
    if kit::small_button(&mut child, &crate::i18n::tr("Cancel", "Cancel"), false) {
        result = Some(false);
    }
    result
}
