//! 资料页「共享媒体 / GIF」宫格：5 列正方形、缩略图铺满、右键菜单与视频时长角标。

use eframe::egui::{CornerRadius, Rect, Sense, Ui, Vec2};

use crate::store::profile::{MediaKind, MediaTile, ProfileTabKey};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::pages::profile::{
    request_shared_menu, ProfileOutcome, ProfileUiAction, ProfileUiState,
};

use super::common::{cell_rect, corner_pct, duration_badge, grid_metrics, media_cell_bg};

/// 共享媒体 / GIF：5 列 gap 4，正方形、圆角 8；有缩略图时不盖中心图标，视频右下角显示时长。
pub(super) fn media_grid(
    ui: &mut Ui,
    state: &mut ProfileUiState,
    items: &[MediaTile],
    tab: ProfileTabKey,
    out: &mut ProfileOutcome,
) {
    if items.is_empty() {
        return;
    }
    ui.add_space(16.0);

    const COLS: usize = 5;
    const GAP: f32 = 4.0;
    let (width, cell) = grid_metrics(ui, COLS, GAP);
    let radius_pct = corner_pct(8.0, cell);
    let rows = items.len().div_ceil(COLS);

    for row in 0..rows {
        let (row_rect, _) = ui.allocate_exact_size(Vec2::new(width, cell), Sense::hover());
        for col in 0..COLS {
            let Some(item) = items.get(row * COLS + col) else {
                break;
            };
            let rect = cell_rect(row_rect, col, cell, cell, GAP);
            let index = row * COLS + col;
            // 离屏格不绘制（高度已占位）；滚动时只画视口内的缩略图。
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let resp = ui.interact(
                rect,
                ui.scope_id().with(("profile_media", tab, index)),
                Sense::click(),
            );
            // 共享媒体 / GIF 格右键「在聊天中查看」（+ 有 url 时「打开链接」）。
            if let Some(pos) =
                crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &resp)
            {
                request_shared_menu(state, pos, item.chat_id, item.message_id, None);
            }
            match &item.photo {
                Some(photo) => {
                    crate::ui::components::avatars::paint(
                        ui,
                        rect,
                        "",
                        item.gradient,
                        Some(photo),
                        radius_pct,
                        false,
                        crate::tdlib::queue::Priority::Low,
                    );
                }
                None => {
                    // `bg-gray-100 dark:bg-gray-800`。
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(8), media_cell_bg());
                    // 共享媒体 / GIF 宫格无缩略图时统一画 Film 24。
                    icons::paint(
                        ui,
                        Icon::Film,
                        Rect::from_center_size(rect.center(), Vec2::splat(24.0)),
                        theme::text_faint(),
                    );
                }
            }
            // 媒体格没有悬停遮罩。
            if item.kind == MediaKind::Video && item.duration > 0 {
                duration_badge(ui, rect, item.duration, 153);
            }
            if resp.clicked() {
                out.push(ProfileUiAction::OpenSharedItem { tab, index });
            }
        }
        if row + 1 < rows {
            ui.add_space(GAP);
        }
    }
    ui.add_space(16.0); // 区块 py-4 的下 16
}
