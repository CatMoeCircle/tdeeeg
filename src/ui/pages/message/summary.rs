//! 消息 AI 摘要的显示层。
//!
//! 三个部件：
//!
//! - **气泡外圆形按钮**（`outside_button`）：30×30 圆钮，贴在气泡顶部外侧——
//!   对方消息在气泡**右侧**、自己消息在气泡**左侧**。
//! 图标用 Telegram 符号字体的 `SummaryCollapse`（未摘要）/ `SummaryExpand`
//! （摘要生效），对角两颗品牌色 ✦ 星光，悬停时
//!   两颗交替闪一下。
//! - **摘要头**（`header`）：回复引用样式（左侧 3pt 品牌竖条 + 10% 品牌底色 +
//!   「AI 摘要」/「点击查看原文」两行蓝字），插在气泡内容最前面——媒体消息在
//! 图片 / 视频**上方**。
//! - **摘要正文**：原位替换正文 / caption（`active_content` 给文本消息用实体排版，
//!   媒体 caption 走同一套 `text::text_body`）。摘要生效期间原文隐藏，点摘要头 /
//!   摘要按钮切回原文。
//!
//! 状态由 `store::summary::SummaryStore` 持有，App 每帧把当前会话的快照写进
//! egui 临时数据（与翻译的 `translation::set` 同一套做法），本模块只读快照来画。

use std::sync::Arc;

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::i18n;
use crate::store::message::{MessageContent, MessageView, TextContent};
use crate::store::summary::{MessageSummary, SummaryPhase};
use crate::theme;
use crate::ui::components::telegram_symbols::{self, Symbol};
use crate::ui::components::widgets;

/// 气泡外摘要按钮直径（Width/Height 30、CornerRadius 15）。
pub const BUTTON: f32 = 30.0;
pub const GAP: f32 = 8.0;
/// 可摘要消息在气泡列里要额外让出的宽度：按钮 + 间距。
pub const SLOT: f32 = BUTTON + GAP;

fn overlay_id() -> egui::Id {
    egui::Id::unique("tdeeeg-message-summaries")
}

/// 当前会话的摘要快照（App 每帧写一次，切会话时写空表）。
#[derive(Clone, Debug, Default)]
pub struct SummaryOverlay {
    pub entries: Vec<(i64, MessageSummary)>,
}

/// 每帧由 App 写入。
pub fn set(ctx: &egui::Context, overlay: SummaryOverlay) {
    ctx.data_mut(|data| data.insert_temp(overlay_id(), Arc::new(overlay)));
}

pub fn overlay(ctx: &egui::Context) -> Option<Arc<SummaryOverlay>> {
    ctx.data(|data| data.get_temp::<Arc<SummaryOverlay>>(overlay_id()))
}

/// 某条消息的摘要状态（无则 None）。
pub fn entry(ctx: &egui::Context, message_id: i64) -> Option<MessageSummary> {
    overlay(ctx).and_then(|value| {
        value
            .entries
            .iter()
            .find(|(id, _)| *id == message_id)
            .map(|(_, summary)| summary.clone())
    })
}

/// 是否正在以摘要替换正文（摘要结果已到、用户停在摘要视图）。
pub fn shows_summary(ctx: &egui::Context, message_id: i64) -> bool {
    entry(ctx, message_id).is_some_and(|summary| summary.shows_summary())
}

/// 是否要画摘要头（有状态且停在摘要视图，含请求中 / 失败）。
pub fn has_header(ctx: &egui::Context, message_id: i64) -> bool {
    entry(ctx, message_id).is_some_and(|summary| summary.shows_header())
}

/// 摘要正文（原位替换正文 / caption 用）：摘要生效时返回带实体的正文，否则 None。
pub fn active_content(ctx: &egui::Context, message_id: i64) -> Option<TextContent> {
    let summary = entry(ctx, message_id)?;
    if !summary.shows_summary() {
        return None;
    }
    Some(TextContent {
        text: summary.text,
        preview: None,
        entities: summary.entities,
    })
}

/// 单条消息的内容签名（行高缓存 / 右对齐宽度探测都按它分桶）。
pub fn content_signature(ctx: &egui::Context, message_id: i64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match entry(ctx, message_id) {
        None => 0u8.hash(&mut hasher),
        Some(summary) => {
            (summary.phase as u8).hash(&mut hasher);
            summary.active.hash(&mut hasher);
            summary.text.len().hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// 整份摘要快照的指纹（只含影响行高的字段：阶段 / 摘要视图 / 正文长度）。
///
/// 摘要状态不落在 `MessageView` 上（App 每帧把快照写进 egui 临时数据），
/// 所以 `RowWindow` 的「列表形状指纹」必须显式带上它——否则摘要展开 / 结果
/// 异步回来时行高缓存不会重测，「只让被改写的那一行重新测量」就成了空话。
/// 摘要条数通常只有几条：O(摘要条数) 的标量扫描，比每帧对每条消息调
/// `content_signature`（O(消息数)）便宜得多。
pub fn fingerprint(ctx: &egui::Context) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let overlay = overlay(ctx);
    let len = overlay
        .as_ref()
        .map(|value| value.entries.len())
        .unwrap_or(0);
    len.hash(&mut hasher);
    if let Some(value) = overlay {
        for (id, summary) in &value.entries {
            id.hash(&mut hasher);
            (summary.phase as u8).hash(&mut hasher);
            summary.active.hash(&mut hasher);
            summary.text.len().hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// 消息是否显示摘要入口：不是自己发的、TDLib 下发了摘要语言标签，且正文 / caption 可读。
///
/// `outgoing` 在解析时已经排除频道贴文 / 频道身份发送。
///
/// 除文本消息外，带长 caption 的媒体 / 文件也算：TDLib 会给长 caption 的
/// `messagePhoto` 下发 `summary_language_code`（频道长贴常常是「图 + 长文」）。
pub fn can_summarize(msg: &MessageView) -> bool {
    if msg.outgoing || msg.summary_language_code.trim().is_empty() {
        return false;
    }
    // 摘要对象是「可读长文」：文本消息正文 / 媒体与文件的 caption。
    // 其它变体（贴纸、投票、服务消息……）即使带了语言标签也没有可替换的正文。
    let text = match &msg.content {
        MessageContent::Text(content) => content.text.as_str(),
        MessageContent::Media(media) => media.caption.as_str(),
        MessageContent::File(file) => file.caption.as_str(),
        _ => return false,
    };
    !text.trim().is_empty()
}

/// 气泡外圆形摘要按钮：返回是否被点击。
///
/// `bubble` 是气泡本体矩形；按钮贴气泡顶部外侧，自己消息放左边、对方消息放右边。
pub fn outside_button(ui: &mut Ui, msg: &MessageView, bubble: Rect) -> bool {
    if !can_summarize(msg) {
        return false;
    }
    let summary = entry(ui.ctx(), msg.id);
    let rect = if msg.outgoing {
        Rect::from_min_size(
            Pos2::new(bubble.left() - GAP - BUTTON, bubble.top()),
            Vec2::splat(BUTTON),
        )
    } else {
        Rect::from_min_size(
            Pos2::new(bubble.right() + GAP, bubble.top()),
            Vec2::splat(BUTTON),
        )
    };
    let response = ui.interact(
        rect,
        ui.scope_id().with(("message-summary", msg.id)),
        Sense::click(),
    );
    let hovered = response.hovered();
    paint_button(ui, rect, summary.as_ref(), hovered);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        super::emit_message_event(ui.ctx(), super::MessageUiEvent::Summary(msg.id));
        true
    } else {
        false
    }
}

/// 画圆钮本体（含请求中转圈 / 失败红字图标 / 对角 ✦ 星光）。
fn paint_button(ui: &Ui, rect: Rect, summary: Option<&MessageSummary>, hovered: bool) {
    let radius = BUTTON / 2.0;
    let corner = egui::CornerRadius::same(radius as u8);
    if hovered {
        widgets::glass_shadow(ui, rect, corner);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(66));
    }
    ui.painter()
        .rect_filled(rect, corner, theme::glass_surface());
    if hovered {
        ui.painter()
            .rect_filled(rect, corner, theme::brand().gamma_multiply(0.10));
    }
    ui.painter().rect_stroke(
        rect,
        corner,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let inner = Rect::from_center_size(rect.center(), Vec2::splat(BUTTON - 16.0));
    match summary {
        Some(summary) if summary.phase == SummaryPhase::Pending => {
            widgets::spinner_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(14.0)));
        }
        Some(summary) if summary.phase == SummaryPhase::Error => {
            // 失败：图标压成错误色，点一下重试。
            paint_glyph(ui, inner, Symbol::SummaryCollapse, theme::error());
        }
        Some(summary) => {
            let glyph = if summary.active {
                Symbol::SummaryExpand
            } else {
                Symbol::SummaryCollapse
            };
            paint_glyph(
                ui,
                inner,
                glyph,
                if hovered {
                    theme::brand()
                } else {
                    theme::text_muted()
                },
            );
        }
        None => paint_glyph(
            ui,
            inner,
            Symbol::SummaryCollapse,
            if hovered {
                theme::brand()
            } else {
                theme::text_muted()
            },
        ),
    }
    // 左下 / 右上两颗纯字符 ✦（summary-sparkle）：按时间交替明灭
    // （10fps 的 repaint 足够，别为两颗字符把整个界面拉成高帧率）。
    let now = ui.input(|input| input.time) as f32;
    let phase = (now * 3.2).sin();
    let (alpha_a, alpha_b) = (
        0.30 + 0.70 * phase.max(0.0),
        0.30 + 0.70 * (-phase).max(0.0),
    );
    paint_sparkle(
        ui,
        Pos2::new(rect.left() + 10.0, rect.bottom() - 10.0),
        8.0,
        theme::brand().gamma_multiply(alpha_a),
    );
    paint_sparkle(
        ui,
        Pos2::new(rect.right() - 10.0, rect.top() + 10.0),
        8.0,
        theme::brand().gamma_multiply(alpha_b),
    );
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(100));
}

/// 纯字符 ✦ 星光：字号 size，中心落在 center。
fn paint_sparkle(ui: &Ui, center: Pos2, size: f32, color: Color32) {
    if crate::theme::sparkle_font_available() {
        let galley = ui.painter().layout_no_wrap(
            "✦".to_owned(),
            FontId::new(
                size,
                egui::FontFamily::Name(crate::theme::SPARKLE_FAMILY.into()),
            ),
            color,
        );
        let pos = Pos2::new(
            center.x - galley.size().x * 0.5,
            center.y - galley.size().y * 0.5,
        );
        ui.painter().galley(pos, galley, color);
        return;
    }
    // 系统里没有含 ✦ 的字体时手画四角星兜底（两个细长菱形叠成星形）。
    let half = size * 0.5;
    let thin = (size * 0.16).max(0.6);
    let diamond = |hx: f32, hy: f32| {
        vec![
            center + Vec2::new(0.0, -hy),
            center + Vec2::new(hx, 0.0),
            center + Vec2::new(0.0, hy),
            center + Vec2::new(-hx, 0.0),
        ]
    };
    ui.painter().add(egui::Shape::convex_polygon(
        diamond(thin, half),
        color,
        Stroke::NONE,
    ));
    ui.painter().add(egui::Shape::convex_polygon(
        diamond(half, thin),
        color,
        Stroke::NONE,
    ));
}

fn paint_glyph(ui: &Ui, rect: Rect, symbol: Symbol, color: Color32) {
    telegram_symbols::paint_symbol(ui, symbol, rect, color);
}

/// 摘要头（回复引用样式，插在气泡内容最前面）：
/// 左侧 3pt 品牌竖条 + 10% 品牌底色 + 「AI 摘要」/ 副标题两行蓝字。
///
/// 副标题：Ready = 「点击查看原文」（点击切回原文）；Pending = 转圈 +「加载中…」；
/// Error = 「请重试」。整块可点击，点击发 `MessageUiEvent::Summary`。
///
/// 返回本帧是否画了摘要头（调用方据此补与下方内容的间距）。
pub fn header(ui: &mut Ui, message_id: i64) -> bool {
    let Some(summary) = entry(ui.ctx(), message_id) else {
        return false;
    };
    if !summary.shows_header() {
        return false;
    }
    let available = ui.available_width().max(120.0);
    let pad_left = 10.0;
    let pad_right = 8.0;
    let pad_y = 6.0;
    let text_width = (available - pad_left - pad_right).max(1.0);
    let title = i18n::tr_owned("own.ui.ai_summary");
    let hint = i18n::tr_owned("SummarySubtitle");
    let loading = i18n::tr_owned("Loading");
    let retry = i18n::tr_owned("TryAgain");

    let title_font = FontId::proportional(13.0);
    let line_font = FontId::proportional(12.0);
    let title_galley = ui
        .painter()
        .layout(title, title_font, theme::brand(), text_width);
    let (line_galley, line_color) = match summary.phase {
        SummaryPhase::Ready => (
            ui.painter()
                .layout(hint, line_font.clone(), theme::brand(), text_width),
            theme::brand(),
        ),
        SummaryPhase::Pending => (
            ui.painter()
                .layout(loading, line_font.clone(), theme::text_muted(), text_width),
            theme::text_muted(),
        ),
        SummaryPhase::Error => (
            ui.painter()
                .layout(retry, line_font, theme::error(), text_width),
            theme::error(),
        ),
    };
    let spinner_side = 12.0;
    let line_height = line_galley.size().y.max(spinner_side);
    let height = pad_y * 2.0 + title_galley.size().y + 2.0 + line_height;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(available, height), Sense::click());
    let hovered = response.hovered();
    // 回复引用样式：10% 品牌底色 + 左侧 3pt 竖条。
    let tint = if hovered { 0.16 } else { 0.10 };
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(4),
        theme::brand().gamma_multiply(tint),
    );
    let bar = Rect::from_min_max(rect.left_top(), Pos2::new(rect.left() + 3.0, rect.bottom()));
    ui.painter().rect_filled(
        bar,
        egui::CornerRadius {
            nw: 4,
            sw: 4,
            ..Default::default()
        },
        theme::brand(),
    );
    let x = rect.left() + pad_left;
    let mut y = rect.top() + pad_y;
    ui.painter()
        .galley(Pos2::new(x, y), title_galley.clone(), theme::brand());
    y += title_galley.size().y + 2.0;
    let line_y = y + (line_height - line_galley.size().y) * 0.5;
    if summary.phase == SummaryPhase::Pending {
        widgets::spinner_at(
            ui,
            Rect::from_min_size(Pos2::new(x, y), Vec2::splat(spinner_side)),
        );
        ui.painter().galley(
            Pos2::new(x + spinner_side + 6.0, line_y),
            line_galley,
            line_color,
        );
    } else {
        ui.painter()
            .galley(Pos2::new(x, line_y), line_galley, line_color);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        super::emit_message_event(ui.ctx(), super::MessageUiEvent::Summary(message_id));
    }
    if summary.phase == SummaryPhase::Pending {
        // 转圈需要持续重绘（45ms ≈ 22fps，和 loaders 的节奏一致）。
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(45));
    }
    true
}
