//! 皮肤弹层：长按肤色 emoji 后浮出的 6 档肤色选择条。
//!
//! 弹层走 Foreground Area；Esc 与外部点击的关闭由绘制侧统一处理。

use eframe::egui::{self, Color32, Id, Order, Pos2, Rect, Sense, Stroke, UiBuilder, Vec2};

use crate::data::emoji::{self, EmojiRef, SKIN_TONE_MAX};
use crate::theme;

use super::metrics::{Host, PANEL_PADDING, RADIUS, SKIN_CELL, SKIN_GLYPH};
use super::model::{Action, PickerState};
use super::paint::paint_centered_emoji;

pub(super) fn draw_skin_popover(ctx: &egui::Context, state: &mut PickerState) -> Vec<Action> {
    let mut actions = Vec::new();
    let Some(popover) = state.skin_popover.clone() else {
        state.skin_popover_rect = None;
        return actions;
    };
    let viewport = ctx.viewport_rect();
    let width = 6.0 * SKIN_CELL + 5.0 * 4.0 + PANEL_PADDING * 2.0;
    let height = SKIN_CELL + PANEL_PADDING * 2.0;
    let left = (popover.anchor.center().x - width / 2.0)
        .clamp(8.0, (viewport.width() - width - 8.0).max(8.0));
    let above = popover.anchor.top() - height - 8.0;
    let top = if above >= 8.0 {
        above
    } else {
        popover.anchor.bottom() + 8.0
    };
    let rect = Rect::from_min_size(Pos2::new(left, top), Vec2::new(width, height));
    state.skin_popover_rect = Some(rect);

    egui::Area::new(Id::unique("emoji-skin-popover"))
        .fixed_pos(rect.min)
        .order(Order::Foreground)
        .show(ctx, |ui| {
            let mut outer = ui.new_child(UiBuilder::new().max_rect(rect));
            egui::Frame::new()
                .fill(theme::glass_surface())
                .stroke(Stroke::new(1.0, theme::divider()))
                .corner_radius(egui::CornerRadius::same(RADIUS as u8))
                .shadow(theme::glass_shadow())
                .inner_margin(egui::Margin::same(PANEL_PADDING as i8))
                .show(&mut outer, |ui| {
                    ui.set_width(width - PANEL_PADDING * 2.0);
                    ui.set_height(height - PANEL_PADDING * 2.0);
                    ui.spacing_mut().item_spacing = Vec2::splat(4.0);
                    ui.horizontal_centered(|ui| {
                        for tone in 0..=SKIN_TONE_MAX {
                            let display = if tone == 0 {
                                popover.emoji.clone()
                            } else {
                                emoji::with_skin_tone(&popover.emoji, tone)
                            };
                            let (cell, response) =
                                ui.allocate_exact_size(Vec2::splat(SKIN_CELL), Sense::click());
                            if response.hovered() {
                                ui.painter().rect_filled(
                                    cell,
                                    egui::CornerRadius::same(4),
                                    theme::hover_bg(),
                                );
                            }
                            paint_centered_emoji(ui, &display, cell, SKIN_GLYPH, Color32::WHITE);
                            if response.clicked() {
                                if tone != 0 {
                                    state.skin_tone = tone;
                                }
                                let value = EmojiRef::Unicode(display);
                                state.remember(value.clone());
                                actions.push(Action::SkinTone { tone });
                                actions.push(Action::Select {
                                    host: state.host,
                                    value,
                                });
                                if !matches!(state.host, Host::Composer) {
                                    actions.push(Action::Close);
                                }
                                state.skin_popover = None;
                                state.skin_popover_rect = None;
                            }
                        }
                    });
                });
        });
    actions
}
