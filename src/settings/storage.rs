//! 文件夹 / 数据和存储 / 设备设置扩展状态。
//!
//! 本文件由对应设置页子模块独占维护：页面需要的新选项状态都加在这里，
//! 不要改 `src/settings/mod.rs`（那边只挂一个字段）。

use crate::paint::Rgb;
use crate::store::models::AvatarPhoto;

/// mock 会话（文件夹包含/排除列表、对话选择面板共用）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MockChat {
    #[serde(default)]
    pub id: i64,
    pub title: String,
    pub accent: u8,
    /// 真实会话头像（每次从 TDLib 会话缓存投影时重填，不落盘）
    #[serde(skip)]
    pub photo: Option<AvatarPhoto>,
}

impl MockChat {
    /// egui 兼容入口：文件夹选择器的演示数据；默认设置不再注入它。
    pub fn list() -> Vec<MockChat> {
        [
            ("陈思远", 0u8),
            ("林小雨", 3),
            ("产品设计群", 1),
            ("前端技术群", 5),
            ("tdeeeg 更新日志", 2),
            ("Rust 中文社区", 6),
            ("家庭群", 7),
            ("摄影爱好者", 4),
        ]
        .iter()
        .enumerate()
        .map(|(index, (title, accent))| MockChat {
            id: index as i64 + 1,
            title: (*title).to_owned(),
            accent: *accent,
            photo: None,
        })
        .collect()
    }
}

/// 文件夹编辑草稿。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FolderDraft {
    pub name: String,
    /// 图标下标：0..8 对应页面里的 8 个 Lucide 图标，8 = 自动（「自动」= 不选图标）
    pub icon: usize,
    /// Optional Unicode emoji chosen by the shared picker (local folder icon).
    pub icon_name: String,
    /// 分组标签颜色：-1 = 无色，0..=5 = 主题强调色（会员功能）
    pub color: i32,
    pub include_contacts: bool,
    pub include_non_contacts: bool,
    pub include_bots: bool,
    pub include_groups: bool,
    pub include_channels: bool,
    pub exclude_muted: bool,
    pub exclude_read: bool,
    pub exclude_archived: bool,
    /// 是否显示在侧栏分组栏（FolderEntry.included）
    pub included: bool,
    /// 包含/排除对话：folder_mock_chats 的下标（真实会话由 TDLib 填充）
    pub include_ids: Vec<usize>,
    pub exclude_ids: Vec<usize>,
    /// 分享链接（邀请链接）
    pub share_links: Vec<String>,
    /// 是否允许通过邀请链接分享（TDLib ChatFolder.is_shareable）。
    pub is_shareable: bool,
}

impl Default for FolderDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            icon: 0,
            icon_name: String::new(),
            color: -1,
            include_contacts: false,
            include_non_contacts: false,
            include_bots: false,
            include_groups: false,
            include_channels: false,
            exclude_muted: false,
            exclude_read: false,
            exclude_archived: false,
            included: true,
            include_ids: Vec::new(),
            exclude_ids: Vec::new(),
            share_links: Vec::new(),
            is_shareable: false,
        }
    }
}

/// 行内对话选择面板的目标列表。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ChatPickerTarget {
    #[default]
    None,
    Include,
    Exclude,
}

/// 存储使用页的分类行（UsageRow，mock 数据）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct StorageTypeRow {
    /// TDLib FileType @type（清理缓存时原样回传）。
    #[serde(default)]
    pub file_type: String,
    /// 中文标签；String 才能随配置序列化
    pub label: String,
    pub size_mb: u32,
    pub count: u32,
    /// 固定调色板下标（小面积图表色）
    pub color: usize,
    /// 是否折叠进「其他」
    pub other: bool,
}

/// 按会话清理里的单个分类。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct StoragePart {
    #[serde(default)]
    pub file_type: String,
    pub label: String,
    pub size_mb: u32,
    pub color: usize,
}

/// 按会话清理的 mock 行。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ChatUsage {
    #[serde(default)]
    pub chat_id: i64,
    pub title: String,
    pub accent: u8,
    /// 真实会话头像（每次从 TDLib 会话缓存投影时重填，不落盘）
    #[serde(skip)]
    pub photo: Option<AvatarPhoto>,
    pub size_mb: u32,
    pub count: u32,
    pub parts: Vec<StoragePart>,
}

/// 文件夹 / 数据和存储 / 设备设置扩展状态。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StorageExtra {
    // ── 文件夹页 / 编辑文件夹页 ────────────────────────────
    /// 正在编辑的文件夹下标（None = 新建；仅界面状态，不持久化）
    #[serde(skip)]
    pub folder_editing: Option<usize>,
    #[serde(skip)]
    pub folder_draft: FolderDraft,
    /// 每个文件夹的邀请链接（与 settings.folders 等长；非空 = 可分享）
    pub folder_links: Vec<Vec<String>>,
    /// 删除确认（文件夹列表行内确认；仅界面状态，不持久化）
    #[serde(skip)]
    pub folder_confirm_delete: Option<usize>,
    /// 分组标签开关（folderTagsEnabled，会员功能）
    pub folder_tags_enabled: bool,
    /// 行内对话选择面板目标（仅界面状态，不持久化）
    #[serde(skip)]
    pub folder_picker: ChatPickerTarget,
    #[serde(skip)]
    pub folder_picker_query: String,
    #[serde(skip)]
    pub folder_picker_picked: Vec<usize>,
    pub folder_mock_chats: Vec<MockChat>,

    // ── 自动下载（+ 任务书补充项）────
    /// 自动下载总开关
    pub auto_enabled: bool,
    /// 联系人分类（把它单独作为一类，settings/storage 旧字段只存了私聊/群组/频道）
    pub auto_contacts_photo: bool,
    pub auto_contacts_video: bool,
    pub auto_contacts_file: bool,
    /// 图片自动下载体积上限 MB（图片没有体积上限，这里给一档显式值
    /// 默认 10 MB：超过上限的图片不再自动拉原图，只保留缩略图）。
    pub auto_photo_max_mb: u32,
    /// 视频自动下载体积上限 MB（videos.maxSize，默认 10）
    pub auto_video_max_mb: u32,
    /// 文件自动下载体积上限 MB（files.maxSize，默认 3）
    pub auto_file_max_mb: u32,

    // ── 数据存放位置 / 迁移 ────────────────────────────────
    /// 迁移确认面板（仅界面状态，不持久化）
    #[serde(skip)]
    pub migrate_confirm: bool,
    /// 数据目录自定义输入（空 = 默认便携目录）
    pub data_custom_path: String,
    /// 数据目录输入错误
    #[serde(skip)]
    pub data_custom_error: Option<String>,

    // ── 存储使用页 ─────────────────────────────────────────
    #[serde(skip)]
    pub storage_types: Vec<StorageTypeRow>,
    /// 「其他」分类展开（仅界面状态，不持久化）
    #[serde(skip)]
    pub storage_expanded_other: bool,
    /// 分类清理确认（仅界面状态，不持久化）
    #[serde(skip)]
    pub storage_clear_confirm: Option<usize>,
    /// 分类勾选（清理选中用；仅界面状态，不持久化）
    #[serde(skip)]
    pub storage_selected: Vec<usize>,
    /// 按会话清理的 mock 数据
    #[serde(skip)]
    pub storage_chats: Vec<ChatUsage>,
    /// 当前展开的会话（仅界面状态，不持久化）
    #[serde(skip)]
    pub storage_expanded_chat: Option<usize>,
    /// 展开会话里各分类的勾选（仅界面状态，不持久化）
    #[serde(skip)]
    pub storage_chat_selected: Vec<bool>,
    /// 会话清理的最终确认（仅界面状态，不持久化）
    #[serde(skip)]
    pub storage_chat_confirm: bool,
    /// 存储路径（mock，真实路径由 Tauri 侧提供，未接）
    pub storage_path: String,

    // ── 设备页 ─────────────────────────────────────────────
    /// 不活跃自动终止：0=1 个月 / 1=3 个月 / 2=6 个月 / 3=12 个月（默认 365 天）
    pub device_ttl_index: usize,
    /// 其他设备的终止确认下标（settings.devices 下标；仅界面状态，不持久化）
    #[serde(skip)]
    pub device_terminate_confirm: Option<usize>,
    /// 终止所有其他会话的确认（仅界面状态，不持久化）
    #[serde(skip)]
    pub device_terminate_all_confirm: bool,
}

impl Default for StorageExtra {
    fn default() -> Self {
        Self {
            folder_editing: None,
            folder_draft: FolderDraft::default(),
            folder_links: Vec::new(),
            folder_confirm_delete: None,
            folder_tags_enabled: false,
            folder_picker: ChatPickerTarget::None,
            folder_picker_query: String::new(),
            folder_picker_picked: Vec::new(),
            folder_mock_chats: Vec::new(),

            auto_enabled: true,
            auto_contacts_photo: true,
            auto_contacts_video: true,
            auto_contacts_file: false,
            auto_photo_max_mb: 10,
            auto_video_max_mb: 10,
            auto_file_max_mb: 3,

            migrate_confirm: false,
            data_custom_path: String::new(),
            data_custom_error: None,

            storage_types: Vec::new(),
            storage_expanded_other: false,
            storage_clear_confirm: None,
            storage_selected: Vec::new(),
            storage_chats: Vec::new(),
            storage_expanded_chat: None,
            storage_chat_selected: Vec::new(),
            storage_chat_confirm: false,
            storage_path: String::new(),

            device_ttl_index: 3,
            device_terminate_confirm: None,
            device_terminate_all_confirm: false,
        }
    }
}

impl StorageExtra {
    /// 存储总占用 MB（分类行汇总）。
    pub fn storage_total_mb(&self) -> u32 {
        self.storage_types.iter().map(|row| row.size_mb).sum()
    }

    /// 存储文件总数。
    pub fn storage_total_count(&self) -> u32 {
        self.storage_types.iter().map(|row| row.count).sum()
    }
}

/// 固定图表调色板（StorageSettings PALETTE 的前 8 色，小面积图表色允许固定）。
pub const STORAGE_PALETTE: [Rgb; 8] = [
    Rgb::from_rgb(0x3b, 0x82, 0xf6),
    Rgb::from_rgb(0x14, 0xb8, 0xa6),
    Rgb::from_rgb(0xf5, 0x9e, 0x0b),
    Rgb::from_rgb(0xa8, 0x55, 0xf7),
    Rgb::from_rgb(0xef, 0x44, 0x44),
    Rgb::from_rgb(0x06, 0xb6, 0xd4),
    Rgb::from_rgb(0x84, 0xcc, 0x16),
    Rgb::from_rgb(0xec, 0x48, 0x99),
];

/// 分组标签颜色（FOLDER_TAG_COLORS 的近似值）。
pub const FOLDER_TAG_COLORS: [Rgb; 6] = [
    Rgb::from_rgb(0x2a, 0xab, 0xee),
    Rgb::from_rgb(0x4f, 0x46, 0xe5),
    Rgb::from_rgb(0xdb, 0x27, 0x77),
    Rgb::from_rgb(0x16, 0xa3, 0x4a),
    Rgb::from_rgb(0xea, 0x58, 0x0c),
    Rgb::from_rgb(0x93, 0x33, 0xea),
];
