//! 类型页、关联讨论群页与成员页。
//!
//! 包含 type_page / linked_chat_page / member_page。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

use super::prims::{
    app_card, card_pad, empty_hint, loading_skeleton, member_row, nav_row, page_hint, radio_row,
    row_divider, section_end, section_head, section_title, switch_text_row, text_button,
    truncate_text,
};
use super::state::{GroupEditAction, GroupEditOutcome, GroupEditState};
use super::types::{GroupEditData, GroupEditPage, GroupMemberRow};

/// 群组类型页：公开 / 私密（radio + 说明）→ 公开链接
/// （t.me/ 前缀并入输入框）→ 邀请链接（信息卡 + 管理入口卡）→ 加入规则（非频道）→
/// 限制保存内容。
pub(super) fn type_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let channel = data.kind.is_channel();
    // ── 公开 / 私密 ──
    let type_title = if channel {
        crate::i18n::tr("ChannelTypeHeader", "ChannelType")
    } else {
        crate::i18n::tr("GroupType", "GroupType")
    };
    section_title(ui, &type_title);
    let (public, public_about, private, private_about) = if channel {
        (
            crate::i18n::tr("ChannelPublic", "SavedOpenChannel"),
            crate::i18n::tr_owned("own.profile.anyone_can_find_the_channel_by_link_or_search"),
            crate::i18n::tr("ChannelPrivate", "ChannelPrivate"),
            crate::i18n::tr_owned("own.profile.only_people_with_an_invite_link_can_join_the_channel"),
        )
    } else {
        (
            crate::i18n::tr_owned("MegaPublic"),
            crate::i18n::tr_owned("own.profile.anyone_can_join_the_group_by_link_or_search"),
            crate::i18n::tr_owned("MegaPrivate"),
            crate::i18n::tr_owned("own.profile.only_people_with_an_invite_link_can_join_the_group"),
        )
    };
    app_card(ui, |ui| {
        if radio_row(ui, &public, Some(&public_about), state.is_public) {
            state.is_public = true;
        }
        row_divider(ui);
        if radio_row(ui, &private, Some(&private_about), !state.is_public) {
            state.is_public = false;
        }
    });
    section_end(ui);

    // ── 公开链接（t.me/ 前缀与输入合为一个输入框）──
    if state.is_public {
        section_title(
            ui,
            &crate::i18n::tr("UsernamesChannelHeader", "ChannelLinkTitle"),
        );
        card_pad(ui, Margin::same(16), |ui| {
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 38.0), Sense::hover());
            ui.painter()
                .rect_filled(rect, CornerRadius::same(8), theme::card_bg());
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(8),
                Stroke::new(1.0, theme::divider()),
                StrokeKind::Inside,
            );
            let prefix = "t.me/";
            let pg = ui.painter().layout_no_wrap(
                prefix.to_owned(),
                FontId::proportional(14.0),
                theme::text_muted(),
            );
            let prefix_w = pg.size().x;
            ui.painter().galley(
                Pos2::new(rect.left() + 12.0, rect.center().y - pg.size().y * 0.5),
                pg,
                theme::text_muted(),
            );
            let inner = Rect::from_min_max(
                Pos2::new(rect.left() + 12.0 + prefix_w + 4.0, rect.top() + 2.0),
                Pos2::new(rect.right() - 12.0, rect.bottom() - 2.0),
            );
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            let mut edit = egui::TextEdit::singleline(&mut state.username)
                .frame(egui::Frame::NONE)
                .margin(Margin::same(0))
                .hint_text("username")
                .font(FontId::proportional(14.0))
                .desired_width(inner.width());
            if !data.can_change_info {
                edit = edit.interactive(false);
            }
            child.add(edit);
            ui.add_space(8.0);
            page_hint(
                ui,
                &crate::i18n::tr("ChannelUsernameHelp", "a-z、0-9 和下划线，至少 5 个字符。"),
            );
        });
        // 多用户名（启用 / 停用 / 排序）需要 TDLib getUsernames 数据，GroupEditData 未提供。
        section_end(ui);
    }

    // ── 邀请链接：无条件显示；链接信息卡 + 管理入口卡（space-y-3 = 12）──
    section_title(
        ui,
        &crate::i18n::tr_owned("InviteLink"),
    );
    card_pad(ui, Margin::same(16), |ui| {
        let link = if data.invite_link.is_empty() {
            crate::i18n::tr("InviteLinksEmpty", "暂无邀请链接")
        } else {
            data.invite_link.clone()
        };
        let g = ui.painter().layout(
            link,
            FontId::proportional(14.0),
            theme::text_primary(),
            ui.available_width(),
        );
        let h = g.size().y;
        let top = ui.cursor().min;
        ui.painter().galley(top, g, theme::text_primary());
        ui.add_space(h);
        ui.add_space(4.0);
        page_hint(
            ui,
            &crate::i18n::tr_owned("own.common.groupedit_invitelinkhelp"),
        );
    });
    ui.add_space(12.0);
    app_card(ui, |ui| {
        if nav_row(
            ui,
            Icon::Link2,
            &crate::i18n::tr("InviteLinks", "InviteLink"),
            Some(&crate::i18n::tr_owned(
                "own.profile.create_invite_links_and_manage_existing_ones",
            )),
            None,
            true,
        ) {
            out.push(GroupEditAction::Open(GroupEditPage::InviteLinks));
        }
    });
    section_end(ui);

    // ── 加入规则（非频道）──
    if !channel {
        section_title(
            ui,
            &crate::i18n::tr("ChannelSettingsJoinTitle", "ChannelSettingsJoinTitle"),
        );
        app_card(ui, |ui| {
            let mut join_to_send = data.joined_to_send_messages;
            if switch_text_row(
                ui,
                &crate::i18n::tr("ChannelSettingsJoinToSend", "只有成员可以发送消息"),
                Some(&crate::i18n::tr(
                    "ChannelSettingsJoinToSendInfo",
                    "成员必须先加入群组，才能发送消息。",
                )),
                false,
                &mut join_to_send,
            ) {
                out.push(GroupEditAction::SetJoinToSend(join_to_send));
            }
            if join_to_send {
                row_divider(ui);
                let mut join_by_request = data.join_by_request;
                if switch_text_row(
                    ui,
                    &crate::i18n::tr("ChannelSettingsJoinRequest", "ApproveNewMembers"),
                    Some(&crate::i18n::tr(
                        "ChannelSettingsJoinRequestInfo",
                        "加入请求需要管理员批准后才能加入。",
                    )),
                    false,
                    &mut join_by_request,
                ) {
                    out.push(GroupEditAction::SetJoinByRequest(join_by_request));
                }
            }
        });
        section_end(ui);
    }

    // ── 限制保存内容 ──
    section_title(
        ui,
        &crate::i18n::tr("RestrictSavingContent", "RestrictSavingContent"),
    );
    app_card(ui, |ui| {
        let about = if channel {
            crate::i18n::tr_owned("own.profile.when_on_members_can_t_forward_or_save_channel_content")
        } else {
            crate::i18n::tr_owned("own.profile.when_on_members_can_t_forward_or_save_group_content")
        };
        let mut value = state.protected_content;
        if switch_text_row(
            ui,
            &crate::i18n::tr("RestrictSavingContent", "RestrictSavingContent"),
            Some(&about),
            !data.can_change_info,
            &mut value,
        ) {
            state.protected_content = value;
            out.push(GroupEditAction::SetProtectedContent(value));
        }
    });
}

/// 讨论 / 关联群页。
/// - 已关联：40 头像 + 标题 / 「讨论组」副标题 + 右侧红字「取消关联」；
/// - 未关联：「新建讨论组」蓝色行 + 候选群列表（40 头像 + chevron）+ 空态；
/// - 频道且已关联：追加「谁可以发送消息？」两个文字开关行。
pub(super) fn linked_chat_page(
    ui: &mut Ui,
    data: &GroupEditData,
    _state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    section_head(
        ui,
        &crate::i18n::tr("Discussion", "Discussion"),
    );
    ui.add_space(8.0);
    page_hint(
        ui,
        &crate::i18n::tr(
            "DiscussionChannelHelp2",
            "关联后，频道消息会在讨论组中自动转发。",
        ),
    );
    ui.add_space(12.0);
    app_card(ui, |ui| {
        if data.linked_chat_id != 0 {
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
            let title = if data.linked_chat_title.is_empty() {
                format!("#{}", data.linked_chat_id)
            } else {
                data.linked_chat_title.clone()
            };
            let avatar = Rect::from_center_size(
                Pos2::new(rect.left() + 16.0 + 20.0, rect.center().y),
                Vec2::splat(40.0),
            );
            crate::ui::components::avatars::paint(
                ui,
                avatar,
                &title,
                crate::theme::avatar_color_index(&title) as u8,
                data.linked_chat_photo.as_ref(),
                100,
                false,
                crate::tdlib::queue::Priority::Low,
            );
            let label = crate::i18n::tr("DiscussionUnlinkGroup", "DiscussionUnlink");
            let label_w = ui
                .painter()
                .layout_no_wrap(
                    label.clone(),
                    FontId::proportional(14.0),
                    Color32::PLACEHOLDER,
                )
                .size()
                .x;
            let button = Rect::from_min_size(
                Pos2::new(
                    rect.right() - 16.0 - (label_w + 24.0),
                    rect.center().y - 16.0,
                ),
                Vec2::new(label_w + 24.0, 32.0),
            );
            let red = Color32::from_rgb(0xef, 0x44, 0x44);
            if text_button(
                ui,
                button,
                "discussion_unlink",
                &label,
                red,
                Color32::from_rgba_unmultiplied(0xef, 0x44, 0x44, 22),
            ) {
                out.push(GroupEditAction::UnlinkChat);
            }
            let x = avatar.right() + 12.0;
            let text_max = (button.left() - 12.0 - x).max(40.0);
            let top = rect.center().y - 19.0;
            truncate_text(
                ui,
                Pos2::new(x, top),
                &title,
                14.0,
                theme::text_primary(),
                text_max,
            );
            truncate_text(
                ui,
                Pos2::new(x, top + 22.0),
                &crate::i18n::tr("Discussion", "Discussion"),
                12.0,
                theme::text_faint(),
                text_max,
            );
        } else {
            // 「新建讨论组」行：40 圆形蓝底 + Plus 20 + 蓝色文字。
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::click());
            if resp.hovered() {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(8), theme::list_hover());
            }
            let badge = Rect::from_center_size(
                Pos2::new(rect.left() + 16.0 + 20.0, rect.center().y),
                Vec2::splat(40.0),
            );
            ui.painter().circle_filled(
                badge.center(),
                20.0,
                Color32::from_rgba_unmultiplied(
                    theme::brand().r(),
                    theme::brand().g(),
                    theme::brand().b(),
                    26,
                ),
            );
            icons::paint(
                ui,
                Icon::Plus,
                Rect::from_center_size(badge.center(), Vec2::splat(20.0)),
                theme::brand(),
            );
            truncate_text(
                ui,
                Pos2::new(badge.right() + 12.0, rect.center().y - 8.5),
                &crate::i18n::tr("DiscussionCreateGroup", "新建讨论组"),
                14.0,
                theme::brand(),
                (rect.width() - 32.0 - 52.0).max(40.0),
            );
            if resp.clicked() {
                out.push(GroupEditAction::CreateDiscussion);
            }
            for candidate in data.linked_candidates.iter() {
                row_divider(ui);
                let (row, row_resp) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::click());
                if row_resp.hovered() {
                    ui.painter()
                        .rect_filled(row, CornerRadius::same(8), theme::list_hover());
                }
                let avatar = Rect::from_center_size(
                    Pos2::new(row.left() + 16.0 + 20.0, row.center().y),
                    Vec2::splat(40.0),
                );
                crate::ui::components::avatars::paint(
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
                    Pos2::new(avatar.right() + 12.0, row.center().y - 8.5),
                    &candidate.title,
                    14.0,
                    theme::text_primary(),
                    (row.width() - 32.0 - 52.0).max(40.0),
                );
                icons::paint(
                    ui,
                    Icon::ChevronRight,
                    Rect::from_center_size(
                        Pos2::new(row.right() - 16.0 - 8.0, row.center().y),
                        Vec2::splat(16.0),
                    ),
                    theme::text_faint(),
                );
                if row_resp.clicked() {
                    out.push(GroupEditAction::LinkChat(candidate.id));
                }
            }
            if data.linked_candidates.is_empty() {
                empty_hint(
                    ui,
                    &crate::i18n::tr_owned("NoResult"),
                );
            }
        }
    });
    section_end(ui);
    if data.kind.is_channel() && data.linked_chat_id != 0 {
        section_title(
            ui,
            &crate::i18n::tr("ChannelSettingsJoinTitle", "ChannelSettingsJoinTitle"),
        );
        app_card(ui, |ui| {
            let mut join_to_send = data.joined_to_send_messages;
            if switch_text_row(
                ui,
                &crate::i18n::tr("ChannelSettingsJoinToSend", "只有成员可以发送消息"),
                Some(&crate::i18n::tr(
                    "ChannelSettingsJoinToSendInfo",
                    "成员必须先加入群组，才能发送消息。",
                )),
                false,
                &mut join_to_send,
            ) {
                out.push(GroupEditAction::SetJoinToSend(join_to_send));
            }
            if join_to_send {
                row_divider(ui);
                let mut join_by_request = data.join_by_request;
                if switch_text_row(
                    ui,
                    &crate::i18n::tr("ChannelSettingsJoinRequest", "ApproveNewMembers"),
                    Some(&crate::i18n::tr(
                        "ChannelSettingsJoinRequestInfo",
                        "加入请求需要管理员批准后才能加入。",
                    )),
                    false,
                    &mut join_by_request,
                ) {
                    out.push(GroupEditAction::SetJoinByRequest(join_by_request));
                }
            }
        });
        ui.add_space(8.0);
        page_hint(
            ui,
            &crate::i18n::tr(
                "ChannelSettingsJoinHint",
                "成员加入后即可发送消息，否则需要管理员批准。",
            ),
        );
    }
}

/// 成员 / 管理员 / 黑名单列表页（三个路由共用）：
/// 搜索框（`px-3 py-2 rounded-lg` 输入）+ 列表卡（`divide-y` 行：40 头像 +
/// 名字 / 状态 + 32 菜单钮）。
/// 行右键 / 「…」菜单走 `super::menu::member_entries`（判定在 `super::perm`）：
/// 设管理员 / 移除 / 撤销 / 加回 / 复制用户名 / 复制链接。分组标题（联系人 /
/// 机器人 / 其他）与添加成员按钮仍缺数据 / 选择器，因此不显示。
pub(super) fn member_page(
    ui: &mut Ui,
    data: &GroupEditData,
    items: &[GroupMemberRow],
    page: GroupEditPage,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    // ── 搜索框（匹配 input[type=search] 尺寸）──
    let search_id = ui
        .scope_id()
        .with(("group_member_search", page as usize, data.chat_id));
    let mut query = ui
        .ctx()
        .data(|d| d.get_temp::<String>(search_id))
        .unwrap_or_default();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(8), theme::card_bg());
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let inner = rect.shrink2(Vec2::new(12.0, 8.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let resp = child.add(
        egui::TextEdit::singleline(&mut query)
            .frame(egui::Frame::NONE)
            .margin(Margin::same(0))
            .hint_text(crate::i18n::tr("Search", "Search"))
            .font(FontId::proportional(14.0))
            .desired_width(inner.width()),
    );
    if resp.changed() {
        ui.ctx()
            .data_mut(|d| d.insert_temp(search_id, query.clone()));
    }
    ui.add_space(16.0);
    // ── 过滤 + 列表 ──
    let needle = query.trim().to_lowercase();
    let filtered: Vec<&GroupMemberRow> = if needle.is_empty() {
        items.iter().collect()
    } else {
        items
            .iter()
            .filter(|m| m.name.to_lowercase().contains(&needle))
            .collect()
    };
    app_card(ui, |ui| {
        if data.loading {
            loading_skeleton(ui, 8, true);
            return;
        }
        if filtered.is_empty() {
            empty_hint(
                ui,
                &crate::i18n::tr_owned("NoResult"),
            );
            return;
        }
        for (index, member) in filtered.iter().enumerate() {
            if index > 0 {
                row_divider(ui);
            }
            let row = member_row(ui, member);
            // 右键 / 「…」钮弹同一份菜单。
            // 锚点取指针位置。
            if row.secondary || row.more_clicked {
                if let Some(position) = ui.input(|input| input.pointer.interact_pos()) {
                    let entries = super::menu::member_entries(data, page, member);
                    super::menu::request(state, position, entries);
                }
            }
            if row.clicked {
                // 管理员页：点行 = 打开管理员权限弹窗（onRowClick → openAdmin）；
                // 其余页：打开成员资料页。
                if page == GroupEditPage::Admins
                    && super::perm::can_promote_members(data)
                    && super::perm::can_edit_admin(member)
                {
                    out.push(GroupEditAction::OpenAdminRights(member.id));
                } else {
                    out.push(GroupEditAction::OpenMemberProfile(member.id));
                }
            }
        }
    });
}
