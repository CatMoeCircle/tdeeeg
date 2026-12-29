//! 浮动播放控制条：进度/音量滑条、播放控制、倍速与画质菜单、时间与尺寸文案。

use super::state::{Action, View, ViewerState, SPEED_OPTIONS};
use crate::ui::components::icons;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

/// 控制条末端按钮（经典 / 沉浸两套样式共用）：桌面是「全屏 / 退出全屏」，Android 是
/// 「旋转屏幕」（图标 RotateCw，点击发 `Action::Rotate`）。返回图标与该次点击对应的动作；
/// `Rotate` 不改 `state.fullscreen`，桌面保持原有全屏语义。
pub(super) fn end_button(android: bool, fullscreen: bool) -> (icons::Icon, Action) {
    if android {
        (icons::Icon::RotateCw, Action::Rotate)
    } else if fullscreen {
        (icons::Icon::Minimize2, Action::Fullscreen(false))
    } else {
        (icons::Icon::Maximize2, Action::Fullscreen(true))
    }
}

/// 应用末端按钮动作：全屏动作先同步本地 `fullscreen`（不等 App 回写），旋转只发动作。
pub(super) fn apply_end_button_action(
    state: &mut ViewerState,
    action: Action,
    actions: &mut Vec<Action>,
) {
    if let Action::Fullscreen(fullscreen) = action {
        state.fullscreen = fullscreen;
    }
    actions.push(action);
}

pub(super) fn draw_controls(
    ui: &mut Ui,
    screen: Rect,
    view: &View,
    state: &mut ViewerState,
    actions: &mut Vec<Action>,
) {
    let width = (screen.width() * 0.92).min(400.0).max(240.0);
    // 视频消息内容已移到顶部信息卡，底部控制条不再为说明卡预留高度。
    let card = Rect::from_min_size(
        egui::pos2(
            screen.center().x - width * 0.5,
            screen.bottom() - 16.0 - 80.0,
        ),
        Vec2::new(width, 80.0),
    );
    ui.painter()
        .rect_filled(card, CornerRadius::same(16), Color32::from_black_alpha(160));
    ui.painter().rect_stroke(
        card,
        CornerRadius::same(16),
        Stroke::new(1.0, Color32::from_white_alpha(28)),
        StrokeKind::Inside,
    );

    let row1 = Rect::from_min_max(
        card.min + Vec2::new(16.0, 10.0),
        card.max - Vec2::new(16.0, 34.0),
    );
    let side_w = ((row1.width() - 36.0 - 16.0) * 0.5).max(80.0);
    let left = Rect::from_min_size(row1.min, Vec2::new(side_w, row1.height()));
    let right = Rect::from_min_max(
        row1.right_top() - Vec2::new(side_w, 0.0),
        row1.right_bottom(),
    );
    let center = Rect::from_center_size(row1.center(), Vec2::splat(36.0));
    let control_y = row1.center().y - 14.0;

    let mute = Rect::from_min_size(egui::pos2(left.left(), control_y), Vec2::splat(28.0));
    if icon_button(
        ui,
        mute,
        if view.volume <= 0.001 {
            icons::Icon::VolumeX
        } else {
            icons::Icon::Volume2
        },
    )
    .clicked()
    {
        state.touch();
        actions.push(Action::Mute);
    }
    let volume = Rect::from_center_size(
        egui::pos2(mute.right() + 8.0 + 48.0, row1.center().y),
        Vec2::new(96.0, 12.0),
    );
    let volume_response = slider(ui, volume, view.volume.clamp(0.0, 1.0), &[], Color32::WHITE);
    if volume_response.dragged() || volume_response.clicked() {
        if let Some(pos) = volume_response.interact_pointer_pos() {
            state.touch();
            actions.push(Action::Volume(
                ((pos.x - volume.left()) / volume.width().max(1.0)).clamp(0.0, 1.0),
            ));
        }
    }

    if circle_button(
        ui,
        center,
        if view.playing {
            icons::Icon::Pause
        } else {
            icons::Icon::Play
        },
        Color32::from_white_alpha(35),
    )
    .clicked()
    {
        state.touch();
        actions.push(Action::Toggle);
    }

    let fullscreen = Rect::from_min_size(
        egui::pos2(right.right() - 28.0, control_y),
        Vec2::splat(28.0),
    );
    let (end_icon, end_action) = end_button(view.android, state.fullscreen);
    if icon_button(ui, fullscreen, end_icon).clicked() {
        state.touch();
        apply_end_button_action(state, end_action, actions);
    }
    // 画质：在存在 alternative 档位时是按钮（弹菜单），只有一档时只展示标签。
    let active_quality = view
        .qualities
        .iter()
        .find(|quality| quality.id == view.quality_id)
        .or_else(|| view.qualities.first());
    // 语义：没有 alternative 档位时唯一的主文件就是原档，标签固定「原画」
    // 不再回退成分辨率（那会让 1080p 原档看起来像一档被压缩的画质）。
    let quality_text = active_quality
        .map(|quality| quality.label.clone())
        .unwrap_or_else(|| crate::i18n::tr("QualityOriginal", "QualityOriginal").to_owned());
    let can_switch_quality = view.qualities.len() > 1;
    let quality_text_width = ui
        .painter()
        .layout_no_wrap(
            quality_text.clone(),
            FontId::proportional(13.0),
            Color32::WHITE,
        )
        .size()
        .x;
    let quality_width = (quality_text_width + 18.0).clamp(36.0, 104.0);
    let quality = Rect::from_min_size(
        egui::pos2(fullscreen.left() - 4.0 - quality_width, control_y),
        Vec2::new(quality_width, 28.0),
    );
    let speed = Rect::from_min_size(
        egui::pos2(quality.left() - 44.0, control_y),
        Vec2::new(40.0, 28.0),
    );
    let quality_response = ui.interact(
        quality,
        egui::Id::unique("media-viewer-quality"),
        Sense::click(),
    );
    if can_switch_quality && quality_response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(
            quality,
            CornerRadius::same(6),
            Color32::from_white_alpha(18),
        );
    }
    if can_switch_quality && quality_response.clicked() {
        state.touch();
        state.quality_menu = !state.quality_menu;
        state.speed_menu = false;
        if std::env::var_os("TD_TRACE").is_some() {
            eprintln!("[media] quality button menu={}", state.quality_menu);
        }
    }
    ui.painter().text(
        quality.center(),
        Align2::CENTER_CENTER,
        &quality_text,
        FontId::proportional(13.0),
        Color32::from_white_alpha(if can_switch_quality { 225 } else { 190 }),
    );
    let speed_response = button(ui, speed, &format!("{}x", format_rate(view.rate)), false);
    if speed_response.clicked() {
        state.touch();
        state.speed_menu = !state.speed_menu;
        state.quality_menu = false;
    }
    // 倍速菜单（经典 / 沉浸两种控制条共用）。
    speed_popup(ui, speed, view, state, actions);

    // 音轨 / 字幕：只有真有多轨时才出现（和沉浸式控制条共用同一套按钮与弹窗）。
    let mut tracks_left = speed.left() - 6.0;
    if view.shows_subtitle_tracks() {
        let subtitle =
            Rect::from_min_size(egui::pos2(tracks_left - 28.0, control_y), Vec2::splat(28.0));
        let response = super::immersive::track_button(
            ui,
            subtitle,
            icons::Icon::Captions,
            view.subtitle_tracks as i32,
            state.subtitle_menu,
        );
        if response.clicked() {
            state.touch();
            let open = !state.subtitle_menu;
            state.close_menus();
            state.subtitle_menu = open;
        }
        if state.subtitle_menu {
            let mut items: Vec<(i32, String)> =
                vec![(-1, crate::i18n::tr_owned("own.overlays.turn_off_subtitles"))];
            items.extend((0..view.subtitle_tracks).map(|index| {
                let label = view
                    .subtitle_labels
                    .get(index)
                    .cloned()
                    .filter(|label| !label.is_empty())
                    .unwrap_or_else(|| {
                        crate::i18n::tr_owned("own.overlays.subtitles").replacen(
                            "{}",
                            &(index + 1).to_string(),
                            1,
                        )
                    });
                (index as i32, label)
            }));
            if let Some(index) =
                super::immersive::popup_list(ui, subtitle, &items, view.subtitle_index)
            {
                state.touch();
                state.subtitle_menu = false;
                actions.push(Action::SubtitleTrack(index));
            }
        }
        tracks_left -= 32.0;
    }
    if view.shows_audio_tracks() {
        let audio =
            Rect::from_min_size(egui::pos2(tracks_left - 28.0, control_y), Vec2::splat(28.0));
        let response = super::immersive::track_button(
            ui,
            audio,
            icons::Icon::Headphones,
            view.audio_tracks as i32,
            state.audio_menu,
        );
        if response.clicked() {
            state.touch();
            let open = !state.audio_menu;
            state.close_menus();
            state.audio_menu = open;
        }
        if state.audio_menu {
            let items: Vec<(i32, String)> = (0..view.audio_tracks)
                .map(|index| {
                    (
                        index as i32,
                        view.audio_labels
                            .get(index)
                            .cloned()
                            .filter(|label| !label.is_empty())
                            .unwrap_or_else(|| {
                                crate::i18n::tr_owned("own.overlays.audio_track").replacen(
                                    "{}",
                                    &(index + 1).to_string(),
                                    1,
                                )
                            }),
                    )
                })
                .collect();
            if let Some(index) = super::immersive::popup_list(ui, audio, &items, view.audio_index) {
                state.touch();
                state.audio_menu = false;
                actions.push(Action::AudioTrack(index));
            }
        }
    }

    // 画质菜单（经典 / 沉浸两种控制条共用）。
    quality_popup(ui, quality, view, state, actions);

    let row2 = Rect::from_min_max(
        card.min + Vec2::new(16.0, 50.0),
        card.max - Vec2::new(16.0, 10.0),
    );
    let current = Rect::from_min_size(row2.min, Vec2::new(40.0, row2.height()));
    let duration = Rect::from_min_size(
        row2.right_top() - Vec2::new(40.0, 0.0),
        Vec2::new(40.0, row2.height()),
    );
    let progress = Rect::from_min_max(
        current.right_top() + Vec2::new(12.0, 0.0),
        duration.left_bottom() - Vec2::new(12.0, 0.0),
    );
    // 先处理进度条（拖动只预览，松手才跳转），同一帧里时间标签就能显示预览落点。
    let shown = timeline(ui, progress, view, state, actions);
    ui.painter().text(
        current.center(),
        Align2::CENTER_CENTER,
        &time_text(shown),
        FontId::monospace(12.0),
        Color32::from_white_alpha(190),
    );
    ui.painter().text(
        duration.center(),
        Align2::CENTER_CENTER,
        &time_text(view.duration_ms),
        FontId::monospace(12.0),
        Color32::from_white_alpha(190),
    );
}

/// 进度条交互（经典 / 沉浸两种控制条共用），返回这一帧当前时间标签应显示的位置（毫秒）。
///
/// 拖动期间只更新 `ViewerState::scrub_ratio` 做画面预览（滑块与时间跟手），
/// 不向后端下发任何跳转；松手（含单击）才把最终比例作为唯一一次 `Action::Seek`
/// 发出，由播放器停住等目标帧出来后再续播。
pub(super) fn timeline(
    ui: &mut Ui,
    rect: Rect,
    view: &View,
    state: &mut ViewerState,
    actions: &mut Vec<Action>,
) -> i64 {
    let ratio = state.timeline_ratio(view.position_ms, view.duration_ms);
    // 这一帧滑块画在哪，时间标签就显示哪一刻的位置（同一帧里两者保持一致）。
    let shown_on_screen = state.display_position_ms(view.position_ms, view.duration_ms);
    let response = slider(ui, rect, ratio, &view.buffered, Color32::WHITE);
    state.scrubbing = response.dragged()
        || (response.contains_pointer() && ui.input(|input| input.pointer.any_down()));
    let pointer_ratio = response
        .interact_pointer_pos()
        .map(|pos| ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0));
    if response.drag_started() {
        state.begin_scrub(pointer_ratio.unwrap_or(ratio));
    }
    if response.dragged() {
        if let Some(ratio) = pointer_ratio {
            state.touch();
            state.update_scrub(ratio);
        }
    }
    let mut released_ratio = None;
    if response.drag_stopped() {
        // 松手这一帧也可能同时带着最后一次指针移动：先同步落点再结算。
        if let Some(ratio) = pointer_ratio {
            state.update_scrub(ratio);
        }
        if let Some(ratio) = state.finish_scrub() {
            state.touch();
            released_ratio = Some(ratio);
            if view.duration_ms > 0 {
                actions.push(Action::Seek(ratio));
            }
        }
    }
    // 松手帧预览态已清空，但这一帧的时间标签仍要停在落点上（下一帧起跟后端回传的真实位置）。
    match released_ratio {
        Some(ratio) if view.duration_ms > 0 => {
            (view.duration_ms as f64 * ratio as f64).round() as i64
        }
        _ => shown_on_screen,
    }
}

pub(super) fn slider(
    ui: &mut Ui,
    rect: Rect,
    ratio: f32,
    buffered: &[(f32, f32)],
    color: Color32,
) -> egui::Response {
    let response = ui.interact(
        rect,
        egui::Id::unique((
            "media-viewer-slider",
            rect.min.x.to_bits(),
            rect.min.y.to_bits(),
            rect.width().to_bits(),
        )),
        Sense::drag(),
    );
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), 6.0));
    ui.painter()
        .rect_filled(track, CornerRadius::same(3), Color32::from_white_alpha(45));
    let ratio = ratio.clamp(0.0, 1.0);
    // 灰色缓存段：只画播放位置之后的已下载区间（已播放部分由白色进度覆盖）。
    let played_x = track.left() + track.width() * ratio;
    for (start, end) in buffered {
        let start = start.clamp(0.0, 1.0);
        let end = end.clamp(0.0, 1.0);
        let start_x = (track.left() + track.width() * start).max(played_x);
        let end_x = track.left() + track.width() * end;
        if end_x - start_x <= 0.5 {
            continue;
        }
        ui.painter().rect_filled(
            Rect::from_min_max(
                egui::pos2(start_x, track.top()),
                egui::pos2(end_x, track.bottom()),
            ),
            CornerRadius::same(3),
            Color32::from_white_alpha(95),
        );
    }
    if ratio > 0.0 {
        ui.painter().rect_filled(
            Rect::from_min_size(track.min, Vec2::new(track.width() * ratio, track.height())),
            CornerRadius::same(3),
            color,
        );
    }
    let knob = Rect::from_center_size(
        egui::pos2(track.left() + track.width() * ratio, track.center().y),
        Vec2::splat(12.0),
    );
    ui.painter().circle_filled(knob.center(), 6.0, color);
    response
}

pub(super) fn button(ui: &mut Ui, rect: Rect, text: &str, selected: bool) -> egui::Response {
    let fill = if selected {
        Color32::from_white_alpha(38)
    } else {
        Color32::from_white_alpha(20)
    };
    let id = egui::Id::unique((
        "media-viewer-button",
        text,
        rect.min.x.to_bits(),
        rect.min.y.to_bits(),
        rect.width().to_bits(),
    ));
    let response = ui.interact(rect, id, Sense::click());
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(12.0),
        Color32::WHITE,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// 直接画在查看器舞台底色上的按钮（错误态的「重试」）。
///
/// 舞台底色跟着主题走，不能再用 [`button`] 的白 alpha 胶囊 + 白字：浅色主题下白胶囊
/// 和白字会一起消失。载体是主题底色，所以底色取次级按钮底、文字取正文色。
pub(super) fn stage_button(ui: &mut Ui, rect: Rect, text: &str) -> egui::Response {
    let response = ui.interact(
        rect,
        egui::Id::unique((
            "media-viewer-stage-button",
            text,
            rect.min.x.to_bits(),
            rect.min.y.to_bits(),
            rect.width().to_bits(),
        )),
        Sense::click(),
    );
    let fill = if response.hovered() {
        crate::theme::secondary_button_hover()
    } else {
        crate::theme::secondary_button_bg()
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(12.0),
        crate::theme::text_primary(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

pub(super) fn icon_button(ui: &mut Ui, rect: Rect, icon: icons::Icon) -> egui::Response {
    icon_button_sized(ui, rect, icon, 18.0)
}

fn icon_button_sized(ui: &mut Ui, rect: Rect, icon: icons::Icon, side: f32) -> egui::Response {
    let response = ui.interact(
        rect,
        egui::Id::unique((
            "media-viewer-icon",
            icon as usize,
            rect.min.x.to_bits(),
            rect.min.y.to_bits(),
        )),
        Sense::click(),
    );
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(side)),
        Color32::from_white_alpha(225),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

pub(super) fn circle_button(
    ui: &mut Ui,
    rect: Rect,
    icon: icons::Icon,
    fill: Color32,
) -> egui::Response {
    circle_button_sized(ui, rect, icon, fill, 20.0)
}

pub(super) fn circle_button_sized(
    ui: &mut Ui,
    rect: Rect,
    icon: icons::Icon,
    fill: Color32,
    side: f32,
) -> egui::Response {
    ui.painter()
        .circle_filled(rect.center(), rect.width() * 0.5, fill);
    icon_button_sized(ui, rect, icon, side)
}

pub(super) fn format_rate(rate: f64) -> String {
    if (rate - rate.round()).abs() < 0.001 {
        format!("{}", rate.round() as i64)
    } else {
        format!("{rate:?}")
    }
}

/// 画质菜单里的文件大小（formatSize 语义：KB/MB/GB，一位小数）。
pub(super) fn file_size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// 画质弹出菜单（经典 / 沉浸控制条共用）。
///
/// bottom-full right-0 / bg-black/85 / rounded-xl / min-w-40，每档两行
/// （分辨率 + 解码器胶囊 + 勾选；下方文件大小）。只有一档时调用方不会打开它。
pub(super) fn quality_popup(
    ui: &mut Ui,
    anchor: Rect,
    view: &View,
    state: &mut ViewerState,
    actions: &mut Vec<Action>,
) {
    if !state.quality_menu || view.qualities.len() <= 1 {
        return;
    }
    let item_height = 40.0;
    let menu_width = 168.0;
    let menu_height = view.qualities.len() as f32 * item_height + 12.0;
    let menu = Rect::from_min_size(
        egui::pos2(
            anchor.center().x - menu_width / 2.0,
            anchor.top() - menu_height - 8.0,
        ),
        Vec2::new(menu_width, menu_height),
    );
    ui.painter()
        .rect_filled(menu, CornerRadius::same(12), Color32::from_black_alpha(217));
    for (index, item) in view.qualities.iter().enumerate() {
        let row = Rect::from_min_size(
            menu.min + Vec2::new(4.0, 6.0 + index as f32 * item_height),
            Vec2::new(menu_width - 8.0, item_height - 2.0),
        );
        let selected = item.id == view.quality_id;
        let response = ui.interact(
            row,
            egui::Id::unique(("media-viewer-quality-item", item.id)),
            Sense::click(),
        );
        if selected || response.hovered() {
            ui.painter().rect_filled(
                row,
                CornerRadius::same(8),
                Color32::from_white_alpha(if selected { 38 } else { 18 }),
            );
        }
        let label_color = if selected {
            Color32::WHITE
        } else {
            Color32::from_white_alpha(200)
        };
        let label = ui.painter().layout_no_wrap(
            item.label.clone(),
            FontId::proportional(13.0),
            label_color,
        );
        let codec = (!item.codec.is_empty()).then(|| {
            ui.painter().layout_no_wrap(
                item.codec.clone(),
                FontId::proportional(9.5),
                Color32::from_white_alpha(220),
            )
        });
        let codec_width = codec.as_ref().map_or(0.0, |galley| galley.size().x + 10.0);
        let gap = 6.0;
        let total = label.size().x
            + codec.as_ref().map_or(0.0, |_| gap + codec_width)
            + if selected { gap + 12.0 } else { 0.0 };
        let mut cursor = row.center().x - total * 0.5;
        let text_y = row.top() + 7.0;
        let label_width = label.size().x;
        ui.painter()
            .galley(egui::pos2(cursor, text_y), label, label_color);
        cursor += label_width;
        if let Some(codec) = codec {
            cursor += gap;
            let pill = Rect::from_min_size(
                egui::pos2(cursor, text_y + 1.0),
                Vec2::new(codec_width, 12.0),
            );
            ui.painter()
                .rect_filled(pill, CornerRadius::same(6), Color32::from_white_alpha(38));
            ui.painter().galley(
                egui::pos2(pill.left() + 5.0, pill.center().y - codec.size().y * 0.5),
                codec,
                Color32::from_white_alpha(225),
            );
            cursor += codec_width;
        }
        if selected {
            cursor += gap;
            icons::paint(
                ui,
                icons::Icon::Check,
                Rect::from_center_size(egui::pos2(cursor + 6.0, text_y + 6.5), Vec2::splat(11.0)),
                Color32::WHITE,
            );
        }
        if item.size > 0 {
            ui.painter().text(
                egui::pos2(row.center().x, row.top() + 27.0),
                Align2::CENTER_CENTER,
                file_size_text(item.size),
                FontId::proportional(9.5),
                Color32::from_white_alpha(140),
            );
        }
        if response.clicked() {
            state.touch();
            state.quality_menu = false;
            if std::env::var_os("TD_TRACE").is_some() {
                eprintln!("[media] quality row clicked id={}", item.id);
            }
            actions.push(Action::Quality(item.id));
        }
    }
}

/// 倍速按钮（沉浸样式）：文字 + hover 底色，与画质标签同一套观感。
///
/// 高 28、左右 8 内边距、白 80% 字、hover 白 10% 底：
/// 常态只显示当前倍率、不铺底色，鼠标移上去才给一层浅色。
pub(super) fn speed_button(
    ui: &mut Ui,
    rect: Rect,
    rate: f64,
    id_salt: &'static str,
) -> egui::Response {
    let response = ui.interact(
        rect,
        egui::Id::unique(("media-viewer-speed", id_salt)),
        Sense::click(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), Color32::from_white_alpha(18));
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        format!("{}x", format_rate(rate)),
        FontId::proportional(12.5),
        Color32::from_white_alpha(235),
    );
    response
}

/// 倍速弹出菜单（经典 / 沉浸控制条共用）。
///
/// `bottom-full right-0 bg-black/85 rounded-xl min-w-22`，每档一行
/// （选中的那档 `bg-white/15` + 勾选）。菜单位置由调用方传进来的按钮矩形定，
/// 所以两种控制条只要给出各自倍速按钮的矩形即可。
pub(super) fn speed_popup(
    ui: &mut Ui,
    anchor: Rect,
    view: &View,
    state: &mut ViewerState,
    actions: &mut Vec<Action>,
) {
    if !state.speed_menu {
        return;
    }
    let menu_size = Vec2::new(88.0, SPEED_OPTIONS.len() as f32 * 30.0 + 12.0);
    let menu = Rect::from_min_size(
        egui::pos2(
            anchor.center().x - menu_size.x / 2.0,
            anchor.top() - menu_size.y - 8.0,
        ),
        menu_size,
    );
    ui.painter()
        .rect_filled(menu, CornerRadius::same(12), Color32::from_black_alpha(225));
    for (index, rate) in SPEED_OPTIONS.iter().enumerate() {
        let row = Rect::from_min_size(
            menu.min + Vec2::new(4.0, 6.0 + index as f32 * 30.0),
            Vec2::new(80.0, 28.0),
        );
        let selected = (view.rate - rate).abs() < 0.001;
        if button(ui, row, &format!("{}x", format_rate(*rate)), selected).clicked() {
            state.touch();
            state.speed_menu = false;
            actions.push(Action::Rate(*rate));
        }
    }
}

pub(super) fn time_text(ms: i64) -> String {
    let seconds = (ms.max(0) / 1000) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
