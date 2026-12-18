//! 播放运行时单元测试：定帧播放、帧率上限、倒放、停止帧、指定帧、单帧、缓存、自动分辨率。

use std::sync::{Arc, Mutex};

use lottie_player::{AnimCache, AnimSource, GlobalLimits, Player};

const DEMO: &[u8] = include_bytes!("fixtures/demo.json");

fn setup(limits: GlobalLimits, budget: usize) -> (Arc<Mutex<AnimCache>>, Arc<AnimSource>) {
    let cache = Arc::new(Mutex::new(AnimCache::new(limits, budget)));
    let source = {
        let mut guard = cache.lock().unwrap();
        guard.load(DEMO).unwrap()
    };
    (cache, source)
}

fn make_player(limits: GlobalLimits, budget: usize) -> Player {
    let (cache, source) = setup(limits, budget);
    Player::new(cache, source)
}

fn limits_60(max_size: u32) -> GlobalLimits {
    GlobalLimits {
        max_fps: 60,
        max_size,
    }
}

/// 按固定刷新率推进，返回变化过的显示帧序列；遇到停止/结束即停。
fn run_ticks(player: &mut Player, total_ms: f64, hz: f64) -> Vec<u32> {
    let dt = 1000.0 / hz;
    let steps = (total_ms / dt).round() as usize;
    let mut frames = Vec::new();
    for _ in 0..steps {
        let tick = player.advance_ms(dt);
        if tick.changed {
            frames.push(tick.frame);
        }
        if tick.stopped || tick.finished {
            break;
        }
    }
    frames
}

#[test]
fn forward_playback_emits_frames_at_source_rate() {
    let mut player = make_player(limits_60(256), 64 * 1024 * 1024);
    player.set_display(200, 200, 1.0);
    assert_eq!(player.effective_fps(), 60);
    player.play();
    let frames = run_ticks(&mut player, 1000.0, 120.0);
    // 1 秒 @60fps 约 60 帧；序列应严格递增且步进为 1
    assert!(
        frames.len() >= 55 && frames.len() <= 62,
        "frames={}",
        frames.len()
    );
    assert!(
        frames.windows(2).all(|w| w[1] == w[0] + 1),
        "seq={frames:?}"
    );
    assert_eq!(frames[0], 1);
}

#[test]
fn fps_cap_throttles_updates_but_keeps_real_time() {
    let mut player = make_player(
        GlobalLimits {
            max_fps: 30,
            max_size: 256,
        },
        64 * 1024 * 1024,
    );
    assert_eq!(player.effective_fps(), 30);
    player.play();
    let frames = run_ticks(&mut player, 1000.0, 120.0);
    // 1 秒最多 30 次更新；因为丢帧，步进为 2
    assert!(
        frames.len() >= 28 && frames.len() <= 31,
        "frames={}",
        frames.len()
    );
    assert!(frames.windows(2).all(|w| w[1] > w[0]), "seq={frames:?}");
    // 30fps 节流下第 0/1 帧会被丢弃，首个显示帧为 1 或 2
    assert!(frames[0] == 1 || frames[0] == 2, "first={}", frames[0]);
}

#[test]
fn reverse_playback_descends() {
    let mut player = make_player(limits_60(256), 64 * 1024 * 1024);
    player.play_reverse_from(60);
    let frames = run_ticks(&mut player, 500.0, 120.0);
    assert!(frames.len() >= 25, "frames={}", frames.len());
    assert!(frames.windows(2).all(|w| w[1] < w[0]), "seq={frames:?}");
    assert!(frames[0] <= 60);
}

#[test]
fn stop_frame_is_exact_even_when_throttled() {
    let mut player = make_player(
        GlobalLimits {
            max_fps: 30,
            max_size: 256,
        },
        64 * 1024 * 1024,
    );
    player.set_stop_frame(Some(7));
    player.play_from(0);
    let mut last = None;
    let mut stopped = false;
    for _ in 0..600 {
        let tick = player.advance_ms(1000.0 / 120.0);
        if tick.changed {
            last = Some(tick.frame);
        }
        if tick.stopped {
            stopped = true;
            assert!(!player.is_playing());
            break;
        }
    }
    assert!(stopped, "未在停止帧停下");
    assert_eq!(last, Some(7));
    assert_eq!(player.frame(), 7);
}

#[test]
fn play_from_starts_at_requested_frame() {
    let mut player = make_player(limits_60(256), 64 * 1024 * 1024);
    player.play_from(10);
    let frames = run_ticks(&mut player, 100.0, 120.0);
    assert!(!frames.is_empty());
    assert!(frames[0] == 10 || frames[0] == 11, "first={}", frames[0]);
}

#[test]
fn single_frame_mode_shows_one_frame_without_advancing() {
    let mut player = make_player(limits_60(256), 64 * 1024 * 1024);
    player.set_single_frame_mode(true);
    for _ in 0..120 {
        let tick = player.advance_ms(16.7);
        assert!(!tick.changed);
    }
    assert_eq!(player.frame(), 0);
    let image = player.show_single_frame(42).unwrap();
    assert_eq!(image.width, 256);
    assert_eq!(image.height, 256);
    assert_eq!(player.frame(), 42);
    assert!(!player.is_playing());
    assert!(player.is_single_frame_mode());
    // 渲染任意帧不改变播放状态
    let _ = player.render_frame(7).unwrap();
    assert_eq!(player.frame(), 42);
    assert!(player.cache_stats().frames_rendered >= 2);
}

#[test]
fn auto_resolution_scales_and_clamps_to_global_max() {
    let mut player = make_player(limits_60(512), 64 * 1024 * 1024);
    assert_eq!(player.resolution(), 256);
    assert!(player.set_display(100, 100, 1.0));
    assert_eq!(player.resolution(), 104);
    assert!(player.set_display(100, 100, 2.0));
    assert_eq!(player.resolution(), 200);
    // 600 被全局上限 512 夹住
    player.set_display(300, 300, 2.0);
    assert_eq!(player.resolution(), 512);
    // 显式指定仍受上限
    player.set_resolution(4096);
    assert_eq!(player.resolution(), 512);
    assert!(!player.set_display(0, 0, 2.0));
    assert_eq!(player.resolution(), 512);

    let mut small = make_player(limits_60(128), 64 * 1024 * 1024);
    small.set_display(300, 300, 2.0);
    assert_eq!(small.resolution(), 128);
}

#[test]
fn global_limits_are_shared_and_dynamic() {
    let cache = Arc::new(Mutex::new(AnimCache::new(limits_60(512), 64 * 1024 * 1024)));
    let source = { cache.lock().unwrap().load(DEMO).unwrap() };
    let mut player = Player::new(Arc::clone(&cache), source);
    assert_eq!(player.effective_fps(), 60);
    cache.lock().unwrap().set_limits(GlobalLimits {
        max_fps: 24,
        max_size: 128,
    });
    assert_eq!(player.effective_fps(), 24);
    player.set_display(500, 500, 2.0);
    assert_eq!(player.resolution(), 128);
}

#[test]
fn cache_hits_avoid_rerender() {
    let mut player = make_player(limits_60(256), 64 * 1024 * 1024);
    let first = player.render().unwrap();
    let second = player.render().unwrap();
    assert!(Arc::ptr_eq(&first.pixels, &second.pixels));
    let stats = player.cache_stats();
    assert_eq!(stats.frames_rendered, 1);
    assert_eq!(stats.frame_hits, 1);
    assert!(player.is_frame_cached(0));
}

#[test]
fn prewarm_fills_cache_and_playback_does_not_rerender() {
    let mut player = make_player(limits_60(256), 64 * 1024 * 1024);
    let frames = player.frame_count();
    let rendered = player.prewarm().unwrap();
    assert_eq!(rendered as u32, frames);
    assert_eq!(player.cache_stats().frames_rendered, u64::from(frames));
    for frame in 0..frames {
        let _ = player.render_frame(frame).unwrap();
    }
    let stats = player.cache_stats();
    assert_eq!(stats.frames_rendered, u64::from(frames));
    assert_eq!(stats.frame_hits, u64::from(frames));
}

#[test]
fn small_budget_evicts_old_frames() {
    let mut player = make_player(limits_60(256), 300 * 1024);
    for frame in 0..5 {
        let _ = player.render_frame(frame).unwrap();
    }
    let stats = player.cache_stats();
    assert!(stats.cached_bytes <= 300 * 1024);
    assert_eq!(stats.cached_frames, 1);
    assert!(stats.evictions >= 4);
}

#[test]
fn looping_wraps_at_end() {
    let mut player = make_player(limits_60(256), 64 * 1024 * 1024);
    assert!(player.is_looping());
    player.play();
    let frames = run_ticks(&mut player, 2500.0, 60.0);
    assert!(frames.len() >= 140, "frames={}", frames.len());
    assert!(frames.windows(2).any(|w| w[1] < w[0]), "应出现循环回绕");
}

#[test]
fn once_mode_finishes_at_last_frame() {
    let mut player = make_player(limits_60(256), 64 * 1024 * 1024);
    player.set_looping(false);
    player.play();
    let mut finished = false;
    for _ in 0..600 {
        let tick = player.advance_ms(1000.0 / 60.0);
        if tick.finished {
            finished = true;
            break;
        }
    }
    assert!(finished);
    assert!(!player.is_playing());
    assert_eq!(player.frame(), player.frame_count() - 1);
}

#[test]
fn reverse_stop_frame_is_exact() {
    let mut player = make_player(limits_60(256), 64 * 1024 * 1024);
    player.set_stop_frame(Some(10));
    player.play_reverse_from(119);
    let mut stopped = false;
    for _ in 0..600 {
        let tick = player.advance_ms(1000.0 / 120.0);
        if tick.stopped {
            stopped = true;
            break;
        }
    }
    assert!(stopped);
    assert_eq!(player.frame(), 10);
    assert!(!player.is_playing());
}

#[test]
fn content_addressing_dedupes_loads() {
    let mut cache = AnimCache::new(limits_60(256), 64 * 1024 * 1024);
    let first = cache.load(DEMO).unwrap();
    let second = cache.load(DEMO).unwrap();
    assert_eq!(first.key(), second.key());
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(cache.stats().sources, 1);
}
