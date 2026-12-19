//! 资料页（用户 / 频道 / 群组）的数据模型。
//!
//! 示例数据构建按 ChatItem / ContactItem / 当前登录用户生成**确定性**的样例资料；
//! 默认构建只展示 getMe / getUser / chat 对象里拿到的字段，
//! 后续从 TDLib 的 getUserFullInfo / getChatFullInfo 填充同一结构，UI 不需要再改。

#[cfg(any(feature = "demo", test))]
use super::mock::mock_contacts;
use serde_json::Value;

use crate::data::profile_badges::{self, RoleBadgeKind};

use super::message::{sticker_item_from_json, StickerItem, TextEntity};
use super::models::{AvatarPhoto, ChatItem, ChatKind, ContactItem, UserInfo, VerificationStatus};
use crate::store::stories::{StoryKind, StoryMediaFile};

/// 资料页种类（决定 hero 副标题、操作按钮集合与标签可见性）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileKind {
    /// 自己（设置主页资料卡 / 保存的消息进入）
    Own,
    /// 其他用户（私聊）
    User,
    /// 频道
    Channel,
    /// 群组（含超级群）
    Group,
    /// 机器人
    Bot,
    /// 秘密聊天（复用用户资料，但标签集合按 走 secret 分支）
    Secret,
}

/// 当前用户在群 / 频道里的成员身份（TDLib `chatMemberStatus.@type` 的投影）。
///
/// 只保留「能不能改群信息」需要区分的几种；判定见
/// [`ProfileData::can_edit_chat_info`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProfileMemberStatus {
    /// 还没拉到 supergroup / basicGroup。fail-closed：不渲染编辑入口。
    #[default]
    Unknown,
    Creator,
    Administrator,
    Member,
    Restricted,
    Left,
    Banned,
}

impl ProfileMemberStatus {
    /// `status` JSON → 成员身份；缺字段 / 未知类型返回 `None`（调用方保留原值）。
    fn from_json(status: Option<&Value>) -> Option<Self> {
        let kind = status?.get("@type").and_then(Value::as_str)?;
        Some(match kind {
            "chatMemberStatusCreator" => Self::Creator,
            "chatMemberStatusAdministrator" => Self::Administrator,
            "chatMemberStatusMember" => Self::Member,
            "chatMemberStatusRestricted" => Self::Restricted,
            "chatMemberStatusLeft" => Self::Left,
            "chatMemberStatusBanned" => Self::Banned,
            _ => return None,
        })
    }

    /// 成员身份缓存（`store::membership`）→ 资料页权限输入。
    pub fn from_membership(status: crate::store::membership::MemberStatus) -> Self {
        use crate::store::membership::MemberStatus as M;
        match status {
            M::Unknown => Self::Unknown,
            M::Creator { .. } => Self::Creator,
            M::Administrator { .. } => Self::Administrator,
            M::Member => Self::Member,
            M::Restricted { .. } => Self::Restricted,
            M::Left => Self::Left,
            M::Banned => Self::Banned,
        }
    }
}

/// 「谁能改这个群 / 频道的信息」的原始权限位（TDLib 真实字段的投影）。
///
/// 判定规则：
/// status 缺失 → false；Member → `chat.permissions.can_change_info`；
/// Creator → true；Administrator → `status.rights.can_change_info`；
/// Restricted → `status.permissions.can_change_info`。
///
/// 这里只存原始位，判定统一走 [`ProfileData::can_edit_chat_info`]：
/// 页面不允许自己拿这些字段拼条件，必须统一走 [`ProfileData::can_edit_chat_info`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProfileChatRights {
    pub member_status: ProfileMemberStatus,
    /// `chat.permissions.can_change_info`：普通成员的默认权限（管理员 / 创建者绕过它）。
    pub chat_permissions_can_change_info: bool,
    /// 管理员 `status.rights.can_change_info`。
    pub admin_rights_can_change_info: bool,
    /// 受限成员 `status.permissions.can_change_info`。
    pub restricted_permissions_can_change_info: bool,
    /// `supergroup.restriction_info` 非空（服务端限制访问）：编辑入口一律不渲染。
    pub restricted_by_service: bool,
}

/// 资料页底部标签（顺序即渲染顺序，对应 buildProfileTabs）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileTabKey {
    Stories,
    Archived,
    Gifts,
    Groups,
    Members,
    Media,
    Files,
    Links,
    Music,
    Voice,
    Gifs,
}

impl ProfileTabKey {
    /// 中文文案（zh-CN 语言包对应key）。
    pub fn label(self) -> &'static str {
        match self {
            Self::Stories => "动态",
            Self::Archived => "归档动态",
            Self::Gifts => "礼物",
            Self::Groups => "共同群组",
            Self::Members => "成员",
            Self::Media => "共享媒体",
            Self::Files => "文件",
            Self::Links => "链接",
            Self::Music => "音乐",
            Self::Voice => "语音",
            Self::Gifs => "GIF",
        }
    }

    /// 对应的语言包 key。
    ///
    /// 渲染处按 crate::i18n::tr(key, label()) 取文案：语言包没下载时回落中文原文。
    /// label() 不能直接返回译文——它要给非 UI 线程用，也要保持 &'static str。
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Stories => "ProfileStories",
            Self::Archived => "ArchivedStories",
            Self::Gifts => "ProfileGifts",
            Self::Groups => "SharedGroupsTab2",
            Self::Members => "ChannelMembers",
            Self::Media => "SharedMediaTab2",
            Self::Files => "SharedFilesTab2",
            Self::Links => "SharedLinksTab2",
            Self::Music => "SharedMusicTab2",
            Self::Voice => "SharedVoiceTab2",
            Self::Gifs => "SharedGIFsTab2",
        }
    }

    /// 由调试用的页面 key 反查标签（TD_PROFILE_TAB）。
    pub fn from_key(key: &str) -> Option<ProfileTabKey> {
        Some(match key.to_ascii_lowercase().as_str() {
            "stories" | "story" => ProfileTabKey::Stories,
            "archived" => ProfileTabKey::Archived,
            "gifts" | "gift" => ProfileTabKey::Gifts,
            "groups" => ProfileTabKey::Groups,
            "members" => ProfileTabKey::Members,
            "media" => ProfileTabKey::Media,
            "files" => ProfileTabKey::Files,
            "links" => ProfileTabKey::Links,
            "music" => ProfileTabKey::Music,
            "voice" => ProfileTabKey::Voice,
            "gifs" | "gif" => ProfileTabKey::Gifs,
            _ => return None,
        })
    }

    /// 共享媒体计数请求里的 filter key → 标签。
    ///
    /// key 来自 `count:{chat_id}:{key}`（`searchChatMessages` 的 limit=1 计数请求），
    /// 与 `request_profile_counts` / `request_profile_media` 的 filter 一一对应。
    pub fn from_count_key(key: &str) -> Option<ProfileTabKey> {
        Some(match key {
            "photo" => ProfileTabKey::Media,
            "document" => ProfileTabKey::Files,
            "url" => ProfileTabKey::Links,
            "audio" => ProfileTabKey::Music,
            "voice" => ProfileTabKey::Voice,
            "animation" => ProfileTabKey::Gifs,
            _ => return None,
        })
    }
}

/// 一个标签：key + 计数（>0 时显示角标，-1 表示不显示）。
#[derive(Debug, Clone, Copy)]
pub struct ProfileTab {
    pub key: ProfileTabKey,
    pub count: i32,
}

/// 共享媒体宫格里的一个格子。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Photo,
    Video,
    Gif,
}

#[derive(Debug, Clone)]
pub struct MediaTile {
    pub kind: MediaKind,
    /// 缩略图（TDLib `photo` 的最小档 / 视频封面）：有图就画图，没有才退回渐变。
    pub photo: Option<AvatarPhoto>,
    /// 演示占位色：主题内置头像渐变下标 0..7（真实链路换成缩略图纹理）。
    pub gradient: u8,
    /// 视频/GIF 时长（秒），照片为 0。
    pub duration: u32,
    /// 来源会话 / 消息 id（右键「在聊天中查看」用；None 时菜单项隐藏）。
    pub chat_id: Option<i64>,
    pub message_id: Option<i64>,
}

/// 动态相册里的一个竖版格子（资料页「故事」标签网格）。
///
/// 动态格规格：aspect-3/4 + 圆角 8 + 右下角时长/直播角标；
/// 内容同时是播放器的数据源（StoryItem::from_profile_tile），点格子直接开 viewer。
#[derive(Debug, Clone)]
pub struct StoryTile {
    pub gradient: u8,
    pub duration: u32,
    /// TDLib story.id（播放器定位 / 删除用）
    pub story_id: i32,
    /// 内容类型（照片 / 视频 / 直播 / 不支持）
    pub kind: StoryKind,
    /// 封面：照片取最大尺寸、视频取官方缩略图（复用头像下载/解码管线）
    pub photo: Option<AvatarPhoto>,
    /// 照片的全部尺寸档（小→大）：播放器分档渐进加载
    pub photo_tiers: Vec<AvatarPhoto>,
    /// 视频本体（播放器 TDLib 流式播放；照片 / 直播为空）
    pub video: Option<StoryMediaFile>,
    /// 无声动画视频（video.is_animation：不显示静音按钮）
    pub animation: bool,
    /// 文案（播放器底部渐变层）
    pub caption: String,
    /// 发布时间（Unix 秒，播放器显示相对时间）
    pub date: i64,
}

/// 礼物稀有度（TDLib `upgradedGiftAttributeRarity*`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GiftRarity {
    /// 千分比稀有度：每 1000 个升级礼物中出现的次数（0 显示为 <0.1%）。
    PerMille(i32),
    Uncommon,
    Rare,
    Epic,
    Legendary,
}

impl GiftRarity {
    /// 从 TDLib 的 rarity JSON 解析；未知返回 None。
    pub fn from_json(value: Option<&Value>) -> Option<Self> {
        let value = value?;
        Some(match value.get("@type").and_then(Value::as_str)? {
            "upgradedGiftAttributeRarityPerMille" => {
                Self::PerMille(value.get("per_mille").and_then(Value::as_i64).unwrap_or(0) as i32)
            }
            "upgradedGiftAttributeRarityUncommon" => Self::Uncommon,
            "upgradedGiftAttributeRarityRare" => Self::Rare,
            "upgradedGiftAttributeRarityEpic" => Self::Epic,
            "upgradedGiftAttributeRarityLegendary" => Self::Legendary,
            _ => return None,
        })
    }

    /// 百分比文案（千分比 / 10，整数不带小数）。
    pub fn percent_text(&self) -> Option<String> {
        let Self::PerMille(per_mille) = self else {
            return None;
        };
        if *per_mille <= 0 {
            return None;
        }
        let percent = *per_mille as f32 / 10.0;
        if *per_mille < 10 || percent.fract().abs() > f32::EPSILON {
            Some(format!("{percent:.1}%"))
        } else {
            Some(format!("{percent:.0}%"))
        }
    }
}

/// 礼物发送者 / 所有者（名字、头像由 App 用 users / chats 缓存补齐）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GiftParty {
    pub name: String,
    pub photo: Option<AvatarPhoto>,
    pub accent: u8,
    /// 已删除 / 空账户：头像画幽灵，不画首字母。
    pub deleted: bool,
}

/// 礼物关系方（TDLib `MessageSender` 的瘦身版，回包后用来查缓存）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GiftPeer {
    User(i64),
    Chat(i64),
}

impl GiftPeer {
    /// 从 TDLib `MessageSender` JSON 解析。
    pub fn from_json(value: &Value) -> Option<Self> {
        match value.get("@type").and_then(Value::as_str)? {
            "messageSenderUser" => {
                let id = crate::store::models::int_field(value, "user_id")?;
                (id > 0).then_some(Self::User(id))
            }
            "messageSenderChat" => {
                let id = crate::store::models::int_field(value, "chat_id")?;
                (id != 0).then_some(Self::Chat(id))
            }
            _ => None,
        }
    }
}

/// 普通礼物（TDLib `gift` 里展示需要的字段）。
#[derive(Debug, Clone)]
pub struct RegularGift {
    pub id: i64,
    pub star_count: i64,
    pub sticker: StickerItem,
}

/// 升级礼物（NFT）的一个属性：型号 / 背景 / 图案。
#[derive(Debug, Clone)]
pub struct GiftAttribute {
    pub name: String,
    pub sticker: StickerItem,
    pub rarity: Option<GiftRarity>,
}

/// 升级礼物背景（TDLib `upgradedGiftBackdrop`）：四色 RGB + 名字 + 稀有度。
#[derive(Debug, Clone, Default)]
pub struct GiftBackdrop {
    pub name: String,
    pub rarity: Option<GiftRarity>,
    pub center_color: u32,
    pub edge_color: u32,
    pub symbol_color: u32,
    pub text_color: u32,
}

/// 升级礼物（NFT 礼物）。
#[derive(Debug, Clone)]
pub struct UpgradedGift {
    pub id: i64,
    pub title: String,
    pub name: String,
    /// 升级礼物的编号（卡片右上是带 #number 的丝带）。
    pub number: i32,
    pub total_upgraded_count: i32,
    pub max_upgraded_count: i32,
    pub is_premium: bool,
    pub is_crafted: bool,
    pub model: GiftAttribute,
    pub symbol: GiftAttribute,
    pub backdrop: GiftBackdrop,
    pub owner_peer: Option<GiftPeer>,
    pub owner_name: String,
    pub owner: Option<GiftParty>,
    pub original_sender_peer: Option<GiftPeer>,
    pub original_sender: Option<GiftParty>,
    pub original_date: i64,
    pub original_text: String,
    pub value_currency: String,
    pub value_amount: i64,
}

/// 一份收到礼物的展示数据。
#[derive(Debug, Clone)]
pub enum GiftKind {
    Regular(RegularGift),
    Upgraded(UpgradedGift),
}

/// 资料页礼物格（普通卡片 / NFT 渐变卡片）。
#[derive(Debug, Clone)]
pub struct GiftTile {
    pub received_gift_id: String,
    pub kind: GiftKind,
    pub is_private: bool,
    pub is_pinned: bool,
    pub is_saved: bool,
    /// Unix 秒。
    pub date: i64,
    pub sender_peer: Option<GiftPeer>,
    pub sender: Option<GiftParty>,
    /// 送出时附带的留言（`receivedGift.text`）。
    pub text: String,
    /// 留言的格式化实体（`formattedText.entities`）：含自定义 emoji / 粗体等。
    pub text_entities: Vec<crate::store::message::TextEntity>,
}

/// 礼物收藏夹（礼物 tab 顶部的胶囊导航）。
#[derive(Debug, Clone)]
pub struct GiftCollectionInfo {
    pub id: i32,
    pub name: String,
    pub icon: Option<StickerItem>,
    pub gift_count: i32,
}

#[derive(Debug, Clone)]
pub struct FileRow {
    pub name: String,
    /// 文件大小（字节）；页面上按 fileSize / 1024 显示 KB。
    pub size_bytes: u64,
    /// 来源会话 / 消息 id（右键「在聊天中查看」用；None 时菜单项隐藏）。
    pub chat_id: Option<i64>,
    pub message_id: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct LinkRow {
    pub title: String,
    pub site: String,
    pub url: String,
    /// 来源会话 / 消息 id（右键「在聊天中查看」用；None 时菜单项隐藏）。
    pub chat_id: Option<i64>,
    pub message_id: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct MusicRow {
    pub title: String,
    pub performer: String,
    pub duration: u32,
    /// 专辑封面（`first_profile_audio.album_cover_thumbnail`）：资料音乐卡有封面就画真图，
    /// 没有才退回渐变 + 音符占位。
    pub cover: Option<AvatarPhoto>,
    /// TDLib 音频文件 id（声明层 `audio.audio.id`）：资料页播放时据此请求下载。
    pub file_id: Option<i32>,
    /// 音频文件字节数（`audio.audio.size`）：边下边播拿它当总长算缓冲段，0 = 未知。
    pub file_size: i64,
    /// 音频消息 id（共享音乐标签的行来自 `searchChatMessages`）；保存的音乐卡没有消息 id。
    pub message_id: Option<i64>,
    /// 来源会话 id（右键「在聊天中查看」用；保存的音乐卡没有会话，菜单项隐藏）。
    pub chat_id: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct VoiceRow {
    pub title: String,
    pub duration: u32,
    /// 来源会话 / 消息 id（右键「在聊天中查看」用；None 时菜单项隐藏）。
    pub chat_id: Option<i64>,
    pub message_id: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct GroupRow {
    pub title: String,
    /// 群成员数（共同群组数据模型预留字段）。
    pub members: i32,
    pub accent: u8,
    /// 群头像照片。
    pub photo: Option<AvatarPhoto>,
    /// 群 chat id（`getGroupsInCommon` 返回的 chat_ids）：点击行打开该群资料页用。
    pub chat_id: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct MemberRow {
    pub name: String,
    /// 已删除 / 空账户（`userTypeDeleted` / `userTypeUnknown`）：头像画幽灵。
    pub deleted: bool,
    pub accent: u8,
    pub status: String,
    /// 成员头像照片（`getChatMembers` 接入后填充；None 时退回渐变 + 首字母）。
    pub photo: Option<AvatarPhoto>,
    /// 成员 user id（点击成员打开其资料页）：示例数据没有真实 user id 时为 None。
    pub user_id: Option<i64>,
}

/// 机器人资料区块（用户信息卡里的 bot 块：简介 / 命令 / 主 Mini App 按钮）。
#[derive(Debug, Clone, Default)]
pub struct BotPanel {
    pub short_description: String,
    pub description: String,
    /// `bot_info.commands`（UI 只展示前 8 条）。
    pub commands: Vec<BotCommandRow>,
    /// `bot_info.menu_button.text`：主 Mini App 按钮的文案。
    pub menu_button_text: Option<String>,
    /// `userTypeBot.has_main_web_app`：有主 Mini App 才显示按钮。
    pub has_main_web_app: bool,
    /// `userTypeBot.can_join_groups`：显示「添加到群组/频道」入口。
    pub can_join_groups: bool,
}

impl BotPanel {
    /// 区块正文是否什么都没有（只有「机器人」标题时仍然显示标题行）。
    pub fn has_body(&self) -> bool {
        self.has_main_web_app
            || self.can_join_groups
            || !self.short_description.is_empty()
            || !self.description.is_empty()
            || !self.commands.is_empty()
    }
}

/// 一行 bot 命令（`/start` + 说明）。
#[derive(Debug, Clone)]
pub struct BotCommandRow {
    pub command: String,
    pub description: String,
}

/// 资料页弹层（纯 UI 状态；真正的 TDLib 动作后续接入）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProfileDialog {
    #[default]
    None,
    /// 秘密聊天加密密钥（可视化 identicon + hex）。
    SecretKey,
    /// 自动删除消息选项。
    AutoDelete,
    /// 会员 emoji 状态选择器。
    EmojiStatus,
    /// 编辑联系人（openEditContact：改通讯录里的名 / 姓）。
    EditContact,
    /// 礼物详情（GiftDetailDialog：普通 / NFT 礼物共用）。
    GiftDetail,
    /// 禁用 / 允许分享的确认弹窗（ProtectedContentDialog： = 允许分享）。
    ProtectedContent { enable: bool },
    /// 机器人「添加到群组或频道」：选择对话 +（群组 / 频道）管理员权限弹窗。
    BotAddToGroup,
    /// 举报会话（reportChat 选项流；状态在 `ui::pages::profile::ReportChatState`）。
    ReportChat,
}

impl ProfileDialog {
    /// `TD_PROFILE_DIALOG=...` 调试值 → 弹层（截图用，未知值 = 不弹）。
    ///
    /// App 启动钩子与资料页页面钩子共用这一份解析，避免两处各写一份匹配。
    pub fn from_debug_env(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "secret_key" => Self::SecretKey,
            "auto_delete" => Self::AutoDelete,
            "emoji_status" => Self::EmojiStatus,
            "protected_content" => Self::ProtectedContent { enable: false },
            "protected_content_enable" => Self::ProtectedContent { enable: true },
            "bot_add" => Self::BotAddToGroup,
            _ => Self::None,
        }
    }
}

/// 个人频道订阅卡（→ chat + 成员数 + 最新推送）。
#[derive(Debug, Clone)]
pub struct PersonalChannelCard {
    pub title: String,
    pub subscribers: i32,
    /// 最新推送预览文案。
    pub preview: String,
    /// 最新推送时间文案。
    pub time: String,
    pub photo: Option<AvatarPhoto>,
    pub accent: u8,
}

/// TDLib `areaPosition`：贴纸在卡片上的位置，全部是相对卡片宽 / 高的**百分比**。
///
/// 字段对照 `assets/td_api.tl`：
/// `areaPosition x_percentage y_percentage width_percentage height_percentage
/// rotation_angle corner_radius_percentage`。`x / y` 是贴纸**中心**，
/// `rotation_angle` 是顺时针角度，`corner_radius_percentage` 按卡片**宽度**取百分比
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AreaPosition {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub rotation: f64,
    pub corner_radius: f64,
}

impl AreaPosition {
    /// 解析 `areaPosition`；宽或高不是正数的条目直接丢掉（画不出来）。
    ///
    /// `x / y` 允许超出 0–100（TDLib 只要求贴纸中心在卡内，旋转后的角可以出界）。
    fn from_json(value: &Value) -> Option<Self> {
        let number = |key: &str| value.get(key).and_then(Value::as_f64).unwrap_or(0.0);
        let position = Self {
            x: number("x_percentage"),
            y: number("y_percentage"),
            width: number("width_percentage"),
            height: number("height_percentage"),
            rotation: number("rotation_angle"),
            corner_radius: number("corner_radius_percentage"),
        };
        (position.width > 0.0 && position.height > 0.0).then_some(position)
    }
}

/// 礼物 backdrop 的四色（TDLib `upgradedGiftBackdropColors`，值域 0xRRGGBB）。
///
/// 这是卡面配色的**唯一**来源：背景渐变、侧面厚度、极光、符号点阵都由它推导，
/// 绘制层不另外写死颜色（AGENTS §6.1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WalletCardColors {
    pub center: u32,
    pub edge: u32,
    pub symbol: u32,
    pub text: u32,
}

/// 卡面贴纸（TDLib `tonWalletCardSticker`）：一枚收藏礼物贴在卡面哪里。
#[derive(Debug, Clone)]
pub struct WalletCardSticker {
    pub position: AreaPosition,
    /// 礼物模型贴纸：`nft.gift.model.sticker`；没有礼物时退回 NFT 自己的 `nft.sticker`。
    pub sticker: Option<StickerItem>,
    /// 礼物配色：`upgradedGiftBackdropColors` 原值（绘制层不再用它画占位，贴纸未落盘时整枚不显示）。
    pub colors: Option<WalletCardColors>,
}

/// Gram 钱包卡（余额 ≥ 0.01 GRAM 才显示）。
#[derive(Debug, Clone)]
pub struct WalletCard {
    pub address: String,
    /// 余额（GRAM，不是 nanoGram）。
    pub gram: f64,
    /// 卡面配色：`background_nft_address` 指向的那枚贴纸的礼物 backdrop；None = 默认蓝卡。
    pub colors: Option<WalletCardColors>,
    /// 卡面符号点阵用的礼物 symbol 贴纸（同一个背景礼物）。
    pub symbol: Option<StickerItem>,
    /// 贴在卡面上的收藏礼物贴纸（`ton_wallet_card.stickers`）。
    pub stickers: Vec<WalletCardSticker>,
}

/// 营业信息。
#[derive(Debug, Clone, Default)]
pub struct BusinessInfo {
    pub address: String,
    pub latitude: f64,
    pub longitude: f64,
    /// 展开后的营业时段：(日期, 时间)。
    pub hours: Vec<(String, String)>,
    /// 当前状态文案（营业中 / 已关闭 / 几点开门）。
    pub open_text: String,
    pub is_open: bool,
}

/// 资料页整页数据（一次打开生成一份，页面只读）。
#[derive(Debug, Clone)]
pub struct ProfileData {
    pub kind: ProfileKind,
    /// 从会话打开时有 chat id（后端动作要靠它）。
    pub chat_id: Option<i64>,
    /// 频道 / 超级群的 `supergroup_id`（认证标识 / 成员数走 `getSupergroup`）。
    pub supergroup_id: Option<i64>,
    /// 普通群的 `basic_group_id`（简介 / 头像走 `getBasicGroupFullInfo`）。
    pub basic_group_id: Option<i64>,
    /// 所属社区 id（`supergroupFullInfo.community_id` / bot 的 `userFullInfo.community_id`；
    /// 0 = 不在任何社区里）。资料页内容末尾的社区入口卡片按它显示。
    pub community_id: i64,
    /// 用户 / 会话的 TDLib id，用于「ID」行展示与复制。
    pub id: i64,
    pub title: String,
    /// 用户账号已注销：资料页头像也改画通用用户图标。
    pub deleted: bool,
    /// 头像照片（用户 `profile_photo` / 会话 `photo`）；没有时退回渐变 + 首字母。
    pub photo: Option<AvatarPhoto>,
    pub username: Option<String>,
    /// 附加用户名（蓝色小字逐个可复制）。
    pub extra_usernames: Vec<String>,
    pub bio: Option<String>,
    /// 简介的 TDLib 富文本实体（`userFullInfo.bio` 是 formattedText；聊天描述是纯文本，实体为空）。
    pub bio_entities: Vec<TextEntity>,
    pub phone: Option<String>,
    pub birthday: Option<String>,
    pub location: Option<String>,
    /// hero 状态行：在线 / 最近在线 2 小时前 / 13 位成员。
    pub status: String,
    pub online: bool,
    pub accent: u8,
    /// 资料页背景平铺的 custom emoji id（`profile_background_custom_emoji_id`；
    /// None = 只画强调色渐变，不打图案）。
    pub profile_background_emoji: Option<i64>,
    /// 是否在通讯录里（「更多」菜单的「编辑联系人 / 删除联系人」只看它）。
    pub is_contact: bool,
    /// 私聊「保护内容」当前状态（`chat.has_protected_content`）。
    pub protected_content: bool,
    /// 是否已被自己屏蔽（`userFullInfo.block_list` 非空）。
    pub blocked: bool,
    pub verified: bool,
    pub scam: bool,
    /// 虚假频道/群组（`verification_status.is_fake`）。
    pub fake: bool,
    /// 会员（Premium）：昵称旁的 emoji 状态槽位；无状态时画星标。
    pub premium: bool,
    /// 会员 emoji 状态的自定义 emoji id（`emojiStatusTypeCustomEmoji` / 升级礼物模型 emoji）。
    pub emoji_status: Option<i64>,
    /// 机构认证自定义 emoji id（`verification_status.bot_verification_icon_custom_emoji_id`）：
    /// 有值时名称左侧画 20px emoji，并替代蓝 V。
    pub verify_emoji: Option<i64>,
    /// 机构认证说明（`userFullInfo / supergroupFullInfo.bot_verification.custom_description.text`）。
    pub verify_title: Option<String>,
    /// 名称旁角色标识（开发者 / 贡献者 / 官方群组；硬编码 id 表，非 TDLib 字段）。
    pub role_badge: Option<RoleBadgeKind>,
    /// 用户评级等级（`userFullInfo.rating.level`，负数也是合法等级）。
    pub rating_level: Option<i32>,
    /// 官方支持账号（bot「添加到群组」入口要隐藏）。
    pub is_support: bool,
    /// 机器人资料区块（仅 `ProfileKind::Bot`）。
    pub bot: Option<BotPanel>,
    /// 个人频道订阅卡（`userFullInfo.personal_chat_id`）。
    pub personal_channel: Option<PersonalChannelCard>,
    /// Gram 钱包缩略卡（`userFullInfo.ton_wallet_card`）。
    pub wallet: Option<WalletCard>,
    /// 营业信息（位置 + 营业时间）。
    pub business: Option<BusinessInfo>,
    /// 秘密聊天 id（`chatTypeSecret.secret_chat_id`；加密密钥弹窗用）。
    pub secret_chat_id: Option<i64>,
    /// 自动删除消息时长（秒；0 = 从不）。
    pub auto_delete_seconds: u32,
    /// 秘密聊天加密密钥 hash（前 32 字节）。
    pub secret_key: Option<Vec<u8>>,
    /// 个人频道 chat id（`userFullInfo.personal_chat_id`；非 0 时才请求频道卡数据——
    /// 频道 / 超级群的 chat id 是负数 `-100…`，按 >0 过滤会把已设置的个人频道当成未设置）。
    pub personal_chat_id: Option<i64>,
    /// 保存的音乐卡（`userFullInfo.first_profile_audio`，与共享音乐 tab 无关）。
    pub saved_music: Option<MusicRow>,
    /// 礼物总数（`userFullInfo / supergroupFullInfo.gift_count`）：礼物 tab 计数与出现条件。
    pub gift_count: i32,
    /// 动态未读：头像故事环高亮（StoryRing 未读/已读状态）。
    pub story_unread: bool,
    /// 有直播动态：头像故事环整圈红色（storyRingGradientFor 的 live 分支）。
    pub story_live: bool,
    /// 活跃动态总条数：头像环按条数分段。
    pub story_segments: u8,
    /// 其中未看的条数：这几段走未读渐变。
    pub story_unread_segments: u8,
    /// 成员 tab 已拉到的 user id（`getChatMembers` 后逐个 `getUser` 回来重建行）。
    pub member_ids: Vec<i64>,
    /// /// 备注（`userFullInfo.note`，资料页单独一行显示）。
    pub note: Option<String>,
    pub member_count: Option<i32>,
    /// 是否已加入（频道/群组操作按钮文案用）。
    pub joined: bool,
    /// 会话是否静音（通知按钮文案用）。
    pub muted: bool,
    /// `chat.can_be_reported`：举报入口的数据层依据（见 [ProfileData::can_report]）。
    pub can_be_reported: bool,
    /// 当前用户在群 / 频道里的成员身份 + 改信息权限位。
    ///
    /// 唯一判定入口是 [`ProfileData::can_edit_chat_info`]：所有「编辑群信息 /
    /// 管理群组」类入口（hero 磁贴、顶栏更多、信息卡按钮、直达路由）都必须先问它，
    /// 不允许页面自己按 `kind == Group` 这类近似条件渲染。
    pub chat_rights: ProfileChatRights,
    pub tabs: Vec<ProfileTab>,
    pub stories: Vec<StoryTile>,
    pub archived_stories: Vec<StoryTile>,
    pub gifts: Vec<GiftTile>,
    /// `getReceivedGifts` 已回包（空列表也算加载完成）。
    pub gifts_loaded: bool,
    /// `getReceivedGifts` 正在飞（UI 显示加载文案）。
    pub gifts_loading: bool,
    /// 礼物收藏夹（`getGiftCollections`）。
    pub gift_collections: Vec<GiftCollectionInfo>,
    /// 当前选中的收藏夹 id（0 = 全部礼物）。
    pub gift_collection_id: i32,
    pub media: Vec<MediaTile>,
    pub files: Vec<FileRow>,
    pub links: Vec<LinkRow>,
    pub music: Vec<MusicRow>,
    pub voice: Vec<VoiceRow>,
    pub common_groups: Vec<GroupRow>,
    pub members: Vec<MemberRow>,
    /// 共同群组总数（`getUserFullInfo.group_in_common_count` / `Chats.total_count`）：
    /// 列表只拉前几行，标签计数用这个全量数字。
    pub common_group_count: i32,
    /// `getGroupsInCommon` 返回的 chat id（服务端顺序）。
    ///
    /// TDLib 1.8.70 的响应只有 id（`Chats.chat_ids`），标题 / 头像要从 chats 缓存补；
    /// 缺快照的 id 先排 `getChat`，回来后再按这份顺序重建行。
    pub common_group_ids: Vec<i64>,
    /// 共同群组首页请求在飞：标签内容区画加载行，回包 / 失败 / 超时都要收敛。
    pub common_groups_loading: bool,
    /// 服务端标签计数（`searchChatMessages.total_count`）：比列表长度更准，
    /// 标签角标优先用它，列表只是「已经拉到的前 N 条」。
    pub tab_counts: std::collections::HashMap<ProfileTabKey, i32>,
    /// 共享媒体计数还有几路没回（每次打开资料页 6 路并发）。
    /// 标签栏为空时 UI 用它决定是否画加载行；每回一路（成功或失败）减一。
    pub counts_waiting: u8,
    /// 共享媒体每个标签的第一页是否已经请求过，值是下一页的 `from_message_id`
    /// （`foundChatMessages.next_from_message_id`，0 表示没有更多）。
    ///
    /// 有键 = 第一页请求过：即使服务端返回空也不重复发请求；值 > 0 时
    /// 「加载更多」按它翻页，所以不会「拉一次 30 条就永久锁死」。
    pub media_cursor: std::collections::HashMap<ProfileTabKey, i64>,
    /// 共享媒体正在请求的分页：标签 → `from_message_id`（0 = 首页）。
    ///
    /// 首页 / 续页都只允许一页在飞。UI 每帧都会重入 `request_profile_media`，
    /// 没有这个标记时失败页会被重新入队（回复到达前只能靠队列 15s 去重），
    /// 表现成资料页反复对 TDLib 发同一条请求、「加载中…」永远不收敛。
    /// 回复 / 失败 / 超时都会清掉这个标记。
    pub media_pending: std::collections::HashMap<ProfileTabKey, i64>,
}

impl ProfileData {
    pub fn is_self(&self) -> bool {
        self.kind == ProfileKind::Own
    }

    /// 礼物列表要不要连「隐藏礼物」（is_saved = false）一起拉 / 画隐藏角标。
    ///
    /// TDLib 只对收礼者返回隐藏状态，所以只有自己的资料页成立：
    /// 自己的资料页把 getReceivedGifts 的 exclude_unsaved 关掉，拉回
    /// 「保存到资料页」+「隐藏」两类礼物（礼物 tab 的 ExcludeUnsaved 默认也是 false）
    /// 隐藏的那些在卡片上叠一层压暗 + 隐藏图标（ReceivedGiftCell 的 Hidden 层）。
    pub fn shows_hidden_gifts(&self) -> bool {
        self.is_self()
    }

    /// 频道 / 群组模式：hero 副标题、按钮集合、个人信息行都不同。
    pub fn is_chat_mode(&self) -> bool {
        matches!(self.kind, ProfileKind::Channel | ProfileKind::Group)
    }

    /// 用户模式（且非秘密聊天）：音乐 / 钱包 / 个人频道卡只在这里出现。
    pub fn is_user_mode(&self) -> bool {
        !self.is_chat_mode() && self.kind != ProfileKind::Secret
    }

    /// **唯一**的「这个资料页要不要 `createPrivateChat` 去要普通私聊 chat id」判定。
    ///
    /// 聊天模式（含**秘密聊天**）始终用路由上的 chat id，只有用户模式才懒创建私聊；
    /// 秘密聊天永远按 secret chat 自己的 chat id 导航。
    ///
    /// 秘密聊天页**不能**走这条路：`createPrivateChat` 返回的是与对端用户的**普通私聊**，
    /// 一旦写进 `chat_id`，共享媒体 / 阅后即焚 / 复制 JSON / 动态全部串到普通聊天上。
    /// 任何「要不要 createPrivateChat」的调用点都必须问它，不许自己拼 `kind` 条件。
    pub fn uses_private_chat(&self) -> bool {
        matches!(self.kind, ProfileKind::User | ProfileKind::Bot)
    }

    pub fn is_channel(&self) -> bool {
        self.kind == ProfileKind::Channel
    }

    pub fn is_bot(&self) -> bool {
        self.kind == ProfileKind::Bot
    }

    /// userName / chatTitle：资料页大标题。
    pub fn display_title(&self) -> &str {
        &self.title
    }

    /// 某个标签的计数（没有该标签为 0）。
    pub fn tab_count(&self, key: ProfileTabKey) -> i32 {
        self.tabs
            .iter()
            .find(|t| t.key == key)
            .map(|t| t.count.max(0))
            .unwrap_or(0)
    }

    /// 当前是否有可展示的底部内容（没有标签时整块隐藏）。
    pub fn has_tabs(&self) -> bool {
        !self.tabs.is_empty()
    }

    /// 共享媒体计数是否还有没回来的（标签栏为空时 UI 画加载行）。
    /// 真实 TDLib 下计数是打开资料页后异步回来的，这段空窗不该是一片空白。
    pub fn counts_pending(&self) -> bool {
        self.counts_waiting > 0
    }

    /// **唯一**的「能不能改这个群 / 频道的信息」判定。
    ///
    /// （Chat / BasicGroup / Supergroup 条件完全相同）：
    /// 1. status 必须是 Creator / Administrator / Member / Restricted 之一
    ///    （Unknown / Left / Banned → 拒绝，fail-closed）；
    /// 2. Creator → 允许；Administrator → `rights.can_change_info`；
    ///    Member → `chat.permissions.can_change_info`；
    ///    Restricted → `restricted_permissions.can_change_info`（且仍在群里）；
    /// 3. 服务端限制（`restriction_info`）非空 → 拒绝。
    ///
    /// 会话类型门控：
    /// 必须是群 / 频道、已加入、且不是秘密聊天；私聊 / 机器人 / 收藏夹
    /// 根本没有「群信息」可改，一律拒绝。
    pub fn can_edit_chat_info(&self) -> bool {
        can_edit_chat_info(self.kind, self.joined, self.chat_rights)
    }

    /// 能不能举报这个会话（**唯一**判定入口，资料页 hero 的「举报」磁贴只问它）。
    ///
    /// 依据 TDLib `chat.can_be_reported`（V1：不许用 `kind == Channel` 之类的近似条件）。
    /// 已经在 `can_edit_chat_info` 覆盖的会话（自己是管理员的群 / 频道）不提供举报——
    /// hero 里「编辑」与「举报」是二选一的入口。
    pub fn can_report(&self) -> bool {
        self.can_be_reported && !self.deleted && !self.can_edit_chat_info()
    }

    /// 头像外圈是否画故事环（**唯一**判定入口；资料页 hero 及之后任何头像调用点都必须问它）。
    ///
    /// 只有服务端有
    /// **活跃**动态（`chatActiveStories.stories` 非空 → [Self::story_segments] > 0）才画环；
    /// 清空时走 `Clear()`，整环撤掉，而不是留一圈灰环。
    ///
    /// 不能拿「动态」网格 [Self::stories] 判断：那份来自 `getChatPostedToChatPageStories`，
    /// 发到主页 / 置顶 / 已归档的历史动态都会留着，一条活跃动态都没有的人照样有一堆
    /// 历史动态；必须只看活跃动态。
    pub fn shows_story_ring(&self) -> bool {
        !self.deleted && self.story_segments > 0
    }
}

/// [`ProfileData::can_edit_chat_info`] 的自由函数版本。
///
/// 供「还没装进 ProfileData」的调用点复用同一份判定（例如 app 侧的
/// [`open_group_edit`](crate::app) 第二层防御：它只有会话类型 + 成员身份缓存，
/// 不该另写一套条件）。**任何新入口都必须调这个 / 那个方法，不允许自己拼条件。**
pub fn can_edit_chat_info(kind: ProfileKind, joined: bool, rights: ProfileChatRights) -> bool {
    if !matches!(kind, ProfileKind::Channel | ProfileKind::Group) || kind == ProfileKind::Secret {
        return false;
    }
    if rights.restricted_by_service {
        return false;
    }
    match rights.member_status {
        ProfileMemberStatus::Creator => true,
        ProfileMemberStatus::Administrator => rights.admin_rights_can_change_info,
        ProfileMemberStatus::Member => rights.chat_permissions_can_change_info,
        // 受限成员只有「还在群里」才可能拿到默认权限。
        ProfileMemberStatus::Restricted => joined && rights.restricted_permissions_can_change_info,
        ProfileMemberStatus::Unknown | ProfileMemberStatus::Left | ProfileMemberStatus::Banned => {
            false
        }
    }
}

// ── 构建入口 ────────────────────────────────────────────────

/// 当前登录用户自己的资料页（设置主页资料卡 / 保存的消息进入）。
pub fn for_self(
    user: &(String, String, u8),
    photo: Option<AvatarPhoto>,
    self_id: Option<i64>,
) -> ProfileData {
    let username = user.1.trim().trim_start_matches('@').to_owned();
    let (bio, bio_entities) = self_bio();
    let mut data = ProfileData {
        kind: ProfileKind::Own,
        // 自己的私聊 chat id 就是自己的 user id（TDLib：Saved Messages 的 chat id == 当前用户 id）。
        // 动态（头像故事环 / 动态 / 归档动态）按 chat 取，必须带上它；否则自资料页
        // 永远收不到 story 回包——`App::profile_matches_chat` 按 chat id 对号入座。
        chat_id: self_id.filter(|id| *id > 0),
        supergroup_id: None,
        basic_group_id: None,
        // 自己的资料页不挂社区入口。
        community_id: 0,
        // 真实链路在 getMe 之前不知道 id：用 0 表示未加载，由 UI 画骨架；
        // 示例构建保留固定示例 id。
        id: self_id.unwrap_or(if cfg!(any(feature = "demo", test)) {
            1004
        } else {
            0
        }),
        title: user.0.clone(),
        deleted: false,
        photo,
        username: (!username.is_empty()).then_some(username),
        extra_usernames: vec!["linwan_design".to_owned()],
        bio,
        bio_entities,
        phone: Some("+86 138****2841".to_owned()),
        birthday: Some("2 月 14 日".to_owned()),
        location: Some("杭州 · 中国".to_owned()),
        // 官方 Online（在线 / online）。
        status: crate::i18n::tr("Online", "在线").to_owned(),
        online: true,
        accent: user.2,
        profile_background_emoji: None,
        is_contact: false,
        chat_rights: ProfileChatRights::default(),
        protected_content: false,
        can_be_reported: false,
        blocked: false,
        verified: false,
        scam: false,
        fake: false,
        // 示例数据构建给自资料页演示会员 emoji 星标槽位；真实链路等 updateUser 带 is_premium。
        premium: cfg!(any(feature = "demo", test)),
        emoji_status: None,
        verify_emoji: None,
        verify_title: None,
        role_badge: profile_badges::user_role_badge(self_id),
        rating_level: None,
        is_support: false,
        bot: None,
        member_count: None,
        joined: true,
        muted: false,
        tabs: Vec::new(),
        stories: story_tiles(4, user.2 as usize),
        archived_stories: story_tiles(2, user.2 as usize + 3),
        gifts: gift_tiles(6),
        gifts_loaded: true,
        gifts_loading: false,
        gift_collections: Vec::new(),
        gift_collection_id: 0,
        media: media_tiles(12, user.2),
        files: file_rows(3),
        links: link_rows(2),
        music: music_rows(3),
        voice: voice_rows(1),
        common_groups: Vec::new(),
        members: Vec::new(),
        common_group_count: 0,
        common_group_ids: Vec::new(),
        common_groups_loading: false,
        tab_counts: std::collections::HashMap::new(),
        counts_waiting: 0,
        media_cursor: std::collections::HashMap::new(),
        media_pending: std::collections::HashMap::new(),
        personal_channel: None,
        wallet: None,
        business: None,
        secret_chat_id: None,
        auto_delete_seconds: 0,
        secret_key: None,
        personal_chat_id: None,
        saved_music: None,
        gift_count: 0,
        story_unread: false,
        story_live: false,
        story_segments: 0,
        story_unread_segments: 0,
        member_ids: Vec::new(),
        note: None,
    };
    #[cfg(not(any(feature = "demo", test)))]
    strip_demo_profile(&mut data);
    #[cfg(any(feature = "demo", test))]
    apply_demo_cards(&mut data);
    data.tabs = build_tabs(&data);
    data
}

/// 从会话打开资料页（点会话页头 / 联系人列表进入）。
pub fn for_chat(item: &ChatItem) -> ProfileData {
    // 保存的消息 = 自己的资料页，标题仍用会话名。
    if item.kind == ChatKind::Saved {
        #[cfg(any(feature = "demo", test))]
        let user = super::mock::mock_user();
        #[cfg(not(any(feature = "demo", test)))]
        let user = (String::new(), String::new(), 0);
        let mut data = for_self(&user, item.photo.clone(), item.user_id);
        data.chat_id = Some(item.id);
        data.id = item.id;
        return data;
    }

    let mut data = match item.kind {
        ChatKind::Private => user_profile(item),
        ChatKind::Bot => {
            let mut data = user_profile(item);
            data.kind = ProfileKind::Bot;
            data
        }
        ChatKind::Secret => {
            let mut data = user_profile(item);
            data.kind = ProfileKind::Secret;
            data
        }
        ChatKind::Channel => chat_profile(item, ProfileKind::Channel),
        ChatKind::Group => chat_profile(item, ProfileKind::Group),
        ChatKind::Saved => unreachable!(),
    };
    data.chat_id = Some(item.id);
    // 秘密聊天自己的 chat id / 自动删除时长（`chatTypeSecret.secret_chat_id` /
    // `chat.message_auto_delete_time`）投影进资料页：`getSecretChat` 只认这个 id，
    // 不投影的话加密密钥卡永远停在「暂时无法获取加密密钥」（见 app/profile.rs 的
    // request_profile_details），共享媒体也会因为没有 id 而查不了。
    // 注意 chat_id 是秘密会话自己的 id，不是对端用户的普通私聊 id。
    data.secret_chat_id = item.secret_chat_id.map(i64::from);
    data.auto_delete_seconds = item.message_auto_delete_time;
    // 社区归属的兜底：真实链路由 supergroupFullInfo / userFullInfo 填充（见下面的
    // apply_chat_full / apply_user_full）；示例数据构建没有 full info 回包，就用社区缓存里
    // 的「聊天 → 社区」映射补上。真实模式只要此前拉过社区详情，也能立刻显示入口卡。
    if data.community_id == 0 {
        if let Some(community_id) = super::community::community_for_chat(item.id) {
            data.community_id = community_id;
        }
    }
    data.muted = item.muted;
    data.verified = item.verified;
    data.scam = item.scam;
    data.fake = item.fake;
    data.accent = item.accent;
    data.profile_background_emoji = item.profile_background_emoji;
    data.protected_content = item.has_protected_content;
    #[cfg(any(feature = "demo", test))]
    if data.kind == ProfileKind::Secret {
        // 秘密聊天：自动删除 + 加密密钥卡（密钥字节是示例值，真实值等 getSecretChat）。
        // 真实 chat 对象已经带 secret_chat_id / message_auto_delete_time 时不覆盖：
        // 示例值只是截图兜底（H3），真实投影优先。
        if data.secret_chat_id.is_none() {
            data.secret_chat_id = Some(77);
        }
        if data.auto_delete_seconds == 0 {
            data.auto_delete_seconds = 86_400;
        }
        data.secret_key = Some(
            (0..32u8)
                .map(|i| i.wrapping_mul(37).wrapping_add(11))
                .collect(),
        );
        // 秘密聊天 hero 显示对方姓名（chat.title 只是会话名）。
        data.title = data
            .title
            .strip_prefix("Secret · ")
            .unwrap_or(&data.title)
            .to_owned();
    }
    #[cfg(any(feature = "demo", test))]
    if matches!(data.kind, ProfileKind::Channel | ProfileKind::Group) {
        // 频道 / 群组：机构认证 emoji + 资料页背景（真实数据来自 user/chat 的
        // verification_status / profile_background_custom_emoji_id；示例构建复用
        // init.rs 注册的 demo custom emoji，截图时 hero 走真实渲染调用点）。
        data.verify_emoji = Some(900_006);
        data.profile_background_emoji = Some(900_008);
    }
    #[cfg(not(any(feature = "demo", test)))]
    strip_demo_profile(&mut data);
    // 示例数据构建：bot 区块给出样例简介 / 命令 / 主 Mini App，方便截图验收。
    #[cfg(any(feature = "demo", test))]
    apply_demo_cards(&mut data);
    #[cfg(any(feature = "demo", test))]
    if data.kind == ProfileKind::Bot {
        if let Some(panel) = data.bot.as_mut() {
            panel.short_description =
                "tdeeeg 官方机器人：Mini App、命令菜单与资料区块演示".to_owned();
            panel.description = String::new();
            panel.commands = vec![
                BotCommandRow {
                    command: "start".to_owned(),
                    description: "开始使用".to_owned(),
                },
                BotCommandRow {
                    command: "settings".to_owned(),
                    description: "打开设置".to_owned(),
                },
            ];
            panel.menu_button_text = Some("打开应用".to_owned());
            panel.has_main_web_app = true;
            panel.can_join_groups = true;
        }
    }
    data.tabs = build_tabs(&data);
    data
}

/// 从联系人列表打开资料页。
pub fn for_contact(contact: &ContactItem) -> ProfileData {
    let id = contact.id;
    let mut data = ProfileData {
        kind: ProfileKind::User,
        chat_id: None,
        supergroup_id: None,
        basic_group_id: None,
        community_id: 0,
        id,
        title: contact.name.clone(),
        deleted: false,
        photo: contact.photo.clone(),
        username: contact.username.clone(),
        extra_usernames: if id % 4 == 0 {
            vec![format!(
                "{}_tg",
                contact
                    .username
                    .clone()
                    .unwrap_or_else(|| "user".to_owned())
            )]
        } else {
            Vec::new()
        },
        bio: bio_for(&contact.name, id),
        bio_entities: Vec::new(),
        phone: if id % 3 == 0 {
            Some(format!("+86 139****{:04}", 1000 + id.rem_euclid(9000)))
        } else {
            None
        },
        birthday: if id % 5 == 0 {
            Some("6 月 18 日".to_owned())
        } else {
            None
        },
        location: if id % 4 == 1 {
            Some("上海 · 中国".to_owned())
        } else {
            None
        },
        status: contact.status.clone(),
        online: contact.online,
        accent: contact.accent,
        profile_background_emoji: None,
        is_contact: true,
        // 联系人资料页是私聊：没有群信息可改。
        chat_rights: ProfileChatRights::default(),
        protected_content: false,
        can_be_reported: false,
        blocked: false,
        verified: false,
        scam: false,
        fake: false,
        premium: false,
        emoji_status: None,
        verify_emoji: None,
        verify_title: None,
        role_badge: profile_badges::user_role_badge(Some(id)),
        rating_level: None,
        is_support: false,
        bot: None,
        member_count: None,
        joined: true,
        muted: false,
        tabs: Vec::new(),
        stories: if id % 2 == 0 {
            story_tiles(3, id as usize)
        } else {
            Vec::new()
        },
        archived_stories: Vec::new(),
        gifts: gift_tiles(count(id, 1, 2, 8)),
        gifts_loaded: true,
        gifts_loading: false,
        gift_collections: Vec::new(),
        gift_collection_id: 0,
        media: media_tiles(count(id, 2, 6, 18), contact.accent),
        files: file_rows(count(id, 3, 1, 4) as usize),
        links: link_rows(count(id, 4, 1, 3) as usize),
        music: if id % 3 == 0 {
            music_rows(2)
        } else {
            Vec::new()
        },
        voice: voice_rows(count(id, 5, 0, 2) as usize),
        common_groups: group_rows(count(id, 6, 0, 2) as usize),
        members: Vec::new(),
        common_group_count: 0,
        common_group_ids: Vec::new(),
        common_groups_loading: false,
        tab_counts: std::collections::HashMap::new(),
        counts_waiting: 0,
        media_cursor: std::collections::HashMap::new(),
        media_pending: std::collections::HashMap::new(),
        personal_channel: None,
        wallet: None,
        business: None,
        secret_chat_id: None,
        auto_delete_seconds: 0,
        secret_key: None,
        personal_chat_id: None,
        saved_music: None,
        gift_count: 0,
        story_unread: false,
        story_live: false,
        story_segments: 0,
        story_unread_segments: 0,
        member_ids: Vec::new(),
        note: None,
    };
    #[cfg(not(any(feature = "demo", test)))]
    strip_demo_profile(&mut data);
    data.tabs = build_tabs(&data);
    data
}

/// 默认（真实数据）构建不编造资料字段：TDLib 的 getUserFullInfo / getChatFullInfo
/// 还没接入，先只展示 getMe / getUser / chat 对象里确实拿到的内容。
/// 示例数据构建与单元测试保留固定样例资料。
#[cfg(not(any(feature = "demo", test)))]
fn strip_demo_profile(data: &mut ProfileData) {
    data.extra_usernames.clear();
    data.bio = None;
    data.bio_entities.clear();
    data.phone = None;
    data.birthday = None;
    data.location = None;
    data.member_count = None;
    data.stories.clear();
    data.archived_stories.clear();
    data.gifts.clear();
    data.gifts_loaded = false;
    data.gifts_loading = false;
    data.gift_collections.clear();
    data.gift_collection_id = 0;
    data.media.clear();
    data.files.clear();
    data.links.clear();
    data.music.clear();
    data.voice.clear();
    data.common_groups.clear();
    data.common_group_ids.clear();
    data.common_groups_loading = false;
    data.members.clear();
    data.deleted = false;
    data.personal_channel = None;
    data.wallet = None;
    data.business = None;
    // 秘密聊天 id / 自动删除时长是 chat 对象上的**真实事实**（`for_chat` 已投影），
    // 不是示例数据：真实构建必须保留，否则 `getSecretChat` 永不发出。
    data.secret_key = None;
    data.personal_chat_id = None;
    data.saved_music = None;
    data.gift_count = 0;
    data.story_unread = false;
    data.story_live = false;
    data.member_ids.clear();
    data.note = None;
}

/// 示例数据：用户模式专属卡片（个人频道 / Gram 钱包 / 营业信息）。
/// 真实链路等 `userFullInfo.personal_chat_id / ton_wallet_card / business_info` 接入后填充。
#[cfg(any(feature = "demo", test))]
fn apply_demo_cards(data: &mut ProfileData) {
    // 头像环的开关只看 story_segments（= 服务端活跃动态条数）：示例构建只给真的有
    // 示例动态格的资料铺环，没有动态的（联系人奇偶分支给了空列表）不画。
    if !data.stories.is_empty() {
        data.story_segments = 2;
        data.story_unread_segments = 2;
        data.story_unread = true;
    }
    if data.is_chat_mode() || data.kind == ProfileKind::Secret {
        return;
    }
    let title = data.title.clone();
    // 评级徽章（真实数据来自 userFullInfo.rating.level；示例数据给两档便于看图形）。
    data.rating_level = Some(if data.is_self() { 20 } else { 5 });
    data.personal_channel = Some(PersonalChannelCard {
        title: if data.is_self() {
            format!("{title}的频道")
        } else {
            format!("{title} · 频道")
        },
        subscribers: 1280,
        preview: "桌面端资料页：徽章、卡片与弹层按 web 版还原。".to_owned(),
        time: "14:05".to_owned(),
        photo: None,
        accent: data.accent,
    });
    // 示例钱包卡：带礼物配色 + 两枚贴纸，打开大卡就能看到「配色 + 点阵 + 贴纸层」。
    // 示例数据不下载礼物媒体：贴纸文件未落盘，贴纸层在加载完成前不显示任何占位。
    data.wallet = Some(WalletCard {
        address: "UQBx…7d2f".to_owned(),
        gram: 12.5,
        colors: Some(WalletCardColors {
            center: 0xff9a7b,
            edge: 0xc2410c,
            symbol: 0xffffff,
            text: 0xffffff,
        }),
        symbol: None,
        stickers: vec![
            WalletCardSticker {
                position: AreaPosition {
                    x: 18.0,
                    y: 22.0,
                    width: 22.0,
                    height: 22.0 * 400.0 / 243.0,
                    rotation: -6.0,
                    corner_radius: 0.0,
                },
                sticker: None,
                colors: Some(WalletCardColors {
                    center: 0xffc46b,
                    edge: 0xd97706,
                    symbol: 0xffffff,
                    text: 0x3a1d00,
                }),
            },
            WalletCardSticker {
                position: AreaPosition {
                    x: 70.0,
                    y: 74.0,
                    width: 15.0,
                    height: 15.0 * 400.0 / 243.0,
                    rotation: 9.0,
                    corner_radius: 0.0,
                },
                sticker: None,
                colors: Some(WalletCardColors {
                    center: 0x9be7ff,
                    edge: 0x0d6fb8,
                    symbol: 0xffffff,
                    text: 0xffffff,
                }),
            },
        ],
    });
    data.saved_music = data.music.first().cloned();
    data.story_unread = true;
    // 示例数据：头像环按 4 段画、前 2 段未读（渐变）/ 后 2 段已读（灰），
    // 一次截图就能同时看到两种段落。真实链路由 apply_active_stories 按
    // chatActiveStories.stories 条数与 max_read_story_id 写入。
    data.story_segments = 2;
    data.story_unread_segments = 2;
    // 资料页背景（强调色渐变 + custom emoji 平铺图案）：真实数据来自
    // user/chat.profile_background_custom_emoji_id。示例构建复用 init.rs 里注册的
    // demo custom emoji（900_001..8，仓库内真实 TGS），截图时图案 / 认证 / 会员
    // emoji 都走真实的 `ui::components::emoji::paint_cached` 管线，而不是占位。
    data.profile_background_emoji = Some(900_008);
    if data.is_self() {
        // 自己：会员 emoji 状态槽位（24pt 圆形按钮里 22px 自定义 emoji）。
        data.emoji_status = Some(900_002);
    } else if data.kind == ProfileKind::Channel || data.kind == ProfileKind::Bot {
        // 频道 / 机器人：机构认证 emoji（有值时替代蓝 V）。
        data.verify_emoji = Some(900_006);
    }
    // 「更多」菜单完整形态：联系人资料才有编辑 / 删除联系人；保护内容打开时显示「允许分享」。
    if data.kind == ProfileKind::User {
        data.is_contact = true;
        data.protected_content = true;
    }
    data.gift_count = data.gifts.len() as i32;
    data.note = Some("备注：常联系的设计搭子".to_owned());
    data.business = Some(BusinessInfo {
        address: "杭州 · 西湖区".to_owned(),
        latitude: 30.259_0,
        longitude: 120.130_0,
        hours: vec![
            ("周一".to_owned(), "09:00 – 18:00".to_owned()),
            ("周二".to_owned(), "09:00 – 18:00".to_owned()),
            ("周三".to_owned(), "09:00 – 18:00".to_owned()),
            ("周四".to_owned(), "09:00 – 18:00".to_owned()),
            ("周五".to_owned(), "09:00 – 18:00".to_owned()),
            ("周六".to_owned(), "休息".to_owned()),
            ("周日".to_owned(), "休息".to_owned()),
        ],
        open_text: "营业中".to_owned(),
        is_open: true,
    });
}

/// 群成员占位行：只有示例数据构建 / 单元测试用样例联系人；真实构建等 TDLib 的 getChatFullInfo。
fn member_rows(count: i32) -> Vec<MemberRow> {
    #[cfg(any(feature = "demo", test))]
    {
        mock_contacts()
            .into_iter()
            .take((count as usize).min(9))
            .map(|c| MemberRow {
                name: c.name,
                deleted: c.deleted,
                accent: c.accent,
                status: c.status,
                photo: c.photo,
                user_id: None,
            })
            .collect()
    }
    #[cfg(not(any(feature = "demo", test)))]
    {
        let _ = count;
        Vec::new()
    }
}

fn user_profile(item: &ChatItem) -> ProfileData {
    #[cfg(any(feature = "demo", test))]
    let contact = mock_contacts().into_iter().find(|c| c.name == item.title);
    #[cfg(not(any(feature = "demo", test)))]
    let contact: Option<ContactItem> = None;
    let id = item.user_id.unwrap_or(item.id);
    let accent = item.accent;
    let (username, status, online) = match &contact {
        Some(c) => (c.username.clone(), c.status.clone(), c.online),
        None => (
            None,
            if item.status_text.is_empty() {
                // 语言包有 Online（在线），没有「离线」这条状态文案：走自有文案表。
                crate::i18n::tr_text("离线").to_owned()
            } else {
                item.status_text.clone()
            },
            item.online,
        ),
    };
    ProfileData {
        kind: ProfileKind::User,
        chat_id: Some(id),
        supergroup_id: None,
        basic_group_id: None,
        community_id: 0,
        id,
        title: item.title.clone(),
        deleted: item.deleted,
        photo: item.photo.clone(),
        username,
        extra_usernames: Vec::new(),
        bio: bio_for(&item.title, id),
        bio_entities: Vec::new(),
        phone: if id % 2 == 0 {
            Some(format!("+86 138****{:04}", 2000 + id.rem_euclid(7000)))
        } else {
            None
        },
        birthday: if id % 3 == 0 {
            Some("11 月 2 日".to_owned())
        } else {
            None
        },
        location: if id % 2 == 1 {
            Some("北京 · 中国".to_owned())
        } else {
            None
        },
        status,
        online,
        accent,
        profile_background_emoji: item.profile_background_emoji,
        is_contact: false,
        // 私聊 / 机器人 / 秘密聊天：资料页永远没有「编辑群信息」入口。
        chat_rights: ProfileChatRights::default(),
        protected_content: item.has_protected_content,
        can_be_reported: item.can_be_reported,
        blocked: false,
        verified: item.verified,
        scam: item.scam,
        fake: item.fake,
        premium: false,
        emoji_status: None,
        verify_emoji: item.verification_icon,
        verify_title: None,
        role_badge: profile_badges::user_role_badge(Some(id)),
        rating_level: None,
        is_support: false,
        bot: (item.kind == ChatKind::Bot).then(BotPanel::default),
        member_count: None,
        joined: true,
        muted: item.muted,
        tabs: Vec::new(),
        stories: story_tiles(count(id, 7, 0, 4) as usize, id as usize),
        archived_stories: Vec::new(),
        gifts: gift_tiles(count(id, 8, 0, 7)),
        gifts_loaded: true,
        gifts_loading: false,
        gift_collections: Vec::new(),
        gift_collection_id: 0,
        media: media_tiles(count(id, 9, 5, 15), accent),
        files: file_rows(count(id, 10, 1, 4) as usize),
        links: link_rows(count(id, 11, 1, 3) as usize),
        music: if id % 3 == 0 {
            music_rows(2)
        } else {
            Vec::new()
        },
        voice: voice_rows(count(id, 12, 0, 2) as usize),
        common_groups: group_rows(count(id, 13, 0, 2) as usize),
        members: Vec::new(),
        common_group_count: 0,
        common_group_ids: Vec::new(),
        common_groups_loading: false,
        tab_counts: std::collections::HashMap::new(),
        counts_waiting: 0,
        media_cursor: std::collections::HashMap::new(),
        media_pending: std::collections::HashMap::new(),
        personal_channel: None,
        wallet: None,
        business: None,
        secret_chat_id: None,
        auto_delete_seconds: 0,
        secret_key: None,
        personal_chat_id: None,
        saved_music: None,
        gift_count: 0,
        story_unread: false,
        story_live: false,
        story_segments: 0,
        story_unread_segments: 0,
        member_ids: Vec::new(),
        note: None,
    }
}

fn chat_profile(item: &ChatItem, kind: ProfileKind) -> ProfileData {
    let id = item.id;
    let accent = item.accent;
    let members = count(id, 14, 3, 1200);
    let member_text = match kind {
        ProfileKind::Channel => format!("{} 位订阅者", fmt_count(members)),
        _ => format!("{} 位成员", fmt_count(members)),
    };
    let is_channel = kind == ProfileKind::Channel;
    ProfileData {
        kind,
        chat_id: Some(id),
        supergroup_id: item.supergroup_id,
        basic_group_id: item.basic_group_id,
        // 列表投影里唯一能拿到的权限位：`chat.permissions.can_change_info`。
        // **只对普通群（basicGroup）有意义**：普通群没有 per-admin rights，管理员的
        // can_change_info 只能从 chat.permissions 拿（
        // BasicGroup 重载）；超级群 / 频道走 supergroup.status（Creator / Administrator
        // rights），不能让这里的默认成员权限位盖掉 status 判定，否则「普通成员」分支
        // 会在带 chat.permissions 的超级群上误判为可编辑。
        // 成员身份与管理员 rights 要等 getSupergroup / getBasicGroup 回包，
        // 见 app::profile::sync_profile_chat_rights。
        chat_rights: ProfileChatRights {
            chat_permissions_can_change_info: basic_group_can_change_info(item),
            ..ProfileChatRights::default()
        },
        community_id: 0,
        id,
        title: item.title.clone(),
        deleted: false,
        photo: item.photo.clone(),
        username: if is_channel {
            Some(channel_slug(&item.title, id))
        } else {
            None
        },
        extra_usernames: Vec::new(),
        bio: if is_channel {
            Some(
                "新版客户端 12.1 已发布：话题分组、AI 摘要。桌面端现在支持多账号同时在线。"
                    .to_owned(),
            )
        } else {
            Some("设计组内部群：界面走查 / 组件库 / 桌面端迁移。".to_owned())
        },
        bio_entities: Vec::new(),
        phone: None,
        birthday: None,
        location: None,
        status: member_text,
        online: false,
        accent,
        profile_background_emoji: item.profile_background_emoji,
        is_contact: false,
        protected_content: item.has_protected_content,
        can_be_reported: item.can_be_reported,
        blocked: false,
        verified: item.verified,
        scam: item.scam,
        fake: item.fake,
        premium: false,
        emoji_status: None,
        verify_emoji: item.verification_icon,
        verify_title: None,
        role_badge: profile_badges::chat_role_badge(Some(id)),
        rating_level: None,
        is_support: false,
        bot: None,
        member_count: Some(members),
        joined: true,
        muted: item.muted,
        tabs: Vec::new(),
        stories: if is_channel {
            story_tiles(count(id, 15, 0, 5) as usize, id as usize)
        } else {
            Vec::new()
        },
        archived_stories: Vec::new(),
        gifts: if is_channel {
            gift_tiles(count(id, 16, 0, 6))
        } else {
            Vec::new()
        },
        gifts_loaded: true,
        gifts_loading: false,
        gift_collections: Vec::new(),
        gift_collection_id: 0,
        media: media_tiles(count(id, 17, 8, 20), accent),
        files: file_rows(count(id, 18, 2, 5) as usize),
        links: link_rows(count(id, 19, 1, 3) as usize),
        music: if is_channel {
            music_rows(2)
        } else {
            Vec::new()
        },
        voice: if is_channel {
            voice_rows(count(id, 20, 0, 2) as usize)
        } else {
            Vec::new()
        },
        common_groups: Vec::new(),
        members: if is_channel {
            Vec::new()
        } else {
            member_rows(members)
        },
        common_group_count: 0,
        common_group_ids: Vec::new(),
        common_groups_loading: false,
        tab_counts: std::collections::HashMap::new(),
        counts_waiting: 0,
        media_cursor: std::collections::HashMap::new(),
        media_pending: std::collections::HashMap::new(),
        personal_channel: None,
        wallet: None,
        business: None,
        secret_chat_id: None,
        auto_delete_seconds: 0,
        secret_key: None,
        personal_chat_id: None,
        saved_music: None,
        gift_count: 0,
        story_unread: false,
        story_live: false,
        story_segments: 0,
        story_unread_segments: 0,
        member_ids: Vec::new(),
        note: None,
    }
}

// ── 标签构建（对照 buildProfileTabs）─────────────────────

fn build_tabs(data: &ProfileData) -> Vec<ProfileTab> {
    let mut tabs = Vec::new();
    let gifs = data
        .media
        .iter()
        .filter(|m| m.kind == MediaKind::Gif)
        .count();
    // 标签是否存在：本地列表长度与服务端计数取最大值（频道 / 群组的消息不在本地，
    // 只能靠 searchChatMessages 的 total_count 决定标签出不出现；计数回来后会
    // 调用 rebuild_tabs，所以标签出现条件必须是「服务端计数 > 0 或本地内容非空」）。
    let count_of = |key: ProfileTabKey, local: usize| -> usize {
        local.max(data.tab_counts.get(&key).copied().unwrap_or(0).max(0) as usize)
    };
    let shared = |tabs: &mut Vec<ProfileTab>| {
        // 共享媒体类标签按「有内容才出现」的规则
        push_if(
            tabs,
            ProfileTabKey::Media,
            count_of(ProfileTabKey::Media, data.media.len()),
        );
        push_if(
            tabs,
            ProfileTabKey::Files,
            count_of(ProfileTabKey::Files, data.files.len()),
        );
        push_if(
            tabs,
            ProfileTabKey::Links,
            count_of(ProfileTabKey::Links, data.links.len()),
        );
        push_if(
            tabs,
            ProfileTabKey::Music,
            count_of(ProfileTabKey::Music, data.music.len()),
        );
        push_if(
            tabs,
            ProfileTabKey::Voice,
            count_of(ProfileTabKey::Voice, data.voice.len()),
        );
        push_if(
            tabs,
            ProfileTabKey::Gifs,
            count_of(ProfileTabKey::Gifs, gifs),
        );
    };
    match data.kind {
        ProfileKind::Own => {
            // 自己的资料页只有 动态 / 礼物 / 归档动态，没有共享媒体 tab。
            //
            // 三项固定给出，不要求本地已经拉到内容：标签栏始终有「动态 / 归档动态」，
            // 礼物只在 GiftCount > 0 时出现。
            tabs.push(ProfileTab {
                key: ProfileTabKey::Stories,
                count: data.stories.len() as i32,
            });
            push_if(
                &mut tabs,
                ProfileTabKey::Gifts,
                data.gifts.len().max(data.gift_count.max(0) as usize),
            );
            tabs.push(ProfileTab {
                key: ProfileTabKey::Archived,
                count: data.archived_stories.len() as i32,
            });
        }
        ProfileKind::User | ProfileKind::Bot => {
            push_if(&mut tabs, ProfileTabKey::Stories, data.stories.len());
            push_if(
                &mut tabs,
                ProfileTabKey::Gifts,
                data.gifts.len().max(data.gift_count.max(0) as usize),
            );
            shared(&mut tabs);
            push_if(
                &mut tabs,
                ProfileTabKey::Groups,
                data.common_groups
                    .len()
                    .max(data.common_group_count.max(0) as usize),
            );
        }
        ProfileKind::Channel => {
            push_if(&mut tabs, ProfileTabKey::Stories, data.stories.len());
            push_if(
                &mut tabs,
                ProfileTabKey::Gifts,
                data.gifts.len().max(data.gift_count.max(0) as usize),
            );
            shared(&mut tabs);
        }
        ProfileKind::Group | ProfileKind::Secret => {
            if data.kind == ProfileKind::Group {
                push_if(&mut tabs, ProfileTabKey::Members, data.members.len());
            } else {
                push_if(
                    &mut tabs,
                    ProfileTabKey::Groups,
                    data.common_groups
                        .len()
                        .max(data.common_group_count.max(0) as usize),
                );
            }
            shared(&mut tabs);
        }
    }
    with_counts(tabs, data)
}

fn push_if(tabs: &mut Vec<ProfileTab>, key: ProfileTabKey, count: usize) {
    if count > 0 {
        tabs.push(ProfileTab {
            key,
            count: count as i32,
        });
    }
}

/// 重新计算标签（服务端计数到达后调用；UI 不用自己拼）。
pub fn rebuild_tabs(data: &mut ProfileData) {
    data.tabs = build_tabs(data);
}

/// 服务端计数优先：`searchChatMessages.total_count` 拿到的是全量数字，
/// 本地列表只是「已经拉到的前 N 条」，标签角标用两者最大值。
fn with_counts(mut tabs: Vec<ProfileTab>, data: &ProfileData) -> Vec<ProfileTab> {
    for tab in &mut tabs {
        if let Some(server) = data.tab_counts.get(&tab.key) {
            tab.count = tab.count.max(*server);
        }
    }
    tabs
}

// ── 演示数据小工具 ──────────────────────────────────────────

/// 按 id 生成稳定的「计数」（同一会话每帧结果一致，不同会话有差异）。
fn count(id: i64, salt: i64, lo: i32, hi: i32) -> i32 {
    let span = (hi - lo + 1).max(1) as i64;
    lo + (id.wrapping_mul(37).wrapping_add(salt.wrapping_mul(101))).rem_euclid(span) as i32
}

pub(crate) fn fmt_count(n: i32) -> String {
    if n >= 10_000 {
        format!("{}.{} 万", n / 10_000, (n % 10_000) / 1_000)
    } else if n >= 1_000 {
        format!("{}.{:03}", n / 1_000, n % 1_000)
    } else {
        n.to_string()
    }
}

fn channel_slug(title: &str, id: i64) -> String {
    if title.contains("Telegram") || title.contains("中文") {
        "telegram_cn".to_owned()
    } else {
        format!("channel_{}", id.rem_euclid(10_000))
    }
}

fn bio_for(name: &str, id: i64) -> Option<String> {
    if id % 4 == 3 {
        return None;
    }
    let bios = [
        "白天写代码，晚上看设计稿。",
        "喜欢把复杂的东西做简单。",
        "在路上 · 记录一切好看的光。",
        "咖啡、键盘、以及还没写完的 TODO。",
        "设计系统 / 动效 / 一点点 Rust。",
    ];
    let i = (id.rem_euclid(bios.len() as i64)) as usize;
    Some(format!("{}\n—— {}", bios[i], name))
}

fn story_tiles(n: usize, seed: usize) -> Vec<StoryTile> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let captions = [
        "今天的光线很好，随手记录了一下。",
        "路过的街角，颜色刚好对上了。",
        "把这一周的碎片拼在一起。",
        "晚上试着做了新的排版。",
        "周末去山里走了很久。",
    ];
    (0..n.min(9))
        .map(|i| StoryTile {
            gradient: ((seed + i * 3) % 7) as u8,
            duration: 8 + (i as u32 * 5) % 20,
            story_id: (seed as i32).wrapping_mul(100).wrapping_add(i as i32 + 1),
            kind: if i % 5 == 4 {
                StoryKind::Video
            } else {
                StoryKind::Photo
            },
            photo: None,
            photo_tiers: Vec::new(),
            video: None,
            animation: false,
            caption: captions[(seed + i) % captions.len()].to_owned(),
            date: now - i as i64 * 3_600,
        })
        .collect()
}

fn media_tiles(n: i32, accent: u8) -> Vec<MediaTile> {
    (0..n.max(0).min(20))
        .map(|i| {
            let kind = if i % 7 == 3 {
                MediaKind::Video
            } else if i % 11 == 5 {
                MediaKind::Gif
            } else {
                MediaKind::Photo
            };
            MediaTile {
                kind,
                photo: None,
                gradient: ((accent as i32 + i * 2) % 7) as u8,
                duration: if kind == MediaKind::Photo {
                    0
                } else {
                    (12 + (i * 7) % 90) as u32
                },
                // 示例数据给假 id：只为让右键菜单在 demo 截图里可见（真实链路从消息取）。
                chat_id: Some(4242),
                message_id: Some(9000 + i as i64),
            }
        })
        .collect()
}

/// 示例礼物：普通礼物 + 升级（NFT）礼物混合，用来截图验收卡片 / 渐变背景 / 编号丝带。
fn gift_tiles(n: i32) -> Vec<GiftTile> {
    let titles = [
        "泰迪熊",
        "爱心猫",
        "星夜玫瑰",
        "水晶球",
        "金色王冠",
        "太空火箭",
    ];
    let backdrops = [
        (0x8a_d3_f9u32, 0x51_9d_eau32, 0x1f_4f_8a, 0xff_ffff),
        (0x7d_4e_ffu32, 0x2d_1b_6b, 0xff_d7_00, 0xff_ffff),
        (0x59_c1_7fu32, 0x1f_4f_3a, 0xf0_e6_8c, 0xff_ffff),
    ];
    (0..n.max(0).min(8))
        .map(|i| {
            let upgraded = i % 3 == 0;
            let kind = if upgraded {
                let (center, edge, symbol, text) = backdrops[(i as usize / 3) % backdrops.len()];
                GiftKind::Upgraded(UpgradedGift {
                    id: 5000 + i as i64,
                    title: titles[(i as usize) % titles.len()].to_owned(),
                    name: format!("示例-{}", i),
                    number: 1024 + i,
                    total_upgraded_count: 8000,
                    max_upgraded_count: 10000,
                    is_premium: true,
                    is_crafted: false,
                    model: GiftAttribute {
                        name: "示例型号".to_owned(),
                        sticker: StickerItem::default(),
                        rarity: Some(GiftRarity::PerMille(12)),
                    },
                    symbol: GiftAttribute {
                        name: "示例图案".to_owned(),
                        sticker: StickerItem::default(),
                        rarity: Some(GiftRarity::Rare),
                    },
                    backdrop: GiftBackdrop {
                        name: "示例背景".to_owned(),
                        rarity: Some(GiftRarity::Uncommon),
                        center_color: center,
                        edge_color: edge,
                        symbol_color: symbol,
                        text_color: text,
                    },
                    owner_peer: None,
                    owner_name: String::new(),
                    owner: None,
                    original_sender_peer: None,
                    original_sender: None,
                    original_date: 0,
                    original_text: String::new(),
                    value_currency: "USD".to_owned(),
                    value_amount: 13_200,
                })
            } else {
                GiftKind::Regular(RegularGift {
                    id: 1000 + i as i64,
                    star_count: [15, 25, 50, 75, 100][(i as usize) % 5],
                    sticker: StickerItem::default(),
                })
            };
            GiftTile {
                received_gift_id: format!("demo-gift-{i}"),
                kind,
                is_private: i % 2 == 1,
                is_pinned: upgraded && i == 0,
                // 示例数据里留一个隐藏礼物（i = 2），用来截图验收隐藏角标。
                is_saved: i % 4 != 2,
                date: 1_760_000_000 + i as i64 * 86_400,
                sender_peer: None,
                sender: None,
                text: if i % 2 == 0 {
                    "谢谢你的支持！".to_owned()
                } else {
                    String::new()
                },
                text_entities: Vec::new(),
            }
        })
        .collect()
}

fn file_rows(n: usize) -> Vec<FileRow> {
    let rows = [
        ("产品评审材料.pdf", 2_418_000u64),
        ("界面走查录屏.mp4", 18_204_000),
        ("design-tokens.json", 96_000),
        ("sticker-pack.tgs", 512_000),
        ("roadmap-2027.xlsx", 384_000),
    ];
    rows.iter()
        .take(n.min(rows.len()))
        .enumerate()
        .map(|(i, (name, bytes))| FileRow {
            name: (*name).to_owned(),
            size_bytes: *bytes,
            chat_id: Some(4242),
            message_id: Some(9100 + i as i64),
        })
        .collect()
}

fn link_rows(n: usize) -> Vec<LinkRow> {
    let rows = [
        (
            "Telegram 桌面端更新说明",
            "telegram.org",
            "https://telegram.org/blog",
        ),
        (
            "Figma 社区 · 设计系统",
            "figma.com",
            "https://www.figma.com/community",
        ),
        (
            "Rust 异步编程指南",
            "rust-lang.github.io",
            "https://rust-lang.github.io/async-book/",
        ),
    ];
    rows.iter()
        .take(n.min(rows.len()))
        .enumerate()
        .map(|(i, (title, site, url))| LinkRow {
            title: (*title).to_owned(),
            site: (*site).to_owned(),
            url: (*url).to_owned(),
            chat_id: Some(4242),
            message_id: Some(9200 + i as i64),
        })
        .collect()
}

fn music_rows(n: usize) -> Vec<MusicRow> {
    let rows = [
        ("城市夜航", "林晚", 214u32),
        ("Night Drive", "Aurora", 187),
        ("Moment", "Yuki", 203),
    ];
    rows.iter()
        .take(n.min(rows.len()))
        .enumerate()
        .map(|(i, (title, performer, duration))| MusicRow {
            title: (*title).to_owned(),
            performer: (*performer).to_owned(),
            duration: *duration,
            cover: None,
            // 示例数据没有真实 TDLib 文件 / 消息 id：播放时明确报「缺少可播放文件」，
            // 不伪造 file_id 去请求一个不存在的下载。
            file_id: None,
            // 示例数据没有真实文件：大小未知，播放器不画流式缓存段。
            file_size: 0,
            message_id: Some(9300 + i as i64),
            chat_id: Some(4242),
        })
        .collect()
}

fn voice_rows(n: usize) -> Vec<VoiceRow> {
    let rows = [("语音消息 · 会议摘要", 48u32), ("语音消息", 12)];
    rows.iter()
        .take(n.min(rows.len()))
        .enumerate()
        .map(|(i, (title, duration))| VoiceRow {
            title: (*title).to_owned(),
            duration: *duration,
            chat_id: Some(4242),
            message_id: Some(9400 + i as i64),
        })
        .collect()
}

fn group_rows(n: usize) -> Vec<GroupRow> {
    let rows = [("设计组 · 3 人", 3, 1u8), ("Rust 桌面开发", 128, 4)];
    rows.iter()
        .take(n.min(rows.len()))
        .map(|(title, members, accent)| GroupRow {
            title: (*title).to_owned(),
            members: *members,
            accent: *accent,
            photo: None,
            chat_id: None,
        })
        .collect()
}

/// `formattedText` / 裸字符串字段 → (纯文本, 实体)。
fn formatted_value(value: Option<&Value>) -> (Option<String>, Vec<TextEntity>) {
    match value {
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            (
                (!trimmed.is_empty()).then(|| trimmed.to_owned()),
                Vec::new(),
            )
        }
        Some(object) => {
            let entities = super::message::text_entities_from_json(object.get("entities"));
            let text = object
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if text.trim().is_empty() {
                (None, Vec::new())
            } else {
                (Some(text.to_owned()), entities)
            }
        }
        None => (None, Vec::new()),
    }
}

/// 自己的资料页占位简介。
///
/// 真实链路在 `getUserFullInfo` 回来之前先用它渲染；示例构建 / 单测给一段带
/// 粗体、@用户名、t.me 链接的富文本，用来验收简介实体渲染与点击跳转。
fn self_bio() -> (Option<String>, Vec<TextEntity>) {
    #[cfg(any(feature = "demo", test))]
    {
        let text = "把想法变成界面 · 设计 / 代码 / 桌面端\n@tdeeeg · https://t.me/telegram";
        let mut entities = Vec::new();
        for (kind, at, length) in [
            ("textEntityTypeBold", "把想法变成界面", 7i32),
            ("textEntityTypeMention", "@tdeeeg", 7),
            ("textEntityTypeUrl", "https://t.me/telegram", 21),
        ] {
            let byte = text.find(at).unwrap_or(0);
            let offset = text[..byte].encode_utf16().count() as i32;
            entities.push(TextEntity {
                kind: kind.to_owned(),
                offset,
                length,
                ..Default::default()
            });
        }
        (Some(text.to_owned()), entities)
    }
    #[cfg(not(any(feature = "demo", test)))]
    {
        (
            Some("把想法变成界面 · 设计 / 代码 / 桌面端".to_owned()),
            Vec::new(),
        )
    }
}

// ── 礼物（getReceivedGifts / getGiftCollections）─────────────────────────

/// `getReceivedGifts` 回包 → 资料页礼物列表。
///
/// 拉取范围由请求方决定（App::request_profile_gifts）：别人的资料页只拉「保存到资料页」
/// 的礼物（ensureGifts 固定 exclude_unsaved = true），自己的资料页连
/// 隐藏礼物一起拉（见 ProfileData::shows_hidden_gifts），所以这里不再二次过滤。
pub fn apply_received_gifts(data: &mut ProfileData, update: &Value) {
    let gifts = gifts_from_json(update);
    data.gifts = gifts;
    data.gifts_loaded = true;
    data.gifts_loading = false;
    if let Some(count) = crate::store::models::int_field(update, "total_count") {
        data.gift_count = count.max(0).min(i32::MAX as i64) as i32;
    }
}

/// `getReceivedGifts` 回包 → 礼物列表（单独拿数据时用，便于 App 先解析再补发送者 / 所有者信息）。
pub fn gifts_from_json(update: &Value) -> Vec<GiftTile> {
    update
        .get("gifts")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(gift_tile_from_json).collect())
        .unwrap_or_default()
}

/// 一组礼物的贴纸 file id（整份 + 缩略图）。
pub fn gift_file_ids_of(gifts: &[GiftTile]) -> Vec<i32> {
    let mut ids = Vec::new();
    for gift in gifts {
        match &gift.kind {
            GiftKind::Regular(regular) => push_sticker_file_ids(&mut ids, &regular.sticker),
            GiftKind::Upgraded(upgraded) => {
                push_sticker_file_ids(&mut ids, &upgraded.model.sticker);
                push_sticker_file_ids(&mut ids, &upgraded.symbol.sticker);
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// `getGiftCollections` 回包 → 收藏夹胶囊（礼物 tab 顶部导航）。
pub fn apply_gift_collections(data: &mut ProfileData, update: &Value) {
    data.gift_collections = update
        .get("collections")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    let id = crate::store::models::int_field(item, "id")? as i32;
                    Some(GiftCollectionInfo {
                        id,
                        name: json_string(item, "name"),
                        icon: item.get("icon").map(sticker_item_from_json),
                        gift_count: crate::store::models::int_field(item, "gift_count")
                            .unwrap_or(0)
                            .max(0) as i32,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
}

/// 礼物贴纸需要下载的 TDLib file id（整份 + 缩略图；含模型 / 图案 / 收藏夹图标）。
///
/// App 收到礼物回包后按它排队 `downloadFile`；下载完成由 `updateFile` 写入
/// `store::media_files`，UI 下一帧就能拿到本地路径。
pub fn gift_file_ids(data: &ProfileData) -> Vec<i32> {
    let mut ids = Vec::new();
    for gift in &data.gifts {
        match &gift.kind {
            GiftKind::Regular(regular) => push_sticker_file_ids(&mut ids, &regular.sticker),
            GiftKind::Upgraded(upgraded) => {
                push_sticker_file_ids(&mut ids, &upgraded.model.sticker);
                push_sticker_file_ids(&mut ids, &upgraded.symbol.sticker);
            }
        }
    }
    for collection in &data.gift_collections {
        if let Some(icon) = &collection.icon {
            push_sticker_file_ids(&mut ids, icon);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn push_sticker_file_ids(ids: &mut Vec<i32>, sticker: &StickerItem) {
    if sticker.file_id > 0 {
        ids.push(sticker.file_id);
    }
    if let Some(thumbnail) = &sticker.thumbnail {
        if thumbnail.file_id > 0 {
            ids.push(thumbnail.file_id);
        }
    }
}

fn gift_tile_from_json(value: &Value) -> Option<GiftTile> {
    let sent = value.get("gift")?;
    let kind = match sent.get("@type").and_then(Value::as_str)? {
        "sentGiftRegular" => GiftKind::Regular(regular_gift_from_json(sent.get("gift")?)?),
        "sentGiftUpgraded" => GiftKind::Upgraded(upgraded_gift_from_json(sent.get("gift")?)?),
        _ => return None,
    };
    Some(GiftTile {
        received_gift_id: json_string(value, "received_gift_id"),
        kind,
        is_private: value
            .get("is_private")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        is_pinned: value
            .get("is_pinned")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        is_saved: value
            .get("is_saved")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        date: crate::store::models::int_field(value, "date").unwrap_or(0),
        sender_peer: value.get("sender_id").and_then(GiftPeer::from_json),
        sender: None,
        text: value
            .pointer("/text/text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        text_entities: crate::store::message::text_entities_from_json(
            value.pointer("/text/entities"),
        ),
    })
}

/// 从聊天 `messageGift` 消息内容构造礼物详情弹窗需要的 `GiftTile`。
///
/// `messageGift.gift` 是 `gift` 对象本身（不是 `receivedGift` 的 `gift: sentGift*` 包装）；
/// 详情弹窗只需要普通礼物的 id / 星星数 / 贴纸。发送者由 App 层用 `MessageView.sender`
/// 和用户头像补齐。
pub fn gift_tile_from_message(data: &Value, date: i64) -> Option<GiftTile> {
    let sent = data.get("gift")?;
    let regular = regular_gift_from_json(sent)?;
    let received_gift_id = data
        .get("received_gift_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .or_else(|| {
            data.get("upgraded_received_gift_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
        })
        .unwrap_or_default()
        .to_owned();
    Some(GiftTile {
        received_gift_id,
        kind: GiftKind::Regular(regular),
        is_private: data
            .get("is_private")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        is_pinned: false,
        is_saved: data
            .get("is_saved")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        date,
        sender_peer: data.get("sender_id").and_then(GiftPeer::from_json),
        sender: None,
        text: data
            .pointer("/text/text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        text_entities: crate::store::message::text_entities_from_json(
            data.pointer("/text/entities"),
        ),
    })
}

fn regular_gift_from_json(value: &Value) -> Option<RegularGift> {
    Some(RegularGift {
        id: crate::store::models::int_field(value, "id").unwrap_or(0),
        star_count: crate::store::models::int_field(value, "star_count").unwrap_or(0),
        sticker: sticker_item_from_json(value.get("sticker")?),
    })
}

fn upgraded_gift_from_json(value: &Value) -> Option<UpgradedGift> {
    let original = value.get("original_details");
    Some(UpgradedGift {
        id: crate::store::models::int_field(value, "id").unwrap_or(0),
        title: json_string(value, "title"),
        name: json_string(value, "name"),
        number: crate::store::models::int_field(value, "number").unwrap_or(0) as i32,
        total_upgraded_count: crate::store::models::int_field(value, "total_upgraded_count")
            .unwrap_or(0) as i32,
        max_upgraded_count: crate::store::models::int_field(value, "max_upgraded_count")
            .unwrap_or(0) as i32,
        is_premium: value
            .get("is_premium")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        is_crafted: value
            .get("is_crafted")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        model: gift_attribute_from_json(value.get("model")?)?,
        symbol: gift_attribute_from_json(value.get("symbol")?)?,
        backdrop: gift_backdrop_from_json(value.get("backdrop")?)?,
        owner_peer: value.get("owner_id").and_then(GiftPeer::from_json),
        owner_name: json_string(value, "owner_name"),
        owner: None,
        original_sender_peer: original
            .and_then(|details| details.get("sender_id"))
            .and_then(GiftPeer::from_json),
        original_sender: None,
        original_date: original
            .and_then(|details| crate::store::models::int_field(details, "date"))
            .unwrap_or(0),
        original_text: original
            .and_then(|details| details.pointer("/text/text"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        value_currency: json_string(value, "value_currency"),
        value_amount: crate::store::models::int_field(value, "value_amount").unwrap_or(0),
    })
}

fn gift_attribute_from_json(value: &Value) -> Option<GiftAttribute> {
    Some(GiftAttribute {
        name: json_string(value, "name"),
        sticker: sticker_item_from_json(value.get("sticker")?),
        rarity: GiftRarity::from_json(value.get("rarity")),
    })
}

fn gift_backdrop_from_json(value: &Value) -> Option<GiftBackdrop> {
    let colors = value.get("colors");
    Some(GiftBackdrop {
        name: json_string(value, "name"),
        rarity: GiftRarity::from_json(value.get("rarity")),
        center_color: colors.map(|c| color_field(c, "center_color")).unwrap_or(0),
        edge_color: colors.map(|c| color_field(c, "edge_color")).unwrap_or(0),
        symbol_color: colors.map(|c| color_field(c, "symbol_color")).unwrap_or(0),
        text_color: colors.map(|c| color_field(c, "text_color")).unwrap_or(0),
    })
}

fn color_field(value: &Value, key: &str) -> u32 {
    crate::store::models::int_field(value, key).unwrap_or(0) as i64 as u32 & 0x00ff_ffff
}

// ── Gram 钱包卡（tonWalletCard）──────────────────────────────────────────

/// `userFullInfo.ton_wallet_card` → 资料页钱包卡。
///
/// 数据对照 `assets/td_api.tl`：
/// `tonWalletCard address:string gram_amount:int64 stickers:vector<tonWalletCardSticker>
/// background_nft_address:string`。
/// `background_nft_address` 指向 stickers 里某一枚的 NFT：它的礼物 backdrop 决定卡面配色，
/// 它的礼物 symbol 决定卡面点阵。
/// 没有该地址（或地址对应的贴纸不是礼物）时颜色为 None = 默认蓝卡。
fn wallet_card_from_json(card: &Value) -> Option<WalletCard> {
    let address = card
        .get("address")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let gram_amount = crate::store::models::int_field(card, "gram_amount").unwrap_or(0);
    // 余额门槛：资料页低于 0.01 GRAM 不挂钱包卡。
    if address.is_empty() || gram_amount < 10_000_000 {
        return None;
    }

    let background = card
        .get("background_nft_address")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();

    let stickers: Vec<WalletCardSticker> = card
        .get("stickers")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(wallet_card_sticker_from_json)
                .collect()
        })
        .unwrap_or_default();

    // 背景礼物只看 `background_nft_address` 精确命中的那枚贴纸；地址为空 = 蓝卡。
    let (colors, symbol) = card
        .get("stickers")
        .and_then(Value::as_array)
        .filter(|_| !background.is_empty())
        .and_then(|list| {
            list.iter().find(|item| {
                item.pointer("/nft/address")
                    .and_then(Value::as_str)
                    .map(|address| address.trim() == background)
                    .unwrap_or(false)
            })
        })
        .and_then(|item| item.get("nft"))
        .map(wallet_card_background_of)
        .unwrap_or((None, None));

    Some(WalletCard {
        address,
        gram: gram_amount as f64 / 1_000_000_000.0,
        colors,
        symbol,
        stickers,
    })
}

/// 背景 NFT 的礼物 →（卡面四色, symbol 贴纸）。
///
/// 只取「真的能画出来」的：`nft.gift.backdrop.colors` 缺任一分量就当没有配色；
/// symbol 贴纸必须带可下载 / 已落盘的文件，否则点阵层没有图可铺。
fn wallet_card_background_of(nft: &Value) -> (Option<WalletCardColors>, Option<StickerItem>) {
    let Some(gift) = nft.get("gift").filter(|gift| !gift.is_null()) else {
        return (None, None);
    };
    let colors = gift
        .pointer("/backdrop/colors")
        .filter(|colors| !colors.is_null())
        .map(|colors| WalletCardColors {
            center: color_field(colors, "center_color"),
            edge: color_field(colors, "edge_color"),
            symbol: color_field(colors, "symbol_color"),
            text: color_field(colors, "text_color"),
        })
        // 四色全 0 是「没有 backdrop」的哨兵，画出来是一张纯黑卡。
        .filter(|colors| colors.center != 0 || colors.edge != 0);
    let symbol = gift
        .pointer("/symbol/sticker")
        .filter(|sticker| !sticker.is_null())
        .map(sticker_item_from_json)
        .filter(|sticker| sticker.file_id > 0 || sticker.local_path.is_some());
    (colors, symbol)
}

fn wallet_card_sticker_from_json(value: &Value) -> Option<WalletCardSticker> {
    let position = AreaPosition::from_json(value.get("position")?)?;
    let nft = value.get("nft").filter(|nft| !nft.is_null());
    // TDLib 约定：nft.gift 非空时直接画礼物模型贴纸，不必再下载 NFT 媒体。
    let sticker = nft
        .and_then(|nft| {
            nft.pointer("/gift/model/sticker")
                .filter(|sticker| !sticker.is_null())
                .or_else(|| nft.get("sticker").filter(|sticker| !sticker.is_null()))
        })
        .map(sticker_item_from_json)
        .filter(|sticker| sticker.file_id > 0 || sticker.local_path.is_some());
    // 礼物 backdrop 的四色：随 TDLib 数据保留（绘制层已不画占位磁贴）。
    let colors = nft.and_then(|nft| wallet_card_background_of(nft).0);
    Some(WalletCardSticker {
        position,
        sticker,
        colors,
    })
}

fn json_string(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// 当前 Unix 秒（资料页状态文案「最近在线 N 分钟前」用）。
fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ── 真实资料（getUserFullInfo / getChatFullInfo / getProfilePhotos）─────

/// 把 `getUserFullInfo` 的返回值并进资料页（只覆盖 TDLib 确实给到的字段）。
///
/// 字段对照 TDLib 1.8：`bio` 简介、`birthdate` 生日（`year` 可能缺）、
/// `phone_number` 手机号、`common_chat_count` 共同群组数（只用于标签计数）。
pub fn apply_user_full(data: &mut ProfileData, full: &Value) {
    apply_user_full_legacy(data, full);
}

/// JSON 兼容路径（typed API 未覆盖的变体）。
fn apply_user_full_legacy(data: &mut ProfileData, full: &Value) {
    // `bio` 在新版 TDLib 是 `formattedText` 对象（`{"text": "...", "entities": [...]}`），
    // 兼容字符串与对象两种形状；实体一并存进模型，资料页按富文本渲染。
    if full.get("bio").is_some() {
        let (bio, bio_entities) = formatted_value(full.get("bio"));
        data.bio = bio;
        data.bio_entities = bio_entities;
    }
    if let Some(birth) = full.get("birthdate") {
        let day = birth.get("day").and_then(Value::as_i64).unwrap_or(0);
        let month = birth.get("month").and_then(Value::as_i64).unwrap_or(0);
        if day > 0 && month > 0 {
            let year = birth.get("year").and_then(Value::as_i64).unwrap_or(0);
            data.birthday = Some(if year > 0 {
                format!("{year} 年 {month} 月 {day} 日")
            } else {
                format!("{month} 月 {day} 日")
            });
        }
    }
    if let Some(phone) = full
        .get("phone_number")
        .and_then(Value::as_str)
        .filter(|phone| !phone.trim().is_empty())
    {
        data.phone = Some(phone.trim().to_owned());
    }
    // 共同群组数：优先 `group_in_common_count`，兼容 `common_chat_count`。
    let common = crate::store::models::int_field(full, "common_chat_count")
        .or_else(|| crate::store::models::int_field(full, "group_in_common_count"));
    if let Some(count) = common {
        if count > 0 {
            data.common_group_count = count as i32;
        }
    }
    // 机器人所属社区（`userFullInfo.community_id`，非 bot 恒为 0）。
    if let Some(community_id) = crate::store::models::int_field(full, "community_id") {
        data.community_id = community_id.max(0);
    }
    // 头像：`userFullInfo.photo` 是 chatPhoto（small_file/big_file）
    if let Some(photo) = full
        .get("photo")
        .filter(|photo| !photo.is_null())
        .and_then(|photo| AvatarPhoto::from_profile_photo(photo, 192))
    {
        merge_profile_photo(&mut data.photo, photo);
    }
    // 用户评级（`userFullInfo.rating.level`）：状态行左侧的评级徽章，负数也是合法等级。
    data.rating_level = crate::store::models::int_at(full, "/rating/level")
        .map(|level| level.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
    // 机构认证说明（第三方机构给 bot / 频道写的自定义认证描述）。
    if let Some(title) = formatted_text(full.get("bot_verification"), "custom_description") {
        data.verify_title = Some(title);
    }
    // 机器人资料区块：简介 / 命令 / 主 Mini App 按钮文案。
    if let Some(info) = full.get("bot_info").filter(|info| !info.is_null()) {
        apply_bot_info(data, info);
    }
    // 个人频道（personal_chat_id）：先记 id，聊天详情由 App 发 getChat 后填卡片。
    //
    // 频道 / 超级群的 chat id 是负数（`-100…`），不能按 `> 0` 过滤：那是「未设置」的
    // 全丢掉，资料页因此永远不显示「个人频道」卡片（背景见
    // docs/changes/2026-12-06-个人频道已设置却显示未设置.md）。
    data.personal_chat_id =
        crate::store::models::int_field(full, "personal_chat_id").filter(|id| *id != 0);
    // Gram 钱包卡：余额 ≥ 0.01 GRAM 才显示（款门槛）。
    if let Some(card) = full.get("ton_wallet_card").filter(|card| !card.is_null()) {
        if let Some(wallet) = wallet_card_from_json(card) {
            data.wallet = Some(wallet);
        }
    }
    // 营业信息：位置 + 营业时段 + 当前营业状态（TDLib 给 next_open_in / next_close_in）。
    if let Some(info) = full.get("business_info").filter(|info| !info.is_null()) {
        data.business = parse_business_info(info);
    }
    // 保存的音乐卡：userFullInfo.first_profile_audio（与共享音乐 tab 不是一回事）。
    if let Some(audio) = full
        .get("first_profile_audio")
        .filter(|audio| !audio.is_null())
    {
        data.saved_music = parse_audio_row(audio);
    }
    // 礼物总数：礼物 tab 的出现条件与计数。
    if let Some(count) = crate::store::models::int_field(full, "gift_count") {
        data.gift_count = count.max(0).min(i32::MAX as i64) as i32;
    }
    // 备注（资料页也显示的「备注」行）。
    data.note = formatted_text(Some(full), "note");
    // 拉黑状态：null / 缺省 = 未屏蔽。
    data.blocked = full
        .get("block_list")
        .map(|list| !list.is_null())
        .unwrap_or(false);
    data.tabs = build_tabs(data);
}

/// 资料页音乐（`first_profile_audio` 卡片 / `getUserProfileAudios` 列表）→ 音乐行。
pub(crate) fn parse_audio_row(audio: &Value) -> Option<MusicRow> {
    let title = audio
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let file_name = audio
        .get("file_name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let performer = audio
        .get("performer")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let duration = crate::store::models::int_field(audio, "duration")
        .unwrap_or(0)
        .max(0) as u32;
    // 音频文件的 file_id（`audio.audio.id`）：资料页播放时据此向 TDLib 请求下载。
    let file_id = audio
        .get("audio")
        .and_then(|file| file.get("id"))
        .and_then(Value::as_i64)
        .filter(|id| *id > 0 && *id <= i32::MAX as i64)
        .map(|id| id as i32);
    // 音频文件字节数：边下边播按它算缓冲进度条；缺失时为 0（不画缓存段）。
    // 文件大小优先取已确认的 size，未确认时退到 expected_size；两者都没有就留 0（不边走下边播）。
    let file_size = audio
        .pointer("/audio/size")
        .and_then(Value::as_i64)
        .filter(|size| *size > 0)
        .or_else(|| {
            audio
                .pointer("/audio/expected_size")
                .and_then(Value::as_i64)
        })
        .unwrap_or(0)
        .max(0);
    let title = if title.is_empty() { file_name } else { title };
    if title.is_empty() {
        return None;
    }
    // 专辑封面：优先 `album_cover_thumbnail.file`，低清底图取 `album_cover_minithumbnail.data`。
    let cover = audio
        .get("album_cover_thumbnail")
        .filter(|thumb| !thumb.is_null())
        .and_then(|thumb| {
            let mini = audio
                .pointer("/album_cover_minithumbnail/data")
                .and_then(Value::as_str);
            AvatarPhoto::from_file(thumb.get("file").unwrap_or(thumb), mini)
        })
        .or_else(|| {
            audio
                .pointer("/album_cover_minithumbnail/data")
                .and_then(Value::as_str)
                .and_then(crate::store::models::decode_base64)
                .filter(|bytes| !bytes.is_empty())
                .map(|mini| AvatarPhoto {
                    mini: Some(mini),
                    ..Default::default()
                })
        });
    Some(MusicRow {
        title,
        performer,
        duration,
        cover,
        file_id,
        file_size,
        message_id: None,
        chat_id: None,
    })
}

/// `business_info` → 位置 + 营业时段 + 当前状态。
///
/// TDLib 的 `opening_hours` 是「周一 00:00 起算的分钟区间」，可能跨天；
/// 这里按天归并成「周一 09:00 – 18:00」这样的行；当前是否营业直接看 `next_close_in`。
fn parse_business_info(info: &Value) -> Option<BusinessInfo> {
    let location = info.get("location");
    let address = location
        .and_then(|location| location.get("address"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let latitude = location
        .and_then(|location| location.pointer("/location/latitude"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let longitude = location
        .and_then(|location| location.pointer("/location/longitude"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let mut hours = Vec::new();
    if let Some(intervals) = info
        .pointer("/opening_hours/opening_hours")
        .and_then(Value::as_array)
    {
        let mut per_day: Vec<Vec<String>> = vec![Vec::new(); 7];
        for interval in intervals {
            let start = crate::store::models::int_field(interval, "start_minute")
                .unwrap_or(0)
                .max(0);
            let end = crate::store::models::int_field(interval, "end_minute")
                .unwrap_or(0)
                .max(0);
            if start == 0 && end == 0 {
                continue;
            }
            let day = ((start / 1440) as usize).min(6);
            let end_minutes = if end % 1440 == 0 { 1440 } else { end % 1440 };
            per_day[day].push(format!(
                "{} – {}",
                format_hm(start % 1440),
                format_hm(end_minutes)
            ));
        }
        const DAYS: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
        for (index, day) in DAYS.iter().enumerate() {
            let text = if per_day[index].is_empty() {
                // 休息日文案（BusinessHoursDayClosed = 休息 / Closed）。
                crate::i18n::tr("BusinessHoursDayClosed", "休息").to_owned()
            } else {
                per_day[index].join("，")
            };
            // 语言包没有星期名的独立条目：先交 tr_text（/ 自有文案表），落空再保留中文。
            hours.push((crate::i18n::tr_text(day).to_owned(), text));
        }
    }
    let is_open = crate::store::models::int_field(info, "next_close_in").unwrap_or(0) > 0;
    let next_open = crate::store::models::int_field(info, "next_open_in").unwrap_or(0);
    let open_text = if is_open {
        crate::i18n::tr("BusinessHoursProfileNowOpen", "营业中").to_owned()
    } else if next_open > 0 {
        let minutes = (next_open + 59) / 60;
        // 模板串先取译文再填参数（模板原文 → 语言包 key → replace）。
        if minutes >= 60 {
            crate::i18n::tr("BusinessHoursProfileOpensInHours", "{0} 小时后营业")
                .replacen("{0}", &(minutes / 60).to_string(), 1)
                .replacen("{1}", &(minutes % 60).to_string(), 1)
        } else {
            crate::i18n::tr("BusinessHoursProfileOpensInMinutes", "{0} 分钟后营业").replacen(
                "{0}",
                &minutes.to_string(),
                1,
            )
        }
    } else {
        crate::i18n::tr("BusinessHoursProfileNowClosed", "已关闭").to_owned()
    };
    if address.is_empty() && hours.is_empty() {
        return None;
    }
    Some(BusinessInfo {
        address,
        latitude,
        longitude,
        hours,
        open_text,
        is_open,
    })
}

fn format_hm(minutes: i64) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// 把 `getChatFullInfo` 的返回值并进资料页（频道 / 群组）。
///
/// 字段对照 TDLib 1.8：`description` 简介、`member_count` 成员数、
/// `location.address` 位置、`photo` 头像。
pub fn apply_chat_full(data: &mut ProfileData, full: &Value) {
    apply_chat_full_legacy(data, full);
}

/// JSON 兼容路径（typed API 未覆盖的变体）。
fn apply_chat_full_legacy(data: &mut ProfileData, full: &Value) {
    // 聊天描述在 TDLib 里是纯字符串（没有 entities）；仍按 formattedText 兼容解析，
    // 未来服务端给实体时无需改模型。纯文本 URL 由资料页的兜底扫描变成可点链接。
    if full.get("description").is_some() {
        let (bio, bio_entities) = formatted_value(full.get("description"));
        data.bio = bio;
        data.bio_entities = bio_entities;
    }
    if let Some(count) = full.get("member_count").and_then(Value::as_i64) {
        if count >= 0 {
            data.member_count = Some(count as i32);
            data.status = if data.kind == ProfileKind::Channel {
                format!("{} 位订阅者", fmt_count(count as i32))
            } else {
                format!("{} 位成员", fmt_count(count as i32))
            };
        }
    }
    // 普通群（basicGroupFullInfo）没有 member_count：成员数组长度就是可见成员数。
    if data.member_count.is_none() {
        if let Some(members) = full.get("members").and_then(Value::as_array) {
            let count = members.len() as i32;
            data.member_count = Some(count);
            data.status = if data.kind == ProfileKind::Channel {
                format!("{} 位订阅者", fmt_count(count))
            } else {
                format!("{} 位成员", fmt_count(count))
            };
        }
    }
    // 所属社区（`supergroupFullInfo.community_id`）：资料页内容末尾的社区入口卡片。
    // 频道 / 群组都可能是社区成员；0 表示不在任何社区里（入口卡不显示）。
    if let Some(community_id) = crate::store::models::int_field(full, "community_id") {
        data.community_id = community_id.max(0);
    }
    if let Some(address) = full
        .pointer("/location/address")
        .and_then(Value::as_str)
        .filter(|address| !address.trim().is_empty())
    {
        data.location = Some(address.trim().to_owned());
    }
    if let Some(photo) = full
        .get("photo")
        .filter(|photo| !photo.is_null())
        .and_then(|photo| AvatarPhoto::from_profile_photo(photo, 192))
    {
        merge_profile_photo(&mut data.photo, photo);
    }
    // 机构认证说明：`supergroupFullInfo.bot_verification.custom_description.text`，
    // 是名称左侧自定义认证 emoji 的悬浮提示。
    if let Some(title) = formatted_text(full.get("bot_verification"), "custom_description") {
        data.verify_title = Some(title);
    }
    // 礼物总数（supergroupFullInfo.gift_count）。
    if let Some(count) = crate::store::models::int_field(full, "gift_count") {
        data.gift_count = count.max(0).min(i32::MAX as i64) as i32;
    }
    data.tabs = build_tabs(data);
}

/// `getSupergroup` / `updateSupergroup` 的 supergroup 对象并进资料页。
///
/// 频道 / 群组的认证标识（`verification_status`）在 TDLib 1.8.70 里挂在
/// `supergroup` 上，chat 对象没有这些字段，所以资料页要单独拉一次 `getSupergroup`。
pub fn apply_supergroup(data: &mut ProfileData, supergroup: &Value) {
    apply_supergroup_legacy(data, supergroup);
}

/// JSON 兼容路径（typed API 未覆盖的变体）。
fn apply_supergroup_legacy(data: &mut ProfileData, supergroup: &Value) {
    if let Some(status) = VerificationStatus::from_json(supergroup.get("verification_status")) {
        data.verified = status.is_verified;
        data.scam = status.is_scam;
        data.fake = status.is_fake;
        data.verify_emoji = status.custom_icon_emoji_id;
    }
    if let Some(count) = supergroup.get("member_count").and_then(Value::as_i64) {
        if count >= 0 {
            data.member_count = Some(count as i32);
            data.status = if data.kind == ProfileKind::Channel {
                format!("{} 位订阅者", fmt_count(count as i32))
            } else {
                format!("{} 位成员", fmt_count(count as i32))
            };
        }
    }
    if let Some(username) = supergroup
        .pointer("/usernames/active_usernames/0")
        .and_then(Value::as_str)
        .filter(|username| !username.is_empty())
    {
        data.username = Some(username.to_owned());
    }
    // 成员身份 + 改信息权限位：supergroup 对象自带完整 status
    // （creator / administrator{rights} / member / restricted{permissions} / left / banned），
    // 判定统一走 ProfileData::can_edit_chat_info。
    apply_member_status(data, supergroup.get("status"));
    data.chat_rights.restricted_by_service = supergroup
        .get("restriction_info")
        .filter(|value| !value.is_null())
        .is_some();
    data.tabs = build_tabs(data);
}

/// `chat` 对象 / member status JSON → 权限位的公共解析。
///
/// 三份来源写同一组字段（谁最后到谁生效，都是服务端权威值）：
/// - `supergroup.status`（[apply_supergroup]）／`basicGroup.status`（[apply_basic_group]）；
/// - `chat.permissions`（普通成员的默认权限，[apply_chat_permissions]）。
pub fn apply_member_status(data: &mut ProfileData, status: Option<&Value>) {
    let Some(status) = status else {
        return;
    };
    let Some(kind) = ProfileMemberStatus::from_json(Some(status)) else {
        return;
    };
    data.chat_rights.member_status = kind;
    match kind {
        ProfileMemberStatus::Creator => {
            // 创建者不受 rights 限制。
            data.chat_rights.admin_rights_can_change_info = true;
        }
        ProfileMemberStatus::Administrator => {
            if let Some(rights) = status.get("rights") {
                if let Some(can) = rights.get("can_change_info").and_then(Value::as_bool) {
                    data.chat_rights.admin_rights_can_change_info = can;
                }
            }
        }
        ProfileMemberStatus::Restricted => {
            if let Some(is_member) = status.get("is_member").and_then(Value::as_bool) {
                data.joined = is_member;
            }
            if let Some(permissions) = status.get("permissions") {
                if let Some(can) = permissions.get("can_change_info").and_then(Value::as_bool) {
                    data.chat_rights.restricted_permissions_can_change_info = can;
                }
            }
        }
        ProfileMemberStatus::Member | ProfileMemberStatus::Left | ProfileMemberStatus::Banned => {}
        ProfileMemberStatus::Unknown => {}
    }
}

/// `chat.permissions`（普通成员默认权限）→ 改信息权限位。
///
/// TDLib `chatPermissions.can_change_info`：普通群 / 超级群里「默认成员可改资料」，
pub fn apply_chat_permissions(data: &mut ProfileData, permissions: &Value) {
    if let Some(can) = permissions.get("can_change_info").and_then(Value::as_bool) {
        data.chat_rights.chat_permissions_can_change_info = can;
    }
}

/// `formattedText` 字段的纯文本（对象 `{"text": "..."}` 或裸字符串）。
fn formatted_text(parent: Option<&Value>, key: &str) -> Option<String> {
    let value = parent?.get(key)?;
    let text = value
        .as_str()
        .or_else(|| value.get("text").and_then(Value::as_str))?
        .trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// `botInfo` → 资料页 bot 区块。
///
/// `userFullInfo.bot_info` 非空本身就是机器人（只有 `userTypeBot` 的 full info 才有）：
/// TDLib 里 bot 的会话类型仍然是 `chatTypePrivate`，`ChatKind` 推断不到 Bot，
/// 从会话打开资料页时只能先给 `ProfileKind::User`。这里顺手把资料页种类纠正成
/// Bot，否则资料页会画出「打开 Mini App」按钮（bot 区块已建）却点开报
/// 「只有机器人资料页有 Mini App 入口」。
fn apply_bot_info(data: &mut ProfileData, info: &Value) {
    if data.kind == ProfileKind::User {
        data.kind = ProfileKind::Bot;
    }
    let panel = data.bot.get_or_insert_with(BotPanel::default);
    let text = |key: &str| {
        info.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    if let Some(short) = text("short_description") {
        panel.short_description = short;
    }
    if let Some(description) = text("description") {
        panel.description = description;
    }
    if let Some(button_text) = info
        .pointer("/menu_button/text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        panel.menu_button_text = Some(button_text.to_owned());
    }
    if let Some(commands) = info.get("commands").and_then(Value::as_array) {
        panel.commands = commands
            .iter()
            .filter_map(|command| {
                let command_name = command.get("command")?.as_str()?.trim();
                if command_name.is_empty() {
                    return None;
                }
                Some(BotCommandRow {
                    command: command_name.to_owned(),
                    description: command
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .trim()
                        .to_owned(),
                })
            })
            .collect();
    }
}

/// `getProfilePhotos`（用户）/ `getUserProfilePhotos` / `getChatPhotos`
/// 的返回值：只取头像本身，资料页的共享媒体宫格走 `searchChatMessages`。
pub fn apply_profile_photos(data: &mut ProfileData, photos: &Value) {
    apply_profile_photos_legacy(data, photos);
}

/// JSON 兼容路径（typed API 未覆盖的变体）。
fn apply_profile_photos_legacy(data: &mut ProfileData, photos: &Value) {
    let Some(list) = photos.get("photos").and_then(Value::as_array) else {
        return;
    };
    let Some(first) = list.first() else { return };
    if let Some(photo) = AvatarPhoto::from_profile_photo(first, 192) {
        merge_profile_photo(&mut data.photo, photo);
    }
}

/// `getChat` 的回复 → 个人频道订阅卡（title / 头像 / 最新推送预览）。
pub fn apply_personal_chat(data: &mut ProfileData, chat: &Value) {
    apply_personal_chat_legacy(data, chat);
}

/// JSON 兼容路径（typed API 未覆盖的变体）。
fn apply_personal_chat_legacy(data: &mut ProfileData, chat: &Value) {
    let title = chat
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if title.is_empty() {
        return;
    }
    let preview = chat
        .pointer("/last_message/content")
        .map(crate::store::models::content_text)
        .unwrap_or_default();
    let photo = chat
        .get("photo")
        .filter(|photo| !photo.is_null())
        .and_then(|photo| AvatarPhoto::from_json(photo, 192));
    let subscribers = data
        .personal_channel
        .as_ref()
        .map(|channel| channel.subscribers)
        .unwrap_or(0);
    data.personal_channel = Some(PersonalChannelCard {
        title,
        subscribers,
        preview,
        time: String::new(),
        photo,
        accent: data.accent,
    });
    data.tabs = build_tabs(data);
}

/// `getSupergroup` 的回复 → 个人频道的订阅数（成员数）。
pub fn apply_personal_supergroup(data: &mut ProfileData, supergroup: &Value) {
    apply_personal_supergroup_legacy(data, supergroup);
}

/// JSON 兼容路径（typed API 未覆盖的变体）。
fn apply_personal_supergroup_legacy(data: &mut ProfileData, supergroup: &Value) {
    let Some(count) = crate::store::models::int_field(supergroup, "member_count") else {
        return;
    };
    if let Some(channel) = data.personal_channel.as_mut() {
        channel.subscribers = count.max(0).min(i32::MAX as i64) as i32;
    }
    // 超级群上的用户名 / 认证也可能补全卡片标题区域。
    if let Some(username) = supergroup
        .pointer("/usernames/active_usernames/0")
        .and_then(Value::as_str)
        .filter(|username| !username.is_empty())
    {
        if let Some(channel) = data.personal_channel.as_mut() {
            channel.title = format!("{username} · {}", channel.title);
        }
    }
}

/// `getSecretChat` 的回复 → `key_hash` 前 32 字节（加密密钥弹窗的 identicon / hex）。
pub fn apply_secret_chat(data: &mut ProfileData, secret: &Value) {
    apply_secret_chat_legacy(data, secret);
}

/// JSON 兼容路径（typed API 未覆盖的变体）。
fn apply_secret_chat_legacy(data: &mut ProfileData, secret: &Value) {
    if let Some(hash) = secret.get("key_hash").and_then(Value::as_str) {
        if let Some(bytes) = crate::store::models::decode_base64(hash) {
            data.secret_key = Some(bytes.into_iter().take(32).collect());
        }
    }
    // 已关闭的秘密聊天：资料页不再展示自动删除 / 密钥入口。
    let closed = secret
        .pointer("/state/@type")
        .and_then(Value::as_str)
        .map(|state| state.contains("Closed"))
        .unwrap_or(false);
    if closed {
        data.secret_chat_id = None;
        data.secret_key = None;
        data.auto_delete_seconds = 0;
    }
}

/// `getChatActiveStories` → 头像故事环的未读状态与动态数量。
pub fn apply_active_stories(data: &mut ProfileData, active: &Value) {
    apply_active_stories_legacy(data, active);
}

/// JSON 兼容路径（typed API 未覆盖的变体）。
///
/// chatActiveStories 只用来更新头像故事环（未读 / 直播）：它的 stories 是 storyInfo，
/// 只有 id/date/is_live，没有封面和文案；资料页「故事」网格的内容来自
/// getChatPostedToChatPageStories（apply_posted_stories），这里不能覆盖它。
fn apply_active_stories_legacy(data: &mut ProfileData, active: &Value) {
    let max_read = crate::store::models::int_field(active, "max_read_story_id").unwrap_or(0);
    let stories = active
        .get("stories")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let max_story = stories
        .last()
        .and_then(|info| crate::store::models::int_field(info, "story_id"))
        .unwrap_or(0);
    data.story_unread = max_story > max_read;
    data.story_live = stories.iter().any(|info| {
        info.get("is_live")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    });
    // 头像环按活跃动态条数分段：未读段 = story_id 大于
    // max_read_story_id 的那几条。资料页没有本地的「已看」记录，服务端水位即唯一依据。
    data.story_segments = stories.len().min(u8::MAX as usize) as u8;
    data.story_unread_segments = stories
        .iter()
        .filter(|info| crate::store::models::int_field(info, "story_id").unwrap_or(0) > max_read)
        .count()
        .min(u8::MAX as usize) as u8;
    data.tabs = build_tabs(data);
}

/// `getChatPostedToChatPageStories` → 「动态」tab 内容（缩略图管线后续接）。
pub fn apply_posted_stories(data: &mut ProfileData, stories: &Value) {
    apply_posted_stories_legacy(data, stories);
}

/// JSON 兼容路径（typed API 未覆盖的变体）。
fn apply_posted_stories_legacy(data: &mut ProfileData, stories: &Value) {
    let Some(list) = stories.get("stories").and_then(Value::as_array) else {
        return;
    };
    data.stories = list.iter().filter_map(story_tile_from_json).collect();
    // 这里只填「动态」网格内容：头像故事环的未读 / 直播 / 段数 / 开关只由
    // getChatActiveStories（[apply_active_stories]）决定，主页里有没有直播动态不影响环。
    data.tabs = build_tabs(data);
}

/// `getChatArchivedStories` → 「归档动态」tab 内容（只有自己的资料页有这一页）。
///
/// `ChatStoriesType.Archive`
/// 走 `GetChatArchivedStories`，和「动态」用的 `GetChatPostedToChatPageStories`
/// 真实数据下「归档动态」标签永远是空的。
pub fn apply_archived_stories(data: &mut ProfileData, stories: &Value) {
    let Some(list) = stories.get("stories").and_then(Value::as_array) else {
        return;
    };
    data.archived_stories = list.iter().filter_map(story_tile_from_json).collect();
    data.tabs = build_tabs(data);
}

/// 单条完整 story JSON → 资料页动态格（照片取最大尺寸、视频取官方缩略图）。
fn story_tile_from_json(value: &Value) -> Option<StoryTile> {
    let story_id = crate::store::models::int_field(value, "id")? as i32;
    let content = value.get("content")?;
    let kind = StoryKind::from_content(content);
    let mut photo_tiers: Vec<AvatarPhoto> = Vec::new();
    let mut video_file: Option<StoryMediaFile> = None;
    let mut animation = false;
    let (photo, duration) = match kind {
        StoryKind::Photo => {
            if let Some(photo_json) = content.get("photo") {
                photo_tiers = crate::store::stories::story_photo_tiers(photo_json);
            }
            (
                content
                    .get("photo")
                    .and_then(|photo| AvatarPhoto::from_json(photo, 320)),
                0,
            )
        }
        StoryKind::Video => {
            let raw = content.get("video");
            let photo = raw.and_then(|video| {
                let file = video.pointer("/thumbnail/file")?;
                let mini = video.pointer("/minithumbnail/data").and_then(Value::as_str);
                AvatarPhoto::from_file(file, mini)
            });
            video_file = raw.and_then(|video| {
                let mut media = StoryMediaFile::from_json(video.get("video")?)?;
                media.width = crate::store::models::int_field(video, "width").unwrap_or(0) as i32;
                media.height = crate::store::models::int_field(video, "height").unwrap_or(0) as i32;
                Some(media)
            });
            animation = raw
                .and_then(|video| video.get("is_animation"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let duration = raw
                .and_then(|video| video.get("duration"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as u32;
            (photo, duration)
        }
        _ => (None, 0),
    };
    Some(StoryTile {
        gradient: story_id.rem_euclid(7) as u8,
        duration,
        story_id,
        kind,
        photo,
        photo_tiers,
        video: video_file,
        animation,
        caption: value
            .pointer("/caption/text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        date: crate::store::models::int_field(value, "date").unwrap_or(0),
    })
}

/// `getChatMembers` → 成员 tab：先记 user id，名字 / 头像等 `getUser` 回来重建。
pub fn apply_members(data: &mut ProfileData, members: &Value) {
    apply_members_legacy(data, members);
}

/// JSON 兼容路径（typed API 未覆盖的变体）。
fn apply_members_legacy(data: &mut ProfileData, members: &Value) {
    let Some(list) = members.get("members").and_then(Value::as_array) else {
        return;
    };
    data.member_ids = list
        .iter()
        .filter_map(|member| member.pointer("/member_id/user_id").and_then(Value::as_i64))
        .collect();
    data.tabs = build_tabs(data);
}

/// `users` 表更新后重建成员行（名字 / 在线状态 / 头像）。
pub fn rebuild_member_rows(
    data: &ProfileData,
    users: &std::collections::HashMap<i64, UserInfo>,
) -> Vec<MemberRow> {
    data.member_ids
        .iter()
        .map(|id| {
            let user = users.get(id);
            MemberRow {
                name: user
                    .map(UserInfo::display)
                    .unwrap_or_else(|| format!("用户 {id}")),
                deleted: user.is_some_and(|user| user.deleted),
                accent: (*id).rem_euclid(8) as u8,
                status: user
                    .map(|user| user.status_text(now_unix()))
                    .unwrap_or_default(),
                photo: user.and_then(|user| user.photo.clone()),
                user_id: Some(*id),
            }
        })
        .collect()
}

/// getGroupsInCommon 的返回值 → 共同群组 tab。
///
/// TDLib 1.8.70（`assets/td_api.tl`）返回的是 `Chats`：`{ total_count, chat_ids }`，
/// **只有 id，没有标题 / 头像**。旧封装或更新版 TDLib 也可能直接给 `chats` 对象数组，
/// 所以两种形状都认：内嵌的 chat 对象直接转行，其余 id 交给 `lookup`（App 的 chats
/// 缓存）解析；解析不到的先跳过，App 会为缺失 id 排 `getChat`，回包后按同一顺序重建。
pub fn apply_common_chats(
    data: &mut ProfileData,
    response: &Value,
    lookup: impl Fn(i64) -> Option<GroupRow>,
) {
    let mut embedded: std::collections::HashMap<i64, GroupRow> = response
        .get("chats")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(crate::store::models::chat_from_json)
                .map(|item| (item.id, group_row_from_chat(&item)))
                .collect()
        })
        .unwrap_or_default();
    let ids = common_chat_ids(response);
    data.common_groups = ids
        .iter()
        .filter_map(|id| embedded.remove(id).or_else(|| lookup(*id)))
        .collect();
    data.common_group_ids = ids;
    data.common_groups_loading = false;
    let total = common_chat_total(response).max(data.common_groups.len() as i32);
    data.common_group_count = data.common_group_count.max(total);
    data.tabs = build_tabs(data);
}

/// `getGroupsInCommon` 的 chat id 列表（服务端顺序）。
///
/// 新版 TDLib 给 `Chats { chat_ids }`，部分封装 / 未来版本可能直接给 `chats`
/// 对象数组，两种都解析，避免「标签有计数、列表永远空着」。
pub fn common_chat_ids(response: &Value) -> Vec<i64> {
    if let Some(ids) = response.get("chat_ids").and_then(Value::as_array) {
        return ids.iter().filter_map(Value::as_i64).collect();
    }
    response
        .get("chats")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|chat| crate::store::models::int_field(chat, "id"))
                .collect()
        })
        .unwrap_or_default()
}

/// `Chats.total_count`（共同群组总数；字段缺失按 0）。
fn common_chat_total(response: &Value) -> i32 {
    crate::store::models::int_field(response, "total_count")
        .unwrap_or(0)
        .clamp(0, i32::MAX as i64) as i32
}

/// 会话快照 → 共同群组行（标题 / 头像 / 渐变下标与会话列表同一份数据）。
pub fn group_row_from_chat(item: &ChatItem) -> GroupRow {
    GroupRow {
        title: item.title.clone(),
        members: 0,
        accent: item.accent,
        photo: item.photo.clone(),
        chat_id: Some(item.id),
    }
}

/// chats 缓存更新后按 `common_group_ids` 的服务端顺序重建行（缺快照的 id 跳过）。
pub fn rebuild_common_groups(data: &mut ProfileData, lookup: impl Fn(i64) -> Option<GroupRow>) {
    data.common_groups = data
        .common_group_ids
        .iter()
        .filter_map(|id| lookup(*id))
        .collect();
    data.common_groups_loading = false;
    data.common_group_count = data.common_group_count.max(data.common_groups.len() as i32);
    data.tabs = build_tabs(data);
}

/// 资料页头像合并：**已经上屏的头像优先**，避免完整资料到达时把清晰头像换成待下载文件。
///
/// 打开资料页先用会话 / 联系人行里的头像上屏（与列表共用同一次解码 / 贴图缓存，
/// 首帧就是真实画面）；随后 `getUserFullInfo` / `getUserProfilePhotos` /
/// `getSupergroupFullInfo` 才到，它们给的头像往往是另一份文件（`chatPhoto.sizes`
/// 或 big 档），本地还没下载完成。无条件覆盖会让刚显示的清晰头像退回 minithumbnail
/// （没有 mini 时甚至退成渐变 + 首字母），等新文件下完再切回清晰图——这就是资料页
/// 打开时的头像闪烁。
///
/// 头像始终用同一个 `photo.small` + 共享 URL 缓存，不在打开资料页时换一份文件；
/// 优先级（已下载优先）：
/// 1. 新头像**已下载完成**（`local_path` 有值）→ 采用（更清晰，且当帧就能解码）；
/// 2. 新头像还没下载 → 保留当前头像（同一张照片的低清档，画面稳定）；只在当前缺
///    minithumbnail 时补上新的，保证占位是真实画面而不是首字母；
/// 3. 当前没有头像 → 采用新头像（至少能铺 minithumbnail）。
fn merge_profile_photo(existing: &mut Option<AvatarPhoto>, incoming: AvatarPhoto) {
    match existing.as_mut() {
        Some(current) if incoming.local_path.is_none() => {
            if current.mini.is_none() {
                current.mini = incoming.mini;
            }
        }
        _ => *existing = Some(incoming),
    }
}

/// `user` 对象（`updateUser` / `getUser`）刷新资料页的展示字段。
pub fn apply_user(data: &mut ProfileData, user: &UserInfo) {
    if user.id != data.id {
        return;
    }
    let name = user.display();
    if !name.trim().is_empty() {
        data.title = name;
    }
    data.username = user.username.clone();
    // userFullInfo 在当前 TDLib schema 里没有 phone_number；自己的手机号只在
    // user 对象上（getMe / getUser），所以从 user 同步。
    if let Some(phone) = user.phone.clone().filter(|phone| !phone.trim().is_empty()) {
        data.phone = Some(phone);
    }
    data.status = user.status_text(now_unix());
    data.online = user.online;
    // user 对象是整份快照：照片被删除时也要清空，避免资料页停在旧头像。
    data.photo = user.photo.clone();
    // 会员 / 认证 / 角色标识：`updateUser` 每次都会带整份 user 对象，这里原地刷新。
    data.premium = user.is_premium;
    data.emoji_status = user.emoji_status;
    // 强调色 / 资料页背景 emoji / 联系人标记：updateUser 每次都带整份 user 对象。
    data.accent = user.accent;
    data.profile_background_emoji = user.profile_background_emoji;
    data.is_contact = user.is_contact;
    data.verified = user.verification.is_verified;
    data.scam = user.verification.is_scam;
    data.fake = user.verification.is_fake;
    data.verify_emoji = user.verification.custom_icon_emoji_id;
    data.is_support = user.is_support;
    data.role_badge = profile_badges::user_role_badge(Some(user.id));
    // 机器人判定只能看 user 对象（`type.userTypeBot`）：TDLib 里 bot 的会话类型仍是
    // `chatTypePrivate`，`ChatKind` 推断不到 Bot，`for_chat` 打开时先给的是
    // `ProfileKind::User`。这里把资料页种类纠正成 Bot，否则「打开 Mini App」按钮
    // 已经画出来了（bot 区块 + has_main_web_app 都在），点开却会被 `open_miniapp`
    // 判成非机器人页，弹「只有机器人资料页有 Mini App 入口」。
    if user.is_bot && data.kind == ProfileKind::User {
        data.kind = ProfileKind::Bot;
        data.bot.get_or_insert_with(BotPanel::default);
    }
    if let Some(bot) = data.bot.as_mut() {
        bot.has_main_web_app = user.has_main_web_app;
        bot.can_join_groups = user.can_join_groups;
    }
    data.tabs = build_tabs(data);
}

// ── 共享媒体计数（searchChatMessages 的 total_count）────────

/// `chat.permissions.can_change_info` 是否可以当作「普通成员能编辑」的依据。
///
/// 只有普通群（basicGroup）走这条：超级群 / 频道以 `supergroup.status` 为准，
/// 否则列表投影 / `updateChatPermissions` 里的默认成员权限位会盖掉成员身份判定。
fn basic_group_can_change_info(item: &ChatItem) -> bool {
    item.basic_group_id.is_some() && item.supergroup_id.is_none() && item.can_change_info
}

/// 私聊 chat 对象回来后的资料页字段（保护内容 / 资料页背景 emoji / chat id）。
///
/// 联系人列表进入资料页时还没有 chat 对象，这些 chat 级字段要等 `createPrivateChat`
/// 的回复（updates.rs）；频道 / 群组在 [for_chat] 时已经带上了。强调色不在这里覆盖：
/// 私聊的用户强调色以 `updateUser`（[apply_user]）为准。
pub fn apply_chat_profile_fields(data: &mut ProfileData, item: &ChatItem) {
    // chat id 只补不改：秘密聊天 / 频道群组在 [for_chat] 时就已经带着自己的 chat id，
    // 只有从联系人列表进入的普通私聊还没有。无条件覆盖会让秘密聊天资料页被悄悄换成
    // 与对端用户的普通私聊（共享媒体、阅后即焚、复制 JSON 全部跟着串）。
    if data.chat_id.is_none() {
        data.chat_id = Some(item.id);
    }
    data.protected_content = item.has_protected_content;
    // 普通群的「管理员可改资料」位跟着 chat 对象走（updateChatPermissions 也会刷新）。
    // 与 [for_chat] 同一口径：只看普通群，超级群 / 频道走 supergroup.status（见
    // [ProfileData::can_edit_chat_info] 的成员分支说明）。
    data.chat_rights.chat_permissions_can_change_info = basic_group_can_change_info(item);
    if item.profile_background_emoji.is_some() {
        data.profile_background_emoji = item.profile_background_emoji;
    }
}

/// 某一路共享媒体计数回来：写回标签计数并重建标签栏。
///
/// TDLib 1.8.70 实际：`getChatMessageCount` 对普通会话必须给真实 topic
/// （`messageTopicThread(0)` 直接 400），所以计数改走
/// `searchChatMessages(limit=1, filter=X).total_count`；回复类型是
/// `foundChatMessages`，这里按 key 把数字并进 `tab_counts`。
/// 计数一到必须 `build_tabs`，否则标签永远不出现、共享媒体内容也从不请求。
pub fn apply_tab_count(data: &mut ProfileData, key: &str, total: i32) {
    // 无论 key 认不认得，一路请求都算回来了：加载行按在飞数量收敛。
    data.counts_waiting = data.counts_waiting.saturating_sub(1);
    let Some(tab) = ProfileTabKey::from_count_key(key) else {
        return;
    };
    data.tab_counts.insert(tab, total.max(0));
    data.tabs = build_tabs(data);
}

/// 某一路计数请求失败：只减少在飞数量，标签按已知内容决定。
///
/// 6 路并发在你没有共享媒体的会话里全都会「失败或 0」，串行弹 toast 只会刷屏，
/// 错误只在日志里记录（见 `updates.rs` 的错误分支）。
pub fn note_count_failed(data: &mut ProfileData) {
    data.counts_waiting = data.counts_waiting.saturating_sub(1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::mock::{mock_contacts, mock_user};
    use serde_json::json;

    fn chat(id: i64, title: &str, kind: ChatKind) -> ChatItem {
        ChatItem {
            id,
            title: title.to_owned(),
            kind,
            ..Default::default()
        }
    }

    #[test]
    fn own_profile_has_no_shared_media_tabs() {
        let data = for_self(&mock_user(), None, None);
        assert!(data.is_self());
        // 自己的资料页只有 动态 / 礼物 / 归档动态
        for tab in &data.tabs {
            assert!(
                matches!(
                    tab.key,
                    ProfileTabKey::Stories | ProfileTabKey::Gifts | ProfileTabKey::Archived
                ),
                "自己的资料页不应出现 {:?}",
                tab.key
            );
        }
    }

    #[test]
    fn own_profile_always_has_stories_and_archive_tabs() {
        // 动态 / 礼物 /
        // 归档动态三项固定给出，不依赖本地是否已经拉到内容。
        let data = for_self(&mock_user(), None, None);
        assert_eq!(
            data.tabs.first().map(|t| t.key),
            Some(ProfileTabKey::Stories),
            "自资料页第一项必须是动态"
        );
        assert!(
            data.tabs.iter().any(|t| t.key == ProfileTabKey::Archived),
            "自资料页必须有归档动态"
        );
    }

    #[test]
    fn own_profile_chat_id_is_self_user_id() {
        // 自己的私聊 chat id == 自己的 user id；动态 / 归档动态按它取，
        // profile_matches_chat 也按它把回包对到当前页。
        let data = for_self(&mock_user(), None, Some(5_895_998_976));
        assert_eq!(data.chat_id, Some(5_895_998_976));
    }

    #[test]
    fn apply_user_full_keeps_negative_personal_channel_id() {
        // 频道 / 超级群的 chat id 是负数（-100…）：不能按 > 0 过滤，否则
        let mut data = for_chat(&chat(42, "林晚", ChatKind::Private));
        let full = serde_json::json!({ "personal_chat_id": "-1003309418919" });
        apply_user_full(&mut data, &full);
        assert_eq!(data.personal_chat_id, Some(-1_003_309_418_919));
    }

    #[test]
    fn channel_has_media_tabs_but_no_members() {
        let data = for_chat(&chat(1003, "Telegram 中文频道", ChatKind::Channel));
        assert_eq!(data.kind, ProfileKind::Channel);
        assert!(data.tabs.iter().any(|t| t.key == ProfileTabKey::Media));
        assert!(!data.tabs.iter().any(|t| t.key == ProfileTabKey::Members));
        assert!(data.username.is_some(), "频道应有用户名");
    }

    #[test]
    fn group_has_members_tab_first() {
        let data = for_chat(&chat(1002, "设计组 · 3 人", ChatKind::Group));
        assert_eq!(data.kind, ProfileKind::Group);
        assert_eq!(
            data.tabs.first().map(|t| t.key),
            Some(ProfileTabKey::Members)
        );
        assert!(!data.members.is_empty());
    }

    #[test]
    fn contact_profile_keeps_contact_identity() {
        let contact = &mock_contacts()[0];
        let data = for_contact(contact);
        assert_eq!(data.kind, ProfileKind::User);
        assert_eq!(data.title, contact.name);
        assert_eq!(data.username, contact.username);
        assert_eq!(data.status, contact.status);
        assert!(data.tabs.iter().any(|t| t.key == ProfileTabKey::Media));
    }

    fn group_profile() -> ProfileData {
        for_chat(&chat(2001, "测试群", ChatKind::Group))
    }

    fn channel_profile() -> ProfileData {
        for_chat(&chat(2002, "测试频道", ChatKind::Channel))
    }

    /// 举报入口的唯一判定（V1）：
    /// - `chat.can_be_reported` 为假 → 拒绝（即使会话是频道）；
    /// - 已注销用户 → 拒绝；
    /// - 自己能编辑这个群 / 频道 → 不提供举报（「编辑 / 举报」二选一）。
    #[test]
    fn can_report_follows_chat_flag_and_conflicts_with_edit() {
        let mut channel = channel_profile();
        assert!(
            !channel.can_report(),
            "默认没有 can_be_reported 时必须 fail-closed"
        );
        channel.can_be_reported = true;
        assert!(channel.can_report());

        // 已注销的用户不能举报。
        let mut deleted = channel_profile();
        deleted.can_be_reported = true;
        deleted.deleted = true;
        assert!(!deleted.can_report());

        // 群主能编辑，就不给举报入口。
        let mut owner = group_profile();
        owner.can_be_reported = true;
        apply_member_status(
            &mut owner,
            Some(&json!({ "@type": "chatMemberStatusCreator" })),
        );
        assert!(owner.can_edit_chat_info());
        assert!(!owner.can_report(), "能编辑时举报要让位给编辑");
    }

    #[test]
    fn can_edit_chat_info_follows_unigram_can_change_info() {
        // 群主：status Creator → 允许。
        let mut data = group_profile();
        apply_member_status(
            &mut data,
            Some(&json!({ "@type": "chatMemberStatusCreator" })),
        );
        assert!(data.can_edit_chat_info());

        // 管理员：只有 rights.can_change_info 为真才允许。
        let mut admin = group_profile();
        apply_member_status(
            &mut admin,
            Some(&json!({
                "@type": "chatMemberStatusAdministrator",
                "rights": { "can_change_info": true }
            })),
        );
        assert!(admin.can_edit_chat_info());
        let mut admin_denied = group_profile();
        apply_member_status(
            &mut admin_denied,
            Some(&json!({
                "@type": "chatMemberStatusAdministrator",
                "rights": { "can_change_info": false }
            })),
        );
        assert!(!admin_denied.can_edit_chat_info());

        // 普通成员：看 chat.permissions.can_change_info。
        let mut member = group_profile();
        apply_member_status(
            &mut member,
            Some(&json!({ "@type": "chatMemberStatusMember" })),
        );
        assert!(
            !member.can_edit_chat_info(),
            "默认权限没拿到时必须 fail-closed"
        );
        apply_chat_permissions(&mut member, &json!({ "can_change_info": true }));
        assert!(member.can_edit_chat_info());
        apply_chat_permissions(&mut member, &json!({ "can_change_info": false }));
        assert!(!member.can_edit_chat_info());

        // 受限成员：permissions.can_change_info + 仍在群里。
        let mut restricted = group_profile();
        apply_member_status(
            &mut restricted,
            Some(&json!({
                "@type": "chatMemberStatusRestricted",
                "is_member": true,
                "permissions": { "can_change_info": true }
            })),
        );
        assert!(restricted.can_edit_chat_info());
        restricted.joined = false;
        assert!(!restricted.can_edit_chat_info());
    }

    #[test]
    fn can_edit_chat_info_rejects_non_group_and_denied_states() {
        // 已退出 / 被封禁 / 还没拉到 status：一律拒绝。
        for status in [
            json!({ "@type": "chatMemberStatusLeft" }),
            json!({ "@type": "chatMemberStatusBanned" }),
        ] {
            let mut data = channel_profile();
            apply_member_status(&mut data, Some(&status));
            assert!(!data.can_edit_chat_info(), "{status}");
        }
        let unknown = group_profile();
        assert!(!unknown.can_edit_chat_info(), "status 未拉到时 fail-closed");

        // 服务端限制（restriction_info）非空：即使群主也不给入口。
        let mut restricted_service = group_profile();
        apply_member_status(
            &mut restricted_service,
            Some(&json!({ "@type": "chatMemberStatusCreator" })),
        );
        restricted_service.chat_rights.restricted_by_service = true;
        assert!(!restricted_service.can_edit_chat_info());

        // 私聊 / 机器人 / 收藏夹（自己的资料页）/ 秘密聊天：没有群信息可改。
        let user = for_contact(&mock_contacts()[0]);
        assert!(!user.can_edit_chat_info());
        let own = for_self(&mock_user(), None, None);
        assert!(!own.can_edit_chat_info());
        let mut bot = for_contact(&mock_contacts()[0]);
        bot.kind = ProfileKind::Bot;
        assert!(!bot.can_edit_chat_info());
        let mut secret = group_profile();
        secret.kind = ProfileKind::Secret;
        apply_member_status(
            &mut secret,
            Some(&json!({ "@type": "chatMemberStatusCreator" })),
        );
        assert!(!secret.can_edit_chat_info());
    }

    #[test]
    fn supergroup_status_and_restriction_feed_chat_rights() {
        let mut data = group_profile();
        apply_supergroup(
            &mut data,
            &json!({
                "@type": "supergroup",
                "id": 9,
                "status": {
                    "@type": "chatMemberStatusAdministrator",
                    "rights": { "can_change_info": true }
                },
                "restriction_info": Value::Null
            }),
        );
        assert!(
            data.can_edit_chat_info(),
            "supergroup.status 要投影成权限位"
        );

        let mut blocked = channel_profile();
        apply_supergroup(
            &mut blocked,
            &json!({
                "@type": "supergroup",
                "id": 9,
                "status": { "@type": "chatMemberStatusCreator" },
                "restriction_info": {
                    "@type": "restrictionInfo",
                    "restriction_reason": "restricted"
                }
            }),
        );
        assert!(
            !blocked.can_edit_chat_info(),
            "restriction_info 非空必须拒绝"
        );
    }

    #[test]
    fn basic_group_member_edit_follows_chat_permissions() {
        // 普通群（basicGroup）：TDLib 的 basicGroup 没有 rights，管理员权限也只能
        // ChatItem.can_change_info 就是 `/permissions/can_change_info` 的解析结果。
        let mut admin_item = chat(2101, "普通群", ChatKind::Group);
        admin_item.basic_group_id = Some(77);
        admin_item.can_change_info = true;
        let mut admin = for_chat(&admin_item);
        apply_member_status(
            &mut admin,
            Some(&json!({ "@type": "chatMemberStatusMember" })),
        );
        assert!(admin.can_edit_chat_info(), "普通群管理员应看到编辑入口");

        let mut plain_item = chat(2102, "普通群", ChatKind::Group);
        plain_item.basic_group_id = Some(78);
        plain_item.can_change_info = false;
        let mut plain = for_chat(&plain_item);
        apply_member_status(
            &mut plain,
            Some(&json!({ "@type": "chatMemberStatusMember" })),
        );
        assert!(!plain.can_edit_chat_info(), "普通成员不应看到编辑入口");

        // 频道 / 超级群不走这条路：即使 chat.permissions 为真，也只看 supergroup.status。
        let mut channel_item = chat(2103, "频道", ChatKind::Channel);
        channel_item.supergroup_id = Some(79);
        channel_item.can_change_info = true;
        let mut channel = for_chat(&channel_item);
        apply_member_status(
            &mut channel,
            Some(&json!({ "@type": "chatMemberStatusMember" })),
        );
        assert!(
            !channel.can_edit_chat_info(),
            "超级群带上 chat.permissions 后普通成员仍不该能编辑"
        );
        apply_member_status(
            &mut channel,
            Some(&json!({ "@type": "chatMemberStatusCreator" })),
        );
        assert!(channel.can_edit_chat_info());
    }

    #[test]
    fn chat_permissions_do_not_leak_from_user_profiles() {
        // chat.permissions 只会喂给「普通成员」分支；群主 / 管理员不受它影响。
        let mut creator = group_profile();
        apply_member_status(
            &mut creator,
            Some(&json!({ "@type": "chatMemberStatusCreator" })),
        );
        apply_chat_permissions(&mut creator, &json!({ "can_change_info": false }));
        assert!(creator.can_edit_chat_info());
        let mut admin = group_profile();
        apply_member_status(
            &mut admin,
            Some(&json!({
                "@type": "chatMemberStatusAdministrator",
                "rights": { "can_change_info": false }
            })),
        );
        apply_chat_permissions(&mut admin, &json!({ "can_change_info": true }));
        assert!(!admin.can_edit_chat_info(), "管理员只认自己的 rights");
    }

    #[test]
    fn saved_messages_opens_own_profile() {
        let data = for_chat(&chat(1001, "保存的消息", ChatKind::Saved));
        assert!(data.is_self());
        assert_eq!(data.chat_id, Some(1001));
    }

    #[test]
    fn tab_key_roundtrip_from_debug_env() {
        for (key, expect) in [
            ("stories", ProfileTabKey::Stories),
            ("gifts", ProfileTabKey::Gifts),
            ("media", ProfileTabKey::Media),
            ("files", ProfileTabKey::Files),
            ("links", ProfileTabKey::Links),
            ("music", ProfileTabKey::Music),
            ("voice", ProfileTabKey::Voice),
            ("gifs", ProfileTabKey::Gifs),
            ("members", ProfileTabKey::Members),
            ("groups", ProfileTabKey::Groups),
            ("archived", ProfileTabKey::Archived),
        ] {
            assert_eq!(ProfileTabKey::from_key(key), Some(expect));
        }
        assert_eq!(ProfileTabKey::from_key("nope"), None);
    }

    #[test]
    fn file_sizes_are_bytes() {
        let data = for_self(&mock_user(), None, None);
        assert!(!data.files.is_empty());
        assert!(data.files.iter().all(|f| f.size_bytes > 1024));
    }

    #[test]
    fn apply_user_syncs_phone_from_user_object() {
        let mut data = for_chat(&chat(1003, "联系人", ChatKind::Private));
        let user = crate::store::models::UserInfo::from_json(&serde_json::json!({
            "@type": "user",
            "id": 1003,
            "first_name": "Primrose",
            "usernames": { "editable_username": "primrose" },
            "phone_number": "+86 13800000000",
            "status": { "@type": "userStatusOnline" }
        }))
        .expect("user 应能解析");
        apply_user(&mut data, &user);
        assert_eq!(data.title, "Primrose");
        assert_eq!(data.username.as_deref(), Some("primrose"));
        assert_eq!(data.phone.as_deref(), Some("+86 13800000000"));
    }

    #[test]
    fn saved_music_keeps_album_cover_thumbnail() {
        let audio = serde_json::json!({
            "title": "城市夜航",
            "performer": "林晚",
            "duration": 214,
            "album_cover_minithumbnail": { "data": "" },
            "album_cover_thumbnail": {
                "file": {
                    "id": 5150,
                    "size": 512,
                    "expected_size": 512,
                    "local": { "is_downloading_completed": true, "path": "/tmp/cover.jpg" }
                }
            }
        });
        let row = parse_audio_row(&audio).expect("音频行应存在");
        let cover = row.cover.expect("应解析专辑封面");
        assert_eq!(cover.file_id, 5150);
        assert!(cover
            .local_path
            .as_deref()
            .map(|path| path.ends_with("cover.jpg"))
            .unwrap_or(false));
        let plain = serde_json::json!({ "title": "Moment", "performer": "Yuki", "duration": 203 });
        assert!(parse_audio_row(&plain)
            .expect("音频行应存在")
            .cover
            .is_none());
    }

    #[test]
    fn saved_music_keeps_mini_only_cover() {
        let row = parse_audio_row(&serde_json::json!({
            "title": "Mini only", "album_cover_minithumbnail": { "data": "AQID" }
        }))
        .expect("audio");
        assert_eq!(row.cover.expect("mini cover").mini, Some(vec![1, 2, 3]));
    }

    #[test]
    fn saved_music_keeps_audio_file_id() {
        // JSON 兼容路径 口径：文件 id 在 `audio.audio.id`，不是专辑封面的 id。
        let audio = serde_json::json!({
            "title": "城市夜航",
            "performer": "林晚",
            "duration": 214,
            "audio": {
                "id": 4242,
                "size": 1024,
                "expected_size": 1024,
                "local": { "is_downloading_completed": false, "downloaded_size": 0 }
            }
        });
        let row = parse_audio_row(&audio).expect("音频行应存在");
        assert_eq!(row.file_id, Some(4242));
        assert_eq!(row.message_id, None, "保存的音乐卡没有消息 id");
        // 没有 audio 文件对象（字段缺失）时保持 None，不伪造可下载 id。
        let plain = serde_json::json!({ "title": "Moment", "performer": "Yuki", "duration": 203 });
        assert_eq!(parse_audio_row(&plain).expect("音频行应存在").file_id, None);
    }

    #[test]
    fn apply_user_full_reads_rating_and_bot_info() {
        let mut data = for_chat(&chat(1007, "演示机器人", ChatKind::Bot));
        let full = serde_json::json!({
            "rating": { "level": 20 },
            "bot_verification": { "custom_description": { "text": "由 tdeeeg 官方认证" } },
            "bot_info": {
                "short_description": "示例机器人",
                "menu_button": { "text": "打开应用" },
                "commands": [
                    { "command": "start", "description": "开始" },
                    { "command": "settings", "description": "设置" }
                ]
            }
        });
        apply_user_full(&mut data, &full);
        assert_eq!(data.rating_level, Some(20));
        assert_eq!(data.verify_title.as_deref(), Some("由 tdeeeg 官方认证"));
        let bot = data.bot.as_ref().expect("bot 区块应存在");
        assert_eq!(bot.menu_button_text.as_deref(), Some("打开应用"));
        assert_eq!(bot.commands.len(), 2);
        assert_eq!(bot.commands[0].command, "start");
    }

    #[test]
    fn apply_supergroup_sets_channel_verification() {
        let mut data = for_chat(&chat(1003, "认证频道", ChatKind::Channel));
        let supergroup = serde_json::json!({
            "id": 1003,
            "member_count": 12345,
            "verification_status": {
                "is_verified": true,
                "is_scam": false,
                "is_fake": false,
                "bot_verification_icon_custom_emoji_id": "777"
            },
            "usernames": { "active_usernames": ["demo_channel"] }
        });
        apply_supergroup(&mut data, &supergroup);
        assert!(data.verified);
        assert_eq!(data.verify_emoji, Some(777));
        assert_eq!(data.member_count, Some(12345));
        assert_eq!(data.username.as_deref(), Some("demo_channel"));
    }

    #[test]
    fn apply_user_full_parses_personal_wallet_business_music_gift_note() {
        let mut data = for_chat(&chat(42, "林晚", ChatKind::Private));
        let full = serde_json::json!({
            "personal_chat_id": "123456",
            "ton_wallet_card": { "address": "UQBxDEMO", "gram_amount": 12_500_000_000i64 },
            "business_info": {
                "location": { "address": "杭州", "location": { "latitude": 30.25, "longitude": 120.13 } },
                "opening_hours": {
                    "time_zone_id": "Asia/Shanghai",
                    "opening_hours": [
                        { "start_minute": 540, "end_minute": 1080 },
                        { "start_minute": 8640, "end_minute": 9000 }
                    ]
                },
                "next_open_in": 0,
                "next_close_in": 600
            },
            "first_profile_audio": {
                "title": "城市夜航",
                "performer": "林晚",
                "duration": 215,
                "file_name": "night.mp3"
            },
            "gift_count": 6,
            "note": { "text": "常联系" }
        });
        apply_user_full(&mut data, &full);
        assert_eq!(data.personal_chat_id, Some(123456));
        assert_eq!(data.wallet.as_ref().map(|w| w.gram), Some(12.5));
        let business = data.business.as_ref().expect("营业信息");
        assert_eq!(business.address, "杭州");
        assert!(business.is_open);
        assert_eq!(business.hours.len(), 7);
        assert_eq!(business.hours[0].1, "09:00 – 18:00");
        assert_eq!(
            data.saved_music.as_ref().map(|m| m.title.as_str()),
            Some("城市夜航")
        );
        assert_eq!(data.gift_count, 6);
        assert_eq!(data.note.as_deref(), Some("常联系"));
    }

    /// `ton_wallet_card`：背景 NFT 的礼物配色 → 卡面配色；贴纸按 areaPosition 解析。
    ///
    /// 数据形状照 `assets/td_api.tl`（tonWalletCard / tonWalletCardSticker / tonNft /
    /// upgradedGift / upgradedGiftBackdropColors）。
    #[test]
    fn apply_user_full_reads_wallet_card_colors_and_stickers() {
        let mut data = for_chat(&chat(42, "林晚", ChatKind::Private));
        let full = serde_json::json!({
            "ton_wallet_card": {
                "address": "UQBFvGiftBackground",
                "gram_amount": 12_500_000_000i64,
                "background_nft_address": "EQBgiftBg",
                "stickers": [
                    {
                        "position": {
                            "x_percentage": 30.0,
                            "y_percentage": 40.0,
                            "width_percentage": 20.0,
                            "height_percentage": 32.9,
                            "rotation_angle": 15.0,
                            "corner_radius_percentage": 12.0
                        },
                        "nft": {
                            "address": "EQBgiftBg",
                            "sticker": { "sticker": { "id": 501 } },
                            "gift": {
                                "backdrop": {
                                    "colors": {
                                        "center_color": 0xff9a7b,
                                        "edge_color": 0xc2410c,
                                        "symbol_color": 0xffffff,
                                        "text_color": 0xffffff
                                    }
                                },
                                "model": { "sticker": { "sticker": { "id": 502 } } },
                                "symbol": { "sticker": { "sticker": { "id": 503 } } }
                            }
                        }
                    },
                    {
                        "position": {
                            "x_percentage": 80.0,
                            "y_percentage": 72.0,
                            "width_percentage": 0.0,
                            "height_percentage": 10.0,
                            "rotation_angle": 0.0,
                            "corner_radius_percentage": 0.0
                        },
                        "nft": { "address": "EQBzeroWidth" }
                    }
                ]
            }
        });
        apply_user_full(&mut data, &full);
        let wallet = data.wallet.as_ref().expect("有余额就要有钱包卡");
        assert_eq!(wallet.gram, 12.5);
        let colors = wallet.colors.expect("背景礼物有 backdrop 就要取配色");
        assert_eq!(colors.center, 0xff9a7b);
        assert_eq!(colors.edge, 0xc2410c);
        // 背景礼物的 symbol 贴纸（file_id 503）用于卡面点阵。
        assert_eq!(wallet.symbol.as_ref().map(|s| s.file_id), Some(503));
        // 宽为 0 的贴纸画不出来，解析阶段就丢掉。
        assert_eq!(wallet.stickers.len(), 1);
        let sticker = &wallet.stickers[0];
        assert_eq!(sticker.position.x, 30.0);
        assert_eq!(sticker.position.rotation, 15.0);
        // nft.gift 非空 → 用礼物模型贴纸（502），不是 NFT 自己的贴纸（501）。
        assert_eq!(sticker.sticker.as_ref().map(|s| s.file_id), Some(502));
        assert_eq!(sticker.colors.map(|colors| colors.center), Some(0xff9a7b));
    }

    /// 没有 `background_nft_address` 时保持默认蓝卡（配色 None），贴纸仍然保留。
    #[test]
    fn apply_user_full_keeps_blue_card_without_background_address() {
        let mut data = for_chat(&chat(42, "林晚", ChatKind::Private));
        let full = serde_json::json!({
            "ton_wallet_card": {
                "address": "UQBblueCard",
                "gram_amount": 50_000_000_000i64,
                "background_nft_address": "",
                "stickers": [{
                    "position": {
                        "x_percentage": 20.0,
                        "y_percentage": 20.0,
                        "width_percentage": 18.0,
                        "height_percentage": 29.6,
                        "rotation_angle": 0.0,
                        "corner_radius_percentage": 0.0
                    },
                    "nft": { "address": "EQBother", "sticker": { "sticker": { "id": 601 } } }
                }]
            }
        });
        apply_user_full(&mut data, &full);
        let wallet = data.wallet.as_ref().expect("钱包卡");
        assert!(wallet.colors.is_none(), "没有背景礼物必须是官方蓝卡");
        assert!(wallet.symbol.is_none());
        assert_eq!(wallet.stickers.len(), 1);
        // 没有 gift 的 NFT 退回 NFT 自己的贴纸。
        assert_eq!(
            wallet.stickers[0].sticker.as_ref().map(|s| s.file_id),
            Some(601)
        );
        assert!(wallet.stickers[0].colors.is_none());
    }

    #[test]
    fn apply_user_full_reads_bio_entities() {
        let mut data = for_chat(&chat(42, "林晚", ChatKind::Private));
        let full = serde_json::json!({
            "bio": {
                "text": "设计 / Rust · @tdeeeg · https://t.me/telegram",
                "entities": [
                    { "offset": 0, "length": 2, "type": { "@type": "textEntityTypeBold" } },
                    { "offset": 12, "length": 7, "type": { "@type": "textEntityTypeMention" } },
                    { "offset": 22, "length": 21, "type": { "@type": "textEntityTypeUrl" } }
                ]
            }
        });
        apply_user_full(&mut data, &full);
        assert_eq!(
            data.bio.as_deref(),
            Some("设计 / Rust · @tdeeeg · https://t.me/telegram")
        );
        assert_eq!(data.bio_entities.len(), 3);
        assert_eq!(data.bio_entities[0].kind, "textEntityTypeBold");
        assert_eq!(data.bio_entities[1].kind, "textEntityTypeMention");
        assert_eq!(data.bio_entities[1].offset, 12);
        assert_eq!(data.bio_entities[1].length, 7);
        assert_eq!(data.bio_entities[2].kind, "textEntityTypeUrl");
        assert_eq!(data.bio_entities[2].offset, 22);
        assert_eq!(data.bio_entities[2].length, 21);
        // 清空简介时实体也要一起清掉，UI 不会画出陈旧链接。
        apply_user_full(
            &mut data,
            &serde_json::json!({ "bio": { "text": "", "entities": [] } }),
        );
        assert_eq!(data.bio, None);
        assert!(data.bio_entities.is_empty());
    }

    #[test]
    fn apply_user_full_parses_mention_name_user_id() {
        let mut data = for_chat(&chat(42, "林晚", ChatKind::Private));
        let full = serde_json::json!({
            "bio": {
                "text": "项目负责人",
                "entities": [{
                    "offset": 0,
                    "length": 5,
                    "type": { "@type": "textEntityTypeMentionName", "user_id": "123456" }
                }]
            }
        });
        apply_user_full(&mut data, &full);
        assert_eq!(data.bio_entities.len(), 1);
        assert_eq!(data.bio_entities[0].kind, "textEntityTypeMentionName");
        assert_eq!(data.bio_entities[0].user_id, 123456);
    }

    /// 隐藏礼物只有自己的资料页会拉 / 会画角标；别人的资料页只看保存到资料页的礼物。
    #[test]
    fn hidden_gifts_are_own_profile_only() {
        let own = for_self(&mock_user(), None, Some(1));
        assert!(own.shows_hidden_gifts());
        let other = for_chat(&chat(42, "林晚", ChatKind::Private));
        assert!(!other.shows_hidden_gifts());
    }

    #[test]
    fn apply_received_gifts_parses_regular_and_upgraded() {
        let mut data = for_chat(&chat(42, "林晚", ChatKind::Private));
        let update = serde_json::json!({
            "@type": "receivedGifts",
            "total_count": 2,
            "next_offset": "",
            "gifts": [
                {
                    "received_gift_id": "g1",
                    "sender_id": { "@type": "messageSenderUser", "user_id": 7 },
                    "text": { "text": "谢谢", "entities": [] },
                    "date": 1760000000,
                    "is_private": false,
                    "is_pinned": true,
                    "is_saved": true,
                    "gift": {
                        "@type": "sentGiftRegular",
                        "gift": {
                            "id": "111",
                            "star_count": "25",
                            "sticker": {
                                "id": "333",
                                "width": 512,
                                "height": 512,
                                "format": { "@type": "stickerFormatWebp" },
                                "sticker": { "id": "334", "local": { "path": "C:/gifts/bear.webp", "is_downloading_completed": true } },
                                "thumbnail": { "file": { "id": "335", "local": { "path": "C:/gifts/bear-thumb.webp", "is_downloading_completed": true } } }
                            }
                        }
                    }
                },
                {
                    "received_gift_id": "g2",
                    "sender_id": { "@type": "messageSenderChat", "chat_id": -1009 },
                    "text": { "text": "", "entities": [] },
                    "date": 1760100000,
                    "is_private": true,
                    "is_pinned": false,
                    "is_saved": true,
                    "gift": {
                        "@type": "sentGiftUpgraded",
                        "gift": {
                            "id": "999",
                            "title": "星夜玫瑰",
                            "name": "rose-1",
                            "number": 42,
                            "total_upgraded_count": 8000,
                            "max_upgraded_count": 10000,
                            "is_premium": true,
                            "is_crafted": false,
                            "model": {
                                "name": "玫瑰",
                                "sticker": { "id": "444", "width": 512, "height": 512, "format": { "@type": "stickerFormatTgs" }, "sticker": { "id": "445" } },
                                "rarity": { "@type": "upgradedGiftAttributeRarityPerMille", "per_mille": 12 }
                            },
                            "symbol": {
                                "name": "星星",
                                "sticker": { "id": "446", "width": 512, "height": 512, "format": { "@type": "stickerFormatTgs" }, "sticker": { "id": "447" } },
                                "rarity": { "@type": "upgradedGiftAttributeRarityRare" }
                            },
                            "backdrop": {
                                "id": 3,
                                "name": "深海",
                                "colors": { "center_color": 9103600, "edge_color": 3028288, "symbol_color": 16777215, "text_color": 16777215 },
                                "rarity": { "@type": "upgradedGiftAttributeRarityUncommon" }
                            },
                            "owner_id": { "@type": "messageSenderUser", "user_id": 7 },
                            "owner_name": "",
                            "original_details": {
                                "sender_id": { "@type": "messageSenderUser", "user_id": 7 },
                                "receiver_id": { "@type": "messageSenderUser", "user_id": 42 },
                                "text": { "text": "生日快乐", "entities": [] },
                                "date": 1760005000
                            },
                            "value_currency": "USD",
                            "value_amount": 13200
                        }
                    }
                }
            ]
        });
        apply_received_gifts(&mut data, &update);
        assert!(data.gifts_loaded);
        assert!(!data.gifts_loading);
        assert_eq!(data.gift_count, 2);
        assert_eq!(data.gifts.len(), 2);

        let GiftKind::Regular(regular) = &data.gifts[0].kind else {
            panic!("第 1 个应为普通礼物");
        };
        assert_eq!(regular.star_count, 25);
        assert_eq!(regular.sticker.file_id, 334);
        assert_eq!(
            regular.sticker.thumbnail.as_ref().map(|t| t.file_id),
            Some(335)
        );
        assert_eq!(data.gifts[0].sender_peer, Some(GiftPeer::User(7)));
        assert!(data.gifts[0].is_pinned);
        assert_eq!(data.gifts[0].text, "谢谢");

        let GiftKind::Upgraded(upgraded) = &data.gifts[1].kind else {
            panic!("第 2 个应为升级礼物");
        };
        assert_eq!(upgraded.number, 42);
        assert_eq!(upgraded.title, "星夜玫瑰");
        assert_eq!(upgraded.model.name, "玫瑰");
        assert_eq!(upgraded.model.rarity, Some(GiftRarity::PerMille(12)));
        assert_eq!(
            upgraded
                .model
                .rarity
                .as_ref()
                .and_then(GiftRarity::percent_text),
            Some("1.2%".to_owned())
        );
        assert_eq!(upgraded.backdrop.center_color, 9103600);
        assert_eq!(upgraded.backdrop.rarity, Some(GiftRarity::Uncommon));
        assert_eq!(upgraded.owner_peer, Some(GiftPeer::User(7)));
        assert_eq!(upgraded.original_text, "生日快乐");
        assert_eq!(upgraded.value_amount, 13200);
        assert_eq!(data.gifts[1].sender_peer, Some(GiftPeer::Chat(-1009)));

        let file_ids = gift_file_ids(&data);
        for expected in [334, 335, 445, 447] {
            assert!(file_ids.contains(&expected), "缺少 file id {expected}");
        }
    }

    /// 聊天 `messageGift` → 详情弹窗 `GiftTile`：普通礼物字段、贴纸与发送者都要带上。
    #[test]
    fn gift_tile_from_message_maps_regular_gift_fields() {
        let data = serde_json::json!({
            "@type": "messageGift",
            "received_gift_id": "r1",
            "is_private": true,
            "is_saved": false,
            "gift": {
                "id": 42,
                "star_count": 15,
                "sticker": {
                    "id": 1,
                    "format": { "@type": "stickerFormatTgs" },
                    "sticker": { "id": 7 }
                }
            },
            "sender_id": { "@type": "messageSenderUser", "user_id": 7 },
            "text": {
                "text": "🤖 谢谢",
                "entities": [{
                    "offset": 0,
                    "length": 2,
                    "type": {
                        "@type": "textEntityTypeCustomEmoji",
                        "custom_emoji_id": 900006
                    }
                }]
            }
        });
        let tile = gift_tile_from_message(&data, 1_760_000_000).expect("gift tile");
        assert_eq!(tile.received_gift_id, "r1");
        assert_eq!(tile.date, 1_760_000_000);
        assert!(tile.is_private);
        assert!(!tile.is_saved);
        assert_eq!(tile.text, "🤖 谢谢");
        assert_eq!(tile.text_entities.len(), 1);
        assert_eq!(tile.text_entities[0].kind, "textEntityTypeCustomEmoji");
        assert_eq!(tile.text_entities[0].custom_emoji_id, Some(900006));
        assert_eq!(tile.sender_peer, Some(GiftPeer::User(7)));
        match tile.kind {
            GiftKind::Regular(regular) => {
                assert_eq!(regular.id, 42);
                assert_eq!(regular.star_count, 15);
                assert_eq!(regular.sticker.file_id, 7);
                assert!(regular.sticker.animated);
            }
            GiftKind::Upgraded(_) => panic!("messageGift.gift 是普通礼物"),
        }
    }

    #[test]
    fn apply_gift_collections_parses_capsules() {
        let mut data = for_chat(&chat(42, "林晚", ChatKind::Private));
        apply_gift_collections(
            &mut data,
            &serde_json::json!({
                "collections": [
                    { "id": 7, "name": "生日", "gift_count": 3 },
                    { "id": 9, "name": "纪念日", "icon": { "id": "1", "format": { "@type": "stickerFormatWebp" } }, "gift_count": 1 }
                ]
            }),
        );
        assert_eq!(data.gift_collections.len(), 2);
        assert_eq!(data.gift_collections[0].name, "生日");
        assert_eq!(data.gift_collections[1].id, 9);
        assert!(data.gift_collections[1].icon.is_some());
    }

    #[test]
    fn secret_chat_profile_projects_secret_id_and_auto_delete() {
        // chatTypeSecret：会话自身的 id 是秘密聊天 chat id，对端用户在 user_id 上。
        // 资料页必须投影这两项，否则 getSecretChat 永不发出、加密密钥卡永远空着。
        let item = ChatItem {
            id: 4242,
            title: "Secret · 阿哲".to_string(),
            kind: ChatKind::Secret,
            user_id: Some(42),
            secret_chat_id: Some(777),
            message_auto_delete_time: 3600,
            ..Default::default()
        };
        let data = for_chat(&item);
        assert_eq!(data.kind, ProfileKind::Secret);
        assert_eq!(data.id, 42, "资料页展示的是对端 user");
        assert_eq!(data.chat_id, Some(4242), "chat_id 必须是秘密会话自己的 id");
        assert_eq!(data.secret_chat_id, Some(777), "getSecretChat 需要它");
        assert_eq!(data.auto_delete_seconds, 3600, "自动删除时长来自 chat 对象");
        assert!(
            !data.uses_private_chat(),
            "秘密聊天不许再 createPrivateChat"
        );
    }

    #[test]
    fn uses_private_chat_only_for_user_and_bot_profiles() {
        // 单一判定：只有 User / Bot 走 createPrivateChat；
        // 秘密聊天 / 频道 / 群 / 自己的资料页都不走（拒绝侧）。
        assert!(for_chat(&chat(42, "林晚", ChatKind::Private)).uses_private_chat());
        assert!(for_chat(&chat(1007, "机器人", ChatKind::Bot)).uses_private_chat());
        assert!(!for_chat(&chat(1008, "Secret · 阿哲", ChatKind::Secret)).uses_private_chat());
        assert!(!for_chat(&chat(1003, "频道", ChatKind::Channel)).uses_private_chat());
        assert!(!for_chat(&chat(1002, "群", ChatKind::Group)).uses_private_chat());
        assert!(!for_self(&mock_user(), None, Some(1)).uses_private_chat());
    }

    #[test]
    fn apply_chat_profile_fields_never_overwrites_existing_chat_id() {
        let secret = ChatItem {
            id: 4242,
            title: "Secret · 阿哲".to_string(),
            kind: ChatKind::Secret,
            user_id: Some(42),
            secret_chat_id: Some(777),
            ..Default::default()
        };
        let mut data = for_chat(&secret);
        // createPrivateChat 的回复是「与对端用户的普通私聊」：不能改写秘密聊天页的 chat id。
        apply_chat_profile_fields(&mut data, &chat(42, "林晚", ChatKind::Private));
        assert_eq!(data.chat_id, Some(4242), "已有 chat id 不允许被覆盖");

        // 联系人列表进入的资料页还没有 chat id：这才是需要补的唯一场景。
        let mut contact = for_contact(&mock_contacts()[0]);
        contact.chat_id = None;
        apply_chat_profile_fields(&mut contact, &chat(42, "林晚", ChatKind::Private));
        assert_eq!(contact.chat_id, Some(42));
    }

    #[test]
    fn apply_secret_chat_decodes_key_hash() {
        let mut data = for_chat(&chat(1008, "Secret · 阿哲", ChatKind::Secret));
        let secret = serde_json::json!({
            "id": 77,
            "key_hash": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
            "state": { "@type": "secretChatStateReady" }
        });
        apply_secret_chat(&mut data, &secret);
        assert_eq!(data.secret_key.as_ref().map(Vec::len), Some(32));
        assert_eq!(data.secret_key.as_ref().unwrap()[0], 0);
        assert_eq!(data.secret_key.as_ref().unwrap()[31], 31);
    }

    #[test]
    fn apply_active_stories_marks_unread() {
        let mut data = for_chat(&chat(42, "林晚", ChatKind::Private));
        let active = serde_json::json!({
            "max_read_story_id": 3,
            "stories": [ { "story_id": 4 }, { "story_id": 5 } ]
        });
        apply_active_stories(&mut data, &active);
        assert!(data.story_unread);
        // 活跃故事只更新环状态，不覆盖「故事」网格的内容（网格来自 posted stories）。
        assert!(!data.stories.is_empty());
        assert!(data.shows_story_ring(), "有活跃动态要画环");
    }

    /// 没有活跃动态（`chatActiveStories.stories` 为空）时**不画环**，哪怕「动态」网格里
    /// 还留着一堆历史动态；判定只看活跃动态。
    #[test]
    fn posted_stories_alone_do_not_draw_the_ring() {
        let mut data = for_chat(&chat(42, "林晚", ChatKind::Private));
        // 示例构建会给有示例动态格的人铺环；真实链路（strip_demo_profile）这里是空的，
        // 所以先把环的状态按真实初值复位，再验证 posted stories 不会把环画出来。
        data.story_segments = 0;
        data.story_unread_segments = 0;
        data.story_unread = false;
        data.story_live = false;
        let posted = serde_json::json!({
            "total_count": 1,
            "stories": [ {
                "id": 4,
                "date": 1_700_000_000,
                "content": { "@type": "storyContentPhoto" }
            } ]
        });
        apply_posted_stories(&mut data, &posted);
        assert!(!data.stories.is_empty(), "网格里有历史动态");
        assert!(!data.shows_story_ring(), "但没有活跃动态，不能画环");

        // 活跃动态清空：环的状态全部归零（不能留上一次的分段 / 未读 / 直播）。
        apply_active_stories(
            &mut data,
            &serde_json::json!({
                "max_read_story_id": 0,
                "stories": [ { "story_id": 9 } ]
            }),
        );
        assert!(data.shows_story_ring(), "有活跃动态才画环");
        apply_active_stories(
            &mut data,
            &serde_json::json!({ "max_read_story_id": 0, "stories": [] }),
        );
        assert!(!data.shows_story_ring(), "活跃动态清空后环要消失");
        assert_eq!(data.story_segments, 0);
        assert_eq!(data.story_unread_segments, 0);
        assert!(!data.story_live);
        assert!(!data.deleted);
    }

    /// 已注销账号一律不画环（没有可看的动态）。
    #[test]
    fn deleted_account_never_draws_the_ring() {
        let mut data = for_chat(&chat(42, "林晚", ChatKind::Private));
        apply_active_stories(
            &mut data,
            &serde_json::json!({
                "max_read_story_id": 0,
                "stories": [ { "story_id": 9 } ]
            }),
        );
        assert!(data.shows_story_ring());
        data.deleted = true;
        assert!(!data.shows_story_ring());
    }

    #[test]
    fn apply_members_and_common_chats_fill_tabs() {
        let mut data = for_chat(&chat(1002, "设计组", ChatKind::Group));
        let members = serde_json::json!({
            "members": [
                { "member_id": { "user_id": 7 } },
                { "member_id": { "user_id": 8 } }
            ]
        });
        apply_members(&mut data, &members);
        assert_eq!(data.member_ids, vec![7, 8]);
        let chats = serde_json::json!({
            "chats": [ { "id": -1001, "title": "共同群", "type": { "@type": "chatTypeSupergroup", "is_channel": false } } ]
        });
        apply_common_chats(&mut data, &chats, |_| None);
        assert_eq!(data.common_groups.len(), 1);
        assert_eq!(data.common_groups[0].title, "共同群");
        assert_eq!(data.common_groups[0].chat_id, Some(-1001));
    }

    #[test]
    fn member_rows_keep_deleted_account_flag() {
        let mut data = for_chat(&chat(1002, "设计组", ChatKind::Group));
        apply_members(
            &mut data,
            &serde_json::json!({
                "members": [
                    { "member_id": { "user_id": 7 } },
                    { "member_id": { "user_id": 8 } }
                ]
            }),
        );
        let mut users = std::collections::HashMap::new();
        users.insert(
            7,
            UserInfo {
                id: 7,
                deleted: true,
                ..Default::default()
            },
        );
        users.insert(
            8,
            UserInfo {
                id: 8,
                first_name: "Alice".to_owned(),
                ..Default::default()
            },
        );
        let rows = rebuild_member_rows(&data, &users);
        assert!(rows[0].deleted, "已删除账户成员必须保留删除标记");
        assert!(!rows[1].deleted, "普通成员不能误画幽灵头像");
    }

    #[test]
    fn common_groups_resolve_chat_ids_from_local_snapshots() {
        // TDLib 1.8.70 的 getGroupsInCommon 只回 Chats{total_count, chat_ids}：
        let mut data = for_contact(&crate::store::models::ContactItem {
            id: 42,
            deleted: false,
            name: "测试用户".to_owned(),
            username: None,
            accent: 3,
            online: false,
            is_mutual_contact: false,
            status: String::new(),
            photo: None,
        });
        data.common_groups.clear();
        data.common_group_ids.clear();
        data.common_group_count = 0;
        data.common_groups_loading = true;
        let response = serde_json::json!({
            "@type": "chats",
            "total_count": 2,
            "chat_ids": [-1001, -1002]
        });
        let known = GroupRow {
            title: "共同群".to_owned(),
            members: 0,
            accent: 1,
            photo: None,
            chat_id: Some(-1001),
        };
        apply_common_chats(&mut data, &response, |id| {
            (id == -1001).then(|| known.clone())
        });
        assert_eq!(data.common_group_ids, vec![-1001, -1002]);
        assert_eq!(data.common_groups.len(), 1, "缺快照的 id 先跳过");
        assert_eq!(data.common_groups[0].chat_id, Some(-1001));
        assert_eq!(data.common_group_count, 2);
        assert!(!data.common_groups_loading, "回包要收敛加载态");
        // getChat 补齐后按服务端顺序重建（顺序不能由到达顺序决定）。
        rebuild_common_groups(&mut data, |id| {
            Some(GroupRow {
                title: format!("群 {id}"),
                members: 0,
                accent: 2,
                photo: None,
                chat_id: Some(id),
            })
        });
        assert_eq!(data.common_groups.len(), 2);
        assert_eq!(data.common_groups[0].chat_id, Some(-1001));
        assert_eq!(data.common_groups[1].chat_id, Some(-1002));
    }

    #[test]
    fn developer_id_gets_role_badge_on_profile() {
        let mut item = chat(42, "开发者", ChatKind::Private);
        item.user_id = Some(5_895_998_976);
        let data = for_chat(&item);
        assert_eq!(data.role_badge, Some(RoleBadgeKind::Developer));
    }

    #[test]
    fn count_keys_map_to_shared_media_tabs() {
        for (key, tab) in [
            ("photo", ProfileTabKey::Media),
            ("document", ProfileTabKey::Files),
            ("url", ProfileTabKey::Links),
            ("audio", ProfileTabKey::Music),
            ("voice", ProfileTabKey::Voice),
            ("animation", ProfileTabKey::Gifs),
        ] {
            assert_eq!(ProfileTabKey::from_count_key(key), Some(tab));
        }
        assert_eq!(ProfileTabKey::from_count_key("unknown"), None);
    }

    #[test]
    fn server_counts_make_shared_media_tabs_appear() {
        let mut data = for_chat(&chat(-1001, "频道", ChatKind::Channel));
        // 真实频道本地没有消息：清掉示例内容，标签只能靠服务端计数出现。
        data.media.clear();
        data.files.clear();
        data.links.clear();
        data.music.clear();
        data.voice.clear();
        rebuild_tabs(&mut data);
        assert!(!data.tabs.iter().any(|tab| tab.key == ProfileTabKey::Media));
        assert!(!data.tabs.iter().any(|tab| tab.key == ProfileTabKey::Links));

        // 打开资料页时 6 路计数在飞：页面要画加载行。
        data.counts_waiting = 6;
        assert!(data.counts_pending());

        // searchChatMessages 的 total_count 回来：标签出现，角标用服务端数字。
        apply_tab_count(&mut data, "photo", 37);
        apply_tab_count(&mut data, "url", 3);
        let media = data
            .tabs
            .iter()
            .find(|tab| tab.key == ProfileTabKey::Media)
            .expect("服务端计数 > 0 时共享媒体标签必须出现");
        assert_eq!(media.count, 37);
        assert!(data.tabs.iter().any(|tab| tab.key == ProfileTabKey::Links));

        // 服务端说 0：该标签不出现（条件 = 计数 > 0 或本地内容非空）。
        apply_tab_count(&mut data, "voice", 0);
        assert!(!data.tabs.iter().any(|tab| tab.key == ProfileTabKey::Voice));

        // 失败同样收敛在飞数量，不会一直转圈。
        for _ in 0..3 {
            note_count_failed(&mut data);
        }
        assert!(!data.counts_pending());
        assert!(!data.tabs.is_empty());
    }

    #[test]
    fn own_profile_never_gets_shared_media_tabs() {
        // 自己的资料页只有 动态 / 礼物 / 归档动态。
        let mut data = for_self(&mock_user(), None, None);
        apply_tab_count(&mut data, "photo", 99);
        apply_tab_count(&mut data, "document", 99);
        for tab in &data.tabs {
            assert!(
                matches!(
                    tab.key,
                    ProfileTabKey::Stories | ProfileTabKey::Gifts | ProfileTabKey::Archived
                ),
                "自资料页不应出现共享媒体标签: {:?}",
                tab.key
            );
        }
    }

    /// 资料页已用会话行里的 small 头像上屏（本地完整、贴图已缓存）；完整资料给的
    /// chatPhoto 更大档还没下载完：不能覆盖，否则首帧会退回 minithumbnail / 首字母。
    #[test]
    fn pending_full_profile_photo_keeps_ready_avatar() {
        let mut existing = Some(AvatarPhoto {
            id: 0,
            mini: None,
            file_id: 111,
            local_path: Some(std::path::PathBuf::from("C:/avatars/small-111.jpg")),
        });
        merge_profile_photo(
            &mut existing,
            AvatarPhoto {
                id: 0,
                mini: Some(vec![1, 2, 3]),
                file_id: 222,
                local_path: None,
            },
        );
        let kept = existing.expect("保留已上屏头像");
        assert_eq!(kept.file_id, 111, "未下载完成的新头像不能替换已上屏头像");
        assert!(kept.local_path.is_some());
        assert_eq!(
            kept.mini,
            Some(vec![1, 2, 3]),
            "当前缺 mini 时补上新的 minithumbnail 作为稳定占位"
        );
    }

    /// 新头像文件已下载完成（更高清档）才允许升级，避免一直停在低清档。
    #[test]
    fn downloaded_full_profile_photo_upgrades_avatar() {
        let mut existing = Some(AvatarPhoto {
            id: 0,
            mini: None,
            file_id: 111,
            local_path: None,
        });
        merge_profile_photo(
            &mut existing,
            AvatarPhoto {
                id: 0,
                mini: None,
                file_id: 222,
                local_path: Some(std::path::PathBuf::from("C:/avatars/big-222.jpg")),
            },
        );
        assert_eq!(existing.map(|photo| photo.file_id), Some(222));
    }

    /// 首次打开没有会话行头像兜底（例如从搜索进入）：直接采用资料接口给的头像。
    #[test]
    fn missing_avatar_adopts_first_profile_photo() {
        let mut existing = None;
        merge_profile_photo(
            &mut existing,
            AvatarPhoto {
                id: 0,
                mini: None,
                file_id: 333,
                local_path: None,
            },
        );
        assert_eq!(existing.map(|photo| photo.file_id), Some(333));
    }

    /// getMe / getUserProfilePhotos 的回复也要走合并优先级（真实链路接线路由）。
    #[test]
    fn profile_photos_reply_does_not_replace_ready_avatar() {
        let mut data = for_chat(&chat(42, "林晚", ChatKind::Private));
        data.photo = Some(AvatarPhoto {
            id: 0,
            mini: None,
            file_id: 111,
            local_path: Some(std::path::PathBuf::from("C:/avatars/small-111.jpg")),
        });
        let photos = serde_json::json!({
            "photos": [{
                "id": "9",
                "small": { "id": 901, "size": 1024, "expected_size": 1024,
                           "local": { "path": "", "is_downloading_completed": false },
                           "remote": { "id": "r1", "unique_id": "u1" } },
                "big": { "id": 902, "size": 4096, "expected_size": 4096,
                         "local": { "path": "", "is_downloading_completed": false },
                         "remote": { "id": "r2", "unique_id": "u2" } }
            }]
        });
        apply_profile_photos(&mut data, &photos);
        assert_eq!(
            data.photo.as_ref().map(|photo| photo.file_id),
            Some(111),
            "资料相册回复未下载完成时不能顶掉已上屏头像"
        );
    }

    /// 拉黑状态（userFullInfo.block_list）：null / 缺省 = 未屏蔽，对象 = 已屏蔽。
    #[test]
    fn user_full_block_list_updates_blocked() {
        let mut data = for_chat(&chat(1003, "联系人", ChatKind::Private));
        assert!(!data.blocked);
        apply_user_full(
            &mut data,
            &serde_json::json!({
                "@type": "userFullInfo",
                "block_list": { "@type": "blockListMain" }
            }),
        );
        assert!(data.blocked, "block_list 非空 = 已屏蔽");
        apply_user_full(
            &mut data,
            &serde_json::json!({ "@type": "userFullInfo", "block_list": null }),
        );
        assert!(!data.blocked, "block_list: null = 未屏蔽");
    }

    /// chat 级字段（保护内容 / 资料页背景 emoji）：for_chat 带上；
    /// 联系人列表进入（无 chat 对象）时由 createPrivateChat 回复补上。
    #[test]
    fn chat_profile_fields_sync_protected_content_and_background() {
        let mut item = chat(1003, "联系人", ChatKind::Private);
        item.has_protected_content = true;
        item.profile_background_emoji = Some(42);
        // for_chat：保护内容随 chat 对象带进资料页（频道示例数据不会覆盖 protected）。
        let mut channel = chat(1004, "频道", ChatKind::Channel);
        channel.has_protected_content = true;
        assert!(
            for_chat(&channel).protected_content,
            "for_chat 应带上 chat.has_protected_content"
        );

        let mut contact_data = for_contact(&mock_contacts()[0]);
        assert!(!contact_data.protected_content);
        apply_chat_profile_fields(&mut contact_data, &item);
        assert_eq!(contact_data.chat_id, Some(1003));
        assert!(contact_data.protected_content);
        assert_eq!(contact_data.profile_background_emoji, Some(42));
    }

    /// updateUser 整份快照：强调色 / 联系人标记 / 资料页背景 emoji 原地刷新。
    #[test]
    fn apply_user_syncs_accent_contact_and_profile_background() {
        let mut data = for_chat(&chat(1003, "联系人", ChatKind::Private));
        let user = crate::store::models::UserInfo {
            id: data.id,
            first_name: "A".to_owned(),
            accent: 5,
            is_contact: true,
            profile_background_emoji: Some(9),
            ..crate::store::models::UserInfo::default()
        };
        apply_user(&mut data, &user);
        assert_eq!(data.accent, 5);
        assert!(data.is_contact);
        assert_eq!(data.profile_background_emoji, Some(9));
    }

    /// bot 会话在 TDLib 里是 `chatTypePrivate`：`for_chat` 先给 User，updateUser 的
    /// `userTypeBot` 必须把资料页种类纠正成 Bot，否则「打开 Mini App」按钮画得出来
    /// 却被 `open_miniapp` 当成非机器人页拒绝（弹「只有机器人资料页有入口」）。
    #[test]
    fn apply_user_marks_bot_profile_kind() {
        let mut data = for_chat(&chat(1007, "示例机器人", ChatKind::Private));
        assert_eq!(data.kind, ProfileKind::User);
        assert!(data.bot.is_none(), "私聊分支先不带 bot 区块");
        let user = crate::store::models::UserInfo {
            id: data.id,
            first_name: "示例机器人".to_owned(),
            is_bot: true,
            has_main_web_app: true,
            ..crate::store::models::UserInfo::default()
        };
        apply_user(&mut data, &user);
        assert_eq!(data.kind, ProfileKind::Bot);
        let bot = data.bot.as_ref().expect("bot 区块应补出来");
        assert!(bot.has_main_web_app, "有主 Mini App 才画打开按钮");
    }

    /// full info 的 `bot_info` 也可能早于 updateUser 到达：同样要纠正种类。
    #[test]
    fn user_full_bot_info_marks_profile_bot_kind() {
        let mut data = for_chat(&chat(1007, "示例机器人", ChatKind::Private));
        apply_user_full(
            &mut data,
            &serde_json::json!({ "bot_info": { "short_description": "示例机器人" } }),
        );
        assert_eq!(data.kind, ProfileKind::Bot);
        let bot = data.bot.as_ref().expect("bot 区块应存在");
        assert_eq!(bot.short_description, "示例机器人");
    }
}
