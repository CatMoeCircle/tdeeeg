//! 登录邮箱补全页（AuthorizationStateWaitEmailAddress）与邮箱验证码页
//! （AuthorizationStateWaitEmailCode）。
//!
//! 邮箱登录时 TDLib 要求先填邮箱，再校验邮件里的验证码。文案 key 用
//! `AddEmailTitle` / `AddEmailSubtitle` / `YourEmail` / `CheckYourEmail` /
//! `CheckYourEmailSubtitle` / `Code` / `OK`。

use eframe::egui::{Align, Layout, RichText, Ui, UiBuilder, Vec2};

use crate::auth::{AuthAction, AuthPending, AuthSession};
use crate::theme;
use crate::ui::components::icons::Icon;
use crate::ui::pages::login_form as form;

const EMAIL_ART: &str = "assets/animations/AuthorizationStateWaitEmailAddress.tgs";
const EMAIL_CODE_ART: &str = "assets/animations/AuthorizationStateWaitEmailCode.tgs";

/// 邮箱地址页：填一个可收信的地址，提交走 `setAuthenticationEmailAddress`。
pub fn address_ui(ui: &mut Ui, auth: &mut AuthSession) -> Vec<AuthAction> {
    let mut actions = Vec::new();
    let title = crate::i18n::tr("AddEmailTitle", "选择登录邮箱");
    let desc = crate::i18n::tr(
        "AddEmailSubtitle",
        "您将通过电子邮箱而非短信收取 Telegram 登录码。请输入您可以访问的电子邮箱地址。",
    );
    let col = form::column_rect(ui, 40.0, &title, &desc);
    let pending = auth.is_pending();
    let mut submit = false;

    ui.scope_builder(
        UiBuilder::new()
            .max_rect(col)
            .layout(Layout::top_down(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            form::art(ui, EMAIL_ART, Icon::Mail);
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
                &mut auth.email,
                &crate::i18n::tr("YourEmail", "您的电子邮箱"),
                false,
                pending,
                "login_email_address",
            );
            ui.add_space(8.0);

            let enabled = is_email_valid(&auth.email) && !pending;
            let clicked = form::button(ui, pending, enabled, &crate::i18n::tr("OK", "确定"));
            submit = clicked || form::submitted_with_enter(ui, &field);
        },
    );

    if submit && !pending {
        let address = auth.email.trim().to_owned();
        if is_email_valid(&address) {
            auth.set_pending(AuthPending::Email);
            actions.push(AuthAction::SetEmail(address));
        }
    }
    actions
}

/// 邮箱验证码页：输满位数自动提交（与手机验证码页一致），也可点「下一步」。
pub fn code_ui(ui: &mut Ui, auth: &mut AuthSession) -> Vec<AuthAction> {
    let mut actions = Vec::new();
    let info = auth.email_code_info().cloned().unwrap_or_default();
    let length = if info.length > 0 { info.length } else { 5 };
    let pattern = if info.email_pattern.is_empty() {
        crate::i18n::tr_own("您的邮箱")
    } else {
        info.email_pattern.clone()
    };
    let desc = crate::i18n::tr(
        "CheckYourEmailSubtitle",
        "请输入我们向您的邮箱 {0} 发送的验证码。",
    )
    .replace("{0}", &pattern);
    let title = crate::i18n::tr("CheckYourEmail", "查看您的电子邮箱");
    let col = form::column_rect(ui, 40.0, &title, &desc);
    let pending = auth.is_pending();
    let mut submit = false;

    ui.scope_builder(
        UiBuilder::new()
            .max_rect(col)
            .layout(Layout::top_down(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            form::art(ui, EMAIL_CODE_ART, Icon::MailOpen);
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
                &mut auth.email_code,
                &crate::i18n::tr("Code", "验证码"),
                false,
                pending,
                "login_email_code",
            );
            if field.changed() {
                auth.email_code.retain(|ch| ch.is_ascii_digit());
                auth.email_code.truncate(length);
            }
            ui.add_space(8.0);

            let enabled = auth.email_code.len() == length && !pending;
            let clicked = form::button(ui, pending, enabled, &crate::i18n::tr("OK", "确定"));

            // 输满自动提交：同一串数字只提交一次（失败解锁后不每帧重发）。
            let auto_id = ui.scope_id().with("login_email_code_last_auto");
            if auth.email_code.len() < length {
                ui.ctx()
                    .data_mut(|data| data.insert_temp(auto_id, String::new()));
            }
            let last_auto = ui
                .ctx()
                .data_mut(|data| data.get_temp::<String>(auto_id))
                .unwrap_or_default();
            let auto = !pending && auth.email_code.len() >= length && auth.email_code != last_auto;
            if auto {
                ui.ctx()
                    .data_mut(|data| data.insert_temp(auto_id, auth.email_code.clone()));
            }
            submit = clicked || form::submitted_with_enter(ui, &field) || auto;
        },
    );

    if submit && !pending && auth.email_code.len() == length {
        let code = auth.email_code.clone();
        auth.set_pending(AuthPending::EmailCode);
        actions.push(AuthAction::CheckEmailCode(code));
    }
    actions
}

fn is_email_valid(value: &str) -> bool {
    let value = value.trim();
    if value.len() > 254 || value.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    if local.is_empty()
        || local.len() > 64
        || local.starts_with('.')
        || local.ends_with('.')
        || local.contains("..")
    {
        return false;
    }
    if domain.is_empty()
        || domain.len() > 253
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
    {
        return false;
    }
    domain.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
    })
}

#[cfg(test)]
mod tests {
    use super::is_email_valid;

    #[test]
    fn validates_common_email_shapes() {
        assert!(is_email_valid("user@example.com"));
        assert!(is_email_valid("first.last+tag@example.co.uk"));
        assert!(!is_email_valid("user@localhost"));
        assert!(!is_email_valid("user@@example.com"));
        assert!(!is_email_valid("user..name@example.com"));
        assert!(!is_email_valid("user@-example.com"));
        assert!(!is_email_valid("user name@example.com"));
    }
}
