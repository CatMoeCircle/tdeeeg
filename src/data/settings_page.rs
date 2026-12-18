//! 设置页路由枚举。
//! egui 侧 `crate::ui::pages::settings_page::SettingsPage` 通过 re-export 继续可用。

/// 设置详情页。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SettingsPage {
    #[default]
    Home,
    Appearance,
    /// 主题二级页（外观 → 主题）
    Theme,
    /// 对话壁纸二级页（外观 → 对话壁纸）
    Wallpaper,
    /// 编辑资料
    EditProfile,
    /// 文件夹
    Folders,
    /// 通知和声音
    Notifications,
    /// 隐私和安全
    Privacy,
    /// 数据和存储
    Storage,
    /// 设备
    Devices,
    /// 网络和代理
    Proxy,
    /// 语言
    Language,
    /// AI 助手
    Ai,
    /// 翻译
    Translate,
    /// 高级
    Advanced,
    /// 钱包（Gram 余额）
    Wallet,
    /// Stars 余额
    Stars,
    /// Gram 收入
    GramRevenue,
    /// 编辑文件夹（文件夹 → 某个文件夹）
    FolderEdit,
    /// 存储使用（数据和存储 → 存储使用）
    StorageDetail,
    /// 开发者选项（版本号连点 5 次 / 高级页入口）。只在 debug 构建存在（H8）。
    #[cfg(debug_assertions)]
    Developer,
    /// AI 对话（AI 助手 → 对话）
    AiConversations,
    /// AI 工具（AI 助手 → 工具）
    AiTools,
    /// AI 接管（AI 助手 → 接管）
    AiTakeover,
}

impl SettingsPage {
    /// 左侧菜单高亮用的一级页：主题 / 壁纸 都挂在「外观」下面。
    pub fn root(self) -> SettingsPage {
        match self {
            Self::Theme | Self::Wallpaper => Self::Appearance,
            Self::FolderEdit => Self::Folders,
            Self::StorageDetail => Self::Storage,
            Self::AiConversations | Self::AiTools | Self::AiTakeover => Self::Ai,
            other => other,
        }
    }

    /// 返回键的上一级：主题/壁纸 → 外观，其余二级页 → 设置主页。
    pub fn parent(self) -> SettingsPage {
        match self {
            Self::Home | Self::Appearance => Self::Home,
            Self::Theme | Self::Wallpaper => Self::Appearance,
            Self::FolderEdit => Self::Folders,
            Self::StorageDetail => Self::Storage,
            Self::AiConversations | Self::AiTools | Self::AiTakeover => Self::Ai,
            _ => Self::Home,
        }
    }

    /// 截图调试用的页面 key（TD_SETTINGS_PAGE）。
    pub fn from_key(key: &str) -> Option<Self> {
        Some(match key.trim().to_ascii_lowercase().as_str() {
            "home" => Self::Home,
            "appearance" => Self::Appearance,
            "theme" => Self::Theme,
            "wallpaper" => Self::Wallpaper,
            "edit-profile" | "profile" => Self::EditProfile,
            "folders" => Self::Folders,
            "notifications" => Self::Notifications,
            "privacy" => Self::Privacy,
            "storage" | "download" => Self::Storage,
            "devices" => Self::Devices,
            "proxy" => Self::Proxy,
            "language" => Self::Language,
            "ai" => Self::Ai,
            "translate" => Self::Translate,
            "advanced" | "system" => Self::Advanced,
            "wallet" => Self::Wallet,
            "stars" => Self::Stars,
            "gram-revenue" | "revenue" => Self::GramRevenue,
            "folder-edit" => Self::FolderEdit,
            "storage-detail" | "storage-usage" => Self::StorageDetail,
            #[cfg(debug_assertions)]
            "developer" | "debug" => Self::Developer,
            "ai-conversations" => Self::AiConversations,
            "ai-tools" => Self::AiTools,
            "ai-takeover" => Self::AiTakeover,
            _ => return None,
        })
    }
}
