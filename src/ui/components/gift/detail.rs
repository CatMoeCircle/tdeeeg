//! 礼物详情弹窗：遮罩 / 面板 / 头尾与详情行渲染。

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::store::message::StickerItem;
use crate::store::profile::{GiftKind, GiftTile};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::rich_text;
use crate::ui::components::tg_icons::{self, TgIcon};

use super::card::{paint_backdrop, paint_sticker, paint_sticker_thumbnail};
use super::types::{build_detail_rows, sender_title, DetailKind, DetailRow};

/// 礼物详情弹窗圆角。
/// 卡片、标题栏背景、底栏背景三处必须用同一个值，否则底栏会把卡片下角盖成直角。
const PANEL_RADIUS: f32 = 16.0;

/// 礼物详情弹窗。返回 true = 本帧关闭。
pub fn detail_dialog(ctx: &egui::Context, gift: &GiftTile) -> bool {
    let screen = ctx.viewport_rect();
    let mut closed = false;
    let panel_w = 360.0f32.min((screen.width() - 32.0).max(240.0));
    let header_h = if matches!(gift.kind, GiftKind::Upgraded(_)) {
        208.0
    } else {
        184.0
    };
    let footer_h = 60.0;
    let max_h = screen.height() * 0.9;
    let panel_bg = if theme::is_dark() {
        Color32::from_rgb(0x1f, 0x29, 0x37)
    } else {
        Color32::WHITE
    };
    // 遮罩 + 居中卡片交给 egui::Modal（V5）：两者同属一个 Area，点卡片不会穿透到遮罩，
    // Esc / 点遮罩由 should_close() 统一判定。
    let modal = egui::Modal::new(egui::Id::unique(("gift-detail", &gift.received_gift_id)))
        .backdrop_color(Color32::from_black_alpha(102))
        .frame(
            egui::Frame::new()
                .fill(panel_bg)
                .corner_radius(CornerRadius::same(PANEL_RADIUS as u8))
                .stroke(Stroke::new(
                    1.0,
                    if theme::is_dark() {
                        Color32::from_white_alpha(26)
                    } else {
                        Color32::from_black_alpha(26)
                    },
                ))
                .shadow(theme::glass_shadow())
                .inner_margin(0),
        )
        .show(ctx, |ui| {
            ui.set_width(panel_w);
            let (header, _) = ui.allocate_exact_size(Vec2::new(panel_w, header_h), Sense::hover());
            paint_dialog_header(ui, header, gift, &mut closed);
            let content_max = (max_h - header_h - footer_h).max(80.0);
            crate::ui::components::touch_scroll::prepare(ui, "gift_detail_scroll");
            crate::ui::components::touch_scroll::vertical("gift_detail_scroll")
                .max_height(content_max)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    paint_detail_rows(ui, panel_w, gift);
                });
            paint_dialog_footer(ui, panel_w, footer_h, &mut closed);
        });
    closed || modal.should_close()
}

fn paint_dialog_header(ui: &mut Ui, rect: Rect, gift: &GiftTile, closed: &mut bool) {
    let upgraded = match &gift.kind {
        GiftKind::Upgraded(upgraded) => Some(upgraded),
        GiftKind::Regular(_) => None,
    };
    let (title_color, subtitle_color, close_color) = if upgraded.is_some() {
        (
            Color32::WHITE,
            Color32::from_white_alpha(217),
            Color32::from_white_alpha(230),
        )
    } else {
        (
            if theme::is_dark() {
                Color32::WHITE
            } else {
                theme::text_primary()
            },
            theme::text_muted(),
            theme::text_muted(),
        )
    };
    if let Some(upgraded) = upgraded {
        paint_backdrop(ui, rect, upgraded, PANEL_RADIUS, true);
        paint_dialog_pattern(ui, rect, &upgraded.symbol.sticker);
    } else {
        ui.painter().rect_filled(rect, 0.0, Color32::TRANSPARENT);
    }

    let close_rect = Rect::from_min_size(
        Pos2::new(rect.right() - 38.0, rect.top() + 10.0),
        Vec2::splat(28.0),
    );
    let close_resp = ui.interact(
        close_rect,
        ui.scope_id().with("gift-detail-close"),
        Sense::click(),
    );
    if close_resp.hovered() {
        ui.painter().circle_filled(
            close_rect.center(),
            14.0,
            if upgraded.is_some() {
                Color32::from_white_alpha(38)
            } else {
                theme::text_faint()
            },
        );
    }
    icons::paint(
        ui,
        Icon::Close,
        Rect::from_center_size(close_rect.center(), Vec2::splat(18.0)),
        close_color,
    );
    if close_resp.clicked() {
        *closed = true;
    }

    let sticker_rect = Rect::from_min_size(
        Pos2::new(rect.center().x - 56.0, rect.top() + 40.0),
        Vec2::splat(112.0),
    );
    let sticker = match &gift.kind {
        GiftKind::Regular(regular) => Some(&regular.sticker),
        GiftKind::Upgraded(upgraded) => Some(&upgraded.model.sticker),
    };
    let painted = sticker
        .map(|sticker| paint_sticker(ui, sticker_rect, sticker, Color32::WHITE))
        .unwrap_or(false);
    if !painted {
        icons::paint(
            ui,
            Icon::Gift,
            sticker_rect.shrink(24.0),
            if upgraded.is_some() {
                Color32::from_white_alpha(180)
            } else {
                theme::text_faint()
            },
        );
    }
    let (title, subtitle) = match &gift.kind {
        GiftKind::Regular(_) => (
            sender_title(gift),
            Some(crate::i18n::web("lng_action_gift_got_gift_text", "礼物")),
        ),
        GiftKind::Upgraded(upgraded) => (
            if upgraded.title.is_empty() {
                crate::i18n::web("lng_action_gift_got_gift_text", "礼物")
            } else {
                upgraded.title.clone()
            },
            Some(format!(
                "{} #{}",
                crate::i18n::web("lng_gift_unique_number", "收藏品"),
                upgraded.number
            )),
        ),
    };
    let title_y = rect.top() + 154.0;
    paint_centered_title(ui, rect.center().x, title_y, &title, 18.0, title_color);
    if let Some(subtitle) = subtitle {
        ui.painter().text(
            Pos2::new(rect.center().x, title_y + 26.0),
            Align2::CENTER_TOP,
            subtitle,
            FontId::proportional(12.0),
            subtitle_color,
        );
    }
}

fn paint_centered_title(ui: &Ui, center_x: f32, y: f32, title: &str, size: f32, color: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(title.to_owned(), FontId::proportional(size), color);
    let x = center_x - galley.size().x * 0.5;
    ui.painter().galley(Pos2::new(x, y), galley, color);
    // 没有粗体字重：0.4pt 偏移重绘模拟 font-semibold（项目既有做法）。
    let bold = ui
        .painter()
        .layout_no_wrap(title.to_owned(), FontId::proportional(size), color);
    ui.painter().galley(Pos2::new(x + 0.4, y), bold, color);
}

fn paint_dialog_pattern(ui: &mut Ui, rect: Rect, symbol: &StickerItem) {
    let half = 170.0;
    let cell = 44.0;
    let symbol_size = 30.0;
    let extent = 5i32;
    let cx = 170.0;
    let cy = 100.0;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child.set_clip_rect(rect);
    for row in -extent..=extent {
        for col in -extent..=extent {
            if ((row + col) & 1) != 0 {
                continue;
            }
            let x = col as f32 * cell;
            let y = row as f32 * cell * 0.85;
            let dist = (x * x + (y * 1.35).powi(2)).sqrt();
            if dist < 16.0 {
                continue;
            }
            let t = (dist / half).min(1.0);
            let opacity = (1.0 - t).powf(2.2) * 0.55;
            if opacity < 0.03 {
                continue;
            }
            let alpha = (opacity * 0.4 * 255.0).round() as u8;
            let cell_rect = Rect::from_min_size(
                Pos2::new(
                    rect.left() + cx + x - symbol_size * 0.5,
                    rect.top() + cy + y - symbol_size * 0.5,
                ),
                Vec2::splat(symbol_size),
            );
            paint_sticker_thumbnail(
                &mut child,
                cell_rect,
                symbol,
                Color32::from_white_alpha(alpha),
            );
        }
    }
}

fn paint_detail_rows(ui: &mut Ui, panel_w: f32, gift: &GiftTile) {
    let rows = build_detail_rows(gift);
    let table_w = panel_w - 40.0;
    let outer = if theme::is_dark() {
        Color32::from_rgb(0x37, 0x41, 0x51)
    } else {
        Color32::from_rgb(0xe5, 0xe7, 0xeb)
    };
    let label_bg = if theme::is_dark() {
        Color32::from_rgba_unmultiplied(55, 65, 81, 153)
    } else {
        Color32::from_rgb(0xf9, 0xfa, 0xfb)
    };
    let note_bg = if theme::is_dark() {
        Color32::from_rgba_unmultiplied(55, 65, 81, 102)
    } else {
        Color32::from_rgba_unmultiplied(249, 250, 251, 204)
    };
    ui.add_space(12.0);
    // 表格必须正好占满 panel_w：横向 20pt 外边距 + 320pt 表体。
    // 整个面板跟着变宽，而 header / footer 仍按 panel_w 画，右侧就留出一条白边。
    let row_heights: Vec<f32> = rows
        .iter()
        .map(|row| detail_row_height(ui, row, table_w))
        .collect();
    let total_h: f32 = row_heights.iter().sum();
    let (area, _) = ui.allocate_exact_size(Vec2::new(panel_w, total_h), Sense::hover());
    let table = Rect::from_min_size(
        Pos2::new(area.left() + 20.0, area.top()),
        Vec2::new(table_w, total_h),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(table));
    child.spacing_mut().item_spacing.y = 0.0;
    for (row, row_h) in rows.iter().zip(row_heights.iter()) {
        let (rect, _) = child.allocate_exact_size(Vec2::new(table_w, *row_h), Sense::hover());
        paint_detail_row(&child, rect, row, outer, label_bg, note_bg);
    }
    ui.painter().rect_stroke(
        table,
        CornerRadius::same(8),
        Stroke::new(1.0, outer),
        StrokeKind::Inside,
    );
}

/// 一行的高度：普通标签 / 头像 / 星币行保持 40 / 36pt；可能换行的 Text / Note /
/// Attr / Value 按内容量高（行高随附言、说明变长而增长，不再在固定行高里裁断）。
fn detail_row_height(ui: &Ui, row: &DetailRow, table_w: f32) -> f32 {
    let base = if row.label.is_some() { 40.0 } else { 36.0 };
    if !matches!(
        row.kind,
        DetailKind::Text | DetailKind::Note | DetailKind::Attr | DetailKind::Value
    ) {
        return base;
    }
    let max_w = detail_value_max_w(ui, row, table_w);
    let text_h = if matches!(row.kind, DetailKind::Note) && !row.entities.is_empty() {
        rich_text::height(
            ui,
            &row.value,
            &row.entities,
            &detail_note_options(theme::text_primary(), max_w),
        )
    } else {
        ui.painter()
            .layout(
                row.value.clone(),
                FontId::proportional(13.0),
                theme::text_primary(),
                max_w,
            )
            .size()
            .y
    };
    base.max(text_h + if row.label.is_some() { 16.0 } else { 18.0 })
}

fn detail_value_max_w(ui: &Ui, row: &DetailRow, table_w: f32) -> f32 {
    let label_w = if row.label.is_some() { 72.0 } else { 0.0 };
    let available = (table_w - label_w - 20.0).max(24.0);
    if matches!(row.kind, DetailKind::Attr | DetailKind::Value) {
        if let Some(rarity) = &row.rarity {
            let badge = ui.painter().layout_no_wrap(
                rarity.clone(),
                FontId::proportional(10.0),
                Color32::TRANSPARENT,
            );
            return (available - (badge.size().x + 10.0) - 6.0).max(24.0);
        }
    }
    available
}

fn detail_note_options(color: Color32, max_width: f32) -> rich_text::Options {
    rich_text::Options {
        size: 13.0,
        line_height: 18.0,
        color,
        brand: theme::brand(),
        max_width,
        interactive: false,
    }
}

fn paint_detail_row(
    ui: &Ui,
    rect: Rect,
    row: &DetailRow,
    outer: Color32,
    label_bg: Color32,
    note_bg: Color32,
) {
    let label_w = if row.label.is_some() { 72.0 } else { 0.0 };
    if let Some(label) = &row.label {
        ui.painter().rect_filled(
            Rect::from_min_size(rect.min, Vec2::new(label_w, rect.height())),
            0.0,
            label_bg,
        );
        ui.painter().text(
            Pos2::new(rect.left() + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.0),
            if theme::is_dark() {
                Color32::from_rgb(0xe5, 0xe7, 0xeb)
            } else {
                Color32::from_rgb(0x37, 0x41, 0x51)
            },
        );
        ui.painter().line_segment(
            [
                Pos2::new(rect.left(), rect.bottom()),
                Pos2::new(rect.right(), rect.bottom()),
            ],
            Stroke::new(1.0, outer),
        );
    } else {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(0), note_bg);
    }
    let value_x = rect.left() + label_w + 10.0;
    let value_color = if row.accent {
        Color32::from_rgb(0x16, 0x8a, 0xcd)
    } else if theme::is_dark() {
        Color32::from_rgb(0xf3, 0xf4, 0xf6)
    } else {
        Color32::from_rgb(0x1f, 0x29, 0x37)
    };
    let available = (table_right(rect) - value_x - 10.0).max(24.0);
    match row.kind {
        DetailKind::Party => {
            if let Some(party) = &row.party {
                let avatar = Rect::from_min_size(
                    Pos2::new(value_x, rect.center().y - 12.0),
                    Vec2::splat(24.0),
                );
                avatars::paint_account(
                    ui,
                    avatar,
                    &party.name,
                    party.accent,
                    party.photo.as_ref(),
                    party.deleted,
                    100,
                    false,
                    Priority::Normal,
                );
                paint_truncated(
                    ui,
                    Pos2::new(value_x + 30.0, rect.center().y),
                    13.0,
                    &party.name,
                    value_color,
                    available - 30.0,
                );
            } else {
                paint_truncated(
                    ui,
                    Pos2::new(value_x, rect.center().y),
                    13.0,
                    &row.value,
                    value_color,
                    available,
                );
            }
        }
        DetailKind::Stars => {
            // 价值行用 Telegram 的星币彩色图标（与钱包 / Stars 流水同一枚
            // `star-colored.svg`），不要用线性描边的 `Icon::Star`。
            tg_icons::paint(
                ui,
                TgIcon::StarColored,
                Rect::from_center_size(
                    Pos2::new(value_x + 9.0, rect.center().y),
                    Vec2::splat(18.0),
                ),
                Color32::WHITE,
            );
            paint_truncated(
                ui,
                Pos2::new(value_x + 24.0, rect.center().y),
                13.0,
                &row.value,
                value_color,
                available - 24.0,
            );
        }
        DetailKind::Attr | DetailKind::Value => {
            let mut max_w = available;
            if let Some(rarity) = &row.rarity {
                let galley = ui.painter().layout_no_wrap(
                    rarity.clone(),
                    FontId::proportional(10.0),
                    Color32::TRANSPARENT,
                );
                let badge_w = galley.size().x + 10.0;
                let badge = Rect::from_min_size(
                    Pos2::new(table_right(rect) - 10.0 - badge_w, rect.center().y - 7.0),
                    Vec2::new(badge_w, 14.0),
                );
                let (badge_bg, badge_fg) = if theme::is_dark() {
                    (
                        Color32::from_rgba_unmultiplied(14, 165, 233, 51),
                        Color32::from_rgb(0x7d, 0xd3, 0xfc),
                    )
                } else {
                    (
                        Color32::from_rgb(0xe0, 0xf2, 0xfe),
                        Color32::from_rgb(0x03, 0x69, 0xa1),
                    )
                };
                ui.painter()
                    .rect_filled(badge, CornerRadius::same(7), badge_bg);
                ui.painter().text(
                    badge.center(),
                    Align2::CENTER_CENTER,
                    rarity,
                    FontId::proportional(10.0),
                    badge_fg,
                );
                max_w = (badge.left() - value_x - 6.0).max(24.0);
            }
            let galley = ui.painter().layout(
                row.value.clone(),
                FontId::proportional(13.0),
                value_color,
                max_w,
            );
            let text_y = rect.top() + (rect.height() - galley.size().y).max(0.0) * 0.5;
            ui.painter()
                .galley(Pos2::new(value_x, text_y), galley, value_color);
        }
        DetailKind::Text | DetailKind::Note => {
            let rich = matches!(row.kind, DetailKind::Note) && !row.entities.is_empty();
            let text_h = if rich {
                rich_text::height(
                    ui,
                    &row.value,
                    &row.entities,
                    &detail_note_options(value_color, available),
                )
            } else {
                ui.painter()
                    .layout(
                        row.value.clone(),
                        FontId::proportional(13.0),
                        value_color,
                        available,
                    )
                    .size()
                    .y
            };
            let text_y = rect.top() + (rect.height() - text_h).max(0.0) * 0.5;
            if rich {
                let options = detail_note_options(value_color, available);
                let _ = rich_text::paint(
                    ui,
                    Pos2::new(value_x, text_y),
                    &row.value,
                    &row.entities,
                    &options,
                );
            } else {
                paint_wrapped(
                    ui,
                    Pos2::new(value_x, text_y),
                    13.0,
                    &row.value,
                    value_color,
                    available,
                );
            }
        }
    }
}

fn table_right(rect: Rect) -> f32 {
    rect.right()
}

fn paint_truncated(ui: &Ui, pos: Pos2, size: f32, text: &str, color: Color32, max_w: f32) {
    if max_w <= 1.0 {
        return;
    }
    let job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    let galley = ui.painter().layout_job(job);
    let draw_pos = Pos2::new(pos.x, pos.y - galley.size().y * 0.5);
    let clip = Rect::from_min_size(draw_pos, Vec2::new(max_w, galley.size().y));
    ui.painter()
        .with_clip_rect(clip)
        .galley(draw_pos, galley, color);
}

/// 按 `max_w` 换行绘制（顶对齐，调用方负责纵向定位）。
fn paint_wrapped(ui: &Ui, pos: Pos2, size: f32, text: &str, color: Color32, max_w: f32) {
    if max_w <= 1.0 {
        return;
    }
    let galley = ui
        .painter()
        .layout(text.to_owned(), FontId::proportional(size), color, max_w);
    ui.painter().galley(pos, galley, color);
}

fn paint_dialog_footer(ui: &mut Ui, panel_w: f32, footer_h: f32, closed: &mut bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(panel_w, footer_h), Sense::hover());
    let divider = if theme::is_dark() {
        Color32::from_rgb(0x37, 0x41, 0x51)
    } else {
        Color32::from_rgb(0xe5, 0xe7, 0xeb)
    };
    ui.painter().line_segment(
        [rect.left_top(), rect.right_top()],
        Stroke::new(1.0, divider),
    );
    let bg = if theme::is_dark() {
        Color32::from_rgba_unmultiplied(17, 24, 39, 102)
    } else {
        Color32::from_rgb(0xf9, 0xfa, 0xfb)
    };
    // 底栏只圆下面两角：圆角与卡片一致，否则方形底栏会盖掉卡片的下圆角。
    ui.painter().rect_filled(
        rect,
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: PANEL_RADIUS as u8,
            se: PANEL_RADIUS as u8,
        },
        bg,
    );
    let button = Rect::from_min_size(
        Pos2::new(rect.left() + 20.0, rect.top() + 12.0),
        Vec2::new(rect.width() - 40.0, 36.0),
    );
    let resp = ui.interact(button, ui.scope_id().with("gift-detail-ok"), Sense::click());
    let fill = if resp.hovered() {
        Color32::from_rgb(0x27, 0x8c, 0xc0)
    } else {
        Color32::from_rgb(0x2e, 0x9c, 0xd3)
    };
    ui.painter()
        .rect_filled(button, CornerRadius::same(8), fill);
    ui.painter().text(
        button.center(),
        Align2::CENTER_CENTER,
        crate::i18n::web("lng_box_ok", "确定"),
        FontId::proportional(14.0),
        Color32::WHITE,
    );
    if resp.clicked() {
        *closed = true;
    }
}
