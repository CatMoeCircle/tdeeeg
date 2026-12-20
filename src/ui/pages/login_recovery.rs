//! 两步验证密码恢复页（忘记密码 → 邮箱恢复码，仍处于 WaitPassword 授权态）。
//!
//! 标题 `LoginPassword`、说明
//! `RestoreEmailSentInfo`、验证码输入（`PasswordCode`）、`OK` 提交。TDLib 的
//! `recoverAuthenticationPassword` 在 `new_password` 为空时停用两步验证密码，
//! / Telegram 的恢复流程一致；用户之后可在设置里重新设置密码。

use eframe::egui::{Align, Layout, RichText, Ui, UiBuilder, Vec2};

use crate::auth::{AuthAction, AuthPending, AuthSession};
use crate::theme;
use crate::ui::components::icons::Icon;
use crate::ui::pages::login_form as form;

/// 恢复页沿用密码猴动画（授权态同一组素材）；缺失时 Lock 兜底。
const ART_PATH: &str = "assets/animations/AuthorizationStateWaitPassword.tgs";

pub fn ui(ui: &mut Ui, auth: &mut AuthSession) -> Vec<AuthAction> {
    let mut actions = Vec::new();
    let pattern = if auth.recovery_email_pattern.is_empty() {
        auth.password_info()
            .map(|info| info.recovery_email_pattern.clone())
            .unwrap_or_default()
    } else {
        auth.recovery_email_pattern.clone()
    };
    let title = crate::i18n::tr("LoginPassword", "UseProxyPassword");
    let base = crate::i18n::tr(
        "RestoreEmailSentInfo",
        "RestoreEmailSentInfo",
    );
    let desc = if pattern.is_empty() {
        base
    } else {
        format!("{base}（{pattern}）")
    };
    let col = form::column_rect(ui, 40.0, &title, &desc);
    let pending = auth.is_pending();
    let mut submit = false;

    ui.scope_builder(
        UiBuilder::new()
            .max_rect(col)
            .layout(Layout::top_down(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            form::art(ui, ART_PATH, Icon::Lock);
            ui.add_space(8.0);
            ui.label(
                RichText::new(&title)
                    .size(20.0)
                    .strong()
                    .color(theme::text_primary()),
            );
            ui.add_space(8.0);
            ui.label(RichText::new(&desc).size(14.0).color(theme::text_muted()));
            ui.add_space(24.0);

            let field = form::input(
                ui,
                &mut auth.recovery_code,
                &crate::i18n::tr("PasswordCode", "PasswordCode"),
                false,
                pending,
                "login_password_recovery",
            );
            if field.changed() {
                auth.recovery_code.retain(|ch| ch.is_ascii_digit());
                auth.recovery_code.truncate(6);
            }
            ui.add_space(8.0);

            let enabled = auth.recovery_code.len() == 6 && !pending;
            let clicked = form::button(ui, pending, enabled, &crate::i18n::tr("OK", "OK"));
            submit = clicked || form::submitted_with_enter(ui, &field);
        },
    );

    if submit && !pending && auth.recovery_code.len() == 6 {
        let code = auth.recovery_code.clone();
        auth.set_pending(AuthPending::PasswordRecover);
        actions.push(AuthAction::RecoverPassword(code));
    }
    actions
}
