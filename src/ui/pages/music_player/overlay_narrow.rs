//! 窄屏（<768 / Android 抽屉）播放器：原播放器跟随页面连续滚动，滚出顶部后才显示紧凑条。
//!
//! 大封面、标题、进度、控制行和播放列表在同一个 ScrollArea 中顺序排列；向上滚动时原内容
//! 连续上移，不压缩高度、不重排列表。原播放器整块滚出面板顶部后，才在顶部覆盖 64pt
//! 紧凑条（左封面 + 曲名作者 + 右侧上一首 / 播放 / 下一首）。往回滚到原播放器重新入画面前
//! 紧凑条隐藏；点紧凑条左侧滚回顶部。

use super::entry::{icon_button_at, paint_music_cover, truncated_text};
use super::overlay::{overlay_left, paint_play_button};
use super::overlay_controls::{
    narrow_compact_controls, narrow_compact_info_rect, narrow_compact_visible,
    narrow_overlay_layout, overlay_panel_fill, overlay_status_height,
};
use super::overlay_playlist::{paint_playlist_header, playlist_rows};
use super::state::MusicPlayerState;
use super::with_alpha;
use crate::theme;
use crate::ui::components::icons;
use crate::ui::components::widgets;
use eframe::egui;
use eframe::egui::{CornerRadius, Pos2, Rect, Sense, Ui, Vec2};

/// 紧凑条封面尺寸与左侧内距。
const COMPACT_COVER_SIZE: f32 = 44.0;
const COMPACT_PAD_LEFT: f32 = 16.0;
const COMPACT_TEXT_GAP: f32 = 12.0;
/// 44pt 短边 → 约 10pt 圆角（`paint_music_cover` 的百分比口径 = radius * 200 / short）。
const COMPACT_COVER_RADIUS_PCT: u8 = 45;
/// 窄屏模态面板顶部两角圆角，紧凑条覆盖在面板顶部时沿用同一轮廓。
const NARROW_PANEL_TOP_RADIUS: u8 = 24;

/// 窄屏连续滚动页的跨帧记忆：当前是否已滚出原播放器、偏移量与滚动页代号。
#[derive(Clone, Copy)]
struct NarrowScrollMemory {
    session: u64,
    compact_visible: bool,
    offset: f32,
    /// 点击紧凑条信息区回到顶部时递增，下一帧换用新的 ScrollArea id，连带清掉惯性速度。
    scroll_generation: u32,
}

fn scroll_memory_id() -> egui::Id {
    egui::Id::unique("music-player-narrow-scroll-memory")
}

/// 读取滚动记忆；新会话从原播放器顶部开始。
fn load_scroll_memory(ctx: &egui::Context, session: u64) -> NarrowScrollMemory {
    match ctx.data(|data| data.get_temp::<NarrowScrollMemory>(scroll_memory_id())) {
        Some(memory) if memory.session == session => memory,
        // 每次重新打开覆盖层（session 变化）都从原播放器顶部开始。
        _ => NarrowScrollMemory {
            session,
            compact_visible: false,
            offset: 0.0,
            scroll_generation: 0,
        },
    }
}

fn store_scroll_memory(ctx: &egui::Context, memory: NarrowScrollMemory) {
    ctx.data_mut(|data| data.insert_temp(scroll_memory_id(), memory));
}

#[cfg(test)]
pub(super) fn narrow_scroll_state(ctx: &egui::Context) -> Option<(bool, Option<f32>)> {
    ctx.data(|data| data.get_temp::<NarrowScrollMemory>(scroll_memory_id()))
        .map(|memory| (memory.collapsed, memory.prev_raw))
}

pub(super) struct NarrowOutcome {
    pub(super) close: bool,
}

pub(super) fn show_narrow_player(
    ui: &mut Ui,
    state: &mut MusicPlayerState,
    panel: Rect,
    handle_h: f32,
    header_h: f32,
) -> NarrowOutcome {
    let ctx = ui.ctx().clone();
    let session = state.overlay_session();
    let mut memory = load_scroll_memory(&ctx, session);
    let status_height = overlay_status_height(state);
    let layout = narrow_overlay_layout(panel.height(), header_h, status_height);
    let scope = ui.scope_id();
    let mut outcome = NarrowOutcome { close: false };

    // 原播放器与播放列表共用同一个纵向 ScrollArea：滚动只移动内容，不改变视口或内容高度。
    // 会话号 + 回到顶部代号一起进入 ScrollArea id：重开覆盖层或点紧凑条回顶时都会使用
    // 全新的滚动状态，不会带回上一次的偏移、动画目标或触摸惯性。
    let scroll_salt = ("music-overlay-playlist", session, memory.scroll_generation);
    let mut scroll_host = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("music-narrow-scroll-host")
            .max_rect(panel)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    scroll_host.set_width(panel.width());
    scroll_host.set_height(panel.height());
    crate::ui::components::touch_scroll::prepare(&scroll_host, scroll_salt);
    let area = crate::ui::components::touch_scroll::vertical(scroll_salt)
        .max_width(panel.width())
        .max_height(panel.height())
        .auto_shrink([false, false]);

    let output = area.show(&mut scroll_host, |ui| {
        ui.set_width(panel.width());
        ui.spacing_mut().item_spacing = Vec2::ZERO;

        // 原播放器整块作为页面头部占据自己的高度；滚上来时和列表一起连续上移。
        let (top_slot, _) =
            ui.allocate_exact_size(Vec2::new(panel.width(), layout.expanded_h), Sense::hover());
        let mut expanded_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("music-narrow-expanded")
                .max_rect(top_slot)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        expanded_ui.set_width(top_slot.width());
        expanded_ui.set_height(top_slot.height());
        expanded_ui.set_clip_rect(top_slot.intersect(ui.clip_rect()));

        // 移动端拖拽手柄随原播放器一起滚走，不再固定在列表上方。
        if handle_h > 0.0 {
            expanded_ui.painter().rect_filled(
                Rect::from_min_size(
                    Pos2::new(top_slot.center().x - 20.0, top_slot.top() + 10.0),
                    Vec2::new(40.0, 4.0),
                ),
                2,
                theme::blend(theme::divider(), theme::text_faint(), 0.5),
            );
        }
        // 头部 pl-5 pr-3 pt-4：13 号标题 + 32 圆钮。
        widgets::text(
            &mut expanded_ui,
            Pos2::new(
                top_slot.left() + 20.0,
                top_slot.top() + handle_h + 16.0 + 7.0,
            ),
            "音乐播放器",
            13.0,
            theme::text_muted(),
        );
        let close_rect = Rect::from_min_size(
            Pos2::new(
                top_slot.right() - 12.0 - 32.0,
                top_slot.top() + handle_h + 16.0,
            ),
            Vec2::splat(32.0),
        );
        if icon_button_at(
            &expanded_ui,
            close_rect,
            scope.with("music-overlay-close"),
            icons::Icon::Close,
            false,
            16.0,
            theme::text_faint(),
        )
        .clicked()
        {
            outcome.close = true;
        }
        let left_rect = Rect::from_min_size(
            Pos2::new(top_slot.left(), top_slot.top() + header_h),
            Vec2::new(top_slot.width(), (layout.expanded_h - header_h).max(0.0)),
        );
        overlay_left(
            &mut expanded_ui,
            state,
            left_rect,
            layout.cover_size,
            false,
            24.0,
        );

        // 原播放器与播放列表之间的分隔线在滚动内容里，随内容一起上移。
        ui.painter().line_segment(
            [
                Pos2::new(top_slot.left(), top_slot.bottom()),
                Pos2::new(top_slot.right(), top_slot.bottom()),
            ],
            egui::Stroke::new(
                1.0,
                with_alpha(theme::divider(), if theme::is_dark() { 0.30 } else { 0.50 }),
            ),
        );

        let (header_rect, _) =
            ui.allocate_exact_size(Vec2::new(panel.width(), 41.0), Sense::hover());
        paint_playlist_header(ui, header_rect, state.playlist.len());
        ui.add_space(6.0);
        playlist_rows(ui, state, panel.left(), panel.width());
    });

    let offset = output.state.clamped_offset().y;
    let compact_visible = narrow_compact_visible(offset, layout.expanded_h);
    let mut expand_requested = false;
    if compact_visible {
        let bar_rect = Rect::from_min_size(
            panel.min,
            Vec2::new(panel.width(), layout.collapsed_h.min(panel.height())),
        );
        let bar_radius = CornerRadius {
            nw: NARROW_PANEL_TOP_RADIUS,
            ne: NARROW_PANEL_TOP_RADIUS,
            sw: 0,
            se: 0,
        };
        // 两层同色面板底把滚动经过的内容压住，保持紧凑条文字与图标清晰。
        ui.painter()
            .rect_filled(bar_rect, bar_radius, overlay_panel_fill());
        ui.painter()
            .rect_filled(bar_rect, bar_radius, overlay_panel_fill());
        let mut bar_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("music-narrow-compact")
                .max_rect(bar_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        bar_ui.set_width(bar_rect.width());
        bar_ui.set_height(bar_rect.height());
        bar_ui.set_clip_rect(bar_rect.intersect(ui.clip_rect()));
        expand_requested = overlay_compact_bar(&mut bar_ui, state, bar_rect, scope, true);
        ui.painter().line_segment(
            [
                Pos2::new(bar_rect.left(), bar_rect.bottom()),
                Pos2::new(bar_rect.right(), bar_rect.bottom()),
            ],
            egui::Stroke::new(
                1.0,
                with_alpha(theme::divider(), if theme::is_dark() { 0.30 } else { 0.50 }),
            ),
        );
    }

    if expand_requested {
        memory.scroll_generation = memory.scroll_generation.wrapping_add(1);
        ctx.request_repaint();
    }
    memory.session = session;
    memory.compact_visible = compact_visible;
    memory.offset = offset;
    store_scroll_memory(&ctx, memory);

    outcome
}

/// 顶部紧凑条：左侧小封面 + 曲名 / 作者（点击回到顶部），右侧上一首 / 播放暂停 / 下一首。
/// 返回是否点击了左侧信息区请求展开。
fn overlay_compact_bar(
    ui: &mut Ui,
    state: &mut MusicPlayerState,
    rect: Rect,
    scope: egui::Id,
    interactive: bool,
) -> bool {
    let cover = Rect::from_min_size(
        Pos2::new(
            rect.left() + COMPACT_PAD_LEFT,
            rect.center().y - COMPACT_COVER_SIZE * 0.5,
        ),
        Vec2::splat(COMPACT_COVER_SIZE),
    );
    let controls = narrow_compact_controls(rect);
    let info_rect = narrow_compact_info_rect(rect);
    let text_x = cover.right() + COMPACT_TEXT_GAP;
    let text_w = ((controls[0].left() - 8.0) - text_x).max(1.0);

    let mut expand = false;
    if interactive {
        let info = ui.interact(
            info_rect,
            scope.with("music-narrow-compact-info"),
            Sense::click(),
        );
        if info.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            let hover_rect = info_rect.shrink2(Vec2::new(8.0, 8.0));
            ui.painter().with_clip_rect(hover_rect).rect_filled(
                hover_rect,
                12,
                theme::list_hover(),
            );
        }
        if info.clicked() {
            expand = true;
        }
    }

    {
        let track = state.current();
        let cover_photo = track.and_then(|track| track.cover.as_ref());
        let performer = track.map(|track| track.performer.as_str()).unwrap_or("");
        let title = track.map(|track| track.title.as_str()).unwrap_or("未播放");
        paint_music_cover(
            ui,
            cover,
            cover_photo,
            performer,
            title,
            COMPACT_COVER_RADIUS_PCT,
            theme::blend(theme::card_bg(), theme::text_faint(), 0.12),
            theme::text_faint(),
            18.0,
        );
        let title_top = rect.center().y - 18.0;
        truncated_text(
            ui,
            Pos2::new(text_x, title_top),
            title,
            14.0,
            theme::text_primary(),
            text_w,
        );
        truncated_text(
            ui,
            Pos2::new(text_x, title_top + 21.0),
            performer,
            11.0,
            theme::text_muted(),
            text_w,
        );
    }

    let prev = controls[0];
    let play = controls[1];
    let next = controls[2];
    let prev_clicked = if interactive {
        icon_button_at(
            ui,
            prev,
            scope.with("music-narrow-compact-prev"),
            icons::Icon::SkipBack,
            false,
            18.0,
            theme::text_primary(),
        )
        .clicked()
    } else {
        icons::paint(
            ui,
            icons::Icon::SkipBack,
            Rect::from_center_size(prev.center(), Vec2::splat(18.0)),
            theme::text_primary(),
        );
        false
    };
    let play_response = if interactive {
        let response = ui.interact(
            play,
            scope.with("music-narrow-compact-play"),
            Sense::click(),
        );
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        Some(response)
    } else {
        None
    };
    paint_play_button(
        ui,
        play,
        state.playing,
        play_response
            .as_ref()
            .is_some_and(|response| response.hovered()),
        18.0,
    );
    let next_clicked = if interactive {
        icon_button_at(
            ui,
            next,
            scope.with("music-narrow-compact-next"),
            icons::Icon::SkipForward,
            false,
            18.0,
            theme::text_primary(),
        )
        .clicked()
    } else {
        icons::paint(
            ui,
            icons::Icon::SkipForward,
            Rect::from_center_size(next.center(), Vec2::splat(18.0)),
            theme::text_primary(),
        );
        false
    };
    if prev_clicked {
        state.prev();
    }
    if play_response.is_some_and(|response| response.clicked()) {
        state.toggle_play();
    }
    if next_clicked {
        state.next();
    }
    expand
}
