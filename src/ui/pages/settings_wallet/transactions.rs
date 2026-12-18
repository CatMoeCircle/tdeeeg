//! 交易流水行（钱包页流水、Stars / Gram 收入页共用）与交易文本 / 头像推导。

use eframe::egui::{Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::settings::Transaction;
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::platform_icons;
use crate::ui::components::tg_icons::{self, TgIcon};

use super::star_detail::star_kind_label;
use super::types::{centered, paint_clipped, right_aligned, GREEN, RED};

/// 交易行右侧金额的单位。
///
/// 钱包 / Gram 收入页是 Gram（金额后跟 10 号 GRAM），Stars 页是金星图标；
/// 两者共用同一套行布局，只有单位不同，所以从调用点传进来。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TxUnit {
    Gram,
    Stars,
}

/// 交易行是否失败。本仓库 Transaction 没有 failed 字段（mock 也没有失败样本），
/// 只有标题 / 说明带「失败」时才画红标，等 TDLib 给真实状态后换字段。
pub(super) fn tx_failed(tx: &Transaction) -> bool {
    tx.title.contains("失败") || tx.subtitle.contains("失败")
}

/// 交易行副标题：mock 的 subtitle 形如「对方 · 今天 14:02」，取日期之前的部分。
fn tx_peer(tx: &Transaction) -> String {
    match tx.subtitle.rsplit_once(" · ") {
        Some((head, _)) => String::from(head.trim()),
        None => String::new(),
    }
}

/// 交易行日期：subtitle 的最后一段（没有「·」时留空，避免和副标题重复）。
fn tx_date(tx: &Transaction) -> String {
    match tx.subtitle.rsplit_once(" · ") {
        Some((_, tail)) => String::from(tail.trim()),
        None => String::new(),
    }
}

/// 交易记录行（rounded-2xl + 1px 描边 + 玻璃底；左 44 图标块，右侧金额 / 日期）。
pub(super) fn transaction_row(ui: &mut Ui, tx: &Transaction, width: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 64.0), Sense::click());
    let fill = if resp.hovered() {
        theme::list_hover()
    } else {
        theme::glass_surface()
    };
    ui.painter().rect_filled(rect, 16.0, fill);
    ui.painter().rect_stroke(
        rect,
        16.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );

    // 左侧 44 图标块（收入箭头向下 / 支出箭头向左）
    let icon_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 12.0, rect.center().y - 22.0),
        Vec2::splat(44.0),
    );
    // 平台交易用平台磁贴，其余保持收支箭头。
    match tx.platform {
        Some(platform) => platform_icons::tile(
            ui,
            platform,
            Rect::from_center_size(icon_rect.center(), Vec2::splat(40.0)),
        ),
        None => {
            ui.painter()
                .rect_filled(icon_rect, 16.0, theme::segmented_track());
            icons::paint(
                ui,
                if tx.positive {
                    Icon::Download
                } else {
                    Icon::ArrowLeft
                },
                Rect::from_center_size(icon_rect.center(), Vec2::splat(24.0)),
                theme::text_muted(),
            );
        }
    };

    let failed = tx_failed(tx);
    let right_w = 100.0;
    let text_x = icon_rect.right() + 12.0;
    let text_w = (rect.right() - 12.0 - right_w - text_x).max(40.0);
    let badge_w = if failed { 42.0 } else { 0.0 };
    let title_max = (text_w - badge_w).max(20.0);
    paint_clipped(
        ui,
        Pos2::new(text_x, rect.top() + 13.0),
        &tx.title,
        15.0,
        theme::text_primary(),
        title_max,
    );
    if failed {
        let title_w = ui
            .painter()
            .layout_no_wrap(
                tx.title.clone(),
                FontId::proportional(15.0),
                theme::text_primary(),
            )
            .size()
            .x
            .min(title_max);
        let badge = Rect::from_min_size(
            Pos2::new(text_x + title_w + 6.0, rect.top() + 14.0),
            Vec2::new(36.0, 16.0),
        );
        let red_soft = Color32::from_rgba_unmultiplied(RED.r(), RED.g(), RED.b(), 26);
        ui.painter().rect_filled(badge, 4.0, red_soft);
        let g = ui.painter().layout_no_wrap(
            crate::i18n::tr("StarsFailed", "失败"),
            FontId::proportional(10.0),
            RED,
        );
        ui.painter().galley(
            Pos2::new(
                badge.center().x - g.size().x * 0.5,
                badge.center().y - g.size().y * 0.5,
            ),
            g,
            RED,
        );
    }
    let peer = tx_peer(tx);
    paint_clipped(
        ui,
        Pos2::new(text_x, rect.top() + 35.0),
        &peer,
        13.0,
        theme::text_muted(),
        text_w,
    );

    // 右侧：金额 15 + 10 号 GRAM，下一行日期 11
    let right = rect.right() - 12.0;
    let amount_color = if failed {
        RED
    } else if tx.positive {
        GREEN
    } else {
        theme::text_primary()
    };
    let g =
        ui.painter()
            .layout_no_wrap(tx.amount.clone(), FontId::proportional(15.0), amount_color);
    let ticker = ui.painter().layout_no_wrap(
        String::from("GRAM"),
        FontId::proportional(10.0),
        theme::text_faint(),
    );
    let total = g.size().x + 3.0 + ticker.size().x;
    let start_x = right - total;
    let amount_y = rect.top() + 13.0;
    ui.painter()
        .galley(Pos2::new(start_x, amount_y), g.clone(), amount_color);
    ui.painter().galley(
        Pos2::new(start_x + g.size().x + 3.0, amount_y + 4.0),
        ticker,
        theme::text_faint(),
    );
    right_aligned(
        ui,
        right,
        rect.top() + 40.0,
        &tx_date(tx),
        11.0,
        theme::text_faint(),
    );
    resp.clicked()
}

/// 交易列表（space-y-2 px-4 pt-3：每行一张 rounded-xl 玻璃卡，行间 8）。
///
/// 返回被点击那一笔的交易号（空串 = 没有可打开的详情）；调用方拿它开详情弹窗。
pub(super) fn transaction_rows(
    ui: &mut Ui,
    txs: &[Transaction],
    filter: usize,
    unit: TxUnit,
    empty: &str,
    empty_filtered: &str,
) -> Option<String> {
    let rows: Vec<&Transaction> = txs
        .iter()
        .filter(|tx| match filter {
            1 => tx.positive,
            2 => !tx.positive,
            _ => true,
        })
        .collect();
    if rows.is_empty() {
        let text = if filter == 0 { empty } else { empty_filtered };
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 96.0), Sense::hover());
        centered(
            ui,
            rect.center().x,
            rect.center().y - 7.0,
            text,
            12.0,
            theme::text_faint(),
        );
        return None;
    }
    let mut clicked: Option<String> = None;
    for (i, tx) in rows.iter().enumerate() {
        if i > 0 {
            ui.add_space(8.0);
        }
        // 每行都要画（点击只记录、不提前 return），否则点一下列表会缺一截。
        if transaction_card(ui, tx, unit) && clicked.is_none() {
            clicked = Some(tx.tx_id.clone());
        }
    }
    clicked
}

/// 单条交易（TransactionCell：40 头像/平台磁贴 + 标题 15 + 副标题 13 + 右侧 15 金额）。
fn transaction_card(ui: &mut Ui, tx: &Transaction, unit: TxUnit) -> bool {
    let (row, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::click());
    let rect = Rect::from_min_max(
        Pos2::new(row.left() + 16.0, row.top()),
        Pos2::new(row.right() - 16.0, row.bottom()),
    );
    let fill = if resp.hovered() {
        theme::list_hover()
    } else {
        theme::glass_surface()
    };
    ui.painter().rect_filled(rect, 12.0, fill);
    ui.painter().rect_stroke(
        rect,
        12.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let avatar_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 12.0 + 20.0, rect.center().y),
        Vec2::splat(40.0),
    );
    paint_leading(ui, tx, avatar_rect);
    let (title, subtitle) = row_texts(tx);

    // 右侧：15pt 金额 + 单位（Stars = 金星，Gram = 10pt GRAM）。
    let amount_color = if tx.positive {
        GREEN
    } else {
        theme::text_primary()
    };
    let amount =
        ui.painter()
            .layout_no_wrap(tx.amount.clone(), FontId::proportional(15.0), amount_color);
    let amount_w = amount.size().x;
    let unit_w = match unit {
        TxUnit::Stars => 6.0 + 14.0,
        TxUnit::Gram => {
            let ticker = ui.painter().layout_no_wrap(
                String::from("GRAM"),
                FontId::proportional(10.0),
                theme::text_faint(),
            );
            3.0 + ticker.size().x
        }
    };
    let start_x = rect.right() - 12.0 - amount_w - unit_w;
    ui.painter().galley(
        Pos2::new(start_x, rect.center().y - amount.size().y * 0.5),
        amount.clone(),
        amount_color,
    );
    match unit {
        TxUnit::Stars => {
            tg_icons::paint(
                ui,
                TgIcon::StarColored,
                Rect::from_center_size(
                    Pos2::new(start_x + amount_w + 6.0 + 7.0, rect.center().y),
                    Vec2::splat(14.0),
                ),
                Color32::WHITE,
            );
        }
        TxUnit::Gram => {
            let ticker = ui.painter().layout_no_wrap(
                String::from("GRAM"),
                FontId::proportional(10.0),
                theme::text_faint(),
            );
            ui.painter().galley(
                Pos2::new(
                    start_x + amount_w + 3.0,
                    rect.center().y - ticker.size().y * 0.5,
                ),
                ticker,
                theme::text_faint(),
            );
        }
    }

    let text_left = avatar_rect.right() + 12.0;
    let text_w = (start_x - 12.0 - text_left).max(24.0);
    paint_clipped(
        ui,
        Pos2::new(text_left, rect.top() + 14.0),
        &title,
        15.0,
        theme::text_primary(),
        text_w,
    );
    paint_clipped(
        ui,
        Pos2::new(text_left, rect.top() + 36.0),
        &subtitle,
        13.0,
        theme::text_faint(),
        text_w,
    );
    resp.clicked()
}

/// 行首头像：有对方 → 对方头像 / 首字母；资料还没到 → 中性占位；平台交易 → 平台磁贴。
fn paint_leading(ui: &Ui, tx: &Transaction, rect: Rect) {
    if !tx.peer_title.is_empty() {
        avatars::paint_account(
            ui,
            rect,
            &tx.peer_title,
            tx.accent
                .unwrap_or_else(|| theme::avatar_color_index(&tx.peer_title) as u8),
            tx.photo.as_ref(),
            tx.peer_deleted,
            100,
            false,
            Priority::Low,
        );
        return;
    }
    if tx.peer_user_id != 0 || tx.peer_chat_id != 0 {
        // 对方资料还在路上：先给中性圆，别把日期 / 类型当成首字母画出来。
        ui.painter()
            .circle_filled(rect.center(), rect.width() * 0.5, theme::segmented_track());
        return;
    }
    if let Some(platform) = tx.platform {
        platform_icons::tile(ui, platform, rect);
    }
}

/// 行文本：标题（对方名 / 平台名 / 类型）与副标题（类型 · 日期）。
fn row_texts(tx: &Transaction) -> (String, String) {
    if !tx.star_kind.is_empty() {
        let kind = star_kind_label(&tx.star_kind, tx.star_count);
        let date = if tx.date_text.is_empty() {
            tx.subtitle.clone()
        } else {
            tx.date_text.clone()
        };
        let title = if !tx.peer_title.is_empty() {
            tx.peer_title.clone()
        } else if tx.peer_user_id != 0 || tx.peer_chat_id != 0 {
            crate::i18n::tr("StarsTransactionUnknown", "未知用户")
        } else if let Some(platform) = tx.platform {
            platform_icons::label(platform)
        } else if !kind.is_empty() {
            kind.clone()
        } else {
            tx.title.clone()
        };
        let mut subtitle = match (kind.is_empty(), date.is_empty()) {
            (true, _) => date,
            (_, true) => kind,
            (false, false) => format!("{kind} · {date}"),
        };
        if tx.refund {
            subtitle.push_str(" · ");
            subtitle.push_str(&crate::i18n::tr("lng_channel_earn_history_return", "退款"));
        }
        return (title, subtitle);
    }
    // 钱包 / Gram 收入行：沿用「平台名 + 类型 · 日期」
    let (head, tail) = match tx.subtitle.split_once(" · ") {
        Some((head, tail)) => (head.trim(), Some(tail.trim())),
        None => (tx.subtitle.trim(), None),
    };
    let subtitle = match tail {
        Some(tail) => format!("{} · {}", tx.title, tail),
        None => tx.title.clone(),
    };
    if let Some(platform) = tx.platform {
        return (platform_icons::label(platform), subtitle);
    }
    let looks_like_name = !head.is_empty()
        && head.chars().any(|ch| ch.is_alphabetic())
        && !head.starts_with('¥')
        && !head.starts_with('$');
    if looks_like_name {
        return (String::from(head), subtitle);
    }
    (tx.title.clone(), tx.subtitle.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(
        kind: &str,
        peer: &str,
        platform: Option<crate::settings::TxPlatform>,
    ) -> Transaction {
        Transaction {
            title: String::new(),
            subtitle: String::new(),
            amount: String::from("+13"),
            positive: true,
            platform,
            peer_user_id: if peer.is_empty() { 0 } else { 7 },
            peer_chat_id: 0,
            peer_title: String::from(peer),
            peer_deleted: false,
            photo: None,
            accent: None,
            gift: None,
            tx_id: String::from("tx1"),
            star_kind: String::from(kind),
            date_text: String::from("10月20日 23:26"),
            refund: false,
            star_count: 0,
            commission_per_mille: 0,
            full_price: String::new(),
        }
    }

    /// 有对方的 Stars 行：标题是对方名字，副标题是「类型 · 日期」。
    #[test]
    fn star_rows_show_peer_name_and_type_subtitle() {
        let (title, subtitle) = row_texts(&sample("starTransactionTypeGiftSale", "xiaoqvan", None));
        assert_eq!(title, "xiaoqvan");
        assert_eq!(subtitle, "已转换的礼物 · 10月20日 23:26");
    }

    /// 平台交易没有对方：标题退回平台名。
    #[test]
    fn platform_rows_fall_back_to_platform_name() {
        let (title, subtitle) = row_texts(&sample(
            "starTransactionTypeGooglePlayDeposit",
            "",
            Some(crate::settings::TxPlatform::GooglePlay),
        ));
        assert_eq!(title, "Google Play");
        assert_eq!(subtitle, "程序内购买 · 10月20日 23:26");
    }
}
