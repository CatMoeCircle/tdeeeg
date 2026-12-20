//! 注册页（AuthorizationStateWaitRegistration）。
//!
//! 首次用手机号登录的新账号
//! TDLib 要求补全名字；提交走 `registerUser`。文案 key 用
//! `YourName` / `RegisterText` / `FirstName` / `LastName` / `OK`。

use eframe::egui::{Align, Layout, RichText, Ui, UiBuilder, Vec2};

use crate::auth::{AuthAction, AuthPending, AuthSession};
use crate::theme;
use crate::ui::components::icons::Icon;
use crate::ui::pages::login_form as form;

const ART_PATH: &str = "assets/animations/AuthorizationStateWaitRegistration.tgs";

pub fn ui(ui: &mut Ui, auth: &mut AuthSession) -> Vec<AuthAction> {
    let mut actions = Vec::new();
    let title = crate::i18n::tr("YourName", "YourName");
    let desc = crate::i18n::tr("RegisterText", "RegisterText");
    let col = form::column_rect(ui, 88.0, &title, &desc);
    let pending = auth.is_pending();
    let mut submit = false;

    ui.scope_builder(
        UiBuilder::new()
            .max_rect(col)
            .layout(Layout::top_down(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            form::art(ui, ART_PATH, Icon::User);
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

            let first = form::input(
                ui,
                &mut auth.first_name,
                &crate::i18n::tr("FirstName", "FirstName"),
                false,
                pending,
                "login_register_focus",
            );
            if first.changed() {
                auth.first_name = auth.first_name.chars().take(255).collect();
            }
            ui.add_space(8.0);
            let last = form::input(
                ui,
                &mut auth.last_name,
                &crate::i18n::tr("LastName", "LastName"),
                false,
                pending,
                "login_register_focus",
            );
            if last.changed() {
                auth.last_name = auth.last_name.chars().take(255).collect();
            }
            ui.add_space(8.0);

            let enabled = !auth.first_name.trim().is_empty() && !pending;
            let clicked = form::button(ui, pending, enabled, &crate::i18n::tr("OK", "OK"));
            submit = clicked
                || form::submitted_with_enter(ui, &first)
                || form::submitted_with_enter(ui, &last);
        },
    );

    if submit && !pending {
        let first_name = auth.first_name.trim().to_owned();
        if !first_name.is_empty() {
            let last_name = auth.last_name.trim().to_owned();
            auth.set_pending(AuthPending::Register);
            actions.push(AuthAction::RegisterUser {
                first_name,
                last_name,
            });
        }
    }
    actions
}
