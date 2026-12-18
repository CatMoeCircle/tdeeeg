//! 视频播放性能探针：`TD_MEDIA_PERF=1` 打开，默认零成本。
//!
//! 为什么不用 `ctx.input(|i| i.stable_dt)`：egui 0.37 的 `stable_dt` 对
//! `request_repaint_after(...)` 换来的那一帧是按「请求间隔」预测的（视频档就是 16.7ms），
//! 按请求间隔预测的帧时长会把真实的 50ms 卡顿报成 16.7ms。这里一律用
//! `std::time::Instant` 实际两次 `App::ui` 入口之间的间隔。
//!
//! 每 2s 往 stderr 打一行：
//! - 帧间隔 avg / p50 / p95 / p99 / max，以及 >16.7 / >25 / >33 / >50ms 的帧数；
//! - `pull`（GStreamer 取帧 + 拷进像素缓冲）耗时 avg / max；
//! - `tex full`（整帧重传）与 `tex partial`（子区域上传）耗时 avg / max；
//! - 拉到帧 / 空帧次数、帧缓冲新分配 / 复用次数；
//! - 视频输出尺寸与重协商次数；
//! - 循环 seek（EOS 重启）次数与耗时；
//! - 当前帧率档位（毫秒）。
//!
//! 未开启时每个埋点只做一次 `OnceLock` 读 + 一次分支，不取时间戳、不分配。
//!
//! 用法：`TD_MEDIA_PERF=1 cargo run --release`，打开一支 Telegram 短视频（2–6s，自动循环），
//! 看 `loop n` 是否随播放增长、`>50` / `p99` 是否在循环点飙升。

use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// 汇总窗口：2s 一行。
const WINDOW: Duration = Duration::from_millis(2000);
/// 卡顿分档阈值（毫秒）：16.7 ≈ 60fps 一帧，25 / 33 / 50 是肉眼可辨的掉帧档。
const THRESHOLDS_MS: [f32; 4] = [16.7, 25.0, 33.0, 50.0];
/// 单个窗口最多留的帧间隔样本数（2s 内正常 30–240 帧；给高刷屏留余量）。
const MAX_SAMPLES: usize = 4096;

/// 进程级开关：`TD_MEDIA_PERF=1` / `=true`，只读一次环境变量。
static ENABLED: OnceLock<bool> = OnceLock::new();

/// 探针是否开启。
pub(crate) fn enabled() -> bool {
    *ENABLED.get_or_init(|| parse_flag(std::env::var("TD_MEDIA_PERF").ok().as_deref()))
}

fn parse_flag(value: Option<&str>) -> bool {
    matches!(value.map(str::trim), Some("1") | Some("true"))
}

/// 一组耗时样本的 avg / max / count。
#[derive(Clone, Copy, Default)]
struct Span {
    sum_ms: f64,
    max_ms: f64,
    count: u32,
}

impl Span {
    fn record(&mut self, elapsed: Duration) {
        let ms = elapsed.as_secs_f64() * 1000.0;
        self.sum_ms += ms;
        self.max_ms = self.max_ms.max(ms);
        self.count = self.count.saturating_add(1);
    }

    fn avg_ms(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.sum_ms / f64::from(self.count)
        }
    }
}

/// 一个 2s 窗口里的全部计数。
struct Probe {
    window_start: Instant,
    last_frame: Option<Instant>,
    /// 帧间隔样本（毫秒）。窗口结束就清空，容量留着复用。
    samples: Vec<f32>,
    /// 超过 `MAX_SAMPLES` 被丢掉的样本数（正常不会发生）。
    dropped: u32,
    /// 超过 `THRESHOLDS_MS[i]` 的帧数。
    above: [u32; THRESHOLDS_MS.len()],
    pull: Span,
    texture_full: Span,
    texture_partial: Span,
    frames: u32,
    empty: u32,
    frame_allocs: u32,
    frame_reuses: u32,
    out_size: (u32, u32),
    renegotiations: u32,
    loop_count: u32,
    loop_total: Duration,
    loop_max: Duration,
    tier_ms: f64,
}

impl Probe {
    fn new() -> Self {
        Self {
            window_start: Instant::now(),
            last_frame: None,
            samples: Vec::new(),
            dropped: 0,
            above: [0; THRESHOLDS_MS.len()],
            pull: Span::default(),
            texture_full: Span::default(),
            texture_partial: Span::default(),
            frames: 0,
            empty: 0,
            frame_allocs: 0,
            frame_reuses: 0,
            out_size: (0, 0),
            renegotiations: 0,
            loop_count: 0,
            loop_total: Duration::ZERO,
            loop_max: Duration::ZERO,
            tier_ms: 0.0,
        }
    }

    /// 记一次帧间隔；同时按阈值累加卡顿帧数。
    fn record_interval(&mut self, interval_ms: f32) {
        if self.samples.len() < MAX_SAMPLES {
            self.samples.push(interval_ms);
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
        for (index, threshold) in THRESHOLDS_MS.iter().enumerate() {
            if interval_ms > *threshold {
                self.above[index] = self.above[index].saturating_add(1);
            }
        }
    }

    /// 渲染当前窗口；`samples` 会被就地排序（下次窗口开始时清空）。
    fn render(&mut self) -> String {
        self.samples.sort_by(f32::total_cmp);
        let count = self.samples.len();
        let avg_frame_ms = if count == 0 {
            0.0
        } else {
            self.samples.iter().map(|ms| f64::from(*ms)).sum::<f64>() / count as f64
        };
        let loop_avg_ms = if self.loop_count == 0 {
            0.0
        } else {
            self.loop_total.as_secs_f64() * 1000.0 / f64::from(self.loop_count)
        };
        format!(
            "[media-perf] dt avg={avg_frame_ms:.1} p50={:.1} p95={:.1} p99={:.1} max={:.1} n={count} drop={} | >16.7={} >25={} >33={} >50={} | pull avg={:.2} max={:.2} n={} | tex full avg={:.2} max={:.2} n={} | tex partial avg={:.2} max={:.2} n={} | frames={} empty={} buf new={} reuse={} | out={}x{} renego={} | loop n={} avg={loop_avg_ms:.2} max={:.2} | tier={:.0}ms",
            percentile(&self.samples, 0.50),
            percentile(&self.samples, 0.95),
            percentile(&self.samples, 0.99),
            self.samples.last().copied().unwrap_or(0.0),
            self.dropped,
            self.above[0],
            self.above[1],
            self.above[2],
            self.above[3],
            self.pull.avg_ms(),
            self.pull.max_ms,
            self.pull.count,
            self.texture_full.avg_ms(),
            self.texture_full.max_ms,
            self.texture_full.count,
            self.texture_partial.avg_ms(),
            self.texture_partial.max_ms,
            self.texture_partial.count,
            self.frames,
            self.empty,
            self.frame_allocs,
            self.frame_reuses,
            self.out_size.0,
            self.out_size.1,
            self.renegotiations,
            self.loop_count,
            self.loop_max.as_secs_f64() * 1000.0,
            self.tier_ms,
        )
    }

    /// 到点（2s）就渲染一行并开新窗口。
    fn report_if_due(&mut self, now: Instant) -> Option<String> {
        if now.saturating_duration_since(self.window_start) < WINDOW {
            return None;
        }
        let line = self.render();
        self.reset(now);
        Some(line)
    }

    fn reset(&mut self, now: Instant) {
        self.window_start = now;
        self.samples.clear();
        self.dropped = 0;
        self.above = [0; THRESHOLDS_MS.len()];
        self.pull = Span::default();
        self.texture_full = Span::default();
        self.texture_partial = Span::default();
        self.frames = 0;
        self.empty = 0;
        self.frame_allocs = 0;
        self.frame_reuses = 0;
        self.renegotiations = 0;
        self.loop_count = 0;
        self.loop_total = Duration::ZERO;
        self.loop_max = Duration::ZERO;
        // out_size / tier_ms 描述「当前状态」，不按窗口清零。
    }
}

fn percentile(sorted: &[f32], p: f64) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((p * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

thread_local! {
    /// 只有开启探针后才分配（未开启时保持 `None`，一次分配都不做）。
    static PROBE: RefCell<Option<Probe>> = const { RefCell::new(None) };
}

fn with_probe(update: impl FnOnce(&mut Probe)) {
    if !enabled() {
        return;
    }
    PROBE.with(|slot| {
        let mut slot = slot.borrow_mut();
        let probe = slot.get_or_insert_with(Probe::new);
        update(probe);
        let now = Instant::now();
        if let Some(line) = probe.report_if_due(now) {
            eprintln!("{line}");
        }
    });
}

/// 每帧调用一次：`App::ui` 最开头（任何 early-return 之前）。
pub(crate) fn on_frame() {
    if !enabled() {
        return;
    }
    let now = Instant::now();
    PROBE.with(|slot| {
        let mut slot = slot.borrow_mut();
        let probe = slot.get_or_insert_with(Probe::new);
        if let Some(last) = probe.last_frame.replace(now) {
            let interval_ms = now.saturating_duration_since(last).as_secs_f32() * 1000.0;
            probe.record_interval(interval_ms);
        }
        if let Some(line) = probe.report_if_due(now) {
            eprintln!("{line}");
        }
    });
}

/// 记一次 `pull_frame`：耗时 + 是否真的拉到帧。
pub(crate) fn note_pull(elapsed: Duration, got_frame: bool) {
    with_probe(|probe| {
        probe.pull.record(elapsed);
        if got_frame {
            probe.frames = probe.frames.saturating_add(1);
        } else {
            probe.empty = probe.empty.saturating_add(1);
        }
    });
}

/// 记一帧的像素缓冲是否重新分配（复用 = 没分配）。
pub(crate) fn note_frame_buffer(allocated: bool) {
    with_probe(|probe| {
        if allocated {
            probe.frame_allocs = probe.frame_allocs.saturating_add(1);
        } else {
            probe.frame_reuses = probe.frame_reuses.saturating_add(1);
        }
    });
}

/// 记一次整帧纹理上传（`TextureHandle::set`，只在尺寸变化时走）。
pub(crate) fn note_texture_full(elapsed: Duration) {
    with_probe(|probe| probe.texture_full.record(elapsed));
}

/// 记一次子区域纹理上传（`TextureHandle::set_partial`，走 glTexSubImage2D）。
pub(crate) fn note_texture_partial(elapsed: Duration) {
    with_probe(|probe| probe.texture_partial.record(elapsed));
}

/// 记当前视频输出尺寸；尺寸变化计一次重协商。
pub(crate) fn note_output_size(width: u32, height: u32) {
    with_probe(|probe| {
        if probe.out_size != (width, height) {
            probe.out_size = (width, height);
            probe.renegotiations = probe.renegotiations.saturating_add(1);
        }
    });
}

/// 记循环 seek（EOS 重启）次数与耗时；worker 线程跑完才会计入。
pub(crate) fn note_loop_seeks(count: u32, total: Duration, max: Duration) {
    with_probe(|probe| {
        probe.loop_count = probe.loop_count.saturating_add(count);
        probe.loop_total += total;
        probe.loop_max = probe.loop_max.max(max);
    });
}

/// 记当前帧率档位（毫秒）。
pub(crate) fn set_tier_ms(ms: f64) {
    with_probe(|probe| probe.tier_ms = ms);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_only_accepts_explicit_values() {
        assert!(!parse_flag(None));
        assert!(!parse_flag(Some("")));
        assert!(!parse_flag(Some("0")));
        assert!(!parse_flag(Some("false")));
        assert!(parse_flag(Some("1")));
        assert!(parse_flag(Some(" 1 ")));
        assert!(parse_flag(Some("true")));
    }

    #[test]
    fn percentiles_and_stall_buckets_are_exact() {
        let mut probe = Probe::new();
        probe.window_start = Instant::now() - WINDOW;
        for _ in 0..50 {
            probe.record_interval(5.0);
        }
        for _ in 0..30 {
            probe.record_interval(20.0);
        }
        for _ in 0..18 {
            probe.record_interval(40.0);
        }
        for _ in 0..2 {
            probe.record_interval(60.0);
        }
        let report = probe.render();
        // 100 个样本：p50 落在 5ms 段，p95 落在 40ms 段，p99 / max 是 60ms。
        assert!(report.contains("p50=5.0"), "{report}");
        assert!(report.contains("p95=40.0"), "{report}");
        assert!(report.contains("p99=60.0"), "{report}");
        assert!(report.contains("max=60.0"), "{report}");
        assert!(report.contains("n=100"), "{report}");
        // 分桶：>16.7 是 20/40/60 共 50 帧；>25 是 40/60 共 20；
        // >33 仍是 20；>50 只有 2 帧。
        assert!(report.contains(">16.7=50"), "{report}");
        assert!(report.contains(">25=20"), "{report}");
        assert!(report.contains(">33=20"), "{report}");
        assert!(report.contains(">50=2"), "{report}");
    }

    #[test]
    fn report_window_resets_counters_but_keeps_state_fields() {
        let mut probe = Probe::new();
        probe.tier_ms = 16.0;
        probe.record_interval(10.0);
        probe.frames = 3;
        let due = probe.report_if_due(Instant::now() + WINDOW);
        assert!(due.is_some());
        assert!(probe.samples.is_empty());
        assert_eq!(probe.frames, 0);
        assert_eq!(probe.tier_ms, 16.0);
    }

    #[test]
    fn disabled_probe_never_allocates_state() {
        // 只有测试进程没开 TD_MEDIA_PERF 时才成立（CI / 本地默认如此）。
        if enabled() {
            return;
        }
        note_pull(Duration::from_millis(1), true);
        note_texture_partial(Duration::from_millis(1));
        set_tier_ms(16.0);
        on_frame();
        PROBE.with(|slot| assert!(slot.borrow().is_none()));
    }
}
