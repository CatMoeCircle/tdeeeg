//! 主编辑页的分区渲染：hero 卡片、聊天设置分区、管理分区、退出 / 删除卡片。
//!
//! - hero：rounded-xl + p-4 + flex gap-6，左列 80 头像 + 28 高实心按钮，右列 space-y-3；
//! - 行：px-4 py-3 + 图标 20 灰 + 标题 14 + 右值 12 + chevron 16（见 prims）。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, Sense, Ui, Vec2,
};

use super::page::{
    auto_translate_locked, leave_or_delete_label, shows_appearance, shows_auto_translate,
    shows_blacklist, shows_boost, shows_direct_messages, shows_discussion_row, shows_event_log,
    shows_history_row, shows_invite_links, shows_linked_channel_row, shows_permissions,
    shows_stats, shows_topics, shows_type_row, type_summary,
};
use super::prims::{
    app_card, card_pad, danger_row, fade, label_text, multiline_field, nav_row, paint_pill,
    row_divider, single_field, switch_row, truncate_text,
};
use super::state::{GroupConfirm, GroupEditAction, GroupEditOutcome, GroupEditState};
use super::types::{GroupEditData, GroupEditPage, TITLE_MAX};

/// 顶部信息卡（rounded-xl border p-4 flex gap-6）：
/// 左列 80 头像 + gap-3 的「设置照片」实心按钮；
/// 右列 space-y-3 两组字段（label 12 + mt-1 4 + 输入 38；简介 textarea 88 + 计数 16）。
pub(super) fn hero_card(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    card_pad(ui, Margin::same(16), |ui| {
        // 右列高度：16 + 4 + 38 + 12 + 16 + 4 + 88 + 4 + 16 = 198。
        let right_h = 198.0;
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), right_h), Sense::hover());
        let title_label = if data.kind.is_channel() {
            crate::i18n::tr(
                "lng_dlg_new_channel_name",
                "EnterChannelName",
            )
        } else {
            crate::i18n::tr("lng_dlg_new_group_name", "GroupName")
        };
        // 左列：头像 80 + gap-3 12 + 按钮 28。
        let photo_label = crate::i18n::tr("lng_profile_set_photo_button", "设置照片");
        let pg = ui.painter().layout_no_wrap(
            photo_label.clone(),
            FontId::proportional(12.0),
            theme::on_brand(),
        );
        let button_w = pg.size().x + 24.0;
        let left_w = 80.0_f32.max(button_w);
        let avatar = Rect::from_min_size(rect.min, Vec2::splat(80.0));
        crate::ui::components::avatars::paint(
            ui,
            avatar,
            &data.title,
            theme::avatar_color_index(&data.title) as u8,
            data.photo.as_ref(),
            100,
            false,
            crate::tdlib::queue::Priority::Low,
        );
        // 「设置照片」按钮：px-3 py-1.5 rounded-lg bg-blue-500 text-white text-xs font-medium。
        let button = Rect::from_min_size(
            Pos2::new(
                rect.left() + (80.0 - button_w) * 0.5,
                rect.top() + 80.0 + 12.0,
            ),
            Vec2::new(button_w, 28.0),
        );
        let resp = ui.interact(
            button,
            ui.scope_id().with("group_edit_photo"),
            if data.can_change_info {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        if data.can_change_info {
            let fill = if resp.hovered() {
                theme::brand_hover()
            } else {
                theme::brand()
            };
            ui.painter()
                .rect_filled(button, CornerRadius::same(8), fill);
            ui.painter().galley(
                Pos2::new(
                    button.center().x - pg.size().x * 0.5,
                    button.center().y - pg.size().y * 0.5,
                ),
                pg,
                theme::on_brand(),
            );
            if resp.clicked() {
                out.push(GroupEditAction::OpenPhotoEditor);
            }
        } else {
            ui.painter()
                .rect_filled(button, CornerRadius::same(8), fade(theme::brand(), 0.4));
        }
        // 右列：x = 头像列宽 + gap-6 24。
        let right = Rect::from_min_max(
            Pos2::new(rect.left() + left_w + 24.0, rect.top()),
            Pos2::new(rect.right(), rect.bottom()),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(right)
                .layout(Layout::top_down(Align::Min)),
        );
        label_text(&mut child, &title_label);
        child.add_space(4.0); // mt-1
        let (title_field, _) =
            child.allocate_exact_size(Vec2::new(right.width(), 38.0), Sense::hover());
        single_field(
            &mut child,
            title_field,
            &title_label,
            &mut state.title,
            data.can_change_info,
        );
        if state.title.chars().count() > TITLE_MAX {
            state.title = state.title.chars().take(TITLE_MAX).collect();
        }
        child.add_space(12.0); // space-y-3
        label_text(
            &mut child,
            &crate::i18n::tr("lng_info_bio_label", "DescriptionPlaceholder"),
        );
        child.add_space(4.0);
        let (about_field, _) =
            child.allocate_exact_size(Vec2::new(right.width(), 88.0), Sense::hover());
        multiline_field(
            &mut child,
            about_field,
            &crate::i18n::tr_owned("own.web.groupedit_aboutplaceholder_b838e92b"),
            &mut state.about,
            data.can_change_info,
        );
        let about_max = data.about_max.max(1);
        if state.about.chars().count() > about_max {
            state.about = state.about.chars().take(about_max).collect();
        }
        child.add_space(4.0); // mt-1
        let (counter_rect, _) =
            child.allocate_exact_size(Vec2::new(right.width(), 16.0), Sense::hover());
        // 计数 text-right text-xs text-gray-400。
        let counter = format!("{} / {}", state.about.chars().count(), about_max);
        let g =
            ui.painter()
                .layout_no_wrap(counter, FontId::proportional(12.0), theme::text_faint());
        let w = g.size().x;
        ui.painter().galley(
            Pos2::new(counter_rect.right() - w, counter_rect.top()),
            g,
            theme::text_faint(),
        );
    });
}

/// 「聊天设置」卡片（第 1 组，逐行按规则显隐）。
pub(super) fn settings_section(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    app_card(ui, |ui| {
        let mut first = true;
        let mut row = |ui: &mut Ui| {
            if !first {
                row_divider(ui);
            }
            first = false;
        };
        if shows_type_row(data) {
            row(ui);
            let title = if data.kind.is_channel() {
                crate::i18n::tr("lng_manage_peer_channel_type", "ChannelType")
            } else {
                crate::i18n::tr("lng_manage_peer_group_type", "GroupType")
            };
            let value = type_summary(data);
            if nav_row(
                ui,
                if data.kind.is_channel() {
                    Icon::Megaphone
                } else {
                    Icon::Users
                },
                &title,
                None,
                Some(&value),
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Type));
            }
        }
        if shows_discussion_row(data) {
            row(ui);
            if nav_row(
                ui,
                Icon::MessageSquare,
                &crate::i18n::tr("lng_manage_discussion_group", "Discussion"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::LinkedChat));
            }
        }
        if shows_appearance(data) {
            row(ui);
            if nav_row(
                ui,
                Icon::Palette,
                &crate::i18n::tr("lng_edit_channel_color", "更改颜色"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Appearance));
            }
        }
        if shows_auto_translate(data) {
            row(ui);
            auto_translate_row(ui, data, state, out);
        }
        if shows_direct_messages(data) {
            row(ui);
            if nav_row(
                ui,
                Icon::Mail,
                &crate::i18n::tr("lng_profile_direct_messages", "MonoforumMessages"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::DirectMessages));
            }
        }
        if shows_linked_channel_row(data) {
            row(ui);
            if nav_row(
                ui,
                Icon::MessageSquare,
                &crate::i18n::tr_owned("LinkedChannel"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::LinkedChat));
            }
        }
        if shows_topics(data) {
            row(ui);
            if nav_row(
                ui,
                Icon::List,
                &crate::i18n::tr("lng_edit_topics_enable", "Topics"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Topics));
            }
        }
        if shows_history_row(data) {
            row(ui);
            let mut value = state.history_visible;
            // 开关只记录草稿，点页头保存时统一提交（不在这里发请求）。
            if switch_row(
                ui,
                Icon::Eye,
                &crate::i18n::tr("lng_manage_history_visibility_title", "新成员可见历史"),
                None,
                false,
                &mut value,
            ) {
                state.history_visible = value;
            }
        }
        if shows_invite_links(data) {
            row(ui);
            let badge = (data.invite_links_count > 0).then(|| data.invite_links_count.to_string());
            if nav_row(
                ui,
                Icon::Link2,
                &crate::i18n::tr(
                    "lng_manage_peer_invite_links",
                    "InviteLink",
                ),
                None,
                badge.as_deref(),
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::InviteLinks));
            }
        }
    });
}

/// 自动翻译行（频道专属行）：
/// 图标 20 + 标题 14 +（未达 Boost 等级时）锁 14 + 琥珀药丸，否则右侧开关 36x20。
pub(super) fn auto_translate_row(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let title = crate::i18n::tr("lng_edit_autotranslate", "ChannelAutotranslation");
    let locked = auto_translate_locked(data);
    let disabled = !data.can_change_info;
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 44.0),
        if locked || disabled {
            Sense::hover()
        } else {
            Sense::click()
        },
    );
    let cy = rect.center().y;
    if resp.hovered() && !locked && !disabled {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(super::prims::CARD_RADIUS),
            super::prims::row_hover(),
        );
    }
    let opacity = if disabled { 0.5 } else { 1.0 };
    let mut x = rect.left() + super::prims::ROW_PX;
    icons::paint(
        ui,
        Icon::Languages,
        Rect::from_center_size(
            Pos2::new(x + super::prims::ROW_ICON * 0.5, cy),
            Vec2::splat(super::prims::ROW_ICON),
        ),
        fade(theme::text_faint(), opacity),
    );
    x += super::prims::ROW_ICON + 12.0;
    let right = rect.right() - super::prims::ROW_PX;
    if locked {
        let pill = format!(
            "{} {}",
            crate::i18n::tr("Boosts", "Boost"),
            data.min_auto_translate_level
        );
        let pill_bg = Color32::from_rgba_unmultiplied(0xf5, 0x9e, 0x0b, 26);
        let pill_fg = if theme::is_dark() {
            Color32::from_rgb(0xfb, 0xbf, 0x24)
        } else {
            Color32::from_rgb(0xd9, 0x77, 0x06)
        };
        let pill_left = paint_pill(ui, right, cy, &pill, pill_bg, pill_fg);
        icons::paint(
            ui,
            Icon::Lock,
            Rect::from_center_size(Pos2::new(pill_left - 6.0 - 7.0, cy), Vec2::splat(14.0)),
            theme::text_faint(),
        );
        truncate_text(
            ui,
            Pos2::new(x, cy - 10.0),
            &title,
            14.0,
            theme::text_primary(),
            (pill_left - 12.0 - 14.0 - x).max(40.0),
        );
        return;
    }
    let mut value = state.auto_translate;
    let switch_left = right - 36.0;
    let switch_rect = Rect::from_min_size(Pos2::new(switch_left, cy - 10.0), Vec2::new(36.0, 20.0));
    kit::paint_switch(ui, switch_rect, value, opacity);
    truncate_text(
        ui,
        Pos2::new(x, cy - 10.0),
        &title,
        14.0,
        fade(theme::text_primary(), opacity),
        (switch_left - 12.0 - x).max(40.0),
    );
    if !disabled && resp.clicked() {
        value = !value;
        state.auto_translate = value;
        out.push(GroupEditAction::SetAutoTranslate(value));
    }
}

/// 「管理」卡片（第 2 组）。
pub(super) fn management_section(
    ui: &mut Ui,
    data: &GroupEditData,
    _state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    app_card(ui, |ui| {
        let mut first = true;
        let mut row = |ui: &mut Ui| {
            if !first {
                row_divider(ui);
            }
            first = false;
        };
        row(ui);
        if nav_row(
            ui,
            Icon::Smile,
            &crate::i18n::tr("lng_manage_peer_reactions", "ReactionsByEmotionChartTitle"),
            None,
            None,
            true,
        ) {
            out.push(GroupEditAction::Open(GroupEditPage::Reactions));
        }
        if shows_permissions(data) {
            row(ui);
            if nav_row(
                ui,
                Icon::Shield,
                &crate::i18n::tr("lng_manage_peer_permissions", "ChannelPermissions"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Permissions));
            }
        }
        row(ui);
        if nav_row(
            ui,
            Icon::BadgeCheck,
            &crate::i18n::tr(
                "lng_manage_peer_administrators",
                "ChannelAdministrators",
            ),
            None,
            Some(&data.admin_count.to_string()),
            true,
        ) {
            out.push(GroupEditAction::Open(GroupEditPage::Admins));
        }
        row(ui);
        if nav_row(
            ui,
            Icon::Users,
            &if data.kind.is_channel() {
                crate::i18n::tr(
                    "lng_manage_peer_subscribers",
                    "ChannelSubscribers",
                )
            } else {
                crate::i18n::tr("lng_manage_peer_members", "ChannelMembers")
            },
            None,
            Some(&data.member_count.to_string()),
            true,
        ) {
            out.push(GroupEditAction::Open(GroupEditPage::Members));
        }
        if shows_stats(data) {
            row(ui);
            if nav_row(
                ui,
                Icon::LayoutGrid,
                &crate::i18n::tr_owned("Statistics"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Stats));
            }
        }
        if shows_blacklist(data) {
            row(ui);
            if nav_row(
                ui,
                Icon::Ban,
                &crate::i18n::tr("lng_manage_peer_banned_users", "被移除用户"),
                None,
                Some(&data.banned_count.to_string()),
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Blacklist));
            }
        }
        if shows_boost(data) {
            row(ui);
            if nav_row(
                ui,
                Icon::Star,
                &crate::i18n::tr_owned("Boosts"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::Boost));
            }
        }
        if shows_event_log(data) {
            row(ui);
            if nav_row(
                ui,
                Icon::Clock,
                &crate::i18n::tr("lng_manage_peer_recent_actions", "EventLog"),
                None,
                None,
                true,
            ) {
                out.push(GroupEditAction::Open(GroupEditPage::EventLog));
            }
        }
    });
}

/// 删除 / 退出按钮（第 3 组：创建者删除，其他退出；独立红色按钮，不套白卡）。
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
