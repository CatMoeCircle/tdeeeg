//! 确认弹窗与邀请链接编辑弹窗。
//!
//! 包含 confirm_dialog 与 invite_edit_dialog。

use crate::theme;
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use super::prims::{label_text, page_hint, single_field, switch_text_row, truncate_text, unix_now};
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
    let about = confirm.about(kind);
    let primary_label = confirm.primary_label(kind);
    let outcome = kit::modal_dialog(
        ui.ctx(),
        "group_edit_confirm",
        &confirm.title(kind),
        384.0,
        |ui| {
            // 说明文字 mt-2 text-sm text-gray-500，按可用宽度换行。
            let mut job = egui::text::LayoutJob::single_section(
                about.clone(),
                egui::TextFormat {
                    font_id: FontId::proportional(14.0),
                    color: theme::text_muted(),
                    ..Default::default()
                },
            );
            job.wrap.max_width = ui.available_width();
            let galley = ui.painter().layout_job(job);
            let height = galley.size().y;
            ui.painter()
                .galley(ui.cursor().min, galley, theme::text_muted());
            ui.add_space(height);
        },
        Some(|ui: &mut Ui| {
            // footer：取消（ghost）+ 删除 / 退出（红底白字 bg-red-500）。
            let mut choice = kit::ModalChoice::None;
            let g = ui.painter().layout_no_wrap(
                primary_label.clone(),
                FontId::proportional(14.0),
                Color32::WHITE,
            );
            let (rect, resp) = ui.allocate_exact_size(
                Vec2::new((g.size().x + 32.0).max(88.0), 36.0),
                Sense::click(),
            );
            let fill = if resp.hovered() {
                Color32::from_rgb(0xdc, 0x26, 0x26)
            } else {
                Color32::from_rgb(0xef, 0x44, 0x44)
            };
            ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
            ui.painter().galley(
                Pos2::new(
                    rect.center().x - g.size().x * 0.5,
                    rect.center().y - g.size().y * 0.5,
                ),
                g,
                Color32::WHITE,
            );
            if resp.clicked() {
                choice = kit::ModalChoice::Primary;
            }
            if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                choice = kit::ModalChoice::Close;
            }
            choice
        }),
    );
    if outcome.closed {
        state.confirm = None;
        state.revoke_link = None;
        return;
    }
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
        }
    }
}

// ── 通用行控件 / 小工具 ─────────────────────────────────────

/// 编辑邀请链接弹窗：名称 + 人数上限 + 保存（inviteLinkEdit 弹窗的等价物）。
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
        crate::i18n::tr_owned("own.web.invitelinkedit_createtitle_681af247")
    } else {
        crate::i18n::tr_owned("own.web.edit_invite_link_d4cf0da4")
    };
    let mut save = false;
    let outcome = kit::modal_dialog(
        ui.ctx(),
        "group_edit_invite_edit",
        &title,
        384.0,
        |ui| {
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 62.0), Sense::hover());
            label_text(ui, &crate::i18n::tr_owned("own.web.link_name_1f67903a"));
            single_field(
                ui,
                Rect::from_min_size(
                    Pos2::new(rect.left(), rect.top() + 20.0),
                    Vec2::new(width, 36.0),
                ),
                &crate::i18n::tr_owned("own.web.invitelinkedit_nameplaceholder_082bc83a"),
                &mut draft.name,
                true,
            );
            let (row, _) = ui.allocate_exact_size(Vec2::new(width, 48.0), Sense::hover());
            widgets::text(
                ui,
                Pos2::new(row.left(), row.center().y - 8.0),
                &crate::i18n::tr_owned("own.web.member_limit_2ab78983"),
                14.0,
                theme::text_primary(),
            );
            let mut limit = draft.member_limit;
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(
                Pos2::new(row.right() - 176.0, row.center().y - 14.0),
                Vec2::new(160.0, 28.0),
            )));
            if kit::number_field(&mut child, &mut limit, 160.0, 1.0) {
                draft.member_limit = limit.min(100_000);
            }
            page_hint(
                ui,
                &crate::i18n::tr_owned("own.profile.means_unlimited_22f4a67d"),
            );

            // 有效期：永久 / 1 天 / 7 天 / 30 天（TDLib 的 expiration_date 是绝对 Unix 秒）。
            ui.add_space(6.0);
            let (label_row, _) = ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::hover());
            widgets::text(
                ui,
                Pos2::new(label_row.left(), label_row.top() + 1.0),
                &crate::i18n::tr_owned("own.profile.xpiry_222460c0"),
                14.0,
                theme::text_primary(),
            );
            let (chips, _) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::hover());
            let now = unix_now();
            let mut chip_x = chips.left();
            for (secs, label) in [
                (0_i32, crate::i18n::tr_owned("own.profile.ever_40975243")),
                (86_400_i32, crate::i18n::tr_owned("own.web.1_day_11f478b6")),
                (
                    604_800_i32,
                    crate::i18n::tr_owned("own.web.7_days_e45a8107"),
                ),
                (
                    2_592_000_i32,
                    crate::i18n::tr_owned("own.web.30_days_9401eee7"),
                ),
            ] {
                let g = ui.painter().layout_no_wrap(
                    label.clone(),
                    FontId::proportional(13.0),
                    theme::text_primary(),
                );
                let w = g.size().x + 22.0;
                let chip =
                    Rect::from_min_size(Pos2::new(chip_x, chips.top() + 3.0), Vec2::new(w, 28.0));
                let selected = if draft.expiration_date == 0 {
                    secs == 0
                } else {
                    secs > 0 && (draft.expiration_date - now - secs).abs() < 90_000
                };
                let resp = ui.interact(
                    chip,
                    ui.scope_id().with(("invite_expiry", secs)),
                    Sense::click(),
                );
                let fill = if selected {
                    theme::brand()
                } else if resp.hovered() {
                    theme::list_hover()
                } else {
                    theme::card_bg()
                };
                ui.painter().rect_filled(chip, CornerRadius::same(14), fill);
                if !selected {
                    ui.painter().rect_stroke(
                        chip,
                        CornerRadius::same(14),
                        Stroke::new(1.0, theme::divider()),
                        StrokeKind::Inside,
                    );
                }
                let fg = if selected {
                    theme::on_brand()
                } else {
                    theme::text_primary()
                };
                let g = ui
                    .painter()
                    .layout_no_wrap(label, FontId::proportional(13.0), fg);
                ui.painter().galley(
                    Pos2::new(
                        chip.center().x - g.size().x * 0.5,
                        chip.center().y - g.size().y * 0.5,
                    ),
                    g,
                    fg,
                );
                if resp.clicked() {
                    draft.expiration_date = if secs == 0 { 0 } else { now + secs };
                }
                chip_x += w + 8.0;
            }

            ui.add_space(4.0);
            let mut join = draft.creates_join_request;
            if switch_text_row(
                ui,
                &crate::i18n::tr_owned("own.profile.equire_admin_approval_4f9aa7cb"),
                Some(&crate::i18n::tr_owned(
                    "own.profile.embers_must_be_approved_by_an_admi_694e02e0",
                )),
                false,
                &mut join,
            ) {
                draft.creates_join_request = join;
            }
        },
        Some(|ui: &mut Ui| {
            let mut choice = kit::ModalChoice::None;
            if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                choice = kit::ModalChoice::Close;
            }
            if kit::button(ui, &crate::i18n::tr("Save", "Save"), true) {
                save = true;
                choice = kit::ModalChoice::Primary;
            }
            choice
        }),
    );
    if save {
        out.push(GroupEditAction::SaveInviteLink {
            link: draft.link,
            name: draft.name.trim().to_owned(),
            member_limit: draft.member_limit,
            expiration_date: draft.expiration_date,
            creates_join_request: draft.creates_join_request,
        });
        return;
    }
    if !outcome.closed {
        // 弹窗还开着：草稿放回去，下一帧继续渲染。
        state.invite_edit = Some(draft);
    }
}

/// 管理员权限弹窗：设管理员 / 修改现有管理员权限。
///
/// 打开来源：成员页右键「设为管理员」、管理员页点行 / 右键「管理员权限」
/// （`menu::consume_page_local_actions`：已是管理员的先由 App 拉 getChatMember 拿当前 rights，
/// 新管理员直接用默认权限位）。
pub(super) fn admin_rights_dialog(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let Some(mut draft) = state.admin_edit.take() else {
        return;
    };
    let channel = data.kind.is_channel();
    let forum = data.is_forum;
    let supergroup = data.kind.is_supergroup();
    let mut save = false;
    let mut demote = false;
    let title = if draft.existing {
        crate::i18n::tr("EditAdminRights", "EditAdmin")
    } else {
        crate::i18n::tr("SetAsAdmin", "SetAsAdmin")
    };
    let outcome = kit::modal_dialog(
        ui.ctx(),
        "group_edit_admin_rights",
        &title,
        440.0,
        |ui| {
            // 目标成员身份行：40 圆形头像 + 名字。
            let (identity, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::hover());
            let avatar = Rect::from_center_size(
                Pos2::new(identity.left() + 20.0, identity.center().y),
                Vec2::splat(40.0),
            );
            crate::ui::components::avatars::paint(
                ui,
                avatar,
                &draft.name,
                theme::avatar_color_index(&draft.name) as u8,
                draft.photo.as_ref(),
                100,
                false,
                crate::tdlib::queue::Priority::High,
            );
            truncate_text(
                ui,
                Pos2::new(avatar.right() + 12.0, identity.center().y - 9.5),
                &draft.name,
                14.0,
                theme::text_primary(),
                (identity.right() - avatar.right() - 12.0).max(40.0),
            );
            ui.add_space(8.0);
            let mut rights = draft.rights;
            let toggle = |ui: &mut Ui, label: String, value: &mut bool| {
                let mut on = *value;
                if switch_text_row(ui, &label, None, false, &mut on) {
                    *value = on;
                }
            };
            toggle(
                ui,
                if channel {
                    crate::i18n::tr("EditAdminChangeChannelInfo", "EditAdminChangeChannelInfo")
                } else {
                    crate::i18n::tr("EditAdminChangeGroupInfo", "EditAdminChangeGroupInfo")
                },
                &mut rights.can_change_info,
            );
            if channel {
                toggle(
                    ui,
                    crate::i18n::tr("EditAdminPostMessages", "EventLogPromotedPostMessages"),
                    &mut rights.can_post_messages,
                );
                toggle(
                    ui,
                    crate::i18n::tr("EditAdminEditMessages", "EventLogPromotedEditMessages"),
                    &mut rights.can_edit_messages,
                );
            }
            toggle(
                ui,
                if channel {
                    crate::i18n::tr("EditAdminDeleteMessages", "DeleteSingleMessagesTitle")
                } else {
                    crate::i18n::tr("EditAdminGroupDeleteMessages", "DeleteSingleMessagesTitle")
                },
                &mut rights.can_delete_messages,
            );
            toggle(
                ui,
                crate::i18n::tr("EditAdminBanUsers", "EventLogPromotedBanUsers"),
                &mut rights.can_restrict_members,
            );
            toggle(
                ui,
                crate::i18n::tr("EditAdminAddUsers", "邀请用户"),
                &mut rights.can_invite_users,
            );
            if !channel {
                toggle(
                    ui,
                    crate::i18n::tr("EditAdminPinMessages", "PinnedMessage"),
                    &mut rights.can_pin_messages,
                );
            }
            if forum {
                // 语言包没有话题管理位的独立 key，自有 key。
                toggle(
                    ui,
                    crate::i18n::tr_owned("ManageTopicsPermission"),
                    &mut rights.can_manage_topics,
                );
            }
            toggle(
                ui,
                crate::i18n::tr_owned("EventLogPromotedManageCall"),
                &mut rights.can_manage_video_chats,
            );
            toggle(
                ui,
                crate::i18n::tr("EditAdminAddAdmins", "ChannelAddAdmin"),
                &mut rights.can_promote_members,
            );
            if channel && data.direct_messages_enabled {
                toggle(
                    ui,
                    crate::i18n::tr("EditAdminManageDirect", "EditAdminManageDirect"),
                    &mut rights.can_manage_direct_messages,
                );
            }
            if supergroup && !channel {
                // 语言包没有匿名管理位的独立 key，自有 key。
                toggle(
                    ui,
                    crate::i18n::tr_owned("own.web.groupedit_rightanonymous_84b2b58e"),
                    &mut rights.is_anonymous,
                );
            }
            draft.rights = rights;
        },
        Some(|ui: &mut Ui| {
            let mut choice = kit::ModalChoice::None;
            if draft.existing
                && kit::button(
                    ui,
                    &crate::i18n::tr("EditAdminRemoveAdmin", "撤销管理员"),
                    false,
                )
            {
                demote = true;
                choice = kit::ModalChoice::Close;
            }
            if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                choice = kit::ModalChoice::Close;
            }
            if kit::button(ui, &crate::i18n::tr("Save", "Save"), true) {
                save = true;
                choice = kit::ModalChoice::Primary;
            }
            choice
        }),
    );
    if demote {
        out.push(GroupEditAction::DemoteMember(draft.user_id));
        return;
    }
    if save {
        out.push(GroupEditAction::SaveAdminRights {
            user_id: draft.user_id,
            rights: draft.rights,
            custom_title: draft.custom_title.trim().to_owned(),
        });
        return;
    }
    if !outcome.closed {
        // 弹窗还开着：草稿放回去，下一帧继续渲染。
        state.admin_edit = Some(draft);
    }
}
