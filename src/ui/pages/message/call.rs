//! 通话结束消息（messageCall）：品牌色圆形图标 + 标题 + 方向箭头/状态。
//!
//! - 整卡等宽 224pt，上下内边距 4pt；
//! - 48pt 品牌色圆底 + 白色通话图标（视频通话用 Video，语音用 PhoneCall）；
//! - 标题 15pt 半粗；第二行方向箭头（自己拨出朝右上、来电朝左下，
//!   未接/拒接红色、接通绿色）+ 状态文案 13pt。
//!
//! 状态行说明：把「今天 14 · 通话时长 1」画在卡片里，气泡外不再画状态行。
//! 本项目外壳 mod.rs 统一在气泡下方
//! 画时间/已读行，若卡片再写一遍时间就重复了；所以卡片第二行只写「已接通 · 通话时长
//! 1:23」/「未接通」，时间交给外壳状态行。
//!
//! 契约见 ui/message/mod.rs 模块文档：命中本部件负责的类型时绘制并返回 true，
//! 否则不绘制任何东西、返回 false。

use eframe::egui::{
    Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, Ui, UiBuilder, Vec2,
};

use super::duration_text;
use crate::store::message::{CallMsg, MessageContent, MessageView};
use crate::theme;
use crate::ui::components::icons::{self, Icon};

/// 通话卡固定宽度（内容驱动）：所有通话气泡等宽
/// 只有 available 更小时才收缩，不用 available 铺满。
const CALL_W: f32 = 224.0;
/// 圆形图标直径 48pt。
const ICON: f32 = 48.0;
/// 圆内图标字号 22pt。
const ICON_GLYPH: f32 = 22.0;
/// 图标与文字列之间 12pt。
const GAP: f32 = 12.0;
/// 上下内边距 4pt。
const PAD_Y: f32 = 4.0;
/// 标题字号 15pt。
const TITLE_SIZE: f32 = 15.0;
/// 状态行字号 13pt。
const STATUS_SIZE: f32 = 13.0;
/// 标题与状态行之间 2pt。
const TITLE_STATUS_GAP: f32 = 2.0;
/// 方向箭头边长 14pt。
const ARROW: f32 = 14.0;
/// 箭头与状态文字之间 4pt。
const ARROW_GAP: f32 = 4.0;

pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool {
    let MessageContent::Call(call) = &msg.content else {
        return false;
    };
    // 自己发的消息气泡继承 right_to_left 布局，这里强制自上而下左对齐，
    // 否则图标 / 文字列会被排成一行。
    let _ = ui.scope_builder(
        UiBuilder::new().layout(Layout::top_down(Align::Min)),
        |ui| {
            // 关闭默认 item_spacing，间距全部用固定 pt。
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let width = ui.available_width().min(CALL_W);
            ui.set_width(width);
            call_body(ui, msg, call, width);
        },
    );
    true
}

fn call_body(ui: &mut Ui, msg: &MessageView, call: &CallMsg, width: f32) {
    // 方向优先看消息本身的 is_outgoing（CallMsg.outgoing 来自 content 的 is_outgoing，
    // 某些 TDLib 版本里可能缺省，这里两者取或，保证箭头/标题方向与消息行一致）。
    let outgoing = call.outgoing || msg.outgoing;
    let missed = is_missed(&call.reason);
    let title = title_text(call, outgoing);
    let status = status_text(call);
    // 未接/拒接：箭头与状态文字用主题红；接通：绿色。
    let status_color = if missed {
        theme::error()
    } else {
        theme::ONLINE_GREEN
    };

    let text_x = ICON + GAP;
    let text_w = (width - text_x).max(48.0);
    let title_galley = ui.painter().layout(
        title,
        FontId::proportional(TITLE_SIZE),
        theme::text_primary(),
        text_w,
    );
    let status_w = (text_w - ARROW - ARROW_GAP).max(24.0);
    let status_galley = ui.painter().layout(
        status,
        FontId::proportional(STATUS_SIZE),
        status_color,
        status_w,
    );
    let title_h = title_galley.size().y;
    let status_h = status_galley.size().y;
    let text_h = title_h + TITLE_STATUS_GAP + status_h;
    let height = (text_h + PAD_Y * 2.0).max(ICON + PAD_Y * 2.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter();

    // 圆形图标底：主题色圆 + 白色字形（未接通也保持主题色，红绿只体现在状态行）。
    let circle_center = Pos2::new(rect.left() + ICON * 0.5, rect.center().y);
    painter.circle_filled(circle_center, ICON * 0.5, theme::brand());
    let icon = if call.video {
        Icon::Video
    } else {
        Icon::PhoneCall
    };
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(circle_center, Vec2::splat(ICON_GLYPH)),
        theme::on_brand(),
    );

    // 文本块整体垂直居中：标题（15pt 微粗）+ 2pt + 状态行。
    let title_pos = Pos2::new(rect.left() + text_x, rect.center().y - text_h * 0.5);
    painter.galley(
        title_pos + Vec2::new(0.35, 0.0),
        title_galley.clone(),
        theme::text_primary(),
    );
    painter.galley(title_pos, title_galley, theme::text_primary());

    // 状态行：方向箭头 + 状态文案；箭头对齐状态行首行中线（换行时不会掉到第二行）。
    let status_y = title_pos.y + title_h + TITLE_STATUS_GAP;
    let first_line = status_h.min(STATUS_SIZE * 1.4);
    let arrow_rect = Rect::from_center_size(
        Pos2::new(
            rect.left() + text_x + ARROW * 0.5,
            status_y + first_line * 0.5,
        ),
        Vec2::splat(ARROW),
    );
    paint_arrow(ui, arrow_rect, outgoing, status_color);
    painter.galley(
        Pos2::new(rect.left() + text_x + ARROW + ARROW_GAP, status_y),
        status_galley,
        status_color,
    );
}

/// 方向箭头：自己拨出朝右上（↗）、来电朝左下（↙）。
/// 没有现成的方向箭头图标，按 Lucide ArrowUpRight / ArrowDownLeft 的比例用三条短线拼：
/// 斜杆 + 箭头头部的两条边，线宽 1.8（stroke-width 3 按 14/24 缩放）。
fn paint_arrow(ui: &Ui, rect: Rect, outgoing: bool, color: Color32) {
    let painter = ui.painter();
    let stroke = Stroke::new(1.8, color);
    let r = rect.shrink(1.5);
    let head = (r.width() * 0.42).max(4.0);
    if outgoing {
        let tip = r.right_top();
        painter.line_segment([r.left_bottom(), tip], stroke);
        painter.line_segment([tip, tip - Vec2::new(head, 0.0)], stroke);
        painter.line_segment([tip, tip + Vec2::new(0.0, head)], stroke);
    } else {
        let tip = r.left_bottom();
        painter.line_segment([r.right_top(), tip], stroke);
        painter.line_segment([tip, tip + Vec2::new(head, 0.0)], stroke);
        painter.line_segment([tip, tip - Vec2::new(0.0, head)], stroke);
    }
}

/// 未接 / 拒接：这两种 discard_reason 没有通话时长，方向箭头与状态行标红。
fn is_missed(reason: &str) -> bool {
    matches!(
        reason,
        "callDiscardReasonMissed" | "callDiscardReasonDeclined"
    )
}

/// 标题：方向 + 未接通原因。
fn title_text(call: &CallMsg, outgoing: bool) -> String {
    let video = call.video;
    let reason = call.reason.as_str();
    if outgoing {
        if reason == "callDiscardReasonMissed" {
            if video {
                crate::i18n::tr("CallMessageVideoOutgoingMissed", "CallMessageVideoOutgoingMissed")
            } else {
                crate::i18n::tr("CallMessageOutgoingMissed", "CallMessageOutgoingMissed")
            }
        } else if video {
            crate::i18n::tr("CallMessageVideoOutgoing", "CallMessageVideoOutgoing")
        } else {
            crate::i18n::tr("CallMessageOutgoing", "CallMessageOutgoing")
        }
    } else if reason == "callDiscardReasonMissed" {
        if video {
            crate::i18n::tr("CallMessageVideoIncomingMissed", "CallMessageVideoIncomingMissed")
        } else {
            crate::i18n::tr("CallMessageIncomingMissed", "CallMessageIncomingMissed")
        }
    } else if reason == "callDiscardReasonDeclined" {
        if video {
            crate::i18n::tr_owned("own.message.eclined_video_call_751874b5").to_owned()
        } else {
            crate::i18n::tr_owned("own.message.eclined_fd90332a").to_owned()
        }
    } else if video {
        crate::i18n::tr("CallMessageVideoIncoming", "CallMessageVideoIncoming")
    } else {
        crate::i18n::tr("CallMessageIncoming", "CallMessageIncoming")
    }
}

/// 状态行：接通写「已接通 · 通话时长 1:23」，未接通只写「未接通」。
fn status_text(call: &CallMsg) -> String {
    if call.duration > 0 && !is_missed(&call.reason) {
        crate::i18n::tr_owned("own.message.onnected_duration_3740ad96").replacen(
            "{}",
            &duration_text(call.duration),
            1,
        )
    } else {
        crate::i18n::tr_owned("own.message.ot_connected_45209293").to_owned()
    }
}
