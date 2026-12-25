//! 浮层菜单：@ 来源 / / 命令 / 模型供应商列表，含行命中、键盘导航与浮层定位。

use super::paint::{label_at, measure_raw, paint_truncated_raw, tint};
use super::types::{AiInputAction, AiInputMenu, AiInputRow, AiInputRowIcon, Token, TokenKind};
use super::{
    ease_out_quint, EFFORT_MENU_H, EFFORT_MENU_W, HEADER_H, MENU_GAP, MENU_MAX_H, MENU_PAD,
    MODEL_MENU_W, ROW_H,
};
use crate::theme;
use crate::ui::components::ai_icons;
use crate::ui::components::icons::{self, Icon};
use eframe::egui::{self, CornerRadius, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use std::time::Instant;

impl super::AiInputState {
    pub(super) fn default_active_key(&self) -> String {
        if self.open_menu() == Some(AiInputMenu::Models) {
            let current = self.current_row_key();
            if !current.is_empty() {
                return current;
            }
        }
        self.rows()
            .into_iter()
            .find(|row| !row.header)
            .map(|row| row.key)
            .unwrap_or_default()
    }

    pub(super) fn toggle_menu(&mut self, menu: AiInputMenu) {
        if menu == AiInputMenu::Effort && !self.can_think() {
            return;
        }
        let opening = self.explicit_menu != Some(menu);
        self.explicit_menu = if opening { Some(menu) } else { None };
        self.dismissed_token = self.token().is_some();
        self.menu_opened = opening.then(Instant::now);
        self.active_key = if opening {
            self.default_active_key()
        } else {
            String::new()
        };
    }

    pub(super) fn close_menus(&mut self) {
        self.explicit_menu = None;
        self.menu_opened = None;
    }

    pub(super) fn dismiss(&mut self) {
        self.close_menus();
        self.dismissed_token = true;
        self.active_key.clear();
    }

    pub(super) fn move_active(&mut self, step: isize) {
        let rows = self.rows();
        let pickable: Vec<&AiInputRow> = rows.iter().filter(|row| !row.header).collect();
        if pickable.is_empty() {
            return;
        }
        let index = pickable
            .iter()
            .position(|row| row.key == self.active_key)
            .unwrap_or(0);
        let len = pickable.len() as isize;
        let next = (index as isize + step).rem_euclid(len) as usize;
        self.active_key = pickable[next].key.clone();
    }

    fn pick_row(&mut self, key: &str) -> Option<AiInputAction> {
        let open = self.open_menu()?;
        let row = self.rows().into_iter().find(|row| row.key == key)?;
        if row.header || row.disabled {
            return None;
        }
        if open == AiInputMenu::Models {
            let rest = row.key.strip_prefix("m:")?;
            let mut parts = rest.splitn(2, '/');
            let provider = parts.next()?.parse::<usize>().ok()?;
            let model = parts.next()?.parse::<usize>().ok()?;
            self.select_model(provider, model);
            return None;
        }

        let token = self.token();
        let head = token
            .as_ref()
            .map(|token| self.text[..token.start.min(self.text.len())].to_owned())
            .unwrap_or_else(|| self.text.clone());
        if row.attach {
            self.text = head.trim_end().to_owned();
            self.close_menus();
            self.dismissed_token = true;
            self.active_key.clear();
            self.focus_requested = true;
            return Some(AiInputAction::Attach);
        }

        let insert = if open == AiInputMenu::Sources {
            format!("@{} ", row.name)
        } else {
            format!("{} ", row.name)
        };
        self.text = format!("{head}{insert}");
        self.close_menus();
        self.dismissed_token = false;
        self.active_key = self.default_active_key();
        self.typing_energy = (self.typing_energy + 0.22).min(1.6);
        self.focus_requested = true;
        None
    }

    pub(super) fn handle_keyboard(&mut self, ui: &mut Ui, has_focus: bool) -> Vec<AiInputAction> {
        let open = self.open_menu();
        if open.is_some() && consume_key(ui, egui::Key::Escape) {
            self.dismiss();
            return Vec::new();
        }
        match open {
            Some(AiInputMenu::Sources | AiInputMenu::Command | AiInputMenu::Models) => {
                if consume_key(ui, egui::Key::ArrowUp) {
                    self.move_active(-1);
                } else if consume_key(ui, egui::Key::ArrowDown) {
                    self.move_active(1);
                } else if consume_key(ui, egui::Key::Tab) {
                    let key = self.active_key.clone();
                    return self.pick_row(&key).into_iter().collect();
                } else if consume_key(ui, egui::Key::Enter) {
                    let key = self.active_key.clone();
                    if self.rows().iter().any(|row| row.key == key) {
                        return self.pick_row(&key).into_iter().collect();
                    }
                    return self.send_or_stop();
                }
            }
            Some(AiInputMenu::Effort) => {
                if consume_key(ui, egui::Key::ArrowLeft) || consume_key(ui, egui::Key::ArrowDown) {
                    self.set_effort(self.effort_index.saturating_sub(1));
                } else if consume_key(ui, egui::Key::ArrowRight)
                    || consume_key(ui, egui::Key::ArrowUp)
                {
                    self.set_effort(self.effort_index.saturating_add(1));
                } else if consume_key(ui, egui::Key::Home) {
                    self.set_effort(0);
                } else if consume_key(ui, egui::Key::End) {
                    self.set_effort(usize::MAX);
                } else if consume_key(ui, egui::Key::Enter) {
                    self.close_menus();
                }
            }
            None => {
                // 运行中输入框有内容时 Enter 发送插话；要停止用 Esc（按钮在有草稿时也是发送）。
                if has_focus && self.busy && consume_key(ui, egui::Key::Escape) {
                    return vec![AiInputAction::Stop];
                }
                if has_focus
                    && ui.input(|input| input.modifiers.is_none())
                    && consume_key(ui, egui::Key::Enter)
                {
                    return self.send_or_stop();
                }
            }
        }
        Vec::new()
    }

    pub(super) fn show_overlay(
        &mut self,
        ui: &mut Ui,
        bar_rect: Rect,
        open: AiInputMenu,
        now: Instant,
    ) -> Vec<AiInputAction> {
        // 软键盘是独立面板压在窗口底部，viewport 本身不扣键盘：菜单必须按键盘上沿定位，
        // 否则手机上会画到键盘后面。
        #[cfg(target_os = "android")]
        let viewport = {
            let mut viewport = ui.ctx().viewport_rect();
            let ppp = ui.ctx().pixels_per_point();
            viewport.max.y -= crate::app_lifecycle::ime_inset_points(ppp);
            viewport
        };
        #[cfg(not(target_os = "android"))]
        let viewport = ui.ctx().viewport_rect();
        let rows = self.rows();
        let panel_rect = menu_rect(bar_rect, open, &rows, viewport);
        let pop = self
            .menu_opened
            .map(|start| ease_out_quint(((now - start).as_secs_f32() / 0.18).clamp(0.0, 1.0)))
            .unwrap_or(1.0);
        let mut actions = Vec::new();

        egui::Area::new(self.id.with("menu_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::ZERO)
            .interactable(true)
            .show(ui.ctx(), |ui| {
                let response = ui.allocate_rect(viewport, Sense::click());
                if response.clicked() {
                    if let Some(pos) = response.interact_pointer_pos() {
                        if bar_rect.contains(pos) {
                            self.focus_requested = true;
                        }
                    }
                    self.dismiss();
                }
            });

        egui::Area::new(self.id.with("menu_panel"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(
                panel_rect.left(),
                panel_rect.top() + 4.0 * (1.0 - pop),
            ))
            .interactable(true)
            .show(ui.ctx(), |ui| {
                ui.set_width(panel_rect.width());
                ui.set_height(panel_rect.height());
                match open {
                    AiInputMenu::Effort => self.draw_effort_panel(ui, panel_rect.size(), now),
                    _ => self.draw_list_panel(ui, open, &rows, panel_rect.size(), &mut actions),
                }
            });
        actions
    }

    fn draw_list_panel(
        &mut self,
        ui: &mut Ui,
        open: AiInputMenu,
        rows: &[AiInputRow],
        size: Vec2,
        actions: &mut Vec<AiInputAction>,
    ) {
        egui::Frame::new()
            .fill(theme::card_bg())
            .stroke(Stroke::new(1.0, theme::divider()))
            .corner_radius(CornerRadius::same(12))
            .shadow(theme::glass_shadow())
            .inner_margin(Margin::same(MENU_PAD as i8))
            .show(ui, |ui| {
                ui.set_width(size.x - MENU_PAD * 2.0);
                ui.set_height(size.y - MENU_PAD * 2.0);
                let current = self.current_row_key();
                let scroll_salt = self.id.with("menu_scroll");
                crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
                let scroll = crate::ui::components::touch_scroll::vertical(scroll_salt)
                    .auto_shrink([false, false])
                    .max_height(MENU_MAX_H)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
                scroll.show(ui, |ui| {
                    ui.set_width(size.x - MENU_PAD * 2.0);
                    if rows.is_empty() {
                        let text = if open == AiInputMenu::Models {
                            crate::i18n::tr_owned(
                                "own.common.no_provider_has_models_yet_add_one_below",
                            )
                        } else {
                            crate::i18n::tr_owned("own.overlays.no_results_for").replacen(
                                "{}",
                                &self.query(),
                                1,
                            )
                        };
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), ROW_H),
                            Sense::hover(),
                        );
                        label_at(
                            ui,
                            Pos2::new(rect.left() + 8.0, rect.center().y),
                            &text,
                            12.0,
                            theme::text_muted(),
                        );
                        return;
                    }
                    for row in rows {
                        let (row_rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), row_height(row)),
                            Sense::hover(),
                        );
                        if row.header {
                            self.draw_header_row(ui, row, row_rect);
                            continue;
                        }
                        let response = ui.interact(
                            row_rect,
                            self.id.with(row.key.as_str()),
                            if row.disabled {
                                Sense::hover()
                            } else {
                                Sense::click()
                            },
                        );
                        let hovered = response.hovered();
                        let clicked = response.clicked();
                        if !row.disabled {
                            response.on_hover_cursor(egui::CursorIcon::PointingHand);
                            if hovered && self.active_key != row.key {
                                self.active_key = row.key.clone();
                                ui.ctx().request_repaint();
                            }
                        }
                        let active = row.key == self.active_key;
                        let overlap = (row_rect.bottom().min(self.glow_y + self.glow_h)
                            - row_rect.top().max(self.glow_y))
                        .max(0.0);
                        let strength = overlap / row_rect.height();
                        if active || strength > 0.01 {
                            let alpha =
                                self.glow_alpha * strength.max(if active { 0.35 } else { 0.0 });
                            ui.painter().rect_filled(
                                row_rect,
                                CornerRadius::same(8),
                                tint(theme::text_primary(), 0.08 * alpha),
                            );
                        } else if hovered && !row.disabled {
                            ui.painter().rect_filled(
                                row_rect,
                                CornerRadius::same(8),
                                theme::list_hover(),
                            );
                        }
                        self.draw_item_row(ui, row, row_rect, &current);
                        if clicked {
                            if let Some(action) = self.pick_row(&row.key) {
                                actions.push(action);
                            }
                            ui.ctx().request_repaint();
                        }
                    }
                });
            });
    }

    fn draw_header_row(&self, ui: &mut Ui, row: &AiInputRow, rect: Rect) {
        let mut x = rect.left() + 8.0;
        if let Some(AiInputRowIcon::Ai(key)) = row.icon {
            let icon_rect =
                Rect::from_center_size(Pos2::new(x + 8.0, rect.center().y), Vec2::splat(16.0));
            ai_icons::paint(ui, key, icon_rect);
            x += 24.0;
        }
        paint_truncated_raw(
            ui,
            Pos2::new(x, rect.center().y),
            &row.name,
            11.0,
            theme::text_muted(),
            (rect.width() - (x - rect.left()) - 8.0).max(0.0),
        );
        if let Some(tag) = &row.tag {
            let tag_w = measure_raw(ui, tag, 11.0);
            paint_truncated_raw(
                ui,
                Pos2::new(rect.right() - 8.0 - tag_w, rect.center().y),
                tag,
                11.0,
                theme::text_muted(),
                tag_w,
            );
        }
    }

    fn draw_item_row(&self, ui: &mut Ui, row: &AiInputRow, rect: Rect, current: &str) {
        let mut x = rect.left() + 8.0 + if row.nested { 24.0 } else { 0.0 };
        if let Some(icon) = &row.icon {
            let icon_rect =
                Rect::from_center_size(Pos2::new(x + 10.0, rect.center().y), Vec2::splat(20.0));
            match icon {
                AiInputRowIcon::Paperclip => icons::paint(
                    ui,
                    Icon::Paperclip,
                    icon_rect.shrink(2.5),
                    tint(theme::text_primary(), 0.70),
                ),
                AiInputRowIcon::Ai(key) => ai_icons::paint(ui, key, icon_rect),
            }
            x += 30.0;
        }
        let name_color = if row.disabled {
            tint(theme::text_primary(), 0.50)
        } else {
            theme::text_primary()
        };
        let name_w = measure_raw(ui, &row.name, 13.0).min(180.0);
        paint_truncated_raw(
            ui,
            Pos2::new(x, rect.center().y),
            &row.name,
            13.0,
            name_color,
            name_w,
        );
        x += name_w + 10.0;
        let desc = if row.disabled {
            crate::i18n::tr_owned(
                "own.common.this_model_can_t_take_images_tick_image_in_its_modality_in_ai_se",
            )
        } else {
            row.desc.clone()
        };
        let right_reserved = if row.key == current { 24.0 } else { 8.0 };
        if !desc.is_empty() {
            let desc_w = (rect.right() - right_reserved - x).max(0.0);
            paint_truncated_raw(
                ui,
                Pos2::new(x, rect.center().y),
                &desc,
                12.0,
                theme::text_muted(),
                desc_w,
            );
        }
        if let Some(tag) = &row.tag {
            if !row.nested {
                let tag_w = measure_raw(ui, tag, 11.0);
                paint_truncated_raw(
                    ui,
                    Pos2::new(rect.right() - 8.0 - tag_w, rect.center().y),
                    tag,
                    11.0,
                    theme::text_muted(),
                    tag_w,
                );
            }
        }
        if row.key == current {
            icons::paint(
                ui,
                Icon::Check,
                Rect::from_center_size(
                    Pos2::new(rect.right() - 16.0, rect.center().y),
                    Vec2::splat(14.0),
                ),
                theme::text_primary(),
            );
        }
    }
}

pub(super) fn parse_token(text: &str) -> Option<Token> {
    let mut start = 0;
    for (index, ch) in text.char_indices().rev() {
        if ch.is_whitespace() {
            start = index + ch.len_utf8();
            break;
        }
    }
    let word = &text[start..];
    let mut chars = word.chars();
    let marker = chars.next()?;
    if marker != '@' && marker != '/' {
        return None;
    }
    let rest: String = chars.collect();
    if rest
        .chars()
        .any(|ch| ch.is_whitespace() || ch == '@' || ch == '/')
    {
        return None;
    }
    Some(Token {
        kind: if marker == '@' {
            TokenKind::At
        } else {
            TokenKind::Slash
        },
        query: rest.to_lowercase(),
        start,
    })
}

fn consume_key(ui: &mut Ui, key: egui::Key) -> bool {
    ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key))
}

pub(super) fn row_height(row: &AiInputRow) -> f32 {
    if row.header {
        HEADER_H
    } else {
        ROW_H
    }
}

pub(super) fn row_top(rows: &[AiInputRow], index: usize) -> f32 {
    MENU_PAD + rows.iter().take(index).map(row_height).sum::<f32>()
}

pub(super) fn list_height(rows: &[AiInputRow]) -> f32 {
    let height = MENU_PAD * 2.0 + rows.iter().map(row_height).sum::<f32>();
    height.max(ROW_H + MENU_PAD * 2.0).min(MENU_MAX_H)
}

fn menu_size(open: AiInputMenu, rows: &[AiInputRow], bar_width: f32) -> Vec2 {
    match open {
        AiInputMenu::Effort => Vec2::new(EFFORT_MENU_W, EFFORT_MENU_H),
        AiInputMenu::Models => Vec2::new(MODEL_MENU_W, list_height(rows)),
        AiInputMenu::Sources | AiInputMenu::Command => {
            Vec2::new(bar_width.max(120.0), list_height(rows))
        }
    }
}

pub(super) fn menu_rect(bar: Rect, open: AiInputMenu, rows: &[AiInputRow], viewport: Rect) -> Rect {
    let desired = menu_size(open, rows, bar.width());
    let width = desired.x.min((viewport.width() - 16.0).max(120.0));
    let height = desired.y.min((viewport.height() - 16.0).max(44.0));
    let min_x = viewport.left() + 8.0;
    let max_x = (viewport.right() - 8.0 - width).max(min_x);
    let x = bar.left().max(min_x).min(max_x);
    let above = bar.top() - height - MENU_GAP;
    let min_y = viewport.top() + 8.0;
    let max_y = (viewport.bottom() - 8.0 - height).max(min_y);
    let y = if above >= min_y {
        above.min(max_y)
    } else {
        (bar.bottom() + MENU_GAP).max(min_y).min(max_y)
    };
    Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, height))
}
