//! TDLib `draftMessage` 的框架无关视图模型。
//!
//! 入站 JSON 只在这里解析；输入框的实体、回复引用仍由 App 转成自己已有的状态。

use serde_json::Value;

use super::message::{text_entities_from_json, TextEntity};
use super::models::int_of;

/// 草稿里保存的回复引用（只处理同会话回复）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DraftReply {
    pub message_id: i64,
    pub quote_text: String,
    pub quote_position: i32,
    pub poll_option_id: String,
}

/// 一份文本草稿：正文、实体与回复引用。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DraftSnapshot {
    pub text: String,
    pub entities: Vec<TextEntity>,
    pub reply: Option<DraftReply>,
}

impl DraftSnapshot {
    /// 空草稿：对应 TDLib 的 `draft_message = null`。
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.reply.is_none()
    }
}

/// `draftMessage` JSON → 草稿快照；null / 非文本草稿 / 结构不完整返回 None。
pub fn from_draft_message(value: Option<&Value>) -> Option<DraftSnapshot> {
    let value = value.filter(|value| !value.is_null())?;
    let content = value.get("content")?;
    if content.get("@type").and_then(Value::as_str) != Some("draftMessageContentText") {
        return None;
    }
    let text = content.get("text")?;
    Some(DraftSnapshot {
        text: text
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        entities: text_entities_from_json(text.get("entities")),
        reply: reply_from_json(value.get("reply_to")),
    })
}

/// 会话行/会话快照里的草稿正文预览；空正文或非文本草稿为 None。
pub fn draft_text_preview(value: Option<&Value>) -> Option<String> {
    from_draft_message(value)
        .map(|draft| draft.text)
        .filter(|text| !text.is_empty())
}

fn reply_from_json(value: Option<&Value>) -> Option<DraftReply> {
    let value = value.filter(|value| !value.is_null())?;
    if value.get("@type").and_then(Value::as_str) != Some("inputMessageReplyToMessage") {
        return None;
    }
    let message_id = value.get("message_id").and_then(int_of)?;
    let quote = value.get("quote").filter(|quote| !quote.is_null());
    let quote_text = quote
        .and_then(|quote| quote.pointer("/text/text"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let quote_position = quote
        .and_then(|quote| quote.get("position"))
        .and_then(int_of)
        .unwrap_or(0) as i32;
    let poll_option_id = value
        .get("poll_option_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Some(DraftReply {
        message_id,
        quote_text,
        quote_position,
        poll_option_id,
    })
}
