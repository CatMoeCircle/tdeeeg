//! 自动下载判定。
//!
//! 设置页只保存「开/关 × 会话类别 × 体积上限」；真正决定某个文件要不要自动下载
//! 的逻辑集中在这里，供消息媒体、贴纸、音频与音乐播放器共用同一套判定。
//!
//! 与 TDLib 的分工：这些开关会经 `setAutoDownloadSettings` 同步给四个网络类型
//! （mobile / wifi / roaming / other），所以即使本进程没判定，TDLib 自身也会按
//! 同样的上限决定是否预取。本模块负责的是「TDLib 之外的按需下载」（消息格子、
//! 查看器、贴纸、播放器）——那些必须由客户端自己判断，否则关掉自动下载后
//! 界面仍会把整个文件拉下来。

use crate::settings::storage::StorageExtra;
use crate::settings::{Settings, StorageSettings};
use crate::store::models::ChatKind;

/// 自动下载的会话类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoChatCategory {
    Contacts,
    Private,
    Channels,
    Groups,
}

impl AutoChatCategory {
    /// 会话类型 → 类别。联系人私聊由调用方按通讯录判定后传 [AutoChatCategory::Contacts]。
    pub fn of_kind(kind: ChatKind, is_contact: bool) -> Self {
        match kind {
            ChatKind::Private | ChatKind::Secret => {
                if is_contact {
                    Self::Contacts
                } else {
                    Self::Private
                }
            }
            ChatKind::Group => Self::Groups,
            ChatKind::Channel => Self::Channels,
            // 机器人 / 收藏夹：TDLib 侧按私聊处理，这里保持一致归到私聊。
            ChatKind::Bot | ChatKind::Saved => Self::Private,
        }
    }
}

/// 媒体种类（决定读哪一组开关与体积上限）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoMediaKind {
    Photo,
    Video,
    File,
}

/// 自动下载开关矩阵：一组四个类别 + 体积上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoKindSwitches {
    pub enabled: bool,
    pub contacts: bool,
    pub private: bool,
    pub channels: bool,
    pub groups: bool,
    pub max_mb: u32,
}

impl AutoKindSwitches {
    pub fn allows(&self, category: AutoChatCategory) -> bool {
        self.enabled
            && match category {
                AutoChatCategory::Contacts => self.contacts,
                AutoChatCategory::Private => self.private,
                AutoChatCategory::Channels => self.channels,
                AutoChatCategory::Groups => self.groups,
            }
    }

    /// 体积是否在上限内。`size` <= 0 表示未知大小：按 行为放行
    /// （`shouldAutoDownloadVideos/Files` 的 `!sizeBytes` 分支）。
    pub fn size_allows(&self, size: i64) -> bool {
        if size <= 0 {
            return true;
        }
        let limit = (self.max_mb.max(1) as i64).saturating_mul(1024 * 1024);
        size <= limit
    }
}

/// 从设置里取出某一类媒体的开关矩阵。
pub fn switches(settings: &Settings, kind: AutoMediaKind) -> AutoKindSwitches {
    let extra: &StorageExtra = &settings.storage_extra;
    let storage: &StorageSettings = &settings.storage;
    let (contacts, private, channels, groups, max_mb) = match kind {
        AutoMediaKind::Photo => (
            extra.auto_contacts_photo,
            storage.auto_photo_private,
            storage.auto_photo_channels,
            storage.auto_photo_groups,
            extra.auto_photo_max_mb,
        ),
        AutoMediaKind::Video => (
            extra.auto_contacts_video,
            storage.auto_video_private,
            storage.auto_video_channels,
            storage.auto_video_groups,
            extra.auto_video_max_mb,
        ),
        AutoMediaKind::File => (
            extra.auto_contacts_file,
            storage.auto_file_private,
            storage.auto_file_channels,
            storage.auto_file_groups,
            extra.auto_file_max_mb,
        ),
    };
    AutoKindSwitches {
        enabled: extra.auto_enabled,
        contacts,
        private,
        channels,
        groups,
        max_mb,
    }
}

/// 总量判定：某个会话里的某个媒体文件是否应该自动下载。
pub fn allows(
    settings: &Settings,
    kind: AutoMediaKind,
    category: AutoChatCategory,
    size: i64,
) -> bool {
    let switches = switches(settings, kind);
    switches.allows(category) && switches.size_allows(size)
}

/// 音频 / 语音复用「文件」开关与体积上限。
pub fn allows_audio(settings: &Settings, category: AutoChatCategory, size: i64) -> bool {
    allows(settings, AutoMediaKind::File, category, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings::default()
    }

    #[test]
    fn disabled_master_switch_blocks_everything() {
        let mut settings = settings();
        settings.storage_extra.auto_enabled = false;
        assert!(!allows(
            &settings,
            AutoMediaKind::Photo,
            AutoChatCategory::Private,
            0
        ));
        assert!(!allows(
            &settings,
            AutoMediaKind::File,
            AutoChatCategory::Groups,
            1024
        ));
    }

    #[test]
    fn category_switch_is_respected() {
        let mut settings = settings();
        settings.storage_extra.auto_enabled = true;
        settings.storage.auto_video_private = true;
        settings.storage.auto_video_groups = false;
        assert!(allows(
            &settings,
            AutoMediaKind::Video,
            AutoChatCategory::Private,
            0
        ));
        assert!(!allows(
            &settings,
            AutoMediaKind::Video,
            AutoChatCategory::Groups,
            0
        ));
    }

    #[test]
    fn size_limit_uses_each_kind_own_cap() {
        let mut settings = settings();
        settings.storage_extra.auto_file_max_mb = 3;
        settings.storage.auto_file_private = true;
        let three_mb = 3 * 1024 * 1024;
        assert!(allows(
            &settings,
            AutoMediaKind::File,
            AutoChatCategory::Private,
            three_mb
        ));
        assert!(!allows(
            &settings,
            AutoMediaKind::File,
            AutoChatCategory::Private,
            three_mb + 1
        ));
        // 未知大小（0 / 负数）沿用 宽松分支：放行。
        assert!(allows(
            &settings,
            AutoMediaKind::File,
            AutoChatCategory::Private,
            0
        ));
    }

    #[test]
    fn contacts_category_is_separate_from_private() {
        let mut settings = settings();
        settings.storage_extra.auto_contacts_photo = false;
        settings.storage.auto_photo_private = true;
        assert!(!allows(
            &settings,
            AutoMediaKind::Photo,
            AutoChatCategory::Contacts,
            0
        ));
        assert!(allows(
            &settings,
            AutoMediaKind::Photo,
            AutoChatCategory::Private,
            0
        ));
    }

    #[test]
    fn chat_kind_maps_to_web_categories() {
        assert_eq!(
            AutoChatCategory::of_kind(ChatKind::Private, true),
            AutoChatCategory::Contacts
        );
        assert_eq!(
            AutoChatCategory::of_kind(ChatKind::Private, false),
            AutoChatCategory::Private
        );
        assert_eq!(
            AutoChatCategory::of_kind(ChatKind::Group, false),
            AutoChatCategory::Groups
        );
        assert_eq!(
            AutoChatCategory::of_kind(ChatKind::Channel, false),
            AutoChatCategory::Channels
        );
        // 机器人与收藏夹按私聊处理（TDLib 侧同样走私聊档位）。
        assert_eq!(
            AutoChatCategory::of_kind(ChatKind::Bot, false),
            AutoChatCategory::Private
        );
        assert_eq!(
            AutoChatCategory::of_kind(ChatKind::Saved, false),
            AutoChatCategory::Private
        );
    }
}
