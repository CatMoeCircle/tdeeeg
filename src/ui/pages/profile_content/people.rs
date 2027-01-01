//! 资料页「成员 / 共同群组」列表：60 高行、40 圆形头像、名字 14 与状态 12、悬停底色。

use eframe::egui::{Align2, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::store::member_tags::MemberTagRank;
use crate::store::profile::{GroupRow, MemberRow, ProfileTabKey};
use crate::theme;
use crate::ui::components::emoji::paint_cached;
use crate::ui::components::tg_icons;
use crate::ui::pages::profile::{ProfileOutcome, ProfileUiAction};

use super::common::{row_hover_rect, truncated, truncated_bold};

const EMOJI_SLOT: f32 = 22.0;
const TAG_GAP: f32 = 8.0;
const TAG_MAX: f32 = 120.0;

fn member_name_width(text_max: f32, chip_w: f32, has_emoji: bool) -> f32 {
    let emoji_slot = if has_emoji { EMOJI_SLOT } else { 0.0 };
    let tag_gap = if chip_w > 0.0 { TAG_GAP } else { 0.0 };
    (text_max - emoji_slot - tag_gap - chip_w).max(0.0)
}

fn member_tag_colors(rank: MemberTagRank) -> (eframe::egui::Color32, eframe::egui::Color32) {
    match rank {
        MemberTagRank::Owner => (theme::member_tag_owner_bg(), theme::member_tag_owner_text()),
        MemberTagRank::Admin => (theme::member_tag_admin_bg(), theme::member_tag_admin_text()),
        MemberTagRank::Member => (theme::member_tag_member_bg(), theme::member_tag_member()),
    }
}

fn member_tag_width(ui: &Ui, text: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        FontId::proportional(11.0),
        theme::text_primary(),
    );
    (galley.size().x + 12.0).clamp(22.0, TAG_MAX)
}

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
            crate::i18n::tr_owned("own.profile.no_members_yet"),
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
        let text_max = (rect.right() - PAD - text_x).max(0.0);
        let tag = member
            .member_tag
            .as_ref()
            .filter(|tag| !member.deleted && !tag.text.trim().is_empty());
        let chip_w = tag.map_or(0.0, |tag| member_tag_width(ui, &tag.text));
        let has_status = member.emoji_status.is_some() || member.premium;
        let name_max = member_name_width(text_max, chip_w, has_status);
        let name_rect = truncated_bold(
            ui,
            Pos2::new(text_x, rect.top() + 11.0),
            &member.name,
            14.0,
            theme::text_primary(),
            name_max,
        );
        if let Some(emoji_id) = member.emoji_status {
            let emoji_rect = Rect::from_center_size(
                Pos2::new(name_rect.right() + 13.0, rect.top() + 21.0),
                Vec2::splat(18.0),
            );
            if !paint_cached(ui, emoji_id, emoji_rect) {
                ui.painter()
                    .circle_filled(emoji_rect.center(), 9.0, theme::brand_softer());
            }
        } else if member.premium {
            let star_rect = Rect::from_center_size(
                Pos2::new(name_rect.right() + 13.0, rect.top() + 21.0),
                Vec2::splat(18.0),
            );
            tg_icons::paint(
                ui,
                tg_icons::TgIcon::Star,
                star_rect,
                theme::premium_star_blue(),
            );
        }
        if let Some(tag) = tag {
            let (bg, fg) = member_tag_colors(tag.rank);
            let tag_rect = Rect::from_min_size(
                Pos2::new(rect.right() - PAD - chip_w, rect.top() + 14.0),
                Vec2::new(chip_w, 20.0),
            );
            ui.painter()
                .rect_filled(tag_rect, eframe::egui::CornerRadius::same(10), bg);
            let galley = ui.painter().layout_job({
                let mut job = eframe::egui::text::LayoutJob::single_section(
                    tag.text.clone(),
                    eframe::egui::TextFormat {
                        font_id: FontId::proportional(11.0),
                        color: fg,
                        ..Default::default()
                    },
                );
                job.wrap.max_width = (chip_w - 12.0).max(0.0);
                job.wrap.max_rows = 1;
                job.wrap.break_anywhere = true;
                job.wrap.overflow_character = Some('…');
                job
            });
            ui.painter()
                .galley(tag_rect.center() - galley.size() * 0.5, galley, fg);
        }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_name_leaves_room_for_emoji_and_role_chip() {
        let text_max = 260.0;
        let chip_w = 66.0;
        let width = member_name_width(text_max, chip_w, true);
        assert!(width > 0.0);
        assert!(width + EMOJI_SLOT + TAG_GAP + chip_w <= text_max);
    }

    #[test]
    fn narrow_row_never_overlaps_reserved_slots() {
        assert_eq!(member_name_width(80.0, 110.0, true), 0.0);
        assert_eq!(member_name_width(260.0, 0.0, false), 260.0);
        assert_eq!(member_name_width(260.0, 0.0, true), 238.0);
    }
}
