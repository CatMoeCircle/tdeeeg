//! 绘制：输入卡（引用/附件芯片、多行草稿、工具栏）、按钮原语、发送键形变与点阵粒子。

use super::config::AiInputConfig;
use super::types::{AiInputAction, AiInputMenu};
use super::{
    CARD_PAD_BOTTOM, CARD_PAD_TOP, CARD_PAD_X, CARD_RADIUS, MAX_TEXT_H, MIN_TEXT_H, SECTION_GAP,
    SEND_ICON, SEND_ICON_STROKE, SEND_SIZE, TOOL_H,
};
use crate::theme;
use crate::ui::components::ai_icons;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Id, Margin, Pos2, Rect, Sense, Stroke, StrokeKind,
    Ui, Vec2,
};
use std::f32::consts::PI;
use std::time::Instant;

impl super::AiInputState {
    /// 渲染一帧并返回业务动作。浮层用 egui Area 挂在当前 Ui 之外，不会被消息列表裁剪。
    pub fn show(
        &mut self,
        ui: &mut Ui,
        config: &AiInputConfig,
        context: Option<&crate::ui::components::ai_context_info::AiContextData>,
    ) -> Vec<AiInputAction> {
        self.sync(config);
        let now = Instant::now();
        self.update_glow_target();
        self.tick_animation(now);

        let text_id = self.id.with("text");
        let has_focus = ui.memory(|memory| memory.has_focus(text_id));
        let keyboard_active = has_focus || self.explicit_menu.is_some();
        let mut actions = if keyboard_active {
            self.handle_keyboard(ui, has_focus)
        } else {
            Vec::new()
        };

        if self.focus_requested {
            ui.memory_mut(|memory| memory.request_focus(text_id));
            self.focus_requested = false;
        }

        let radius = if config.radius > 0.0 {
            config.radius
        } else {
            CARD_RADIUS
        };
        let drag_active = ui.input(|input| !input.raw.hovered_files.is_empty());
        let quote = self.quote.clone();
        let attachments = self.attachments.clone();
        let border = Stroke::new(
            1.0,
            if drag_active {
                theme::brand()
            } else {
                theme::divider()
            },
        );
        // 输入卡保持半透明表面 + 描边 + 阴影 + 四角圆角。
        // 上方的白色内容区是独立一块，不与输入卡共用一张卡。
        // 拼接到上方文案区时会改用相同的不透明表面，避免交界处透底程度不同。
        // 表面色一律走 theme。
        let frame = egui::Frame::new()
            .fill(theme::composer_surface())
            .stroke(border)
            .shadow(theme::glass_shadow());
        let card = frame
            .corner_radius(CornerRadius::same(radius as u8))
            .inner_margin(Margin {
                left: CARD_PAD_X as i8,
                right: CARD_PAD_X as i8,
                top: CARD_PAD_TOP as i8,
                bottom: CARD_PAD_BOTTOM as i8,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if quote.is_some() || !attachments.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                        if let Some(name) = &quote {
                            self.draw_quote_chip(ui, name, &mut actions);
                        }
                        for (index, path) in attachments.iter().enumerate() {
                            self.draw_attachment_chip(ui, index, path);
                        }
                    });
                    ui.add_space(SECTION_GAP);
                }

                let input_width = ui.available_width();
                let scroll_salt = self.id.with("text_scroll");
                crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
                let scroll = crate::ui::components::touch_scroll::vertical(scroll_salt)
                    .auto_shrink([false, true])
                    .min_scrolled_height(MIN_TEXT_H)
                    .max_height(MAX_TEXT_H)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
                scroll.show(ui, |ui| {
                    ui.set_width(input_width);
                    let hint = crate::i18n::tr_owned(&self.placeholder);
                    let drag_hint = crate::i18n::tr_owned("own.message.release_to_attach");
                    let response = ui.add(
                        egui::TextEdit::multiline(&mut self.text)
                            .id(text_id)
                            .interactive(!config.preview)
                            .frame(egui::Frame::NONE)
                            .margin(Margin::symmetric(8, 6))
                            .align(Align2::LEFT_TOP)
                            .hint_text(if drag_active {
                                drag_hint.as_str()
                            } else {
                                hint.as_str()
                            })
                            .font(FontId::proportional(14.0))
                            .text_color(theme::text_primary())
                            .desired_width(input_width)
                            .desired_rows(1),
                    );
                    if response.changed() {
                        self.on_text_changed();
                    }
                    if response.clicked() {
                        self.dismiss();
                    }
                });

                ui.add_space(SECTION_GAP);
                let toolbar_width = ui.available_width();
                let (toolbar, _) =
                    ui.allocate_exact_size(Vec2::new(toolbar_width, TOOL_H), Sense::hover());
                self.draw_toolbar(
                    ui,
                    toolbar,
                    config.switch_button,
                    !config.preview,
                    &mut actions,
                );
                if let Some(context) = context {
                    crate::ui::components::ai_context_info::show(ui, context, false);
                }
            });

        self.last_height = card.response.rect.height();

        if !config.preview
            && has_focus
            && ui.input(|input| {
                input
                    .events
                    .iter()
                    .any(|event| matches!(event, egui::Event::PasteImage(_)))
            })
        {
            actions.push(AiInputAction::Attach);
        }
        if !config.preview {
            for path in ui.input(|input| {
                input
                    .raw
                    .dropped_files
                    .iter()
                    .map(|file| file.path().to_path_buf())
                    .collect::<Vec<_>>()
            }) {
                self.add_attachment(path.to_string_lossy().into_owned());
            }
        }

        let maxed = self.effort_maxed();
        if self.max_alpha > 0.002 {
            paint_card_gradient(ui, card.response.rect, radius, self.max_alpha);
        }
        if maxed || self.typing_energy > 0.02 {
            paint_sparkles(
                ui,
                card.response.rect,
                now,
                self.created_at,
                maxed,
                self.typing_energy,
                &self.sparks,
            );
        }

        let open = if config.preview {
            None
        } else {
            self.open_menu()
        };
        if let Some(open) = open {
            actions.extend(self.show_overlay(ui, card.response.rect, open, now));
        }

        if self.needs_repaint(now) {
            ui.ctx()
                .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
        }
        actions
    }

    fn draw_quote_chip(&mut self, ui: &mut Ui, name: &str, actions: &mut Vec<AiInputAction>) {
        let token = crate::i18n::tr_owned("own.overlays.reply_to_message").replace("{'@'}", "@");
        let text = format!("{token} {name}");
        let text_w = measure_raw(ui, &text, 12.0).min(200.0);
        let width = 54.0 + text_w;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), theme::hover_bg());
        let icon_rect = Rect::from_min_size(
            Pos2::new(rect.left() + 8.0, rect.center().y - 6.0),
            Vec2::splat(12.0),
        );
        icons::paint(ui, Icon::Reply, icon_rect, theme::brand());
        let label_rect = Rect::from_min_size(
            Pos2::new(icon_rect.right() + 6.0, rect.top() + 3.0),
            Vec2::new(text_w, 20.0),
        );
        paint_truncated_raw(
            ui,
            Pos2::new(label_rect.left(), label_rect.center().y),
            &text,
            12.0,
            theme::brand(),
            text_w,
        );
        let label = ui.interact(label_rect, self.id.with("quote_jump"), Sense::click());
        let label_clicked = label.clicked();
        label.on_hover_cursor(egui::CursorIcon::PointingHand);
        if label_clicked {
            actions.push(AiInputAction::JumpQuote);
        }
        let close_rect = Rect::from_center_size(
            Pos2::new(rect.right() - 13.0, rect.center().y),
            Vec2::splat(18.0),
        );
        let close = ui.interact(close_rect, self.id.with("quote_close"), Sense::click());
        if close.hovered() {
            ui.painter().rect_filled(
                close_rect,
                CornerRadius::same(5),
                tint(theme::text_primary(), 0.10),
            );
        }
        icons::paint(
            ui,
            Icon::Close,
            close_rect.shrink(4.0),
            theme::text_primary(),
        );
        let close_clicked = close.clicked();
        close.on_hover_cursor(egui::CursorIcon::PointingHand);
        if close_clicked {
            self.quote = None;
        }
    }

    fn draw_attachment_chip(&mut self, ui: &mut Ui, index: usize, path: &str) {
        let name = basename(path);
        let text_w = measure_raw(ui, &name, 12.0).min(144.0);
        let width = 54.0 + text_w;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), theme::hover_bg());
        let icon_rect = Rect::from_min_size(
            Pos2::new(rect.left() + 8.0, rect.center().y - 6.0),
            Vec2::splat(12.0),
        );
        icons::paint(ui, Icon::FileText, icon_rect, theme::text_primary());
        let label_rect = Rect::from_min_size(
            Pos2::new(icon_rect.right() + 6.0, rect.top() + 3.0),
            Vec2::new(text_w, 20.0),
        );
        paint_truncated_raw(
            ui,
            Pos2::new(label_rect.left(), label_rect.center().y),
            &name,
            12.0,
            theme::text_primary(),
            text_w,
        );
        let close_rect = Rect::from_center_size(
            Pos2::new(rect.right() - 13.0, rect.center().y),
            Vec2::splat(18.0),
        );
        let close = ui.interact(
            close_rect,
            self.id.with(("attachment_close", index)),
            Sense::click(),
        );
        if close.hovered() {
            ui.painter().rect_filled(
                close_rect,
                CornerRadius::same(5),
                tint(theme::text_primary(), 0.10),
            );
        }
        icons::paint(
            ui,
            Icon::Close,
            close_rect.shrink(4.0),
            theme::text_primary(),
        );
        let close_clicked = close.clicked();
        close.on_hover_cursor(egui::CursorIcon::PointingHand);
        if close_clicked {
            self.remove_attachment(index);
        }
    }

    fn draw_toolbar(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        switch_button: bool,
        interactive: bool,
        actions: &mut Vec<AiInputAction>,
    ) {
        let open = if interactive { self.open_menu() } else { None };
        let can_think = self.can_think();
        let maxed = self.effort_maxed();
        let groups_empty = self.groups.is_empty();
        let model_label = if groups_empty {
            crate::i18n::tr_owned("own.common.not_configured")
        } else {
            self.current()
                .map(|(_, model)| model.name.clone())
                .unwrap_or_default()
        };
        let effort = self.effort_label();
        let right_w = SEND_SIZE
            + if switch_button { TOOL_H + 4.0 } else { 0.0 }
            + if self.chat_id != 0 { TOOL_H + 4.0 } else { 0.0 };
        let effort_w = 50.0 + measure_raw(ui, &effort, 12.0);
        let non_model_left = TOOL_H + 4.0 + if can_think { effort_w + 4.0 } else { 0.0 };
        let model_room = (rect.width() - right_w - non_model_left - 4.0).max(0.0);
        let label_room = if groups_empty {
            (model_room - 16.0).max(0.0).min(160.0)
        } else {
            (model_room - 52.0).max(0.0).min(160.0)
        };
        let model_label_w = measure_raw(ui, &model_label, 12.0).min(label_room);
        let model_w = if groups_empty {
            16.0 + model_label_w
        } else {
            52.0 + model_label_w
        };

        let mut x = rect.left();
        if tool_button(
            ui,
            Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::splat(TOOL_H)),
            self.id.with("plus"),
            Icon::Plus,
            open == Some(AiInputMenu::Sources),
            interactive,
        ) {
            self.toggle_menu(AiInputMenu::Sources);
        }
        x += TOOL_H + 4.0;
        if model_button(
            ui,
            Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(model_w, TOOL_H)),
            self.id.with("model"),
            &model_label,
            self.current().and_then(|(group, _)| group.icon),
            groups_empty,
            open == Some(AiInputMenu::Models),
            label_room,
            interactive,
        ) {
            self.toggle_menu(AiInputMenu::Models);
        }
        x += model_w + 4.0;
        if can_think
            && effort_button(
                ui,
                Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(effort_w, TOOL_H)),
                self.id.with("effort"),
                &effort,
                open == Some(AiInputMenu::Effort),
                maxed,
                interactive,
            )
        {
            self.toggle_menu(AiInputMenu::Effort);
        }

        let send_rect = Rect::from_min_size(
            Pos2::new(rect.right() - SEND_SIZE, rect.top()),
            Vec2::splat(SEND_SIZE),
        );
        let primary_down = ui.input(|input| input.pointer.primary_down());
        let pointer_inside = ui.input(|input| {
            input
                .pointer
                .latest_pos()
                .map(|pos| send_rect.contains(pos))
                .unwrap_or(false)
        });
        if interactive && self.armed() && primary_down && pointer_inside {
            self.pressed = true;
        }
        if !interactive || !primary_down || !pointer_inside {
            self.pressed = false;
        }
        let send = ui.interact(send_rect, self.id.with("send"), Sense::click());
        paint_send_button(
            ui,
            send_rect,
            self.armed(),
            self.press,
            self.morph,
            self.morph_dir,
        );
        let send_clicked = send.clicked() && interactive;
        if self.armed() && interactive {
            send.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        if send_clicked {
            actions.extend(self.send_or_stop());
        }

        let mut right_x = rect.right() - SEND_SIZE - TOOL_H - 4.0;
        if self.chat_id != 0 {
            if tool_button(
                ui,
                Rect::from_min_size(Pos2::new(right_x, rect.top()), Vec2::splat(TOOL_H)),
                self.id.with("conversations"),
                Icon::Archive,
                false,
                interactive,
            ) {
                actions.push(AiInputAction::Conversations);
            }
            right_x -= TOOL_H + 4.0;
        }
        if switch_button
            && tool_button(
                ui,
                Rect::from_min_size(Pos2::new(right_x, rect.top()), Vec2::splat(TOOL_H)),
                self.id.with("switch_message"),
                Icon::MessagesSquare,
                false,
                interactive,
            )
        {
            actions.push(AiInputAction::SwitchMessage);
        }
    }
}

fn basename(path: &str) -> String {
    path.replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .to_owned()
}

pub(super) fn tint(color: Color32, alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        ((color.a() as f32 * alpha.clamp(0.0, 1.0)).round() as u8).min(color.a()),
    )
}

pub(super) fn measure_raw(ui: &Ui, text: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            FontId::proportional(size),
            theme::text_primary(),
        )
        .size()
        .x
}

pub(super) fn measure_label(ui: &Ui, text: &str, size: f32) -> f32 {
    measure_raw(ui, &crate::i18n::tr_owned(text), size)
}

pub(super) fn paint_truncated_raw(
    ui: &Ui,
    center: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    max_width: f32,
) {
    if max_width <= 0.0 || text.is_empty() {
        return;
    }
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::text::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_width;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    let row_h = ui
        .ctx()
        .fonts_mut(|fonts| fonts.row_height(&FontId::proportional(size)));
    ui.painter()
        .galley(Pos2::new(center.x, center.y - row_h * 0.5), galley, color);
}

pub(super) fn label_at(ui: &Ui, pos: Pos2, text: &str, size: f32, color: Color32) {
    let row_h = ui
        .ctx()
        .fonts_mut(|fonts| fonts.row_height(&FontId::proportional(size)));
    widgets::text(ui, Pos2::new(pos.x, pos.y - row_h * 0.5), text, size, color);
}

pub(super) fn paint_centered_raw(ui: &Ui, center: Pos2, text: &str, size: f32, color: Color32) {
    let width = measure_raw(ui, text, size);
    paint_truncated_raw(
        ui,
        Pos2::new(center.x - width * 0.5, center.y),
        text,
        size,
        color,
        width,
    );
}

fn tool_button(ui: &mut Ui, rect: Rect, id: Id, icon: Icon, on: bool, interactive: bool) -> bool {
    let response = ui.interact(
        rect,
        id,
        if interactive {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if on || (interactive && response.hovered()) {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), theme::hover_bg());
    }
    icons::paint(
        ui,
        icon,
        rect.shrink(6.0),
        if on {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
    );
    let clicked = response.clicked() && interactive;
    if interactive {
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    clicked
}

fn model_button(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    label: &str,
    icon: Option<&str>,
    disabled: bool,
    open: bool,
    label_room: f32,
    interactive: bool,
) -> bool {
    if disabled {
        label_at(
            ui,
            Pos2::new(rect.left() + 8.0, rect.center().y),
            label,
            12.0,
            theme::text_muted(),
        );
        return false;
    }
    let response = ui.interact(
        rect,
        id,
        if interactive {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if open || (interactive && response.hovered()) {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), theme::hover_bg());
    }
    let mut x = rect.left() + 8.0;
    if let Some(key) = icon {
        ai_icons::paint(
            ui,
            key,
            Rect::from_center_size(Pos2::new(x + 8.0, rect.center().y), Vec2::splat(16.0)),
        );
        x += 20.0;
    }
    let label_w = measure_raw(ui, label, 12.0).min(label_room);
    paint_truncated_raw(
        ui,
        Pos2::new(x, rect.center().y),
        label,
        12.0,
        if open {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
        label_w,
    );
    icons::paint(
        ui,
        Icon::ChevronDown,
        Rect::from_center_size(
            Pos2::new(rect.right() - 14.0, rect.center().y),
            Vec2::splat(12.0),
        ),
        if open {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
    );
    let clicked = response.clicked() && interactive;
    if interactive {
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    clicked
}

fn effort_button(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    label: &str,
    open: bool,
    maxed: bool,
    interactive: bool,
) -> bool {
    let response = ui.interact(
        rect,
        id,
        if interactive {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if open || (interactive && response.hovered()) {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), theme::hover_bg());
    }
    let color = if maxed {
        theme::brand()
    } else if open {
        theme::text_primary()
    } else {
        theme::text_muted()
    };
    icons::paint(
        ui,
        Icon::Sparkles,
        Rect::from_center_size(
            Pos2::new(rect.left() + 15.0, rect.center().y),
            Vec2::splat(14.0),
        ),
        color,
    );
    let label_w = measure_raw(ui, label, 12.0);
    paint_truncated_raw(
        ui,
        Pos2::new(rect.left() + 26.0, rect.center().y),
        label,
        12.0,
        color,
        label_w,
    );
    icons::paint(
        ui,
        Icon::ChevronDown,
        Rect::from_center_size(
            Pos2::new(rect.right() - 14.0, rect.center().y),
            Vec2::splat(12.0),
        ),
        color,
    );
    let clicked = response.clicked() && interactive;
    if interactive {
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    clicked
}

pub(super) fn morph_icon_points(t: f32, scale: f32, direction: f32) -> Vec<Pos2> {
    const ARROW_UP: [f32; 14] = [
        12.0, 4.5, 18.5, 11.0, 14.25, 11.0, 14.25, 19.5, 9.75, 19.5, 9.75, 11.0, 5.5, 11.0,
    ];
    const SQUARE: [f32; 14] = [
        12.0, 6.0, 18.0, 6.0, 18.0, 12.0, 18.0, 18.0, 6.0, 18.0, 6.0, 12.0, 6.0, 6.0,
    ];
    let t = t.clamp(0.0, 1.0);
    let goo = (t * PI).sin();
    let angle = (direction * 8.0 * goo).to_radians();
    let (sin, cos) = angle.sin_cos();
    let sx = 1.0 - 0.12 * goo;
    let sy = 1.0 / sx;
    let mut points = Vec::with_capacity(ARROW_UP.len() / 2);
    let mut index = 0;
    while index < ARROW_UP.len() {
        let x = (ARROW_UP[index] + (SQUARE[index] - ARROW_UP[index]) * t - 12.0) * scale * sx;
        let y = (ARROW_UP[index + 1] + (SQUARE[index + 1] - ARROW_UP[index + 1]) * t - 12.0)
            * scale
            * sy;
        points.push(Pos2::new(x * cos - y * sin, x * sin + y * cos));
        index += 2;
    }
    points
}

/// 图标描边半宽（pt）：SVG 的 `stroke-width=2`（用户单位）换算到 pt 后取一半。
///
/// 发送图标按 SVG 规格画：`viewBox="0 0 24 24"`、`fill + stroke-width 2`、
/// `stroke-linejoin: round`，即「填充 + 居中描边 2」，合计粗细是纯填充的
/// 两倍多一点。egui 侧按 `polygon ⊕ 半径 r 的圆` 画（Minkowski），等价于 SVG 的
/// 「填充 + 圆角描边」，不会像 `PathStroke` 的斜接那样在箭头尖角拉出长刺。
pub(super) fn send_icon_half_stroke(scale: f32) -> f32 {
    SEND_ICON_STROKE * 0.5 * SEND_ICON / 24.0 * scale
}

/// 发送 / 停止图标拆成的三块**凸**多边形（顶点下表见 [morph_icon_points]）。
///
/// path 是一条 7 点闭合折线，形状自交于两个内凹的肩角（P2 / P5）。epaint 的
/// `Shape::Path` 填充只支持凸多边形（内部按顶点 0 扇形三角化），直接填这条折线会把
/// 拆成「箭头右半 / 箭头左半 / 竖杆」三块凸多边形后，并集保持一致
/// 而且三块在形变两端都是凸的（矩形与三角形），中间帧也不会退化成凹多边形。
pub(super) fn morph_icon_pieces(t: f32, scale: f32, direction: f32) -> [Vec<Pos2>; 3] {
    let p = morph_icon_points(t, scale, direction);
    [
        vec![p[0], p[1], p[2]],
        vec![p[0], p[6], p[5]],
        vec![p[2], p[3], p[4], p[5]],
    ]
}

/// 画一块图标多边形：填充区 ∪ 每条边的外扩矩形 ∪ 每个顶点的外扩圆。
///
/// 三者并集正好等于「多边形 ⊕ 半径 half 的圆」，也就是 SVG 的 fill + 居中圆角描边；
/// 分形状画是为了让 epaint 始终只处理凸多边形（填色不做三角剖分）。
fn paint_icon_piece(ui: &Ui, piece: &[Pos2], half: f32, fill: Color32) {
    if piece.len() < 3 {
        return;
    }
    let painter = ui.painter();
    painter.add(egui::Shape::convex_polygon(
        piece.to_vec(),
        fill,
        egui::epaint::PathStroke::NONE,
    ));
    if half <= 0.0 {
        return;
    }
    for index in 0..piece.len() {
        let a = piece[index];
        let b = piece[(index + 1) % piece.len()];
        let edge = b - a;
        let len = edge.length();
        if len > f32::EPSILON {
            let normal = Vec2::new(-edge.y, edge.x) / len * half;
            painter.add(egui::Shape::convex_polygon(
                vec![a + normal, b + normal, b - normal, a - normal],
                fill,
                egui::epaint::PathStroke::NONE,
            ));
        }
        painter.circle_filled(a, half, fill);
    }
}

/// CSS `box-shadow: 0 1px 6px color-mix(in srgb, brand 45%, transparent)` 的同心圆近似。
///
/// 颜色比 重得多，正是按钮显粗的第二处来源。这里按 6px 模糊的高斯衰减排 5 圈，
/// 叠加后的边缘不透明度约 0.45。
const SEND_SHADOW_RINGS: [(f32, u8); 5] = [(3.0, 12), (2.4, 22), (1.8, 34), (1.2, 48), (0.6, 62)];

fn paint_send_button(ui: &Ui, rect: Rect, armed: bool, press: f32, morph: f32, direction: f32) {
    // 按钮 `disabled:[opacity:0.55]`。
    let dim = if armed { 1.0 } else { 0.55 };
    let brand = tint(theme::brand(), dim);
    let ink = tint(theme::on_brand(), dim);
    // `active:[transform:scale(0.96)]`。
    let scale = press.clamp(0.9, 1.0);
    let center = rect.center();
    let radius = rect.width() * 0.5 * scale;
    // box-shadow 0 1px 6px：整体下移 1pt，由内向外递减。
    let shadow_center = Pos2::new(center.x, center.y + 1.0);
    for (grow, alpha) in SEND_SHADOW_RINGS {
        let strength = alpha as f32 / 255.0 * dim;
        ui.painter().circle_filled(
            shadow_center,
            (radius + grow) * scale,
            tint(brand, strength),
        );
    }
    ui.painter().circle_filled(center, radius, brand);
    let icon_scale = SEND_ICON / 24.0 * scale;
    let half = send_icon_half_stroke(scale);
    for piece in morph_icon_pieces(morph, icon_scale, direction) {
        let points: Vec<Pos2> = piece
            .into_iter()
            .map(|point| center + point.to_vec2())
            .collect();
        paint_icon_piece(ui, &points, half, ink);
    }
}

fn paint_card_gradient(ui: &Ui, card: Rect, radius: f32, alpha: f32) {
    let height = (card.height() * 0.40).max(1.0);
    let strips = 20;
    for i in 0..strips {
        let k = i as f32 / strips as f32;
        let strip_h = height / strips as f32 + 0.5;
        let y = card.bottom() - height + k * height;
        let strip = Rect::from_min_size(
            Pos2::new(card.left() + 1.0, y),
            Vec2::new((card.width() - 2.0).max(0.0), strip_h),
        );
        ui.painter()
            .rect_filled(strip, 0, tint(theme::brand(), 0.035 * alpha * (1.0 - k)));
    }
    ui.painter().rect_stroke(
        card,
        CornerRadius::same(radius as u8),
        Stroke::new(1.0, tint(theme::brand(), 0.22 * alpha)),
        StrokeKind::Inside,
    );
}

pub(super) fn hash01(mut value: u32) -> f32 {
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^= value >> 16;
    value as f32 / u32::MAX as f32
}

fn paint_sparkles(
    ui: &mut Ui,
    card: Rect,
    now: Instant,
    epoch: Instant,
    maxed: bool,
    energy: f32,
    sparks: &[super::state::AiSpark],
) {
    let previous = ui.clip_rect();
    let clip = previous.intersect(card);
    ui.set_clip_rect(clip);
    let time = now.duration_since(epoch).as_secs_f32();
    for spark in sparks {
        let k = (spark.age / spark.span).clamp(0.0, 1.0);
        let x0 = spark.x * card.width();
        let span = card.height() + 30.0;
        let travel = k * span;
        let y = card.bottom() + 3.0 - travel;
        let x = card.left() + x0 + (time * 1.2 + spark.phase).sin() * spark.sway;
        let life = (travel / span * PI).sin().max(0.0);
        let edge = ((y - card.top()) / 14.0)
            .min((card.bottom() - y) / 14.0)
            .clamp(0.0, 1.0);
        let twinkle = 0.72 + 0.28 * (time * 5.0 + spark.phase).sin();
        let alpha = life
            * edge
            * twinkle
            * (if maxed { 0.72 } else { 0.40 + energy * 0.20 }).clamp(0.0, 1.0);
        let radius = spark.r * twinkle * (1.0 + energy * 0.35);
        if alpha > 0.01 {
            ui.painter().circle_filled(
                Pos2::new(x, y),
                radius * 3.0,
                tint(theme::brand(), alpha * 0.12),
            );
            ui.painter()
                .circle_filled(Pos2::new(x, y), radius, tint(theme::brand(), alpha));
        }
    }
    ui.set_clip_rect(previous);
}
