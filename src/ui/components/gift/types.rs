//! 礼物详情行的数据模型与文案格式化（详情弹窗行内容的唯一来源）。

use crate::data::text;
use crate::store::profile::{GiftKind, GiftParty, GiftRarity, GiftTile};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DetailKind {
    Party,
    Stars,
    Attr,
    Value,
    Text,
    Note,
}

pub(super) struct DetailRow {
    pub(super) label: Option<String>,
    pub(super) kind: DetailKind,
    pub(super) value: String,
    /// Note 行的格式化实体（自定义 emoji / 粗体等）；其它行为空。
    pub(super) entities: Vec<crate::store::message::TextEntity>,
    pub(super) party: Option<GiftParty>,
    pub(super) rarity: Option<String>,
    pub(super) accent: bool,
}

pub(super) fn build_detail_rows(gift: &GiftTile) -> Vec<DetailRow> {
    let mut rows = Vec::new();
    match &gift.kind {
        GiftKind::Regular(regular) => {
            rows.push(DetailRow {
                entities: Vec::new(),
                label: Some(crate::i18n::web(
                    "lng_credits_box_history_entry_peer_in",
                    "来自",
                )),
                kind: DetailKind::Party,
                value: String::new(),
                party: gift.sender.clone(),
                rarity: None,
                accent: true,
            });
            rows.push(DetailRow {
                entities: Vec::new(),
                label: Some(crate::i18n::web("lng_gift_link_label_date", "日期")),
                kind: DetailKind::Text,
                value: format!(
                    "{} {}",
                    text::day_label(gift.date),
                    text::clock_text(gift.date)
                ),
                party: None,
                rarity: None,
                accent: false,
            });
            rows.push(DetailRow {
                entities: Vec::new(),
                label: Some(crate::i18n::web("lng_gift_link_label_value", "价值")),
                kind: DetailKind::Stars,
                value: regular.star_count.to_string(),
                party: None,
                rarity: None,
                accent: false,
            });
            if !gift.text.trim().is_empty() {
                rows.push(DetailRow {
                    entities: gift.text_entities.clone(),
                    label: None,
                    kind: DetailKind::Note,
                    value: gift.text.clone(),
                    party: None,
                    rarity: None,
                    accent: false,
                });
            }
        }
        GiftKind::Upgraded(upgraded) => {
            rows.push(DetailRow {
                entities: Vec::new(),
                label: Some(crate::i18n::web("lng_gift_unique_owner", "所有者")),
                kind: DetailKind::Party,
                value: if upgraded.owner.is_some() {
                    String::new()
                } else if upgraded.owner_name.is_empty() {
                    crate::i18n::web("lng_credits_box_history_entry_anonymous", "匿名")
                } else {
                    upgraded.owner_name.clone()
                },
                party: upgraded.owner.clone(),
                rarity: None,
                accent: true,
            });
            rows.push(attribute_row(
                crate::i18n::web("lng_gift_unique_model", "型号"),
                &upgraded.model.name,
                upgraded.model.rarity.as_ref(),
            ));
            rows.push(attribute_row(
                crate::i18n::web("lng_gift_unique_backdrop", "背景"),
                &upgraded.backdrop.name,
                upgraded.backdrop.rarity.as_ref(),
            ));
            rows.push(attribute_row(
                crate::i18n::web("lng_gift_unique_symbol", "图案"),
                &upgraded.symbol.name,
                upgraded.symbol.rarity.as_ref(),
            ));
            if let Some(value) = format_gift_value(upgraded.value_amount, &upgraded.value_currency)
            {
                rows.push(DetailRow {
                    entities: Vec::new(),
                    label: Some(crate::i18n::web("lng_gift_unique_value", "价值")),
                    kind: DetailKind::Value,
                    value,
                    party: None,
                    rarity: None,
                    accent: false,
                });
            }
            if upgraded.total_upgraded_count > 0 || upgraded.max_upgraded_count > 0 {
                rows.push(DetailRow {
                    entities: Vec::new(),
                    label: Some(crate::i18n::web(
                        "lng_gift_unique_availability_label",
                        "发行量",
                    )),
                    kind: DetailKind::Text,
                    value: format!(
                        "{} / {}",
                        upgraded.total_upgraded_count, upgraded.max_upgraded_count
                    ),
                    party: None,
                    rarity: None,
                    accent: false,
                });
            }
            if !upgraded.original_text.trim().is_empty() {
                rows.push(DetailRow {
                    entities: gift.text_entities.clone(),
                    label: None,
                    kind: DetailKind::Note,
                    value: upgraded.original_text.clone(),
                    party: None,
                    rarity: None,
                    accent: false,
                });
            }
        }
    }
    rows
}

fn attribute_row(label: String, name: &str, rarity: Option<&GiftRarity>) -> DetailRow {
    DetailRow {
        entities: Vec::new(),
        label: Some(label),
        kind: DetailKind::Attr,
        value: name.to_owned(),
        party: None,
        rarity: rarity.and_then(rarity_text),
        accent: false,
    }
}

fn rarity_text(rarity: &GiftRarity) -> Option<String> {
    match rarity {
        GiftRarity::PerMille(_) => rarity.percent_text(),
        GiftRarity::Uncommon => Some(crate::i18n::web("lng_gift_uncommon_tag", "少见")),
        GiftRarity::Rare => Some(crate::i18n::web("lng_gift_rare_tag", "稀有")),
        GiftRarity::Epic => Some("epic".to_owned()),
        GiftRarity::Legendary => Some("legendary".to_owned()),
    }
}

fn format_gift_value(amount: i64, currency: &str) -> Option<String> {
    if amount <= 0 || currency.is_empty() {
        return None;
    }
    let value = amount as f64 / 100.0;
    let symbol = match currency {
        "USD" => "$",
        "EUR" => "€",
        "CNY" => "¥",
        "RUB" => "₽",
        _ => "",
    };
    if symbol.is_empty() {
        Some(format!("~{value:.2} {currency}"))
    } else {
        Some(format!("~{symbol}{value:.2}"))
    }
}

pub(super) fn sender_title(gift: &GiftTile) -> String {
    let name = gift
        .sender
        .as_ref()
        .map(|sender| sender.name.clone())
        .unwrap_or_else(|| crate::i18n::web("lng_credits_box_history_entry_anonymous", "匿名"));
    crate::i18n::web("lng_action_gift_got_subtitle", "收到来自 {user} 的礼物")
        .replace("{user}", &name)
}
