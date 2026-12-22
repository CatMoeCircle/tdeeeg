//! 示例数据：`--features demo` 使用的主对话列表与消息区内容。
//! 默认构建（TDLib 真实数据）不会编译本模块。
//!
//! 覆盖列表 UI 的各种展示状态：置顶、静音、未读角标（3/12/128/99+）、在线、
//! 蓝 V 频道、骗子、机器人、收藏夹、私密会话、正在输入、自己发的消息（"你："）、
//! 群组发送者、媒体预览、草稿、论坛；另有归档列表（`mock_archived_chats`）与
//! 联系人列表（`mock_contacts`）的演示数据。所有标题与文案均为虚构，不含真实账号信息。

use std::path::PathBuf;

use super::message::*;
use super::models::{ChatItem, ChatKind, ContactItem, MediaKind, MessageView};

// 话题演示数据集中在 store::mock_topics（三种布局 + 频道私信），这里统一导出。
pub use super::mock_topics::*;

/// demo 回复头 / 名片底纹使用的自定义 emoji id（`app/init.rs` 注册了本地 TGS 路径）。
const DEMO_REPLY_PATTERN_EMOJI_ID: i64 = 900_008;
/// 名片 demo 指向的虚拟用户 id（与 `DEMO_COMMUNITY_ID` 同值但属于 users 表）。
const DEMO_CONTACT_CARD_USER_ID: i64 = 7001;

/// 主列表演示会话：18 条（含 4 个本项目的官方频道示例），order 严格递减，`ChatStore::sorted()` 排序稳定。
/// 其中「官方频道」演示文件夹（id 见 `DEMO_OFFICIAL_CHANNELS_FOLDER_ID`）只含 2201–2204 四个软件官方频道。
///
/// 覆盖状态：
/// - 置顶：1001、1002；静音：1005、1006
/// - 未读：1002=3、1003=12、1005=128、1006=1000（UI 显示 99+）
/// - 在线/正在输入：1004；蓝 V 频道：1003、1010；骗子：1006；机器人：1007
/// - 收藏夹：1001；私密会话：1008；草稿：1009；论坛：1014
/// - 群组发送者：1002、1005、1009、1014；媒体预览覆盖 Photo/Video/Sticker/Voice/File/Link
pub fn mock_chats() -> Vec<ChatItem> {
    let two_days_ago = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
        - 2 * 86_400;
    let custom_preview = "🤖 新版客户端 12.1 已发布：话题分组、AI 摘要";
    let custom_preview_emoji = (0, "🤖".len(), 900_006);
    let mut items = vec![
        // 0a. 本地视频：demo 里直接读系统「视频」目录，点开就播。
        ChatItem {
            id: 1101,
            title: "本地视频".to_owned(),
            last_message: format!(
                "{} 个视频 · 点开即播",
                scan_media(dirs::video_dir(), VIDEO_EXTS, 24).len()
            ),
            order: 1_002_000,
            kind: ChatKind::Private,
            pinned: true,
            accent: 2,
            time_text: "LessMinuteAgo".to_owned(),
            media: Some(MediaKind::File),
            ..Default::default()
        },
        // 0b. 本地音乐：demo 里直接读系统「音乐」目录，点开进播放器。
        ChatItem {
            id: 1102,
            title: "AudioSearchLocal".to_owned(),
            last_message: format!(
                "{} 首音频 · 点开即播",
                scan_media(dirs::audio_dir(), AUDIO_EXTS, 24).len()
            ),
            order: 1_001_500,
            kind: ChatKind::Private,
            pinned: true,
            accent: 6,
            time_text: "LessMinuteAgo".to_owned(),
            media: Some(MediaKind::File),
            ..Default::default()
        },
        // 1. 收藏夹（Saved Messages）：置顶、自己发的消息、文件预览
        ChatItem {
            id: 1001,
            title: "保存的消息".to_owned(),
            last_message: "会议纪要：下周三 10:00 产品评审，材料见附件。".to_owned(),
            order: 1_000_000,
            kind: ChatKind::Saved,
            pinned: true,
            outgoing: true,
            accent: 4,
            time_text: "14:32".to_owned(),
            media: Some(MediaKind::File),
            ..Default::default()
        },
        // 2. 置顶群组：群组发送者 + 未读 3 + 图片预览
        ChatItem {
            id: 1002,
            title: "设计组 · 3 人".to_owned(),
            last_message: "间距我调到 8 了，你在 Figma 里看下。".to_owned(),
            unread: 3,
            order: 999_000,
            kind: ChatKind::Group,
            pinned: true,
            sender: Some("阿泽".to_owned()),
            accent: 1,
            time_text: "14:28".to_owned(),
            media: Some(MediaKind::Photo),
            ..Default::default()
        },
        // 3. 蓝 V 频道 + 未读 12 + 链接预览
        ChatItem {
            id: 1003,
            title: "Telegram 中文频道".to_owned(),
            last_message: custom_preview.to_owned(),
            unread: 12,
            order: 998_000,
            kind: ChatKind::Channel,
            verified: true,
            accent: 5,
            time_text: "14:05".to_owned(),
            media: Some(MediaKind::Link),
            last_text_custom_emojis: vec![custom_preview_emoji],
            ..Default::default()
        },
        // 4. 私聊：在线 + 正在输入
        ChatItem {
            id: 1004,
            title: "林晚".to_owned(),
            last_message: "在吗？晚上一起吃饭？".to_owned(),
            order: 997_000,
            kind: ChatKind::Private,
            online: true,
            typing: true,
            // 演示：Premium 会员（没有 emoji 状态时名称后画星标）。
            premium: true,
            accent: 3,
            time_text: "14:31".to_owned(),
            // 这个会话正在使用 id=7701 的壁纸：上面那条「设置新壁纸」卡片的按钮
            // 因此显示「移除」（不是「查看壁纸」），正好覆盖 Remove 分支。
            background_id: 7701,
            ..Default::default()
        },
        // 5. 静音群组 + 未读 128 + 贴纸预览
        ChatItem {
            id: 1005,
            title: "前端摸鱼群".to_owned(),
            last_message: format!("😀{}", crate::i18n::tr_owned("own.legacy.sticker")),
            unread: 128,
            order: 996_000,
            kind: ChatKind::Group,
            muted: true,
            sender: Some("老王".to_owned()),
            accent: 6,
            time_text: "ShortYesterday".to_owned(),
            media: Some(MediaKind::Sticker),
            ..Default::default()
        },
        // 6. 静音 + 骗子频道 + 未读 1000（99+）+ 链接预览
        ChatItem {
            id: 1006,
            title: "USDT 空投中心".to_owned(),
            last_message: "限时福利：点击领取 1000 USDT。".to_owned(),
            unread: 1000,
            order: 995_000,
            kind: ChatKind::Channel,
            muted: true,
            scam: true,
            accent: 7,
            time_text: "ShortYesterday".to_owned(),
            media: Some(MediaKind::Link),
            ..Default::default()
        },
        // 7. 机器人
        ChatItem {
            id: 1007,
            title: "天气小助手".to_owned(),
            last_message: "杭州：晴，18°C，空气质量良。".to_owned(),
            order: 994_000,
            kind: ChatKind::Bot,
            accent: 2,
            time_text: "own.legacy.monday".to_owned(),
            ..Default::default()
        },
        // 8. 私密会话（Secret）
        ChatItem {
            id: 1008,
            title: "Secret · 阿哲".to_owned(),
            last_message: "明晚 8 点老地方，阅后即焚。".to_owned(),
            order: 993_000,
            kind: ChatKind::Secret,
            accent: 1,
            time_text: "own.legacy.monday".to_owned(),
            ..Default::default()
        },
        // 9. 群组 + 发送者 + 草稿
        ChatItem {
            id: 1009,
            title: "产品需求群".to_owned(),
            last_message: "新的原型稿已上传，大家看下。".to_owned(),
            order: 992_000,
            kind: ChatKind::Group,
            sender: Some("栗子".to_owned()),
            accent: 0,
            time_text: "11/12".to_owned(),
            draft: Some("这个需求能排进下个迭代吗？".to_owned()),
            ..Default::default()
        },
        // 10. 蓝 V 频道 + 视频预览
        ChatItem {
            id: 1010,
            title: "Rust 中文社区".to_owned(),
            last_message: "Rust 2024 新特性解读（录播）".to_owned(),
            order: 991_000,
            kind: ChatKind::Channel,
            verified: true,
            accent: 3,
            time_text: "11/12".to_owned(),
            media: Some(MediaKind::Video),
            ..Default::default()
        },
        // 11. 私聊 + 自己发的消息（"你："）+ 图片预览
        ChatItem {
            id: 1011,
            title: "陈屿".to_owned(),
            last_message: "那说定了 😄".to_owned(),
            order: 990_000,
            kind: ChatKind::Private,
            outgoing: true,
            // 演示：自定义 emoji 状态（名称后的连续表情）。
            emoji_status: Some(900_003),
            accent: 6,
            time_text: "11/11".to_owned(),
            media: Some(MediaKind::Photo),
            ..Default::default()
        },
        // 12. 私聊 + 语音预览
        ChatItem {
            id: 1012,
            title: "妈妈".to_owned(),
            last_message: "记得添衣服，降温了。".to_owned(),
            order: 989_000,
            kind: ChatKind::Private,
            accent: 5,
            time_text: "11/10".to_owned(),
            media: Some(MediaKind::Voice),
            ..Default::default()
        },
        // 13. 频道 + 文件预览
        ChatItem {
            id: 1013,
            title: "GitHub Daily".to_owned(),
            last_message: "daily-2026-11-19.pdf".to_owned(),
            order: 988_000,
            kind: ChatKind::Channel,
            accent: 2,
            time_text: "11/09".to_owned(),
            media: Some(MediaKind::File),
            ..Default::default()
        },
        // 14. 论坛群组 + 发送者
        ChatItem {
            id: 1014,
            title: "DevOps 讨论组".to_owned(),
            last_message: "CI 又挂了，谁看下 runner 的磁盘？".to_owned(),
            order: 987_000,
            kind: ChatKind::Group,
            is_forum: true,
            sender: Some("Kevin".to_owned()),
            accent: 4,
            time_text: "11/08".to_owned(),
            ..Default::default()
        },
        // 14b. 陌生人私聊（演示账号信息卡 + 添加联系人 / 屏蔽用户操作栏）。
        // TDLib 私有信息只在 `chat.action_barReportAddBlock.account_info` 里下发的
        // 注册年月 / 号码国家码，与 `userFullInfo.bot_verification` 都不进普通 user。
        ChatItem {
            id: 1015,
            title: "海边的猫 @seacat".to_owned(),
            last_message: "已花费 15 颗星星 赠予您一份礼物".to_owned(),
            unread: 2,
            order: 986_500,
            kind: ChatKind::Private,
            user_id: Some(10150),
            accent: 1,
            time_text: "11:42".to_owned(),
            action_bar: crate::store::models::ChatActionBarInfo::ReportAddBlock {
                can_unarchive: false,
                account_info: Some(crate::store::models::AccountInfoView {
                    registration_month: 8,
                    registration_year: 2025,
                    phone_country_code: "US".to_owned(),
                    last_name_change_date: two_days_ago,
                    last_photo_change_date: two_days_ago,
                }),
            },
            ..Default::default()
        },
        // 14c. 发送者名称显示规则样例（超级群）。
        ChatItem {
            id: 1016,
            title: "名称规则样例群".to_owned(),
            last_message: "普通媒体不显示名称，频道身份媒体显示名称。".to_owned(),
            order: 986_400,
            kind: ChatKind::Group,
            supergroup_id: Some(1016_900),
            accent: 2,
            time_text: "11:43".to_owned(),
            ..Default::default()
        },
        // 15. 本项目的官方频道示例（「官方频道」文件夹）：只有软件的官方频道。
        // 数据取自旧 web 版 README 截图里的四个会话（TDEEEG / CatMoeCircle /
        // CatMoeCircle Group / XiaoQvan的杂货铺）。
        ChatItem {
            id: 2201,
            title: "TDEEEG".to_owned(),
            last_message: "V0.2.2".to_owned(),
            order: 986_000,
            kind: ChatKind::Channel,
            verified: true,
            accent: 0,
            time_text: "2026/10/4".to_owned(),
            media: Some(MediaKind::Link),
            photo: demo_avatar("assets/app/icon-512.png", 910001),
            ..Default::default()
        },
        ChatItem {
            id: 2202,
            title: "CatMoeCircle".to_owned(),
            last_message: "own.message.message".to_owned(),
            unread: 24,
            order: 985_000,
            kind: ChatKind::Channel,
            verified: true,
            accent: 5,
            time_text: "12:02".to_owned(),
            media: Some(MediaKind::Photo),
            photo: demo_avatar("assets/demo/official-channels/catmoe.png", 910002),
            ..Default::default()
        },
        ChatItem {
            id: 2203,
            title: "CatMoeCircle Group".to_owned(),
            last_message: "JUST IN: TDEEEG v0.2.2 现已发布 …".to_owned(),
            order: 984_000,
            kind: ChatKind::Channel,
            verified: true,
            accent: 3,
            time_text: "10:50".to_owned(),
            media: Some(MediaKind::Link),
            photo: demo_avatar("assets/demo/official-channels/catmoe.png", 910003),
            ..Default::default()
        },
        ChatItem {
            id: 2204,
            title: "XiaoQvan的杂货铺".to_owned(),
            last_message: format!(
                "xiaoyvan: 😀{}",
                crate::i18n::tr_owned("own.legacy.sticker")
            ),
            unread: 3,
            order: 983_000,
            kind: ChatKind::Channel,
            verified: true,
            accent: 6,
            time_text: "13:06".to_owned(),
            media: Some(MediaKind::Sticker),
            photo: demo_avatar("assets/demo/official-channels/xiaoyvan.png", 910004),
            ..Default::default()
        },
    ];
    // 「官方频道」演示文件夹：把这些频道放进同一个聊天文件夹（只改文件夹归属与
    // 文件夹内位置，主列表的 order / pinned 不变）。固定 pin 第一位，其余按 order 降序。
    for (id, order, pinned) in [
        (2201, 10_500, true),
        (2202, 10_400, false),
        (2203, 10_300, false),
        (2204, 10_200, false),
    ] {
        if let Some(item) = items.iter_mut().find(|item| item.id == id) {
            item.set_folder_position(
                crate::data::chat_list::DEMO_OFFICIAL_CHANNELS_FOLDER_ID,
                order,
                pinned,
            );
        }
    }
    items
}

/// 归档列表演示会话：8 条，全部 `archived: true`，order 严格递减。
///
/// 与主列表（`mock_chats`）标题不重复，覆盖：
/// - 类型：群组 2001/2005/2008（2008 为论坛）、频道 2002/2006（蓝 V）、机器人 2003、
///   私聊 2004、已保存（Saved）2007
/// - 静音：2004、2005；未读：2001=2、2002=24、2005=9；自己发的：2004、2007
/// - 媒体预览覆盖 Photo/Video/Sticker/Voice/File/Link
pub fn mock_archived_chats() -> Vec<ChatItem> {
    vec![
        // 1. 群组 + 未读 2 + 发送者 + 图片预览
        ChatItem {
            id: 2001,
            title: "旅行规划群 · 6 人".to_owned(),
            last_message: "冲绳的民宿我订好了，行程表在群文件里。".to_owned(),
            unread: 2,
            order: 800_000,
            kind: ChatKind::Group,
            sender: Some("Yuki".to_owned()),
            accent: 2,
            time_text: "11/06".to_owned(),
            media: Some(MediaKind::Photo),
            archived: true,
            ..Default::default()
        },
        // 2. 蓝 V 频道 + 未读 24 + 图片预览
        ChatItem {
            id: 2002,
            title: "旧城摄影频道".to_owned(),
            last_message: "本周主题：雨后的街道（已投稿 45 张）".to_owned(),
            unread: 24,
            order: 799_000,
            kind: ChatKind::Channel,
            verified: true,
            accent: 5,
            time_text: "11/05".to_owned(),
            media: Some(MediaKind::Photo),
            archived: true,
            ..Default::default()
        },
        // 3. 机器人推送
        ChatItem {
            id: 2003,
            title: "日程提醒机器人".to_owned(),
            last_message: "明天 09:00 提醒：提交周报（/done 可关闭）。".to_owned(),
            order: 798_000,
            kind: ChatKind::Bot,
            accent: 0,
            time_text: "11/04".to_owned(),
            archived: true,
            ..Default::default()
        },
        // 4. 静音私聊 + 自己发的消息（"你："）+ 语音预览
        ChatItem {
            id: 2004,
            title: "赵一鸣".to_owned(),
            last_message: "上次说的那本书我看完了，回头给你讲讲。".to_owned(),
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
        // 5. 静音家庭群 + 未读 9 + 视频预览
        ChatItem {
            id: 2005,
            title: "家庭群 · 5 人".to_owned(),
            last_message: "过年拍的照片我传到相册了，自己挑。".to_owned(),
            unread: 9,
            order: 796_000,
            kind: ChatKind::Group,
            muted: true,
            sender: Some("小姨".to_owned()),
            accent: 3,
            time_text: "11/02".to_owned(),
            media: Some(MediaKind::Video),
            archived: true,
            ..Default::default()
        },
        // 6. 蓝 V 频道 + 文件预览
        ChatItem {
            id: 2006,
            title: "Telegram 桌面端内测".to_owned(),
            last_message: "tdesktop-beta-6.2.1.exe".to_owned(),
            order: 795_000,
            kind: ChatKind::Channel,
            verified: true,
            accent: 1,
            time_text: "11/01".to_owned(),
            media: Some(MediaKind::File),
            archived: true,
            ..Default::default()
        },
        // 7. 已保存（Saved）+ 链接预览
        ChatItem {
            id: 2007,
            title: "离线笔记".to_owned(),
            last_message: "收藏：Rust 异步编程指南（待读）".to_owned(),
            order: 794_000,
            kind: ChatKind::Saved,
            outgoing: true,
            accent: 7,
            time_text: "10/30".to_owned(),
            media: Some(MediaKind::Link),
            archived: true,
            ..Default::default()
        },
        // 8. 论坛群组 + 发送者 + 贴纸预览
        ChatItem {
            id: 2008,
            title: "Node.js 旧项目讨论".to_owned(),
            last_message: format!("😀{}", crate::i18n::tr_owned("own.legacy.sticker")),
            order: 793_000,
            kind: ChatKind::Group,
            is_forum: true,
            sender: Some("Kent".to_owned()),
            accent: 4,
            time_text: "10/28".to_owned(),
            media: Some(MediaKind::Sticker),
            archived: true,
            ..Default::default()
        },
    ]
}

/// 联系人演示数据：15 条，中英文名混合，accent 0..7 分散，6 条在线，8 条双向联系人。
///
/// 状态文案覆盖「在线」/「最近在线 X」/「离线」三种展示；部分联系人没有 @username。
pub fn mock_contacts() -> Vec<ContactItem> {
    // 双向联系人标记：真实客户端取 TDLib `user.is_mutual_contact`；示例数据用固定 id 列表，
    // 在线 / 离线各有，避免看起来和在线状态相关。
    const MUTUAL: &[i64] = &[3001, 3003, 3005, 3006, 3009, 3010, 3012, 3015];
    let mut contacts = vec![
        contact(3001, "林晚", Some("linwan"), 3, true, "Online"),
        contact(
            3002,
            "陈屿",
            Some("chenyu_92"),
            6,
            false,
            "最近在线 2 小时前",
        ),
        contact(3003, "阿泽", Some("aze_dev"), 1, true, "Online"),
        contact(3004, "栗子", Some("lizi_design"), 0, false, "own.legacy.offline"),
        contact(
            3005,
            "Kevin",
            Some("kevin_ops"),
            4,
            false,
            "最近在线 5 分钟前",
        ),
        contact(3006, "老王", Some("laowang88"), 7, true, "Online"),
        contact(3007, "Yuki", Some("yuki_trip"), 2, false, "最近在线 昨天"),
        contact(3008, "妈妈", None, 5, false, "最近在线 1 小时前"),
        contact(3009, "周明远", Some("mingyuan_zhou"), 3, true, "Online"),
        contact(3010, "Sophie", Some("sophie_w"), 6, false, "own.legacy.offline"),
        contact(3011, "小姨", None, 4, false, "最近在线 3 天前"),
        contact(3012, "赵一鸣", Some("zym_photo"), 1, true, "Online"),
        contact(
            3013,
            "Anna",
            Some("anna_lit"),
            0,
            false,
            "最近在线 30 分钟前",
        ),
        contact(3014, "戴维", Some("david_sm"), 2, false, "own.legacy.offline"),
        contact(3015, "阿哲", Some("azhe_secret"), 7, true, "Online"),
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
        // 双向联系人统一由 mock_contacts 的 id 列表标记
        is_mutual_contact: false,
        status: status.to_owned(),
        // 示例数据没有真实头像照片：走渐变 + 首字母兜底
        photo: None,
    }
}

/// 当前登录用户：(昵称、用户名、头像配色序号 0..7)。
/// 示例故事种子（store::stories::demo 消费）：自己 3 段 + 未读 / 已看 / 直播，
/// 一共 4 个会话，正好触发标题栏「更多动态」箭头（超过 3 个折叠到展开条）。
pub fn mock_story_chats() -> Vec<super::stories::DemoStoryChat> {
    vec![
        // 自己：「保存的消息」会话（自己的动态在私聊，示例复用 Saved）。
        super::stories::DemoStoryChat {
            chat_id: 1001,
            title: "保存的消息",
            accent: 4,
            unread: false,
            live: false,
            count: 3,
            order: 1_000_000,
        },
        // 未读 2 段（绿→蓝渐变环）
        super::stories::DemoStoryChat {
            chat_id: 1002,
            title: "设计组 · 3 人",
            accent: 1,
            unread: true,
            live: false,
            count: 2,
            order: 999_000,
        },
        // 已看（灰环）
        super::stories::DemoStoryChat {
            chat_id: 1004,
            title: "林晚",
            accent: 3,
            unread: false,
            live: false,
            count: 2,
            order: 997_000,
        },
        // 直播（红环）
        super::stories::DemoStoryChat {
            chat_id: 1010,
            title: "Rust 中文社区",
            accent: 3,
            unread: true,
            live: true,
            count: 1,
            order: 991_000,
        },
    ]
}

/// 示例构建的用户实体表：示例联系人 → `UserInfo`。
///
/// 真实链路里这些来自 `getMe` / `getContacts` / `updateUser`；示例构建没有 TDLib，
/// 不灌的话服务消息里「被加进群的人」查不到名字，会（正确地）报错。
pub fn mock_users() -> Vec<crate::store::models::UserInfo> {
    use crate::store::models::UserInfo;
    let mut users: Vec<UserInfo> = mock_contacts()
        .into_iter()
        .map(|contact| {
            // 回复头底纹样例：老王 / 阿泽 / 林晚的回复、引用与名片都能看到自定义图案；
            // 其余联系人保持无底纹，便于对照。emoji 路径由 app/init.rs 的 demo 夹具注册。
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
    // 名片 demo（message id 227）指向的 7001：非联系人用户，强调色与旧兜底值一致（1），
    // 额外带回复头底纹，供 refresh_message_meta 的「名片取目标用户」路径截图验收。
    users.push(UserInfo {
        id: DEMO_CONTACT_CARD_USER_ID,
        first_name: "陈屿".to_owned(),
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
    // 演示 via bot 名称后缀「通过 @helper_bot」。
    users.push(UserInfo {
        id: 3999,
        first_name: "Helper".to_owned(),
        last_name: "Bot".to_owned(),
        username: Some("helper_bot".to_owned()),
        accent: 5,
        is_bot: true,
        ..Default::default()
    });
    // 演示陌生人会话（1015）：非联系人、带 @username；非官方账号（无 bot_verification）。
    users.push(UserInfo {
        id: 10150,
        first_name: "海边的猫".to_owned(),
        username: Some("seacat".to_owned()),
        accent: 1,
        ..Default::default()
    });
    users
}

pub fn mock_user() -> (String, String, u8) {
    ("林晚".to_owned(), "@linwan".to_owned(), 3)
}

/// 演示群「设计组」的管理员 / 群主标签缓存。
///
/// 只服务 `--features demo` 的界面截图：真实构建的管理员标签由 TDLib
/// `getChatAdministrators` / `getBasicGroupFullInfo` 回包填充。
pub fn mock_member_tags(chat_id: i64) -> Option<super::member_tags::ChatMemberTags> {
    (chat_id == 1002).then(|| {
        super::member_tags::ChatMemberTags::from_chat_administrators(&serde_json::json!({
            "@type": "chatAdministrators",
            "administrators": [
                { "@type": "chatAdministrator", "user_id": 3003, "custom_title": "", "is_owner": true },
                { "@type": "chatAdministrator", "user_id": 3004, "custom_title": "", "is_owner": false }
            ]
        }))
    })
}

/// 指定会话的演示消息（3–5 条，均含自己发的消息）；未知 id 走通用会话。
pub fn mock_messages(chat_id: i64) -> Vec<MessageView> {
    // 基准时间取「现在往前一小时」，日期分隔才会显示「今天」而不是固定日期
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let base = now - 3600 + chat_id.rem_euclid(1_000) * 60;
    match chat_id {
        1101 => local_video_messages(base),
        1102 => local_audio_messages(base),
        1001 => vec![
            message(
                1,
                true,
                "own.common.me",
                "会议纪要：下周三 10:00 产品评审，材料见附件。",
                base,
            ),
            message(2, true, "own.common.me", "附：评审材料.pdf", base + 30),
            message(3, true, "own.common.me", "记得同步给设计组。", base + 60),
            // 剧透文本 / 剧透照片：验证 粒子遮罩（demo 专用样例）。
            spoiler_text_message(4, base + 90),
            spoiler_photo_message(5, base + 120),
        ],
        1002 => {
            let custom_prefix = "置顶预览支持自定义表情 ";
            let custom_text = format!(
                "{custom_prefix}🤖，超长内容会按可用宽度省略。这条消息用于检查顶部条的小尺寸贴图与左右边距。"
            );
            let mut custom = message(13, false, "栗子", &custom_text, base + 80);
            if let MessageContent::Text(text) = &mut custom.content {
                text.entities = vec![TextEntity {
                    kind: "textEntityTypeCustomEmoji".to_owned(),
                    offset: custom_prefix.encode_utf16().count() as i32,
                    length: "🤖".encode_utf16().count() as i32,
                    custom_emoji_id: Some(900_006),
                    ..Default::default()
                }];
            }
            vec![
                message(11, false, "阿泽", "首页骨架屏改好了，你看下间距。", base),
                message(
                    12,
                    true,
                    "own.common.me",
                    "OK，我拉一下最新代码。",
                    base + 40,
                ),
                custom,
                message(
                    14,
                    true,
                    "own.common.me",
                    "收到，今天下班前给。",
                    base + 120,
                ),
                // 社区服务消息卡片：设计组被加入「EGUI 社区」（demo 社区 id = 7001）。
                // 卡片需要的社区名称 / 头像 / 聊天数来自 store::community 的示例缓存。
                community_service_message(15, DEMO_COMMUNITY_ID, base + 160),
                member_tag_demo_message(16, "小北", "夜猫子", base + 200),
            ]
        }
        1003 => {
            let mut messages = vec![
                message(
                    21,
                    false,
                    "Telegram 中文频道",
                    "新版客户端 12.1 已发布：话题分组、AI 摘要。",
                    base,
                ),
                message(
                    22,
                    false,
                    "Telegram 中文频道",
                    "桌面端现在支持多账号同时在线了。",
                    base + 60,
                ),
                message(23, true, "own.common.me", "已更新，体验不错。", base + 120),
            ];
            // 频道帖子 + 评论区（评论条入口截图用：点底部评论条进入线程）。
            let mut post = message(
                24,
                false,
                "Telegram 中文频道",
                "桌面端 12.1 讨论帖：你最期待哪个功能？",
                base + 180,
            );
            post.channel_post = true;
            post.reply_info = Some(crate::store::models::ReplyInfoView {
                reply_count: 3,
                last_message_id: 3,
                ..Default::default()
            });
            messages.push(post);
            // 富文本轮播 + 回应条 + 评论条：验收「轮播左右各让 1pt」与
            // 「回应 / 评论条按富文本正文带内缩」两处气泡边距。
            messages.push(rich_slideshow_fixture(25, "Telegram 中文频道", base + 240));
            messages
        }
        1004 => vec![
            message(31, false, "林晚", "在吗？晚上一起吃饭？", base),
            message(32, true, "own.common.me", "可以啊，六点半？", base + 40),
            message(33, false, "林晚", "行，老地方见。", base + 80),
            message(34, true, "own.common.me", "好，我先去占座。", base + 120),
            // 「为此聊天设置了新壁纸」：私聊里对方设置的新壁纸 → 卡片带「查看壁纸」按钮。
            // 群组 / 频道（1005 里的同一条）不出按钮，两个分支各有一份样例。
            wallpaper_card_message(35, "林晚", base + 160),
        ],
        // 陌生人私聊：全局默认自毁计时器（自己设置的）+ 礼物消息。操作栏 / 账号信息卡
        // 由 ChatItem 1015 的 `action_bar` 驱动。
        1015 => {
            let sticker_path = demo_gift_sticker_path();
            vec![
                message(
                    41,
                    false,
                    "海边的猫 @seacat",
                    "你好，我们是在群里认识的。",
                    base,
                ),
                service_msg_with(
                    42,
                    "own.common.me",
                    1,
                    true,
                    serde_json::json!({
                        "@type": "messageChatSetMessageAutoDeleteTime",
                        "message_auto_delete_time": 604_800,
                        "from_user_id": 1
                    }),
                    base + 40,
                ),
                // 虚构的演示礼物：带 TGS 贴纸、附言、可售星星数与限量合计，
                // 让 216pt 礼物卡片与「查看」详情弹窗都能在 demo 截图里出现。
                service_msg_with(
                    43,
                    "海边的猫 @seacat",
                    10150,
                    false,
                    serde_json::json!({
                        "@type": "messageGift",
                        "gift": {
                            "id": 5150,
                            "publisher_chat_id": 0,
                            "star_count": 15,
                            "sticker": {
                                "@type": "sticker",
                                "id": 515001,
                                "set_id": 0,
                                "width": 512,
                                "height": 512,
                                "emoji": "",
                                "format": { "@type": "stickerFormatTgs" },
                                "full_type": { "@type": "stickerFullTypeRegular" },
                                "sticker": {
                                    "@type": "file",
                                    "id": 909001,
                                    "size": 0,
                                    "expected_size": 0,
                                    "local": {
                                        "@type": "localFile",
                                        "path": sticker_path,
                                        "can_be_downloaded": true,
                                        "can_be_deleted": false,
                                        "is_downloading_active": false,
                                        "is_downloading_completed": true,
                                        "download_offset": 0,
                                        "downloaded_prefix_size": 0,
                                        "downloaded_size": 0
                                    },
                                    "remote": {
                                        "@type": "remoteFile",
                                        "id": "demo-gift-sticker",
                                        "unique_id": "demo-gift-sticker",
                                        "is_uploading_active": false,
                                        "is_uploading_completed": true,
                                        "uploaded_size": 0
                                    },
                                    "is_uploading_active": false,
                                    "is_uploading_completed": true,
                                    "has_known_size": false,
                                    "is_remote": false,
                                    "is_remote_upload": false
                                },
                                "thumbnail": null
                            },
                            "default_sell_star_count": 15,
                            "upgrade_star_count": 25,
                            "upgrade_variant_count": 0,
                            "has_colors": false,
                            "is_for_birthday": false,
                            "is_premium": false,
                            "overall_limits": {
                                "@type": "giftPurchaseLimits",
                                "total_count": 10000,
                                "remaining_count": 0
                            }
                        },
                        "sender_id": { "@type": "messageSenderUser", "user_id": 10150 },
                        "receiver_id": { "@type": "messageSenderUser", "user_id": 1 },
                        "received_gift_id": "demo-message-gift-43",
                        "text": {
                            "@type": "formattedText",
                            "text": "送你的小礼物 🤖 谢谢你一直陪我聊天，也谢谢你分享的那些好听的歌。愿你每天开心，记得早点休息！",
                            "entities": [{
                                "@type": "textEntity",
                                "offset": 7,
                                "length": 2,
                                "type": {
                                    "@type": "textEntityTypeCustomEmoji",
                                    "custom_emoji_id": 900006
                                }
                            }]
                        },
                        "unique_gift_number": 0,
                        "sell_star_count": 15,
                        "prepaid_upgrade_star_count": 0,
                        "is_upgrade_separate": false,
                        "is_from_auction": false,
                        "is_private": false,
                        "is_saved": false,
                        "is_prepaid_upgrade": false,
                        "can_be_upgraded": false,
                        "can_be_deleted": false,
                        "was_converted": false,
                        "was_upgraded": false,
                        "was_refunded": false,
                        "upgraded_received_gift_id": "",
                        "prepaid_upgrade_hash": ""
                    }),
                    base + 80,
                ),
            ]
        }
        1005 => demo_showcase(base),
        1006 => vec![
            message(
                51,
                false,
                "USDT 空投中心",
                "限时福利：点击领取 1000 USDT。",
                base,
            ),
            message(
                52,
                false,
                "USDT 空投中心",
                "仅剩 3 个名额，速来。",
                base + 60,
            ),
            message(53, true, "own.common.me", "？", base + 120),
        ],
        1007 => vec![
            message(
                61,
                false,
                "天气小助手",
                "杭州：晴，18°C，空气质量良。",
                base,
            ),
            message(62, true, "own.common.me", "/weather 上海", base + 30),
            message(
                63,
                false,
                "天气小助手",
                "上海：多云，21°C，东南风 3 级。",
                base + 60,
            ),
            // 富文本按钮行：needs_repainting 的白色蒙版图标要跟按钮文字色重绘。
            rich_chess_buttons_msg(64, false, "天气小助手", base + 90),
        ],
        1008 => vec![
            message(71, false, "阿哲", "明晚 8 点老地方，阅后即焚。", base),
            message(72, true, "own.common.me", "收到，准时到。", base + 60),
            message(73, false, "阿哲", "这条消息 30 秒后销毁。", base + 120),
        ],
        1009 => vec![
            message(81, false, "栗子", "新的原型稿已上传，大家看下。", base),
            message(82, true, "own.common.me", "看完了，交互上有个小问题。", base + 60),
            message(83, false, "阿泽", "我记一下，明天改。", base + 120),
        ],
        1010 => vec![
            message(
                91,
                false,
                "Rust 中文社区",
                "Rust 2024 新特性解读（录播）已上线。",
                base,
            ),
            message(92, true, "own.common.me", "收藏了，周末看。", base + 60),
            message(
                93,
                false,
                "Rust 中文社区",
                "本周六晚 8 点直播答疑。",
                base + 120,
            ),
        ],
        1011 => vec![
            message(101, false, "陈屿", "这家店的环境不错，周末去？", base),
            message(102, true, "own.common.me", "去，我订位。", base + 40),
            message(103, false, "陈屿", "那说定了 😄", base + 80),
            // 同一个卡片、但不带「移除」：这个会话没有用这张壁纸，
            // 按钮应当是「查看壁纸」。
            wallpaper_card_message(104, "陈屿", base + 120),
        ],
        1012 => vec![
            message(111, false, "妈妈", "[语音] 0:12", base),
            message(112, true, "own.common.me", "听到了，我这边有外套。", base + 60),
            message(113, false, "妈妈", "那就好，早点睡。", base + 120),
            // 「同一个壁纸」（old_background_message_id > 0）是普通提示行，不出卡片。
            wallpaper_same_message(114, "妈妈", base + 180),
            // 宽幅照片壁纸卡片：验证文档贴图在圆卡 / 全屏预览里都等比、不拉伸。
            wallpaper_photo_message(115, "妈妈", base + 240),
        ],
        1013 => vec![
            message(121, false, "GitHub Daily", "daily-2026-11-19.pdf", base),
            message(122, true, "own.common.me", "已下载。", base + 60),
            message(
                123,
                false,
                "GitHub Daily",
                "明日推送：Rust 生态周报。",
                base + 120,
            ),
        ],
        1014 => vec![
            message(
                131,
                false,
                "Kevin",
                "CI 又挂了，谁看下 runner 的磁盘？",
                base,
            ),
            message(132, true, "own.common.me", "我来看，可能是缓存没清。", base + 60),
            message(133, false, "Kevin", "辛苦，清完 @ 我。", base + 120),
            message(134, true, "own.common.me", "已清，重新跑了。", base + 180),
            // 回应验收
            // 数字（有未知回应者）、头像行（回应者全已知）、以及自己选中的实心药丸。
            reaction_fixture(135, "Kevin", base + 240),
            // 标签形态（`messageReactions.are_tags`）：旗形尖端 + 孔洞。
            tag_fixture(136, "Kevin", false, base + 300),
            // 自己发的标签：孔洞必须透出绿底，不能是白斑（最容易暴露取色错误）。
            tag_fixture(137, "own.common.me", true, base + 360),
            // 服务消息 + 回应：回应画在事件胶囊下面、整块居中（
            // `MessageService` 模板第 1 行的 `ReactionsPanel`）。
            service_with_reaction(138, base + 420),
        ],
        1016 => {
            let mut via_bot = message(
                10161,
                false,
                "Kevin",
                "普通文本显示发送者名称与 via 后缀。",
                base,
            );
            via_bot.sender_id = 3005;
            via_bot.accent = 4;
            via_bot.via_bot_user_id = 3999;
            via_bot.via_bot_username = Some("helper_bot".to_owned());

            let mut via_continue = message(
                10165,
                false,
                "Kevin",
                "同一分组的 via 续条只显示通过后缀。",
                base + 10,
            );
            via_continue.sender_id = 3005;
            via_continue.accent = 4;
            via_continue.via_bot_user_id = 3999;
            via_continue.via_bot_username = Some("helper_bot".to_owned());

            let mut via_photo = photo_msg(
                10166,
                false,
                "阿泽",
                "带说明图片的 via 只显示通过后缀。",
                640,
                360,
                0,
                base + 20,
            );
            via_photo.sender_id = 3003;
            via_photo.accent = 1;
            via_photo.via_bot_user_id = 3999;
            via_photo.via_bot_username = Some("helper_bot".to_owned());

            let mut user_photo = photo_msg(10162, false, "阿泽", "", 640, 360, 0, base + 30);
            user_photo.sender_id = 3003;
            user_photo.accent = 1;

            let mut identity_photo =
                photo_msg(10163, false, "XiaoQvan的杂货铺", "", 640, 360, 0, base + 60);
            identity_photo.sender_chat = true;
            identity_photo.sender_id = 2204;
            identity_photo.accent = 6;

            // 讨论群里的频道贴文副本（`linked_channel`）：作者署名画在右下角时间行，
            // 不进右上角成员标签槽。
            let mut linked_channel_text = message(
                10167,
                false,
                "XiaoQvan的杂货铺",
                "讨论群里的频道贴文：署名贴右下角时间行。",
                base + 120,
            );
            linked_channel_text.sender_chat = true;
            linked_channel_text.sender_id = 2204;
            linked_channel_text.accent = 6;
            linked_channel_text.linked_channel = true;
            linked_channel_text.signature = Some("喵 喵".to_owned());

            let mut guest_bot = message(
                10164,
                false,
                "Helper Bot",
                "guest bot 优先于 via bot，并使用短名。",
                base + 90,
            );
            guest_bot.sender_id = 3999;
            guest_bot.accent = 5;
            guest_bot.guest_bot_caller_id = 3004;
            guest_bot.guest_bot_caller = Some("栗子".to_owned());
            guest_bot.guest_bot_sender = Some("Helper".to_owned());
            guest_bot.via_bot_user_id = 3999;
            guest_bot.via_bot_username = Some("helper_bot".to_owned());

            vec![
                via_bot,
                via_continue,
                via_photo,
                user_photo,
                identity_photo,
                guest_bot,
                linked_channel_text,
            ]
        }
        2201 => {
            let mut messages = vec![
                message(
                    22011,
                    false,
                    "TDEEEG",
                    "TDEEEG v0.2.2 现已发布，带来话题分组与全新客户端体验。",
                    base,
                ),
                message(
                    22012,
                    false,
                    "TDEEEG",
                    "下载与更新日志见 GitHub Releases。",
                    base + 120,
                ),
            ];
            for msg in &mut messages {
                msg.channel_post = true;
            }
            messages
        }
        2202 => {
            let mut messages = vec![
                message(
                    22021,
                    false,
                    "CatMoeCircle",
                    "欢迎来到 CatMoeCircle 官方频道。",
                    base,
                ),
                message(
                    22022,
                    false,
                    "CatMoeCircle",
                    "项目最新动态与公告会第一时间发布在这里。",
                    base + 120,
                ),
            ];
            for msg in &mut messages {
                msg.channel_post = true;
            }
            messages
        }
        2203 => {
            let mut messages = vec![
                message(
                    22031,
                    false,
                    "CatMoeCircle Group",
                    "JUST IN: TDEEEG v0.2.2 现已发布 …",
                    base,
                ),
                message(
                    22032,
                    false,
                    "CatMoeCircle Group",
                    "官方交流群：欢迎反馈问题与建议。",
                    base + 120,
                ),
            ];
            for msg in &mut messages {
                msg.channel_post = true;
            }
            messages
        }
        2204 => {
            // 显示规则样例：频道媒体不显示名称；频道文字贴文显示名称；guest bot 优先于 via bot。
            let mut forwarded_photo =
                photo_msg(22041, false, "XiaoQvan的杂货铺", "妈呀", 640, 420, 0, base);
            forwarded_photo.channel_post = true;
            forwarded_photo.sender_chat = true;
            forwarded_photo.sender_id = 2204;
            forwarded_photo.forward = Some(crate::store::message::ForwardInfo {
                from: String::new(),
                original_author: Some("喵 喵".to_owned()),
                ..Default::default()
            });
            forwarded_photo.forward_chat_id = 2204;
            forwarded_photo.signature = Some("喵 喵".to_owned());
            forwarded_photo.views = 1;
            let mut video = video_msg(
                22042,
                false,
                "XiaoQvan的杂货铺",
                "",
                640,
                360,
                12,
                base + 60,
            );
            video.channel_post = true;
            video.sender_chat = true;
            video.sender_id = 2204;
            video.views = 3;
            let mut ghost = message(22043, false, "Helper Bot", "幽灵消息", base + 120);
            ghost.channel_post = true;
            ghost.sender_id = 3999;
            ghost.accent = 5;
            ghost.via_bot_user_id = 3999;
            ghost.via_bot_username = Some("helper_bot".to_owned());
            ghost.guest_bot_caller_id = 3004;
            ghost.guest_bot_caller = Some("栗子".to_owned());
            ghost.guest_bot_sender = Some("Helper".to_owned());
            let mut pure_photo = photo_msg(
                22044,
                false,
                "XiaoQvan的杂货铺",
                "",
                640,
                420,
                0,
                base + 180,
            );
            pure_photo.channel_post = true;
            pure_photo.sender_chat = true;
            pure_photo.sender_id = 2204;
            pure_photo.views = 7;
            let mut sticker = sticker_msg(22045, false, "XiaoQvan的杂货铺", "😺", base + 240);
            if let MessageContent::Sticker(item) = &mut sticker.content {
                item.animated = true;
                item.format = crate::store::message::StickerFormat::Tgs;
                item.width = 512;
                item.height = 512;
                item.local_path = Some(std::path::PathBuf::from(
                    "assets/animations/BusinessBots.tgs",
                ));
            }
            sticker.channel_post = true;
            sticker.sender_chat = true;
            sticker.sender_id = 2204;
            sticker.views = 5;
            let mut channel_text = message(
                22046,
                false,
                "XiaoQvan的杂货铺",
                "频道文字贴文显示频道名称。",
                base + 300,
            );
            channel_text.channel_post = true;
            channel_text.sender_chat = true;
            channel_text.sender_id = 2204;
            channel_text.views = 9;
            let mut messages = vec![
                forwarded_photo,
                video,
                ghost,
                pure_photo,
                sticker,
                channel_text,
            ];
            for msg in &mut messages {
                msg.channel_post = true;
            }
            messages
        }
        _ => vec![
            message(9001, false, "own.common.them", "收到，稍等我看下。", base),
            message(9002, true, "own.common.me", "好，不急。", base + 30),
            message(9003, false, "own.common.them", "看完了，没问题。", base + 60),
            message(9004, true, "own.common.me", "👍 🎉 好的", base + 90),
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
        name: "EGUI 社区".to_owned(),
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

/// 频道帖子评论线程的示例评论（demo 截图 / 交互用）。
pub fn mock_comment_thread(root_id: i64) -> Vec<MessageView> {
    let base = crate::store::models::unix_now() - 600;
    let mut comments = vec![
        message(
            root_id * 10 + 1,
            false,
            "阿泽",
            "桌面端 12.1 的话题分组确实好用。",
            base,
        ),
        message(
            root_id * 10 + 2,
            false,
            "栗子",
            "希望评论线程里也能直接看到原帖。",
            base + 30,
        ),
        message(
            root_id * 10 + 3,
            false,
            "林晚",
            "这个改动 +1，等正式版。",
            base + 60,
        ),
    ];
    // 评论里的引用块：目标就是上面第 2 条评论（App 从已加载评论里补全文，
    // 用来截图验证引用块在评论线程里的样式与普通消息区一致）。
    let mut reply = message(
        root_id * 10 + 4,
        false,
        "林晚",
        "同问，原帖里的图是在哪看的？",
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

/// 示例消息的发送者 id：映射到 mock_contacts 里的真实联系人，
/// 让 demo 也能走「点头像进资料页 / 右击弹资料卡」这条真实交互。
fn demo_sender_id(sender: &str, id: i64) -> i64 {
    match sender {
        "林晚" => 3001,
        "陈屿" => 3002,
        "阿泽" => 3003,
        "栗子" => 3004,
        "Kevin" => 3005,
        "老王" => 3006,
        "Yuki" => 3007,
        "妈妈" => 3008,
        "周明远" => 3009,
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

/// 演示「机器人内联键盘」：正文 + 5 行按钮。
///
/// 覆盖内联键盘的全部形态：
/// - 第 1 行单按钮铺满（转发链接，URL 样式 Default）；
/// - 第 2 行两个按钮等分（回调查询 Default + Primary 实心）；
/// - 第 3 行 Danger / Success 实心；
/// - 第 4 行前置自定义 emoji + 超长标签（验证按钮内换行与居中）；
/// - 第 5 行 Buy（右上角信用卡角标）与 Disabled（50% 透明、不可点）。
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
    let text = "Void Bot 已上线：点下面的按钮开始";
    let mut view = message(id, outgoing, "Void Bot", text, date);
    view.inline_keyboard = vec![
        vec![
            button("打开控制面板", "", "inlineKeyboardButtonTypeUrl", 0),
            button(
                "打开 Mini App",
                "buttonStylePrimary",
                "inlineKeyboardButtonTypeWebApp",
                0,
            ),
        ],
        vec![
            button("刷新状态", "", "inlineKeyboardButtonTypeCallback", 0),
            button(
                "确认执行",
                "buttonStylePrimary",
                "inlineKeyboardButtonTypeCallback",
                0,
            ),
        ],
        vec![
            button(
                "删除实例",
                "buttonStyleDanger",
                "inlineKeyboardButtonTypeCallback",
                0,
            ),
            button(
                "备份快照",
                "buttonStyleSuccess",
                "inlineKeyboardButtonTypeCallback",
                0,
            ),
        ],
        vec![
            button("复制链接", "", "inlineKeyboardButtonTypeCopyText", 0),
            button("查看用户", "", "inlineKeyboardButtonTypeUser", 0),
        ],
        vec![
            button("切换聊天", "", "inlineKeyboardButtonTypeSwitchInline", 0),
            button("立即支付", "", "inlineKeyboardButtonTypeBuy", 0),
        ],
        vec![{
            let mut long = button(
                "把当前配置导出为分享链接并发送到收藏夹",
                "",
                "inlineKeyboardButtonTypeCopyText",
                0,
            );
            // 少于正文宽度的标签会在按钮里居中换行。
            long.copy_text = Some("void://share/7f3".to_owned());
            long
        }],
        vec![button(
            "暂不可用",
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
                local_path: Some(path),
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

/// demo 礼物卡片用的本地 TGS（仅样式截图；真实链路由 TDLib 下载礼物贴纸）。
fn demo_gift_sticker_path() -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets/animations/BusinessBots.tgs")
        .to_string_lossy()
        .into_owned()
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
                url: "https://mp.weixin.qq.com/s/perf-2026".to_owned(),
                above_text: false,
                ..Default::default()
            }),
            entities: Vec::new(),
        }),
        date,
    )
}

/// 剧透文本样例：一段正文被 `textEntityTypeSpoiler` 盖住（演示粒子遮罩）。
fn spoiler_text_message(id: i64, date: i64) -> MessageView {
    msg(
        id,
        false,
        "own.common.me",
        MessageContent::Text(TextContent {
            text: "这条消息剧透：周六上新".to_owned(),
            preview: None,
            entities: vec![TextEntity {
                kind: "textEntityTypeSpoiler".to_owned(),
                offset: 7,
                length: 4,
                url: String::new(),
                user_id: 0,
                ..Default::default()
            }],
        }),
        date,
    )
}

/// 引用块样例（「[番剧名称] …」）。
///
/// 一条消息里放两个引用块（普通段 + 标签段），中间夹一行普通正文，
/// 用来验证三件事：
/// - 引用块底色 / 左侧竖条 / 右上角引号三件套（颜色固定链接蓝，不跟主题色）；
/// - 引用块内的 `#话题标签` 保持链接蓝、不加下划线；
/// - 段落级引用（`textEntityTypeBlockquote` 覆盖整段）与普通行交替排版的间距。
///
/// 引用是**段落级**实体：TDLib 给的是「从段首到段尾」的 offset/length，
/// 所以这里按真实文案的字符区间算实体，不是随手截一段。
fn quote_block_message(id: i64, date: i64) -> MessageView {
    // 第一段引用（6 行）+ 普通行 + 第二段引用（3 行）。
    let quote_one = "[番剧名称]：真面目なキミにハマるカラダ THE ANIMATION\n\
                     [番剧别名]：\n\
                     [字幕翻译]：#生肉\n\
                     [系列番剧]：#\n\
                     [发行品牌]：#ピンクパイナップル\n\
                     [发售时间]：2026/11/27";
    let plain = "资源整理 @ppx114514";
    let quote_two = "tags:\n\
                     #AV淫乱 #AV幼なじみ #AVアニメ #AV巨乳 #AV痴女 #アニメ巨乳\n\
                     #AV巨乳痴女 #AV幼馴染 #AVセックス #AVハード系";
    let text = format!("{quote_one}\n{plain}\n{quote_two}");

    let entity = |kind: &str, lo: usize, len: usize| TextEntity {
        kind: kind.to_owned(),
        offset: lo as i32,
        length: len as i32,
        url: String::new(),
        user_id: 0,
        custom_emoji_id: None,
        unix_time: 0,
        date_formatting: None,
    };
    let chars = |s: &str| s.chars().count();

    // 实体 offset / length 的单位是 UTF-16，但这段文案全是 BMP 字符
    // （日文假名、汉字、ASCII），按 char 数算与 UTF-16 一致。
    let one_len = chars(quote_one);
    let plain_len = chars(plain);
    let two_start = one_len + plain_len + 2;

    let mut entities = vec![
        entity("textEntityTypeBlockquote", 0, one_len),
        // `@ppx114514` 在普通行里，按 UTF-16 单元定位（BMP 下与 char 一致）。
        entity("textEntityTypeMention", one_len + 5, 10),
        entity("textEntityTypeBlockquote", two_start, chars(quote_two)),
    ];

    // 引用块内的 #话题标签：逐行扫 `#`，按该行在全文里的 char 起点换算实体位置。
    let mut cursor = 0usize;
    for line in quote_one.split('\n') {
        if let Some(hash) = line.find('#') {
            let tag_len = chars(&line[hash..]);
            entities.push(entity(
                "textEntityTypeHashtag",
                cursor + chars(&line[..hash]),
                tag_len,
            ));
        }
        cursor += chars(line) + 1;
    }
    // 第二个引用是「一行多个标签」，逐个标签定位。
    let mut cursor = two_start;
    for line in quote_two.split('\n') {
        if !line.starts_with('#') {
            cursor += chars(line) + 1;
            continue;
        }
        let mut col = 0usize;
        for word in line.split(' ') {
            if word.starts_with('#') {
                entities.push(entity("textEntityTypeHashtag", cursor + col, chars(word)));
            }
            col += chars(word) + 1;
        }
        cursor += chars(line) + 1;
    }

    msg(
        id,
        false,
        "#2611里番",
        MessageContent::Text(TextContent {
            text,
            preview: None,
            entities,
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

/// 官方频道演示头像：仓库内示例素材（assets/demo/official-channels/ 与 apps icon），
/// 用真实图片解码 / 圆角烘焙路径显示。素材缺失时返回 None（界面退回首字母占位）。
fn demo_avatar(relative_path: &str, file_id: i32) -> Option<crate::store::models::AvatarPhoto> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative_path);
    path.is_file().then(|| crate::store::models::AvatarPhoto {
        id: 0,
        mini: None,
        file_id,
        local_path: Some(path),
    })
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
            local_path: Some(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/app/icon-512.png"),
            ),
        })
    };
    view.reactions = vec![
        // 数字：3 个回应但只知道 2 个回应者。
        Reaction {
            emoji: "\u{1F44D}".to_owned(),
            count: 3,
            recent_senders: vec![3003, 3004],
            sender_names: names(&["阿泽", "栗子"]),
            sender_accents: vec![Some(1), Some(0)],
            sender_photos: vec![photo(), photo()],
            ..Default::default()
        },
        // 头像行：2 个回应，回应者都已知。
        Reaction {
            emoji: "\u{1F389}".to_owned(),
            count: 2,
            recent_senders: vec![3005, 3006],
            sender_names: names(&["Kevin", "老王"]),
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
            sender_names: names(&["林晚", "阿泽"]),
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
        "Kevin",
        3003,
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

/// 清单（`messageChecklist`）演示数据：真实 TDLib `checklist` 形状。
///
/// 标题带 bold 实体（`formattedText.entities`），6 条任务里 2 条已完成
/// （TDLib 用 `completion_date != 0` 表示完成，没有 `is_completed`）；
/// 任务文案带 emoji，便于和卡片里的 emoji 渲染 / 勾选态一起做视觉对比。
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
                "text": "发布前检查项",
                "entities": [{
                    "offset": 0,
                    "length": 5,
                    "type": { "@type": "textEntityTypeBold" }
                }]
            },
            "tasks": [
                task(1, "📹 圆形视频支持", 0),
                task(2, "🧪 回归清单", date),
                task(3, "🔐 两步验证文案", 0),
                task(4, "📦 安装包体积", date),
                task(5, "🌐 语言包同步", 0),
                task(6, "🚀 灰度发布开关", 0)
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
    // 列表 / 置顶预览与真实解析口径一致：`models::content_text` → `[清单] 标题`。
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

/// 带文本实体（粗体 + 链接）的文本消息。
fn rich_text_msg(id: i64, sender: &str, date: i64) -> MessageView {
    msg(
        id,
        false,
        sender,
        MessageContent::Text(TextContent {
            text: "重点：周四 14:00 评审，详见 t.me/tdesign".to_owned(),
            preview: None,
            entities: vec![
                TextEntity {
                    kind: "textEntityTypeBold".to_owned(),
                    offset: 0,
                    length: 2,
                    url: String::new(),
                    user_id: 0,
                    ..Default::default()
                },
                TextEntity {
                    kind: "textEntityTypeTextUrl".to_owned(),
                    offset: 18,
                    length: 12,
                    url: "https://t.me/tdesign".to_owned(),
                    user_id: 0,
                    ..Default::default()
                },
            ],
        }),
        date,
    )
}

/// 带日期实体（TDLib `textEntityTypeDateTime`）的文本消息：正文就是重算后的绝对时间，
/// 实体覆盖整段并用品牌色绘制（与收到的消息同一形态）。
fn date_entity_msg(id: i64, sender: &str, unix_time: i64, date: i64) -> MessageView {
    let text = crate::data::text::date_entity_text(
        unix_time,
        crate::data::text::DateFormatting::Absolute {
            time: crate::data::text::DatePart::Short,
            date: crate::data::text::DatePart::Short,
            day_of_week: false,
        },
        unix_time,
    );
    let text = format!("评审改到 {text}，会议室同步更新");
    let offset = "评审改到 ".encode_utf16().count() as i32;
    let length = crate::data::text::date_entity_text(
        unix_time,
        crate::data::text::DateFormatting::Absolute {
            time: crate::data::text::DatePart::Short,
            date: crate::data::text::DatePart::Short,
            day_of_week: false,
        },
        unix_time,
    )
    .encode_utf16()
    .count() as i32;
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
                date_formatting: Some(crate::data::text::DateFormatting::Absolute {
                    time: crate::data::text::DatePart::Short,
                    date: crate::data::text::DatePart::Short,
                    day_of_week: false,
                }),
                ..Default::default()
            }],
        }),
        date,
    )
}

/// 机器人动账通知：数字区域是 `textEntityTypeCode`。
///
/// 用来验收「行内代码 = 加粗等宽文本、无底色、点击复制」：正文里的交易号 /
fn wallet_notice_msg(id: i64, sender: &str, date: i64) -> MessageView {
    let text = "ID: 6271483068\n昵称: fengyegf\n当前余额: 1.8540$\n\n\
                ==金额动账通知==\n交易号: 20261207000326\n申请时间: 12-07 00:03\n\
                类型: 奖励\n金额: 1.8000$\n审批结果: 审批通过✅";
    // (kind, offset, length)：offset/length 以 UTF-16 code unit 计。
    let entity = |kind: &str, offset: i32, length: i32| TextEntity {
        kind: kind.to_owned(),
        offset,
        length,
        url: String::new(),
        user_id: 0,
        custom_emoji_id: None,
        unix_time: 0,
        date_formatting: None,
    };
    msg(
        id,
        false,
        sender,
        MessageContent::Text(TextContent {
            text: text.to_owned(),
            preview: None,
            entities: vec![
                entity("textEntityTypeCode", 4, 10),
                entity("textEntityTypeCode", 19, 8),
                entity("textEntityTypeCode", 34, 7),
                entity("textEntityTypeCode", 59, 14),
                entity("textEntityTypeCode", 80, 11),
                entity("textEntityTypeCode", 103, 7),
                entity("textEntityTypeCode", 117, 4),
            ],
        }),
        date,
    )
}

/// 1005「前端摸鱼群」的综合演示：一条跨两天的群聊，覆盖消息区全部内容部件与排版形态。
///
/// 时间轴分「昨天」「今天」两段（中间自然出现日期分隔），发送者与自己交替出现，
/// 用来验证分组首行（头像 + 发送者名）、连续消息合并与左右对齐。
fn demo_showcase(base: i64) -> Vec<MessageView> {
    // 今天段从约 70 分钟前开始，昨天段整体前移一天
    let today = base - 600;
    let yesterday = today - 86_400;
    let mut views: Vec<MessageView> = Vec::new();

    // 机器人内联键盘放在最前，TD_OPEN_CHAT=1005 的首屏即可完整查看各类型按钮角标。
    views.push(inline_keyboard_msg(300, false, yesterday - 60));

    // ======================= 昨天 =======================
    // 加人：发送者栗子（3004）把阿泽（3003）拉进群；un1 = 栗子，un2 = 阿泽。
    // 注意 un2 的名字要靠 users 表解析（`ServiceMsg::member_names`），
    // 示例构建由 `mock_users()` 灌进去。
    views.push(service_msg_with_names(
        201,
        "栗子",
        3004,
        false,
        serde_json::json!({
            "@type": "messageChatAddMembers",
            "member_user_ids": [3003],
        }),
        yesterday,
        vec!["阿泽".to_owned()],
    ));
    views.push(message(202, false, "老王", "今晚开黑？", yesterday + 90));

    let mut reply = message(
        203,
        false,
        "栗子",
        "我晚点到，先把版本发了",
        yesterday + 150,
    );
    reply.reply_to = Some(ReplyPreview {
        sender: "老王".to_owned(),
        text: "今晚开黑？".to_owned(),
        kind: "messageText".to_owned(),
        // 老王在 mock_contacts 的 accent 是 7；底纹 id 对应 app/init.rs 注册的 demo TGS。
        accent: Some(7),
        background_emoji: Some(DEMO_REPLY_PATTERN_EMOJI_ID),
        ..ReplyPreview::default()
    });
    // 引用块点击要能跳到被引用消息：真实链路里这个 id 来自 TDLib，示例数据手动补上。
    reply.reply_to_id = 202;
    views.push(reply);

    // 手选「引用」（TDLib `textQuote.is_manual`）：和上一条「回复」并排，用来对比
    // 两种形态——回复正文 1 行、引用正文最多 5 行且右上角带引号图标。
    // 200 是本段里空出来的 id：原先这里和相册首张照片都用 208，同一会话出现两个
    // 同 id 的消息会让多选/悬停的控件标识冲突（真实 TDLib 下 id 在会话内唯一）。
    let mut quoted = message(200, false, "阿泽", "这段确实要注意", yesterday + 200);
    quoted.reply_to = Some(ReplyPreview {
        sender: "老王".to_owned(),
        text: "先把版本发了再上线，别在高峰期动数据库。\n压测基线是周四那版。".to_owned(),
        kind: "messageText".to_owned(),
        quote: true,
        accent: Some(7),
        background_emoji: Some(DEMO_REPLY_PATTERN_EMOJI_ID),
        ..ReplyPreview::default()
    });
    quoted.reply_to_id = 202;
    views.push(quoted);

    views.push(message(
        204,
        true,
        "own.common.me",
        "刚到家，你们先玩",
        yesterday + 240,
    ));
    views.push(sticker_msg(205, false, "老王", "🐶", yesterday + 300));
    views.push(dice_msg(206, false, "老王", "🎲", 5, yesterday + 330));

    views.push(photo_msg(
        207,
        false,
        "阿泽",
        "新到的机械键盘，手感不错",
        1200,
        900,
        0,
        yesterday + 420,
    ));
    views.push(photo_msg(
        208,
        false,
        "阿泽",
        "",
        900,
        1200,
        880,
        yesterday + 520,
    ));
    views.push(photo_msg(
        209,
        false,
        "阿泽",
        "",
        900,
        1200,
        880,
        yesterday + 520,
    ));
    views.push(photo_msg(
        210,
        false,
        "阿泽",
        "周末扫街，随手拍",
        900,
        1200,
        880,
        yesterday + 520,
    ));
    for (index, (width, height)) in [
        (1200, 900),
        (900, 1200),
        (1600, 900),
        (1000, 1000),
        (900, 1600),
        (1400, 1000),
        (800, 1200),
    ]
    .into_iter()
    .enumerate()
    {
        views.push(photo_msg(
            280 + index as i64,
            false,
            "阿泽",
            "",
            width,
            height,
            882,
            yesterday + 560,
        ));
    }
    views.push(video_msg(
        211,
        false,
        "阿泽",
        "开箱视频，声音有点小",
        1280,
        720,
        42,
        yesterday + 620,
    ));

    let mut voice = voice_msg(212, false, "栗子", 8, yesterday + 720);
    if let MessageContent::Voice(item) = &mut voice.content {
        item.transcript = Some("我先撤了，明天对下需求".to_owned());
    }
    views.push(voice);

    views.push(audio_card(
        213,
        false,
        "老王",
        "夜航星",
        "不才",
        214,
        4_800_000,
        "夜航星.mp3",
        yesterday + 840,
    ));

    let mut song_note = message(214, false, "老王", "这歌单曲循环一晚上了", yesterday + 900);
    // 2 个回应、回应者都未知（TDLib 只给最近几个）：界面按「所有人已知才画头像行」
    // 的规则显示数字，这里故意不给 recent_senders。
    song_note.reactions = vec![Reaction {
        emoji: "🎧".to_owned(),
        custom_emoji_id: None,
        count: 2,
        chosen: false,
        ..Default::default()
    }];
    views.push(song_note);

    views.push(text_with_preview(
        215,
        true,
        "own.common.me",
        "这篇性能总结值得看",
        "mp.weixin.qq.com",
        "2026 前端性能优化清单",
        "首屏 1.2s 到 480ms 的完整复盘",
        yesterday + 1000,
    ));
    // 置顶：引用的是上面的文件消息，渲染器按被引消息类型选 ActionPinnedFile。
    let mut pin = service_msg_with(
        216,
        "栗子",
        3004,
        false,
        serde_json::json!({
            "@type": "messagePinMessage",
            "message_id": 215,
        }),
        yesterday + 1080,
    );
    pin.reply_to = Some(ReplyPreview {
        kind: "messageDocument".to_owned(),
        text: "前端性能优化清单.pdf".to_owned(),
        sender: "栗子".to_owned(),
        sender_id: 3004,
        ..Default::default()
    });
    views.push(pin);
    views.push(audio_card(
        217,
        false,
        "栗子",
        "Lo-Fi Beats",
        "Chillhop",
        183,
        6_100_000,
        "lofi-beats.mp3",
        yesterday + 1140,
    ));
    views.push(audio_card(
        218,
        false,
        "阿泽",
        "",
        "",
        327,
        8_400_000,
        "sprint-retro-take12.mp3",
        yesterday + 1260,
    ));
    views.push(message(
        219,
        false,
        "栗子",
        "都早点睡，明天十点站会",
        yesterday + 1380,
    ));

    let mut listened = voice_msg(220, false, "老王", 5, yesterday + 1500);
    if let MessageContent::Voice(item) = &mut listened.content {
        item.listened = true;
    }
    views.push(listened);
    views.push(message(
        221,
        false,
        "阿泽",
        "对了，键盘链接发我下",
        yesterday + 1600,
    ));

    // ======================= 今天 =======================
    views.push(service_msg_with(
        222,
        "栗子",
        3004,
        false,
        serde_json::json!({
            "@type": "messageChatChangeTitle",
            "title": "前端摸鱼群",
        }),
        today,
    ));
    let mut edited = message(223, false, "栗子", "站会改到十点半，别迟到", today + 60);
    edited.edited = true;
    views.push(edited);
    views.push(message(224, false, "老王", "收到", today + 100));
    views.push(voice_msg(225, false, "老王", 12, today + 160));

    views.push(message(
        226,
        true,
        "own.common.me",
        "昨晚那个键盘链接发我下",
        today + 240,
    ));
    let mut contact = contact_card(
        227,
        false,
        "阿泽",
        "陈屿",
        "+86 138 0000 0000",
        DEMO_CONTACT_CARD_USER_ID,
        today + 320,
    );
    // 名片指向的用户 7001 在 mock_users 里带同一张底纹；这里直接填好，
    // 不依赖 App 的元信息帧，单独渲染 mock_messages 也能看到图案。
    if let MessageContent::Contact(item) = &mut contact.content {
        item.background_emoji = Some(DEMO_REPLY_PATTERN_EMOJI_ID);
    }
    views.push(contact);
    views.push(contact_card(228, false, "栗子", "林晚", "", 0, today + 380));

    views.push(place_card(
        229,
        false,
        "阿泽",
        PlaceSpec {
            kind: LocationKind::Location,
            title: "",
            address: "",
            latitude: 30.2741,
            longitude: 120.1551,
            live_period: 0,
        },
        today + 460,
    ));
    views.push(place_card(
        230,
        false,
        "阿泽",
        PlaceSpec {
            kind: LocationKind::LiveLocation,
            title: "",
            address: "",
            latitude: 30.2748,
            longitude: 120.1560,
            live_period: 7200,
        },
        today + 520,
    ));
    views.push(place_card(
        231,
        false,
        "阿泽",
        PlaceSpec {
            kind: LocationKind::Venue,
            title: "老地方烧烤",
            address: "西湖区文三路 100 号",
            latitude: 30.2746,
            longitude: 120.1556,
            live_period: 0,
        },
        today + 600,
    ));
    views.push(message(
        232,
        true,
        "own.common.me",
        "地图收到，12 点老地方见",
        today + 660,
    ));

    views.push(poll_card(
        233,
        false,
        "栗子",
        PollSpec {
            question: "周五团建去哪？",
            options: &[
                ("剧本杀", 5, 45, false, false),
                ("KTV", 3, 27, true, false),
                ("桌游吧", 2, 18, false, false),
                ("各回各家", 1, 10, false, false),
            ],
            total_voters: 11,
            closed: false,
            anonymous: true,
            kind: "pollTypeRegular",
        },
        today + 720,
    ));
    views.push(poll_card(
        234,
        false,
        "阿泽",
        PollSpec {
            question: "这段代码输出什么？",
            // 自己选错（答案其实是票数最高的 1）：用来演示测验的对/错标记
            options: &[
                ("0", 2, 20, true, false),
                ("1", 6, 60, false, true),
                ("undefined", 2, 20, false, false),
            ],
            total_voters: 10,
            closed: true,
            anonymous: false,
            kind: "pollTypeQuiz",
        },
        today + 800,
    ));

    views.push(call_card(
        235,
        false,
        "老王",
        false,
        0,
        "callDiscardReasonMissed",
        today + 860,
    ));
    views.push(call_card(
        236,
        true,
        "own.common.me",
        false,
        332,
        "callDiscardReasonHungUp",
        today + 920,
    ));
    views.push(call_card(
        237,
        false,
        "栗子",
        true,
        65,
        "callDiscardReasonHungUp",
        today + 980,
    ));

    views.push(file_msg(
        238,
        false,
        "栗子",
        "前端评审材料-v3.pdf",
        2_450_000,
        0,
        today + 1040,
    ));
    views.push(file_msg(
        239,
        false,
        "老王",
        "node_modules-backup.zip",
        128_000_000,
        0,
        today + 1080,
    ));
    views.push(file_msg(
        240,
        false,
        "阿泽",
        "交互稿-终版.fig",
        18_600_000,
        0,
        today + 1120,
    ));
    views.push(file_msg(
        241,
        true,
        "own.common.me",
        "会议录音.mp3",
        6_200_000,
        0,
        today + 1160,
    ));
    // 多文件相册（文档 + 音频）：验证与媒体相册共用同一个 album 组件（竖排 + 每条自己的正文）。
    views.push(album_file_msg(
        260,
        "栗子",
        AlbumFileSpec {
            name: "前端评审材料-v3.pdf",
            size: 2_450_000,
            audio: false,
            duration: 0,
            caption: "先把评审材料发你们，第 3 页是排期",
            album_id: 890,
        },
        today + 1180,
    ));
    views.push(album_file_msg(
        261,
        "栗子",
        AlbumFileSpec {
            name: "交互稿-终版.fig",
            size: 18_600_000,
            audio: false,
            duration: 0,
            caption: "",
            album_id: 890,
        },
        today + 1185,
    ));
    views.push(album_file_msg(
        262,
        "栗子",
        AlbumFileSpec {
            name: "评审录音.m4a",
            size: 6_200_000,
            audio: true,
            duration: 128,
            caption: "录音也一起放这了",
            album_id: 890,
        },
        today + 1190,
    ));
    views.push(album_file_msg(
        263,
        "栗子",
        AlbumFileSpec {
            name: "旧版素材归档.zip",
            size: 128_000_000,
            audio: false,
            duration: 0,
            caption: "旧版打包放最后，方便回滚",
            album_id: 890,
        },
        today + 1195,
    ));

    views.push(rich_text_msg(242, "栗子", today + 1240));
    // 日期实体：正文按 unix_time 重算后显示，实体用品牌色（与收到的消息一致）。
    views.push(date_entity_msg(
        9101,
        "栗子",
        today + 12 * 3600 + 1800,
        today + 1245,
    ));
    // 机器人动账通知：数字区域是 code 实体，验收「行内代码不加底色 + 点击复制」。
    views.push(wallet_notice_msg(9103, "快搜机器人", today + 1245));

    let mut thread = message(243, false, "老王", "收到，我按这个顺序改", today + 1300);
    thread.reply_to = Some(ReplyPreview {
        sender: "栗子".to_owned(),
        text: "重点：周四 14:00 评审，详见 t.me/tdesign".to_owned(),
        kind: "messageText".to_owned(),
        ..ReplyPreview::default()
    });
    // 被引用的是上面那条富文本（id 242）：点击引用块跳过去并高亮。
    thread.reply_to_id = 242;
    thread.reactions = vec![
        Reaction {
            emoji: "👍".to_owned(),
            custom_emoji_id: None,
            count: 3,
            chosen: true,
            ..Default::default()
        },
        Reaction {
            emoji: "🎉".to_owned(),
            custom_emoji_id: None,
            count: 1,
            chosen: false,
            ..Default::default()
        },
    ];
    thread.edited = true;
    views.push(thread);

    let mut forwarded = text_with_preview(
        9102,
        true,
        "own.common.me",
        "这周的主题挺有意思",
        "t.me",
        "设计技术周刊 · 第 42 期",
        "聊聊动效与性能的平衡",
        today + 1360,
    );
    forwarded.forward = Some(ForwardInfo {
        from: "设计技术周刊".to_owned(),
        original_author: None,
        ..Default::default()
    });
    // 频道式转发带观看数：验证状态行「观看数 + 时间」在气泡右下角右对齐。
    forwarded.views = 128;
    views.push(forwarded);

    views.push(service_msg_with(
        245,
        "own.common.me",
        1,
        true,
        serde_json::json!({"@type": "messageScreenshotTaken"}),
        today + 1420,
    ));

    let mut spoiler = photo_msg(
        9104,
        false,
        "阿泽",
        "剧透：新头像",
        900,
        1200,
        0,
        today + 1480,
    );
    if let MessageContent::Media(media) = &mut spoiler.content {
        media.spoiler = true;
    }
    views.push(spoiler);

    // 剧透文本
    views.push(msg(
        2501,
        false,
        "阿泽",
        MessageContent::Text(TextContent {
            text: "这条消息剧透：周六上新".to_owned(),
            preview: None,
            entities: vec![TextEntity {
                kind: "textEntityTypeSpoiler".to_owned(),
                offset: 7,
                length: 4,
                url: String::new(),
                user_id: 0,
                ..Default::default()
            }],
        }),
        today + 1490,
    ));

    // 引用块样例（两段引用 + 中间普通行 + 块内 #标签）。
    views.push(quote_block_message(2502, today + 1495));

    views.push(animation_msg(
        247,
        false,
        "阿泽",
        "这个猫太灵性了",
        480,
        270,
        today + 1540,
    ));
    views.push(video_note_msg(248, false, "阿泽", 7, today + 1600));

    let mut animated_sticker = sticker_msg(249, false, "老王", "🐱", today + 1660);
    if let MessageContent::Sticker(item) = &mut animated_sticker.content {
        item.animated = true;
        item.format = StickerFormat::Tgs;
        item.width = 512;
        item.height = 512;
        // 真实链路：贴纸文件已下载时 sticker_item 会带上 local_path；
        // 演示模式用本地 .tgs 走同一播放路径（TD_STICKER_DIR / assets/stickers / 旧客户端素材）。
        item.local_path = demo_sticker_source();
    }
    views.push(animated_sticker);
    views.push(dice_msg(250, false, "老王", "🎯", 0, today + 1690));

    views.push(message(
        251,
        true,
        "own.common.me",
        "周五晚上有人去听 livehouse 吗",
        today + 1760,
    ));
    views.push(audio_card(
        252,
        false,
        "老王",
        "晴天",
        "周杰伦",
        269,
        9_200_000,
        "晴天.mp3",
        today + 1840,
    ));
    views.push(place_card(
        253,
        false,
        "栗子",
        PlaceSpec {
            kind: LocationKind::Location,
            title: "",
            address: "",
            latitude: 31.2304,
            longitude: 121.4737,
            live_period: 0,
        },
        today + 1920,
    ));
    views.push(place_card(
        254,
        false,
        "栗子",
        PlaceSpec {
            kind: LocationKind::Venue,
            title: "MAO Livehouse",
            address: "黄浦区重庆南路 308 号",
            latitude: 31.2189,
            longitude: 121.4742,
            live_period: 0,
        },
        today + 1980,
    ));

    views.push(poll_card(
        255,
        false,
        "老王",
        PollSpec {
            question: "livehouse 拼车？",
            options: &[
                ("我来开车", 3, 60, true, false),
                ("蹭车 +1", 2, 40, false, false),
            ],
            total_voters: 5,
            closed: false,
            anonymous: true,
            kind: "pollTypeRegular",
        },
        today + 2060,
    ));
    // 投票（完整形态）：带描述 + 已投票 + 允许重投 + 多选。
    // 用来验证 结果界面的四件套：描述行（text-xs 灰）、左侧百分比列、
    // 下方 h-1.5 进度条、底部「共 N 票 + 重新投票」——注意行内不再出现「N 票」。
    views.push(poll_card_full(
        272,
        false,
        "阿泽",
        PollFullSpec {
            question: "下次内测安排在什么时候？",
            description: "选个大家都能到的时间，投票后可以重新投。",
            // 自己选了「周六晚上」（已投票 → 结果界面）
            options: &[
                ("周五晚上", 4, 24, false),
                ("周六下午", 6, 35, false),
                ("周六晚上", 7, 41, true),
            ],
            total_voters: 17,
            closed: false,
            anonymous: true,
            kind: "pollTypeRegular",
            allow_multiple_answers: true,
            allow_revoting: true,
            vote_restriction: "",
            correct_index: None,
        },
        today + 2120,
    ));

    views.push(message(
        256,
        false,
        "栗子",
        "我先去开会，回来聊",
        today + 2140,
    ));
    views.push(service_msg_with(
        257,
        "栗子",
        3004,
        false,
        serde_json::json!({
            "@type": "messageChatSetMessageAutoDeleteTime",
            "message_auto_delete_time": 604800,
        }),
        today + 2200,
    ));
    views.push(checklist_msg(258, "阿泽", today + 2260));
    // 末尾贴纸同样带真实 TGS 源（可见区域直接验证动画播放链路）。
    let mut last_sticker = sticker_msg(259, false, "老王", "🐶", today + 2320);
    if let MessageContent::Sticker(item) = &mut last_sticker.content {
        item.animated = true;
        item.format = StickerFormat::Tgs;
        item.width = 512;
        item.height = 512;
        item.local_path = demo_sticker_source();
    }
    views.push(last_sticker);
    // 清单的两条服务消息（引用上面 id=258 的清单）：新增任务 + 勾选任务。
    // 服务消息的任务文本来自**兄弟消息**，由 `App::refresh_message_meta` 解析后填
    // `ServiceMsg.checklist`——demo 里也走同一条真实路径，不是写死的文案。
    views.push(service_msg_with(
        270,
        "栗子",
        3004,
        false,
        serde_json::json!({
            "@type": "messageChecklistTasksAdded",
            "checklist_message_id": 258,
            "tasks": [
                {
                    "id": 7,
                    "text": { "text": "📦 安装包签名与公证", "entities": [] },
                    "completed_by": null,
                    "completion_date": 0
                },
                {
                    "id": 8,
                    "text": { "text": "📱 移动端弱网回归", "entities": [] },
                    "completed_by": null,
                    "completion_date": 0
                }
            ]
        }),
        today + 2380,
    ));
    views.push(service_msg_with(
        271,
        "阿泽",
        3003,
        false,
        serde_json::json!({
            "@type": "messageChecklistTasksDone",
            "checklist_message_id": 258,
            "marked_as_done_task_ids": [2],
            "marked_as_not_done_task_ids": []
        }),
        today + 2410,
    ));
    // 「为此聊天设置了新壁纸」：对方（私聊里是「权 王」这类对方名）设置的新壁纸。
    // content 与真实 TDLib 完全同构（message content → chatBackground → background），
    // 卡片走的是同一条解析 / 绘制路径；背景用蓝色渐变，便于肉眼确认渐变方向。
    views.push(wallpaper_card_message(273, "老王", today + 2440));
    // 「更换聊天头像」：与壁纸卡同款方卡，验收圆形预览 / 查看按钮。
    views.push(avatar_change_message(274, "老王", today + 2470));

    // 未投票的选择界面：验证单选框垂直居中、富文本 emoji、选项媒体和单选项菜单。
    let mut selection_poll = poll_card_full(
        275,
        false,
        "阿泽",
        PollFullSpec {
            question: "投票样式验收 👀",
            description: "核对选项对齐与媒体 😊",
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
        today + 2500,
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
            file_name: "You Get Me".to_string(),
            performer: "CJX7816".to_string(),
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
            location_text: "杭州 · 西湖".to_string(),
            latitude: 30.2741,
            longitude: 120.1551,
            ..Default::default()
        });
        poll.options[2].media = Some(PollMediaItem {
            kind: PollMediaKind::Link,
            url: "https://telegram.org".to_string(),
            ..Default::default()
        });
    }
    views.push(selection_poll);

    for view in &mut views {
        view.sync_legacy_sticker();
    }
    views
}

// ── 话题示例数据（对话列表 / 对话页话题栏截图用）────────────────────
// 话题布局还在开发中：这里先给空集合 + 空列表，保证 demo 构建可编译；
// 真实示例（三种布局 / 话题行 / 频道私信）等话题页面收尾时再补。

// 话题演示数据见 store::mock_topics（本文件只保留对话列表 / 消息区夹具）。
