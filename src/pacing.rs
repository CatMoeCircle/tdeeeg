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

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(refresh_rate: Option<f32>) -> f32 {
        interval_for(refresh_rate).as_secs_f32() * 1000.0
    }

    #[test]
    fn follows_monitor_refresh_rate() {
        assert!((ms(Some(60.0)) - 16.67).abs() < 0.05);
        assert!((ms(Some(120.0)) - 8.33).abs() < 0.05);
        assert!((ms(Some(144.0)) - 6.94).abs() < 0.05);
    }

    #[test]
    fn falls_back_to_60hz_when_unknown() {
        assert!((ms(None) - 16.67).abs() < 0.05);
    }

    #[test]
    fn rejects_absurd_refresh_rates() {
        // 远程桌面 / 虚拟显示器 / 驱动异常会给出 0、负数、NaN、极大值。
        for bad in [
            Some(0.0),
            Some(-60.0),
            Some(f32::NAN),
            Some(1.0),
            Some(10_000.0),
        ] {
            assert!((ms(bad) - 16.67).abs() < 0.05, "刷新率 {bad:?} 应退回 60Hz");
        }
    }

    #[test]
    fn never_zero() {
        // request_repaint_after(0) 等于每帧立刻重绘，会把 UI 线程烤满。
        for hz in [Some(240.0), Some(360.0), None] {
            assert!(interval_for(hz) > Duration::ZERO);
        }
    }

    #[test]
    fn frame_wait_is_shortened_by_the_time_already_spent_in_the_frame() {
        let frame = Duration::from_secs_f32(1.0 / 60.0);
        let lead = frame / REPAINT_LEAD_DIVISOR;
        // 帧内已经花掉 1.6ms：再等 16.67 - 1.6 - 2.08 ≈ 12.98ms，下一帧起点才落在一个
        // 显示帧以内、且留出一点提前量（见 REPAINT_LEAD_DIVISOR）。
        let wait = next_frame_wait(frame, Duration::from_micros(1_600));
        assert!((wait.as_secs_f32() * 1000.0 - 12.98).abs() < 0.05);
        // 没有任何帧内耗时：等一个显示帧减去提前量。
        assert_eq!(next_frame_wait(frame, Duration::ZERO), frame - lead);
        // 三段加起来正好一个显示帧：等待 + 已耗时 + 提前量。
        assert!(
            (wait + Duration::from_micros(1_600) + lead)
                .abs_diff(frame)
                < Duration::from_micros(2)
        );
    }

    #[test]
    fn frame_wait_keeps_a_small_lead_so_the_buffer_stays_ahead_of_the_compositor() {
        // 60Hz：提前 ~2.08ms（真机抖动 1–3ms）。
        let frame = Duration::from_secs_f32(1.0 / 60.0);
        let lead = frame - next_frame_wait(frame, Duration::ZERO);
        assert!((lead.as_secs_f32() * 1000.0 - 2.08).abs() < 0.05);
        // 120Hz：提前量按比例缩小，不会吃掉半个显示帧。
        let frame = Duration::from_secs_f32(1.0 / 120.0);
        let lead = frame - next_frame_wait(frame, Duration::ZERO);
        assert!((lead.as_secs_f32() * 1000.0 - 1.04).abs() < 0.05);
        assert!(lead * 2 < frame);
    }

    #[test]
    fn frame_wait_never_underflows_when_the_frame_ate_the_whole_budget() {
        // 帧内耗时超过一个显示帧（重帧 / 后台抢占）时立刻重绘，别把等待算成负值。
        let frame = Duration::from_secs_f32(1.0 / 60.0);
        assert_eq!(next_frame_wait(frame, Duration::from_millis(20)), Duration::ZERO);
        assert_eq!(next_frame_wait(frame, frame), Duration::ZERO);
    }
}
