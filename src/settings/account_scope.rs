//! 按账户持久化的设置子集。
//!
//! Telegram 的“编辑资料 / 聊天背景 / 账号级扩展状态”天然属于某个账户；
//! 它们写入 "<账户目录>/account.json"，切换账户时加载目标账户自己的那份，
//! 不同账户的设置互不覆盖。
//!
//! 主题、语言、代理、通知等仍然是全局偏好（登录页 / 开屏也要用），
//! 不在这里；全局文件保存时会把这些字段重置为默认值，避免把 A 的资料
//! 当成新账户的初始值。

use std::path::PathBuf;

use super::{account::AccountExtra, EmojiPreferences, ProfileSettings, Settings, Wallpaper};

/// 账户设置文件名（相对账户目录）。
pub const ACCOUNT_SETTINGS_FILE: &str = "account.json";

/// 账户配置迁移版本：1 = 已把旧的「默认全屏壁纸开」一次性迁移为新默认（关闭）。
pub const ACCOUNT_SETTINGS_REVISION: u8 = 1;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AccountSettings {
    pub profile: ProfileSettings,
    /// emoji 最近使用 / 肤色（settings::emoji）
    pub emoji: EmojiPreferences,
    pub wallpaper: Wallpaper,
    pub wallpaper_image: Option<PathBuf>,
    pub wallpaper_video: Option<PathBuf>,
    pub wallpaper_fullscreen: bool,
    pub wallpaper_overlay: u8,
    pub account_extra: AccountExtra,
    /// 迁移标记：从旧版 account.json 读入时为 0（缺字段），写盘后为当前版本。
    pub revision: u8,
}

impl Default for AccountSettings {
    fn default() -> Self {
        Self {
            profile: ProfileSettings::default(),
            emoji: EmojiPreferences::default(),
            wallpaper: Wallpaper::default(),
            wallpaper_image: None,
            wallpaper_video: None,
            // 与 Settings::default 的壁纸默认值保持一致。
            wallpaper_fullscreen: false,
            wallpaper_overlay: 68,
            account_extra: AccountExtra::default(),
            // Default 也是「缺字段」的兜底，必须保持 0 才能识别旧文件；
            // 真正写盘走 from_settings（写当前版本）。
            revision: 0,
        }
    }
}

impl AccountSettings {
    pub fn from_settings(settings: &Settings) -> Self {
        // 写盘前清洗：非法 emoji 引用 / 越界肤色不进入 account.json。
        let mut emoji = settings.emoji.clone();
        emoji.sanitize();
        Self {
            profile: settings.profile.clone(),
            emoji,
            wallpaper: settings.wallpaper,
            wallpaper_image: settings.wallpaper_image.clone(),
            wallpaper_video: settings.wallpaper_video.clone(),
            wallpaper_fullscreen: settings.wallpaper_fullscreen,
            wallpaper_overlay: settings.wallpaper_overlay,
            account_extra: settings.account_extra.clone(),
            revision: ACCOUNT_SETTINGS_REVISION,
        }
    }

    pub fn apply_to(&self, settings: &mut Settings) {
        settings.profile = self.profile.clone();
        // 读盘后清洗：account.json 可能被手改或来自已有数据目录。
        settings.emoji = self.emoji.clone();
        settings.emoji.sanitize();
        settings.wallpaper = self.wallpaper;
        settings.wallpaper_image = self.wallpaper_image.clone();
        settings.wallpaper_video = self.wallpaper_video.clone();
        settings.wallpaper_fullscreen = self.wallpaper_fullscreen;
        settings.wallpaper_overlay = self.wallpaper_overlay;
        settings.account_extra = self.account_extra.clone();
    }

    /// 把全局 Settings 里的账户级字段恢复成默认值（写全局文件 / 比较指纹前调用）。
    pub fn reset(settings: &mut Settings) {
        let defaults = AccountSettings::default();
        settings.profile = defaults.profile;
        settings.emoji = defaults.emoji;
        settings.wallpaper = defaults.wallpaper;
        settings.wallpaper_image = defaults.wallpaper_image;
        settings.wallpaper_video = defaults.wallpaper_video;
        settings.wallpaper_fullscreen = defaults.wallpaper_fullscreen;
        settings.wallpaper_overlay = defaults.wallpaper_overlay;
        settings.account_extra = defaults.account_extra;
    }

    pub fn fingerprint(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}
