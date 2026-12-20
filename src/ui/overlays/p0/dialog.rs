//! 消息管理类弹窗：删除、置顶、举报。

use std::cell::Cell;
use std::cell::RefCell;

use eframe::egui::{self, Rect, Sense, Ui, Vec2};

use crate::data::icons::Icon;
use crate::store::models::ChatKind;

use crate::theme;
use crate::ui::components::icons;
use crate::ui::components::settings_kit::{self, ModalChoice, ModalOutcome};
use crate::ui::components::widgets;

use super::common::{label, note, pos2, text_field, tr};
use super::state::{P0Action, P0Data, ReportDraft, ReportReason};

pub(super) fn render_delete(
    ctx: &egui::Context,
    ids: &[i64],
    revoke: &mut bool,
    can_revoke: bool,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    let revoke_ref = revoke;
    let revoke = RefCell::new(*revoke_ref);
    let actions_out = RefCell::new(Vec::new());
    let title_text = crate::i18n::tr("DeleteSingleMessagesTitle", "DeleteSingleMessagesTitle");
    let outcome = settings_kit::modal_dialog(
        ctx,
        "p0-delete-message",
        &title_text,
        420.0,
        |ui| {
            note(
                &mut *ui,
                &if ids.len() == 1 {
                    crate::i18n::tr("AreYouSureDeleteSingleMessage", "AreYouSureDeleteSingleMessage")
                } else {
                    crate::i18n::tr("AreYouSureDeleteFewMessages", "AreYouSureUnsaveFewMessages")
                },
                theme::text_muted(),
            );
            ui.add_space(12.0);
            // 只有私聊 / 普通群（非频道 / 收藏）
            // 且消息全部可 revoke 时才显示「也为对方删除」开关。
            let kind = data
                .chats
                .iter()
                .find(|chat| Some(chat.id) == data.selected_chat)
                .map(|chat| chat.kind);
            let show_revoke = can_revoke
                && matches!(
                    kind,
                    Some(ChatKind::Private | ChatKind::Group | ChatKind::Bot | ChatKind::Secret)
                );
            if show_revoke {
                // 私聊用 DeleteMessagesOptionAlso（"同时为 {name} 删除"，name = 对方 first_name），
                // 群聊用 DeleteForAll（"为所有成员删除"）。
                let label = if kind == Some(ChatKind::Private) {
                    if let Some(name) = data.peer_name.as_deref().filter(|name| !name.is_empty()) {
                        crate::i18n::tr("DeleteMessagesOptionAlso", "同时为 {0} 删除")
                            .replace("{0}", name)
                    } else {
                        crate::i18n::tr("DeleteMessagesOptionAlso", "同时为 {0} 删除")
                            .replace("{0}", "")
                    }
                } else {
                    crate::i18n::tr("DeleteForAll", "DeleteForAll")
                };
                // 只有一行 checkbox，没有副标题；用空 desc 去掉说明行。
                let _ = settings_kit::switch_card(
                    &mut *ui,
                    &label,
                    "",
                    &mut *revoke.borrow_mut(),
                    Vec2::new(40.0, 24.0),
                );
            }
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            if settings_kit::button(&mut *ui, &tr("Delete"), true) {
                actions_out.borrow_mut().push(P0Action::Delete {
                    message_ids: ids.to_vec(),
                    revoke: *revoke.borrow(),
                });
            }
            if settings_kit::button(&mut *ui, &tr("Cancel"), false) {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );
    *revoke_ref = revoke.into_inner();
    actions.extend(actions_out.into_inner());
    outcome
}

pub(super) fn render_pin(
    ctx: &egui::Context,
    id: i64,
    disable_notification: &mut bool,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    let _ = data;
    let disable_ref = disable_notification;
    let disable_notification = RefCell::new(*disable_ref);
    let actions_out = RefCell::new(Vec::new());
    let outcome = settings_kit::modal_dialog(
        ctx,
        "p0-pin-message",
        "PinnedMessage",
        420.0,
        |ui| {
            note(
                &mut *ui,
                "PinMessageAlertChat",
                theme::text_muted(),
            );
            ui.add_space(12.0);
            let _ = settings_kit::switch_card(
                &mut *ui,
                "own.overlays.in_silently_1f216d83",
                "own.overlays.on_t_notify_members_483d4f6a",
                &mut *disable_notification.borrow_mut(),
                Vec2::new(40.0, 24.0),
            );
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            if settings_kit::button(&mut *ui, &tr("PinToTop"), true) {
                actions_out.borrow_mut().push(P0Action::Pin {
                    id,
                    disable_notification: *disable_notification.borrow(),
                });
            }
            if settings_kit::button(&mut *ui, &tr("Cancel"), false) {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );
    *disable_ref = disable_notification.into_inner();
    actions.extend(actions_out.into_inner());
    outcome
}

fn choice_row(ui: &mut Ui, text: &str, selected: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 10.0, theme::brand_soft());
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 10.0, theme::list_hover());
    }
    widgets::text(
        ui,
        pos2(rect.left() + 12.0, rect.center().y - 9.0),
        text,
        14.0,
        if selected {
            theme::brand()
        } else {
            theme::text_primary()
        },
    );
    if selected {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(
                pos2(rect.right() - 18.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::brand(),
        );
    }
    response.clicked()
}

pub(super) fn render_report(
    ctx: &egui::Context,
    draft: &mut ReportDraft,
    data: &P0Data<'_>,
    submitted: &mut bool,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    let _ = data;
    let draft_cell = RefCell::new(std::mem::take(draft));
    let submitted_ref = submitted;
    let submitted = Cell::new(*submitted_ref);
    let actions_out = RefCell::new(Vec::new());
    let outcome = settings_kit::modal_dialog(
        ctx,
        "p0-report-message",
        &crate::i18n::tr("ReportMessages", "ReportMessages"),
        420.0,
        |ui| {
            let mut draft = draft_cell.borrow_mut();
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 6.0);
            for reason in ReportReason::ALL {
                if choice_row(&mut *ui, &reason.label(), draft.reason == Some(reason)) {
                    draft.reason = Some(reason);
                }
            }
            label(&mut *ui, "Report2CommentOptional");
            text_field(
                &mut *ui,
                "report-comment",
                &mut draft.comment,
                "Report2Comment",
                true,
                255,
                -1.0,
            );
            if submitted.get() && draft.reason.is_none() {
                note(&mut *ui, "own.web.please_choose_a_report_reason_a895029a", theme::error());
            }
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            if settings_kit::button(&mut *ui, &tr("Report2"), true) {
                submitted.set(true);
                let draft = draft_cell.borrow();
                if let Some(reason) = draft.reason {
                    actions_out.borrow_mut().push(P0Action::Report {
                        id: draft.message_id,
                        reason,
                        comment: draft.comment.trim().to_owned(),
                    });
                }
            }
            if settings_kit::button(&mut *ui, &tr("Cancel"), false) {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );
    *draft = draft_cell.into_inner();
    *submitted_ref = submitted.get();
    actions.extend(actions_out.into_inner());
    outcome
}
