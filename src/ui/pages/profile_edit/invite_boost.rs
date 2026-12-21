//! 邀请链接与群组 / 频道助推页面。

use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::tg_icons::{self, TgIcon};
use crate::ui::components::touch;
use crate::ui::components::widgets;
use eframe::egui::{
    Color32, CornerRadius, CursorIcon, FontId, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
    Vec2,
};

use super::dialogs::{confirm_dialog, invite_edit_dialog};
use super::motion::{self, LayoutClass};
use super::prims::{
    app_card, empty_hint, fade, loading_skeleton, page_hint, plain_pad, row_hover, row_hover_on,
    section_title, truncate_text,
};
use super::state::{GroupEditAction, GroupEditOutcome, GroupEditState};
use super::types::{GroupEditData, GroupInviteLinkRow};

const ROW_RADIUS: u8 = 12;
const BUTTON_H: f32 = 46.0;
const ACTION_H: f32 = 46.0;

#[derive(Clone, Copy)]
enum ButtonKind {
    Primary,
    Secondary,
}

struct LinkCard<'a> {
    invite_link: &'a str,
    name: &'a str,
    member_count: u32,
    is_expired: bool,
    expiration_text: &'a str,
    creates_join_request: bool,
    pending_join_request_count: u32,
    is_primary: bool,
    is_revoked: bool,
}

impl<'a> From<&'a GroupInviteLinkRow> for LinkCard<'a> {
    fn from(link: &'a GroupInviteLinkRow) -> Self {
        Self {
            invite_link: &link.invite_link,
            name: &link.name,
            member_count: link.member_count,
            is_expired: link.is_expired,
            expiration_text: &link.expiration_text,
            creates_join_request: link.creates_join_request,
            pending_join_request_count: link.pending_join_request_count,
            is_primary: link.is_primary,
            is_revoked: link.is_revoked,
        }
    }
}

/// 邀请链接页：主链接、活跃链接、已撤销链接分组展示。
pub(super) fn invite_links_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let compact = motion::layout_class(ui) == LayoutClass::Compact || ui.available_width() < 680.0;
    let touch_mode =
        state.touch_mode || motion::touch_target(ui.ctx(), ui) || touch::touch_in_frame(ui.ctx());

    let primary_rows: Vec<&GroupInviteLinkRow> = data
        .invite_links
        .iter()
        .filter(|link| link.is_primary)
        .collect();
    let active_rows: Vec<&GroupInviteLinkRow> = data
        .invite_links
        .iter()
        .filter(|link| !link.is_primary && !link.is_revoked)
        .collect();
    let revoked_rows: Vec<&GroupInviteLinkRow> = data
        .invite_links
        .iter()
        .filter(|link| link.is_revoked)
        .collect();

    let mut drew_any = false;

    if data.loading && data.invite_links.is_empty() {
        app_card(ui, |ui| loading_skeleton(ui, 5, false));
        drew_any = true;
    } else if let Some(error) = data
        .load_error
        .as_deref()
        .filter(|_| data.invite_links.is_empty())
    {
        invite_error_card(ui, error, out);
        drew_any = true;
    }

    if !primary_rows.is_empty() {
        ui.add_space(2.0);
        app_card(ui, |ui| {
            plain_pad(ui, Margin::symmetric(8, 8), |ui| {
                for link in &primary_rows {
                    draw_link_row(
                        ui,
                        LinkCard::from(*link),
                        Some(*link),
                        state,
                        out,
                        compact,
                        touch_mode,
                        true,
                    );
                    ui.add_space(4.0);
                }
            });
        });
        drew_any = true;
    } else if !data.invite_link.is_empty() && !data.loading && data.load_error.is_none() {
        let fallback = LinkCard {
            invite_link: &data.invite_link,
            name: "",
            member_count: 0,
            is_expired: false,
            expiration_text: "",
            creates_join_request: false,
            pending_join_request_count: 0,
            is_primary: true,
            is_revoked: false,
        };
        app_card(ui, |ui| {
            plain_pad(ui, Margin::symmetric(8, 8), |ui| {
                draw_link_row(ui, fallback, None, state, out, compact, touch_mode, true);
            });
        });
        drew_any = true;
    }

    if !active_rows.is_empty() {
        if drew_any {
            ui.add_space(18.0);
        }
        section_title(ui, "InviteLinks");
        app_card(ui, |ui| {
            plain_pad(ui, Margin::symmetric(8, 8), |ui| {
                for (index, link) in active_rows.iter().enumerate() {
                    if index > 0 {
                        ui.add_space(4.0);
                    }
                    draw_link_row(
                        ui,
                        LinkCard::from(*link),
                        Some(*link),
                        state,
                        out,
                        compact,
                        touch_mode,
                        false,
                    );
                }
            });
        });
        drew_any = true;
    }

    if !revoked_rows.is_empty() {
        if drew_any {
            ui.add_space(18.0);
        }
        section_title(ui, "RevokedLinks");
        app_card(ui, |ui| {
            plain_pad(ui, Margin::symmetric(8, 8), |ui| {
                for (index, link) in revoked_rows.iter().enumerate() {
                    if index > 0 {
                        ui.add_space(4.0);
                    }
                    draw_link_row(
                        ui,
                        LinkCard::from(*link),
                        Some(*link),
                        state,
                        out,
                        compact,
                        touch_mode,
                        false,
                    );
                }
            });
        });
        drew_any = true;
    }

    if !drew_any && !data.loading {
        app_card(ui, |ui| {
            empty_hint(ui, &crate::i18n::tr("NoResult", "No Result"));
        });
    }

    invite_edit_dialog(ui, state, out);
    confirm_dialog(ui, data, state, out);
}

fn invite_error_card(ui: &mut Ui, error: &str, out: &mut GroupEditOutcome) {
    app_card(ui, |ui| {
        plain_pad(ui, Margin::symmetric(16, 14), |ui| {
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 48.0), Sense::hover());
            let center = Pos2::new(rect.left() + 20.0, rect.center().y);
            ui.painter().circle_filled(
                center,
                19.0,
                theme::blend(theme::card_bg(), theme::error(), 0.14),
            );
            icons::paint(
                ui,
                Icon::AlertTriangle,
                Rect::from_center_size(center, Vec2::splat(19.0)),
                theme::error(),
            );
            let message = crate::i18n::tr_owned(error);
            let button_label = crate::i18n::tr("Retry", "Retry");
            let button_w = measure_button(ui, &button_label, Some(Icon::RefreshCw)).x;
            let text_x = center.x + 30.0;
            let text_w = (rect.right() - button_w - 12.0 - text_x).max(40.0);
            truncate_text(
                ui,
                Pos2::new(text_x, rect.center().y - 9.0),
                &message,
                14.0,
                theme::error(),
                text_w,
            );
            let button_rect = Rect::from_center_size(
                Pos2::new(rect.right() - button_w * 0.5, rect.center().y),
                Vec2::new(button_w, 38.0),
            );
            if draw_button(
                ui,
                button_rect,
                "invite_retry",
                &button_label,
                Some(Icon::RefreshCw),
                ButtonKind::Secondary,
                true,
            ) {
                out.push(GroupEditAction::Retry);
            }
        });
    });
}

fn draw_link_row(
    ui: &mut Ui,
    link: LinkCard<'_>,
    menu_link: Option<&GroupInviteLinkRow>,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
    compact: bool,
    touch_mode: bool,
    emphasized: bool,
) {
    let title = if !link.name.trim().is_empty() {
        link.name.trim().to_string()
    } else if link.is_primary {
        crate::i18n::tr("ChannelInviteLinkTitle", "Invite Link")
    } else if !link.invite_link.is_empty() {
        link.invite_link.to_string()
    } else {
        crate::i18n::tr("InviteLink", "Invite Link")
    };
    let show_link = !link.invite_link.is_empty() && link.invite_link != title;
    let entries = menu_link
        .map(super::menu::invite_entries)
        .unwrap_or_default();
    let has_menu = entries.len() > 1;
    let copy_label = crate::i18n::tr("Copy", "Copy");
    let copy_size = measure_button(ui, &copy_label, Some(Icon::Copy));

    let content_h = 12.0 + 20.0 + if show_link { 18.0 } else { 0.0 } + 7.0 + 22.0;
    let stack_actions = compact;
    let height = if stack_actions {
        content_h + 8.0 + ACTION_H + 12.0
    } else {
        (content_h + 12.0).max(78.0)
    };
    let width = ui.available_width();
    let (rect, row_resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());

    let hover = motion::hover_amount(ui.ctx(), &row_resp, true);
    let press = motion::press_amount(ui.ctx(), &row_resp, true);
    let base = if emphasized {
        theme::brand_softer()
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter().with_clip_rect(rect);
    if base.a() > 0 {
        painter.rect_filled(rect.shrink(2.0), CornerRadius::same(ROW_RADIUS), base);
    }
    if hover > 0.01 || press > 0.01 {
        let amount = hover.max(press * 0.72);
        painter.rect_filled(
            rect.shrink(2.0),
            CornerRadius::same(ROW_RADIUS),
            if base.a() > 0 {
                row_hover_on(base, amount)
            } else {
                fade(row_hover(), amount)
            },
        );
    }
    if row_resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Default);
    }

    let icon_badge = Rect::from_min_size(
        Pos2::new(rect.left() + 10.0, rect.top() + 12.0),
        Vec2::splat(42.0),
    );
    let icon_accent = if link.is_revoked || link.is_expired {
        theme::error()
    } else if link.is_primary {
        theme::brand()
    } else {
        theme::text_muted()
    };
    ui.painter().rect_filled(
        icon_badge,
        CornerRadius::same(12),
        theme::blend(theme::card_bg(), icon_accent, 0.14),
    );
    let icon = if link.is_revoked || link.is_expired {
        Icon::Ban
    } else if link.is_primary {
        Icon::Star
    } else {
        Icon::Link2
    };
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(icon_badge.center(), Vec2::splat(20.0)),
        icon_accent,
    );

    let stack_actions = stack_actions || width < 540.0;
    let action_area_w = copy_size.x + if has_menu { ACTION_H + 8.0 } else { 0.0 };
    let text_x = icon_badge.right() + 12.0;
    let text_right = if stack_actions {
        rect.right() - 12.0
    } else {
        rect.right() - 12.0 - action_area_w - 12.0
    };
    let text_w = (text_right - text_x).max(48.0);
    let top = rect.top() + 10.0;
    let mut y = top;
    truncate_text(
        ui,
        Pos2::new(text_x, y),
        &title,
        15.0,
        theme::text_primary(),
        text_w,
    );
    y += 20.0;
    if show_link {
        truncate_text(
            ui,
            Pos2::new(text_x, y + 1.0),
            link.invite_link,
            12.0,
            theme::text_muted(),
            text_w,
        );
        y += 18.0;
    }
    y += 7.0;
    draw_link_metadata(ui, Pos2::new(text_x, y), text_w, &link);

    let copy_clicked;
    let mut menu_request: Option<(Pos2, Option<Rect>, bool)> = None;
    if stack_actions {
        let gap = 8.0;
        let more_w = if has_menu { ACTION_H } else { 0.0 };
        let copy_w = (width - 20.0 - if has_menu { gap + more_w } else { 0.0 }).max(96.0);
        let button_y = rect.bottom() - 12.0 - ACTION_H;
        let copy_rect = Rect::from_min_size(
            Pos2::new(rect.left() + 10.0, button_y),
            Vec2::new(copy_w, ACTION_H),
        );
        copy_clicked = draw_button(
            ui,
            copy_rect,
            "invite_copy",
            &copy_label,
            Some(Icon::Copy),
            if emphasized {
                ButtonKind::Primary
            } else {
                ButtonKind::Secondary
            },
            !link.invite_link.is_empty(),
        );
        if has_menu {
            let more_rect = Rect::from_min_size(
                Pos2::new(copy_rect.right() + gap, button_y),
                Vec2::splat(ACTION_H),
            );
            if draw_icon_button(ui, more_rect, "invite_more", Icon::MoreHorizontal) {
                menu_request = Some((more_rect.center(), Some(more_rect), touch_mode || compact));
            }
        }
    } else {
        let button_y = rect.center().y - ACTION_H * 0.5;
        let more_w = if has_menu { ACTION_H } else { 0.0 };
        let group_w = copy_size.x + if has_menu { 8.0 + more_w } else { 0.0 };
        let start_x = rect.right() - 10.0 - group_w;
        let copy_rect = Rect::from_min_size(
            Pos2::new(start_x, button_y),
            Vec2::new(copy_size.x, ACTION_H),
        );
        copy_clicked = draw_button(
            ui,
            copy_rect,
            "invite_copy",
            &copy_label,
            Some(Icon::Copy),
            if emphasized {
                ButtonKind::Primary
            } else {
                ButtonKind::Secondary
            },
            !link.invite_link.is_empty(),
        );
        if has_menu {
            let more_rect = Rect::from_min_size(
                Pos2::new(copy_rect.right() + 8.0, button_y),
                Vec2::splat(ACTION_H),
            );
            if draw_icon_button(ui, more_rect, "invite_more", Icon::MoreHorizontal) {
                menu_request = Some((more_rect.center(), Some(more_rect), touch_mode));
            }
        }
    }

    if copy_clicked {
        out.push(GroupEditAction::Copy(link.invite_link.to_string()));
    } else if menu_request.is_none() && !entries.is_empty() {
        if let Some(position) = touch::secondary_or_long_press(ui.ctx(), &row_resp) {
            menu_request = Some((
                position,
                None,
                touch_mode || touch::touch_in_frame(ui.ctx()),
            ));
        }
    }
    if let Some((position, anchor, is_touch)) = menu_request {
        super::menu::request_at(state, position, anchor, is_touch, entries);
    }
}

fn draw_link_metadata(ui: &Ui, pos: Pos2, max_w: f32, link: &LinkCard<'_>) {
    let members = crate::i18n::tr_named(
        "own.profile.count_members",
        &[("count", &link.member_count.to_string())],
    );
    let mut x = pos.x;
    let right = pos.x + max_w;
    let members_g = ui.painter().layout_no_wrap(
        members.clone(),
        FontId::proportional(12.0),
        theme::text_faint(),
    );
    ui.painter()
        .galley(pos, members_g.clone(), theme::text_faint());
    x += members_g.size().x + 9.0;

    let mut badges: Vec<(String, Color32)> = Vec::new();
    if link.pending_join_request_count > 0 {
        badges.push((
            crate::i18n::tr_plural(
                "JoinRequests",
                "{0} join requests",
                i64::from(link.pending_join_request_count),
            ),
            theme::warning(),
        ));
    }
    if link.is_revoked {
        badges.push((crate::i18n::tr("Revoked", "Revoked"), theme::error()));
    } else if link.is_expired {
        badges.push((crate::i18n::tr_owned("own.common.expired"), theme::error()));
    }
    if link.creates_join_request {
        badges.push((
            crate::i18n::tr_owned("own.common.approval_required"),
            theme::warning(),
        ));
    }

    let expiration = if !link.is_revoked && !link.is_expired {
        link.expiration_text.trim()
    } else {
        ""
    };
    if !expiration.is_empty() {
        let dot_x = x - 5.0;
        ui.painter()
            .circle_filled(Pos2::new(dot_x, pos.y + 8.0), 1.5, theme::text_faint());
        let badge_reserve = badges
            .first()
            .map(|(label, _)| badge_width(ui, label) + 8.0)
            .unwrap_or(0.0);
        let available = (right - x - badge_reserve).max(0.0);
        if available >= 28.0 {
            let g = ui.painter().layout_no_wrap(
                expiration.to_string(),
                FontId::proportional(12.0),
                theme::text_faint(),
            );
            let expiration_w = g.size().x;
            if expiration_w <= available {
                ui.painter().galley(pos2(x, pos.y), g, theme::text_faint());
                x += expiration_w + 8.0;
            }
        }
    }
    for (label, color) in badges {
        let width = badge_width(ui, &label);
        if x + width > right + 2.0 {
            break;
        }
        paint_compact_badge(ui, Pos2::new(x, pos.y + 8.0), &label, color);
        x += width + 6.0;
    }
}

fn pos2(x: f32, y: f32) -> Pos2 {
    Pos2::new(x, y)
}

fn badge_width(ui: &Ui, label: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(
            label.to_string(),
            theme::medium_font(10.5),
            theme::text_primary(),
        )
        .size()
        .x
        + 16.0
}

fn paint_compact_badge(ui: &Ui, left_center: Pos2, label: &str, color: Color32) {
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), theme::medium_font(10.5), color);
    let width = g.size().x + 16.0;
    let rect = Rect::from_center_size(
        Pos2::new(left_center.x + width * 0.5, left_center.y),
        Vec2::new(width, 20.0),
    );
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(10),
        theme::blend(theme::card_bg(), color, 0.14),
    );
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        color,
    );
}

fn measure_button(ui: &Ui, label: &str, icon: Option<Icon>) -> Vec2 {
    let g = ui.painter().layout_no_wrap(
        label.to_string(),
        theme::medium_font(14.0),
        theme::text_primary(),
    );
    let icon_w = if icon.is_some() { 17.0 + 7.0 } else { 0.0 };
    Vec2::new((g.size().x + icon_w + 28.0).max(76.0), BUTTON_H)
}

fn draw_button(
    ui: &Ui,
    rect: Rect,
    id: &str,
    label: &str,
    icon: Option<Icon>,
    kind: ButtonKind,
    enabled: bool,
) -> bool {
    let resp = ui.interact(
        rect,
        ui.make_persistent_id((
            "profile_edit_button",
            id,
            rect.min.x as i32,
            rect.min.y as i32,
        )),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = motion::hover_amount(ui.ctx(), &resp, enabled);
    let press = motion::press_amount(ui.ctx(), &resp, enabled);
    let opacity = if enabled { 1.0 } else { 0.42 };
    let (fill, border, ink, icon_ink) = match kind {
        ButtonKind::Primary => {
            let base = if press > 0.02 {
                theme::brand_hover()
            } else {
                theme::blend(theme::brand(), theme::brand_hover(), hover)
            };
            (
                base,
                theme::brand_hover(),
                theme::on_brand(),
                theme::on_brand(),
            )
        }
        ButtonKind::Secondary => (
            theme::blend(theme::card_bg(), theme::text_primary(), 0.05 + hover * 0.05),
            theme::divider(),
            theme::brand(),
            theme::brand(),
        ),
    };
    let paint_rect = Rect::from_center_size(rect.center(), rect.size() * (1.0 - press * 0.012));
    ui.painter()
        .rect_filled(paint_rect, CornerRadius::same(12), fade(fill, opacity));
    ui.painter().rect_stroke(
        paint_rect,
        CornerRadius::same(12),
        Stroke::new(1.0, fade(border, opacity)),
        StrokeKind::Inside,
    );
    let g = ui.painter().layout_no_wrap(
        label.to_string(),
        theme::medium_font(14.0),
        fade(ink, opacity),
    );
    let icon_w = if icon.is_some() { 17.0 + 7.0 } else { 0.0 };
    let content_w = icon_w + g.size().x;
    let start_x = paint_rect.center().x - content_w * 0.5;
    if let Some(icon) = icon {
        icons::paint(
            ui,
            icon,
            Rect::from_center_size(
                Pos2::new(start_x + 8.5, paint_rect.center().y),
                Vec2::splat(17.0),
            ),
            fade(icon_ink, opacity),
        );
    }
    ui.painter().galley(
        Pos2::new(start_x + icon_w, paint_rect.center().y - g.size().y * 0.5),
        g,
        fade(ink, opacity),
    );
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    enabled && resp.clicked()
}

fn draw_icon_button(ui: &Ui, rect: Rect, id: &str, icon: Icon) -> bool {
    let resp = ui.interact(
        rect,
        ui.make_persistent_id((
            "profile_edit_icon_button",
            id,
            rect.min.x as i32,
            rect.min.y as i32,
        )),
        Sense::click(),
    );
    let hover = motion::hover_amount(ui.ctx(), &resp, true);
    let press = motion::press_amount(ui.ctx(), &resp, true);
    let fill = theme::blend(
        theme::card_bg(),
        theme::text_primary(),
        0.05 + hover.max(press) * 0.05,
    );
    ui.painter()
        .rect_filled(rect.shrink(1.0), CornerRadius::same(12), fill);
    ui.painter().rect_stroke(
        rect.shrink(1.0),
        CornerRadius::same(12),
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(20.0)),
        theme::text_muted(),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// 助推页：等级进度、分享链接、下一等级权益与助推者列表。
pub(super) fn boost_page(ui: &mut Ui, data: &GroupEditData, out: &mut GroupEditOutcome) {
    let compact = motion::layout_class(ui) == LayoutClass::Compact || ui.available_width() < 680.0;
    boost_hero(ui, data);
    ui.add_space(18.0);
    boost_link_section(ui, data, out, compact);
    boost_perks_section(ui, data);
    boosters_section(ui, data, out, compact);
}

fn boost_hero(ui: &mut Ui, data: &GroupEditData) {
    app_card(ui, |ui| {
        plain_pad(ui, Margin::symmetric(18, 18), |ui| {
            let width = ui.available_width();
            let (head, _) = ui.allocate_exact_size(Vec2::new(width, 64.0), Sense::hover());
            let badge = Rect::from_center_size(
                Pos2::new(head.left() + 31.0, head.center().y),
                Vec2::splat(62.0),
            );
            ui.painter().rect_filled(
                badge,
                CornerRadius::same(18),
                theme::blend(theme::card_bg(), theme::warning(), 0.16),
            );
            ui.painter().rect_stroke(
                badge,
                CornerRadius::same(18),
                Stroke::new(1.0, fade(theme::warning(), 0.24)),
                StrokeKind::Inside,
            );
            tg_icons::paint(
                ui,
                TgIcon::Boost,
                Rect::from_center_size(badge.center(), Vec2::splat(32.0)),
                theme::warning(),
            );
            let x = badge.right() + 14.0;
            let text_w = (head.right() - x).max(60.0);
            let level = crate::i18n::tr_named(
                "own.common.level_count",
                &[("count", &data.boost_level.to_string())],
            );
            truncate_text(
                ui,
                Pos2::new(x, head.top() + 9.0),
                &level,
                20.0,
                theme::text_primary(),
                text_w,
            );
            let count = crate::i18n::tr_named(
                "own.profile.count_boosts",
                &[("count", &data.boost_count.to_string())],
            );
            truncate_text(
                ui,
                Pos2::new(x, head.top() + 38.0),
                &count,
                12.5,
                theme::text_faint(),
                text_w,
            );

            ui.add_space(16.0);
            let target = data.boost_progress().clamp(0.0, 1.0);
            let seconds = motion::duration(ui.ctx(), 0.36);
            let progress = if seconds <= 0.0 {
                target
            } else {
                ui.ctx().animate_value_with_time(
                    ui.make_persistent_id("profile_edit_boost_progress"),
                    target,
                    seconds,
                )
            };
            let (bar, _) = ui.allocate_exact_size(Vec2::new(width, 10.0), Sense::hover());
            ui.painter()
                .rect_filled(bar, CornerRadius::same(5), theme::divider());
            if progress > 0.001 {
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        bar.min,
                        Vec2::new((bar.width() * progress).max(10.0), bar.height()),
                    ),
                    CornerRadius::same(5),
                    theme::warning(),
                );
            }
            ui.add_space(9.0);
            let caption = if data.next_level_boost_count == 0 {
                crate::i18n::tr_owned("own.common.maximum_level")
            } else {
                crate::i18n::tr_named(
                    "own.profile.count_more_boosts_to_the_next_level",
                    &[("count", &data.boost_missing().to_string())],
                )
            };
            truncate_text(
                ui,
                ui.cursor().min,
                &caption,
                12.0,
                theme::text_muted(),
                width,
            );
            ui.add_space(18.0);
        });
    });
}

fn boost_link_section(
    ui: &mut Ui,
    data: &GroupEditData,
    out: &mut GroupEditOutcome,
    compact: bool,
) {
    section_title(ui, "LinkForBoosting");
    app_card(ui, |ui| {
        plain_pad(ui, Margin::symmetric(18, 16), |ui| {
            let width = ui.available_width();
            let fallback_link;
            let link_text = if data.boost_link.is_empty() {
                fallback_link = if data.boost_link_loading {
                    crate::i18n::tr_owned("own.common.retrieving_boost_link")
                } else {
                    crate::i18n::tr_owned("own.common.no_boost_link_yet")
                };
                fallback_link.as_str()
            } else {
                data.boost_link.as_str()
            };
            let (link_row, _) = ui.allocate_exact_size(Vec2::new(width, 48.0), Sense::hover());
            let badge = Rect::from_center_size(
                Pos2::new(link_row.left() + 22.0, link_row.center().y),
                Vec2::splat(44.0),
            );
            ui.painter()
                .rect_filled(badge, CornerRadius::same(13), theme::brand_softer());
            icons::paint(
                ui,
                Icon::Link2,
                Rect::from_center_size(badge.center(), Vec2::splat(21.0)),
                theme::brand(),
            );
            let x = badge.right() + 12.0;
            truncate_text(
                ui,
                Pos2::new(x, link_row.center().y - 9.0),
                link_text,
                14.0,
                if data.boost_link.is_empty() {
                    theme::text_faint()
                } else {
                    theme::text_primary()
                },
                (link_row.right() - x).max(60.0),
            );

            ui.add_space(12.0);
            let copy_label = if data.boost_link_loading {
                crate::i18n::tr_owned("own.common.retrieving_boost_link")
            } else if data.boost_link.is_empty() {
                crate::i18n::tr_owned("own.common.get_link")
            } else {
                crate::i18n::tr("Copy", "Copy")
            };
            let copy_size = measure_button(ui, &copy_label, Some(Icon::Link2));
            let can_boost =
                data.is_premium && !data.boost_applied && data.boost_free_slots != Some(0);
            let boost_label = crate::i18n::tr("BoostLinkButton", "Boost");
            let boost_size = measure_button(ui, &boost_label, Some(Icon::ArrowUp));
            let total_w = copy_size.x + if can_boost { 10.0 + boost_size.x } else { 0.0 };
            let stack = compact || total_w > width;
            ui.spacing_mut().item_spacing.y = 8.0;
            if stack {
                let copy_rect = Rect::from_min_size(
                    Pos2::new(ui.cursor().min.x, ui.cursor().min.y),
                    Vec2::new(width, BUTTON_H),
                );
                ui.allocate_exact_size(Vec2::new(width, BUTTON_H), Sense::hover());
                if draw_button(
                    ui,
                    copy_rect,
                    "boost_copy_or_get",
                    &copy_label,
                    Some(Icon::Link2),
                    ButtonKind::Primary,
                    !data.boost_link_loading,
                ) {
                    out.push(GroupEditAction::CopyBoostLink);
                }
                if can_boost {
                    let y = ui.cursor().min.y;
                    let boost_rect = Rect::from_min_size(
                        Pos2::new(ui.cursor().min.x, y),
                        Vec2::new(width, BUTTON_H),
                    );
                    ui.allocate_exact_size(Vec2::new(width, BUTTON_H), Sense::hover());
                    if draw_button(
                        ui,
                        boost_rect,
                        "boost_use_slot",
                        &boost_label,
                        Some(Icon::ArrowUp),
                        ButtonKind::Secondary,
                        true,
                    ) {
                        out.push(GroupEditAction::BoostChat);
                    }
                }
            } else {
                let (row, _) = ui.allocate_exact_size(Vec2::new(width, BUTTON_H), Sense::hover());
                let copy_rect = Rect::from_min_size(row.min, Vec2::new(copy_size.x, BUTTON_H));
                if draw_button(
                    ui,
                    copy_rect,
                    "boost_copy_or_get",
                    &copy_label,
                    Some(Icon::Link2),
                    ButtonKind::Primary,
                    !data.boost_link_loading,
                ) {
                    out.push(GroupEditAction::CopyBoostLink);
                }
                if can_boost {
                    let boost_rect = Rect::from_min_size(
                        Pos2::new(copy_rect.right() + 10.0, row.top()),
                        Vec2::new(boost_size.x, BUTTON_H),
                    );
                    if draw_button(
                        ui,
                        boost_rect,
                        "boost_use_slot",
                        &boost_label,
                        Some(Icon::ArrowUp),
                        ButtonKind::Secondary,
                        true,
                    ) {
                        out.push(GroupEditAction::BoostChat);
                    }
                }
            }

            let status = if data.boost_applied {
                Some(crate::i18n::tr_owned(
                    "own.common.you_have_already_boosted_this_group_channel",
                ))
            } else if data.is_premium && data.boost_free_slots == Some(0) {
                Some(crate::i18n::tr_owned(
                    "own.common.no_available_boost_slots_your_premium_boost_slots_have_already_b",
                ))
            } else {
                None
            };
            if let Some(status) = status {
                ui.add_space(10.0);
                page_hint(ui, &status);
            }
        });
    });
}

fn boost_perks_section(ui: &mut Ui, data: &GroupEditData) {
    let Some((_, perks)) = data
        .boost_perks_by_level
        .iter()
        .find(|(level, _)| *level == data.boost_level + 1)
    else {
        return;
    };
    if perks.is_empty() {
        return;
    }
    ui.add_space(18.0);
    let title = crate::i18n::tr_named(
        "own.common.unlocks_at_level_level",
        &[("level", &(data.boost_level + 1).to_string())],
    );
    section_title(ui, &title);
    app_card(ui, |ui| {
        plain_pad(ui, Margin::symmetric(16, 8), |ui| {
            for (index, perk) in perks.iter().enumerate() {
                if index > 0 {
                    let (line, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
                    ui.painter().rect_filled(
                        Rect::from_min_max(Pos2::new(line.left() + 38.0, line.top()), line.max),
                        0.0,
                        fade(theme::divider(), 0.68),
                    );
                }
                let width = ui.available_width();
                let text_w = (width - 46.0).max(60.0);
                let galley = widgets::wrap_galley(ui, perk, 13.5, theme::text_primary(), text_w);
                let row_h = (galley.size().y + 22.0).max(48.0);
                let (row, _) = ui.allocate_exact_size(Vec2::new(width, row_h), Sense::hover());
                let badge = Rect::from_center_size(
                    Pos2::new(row.left() + 18.0, row.center().y),
                    Vec2::splat(32.0),
                );
                ui.painter().rect_filled(
                    badge,
                    CornerRadius::same(10),
                    theme::blend(theme::card_bg(), theme::warning(), 0.14),
                );
                icons::paint(
                    ui,
                    Icon::Check,
                    Rect::from_center_size(badge.center(), Vec2::splat(17.0)),
                    theme::warning(),
                );
                widgets::paint_wrapped(
                    ui,
                    Pos2::new(row.left() + 46.0, row.center().y - galley.size().y * 0.5),
                    &galley,
                    theme::text_primary(),
                );
            }
        });
    });
}

fn boosters_section(ui: &mut Ui, data: &GroupEditData, out: &mut GroupEditOutcome, compact: bool) {
    ui.add_space(18.0);
    let total = data.boosters_total_count.max(data.boosters.len() as u32);
    let title = crate::i18n::tr_named(
        "own.profile.boosters_count",
        &[("count", &total.to_string())],
    );
    section_title(ui, &title);
    if data.loading && data.boosters.is_empty() {
        app_card(ui, |ui| loading_skeleton(ui, 4, true));
        return;
    }
    if data.boosters.is_empty() {
        app_card(ui, |ui| {
            empty_hint(
                ui,
                &crate::i18n::tr("NoBoostersHint", "No users currently boost this chat"),
            );
        });
        return;
    }

    app_card(ui, |ui| {
        plain_pad(ui, Margin::symmetric(8, 8), |ui| {
            for (index, booster) in data.boosters.iter().enumerate() {
                if index > 0 {
                    ui.add_space(2.0);
                }
                let row_h = if compact { 72.0 } else { 68.0 };
                let (row, resp) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::hover());
                let hover = motion::hover_amount(ui.ctx(), &resp, true);
                if hover > 0.01 {
                    ui.painter().with_clip_rect(row).rect_filled(
                        row.shrink2(Vec2::new(2.0, 1.0)),
                        CornerRadius::same(ROW_RADIUS),
                        fade(row_hover(), hover),
                    );
                }
                let avatar = Rect::from_center_size(
                    Pos2::new(row.left() + 10.0 + 22.0, row.center().y),
                    Vec2::splat(44.0),
                );
                avatars::paint_account(
                    ui,
                    avatar,
                    &booster.name,
                    booster.accent,
                    booster.photo.as_ref(),
                    avatars::is_deleted_account_name(&booster.name),
                    100,
                    false,
                    crate::tdlib::queue::Priority::Low,
                );
                let mut tail = row.right() - 12.0;
                if booster.count > 1 {
                    let label = format!("×{}", booster.count);
                    let g = ui.painter().layout_no_wrap(
                        label,
                        theme::medium_font(11.0),
                        theme::warning(),
                    );
                    let width = g.size().x + 18.0;
                    let pill = Rect::from_center_size(
                        Pos2::new(tail - width * 0.5, row.center().y),
                        Vec2::new(width, 24.0),
                    );
                    ui.painter().rect_filled(
                        pill,
                        CornerRadius::same(12),
                        theme::blend(theme::card_bg(), theme::warning(), 0.15),
                    );
                    ui.painter().galley(
                        Pos2::new(
                            pill.center().x - g.size().x * 0.5,
                            pill.center().y - g.size().y * 0.5,
                        ),
                        g,
                        theme::warning(),
                    );
                    tail = pill.left() - 10.0;
                }
                let x = avatar.right() + 12.0;
                let text_w = (tail - x).max(48.0);
                truncate_text(
                    ui,
                    Pos2::new(x, row.center().y - 19.0),
                    &booster.name,
                    15.0,
                    theme::text_primary(),
                    text_w,
                );
                truncate_text(
                    ui,
                    Pos2::new(x, row.center().y + 4.0),
                    &booster.date,
                    12.0,
                    theme::text_faint(),
                    text_w,
                );
            }
        });
    });

    if !data.boosters_next_offset.is_empty() {
        ui.add_space(12.0);
        let label = if data.boosters_loading {
            crate::i18n::tr("Loading", "Loading")
        } else {
            crate::i18n::tr("ShowMore", "Show more")
        };
        let available = ui.available_width();
        let width = measure_button(ui, &label, None).x.min(available.max(1.0));
        let offset = ((available - width) * 0.5).max(0.0);
        ui.horizontal(|ui| {
            ui.add_space(offset);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, BUTTON_H), Sense::hover());
            if draw_button(
                ui,
                rect,
                "boost_load_more",
                &label,
                None,
                ButtonKind::Secondary,
                !data.boosters_loading,
            ) {
                out.push(GroupEditAction::LoadMoreBoosters);
            }
        });
    }
}
