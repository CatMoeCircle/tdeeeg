//! 主题色与绘制小工具：卡片底色 / 文本绘制 / 平滑曲线 / identicon。

use crate::theme;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};

/// GLSL 风格的 smoothstep：morph / 淡入淡出用。
pub(super) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(0.0001)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 玻璃卡底：bg-white/70（深色 gray-800/70）+ backdrop-blur。
pub(super) fn card_glass() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgba_unmultiplied(0x1f, 0x29, 0x37, 0xb3)
    } else {
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0xb3)
    }
}

/// 玻璃卡描边：border-gray-200/50（浅）与 gray-700/50（深）。
pub(super) fn card_border() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgba_unmultiplied(0x37, 0x41, 0x51, 0x80)
    } else {
        Color32::from_rgba_unmultiplied(0xe5, 0xe7, 0xeb, 0x80)
    }
}

/// 玻璃卡悬停底：`hover:bg-gray-50 dark:hover:bg-gray-800`
/// （资料音乐卡 / Gram 钱包卡 / 个人频道卡共用）。
pub(super) fn glass_card_hover() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x1f, 0x29, 0x37)
    } else {
        Color32::from_rgb(0xf9, 0xfa, 0xfb)
    }
}

/// 信息卡可点行悬停底：`hover:bg-gray-50 dark:hover:bg-gray-800`。
pub(super) fn info_row_hover() -> Color32 {
    glass_card_hover()
}

/// 圆角卡片里的整行悬停底色：**行矩形与卡片同宽**时，只有首行 / 末行需要跟着
/// 卡片的圆角收角，中间行是直角；并且必须裁剪到卡片内（圆角外的像素不许铺色）。
///
/// 信息卡行不能用直角底色铺到卡片圆角上。圆角取卡片圆角、只给首末行，
/// 并裁剪到卡片，等价于卡片 `overflow-hidden` + 行 `hover:bg-*`。
pub(super) fn card_row_hover(ui: &Ui, card: Rect, row: Rect, radius: f32, first: bool, last: bool) {
    let r = radius.round() as u8;
    let corners = egui::CornerRadius {
        nw: if first { r } else { 0 },
        ne: if first { r } else { 0 },
        sw: if last { r } else { 0 },
        se: if last { r } else { 0 },
    };
    ui.painter()
        .with_clip_rect(card)
        .rect_filled(row, corners, info_row_hover());
}

/// ID 行复制按钮：`bg-gray-100 dark:bg-gray-800`，悬停 `hover:bg-gray-200 dark:hover:bg-gray-700`。
pub(super) fn copy_button_bg(hovered: bool) -> Color32 {
    if theme::is_dark() {
        if hovered {
            Color32::from_rgb(0x37, 0x41, 0x51)
        } else {
            Color32::from_rgb(0x1f, 0x29, 0x37)
        }
    } else if hovered {
        Color32::from_rgb(0xe5, 0xe7, 0xeb)
    } else {
        Color32::from_rgb(0xf3, 0xf4, 0xf6)
    }
}

/// ID 行复制按钮文字/图标：`text-gray-600 dark:text-gray-300`。
pub(super) fn copy_button_fg() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0xd1, 0xd5, 0xdb)
    } else {
        Color32::from_rgb(0x4b, 0x55, 0x63)
    }
}

/// hero 返回 / 编辑圆钮的悬停底：`hover:bg-gray-200 dark:hover:bg-gray-700`。
pub(super) fn hero_hover_bg() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x37, 0x41, 0x51)
    } else {
        Color32::from_rgb(0xe5, 0xe7, 0xeb)
    }
}

/// 封面 / 缩略底：`bg-gray-100 dark:bg-gray-800`（资料音乐卡封面兜底）。
pub(super) fn cover_placeholder_bg() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x1f, 0x29, 0x37)
    } else {
        Color32::from_rgb(0xf3, 0xf4, 0xf6)
    }
}

/// 磁贴底色 `bg-gray-400/15` = rgba(156,163,175,.15)；深浅色都用同一组 Tailwind
/// gray-400。
pub(super) fn action_tile_bg(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(0x9c, 0xa3, 0xaf, alpha)
}

/// 磁贴悬停底 `hover:bg-gray-500/25` = rgba(107,114,128,.25)。
pub(super) fn action_tile_hover_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(0x6b, 0x72, 0x80, 64)
}

/// 磁贴文字/图标色：`text-gray-700`（深色 `dark:text-gray-200`）。
pub(super) fn action_tile_fg() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0xe5, 0xe7, 0xeb)
    } else {
        Color32::from_rgb(0x37, 0x41, 0x51)
    }
}

/// 单行省略号排版：标题 / 副标题都只占一行。
pub(super) fn ellipsis_line(
    ui: &Ui,
    text: &str,
    size: f32,
    color: Color32,
    wrap: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap;
    job.wrap.max_rows = 1;
    job.wrap.overflow_character = Some('…');
    job.halign = egui::Align::Min;
    job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    ui.painter().layout_job(job)
}

pub(super) fn paint_identicon(ui: &Ui, rect: Rect, bytes: &[u8]) {
    // TDLib 加密密钥 identicon 的协议固定四色，不跟随主题。
    let colors = [
        Color32::WHITE,
        Color32::from_rgb(0xd5, 0xe6, 0xf3),
        Color32::from_rgb(0x2d, 0x57, 0x75),
        Color32::from_rgb(0x2f, 0x99, 0xc9),
    ];
    let grid = identicon_grid(bytes.len());
    let cell = rect.width() / grid as f32;
    ui.painter().rect_filled(rect, 8.0, colors[0]);
    for i in 0..grid * grid {
        let byte_index = i / 4;
        if byte_index >= bytes.len() {
            break;
        }
        let color = ((bytes[byte_index] >> ((i % 4) * 2)) & 0x03) as usize;
        let col = (i % grid) as f32;
        let row = (i / grid) as f32;
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(rect.left() + col * cell, rect.top() + row * cell),
                Vec2::splat(cell + 0.5),
            ),
            0.0,
            colors[color],
        );
    }
    ui.painter().rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
}

pub(super) fn paint_hex_block(ui: &mut Ui, bytes: &[u8]) {
    for row in hex_rows(bytes) {
        let left = row[0].clone();
        let right = row[1].clone();
        let lw = galley_w(ui, &left, 13.0);
        let rw = galley_w(ui, &right, 13.0);
        let total = lw + 20.0 + rw;
        let x = ui.cursor().center().x - total * 0.5;
        let y = ui.cursor().top();
        paint_text(
            ui,
            Pos2::new(x, y),
            &left,
            13.0,
            theme::text_primary(),
            lw + 1.0,
        );
        paint_text(
            ui,
            Pos2::new(x + lw + 20.0, y),
            &right,
            13.0,
            theme::text_primary(),
            rw + 1.0,
        );
        ui.add_space(16.0);
    }
}

pub(super) fn identicon_grid(len: usize) -> usize {
    if len <= 16 {
        8
    } else {
        12
    }
}

pub(super) fn hex_rows(bytes: &[u8]) -> Vec<[String; 2]> {
    let mut hexes: Vec<String> = bytes.iter().take(32).map(|b| format!("{b:02X}")).collect();
    while hexes.len() < 32 {
        hexes.push("00".to_owned());
    }
    (0..4)
        .map(|row| {
            let slice = &hexes[row * 8..row * 8 + 8];
            [slice[..4].join(" "), slice[4..].join(" ")]
        })
        .collect()
}

// ── 文本小工具 ──────────────────────────────────────────────

fn layout_single(ui: &Ui, text: &str, size: f32, color: Color32) -> std::sync::Arc<egui::Galley> {
    ui.painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(size), color)
}

pub(super) fn galley_w(ui: &Ui, text: &str, size: f32) -> f32 {
    layout_single(ui, text, size, Color32::WHITE).size().x
}

/// 单行截断文字，返回实际绘制宽度。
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
        theme::TextWeight::Regular,
    )
}

/// 同 [`paint_text`]，并指定字重（`font-bold` 的主用户名等）。
pub(super) fn paint_text_weighted(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
    weight: theme::TextWeight,
) -> f32 {
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!(
            "[profile-debug] paint_text enter len={} max_w={}",
            text.len(),
            max_w
        );
    }
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: theme::font(size, weight),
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
    let g = ui.painter().layout_job(job);
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!("[profile-debug] paint_text layout done");
    }
    let w = g.size().x;
    ui.painter().galley(pos, g, color);
    crate::ui::components::widgets::paint_i18n_marker(ui, pos, text, w, size);
    w
}

/// 自动换行文字，返回绘制高度。
pub(super) fn paint_wrapped(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
) -> f32 {
    let g = wrapped_galley(ui, text, size, max_w, color);
    let h = g.size().y;
    let w = g.size().x;
    ui.painter().galley(pos, g, color);
    crate::ui::components::widgets::paint_i18n_marker(ui, pos, text, w, size);
    h
}

pub(super) fn wrapped_height(ui: &Ui, text: &str, size: f32, max_w: f32) -> f32 {
    wrapped_galley(ui, text, size, max_w, Color32::WHITE)
        .size()
        .y
}

fn wrapped_galley(
    ui: &Ui,
    text: &str,
    size: f32,
    max_w: f32,
    color: Color32,
) -> std::sync::Arc<egui::Galley> {
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!(
            "[profile-debug] wrapped_galley len={} max_w={}",
            text.len(),
            max_w
        );
    }
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w.max(24.0);
    job.wrap.break_anywhere = true;
    let g = ui.painter().layout_job(job);
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!("[profile-debug] wrapped layout done");
    }
    g
}
