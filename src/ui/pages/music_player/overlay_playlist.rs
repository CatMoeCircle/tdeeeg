//! overlay 右栏播放列表：表头、行绘制、右键菜单与当前曲高亮。

use super::entry::{centered_truncated_text, paint_equalizer, paint_music_cover, truncated_text};
use super::overlay_controls::overlay_time;
use super::state::MusicPlayerState;
use super::with_alpha;
use crate::theme;
use eframe::egui;
use eframe::egui::{Color32, Pos2, Rect, Sense, Ui, Vec2};

/// 播放列表本帧滚动位置。
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct PlaylistScroll {
    /// 夹紧到合法区间的偏移（0 = 顶部）；用于判断是否回到顶部。
    pub(super) clamped: f32,
    /// 原始偏移：触摸拖到顶部继续下拉时会变成负数（橡皮筋），用于识别向顶部的滚动方向。
    pub(super) raw: f32,
}

/// 绘制播放列表（表头 + 单一 ScrollArea），返回本帧列表滚动位置。
/// 窄屏顶部播放器收起 / 展开就靠它判断是否离开 / 回到顶部。
pub(super) fn overlay_playlist(
    ui: &mut Ui,
    state: &mut MusicPlayerState,
    rect: Rect,
    scroll_to: Option<f32>,
) -> PlaylistScroll {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("music-overlay-playlist-pane")
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_width(rect.width());
    child.set_height(rect.height());
    child.spacing_mut().item_spacing = Vec2::ZERO;
    let playlist = state.playlist.clone();
    let current_index = state.index;
    let header_h = 41.0;
    let header = Rect::from_min_size(rect.min, Vec2::new(rect.width(), header_h));
    // 右栏表头无底色，只有 border-b border-black/5（深色 white/10）。
    child.painter().line_segment(
        [
            Pos2::new(rect.left(), header.bottom()),
            Pos2::new(rect.right(), header.bottom()),
        ],
        egui::Stroke::new(1.0, with_alpha(theme::divider(), 0.50)),
    );
    crate::ui::components::widgets::text(
        &child,
        Pos2::new(rect.left() + 20.0, rect.top() + 13.0),
        "播放列表",
        12.0,
        theme::text_muted(),
    );
    let count = format!("{}", playlist.len());
    let count_w = 24.0;
    let count_rect = Rect::from_min_size(
        Pos2::new(rect.right() - 20.0 - count_w, rect.top() + 9.0),
        Vec2::new(count_w, 22.0),
    );
    child.painter().rect_filled(
        count_rect,
        11,
        theme::blend(theme::card_bg(), theme::text_muted(), 0.10),
    );
    centered_truncated_text(
        &mut child,
        Pos2::new(count_rect.center().x, count_rect.top() + 4.0),
        &count,
        11.0,
        theme::text_muted(),
        count_rect.width(),
    );
    // 表头必须真实推进光标，否则 ScrollArea 会从 rect.top 开始，把第一行盖到标题/数量上。
    child.allocate_exact_size(Vec2::new(rect.width(), header_h), Sense::hover());
    let list_rect = Rect::from_min_max(Pos2::new(rect.left(), header.bottom()), rect.max);
    crate::ui::components::touch_scroll::prepare(&child, "music-overlay-playlist");
    let mut area = crate::ui::components::touch_scroll::vertical("music-overlay-playlist")
        .max_height(list_rect.height())
        .auto_shrink([false, false]);
    if let Some(offset) = scroll_to {
        area = area.vertical_scroll_offset(offset);
    }
    let output = area.show(&mut child, |ui| {
        ui.set_width(list_rect.width());
        // 列表容器 py-1.5；空列表在 不画任何占位文案。
        ui.add_space(6.0);
        // 播放列表倒序显示：队列末尾（最新）的曲目排在第一行，行号→真实下标的映射只此一处。
        for row in 0..playlist.len() {
            let Some(index) = playlist_row_index(row, playlist.len()) else {
                break;
            };
            let item = &playlist[index];
            let active = current_index == Some(index);
            let row = Rect::from_min_size(
                Pos2::new(rect.left() + 8.0, ui.cursor().top() + 1.0),
                Vec2::new(rect.width() - 16.0, 56.0),
            );
            let response = ui.interact(
                row,
                ui.scope_id().with(("music-track", index)),
                Sense::click(),
            );
            if active || response.hovered() {
                ui.painter().rect_filled(
                    row,
                    12,
                    // 当前行 bg-blue-500/10（深色 blue-400/15）
                    // 其它行 hover black/[0.04]（深色 white/[0.06]）。
                    if active {
                        with_alpha(theme::brand(), if theme::is_dark() { 0.15 } else { 0.10 })
                    } else if theme::is_dark() {
                        with_alpha(Color32::WHITE, 0.06)
                    } else {
                        with_alpha(Color32::BLACK, 0.04)
                    },
                );
            }
            let cover = Rect::from_min_size(row.min + Vec2::new(10.0, 8.0), Vec2::splat(40.0));
            paint_music_cover(
                ui,
                cover,
                item.cover.as_ref(),
                &item.performer,
                &item.title,
                40,
                theme::blend(theme::card_bg(), theme::text_faint(), 0.12),
                theme::text_faint(),
                16.0,
            );
            if active && state.playing {
                paint_equalizer(ui, cover, ui.input(|input| input.time));
            }
            let text_x = cover.right() + 12.0;
            let duration_w = 42.0;
            let text_w = (row.right() - 12.0 - duration_w - text_x).max(1.0);
            truncated_text(
                ui,
                Pos2::new(text_x, row.top() + 10.0),
                &item.title,
                13.0,
                if active {
                    theme::brand()
                } else {
                    theme::text_primary()
                },
                text_w,
            );
            truncated_text(
                ui,
                Pos2::new(text_x, row.top() + 29.0),
                &item.performer,
                11.0,
                theme::text_muted(),
                text_w,
            );
            ui.painter().text(
                Pos2::new(row.right() - 12.0, row.center().y),
                egui::Align2::RIGHT_CENTER,
                &overlay_time(item.duration.as_secs_f32()),
                egui::FontId::monospace(11.0),
                theme::text_faint(),
            );
            if let Some(point) =
                crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &response)
            {
                state.open_track_menu(ui.ctx(), index, item, point);
            } else if response.clicked() {
                state.select(index);
            }
            ui.add_space(57.0);
        }
    });
    PlaylistScroll {
        clamped: output.state.clamped_offset().y,
        raw: output.state.unclamped_offset().y,
    }
}

/// 播放列表行号 → 播放队列真实下标：倒序显示，队列末尾（最新）的曲目排在第一行。
///
/// 选中与右键菜单仍传真实下标，显示顺序和队列语义解耦；越界行返回 None。
pub(super) fn playlist_row_index(row: usize, len: usize) -> Option<usize> {
    len.checked_sub(row + 1)
}
