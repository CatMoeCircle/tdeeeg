//! 话题（论坛话题 / 频道私信话题）的展示数据与「话题布局」判定。
//!
//! 本模块只放**纯数据 + 纯函数**（JSON 形状解析、排序、模式判定），不依赖 egui、不依赖
//! TDLib 运行时，也不查用户/会话表：展示名、头像、未读这些需要运行时资料的部分由
//! `src/app/topics.rs` 在解析时补齐（那里能拿到 `users` / `chats`）。
//!
//! 三种话题布局：
//! - **list**：`chat.view_as_topics == true`，话题在对话列表里展开（对话页不放话题栏）；
//! - **tag**：普通论坛布局，话题栏在对话页（左侧图标栏 / 顶部 / 底部胶囊，可切换）；
//! - **sidebar**：TDLib 1.8.70 新增的右侧话题侧边栏（对话页右上角按钮开关）。

use serde_json::Value;

use super::membership::SupergroupInfo;
use super::models::{int_at, int_field, AvatarPhoto};

/// 话题在会话页的展示形态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TopicMode {
    /// 普通会话：没有话题栏。
    #[default]
    None,
    /// 话题在对话列表里展示（`chat.view_as_topics === true`）→ 对话页没有话题栏。
    List,
    /// 话题标签栏（对话页左侧 / 顶部 / 底部的分组栏）。
    Tag,
    /// 话题侧边栏（TDLib 1.8.70 `supergroup.has_forum_sidebar`）。
    Sidebar,
}

impl TopicMode {
    /// 是否需要在对话页画话题栏（tag / sidebar 都算；list 在对话列表里）。
    pub fn shows_bar(self) -> bool {
        matches!(self, Self::Tag | Self::Sidebar)
    }

    pub fn is_none(self) -> bool {
        self == Self::None
    }
}

/// 单个会话的话题展示信息（按 chat 缓存；supergroup 字段变化时失效重判）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TopicModeInfo {
    pub mode: TopicMode,
    /// 频道私信群（`supergroup.is_direct_messages_group`）：话题是与各用户的私信会话。
    pub is_direct_messages: bool,
    /// 话题机器人私聊（TDLib 1.8.70 `userTypeBot.has_topics`；当前版本未接入，恒 false）。
    pub is_bot_chat: bool,
    /// 机器人允许用户在该对话里新建话题（`allows_users_to_create_topics`）。
    pub bot_allows_create_topics: bool,
}

impl TopicModeInfo {
    pub fn none() -> Self {
        Self::default()
    }

    /// 是否需要在对话页显示「选择一个话题」的发送占位（受管理的频道私信群、未选话题时）。
    pub fn dm_needs_topic(&self) -> bool {
        self.is_direct_messages && self.mode == TopicMode::Tag
    }
}

/// 由 `chat.view_as_topics` + `supergroup` 的论坛字段判定展示形态。
///
/// 1. 私信群：只有「受管理」（`is_administered_direct_messages_group`）才显示标签栏；
/// 2. 论坛群：`view_as_topics == true` → 对话列表；否则侧边栏标记优先于标签栏；
/// 3. 其余会话没有话题。
pub fn resolve_mode(
    view_as_topics: Option<bool>,
    supergroup: Option<&SupergroupInfo>,
) -> TopicModeInfo {
    let Some(supergroup) = supergroup else {
        return TopicModeInfo::none();
    };
    if supergroup.is_direct_messages_group {
        return TopicModeInfo {
            mode: if supergroup.is_administered_direct_messages_group {
                TopicMode::Tag
            } else {
                TopicMode::None
            },
            is_direct_messages: true,
            ..TopicModeInfo::default()
        };
    }
    if !supergroup.is_forum {
        return TopicModeInfo::none();
    }
    // 侧边栏 > 标签栏（TDLib 保证 has_forum_tabs / has_forum_sidebar 互斥）。
    let mode = if view_as_topics == Some(true) {
        TopicMode::List
    } else if supergroup.has_forum_sidebar {
        TopicMode::Sidebar
    } else {
        TopicMode::Tag
    };
    TopicModeInfo {
        mode,
        ..TopicModeInfo::default()
    }
}

/// 话题 id：论坛话题（int32）/ 频道私信话题（int53）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TopicId {
    Forum(i32),
    DirectMessages(i64),
}

impl Default for TopicId {
    fn default() -> Self {
        Self::Forum(0)
    }
}

impl TopicId {
    pub fn forum(self) -> Option<i32> {
        match self {
            Self::Forum(id) => Some(id),
            Self::DirectMessages(_) => None,
        }
    }

    pub fn direct_messages(self) -> Option<i64> {
        match self {
            Self::Forum(_) => None,
            Self::DirectMessages(id) => Some(id),
        }
    }

    pub fn is_direct_messages(self) -> bool {
        matches!(self, Self::DirectMessages(_))
    }

    /// 日志 / 调试用短标识。
    pub fn short(self) -> String {
        match self {
            Self::Forum(id) => format!("#{id}"),
            Self::DirectMessages(id) => format!("dm:{id}"),
        }
    }
}

/// 「某个会话里的某个话题」。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TopicRef {
    pub chat_id: i64,
    pub id: TopicId,
}

/// 话题最后一条消息的预览（发送者名 / 头像由 App 解析时补齐）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TopicPreview {
    /// Unix 秒。
    pub date: i64,
    /// 正文摘要：正文 → caption → `[类型]`（`store::models::content_text`）。
    pub text: String,
    /// 最后一条是自己发的（预览行加「你：」前缀）。
    pub outgoing: bool,
    /// 发送者展示名（群内以频道身份发送时是频道名）。
    pub sender_name: String,
    /// 发送者头像（用户 / 频道）；没有时退回首字母色块。
    pub sender_photo: Option<AvatarPhoto>,
}

/// 话题列表里的一行（论坛话题 / 频道私信话题共用一套展示结构）。
///
/// 论坛话题：`icon_color` + `custom_emoji_id` 画方形话题头像；
/// 频道私信话题：`photo` + `accent` 画对方头像（`deleted` 时画幽灵占位）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TopicItem {
    pub id: TopicId,
    pub title: String,
    /// 论坛群的 General 话题：头像画「#」而不是首字母。
    pub is_general: bool,
    /// 已关闭的论坛话题（标题后追加「[已关闭]」）。
    pub closed: bool,
    /// 论坛话题的置顶（话题列表里排在最前）。
    pub pinned: bool,
    /// 论坛话题图标底色（TDLib `forumTopicIcon.color`，0xRRGGBB）。
    pub icon_color: i32,
    /// 论坛话题图标里的自定义 emoji id（0 = 没有，退回首字母）。
    pub custom_emoji_id: i64,
    /// 演示 / 兜底用的 emoji 图标（真实 TDLib 走 custom_emoji_id；demo 用系统 emoji 贴图）。
    pub icon_emoji: Option<String>,
    /// 所属会话静音：未读角标画灰色。
    pub muted: bool,
    /// 频道私信：对方的用户 id（用于点开资料 / 发送者解析）。
    pub sender_id: i64,
    /// 频道私信：对方是否已注销（头像画幽灵，标题「已注销账户」）。
    pub deleted: bool,
    /// 频道私信：头像渐变下标。
    pub accent: u8,
    /// 频道私信：对方头像。
    pub photo: Option<AvatarPhoto>,
    pub unread: i32,
    /// TDLib `order`（十进制字符串；频道私信话题按它降序）。
    pub order: i64,
    pub preview: Option<TopicPreview>,
}

impl TopicItem {
    pub fn is_direct_messages(&self) -> bool {
        self.id.is_direct_messages()
    }

    /// 话题列表里稳定排序用的 key：置顶 → order 降序 → id。
    pub fn sort_key(&self) -> (bool, i64, i64) {
        let tie = match self.id {
            TopicId::Forum(id) => id as i64,
            TopicId::DirectMessages(id) => id,
        };
        (!self.pinned, -self.order, tie)
    }
}

/// 按 TDLib 约定排序：置顶在前、`order` 降序（论坛话题与频道私信话题共用）。
pub fn sort_topics(items: &mut [TopicItem]) {
    items.sort_by_key(TopicItem::sort_key);
}

/// 从 `forumTopic.info.forum_topic_id` 取 id。
pub fn forum_topic_id(value: &Value) -> Option<i32> {
    int_at(value, "/info/forum_topic_id")
        .or_else(|| int_field(value, "forum_topic_id"))
        .map(|id| id.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
        .filter(|id| *id != 0)
}

/// 从 `directMessagesChatTopic.id` 取 id。
pub fn direct_messages_topic_id(value: &Value) -> Option<i64> {
    int_field(value, "id").filter(|id| *id != 0)
}

/// `forumTopicIcon.color`（0xRRGGBB；缺省用 Telegram 默认蓝）。
pub fn forum_topic_color(value: &Value) -> i32 {
    int_at(value, "/info/icon/color")
        .or_else(|| int_field(value, "color"))
        .map(|color| color as i32)
        .unwrap_or(DEFAULT_TOPIC_COLOR)
}

/// `forumTopicIcon.custom_emoji_id`。
pub fn forum_topic_custom_emoji(value: &Value) -> i64 {
    int_at(value, "/info/icon/custom_emoji_id")
        .or_else(|| int_field(value, "custom_emoji_id"))
        .unwrap_or(0)
}

/// Telegram 论坛话题色板的默认色（`0x6FB9F0`）。
pub const DEFAULT_TOPIC_COLOR: i32 = 0x6F_B9_F0;

/// 话题名首字母（方形头像里的占位字形；空名用 `#`）。
pub fn topic_initial(name: &str) -> String {
    name.chars()
        .find(|ch| !ch.is_whitespace())
        .map(|ch| ch.to_uppercase().to_string())
        .unwrap_or_else(|| "#".to_owned())
}

/// 话题行的时间戳（`last_message.date`；没有消息时为 0）。
pub fn last_message_date(value: &Value) -> i64 {
    value
        .get("last_message")
        .and_then(|message| int_field(message, "date"))
        .unwrap_or(0)
}

/// 话题最后一条消息的「发送者 user id / 频道 chat id / 是否自己发」。
pub fn last_message_sender(message: &Value) -> (i64, i64, bool) {
    let outgoing = message
        .get("is_outgoing")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let sender = message.get("sender_id");
    let user_id = sender
        .and_then(|value| {
            if value.get("@type").and_then(Value::as_str) == Some("messageSenderUser") {
                int_field(value, "user_id")
            } else {
                None
            }
        })
        .unwrap_or(0);
    let chat_id = sender
        .and_then(|value| {
            if value.get("@type").and_then(Value::as_str) == Some("messageSenderChat") {
                int_field(value, "chat_id")
            } else {
                None
            }
        })
        .unwrap_or(0);
    (user_id, chat_id, outgoing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supergroup(is_forum: bool, tabs: bool, sidebar: bool) -> SupergroupInfo {
        SupergroupInfo {
            is_forum,
            has_forum_tabs: tabs,
            has_forum_sidebar: sidebar,
            ..SupergroupInfo::default()
        }
    }

    #[test]
    fn forum_layout_priority() {
        // 对话列表模式优先于侧边栏 / 标签栏。
        assert_eq!(
            resolve_mode(Some(true), Some(&supergroup(true, false, true))).mode,
            TopicMode::List
        );
        // 侧边栏优先于标签栏。
        assert_eq!(
            resolve_mode(Some(false), Some(&supergroup(true, true, true))).mode,
            TopicMode::Sidebar
        );
        // 只有 has_forum_tabs（或都没开）→ 标签栏。
        assert_eq!(
            resolve_mode(None, Some(&supergroup(true, true, false))).mode,
            TopicMode::Tag
        );
        assert_eq!(
            resolve_mode(Some(false), Some(&supergroup(true, false, false))).mode,
            TopicMode::Tag
        );
        // 非论坛群没有话题栏。
        assert_eq!(
            resolve_mode(None, Some(&supergroup(false, false, false))).mode,
            TopicMode::None
        );
    }

    #[test]
    fn direct_messages_group_needs_admin() {
        let mut sg = SupergroupInfo {
            is_direct_messages_group: true,
            ..SupergroupInfo::default()
        };
        let info = resolve_mode(None, Some(&sg));
        assert_eq!(info.mode, TopicMode::None);
        assert!(info.is_direct_messages);
        sg.is_administered_direct_messages_group = true;
        let info = resolve_mode(None, Some(&sg));
        assert_eq!(info.mode, TopicMode::Tag);
        assert!(info.is_direct_messages);
        assert!(info.dm_needs_topic());
    }

    #[test]
    fn topics_sort_pinned_then_order() {
        let item = |id: i32, pinned: bool, order: i64| TopicItem {
            id: TopicId::Forum(id),
            pinned,
            order,
            ..TopicItem::default()
        };
        let mut items = vec![item(1, false, 30), item(2, true, 10), item(3, false, 50)];
        sort_topics(&mut items);
        let ids: Vec<i32> = items.iter().filter_map(|item| item.id.forum()).collect();
        assert_eq!(ids, vec![2, 3, 1]);
    }

    #[test]
    fn parses_forum_topic_identity_and_icon() {
        let value = serde_json::json!({
            "info": {
                "forum_topic_id": 7,
                "name": "Bug reports",
                "icon": { "color": 0xFFD67E, "custom_emoji_id": 0 },
                "is_general": false,
                "is_closed": true
            },
            "order": "12",
            "is_pinned": true,
            "unread_count": 3,
            "last_message": {
                "id": 99,
                "date": 1_700_000_000,
                "is_outgoing": true,
                "sender_id": { "@type": "messageSenderUser", "user_id": 42 },
                "content": { "@type": "messageText", "text": { "text": "hi" } }
            }
        });
        assert_eq!(forum_topic_id(&value), Some(7));
        assert_eq!(forum_topic_color(&value), 0xFFD67E);
        assert_eq!(forum_topic_custom_emoji(&value), 0);
        assert_eq!(last_message_date(&value), 1_700_000_000);
        assert_eq!(
            last_message_sender(value.get("last_message").unwrap()),
            (42, 0, true)
        );
        assert_eq!(topic_initial("bug reports"), "B");
    }
}
