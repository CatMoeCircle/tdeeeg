//! ThoughtLine：AI 运行时的「正在思考」行。
//!
//! 行为（一致）：
//! - 工作中：图标呼吸（1.6s 一个周期、深度 0.45）、文案微光（1.8s）、实时计时；
//!   计时每 100ms 变一次，用 request_repaint_after 驱动，不是每帧全刷；
//! - 结算：350ms 交叉淡出（egui 用 alpha 近似，不真的叠两层做 blur）；
//! - 完成态：文字 alpha 0.55，保留「已思考 1.2s」；
//! - 字号 13、图标 14，颜色只走 theme。
//!
//! 状态由调用方持有（AiActivityStrip 就是持有者），组件只画不存业务数据。

use std::time::Duration;

use eframe::egui::{self, Color32, FontFamily, FontId, Response, Sense, Ui, Vec2};

use crate::theme;
use crate::ui::components::icons::{self, Icon};

/// 正文与图标的字号 / 尺寸（text-[13px]、图标 1.1em）。
const FONT_SIZE: f32 = 13.0;
const ICON_SIZE: f32 = 14.0;
const ICON_GAP: f32 = 6.0;
/// 呼吸周期与深度。
const BREATH_PERIOD: f64 = 1.6;
const BREATH_DEPTH: f32 = 0.45;
/// 微光扫过周期。
const SHIMMER_PERIOD: f64 = 1.8;
/// 结算交叉淡出时长。
const SETTLE_SECS: f64 = 0.35;
/// 完成态 alpha。
const DONE_ALPHA: f32 = 0.55;
/// 计时刷新间隔：10Hz 就够（也是 100ms 一次）。
const TICK: Duration = Duration::from_millis(100);

/// 一行思考的状态机。时间单位一律是秒（调用方传 Instant 起算的 f64）。
#[derive(Debug, Clone, Default)]
pub struct ThoughtLineState {
    working: bool,
    /// 本轮开始时刻；None = 没在跑
    started_at: Option<f64>,
    /// 上一轮跑完的耗时（秒）
    elapsed: f64,
    /// 结算开始时刻；0 = 尚未结算过
    settle_at: f64,
}

impl ThoughtLineState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 切换运行态。重复设置同一状态是幂等的（不会重置已累计的时间）。
    pub fn set_working(&mut self, working: bool, now: f64) {
        if working == self.working {
            return;
        }
        self.working = working;
        if working {
            self.started_at = Some(now);
            self.elapsed = 0.0;
            self.settle_at = 0.0;
        } else if let Some(start) = self.started_at.take() {
            self.elapsed = (now - start).max(0.0);
            self.settle_at = now;
        }
    }

    pub fn working(&self) -> bool {
        self.working
    }

    /// 当前显示用的耗时：跑着用实时值，跑完用结算值。
    pub fn elapsed(&self, now: f64) -> f64 {
        if self.working {
            self.started_at
                .map(|start| (now - start).max(0.0))
                .unwrap_or(0.0)
        } else {
            self.elapsed
        }
    }

    /// 结算进度 0..=1（跑着恒 0，未跑过恒 1）。
    pub fn settle_progress(&self, now: f64) -> f32 {
        if self.working {
            return 0.0;
        }
        if self.settle_at <= 0.0 {
            return 1.0;
        }
        (((now - self.settle_at) / SETTLE_SECS).clamp(0.0, 1.0)) as f32
    }

    /// 还需要每帧重画吗（跑着 / 正在结算）。
    pub fn animating(&self, now: f64) -> bool {
        self.working || self.settle_progress(now) < 1.0
    }

    /// 画一行。label 是进行中文案（如「正在思考…」），done_label 是完成文案（如「已思考」）。
    /// 完成态会在 done_label 后面自动补上耗时。
    pub fn show(&mut self, ui: &mut Ui, now: f64, label: &str, done_label: &str) -> Response {
        let label = crate::i18n::tr_own(label);
        let done_label = crate::i18n::tr_own(done_label);
        let elapsed = self.elapsed(now);
        let time = format_elapsed(elapsed);
        let progress = self.settle_progress(now);

        let text = if self.working {
            format!("{} {}", label, time)
        } else if elapsed > 0.0 {
            format!("{} {}", done_label, time)
        } else {
            done_label.clone()
        };

        // 文字 / 图标 alpha：跑着是呼吸 + 微光，结算后落到 0.55
        let (text_alpha, icon_alpha) = if self.working {
            (shimmer_alpha(now), breath_alpha(now))
        } else {
            let t = progress;
            (1.0 - (1.0 - DONE_ALPHA) * t, 1.0 - (1.0 - DONE_ALPHA) * t)
        };
        let text_color = with_alpha(theme::text_primary(), text_alpha);
        let icon_color = with_alpha(theme::text_muted(), icon_alpha);

        let row = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(ICON_GAP, 0.0);
            let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(ICON_SIZE), Sense::hover());
            icons::paint(ui, Icon::Sparkles, icon_rect, icon_color);
            let job = egui::text::LayoutJob::single_section(
                text.clone(),
                egui::TextFormat {
                    font_id: FontId::new(FONT_SIZE, FontFamily::Proportional),
                    color: text_color,
                    line_height: Some(FONT_SIZE * 1.25),
                    ..Default::default()
                },
            );
            ui.add(egui::Label::new(job));
        });

        if self.animating(now) {
            ui.ctx().request_repaint_after(TICK);
        }
        row.response
    }
}

/// 计时文案：0.06 → "0.1s"，59.94 → "59.9s"，60 → "1m 0.0s"，600 → "10m 0.0s"。
/// 最小 0.1s：思考一闪而过时也别显示 0.0s。
pub fn format_elapsed(secs: f64) -> String {
    let tenths = ((secs.max(0.0) * 10.0) as i64).max(1);
    if tenths < 600 {
        format!("{:.1}s", tenths as f64 / 10.0)
    } else {
        let minutes = tenths / 600;
        let rest = (tenths % 600) as f64 / 10.0;
        format!("{minutes}m {rest:.1}s")
    }
}

/// 呼吸：trough → 1 → trough 的余弦摆动。
fn breath_alpha(now: f64) -> f32 {
    let phase = (now / BREATH_PERIOD).fract();
    let wave = 0.5 - 0.5 * (std::f64::consts::TAU * phase).cos();
    (1.0 - BREATH_DEPTH) + BREATH_DEPTH * wave as f32
}

/// 微光：0.80~1.0 的缓慢起伏（egui 不做渐变扫过，用 alpha 近似）。
fn shimmer_alpha(now: f64) -> f32 {
    let phase = (now / SHIMMER_PERIOD).fract();
    let wave = 0.5 - 0.5 * (std::f64::consts::TAU * phase).cos();
    0.80 + 0.20 * wave as f32
}

fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    let a = (color.a() as f32 * alpha.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_elapsed_boundaries() {
        assert_eq!(format_elapsed(0.0), "0.1s");
        assert_eq!(format_elapsed(0.06), "0.1s");
        assert_eq!(format_elapsed(1.24), "1.2s");
        assert_eq!(format_elapsed(59.94), "59.9s");
        assert_eq!(format_elapsed(60.0), "1m 0.0s");
        assert_eq!(format_elapsed(61.25), "1m 1.2s");
        assert_eq!(format_elapsed(600.0), "10m 0.0s");
    }

    #[test]
    fn set_working_tracks_elapsed_once() {
        let mut state = ThoughtLineState::new();
        state.set_working(true, 100.0);
        assert!(state.working());
        assert!((state.elapsed(101.2) - 1.2).abs() < 1e-9);
        // 重复设置同一状态是幂等的
        state.set_working(true, 105.0);
        assert!((state.elapsed(106.0) - 6.0).abs() < 1e-9);
        state.set_working(false, 106.0);
        assert!(!state.working());
        assert!((state.elapsed(999.0) - 6.0).abs() < 1e-9);
        assert!((state.settle_progress(106.0) - 0.0).abs() < 1e-6);
        assert!((state.settle_progress(106.35) - 1.0).abs() < 1e-6);
        assert!(!state.animating(107.0));
    }
}
