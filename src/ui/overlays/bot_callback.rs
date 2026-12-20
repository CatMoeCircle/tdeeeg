//! Bot 内联按钮回调的 Alert 弹窗。
//!
//! `callbackQueryAnswer.show_alert = true` 表示必须用弹窗而不是 Toast 展示；
//! 外壳统一走 `settings_kit::modal_dialog`（V5）。

use eframe::egui::{self, Sense, Ui, Vec2};

use crate::theme;
use crate::ui::components::settings_kit::{self as kit, ModalChoice};
use crate::ui::components::widgets;

/// 一条待展示的机器人回调 Alert：标题取会话名，正文是 TDLib 返回的纯文本。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub title: String,
    pub text: String,
}

/// 绘制 Alert；返回 `true` 表示用户关闭了弹窗（点 OK / 右上角关闭 / 点遮罩 / Esc）。
pub fn show_alert(ctx: &egui::Context, alert: &Alert) -> bool {
    let title = if alert.title.trim().is_empty() {
        "Telegram"
    } else {
        alert.title.trim()
    };
    let ok_label = crate::i18n::tr_owned("OK");
    let outcome = kit::modal_dialog(
        ctx,
        "bot-callback-alert",
        title,
        420.0,
        |ui| {
            let width = ui.available_width();
            // 机器人回包是动态文本，不能走会按翻译表反查的 wrap_galley。
            let galley =
                widgets::wrap_galley_raw(ui, &alert.text, 13.0, theme::text_primary(), width);
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(width, galley.size().y.max(20.0)), Sense::hover());
            widgets::paint_wrapped(ui, rect.min, &galley, theme::text_primary());
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            if kit::button(ui, &ok_label, true) {
                ModalChoice::Primary
            } else {
                ModalChoice::None
            }
        }),
    );
    outcome.closed || outcome.primary
}
