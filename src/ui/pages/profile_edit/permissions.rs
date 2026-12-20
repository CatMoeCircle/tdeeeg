//! 权限页与事件日志页。
//!
//! 包含 permissions_page 与 event_log_page。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use eframe::egui::{
    self, CornerRadius, FontId, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use super::prims::{
    app_card, card_pad, empty_hint, loading_skeleton, nav_row, page_hint, row_divider, section_end,
    section_title, switch_flat_row, switch_text_row, truncate_text,
};
use super::state::{GroupEditAction, GroupEditOutcome, GroupEditState};
use super::types::{slow_mode_label, GroupEditData, GroupEditPage, SLOW_MODE_OPTIONS};

/// 默认成员权限页：
/// 默认成员权限（发送消息 / 发送媒体可展开 + N/9 总数 / 管理行）→ 每条消息收费 →
/// 慢速模式 → 助推免限 → 被移除用户 → 受限成员（例外）。
pub(super) fn permissions_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let lock = !data.can_change_info;
    let supergroup = data.kind.is_supergroup();

    // ── 1. 默认成员权限 ──
    section_title(
        ui,
        &crate::i18n::tr("ChannelPermissionsHeader", "默认成员权限"),
    );
    app_card(ui, |ui| {
        let mut send = state.permissions.can_send_basic_messages;
        if switch_text_row(
            ui,
            &crate::i18n::tr("UserRestrictionsSend", "SendMessage"),
            None,
            lock,
            &mut send,
        ) {
            state.permissions.can_send_basic_messages = send;
        }
        row_divider(ui);
        // 发送媒体：展开箭头 + 标题 + N/9 计数 + 总开关。
        let mut media_all = state.permissions.media_all_on();
        let count = state.permissions.media_enabled_count();
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
        let arrow = Rect::from_center_size(
            Pos2::new(rect.left() + 16.0 + 10.0, rect.center().y),
            Vec2::splat(20.0),
        );
        let arrow_resp = ui.interact(arrow, ui.scope_id().with("pe_media_expand"), Sense::click());
        icons::paint(
            ui,
            if state.media_expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            Rect::from_center_size(arrow.center(), Vec2::splat(16.0)),
            theme::text_faint(),
        );
        let title_x = rect.left() + 16.0 + 20.0 + 12.0;
        let media_title = crate::i18n::tr("UserRestrictionsSendMedia", "发送媒体");
        let tg = ui.painter().layout_no_wrap(
            media_title.clone(),
            FontId::proportional(14.0),
            theme::text_primary(),
        );
        let title_w = tg.size().x;
        ui.painter().galley(
            Pos2::new(title_x, rect.center().y - tg.size().y * 0.5),
            tg,
            theme::text_primary(),
        );
        widgets::text(
            ui,
            Pos2::new(title_x + title_w + 4.0, rect.center().y - 8.0),
            &format!("{count}/9"),
            12.0,
            theme::text_faint(),
        );
        let switch_rect = Rect::from_center_size(
            Pos2::new(rect.right() - 16.0 - 18.0, rect.center().y),
            Vec2::new(36.0, 20.0),
        );
        kit::paint_switch(ui, switch_rect, media_all, if lock { 0.55 } else { 1.0 });
        let switch_resp = ui.interact(
            switch_rect,
            ui.scope_id().with("pe_media_all"),
            if lock { Sense::hover() } else { Sense::click() },
        );
        if arrow_resp.clicked() {
            state.media_expanded = !state.media_expanded;
        }
        if switch_resp.clicked() && !lock {
            media_all = !media_all;
            state.permissions.set_all_media(media_all);
        }
        if state.media_expanded {
            ui.add_space(8.0);
            // `ml-7` 嵌套小卡（ml 28 + 外层 px-4 16 = 距卡片左 44）。
            let indent = 44.0;
            let right_pad = 16.0;
            let rows: [(&str, &str); 9] = [
                ("UserRestrictionsSendPhotos", "照片"),
                ("UserRestrictionsSendVideos", "AttachVideo"),
                ("UserRestrictionsSendFiles", "FilesDataUsage"),
                ("UserRestrictionsSendMusic", "AttachMusic"),
                ("UserRestrictionsSendVoices", "SharedVoiceTab2"),
                ("UserRestrictionsSendRound", "圆形视频"),
                ("UserRestrictionsSendStickers", "AttachSticker"),
                ("UserRestrictionsSendGifs", "GIF"),
                ("UserRestrictionsSendPolls", "PublicPoll"),
            ];
            let width = ui.available_width();
            let card_w = (width - indent - right_pad).max(120.0);
            let row_h = 36.0;
            let total_h = row_h * rows.len() as f32 + (rows.len() as f32 - 1.0);
            let (outer, _) = ui.allocate_exact_size(Vec2::new(width, total_h), Sense::hover());
            let card = Rect::from_min_size(
                Pos2::new(outer.left() + indent, outer.top()),
                Vec2::new(card_w, total_h),
            );
            ui.painter()
                .rect_filled(card, CornerRadius::same(8), theme::card_bg());
            ui.painter().rect_stroke(
                card,
                CornerRadius::same(8),
                Stroke::new(1.0, theme::divider()),
                StrokeKind::Inside,
            );
            let flags = state.permissions.media_flags_mut();
            for (index, (key, own)) in rows.iter().enumerate() {
                let top = card.top() + index as f32 * (row_h + 1.0);
                let row =
                    Rect::from_min_size(Pos2::new(card.left(), top), Vec2::new(card_w, row_h));
                if index > 0 {
                    ui.painter().rect_filled(
                        Rect::from_min_size(
                            Pos2::new(card.left(), top - 1.0),
                            Vec2::new(card_w, 1.0),
                        ),
                        0.0,
                        theme::divider(),
                    );
                }
                truncate_text(
                    ui,
                    Pos2::new(row.left() + 12.0, row.center().y - 8.5),
                    &crate::i18n::tr(key, own),
                    14.0,
                    theme::text_primary(),
                    (card_w - 24.0 - 50.0).max(40.0),
                );
                let sw = Rect::from_center_size(
                    Pos2::new(row.right() - 12.0 - 18.0, row.center().y),
                    Vec2::new(36.0, 20.0),
                );
                kit::paint_switch(ui, sw, *flags[index], if lock { 0.55 } else { 1.0 });
                let resp = ui.interact(
                    sw,
                    ui.scope_id().with(("pe_media_sub", index)),
                    if lock { Sense::hover() } else { Sense::click() },
                );
                if resp.clicked() && !lock {
                    *flags[index] = !*flags[index];
                }
            }
        }
        // 管理行（邀请 / 置顶 / 表情回应； 还有「修改资料 / 编辑标签」，模型无对应字段）。
        let manage: [(&str, &str, &mut bool); 3] = [
            (
                "UserRestrictionsInviteUsers",
                "邀请用户",
                &mut state.permissions.can_invite_users,
            ),
            (
                "UserRestrictionsPinMessages",
                "PinnedMessage",
                &mut state.permissions.can_pin_messages,
            ),
            (
                "UserRestrictionsSendReactions",
                "发送表情回应",
                &mut state.permissions.can_send_reactions,
            ),
        ];
        for (index, (key, own, value)) in manage.into_iter().enumerate() {
            row_divider(ui);
            let hint = if index > 0 && lock {
                Some(crate::i18n::tr(
                    "ChannelPermissionUnavailable",
                    "没有修改该权限的权限",
                ))
            } else {
                None
            };
            switch_text_row(ui, &crate::i18n::tr(key, own), hint.as_deref(), lock, value);
        }
    });
    section_end(ui);

    // ── 2. 每条消息收费──
    if data.can_change_info && supergroup {
        section_title(
            ui,
            &crate::i18n::tr("GroupMessagesPriceHeader", "每条消息收费"),
        );
        card_pad(
            ui,
            Margin {
                left: 0,
                right: 0,
                top: 12,
                bottom: 12,
            },
            |ui| {
                let mut enabled = state.permissions.charge_per_message;
                if switch_flat_row(
                    ui,
                    &crate::i18n::tr("GroupMessagesChargePrice", "收费消息"),
                    Some(&crate::i18n::tr(
                        "GroupMessagesChargePriceAbout",
                        "成员需要支付 Stars 才能发送消息。",
                    )),
                    lock,
                    &mut enabled,
                ) {
                    state.permissions.charge_per_message = enabled;
                }
                if state.permissions.charge_per_message {
                    ui.add_space(12.0);
                    let mut stars = state.permissions.paid_message_star_count.max(1);
                    widgets::text(
                        ui,
                        ui.cursor().min,
                        &stars.to_string(),
                        14.0,
                        theme::text_primary(),
                    );
                    ui.add_space(20.0);
                    if ui
                        .add(egui::Slider::new(&mut stars, 1..=9000).show_value(false))
                        .changed()
                    {
                        state.permissions.paid_message_star_count = stars;
                    }
                }
            },
        );
        section_end(ui);
    }

    // ── 3. 慢速模式──
    if supergroup {
        section_title(ui, &crate::i18n::tr("Slowmode", "Slowmode"));
        card_pad(ui, Margin::same(16), |ui| {
            let labels: Vec<String> = SLOW_MODE_OPTIONS
                .iter()
                .map(|(seconds, label)| slow_mode_label(*seconds, label))
                .collect();
            let options: Vec<(&str, bool)> =
                labels.iter().map(|label| (label.as_str(), true)).collect();
            let mut selected = SLOW_MODE_OPTIONS
                .iter()
                .position(|(delay, _)| *delay == state.permissions.slow_mode_delay)
                .unwrap_or(0);
            let width = ui.available_width();
            if let Some(next) =
                kit::select_outline(ui, "group_slowmode_select", width, &options, Some(selected))
            {
                selected = next;
                state.permissions.slow_mode_delay = SLOW_MODE_OPTIONS[selected].0;
            }
            ui.add_space(8.0);
            page_hint(
                ui,
                &crate::i18n::tr_owned("own.profile.limits_how_often_members_can_send_messages"),
            );
        });
        section_end(ui);
    }

    // ── 4. 助推免限──
    if supergroup && data.can_change_info {
        section_title(ui, &crate::i18n::tr("BoostsNoRestrict", "助推者不受限制"));
        card_pad(
            ui,
            Margin {
                left: 0,
                right: 0,
                top: 12,
                bottom: 12,
            },
            |ui| {
                let mut enabled = state.permissions.unrestrict_boosters;
                if switch_flat_row(
                    ui,
                    &crate::i18n::tr("BoostsNoRestrict", "助推者不受限制"),
                    Some(&crate::i18n::tr_owned(
                        "own.profile.members_who_boost_this_group_to_a_certain_level_are_exempt_from",
                    )),
                    lock,
                    &mut enabled,
                ) {
                    state.permissions.unrestrict_boosters = enabled;
                }
                if state.permissions.unrestrict_boosters {
                    ui.add_space(12.0);
                    let mut count = state.permissions.unrestrict_boost_count.max(1);
                    widgets::text(
                        ui,
                        ui.cursor().min,
                        &count.to_string(),
                        14.0,
                        theme::text_primary(),
                    );
                    ui.add_space(20.0);
                    if ui
                        .add(egui::Slider::new(&mut count, 1..=5).show_value(false))
                        .changed()
                    {
                        state.permissions.unrestrict_boost_count = count;
                    }
                }
            },
        );
        section_end(ui);
    }

    // ── 5. 被移除用户（入口）──
    if supergroup {
        section_title(ui, &crate::i18n::tr("ChannelBlacklist", "被移除用户"));
        app_card(ui, |ui| {
            if nav_row(
                ui,
                Icon::Ban,
                &crate::i18n::tr("ChannelBlacklist", "被移除用户"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Blacklist));
            }
        });
        section_end(ui);
    }

    // ── 6. 受限成员（例外）──
    if supergroup {
        section_title(ui, &crate::i18n::tr("RestrictedUsers", "受限成员"));
        if data.can_restrict_members {
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
            if resp.hovered() {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(12), theme::list_hover());
            }
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(12),
                Stroke::new(1.0, theme::divider()),
                StrokeKind::Inside,
            );
            icons::paint(
                ui,
                Icon::Plus,
                Rect::from_center_size(
                    Pos2::new(rect.left() + 16.0 + 10.0, rect.center().y),
                    Vec2::splat(20.0),
                ),
                theme::text_muted(),
            );
            truncate_text(
                ui,
                Pos2::new(rect.left() + 48.0, rect.center().y - 8.5),
                &crate::i18n::tr("AddException", "ChannelAddException"),
                14.0,
                theme::text_primary(),
                (rect.width() - 80.0).max(40.0),
            );
            icons::paint(
                ui,
                Icon::ChevronRight,
                Rect::from_center_size(
                    Pos2::new(rect.right() - 24.0, rect.center().y),
                    Vec2::splat(16.0),
                ),
                theme::text_faint(),
            );
            ui.add_space(20.0);
        }
        // 受限成员列表数据（chatMember + 限制人 / 时间）GroupEditData 未提供。
        app_card(ui, |ui| {
            empty_hint(
                ui,
                &crate::i18n::tr_owned("own.profile.no_restricted_members"),
            );
        });
    }
    if data.loading {
        ui.add_space(24.0);
        loading_skeleton(ui, 4, false);
    }
}

/// 近期操作页：简化事件列表（36 头像 + 时间 / 操作者 + 动作文案），
/// 空态按 py-12 居中标题 + 说明渲染。
pub(super) fn event_log_page(ui: &mut Ui, data: &GroupEditData, out: &mut GroupEditOutcome) {
    if data.loading {
        loading_skeleton(ui, 7, false);
        return;
    }
    if data.event_log.is_empty() {
        ui.add_space(48.0);
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
        let title = crate::i18n::tr_owned("own.profile.no_recent_actions");
        let g =
            ui.painter()
                .layout_no_wrap(title, FontId::proportional(14.0), theme::text_primary());
        ui.painter().galley(
            Pos2::new(rect.center().x - g.size().x * 0.5, rect.top()),
            g,
            theme::text_primary(),
        );
        ui.add_space(6.0);
        let hint = crate::i18n::tr_owned("own.profile.recent_group_management_actions_will_appear_here");
        let hg = ui
            .painter()
            .layout_no_wrap(hint, FontId::proportional(12.0), theme::text_faint());
        let (hrect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
        ui.painter().galley(
            Pos2::new(hrect.center().x - hg.size().x * 0.5, hrect.top()),
            hg,
            theme::text_faint(),
        );
        ui.add_space(48.0);
        let _ = out;
        return;
    }
    app_card(ui, |ui| {
        for (index, item) in data.event_log.iter().enumerate() {
            if index > 0 {
                row_divider(ui);
            }
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::click());
            if resp.hovered() {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(8), theme::list_hover());
            }
            let avatar = Rect::from_center_size(
                Pos2::new(rect.left() + 16.0 + 18.0, rect.center().y),
                Vec2::splat(36.0),
            );
            crate::ui::components::avatars::paint(
                ui,
                avatar,
                &item.actor,
                theme::avatar_color_index(&item.actor) as u8,
                item.photo.as_ref(),
                100,
                false,
                crate::tdlib::queue::Priority::Low,
            );
            let text_x = avatar.right() + 12.0;
            let text_w = (rect.right() - 16.0 - text_x).max(40.0);
            truncate_text(
                ui,
                Pos2::new(text_x, rect.top() + 10.0),
                &format!("{} · {}", item.time, item.actor),
                13.0,
                theme::text_muted(),
                text_w,
            );
            truncate_text(
                ui,
                Pos2::new(text_x, rect.top() + 30.0),
                &item.action,
                14.0,
                theme::text_primary(),
                text_w,
            );
        }
    });
    let _ = out;
}
