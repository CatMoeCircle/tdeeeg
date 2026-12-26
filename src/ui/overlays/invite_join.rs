//! 私密群 / 频道邀请链接的加入前确认弹窗。
//!
//! 点击邀请链接后，`checkChatInviteLink` 先返回目标会话资料；尚未加入时只展示
//! 本弹窗，用户确认后才发 `joinChatByInviteLink`。外壳统一走 `settings_kit::modal_dialog`（V5）。

use eframe::egui::{self, Align, Color32, Sense, Ui, Vec2};

use crate::store::models::AvatarPhoto;
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::settings_kit::{self as kit, ModalChoice};
use crate::ui::components::{avatars, widgets};

const DIALOG_WIDTH: f32 = 420.0;
const AVATAR_SIZE: f32 = 96.0;

/// 邀请确认弹窗的只读快照。
pub struct InviteJoinData<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub member_count: i32,
    pub is_channel: bool,
    pub requires_approval: bool,
    pub photo: Option<&'a AvatarPhoto>,
    pub accent: u8,
}

/// 用户在弹窗里的选择。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteJoinAction {
    Confirm,
    Cancel,
}

/// 绘制邀请确认弹窗；无动作返回 `None`。
pub fn show(ctx: &egui::Context, data: &InviteJoinData<'_>) -> Option<InviteJoinAction> {
    let title = data.title.trim();
    let title = if title.is_empty() {
        crate::i18n::tr_owned("InviteLink")
    } else {
        title.to_owned()
    };
    let status = if data.member_count > 0 {
        if data.is_channel {
            crate::i18n::tr_plural("Subscribers", "{n} 位订阅者", i64::from(data.member_count))
        } else {
            crate::i18n::tr_plural("Members", "{n} 位成员", i64::from(data.member_count))
        }
    } else {
        String::new()
    };
    let approval_note = if data.requires_approval {
        if data.is_channel {
            crate::i18n::tr_owned("RequestToJoinChannelSentDescription")
        } else {
            crate::i18n::tr_owned("RequestToJoinGroupSentDescription")
        }
    } else {
        String::new()
    };
    let primary_label = if data.requires_approval {
        "RequestToJoin"
    } else if data.is_channel {
        "ChannelJoin"
    } else {
        "JoinGroup"
    };
    let description = data.description.trim().to_owned();

    let outcome = kit::modal_dialog(
        ctx,
        "invite-join-confirm",
        "InviteLink",
        DIALOG_WIDTH,
        |ui| {
            ui.vertical_centered(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(AVATAR_SIZE), Sense::hover());
                avatars::paint(
                    ui,
                    rect,
                    &title,
                    data.accent,
                    data.photo,
                    100,
                    false,
                    Priority::High,
                );
            });
            ui.add_space(10.0);
            centered_wrapped(
                ui,
                &title,
                17.0,
                theme::text_primary(),
                theme::TextWeight::Bold,
            );
            if !status.is_empty() {
                ui.add_space(4.0);
                centered_wrapped(
                    ui,
                    &status,
                    13.0,
                    theme::text_muted(),
                    theme::TextWeight::Regular,
                );
            }
            if !description.is_empty() {
                ui.add_space(12.0);
                centered_wrapped(
                    ui,
                    &description,
                    13.5,
                    theme::text_primary(),
                    theme::TextWeight::Regular,
                );
            }
            if !approval_note.is_empty() {
                ui.add_space(12.0);
                centered_wrapped(
                    ui,
                    &approval_note,
                    13.0,
                    theme::text_muted(),
                    theme::TextWeight::Regular,
                );
            }
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            if kit::button(ui, primary_label, true) {
                return ModalChoice::Primary;
            }
            if kit::button(ui, "Cancel", false) {
                return ModalChoice::Close;
            }
            ModalChoice::None
        }),
    );

    if outcome.primary {
        Some(InviteJoinAction::Confirm)
    } else if outcome.closed {
        Some(InviteJoinAction::Cancel)
    } else {
        None
    }
}

/// 居中自动换行文字；内容已是最终文案，不允许再次按语言包反查。
fn centered_wrapped(ui: &mut Ui, text: &str, size: f32, color: Color32, weight: theme::TextWeight) {
    let width = ui.available_width();
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        theme::font(size, weight),
        color,
        width.max(8.0),
    );
    job.halign = Align::Center;
    job.wrap.break_anywhere = false;
    let galley = ui.painter().layout_job(job);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, galley.size().y), Sense::hover());
    widgets::paint_wrapped(ui, rect.center_top(), &galley, color);
}
