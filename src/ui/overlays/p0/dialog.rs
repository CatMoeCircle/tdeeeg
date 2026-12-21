//! 消息管理类弹窗：删除、置顶、举报。

use std::cell::Cell;
use std::cell::RefCell;

use eframe::egui::{
    self, FontId, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::data::icons::Icon;
use crate::store::models::ChatKind;

use crate::theme;
use crate::ui::components::icons;
use crate::ui::components::settings_kit::{self, ModalChoice, ModalOutcome};
use crate::ui::components::widgets;

use super::common::{label, note, pos2, text_field, tr};
use super::state::{
    DeleteActionGroup, DeleteAdmin, DeleteDraft, DeleteSender, P0Action, P0Data, ReportDraft,
    ReportReason,
};

pub(super) fn render_delete(
    ctx: &egui::Context,
    draft: &mut DeleteDraft,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    let title_text = delete_dialog_title(draft);
    let draft_cell = RefCell::new(draft);
    let actions_out = RefCell::new(Vec::new());
    let outcome = settings_kit::modal_dialog_spec(
        ctx,
        settings_kit::ModalSpec::new("p0-delete-message", &title_text, 448.0),
        |ui| {
            let mut guard = draft_cell.borrow_mut();
            render_delete_body(ui, &mut **guard, data);
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            let mut guard = draft_cell.borrow_mut();
            let draft = &mut **guard;
            if settings_kit::button(&mut *ui, &tr("Delete"), true) {
                if draft.community_confirm || !delete_needs_community_confirm(draft) {
                    actions_out
                        .borrow_mut()
                        .push(P0Action::Delete(draft.request()));
                } else {
                    // 社区封禁会移除该用户拥有的社区聊天：先在本弹窗内二次确认。
                    draft.community_confirm = true;
                }
            }
            if draft.community_confirm {
                if settings_kit::button(&mut *ui, &tr("Back"), false) {
                    draft.community_confirm = false;
                }
                ModalChoice::None
            } else if settings_kit::button(&mut *ui, &tr("Cancel"), false) {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );
    actions.extend(actions_out.into_inner());
    outcome
}

fn delete_dialog_title(draft: &DeleteDraft) -> String {
    if draft.ids.len() == 1 {
        return crate::i18n::tr("DeleteSingleMessagesTitle", "删除消息");
    }
    let messages = crate::i18n::tr_plural("messages", "{0} 条消息", draft.ids.len() as i64);
    crate::i18n::tr("DeleteMessagesTitle", "删除 {0}").replace("{0}", &messages)
}

fn delete_needs_community_confirm(draft: &DeleteDraft) -> bool {
    if !draft.community_ban {
        return false;
    }
    draft
        .admin
        .as_ref()
        .and_then(|admin| admin.community.as_ref())
        .is_some_and(|community| {
            community.can_ban
                && community
                    .owned_chat_ids
                    .as_ref()
                    .is_some_and(|ids| !ids.is_empty())
        })
}

fn render_delete_body(ui: &mut Ui, draft: &mut DeleteDraft, data: &P0Data<'_>) {
    if draft.community_confirm {
        render_community_ban_confirm(ui, draft);
        return;
    }

    let chat = data
        .chats
        .iter()
        .find(|chat| chat.id == draft.chat_id)
        .copied();
    let kind = chat.map(|chat| chat.kind);
    let supergroup = chat.is_some_and(|chat| {
        chat.kind == ChatKind::Group && chat.supergroup_id.is_some()
    });

    let confirm_key = match (supergroup, draft.ids.len() == 1) {
        (true, true) => "AreYouSureDeleteSingleMessageMega",
        (true, false) => "AreYouSureDeleteFewMessagesMega",
        (false, true) => "AreYouSureDeleteSingleMessage",
        (false, false) => "AreYouSureDeleteFewMessages",
    };
    note(&mut *ui, confirm_key, theme::text_muted());
    ui.add_space(10.0);

    // 只有私聊 / 普通群（非频道 / 收藏）且消息全部可 revoke 时才显示「也为对方删除」开关。
    let show_revoke = draft.can_revoke
        && matches!(
            kind,
            Some(ChatKind::Private | ChatKind::Group | ChatKind::Bot | ChatKind::Secret)
        );
    if show_revoke {
        let label = if kind == Some(ChatKind::Private) {
            let name = data.peer_name.as_deref().unwrap_or_default();
            crate::i18n::tr("DeleteMessagesOptionAlso", "同时为 {0} 删除").replace("{0}", name)
        } else {
            crate::i18n::tr("DeleteForAll", "为所有成员删除")
        };
        let mut revoke = draft.revoke;
        if settings_kit::switch_card(ui, &label, "", &mut revoke, Vec2::new(40.0, 24.0)) {
            draft.revoke = revoke;
        }
    }

    if draft.admin.is_some() {
        ui.add_space(14.0);
        label(
            &mut *ui,
            &crate::i18n::tr("DeleteAdditionalActions", "更多操作"),
        );
        ui.add_space(4.0);
        render_delete_admin_actions(ui, draft);
    }
}

fn render_community_ban_confirm(ui: &mut Ui, draft: &DeleteDraft) {
    let owned = draft
        .admin
        .as_ref()
        .and_then(|admin| admin.community.as_ref())
        .and_then(|community| community.owned_chat_ids.as_deref())
        .unwrap_or(&[]);
    let title = crate::i18n::tr("CommunityBanFromCommunity", "在社区中封禁");
    ui.label(
        egui::RichText::new(title)
            .size(13.5)
            .color(theme::error()),
    );
    ui.add_space(8.0);
    let text = crate::i18n::tr_plural(
        "CommunityBanFromCommunityInfo",
        "封禁后，该用户在社区中拥有的 {0} 个聊天将从社区中移除。",
        owned.len() as i64,
    );
    label(&mut *ui, &text);
}

fn render_delete_admin_actions(ui: &mut Ui, draft: &mut DeleteDraft) {
    let Some(admin) = draft.admin.clone() else {
        return;
    };

    if admin.can_report_spam() {
        delete_group(
            ui,
            draft,
            &admin,
            DeleteActionGroup::ReportSpam,
            "report_spam",
            &crate::i18n::tr("DeleteReportSpam", "举报垃圾信息"),
        );
    }
    if admin.can_delete_messages {
        delete_group(
            ui,
            draft,
            &admin,
            DeleteActionGroup::DeleteAllMessages,
            "delete_all_messages",
            &crate::i18n::tr("DeleteAllMessagesFromUsers", "删除其全部消息"),
        );
        delete_group(
            ui,
            draft,
            &admin,
            DeleteActionGroup::DeleteAllReactions,
            "delete_all_reactions",
            &crate::i18n::tr("DeleteAllReactionsFromUsers", "删除其全部回应"),
        );
    }
    if admin.can_restrict_members {
        let single = admin.senders.len() == 1;
        let sender_name = admin
            .senders
            .first()
            .map(|sender| sender.name.as_str())
            .unwrap_or_default();
        let label_text = if draft.restrict_mode {
            if single {
                crate::i18n::tr("DeleteRestrict", "限制 {0}").replace("{0}", sender_name)
            } else {
                crate::i18n::tr("DeleteRestrictUsers", "限制用户")
            }
        } else if single {
            crate::i18n::tr("DeleteBan", "封禁 {0}").replace("{0}", sender_name)
        } else {
            crate::i18n::tr("DeleteBanUsers", "封禁用户")
        };
        delete_group(
            ui,
            draft,
            &admin,
            DeleteActionGroup::BanOrRestrict,
            "ban_or_restrict",
            &label_text,
        );
        let toggle_label = if draft.restrict_mode {
            if single {
                crate::i18n::tr("DeleteToggleBanUser", "彻底封禁该用户")
            } else {
                crate::i18n::tr("DeleteToggleBanUsers", "彻底封禁这些用户")
            }
        } else if single {
            crate::i18n::tr("DeleteToggleRestrictUser", "只限制该用户权限")
        } else {
            crate::i18n::tr("DeleteToggleRestrictUsers", "只限制这些用户权限")
        };
        if link_button(ui, "ban_mode_toggle", &toggle_label) {
            draft.restrict_mode = !draft.restrict_mode;
        }
        if draft.restrict_mode {
            render_restrict_permissions(ui, draft);
        }
    }
    if let Some(community) = admin.community.as_ref().filter(|community| community.can_ban) {
        ui.add_space(4.0);
        let label_text = crate::i18n::tr("CommunityBanFromCommunity", "在社区中封禁");
        if checkbox_row(
            ui,
            "delete_community_ban",
            &label_text,
            draft.community_ban,
            false,
            true,
            0.0,
        ) {
            draft.community_ban = !draft.community_ban;
        }
        if let (Some(owned), Some(joined)) =
            (&community.owned_chat_ids, &community.joined_chat_ids)
        {
            let affected = owned.len() + joined.len();
            if affected > 0 {
                let text = crate::i18n::tr_plural(
                    "CommunityBanFromCommunityInfo",
                    "该用户在社区中的 {0} 个聊天会受影响",
                    affected as i64,
                );
                label(&mut *ui, &text);
            }
        }
    }
}

fn delete_group(
    ui: &mut Ui,
    draft: &mut DeleteDraft,
    admin: &DeleteAdmin,
    group: DeleteActionGroup,
    id: &str,
    label_text: &str,
) {
    let eligible: Vec<&DeleteSender> = admin
        .senders
        .iter()
        .filter(|sender| {
            group != DeleteActionGroup::ReportSpam || !sender.report_message_ids.is_empty()
        })
        .collect();
    let total = eligible.len();
    if total == 0 {
        return;
    }
    let (selected, _) = draft.group_state(group);
    let all = total > 0 && selected == total;
    let partial = selected > 0 && selected < total;
    let expandable = total > 1;
    let mut expanded = draft.is_group_expanded(group);
    let count_text = expandable.then(|| format!("{selected}/{total}"));
    let click = group_header(
        ui,
        GroupHeader {
            id,
            label: label_text,
            count: count_text.as_deref(),
            checked: all,
            partial,
            expandable,
            expanded,
        },
    );
    if click.toggle {
        draft.toggle_group_all(group);
    }
    if click.expand && expandable {
        expanded = !expanded;
    }
    draft.set_group_expanded(group, expanded);
    if expandable && expanded {
        let mut toggled = None;
        for sender in eligible {
            let selected = draft.selected_set(group).contains(&sender.key);
            if sender_row(ui, id, sender, selected) {
                toggled = Some(sender.key);
            }
        }
        if let Some(key) = toggled {
            draft.toggle_group_sender(group, key);
        }
    }
    ui.add_space(2.0);
}

struct GroupHeaderClick {
    toggle: bool,
    expand: bool,
}

struct GroupHeader<'a> {
    id: &'a str,
    label: &'a str,
    count: Option<&'a str>,
    checked: bool,
    partial: bool,
    expandable: bool,
    expanded: bool,
}

fn group_header(
    ui: &mut Ui,
    header: GroupHeader<'_>,
) -> GroupHeaderClick {
    let GroupHeader {
        id,
        label: label_text,
        count,
        checked,
        partial,
        expandable,
        expanded,
    } = header;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 38.0), Sense::hover());
    let check_rect = Rect::from_min_size(rect.min, Vec2::new(34.0, rect.height()));
    let check_resp = ui.interact(
        check_rect,
        ui.make_persistent_id(("delete_group_check", id)),
        Sense::click(),
    );
    let chevron_w = if expandable { 30.0 } else { 0.0 };
    let main_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 34.0, rect.top()),
        Pos2::new(rect.right() - chevron_w, rect.bottom()),
    );
    let main_resp = ui.interact(
        main_rect,
        ui.make_persistent_id(("delete_group_main", id)),
        Sense::click(),
    );
    let chevron_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 15.0, rect.center().y),
        Vec2::splat(26.0),
    );
    let chevron_resp = if expandable {
        Some(ui.interact(
            chevron_rect,
            ui.make_persistent_id(("delete_group_chevron", id)),
            Sense::click(),
        ))
    } else {
        None
    };
    if check_resp.hovered()
        || main_resp.hovered()
        || chevron_resp.as_ref().is_some_and(|resp| resp.hovered())
    {
        ui.painter().rect_filled(rect, 8.0, theme::list_hover());
    }
    let box_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 14.0, rect.center().y),
        Vec2::splat(16.0),
    );
    paint_checkbox(ui, box_rect, checked, partial, true);

    let count_text = count.unwrap_or_default();
    let count_galley = if count_text.is_empty() {
        None
    } else {
        Some(ui.painter().layout_no_wrap(
            count_text.to_string(),
            FontId::proportional(12.0),
            theme::text_muted(),
        ))
    };
    let count_w = count_galley
        .as_ref()
        .map(|galley| galley.size().x + 8.0)
        .unwrap_or(0.0);
    if let Some(galley) = count_galley {
        let pos = Pos2::new(
            rect.right() - chevron_w - galley.size().x - 4.0,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(pos, galley, theme::text_muted());
    }
    let text_rect = Rect::from_min_max(
        main_rect.min,
        Pos2::new(main_rect.right() - count_w, main_rect.bottom()),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.add(
        egui::Label::new(
            egui::RichText::new(label_text)
                .size(13.5)
                .color(theme::text_primary()),
        )
        .truncate(),
    );
    if expandable {
        icons::paint(
            ui,
            if expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            Rect::from_center_size(chevron_rect.center(), Vec2::splat(16.0)),
            theme::text_muted(),
        );
    }
    GroupHeaderClick {
        toggle: check_resp.clicked() || main_resp.clicked(),
        expand: chevron_resp.is_some_and(|resp| resp.clicked()),
    }
}

fn sender_row(ui: &mut Ui, id: &str, sender: &DeleteSender, selected: bool) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
    let resp = ui.interact(
        rect,
        ui.make_persistent_id(("delete_sender", id, sender.key)),
        Sense::click(),
    );
    if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, theme::list_hover());
    }
    let box_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 30.0, rect.center().y),
        Vec2::splat(16.0),
    );
    paint_checkbox(ui, box_rect, selected, false, true);
    let avatar = Rect::from_min_size(
        Pos2::new(rect.left() + 48.0, rect.center().y - 12.0),
        Vec2::splat(24.0),
    );
    crate::ui::components::avatars::paint(
        ui,
        avatar,
        &sender.name,
        sender.accent,
        sender.photo.as_ref(),
        100,
        false,
        crate::tdlib::queue::Priority::Low,
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                Pos2::new(avatar.right() + 8.0, rect.top()),
                Pos2::new(rect.right() - 8.0, rect.bottom()),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.add(
        egui::Label::new(
            egui::RichText::new(&sender.name)
                .size(13.0)
                .color(theme::text_primary()),
        )
        .truncate(),
    );
    resp.clicked()
}

fn checkbox_row(
    ui: &mut Ui,
    id: &str,
    label_text: &str,
    checked: bool,
    partial: bool,
    enabled: bool,
    indent: f32,
) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
    let resp = ui.interact(
        rect,
        ui.make_persistent_id(("delete_checkbox", id)),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, 7.0, theme::list_hover());
    }
    let box_rect = Rect::from_center_size(
        Pos2::new(rect.left() + indent + 10.0, rect.center().y),
        Vec2::splat(16.0),
    );
    paint_checkbox(ui, box_rect, checked, partial, enabled);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                Pos2::new(box_rect.right() + 8.0, rect.top()),
                Pos2::new(rect.right() - 4.0, rect.bottom()),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.add(
        egui::Label::new(
            egui::RichText::new(label_text).size(13.0).color(if enabled {
                theme::text_primary()
            } else {
                theme::text_faint()
            }),
        )
        .truncate(),
    );
    enabled && resp.clicked()
}

fn link_button(ui: &mut Ui, id: &str, label_text: &str) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
    let resp = ui.interact(
        rect,
        ui.make_persistent_id(("delete_link", id)),
        Sense::click(),
    );
    if resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, theme::list_hover());
    }
    widgets::text(
        ui,
        Pos2::new(rect.left() + 34.0, rect.center().y - 8.0),
        label_text,
        12.5,
        theme::brand(),
    );
    resp.clicked()
}

fn paint_checkbox(ui: &Ui, rect: Rect, checked: bool, partial: bool, enabled: bool) {
    let active = checked || partial;
    let fill = if active {
        theme::brand()
    } else {
        theme::segmented_track()
    };
    ui.painter().rect_filled(rect, 4.0, fill);
    ui.painter().rect_stroke(
        rect,
        4.0,
        Stroke::new(
            1.0,
            if active {
                theme::brand()
            } else {
                theme::divider()
            },
        ),
        StrokeKind::Inside,
    );
    let mark_color = if enabled {
        theme::on_brand()
    } else {
        theme::text_faint()
    };
    if checked {
        icons::paint(ui, Icon::Check, rect.shrink(3.0), mark_color);
    } else if partial {
        let dash = Rect::from_center_size(rect.center(), Vec2::new(8.0, 2.0));
        ui.painter().rect_filled(dash, 1.0, mark_color);
    }
}

fn render_restrict_permissions(ui: &mut Ui, draft: &mut DeleteDraft) {
    let max = draft.max_permissions.clone();
    let header = crate::i18n::tr("UserRestrictionsCanDo", "该用户仍可：");
    label(ui, &header);
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(theme::composer_surface())
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;

            macro_rules! perm_row {
                ($id:literal, $key:literal, $field:ident, $indent:expr) => {{
                    let checked = draft.permissions.$field;
                    if checkbox_row(
                        ui,
                        $id,
                        &restriction_label($key),
                        checked,
                        false,
                        max.$field,
                        $indent,
                    ) {
                        draft.permissions.$field = !checked && max.$field;
                    }
                }};
            }

            perm_row!(
                "perm_send_basic",
                "UserRestrictionsSend",
                can_send_basic_messages,
                0.0
            );
            let media_max_any = [
                max.can_send_photos,
                max.can_send_videos,
                max.can_send_files,
                max.can_send_music,
                max.can_send_voices,
                max.can_send_round,
                max.can_send_stickers,
                max.can_send_gifs,
                max.can_send_polls,
            ]
            .into_iter()
            .any(|value| value);
            let media_all = draft.permissions.media_all_on();
            let media_any = draft.permissions.media_enabled_count() > 0;
            if checkbox_row(
                ui,
                "perm_send_media",
                &restriction_label("UserRestrictionsSendMedia"),
                media_all,
                media_any && !media_all,
                media_max_any,
                0.0,
            ) {
                draft.permissions.set_all_media(!media_all);
                super::state::clamp_permissions(&mut draft.permissions, &max);
            }

            perm_row!(
                "perm_send_photos",
                "UserRestrictionsSendPhotos",
                can_send_photos,
                18.0
            );
            perm_row!(
                "perm_send_videos",
                "UserRestrictionsSendVideos",
                can_send_videos,
                18.0
            );
            perm_row!(
                "perm_send_files",
                "UserRestrictionsSendFiles",
                can_send_files,
                18.0
            );
            perm_row!(
                "perm_send_music",
                "UserRestrictionsSendMusic",
                can_send_music,
                18.0
            );
            perm_row!(
                "perm_send_voices",
                "UserRestrictionsSendVoices",
                can_send_voices,
                18.0
            );
            perm_row!(
                "perm_send_round",
                "UserRestrictionsSendRound",
                can_send_round,
                18.0
            );
            // TDLib 把贴纸和 GIF 合并为 can_send_other_messages，两格必须同步。
            let stickers_all =
                draft.permissions.can_send_stickers && draft.permissions.can_send_gifs;
            let stickers_any =
                draft.permissions.can_send_stickers || draft.permissions.can_send_gifs;
            let stickers_enabled = max.can_send_stickers || max.can_send_gifs;
            if checkbox_row(
                ui,
                "perm_send_stickers",
                &restriction_label("UserRestrictionsSendStickers"),
                stickers_all,
                stickers_any && !stickers_all,
                stickers_enabled,
                18.0,
            ) {
                let next = !stickers_all;
                draft.permissions.can_send_stickers = next && max.can_send_stickers;
                draft.permissions.can_send_gifs = next && max.can_send_gifs;
            }
            perm_row!(
                "perm_send_polls",
                "UserRestrictionsSendPolls",
                can_send_polls,
                18.0
            );
            perm_row!(
                "perm_embed_links",
                "UserRestrictionsEmbedLinks",
                can_embed_links,
                0.0
            );
            perm_row!(
                "perm_invite_users",
                "UserRestrictionsInviteUsers",
                can_invite_users,
                0.0
            );
            perm_row!(
                "perm_pin_messages",
                "UserRestrictionsPinMessages",
                can_pin_messages,
                0.0
            );
            perm_row!(
                "perm_send_reactions",
                "UserRestrictionsSendReactions",
                can_send_reactions,
                0.0
            );
            perm_row!(
                "perm_edit_tags",
                "UserRestrictionsEditTags",
                can_edit_tag,
                0.0
            );
            perm_row!(
                "perm_change_info",
                "UserRestrictionsChangeInfo",
                can_change_info,
                0.0
            );
        });
    ui.add_space(4.0);
}

/// 限制成员面板的官方语言包 key + 英文兜底（老语言包缺 key 时不显示裸 key）。
fn restriction_label(key: &str) -> String {
    let fallback = match key {
        "UserRestrictionsSend" => "Send Messages",
        "UserRestrictionsSendMedia" => "Send Media",
        "UserRestrictionsSendPhotos" => "Send Photos",
        "UserRestrictionsSendVideos" => "Send Videos",
        "UserRestrictionsSendFiles" => "Send Files",
        "UserRestrictionsSendMusic" => "Send Music",
        "UserRestrictionsSendVoices" => "Send Voice Messages",
        "UserRestrictionsSendRound" => "Send Video Messages",
        "UserRestrictionsSendStickers" => "Send Stickers and GIFs",
        "UserRestrictionsSendPolls" => "Send Polls",
        "UserRestrictionsEmbedLinks" => "Embed Links",
        "UserRestrictionsInviteUsers" => "Add Users",
        "UserRestrictionsPinMessages" => "Pin Messages",
        "UserRestrictionsSendReactions" => "Send Reactions",
        "UserRestrictionsEditTags" => "Edit Own Tags",
        "UserRestrictionsChangeInfo" => "Change Chat Info",
        _ => return crate::i18n::tr(key, key),
    };
    crate::i18n::tr(key, fallback)
}

pub(super) fn render_pin(
    ctx: &egui::Context,
    id: i64,
    disable_notification: &mut bool,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    let _ = data;
    let disable_ref = disable_notification;
    let disable_notification = RefCell::new(*disable_ref);
    let actions_out = RefCell::new(Vec::new());
    let outcome = settings_kit::modal_dialog(
        ctx,
        "p0-pin-message",
        "PinnedMessage",
        420.0,
        |ui| {
            note(
                &mut *ui,
                "PinMessageAlertChat",
                theme::text_muted(),
            );
            ui.add_space(12.0);
            let _ = settings_kit::switch_card(
                &mut *ui,
                "own.overlays.pin_silently",
                "own.overlays.don_t_notify_members",
                &mut *disable_notification.borrow_mut(),
                Vec2::new(40.0, 24.0),
            );
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            if settings_kit::button(&mut *ui, &tr("PinToTop"), true) {
                actions_out.borrow_mut().push(P0Action::Pin {
                    id,
                    disable_notification: *disable_notification.borrow(),
                });
            }
            if settings_kit::button(&mut *ui, &tr("Cancel"), false) {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );
    *disable_ref = disable_notification.into_inner();
    actions.extend(actions_out.into_inner());
    outcome
}

fn choice_row(ui: &mut Ui, text: &str, selected: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 10.0, theme::brand_soft());
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 10.0, theme::list_hover());
    }
    widgets::text(
        ui,
        pos2(rect.left() + 12.0, rect.center().y - 9.0),
        text,
        14.0,
        if selected {
            theme::brand()
        } else {
            theme::text_primary()
        },
    );
    if selected {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(
                pos2(rect.right() - 18.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::brand(),
        );
    }
    response.clicked()
}

pub(super) fn render_report(
    ctx: &egui::Context,
    draft: &mut ReportDraft,
    data: &P0Data<'_>,
    submitted: &mut bool,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    let _ = data;
    let draft_cell = RefCell::new(std::mem::take(draft));
    let submitted_ref = submitted;
    let submitted = Cell::new(*submitted_ref);
    let actions_out = RefCell::new(Vec::new());
    let outcome = settings_kit::modal_dialog(
        ctx,
        "p0-report-message",
        &crate::i18n::tr("ReportMessages", "ReportMessages"),
        420.0,
        |ui| {
            let mut draft = draft_cell.borrow_mut();
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 6.0);
            for reason in ReportReason::ALL {
                if choice_row(&mut *ui, &reason.label(), draft.reason == Some(reason)) {
                    draft.reason = Some(reason);
                }
            }
            label(&mut *ui, "Report2CommentOptional");
            text_field(
                &mut *ui,
                "report-comment",
                &mut draft.comment,
                "Report2Comment",
                true,
                255,
                -1.0,
            );
            if submitted.get() && draft.reason.is_none() {
                note(&mut *ui, "own.common.please_choose_a_report_reason", theme::error());
            }
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            if settings_kit::button(&mut *ui, &tr("Report2"), true) {
                submitted.set(true);
                let draft = draft_cell.borrow();
                if let Some(reason) = draft.reason {
                    actions_out.borrow_mut().push(P0Action::Report {
                        id: draft.message_id,
                        reason,
                        comment: draft.comment.trim().to_owned(),
                    });
                }
            }
            if settings_kit::button(&mut *ui, &tr("Cancel"), false) {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );
    *draft = draft_cell.into_inner();
    *submitted_ref = submitted.get();
    actions.extend(actions_out.into_inner());
    outcome
}
