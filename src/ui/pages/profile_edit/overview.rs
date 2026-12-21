//! 主编辑页：身份、基础设置、管理与危险操作。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use eframe::egui::{self, Align, CornerRadius, Layout, Margin, Pos2, Rect, Sense, Ui, Vec2};

use super::motion;
use super::page::{
    auto_translate_locked, leave_or_delete_label, shows_appearance, shows_auto_translate,
    shows_blacklist, shows_boost, shows_direct_messages, shows_discussion_row, shows_event_log,
    shows_history_row, shows_invite_links, shows_linked_channel_row, shows_permissions,
    shows_stats, shows_topics, shows_type_row, type_summary,
};
use super::prims::{
    app_card, card_pad, danger_row, multiline_field, nav_row, paint_icon_badge, paint_pill,
    paint_row_background, row_divider, single_field, switch_row, truncate_text, ROW_PX,
};
use super::state::{GroupConfirm, GroupEditAction, GroupEditOutcome, GroupEditState};
use super::types::{GroupEditData, GroupEditPage, ReactionsMode, TITLE_MAX};

fn paint_photo_button(ui: &mut Ui) -> bool {
    let label = crate::i18n::tr("SetPhoto", "Set Photo");
    let g = ui
        .painter()
        .layout_no_wrap(label, theme::medium_font(12.0), theme::brand());
    let size = Vec2::new((g.size().x + 42.0).max(106.0), 44.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hover = motion::hover_amount(ui.ctx(), &resp, true);
    let press = motion::press_amount(ui.ctx(), &resp, true);
    let fill = if press > 0.02 {
        theme::brand_soft()
    } else {
        theme::blend(theme::brand_soft(), theme::brand_softer(), hover)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(12), fill);
    icons::paint(
        ui,
        Icon::Image,
        Rect::from_center_size(
            Pos2::new(rect.left() + 20.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        theme::brand(),
    );
    ui.painter().galley(
        Pos2::new(rect.left() + 34.0, rect.center().y - g.size().y * 0.5),
        g,
        theme::brand(),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

fn paint_avatar(
    ui: &Ui,
    rect: Rect,
    title: &str,
    photo: Option<&crate::store::models::AvatarPhoto>,
) {
    crate::ui::components::avatars::paint(
        ui,
        rect,
        title,
        theme::avatar_color_index(title) as u8,
        photo,
        100,
        false,
        crate::tdlib::queue::Priority::Low,
    );
}

fn identity_fields(ui: &mut Ui, data: &GroupEditData, state: &mut GroupEditState) {
    let width = ui.available_width();
    let (title_rect, _) = ui.allocate_exact_size(Vec2::new(width, 46.0), Sense::hover());
    let title_hint = if data.kind.is_channel() {
        crate::i18n::tr("EnterChannelName", "Channel name")
    } else {
        crate::i18n::tr("GroupName", "Group name")
    };
    single_field(
        ui,
        title_rect,
        &title_hint,
        &mut state.title,
        data.can_change_info,
    );
    if state.title.chars().count() > TITLE_MAX {
        state.title = state.title.chars().take(TITLE_MAX).collect();
    }

    ui.add_space(10.0);
    let about_h = if width < 420.0 { 104.0 } else { 112.0 };
    let (about_rect, _) = ui.allocate_exact_size(Vec2::new(width, about_h), Sense::hover());
    multiline_field(
        ui,
        about_rect,
        &crate::i18n::tr_owned("own.common.add_a_description"),
        &mut state.about,
        data.can_change_info,
    );
    let about_max = data.about_max.max(1);
    if state.about.chars().count() > about_max {
        state.about = state.about.chars().take(about_max).collect();
    }

    let (counter_rect, _) = ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::hover());
    let counter = format!("{} / {}", state.about.chars().count(), about_max);
    let g = ui
        .painter()
        .layout_no_wrap(counter, theme::medium_font(11.0), theme::text_faint());
    ui.painter().galley(
        Pos2::new(counter_rect.right() - g.size().x, counter_rect.top()),
        g,
        theme::text_faint(),
    );
}

pub(super) fn hero_card(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let compact = ui.available_width() < 580.0;
    card_pad(ui, Margin::same(20), |ui| {
        if compact {
            let (top, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 88.0), Sense::hover());
            let avatar = Rect::from_min_size(top.min, Vec2::splat(84.0));
            paint_avatar(ui, avatar, &data.title, data.photo.as_ref());
            let mut actions = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(Rect::from_min_max(
                        Pos2::new(avatar.right() + 16.0, top.top()),
                        top.max,
                    ))
                    .layout(Layout::top_down(Align::Min)),
            );
            let kind_label = if data.kind.is_channel() {
                crate::i18n::tr("EventLogFilterChannelInfo", "Channel")
            } else {
                crate::i18n::tr("EventLogFilterGroupInfo", "Group")
            };
            let pill = Rect::from_min_size(
                actions.cursor().min,
                Vec2::new(
                    actions
                        .painter()
                        .layout_no_wrap(
                            kind_label.clone(),
                            theme::medium_font(11.0),
                            theme::brand(),
                        )
                        .size()
                        .x
                        + 20.0,
                    24.0,
                ),
            );
            paint_pill(
                ui,
                pill.right(),
                pill.center().y,
                &kind_label,
                theme::brand_soft(),
                theme::brand(),
            );
            if data.can_change_info {
                actions.add_space(30.0);
                if paint_photo_button(&mut actions) {
                    out.push(GroupEditAction::OpenPhotoEditor);
                }
            }
            drop(actions);
            ui.add_space(16.0);
            identity_fields(ui, data, state);
            return;
        }

        let (row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 204.0), Sense::hover());
        let avatar = Rect::from_min_size(row.min, Vec2::splat(96.0));
        paint_avatar(ui, avatar, &data.title, data.photo.as_ref());
        if data.can_change_info {
            let mut photo_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(Rect::from_min_max(
                        Pos2::new(row.left(), avatar.bottom() + 12.0),
                        Pos2::new(row.left() + 118.0, row.bottom()),
                    ))
                    .layout(Layout::top_down(Align::Center)),
            );
            if paint_photo_button(&mut photo_ui) {
                out.push(GroupEditAction::OpenPhotoEditor);
            }
            drop(photo_ui);
        }

        let right = Rect::from_min_max(Pos2::new(row.left() + 142.0, row.top()), row.max);
        let mut fields = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(right)
                .layout(Layout::top_down(Align::Min)),
        );
        identity_fields(&mut fields, data, state);
    });
}

fn locked_auto_translate_row(ui: &mut Ui, data: &GroupEditData, out: &mut GroupEditOutcome) {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 54.0), Sense::click());
    paint_row_background(ui, rect, &resp, true);
    let cy = rect.center().y;
    let badge_center = Pos2::new(rect.left() + ROW_PX + 18.0, cy);
    paint_icon_badge(ui, badge_center, Icon::Languages, false);
    let x = badge_center.x + 30.0;
    let label = crate::i18n::tr("ChannelAutotranslation", "Auto-Translate Messages");
    let pill = format!(
        "{} {}",
        crate::i18n::tr("Boosts", "Boost"),
        data.min_auto_translate_level
    );
    let right = rect.right() - ROW_PX;
    let pill_left = paint_pill(
        ui,
        right,
        cy,
        &pill,
        theme::warning_soft(),
        theme::warning(),
    );
    icons::paint(
        ui,
        Icon::Lock,
        Rect::from_center_size(Pos2::new(pill_left - 12.0, cy), Vec2::splat(15.0)),
        theme::text_faint(),
    );
    truncate_text(
        ui,
        Pos2::new(x, cy - 10.0),
        &label,
        14.0,
        theme::text_primary(),
        (pill_left - 30.0 - x).max(40.0),
    );
    if resp.clicked() {
        out.push(GroupEditAction::Open(GroupEditPage::Boost));
    }
}

fn auto_translate_row(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    if auto_translate_locked(data) {
        locked_auto_translate_row(ui, data, out);
        return;
    }
    let mut value = state.auto_translate;
    if switch_row(
        ui,
        Icon::Languages,
        &crate::i18n::tr("ChannelAutotranslation", "Auto-Translate Messages"),
        None,
        !data.can_change_info,
        &mut value,
    ) {
        state.auto_translate = value;
        out.push(GroupEditAction::SetAutoTranslate(value));
    }
}

pub(super) fn settings_section(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    app_card(ui, |ui| {
        let mut first = true;
        let mut divider = |ui: &mut Ui| {
            if !first {
                row_divider(ui);
            }
            first = false;
        };
        if shows_type_row(data) {
            divider(ui);
            let title = if data.kind.is_channel() {
                crate::i18n::tr("ChannelType", "Channel Type")
            } else {
                crate::i18n::tr("GroupType", "Group Type")
            };
            let summary = type_summary(data);
            if nav_row(
                ui,
                if data.kind.is_channel() {
                    Icon::Megaphone
                } else {
                    Icon::Users
                },
                &title,
                None,
                Some(&summary),
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Type));
            }
        }
        if shows_discussion_row(data) {
            divider(ui);
            if nav_row(
                ui,
                Icon::MessageSquare,
                &crate::i18n::tr("Discussion", "Discussion"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::LinkedChat));
            }
        }
        if shows_linked_channel_row(data) {
            divider(ui);
            let value =
                (!data.linked_chat_title.is_empty()).then_some(data.linked_chat_title.as_str());
            if nav_row(
                ui,
                Icon::Megaphone,
                &crate::i18n::tr_owned("LinkedChannel"),
                None,
                value,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::LinkedChat));
            }
        }
        if shows_appearance(data) {
            divider(ui);
            if nav_row(
                ui,
                Icon::Palette,
                &crate::i18n::tr("ChangeChannelNameColor2", "Appearance"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Appearance));
            }
        }
        if shows_topics(data) {
            divider(ui);
            let (key, fallback) = if data.is_forum {
                ("TopicsEnabled", "Enabled")
            } else {
                ("TopicsDisabled", "Disabled")
            };
            let value = crate::i18n::tr(key, fallback);
            if nav_row(
                ui,
                Icon::List,
                &crate::i18n::tr("Topics", "Topics"),
                None,
                Some(&value),
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Topics));
            }
        }
        if shows_history_row(data) {
            divider(ui);
            let mut value = state.history_visible;
            if switch_row(
                ui,
                Icon::Eye,
                &crate::i18n::tr("ChatHistory", "Chat history for new members"),
                None,
                !data.can_change_info,
                &mut value,
            ) {
                state.history_visible = value;
            }
        }
        if shows_direct_messages(data) {
            divider(ui);
            if data.direct_messages_enabled && data.direct_messages_star_count > 0 {
                let stars = format!("★ {}", data.direct_messages_star_count);
                if nav_row(
                    ui,
                    Icon::Mail,
                    &crate::i18n::tr("MonoforumMessages", "direct messages"),
                    None,
                    Some(&stars),
                    true,
                ) {
                    out.push(GroupEditAction::Open(GroupEditPage::DirectMessages));
                }
            } else if nav_row(
                ui,
                Icon::Mail,
                &crate::i18n::tr("MonoforumMessages", "direct messages"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::DirectMessages));
            }
        }
        if shows_auto_translate(data) {
            divider(ui);
            auto_translate_row(ui, data, state, out);
        }
    });
}

fn reactions_summary(data: &GroupEditData) -> String {
    match data.reactions_mode {
        ReactionsMode::All => crate::i18n::tr("AllReactions", "全部回应"),
        ReactionsMode::Some => data.selected_reactions.len().to_string(),
        ReactionsMode::None => crate::i18n::tr("ReactionsOff", "关闭"),
    }
}

pub(super) fn management_section(
    ui: &mut Ui,
    data: &GroupEditData,
    _state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    app_card(ui, |ui| {
        let mut first = true;
        let mut divider = |ui: &mut Ui| {
            if !first {
                row_divider(ui);
            }
            first = false;
        };

        if shows_invite_links(data) {
            divider(ui);
            let value = (data.invite_links_count > 0).then(|| data.invite_links_count.to_string());
            if nav_row(
                ui,
                Icon::Link2,
                &crate::i18n::tr("InviteLinks", "Invite Links"),
                None,
                value.as_deref(),
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::InviteLinks));
            }
        }

        divider(ui);
        let reactions = reactions_summary(data);
        if nav_row(
            ui,
            Icon::Smile,
            &crate::i18n::tr("Reactions", "Reactions"),
            None,
            Some(&reactions),
            true,
        ) {
            out.push(GroupEditAction::Open(GroupEditPage::Reactions));
        }

        if shows_permissions(data) {
            divider(ui);
            if nav_row(
                ui,
                Icon::Shield,
                &crate::i18n::tr("ChannelPermissions", "Permissions"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Permissions));
            }
        }

        divider(ui);
        let admins = data.admin_count.to_string();
        if nav_row(
            ui,
            Icon::BadgeCheck,
            &crate::i18n::tr("ChannelAdministrators", "Administrators"),
            None,
            Some(&admins),
            true,
        ) {
            out.push(GroupEditAction::Open(GroupEditPage::Admins));
        }

        divider(ui);
        let members = data.member_count.to_string();
        let member_label = if data.kind.is_channel() {
            crate::i18n::tr("ChannelSubscribers", "Subscribers")
        } else {
            crate::i18n::tr("ChannelMembers", "Members")
        };
        if nav_row(ui, Icon::Users, &member_label, None, Some(&members), true) {
            out.push(GroupEditAction::Open(GroupEditPage::Members));
        }

        if shows_stats(data) {
            divider(ui);
            if nav_row(
                ui,
                Icon::BarChart2,
                &crate::i18n::tr_owned("Statistics"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Stats));
            }
        }

        if shows_blacklist(data) {
            divider(ui);
            let banned = data.banned_count.to_string();
            if nav_row(
                ui,
                Icon::Ban,
                &crate::i18n::tr("ChannelBlacklist", "Removed Users"),
                None,
                Some(&banned),
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Blacklist));
            }
        }

        if shows_boost(data) {
            divider(ui);
            let boost = format!("★ {}", data.boost_level);
            if nav_row(
                ui,
                Icon::Sparkles,
                &crate::i18n::tr_owned("Boosts"),
                None,
                Some(&boost),
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Boost));
            }
        }

        if shows_event_log(data) {
            divider(ui);
            if nav_row(
                ui,
                Icon::Clock,
                &crate::i18n::tr("EventLog", "Recent Actions"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::EventLog));
            }
        }
    });
}

pub(super) fn leave_or_delete_card(ui: &mut Ui, data: &GroupEditData, state: &mut GroupEditState) {
    let icon = if data.is_creator {
        Icon::Trash2
    } else {
        Icon::LogOut
    };
    if danger_row(ui, icon, &leave_or_delete_label(data)) {
        state.confirm = Some(if data.is_creator {
            GroupConfirm::Delete
        } else {
            GroupConfirm::Leave
        });
    }
}
