//! 编辑页壳层、路由、保存动作与页面可见性判定。

use std::time::Duration;

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Layout, Pos2, Rect, Sense, Ui, Vec2,
};

use super::appearance::{appearance_page, direct_messages_page, topics_page};
use super::dialogs::confirm_dialog;
use super::event_log::event_log_page;
use super::invite_boost::{boost_page, invite_links_page};
use super::members::{admin_rights_page, member_page, restricted_member_page};
use super::motion::{self, LayoutClass};
use super::overview::{hero_card, leave_or_delete_card, management_section, settings_section};
use super::permissions::permissions_page;
use super::prims::{
    error_row, icon_action_button, loading_skeleton, primary_button, section_title, CONTENT_MAX,
    HEADER_H,
};
use super::state::{GroupConfirm, GroupEditAction, GroupEditOutcome, GroupEditState};
use super::stats::{reactions_page, stats_page};
use super::type_link::{linked_chat_page, type_page};
use super::types::{GroupEditData, GroupEditPage, InviteLinkDraft, TopicsLayout};

fn page_anim_id() -> egui::Id {
    egui::Id::unique("profile_edit_page_transition")
}

fn ensure_page_transition(ui: &Ui, state: &mut GroupEditState) {
    let now = ui.input(|input| input.time);
    let rendered = ui.ctx().data(|data| data.get_temp::<usize>(page_anim_id()));
    if rendered != Some(state.page as usize) || state.page_entered_at <= 0.0 {
        state.page_entered_at = now;
        ui.ctx()
            .data_mut(|data| data.insert_temp(page_anim_id(), state.page as usize));
    }
}

fn page_enter(ui: &Ui, state: &GroupEditState) -> f32 {
    if state.page_entered_at <= 0.0 {
        return 1.0;
    }
    let now = ui.input(|input| input.time);
    let elapsed = (now - state.page_entered_at).max(0.0);
    let seconds = motion::duration(ui.ctx(), 0.18);
    if seconds <= 0.0 || elapsed >= f64::from(seconds) {
        return 1.0;
    }
    ui.ctx().request_repaint_after(Duration::from_secs_f64(
        (f64::from(seconds) - elapsed).max(0.0),
    ));
    motion::ease_out_cubic((elapsed / f64::from(seconds)) as f32)
}

/// 渲染编辑页并返回本帧动作。
pub fn group_edit_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
) -> GroupEditOutcome {
    state.sync(data);
    state.touch_mode = motion::touch_target(ui.ctx(), ui);
    ensure_page_transition(ui, state);
    let mut out = GroupEditOutcome::default();
    match state.page {
        GroupEditPage::Root => root_page(ui, data, state, &mut out),
        page => sub_page(ui, data, state, page, &mut out),
    }
    super::menu::group_edit_menu(ui, state, &mut out);
    super::menu::consume_page_local_actions(data, state, &mut out);
    super::picker::member_picker_dialog(ui, data, state, &mut out);
    out
}

fn header_metrics(ui: &Ui) -> (f32, f32, f32) {
    let width = ui.available_width();
    let compact = motion::layout_class(ui) == LayoutClass::Compact;
    let edge_pad = if compact { 12.0 } else { 20.0 };
    let content_w = (width - edge_pad * 2.0).max(1.0).min(CONTENT_MAX);
    let left = (width - content_w).max(0.0) * 0.5;
    (left, content_w, if compact { 142.0 } else { 320.0 })
}

/// 页头头像：会话名 / 头像 / 渐变色。
pub(super) struct HeaderAvatar<'a> {
    pub title: &'a str,
    pub photo: Option<&'a crate::store::models::AvatarPhoto>,
    pub accent: u8,
}

pub(super) fn page_header(ui: &mut Ui, title: &str, add_right: impl FnOnce(&mut Ui)) -> bool {
    page_header_ex(ui, title, None, None, add_right)
}

/// 二级页页头：可带副标题与会话头像（近期操作页显示会话名 + 历史筛选状态）。
pub(super) fn page_header_ex(
    ui: &mut Ui,
    title: &str,
    subtitle: Option<&str>,
    avatar: Option<HeaderAvatar<'_>>,
    add_right: impl FnOnce(&mut Ui),
) -> bool {
    let width = ui.available_width();
    let top_safe = crate::ui::top_safe_inset(ui.ctx());
    let (header, _) = ui.allocate_exact_size(Vec2::new(width, HEADER_H + top_safe), Sense::hover());
    ui.painter()
        .rect_filled(header, 0.0, super::prims::card_fill());
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(header.left(), header.bottom() - 1.0),
            Vec2::new(width, 1.0),
        ),
        0.0,
        fade_divider(),
    );

    let (content_offset, content_w, action_max) = header_metrics(ui);
    let content_left = header.left() + content_offset;
    let content_right = content_left + content_w;
    let cy = header.top() + top_safe + (HEADER_H - 1.0) * 0.5;
    let back_rect = Rect::from_center_size(Pos2::new(content_left + 22.0, cy), Vec2::splat(44.0));
    let back = ui.interact(
        back_rect,
        ui.scope_id().with("group_edit_header_back"),
        Sense::click(),
    );
    let hover = motion::hover_amount(ui.ctx(), &back, true);
    let press = motion::press_amount(ui.ctx(), &back, true);
    let feedback = hover.max(press);
    if feedback > 0.005 {
        ui.painter().rect_filled(
            back_rect.shrink(2.0),
            CornerRadius::same(14),
            super::prims::fade(
                if press > 0.1 {
                    theme::selected_bg()
                } else {
                    super::prims::row_hover()
                },
                feedback,
            ),
        );
    }
    if back.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    icons::paint(
        ui,
        Icon::ChevronLeft,
        Rect::from_center_size(back_rect.center(), Vec2::splat(21.0)),
        theme::text_primary(),
    );

    let mut title_x = back_rect.right() + 8.0;
    if let Some(avatar) = avatar {
        let avatar_rect = Rect::from_min_size(
            Pos2::new(back_rect.right() + 6.0, cy - 18.0),
            Vec2::splat(36.0),
        );
        crate::ui::components::avatars::paint_account(
            ui,
            avatar_rect,
            avatar.title,
            avatar.accent,
            avatar.photo,
            false,
            100,
            false,
            crate::tdlib::queue::Priority::Normal,
        );
        title_x = avatar_rect.right() + 10.0;
    }

    let actions_right = content_right - 12.0;
    let title_min_x = title_x;
    let actions_left = (actions_right - action_max).max(title_min_x + 44.0);
    let mut actions = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                Pos2::new(actions_left, cy - 22.0),
                Pos2::new(actions_right, cy + 22.0),
            ))
            .layout(Layout::right_to_left(Align::Center))
            .id_salt("group_edit_header_actions"),
    );
    actions.spacing_mut().item_spacing.x = 8.0;
    add_right(&mut actions);
    let measured_left = actions.min_rect().left().min(actions_right);
    drop(actions);

    let title_max = (measured_left - 10.0 - title_x).max(32.0);
    if let Some(subtitle) = subtitle {
        super::prims::truncate_font(
            ui,
            Pos2::new(title_x, cy - 22.0),
            title,
            theme::medium_font(19.0),
            theme::text_primary(),
            title_max,
        );
        super::prims::truncate_font(
            ui,
            Pos2::new(title_x, cy + 3.0),
            subtitle,
            egui::FontId::proportional(12.0),
            theme::text_muted(),
            title_max,
        );
    } else {
        super::prims::truncate_font(
            ui,
            Pos2::new(title_x, cy - 13.0),
            title,
            theme::medium_font(19.0),
            theme::text_primary(),
            title_max,
        );
    }
    back.clicked()
}

fn fade_divider() -> Color32 {
    super::prims::fade(theme::divider(), 0.82)
}

pub(super) fn page_body(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    enter: f32,
    add: impl FnOnce(&mut Ui),
) {
    crate::ui::components::touch_scroll::prepare(ui, id_salt);
    crate::ui::components::touch_scroll::vertical(id_salt)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let compact = motion::layout_class(ui) == LayoutClass::Compact;
            let horizontal_pad = if compact { 16.0 } else { 24.0 };
            let available = ui.available_width();
            let content_w = (available - horizontal_pad * 2.0).max(1.0).min(CONTENT_MAX);
            let offset = ((available - content_w) * 0.5).max(0.0);
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.horizontal_top(|ui| {
                ui.add_space(offset);
                ui.vertical(|ui| {
                    ui.set_width(content_w);
                    ui.set_max_width(content_w);
                    ui.add_space(18.0 + (1.0 - enter) * 7.0);
                    ui.set_opacity(0.24 + 0.76 * enter);
                    add(ui);
                    ui.set_opacity(1.0);
                    ui.add_space(crate::ui::bottom_scroll_pad(ui) + 28.0);
                });
            });
        });
}

pub(super) fn page_primary_button(ui: &mut Ui, label: &str) -> bool {
    primary_button(ui, label, true)
}

pub(super) fn page_primary_button_enabled(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    primary_button(ui, label, enabled)
}

pub(super) fn header_filled_button(ui: &mut Ui, label: &str) -> bool {
    let label = crate::i18n::tr_owned(label);
    let g = ui
        .painter()
        .layout_no_wrap(label, theme::medium_font(14.0), theme::on_brand());
    let size = Vec2::new((g.size().x + 28.0).max(72.0), 44.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hover = motion::hover_amount(ui.ctx(), &resp, true);
    let press = motion::press_amount(ui.ctx(), &resp, true);
    let fill = if press > 0.02 {
        theme::brand_hover()
    } else {
        theme::blend(theme::brand(), theme::brand_hover(), hover)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(12), fill);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::on_brand(),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

pub(super) fn header_pill(ui: &mut Ui, label: &str) {
    let g = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned(label),
        theme::medium_font(11.0),
        theme::brand(),
    );
    let (rect, _) = ui.allocate_exact_size(Vec2::new(g.size().x + 20.0, 24.0), Sense::hover());
    ui.painter().rect_filled(rect, 12.0, theme::brand_soft());
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::brand(),
    );
}

pub(super) fn header_icon_button(ui: &mut Ui, icon: Icon) -> bool {
    icon_action_button(
        ui,
        icon,
        &crate::i18n::tr_owned("own.common.refresh"),
        false,
        true,
    )
}

fn root_dirty(data: &GroupEditData, state: &GroupEditState) -> bool {
    state.title_dirty(data)
        || state.about_dirty(data)
        || (shows_history_row(data) && state.history_visible != data.is_all_history_available)
}

fn same_reaction_set(left: &[String], right: &[String]) -> bool {
    left.len() == right.len() && left.iter().all(|item| right.contains(item))
}

pub(super) fn page_dirty(
    data: &GroupEditData,
    state: &GroupEditState,
    page: GroupEditPage,
) -> bool {
    match page {
        GroupEditPage::Root => root_dirty(data, state),
        GroupEditPage::Type => {
            state.is_public != data.has_username
                || state.username.trim() != data.username.trim()
                || state.protected_content != data.has_protected_content
        }
        GroupEditPage::Permissions => state.permissions.ne(&data.permissions),
        GroupEditPage::Topics => {
            let original = TopicsLayout::from_flags(
                data.is_forum,
                data.has_forum_sidebar,
                data.has_forum_tabs,
            );
            state.topics_enabled != data.is_forum
                || (state.topics_enabled
                    && TopicsLayout::from_index(state.topics_layout) != original)
        }
        GroupEditPage::DirectMessages => {
            state.dm_enabled != data.direct_messages_enabled
                || state.dm_stars != data.direct_messages_star_count
        }
        GroupEditPage::Reactions => {
            state.reactions_mode != data.reactions_mode
                || !same_reaction_set(&state.selected_reactions, &data.selected_reactions)
        }
        GroupEditPage::Appearance => {
            state.name_color != data.accent_color_id
                || state.profile_color != data.profile_accent_color_id
        }
        GroupEditPage::AdminRights => {
            let Some(draft) = state.admin_edit.as_ref() else {
                return false;
            };
            draft.rights != draft.original_rights
                || draft.custom_title.trim() != draft.original_title.trim()
        }
        GroupEditPage::RestrictedMember => {
            let Some(draft) = state.restricted_edit.as_ref() else {
                return false;
            };
            draft.permissions.ne(&draft.original_permissions)
                || draft.until_date != draft.original_until_date
                || !draft.is_member
        }
        _ => false,
    }
}

pub(super) fn root_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let dirty = root_dirty(data, state);
    let mut save = false;
    let back = page_header(ui, &data.kind.edit_title(), |right| {
        if data.can_change_info {
            save = page_primary_button_enabled(right, &crate::i18n::tr("Save", "Save"), dirty);
        }
    });
    if back {
        if root_dirty(data, state) {
            state.confirm = Some(GroupConfirm::DiscardChanges);
        } else {
            out.push(GroupEditAction::Back);
            return;
        }
    }
    if save {
        if state.title_valid() {
            state.title_error = false;
            if state.title_dirty(data) {
                out.push(GroupEditAction::SaveTitle(state.title.trim().to_owned()));
            }
            if state.about_dirty(data) {
                out.push(GroupEditAction::SaveDescription(
                    state.about.trim().to_owned(),
                ));
            }
            if shows_history_row(data) && state.history_visible != data.is_all_history_available {
                out.push(GroupEditAction::SaveHistoryVisible(state.history_visible));
            }
        } else {
            state.title_error = true;
            crate::ui::components::toast::warning(crate::i18n::tr_owned(
                "own.common.name_cannot_be_empty",
            ));
        }
    }

    let enter = page_enter(ui, state);
    page_body(ui, ("group_edit_root", data.chat_id), enter, |ui| {
        let wide = motion::layout_class(ui) == LayoutClass::Wide && ui.available_width() >= 940.0;
        if wide {
            let total = ui.available_width();
            let left_w = 356.0;
            let gap = 20.0;
            let right_w = (total - left_w - gap).max(320.0);
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.horizontal_top(|ui| {
                ui.set_width(total);
                ui.vertical(|ui| {
                    ui.set_width(left_w);
                    ui.set_max_width(left_w);
                    hero_card(ui, data, state, out);
                    ui.add_space(18.0);
                    leave_or_delete_card(ui, data, state);
                });
                ui.add_space(gap);
                ui.vertical(|ui| {
                    ui.set_width(right_w);
                    ui.set_max_width(right_w);
                    if shows_settings_section(data) {
                        section_title(ui, &crate::i18n::tr_owned("ChatSettings"));
                        settings_section(ui, data, state, out);
                        ui.add_space(22.0);
                    }
                    section_title(ui, &crate::i18n::tr_owned("own.common.management"));
                    management_section(ui, data, state, out);
                });
            });
        } else {
            hero_card(ui, data, state, out);
            ui.add_space(22.0);
            if shows_settings_section(data) {
                section_title(ui, &crate::i18n::tr_owned("ChatSettings"));
                settings_section(ui, data, state, out);
                ui.add_space(22.0);
            }
            section_title(ui, &crate::i18n::tr_owned("own.common.management"));
            management_section(ui, data, state, out);
            ui.add_space(24.0);
            leave_or_delete_card(ui, data, state);
        }
        if data.loading {
            ui.add_space(24.0);
            loading_skeleton(ui, 4, false);
        } else if let Some(error) = &data.load_error {
            ui.add_space(24.0);
            error_row(ui, error);
        }
    });
    confirm_dialog(ui, data, state, out);
}

pub(super) fn sub_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    page: GroupEditPage,
    out: &mut GroupEditOutcome,
) {
    let mut save = false;
    let mut create_invite = false;
    let mut refresh_stats = false;
    let header_title = page.title(data.kind);
    let event_all = page == GroupEditPage::EventLog
        && super::event_log::filters_all_for_summary(
            &state.event_filters_applied,
            data.kind.is_channel(),
        )
        && state.event_filter_users_applied.is_empty();
    let event_subtitle = (page == GroupEditPage::EventLog).then(|| {
        if event_all {
            crate::i18n::tr("EventLogAllEvents", "All actions")
        } else {
            crate::i18n::tr("EventLogSelectedEvents", "selected actions")
        }
    });
    let compact = motion::layout_class(ui) == LayoutClass::Compact;
    let can_edit_info = data.can_change_info || data.is_creator;
    let header_save = page.has_save()
        && can_edit_info
        && !matches!(
            page,
            GroupEditPage::AdminRights | GroupEditPage::RestrictedMember
        );
    let back = match page {
        GroupEditPage::InviteLinks => page_header(ui, &header_title, |right| {
            if data.can_invite_users || data.is_creator {
                create_invite = header_filled_button(right, &crate::i18n::tr_owned("Create"));
            }
        }),
        GroupEditPage::Appearance => page_header(ui, &header_title, |right| {
            save = page_primary_button(right, &crate::i18n::tr("Save", "Save"));
            if !compact {
                let label = format!(
                    "{} {}",
                    crate::i18n::tr_owned("BoostsLevel2"),
                    data.boost_level
                );
                header_pill(right, &label);
            }
        }),
        GroupEditPage::Stats => page_header(ui, &header_title, |right| {
            refresh_stats = header_icon_button(right, Icon::RefreshCw);
        }),
        GroupEditPage::EventLog => {
            let title = if data.title.trim().is_empty() {
                crate::i18n::tr("EventLog", "EventLog")
            } else {
                data.title.clone()
            };
            page_header_ex(
                ui,
                &title,
                event_subtitle.as_deref(),
                Some(HeaderAvatar {
                    title: &data.title,
                    photo: data.photo.as_ref(),
                    accent: theme::avatar_color_index(&data.title) as u8,
                }),
                |_| {},
            )
        }
        _ if header_save => page_header(ui, &header_title, |right| {
            save = page_primary_button(right, &crate::i18n::tr("Save", "Save"));
        }),
        _ => page_header(ui, &header_title, |_| {}),
    };
    if back {
        let parent = if matches!(
            page,
            GroupEditPage::AdminRights | GroupEditPage::RestrictedMember
        ) {
            page.parent_page()
        } else {
            GroupEditPage::Root
        };
        if page_dirty(data, state, page) {
            state.confirm = Some(GroupConfirm::DiscardChanges);
        } else {
            state.page = parent;
            super::menu::close();
            if matches!(parent, GroupEditPage::Root) {
                out.push(GroupEditAction::BackToRoot);
            } else {
                out.push(GroupEditAction::Open(parent));
            }
            return;
        }
    }
    if save {
        save_current_page(state, page, out);
    }
    if create_invite {
        state.invite_edit = Some(InviteLinkDraft::default());
    }
    if refresh_stats {
        out.push(GroupEditAction::Retry);
    }
    let enter = page_enter(ui, state);
    if page == GroupEditPage::EventLog {
        event_log_page(ui, data, state, out);
    } else {
        page_body(
            ui,
            ("group_edit_sub", page as usize, data.chat_id),
            enter,
            |ui| match page {
                GroupEditPage::Type => type_page(ui, data, state, out),
                GroupEditPage::LinkedChat => linked_chat_page(ui, data, state, out),
                GroupEditPage::Permissions => permissions_page(ui, data, state, out),
                GroupEditPage::Admins => member_page(ui, data, &data.admins, page, state, out),
                GroupEditPage::Members => member_page(ui, data, &data.members, page, state, out),
                GroupEditPage::AdminRights => admin_rights_page(ui, data, state, out),
                GroupEditPage::RestrictedMember => restricted_member_page(ui, data, state, out),
                GroupEditPage::Blacklist => member_page(ui, data, &data.banned, page, state, out),
                GroupEditPage::EventLog => {}
                GroupEditPage::Appearance => appearance_page(ui, data, state, out),
                GroupEditPage::DirectMessages => direct_messages_page(ui, data, state, out),
                GroupEditPage::Topics => topics_page(ui, data, state, out),
                GroupEditPage::InviteLinks => invite_links_page(ui, data, state, out),
                GroupEditPage::Boost => boost_page(ui, data, out),
                GroupEditPage::Stats => stats_page(ui, data, state, out),
                GroupEditPage::Reactions => reactions_page(ui, data, state, out),
                GroupEditPage::Root => {}
            },
        );
    }
    if matches!(state.confirm, Some(GroupConfirm::DiscardChanges)) {
        let before = out.actions.len();
        confirm_dialog(ui, data, state, out);
        if matches!(
            page,
            GroupEditPage::AdminRights | GroupEditPage::RestrictedMember
        ) {
            for action in out.actions.iter_mut().skip(before) {
                if matches!(action, GroupEditAction::BackToRoot) {
                    *action = GroupEditAction::Open(page.parent_page());
                    state.page = page.parent_page();
                }
            }
        }
    }
}

pub(super) fn save_current_page(
    state: &GroupEditState,
    page: GroupEditPage,
    out: &mut GroupEditOutcome,
) {
    match page {
        GroupEditPage::Type => out.push(GroupEditAction::SaveType {
            public: state.is_public,
            username: state.username.trim().to_owned(),
        }),
        GroupEditPage::Permissions => out.push(GroupEditAction::SavePermissions(Box::new(
            state.permissions.clone(),
        ))),
        GroupEditPage::Topics => out.push(GroupEditAction::SaveTopics {
            enabled: state.topics_enabled,
            layout: TopicsLayout::from_index(state.topics_layout),
        }),
        GroupEditPage::DirectMessages => out.push(GroupEditAction::SaveDirectMessages {
            enabled: state.dm_enabled,
            star_count: state.dm_stars,
        }),
        GroupEditPage::Reactions => out.push(GroupEditAction::SaveReactions {
            mode: state.reactions_mode,
            emoji: state.selected_reactions.clone(),
        }),
        GroupEditPage::Appearance => out.push(GroupEditAction::SaveAppearance {
            name_color: state.name_color,
            profile_color: state.profile_color,
            emoji_status_id: None,
        }),
        GroupEditPage::AdminRights => {
            if let Some(draft) = state.admin_edit.as_ref() {
                if draft.existing && !draft.rights.has_any_management_right() {
                    out.push(GroupEditAction::DemoteMember(draft.user_id));
                } else {
                    out.push(GroupEditAction::SaveAdminRights {
                        user_id: draft.user_id,
                        rights: draft.rights,
                        custom_title: draft.custom_title.trim().to_owned(),
                    });
                }
            }
        }
        GroupEditPage::RestrictedMember => {
            if let Some(draft) = state.restricted_edit.as_ref() {
                out.push(GroupEditAction::SaveRestrictedMember {
                    user_id: draft.user_id,
                    permissions: Box::new(draft.permissions.clone()),
                    until_date: draft.until_date,
                    is_member: draft.is_member,
                });
            }
        }
        _ => {}
    }
}

pub fn shows_settings_section(data: &GroupEditData) -> bool {
    shows_type_row(data)
        || shows_discussion_row(data)
        || shows_appearance(data)
        || shows_auto_translate(data)
        || shows_direct_messages(data)
        || shows_linked_channel_row(data)
        || shows_topics(data)
        || shows_history_row(data)
}

pub fn shows_type_row(data: &GroupEditData) -> bool {
    data.is_creator
}

pub fn shows_discussion_row(data: &GroupEditData) -> bool {
    data.is_creator && data.kind.is_channel()
}

pub fn shows_appearance(data: &GroupEditData) -> bool {
    data.is_creator
}

pub fn shows_auto_translate(data: &GroupEditData) -> bool {
    data.kind.is_channel() && data.can_change_info
}

pub fn shows_direct_messages(data: &GroupEditData) -> bool {
    data.is_creator && data.kind.is_channel()
}

pub fn shows_linked_channel_row(data: &GroupEditData) -> bool {
    !data.kind.is_channel() && data.linked_chat_id != 0
}

pub fn shows_history_row(data: &GroupEditData) -> bool {
    if data.kind.is_channel() {
        return false;
    }
    if data.kind.is_basic_group() {
        return data.is_creator;
    }
    if !data.can_change_info || data.has_username || data.linked_chat_id != 0 {
        return false;
    }
    true
}

pub fn shows_invite_links(data: &GroupEditData) -> bool {
    data.can_invite_users && !data.has_username
}

pub fn shows_permissions(data: &GroupEditData) -> bool {
    if data.kind.is_channel() {
        return false;
    }
    if data.kind.is_basic_group() {
        return data.is_creator;
    }
    data.can_restrict_members
}

pub fn shows_blacklist(data: &GroupEditData) -> bool {
    data.kind.is_true_supergroup() && data.can_restrict_members
}

pub fn shows_event_log(data: &GroupEditData) -> bool {
    data.kind.is_supergroup()
}

pub fn shows_boost(data: &GroupEditData) -> bool {
    data.kind.is_supergroup()
}

pub fn shows_stats(data: &GroupEditData) -> bool {
    data.kind.is_supergroup()
}

pub fn shows_topics(data: &GroupEditData) -> bool {
    data.is_creator && !data.kind.is_channel() && data.linked_chat_id == 0
}

pub fn shows_leave_or_delete(_data: &GroupEditData) -> bool {
    true
}

pub fn leave_or_delete_label(data: &GroupEditData) -> String {
    if data.is_creator {
        if data.kind.is_channel() {
            crate::i18n::tr_owned("ChannelDelete")
        } else {
            crate::i18n::tr_owned("DeleteThisGroup")
        }
    } else if data.kind.is_channel() {
        crate::i18n::tr_owned("LeaveChannelMenu")
    } else {
        crate::i18n::tr_owned("LeaveMegaMenu")
    }
}

pub fn auto_translate_locked(data: &GroupEditData) -> bool {
    data.boost_level < data.min_auto_translate_level
}

pub fn type_summary(data: &GroupEditData) -> String {
    let (base, protected) = if data.kind.is_channel() {
        (
            if data.has_username {
                crate::i18n::tr("ChannelPublic", "SavedOpenChannel")
            } else {
                crate::i18n::tr("ChannelPrivate", "ChannelPrivate")
            },
            crate::i18n::tr("RestrictSavingContent", "RestrictSavingContent"),
        )
    } else {
        (
            if data.has_username {
                crate::i18n::tr_owned("MegaPublic")
            } else {
                crate::i18n::tr_owned("MegaPrivate")
            },
            crate::i18n::tr("RestrictSavingContent", "RestrictSavingContent"),
        )
    };
    if data.has_protected_content {
        format!("{base} · {protected}")
    } else {
        base
    }
}

#[cfg(test)]
mod profile_edit_dirty_tests {
    use super::*;
    use crate::ui::pages::profile_edit::members::draft_restricted;
    use crate::ui::pages::profile_edit::types::{
        GroupMemberRow, GroupPermissions, RestrictedMemberDraft,
    };

    #[test]
    fn new_restricted_draft_is_clean_until_edited() {
        let data = GroupEditData::default();
        let mut state = GroupEditState::default();
        let member = GroupMemberRow {
            id: 7,
            ..Default::default()
        };
        draft_restricted(&data, &mut state, &member);
        assert!(!page_dirty(&data, &state, GroupEditPage::RestrictedMember));
        if let Some(draft) = state.restricted_edit.as_mut() {
            draft.until_date += 1;
        }
        assert!(page_dirty(&data, &state, GroupEditPage::RestrictedMember));
    }

    #[test]
    fn restricted_draft_compares_against_stored_baseline() {
        let data = GroupEditData::default();
        let mut state = GroupEditState::default();
        let permissions = GroupPermissions {
            can_send_basic_messages: true,
            ..Default::default()
        };
        state.restricted_edit = Some(RestrictedMemberDraft {
            user_id: 9,
            existing: true,
            is_member: true,
            permissions: permissions.clone(),
            original_permissions: permissions,
            until_date: 4_000,
            original_until_date: 4_000,
            ..Default::default()
        });
        assert!(
            !page_dirty(&data, &state, GroupEditPage::RestrictedMember),
            "成员列表刷新后基准不应漂移"
        );
        if let Some(draft) = state.restricted_edit.as_mut() {
            draft.permissions.can_send_basic_messages = false;
        }
        assert!(page_dirty(&data, &state, GroupEditPage::RestrictedMember));
    }

    #[test]
    fn disabled_topics_ignore_layout_choice() {
        let data = GroupEditData::default();
        let mut state = GroupEditState::default();
        state.topics_enabled = false;
        state.topics_layout = TopicsLayout::Sidebar.index();
        assert!(!page_dirty(&data, &state, GroupEditPage::Topics));
        state.topics_enabled = true;
        assert!(page_dirty(&data, &state, GroupEditPage::Topics));
    }
}
