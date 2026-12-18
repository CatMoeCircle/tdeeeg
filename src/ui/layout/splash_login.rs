//! 开屏 / 登录流程的动作式 UI 组件（契约见 docs/ui-action-contract.md）。
//!
//! 绘制继续复用 `ui::layout::splash` / `ui::pages::login*` / `ui::pages::login_settings`；本模块只做
//! 「装配只读数据 → 调页面函数 → 把页面产出的 AuthAction 包成 SplashLoginAction」。
//! 不碰 TDLib、不读写 App 字段、不做业务判断。

use eframe::egui::{self, Color32, Rect, Ui};

use crate::auth::{AuthAction, AuthSession, AuthView};
use crate::settings::{LangPackInfo, Settings};
use crate::ui::layout::splash;
use crate::ui::overlays::account_menu::AccountMenuRow;
use crate::ui::pages::login::{self, LoginPage};
use crate::ui::pages::login_code::{self, CodePage};
use crate::ui::pages::login_email;
use crate::ui::pages::login_password::{self, PasswordPage};
use crate::ui::pages::login_recovery;
use crate::ui::pages::login_register;
use crate::ui::pages::login_settings::{self, LoginSettings};

/// 开屏绘制数据（全部只读借用）。
pub struct SplashData<'a> {
    pub auth: &'a AuthSession,
    pub boot_error: Option<&'a str>,
    /// 连接状态文案；等待网络时调用方传空串。
    pub connection: &'a str,
    /// 示例数据构建的补充说明；正式构建恒为 None。
    pub note: Option<&'a str>,
    pub elapsed: std::time::Duration,
    pub alpha: f32,
    /// 开屏遮罩底色（非退场阶段整块铺底，退场阶段作环形遮罩底色）。
    pub curtain: Color32,
}

/// 登录流程页面的绘制数据。
///
/// 页面本地状态（输入框、二维码、倒计时等）本身就在 `login_page` / `code_page` /
/// `password_page` 里，由 App 持有；这里按需可变借用，画完状态留在原处。
pub struct AuthPageData<'a> {
    pub view: AuthView,
    pub auth: &'a mut AuthSession,
    pub login_page: &'a mut LoginPage,
    pub code_page: &'a mut CodePage,
    pub password_page: &'a mut PasswordPage,
    /// 其它已登录账户（不含当前登录中的账户），供登录页切换账户入口使用。
    pub accounts: &'a [AccountMenuRow],
    /// TDLib 连接是否就绪（二维码等待态文案）。
    pub online: bool,
}

/// 本区域唯一对外输出：登录请求统一转交给 App 的 `dispatch_auth_actions`。
///
/// 只派生 `Clone/Debug`：内层 `AuthAction`（`src/auth.rs`，非本区域文件）没有
/// `PartialEq`，这里不能凭空补上。
#[derive(Clone, Debug)]
pub enum SplashLoginAction {
    /// 页面产生的登录请求（发号码 / 验证码 / 密码 / 重取二维码…）。
    Auth(AuthAction),
}

impl From<AuthAction> for SplashLoginAction {
    fn from(action: AuthAction) -> Self {
        Self::Auth(action)
    }
}

impl SplashLoginAction {
    /// 取出底层登录请求，交给 App 已有的分发器。
    pub fn into_auth(self) -> AuthAction {
        match self {
            Self::Auth(action) => action,
        }
    }
}

/// 画开屏（含退场遮罩）。`rect` 是绘制区域（桌面=标题栏以下的正文区，安卓=整窗）。
/// 返回 0 或 1 条动作。
pub fn show_splash(ui: &mut Ui, rect: Rect, data: &SplashData<'_>) -> Vec<SplashLoginAction> {
    let action = ui
        .scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            splash::draw(
                ui,
                data.auth,
                data.boot_error,
                data.connection,
                data.note,
                data.elapsed,
                data.alpha,
                data.curtain,
            )
        })
        .inner;
    action.into_iter().map(SplashLoginAction::from).collect()
}

/// 画登录设置弹窗（登录页「设置」）。未打开时不画、不产生动作。
pub fn show_login_settings(
    state: &mut LoginSettings,
    ctx: &egui::Context,
    settings: &mut Settings,
    lang_packs: &[LangPackInfo],
) -> Vec<SplashLoginAction> {
    login_settings::ui(state, ctx, settings, lang_packs)
        .into_iter()
        .map(SplashLoginAction::from)
        .collect()
}

/// 画当前登录流程页面（手机号 / 验证码 / 密码 / 注册 / 邮箱补全）。
pub fn show_auth_page(ui: &mut Ui, data: &mut AuthPageData<'_>) -> Vec<SplashLoginAction> {
    let actions = match data.view {
        AuthView::Login => login::ui(data.login_page, ui, data.auth, data.accounts, data.online),
        AuthView::Code => login_code::ui(data.code_page, ui, data.auth),
        AuthView::Register => login_register::ui(ui, data.auth),
        AuthView::EmailAddress => login_email::address_ui(ui, data.auth),
        AuthView::EmailCode => login_email::code_ui(ui, data.auth),
        AuthView::PasswordRecovery => login_recovery::ui(ui, data.auth),
        AuthView::Password => login_password::ui(data.password_page, ui, data.auth),
        // 开屏 / 主界面不在这里画。
        AuthView::Splash | AuthView::Main => Vec::new(),
    };
    actions.into_iter().map(SplashLoginAction::from).collect()
}
