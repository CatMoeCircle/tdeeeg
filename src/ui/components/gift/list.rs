//! 礼物列表：礼物 tab 的 4 列宫格与收藏夹胶囊栏。

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::store::message::StickerItem;
use crate::store::profile::{ProfileData, ProfileDialog};
use crate::theme;
use crate::ui::pages::profile::{ProfileOutcome, ProfileUiAction, ProfileUiState};

use super::card::{card, hidden_marker, paint_sticker_thumbnail, CELL};

const COLS: usize = 4;
const GAP: f32 = 6.0;

/// 宫格单卡边长：宽屏保持设计稿 112pt，窄屏按列宽收缩，避免跨列重叠。
fn cell_side(width: f32) -> f32 {
    let col_w = ((width - GAP * (COLS - 1) as f32) / COLS as f32).max(0.0);
    col_w.min(CELL).max(1.0)
}

/// 一行里第 col 列的左沿：宽屏时卡片在列宽里居中，窄屏时列宽就是卡片边长。
fn cell_left(row_left: f32, col: usize, col_w: f32, cell: f32) -> f32 {
    row_left + col as f32 * (col_w + GAP) + (col_w - cell).max(0.0) * 0.5
}

/// 礼物 tab：4 列宫格。
pub fn grid(ui: &mut Ui, data: &ProfileData, state: &mut ProfileUiState, out: &mut ProfileOutcome) {
    ui.add_space(24.0);

    if !data.gift_collections.is_empty() {
        collection_tabs(ui, data, out);
        ui.add_space(12.0);
    }

    if data.gifts.is_empty() {
        if data.gifts_loading || !data.gifts_loaded {
            // 加载中：指示器 + 文案（不能只给一行字，用户分不清是加载还是空）。
            centered_loading(
                ui,
                &crate::i18n::web("lng_contacts_loading", "加载中…"),
                24.0,
            );
        } else if data.gift_collection_id != 0 {
            centered_hint(
                ui,
                &crate::i18n::web("lng_gift_collection_empty_title", "还没有礼物"),
                14.0,
                theme::text_primary(),
                24.0,
            );
            centered_hint(
                ui,
                &crate::i18n::web("lng_gift_collection_empty_text", "这个收藏夹里还没有礼物"),
                12.0,
                theme::text_faint(),
                4.0,
            );
        }
        ui.add_space(24.0);
        return;
    }

    let width = ui.available_width();
    let col_w = ((width - GAP * (COLS - 1) as f32) / COLS as f32).max(0.0);
    let cell = cell_side(width);
    // 隐藏礼物（is_saved = false）只有自己的资料页会拉回来，也只在自己资料页画隐藏图标。
    let own_profile = data.shows_hidden_gifts();
    let rows = data.gifts.len().div_ceil(COLS);
    for row in 0..rows {
        let (row_rect, _) = ui.allocate_exact_size(Vec2::new(width, cell), Sense::hover());
        for col in 0..COLS {
            let Some(gift) = data.gifts.get(row * COLS + col) else {
                break;
            };
            let left = cell_left(row_rect.left(), col, col_w, cell);
            let rect = Rect::from_min_size(Pos2::new(left, row_rect.top()), Vec2::splat(cell));
            // 离屏格不绘制（高度已占位）：礼物一多，滚动时没必要每帧画整张网格。
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let resp = ui
                .interact(
                    rect,
                    ui.scope_id().with(("profile_gift", row * COLS + col)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            card(ui, rect, gift);
            if own_profile && !gift.is_saved {
                hidden_marker(ui, rect);
            }
            if resp.clicked() {
                state.dialog = ProfileDialog::GiftDetail;
                state.gift_detail = Some(gift.clone());
            }
        }
        if row + 1 < rows {
            ui.add_space(GAP);
        }
    }
    ui.add_space(24.0);
}

/// 收藏夹胶囊（礼物 tab 顶部：全部礼物 + getGiftCollections）。
fn collection_tabs(ui: &mut Ui, data: &ProfileData, out: &mut ProfileOutcome) {
    let mut items: Vec<(i32, String, Option<StickerItem>)> = vec![(
        0,
        crate::i18n::web("lng_gift_collection_all", "全部礼物"),
        None,
    )];
    for collection in &data.gift_collections {
        items.push((
            collection.id,
            collection.name.clone(),
            collection.icon.clone(),
        ));
    }
    let width = ui.available_width();
    let font = FontId::proportional(14.0);
    let widths: Vec<f32> = items
        .iter()
        .map(|(_, name, icon)| {
            let text_w = ui
                .painter()
                .layout_no_wrap(name.clone(), font.clone(), theme::text_primary())
                .size()
                .x;
            (text_w + 24.0 + if icon.is_some() { 24.0 } else { 0.0 }).min(160.0)
        })
        .collect();
    let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
    let mut row_w = 0.0f32;
    for (index, chip_w) in widths.iter().enumerate() {
        // rows 初始就有一行，循环里只增不减：取最后一行用 if let，不 unwrap（H12）。
        let last_empty = rows.last().is_none_or(|row| row.is_empty());
        if !last_empty && row_w + chip_w + 6.0 > width {
            rows.push(Vec::new());
            row_w = 0.0;
        }
        if let Some(row) = rows.last_mut() {
            row.push(index);
        }
        row_w += chip_w + 6.0;
    }
    let row_count = rows.len();
    let slot_h = row_count as f32 * 26.0 + (row_count.saturating_sub(1)) as f32 * 6.0;
    let (slot, _) = ui.allocate_exact_size(Vec2::new(width, slot_h), Sense::hover());
    let mut y = slot.top();
    for row in rows {
        let total_w: f32 = row.iter().map(|index| widths[*index] + 6.0).sum::<f32>() - 6.0;
        let mut x = slot.left() + (width - total_w).max(0.0) * 0.5;
        for index in row {
            let (id, name, icon) = &items[index];
            let rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(widths[index], 26.0));
            let resp = ui.interact(
                rect,
                ui.scope_id().with(("gift_collection", *id)),
                Sense::click(),
            );
            let selected = data.gift_collection_id == *id;
            let bg = if selected {
                if theme::is_dark() {
                    Color32::from_white_alpha(38)
                } else {
                    Color32::from_rgb(0xe5, 0xe7, 0xeb)
                }
            } else if resp.hovered() {
                if theme::is_dark() {
                    Color32::from_white_alpha(26)
                } else {
                    Color32::from_rgb(0xf3, 0xf4, 0xf6)
                }
            } else {
                Color32::TRANSPARENT
            };
            ui.painter().rect_filled(rect, CornerRadius::same(12), bg);
            let mut text_x = rect.left() + 12.0;
            if let Some(icon) = icon {
                let icon_rect = Rect::from_center_size(
                    Pos2::new(text_x + 10.0, rect.center().y),
                    Vec2::splat(20.0),
                );
                paint_sticker_thumbnail(ui, icon_rect, icon, Color32::WHITE);
                text_x += 24.0;
            }
            let color = if selected {
                if theme::is_dark() {
                    Color32::WHITE
                } else {
                    Color32::from_rgb(0x11, 0x18, 0x27)
                }
            } else if theme::is_dark() {
                Color32::from_rgb(0x9c, 0xa3, 0xaf)
            } else {
                Color32::from_rgb(0x6b, 0x72, 0x80)
            };
            ui.painter().text(
                Pos2::new(text_x, rect.center().y),
                Align2::LEFT_CENTER,
                name,
                font.clone(),
                color,
            );
            if resp.clicked() {
                out.push(ProfileUiAction::SelectGiftCollection(*id));
            }
            x += widths[index] + 6.0;
        }
        y += 26.0 + 6.0;
    }
}

/// 加载中：居中指示器 + 文案（与资料页各标签的加载行同一套观感）。
fn centered_loading(ui: &mut Ui, text: &str, pad: f32) {
    ui.add_space(pad);
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
    crate::ui::components::widgets::spinner_at(
        ui,
        Rect::from_center_size(
            Pos2::new(row.center().x - 34.0, row.center().y),
            Vec2::splat(16.0),
        ),
    );
    crate::ui::components::widgets::text(
        ui,
        Pos2::new(row.center().x - 18.0, row.center().y - 8.0),
        text,
        12.0,
        theme::text_faint(),
    );
}

fn centered_hint(ui: &mut Ui, text: &str, size: f32, color: Color32, pad: f32) {
    ui.add_space(pad);
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), size + 8.0), Sense::hover());
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(size),
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col_width(width: f32) -> f32 {
        (width - GAP * (COLS - 1) as f32) / COLS as f32
    }

    /// 窄窗口（手机竖屏）必须按列宽缩卡，相邻两列保持 6pt 间距且不越出可用宽度。
    #[test]
    fn narrow_grid_cells_fit_columns_without_overlap() {
        for width in [320.0, 360.0, 420.0] {
            let col_w = col_width(width);
            let cell = cell_side(width);
            assert!(
                (cell - col_w).abs() < 0.001,
                "width={width} cell={cell} col={col_w}"
            );
            for col in 0..COLS - 1 {
                let right = cell_left(0.0, col, col_w, cell) + cell;
                let next_left = cell_left(0.0, col + 1, col_w, cell);
                assert!(
                    (next_left - right - GAP).abs() < 0.001,
                    "width={width} col={col} gap={}",
                    next_left - right
                );
            }
            let last_right = cell_left(0.0, COLS - 1, col_w, cell) + cell;
            assert!(
                last_right <= width + 0.001,
                "width={width} right={last_right}"
            );
        }
    }

    /// 宽屏维持 112pt 卡片，卡片在各自列宽中居中，列距不小于设计间距。
    #[test]
    fn wide_grid_keeps_design_cell_and_centers_it() {
        let width = 600.0;
        let col_w = col_width(width);
        let cell = cell_side(width);
        assert_eq!(cell, CELL);
        assert!(col_w > cell);
        let left = cell_left(0.0, 0, col_w, cell);
        assert!((left - (col_w - cell) * 0.5).abs() < 0.001);
        let gap = cell_left(0.0, 1, col_w, cell) - (left + cell);
        assert!(gap >= GAP - 0.001, "gap={gap}");
    }

    #[test]
    fn degenerate_width_still_has_positive_cell() {
        assert!(cell_side(1.0) >= 1.0);
        assert!(cell_side(0.0) >= 1.0);
    }
}
