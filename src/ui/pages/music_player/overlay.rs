//! 大播放器 overlay 主体：尺寸决策、头部与左栏控制区、快捷键与收起逻辑。

use super::cover::{paint_cover_halo, paint_cover_shade};
use super::entry::{
    button_fill, centered_truncated_text, icon_button_at, paint_music_cover, truncated_text,
};
use super::overlay_controls::{
    control_buttons, overlay_panel_fill, overlay_ring, overlay_shadow, overlay_status_height,
    overlay_time, repeat_icon, volume_hover_zone, volume_icon, volume_popup_rect, VOLUME_POPUP_H,
    VOLUME_POPUP_W,
};
use super::overlay_playlist::overlay_playlist;
use super::slider::{
    load_scrub_preview, overlay_slider, overlay_slider_hit, paint_overlay_slider, ratio_at_x,
    store_scrub_preview,
};
use super::state::MusicPlayerState;
use super::types::{MusicPlayerEvent, RepeatMode};
use super::with_alpha;
use crate::theme;
use crate::ui::components::icons;
use crate::ui::components::widgets;
use eframe::egui;
use eframe::egui::{Color32, Pos2, Rect, Sense, Ui, Vec2};

/// 播放键（w-16 h-16 圆钮 + 26 号图标，暂停图标不额外偏移）。
/// 底色跟随主题色但半透明、图标用主题色，不铺渐变的实心品牌圆。
pub(super) fn paint_play_button(
    ui: &Ui,
    rect: Rect,
    preparing: bool,
    playing: bool,
    hovered: bool,
    icon_size: f32,
) {
    let center = rect.center();
    let radius = rect.width() * 0.5;
    // 轻投影只做层次，不带主题色。
    ui.painter().circle_filled(
        center + Vec2::new(0.0, 2.0),
        radius,
        Color32::from_black_alpha(if theme::is_dark() { 40 } else { 18 }),
    );
    ui.painter()
        .circle_filled(center, radius, button_fill(hovered));
    if preparing {
        widgets::spinner_at(
            ui,
            Rect::from_center_size(center, Vec2::splat((icon_size + 2.0).max(14.0))),
        );
        return;
    }
    let icon = if playing {
        icons::Icon::Pause
    } else {
        icons::Icon::Play
    };
    let icon_offset = if playing {
        Vec2::ZERO
    } else {
        Vec2::new(1.0, 0.0)
    };
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(center + icon_offset, Vec2::splat(icon_size)),
        theme::brand(),
    );
}

pub(super) fn overlay_left(
    ui: &mut Ui,
    state: &mut MusicPlayerState,
    rect: Rect,
    cover_size: f32,
    centered: bool,
    pad_x: f32,
) {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    child.set_width(rect.width());
    child.set_height(rect.height());
    child.spacing_mut().item_spacing = Vec2::ZERO;
    let track = state.current().cloned();
    // 左栏 md:px-7（28）/ 单栏 px-6（24）。
    let content_w = (rect.width() - pad_x * 2.0).max(1.0);
    let content_h = cover_size + 219.0 + overlay_status_height(state);
    if centered {
        // md:justify-center：内容在左栏垂直居中。
        child.add_space(((rect.height() - content_h) * 0.5).max(0.0));
    } else {
        // 单栏 pt-2：不居中，顶部留 8。
        child.add_space(8.0);
    }
    let (cover_rect, _) = child.allocate_exact_size(Vec2::splat(cover_size), Sense::hover());
    // 封面自身的光晕先画，再叠封面本体（-inset-3 blur-2xl 光斑）。
    paint_cover_halo(
        &child,
        cover_rect,
        track.as_ref().and_then(|track| track.cover.as_ref()),
    );
    paint_music_cover(
        &child,
        cover_rect,
        track.as_ref().and_then(|track| track.cover.as_ref()),
        track
            .as_ref()
            .map(|track| track.performer.as_str())
            .unwrap_or(""),
        track
            .as_ref()
            .map(|track| track.title.as_str())
            .unwrap_or(""),
        15,
        theme::brand(),
        Color32::WHITE,
        64.0,
    );
    // 有真实封面才压暗底部；无封面时保持纯主题色。
    if track.as_ref().is_some_and(|track| track.cover.is_some()) {
        paint_cover_shade(&child, cover_rect, 15);
    }
    child.add_space(20.0);
    let title = track
        .as_ref()
        .map(|track| track.title.as_str())
        .unwrap_or("AccDescrMsgNotPlayed");
    let (title_rect, _) = child.allocate_exact_size(Vec2::new(content_w, 22.0), Sense::hover());
    centered_truncated_text(
        &mut child,
        Pos2::new(title_rect.center().x, title_rect.top() + 2.0),
        title,
        17.0,
        theme::text_primary(),
        title_rect.width(),
    );
    child.add_space(4.0);
    let performer = track
        .as_ref()
        .map(|track| track.performer.as_str())
        .unwrap_or("");
    let (performer_rect, _) = child.allocate_exact_size(Vec2::new(content_w, 18.0), Sense::hover());
    centered_truncated_text(
        &mut child,
        Pos2::new(performer_rect.center().x, performer_rect.top() + 2.0),
        performer,
        13.0,
        theme::text_muted(),
        performer_rect.width(),
    );
    child.add_space(16.0);
    let scrub_id = child.scope_id().with("music-overlay-scrub");
    let mut preview: Option<f32> = load_scrub_preview(&child, scrub_id);
    let mut ratio = preview.unwrap_or_else(|| state.progress());
    // 缓冲段：下载完成 = 铺满；TDLib 下载中按真实已下载比例推进（不再单独画下载进度条）。
    let buffered = state.buffered_fraction();
    // 先拿交互响应、更新预览，最后才画：圆点跟着指针走，不落后一帧。
    let (response, slider_rect) = overlay_slider_hit(&mut child, content_w, 20.0);
    if response.dragged() || response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            ratio = ratio_at_x(slider_rect, pos.x);
            preview = Some(ratio);
        }
    } else if preview.is_some() && !child.input(|input| input.pointer.any_down()) {
        state.seek(ratio);
        preview = None;
    }
    store_scrub_preview(&child, scrub_id, preview);
    paint_overlay_slider(
        &child,
        slider_rect,
        &response,
        ratio,
        buffered,
        theme::brand(),
        // 轨道静止 5pt、hover 加粗到 7.5pt；圆点静止 5pt、hover 放大到 ~7.25pt。
        5.0,
        true,
    );
    let (times, _) = child.allocate_exact_size(Vec2::new(content_w, 16.0), Sense::hover());
    let position = if preview.is_some() {
        ratio * state.duration_seconds()
    } else {
        state.position_seconds()
    };
    child.painter().text(
        times.left_center(),
        egui::Align2::LEFT_CENTER,
        overlay_time(position),
        egui::FontId::proportional(11.0),
        theme::text_muted(),
    );
    child.painter().text(
        times.right_center(),
        egui::Align2::RIGHT_CENTER,
        overlay_time(state.duration_seconds()),
        egui::FontId::proportional(11.0),
        theme::text_muted(),
    );
    child.add_space(12.0);
    // flex items-center justify-center: reserve one fixed row, then place every
    // differently sized button on the same centre line (never inherit cursor height).
    let (controls, _) = child.allocate_exact_size(Vec2::new(272.0, 64.0), Sense::hover());
    let buttons = control_buttons(controls);
    let volume_rect = buttons[4];
    let volume_active_id = child.scope_id().with("music-volume-active");
    let repeat_color = if state.repeat == RepeatMode::None {
        theme::text_faint()
    } else {
        theme::brand()
    };
    if icon_button_at(
        &child,
        buttons[0],
        child.scope_id().with("repeat"),
        repeat_icon(state.repeat),
        false,
        18.0,
        repeat_color,
    )
    .clicked()
    {
        state.cycle_repeat();
    }
    if icon_button_at(
        &child,
        buttons[1],
        child.scope_id().with("previous"),
        icons::Icon::SkipBack,
        false,
        20.0,
        theme::text_primary(),
    )
    .clicked()
    {
        state.prev();
    }
    // 播放键：渐变圆 + 彩色投影（不是纯色品牌圆）。
    let play_response = child.interact(buttons[2], child.scope_id().with("play"), Sense::click());
    if play_response.hovered() {
        child.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    paint_play_button(
        &child,
        buttons[2],
        state.preparing,
        state.playing,
        play_response.hovered(),
        26.0,
    );
    if play_response.clicked() {
        state.toggle_play();
    }
    if icon_button_at(
        &child,
        buttons[3],
        child.scope_id().with("next"),
        icons::Icon::SkipForward,
        false,
        20.0,
        theme::text_primary(),
    )
    .clicked()
    {
        state.next();
    }
    let volume_response = icon_button_at(
        &child,
        volume_rect,
        child.scope_id().with("volume"),
        volume_icon(state.volume),
        false,
        18.0,
        theme::text_primary(),
    );
    if volume_response.clicked() {
        state.toggle_mute();
    }
    // 音量弹层：按钮 hover 打开；指针落在「按钮 ∪ 真实弹层 ∪ 过渡带」里就一直显示。
    // 有 ~5pt 两不沾的缝，鼠标上移的瞬间弹层就被关掉，音量条根本拖不到。
    let volume_popup_rect_id = volume_active_id.with("popup-rect");
    let volume_popup_h_id = volume_active_id.with("popup-height");
    let volume_leave_id = volume_active_id.with("leave-armed");
    let mut volume_active = child.data(|data| data.get_temp(volume_active_id).unwrap_or(false));
    if volume_response.hovered() {
        volume_active = true;
    }
    if volume_active && volume_rect != Rect::NOTHING {
        // 首帧按估算高度把弹层底边贴到按钮上沿；之后用上一帧实际的 Area 高度精确贴合。
        let popup_h = child
            .data(|data| data.get_temp(volume_popup_h_id))
            .unwrap_or(VOLUME_POPUP_H);
        let popup_rect = volume_popup_rect(volume_rect, Vec2::new(VOLUME_POPUP_W, popup_h), rect);
        let popup = egui::Area::new(volume_active_id.with("popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(popup_rect.min)
            .show(child.ctx(), |ui| {
                egui::Frame::new()
                    .fill(theme::glass_surface())
                    .corner_radius(16)
                    .stroke(egui::Stroke::new(1.0, overlay_ring()))
                    .inner_margin(8.0)
                    .shadow(theme::glass_shadow())
                    .show(ui, |ui| {
                        ui.set_width(VOLUME_POPUP_W - 16.0);
                        let (response, slider_rect) = overlay_slider(
                            ui,
                            116.0,
                            20.0,
                            state.volume,
                            0.0,
                            theme::brand(),
                            5.0,
                            true,
                        );
                        if response.dragged() || response.clicked() {
                            if let Some(pos) = response.interact_pointer_pos() {
                                state.set_volume(
                                    ((pos.x - slider_rect.left()) / slider_rect.width().max(1.0))
                                        .clamp(0.0, 1.0),
                                );
                            }
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "{}%",
                                (state.volume * 100.0).round() as i32
                            ))
                            .size(11.0)
                            .color(theme::text_muted()),
                        );
                        response
                    })
                    .inner
            });
        // 真实弹层 rect：关闭判定必须用它，不能只看 hovered()（圆点/边缘悬停不可靠）。
        let popup_rect = popup.response.rect;
        child.data_mut(|data| {
            data.insert_temp(volume_popup_rect_id, popup_rect);
            data.insert_temp(volume_popup_h_id, popup_rect.height().max(1.0));
        });
        let zone = volume_hover_zone(volume_rect, popup_rect);
        let pointer_in_zone = child
            .input(|input| input.pointer.hover_pos())
            .is_some_and(|pos| zone.contains(pos));
        // 拖动音量条 / 任一按键按下期间绝不关闭；松手后指针还在弹层里就继续显示。
        let pointer_down = child.input(|input| input.pointer.any_down());
        let dragging = pointer_down || popup.inner.dragged() || volume_response.dragged();
        if pointer_in_zone || dragging {
            child.data_mut(|data| data.insert_temp(volume_leave_id, false));
        } else {
            // 指针离开「按钮 ∪ 弹层」后再确认一帧才关，避免过渡瞬间误关闭；
            // 主动请求重绘，保证没有后续输入事件时这一帧也会到来。
            let armed: bool = child.data(|data| data.get_temp(volume_leave_id).unwrap_or(false));
            if armed {
                volume_active = false;
            } else {
                child.data_mut(|data| data.insert_temp(volume_leave_id, true));
                child.ctx().request_repaint();
            }
        }
        // 点击其它位置（不含按钮/弹层）直接收起，保持一致。
        if child.input(|input| input.pointer.any_click()) && !pointer_in_zone {
            volume_active = false;
        }
        if !volume_active {
            child.data_mut(|data| {
                data.insert_temp(volume_popup_rect_id, Rect::NOTHING);
                data.insert_temp(volume_leave_id, false);
            });
        }
    }
    child.data_mut(|data| data.insert_temp(volume_active_id, volume_active));
    child.add_space(10.0);
    if let Some(error) = &state.last_error {
        let (error_rect, _) = child.allocate_exact_size(Vec2::new(content_w, 30.0), Sense::hover());
        truncated_text(
            &mut child,
            error_rect.min,
            &error.to_string(),
            11.0,
            theme::error(),
            error_rect.width(),
        );
    }
}

pub fn show_overlay(ui: &mut Ui, state: &mut MusicPlayerState) -> Vec<MusicPlayerEvent> {
    // App 已在帧首 tick；这里只消费 UI 动作产生的事件，避免重复查询后端位置。
    let mut events = state.drain_events();
    let ctx = ui.ctx().clone();
    let screen = ctx.viewport_rect();
    // <640 全宽底部抽屉，640~767 宽 460 居中，>=768 宽 780（md:max-w-[calc(100vw-2rem)]）。
    let drawer = screen.width() < 640.0;
    let two_columns = screen.width() >= 768.0;
    let width = if drawer {
        screen.width()
    } else if two_columns {
        (screen.width() - 32.0).clamp(460.0, 780.0)
    } else {
        460.0
    };
    // md:max-h-[min(600px,90vh)]，面板高度由左栏内容决定（封面 220 + 其下内容 220 + 头部 56）。
    const MD_HEADER_H: f32 = 56.0;
    const MD_LEFT_BELOW_COVER: f32 = 220.0;
    let max_height = (screen.height() * 0.9).min(600.0);
    let height = if two_columns {
        (MD_HEADER_H + 220.0 + MD_LEFT_BELOW_COVER).min(max_height)
    } else {
        max_height.clamp(360.0, 600.0)
    };
    let close_id = egui::Id::unique("music-player-overlay-close");
    let mut close = false;

    let mut shortcut_used = false;
    if !state.track_menu_open() {
        ui.input_mut(|input| {
            if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                close = true;
                shortcut_used = true;
            }
            if input.consume_key(egui::Modifiers::NONE, egui::Key::Space) {
                state.toggle_play();
                shortcut_used = true;
            }
            if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) {
                state.prev();
                shortcut_used = true;
            }
            if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight) {
                state.next();
                shortcut_used = true;
            }
            if input.consume_key(egui::Modifiers::NONE, egui::Key::M) {
                state.toggle_mute();
                shortcut_used = true;
            }
            if input.consume_key(egui::Modifiers::NONE, egui::Key::R) {
                state.cycle_repeat();
                shortcut_used = true;
            }
        });
    }
    if shortcut_used {
        ctx.request_repaint();
    }

    let corners = if drawer {
        egui::CornerRadius {
            nw: 24,
            ne: 24,
            sw: 0,
            se: 0,
        }
    } else {
        egui::CornerRadius::same(24)
    };
    // 遮罩 bg-black/40 + 玻璃面板
    // bg-white/85 dark:bg-gray-900/85 + backdrop-blur-2xl + rounded-3xl
    // + shadow-[0_24px_64px_-16px_rgba(15,23,42,0.45)] + ring-1。
    let mut modal = egui::Modal::new(close_id)
        .backdrop_color(Color32::from_black_alpha(102))
        .frame(
            egui::Frame::new()
                .fill(overlay_panel_fill())
                .stroke(egui::Stroke::new(1.0, overlay_ring()))
                .corner_radius(corners)
                .inner_margin(0)
                .shadow(overlay_shadow()),
        );
    if drawer {
        modal.area = modal.area.anchor(egui::Align2::CENTER_BOTTOM, Vec2::ZERO);
    }
    let response = modal.show(&ctx, |ui| {
        ui.set_width(width);
        ui.set_height(height);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let panel = ui.max_rect();
        // 移动端拖拽手柄：单栏由 overlay_narrow 在展开层绘制（收起后不保留），这里只留高度。
        let handle_h = if drawer { 14.0 } else { 0.0 };
        // 头部 pl-5 pr-3 pt-4 pb-1 md:pb-2：13 号标题 + 32 圆钮。
        // 单栏由 overlay_narrow 自己绘制（展开态头部 / 收起态紧凑条二选一）。
        let header_h = handle_h + 16.0 + 32.0 + if two_columns { 8.0 } else { 4.0 };
        let body_rect = Rect::from_min_max(
            Pos2::new(panel.left(), panel.top() + header_h),
            Pos2::new(panel.right(), panel.bottom()),
        );
        if two_columns {
            crate::ui::components::widgets::text(
                ui,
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
                ui,
                close_rect,
                ui.scope_id().with("music-overlay-close"),
                icons::Icon::Close,
                false,
                16.0,
                theme::text_faint(),
            )
            .clicked()
            {
                close = true;
            }
            // md：左栏 360 固定、右栏 flex-1，中间 md:border-l。
            let left_width = 360.0;
            let left_rect =
                Rect::from_min_size(body_rect.min, Vec2::new(left_width, body_rect.height()));
            let cover_size =
                (body_rect.height() - 219.0 - overlay_status_height(state)).clamp(88.0, 220.0);
            overlay_left(ui, state, left_rect, cover_size, true, 28.0);
            let right_rect = Rect::from_min_max(
                Pos2::new(body_rect.left() + left_width, body_rect.top()),
                body_rect.max,
            );
            ui.painter().line_segment(
                [
                    Pos2::new(right_rect.left(), right_rect.top()),
                    Pos2::new(right_rect.left(), right_rect.bottom()),
                ],
                egui::Stroke::new(
                    1.0,
                    with_alpha(theme::divider(), if theme::is_dark() { 0.30 } else { 0.50 }),
                ),
            );
            overlay_playlist(ui, state, right_rect);
        } else {
            // 单栏（窄窗 / Android 抽屉）：原播放器与列表在同一个 ScrollArea 中连续滚动，
            // 原播放器整块滚出顶部后才覆盖显示紧凑条（见 overlay_narrow.rs）。
            let outcome =
                super::overlay_narrow::show_narrow_player(ui, state, panel, handle_h, header_h);
            if outcome.close {
                close = true;
            }
        }
        close
    });
    if response.backdrop_response.clicked() || response.inner {
        // 遮罩/X/Esc 只收起面板，队列与音频继续。
        state.close_overlay();
    }
    if let Some(action) = state.show_track_menu(&ctx) {
        events.push(MusicPlayerEvent::ContextAction(action));
    }
    if state.wants_animation() {
        ctx.request_repaint();
    }
    events.extend(state.drain_events());
    events
}
