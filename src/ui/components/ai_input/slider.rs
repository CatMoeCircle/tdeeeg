//! 思考等级面板：档位标签、胶囊标题、滑条几何与填充、刻度、旋钮与拉满点阵漂移。

use super::paint::{hash01, label_at, measure_label, measure_raw, paint_centered_raw, tint};
use super::{SLIDER_EDGE, SLIDER_H};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use eframe::egui::{self, CornerRadius, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use std::f32::consts::PI;
use std::time::Instant;

impl super::AiInputState {
    pub(super) fn draw_effort_panel(&mut self, ui: &mut Ui, size: Vec2, now: Instant) {
        // Frame 的外框宽 = 内容宽 + 左右内边距 28 + 两侧描边 2；按实际面板宽度反推
        // 内容宽，窄屏下弹层被视口夹窄时控件跟着收窄而不是溢出。
        let content_w = (size.x - 30.0).max(80.0);
        egui::Frame::new()
            .fill(theme::card_bg())
            .stroke(Stroke::new(1.0, theme::divider()))
            .corner_radius(CornerRadius::same(12))
            .shadow(theme::glass_shadow())
            .inner_margin(Margin {
                left: 14,
                right: 14,
                top: 12,
                bottom: 14,
            })
            .show(ui, |ui| {
                ui.set_width(content_w);
                let labels = self.effort_labels();
                let index = self.effort_index.min(labels.len().saturating_sub(1));
                let maxed = labels.len() > 1 && index == labels.len() - 1;
                let level = labels.get(index).cloned().unwrap_or_default();

                let (header, _) =
                    ui.allocate_exact_size(Vec2::new(content_w, 20.0), Sense::hover());
                label_at(
                    ui,
                    Pos2::new(header.left(), header.center().y),
                    "own.common.effort",
                    13.0,
                    theme::text_muted(),
                );
                let title_w = measure_label(ui, "own.common.effort", 13.0);
                let capsule_w = measure_raw(ui, &level, 12.0) + 12.0;
                let capsule = Rect::from_min_size(
                    Pos2::new(header.left() + title_w + 8.0, header.top()),
                    Vec2::new(capsule_w, 20.0),
                );
                ui.painter().rect_filled(
                    capsule,
                    CornerRadius::same(6),
                    if maxed {
                        tint(theme::brand(), 0.18)
                    } else {
                        theme::hover_bg()
                    },
                );
                paint_centered_raw(
                    ui,
                    capsule.center(),
                    &level,
                    12.0,
                    if maxed {
                        theme::brand()
                    } else {
                        theme::text_primary()
                    },
                );
                icons::paint(
                    ui,
                    Icon::CircleQuestionMark,
                    Rect::from_center_size(
                        Pos2::new(header.right() - 7.0, header.center().y),
                        Vec2::splat(14.0),
                    ),
                    theme::text_muted(),
                );

                ui.add_space(10.0);
                let (hint, _) = ui.allocate_exact_size(Vec2::new(content_w, 16.0), Sense::hover());
                label_at(
                    ui,
                    Pos2::new(hint.left(), hint.center().y),
                    "own.common.faster",
                    12.0,
                    theme::text_muted(),
                );
                let smarter_w = measure_label(ui, "own.common.smarter", 12.0);
                label_at(
                    ui,
                    Pos2::new(hint.right() - smarter_w, hint.center().y),
                    "own.common.smarter",
                    12.0,
                    theme::text_muted(),
                );

                ui.add_space(6.0);
                let (slider, _) =
                    ui.allocate_exact_size(Vec2::new(content_w, SLIDER_H), Sense::hover());
                let response = ui.interact(
                    slider,
                    self.id.with("effort_slider"),
                    Sense::click_and_drag(),
                );
                let pointer_down = ui.input(|input| {
                    input.pointer.primary_down()
                        && input
                            .pointer
                            .latest_pos()
                            .map(|pos| slider.contains(pos))
                            .unwrap_or(false)
                });
                if response.clicked() || response.dragged() || pointer_down {
                    if let Some(pos) = response
                        .interact_pointer_pos()
                        .or_else(|| ui.input(|input| input.pointer.latest_pos()))
                    {
                        self.set_effort(slider_index(pos.x, slider, labels.len()));
                        ui.ctx().request_repaint();
                    }
                }
                response.on_hover_cursor(egui::CursorIcon::PointingHand);

                let display = self
                    .effort_display
                    .clamp(0.0, labels.len().saturating_sub(1) as f32);
                let knob_x = slider_step(display, labels.len(), content_w);
                let fill_w = slider_fill_width(display, labels.len(), content_w);
                ui.painter()
                    .rect_filled(slider, CornerRadius::same(11), theme::segmented_track());
                if fill_w > 0.0 {
                    ui.painter().rect_filled(
                        Rect::from_min_size(slider.min, Vec2::new(fill_w, SLIDER_H)),
                        CornerRadius::same(11),
                        if maxed {
                            tint(theme::brand(), 0.35)
                        } else {
                            tint(theme::text_primary(), 0.18)
                        },
                    );
                }
                if maxed {
                    paint_drift(ui, slider, now, self.created_at);
                }
                if !maxed {
                    for (i, _) in labels.iter().enumerate() {
                        let tick_h = 6.0 + i as f32 * 2.0;
                        let tick = Rect::from_center_size(
                            Pos2::new(
                                slider.left() + slider_step(i as f32, labels.len(), content_w),
                                slider.center().y,
                            ),
                            Vec2::new(3.0, tick_h),
                        );
                        ui.painter().rect_filled(
                            tick,
                            CornerRadius::same(2),
                            if i == index {
                                theme::card_bg()
                            } else {
                                tint(theme::text_primary(), 0.30)
                            },
                        );
                    }
                }
                let knob = Rect::from_center_size(
                    Pos2::new(slider.left() + knob_x, slider.center().y),
                    Vec2::new(14.0, 28.0),
                );
                ui.painter()
                    .add(theme::glass_shadow().as_shape(knob, CornerRadius::same(7)));
                ui.painter().rect_filled(
                    knob,
                    CornerRadius::same(7),
                    if maxed {
                        theme::brand()
                    } else {
                        theme::text_primary()
                    },
                );
            });
    }
}

fn slider_step(position: f32, count: usize, width: f32) -> f32 {
    let denom = count.saturating_sub(1).max(1) as f32;
    SLIDER_EDGE + (width - 2.0 * SLIDER_EDGE).max(0.0) * (position / denom)
}

pub(super) fn slider_index(x: f32, rect: Rect, count: usize) -> usize {
    if count < 2 {
        return 0;
    }
    let local = x - rect.left();
    let usable = (rect.width() - 2.0 * SLIDER_EDGE).max(1.0);
    let k = ((local - SLIDER_EDGE) / usable).clamp(0.0, 1.0);
    (k * (count - 1) as f32).round() as usize
}

pub(super) fn slider_fill_width(display: f32, count: usize, width: f32) -> f32 {
    if count < 2 {
        return 0.0;
    }
    let position = display.clamp(0.0, (count - 1) as f32);
    if position >= (count - 1) as f32 - 0.001 {
        width
    } else {
        slider_step(position, count, width) + 7.0
    }
}

fn paint_drift(ui: &mut Ui, slider: Rect, now: Instant, epoch: Instant) {
    let previous = ui.clip_rect();
    let clip = previous.intersect(slider);
    ui.set_clip_rect(clip);
    let time = now.duration_since(epoch).as_secs_f32();
    for i in 0..18 {
        let seed = i as u32 + 1;
        let span = slider.width() + 8.0;
        let x = (hash01(seed.wrapping_mul(19)) * span + time * (45.0 + hash01(seed) * 45.0)) % span
            - 4.0;
        let y = 2.0 + hash01(seed.wrapping_mul(43)) * (slider.height() - 4.0).max(1.0);
        let k = ((x + 4.0) / span).clamp(0.0, 1.0);
        let edge = (y / 5.0).min((slider.height() - y) / 5.0).clamp(0.0, 1.0);
        let alpha = (k * PI).sin().max(0.0) * edge * 0.8;
        ui.painter().circle_filled(
            Pos2::new(slider.left() + x, slider.top() + y),
            0.8 + hash01(seed) * 1.0,
            tint(theme::brand(), alpha),
        );
    }
    ui.set_clip_rect(previous);
}
