//! 群 / 频道的成员身份与「加入 / 静音」底栏判断。
//!
//! 本模块只做纯数据 + 纯判断，不碰 egui、不发 TDLib 请求：UI 层
//! `ui::pages::message::membership_bar` 负责画，App 负责发请求。
//!
//! 为什么不把成员状态塞进 `ChatItem`：`chat` 对象里没有 `status`（成员身份在
//! `supergroup` / `basicGroup` 对象上），而 `ChatItem` 有 50 处结构体字面量；
//! 这里单独用 id → 信息的缓存

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::models::{ChatItem, ChatKind, VerificationStatus};

/// 当前用户在某群 / 频道的成员身份（TDLib `ChatMemberStatus` 的投影）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MemberStatus {
    /// 还没拉到 supergroup / basicGroup 对象。
    #[default]
    Unknown,
    Creator {
        is_member: bool,
    },
    Administrator {
        /// rights.can_post_messages：只有拿到这个权限才能在频道里发言。
        can_post_messages: bool,
        /// rights.can_promote_members：能不能添加管理员（机器人加频道 / 管理群的前提）。
        can_promote_members: bool,
        /// rights.can_invite_users：能不能邀请成员（机器人以成员身份进群的前提）。
        can_invite_users: bool,
    },
    Member,
    Restricted {
        is_member: bool,
        can_send_basic_messages: bool,
        /// 限制解除时间（Unix 秒；0 = 永久）。
        until: i64,
    },
    Left,
    Banned,
}

impl MemberStatus {
    /// 是否算「已在群里」：
    /// 成员 / 管理员 / 创建者（is_member）/ 受限但 is_member。
    pub fn is_member(self) -> bool {
        match self {
            MemberStatus::Member | MemberStatus::Administrator { .. } => true,
            MemberStatus::Creator { is_member } => is_member,
            MemberStatus::Restricted { is_member, .. } => is_member,
            _ => false,
        }
    }

    pub fn is_admin(self) -> bool {
        matches!(
            self,
            MemberStatus::Creator { .. } | MemberStatus::Administrator { .. }
        )
    }

    pub fn is_banned(self) -> bool {
        matches!(self, MemberStatus::Banned)
    }

    /// 受限成员的发送权限（非受限返回 `None`）。
    pub fn restricted_send_allowed(self) -> Option<bool> {
        match self {
            MemberStatus::Restricted {
                can_send_basic_messages,
                ..
            } => Some(can_send_basic_messages),
            _ => None,
        }
    }
}

/// 超级群 / 频道的成员与结构信息（`supergroup` + `supergroupFullInfo` 的投影）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SupergroupInfo {
    pub status: MemberStatus,
    pub member_count: i32,
    pub is_channel: bool,
    /// `supergroup.show_message_sender`：频道是否显示发送者（署名）。
    ///
    /// 在频道贴文上直接读这个字段：
    /// 未开启署名的频道，消息行不画发送者头像。
    pub show_message_sender: bool,
    pub is_broadcast_group: bool,
    pub is_forum: bool,
    /// `supergroup.has_forum_tabs`：论坛话题用对话页标签栏展示（tag 布局）。
    pub has_forum_tabs: bool,
    /// `supergroup.has_forum_sidebar`：论坛话题用对话页右侧侧边栏展示（sidebar 布局，TDLib 1.8.70+）。
    pub has_forum_sidebar: bool,
    pub is_direct_messages_group: bool,
    pub is_administered_direct_messages_group: bool,
    /// `supergroup.verification_status`：蓝 V / 诈骗 / 虚假 / 机构认证自定义 emoji。
    /// 会话列表名称后的认证标识由它回填到 [ChatItem]。
    pub verification: VerificationStatus,
    pub join_by_request: bool,
    pub join_to_send_messages: bool,
    pub has_linked_chat: bool,
    pub has_direct_messages_group: bool,
    /// 有公开用户名（`usernames` 里至少一个 active）：是否「公开可加入」。
    pub is_public: bool,
    /// `supergroupFullInfo.linked_chat_id`（讨论组；0 = 没有）。
    pub linked_chat_id: i64,
    /// `supergroupFullInfo.direct_messages_chat_id`（频道私聊；0 = 没有）。
    pub direct_messages_chat_id: i64,
    /// `supergroupFullInfo.can_send_gift`（底栏侧边「送礼物」按钮的显示条件）。
    pub can_send_gift: bool,
    /// `supergroupFullInfo` 是否已经拉到（决定侧边按钮要不要等）。
    pub full_loaded: bool,
    /// 当前用户是受限成员时，成员对象上自带的 `permissions`（比 `chat.permissions` 精确）。
    ///
    /// 只在 `status` 为 `Restricted` 时有意义；其余状态为 `None`，判定回落 `chat.permissions`。
    pub restricted_permissions: Option<crate::store::permissions::ChatPermissions>,
}

/// 普通群（`basicGroup`）的成员信息。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BasicGroupInfo {
    pub status: MemberStatus,
    pub member_count: i32,
    pub upgraded_to_supergroup_id: i64,
    /// 受限成员的 `permissions`（同 [SupergroupInfo::restricted_permissions]）。
    pub restricted_permissions: Option<crate::store::permissions::ChatPermissions>,
}

/// 底栏两旁的圆形快捷按钮（子集）。
///
/// 目前只留「发送私信」：礼物流程本客户端未接入
/// 「查看讨论」按产品要求先不放在底栏（`linked_chat_id` 仍缓存在这里，等定好入口再用）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SideButtons {
    /// 频道私聊（`has_direct_messages_group` + 已有私聊会话 id）。
    pub direct: bool,
}

impl SideButtons {
    pub fn is_empty(self) -> bool {
        !self.direct
    }
}

/// 底栏中间那颗胶囊的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarKind {
    /// 未加入、可以加入：`joinChat` 按钮。
    Join {
        /// 频道 → JOIN，群组 → JOIN GROUP。
        channel: bool,
        /// `join_by_request`：按钮文案换成 REQUEST TO JOIN。
        by_request: bool,
    },
    /// 正在加入（请求已发出，等回包）。
    Joining,
    /// 加入申请已发出（`join_by_request` 的聊天回 `INVITE_REQUEST_SENT`）。
    RequestSent,
    /// 只读频道 / 广播群：静音 / 取消静音。
    Mute { muted: bool },
    /// 成员但发不了消息（被限制发言 / 全局禁言）。
    Restricted {
        /// 个人限制的解除时间（Unix 秒；0 = 永久）。`personal == false` 时无意义。
        until: i64,
        /// true = 管理员限制了「我」发言；false = 全局不允许发送。
        personal: bool,
    },
    /// 被封禁：不可加入。
    Banned {
        /// true = 普通群；false = 超级群 / 频道。
        basic_group: bool,
    },
    /// 私聊对方账号已注销。
    DeletedAccount,
    /// 私聊 / 机器人已被自己屏蔽。
    Blocked { bot: bool },
}

/// 底栏完整状态：中间胶囊 + 两侧快捷按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BarState {
    pub kind: BarKind,
    pub sides: SideButtons,
}

/// 群 / 频道的成员缓存 + `joinChat` 的在途状态。
#[derive(Debug, Default)]
pub struct MembershipStore {
    supergroups: HashMap<i64, SupergroupInfo>,
    basic_groups: HashMap<i64, BasicGroupInfo>,
    /// chat id → chat.permissions.can_send_basic_messages（canSend 的最后一道判断）。
    chat_can_send: HashMap<i64, bool>,
    /// chat id → chat.permissions.can_invite_users（普通成员能否邀请机器人进群）。
    chat_can_invite_users: HashMap<i64, bool>,
    /// 已发出 `joinChat` 的会话（等回包 / 超时）。
    joining: Option<i64>,
    joining_at: f64,
    /// 加入申请已发出（按 chat id）。
    request_sent: HashSet<i64>,
}

impl MembershipStore {
    pub fn supergroup(&self, id: i64) -> Option<&SupergroupInfo> {
        self.supergroups.get(&id)
    }

    /// 这个频道 / 群组是否有真正的评论区（关联讨论组）。
    ///
    /// 消息上的 `interaction_info.reply_info` 不能单独当评论区的依据：TDLib 的
    /// `messageReplyInfo` 不带 `messageReplies.comments` 标记，只开了频道私信的
    /// 帖子同样有 reply_info（见 TDLib `MessageReplyInfo.cpp`
    /// `get_message_reply_info_object`）。频道自己有关联讨论组、讨论组反向指回
    /// 频道时 `has_linked_chat` 都为 true。`None` = 还没拿到 supergroup 信息。
    pub fn has_comments(&self, supergroup_id: i64) -> Option<bool> {
        self.supergroup(supergroup_id)
            .map(|info| info.has_linked_chat)
    }

    pub fn basic_group(&self, id: i64) -> Option<&BasicGroupInfo> {
        self.basic_groups.get(&id)
    }

    pub fn is_joining(&self, chat_id: i64) -> bool {
        self.joining == Some(chat_id)
    }

    pub fn request_sent(&self, chat_id: i64) -> bool {
        self.request_sent.contains(&chat_id)
    }

    /// `joinChat` 已发出：进入「正在加入」。
    pub fn note_join_started(&mut self, chat_id: i64, now: f64) {
        self.joining = Some(chat_id);
        self.joining_at = now;
    }

    /// `joinChat` 成功（或失败后收敛）：退出「正在加入」。
    pub fn note_join_finished(&mut self) {
        self.joining = None;
        self.joining_at = 0.0;
    }

    /// 加入申请已发出（`join_by_request`）。
    pub fn note_join_request_sent(&mut self, chat_id: i64) {
        self.request_sent.insert(chat_id);
        self.joining = None;
        self.joining_at = 0.0;
    }

    /// 回包丢失时的兜底：超过 8 秒不再显示「正在加入」（也只在请求期间转圈）。
    pub fn tick(&mut self, now: f64) {
        if self.joining.is_some() && now - self.joining_at > 8.0 {
            self.joining = None;
            self.joining_at = 0.0;
        }
    }

    /// `getChat` / `updateNewChat` / `updateChatPermissions` 里的发送权限。
    pub fn set_chat_can_send(&mut self, chat_id: i64, can_send: bool) {
        self.chat_can_send.insert(chat_id, can_send);
    }

    pub fn chat_can_send(&self, chat_id: i64) -> Option<bool> {
        self.chat_can_send.get(&chat_id).copied()
    }

    /// getChat / updateChatPermissions 里的邀请权限（非管理员成员邀请机器人进群用）。
    pub fn set_chat_can_invite_users(&mut self, chat_id: i64, can_invite: bool) {
        self.chat_can_invite_users.insert(chat_id, can_invite);
    }

    pub fn chat_can_invite_users(&self, chat_id: i64) -> Option<bool> {
        self.chat_can_invite_users.get(&chat_id).copied()
    }

    /// 受限成员自己的 `permissions`（群 / 频道对象上的 `status.permissions`）。
    ///
    /// 非受限成员返回 `None`：调用方回落到 `chat.permissions`（普通成员的默认权限）。
    pub fn restricted_permissions(
        &self,
        chat: &ChatItem,
    ) -> Option<crate::store::permissions::ChatPermissions> {
        if let Some(id) = chat.supergroup_id {
            return self.supergroups.get(&id)?.restricted_permissions;
        }
        if let Some(id) = chat.basic_group_id {
            return self.basic_groups.get(&id)?.restricted_permissions;
        }
        None
    }

    /// 当前会话消息行是否显示发送者头像。
    ///
    /// 频道贴文只认 `supergroup.show_message_sender`；未开启署名的频道不画头像。
    /// 超级群信息还没拉到时不改变现有布局，避免打开频道时头像闪一下又消失。
    pub fn shows_sender_avatar(&self, item: &ChatItem) -> bool {
        let Some(info) = item.supergroup_id.and_then(|id| self.supergroups.get(&id)) else {
            return true;
        };
        !info.is_channel || info.show_message_sender
    }

    /// 进 `supergroup` 对象（`getSupergroup` 回复 / `updateSupergroup`）。
    pub fn apply_supergroup(&mut self, value: &Value) {
        let Some(id) = super::models::int_field(value, "id") else {
            return;
        };
        let entry = self.supergroups.entry(id).or_default();
        entry.status = status_from_json(value.get("status"));
        entry.member_count = super::models::int_field(value, "member_count")
            .unwrap_or(0)
            .clamp(0, i32::MAX as i64) as i32;
        entry.is_channel = bool_at(value, "is_channel");
        entry.show_message_sender = bool_at(value, "show_message_sender");
        entry.is_broadcast_group = bool_at(value, "is_broadcast_group");
        entry.is_forum = bool_at(value, "is_forum");
        entry.has_forum_tabs = bool_at(value, "has_forum_tabs");
        entry.has_forum_sidebar = bool_at(value, "has_forum_sidebar");
        entry.is_direct_messages_group = bool_at(value, "is_direct_messages_group");
        entry.verification =
            VerificationStatus::from_json(value.get("verification_status")).unwrap_or_default();
        entry.is_administered_direct_messages_group =
            bool_at(value, "is_administered_direct_messages_group");
        entry.join_by_request = bool_at(value, "join_by_request");
        entry.join_to_send_messages = bool_at(value, "join_to_send_messages");
        entry.has_linked_chat = bool_at(value, "has_linked_chat");
        entry.has_direct_messages_group = bool_at(value, "has_direct_messages_group");
        entry.is_public = super::models::supergroup_has_active_username(value);
        entry.restricted_permissions = matches!(entry.status, MemberStatus::Restricted { .. })
            .then(|| {
                crate::store::permissions::ChatPermissions::from_json(
                    value.pointer("/status/permissions"),
                )
            });
    }

    /// 进 `supergroupFullInfo`（`getSupergroupFullInfo` 回复 / `updateSupergroupFullInfo`）。
    pub fn apply_supergroup_full(&mut self, supergroup_id: i64, value: &Value) {
        let entry = self.supergroups.entry(supergroup_id).or_default();
        entry.full_loaded = true;
        entry.linked_chat_id = super::models::int_field(value, "linked_chat_id").unwrap_or(0);
        entry.direct_messages_chat_id =
            super::models::int_field(value, "direct_messages_chat_id").unwrap_or(0);
        entry.can_send_gift = bool_at(value, "can_send_gift");
        // full info 里带的 id 是权威值：supergroup 上的 has_* 还没推到时也能显示侧键。
        if entry.linked_chat_id != 0 {
            entry.has_linked_chat = true;
        }
        if entry.direct_messages_chat_id != 0 {
            entry.has_direct_messages_group = true;
        }
    }

    /// 进 `basicGroup` 对象（`getBasicGroup` 回复 / `updateBasicGroup`）。
    pub fn apply_basic_group(&mut self, value: &Value) {
        let Some(id) = super::models::int_field(value, "id") else {
            return;
        };
        let entry = self.basic_groups.entry(id).or_default();
        entry.status = status_from_json(value.get("status"));
        entry.member_count = super::models::int_field(value, "member_count")
            .unwrap_or(0)
            .clamp(0, i32::MAX as i64) as i32;
        entry.upgraded_to_supergroup_id =
            super::models::int_field(value, "upgraded_to_supergroup_id").unwrap_or(0);
        entry.restricted_permissions = matches!(entry.status, MemberStatus::Restricted { .. })
            .then(|| {
                crate::store::permissions::ChatPermissions::from_json(
                    value.pointer("/status/permissions"),
                )
            });
    }

    /// 当前会话的成员身份（私聊 / 秘密聊天 / 收藏返回 `None`）。
    pub fn status_for(&self, item: &ChatItem) -> Option<MemberStatus> {
        if let Some(id) = item.supergroup_id {
            return self.supergroups.get(&id).map(|info| info.status);
        }
        if let Some(id) = item.basic_group_id {
            return self.basic_groups.get(&id).map(|info| info.status);
        }
        None
    }

    /// 当前会话底栏状态；`None` = 正常显示输入框。
    ///
    /// 先判「不在群里」（加入 / 申请 / 封禁）
    /// 再判只读（静音），最后判受限发言。
    pub fn bar_state(&self, item: &ChatItem) -> Option<BarState> {
        match item.kind {
            // 主屏蔽列表优先于已注销账号，
            // 两者都顶掉输入框；普通私聊仍然显示输入框。
            ChatKind::Private => {
                if item.blocked {
                    return Some(BarState {
                        kind: BarKind::Blocked { bot: false },
                        sides: SideButtons::default(),
                    });
                }
                if item.deleted {
                    return Some(BarState {
                        kind: BarKind::DeletedAccount,
                        sides: SideButtons::default(),
                    });
                }
                return None;
            }
            ChatKind::Bot => {
                if item.blocked {
                    return Some(BarState {
                        kind: BarKind::Blocked { bot: true },
                        sides: SideButtons::default(),
                    });
                }
                return None;
            }
            ChatKind::Secret | ChatKind::Saved => return None,
            ChatKind::Group | ChatKind::Channel => {}
        }

        if let Some(supergroup_id) = item.supergroup_id {
            let info = self.supergroups.get(&supergroup_id)?;
            let status = info.status;
            let channel = info.is_channel;
            let muted = item.muted;

            let not_in_chat = !status.is_member()
                && !matches!(status, MemberStatus::Unknown)
                && !info.is_direct_messages_group;
            if not_in_chat {
                if status.is_banned() {
                    return Some(BarState {
                        kind: BarKind::Banned { basic_group: false },
                        sides: SideButtons::default(),
                    });
                }
                if info.join_by_request {
                    if self.request_sent.contains(&item.id) {
                        return Some(BarState {
                            kind: BarKind::RequestSent,
                            sides: SideButtons::default(),
                        });
                    }
                    if self.joining == Some(item.id) {
                        return Some(BarState {
                            kind: BarKind::Joining,
                            sides: SideButtons::default(),
                        });
                    }
                    return Some(BarState {
                        kind: BarKind::Join {
                            channel,
                            by_request: true,
                        },
                        sides: SideButtons::default(),
                    });
                }
                if self.joining == Some(item.id) {
                    return Some(BarState {
                        kind: BarKind::Joining,
                        sides: SideButtons::default(),
                    });
                }
                // 普通加入：只在「纯加入」这一档给私聊 / 礼物侧键。
                return Some(BarState {
                    kind: BarKind::Join {
                        channel,
                        by_request: false,
                    },
                    sides: self.join_side_buttons(info),
                });
            }

            let administrator = status.is_admin();
            let read_only = if channel {
                // 频道：只有创建者 / 有 can_post_messages 权限的管理员能发。
                !status.is_admin_with_post()
            } else {
                info.is_broadcast_group && !administrator
            };
            if read_only {
                return Some(BarState {
                    kind: BarKind::Mute { muted },
                    sides: self.read_only_side_buttons(info),
                });
            }

            // 成员但发不了消息：受限（带解除时间）或全局禁言。
            // 注意：`chat.permissions` 只是「非管理员的默认权限」，管理员 / 创建者绕过它
            // （频道里 can_send_basic_messages 恒为 false，管理员照样能发）。
            // 同样用 `!administrator` 守住这一段，否则管理员会被误判成「被限制发言」。
            if !administrator {
                let can_send_chat = self.chat_can_send.get(&item.id).copied().unwrap_or(true);
                if !can_send_chat {
                    return Some(BarState {
                        kind: self.restricted_kind(status),
                        sides: SideButtons::default(),
                    });
                }
                if let Some(false) = status.restricted_send_allowed() {
                    return Some(BarState {
                        kind: self.restricted_kind(status),
                        sides: SideButtons::default(),
                    });
                }
            }
            return None;
        }

        if item.basic_group_id.is_some() {
            let status = self.status_for(item)?;
            if matches!(status, MemberStatus::Creator { is_member: false }) {
                return Some(BarState {
                    kind: BarKind::Join {
                        channel: false,
                        by_request: false,
                    },
                    sides: SideButtons::default(),
                });
            }
            // Left / Banned 都是「删除群组」。
            if matches!(status, MemberStatus::Left | MemberStatus::Banned) {
                return Some(BarState {
                    kind: BarKind::Banned { basic_group: true },
                    sides: SideButtons::default(),
                });
            }
            let can_send_chat = self.chat_can_send.get(&item.id).copied().unwrap_or(true);
            if !can_send_chat && !status.is_admin() {
                return Some(BarState {
                    kind: BarKind::Restricted {
                        until: 0,
                        personal: false,
                    },
                    sides: SideButtons::default(),
                });
            }
            return None;
        }

        None
    }

    /// 纯加入状态的两侧按钮（本客户端支持的那部分）。
    ///
    /// 条件要求 `info.is_channel`：讨论组（普通超级群）的 full info 里
    /// `linked_chat_id` 是反向指回频道的，只看 id 会让讨论组里也冒出按钮。
    fn join_side_buttons(&self, info: &SupergroupInfo) -> SideButtons {
        SideButtons {
            direct: info.is_channel
                && info.has_direct_messages_group
                && info.direct_messages_chat_id != 0,
        }
    }

    /// 只读频道 / 广播群的两侧按钮：频道私聊。
    fn read_only_side_buttons(&self, info: &SupergroupInfo) -> SideButtons {
        SideButtons {
            direct: info.is_channel
                && info.has_direct_messages_group
                && info.direct_messages_chat_id != 0,
        }
    }

    /// 被限制发言的说明：个人限制带解除时间，全局禁言只说「不允许发送」。
    fn restricted_kind(&self, status: MemberStatus) -> BarKind {
        match status {
            MemberStatus::Restricted { until, .. } => BarKind::Restricted {
                until,
                personal: true,
            },
            _ => BarKind::Restricted {
                until: 0,
                personal: false,
            },
        }
    }
}

impl MemberStatus {
    /// 创建者，或 `can_post_messages` 的管理员。
    fn is_admin_with_post(self) -> bool {
        match self {
            MemberStatus::Creator { .. } => true,
            MemberStatus::Administrator {
                can_post_messages, ..
            } => can_post_messages,
            _ => false,
        }
    }
}

fn bool_at(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// `chatMemberStatus*` 对象 → `MemberStatus`。
fn status_from_json(value: Option<&Value>) -> MemberStatus {
    let Some(value) = value else {
        return MemberStatus::Unknown;
    };
    match value
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "chatMemberStatusCreator" => MemberStatus::Creator {
            is_member: bool_at(value, "is_member"),
        },
        "chatMemberStatusAdministrator" => MemberStatus::Administrator {
            can_post_messages: value
                .pointer("/rights/can_post_messages")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            can_promote_members: value
                .pointer("/rights/can_promote_members")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            can_invite_users: value
                .pointer("/rights/can_invite_users")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        "chatMemberStatusMember" => MemberStatus::Member,
        "chatMemberStatusRestricted" => MemberStatus::Restricted {
            is_member: bool_at(value, "is_member"),
            can_send_basic_messages: value
                .pointer("/permissions/can_send_basic_messages")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            until: super::models::int_field(value, "restricted_until_date").unwrap_or(0),
        },
        "chatMemberStatusLeft" => MemberStatus::Left,
        "chatMemberStatusBanned" => MemberStatus::Banned,
        _ => MemberStatus::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(kind: ChatKind, supergroup_id: Option<i64>) -> ChatItem {
        ChatItem {
            id: 7,
            kind,
            supergroup_id,
            ..ChatItem::default()
        }
    }

    fn supergroup(status: Value, extra: Value) -> Value {
        let mut value = json!({
            "id": 3,
            "status": status,
            "is_channel": true,
            "member_count": 1200,
        });
        if let (Value::Object(base), Value::Object(more)) = (&mut value, extra) {
            for (key, value) in more {
                base.insert(key, value);
            }
        }
        value
    }

    fn store_with_supergroup(status: Value, extra: Value) -> MembershipStore {
        let mut store = MembershipStore::default();
        store.apply_supergroup(&supergroup(status, extra));
        store
    }

    #[test]
    fn channel_avatar_follows_show_message_sender() {
        // 未开启署名（show_message_sender=false）：频道贴文不画头像。
        let unsigned = store_with_supergroup(
            json!({ "@type": "chatMemberStatusMember" }),
            json!({ "show_message_sender": false }),
        );
        assert!(!unsigned.shows_sender_avatar(&item(ChatKind::Channel, Some(3))));
        assert!(!unsigned.supergroup(3).unwrap().show_message_sender);

        // 开启署名：恢复头像。
        let signed = store_with_supergroup(
            json!({ "@type": "chatMemberStatusMember" }),
            json!({ "show_message_sender": true }),
        );
        assert!(signed.shows_sender_avatar(&item(ChatKind::Channel, Some(3))));

        // 普通超级群不看这个字段，成员头像照常显示。
        let group = store_with_supergroup(
            json!({ "@type": "chatMemberStatusMember" }),
            json!({ "is_channel": false, "show_message_sender": false }),
        );
        assert!(group.shows_sender_avatar(&item(ChatKind::Group, Some(3))));

        // supergroup 还没拉到时保持现有布局（不在打开频道时让头像闪一下）。
        assert!(MembershipStore::default().shows_sender_avatar(&item(ChatKind::Channel, Some(3))));
    }

    #[test]
    fn member_status_parsing() {
        assert_eq!(
            status_from_json(Some(&json!({ "@type": "chatMemberStatusLeft" }))),
            MemberStatus::Left
        );
        assert_eq!(
            status_from_json(Some(&json!({
                "@type": "chatMemberStatusRestricted",
                "is_member": true,
                "restricted_until_date": 0,
                "permissions": { "can_send_basic_messages": false },
            }))),
            MemberStatus::Restricted {
                is_member: true,
                can_send_basic_messages: false,
                until: 0,
            }
        );
        assert_eq!(
            status_from_json(Some(&json!({
                "@type": "chatMemberStatusAdministrator",
                "rights": {
                    "can_post_messages": true,
                    "can_promote_members": true,
                    "can_invite_users": true,
                },
            }))),
            MemberStatus::Administrator {
                can_post_messages: true,
                can_promote_members: true,
                can_invite_users: true,
            }
        );
        // 缺失的位一律 false：机器人添加流程不能因为「没下发」就当成有权限。
        assert_eq!(
            status_from_json(Some(&json!({
                "@type": "chatMemberStatusAdministrator",
                "rights": {},
            }))),
            MemberStatus::Administrator {
                can_post_messages: false,
                can_promote_members: false,
                can_invite_users: false,
            }
        );
    }

    #[test]
    fn left_channel_shows_join() {
        let store = store_with_supergroup(json!({ "@type": "chatMemberStatusLeft" }), json!({}));
        let state = store.bar_state(&item(ChatKind::Channel, Some(3))).unwrap();
        assert_eq!(
            state.kind,
            BarKind::Join {
                channel: true,
                by_request: false
            }
        );
        assert!(state.sides.is_empty());
    }

    #[test]
    fn join_by_request_shows_request_label() {
        let store = store_with_supergroup(
            json!({ "@type": "chatMemberStatusLeft" }),
            json!({ "join_by_request": true }),
        );
        let state = store.bar_state(&item(ChatKind::Channel, Some(3))).unwrap();
        assert_eq!(
            state.kind,
            BarKind::Join {
                channel: true,
                by_request: true
            }
        );
    }

    #[test]
    fn request_sent_wins_over_join() {
        let mut store = store_with_supergroup(
            json!({ "@type": "chatMemberStatusLeft" }),
            json!({ "join_by_request": true }),
        );
        store.note_join_request_sent(7);
        let state = store.bar_state(&item(ChatKind::Channel, Some(3))).unwrap();
        assert_eq!(state.kind, BarKind::RequestSent);
    }

    #[test]
    fn joining_shows_progress() {
        let mut store =
            store_with_supergroup(json!({ "@type": "chatMemberStatusLeft" }), json!({}));
        store.note_join_started(7, 100.0);
        let state = store.bar_state(&item(ChatKind::Channel, Some(3))).unwrap();
        assert_eq!(state.kind, BarKind::Joining);
        // 8 秒兜底
        store.tick(109.0);
        assert!(!store.is_joining(7));
    }

    #[test]
    fn joined_channel_without_post_right_is_mute() {
        let store = store_with_supergroup(json!({ "@type": "chatMemberStatusMember" }), json!({}));
        let state = store.bar_state(&item(ChatKind::Channel, Some(3))).unwrap();
        assert_eq!(state.kind, BarKind::Mute { muted: false });
    }

    #[test]
    fn joined_channel_with_post_right_keeps_composer() {
        let store = store_with_supergroup(
            json!({
                "@type": "chatMemberStatusAdministrator",
                "rights": { "can_post_messages": true },
            }),
            json!({}),
        );
        assert!(store.bar_state(&item(ChatKind::Channel, Some(3))).is_none());
    }

    #[test]
    fn administrator_is_not_judged_restricted_by_chat_permissions() {
        // 频道的 chat.permissions 永远不给普通成员发言权；管理员不该因此被判「被限制」。
        let mut store = store_with_supergroup(
            json!({
                "@type": "chatMemberStatusAdministrator",
                "rights": { "can_post_messages": true },
            }),
            json!({}),
        );
        let mut chat = item(ChatKind::Channel, Some(3));
        chat.id = 7;
        store.set_chat_can_send(7, false);
        assert!(store.bar_state(&chat).is_none());

        // 普通群的管理员同理：默认权限禁发不影响管理员。
        let mut store = store_with_supergroup(
            json!({
                "@type": "chatMemberStatusAdministrator",
                "rights": { "can_send_basic_messages": true },
            }),
            json!({ "is_channel": false }),
        );
        store.set_chat_can_send(7, false);
        let chat = item(ChatKind::Group, Some(3));
        assert!(store.bar_state(&chat).is_none());
    }

    #[test]
    fn muted_channel_bar_follows_chat_flag() {
        let store = store_with_supergroup(json!({ "@type": "chatMemberStatusMember" }), json!({}));
        let mut chat = item(ChatKind::Channel, Some(3));
        chat.muted = true;
        let state = store.bar_state(&chat).unwrap();
        assert_eq!(state.kind, BarKind::Mute { muted: true });
    }

    #[test]
    fn broadcast_group_without_admin_is_mute() {
        let store = store_with_supergroup(
            json!({ "@type": "chatMemberStatusMember" }),
            json!({ "is_channel": false, "is_broadcast_group": true }),
        );
        let state = store.bar_state(&item(ChatKind::Group, Some(3))).unwrap();
        assert_eq!(state.kind, BarKind::Mute { muted: false });
    }

    #[test]
    fn banned_channel_bar_says_banned() {
        let store = store_with_supergroup(json!({ "@type": "chatMemberStatusBanned" }), json!({}));
        let state = store.bar_state(&item(ChatKind::Channel, Some(3))).unwrap();
        assert_eq!(state.kind, BarKind::Banned { basic_group: false });
    }

    #[test]
    fn restricted_member_sees_restricted_info() {
        let mut store = store_with_supergroup(
            json!({
                "@type": "chatMemberStatusRestricted",
                "is_member": true,
                "restricted_until_date": 0,
                "permissions": { "can_send_basic_messages": false },
            }),
            json!({ "is_channel": false }),
        );
        let mut chat = item(ChatKind::Group, Some(3));
        chat.id = 7;
        store.set_chat_can_send(7, false);
        let state = store.bar_state(&chat).unwrap();
        assert_eq!(
            state.kind,
            BarKind::Restricted {
                until: 0,
                personal: true
            }
        );
    }

    #[test]
    fn unknown_status_keeps_composer() {
        let store = MembershipStore::default();
        assert!(store.bar_state(&item(ChatKind::Channel, Some(3))).is_none());
        assert!(store.bar_state(&item(ChatKind::Private, None)).is_none());
    }

    #[test]
    fn direct_side_needs_full_info() {
        let mut store = store_with_supergroup(
            json!({ "@type": "chatMemberStatusMember" }),
            json!({ "has_direct_messages_group": true }),
        );
        // full info 还没到：侧键不出现
        let state = store.bar_state(&item(ChatKind::Channel, Some(3))).unwrap();
        assert!(state.sides.is_empty());

        store.apply_supergroup_full(3, &json!({ "direct_messages_chat_id": 43 }));
        let state = store.bar_state(&item(ChatKind::Channel, Some(3))).unwrap();
        assert_eq!(state.sides, SideButtons { direct: true });
    }

    #[test]
    fn discussion_group_does_not_show_direct_side() {
        // 讨论组是普通超级群，full info 的 linked_chat_id 反向指回频道：
        // 只有频道才显示圆钮，否则讨论组里点一下又跳回频道。
        let mut store = store_with_supergroup(
            json!({ "@type": "chatMemberStatusMember" }),
            json!({
                "is_channel": false,
                "is_broadcast_group": true,
                "has_linked_chat": true,
            }),
        );
        store.apply_supergroup_full(
            3,
            &json!({ "linked_chat_id": 42, "direct_messages_chat_id": 43 }),
        );
        let state = store.bar_state(&item(ChatKind::Group, Some(3))).unwrap();
        assert_eq!(state.kind, BarKind::Mute { muted: false });
        assert!(state.sides.is_empty());
    }

    #[test]
    fn comments_need_a_linked_discussion_group() {
        // 频道私信（has_direct_messages_group）不是评论区：TDLib 的 reply_info 两种回复
        // 都会给，评论条只能认 has_linked_chat。
        let direct_only = store_with_supergroup(
            json!({ "@type": "chatMemberStatusMember" }),
            json!({ "has_linked_chat": false, "has_direct_messages_group": true }),
        );
        assert_eq!(direct_only.has_comments(3), Some(false));

        let with_discussion = store_with_supergroup(
            json!({ "@type": "chatMemberStatusMember" }),
            json!({ "has_linked_chat": true }),
        );
        assert_eq!(with_discussion.has_comments(3), Some(true));

        assert_eq!(MembershipStore::default().has_comments(3), None);
    }

    #[test]
    fn basic_group_creator_left_shows_join() {
        let mut store = MembershipStore::default();
        store.apply_basic_group(&json!({
            "id": 5,
            "member_count": 4,
            "status": { "@type": "chatMemberStatusCreator", "is_member": false },
        }));
        let mut chat = item(ChatKind::Group, None);
        chat.basic_group_id = Some(5);
        let state = store.bar_state(&chat).unwrap();
        assert_eq!(
            state.kind,
            BarKind::Join {
                channel: false,
                by_request: false
            }
        );
    }

    #[test]
    fn basic_group_left_or_banned_shows_delete_group() {
        for status in [
            json!({ "@type": "chatMemberStatusLeft" }),
            json!({ "@type": "chatMemberStatusBanned" }),
        ] {
            let mut store = MembershipStore::default();
            store.apply_basic_group(&json!({
                "id": 5,
                "member_count": 4,
                "status": status,
            }));
            let mut chat = item(ChatKind::Group, None);
            chat.basic_group_id = Some(5);
            let state = store.bar_state(&chat).unwrap();
            assert_eq!(state.kind, BarKind::Banned { basic_group: true });
        }
    }

    #[test]
    fn deleted_private_chat_shows_delete_this_chat() {
        let mut chat = item(ChatKind::Private, None);
        chat.deleted = true;
        let state = MembershipStore::default().bar_state(&chat).unwrap();
        assert_eq!(state.kind, BarKind::DeletedAccount);
        assert!(state.sides.is_empty());
    }

    #[test]
    fn blocked_private_chat_shows_unblock() {
        let mut chat = item(ChatKind::Private, None);
        chat.blocked = true;
        let state = MembershipStore::default().bar_state(&chat).unwrap();
        assert_eq!(state.kind, BarKind::Blocked { bot: false });

        // 主屏蔽列表优先于已注销账号。
        chat.deleted = true;
        let state = MembershipStore::default().bar_state(&chat).unwrap();
        assert_eq!(state.kind, BarKind::Blocked { bot: false });
    }

    #[test]
    fn blocked_bot_shows_restart() {
        let mut chat = item(ChatKind::Bot, None);
        chat.blocked = true;
        let state = MembershipStore::default().bar_state(&chat).unwrap();
        assert_eq!(state.kind, BarKind::Blocked { bot: true });
    }

    #[test]
    fn normal_private_and_bot_keep_composer() {
        let store = MembershipStore::default();
        assert!(store.bar_state(&item(ChatKind::Private, None)).is_none());
        assert!(store.bar_state(&item(ChatKind::Bot, None)).is_none());
    }
}
