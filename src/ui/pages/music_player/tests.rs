//! 单元测试：状态机、几何布局与封面纹理缓存。

use super::cover::{cover_cache_key, decode_cover, COVER_TEXTURES};
use super::overlay_controls::{
    control_buttons, ease_in_out_cubic, narrow_collapse_layers, narrow_collapse_target,
    narrow_compact_controls, narrow_compact_info_rect, narrow_overlay_layout, narrow_player_height,
    overlay_status_height, overlay_time, volume_hover_zone, volume_popup_rect,
    NARROW_COLLAPSE_TRIGGER, NARROW_COMPACT_BAR_H, NARROW_MIN_LIST_H, NARROW_TOP_EPS,
    VOLUME_POPUP_H, VOLUME_POPUP_W,
};
use super::overlay_playlist::playlist_row_index;
use super::slider::{
    flush_slider_geometry, load_scrub_preview, paint_flush_slider, paint_slider, ratio_at_x,
    slider_geometry, store_scrub_preview,
};
use eframe::egui;
use eframe::egui::{Pos2, Rect, Vec2};
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use super::*;
use crate::tdlib::stream_source::{ByteSource, SourceError};
use crate::theme;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Default)]
struct FakeBackend {
    active: bool,
    paused: bool,
    finished: bool,
    fail_load: bool,
    fail_seek: bool,
    load_calls: usize,
    loaded_path: Option<PathBuf>,
    load_duration: Duration,
    position: Duration,
    volume: f32,
    seeks: Vec<Duration>,
    /// 走流式解码的次数（边下边播的验收计数）。
    load_stream_calls: usize,
}

impl AudioBackend for FakeBackend {
    fn load(&mut self, path: &Path, start: Duration, volume: f32) -> Result<Duration, AudioError> {
        self.load_calls += 1;
        if self.fail_load {
            return Err(AudioError::new("fake load", "decoder failed"));
        }
        self.active = true;
        self.paused = false;
        self.finished = false;
        self.loaded_path = Some(path.to_path_buf());
        self.position = start;
        self.volume = volume;
        Ok(self.load_duration)
    }

    fn load_stream(
        &mut self,
        _source: Arc<dyn ByteSource>,
        start: Duration,
        volume: f32,
    ) -> Result<Duration, AudioError> {
        self.load_stream_calls += 1;
        self.active = true;
        self.paused = false;
        self.finished = false;
        self.position = start;
        self.volume = volume;
        Ok(self.load_duration)
    }

    fn resume(&mut self) -> Result<(), AudioError> {
        if !self.active {
            return Err(AudioError::new("fake resume", "not active"));
        }
        self.paused = false;
        Ok(())
    }

    fn pause(&mut self) {
        self.paused = true;
    }

    fn stop(&mut self) {
        self.active = false;
        self.paused = false;
        self.finished = false;
        self.position = Duration::ZERO;
    }

    fn seek(&mut self, position: Duration) -> Result<(), AudioError> {
        if !self.active {
            return Err(AudioError::new("fake seek", "not active"));
        }
        if self.fail_seek {
            return Err(AudioError::new("fake seek", "backend rejected seek"));
        }
        self.position = position;
        self.seeks.push(position);
        Ok(())
    }

    fn set_volume(&mut self, volume: f32) {
        self.volume = volume;
    }

    fn position(&self) -> Duration {
        self.position
    }

    fn is_finished(&self) -> bool {
        self.active && self.finished
    }
}

/// 测试里到处是 `fake.borrow()` / `fake.borrow_mut()`：后端放进 `Arc<Mutex<…>>`
/// （`AudioBackend: Send` 需要——Android 后台音乐 worker 会连同播放器一起接管后端），
/// 再用同名方法保持各用例可读。
trait FakeAccess {
    fn borrow(&self) -> MutexGuard<'_, FakeBackend>;
    fn borrow_mut(&self) -> MutexGuard<'_, FakeBackend>;
}

impl FakeAccess for Arc<Mutex<FakeBackend>> {
    fn borrow(&self) -> MutexGuard<'_, FakeBackend> {
        self.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    fn borrow_mut(&self) -> MutexGuard<'_, FakeBackend> {
        self.lock().unwrap_or_else(|poison| poison.into_inner())
    }
}

struct SharedFake(Arc<Mutex<FakeBackend>>);

impl AudioBackend for SharedFake {
    fn load(&mut self, path: &Path, start: Duration, volume: f32) -> Result<Duration, AudioError> {
        self.0.borrow_mut().load(path, start, volume)
    }

    fn load_stream(
        &mut self,
        source: Arc<dyn ByteSource>,
        start: Duration,
        volume: f32,
    ) -> Result<Duration, AudioError> {
        self.0.borrow_mut().load_stream(source, start, volume)
    }

    fn resume(&mut self) -> Result<(), AudioError> {
        self.0.borrow_mut().resume()
    }

    fn pause(&mut self) {
        self.0.borrow_mut().pause();
    }

    fn stop(&mut self) {
        self.0.borrow_mut().stop();
    }

    fn seek(&mut self, position: Duration) -> Result<(), AudioError> {
        self.0.borrow_mut().seek(position)
    }

    fn set_volume(&mut self, volume: f32) {
        self.0.borrow_mut().set_volume(volume);
    }

    fn position(&self) -> Duration {
        self.0.borrow().position
    }

    fn is_finished(&self) -> bool {
        self.0.borrow().is_finished()
    }
}

fn harness() -> (MusicPlayerState, Arc<Mutex<FakeBackend>>) {
    let fake = Arc::new(Mutex::new(FakeBackend {
        load_duration: Duration::from_secs(4),
        ..FakeBackend::default()
    }));
    let state = MusicPlayerState::new(Box::new(SharedFake(Arc::clone(&fake))));
    (state, fake)
}

fn track(file_id: i32, message_id: i64, path: Option<&str>) -> MusicTrack {
    let mut track = MusicTrack::new(
        file_id,
        message_id,
        format!("title-{message_id}"),
        "artist",
        Duration::from_secs(3),
        4096,
    );
    track.local_path = path.map(PathBuf::from);
    track
}

#[test]
fn music_cover_cache_upgrades_after_download() {
    let path = std::env::temp_dir().join(format!("music-cover-upgrade-{}", std::process::id()));
    let cover = crate::store::models::AvatarPhoto {
        file_id: 2_000_000_123,
        ..Default::default()
    };
    let before = cover_cache_key(&cover);
    let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([150, 80, 40, 255]));
    image
        .save_with_format(&path, image::ImageFormat::Png)
        .unwrap();
    crate::store::media_files::note(cover.file_id, &path);
    assert_ne!(before, cover_cache_key(&cover));
    assert_eq!(decode_cover(&cover).unwrap().dimensions(), (4, 4));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn overlay_controls_share_centerline_and_mirrored_spacing() {
    let row = Rect::from_min_size(egui::pos2(50.0, 100.0), egui::vec2(360.0, 64.0));
    let buttons = control_buttons(row);
    assert_eq!(buttons[2].center(), row.center());
    for button in buttons {
        assert_eq!(button.center().y, row.center().y);
    }
    for pair in buttons.windows(2) {
        assert_eq!(pair[1].left() - pair[0].right(), 10.0);
    }
}

#[test]
fn music_mini_only_cover_is_painted_without_file_identity() {
    let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([150, 80, 40, 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let cover = crate::store::models::AvatarPhoto {
        mini: Some(bytes.into_inner()),
        ..Default::default()
    };
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            paint_music_cover(
                ui,
                Rect::from_min_size(Pos2::ZERO, Vec2::splat(100.0)),
                Some(&cover),
                "",
                "",
                15,
                theme::brand(),
                theme::on_brand(),
                20.0,
            );
        });
    });
    let key = format!("music-mini-{}", cover_cache_key(&cover));
    assert!(COVER_TEXTURES.with(|cache| cache
        .borrow()
        .get(&key)
        .is_some_and(|texture| texture.is_some())));
    output.textures_delta.clear();
    drop(output);
}

#[test]
fn narrow_overlay_collapses_player_to_give_list_full_height() {
    let layout = narrow_overlay_layout(600.0, 66.0, 0.0);
    assert_eq!(layout.collapsed_h, NARROW_COMPACT_BAR_H);
    assert!((layout.cover_size - 176.0).abs() < 0.01);
    assert!(layout.expanded_h > layout.collapsed_h + 300.0);
    let list_expanded = 600.0 - layout.expanded_h;
    let list_collapsed = 600.0 - layout.collapsed_h;
    assert!(list_expanded >= NARROW_MIN_LIST_H - 0.01);
    assert!(
        list_collapsed > list_expanded * 3.0,
        "收起后列表可滚动高度应大幅增加: {list_expanded} -> {list_collapsed}"
    );
    // 极矮窗口：展开高度让出最低列表高度，不把列表挤成 0。
    let small = narrow_overlay_layout(360.0, 66.0, 0.0);
    assert!(small.expanded_h <= 360.0 - NARROW_MIN_LIST_H + 0.01);
    assert!(small.collapsed_h < small.expanded_h);
    // 有错误状态时展开区更高，仍给列表留出最低高度。
    let with_error = narrow_overlay_layout(600.0, 66.0, 30.0);
    assert!(with_error.expanded_h >= layout.expanded_h);
    assert!(600.0 - with_error.expanded_h >= NARROW_MIN_LIST_H - 0.01);
}

#[test]
fn narrow_collapse_animation_eases_and_cross_fades() {
    assert_eq!(ease_in_out_cubic(0.0), 0.0);
    assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 1e-6);
    assert!((ease_in_out_cubic(1.0) - 1.0).abs() < 1e-6);
    let mut previous = 0.0;
    for step in 0..=20 {
        let value = ease_in_out_cubic(step as f32 / 20.0);
        assert!(value >= previous - 1e-6);
        previous = value;
    }
    let (expanded, compact) = narrow_collapse_layers(0.0);
    assert!((expanded - 1.0).abs() < 1e-6 && compact == 0.0);
    let (expanded, compact) = narrow_collapse_layers(1.0);
    assert!(expanded == 0.0 && (compact - 1.0).abs() < 1e-6);
    let (expanded, compact) = narrow_collapse_layers(0.5);
    assert!(expanded < 0.1 && compact > 0.0 && compact < 0.5);
    let layout = narrow_overlay_layout(600.0, 66.0, 0.0);
    assert_eq!(narrow_player_height(&layout, 0.0), layout.expanded_h);
    assert_eq!(narrow_player_height(&layout, 1.0), layout.collapsed_h);
    let mid = narrow_player_height(&layout, 0.5);
    assert!(mid > layout.collapsed_h && mid < layout.expanded_h);
}

#[test]
fn narrow_collapse_only_restores_when_scrolled_back_to_top() {
    // 展开态：离开顶部继续向下看（偏移 > 触发阈值、intent 为正）→ 收起。
    assert!(narrow_collapse_target(
        false,
        NARROW_COLLAPSE_TRIGGER + 1.0,
        4.0
    ));
    // 展开态：还在触发阈值内 / 反向滚动 / 静止 → 保持展开。
    assert!(!narrow_collapse_target(
        false,
        NARROW_COLLAPSE_TRIGGER - 1.0,
        4.0
    ));
    assert!(!narrow_collapse_target(false, 100.0, -4.0));
    assert!(!narrow_collapse_target(false, 100.0, 0.0));
    // 收起态：中途反向滚动但没有回到顶部 → 仍保持收起。
    assert!(narrow_collapse_target(true, 60.0, -4.0));
    // 收起态：滚回顶部且方向仍朝向顶部 → 还原。
    assert!(!narrow_collapse_target(true, NARROW_TOP_EPS - 0.1, -4.0));
    // 收起态：视口撑大导致短列表被夹到 0，但用户没有向顶部滚动 → 不弹开。
    assert!(narrow_collapse_target(true, 0.0, 0.0));
    // 收起态：已经在顶部仍继续下拉（短列表）→ 还原。
    assert!(!narrow_collapse_target(true, 0.0, -4.0));
    // 收起态：继续往下看 → 保持收起。
    assert!(narrow_collapse_target(true, 0.0, 4.0));
    // 非有限值不改变当前态。
    assert!(!narrow_collapse_target(false, f32::NAN, 4.0));
    assert!(narrow_collapse_target(true, 0.0, f32::NAN));
}

#[test]
fn narrow_compact_bar_puts_three_controls_on_the_right() {
    let bar = Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, NARROW_COMPACT_BAR_H));
    let controls = narrow_compact_controls(bar);
    assert_eq!(controls[0].width(), 36.0);
    assert_eq!(controls[1].width(), 40.0);
    assert_eq!(controls[2].width(), 36.0);
    for control in controls {
        assert_eq!(control.center().y, bar.center().y);
    }
    assert_eq!(controls[2].right(), bar.right() - 12.0);
    for pair in controls.windows(2) {
        assert_eq!(pair[1].left() - pair[0].right(), 4.0);
    }
    let info = narrow_compact_info_rect(bar);
    assert_eq!(info.left(), bar.left());
    assert!(info.right() <= controls[0].left() - 4.0 + 0.01);
    assert!(
        info.contains(Pos2::new(30.0, bar.center().y)),
        "封面区域可点击展开"
    );
}

#[test]
fn overlay_status_rows_no_longer_reserve_download_bar() {
    let (mut state, _) = harness();
    state.play(vec![track(7, 70, None)], 0);
    assert!(state.downloading());
    // 下载进度并入播放进度条的缓存段后，状态区不再为它留 28pt。
    assert_eq!(overlay_status_height(&state), 0.0);
}

#[test]
fn music_overlay_layouts_narrow_viewport() {
    let ctx = egui::Context::default();
    let (mut state, _) = harness();
    state.play(
        vec![track(1, 1, Some("one.mp3")), track(2, 2, Some("two.mp3"))],
        0,
    );
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(480.0, 800.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let events = show_overlay(ui, &mut state);
                assert!(events.is_empty());
            });
        },
    );
    output.textures_delta.clear();
    assert_eq!(state.current().map(|track| track.message_id), Some(1));
    assert!(state.overlay_open);
}

fn narrow_wheel_event(delta_y: f32) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: Vec2::new(0.0, delta_y),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Default::default(),
    }
}

fn run_narrow_overlay_frame(
    ctx: &egui::Context,
    state: &mut MusicPlayerState,
    events: Vec<egui::Event>,
    time: f64,
) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 800.0))),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = show_overlay(ui, state);
            });
        },
    );
    output.textures_delta.clear();
}

#[test]
fn narrow_overlay_scroll_collapses_and_restores_player() {
    let ctx = egui::Context::default();
    let (mut state, _) = harness();
    state.play(
        (0..40)
            .map(|index| track(index + 1, index as i64 + 10, Some("song.mp3")))
            .collect(),
        0,
    );
    assert!(state.overlay_open);
    let mut time = 0.0;
    let dt = 1.0 / 60.0;
    let mut step = |events: Vec<egui::Event>, state: &mut MusicPlayerState| {
        run_narrow_overlay_frame(&ctx, state, events, time);
        time += dt;
    };
    step(vec![], &mut state);
    // 指针落在展开态底部露出的播放列表区域。
    step(
        vec![egui::Event::PointerMoved(Pos2::new(180.0, 760.0))],
        &mut state,
    );
    for _ in 0..4 {
        step(vec![], &mut state);
    }
    assert_eq!(
        super::overlay_narrow::narrow_scroll_state(&ctx).map(|(collapsed, _)| collapsed),
        Some(false)
    );

    // 向上滚（内容上移）：列表偏移增加 → 顶部播放器收起成紧凑条。
    step(vec![narrow_wheel_event(-120.0)], &mut state);
    for _ in 0..24 {
        step(vec![], &mut state);
    }
    let (collapsed, offset) =
        super::overlay_narrow::narrow_scroll_state(&ctx).expect("应当记录窄屏滚动状态");
    assert!(collapsed, "向上滚动后顶部播放器应收起: offset={offset:?}");
    let offset = offset.expect("收起后应记录列表偏移");
    assert!(offset > 2.0, "列表应确实离开了顶部: offset={offset}");

    // 反向滚回一半（还没到顶部）：收起态不能立刻弹开。
    let half = (offset * 0.5).max(20.0);
    step(vec![narrow_wheel_event(half)], &mut state);
    for _ in 0..30 {
        step(vec![], &mut state);
    }
    let (collapsed_mid, offset_mid) =
        super::overlay_narrow::narrow_scroll_state(&ctx).expect("状态仍在");
    assert!(
        collapsed_mid,
        "只是往回滚、还没到顶部时顶部播放器应保持收起: offset={offset_mid:?}"
    );
    let offset_mid = offset_mid.unwrap_or(0.0);
    assert!(offset_mid > 1.0, "应停在中间位置: offset={offset_mid}");

    // 继续滚回列表顶部：顶部播放器还原。
    step(vec![narrow_wheel_event(offset_mid + 120.0)], &mut state);
    for _ in 0..40 {
        step(vec![], &mut state);
    }
    let (collapsed_top, offset_top) =
        super::overlay_narrow::narrow_scroll_state(&ctx).expect("状态仍在");
    assert!(
        !collapsed_top,
        "滚回顶部后顶部播放器应还原: offset={offset_top:?}"
    );

    // 重开覆盖层必须从展开态开始（新会话不复用上次的收起状态）。
    step(vec![narrow_wheel_event(-120.0)], &mut state);
    for _ in 0..24 {
        step(vec![], &mut state);
    }
    assert!(super::overlay_narrow::narrow_scroll_state(&ctx)
        .map(|(collapsed, _)| collapsed)
        .unwrap_or(false));
    state.close_overlay();
    state.open_overlay();
    step(vec![], &mut state);
    assert!(
        !super::overlay_narrow::narrow_scroll_state(&ctx)
            .map(|(collapsed, _)| collapsed)
            .unwrap_or(true),
        "重新打开覆盖层后应回到展开态"
    );
}

#[test]
fn music_entry_layouts_all_web_variants() {
    let ctx = egui::Context::default();
    let (mut state, _) = harness();
    state.play(vec![track(1, 1, Some("one.mp3"))], 0);
    state.close_overlay();
    for style in [
        MusicEntryStyle::Bare,
        MusicEntryStyle::Merged,
        MusicEntryStyle::Standalone,
    ] {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 640.0))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let events = show_entry(ui, &mut state, style);
                    assert!(events.is_empty());
                });
            },
        );
        output.textures_delta.clear();
        assert!(state.playing);
        assert_eq!(state.playlist.len(), 1);
    }
}

#[test]
fn overlay_time_matches_web_floor_format() {
    assert_eq!(overlay_time(0.0), "0:00");
    assert_eq!(overlay_time(59.9), "0:59");
    assert_eq!(overlay_time(60.0), "1:00");
    assert_eq!(overlay_time(125.8), "2:05");
}

#[test]
fn inline_play_keeps_overlay_closed_and_starts_queue() {
    let (mut state, _) = harness();
    state.play_inline(
        vec![track(1, 1, Some("one.mp3")), track(2, 2, Some("two.mp3"))],
        1,
    );
    assert!(!state.overlay_open);
    assert!(state.playing);
    assert_eq!(state.current().map(|track| track.message_id), Some(2));
    assert_eq!(state.playlist.len(), 2);
}

#[test]
fn replacing_chat_queue_preserves_current_playback() {
    let (mut state, fake) = harness();
    state.play_inline(
        vec![track(1, 1, Some("one.mp3")), track(2, 2, Some("two.mp3"))],
        0,
    );
    state.position = Duration::from_secs(1);
    let loads = fake.borrow().load_calls;
    state.replace_playlist(
        vec![
            track(1, 1, Some("one.mp3")),
            track(2, 2, Some("two.mp3")),
            track(3, 3, Some("three.mp3")),
        ],
        1,
    );
    assert_eq!(fake.borrow().load_calls, loads, "补齐队列不能重启后端");
    assert!(state.playing);
    assert_eq!(state.position, Duration::from_secs(1));
    assert_eq!(state.current().map(|track| track.message_id), Some(1));
    assert_eq!(state.playlist.len(), 3);
}

#[test]
fn remove_from_playlist_adjusts_current_and_closes_empty_queue() {
    let (mut state, _) = harness();
    state.play_inline(
        vec![
            track(1, 1, Some("one.mp3")),
            track(2, 2, Some("two.mp3")),
            track(3, 3, Some("three.mp3")),
        ],
        1,
    );
    state.remove_from_playlist(0);
    assert_eq!(state.current().map(|track| track.message_id), Some(2));
    // After removing the preceding row, current track 2 is now at index 0.
    state.remove_from_playlist(0);
    assert_eq!(state.current().map(|track| track.message_id), Some(3));
    state.remove_from_playlist(0);
    assert!(state.playlist.is_empty());
    assert!(state.current().is_none());
    assert!(!state.overlay_open);
}

#[test]
fn volume_and_repeat_preferences_reach_backend() {
    let (mut state, fake) = harness();
    state.set_volume(0.37);
    state.set_repeat(RepeatMode::Shuffle);
    assert_eq!(fake.borrow().volume, 0.37);
    assert_eq!(state.repeat, RepeatMode::Shuffle);
    state.toggle_mute();
    assert_eq!(fake.borrow().volume, 0.0);
    state.toggle_mute();
    assert_eq!(fake.borrow().volume, 0.37);
}

#[test]
fn music_overlay_layouts_empty_and_populated_playlists() {
    let ctx = egui::Context::default();
    let (mut state, _) = harness();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 640.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let events = show_overlay(ui, &mut state);
                assert!(events.is_empty());
            });
        },
    );
    output.textures_delta.clear();
    state.play(
        vec![track(1, 1, Some("one.mp3")), track(2, 2, Some("two.mp3"))],
        0,
    );
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 640.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = show_overlay(ui, &mut state);
            });
        },
    );
    output.textures_delta.clear();
    assert_eq!(state.current().map(|track| track.message_id), Some(1));
}

#[test]
fn repeat_cycles_in_reference_order() {
    let mode = RepeatMode::None;
    assert_eq!(mode.next(), RepeatMode::One);
    assert_eq!(mode.next().next(), RepeatMode::All);
    assert_eq!(mode.next().next().next(), RepeatMode::Shuffle);
    assert_eq!(mode.next().next().next().next(), RepeatMode::None);
}

#[test]
fn play_clamps_index_and_uses_decoded_duration() {
    let (mut state, fake) = harness();
    state.play(
        vec![track(1, 10, Some("one.mp3")), track(2, 20, Some("two.mp3"))],
        99,
    );
    assert_eq!(state.index, Some(1));
    assert!(state.playing);
    assert_eq!(state.duration, Duration::from_secs(4));
    assert_eq!(state.position, Duration::ZERO);
    assert_eq!(
        fake.borrow().loaded_path.as_deref(),
        Some(Path::new("two.mp3"))
    );
    assert!((fake.borrow().volume - 0.8).abs() < f32::EPSILON);
}

#[test]
fn empty_playlist_does_not_replace_current_queue() {
    let (mut state, fake) = harness();
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    state.play(Vec::new(), 0);
    assert_eq!(state.index, Some(0));
    assert_eq!(fake.borrow().load_calls, 1);
}

#[test]
fn pause_resume_and_mute_update_real_backend() {
    let (mut state, fake) = harness();
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    state.pause();
    assert!(!state.playing);
    assert!(fake.borrow().paused);
    state.resume();
    assert!(state.playing);
    assert!(!fake.borrow().paused);

    state.set_volume(0.35);
    assert_eq!(fake.borrow().volume, 0.35);
    state.toggle_mute();
    assert_eq!(state.volume, 0.0);
    assert_eq!(fake.borrow().volume, 0.0);
    state.toggle_mute();
    assert_eq!(state.volume, 0.35);
    assert_eq!(fake.borrow().volume, 0.35);
    state.set_volume(f32::NAN);
    assert_eq!(state.volume, 0.0);
    assert_eq!(fake.borrow().volume, 0.0);
}

#[test]
fn seek_moves_backend_both_directions() {
    let (mut state, fake) = harness();
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    state.seek(0.75);
    assert_eq!(state.position, Duration::from_secs(3));
    state.seek(0.25);
    assert_eq!(state.position, Duration::from_secs(1));
    assert_eq!(
        fake.borrow().seeks.as_slice(),
        &[Duration::from_secs(3), Duration::from_secs(1)]
    );
    assert!(state.playing);
    assert!(state.last_error.is_none());
}

#[test]
fn failed_seek_reports_error_without_stopping_playback() {
    let (mut state, fake) = harness();
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    fake.borrow_mut().fail_seek = true;
    state.seek(0.5);
    assert!(state.playing, "跳转失败不能把正在播放的曲目停掉");
    assert!(state.last_error.is_some());
    assert_eq!(state.position, Duration::ZERO, "失败时显示位置保持后端位置");
    assert!(matches!(
        state.drain_events().as_slice(),
        [MusicPlayerEvent::PlaybackError(_)]
    ));
    fake.borrow_mut().fail_seek = false;
    state.seek(0.5);
    assert_eq!(state.position, Duration::from_secs(2));
    assert!(state.last_error.is_none(), "成功跳转后清掉上一次的错误");
}

#[test]
fn seek_clamps_fraction_and_passes_duration_to_backend() {
    let (mut state, fake) = harness();
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    state.seek(0.5);
    assert_eq!(state.position, Duration::from_secs(2));
    assert_eq!(fake.borrow().seeks.as_slice(), &[Duration::from_secs(2)]);
    state.seek(9.0);
    assert_eq!(state.position, Duration::from_secs(4));
    state.seek(f32::NAN);
    assert_eq!(state.position, Duration::ZERO);
}

#[test]
fn sequential_next_stops_on_last_without_end_event() {
    let (mut state, fake) = harness();
    state.play(
        vec![track(1, 10, Some("one.mp3")), track(2, 20, Some("two.mp3"))],
        0,
    );
    state.next();
    assert_eq!(state.index, Some(1));
    state.next();
    assert_eq!(state.index, Some(1));
    assert!(!state.playing);
    assert_eq!(state.position, Duration::from_secs(4));
    assert!(!fake.borrow().active);
    assert!(state.tick().is_empty());
}

#[test]
fn repeat_all_next_and_prev_wrap() {
    let (mut state, _) = harness();
    state.repeat = RepeatMode::All;
    state.play(
        vec![track(1, 10, Some("one.mp3")), track(2, 20, Some("two.mp3"))],
        1,
    );
    state.next();
    assert_eq!(state.index, Some(0));
    state.prev();
    assert_eq!(state.index, Some(1));
    state.repeat = RepeatMode::None;
    state.select(0);
    state.prev();
    assert_eq!(state.index, Some(0));
}

#[test]
fn shuffle_never_chooses_current_track() {
    let (mut state, _) = harness();
    state.repeat = RepeatMode::Shuffle;
    let tracks = (1..=5)
        .map(|id| track(id, id as i64 * 10, Some("same.mp3")))
        .collect();
    state.play(tracks, 2);
    state.next();
    assert_ne!(state.index, Some(2));
    let after_next = state.index;
    state.prev();
    assert_ne!(state.index, after_next);
}

#[test]
fn download_wait_has_no_fake_playback_progress() {
    let (mut state, fake) = harness();
    state.play(vec![track(7, 70, None)], 0);
    assert!(state.downloading());
    assert!(!state.playing);
    assert!(state.autoplay_pending);
    assert_eq!(state.download_fraction(), None);
    assert!(state.set_download_progress(7, 25, 100));
    assert_eq!(state.download_fraction(), Some(0.25));
    assert!(!state.set_download_progress(8, 50, 100));
    assert!(state.set_download_progress(7, 200, 100));
    assert_eq!(state.download_fraction(), Some(1.0));

    state.toggle_play();
    state.tick();
    assert_eq!(fake.borrow().load_calls, 0);
    assert_eq!(state.position, Duration::ZERO);
    assert!(state.downloading());
}

#[test]
fn buffered_fraction_tracks_download_then_local_file() {
    let (mut state, _) = harness();
    state.play(vec![track(7, 70, None)], 0);
    // 还没有真实进度：缓存段不画，不伪造百分比。
    assert_eq!(state.buffered_fraction(), 0.0);
    assert!(state.set_download_progress(7, 25, 100));
    assert!((state.buffered_fraction() - 0.25).abs() < 1e-6);
    // 下载完成：本地文件整首可秒跳，缓存段铺满轨道。
    assert!(state.on_file_downloaded(7, "seven.mp3"));
    assert_eq!(state.buffered_fraction(), 1.0);
    // 没有当前曲目时不画缓存段。
    state.close();
    assert_eq!(state.buffered_fraction(), 0.0);
}

#[test]
fn file_ready_autoplays_only_current_waiting_track() {
    let (mut state, fake) = harness();
    state.play(vec![track(1, 10, None), track(2, 20, None)], 0);
    state.next();
    assert_eq!(state.download.unwrap().file_id, 2);
    assert!(state.on_file_downloaded(1, "one.mp3"));
    assert_eq!(fake.borrow().load_calls, 0);
    assert_eq!(state.download.unwrap().file_id, 2);
    assert!(state.on_file_downloaded(2, "two.mp3"));
    assert!(!state.downloading());
    assert!(state.playing);
    assert_eq!(fake.borrow().load_calls, 1);
    assert_eq!(
        fake.borrow().loaded_path.as_deref(),
        Some(Path::new("two.mp3"))
    );

    // 重复完成回调只刷新路径，不重新 load。
    assert!(state.on_file_downloaded(2, "two-again.mp3"));
    assert_eq!(fake.borrow().load_calls, 1);
    assert!(!state.on_file_downloaded(999, "missing.mp3"));
    assert!(!state.on_file_downloaded(0, "invalid.mp3"));
}

#[test]
fn download_failure_clears_wait_and_reports_error() {
    let (mut state, _) = harness();
    state.play(vec![track(3, 30, None)], 0);
    assert!(state.on_download_failed(3));
    assert!(!state.downloading());
    assert!(!state.playing);
    let events = state.tick();
    assert!(matches!(
        events.as_slice(),
        [MusicPlayerEvent::PlaybackError(_)]
    ));
    assert!(!state.on_download_failed(4));
}

#[test]
fn natural_end_emits_once_then_advances() {
    let (mut state, fake) = harness();
    state.play(
        vec![track(1, 10, Some("one.mp3")), track(2, 20, Some("two.mp3"))],
        0,
    );
    fake.borrow_mut().finished = true;
    let events = state.tick();
    assert_eq!(
        events,
        vec![MusicPlayerEvent::TrackEnded {
            index: 0,
            file_id: 1,
            message_id: 10,
        }]
    );
    assert_eq!(state.index, Some(1));
    assert!(state.playing);
    assert!(state.tick().is_empty());
}

#[test]
fn repeat_one_restarts_same_track_after_end_event() {
    let (mut state, fake) = harness();
    state.repeat = RepeatMode::One;
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    fake.borrow_mut().finished = true;
    let events = state.tick();
    assert_eq!(events.len(), 1);
    assert!(matches!(events[0], MusicPlayerEvent::TrackEnded { .. }));
    assert_eq!(state.index, Some(0));
    assert_eq!(state.position, Duration::ZERO);
    assert_eq!(fake.borrow().load_calls, 2);
    assert!(state.tick().is_empty());
}

#[test]
fn sequential_end_after_last_track_stops_at_duration() {
    let (mut state, fake) = harness();
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    fake.borrow_mut().finished = true;
    let events = state.tick();
    assert_eq!(events.len(), 1);
    assert!(!state.playing);
    assert_eq!(state.position, Duration::from_secs(4));
    assert!(!fake.borrow().active);
    assert!(state.tick().is_empty());
}

#[test]
fn missing_file_without_file_id_reports_error() {
    let (mut state, fake) = harness();
    state.play(vec![track(0, 10, None)], 0);
    assert!(!state.playing);
    assert_eq!(fake.borrow().load_calls, 0);
    assert!(state.last_error.is_some());
    assert!(matches!(
        state.tick().as_slice(),
        [MusicPlayerEvent::PlaybackError(_)]
    ));
}

#[test]
fn load_error_is_surfaced_and_does_not_claim_playback() {
    let (mut state, fake) = harness();
    fake.borrow_mut().fail_load = true;
    state.play(vec![track(1, 10, Some("broken.mp3"))], 0);
    assert!(!state.playing);
    assert!(!state.ended_armed);
    assert!(matches!(
        state.tick().as_slice(),
        [MusicPlayerEvent::PlaybackError(_)]
    ));
}

#[test]
fn close_clears_queue_but_preserves_volume_and_repeat() {
    let (mut state, _) = harness();
    state.set_volume(0.42);
    state.repeat = RepeatMode::All;
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    state.close();
    assert!(state.playlist.is_empty());
    assert!(state.index.is_none());
    assert!(!state.playing);
    assert_eq!(state.volume, 0.42);
    assert_eq!(state.repeat, RepeatMode::All);
    assert_eq!(state.duration, Duration::ZERO);
    assert!(state.tick().is_empty());
}

#[test]
fn dismiss_overlay_stops_clears_and_hides() {
    let (mut state, fake) = harness();
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    assert!(state.overlay_open);
    assert!(state.playing);
    state.dismiss_overlay();
    // 覆盖层真正隐藏：ui_bridge 下一帧只 tick、不再绘制 overlay（真实 TDLib
    assert!(!state.overlay_open);
    assert!(state.playlist.is_empty());
    assert!(state.index.is_none());
    assert!(!state.playing);
    assert!(!fake.borrow().active);
    // 关闭后可见性保持关闭，直到显式重新打开。
    state.tick();
    assert!(!state.overlay_open);
    state.open_overlay();
    assert!(state.overlay_open);
}

#[test]
fn close_overlay_hides_without_clearing_queue() {
    let (mut state, fake) = harness();
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    state.close_overlay();
    // 收起覆盖层只改可见性，与队列/播放解耦。
    assert!(!state.overlay_open);
    assert_eq!(state.playlist.len(), 1);
    assert!(state.playing);
    assert!(fake.borrow().active);
    state.open_overlay();
    assert!(state.overlay_open);
}

#[test]
fn escape_hides_overlay_and_keeps_queue() {
    let ctx = egui::Context::default();
    let (mut state, _) = harness();
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 640.0))),
        ..Default::default()
    };
    input.events.push(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: Some(egui::Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    let mut output = ctx.run_ui(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = show_overlay(ui, &mut state);
        });
    });
    output.textures_delta.clear();
    assert!(!state.overlay_open, "Esc 必须真正收起覆盖层");
    assert_eq!(state.playlist.len(), 1, "收起覆盖层不能清空 Web 式播放队列");
    assert!(state.playing, "收起覆盖层后音乐继续播放");
}

#[test]
fn slider_geometry_handles_zero_and_full_ratios() {
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(240.0, 20.0));
    let zero = slider_geometry(rect, 0.0, 0.0, 5.0, 1.0, 5.0);
    assert_eq!(zero.played.width(), 0.0, "ratio=0 不能有已播放段");
    assert_eq!(zero.buffered.width(), 0.0, "buffered=0 不能有缓存段");
    assert!(rect.contains_rect(zero.track), "轨道不能越出画布");
    let knob = zero.knob_center.expect("overlay 的静态圆点必须存在");
    assert!(zero.track.contains(knob));
    let full = slider_geometry(rect, 1.0, 1.0, 5.0, 1.0, 5.0);
    assert_eq!(full.played, full.track, "ratio=1 时已播放段铺满轨道");
    assert_eq!(full.buffered, full.track);
    assert!(full.track.contains(full.knob_center.unwrap()));
}

#[test]
fn slider_geometry_clamps_buffered_and_never_overflows() {
    let rect = Rect::from_min_size(Pos2::new(10.0, 40.0), Vec2::new(180.0, 14.0));
    for ratio in [0.0, 0.5, 1.0] {
        for buffered in [-5.0, 0.0, 0.333, 1.0, 9.0, f32::NAN, f32::INFINITY] {
            let geometry = slider_geometry(rect, ratio, buffered, 4.0, 0.5, 4.0);
            assert!(rect.contains_rect(geometry.track), "轨道不能越界");
            assert!(
                geometry.track.contains_rect(geometry.played),
                "已播放段必须在轨道内"
            );
            assert!(
                geometry.track.contains_rect(geometry.buffered),
                "缓存段必须在轨道内"
            );
            // SmoothSlider：缓存段不短于播放进度。
            assert!(geometry.buffered.width() >= geometry.played.width());
            if let Some(center) = geometry.knob_center {
                assert!((center.y - rect.center().y).abs() < 0.01);
                let outer = geometry.knob_radius + geometry.knob_ring;
                assert!(
                    outer <= rect.height() * 0.5 + 0.01,
                    "圆点连白环都不能糊出画布"
                );
            }
        }
    }
    // 极窄轨道不能因为 clamp 的 min > max 直接 panic。
    let narrow = Rect::from_min_size(Pos2::ZERO, Vec2::new(3.0, 9.0));
    let geometry = slider_geometry(narrow, 0.5, 0.5, 2.0, 1.0, 4.0);
    assert!(geometry.knob_center.is_some());
    assert!(narrow.contains_rect(geometry.track));
}

#[test]
fn paint_slider_handles_edge_values_without_panicking() {
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let rect = Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(200.0, 20.0));
            for (ratio, buffered) in [
                (0.0, 0.0),
                (1.0, 1.0),
                (0.5, f32::NAN),
                (2.0, 3.0),
                (-1.0, -1.0),
            ] {
                paint_slider(ui, rect, ratio, buffered, theme::brand(), 5.0, 1.0, 5.0);
            }
        });
    });
    output.textures_delta.clear();
}

/// 独立卡（联系人页页脚用的 Standalone）的进度条轨道必须左右贴齐卡片左右、
/// 底边贴卡片底边；Bare（消息顶部）/ Merged（会话列表顶部卡）保持原来的 12pt 内缩。
#[test]
fn standalone_entry_track_spans_card_edges_while_other_styles_keep_insets() {
    let card = Rect::from_min_size(Pos2::new(40.0, 100.0), Vec2::new(320.0, 38.0));
    let standalone = entry_track_rect(card, MusicEntryStyle::Standalone);
    assert_eq!(standalone.left(), card.left(), "轨道起点必须 = 卡片左边");
    assert_eq!(standalone.right(), card.right(), "轨道终点必须 = 卡片右边");
    assert_eq!(standalone.bottom(), card.bottom(), "轨道底边贴卡片底边");
    assert!((standalone.height() - STANDALONE_TRACK_H).abs() < 0.001);

    // 满宽热区：与轨道同宽，仍在卡片内（不越出底边）。
    let hit = entry_hit_rect(card, MusicEntryStyle::Standalone);
    assert_eq!(hit.left(), card.left());
    assert_eq!(hit.right(), card.right());
    assert_eq!(hit.bottom(), card.bottom());
    assert!(hit.top() >= card.top());
    assert!(hit.height() >= 8.0, "细轨道仍要有足够高的命中区");

    // Bare / Merged 不回归：轨道 x 仍是卡片左右各缩 12pt，命中区仍是原定位盒。
    for style in [MusicEntryStyle::Bare, MusicEntryStyle::Merged] {
        let track = entry_track_rect(card, style);
        assert_eq!(track.left(), card.left() + 12.0);
        assert_eq!(track.right(), card.right() - 12.0);
        assert_eq!(track.bottom(), card.bottom());
        let hit = entry_hit_rect(card, style);
        assert_eq!(hit.left(), track.left());
        assert_eq!(hit.width(), track.width());
        assert_eq!(hit.height(), 9.0);
    }
}

/// 贴底满宽进度条的几何：底边固定、左右满宽，hover 只向上加高；圆点（含白环与投影）
/// 不越出卡片底边与左右；极端比例 / NaN 不产生负宽或越界。
#[test]
fn flush_slider_track_sticks_to_card_bottom_and_edges() {
    let card = Rect::from_min_size(Pos2::new(40.0, 100.0), Vec2::new(320.0, 38.0));
    let strip = Rect::from_min_max(
        Pos2::new(card.left(), card.bottom() - STANDALONE_TRACK_H),
        Pos2::new(card.right(), card.bottom()),
    );
    let rest = flush_slider_geometry(strip, 0.4, 0.7, STANDALONE_TRACK_H, 0.0, 0.0);
    assert_eq!(rest.track.left(), card.left());
    assert_eq!(rest.track.right(), card.right());
    assert_eq!(rest.track.bottom(), card.bottom());
    assert!(rest.knob_center.is_none(), "静息态不画圆点");
    assert!((rest.played.width() - rest.track.width() * 0.4).abs() < 0.01);
    assert!((rest.buffered.width() - rest.track.width() * 0.7).abs() < 0.01);
    assert!(rest.buffered.width() >= rest.played.width());

    let hovered = flush_slider_geometry(strip, 0.4, 1.0, STANDALONE_TRACK_H, 1.0, 3.4);
    assert_eq!(hovered.track.left(), card.left());
    assert_eq!(hovered.track.right(), card.right());
    assert_eq!(
        hovered.track.bottom(),
        card.bottom(),
        "hover 加高只能向上，底边保持贴卡片底边"
    );
    assert!(hovered.track.height() > rest.track.height());
    assert_eq!(hovered.buffered, hovered.track, "缓冲铺满时与轨道重合");
    let center = hovered.knob_center.expect("hover 必须显示圆点");
    let outer = hovered.knob_radius + hovered.knob_ring + 0.5;
    assert!(
        center.x - outer >= card.left() - 0.01,
        "圆点不能越出卡片左边"
    );
    assert!(
        center.x + outer <= card.right() + 0.01,
        "圆点不能越出卡片右边"
    );
    assert!(
        center.y + outer <= card.bottom() + 0.01,
        "圆点含白环与投影必须收在卡片底边以内"
    );
    assert!(center.y - outer >= card.top(), "圆点不能越出卡片顶边");

    for ratio in [f32::NAN, f32::INFINITY, -1.0, 0.0, 0.001, 0.5, 1.0, 2.0] {
        for buffered in [-3.0, f32::NAN, 0.0, 0.42, 1.0, 9.0] {
            let g = flush_slider_geometry(strip, ratio, buffered, STANDALONE_TRACK_H, 0.5, 3.4);
            assert!(g.track.left() >= card.left() - 0.01);
            assert!(g.track.right() <= card.right() + 0.01);
            assert!(g.track.bottom() <= card.bottom() + 0.01);
            assert!(g.played.width() >= 0.0);
            assert!(g.played.width() <= g.track.width() + 0.01);
            assert!(g.buffered.width() >= g.played.width() - 0.01);
            assert!(g.buffered.width() <= g.track.width() + 0.01);
        }
    }
}

/// 贴底满宽进度条的色带（轨道底 / 缓冲段 / 已播放段）必须整块收在卡片左右与底边之内：
/// 底部圆角由绘制时裁切，不会出现越出卡片的方角色块。
#[test]
fn paint_flush_slider_stays_inside_card_edges() {
    let ctx = egui::Context::default();
    let card = Rect::from_min_max(Pos2::new(100.0, 200.0), Pos2::new(460.0, 238.0));
    let strip = Rect::from_min_max(
        Pos2::new(card.left(), card.bottom() - STANDALONE_TRACK_H),
        Pos2::new(card.right(), card.bottom()),
    );
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 480.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for (ratio, buffered, hover) in [
                    (0.0, 0.0, 0.0),
                    (0.5, 0.75, 0.0),
                    (1.0, 1.0, 0.0),
                    (0.42, f32::NAN, 0.5),
                    (2.0, 3.0, 1.0),
                    (-1.0, -1.0, 1.0),
                ] {
                    paint_flush_slider(
                        ui,
                        strip,
                        ratio,
                        buffered,
                        theme::brand(),
                        STANDALONE_TRACK_H,
                        hover,
                        3.4 * hover,
                        STANDALONE_RADIUS,
                    );
                }
            });
        },
    );
    let mut meshes = 0;
    for clipped in &output.shapes {
        if let egui::Shape::Mesh(mesh) = &clipped.shape {
            let bounds = mesh.calc_bounds();
            assert!(
                bounds.min.x >= card.left() - 0.01 && bounds.max.x <= card.right() + 0.01,
                "进度色带越出卡片左右: {bounds:?} card={card:?}"
            );
            assert!(
                bounds.min.y >= card.top() - 0.01 && bounds.max.y <= card.bottom() + 0.01,
                "进度色带越出卡片上下: {bounds:?} card={card:?}"
            );
            meshes += 1;
        }
    }
    assert!(
        meshes >= 6,
        "轨道底 / 缓冲段 / 已播放段都应绘制为裁切后的色带，实际 {meshes} 个 mesh"
    );
    output.textures_delta.clear();
}

#[test]
fn volume_popup_sits_on_button_and_zone_bridges_gap() {
    let button = Rect::from_center_size(Pos2::new(120.0, 300.0), Vec2::splat(40.0));
    let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 600.0));
    let popup = volume_popup_rect(button, Vec2::new(VOLUME_POPUP_W, VOLUME_POPUP_H), bounds);
    assert!((popup.bottom() - button.top()).abs() < 0.01);
    assert!(popup.left() >= bounds.left() + 8.0 - 0.01);
    assert!(popup.right() <= bounds.right() - 8.0 + 0.01);
    let zone = volume_hover_zone(button, popup);
    assert!(zone.contains(Pos2::new(button.center().x, button.top() - 1.0)));
    assert!(zone.contains(button.center()));
    assert!(zone.contains(popup.center()));
    assert!(!zone.contains(Pos2::new(button.center().x, button.bottom() + 30.0)));
    let floating = popup.translate(Vec2::new(0.0, -5.0));
    let zone = volume_hover_zone(button, floating);
    assert!(zone.contains(Pos2::new(button.center().x, button.top() - 3.0)));
}

#[test]
fn overlay_playlist_reverses_rows_and_selects_real_index() {
    let (mut state, fake) = harness();
    state.play(
        vec![
            track(1, 10, Some("one.mp3")),
            track(2, 20, Some("two.mp3")),
            track(3, 30, Some("three.mp3")),
        ],
        0,
    );
    // 倒序显示：第 0 行是队列末尾（最新）的曲目，最后一行才是第一首。
    let rows: Vec<usize> = (0..state.playlist.len())
        .filter_map(|row| playlist_row_index(row, state.playlist.len()))
        .collect();
    assert_eq!(rows, vec![2, 1, 0]);
    // 点击第 1 行 → 映射回真实下标 1，应该播 title-20 而不是第一首。
    let picked = playlist_row_index(1, state.playlist.len()).expect("第 1 行必须有对应曲目");
    state.select(picked);
    assert_eq!(state.index, Some(1));
    assert_eq!(
        state.current().map(|track| track.title.as_str()),
        Some("title-20")
    );
    assert_eq!(
        fake.borrow().loaded_path.as_deref(),
        Some(Path::new("two.mp3"))
    );
    assert!(state.playing);
    // 越界行不映射任何曲目。
    assert_eq!(playlist_row_index(3, state.playlist.len()), None);
}

/// 假的 TDLib 字节源：只关心「头部缓冲等到了没有」和「有没有被取消」。
struct FakeSource {
    len: u64,
    head_fails: bool,
    /// 头部缓冲一直阻塞，直到被取消（模拟慢网络下切歌）。
    head_blocks: bool,
    cancelled: AtomicBool,
}

impl FakeSource {
    fn new(len: u64, head_fails: bool) -> Self {
        Self {
            len,
            head_fails,
            head_blocks: false,
            cancelled: AtomicBool::new(false),
        }
    }

    fn blocking(len: u64) -> Self {
        Self {
            head_blocks: true,
            ..Self::new(len, false)
        }
    }
}

impl ByteSource for FakeSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, SourceError> {
        if buf.is_empty() || offset >= self.len {
            return Ok(0);
        }
        buf[0] = 0;
        Ok(1)
    }

    fn wait_range(&self, _offset: u64, _len: u64) -> Result<(), SourceError> {
        if self.head_fails {
            return Err(SourceError::Failed("head timed out".into()));
        }
        while self.head_blocks && !self.cancelled.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        if self.head_blocks {
            return Err(SourceError::Cancelled);
        }
        Ok(())
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
}

/// 注入一个固定返回同一个源的流式工厂。
fn install_stream(state: &mut MusicPlayerState, source: Arc<FakeSource>) {
    state.set_stream_factory(Box::new(move |_, _| {
        Arc::clone(&source) as Arc<dyn ByteSource>
    }));
}

/// 头部缓冲在后台线程完成，轮询 tick 直到流式解码真的开始（最多约 2 秒）。
fn pump_until_stream(state: &mut MusicPlayerState, fake: &Arc<Mutex<FakeBackend>>) {
    for _ in 0..1000 {
        if fake.borrow().load_stream_calls > 0 {
            return;
        }
        state.tick();
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn streaming_starts_before_the_whole_file_downloads() {
    let (mut state, fake) = harness();
    let source = Arc::new(FakeSource::new(4096, false));
    install_stream(&mut state, Arc::clone(&source));

    state.play(vec![track(7, 70, None)], 0);
    // 头部缓冲中：仍算「加载中」，但已经不再排整文件下载。
    assert!(state.downloading());
    assert!(state.download.is_none());
    assert!(!state.playing);

    pump_until_stream(&mut state, &fake);
    assert_eq!(fake.borrow().load_stream_calls, 1);
    assert!(state.download.is_none(), "流式起播后不应回退到整文件下载");
    assert!(state.playing);
    assert!(state.ended_armed);
}

#[test]
fn pausing_a_streaming_track_does_not_restart_it() {
    let (mut state, fake) = harness();
    let source = Arc::new(FakeSource::new(4096, false));
    install_stream(&mut state, Arc::clone(&source));
    state.play(vec![track(7, 70, None)], 0);
    pump_until_stream(&mut state, &fake);
    assert!(state.playing);

    state.toggle_play();
    assert!(!state.playing);
    assert!(fake.borrow().paused);
    assert_eq!(fake.borrow().load_stream_calls, 1);
    state.tick();
    assert_eq!(fake.borrow().load_stream_calls, 1);

    state.toggle_play();
    assert!(state.playing);
    assert_eq!(fake.borrow().load_stream_calls, 1);
}

#[test]
fn head_buffer_failure_falls_back_to_full_download() {
    let (mut state, fake) = harness();
    let source = Arc::new(FakeSource::new(4096, true));
    install_stream(&mut state, Arc::clone(&source));
    state.play(vec![track(7, 70, None)], 0);

    for _ in 0..1000 {
        state.tick();
        if state.download.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    // 流式失败不能静默：退回整文件下载，下载完成后照常自动开播。
    assert!(state.download.is_some());
    assert!(state.autoplay_pending);
    assert_eq!(fake.borrow().load_stream_calls, 0);
}

#[test]
fn switching_track_starts_a_second_stream() {
    let (mut state, fake) = harness();
    let created: Arc<Mutex<Vec<Arc<FakeSource>>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&created);
    state.set_stream_factory(Box::new(move |_, _| {
        let source = Arc::new(FakeSource::new(4096, false));
        sink.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(Arc::clone(&source));
        source as Arc<dyn ByteSource>
    }));
    state.play(vec![track(7, 70, None), track(8, 80, None)], 0);
    pump_until_stream(&mut state, &fake);
    assert_eq!(fake.borrow().load_stream_calls, 1);
    state.select(1);
    for _ in 0..1000 {
        if fake.borrow().load_stream_calls == 2 {
            break;
        }
        state.tick();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(fake.borrow().load_stream_calls, 2);
    assert_eq!(state.index, Some(1));
    assert_eq!(
        created
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .len(),
        2
    );
}

fn run_entry_frame(
    ctx: &egui::Context,
    state: &mut MusicPlayerState,
    events: Vec<egui::Event>,
    time: f64,
) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 120.0))),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                // 固定入口矩形，命中区与轨道位置可推算（见 entry_drag_release_commits_seek）。
                let entry_rect = Rect::from_min_size(Pos2::new(8.0, 8.0), Vec2::new(360.0, 44.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(entry_rect));
                let _ = show_entry(&mut child, state, MusicEntryStyle::Bare);
            });
        },
    );
    output.textures_delta.clear();
}

fn run_overlay_frame(
    ctx: &egui::Context,
    state: &mut MusicPlayerState,
    events: Vec<egui::Event>,
    time: f64,
) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 640.0))),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = show_overlay(ui, state);
            });
        },
    );
    output.textures_delta.clear();
}

/// 一次真实指针序列：移动 → 按下 → 拖到目标 → 松手。
fn drag_frames(
    ctx: &egui::Context,
    state: &mut MusicPlayerState,
    from: Pos2,
    to: Pos2,
    run: fn(&egui::Context, &mut MusicPlayerState, Vec<egui::Event>, f64),
) {
    run(ctx, state, vec![], 0.0);
    run(ctx, state, vec![egui::Event::PointerMoved(from)], 0.1);
    run(
        ctx,
        state,
        vec![egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        }],
        0.2,
    );
    run(ctx, state, vec![egui::Event::PointerMoved(to)], 0.3);
    run(ctx, state, vec![egui::Event::PointerMoved(to)], 0.4);
    run(
        ctx,
        state,
        vec![egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }],
        0.5,
    );
    run(ctx, state, vec![], 0.6);
}

/// 指针映射的边界：越界收敛到端点，NaN / 零宽轨道不产生 inf。
#[test]
fn scrub_ratio_maps_pointer_to_track() {
    let track = Rect::from_min_size(Pos2::new(100.0, 0.0), Vec2::new(200.0, 4.0));
    assert!(ratio_at_x(track, 100.0).abs() < 1e-6);
    assert!((ratio_at_x(track, 300.0) - 1.0).abs() < 1e-6);
    assert!((ratio_at_x(track, 200.0) - 0.5).abs() < 1e-6);
    assert!(ratio_at_x(track, -50.0).abs() < 1e-6);
    assert!((ratio_at_x(track, 900.0) - 1.0).abs() < 1e-6);
    assert_eq!(ratio_at_x(track, f32::NAN), 0.0);
    assert_eq!(ratio_at_x(Rect::NOTHING, 10.0), 0.0);
}

/// 拖动预览必须以 `Option<f32>` 整体存取：egui 的临时数据按「id XOR 类型 id」做 key，
#[test]
fn scrub_preview_roundtrips_through_temp_data() {
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let id = egui::Id::unique("scrub-roundtrip");
            assert_eq!(load_scrub_preview(ui, id), None);
            store_scrub_preview(ui, id, Some(0.42));
            assert_eq!(load_scrub_preview(ui, id), Some(0.42));
            store_scrub_preview(ui, id, None);
            assert_eq!(load_scrub_preview(ui, id), None);
        });
    });
    output.textures_delta.clear();
}

/// 消息卡片的紧凑入口：按住拖到目标位置再松手，必须把 seek 真正下发到后端。
#[test]
fn entry_drag_release_commits_seek() {
    let ctx = egui::Context::default();
    let (mut state, fake) = harness();
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    assert!(state.playing);
    // 入口占 (8,8)-(368,52)：命中区 y 43..52，轨道 x 20..356。
    drag_frames(
        &ctx,
        &mut state,
        Pos2::new(300.0, 47.0),
        Pos2::new(100.0, 47.0),
        run_entry_frame,
    );
    let seeks = fake.borrow().seeks.clone();
    assert_eq!(seeks.len(), 1, "松手后必须提交一次 seek: {seeks:?}");
    let expected = (100.0 - 20.0) / 336.0 * 4.0;
    assert!(
        (seeks[0].as_secs_f32() - expected).abs() < 0.02,
        "seek={:?}",
        seeks[0]
    );
}

/// Standalone 入口帧：固定入口矩形 8..368 宽。卡片左右 = 18..358（外框收缩 10pt 边距）、
/// 卡片 y = 12..50（show_entry 自己 add_space(4) 后 38 高），轨道贴底满宽 x 18..358。
fn run_standalone_entry_frame(
    ctx: &egui::Context,
    state: &mut MusicPlayerState,
    events: Vec<egui::Event>,
    time: f64,
) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 120.0))),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let host = Rect::from_min_size(Pos2::new(8.0, 8.0), Vec2::new(360.0, 60.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(host));
                let _ = show_entry(&mut child, state, MusicEntryStyle::Standalone);
            });
        },
    );
    output.textures_delta.clear();
}

/// Standalone 入口的进度拖动：热区与轨道满宽贴卡片左右（18..358），指针落点按新轨道
/// 映射比例，松手提交 seek；旧的 8pt 内缩轨道会算成另一个值。
#[test]
fn standalone_entry_drag_uses_full_card_width() {
    let ctx = egui::Context::default();
    let (mut state, fake) = harness();
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    assert!(state.playing);
    drag_frames(
        &ctx,
        &mut state,
        Pos2::new(350.0, 46.0),
        Pos2::new(30.0, 46.0),
        run_standalone_entry_frame,
    );
    let seeks = fake.borrow().seeks.clone();
    assert_eq!(seeks.len(), 1, "松手后必须提交一次 seek: {seeks:?}");
    let expected = (30.0 - 18.0) / 340.0 * 4.0;
    assert!(
        (seeks[0].as_secs_f32() - expected).abs() < 0.015,
        "seek={:?} expected={expected}",
        seeks[0]
    );
    // 旧轨道（x 24..352）会得到 (30-24)/328*4 ≈ 0.073，必须与新值明显区分。
    let legacy = (30.0 - 24.0) / 328.0 * 4.0;
    assert!((expected - legacy).abs() > 0.04);
}

/// 联系人页真实布局（headless egui）：联系人卡在上、音乐入口在下（可见页底），
/// 入口在联系人卡之后绘制；音乐卡与联系人卡左右边线对齐，底边距页底 8pt。
#[test]
fn contacts_page_draws_music_entry_below_the_contacts_card() {
    let ctx = egui::Context::default();
    let (mut state, _) = harness();
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    state.close_overlay();
    let contacts = vec![crate::store::models::ContactItem {
        id: 7,
        name: "林晚".to_owned(),
        status: "在线".to_owned(),
        online: true,
        ..Default::default()
    }];
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 640.0));
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    let outcome =
                        crate::ui::pages::contacts::contacts_list(ui, &contacts, Some(&mut state));
                    assert!(outcome.music_events.is_empty());
                    assert!(outcome.clicked.is_none());
                });
        },
    );
    let mut contacts_card: Option<(usize, Rect)> = None;
    let mut music_card: Option<(usize, Rect)> = None;
    for (index, clipped) in output.shapes.iter().enumerate() {
        let egui::Shape::Rect(rect) = &clipped.shape else {
            continue;
        };
        if rect.corner_radius == egui::CornerRadius::same(20) && rect.stroke.width > 0.0 {
            contacts_card = Some((index, rect.rect));
        }
        if rect.corner_radius == egui::CornerRadius::same(STANDALONE_RADIUS as u8)
            && rect.fill == theme::glass_surface()
            && rect.stroke.width == 0.0
            && rect.rect.width() > 100.0
        {
            music_card = Some((index, rect.rect));
        }
    }
    let (contacts_index, contacts_rect) = contacts_card.expect("应画出联系人卡");
    let (music_index, music_rect) = music_card.expect("应画出音乐入口卡");
    assert!(
        music_index > contacts_index,
        "音乐入口必须在联系人卡之后绘制（列表下方），而不是页头与列表之间"
    );
    assert!(
        music_rect.top() > contacts_rect.bottom() + 1.0,
        "音乐入口应在联系人卡下方: contacts={contacts_rect:?} music={music_rect:?}"
    );
    assert!(
        (music_rect.left() - contacts_rect.left()).abs() < 0.01
            && (music_rect.right() - contacts_rect.right()).abs() < 0.01,
        "音乐卡左右边线应与联系人卡对齐: contacts={contacts_rect:?} music={music_rect:?}"
    );
    assert!(
        (music_rect.left() - 10.0).abs() < 0.01 && (music_rect.right() - 410.0).abs() < 0.01,
        "音乐卡应按 STANDALONE_INSET 与联系人卡的 SIDE_MARGIN 同样内收 10pt: {music_rect:?}"
    );
    assert!(
        (music_rect.bottom() - (screen.bottom() - 8.0)).abs() < 0.01,
        "音乐卡应固定在可见页底（距页底 8pt）: {music_rect:?}"
    );
    output.textures_delta.clear();
}

#[test]
fn overlay_drag_release_commits_seek() {
    let ctx = egui::Context::default();
    let (mut state, fake) = harness();
    state.play(vec![track(1, 10, Some("one.mp3"))], 0);
    // 900x640 时左栏进度条矩形 x 88..392、y 428.5..448.5。
    drag_frames(
        &ctx,
        &mut state,
        Pos2::new(300.0, 438.0),
        Pos2::new(150.0, 438.0),
        run_overlay_frame,
    );
    let seeks = fake.borrow().seeks.clone();
    assert_eq!(seeks.len(), 1, "overlay 松手后必须提交一次 seek: {seeks:?}");
    let expected = (150.0 - 88.0) / 304.0 * 4.0;
    assert!(
        (seeks[0].as_secs_f32() - expected).abs() < 0.02,
        "seek={:?}",
        seeks[0]
    );
}

#[test]
fn switching_track_cancels_a_pending_stream() {
    let (mut state, fake) = harness();
    let slow = Arc::new(FakeSource::blocking(4096));
    install_stream(&mut state, Arc::clone(&slow));
    state.play(vec![track(7, 70, None), track(8, 80, None)], 0);
    // 头部缓冲一直等不到：还在等，没有开始解码。
    state.tick();
    assert_eq!(fake.borrow().load_stream_calls, 0);
    state.select(1);
    // 切歌必须取消旧流，否则它会继续占着 TDLib 的单一下载窗口。
    assert!(slow.cancelled.load(Ordering::SeqCst));
    // 收尾：把新起的流也停掉，避免后台线程一直阻塞到进程结束。
    state.stop();
}

/// 跑一帧 overlay，返回本帧产生的事件。
fn overlay_events_frame(
    ctx: &egui::Context,
    state: &mut MusicPlayerState,
    events: Vec<egui::Event>,
    time: f64,
) -> Vec<MusicPlayerEvent> {
    let mut produced = Vec::new();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 640.0))),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                produced = show_overlay(ui, state);
            });
        },
    );
    output.textures_delta.clear();
    produced
}

/// 播放器是 egui::Modal，右键菜单必须画在它之上并能收到点击
/// （Modal 的全屏 backdrop 会把 Foreground 菜单压在下面、吞掉点击）。
#[test]
fn track_menu_opens_above_player_and_accepts_clicks() {
    let ctx = egui::Context::default();
    let (mut state, _) = harness();
    state.play(
        vec![track(0, 0, Some("one.mp3")), track(0, 0, Some("two.mp3"))],
        0,
    );
    state.overlay_open = true;
    let mut time = 0.0;
    let mut step = |events: Vec<egui::Event>, state: &mut MusicPlayerState| {
        time += 1.0 / 60.0;
        overlay_events_frame(&ctx, state, events, time)
    };
    for _ in 0..4 {
        step(vec![], &mut state);
    }
    // 右栏播放列表第一行（倒序显示队列末尾）。
    let row = Pos2::new(600.0, 200.0);
    step(vec![egui::Event::PointerMoved(row)], &mut state);
    step(
        vec![egui::Event::PointerButton {
            pos: row,
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
        &mut state,
    );
    let opened = step(
        vec![egui::Event::PointerButton {
            pos: row,
            button: egui::PointerButton::Secondary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
        &mut state,
    );
    assert!(opened.is_empty(), "右键只打开菜单");
    assert!(state.track_menu_open());
    // 菜单面板从锚点右下展开：第一行「在文件夹中显示」在 (600,200)+PAD 处。
    let item = Pos2::new(700.0, 220.0);
    for _ in 0..2 {
        step(vec![], &mut state);
    }
    // 菜单弹出动画按真实时钟推进，等它完全展开后行才可点击。
    std::thread::sleep(Duration::from_millis(320));
    step(vec![], &mut state);
    step(vec![egui::Event::PointerMoved(item)], &mut state);
    step(
        vec![egui::Event::PointerButton {
            pos: item,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
        &mut state,
    );
    let events = step(
        vec![egui::Event::PointerButton {
            pos: item,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
        &mut state,
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            MusicPlayerEvent::ContextAction(MusicContextAction::RevealFile { .. })
        )),
        "菜单项必须收到点击并产生动作，实际事件: {events:?}"
    );
}

/// 打开菜单后按在播放器别处：egui::Modal 的全屏 backdrop 会把自己抬到菜单之上，
/// 菜单必须仍然留在播放器浮层之上（否则会被半透明面板盖住、也点不到）。
#[test]
fn track_menu_stays_above_player_after_press_elsewhere() {
    let ctx = egui::Context::default();
    let (mut state, _) = harness();
    state.play(
        vec![track(0, 0, Some("one.mp3")), track(0, 0, Some("two.mp3"))],
        0,
    );
    state.overlay_open = true;
    let mut time = 0.0;
    let mut step = |events: Vec<egui::Event>, state: &mut MusicPlayerState| {
        time += 1.0 / 60.0;
        overlay_events_frame(&ctx, state, events, time)
    };
    for _ in 0..4 {
        step(vec![], &mut state);
    }
    let row = Pos2::new(600.0, 200.0);
    step(vec![egui::Event::PointerMoved(row)], &mut state);
    step(
        vec![egui::Event::PointerButton {
            pos: row,
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
        &mut state,
    );
    step(
        vec![egui::Event::PointerButton {
            pos: row,
            button: egui::PointerButton::Secondary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
        &mut state,
    );
    assert!(state.track_menu_open());
    // 播放器面板内、菜单面板外的一次按下：Modal 的 backdrop 从这里开始抢层级。
    let elsewhere = Pos2::new(700.0, 500.0);
    step(vec![egui::Event::PointerMoved(elsewhere)], &mut state);
    step(
        vec![egui::Event::PointerButton {
            pos: elsewhere,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
        &mut state,
    );
    assert!(state.track_menu_open(), "按下还没松手，菜单不应关闭");
    let modal_layer = egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("music-player-overlay-close"),
    );
    let menu_center = Pos2::new(700.0, 220.0);
    let top = ctx.layer_id_at(menu_center);
    assert!(
        top.is_some() && top != Some(modal_layer),
        "菜单必须仍在播放器浮层之上，实际最上层: {top:?}"
    );
}
