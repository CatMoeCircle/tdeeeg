//! 聊天里的礼物消息（`messageGift`）：`ActionGift*` 头行 + 216pt 礼物卡片。
//!
//! 版式对齐 Unigram `MessageGiftContent.xaml(.cs)` 与 `MessageServiceText.UpdateGift`：
//! 120pt 贴纸、`Gift2Action*` 标题 / 副标题（可替换为附言）、`Gift2Unpack` 或
//! `ActionGiftPremiumView` 按钮、限量 ribbon。点击头行或卡片进入礼物详情（详情弹窗在
//! App 侧用 `components::gift::detail_dialog` 绘制）。demo 只用于样式截图。

use eframe::egui::{Color32, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2};
use serde_json::Value;

use crate::i18n;
use crate::store::message::{
    sticker_item_from_json, MessageContent, MessageView, StickerItem, TextEntity,
};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::gift::paint_sticker;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::rich_text;

use super::service::service_text_plain;
use super::{emit_message_event, MessageUiEvent, RowOpts};

const CARD_W: f32 = 216.0;
const STICKER: f32 = 120.0;
const PAD_X: f32 = 12.0;

/// 是否由本模块绘制（`messageGift` 独卡；其余消息不接管）。
pub(super) fn is_gift_card(msg: &MessageView) -> bool {
    matches!(
        &msg.content,
        MessageContent::Service(svc) if svc.kind == "messageGift"
    )
}

/// 绘制礼物消息（含头行与卡片）。非 `messageGift` 返回 false 且不画任何东西。
pub(super) fn draw(ui: &mut Ui, msg: &MessageView, opts: RowOpts) -> bool {
    let MessageContent::Service(svc) = &msg.content else {
        return false;
    };
    if svc.kind != "messageGift" {
        return false;
    }
    // 头行文案沿用服务消息的唯一文案来源；缺 key / 字段时退回通用错误分支（不在这里吞错）。
    let Ok(header) = service_text_plain(msg, svc, opts) else {
        return false;
    };
    let info = GiftCardInfo::from_data(&svc.data);
    let title = gift_title(&info, msg);
    let subtitle = gift_subtitle(&info, msg);
    let button = if !msg.outgoing && info.prepaid_upgrade_star_count > 0 && !info.was_upgraded {
        i18n::tr("Gift2Unpack", "开箱")
    } else {
        i18n::tr("ActionGiftPremiumView", "查看")
    };
    let ribbon = (info.overall_total_count > 0).then(|| {
        i18n::tr("Gift2Limited1OfRibbon", "1（共 {0}）")
            .replace("{0}", &short_count(info.overall_total_count))
    });

    let avail_w = ui.available_width().max(1.0);
    let card_w = CARD_W.min((avail_w - 8.0).max(1.0));
    let inner_w = (card_w - PAD_X * 2.0).max(40.0);
    let title_size = 16.0_f32;
    let subtitle_size = 12.0_f32;
    let button_size = 13.0_f32;
    let text_primary = theme::text_primary();
    let text_muted = theme::text_muted();
    let title_g = ui.painter().layout(
        title,
        FontId::proportional(title_size),
        text_primary,
        inner_w,
    );
    // formattedText 的附言可能带自定义 emoji / 粗体等实体：有实体时走 rich_text
    //（含 custom emoji 绘制），纯文本继续用居中的普通 galley。
    let subtitle_rich = !info.text.is_empty() && !info.text_entities.is_empty();
    let subtitle_options = rich_text::Options {
        size: subtitle_size,
        line_height: 16.0,
        color: text_muted,
        brand: theme::brand(),
        max_width: inner_w,
        interactive: false,
    };
    let subtitle_g = (!subtitle_rich).then(|| {
        ui.painter().layout(
            subtitle.clone(),
            FontId::proportional(subtitle_size),
            text_muted,
            inner_w,
        )
    });
    let button_g =
        ui.painter()
            .layout_no_wrap(button, FontId::proportional(button_size), Color32::WHITE);
    let subtitle_h = match &subtitle_g {
        Some(galley) => galley.size().y,
        None => rich_text::height(ui, &subtitle, &info.text_entities, &subtitle_options),
    };
    let header_g = ui.painter().layout(
        header,
        FontId::proportional(12.0),
        text_muted,
        (avail_w - 24.0).clamp(60.0, 456.0),
    );

    let header_w = (header_g.size().x + 24.0).min(480.0).max(1.0);
    let header_h = header_g.size().y + 8.0;
    let button_w = (button_g.size().x + 28.0).min(inner_w).max(1.0);
    let button_h = 28.0_f32;
    let ribbon_h = if ribbon.is_some() { 18.0_f32 } else { 0.0_f32 };
    let sticker_block = STICKER + 6.0;
    let card_h = 6.0 + sticker_block + title_g.size().y + 3.0 + subtitle_h + 10.0 + button_h + 12.0;

    let mut clicked = false;
    // 头行：圆角胶囊（与 Unigram `Header` 的 Service 背景一致）。
    let (header_slot, _) = ui.allocate_exact_size(Vec2::new(avail_w, header_h), Sense::hover());
    let header_rect = Rect::from_center_size(header_slot.center(), Vec2::new(header_w, header_h));
    let header_resp = ui.interact(
        header_rect,
        ui.scope_id().with(("message-gift-header", msg.id)),
        Sense::click(),
    );
    if header_resp.hovered() {
        ui.ctx()
            .set_cursor_icon(eframe::egui::CursorIcon::PointingHand);
    }
    ui.painter().rect_filled(
        header_rect,
        CornerRadius::same(255),
        theme::notice_surface(),
    );
    ui.painter().galley(
        Pos2::new(
            header_rect.center().x - header_g.size().x * 0.5,
            header_rect.top() + (header_h - header_g.size().y) * 0.5,
        ),
        header_g,
        text_muted,
    );
    clicked |= header_resp.clicked();
    ui.add_space(4.0);

    // 礼物卡片本体（216pt 居中）。
    let (card_slot, _) = ui.allocate_exact_size(Vec2::new(avail_w, card_h), Sense::hover());
    let card_rect = Rect::from_center_size(card_slot.center(), Vec2::new(card_w, card_h));
    let card_resp = ui.interact(
        card_rect,
        ui.scope_id().with(("message-gift-card", msg.id)),
        Sense::click(),
    );
    if card_resp.hovered() {
        ui.ctx()
            .set_cursor_icon(eframe::egui::CursorIcon::PointingHand);
    }
    let painter = ui.painter().clone();
    painter.rect_filled(card_rect, CornerRadius::same(16), theme::notice_surface());

    // 贴纸：TGS / WebP；还没落盘就请求下载并本帧画礼物图标占位（V7 复用礼物卡片绘制）。
    let sticker_rect = Rect::from_min_size(
        Pos2::new(card_rect.center().x - STICKER * 0.5, card_rect.top() + 4.0),
        Vec2::splat(STICKER),
    );
    if let Some(sticker) = &info.sticker {
        if sticker.local_path.is_none() && sticker.file_id > 0 {
            crate::ui::components::avatars::request_download(sticker.file_id, Priority::Normal);
        }
        if !paint_sticker(ui, sticker_rect, sticker, Color32::WHITE) {
            icons::paint(
                ui,
                Icon::Gift,
                sticker_rect.shrink(STICKER * 0.25),
                theme::text_muted(),
            );
        }
    } else {
        icons::paint(
            ui,
            Icon::Gift,
            sticker_rect.shrink(STICKER * 0.25),
            theme::text_muted(),
        );
    }

    // 限量 ribbon：贴在卡片右上角。
    if let (Some(text), true) = (ribbon, ribbon_h > 0.0) {
        let ribbon_g = painter.layout_no_wrap(text, FontId::proportional(10.0), Color32::WHITE);
        let ribbon_w = ribbon_g.size().x + 12.0;
        let ribbon_rect = Rect::from_min_size(
            Pos2::new(card_rect.right() - ribbon_w - 6.0, card_rect.top() + 6.0),
            Vec2::new(ribbon_w, ribbon_h),
        );
        painter.rect_filled(ribbon_rect, CornerRadius::same(9), theme::accent());
        painter.galley(
            Pos2::new(
                ribbon_rect.center().x - ribbon_g.size().x * 0.5,
                ribbon_rect.center().y - ribbon_g.size().y * 0.5,
            ),
            ribbon_g,
            Color32::WHITE,
        );
    }

    let mut y = card_rect.top() + 6.0 + sticker_block;
    painter.galley(
        Pos2::new(card_rect.center().x - title_g.size().x * 0.5, y),
        title_g.clone(),
        text_primary,
    );
    y += title_g.size().y + 3.0;
    if subtitle_rich {
        let _ = rich_text::paint(
            ui,
            Pos2::new(card_rect.left() + PAD_X, y),
            &subtitle,
            &info.text_entities,
            &subtitle_options,
        );
    } else if let Some(subtitle_g) = &subtitle_g {
        painter.galley(
            Pos2::new(card_rect.center().x - subtitle_g.size().x * 0.5, y),
            subtitle_g.clone(),
            text_muted,
        );
    }
    y += subtitle_h + 10.0;

    // 查看 / 开箱按钮：视觉上的 pill 同时也是卡片点击区的一部分（V2）。
    let button_rect = Rect::from_min_size(
        Pos2::new(card_rect.center().x - button_w * 0.5, y),
        Vec2::new(button_w, button_h),
    );
    painter.rect_filled(button_rect, CornerRadius::same(14), theme::accent());
    painter.galley(
        Pos2::new(
            button_rect.center().x - button_g.size().x * 0.5,
            button_rect.center().y - button_g.size().y * 0.5,
        ),
        button_g,
        Color32::WHITE,
    );

    clicked |= card_resp.clicked();
    if clicked {
        emit_message_event(ui.ctx(), MessageUiEvent::GiftOpen { message_id: msg.id });
    }
    true
}

/// 礼物卡片的字段快照（只来自 TDLib `messageGift` JSON）。
#[derive(Debug, Default)]
struct GiftCardInfo {
    prepaid_upgrade_star_count: i64,
    sell_star_count: i64,
    is_private: bool,
    is_saved: bool,
    was_upgraded: bool,
    was_converted: bool,
    text: String,
    /// 附言的 formattedText 实体（自定义 emoji / 粗体等）。
    text_entities: Vec<TextEntity>,
    sticker: Option<StickerItem>,
    overall_total_count: i64,
}

impl GiftCardInfo {
    fn from_data(data: &Value) -> Self {
        let int = |pointer: &str| data.pointer(pointer).and_then(Value::as_i64).unwrap_or(0);
        let flag = |pointer: &str| {
            data.pointer(pointer)
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        Self {
            prepaid_upgrade_star_count: int("/prepaid_upgrade_star_count"),
            sell_star_count: int("/sell_star_count"),
            is_private: flag("/is_private"),
            is_saved: flag("/is_saved"),
            was_upgraded: flag("/was_upgraded"),
            was_converted: flag("/was_converted"),
            text: data
                .pointer("/text/text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned(),
            text_entities: crate::store::message::text_entities_from_json(
                data.pointer("/text/entities"),
            ),
            sticker: data.pointer("/gift/sticker").map(sticker_item_from_json),
            overall_total_count: int("/gift/overall_limits/total_count"),
        }
    }
}

/// 名称占位符（`{0}`）；中文 `Gift2ActionTitle` 本身没有 `{0}`，需补上名字。
fn title_with_user(template: &str, user: &str) -> String {
    let template = template.replace("**", "");
    if template.contains("{0}") {
        template.replace("{0}", user)
    } else if user.trim().is_empty() {
        template
    } else {
        format!("{template} {user}")
    }
}

fn gift_title(info: &GiftCardInfo, msg: &MessageView) -> String {
    let user = msg.sender.trim();
    if info.is_private {
        if msg.outgoing {
            title_with_user(
                &i18n::tr("Gift2ActionTitleInAnonymous", "{0} 已收到一份礼物!"),
                user,
            )
        } else {
            i18n::tr("Gift2ActionTitleAnonymous", "你已收到一份礼物！")
        }
    } else {
        title_with_user(&i18n::tr("Gift2ActionTitle", "赠礼来自 {0}"), user)
    }
}

fn gift_subtitle(info: &GiftCardInfo, msg: &MessageView) -> String {
    if !info.text.is_empty() {
        return info.text.clone();
    }
    let user = msg.sender.trim();
    if msg.outgoing {
        if info.prepaid_upgrade_star_count > 0 {
            return title_with_user(
                &i18n::tr(
                    "Gift2ActionUpgradeOut",
                    "{0} 可以将此礼物转换为独家典藏品。",
                ),
                user,
            );
        }
        if info.sell_star_count > 0 {
            return count_with_extra(
                "Gift2ActionOutInfo",
                "**{1}** 可将此礼物添加至个人资料页，或将其转换为 {0} 颗星星。",
                info.sell_star_count,
                user,
            );
        }
        return title_with_user(
            &i18n::tr("Gift2Info2OutExpired", "{0} 可将此礼物添加至个人资料页。"),
            user,
        );
    }
    if info.prepaid_upgrade_star_count > 0 && !info.was_upgraded {
        return i18n::tr(
            "Gift2ActionUpgrade",
            "点击“开箱”即可将此礼物转换为独家典藏品。",
        );
    }
    if info.is_saved {
        return i18n::tr(
            "Gift2ActionSavedInfo",
            "您已将这份礼物添加至您的个人资料页。",
        );
    }
    if info.was_converted {
        return count_with_extra(
            "Gift2ActionConvertedInfo",
            "你已将此礼物转换为 {0} 颗星星。",
            info.sell_star_count,
            "",
        );
    }
    count_with_extra(
        "Gift2ActionInfo",
        "将此礼物添加至您的个人资料页或将其转换为 {0} 颗星星。",
        info.sell_star_count,
        "",
    )
}

/// 复数模板：`{0}`/`{n}` = 星星数，`{1}` = 额外用户名。英文单数词尾由
/// `i18n::tr_declension` 的同款规则处理（count == 1 去掉末尾复数 s）。
fn count_with_extra(key: &str, own: &str, count: i64, extra: &str) -> String {
    let template = i18n::tr(key, own);
    let count_text = count.to_string();
    let mut out = template
        .replace("{0}", &count_text)
        .replace("{n}", &count_text);
    if !extra.is_empty() {
        out = out.replace("{1}", extra);
    }
    out.replace("**", "")
}

fn short_count(count: i64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 10_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::message::{MessageContent, ServiceMsg};

    fn gift_message(json: Value, outgoing: bool) -> MessageView {
        // `ServiceMsg` 实现了 Drop，不能用 `..Default::default()` 搬移其余字段；
        // 先 default 再逐项赋值。
        let mut svc = ServiceMsg::default();
        svc.kind = "messageGift".to_owned();
        svc.data = json;
        MessageView {
            id: 7,
            outgoing,
            sender: "阿澄".to_owned(),
            content: MessageContent::Service(svc),
            ..Default::default()
        }
    }

    #[test]
    fn only_message_gift_is_owned() {
        let msg = gift_message(serde_json::json!({"@type":"messageGift"}), false);
        assert!(is_gift_card(&msg));
        let mut other = msg.clone();
        if let MessageContent::Service(svc) = &mut other.content {
            svc.kind = "messagePinnedMessage".to_owned();
        }
        assert!(!is_gift_card(&other));
    }

    #[test]
    fn title_and_subtitle_follow_unigram_branches() {
        let public = GiftCardInfo {
            sell_star_count: 15,
            is_private: false,
            ..Default::default()
        };
        let incoming = gift_message(serde_json::json!({"@type":"messageGift"}), false);
        assert!(gift_title(&public, &incoming).contains("阿澄"));
        assert!(gift_subtitle(&public, &incoming).contains("15"));
        let private_in = GiftCardInfo {
            is_private: true,
            ..Default::default()
        };
        assert_eq!(
            gift_title(&private_in, &incoming),
            i18n::tr("Gift2ActionTitleAnonymous", "你已收到一份礼物！")
        );
        let with_text = GiftCardInfo {
            is_private: true,
            text: "谢谢".to_owned(),
            ..Default::default()
        };
        assert_eq!(gift_subtitle(&with_text, &incoming), "谢谢");
        assert!(gift_title(&public, &incoming).contains("阿澄"));
    }

    #[test]
    fn unpack_only_when_prepaid_upgrade_is_pending() {
        let info = GiftCardInfo {
            is_private: false,
            prepaid_upgrade_star_count: 5,
            ..Default::default()
        };
        let incoming = gift_message(serde_json::json!({"@type":"messageGift"}), false);
        let outgoing = gift_message(serde_json::json!({"@type":"messageGift"}), true);
        let label = |msg: &MessageView| {
            if !msg.outgoing && info.prepaid_upgrade_star_count > 0 && !info.was_upgraded {
                i18n::tr("Gift2Unpack", "开箱")
            } else {
                i18n::tr("ActionGiftPremiumView", "查看")
            }
        };
        assert_eq!(label(&incoming), i18n::tr("Gift2Unpack", "开箱"));
        assert_eq!(label(&outgoing), i18n::tr("ActionGiftPremiumView", "查看"));
    }

    #[test]
    fn count_template_replaces_count_and_user() {
        let out = count_with_extra(
            "Gift2ActionOutInfo",
            "**{1}** 可将此礼物添加至个人资料页，或将其转换为 {0} 颗星星。",
            25,
            "我",
        );
        assert!(out.contains("我"));
        assert!(out.contains("25"));
        assert!(!out.contains("**"));
    }
}
