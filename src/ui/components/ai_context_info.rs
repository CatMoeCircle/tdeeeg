//! AI 上下文用量指示行。
//!
//! 一行 11pt 文字 + 前面 56x4 圆角 2 的进度条：
//! 「上下文 62% 79K/128K · 输入 117K（最近 21K）· 输出 2K（最近 107）· 缓存 8K（命中 62%）· 5 次请求」。
//! 百分比 = round(最近输入 / 上下文窗口 * 100)，clamp 到 100；窗口未知（0）只显示「上下文窗口未知」。
//! 颜色：<80% 品牌色、>=80% 琥珀（WARNING）、>=95% 红（ERROR）；muted 时整体 alpha 55%。

use eframe::egui::{self, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::theme;

/// 一个会话的累计用量（AiConversationUsage 的子集，前端只需要这些）。
#[derive(Debug, Clone, Copy, Default)]
pub struct AiContextData {
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub last_input_tokens: u64,
    pub last_output_tokens: u64,
    /// 0 = 未知
    pub context_length: u64,
}

const BAR_W: f32 = 56.0;
const BAR_H: f32 = 4.0;
const ROW_H: f32 = 18.0;
const TEXT_SIZE: f32 = 11.0;
const GAP: f32 = 8.0;
/// muted 时的整体透明度（55%）
const MUTED_ALPHA: f32 = 0.55;

/// token 数 → 人话：>=1M 用 M（整百万不带小数）、>=1000 用 K（四舍五入到整数）、否则原样。
pub fn format_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        let m = n as f64 / 1_000_000.0;
        let rounded = (m * 10.0).round() / 10.0;
        if (rounded - rounded.round()).abs() < f64::EPSILON {
            format!("{}M", rounded.round() as u64)
        } else {
            format!("{rounded:.1}M")
        }
    } else if n >= 1000 {
        format!("{}K", (n as f64 / 1000.0).round() as u64)
    } else {
        n.to_string()
    }
}

/// 上下文占用百分比：窗口未知（0）→ None；超过窗口 clamp 到 100。
pub fn percent_of(data: &AiContextData) -> Option<u8> {
    if data.context_length == 0 {
        return None;
    }
    let pct = (data.last_input_tokens as f64 / data.context_length as f64 * 100.0).round();
    Some(pct.clamp(0.0, 100.0) as u8)
}

/// 缓存命中率（缓存输入 / 总输入）；总输入为 0 → None
pub fn cache_hit_percent(data: &AiContextData) -> Option<u8> {
    if data.input_tokens == 0 {
        return None;
    }
    let pct = (data.cached_tokens as f64 / data.input_tokens as f64 * 100.0).round();
    Some(pct.clamp(0.0, 100.0) as u8)
}

/// 整行文案（渲染与单测共用同一份，避免两处漂移）
pub fn context_line(data: &AiContextData) -> String {
    let mut parts: Vec<String> = Vec::new();
    match percent_of(data) {
        Some(pct) => parts.push(
            crate::i18n::tr_owned("上下文 {pct}% {}/{}")
                .replacen("{pct}", &pct.to_string(), 1)
                .replacen("{}", &format_tokens(data.last_input_tokens), 1)
                .replacen("{}", &format_tokens(data.context_length), 1),
        ),
        None => parts.push(crate::i18n::tr_owned("own.web.context_window_unknown_a8ffcb7b")),
    }
    parts.push(
        crate::i18n::tr_owned("own.overlays.nput_latest_6efc8fb3")
            .replacen("{}", &format_tokens(data.input_tokens), 1)
            .replacen("{}", &format_tokens(data.last_input_tokens), 1),
    );
    parts.push(
        crate::i18n::tr_owned("own.overlays.utput_latest_300e9143")
            .replacen("{}", &format_tokens(data.output_tokens), 1)
            .replacen("{}", &format_tokens(data.last_output_tokens), 1),
    );
    if let Some(hit) = cache_hit_percent(data) {
        parts.push(
            crate::i18n::tr_owned("own.overlays.ache_hit_hit_5e5d59f9")
                .replacen("{}", &format_tokens(data.cached_tokens), 1)
                .replacen("{hit}", &hit.to_string(), 1),
        );
    }
    parts.push(crate::i18n::tr_owned("own.overlays.requests_aae6a588").replacen("{}", &data.requests.to_string(), 1));
    parts.join(" · ")
}

/// 百分比 → 颜色（<80 brand / >=80 amber / >=95 red；窗口未知用中性灰）
fn state_color(percent: Option<u8>) -> Color32 {
    match percent {
        Some(p) if p >= 95 => theme::error(),
        Some(p) if p >= 80 => theme::warning(),
        Some(_) => theme::brand(),
        None => theme::text_muted(),
    }
}

#[inline]
fn dimmed(color: Color32, muted: bool) -> Color32 {
    if !muted {
        return color;
    }
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (a as f32 * MUTED_ALPHA).round() as u8)
}

/// 绘制这一行：先 56x4 进度条，再 8pt 间距后的 11pt 文案（超宽用 '…' 截断，不换行）。
pub fn show(ui: &mut Ui, data: &AiContextData, muted: bool) {
    // 输入框下方与上一行之间的固定 2pt 间距（原调用点手写，归到组件里）。
    ui.add_space(2.0);
    let width = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::hover());
    let percent = percent_of(data);

    let bar = Rect::from_min_size(
        Pos2::new(rect.left(), rect.center().y - BAR_H * 0.5),
        Vec2::new(BAR_W, BAR_H),
    );
    ui.painter()
        .rect_filled(bar, CornerRadius::same(2), dimmed(theme::divider(), muted));
    if let Some(pct) = percent {
        let w = (BAR_W * pct as f32 / 100.0).clamp(0.0, BAR_W);
        if w > 0.0 {
            ui.painter().rect_filled(
                Rect::from_min_size(bar.min, Vec2::new(w, BAR_H)),
                CornerRadius::same(2),
                dimmed(state_color(percent), muted),
            );
        }
    }

    let color = dimmed(state_color(percent), muted);
    let text = context_line(data);
    let max_w = (rect.right() - (bar.right() + GAP)).max(1.0);
    let mut job = egui::text::LayoutJob::single_section(
        text,
        egui::TextFormat {
            font_id: FontId::proportional(TEXT_SIZE),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        Pos2::new(bar.right() + GAP, rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
}
