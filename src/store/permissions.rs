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
    pub can_send_polls: Option<bool>,
    pub can_send_other_messages: Option<bool>,
    /// TDLib `chatPermissions.can_react_to_messages`：能否对消息添加回应。
    ///
    /// 回应入口（右键顶部回应条 / 气泡回应按钮）的唯一数据来源（V1）。
    /// `None` = 未知（老版本 TDLib 未下发），按允许处理。
    pub can_react_to_messages: Option<bool>,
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
            can_send_polls: Self::bit(value, "can_send_polls"),
            can_send_other_messages: Self::bit(value, "can_send_other_messages"),
            can_react_to_messages: Self::bit(value, "can_react_to_messages"),
        }
    }

    /// 未知放开：没有该位时按允许处理。
    fn allowed(bit: Option<bool>) -> bool {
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

impl AttachRights {
    /// 一项都不显示时输入条曲别针没有菜单可弹（UI 直接隐藏按钮）。
    pub fn any(self) -> bool {
        self.photo
            || self.file
            || self.music
            || self.checklist
            || self.poll
            || self.contact
            || self.location
    }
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

    /// 当前用户能否对消息添加回应（V1 单一判定函数）。
    ///
    /// 私聊 / 密聊 / 机器人 / 收藏默认允许；群 / 频道的管理员与创建者绕过
    /// `chat.permissions`；受限成员读本人的 permissions；其余读 chat.permissions。
    /// 权限位缺失（老 TDLib）按允许处理，避免误伤入口。
    pub fn can_react(&self) -> bool {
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
    /// top -> recent -> popular 合并去重后的 emoji（回应胶囊用）。
    pub emojis: Vec<String>,
    /// `top_reactions`：该会话最常用的回应（展开面板第一组）。
    pub top: Vec<String>,
    /// `recent_reactions`：本人最近用过（展开面板第二组；受限会话不用）。
    pub recent: Vec<String>,
    /// `popular_reactions`：全局热门。
    pub popular: Vec<String>,
    /// 是否允许自定义（TGS 动态）emoji 反应。频道恒为 false。
    pub allow_custom: bool,
}

impl AvailableReactions {
    /// 从 `availableReactions` JSON 解析。
    pub fn from_json(value: &Value) -> Self {
        fn collect(value: &Value, key: &str) -> Vec<String> {
            let Some(list) = value.get(key).and_then(Value::as_array) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for reaction in list {
                if let Some(emoji) = reaction.pointer("/type/emoji").and_then(Value::as_str) {
                    if !out.iter().any(|existing| existing == emoji) {
                        out.push(emoji.to_string());
                    }
                }
            }
            out
        }
        let top = collect(value, "top_reactions");
        let recent = collect(value, "recent_reactions");
        let popular = collect(value, "popular_reactions");
        // 胶囊用的合并集：top -> recent -> popular 去重。
        let mut emojis: Vec<String> = Vec::new();
        for emoji in top.iter().chain(recent.iter()).chain(popular.iter()) {
            if !emojis.iter().any(|existing| existing == emoji) {
                emojis.push(emoji.clone());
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
        }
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

    /// 是否限定了具体反应集（频道语境）。
    pub fn is_restricted(&self) -> bool {
        matches!(self, Self::Some(_))
    }

    /// 把候选 emoji 过滤成会话允许的那一批（保持原顺序）。
    pub fn filter(&self, candidates: &[String]) -> Vec<String> {
        match self {
            Self::Unknown | Self::All => candidates.to_vec(),
            Self::Some(list) => {
                // 限定集里有的才保留；顺序按会话声明的顺序（Telegram 也是这样排的），
                // 而不是候选顺序。
                list.iter()
                    .filter(|allowed| candidates.iter().any(|item| item == *allowed))
                    .cloned()
                    .collect()
            }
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::membership::MembershipStore;

    /// 频道限定反应集：只允许列表内的 emoji（拒绝侧），群 / 未知一律放开（允许侧）。
    #[test]
    fn chat_reactions_restrict_to_the_declared_set() {
        let json = json!({
            "@type": "chatAvailableReactionsSome",
            "max_reaction_count": 1,
            "reactions": [
                { "@type": "reactionTypeEmoji", "emoji": "👍" },
                { "@type": "reactionTypeEmoji", "emoji": "🔥" }
            ]
        });
        let reactions = ChatReactions::from_json(Some(&json));
        assert!(reactions.is_restricted());
        assert!(reactions.allows("👍"));
        assert!(reactions.allows("🔥"));
        assert!(!reactions.allows("❤️"), "频道不允许的 emoji 必须被拒");

        // 过滤保持会话声明顺序，并把候选里不允许的剔掉。
        let candidates = vec![
            "❤️".to_string(),
            "🔥".to_string(),
            "👍".to_string(),
            "😁".to_string(),
        ];
        assert_eq!(reactions.filter(&candidates), vec!["👍", "🔥"]);
    }

    /// `chatAvailableReactionsAll` / 字段缺失（旧 TDLib）都不限制。
    #[test]
    fn chat_reactions_all_and_unknown_allow_everything() {
        let all = ChatReactions::from_json(Some(&json!({
            "@type": "chatAvailableReactionsAll",
            "max_reaction_count": 3
        })));
        assert!(!all.is_restricted());
        assert!(all.allows("🤔"));
        assert_eq!(all.filter(&["🤔".to_string()]), vec!["🤔"]);

        // 字段缺失：Unknown，按放开处理（不能因为没下发就把回应入口藏掉）。
        let unknown = ChatReactions::from_json(None);
        assert!(!unknown.is_restricted());
        assert!(unknown.allows("🤔"));
    }

    /// 限定集为空（频道把反应全关了）：任何 emoji 都不允许。
    #[test]
    fn empty_reaction_set_allows_nothing() {
        let reactions = ChatReactions::from_json(Some(&json!({
            "@type": "chatAvailableReactionsSome",
            "max_reaction_count": 1,
            "reactions": []
        })));
        assert!(reactions.is_restricted());
        assert!(!reactions.allows("👍"));
        assert!(reactions.filter(&["👍".to_string()]).is_empty());
    }

    /// 群主 / 管理员：即使权限位禁止回应也能回应（V1 允许侧）。
    #[test]
    fn reaction_admin_bypasses_chat_permissions() {
        let (item, store) = group_chat(
            json!({ "@type": "chatMemberStatusCreator", "is_member": true }),
            readonly(),
        );
        assert!(rights(&item, &store).can_react());
        let (item, store) = group_chat(
            json!({ "@type": "chatMemberStatusAdministrator", "rights": {} }),
            readonly(),
        );
        assert!(rights(&item, &store).can_react());
    }

    /// 普通成员：can_react_to_messages=false 时隐藏回应入口（V1 拒绝侧）；
    /// 私聊 / 收藏：即使群里禁了也能回应。
    #[test]
    fn reaction_plain_member_follows_permission_bit() {
        let (item, store) = group_chat(json!({ "@type": "chatMemberStatusMember" }), readonly());
        assert!(!rights(&item, &store).can_react(), "禁止回应时必须隐藏入口");
        let allowed = ChatPermissions {
            can_react_to_messages: Some(true),
            ..readonly()
        };
        let (item, store) = group_chat(json!({ "@type": "chatMemberStatusMember" }), allowed);
        assert!(rights(&item, &store).can_react());
        let store = MembershipStore::default();
        for kind in [ChatKind::Private, ChatKind::Saved, ChatKind::Bot] {
            let mut item = chat(kind);
            item.permissions = readonly();
            assert!(rights(&item, &store).can_react(), "{kind:?} 应允许回应");
        }
    }

    /// 受限成员按自己的 permissions 判定；未知（None）按允许处理。
    #[test]
    fn reaction_restricted_member_and_unknown_permission() {
        let mut store = MembershipStore::default();
        store.apply_supergroup(&json!({
            "id": 3,
            "is_channel": false,
            "status": {
                "@type": "chatMemberStatusRestricted",
                "is_member": true,
                "restricted_until_date": 0,
                "permissions": { "can_react_to_messages": false }
            }
        }));
        let mut item = chat(ChatKind::Group);
        item.supergroup_id = Some(3);
        item.permissions = ChatPermissions {
            can_react_to_messages: Some(true),
            ..Default::default()
        };
        assert!(!rights(&item, &store).can_react(), "受限成员按本人权限判定");
        let (item, store) = group_chat(
            json!({ "@type": "chatMemberStatusMember" }),
            ChatPermissions::default(),
        );
        assert!(rights(&item, &store).can_react(), "未知权限按允许处理");
    }
    use crate::store::models::{ChatItem, ChatKind};
    use serde_json::json;

    /// 一份「普通成员什么都发不了」的权限：用于验证受限路径。
    fn readonly() -> ChatPermissions {
        ChatPermissions {
            can_send_basic_messages: Some(true),
            can_send_photos: Some(false),
            can_send_videos: Some(false),
            can_send_documents: Some(false),
            can_send_audios: Some(false),
            can_send_polls: Some(false),
            can_send_other_messages: Some(false),
            can_react_to_messages: Some(false),
        }
    }

    /// 一份「普通成员可以发基本消息 / 图片 / 视频」的权限。
    fn writer() -> ChatPermissions {
        ChatPermissions {
            can_send_basic_messages: Some(true),
            can_send_photos: Some(true),
            can_send_videos: Some(true),
            can_send_documents: Some(false),
            can_send_audios: Some(false),
            can_send_polls: Some(false),
            can_send_other_messages: Some(false),
            can_react_to_messages: Some(false),
        }
    }

    fn chat(kind: ChatKind) -> ChatItem {
        ChatItem {
            id: 7,
            kind,
            ..ChatItem::default()
        }
    }

    fn group_chat(
        status: serde_json::Value,
        permissions: ChatPermissions,
    ) -> (ChatItem, MembershipStore) {
        let mut store = MembershipStore::default();
        store.apply_supergroup(&json!({
            "id": 3,
            "status": status,
            "is_channel": false,
            "member_count": 12,
        }));
        let mut item = chat(ChatKind::Group);
        item.supergroup_id = Some(3);
        item.permissions = permissions;
        (item, store)
    }

    fn rights<'a>(item: &'a ChatItem, store: &'a MembershipStore) -> SendRights<'a> {
        SendRights {
            chat: item,
            membership: store,
            self_user_id: Some(1),
            peer_is_bot: false,
            premium: true,
            premium_available: true,
            editing: false,
        }
    }

    /// 私聊 / 机器人 / 收藏：不看权限位，一律放开（V1：入口可见性由数据层单一判定）。
    #[test]
    fn private_and_saved_chats_are_always_allowed() {
        let store = MembershipStore::default();
        for kind in [ChatKind::Private, ChatKind::Saved, ChatKind::Bot] {
            let mut item = chat(kind);
            item.permissions = readonly();
            let r = rights(&item, &store);
            assert!(r.can(Capability::Photos), "{kind:?} 应允许发图片");
            assert!(r.attach().photo);
        }
    }

    /// 群主 / 管理员：绕过 chat.permissions（频道里 can_send_basic_messages 恒为 false，管理员照样能发）。
    #[test]
    fn creator_and_administrator_bypass_chat_permissions() {
        let (item, store) = group_chat(
            json!({ "@type": "chatMemberStatusCreator", "is_member": true }),
            readonly(),
        );
        let r = rights(&item, &store);
        assert!(r.attach().photo && r.attach().file && r.attach().music);
        assert!(r.attach().poll);

        let (item, store) = group_chat(
            json!({ "@type": "chatMemberStatusAdministrator", "rights": {} }),
            readonly(),
        );
        let r = rights(&item, &store);
        assert!(r.attach().photo, "管理员不受普通成员默认权限限制");
    }

    /// 普通成员：只在 chat.permissions 允许时看到入口（禁止时隐藏，不是置灰）。
    #[test]
    fn plain_member_follows_chat_permissions() {
        let (item, store) = group_chat(json!({ "@type": "chatMemberStatusMember" }), writer());
        let r = rights(&item, &store);
        let attach = r.attach();
        assert!(attach.photo, "允许 photo + video 时应显示图片和视频");
        assert!(!attach.file, "未允许 documents 时应隐藏文件入口");
        assert!(!attach.music, "未允许 audios 时应隐藏音乐入口");
        assert!(!attach.poll, "未允许 polls 时应隐藏投票入口");
        assert!(attach.contact, "can_send_basic_messages 为真时名片可用");
        assert!(attach.location);
    }

    /// 只允许视频 / 只允许照片：入口都要显示。
    ///
    /// 这两个权限位在 TDLib 里相互独立：只要允许其一，「图片和视频」入口就要显示。
    #[test]
    fn photo_entry_shows_when_either_photo_or_video_is_allowed() {
        let video_only = ChatPermissions {
            can_send_videos: Some(true),
            ..readonly()
        };
        let (item, store) = group_chat(json!({ "@type": "chatMemberStatusMember" }), video_only);
        assert!(
            rights(&item, &store).attach().photo,
            "只允许视频时仍应显示图片和视频入口"
        );

        let photo_only = ChatPermissions {
            can_send_photos: Some(true),
            ..readonly()
        };
        let (item, store) = group_chat(json!({ "@type": "chatMemberStatusMember" }), photo_only);
        assert!(
            rights(&item, &store).attach().photo,
            "只允许照片时仍应显示图片和视频入口"
        );

        let neither = ChatPermissions { ..readonly() };
        let (item, store) = group_chat(json!({ "@type": "chatMemberStatusMember" }), neither);
        assert!(
            !rights(&item, &store).attach().photo,
            "两者都不允许时入口必须隐藏"
        );
    }

    /// 受限成员：用成员对象自己的 permissions，而不是 chat.permissions。
    #[test]
    fn restricted_member_uses_own_permissions() {
        let mut store = MembershipStore::default();
        store.apply_supergroup(&json!({
            "id": 3,
            "is_channel": false,
            "member_count": 3,
            "status": {
                "@type": "chatMemberStatusRestricted",
                "is_member": true,
                "restricted_until_date": 0,
                "permissions": {
                    "can_send_basic_messages": true,
                    "can_send_photos": false,
                    "can_send_videos": false,
                    "can_send_documents": false,
                    "can_send_audios": false,
                    "can_send_polls": false,
                    "can_send_other_messages": false
                }
            }
        }));
        let mut item = chat(ChatKind::Group);
        item.supergroup_id = Some(3);
        // 群级默认放开发图片，但本人被单独限制：必须按本人的限制隐藏。
        item.permissions = writer();
        let r = rights(&item, &store);
        assert!(!r.attach().photo, "受限成员应按自己的 permissions 判定");
        assert!(r.attach().contact);
    }

    /// 频道：清单不可用；投票在频道里不可用；图片 / 文件按权限。
    #[test]
    fn channel_hides_checklist_and_poll() {
        let mut store = MembershipStore::default();
        store.apply_supergroup(&json!({
            "id": 3,
            "status": { "@type": "chatMemberStatusMember" },
            "is_channel": true,
            "member_count": 10,
        }));
        let mut item = chat(ChatKind::Channel);
        item.supergroup_id = Some(3);
        item.permissions = writer();
        let r = rights(&item, &store);
        let attach = r.attach();
        assert!(!attach.checklist, "频道不能发清单");
        assert!(!attach.poll, "频道不能发投票");
    }

    /// 收藏夹永远是自己：即使 `self_user_id` 还没回填（首屏 getMe 未到）也要放行投票。
    #[test]
    fn saved_messages_always_allows_polls() {
        let store = MembershipStore::default();
        let mut saved = chat(ChatKind::Saved);
        saved.permissions = writer();
        let mut r = rights(&saved, &store);
        // 关键：self_user_id 已知但没有 user_id（收藏夹没有对方用户）
        assert!(r.attach().poll, "收藏夹必须能发投票");
        // 即使 self_user_id 完全未知也不能隐藏
        r.self_user_id = None;
        assert!(r.attach().poll, "getMe 未回填时收藏夹仍要能发投票");
    }

    /// 私聊投票只给机器人或自己（收藏）；密聊不能发清单。
    #[test]
    fn poll_and_checklist_follow_chat_type() {
        let store = MembershipStore::default();
        let mut private = chat(ChatKind::Private);
        private.user_id = Some(42);
        private.permissions = writer();

        let mut r = rights(&private, &store);
        assert!(!r.attach().poll, "普通私聊不能发投票");
        r.peer_is_bot = true;
        assert!(r.attach().poll, "对方是机器人时允许投票");

        let mut secret = chat(ChatKind::Secret);
        secret.permissions = writer();
        let r = rights(&secret, &store);
        assert!(!r.attach().checklist, "密聊不能发清单");
    }

    /// 编辑消息时只允许换媒体：投票 / 清单 / 名片 / 位置都不出现。
    #[test]
    fn editing_hides_non_media_entries() {
        let (item, store) = group_chat(
            json!({ "@type": "chatMemberStatusCreator", "is_member": true }),
            writer(),
        );
        let mut r = rights(&item, &store);
        r.editing = true;
        let attach = r.attach();
        assert!(attach.photo && attach.file && attach.music);
        assert!(!attach.poll && !attach.checklist && !attach.contact && !attach.location);
    }

    /// 权限对象缺失（旧 TDLib / 私有字段未下发）时按「未知放开」，不误伤入口。
    #[test]
    fn unknown_permissions_are_permissive() {
        let (item, store) = group_chat(
            json!({ "@type": "chatMemberStatusMember" }),
            ChatPermissions::default(),
        );
        let r = rights(&item, &store);
        assert!(r.attach().any());
        assert!(r.can_send_messages());
    }

    /// 既不能发基本消息、也不能发任何媒体的普通成员：附件菜单一项都不显示（曲别针按钮应隐藏）。
    #[test]
    fn fully_restricted_member_has_no_entries() {
        // 名片 / 位置跟随 can_send_basic_messages：这里连它一起禁掉，
        // 才能得到「菜单为空」的结论（只禁媒体、放开基本消息时名片仍应可用）。
        // 注意：None（未知）按「放开」处理（perms[cap] !== false 语义）
        // 所以要真正验证「什么都发不了」，必须把每一位都显式置 false。
        let banned = ChatPermissions {
            can_send_basic_messages: Some(false),
            can_send_photos: Some(false),
            can_send_videos: Some(false),
            can_send_documents: Some(false),
            can_send_audios: Some(false),
            can_send_polls: Some(false),
            can_send_other_messages: Some(false),
            can_react_to_messages: Some(false),
        };
        let (item, store) = group_chat(json!({ "@type": "chatMemberStatusMember" }), banned);
        let r = rights(&item, &store);
        assert!(!r.attach().photo && !r.attach().contact && !r.attach().location);
        assert!(!r.attach().any(), "一项都不允许时菜单应为空");
        assert!(!r.can_send_messages());
    }

    /// 编辑入口的判定（允许 / 拒绝两侧）：TDLib 明确结果优先，未知时只对自己的消息乐观放行。
    #[test]
    fn edit_entry_follows_tdlib_property_with_own_message_fallback() {
        let allowed = MessageProps {
            can_be_edited: Some(true),
            ..Default::default()
        };
        assert!(allowed.can_edit(true));
        assert!(allowed.can_edit(false), "群里管理员能编辑别人的消息");

        let denied = MessageProps {
            can_be_edited: Some(false),
            ..Default::default()
        };
        assert!(
            !denied.can_edit(true),
            "TDLib 明确拒绝时自己的消息也不能编辑"
        );
        assert!(!denied.can_edit(false));

        // 属性还没回来：自己的消息乐观放行，别人的消息不画入口（V1 拒绝侧）。
        let unknown = MessageProps::default();
        assert!(unknown.can_edit(true));
        assert!(!unknown.can_edit(false));

        // can_be_edited 必须真的从 JSON 解析出来，否则只剩乐观分支。
        let parsed = MessageProps::from_json(&json!({
            "@type": "messageProperties",
            "can_be_edited": false
        }));
        assert_eq!(parsed.can_be_edited, Some(false));
        assert!(!parsed.can_edit(true));
        // 换媒体另有独立位（editMessageMedia）；未知时按允许处理。
        assert!(MessageProps::default().can_edit_media());
        let no_media = MessageProps::from_json(&json!({
            "@type": "messageProperties",
            "can_edit_media": false
        }));
        assert_eq!(no_media.can_edit_media, Some(false));
        assert!(!no_media.can_edit_media());
    }

    /// 会话级排除：收藏夹 / 密聊不给编辑入口，其余会话按 TDLib 位判定。
    #[test]
    fn chat_kinds_without_message_edit() {
        use crate::store::models::ChatKind;
        assert!(!chat_allows_message_edit(ChatKind::Saved));
        assert!(!chat_allows_message_edit(ChatKind::Secret));
        assert!(chat_allows_message_edit(ChatKind::Private));
        assert!(chat_allows_message_edit(ChatKind::Group));
    }
}
