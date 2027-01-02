//! 示例数据：--features demo 使用的主对话列表与消息区内容。
//!
//! 这是界面 / 交互测试目录，不是用户聊天记录：所有标题、昵称、消息、链接、
//! 坐标与号码都是刻意构造的占位内容。主列表覆盖各类会话、频道与群组状态；
//! 会话 1005「全部消息展示」按测试项逐条渲染消息部件，其他会话用于展示
//! 不同会话类型与成员身份下的底栏 / 资料状态。

use std::path::PathBuf;

use super::message::*;
use super::models::{ChatItem, ChatKind, ContactItem, MediaKind, MessageView, SecretChatState};

pub use super::mock_topics::*;

/// demo 回复头 / 名片底纹使用的自定义 emoji id（app/init.rs 注册了本地 TGS 路径）。
const DEMO_REPLY_PATTERN_EMOJI_ID: i64 = 900_008;
/// 名片 demo 指向的虚拟用户 id（与 DEMO_COMMUNITY_ID 同值但属于 users 表）。
const DEMO_CONTACT_CARD_USER_ID: i64 = 7001;
/// 测试机器人的 user id：Bot 命令选择器与内联键盘演示用。
pub const DEMO_WEATHER_BOT_ID: i64 = 3998;

/// 官方频道分组（测试目录）的文件夹位置：全部测试会话都加入这个分组。
fn add_to_test_folder(item: &mut ChatItem, order: i64, pinned: bool) {
    item.set_folder_position(
        crate::data::chat_list::DEMO_OFFICIAL_CHANNELS_FOLDER_ID,
        order,
        pinned,
    );
}

/// 主列表演示会话：本地媒体 + 全部消息展示 + 各种会话类型 / 成员身份测试。
///
/// 除 1101 / 1102 两个本地媒体会话外，其余都会进入「官方频道」测试目录分组。
/// order 由列表顺序统一生成（越靠前越大），folder order 单独递减。
pub fn mock_chats() -> Vec<ChatItem> {
    let two_days_ago = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
        - 2 * 86_400;
    let mut items = vec![
        // 0a. 本地视频：保留原行为，demo 直接读系统「视频」目录，点开就播。
        ChatItem {
            id: 1101,
            title: "本地视频".to_owned(),
            last_message: format!(
                "{} 个视频 · 点开即播",
                scan_media(dirs::video_dir(), VIDEO_EXTS, 24).len()
            ),
            kind: ChatKind::Private,
            pinned: true,
            accent: 2,
            time_text: "LessMinuteAgo".to_owned(),
            media: Some(MediaKind::File),
            ..Default::default()
        },
        // 0b. 本地音乐：保留原行为，demo 直接读系统「音乐」目录。
        ChatItem {
            id: 1102,
            title: "AudioSearchLocal".to_owned(),
            last_message: format!(
                "{} 首音频 · 点开即播",
                scan_media(dirs::audio_dir(), AUDIO_EXTS, 24).len()
            ),
            kind: ChatKind::Private,
            pinned: true,
            accent: 6,
            time_text: "LessMinuteAgo".to_owned(),
            media: Some(MediaKind::File),
            ..Default::default()
        },
        // 00. 全部消息展示：单会话覆盖全部消息部件与排版形态。
        ChatItem {
            id: 1005,
            title: "全部消息展示".to_owned(),
            last_message: "【测试】文本 / 媒体 / 文件 / 互动 / 服务消息全量目录".to_owned(),
            unread: 1,
            kind: ChatKind::Group,
            supergroup_id: Some(5900),
            sender: Some("测试用户C".to_owned()),
            accent: 4,
            pinned: true,
            time_text: "14:32".to_owned(),
            media: Some(MediaKind::Photo),
            ..Default::default()
        },
        // 1. 收藏夹：自己保存的测试消息。
        ChatItem {
            id: 1001,
            title: "收藏夹 · 已保存消息".to_owned(),
            last_message: "【测试】自己发送的收藏消息".to_owned(),
            kind: ChatKind::Saved,
            outgoing: true,
            accent: 4,
            time_text: "14:30".to_owned(),
            media: Some(MediaKind::File),
            ..Default::default()
        },
        // 2. 私聊：普通用户（在线 / 正在输入 / 会员）。
        ChatItem {
            id: 1002,
            title: "私聊 · 普通用户（在线）".to_owned(),
            last_message: "【测试】普通私聊：文字、语音与图片".to_owned(),
            kind: ChatKind::Private,
            user_id: Some(3001),
            online: true,
            typing: true,
            premium: true,
            accent: 3,
            time_text: "14:28".to_owned(),
            ..Default::default()
        },
        // 3. 陌生人：顶部操作栏 + 账号信息卡。
        ChatItem {
            id: 1003,
            title: "陌生人用户".to_owned(),
            last_message: "【测试】陌生人操作栏与账号资料卡".to_owned(),
            unread: 2,
            kind: ChatKind::Private,
            user_id: Some(10150),
            accent: 1,
            time_text: "14:25".to_owned(),
            action_bar: crate::store::models::ChatActionBarInfo::ReportAddBlock {
                can_unarchive: false,
                account_info: Some(crate::store::models::AccountInfoView {
                    registration_month: 1,
                    registration_year: 2024,
                    phone_country_code: "US".to_owned(),
                    last_name_change_date: two_days_ago,
                    last_photo_change_date: two_days_ago,
                }),
            },
            ..Default::default()
        },
        // 4. 已注销账号：底栏显示已注销提示。
        ChatItem {
            id: 1004,
            title: "私聊 · 已注销账号".to_owned(),
            last_message: "【测试】已注销账号底部提示".to_owned(),
            kind: ChatKind::Private,
            deleted: true,
            accent: 0,
            time_text: "14:22".to_owned(),
            ..Default::default()
        },
        // 5. 机器人：命令选择器与内联键盘。
        ChatItem {
            id: 1006,
            title: "机器人 · 命令与内联键盘".to_owned(),
            last_message: "【测试】发送 /help 查看 Bot 命令".to_owned(),
            kind: ChatKind::Bot,
            user_id: Some(DEMO_WEATHER_BOT_ID),
            accent: 2,
            time_text: "14:18".to_owned(),
            ..Default::default()
        },
        // 6. 秘密聊天：端到端加密 + 自动删除计时。
        ChatItem {
            id: 1007,
            title: "秘密聊天 · 端到端加密".to_owned(),
            last_message: "【测试】秘密聊天与自动删除".to_owned(),
            kind: ChatKind::Secret,
            secret_chat_state: SecretChatState::Ready,
            message_auto_delete_time: 30,
            accent: 5,
            time_text: "14:15".to_owned(),
            ..Default::default()
        },
        // 7. 普通群组：成员身份（basicGroup）。
        ChatItem {
            id: 1008,
            title: "普通群组 · 成员".to_owned(),
            last_message: "【测试】普通群成员发送消息".to_owned(),
            unread: 3,
            kind: ChatKind::Group,
            basic_group_id: Some(5002),
            sender: Some("测试用户B".to_owned()),
            accent: 2,
            time_text: "14:12".to_owned(),
            ..Default::default()
        },
        // 8. 普通群组：自己创建（basicGroup 创建者）。
        ChatItem {
            id: 1009,
            title: "普通群组 · 我创建的".to_owned(),
            last_message: "【测试】群主可管理群组".to_owned(),
            kind: ChatKind::Group,
            basic_group_id: Some(5003),
            sender: Some("测试用户C".to_owned()),
            accent: 6,
            time_text: "14:10".to_owned(),
            ..Default::default()
        },
        // 9. 超级群组：我是群主（Creator）。
        ChatItem {
            id: 1010,
            title: "超级群组 · 我是群主".to_owned(),
            last_message: "【测试】超级群主与管理员标签".to_owned(),
            unread: 3,
            kind: ChatKind::Group,
            supergroup_id: Some(5004),
            sender: Some("测试管理员".to_owned()),
            accent: 1,
            time_text: "14:08".to_owned(),
            ..Default::default()
        },
        // 10. 超级群组：我是管理员（Administrator）。
        ChatItem {
            id: 1011,
            title: "群组 · 我是管理员".to_owned(),
            last_message: "【测试】管理员权限与成员标签".to_owned(),
            kind: ChatKind::Group,
            supergroup_id: Some(5005),
            sender: Some("测试成员".to_owned()),
            accent: 4,
            time_text: "14:06".to_owned(),
            ..Default::default()
        },
        // 11. 频道：已订阅（只读，底栏显示静音操作）。
        ChatItem {
            id: 1012,
            title: "频道 · 已订阅（只读）".to_owned(),
            last_message: "【测试】已订阅频道显示只读底栏".to_owned(),
            unread: 8,
            kind: ChatKind::Channel,
            supergroup_id: Some(5006),
            verified: true,
            accent: 5,
            time_text: "14:04".to_owned(),
            media: Some(MediaKind::Link),
            ..Default::default()
        },
        // 12. 频道：未订阅（公开频道，底栏显示 JOIN）。
        ChatItem {
            id: 1013,
            title: "频道 · 未订阅（可加入）".to_owned(),
            last_message: "【测试】未订阅频道显示 JOIN 底栏".to_owned(),
            kind: ChatKind::Channel,
            supergroup_id: Some(5007),
            verified: true,
            accent: 2,
            time_text: "14:02".to_owned(),
            ..Default::default()
        },
        // 13. 频道：需管理员批准才能加入（JOIN BY REQUEST）。
        ChatItem {
            id: 1014,
            title: "频道 · 需申请加入".to_owned(),
            last_message: "【测试】加入需管理员批准".to_owned(),
            kind: ChatKind::Channel,
            supergroup_id: Some(5008),
            accent: 3,
            time_text: "14:00".to_owned(),
            ..Default::default()
        },
        // 14. 频道：自己创建（Creator）。
        ChatItem {
            id: 1015,
            title: "频道 · 我创建的（创建者）".to_owned(),
            last_message: "【测试】自建频道可发布消息".to_owned(),
            kind: ChatKind::Channel,
            supergroup_id: Some(5009),
            verified: true,
            accent: 7,
            time_text: "13:58".to_owned(),
            ..Default::default()
        },
        // 15. 频道：关联讨论组（创建者）。
        ChatItem {
            id: 1016,
            title: "频道 · 已关联讨论组（创建者）".to_owned(),
            last_message: "【测试】频道关联讨论组与评论区".to_owned(),
            kind: ChatKind::Channel,
            supergroup_id: Some(5010),
            verified: true,
            accent: 0,
            time_text: "13:56".to_owned(),
            ..Default::default()
        },
        // 16. 讨论组：关联频道（群主）。
        ChatItem {
            id: 1017,
            title: "讨论组 · 关联频道（群主）".to_owned(),
            last_message: "【测试】关联讨论组的群主身份".to_owned(),
            kind: ChatKind::Group,
            supergroup_id: Some(5011),
            sender: Some("测试管理员".to_owned()),
            accent: 6,
            time_text: "13:54".to_owned(),
            ..Default::default()
        },
        // 17. 频道：开启直通消息（频道私信入口）。
        ChatItem {
            id: 1018,
            title: "频道 · 开启直通消息".to_owned(),
            last_message: "【测试】频道直通消息入口".to_owned(),
            kind: ChatKind::Channel,
            supergroup_id: Some(5012),
            verified: true,
            accent: 3,
            time_text: "13:52".to_owned(),
            ..Default::default()
        },
        // 18. 私聊：已屏蔽用户（底栏显示取消屏蔽）。
        ChatItem {
            id: 1019,
            title: "私聊 · 已屏蔽用户".to_owned(),
            last_message: "【测试】已屏蔽用户底栏".to_owned(),
            kind: ChatKind::Private,
            user_id: Some(3007),
            blocked: true,
            accent: 2,
            time_text: "13:50".to_owned(),
            ..Default::default()
        },
    ];
    for (index, item) in items.iter_mut().enumerate() {
        item.order = 2_000_000 - index as i64 * 1_000;
        if item.id != 1101 && item.id != 1102 {
            add_to_test_folder(item, 500_000 - index as i64 * 1_000, item.id == 1005);
        }
    }
    items
}

/// 归档列表演示会话：4 条，全部 archived: true，通用测试内容。
pub fn mock_archived_chats() -> Vec<ChatItem> {
    vec![
        ChatItem {
            id: 2001,
            title: "归档 · 群组消息".to_owned(),
            last_message: "【测试】已归档的群组会话".to_owned(),
            unread: 2,
            order: 800_000,
            kind: ChatKind::Group,
            sender: Some("测试用户A".to_owned()),
            accent: 2,
            time_text: "11/06".to_owned(),
            media: Some(MediaKind::Photo),
            archived: true,
            ..Default::default()
        },
        ChatItem {
            id: 2002,
            title: "归档 · 已静音频道".to_owned(),
            last_message: "【测试】已归档的频道会话".to_owned(),
            unread: 24,
            order: 799_000,
            kind: ChatKind::Channel,
            verified: true,
            muted: true,
            accent: 5,
            time_text: "11/05".to_owned(),
            media: Some(MediaKind::Link),
            archived: true,
            ..Default::default()
        },
        ChatItem {
            id: 2003,
            title: "归档 · 机器人提醒".to_owned(),
            last_message: "【测试】已归档的机器人会话".to_owned(),
            order: 798_000,
            kind: ChatKind::Bot,
            accent: 0,
            time_text: "11/04".to_owned(),
            archived: true,
            ..Default::default()
        },
        ChatItem {
            id: 2004,
            title: "归档 · 私聊".to_owned(),
            last_message: "【测试】已归档的私聊会话".to_owned(),
            order: 797_000,
            kind: ChatKind::Private,
            muted: true,
            outgoing: true,
            accent: 6,
            time_text: "11/03".to_owned(),
            media: Some(MediaKind::Voice),
            archived: true,
            ..Default::default()
        },
    ]
}

/// 联系人演示数据：通用测试用户，覆盖在线 / 最近在线 / 离线与无用户名。
pub fn mock_contacts() -> Vec<ContactItem> {
    const MUTUAL: &[i64] = &[3001, 3003, 3005, 3006, 3009, 3010, 3012, 3014];
    let mut contacts = vec![
        contact(3001, "测试用户A", Some("demo_user_a"), 3, true, "Online"),
        contact(
            3002,
            "测试用户B",
            Some("demo_user_b"),
            6,
            false,
            "最近在线 2 小时前",
        ),
        contact(3003, "测试用户C", Some("demo_user_c"), 1, true, "Online"),
        contact(
            3004,
            "测试用户D",
            Some("demo_user_d"),
            0,
            false,
            "own.legacy.offline",
        ),
        contact(
            3005,
            "测试用户E",
            Some("demo_user_e"),
            4,
            false,
            "最近在线 5 分钟前",
        ),
        contact(3006, "测试用户F", Some("demo_user_f"), 7, true, "Online"),
        contact(
            3007,
            "测试用户G",
            Some("demo_user_g"),
            2,
            false,
            "最近在线 昨天",
        ),
        contact(3008, "测试用户H", None, 5, false, "最近在线 1 小时前"),
        contact(3009, "测试群主", Some("demo_owner"), 3, true, "Online"),
        contact(3010, "测试管理员", Some("demo_admin"), 6, true, "Online"),
        contact(
            3011,
            "测试成员",
            Some("demo_member"),
            4,
            false,
            "最近在线 3 天前",
        ),
        contact(3012, "测试嘉宾", Some("demo_guest"), 1, true, "Online"),
        contact(
            3013,
            "测试用户I",
            Some("demo_user_i"),
            2,
            false,
            "最近在线 30 分钟前",
        ),
        contact(
            3014,
            "测试用户J",
            Some("demo_user_j"),
            7,
            false,
            "own.legacy.offline",
        ),
        contact(3015, "测试用户K", None, 0, false, "最近在线 1 天前"),
    ];
    for contact in &mut contacts {
        contact.is_mutual_contact = MUTUAL.contains(&contact.id);
    }
    contacts
}

fn contact(
    id: i64,
    name: &str,
    username: Option<&str>,
    accent: u8,
    online: bool,
    status: &str,
) -> ContactItem {
    ContactItem {
        id,
        deleted: false,
        name: name.to_owned(),
        username: username.map(str::to_owned),
        accent,
        online,
        is_mutual_contact: false,
        status: status.to_owned(),
        photo: None,
    }
}

/// 示例故事种子：仅用于故事环 / 收起展开的 UI 测试。
pub fn mock_story_chats() -> Vec<super::stories::DemoStoryChat> {
    vec![
        super::stories::DemoStoryChat {
            chat_id: 1001,
            title: "收藏夹 · 已保存消息",
            accent: 4,
            unread: false,
            live: false,
            count: 3,
            order: 1_000_000,
        },
        super::stories::DemoStoryChat {
            chat_id: 1002,
            title: "私聊 · 普通用户（在线）",
            accent: 3,
            unread: true,
            live: false,
            count: 2,
            order: 999_000,
        },
        super::stories::DemoStoryChat {
            chat_id: 1003,
            title: "私聊 · 陌生人（资料卡）",
            accent: 1,
            unread: false,
            live: false,
            count: 2,
            order: 997_000,
        },
        super::stories::DemoStoryChat {
            chat_id: 1012,
            title: "频道 · 已订阅（只读）",
            accent: 5,
            unread: true,
            live: true,
            count: 1,
            order: 991_000,
        },
    ]
}

/// 示例构建的用户实体表：测试联系人 -> UserInfo。
pub fn mock_users() -> Vec<crate::store::models::UserInfo> {
    use crate::store::models::UserInfo;
    let mut users: Vec<UserInfo> = mock_contacts()
        .into_iter()
        .map(|contact| {
            let background_emoji =
                matches!(contact.id, 3001 | 3003 | 3006).then_some(DEMO_REPLY_PATTERN_EMOJI_ID);
            UserInfo {
                id: contact.id,
                first_name: contact.name,
                username: contact.username,
                accent: contact.accent,
                background_emoji,
                online: contact.online,
                photo: contact.photo,
                ..Default::default()
            }
        })
        .collect();
    // 名片 demo（message id 227）指向的 7001：非联系人测试用户。
    users.push(UserInfo {
        id: DEMO_CONTACT_CARD_USER_ID,
        first_name: "测试名片用户".to_owned(),
        accent: 1,
        background_emoji: Some(DEMO_REPLY_PATTERN_EMOJI_ID),
        ..Default::default()
    });
    let (own_first, own_username, own_accent) = mock_user();
    users.push(UserInfo {
        id: 1,
        first_name: own_first,
        username: Some(own_username),
        accent: own_accent,
        ..Default::default()
    });
    // via bot 名称后缀「通过 @demo_helper_bot」。
    users.push(UserInfo {
        id: 3999,
        first_name: "内联".to_owned(),
        last_name: "助手".to_owned(),
        username: Some("demo_helper_bot".to_owned()),
        accent: 5,
        is_bot: true,
        ..Default::default()
    });
    // 测试机器人（会话 1006 / 内联键盘 / Bot 命令选择器）。
    users.push(UserInfo {
        id: DEMO_WEATHER_BOT_ID,
        first_name: "测试机器人".to_owned(),
        username: Some("demo_test_bot".to_owned()),
        accent: 2,
        is_bot: true,
        ..Default::default()
    });
    // 陌生人会话（1003）：非联系人、带 @username、非官方账号。
    users.push(UserInfo {
        id: 10150,
        first_name: "陌生人用户".to_owned(),
        username: Some("demo_stranger".to_owned()),
        accent: 1,
        ..Default::default()
    });
    users
}

pub fn mock_user() -> (String, String, u8) {
    ("测试账号".to_owned(), "@demo_self".to_owned(), 3)
}

/// 测试机器人的命令表（demo 输入 / 的选择器数据：含一条隐藏消息命令）。
pub fn mock_bot_commands() -> Vec<crate::store::bot_commands::BotCommandItem> {
    use crate::store::bot_commands::BotCommandItem;
    let item = |command: &str, description: &str, is_ephemeral: bool| BotCommandItem {
        command: command.to_owned(),
        description: description.to_owned(),
        is_ephemeral,
    };
    vec![
        item("start", "开始测试机器人", false),
        item("help", "查看测试命令帮助", false),
        item("keyboard", "显示内联键盘样例", false),
        item("cards", "显示长尾卡片样例", false),
        item("secret", "发送一条仅自己可见的测试消息", true),
        item("status", "查看测试状态", false),
    ]
}

/// 示例群的管理员 / 群主标签缓存（只服务 demo 截图）。
pub fn mock_member_tags(chat_id: i64) -> Option<super::member_tags::ChatMemberTags> {
    let admins = match chat_id {
        1010 | 1017 => serde_json::json!({
            "@type": "chatAdministrators",
            "administrators": [
                { "@type": "chatAdministrator", "user_id": 3009, "custom_title": "", "is_owner": true },
                { "@type": "chatAdministrator", "user_id": 3010, "custom_title": "管理员", "is_owner": false }
            ]
        }),
        1011 => serde_json::json!({
            "@type": "chatAdministrators",
            "administrators": [
                { "@type": "chatAdministrator", "user_id": 1, "custom_title": "", "is_owner": false },
                { "@type": "chatAdministrator", "user_id": 3009, "custom_title": "", "is_owner": true }
            ]
        }),
        _ => return None,
    };
    Some(super::member_tags::ChatMemberTags::from_chat_administrators(&admins))
}

/// 示例数据构建：为测试会话灌入群 / 频道成员身份与关联信息（仅 demo）。
///
/// 真实构建由 TDLib 的 supergroup / basicGroup / fullInfo 回包填充；这里按
/// 测试目录的会话 id 造出未订阅、已订阅、创建者、管理员、关联讨论组、直通消息
/// 等状态，供底栏与资料页走真实判断路径。
pub fn seed_demo_memberships(membership: &mut super::membership::MembershipStore) {
    use serde_json::json;
    let member = json!({ "@type": "chatMemberStatusMember" });
    let creator =
        json!({ "@type": "chatMemberStatusCreator", "is_member": true, "is_anonymous": false });
    let admin = json!({
        "@type": "chatMemberStatusAdministrator",
        "can_be_edited": false,
        "is_anonymous": false,
        "rights": {
            "@type": "chatAdministratorRights",
            "can_manage_chat": true,
            "can_change_info": true,
            "can_post_messages": true,
            "can_edit_messages": true,
            "can_delete_messages": true,
            "can_invite_users": true,
            "can_restrict_members": true,
            "can_promote_members": true,
            "can_manage_video_chats": true,
            "can_manage_topics": true
        }
    });
    let left = json!({ "@type": "chatMemberStatusLeft" });
    for value in [
        json!({ "id": 5900, "member_count": 3, "is_channel": false, "is_forum": false, "status": member }),
        json!({ "id": 5004, "member_count": 3, "is_channel": false, "is_forum": false, "status": creator }),
        json!({ "id": 5005, "member_count": 5, "is_channel": false, "is_forum": false, "status": admin }),
        json!({ "id": 5006, "member_count": 1280, "is_channel": true, "show_message_sender": true, "status": member }),
        json!({ "id": 5007, "member_count": 860, "is_channel": true, "show_message_sender": true, "has_direct_messages_group": true, "status": left }),
        json!({ "id": 5008, "member_count": 300, "is_channel": true, "join_by_request": true, "status": left }),
        json!({ "id": 5009, "member_count": 1, "is_channel": true, "show_message_sender": true, "status": creator }),
        json!({ "id": 5010, "member_count": 42, "is_channel": true, "show_message_sender": true, "has_linked_chat": true, "status": creator }),
        json!({ "id": 5011, "member_count": 57, "is_channel": false, "has_linked_chat": true, "status": creator }),
        json!({ "id": 5012, "member_count": 12, "is_channel": true, "show_message_sender": true, "has_direct_messages_group": true, "status": creator }),
    ] {
        membership.apply_supergroup(&value);
    }
    for (id, value) in [
        (5007, json!({ "direct_messages_chat_id": 1204 })),
        (5010, json!({ "linked_chat_id": 5011 })),
        (5011, json!({ "linked_chat_id": 5010 })),
        (5012, json!({ "direct_messages_chat_id": 1204 })),
    ] {
        membership.apply_supergroup_full(id, &value);
    }
    for value in [
        json!({ "id": 5002, "member_count": 3, "upgraded_to_supergroup_id": 0, "status": member }),
        json!({ "id": 5003, "member_count": 2, "upgraded_to_supergroup_id": 0, "status": creator }),
    ] {
        membership.apply_basic_group(&value);
    }
}

/// 指定会话的演示消息：本地媒体走真实扫描，1005 是全部消息展示，其余为类型测试。
pub fn mock_messages(chat_id: i64) -> Vec<MessageView> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let base = now - 3600 + chat_id.rem_euclid(1_000) * 60;
    match chat_id {
        1101 => local_video_messages(base),
        1102 => local_audio_messages(base),
        1005 => demo_showcase(base),
        _ => catalog_messages(chat_id, base),
    }
}

/// 各种类型会话的简短测试消息（档案 / 底栏测试不需要长对话）。
fn catalog_messages(chat_id: i64, base: i64) -> Vec<MessageView> {
    match chat_id {
        1001 => vec![
            message(
                1,
                true,
                "own.common.me",
                "【收藏夹】自己发送的测试消息",
                base,
            ),
            message(
                2,
                true,
                "own.common.me",
                "【收藏夹】自己发送的第二条测试消息",
                base + 30,
            ),
            message(
                3,
                true,
                "own.common.me",
                "【收藏夹】置顶 / 转发 / 文件入口测试",
                base + 60,
            ),
        ],
        1002 => vec![
            message(11, false, "测试用户A", "【私聊】收到的文本消息", base),
            message(
                12,
                true,
                "own.common.me",
                "【私聊】自己发送的文本消息",
                base + 40,
            ),
            voice_msg(13, false, "测试用户A", 6, base + 80),
            photo_msg(
                14,
                false,
                "测试用户A",
                "【私聊】带说明的图片消息",
                900,
                600,
                0,
                base + 120,
            ),
        ],
        1003 => vec![
            message(21, false, "陌生人用户", "【陌生人】第一条测试消息", base),
            message(
                22,
                true,
                "own.common.me",
                "【陌生人】顶部操作栏与资料卡测试",
                base + 40,
            ),
        ],
        1004 => vec![
            message(
                31,
                false,
                "已注销用户",
                "【已注销账号】历史消息仍可查看",
                base,
            ),
            message(
                32,
                true,
                "own.common.me",
                "【已注销账号】底栏不再显示输入框",
                base + 40,
            ),
        ],
        1006 => vec![
            message(
                41,
                false,
                "测试机器人",
                "【机器人】发送 /help 查看命令，/keyboard 显示内联键盘",
                base,
            ),
            message(42, true, "own.common.me", "【机器人】/help", base + 40),
            message(
                43,
                false,
                "测试机器人",
                "【机器人】命令列表：/start /help /keyboard /cards /status",
                base + 80,
            ),
            ephemeral_demo_message(
                44,
                false,
                "测试机器人",
                "【机器人】这条消息只有你能看到（收到）",
                base + 120,
            ),
            ephemeral_demo_message(
                45,
                true,
                "own.common.me",
                "【机器人】/secret 的仅你可见回复",
                base + 160,
            ),
        ],
        1007 => vec![
            message(
                51,
                false,
                "测试用户G",
                "【秘密聊天】端到端加密测试消息",
                base,
            ),
            message(
                52,
                true,
                "own.common.me",
                "【秘密聊天】已开启自动删除计时",
                base + 30,
            ),
        ],
        1008 => vec![
            message(61, false, "测试用户B", "【普通群组】成员发送的消息", base),
            message(
                62,
                true,
                "own.common.me",
                "【普通群组】自己发送的消息",
                base + 40,
            ),
            message(
                63,
                false,
                "测试用户C",
                "【普通群组】其他成员发送的消息",
                base + 80,
            ),
        ],
        1009 => vec![
            message(
                71,
                false,
                "测试用户C",
                "【自建群组】我是群主（创建者）",
                base,
            ),
            message(
                72,
                true,
                "own.common.me",
                "【自建群组】群主可管理群组",
                base + 40,
            ),
        ],
        1010 => vec![
            message(
                81,
                false,
                "测试群主",
                "【超级群主】我是群主（创建者）",
                base,
            ),
            message(
                82,
                false,
                "测试管理员",
                "【超级群主】管理员消息带管理员标签",
                base + 50,
            ),
            message(
                83,
                false,
                "测试成员",
                "【超级群主】普通成员消息",
                base + 100,
            ),
        ],
        1011 => vec![
            message(91, false, "测试成员", "【管理员】普通成员消息", base),
            message(
                92,
                true,
                "own.common.me",
                "【管理员】我拥有管理员权限，可以直接发言",
                base + 40,
            ),
            message(
                93,
                false,
                "测试用户C",
                "【管理员】管理员操作测试",
                base + 80,
            ),
        ],
        1012 => vec![
            message(
                101,
                false,
                "频道 · 已订阅（只读）",
                "【已订阅频道】频道帖文 1：只读成员不能发言",
                base,
            ),
            message(
                102,
                false,
                "频道 · 已订阅（只读）",
                "【已订阅频道】频道帖文 2：底栏显示静音操作",
                base + 60,
            ),
        ],
        1013 => vec![
            message(
                111,
                false,
                "频道 · 未订阅（可加入）",
                "【未订阅频道】公开历史消息可预览",
                base,
            ),
            message(
                112,
                false,
                "频道 · 未订阅（可加入）",
                "【未订阅频道】底栏显示 JOIN 与直通消息入口",
                base + 60,
            ),
        ],
        1014 => vec![message(
            121,
            false,
            "频道 · 需申请加入",
            "【需申请加入】加入申请需管理员批准",
            base,
        )],
        1015 => vec![
            message(
                131,
                false,
                "频道 · 我创建的（创建者）",
                "【自建频道】我是创建者，可发布频道消息",
                base,
            ),
            message(
                132,
                true,
                "own.common.me",
                "【自建频道】创建者视角的测试消息",
                base + 40,
            ),
        ],
        1016 => {
            let mut post = message(
                141,
                false,
                "频道 · 已关联讨论组（创建者）",
                "【关联频道】该频道已关联讨论组，帖子下方显示评论入口",
                base,
            );
            post.channel_post = true;
            post.reply_info = Some(crate::store::models::ReplyInfoView {
                reply_count: 3,
                ..Default::default()
            });
            vec![post]
        }
        1017 => vec![
            message(
                151,
                false,
                "测试管理员",
                "【关联讨论组】讨论组已关联频道",
                base,
            ),
            message(
                152,
                false,
                "测试群主",
                "【关联讨论组】我是群主（创建者）",
                base + 50,
            ),
            message(
                153,
                false,
                "测试成员",
                "【关联讨论组】评论消息会同步到频道",
                base + 100,
            ),
        ],
        1018 => vec![
            message(
                161,
                false,
                "频道 · 开启直通消息",
                "【直通消息】频道已开启直通消息入口",
                base,
            ),
            message(
                162,
                false,
                "频道 · 开启直通消息",
                "【直通消息】可从频道底部发起与频道管理员的私信话题",
                base + 60,
            ),
        ],
        1019 => vec![message(
            171,
            false,
            "测试用户G",
            "【已屏蔽】被屏蔽用户的历史消息",
            base,
        )],
        1201 => vec![
            message(
                181,
                false,
                "测试用户D",
                "【话题群 · 列表模式】话题在对话列表中展开",
                base,
            ),
            message(
                182,
                true,
                "own.common.me",
                "【话题群 · 列表模式】点击话题进入对应消息流",
                base + 40,
            ),
        ],
        1202 => vec![
            message(
                191,
                false,
                "测试用户C",
                "【话题群 · 标签栏模式】对话页显示话题标签栏",
                base,
            ),
            message(
                192,
                true,
                "own.common.me",
                "【话题群 · 标签栏模式】切换话题筛选",
                base + 40,
            ),
        ],
        1203 => vec![
            message(
                201,
                false,
                "测试用户B",
                "【话题群 · 侧边栏模式】对话页右侧显示话题侧边栏",
                base,
            ),
            message(
                202,
                true,
                "own.common.me",
                "【话题群 · 侧边栏模式】点击话题打开对应消息流",
                base + 40,
            ),
        ],
        1204 => vec![
            message(
                211,
                false,
                "访客用户A",
                "【频道直通消息】给频道发送的私信话题",
                base,
            ),
            message(
                212,
                true,
                "own.common.me",
                "【频道直通消息】管理员回复访客的私信话题",
                base + 40,
            ),
        ],
        2001 => vec![
            message(301, false, "测试用户A", "【归档】普通群组消息", base),
            message(
                302,
                true,
                "own.common.me",
                "【归档】已归档会话的消息",
                base + 30,
            ),
        ],
        2002 => vec![message(
            311,
            false,
            "归档 · 已静音频道",
            "【归档】已静音频道消息",
            base,
        )],
        2003 => vec![message(
            321,
            false,
            "测试机器人",
            "【归档】机器人提醒消息",
            base,
        )],
        2004 => vec![
            message(331, false, "测试用户F", "【归档】私聊消息", base),
            message(
                332,
                true,
                "own.common.me",
                "【归档】自己发送的私聊消息",
                base + 30,
            ),
        ],
        _ => vec![
            message(9001, false, "测试用户A", "【测试】通用会话消息 1", base),
            message(
                9002,
                true,
                "own.common.me",
                "【测试】通用会话消息 2",
                base + 30,
            ),
            message(
                9003,
                false,
                "测试用户B",
                "【测试】通用会话消息 3",
                base + 60,
            ),
        ],
    }
}

/// 演示用置顶消息（`--features demo` 的对话顶部栏验收数据）。
///
/// 示例社区 id（demo 的「EGUI 社区」）。
pub(crate) const DEMO_COMMUNITY_ID: i64 = 7001;

/// 示例社区（demo）：一个 creator 身份的社区 + 三个聊天，覆盖资料页入口卡 /
/// 详情弹窗（已加入 / 可查看 / 隐藏三个分段）/ 设置弹窗（管理员计数卡）/
/// 服务消息卡片的截图需求。
pub(crate) fn demo_community() -> (
    crate::store::community::CommunityInfo,
    crate::store::community::CommunityFullInfo,
) {
    use crate::store::community::{
        CommunityChatRef, CommunityFullInfo, CommunityInfo, CommunityMemberStatus,
        CommunityPermissions,
    };
    let info = CommunityInfo {
        id: DEMO_COMMUNITY_ID,
        have_access: true,
        name: "示例社区（测试）".to_owned(),
        photo: None,
        date: 1_700_000_000,
        status: CommunityMemberStatus::Creator,
        permissions: CommunityPermissions {
            can_edit_chat_list: true,
        },
        are_chats_collapsed: false,
    };
    let full = CommunityFullInfo {
        community_id: DEMO_COMMUNITY_ID,
        photo: None,
        chats: vec![
            CommunityChatRef {
                chat_id: 1002,
                can_view_history: true,
                is_hidden: false,
            },
            CommunityChatRef {
                chat_id: 1005,
                can_view_history: true,
                is_hidden: false,
            },
            CommunityChatRef {
                chat_id: 1009,
                can_view_history: true,
                is_hidden: true,
            },
        ],
        administrator_count: 3,
        banned_count: 0,
        add_chat_request_count: 2,
    };
    (info, full)
}

/// 「为此聊天设置了新壁纸」（`messageChatSetBackground`）的示例消息。
///
/// content 与真实 TDLib 完全同构（message content → chatBackground → background），
/// 卡片走同一条解析 / 绘制路径；背景用蓝色渐变，方便肉眼确认渐变方向与圆形裁切。
fn wallpaper_card_message(id: i64, sender: &str, date: i64) -> MessageView {
    wallpaper_message(id, sender, date, 0)
}

/// 宽幅壁纸（`backgroundTypeWallpaper`）示例：`old = 0` 出卡片。
///
/// 与渐变那条的区别是**走文档贴图**：卡片圆形预览用三角扇采样、全屏预览用 cover 采样，
/// 两条路径都必须等比、不能拉伸——用一张带网格的宽图就能一眼看出来。
fn wallpaper_photo_message(id: i64, sender: &str, date: i64) -> MessageView {
    let path = demo_wallpaper();
    let mut view = wallpaper_message(id, sender, date, 0);
    let Some(path) = path else {
        return view;
    };
    let ServiceMsg { data, .. } = match &mut view.content {
        MessageContent::Service(service) => service,
        _ => return view,
    };
    {
        *data = serde_json::json!({
            "@type": "messageChatSetBackground",
            "old_background_message_id": 0,
            "only_for_self": false,
            "background": {
                "@type": "chatBackground",
                "background": {
                    "@type": "background",
                    "id": "7702",
                    "is_default": false,
                    "is_dark": false,
                    "name": "Demo photo",
                    "type": {
                        "@type": "backgroundTypeWallpaper",
                        "is_blurred": false,
                        "is_moving": false
                    },
                    "document": {
                        "@type": "document",
                        "mime_type": "image/jpeg",
                        "document": {
                            "id": 9901,
                            "size": 200000,
                            "local": {
                                "is_downloading_completed": true,
                                "path": path.to_string_lossy()
                            }
                        }
                    }
                },
                "dark_theme_dimming": 0
            }
        });
    }
    view
}

/// 演示壁纸素材：`TD_WALLPAPER_DEMO` → `run-data-demo/demo-bg/wide-grid.jpg`。
fn demo_wallpaper() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("TD_WALLPAPER_DEMO") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let fallback = PathBuf::from("run-data-demo/demo-bg/wide-grid.jpg");
    fallback.is_file().then_some(fallback)
}

/// 「设成与对方相同的壁纸」示例：普通提示行（不出卡片）。
fn wallpaper_same_message(id: i64, sender: &str, date: i64) -> MessageView {
    wallpaper_message(id, sender, date, id + 500)
}

/// 壁纸服务消息的公共构造：`old_background_message_id` 决定卡片 / 提示行。
fn wallpaper_message(
    id: i64,
    sender: &str,
    date: i64,
    old_background_message_id: i64,
) -> MessageView {
    let sender_id = mock_contacts()
        .into_iter()
        .find(|contact| contact.name == sender)
        .map(|contact| contact.id)
        .unwrap_or(3004);
    service_msg_with(
        id,
        sender,
        sender_id,
        false,
        serde_json::json!({
            "@type": "messageChatSetBackground",
            "old_background_message_id": old_background_message_id,
            "only_for_self": false,
            "background": {
                "@type": "chatBackground",
                "background": {
                    "@type": "background",
                    "id": "7701",
                    "is_default": false,
                    "is_dark": false,
                    "name": "Demo gradient",
                    "type": {
                        "@type": "backgroundTypeFill",
                        "fill": {
                            "@type": "backgroundFillGradient",
                            "top_color": 0x2aabee,
                            "bottom_color": 0x1a87bf,
                            "rotation_angle": 0
                        }
                    }
                },
                "dark_theme_dimming": 0
            }
        }),
        date,
    )
}

/// 「更换聊天头像」服务消息：与真实 TDLib content 同构，卡片走同一条解析 / 绘制路径。
fn avatar_change_message(id: i64, sender: &str, date: i64) -> MessageView {
    let sender_id = mock_contacts()
        .into_iter()
        .find(|contact| contact.name == sender)
        .map(|contact| contact.id)
        .unwrap_or(3004);
    service_msg_with(
        id,
        sender,
        sender_id,
        false,
        serde_json::json!({
            "@type": "messageChatChangePhoto",
            "photo": {
                "@type": "chatPhoto",
                "id": "9001",
                "added_date": 0,
                "sizes": [{
                    "@type": "photoSize",
                    "type": "s",
                    "width": 512,
                    "height": 512,
                    "photo": {
                        "@type": "file",
                        "id": 9002,
                        "size": 65536,
                        "expected_size": 65536,
                        "local": {
                            "path": "assets/app/icon-512.png",
                            "can_be_downloaded": true,
                            "is_downloading_completed": true,
                            "is_downloading_active": false,
                            "downloaded_size": 65536
                        }
                    }
                }],
                "animation": null
            }
        }),
        date,
    )
}

/// 社区服务消息（`messageChatAddedToCommunity`）：data 里带 community_id，UI 卡片据此
/// 去社区缓存取名称 / 头像。
fn community_service_message(id: i64, community_id: i64, date: i64) -> MessageView {
    msg(
        id,
        false,
        "own.common.system",
        MessageContent::Service(ServiceMsg {
            kind: "messageChatAddedToCommunity".to_owned(),
            text: String::new(),
            data: serde_json::json!({
                "@type": "messageChatAddedToCommunity",
                "community_id": community_id,
            }),
            member_names: Vec::new(),
            checklist: None,
        }),
        date,
    )
}

/// 频道帖子评论线程的测试评论（demo 截图 / 交互用）。
pub fn mock_comment_thread(root_id: i64) -> Vec<MessageView> {
    let base = crate::store::models::unix_now() - 600;
    let mut comments = vec![
        message(
            root_id * 10 + 1,
            false,
            "测试用户C",
            "【评论】第一条测试评论",
            base,
        ),
        message(
            root_id * 10 + 2,
            false,
            "测试用户D",
            "【评论】第二条测试评论（带回复）",
            base + 30,
        ),
        message(
            root_id * 10 + 3,
            false,
            "测试用户A",
            "【评论】第三条测试评论",
            base + 60,
        ),
    ];
    let mut reply = message(
        root_id * 10 + 4,
        false,
        "测试用户A",
        "【评论】回复第二条评论",
        base + 90,
    );
    reply.reply_to_id = comments[1].id;
    reply.reply_to = Some(crate::store::message::ReplyPreview {
        loading: true,
        ..Default::default()
    });
    comments.push(reply);
    comments
}

/// 取当前会话消息里的第 1 / 第 3 条**文本**消息（不足时退回最后一条文本），
/// 较新那条带一个内联键盘按钮，用来验证顶栏胶囊；返回按消息 id 正序。
/// 这些消息都来自 `mock_messages`，所以折叠行点击跳转能在演示消息流里定位到。
pub fn mock_pinned_messages(chat_id: i64) -> Vec<MessageView> {
    let all = mock_messages(chat_id);
    let texts: Vec<MessageView> = all
        .into_iter()
        .filter(|msg| matches!(&msg.content, MessageContent::Text(_)))
        .collect();
    let mut pinned: Vec<MessageView> = Vec::new();
    if let Some(first) = texts.first() {
        pinned.push(first.clone());
    }
    if let Some(third) = texts.get(2) {
        pinned.push(third.clone());
    }
    if pinned.len() < 2 {
        if let Some(last) = texts.last() {
            if !pinned.iter().any(|msg| msg.id == last.id) {
                pinned.push(last.clone());
            }
        }
    }
    // 最新一条置顶带一个可显示的按钮文案（顶栏只展示、不执行回调）。
    if let Some(newest) = pinned.last_mut() {
        newest.inline_keyboard_button = Some("查看详情".to_owned());
    }
    pinned
}

/// 示例消息的发送者 id：映射到 mock_contacts / mock_users 里的测试用户。
fn demo_sender_id(sender: &str, id: i64) -> i64 {
    match sender {
        "测试用户A" => 3001,
        "测试用户B" => 3002,
        "测试用户C" => 3003,
        "测试用户D" => 3004,
        "测试用户E" => 3005,
        "测试用户F" => 3006,
        "测试用户G" => 3007,
        "测试用户H" => 3008,
        "测试群主" => 3009,
        "测试管理员" => 3010,
        "测试成员" => 3011,
        "测试嘉宾" => 3012,
        "测试用户I" => 3013,
        "测试用户J" => 3014,
        "陌生人用户" => 10150,
        "测试机器人" => 3998,
        "内联助手" => 3999,
        _ => id.rem_euclid(97).max(1),
    }
}

fn message(id: i64, outgoing: bool, sender: &str, text: &str, date: i64) -> MessageView {
    MessageView {
        id,
        outgoing,
        sender: sender.to_owned(),
        sender_id: if outgoing {
            0
        } else {
            demo_sender_id(sender, id)
        },
        text: text.to_owned(),
        date,
        content: MessageContent::Text(TextContent {
            text: text.to_owned(),
            preview: None,
            entities: Vec::new(),
        }),
        read: outgoing,
        accent: id.rem_euclid(8) as u8,
        ..MessageView::default()
    }
}

/// 仅你可见（ephemeral）消息的演示视图：只供 `--features demo` 样式截图。
fn ephemeral_demo_message(
    id: i64,
    outgoing: bool,
    sender: &str,
    text: &str,
    date: i64,
) -> MessageView {
    let mut view = message(id, outgoing, sender, text, date);
    view.ephemeral = true;
    view.has_ephemeral_receiver = outgoing;
    if outgoing {
        view.ephemeral_receiver_user_id = DEMO_WEATHER_BOT_ID;
        view.ephemeral_receiver_label = Some("demo_test_bot".to_owned());
    }
    view
}

/// 演示普通成员的自定义成员标签（超级群 `message.sender_tag`）。
fn member_tag_demo_message(id: i64, sender: &str, tag: &str, date: i64) -> MessageView {
    let mut view = message(id, false, sender, "标签效果看这里。", date);
    view.sender_tag = tag.to_owned();
    view
}

/// 演示贴纸动画源：依次找派对礼花 / 内置插图 / Telegram 贴纸包里的第一张 TGS。
///
/// 真实链路里 `sticker_item` 只在贴纸文件已落盘时带上 local_path；演示模式用
/// 本地 .tgs 填同一个字段，走同一条播放路径（TD_STICKER_DIR / assets/stickers /
/// 旧客户端素材）。找不到素材时返回 None，贴纸消息保持 emoji 兜底，不影响演示模式启动。
fn demo_sticker_source() -> Option<PathBuf> {
    demo_sticker("party.tgs")
        .or_else(|| demo_sticker("BusinessBots.tgs"))
        .or_else(|| demo_sticker("ChangeNumber.tgs"))
}

/// 测试机器人内联键盘：覆盖 URL / WebApp / 回调（默认、主要、危险、成功）/ 复制 / 用户 /
/// 内联切换 / 购买 / 超长换行 / 禁用等按钮形态。
fn inline_keyboard_msg(id: i64, outgoing: bool, date: i64) -> MessageView {
    use crate::store::models::{ButtonLabel, InlineKeyboardButton};

    let button = |text: &str, style: &str, kind: &str, icon: i64| InlineKeyboardButton {
        text: text.to_owned(),
        label: vec![ButtonLabel::Text(text.to_owned())],
        icon_custom_emoji_id: icon,
        kind: kind.to_owned(),
        style: style.to_owned(),
        ..Default::default()
    };
    let mut view = message(
        id,
        outgoing,
        "测试机器人",
        "【机器人】内联键盘按钮形态展示",
        date,
    );
    view.inline_keyboard = vec![
        vec![button("URL 按钮", "", "inlineKeyboardButtonTypeUrl", 0)],
        vec![
            button("默认回调", "", "inlineKeyboardButtonTypeCallback", 0),
            button(
                "主要按钮",
                "buttonStylePrimary",
                "inlineKeyboardButtonTypeCallback",
                0,
            ),
        ],
        vec![
            button(
                "危险按钮",
                "buttonStyleDanger",
                "inlineKeyboardButtonTypeCallback",
                0,
            ),
            button(
                "成功按钮",
                "buttonStyleSuccess",
                "inlineKeyboardButtonTypeCallback",
                0,
            ),
        ],
        vec![
            button("复制文本", "", "inlineKeyboardButtonTypeCopyText", 0),
            button("查看用户", "", "inlineKeyboardButtonTypeUser", 0),
        ],
        vec![
            button("切换内联", "", "inlineKeyboardButtonTypeSwitchInline", 0),
            button("购买按钮", "", "inlineKeyboardButtonTypeBuy", 0),
        ],
        vec![{
            let mut long = button(
                "超长按钮标签：把当前配置导出为分享链接并发送到收藏夹",
                "",
                "inlineKeyboardButtonTypeCopyText",
                0,
            );
            long.copy_text = Some("demo://share/0000".to_owned());
            long
        }],
        vec![button(
            "禁用按钮",
            "",
            "inlineKeyboardButtonTypeDisabled",
            0,
        )],
    ];
    view
}

/// 富文本按钮行：验证 `needs_repainting` 的 custom emoji 图标跟按钮前景色。
///
/// 对齐问题图（Rich Text Chess）：默认样式（浅蓝底）按钮左侧的图标是白色蒙版，
/// 必须按按钮文字色重绘，不能按原色画成白色。
fn rich_chess_buttons_msg(id: i64, outgoing: bool, sender: &str, date: i64) -> MessageView {
    use crate::store::models::{ButtonLabel, InlineKeyboardButton};
    use crate::store::rich::{RichAlign, RichBlock, RichMessage, RichText};

    const ICON: i64 = 900_009;
    let button = |text: &str| InlineKeyboardButton {
        text: text.to_owned(),
        label: vec![
            ButtonLabel::CustomEmoji {
                id: ICON,
                alt: String::new(),
            },
            ButtonLabel::Text(format!(" {text}")),
        ],
        kind: "inlineKeyboardButtonTypeCallback".to_owned(),
        ..Default::default()
    };
    let content = MessageContent::Rich(RichMessage {
        blocks: vec![
            RichBlock::Paragraph(RichText::Plain("Your move as White – check!".to_owned())),
            RichBlock::ButtonRow {
                buttons: vec![button("Flip Board"), button("Undo")],
                align: RichAlign::Stretch,
            },
            RichBlock::ButtonRow {
                buttons: vec![button("Finish Game")],
                align: RichAlign::Stretch,
            },
        ],
        is_rtl: false,
        is_full: true,
    });
    msg(id, outgoing, sender, content, date)
}

/// 富文本轮播 + 回应条 + 评论条：验收「轮播与气泡左右缘留 1pt」与
/// 「回应 / 评论条按富文本正文带内缩」两处气泡边距。
fn rich_slideshow_fixture(id: i64, sender: &str, date: i64) -> MessageView {
    use crate::store::rich::{RichBlock, RichCaption, RichMessage, RichPhoto, RichText};
    let photo = |width: i32, height: i32| {
        let mut photo = RichPhoto {
            width,
            height,
            ..Default::default()
        };
        if let Some(path) = demo_photo() {
            photo.thumb = Some(crate::store::models::AvatarPhoto {
                id: 0,
                mini: None,
                file_id: 0,
                file_unique_id: String::new(),
                local_path: Some(path),
                has_animation: false,
                animation: None,
            });
        }
        photo
    };
    let mut view = msg(
        id,
        false,
        sender,
        MessageContent::Rich(RichMessage {
            blocks: vec![
                RichBlock::Paragraph(RichText::Plain("说明🤠".to_owned())),
                RichBlock::Slideshow {
                    blocks: vec![
                        RichBlock::Photo(photo(1280, 900)),
                        RichBlock::Photo(photo(900, 1200)),
                        RichBlock::Photo(photo(1200, 800)),
                    ],
                    caption: RichCaption {
                        text: RichText::Plain("66".to_owned()),
                        credit: RichText::default(),
                    },
                },
            ],
            is_rtl: false,
            is_full: true,
        }),
        date,
    );
    view.reactions = vec![Reaction {
        emoji: "\u{1F44D}".to_owned(),
        count: 1,
        chosen: true,
        ..Default::default()
    }];
    view.channel_post = true;
    view.reply_info = Some(crate::store::models::ReplyInfoView {
        reply_count: 3,
        ..Default::default()
    });
    view
}

/// demo 用的本地视频扩展名。
const VIDEO_EXTS: &[&str] = &["mp4", "mov", "m4v", "mkv", "webm", "avi"];
/// demo 用的本地音频扩展名。
const AUDIO_EXTS: &[&str] = &["mp3", "flac", "wav", "m4a", "aac", "ogg", "opus"];

/// 扫描本地媒体目录（递归两层，按路径排序，最多取 max 个）。
fn scan_media(
    root: Option<std::path::PathBuf>,
    exts: &[&str],
    max: usize,
) -> Vec<std::path::PathBuf> {
    let Some(root) = root else {
        return Vec::new();
    };
    let mut out = Vec::new();
    collect_media(&root, exts, 0, &mut out);
    out.sort();
    out.truncate(max);
    out
}

fn collect_media(
    dir: &std::path::Path,
    exts: &[&str],
    depth: u32,
    out: &mut Vec<std::path::PathBuf>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            if depth < 2 {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if !name.starts_with('$') && !name.starts_with('.') {
                    collect_media(&path, exts, depth + 1, out);
                }
            }
            continue;
        }
        if meta.len() < 4096 {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .unwrap_or_default();
        if exts.contains(&ext.as_str()) {
            out.push(path);
        }
    }
}

fn local_file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn local_stem(path: &std::path::Path) -> String {
    path.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| local_file_name(path))
}

/// 本地视频会话：每个视频一条 messageVideo，local_path 直接指向本机文件。
fn local_video_messages(base: i64) -> Vec<MessageView> {
    let files = scan_media(dirs::video_dir(), VIDEO_EXTS, 24);
    if files.is_empty() {
        return vec![message(
            1,
            false,
            "own.common.system",
            "视频目录里没有找到可播放的视频。",
            base,
        )];
    }
    files
        .iter()
        .enumerate()
        .map(|(index, path)| {
            msg(
                9000 + index as i64,
                false,
                "本地视频",
                MessageContent::Media(MediaContent {
                    media: MediaType::Video,
                    caption: local_file_name(path),
                    // 真实宽高要解一遍才知道；demo 先按 16:9 占位，避免气泡被压成一条竖线。
                    width: 1280,
                    height: 720,
                    duration: 0,
                    // demo 也带上真实文件大小：查看器顶部信息卡要显示「时间 · 大小 · 分辨率」。
                    file_size: std::fs::metadata(path)
                        .map(|meta| meta.len() as i64)
                        .unwrap_or(0),
                    local_path: Some(path.clone()),
                    ..MediaContent::default()
                }),
                base + index as i64 * 40,
            )
        })
        .collect()
}

/// 本地音乐会话：每个音频一条 messageAudio，点开进播放器。
fn local_audio_messages(base: i64) -> Vec<MessageView> {
    let files = scan_media(dirs::audio_dir(), AUDIO_EXTS, 24);
    if files.is_empty() {
        return vec![message(
            1,
            false,
            "own.common.system",
            "音乐目录里没有找到可播放的音频。",
            base,
        )];
    }
    files
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let size = std::fs::metadata(path)
                .map(|meta| meta.len() as i64)
                .unwrap_or(0);
            msg(
                9100 + index as i64,
                false,
                "AudioSearchLocal",
                MessageContent::File(FileItem {
                    name: local_file_name(path),
                    size,
                    audio: true,
                    duration: 0,
                    performer: "AudioSearchLocal".to_owned(),
                    title: local_stem(path),
                    album_id: 0,
                    caption: String::new(),
                    // 示例文件没有 caption 实体（真实链路由 /caption/entities 解析）。
                    caption_entities: Vec::new(),
                    thumb: None,
                    local_path: Some(path.clone()),
                    // 示例数据没有 TDLib file_id：真实链路由 audio.audio / document.document 解析。
                    file_id: 0,
                    mime_type: String::new(),
                }),
                base + index as i64 * 40,
            )
        })
        .collect()
}

/// 演示贴纸素材查找顺序：TD_STICKER_DIR → assets/stickers → 旧客户端素材目录。
///
/// 第三方 .tgs 不入库：缺素材时贴纸消息自动退回 emoji 兜底，不影响演示模式启动。
fn demo_sticker(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("TD_STICKER_DIR") {
        dirs.push(PathBuf::from(dir));
    }
    dirs.push(PathBuf::from("assets/stickers"));
    dirs.push(PathBuf::from("../tdgram/src/assets/animations"));
    dirs.into_iter()
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

// ---------------------------------------------------------------------------
// 消息区演示数据：一条跨两天的群聊，覆盖 MessageContent 的全部变体与排版形态
// ---------------------------------------------------------------------------

fn msg(id: i64, outgoing: bool, sender: &str, content: MessageContent, date: i64) -> MessageView {
    let mut view = MessageView {
        id,
        outgoing,
        sender: sender.to_owned(),
        sender_id: id.rem_euclid(97),
        text: content.plain_text().to_owned(),
        date,
        content,
        read: outgoing,
        accent: id.rem_euclid(8) as u8,
        ..MessageView::default()
    };
    view.sync_legacy_sticker();
    view
}

/// 带链接预览的文本。
fn text_with_preview(
    id: i64,
    outgoing: bool,
    sender: &str,
    text: &str,
    site: &str,
    title: &str,
    description: &str,
    date: i64,
) -> MessageView {
    msg(
        id,
        outgoing,
        sender,
        MessageContent::Text(TextContent {
            text: text.to_owned(),
            preview: Some(LinkPreview {
                site: site.to_owned(),
                title: title.to_owned(),
                description: description.to_owned(),
                url: "https://example.com/demo".to_owned(),
                above_text: false,
                ..Default::default()
            }),
            entities: Vec::new(),
        }),
        date,
    )
}

/// 剧透文本样例：一段正文被 textEntityTypeSpoiler 盖住（演示粒子遮罩）。
fn spoiler_text_message(id: i64, date: i64) -> MessageView {
    let prefix = "【剧透文本】点击揭示：";
    let hidden = "隐藏的测试文字";
    let text = format!("{prefix}{hidden}");
    let offset = prefix.encode_utf16().count() as i32;
    let length = hidden.encode_utf16().count() as i32;
    msg(
        id,
        false,
        "own.common.me",
        MessageContent::Text(TextContent {
            text,
            preview: None,
            entities: vec![TextEntity {
                kind: "textEntityTypeSpoiler".to_owned(),
                offset,
                length,
                ..Default::default()
            }],
        }),
        date,
    )
}

/// 剧透照片样例：media.spoiler = true（演示粒子遮罩 + 点击揭示）。
fn spoiler_photo_message(id: i64, date: i64) -> MessageView {
    let mut view = photo_msg(id, false, "own.common.me", "剧透照片", 900, 600, 0, date);
    if let MessageContent::Media(media) = &mut view.content {
        media.spoiler = true;
        // 几十像素的渐变底图：剧透遮罩会先把它磨砂，再叠 0x54 黑底 + 粒子。
        media.photo = Some(crate::store::models::AvatarPhoto {
            id: 1,
            mini: Some(demo_mini_thumbnail()),
            ..Default::default()
        });
    }
    view
}

/// 8×6 的渐变 PNG，模拟 TDLib 的 `minithumbnail`（几十像素的模糊底图）。
fn demo_mini_thumbnail() -> Vec<u8> {
    let mut image = image::RgbaImage::new(8, 6);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        *pixel = image::Rgba([
            (90 + x * 18) as u8,
            (140 + y * 16) as u8,
            (200 - x * 12) as u8,
            255,
        ]);
    }
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("编码 demo minithumbnail");
    bytes
}

fn photo_msg(
    id: i64,
    outgoing: bool,
    sender: &str,
    caption: &str,
    width: i32,
    height: i32,
    album_id: i64,
    date: i64,
) -> MessageView {
    msg(
        id,
        outgoing,
        sender,
        MessageContent::Media(MediaContent {
            media: MediaType::Photo,
            caption: caption.to_owned(),
            width,
            height,
            album_id,
            // 演示素材：有本地样例图时按「已下载」渲染真实像素（采样 / 圆角 / 裁切
            // 这些贴图路径在 demo 里也就能截图验证了）。缺素材时退回渐变占位。
            local_path: demo_photo(),
            ..MediaContent::default()
        }),
        date,
    )
}

/// 演示照片素材：`run-data-demo/demo-media/photo-grid.png`（不入库）。
///
/// 只在 demo 构建里被 [photo_msg] 使用，用来把「真实贴图 + 圆角 + cover 裁切」
/// 这条路径也搬进样式截图，不必等真实会话。
fn demo_photo() -> Option<PathBuf> {
    let path = PathBuf::from("run-data-demo/demo-media/photo-grid.png");
    path.is_file().then_some(path)
}

fn video_msg(
    id: i64,
    outgoing: bool,
    sender: &str,
    caption: &str,
    width: i32,
    height: i32,
    duration: i32,
    date: i64,
) -> MessageView {
    msg(
        id,
        outgoing,
        sender,
        MessageContent::Media(MediaContent {
            media: MediaType::Video,
            caption: caption.to_owned(),
            width,
            height,
            duration,
            // 样式截图要能画「未下载视频」左上角的下载卡片（有 file_id 才会进入该分支），
            // 同时给出大小，展示「时长 / 大小」两行。
            file_id: 900_000 + id as i32,
            file_size: 24_800_000,
            ..MediaContent::default()
        }),
        date,
    )
}

/// 动图（messageAnimation）：无 caption 时走无气泡媒体。
fn animation_msg(
    id: i64,
    outgoing: bool,
    sender: &str,
    caption: &str,
    width: i32,
    height: i32,
    date: i64,
) -> MessageView {
    msg(
        id,
        outgoing,
        sender,
        MessageContent::Media(MediaContent {
            media: MediaType::Animation,
            caption: caption.to_owned(),
            width,
            height,
            ..MediaContent::default()
        }),
        date,
    )
}

fn sticker_msg(id: i64, outgoing: bool, sender: &str, emoji: &str, date: i64) -> MessageView {
    msg(
        id,
        outgoing,
        sender,
        MessageContent::Sticker(StickerItem {
            emoji: emoji.to_owned(),
            ..StickerItem::default()
        }),
        date,
    )
}

fn dice_msg(
    id: i64,
    outgoing: bool,
    sender: &str,
    emoji: &str,
    value: i32,
    date: i64,
) -> MessageView {
    msg(
        id,
        outgoing,
        sender,
        MessageContent::Dice(DiceItem {
            emoji: emoji.to_owned(),
            value,
            ..DiceItem::default()
        }),
        date,
    )
}

fn voice_msg(id: i64, outgoing: bool, sender: &str, duration: i32, date: i64) -> MessageView {
    msg(
        id,
        outgoing,
        sender,
        MessageContent::Voice(VoiceItem {
            duration,
            waveform: vec![
                3, 9, 6, 12, 8, 15, 4, 18, 11, 7, 14, 5, 16, 9, 3, 13, 6, 19, 8, 12, 4, 17,
            ],
            ..VoiceItem::default()
        }),
        date,
    )
}

/// 演示圆视频：和真实链路一样，`local_path` 只在文件可用时才有值。
///
/// 素材优先 `TD_VIDEO_NOTE_DIR`（不入库：自己丢一个方形 mp4 进去即可），
/// 其次 `shots/round/video_note_demo.mp4`（本地 ffmpeg 生成的测试片）。
/// 都没有时保持「没有文件」的状态——正好覆盖「点了播不了 → toast 报错」的分支，
/// 不会静默。
fn video_note_msg(id: i64, outgoing: bool, sender: &str, duration: i32, date: i64) -> MessageView {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("TD_VIDEO_NOTE_DIR") {
        dirs.push(PathBuf::from(dir));
    }
    dirs.push(PathBuf::from("shots/round"));
    let local_path = dirs
        .into_iter()
        .map(|dir| dir.join("video_note_demo.mp4"))
        .find(|path| path.is_file());
    let file_size = local_path
        .as_ref()
        .and_then(|path| std::fs::metadata(path).ok())
        .map(|meta| meta.len() as i64)
        .unwrap_or(0);
    msg(
        id,
        outgoing,
        sender,
        MessageContent::Voice(VoiceItem {
            video_note: true,
            duration,
            // 演示里没有 TDLib file id：App 走本地文件会话（真实链路走 Range 流）。
            file_id: 0,
            file_size,
            local_path,
            ..VoiceItem::default()
        }),
        date,
    )
}

fn file_msg(
    id: i64,
    outgoing: bool,
    sender: &str,
    name: &str,
    size: i64,
    album_id: i64,
    date: i64,
) -> MessageView {
    msg(
        id,
        outgoing,
        sender,
        MessageContent::File(FileItem {
            name: name.to_owned(),
            size,
            album_id,
            ..FileItem::default()
        }),
        date,
    )
}

/// 文件相册里一条的素材（文档 / 音频）。收进结构体，避免构造器参数过多。
struct AlbumFileSpec<'a> {
    name: &'a str,
    size: i64,
    audio: bool,
    duration: i32,
    caption: &'a str,
    album_id: i64,
}

/// 文件相册里的一条（文档 / 音频）：带自己的 caption 与 album_id。
fn album_file_msg(id: i64, sender: &str, spec: AlbumFileSpec<'_>, date: i64) -> MessageView {
    let AlbumFileSpec {
        name,
        size,
        audio,
        duration,
        caption,
        album_id,
    } = spec;
    msg(
        id,
        false,
        sender,
        MessageContent::File(FileItem {
            name: name.to_owned(),
            size,
            audio,
            duration,
            caption: caption.to_owned(),
            album_id,
            ..FileItem::default()
        }),
        date,
    )
}

/// 音乐消息（messageAudio）：标题 / 表演者 / 时长 / 文件大小 / 兜底文件名。
fn audio_card(
    id: i64,
    outgoing: bool,
    sender: &str,
    title: &str,
    performer: &str,
    duration: i32,
    size: i64,
    file_name: &str,
    date: i64,
) -> MessageView {
    msg(
        id,
        outgoing,
        sender,
        MessageContent::File(FileItem {
            name: file_name.to_owned(),
            size,
            audio: true,
            duration,
            performer: performer.to_owned(),
            title: title.to_owned(),
            album_id: 0,
            ..FileItem::default()
        }),
        date,
    )
}

/// 名片消息（messageContact）：user_id = 0 表示来源用户未知（不显示操作行）。
fn contact_card(
    id: i64,
    outgoing: bool,
    sender: &str,
    name: &str,
    phone: &str,
    user_id: i64,
    date: i64,
) -> MessageView {
    msg(
        id,
        outgoing,
        sender,
        MessageContent::Contact(ContactMsg {
            name: name.to_owned(),
            phone: phone.to_owned(),
            user_id,
            deleted: false,
            photo: None,
            accent: None,
            background_emoji: None,
        }),
        date,
    )
}

/// 位置 / 实时位置 / 地点共用的素材。收进结构体，避免构造器参数过多。
struct PlaceSpec<'a> {
    kind: LocationKind,
    title: &'a str,
    address: &'a str,
    latitude: f64,
    longitude: f64,
    live_period: i32,
}

/// 位置 / 实时位置 / 地点共用的构造器。
fn place_card(
    id: i64,
    outgoing: bool,
    sender: &str,
    spec: PlaceSpec<'_>,
    date: i64,
) -> MessageView {
    let PlaceSpec {
        kind,
        title,
        address,
        latitude,
        longitude,
        live_period,
    } = spec;
    msg(
        id,
        outgoing,
        sender,
        MessageContent::Location(LocationMsg {
            kind,
            title: title.to_owned(),
            address: address.to_owned(),
            latitude,
            longitude,
            live_period,
        }),
        date,
    )
}

/// 投票素材：options = (文案, 票数, 百分比, 是否已选, 是否为正确答案)。
/// 收进结构体，避免构造器参数过多。
struct PollSpec<'a> {
    question: &'a str,
    options: &'a [(&'a str, i32, i32, bool, bool)],
    total_voters: i32,
    closed: bool,
    anonymous: bool,
    kind: &'a str,
}

/// 投票的扩展素材：在 [`PollSpec`] 之外补「描述 / 可重投 / 限制原因 / 多选 / 正确答案」。
///
/// 单独一个结构体而不是给 `PollSpec` 加字段：`poll_card` 的既有 4 处调用保持原样，
/// 只有需要演示新形态的样例才走 [`poll_card_full`]。
struct PollFullSpec<'a> {
    question: &'a str,
    /// 投票描述（TDLib `messagePoll.description` 的纯文本）；空 = 没有描述。
    description: &'a str,
    /// (文案, 票数, 百分比, 是否已选)
    options: &'a [(&'a str, i32, i32, bool)],
    total_voters: i32,
    closed: bool,
    anonymous: bool,
    kind: &'a str,
    allow_multiple_answers: bool,
    allow_revoting: bool,
    /// `pollVoteRestrictionReasonXxx` 的 @type；空 = 可投票。
    vote_restriction: &'a str,
    /// 测验正确答案下标（0-based）；None = 没有正确答案数据。
    correct_index: Option<usize>,
}
/// 投票：options = (文案, 票数, 百分比, 是否已选, 是否为正确答案)。
fn poll_card(id: i64, outgoing: bool, sender: &str, spec: PollSpec<'_>, date: i64) -> MessageView {
    let PollSpec {
        question,
        options,
        total_voters,
        closed,
        anonymous,
        kind,
    } = spec;
    // 基础样例用 5 元组带出「是否为正确答案」；完整形态用 correct_index 表达，转一层。
    let correct_index = options.iter().position(|option| option.4);
    let flat: Vec<(&str, i32, i32, bool)> = options
        .iter()
        .map(|(text, voter_count, percent, chosen, _)| (*text, *voter_count, *percent, *chosen))
        .collect();
    poll_card_full(
        id,
        outgoing,
        sender,
        PollFullSpec {
            question,
            // 基础样例不带描述：用来对照「没有描述时不占位」。
            description: "",
            options: &flat,
            total_voters,
            closed,
            anonymous,
            kind,
            allow_multiple_answers: false,
            allow_revoting: false,
            vote_restriction: "",
            correct_index,
        },
        date,
    )
}

/// 投票（完整版）：带描述 / 可重投 / 投票限制 / 多选 / 测验正确答案。
fn poll_card_full(
    id: i64,
    outgoing: bool,
    sender: &str,
    spec: PollFullSpec<'_>,
    date: i64,
) -> MessageView {
    let PollFullSpec {
        question,
        description,
        options,
        total_voters,
        closed,
        anonymous,
        kind,
        allow_multiple_answers,
        allow_revoting,
        vote_restriction,
        correct_index,
    } = spec;
    let options = options
        .iter()
        .enumerate()
        .map(|(index, (text, voter_count, percent, chosen))| PollOption {
            index: index as i32,
            id: format!("mock-option-{index}"),
            text_entities: Vec::new(),
            text: (*text).to_owned(),
            voter_count: *voter_count,
            percent: *percent,
            chosen: *chosen,
            being_chosen: false,
            correct: correct_index == Some(index),
            recent_voters: Vec::new(),
            media: None,
        })
        .collect();
    msg(
        id,
        outgoing,
        sender,
        MessageContent::Poll(PollMsg {
            question: question.to_owned(),
            question_entities: Vec::new(),
            media: None,
            description: description.to_owned(),
            description_entities: Vec::new(),
            options,
            total_voters,
            closed,
            anonymous,
            kind: kind.to_owned(),
            allow_multiple_answers,
            allow_revoting,
            can_see_results: true,
            explanation: String::new(),
            explanation_entities: Vec::new(),
            explanation_media: None,
            vote_restriction: vote_restriction.to_owned(),
        }),
        date,
    )
}

fn call_card(
    id: i64,
    outgoing: bool,
    sender: &str,
    video: bool,
    duration: i32,
    reason: &str,
    date: i64,
) -> MessageView {
    msg(
        id,
        outgoing,
        sender,
        MessageContent::Call(CallMsg {
            outgoing,
            video,
            duration,
            reason: reason.to_owned(),
        }),
        date,
    )
}

/// 带真实 TDLib content 参数的示例服务消息。
///
/// 服务消息文案现在由 `ui::pages::message::service` 语言包 key 生成
/// 示例数据必须给出真实字段，否则会（正确地）显示「缺字段」错误行——
/// 这正是「不兜底」的预期行为，但示例数据本身应当自洽。
fn service_msg_with(
    id: i64,
    sender: &str,
    sender_id: i64,
    outgoing: bool,
    content: serde_json::Value,
    date: i64,
) -> MessageView {
    service_msg_with_names(id, sender, sender_id, outgoing, content, date, Vec::new())
}

/// 同上，另带文案里要显示的其他用户名（真实链路由解析期按 users 表填）。
fn service_msg_with_names(
    id: i64,
    sender: &str,
    sender_id: i64,
    outgoing: bool,
    content: serde_json::Value,
    date: i64,
    member_names: Vec<String>,
) -> MessageView {
    let kind = content
        .get("@type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut view = msg(
        id,
        outgoing,
        sender,
        MessageContent::Service(ServiceMsg {
            kind,
            text: String::new(),
            data: content,
            member_names,
            checklist: None,
        }),
        date,
    );
    view.sender_id = sender_id;
    view
}

/// 回应验收夹具：覆盖 `ReactionsPanel` 的三种形态。
///
/// 1. 有未知回应者（`count > recent_senders.len()`）→ 显示数字；
/// 2. 回应者全已知 → 画头像行（最多 3 个）；
/// 3. 自己选中 → 实心选中色。
///
/// 头像行里的回应者带一张真实照片（`sender_photos`）：只给名字 / 配色时画的是首字母
/// 色块，看不出「真实头像」这条路径对不对（实际使用反馈「头像没有显示图像」）。
fn reaction_fixture(id: i64, sender: &str, date: i64) -> MessageView {
    let mut view = message(id, false, sender, "回应形态验收", date);
    let names = |list: &[&str]| list.iter().map(|name| Some((*name).to_owned())).collect();
    // 演示头像：用应用自带的图标当照片像素（`avatars::paint` 走同一套解码 + 圆角烘焙）。
    let photo = || {
        Some(crate::store::models::AvatarPhoto {
            id: 0,
            mini: None,
            file_id: 0,
            file_unique_id: String::new(),
            local_path: Some(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/app/icon-512.png"),
            ),
            has_animation: false,
            animation: None,
        })
    };
    view.reactions = vec![
        // 数字：3 个回应但只知道 2 个回应者。
        Reaction {
            emoji: "\u{1F44D}".to_owned(),
            count: 3,
            recent_senders: vec![3003, 3004],
            sender_names: names(&["测试用户C", "测试用户D"]),
            sender_accents: vec![Some(1), Some(0)],
            sender_photos: vec![photo(), photo()],
            ..Default::default()
        },
        // 头像行：2 个回应，回应者都已知。
        Reaction {
            emoji: "\u{1F389}".to_owned(),
            count: 2,
            recent_senders: vec![3005, 3006],
            sender_names: names(&["测试用户E", "测试用户F"]),
            sender_accents: vec![Some(4), Some(7)],
            // 一个带照片、一个不带：同时验收「真实头像」与「首字母色块」两条路径。
            sender_photos: vec![photo(), None],
            ..Default::default()
        },
        // 选中态：自己选过。
        Reaction {
            emoji: "\u{1F525}".to_owned(),
            // 计数 == 已知回应者数：画头像行（实心药丸）。
            count: 2,
            chosen: true,
            // 头像行形态的选中态：实心选中底色 + 真实头像。
            recent_senders: vec![3001, 3002],
            sender_names: names(&["测试用户A", "测试用户B"]),
            sender_accents: vec![Some(3), Some(1)],
            sender_photos: vec![photo(), photo()],
            ..Default::default()
        },
    ];
    view
}

/// 标签验收夹具（`messageReactions.are_tags`）：旗形尖端 + 孔洞。
fn tag_fixture(id: i64, sender: &str, outgoing: bool, date: i64) -> MessageView {
    let mut view = message(id, outgoing, sender, "标签形态验收", date);
    view.reactions_are_tags = true;
    view.reactions = vec![
        Reaction {
            emoji: "\u{1F525}".to_owned(),
            count: 17,
            ..Default::default()
        },
        Reaction {
            emoji: "\u{1F4CC}".to_owned(),
            count: 4,
            ..Default::default()
        },
    ];
    view
}

/// 服务消息 + 回应的验收夹具：回应必须画在居中事件行**下面**并整块居中。
///
/// 用 `👍 1` 而不是头像行：`recent_senders` 留空，界面按 `ReactionsPanel` 的
/// 「总数 > 已知回应者」规则显示数字。
fn service_with_reaction(id: i64, date: i64) -> MessageView {
    let mut view = service_msg_with(
        id,
        "测试用户E",
        3005,
        false,
        serde_json::json!({
            "@type": "messagePinMessage",
            "message_id": 131,
        }),
        date,
    );
    view.reactions = vec![Reaction {
        emoji: "\u{1F44D}".to_owned(),
        count: 1,
        ..Default::default()
    }];
    view
}

/// 清单（messageChecklist）演示数据：真实 TDLib checklist 形状，任务文案为测试占位。
fn checklist_msg(id: i64, sender: &str, date: i64) -> MessageView {
    let task = |task_id: i64, text: &str, completion_date: i64| {
        serde_json::json!({
            "id": task_id,
            "text": { "text": text, "entities": [] },
            "completed_by": null,
            "completion_date": completion_date
        })
    };
    let data = serde_json::json!({
        "@type": "messageChecklist",
        "list": {
            "@type": "checklist",
            "title": {
                "text": "消息展示检查项",
                "entities": [{
                    "offset": 0,
                    "length": 7,
                    "type": { "@type": "textEntityTypeBold" }
                }]
            },
            "tasks": [
                task(1, "📝 文本与实体", 0),
                task(2, "🖼️ 媒体与相册", date),
                task(3, "📎 文件与音乐", 0),
                task(4, "📊 投票与清单", date),
                task(5, "🧩 服务消息", 0),
                task(6, "🧪 长尾卡片", 0)
            ],
            "others_can_add_tasks": true,
            "can_add_tasks": true,
            "others_can_mark_tasks_as_done": true,
            "can_mark_tasks_as_done": true
        },
        "can_be_saved": true,
        "has_timestamped_media": false,
        "is_channel_post": false,
        "is_from_offline": false,
        "contains_unread_mention": false
    });
    let text = super::models::content_text(&data);
    let mut view = msg(
        id,
        false,
        sender,
        MessageContent::Raw(RawContent {
            kind: "messageChecklist".to_owned(),
            data,
        }),
        date,
    );
    view.text = text;
    view
}

/// 普通文本 + `TextUrl` 实体：正文只显示蓝色 `123`，实际实体链接藏在 url 字段。
fn link_text_msg(id: i64, sender: &str, date: i64) -> MessageView {
    let text = "普通文本：123";
    let prefix = "普通文本：";
    let label = "123";
    let offset = prefix.encode_utf16().count() as i32;
    let length = label.encode_utf16().count() as i32;
    msg(
        id,
        false,
        sender,
        MessageContent::Text(TextContent {
            text: text.to_owned(),
            preview: None,
            entities: vec![TextEntity {
                kind: "textEntityTypeTextUrl".to_owned(),
                offset,
                length,
                url: "https://example.com/demo".to_owned(),
                ..Default::default()
            }],
        }),
        date,
    )
}

/// 带日期实体（textEntityTypeDateTime）的文本消息：正文按 unix_time 重算后显示绝对时间。
fn date_entity_msg(id: i64, sender: &str, unix_time: i64, date: i64) -> MessageView {
    let format = crate::data::text::DateFormatting::Absolute {
        time: crate::data::text::DatePart::Short,
        date: crate::data::text::DatePart::Short,
        day_of_week: false,
    };
    let formatted = crate::data::text::date_entity_text(unix_time, format, unix_time);
    let prefix = "【日期实体】测试时间：";
    let text = format!("{prefix}{formatted}");
    let offset = prefix.encode_utf16().count() as i32;
    let length = formatted.encode_utf16().count() as i32;
    msg(
        id,
        false,
        sender,
        MessageContent::Text(TextContent {
            text,
            preview: None,
            entities: vec![TextEntity {
                kind: "textEntityTypeDateTime".to_owned(),
                offset,
                length,
                unix_time: unix_time as i32,
                date_formatting: Some(format),
                ..Default::default()
            }],
        }),
        date,
    )
}

/// 行内代码测试消息：占位编号使用 code 实体，不含任何真实账号 / 金额。
fn code_text_msg(id: i64, sender: &str, date: i64) -> MessageView {
    let prefix = "【行内代码】编号 ";
    let code_one = "DEMO-0001";
    let middle = "，数量 ";
    let code_two = "0000";
    let suffix = "，状态 ";
    let code_three = "OK";
    let text = format!("{prefix}{code_one}{middle}{code_two}{suffix}{code_three}");
    let entity = |kind: &str, offset: usize, length: usize| TextEntity {
        kind: kind.to_owned(),
        offset: offset as i32,
        length: length as i32,
        ..Default::default()
    };
    let first = prefix.encode_utf16().count();
    let second = first + code_one.encode_utf16().count() + middle.encode_utf16().count();
    let third = second + code_two.encode_utf16().count() + suffix.encode_utf16().count();
    msg(
        id,
        false,
        sender,
        MessageContent::Text(TextContent {
            text,
            preview: None,
            entities: vec![
                entity("textEntityTypeCode", first, code_one.encode_utf16().count()),
                entity(
                    "textEntityTypeCode",
                    second,
                    code_two.encode_utf16().count(),
                ),
                entity(
                    "textEntityTypeCode",
                    third,
                    code_three.encode_utf16().count(),
                ),
            ],
        }),
        date,
    )
}

/// 长尾卡片消息：RawContent 只带最小占位字段，渲染分支会退回通用卡片文案。
fn raw_card_msg(
    id: i64,
    kind: &str,
    sender: &str,
    date: i64,
    data: serde_json::Value,
) -> MessageView {
    msg(
        id,
        false,
        sender,
        MessageContent::Raw(RawContent {
            kind: kind.to_owned(),
            data,
        }),
        date,
    )
}

/// 格式化文本样例：覆盖粗体 / 斜体 / 下划线 / 删除线 / 剧透 / 代码 / 引用 / 提及等实体。
fn formatted_text_msg(id: i64, sender: &str, date: i64) -> MessageView {
    let mut text = String::from("【文本实体】以下展示行内格式：\n");
    let mut entities: Vec<TextEntity> = Vec::new();
    let mut add = |prefix: &str, styled: &str, kind: &str, url: &str| {
        text.push_str(prefix);
        let offset = text.encode_utf16().count();
        text.push_str(styled);
        let length = styled.encode_utf16().count();
        entities.push(TextEntity {
            kind: kind.to_owned(),
            offset: offset as i32,
            length: length as i32,
            url: url.to_owned(),
            ..Default::default()
        });
        text.push('\n');
    };
    add("粗体：", "加粗文字", "textEntityTypeBold", "");
    add("斜体：", "斜体文字", "textEntityTypeItalic", "");
    add("下划线：", "下划线文字", "textEntityTypeUnderline", "");
    add("删除线：", "删除线文字", "textEntityTypeStrikethrough", "");
    add("剧透：", "被遮住的文字", "textEntityTypeSpoiler", "");
    add("行内代码：", "inline_code", "textEntityTypeCode", "");
    add("预格式块：", "pre block", "textEntityTypePre", "");
    add(
        "文本链接：",
        "示例链接",
        "textEntityTypeTextUrl",
        "https://example.com/formatted",
    );
    add(
        "原始链接：",
        "https://example.com/demo",
        "textEntityTypeUrl",
        "",
    );
    add("提及：", "@demo_user_a", "textEntityTypeMention", "");
    add("标签：", "#测试标签", "textEntityTypeHashtag", "");
    add("货币：", "$DEMO", "textEntityTypeCashtag", "");
    add("命令：", "/demo_command", "textEntityTypeBotCommand", "");
    add(
        "邮箱：",
        "demo@example.com",
        "textEntityTypeEmailAddress",
        "",
    );
    add("电话：", "+00 000 0000", "textEntityTypePhoneNumber", "");
    msg(
        id,
        false,
        sender,
        MessageContent::Text(TextContent {
            text,
            preview: None,
            entities,
        }),
        date,
    )
}

/// 会话 1005「全部消息展示」：按测试项顺序列出文本、媒体、文件、互动、服务与长尾消息。
///
/// 时间轴分「昨天」「今天」两段，发送者在测试用户 A–F、机器人与自己之间切换，
/// 用来验证分组首行、连续消息合并、日期分隔与左右对齐。
fn demo_showcase(base: i64) -> Vec<MessageView> {
    let today = base - 600;
    let yesterday = today - 86_400;
    let mut views: Vec<MessageView> = Vec::new();

    // ── 昨天：机器人 / 文本 / 实体 / 媒体 / 文件 ──────────────────────────
    // 1. 机器人内联键盘（首屏即可检查各类型按钮角标）。
    views.push(inline_keyboard_msg(1, false, yesterday - 60));

    // 2. 服务消息：加人（名字由用户实体表解析）。
    views.push(service_msg_with_names(
        2,
        "测试用户A",
        3001,
        false,
        serde_json::json!({
            "@type": "messageChatAddMembers",
            "member_user_ids": [3002],
        }),
        yesterday,
        vec!["测试用户B".to_owned()],
    ));

    // 3. 普通文本；4. 回复；5. 手动引用。
    views.push(message(
        3,
        false,
        "测试用户B",
        "【文本】普通文本消息",
        yesterday + 60,
    ));
    let mut reply = message(
        4,
        false,
        "测试用户A",
        "【回复】引用上一条消息",
        yesterday + 120,
    );
    reply.reply_to = Some(ReplyPreview {
        sender: "测试用户B".to_owned(),
        text: "【文本】普通文本消息".to_owned(),
        kind: "messageText".to_owned(),
        accent: Some(6),
        background_emoji: Some(DEMO_REPLY_PATTERN_EMOJI_ID),
        ..ReplyPreview::default()
    });
    reply.reply_to_id = 3;
    views.push(reply);
    let mut quoted = message(
        5,
        false,
        "测试用户C",
        "【引用】手动引用多行文本",
        yesterday + 160,
    );
    quoted.reply_to = Some(ReplyPreview {
        sender: "测试用户B".to_owned(),
        text: "【引用原文】第一行\n第二行\n第三行".to_owned(),
        kind: "messageText".to_owned(),
        quote: true,
        accent: Some(6),
        background_emoji: Some(DEMO_REPLY_PATTERN_EMOJI_ID),
        ..ReplyPreview::default()
    });
    quoted.reply_to_id = 3;
    views.push(quoted);

    // 6. 文本实体；7. 蓝色标签指向隐藏链接；8. 链接预览；9. 日期实体；10. 剧透文本。
    views.push(formatted_text_msg(6, "测试用户C", yesterday + 200));
    views.push(link_text_msg(7, "测试用户A", yesterday + 240));
    views.push(text_with_preview(
        8,
        true,
        "own.common.me",
        "【链接预览】一条带预览卡片的文本",
        "example.com",
        "示例链接预览标题",
        "这里是示例摘要文字，用于验证预览卡片排版。",
        yesterday + 280,
    ));
    views.push(date_entity_msg(
        9,
        "测试用户C",
        yesterday + 3600,
        yesterday + 320,
    ));
    views.push(spoiler_text_message(10, yesterday + 360));

    // 11. 贴纸；12. 骰子。
    views.push(sticker_msg(11, false, "测试用户B", "🐶", yesterday + 400));
    let mut animated = sticker_msg(81, false, "测试用户B", "🐱", yesterday + 415);
    if let MessageContent::Sticker(item) = &mut animated.content {
        item.animated = true;
        item.format = StickerFormat::Tgs;
        item.width = 512;
        item.height = 512;
        item.local_path = demo_sticker_source();
    }
    views.push(animated);
    views.push(dice_msg(12, false, "测试用户B", "🎲", 5, yesterday + 430));
    views.push(member_tag_demo_message(
        83,
        "测试成员",
        "测试标签",
        yesterday + 450,
    ));

    // 13–18. 图片：带说明 / 无说明 / 4 张相册。
    views.push(photo_msg(
        13,
        false,
        "测试用户C",
        "【图片】带说明文字的单张图片",
        1200,
        900,
        0,
        yesterday + 500,
    ));
    views.push(photo_msg(
        14,
        false,
        "测试用户C",
        "",
        900,
        1200,
        0,
        yesterday + 540,
    ));
    views.push(spoiler_photo_message(82, yesterday + 555));
    for (index, (width, height)) in [(1200, 900), (900, 1200), (1600, 900), (1000, 1000)]
        .into_iter()
        .enumerate()
    {
        views.push(photo_msg(
            15 + index as i64,
            false,
            "测试用户C",
            if index == 0 {
                "【相册】第一张带说明"
            } else {
                ""
            },
            width,
            height,
            880,
            yesterday + 580,
        ));
    }
    // 19. 视频（带说明）。
    views.push(video_msg(
        19,
        false,
        "测试用户C",
        "【视频】带说明的视频消息",
        1280,
        720,
        42,
        yesterday + 640,
    ));
    // 20. 动图；21–22. 语音（转写 / 已听）；23–24. 音乐（有标题 / 无标题）；25. 圆视频。
    views.push(animation_msg(
        20,
        false,
        "测试用户B",
        "【动图】GIF / 静音循环动画",
        480,
        270,
        yesterday + 700,
    ));
    let mut voice = voice_msg(21, false, "测试用户D", 8, yesterday + 760);
    if let MessageContent::Voice(item) = &mut voice.content {
        item.transcript = Some("【语音转文字】语音消息的转写结果。".to_owned());
    }
    views.push(voice);
    let mut listened = voice_msg(22, false, "测试用户D", 5, yesterday + 800);
    if let MessageContent::Voice(item) = &mut listened.content {
        item.listened = true;
    }
    views.push(listened);
    views.push(audio_card(
        23,
        false,
        "测试用户F",
        "测试音频",
        "示例作者",
        214,
        4_800_000,
        "demo-audio.mp3",
        yesterday + 860,
    ));
    views.push(audio_card(
        24,
        false,
        "测试用户C",
        "",
        "",
        327,
        8_400_000,
        "demo-voice-unnamed.mp3",
        yesterday + 920,
    ));
    views.push(video_note_msg(25, false, "测试用户C", 7, yesterday + 980));

    // 26. 普通消息 + 回应（未知回应者数字）；27. 回应三种形态；28. 标签形态。
    let mut note = message(
        26,
        false,
        "测试用户F",
        "【回应】带数字回应的普通消息",
        yesterday + 1040,
    );
    note.reactions = vec![Reaction {
        emoji: "🎧".to_owned(),
        count: 2,
        ..Default::default()
    }];
    views.push(note);
    views.push(reaction_fixture(27, "测试用户B", yesterday + 1100));
    views.push(tag_fixture(28, "测试用户C", false, yesterday + 1140));

    // 29–34. 文件：单文件、归档、文件相册。
    views.push(file_msg(
        29,
        false,
        "测试用户D",
        "测试文档.pdf",
        2_450_000,
        0,
        yesterday + 1200,
    ));
    views.push(file_msg(
        30,
        false,
        "测试用户A",
        "测试归档.zip",
        128_000_000,
        0,
        yesterday + 1240,
    ));
    views.push(album_file_msg(
        31,
        "测试用户D",
        AlbumFileSpec {
            name: "测试评审材料.pdf",
            size: 2_450_000,
            audio: false,
            duration: 0,
            caption: "【文件相册】第一条：文档",
            album_id: 890,
        },
        yesterday + 1280,
    ));
    views.push(album_file_msg(
        32,
        "测试用户D",
        AlbumFileSpec {
            name: "测试设计稿.fig",
            size: 18_600_000,
            audio: false,
            duration: 0,
            caption: "",
            album_id: 890,
        },
        yesterday + 1285,
    ));
    views.push(album_file_msg(
        33,
        "测试用户D",
        AlbumFileSpec {
            name: "测试录音.m4a",
            size: 6_200_000,
            audio: true,
            duration: 128,
            caption: "【文件相册】音频",
            album_id: 890,
        },
        yesterday + 1290,
    ));
    views.push(album_file_msg(
        34,
        "测试用户D",
        AlbumFileSpec {
            name: "测试素材归档.zip",
            size: 128_000_000,
            audio: false,
            duration: 0,
            caption: "",
            album_id: 890,
        },
        yesterday + 1295,
    ));

    // 35. 置顶服务消息（引用上面的文件消息）。
    let mut pin = service_msg_with(
        35,
        "测试用户D",
        3004,
        false,
        serde_json::json!({ "@type": "messagePinMessage", "message_id": 29 }),
        yesterday + 1360,
    );
    pin.reply_to = Some(ReplyPreview {
        kind: "messageDocument".to_owned(),
        text: "测试文档.pdf".to_owned(),
        sender: "测试用户D".to_owned(),
        sender_id: 3004,
        ..Default::default()
    });
    views.push(pin);

    // 36. 服务消息 + 回应；37. 富文本棋盘按钮；38. 富文本轮播。
    views.push(service_with_reaction(36, yesterday + 1420));
    views.push(rich_chess_buttons_msg(
        37,
        false,
        "测试机器人",
        yesterday + 1480,
    ));
    views.push(rich_slideshow_fixture(38, "测试频道", yesterday + 1560));

    // 39–41. 壁纸服务消息（同款提示 / 渐变卡片 / 照片卡片）；42. 换头像；43. 社区卡片。
    views.push(wallpaper_same_message(39, "测试用户D", yesterday + 1620));
    views.push(wallpaper_card_message(40, "测试用户D", yesterday + 1680));
    views.push(wallpaper_photo_message(41, "测试用户D", yesterday + 1740));
    views.push(avatar_change_message(42, "测试用户D", yesterday + 1800));
    views.push(community_service_message(
        43,
        DEMO_COMMUNITY_ID,
        yesterday + 1860,
    ));

    // ── 今天：联系人 / 位置 / 投票 / 通话 / 清单 / 长尾卡片 ───────────────
    views.push(service_msg_with(
        44,
        "测试用户A",
        3001,
        false,
        serde_json::json!({ "@type": "messageChatChangeTitle", "title": "全部消息展示" }),
        today,
    ));
    let mut edited = message(
        45,
        false,
        "测试用户B",
        "【已编辑】这条消息被编辑过",
        today + 40,
    );
    edited.edited = true;
    views.push(edited);
    views.push(message(
        46,
        true,
        "own.common.me",
        "【自己发送】右对齐的测试消息",
        today + 80,
    ));

    let mut contact = contact_card(
        47,
        false,
        "测试用户C",
        "测试名片用户",
        "+00 000 0000",
        DEMO_CONTACT_CARD_USER_ID,
        today + 140,
    );
    if let MessageContent::Contact(item) = &mut contact.content {
        item.background_emoji = Some(DEMO_REPLY_PATTERN_EMOJI_ID);
    }
    views.push(contact);
    views.push(contact_card(
        48,
        false,
        "测试用户D",
        "测试联系人",
        "",
        0,
        today + 180,
    ));

    // 位置：普通位置 / 实时位置 / 地点（坐标与地址均为占位）。
    views.push(place_card(
        49,
        false,
        "测试用户C",
        PlaceSpec {
            kind: LocationKind::Location,
            title: "",
            address: "",
            latitude: 30.0,
            longitude: 120.0,
            live_period: 0,
        },
        today + 240,
    ));
    views.push(place_card(
        50,
        false,
        "测试用户C",
        PlaceSpec {
            kind: LocationKind::LiveLocation,
            title: "",
            address: "",
            latitude: 30.001,
            longitude: 120.001,
            live_period: 7200,
        },
        today + 300,
    ));
    views.push(place_card(
        51,
        false,
        "测试用户C",
        PlaceSpec {
            kind: LocationKind::Venue,
            title: "测试场所（虚构）",
            address: "示例路 1 号",
            latitude: 30.002,
            longitude: 120.002,
            live_period: 0,
        },
        today + 360,
    ));

    // 投票：普通 / 测验 / 带描述与媒体。
    views.push(poll_card(
        52,
        false,
        "测试用户D",
        PollSpec {
            question: "【投票】普通投票",
            options: &[
                ("选项 A", 5, 45, false, false),
                ("选项 B", 3, 27, true, false),
                ("选项 C", 2, 18, false, false),
                ("选项 D", 1, 10, false, false),
            ],
            total_voters: 11,
            closed: false,
            anonymous: true,
            kind: "pollTypeRegular",
        },
        today + 420,
    ));
    views.push(poll_card(
        53,
        false,
        "测试用户C",
        PollSpec {
            question: "【投票】测验模式（单选）",
            options: &[
                ("选项 A", 2, 20, true, false),
                ("选项 B", 6, 60, false, true),
                ("选项 C", 2, 20, false, false),
            ],
            total_voters: 10,
            closed: true,
            anonymous: false,
            kind: "pollTypeQuiz",
        },
        today + 480,
    ));

    // 通话：未接 / 拨出语音 / 呼入视频。
    views.push(call_card(
        54,
        false,
        "测试用户F",
        false,
        0,
        "callDiscardReasonMissed",
        today + 540,
    ));
    views.push(call_card(
        55,
        true,
        "own.common.me",
        false,
        332,
        "callDiscardReasonHungUp",
        today + 600,
    ));
    views.push(call_card(
        56,
        false,
        "测试用户D",
        true,
        65,
        "callDiscardReasonHungUp",
        today + 660,
    ));

    // 57. 置顶服务消息 + 权限/主题/自动删除等基础服务消息。
    views.push(service_msg_with(
        57,
        "测试用户A",
        3001,
        false,
        serde_json::json!({ "@type": "messagePinMessage", "message_id": 44 }),
        today + 720,
    ));
    views.push(service_msg_with(
        58,
        "测试用户A",
        3001,
        false,
        serde_json::json!({ "@type": "messageChatSetTheme", "theme_name": "测试主题" }),
        today + 780,
    ));
    views.push(service_msg_with(59, "测试用户A", 3001, false, serde_json::json!({ "@type": "messageChatSetMessageAutoDeleteTime", "message_auto_delete_time": 604800 }), today + 840));
    views.push(service_msg_with(
        60,
        "测试用户A",
        3001,
        false,
        serde_json::json!({ "@type": "messageScreenshotTaken" }),
        today + 900,
    ));

    // 61. 清单；62. 行内代码（原 63 引用块样例已移除，编号 64+ 保持不变）。
    views.push(checklist_msg(61, "测试用户C", today + 960));
    views.push(code_text_msg(62, "测试机器人", today + 1020));

    // 64–79. 长尾卡片：RawContent 的全部通用形态（字段只给占位，缺失走通用摘要）。
    let raw_cases: [(&str, serde_json::Value); 16] = [
        (
            "messageWidget",
            serde_json::json!({ "@type": "messageWidget", "url": "https://example.com/widget", "title": "示例网页小部件" }),
        ),
        ("messageGift", serde_json::json!({ "@type": "messageGift" })),
        (
            "messageUpgradedGift",
            serde_json::json!({ "@type": "messageUpgradedGift" }),
        ),
        (
            "messageGiveaway",
            serde_json::json!({ "@type": "messageGiveaway" }),
        ),
        (
            "messageGiveawayCreated",
            serde_json::json!({ "@type": "messageGiveawayCreated" }),
        ),
        (
            "messageGiveawayCompleted",
            serde_json::json!({ "@type": "messageGiveawayCompleted" }),
        ),
        (
            "messageGiveawayWinners",
            serde_json::json!({ "@type": "messageGiveawayWinners" }),
        ),
        (
            "messageGiveawayPrizeStars",
            serde_json::json!({ "@type": "messageGiveawayPrizeStars" }),
        ),
        (
            "messagePaidMedia",
            serde_json::json!({ "@type": "messagePaidMedia" }),
        ),
        (
            "messageInvoice",
            serde_json::json!({ "@type": "messageInvoice", "title": "测试账单", "description": "示例账单说明", "total_amount": 100, "currency": "USD" }),
        ),
        (
            "messageRefundedUpgradedGift",
            serde_json::json!({ "@type": "messageRefundedUpgradedGift" }),
        ),
        (
            "messageTonWalletTransfer",
            serde_json::json!({ "@type": "messageTonWalletTransfer" }),
        ),
        (
            "messageGame",
            serde_json::json!({ "@type": "messageGame", "title": "测试游戏" }),
        ),
        (
            "messageGameScore",
            serde_json::json!({ "@type": "messageGameScore" }),
        ),
        (
            "messageStory",
            serde_json::json!({ "@type": "messageStory" }),
        ),
        (
            "messageUnsupported",
            serde_json::json!({ "@type": "messageUnsupported" }),
        ),
    ];
    for (index, (kind, data)) in raw_cases.into_iter().enumerate() {
        views.push(raw_card_msg(
            64 + index as i64,
            kind,
            "测试机器人",
            today + 1140 + index as i64 * 30,
            data,
        ));
    }

    // 80. 带媒体的投票（选择界面）：图片 / 位置 / 链接 / 纯文字选项。
    let mut selection_poll = poll_card_full(
        80,
        false,
        "测试用户C",
        PollFullSpec {
            question: "【投票】带媒体的投票",
            description: "核对选项对齐与媒体预览",
            options: &[
                ("图片选项", 0, 0, false),
                ("位置选项", 0, 0, false),
                ("链接选项", 0, 0, false),
                ("纯文字选项", 0, 0, false),
            ],
            total_voters: 0,
            closed: false,
            anonymous: true,
            kind: "pollTypeRegular",
            allow_multiple_answers: false,
            allow_revoting: true,
            vote_restriction: "",
            correct_index: None,
        },
        today + 1640,
    );
    if let MessageContent::Poll(poll) = &mut selection_poll.content {
        poll.media = Some(PollMediaItem {
            kind: PollMediaKind::Audio,
            photo: Some(crate::store::models::AvatarPhoto {
                file_id: 0,
                local_path: Some(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("assets/app/icon-512.png"),
                ),
                ..Default::default()
            }),
            file_name: "demo-audio.mp3".to_owned(),
            performer: "示例作者".to_owned(),
            duration: 125,
            ..Default::default()
        });
        poll.options[0].media = Some(PollMediaItem {
            kind: PollMediaKind::Photo,
            photo: Some(crate::store::models::AvatarPhoto {
                file_id: 0,
                local_path: Some(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("assets/app/icon-512.png"),
                ),
                ..Default::default()
            }),
            width: 512,
            height: 512,
            ..Default::default()
        });
        poll.options[1].media = Some(PollMediaItem {
            kind: PollMediaKind::Location,
            location_text: "示例位置".to_string(),
            latitude: 30.0,
            longitude: 120.0,
            ..Default::default()
        });
        poll.options[2].media = Some(PollMediaItem {
            kind: PollMediaKind::Link,
            url: "https://example.com".to_string(),
            ..Default::default()
        });
    }
    views.push(selection_poll);

    for view in &mut views {
        view.sync_legacy_sticker();
    }
    views
}
