//! 开屏 / 登录流程页面区域：只做数据装配与动作分发。

use super::*;

use eframe::egui::{self, Ui};

use crate::theme;
use crate::ui;
use crate::ui::layout::splash_login::{AuthPageData, SplashData, SplashLoginAction};
use crate::ui::overlays::account_menu::AccountMenuRow;

impl App {
    pub(crate) fn draw_splash(&mut self, ui: &mut Ui, rect: egui::Rect, now: std::time::Instant) {
        self.draw_splash_alpha(ui, rect, now, 1.0);
    }

    pub(crate) fn draw_splash_alpha(
        &mut self,
        ui: &mut Ui,
        rect: egui::Rect,
        _now: std::time::Instant,
        alpha: f32,
    ) {
        // 示例数据构建下没有 TDLib，状态文案别显示「检查登录状态」；默认构建恒为 None。
        #[cfg(feature = "demo")]
        let note = if self.mock {
            Some("示例数据 · 正在准备样例会话")
        } else {
            None
        };
        #[cfg(not(feature = "demo"))]
        let note: Option<&str> = None;
        let elapsed = self.splash_start.elapsed();
        // 等待网络时不把连接态叠到授权态文案后面。
        let connection_label = if self.connection == ConnectionState::WaitingForNetwork {
            String::new()
        } else {
            self.connection.label()
        };
        // 退场遮罩底色：云母用近似云母的中性色，其它材质跟窗口底色一致
        let curtain = theme::curtain_bg(self.backdrop == crate::window::Backdrop::Mica);
        // 开屏遮罩区域：安卓要盖住整窗（含顶部状态栏安全区与应用自己的标题栏），
        // 桌面保持只盖标题栏以下的正文区。调用点上标题栏已经先画过，整屏遮罩后画
        // 就把它盖在下面；退场的环形 mesh 同样按整屏铺开，不会在退场时又露出标题栏。
        let rect = ui::layout::splash::overlay_rect(
            cfg!(target_os = "android"),
            rect,
            ui.ctx().viewport_rect(),
        );
        let data = SplashData {
            auth: &self.auth,
            boot_error: self.boot_error.as_deref(),
            connection: &connection_label,
            note,
            elapsed,
            alpha,
            curtain,
        };
        let actions = ui::layout::splash_login::show_splash(ui, rect, &data);
        self.dispatch_splash_login_actions(actions);
    }

    pub(crate) fn draw_login_settings(&mut self, ui: &Ui) {
        let actions = ui::layout::splash_login::show_login_settings(
            &mut self.egui_login_settings,
            ui.ctx(),
            &mut self.settings,
            &self.lang_packs,
        );
        self.dispatch_splash_login_actions(actions);
    }

    pub(crate) fn auth_page(&mut self, ui: &mut Ui) {
        // LoginView 的 loggedAccounts：其它已登录账户（不含当前登录中的账户）。
        let active = self.accounts.active_id().to_string();
        let accounts: Vec<AccountMenuRow> = self
            .accounts()
            .iter()
            .filter(|record| record.logged_in && record.id != active)
            .map(|record| {
                AccountMenuRow::from_record(record, &active, self.account_photo(&record.id))
            })
            .collect();
        let online = matches!(self.connection, ConnectionState::Ready);
        let view = self.view;
        let mut data = AuthPageData {
            view,
            auth: &mut self.auth,
            login_page: &mut self.login_page,
            code_page: &mut self.code_page,
            password_page: &mut self.password_page,
            accounts: &accounts,
            online,
        };
        let actions = ui::layout::splash_login::show_auth_page(ui, &mut data);
        self.dispatch_splash_login_actions(actions);
    }

    /// 登录流程动作分发：复用已有的 TDLib 请求分发器，不在这里新增业务逻辑。
    fn dispatch_splash_login_actions(&mut self, actions: Vec<SplashLoginAction>) {
        for action in actions {
            self.dispatch_auth_actions(vec![action.into_auth()]);
        }
    }
}
