//! Stars 交易详情弹窗与交易类型文案。
//!
//! 点列表里的一笔交易 → 弹窗：
//! 顶部插图（礼物 / 对方头像 / 平台磁贴）+ 金额、说明、明细表（来自 / 到、通过、原价、
//! 交易号、日期），底部服务条款与「确定」。弹窗壳走 settings_kit::modal_dialog
//! （V5：信息型弹窗只有一种画法）。

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::settings::{Transaction, TxPlatform};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::platform_icons;
use crate::ui::components::settings_kit as kit;
use crate::ui::components::tg_icons::{self, TgIcon};

use super::types::{centered, paint_clipped, paragraph, GREEN};

/// 弹窗结果：本帧是否关闭、是否点了「复制交易号」。
pub(super) struct DetailOutcome {
    pub closed: bool,
    pub copied: bool,
}

/// TDLib 交易类型 → 语言包文案（列表副标题与详情标题共用）。
///
/// key 一律取语言包，中文是仓库兜底；
/// 平台名已经表达含义的类型（App Store / Google Play …）由平台行负责，这里返回空串。
pub(super) fn star_kind_label(kind: &str, count: i32) -> String {
    use crate::i18n::tr;
    match kind {
        "starTransactionTypeUserDeposit" => {
            tr("lng_credits_box_history_entry_gift_name", "收到礼物")
        }
        "starTransactionTypeGiftPurchase"
        | "starTransactionTypeGiftAuctionBid"
        | "starTransactionTypeGiftUpgradePurchase" => {
            tr("lng_credits_box_history_entry_gift_bought", "礼物")
        }
        "starTransactionTypeGiftSale" => tr(
            "lng_credits_box_history_entry_gift_converted",
            "已转换的礼物",
        ),
        "starTransactionTypeGiftTransfer" => {
            tr("lng_credits_box_history_entry_gift_transfer", "礼物转发")
        }
        "starTransactionTypeGiftUpgrade" | "starTransactionTypeGiftOriginalDetailsDrop" => {
            tr("lng_credits_box_history_entry_gift_upgrade", "升级收藏品")
        }
        "starTransactionTypePremiumBotDeposit" => {
            tr("lng_credits_box_history_entry_premium_bot", "Stars 充值")
        }
        "starTransactionTypeAppStoreDeposit" | "starTransactionTypeGooglePlayDeposit" => {
            tr("lng_credits_summary_history_entry_inner_in", "程序内购买")
        }
        "starTransactionTypeFragmentDeposit" => tr(
            "lng_credits_currency_summary_in_button",
            "通过 Fragment 充值",
        ),
        "starTransactionTypeFragmentWithdrawal" | "starTransactionTypeTelegramAdsWithdrawal" => {
            tr("lng_wallet_row_withdrawal", "提现")
        }
        "starTransactionTypeTelegramApiUsage" => tr(
            "lng_credits_box_history_entry_floodskip_about",
            "{count} 条消息",
        )
        .replace("{count}", &format!("{}", count.max(0))),
        "starTransactionTypePublicPostSearch" => {
            tr("lng_credits_box_history_entry_posts_search", "帖子搜索")
        }
        "starTransactionTypePaidMessageSend"
        | "starTransactionTypePaidMessageReceive"
        | "starTransactionTypePaidGroupCallMessageSend"
        | "starTransactionTypePaidGroupCallMessageReceive" => {
            tr("StarsTransactionMessageFee", "{0} 条消息的费用")
                .replace("{0}", &format!("{}", count.max(1)))
        }
        "starTransactionTypeChannelPaidReactionSend"
        | "starTransactionTypeChannelPaidReactionReceive"
        | "starTransactionTypePaidGroupCallReactionSend"
        | "starTransactionTypePaidGroupCallReactionReceive" => {
            tr("lng_credits_box_history_entry_reaction_name", "星星回应")
        }
        "starTransactionTypeBotSubscriptionPurchase"
        | "starTransactionTypeBotSubscriptionSale"
        | "starTransactionTypeChannelSubscriptionPurchase"
        | "starTransactionTypeChannelSubscriptionSale" => {
            tr("lng_credits_box_history_entry_subscription", "每月订阅费")
        }
        "starTransactionTypeBotPaidMediaPurchase"
        | "starTransactionTypeBotPaidMediaSale"
        | "starTransactionTypeChannelPaidMediaPurchase"
        | "starTransactionTypeChannelPaidMediaSale" => {
            tr("lng_credits_box_history_entry_media", "媒体")
        }
        "starTransactionTypePremiumPurchase" => {
            tr("StarsTransactionPremiumGift", "Telegram Premium")
        }
        "starTransactionTypeAffiliateProgramCommission" => {
            tr("lng_credits_box_history_entry_affiliate", "推荐计划")
        }
        "starTransactionTypeSuggestedPostPaymentSend"
        | "starTransactionTypeSuggestedPostPaymentReceive" => {
            tr("StarsTransactionSuggestedPost", "推荐帖子")
        }
        "starTransactionTypeGiveawayDeposit" => {
            tr("lng_credits_box_history_entry_giveaway_name", "收到奖品")
        }
        "starTransactionTypeBotInvoiceSale" | "starTransactionTypeBotInvoicePurchase" => {
            tr("lng_credits_box_history_entry_bot_invoice_name", "商品")
        }
        "starTransactionTypeBusinessBotTransferSend"
        | "starTransactionTypeBusinessBotTransferReceive" => {
            tr("lng_credits_box_history_entry_transfer", "Stars 转账")
        }
        _ => String::new(),
    }
}

/// 明细表的一行。
struct DetailRow {
    label: String,
    value: String,
    kind: RowKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowKind {
    /// 对方（头像 + 名字）。
    Peer,
    /// 普通文字（通过 / 日期）。
    Text,
    /// 星星数量（原价）。
    Stars,
    /// 交易号（多行文本 + 复制钮）。
    Id,
}

/// 弹「交易详情」弹窗（每帧调用；关闭由调用方清状态）。
pub(super) fn show(ctx: &egui::Context, tx: &Transaction) -> DetailOutcome {
    let title = star_kind_label(&tx.star_kind, tx.star_count);
    let ok_label = crate::i18n::tr("OK", "确定");
    let mut copied = false;
    let modal = kit::modal_dialog(
        ctx,
        "stars_tx_detail",
        &title,
        448.0,
        |ui| {
            let width = ui.available_width();
            paint_illustration(ui, tx, width);
            paint_amount(ui, tx, width);
            for line in hint_lines(tx) {
                paragraph(ui, &line, 12.0, theme::text_muted());
            }
            copied = paint_table(ui, tx, width);
            paint_terms(ui);
        },
        Some(|ui: &mut Ui| -> kit::ModalChoice {
            if kit::button(ui, &ok_label, true) {
                kit::ModalChoice::Primary
            } else {
                kit::ModalChoice::None
            }
        }),
    );
    DetailOutcome {
        closed: modal.closed || modal.primary,
        copied,
    }
}

/// 顶部插图：礼物放这笔交易自带的礼物贴纸，有对方用对方头像，平台交易用平台磁贴。
fn paint_illustration(ui: &mut Ui, tx: &Transaction, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 104.0), Sense::hover());
    let size = 88.0;
    let slot = Rect::from_center_size(
        Pos2::new(rect.center().x, rect.top() + 4.0 + size * 0.5),
        Vec2::splat(size),
    );
    if is_gift_kind(&tx.star_kind) {
        // 礼物插图用交易里的礼物贴纸（TGS / WebP），画法与资料页礼物详情一致；
        // 贴纸还没下载完 / 这笔交易没带贴纸时用矢量礼物图标顶上，不用 emoji 近似。
        if let Some(sticker) = &tx.gift {
            if crate::ui::components::gift::paint_sticker(
                ui,
                slot.shrink(4.0),
                sticker,
                Color32::WHITE,
            ) {
                return;
            }
        }
        tg_icons::paint(ui, TgIcon::Gift, slot.shrink(26.0), theme::text_muted());
        return;
    }
    if !tx.peer_title.is_empty() {
        avatars::paint_account(
            ui,
            slot,
            &tx.peer_title,
            tx.accent
                .unwrap_or_else(|| theme::avatar_color_index(&tx.peer_title) as u8),
            tx.photo.as_ref(),
            tx.peer_deleted,
            100,
            false,
            Priority::Normal,
        );
        return;
    }
    if let Some(platform) = tx.platform {
        platform_icons::tile(ui, platform, slot.shrink(12.0));
    }
}

/// 礼物类交易：插图放礼物贴纸，而不是对方头像。
fn is_gift_kind(kind: &str) -> bool {
    matches!(
        kind,
        "starTransactionTypeUserDeposit"
            | "starTransactionTypeGiftPurchase"
            | "starTransactionTypeGiftAuctionBid"
            | "starTransactionTypeGiftUpgradePurchase"
            | "starTransactionTypeGiftSale"
            | "starTransactionTypeGiftUpgrade"
            | "starTransactionTypeGiftTransfer"
            | "starTransactionTypeGiftPurchaseOffer"
            | "starTransactionTypeGiftOriginalDetailsDrop"
            | "starTransactionTypeUpgradedGiftPurchase"
            | "starTransactionTypeUpgradedGiftSale"
    )
}

/// 居中金额：28pt 数字 + 金星（详情页的主金额）。
fn paint_amount(ui: &mut Ui, tx: &Transaction, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 44.0), Sense::hover());
    let color = if tx.positive {
        GREEN
    } else {
        theme::text_primary()
    };
    let galley = ui
        .painter()
        .layout_no_wrap(tx.amount.clone(), FontId::proportional(28.0), color);
    let star = 20.0;
    let total = galley.size().x + 6.0 + star;
    let left = rect.center().x - total * 0.5;
    ui.painter().galley(
        Pos2::new(left, rect.center().y - galley.size().y * 0.5),
        galley.clone(),
        color,
    );
    tg_icons::paint(
        ui,
        TgIcon::StarColored,
        Rect::from_center_size(
            Pos2::new(left + galley.size().x + 6.0 + star * 0.5, rect.center().y),
            Vec2::splat(star),
        ),
        Color32::WHITE,
    );
}

/// 金额下方的说明行（付费消息的抽成比例 / 礼物入账说明 / 退款）。
fn hint_lines(tx: &Transaction) -> Vec<String> {
    let mut lines = Vec::new();
    if is_message_fee(&tx.star_kind) {
        let cut = tx.commission_per_mille.max(0) as f32 / 10.0;
        let payout = (100.0 - cut).round() as i32;
        // 语言包把百分号放在 {0} 里（{0} = "85%"），并且用 ** 标粗：
        // 这里补上百分号并去掉粗体标记，别让正文露出星号。
        lines.push(
            crate::i18n::tr(
                "StarsTransactionMessageFeeInfo",
                "每逢收到一条消息，你将获取设置费用的 {0}。",
            )
            .replace("{0}", &format!("{payout}%"))
            .replace("**", ""),
        );
    } else if tx.star_kind == "starTransactionTypeUserDeposit" {
        lines.push(
            crate::i18n::tr(
                "lng_credits_box_history_entry_gift_in_about",
                "使用星星解锁 Telegram 上的内容和服务。",
            )
            .replace("{link}", ""),
        );
    }
    if tx.refund {
        lines.push(crate::i18n::tr("lng_channel_earn_history_return", "退款"));
    }
    lines
}

fn is_message_fee(kind: &str) -> bool {
    matches!(
        kind,
        "starTransactionTypePaidMessageSend"
            | "starTransactionTypePaidMessageReceive"
            | "starTransactionTypePaidGroupCallMessageSend"
            | "starTransactionTypePaidGroupCallMessageReceive"
    )
}

/// 明细表：来自 / 到、通过、原价、交易号、日期。返回是否点了复制钮。
fn paint_table(ui: &mut Ui, tx: &Transaction, width: f32) -> bool {
    let rows = detail_rows(tx);
    if rows.is_empty() {
        return false;
    }
    ui.add_space(10.0);
    // 标签列按文案实测宽度收：中文「交易号」很短，英文 Transaction ID 更长，
    // 固定 88 会把值挤到标签上（如「Transaction ID│demo-star-1」重叠）。
    let measured = rows
        .iter()
        .map(|row| {
            ui.painter()
                .layout_no_wrap(
                    row.label.clone(),
                    FontId::proportional(13.0),
                    theme::text_muted(),
                )
                .size()
                .x
        })
        .fold(56.0_f32, f32::max);
    let label_w = (measured + 24.0).clamp(64.0, 132.0);
    let label_bg = theme::segmented_track();
    let row_h = |kind: RowKind| if kind == RowKind::Id { 64.0 } else { 44.0 };
    let total: f32 = rows.iter().map(|row| row_h(row.kind)).sum();
    let (table, _) = ui.allocate_exact_size(Vec2::new(width, total), Sense::hover());
    // 标签列浅底铺满整块表，右侧值列逐行盖卡片色：圆角由外层描边收边。
    let clipped = ui.painter().with_clip_rect(table);
    clipped.rect_filled(
        Rect::from_min_size(table.min, Vec2::new(label_w, table.height())),
        0.0,
        label_bg,
    );
    let mut copied = false;
    let mut y = table.top();
    for (index, row) in rows.iter().enumerate() {
        let h = row_h(row.kind);
        let rect = Rect::from_min_size(Pos2::new(table.left(), y), Vec2::new(table.width(), h));
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(rect.left() + label_w, rect.top()),
                Vec2::new(rect.width() - label_w, h),
            ),
            0.0,
            theme::card_bg(),
        );
        paint_clipped(
            ui,
            Pos2::new(rect.left() + 12.0, rect.center().y - 8.5),
            &row.label,
            13.0,
            theme::text_muted(),
            label_w - 20.0,
        );
        if index + 1 < rows.len() {
            let line_y = rect.bottom();
            ui.painter().line_segment(
                [
                    Pos2::new(rect.left(), line_y),
                    Pos2::new(rect.right(), line_y),
                ],
                Stroke::new(1.0, theme::divider()),
            );
        }
        ui.painter().line_segment(
            [
                Pos2::new(rect.left() + label_w, rect.top()),
                Pos2::new(rect.left() + label_w, rect.bottom()),
            ],
            Stroke::new(1.0, theme::divider()),
        );
        let value_x = rect.left() + label_w + 12.0;
        let value_w = (rect.right() - 12.0 - value_x).max(24.0);
        match row.kind {
            RowKind::Peer => {
                let avatar = Rect::from_center_size(
                    Pos2::new(value_x + 11.0, rect.center().y),
                    Vec2::splat(22.0),
                );
                if !row.value.is_empty() {
                    avatars::paint_account(
                        ui,
                        avatar,
                        &row.value,
                        tx.accent
                            .unwrap_or_else(|| theme::avatar_color_index(&row.value) as u8),
                        tx.photo.as_ref(),
                        tx.peer_deleted,
                        100,
                        false,
                        Priority::Normal,
                    );
                } else {
                    ui.painter()
                        .circle_filled(avatar.center(), 11.0, theme::segmented_track());
                }
                let name = if row.value.is_empty() {
                    crate::i18n::tr("StarsTransactionUnknown", "未知用户")
                } else {
                    row.value.clone()
                };
                clipped.text(
                    Pos2::new(value_x + 30.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    name,
                    FontId::proportional(13.0),
                    theme::brand(),
                );
            }
            RowKind::Text => {
                clipped.text(
                    Pos2::new(value_x, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    row.value.clone(),
                    FontId::proportional(13.0),
                    theme::text_primary(),
                );
            }
            RowKind::Stars => {
                tg_icons::paint(
                    ui,
                    TgIcon::StarColored,
                    Rect::from_center_size(
                        Pos2::new(value_x + 7.0, rect.center().y),
                        Vec2::splat(14.0),
                    ),
                    Color32::WHITE,
                );
                clipped.text(
                    Pos2::new(value_x + 20.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    row.value.clone(),
                    FontId::proportional(13.0),
                    theme::text_primary(),
                );
            }
            RowKind::Id => {
                let mut job = egui::text::LayoutJob::single_section(
                    row.value.clone(),
                    egui::TextFormat {
                        font_id: FontId::proportional(11.0),
                        color: theme::text_primary(),
                        ..Default::default()
                    },
                );
                job.wrap.max_width = value_w - 34.0;
                job.wrap.max_rows = 3;
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(
                    Pos2::new(value_x, rect.center().y - galley.size().y * 0.5),
                    galley,
                    theme::text_primary(),
                );
                let copy_rect = Rect::from_center_size(
                    Pos2::new(rect.right() - 24.0, rect.center().y),
                    Vec2::splat(28.0),
                );
                let copy = ui.interact(
                    copy_rect,
                    ui.scope_id().with(("stars_tx_copy", index)),
                    Sense::click(),
                );
                if copy.hovered() {
                    ui.painter()
                        .circle_filled(copy_rect.center(), 14.0, theme::list_hover());
                }
                icons::paint(ui, Icon::Copy, copy_rect.shrink(7.0), theme::brand());
                if copy.clicked() {
                    copied = true;
                }
            }
        }
        y += h;
    }
    ui.painter().rect_stroke(
        table,
        10.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    copied
}

/// 明细表数据：有对方 → 来自 / 到；平台交易 → 通过；付费消息 → 原价。
fn detail_rows(tx: &Transaction) -> Vec<DetailRow> {
    let mut rows = Vec::new();
    if !tx.peer_title.is_empty() || tx.peer_user_id != 0 || tx.peer_chat_id != 0 {
        let to = !tx.positive
            || matches!(
                tx.star_kind.as_str(),
                "starTransactionTypeGiftSale" | "starTransactionTypeGiftUpgrade"
            );
        let label = if to {
            crate::i18n::tr("lng_credits_box_history_entry_gift_sold_to", "到")
        } else {
            crate::i18n::tr("StarsTransactionRecipient", "来自")
        };
        rows.push(DetailRow {
            label,
            value: tx.peer_title.clone(),
            kind: RowKind::Peer,
        });
    }
    if let Some(platform) = tx.platform {
        if matches!(
            platform,
            TxPlatform::GooglePlay
                | TxPlatform::AppStore
                | TxPlatform::Fragment
                | TxPlatform::Premium
                | TxPlatform::Ads
        ) {
            rows.push(DetailRow {
                label: crate::i18n::tr("StarsTransactionSource", "通过"),
                value: platform_icons::label(platform),
                kind: RowKind::Text,
            });
        }
    }
    if !tx.full_price.is_empty() {
        rows.push(DetailRow {
            label: crate::i18n::tr("StarsTransactionFullPrice", "原价"),
            value: tx.full_price.clone(),
            kind: RowKind::Stars,
        });
    }
    if !tx.tx_id.is_empty() {
        rows.push(DetailRow {
            label: crate::i18n::tr("StarsTransactionID", "交易号"),
            value: tx.tx_id.clone(),
            kind: RowKind::Id,
        });
    }
    if !tx.date_text.is_empty() {
        rows.push(DetailRow {
            label: crate::i18n::tr("StarsTransactionDate", "日期"),
            value: tx.date_text.clone(),
            kind: RowKind::Text,
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(kind: &str, commission: i32) -> Transaction {
        Transaction {
            title: String::new(),
            subtitle: String::new(),
            amount: String::from("+0.85"),
            positive: true,
            platform: None,
            peer_user_id: 7,
            peer_chat_id: 0,
            peer_title: String::from("团妃"),
            peer_deleted: false,
            photo: None,
            accent: None,
            gift: None,
            tx_id: String::from("tx1"),
            star_kind: String::from(kind),
            date_text: String::from("9月3日 00:13"),
            refund: false,
            star_count: 1,
            commission_per_mille: commission,
            full_price: String::from("1"),
        }
    }

    /// 付费消息的说明行：比例按抽成反推，百分号不能被语言包的占位吃掉。
    #[test]
    fn message_fee_hint_carries_percent() {
        let lines = hint_lines(&sample("starTransactionTypePaidMessageReceive", 150));
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("85%"), "{}", lines[0]);
        assert!(!lines[0].contains("**"));
    }

    /// 明细表：有对方 → 来自；付费消息还要有原价 / 交易号 / 日期。
    ///
    /// 断言只看行的种类，不看文案：标签走语言包，跑测试时环境里可能是英文字符串。
    #[test]
    fn detail_rows_cover_peer_price_and_id() {
        let rows = detail_rows(&sample("starTransactionTypePaidMessageReceive", 150));
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].kind, RowKind::Peer);
        assert!(rows.iter().any(|row| row.kind == RowKind::Stars));
        assert!(rows.iter().any(|row| row.kind == RowKind::Id));
        assert!(rows.iter().any(|row| row.kind == RowKind::Text));
    }
}

/// 底部服务条款说明（官方 StarsTransactionTOS，去掉语言包里的粗体标记）。
fn paint_terms(ui: &mut Ui) {
    ui.add_space(10.0);
    let text = crate::i18n::tr("StarsTransactionTOS", "查看星星的 服务条款。").replace("**", "");
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
    centered(
        ui,
        rect.center().x,
        rect.center().y - 7.0,
        &text,
        12.0,
        theme::text_faint(),
    );
}
