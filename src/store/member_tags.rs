//! 消息卡片右上角的成员标签。
//!
//! 数据来源：
//! - 超级群管理员 / 群主：`getChatAdministrators` 的 `custom_title`、`is_owner`；
//! - 超级群普通成员：消息自带的 `sender_tag`（发送时的成员标签）；
//! - 普通群：`getBasicGroupFullInfo.members` 里每位成员的 `tag` 与 `status`
//!   （普通群的消息 `sender_tag` 可能为空，TDLib 文档要求用当前成员信息）。
//!
//! 群组里别人发的用户消息显示管理员头衔 / 成员标签；匿名管理员消息只有在
//! 发送者就是本群本身时给通用「管理员」。作者署名（`author_signature`）画在
//! 右下角时间行，不进这个槽。频道、私聊、自己发的消息都不显示。
//! 画法在 `ui::pages::message`，这里只负责解析与判定。

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::models::ChatKind;

/// 标签颜色档位。普通成员没有胶囊底色，只用灰色文字。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MemberTagRank {
    #[default]
    Member,
    Admin,
    Owner,
}

/// 一条消息最终要显示的成员标签。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberTag {
    pub text: String,
    pub rank: MemberTagRank,
}

/// 某个群的管理员 / 普通群成员当前标签。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatMemberTags {
    admins: HashMap<i64, AdminTag>,
    /// 普通群的全量成员（超级群不走这里，普通成员直接读消息的 `sender_tag`）。
    members: HashMap<i64, String>,
    /// 超级群普通成员：消息 `sender_tag` 按用户缓存，供成员列表投影。
    observed: HashMap<i64, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct AdminTag {
    custom_title: String,
    is_owner: bool,
}

impl ChatMemberTags {
    /// `chatAdministrators` 回包 → 管理员 / 群主标签。
    pub fn from_chat_administrators(update: &Value) -> Self {
        let mut tags = Self::default();
        for admin in update
            .get("administrators")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if admin.get("@type").and_then(Value::as_str) != Some("chatAdministrator") {
                continue;
            }
            let Some(user_id) = int_field(admin, "user_id").filter(|id| *id > 0) else {
                continue;
            };
            tags.admins.insert(
                user_id,
                AdminTag {
                    custom_title: admin
                        .get("custom_title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_owned(),
                    is_owner: admin
                        .get("is_owner")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                },
            );
        }
        tags
    }

    /// `basicGroupFullInfo` 回包 → 管理员 / 群主 + 全量普通成员标签。
    pub fn from_basic_group_full(update: &Value) -> Self {
        let mut tags = Self::default();
        for member in update
            .get("members")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if member.get("@type").and_then(Value::as_str) != Some("chatMember") {
                continue;
            }
            let Some(member_id) = member.get("member_id") else {
                continue;
            };
            if member_id.get("@type").and_then(Value::as_str) != Some("messageSenderUser") {
                continue;
            }
            let Some(user_id) = int_field(member_id, "user_id").filter(|id| *id > 0) else {
                continue;
            };
            let tag = member
                .get("tag")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_owned();
            match member
                .pointer("/status/@type")
                .and_then(Value::as_str)
                .unwrap_or_default()
            {
                "chatMemberStatusCreator" => {
                    tags.admins.insert(
                        user_id,
                        AdminTag {
                            custom_title: tag,
                            is_owner: true,
                        },
                    );
                }
                "chatMemberStatusAdministrator" => {
                    tags.admins.insert(
                        user_id,
                        AdminTag {
                            custom_title: tag,
                            is_owner: false,
                        },
                    );
                }
                _ => {
                    // 成员存在但标签为空也必须记下来：不能再回退到消息里可能过期的 sender_tag。
                    tags.members.insert(user_id, tag);
                }
            }
        }
        tags
    }

    /// 取某位发送者的标签；普通群成员无标签时返回 `None`，不回退消息自带的 `sender_tag`。
    /// 记录超级群消息里观察到的普通成员标签；空标签也要记下来，避免旧值残留。
    pub fn observe_sender_tag(&mut self, user_id: i64, sender_tag: &str) {
        if user_id <= 0 || self.admins.contains_key(&user_id) {
            return;
        }
        self.observed.insert(user_id, sender_tag.trim().to_owned());
    }

    pub fn observe_admin_tag(&mut self, user_id: i64, custom_title: &str, is_owner: bool) {
        if user_id <= 0 {
            return;
        }
        self.admins.insert(
            user_id,
            AdminTag {
                custom_title: custom_title.trim().to_owned(),
                is_owner,
            },
        );
    }

    /// 成员列表用：不依赖消息，直接按用户取当前标签。
    pub fn tag_for_member(&self, user_id: i64) -> Option<MemberTag> {
        self.tag_for(
            user_id,
            self.observed
                .get(&user_id)
                .map(String::as_str)
                .unwrap_or_default(),
        )
    }

    pub fn tag_for(&self, user_id: i64, sender_tag: &str) -> Option<MemberTag> {
        if let Some(admin) = self.admins.get(&user_id) {
            let rank = if admin.is_owner {
                MemberTagRank::Owner
            } else {
                MemberTagRank::Admin
            };
            let text = if admin.custom_title.is_empty() {
                if admin.is_owner {
                    crate::i18n::tr("ChatTagOwner", "群主")
                } else {
                    crate::i18n::tr("ChatTagAdmin", "ChannelAdministrators")
                }
            } else {
                admin.custom_title.clone()
            };
            return Some(MemberTag { text, rank });
        }
        if let Some(tag) = self.members.get(&user_id) {
            return (!tag.is_empty()).then(|| MemberTag {
                text: tag.clone(),
                rank: MemberTagRank::Member,
            });
        }
        let tag = sender_tag.trim();
        (!tag.is_empty()).then(|| MemberTag {
            text: tag.to_owned(),
            rank: MemberTagRank::Member,
        })
    }
}

/// 当前会话 + 管理员缓存 → 消息右上角标签。
///
/// 拿到管理员回包之前，超级群普通成员的 `sender_tag` 仍然可以立即显示；
/// 管理员身份要等 `getChatAdministrators` 回来后才从成员标签升级为彩色胶囊。
/// 群组匿名管理员没有可查的用户 id：发送者就是当前群本身时给通用「管理员」。
/// 作者署名（`author_signature`）不进标签槽，统一画在右下角时间行（见
/// `ui::pages::message` 的 `footer_signature`）。
pub fn resolve_member_tag(
    kind: ChatKind,
    chat_id: i64,
    outgoing: bool,
    channel_post: bool,
    sender_chat: bool,
    sender_id: i64,
    sender_tag: &str,
    tags: Option<&ChatMemberTags>,
) -> Option<MemberTag> {
    if kind != ChatKind::Group || outgoing || channel_post {
        return None;
    }
    if sender_chat {
        return (chat_id != 0 && sender_id == chat_id).then(|| MemberTag {
            text: crate::i18n::tr("ChannelAdmin", "ChannelAdministrators"),
            rank: MemberTagRank::Member,
        });
    }
    if sender_id <= 0 {
        return None;
    }
    if let Some(tags) = tags {
        return tags.tag_for(sender_id, sender_tag);
    }
    let tag = sender_tag.trim();
    (!tag.is_empty()).then(|| MemberTag {
        text: tag.to_owned(),
        rank: MemberTagRank::Member,
    })
}

/// 账户级的群成员标签缓存：一个会话只拉一次管理员 / 普通群成员信息。
#[derive(Default)]
pub struct MemberTagCache {
    chats: HashMap<i64, ChatMemberTags>,
    requested: HashSet<i64>,
}

impl MemberTagCache {
    /// 本会话尚未请求过时返回 true，并发起一次请求。失败后不自动重试，避免每帧刷接口。
    pub fn request_once(&mut self, chat_id: i64) -> bool {
        self.requested.insert(chat_id)
    }

    pub fn insert(&mut self, chat_id: i64, tags: ChatMemberTags) {
        self.chats.insert(chat_id, tags);
    }

    pub fn get(&self, chat_id: i64) -> Option<&ChatMemberTags> {
        self.chats.get(&chat_id)
    }

    pub fn get_mut(&mut self, chat_id: i64) -> Option<&mut ChatMemberTags> {
        self.chats.get_mut(&chat_id)
    }

    pub fn clear(&mut self) {
        self.chats.clear();
        self.requested.clear();
    }
}

fn int_field(value: &Value, key: &str) -> Option<i64> {
    let value = value.get(key)?;
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}
