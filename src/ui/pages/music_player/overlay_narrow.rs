//! 窄屏（<768 / Android 抽屉）播放器：顶部可收起播放器 + 单层播放列表滚动。
//!
//! 展开态沿用左栏内容（大封面 / 曲名 / 进度 / 控制行）；列表向上滚离顶部后收起成一条
//! 64pt 紧凑条（左封面 + 曲名作者 + 右侧上一首 / 播放 / 下一首）。收起态中途反向滚动
//! 不会立刻弹开，只有滚回列表顶部时才还原；点紧凑条左侧也可展开。
//! 高度与透明度过渡由 `animate_value_with_time` 驱动。
//! 播放列表只保留一个 ScrollArea，收起后占满整块面板，不再嵌套在整页滚动里。

use super::entry::{icon_button_at, paint_music_cover, truncated_text};
use super::overlay::{overlay_left, paint_play_button};
use super::overlay_controls::{
    ease_in_out_cubic, narrow_collapse_layers, narrow_collapse_target, narrow_compact_controls,
    narrow_compact_info_rect, narrow_overlay_layout, narrow_player_height, overlay_status_height,
    NARROW_COLLAPSE_ANIM_TIME,
};
use super::overlay_playlist::overlay_playlist;
use super::state::MusicPlayerState;
use super::with_alpha;
use crate::theme;
use crate::ui::components::icons;
use crate::ui::components::widgets;
use eframe::egui;
use eframe::egui::{Pos2, Rect, Sense, Ui, Vec2};

/// 紧凑条封面尺寸与左侧内距。
const COMPACT_COVER_SIZE: f32 = 44.0;
const COMPACT_PAD_LEFT: f32 = 16.0;
const COMPACT_TEXT_GAP: f32 = 12.0;
/// 44pt 短边 → 约 10pt 圆角（`paint_music_cover` 的百分比口径 = radius * 200 / short）。
const COMPACT_COVER_RADIUS_PCT: u8 = 45;

/// 窄屏滚动 -> 收起状态跨帧记忆。`prev_raw` 是上一帧列表原始滚动偏移。
#[derive(Clone, Copy)]
struct NarrowScrollMemory {
    session: u64,
    collapsed: bool,
    prev_raw: Option<f32>,
}

fn scroll_memory_id() -> egui::Id {
    egui::Id::unique("music-player-narrow-scroll-memory")
}

/// 读取收起记忆，同时返回是否为新会话（新会话要把列表也滚回顶部）。
fn load_scroll_memory(ctx: &egui::Context, session: u64) -> (NarrowScrollMemory, bool) {
    match ctx.data(|data| data.get_temp::<NarrowScrollMemory>(scroll_memory_id())) {
        Some(memory) if memory.session == session => (memory, false),
        // 每次重新打开覆盖层（session 变化）都从展开态开始。
        _ => (
            NarrowScrollMemory {
                session,
                collapsed: false,
                prev_raw: None,
            },
            true,
        ),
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
    let (mut memory, fresh_session) = load_scroll_memory(&ctx, session);
    let status_height = overlay_status_height(state);
    let layout = narrow_overlay_layout(panel.height(), header_h, status_height);

    let target = if memory.collapsed { 1.0 } else { 0.0 };
    let collapse_id = egui::Id::unique(("music-player-narrow-collapse", session));
    let linear = ctx.animate_value_with_time(collapse_id, target, NARROW_COLLAPSE_ANIM_TIME);
    let animating = (linear - target).abs() > 0.001;
    let eased = ease_in_out_cubic(linear);
    let player_h = narrow_player_height(&layout, eased);
    let player_rect = Rect::from_min_size(panel.min, Vec2::new(panel.width(), player_h));
    let (expanded_alpha, compact_alpha) = narrow_collapse_layers(eased);

    let mut outcome = NarrowOutcome { close: false };

    if expanded_alpha > 0.01 {
        let expanded_rect =
            Rect::from_min_size(panel.min, Vec2::new(panel.width(), layout.expanded_h));
        let mut expanded_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("music-narrow-expanded")
                .max_rect(expanded_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        expanded_ui.set_width(panel.width());
        expanded_ui.set_height(layout.expanded_h);
        // 高度被收起动画压缩时从底部裁掉展开内容，而不是让它溢出到播放列表上。
        expanded_ui.set_clip_rect(player_rect.intersect(ui.clip_rect()));
        expanded_ui.multiply_opacity(expanded_alpha);

        // 移动端拖拽手柄。
        if handle_h > 0.0 {
            expanded_ui.painter().rect_filled(
                Rect::from_min_size(
                    Pos2::new(panel.center().x - 20.0, panel.top() + 10.0),
                    Vec2::new(40.0, 4.0),
                ),
                2,
                theme::blend(theme::divider(), theme::text_faint(), 0.5),
            );
        }
        // 头部 pl-5 pr-3 pt-4：13 号标题 + 32 圆钮。
        widgets::text(
            &expanded_ui,
            Pos2::new(panel.left() + 20.0, panel.top() + handle_h + 16.0 + 7.0),
            "音乐播放器",
            13.0,
            theme::text_muted(),
        );
        let close_rect = Rect::from_min_size(
            Pos2::new(panel.right() - 12.0 - 32.0, panel.top() + handle_h + 16.0),
            Vec2::splat(32.0),
        );
        if icon_button_at(
            &expanded_ui,
            close_rect,
            ui.scope_id().with("music-overlay-close"),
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
            Pos2::new(panel.left(), panel.top() + header_h),
            Vec2::new(panel.width(), (layout.expanded_h - header_h).max(0.0)),
        );
        overlay_left(
            &mut expanded_ui,
            state,
            left_rect,
            layout.cover_size,
            false,
            24.0,
        );
    }

    let mut expand_requested = false;
    if compact_alpha > 0.01 {
        let bar_rect = Rect::from_min_size(panel.min, Vec2::new(panel.width(), layout.collapsed_h));
        let mut bar_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("music-narrow-compact")
                .max_rect(bar_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        bar_ui.set_width(bar_rect.width());
        bar_ui.set_height(bar_rect.height());
        bar_ui.set_clip_rect(player_rect.intersect(ui.clip_rect()));
        bar_ui.multiply_opacity(compact_alpha);
        // 动画前半段只负责淡入，过半后才接收点击，避免过渡中误触。
        let interactive = eased >= 0.65;
        if overlay_compact_bar(&mut bar_ui, state, bar_rect, ui.scope_id(), interactive) {
            memory.collapsed = false;
            expand_requested = true;
            ctx.request_repaint();
        }
    }

    // 顶部播放器与播放列表之间的分隔线（跟随播放器高度一起移动）。
    ui.painter().line_segment(
        [
            Pos2::new(panel.left(), player_rect.bottom()),
            Pos2::new(panel.right(), player_rect.bottom()),
        ],
        egui::Stroke::new(
            1.0,
            with_alpha(theme::divider(), if theme::is_dark() { 0.30 } else { 0.50 }),
        ),
    );

    let list_rect = Rect::from_min_max(Pos2::new(panel.left(), player_rect.bottom()), panel.max);

    // 滚轮量必须在 ScrollArea 消费前取走；指针落在面板内即算滚动面板（向上收起 / 向下展开）。
    let pointer_in_panel = ctx
        .input(|input| input.pointer.hover_pos())
        .is_some_and(|pos| panel.contains(pos));
    let wheel_intent = if pointer_in_panel {
        -ctx.input(|input| input.smooth_scroll_delta.y)
    } else {
        0.0
    };

    let scroll = overlay_playlist(ui, state, list_rect, fresh_session.then_some(0.0));

    if !expand_requested {
        let raw_delta = memory.prev_raw.map_or(0.0, |prev| scroll.raw - prev);
        let mut intent = wheel_intent;
        if intent.abs() <= 0.01 && !animating {
            // 非动画期间用实际偏移兜底：覆盖滚动条拖动、触摸惯性，以及拖到顶部继续下拉的橡皮筋。
            // 动画期间视口高度在变，偏移可能被夹紧，不能当成用户滚动。
            intent = raw_delta;
        }
        let target_collapsed = narrow_collapse_target(memory.collapsed, scroll.clamped, intent);
        if target_collapsed != memory.collapsed {
            memory.collapsed = target_collapsed;
            ctx.request_repaint();
        }
    }
    memory.prev_raw = Some(scroll.raw);
    store_scroll_memory(&ctx, memory);

    outcome
}

/// 收起态紧凑条：左侧小封面 + 曲名 / 作者（点击展开），右侧上一首 / 播放暂停 / 下一首。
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
