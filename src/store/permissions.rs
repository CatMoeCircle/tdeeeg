//! 会话发送权限：附件菜单 / 输入条的"能不能发"判定。
//!
//! 单一出处：所有"这个会话能不能发图片 / 文件 / 音乐 / 投票 / 名片 / 清单 / 位置"的布尔值
//! 都由这里给出，UI 只在为真时渲染入口（AGENTS.md V1）；第二层防御在
//! `app::chat_attachments` 的请求端再判一次。
//!
//! 判定顺序：
//! 1. 私聊 / 密聊：默认放开（但要受会话类型限制，如密聊不能发清单、私聊投票只给 bot / 自己）；
//! 2. 管理员 / 创建者：始终允许（`chat.permissions` 只是"普通成员默认值"，频道里
//!    `can_send_basic_messages` 恒为 false，管理员照样能发）；
//! 3. 受限成员：用成员自己的 `permissions`；
//! 4. 其余：`chat.permissions`；权限对象缺失时按"未知放开"处理（保持菜单可用）。

use serde_json::Value;

use crate::data::emoji::EmojiRef;

use super::membership::{MemberStatus, MembershipStore};
use super::models::{ChatItem, ChatKind};

/// `chatPermissions` 的投影：只保留附件菜单用到的位。
///
/// 字段名与 TDLib / 一一对应；缺失按 `None`（未知）保存，避免"没下发"被当成"禁止"。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChatPermissions {
    pub can_send_basic_messages: Option<bool>,
    pub can_send_photos: Option<bool>,
    pub can_send_videos: Option<bool>,
    pub can_send_documents: Option<bool>,
    pub can_send_audios: Option<bool>,
    pub can_send_voice_notes: Option<bool>,
    pub can_send_video_notes: Option<bool>,
    pub can_send_polls: Option<bool>,
    pub can_send_other_messages: Option<bool>,
    pub can_add_link_previews: Option<bool>,
    /// TDLib `chatPermissions.can_react_to_messages`：能否对消息添加回应。
    ///
    /// 回应入口（右键顶部回应条 / 气泡回应按钮）的唯一数据来源（V1）。
    /// `None` = 未知（老版本 TDLib 未下发），按允许处理。
    pub can_react_to_messages: Option<bool>,
    /// 以下权限不参与输入条附件菜单，但“限制成员”面板要按群默认权限给出初值。
    /// 缺省一律按允许处理，与旧 TDLib 字段缺失时的规则一致。
    pub can_change_info: Option<bool>,
    pub can_invite_users: Option<bool>,
    pub can_pin_messages: Option<bool>,
    pub can_edit_tag: Option<bool>,
    pub can_create_topics: Option<bool>,
}

impl ChatPermissions {
    fn bit(value: Option<&Value>, key: &str) -> Option<bool> {
        value?.get(key).and_then(Value::as_bool)
    }

    /// 从 `chat.permissions` / `chatMemberStatusRestricted.permissions` 解析。
    pub fn from_json(value: Option<&Value>) -> Self {
        Self {
            can_send_basic_messages: Self::bit(value, "can_send_basic_messages"),
            can_send_photos: Self::bit(value, "can_send_photos"),
            can_send_videos: Self::bit(value, "can_send_videos"),
            can_send_documents: Self::bit(value, "can_send_documents"),
            can_send_audios: Self::bit(value, "can_send_audios"),
            can_send_voice_notes: Self::bit(value, "can_send_voice_notes"),
            can_send_video_notes: Self::bit(value, "can_send_video_notes"),
            can_send_polls: Self::bit(value, "can_send_polls"),
            can_send_other_messages: Self::bit(value, "can_send_other_messages"),
            can_add_link_previews: Self::bit(value, "can_add_link_previews"),
            can_react_to_messages: Self::bit(value, "can_react_to_messages"),
            can_change_info: Self::bit(value, "can_change_info"),
            can_invite_users: Self::bit(value, "can_invite_users"),
            can_pin_messages: Self::bit(value, "can_pin_messages"),
            can_edit_tag: Self::bit(value, "can_edit_tag"),
            can_create_topics: Self::bit(value, "can_create_topics"),
        }
    }

    /// 未知放开：没有该位时按允许处理。
    pub fn allowed(bit: Option<bool>) -> bool {
        bit != Some(false)
    }
}

/// 与附件菜单一一对应的能力。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    BasicMessages,
    Photos,
    Videos,
    Documents,
    Audios,
    Polls,
    OtherMessages,
    Reactions,
}

impl Capability {
    fn get(self, permissions: ChatPermissions) -> Option<bool> {
        match self {
            Capability::BasicMessages => permissions.can_send_basic_messages,
            Capability::Photos => permissions.can_send_photos,
            Capability::Videos => permissions.can_send_videos,
            Capability::Documents => permissions.can_send_documents,
            Capability::Audios => permissions.can_send_audios,
            Capability::Polls => permissions.can_send_polls,
            Capability::OtherMessages => permissions.can_send_other_messages,
            Capability::Reactions => permissions.can_react_to_messages,
        }
    }
}

/// 附件菜单七项的显示条件（一次算齐，UI 直接读；判定函数只有这一处）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AttachRights {
    /// 图片和视频（photos 且 videos）。
    pub photo: bool,
    /// 文件。
    pub file: bool,
    /// 音乐。
    pub music: bool,
    /// 清单（需要 Premium 但可订阅时保留入口，由 UI 画锁）。
    pub checklist: bool,
    /// 投票。
    pub poll: bool,
    /// 名片。
    pub contact: bool,
    /// 位置。
    pub location: bool,
}

/// 判定上下文：会话 + 成员缓存 + 当前用户 / 对方用户。
pub struct SendRights<'a> {
    pub chat: &'a ChatItem,
    pub membership: &'a MembershipStore,
    /// 当前登录用户 id（私聊"给自己（收藏）"判断用）。
    pub self_user_id: Option<i64>,
    /// 私聊对方是机器人（投票放行条件之一）。
    pub peer_is_bot: bool,
    /// 当前用户是否 Telegram Premium。
    pub premium: bool,
    /// 是否还能购买 Premium（未知按 true：保留锁形入口）。
    pub premium_available: bool,
    /// 正在编辑消息：投票 / 清单 / 名片 / 位置都不提供（只能换媒体或改描述）。
    pub editing: bool,
}

/// 会话是私聊 / 密聊。
fn is_peer_chat(kind: ChatKind) -> bool {
    matches!(
        kind,
        ChatKind::Private | ChatKind::Secret | ChatKind::Bot | ChatKind::Saved
    )
}

/// 当前成员状态（群 / 频道才有）。
fn member_status(chat: &ChatItem, membership: &MembershipStore) -> MemberStatus {
    if let Some(id) = chat.supergroup_id {
        return membership
            .supergroup(id)
            .map(|info| info.status)
            .unwrap_or(MemberStatus::Unknown);
    }
    if let Some(id) = chat.basic_group_id {
        return membership
            .basic_group(id)
            .map(|info| info.status)
            .unwrap_or(MemberStatus::Unknown);
    }
    MemberStatus::Unknown
}

impl<'a> SendRights<'a> {
    /// 单个能力的判定。
    pub fn can(&self, capability: Capability) -> bool {
        // 私聊 / 密聊 / 机器人 / 收藏：默认放开。
        if is_peer_chat(self.chat.kind) {
            return true;
        }
        let status = member_status(self.chat, self.membership);
        // 管理员 / 创建者始终允许。
        if status.is_admin() {
            return true;
        }
        // 受限成员读自己的权限位，其余读 chat.permissions。
        let permissions = match status {
            MemberStatus::Restricted { .. } => self
                .membership
                .restricted_permissions(self.chat)
                .unwrap_or(self.chat.permissions),
            _ => self.chat.permissions,
        };
        ChatPermissions::allowed(capability.get(permissions))
    }

    /// 投票的会话类型是否允许：
    /// 超群 / 普通群放行（频道直信除外）；私聊仅当对方是 bot 或自己；密聊不允许。
    fn polls_allowed_type(&self) -> bool {
        match self.chat.kind {
            // 收藏夹（Saved Messages）永远是「跟自己聊天」：TDLib 里它就是
            // `chatTypePrivate` + peer 为自己。显式给 true，不要依赖 `self_user_id` 是否已回填——
            // 首屏 `getMe` 还没回来时按 `user_id` 比较会把投票入口错误隐藏。
            ChatKind::Saved => true,
            ChatKind::Private => {
                let is_self = self.self_user_id.is_some() && self.chat.user_id == self.self_user_id;
                is_self || self.peer_is_bot
            }
            ChatKind::Group => {
                let dm_group = self
                    .chat
                    .supergroup_id
                    .and_then(|id| self.membership.supergroup(id))
                    .map(|info| info.is_direct_messages_group)
                    .unwrap_or(false);
                !dm_group
            }
            _ => false,
        }
    }

    /// 清单的会话类型是否允许：不能是密聊 / 频道 / 频道直信。
    fn checklists_allowed_type(&self) -> bool {
        match self.chat.kind {
            ChatKind::Secret | ChatKind::Channel => false,
            ChatKind::Group => {
                let dm_group = self
                    .chat
                    .supergroup_id
                    .and_then(|id| self.membership.supergroup(id))
                    .map(|info| info.is_direct_messages_group)
                    .unwrap_or(false);
                !dm_group
            }
            _ => true,
        }
    }

    /// 附件菜单七项一次算齐。
    pub fn attach(&self) -> AttachRights {
        let basic = self.can(Capability::BasicMessages);
        let locked = !self.editing;
        AttachRights {
            // `photoRights || videoRights`。
            // 两个权限位在 TDLib 里独立，只限制其中一种的群依然要能看到「图片和视频」
            // 入口（进去后选中的那类会被 TDLib 拒绝，但入口本身不该消失）。
            photo: self.can(Capability::Photos) || self.can(Capability::Videos),
            file: self.can(Capability::Documents),
            music: self.can(Capability::Audios),
            checklist: self.can(Capability::Polls)
                && self.checklists_allowed_type()
                && (self.premium || self.premium_available)
                && locked,
            poll: self.can(Capability::Polls) && self.polls_allowed_type() && locked,
            contact: basic && locked,
            location: basic && locked,
        }
    }

    /// 输入条能不能发消息（发送按钮的可用性）：对齐 `membership::BarKind` 的"被限制发言"。
    pub fn can_send_messages(&self) -> bool {
        self.can(Capability::BasicMessages)
    }

    /// 当前会话能不能作为转发 / 分享目标。
    ///
    /// 除了基本消息权限，还要看会话本身的发言状态：`bar_state` 覆盖了成员身份
    /// （离群 / 封禁）、频道管理员 `can_post_messages`、只读广播群、个人限制、
    /// 群级禁言与私聊屏蔽 / 注销账户；这些状态都没有时输入条才可用。
    pub fn can_forward_to(&self) -> bool {
        self.can_send_messages() && self.membership.bar_state(self.chat).is_none()
    }

    /// 当前用户能否对消息添加回应（V1 单一判定函数）。
    ///
    /// 私聊 / 密聊 / 机器人 / 收藏默认允许；群 / 频道的管理员与创建者绕过
    /// `chat.permissions`；受限成员读本人的 permissions；其余读 chat.permissions。
    /// 权限位缺失（老 TDLib）按允许处理，避免误伤入口。
    ///
    /// 频道例外：TDLib 给频道订阅者的 `chat.permissions.can_react_to_messages`
    /// 恒为 false（该位只描述群成员的发言权限），频道能否回应由
    /// `chat.available_reactions` 决定——空列表才是禁止回应。只看权限位会把
    /// 所有频道订阅者的回应入口全部误判为不可用；管理员 / 创建者仍按原路径放行。
    pub fn can_react(&self) -> bool {
        if self.chat.kind == crate::store::models::ChatKind::Channel
            && !member_status(self.chat, self.membership).is_admin()
        {
            return self.chat.available_reactions.allows_reactions();
        }
        self.can(Capability::Reactions)
    }
}

/// 会话可添加的回应（TDLib `availableReactions` 的投影，来自
/// `getMessageAvailableReactions`）。
///
/// 与 [ChatReactions] 的分工：`ChatReactions` 是 `chat.available_reactions` 的会话级声明；
/// 这里是**具体某条消息**上服务端算好的可用集合，额外带 `allow_custom_emoji`
/// （频道永远 false —— TDLib 明确「频道聊天排除自定义反应」）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AvailableReactions {
    /// top -> recent -> popular 合并去重后的回应（回应胶囊用）。
    pub emojis: Vec<AvailableReactionChoice>,
    /// `top_reactions`：该会话最常用的回应（展开面板第一组）。
    pub top: Vec<AvailableReactionChoice>,
    /// `recent_reactions`：本人最近用过（展开面板第二组；受限会话不用）。
    pub recent: Vec<AvailableReactionChoice>,
    /// `popular_reactions`：全局热门。
    pub popular: Vec<AvailableReactionChoice>,
    /// 是否允许自定义（TGS 动态）emoji 反应。频道恒为 false。
    pub allow_custom: bool,
    /// `are_tags`：这些回应实际是“我的收藏”的标签；服务端可以只下发
    /// `reactionTypeCustomEmoji`，即使 `allow_custom_emoji` 为 false 也可使用。
    pub are_tags: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableReactionChoice {
    pub value: EmojiRef,
    pub needs_premium: bool,
}

impl AvailableReactions {
    /// 从 `availableReactions` JSON 解析。
    pub fn from_json(value: &Value) -> Self {
        fn collect(value: &Value, key: &str) -> Vec<AvailableReactionChoice> {
            let Some(list) = value.get(key).and_then(Value::as_array) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for reaction in list {
                let reaction_type = reaction.get("type");
                let parsed = match reaction_type
                    .and_then(|value| value.get("@type"))
                    .and_then(Value::as_str)
                {
                    Some("reactionTypeEmoji") => reaction_type
                        .and_then(|value| value.get("emoji"))
                        .and_then(Value::as_str)
                        .filter(|emoji| !emoji.is_empty())
                        .map(|emoji| EmojiRef::Unicode(emoji.to_owned())),
                    Some("reactionTypeCustomEmoji") => reaction_type
                        .and_then(|value| super::models::int_field(value, "custom_emoji_id"))
                        .filter(|id| *id > 0)
                        .map(EmojiRef::Custom),
                    _ => None,
                };
                if let Some(value) = parsed {
                    let option = AvailableReactionChoice {
                        value,
                        needs_premium: reaction
                            .get("needs_premium")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    };
                    if !out
                        .iter()
                        .any(|existing: &AvailableReactionChoice| existing.value == option.value)
                    {
                        out.push(option);
                    }
                }
            }
            out
        }
        let top = collect(value, "top_reactions");
        let recent = collect(value, "recent_reactions");
        let popular = collect(value, "popular_reactions");
        // 胶囊用的合并集：top -> recent -> popular 去重。
        let mut emojis: Vec<AvailableReactionChoice> = Vec::new();
        for option in top.iter().chain(recent.iter()).chain(popular.iter()) {
            if !emojis.iter().any(|existing| existing.value == option.value) {
                emojis.push(option.clone());
            }
        }
        Self {
            emojis,
            top,
            recent,
            popular,
            allow_custom: value
                .get("allow_custom_emoji")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            are_tags: value
                .get("are_tags")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }

    /// 服务端为该消息明确给出的回应；标签场景用它确认自定义 emoji 可发送。
    pub fn contains(&self, reaction: &EmojiRef) -> bool {
        self.option(reaction).is_some()
    }

    pub fn option(&self, reaction: &EmojiRef) -> Option<&AvailableReactionChoice> {
        self.emojis.iter().find(|item| &item.value == reaction)
    }

    /// 回应展示所需的自定义 emoji id（与普通 Unicode emoji 分开取）。
    pub fn custom_emoji_ids(&self) -> Vec<i64> {
        self.emojis
            .iter()
            .filter_map(|item| item.value.as_custom())
            .collect()
    }
}

/// 会话允许的回应集（TDLib `chatAvailableReactions` 的投影）。
///
/// 频道可以限定「只能用这几个 emoji」（`chatAvailableReactionsSome`），
/// 群 / 私聊通常是 `chatAvailableReactionsAll`（任意 emoji）。
/// 频道限定集之外的反应**不能**出现在回应栏，也不能从选择器里选——
/// 这是服务端规则，客户端提前收敛（V1：入口可见性 = 权限判定）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ChatReactions {
    /// 还没拿到 / 兼容版本未下发：按「全部」处理（不误伤入口）。
    #[default]
    Unknown,
    /// 任意 emoji 都可用（`chatAvailableReactionsAll`）。
    All,
    /// 只允许这些 emoji（`chatAvailableReactionsSome`）；空列表 = 一个都不允许。
    Some(Vec<String>),
}

impl ChatReactions {
    /// 从 `chat.available_reactions` JSON 解析。
    ///
    /// 只收 `reactionTypeEmoji`；自定义 emoji（`reactionTypeCustomEmoji`）与付费反应
    /// 在回应栏里拿不到 emoji 字符串，这一轮先跳过（选择器里仍可显示自定义 tab）。
    pub fn from_json(value: Option<&Value>) -> Self {
        let Some(value) = value else {
            return Self::Unknown;
        };
        match value.get("@type").and_then(Value::as_str) {
            Some("chatAvailableReactionsAll") => Self::All,
            Some("chatAvailableReactionsSome") => {
                let reactions = value
                    .get("reactions")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .filter_map(|item| item.get("emoji").and_then(Value::as_str))
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                Self::Some(reactions)
            }
            // 未知类型按放开处理，避免把回应入口整个藏掉。
            _ => Self::Unknown,
        }
    }

    /// 这个 emoji 能不能作为回应发出去。
    pub fn allows(&self, emoji: &str) -> bool {
        match self {
            Self::Unknown | Self::All => true,
            Self::Some(list) => list.iter().any(|allowed| allowed == emoji),
        }
    }

    /// 会话是否至少允许一种回应。
    ///
    /// `Unknown`（还没拿到）按允许处理，不误伤入口；`Some` 空列表 = 禁止回应。
    pub fn allows_reactions(&self) -> bool {
        match self {
            Self::Unknown | Self::All => true,
            Self::Some(list) => !list.is_empty(),
        }
    }
}

/// TDLib `getMessageProperties` 的视图模型（右键菜单的单一权限来源）。
///
/// 字段与 TDLib `messageProperties` 一一对应；`None` = 尚未请求 / 请求失败，
/// 菜单规划时按「乐观放行」或「默认隐藏」规则处理。
/// 这里只存布尔位，不存 egui 类型（§5.2）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MessageProps {
    pub can_be_copied: Option<bool>,
    pub can_be_deleted_only_for_self: Option<bool>,
    pub can_be_deleted_for_all_users: Option<bool>,
    pub can_be_edited: Option<bool>,
    /// 能否用 `editMessageMedia` 更换媒体（TDLib `can_edit_media`）。
    pub can_edit_media: Option<bool>,
    pub can_be_forwarded: Option<bool>,
    pub can_be_pinned: Option<bool>,
    pub can_be_replied: Option<bool>,
    pub can_be_saved: Option<bool>,
    pub can_get_link: Option<bool>,
    pub can_get_viewers: Option<bool>,
    pub can_get_author: Option<bool>,
    pub can_get_message_thread: Option<bool>,
    pub can_recognize_speech: Option<bool>,
    pub can_report_chat: Option<bool>,
    pub can_report_supergroup_spam: Option<bool>,
}

/// 会话级编辑排除（与 [MessageProps::can_edit] 一起构成「编辑」入口的单一判定）。
///
/// 收藏夹与加密聊天不开放编辑：收藏夹不提供编辑入口；密聊的编辑能力
/// 本客户端**未在真机验证**，宁缺勿滥（H7）。
pub fn chat_allows_message_edit(kind: crate::store::models::ChatKind) -> bool {
    !matches!(
        kind,
        crate::store::models::ChatKind::Saved | crate::store::models::ChatKind::Secret
    )
}

impl MessageProps {
    /// 从 TDLib `messageProperties` JSON 解析；未知位留 `None`。
    pub fn from_json(value: &Value) -> Self {
        fn bit(value: &Value, key: &str) -> Option<bool> {
            value.get(key).and_then(Value::as_bool)
        }
        Self {
            can_be_copied: bit(value, "can_be_copied"),
            can_be_deleted_only_for_self: bit(value, "can_be_deleted_only_for_self"),
            can_be_deleted_for_all_users: bit(value, "can_be_deleted_for_all_users"),
            can_be_edited: bit(value, "can_be_edited"),
            can_edit_media: bit(value, "can_edit_media"),
            can_be_forwarded: bit(value, "can_be_forwarded"),
            can_be_pinned: bit(value, "can_be_pinned"),
            can_be_replied: bit(value, "can_be_replied"),
            can_be_saved: bit(value, "can_be_saved"),
            can_get_link: bit(value, "can_get_link"),
            can_get_viewers: bit(value, "can_get_viewers"),
            can_get_author: bit(value, "can_get_author"),
            can_get_message_thread: bit(value, "can_get_message_thread"),
            can_recognize_speech: bit(value, "can_recognize_speech"),
            can_report_chat: bit(value, "can_report_chat"),
            can_report_supergroup_spam: bit(value, "can_report_supergroup_spam"),
        }
    }

    /// 未知按允许处理。
    fn optimistic(bit: Option<bool>) -> bool {
        bit != Some(false)
    }

    pub fn can_reply(self) -> bool {
        Self::optimistic(self.can_be_replied)
    }
    /// 编辑入口的唯一判定（AGENTS.md V1），菜单与直达动作共用。
    ///
    /// - TDLib 明确允许 / 拒绝时照它执行（群里管理员能编辑别人的消息，也靠这一位）；
    /// - 属性还没回来（None）时**只对自己的消息**乐观放行：菜单要立刻可用，但别人的
    ///   消息不先画出一个点了会被 TDLib 拒绝的入口。
    pub fn can_edit(self, outgoing: bool) -> bool {
        self.can_be_edited.unwrap_or(outgoing)
    }
    /// 能否更换媒体（`editMessageMedia`）。未知按允许：编辑媒体说明本来就走
    /// `editMessageCaption`，只有用户真往编辑框里塞新附件时才需要这一位。
    pub fn can_edit_media(self) -> bool {
        Self::optimistic(self.can_edit_media)
    }
    pub fn can_copy(self) -> bool {
        Self::optimistic(self.can_be_copied)
    }
    pub fn can_forward(self) -> bool {
        Self::optimistic(self.can_be_forwarded)
    }
    pub fn can_pin(self) -> bool {
        Self::optimistic(self.can_be_pinned)
    }
    pub fn can_save(self) -> bool {
        Self::optimistic(self.can_be_saved)
    }
    pub fn can_get_link(self) -> bool {
        Self::optimistic(self.can_get_link)
    }
    pub fn can_delete(self) -> bool {
        self.can_be_deleted_only_for_self == Some(true)
            || self.can_be_deleted_for_all_users == Some(true)
            || (self.can_be_deleted_only_for_self.is_none()
                && self.can_be_deleted_for_all_users.is_none())
    }
    /// 信息型能力（回应者 / 作者 / 线程 / 语音转文字 / 举报）默认隐藏，只有明确为真才显示。
    pub fn can_get_viewers(self) -> bool {
        self.can_get_viewers == Some(true)
    }
    pub fn can_get_author(self) -> bool {
        self.can_get_author == Some(true)
    }
    pub fn can_get_thread(self) -> bool {
        self.can_get_message_thread == Some(true)
    }
    pub fn can_recognize_speech(self) -> bool {
        self.can_recognize_speech == Some(true)
    }
    pub fn can_report(self) -> bool {
        self.can_report_chat == Some(true) || self.can_report_supergroup_spam == Some(true)
    }

    /// 管理员对超级群垃圾消息的举报权限（`reportSupergroupSpam` 唯一判定，见 V1）。
    ///
    /// 与 [MessageProps::can_report] 区分：后者把面向 Telegram 审核的 `reportChat`
    /// 也算进来，而管理员删除弹窗里的“举报垃圾信息”只能走 `reportSupergroupSpam`。
    pub fn can_report_supergroup_spam(self) -> bool {
        self.can_report_supergroup_spam == Some(true)
    }
}

/// TDLib `getPollOptionProperties` 的权限投影（单选项右键菜单的单一来源）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PollOptionProps {
    pub can_be_deleted: Option<bool>,
    pub can_be_replied: Option<bool>,
    pub can_be_replied_in_another_chat: Option<bool>,
    pub can_get_link: Option<bool>,
}

impl PollOptionProps {
    pub fn from_json(value: &Value) -> Self {
        fn bit(value: &Value, key: &str) -> Option<bool> {
            value.get(key).and_then(Value::as_bool)
        }
        Self {
            can_be_deleted: bit(value, "can_be_deleted"),
            can_be_replied: bit(value, "can_be_replied"),
            can_be_replied_in_another_chat: bit(value, "can_be_replied_in_another_chat"),
            can_get_link: bit(value, "can_get_link"),
        }
    }

    /// 选项回复权限；未知时不抢先隐藏，具体发送仍由 TDLib 拒绝。
    pub fn can_reply(self) -> bool {
        self.can_be_replied != Some(false)
    }
}
