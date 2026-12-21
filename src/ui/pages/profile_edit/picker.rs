//! 成员选择弹窗：从现有成员中挑选新管理员或新的受限成员。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use eframe::egui::{CornerRadius, CursorIcon, Pos2, Rect, Sense, Ui, Vec2};

use super::members::{draft_admin, draft_restricted};
use super::motion;
use super::prims::{self, fade};
use super::state::{GroupEditAction, GroupEditOutcome, GroupEditState, MemberPickerMode};
use super::types::{GroupEditData, GroupMemberRow};

pub(super) fn member_picker_dialog(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let Some(mut picker) = state.member_picker.take() else {
        return;
    };
    let title = match picker.mode {
        MemberPickerMode::AddAdmin => crate::i18n::tr("ChannelAddAdmin", "Add Admin"),
        MemberPickerMode::AddRestriction => crate::i18n::tr("ChannelAddException", "Add Exception"),
    };
    let needle = picker.query.trim().to_lowercase();
    let candidates: Vec<&GroupMemberRow> = data
        .members
        .iter()
        .filter(|member| {
            !member.is_self
                && !member.is_creator
                && !member.is_admin
                && !member.deleted
                && match picker.mode {
                    MemberPickerMode::AddAdmin => true,
                    MemberPickerMode::AddRestriction => !member.is_restricted,
                }
                && (needle.is_empty()
                    || member.name.to_lowercase().contains(&needle)
                    || member.username.to_lowercase().contains(&needle))
        })
        .collect();

    let mut picked: Option<i64> = None;
    let outcome = kit::modal_dialog(
        ui.ctx(),
        "group_edit_member_picker",
        &title,
        500.0,
        |ui| {
            prims::search_field(
                ui,
                &mut picker.query,
                &crate::i18n::tr("Search", "Search"),
                ("group_member_picker_search", picker.mode as usize),
            );
            ui.add_space(10.0);
            let scroll_salt = ui.scope_id().with("group_member_picker_scroll");
            crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
            crate::ui::components::touch_scroll::vertical(scroll_salt)
                .max_height(360.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if candidates.is_empty() {
                        prims::empty_hint(ui, &crate::i18n::tr_owned("NoResult"));
                        return;
                    }
                    prims::app_card(ui, |ui| {
                        for (index, member) in candidates.iter().enumerate() {
                            if index > 0 {
                                prims::row_divider(ui);
                            }
                            if picker_row(ui, member) {
                                picked = Some(member.id);
                            }
                        }
                    });
                });
        },
        Some(|ui: &mut Ui| {
            if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                kit::ModalChoice::Close
            } else {
                kit::ModalChoice::None
            }
        }),
    );
    if outcome.closed && picked.is_none() {
        return;
    }
    if let Some(user_id) = picked {
        if let Some(member) = data.members.iter().find(|member| member.id == user_id) {
            match picker.mode {
                MemberPickerMode::AddAdmin => {
                    draft_admin(data, state, member);
                    out.push(GroupEditAction::OpenAdminRights(user_id));
                }
                MemberPickerMode::AddRestriction => {
                    draft_restricted(data, state, member);
                    out.push(GroupEditAction::OpenRestrictedMember(user_id));
                }
            }
        }
        return;
    }
    state.member_picker = Some(picker);
}

fn picker_row(ui: &mut Ui, member: &GroupMemberRow) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 66.0), Sense::click());
    let hover = motion::hover_amount(ui.ctx(), &resp, true);
    let press = motion::press_amount(ui.ctx(), &resp, true);
    let bg = hover.max(press * 0.78);
    if bg > 0.01 {
        ui.painter().with_clip_rect(rect).rect_filled(
            rect.shrink2(Vec2::new(4.0, 3.0)),
            CornerRadius::same(12),
            fade(prims::row_hover(), bg),
        );
    }
    let avatar = Rect::from_center_size(
        Pos2::new(rect.left() + 14.0 + 21.0, rect.center().y),
        Vec2::splat(42.0),
    );
    crate::ui::components::avatars::paint_account(
        ui,
        avatar,
        &member.name,
        member.accent,
        member.photo.as_ref(),
        member.deleted,
        100,
        false,
        crate::tdlib::queue::Priority::Low,
    );
    let text_left = avatar.right() + 12.0;
    let text_w = (rect.right() - 42.0 - text_left).max(40.0);
    prims::truncate_text(
        ui,
        Pos2::new(text_left, rect.center().y - 18.0),
        &member.name,
        14.5,
        theme::text_primary(),
        text_w,
    );
    let secondary = if !member.username.is_empty() {
        format!("@{}", member.username)
    } else {
        member.status.clone()
    };
    prims::truncate_text(
        ui,
        Pos2::new(text_left, rect.center().y + 3.0),
        &secondary,
        12.0,
        theme::text_faint(),
        text_w,
    );
    icons::paint(
        ui,
        Icon::ChevronRight,
        Rect::from_center_size(
            Pos2::new(rect.right() - 22.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        theme::text_faint(),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}
