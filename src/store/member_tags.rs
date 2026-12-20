//! 消息卡片右上角的成员标签。
//!
//! 数据来源：
//! - 超级群管理员 / 群主：`getChatAdministrators` 的 `custom_title`、`is_owner`；
//! - 超级群普通成员：消息自带的 `sender_tag`（发送时的成员标签）；
//! - 普通群：`getBasicGroupFullInfo.members` 里每位成员的 `tag` 与 `status`
//!   （普通群的消息 `sender_tag` 可能为空，TDLib 文档要求用当前成员信息）。
//!
//! 群组里别人发的用户消息显示管理员头衔 / 成员标签；匿名管理员消息把
//! `author_signature`（或通用「管理员」）放在同一个右上角位置。频道、私聊、
//! 自己发的消息都不显示。
//! 画法在 `ui::pages::message`，这里只负责解析与判定，方便单测。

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
                    crate::i18n::tr("ChatTagAdmin", "管理员")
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
/// 群组匿名管理员没有可查的用户 id，改用 `author_signature`；没有签名时只在
/// 发送者就是当前群本身的情况下退回通用「管理员」。
pub fn resolve_member_tag(
    kind: ChatKind,
    chat_id: i64,
    outgoing: bool,
    channel_post: bool,
    sender_chat: bool,
    sender_id: i64,
    sender_tag: &str,
    author_signature: Option<&str>,
    tags: Option<&ChatMemberTags>,
) -> Option<MemberTag> {
    if kind != ChatKind::Group || outgoing || channel_post {
        return None;
    }
    if sender_chat {
        let signature = author_signature.map(str::trim).unwrap_or_default();
        if !signature.is_empty() {
            return Some(MemberTag {
                text: signature.to_owned(),
                rank: MemberTagRank::Member,
            });
        }
        return (chat_id != 0 && sender_id == chat_id).then(|| MemberTag {
            text: crate::i18n::tr("ChannelAdmin", "管理员"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn admin_response(admins: Value) -> Value {
        json!({ "@type": "chatAdministrators", "administrators": admins })
    }

    #[test]
    fn admin_and_owner_use_custom_title_or_official_fallback() {
        let tags = ChatMemberTags::from_chat_administrators(&admin_response(json!([
            { "@type": "chatAdministrator", "user_id": 7, "custom_title": "", "is_owner": true },
            { "@type": "chatAdministrator", "user_id": 8, "custom_title": "", "is_owner": false },
            { "@type": "chatAdministrator", "user_id": 9, "custom_title": "夜班", "is_owner": false }
        ])));

        assert_eq!(
            tags.tag_for(7, "旧成员标签"),
            Some(MemberTag {
                text: crate::i18n::tr("ChatTagOwner", "群主"),
                rank: MemberTagRank::Owner,
            })
        );
        assert_eq!(
            tags.tag_for(8, ""),
            Some(MemberTag {
                text: crate::i18n::tr("ChatTagAdmin", "管理员"),
                rank: MemberTagRank::Admin,
            })
        );
        assert_eq!(
            tags.tag_for(9, ""),
            Some(MemberTag {
                text: "夜班".to_owned(),
                rank: MemberTagRank::Admin,
            })
        );
        assert_eq!(
            tags.tag_for(10, " 老成员 "),
            Some(MemberTag {
                text: "老成员".to_owned(),
                rank: MemberTagRank::Member,
            })
        );
    }

    #[test]
    fn basic_group_full_info_overrides_stale_sender_tag() {
        let tags = ChatMemberTags::from_basic_group_full(&json!({
            "@type": "basicGroupFullInfo",
            "members": [
                {
                    "@type": "chatMember",
                    "member_id": { "@type": "messageSenderUser", "user_id": 7 },
                    "tag": "创始",
                    "status": { "@type": "chatMemberStatusCreator", "is_anonymous": false, "is_member": true }
                },
                {
                    "@type": "chatMember",
                    "member_id": { "@type": "messageSenderUser", "user_id": 8 },
                    "tag": "老成员",
                    "status": { "@type": "chatMemberStatusMember", "member_until_date": 0 }
                },
                {
                    "@type": "chatMember",
                    "member_id": { "@type": "messageSenderUser", "user_id": 9 },
                    "tag": "",
                    "status": { "@type": "chatMemberStatusMember", "member_until_date": 0 }
                }
            ]
        }));

        assert_eq!(
            tags.tag_for(7, ""),
            Some(MemberTag {
                text: "创始".to_owned(),
                rank: MemberTagRank::Owner,
            })
        );
        assert_eq!(
            tags.tag_for(8, "旧标签"),
            Some(MemberTag {
                text: "老成员".to_owned(),
                rank: MemberTagRank::Member,
            })
        );
        assert_eq!(tags.tag_for(9, "旧标签"), None);
    }

    #[test]
    fn only_incoming_user_group_messages_get_a_tag() {
        let tags = ChatMemberTags::from_chat_administrators(&admin_response(json!([
            { "@type": "chatAdministrator", "user_id": 8, "custom_title": "", "is_owner": false }
        ])));

        for kind in [
            ChatKind::Private,
            ChatKind::Channel,
            ChatKind::Bot,
            ChatKind::Saved,
            ChatKind::Secret,
        ] {
            assert_eq!(
                resolve_member_tag(kind, 100, false, false, false, 8, "", None, Some(&tags)),
                None
            );
        }
        assert_eq!(
            resolve_member_tag(
                ChatKind::Group,
                100,
                true,
                false,
                false,
                8,
                "",
                None,
                Some(&tags)
            ),
            None,
            "自己发的消息不显示"
        );
        assert_eq!(
            resolve_member_tag(
                ChatKind::Group,
                100,
                false,
                false,
                true,
                -200,
                "",
                None,
                Some(&tags)
            ),
            None,
            "其他频道 / 群身份发送不显示"
        );
        assert_eq!(
            resolve_member_tag(
                ChatKind::Group,
                100,
                false,
                true,
                false,
                8,
                "",
                None,
                Some(&tags)
            ),
            None,
            "频道贴文不显示"
        );
        assert_eq!(
            resolve_member_tag(
                ChatKind::Group,
                100,
                false,
                false,
                true,
                100,
                "",
                None,
                Some(&tags)
            ),
            Some(MemberTag {
                text: crate::i18n::tr("ChannelAdmin", "管理员"),
                rank: MemberTagRank::Member,
            }),
            "匿名管理员没有签名时显示通用管理员头衔"
        );
        assert_eq!(
            resolve_member_tag(
                ChatKind::Group,
                100,
                false,
                false,
                true,
                100,
                "",
                Some(" 值班管理 "),
                Some(&tags)
            ),
            Some(MemberTag {
                text: "值班管理".to_owned(),
                rank: MemberTagRank::Member,
            }),
            "匿名管理员签名显示在右上角头衔"
        );
        assert!(resolve_member_tag(
            ChatKind::Group,
            100,
            false,
            false,
            false,
            8,
            "",
            None,
            Some(&tags)
        )
        .is_some());
        assert!(resolve_member_tag(
            ChatKind::Group,
            100,
            false,
            false,
            false,
            10,
            "成员标签",
            None,
            None
        )
        .is_some());
        assert_eq!(
            resolve_member_tag(
                ChatKind::Group,
                100,
                false,
                false,
                false,
                10,
                "   ",
                None,
                None
            ),
            None
        );
    }

    #[test]
    fn cache_only_requests_each_chat_once() {
        let mut cache = MemberTagCache::default();
        assert!(cache.request_once(100));
        assert!(!cache.request_once(100));
        cache.insert(100, ChatMemberTags::default());
        assert!(cache.get(100).is_some());
        cache.clear();
        assert!(cache.get(100).is_none());
        assert!(cache.request_once(100));
    }
}
