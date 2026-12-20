//! 邀请链接页与群组助力（Boost）页。
//!
//! 包含 invite_links_page 与 boost_page。

use crate::theme;
use crate::ui::components::widgets;
use eframe::egui::{
    Color32, CornerRadius, FontId, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use super::dialogs::{confirm_dialog, invite_edit_dialog};
use super::prims::{
    app_card, card_pad, empty_hint, loading_skeleton, page_hint, paint_pill, plain_pad,
    row_divider, section_title, text_button, truncate_text,
};
use super::state::{GroupConfirm, GroupEditAction, GroupEditOutcome, GroupEditState};
use super::types::{GroupEditData, InviteLinkDraft};

/// 邀请链接页：顶部 12px 说明 → 链接列表卡
/// （每行：链接 / 名称 / 人数 · 过期 / 需批准徽标 + 右侧蓝字「复制」「编辑」、
/// 红字「撤销」）→ 空态 / 骨架；页头右侧的「新建链接」在 sub_page 里画。
pub(super) fn invite_links_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    page_hint(
        ui,
        &crate::i18n::tr(
            "ChannelInviteLinksHelp",
            "own.web.share_this_link_so_people_can_join_479f067a",
        ),
    );
    ui.add_space(12.0);
    // 加载失败卡（红色边框 + 文案 + 重试文字按钮）。
    if data.load_error.is_some() {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
        let red_border = Color32::from_rgba_unmultiplied(0xef, 0x44, 0x44, 90);
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(12),
            Color32::from_rgba_unmultiplied(0xef, 0x44, 0x44, 18),
        );
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(12),
            Stroke::new(1.0, red_border),
            StrokeKind::Inside,
        );
        truncate_text(
            ui,
            Pos2::new(rect.left() + 16.0, rect.center().y - 8.5),
            &crate::i18n::tr_owned("own.web.groupedit_loadfailed_e3c64552"),
            14.0,
            theme::error(),
            (rect.width() - 140.0).max(40.0),
        );
        let label = crate::i18n::tr_owned("Retry");
        let w = ui
            .painter()
            .layout_no_wrap(label.clone(), FontId::proportional(14.0), theme::error())
            .size()
            .x
            + 24.0;
        let button = Rect::from_min_size(
            Pos2::new(rect.right() - 16.0 - w, rect.center().y - 16.0),
            Vec2::new(w, 32.0),
        );
        if text_button(
            ui,
            button,
            "invite_retry",
            &label,
            theme::error(),
            Color32::from_rgba_unmultiplied(0xef, 0x44, 0x44, 22),
        ) {
            out.push(GroupEditAction::Retry);
        }
        ui.add_space(12.0);
    }
    let mut copy: Option<String> = None;
    let mut revoke: Option<String> = None;
    let mut edit: Option<InviteLinkDraft> = None;
    app_card(ui, |ui| {
        if data.loading {
            loading_skeleton(ui, 6, false);
            return;
        }
        if data.invite_links.is_empty() && data.load_error.is_none() {
            empty_hint(ui, &crate::i18n::tr("InviteLinksEmpty", "暂无邀请链接"));
        }
        for (index, link) in data.invite_links.iter().enumerate() {
            if index > 0 {
                row_divider(ui);
            }
            // 行：px-4 py-3；有名称时多一行 mt-0.5 的名称。
            let row_h = if link.name.is_empty() { 64.0 } else { 86.0 };
            let (rect, row_resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::click());
            // 行右键菜单：复制链接 / 编辑 / 撤销（与行内三个按钮同一套条件与动作）。
            if row_resp.secondary_clicked() {
                if let Some(position) = ui.input(|input| input.pointer.interact_pos()) {
                    super::menu::request(state, position, super::menu::invite_entries(link));
                }
            }
            let x = rect.left() + 16.0;
            let text_w = (rect.width() * 0.55).max(80.0);
            truncate_text(
                ui,
                Pos2::new(x, rect.top() + 12.0),
                &link.invite_link,
                14.0,
                theme::text_primary(),
                text_w,
            );
            let mut y = rect.top() + 12.0 + 20.0 + 2.0;
            if !link.name.is_empty() {
                truncate_text(
                    ui,
                    Pos2::new(x, y),
                    &link.name,
                    14.0,
                    theme::text_primary(),
                    text_w,
                );
                y += 22.0;
            }
            y += 4.0;
            // 元信息行：人数 · 过期 / 需批准（徽标）
            let members = crate::i18n::tr_named(
                "own.profile.count_members_cf8a0b83",
                &[("count", &link.member_count.to_string())],
            );
            let mg = ui.painter().layout_no_wrap(
                members,
                FontId::proportional(12.0),
                theme::text_faint(),
            );
            let members_w = mg.size().x;
            ui.painter()
                .galley(Pos2::new(x, y), mg, theme::text_faint());
            let mut mx = x + members_w + 8.0;
            widgets::text(ui, Pos2::new(mx, y), "·", 12.0, theme::text_faint());
            mx += 14.0;
            if link.is_expired {
                let expired = crate::i18n::tr_owned("own.web.invitelinkedit_expired_e0d7f59e");
                let w = ui
                    .painter()
                    .layout_no_wrap(expired.clone(), FontId::proportional(11.0), theme::error())
                    .size()
                    .x;
                paint_pill(
                    ui,
                    mx + w + 16.0,
                    y + 9.0,
                    &expired,
                    Color32::from_rgba_unmultiplied(0xef, 0x44, 0x44, 26),
                    theme::error(),
                );
                mx += w + 24.0;
            } else {
                let text = link.expiration_text.clone();
                widgets::text(ui, Pos2::new(mx, y), &text, 12.0, theme::text_faint());
                mx += ui
                    .painter()
                    .layout_no_wrap(text, FontId::proportional(12.0), theme::text_faint())
                    .size()
                    .x
                    + 8.0;
            }
            if link.creates_join_request {
                let approval =
                    crate::i18n::tr_owned("own.web.invitelinkedit_approvalbadge_51db6c30");
                let w = ui
                    .painter()
                    .layout_no_wrap(
                        approval.clone(),
                        FontId::proportional(11.0),
                        theme::warning(),
                    )
                    .size()
                    .x;
                paint_pill(
                    ui,
                    mx + w + 16.0,
                    y + 9.0,
                    &approval,
                    Color32::from_rgba_unmultiplied(0xf5, 0x9e, 0x0b, 26),
                    theme::warning(),
                );
            }
            // 右侧文字按钮：复制 / 编辑 / 撤销（从右往左排）
            let mut btn_right = rect.right() - 16.0;
            let mut draw_btn = |label: String, color: Color32, hover: Color32, id: &str| -> bool {
                let w = ui
                    .painter()
                    .layout_no_wrap(label.clone(), FontId::proportional(14.0), color)
                    .size()
                    .x
                    + 24.0;
                let button = Rect::from_min_size(
                    Pos2::new(btn_right - w, rect.center().y - 15.0),
                    Vec2::new(w, 30.0),
                );
                let clicked = text_button(ui, button, id, &label, color, hover);
                btn_right -= w + 12.0;
                clicked
            };
            let blue = theme::brand();
            let blue_hover = Color32::from_rgba_unmultiplied(
                theme::brand().r(),
                theme::brand().g(),
                theme::brand().b(),
                22,
            );
            let red = Color32::from_rgb(0xef, 0x44, 0x44);
            let red_hover = Color32::from_rgba_unmultiplied(0xef, 0x44, 0x44, 22);
            if draw_btn(
                crate::i18n::tr("InviteLinksRevoke", "own.profile.evoke_9fcefd8d"),
                red,
                red_hover,
                &format!("invite_revoke_{index}"),
            ) {
                revoke = Some(link.invite_link.clone());
                state.confirm = Some(GroupConfirm::RevokeInviteLink);
                state.revoke_link = revoke.clone();
            }
            if draw_btn(
                crate::i18n::tr_owned("Edit"),
                blue,
                blue_hover,
                &format!("invite_edit_{index}"),
            ) {
                edit = Some(InviteLinkDraft {
                    link: link.invite_link.clone(),
                    name: link.name.clone(),
                    member_limit: link.member_limit,
                    expiration_date: link.expiration_date,
                    creates_join_request: link.creates_join_request,
                });
            }
            if draw_btn(
                crate::i18n::tr("Copy", "Copy"),
                blue,
                blue_hover,
                &format!("invite_copy_{index}"),
            ) {
                copy = Some(link.invite_link.clone());
            }
        }
    });
    if let Some(link) = copy {
        out.push(GroupEditAction::Copy(link));
    }
    if let Some(draft) = edit {
        state.invite_edit = Some(draft);
    }
    invite_edit_dialog(ui, state, out);
    confirm_dialog(ui, data, state, out);
}

/// 助推页：等级进度卡（琥珀图标块 + 等级标题 + 助推数 + 进度条）→ 下一级解锁
/// → 分享链接（复制 / 用我的助推位助推）→ 助推者列表（分页加载）。
///
/// 布局：进度条 + 概览卡 + 助推链接卡 + 助推者列表；非 Premium 只给分享链接。
pub(super) fn boost_page(ui: &mut Ui, data: &GroupEditData, out: &mut GroupEditOutcome) {
    page_hint(
        ui,
        &crate::i18n::tr("BoostPageHint", "助推群组 / 频道可以解锁额外功能。"),
    );
    card_pad(ui, Margin::same(20), |ui| {
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 56.0), Sense::hover());
        let icon_rect = Rect::from_min_size(rect.min, Vec2::splat(56.0));
        let amber_bg = Color32::from_rgba_unmultiplied(0xf5, 0x9e, 0x0b, 26);
        ui.painter()
            .rect_filled(icon_rect, CornerRadius::same(16), amber_bg);
        crate::ui::components::tg_icons::paint(
            ui,
            crate::ui::components::tg_icons::TgIcon::Boost,
            Rect::from_center_size(icon_rect.center(), Vec2::splat(30.0)),
            theme::text_primary(),
        );
        let x = rect.left() + 56.0 + 16.0;
        truncate_text(
            ui,
            Pos2::new(x, rect.top() + 6.0),
            &crate::i18n::tr_named(
                "own.web.level_count_3c03195a",
                &[("count", &data.boost_level.to_string())],
            ),
            18.0,
            theme::text_primary(),
            (rect.right() - x).max(40.0),
        );
        truncate_text(
            ui,
            Pos2::new(x, rect.top() + 34.0),
            &crate::i18n::tr_named(
                "own.profile.count_boosts_d24eaea5",
                &[("count", &data.boost_count.to_string())],
            ),
            12.0,
            theme::text_faint(),
            (rect.right() - x).max(40.0),
        );
        ui.add_space(16.0);
        let bar = Rect::from_min_size(
            Pos2::new(ui.cursor().min.x, ui.cursor().min.y),
            Vec2::new(ui.available_width(), 8.0),
        );
        ui.painter()
            .rect_filled(bar, CornerRadius::same(4), theme::divider());
        // next_level_boost_count 是「还差几个」，可能小于 boost_count（已超标）；
        // 比例统一由 GroupEditData::boost_progress 兜底，避免负进度 / 超过 100%。
        let ratio = data.boost_progress();
        ui.painter().rect_filled(
            Rect::from_min_size(bar.min, Vec2::new(bar.width() * ratio, bar.height())),
            CornerRadius::same(4),
            Color32::from_rgb(0xf5, 0x9e, 0x0b),
        );
        ui.add_space(8.0);
        page_hint(
            ui,
            &if data.next_level_boost_count == 0 {
                crate::i18n::tr_owned("own.web.boostpage_levelmax_30fc25ac")
            } else {
                crate::i18n::tr_named(
                    "own.profile.count_more_boosts_to_the_next_leve_10f835ef",
                    &[("count", &data.boost_missing().to_string())],
                )
            },
        );
    });

    // ── 分享链接 / 助推（助推链接卡 + 主按钮）──
    ui.add_space(24.0);
    section_title(ui, &crate::i18n::tr("LinkForBoosting", "LinkForBoosting"));
    app_card(ui, |ui| {
        plain_pad(ui, Margin::symmetric(16, 14), |ui| {
            let link_text = if data.boost_link.is_empty() {
                if data.boost_link_loading {
                    crate::i18n::tr_owned("own.web.boostpage_linkfetching_71848554")
                } else {
                    crate::i18n::tr_owned("own.web.boostpage_linkempty_fa8398cd")
                }
            } else {
                data.boost_link.clone()
            };
            let (row, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
            truncate_text(
                ui,
                Pos2::new(row.left(), row.top() + 4.0),
                &link_text,
                14.0,
                theme::text_primary(),
                (row.width() - 200.0).max(60.0),
            );
            ui.add_space(10.0);
            let mut btn_x = ui.cursor().min.x;
            let btn_y = ui.cursor().min.y;
            // 「复制 / 分享链接」：有链接才可点，否则先要 getChatBoostLink。
            let copy_label = if data.boost_link.is_empty() {
                crate::i18n::tr_owned("own.web.boostpage_getlink_52710580")
            } else {
                crate::i18n::tr("Copy", "Copy")
            };
            let blue = theme::brand();
            let blue_hover = Color32::from_rgba_unmultiplied(
                theme::brand().r(),
                theme::brand().g(),
                theme::brand().b(),
                22,
            );
            let label_w = ui
                .painter()
                .layout_no_wrap(copy_label.clone(), FontId::proportional(14.0), blue)
                .size()
                .x
                + 24.0;
            let copy_rect = Rect::from_min_size(Pos2::new(btn_x, btn_y), Vec2::new(label_w, 30.0));
            if text_button(
                ui,
                copy_rect,
                "boost_copy_link",
                &copy_label,
                blue,
                blue_hover,
            ) {
                out.push(GroupEditAction::CopyBoostLink);
            }
            btn_x += label_w + 12.0;
            // 「助推」按钮：非 Premium 不给；已在助推 / 没有空位时置灰并说明原因，
            // 避免点了没反应（V3）。
            let can_boost = data.is_premium && !data.boost_applied;
            let boost_label = if data.boost_applied {
                crate::i18n::tr_owned("own.web.boostpage_alreadyboosted_35a07f53")
            } else if !data.is_premium {
                crate::i18n::tr_owned("own.web.boostpage_premiumneeded_28238ccf")
            } else {
                crate::i18n::tr("Boosts", "BoostLinkButton")
            };
            let color = if can_boost { blue } else { theme::text_faint() };
            let boost_w = ui
                .painter()
                .layout_no_wrap(boost_label.clone(), FontId::proportional(14.0), color)
                .size()
                .x
                + 24.0;
            let boost_rect = Rect::from_min_size(Pos2::new(btn_x, btn_y), Vec2::new(boost_w, 30.0));
            if text_button(
                ui,
                boost_rect,
                "boost_use_slot",
                &boost_label,
                color,
                blue_hover,
            ) && can_boost
            {
                out.push(GroupEditAction::BoostChat);
            }
            ui.add_space(34.0);
        });
    });

    let perks: Vec<String> = data
        .boost_perks_by_level
        .iter()
        .find(|(level, _)| *level == data.boost_level + 1)
        .map(|(_, perks)| perks.clone())
        .unwrap_or_default();
    if !perks.is_empty() {
        ui.add_space(24.0);
        let title = crate::i18n::tr_named(
            "own.web.unlocks_at_level_level_8c749cac",
            &[("level", &(data.boost_level + 1).to_string())],
        );
        section_title(ui, &title);
        app_card(ui, |ui| {
            plain_pad(ui, Margin::symmetric(16, 6), |ui| {
                for perk in &perks {
                    let (row, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
                    ui.painter().circle_filled(
                        Pos2::new(row.left() + 5.0, row.center().y),
                        3.0,
                        Color32::from_rgb(0xf5, 0x9e, 0x0b),
                    );
                    truncate_text(
                        ui,
                        Pos2::new(row.left() + 18.0, row.center().y - 8.0),
                        perk,
                        13.0,
                        theme::text_primary(),
                        (row.width() - 24.0).max(40.0),
                    );
                }
            });
        });
    }

    if !data.boosters.is_empty() {
        ui.add_space(24.0);
        let title = crate::i18n::tr_named(
            "own.profile.oosters_count_363eaaf2",
            &[("count", &data.boosters.len().to_string())],
        );
        section_title(ui, &title);
        app_card(ui, |ui| {
            for (index, booster) in data.boosters.iter().enumerate() {
                if index > 0 {
                    row_divider(ui);
                }
                let (row, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
                let avatar = Rect::from_center_size(
                    Pos2::new(row.left() + 16.0 + 20.0, row.center().y),
                    Vec2::splat(40.0),
                );
                crate::ui::components::avatars::paint_account(
                    ui,
                    avatar,
                    &booster.name,
                    booster.accent,
                    booster.photo.as_ref(),
                    crate::ui::components::avatars::is_deleted_account_name(&booster.name),
                    100,
                    false,
                    crate::tdlib::queue::Priority::Low,
                );
                let x = avatar.right() + 12.0;
                let mut tail = row.right() - 16.0;
                if booster.count > 1 {
                    let badge = format!("×{}", booster.count);
                    let g = ui.painter().layout_no_wrap(
                        badge,
                        FontId::proportional(11.0),
                        Color32::from_rgb(0xd9, 0x77, 0x06),
                    );
                    let w = g.size().x + 14.0;
                    let pill = Rect::from_center_size(
                        Pos2::new(tail - w * 0.5, row.center().y),
                        Vec2::new(w, 20.0),
                    );
                    ui.painter().rect_filled(
                        pill,
                        CornerRadius::same(10),
                        Color32::from_rgba_unmultiplied(0xf5, 0x9e, 0x0b, 26),
                    );
                    ui.painter().galley(
                        Pos2::new(
                            pill.center().x - g.size().x * 0.5,
                            pill.center().y - g.size().y * 0.5,
                        ),
                        g,
                        Color32::from_rgb(0xd9, 0x77, 0x06),
                    );
                    tail = pill.left() - 10.0;
                }
                truncate_text(
                    ui,
                    Pos2::new(x, row.center().y - 20.0),
                    &booster.name,
                    15.0,
                    theme::text_primary(),
                    (tail - x).max(40.0),
                );
                truncate_text(
                    ui,
                    Pos2::new(x, row.center().y + 2.0),
                    &booster.date,
                    12.0,
                    theme::text_faint(),
                    (tail - x).max(40.0),
                );
            }
            // 「加载更多」：next_offset 非空时才有下一页（增量列表）。
            if !data.boosters_next_offset.is_empty() {
                row_divider(ui);
                plain_pad(ui, Margin::symmetric(16, 10), |ui| {
                    let label = if data.boosters_loading {
                        crate::i18n::tr_owned("Loading")
                    } else {
                        crate::i18n::tr("LoadMore", "own.web.load_more_3a0fab49")
                    };
                    let (row, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
                    let color = if data.boosters_loading {
                        theme::text_faint()
                    } else {
                        theme::brand()
                    };
                    let w = ui
                        .painter()
                        .layout_no_wrap(label.clone(), FontId::proportional(14.0), color)
                        .size()
                        .x
                        + 24.0;
                    let button = Rect::from_center_size(
                        Pos2::new(row.left() + w * 0.5, row.center().y),
                        Vec2::new(w, 30.0),
                    );
                    let hover = Color32::from_rgba_unmultiplied(
                        theme::brand().r(),
                        theme::brand().g(),
                        theme::brand().b(),
                        22,
                    );
                    if text_button(ui, button, "boost_load_more", &label, color, hover)
                        && !data.boosters_loading
                    {
                        out.push(GroupEditAction::LoadMoreBoosters);
                    }
                });
            }
        });
    } else if !data.loading {
        ui.add_space(24.0);
        let title = crate::i18n::tr("BoostsExisting", "当前助推");
        section_title(ui, &title);
        app_card(ui, |ui| {
            empty_hint(
                ui,
                &crate::i18n::tr_owned("own.web.boostpage_noboosters_57471fea"),
            );
        });
    }
}
