//! 共享常量、格式化、文本 / 弹窗小工具，以及 Stars / Gram 收入页共用的列表控件
//! （交易列表容器、套餐列表、表单字段、文字链接）。

use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;

// ── 固定色（只用于金额涨跌 / 图标磁贴 / 图表这类小面积装饰）──
pub(super) const GREEN: Color32 = Color32::from_rgb(0x2b, 0xa4, 0x71);
pub(super) const RED: Color32 = Color32::from_rgb(0xd5, 0x49, 0x41);
pub(super) const AMBER: Color32 = Color32::from_rgb(0xb4, 0x53, 0x09);
pub(super) const GOLD: Color32 = Color32::from_rgb(0xf5, 0xa6, 0x23);

// ── 通用小工具 ─────────────────────────────────────────────

/// 水平居中画一行文字，返回宽度。
pub(super) fn centered(
    ui: &Ui,
    center_x: f32,
    y: f32,
    text: &str,
    size: f32,
    color: Color32,
) -> f32 {
    let g = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    let w = g.size().x;
    ui.painter()
        .galley(Pos2::new(center_x - w * 0.5, y), g, color);
    w
}

/// 水平右对齐画一行文字（金额列），垂直以 center_y 居中。
pub(super) fn right_aligned(
    ui: &Ui,
    right_x: f32,
    center_y: f32,
    text: &str,
    size: f32,
    color: Color32,
) {
    let g = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    ui.painter().galley(
        Pos2::new(right_x - g.size().x, center_y - g.size().y * 0.5),
        g,
        color,
    );
}

/// 自动换行的段落文字（说明 / 警告）。
pub(super) fn paragraph(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let text = crate::i18n::tr_owned(text);
    ui.add(egui::Label::new(egui::RichText::new(text).size(size).color(color)).wrap());
    ui.add_space(2.0);
}

// ── Stars 主视觉：实时 3D 金星由 star3d_view 模块渲染 ──────────────

/// 单行截断文字（磁贴名称 / 地址）。
pub(super) fn paint_clipped(ui: &Ui, pos: Pos2, text: &str, size: f32, color: Color32, max_w: f32) {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let g = ui.painter().layout_job(job);
    ui.painter().galley(pos, g, color);
}

/// 弹窗外框（ModalDialog：白/玻璃底、圆角 16、1px 描边、阴影）。
pub(super) fn modal_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::card_bg())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(16)
        .inner_margin(egui::Margin::same(20))
        .shadow(theme::glass_shadow())
}

/// 弹窗标题。
pub(super) fn modal_title(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(rect.left(), rect.top() + 4.0),
        text,
        16.0,
        theme::text_primary(),
    );
    ui.add_space(6.0);
}

/// 弹窗底部按钮（右对齐）：返回（次要按钮是否点击，主按钮是否点击）。
pub(super) fn modal_footer(
    ui: &mut Ui,
    primary: Option<&str>,
    secondary: Option<&str>,
) -> (bool, bool) {
    let mut primary_clicked = false;
    let mut secondary_clicked = false;
    ui.add_space(10.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if let Some(primary) = primary {
            primary_clicked = kit::button(ui, primary, true);
        }
        if let Some(secondary) = secondary {
            secondary_clicked = kit::button(ui, secondary, false);
        }
    });
    (secondary_clicked, primary_clicked)
}

/// Star 数格式化（Intl.NumberFormat 中文：千分位逗号）。
pub(super) fn format_stars(value: u32) -> String {
    let digits = value.to_string();
    let bytes = digits.as_bytes();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, byte) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(*byte as char);
    }
    out
}

/// Gram 数量格式化（formatGram：常规划 2 位，不足 1 Gram 划 4 位，去掉尾随 0）。
pub(super) fn format_gram(raw: &str) -> String {
    let value: f64 = raw.trim().parse().unwrap_or(0.0);
    let abs = value.abs();
    let digits = if abs > 0.0 && abs < 1.0 { 4 } else { 2 };
    let mut text = format!("{value:.digits$}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

// ── Stars / Gram 收入页共用控件 ──────────────────────────────

/// 页头之外的滚动内容：max-w-2xl（672）水平居中，底部留 pb-10（40）。
pub(super) fn detail_page_body(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    kit::page_body(ui, id, |ui| {
        let full = ui.available_width();
        let col_w = 672.0_f32.min((full - 32.0).max(280.0));
        let pad = ((full - col_w) * 0.5).max(0.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(pad);
            ui.vertical(|ui| {
                ui.set_width(col_w);
                add(ui);
                ui.add_space(40.0);
            });
        });
    });
}

pub(super) fn plan_list(
    ui: &mut Ui,
    plans: &[&crate::settings::wallet::StarPlan],
    selected: Option<usize>,
) -> Option<usize> {
    let row_h = 44.0;
    let (list, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), row_h * plans.len() as f32),
        Sense::hover(),
    );
    ui.painter().rect_stroke(
        list,
        12.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let mut clicked = None;
    for (i, plan) in plans.iter().enumerate() {
        let row = Rect::from_min_size(
            Pos2::new(list.left(), list.top() + i as f32 * row_h),
            Vec2::new(list.width(), row_h),
        );
        let response = ui.interact(row, ui.scope_id().with(("star_plan", i)), Sense::click());
        if selected == Some(i) || response.hovered() {
            ui.painter().rect_filled(
                row,
                0.0,
                if selected == Some(i) {
                    theme::list_hover()
                } else {
                    theme::segmented_track()
                },
            );
        }
        if response.clicked() {
            clicked = Some(i);
        }
        if i > 0 {
            ui.painter().line_segment(
                [
                    Pos2::new(row.left(), row.top()),
                    Pos2::new(row.right(), row.top()),
                ],
                Stroke::new(1.0, theme::divider()),
            );
        }
        icons::paint(
            ui,
            Icon::Star,
            Rect::from_center_size(
                Pos2::new(row.left() + 26.0, row.center().y),
                Vec2::splat(20.0),
            ),
            GOLD,
        );
        widgets::text(
            ui,
            Pos2::new(row.left() + 48.0, row.center().y - 9.0),
            &format_stars(plan.stars),
            14.0,
            theme::text_primary(),
        );
        right_aligned(
            ui,
            row.right() - 16.0,
            row.center().y,
            &plan.price,
            14.0,
            theme::text_muted(),
        );
    }
    ui.add_space(4.0);
    clicked
}

/// 弹窗里的表单字段（BaseInput：12px 说明 + 输入框）。
pub(super) fn form_field(
    ui: &mut Ui,
    label: &str,
    hint: &str,
    value: &mut String,
    secret: bool,
) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 62.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(rect.left(), rect.top() + 1.0),
        label,
        12.0,
        theme::text_muted(),
    );
    let field = Rect::from_min_max(
        Pos2::new(rect.left(), rect.top() + 22.0),
        Pos2::new(rect.right(), rect.top() + 60.0),
    );
    ui.painter()
        .rect_filled(field, 8.0, theme::segmented_track());
    ui.painter().rect_stroke(
        field,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let inner = field.shrink2(Vec2::new(10.0, 8.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let mut edit = egui::TextEdit::singleline(value)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::same(0))
        .hint_text(hint)
        .font(FontId::proportional(14.0))
        .desired_width(inner.width());
    if secret {
        edit = edit.password(true);
    }
    child.add(edit).changed()
}

/// 行内文字链接。返回是否点击。
pub(super) fn text_link(ui: &mut Ui, label: &str, color: Color32) -> bool {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.0), color);
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(galley.size().x + 4.0, galley.size().y + 6.0),
        Sense::click(),
    );
    ui.painter().galley(
        Pos2::new(rect.left() + 2.0, rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
    if resp.hovered() {
        ui.painter().line_segment(
            [
                Pos2::new(rect.left() + 2.0, rect.bottom() - 2.0),
                Pos2::new(rect.right() - 2.0, rect.bottom() - 2.0),
            ],
            Stroke::new(1.0, color),
        );
    }
    resp.clicked()
}
