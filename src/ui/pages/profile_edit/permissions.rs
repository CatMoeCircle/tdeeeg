//! 默认成员权限与受限成员管理。

use std::f32::consts::FRAC_PI_2;

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::touch;
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
    Vec2,
};

use super::motion::{self, LayoutClass};
use super::perm;
use super::prims::{
    app_card, empty_hint, fade, field_fill, icon_badge_fill, loading_skeleton, nav_row,
    paint_icon_badge, paint_row_background, plain_pad, row_divider, row_hover_on, search_field,
    section_end, section_title, switch_text_row, truncate_text,
};
use super::state::{
    EditMenuEntry, EditMenuRequest, GroupEditAction, GroupEditOutcome, GroupEditState,
    MemberPickerMode, MemberPickerState,
};
use super::types::{
    slow_mode_label, GroupEditData, GroupEditPage, GroupMemberRow, SLOW_MODE_OPTIONS,
};

const CARD_RADIUS: u8 = 14;
const ROW_H: f32 = 56.0;
const RESTRICTED_ROW_H: f32 = 72.0;

pub(super) fn permissions_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let lock = !data.can_change_info;
    let supergroup = data.kind.is_supergroup();
    let true_supergroup = data.kind.is_true_supergroup();

    default_permissions_section(ui, data, state, lock);

    if supergroup && data.can_change_info {
        paid_messages_section(ui, state, lock);
    }
    if supergroup {
        slow_mode_section(ui, state, lock);
    }
    if supergroup && data.can_change_info {
        boosters_section(ui, state, lock);
    }
    if true_supergroup && perm::can_restrict_members(data) {
        blacklist_section(ui, data, out);
        restricted_members_section(ui, data, state, out);
    }

    if data.loading && data.restricted_members.is_empty() && !true_supergroup {
        ui.add_space(20.0);
        loading_skeleton(ui, 4, false);
    }
}

fn default_permissions_section(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    lock: bool,
) {
    section_title(
        ui,
        &crate::i18n::tr("ChannelPermissionsHeader", "Default Permissions"),
    );
    app_card(ui, |ui| {
        let mut send_basic = state.permissions.can_send_basic_messages;
        if switch_text_row(
            ui,
            &crate::i18n::tr("UserRestrictionsSend", "Send Messages"),
            None,
            lock,
            &mut send_basic,
        ) {
            state.permissions.can_send_basic_messages = send_basic;
        }
        row_divider(ui);

        let (expand_clicked, switch_clicked) = media_header(
            ui,
            &crate::i18n::tr("UserRestrictionsSendMedia", "Send Media"),
            state.permissions.media_enabled_count(),
            state.permissions.media_all_on(),
            state.media_expanded,
            lock,
            ui.scope_id().with("pe_media_group"),
        );
        if expand_clicked {
            state.media_expanded = !state.media_expanded;
        }
        if switch_clicked && !lock {
            let next = !state.permissions.media_all_on();
            state.permissions.set_all_media(next);
        }
        if state.media_expanded {
            media_panel(ui, state, lock);
        }

        row_divider(ui);
        let mut invite = state.permissions.can_invite_users;
        if switch_text_row(
            ui,
            &crate::i18n::tr("UserRestrictionsInviteUsers", "Add Users"),
            None,
            lock,
            &mut invite,
        ) {
            state.permissions.can_invite_users = invite;
        }
        row_divider(ui);

        let pin_disabled = lock || data.has_username || data.linked_chat_id != 0;
        let mut pin = state.permissions.can_pin_messages;
        if switch_text_row(
            ui,
            &crate::i18n::tr("UserRestrictionsPinMessages", "Pin Messages"),
            None,
            pin_disabled,
            &mut pin,
        ) && !pin_disabled
        {
            state.permissions.can_pin_messages = pin;
        }
        row_divider(ui);

        let change_info_disabled = lock || data.has_username || data.linked_chat_id != 0;
        let mut change_info = state.permissions.can_change_info;
        if switch_text_row(
            ui,
            &crate::i18n::tr("UserRestrictionsChangeInfo", "Change Chat Info"),
            None,
            change_info_disabled,
            &mut change_info,
        ) && !change_info_disabled
        {
            state.permissions.can_change_info = change_info;
        }

        if data.kind.is_supergroup() {
            row_divider(ui);
            let mut edit_tag = state.permissions.can_edit_tag;
            if switch_text_row(
                ui,
                &crate::i18n::tr("EditAdminEditTags", "Edit Member Tags"),
                None,
                lock,
                &mut edit_tag,
            ) {
                state.permissions.can_edit_tag = edit_tag;
            }
            row_divider(ui);
            let mut reactions = state.permissions.can_send_reactions;
            if switch_text_row(
                ui,
                &crate::i18n::tr("UserRestrictionsSendReactions", "Send Reactions"),
                None,
                lock,
                &mut reactions,
            ) {
                state.permissions.can_send_reactions = reactions;
            }
        }
    });
    section_end(ui);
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
    let height = if motion::layout_class(ui) == LayoutClass::Compact {
        58.0
    } else {
        54.0
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let switch_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 30.0, rect.center().y),
        Vec2::splat(48.0),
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
    paint_row_background(ui, expand_rect, &expand_resp, true);
    if !disabled && switch_resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let open = motion::toggle_amount(ui.ctx(), id.with("arrow"), expanded);
    icons::paint_rotated(
        ui,
        Icon::ChevronRight,
        Rect::from_center_size(
            Pos2::new(expand_rect.left() + 20.0, rect.center().y),
            Vec2::splat(18.0),
        ),
        theme::text_faint(),
        open * FRAC_PI_2,
    );
    paint_icon_badge(
        ui,
        Pos2::new(expand_rect.left() + 54.0, rect.center().y),
        Icon::Image,
        expanded,
    );

    let count_text = format!("{count}/9");
    let count_galley = ui.painter().layout_no_wrap(
        count_text.clone(),
        theme::medium_font(11.5),
        Color32::PLACEHOLDER,
    );
    let count_w = count_galley.size().x;
    truncate_text(
        ui,
        Pos2::new(
            (switch_rect.left() - 14.0 - count_w).max(expand_rect.left() + 82.0),
            rect.center().y - count_galley.size().y * 0.5,
        ),
        &count_text,
        11.5,
        theme::text_faint(),
        count_w.max(1.0),
    );
    let text_x = expand_rect.left() + 82.0;
    let text_right = switch_rect.left() - 22.0 - count_w;
    truncate_text(
        ui,
        Pos2::new(text_x, rect.center().y - 9.0),
        title,
        14.0,
        fade(theme::text_primary(), if disabled { 0.52 } else { 1.0 }),
        (text_right - text_x).max(40.0),
    );

    let progress = motion::toggle_amount(ui.ctx(), id.with("switch_state"), on);
    let sw = Rect::from_center_size(switch_rect.center(), Vec2::new(38.0, 22.0));
    paint_switch_progress(ui, sw, progress, if disabled { 0.52 } else { 1.0 });
    (expand_resp.clicked(), !disabled && switch_resp.clicked())
}

fn media_panel(ui: &mut Ui, state: &mut GroupEditState, lock: bool) {
    let expanded = state.media_expanded;
    let open = motion::toggle_amount(ui.ctx(), ui.scope_id().with("pe_media_reveal"), expanded);
    plain_pad(
        ui,
        Margin {
            left: 16,
            right: 16,
            top: 0,
            bottom: 14,
        },
        |ui| {
            ui.scope(|ui| {
                ui.set_opacity(open);
                egui::Frame::new()
                    .fill(field_fill())
                    .stroke(Stroke::new(1.0, theme::divider()))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::symmetric(12, 4))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        media_subrow(
                            ui,
                            "UserRestrictionsSendPhotos",
                            "Photos",
                            lock,
                            &mut state.permissions.can_send_photos,
                            true,
                        );
                        media_subrow(
                            ui,
                            "UserRestrictionsSendVideos",
                            "Videos",
                            lock,
                            &mut state.permissions.can_send_videos,
                            false,
                        );
                        media_subrow(
                            ui,
                            "UserRestrictionsSendFiles",
                            "Files",
                            lock,
                            &mut state.permissions.can_send_files,
                            false,
                        );
                        media_subrow(
                            ui,
                            "UserRestrictionsSendMusic",
                            "Music",
                            lock,
                            &mut state.permissions.can_send_music,
                            false,
                        );
                        media_subrow(
                            ui,
                            "UserRestrictionsSendVoices",
                            "Voice Messages",
                            lock,
                            &mut state.permissions.can_send_voices,
                            false,
                        );
                        media_subrow(
                            ui,
                            "UserRestrictionsSendRound",
                            "Video Messages",
                            lock,
                            &mut state.permissions.can_send_round,
                            false,
                        );
                        media_subrow(
                            ui,
                            "UserRestrictionsSendStickers",
                            "Stickers and GIFs",
                            lock,
                            &mut state.permissions.can_send_stickers,
                            false,
                        );
                        media_subrow(
                            ui,
                            "UserRestrictionsSendGifs",
                            "GIFs",
                            lock,
                            &mut state.permissions.can_send_gifs,
                            false,
                        );
                        media_subrow(
                            ui,
                            "UserRestrictionsSendPolls",
                            "Polls",
                            lock,
                            &mut state.permissions.can_send_polls,
                            false,
                        );
                    });
            });
        },
    );
}

fn media_subrow(ui: &mut Ui, key: &str, fallback: &str, lock: bool, value: &mut bool, first: bool) {
    if !first {
        row_divider(ui);
    }
    switch_text_row(ui, &crate::i18n::tr(key, fallback), None, lock, value);
}

fn paid_messages_section(ui: &mut Ui, state: &mut GroupEditState, lock: bool) {
    section_title(
        ui,
        &crate::i18n::tr("GroupMessagesPriceHeader", "Paid Messages"),
    );
    app_card(ui, |ui| {
        let mut enabled = state.permissions.charge_per_message;
        if switch_text_row(
            ui,
            &crate::i18n::tr("GroupMessagesChargePrice", "Charge Stars for Messages"),
            None,
            lock,
            &mut enabled,
        ) {
            state.permissions.charge_per_message = enabled;
        }
        if state.permissions.charge_per_message {
            row_divider(ui);
            plain_pad(ui, Margin::symmetric(16, 10), |ui| {
                let mut value = state.permissions.paid_message_star_count.max(1);
                if range_slider(
                    ui,
                    &mut value,
                    1,
                    9000,
                    ui.scope_id().with("pe_paid_stars"),
                    Some(Icon::Star),
                    lock,
                ) {
                    state.permissions.paid_message_star_count = value;
                }
            });
        }
    });
    section_end(ui);
}

fn slow_mode_section(ui: &mut Ui, state: &mut GroupEditState, lock: bool) {
    section_title(ui, &crate::i18n::tr("Slowmode", "Slow Mode"));
    app_card(ui, |ui| {
        plain_pad(ui, Margin::symmetric(16, 12), |ui| {
            let compact = motion::layout_class(ui) == LayoutClass::Compact;
            let mut selected_value = state.permissions.slow_mode_delay;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                for (seconds, fallback) in SLOW_MODE_OPTIONS {
                    let label = slow_mode_label(seconds, fallback);
                    let selected = selected_value == seconds;
                    if pill_option(
                        ui,
                        &label,
                        selected,
                        !lock,
                        compact,
                        motion::touch_target(ui.ctx(), ui),
                    ) {
                        selected_value = seconds;
                    }
                }
            });
            state.permissions.slow_mode_delay = selected_value;
        });
    });
    section_end(ui);
}

fn boosters_section(ui: &mut Ui, state: &mut GroupEditState, lock: bool) {
    section_title(
        ui,
        &crate::i18n::tr("GroupNotRestrictBoosters", "Do Not Restrict Boosters"),
    );
    app_card(ui, |ui| {
        let mut enabled = state.permissions.unrestrict_boosters;
        if switch_text_row(
            ui,
            &crate::i18n::tr("GroupNotRestrictBoosters", "Do Not Restrict Boosters"),
            None,
            lock,
            &mut enabled,
        ) {
            state.permissions.unrestrict_boosters = enabled;
        }
        if state.permissions.unrestrict_boosters {
            row_divider(ui);
            plain_pad(ui, Margin::symmetric(16, 12), |ui| {
                let compact = motion::layout_class(ui) == LayoutClass::Compact;
                let touch = motion::touch_target(ui.ctx(), ui);
                let mut selected = state.permissions.unrestrict_boost_count.clamp(1, 5);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                    for value in 1..=5 {
                        if pill_option(
                            ui,
                            &value.to_string(),
                            selected == value,
                            !lock,
                            compact,
                            touch,
                        ) {
                            selected = value;
                        }
                    }
                });
                state.permissions.unrestrict_boost_count = selected;
            });
        }
    });
    section_end(ui);
}

fn blacklist_section(ui: &mut Ui, data: &GroupEditData, out: &mut GroupEditOutcome) {
    section_title(ui, &crate::i18n::tr("ChannelBlacklist", "Removed Users"));
    app_card(ui, |ui| {
        let value = data.banned_count.to_string();
        if nav_row(
            ui,
            Icon::Ban,
            &crate::i18n::tr("ChannelBlacklist", "Removed Users"),
            None,
            Some(value.as_str()),
            true,
        ) {
            out.push(GroupEditAction::Open(GroupEditPage::Blacklist));
        }
    });
    section_end(ui);
}

fn restricted_members_section(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    section_title(
        ui,
        &crate::i18n::tr("EventLogFilterNewRestrictions", "Restricted Members"),
    );
    let compact = motion::layout_class(ui) == LayoutClass::Compact;
    let touch_mode = motion::touch_target(ui.ctx(), ui) || touch::touch_in_frame(ui.ctx());

    if perm::can_restrict_members(data) {
        let clicked = add_exception_row(ui, compact);
        if clicked {
            state.member_picker = Some(MemberPickerState {
                mode: MemberPickerMode::AddRestriction,
                query: String::new(),
            });
        }
        ui.add_space(10.0);
    }

    let query_id = ui.scope_id().with(("restricted_search", data.chat_id));
    let mut query = ui
        .ctx()
        .data(|ctx| ctx.get_temp::<String>(query_id))
        .unwrap_or_default();
    if !data.restricted_members.is_empty() {
        let search_hint = crate::i18n::tr("Search", "Search");
        if search_field(ui, &mut query, &search_hint, query_id.with("field")) {
            ui.ctx()
                .data_mut(|ctx| ctx.insert_temp(query_id, query.clone()));
        }
        ui.add_space(10.0);
    }
    let needle = query.trim().to_lowercase();
    let rows: Vec<&GroupMemberRow> = data
        .restricted_members
        .iter()
        .filter(|member| {
            needle.is_empty()
                || member.name.to_lowercase().contains(&needle)
                || member.username.to_lowercase().contains(&needle)
        })
        .collect();

    app_card(ui, |ui| {
        if data.loading && data.restricted_members.is_empty() {
            loading_skeleton(ui, 5, true);
            return;
        }
        if rows.is_empty() {
            empty_hint(
                ui,
                &crate::i18n::tr_owned("own.profile.no_restricted_members"),
            );
            return;
        }
        for (index, member) in rows.iter().enumerate() {
            if index > 0 {
                row_divider(ui);
            }
            restricted_member_row(ui, data, member, state, out, touch_mode);
        }
    });
    section_end(ui);
}

fn add_exception_row(ui: &mut Ui, compact: bool) -> bool {
    let height = if compact { 60.0 } else { ROW_H };
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(CARD_RADIUS), theme::brand_soft());
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(CARD_RADIUS),
        Stroke::new(1.0, fade(theme::brand(), 0.2)),
        StrokeKind::Inside,
    );
    let hover = motion::hover_amount(ui.ctx(), &resp, true);
    if hover > 0.005 {
        ui.painter().with_clip_rect(rect).rect_filled(
            rect.shrink2(Vec2::new(3.0, 2.0)),
            CornerRadius::same(12),
            row_hover_on(theme::brand_soft(), hover * 0.65),
        );
    }
    paint_icon_badge(
        ui,
        Pos2::new(rect.left() + 16.0 + 18.0, rect.center().y),
        Icon::Plus,
        true,
    );
    let sw = if compact { 44.0 } else { 34.0 };
    truncate_text(
        ui,
        Pos2::new(rect.left() + 16.0 + 36.0 + 12.0, rect.center().y - 9.0),
        &crate::i18n::tr("ChannelAddException", "Add Exception"),
        14.0,
        theme::brand(),
        (rect.right() - rect.left() - 16.0 - 48.0 - sw).max(40.0),
    );
    icons::paint(
        ui,
        Icon::ChevronRight,
        Rect::from_center_size(
            Pos2::new(rect.right() - 16.0 - 9.0, rect.center().y),
            Vec2::splat(18.0),
        ),
        theme::text_faint(),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

fn restricted_member_row(
    ui: &mut Ui,
    data: &GroupEditData,
    member: &GroupMemberRow,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
    touch_mode: bool,
) {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), RESTRICTED_ROW_H),
        Sense::click(),
    );
    paint_row_background(ui, rect, &resp, true);
    let avatar = Rect::from_center_size(
        Pos2::new(rect.left() + 14.0 + 22.0, rect.center().y),
        Vec2::splat(44.0),
    );
    crate::ui::components::avatars::paint(
        ui,
        avatar,
        &member.name,
        member.accent,
        member.photo.as_ref(),
        100,
        false,
        crate::tdlib::queue::Priority::Low,
    );
    let more_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 14.0 - 22.0, rect.center().y),
        Vec2::splat(44.0),
    );
    let more_resp = ui.interact(
        more_rect,
        ui.scope_id().with(("restricted_more", member.id)),
        Sense::click(),
    );
    let more_hover = motion::hover_amount(ui.ctx(), &more_resp, true);
    if more_hover > 0.005 || more_resp.hovered() {
        ui.painter().rect_filled(
            more_rect.shrink(3.0),
            CornerRadius::same(11),
            fade(icon_badge_fill(), more_hover.max(0.55)),
        );
    }
    icons::paint(
        ui,
        Icon::MoreHorizontal,
        Rect::from_center_size(more_rect.center(), Vec2::splat(19.0)),
        theme::text_muted(),
    );
    if more_resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let text_x = avatar.right() + 12.0;
    let text_right = more_rect.left() - 8.0;
    truncate_text(
        ui,
        Pos2::new(text_x, rect.center().y - 19.0),
        &member.name,
        14.5,
        theme::text_primary(),
        (text_right - text_x).max(40.0),
    );
    let subtitle = if member.username.is_empty() {
        member.status.clone()
    } else {
        format!("@{}", member.username)
    };
    truncate_text(
        ui,
        Pos2::new(text_x, rect.center().y + 3.0),
        &subtitle,
        12.0,
        theme::text_faint(),
        (text_right - text_x).max(40.0),
    );

    let mut opened = false;
    if let Some(position) = touch::secondary_or_long_press(ui.ctx(), &resp) {
        let entries = restricted_menu_entries(data, member);
        state.menu = (!entries.is_empty()).then_some(EditMenuRequest {
            position,
            anchor: None,
            touch: touch_mode,
            items: entries,
        });
        opened = true;
    }
    if more_resp.clicked() {
        let entries = restricted_menu_entries(data, member);
        state.menu = (!entries.is_empty()).then_some(EditMenuRequest {
            position: more_rect.center(),
            anchor: Some(more_rect),
            touch: touch_mode,
            items: entries,
        });
        opened = true;
    }
    if resp.clicked() && !opened && !more_resp.clicked() && perm::can_restrict_members(data) {
        super::members::draft_restricted(data, state, member);
        out.push(GroupEditAction::OpenRestrictedMember(member.id));
    }
}

fn restricted_menu_entries(data: &GroupEditData, member: &GroupMemberRow) -> Vec<EditMenuEntry> {
    if !perm::can_restrict_members(data) {
        return Vec::new();
    }
    let mut entries = vec![EditMenuEntry {
        label: crate::i18n::tr("KickFromSupergroup", "Restrict user"),
        subtitle: None,
        icon: Icon::Shield,
        action: GroupEditAction::OpenRestrictedMember(member.id),
        danger: false,
        separator_before: false,
    }];
    entries.push(EditMenuEntry {
        label: crate::i18n::tr("Unban", "Unban"),
        subtitle: None,
        icon: Icon::CircleQuestionMark,
        action: GroupEditAction::UnrestrictMember(member.id),
        danger: false,
        separator_before: false,
    });
    if perm::can_remove_target(member) {
        entries.push(EditMenuEntry {
            label: crate::i18n::tr("BanUser", "Ban user"),
            subtitle: None,
            icon: Icon::Ban,
            action: GroupEditAction::BanMember(member.id),
            danger: true,
            separator_before: true,
        });
    }
    entries
}

fn range_slider(
    ui: &mut Ui,
    value: &mut u32,
    min: u32,
    max: u32,
    id: egui::Id,
    icon: Option<Icon>,
    disabled: bool,
) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 72.0), Sense::hover());
    let value_text = value.to_string();
    let text_x = if let Some(icon) = icon {
        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 13.0, rect.top() + 16.0),
            Vec2::splat(18.0),
        );
        icons::paint(ui, icon, icon_rect, theme::warning());
        30.0
    } else {
        4.0
    };
    truncate_text(
        ui,
        Pos2::new(rect.left() + text_x, rect.top() + 6.0),
        &value_text,
        16.0,
        fade(theme::text_primary(), if disabled { 0.5 } else { 1.0 }),
        120.0,
    );
    let track = Rect::from_min_max(
        Pos2::new(rect.left() + 12.0, rect.top() + 49.0),
        Pos2::new(rect.right() - 12.0, rect.top() + 55.0),
    );
    let hit = track.expand2(Vec2::new(0.0, 22.0));
    let resp = ui.interact(
        hit,
        id,
        if disabled {
            Sense::hover()
        } else {
            Sense::click_and_drag()
        },
    );
    let mut changed = false;
    if !disabled && (resp.clicked() || resp.dragged()) {
        if let Some(pos) = ui.input(|input| input.pointer.interact_pos()) {
            let t = ((pos.x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0);
            let next = min + (t * (max - min) as f32).round() as u32;
            if next != *value {
                *value = next.clamp(min, max);
                changed = true;
            }
        }
    }
    let t = ((*value).saturating_sub(min) as f32 / (max - min).max(1) as f32).clamp(0.0, 1.0);
    let hover = motion::hover_amount(ui.ctx(), &resp, !disabled);
    let press = motion::press_amount(ui.ctx(), &resp, !disabled);
    ui.painter().rect_filled(
        track,
        CornerRadius::same(3),
        fade(theme::segmented_track(), if disabled { 0.55 } else { 1.0 }),
    );
    let fill_w = track.width() * t;
    if fill_w > 0.0 {
        ui.painter().rect_filled(
            Rect::from_min_size(track.min, Vec2::new(fill_w, track.height())),
            CornerRadius::same(3),
            fade(theme::brand(), if disabled { 0.55 } else { 1.0 }),
        );
    }
    let knob = Pos2::new(track.left() + fill_w, track.center().y);
    let radius = 8.5 + hover * 1.5 - press * 0.8;
    ui.painter()
        .circle_filled(knob, radius + 2.0, theme::card_bg());
    ui.painter().circle_filled(
        knob,
        radius,
        fade(theme::brand(), if disabled { 0.55 } else { 1.0 }),
    );
    if !disabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    changed
}

fn pill_option(
    ui: &mut Ui,
    label: &str,
    selected: bool,
    enabled: bool,
    compact: bool,
    touch_target: bool,
) -> bool {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        theme::medium_font(13.0),
        theme::text_primary(),
    );
    let min_h = if compact || touch_target { 44.0 } else { 36.0 };
    let width = (galley.size().x + 30.0).max(min_h);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, min_h), Sense::click());
    let hover = motion::hover_amount(ui.ctx(), &resp, enabled);
    let press = motion::press_amount(ui.ctx(), &resp, enabled);
    let alpha = if enabled { 1.0 } else { 0.48 };
    let fill = if selected {
        fade(theme::brand(), alpha)
    } else if press > 0.05 {
        fade(theme::brand_soft(), alpha)
    } else if hover > 0.005 {
        fade(icon_badge_fill(), alpha)
    } else {
        fade(field_fill(), alpha)
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same((min_h * 0.5) as u8), fill);
    if !selected {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same((min_h * 0.5) as u8),
            Stroke::new(1.0, fade(theme::divider(), alpha)),
            StrokeKind::Inside,
        );
    }
    let ink = if selected {
        theme::on_brand()
    } else {
        theme::text_primary()
    };
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        fade(ink, alpha),
    );
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    enabled && resp.clicked()
}

fn paint_switch_progress(ui: &Ui, rect: Rect, progress: f32, opacity: f32) {
    let progress = progress.clamp(0.0, 1.0);
    let off = theme::blend(theme::segmented_track(), theme::text_faint(), 0.28);
    let track = theme::blend(off, theme::brand(), progress);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(11), fade(track, opacity));
    let radius = rect.height() * 0.5 - 2.5;
    let x = rect.left() + 2.5 + radius + progress * (rect.width() - 5.0 - radius * 2.0);
    ui.painter().circle_filled(
        Pos2::new(x, rect.center().y),
        radius,
        fade(theme::on_brand(), opacity),
    );
}
