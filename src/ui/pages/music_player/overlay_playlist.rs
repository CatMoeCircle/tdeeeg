//! overlay 右栏播放列表：表头、行绘制、右键菜单与当前曲高亮。

use super::entry::{centered_truncated_text, paint_equalizer, paint_music_cover, truncated_text};
use super::overlay_controls::overlay_time;
use super::state::MusicPlayerState;
use super::with_alpha;
use crate::theme;
use eframe::egui;
use eframe::egui::{Color32, Pos2, Rect, Sense, Ui, Vec2};

/// 宽屏播放列表（表头 + 单一 ScrollArea）。窄屏的列表行与表头由 `overlay_narrow`
/// 放进整页同一个 ScrollArea，共用本文件的表头与行绘制。
pub(super) fn overlay_playlist(ui: &mut Ui, state: &mut MusicPlayerState, rect: Rect) {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("music-overlay-playlist-pane")
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_width(rect.width());
    child.set_height(rect.height());
    child.spacing_mut().item_spacing = Vec2::ZERO;
    let header_h = 41.0;
    let (header, _) = child.allocate_exact_size(Vec2::new(rect.width(), header_h), Sense::hover());
    paint_playlist_header(&mut child, header, state.playlist.len());
    let list_rect = Rect::from_min_max(Pos2::new(rect.left(), header.bottom()), rect.max);
    crate::ui::components::touch_scroll::prepare(&child, "music-overlay-playlist");
    let area = crate::ui::components::touch_scroll::vertical("music-overlay-playlist")
        .max_height(list_rect.height())
        .auto_shrink([false, false]);
    area.show(&mut child, |ui| {
        ui.set_width(list_rect.width());
        // 列表容器 py-1.5；空列表在 不画任何占位文案。
        ui.add_space(6.0);
        playlist_rows(ui, state, list_rect.left(), list_rect.width());
    });
}

/// 播放列表表头：底部分隔线、左侧标题、右侧数量胶囊。
/// `rect` 由调用方用真实高度分配，宽屏列表和窄屏连续滚动页共用。
pub(super) fn paint_playlist_header(ui: &mut Ui, rect: Rect, count_value: usize) {
    ui.painter().line_segment(
        [
            Pos2::new(rect.left(), rect.bottom()),
            Pos2::new(rect.right(), rect.bottom()),
        ],
        egui::Stroke::new(1.0, with_alpha(theme::divider(), 0.50)),
    );
    crate::ui::components::widgets::text(
        ui,
        Pos2::new(rect.left() + 20.0, rect.top() + 13.0),
        "播放列表",
        12.0,
        theme::text_muted(),
    );
    let count = format!("{count_value}");
    let count_w = 24.0;
    let count_rect = Rect::from_min_size(
        Pos2::new(rect.right() - 20.0 - count_w, rect.top() + 9.0),
        Vec2::new(count_w, 22.0),
    );
    ui.painter().rect_filled(
        count_rect,
        11,
        theme::blend(theme::card_bg(), theme::text_muted(), 0.10),
    );
    centered_truncated_text(
        ui,
        Pos2::new(count_rect.center().x, count_rect.top() + 4.0),
        &count,
        11.0,
        theme::text_muted(),
        count_rect.width(),
    );
}

/// 播放列表行：由调用方所在的滚动内容区按顺序绘制。
/// `left` / `width` 是该滚动页面全宽（行自身左右各缩进 8），不依赖某个外层 `Ui` 的裁剪。
pub(super) fn playlist_rows(ui: &mut Ui, state: &mut MusicPlayerState, left: f32, width: f32) {
    let playlist = state.playlist.clone();
    let current_index = state.index;
    // 播放列表倒序显示：队列末尾（最新）的曲目排在第一行，行号→真实下标的映射只此一处。
    for row in 0..playlist.len() {
        let Some(index) = playlist_row_index(row, playlist.len()) else {
            break;
        };
        let item = &playlist[index];
        let active = current_index == Some(index);
        let row = Rect::from_min_size(
            Pos2::new(left + 8.0, ui.cursor().top() + 1.0),
            Vec2::new((width - 16.0).max(1.0), 56.0),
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
}

/// 播放列表行号 → 播放队列真实下标：倒序显示，队列末尾（最新）的曲目排在第一行。
///
/// 选中与右键菜单仍传真实下标，显示顺序和队列语义解耦；越界行返回 None。
pub(super) fn playlist_row_index(row: usize, len: usize) -> Option<usize> {
    len.checked_sub(row + 1)
}
