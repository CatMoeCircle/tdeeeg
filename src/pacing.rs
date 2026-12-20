//! 帧节奏：把「一个显示帧有多长」集中到一处。
//!
//! 升级 egui 0.38 之后才拿得到 ViewportInfo::monitor_refresh_rate（0.37 没有这个字段）。
//! 压回 62fps；换显示器 / 拖到副屏时也不会重新取值。这里统一按显示器刷新率换算，
//! 拿不到、或数值明显离谱（远程桌面 / 虚拟显示器会给 0 或极大值）时退回 60Hz。

use std::time::Duration;

/// 默认刷新率：拿不到显示器信息时的一帧时长依据（16.67ms）。
const DEFAULT_HZ: f32 = 60.0;
/// 低于 24Hz 视为异常（电影 24fps 是下限）。
const MIN_HZ: f32 = 24.0;
/// 高于 360Hz 视为异常（当前没有这种消费级面板）。
const MAX_HZ: f32 = 360.0;

/// 一个显示帧的时长：120Hz → 8.33ms，60Hz → 16.67ms。
///
/// 用于「动画 / 播放器 / 拖影」这类每帧都想要新画面的 repaint：
/// ctx.request_repaint_after(pacing::frame_interval(ctx))。
pub fn frame_interval(ctx: &eframe::egui::Context) -> Duration {
    interval_for(ctx.input(|input| input.viewport().monitor_refresh_rate))
}

/// 提前唤醒量 = 一个显示帧的 1/8（60Hz ≈ 2.08ms，120Hz ≈ 1.04ms）。
///
/// 只扣「帧内已耗时」还不够：安卓上从唤醒事件循环 → `RedrawRequested` → 绘制 → 交换缓冲
/// 这一段本身有 1–3ms 抖动，正好落在 vsync 边界上时，约 5% 的帧会差一点点错过呈现
/// 截止时间，整帧掉到下一个 vsync（真机 SurfaceFlinger 实测：中位 16.67ms、均值 17.6ms、
/// 5% 是 33.3ms，换算 56.8fps）。提前一个很小的量唤醒，让缓冲区始终比合成器早到一步：
/// 万一某一帧晚了，队列里已经有下一帧顶上，而不是空掉一个 vsync。1/8 帧既够覆盖抖动，
/// 又不会小到每次 vsync 都多画一帧。
const REPAINT_LEAD_DIVISOR: u32 = 8;

/// 下一次重绘要等的时长：从一个显示帧里扣掉本帧已经花掉的时间，再提前一点唤醒。
///
/// `Context::request_repaint_after` 是从**调用那一刻**开始计时的（eframe 的
/// `request_repaint_callback` 里就是 `Instant::now() + info.delay`），而调用点总在一帧的
/// 中段：直接等一个显示帧，等于让下一帧的起点比本帧晚「一个显示帧 + 帧内已耗时」。
/// 安卓 60Hz 真机实测就是这个形状：一个显示帧 16.67ms + 约 1.6ms 帧内耗时 →
/// SurfaceFlinger 中位 16.67ms、均值 18.3ms、约 10% 掉到 33.3ms（4K60 与 1080p24
/// 完全一致，说明与解码无关，是重绘节拍）。
pub fn next_frame_wait(interval: Duration, frame_elapsed: Duration) -> Duration {
    let lead = interval / REPAINT_LEAD_DIVISOR;
    interval
        .saturating_sub(frame_elapsed)
        .saturating_sub(lead)
}

/// frame_interval 的纯函数部分（便于单测，不需要造 Context）。
fn interval_for(refresh_rate: Option<f32>) -> Duration {
    let hz = refresh_rate
        .filter(|hz| hz.is_finite() && (MIN_HZ..=MAX_HZ).contains(hz))
        .unwrap_or(DEFAULT_HZ);
    Duration::from_secs_f32(1.0 / hz)
}
