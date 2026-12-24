//! 会话行 / 归档行的尺寸常量、文本测量与未读角标度量（行高、头像边长、正文排版、99+ 角标宽）。

use eframe::egui::{self, Color32, Galley, Pos2, Ui};
use std::sync::Arc;

/// 会话行高度：p-2.5 mb-0.5 = 10 + 48(头像) + 10 + 2 = 70。
pub const ROW_H: f32 = 70.0;
/// 「已归档」入口行高度：同样的 p-2.5 + mb-1 = 10 + 48 + 10 + 4 = 72。
pub const ARCHIVE_ROW_H: f32 = 72.0;
pub(super) const AVATAR: f32 = 48.0;
pub(super) const ROW_PAD: f32 = 10.0;

// ── 文本工具 ────────────────────────────────────────────────

pub(super) fn layout_single(
    ui: &Ui,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
) -> Arc<Galley> {
    layout_single_weighted(
        ui,
        text,
        size,
        color,
        max_w,
        crate::theme::TextWeight::Regular,
    )
}

/// 同 [`layout_single`]，并指定字重（会话标题使用 Bold）。
pub(super) fn layout_single_weighted(
    ui: &Ui,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
    weight: crate::theme::TextWeight,
) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: crate::theme::font(size, weight),
            color,
            ..Default::default()
        },
    );
    if max_w.is_finite() {
        job.wrap.max_width = max_w.max(1.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        job.wrap.overflow_character = Some('…');
    }
    ui.painter().layout_job(job)
}

pub(super) fn galley_w(ui: &Ui, text: &str, size: f32) -> f32 {
    galley_w_weighted(ui, text, size, crate::theme::TextWeight::Regular)
}

/// 同 [`galley_w`]，并指定字重（角标数字要按实际绘制字重量宽）。
pub(super) fn galley_w_weighted(
    ui: &Ui,
    text: &str,
    size: f32,
    weight: crate::theme::TextWeight,
) -> f32 {
    layout_single_weighted(ui, text, size, Color32::WHITE, f32::INFINITY, weight)
        .size()
        .x
}

pub(super) fn paint_text(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
) -> f32 {
    paint_text_weighted(
        ui,
        pos,
        text,
        size,
        color,
        max_w,
        crate::theme::TextWeight::Regular,
    )
}

/// 同 [`paint_text`]，并指定字重。
pub(super) fn paint_text_weighted(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
    weight: crate::theme::TextWeight,
) -> f32 {
    let g = layout_single_weighted(ui, text, size, color, max_w, weight);
    let w = g.size().x;
    ui.painter().galley(pos, g, color);
    w
}

// ── 未读角标 ──

pub(super) fn unread_text(unread: i32, plus99: bool) -> String {
    if plus99 && unread > 99 {
        "99+".to_owned()
    } else {
        unread.to_string()
    }
}

pub(super) fn badge_width(ui: &Ui, unread: i32, plus99: bool) -> f32 {
    // min-w-4.5 px-1.5：文本 10px + 左右各 6，最小 18。
    (galley_w_weighted(
        ui,
        &unread_text(unread, plus99),
        10.0,
        crate::theme::TextWeight::Bold,
    ) + 12.0)
        .max(18.0)
}
