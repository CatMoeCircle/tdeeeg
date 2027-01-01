//! 成员、管理员、黑名单列表与成员操作的共享交互。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::touch;
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontId, Layout, Margin, Pos2, Rect, Sense,
    Stroke, StrokeKind, Ui, Vec2,
};

use super::motion::{self, LayoutClass};
use super::perm::{self, MemberMenuAction};
use super::prims::{
    self, app_card, empty_hint, fade, icon_badge_fill, loading_skeleton, row_divider, row_hover,
    switch_text_row,
};
use super::state::{
    AdminEditDraft, EditMenuEntry, EditMenuRequest, GroupEditAction, GroupEditOutcome,
    GroupEditState, MemberPickerMode, MemberPickerState,
};
use super::types::{
    AdminRights, GroupEditData, GroupEditPage, GroupMemberRow, RestrictedMemberDraft,
};

const MEMBER_ROW_H: f32 = 72.0;
const MEMBER_ROW_PAD: f32 = 14.0;
const MEMBER_AVATAR: f32 = 44.0;
const MEMBER_ACTION: f32 = 44.0;
const CARD_RADIUS: u8 = 14;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowGroup {
    Contacts,
    Bots,
    Other,
}

struct RowInteraction {
    clicked: bool,
    menu: Option<(Pos2, Option<Rect>, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ActionKind {
    Primary,
    Secondary,
    Danger,
}

pub(super) struct ActionButton<'a> {
    pub label: &'a str,
    pub icon: Icon,
    pub kind: ActionKind,
    pub enabled: bool,
}

pub(super) fn paint_dynamic_centered(
    ui: &Ui,
    rect: Rect,
    x: f32,
    text: &str,
    font: FontId,
    color: Color32,
    max_w: f32,
) {
    if text.is_empty() || max_w <= 0.0 {
        return;
    }
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        Pos2::new(x, rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
}

pub(super) fn action_bar(
    ui: &mut Ui,
    compact: bool,
    actions: &[ActionButton<'_>],
) -> Option<usize> {
    if actions.is_empty() {
        return None;
    }
    let gap = 10.0;
    let button_h = 46.0;
    let width = ui.available_width();
    if compact {
        let total_h =
            actions.len() as f32 * button_h + actions.len().saturating_sub(1) as f32 * gap;
        let (outer, _) = ui.allocate_exact_size(Vec2::new(width, total_h), Sense::hover());
        for (index, action) in actions.iter().enumerate() {
            let rect = Rect::from_min_size(
                Pos2::new(outer.left(), outer.top() + index as f32 * (button_h + gap)),
                Vec2::new(width, button_h),
            );
            if draw_action_button(ui, rect, action) {
                return Some(index);
            }
        }
        return None;
    }

    let button_w = ((width - gap * actions.len().saturating_sub(1) as f32) / actions.len() as f32)
        .clamp(132.0, 240.0);
    let total_w = button_w * actions.len() as f32 + gap * actions.len().saturating_sub(1) as f32;
    let (outer, _) = ui.allocate_exact_size(Vec2::new(width, button_h), Sense::hover());
    let start_x = (outer.right() - total_w).max(outer.left());
    for (index, action) in actions.iter().enumerate() {
        let rect = Rect::from_min_size(
            Pos2::new(start_x + index as f32 * (button_w + gap), outer.top()),
            Vec2::new(button_w, button_h),
        );
        if draw_action_button(ui, rect, action) {
            return Some(index);
        }
    }
    None
}

fn draw_action_button(ui: &Ui, rect: Rect, action: &ActionButton<'_>) -> bool {
    let resp = ui.interact(
        rect,
        ui.scope_id()
            .with(("profile_edit_action", action.label, rect.min.x as i32)),
        if action.enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = motion::hover_amount(ui.ctx(), &resp, action.enabled);
    let press = motion::press_amount(ui.ctx(), &resp, action.enabled);
    let opacity = if action.enabled { 1.0 } else { 0.46 };

    let (fill, border, ink) = match action.kind {
        ActionKind::Primary => {
            let base = theme::brand();
            (
                theme::blend(base, theme::on_brand(), hover * 0.14),
                theme::brand_hover(),
                theme::on_brand(),
            )
        }
        ActionKind::Secondary => (
            theme::blend(theme::card_bg(), theme::text_primary(), 0.05 + hover * 0.05),
            theme::divider(),
            theme::text_primary(),
        ),
        ActionKind::Danger => {
            let error = theme::error();
            (
                theme::blend(theme::card_bg(), error, 0.08 + hover * 0.06 + press * 0.04),
                fade(error, 0.42),
                error,
            )
        }
    };
    let scale = 1.0 - press * 0.012;
    let rect = Rect::from_center_size(rect.center(), rect.size() * scale);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(12), fade(fill, opacity));
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0, fade(border, opacity)),
        StrokeKind::Inside,
    );
    let ink = fade(ink, opacity);
    let font = theme::medium_font(14.0);
    let galley = ui
        .painter()
        .layout_no_wrap(action.label.to_owned(), font.clone(), ink);
    let icon_w = 18.0;
    let content_w = icon_w + 8.0 + galley.size().x;
    let start_x = rect.center().x - content_w * 0.5;
    icons::paint(
        ui,
        action.icon,
        Rect::from_center_size(
            Pos2::new(start_x + icon_w * 0.5, rect.center().y),
            Vec2::splat(icon_w),
        ),
        ink,
    );
    ui.painter().galley(
        Pos2::new(
            start_x + icon_w + 8.0,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        ink,
    );
    if action.enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    action.enabled && resp.clicked()
}

pub(super) fn member_page(
    ui: &mut Ui,
    data: &GroupEditData,
    items: &[GroupMemberRow],
    page: GroupEditPage,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let compact = motion::layout_class(ui) == LayoutClass::Compact;
    let touch_mode =
        state.touch_mode || motion::touch_target(ui.ctx(), ui) || touch::touch_in_frame(ui.ctx());
    let search_id = ui
        .scope_id()
        .with(("group_member_search", page as usize, data.chat_id));
    let mut query = ui
        .ctx()
        .data(|data| data.get_temp::<String>(search_id))
        .unwrap_or_default();
    if search_field(
        ui,
        &mut query,
        compact,
        &crate::i18n::tr("Search", "Search"),
    ) {
        ui.ctx()
            .data_mut(|data| data.insert_temp(search_id, query.clone()));
    }

    if page == GroupEditPage::Members && data.kind.is_true_supergroup() && data.can_hide_members {
        ui.add_space(12.0);
        let mut hidden = data.has_hidden_members;
        if switch_text_row(
            ui,
            &crate::i18n::tr("ChannelHideMembers", "Hide Members"),
            None,
            false,
            &mut hidden,
        ) {
            out.push(GroupEditAction::SetHiddenMembers(hidden));
        }
    }

    if page == GroupEditPage::Admins {
        admin_page_controls(ui, data, state, out);
        if perm::can_promote_members(data) {
            ui.add_space(12.0);
            if prims::primary_button(ui, &crate::i18n::tr("ChannelAddAdmin", "Add Admin"), true) {
                state.member_picker = Some(MemberPickerState {
                    mode: MemberPickerMode::AddAdmin,
                    query: String::new(),
                });
            }
        }
    }

    ui.add_space(12.0);
    let needle = query.trim().to_lowercase();
    let filtered: Vec<&GroupMemberRow> = items
        .iter()
        .filter(|member| member_matches(member, &needle))
        .collect();

    app_card(ui, |ui| {
        if data.loading && items.is_empty() {
            loading_skeleton(ui, 8, true);
            return;
        }
        if filtered.is_empty() {
            if page == GroupEditPage::Members && data.members_loading {
                loading_skeleton(ui, 3, true);
                return;
            }
            empty_hint(ui, &crate::i18n::tr_owned("NoResult"));
            return;
        }

        if page == GroupEditPage::Members {
            let groups = [
                (
                    RowGroup::Contacts,
                    crate::i18n::tr("GroupContacts", "Contacts in this group"),
                ),
                (RowGroup::Bots, crate::i18n::tr("ChannelBots", "Bots")),
                (
                    RowGroup::Other,
                    crate::i18n::tr("ChannelOtherMembers", "Other members"),
                ),
            ];
            let mut first_group = true;
            for (group, label) in groups {
                let rows: Vec<&GroupMemberRow> = filtered
                    .iter()
                    .copied()
                    .filter(|member| row_group(member) == group)
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                if !first_group {
                    row_divider(ui);
                }
                first_group = false;
                group_header(ui, &label, rows.len());
                for (index, member) in rows.into_iter().enumerate() {
                    if index > 0 {
                        row_divider(ui);
                    }
                    draw_list_member(ui, data, page, member, state, out, touch_mode, compact);
                }
            }
        } else {
            let mut rows = filtered;
            if page == GroupEditPage::Admins {
                rows.sort_by_key(|member| {
                    if member.is_creator {
                        0
                    } else if member.is_self {
                        1
                    } else {
                        2
                    }
                });
            }
            for (index, member) in rows.into_iter().enumerate() {
                if index > 0 {
                    row_divider(ui);
                }
                draw_list_member(ui, data, page, member, state, out, touch_mode, compact);
            }
        }
    });

    if page == GroupEditPage::Members && data.kind.is_supergroup() {
        if data.members_loading {
            ui.add_space(12.0);
            loading_skeleton(ui, 2, true);
        } else if data.members_error {
            ui.add_space(12.0);
            if prims::primary_button(ui, &crate::i18n::tr_owned("Retry"), true) {
                out.push(GroupEditAction::RetryMembers);
            }
        } else if !data.members_exhausted {
            ui.add_space(12.0);
            let label = crate::i18n::tr("ShowMore", "own.common.load_more");
            if prims::primary_button(ui, &label, true) {
                out.push(GroupEditAction::LoadMoreMembers);
            }
        }
    }
}

pub(super) fn admin_rights_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    super::admin_rights::admin_rights_page(ui, data, state, out);
}

pub(super) fn restricted_member_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    super::admin_rights::restricted_member_page(ui, data, state, out);
}

pub(super) fn draft_admin(
    _data: &GroupEditData,
    state: &mut GroupEditState,
    member: &GroupMemberRow,
) {
    let existing = member.is_admin;
    let rights = if existing {
        member.admin_rights.unwrap_or_default()
    } else {
        AdminRights::default()
    };
    state.admin_edit = Some(AdminEditDraft {
        user_id: member.id,
        name: member.name.clone(),
        username: member.username.clone(),
        is_bot: member.is_bot,
        // 草稿跨帧持有，保存时与本值比较判断头衔是否改动。
        photo: member.photo.clone(),
        custom_title: member.custom_title.clone(),
        original_title: member.custom_title.clone(),
        rights,
        original_rights: rights,
        existing,
        loaded: !existing || member.admin_rights.is_some(),
    });
    state.menu = None;
}

pub(super) fn draft_restricted(
    data: &GroupEditData,
    state: &mut GroupEditState,
    member: &GroupMemberRow,
) {
    let existing = member.is_restricted;
    let permissions = member
        .restricted_permissions
        .clone()
        .unwrap_or_else(|| data.permissions.clone());
    let until_date = if existing {
        member.restricted_until_date
    } else {
        i64::from(super::prims::unix_now()) + 86_400
    };
    state.restricted_edit = Some(RestrictedMemberDraft {
        user_id: member.id,
        name: member.name.clone(),
        username: member.username.clone(),
        photo: member.photo.clone(),
        is_member: true,
        original_permissions: permissions.clone(),
        original_until_date: until_date,
        permissions,
        until_date,
        existing,
    });
    state.menu = None;
}

fn member_matches(member: &GroupMemberRow, needle: &str) -> bool {
    needle.is_empty()
        || member.name.to_lowercase().contains(needle)
        || member.username.to_lowercase().contains(needle)
        || member.custom_title.to_lowercase().contains(needle)
        || member.status.to_lowercase().contains(needle)
}

fn row_group(member: &GroupMemberRow) -> RowGroup {
    if member.is_bot {
        RowGroup::Bots
    } else if member.is_contact {
        RowGroup::Contacts
    } else {
        RowGroup::Other
    }
}

fn group_header(ui: &mut Ui, label: &str, count: usize) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
    paint_dynamic_centered(
        ui,
        rect,
        rect.left() + MEMBER_ROW_PAD,
        label,
        theme::medium_font(12.0),
        theme::text_muted(),
        (rect.width() - 88.0).max(40.0),
    );
    let count_text = count.to_string();
    let galley =
        ui.painter()
            .layout_no_wrap(count_text, theme::medium_font(11.0), theme::text_faint());
    ui.painter().galley(
        Pos2::new(
            rect.right() - MEMBER_ROW_PAD - galley.size().x,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        theme::text_faint(),
    );
}

fn search_field(ui: &mut Ui, query: &mut String, compact: bool, placeholder: &str) -> bool {
    let height = if compact { 48.0 } else { 44.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let fill = prims::field_fill();
    ui.painter()
        .rect_filled(rect, CornerRadius::same(CARD_RADIUS), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(CARD_RADIUS),
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    icons::paint(
        ui,
        Icon::Search,
        Rect::from_center_size(
            Pos2::new(rect.left() + 22.0, rect.center().y),
            Vec2::splat(18.0),
        ),
        theme::text_faint(),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(Vec2::new(42.0, 8.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let text_w = (rect.width() - 96.0).max(40.0);
    let resp = child.add(
        egui::TextEdit::singleline(query)
            .frame(egui::Frame::NONE)
            .margin(Margin::same(0))
            .hint_text(placeholder.to_owned())
            .font(FontId::proportional(15.0))
            .desired_width(text_w),
    );
    let focused = resp.has_focus();
    let mut changed = resp.changed();
    let mut clear = false;
    if !query.is_empty() {
        let clear_rect = Rect::from_center_size(
            Pos2::new(rect.right() - 22.0, rect.center().y),
            Vec2::splat(40.0),
        );
        let clear_resp = ui.interact(
            clear_rect,
            ui.scope_id().with("member_search_clear"),
            Sense::click(),
        );
        if motion::hover_amount(ui.ctx(), &clear_resp, true) > 0.0 && clear_resp.hovered() {
            ui.painter()
                .circle_filled(clear_rect.center(), 16.0, row_hover());
        }
        icons::paint(
            ui,
            Icon::Close,
            Rect::from_center_size(clear_rect.center(), Vec2::splat(16.0)),
            theme::text_muted(),
        );
        clear = clear_resp.clicked();
    }
    if clear {
        query.clear();
        changed = true;
        ui.ctx()
            .memory_mut(|memory| memory.surrender_focus(resp.id));
    }
    if focused {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(CARD_RADIUS),
            Stroke::new(1.5, theme::brand()),
            StrokeKind::Inside,
        );
    }
    changed
}

fn admin_page_controls(
    ui: &mut Ui,
    data: &GroupEditData,
    _state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let show_signing = data.kind.is_channel() && data.can_change_info;
    let show_spam = data.can_toggle_aggressive_anti_spam;
    if !show_signing && !show_spam {
        return;
    }
    ui.add_space(12.0);
    app_card(ui, |ui| {
        let mut first = true;
        if show_signing {
            if !first {
                row_divider(ui);
            }
            first = false;
            let mut sign = data.sign_messages;
            if switch_text_row(
                ui,
                &crate::i18n::tr("ChannelSignMessages", "Sign Messages"),
                None,
                false,
                &mut sign,
            ) {
                out.push(GroupEditAction::SetChannelSigning {
                    sign_messages: sign,
                    show_message_sender: sign && data.show_message_sender,
                });
            }
            if !first {
                row_divider(ui);
            }
            first = false;
            let mut show_sender = data.show_message_sender;
            if switch_text_row(
                ui,
                &crate::i18n::tr("ChannelSignMessagesWithProfile", "Show Authors' Profiles"),
                None,
                !data.sign_messages && !show_sender,
                &mut show_sender,
            ) {
                out.push(GroupEditAction::SetChannelSigning {
                    sign_messages: data.sign_messages || show_sender,
                    show_message_sender: show_sender,
                });
            }
        }
        if show_spam {
            if !first {
                row_divider(ui);
            }
            let mut spam = data.has_aggressive_anti_spam_enabled;
            if switch_text_row(
                ui,
                &crate::i18n::tr("ChannelAntiSpam", "Aggressive Anti-Spam"),
                None,
                false,
                &mut spam,
            ) {
                out.push(GroupEditAction::SetAggressiveAntiSpam(spam));
            }
        }
    });
}

fn draw_list_member(
    ui: &mut Ui,
    data: &GroupEditData,
    page: GroupEditPage,
    member: &GroupMemberRow,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
    touch_mode: bool,
    compact: bool,
) {
    let interaction = member_row_with_actions(ui, member, touch_mode, compact);
    if let Some((position, anchor, is_touch)) = interaction.menu {
        let entries = member_menu_entries(data, page, member);
        state.menu = if entries.is_empty() {
            None
        } else {
            Some(EditMenuRequest {
                position,
                anchor,
                touch: is_touch,
                items: entries,
            })
        };
    }
    if !interaction.clicked {
        return;
    }
    match page {
        GroupEditPage::Admins => {
            if perm::can_promote_members(data) && perm::can_edit_admin(member) {
                draft_admin(data, state, member);
                out.push(GroupEditAction::OpenAdminRights(member.id));
            } else {
                out.push(GroupEditAction::OpenMemberProfile(member.id));
            }
        }
        GroupEditPage::Members => out.push(GroupEditAction::OpenMemberProfile(member.id)),
        GroupEditPage::Blacklist => out.push(GroupEditAction::OpenMemberProfile(member.id)),
        _ => {
            draft_admin(data, state, member);
            out.push(GroupEditAction::OpenAdminRights(member.id));
        }
    }
}

fn member_row_with_actions(
    ui: &mut Ui,
    member: &GroupMemberRow,
    touch_mode: bool,
    compact: bool,
) -> RowInteraction {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), MEMBER_ROW_H),
        Sense::click(),
    );
    let more_rect = Rect::from_center_size(
        Pos2::new(
            rect.right() - MEMBER_ROW_PAD - MEMBER_ACTION * 0.5,
            rect.center().y,
        ),
        Vec2::splat(MEMBER_ACTION),
    );
    let more_resp = ui.interact(
        more_rect,
        ui.scope_id().with(("member_row_more", member.id)),
        Sense::click(),
    );
    let hover = motion::hover_amount(
        ui.ctx(),
        &resp,
        !more_resp.hovered() && !more_resp.is_pointer_button_down_on(),
    );
    let press = motion::press_amount(ui.ctx(), &resp, true);
    let bg = if press > 0.0 {
        fade(theme::brand_soft(), press.max(hover) * 0.75)
    } else {
        fade(row_hover(), hover)
    };
    if hover > 0.01 || press > 0.01 {
        ui.painter().with_clip_rect(rect).rect_filled(
            rect.shrink2(Vec2::new(4.0, 2.0)),
            CornerRadius::same(12),
            bg,
        );
    }

    let avatar_rect = Rect::from_center_size(
        Pos2::new(
            rect.left() + MEMBER_ROW_PAD + MEMBER_AVATAR * 0.5,
            rect.center().y,
        ),
        Vec2::splat(MEMBER_AVATAR),
    );
    crate::ui::components::avatars::paint_account(
        ui,
        avatar_rect,
        &member.name,
        member.accent,
        member.photo.as_ref(),
        member.deleted,
        100,
        false,
        crate::tdlib::queue::Priority::Low,
    );

    let text_left = avatar_rect.right() + 12.0;
    let text_right = more_rect.left() - 6.0;
    let text_w = (text_right - text_left).max(40.0);
    let badge = role_badge(member);
    let badge_w = badge
        .as_ref()
        .map(|(text, _, _)| {
            ui.painter()
                .layout_no_wrap(text.clone(), theme::medium_font(10.5), Color32::PLACEHOLDER)
                .size()
                .x
                + 16.0
        })
        .unwrap_or(0.0);
    let badge_space = if compact { 0.0 } else { badge_w + 8.0 };
    let name_w = (text_w - badge_space).max(36.0);
    paint_dynamic_centered(
        ui,
        rect,
        text_left,
        &member.name,
        theme::medium_font(15.0),
        if member.deleted {
            theme::text_muted()
        } else {
            theme::text_primary()
        },
        name_w,
    );
    if !compact {
        if let Some((label, bg_color, fg_color)) = badge {
            paint_badge(
                ui,
                Pos2::new(text_left + name_w + 8.0, rect.center().y - 12.0),
                &label,
                bg_color,
                fg_color,
            );
        }
    }
    let mut subtitle = if member.username.trim().is_empty() {
        member.status.clone()
    } else {
        format!("@{} · {}", member.username.trim(), member.status)
    };
    if !member.custom_title.trim().is_empty() && !member.is_admin && !member.is_creator {
        subtitle = format!("{} · {}", member.custom_title.trim(), subtitle);
    }
    paint_dynamic_centered(
        ui,
        Rect::from_min_max(
            Pos2::new(text_left, rect.top() + 34.0),
            Pos2::new(text_right, rect.bottom()),
        ),
        text_left,
        &subtitle,
        FontId::proportional(12.5),
        theme::text_faint(),
        text_w,
    );

    let more_hover = motion::hover_amount(ui.ctx(), &more_resp, true);
    let more_bg = if more_resp.is_pointer_button_down_on() {
        theme::brand_soft()
    } else if touch_mode || compact {
        icon_badge_fill()
    } else {
        fade(icon_badge_fill(), more_hover)
    };
    if more_bg.a() > 0 {
        ui.painter()
            .circle_filled(more_rect.center(), 18.0, more_bg);
    }
    icons::paint(
        ui,
        Icon::MoreHorizontal,
        Rect::from_center_size(more_rect.center(), Vec2::splat(18.0)),
        if more_hover > 0.1 || more_resp.is_pointer_button_down_on() {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
    );

    let row_secondary =
        touch::secondary_or_long_press(ui.ctx(), &resp).filter(|pos| !more_rect.contains(*pos));
    let more_secondary = touch::secondary_or_long_press(ui.ctx(), &more_resp);
    let menu = if let Some(pos) = more_secondary {
        Some((pos, Some(more_rect), touch_mode))
    } else if let Some(pos) = row_secondary {
        Some((pos, None, touch_mode))
    } else if more_resp.clicked() {
        Some((more_rect.center(), Some(more_rect), touch_mode))
    } else {
        None
    };
    if (menu.is_some() || more_resp.hovered()) && !touch_mode {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    RowInteraction {
        clicked: resp.clicked() && !more_resp.clicked() && menu.is_none(),
        menu,
    }
}

fn role_badge(member: &GroupMemberRow) -> Option<(String, Color32, Color32)> {
    if member.is_creator {
        return Some((
            crate::i18n::tr_owned("own.profile.creator"),
            theme::member_tag_owner_bg(),
            theme::text_primary(),
        ));
    }
    if member.is_admin {
        let label = if member.custom_title.trim().is_empty() {
            crate::i18n::tr("ChannelAdministrators", "Administrators")
        } else {
            member.custom_title.trim().to_owned()
        };
        return Some((label, theme::member_tag_admin_bg(), theme::text_primary()));
    }
    if member.is_restricted {
        return Some((
            crate::i18n::tr_owned("own.profile.restricted"),
            theme::warning_soft(),
            theme::warning(),
        ));
    }
    if member.is_bot {
        return Some((
            crate::i18n::tr("ChannelBots", "Bots"),
            prims::field_fill(),
            theme::text_muted(),
        ));
    }
    None
}

fn paint_badge(ui: &Ui, pos: Pos2, text: &str, bg: Color32, fg: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), theme::medium_font(10.5), fg);
    let rect = Rect::from_min_size(pos, Vec2::new(galley.size().x + 16.0, 20.0));
    ui.painter().rect_filled(rect, CornerRadius::same(10), bg);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        fg,
    );
}

pub(super) fn member_menu_entries(
    data: &GroupEditData,
    page: GroupEditPage,
    member: &GroupMemberRow,
) -> Vec<EditMenuEntry> {
    let channel = data.kind.is_channel();
    let mut entries: Vec<EditMenuEntry> = Vec::new();
    let mut push = |label: String, icon: Icon, action: GroupEditAction, danger: bool| {
        let separator_before = danger && entries.last().is_some_and(|entry| !entry.danger);
        entries.push(EditMenuEntry {
            label,
            subtitle: None,
            icon,
            action,
            danger,
            separator_before,
        });
    };
    for action in perm::member_menu_actions(data, page, member) {
        match action {
            MemberMenuAction::OpenProfile => push(
                crate::i18n::tr("ViewProfile", "查看资料"),
                Icon::UserRound,
                GroupEditAction::OpenMemberProfile(member.id),
                false,
            ),
            MemberMenuAction::CopyUsername => push(
                crate::i18n::tr("CopyUsername", "复制用户名"),
                Icon::AtSign,
                GroupEditAction::Copy(format!("@{}", member.username.trim())),
                false,
            ),
            MemberMenuAction::CopyUserLink => push(
                crate::i18n::tr("CopyLink", "FragmentUsernameCopy"),
                Icon::Link2,
                GroupEditAction::Copy(format!("https://t.me/{}", member.username.trim())),
                false,
            ),
            MemberMenuAction::Promote => push(
                crate::i18n::tr("SetAsAdmin", "SetAsAdmin"),
                Icon::Shield,
                GroupEditAction::OpenAdminRights(member.id),
                false,
            ),
            MemberMenuAction::EditRights => push(
                crate::i18n::tr("EditAdminRights", "EditAdmin"),
                Icon::KeyRound,
                GroupEditAction::OpenAdminRights(member.id),
                false,
            ),
            MemberMenuAction::Restrict => push(
                crate::i18n::tr("KickFromSupergroup", "Restrict user"),
                Icon::ShieldAlert,
                GroupEditAction::OpenRestrictedMember(member.id),
                false,
            ),
            MemberMenuAction::EditRestriction => push(
                crate::i18n::tr("UserRestrictions", "User Permissions"),
                Icon::ShieldAlert,
                GroupEditAction::OpenRestrictedMember(member.id),
                false,
            ),
            MemberMenuAction::Demote => push(
                crate::i18n::tr("EditAdminRemoveAdmin", "撤销管理员"),
                Icon::ShieldAlert,
                GroupEditAction::DemoteMember(member.id),
                true,
            ),
            MemberMenuAction::Remove => push(
                if channel {
                    crate::i18n::tr("ChannelRemoveUser", "Remove from channel")
                } else {
                    crate::i18n::tr("KickFromGroup", "Remove from group")
                },
                Icon::Trash2,
                GroupEditAction::RemoveMember(member.id),
                true,
            ),
            MemberMenuAction::AddBack => push(
                if channel {
                    crate::i18n::tr("AddToChannel", "加回频道")
                } else {
                    crate::i18n::tr("AddToGroup", "加回群组")
                },
                Icon::Plus,
                GroupEditAction::AddBackMember(member.id),
                false,
            ),
            MemberMenuAction::DeleteFromList => push(
                crate::i18n::tr_owned("ChannelDeleteFromList"),
                Icon::Ban,
                GroupEditAction::DeleteBannedMember(member.id),
                true,
            ),
        }
    }
    entries
}
