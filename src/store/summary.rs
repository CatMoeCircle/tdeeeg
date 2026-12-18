//! 消息 AI 摘要状态（TDLib `summarizeMessage`）。
//!
//! - 只有 TDLib 下发了 `summary_language_code` 且**不是自己发出**的文本消息才能摘要
//! （`canSummarizeMessage` 的判定）；
//! - 结果按 `(chat_id, message_id)` 缓存：命中结果时只切换「摘要 / 原文」；
//! - `active = true` 时摘要**原位替换正文**并显示摘要头（控件
//!   插在气泡内容最前面，点它切回原文）；
//! - 请求中 / 失败都有独立状态：失败点击重试，不清缓存（重试结果直接覆盖）。
//!
//! 本模块只做状态机，不调用 TDLib、不画界面（画见 `ui/pages/message/summary.rs`）。

use std::collections::HashMap;

use serde_json::Value;

use super::message::{text_entities_from_json, TextEntity};

/// 摘要请求阶段。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SummaryPhase {
    /// 已请求，等 TDLib 回包
    #[default]
    Pending,
    /// 拿到摘要文本
    Ready,
    /// 请求失败（`error` 里是 TDLib 原始报错）
    Error,
}

/// 单条消息的摘要状态。
#[derive(Debug, Clone, Default)]
pub struct MessageSummary {
    pub phase: SummaryPhase,
    /// 摘要是否原位替换正文（false = 看原文，摘要结果仍保留）
    pub active: bool,
    /// 摘要正文（`phase != Ready` 时为空）
    pub text: String,
    /// 摘要正文的内联实体（TDLib `formattedText.entities`）
    pub entities: Vec<TextEntity>,
    /// 失败原因（TDLib 原始报错；空 = 无错误）
    pub error: String,
}

impl MessageSummary {
    /// 当前是否该把正文换成摘要：有结果且用户停在摘要视图。
    pub fn shows_summary(&self) -> bool {
        self.active && self.phase == SummaryPhase::Ready && !self.text.trim().is_empty()
    }

    /// 是否该画摘要头（含请求中 / 失败）：时画头
    /// 在 `SummarizedText != null`（含 pending / error 占位）时插控件。
    pub fn shows_header(&self) -> bool {
        self.active
    }
}

/// 点击摘要按钮 / 摘要头后要做的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SummaryClick {
    /// 需要发 `summarizeMessage`（首次请求 / 失败重试）
    Request,
    /// 只切换摘要↔原文，不请求
    Toggle,
    /// 请求还在飞：忽略（不重复发）
    Ignore,
}

/// 一个账号的全部摘要状态；key 是 (chat_id, message_id)。
///
/// message id 只在会话内唯一，所以必须带 chat_id；切会话不需要清空，
/// 只是取快照时按 chat_id 过滤。
#[derive(Debug, Default)]
pub struct SummaryStore {
    entries: HashMap<(i64, i64), MessageSummary>,
}

impl SummaryStore {
    pub fn get(&self, chat_id: i64, message_id: i64) -> Option<&MessageSummary> {
        self.entries.get(&(chat_id, message_id))
    }

    /// 当前会话的摘要快照（按消息 id 升序，签名稳定）。
    pub fn snapshot(&self, chat_id: i64) -> Vec<(i64, MessageSummary)> {
        let mut list: Vec<(i64, MessageSummary)> = self
            .entries
            .iter()
            .filter(|((id, _), _)| *id == chat_id)
            .map(|((_, message_id), summary)| (*message_id, summary.clone()))
            .collect();
        list.sort_by_key(|(message_id, _)| *message_id);
        list
    }

    /// 用户点了摘要按钮 / 摘要头：决定发请求还是本地切换。
    pub fn click(&mut self, chat_id: i64, message_id: i64) -> SummaryClick {
        match self.entries.get(&(chat_id, message_id)) {
            None => {
                self.begin(chat_id, message_id);
                SummaryClick::Request
            }
            Some(summary) if summary.phase == SummaryPhase::Pending => SummaryClick::Ignore,
            Some(summary) if summary.phase == SummaryPhase::Error => {
                // 失败重试：清掉旧报错，直接回到请求中。
                self.begin(chat_id, message_id);
                SummaryClick::Request
            }
            Some(_) => {
                let summary = self.entries.get_mut(&(chat_id, message_id));
                if let Some(summary) = summary {
                    summary.active = !summary.active;
                }
                SummaryClick::Toggle
            }
        }
    }

    /// 进入请求中（`active = true`：摘要头立刻出现，正文等结果）。
    pub fn begin(&mut self, chat_id: i64, message_id: i64) {
        self.entries.insert(
            (chat_id, message_id),
            MessageSummary {
                phase: SummaryPhase::Pending,
                active: true,
                ..Default::default()
            },
        );
    }

    /// 写入 TDLib `formattedText` 回包；空文本按失败处理（样报错）。
    pub fn apply_formatted(&mut self, chat_id: i64, message_id: i64, formatted: &Value) {
        let text = formatted
            .pointer("/text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        if text.is_empty() {
            self.fail(chat_id, message_id, "EMPTY_SUMMARY");
            return;
        }
        let entities = text_entities_from_json(formatted.get("entities"));
        let previous = self.entries.get(&(chat_id, message_id));
        // 结果覆盖旧状态，但保留用户当前所处视图（active）：重试成功时不该突然跳回原文。
        let active = previous.map(|summary| summary.active).unwrap_or(true);
        self.entries.insert(
            (chat_id, message_id),
            MessageSummary {
                phase: SummaryPhase::Ready,
                active,
                text,
                entities,
                error: String::new(),
            },
        );
    }

    /// 请求失败：保留 `active`（摘要头继续显示错误与重试入口）。
    pub fn fail(&mut self, chat_id: i64, message_id: i64, error: impl Into<String>) {
        let active = self
            .entries
            .get(&(chat_id, message_id))
            .map(|summary| summary.active)
            .unwrap_or(true);
        self.entries.insert(
            (chat_id, message_id),
            MessageSummary {
                phase: SummaryPhase::Error,
                active,
                text: String::new(),
                entities: Vec::new(),
                error: error.into(),
            },
        );
    }

    /// 丢弃一条消息的摘要（会话被清理 / 消息被删除时调用）。
    pub fn remove(&mut self, chat_id: i64, message_id: i64) {
        self.entries.remove(&(chat_id, message_id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn first_click_starts_request_and_shows_header() {
        let mut store = SummaryStore::default();
        assert_eq!(store.click(7, 42), SummaryClick::Request);
        let summary = store.get(7, 42).expect("请求中状态");
        assert_eq!(summary.phase, SummaryPhase::Pending);
        assert!(summary.active);
        assert!(!summary.shows_summary());
        assert!(summary.shows_header());
    }

    #[test]
    fn pending_click_is_ignored() {
        let mut store = SummaryStore::default();
        assert_eq!(store.click(7, 42), SummaryClick::Request);
        assert_eq!(store.click(7, 42), SummaryClick::Ignore);
    }

    #[test]
    fn result_replaces_text_and_toggles_between_summary_and_original() {
        let mut store = SummaryStore::default();
        store.click(7, 42);
        store.apply_formatted(7, 42, &json!({"text": "一句话摘要", "entities": []}));
        let summary = store.get(7, 42).expect("摘要结果");
        assert_eq!(summary.phase, SummaryPhase::Ready);
        assert_eq!(summary.text, "一句话摘要");
        assert!(summary.shows_summary());

        assert_eq!(store.click(7, 42), SummaryClick::Toggle);
        assert!(!store.get(7, 42).expect("摘要结果").shows_summary());
        assert_eq!(store.click(7, 42), SummaryClick::Toggle);
        assert!(store.get(7, 42).expect("摘要结果").shows_summary());
    }

    #[test]
    fn error_click_retries_from_scratch() {
        let mut store = SummaryStore::default();
        store.click(7, 42);
        store.fail(7, 42, "FLOOD_WAIT");
        let summary = store.get(7, 42).expect("失败状态");
        assert_eq!(summary.phase, SummaryPhase::Error);
        assert_eq!(summary.error, "FLOOD_WAIT");
        // 摘要头保留（错误与重试入口都在头上）
        assert!(summary.shows_header());
        assert!(!summary.shows_summary());

        assert_eq!(store.click(7, 42), SummaryClick::Request);
        assert_eq!(
            store.get(7, 42).map(|summary| summary.phase),
            Some(SummaryPhase::Pending)
        );
    }

    #[test]
    fn empty_response_is_an_error() {
        let mut store = SummaryStore::default();
        store.click(7, 42);
        store.apply_formatted(7, 42, &json!({"text": "   ", "entities": []}));
        assert_eq!(
            store.get(7, 42).map(|summary| summary.phase),
            Some(SummaryPhase::Error)
        );
    }

    #[test]
    fn entities_are_parsed_from_formatted_text() {
        let mut store = SummaryStore::default();
        store.click(7, 42);
        store.apply_formatted(
            7,
            42,
            &json!({
                "text": "摘要带链接",
                "entities": [
                    {"offset": 0, "length": 2, "type": {"@type": "textEntityTypeBold"}},
                    {"offset": 3, "length": 4, "type": {"@type": "textEntityTypeUrl"}}
                ]
            }),
        );
        let summary = store.get(7, 42).expect("摘要结果");
        assert_eq!(summary.entities.len(), 2);
        assert_eq!(summary.entities[0].kind, "textEntityTypeBold");
        assert_eq!(summary.entities[1].kind, "textEntityTypeUrl");
    }

    #[test]
    fn snapshot_filters_by_chat_and_sorts_by_message_id() {
        let mut store = SummaryStore::default();
        store.begin(7, 42);
        store.begin(7, 11);
        store.begin(9, 5);
        let snapshot = store.snapshot(7);
        assert_eq!(
            snapshot.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![11, 42]
        );
    }
}
