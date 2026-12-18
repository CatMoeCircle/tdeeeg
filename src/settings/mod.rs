//! 客户端设置状态。
//!
//! 模块划分：`appearance` / `account` / `security` / `storage` / `wallet` / `net` / `ai`
//! 七个扩展子模块分别由对应的设置页维护（页面只改自己的子结构），`mod.rs` 保留公共枚举
//! 与外观扁平字段、各页 mock 列表。
//!
//! 覆盖：外观（主题/背景/分组样式/聊天列表/导航头像位置）以及编辑资料、通知、隐私、
//! 存储、代理、语言、AI、翻译、高级、文件夹、设备、钱包等二级页的本地状态（后三者为 mock 列表）。
//! 持久化：本地 JSON（src/settings/persist.rs 的 settings.json），防抖自动保存 + 开发者页导出/导入。

use crate::paint::Rgb;

/// 枚举档位文案：有语言包 key 就按语言包取，没有就交 `tr_own`（语言包 / 自有文案表）。
///
/// 这些枚举的 `label()` 必须保持返回中文原文（非 UI 线程也读、要 `&'static str`），
/// 渲染处改用 `label_text()`。
fn localized(key: Option<&'static str>, own: &'static str) -> String {
    match key {
        Some(key) => crate::i18n::tr(key, own),
        None => crate::i18n::tr_own(own),
    }
}

pub mod account;
pub mod account_scope;
pub mod ai;
pub mod appearance;
pub mod auto_download;
pub mod emoji;
pub mod net;
pub mod persist;
pub mod security;
pub mod server;
pub mod storage;
pub mod wallet;

pub use account_scope::{AccountSettings, ACCOUNT_SETTINGS_FILE};
pub use emoji::EmojiPreferences;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ThemeMode {
    Light,
    Dark,
    /// 默认跟随系统
    #[default]
    System,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "浅色",
            Self::Dark => "深色",
            Self::System => "跟随系统",
        }
    }

    /// 语言包 key（没有对应条目的档位返回 None，渲染处退回 `tr_own(label())`）。
    ///
    /// 只有「深色」在 `assets/locales` 里有同义条目（ThemeDark）；浅色 / 跟随系统
    /// 的外观页没有这两个文案，只能走 `assets/locales` 层。
    pub fn label_key(self) -> Option<&'static str> {
        match self {
            Self::Light => None,
            Self::Dark => Some("ThemeDark"),
            Self::System => None,
        }
    }

    /// 当前语言下的文案（渲染处直接用这个，`label()` 只留作非 UI 兜底）。
    pub fn label_text(self) -> String {
        localized(self.label_key(), self.label())
    }
}

/// 聊天区背景。
///
/// 当前客户端支持纯色、渐变、本地自定义图片与内容区默认底色，
/// 顺序和色值取自 docs/spec-settings-appearance.md 第 4 节。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Wallpaper {
    /// 默认：跟随主题内容区底色
    #[default]
    Default,
    /// 白 #ffffff
    White,
    /// 雾 #f5f5f5
    Fog,
    /// 银 #f0f0f0
    Silver,
    /// 天蓝 #e6f0ff
    Sky,
    /// 奶油 #fff5cd
    Cream,
    /// 薄荷 #edff81
    Mint,
    /// 渐变：Telegram 蓝 #2aabee -> #1a87bf
    GradientBlue,
    /// 渐变：深空 #1e293b -> #0f172a
    GradientNight,
    /// 渐变：暖沙 #f5e7c8 -> #d9b382
    GradientSand,
    /// 渐变：午夜绿 #12261f -> #1e293b
    GradientForest,
    /// 自定义图片（文件路径见 `Settings::wallpaper_image`）
    Image,
    /// 自定义视频（MP4，路径见 `Settings::wallpaper_video`）
    Video,
}

impl Wallpaper {
    pub fn is_gradient(self) -> bool {
        matches!(
            self,
            Self::GradientBlue | Self::GradientNight | Self::GradientSand | Self::GradientForest
        )
    }

    /// (上, 下) 两个颜色；纯色的两色相同。Default 返回透明，由绘制层补主题底色。
    pub fn colors(self) -> (Rgb, Rgb) {
        let rgb = |v: u32| Rgb::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        match self {
            Self::Default => (Rgb::transparent(), Rgb::transparent()),
            Self::White => (rgb(0xffffff), rgb(0xffffff)),
            Self::Fog => (rgb(0xf5f5f5), rgb(0xf5f5f5)),
            Self::Silver => (rgb(0xf0f0f0), rgb(0xf0f0f0)),
            Self::Sky => (rgb(0xe6f0ff), rgb(0xe6f0ff)),
            Self::Cream => (rgb(0xfff5cd), rgb(0xfff5cd)),
            Self::Mint => (rgb(0xedff81), rgb(0xedff81)),
            Self::GradientBlue => (rgb(0x2aabee), rgb(0x1a87bf)),
            Self::GradientNight => (rgb(0x1e293b), rgb(0x0f172a)),
            Self::GradientSand => (rgb(0xf5e7c8), rgb(0xd9b382)),
            Self::GradientForest => (rgb(0x12261f), rgb(0x1e293b)),
            // 图片/视频壁纸的颜色由贴图决定，这里没有可返回的纯色；绘制层先看路径字段
            Self::Image | Self::Video => (Rgb::transparent(), Rgb::transparent()),
        }
    }
}

/// 页面底色预设（对照 主题页「背景色」6 档；默认值保持原有白/深灰基线）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum PageBackground {
    /// 默认（白 / 深灰，跟随原有基线）
    #[default]
    Default,
    /// 纯白 #ffffff / #111111
    Pure,
    /// 雾灰 #f5f5f5 / #1e293b
    Fog,
    /// 石板 #f1f5f9 / #1e293b
    Slate,
    /// 天蓝 #f0f7ff / #0f172a
    BlueGray,
    /// 暖沙 #fafaf9 / #1c1917
    Warm,
    /// 锌灰 #fafafa / #27272a
    Zinc,
}

impl PageBackground {
    pub fn all() -> &'static [PageBackground] {
        &[
            Self::Default,
            Self::Pure,
            Self::Fog,
            Self::Slate,
            Self::BlueGray,
            Self::Warm,
            Self::Zinc,
        ]
    }

    /// (浅色, 深色) 两套底色；Default 返回 (None, None)，表示走主题默认。
    pub fn colors(self) -> (Option<Rgb>, Option<Rgb>) {
        let (light, dark): (u32, u32) = match self {
            Self::Default => return (None, None),
            Self::Pure => (0xffffff, 0x111111),
            Self::Fog => (0xf5f5f5, 0x1e293b),
            Self::Slate => (0xf1f5f9, 0x1e293b),
            Self::BlueGray => (0xf0f7ff, 0x0f172a),
            Self::Warm => (0xfafaf9, 0x1c1917),
            Self::Zinc => (0xfafafa, 0x27272a),
        };
        let rgb = |v: u32| Rgb::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        (Some(rgb(light)), Some(rgb(dark)))
    }
}

/// 主题页的 12 个预设主题色（308-321，顺序一致）。
pub const ACCENT_PRESETS: [Rgb; 12] = [
    Rgb::from_rgb(0x2a, 0xab, 0xee),
    Rgb::from_rgb(0x3b, 0x82, 0xf6),
    Rgb::from_rgb(0x25, 0x63, 0xeb),
    Rgb::from_rgb(0x4f, 0x46, 0xe5),
    Rgb::from_rgb(0x7c, 0x3a, 0xed),
    Rgb::from_rgb(0xdb, 0x27, 0x77),
    Rgb::from_rgb(0xe1, 0x1d, 0x48),
    Rgb::from_rgb(0xea, 0x58, 0x0c),
    Rgb::from_rgb(0x16, 0xa3, 0x4a),
    Rgb::from_rgb(0x0d, 0x94, 0x88),
    Rgb::from_rgb(0x08, 0x91, 0xb2),
    Rgb::from_rgb(0x11, 0x18, 0x27),
];

/// 分组列表样式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum FolderStyle {
    /// 玻璃胶囊（默认 soft）
    #[default]
    Soft,
    /// 圆角标签块
    Tabs,
    /// 实心胶囊
    Pills,
    /// 纯文字
    Text,
}

impl FolderStyle {
    pub fn label(self) -> &'static str {
        match self {
            Self::Soft => "柔和",
            Self::Tabs => "标签",
            Self::Pills => "胶囊",
            Self::Text => "文字",
        }
    }

    /// 语言包 key（Soft / Pills 在 `assets/locales` 里没有同义条目 → None）。
    pub fn label_key(self) -> Option<&'static str> {
        match self {
            Self::Soft | Self::Pills => None,
            Self::Tabs => Some("TopicsLayoutTabs"),
            Self::Text => Some("ArticleText"),
        }
    }

    /// 当前语言下的文案（渲染处直接用这个）。
    pub fn label_text(self) -> String {
        localized(self.label_key(), self.label())
    }

    pub fn all() -> &'static [FolderStyle] {
        &[Self::Soft, Self::Tabs, Self::Pills, Self::Text]
    }

    pub fn from_index(index: usize) -> Self {
        *Self::all().get(index).unwrap_or(&Self::Soft)
    }

    pub fn index(self) -> usize {
        Self::all().iter().position(|s| *s == self).unwrap_or(0)
    }
}

/// 加载指示器样式（settings.loadingStyle，默认 ring2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum LoadingStyle {
    #[default]
    Ring2,
    Squircle,
    Square,
    Reuleaux,
    Infinity,
    Trefoil,
}

impl LoadingStyle {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ring2 => "圆环",
            Self::Squircle => "方圆",
            Self::Square => "方框",
            Self::Reuleaux => "三角圆",
            Self::Infinity => "无限",
            Self::Trefoil => "三叶",
        }
    }

    pub fn all() -> &'static [LoadingStyle] {
        &[
            Self::Ring2,
            Self::Squircle,
            Self::Square,
            Self::Reuleaux,
            Self::Infinity,
            Self::Trefoil,
        ]
    }
}

/// 归档入口位置（chatList.archivePosition，默认 sidebar）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ArchivePosition {
    /// 全部对话列表顶部
    Top,
    /// 侧边导航栏（默认）
    #[default]
    Sidebar,
    /// 隐藏
    Hidden,
}

impl ArchivePosition {
    pub fn label(self) -> &'static str {
        match self {
            Self::Top => "全部对话",
            Self::Sidebar => "侧边栏",
            Self::Hidden => "隐藏",
        }
    }

    /// 语言包 key（Top 只有 `assets/locales` 文案 → None）。
    pub fn label_key(self) -> Option<&'static str> {
        match self {
            Self::Top => None,
            Self::Sidebar => Some("TopicsSidebar"),
            Self::Hidden => Some("Hide"),
        }
    }

    /// 当前语言下的文案（渲染处直接用这个）。
    pub fn label_text(self) -> String {
        localized(self.label_key(), self.label())
    }

    pub fn all() -> &'static [ArchivePosition] {
        &[Self::Top, Self::Sidebar, Self::Hidden]
    }

    /// 手机单栏（底部导航）没有侧边栏：选项收敛为「对话列表 / 隐藏」。
    pub fn options_for_layout(narrow: bool) -> &'static [ArchivePosition] {
        if narrow {
            &[Self::Top, Self::Hidden]
        } else {
            Self::all()
        }
    }

    /// 实际生效位置：窄屏布局下旧的「侧边栏」配置降级为对话列表（下拉露出），
    /// 不把用户已有的归档入口隐藏掉。
    pub fn effective_for_layout(self, narrow: bool) -> Self {
        if narrow && self == Self::Sidebar {
            Self::Top
        } else {
            self
        }
    }
}

/// 客户端设置（子集）。
///
/// 分组原则：外观相关平铺在顶层（主题 / 窗口层直接读取这些字段）；
/// 其余设置页各有一份子结构，页面只读写自己的子结构，避免字段名互相打架。
/// 多账户运行策略：所有账户常驻在线，或只保持当前账户在线。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountMode {
    AllAccounts,
    CurrentOnly,
}

impl Default for AccountMode {
    fn default() -> Self {
        Self::CurrentOnly
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MusicRepeatMode {
    #[default]
    None,
    One,
    All,
    Shuffle,
}

impl Settings {
    /// 右键菜单是否显示「复制原始 JSON」调试项。
    ///
    /// 开发者选项只在 debug 构建存在（H8），release 恒为 false——调用方不用再关心 cfg。
    pub fn debug_copy_json(&self) -> bool {
        #[cfg(debug_assertions)]
        {
            self.net_extra.dev_copy_json
        }
        #[cfg(not(debug_assertions))]
        {
            false
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeMode,
    /// 主题色（settings.accentColorLight/Dark，默认 #2aabee；深色模式由 theme::brand 自动提亮）
    #[serde(with = "crate::settings::persist::color")]
    pub accent: Rgb,
    /// 页面底色预设（主题二级页的「背景色」）
    pub page_bg: PageBackground,
    pub wallpaper: Wallpaper,
    /// 自定义图片壁纸的文件路径；`wallpaper == Wallpaper::Image` 时使用。
    /// 随本地配置持久化（见 src/settings/persist.rs）。
    pub wallpaper_image: Option<std::path::PathBuf>,
    /// 自定义视频壁纸（MP4）的文件路径；`wallpaper == Wallpaper::Video` 时使用。
    pub wallpaper_video: Option<std::path::PathBuf>,
    /// 壁纸铺满整个内容区（chatWallpaperFullScreen，默认 true）
    pub wallpaper_fullscreen: bool,
    /// 壁纸遮罩不透明度 0..=100（chatWallpaperOverlayOpacity，默认 68）
    pub wallpaper_overlay: u8,
    pub folder_style: FolderStyle,
    /// 头像圆角百分比：0 = 方形，100 = 圆形（默认 100）
    pub avatar_radius: u8,
    pub show_sender_mini_avatar: bool,
    pub unread_99_plus: bool,
    pub show_folder_icons: bool,
    pub show_folder_unread: bool,
    /// 导航栏头像位置：
    /// false = default（头像在侧边导航栏顶部），true = titlebar（头像在窗口标题栏）。
    /// 字段名保持 `avatar_in_titlebar` 以兼容已落盘的 settings.json。
    pub avatar_in_titlebar: bool,
    /// 加载指示器样式
    pub loading_style: LoadingStyle,
    /// 归档入口位置
    pub archive_position: ArchivePosition,
    /// 音乐播放器音量（0..=1），跨会话保存。
    pub music_volume: f32,
    /// 音乐播放器循环模式，跨会话保存。
    pub music_repeat: MusicRepeatMode,

    // ── 其余设置页（编辑资料 / 通知 / 隐私 / 存储 / 设备 / 代理 / 语言 / AI / 翻译 / 高级）──
    pub profile: ProfileSettings,
    pub notifications: NotificationSettings,
    #[serde(skip)]
    pub privacy: PrivacySettings,
    pub storage: StorageSettings,
    pub proxy: ProxySettings,
    pub language: LanguageSettings,
    pub ai: AiSettings,
    pub translate: TranslateSettings,
    pub advanced: AdvancedSettings,
    /// 同时登录所有账户 / 只登录当前账户。
    pub account_mode: AccountMode,

    /// emoji 最近使用 / 肤色（账户级，随 account.json 持久化，见 settings::emoji）。
    pub emoji: EmojiPreferences,

    // ── 列表类 mock 数据（文件夹 / 设备 / 钱包流水）──
    #[serde(skip)]
    pub folders: Vec<FolderEntry>,
    pub folder_seq: usize,
    #[serde(skip)]
    pub devices: Vec<DeviceSession>,
    #[serde(skip)]
    pub wallet: WalletSettings,

    // ── 各设置页的扩展状态（完整选项；每页只读写自己的一份）──
    pub appearance_extra: appearance::AppearanceExtra,
    pub account_extra: account::AccountExtra,
    pub security_extra: security::SecurityExtra,
    pub storage_extra: storage::StorageExtra,
    pub wallet_extra: wallet::WalletExtra,
    pub net_extra: net::NetExtra,
    pub ai_extra: ai::AiExtra,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            accent: crate::theme::DEFAULT_ACCENT_RGB,
            page_bg: PageBackground::Default,
            wallpaper: Wallpaper::Default,
            wallpaper_image: None,
            wallpaper_video: None,
            wallpaper_fullscreen: true,
            wallpaper_overlay: 68,
            folder_style: FolderStyle::Soft,
            avatar_radius: 100,
            show_sender_mini_avatar: false,
            unread_99_plus: false,
            show_folder_icons: true,
            show_folder_unread: true,
            avatar_in_titlebar: false,
            loading_style: LoadingStyle::Ring2,
            archive_position: ArchivePosition::Sidebar,
            music_volume: 0.8,
            music_repeat: MusicRepeatMode::None,
            profile: ProfileSettings::default(),
            notifications: NotificationSettings::default(),
            privacy: PrivacySettings::default(),
            storage: StorageSettings::default(),
            proxy: ProxySettings::default(),
            language: LanguageSettings::default(),
            ai: AiSettings::default(),
            translate: TranslateSettings::default(),
            advanced: AdvancedSettings::default(),
            account_mode: AccountMode::CurrentOnly,
            emoji: EmojiPreferences::default(),
            folders: FolderEntry::empty_list(),
            folder_seq: 2,
            devices: DeviceSession::empty_list(),
            wallet: WalletSettings::default(),
            appearance_extra: appearance::AppearanceExtra::default(),
            account_extra: account::AccountExtra::default(),
            security_extra: security::SecurityExtra::default(),
            storage_extra: storage::StorageExtra::default(),
            wallet_extra: wallet::WalletExtra::default(),
            net_extra: net::NetExtra::default(),
            ai_extra: ai::AiExtra::default(),
        }
    }
}

// ══════════════════════════════════════════════════════════════
// 其余设置页的状态类型（编辑资料 / 通知 / 隐私 / 存储 / 设备 /
// 代理 / 语言 / AI / 翻译 / 高级 / 文件夹 / 钱包）
// ══════════════════════════════════════════════════════════════

/// 隐私可见性（「所有人 / 联系人 / 无人」三段控件）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Visibility {
    #[default]
    Everyone,
    Contacts,
    Nobody,
}

impl Visibility {
    pub fn label(self) -> &'static str {
        match self {
            Self::Everyone => "所有人",
            Self::Contacts => "联系人",
            Self::Nobody => "无人",
        }
    }
    /// 语言包 key。
    ///
    /// - 所有人 → LastSeenEverybody（Everybody）；
    /// - 联系人 → AttachContact（Contact）；
    /// - 无人 → 只有 LastSeenNobody（`不允许任何人`），语义与中文原文不符，返回 None
    /// 交给 语言包层（也没有 → 需要自有文案表条目）。
    pub fn label_key(self) -> Option<&'static str> {
        match self {
            Self::Everyone => Some("LastSeenEverybody"),
            Self::Contacts => Some("AttachContact"),
            Self::Nobody => None,
        }
    }

    /// 当前语言下的文案（渲染处直接用这个）。
    pub fn label_text(self) -> String {
        localized(self.label_key(), self.label())
    }

    pub fn all() -> &'static [Visibility] {
        &[Self::Everyone, Self::Contacts, Self::Nobody]
    }
    pub fn index(self) -> usize {
        Self::all().iter().position(|v| *v == self).unwrap_or(0)
    }
    pub fn from_index(index: usize) -> Self {
        *Self::all().get(index).unwrap_or(&Self::Everyone)
    }
}

/// 消息自动删除周期（隐私页）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum AutoDelete {
    #[default]
    Off,
    Day,
    Week,
    Month,
}

impl AutoDelete {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "关闭",
            Self::Day => "1 天",
            Self::Week => "1 周",
            Self::Month => "1 个月",
        }
    }
    /// 语言包 key（只有「关闭」有同义条目；1 天 / 1 周 / 1 个月 没有）。
    pub fn label_key(self) -> Option<&'static str> {
        match self {
            Self::Off => Some("ShortMessageLifetimeForever"),
            Self::Day | Self::Week | Self::Month => None,
        }
    }

    /// 当前语言下的文案（渲染处直接用这个）。
    pub fn label_text(self) -> String {
        localized(self.label_key(), self.label())
    }

    pub fn all() -> &'static [AutoDelete] {
        &[Self::Off, Self::Day, Self::Week, Self::Month]
    }
    pub fn index(self) -> usize {
        Self::all().iter().position(|v| *v == self).unwrap_or(0)
    }
    pub fn from_index(index: usize) -> Self {
        *Self::all().get(index).unwrap_or(&Self::Off)
    }
}

/// 编辑资料页。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProfileSettings {
    pub first_name: String,
    pub last_name: String,
    pub username: String,
    pub bio: String,
    pub phone: String,
}

impl Default for ProfileSettings {
    fn default() -> Self {
        Self {
            first_name: String::new(),
            last_name: String::new(),
            username: String::new(),
            bio: String::new(),
            phone: String::new(),
        }
    }
}

/// 通知和声音页。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    pub desktop: bool,
    /// 是否显示消息预览（通知预览卡 / 通知内容共用）
    pub preview: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            desktop: true,
            preview: true,
        }
    }
}

/// 被屏蔽用户（隐私页 mock）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct BlockedUser {
    /// 用户 id 或频道 chat id（is_chat 区分）。
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub is_chat: bool,
    pub name: String,
    #[serde(default)]
    pub username: String,
    /// 头像照片（隐私列表每次从 users / chats 缓存投影时重填，不落盘）。
    #[serde(skip)]
    pub photo: Option<crate::store::models::AvatarPhoto>,
    /// 无照片时的头像底色（TDLib 资料强调色，不落盘）。
    #[serde(skip)]
    pub accent: u8,
}

impl BlockedUser {
    /// 兼容旧 UI 的简洁构造入口；真实 id / username 由 TDLib 后续填充。
    pub fn new(name: String) -> Self {
        Self {
            name,
            ..Self::default()
        }
    }
}

/// 隐私和安全页。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PrivacySettings {
    pub phone_visibility: Visibility,
    pub last_seen: Visibility,
    pub profile_photo: Visibility,
    pub forward: Visibility,
    pub group_invite: Visibility,
    pub two_step: bool,
    pub auto_delete: AutoDelete,
    pub blocked_users: Vec<BlockedUser>,
    /// 服务端 total_count（列表只取前 100 条）。
    #[serde(skip)]
    pub blocked_total: i32,
}

impl Default for PrivacySettings {
    fn default() -> Self {
        Self {
            phone_visibility: Visibility::Everyone,
            last_seen: Visibility::Everyone,
            profile_photo: Visibility::Everyone,
            forward: Visibility::Everyone,
            group_invite: Visibility::Everyone,
            two_step: false,
            auto_delete: AutoDelete::Off,
            blocked_users: Vec::new(),
            blocked_total: 0,
        }
    }
}

/// 数据和存储页（自动媒体下载 + 本地缓存）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StorageSettings {
    pub auto_photo_private: bool,
    pub auto_video_private: bool,
    pub auto_file_private: bool,
    pub auto_photo_groups: bool,
    pub auto_video_groups: bool,
    pub auto_file_groups: bool,
    pub auto_photo_channels: bool,
    pub auto_video_channels: bool,
    pub auto_file_channels: bool,
    /// 自动下载体积上限档位（10/50/100/500 MB/无限制）
    pub limit_index: usize,
}

impl Default for StorageSettings {
    fn default() -> Self {
        Self {
            auto_photo_private: true,
            auto_video_private: true,
            auto_file_private: false,
            auto_photo_groups: true,
            auto_video_groups: false,
            auto_file_groups: false,
            auto_photo_channels: true,
            auto_video_channels: false,
            auto_file_channels: false,
            limit_index: 2,
        }
    }
}

impl StorageSettings {
    /// 自动下载体积上限档位原文（数字档位不翻译，末档是中文占位）。
    pub fn limits() -> &'static [&'static str] {
        &["10 MB", "50 MB", "100 MB", "500 MB", "无限制"]
    }

    /// 渲染用的档位文案：数字档位原样，末档按语言取（NoLimit = 无限制 / No limit）。
    pub fn limits_text() -> Vec<String> {
        Self::limits()
            .iter()
            .map(|label| crate::i18n::tr_own(label))
            .collect()
    }
}

/// 活跃设备（mock）。点「终止」会从列表里移除。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
pub struct DeviceSession {
    #[serde(default)]
    pub id: i64,
    pub name: String,
    pub platform: String,
    pub location: String,
    pub last_active: String,
    /// 真实会话的应用名 + 版本（`application_name application_version`）。
    #[serde(default)]
    pub application: String,
    pub current: bool,
    #[serde(default)]
    pub is_password_pending: bool,
    #[serde(default)]
    pub can_accept_calls: bool,
    #[serde(default)]
    pub can_accept_secret_chats: bool,
    #[serde(default)]
    pub ip_address: String,
}

impl DeviceSession {
    /// 真实会话由 TDLib `getActiveSessions` 填充；这里不再造 mock。
    pub fn empty_list() -> Vec<DeviceSession> {
        Vec::new()
    }

    /// egui 兼容入口：真实数据由 TDLib 填充，不再返回演示会话。
    pub fn mock_list() -> Vec<DeviceSession> {
        Self::empty_list()
    }
}

/// 代理列表条目（mock）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProxyEntry {
    pub name: String,
    pub kind: String,
    pub addr: String,
}

/// 网络和代理页。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProxySettings {
    pub enabled: bool,
    /// 0 = 跟随系统，1 = 始终系统，2 = 禁用，3 = 手动
    pub mode: usize,
    /// 0 = SOCKS5，1 = HTTP，2 = Web
    pub kind_index: usize,
    pub host: String,
    pub port: String,
    pub username: String,
    pub password: String,
    /// TDLib proxyTypeWeb 的基础路径
    pub path: String,
    /// TDLib proxyTypeWeb 的 secret
    pub secret: String,
    pub proxies: Vec<ProxyEntry>,
}

impl Default for ProxySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: 0,
            kind_index: 0,
            host: "127.0.0.1".to_owned(),
            port: "1080".to_owned(),
            username: String::new(),
            password: String::new(),
            path: String::new(),
            secret: String::new(),
            proxies: Vec::new(),
        }
    }
}

impl ProxySettings {
    /// 设置页展示的模式：保留四种选择，非法值回退到跟随系统。
    pub fn mode_index(&self) -> usize {
        match self.mode {
            0 | 1 | 2 | 3 => self.mode,
            _ => 0,
        }
    }

    /// 实际生效模式：默认 0（跟随系统）。
    /// 手动模式但没填好主机/端口时也回退到 0，避免登录页卡在一个空代理上。
    pub fn effective_mode(&self) -> usize {
        match self.mode {
            0 | 1 | 2 => self.mode,
            3 => {
                let port_ok = self.kind_index == 2
                    || self
                        .port
                        .trim()
                        .parse::<u16>()
                        .map(|p| p > 0)
                        .unwrap_or(false);
                if !self.host.trim().is_empty() && port_ok {
                    3
                } else {
                    0
                }
            }
            _ => 0,
        }
    }
}

#[cfg(test)]
mod proxy_tests {
    use super::ProxySettings;

    #[test]
    fn proxy_defaults_to_follow_system() {
        assert_eq!(ProxySettings::default().effective_mode(), 0);
        let mut manual = ProxySettings {
            mode: 3,
            host: String::new(),
            ..Default::default()
        };
        assert_eq!(manual.effective_mode(), 0);
        manual.host = "127.0.0.1".to_owned();
        manual.port = "1080".to_owned();
        assert_eq!(manual.effective_mode(), 3);
    }

    #[test]
    fn proxy_modes_remain_distinct_and_invalid_values_follow_system() {
        for mode in 0..=3 {
            let proxy = ProxySettings {
                mode,
                ..Default::default()
            };
            assert_eq!(proxy.mode_index(), mode);
        }
        let invalid = ProxySettings {
            mode: 99,
            ..Default::default()
        };
        assert_eq!(invalid.mode_index(), 0);
    }
}

#[cfg(test)]
mod account_mode_tests {
    use super::*;

    #[test]
    fn old_settings_default_to_all_accounts() {
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.account_mode, AccountMode::CurrentOnly);
        assert_eq!(settings.advanced.concurrent_account_limit, 5);
    }

    #[test]
    fn current_only_mode_roundtrips() {
        let mut settings = Settings::default();
        settings.account_mode = AccountMode::CurrentOnly;
        let raw = serde_json::to_string(&settings).unwrap();
        let loaded: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(loaded.account_mode, AccountMode::CurrentOnly);
    }
}

#[cfg(test)]
mod translate_settings_tests {
    use super::Settings;

    #[test]
    fn translate_defaults_follow_web() {
        // settings.translate.displayMode 默认 "popup"，目标语言默认跟随语言包。
        let settings = Settings::default();
        assert_eq!(settings.translate.mode, 0);
        assert_eq!(settings.translate.target, 0);
        assert!(settings.translate.enabled);
    }

    #[test]
    fn target_code_maps_all_thirteen_options() {
        // 0 = 跟随语言包（按界面语言），1..=12 = NetExtra::target_langs() 下标 + 1。
        let mut settings = Settings::default();
        let expected = [
            "zh-CN", "zh-TW", "en", "ja", "ru", "es", "de", "fr", "ko", "it", "pt", "ar",
        ];
        for (index, code) in expected.iter().enumerate() {
            settings.translate.target = index + 1;
            assert_eq!(
                settings.translate.target_code(0),
                *code,
                "目标语言下标 {} 的语言码错了",
                index + 1
            );
        }
        // 跟随语言包：界面语言换成英语 / 日语时跟着变。
        settings.translate.target = 0;
        assert_eq!(settings.translate.target_code(0), "zh-CN");
        assert_eq!(settings.translate.target_code(2), "en");
        assert_eq!(settings.translate.target_code(7), "ja");
    }

    #[test]
    fn invalid_target_falls_back_without_panic() {
        let mut settings = Settings::default();
        for target in [13usize, 99, usize::MAX] {
            settings.translate.target = target;
            assert_eq!(settings.translate.target_code(0), "zh-CN");
            assert_eq!(settings.translate.target_label(), "简体中文");
        }
        // 非法界面语言下标也不能 panic。
        settings.translate.target = 0;
        assert_eq!(settings.translate.target_code(99), "zh-CN");
    }

    #[test]
    fn old_mode_one_settings_still_load() {
        // 旧存档（mode = 1 = 气泡内附加）必须原样加载，不能被新默认值覆盖。
        let raw = r#"{"translate":{"enabled":true,"target":3,"mode":1}}"#;
        let settings: Settings = serde_json::from_str(raw).expect("旧配置要能解析");
        assert_eq!(settings.translate.mode, 1);
        assert_eq!(settings.translate.target, 3);
        assert_eq!(settings.translate.target_code(0), "en");
        // 缺 translate 字段的旧存档走新默认值（0 = 弹窗）。
        let settings: Settings = serde_json::from_str("{}").expect("空配置要能解析");
        assert_eq!(settings.translate.mode, 0);
    }
}

#[cfg(test)]
mod archive_position_tests {
    use super::ArchivePosition;

    #[test]
    fn narrow_layout_offers_two_choices_and_maps_sidebar_to_chat_list() {
        assert_eq!(
            ArchivePosition::options_for_layout(true),
            &[ArchivePosition::Top, ArchivePosition::Hidden]
        );
        assert_eq!(
            ArchivePosition::options_for_layout(false),
            &[
                ArchivePosition::Top,
                ArchivePosition::Sidebar,
                ArchivePosition::Hidden
            ]
        );
        assert_eq!(
            ArchivePosition::Sidebar.effective_for_layout(true),
            ArchivePosition::Top
        );
        assert_eq!(
            ArchivePosition::Sidebar.effective_for_layout(false),
            ArchivePosition::Sidebar
        );
        assert_eq!(
            ArchivePosition::Hidden.effective_for_layout(true),
            ArchivePosition::Hidden
        );
    }
}

/// 语言页可选语言（native, code）。
pub const LANGUAGES: [(&str, &str); 8] = [
    ("简体中文", "zh-CN"),
    ("繁體中文", "zh-TW"),
    ("English", "en"),
    ("Русский", "ru"),
    ("Español", "es"),
    ("Deutsch", "de"),
    ("Français", "fr"),
    ("日本語", "ja"),
];

/// 内置语言下标 → 语言包 ID（本地语言包文件名，如 zh-on）。
pub fn pack_id_for_index(index: usize) -> &'static str {
    match index {
        0 => "zh-hans",
        1 => "zh-hant",
        2 => "en",
        3 => "ru",
        4 => "es",
        5 => "de",
        6 => "fr",
        7 => "ja",
        _ => "en",
    }
}

/// languagePackInfo（只保留 UI 用字段；由 scripts/fetch-langpack.py 落盘）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LangPackInfo {
    pub id: String,
    pub name: String,
    pub native_name: String,
    pub is_official: bool,
    pub is_beta: bool,
    pub is_installed: bool,
    pub total_string_count: u64,
    pub translated_string_count: u64,
}

impl LangPackInfo {
    pub fn percent(&self) -> u8 {
        if self.total_string_count == 0 {
            0
        } else {
            ((self.translated_string_count * 100) / self.total_string_count).min(100) as u8
        }
    }

    pub fn display_name(&self) -> &str {
        if !self.native_name.is_empty() {
            &self.native_name
        } else if !self.name.is_empty() {
            &self.name
        } else {
            &self.id
        }
    }
}

/// 语言页。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LanguageSettings {
    pub index: usize,
    /// 语言包 ID（如 zh-hans / en / ru；对应本地 <id>.json）。
    pub pack_id: String,
    /// 当前语言的本地名，设置页副标题/语言页选中态直接用。
    pub native_name: String,
}

impl Default for LanguageSettings {
    fn default() -> Self {
        Self {
            index: 0,
            pack_id: pack_id_for_index(0).to_owned(),
            native_name: "简体中文".to_owned(),
        }
    }
}

impl LanguageSettings {
    pub fn label(&self) -> &str {
        if !self.native_name.is_empty() {
            &self.native_name
        } else {
            LANGUAGES
                .get(self.index)
                .map(|(name, _)| *name)
                .unwrap_or("简体中文")
        }
    }

    pub fn effective_pack_id(&self) -> String {
        let id = if !self.pack_id.is_empty() {
            self.pack_id.as_str()
        } else {
            pack_id_for_index(self.index)
        };
        // 兼容旧数据里误用的 id（zh-hans-raw / ru-raw / ja-raw…）。
        match id {
            "zh-hans-raw" => "zh-hans",
            "zh-hant-raw" => "zh-hant",
            "ru-raw" => "ru",
            "ja-raw" => "ja",
            other => other,
        }
        .to_owned()
    }
}

/// AI 助手页。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub enabled: bool,
    /// 0..=3 对应AiSettings::models()
    pub model: usize,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            model: 0,
        }
    }
}

impl AiSettings {
    pub fn models() -> &'static [&'static str] {
        &["DeepSeek V3", "GPT-4o mini", "Qwen2.5", "本地模型"]
    }
}

/// 翻译页。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TranslateSettings {
    pub enabled: bool,
    /// 目标语言下标：0 = 跟随语言包，1..=12 = `NetExtra::target_langs()` 下标 + 1
    /// （语言码目录见 `crate::translate::TARGET_LANGS`，别再维护第二份）。
    pub target: usize,
    /// 单条消息翻译的展示方式：0 弹窗 / 1 气泡内附加 / 2 原位替换。
    pub mode: usize,
    /// 单个聊天是否开启「全部翻译」：chat_id -> on。
    #[serde(default)]
    pub chat_translating: std::collections::HashMap<i64, bool>,
    /// 用户手动隐藏了某个聊天的翻译栏。
    #[serde(default)]
    pub chat_bar_hidden: std::collections::HashMap<i64, bool>,
}

impl Default for TranslateSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            target: 0,
            // 默认 `displayMode: "popup"`：右键翻译默认在弹窗里展示（mode 0）。
            mode: 0,
            chat_translating: std::collections::HashMap::new(),
            chat_bar_hidden: std::collections::HashMap::new(),
        }
    }
}

impl TranslateSettings {
    /// 目标语言显示名：统一走 `crate::translate::target_label`（0 = 跟随语言包）。
    pub fn target_label(&self) -> &'static str {
        crate::translate::target_label(self.target, 0)
    }

    /// 翻译 / 摘要请求用的 IETF 语言码。
    ///
    /// `target` 是设置页下标：0 = 跟随语言包，1..=12 = `NetExtra::target_langs()` 下标 + 1；
    /// `ui_language_index` 是当前语言包下标（`settings.language.index`）。
    /// 目录只有一份（`crate::translate::target_code`），这里不再维护 5 项数组。
    pub fn target_code(&self, ui_language_index: usize) -> &'static str {
        crate::translate::target_code(self.target, ui_language_index)
    }
}

/// 高级页。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AdvancedSettings {
    pub test_dc: bool,
    pub api_id: String,
    pub api_hash: String,
    pub debug_mode: bool,
    /// 同时登录模式下最多常驻的账户 client 数（开发者选项）。
    pub concurrent_account_limit: usize,
}

impl Default for AdvancedSettings {
    fn default() -> Self {
        Self {
            test_dc: false,
            // 空 = 使用编译期内置凭据；不要放示例值，否则会被当成「自定义 API」
            // 只覆盖 ID、不覆盖 Hash，导致 API_ID_INVALID。
            api_id: String::new(),
            api_hash: String::new(),
            debug_mode: false,
            concurrent_account_limit: 5,
        }
    }
}

/// 文件夹条目（mock；新建文件夹时追加）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
pub struct FolderEntry {
    #[serde(default)]
    pub id: i32,
    pub name: String,
    /// 图标（settings_net 里映射到 Lucide 图标下标）
    pub icon: usize,
    #[serde(default)]
    pub icon_name: String,
    #[serde(default = "minus_one")]
    pub color_id: i32,
    pub chats: usize,
    /// 是否显示在侧边栏
    pub included: bool,
    #[serde(default)]
    pub is_shareable: bool,
    #[serde(default)]
    pub has_invite_links: bool,
    #[serde(default)]
    pub include_contacts: bool,
    #[serde(default)]
    pub include_non_contacts: bool,
    #[serde(default)]
    pub include_bots: bool,
    #[serde(default)]
    pub include_groups: bool,
    #[serde(default)]
    pub include_channels: bool,
    #[serde(default)]
    pub exclude_muted: bool,
    #[serde(default)]
    pub exclude_read: bool,
    #[serde(default)]
    pub exclude_archived: bool,
    #[serde(default)]
    pub pinned_chat_ids: Vec<i64>,
    #[serde(default)]
    pub included_chat_ids: Vec<i64>,
    #[serde(default)]
    pub excluded_chat_ids: Vec<i64>,
}

fn minus_one() -> i32 {
    -1
}

impl FolderEntry {
    /// 兼容旧 UI 的四字段构造入口；新增字段保持默认值。
    pub fn new(name: String, icon: usize, chats: usize, included: bool) -> Self {
        Self {
            name,
            icon,
            chats,
            included,
            ..Self::default()
        }
    }

    /// 真实文件夹由 TDLib `updateChatFolders` 填充。
    pub fn empty_list() -> Vec<FolderEntry> {
        Vec::new()
    }

    /// egui 兼容入口：真实文件夹由 TDLib 填充。
    pub fn mock_list() -> Vec<FolderEntry> {
        Self::empty_list()
    }
}

/// Stars / Gram 流水的平台来源：决定卡片左侧磁贴的图标与底色。
/// 有对方（用户 / 频道）的交易 platform 为 None，改画对方头像。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TxPlatform {
    Premium,
    AppStore,
    GooglePlay,
    Fragment,
    Ads,
    Api,
    Search,
    Gift,
    Unsupported,
}

/// 钱包 / Stars 流水条目。
///
/// Stars 行由 `settings::server::star_tx_to_view` 从 TDLib `starTransaction` 投影：
/// `title` / `subtitle` 只是没有结构化字段时的兜底文案，列表与详情弹窗优先用
/// `star_kind` / `peer_title` / `date_text`——文案要按语言实时取，不能把中文焊进数据。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Transaction {
    pub title: String,
    pub subtitle: String,
    pub amount: String,
    pub positive: bool,
    /// 无对方的平台交易：App Store / Google Play / Fragment …（starTxInfo 的分类）
    pub platform: Option<TxPlatform>,
    /// 对方用户 id（0 = 没有对方 / 平台交易）。
    #[serde(default)]
    pub peer_user_id: i64,
    /// 对方频道 / 群 id（0 = 没有；与 peer_user_id 二选一）。
    #[serde(default)]
    pub peer_chat_id: i64,
    /// 对方展示名（用户姓名 / 频道标题；空 = 资料还没到）。
    #[serde(default)]
    pub peer_title: String,
    /// 对方账号已注销（资料页同一口径：灰底头像 + 「已注销账户」）。
    #[serde(default)]
    pub peer_deleted: bool,
    /// 对方头像照片（每次从 users 缓存投影时重填，不落盘）。
    #[serde(skip)]
    pub photo: Option<crate::store::models::AvatarPhoto>,
    /// 对方头像底色（无照片时的渐变；来自 users 缓存，不落盘）。
    #[serde(skip)]
    pub accent: Option<u8>,
    /// 交易里的礼物贴纸（普通礼物的 sticker / 升级礼物模型 / 收到星星的贴纸；不落盘）。
    #[serde(skip)]
    pub gift: Option<crate::store::message::StickerItem>,
    /// 交易号（详情弹窗「交易号」+ 复制）。
    #[serde(default)]
    pub tx_id: String,
    /// TDLib 交易类型 `starTransactionType*`（空 = 非 Stars 交易，走 title / subtitle）。
    #[serde(default)]
    pub star_kind: String,
    /// 交易时间文案（详情弹窗「日期」；行内副标题也会拼上）。
    #[serde(default)]
    pub date_text: String,
    /// 退款交易（行尾「退款」标）。
    #[serde(default)]
    pub refund: bool,
    /// 付费消息 / API 用量的条数（类型文案里的 {count}）。
    #[serde(default)]
    pub star_count: i32,
    /// Telegram 抽成千分比（详情弹窗「原价」按它反推）。
    #[serde(default)]
    pub commission_per_mille: i32,
    /// 原价（付费消息 / 回应：「收到的 + Telegram 抽成」；空 = 不显示这一行）。
    #[serde(default)]
    pub full_price: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WalletSettings {
    pub gram_balance: String,
    pub stars_balance: u32,
    pub gram_revenue: String,
    pub wallet_transactions: Vec<Transaction>,
    pub star_transactions: Vec<Transaction>,
    pub wallet_has_more: bool,
    pub stars_has_more: bool,
    /// 钱包卡礼物 backdrop 的 center / edge（TDLib 0xRRGGBB，全 0 = 默认蓝卡）。
    pub card_backdrop_center: u32,
    pub card_backdrop_edge: u32,
    /// 是否画礼物符号点阵层。
    pub card_symbol: bool,
}

impl Default for WalletSettings {
    fn default() -> Self {
        Self {
            gram_balance: String::new(),
            stars_balance: 0,
            gram_revenue: String::new(),
            wallet_transactions: Vec::new(),
            star_transactions: Vec::new(),
            wallet_has_more: false,
            stars_has_more: false,
            card_backdrop_center: 0,
            card_backdrop_edge: 0,
            card_symbol: false,
        }
    }
}
