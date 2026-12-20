//! 开发者选项页控件：大写区块标题、灰底输入框、带按钮输入行、更新行 / Option 行、
//! 翻译门控结果卡。

use crate::settings::net::{DevLangResult, DevUpdate};
use crate::theme;
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2,
};

use super::common::{card_soft_fill, soft, text_truncated};

/// 开发者页的区块标题：gray-900 uppercase tracking-wider，下方 16pt（mb-4）。
pub(super) fn dev_heading(ui: &mut Ui, label: &str) {
    let text = label.to_uppercase();
    let g = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(14.0), theme::text_primary());
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), g.size().y.max(18.0)),
        Sense::hover(),
    );
    ui.painter().galley(
        Pos2::new(rect.left(), rect.center().y - g.size().y * 0.5),
        g,
        theme::text_primary(),
    );
    ui.add_space(16.0);
}

/// 多行输入框（开发者页文本域 / 导出语言包输入）。
pub(super) fn text_area(ui: &mut Ui, hint: &str, value: &mut String, rows: usize) -> bool {
    let width = ui.available_width();
    let rows = rows.max(1);
    let height = 16.0 + rows as f32 * 20.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    ui.painter()
        .rect_filled(rect, 8.0, theme::segmented_track());
    let inner = rect.shrink2(Vec2::new(12.0, 8.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    child
        .add(
            egui::TextEdit::multiline(value)
                .frame(egui::Frame::NONE)
                .margin(Margin::same(0))
                .hint_text(hint)
                .font(FontId::monospace(13.0))
                .desired_width(inner.width())
                .desired_rows(rows),
        )
        .changed()
}

// ── 开发者选项 ─────────────────────────────────────────────

pub(super) const SUCCESS: Color32 = Color32::from_rgb(0x2b, 0xa4, 0x71);
pub(super) const WARNING: Color32 = Color32::from_rgb(0xe3, 0x73, 0x18);

/// 开发者页输入框（bg-gray-100 rounded-lg 灰底填充、无描边、等宽字体）。
pub(super) fn dev_input_box(ui: &mut Ui, hint: &str, value: &mut String) -> bool {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 38.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, 8.0, theme::segmented_track());
    let inner = rect.shrink2(Vec2::new(12.0, 9.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child
        .add(
            egui::TextEdit::singleline(value)
                .frame(egui::Frame::NONE)
                .margin(Margin::same(0))
                .hint_text(hint)
                .font(FontId::monospace(13.0))
                .desired_width(inner.width()),
        )
        .changed()
}

/// 输入框 + 右侧主按钮（发送 TDLib 方法 / 导出语言包）。输入框与按钮间距 8。
pub(super) fn input_with_button(
    ui: &mut Ui,
    hint: &str,
    value: &mut String,
    label: &str,
    primary: bool,
) -> bool {
    let width = ui.available_width();
    let gap = 8.0;
    // 与 kit::button 的宽度公式保持一致，按钮左侧到输入框正好是 8。
    let btn_w = (ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(13.5), Color32::WHITE)
        .size()
        .x
        + 40.0)
        .max(96.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 38.0), Sense::hover());
    let ir = Rect::from_min_size(rect.min, Vec2::new((width - btn_w - gap).max(80.0), 38.0));
    {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(ir)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let _ = dev_input_box(&mut child, hint, value);
    }
    let br = Rect::from_min_size(
        Pos2::new(rect.right() - btn_w, rect.top()),
        Vec2::new(btn_w, 38.0),
    );
    let mut clicked = false;
    {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(br)
                .layout(Layout::right_to_left(Align::Center)),
        );
        if kit::button(&mut child, label, primary) {
            clicked = true;
        }
    }
    clicked
}

/// 「最近 update」行：类型 + 时间 + 摘要 + 复制按钮。
pub(super) fn dev_update_row(ui: &mut Ui, u: &DevUpdate) -> bool {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 46.0), Sense::hover());
    let tg = ui
        .painter()
        .layout_no_wrap(u.kind.clone(), FontId::monospace(12.0), theme::brand());
    let type_w = tg.size().x;
    ui.painter().galley(
        Pos2::new(rect.left() + 12.0, rect.top() + 6.0),
        tg,
        theme::brand(),
    );
    widgets::raw_text(
        ui,
        Pos2::new(rect.left() + 12.0 + type_w + 8.0, rect.top() + 7.0),
        &u.time,
        10.5,
        theme::text_faint(),
    );
    let btn_w = 58.0;
    text_truncated(
        ui,
        Pos2::new(rect.left() + 12.0, rect.top() + 25.0),
        &u.preview,
        11.0,
        theme::text_muted(),
        (rect.width() - btn_w - 36.0).max(40.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                Pos2::new(rect.right() - btn_w - 12.0, rect.top() + 9.0),
                Pos2::new(rect.right() - 12.0, rect.bottom() - 9.0),
            ))
            .layout(Layout::right_to_left(Align::Center)),
    );
    kit::small_button(&mut child, "Copy", false)
}

/// Option 状态行：name = value（mono）。
pub(super) fn dev_option_row(ui: &mut Ui, name: &str, value: &str) {
    let g = ui.painter().layout(
        format!("{} = {}", name, value),
        FontId::monospace(12.0),
        theme::text_muted(),
        ui.available_width() - 24.0,
    );
    let height = g.size().y + 16.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    ui.painter().galley(
        Pos2::new(rect.left() + 12.0, rect.top() + 8.0),
        g,
        theme::text_muted(),
    );
}

/// 行内小胶囊（语言识别测试的目标语言 / 排除语言提示）。
pub(super) fn pill_inline(ui: &mut Ui, text: &str) {
    let g = ui.painter().layout_no_wrap(
        text.to_owned(),
        FontId::proportional(11.0),
        theme::text_muted(),
    );
    let w = g.size().x + 16.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 20.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, 10.0, theme::segmented_track());
    ui.painter().galley(
        Pos2::new(rect.left() + 8.0, rect.center().y - g.size().y * 0.5),
        g,
        theme::text_muted(),
    );
}

/// 翻译门控测试结果卡（绿色/琥珀色头部 + 识别语言 / 置信度 / 候选）。
pub(super) fn lang_result_card(ui: &mut Ui, r: &DevLangResult) {
    let failed = !r.error.is_empty();
    let should = r.should_translate && !failed;
    let (head_bg, head_fg) = if should {
        (
            soft(SUCCESS, if theme::is_dark() { 40 } else { 32 }),
            SUCCESS,
        )
    } else {
        (
            soft(WARNING, if theme::is_dark() { 40 } else { 32 }),
            WARNING,
        )
    };
    let width = ui.available_width();
    egui::Frame::new()
        .fill(card_soft_fill())
        .corner_radius(CornerRadius::same(12))
        .stroke(Stroke::new(1.0, theme::divider()))
        .inner_margin(Margin::same(0))
        .show(ui, |ui| {
            ui.set_width(width);
            let (hrect, _) = ui.allocate_exact_size(Vec2::new(width, 54.0), Sense::hover());
            ui.painter().rect_filled(
                Rect::from_min_size(hrect.min, Vec2::new(width, 54.0)),
                CornerRadius {
                    nw: 12,
                    ne: 12,
                    sw: 0,
                    se: 0,
                },
                head_bg,
            );
            widgets::raw_text(
                ui,
                Pos2::new(hrect.left() + 16.0, hrect.top() + 12.0),
                if failed {
                    "识别失败"
                } else if should {
                    "own.web.should_translate_a53a70b6"
                } else {
                    "own.web.skip_translation_f0d0b4e3"
                },
                14.0,
                head_fg,
            );
            widgets::raw_text(
                ui,
                Pos2::new(hrect.left() + 16.0, hrect.top() + 32.0),
                &format!(
                    "reason={}",
                    if failed {
                        r.error.as_str()
                    } else {
                        r.reason.as_str()
                    }
                ),
                10.5,
                theme::text_muted(),
            );
            let badge = format!("shouldTranslate={}", if should { "true" } else { "false" });
            let g = ui
                .painter()
                .layout_no_wrap(badge, FontId::monospace(11.0), head_fg);
            let bw = g.size().x + 16.0;
            let brect = Rect::from_min_size(
                Pos2::new(hrect.right() - 16.0 - bw, hrect.center().y - 11.0),
                Vec2::new(bw, 22.0),
            );
            ui.painter().rect_filled(brect, 6.0, head_bg);
            ui.painter().galley(
                Pos2::new(brect.left() + 8.0, brect.center().y - g.size().y * 0.5),
                g,
                head_fg,
            );

            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 62.0), Sense::hover());
            let label_w = 88.0;
            widgets::raw_text(
                ui,
                Pos2::new(rect.left() + 16.0, rect.top() + 12.0),
                "own.web.detected_8385b75b",
                12.0,
                theme::text_muted(),
            );
            let lang = if r.detected_language.is_empty() {
                "—".to_owned()
            } else {
                r.detected_language.clone()
            };
            let g =
                ui.painter()
                    .layout_no_wrap(lang, FontId::monospace(13.0), theme::text_primary());
            ui.painter().galley(
                Pos2::new(rect.left() + label_w, rect.top() + 10.0),
                g,
                theme::text_primary(),
            );
            widgets::raw_text(
                ui,
                Pos2::new(rect.left() + 16.0, rect.top() + 35.0),
                "own.web.confidence_b78c2dc2",
                12.0,
                theme::text_muted(),
            );
            let conf = if r.confidence > 0.0 {
                format!("{:.2}%", r.confidence * 100.0)
            } else {
                "—".to_owned()
            };
            widgets::raw_text(
                ui,
                Pos2::new(rect.left() + label_w, rect.top() + 34.0),
                &conf,
                13.0,
                theme::text_primary(),
            );

            if !r.candidates.is_empty() {
                kit::divider(ui);
                let (crect, _) = ui.allocate_exact_size(
                    Vec2::new(width, 24.0 + r.candidates.len() as f32 * 24.0),
                    Sense::hover(),
                );
                widgets::raw_text(
                    ui,
                    Pos2::new(crect.left() + 16.0, crect.top() + 6.0),
                    "own.web.candidates_48cb30a1",
                    11.0,
                    theme::text_faint(),
                );
                for (i, (lang, score)) in r.candidates.iter().take(4).enumerate() {
                    let y = crect.top() + 24.0 + i as f32 * 24.0;
                    widgets::raw_text(
                        ui,
                        Pos2::new(crect.left() + label_w, y),
                        lang,
                        12.0,
                        theme::text_primary(),
                    );
                    let g = ui.painter().layout_no_wrap(
                        format!("{:.2}%", score * 100.0),
                        FontId::monospace(11.0),
                        theme::text_muted(),
                    );
                    ui.painter().galley(
                        Pos2::new(crect.right() - 16.0 - g.size().x, y + 1.0),
                        g,
                        theme::text_muted(),
                    );
                }
            }
        });
}
