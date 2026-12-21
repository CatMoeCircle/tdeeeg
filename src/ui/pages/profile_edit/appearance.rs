//! 外观、频道私信与话题布局设置。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::rounded_image;
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontId, Margin, Mesh, Pos2, Rect, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2,
};

use super::motion::{self, LayoutClass};
use super::prims::{
    app_card, card_fill, fade, field_fill, page_hint, plain_pad, row_hover_on, section_title,
    switch_flat_row, truncate_text,
};
use super::state::{GroupEditOutcome, GroupEditState};
use super::types::GroupEditData;

const TILE_HIT: f32 = 48.0;
const TILE_SIZE: f32 = 40.0;
const CARD_RADIUS: u8 = 16;

pub(super) fn appearance_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    _out: &mut GroupEditOutcome,
) {
    appearance_boost_card(ui, data);
    ui.add_space(18.0);

    let width = ui.available_width();
    let color_count = theme::AVATAR_GRADIENTS.len() as i32;
    if width >= 840.0 && motion::layout_class(ui) != LayoutClass::Compact {
        ui.columns(2, |columns| {
            color_section(
                &mut columns[0],
                &crate::i18n::tr("YourNameColor", "Your Name Color"),
                Icon::UserRound,
                color_count,
                &mut state.name_color,
                false,
                "name",
            );
            color_section(
                &mut columns[1],
                &crate::i18n::tr("QrProfileColors", "Profile colors"),
                Icon::Palette,
                color_count,
                &mut state.profile_color,
                true,
                "profile",
            );
        });
    } else {
        color_section(
            ui,
            &crate::i18n::tr("YourNameColor", "Your Name Color"),
            Icon::UserRound,
            color_count,
            &mut state.name_color,
            false,
            "name",
        );
        ui.add_space(16.0);
        color_section(
            ui,
            &crate::i18n::tr("QrProfileColors", "Profile colors"),
            Icon::Palette,
            color_count,
            &mut state.profile_color,
            true,
            "profile",
        );
    }
}

fn appearance_boost_card(ui: &mut Ui, data: &GroupEditData) {
    let compact = ui.available_width() < 520.0;
    app_card(ui, |ui| {
        plain_pad(ui, Margin::symmetric(18, 16), |ui| {
            let width = ui.available_width();
            let header_h = if compact { 72.0 } else { 64.0 };
            let (header, _) = ui.allocate_exact_size(Vec2::new(width, header_h), Sense::hover());
            let badge_side = if compact { 48.0 } else { 52.0 };
            let badge = Rect::from_min_size(
                Pos2::new(header.left(), header.center().y - badge_side * 0.5),
                Vec2::splat(badge_side),
            );
            ui.painter().rect_filled(
                badge,
                CornerRadius::same(15),
                theme::blend(theme::card_bg(), theme::warning(), 0.16),
            );
            ui.painter().rect_stroke(
                badge,
                CornerRadius::same(15),
                Stroke::new(1.0, fade(theme::warning(), 0.24)),
                StrokeKind::Inside,
            );
            icons::paint(
                ui,
                Icon::Sparkles,
                Rect::from_center_size(badge.center(), Vec2::splat(24.0)),
                theme::warning(),
            );

            let x = badge.right() + 14.0;
            let text_w = (header.right() - x).max(60.0);
            let level = crate::i18n::tr_named(
                "own.common.level_count",
                &[("count", &data.boost_level.to_string())],
            );
            truncate_text(
                ui,
                Pos2::new(x, header.top() + if compact { 3.0 } else { 6.0 }),
                &level,
                17.0,
                theme::text_primary(),
                text_w,
            );
            let count = crate::i18n::tr_named(
                "own.profile.count_boosts",
                &[("count", &data.boost_count.to_string())],
            );
            truncate_text(
                ui,
                Pos2::new(x, header.top() + if compact { 32.0 } else { 32.0 }),
                &count,
                12.0,
                theme::text_faint(),
                text_w,
            );
            if compact {
                let remaining = boost_progress_caption(data);
                truncate_text(
                    ui,
                    Pos2::new(x, header.top() + 51.0),
                    &remaining,
                    11.0,
                    theme::text_muted(),
                    text_w,
                );
            }

            let target = data.boost_progress().clamp(0.0, 1.0);
            let seconds = motion::duration(ui.ctx(), 0.34);
            let progress = if seconds <= 0.0 {
                target
            } else {
                ui.ctx().animate_value_with_time(
                    ui.scope_id().with("appearance_boost_progress"),
                    target,
                    seconds,
                )
            };
            ui.add_space(if compact { 4.0 } else { 14.0 });
            let (bar, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 10.0), Sense::hover());
            ui.painter()
                .rect_filled(bar, CornerRadius::same(5), theme::divider());
            if progress > 0.001 {
                let fill = Rect::from_min_size(
                    bar.min,
                    Vec2::new((bar.width() * progress).max(10.0), bar.height()),
                );
                ui.painter()
                    .rect_filled(fill, CornerRadius::same(5), theme::warning());
            }
            if !compact {
                ui.add_space(8.0);
                page_hint(ui, &boost_progress_caption(data));
            }
        });
    });
}

fn boost_progress_caption(data: &GroupEditData) -> String {
    if data.next_level_boost_count == 0 {
        crate::i18n::tr_owned("own.common.maximum_level")
    } else {
        crate::i18n::tr_named(
            "own.profile.count_more_boosts_to_the_next_level",
            &[("count", &data.boost_missing().to_string())],
        )
    }
}

fn color_section(
    ui: &mut Ui,
    title: &str,
    icon: Icon,
    count: i32,
    selected: &mut i32,
    show_default: bool,
    id: &str,
) {
    app_card(ui, |ui| {
        plain_pad(ui, Margin::symmetric(16, 16), |ui| {
            let (header, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
            let badge = Rect::from_center_size(
                Pos2::new(header.left() + 18.0, header.center().y),
                Vec2::splat(36.0),
            );
            ui.painter()
                .rect_filled(badge, CornerRadius::same(11), theme::brand_softer());
            icons::paint(
                ui,
                icon,
                Rect::from_center_size(badge.center(), Vec2::splat(18.0)),
                theme::brand(),
            );
            truncate_text(
                ui,
                Pos2::new(badge.right() + 12.0, header.center().y - 9.0),
                title,
                15.0,
                theme::text_primary(),
                (header.right() - badge.right() - 12.0).max(40.0),
            );
            ui.add_space(12.0);
            color_swatch_grid(ui, count, selected, show_default, id);
        });
    });
}

/// 圆角渐变色板。每格至少 48pt 命中区，选择环与勾选同时表达状态。
pub(super) fn color_swatch_grid(
    ui: &mut Ui,
    count: i32,
    selected: &mut i32,
    show_default: bool,
    id: &str,
) {
    let count = count.max(0) as usize;
    let gap = 10.0;
    let width = ui.available_width();
    let cols: usize = if width >= 520.0 {
        8
    } else if width >= 340.0 {
        6
    } else {
        4
    };
    let col_w = ((width - gap * (cols.saturating_sub(1)) as f32) / cols as f32).max(TILE_HIT);
    let items = count + usize::from(show_default);
    let rows = items.div_ceil(cols);
    let height = rows as f32 * TILE_HIT + rows.saturating_sub(1) as f32 * gap;
    let (outer, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());

    let mut cell_index = 0usize;
    if show_default {
        let row = cell_index / cols;
        let col = cell_index % cols;
        let hit = Rect::from_min_size(
            Pos2::new(
                outer.left() + col as f32 * (col_w + gap) + (col_w - TILE_HIT).max(0.0) * 0.5,
                outer.top() + row as f32 * (TILE_HIT + gap),
            ),
            Vec2::splat(TILE_HIT),
        );
        let resp = ui.interact(
            hit,
            ui.scope_id().with(("profile_edit_color", id, usize::MAX)),
            Sense::click(),
        );
        paint_default_tile(ui, hit, &resp, *selected < 0);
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
                outer.left() + col as f32 * (col_w + gap) + (col_w - TILE_HIT).max(0.0) * 0.5,
                outer.top() + row as f32 * (TILE_HIT + gap),
            ),
            Vec2::splat(TILE_HIT),
        );
        let resp = ui.interact(
            hit,
            ui.scope_id().with(("profile_edit_color", id, index)),
            Sense::click(),
        );
        let selected_now = *selected == index as i32;
        paint_gradient_tile(ui, hit, &resp, index, selected_now);
        if resp.clicked() {
            *selected = index as i32;
        }
        cell_index += 1;
    }
}

fn paint_default_tile(ui: &Ui, hit: Rect, resp: &egui::Response, selected: bool) {
    let hover = motion::hover_amount(ui.ctx(), resp, true);
    let press = motion::press_amount(ui.ctx(), resp, true);
    let selected_t = motion::toggle_amount(ui.ctx(), resp.id.with("selected"), selected);
    paint_tile_hit(ui, hit, hover, press, selected_t);
    let scale = 1.0 - press * 0.045;
    let tile = Rect::from_center_size(hit.center(), Vec2::splat(TILE_SIZE * scale));
    ui.painter()
        .rect_filled(tile, CornerRadius::same(13), field_fill());
    ui.painter().rect_stroke(
        tile,
        CornerRadius::same(13),
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let color = theme::text_faint();
    let galley = ui
        .painter()
        .layout_no_wrap("—".to_string(), FontId::proportional(13.0), color);
    ui.painter().galley(
        Pos2::new(
            tile.center().x - galley.size().x * 0.5,
            tile.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
    if selected_t > 0.01 {
        ui.painter().rect_stroke(
            tile,
            CornerRadius::same(13),
            Stroke::new(2.0, fade(theme::brand(), selected_t)),
            StrokeKind::Inside,
        );
        paint_selected_check(ui, tile, selected_t);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
}

fn paint_gradient_tile(ui: &Ui, hit: Rect, resp: &egui::Response, index: usize, selected: bool) {
    let hover = motion::hover_amount(ui.ctx(), resp, true);
    let press = motion::press_amount(ui.ctx(), resp, true);
    let selected_t = motion::toggle_amount(ui.ctx(), resp.id.with("selected"), selected);
    paint_tile_hit(ui, hit, hover, press, selected_t);
    let scale = 1.0 + hover * 0.03 - press * 0.055;
    let tile = Rect::from_center_size(hit.center(), Vec2::splat(TILE_SIZE * scale));
    let (start, end) = theme::avatar_gradient(index);
    paint_rounded_gradient(ui, tile, CornerRadius::same(13), start, end);
    ui.painter().rect_stroke(
        tile,
        CornerRadius::same(13),
        Stroke::new(1.0, fade(theme::on_brand(), 0.16)),
        StrokeKind::Inside,
    );
    if selected_t > 0.01 {
        ui.painter().rect_stroke(
            tile,
            CornerRadius::same(13),
            Stroke::new(2.0, fade(theme::brand(), selected_t)),
            StrokeKind::Inside,
        );
        paint_selected_check(ui, tile, selected_t);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
}

fn paint_tile_hit(ui: &Ui, hit: Rect, hover: f32, press: f32, selected: f32) {
    let feedback = hover.max(press * 0.7);
    if selected <= 0.005 && feedback <= 0.005 {
        return;
    }
    let base = theme::blend(theme::card_bg(), theme::brand_soft(), selected);
    let fill = row_hover_on(base, feedback * (1.0 - selected * 0.45));
    ui.painter()
        .with_clip_rect(hit)
        .rect_filled(hit, CornerRadius::same(15), fill);
}

fn paint_selected_check(ui: &Ui, tile: Rect, amount: f32) {
    let center = Pos2::new(tile.right() - 8.0, tile.top() + 8.0);
    ui.painter()
        .circle_filled(center, 8.0 * amount, theme::brand());
    ui.painter()
        .circle_stroke(center, 8.0 * amount, Stroke::new(1.5, theme::on_brand()));
    icons::paint(
        ui,
        Icon::Check,
        Rect::from_center_size(center, Vec2::splat(10.0 * amount)),
        theme::on_brand(),
    );
}

fn paint_rounded_gradient(ui: &Ui, rect: Rect, radii: CornerRadius, top: Color32, bottom: Color32) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    let perimeter = rounded_image::rounded_perimeter(rect, radii);
    if perimeter.len() < 3 {
        ui.painter()
            .rect_filled(rect, radii, theme::blend(top, bottom, 0.5));
        return;
    }
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.center(), theme::blend(top, bottom, 0.5));
    for point in &perimeter {
        let t = ((point.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        mesh.colored_vertex(*point, theme::blend(top, bottom, t));
    }
    let count = perimeter.len() as u32;
    for index in 1..count {
        mesh.add_triangle(0, index, index + 1);
    }
    mesh.add_triangle(0, count, 1);
    ui.painter().add(Shape::mesh(mesh));
}

/// 频道私信：总开关与每条消息价格。
pub(super) fn direct_messages_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    _out: &mut GroupEditOutcome,
) {
    let lock = !data.can_change_info;
    app_card(ui, |ui| {
        plain_pad(
            ui,
            Margin {
                left: 0,
                right: 0,
                top: 8,
                bottom: 8,
            },
            |ui| {
                switch_flat_row(
                    ui,
                    &crate::i18n::tr("MonoforumMessages", "direct messages"),
                    Some(&crate::i18n::tr(
                        "GroupMessagesChargePriceInfo",
                        "If enabled, members pay Stars to send messages.",
                    )),
                    lock,
                    &mut state.dm_enabled,
                );
            },
        );
    });

    if state.dm_enabled {
        ui.add_space(18.0);
        section_title(
            ui,
            &crate::i18n::tr("GroupMessagesPriceHeader", "Charge Stars for Messages"),
        );
        let compact = motion::layout_class(ui) == LayoutClass::Compact;
        app_card(ui, |ui| {
            plain_pad(ui, Margin::symmetric(18, 16), |ui| {
                let width = ui.available_width();
                let (price_row, _) = ui.allocate_exact_size(Vec2::new(width, 56.0), Sense::hover());
                let badge = Rect::from_center_size(
                    Pos2::new(price_row.left() + 24.0, price_row.center().y),
                    Vec2::splat(48.0),
                );
                ui.painter().rect_filled(
                    badge,
                    CornerRadius::same(14),
                    theme::blend(theme::card_bg(), theme::warning(), 0.15),
                );
                icons::paint(
                    ui,
                    Icon::Star,
                    Rect::from_center_size(badge.center(), Vec2::splat(23.0)),
                    theme::warning(),
                );
                let value = if state.dm_stars == 0 {
                    crate::i18n::tr("PostSuggestionsFree", "Free")
                } else {
                    state.dm_stars.to_string()
                };
                let value_x = badge.right() + 14.0;
                truncate_text(
                    ui,
                    Pos2::new(value_x, price_row.center().y - 18.0),
                    &value,
                    26.0,
                    theme::text_primary(),
                    (price_row.right() - value_x).max(60.0),
                );
                if !compact && state.dm_stars > 0 {
                    let unit = crate::i18n::tr("TelegramStars", "Telegram Stars");
                    truncate_text(
                        ui,
                        Pos2::new(value_x, price_row.center().y + 12.0),
                        &unit,
                        12.0,
                        theme::text_faint(),
                        (price_row.right() - value_x).max(60.0),
                    );
                }

                ui.add_space(10.0);
                let changed = price_slider(ui, &mut state.dm_stars, lock);
                if changed {
                    state.dm_stars = state.dm_stars.min(10_000);
                }
            });
        });
    }
}

fn price_slider(ui: &mut Ui, value: &mut u32, disabled: bool) -> bool {
    const MAX: u32 = 10_000;
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(width, 46.0),
        if disabled {
            Sense::hover()
        } else {
            Sense::click_and_drag()
        },
    );
    let enabled = !disabled;
    let hover = motion::hover_amount(ui.ctx(), &resp, enabled);
    let press = motion::press_amount(ui.ctx(), &resp, enabled);
    let opacity = if enabled { 1.0 } else { 0.5 };
    let track = Rect::from_min_max(
        Pos2::new(rect.left() + 8.0, rect.center().y - 3.0),
        Pos2::new(rect.right() - 8.0, rect.center().y + 3.0),
    );
    ui.painter().rect_filled(
        track,
        CornerRadius::same(3),
        fade(theme::divider(), opacity),
    );

    let mut changed = false;
    if enabled && (resp.dragged() || resp.clicked()) {
        if let Some(pointer) = resp.interact_pointer_pos() {
            let ratio = ((pointer.x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0);
            let next = (ratio * MAX as f32).round() as u32;
            if next != *value {
                *value = next;
                changed = true;
            }
        }
    }

    let ratio = (*value).min(MAX) as f32 / MAX as f32;
    let thumb_x = track.left() + track.width() * ratio;
    let fill = Rect::from_min_max(
        track.min,
        Pos2::new((thumb_x).max(track.left() + 6.0), track.bottom()),
    );
    ui.painter()
        .rect_filled(fill, CornerRadius::same(3), fade(theme::brand(), opacity));
    let thumb_r = 9.5 + hover * 1.0 - press * 1.8;
    if hover > 0.01 || press > 0.01 {
        ui.painter().circle_filled(
            Pos2::new(thumb_x, rect.center().y),
            thumb_r + 5.0 + hover * 1.5,
            fade(theme::brand_soft(), hover.max(press) * opacity),
        );
    }
    ui.painter().circle_filled(
        Pos2::new(thumb_x, rect.center().y),
        thumb_r,
        theme::on_brand(),
    );
    ui.painter().circle_stroke(
        Pos2::new(thumb_x, rect.center().y),
        thumb_r,
        Stroke::new(1.5, fade(theme::divider(), opacity)),
    );
    ui.painter().circle_filled(
        Pos2::new(thumb_x, rect.center().y),
        (thumb_r - 2.0).max(1.0),
        fade(theme::brand(), opacity),
    );
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    changed
}

/// 话题：开关与三种布局预览卡。
pub(super) fn topics_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    _out: &mut GroupEditOutcome,
) {
    let lock = !data.can_change_info;
    app_card(ui, |ui| {
        plain_pad(
            ui,
            Margin {
                left: 0,
                right: 0,
                top: 8,
                bottom: 8,
            },
            |ui| {
                switch_flat_row(
                    ui,
                    &crate::i18n::tr("TopicsEnable", "Enable Topics"),
                    Some(&crate::i18n::tr(
                        "TopicsInfo",
                        "The group chat will be divided into topics created by admins and users.",
                    )),
                    lock,
                    &mut state.topics_enabled,
                );
            },
        );
    });

    ui.add_space(18.0);
    section_title(ui, &crate::i18n::tr("TopicsLayout", "Topic layout"));
    let layout_locked = lock || !state.topics_enabled;
    let width = ui.available_width();
    let compact = motion::layout_class(ui) == LayoutClass::Compact || width < 700.0;
    let cols = if compact { 1 } else { 3 };
    let gap = 12.0;
    let card_w = ((width - gap * (cols - 1) as f32) / cols as f32).max(220.0);
    let card_h = if cols == 1 { 206.0 } else { 194.0 };
    let rows = 3usize.div_ceil(cols);
    let (outer, _) = ui.allocate_exact_size(
        Vec2::new(
            width,
            rows as f32 * card_h + rows.saturating_sub(1) as f32 * gap,
        ),
        Sense::hover(),
    );
    let labels = [
        crate::i18n::tr("TopicsLayoutTabs", "Tabs"),
        crate::i18n::tr("TopicsSidebar", "Sidebar"),
        crate::i18n::tr("TopicsLayoutList", "List"),
    ];
    let icons_for_layout = [Icon::LayoutGrid, Icon::PanelLeft, Icon::List];
    for index in 0..3 {
        let col = index % cols;
        let row = index / cols;
        let rect = Rect::from_min_size(
            Pos2::new(
                outer.left() + col as f32 * (card_w + gap),
                outer.top() + row as f32 * (card_h + gap),
            ),
            Vec2::new(card_w, card_h),
        );
        let resp = ui.interact(
            rect,
            ui.scope_id().with(("topic_layout_card", index)),
            if layout_locked {
                Sense::hover()
            } else {
                Sense::click()
            },
        );
        let selected = state.topics_enabled && state.topics_layout == index;
        let selected_t = motion::toggle_amount(ui.ctx(), resp.id.with("topic_selected"), selected);
        let hover = motion::hover_amount(ui.ctx(), &resp, !layout_locked);
        let press = motion::press_amount(ui.ctx(), &resp, !layout_locked);
        let base = theme::blend(card_fill(), theme::brand_soft(), selected_t * 0.72);
        let fill = row_hover_on(base, hover * 0.55);
        let scale = 1.0 - press * 0.012;
        let paint_rect = Rect::from_center_size(rect.center(), rect.size() * scale);
        ui.painter()
            .rect_filled(paint_rect, CornerRadius::same(CARD_RADIUS), fill);
        ui.painter().rect_stroke(
            paint_rect,
            CornerRadius::same(CARD_RADIUS),
            Stroke::new(
                1.0 + selected_t * 1.5,
                theme::blend(theme::divider(), theme::brand(), selected_t),
            ),
            StrokeKind::Inside,
        );
        let preview = Rect::from_min_max(
            Pos2::new(paint_rect.left() + 12.0, paint_rect.top() + 12.0),
            Pos2::new(paint_rect.right() - 12.0, paint_rect.bottom() - 52.0),
        );
        paint_topic_preview(ui, preview, index, selected_t);

        let footer_y = paint_rect.bottom() - 34.0;
        let radio_center = Pos2::new(paint_rect.left() + 23.0, footer_y);
        ui.painter().circle_stroke(
            radio_center,
            8.0,
            Stroke::new(
                1.8,
                theme::blend(theme::text_faint(), theme::brand(), selected_t),
            ),
        );
        if selected_t > 0.01 {
            ui.painter()
                .circle_filled(radio_center, 4.2 * selected_t, theme::brand());
        }
        let label_x = radio_center.x + 16.0;
        truncate_text(
            ui,
            Pos2::new(label_x, footer_y - 9.0),
            &labels[index],
            14.0,
            theme::text_primary(),
            (paint_rect.right() - label_x - 40.0).max(40.0),
        );
        if selected_t > 0.01 {
            icons::paint(
                ui,
                Icon::Check,
                Rect::from_center_size(
                    Pos2::new(paint_rect.right() - 24.0, footer_y),
                    Vec2::splat(18.0),
                ),
                fade(theme::brand(), selected_t),
            );
        } else {
            icons::paint(
                ui,
                icons_for_layout[index],
                Rect::from_center_size(
                    Pos2::new(paint_rect.right() - 24.0, footer_y),
                    Vec2::splat(17.0),
                ),
                fade(theme::text_faint(), 0.72),
            );
        }
        if resp.hovered() && !layout_locked {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if !layout_locked && resp.clicked() {
            state.topics_layout = index;
        }
    }
    if compact {
        ui.add_space(8.0);
        page_hint(
            ui,
            &crate::i18n::tr(
                "TopicsLayoutInfo",
                "Choose how topics appear for all members.",
            ),
        );
    }
}

fn paint_topic_preview(ui: &Ui, rect: Rect, layout: usize, selected: f32) {
    if rect.width() < 40.0 || rect.height() < 36.0 {
        return;
    }
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(11),
        theme::blend(theme::card_bg(), theme::brand_soft(), selected * 0.35),
    );
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(11),
        Stroke::new(1.0, fade(theme::divider(), 0.82)),
        StrokeKind::Inside,
    );
    let accent = theme::brand();
    let muted = theme::divider();
    match layout {
        0 => {
            let tab_y = rect.top() + 12.0;
            for index in 0..3 {
                let x = rect.left() + 10.0 + index as f32 * 34.0;
                let pill = Rect::from_min_size(Pos2::new(x, tab_y), Vec2::new(28.0, 8.0));
                ui.painter().rect_filled(
                    pill,
                    CornerRadius::same(4),
                    if index == 0 {
                        accent
                    } else {
                        theme::blend(theme::card_bg(), theme::text_faint(), 0.35)
                    },
                );
            }
            let line_y = rect.top() + 27.0;
            ui.painter().rect_filled(
                Rect::from_min_max(
                    Pos2::new(rect.left() + 10.0, line_y),
                    Pos2::new(rect.right() - 10.0, line_y + 1.0),
                ),
                0.0,
                muted,
            );
            for row in 0..3 {
                let y = line_y + 9.0 + row as f32 * 15.0;
                if y + 8.0 > rect.bottom() - 7.0 {
                    break;
                }
                let avatar =
                    Rect::from_min_size(Pos2::new(rect.left() + 10.0, y), Vec2::new(8.0, 8.0));
                ui.painter()
                    .rect_filled(avatar, CornerRadius::same(3), fade(accent, 0.48));
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        Pos2::new(avatar.right() + 6.0, y + 1.0),
                        Vec2::new((rect.width() * 0.42).max(24.0), 6.0),
                    ),
                    CornerRadius::same(3),
                    muted,
                );
            }
        }
        1 => {
            let side_w = (rect.width() * 0.30).clamp(42.0, 72.0);
            let side = Rect::from_min_max(
                rect.min + Vec2::splat(7.0),
                Pos2::new(rect.left() + side_w, rect.bottom() - 7.0),
            );
            ui.painter().rect_filled(
                side,
                CornerRadius::same(8),
                theme::blend(theme::card_bg(), accent, selected * 0.08),
            );
            for row in 0..4 {
                let y = side.top() + 9.0 + row as f32 * 14.0;
                if y + 8.0 > side.bottom() - 4.0 {
                    break;
                }
                ui.painter().rect_filled(
                    Rect::from_min_size(Pos2::new(side.left() + 7.0, y), Vec2::new(8.0, 8.0)),
                    CornerRadius::same(3),
                    if row == 0 { accent } else { fade(accent, 0.28) },
                );
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        Pos2::new(side.left() + 20.0, y + 1.0),
                        Vec2::new((side.width() - 27.0).max(8.0), 6.0),
                    ),
                    CornerRadius::same(3),
                    if row == 0 { fade(accent, 0.58) } else { muted },
                );
            }
            let content_left = side.right() + 10.0;
            for row in 0..2 {
                let top = rect.top() + 13.0 + row as f32 * 30.0;
                let bubble_w = (rect.right() - content_left - 9.0).max(24.0);
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        Pos2::new(content_left, top),
                        Vec2::new(bubble_w * if row == 0 { 0.84 } else { 0.68 }, 12.0),
                    ),
                    CornerRadius::same(5),
                    if row == 0 {
                        fade(accent, 0.36 + selected * 0.22)
                    } else {
                        muted
                    },
                );
            }
        }
        _ => {
            for row in 0..3 {
                let y = rect.top() + 11.0 + row as f32 * 24.0;
                if y + 18.0 > rect.bottom() - 5.0 {
                    break;
                }
                let icon =
                    Rect::from_min_size(Pos2::new(rect.left() + 10.0, y + 1.0), Vec2::splat(14.0));
                ui.painter().rect_filled(
                    icon,
                    CornerRadius::same(5),
                    if row == 0 {
                        fade(accent, 0.88)
                    } else {
                        fade(accent, 0.24)
                    },
                );
                let text_x = icon.right() + 8.0;
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        Pos2::new(text_x, y + 1.0),
                        Vec2::new((rect.right() - text_x - 11.0).max(24.0) * 0.62, 6.0),
                    ),
                    CornerRadius::same(3),
                    if row == 0 { fade(accent, 0.68) } else { muted },
                );
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        Pos2::new(text_x, y + 10.0),
                        Vec2::new((rect.right() - text_x - 11.0).max(24.0) * 0.84, 4.0),
                    ),
                    CornerRadius::same(2),
                    fade(muted, 0.72),
                );
            }
        }
    }
}
