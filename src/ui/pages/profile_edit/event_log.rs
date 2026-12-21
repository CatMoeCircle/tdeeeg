//! 近期操作页：搜索、筛选、聊天式时间线与分页加载。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use crate::ui::components::touch;
use crate::ui::components::widgets;
use eframe::egui::{
    self, Align, CornerRadius, CursorIcon, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind,
    Ui, Vec2,
};

use super::motion;
use super::prims::{
    self, app_card, empty_hint, error_row, fade, icon_badge_fill, loading_skeleton, row_divider,
    row_hover, section_head, switch_text_row, truncate_text,
};
use super::state::{EditMenuEntry, GroupEditAction, GroupEditOutcome, GroupEditState};
use super::types::{EventLogFilters, GroupEditData, GroupEventRow};

const ROW_H: f32 = 84.0;
const MORE_SIZE: f32 = 40.0;
const CARD_RADIUS: u8 = 14;

/// 近期操作页入口。
pub(super) fn event_log_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let compact = motion::layout_class(ui) == super::motion::LayoutClass::Compact;
    let touch_mode =
        state.touch_mode || motion::touch_target(ui.ctx(), ui) || touch::touch_in_frame(ui.ctx());

    let width = ui.available_width();
    let (toolbar, _) = ui.allocate_exact_size(Vec2::new(width, 44.0), Sense::hover());
    let filter_w = 44.0;
    let gap = 10.0;
    let search_w = (width - filter_w - gap).max(120.0);
    let search_rect = Rect::from_min_size(toolbar.min, Vec2::new(search_w, 44.0));
    let mut search_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(search_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    prims::search_field(
        &mut search_ui,
        &mut state.event_search,
        &crate::i18n::tr("Search", "Search"),
        ("event_log_search", data.chat_id),
    );
    drop(search_ui);
    let filter_rect = Rect::from_min_size(
        Pos2::new(search_rect.right() + gap, toolbar.top()),
        Vec2::splat(filter_w),
    );
    let filter_resp = ui.interact(
        filter_rect,
        ui.scope_id().with(("event_filter_open", data.chat_id)),
        Sense::click(),
    );
    let filter_hover = motion::hover_amount(ui.ctx(), &filter_resp, true);
    let all_on = filters_all(&state.event_filters_applied);
    ui.painter().rect_filled(
        filter_rect,
        CornerRadius::same(CARD_RADIUS),
        theme::blend(theme::card_bg(), row_hover(), filter_hover),
    );
    ui.painter().rect_stroke(
        filter_rect,
        CornerRadius::same(CARD_RADIUS),
        Stroke::new(
            1.0,
            if !all_on {
                theme::brand()
            } else {
                theme::divider()
            },
        ),
        StrokeKind::Inside,
    );
    icons::paint(
        ui,
        Icon::List,
        Rect::from_center_size(filter_rect.center(), Vec2::splat(20.0)),
        if !all_on {
            theme::brand()
        } else {
            theme::text_muted()
        },
    );
    if !all_on {
        ui.painter().circle_filled(
            Pos2::new(filter_rect.right() - 9.0, filter_rect.top() + 9.0),
            4.0,
            theme::brand(),
        );
    }
    if filter_resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if filter_resp.clicked() {
        state.event_filters = state.event_filters_applied.clone();
        state.event_filters_open = true;
    }
    ui.add_space(14.0);

    let needle = state.event_search.trim().to_lowercase();
    let filtered: Vec<&GroupEventRow> = data
        .event_log
        .iter()
        .filter(|row| {
            needle.is_empty()
                || row.actor.to_lowercase().contains(&needle)
                || row.action.to_lowercase().contains(&needle)
                || row.time.to_lowercase().contains(&needle)
        })
        .collect();

    if data.loading && data.event_log.is_empty() {
        loading_skeleton(ui, 6, true);
        event_filter_dialog(ui, data, state, out);
        return;
    }
    if let Some(error) = data.load_error.as_deref() {
        if data.event_log.is_empty() {
            error_row(ui, error);
            event_filter_dialog(ui, data, state, out);
            return;
        }
    }
    if filtered.is_empty() {
        empty_hint(ui, &crate::i18n::tr_owned("NoResult"));
    } else {
        app_card(ui, |ui| {
            for (index, row) in filtered.iter().enumerate() {
                if index > 0 {
                    row_divider(ui);
                }
                event_row(
                    ui,
                    data,
                    state,
                    out,
                    row,
                    index,
                    filtered.len(),
                    touch_mode,
                    compact,
                );
            }
        });
    }

    if state.events_has_more && !filtered.is_empty() {
        let events_loading = state.events_loading;
        ui.add_space(14.0);
        ui.vertical_centered(|ui| {
            let label = if events_loading {
                crate::i18n::tr("Loading", "Loading...")
            } else {
                crate::i18n::tr("ShowMore", "Show More")
            };
            if prims::primary_button(ui, &label, !events_loading && !data.loading) {
                out.push(GroupEditAction::LoadMoreEvents);
            }
        });
    }

    event_filter_dialog(ui, data, state, out);
}

fn event_row(
    ui: &mut Ui,
    _data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
    event: &GroupEventRow,
    index: usize,
    total: usize,
    touch_mode: bool,
    compact: bool,
) {
    let (rect, row_resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::click());
    let more_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 12.0 - MORE_SIZE * 0.5, rect.center().y),
        Vec2::splat(MORE_SIZE),
    );
    let more_resp = ui.interact(
        more_rect,
        ui.scope_id().with(("event_more", event.id)),
        Sense::click(),
    );

    let hover = motion::hover_amount(ui.ctx(), &row_resp, true);
    let press = motion::press_amount(ui.ctx(), &row_resp, true);
    let bg_alpha = hover.max(press * 0.78);
    if bg_alpha > 0.01 {
        ui.painter().with_clip_rect(rect).rect_filled(
            rect.shrink2(Vec2::new(4.0, 2.0)),
            CornerRadius::same(CARD_RADIUS),
            fade(row_hover(), bg_alpha),
        );
    }

    let avatar = Rect::from_center_size(
        Pos2::new(rect.left() + 14.0 + 20.0, rect.center().y),
        Vec2::splat(40.0),
    );
    let rail = avatar.center().x;
    let line_top = if index == 0 {
        rect.center().y
    } else {
        rect.top()
    };
    let line_bottom = if index + 1 == total {
        rect.center().y
    } else {
        rect.bottom()
    };
    ui.painter().line_segment(
        [Pos2::new(rail, line_top), Pos2::new(rail, line_bottom)],
        Stroke::new(1.0, theme::divider()),
    );
    crate::ui::components::avatars::paint_account(
        ui,
        avatar,
        &event.actor,
        theme::avatar_color_index(&event.actor) as u8,
        event.photo.as_ref(),
        false,
        100,
        false,
        crate::tdlib::queue::Priority::Low,
    );

    let content_left = avatar.right() + 12.0;
    let content_right = more_rect.left() - 8.0;
    let text_w = (content_right - content_left).max(60.0);
    let header_top = rect.top() + 12.0;
    let time_w = if event.time.is_empty() {
        0.0
    } else {
        ui.painter()
            .layout_no_wrap(
                event.time.clone(),
                FontId::proportional(11.5),
                theme::text_faint(),
            )
            .size()
            .x
            .min(72.0)
    };
    let actor_w = (text_w - time_w - if time_w > 0.0 { 8.0 } else { 0.0 }).max(40.0);
    let actor = if event.actor.trim().is_empty() {
        crate::i18n::tr("ChannelAdministrators", "Admins")
    } else {
        event.actor.clone()
    };
    truncate_text(
        ui,
        Pos2::new(content_left, header_top),
        &actor,
        13.0,
        theme::text_muted(),
        actor_w,
    );
    if time_w > 0.0 {
        truncate_text(
            ui,
            Pos2::new(content_right - time_w, header_top + 1.0),
            &event.time,
            11.5,
            theme::text_faint(),
            time_w + 4.0,
        );
    }

    let action = crate::i18n::tr_owned(&event.action);
    let color = theme::text_primary();
    let mut job = egui::text::LayoutJob::simple(action, FontId::proportional(14.0), color, text_w);
    job.wrap.max_rows = 2;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    widgets::paint_wrapped(
        ui,
        Pos2::new(content_left, header_top + 24.0),
        &galley,
        color,
    );

    let more_hover = motion::hover_amount(ui.ctx(), &more_resp, true);
    if more_hover > 0.01 || more_resp.hovered() {
        ui.painter().circle_filled(
            more_rect.center(),
            MORE_SIZE * 0.5,
            fade(icon_badge_fill(), more_hover.max(0.35)),
        );
    }
    icons::paint(
        ui,
        Icon::MoreHorizontal,
        Rect::from_center_size(more_rect.center(), Vec2::splat(20.0)),
        if more_resp.hovered() {
            theme::text_primary()
        } else {
            theme::text_faint()
        },
    );
    if more_resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let entries = event_menu_entries(event);
    let mut open_menu = |position: Pos2, anchor: Option<Rect>, is_touch: bool| {
        if entries.is_empty() {
            return;
        }
        super::menu::request_at(state, position, anchor, is_touch, entries.clone());
    };
    if let Some(position) = touch::secondary_or_long_press(ui.ctx(), &row_resp) {
        open_menu(
            position,
            Some(more_rect),
            touch_mode || touch::touch_in_frame(ui.ctx()),
        );
    }
    if more_resp.clicked() {
        open_menu(more_rect.center(), Some(more_rect), touch_mode);
    }
    if row_resp.clicked()
        && !more_resp.clicked()
        && !more_resp.hovered()
        && event.sender_user_id > 0
    {
        out.push(GroupEditAction::OpenMemberProfile(event.sender_user_id));
    }
    let _ = (compact, _data);
}

fn event_menu_entries(event: &GroupEventRow) -> Vec<EditMenuEntry> {
    let mut entries = Vec::new();
    if event.sender_user_id > 0 {
        entries.push(menu_entry(
            crate::i18n::tr("ViewProfile", "View Profile"),
            Icon::UserRound,
            GroupEditAction::OpenMemberProfile(event.sender_user_id),
            false,
        ));
    }
    if !event.action.trim().is_empty() {
        entries.push(menu_entry(
            crate::i18n::tr("Copy", "Copy"),
            Icon::Copy,
            GroupEditAction::Copy(event.action.clone()),
            false,
        ));
    }
    entries
}

fn menu_entry(label: String, icon: Icon, action: GroupEditAction, danger: bool) -> EditMenuEntry {
    EditMenuEntry {
        label,
        subtitle: None,
        icon,
        action,
        danger,
        separator_before: false,
    }
}

fn filters_all(filters: &EventLogFilters) -> bool {
    [
        filters.message_edits,
        filters.message_deletions,
        filters.message_pins,
        filters.member_joins,
        filters.member_leaves,
        filters.member_invites,
        filters.member_promotions,
        filters.member_restrictions,
        filters.member_tag_changes,
        filters.info_changes,
        filters.setting_changes,
        filters.invite_link_changes,
        filters.video_chat_changes,
        filters.forum_changes,
    ]
    .into_iter()
    .all(|value| value)
}

fn set_all_filters(filters: &mut EventLogFilters, value: bool) {
    filters.message_edits = value;
    filters.message_deletions = value;
    filters.message_pins = value;
    filters.member_joins = value;
    filters.member_leaves = value;
    filters.member_invites = value;
    filters.member_promotions = value;
    filters.member_restrictions = value;
    filters.member_tag_changes = value;
    filters.info_changes = value;
    filters.setting_changes = value;
    filters.invite_link_changes = value;
    filters.video_chat_changes = value;
    filters.forum_changes = value;
}

fn event_filter_dialog(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    if !state.event_filters_open {
        return;
    }
    let channel = data.kind.is_channel();
    let title = crate::i18n::tr("EventLogFilterByActions", "Filter actions");
    let mut draft = state.event_filters.clone();
    let outcome = kit::modal_dialog(
        ui.ctx(),
        "group_edit_event_filters",
        &title,
        480.0,
        |ui| {
            let mut all_on = filters_all(&draft);
            if switch_text_row(
                ui,
                &crate::i18n::tr("EventLogFilterAll", "All actions"),
                None,
                false,
                &mut all_on,
            ) {
                set_all_filters(&mut draft, all_on);
            }

            section_head(
                ui,
                &crate::i18n::tr("EventLogFilterSectionMessages", "Messages"),
            );
            ui.add_space(6.0);
            app_card(ui, |ui| {
                filter_switch(
                    ui,
                    &mut draft.message_edits,
                    &crate::i18n::tr("EventLogFilterEditedMessages", "Edited Messages"),
                );
                row_divider(ui);
                filter_switch(
                    ui,
                    &mut draft.message_deletions,
                    &crate::i18n::tr("EventLogFilterDeletedMessages", "Deleted Messages"),
                );
                row_divider(ui);
                filter_switch(
                    ui,
                    &mut draft.message_pins,
                    &crate::i18n::tr("EventLogFilterPinnedMessages", "Pinned Messages"),
                );
            });
            ui.add_space(14.0);

            section_head(
                ui,
                &if channel {
                    crate::i18n::tr("EventLogFilterSectionSubscribers", "Subscribers and Admins")
                } else {
                    crate::i18n::tr("EventLogFilterSectionMembers", "Members and Admins")
                },
            );
            ui.add_space(6.0);
            app_card(ui, |ui| {
                filter_switch(
                    ui,
                    &mut draft.member_joins,
                    &if channel {
                        crate::i18n::tr("EventLogFilterNewSubscribers", "New Subscribers")
                    } else {
                        crate::i18n::tr("EventLogFilterNewMembers", "New Members")
                    },
                );
                row_divider(ui);
                filter_switch(
                    ui,
                    &mut draft.member_leaves,
                    &if channel {
                        crate::i18n::tr(
                            "EventLogFilterLeavingSubscribers2",
                            "Subscribers Left the Channel",
                        )
                    } else {
                        crate::i18n::tr("EventLogFilterLeavingMembers2", "Members Left the Group")
                    },
                );
                row_divider(ui);
                filter_switch(
                    ui,
                    &mut draft.member_invites,
                    &crate::i18n::tr("Invite", "Invited Members"),
                );
                row_divider(ui);
                filter_switch(
                    ui,
                    &mut draft.member_promotions,
                    &crate::i18n::tr("EventLogFilterNewAdmins", "Admin Rights"),
                );
                row_divider(ui);
                filter_switch(
                    ui,
                    &mut draft.member_restrictions,
                    &crate::i18n::tr("EventLogFilterNewRestrictions", "New Exceptions"),
                );
                row_divider(ui);
                filter_switch(
                    ui,
                    &mut draft.member_tag_changes,
                    &crate::i18n::tr("EventLogFilterMembersRank", "Member Tag Updates"),
                );
            });
            ui.add_space(14.0);

            section_head(
                ui,
                &if channel {
                    crate::i18n::tr("EventLogFilterSectionChannelSettings", "Channel Settings")
                } else {
                    crate::i18n::tr("EventLogFilterSectionGroupSettings", "Group Settings")
                },
            );
            ui.add_space(6.0);
            app_card(ui, |ui| {
                filter_switch(
                    ui,
                    &mut draft.info_changes,
                    &if channel {
                        crate::i18n::tr("EventLogFilterChannelInfo", "Channel Info")
                    } else {
                        crate::i18n::tr("EventLogFilterGroupInfo", "Group Info")
                    },
                );
                row_divider(ui);
                filter_switch(
                    ui,
                    &mut draft.setting_changes,
                    &crate::i18n::tr("Settings", "Settings"),
                );
                row_divider(ui);
                filter_switch(
                    ui,
                    &mut draft.invite_link_changes,
                    &crate::i18n::tr("EventLogFilterInvites", "Invite Links"),
                );
                row_divider(ui);
                filter_switch(
                    ui,
                    &mut draft.video_chat_changes,
                    &crate::i18n::tr("EventLogFilterCalls", "Video Chats"),
                );
                row_divider(ui);
                filter_switch(
                    ui,
                    &mut draft.forum_changes,
                    &crate::i18n::tr("Topics", "Topics"),
                );
            });
        },
        Some(|ui: &mut Ui| {
            let mut choice = kit::ModalChoice::None;
            if kit::button(
                ui,
                &crate::i18n::tr("ApproveNewMembersApplyToLinksApply", "Apply"),
                true,
            ) {
                choice = kit::ModalChoice::Primary;
            }
            if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                choice = kit::ModalChoice::Close;
            }
            choice
        }),
    );
    if outcome.primary {
        state.event_filters = draft.clone();
        state.event_filters_applied = draft.clone();
        state.event_filters_open = false;
        out.push(GroupEditAction::ApplyEventFilters(draft));
    } else if outcome.closed {
        state.event_filters = state.event_filters_applied.clone();
        state.event_filters_open = false;
    } else {
        state.event_filters = draft.clone();
    }
}

fn filter_switch(ui: &mut Ui, value: &mut bool, label: &str) {
    let mut on = *value;
    if switch_text_row(ui, label, None, false, &mut on) {
        *value = on;
    }
}
