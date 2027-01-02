//! 设置页区域：主页菜单、二级页路由与动作分发。

use super::*;

use eframe::egui::{self, Ui};

use crate::store::profile::{self as profile_store};
use crate::ui::pages::settings_host::{
    self, SettingsHostAction, SettingsHostData, SettingsHostState,
};
use crate::ui::pages::settings_page::{self, SettingsAction, SettingsPage};

/// 设置主页宿主 UI 本地状态的寄存键（App 侧只做搬运，不解释内容）。
fn settings_host_state_id() -> egui::Id {
    egui::Id::unique("app_settings_host_state")
}

impl App {
    /// 高级页「账户」区块的数据：注册表里每个账户一行，带本地头像与副标题。
    ///
    /// 与账户切换菜单（`ui_bridge` 里的 `AccountMenuRow`）同一份口径：
    /// 当前账户用 `self.self_photo`（可能是刚换的、还没落盘的新头像），
    /// 其他账户用注册表登记的本地头像文件。两者都可能为 `None`，页面回退到渐变首字母。
    fn advanced_accounts(&self) -> Vec<crate::ui::pages::settings_net::AdvancedAccount> {
        let active = self.active_account_id().to_string();
        self.accounts()
            .iter()
            .map(|record| {
                let photo = if record.id == active {
                    self.self_photo.clone()
                } else {
                    self.account_photo(&record.id)
                };
                crate::ui::pages::settings_net::AdvancedAccount {
                    id: record.id.clone(),
                    name: record.display_name(),
                    subtitle: record.subtitle(),
                    accent: record.accent,
                    logged_in: record.logged_in,
                    active: record.id == active,
                    can_remove: super::accounts::can_remove_local_account(record, &active),
                    photo,
                }
            })
            .collect()
    }

    pub(crate) fn settings_body(&mut self, ui: &mut Ui) {
        // 第一次进设置页时补一次服务端数据（版本号 / 钱包余额）
        self.request_settings_data();
        let self_photo = self.self_photo.clone();
        let tdlib_version = self.tdlib_version.clone();
        let mut data = SettingsHostData {
            profile: &self.profile,
            self_photo: self_photo.as_ref(),
            tdlib_version: &tdlib_version,
            current: self.settings_page,
            music: self.music_player.as_mut(),
        };
        // 宿主 UI 本地状态由 App 持有并传入（本区域不新增 App 字段，寄存到 egui ctx）。
        let mut host_state = ui
            .ctx()
            .data_mut(|store| store.get_temp::<SettingsHostState>(settings_host_state_id()))
            .unwrap_or_default();
        let actions = settings_host::show_body(ui, &mut host_state, &mut data, &mut self.settings);
        let ctx = ui.ctx().clone();
        ctx.data_mut(|store| store.insert_temp(settings_host_state_id(), host_state));
        for action in actions {
            self.handle_settings_host_action(action);
        }
    }

    pub(crate) fn settings_detail(&mut self, ui: &mut Ui) {
        if settings_host::show_detail(ui, self.settings_page) {
            return;
        }
        let outcome = match self.settings_page {
            SettingsPage::Home => {
                // Home 的空态由 settings_host 绘制，走不到这里。
                return;
            }
            SettingsPage::Appearance => {
                let me = self.self_user_id.and_then(|id| self.users.get(&id));
                let account = settings_page::PreviewAccount {
                    name: self.profile.0.as_str(),
                    photo: self.self_photo.as_ref(),
                    accent: self.profile.2,
                    premium: me.map(|user| user.is_premium).unwrap_or(false),
                    emoji_status: me.and_then(|user| user.emoji_status),
                };
                settings_page::appearance_page(ui, &mut self.settings, &account)
            }
            SettingsPage::Theme => settings_page::theme_page(ui, &mut self.settings),
            SettingsPage::Wallpaper => settings_page::wallpaper_page(ui, &mut self.settings),
            SettingsPage::EditProfile => {
                let photo = self.self_photo.clone();
                // 会员状态与 Appearance 预览同源：自己资料的 is_premium（TDLib user JSON）。
                let premium = self
                    .self_user_id
                    .and_then(|id| self.users.get(&id))
                    .map(|user| user.is_premium)
                    .unwrap_or(false);
                crate::ui::pages::settings_account::edit_profile_page(
                    ui,
                    &mut self.settings,
                    photo.as_ref(),
                    premium,
                )
            }
            SettingsPage::Wallet => {
                crate::ui::pages::settings_wallet::wallet_page(ui, &mut self.settings)
            }
            SettingsPage::Stars => {
                crate::ui::pages::settings_wallet::stars_page(ui, &mut self.settings)
            }
            SettingsPage::GramRevenue => {
                crate::ui::pages::settings_wallet::gram_revenue_page(ui, &mut self.settings)
            }
            SettingsPage::Language => {
                let packs = &self.lang_packs;
                let i18n = &self.i18n;
                let pending = self.lang_pack_pending.as_deref();
                crate::ui::pages::settings_account::language_page(
                    ui,
                    &mut self.settings,
                    packs,
                    i18n,
                    pending,
                )
            }
            SettingsPage::Folders => {
                crate::ui::pages::settings_storage::folders_page(ui, &mut self.settings)
            }
            SettingsPage::FolderEdit => {
                // 标签颜色是会员功能：与非会员看到的入口一致，这里按自己资料的 is_premium 判定。
                let premium = self
                    .self_user_id
                    .and_then(|id| self.users.get(&id))
                    .map(|user| user.is_premium)
                    .unwrap_or(false);
                crate::ui::pages::settings_storage::folder_edit_page(
                    ui,
                    &mut self.settings,
                    premium,
                )
            }
            SettingsPage::Notifications => {
                crate::ui::pages::settings_security::notifications_page(ui, &mut self.settings)
            }
            SettingsPage::Privacy => {
                crate::ui::pages::settings_security::privacy_page(ui, &mut self.settings)
            }
            SettingsPage::Storage => {
                crate::ui::pages::settings_storage::download_page(ui, &mut self.settings)
            }
            SettingsPage::StorageDetail => {
                crate::ui::pages::settings_storage::storage_detail_page(ui, &mut self.settings)
            }
            SettingsPage::Devices => {
                crate::ui::pages::settings_storage::devices_page(ui, &mut self.settings)
            }
            SettingsPage::Proxy => {
                crate::ui::pages::settings_net::proxy_page(ui, &mut self.settings)
            }
            SettingsPage::Translate => {
                let outcome =
                    crate::ui::pages::settings_net::translate_page(ui, &mut self.settings);
                if outcome.changed {
                    self.translate_exclusions_changed();
                }
                outcome
            }
            SettingsPage::Advanced => {
                let accounts = self.advanced_accounts();
                let update_checking = self.app_update.checking();
                crate::ui::pages::settings_net::advanced_page(
                    ui,
                    &mut self.settings,
                    &accounts,
                    update_checking,
                )
            }
            #[cfg(debug_assertions)]
            SettingsPage::Developer => {
                crate::ui::pages::settings_net::developer_page(ui, &mut self.settings)
            }
            SettingsPage::Ai => crate::ui::pages::settings_ai::ai_page(ui, &mut self.settings),
            SettingsPage::AiConversations => {
                self.ai_refresh_settings_conversations();
                crate::ui::pages::settings_ai::ai_conversations_page(ui, &mut self.settings)
            }
            SettingsPage::AiTools => {
                self.ai_refresh_settings_skills(false);
                crate::ui::pages::settings_ai::ai_tools_page(ui, &mut self.settings)
            }
            SettingsPage::AiTakeover => {
                self.ai_refresh_takeover_candidates();
                let avatars = self.ai_takeover_avatars();
                crate::ui::pages::settings_ai::ai_takeover_page(ui, &mut self.settings, &avatars)
            }
        };
        if outcome.open_login {
            // 高级 → 账户 → 添加账户：切到登录页（返回时回到本页）
            self.open_add_account();
        } else if let Some(page) = outcome.open {
            if page == SettingsPage::Home {
                self.settings_page = page;
            } else {
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Forward,
                    move |app| app.settings_page = page,
                );
            }
        } else if outcome.back {
            // 返回上一级：主题/壁纸 → 外观，其余二级页 → 设置主页
            let page = self.settings_page.parent();
            if page == SettingsPage::Home {
                self.settings_page = page;
            } else {
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Back,
                    move |app| app.settings_page = page,
                );
            }
        }
        if let Some(note) = outcome.note {
            crate::ui::components::toast::info(note);
        }
        if let Some(action) = outcome.language {
            self.handle_language_action(action);
        }
        if let Some(id) = outcome.switch_account {
            self.switch_account_from_settings(&id);
        }
        if let Some(id) = outcome.delete_local_account {
            self.remove_local_account_from_settings(&id);
        }
        for command in outcome.commands {
            self.handle_settings_command(command);
        }
        if outcome.changed {
            let ctx = ui.ctx().clone();
            self.apply_settings(&ctx);
        }
    }

    /// 设置主页 / 菜单产生的动作分发：只调用已有业务方法。
    fn handle_settings_host_action(&mut self, action: SettingsHostAction) {
        match action {
            SettingsHostAction::Music(event) => self.handle_music_player_event(event),
            SettingsHostAction::Menu(SettingsAction::Open(page)) => {
                if page == SettingsPage::Home {
                    self.settings_page = page;
                } else {
                    self.request_page_transition(
                        crate::ui::layout::page_transition::Direction::Forward,
                        move |app| app.settings_page = page,
                    );
                }
            }
            SettingsHostAction::Menu(SettingsAction::OpenProfile) => {
                let photo = self.self_photo.clone();
                let profile = profile_store::for_self(&self.profile, photo, self.self_user_id);
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Back,
                    move |app| {
                        app.profile_root_tab = false;
                        app.open_profile_now(profile);
                    },
                );
            }
            SettingsHostAction::Menu(SettingsAction::NotImplemented(name)) => {
                crate::ui::components::toast::info(format!("{name}（待实现）"));
            }
            SettingsHostAction::Menu(SettingsAction::None) => {}
        }
    }

    /// 高级 → 账户：点击账户行切换（与账户菜单 / 登录页共用 `switch_account`）。
    fn switch_account_from_settings(&mut self, id: &str) {
        match self.switch_account(id) {
            Ok(()) => eprintln!("[accounts] 设置页切换到账户 {id}"),
            Err(error) => crate::ui::components::toast::error(error),
        }
    }

    /// 高级 → 账户：删除未登录账户（注册表条目 + 该账户本地数据目录）。
    fn remove_local_account_from_settings(&mut self, id: &str) {
        match self.remove_pending_account(id) {
            Ok(()) => {
                eprintln!("[accounts] 设置页删除未登录账户 {id}");
                crate::ui::components::toast::success("own.settings-account.account_removed");
            }
            Err(error) => {
                eprintln!("[accounts] 删除未登录账户 {id} 失败: {error}");
                crate::ui::components::toast::error(error);
            }
        }
    }
}
