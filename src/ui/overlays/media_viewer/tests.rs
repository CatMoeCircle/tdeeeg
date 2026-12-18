//! 查看器单测：等比适配、时间/音量/倍率文案、键盘快捷键、空闲自动隐藏、说明卡几何与缩放平移。

use super::gesture::{clamp_pan_offset, fit_inside, volume_step, zoom_around, zoomed_rect};
use super::immersive::layout_right_side;
use super::paint::{
    show, show_image, CaptionCard, ViewerHeader, CAPTION_MAX_W, HEADER_EXPANDED_MAX_H,
    HEADER_EXPANDED_MAX_W, HEADER_MARGIN_TOP,
};
use super::state::{
    zoom_after_scroll, Action, ImageAction, ImageView, ImageViewerState, View, ViewerState,
    IDLE_TIMEOUT, MAX_ZOOM, MIN_ZOOM,
};
use super::toolbar::{end_button, file_size_text, format_rate, speed_popup, time_text};
use crate::ui::components::icons;
use crate::ui::safe_area_rect_with;
use eframe::egui::{self, Rect, Vec2};
use std::time::{Duration, Instant};

#[test]
fn video_fits_inside_stage_without_stretching() {
    let area = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 450.0));
    let rect = fit_inside(area, (1920, 1080));
    assert!((rect.width() - 800.0).abs() < 0.01);
    assert!((rect.height() - 450.0).abs() < 0.01);
    let portrait = fit_inside(area, (1080, 1920));
    assert!(portrait.width() < portrait.height());
    assert!(portrait.height() <= area.height());
}

#[test]
fn track_buttons_only_show_for_extra_tracks() {
    // 普通视频：一条音轨、没有字幕轨 —— 按钮不占位。
    let mut view = test_view(true);
    view.audio_tracks = 1;
    view.subtitle_tracks = 0;
    assert!(!view.shows_audio_tracks());
    assert!(!view.shows_subtitle_tracks());
    // 多音轨 MKV：音轨按钮出现；带字幕轨时字幕按钮也出现。
    view.audio_tracks = 3;
    view.subtitle_tracks = 2;
    assert!(view.shows_audio_tracks());
    assert!(view.shows_subtitle_tracks());
    // 只有字幕、没有多余音轨：只显示字幕按钮。
    view.audio_tracks = 1;
    assert!(!view.shows_audio_tracks());
    assert!(view.shows_subtitle_tracks());
}

#[test]
fn wheel_zoom_clamps_between_fit_and_max() {
    assert_eq!(zoom_after_scroll(1.0, 0.0), 1.0);
    // 向上滚放大、向下滚缩小，两端都夹住。
    assert!((zoom_after_scroll(1.0, 500.0) - 1.75).abs() < 0.0001);
    assert_eq!(zoom_after_scroll(1.0, -500.0), 1.0);
    assert_eq!(zoom_after_scroll(2.9, 5000.0), 3.0);
    assert_eq!(zoom_after_scroll(1.2, -5000.0), 1.0);
}

#[test]
fn time_labels_cover_minutes_and_hours() {
    assert_eq!(time_text(0), "0:00");
    assert_eq!(time_text(65_000), "1:05");
    assert_eq!(time_text(3_661_000), "61:01");
}

#[test]
fn keyboard_volume_steps_are_clamped() {
    assert_eq!(volume_step(0.0, -0.05), 0.0);
    assert_eq!(volume_step(1.0, 0.05), 1.0);
    assert!((volume_step(0.5, 0.05) - 0.55).abs() < 0.0001);
}

#[test]
fn speed_and_file_size_labels_match_web() {
    assert_eq!(format_rate(1.0), "1");
    assert_eq!(format_rate(1.25), "1.25");
    assert_eq!(file_size_text(0), "0 B");
    assert_eq!(file_size_text(1024), "1.0 KB");
    assert_eq!(file_size_text(8_200_000), "7.8 MB");
}

fn test_view(video: bool) -> View {
    View {
        caption: String::new(),
        video,
        android: false,
        playing: false,
        position_ms: 0,
        duration_ms: 0,
        buffering: 100,
        error: None,
        video_size: None,
        volume: 0.5,
        rate: 1.0,
        gpu: false,
        gpu_frame_ready: false,
        hdr_wgpu: false,
        hdr_frame_ready: false,
        frame: None,
        qualities: Vec::new(),
        quality_id: 0,
        load_percent: None,
        buffered: Vec::new(),
        loading: false,
        index: 0,
        total: 3,
        loading_style: crate::settings::LoadingStyle::Ring2,
        style: crate::settings::appearance::VideoPlayerStyle::Classic,
        audio_tracks: 1,
        subtitle_tracks: 0,
        audio_labels: Vec::new(),
        subtitle_labels: Vec::new(),
        subtitle_text: None,
        subtitle_image: None,
        subtitle_is_ass: false,
        audio_index: 0,
        subtitle_index: -1,
        meta: String::new(),
    }
}

/// 让视频画面交互区（media response）真正注册：Android 直出路径用 video_size 铺满 800x600 舞台。
fn android_video_view() -> View {
    let mut view = test_view(true);
    view.android = true;
    view.gpu = true;
    view.gpu_frame_ready = true;
    view.video_size = Some((800, 600));
    view
}

/// 先把指针悬停到目标点并让查看器稳定（两帧），后续点击不再发 PointerMoved（真实触屏点击）。
fn hover_at(ctx: &egui::Context, view: &View, state: &mut ViewerState, pos: egui::Pos2) {
    for _ in 0..2 {
        let mut input = screen_input();
        input.events.push(egui::Event::PointerMoved(pos));
        let mut output = ctx.run_ui(input, |ui| {
            let _ = show(ui, view, state);
        });
        output.textures_delta.clear();
    }
}

/// 在目标点发一次 press/release 点击，返回这两帧里 `show` 产出的全部动作。
fn press_click(
    ctx: &egui::Context,
    view: &View,
    state: &mut ViewerState,
    pos: egui::Pos2,
) -> Vec<Action> {
    let mut actions = Vec::new();
    for pressed in [true, false] {
        let mut input = screen_input();
        input.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        let mut output = ctx.run_ui(input, |ui| {
            actions.extend(show(ui, view, state));
        });
        output.textures_delta.clear();
    }
    actions
}

/// 真机触摸帧（按下）：winit/egui-winit 合成 Touch Start + PointerMoved + 左键按下。
fn touch_start_events(pos: egui::Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(0),
            phase: egui::TouchPhase::Start,
            pos,
            force: None,
        },
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

/// 真机触摸帧（松手）：Touch End + 左键抬起 + PointerGone。
fn touch_end_events(pos: egui::Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(0),
            phase: egui::TouchPhase::End,
            pos,
            force: None,
        },
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerGone,
    ]
}

/// 用真实触摸序列（按下帧 + 松手帧，各一帧）轻点一次，返回两帧里 `show` 产出的动作。
/// 每帧前刷新 `last_interaction`，避免外部 `TD_MEDIA_UI_HOLD` 或测试耗时触发 3 秒自动隐藏。
fn touch_tap(
    ctx: &egui::Context,
    view: &View,
    state: &mut ViewerState,
    pos: egui::Pos2,
) -> Vec<Action> {
    let mut actions = Vec::new();
    for events in [touch_start_events(pos), touch_end_events(pos)] {
        state.last_interaction = Some(Instant::now());
        let mut input = screen_input();
        input.events.extend(events);
        let mut output = ctx.run_ui(input, |ui| {
            actions.extend(show(ui, view, state));
        });
        output.textures_delta.clear();
    }
    actions
}

/// 跑几帧空闲输入（无事件）：验证控制层显隐在松手后保持稳定。
fn idle_frames(ctx: &egui::Context, view: &View, state: &mut ViewerState, frames: usize) {
    for _ in 0..frames {
        let mut output = ctx.run_ui(screen_input(), |ui| {
            let _ = show(ui, view, state);
        });
        output.textures_delta.clear();
    }
}

fn key_event(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

fn screen_input() -> egui::RawInput {
    let mut input = egui::RawInput::default();
    input.screen_rect = Some(Rect::from_min_size(
        egui::pos2(0.0, 0.0),
        egui::vec2(800.0, 600.0),
    ));
    input
}

fn run_view(state: &mut ViewerState, view: &View, keys: &[egui::Key]) -> Vec<Action> {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let mut input = screen_input();
    for key in keys {
        input.events.push(key_event(*key));
    }
    let mut actions = Vec::new();
    let mut output = ctx.run_ui(input, |ui| {
        actions = show(ui, view, state);
    });
    output.textures_delta.clear();
    actions
}

fn image_view(total: usize) -> ImageView<'static> {
    ImageView {
        title: "photo",
        caption: "",
        texture: None,
        error: None,
        index: 0,
        total,
        loading_style: crate::settings::LoadingStyle::Ring2,
    }
}

fn run_image(
    state: &mut ImageViewerState,
    view: &ImageView<'_>,
    input: egui::RawInput,
) -> Vec<ImageAction> {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let mut actions = Vec::new();
    let mut output = ctx.run_ui(input, |ui| {
        actions = show_image(ui, view, state);
    });
    output.textures_delta.clear();
    actions
}

/// 沉浸样式右侧按钮顺序：全屏 → 画质 → 倍速。倍速必须贴在画质左边。
#[test]
fn immersive_speed_button_sits_left_of_quality() {
    let inner = Rect::from_min_max(egui::pos2(24.0, 528.0), egui::pos2(776.0, 584.0));
    let side = layout_right_side(inner, inner.center().y, 48.0, 40.0, false, false);
    assert!(
        side.speed.right() <= side.quality.left() + 0.01,
        "倍速必须整体在画质左侧：speed={:?} quality={:?}",
        side.speed,
        side.quality
    );
    assert!(side.speed.left() < side.quality.left());
    // 两者之间固定 4pt 间距，不要贴在一起。
    assert!((side.quality.left() - side.speed.right() - 4.0).abs() < 0.01);
    assert!(side.quality.right() <= side.fullscreen.left());
    // 多音轨 / 多字幕轨时按钮从倍速左边继续往前排，不会压到倍速上。
    let tracks = layout_right_side(inner, inner.center().y, 48.0, 40.0, true, true);
    assert!(tracks.subtitle.expect("字幕按钮").right() <= tracks.speed.left() + 0.01);
    let subtitle = tracks.subtitle.expect("字幕按钮");
    let audio = tracks.audio.expect("音轨按钮");
    assert!(audio.right() <= subtitle.left() + 0.01);
}

/// 倍速菜单（两种控制条共用）：点某档要发 Rate 动作并收起菜单。
#[test]
fn speed_menu_selects_rate_and_closes_menu() {
    let view = test_view(true);
    let mut state = ViewerState::default();
    state.speed_menu = true;
    let anchor = Rect::from_min_size(egui::pos2(300.0, 300.0), Vec2::new(40.0, 28.0));
    // 菜单高 6 档 × 30 + 12 = 192，底边在 anchor.top() - 8；第三行（1.0x）中心 y = 180。
    let target = egui::pos2(320.0, 180.0);
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let mut actions = Vec::new();
    for _ in 0..2 {
        let mut warmup = screen_input();
        warmup.events.push(egui::Event::PointerMoved(target));
        let mut output = ctx.run_ui(warmup, |ui| {
            speed_popup(ui, anchor, &view, &mut state, &mut actions);
        });
        output.textures_delta.clear();
    }
    actions.clear();
    for pressed in [true, false] {
        let mut input = screen_input();
        input.events.push(egui::Event::PointerMoved(target));
        input.events.push(egui::Event::PointerButton {
            pos: target,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        let mut output = ctx.run_ui(input, |ui| {
            speed_popup(ui, anchor, &view, &mut state, &mut actions);
        });
        output.textures_delta.clear();
    }
    assert_eq!(actions, vec![Action::Rate(1.0)]);
    assert!(!state.speed_menu);
}

/// 控制条自动隐藏后，左上角关闭按钮要一起消失：点那块空白只唤出控制条。
#[test]
fn hidden_controls_hide_the_close_button_too() {
    let view = test_view(true);
    let mut state = ViewerState::default();
    state.open();
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    // 关闭按钮在顶部信息卡内左侧：卡片 (12, 6) 起（左右边距 12 / 顶距 6）、高 44，
    // 关闭钮 32pt 见方居中，中心 = (12 + 6 + 16, 6 + 6 + 16) = (34, 28)。
    let pos = egui::pos2(34.0, 28.0);
    for _ in 0..2 {
        let mut warmup = screen_input();
        warmup.events.push(egui::Event::PointerMoved(pos));
        let mut output = ctx.run_ui(warmup, |ui| {
            let _ = show(ui, &view, &mut state);
        });
        output.textures_delta.clear();
    }
    state.last_interaction = Some(Instant::now() - IDLE_TIMEOUT - Duration::from_millis(50));
    let mut output = ctx.run_ui(screen_input(), |ui| {
        let _ = show(ui, &view, &mut state);
    });
    output.textures_delta.clear();
    assert!(!state.ui_visible);

    // 隐藏状态下没有关闭按钮可点：这一次点击只负责唤出控制条。
    let mut actions = Vec::new();
    for pressed in [true, false] {
        let mut input = screen_input();
        input.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        let mut output = ctx.run_ui(input, |ui| {
            actions.extend(show(ui, &view, &mut state));
        });
        output.textures_delta.clear();
    }
    assert!(actions.is_empty(), "隐藏时不应有关闭动作：{actions:?}");
    assert!(state.ui_visible);

    // 控制条在下一帧才真正画出来（关闭按钮的交互区这一帧才注册）。先渲染一帧，
    // 让顶部信息卡 / 关闭按钮就位——现实里的两下点击之间也至少隔着一帧。
    let mut output = ctx.run_ui(screen_input(), |ui| {
        let _ = show(ui, &view, &mut state);
    });
    output.textures_delta.clear();

    // 控制条回来后关闭按钮也跟着回来，同一个位置再点就能关闭（不是点空白收面板）。
    let mut actions = Vec::new();
    for pressed in [true, false] {
        let mut input = screen_input();
        input.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        let mut output = ctx.run_ui(input, |ui| {
            actions.extend(show(ui, &view, &mut state));
        });
        output.textures_delta.clear();
    }
    assert!(actions.contains(&Action::Close), "{actions:?}");
}

#[test]
fn escape_shortcut_closes_video_viewer() {
    let view = test_view(true);
    let mut state = ViewerState::default();
    state.open();
    assert_eq!(
        run_view(&mut state, &view, &[egui::Key::Escape]),
        vec![Action::Close]
    );
}

#[test]
fn escape_closes_speed_menu_before_viewer() {
    let view = test_view(true);
    let mut state = ViewerState::default();
    state.open();
    state.speed_menu = true;
    let actions = run_view(&mut state, &view, &[egui::Key::Escape]);
    assert!(actions.is_empty());
    assert!(!state.speed_menu);
}

#[test]
fn space_toggles_playback_only_for_video() {
    let video = test_view(true);
    let mut video_state = ViewerState::default();
    video_state.open();
    assert_eq!(
        run_view(&mut video_state, &video, &[egui::Key::Space]),
        vec![Action::Toggle]
    );
    let audio = test_view(false);
    let mut audio_state = ViewerState::default();
    audio_state.open();
    assert!(run_view(&mut audio_state, &audio, &[egui::Key::Space]).is_empty());
}

#[test]
fn remaining_shortcuts_emit_actions_and_reveal_controls() {
    let view = test_view(true);
    let mut state = ViewerState::default();
    state.open();
    let actions = run_view(
        &mut state,
        &view,
        &[
            egui::Key::M,
            egui::Key::ArrowLeft,
            egui::Key::ArrowRight,
            egui::Key::ArrowUp,
            egui::Key::ArrowDown,
            egui::Key::F,
        ],
    );
    assert_eq!(
        actions,
        vec![
            Action::Mute,
            Action::Fullscreen(true),
            Action::Previous,
            Action::Next,
            Action::Volume(0.55),
            Action::Volume(0.45),
        ]
    );
    assert!(state.fullscreen);
    assert!(state.ui_visible);
}

#[test]
fn controls_auto_hide_after_idle_and_pointer_reveals_them() {
    let view = test_view(true);
    let mut state = ViewerState::default();
    state.open();
    state.last_interaction = Some(Instant::now() - IDLE_TIMEOUT - Duration::from_millis(50));
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let mut output = ctx.run_ui(screen_input(), |ui| {
        show(ui, &view, &mut state);
    });
    output.textures_delta.clear();
    assert!(!state.ui_visible);

    let mut input = screen_input();
    input
        .events
        .push(egui::Event::PointerMoved(egui::pos2(10.0, 10.0)));
    let mut output = ctx.run_ui(input, |ui| {
        show(ui, &view, &mut state);
    });
    output.textures_delta.clear();
    assert!(state.ui_visible);
}

#[test]
fn video_blank_click_toggles_controls_without_closing() {
    let view = test_view(true);
    let mut state = ViewerState::default();
    state.open();
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let pos = egui::pos2(400.0, 300.0);

    // 鼠标不再移动，只发送 press/release（真实触屏点击就是这样）。
    let click = |ctx: &egui::Context, state: &mut ViewerState| -> Vec<Action> {
        let mut actions = Vec::new();
        for pressed in [true, false] {
            let mut input = screen_input();
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            let mut output = ctx.run_ui(input, |ui| {
                actions.extend(show(ui, &view, state));
            });
            output.textures_delta.clear();
        }
        actions
    };

    // 先把鼠标放到空白区域并让查看器稳定，再让控制条超时隐藏。
    for _ in 0..2 {
        let mut warmup = screen_input();
        warmup.events.push(egui::Event::PointerMoved(pos));
        let mut output = ctx.run_ui(warmup, |ui| {
            let _ = show(ui, &view, &mut state);
        });
        output.textures_delta.clear();
    }
    state.last_interaction = Some(Instant::now() - IDLE_TIMEOUT - Duration::from_millis(50));
    let mut output = ctx.run_ui(screen_input(), |ui| {
        let _ = show(ui, &view, &mut state);
    });
    output.textures_delta.clear();
    assert!(!state.ui_visible);

    // 隐藏状态点空白：唤出控制面板；不关闭查看器，也不切换播放。
    let actions = click(&ctx, &mut state);
    assert!(actions.is_empty(), "{actions:?}");
    assert!(state.ui_visible);

    // 面板可见时再点空白：只收起面板（不关闭、不暂停），且不能因为同帧 PointerMoved
    // 先把面板唤出、再被这次点击藏回去（所以按帧开始时的可见性判断）。
    let actions = click(&ctx, &mut state);
    assert!(actions.is_empty(), "{actions:?}");
    assert!(!state.ui_visible);

    // 再点一次又唤回：空白点击只在「显示 / 隐藏面板」之间切换，永远不产生 Close。
    let actions = click(&ctx, &mut state);
    assert!(actions.is_empty(), "{actions:?}");
    assert!(state.ui_visible);
}

#[test]
fn video_blank_click_closes_open_menu_before_hiding_panel() {
    let view = test_view(true);
    let mut state = ViewerState::default();
    state.open();
    state.speed_menu = true;
    state.header_expanded = true;
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let pos = egui::pos2(400.0, 300.0);

    // 先让指针落在空白处（真实点击总伴随指针位置），再发 press/release。
    for _ in 0..2 {
        let mut warmup = screen_input();
        warmup.events.push(egui::Event::PointerMoved(pos));
        let mut output = ctx.run_ui(warmup, |ui| {
            let _ = show(ui, &view, &mut state);
        });
        output.textures_delta.clear();
    }

    let click = |ctx: &egui::Context, state: &mut ViewerState| -> Vec<Action> {
        let mut actions = Vec::new();
        for pressed in [true, false] {
            let mut input = screen_input();
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            let mut output = ctx.run_ui(input, |ui| {
                actions.extend(show(ui, &view, state));
            });
            output.textures_delta.clear();
        }
        actions
    };

    // 菜单 / 展开的信息卡还开着：第一下空白点击只收它们，面板保留。
    let actions = click(&ctx, &mut state);
    assert!(actions.is_empty(), "{actions:?}");
    assert!(state.ui_visible);
    assert!(!state.speed_menu);
    assert!(!state.header_expanded);

    // 面板已经干净了：再点空白才收起整个面板。
    let actions = click(&ctx, &mut state);
    assert!(actions.is_empty(), "{actions:?}");
    assert!(!state.ui_visible);
}

#[test]
fn timeline_click_hits_the_full_row_center() {
    let mut view = test_view(true);
    view.duration_ms = 10_000;
    let mut state = ViewerState::default();
    state.open();
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());

    // 800x600 viewport: the controls card starts at y=504 and the timeline
    // row is y=554..574, so its center (and the time-label center) is y=564.
    let pos = egui::pos2(400.0, 564.0);
    for _ in 0..2 {
        let mut warmup = screen_input();
        warmup.events.push(egui::Event::PointerMoved(pos));
        let mut output = ctx.run_ui(warmup, |ui| {
            let _ = show(ui, &view, &mut state);
        });
        output.textures_delta.clear();
    }

    let mut press = screen_input();
    press.events.push(egui::Event::PointerMoved(pos));
    press.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    let mut release = screen_input();
    release.events.push(egui::Event::PointerMoved(pos));
    release.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });

    let mut actions = Vec::new();
    for (frame, mut input) in [press, release].into_iter().enumerate() {
        input.events.push(egui::Event::PointerMoved(pos));
        let mut frame_actions = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            frame_actions.extend(show(ui, &view, &mut state));
        });
        output.textures_delta.clear();
        if frame == 0 {
            assert!(
                !frame_actions.contains(&Action::Seek(0.5)),
                "按下只预览，松开前不该跳转：{frame_actions:?}"
            );
        }
        actions.extend(frame_actions);
    }
    assert!(actions.contains(&Action::Seek(0.5)), "{actions:?}");
}

/// 拖动进度条：画面上的滑块与时间跟手预览，但整个拖动过程不下发 seek；
/// 只有松手那一帧把最终落点作为一次 `Action::Seek` 发出去。
#[test]
fn timeline_drag_previews_without_seeking_until_release() {
    let mut view = test_view(true);
    view.playing = true;
    view.duration_ms = 10_000;
    view.position_ms = 1_000;
    let mut state = ViewerState::default();
    state.open();
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());

    // 经典控制条 800x600：进度条 x=268..532、y=564，比例 = (x - 268) / 264。
    let at = |ratio: f32| egui::pos2(268.0 + 264.0 * ratio, 564.0);
    let press_pos = at(0.25);
    let drag_pos = at(0.75);
    for _ in 0..2 {
        let mut warmup = screen_input();
        warmup.events.push(egui::Event::PointerMoved(press_pos));
        let mut output = ctx.run_ui(warmup, |ui| {
            let _ = show(ui, &view, &mut state);
        });
        output.textures_delta.clear();
    }

    let mut actions = Vec::new();
    let run = |input: egui::RawInput, state: &mut ViewerState, actions: &mut Vec<Action>| {
        let mut output = ctx.run_ui(input, |ui| {
            actions.extend(show(ui, &view, state));
        });
        output.textures_delta.clear();
    };

    // 按下：只开始预览。
    let mut press = screen_input();
    press.events.push(egui::Event::PointerMoved(press_pos));
    press.events.push(egui::Event::PointerButton {
        pos: press_pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    run(press, &mut state, &mut actions);
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::Seek(_))),
        "按下就跳转说明 seek 还是实时的：{actions:?}"
    );
    assert!((state.timeline_ratio(view.position_ms, view.duration_ms) - 0.25).abs() < 0.001);
    assert_eq!(
        state.display_position_ms(view.position_ms, view.duration_ms),
        2_500
    );

    // 按住拖到 75%：滑块与时间预览跟到落点，仍然不跳转。
    let mut drag = screen_input();
    drag.events.push(egui::Event::PointerMoved(drag_pos));
    run(drag, &mut state, &mut actions);
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::Seek(_))),
        "拖动过程不该下发 seek：{actions:?}"
    );
    assert!((state.timeline_ratio(view.position_ms, view.duration_ms) - 0.75).abs() < 0.001);
    assert_eq!(
        state.display_position_ms(view.position_ms, view.duration_ms),
        7_500
    );

    // 松手：只发一次 Seek，落点就是松手位置。
    let mut release = screen_input();
    release.events.push(egui::Event::PointerMoved(drag_pos));
    release.events.push(egui::Event::PointerButton {
        pos: drag_pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    run(release, &mut state, &mut actions);
    let seeks: Vec<f32> = actions
        .iter()
        .filter_map(|action| match action {
            Action::Seek(ratio) => Some(*ratio),
            _ => None,
        })
        .collect();
    assert_eq!(seeks.len(), 1, "松手应恰好跳转一次：{actions:?}");
    assert!(
        (seeks[0] - 0.75).abs() < 0.001,
        "落点应是松手位置：{seeks:?}"
    );
    // 结算后预览态清空，滑块回到真实播放位置。
    assert!((state.timeline_ratio(view.position_ms, view.duration_ms) - 0.1).abs() < 0.001);
}

#[test]
fn image_viewer_escape_and_arrows_follow_playlist() {
    let mut state = ImageViewerState::default();
    state.open();
    let playlist = image_view(3);
    let mut input = screen_input();
    input.events.push(key_event(egui::Key::Escape));
    assert_eq!(
        run_image(&mut state, &playlist, input),
        vec![ImageAction::Close]
    );

    let mut input = screen_input();
    input.events.push(key_event(egui::Key::ArrowLeft));
    input.events.push(key_event(egui::Key::ArrowRight));
    assert_eq!(
        run_image(&mut state, &playlist, input),
        vec![ImageAction::Previous, ImageAction::Next]
    );

    let single = image_view(1);
    let mut input = screen_input();
    input.events.push(key_event(egui::Key::ArrowLeft));
    assert!(run_image(&mut state, &single, input).is_empty());
}

#[test]
fn image_background_click_closes_viewer() {
    let mut state = ImageViewerState::default();
    state.open();
    let view = image_view(1);
    let pos = egui::pos2(400.0, 300.0);
    // egui's hit-test uses the widget rects and Area state of the *previous* pass,
    // and a freshly created Area's first pass is a non-interactable sizing pass
    // (`AreaState.interactable = interactable && !sizing_pass`). A press on the very
    // next frame therefore never hit-tests the background. Real app frames have the
    // viewer established long before the user clicks; mirror that with two warm-up
    // frames (sizing pass, then the first interactable pass).
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    for _ in 0..2 {
        let mut warmup = screen_input();
        warmup.events.push(egui::Event::PointerMoved(pos));
        let mut output = ctx.run_ui(warmup, |ui| {
            show_image(ui, &view, &mut state);
        });
        output.textures_delta.clear();
    }
    let mut press = screen_input();
    press.events.push(egui::Event::PointerMoved(pos));
    press.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    let mut output = ctx.run_ui(press, |ui| {
        show_image(ui, &view, &mut state);
    });
    output.textures_delta.clear();
    let mut release = screen_input();
    release.events.push(egui::Event::PointerMoved(pos));
    release.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    let mut actions = Vec::new();
    let mut output = ctx.run_ui(release, |ui| {
        actions = show_image(ui, &view, &mut state);
    });
    output.textures_delta.clear();
    assert!(actions.contains(&ImageAction::Close));
}

#[test]
fn hidden_image_background_click_reveals_controls_without_closing() {
    let mut state = ImageViewerState::default();
    state.open();
    let view = image_view(1);
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let pos = egui::pos2(400.0, 300.0);

    for _ in 0..2 {
        let mut warmup = screen_input();
        warmup.events.push(egui::Event::PointerMoved(pos));
        let mut output = ctx.run_ui(warmup, |ui| {
            let _ = show_image(ui, &view, &mut state);
        });
        output.textures_delta.clear();
    }
    state.last_interaction = Some(Instant::now() - IDLE_TIMEOUT - Duration::from_millis(50));
    let mut output = ctx.run_ui(screen_input(), |ui| {
        let _ = show_image(ui, &view, &mut state);
    });
    output.textures_delta.clear();
    assert!(!state.ui_visible);

    let mut actions = Vec::new();
    for pressed in [true, false] {
        let mut input = screen_input();
        input.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        let mut output = ctx.run_ui(input, |ui| {
            actions.extend(show_image(ui, &view, &mut state));
        });
        output.textures_delta.clear();
    }
    assert!(actions.is_empty(), "{actions:?}");
    assert!(state.ui_visible);
}

#[test]
fn image_zoom_rect_fits_and_pan_clamps_to_stage() {
    let stage = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
    let fit = fit_inside(stage, (1920, 1080));
    let plain = zoomed_rect(stage, (1920, 1080), 1.0, Vec2::ZERO);
    assert!((plain.center() - fit.center()).length() < 0.01);
    assert!((plain.size() - fit.size()).length() < 0.01);
    let doubled = zoomed_rect(stage, (1920, 1080), 2.0, Vec2::ZERO);
    assert!((doubled.width() - fit.width() * 2.0).abs() < 0.01);
    let panned = zoomed_rect(stage, (1920, 1080), 2.0, Vec2::new(10_000.0, 10_000.0));
    assert!(panned.min.x <= stage.min.x + 0.01);
    assert!(panned.min.y <= stage.min.y + 0.01);
    assert!(panned.max.x >= stage.max.x - 0.01);
    assert!(panned.max.y >= stage.max.y - 0.01);
    assert_eq!(
        clamp_pan_offset(stage, fit, 1.0, Vec2::new(50.0, 50.0)),
        Vec2::ZERO
    );
}

#[test]
fn image_zoom_around_pointer_keeps_anchor_and_clamps() {
    let stage = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
    let size = (1600, 1200);
    let base = fit_inside(stage, size);
    let pointer = egui::pos2(600.0, 200.0);
    let (zoom, offset) = zoom_around(stage, size, 1.0, Vec2::ZERO, 1.15, pointer);
    assert!(zoom > 1.0);
    let before = Vec2::new(
        (pointer.x - base.center().x) / base.width(),
        (pointer.y - base.center().y) / base.height(),
    );
    let after_rect = zoomed_rect(stage, size, zoom, offset);
    let after = Vec2::new(
        (pointer.x - after_rect.center().x) / after_rect.width(),
        (pointer.y - after_rect.center().y) / after_rect.height(),
    );
    assert!((before - after).length() < 0.01);
    let (max, _) = zoom_around(stage, size, MAX_ZOOM, Vec2::ZERO, 10.0, pointer);
    assert!((max - MAX_ZOOM).abs() < f32::EPSILON);
    assert!((zoom_around(stage, size, 2.0, Vec2::ZERO, 0.5, pointer).0 - MIN_ZOOM).abs() < 1e-4);
}

/// 说明卡片：宽高都要跟着文字收口（不是固定 560×72 的大框）；
/// 超长说明铺到宽度上限、高度上限后在卡内滚动；视频查看器保持 `w-full`。
#[test]
fn caption_card_hugs_short_text_and_caps_long_text() {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let stage = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
    let bottom = stage.bottom() - 16.0;
    let mut short = None;
    let mut long = None;
    let mut video = None;
    let mut output = ctx.run_ui(screen_input(), |ui| {
        short = CaptionCard::layout(ui, stage, "说明", bottom, CAPTION_MAX_W, true);
        long = CaptionCard::layout(
            ui,
            stage,
            // 单元测试用的是 egui 自带字体（没有 CJK 字形，中文按 tofu 排版会失真），
            // 换行 / 高度上限的几何用拉丁文验证；中文换行靠真机截图验收。
            &"A long rich-text caption that has to wrap and scroll. ".repeat(40),
            bottom,
            CAPTION_MAX_W,
            true,
        );
        video = CaptionCard::layout(ui, stage, "说明", bottom, 360.0, false);
    });
    output.textures_delta.clear();

    let short = short.expect("短说明要有卡片");
    assert!(!short.scrollable);
    assert!(
        short.card.width() < 120.0,
        "短说明宽度应跟文字走，实际 {}",
        short.card.width()
    );
    assert!(
        short.card.height() < 48.0,
        "短说明高度应跟文字走，实际 {}",
        short.card.height()
    );
    assert!((short.card.bottom() - bottom).abs() < 0.01);
    assert!((short.card.center().x - stage.center().x).abs() < 0.01);

    let long = long.expect("长说明要有卡片");
    assert!(long.scrollable, "超过高度上限后应在卡内滚动");
    assert!(
        (long.card.width() - CAPTION_MAX_W).abs() < 0.01,
        "长说明应铺到宽度上限，实际 {}",
        long.card.width()
    );
    assert!(long.card.height() <= stage.height() * 0.4 + 0.01);
    assert!(long.card.top() >= 15.99);
    assert!((long.card.bottom() - bottom).abs() < 0.01);

    let video = video.expect("视频说明要有卡片");
    assert!(
        (video.card.width() - 360.0).abs() < 0.01,
        "视频说明卡保持 w-full，实际 {}",
        video.card.width()
    );
    assert!((video.card.bottom() - bottom).abs() < 0.01);
}

/// 顶部信息卡两种样式共用：关闭按钮在卡片内部；主标题是消息内容（不再是文件名），
/// 短内容不显示展开箭头，卡片高度容纳 32pt 关闭钮。
#[test]
fn viewer_header_puts_close_inside_card_and_uses_message_content_as_title() {
    use crate::settings::appearance::VideoPlayerStyle;
    let mut view = test_view(true);
    let caption = "Short message content";
    let meta = "today 04:05 · 121.2 MB · 1280×720";
    view.caption = caption.to_string();
    view.meta = meta.to_string();
    let stage = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
    for style in [VideoPlayerStyle::Classic, VideoPlayerStyle::Immersive] {
        view.style = style;
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let mut header = None;
        let mut output = ctx.run_ui(screen_input(), |ui| {
            header = Some(ViewerHeader::layout(ui, stage, &view, 0.0));
        });
        output.textures_delta.clear();
        let header = header.expect("顶部信息卡");
        assert_eq!(
            header.title.as_ref().expect("主标题").text(),
            caption,
            "主标题应显示消息内容"
        );
        assert_eq!(header.meta.as_ref().expect("副标题").text(), meta);
        assert!(
            header.close.left() >= header.card.left()
                && header.close.right() <= header.card.right()
                && header.close.top() >= header.card.top()
                && header.close.bottom() <= header.card.bottom(),
            "关闭按钮应在信息卡内部：close={:?} card={:?}",
            header.close,
            header.card
        );
        assert!(!header.expandable, "短内容不需要展开按钮");
        assert!(header.arrow.is_none());
        assert!(
            (header.card.height() - 44.0).abs() < 0.5,
            "折叠卡片高度应容纳 32pt 关闭钮与内边距，实际 {}",
            header.card.height()
        );
        assert!(header.card.width() < 400.0, "短内容卡片应跟文字收口");
    }
}

/// 长消息默认折叠为一行 + 展开箭头；展开后卡片加宽到上限、正文高度封顶可滚动，
/// 中间进度按动画插值。
#[test]
fn viewer_header_expands_to_bounded_scrollable_panel() {
    let mut view = test_view(true);
    view.caption = "A long message caption that has to wrap across several lines in the expanded header card. "
        .repeat(12);
    view.meta = "today 04:05 · 121.2 MB · 1280×720".to_string();
    let stage = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let mut collapsed = None;
    let mut mid = None;
    let mut expanded = None;
    let mut output = ctx.run_ui(screen_input(), |ui| {
        collapsed = Some(ViewerHeader::layout(ui, stage, &view, 0.0));
        mid = Some(ViewerHeader::layout(ui, stage, &view, 0.5));
        expanded = Some(ViewerHeader::layout(ui, stage, &view, 1.0));
    });
    output.textures_delta.clear();
    let collapsed = collapsed.expect("折叠态");
    let mid = mid.expect("动画中");
    let expanded = expanded.expect("展开态");

    assert!(collapsed.expandable);
    let arrow = collapsed.arrow.expect("长消息旁边要有展开按钮");
    let title_line_h = collapsed.title.as_ref().expect("折叠标题").size().y;
    assert!(
        title_line_h <= 24.0,
        "折叠态只画一行，实际行高 {title_line_h}"
    );
    assert!(
        !collapsed.captures_wheel(collapsed.card.center()),
        "折叠态不吃滚轮：沉浸样式仍可在卡片上缩放"
    );

    assert!(
        (expanded.card.width() - HEADER_EXPANDED_MAX_W).abs() < 0.01,
        "展开后卡片宽度封顶在 {HEADER_EXPANDED_MAX_W}，实际 {}",
        expanded.card.width()
    );
    assert!(
        expanded.card.width() > collapsed.card.width(),
        "展开应从折叠宽度变宽"
    );
    assert!(
        (expanded.title_viewport_h - HEADER_EXPANDED_MAX_H).abs() < 0.01,
        "超长正文视口高度封顶在 {HEADER_EXPANDED_MAX_H}，实际 {}",
        expanded.title_viewport_h
    );
    assert!(expanded.scrollable, "超过高度上限的正文要在卡内滚动");
    assert!(expanded.card.height() > collapsed.card.height());
    assert_eq!(expanded.close, collapsed.close, "展开时关闭按钮位置不动");
    let expanded_arrow = expanded.arrow.expect("展开后仍有收起按钮");
    assert!(
        expanded_arrow.center().x > arrow.center().x,
        "展开箭头随卡片变宽移到右侧"
    );
    assert!(expanded.captures_wheel(expanded.card.center()));
    assert!(
        (expanded_arrow.center().y - arrow.center().y).abs() < 0.01,
        "箭头保持在标题行上"
    );

    assert!(
        mid.card.width() > collapsed.card.width() && mid.card.width() < expanded.card.width(),
        "宽度按进度插值：collapsed={} mid={} expanded={}",
        collapsed.card.width(),
        mid.card.width(),
        expanded.card.width()
    );
    assert!(
        mid.title_viewport_h > title_line_h && mid.title_viewport_h < expanded.title_viewport_h,
        "正文视口高度按进度插值"
    );
}

/// 点击展开箭头：切到展开态并走动画帧（不是瞬间完成）；展开后箭头移到新位置，再点收起。
#[test]
fn header_expand_button_click_toggles_and_animation_settles() {
    let mut view = test_view(true);
    view.caption = "A long message caption that has to wrap across several lines in the expanded header card. "
        .repeat(12);
    view.meta = "today 04:05 · 121.2 MB · 1280×720".to_string();
    let mut state = ViewerState::default();
    state.open();
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));

    let arrow_center = |ctx: &egui::Context, view: &View, state: &ViewerState| {
        let mut center = None;
        let mut output = ctx.run_ui(screen_input(), |ui| {
            let header = ViewerHeader::layout(ui, screen, view, state.header_progress());
            center = header.arrow.map(|arrow| arrow.center());
        });
        output.textures_delta.clear();
        center.expect("长消息应有展开按钮")
    };
    let click = |ctx: &egui::Context, view: &View, state: &mut ViewerState, pos: egui::Pos2| {
        for _ in 0..2 {
            let mut input = screen_input();
            input.events.push(egui::Event::PointerMoved(pos));
            let mut output = ctx.run_ui(input, |ui| {
                let _ = show(ui, view, state);
            });
            output.textures_delta.clear();
        }
        for pressed in [true, false] {
            let mut input = screen_input();
            input.events.push(egui::Event::PointerMoved(pos));
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            let mut output = ctx.run_ui(input, |ui| {
                let _ = show(ui, view, state);
            });
            output.textures_delta.clear();
        }
    };

    let collapsed_arrow = arrow_center(&ctx, &view, &state);
    click(&ctx, &view, &mut state, collapsed_arrow);
    assert!(state.header_expanded, "点击展开按钮应进入展开态");
    assert_eq!(state.header_progress(), 0.0, "点击当帧从折叠开始动画");

    let mut frames = 0;
    while state.header_progress() < 1.0 && frames < 60 {
        let mut output = ctx.run_ui(screen_input(), |ui| {
            let _ = show(ui, &view, &mut state);
        });
        output.textures_delta.clear();
        frames += 1;
    }
    assert!(
        (1..60).contains(&frames),
        "展开动画应持续推进到完全展开，实际帧数 {frames}"
    );
    assert!((state.header_progress() - 1.0).abs() < 0.001);

    let expanded_arrow = arrow_center(&ctx, &view, &state);
    assert!(
        expanded_arrow.x > collapsed_arrow.x,
        "展开后收起按钮在更右侧"
    );
    click(&ctx, &view, &mut state, expanded_arrow);
    assert!(!state.header_expanded, "再点应收起");
    let mut frames = 0;
    while state.header_progress() > 0.0 && frames < 60 {
        let mut output = ctx.run_ui(screen_input(), |ui| {
            let _ = show(ui, &view, &mut state);
        });
        output.textures_delta.clear();
        frames += 1;
    }
    assert!(
        (1..60).contains(&frames),
        "收起动画应持续推进到完全折叠，实际帧数 {frames}"
    );
    assert_eq!(state.header_progress(), 0.0);
}

/// Android：点视频画面只切控制 UI 显隐（不切播放 / 暂停），隐藏时再点唤回；
/// 菜单 / 信息卡展开时第一下先收它们、面板保留。桌面保持原行为见下一个用例。
#[test]
fn android_video_click_toggles_controls_without_playback() {
    let view = android_video_view();
    let mut state = ViewerState::default();
    state.open();
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let pos = egui::pos2(400.0, 300.0);
    hover_at(&ctx, &view, &mut state, pos);

    // 面板可见时点视频画面：收起控制 UI，不发 Toggle。
    let actions = press_click(&ctx, &view, &mut state, pos);
    assert!(
        actions.is_empty(),
        "Android 点视频画面不应切播放 / 暂停：{actions:?}"
    );
    assert!(!state.ui_visible, "Android 点视频画面应收起控制 UI");

    // 控制 UI 隐藏时再点视频画面：唤回控制 UI，同样不发 Toggle。
    let actions = press_click(&ctx, &view, &mut state, pos);
    assert!(actions.is_empty(), "隐藏时点击只唤回：{actions:?}");
    assert!(state.ui_visible, "隐藏状态点视频画面应唤回控制 UI");

    // 菜单展开时点视频画面：先收菜单、面板保留（与空白点击同一逻辑）。
    state.speed_menu = true;
    let actions = press_click(&ctx, &view, &mut state, pos);
    assert!(actions.is_empty(), "{actions:?}");
    assert!(state.ui_visible, "收菜单时面板保留");
    assert!(!state.speed_menu, "展开的菜单应先被收起");
}

/// 桌面：同一位置点视频画面仍然是播放 / 暂停，不动控制 UI 显隐。
#[test]
fn desktop_video_click_keeps_toggling_playback() {
    let mut view = android_video_view();
    view.android = false;
    let mut state = ViewerState::default();
    state.open();
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let pos = egui::pos2(400.0, 300.0);
    hover_at(&ctx, &view, &mut state, pos);

    let actions = press_click(&ctx, &view, &mut state, pos);
    assert_eq!(
        actions,
        vec![Action::Toggle],
        "桌面点视频画面仍是播放 / 暂停"
    );
    assert!(state.ui_visible, "桌面点视频画面不隐藏控制 UI");
}

/// Android 双击视频画面不切全屏（两次点击都只走显隐切换）；桌面双击仍切全屏。
#[test]
fn android_video_double_click_never_toggles_fullscreen() {
    let pos = egui::pos2(400.0, 300.0);

    let view = android_video_view();
    let mut state = ViewerState::default();
    state.open();
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    hover_at(&ctx, &view, &mut state, pos);
    let mut actions = Vec::new();
    for _ in 0..2 {
        actions.extend(press_click(&ctx, &view, &mut state, pos));
    }
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::Fullscreen(_))),
        "Android 双击不应切全屏：{actions:?}"
    );
    assert!(!state.fullscreen, "Android 双击不应改全屏状态");
    assert!(actions.is_empty(), "Android 双击只切显隐：{actions:?}");

    // 桌面：同一节奏的两次点击会触发双击切全屏（证明上面的断言不是双击没被识别）。
    let mut desktop = android_video_view();
    desktop.android = false;
    let mut state = ViewerState::default();
    state.open();
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    hover_at(&ctx, &desktop, &mut state, pos);
    let mut actions = Vec::new();
    for _ in 0..2 {
        actions.extend(press_click(&ctx, &desktop, &mut state, pos));
    }
    assert!(state.fullscreen, "桌面双击仍切全屏：{actions:?}");
    assert!(
        actions.contains(&Action::Fullscreen(true)),
        "桌面双击应发全屏动作：{actions:?}"
    );
}

/// 控制条末端按钮：Android 是旋转（RotateCw → Action::Rotate），桌面仍是全屏 / 退出全屏。
#[test]
fn end_button_is_rotate_on_android_and_fullscreen_on_desktop() {
    assert_eq!(
        end_button(true, false),
        (icons::Icon::RotateCw, Action::Rotate)
    );
    assert_eq!(
        end_button(true, true),
        (icons::Icon::RotateCw, Action::Rotate),
        "Android 不看全屏状态，永远是旋转按钮"
    );
    assert_eq!(
        end_button(false, false),
        (icons::Icon::Maximize2, Action::Fullscreen(true))
    );
    assert_eq!(
        end_button(false, true),
        (icons::Icon::Minimize2, Action::Fullscreen(false))
    );
}

/// 经典控制条：Android 点末端按钮发 Rotate 且不动 fullscreen；桌面同一点仍切全屏。
#[test]
fn classic_end_button_click_emits_rotate_on_android_and_fullscreen_on_desktop() {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    // 经典控制条 800x600：卡片 400 宽居中（x 200..600）、底边距 16、高 80；
    // 第一行 y 514..550，末端 28pt 见方按钮贴右，中心 = (570, 532)。
    let pos = egui::pos2(570.0, 532.0);

    let view = android_video_view();
    let mut state = ViewerState::default();
    state.open();
    hover_at(&ctx, &view, &mut state, pos);
    let actions = press_click(&ctx, &view, &mut state, pos);
    assert_eq!(
        actions,
        vec![Action::Rotate],
        "Android 经典控制条：{actions:?}"
    );
    assert!(!state.fullscreen, "旋转按钮不改全屏状态");
    assert!(state.ui_visible);

    let mut desktop = android_video_view();
    desktop.android = false;
    let mut state = ViewerState::default();
    state.open();
    hover_at(&ctx, &desktop, &mut state, pos);
    let actions = press_click(&ctx, &desktop, &mut state, pos);
    assert_eq!(
        actions,
        vec![Action::Fullscreen(true)],
        "桌面经典控制条：{actions:?}"
    );
    assert!(state.fullscreen, "桌面点末端按钮切全屏");
}

/// 沉浸控制条：Android 点末端按钮发 Rotate；桌面同一点仍切全屏。
#[test]
fn immersive_end_button_click_emits_rotate_on_android_and_fullscreen_on_desktop() {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    // 沉浸条 y 528..584，左右边距 16、内边距 14 → inner.right = 770；末端按钮中心 x = 770 - 15。
    let pos = egui::pos2(755.0, 556.0);

    let mut view = android_video_view();
    view.style = crate::settings::appearance::VideoPlayerStyle::Immersive;
    let mut state = ViewerState::default();
    state.open();
    hover_at(&ctx, &view, &mut state, pos);
    let actions = press_click(&ctx, &view, &mut state, pos);
    assert_eq!(
        actions,
        vec![Action::Rotate],
        "Android 沉浸控制条：{actions:?}"
    );
    assert!(!state.fullscreen, "旋转按钮不改全屏状态");

    view.android = false;
    let mut state = ViewerState::default();
    state.open();
    hover_at(&ctx, &view, &mut state, pos);
    let actions = press_click(&ctx, &view, &mut state, pos);
    assert_eq!(
        actions,
        vec![Action::Fullscreen(true)],
        "桌面沉浸控制条：{actions:?}"
    );
    assert!(state.fullscreen, "桌面点末端按钮切全屏");
}

/// 真机触摸序列回归：隐藏态轻点一次不能因为按下帧合成的 PointerMoved 误唤出、又在松手时
/// 按「已可见」藏回去（按下显示、松手消失）。要求隐藏态点一次 → 可见且保持；可见态点一次 →
/// 隐藏且保持；连续两次各切一次；全程不发 Action::Toggle。
#[test]
fn android_real_touch_tap_toggles_controls_and_stays() {
    let view = android_video_view();
    let mut state = ViewerState::default();
    state.open();
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let pos = egui::pos2(400.0, 300.0);

    // 前置：鼠标悬停让 egui 认识指针，再让控制层空闲自动隐藏 → 从隐藏态开始。
    hover_at(&ctx, &view, &mut state, pos);
    state.last_interaction = Some(Instant::now() - IDLE_TIMEOUT - Duration::from_millis(50));
    idle_frames(&ctx, &view, &mut state, 1);
    assert!(!state.ui_visible, "前置：控制层应已自动隐藏");

    // 隐藏态真实触摸轻点一次：按下帧（Touch Start + PointerMoved + 按下）不能把面板误唤出；
    // 松手帧只唤回一次并保持可见。
    let actions = touch_tap(&ctx, &view, &mut state, pos);
    assert!(actions.is_empty(), "触摸轻点不应切播放：{actions:?}");
    assert!(state.ui_visible, "隐藏态轻点一次应唤回控制层");
    idle_frames(&ctx, &view, &mut state, 3);
    assert!(state.ui_visible, "轻点唤回后应保持可见，不能松手又消失");

    // 可见态真实触摸轻点一次：应收起控制层并保持隐藏。
    let actions = touch_tap(&ctx, &view, &mut state, pos);
    assert!(actions.is_empty(), "触摸轻点不应切播放：{actions:?}");
    assert!(!state.ui_visible, "可见态轻点一次应收起控制层");
    idle_frames(&ctx, &view, &mut state, 3);
    assert!(!state.ui_visible, "轻点收起后应保持隐藏");

    // 连续两次轻点：各切一次（隐藏 → 可见 → 隐藏）。
    let actions = touch_tap(&ctx, &view, &mut state, pos);
    assert!(actions.is_empty(), "{actions:?}");
    assert!(state.ui_visible, "连续轻点第一次应唤回");
    let actions = touch_tap(&ctx, &view, &mut state, pos);
    assert!(actions.is_empty(), "{actions:?}");
    assert!(!state.ui_visible, "连续轻点第二次应收起");
}

/// 稳定顶部 inset：状态栏隐藏（实时 top=0）与显示（实时 top=30）两种状态下 chrome 顶与
/// 信息卡顶都不变，不再先顶到最上再被状态栏顶下去；信息卡顶距由 12 收紧到 6。
#[test]
fn chrome_and_header_follow_stable_top_when_status_bar_toggles() {
    let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
    let stable = 30.0;
    let chrome_shown = safe_area_rect_with(screen, (0.0, 30.0, 0.0, 20.0), stable);
    let chrome_hidden = safe_area_rect_with(screen, (0.0, 0.0, 0.0, 20.0), stable);
    assert_eq!(chrome_shown.top(), stable);
    assert_eq!(
        chrome_hidden.top(),
        stable,
        "实时 top 清零时 chrome 顶部仍按稳定 top"
    );
    assert_eq!(chrome_shown, chrome_hidden, "状态栏显隐不改变 chrome 矩形");
    // 未上报稳定 top（0）时回落实时 top。
    assert_eq!(
        safe_area_rect_with(screen, (0.0, 30.0, 0.0, 20.0), 0.0).top(),
        30.0
    );
    assert_eq!(
        safe_area_rect_with(screen, (0.0, 0.0, 0.0, 20.0), 0.0).top(),
        0.0
    );

    let mut view = test_view(true);
    view.caption = "Short message content".to_string();
    view.meta = "today 04:05 · 121.2 MB · 1280×720".to_string();
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let mut shown_top = None;
    let mut hidden_top = None;
    let mut output = ctx.run_ui(screen_input(), |ui| {
        shown_top = Some(
            ViewerHeader::layout(ui, chrome_shown, &view, 0.0)
                .card
                .top(),
        );
        hidden_top = Some(
            ViewerHeader::layout(ui, chrome_hidden, &view, 0.0)
                .card
                .top(),
        );
    });
    output.textures_delta.clear();
    let shown_top = shown_top.expect("状态栏显示时信息卡");
    let hidden_top = hidden_top.expect("状态栏隐藏时信息卡");
    assert_eq!(
        shown_top, hidden_top,
        "实际 top 清零 / 恢复不改变信息卡顶部"
    );
    assert_eq!(HEADER_MARGIN_TOP, 6.0);
    assert!(
        (shown_top - (stable + HEADER_MARGIN_TOP)).abs() < 0.01,
        "信息卡顶应等于稳定 top + 6pt，实际 {shown_top}"
    );
    assert!(
        shown_top < stable + 12.0,
        "新顶距 6pt 应小于旧顶距 12pt，实际 {shown_top}"
    );
}
