//! 按账户持久化的设置子集（appearance 之外的账号设置）。
//!
//! 作用域约定（唯一出处）：
//! - **跟随应用**（写 `<数据目录>/settings.json`）：外观（主题 / 壁纸 / 配色 / 气泡 / 列表 /
//!   播放器样式）、emoji 偏好、界面语言、代理与网络、高级 / 开发者选项、AI 供应商与模型 /
//!   联网搜索配置（token 供应商及其密钥跟随应用）。
//! - **跟随账号**（写 `<账户目录>/account.json`）：编辑资料、通知、隐私与安全、数据与存储
//!   （自动下载 / 文件夹 / 设备）、翻译、钱包 / Stars、AI 托管 / 工具开关 / MCP 服务器 /
//!   会话记录（AI 会话正文另存 `<账户目录>/ai/conversations.json`）。
//!
//! 切换账户时 `reset` 把账号字段恢复默认，再 `apply_to` 目标账户的那份；
//! 全局文件保存前也会把账号字段复位，避免把 A 的资料写进 settings.json。

use std::path::PathBuf;

use super::account::AccountExtra;
use super::ai::{AiConversationEntry, AiExtra, AiMcpServer, AiTakeoverChat, AiToolEntry};
use super::net::NetExtra;
use super::security::SecurityExtra;
use super::storage::{ChatPickerTarget, FolderDraft, MockChat, StorageExtra};
use super::wallet::WalletExtra;
use super::{
    DeviceSession, EmojiPreferences, FolderEntry, NotificationSettings, PrivacySettings,
    ProfileSettings, Settings, StorageSettings, TranslateSettings, WalletSettings, Wallpaper,
};

/// 账户设置文件名（相对账户目录）。
pub const ACCOUNT_SETTINGS_FILE: &str = "account.json";

/// 账户配置迁移版本：
/// - 1 = 旧「默认全屏壁纸开」迁移之后的版本；
/// - 2 = 账号字段扩展到通知 / 隐私 / 存储 / 翻译 / 钱包 / AI 托管等，appearance 与 AI 供应商迁回全局。
pub const ACCOUNT_SETTINGS_REVISION: u8 = 2;

/// 存储页里跟随账号的部分（自动下载 / 文件夹 / 设备）；数据目录仍跟随应用。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StorageAccountSettings {
    pub folder_links: Vec<Vec<String>>,
    pub folder_tags_enabled: bool,
    pub folder_mock_chats: Vec<MockChat>,
    pub auto_enabled: bool,
    pub auto_contacts_photo: bool,
    pub auto_contacts_video: bool,
    pub auto_contacts_file: bool,
    pub auto_photo_max_mb: u32,
    pub auto_video_max_mb: u32,
    pub auto_file_max_mb: u32,
    pub storage_path: String,
    pub device_ttl_index: usize,
}

impl Default for StorageAccountSettings {
    fn default() -> Self {
        Self {
            folder_links: Vec::new(),
            folder_tags_enabled: false,
            folder_mock_chats: Vec::new(),
            auto_enabled: true,
            auto_contacts_photo: true,
            auto_contacts_video: true,
            auto_contacts_file: false,
            auto_photo_max_mb: 10,
            auto_video_max_mb: 10,
            auto_file_max_mb: 3,
            storage_path: String::new(),
            device_ttl_index: 3,
        }
    }
}

impl StorageAccountSettings {
    pub fn from_extra(extra: &StorageExtra) -> Self {
        Self {
            folder_links: extra.folder_links.clone(),
            folder_tags_enabled: extra.folder_tags_enabled,
            folder_mock_chats: extra.folder_mock_chats.clone(),
            auto_enabled: extra.auto_enabled,
            auto_contacts_photo: extra.auto_contacts_photo,
            auto_contacts_video: extra.auto_contacts_video,
            auto_contacts_file: extra.auto_contacts_file,
            auto_photo_max_mb: extra.auto_photo_max_mb,
            auto_video_max_mb: extra.auto_video_max_mb,
            auto_file_max_mb: extra.auto_file_max_mb,
            storage_path: extra.storage_path.clone(),
            device_ttl_index: extra.device_ttl_index,
        }
    }

    pub fn apply_to(self, extra: &mut StorageExtra) {
        extra.folder_links = self.folder_links;
        extra.folder_tags_enabled = self.folder_tags_enabled;
        extra.folder_mock_chats = self.folder_mock_chats;
        extra.auto_enabled = self.auto_enabled;
        extra.auto_contacts_photo = self.auto_contacts_photo;
        extra.auto_contacts_video = self.auto_contacts_video;
        extra.auto_contacts_file = self.auto_contacts_file;
        extra.auto_photo_max_mb = self.auto_photo_max_mb;
        extra.auto_video_max_mb = self.auto_video_max_mb;
        extra.auto_file_max_mb = self.auto_file_max_mb;
        extra.storage_path = self.storage_path;
        extra.device_ttl_index = self.device_ttl_index;
    }

    pub fn reset_in(extra: &mut StorageExtra) {
        let defaults = Self::default();
        defaults.apply_to(extra);
        // 账号切换时一并清掉存储 / 文件夹 / 设备页里绑定上一个账号的界面临时态；
        // 数据目录位置（data_custom_path）等应用级字段保持不动。
        extra.folder_editing = None;
        extra.folder_draft = FolderDraft::default();
        extra.folder_confirm_delete = None;
        extra.folder_picker = ChatPickerTarget::None;
        extra.folder_picker_query.clear();
        extra.folder_picker_picked.clear();
        extra.storage_types.clear();
        extra.storage_expanded_other = false;
        extra.storage_clear_confirm = None;
        extra.storage_selected.clear();
        extra.storage_chats.clear();
        extra.storage_expanded_chat = None;
        extra.storage_chat_selected.clear();
        extra.storage_chat_confirm = false;
        extra.device_terminate_confirm = None;
        extra.device_terminate_all_confirm = false;
    }
}

/// 网络页里跟随账号的部分（翻译偏好）；代理 / 高级 / 开发者选项跟随应用。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct NetAccountSettings {
    pub do_not_translate: Vec<usize>,
    pub show_translate_button: bool,
    pub provider_message: usize,
    pub provider_chat: usize,
    pub ai_provider: usize,
    pub ai_model: usize,
}

impl Default for NetAccountSettings {
    fn default() -> Self {
        Self {
            do_not_translate: Vec::new(),
            show_translate_button: true,
            provider_message: 0,
            provider_chat: 0,
            ai_provider: 0,
            ai_model: 0,
        }
    }
}

impl NetAccountSettings {
    pub fn from_extra(extra: &NetExtra) -> Self {
        Self {
            do_not_translate: extra.do_not_translate.clone(),
            show_translate_button: extra.show_translate_button,
            provider_message: extra.provider_message,
            provider_chat: extra.provider_chat,
            ai_provider: extra.ai_provider,
            ai_model: extra.ai_model,
        }
    }

    pub fn apply_to(self, extra: &mut NetExtra) {
        extra.do_not_translate = self.do_not_translate;
        extra.show_translate_button = self.show_translate_button;
        extra.provider_message = self.provider_message;
        extra.provider_chat = self.provider_chat;
        extra.ai_provider = self.ai_provider;
        extra.ai_model = self.ai_model;
    }

    pub fn reset_in(extra: &mut NetExtra) {
        let defaults = Self::default();
        defaults.apply_to(extra);
    }
}

/// AI 设置里跟随账号的部分：AI 托管、工具开关 / 技能 / MCP、生成参数与会话列表。
///
/// 供应商（providers / selected_provider）和联网搜索配置仍留在全局 `AiExtra`。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiAccountSettings {
    pub initialized: bool,
    pub input_ai: bool,
    pub switch_button: bool,
    pub collapse_tool_calls: bool,
    pub tools: Vec<AiToolEntry>,
    pub compress_context_prompt: String,
    pub skills_disabled: Vec<String>,
    pub mcp_servers: Vec<AiMcpServer>,
    pub max_tokens: u32,
    pub context_length: u32,
    pub conversations: Vec<AiConversationEntry>,
    pub takeover_enabled: bool,
    pub takeover_activation: usize,
    pub takeover_idle_minutes: usize,
    pub takeover_hour_from: u8,
    pub takeover_hour_to: u8,
    pub takeover_compress_prompt: String,
    pub takeover_chats: Vec<AiTakeoverChat>,
    pub takeover_candidates: Vec<String>,
    pub takeover_hours_migrated: bool,
}

impl AiAccountSettings {
    pub fn from_extra(extra: &AiExtra) -> Self {
        Self {
            initialized: extra.initialized,
            input_ai: extra.input_ai,
            switch_button: extra.switch_button,
            collapse_tool_calls: extra.collapse_tool_calls,
            tools: extra.tools.clone(),
            compress_context_prompt: extra.compress_context_prompt.clone(),
            skills_disabled: extra.skills_disabled.clone(),
            mcp_servers: extra.mcp_servers.clone(),
            max_tokens: extra.max_tokens,
            context_length: extra.context_length,
            conversations: extra.conversations.clone(),
            takeover_enabled: extra.takeover_enabled,
            takeover_activation: extra.takeover_activation,
            takeover_idle_minutes: extra.takeover_idle_minutes,
            takeover_hour_from: extra.takeover_hour_from,
            takeover_hour_to: extra.takeover_hour_to,
            takeover_compress_prompt: extra.takeover_compress_prompt.clone(),
            takeover_chats: extra.takeover_chats.clone(),
            takeover_candidates: extra.takeover_candidates.clone(),
            takeover_hours_migrated: extra.takeover_hours_migrated,
        }
    }

    pub fn apply_to(self, extra: &mut AiExtra) {
        extra.initialized = self.initialized;
        extra.input_ai = self.input_ai;
        extra.switch_button = self.switch_button;
        extra.collapse_tool_calls = self.collapse_tool_calls;
        extra.tools = self.tools;
        extra.compress_context_prompt = self.compress_context_prompt;
        extra.skills_disabled = self.skills_disabled;
        extra.mcp_servers = self.mcp_servers;
        extra.max_tokens = self.max_tokens;
        extra.context_length = self.context_length;
        extra.conversations = self.conversations;
        extra.takeover_enabled = self.takeover_enabled;
        extra.takeover_activation = self.takeover_activation;
        extra.takeover_idle_minutes = self.takeover_idle_minutes;
        extra.takeover_hour_from = self.takeover_hour_from;
        extra.takeover_hour_to = self.takeover_hour_to;
        extra.takeover_compress_prompt = self.takeover_compress_prompt;
        extra.takeover_chats = self.takeover_chats;
        extra.takeover_candidates = self.takeover_candidates;
        extra.takeover_hours_migrated = self.takeover_hours_migrated;
        // 运行时字段跟随账户一起清空；下次进页面由 App 重新投影。
        extra.takeover_candidate_chats.clear();
        extra.takeover_query.clear();
        extra.skills.clear();
        extra.skills_dir.clear();
        extra.skills_checked_at = None;
        extra.mcp_draft = None;
        extra.mcp_editing = false;
        extra.mcp_submitted = false;
        extra.mcp_dirty = false;
        extra.mcp_risk = None;
        extra.mcp_risk_ack = false;
        extra.mcp_delete = None;
        extra.skip_confirm = None;
    }

    pub fn reset_in(extra: &mut AiExtra) {
        // 保留全局的供应商 / 模型查询 / 搜索配置与勾选下标，其余账号级字段整体复位。
        let providers = std::mem::take(&mut extra.providers);
        let selected_provider = extra.selected_provider;
        let model_query = std::mem::take(&mut extra.model_query);
        let provider_custom_open = extra.provider_custom_open;
        let provider_models_open = extra.provider_models_open;
        let search_enabled = extra.search_enabled;
        let search_endpoint = std::mem::take(&mut extra.search_endpoint);
        let search_model = std::mem::take(&mut extra.search_model);
        let search_key_saved = extra.search_key_saved;
        let search_key_draft = std::mem::take(&mut extra.search_key_draft);
        *extra = AiExtra::default();
        extra.providers = providers;
        extra.selected_provider = selected_provider;
        extra.model_query = model_query;
        extra.provider_custom_open = provider_custom_open;
        extra.provider_models_open = provider_models_open;
        extra.search_enabled = search_enabled;
        extra.search_endpoint = search_endpoint;
        extra.search_model = search_model;
        extra.search_key_saved = search_key_saved;
        extra.search_key_draft = search_key_draft;
    }
}

/// 按账户持久化的设置整体。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AccountSettings {
    pub profile: ProfileSettings,
    pub notifications: NotificationSettings,
    pub privacy: PrivacySettings,
    pub storage: StorageSettings,
    pub folders: Vec<FolderEntry>,
    pub folder_seq: usize,
    pub devices: Vec<DeviceSession>,
    pub wallet: WalletSettings,
    pub translate: TranslateSettings,
    pub account_extra: AccountExtra,
    pub security_extra: SecurityExtra,
    pub storage_extra: StorageAccountSettings,
    pub wallet_extra: WalletExtra,
    pub net_extra: NetAccountSettings,
    pub ai_extra: AiAccountSettings,
    /// 迁移标记：旧文件缺省为 0。
    pub revision: u8,
}

impl Default for AccountSettings {
    fn default() -> Self {
        Self {
            profile: ProfileSettings::default(),
            notifications: NotificationSettings::default(),
            privacy: PrivacySettings::default(),
            storage: StorageSettings::default(),
            folders: Vec::new(),
            folder_seq: 2,
            devices: Vec::new(),
            wallet: WalletSettings::default(),
            translate: TranslateSettings::default(),
            account_extra: AccountExtra::default(),
            security_extra: SecurityExtra::default(),
            storage_extra: StorageAccountSettings::default(),
            wallet_extra: WalletExtra::default(),
            net_extra: NetAccountSettings::default(),
            ai_extra: AiAccountSettings::default(),
            revision: 0,
        }
    }
}

impl AccountSettings {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            profile: settings.profile.clone(),
            notifications: settings.notifications.clone(),
            privacy: settings.privacy.clone(),
            storage: settings.storage.clone(),
            folders: settings.folders.clone(),
            folder_seq: settings.folder_seq,
            devices: settings.devices.clone(),
            wallet: settings.wallet.clone(),
            translate: settings.translate.clone(),
            account_extra: settings.account_extra.clone(),
            security_extra: settings.security_extra.clone(),
            storage_extra: StorageAccountSettings::from_extra(&settings.storage_extra),
            wallet_extra: settings.wallet_extra.clone(),
            net_extra: NetAccountSettings::from_extra(&settings.net_extra),
            ai_extra: AiAccountSettings::from_extra(&settings.ai_extra),
            revision: ACCOUNT_SETTINGS_REVISION,
        }
    }

    pub fn apply_to(self, settings: &mut Settings) {
        settings.profile = self.profile;
        settings.notifications = self.notifications;
        settings.privacy = self.privacy;
        settings.storage = self.storage;
        settings.folders = self.folders;
        settings.folder_seq = self.folder_seq;
        settings.devices = self.devices;
        settings.wallet = self.wallet;
        settings.translate = self.translate;
        settings.account_extra = self.account_extra;
        settings.security_extra = self.security_extra;
        self.storage_extra.apply_to(&mut settings.storage_extra);
        settings.wallet_extra = self.wallet_extra;
        self.net_extra.apply_to(&mut settings.net_extra);
        self.ai_extra.apply_to(&mut settings.ai_extra);
    }

    /// 把全局 Settings 里的账号级字段恢复成默认值（写全局文件 / 比较指纹前调用）。
    pub fn reset(settings: &mut Settings) {
        let defaults = AccountSettings::default();
        settings.profile = defaults.profile;
        settings.notifications = defaults.notifications;
        settings.privacy = defaults.privacy;
        settings.storage = defaults.storage;
        settings.folders = defaults.folders;
        settings.folder_seq = defaults.folder_seq;
        settings.devices = defaults.devices;
        settings.wallet = defaults.wallet;
        settings.translate = defaults.translate;
        settings.account_extra = defaults.account_extra;
        settings.security_extra = defaults.security_extra;
        StorageAccountSettings::reset_in(&mut settings.storage_extra);
        settings.wallet_extra = defaults.wallet_extra;
        NetAccountSettings::reset_in(&mut settings.net_extra);
        AiAccountSettings::reset_in(&mut settings.ai_extra);
    }

    /// 从 v1 / v2 全局文件继承应迁入账号作用域的偏好（仅当前账户迁移时用）。
    ///
    /// 资料 / 账号扩展字段由调用方从旧 account.json 单独填，不在这里覆盖。
    pub fn inherit_legacy_global_prefs(&mut self, old: &Settings) {
        self.notifications = old.notifications.clone();
        self.privacy = old.privacy.clone();
        self.storage = old.storage.clone();
        self.folders = old.folders.clone();
        self.folder_seq = old.folder_seq;
        self.devices = old.devices.clone();
        self.wallet = old.wallet.clone();
        self.translate = old.translate.clone();
        self.security_extra = old.security_extra.clone();
        self.storage_extra = StorageAccountSettings::from_extra(&old.storage_extra);
        self.wallet_extra = old.wallet_extra.clone();
        self.net_extra = NetAccountSettings::from_extra(&old.net_extra);
        self.ai_extra = AiAccountSettings::from_extra(&old.ai_extra);
        self.revision = ACCOUNT_SETTINGS_REVISION;
    }

    pub fn fingerprint(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// rev < 2 的 `account.json` 中已不属于账户作用域、需迁回全局的外观字段。
#[derive(Debug, Clone)]
pub struct LegacyAccountAppearance {
    pub wallpaper: Wallpaper,
    pub wallpaper_image: Option<PathBuf>,
    pub wallpaper_video: Option<PathBuf>,
    pub wallpaper_fullscreen: bool,
    pub wallpaper_overlay: u8,
    pub emoji: EmojiPreferences,
}

impl LegacyAccountAppearance {
    pub fn apply_to(self, settings: &mut Settings) {
        settings.wallpaper = self.wallpaper;
        settings.wallpaper_image = self.wallpaper_image;
        settings.wallpaper_video = self.wallpaper_video;
        settings.wallpaper_fullscreen = self.wallpaper_fullscreen;
        settings.wallpaper_overlay = self.wallpaper_overlay;
        settings.emoji = self.emoji;
        settings.emoji.sanitize();
    }
}
