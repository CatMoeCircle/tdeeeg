//! Settings data, backdrop and theme synchronization.

use super::*;

use crate::tdlib::api::td_api as td;

impl App {
    /// 设置主页的服务端数据：TDLib 版本、钱包余额。
    ///
    /// 每次路由变化都重发这三个请求
    /// 这里只在本次会话第一次进设置页时发一次，之后靠 updateOption 推送。
    pub(super) fn request_settings_data(&mut self) {
        if self.options_loaded {
            return;
        }
        self.options_loaded = true;
        self.queue.push(
            "getOption:version".to_owned(),
            Priority::Low,
            td::get_option("version".to_owned()),
        );
        self.queue
            .push("getMe:menu".to_owned(), Priority::Low, td::get_me());
        self.queue.push(
            "loadTonWalletState:menu".to_owned(),
            Priority::Low,
            td::load_ton_wallet_state(),
        );
        self.queue.push(
            "getTonWalletTransactions:menu".to_owned(),
            Priority::Low,
            td::get_ton_wallet_transactions(String::new(), 1)
                .direction(td::TransactionDirection::transactionDirectionIncoming),
        );
    }

    /// 每帧自动保存：全局 settings.json + 当前账户 account.json。
    pub(crate) fn tick_autosave(&mut self) {
        self.autosave.tick(&self.settings);
    }

    /// 退出兜底：两个文件都同步写一次。
    pub(crate) fn flush_autosave(&mut self) {
        self.autosave.flush(&self.settings);
    }

    /// 登录页 Mica、主界面 Acrylic。
    ///
    /// 背景亚克力在窗口失活时会被 DWM 换成纯色（微软 Acrylic 文档），所以右击菜单弹窗
    /// 不再抢激活（menu::open 用 focus:false + WS_EX_NOACTIVATE）：主窗口全程保持前台，
    /// 亚克力不"掉"；菜单自己的底由面板自绘（in-app acrylic），不依赖 DWM 材质。
    pub(super) fn desired_backdrop(&self) -> crate::window::Backdrop {
        if !self.acrylic {
            return crate::window::Backdrop::None;
        }
        if self.view == AuthView::Main {
            crate::window::Backdrop::Acrylic
        } else {
            crate::window::Backdrop::Mica
        }
    }

    /// 视图或主题变化时同步 DWM 材质（登录 Mica / 主界面 Acrylic）。
    pub(super) fn sync_backdrop(&mut self) {
        if !self.acrylic {
            return;
        }
        let Some(hwnd) = self.hwnd else {
            return;
        };
        let desired = self.desired_backdrop();
        if desired != self.backdrop {
            self.backdrop = crate::window::set_backdrop(hwnd, desired, theme::is_dark());
        }
    }

    /// 主题色的框架无关部分：明暗 / 主题色 / DWM 材质。系统明暗由调用方判定。
    pub(crate) fn apply_settings_dark(&mut self, system_dark: bool) {
        let dark = match self.settings.theme {
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
            ThemeMode::System => system_dark,
        };
        theme::set_dark(dark);
        // 主题色存进框架无关的原子量，主题层下一帧同步。
        theme::set_accent(self.settings.accent);
        let (page_light, page_dark) = self.settings.page_bg.colors();
        theme::set_page_bg(page_light, page_dark);
        if let Some(player) = self.music_player.as_mut() {
            player.set_volume(self.settings.music_volume);
            player.set_repeat(match self.settings.music_repeat {
                crate::settings::MusicRepeatMode::None => {
                    crate::ui::pages::music_player::RepeatMode::None
                }
                crate::settings::MusicRepeatMode::One => {
                    crate::ui::pages::music_player::RepeatMode::One
                }
                crate::settings::MusicRepeatMode::All => {
                    crate::ui::pages::music_player::RepeatMode::All
                }
                crate::settings::MusicRepeatMode::Shuffle => {
                    crate::ui::pages::music_player::RepeatMode::Shuffle
                }
            });
        }
        if let Some(hwnd) = self.hwnd {
            let desired = self.desired_backdrop();
            self.backdrop = crate::window::set_backdrop(hwnd, desired, dark);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrop_login_mica_main_acrylic_respects_material_switch() {
        let mut app = App::new_headless();
        app.acrylic = true;
        app.view = AuthView::Main;
        assert_eq!(app.desired_backdrop(), crate::window::Backdrop::Acrylic);

        app.view = AuthView::Login;
        assert_eq!(app.desired_backdrop(), crate::window::Backdrop::Mica);

        app.acrylic = false;
        assert_eq!(app.desired_backdrop(), crate::window::Backdrop::None);
    }
}
