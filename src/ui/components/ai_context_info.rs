//! AI 上下文用量指示行。
//!
//! 输入框下方一条高对比胶囊：左侧圆环显示上下文占用与百分比，右侧「{总 tok} · 缓存命中 {hit}%」。
//! 悬停看完整明细；触屏 / 鼠标点击整行可展开/收起明细浮层（安卓没有 hover）。
//! 百分比 = 最近输入 / 上下文窗口 * 100（clamp 到 100）；未用过的会话不显示 0%，显示「—」；
//! 少量占用保留一位小数（如 0.1%），不会因为四舍五入成 0% 而让人以为没有占用。

use std::f32::consts::{FRAC_PI_2, TAU};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2,
};

use crate::theme;
use crate::ui::components::icons::{self, Icon};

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

const ROW_H: f32 = 24.0;
const RING_D: f32 = 16.0;
const RING_STROKE: f32 = 2.0;
const TEXT_SIZE: f32 = 12.0;
const PERCENT_SIZE: f32 = 12.0;
const PAD_X: f32 = 8.0;
const GAP: f32 = 5.0;
/// 右侧 chevron 占位（12pt 图标 + 6pt 间距）。
const TRAIL_W: f32 = 18.0;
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

/// 当前上下文占用：优先最近一次请求的输入；旧数据没记最近值时，单请求会话回退到累计输入。
fn context_used(data: &AiContextData) -> u64 {
    if data.last_input_tokens > 0 {
        data.last_input_tokens
    } else if data.requests <= 1 {
        data.input_tokens
    } else {
        0
    }
}

/// 上下文占用的精确百分比（0..=100）。窗口未知或尚未消耗输入 → None。
pub fn percent_exact(data: &AiContextData) -> Option<f64> {
    let used = context_used(data);
    if data.context_length == 0 || used == 0 {
        return None;
    }
    let pct = used as f64 / data.context_length as f64 * 100.0;
    Some(pct.clamp(0.0, 100.0))
}

/// 上下文占用百分比（四舍五入整数）：窗口未知 / 未用过 → None；超过窗口 clamp 到 100。
pub fn percent_of(data: &AiContextData) -> Option<u8> {
    percent_exact(data).map(|pct| pct.round().clamp(0.0, 100.0) as u8)
}

/// 圆环旁的百分比文案：<0.1% / 保留一位小数（<10%）/ 整数（>=10%）。
fn percent_label(percent: Option<f64>) -> String {
    match percent {
        None => "—".to_string(),
        Some(pct) if pct < 0.1 => "<0.1%".to_string(),
        Some(pct) if pct < 10.0 => format!("{pct:.1}%"),
        Some(pct) => format!("{pct:.0}%"),
    }
}

/// 明细里的百分比数字（不带 % 号，套进语言包键 `own.ui.context_pct` 的 {pct}）。
fn percent_number(percent: Option<f64>) -> String {
    match percent {
        None => "0".to_string(),
        Some(pct) if pct < 10.0 => format!("{pct:.1}"),
        Some(pct) => format!("{pct:.0}"),
    }
}

/// 缓存命中率（缓存输入 / 总输入）；总输入为 0 → None
pub fn cache_hit_percent(data: &AiContextData) -> Option<u8> {
    if data.input_tokens == 0 {
        return None;
    }
    let pct = (data.cached_tokens as f64 / data.input_tokens as f64 * 100.0).round();
    Some(pct.clamp(0.0, 100.0) as u8)
}

/// 整行明细文案（悬停 / 点击浮层与单测共用同一份，避免两处漂移）
pub fn context_line(data: &AiContextData) -> String {
    let mut parts: Vec<String> = Vec::new();
    match percent_exact(data) {
        Some(pct) => parts.push(
            crate::i18n::tr_owned("own.ui.context_pct")
                .replacen("{pct}", &percent_number(Some(pct)), 1)
                .replacen("{}", &format_tokens(context_used(data)), 1)
                .replacen("{}", &format_tokens(data.context_length), 1),
        ),
        None => parts.push(crate::i18n::tr_owned("own.common.context_window_unknown")),
    }
    parts.push(
        crate::i18n::tr_owned("own.overlays.input_latest")
            .replacen("{}", &format_tokens(data.input_tokens), 1)
            .replacen("{}", &format_tokens(data.last_input_tokens), 1),
    );
    parts.push(
        crate::i18n::tr_owned("own.overlays.output_latest")
            .replacen("{}", &format_tokens(data.output_tokens), 1)
            .replacen("{}", &format_tokens(data.last_output_tokens), 1),
    );
    if let Some(hit) = cache_hit_percent(data) {
        parts.push(
            crate::i18n::tr_owned("own.overlays.cache_hit_hit")
                .replacen("{}", &format_tokens(data.cached_tokens), 1)
                .replacen("{hit}", &hit.to_string(), 1),
        );
    }
    parts.push(crate::i18n::tr_owned("own.overlays.requests").replacen(
        "{}",
        &data.requests.to_string(),
        1,
    ));
    parts.join(" · ")
}

/// 底部紧凑行右侧文案：「{输入+输出} tok · 缓存命中 {hit}%」。
/// 没有输入记录（缓存命中率未知）时只显示 token 总数。
pub fn compact_line(data: &AiContextData) -> String {
    let total = data.input_tokens.saturating_add(data.output_tokens);
    let mut line =
        crate::i18n::tr_named("own.overlays.token_count", &[("n", &format_tokens(total))]);
    if let Some(hit) = cache_hit_percent(data) {
        line.push_str(" · ");
        line.push_str(&crate::i18n::tr_named(
            "own.overlays.cache_hit_rate",
            &[("hit", &hit.to_string())],
        ));
    }
    line
}

/// 百分比 → 颜色（<80 brand / >=80 amber / >=95 red；未知用中性灰）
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

/// 圆环进度：从 12 点顺时针画到占比位置；100% 画整圈；极小占用保留最小可见弧长。
fn paint_ring(ui: &Ui, center: Pos2, fraction: f64, color: Color32) {
    let radius = RING_D * 0.5 - RING_STROKE * 0.5;
    if fraction >= 0.9999 {
        ui.painter()
            .circle_stroke(center, radius, Stroke::new(RING_STROKE, color));
        return;
    }
    if fraction <= 0.0 {
        return;
    }
    // 至少画 2% 的弧，0.1% 的真实占用也能看到进度起点，而不是空环。
    let visible = fraction.clamp(0.02, 1.0);
    let sweep = TAU * visible as f32;
    let steps = ((visible * 56.0).ceil() as usize).max(6);
    let points: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let angle = -FRAC_PI_2 + sweep * (i as f32 / steps as f32);
            Pos2::new(
                center.x + radius * angle.cos(),
                center.y + radius * angle.sin(),
            )
        })
        .collect();
    if let Some(last) = points.last().copied() {
        ui.painter().circle_filled(last, RING_STROKE * 0.5, color);
    }
    ui.painter()
        .add(egui::Shape::line(points, Stroke::new(RING_STROKE, color)));
}

/// 在 (x, center_y) 画一段单行文字，返回右边界 x。
fn inline_text(ui: &Ui, x: f32, center_y: f32, text: &str, size: f32, color: Color32) -> f32 {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(size), color);
    let width = galley.size().x;
    ui.painter().galley(
        Pos2::new(x, center_y - galley.size().y * 0.5),
        galley,
        color,
    );
    x + width
}

/// 绘制这一行：高对比胶囊 + 圆环/百分比 + 数据库图标 + 紧凑统计 + 右侧 chevron。
/// 悬停显示完整明细；点击 / 触屏轻点展开明细浮层（安卓没有 hover 提示）。
pub fn show(ui: &mut Ui, data: &AiContextData, muted: bool) {
    // 输入框下方与上一行之间的固定 2pt 间距（原调用点手写，归到组件里）。
    ui.add_space(2.0);
    let width = ui.available_width().max(1.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::click());

    let open_id = egui::Id::NULL.with("ai_context_details_open");
    let popup_id = egui::Id::NULL.with("ai_context_details_rect");
    let mut open = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(open_id))
        .unwrap_or(false);
    let popup_prev = ui
        .ctx()
        .data(|d| d.get_temp::<Rect>(popup_id))
        .unwrap_or(Rect::NOTHING);
    let pressed_outside = ui.input(|i| {
        i.pointer.primary_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|p| !rect.contains(p) && !popup_prev.contains(p))
    });
    if response.clicked() {
        open = !open;
        ui.ctx().request_repaint();
    } else if open && pressed_outside {
        open = false;
        ui.ctx().request_repaint();
    }
    ui.ctx().data_mut(|d| d.insert_temp(open_id, open));

    let percent = percent_exact(data);
    let percent_u8 = percent.map(|pct| pct.round().clamp(0.0, 100.0) as u8);
    let accent = dimmed(state_color(percent_u8), muted);
    let cy = rect.center().y;

    // 不铺白底：这一行直接浮在聊天壁纸上，靠主文字色 + 圆环保证可读性。
    let content_left = rect.left() + PAD_X;
    let content_right = rect.right() - PAD_X - TRAIL_W;
    let center = Pos2::new(content_left + RING_D * 0.5, cy);
    let radius = RING_D * 0.5 - RING_STROKE * 0.5;
    ui.painter().circle_stroke(
        center,
        radius,
        Stroke::new(RING_STROKE, dimmed(theme::text_faint(), muted)),
    );
    if let Some(pct) = percent {
        paint_ring(ui, center, pct / 100.0, accent);
    }
    let mut x = content_left + RING_D + 5.0;
    let pct_text = percent_label(percent);
    let pct_color = if percent.is_some() {
        dimmed(theme::text_primary(), muted)
    } else {
        dimmed(theme::text_muted(), muted)
    };
    x = inline_text(ui, x, cy, &pct_text, PERCENT_SIZE, pct_color);
    x += GAP;
    x = inline_text(
        ui,
        x,
        cy,
        "·",
        TEXT_SIZE,
        dimmed(theme::text_muted(), muted),
    ) + GAP;

    if x + 13.0 + 4.0 <= content_right {
        let icon_rect = Rect::from_center_size(Pos2::new(x + 6.5, cy), Vec2::splat(13.0));
        icons::paint(
            ui,
            Icon::Database,
            icon_rect,
            dimmed(theme::text_muted(), muted),
        );
        x += 13.0 + 4.0;
    }

    let text = compact_line(data);
    let max_w = (content_right - x).max(1.0);
    let text_color = dimmed(theme::text_primary(), muted);
    let mut job = egui::text::LayoutJob::single_section(
        text,
        egui::TextFormat {
            font_id: FontId::proportional(TEXT_SIZE),
            color: text_color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    ui.painter()
        .galley(Pos2::new(x, cy - galley.size().y * 0.5), galley, text_color);

    // 右侧 chevron：先往下、展开时旋转 180° 指向上方。
    let chevron =
        Rect::from_center_size(Pos2::new(rect.right() - PAD_X - 6.0, cy), Vec2::splat(12.0));
    icons::paint_rotated(
        ui,
        Icon::ChevronDown,
        chevron,
        dimmed(theme::text_muted(), muted),
        if open { std::f32::consts::PI } else { 0.0 },
    );

    if open {
        let screen = ui.ctx().content_rect();
        let popup_w = (screen.width() - 24.0).clamp(180.0, 340.0);
        let popup_pos = Pos2::new(rect.left().max(screen.left() + 8.0), rect.top() - 4.0);
        let area = egui::Area::new(egui::Id::NULL.with("ai_context_details_popup"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(popup_pos)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(theme::popover_bg())
                    .stroke(Stroke::new(1.0, theme::popover_border()))
                    .corner_radius(CornerRadius::same(12))
                    .shadow(theme::popover_shadow())
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        let text_w = (popup_w - 20.0).max(80.0);
                        let mut job = egui::text::LayoutJob::single_section(
                            context_line(data),
                            egui::TextFormat {
                                font_id: FontId::proportional(12.0),
                                color: theme::text_primary(),
                                ..Default::default()
                            },
                        );
                        job.wrap.max_width = text_w;
                        job.wrap.break_anywhere = true;
                        let galley = ui.painter().layout_job(job);
                        let (text_rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
                        ui.painter()
                            .galley(text_rect.min, galley, theme::text_primary());
                    });
            });
        ui.ctx()
            .data_mut(|d| d.insert_temp(popup_id, area.response.rect));
    } else {
        ui.ctx()
            .data_mut(|d| d.insert_temp(popup_id, Rect::NOTHING));
        let _ = response.on_hover_text(context_line(data));
    }
}
