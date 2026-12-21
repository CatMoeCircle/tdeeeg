//! 对话草稿同步：按会话 / 话题缓存文本、实体与回复引用，防抖写入 TDLib。
//!
//! TDLib 1.8.72 的接口是 `setChatDraftMessage` 与 `updateChatDraftMessage`。
//! 草稿存在 Telegram 云端：本端只缓存当前会话的即时内容并定时保存，切会话 /
//! 重启后由会话快照回填；其它端修改通过 update 合并（本地正在输入时按 TDLib
//! 文档忽略可能过期的远端内容）。

use std::collections::HashMap;
use std::time::Duration;

use super::chat_actions::{ComposerPollOption, ComposerQuote};
use super::*;
use crate::data::text::{DateFormatting, DatePart};
use crate::store::draft::{DraftReply, DraftSnapshot};
use crate::store::draft_format::{DraftFormatState, FormatKind};
use crate::store::message::{text_entities_from_json, utf16_offset_to_byte, TextEntity};
use crate::store::models::int_field;
use crate::store::topics::{TopicId, TopicRef};
use crate::tdlib::api::td_api as td;
use serde_json::{json, Value};

/// 停止输入后多久提交草稿。
const DRAFT_DEBOUNCE_SECS: f64 = 0.6;
/// setChatDraftMessage 已回 Ok 后，等待对应 update 的兜底时间。
const DRAFT_ACK_ECHO_TIMEOUT_SECS: f64 = 2.5;
/// 请求没有任何回包时的最终兜底，避免 awaiting 永久挡住后续远端更新。
const DRAFT_REQUEST_FALLBACK_SECS: f64 = 16.0;
const DRAFT_KEY_PREFIX: &str = "draft_save:";

/// 话题草稿的目标类型（与 `td::MessageTopic` 一一对应）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DraftTopic {
    Forum(i32),
    DirectMessages(i64),
}

impl DraftTopic {
    fn from_topic_id(id: TopicId) -> Self {
        match id {
            TopicId::Forum(id) => Self::Forum(id),
            TopicId::DirectMessages(id) => Self::DirectMessages(id),
        }
    }

    fn to_td(self) -> td::MessageTopic {
        match self {
            Self::Forum(forum_topic_id) => td::MessageTopic::messageTopicForum { forum_topic_id },
            Self::DirectMessages(direct_messages_chat_topic_id) => {
                td::MessageTopic::messageTopicDirectMessages {
                    direct_messages_chat_topic_id,
                }
            }
        }
    }

    fn key_suffix(self) -> String {
        match self {
            Self::Forum(id) => format!("f{id}"),
            Self::DirectMessages(id) => format!("d{id}"),
        }
    }
}

/// 一份草稿所属的会话 / 话题。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct DraftTarget {
    pub chat_id: i64,
    pub topic: Option<DraftTopic>,
}

impl DraftTarget {
    pub(crate) fn from_chat_topic(chat_id: i64, topic: Option<TopicRef>) -> Self {
        Self {
            chat_id,
            topic: topic
                .filter(|topic| topic.chat_id == chat_id)
                .map(|topic| DraftTopic::from_topic_id(topic.id)),
        }
    }

    fn key_tag(self) -> String {
        match self.topic {
            Some(topic) => format!("{}:{}", self.chat_id, topic.key_suffix()),
            None => format!("{}:c", self.chat_id),
        }
    }
}

#[derive(Clone, Default)]
struct RemoteState {
    /// 最近一次已确认（或加载时作为基准）的草稿。
    baseline: DraftSnapshot,
    /// 本端已经发出、等待对应 update 的草稿。
    awaiting: Option<DraftSnapshot>,
    /// 保存失败时的内容：用户不改内容就不反复重试 / 弹 toast。
    failed: Option<DraftSnapshot>,
}

struct InflightDraft {
    target: DraftTarget,
    snapshot: DraftSnapshot,
    sent_at: f64,
    acked_at: Option<f64>,
}

/// 草稿同步的全部内存状态；随 ChatActions 一起按账户投影保存 / 恢复。
#[derive(Default)]
pub(crate) struct DraftSync {
    target: Option<DraftTarget>,
    remote: HashMap<DraftTarget, RemoteState>,
    cache: HashMap<DraftTarget, DraftSnapshot>,
    /// 上一次 tick 看到的输入框内容，用来识别「又改了一笔」并重置防抖。
    observed: Option<DraftSnapshot>,
    due_at: Option<f64>,
    inflight: HashMap<String, InflightDraft>,
    seq: u64,
}

fn entity_kind(kind: &str) -> Option<FormatKind> {
    match kind {
        "textEntityTypeBold" => Some(FormatKind::Bold),
        "textEntityTypeItalic" => Some(FormatKind::Italic),
        "textEntityTypeUnderline" => Some(FormatKind::Underline),
        "textEntityTypeStrikethrough" => Some(FormatKind::Strike),
        "textEntityTypeSpoiler" => Some(FormatKind::Spoiler),
        "textEntityTypeCode" | "textEntityTypePre" | "textEntityTypePreCode" => {
            Some(FormatKind::Code)
        }
        "textEntityTypeBlockQuote" | "textEntityTypeExpandableBlockQuote" => {
            Some(FormatKind::Quote)
        }
        _ => None,
    }
}

/// 把 TDLib 草稿实体收拢到输入框能表达的格式 / 自定义 emoji。
/// 识别不了的实体（自动 URL、mention 等）由服务端生成，不参与脏比较。
fn draft_state(snapshot: &DraftSnapshot) -> (DraftFormatState, Vec<(usize, usize, i64)>) {
    let mut formats = DraftFormatState::default();
    let mut emojis = Vec::new();
    for entity in &snapshot.entities {
        let (Some(start), Some(end)) = (
            utf16_offset_to_byte(&snapshot.text, entity.offset),
            utf16_offset_to_byte(&snapshot.text, entity.offset.saturating_add(entity.length)),
        ) else {
            continue;
        };
        if start >= end {
            continue;
        }
        if entity.kind == "textEntityTypeCustomEmoji" {
            if let Some(id) = entity.custom_emoji_id.filter(|id| *id > 0) {
                emojis.push((start, end, id));
            }
            continue;
        }
        if entity.kind == "textEntityTypeDateTime" {
            formats.insert_date(
                &snapshot.text,
                start..end,
                entity.unix_time,
                entity.date_formatting,
            );
            continue;
        }
        if let Some(kind) = entity_kind(&entity.kind) {
            formats.toggle(&snapshot.text, start..end, kind);
        }
    }
    (formats, emojis)
}

/// 把任意来源的实体归一成输入框保存时的切分方式，避免仅因实体分段不同误判为脏。
fn canonical_snapshot(snapshot: &DraftSnapshot) -> DraftSnapshot {
    let (formats, emojis) = draft_state(snapshot);
    let mut values = Vec::new();
    for (start, end, custom_emoji_id) in emojis {
        values.push(json!({
            "@type": "textEntity",
            "offset": crate::store::draft_format::utf16_len(&snapshot.text[..start]),
            "length": crate::store::draft_format::utf16_len(&snapshot.text[start..end]),
            "type": {
                "@type": "textEntityTypeCustomEmoji",
                "custom_emoji_id": custom_emoji_id,
            }
        }));
    }
    values.extend(formats.entities_json(&snapshot.text));
    values.sort_by_key(|value| value.get("offset").and_then(Value::as_i64).unwrap_or(0));
    DraftSnapshot {
        text: snapshot.text.clone(),
        entities: text_entities_from_json(Some(&Value::Array(values))),
        reply: snapshot.reply.clone(),
    }
}

fn td_date_formatting(formatting: DateFormatting) -> td::DateTimeFormattingType {
    use td::DateTimeFormattingType as Ty;
    match formatting {
        DateFormatting::Relative => Ty::dateTimeFormattingTypeRelative,
        DateFormatting::Absolute {
            time,
            date,
            day_of_week,
        } => {
            let precision = |part: DatePart| match part {
                DatePart::None => td::DateTimePartPrecision::dateTimePartPrecisionNone,
                DatePart::Short => td::DateTimePartPrecision::dateTimePartPrecisionShort,
                DatePart::Long => td::DateTimePartPrecision::dateTimePartPrecisionLong,
            };
            Ty::dateTimeFormattingTypeAbsolute {
                time_precision: precision(time),
                date_precision: precision(date),
                show_day_of_week: day_of_week,
            }
        }
    }
}

fn td_text_entities(entities: &[TextEntity]) -> Vec<td::TextEntity> {
    entities
        .iter()
        .filter_map(|entity| {
            let r#type = match entity.kind.as_str() {
                "textEntityTypeBankCardNumber" => td::TextEntityType::textEntityTypeBankCardNumber,
                "textEntityTypeBlockQuote" => td::TextEntityType::textEntityTypeBlockQuote,
                "textEntityTypeBold" => td::TextEntityType::textEntityTypeBold,
                "textEntityTypeBotCommand" => td::TextEntityType::textEntityTypeBotCommand,
                "textEntityTypeCashtag" => td::TextEntityType::textEntityTypeCashtag,
                "textEntityTypeCode" => td::TextEntityType::textEntityTypeCode,
                "textEntityTypeCustomEmoji" => td::TextEntityType::textEntityTypeCustomEmoji {
                    custom_emoji_id: entity.custom_emoji_id?,
                },
                "textEntityTypeDateTime" => td::TextEntityType::textEntityTypeDateTime {
                    unix_time: entity.unix_time,
                    formatting_type: entity.date_formatting.map(td_date_formatting),
                },
                "textEntityTypeEmailAddress" => td::TextEntityType::textEntityTypeEmailAddress,
                "textEntityTypeExpandableBlockQuote" => {
                    td::TextEntityType::textEntityTypeExpandableBlockQuote
                }
                "textEntityTypeHashtag" => td::TextEntityType::textEntityTypeHashtag,
                "textEntityTypeItalic" => td::TextEntityType::textEntityTypeItalic,
                "textEntityTypeMention" => td::TextEntityType::textEntityTypeMention,
                "textEntityTypeMentionName" => td::TextEntityType::textEntityTypeMentionName {
                    user_id: entity.user_id,
                },
                "textEntityTypePhoneNumber" => td::TextEntityType::textEntityTypePhoneNumber,
                "textEntityTypePre" => td::TextEntityType::textEntityTypePre,
                "textEntityTypePreCode" => td::TextEntityType::textEntityTypePreCode {
                    language: String::new(),
                },
                "textEntityTypeSpoiler" => td::TextEntityType::textEntityTypeSpoiler,
                "textEntityTypeStrikethrough" => td::TextEntityType::textEntityTypeStrikethrough,
                "textEntityTypeTextUrl" => td::TextEntityType::textEntityTypeTextUrl {
                    url: entity.url.clone(),
                },
                "textEntityTypeTonAddress" => td::TextEntityType::textEntityTypeTonAddress,
                "textEntityTypeUnderline" => td::TextEntityType::textEntityTypeUnderline,
                "textEntityTypeUrl" => td::TextEntityType::textEntityTypeUrl,
                _ => return None,
            };
            Some(td::TextEntity::textEntity {
                offset: entity.offset,
                length: entity.length,
                r#type,
            })
        })
        .collect()
}

fn build_draft_request(
    target: DraftTarget,
    snapshot: &DraftSnapshot,
) -> crate::tdlib::api::TdRequest {
    let mut request = td::set_chat_draft_message(target.chat_id);
    if let Some(topic) = target.topic {
        request = request.topic_id(topic.to_td());
    }
    if !snapshot.is_empty() {
        let reply_to = snapshot
            .reply
            .as_ref()
            .filter(|reply| reply.message_id > 0)
            .map(|reply| {
                let quote =
                    (!reply.quote_text.is_empty()).then(|| td::InputTextQuote::inputTextQuote {
                        text: td::FormattedText::formattedText {
                            text: reply.quote_text.clone(),
                            entities: Vec::new(),
                        },
                        rich_texts: Vec::new(),
                        position: reply.quote_position,
                    });
                td::InputMessageReplyTo::inputMessageReplyToMessage {
                    message_id: reply.message_id,
                    quote,
                    checklist_task_id: 0,
                    poll_option_id: reply.poll_option_id.clone(),
                }
            });
        let content = td::DraftMessageContent::draftMessageContentText {
            text: td::FormattedText::formattedText {
                text: snapshot.text.clone(),
                entities: td_text_entities(&snapshot.entities),
            },
            link_preview_options: None,
        };
        let draft = td::DraftMessage::draftMessage {
            reply_to,
            date: crate::store::models::unix_now() as i32,
            content,
            effect_id: 0,
            suggested_post_info: None,
        };
        request = request.draft_message(draft);
    }
    request.into()
}

impl App {
    fn draft_current_target(&self) -> Option<DraftTarget> {
        let chat_id = self.selected_chat?;
        Some(DraftTarget::from_chat_topic(chat_id, self.topics.current))
    }

    /// 当前输入框内容的规范快照（正文 + 可表达的实体 + 回复引用）。
    fn draft_live_snapshot(&self) -> DraftSnapshot {
        let entities = Value::Array(self.draft_entities_json());
        let reply = self
            .chat_actions
            .composer
            .reply_to
            .filter(|message_id| *message_id > 0)
            .map(|message_id| {
                let quote = self.chat_actions.composer.reply_quote.as_ref();
                DraftReply {
                    message_id,
                    quote_text: quote.map(|quote| quote.text.clone()).unwrap_or_default(),
                    quote_position: quote.map(|quote| quote.position).unwrap_or(0),
                    poll_option_id: self
                        .chat_actions
                        .composer
                        .reply_poll_option
                        .as_ref()
                        .map(|option| option.id.clone())
                        .unwrap_or_default(),
                }
            });
        canonical_snapshot(&DraftSnapshot {
            text: self.draft.clone(),
            entities: text_entities_from_json(Some(&entities)),
            reply,
        })
    }

    /// 把一份（已规范的）草稿写回输入框，包括格式、自定义 emoji 与回复状态。
    fn apply_draft_snapshot(&mut self, snapshot: &DraftSnapshot) {
        let (formats, emojis) = draft_state(snapshot);
        self.draft = snapshot.text.clone();
        self.draft_formats = formats;
        self.draft_emoji_entities = emojis
            .into_iter()
            .map(|(start, end, custom_emoji_id)| emoji::DraftEmojiEntity {
                start,
                end,
                custom_emoji_id,
            })
            .collect();
        self.draft_emoji_entities.sort_by_key(|entity| entity.start);
        let reply = snapshot.reply.as_ref().filter(|reply| reply.message_id > 0);
        self.chat_actions.composer.reply_to = reply.map(|reply| reply.message_id);
        self.chat_actions.composer.reply_quote = reply
            .filter(|reply| !reply.quote_text.is_empty())
            .map(|reply| ComposerQuote {
                text: reply.quote_text.clone(),
                position: reply.quote_position,
            });
        self.chat_actions.composer.reply_poll_option = reply
            .filter(|reply| !reply.poll_option_id.is_empty())
            .map(|reply| ComposerPollOption {
                id: reply.poll_option_id.clone(),
                text: String::new(),
            });
    }

    /// 打开会话 / 话题时切换到对应草稿；调用前旧草稿必须已经 flush。
    pub(super) fn draft_enter_target(&mut self, chat_id: i64, topic: Option<TopicRef>) {
        let target = DraftTarget::from_chat_topic(chat_id, topic);
        let snapshot = {
            let sync = &mut self.chat_actions.draft_sync;
            let cached = sync.cache.get(&target).cloned().unwrap_or_default();
            sync.remote.entry(target).or_insert_with(|| RemoteState {
                baseline: cached.clone(),
                ..RemoteState::default()
            });
            sync.target = Some(target);
            sync.due_at = None;
            cached
        };
        self.apply_draft_snapshot(&snapshot);
        self.chat_actions.draft_sync.observed = Some(self.draft_live_snapshot());
    }

    fn draft_send_snapshot(&mut self, target: DraftTarget, snapshot: DraftSnapshot) {
        if self.mock {
            return;
        }
        let seq = {
            let sync = &mut self.chat_actions.draft_sync;
            sync.seq = sync.seq.wrapping_add(1);
            sync.seq
        };
        let key = format!("{DRAFT_KEY_PREFIX}{seq}:{}", target.key_tag());
        let request = build_draft_request(target, &snapshot);
        if !self.queue.push(key.clone(), Priority::Normal, request) {
            eprintln!("[draft] 保存草稿入队失败：{key}");
            crate::ui::components::toast::error("草稿同步失败：请求队列已满");
            if let Some(remote) = self.chat_actions.draft_sync.remote.get_mut(&target) {
                remote.failed = Some(snapshot);
            }
            return;
        }
        let now = self.clock;
        let sync = &mut self.chat_actions.draft_sync;
        sync.inflight.insert(
            key,
            InflightDraft {
                target,
                snapshot: snapshot.clone(),
                sent_at: now,
                acked_at: None,
            },
        );
        let remote = sync.remote.entry(target).or_default();
        remote.awaiting = Some(snapshot);
        remote.failed = None;
        if sync.target == Some(target) {
            sync.due_at = None;
        }
    }

    /// 切会话 / 进编辑 / 关页面前，把当前输入立即提交（不等防抖）。
    pub(super) fn draft_flush_current(&mut self) {
        if self.mock || self.chat_actions.composer.editing.is_some() {
            return;
        }
        let Some(target) = self.draft_current_target() else {
            return;
        };
        let live = self.draft_live_snapshot();
        let should_send = {
            let sync = &mut self.chat_actions.draft_sync;
            sync.observed = Some(live.clone());
            if live.is_empty() {
                sync.cache.remove(&target);
            } else {
                sync.cache.insert(target, live.clone());
            }
            let remote = sync.remote.entry(target).or_insert_with(|| RemoteState {
                baseline: live.clone(),
                ..RemoteState::default()
            });
            live != remote.baseline
                && remote.awaiting.as_ref() != Some(&live)
                && remote.failed.as_ref() != Some(&live)
        };
        if should_send {
            self.draft_send_snapshot(target, live);
        }
        if self.chat_actions.draft_sync.target == Some(target) {
            self.chat_actions.draft_sync.due_at = None;
        }
    }

    /// 离开会话回到列表：先保存旧草稿，再清空当前输入框的临时显示。
    pub(super) fn draft_leave_chat(&mut self) {
        self.draft_flush_current();
        self.chat_actions.draft_sync.target = None;
        self.chat_actions.draft_sync.due_at = None;
        self.chat_actions.draft_sync.observed = None;
        self.draft.clear();
        self.clear_draft_entities();
    }

    /// 删除 / 退出会话时丢弃当前草稿状态，不再把输入写回即将消失的会话。
    pub(super) fn draft_forget_current(&mut self) {
        if let Some(target) = self.draft_current_target() {
            let sync = &mut self.chat_actions.draft_sync;
            sync.cache.remove(&target);
            sync.remote.remove(&target);
        }
        self.chat_actions.draft_sync.target = None;
        self.chat_actions.draft_sync.due_at = None;
        self.chat_actions.draft_sync.observed = None;
        self.draft.clear();
        self.clear_draft_entities();
    }

    /// 每帧推进：到点提交、回收回包兜底。返回等待提交的剩余秒数（给重绘分档用）。
    pub(super) fn draft_tick(&mut self, now: f64) -> Option<Duration> {
        if !self.mock {
            let mut expired = Vec::new();
            for (key, request) in &self.chat_actions.draft_sync.inflight {
                let ack_expired = request
                    .acked_at
                    .is_some_and(|acked| now - acked >= DRAFT_ACK_ECHO_TIMEOUT_SECS);
                let send_expired = now - request.sent_at >= DRAFT_REQUEST_FALLBACK_SECS;
                if ack_expired || send_expired {
                    expired.push(key.clone());
                }
            }
            for key in expired {
                if let Some(request) = self.chat_actions.draft_sync.inflight.remove(&key) {
                    if let Some(remote) =
                        self.chat_actions.draft_sync.remote.get_mut(&request.target)
                    {
                        if remote.awaiting.as_ref() == Some(&request.snapshot) {
                            remote.baseline = request.snapshot.clone();
                            remote.awaiting = None;
                        }
                    }
                }
            }
        }
        let Some(target) = self.chat_actions.draft_sync.target else {
            return None;
        };
        if self.chat_actions.composer.editing.is_some() {
            return None;
        }
        let live = self.draft_live_snapshot();
        let send = {
            let sync = &mut self.chat_actions.draft_sync;
            if live.is_empty() {
                sync.cache.remove(&target);
            } else {
                sync.cache.insert(target, live.clone());
            }
            let remote = sync.remote.entry(target).or_insert_with(|| RemoteState {
                baseline: live.clone(),
                ..RemoteState::default()
            });
            if remote.failed.as_ref() == Some(&live) {
                sync.observed = Some(live);
                sync.due_at = None;
                None
            } else {
                if remote.failed.is_some() {
                    remote.failed = None;
                }
                if live == remote.baseline || remote.awaiting.as_ref() == Some(&live) {
                    sync.observed = Some(live);
                    sync.due_at = None;
                    None
                } else {
                    let changed = sync.observed.as_ref() != Some(&live);
                    sync.observed = Some(live.clone());
                    if changed || sync.due_at.is_none() {
                        sync.due_at = Some(now + DRAFT_DEBOUNCE_SECS);
                    }
                    match sync.due_at {
                        Some(at) if now >= at => Some(live),
                        _ => None,
                    }
                }
            }
        };
        if let Some(snapshot) = send {
            self.draft_send_snapshot(target, snapshot);
        }
        self.draft_next_wake(now)
    }

    fn draft_next_wake(&self, now: f64) -> Option<Duration> {
        let sync = &self.chat_actions.draft_sync;
        let mut wait = sync.due_at.map(|at| (at - now).max(0.0));
        for request in sync.inflight.values() {
            let at = request
                .acked_at
                .map(|acked| acked + DRAFT_ACK_ECHO_TIMEOUT_SECS)
                .unwrap_or(request.sent_at + DRAFT_REQUEST_FALLBACK_SECS);
            let remaining = (at - now).max(0.0);
            wait = Some(wait.map_or(remaining, |current: f64| current.min(remaining)));
        }
        wait.map(|secs| Duration::from_secs_f64(secs.max(0.001)))
    }

    fn draft_remote_snapshot(&mut self, target: DraftTarget, snapshot: DraftSnapshot) {
        if self.mock {
            return;
        }
        let active = self.chat_actions.draft_sync.target == Some(target);
        if active && self.chat_actions.composer.editing.is_some() {
            return;
        }
        let live = if active {
            Some(self.draft_live_snapshot())
        } else {
            None
        };
        if !active
            && snapshot.is_empty()
            && !self.chat_actions.draft_sync.remote.contains_key(&target)
        {
            self.chat_actions.draft_sync.cache.remove(&target);
            return;
        }
        let mut apply = None;
        {
            let sync = &mut self.chat_actions.draft_sync;
            let remote = sync.remote.entry(target).or_default();
            if let Some(awaiting) = remote.awaiting.as_ref() {
                if awaiting == &snapshot {
                    remote.baseline = snapshot.clone();
                    remote.awaiting = None;
                    remote.failed = None;
                    Self::draft_cache_store(sync, target, snapshot);
                }
                // awaiting 期间收到的其它内容可能是 TDLib 文档所说的旧草稿，
                // 当前输入框与缓存里的本端内容优先。
                return;
            }
            if let Some(live) = live.as_ref() {
                if live == &remote.baseline {
                    let changed = &snapshot != &remote.baseline;
                    remote.baseline = snapshot.clone();
                    remote.failed = None;
                    Self::draft_cache_store(sync, target, snapshot.clone());
                    if changed {
                        apply = Some(snapshot);
                    }
                } else if live == &snapshot {
                    remote.baseline = snapshot.clone();
                    remote.failed = None;
                    Self::draft_cache_store(sync, target, snapshot);
                }
                // 本地正在输入且内容不同：按 TDLib 文档忽略这份可能过期的 update。
            } else {
                remote.baseline = snapshot.clone();
                remote.failed = None;
                Self::draft_cache_store(sync, target, snapshot);
            }
        }
        if let Some(snapshot) = apply {
            if active && self.chat_actions.draft_sync.target == Some(target) {
                self.apply_draft_snapshot(&snapshot);
                self.chat_actions.draft_sync.observed = Some(self.draft_live_snapshot());
            }
        }
    }

    fn draft_cache_store(sync: &mut DraftSync, target: DraftTarget, snapshot: DraftSnapshot) {
        if snapshot.is_empty() {
            sync.cache.remove(&target);
        } else {
            sync.cache.insert(target, snapshot);
        }
    }

    /// updateNewChat / getChat 的 chat 对象。
    pub(super) fn draft_ingest_chat(&mut self, chat: &Value) {
        let Some(chat_id) = int_field(chat, "id") else {
            return;
        };
        let snapshot = canonical_snapshot(
            &crate::store::draft::from_draft_message(chat.get("draft_message")).unwrap_or_default(),
        );
        self.draft_remote_snapshot(
            DraftTarget {
                chat_id,
                topic: None,
            },
            snapshot,
        );
    }

    /// updateChatDraftMessage（draft_message 为 null 表示清空）。
    pub(super) fn draft_on_chat_update(&mut self, update: &Value) {
        let Some(chat_id) = int_field(update, "chat_id") else {
            return;
        };
        let snapshot = canonical_snapshot(
            &crate::store::draft::from_draft_message(update.get("draft_message"))
                .unwrap_or_default(),
        );
        self.draft_remote_snapshot(
            DraftTarget {
                chat_id,
                topic: None,
            },
            snapshot,
        );
    }

    /// getForumTopic / getDirectMessagesChatTopic 的回包。
    pub(super) fn draft_ingest_topic_value(
        &mut self,
        fallback_chat_id: Option<i64>,
        value: &Value,
    ) {
        let kind = value
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let (chat_id, topic, draft) = match kind {
            "forumTopic" => {
                let chat_id = value
                    .pointer("/info/chat_id")
                    .and_then(crate::store::models::int_of)
                    .or(fallback_chat_id);
                let topic_id = value
                    .pointer("/info/forum_topic_id")
                    .and_then(crate::store::models::int_of);
                (
                    chat_id,
                    topic_id.map(|id| DraftTopic::Forum(id as i32)),
                    value.get("draft_message"),
                )
            }
            "directMessagesChatTopic" => {
                let chat_id = value
                    .get("chat_id")
                    .and_then(crate::store::models::int_of)
                    .or(fallback_chat_id);
                let topic_id = value.get("id").and_then(crate::store::models::int_of);
                (
                    chat_id,
                    topic_id.map(DraftTopic::DirectMessages),
                    value.get("draft_message"),
                )
            }
            _ => (None, None, None),
        };
        let (Some(chat_id), Some(topic)) = (chat_id, topic) else {
            return;
        };
        let snapshot =
            canonical_snapshot(&crate::store::draft::from_draft_message(draft).unwrap_or_default());
        self.draft_remote_snapshot(
            DraftTarget {
                chat_id,
                topic: Some(topic),
            },
            snapshot,
        );
    }

    /// updateForumTopic（字段在 update 顶层）。
    pub(super) fn draft_on_forum_topic_update(&mut self, update: &Value) {
        let (Some(chat_id), Some(topic_id)) = (
            int_field(update, "chat_id"),
            int_field(update, "forum_topic_id"),
        ) else {
            return;
        };
        let snapshot = canonical_snapshot(
            &crate::store::draft::from_draft_message(update.get("draft_message"))
                .unwrap_or_default(),
        );
        self.draft_remote_snapshot(
            DraftTarget {
                chat_id,
                topic: Some(DraftTopic::Forum(topic_id as i32)),
            },
            snapshot,
        );
    }

    /// setChatDraftMessage 回 Ok：开始等对应 update（超时后以已回包内容为基准）。
    pub(super) fn draft_on_save_ok(&mut self, key: &str) {
        let info = self
            .chat_actions
            .draft_sync
            .inflight
            .get(key)
            .map(|request| (request.target, request.snapshot.clone()));
        let Some((target, snapshot)) = info else {
            return;
        };
        let still_awaiting = self
            .chat_actions
            .draft_sync
            .remote
            .get(&target)
            .and_then(|remote| remote.awaiting.as_ref())
            == Some(&snapshot);
        if still_awaiting {
            if let Some(request) = self.chat_actions.draft_sync.inflight.get_mut(key) {
                request.acked_at = Some(self.clock);
            }
        } else {
            self.chat_actions.draft_sync.inflight.remove(key);
        }
    }

    /// setChatDraftMessage 失败 / 超时：解除 awaiting，保留本地草稿供用户重试。
    pub(super) fn draft_on_save_error(&mut self, key: &str, message: &str) {
        let Some(request) = self.chat_actions.draft_sync.inflight.remove(key) else {
            return;
        };
        if let Some(remote) = self.chat_actions.draft_sync.remote.get_mut(&request.target) {
            if remote.awaiting.as_ref() == Some(&request.snapshot) {
                remote.awaiting = None;
                remote.failed = Some(request.snapshot.clone());
            }
        }
        if self.chat_actions.draft_sync.target == Some(request.target) {
            self.chat_actions.draft_sync.due_at = None;
        }
        eprintln!(
            "[draft] 保存草稿失败 chat={} topic={:?}: {message}",
            request.target.chat_id, request.target.topic
        );
        crate::ui::components::toast::error(format!("草稿同步失败：{message}"));
    }

    /// 发送消息后立即清空云端草稿；排在更早的保存请求之后（同优先级按 seq 发）。
    pub(super) fn draft_after_send(&mut self) {
        let Some(target) = self.draft_current_target() else {
            return;
        };
        let need_clear = {
            let sync = &mut self.chat_actions.draft_sync;
            let remote = sync.remote.get(&target);
            let had_draft = sync.cache.contains_key(&target)
                || remote.is_some_and(|remote| {
                    !remote.baseline.is_empty()
                        || remote
                            .awaiting
                            .as_ref()
                            .is_some_and(|awaiting| !awaiting.is_empty())
                })
                || sync
                    .inflight
                    .values()
                    .any(|request| request.target == target);
            sync.cache.remove(&target);
            sync.due_at = None;
            sync.observed = Some(DraftSnapshot::default());
            had_draft
        };
        if need_clear {
            self.draft_send_snapshot(target, DraftSnapshot::default());
        }
    }

    /// 退出兜底：直接交给 TDLib 发送当前尚未提交的草稿。
    pub(super) fn draft_flush_on_exit(&mut self) {
        if self.mock || self.chat_actions.composer.editing.is_some() {
            return;
        }
        let Some(target) = self.draft_current_target() else {
            return;
        };
        let live = self.draft_live_snapshot();
        let should_send = {
            let remote = self
                .chat_actions
                .draft_sync
                .remote
                .get(&target)
                .cloned()
                .unwrap_or_default();
            live != remote.baseline
                && remote.awaiting.as_ref() != Some(&live)
                && remote.failed.as_ref() != Some(&live)
        };
        if !should_send {
            return;
        }
        let request = build_draft_request(target, &live)
            .with_extra(format!("{DRAFT_KEY_PREFIX}exit:{}", target.key_tag()));
        if let Err(error) = self.send_result(request) {
            eprintln!(
                "[draft] 退出时提交草稿失败 chat={}: {error}",
                target.chat_id
            );
        }
    }
}
