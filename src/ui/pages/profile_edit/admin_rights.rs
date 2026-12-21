//! 管理员权限详情与受限成员权限详情。

use std::f32::consts::FRAC_PI_2;

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontId, Margin, Pos2, Rect, Sense, Stroke, StrokeKind,
    Ui, Vec2,
};

use super::members::{
    action_bar, draft_admin, draft_restricted, paint_dynamic_centered, ActionButton, ActionKind,
};
use super::motion::{self, LayoutClass};
use super::perm;
use super::prims::{
    app_card, empty_hint, fade, label_text, loading_skeleton, row_divider, row_hover, row_hover_on,
    single_field, switch_text_row,
};
use super::state::{AdminEditDraft, GroupEditAction, GroupEditOutcome, GroupEditState};
use super::types::{AdminRights, GroupEditData};

pub(super) fn admin_rights_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    if state.admin_edit.is_none() {
        let fallback = data
            .admins
            .iter()
            .find(|member| member.is_admin && member.can_be_edited)
            .or_else(|| {
                data.members
                    .iter()
                    .find(|member| !member.is_creator && !member.is_self && !member.is_admin)
            });
        if let Some(member) = fallback {
            draft_admin(data, state, member);
        }
    }
    let Some(mut draft) = state.admin_edit.take() else {
        empty_hint(ui, &crate::i18n::tr_owned("NoResult"));
        return;
    };

    let compact = motion::layout_class(ui) == LayoutClass::Compact;
    let can_edit = perm::can_promote_members(data);
    let (enabled, total) = admin_rights_summary(data, &draft.rights);
    admin_identity_card(ui, &draft, enabled, total, compact);

    if draft.existing && !draft.loaded {
        ui.add_space(18.0);
        loading_skeleton(ui, 4, false);
        state.admin_edit = Some(draft);
        return;
    }

    ui.add_space(16.0);
    let tag_title = crate::i18n::tr("EditAdminTag", "Edit Admin Tag");
    app_card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin {
                left: 16,
                right: 16,
                top: 12,
                bottom: 14,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                label_text(ui, &tag_title);
                ui.add_space(6.0);
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::hover());
                single_field(
                    ui,
                    rect,
                    &crate::i18n::tr_owned("EditAdminTag"),
                    &mut draft.custom_title,
                    can_edit,
                );
                if draft.custom_title.chars().count() > 16 {
                    draft.custom_title = draft.custom_title.chars().take(16).collect();
                }
            });
    });

    ui.add_space(12.0);
    let messages_title = crate::i18n::tr("ChannelManageMessages", "Manage Messages");
    permission_card(ui, &messages_title, |ui| {
        let mut first = true;
        let mut row = |ui: &mut Ui| {
            if !first {
                row_divider(ui);
            }
            first = false;
        };
        if data.kind.is_channel() {
            row(ui);
            right_switch(
                ui,
                &crate::i18n::tr("EditAdminPostMessages", "Post Messages"),
                can_grant(data, can_edit, |rights| rights.can_post_messages),
                &mut draft.rights.can_post_messages,
            );
            row(ui);
            right_switch(
                ui,
                &crate::i18n::tr("EditAdminEditMessages", "Edit Messages"),
                can_grant(data, can_edit, |rights| rights.can_edit_messages),
                &mut draft.rights.can_edit_messages,
            );
        }
        row(ui);
        let delete_label = if data.kind.is_channel() {
            crate::i18n::tr("EditAdminDeleteMessages", "Delete Messages")
        } else {
            crate::i18n::tr("EditAdminGroupDeleteMessages", "Delete Messages")
        };
        right_switch(
            ui,
            &delete_label,
            can_grant(data, can_edit, |rights| rights.can_delete_messages),
            &mut draft.rights.can_delete_messages,
        );
    });

    if data.kind.is_supergroup() {
        let story_count = [
            draft.rights.can_post_stories,
            draft.rights.can_edit_stories,
            draft.rights.can_delete_stories,
        ]
        .into_iter()
        .filter(|value| *value)
        .count();
        let story_title = crate::i18n::tr("ChannelManageStories", "Manage Stories");
        let expand_id = ui.scope_id().with("admin_story_expand");
        let expand_clicked = permission_card_expandable(
            ui,
            &story_title,
            &format!("{story_count}/3"),
            state.admin_stories_expanded,
            expand_id,
            |ui| {
                right_switch(
                    ui,
                    &crate::i18n::tr("EditAdminPostStories", "Post Stories"),
                    can_grant(data, can_edit, |rights| rights.can_post_stories),
                    &mut draft.rights.can_post_stories,
                );
                row_divider(ui);
                right_switch(
                    ui,
                    &crate::i18n::tr("EditAdminEditStories", "Edit Stories of Others"),
                    can_grant(data, can_edit, |rights| rights.can_edit_stories),
                    &mut draft.rights.can_edit_stories,
                );
                row_divider(ui);
                right_switch(
                    ui,
                    &crate::i18n::tr("EditAdminDeleteStories", "Delete Stories of Others"),
                    can_grant(data, can_edit, |rights| rights.can_delete_stories),
                    &mut draft.rights.can_delete_stories,
                );
            },
        );
        if expand_clicked {
            state.admin_stories_expanded = !state.admin_stories_expanded;
        }
    }

    let members_title = crate::i18n::tr("EventLogFilterSectionMembers", "Members And Admins");
    permission_card(ui, &members_title, |ui| {
        let change_label = if data.kind.is_channel() {
            crate::i18n::tr("EditAdminChangeChannelInfo", "Change Channel Info")
        } else {
            crate::i18n::tr("EditAdminChangeGroupInfo", "Change Group Info")
        };
        right_switch(
            ui,
            &change_label,
            can_grant(data, can_edit, |rights| rights.can_change_info),
            &mut draft.rights.can_change_info,
        );
        row_divider(ui);
        right_switch(
            ui,
            &crate::i18n::tr("EditAdminAddUsers", "Add Users"),
            can_grant(data, can_edit, |rights| rights.can_invite_users),
            &mut draft.rights.can_invite_users,
        );
        row_divider(ui);
        right_switch(
            ui,
            &crate::i18n::tr("EditAdminBanUsers", "Ban Users"),
            can_grant(data, can_edit, |rights| rights.can_restrict_members),
            &mut draft.rights.can_restrict_members,
        );
        if !data.kind.is_channel() {
            row_divider(ui);
            right_switch(
                ui,
                &crate::i18n::tr("EditAdminPinMessages", "Pin Messages"),
                can_grant(data, can_edit, |rights| rights.can_pin_messages),
                &mut draft.rights.can_pin_messages,
            );
        }
        row_divider(ui);
        right_switch(
            ui,
            &crate::i18n::tr("EditAdminAddAdmins", "Add Admins"),
            can_grant(data, can_edit, |rights| rights.can_promote_members),
            &mut draft.rights.can_promote_members,
        );
        if !data.kind.is_channel() && !data.kind.is_basic_group() {
            row_divider(ui);
            right_switch(
                ui,
                &crate::i18n::tr("EditAdminEditTags", "Edit Member Tags"),
                can_grant(data, can_edit, |rights| rights.can_manage_tags),
                &mut draft.rights.can_manage_tags,
            );
        }
        if data.kind.is_true_supergroup() {
            row_divider(ui);
            right_switch(
                ui,
                &crate::i18n::tr("EditAdminSendAnonymously", "Remain Anonymous"),
                can_edit,
                &mut draft.rights.is_anonymous,
            );
        }
    });

    let other_title = crate::i18n::tr("DeleteAdditionalActions", "Additional actions");
    permission_card(ui, &other_title, |ui| {
        let mut first = true;
        let mut row = |ui: &mut Ui| {
            if !first {
                row_divider(ui);
            }
            first = false;
        };
        row(ui);
        right_switch(
            ui,
            &crate::i18n::tr("EventLogPromotedManageCall", "Manage Video Chats"),
            can_grant(data, can_edit, |rights| rights.can_manage_video_chats),
            &mut draft.rights.can_manage_video_chats,
        );
        if !data.kind.is_channel() && data.is_forum {
            row(ui);
            right_switch(
                ui,
                &crate::i18n::tr("ManageTopicsPermission", "Manage Topics"),
                can_grant(data, can_edit, |rights| rights.can_manage_topics),
                &mut draft.rights.can_manage_topics,
            );
        }
        if data.kind.is_channel() && data.direct_messages_enabled {
            row(ui);
            right_switch(
                ui,
                &crate::i18n::tr("EditAdminManageDirect", "Manage Direct Messages"),
                can_grant(data, can_edit, |rights| rights.can_manage_direct_messages),
                &mut draft.rights.can_manage_direct_messages,
            );
        }
        if data.kind.is_supergroup() {
            row(ui);
            right_switch(
                ui,
                &crate::i18n::tr(
                    "EditAdminUserManageWelcomeMessages",
                    "Manage Welcome Messages",
                ),
                can_grant(data, can_edit, |rights| rights.can_send_welcome_messages),
                &mut draft.rights.can_send_welcome_messages,
            );
        }
    });

    ui.add_space(4.0);
    row_divider(ui);
    ui.add_space(14.0);
    let save_label = crate::i18n::tr("Save", "Save");
    let demote_label = crate::i18n::tr("EditAdminRemoveAdmin", "撤销管理员");
    let save_enabled = can_edit && draft.rights.has_any_management_right();
    let can_demote = draft.existing && can_edit;
    let mut buttons = vec![ActionButton {
        label: &save_label,
        icon: Icon::Check,
        kind: ActionKind::Primary,
        enabled: save_enabled,
    }];
    if can_demote {
        buttons.push(ActionButton {
            label: &demote_label,
            icon: Icon::ShieldAlert,
            kind: ActionKind::Danger,
            enabled: true,
        });
    }
    let clicked = action_bar(ui, compact, &buttons);
    if clicked == Some(0) && save_enabled {
        out.push(GroupEditAction::SaveAdminRights {
            user_id: draft.user_id,
            rights: draft.rights,
            custom_title: draft.custom_title.trim().to_owned(),
        });
    } else if clicked == Some(1) && can_demote {
        out.push(GroupEditAction::DemoteMember(draft.user_id));
    }
    state.admin_edit = Some(draft);
}

pub(super) fn restricted_member_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    if state.restricted_edit.is_none() {
        let fallback = data.restricted_members.first().or_else(|| {
            data.members
                .iter()
                .find(|member| !member.is_creator && !member.is_self && !member.is_admin)
        });
        if let Some(member) = fallback {
            draft_restricted(data, state, member);
        }
    }
    let Some(mut draft) = state.restricted_edit.take() else {
        empty_hint(ui, &crate::i18n::tr_owned("NoResult"));
        return;
    };

    let compact = motion::layout_class(ui) == LayoutClass::Compact;
    let can_edit = perm::can_restrict_members(data);
    restricted_identity_card(ui, &draft);

    ui.add_space(16.0);
    let duration_title = crate::i18n::tr("UserRestrictionsDuration", "Duration");
    permission_card(ui, &duration_title, |ui| {
        ui.add_space(14.0);
        duration_picker(ui, &mut draft.until_date, can_edit);
        ui.add_space(14.0);
    });

    let messages_title = crate::i18n::tr("EventLogFilterSectionMessages", "Messages");
    permission_card(ui, &messages_title, |ui| {
        right_switch(
            ui,
            &crate::i18n::tr("UserRestrictionsSend", "Send Messages"),
            can_edit,
            &mut draft.permissions.can_send_basic_messages,
        );
        row_divider(ui);
        let (expand, toggle) = media_header(
            ui,
            &crate::i18n::tr("UserRestrictionsSendMedia", "Send Media"),
            draft.permissions.media_enabled_count(),
            draft.permissions.media_all_on(),
            state.restricted_media_expanded,
            !can_edit,
            ui.scope_id().with("restricted_media_toggle"),
        );
        if expand {
            state.restricted_media_expanded = !state.restricted_media_expanded;
        }
        if toggle {
            let next = !draft.permissions.media_all_on();
            draft.permissions.set_all_media(next);
        }
        let expanded = state.restricted_media_expanded;
        if expanded {
            let rows: [(&str, &str); 9] = [
                ("UserRestrictionsSendPhotos", "Photos"),
                ("UserRestrictionsSendVideos", "Videos"),
                ("UserRestrictionsSendFiles", "Files"),
                ("UserRestrictionsSendMusic", "Music"),
                ("UserRestrictionsSendVoices", "Voice Messages"),
                ("UserRestrictionsSendRound", "Video Messages"),
                ("UserRestrictionsSendStickers", "Stickers"),
                ("UserRestrictionsSendGifs", "GIFs"),
                ("UserRestrictionsSendPolls", "Polls"),
            ];
            let flags = draft.permissions.media_flags_mut();
            ui.scope(|ui| {
                ui.set_opacity(motion::toggle_amount(
                    ui.ctx(),
                    ui.scope_id().with("restricted_media_open"),
                    expanded,
                ));
                for (index, (key, fallback)) in rows.iter().enumerate() {
                    row_divider(ui);
                    let mut value = *flags[index];
                    if switch_text_row(
                        ui,
                        &crate::i18n::tr(key, fallback),
                        None,
                        !can_edit,
                        &mut value,
                    ) {
                        *flags[index] = value;
                    }
                }
            });
        }
        row_divider(ui);
        right_switch(
            ui,
            &crate::i18n::tr("UserRestrictionsEmbedLinks", "Embed Links"),
            can_edit,
            &mut draft.permissions.can_embed_links,
        );
    });

    let permissions_title = crate::i18n::tr("ChannelPermissions", "Permissions");
    permission_card(ui, &permissions_title, |ui| {
        right_switch(
            ui,
            &crate::i18n::tr("UserRestrictionsInviteUsers", "Add Users"),
            can_edit,
            &mut draft.permissions.can_invite_users,
        );
        row_divider(ui);
        right_switch(
            ui,
            &crate::i18n::tr("UserRestrictionsPinMessages", "Pin Messages"),
            can_edit,
            &mut draft.permissions.can_pin_messages,
        );
        row_divider(ui);
        right_switch(
            ui,
            &crate::i18n::tr("UserRestrictionsSendReactions", "Send Reactions"),
            can_edit,
            &mut draft.permissions.can_send_reactions,
        );
        row_divider(ui);
        right_switch(
            ui,
            &crate::i18n::tr("UserRestrictionsEditTags", "Edit Own Tags"),
            can_edit,
            &mut draft.permissions.can_edit_tag,
        );
        row_divider(ui);
        right_switch(
            ui,
            &crate::i18n::tr("UserRestrictionsChangeInfo", "Change Chat Info"),
            can_edit,
            &mut draft.permissions.can_change_info,
        );
    });

    ui.add_space(4.0);
    row_divider(ui);
    ui.add_space(14.0);
    let save_label = crate::i18n::tr("Save", "Save");
    let unrestrict_label = crate::i18n::tr_owned("ChannelDeleteFromList");
    let ban_label = crate::i18n::tr("UserRestrictionsBlock", "Ban and remove from group");
    let mut buttons = vec![ActionButton {
        label: &save_label,
        icon: Icon::Check,
        kind: ActionKind::Primary,
        enabled: can_edit,
    }];
    if draft.existing {
        buttons.push(ActionButton {
            label: &unrestrict_label,
            icon: Icon::Ban,
            kind: ActionKind::Secondary,
            enabled: can_edit,
        });
    }
    buttons.push(ActionButton {
        label: &ban_label,
        icon: Icon::Trash2,
        kind: ActionKind::Danger,
        enabled: can_edit,
    });
    let clicked = action_bar(ui, compact, &buttons);
    let unrestrict_index = if draft.existing { Some(1) } else { None };
    let ban_index = unrestrict_index.map_or(1, |index| index + 1);
    if clicked == Some(0) && can_edit {
        out.push(GroupEditAction::SaveRestrictedMember {
            user_id: draft.user_id,
            permissions: Box::new(draft.permissions.clone()),
            until_date: draft.until_date,
            is_member: draft.is_member,
        });
    } else if can_edit && draft.existing && clicked == Some(1) {
        out.push(GroupEditAction::UnrestrictMember(draft.user_id));
    } else if clicked == Some(ban_index) && can_edit {
        out.push(GroupEditAction::BanMember(draft.user_id));
    }
    state.restricted_edit = Some(draft);
}

fn admin_identity_card(
    ui: &mut Ui,
    draft: &AdminEditDraft,
    enabled: usize,
    total: usize,
    compact: bool,
) {
    app_card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::same(18))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let avatar_side: f32 = if compact { 60.0 } else { 72.0 };
                let (rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), avatar_side.max(72.0)),
                    Sense::hover(),
                );
                let avatar = Rect::from_center_size(
                    Pos2::new(rect.left() + avatar_side * 0.5, rect.center().y),
                    Vec2::splat(avatar_side),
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
                let pill_text = format!("{enabled}/{total}");
                let pill_w = ui
                    .painter()
                    .layout_no_wrap(
                        pill_text.clone(),
                        theme::medium_font(12.0),
                        Color32::PLACEHOLDER,
                    )
                    .size()
                    .x
                    + 24.0;
                let pill = Rect::from_min_size(
                    Pos2::new(rect.right() - pill_w, rect.center().y - 13.0),
                    Vec2::new(pill_w, 26.0),
                );
                ui.painter()
                    .rect_filled(pill, CornerRadius::same(13), theme::brand_softer());
                paint_dynamic_centered(
                    ui,
                    pill,
                    pill.left() + 12.0,
                    &pill_text,
                    theme::medium_font(12.0),
                    theme::brand(),
                    pill.width() - 24.0,
                );
                let text_x = avatar.right() + 14.0;
                let text_w = (pill.left() - 10.0 - text_x).max(48.0);
                paint_dynamic_centered(
                    ui,
                    rect,
                    text_x,
                    &draft.name,
                    theme::medium_font(18.0),
                    theme::text_primary(),
                    text_w,
                );
                let mut subline = if draft.is_bot {
                    crate::i18n::tr("ChannelBots", "Bots")
                } else if draft.username.trim().is_empty() {
                    crate::i18n::tr("ChannelAdministrators", "Administrators")
                } else {
                    format!("@{}", draft.username.trim())
                };
                if !draft.custom_title.trim().is_empty() {
                    subline.push_str(" · ");
                    subline.push_str(draft.custom_title.trim());
                }
                paint_dynamic_centered(
                    ui,
                    Rect::from_min_max(
                        Pos2::new(text_x, rect.top() + 39.0),
                        Pos2::new(pill.left() - 10.0, rect.bottom()),
                    ),
                    text_x,
                    &subline,
                    FontId::proportional(12.5),
                    theme::text_faint(),
                    text_w,
                );
                if total > 0 {
                    ui.add_space(12.0);
                    let (track, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
                    ui.painter()
                        .rect_filled(track, CornerRadius::same(3), theme::divider());
                    let ratio = (enabled as f32 / total as f32).clamp(0.0, 1.0);
                    if ratio > 0.0 {
                        ui.painter().rect_filled(
                            Rect::from_min_size(track.min, Vec2::new(track.width() * ratio, 6.0)),
                            CornerRadius::same(3),
                            theme::brand(),
                        );
                    }
                }
            });
    });
}

fn restricted_identity_card(ui: &mut Ui, draft: &super::types::RestrictedMemberDraft) {
    app_card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::same(18))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 76.0), Sense::hover());
                let avatar = Rect::from_center_size(
                    Pos2::new(rect.left() + 36.0, rect.center().y),
                    Vec2::splat(72.0),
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
                let text_x = avatar.right() + 14.0;
                let duration = restricted_duration_label(draft.until_date);
                let pill_w = ui
                    .painter()
                    .layout_no_wrap(
                        duration.clone(),
                        theme::medium_font(12.0),
                        Color32::PLACEHOLDER,
                    )
                    .size()
                    .x
                    + 24.0;
                let max_pill = (ui.available_width() * 0.42).max(88.0);
                let pill_w = pill_w.min(max_pill);
                let pill = Rect::from_min_size(
                    Pos2::new(rect.right() - pill_w, rect.center().y - 14.0),
                    Vec2::new(pill_w, 28.0),
                );
                ui.painter()
                    .rect_filled(pill, CornerRadius::same(14), theme::warning_soft());
                paint_dynamic_centered(
                    ui,
                    pill,
                    pill.left() + 12.0,
                    &duration,
                    theme::medium_font(12.0),
                    theme::warning(),
                    pill.width() - 24.0,
                );
                let text_w = (pill.left() - 10.0 - text_x).max(48.0);
                paint_dynamic_centered(
                    ui,
                    rect,
                    text_x,
                    &draft.name,
                    theme::medium_font(18.0),
                    theme::text_primary(),
                    text_w,
                );
                let subline = if draft.username.trim().is_empty() {
                    crate::i18n::tr_owned("own.profile.restricted_members")
                } else {
                    format!("@{}", draft.username.trim())
                };
                paint_dynamic_centered(
                    ui,
                    Rect::from_min_max(
                        Pos2::new(text_x, rect.top() + 42.0),
                        Pos2::new(pill.left() - 10.0, rect.bottom()),
                    ),
                    text_x,
                    &subline,
                    FontId::proportional(12.5),
                    theme::text_faint(),
                    text_w,
                );
            });
    });
}

fn permission_card(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    app_card(ui, |ui| {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::hover());
        paint_dynamic_centered(
            ui,
            rect,
            rect.left() + 16.0,
            title,
            theme::medium_font(13.5),
            theme::text_muted(),
            (rect.width() - 32.0).max(40.0),
        );
        row_divider(ui);
        add(ui);
    });
    ui.add_space(12.0);
}

fn permission_card_expandable(
    ui: &mut Ui,
    title: &str,
    count: &str,
    expanded: bool,
    id: egui::Id,
    add: impl FnOnce(&mut Ui),
) -> bool {
    let mut clicked = false;
    app_card(ui, |ui| {
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::click());
        let hover = motion::hover_amount(ui.ctx(), &resp, true);
        if hover > 0.01 {
            ui.painter().with_clip_rect(rect).rect_filled(
                rect.shrink2(Vec2::new(4.0, 2.0)),
                CornerRadius::same(12),
                fade(row_hover(), hover),
            );
        }
        let arrow_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 20.0, rect.center().y),
            Vec2::splat(18.0),
        );
        let open = motion::toggle_amount(ui.ctx(), id, expanded);
        icons::paint_rotated(
            ui,
            Icon::ChevronRight,
            arrow_rect,
            theme::text_faint(),
            open * FRAC_PI_2,
        );
        paint_dynamic_centered(
            ui,
            rect,
            rect.left() + 40.0,
            title,
            theme::medium_font(13.5),
            theme::text_primary(),
            (rect.width() - 124.0).max(40.0),
        );
        let count_w = ui
            .painter()
            .layout_no_wrap(
                count.to_owned(),
                theme::medium_font(12.0),
                Color32::PLACEHOLDER,
            )
            .size()
            .x;
        paint_dynamic_centered(
            ui,
            rect,
            rect.right() - 16.0 - count_w,
            count,
            theme::medium_font(12.0),
            theme::text_faint(),
            count_w.max(1.0),
        );
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        clicked = resp.clicked();
        if expanded {
            row_divider(ui);
            add(ui);
        }
    });
    ui.add_space(12.0);
    clicked
}

fn media_header(
    ui: &mut Ui,
    title: &str,
    count: usize,
    on: bool,
    expanded: bool,
    disabled: bool,
    id: egui::Id,
) -> (bool, bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::hover());
    let switch_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 34.0, rect.center().y),
        Vec2::new(44.0, 44.0),
    );
    let expand_rect = Rect::from_min_max(
        rect.min,
        Pos2::new((switch_rect.left() - 4.0).max(rect.left()), rect.bottom()),
    );
    let expand_resp = ui.interact(expand_rect, id.with("expand"), Sense::click());
    let switch_resp = ui.interact(
        switch_rect,
        id.with("switch"),
        if disabled {
            Sense::hover()
        } else {
            Sense::click()
        },
    );
    let hover = motion::hover_amount(ui.ctx(), &expand_resp, true).max(motion::hover_amount(
        ui.ctx(),
        &switch_resp,
        !disabled,
    ));
    if hover > 0.01 {
        ui.painter().with_clip_rect(rect).rect_filled(
            rect.shrink2(Vec2::new(4.0, 2.0)),
            CornerRadius::same(12),
            fade(row_hover(), hover),
        );
    }
    let open = motion::toggle_amount(ui.ctx(), id.with("arrow"), expanded);
    icons::paint_rotated(
        ui,
        Icon::ChevronRight,
        Rect::from_center_size(
            Pos2::new(rect.left() + 20.0, rect.center().y),
            Vec2::splat(18.0),
        ),
        theme::text_faint(),
        open * FRAC_PI_2,
    );
    paint_dynamic_centered(
        ui,
        rect,
        rect.left() + 40.0,
        title,
        theme::medium_font(14.0),
        fade(theme::text_primary(), if disabled { 0.55 } else { 1.0 }),
        (switch_rect.left() - 56.0 - rect.left()).max(40.0),
    );
    let count_text = format!("{count}/9");
    let count_w = ui
        .painter()
        .layout_no_wrap(
            count_text.clone(),
            theme::medium_font(11.5),
            Color32::PLACEHOLDER,
        )
        .size()
        .x;
    paint_dynamic_centered(
        ui,
        rect,
        switch_rect.left() - 14.0 - count_w,
        &count_text,
        theme::medium_font(11.5),
        theme::text_faint(),
        count_w.max(1.0),
    );
    let sw = Rect::from_center_size(switch_rect.center(), Vec2::new(38.0, 22.0));
    kit::paint_switch(ui, sw, on, if disabled { 0.55 } else { 1.0 });
    if expand_resp.hovered() || (switch_resp.hovered() && !disabled) {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    (expand_resp.clicked(), !disabled && switch_resp.clicked())
}

fn right_switch(ui: &mut Ui, label: &str, enabled: bool, value: &mut bool) {
    switch_text_row(ui, label, None, !enabled, value);
}

fn can_grant(
    data: &GroupEditData,
    can_edit: bool,
    flag: impl FnOnce(&AdminRights) -> bool,
) -> bool {
    if !can_edit {
        return false;
    }
    if data.is_creator {
        return true;
    }
    data.my_admin_rights.map_or(true, |rights| flag(&rights))
}

fn admin_rights_summary(data: &GroupEditData, rights: &AdminRights) -> (usize, usize) {
    let channel = data.kind.is_channel();
    let supergroup = data.kind.is_supergroup();
    let true_supergroup = data.kind.is_true_supergroup();
    let mut total = 0usize;
    let mut enabled = 0usize;
    let mut count = |value: bool| {
        total += 1;
        if value {
            enabled += 1;
        }
    };
    count(rights.can_change_info);
    count(rights.can_delete_messages);
    count(rights.can_invite_users);
    count(rights.can_restrict_members);
    count(rights.can_promote_members);
    count(rights.can_manage_video_chats);
    if channel {
        count(rights.can_post_messages);
        count(rights.can_edit_messages);
        if data.direct_messages_enabled {
            count(rights.can_manage_direct_messages);
        }
    } else {
        count(rights.can_pin_messages);
    }
    if !channel && data.is_forum {
        count(rights.can_manage_topics);
    }
    if !channel {
        count(rights.can_manage_tags);
    }
    if supergroup {
        count(rights.can_post_stories);
        count(rights.can_edit_stories);
        count(rights.can_delete_stories);
        count(rights.can_send_welcome_messages);
    }
    if true_supergroup {
        count(rights.is_anonymous);
    }
    (enabled, total)
}

fn duration_picker(ui: &mut Ui, until: &mut i64, enabled: bool) {
    let now = i64::from(super::prims::unix_now());
    let options = [
        (3600_i64, crate::i18n::tr_plural("Hours", "小时", 1)),
        (86_400_i64, crate::i18n::tr_plural("Days", "天", 1)),
        (604_800_i64, crate::i18n::tr_plural("Weeks", "周", 1)),
        (2_592_000_i64, crate::i18n::tr_plural("Months", "个月", 1)),
        (
            0_i64,
            crate::i18n::tr("UserRestrictionsUntilForever", "Forever"),
        ),
    ];
    let width = ui.available_width();
    let cols = if width < 520.0 { 3 } else { 5 };
    let gap = 8.0;
    let cell_w = ((width - gap * (cols - 1) as f32) / cols as f32).max(68.0);
    let rows = options.len().div_ceil(cols);
    let height = rows as f32 * 42.0 + rows.saturating_sub(1) as f32 * gap;
    let (outer, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    for (index, (secs, label)) in options.iter().enumerate() {
        let col = index % cols;
        let row = index / cols;
        let hit = Rect::from_min_size(
            Pos2::new(
                outer.left() + col as f32 * (cell_w + gap),
                outer.top() + row as f32 * (42.0 + gap),
            ),
            Vec2::new(cell_w, 42.0),
        );
        let target = if *secs == 0 { 0 } else { now + *secs };
        let tolerance = if *secs == 0 {
            0
        } else {
            (*secs / 20).max(1800)
        };
        let selected = if *secs == 0 {
            *until == 0
        } else {
            (*until - target).abs() <= tolerance
        };
        let resp = ui.interact(
            hit,
            ui.scope_id().with(("restricted_duration", *secs)),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let hover = motion::hover_amount(ui.ctx(), &resp, enabled);
        let fill = if selected {
            theme::brand()
        } else if hover > 0.01 {
            row_hover_on(theme::card_bg(), hover)
        } else {
            theme::card_bg()
        };
        let border = if selected {
            theme::brand()
        } else {
            theme::divider()
        };
        let fg = if selected {
            theme::on_brand()
        } else if enabled {
            theme::text_primary()
        } else {
            theme::text_faint()
        };
        ui.painter().rect_filled(hit, CornerRadius::same(11), fill);
        if !selected {
            ui.painter().rect_stroke(
                hit,
                CornerRadius::same(11),
                Stroke::new(1.0, border),
                StrokeKind::Inside,
            );
        }
        paint_dynamic_centered(
            ui,
            hit,
            hit.left() + 10.0,
            label,
            theme::medium_font(13.0),
            fg,
            (hit.width() - 20.0).max(24.0),
        );
        if enabled && resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if enabled && resp.clicked() {
            *until = target;
        }
    }
}

fn restricted_duration_label(until: i64) -> String {
    if until <= 0 {
        return crate::i18n::tr("UserRestrictionsUntilForever", "Forever");
    }
    let now = i64::from(super::prims::unix_now());
    let remaining = (until - now).max(60);
    if remaining >= 86_400 {
        let days = (remaining + 86_399) / 86_400;
        crate::i18n::tr_plural("Days", "天", days as i64)
    } else {
        let hours = (remaining + 3_599) / 3_600;
        crate::i18n::tr_plural("Hours", "小时", hours as i64)
    }
}
