//! 资料页「成员 / 共同群组」列表：60 高行、40 圆形头像、名字 14 与状态 12、悬停底色。

use eframe::egui::{Align2, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::store::profile::{GroupRow, MemberRow, ProfileTabKey};
use crate::theme;
use crate::ui::pages::profile::{ProfileOutcome, ProfileUiAction};

use super::common::{row_hover_rect, truncated, truncated_bold};

/// 成员（群组）：行 60（py 10 + 40 头像）、圆角 12、hover 底色；
/// 40 圆形头像 + 名字 14 / 状态 12。无数据时是唯一有空态文案的 tab。
pub(super) fn member_list(
    ui: &mut Ui,
    items: &[MemberRow],
    tab: ProfileTabKey,
    out: &mut ProfileOutcome,
) {
    ui.add_space(16.0); // py-4

    if items.is_empty() {
        // text-center text-sm text-gray-400 py-6
        ui.add_space(24.0);
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            crate::i18n::tr_owned("own.profile.o_members_yet_d14b5cff"),
            FontId::proportional(14.0),
            theme::text_faint(),
        );
        return;
    }

    let width = ui.available_width();
    const PAD: f32 = 12.0; // px-3
    for (index, member) in items.iter().enumerate() {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 60.0), Sense::click());
        // 离屏行不绘制（高度已占位）：成员 / 共同群组可能上百行。
        if !ui.is_rect_visible(rect) {
            continue;
        }
        if resp.hovered() {
            row_hover_rect(ui, rect, 12.0);
        }
        let avatar_rect = Rect::from_center_size(
            Pos2::new(rect.left() + PAD + 20.0, rect.center().y),
            Vec2::splat(40.0),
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

        let text_x = avatar_rect.right() + 12.0; // gap-3
        let text_max = (rect.right() - PAD - text_x).max(24.0);
        // 名字 `text-sm font-semibold`。
        truncated_bold(
            ui,
            Pos2::new(text_x, rect.top() + 11.0),
            &member.name,
            14.0,
            theme::text_primary(),
            text_max,
        );
        truncated(
            ui,
            Pos2::new(text_x, rect.top() + 33.0), // mt-0.5
            &member.status,
            12.0,
            theme::text_faint(),
            text_max,
        );
        if resp.clicked() {
            // 点击成员打开其资料页；示例数据没有 user id 时退回打开共享条目。
            if let Some(user_id) = member.user_id {
                out.push(ProfileUiAction::OpenUserProfile(user_id));
            } else {
                out.push(ProfileUiAction::OpenSharedItem { tab, index });
            }
        }
    }
    ui.add_space(16.0); // 区块 py-4 的下 16
}

/// 共同群组：行几何同成员（60 高 / 圆角 12 / 40 头像 / 名字 14），只有名字。
pub(super) fn group_list(
    ui: &mut Ui,
    items: &[GroupRow],
    tab: ProfileTabKey,
    out: &mut ProfileOutcome,
) {
    if items.is_empty() {
        return;
    }
    ui.add_space(16.0); // py-4

    let width = ui.available_width();
    const PAD: f32 = 12.0;
    for (index, group) in items.iter().enumerate() {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 60.0), Sense::click());
        // 离屏行不绘制（高度已占位）：成员 / 共同群组可能上百行。
        if !ui.is_rect_visible(rect) {
            continue;
        }
        if resp.hovered() {
            row_hover_rect(ui, rect, 12.0);
        }
        let avatar_rect = Rect::from_center_size(
            Pos2::new(rect.left() + PAD + 20.0, rect.center().y),
            Vec2::splat(40.0),
        );
        crate::ui::components::avatars::paint(
            ui,
            avatar_rect,
            &group.title,
            group.accent,
            group.photo.as_ref(),
            100,
            false,
            crate::tdlib::queue::Priority::Low,
        );

        let text_x = avatar_rect.right() + 12.0;
        let text_max = (rect.right() - PAD - text_x).max(24.0);
        // 共同群组名 `text-sm font-semibold`。
        truncated_bold(
            ui,
            Pos2::new(text_x, rect.center().y - 8.5),
            &group.title,
            14.0,
            theme::text_primary(),
            text_max,
        );
        if resp.clicked() {
            match group.chat_id {
                // 共同群组行打开该群的资料页（chat-profile）。
                Some(chat_id) => out.push(ProfileUiAction::OpenChatProfile(chat_id)),
                None => out.push(ProfileUiAction::OpenSharedItem { tab, index }),
            }
        }
    }
    ui.add_space(16.0); // 区块 py-4 的下 16
}
