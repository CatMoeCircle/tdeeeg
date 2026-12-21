//! 群组编辑页的确认与邀请链接弹窗。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use eframe::egui::{self, FontId, Pos2, Rect, Sense, Ui, Vec2};

use super::prims::{self, single_field, switch_text_row, unix_now};
use super::state::{GroupConfirm, GroupEditAction, GroupEditOutcome, GroupEditState};
use super::types::GroupEditData;

/// 删除 / 退出 / 撤销链接确认弹窗。
pub(super) fn confirm_dialog(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let Some(confirm) = state.confirm else {
        return;
    };
    let kind = data.kind;
    let title = confirm.title(kind);
    let about = confirm.about(kind);
    let primary_label = confirm.primary_label(kind);
    let outcome = kit::modal_dialog(
        ui.ctx(),
        "group_edit_confirm",
        &title,
        420.0,
        |ui| {
            let width = ui.available_width();
            let mut job = egui::text::LayoutJob::single_section(
                about.clone(),
                egui::TextFormat {
                    font_id: FontId::proportional(14.0),
                    color: theme::text_muted(),
                    ..Default::default()
                },
            );
            job.wrap.max_width = (width - 58.0).max(120.0);
            let galley = ui.painter().layout_job(job);
            let row_h = galley.size().y.max(44.0);
            let (row, _) = ui.allocate_exact_size(Vec2::new(width, row_h), Sense::hover());
            let center = Pos2::new(row.left() + 22.0, row.center().y);
            ui.painter().circle_filled(
                center,
                22.0,
                theme::blend(theme::card_bg(), theme::error(), 0.16),
            );
            icons::paint(
                ui,
                Icon::AlertTriangle,
                Rect::from_center_size(center, Vec2::splat(21.0)),
                theme::error(),
            );
            ui.painter().galley(
                Pos2::new(row.left() + 56.0, row.center().y - galley.size().y * 0.5),
                galley,
                theme::text_muted(),
            );
        },
        Some(|ui: &mut Ui| {
            let mut choice = kit::ModalChoice::None;
            if kit::button_danger(ui, &primary_label, true) {
                choice = kit::ModalChoice::Primary;
            }
            if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                choice = kit::ModalChoice::Close;
            }
            choice
        }),
    );
    if outcome.primary {
        state.confirm = None;
        match confirm {
            GroupConfirm::Delete => out.push(GroupEditAction::DeleteChat),
            GroupConfirm::Leave => out.push(GroupEditAction::LeaveChat),
            GroupConfirm::RevokeInviteLink => {
                if let Some(link) = state.revoke_link.take() {
                    out.push(GroupEditAction::RevokeInviteLink(link));
                }
            }
            GroupConfirm::DiscardChanges => {
                if state.page == super::types::GroupEditPage::Root {
                    out.push(GroupEditAction::Back);
                } else {
                    out.push(GroupEditAction::BackToRoot);
                }
            }
        }
        state.revoke_link = None;
    } else if outcome.closed {
        state.confirm = None;
        state.revoke_link = None;
    }
}

/// 创建 / 编辑邀请链接弹窗。
pub(super) fn invite_edit_dialog(
    ui: &mut Ui,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let Some(mut draft) = state.invite_edit.take() else {
        return;
    };
    let creating = draft.link.is_empty();
    let title = if creating {
        crate::i18n::tr_owned("own.common.create_invite_link")
    } else {
        crate::i18n::tr_owned("own.common.edit_invite_link")
    };
    let mut save = false;
    let outcome = kit::modal_dialog(
        ui.ctx(),
        "group_edit_invite_edit",
        &title,
        440.0,
        |ui| {
            let width = ui.available_width();
            if !creating && !draft.link.is_empty() {
                prims::truncate_text(
                    ui,
                    ui.cursor().min,
                    &draft.link,
                    12.0,
                    theme::text_faint(),
                    width,
                );
                ui.add_space(22.0);
            }

            let (name_block, _) = ui.allocate_exact_size(Vec2::new(width, 62.0), Sense::hover());
            prims::truncate_text(
                ui,
                Pos2::new(name_block.left(), name_block.top() + 1.0),
                &crate::i18n::tr_owned("own.common.link_name"),
                12.0,
                theme::text_faint(),
                width,
            );
            single_field(
                ui,
                Rect::from_min_size(
                    Pos2::new(name_block.left(), name_block.top() + 20.0),
                    Vec2::new(width, 38.0),
                ),
                &crate::i18n::tr_owned("own.common.name_optional"),
                &mut draft.name,
                true,
            );

            ui.add_space(14.0);
            let mut join_request = draft.creates_join_request;
            let limit_disabled = join_request;
            if limit_disabled {
                draft.member_limit = 0;
            }
            let (limit_row, _) = ui.allocate_exact_size(Vec2::new(width, 48.0), Sense::hover());
            prims::truncate_text(
                ui,
                Pos2::new(limit_row.left(), limit_row.center().y - 9.0),
                &crate::i18n::tr_owned("own.common.member_limit"),
                14.0,
                if limit_disabled {
                    theme::text_faint()
                } else {
                    theme::text_primary()
                },
                (width - 190.0).max(80.0),
            );
            let field_rect = Rect::from_min_size(
                Pos2::new(limit_row.right() - 160.0, limit_row.center().y - 18.0),
                Vec2::new(160.0, 36.0),
            );
            if limit_disabled {
                ui.painter()
                    .rect_filled(field_rect, 8.0, theme::segmented_track());
                prims::truncate_text(
                    ui,
                    Pos2::new(field_rect.left() + 12.0, field_rect.center().y - 9.0),
                    "0",
                    14.0,
                    theme::text_faint(),
                    field_rect.width() - 24.0,
                );
            } else {
                let mut limit = draft.member_limit;
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(field_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                if kit::number_field(&mut child, &mut limit, 160.0, 1.0) {
                    draft.member_limit = limit.min(100_000);
                }
            }
            ui.add_space(2.0);
            prims::page_hint(ui, &crate::i18n::tr_owned("own.profile.means_unlimited"));

            ui.add_space(14.0);
            prims::label_text(ui, &crate::i18n::tr_owned("own.profile.expiry"));
            ui.add_space(6.0);
            let now = unix_now();
            let labels = [
                crate::i18n::tr_owned("own.profile.never"),
                crate::i18n::tr_owned("own.common.1_day"),
                crate::i18n::tr_owned("own.common.7_days"),
                crate::i18n::tr_owned("own.common.30_days"),
            ];
            let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            let durations = [0_i32, 86_400, 604_800, 2_592_000];
            let mut selected = if draft.expiration_date <= 0 {
                0
            } else {
                durations
                    .iter()
                    .enumerate()
                    .skip(1)
                    .min_by_key(|(_, seconds)| {
                        (i64::from(draft.expiration_date) - i64::from(now) - i64::from(**seconds))
                            .abs()
                    })
                    .map(|(index, _)| index)
                    .unwrap_or(0)
            };
            if kit::pill_group(ui, "group_invite_expiry", &label_refs, &mut selected) {
                draft.expiration_date = if durations[selected] == 0 {
                    0
                } else {
                    now.saturating_add(durations[selected])
                };
            }

            ui.add_space(12.0);
            if switch_text_row(
                ui,
                &crate::i18n::tr_owned("own.profile.require_admin_approval"),
                None,
                false,
                &mut join_request,
            ) {
                draft.creates_join_request = join_request;
                if join_request {
                    draft.member_limit = 0;
                }
            }
        },
        Some(|ui: &mut Ui| {
            let mut choice = kit::ModalChoice::None;
            if kit::button(ui, &crate::i18n::tr("Save", "Save"), true) {
                save = true;
                choice = kit::ModalChoice::Primary;
            }
            if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                choice = kit::ModalChoice::Close;
            }
            choice
        }),
    );
    if save {
        state.invite_edit = None;
        out.push(GroupEditAction::SaveInviteLink {
            link: draft.link,
            name: draft.name.trim().to_string(),
            member_limit: if draft.creates_join_request {
                0
            } else {
                draft.member_limit
            },
            expiration_date: draft.expiration_date,
            creates_join_request: draft.creates_join_request,
        });
        return;
    }
    if !outcome.closed {
        state.invite_edit = Some(draft);
    }
}
