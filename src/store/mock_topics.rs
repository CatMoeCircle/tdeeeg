//! 话题演示数据（--features demo）。
//!
//! 四个测试会话覆盖三种话题布局与频道私信群组：
//! - 1201 list 布局：对话列表里展开话题面板；
//! - 1202 tag 布局：对话页左侧话题图标栏；
//! - 1203 sidebar 布局：对话页右侧话题侧边栏；
//! - 1204 频道私信群：话题是与各访客的私信会话。
//! 全部文案为测试占位，不含真实账号信息。

use super::models::{ChatItem, ChatKind, MessageView};
use super::topics::{TopicId, TopicItem, TopicMode, TopicPreview, DEFAULT_TOPIC_COLOR};

/// 示例构建里带话题的测试会话：(chat_id, 布局, 是否频道私信)。
pub const DEMO_TOPIC_CHATS: &[(i64, TopicMode, bool)] = &[
    (1201, TopicMode::List, false),
    (1202, TopicMode::Tag, false),
    (1203, TopicMode::Sidebar, false),
    (1204, TopicMode::Tag, true),
];

/// 追加到示例对话列表的四条话题测试会话。
///
/// 四个会话都会进入「官方频道」测试目录分组；主列表 order 低于普通目录会话。
pub fn demo_topic_chats() -> Vec<ChatItem> {
    let mut items = vec![
        ChatItem {
            id: 1201,
            supergroup_id: Some(9001),
            title: "话题群 · 列表模式".to_owned(),
            last_message: "【话题】列表模式：话题在对话列表展开".to_owned(),
            unread: 3,
            order: 1_900_000,
            kind: ChatKind::Group,
            is_forum: true,
            view_as_topics: Some(true),
            sender: Some("测试用户D".to_owned()),
            accent: 4,
            time_text: "14:20".to_owned(),
            ..Default::default()
        },
        ChatItem {
            id: 1202,
            supergroup_id: Some(9002),
            title: "话题群 · 标签栏模式".to_owned(),
            last_message: "【话题】标签栏模式：对话页显示话题标签栏".to_owned(),
            unread: 5,
            order: 1_899_000,
            kind: ChatKind::Group,
            is_forum: true,
            view_as_topics: Some(false),
            sender: Some("测试用户C".to_owned()),
            accent: 2,
            time_text: "14:05".to_owned(),
            ..Default::default()
        },
        ChatItem {
            id: 1203,
            supergroup_id: Some(9003),
            title: "话题群 · 侧边栏模式".to_owned(),
            last_message: "【话题】侧边栏模式：对话页右侧显示话题侧边栏".to_owned(),
            order: 1_898_000,
            kind: ChatKind::Group,
            is_forum: true,
            view_as_topics: Some(false),
            sender: Some("测试用户B".to_owned()),
            accent: 3,
            time_text: "13:40".to_owned(),
            ..Default::default()
        },
        ChatItem {
            id: 1204,
            supergroup_id: Some(9004),
            title: "直通消息 · 频道私信".to_owned(),
            last_message: "【直通消息】访客用户A 发来的私信话题".to_owned(),
            unread: 2,
            order: 1_897_000,
            kind: ChatKind::Group,
            view_as_topics: Some(false),
            // 演示：频道私信群 → 名称后的 DIRECT 灰标。
            is_direct_messages_group: true,
            accent: 1,
            time_text: "13:15".to_owned(),
            ..Default::default()
        },
    ];
    for (index, item) in items.iter_mut().enumerate() {
        item.set_folder_position(
            crate::data::chat_list::DEMO_OFFICIAL_CHANNELS_FOLDER_ID,
            400_000 - index as i64 * 1_000,
            false,
        );
    }
    items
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

/// 某个示例会话的话题列表（论坛话题 / 频道访客私信话题）。
pub fn demo_topic_items(chat_id: i64, is_dm: bool) -> Vec<TopicItem> {
    let base = now();
    if is_dm {
        let people = [
            ("访客用户A", 2, "【私信话题】给频道管理员的测试消息"),
            ("访客用户B", 0, "【私信话题】已回复的测试消息"),
            ("访客用户C", 1, "【私信话题】等待回复的测试消息"),
            ("访客用户D", 0, "【私信话题】已注销访客的历史话题"),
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
                deleted: index == 3,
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
            false,
            "测试用户D",
            "【话题】置顶公告：全部消息展示目录已更新",
        ),
        (
            120_102,
            "需求讨论",
            0xCB_86_DB,
            0,
            true,
            false,
            "测试用户C",
            "【话题】需求讨论：测试消息",
        ),
        (
            120_103,
            "问题反馈",
            0xFF_D6_7E,
            5,
            false,
            false,
            "测试用户B",
            "【话题】问题反馈：测试消息",
        ),
        (
            120_104,
            "已关闭话题",
            0xFB_6F_5F,
            0,
            false,
            true,
            "测试用户A",
            "【话题】该话题已关闭",
        ),
        (
            120_105,
            "闲聊",
            0x8E_EE_98,
            0,
            false,
            false,
            "测试用户E",
            "【话题】闲聊：测试消息",
        ),
        (
            120_106,
            "General",
            0x6F_B9_F0,
            0,
            false,
            false,
            "测试用户F",
            "【话题】General 综合讨论",
        ),
    ];
    let _ = chat_id;
    topics
        .iter()
        .enumerate()
        .map(
            |(index, (id, name, color, unread, pinned, closed, sender, text))| TopicItem {
                id: TopicId::Forum(*id),
                title: (*name).to_owned(),
                is_general: *id == 120_106,
                closed: *closed,
                pinned: *pinned,
                icon_color: *color,
                custom_emoji_id: 0,
                icon_emoji: match *id {
                    120_101 => Some("📢".to_owned()),
                    120_102 => Some("📝".to_owned()),
                    120_103 => Some("🐛".to_owned()),
                    120_104 => Some("🔒".to_owned()),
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

/// 话题详情里的消息（示例构建）：复用会话消息。
pub fn mock_topic_messages(chat_id: i64, _topic_id: TopicId) -> Vec<MessageView> {
    super::mock::mock_messages(chat_id)
}
