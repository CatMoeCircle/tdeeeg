//! Android SAF 文件选择结果的分发（桌面同步返回，不经过这里）。
//!
//! `filedlg::take_pick_results` 取回的路径按 [`PickPurpose`] 送回各业务入口，
//! 与桌面点击后的落地代码走同一套校验 / 发送路径。

use super::*;
use crate::filedlg::{PickPurpose, PickResult};
use crate::ui::components::settings_kit::SettingsCommand;
use crate::ui::components::toast;

impl App {
    /// 每帧调用（Android）：把系统文件选择器的结果分发到各业务入口。
    pub(crate) fn poll_android_file_picks(&mut self, ctx: &egui::Context) {
        for result in crate::filedlg::take_pick_results() {
            self.handle_android_file_pick(result, ctx);
        }
    }

    fn handle_android_file_pick(&mut self, result: PickResult, ctx: &egui::Context) {
        if !result.error.is_empty() {
            eprintln!(
                "[filedlg] 文件选择失败：{}（{:?}，失败 {} 个）",
                result.error, result.purpose, result.failed
            );
            let message = match result.error.as_str() {
                "no_activity" | "launch_failed" => {
                    crate::i18n::tr_owned("own.settings-misc.couldn_t_open_the_file_picker")
                }
                _ => crate::i18n::tr_owned("own.settings-misc.couldn_t_read_the_selected_files"),
            };
            toast::error(message);
            return;
        }
        if result.failed > 0 {
            eprintln!(
                "[filedlg] {} 个所选文件读取失败（{:?}）",
                result.failed, result.purpose
            );
        }
        if result.paths.is_empty() {
            // 用户取消：没有动作，不 toast。
            return;
        }
        match result.purpose {
            PickPurpose::ComposerPhoto | PickPurpose::ComposerMusic => {
                self.composer_add_files(result.paths, false)
            }
            PickPurpose::ComposerFile => self.composer_add_files(result.paths, true),
            PickPurpose::PollMedia { target, kind } => {
                if let Some(path) = result.paths.into_iter().next() {
                    self.poll_apply_media(target, kind, path);
                }
            }
            PickPurpose::AttachmentCover { index } => {
                if let Some(path) = result.paths.into_iter().next() {
                    self.composer_apply_cover(index, path);
                }
            }
            PickPurpose::CommunityPhoto => {
                if let Some(path) = result.paths.into_iter().next() {
                    self.community_apply_photo(path);
                }
            }
            PickPurpose::GroupEditPhoto => {
                if let Some(path) = result.paths.into_iter().next() {
                    self.group_edit_apply_photo(path);
                }
            }
            PickPurpose::ProfilePhoto => {
                if let Some(path) = result.paths.into_iter().next() {
                    self.settings.account_extra.avatar_editor_open = false;
                    self.handle_settings_command(SettingsCommand::SetProfilePhoto(path));
                }
            }
            PickPurpose::CurrentWallpaper { for_dark } => {
                if let Some(path) = result.paths.into_iter().next() {
                    self.apply_local_wallpaper_pick(path, for_dark, Some(ctx));
                }
            }
            PickPurpose::SavedWallpaper => {}
            PickPurpose::AiImages => self.ai_apply_picked_images(result.paths),
            PickPurpose::SettingsImportConfig
            | PickPurpose::SkillFiles
            | PickPurpose::SaveMusicAs
            | PickPurpose::PickDataFolder => {
                eprintln!(
                    "[filedlg] Android 上收到仅桌面的文件选择结果（{:?}，{} 个路径）",
                    result.purpose,
                    result.paths.len()
                );
            }
        }
    }
}
