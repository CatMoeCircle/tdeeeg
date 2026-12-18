//! 播放运行时集成测试：用真实 TGS 驱动 lottie-player 的缓存 / 自动分辨率 / 播放 API。

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use lottie_player::{AnimCache, GlobalLimits, Player};

use crate::display_name;

pub struct Opts {
    pub display: u32,
    pub scale: f32,
    pub max_fps: u32,
    pub max_size: u32,
    pub refresh: u32,
    pub seconds: f64,
    pub reverse: bool,
    pub stop_frame: Option<u32>,
    pub single_frame: Option<u32>,
    pub budget_mb: usize,
    pub prewarm: bool,
}

pub fn run(paths: &[String], opts: &Opts) -> Result<(), String> {
    let files = crate::collect(paths)?;
    if files.is_empty() {
        return Err("play 需要至少一个文件或目录".into());
    }
    let limits = GlobalLimits {
        max_fps: opts.max_fps,
        max_size: opts.max_size,
    };
    let cache = Arc::new(Mutex::new(AnimCache::new(
        limits,
        opts.budget_mb * 1024 * 1024,
    )));
    println!(
        "limits: max_fps={} max_size={} budget={}MiB | display={}px scale={} refresh={}Hz {}",
        limits.max_fps,
        limits.max_size,
        opts.budget_mb,
        opts.display,
        opts.scale,
        opts.refresh,
        if opts.reverse { "| 倒放" } else { "" }
    );
    println!(
        "{:<42} {:>5} {:>4} {:>7} {:>7} {:>5} {:>5} {:>8} {:>6}",
        "file", "res", "fps", "emitted", "expect", "mono", "stop", "cachehit", "pass"
    );

    let mut failures = 0usize;
    for path in &files {
        match scenario(path, &cache, opts) {
            Ok(row) => println!("{row}"),
            Err(err) => {
                failures += 1;
                println!("{:<42} FAIL {err}", display_name(path));
            }
        }
    }
    if failures > 0 {
        Err(format!("{failures}/{} 个播放场景失败", files.len()))
    } else {
        Ok(())
    }
}

fn scenario(path: &Path, cache: &Arc<Mutex<AnimCache>>, opts: &Opts) -> Result<String, String> {
    let name = display_name(path);
    let bytes = std::fs::read(path).map_err(|e| format!("读取失败: {e}"))?;
    let started = Instant::now();
    let source = cache
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .load(&bytes)
        .map_err(|e| e.to_string())?;
    let load_ms = started.elapsed().as_secs_f64() * 1000.0;

    let mut player = Player::new(Arc::clone(cache), Arc::clone(&source));
    let stats_before = player.cache_stats();
    player.set_display(opts.display, opts.display, opts.scale);
    let resolution = player.resolution();
    let fps = player.effective_fps();
    let frames = player.frame_count();

    // 一、只显示单帧
    if let Some(frame) = opts.single_frame {
        let image = player
            .show_single_frame(frame)
            .map_err(|e| e.to_string())?;
        let mut advanced = false;
        for _ in 0..opts.refresh as usize {
            if player.advance_ms(1000.0 / opts.refresh as f64).changed {
                advanced = true;
            }
        }
        let stats = player.cache_stats();
        let pass = !advanced
            && player.frame() == frame
            && !player.is_playing()
            && image.width == resolution
            && image.height == resolution;
        let hit_rate = cache_hit_rate(stats_before, stats);
        return Ok(format!(
            "{:<42} {:>5} {:>4} single-frame {frame:>3} | 时钟推进无变化={} | cache {hit_rate} | load {load_ms:.2}ms | {}",
            name,
            resolution,
            fps,
            !advanced,
            if pass { "PASS" } else { "FAIL" }
        ));
    }

    // 二、预渲染（可选）：之后播放不应再触发渲染
    let mut prewarm_rendered = 0usize;
    let mut renders_after_prewarm = 0u64;
    if opts.prewarm {
        prewarm_rendered = player.prewarm().map_err(|e| e.to_string())?;
        renders_after_prewarm = player.cache_stats().frames_rendered;
    }

    // 三、播放（正放/倒放 + 停止帧）
    if let Some(stop) = opts.stop_frame {
        player.set_stop_frame(Some(stop));
    }
    if opts.reverse {
        player.play_reverse_from(frames - 1);
    } else {
        player.play();
    }

    let dt = 1000.0 / opts.refresh as f64;
    let ticks = (opts.seconds * opts.refresh as f64).round() as usize;
    let mut emitted: Vec<u32> = Vec::new();
    let mut stopped = false;
    let mut finished = false;
    let started = Instant::now();
    let mut rendered_updates = 0usize;
    for _ in 0..ticks {
        let tick = player.advance_ms(dt);
        if tick.changed {
            emitted.push(tick.frame);
            // 模拟客户端：显示帧变化时取图（上传纹理）
            player.render().map_err(|e| e.to_string())?;
            rendered_updates += 1;
        }
        if tick.stopped {
            stopped = true;
            break;
        }
        if tick.finished {
            finished = true;
            break;
        }
    }
    let play_ms = started.elapsed().as_secs_f64() * 1000.0;
    let stats = player.cache_stats();

    // 循环播放允许在末帧回到 0；其余情况必须严格单调（正放递增 / 倒放递减）
    let monotonic = emitted.windows(2).all(|pair| {
        if opts.reverse {
            pair[1] < pair[0]
        } else {
            pair[1] > pair[0] || (pair[1] == 0 && pair[0] + 1 == frames)
        }
    });
    let expected = (opts.seconds * f64::from(fps)).round() as usize;
    let count_ok = opts.stop_frame.is_some()
        || opts.reverse
        || emitted.len() + 2 >= expected.saturating_sub(2);
    let stop_ok = match opts.stop_frame {
        Some(stop) => stopped && player.frame() == stop && !player.is_playing(),
        None => true,
    };
    let prewarm_ok = !opts.prewarm || stats.frames_rendered == renders_after_prewarm;
    let pass = monotonic && count_ok && stop_ok && prewarm_ok;

    Ok(format!(
        "{:<42} {:>5} {:>4} {:>7} {:>7} {:>5} {:>5} {:>8} {:>6}",
        name,
        resolution,
        fps,
        emitted.len(),
        expected,
        if monotonic { "yes" } else { "NO" },
        if stop_ok { "ok" } else { "NO" },
        cache_hit_rate(stats_before, stats),
        if pass { "PASS" } else { "FAIL" }
    ) + &format!(
        "  [load {load_ms:.2}ms play {play_ms:.1}ms frames={frames} stop={:?} finished={finished} prewarm={prewarm_rendered} renders={} bytes={} evict={} ]",
        opts.stop_frame,
        stats.frames_rendered.saturating_sub(stats_before.frames_rendered),
        stats.cached_bytes,
        stats.evictions
    ) + &format!(
        " updates={rendered_updates} hits={} misses={}",
        stats.frame_hits.saturating_sub(stats_before.frame_hits),
        stats.frame_misses.saturating_sub(stats_before.frame_misses)
    ))
}

fn cache_hit_rate(
    before: lottie_player::CacheStats,
    after: lottie_player::CacheStats,
) -> String {
    let hits = after.frame_hits.saturating_sub(before.frame_hits);
    let misses = after.frame_misses.saturating_sub(before.frame_misses);
    let total = hits + misses;
    if total == 0 {
        "0%".to_string()
    } else {
        format!("{:.0}%", hits as f64 * 100.0 / total as f64)
    }
}
