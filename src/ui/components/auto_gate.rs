//! 自动下载闸门（UI 侧）。
//!
//! 设置 → 数据和存储 → 自动下载 保存的是「开/关 × 会话类别 × 体积上限」；判定本身在
//! [`crate::settings::auto_download`]。这里只做两件事：
//!
//! 1. App 每帧把当前会话的类别与该帧的开关快照装进 egui 临时数据（[`install`]）；
//! 2. 真正要拉整份文件的调用点问一次 [`allows`]，不通过就只拉缩略图 / 不拉。
//!
//! 为什么要过闸门：TDLib 自己会按 `setAutoDownloadSettings` 预取，但消息格子、贴纸、
//! 查看器、音乐封面这些是**客户端主动** `downloadFile` 的，不判就会出现「关掉自动下载后
//! 界面照样把整个文件拉下来」。
//!
//! 用户明确点「下载 / 重试」时不问闸门——那是手动请求。

use eframe::egui::{Context, Ui};

use crate::settings::auto_download::{AutoChatCategory, AutoKindSwitches, AutoMediaKind};

/// 一帧内有效的自动下载策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoPolicy {
    /// 当前打开会话的类别；没有打开会话时为 `None`（条目 / 独立场景按「允许」处理）。
    pub category: Option<AutoChatCategory>,
    pub photo: AutoKindSwitches,
    pub video: AutoKindSwitches,
    pub file: AutoKindSwitches,
}

impl AutoPolicy {
    /// 不限制（体积上限取最大档，全部类别放行）。
    pub const UNLIMITED: Self = Self {
        category: None,
        photo: AutoKindSwitches {
            enabled: true,
            contacts: true,
            private: true,
            channels: true,
            groups: true,
            max_mb: u32::MAX / (1024 * 1024),
        },
        video: AutoKindSwitches {
            enabled: true,
            contacts: true,
            private: true,
            channels: true,
            groups: true,
            max_mb: u32::MAX / (1024 * 1024),
        },
        file: AutoKindSwitches {
            enabled: true,
            contacts: true,
            private: true,
            channels: true,
            groups: true,
            max_mb: u32::MAX / (1024 * 1024),
        },
    };
}

impl Default for AutoPolicy {
    fn default() -> Self {
        Self::UNLIMITED
    }
}

impl AutoPolicy {
    fn switches(&self, kind: AutoMediaKind) -> AutoKindSwitches {
        match kind {
            AutoMediaKind::Photo => self.photo,
            AutoMediaKind::Video => self.video,
            AutoMediaKind::File => self.file,
        }
    }

    /// 该文件是否允许自动下载。`size <= 0` = 未知大小，按 宽松分支放行。
    pub fn allows(&self, kind: AutoMediaKind, size: i64) -> bool {
        let switches = self.switches(kind);
        if !switches.enabled {
            return false;
        }
        if let Some(category) = self.category {
            if !switches.allows(category) {
                return false;
            }
        }
        switches.size_allows(size)
    }
}

fn policy_id() -> eframe::egui::Id {
    eframe::egui::Id::unique("auto_download_policy")
}

/// App 每帧绘制前调用：装入本帧的自动下载策略。
pub fn install(ctx: &Context, policy: AutoPolicy) {
    ctx.data_mut(|data| data.insert_temp(policy_id(), policy));
}

/// 当前帧的自动下载策略（未安装时按「全部允许」处理，避免测试 / 首帧误拦截）。
pub fn policy(ui: &Ui) -> AutoPolicy {
    ui.ctx()
        .data(|data| data.get_temp::<AutoPolicy>(policy_id()))
        .unwrap_or_default()
}

/// 该文件现在是否允许自动下载。
pub fn allows(ui: &Ui, kind: AutoMediaKind, size: i64) -> bool {
    policy(ui).allows(kind, size)
}

/// 只读的 file_id → 媒体种类登记表：由 `App` 在解析消息时写入。
///
/// 闸门装在下载调度器入口（`avatars::take_requests` → `RequestQueue::request_download`），
/// 那里只能拿到 `file_id`；有了这张表才能知道这次要拉的是「图片缩略图」（永远允许）
/// 还是「原图 / 视频 / 文档整份文件」（要过开关与体积上限）。
type FileKindLookup = fn(i32) -> Option<(AutoMediaKind, i64)>;

thread_local! {
    static FILE_KINDS: std::cell::Cell<Option<FileKindLookup>> =
        const { std::cell::Cell::new(None) };
}

/// App 启动时安装一次：告诉闸门某个 file_id 属于哪一类、多大。
pub fn set_file_kind_lookup(lookup: Option<FileKindLookup>) {
    FILE_KINDS.with(|slot| slot.set(lookup));
}

/// 某个 file_id 的媒体种类与体积（未登记 = 未知，按允许处理）。
pub fn file_kind(file_id: i32) -> Option<(AutoMediaKind, i64)> {
    FILE_KINDS
        .with(|slot| slot.get())
        .and_then(|lookup| lookup(file_id))
}

/// 下载调度器入口用的闸门：没有登记的 file_id（头像 / 贴纸缩略图 / 预览图 / 封面）
/// 一律放行，只有登记过的「整份媒体」才按设置判定。
pub fn allows_file_id(file_id: i32) -> bool {
    match file_kind(file_id) {
        Some((kind, size)) => policy_current().allows(kind, size),
        None => true,
    }
}

thread_local! {
    static CURRENT: std::cell::Cell<AutoPolicy> = const { std::cell::Cell::new(AutoPolicy::UNLIMITED) };
}

fn policy_current() -> AutoPolicy {
    CURRENT.with(|slot| slot.get())
}

/// 无 egui 上下文时的策略快照（调度器在 App 的非绘制路径里调用闸门）。
pub fn install_current(policy: AutoPolicy) {
    CURRENT.with(|slot| slot.set(policy));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn switches(enabled: bool, private: bool, max_mb: u32) -> AutoKindSwitches {
        AutoKindSwitches {
            enabled,
            contacts: private,
            private,
            channels: private,
            groups: private,
            max_mb,
        }
    }

    #[test]
    fn master_switch_off_blocks_all_kinds() {
        let policy = AutoPolicy {
            category: Some(AutoChatCategory::Private),
            photo: switches(false, true, 10),
            video: switches(false, true, 10),
            file: switches(false, true, 10),
        };
        assert!(!policy.allows(AutoMediaKind::Photo, 0));
        assert!(!policy.allows(AutoMediaKind::File, 1024));
    }

    #[test]
    fn size_cap_is_per_kind() {
        let policy = AutoPolicy {
            category: Some(AutoChatCategory::Private),
            photo: switches(true, true, 10),
            video: switches(true, true, 50),
            file: switches(true, true, 3),
        };
        let eight_mb = 8 * 1024 * 1024;
        assert!(policy.allows(AutoMediaKind::Photo, eight_mb));
        assert!(policy.allows(AutoMediaKind::Video, eight_mb));
        assert!(!policy.allows(AutoMediaKind::File, eight_mb));
    }

    #[test]
    fn no_open_chat_does_not_block() {
        let policy = AutoPolicy {
            category: None,
            photo: switches(true, false, 10),
            video: switches(true, false, 10),
            file: switches(true, false, 10),
        };
        // 类别未知（相册查看器 / 贴纸面板）时不按会话类别拦截，只看总开关与体积。
        assert!(policy.allows(AutoMediaKind::Photo, 0));
    }
}
