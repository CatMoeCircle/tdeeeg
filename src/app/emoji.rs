//! App-level emoji picker services: custom emoji groups, cloud search,
//! message reactions and custom-emoji draft entities.

use super::*;
use std::ops::Range;

use crate::store::draft_format::utf16_len;
use crate::tdlib::api::{td_api as td, TdRequest};

const SEARCH_LIMIT: usize = 50;

#[derive(Debug, Clone, Default)]
pub(crate) struct EmojiGroupView {
    pub id: i64,
    pub title: String,
    pub emoji_ids: Vec<i64>,
    pub loaded: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct EmojiSearchSnapshot {
    pub generation: u64,
    pub loading: bool,
    pub custom_ids: Vec<i64>,
    pub keyword_emojis: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct DraftEmojiEntity {
    start: usize,
    end: usize,
    custom_emoji_id: i64,
}

fn reaction_key(reaction: &crate::data::emoji::EmojiRef) -> String {
    match reaction {
        crate::data::emoji::EmojiRef::Unicode(emoji) => format!("e:{emoji}"),
        crate::data::emoji::EmojiRef::Custom(id) => format!("c:{id}"),
    }
}

/// `reactionTypeEmoji` / `reactionTypeCustomEmoji` → 可展示的 EmojiRef；
/// `reactionTypePaid` / unknown 没有可展示的 emoji。
fn reaction_from_type(value: &Value) -> Option<crate::data::emoji::EmojiRef> {
    let kind = value.get("@type").and_then(Value::as_str)?;
    match kind {
        "reactionTypeEmoji" => value
            .get("emoji")
            .and_then(Value::as_str)
            .filter(|emoji| !emoji.is_empty())
            .map(|emoji| crate::data::emoji::EmojiRef::Unicode(emoji.to_owned())),
        "reactionTypeCustomEmoji" => crate::store::models::int_field(value, "custom_emoji_id")
            .filter(|id| *id > 0)
            .map(crate::data::emoji::EmojiRef::Custom),
        _ => None,
    }
}

fn reaction_type(reaction: &crate::data::emoji::EmojiRef) -> td::ReactionType {
    match reaction {
        crate::data::emoji::EmojiRef::Unicode(emoji) => td::ReactionType::reactionTypeEmoji {
            emoji: emoji.clone(),
        },
        crate::data::emoji::EmojiRef::Custom(id) => td::ReactionType::reactionTypeCustomEmoji {
            custom_emoji_id: *id,
        },
    }
}

fn same_reaction(
    left: &crate::store::message::Reaction,
    right: &crate::data::emoji::EmojiRef,
) -> bool {
    match right {
        crate::data::emoji::EmojiRef::Unicode(emoji) => {
            left.custom_emoji_id.is_none() && left.emoji == *emoji
        }
        crate::data::emoji::EmojiRef::Custom(id) => left.custom_emoji_id == Some(*id),
    }
}

fn optimistic_reaction(
    reactions: &mut Vec<crate::store::message::Reaction>,
    reaction: &crate::data::emoji::EmojiRef,
    chosen: bool,
) {
    if let Some(existing) = reactions
        .iter_mut()
        .find(|item| same_reaction(item, reaction))
    {
        if chosen {
            if !existing.chosen {
                existing.count = existing.count.saturating_add(1);
            }
            existing.chosen = true;
        } else {
            existing.count = existing.count.saturating_sub(1);
            existing.chosen = false;
        }
        reactions.retain(|item| item.count > 0);
        return;
    }
    if chosen {
        reactions.push(crate::store::message::Reaction {
            emoji: match reaction {
                crate::data::emoji::EmojiRef::Unicode(emoji) => emoji.clone(),
                crate::data::emoji::EmojiRef::Custom(_) => String::new(),
            },
            custom_emoji_id: match reaction {
                crate::data::emoji::EmojiRef::Custom(id) => Some(*id),
                _ => None,
            },
            count: 1,
            chosen: true,
            // 本地乐观更新：刚点的回应只有自己一个回应者（头像行只画空心环，
            // 名字要等 TDLib 的 updateMessageReactions 把 users 补齐）。
            recent_senders: vec![1],
            sender_names: Vec::new(),
            sender_accents: Vec::new(),
            sender_photos: Vec::new(),
            paid: false,
        });
    }
}

fn reconcile_entities(entities: &mut Vec<DraftEmojiEntity>, old: &str, new: &str) {
    if old == new {
        return;
    }
    let edit = crate::store::draft_format::common_edit(old, new);
    let (prefix, old_end) = (edit.prefix, edit.old_end);
    let delta = edit.delta();
    entities.retain_mut(|entity| {
        if entity.end <= prefix {
            true
        } else if entity.start >= old_end {
            if delta >= 0 {
                entity.start = entity.start.saturating_add(delta as usize);
                entity.end = entity.end.saturating_add(delta as usize);
            } else {
                let shift = delta.unsigned_abs();
                entity.start = entity.start.saturating_sub(shift);
                entity.end = entity.end.saturating_sub(shift);
            }
            entity.end <= new.len()
        } else {
            false
        }
    });
    entities.sort_by_key(|entity| entity.start);
}

/// `getStickerSet` / `searchStickers` 响应里的贴纸 → custom emoji id。
///
/// TDLib 1.8.70 把 id 放在 `full_type`，解析统一交给 custom_emoji 模块，
/// 避免 picker 分组 / 云搜索各写一份；结果排序去重后直接用于批量下载。
fn custom_emoji_ids_from_update(update: &Value) -> Vec<i64> {
    let mut ids = update
        .get("stickers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(super::custom_emoji::custom_emoji_id_from_sticker)
        .collect::<Vec<_>>();
    ids.sort_unstable();
    ids.dedup();
    ids
}

impl App {
    pub(crate) fn request_emoji_picker(&mut self) {
        if self.mock {
            return;
        }
        self.emoji_groups_wanted = true;
        if self.emoji_groups_requested || self.clock < self.emoji_groups_retry_at {
            return;
        }
        self.emoji_groups_requested = true;
        self.emoji_groups_requested_at = self.clock;
        let generation = self.custom_emoji_generation();
        let installed = self.queue.push(
            format!("emoji_installed_sets:{generation}"),
            Priority::Normal,
            td::get_installed_sticker_sets(td::StickerType::stickerTypeCustomEmoji),
        );
        let trending = self.queue.push(
            format!("emoji_trending_sets:{generation}"),
            Priority::Low,
            td::get_trending_sticker_sets(td::StickerType::stickerTypeCustomEmoji, 0, 100),
        );
        if !installed || !trending {
            self.emoji_groups_requested = false;
            self.schedule_emoji_groups_retry();
        }
    }

    /// 自定义 emoji 组的签名（非空组数 / 总 emoji 数）：宿主用它判断要不要把
    /// 新加载的分页推回已打开的 picker。
    pub(crate) fn emoji_groups_signature(&self) -> (usize, usize) {
        self.emoji_groups
            .iter()
            .filter(|group| !group.emoji_ids.is_empty())
            .fold((0usize, 0usize), |(groups, emojis), group| {
                (groups + 1, emojis + group.emoji_ids.len())
            })
    }

    /// picker 侧的自定义 emoji 组快照（只包含已加载出内容的组）。
    pub(crate) fn emoji_picker_groups(
        &self,
    ) -> Vec<crate::ui::overlays::emoji_picker::CustomEmojiGroup> {
        self.emoji_groups
            .iter()
            .map(
                |group| crate::ui::overlays::emoji_picker::CustomEmojiGroup {
                    title: group.title.clone(),
                    emoji: group
                        .emoji_ids
                        .iter()
                        .map(|id| {
                            crate::ui::overlays::emoji_picker::CustomEmoji::new(
                                *id,
                                self.custom_emoji_fallback(*id).unwrap_or("★"),
                            )
                        })
                        .collect(),
                },
            )
            .collect()
    }

    /// Load the next batch of custom emoji groups in catalog order. The UI calls
    /// this near the end of the Custom grid; existing single-flight and retry state
    /// remains owned by ensure_emoji_sets.
    pub(crate) fn load_more_emoji_groups(&mut self) {
        let now = self.clock;
        let ids = self
            .emoji_groups
            .iter()
            .filter(|group| {
                !group.loaded
                    && !self.emoji_set_requested.contains(&group.id)
                    && self
                        .emoji_set_retry_at
                        .get(&group.id)
                        .copied()
                        .unwrap_or(0.0)
                        <= now
            })
            .map(|group| group.id)
            .take(8)
            .collect::<Vec<_>>();
        self.ensure_emoji_sets(ids);
    }

    pub(crate) fn emoji_search(&self) -> EmojiSearchSnapshot {
        self.emoji_search.clone()
    }

    pub(crate) fn search_emoji_cloud(&mut self, query: &str, generation: u64) {
        let query = query.trim();
        self.emoji_search_query = query.to_owned();
        self.emoji_search = EmojiSearchSnapshot {
            generation,
            loading: !query.is_empty(),
            custom_ids: Vec::new(),
            keyword_emojis: Vec::new(),
        };
        self.emoji_search_keywords_done = query.is_empty();
        self.emoji_search_stickers_done = query.is_empty();
        if query.is_empty() || self.mock {
            return;
        }
        let language = self
            .settings
            .language
            .effective_pack_id()
            .split(['-', '_'])
            .next()
            .filter(|code| !code.is_empty())
            .unwrap_or("en")
            .to_owned();
        self.queue.push(
            format!("emoji_search:{generation}"),
            Priority::Normal,
            td::search_emojis(query.to_owned(), vec![language]),
        );
    }

    /// 贴纸集目录回包：回复是 `stickerSets`（StickerSetInfo 列表）。
    pub(super) fn note_emoji_sticker_sets(&mut self, extra: &str, update: &Value) {
        let Some((kind, generation)) = extra.split_once(':') else {
            return;
        };
        if !matches!(kind, "emoji_installed_sets" | "emoji_trending_sets") {
            return;
        }
        if generation.parse::<u64>().ok() != Some(self.custom_emoji_generation()) {
            return;
        }
        let Some(sets) = update.get("sets").and_then(Value::as_array) else {
            return;
        };
        let mut added = Vec::new();
        for set in sets {
            let Some(id) = crate::store::models::int_field(set, "id") else {
                continue;
            };
            if self.emoji_groups.iter().any(|group| group.id == id) {
                continue;
            }
            let title = set
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Emoji")
                .to_owned();
            self.emoji_groups.push(EmojiGroupView {
                id,
                title,
                emoji_ids: Vec::new(),
                loaded: false,
            });
            added.push(id);
        }
        self.ensure_emoji_sets(added.into_iter().take(8));
    }

    pub(super) fn ensure_emoji_sets(&mut self, ids: impl IntoIterator<Item = i64>) {
        let generation = self.custom_emoji_generation();
        for id in ids {
            if id <= 0 || self.emoji_set_requested.contains(&id) {
                continue;
            }
            if self.emoji_set_retry_at.get(&id).copied().unwrap_or(0.0) > self.clock {
                continue;
            }
            if self
                .emoji_groups
                .iter()
                .any(|group| group.id == id && group.loaded)
            {
                continue;
            }
            self.emoji_set_requested.insert(id);
            self.emoji_set_requested_at.insert(id, self.clock);
            let pushed = self.queue.push(
                format!("emoji_set:{generation}:{id}"),
                Priority::Low,
                td::get_sticker_set(id),
            );
            if !pushed {
                self.emoji_set_requested.remove(&id);
                self.schedule_emoji_set_retry(id);
            }
        }
    }

    // 1.8.70 的 `sticker` 把 custom emoji id 放在 `full_type`
    // (`stickerFullTypeCustomEmoji`) 里，顶层没有该字段。id 解析统一走
    // `custom_emoji_ids_from_update`（JSON 指针 → 旧 schema 顶层兜底）。
    pub(super) fn note_emoji_set(&mut self, extra: &str, update: &Value) {
        let Some(rest) = extra.strip_prefix("emoji_set:") else {
            return;
        };
        let Some((generation, id)) = rest.split_once(':') else {
            return;
        };
        if generation.parse::<u64>().ok() != Some(self.custom_emoji_generation()) {
            return;
        }
        let Ok(id) = id.parse::<i64>() else { return };
        let ids = custom_emoji_ids_from_update(update);
        if let Some(group) = self.emoji_groups.iter_mut().find(|group| group.id == id) {
            group.loaded = true;
            group.emoji_ids = ids;
        }
        // 这里只登记组内容，不整批 ensure：分组可能还没滚进视口，整批拉元数据 +
        // 下载会把调度器占满（滚到底之前就下载了看不见的表情）。可见格子绘制时
        // 由 paint_cached 登记缺失 id，宿主按视口补拉。
    }

    /// 云搜索关键词回包：`emojiKeywords`（emojiKeyword 列表）。
    pub(super) fn note_emoji_search_keywords(&mut self, extra: &str, update: &Value) {
        let Some(generation) = extra
            .strip_prefix("emoji_search:")
            .and_then(|v| v.parse::<u64>().ok())
        else {
            return;
        };
        if self.emoji_search.generation != generation {
            return;
        }
        let mut keyword_emojis = update
            .get("emoji_keywords")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| item.get("emoji").and_then(Value::as_str))
            .filter(|emoji| !emoji.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        keyword_emojis.sort();
        keyword_emojis.dedup();
        let language = self
            .settings
            .language
            .effective_pack_id()
            .split(['-', '_'])
            .next()
            .filter(|code| !code.is_empty())
            .unwrap_or("en")
            .to_owned();
        let emojis = keyword_emojis.join(" ");
        let stickers_queued = self.queue.push(
            format!("emoji_custom_search:{generation}"),
            Priority::Low,
            td::search_stickers(
                td::StickerType::stickerTypeCustomEmoji,
                emojis,
                self.emoji_search_query.clone(),
                vec![language],
                0,
                SEARCH_LIMIT as i32,
            ),
        );
        self.emoji_search.keyword_emojis = keyword_emojis;
        self.emoji_search_keywords_done = true;
        self.emoji_search_stickers_done = !stickers_queued;
        self.emoji_search.loading =
            !(self.emoji_search_keywords_done && self.emoji_search_stickers_done);
    }

    // 同 note_emoji_set：id 在 `full_type` 里，统一走 custom_emoji 模块的解析。
    pub(super) fn note_emoji_search_stickers(&mut self, extra: &str, update: &Value) {
        let Some(generation) = extra
            .strip_prefix("emoji_custom_search:")
            .and_then(|v| v.parse::<u64>().ok())
        else {
            return;
        };
        if self.emoji_search.generation != generation {
            return;
        }
        let ids = custom_emoji_ids_from_update(update);
        self.emoji_search.custom_ids = ids;
        self.emoji_search_stickers_done = true;
        self.emoji_search.loading =
            !(self.emoji_search_keywords_done && self.emoji_search_stickers_done);
        // 搜索结果同样按视口补拉：绘制到哪个格子才登记哪个 id（见 paint_cached）。
    }

    fn schedule_emoji_groups_retry(&mut self) {
        self.emoji_groups_requested = false;
        self.emoji_groups_requested_at = 0.0;
        self.emoji_groups_attempts = self.emoji_groups_attempts.saturating_add(1);
        self.emoji_groups_retry_at =
            self.clock + super::custom_emoji::retry_delay(self.emoji_groups_attempts);
    }

    fn schedule_emoji_set_retry(&mut self, id: i64) {
        self.emoji_set_requested.remove(&id);
        self.emoji_set_requested_at.remove(&id);
        let attempts = self.emoji_set_attempts.entry(id).or_insert(0);
        *attempts = attempts.saturating_add(1);
        self.emoji_set_retry_at
            .insert(id, self.clock + super::custom_emoji::retry_delay(*attempts));
    }

    pub(super) fn retry_emoji_metadata_requests(&mut self, now: f64) {
        if self.emoji_groups_wanted
            && self.emoji_groups_requested
            && now - self.emoji_groups_requested_at > 30.0
        {
            self.schedule_emoji_groups_retry();
        }
        if self.emoji_groups_wanted
            && !self.emoji_groups_requested
            && now >= self.emoji_groups_retry_at
        {
            self.request_emoji_picker();
        }
        let mut due = self
            .emoji_set_retry_at
            .iter()
            .filter_map(|(id, at)| (*at <= now).then_some(*id))
            .collect::<Vec<_>>();
        due.extend(
            self.emoji_set_requested_at
                .iter()
                .filter_map(|(id, at)| (now - *at > 30.0).then_some(*id)),
        );
        due.sort_unstable();
        due.dedup();
        if !due.is_empty() {
            for id in &due {
                self.emoji_set_requested.remove(id);
                self.emoji_set_requested_at.remove(id);
                if !self.emoji_set_retry_at.contains_key(id) {
                    self.schedule_emoji_set_retry(*id);
                } else {
                    self.emoji_set_retry_at.remove(id);
                    self.emoji_set_attempts.remove(id);
                }
            }
            self.ensure_emoji_sets(due);
        }
    }

    pub(super) fn note_emoji_search_error(&mut self, extra: &str) {
        if let Some(generation) = extra
            .strip_prefix("emoji_search:")
            .or_else(|| extra.strip_prefix("emoji_custom_search:"))
            .and_then(|value| value.parse::<u64>().ok())
        {
            if self.emoji_search.generation != generation {
                return;
            }
            if extra.starts_with("emoji_search:") {
                self.emoji_search_keywords_done = true;
                self.emoji_search_stickers_done = true;
            } else {
                self.emoji_search_stickers_done = true;
            }
            self.emoji_search.loading =
                !(self.emoji_search_keywords_done && self.emoji_search_stickers_done);
            return;
        }
        if extra.starts_with("emoji_installed_sets:") || extra.starts_with("emoji_trending_sets:") {
            self.emoji_groups_requested = false;
            self.schedule_emoji_groups_retry();
        }
        if let Some(id) = extra
            .strip_prefix("emoji_set:")
            .and_then(|rest| rest.rsplit(':').next())
            .and_then(|id| id.parse::<i64>().ok())
        {
            self.emoji_set_requested.remove(&id);
            self.schedule_emoji_set_retry(id);
        }
    }

    pub(super) fn note_emoji_status_ok(&mut self, extra: &str) {
        let Some((key, _, _)) = self.emoji_status_pending.as_ref() else {
            return;
        };
        if key != extra {
            return;
        }
        self.emoji_status_pending = None;
        crate::ui::components::toast::success("Emoji 状态已更新");
    }

    pub(super) fn note_emoji_status_error(&mut self, extra: &str, message: &str) {
        let Some((key, previous, _)) = self.emoji_status_pending.as_ref() else {
            return;
        };
        if key != extra {
            return;
        }
        let previous = *previous;
        self.emoji_status_pending = None;
        if let Some(data) = self.profile_page.as_mut() {
            data.emoji_status = previous;
        }
        let message = if message.is_empty() {
            "Emoji 状态更新失败"
        } else {
            message
        };
        crate::ui::components::toast::error(format!("Emoji 状态更新失败：{message}"));
    }

    pub(crate) fn record_emoji_used(&mut self, item: &crate::data::emoji::EmojiRef) {
        self.settings.emoji.record(item);
    }

    /// Add or remove a reaction. The queued request and optimistic local mutation use
    /// the same stable EmojiRef, never a grid index or reused view identity.
    pub(crate) fn set_message_reaction(
        &mut self,
        message_id: i64,
        reaction: &crate::data::emoji::EmojiRef,
    ) {
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        let Some(message) = self
            .messages
            .iter()
            .find(|message| message.id == message_id)
        else {
            return;
        };
        // V1 第二层防御：会话限定了反应集（频道）时，选择器 / 快捷栏之外的
        // 调用路径（快捷键、旧状态）也不能把不允许的 emoji 发出去。
        if let (Some(emoji), Some(chat)) = (reaction.as_unicode(), self.chat_by_id(chat_id)) {
            if !chat.available_reactions.allows(emoji) {
                crate::ui::components::toast::error("这个会话不允许该回应");
                return;
            }
        }
        // 自定义（TGS）emoji 反应要 TDLib 明确允许；频道恒不允许。
        if reaction.as_custom().is_some() {
            let allow_custom = self
                .message_reactions_available
                .get(&chat_id)
                .map(|available| available.allow_custom)
                .unwrap_or(!matches!(
                    self.chat_by_id(chat_id).map(|chat| chat.kind),
                    Some(crate::store::models::ChatKind::Channel)
                ));
            if !allow_custom {
                crate::ui::components::toast::error("这个会话不允许自定义 emoji 回应");
                return;
            }
        }
        let chosen = !message
            .reactions
            .iter()
            .find(|item| same_reaction(item, reaction))
            .map(|item| item.chosen)
            .unwrap_or(false);
        let key = reaction_key(reaction);
        let generation = self.custom_emoji_generation();
        let request = if chosen {
            TdRequest::from(td::add_message_reaction(
                chat_id,
                message_id,
                reaction_type(reaction),
                false,
                false,
            ))
        } else {
            TdRequest::from(td::remove_message_reaction(
                chat_id,
                message_id,
                reaction_type(reaction),
            ))
        };
        self.queue.push(
            format!("message_reaction:{generation}:{chat_id}:{message_id}:{key}"),
            Priority::High,
            request,
        );
        if let Some(message) = self
            .messages
            .iter_mut()
            .find(|message| message.id == message_id)
        {
            optimistic_reaction(&mut message.reactions, reaction, chosen);
        }
        if let crate::data::emoji::EmojiRef::Custom(id) = reaction {
            self.ensure_custom_emojis([*id]);
        }
        self.record_emoji_used(reaction);
    }

    /// Apply an unsolicited updateMessageReaction only to the currently open message.
    pub(super) fn apply_message_reaction_update(&mut self, update: &Value) {
        let chat_id = update.get("chat_id").and_then(Value::as_i64);
        let message_id = update.get("message_id").and_then(Value::as_i64);
        if chat_id != self.selected_chat {
            return;
        }
        let Some(message_id) = message_id else { return };
        let Some(reaction) = update.get("reaction_type").and_then(reaction_from_type) else {
            return;
        };
        let chosen = update
            .get("is_chosen")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let count = update
            .get("new_count")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0) as i32;
        if let Some(message) = self
            .messages
            .iter_mut()
            .find(|message| message.id == message_id)
        {
            if let Some(existing) = message
                .reactions
                .iter_mut()
                .find(|item| same_reaction(item, &reaction))
            {
                existing.count = count;
                existing.chosen = chosen;
            } else if count > 0 {
                message.reactions.push(crate::store::message::Reaction {
                    emoji: match &reaction {
                        crate::data::emoji::EmojiRef::Unicode(emoji) => emoji.clone(),
                        _ => String::new(),
                    },
                    custom_emoji_id: match &reaction {
                        crate::data::emoji::EmojiRef::Custom(id) => Some(*id),
                        _ => None,
                    },
                    count,
                    chosen,
                    // `updateMessageReactions` 的权威结构在 `reactions_from_json` 里解析
                    // （含 recent_sender_ids / 付费标记）；这条乐观更新只表示「有人选了」，
                    // 回应者留空，界面按总数显示数字。
                    recent_senders: Vec::new(),
                    ..Default::default()
                });
            }
            message.reactions.retain(|item| item.count > 0);
        }
    }

    /// `updateMessageReactions`：整份 `messageReactions` 列表替换（匿名回应 / 频道）。
    ///
    /// TDLib 只在「匿名回应列表变化」时下发它（`updateMessageReaction` 是给机器人的
    /// 逐条版本）：别人在别的客户端点了回应，普通客户端能收到的就是这一条。
    /// 列表整体替换，回应者名字 / 配色按当前 users 表补齐。
    pub(super) fn apply_message_reactions_update(&mut self, update: &Value) {
        let (Some(chat_id), Some(message_id)) = (
            crate::store::models::int_field(update, "chat_id"),
            crate::store::models::int_field(update, "message_id"),
        ) else {
            return;
        };
        let Some(reactions_value) = update.get("reactions").filter(|value| value.is_array()) else {
            return;
        };
        let reactions =
            crate::store::message::reactions_from_tdlib_json(Some(reactions_value), &self.users);
        for reaction in &reactions {
            if let Some(emoji_id) = reaction.custom_emoji_id {
                self.ensure_custom_emojis([emoji_id]);
            }
            for id in reaction.recent_senders.iter().copied() {
                if id > 0 && !self.users.contains_key(&id) {
                    self.request_user(id, "message_user");
                } else if id < 0 {
                    self.request_sender_chat(id);
                }
            }
        }
        // 评论线程里的消息住在讨论组：线程页与普通会话页都要更新。
        if self.selected_chat == Some(chat_id) {
            if let Some(message) = self.messages.iter_mut().find(|msg| msg.id == message_id) {
                // 这条 update 不带 `are_tags`：标签态保持原样，只换回应列表。
                message.reactions = reactions.clone();
                // 频道身份的回应者就在 chats 表里时，名字 / 头像立即补上。
                self.refresh_reaction_senders();
                return;
            }
        }
        if let Some(thread) = self.thread.as_mut() {
            if thread.discussion_chat_id == chat_id || thread.channel_id == chat_id {
                if let Some(message) = thread.comments.iter_mut().find(|msg| msg.id == message_id) {
                    message.reactions = reactions;
                }
            }
        }
        self.refresh_reaction_senders();
    }

    pub(crate) fn composer_emoji_text(
        &self,
        item: &crate::data::emoji::EmojiRef,
    ) -> Option<String> {
        match item {
            crate::data::emoji::EmojiRef::Unicode(emoji) => Some(emoji.clone()),
            crate::data::emoji::EmojiRef::Custom(id) => {
                self.custom_emoji_fallback(*id).map(str::to_owned)
            }
        }
    }

    pub(crate) fn note_composer_emoji_inserted(
        &mut self,
        item: &crate::data::emoji::EmojiRef,
        range: Range<usize>,
    ) {
        let crate::data::emoji::EmojiRef::Custom(id) = item else {
            return;
        };
        if *id <= 0 || range.start > range.end || range.end > self.draft.len() {
            return;
        }
        if !self.draft.is_char_boundary(range.start) || !self.draft.is_char_boundary(range.end) {
            return;
        }
        self.draft_emoji_entities
            .retain(|entity| entity.end <= range.start || entity.start >= range.end);
        self.draft_emoji_entities.push(DraftEmojiEntity {
            start: range.start,
            end: range.end,
            custom_emoji_id: *id,
        });
        self.draft_emoji_entities.sort_by_key(|entity| entity.start);
    }

    pub(crate) fn reconcile_composer_entities(&mut self, old: &str, new: &str) {
        reconcile_entities(&mut self.draft_emoji_entities, old, new);
        self.draft_formats.reconcile(old, new);
    }

    /// 草稿里的全部实体：custom emoji + 富文本格式（按 offset 排序后交给 TDLib）。
    pub(super) fn draft_entities_json(&self) -> Vec<Value> {
        let mut entities: Vec<Value> = self
            .draft_emoji_entities
            .iter()
            .filter(|entity| {
                entity.start <= entity.end
                    && entity.end <= self.draft.len()
                    && self.draft.is_char_boundary(entity.start)
                    && self.draft.is_char_boundary(entity.end)
            })
            .map(|entity| {
                // 形状必须和 `text_entities`（chat_actions）解析的一致：offset / length 在外层，
                // 类型对象在 `type` 里。textEntityTypeCustomEmoji 放顶层会取不到 `type`，
                // 自定义 emoji 实体被整条丢掉。
                json!({
                    "@type": "textEntity",
                    "offset": utf16_len(&self.draft[..entity.start]),
                    "length": utf16_len(&self.draft[entity.start..entity.end]),
                    "type": {
                        "@type": "textEntityTypeCustomEmoji",
                        "custom_emoji_id": entity.custom_emoji_id
                    }
                })
            })
            .collect();
        entities.extend(self.draft_formats.entities_json(&self.draft));
        entities.sort_by_key(|entity| entity.get("offset").and_then(Value::as_i64).unwrap_or(0));
        entities
    }

    /// 打开日期弹窗：草稿默认从「现在 + 10 分钟」起。
    pub(crate) fn open_date_picker(&mut self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        self.date_picker_draft =
            crate::ui::pages::message::date_time_dialog::DateTimeDraft::new(now);
        self.date_picker_open = true;
    }

    /// 日期弹窗确认：把选区标为 TDLib 日期实体（含 unix_time）。
    /// 空选区时在光标处插入本地化的日期文字再套实体。
    pub(crate) fn handle_date_picker_action(
        &mut self,
        action: crate::ui::pages::message::date_time_dialog::DateTimeAction,
    ) {
        use crate::ui::pages::message::date_time_dialog::DateTimeAction;
        let Some(range) = self.date_picker_range.take() else {
            return;
        };
        let (unix_time, has_time) = match action {
            DateTimeAction::Cancelled => return,
            DateTimeAction::Picked {
                unix_time,
                has_time,
            } => (unix_time, has_time),
        };
        let mut range = range;
        if range.is_empty() {
            // 正文与实体显示格式保持一致（绝对短日期 + 短时间），否则草稿写「今天」、
            // 对方看到的是「2026-12-09 01:07」，两边对不上。
            let text = crate::data::text::date_entity_text(
                unix_time,
                crate::data::text::DateFormatting::Absolute {
                    time: if has_time {
                        crate::data::text::DatePart::Short
                    } else {
                        crate::data::text::DatePart::None
                    },
                    date: crate::data::text::DatePart::Short,
                    day_of_week: false,
                },
                unix_time,
            );
            if text.is_empty() {
                return;
            }
            let start = range.start.min(self.draft.len());
            let before = self.draft.clone();
            self.draft.insert_str(start, &text);
            let after = self.draft.clone();
            self.reconcile_composer_entities(&before, &after);
            range = start..start + text.len();
        }
        if self
            .draft_formats
            .insert_date(&self.draft, range.clone(), unix_time as i32, has_time)
        {
            crate::ui::components::toast::success(crate::i18n::tr_own("已添加日期"));
        }
    }

    pub(super) fn clear_draft_entities(&mut self) {
        self.draft_emoji_entities.clear();
        self.draft_formats.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_entities_merge_formats_and_custom_emoji() {
        use crate::store::draft_format::FormatKind;
        let mut app = App::new_headless();
        app.draft = "a😀b".to_string();
        app.draft_emoji_entities.push(DraftEmojiEntity {
            start: 1,
            end: 5,
            custom_emoji_id: 42,
        });
        assert!(app.draft_formats.toggle(&app.draft, 0..5, FormatKind::Bold));
        let entities = app.draft_entities_json();
        assert_eq!(entities.len(), 2);
        assert_eq!(entities[0]["offset"], 0);
        assert_eq!(entities[0]["type"]["@type"], "textEntityTypeBold");
        // custom emoji 是嵌套形状：offset/length 在外层，type 里带 custom_emoji_id。
        assert_eq!(entities[1]["offset"], 1);
        assert_eq!(entities[1]["length"], 2);
        assert_eq!(entities[1]["type"]["@type"], "textEntityTypeCustomEmoji");
        assert_eq!(entities[1]["type"]["custom_emoji_id"], 42);
    }

    #[test]
    fn reconcile_moves_ranges_and_drops_overlaps() {
        let mut entities = vec![DraftEmojiEntity {
            start: 1,
            end: 5,
            custom_emoji_id: 7,
        }];
        reconcile_entities(&mut entities, "a😀b", "Xa😀b");
        assert_eq!(entities[0].start, 2);
        assert_eq!(entities[0].end, 6);
        reconcile_entities(&mut entities, "Xa😀b", "Xab");
        assert!(entities.is_empty());
    }

    #[test]
    fn draft_entity_offsets_are_utf16() {
        assert_eq!(utf16_len("😀"), 2);
        assert_eq!(utf16_len("a😀b"), 4);
    }

    #[test]
    fn optimistic_reactions_toggle_without_negative_counts() {
        let mut reactions = Vec::new();
        let emoji = crate::data::emoji::EmojiRef::Unicode("👍".into());
        optimistic_reaction(&mut reactions, &emoji, true);
        optimistic_reaction(&mut reactions, &emoji, true);
        assert_eq!(reactions[0].count, 1);
        optimistic_reaction(&mut reactions, &emoji, false);
        assert!(reactions.is_empty());
    }

    #[test]
    fn reaction_type_json_maps_constructors() {
        // tdjson 会把 int64 序列化成字符串，两种形态都要认。
        let custom = json!({ "@type": "reactionTypeCustomEmoji", "custom_emoji_id": "900003" });
        assert_eq!(
            reaction_from_type(&custom),
            Some(crate::data::emoji::EmojiRef::Custom(900003))
        );
        assert_eq!(
            reaction_from_type(
                &json!({ "@type": "reactionTypeCustomEmoji", "custom_emoji_id": 7 })
            ),
            Some(crate::data::emoji::EmojiRef::Custom(7))
        );
        let emoji = json!({ "@type": "reactionTypeEmoji", "emoji": "👍" });
        assert_eq!(
            reaction_from_type(&emoji),
            Some(crate::data::emoji::EmojiRef::Unicode("👍".into()))
        );
        assert_eq!(
            reaction_from_type(&json!({ "@type": "reactionTypeEmoji", "emoji": "" })),
            None
        );
        assert_eq!(
            reaction_from_type(&json!({ "@type": "reactionTypePaid" })),
            None
        );
    }

    /// 自定义表情集合 / 云搜索结果：id 在 `full_type` 里，且 regular 贴纸必须被跳过。
    #[test]
    fn custom_emoji_ids_read_full_type_and_skip_regular_stickers() {
        let update = json!({
            "stickers": [
                {
                    "@type": "sticker",
                    "full_type": {
                        "@type": "stickerFullTypeCustomEmoji",
                        "custom_emoji_id": "900003",
                        "needs_repainting": false
                    }
                },
                {
                    "@type": "sticker",
                    "full_type": { "@type": "stickerFullTypeRegular", "premium_animation": null }
                },
                {
                    "@type": "sticker",
                    "full_type": {
                        "@type": "stickerFullTypeCustomEmoji",
                        "custom_emoji_id": "900001",
                        "needs_repainting": false
                    }
                },
                {
                    "@type": "sticker",
                    "full_type": {
                        "@type": "stickerFullTypeCustomEmoji",
                        "custom_emoji_id": "900003",
                        "needs_repainting": false
                    }
                }
            ]
        });
        assert_eq!(custom_emoji_ids_from_update(&update), vec![900001, 900003]);
        assert!(custom_emoji_ids_from_update(&json!({ "stickers": [] })).is_empty());
    }
}
