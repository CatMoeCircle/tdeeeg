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

use super::models::{AvatarAnimation, ChatItem, ChatKind, VerificationStatus};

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
        /// rights.can_delete_messages：管理员删除他人消息 / 按发送者批量删除的权限。
        can_delete_messages: bool,
        /// rights.can_restrict_members：管理员封禁 / 限制成员的权限。
        can_restrict_members: bool,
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

    /// 当前用户能否删除他人的消息 / 按发送者批量删除（创建者恒有）。
    pub fn can_delete_messages(self) -> bool {
        match self {
            MemberStatus::Creator { .. } => true,
            MemberStatus::Administrator {
                can_delete_messages,
                ..
            } => can_delete_messages,
            _ => false,
        }
    }

    /// 当前用户能否封禁 / 限制成员（创建者恒有）。
    pub fn can_restrict_members(self) -> bool {
        match self {
            MemberStatus::Creator { .. } => true,
            MemberStatus::Administrator {
                can_restrict_members,
                ..
            } => can_restrict_members,
            _ => false,
        }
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
    /// `supergroupFullInfo.community_id`：所属社区（0 = 不在任何社区）。
    pub community_id: i64,
    /// 当前用户是受限成员时，成员对象上自带的 `permissions`（比 `chat.permissions` 精确）。
    ///
    /// 只在 `status` 为 `Restricted` 时有意义；其余状态为 `None`，判定回落 `chat.permissions`。
    pub restricted_permissions: Option<crate::store::permissions::ChatPermissions>,
    /// `supergroupFullInfo.photo` 的动态头像视频句柄（只有 full info 的 chatPhoto 带）。
    pub photo_animation: Option<AvatarAnimation>,
    /// 当前头像的动画信息是否已由 full info 确认（换头像后清除，等待新 full info）。
    pub avatar_animation_known: bool,
}

/// 普通群（`basicGroup`）的成员信息。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BasicGroupInfo {
    pub status: MemberStatus,
    pub member_count: i32,
    pub upgraded_to_supergroup_id: i64,
    /// `basicGroupFullInfo` 是否已经拉到（决定 Bot 命令要不要再请求）。
    pub full_loaded: bool,
    /// 受限成员的 `permissions`（同 [SupergroupInfo::restricted_permissions]）。
    pub restricted_permissions: Option<crate::store::permissions::ChatPermissions>,
    /// `basicGroupFullInfo.photo` 的动态头像视频句柄。
    pub photo_animation: Option<AvatarAnimation>,
    /// 当前头像的动画信息是否已由 full info 确认。
    pub avatar_animation_known: bool,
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
        // TDLib 文档：supergroup.member_count 0 表示未知；不能拿 0 覆盖
        // supergroupFullInfo 已给出的权威计数（页头副标题的数据源）。
        if let Some(count) =
            super::models::int_field(value, "member_count").filter(|count| *count > 0)
        {
            entry.member_count = count.clamp(0, i32::MAX as i64) as i32;
        }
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
        // supergroupFullInfo.member_count 是群 / 频道成员数的权威值（0 = 未知）。
        if let Some(count) =
            super::models::int_field(value, "member_count").filter(|count| *count > 0)
        {
            entry.member_count = count.clamp(0, i32::MAX as i64) as i32;
        }
        entry.community_id = super::models::int_field(value, "community_id").unwrap_or(0);
        entry.linked_chat_id = super::models::int_field(value, "linked_chat_id").unwrap_or(0);
        entry.direct_messages_chat_id =
            super::models::int_field(value, "direct_messages_chat_id").unwrap_or(0);
        entry.can_send_gift = bool_at(value, "can_send_gift");
        entry.photo_animation = value
            .get("photo")
            .filter(|photo| !photo.is_null())
            .and_then(|photo| super::models::AvatarPhoto::from_profile_photo(photo, 160))
            .and_then(|photo| photo.animation);
        entry.avatar_animation_known = true;
        // full info 里带的 id 是权威值：supergroup 上的 has_* 还没推到时也能显示侧键。
        if entry.linked_chat_id != 0 {
            entry.has_linked_chat = true;
        }
        if entry.direct_messages_chat_id != 0 {
            entry.has_direct_messages_group = true;
        }
    }

    /// 进 `basicGroupFullInfo`（`getBasicGroupFullInfo` 回复 / `updateBasicGroupFullInfo`）：
    /// 普通群此前只拉 `basicGroup`，full info 里才有 Bot 命令列表，所以单独记加载态。
    /// 普通群没有 `member_count`，`members` 数组长度是成员数的权威值（Unigram
    /// `UpdateBasicGroup` 用 `fullInfo.Members.Count` 覆盖 `group.MemberCount`）。
    pub fn apply_basic_group_full(&mut self, basic_group_id: i64, value: &Value) {
        let entry = self.basic_groups.entry(basic_group_id).or_default();
        entry.full_loaded = true;
        if let Some(members) = value.get("members").and_then(Value::as_array) {
            entry.member_count = members.len().min(i32::MAX as usize) as i32;
        }
        entry.photo_animation = value
            .get("photo")
            .filter(|photo| !photo.is_null())
            .and_then(|photo| super::models::AvatarPhoto::from_profile_photo(photo, 160))
            .and_then(|photo| photo.animation);
        entry.avatar_animation_known = true;
    }

    /// 群换了头像：旧的动态句柄不再属于新照片，等新 full info 重新确认。
    pub fn clear_supergroup_avatar_animation(&mut self, supergroup_id: i64) {
        if let Some(entry) = self.supergroups.get_mut(&supergroup_id) {
            entry.photo_animation = None;
            entry.avatar_animation_known = false;
        }
    }

    /// 普通群换了头像：同 [Self::clear_supergroup_avatar_animation]。
    pub fn clear_basic_group_avatar_animation(&mut self, basic_group_id: i64) {
        if let Some(entry) = self.basic_groups.get_mut(&basic_group_id) {
            entry.photo_animation = None;
            entry.avatar_animation_known = false;
        }
    }

    /// 进 `basicGroup` 对象（`getBasicGroup` 回复 / `updateBasicGroup`）。
    pub fn apply_basic_group(&mut self, value: &Value) {
        let Some(id) = super::models::int_field(value, "id") else {
            return;
        };
        let entry = self.basic_groups.entry(id).or_default();
        entry.status = status_from_json(value.get("status"));
        if let Some(count) =
            super::models::int_field(value, "member_count").filter(|count| *count > 0)
        {
            entry.member_count = count.clamp(0, i32::MAX as i64) as i32;
        }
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

    /// 普通群是否处于「已退出 / 被封禁」（对齐 Unigram `ChatView.UpdateBasicGroup`：
    /// 未升级为超级群且状态是 Left / Banned 时副标题显示 `YouLeft`）。
    pub fn basic_group_left(&self, item: &ChatItem) -> bool {
        if item.supergroup_id.is_some() {
            return false;
        }
        let Some(info) = item
            .basic_group_id
            .and_then(|id| self.basic_groups.get(&id))
        else {
            return false;
        };
        info.upgraded_to_supergroup_id == 0
            && matches!(info.status, MemberStatus::Left | MemberStatus::Banned)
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
            can_delete_messages: value
                .pointer("/rights/can_delete_messages")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            can_restrict_members: value
                .pointer("/rights/can_restrict_members")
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
mod subtitle_membership_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn supergroup_full_member_count_is_authoritative() {
        let mut store = MembershipStore::default();
        // supergroup 基对象的 member_count 经常是 0（未知）
        store.apply_supergroup(&json!({
            "id": 7,
            "member_count": 0,
            "status": {"@type": "chatMemberStatusMember"}
        }));
        assert_eq!(store.supergroup(7).unwrap().member_count, 0);

        store.apply_supergroup_full(
            7,
            &json!({
                "supergroup_id": 7,
                "member_count": 1785
            }),
        );
        assert_eq!(store.supergroup(7).unwrap().member_count, 1785);

        // 后续基对象仍为 0（未知）时不能清掉 full info 的权威值
        store.apply_supergroup(&json!({
            "id": 7,
            "member_count": 0,
            "status": {"@type": "chatMemberStatusMember"}
        }));
        assert_eq!(store.supergroup(7).unwrap().member_count, 1785);

        // 基对象给出新的正数时同步
        store.apply_supergroup(&json!({
            "id": 7,
            "member_count": 1786,
            "status": {"@type": "chatMemberStatusMember"}
        }));
        assert_eq!(store.supergroup(7).unwrap().member_count, 1786);
    }

    #[test]
    fn basic_group_full_members_len_is_authoritative() {
        let mut store = MembershipStore::default();
        store.apply_basic_group(&json!({
            "id": 9,
            "member_count": 3,
            "upgraded_to_supergroup_id": 0,
            "status": {"@type": "chatMemberStatusMember"}
        }));
        assert_eq!(store.basic_group(9).unwrap().member_count, 3);

        store.apply_basic_group_full(
            9,
            &json!({
                "members": [
                    {"member_id": {"@type": "messageSenderUser", "user_id": 1}},
                    {"member_id": {"@type": "messageSenderUser", "user_id": 2}},
                    {"member_id": {"@type": "messageSenderUser", "user_id": 3}},
                    {"member_id": {"@type": "messageSenderUser", "user_id": 4}}
                ]
            }),
        );
        assert_eq!(store.basic_group(9).unwrap().member_count, 4);

        // 0（未知）的 basicGroup 基对象不能清掉权威计数
        store.apply_basic_group(&json!({
            "id": 9,
            "member_count": 0,
            "upgraded_to_supergroup_id": 0,
            "status": {"@type": "chatMemberStatusMember"}
        }));
        assert_eq!(store.basic_group(9).unwrap().member_count, 4);
    }

    #[test]
    fn basic_group_left_and_banned_flag_you_left() {
        let mut store = MembershipStore::default();
        let item = ChatItem {
            basic_group_id: Some(11),
            ..Default::default()
        };
        for status in ["chatMemberStatusLeft", "chatMemberStatusBanned"] {
            store.apply_basic_group(&json!({
                "id": 11,
                "member_count": 12,
                "upgraded_to_supergroup_id": 0,
                "status": {"@type": status}
            }));
            assert!(store.basic_group_left(&item), "status={status}");
        }
        for status in ["chatMemberStatusMember", "chatMemberStatusCreator"] {
            store.apply_basic_group(&json!({
                "id": 11,
                "member_count": 12,
                "upgraded_to_supergroup_id": 0,
                "status": {"@type": status, "is_member": true}
            }));
            assert!(!store.basic_group_left(&item), "status={status}");
        }
        // 已升级为超级群时不再走普通群 YouLeft 分支
        store.apply_basic_group(&json!({
            "id": 11,
            "member_count": 12,
            "upgraded_to_supergroup_id": 99,
            "status": {"@type": "chatMemberStatusLeft"}
        }));
        assert!(!store.basic_group_left(&item));
    }
}
