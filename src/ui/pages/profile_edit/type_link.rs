//! 群组 / 频道类型与关联讨论组页。

use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use eframe::egui::{
    self, Align, CornerRadius, CursorIcon, FontId, Layout, Margin, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

use super::motion::{self, LayoutClass};
use super::prims::{
    app_card, card_fill, fade, field_fill, nav_row, page_hint, paint_icon_badge,
    paint_row_background, plain_pad, row_divider, row_hover_on, section_end, section_title,
    switch_text_row, truncate_text,
};
use super::state::{GroupEditAction, GroupEditOutcome, GroupEditState};
use super::types::{GroupEditData, GroupEditPage, GroupUsername};

pub(super) fn type_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let channel = data.kind.is_channel();
    let locked = !data.can_change_info;
    let compact = motion::layout_class(ui) == LayoutClass::Compact;
    let touch = motion::touch_target(ui.ctx(), ui);

    let (public_title, public_about, private_title, private_about) = if channel {
        (
            crate::i18n::tr("ChannelPublic", "Public Channel"),
            crate::i18n::tr_owned("own.profile.anyone_can_find_the_channel_by_link_or_search"),
            crate::i18n::tr("ChannelPrivate", "Private Channel"),
            crate::i18n::tr_owned(
                "own.profile.only_people_with_an_invite_link_can_join_the_channel",
            ),
        )
    } else {
        (
            crate::i18n::tr_owned("MegaPublic"),
            crate::i18n::tr_owned("own.profile.anyone_can_join_the_group_by_link_or_search"),
            crate::i18n::tr_owned("MegaPrivate"),
            crate::i18n::tr_owned("own.profile.only_people_with_an_invite_link_can_join_the_group"),
        )
    };
    let height = if compact || touch { 94.0 } else { 86.0 };
    let gap = 10.0;
    let total_w = ui.available_width();
    let (outer, _) = ui.allocate_exact_size(
        Vec2::new(total_w, if compact { height * 2.0 + gap } else { height }),
        Sense::hover(),
    );
    let public_rect = Rect::from_min_size(
        outer.min,
        Vec2::new(
            if compact {
                total_w
            } else {
                (total_w - gap) * 0.5
            },
            height,
        ),
    );
    let private_rect = if compact {
        Rect::from_min_size(
            Pos2::new(outer.left(), outer.top() + height + gap),
            Vec2::new(total_w, height),
        )
    } else {
        Rect::from_min_size(
            Pos2::new(public_rect.right() + gap, outer.top()),
            Vec2::new(public_rect.width(), height),
        )
    };
    let public_clicked = visibility_option(
        ui,
        public_rect,
        Icon::Globe,
        &public_title,
        &public_about,
        state.is_public,
        !locked,
        compact || touch,
    );
    let private_clicked = visibility_option(
        ui,
        private_rect,
        Icon::Lock,
        &private_title,
        &private_about,
        !state.is_public,
        !locked,
        compact || touch,
    );
    if public_clicked {
        state.is_public = true;
    } else if private_clicked {
        state.is_public = false;
    }
    ui.add_space(18.0);

    if state.is_public {
        section_title(
            ui,
            &crate::i18n::tr("UsernamesChannelHeader", "Channel Link"),
        );
        app_card(ui, |ui| {
            plain_pad(ui, Margin::symmetric(16, 12), |ui| {
                username_field(ui, data, state, compact || touch);
                let extras: Vec<&GroupUsername> = data
                    .usernames
                    .iter()
                    .filter(|entry| entry.username != state.username.trim())
                    .collect();
                for entry in extras {
                    row_divider(ui);
                    username_row(ui, entry, out, compact, data.can_change_info);
                }
            });
        });
        page_hint(
            ui,
            &crate::i18n::tr(
                "ChannelUsernameHelp",
                "a-z, 0-9 and underscores, at least 5 characters.",
            ),
        );
        section_end(ui);
    }

    if !state.is_public {
        section_title(ui, &crate::i18n::tr("InviteLink", "Invite Link"));
        app_card(ui, |ui| {
            primary_invite_row(ui, data, out, compact);
            if data.can_invite_users {
                row_divider(ui);
                if nav_row(
                    ui,
                    Icon::Link2,
                    &crate::i18n::tr("InviteLinks", "Invite Links"),
                    Some(&crate::i18n::tr_owned(
                        "own.profile.create_invite_links_and_manage_existing_ones",
                    )),
                    None,
                    true,
                ) {
                    out.push(GroupEditAction::Open(GroupEditPage::InviteLinks));
                }
            }
        });
        section_end(ui);
    } else if data.can_invite_users {
        app_card(ui, |ui| {
            if nav_row(
                ui,
                Icon::Link2,
                &crate::i18n::tr("InviteLinks", "Invite Links"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::InviteLinks));
            }
        });
        section_end(ui);
    }

    if !channel {
        section_title(
            ui,
            &crate::i18n::tr("ChannelSettingsJoinTitle", "Who can send messages?"),
        );
        app_card(ui, |ui| {
            let mut join_to_send = data.joined_to_send_messages;
            if switch_text_row(
                ui,
                &crate::i18n::tr("ChannelSettingsJoinToSend", "Only members"),
                None,
                locked,
                &mut join_to_send,
            ) && !locked
            {
                out.push(GroupEditAction::SetJoinToSend(join_to_send));
            }
            if join_to_send || data.join_by_request {
                row_divider(ui);
                let mut join_by_request = data.join_by_request;
                if switch_text_row(
                    ui,
                    &crate::i18n::tr("ChannelSettingsJoinRequest", "Approve new members"),
                    None,
                    locked,
                    &mut join_by_request,
                ) && !locked
                {
                    out.push(GroupEditAction::SetJoinByRequest(join_by_request));
                }
            }
        });
        section_end(ui);
    }

    section_title(
        ui,
        &crate::i18n::tr("RestrictSavingContent", "Restrict saving content"),
    );
    app_card(ui, |ui| {
        let about = if channel {
            crate::i18n::tr_owned(
                "own.profile.when_on_members_can_t_forward_or_save_channel_content",
            )
        } else {
            crate::i18n::tr_owned("own.profile.when_on_members_can_t_forward_or_save_group_content")
        };
        let mut value = state.protected_content;
        if switch_text_row(
            ui,
            &crate::i18n::tr("RestrictSavingContent", "Restrict saving content"),
            Some(&about),
            locked,
            &mut value,
        ) && !locked
        {
            state.protected_content = value;
            out.push(GroupEditAction::SetProtectedContent(value));
        }
    });
}

fn visibility_option(
    ui: &Ui,
    rect: Rect,
    icon: Icon,
    title: &str,
    subtitle: &str,
    selected: bool,
    enabled: bool,
    large: bool,
) -> bool {
    let resp = ui.interact(
        rect,
        ui.scope_id().with(("visibility", title)),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = motion::hover_amount(ui.ctx(), &resp, enabled);
    let press = motion::press_amount(ui.ctx(), &resp, enabled);
    let alpha = if enabled { 1.0 } else { 0.55 };
    let mut fill = if selected {
        theme::brand_soft()
    } else {
        card_fill()
    };
    if hover > 0.005 {
        fill = row_hover_on(fill, hover);
    }
    if press > 0.05 {
        fill = theme::blend(fill, theme::brand_soft(), press * 0.6);
    }
    ui.painter()
        .rect_filled(rect, CornerRadius::same(16), fade(fill, alpha));
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(16),
        Stroke::new(
            1.25,
            fade(
                if selected {
                    theme::brand()
                } else {
                    theme::divider()
                },
                alpha,
            ),
        ),
        StrokeKind::Inside,
    );
    let badge_center = Pos2::new(rect.left() + 30.0, rect.center().y);
    paint_icon_badge(ui, badge_center, icon, selected);
    let text_x = rect.left() + 58.0;
    let text_right = rect.right() - 46.0;
    let text_w = (text_right - text_x).max(40.0);
    let title_y = rect.center().y - 19.0;
    truncate_text(
        ui,
        Pos2::new(text_x, title_y),
        title,
        15.0,
        fade(theme::text_primary(), alpha),
        text_w,
    );
    if large {
        truncate_text(
            ui,
            Pos2::new(text_x, title_y + 22.0),
            subtitle,
            12.0,
            fade(theme::text_muted(), alpha),
            text_w,
        );
    } else {
        truncate_text(
            ui,
            Pos2::new(text_x, title_y + 22.0),
            subtitle,
            11.5,
            fade(theme::text_faint(), alpha),
            text_w,
        );
    }
    let radio_center = Pos2::new(rect.right() - 24.0, rect.center().y);
    let progress = motion::toggle_amount(ui.ctx(), resp.id.with("radio"), selected);
    ui.painter().circle_stroke(
        radio_center,
        10.0,
        Stroke::new(
            1.8,
            fade(
                theme::blend(theme::text_faint(), theme::brand(), progress),
                alpha,
            ),
        ),
    );
    if progress > 0.01 {
        ui.painter()
            .circle_filled(radio_center, 5.0 * progress, fade(theme::brand(), alpha));
    }
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    enabled && resp.clicked()
}

fn username_field(ui: &mut Ui, data: &GroupEditData, state: &mut GroupEditState, large: bool) {
    let height = if large { 50.0 } else { 46.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(12), field_fill());
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let prefix = "t.me/";
    let prefix_galley = ui.painter().layout_no_wrap(
        prefix.to_string(),
        FontId::proportional(14.0),
        theme::text_muted(),
    );
    let prefix_w = prefix_galley.size().x;
    ui.painter().galley(
        Pos2::new(
            rect.left() + 14.0,
            rect.center().y - prefix_galley.size().y * 0.5,
        ),
        prefix_galley,
        theme::text_muted(),
    );
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 14.0 + prefix_w + 3.0, rect.top() + 3.0),
        Pos2::new(rect.right() - 12.0, rect.bottom() - 3.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let editable = data.can_change_info;
    let mut edit = egui::TextEdit::singleline(&mut state.username)
        .frame(egui::Frame::NONE)
        .margin(Margin::same(0))
        .hint_text("username")
        .font(FontId::proportional(14.5))
        .desired_width(inner.width());
    if !editable {
        edit = edit.interactive(false);
    }
    let resp = child.add(edit);
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(12),
            Stroke::new(1.5, theme::brand()),
            StrokeKind::Inside,
        );
    }
    if state.username.chars().count() > 32 {
        state.username = state.username.chars().take(32).collect();
    }
}

fn username_row(
    ui: &mut Ui,
    entry: &GroupUsername,
    out: &mut GroupEditOutcome,
    compact: bool,
    enabled: bool,
) {
    let height = if compact { 56.0 } else { 52.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let alpha = if entry.active { 1.0 } else { 0.48 };
    icons::paint(
        ui,
        Icon::Link2,
        Rect::from_center_size(
            Pos2::new(rect.left() + 18.0, rect.center().y),
            Vec2::splat(18.0),
        ),
        fade(theme::text_muted(), alpha),
    );
    let text = format!("t.me/{}", entry.username);
    let copy_w = if entry.active { 44.0 } else { 0.0 };
    let toggle_w = if entry.editable { 0.0 } else { 48.0 };
    let lock_w = if entry.editable && !entry.active {
        36.0
    } else {
        0.0
    };
    let action_w = copy_w
        + toggle_w
        + lock_w
        + if copy_w > 0.0 && toggle_w > 0.0 {
            4.0
        } else {
            0.0
        };
    truncate_text(
        ui,
        Pos2::new(rect.left() + 40.0, rect.center().y - 9.0),
        &text,
        14.0,
        fade(theme::text_primary(), alpha),
        (rect.width() - 56.0 - action_w).max(40.0),
    );
    let mut action_right = rect.right() - 4.0;
    if !entry.editable {
        let toggle_rect = Rect::from_center_size(
            Pos2::new(action_right - 24.0, rect.center().y),
            Vec2::splat(48.0),
        );
        let toggle_resp = ui.interact(
            toggle_rect,
            ui.scope_id()
                .with(("username_active", entry.username.as_str())),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let progress = motion::toggle_amount(ui.ctx(), toggle_resp.id.with("state"), entry.active);
        paint_switch_progress(
            ui,
            Rect::from_center_size(toggle_rect.center(), Vec2::new(38.0, 22.0)),
            progress,
            if enabled { 1.0 } else { 0.45 },
        );
        if enabled && toggle_resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if enabled && toggle_resp.clicked() {
            out.push(GroupEditAction::SetUsernameActive {
                username: entry.username.clone(),
                active: !entry.active,
            });
        }
        action_right = toggle_rect.left() - 4.0;
    }
    if entry.active {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_center_size(
                    Pos2::new(action_right - 22.0, rect.center().y),
                    Vec2::splat(44.0),
                ))
                .layout(Layout::left_to_right(Align::Center)),
        );
        if copy_action_button(&mut child, true) {
            out.push(GroupEditAction::Copy(format!(
                "https://t.me/{}",
                entry.username
            )));
        }
    } else if entry.editable {
        icons::paint(
            ui,
            Icon::Lock,
            Rect::from_center_size(
                Pos2::new(action_right - 18.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            fade(theme::text_faint(), alpha),
        );
    }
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

fn primary_invite_row(
    ui: &mut Ui,
    data: &GroupEditData,
    out: &mut GroupEditOutcome,
    compact: bool,
) {
    let height = if compact { 68.0 } else { 64.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let has_link = !data.invite_link.is_empty();
    let row_action = (!has_link && data.can_invite_users).then(|| {
        ui.interact(
            rect,
            ui.scope_id().with("create_invite_link_row"),
            Sense::click(),
        )
    });
    if let Some(resp) = row_action.as_ref() {
        paint_row_background(ui, rect, resp, true);
    }
    paint_icon_badge(
        ui,
        Pos2::new(rect.left() + 34.0, rect.center().y),
        Icon::Link2,
        true,
    );
    let button_w = if has_link {
        copy_button_width(ui, compact)
    } else {
        0.0
    };
    let text_x = rect.left() + 64.0;
    let text_w = (rect.right() - text_x - 12.0 - button_w - 8.0).max(40.0);
    let text = if has_link {
        data.invite_link.clone()
    } else {
        crate::i18n::tr("CreateNewLink", "Create a New Link")
    };
    truncate_text(
        ui,
        Pos2::new(text_x, rect.center().y - 9.0),
        &text,
        if compact { 13.5 } else { 14.0 },
        if has_link {
            theme::text_primary()
        } else if data.can_invite_users {
            theme::brand()
        } else {
            theme::text_faint()
        },
        text_w,
    );
    if has_link {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_center_size(
                    Pos2::new(rect.right() - 16.0 - button_w * 0.5, rect.center().y),
                    Vec2::new(button_w, 44.0),
                ))
                .layout(Layout::left_to_right(Align::Center)),
        );
        if copy_action_button(&mut child, compact) {
            out.push(GroupEditAction::Copy(data.invite_link.clone()));
        }
    } else if row_action.as_ref().is_some_and(|resp| resp.clicked()) {
        out.push(GroupEditAction::Open(GroupEditPage::InviteLinks));
    }
}

fn copy_action_button(ui: &mut Ui, icon_only: bool) -> bool {
    let width = copy_button_width(ui, icon_only);
    let size = Vec2::new(width, if icon_only { 44.0 } else { 40.0 });
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hover = motion::hover_amount(ui.ctx(), &resp, true);
    let press = motion::press_amount(ui.ctx(), &resp, true);
    let fill = if press > 0.05 {
        theme::brand_hover()
    } else {
        row_hover_on(theme::brand_soft(), hover)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(12), fill);
    if icon_only {
        icons::paint(
            ui,
            Icon::Copy,
            Rect::from_center_size(rect.center(), Vec2::splat(19.0)),
            theme::brand(),
        );
    } else {
        let label = crate::i18n::tr("Copy", "Copy");
        let galley = ui
            .painter()
            .layout_no_wrap(label, theme::medium_font(13.5), theme::brand());
        let content_w = 17.0 + 7.0 + galley.size().x;
        let start_x = rect.center().x - content_w * 0.5;
        icons::paint(
            ui,
            Icon::Copy,
            Rect::from_center_size(Pos2::new(start_x + 8.5, rect.center().y), Vec2::splat(17.0)),
            theme::brand(),
        );
        ui.painter().galley(
            Pos2::new(start_x + 24.0, rect.center().y - galley.size().y * 0.5),
            galley,
            theme::brand(),
        );
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        if icon_only {
            let _ = resp
                .clone()
                .on_hover_text(crate::i18n::tr("CopyLink", "Copy Link"));
        }
    }
    resp.clicked()
}

fn copy_button_width(ui: &Ui, icon_only: bool) -> f32 {
    if icon_only {
        return 44.0;
    }
    let label = crate::i18n::tr("Copy", "Copy");
    let label_w = ui
        .painter()
        .layout_no_wrap(label, theme::medium_font(13.5), theme::text_primary())
        .size()
        .x;
    (label_w + 58.0).clamp(96.0, 152.0)
}

pub(super) fn linked_chat_page(
    ui: &mut Ui,
    data: &GroupEditData,
    _state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let compact = motion::layout_class(ui) == LayoutClass::Compact;
    let touch = motion::touch_target(ui.ctx(), ui);
    let large = compact || touch;
    let can_manage = data.is_creator;

    if data.linked_chat_id == 0 {
        page_hint(
            ui,
            &crate::i18n::tr(
                "DiscussionChannelHelp2",
                "Everything you post in the channel will be forwarded to this group.",
            ),
        );
        ui.add_space(12.0);
        app_card(ui, |ui| {
            let clicked = create_discussion_row(ui, large);
            if clicked && can_manage {
                out.push(GroupEditAction::CreateDiscussion);
            }
        });
        section_end(ui);
        if !data.linked_candidates.is_empty() {
            section_title(ui, &crate::i18n::tr("ChooseGroup", "Choose a Group"));
            app_card(ui, |ui| {
                for (index, candidate) in data.linked_candidates.iter().enumerate() {
                    if index > 0 {
                        row_divider(ui);
                    }
                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), if large { 72.0 } else { 66.0 }),
                        if can_manage {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    );
                    paint_row_background(ui, rect, &resp, true);
                    let avatar = Rect::from_center_size(
                        Pos2::new(rect.left() + 14.0 + 22.0, rect.center().y),
                        Vec2::splat(44.0),
                    );
                    avatars::paint(
                        ui,
                        avatar,
                        &candidate.title,
                        candidate.accent,
                        candidate.photo.as_ref(),
                        100,
                        false,
                        crate::tdlib::queue::Priority::Low,
                    );
                    truncate_text(
                        ui,
                        Pos2::new(avatar.right() + 12.0, rect.center().y - 9.0),
                        &candidate.title,
                        14.0,
                        theme::text_primary(),
                        (rect.right() - avatar.right() - 48.0).max(40.0),
                    );
                    if can_manage {
                        icons::paint(
                            ui,
                            Icon::ChevronRight,
                            Rect::from_center_size(
                                Pos2::new(rect.right() - 24.0, rect.center().y),
                                Vec2::splat(18.0),
                            ),
                            theme::text_faint(),
                        );
                    }
                    if can_manage && resp.clicked() {
                        out.push(GroupEditAction::LinkChat(candidate.id));
                    }
                }
            });
        }
    } else {
        let title = if data.linked_chat_title.is_empty() {
            format!("#{}", data.linked_chat_id)
        } else {
            data.linked_chat_title.clone()
        };
        let unlink_label = if data.kind.is_channel() {
            crate::i18n::tr("DiscussionUnlinkGroup", "Unlink Group")
        } else {
            crate::i18n::tr("DiscussionUnlinkChannel", "Unlink Channel")
        };
        let subtitle = if data.kind.is_channel() {
            crate::i18n::tr("Discussion", "Discussion")
        } else {
            crate::i18n::tr("LinkedChannel", "Linked Channel")
        };
        app_card(ui, |ui| {
            plain_pad(ui, Margin::symmetric(16, 14), |ui| {
                let row_h = if large { 58.0 } else { 54.0 };
                let (row, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::hover());
                let avatar = Rect::from_center_size(
                    Pos2::new(row.left() + 24.0, row.center().y),
                    Vec2::splat(48.0),
                );
                avatars::paint(
                    ui,
                    avatar,
                    &title,
                    crate::theme::avatar_color_index(&title) as u8,
                    data.linked_chat_photo.as_ref(),
                    100,
                    false,
                    crate::tdlib::queue::Priority::Low,
                );
                let x = avatar.right() + 12.0;
                let text_right = if large {
                    row.right()
                } else {
                    row.right() - 172.0
                };
                truncate_text(
                    ui,
                    Pos2::new(x, row.center().y - 18.0),
                    &title,
                    15.0,
                    theme::text_primary(),
                    (text_right - x).max(40.0),
                );
                truncate_text(
                    ui,
                    Pos2::new(x, row.center().y + 4.0),
                    &subtitle,
                    12.0,
                    theme::text_faint(),
                    (text_right - x).max(40.0),
                );
                if large && can_manage {
                    ui.add_space(8.0);
                    if danger_button(ui, &unlink_label, Icon::Ban, true) {
                        out.push(GroupEditAction::UnlinkChat);
                    }
                } else if !large && can_manage {
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(Rect::from_center_size(
                                Pos2::new(row.right() - 64.0, row.center().y),
                                Vec2::new(128.0, 44.0),
                            ))
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    if danger_button(&mut child, &unlink_label, Icon::Ban, false) {
                        out.push(GroupEditAction::UnlinkChat);
                    }
                }
            });
        });
        section_end(ui);
    }

    if data.kind.is_channel() && data.linked_chat_id != 0 {
        section_title(
            ui,
            &crate::i18n::tr("ChannelSettingsJoinTitle", "Who can send messages?"),
        );
        let locked = !data.can_change_info;
        app_card(ui, |ui| {
            let mut join_to_send = data.joined_to_send_messages;
            if switch_text_row(
                ui,
                &crate::i18n::tr("ChannelSettingsJoinToSend", "Only members"),
                None,
                locked,
                &mut join_to_send,
            ) && !locked
            {
                out.push(GroupEditAction::SetJoinToSend(join_to_send));
            }
            if join_to_send || data.join_by_request {
                row_divider(ui);
                let mut join_by_request = data.join_by_request;
                if switch_text_row(
                    ui,
                    &crate::i18n::tr("ChannelSettingsJoinRequest", "Approve new members"),
                    None,
                    locked,
                    &mut join_by_request,
                ) && !locked
                {
                    out.push(GroupEditAction::SetJoinByRequest(join_by_request));
                }
            }
        });
    }
}

fn create_discussion_row(ui: &mut Ui, large: bool) -> bool {
    let height = if large { 68.0 } else { 62.0 };
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    paint_row_background(ui, rect, &resp, true);
    paint_icon_badge(
        ui,
        Pos2::new(rect.left() + 14.0 + 18.0, rect.center().y),
        Icon::Plus,
        true,
    );
    truncate_text(
        ui,
        Pos2::new(rect.left() + 14.0 + 36.0 + 12.0, rect.center().y - 9.0),
        &crate::i18n::tr("DiscussionCreateGroup", "Create a New Group"),
        14.5,
        theme::brand(),
        (rect.right() - rect.left() - 16.0 - 48.0 - 38.0).max(40.0),
    );
    icons::paint(
        ui,
        Icon::ChevronRight,
        Rect::from_center_size(
            Pos2::new(rect.right() - 22.0, rect.center().y),
            Vec2::splat(18.0),
        ),
        theme::text_faint(),
    );
    resp.clicked()
}

fn danger_button(ui: &mut Ui, label: &str, icon: Icon, full_width: bool) -> bool {
    let height = if full_width { 44.0 } else { 40.0 };
    let label = crate::i18n::tr_owned(label);
    let galley =
        ui.painter()
            .layout_no_wrap(label.clone(), theme::medium_font(13.5), theme::error());
    let width = if full_width {
        ui.available_width()
    } else {
        (galley.size().x + 58.0).clamp(112.0, 168.0)
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let hover = motion::hover_amount(ui.ctx(), &resp, true);
    let press = motion::press_amount(ui.ctx(), &resp, true);
    let error = theme::error();
    let fill = theme::blend(theme::card_bg(), error, 0.08 + hover * 0.05 + press * 0.04);
    ui.painter().rect_filled(rect, CornerRadius::same(12), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0, fade(error, 0.3)),
        StrokeKind::Inside,
    );
    let content_w = 17.0 + 7.0 + galley.size().x;
    let start_x = rect.center().x - content_w * 0.5;
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(Pos2::new(start_x + 8.5, rect.center().y), Vec2::splat(17.0)),
        error,
    );
    ui.painter().galley(
        Pos2::new(start_x + 24.0, rect.center().y - galley.size().y * 0.5),
        galley,
        error,
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}
