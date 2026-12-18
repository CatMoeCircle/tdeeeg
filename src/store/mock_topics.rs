//! 话题演示数据（--features demo / 单元测试）。
//!
//! 四种演示会话覆盖三种话题布局与频道私信群组：
//! - 1201 list 布局：对话列表里展开话题面板；
//! - 1202 tag 布局：对话页左侧话题图标栏；
//! - 1203 sidebar 布局：对话页右侧话题侧边栏；
//! - 1204 频道私信群：话题是与各用户的私信会话。
//! 文案全部虚构，不含真实账号信息。

use super::models::{ChatItem, ChatKind, MessageView};
use super::topics::{TopicId, TopicItem, TopicMode, TopicPreview, DEFAULT_TOPIC_COLOR};

/// 示例构建里带话题的会话：(chat_id, 布局, 是否频道私信)。
pub const DEMO_TOPIC_CHATS: &[(i64, TopicMode, bool)] = &[
    (1201, TopicMode::List, false),
    (1202, TopicMode::Tag, false),
    (1203, TopicMode::Sidebar, false),
    (1204, TopicMode::Tag, true),
];

/// 追加到示例对话列表的四条话题演示会话。
///
/// order 必须**低于**置顶演示会话（`mock_chats` 里置顶的最小 order 是 999_000）：
/// `ChatStore::ordered_ids` 只按 order 倒序，TDLib 保证置顶会话的 order 全部更大。
pub fn demo_topic_chats() -> Vec<ChatItem> {
    vec![
        ChatItem {
            id: 1201,
            supergroup_id: Some(9001),
            title: "设计话题组".to_owned(),
            last_message: "版本 12.1 已发布，桌面端支持话题分组了。".to_owned(),
            unread: 3,
            order: 998_900,
            kind: ChatKind::Group,
            is_forum: true,
            view_as_topics: Some(true),
            sender: Some("栗子".to_owned()),
            accent: 4,
            time_text: "14:20".to_owned(),
            ..Default::default()
        },
        ChatItem {
            id: 1202,
            supergroup_id: Some(9002),
            title: "前端话题组".to_owned(),
            last_message: "新版图标已经上传到设计稿。".to_owned(),
            order: 998_800,
            kind: ChatKind::Group,
            is_forum: true,
            // 演示：频道 / 群自己的 emoji 状态（名称后的自定义 emoji）。
            emoji_status: Some(900_002),
            view_as_topics: Some(false),
            sender: Some("阿泽".to_owned()),
            accent: 2,
            time_text: "14:05".to_owned(),
            ..Default::default()
        },
        ChatItem {
            id: 1203,
            supergroup_id: Some(9003),
            title: "产品话题组".to_owned(),
            last_message: "希望能支持快捷键自定义。".to_owned(),
            unread: 5,
            order: 998_700,
            kind: ChatKind::Group,
            is_forum: true,
            // 演示：机构认证 emoji（名称前，替代蓝 V；纹理就绪前退回蓝 V）。
            verification_icon: Some(900_001),
            verified: true,
            view_as_topics: Some(false),
            sender: Some("Kevin".to_owned()),
            accent: 6,
            time_text: "13:40".to_owned(),
            ..Default::default()
        },
        ChatItem {
            id: 1204,
            supergroup_id: Some(9004),
            title: "频道私信".to_owned(),
            last_message: "需求文档我更新到最新版本了。".to_owned(),
            unread: 2,
            order: 998_600,
            kind: ChatKind::Group,
            view_as_topics: Some(false),
            // 演示：频道私信群 → 名称后的 DIRECT 灰标。
            is_direct_messages_group: true,
            accent: 1,
            time_text: "13:15".to_owned(),
            ..Default::default()
        },
    ]
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn preview(date: i64, sender: &str, text: &str, outgoing: bool) -> TopicPreview {
    TopicPreview {
        date,
        text: text.to_owned(),
        outgoing,
        sender_name: sender.to_owned(),
        sender_photo: None,
    }
}

/// 某个示例会话的话题列表（论坛话题 / 频道私信话题）。
pub fn demo_topic_items(chat_id: i64, is_dm: bool) -> Vec<TopicItem> {
    let base = now();
    if is_dm {
        let people = [
            ("阿泽", 3, "需求文档我更新到最新版本了。"),
            ("栗子", 0, "收到，晚上一起过一遍。"),
            ("Kevin", 1, "CI 缓存清掉之后快多了。"),
            ("Mia", 0, "周报模板换成新的了。"),
        ];
        return people
            .iter()
            .enumerate()
            .map(|(index, (name, unread, text))| TopicItem {
                id: TopicId::DirectMessages(120_401 + index as i64),
                title: (*name).to_owned(),
                is_general: false,
                closed: false,
                pinned: false,
                icon_color: DEFAULT_TOPIC_COLOR,
                custom_emoji_id: 0,
                sender_id: 9_000 + index as i64,
                deleted: false,
                icon_emoji: None,
                muted: chat_id == 1201,
                accent: (index as u8 * 2) % 7,
                photo: None,
                unread: *unread,
                order: 100 - index as i64,
                preview: Some(preview(base - index as i64 * 900, name, text, index == 1)),
            })
            .collect();
    }
    let topics = [
        (
            120_101,
            "公告",
            0x6F_B9_F0,
            2,
            true,
            "发布公告",
            "版本 12.1 已发布，桌面端支持话题分组了。",
        ),
        (
            120_102,
            "视觉规范",
            0xCB_86_DB,
            0,
            true,
            "栗子",
            "新版图标已经上传到设计稿。",
        ),
        (
            120_103,
            "需求收集",
            0xFF_D6_7E,
            5,
            false,
            "阿泽",
            "希望能支持快捷键自定义。",
        ),
        (
            120_104,
            "Bug 反馈",
            0xFB_6F_5F,
            0,
            false,
            "Kevin",
            "点开话题后返回按钮没反应。",
        ),
        (
            120_105,
            "闲聊",
            0x8E_EE_98,
            0,
            false,
            "Mia",
            "今天天气不错，出去走走？",
        ),
        (
            120_106,
            "General",
            0x6F_B9_F0,
            0,
            true,
            "Mia",
            "General 话题：群组公告与综合讨论。",
        ),
    ];
    let _ = chat_id;
    topics
        .iter()
        .enumerate()
        .map(
            |(index, (id, name, color, unread, pinned, sender, text))| TopicItem {
                id: TopicId::Forum(*id),
                title: (*name).to_owned(),
                is_general: *id == 120_106,
                closed: false,
                pinned: *pinned,
                icon_color: *color,
                custom_emoji_id: 0,
                icon_emoji: match *id {
                    120_101 => Some("📢".to_owned()),
                    120_102 => Some("🎨".to_owned()),
                    120_103 => Some("📝".to_owned()),
                    120_104 => Some("🐛".to_owned()),
                    120_105 => Some("☕".to_owned()),
                    _ => None,
                },
                muted: chat_id == 1201,
                sender_id: 0,
                deleted: false,
                accent: (index as u8) % 7,
                photo: None,
                unread: *unread,
                order: 200 - index as i64,
                preview: Some(preview(base - index as i64 * 1200, sender, text, false)),
            },
        )
        .collect()
}

/// 话题详情里的消息（示例构建）：先复用会话消息。
pub fn mock_topic_messages(chat_id: i64, _topic_id: TopicId) -> Vec<MessageView> {
    super::mock::mock_messages(chat_id)
}
