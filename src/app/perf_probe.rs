//! 真实数据性能探针（仅调试用，环境变量 TD_PERF_LOG 开启）。
//!
//! 每秒输出一行消息页帧耗时（avg/max）与当前消息窗口长度 / 滚动偏移，

use eframe::egui;
use std::time::Duration;

std::thread_local! {
    static STATE: std::cell::RefCell<Probe> = std::cell::RefCell::new(Probe::default());
}

#[derive(Default)]
struct Probe {
    window_start: f64,
    frames: u32,
    sum_ms: f64,
    max_ms: f64,
}

#[derive(Default)]
struct TransitionProbe {
    frames: u32,
    dt_frames: u32,
    sum_dt_ms: f64,
    max_dt_ms: f64,
    sum_work_ms: f64,
    max_work_ms: f64,
    last: Option<std::time::Instant>,
    samples: Vec<(u8, f64, f64)>,
}

std::thread_local! {
    static TRANSITION: std::cell::RefCell<TransitionProbe> =
        const { std::cell::RefCell::new(TransitionProbe { frames: 0, dt_frames: 0, sum_dt_ms: 0.0, max_dt_ms: 0.0, sum_work_ms: 0.0, max_work_ms: 0.0, last: None, samples: Vec::new() }) };
}

fn enabled() -> bool {
    std::env::var_os("TD_PERF_LOG").is_some()
}

/// 每帧调用一次（消息页）。`ctx` 用于取帧间隔，`messages` 是当前消息窗口长度。
pub(crate) fn frame(ctx: &egui::Context, messages: usize, scroll: f32) {
    if !enabled() {
        return;
    }
    let now = ctx.input(|input| input.time);
    let dt_ms = ctx.input(|input| input.stable_dt) as f64 * 1000.0;
    STATE.with(|state| {
        let mut probe = state.borrow_mut();
        if probe.window_start == 0.0 {
            probe.window_start = now;
        }
        probe.frames += 1;
        probe.sum_ms += dt_ms;
        probe.max_ms = probe.max_ms.max(dt_ms);
        if now - probe.window_start >= 1.0 && probe.frames > 0 {
            eprintln!(
                "[perf] dt_avg={:.2}ms dt_max={:.2}ms frames={} msgs={} scroll={:.0}",
                probe.sum_ms / probe.frames as f64,
                probe.max_ms,
                probe.frames,
                messages,
                scroll,
            );
            probe.window_start = now;
            probe.frames = 0;
            probe.sum_ms = 0.0;
            probe.max_ms = 0.0;
        }
    });
}

/// 页面转场帧耗时探针（沿用 `TD_PERF_LOG`）：只在转场结束后汇总输出，避免逐帧日志本身抖动。
/// `phase`: 0 = idle；1 = 等待旧 UI 快照；2 = 预热 / 快照回放；3 = 结束后的实时页接管帧。
///
/// 帧间隔用探针自己的 `Instant` 差值，不读 `stable_dt`：后者在隐藏窗口或命令驱动唤醒时
/// 会把长时间无帧误记成一帧耗时，无法区分真实卡顿与外部暂停。
pub(crate) fn page_transition_frame(phase: u8, work: Duration) {
    if !enabled() {
        return;
    }
    let now = std::time::Instant::now();
    TRANSITION.with(|state| {
        let mut probe = state.borrow_mut();
        if phase > 0 {
            let work_ms = work.as_secs_f64() * 1000.0;
            let dt_ms = probe
                .last
                .replace(now)
                .map_or(0.0, |last| now.duration_since(last).as_secs_f64() * 1000.0);
            if probe.frames > 0 {
                probe.dt_frames += 1;
                probe.sum_dt_ms += dt_ms;
                probe.max_dt_ms = probe.max_dt_ms.max(dt_ms);
            }
            probe.frames += 1;
            probe.sum_work_ms += work_ms;
            probe.max_work_ms = probe.max_work_ms.max(work_ms);
            probe.samples.push((phase, dt_ms, work_ms));
        } else if probe.frames > 0 {
            let frames = f64::from(probe.frames);
            let dt_frames = f64::from(probe.dt_frames.max(1));
            let samples = probe
                .samples
                .iter()
                .map(|(phase, dt, work)| format!("{phase}:{dt:.1}/{work:.1}"))
                .collect::<Vec<_>>()
                .join(",");
            eprintln!(
                "[perf-pt] frames={} dt_avg={:.2}ms dt_max={:.2}ms work_avg={:.2}ms work_max={:.2}ms samples=[{}]",
                probe.frames,
                probe.sum_dt_ms / dt_frames,
                probe.max_dt_ms,
                probe.sum_work_ms / frames,
                probe.max_work_ms,
                samples,
            );
            *probe = TransitionProbe::default();
        }
    });
}
