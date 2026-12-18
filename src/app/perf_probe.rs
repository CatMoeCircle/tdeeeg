//! 真实数据性能探针（仅调试用，环境变量 TD_PERF_LOG 开启）。
//!
//! 每秒输出一行消息页帧耗时（avg/max）与当前消息窗口长度 / 滚动偏移，

use eframe::egui;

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
