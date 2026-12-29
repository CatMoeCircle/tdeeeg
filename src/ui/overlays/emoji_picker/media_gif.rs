//! GIF pane：搜索框 + 已保存动图的两列虚拟化网格（样式）。
//!
//! 数据与动作都走 `media_contract`：query 变化只写 `PickerState`，宿主防抖后再发
//! TDLib 搜索；右键切换收藏通过 `MediaAction::ToggleSavedGif` 交回宿主。

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, Sense, Ui, UiBuilder, Vec2,
};

use crate::theme;

use crate::ui::components::icons::{self, Icon};

use super::media::{draw_media_empty, draw_media_tile, MediaTileKind};
use super::media_contract::{
    GifContract, MediaAction, MediaCache, MediaGridLayout, MediaPane, MediaPaneState,
};
use super::model::{PickerOptions, PickerState};

/// 搜索区外边距（左右 12 / 上 8 / 下 4）。
const SEARCH_SIDE: f32 = 12.0;
const SEARCH_TOP: f32 = 8.0;
/// 整行高度：上 8 + 输入框 36 + 下 4。
const SEARCH_ROW_HEIGHT: f32 = 48.0;
/// 输入框：`rounded-lg` 8、高 36（行高 20 + `py-1.5` 6×2）、左右内边距 `px-3` 12。
const SEARCH_BOX_HEIGHT: f32 = 36.0;
const SEARCH_BOX_RADIUS: u8 = 8;
const SEARCH_BOX_PADDING: i8 = 12;
const SEARCH_ICON: f32 = 16.0;
const SEARCH_GAP: f32 = 8.0;
const SEARCH_FONT: f32 = 14.0;

/// ★ 已保存角标。
const BADGE_SIDE: f32 = 16.0;
const BADGE_INSET: f32 = 4.0;
const BADGE_GLYPH: f32 = 9.0;

/// 首屏骨架（×3，容器）。
const SKELETON_SIDE: f32 = 80.0;
const SKELETON_COUNT: usize = 3;
const SKELETON_GAP: f32 = 4.0;
const SKELETON_PADDING_Y: f32 = 32.0;
const SKELETON_RADIUS: u8 = 8;

/// 底部「加载更多」提示。
const LOAD_MORE_HEIGHT: f32 = 40.0;
const LOAD_MORE_FONT: f32 = 12.0;
/// 距底还剩这么多就预取下一页（`preloadPx = max(视口 × 0.9, 240)`）。
const PRELOAD_DISTANCE: f32 = 240.0;

/// 右键菜单：紧凑单条动作（收藏 / 取消收藏）。
const MENU_WIDTH: f32 = 176.0;
const MENU_PADDING: i8 = 4;
const MENU_ROW_HEIGHT: f32 = 30.0;
const MENU_ROW_RADIUS: u8 = 6;
const MENU_FONT: f32 = 13.0;

pub(super) fn draw_gif_pane(
    ui: &mut Ui,
    state: &mut PickerState,
    options: &PickerOptions<'_>,
    media: &MediaPaneState,
) {
    let width = state.effective_width();
    draw_search(ui, state, width);
    if media.gifs.is_empty() {
        // 搜索中先画骨架，不要先闪一帧「未找到」；只有确定没有结果时才给空态文案。
        if media.gif_searching {
            draw_skeletons(ui, width);
        } else {
            draw_media_empty(
                ui,
                width,
                media.loading,
                &crate::i18n::tr("NoGifsFound", "未找到 GIF"),
            );
        }
        return;
    }
    if ui.available_height() <= 0.0 {
        return;
    }
    if draw_grid(ui, state, options, media, width) {
        state.media_actions.push(MediaAction::LoadMore);
    }
    // 只给可见 GIF 的重绘预算：离屏格子下载完成由宿主的状态同步带入下一帧。
    let visible: std::collections::HashSet<i32> = state
        .media_visible_mains
        .iter()
        .chain(state.media_visible_thumbs.iter())
        .copied()
        .collect();
    if media.gifs.iter().any(|gif| {
        matches!(gif.cache, MediaCache::Downloading)
            && (visible.contains(&gif.file_id) || visible.contains(&gif.thumbnail_file_id))
    }) {
        ui.ctx().request_repaint_after(Duration::from_millis(120));
    }
}

/// 搜索框：外框走主题的次级按钮底
/// 左侧放大镜、右侧有内容时的清除钮；输入只写 picker 状态，请求由宿主防抖。
fn draw_search(ui: &mut Ui, state: &mut PickerState, width: f32) {
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, SEARCH_ROW_HEIGHT), Sense::hover());
    let box_rect = Rect::from_min_size(
        Pos2::new(row.left() + SEARCH_SIDE, row.top() + SEARCH_TOP),
        Vec2::new((width - SEARCH_SIDE * 2.0).max(0.0), SEARCH_BOX_HEIGHT),
    );
    let mut box_ui = ui.new_child(UiBuilder::new().max_rect(box_rect));
    box_ui.set_clip_rect(box_ui.clip_rect().intersect(box_rect));
    egui::Frame::new()
        .fill(theme::secondary_button_bg())
        .corner_radius(CornerRadius::same(SEARCH_BOX_RADIUS))
        .inner_margin(egui::Margin::symmetric(SEARCH_BOX_PADDING, 0))
        .show(&mut box_ui, |ui| {
            ui.set_width(box_rect.width());
            ui.set_height(box_rect.height());
            ui.horizontal_centered(|ui| {
                ui.set_width(box_rect.width());
                ui.set_height(box_rect.height());
                let (icon_rect, _) =
                    ui.allocate_exact_size(Vec2::splat(SEARCH_ICON), Sense::hover());
                icons::paint(ui, Icon::Search, icon_rect, theme::text_faint());
                ui.add_space(SEARCH_GAP);
                let clear_space = if state.media_query.is_empty() {
                    0.0
                } else {
                    SEARCH_GAP + SEARCH_ICON
                };
                let text_width = (box_rect.width()
                    - f32::from(SEARCH_BOX_PADDING) * 2.0
                    - SEARCH_ICON
                    - SEARCH_GAP
                    - clear_space)
                    .max(24.0);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut state.media_query)
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::ZERO)
                        .align(Align2::LEFT_CENTER)
                        .text_color(theme::text_primary())
                        .font(FontId::proportional(SEARCH_FONT))
                        .desired_width(text_width)
                        .hint_text(crate::i18n::tr("Search", "Search")),
                );
                if response.changed() {
                    // 宿主看到时间戳后自己做防抖，picker 不发请求。
                    state.media_query_changed_at = Some(Instant::now());
                }
                if !state.media_query.is_empty() {
                    ui.add_space(SEARCH_GAP);
                    let (clear_rect, clear) =
                        ui.allocate_exact_size(Vec2::splat(SEARCH_ICON), Sense::click());
                    let color = if clear.hovered() {
                        theme::text_muted()
                    } else {
                        theme::text_faint()
                    };
                    icons::paint(ui, Icon::Close, clear_rect, color);
                    if clear.clicked() {
                        state.media_query.clear();
                        state.media_query_changed_at = Some(Instant::now());
                    }
                }
            });
        });
}

/// 首屏骨架：3 个 80pt 圆角块居中，纯色无动画（注释写明「纯色占位，无动画」）。
fn draw_skeletons(ui: &mut Ui, width: f32) {
    let height = (SKELETON_SIDE + SKELETON_PADDING_Y * 2.0).max(ui.available_height());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let total =
        SKELETON_SIDE * SKELETON_COUNT as f32 + SKELETON_GAP * (SKELETON_COUNT as f32 - 1.0);
    let left = rect.center().x - total / 2.0;
    for index in 0..SKELETON_COUNT {
        let cell = Rect::from_min_size(
            Pos2::new(
                left + index as f32 * (SKELETON_SIDE + SKELETON_GAP),
                rect.top() + SKELETON_PADDING_Y,
            ),
            Vec2::splat(SKELETON_SIDE),
        );
        // sp-skeleton 是 rgba(128,128,128,.12) 纯色块；主题里最接近的灰阶是 hover_bg。
        ui.painter()
            .rect_filled(cell, CornerRadius::same(SKELETON_RADIUS), theme::hover_bg());
    }
}

/// 两列正方形网格；返回是否已滚到预取阈值（宿主据此发 LoadMore）。
fn draw_grid(
    ui: &mut Ui,
    state: &mut PickerState,
    options: &PickerOptions<'_>,
    media: &MediaPaneState,
    width: f32,
) -> bool {
    let layout = MediaGridLayout::for_pane(MediaPane::Gif, width);
    let hint_height = if media.gif_has_more {
        LOAD_MORE_HEIGHT
    } else {
        0.0
    };
    let scroll_salt = ("emoji-media-gif", state.host);
    crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
    let scroll =
        crate::ui::components::touch_scroll::vertical(scroll_salt).auto_shrink([false, false]);
    let output = scroll.show_viewport(ui, |ui, viewport| {
        let count = media.gifs.len();
        let content_height = layout.content_height(count) + hint_height;
        ui.set_width(width);
        ui.set_height(content_height);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let rows = layout.rows(count);
        let row_height = layout.row_height();
        let first = ((viewport.top() / row_height).floor().max(0.0) as usize).min(rows);
        if first > 0 {
            ui.allocate_space(Vec2::new(width, first as f32 * row_height));
        }
        let mut y = first as f32 * row_height;
        let mut visible_thumbs: Vec<i32> = Vec::new();
        let mut visible_mains: Vec<i32> = Vec::new();
        for row in first..rows {
            if y >= viewport.bottom() {
                break;
            }
            let (row_rect, _) =
                ui.allocate_exact_size(Vec2::new(width, row_height), Sense::hover());
            let mut row_ui = ui.new_child(UiBuilder::new().max_rect(row_rect));
            row_ui.set_clip_rect(row_ui.clip_rect().intersect(row_rect));
            row_ui.spacing_mut().item_spacing = Vec2::ZERO;
            for column in 0..layout.columns {
                let index = row * layout.columns + column;
                let Some(gif) = media.gifs.get(index) else {
                    break;
                };
                let tile_rect = layout.tile_rect(index, row_rect.min);
                let id = Id::unique(("emoji-media-gif", state.host, index));
                paint_gif_tile(&mut row_ui, state, options, gif, tile_rect, id);
                if gif.thumbnail_file_id > 0 {
                    visible_thumbs.push(gif.thumbnail_file_id);
                } else {
                    visible_mains.push(gif.file_id);
                }
            }
            y += row_height;
        }
        let hint_top = content_height - LOAD_MORE_HEIGHT;
        if media.gif_has_more && hint_top < viewport.bottom() {
            ui.painter().text(
                Pos2::new(
                    ui.max_rect().left() + width / 2.0,
                    hint_top + LOAD_MORE_HEIGHT / 2.0,
                ),
                Align2::CENTER_CENTER,
                crate::i18n::tr("LoadMore", "own.common.load_more"),
                FontId::proportional(LOAD_MORE_FONT),
                theme::text_faint(),
            );
        }
        let rest = content_height - y;
        if rest > 0.0 {
            ui.allocate_space(Vec2::new(width, rest));
        }
        state.media_visible_groups.clear();
        state.media_visible_thumbs = visible_thumbs;
        state.media_visible_mains = visible_mains;
    });
    media.gif_has_more
        && output.state.clamped_offset().y + output.inner_rect.height() + PRELOAD_DISTANCE
            >= output.content_size.y
}

/// 画一个 GIF 格：渲染 / 骨架、★ 已保存角标、左键选图、右键收藏菜单。
fn paint_gif_tile(
    ui: &mut Ui,
    state: &mut PickerState,
    options: &PickerOptions<'_>,
    gif: &GifContract,
    rect: Rect,
    id: Id,
) {
    if draw_media_tile(
        ui,
        options.media_renderer,
        rect,
        id,
        MediaTileKind::Gif(gif),
        false,
    ) {
        state.media_actions.push(MediaAction::SelectGif {
            file_id: gif.file_id,
        });
    }
    // 右键可能落在格子上，也可能落在叠在右上角的星标上：两处都要认。
    let response = ui.ctx().read_response(id);
    let tile_secondary = response
        .as_ref()
        .is_some_and(|response| response.secondary_clicked());
    let badge_hovered = ui.rect_contains_pointer(saved_badge_rect(rect));
    if gif.is_saved {
        paint_saved_badge(ui, id, rect, badge_hovered);
    }
    let secondary =
        tile_secondary || (badge_hovered && ui.input(|input| input.pointer.secondary_clicked()));
    if secondary {
        if let Some(position) = ui.input(|input| input.pointer.interact_pos()) {
            draw_saved_menu(ui, state, gif, id, position);
        }
    }
}

/// ★ 已保存角标（`absolute top-1 right-1 w-4 h-4 rounded-full bg-black/50`
/// 9pt 白字居中）；悬停时略加深，提示可以在这里右键取消收藏。
fn paint_saved_badge(ui: &mut Ui, id: Id, tile: Rect, hovered: bool) {
    let badge = saved_badge_rect(tile);
    let fill = if hovered {
        Color32::from_black_alpha(160)
    } else {
        Color32::from_black_alpha(128)
    };
    ui.painter()
        .circle_filled(badge.center(), badge.width() / 2.0, fill);
    ui.painter().text(
        badge.center(),
        Align2::CENTER_CENTER,
        "★",
        FontId::proportional(BADGE_GLYPH),
        theme::contrast_text(Color32::BLACK),
    );
    ui.interact(badge, id.with("saved_badge"), Sense::hover())
        .on_hover_text(crate::i18n::tr("lng_media_type_saved", "own.common.saved"));
}

fn saved_badge_rect(tile: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(
            tile.right() - BADGE_INSET - BADGE_SIDE,
            tile.top() + BADGE_INSET,
        ),
        Vec2::splat(BADGE_SIDE),
    )
}

/// GIF 右键菜单：一条「添加到 GIF / 删除」（已保存的动图再右键就是取消收藏）。
fn draw_saved_menu(ui: &mut Ui, state: &mut PickerState, gif: &GifContract, id: Id, pointer: Pos2) {
    let popup_id = id.with("saved_menu");
    // 上一帧就开着才判定「点外面关闭」，否则右键松手的同一次点击会立刻把它关掉。
    let was_open = ui.ctx().read_response(popup_id).is_some();
    let label = if gif.is_saved {
        crate::i18n::tr("Delete", "Delete")
    } else {
        crate::i18n::tr("SaveToGIFs", "SaveToGIFs")
    };
    let mut activated = false;
    super::paint::show_popup_catcher(ui.ctx(), popup_id.with("outside_catcher"));
    let shown = egui::Popup::new(
        popup_id,
        ui.ctx().clone(),
        egui::PopupAnchor::Position(pointer),
        ui.layer_id(),
    )
    .kind(egui::PopupKind::Menu)
    .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
    .open_memory(egui::SetOpenCommand::Bool(true))
    .width(MENU_WIDTH)
    .frame(
        egui::Frame::new()
            .fill(theme::popover_bg())
            .stroke(egui::Stroke::new(1.0, theme::popover_border()))
            .corner_radius(CornerRadius::same(8))
            .shadow(theme::popover_shadow())
            .inner_margin(egui::Margin::same(MENU_PADDING)),
    )
    .show(|ui| {
        let (row, response) = ui.allocate_exact_size(
            Vec2::new(
                (MENU_WIDTH - f32::from(MENU_PADDING) * 2.0).max(24.0),
                MENU_ROW_HEIGHT,
            ),
            Sense::click(),
        );
        if response.hovered() {
            ui.painter()
                .rect_filled(row, CornerRadius::same(MENU_ROW_RADIUS), theme::hover_bg());
        }
        ui.painter().text(
            Pos2::new(row.left() + 8.0, row.center().y),
            Align2::LEFT_CENTER,
            &label,
            FontId::proportional(MENU_FONT),
            theme::text_primary(),
        );
        if response.clicked() {
            state.media_actions.push(MediaAction::ToggleSavedGif {
                file_id: gif.file_id,
            });
            activated = true;
        }
    });
    if activated {
        egui::Popup::close_id(ui.ctx(), popup_id);
        return;
    }
    if was_open {
        if let Some(shown) = &shown {
            let outside = ui.input(|input| {
                input.pointer.any_click()
                    && input
                        .pointer
                        .interact_pos()
                        .is_some_and(|pos| !shown.response.rect.contains(pos))
            });
            if outside {
                egui::Popup::close_id(ui.ctx(), popup_id);
            }
        }
    }
}
