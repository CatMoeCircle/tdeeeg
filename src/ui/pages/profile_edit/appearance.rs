//! 外观页、颜色选择网格、直接消息页与话题页。
//!
//! Boost 概览卡（p-4 flex gap-3）→ 名称色 / 资料封面色（标题 + mt-2 说明 + mt-4 色板）。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;
use eframe::egui::{self, Color32, FontId, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use super::prims::{
    app_card, card_pad, page_hint, radio_row, row_divider, section_end, section_head,
    section_title, switch_flat_row, truncate_text,
};
use super::state::{GroupEditOutcome, GroupEditState};
use super::types::GroupEditData;

/// 外观页：Boost 概览卡 → 名称色 → 资料封面色。
pub(super) fn appearance_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    _out: &mut GroupEditOutcome,
) {
    // ── Boost 概览卡：p-4 + Zap 20 amber + 标题 14 + 说明 12（mt-0.5）──
    card_pad(ui, Margin::same(16), |ui| {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::hover());
        let amber = if theme::is_dark() {
            Color32::from_rgb(0xfb, 0xbf, 0x24)
        } else {
            Color32::from_rgb(0xf5, 0x9e, 0x0b)
        };
        let cy = rect.center().y;
        icons::paint(
            ui,
            Icon::Sparkles,
            Rect::from_center_size(Pos2::new(rect.left() + 10.0, cy), Vec2::splat(20.0)),
            amber,
        );
        let x = rect.left() + 20.0 + 12.0;
        let text_max = (rect.right() - x).max(40.0);
        truncate_text(
            ui,
            Pos2::new(x, cy - 19.0),
            &crate::i18n::tr("lng_boosts_title", "BoostLinkButton"),
            14.0,
            theme::text_primary(),
            text_max,
        );
        // 语言包里的 BoostLevel 自带 {0} 占位符，直接拼接会露出 "{0}"；改用文案反查。
        let level_label = crate::i18n::tr_owned("BoostsLevel2");
        let mut about = format!("{level_label} {}", data.boost_level);
        if data.next_level_boost_count > 0 {
            about.push_str(&format!(
                " · {}: {}",
                crate::i18n::tr_owned("BoostsToLevel"),
                data.next_level_boost_count
            ));
        }
        truncate_text(
            ui,
            Pos2::new(x, cy + 3.0),
            &about,
            12.0,
            theme::text_faint(),
            text_max,
        );
    });
    section_end(ui);

    // ── 名称色（标题 + mt-2 说明 + mt-4 色板）──
    section_head(
        ui,
        &crate::i18n::tr("lng_admin_log_change_color", "YourNameColor"),
    );
    ui.add_space(8.0); // mt-2
    page_hint(
        ui,
        &crate::i18n::tr_owned("own.profile.the_name_color_appears_only_in_some_places_in_the_group_channel"),
    );
    ui.add_space(16.0); // mt-4
    color_swatch_grid(ui, 8, &mut state.name_color, false, "name");
    section_end(ui);

    // ── 资料封面色 ──
    section_head(
        ui,
        &crate::i18n::tr("lng_admin_log_change_profile_color", "资料封面色"),
    );
    ui.add_space(8.0);
    page_hint(
        ui,
        &crate::i18n::tr_owned("own.profile.the_cover_color_is_used_as_the_gradient_at_the_top_of_the_profil"),
    );
    ui.add_space(16.0);
    color_swatch_grid(ui, 7, &mut state.profile_color, true, "profile");
}

/// 色板网格（grid grid-cols-6 sm:grid-cols-8 gap-3，圆点 w-10 h-10 border-2）：
/// 选中 border-blue-500 + ring-2 blue-200/blue-900；show_default 时首格是「—」默认项。
pub(super) fn color_swatch_grid(
    ui: &mut Ui,
    count: i32,
    selected: &mut i32,
    show_default: bool,
    id: &str,
) {
    let gap = 12.0;
    let cell = 40.0;
    let width = ui.available_width();
    let cols = if width >= 640.0 { 8usize } else { 6usize };
    let col_w = ((width - (cols - 1) as f32 * gap) / cols as f32).max(cell);
    let items = count as usize + if show_default { 1 } else { 0 };
    let rows = items.div_ceil(cols);
    let height = rows as f32 * cell + rows.saturating_sub(1) as f32 * gap;
    let (outer, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let ring = Color32::from_rgba_unmultiplied(
        theme::brand().r(),
        theme::brand().g(),
        theme::brand().b(),
        if theme::is_dark() { 90 } else { 110 },
    );
    let mut cell_index = 0usize;
    if show_default {
        let hit = Rect::from_min_size(Pos2::new(outer.left(), outer.top()), Vec2::splat(cell));
        let center = hit.center();
        ui.painter().circle_filled(
            center,
            cell * 0.5,
            if theme::is_dark() {
                Color32::from_rgb(0x1f, 0x29, 0x37)
            } else {
                Color32::from_rgb(0xf3, 0xf4, 0xf6)
            },
        );
        // border-2：选中 brand，未选中 transparent。
        if *selected < 0 {
            ui.painter()
                .circle_stroke(center, cell * 0.5, Stroke::new(2.0, theme::brand()));
            ui.painter()
                .circle_stroke(center, cell * 0.5 + 3.0, Stroke::new(2.0, ring));
        }
        let g = ui.painter().layout_no_wrap(
            "—".to_string(),
            FontId::proportional(12.0),
            theme::text_faint(),
        );
        ui.painter().galley(
            Pos2::new(center.x - g.size().x * 0.5, center.y - g.size().y * 0.5),
            g,
            theme::text_faint(),
        );
        let resp = ui.interact(
            hit,
            ui.scope_id().with(("pe_color", id, usize::MAX)),
            Sense::click(),
        );
        if resp.clicked() {
            *selected = -1;
        }
        cell_index += 1;
    }
    for index in 0..count {
        let row = cell_index / cols;
        let col = cell_index % cols;
        let hit = Rect::from_min_size(
            Pos2::new(
                outer.left() + col as f32 * (col_w + gap),
                outer.top() + row as f32 * (cell + gap),
            ),
            Vec2::splat(cell),
        );
        let center = hit.center();
        let (start, _) = theme::avatar_gradient(index as usize);
        ui.painter().circle_filled(center, cell * 0.5, start);
        let on = *selected == index;
        if on {
            // border-blue-500 + ring-2 blue-200（深色 blue-900）。
            ui.painter()
                .circle_stroke(center, cell * 0.5, Stroke::new(2.0, theme::brand()));
            ui.painter()
                .circle_stroke(center, cell * 0.5 + 3.0, Stroke::new(2.0, ring));
        }
        let resp = ui.interact(
            hit,
            ui.scope_id().with(("pe_color", id, index as usize)),
            Sense::click(),
        );
        if resp.clicked() {
            *selected = index;
        }
        cell_index += 1;
    }
}

/// 私信页：无标题开关卡（px-4 py-3）→ 开启后「每条消息收费」段。
pub(super) fn direct_messages_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    _out: &mut GroupEditOutcome,
) {
    let lock = !data.can_change_info;
    card_pad(
        ui,
        Margin {
            left: 0,
            right: 0,
            top: 12,
            bottom: 12,
        },
        |ui| {
            switch_flat_row(
                ui,
                &crate::i18n::tr("lng_profile_direct_messages", "MonoforumMessages"),
                Some(&crate::i18n::tr_owned(
                    "own.profile.let_users_message_channel_administrators_directly_and_charge_for",
                )),
                lock,
                &mut state.dm_enabled,
            );
        },
    );
    if state.dm_enabled {
        // 两个 section 之间只有 space-y-6 24，没有 border-b。
        ui.add_space(24.0);
        section_title(
            ui,
            &crate::i18n::tr("GroupMessagesPriceHeader", "每条消息收费"),
        );
        card_pad(ui, Margin::same(16), |ui| {
            let mut stars = state.dm_stars.min(10000);
            widgets::text(
                ui,
                ui.cursor().min,
                &stars.to_string(),
                14.0,
                theme::text_primary(),
            );
            ui.add_space(20.0);
            if ui
                .add(egui::Slider::new(&mut stars, 0..=10000).show_value(false))
                .changed()
            {
                state.dm_stars = stars;
            }
            ui.add_space(8.0);
            page_hint(
                ui,
                &crate::i18n::tr(
                    "GroupMessagesChargePriceInfo",
                    "设置价格后，成员需要支付 Stars 才能发消息。",
                ),
            );
        });
    }
}

/// 话题页：无标题开关卡（px-4 py-3）→ 启用后「话题布局」单选卡 + mt-2 说明。
pub(super) fn topics_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    _out: &mut GroupEditOutcome,
) {
    card_pad(
        ui,
        Margin {
            left: 0,
            right: 0,
            top: 12,
            bottom: 12,
        },
        |ui| {
            switch_flat_row(
                ui,
                &crate::i18n::tr("TopicsEnable", "TopicsEnable"),
                Some(&crate::i18n::tr("TopicsInfo", "按话题组织群组消息。")),
                !data.can_change_info,
                &mut state.topics_enabled,
            );
        },
    );
    if state.topics_enabled {
        // 两个 section 之间只有 space-y-6 24，没有 border-b。
        ui.add_space(24.0);
        section_title(ui, &crate::i18n::tr("TopicsLayout", "TopicsLayout"));
        app_card(ui, |ui| {
            let layouts = [
                crate::i18n::tr("TopicsLayoutTabs", "标签页"),
                crate::i18n::tr("TopicsSidebar", "TopicsSidebar"),
                crate::i18n::tr("TopicsLayoutList", "own.settings-misc.chat_list"),
            ];
            for (index, label) in layouts.iter().enumerate() {
                if index > 0 {
                    row_divider(ui);
                }
                if radio_row(ui, label, None, state.topics_layout == index) {
                    state.topics_layout = index;
                }
            }
        });
        ui.add_space(8.0);
        page_hint(
            ui,
            &crate::i18n::tr("TopicsLayoutInfo", "话题布局对所有群成员生效。"),
        );
    }
}
