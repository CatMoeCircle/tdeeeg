//! 沉浸样式控制条（外观 → 视频播放器样式 → 沉浸）。
//!
//! 贴底整条：左侧 上一首 / 播放 / 下一首 + 时间 + 进度，右侧 音量 + 音轨 / 字幕轨 /
//! 倍速 / 画质 / 全屏（倍速固定在画质左边，音轨与字幕轨默认
//! 不占位，只有文件里真的存在多余轨道
//! （例如部分 MKV）时才出现；画质按钮把概念图里的「列表」换成画质切换。

use super::state::{Action, View, ViewerState};
use super::toolbar::{
    apply_end_button_action, end_button, format_rate, icon_button, quality_popup, slider,
    speed_button, speed_popup, time_text, timeline,
};
use crate::ui::components::icons;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

/// 控制条高度（概念图里是 56pt 的整条）。
const BAR_HEIGHT: f32 = 56.0;
/// 控制条距屏幕左右 / 底边的距离。
const BAR_MARGIN: f32 = 16.0;

pub(super) fn draw_immersive_controls(
    ui: &mut Ui,
    screen: Rect,
    view: &View,
    state: &mut ViewerState,
    actions: &mut Vec<Action>,
) {
    let bar = Rect::from_min_max(
        egui::pos2(
            screen.left() + BAR_MARGIN,
            screen.bottom() - BAR_MARGIN - BAR_HEIGHT,
        ),
        egui::pos2(screen.right() - BAR_MARGIN, screen.bottom() - BAR_MARGIN),
    );
    ui.painter()
        .rect_filled(bar, CornerRadius::same(14), Color32::from_black_alpha(170));
    ui.painter().rect_stroke(
        bar,
        CornerRadius::same(14),
        Stroke::new(1.0, Color32::from_white_alpha(26)),
        StrokeKind::Inside,
    );

    let inner = bar.shrink2(Vec2::new(14.0, 0.0));
    let cy = bar.center().y;

    // ── 右侧按钮：从右往左 全屏 / 画质 / 倍速 / 字幕 / 音轨 ──────
    let active_quality = view
        .qualities
        .iter()
        .find(|quality| quality.id == view.quality_id)
        .or_else(|| view.qualities.first());
    // 只有一档时按 语义固定写「原画」，不拿分辨率冒充画质档位。
    let quality_text = active_quality
        .map(|quality| quality.label.clone())
        .unwrap_or_else(|| crate::i18n::tr("QualityOriginal", "QualityOriginal"));
    let can_switch_quality = view.qualities.len() > 1;
    let quality_text_width = ui
        .painter()
        .layout_no_wrap(
            quality_text.clone(),
            FontId::proportional(12.5),
            Color32::WHITE,
        )
        .size()
        .x;
    let quality_width = (quality_text_width + 20.0).clamp(42.0, 100.0);
    // 倍速：固定在画质左边（右侧顺序是 speed → quality → fullscreen）。
    let speed_text_width = ui
        .painter()
        .layout_no_wrap(
            format!("{}x", format_rate(view.rate)),
            FontId::proportional(12.5),
            Color32::WHITE,
        )
        .size()
        .x;
    let speed_width = (speed_text_width + 16.0).clamp(36.0, 64.0);
    let side = layout_right_side(
        inner,
        cy,
        quality_width,
        speed_width,
        view.shows_subtitle_tracks(),
        view.shows_audio_tracks(),
    );
    let fullscreen = side.fullscreen;
    let quality = side.quality;
    let speed = side.speed;
    let subtitle = side.subtitle;
    let audio = side.audio;
    let mute = side.mute;
    let volume_slider = side.volume_slider;
    let duration = side.duration;

    // ── 左侧：上一首 / 播放 / 下一首 / 时间 / 进度 ───────────────
    let mut left = inner.left();
    let previous = Rect::from_center_size(egui::pos2(left + 14.0, cy), Vec2::splat(28.0));
    left += 32.0;
    let play = Rect::from_center_size(egui::pos2(left + 18.0, cy), Vec2::splat(36.0));
    left += 40.0;
    let next = Rect::from_center_size(egui::pos2(left + 14.0, cy), Vec2::splat(28.0));
    left += 32.0;
    let current = Rect::from_center_size(egui::pos2(left + 24.0, cy), Vec2::new(48.0, 16.0));
    left += 52.0;
    let progress_right = (side.progress_right - 8.0).max(left + 48.0);
    let progress = Rect::from_min_max(
        egui::pos2(left, cy - 6.0),
        egui::pos2(progress_right, cy + 6.0),
    );

    // ── 播放控制 ────────────────────────────────────────────────
    if icon_button(ui, previous, icons::Icon::SkipBack).clicked() {
        state.touch();
        actions.push(Action::Previous);
    }
    if icon_button(
        ui,
        play,
        if view.playing {
            icons::Icon::Pause
        } else {
            icons::Icon::Play
        },
    )
    .clicked()
    {
        state.touch();
        actions.push(Action::Toggle);
    }
    if icon_button(ui, next, icons::Icon::SkipForward).clicked() {
        state.touch();
        actions.push(Action::Next);
    }
    // 进度条：拖动只预览，松手才跳转（见 toolbar::timeline）。
    let shown = timeline(ui, progress, view, state, actions);
    ui.painter().text(
        current.center(),
        Align2::CENTER_CENTER,
        time_text(shown),
        FontId::monospace(11.5),
        Color32::from_white_alpha(200),
    );
    ui.painter().text(
        duration.center(),
        Align2::CENTER_CENTER,
        time_text(view.duration_ms),
        FontId::monospace(11.5),
        Color32::from_white_alpha(200),
    );

    // ── 音量 ────────────────────────────────────────────────────
    let muted = view.volume <= 0.001;
    if icon_button(
        ui,
        mute,
        if muted {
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
    let volume_response = slider(
        ui,
        volume_slider,
        view.volume.clamp(0.0, 1.0),
        &[],
        Color32::WHITE,
    );
    if volume_response.dragged() || volume_response.clicked() {
        if let Some(pos) = volume_response.interact_pointer_pos() {
            state.touch();
            actions.push(Action::Volume(
                ((pos.x - volume_slider.left()) / volume_slider.width().max(1.0)).clamp(0.0, 1.0),
            ));
        }
    }

    // ── 画质 / 音轨 / 字幕 / 缩放 ────────────────────────────────
    if can_switch_quality {
        let quality_response = ui.interact(
            quality,
            egui::Id::unique("media-viewer-immersive-quality"),
            Sense::click(),
        );
        if quality_response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            ui.painter().rect_filled(
                quality,
                CornerRadius::same(6),
                Color32::from_white_alpha(18),
            );
        }
        if quality_response.clicked() {
            state.touch();
            let open = !state.quality_menu;
            state.close_menus();
            state.quality_menu = open;
        }
    }
    ui.painter().text(
        quality.center(),
        Align2::CENTER_CENTER,
        &quality_text,
        FontId::proportional(12.5),
        Color32::from_white_alpha(if can_switch_quality { 235 } else { 190 }),
    );
    if can_switch_quality && state.quality_menu {
        quality_popup(ui, quality, view, state, actions);
    }

    // ── 倍速（画质左边）──────────────────────────────────────────
    if speed_button(ui, speed, view.rate, "immersive").clicked() {
        state.touch();
        let open = !state.speed_menu;
        state.close_menus();
        state.speed_menu = open;
    }
    speed_popup(ui, speed, view, state, actions);
    // 最右边：桌面是全屏 / 退出全屏，Android 是旋转屏幕。
    let (end_icon, end_action) = end_button(view.android, state.fullscreen);
    if icon_button(ui, fullscreen, end_icon).clicked() {
        state.touch();
        apply_end_button_action(state, end_action, actions);
    }

    if let Some(audio) = audio {
        let active = state.audio_menu;
        let response = track_button(
            ui,
            audio,
            icons::Icon::Headphones,
            view.audio_tracks as i32,
            active,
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
            if let Some(index) = popup_list(ui, audio, &items, view.audio_index) {
                state.touch();
                state.audio_menu = false;
                actions.push(Action::AudioTrack(index));
            }
        }
    }
    if let Some(subtitle) = subtitle {
        let active = state.subtitle_menu;
        let response = track_button(
            ui,
            subtitle,
            icons::Icon::Captions,
            view.subtitle_tracks as i32,
            active,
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
            if let Some(index) = popup_list(ui, subtitle, &items, view.subtitle_index) {
                state.touch();
                state.subtitle_menu = false;
                actions.push(Action::SubtitleTrack(index));
            }
        }
    }

    // 缩放百分比：滚轮缩放后贴在控制条右上方，亮画面上也读得清。
    if state.zoom > 1.0 + f32::EPSILON {
        let galley = ui.painter().layout_no_wrap(
            format!("{}%", (state.zoom * 100.0).round() as i32),
            FontId::monospace(10.5),
            Color32::WHITE,
        );
        let center = egui::pos2(
            bar.right() - 14.0 - galley.size().x * 0.5,
            bar.top() - 10.0 - galley.size().y * 0.5,
        );
        let pill = Rect::from_center_size(center, galley.size() + Vec2::new(12.0, 6.0));
        ui.painter()
            .rect_filled(pill, 6.0, Color32::from_black_alpha(185));
        ui.painter().galley(
            egui::pos2(
                pill.center().x - galley.size().x * 0.5,
                pill.center().y - galley.size().y * 0.5,
            ),
            galley,
            Color32::WHITE,
        );
    }
}

/// 音轨 / 字幕轨按钮：图标 + 右上角数量角标；菜单展开时给底色。
pub(super) fn track_button(
    ui: &mut Ui,
    rect: Rect,
    icon: icons::Icon,
    count: i32,
    active: bool,
) -> egui::Response {
    let response = ui.interact(
        rect,
        egui::Id::unique((
            "media-viewer-immersive-track",
            icon as usize,
            rect.min.x.to_bits(),
        )),
        Sense::click(),
    );
    if active || response.hovered() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(6),
            Color32::from_white_alpha(if active { 32 } else { 18 }),
        );
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
        Color32::from_white_alpha(225),
    );
    if count > 0 {
        let badge = egui::pos2(rect.right() - 5.0, rect.top() + 5.0);
        ui.painter()
            .circle_filled(badge, 6.5, crate::theme::brand());
        ui.painter().text(
            badge,
            Align2::CENTER_CENTER,
            count.min(9).to_string(),
            FontId::proportional(8.5),
            Color32::WHITE,
        );
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// 通用弹出列表（音轨 / 字幕轨），返回被选中的 id。
pub(super) fn popup_list(
    ui: &mut Ui,
    anchor: Rect,
    items: &[(i32, String)],
    selected: i32,
) -> Option<i32> {
    if items.is_empty() {
        return None;
    }
    let item_height = 30.0;
    let width = 148.0;
    let height = items.len() as f32 * item_height + 10.0;
    let menu = Rect::from_min_size(
        egui::pos2(anchor.center().x - width / 2.0, anchor.top() - height - 8.0),
        Vec2::new(width, height),
    );
    ui.painter()
        .rect_filled(menu, CornerRadius::same(12), Color32::from_black_alpha(225));
    ui.painter().rect_stroke(
        menu,
        CornerRadius::same(12),
        Stroke::new(1.0, Color32::from_white_alpha(24)),
        StrokeKind::Inside,
    );
    let mut picked = None;
    for (index, (id, label)) in items.iter().enumerate() {
        let row = Rect::from_min_size(
            menu.min + Vec2::new(4.0, 5.0 + index as f32 * item_height),
            Vec2::new(width - 8.0, item_height - 2.0),
        );
        let response = ui.interact(
            row,
            egui::Id::unique(("media-viewer-immersive-menu", *id)),
            Sense::click(),
        );
        let selected = *id == selected;
        if selected || response.hovered() {
            ui.painter().rect_filled(
                row,
                CornerRadius::same(8),
                Color32::from_white_alpha(if selected { 36 } else { 18 }),
            );
        }
        ui.painter().text(
            egui::pos2(row.left() + 10.0, row.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.0),
            Color32::from_white_alpha(if selected { 255 } else { 200 }),
        );
        if selected {
            icons::paint(
                ui,
                icons::Icon::Check,
                Rect::from_center_size(
                    egui::pos2(row.right() - 12.0, row.center().y),
                    Vec2::splat(12.0),
                ),
                Color32::WHITE,
            );
        }
        if response.clicked() {
            picked = Some(*id);
        }
    }
    picked
}

/// 沉浸式控制条右侧按钮组几何（从右往左）：全屏 / 画质 / 倍速 / 字幕 / 音轨 / 音量 / 静音 / 时长。
///
/// 抽成纯函数是为了把「倍速在画质左边」钉进单测：这里只算几何，不读字体、不碰状态。
pub(super) struct RightSide {
    pub(super) fullscreen: Rect,
    pub(super) quality: Rect,
    /// 倍速按钮：紧跟画质左侧（右侧顺序 speed → quality → fullscreen）。
    pub(super) speed: Rect,
    pub(super) subtitle: Option<Rect>,
    pub(super) audio: Option<Rect>,
    pub(super) volume_slider: Rect,
    pub(super) mute: Rect,
    pub(super) duration: Rect,
    /// 按钮组左边界；进度条右端不越过这里。
    pub(super) progress_right: f32,
}

pub(super) fn layout_right_side(
    inner: Rect,
    cy: f32,
    quality_width: f32,
    speed_width: f32,
    subtitle: bool,
    audio: bool,
) -> RightSide {
    let mut right = inner.right();
    let fullscreen = Rect::from_center_size(egui::pos2(right - 15.0, cy), Vec2::splat(30.0));
    right -= 36.0;
    let quality = Rect::from_min_size(
        egui::pos2(right - quality_width, cy - 14.0),
        Vec2::new(quality_width, 28.0),
    );
    right -= quality_width + 4.0;
    let speed = Rect::from_min_size(
        egui::pos2(right - speed_width, cy - 14.0),
        Vec2::new(speed_width, 28.0),
    );
    right -= speed_width + 4.0;
    let subtitle = subtitle.then(|| {
        let rect = Rect::from_center_size(egui::pos2(right - 15.0, cy), Vec2::splat(30.0));
        right -= 34.0;
        rect
    });
    let audio = audio.then(|| {
        let rect = Rect::from_center_size(egui::pos2(right - 15.0, cy), Vec2::splat(30.0));
        right -= 34.0;
        rect
    });
    right -= 6.0;
    let volume_slider = Rect::from_center_size(egui::pos2(right - 36.0, cy), Vec2::new(72.0, 12.0));
    right -= 78.0;
    let mute = Rect::from_center_size(egui::pos2(right - 12.0, cy), Vec2::splat(24.0));
    right -= 30.0;
    let duration = Rect::from_center_size(egui::pos2(right - 22.0, cy), Vec2::new(44.0, 16.0));
    right -= 50.0;
    RightSide {
        fullscreen,
        quality,
        speed,
        subtitle,
        audio,
        volume_slider,
        mute,
        duration,
        progress_right: right,
    }
}
