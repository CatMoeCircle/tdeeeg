//! 安全模式（lockdown）的两个客户端护栏：陌生私聊先确认、风险文件先警告。
//!
//! 设置项：`security_extra.lockdown_enabled` 总开关 + `lockdown_non_contacts` /
//! `lockdown_warn_files` 两个子开关（设置 → 隐私和安全 → 安全模式）。
//!
//! 判定全部收在这一处（V1 的单一口径），UI 只负责把确认面板画出来
//! （`settings_kit::modal_dialog`，见 V5）。

use std::path::{Path, PathBuf};

use eframe::egui;

use crate::store::models::ChatKind;
use crate::ui::components::settings_kit::{self as kit, ModalChoice};

/// 打开前要警告的扩展名（可执行 / 脚本 / 快捷方式 / 镜像）。
const RISKY_EXTENSIONS: &[&str] = &[
    "exe", "msi", "msix", "bat", "cmd", "com", "scr", "pif", "ps1", "vbs", "vbe", "js", "jse",
    "wsf", "wsh", "lnk", "url", "reg", "hta", "msc", "cpl", "jar", "iso", "img", "apk", "app",
];

/// 只允许「在文件夹中显示」、不在客户端里直接运行的可执行扩展名。
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe", "msi", "msix", "bat", "cmd", "com", "scr", "pif", "ps1", "vbs", "vbe", "js", "jse",
    "wsf", "wsh", "lnk", "reg", "hta", "msc", "cpl", "jar",
];

/// 待确认的门（同一时刻只有一个）。
#[derive(Debug, Clone)]
pub(crate) enum PendingConfirm {
    /// 陌生私聊：确认后才真正打开。
    OpenChat { chat_id: i64, name: String },
    /// 风险文件：确认后打开，可执行类只允许在文件夹中定位。
    OpenFile {
        path: PathBuf,
        name: String,
        reveal_only: bool,
    },
}

/// 扩展名（小写、不含点）。
fn extension_of(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// 打开前是否需要警告。
pub(crate) fn is_risky_file(path: &Path) -> bool {
    RISKY_EXTENSIONS.contains(&extension_of(path).as_str())
}

/// 是否只允许在文件夹中定位（可执行 / 脚本）。
pub(crate) fn is_executable_like(path: &Path) -> bool {
    EXECUTABLE_EXTENSIONS.contains(&extension_of(path).as_str())
}

/// 展示用的文件名；拿不到就退回完整路径。
fn file_label(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string())
}

/// 陌生私聊判定（纯函数，单测覆盖允许 / 拒绝两侧）。
pub(crate) fn needs_contact_confirm(
    lockdown_on: bool,
    non_contacts_switch: bool,
    kind: ChatKind,
    user_id: Option<i64>,
    self_user_id: Option<i64>,
    is_contact: bool,
) -> bool {
    if !(lockdown_on && non_contacts_switch) {
        return false;
    }
    if !matches!(kind, ChatKind::Private | ChatKind::Secret) {
        return false;
    }
    let Some(user_id) = user_id else {
        return false;
    };
    // 自己（收藏夹 / 已保存）与联系人直接放行。
    if Some(user_id) == self_user_id || is_contact {
        return false;
    }
    true
}

impl super::App {
    /// 打开私聊前的陌生联系人判定：需要确认时返回会话标题。
    pub(crate) fn chat_needs_contact_confirm(&self, chat_id: i64) -> Option<String> {
        let extra = &self.settings.security_extra;
        let chat = self.chats.get(chat_id)?;
        let needs = needs_contact_confirm(
            extra.lockdown_enabled,
            extra.lockdown_non_contacts,
            chat.kind,
            chat.user_id,
            self.self_user_id,
            chat.user_id
                .is_some_and(|user_id| self.contact_ids.contains(&user_id)),
        );
        needs.then(|| chat.title.clone())
    }

    /// 打开本地文件：风险文件先弹确认（设置 → 隐私 → 安全模式 → 风险文件警告）。
    pub(crate) fn open_local_file(&mut self, path: PathBuf) {
        let extra = &self.settings.security_extra;
        if extra.lockdown_enabled && extra.lockdown_warn_files && is_risky_file(&path) {
            self.pending_confirm = Some(PendingConfirm::OpenFile {
                name: file_label(&path),
                reveal_only: is_executable_like(&path),
                path,
            });
            return;
        }
        if let Err(error) = crate::ui::overlays::downloads::open_path(&path) {
            crate::ui::components::toast::error(error);
        }
    }

    /// 画待确认面板（每帧在 `App::ui` 末尾调用）。
    pub(crate) fn show_confirm_gate(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_confirm.clone() else {
            return;
        };
        let (id, title, body, primary_label) = match &pending {
            PendingConfirm::OpenChat { name, .. } => (
                "app-confirm-open-chat",
                "确认打开会话",
                format!("{name} 不在你的联系人里。确认是认识的人再打开。"),
                "确认打开",
            ),
            PendingConfirm::OpenFile {
                name, reveal_only, ..
            } => {
                let body = if *reveal_only {
                    format!("{name} 是可执行文件，客户端不会直接运行它——只在文件夹中定位。")
                } else {
                    format!("{name} 可能是风险文件。确认要打开吗？")
                };
                (
                    "app-confirm-open-file",
                    "风险文件警告",
                    body,
                    if *reveal_only {
                        "在文件夹中显示"
                    } else {
                        "确认打开"
                    },
                )
            }
        };
        let outcome = kit::modal_dialog(
            ctx,
            id,
            title,
            420.0,
            |ui| kit::caption(ui, &body),
            Some(|ui: &mut egui::Ui| {
                if kit::button(ui, primary_label, true) {
                    return ModalChoice::Primary;
                }
                if kit::button(ui, "取消", false) {
                    return ModalChoice::Close;
                }
                ModalChoice::None
            }),
        );
        if outcome.closed {
            self.pending_confirm = None;
            return;
        }
        if !outcome.primary {
            return;
        }
        self.pending_confirm = None;
        match pending {
            PendingConfirm::OpenChat { chat_id, .. } => self.open_chat_with_topic(chat_id, None),
            PendingConfirm::OpenFile {
                path, reveal_only, ..
            } => {
                let result = if reveal_only {
                    crate::ui::overlays::downloads::reveal_path(&path)
                } else {
                    crate::ui::overlays::downloads::open_path(&path)
                };
                if let Err(error) = result {
                    crate::ui::components::toast::error(error);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 风险文件扩展名判定：可执行类只给「在文件夹中定位」，普通文档直接打开。
    #[test]
    fn risky_and_executable_extensions() {
        for exe in ["a.exe", "a.MSI", "b.bat", "c.ps1", "d.lnk", "e.jar"] {
            let path = Path::new(exe);
            assert!(is_risky_file(path), "{exe} 应算风险文件");
            assert!(is_executable_like(path), "{exe} 应只允许在文件夹中定位");
        }
        for doc in ["a.txt", "b.pdf", "c.png", "d.zip"] {
            let path = Path::new(doc);
            assert!(!is_risky_file(path), "{doc} 不该拦");
            assert!(!is_executable_like(path));
        }
        assert!(!is_risky_file(Path::new("README")));
        assert!(is_risky_file(Path::new("SETUP.EXE")));
    }

    /// 陌生私聊确认：两个开关 / 会话类型 / 自己 / 联系人，允许与拒绝两侧都覆盖。
    #[test]
    fn contact_confirm_matrix() {
        let private = ChatKind::Private;
        assert!(needs_contact_confirm(
            true,
            true,
            private,
            Some(7),
            Some(1),
            false
        ));
        assert!(!needs_contact_confirm(
            false,
            true,
            private,
            Some(7),
            Some(1),
            false
        ));
        assert!(!needs_contact_confirm(
            true,
            false,
            private,
            Some(7),
            Some(1),
            false
        ));
        for kind in [
            ChatKind::Group,
            ChatKind::Channel,
            ChatKind::Bot,
            ChatKind::Saved,
        ] {
            assert!(!needs_contact_confirm(
                true,
                true,
                kind,
                Some(7),
                Some(1),
                false
            ));
        }
        assert!(!needs_contact_confirm(
            true,
            true,
            private,
            Some(7),
            Some(1),
            true
        ));
        assert!(!needs_contact_confirm(
            true,
            true,
            private,
            Some(1),
            Some(1),
            false
        ));
        // 拿不到对方 user id（异常数据）时按放行处理，不制造打不开的会话。
        assert!(!needs_contact_confirm(
            true,
            true,
            private,
            None,
            Some(1),
            false
        ));
    }
}
