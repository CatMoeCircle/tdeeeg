//! 绘制：spring 弹出动画、颜色/阴影透明度处理、面板行与分隔条渲染。

use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Context, FontId, Id, Rect, Sense, Vec2};

use super::host::PanelState;
use super::model::item_row_h;
use super::model::MenuEntry;
use super::{pos2, PAD, SEP_H};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};

pub(super) const POP_SCALE: f32 = 0.82;
pub(super) const POP_SHIFT: f32 = 10.0;
const POP_MS: f32 = 260.0;

/// 一次 spring 弹出。返回值允许轻微超过 1，形成干净但克制的过冲
/// （贴近原生菜单的质感，而不是玩具般的弹跳）。
pub(super) fn pop_easing(t: f32) -> f32 {
    const ZETA: f32 = 0.78;
    const OMEGA: f32 = 11.5;
    let t = t.clamp(0.0, 1.0);
    let alpha = ZETA * OMEGA;
    let omega_d = OMEGA * (1.0 - ZETA * ZETA).sqrt();
    let damped = |t: f32| {
        let decay = (-alpha * t).exp();
        let (sin, cos) = (omega_d * t).sin_cos();
        1.0 - decay * (cos + (alpha / omega_d) * sin)
    };
    (damped(t) / damped(1.0)).min(1.08)
}

fn pop_duration() -> Duration {
    let ms = std::env::var("TD_MENU_POP_MS")
        .ok()
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(POP_MS);
    Duration::from_secs_f32(ms / 1000.0)
}

/// 截图验收时可固定动画进度；不影响正式交互。
pub(super) fn pop_freeze() -> Option<f32> {
    std::env::var("TD_MENU_POP_AT")
        .ok()
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(0.0, 1.0))
}

pub(super) fn animation_progress(started: Instant, now: Instant) -> f32 {
    if let Some(progress) = pop_freeze() {
        return progress;
    }
    let duration = pop_duration();
    if duration.is_zero() {
        1.0
    } else {
        (now.duration_since(started).as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0)
    }
}

/// 返回（缩放、向锚点方向的位移、透明度）。
///
/// 缩放/位移走 spring 曲线；透明度单独用无过冲的 ease-out 在前半程淡入——
/// 透明度使用无过冲的 ease-out，并在前半程与 scale/push 同步展开；
/// 避免面板明显回弹时透明度已经饱和，入场应读成一次连贯动作。
pub(super) fn animation_values(progress: f32) -> (f32, f32, f32) {
    let t = progress.clamp(0.0, 1.0);
    let value = pop_easing(t);
    let scale = POP_SCALE + (1.0 - POP_SCALE) * value;
    let push = (1.0 - value) * POP_SHIFT;
    // ease-out quad，前 55% 进度内淡入到满，不过冲、不回落。
    let fade_t = (t / 0.55).clamp(0.0, 1.0);
    let opacity = fade_t * (2.0 - fade_t);
    (scale, push, opacity)
}

fn alpha_color(color: Color32, alpha: f32) -> Color32 {
    let [red, green, blue, base_alpha] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(
        red,
        green,
        blue,
        ((base_alpha as f32) * alpha.clamp(0.0, 1.0)).round() as u8,
    )
}

fn alpha_shadow(mut shadow: egui::epaint::Shadow, alpha: f32) -> egui::epaint::Shadow {
    shadow.color = alpha_color(shadow.color, alpha);
    shadow
}

#[derive(Clone, Copy)]
pub(super) enum PanelEvent {
    Hover(usize),
    Click(usize),
}

/// 一帧面板渲染结果：行事件 + 本帧是否点到面板外（只有根面板带全屏点击层）。
pub(super) struct PanelOutput {
    pub(super) events: Vec<PanelEvent>,
    pub(super) outside_clicked: bool,
}

pub(super) fn render_panel(
    ctx: &Context,
    panel: &mut PanelState,
    depth: usize,
    menu_id: Id,
) -> PanelOutput {
    let viewport = ctx.viewport_rect();
    let size = panel.menu.panel_size(viewport);
    panel.pos = super::placement::clamp_pos(panel.pos, size, viewport);
    let progress = animation_progress(panel.started, Instant::now());
    let (scale, push, opacity) = animation_values(progress);
    let animated_size = size * scale;
    let mut animated_pos = panel.pos;
    if !panel.corner.is_left() {
        animated_pos.x = panel.pos.x + size.x - animated_size.x;
    }
    if !panel.corner.is_top() {
        animated_pos.y = panel.pos.y + size.y - animated_size.y;
    }
    animated_pos.x -= panel.corner.h_dir() * push;
    animated_pos.y -= panel.corner.v_dir() * push;

    let pad = PAD * scale;
    let inner_size = (animated_size - Vec2::splat(pad * 2.0)).max(Vec2::ZERO);
    let interactive = opacity >= 0.5;
    let mut events = Vec::new();
    let mut outside_clicked = false;

    let area_response = egui::Area::new(menu_id.with(("context_menu_panel", depth)))
        .order(super::MENU_ORDER)
        .fixed_pos(animated_pos)
        .interactable(true)
        .show(ctx, |ui| {
            if depth == 0 {
                // 全屏透明点击层必须和根面板放在同一个 Area / layer 里：
                // egui 0.37 的 Area 在指针按下时会 move_to_top（Area::begin），
                // 若遮罩是另一个更早创建的 Foreground Area，用户点一次遮罩关闭菜单，
                // 遮罩就被永久顶到面板之上，之后每次重开菜单都「看得见、鼠标点不动」。
                let scrim = ui.interact(
                    viewport,
                    menu_id.with("context_menu_outside"),
                    Sense::click(),
                );
                outside_clicked =
                    scrim.clicked() || scrim.secondary_clicked() || scrim.middle_clicked();
                // 面板本体（内边距 / 分隔条）也吃掉点击，避免点面板空白被当成外部点击。
                let _ = ui.interact(
                    Rect::from_min_size(animated_pos, animated_size),
                    menu_id.with(("context_menu_panel_bg", depth)),
                    Sense::click(),
                );
            }
            egui::Frame::new()
                .fill(alpha_color(theme::card_bg(), opacity))
                .stroke(egui::Stroke::new(
                    scale,
                    alpha_color(theme::divider(), opacity),
                ))
                .corner_radius(egui::CornerRadius::same(
                    (10.0 * scale).round().clamp(0.0, 255.0) as u8,
                ))
                .shadow(alpha_shadow(theme::glass_shadow(), opacity))
                .inner_margin(egui::Margin::same(pad.round().clamp(0.0, 127.0) as i8))
                .show(ui, |ui| {
                    // Frame 的内边距在外，这里设置的是内容区尺寸。
                    ui.set_width(inner_size.x);
                    ui.set_height(inner_size.y);
                    panel.row_rects.clear();
                    panel
                        .row_rects
                        .resize(panel.menu.entries.len(), Rect::NOTHING);

                    let scroll_salt = menu_id.with(("context_menu_scroll", depth));
                    crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
                    crate::ui::components::touch_scroll::vertical(scroll_salt)
                        .max_height(inner_size.y)
                        // egui 默认 min_scrolled_size = 64：只有一两行的短菜单会被撑到 64 高，
                        // 底部多出一大块空白。面板高度已由 rows_height 精确算出，这里不再设下限。
                        .min_scrolled_height(0.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_width(inner_size.x);
                            // 行高按 rows_height() 精确预算，默认 item_spacing 会把内容撑高，
                            // 导致最后一行被菜单底边裁掉（3 项以上的菜单尤其明显）。
                            ui.spacing_mut().item_spacing.y = 0.0;
                            // 快捷回应栏不在这里画：它是菜单上方独立的悬浮胶囊，
                            // 见 `context_menu::reaction_bar`。
                            // 顶部标题（「以哪个身份发送消息…」）：不可点、浅色小字。
                            if let Some(header) = panel.menu.header.clone() {
                                let header_h = if panel.menu.header_wrapped {
                                    super::HEADER_WRAPPED_H * scale
                                } else {
                                    super::HEADER_H * scale
                                };
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(inner_size.x, header_h),
                                    Sense::hover(),
                                );
                                let color = alpha_color(
                                    if panel.menu.header_wrapped {
                                        theme::link()
                                    } else {
                                        theme::text_muted()
                                    },
                                    opacity,
                                );
                                let left = rect.left() + 12.0 * scale;
                                let galley = if panel.menu.header_wrapped {
                                    let mut job = egui::text::LayoutJob::single_section(
                                        header,
                                        egui::TextFormat {
                                            font_id: FontId::proportional(12.0 * scale),
                                            color,
                                            ..Default::default()
                                        },
                                    );
                                    job.wrap.max_width = (inner_size.x - 24.0 * scale).max(1.0);
                                    job.wrap.max_rows = 2;
                                    job.wrap.break_anywhere = true;
                                    job.wrap.overflow_character = Some('…');
                                    ui.painter().layout_job(job)
                                } else {
                                    ui.painter().layout_no_wrap(
                                        header,
                                        FontId::proportional(12.0 * scale),
                                        color,
                                    )
                                };
                                ui.painter().galley(
                                    pos2(left, rect.center().y - galley.size().y * 0.5),
                                    galley,
                                    color,
                                );
                            }
                            for (index, entry) in panel.menu.entries.iter().enumerate() {
                                match entry {
                                    MenuEntry::Separator => {
                                        let (rect, _) = ui.allocate_exact_size(
                                            Vec2::new(inner_size.x, SEP_H * scale),
                                            Sense::hover(),
                                        );
                                        panel.row_rects[index] = rect;
                                        let line = Rect::from_min_max(
                                            pos2(
                                                rect.left() + 8.0 * scale,
                                                rect.center().y - 0.5 * scale,
                                            ),
                                            pos2(
                                                rect.right() - 8.0 * scale,
                                                rect.center().y + 0.5 * scale,
                                            ),
                                        );
                                        ui.painter().rect_filled(
                                            line,
                                            0.0,
                                            alpha_color(theme::divider(), opacity),
                                        );
                                    }
                                    MenuEntry::Item(item) => {
                                        let sense = if interactive && !item.disabled {
                                            Sense::click()
                                        } else {
                                            Sense::hover()
                                        };
                                        let (rect, resp) = ui.allocate_exact_size(
                                            Vec2::new(inner_size.x, item_row_h(item) * scale),
                                            sense,
                                        );
                                        panel.row_rects[index] = rect;
                                        let hovered = resp.hovered() && !item.disabled;
                                        if hovered {
                                            panel.selected = Some(index);
                                            events.push(PanelEvent::Hover(index));
                                        }
                                        if resp.clicked() && !item.disabled {
                                            events.push(PanelEvent::Click(index));
                                        }

                                        if hovered || panel.selected == Some(index) {
                                            ui.painter().rect_filled(
                                                rect,
                                                6.0 * scale,
                                                alpha_color(
                                                    if item.danger {
                                                        super::danger_hover_fill()
                                                    } else {
                                                        super::hover_fill()
                                                    },
                                                    opacity,
                                                ),
                                            );
                                        }

                                        let ink = if item.disabled {
                                            theme::text_faint()
                                        } else if item.danger {
                                            theme::error()
                                        } else {
                                            theme::text_primary()
                                        };
                                        let ink = alpha_color(ink, opacity);
                                        let leading_size = Vec2::splat(16.0 * scale);
                                        let leading = Rect::from_min_size(
                                            pos2(
                                                rect.left() + 8.0 * scale,
                                                rect.center().y - leading_size.y * 0.5,
                                            ),
                                            leading_size,
                                        );
                                        // 槽位优先级：有头像时头像永远占最左（身份列表要能一眼认人），
                                        // 对勾改画在右侧；没有头像的普通菜单项保持「对勾 > 图标」。
                                        let check_color = alpha_color(
                                            if item.disabled {
                                                theme::text_faint()
                                            } else {
                                                theme::brand()
                                            },
                                            opacity,
                                        );
                                        // 有头像时左槽位整体加宽：头像占满行高的大部分，文字列跟着右移。
                                        let avatar_slot = item.avatar.is_some();
                                        if let Some(avatar) = item.avatar.as_ref() {
                                            // 照片没到就画渐变 + 首字母，下载请求由 avatars::paint 内部调度。
                                            avatars::paint(
                                                ui,
                                                Rect::from_center_size(
                                                    pos2(
                                                        rect.left()
                                                            + 8.0 * scale
                                                            + super::AVATAR_SIZE * 0.5 * scale,
                                                        rect.center().y,
                                                    ),
                                                    Vec2::splat(super::AVATAR_SIZE * scale),
                                                ),
                                                &avatar.title,
                                                avatar.accent,
                                                avatar.photo.as_ref(),
                                                100,
                                                false,
                                                Priority::Normal,
                                            );
                                        } else if item.checked {
                                            icons::paint(ui, Icon::Check, leading, check_color);
                                        } else if let Some(icon) = item.icon {
                                            icons::paint(ui, icon, leading, ink);
                                        }

                                        let shortcut_galley =
                                            item.shortcut.as_ref().map(|shortcut| {
                                                ui.painter().layout_no_wrap(
                                                    shortcut.clone(),
                                                    FontId::proportional(11.0 * scale),
                                                    alpha_color(theme::text_faint(), opacity),
                                                )
                                            });
                                        let mut right_reserve = 8.0 * scale;
                                        if let Some(galley) = &shortcut_galley {
                                            right_reserve += galley.size().x + 8.0 * scale;
                                        }
                                        if item.submenu.is_some() {
                                            right_reserve += 20.0 * scale;
                                        }
                                        if item.trailing_lock {
                                            right_reserve += 20.0 * scale;
                                        }
                                        // 头像项的对勾画在右缘（左侧槽位留给头像）。
                                        let right_check = item.avatar.is_some() && item.checked;
                                        if right_check {
                                            right_reserve += 20.0 * scale;
                                        }

                                        let label_left = rect.left()
                                            + if avatar_slot {
                                                super::AVATAR_LABEL_LEFT * scale
                                            } else {
                                                34.0 * scale
                                            };
                                        let label_right =
                                            (rect.right() - right_reserve).max(label_left);
                                        let label_rect = Rect::from_min_max(
                                            pos2(label_left, rect.top()),
                                            pos2(label_right, rect.bottom()),
                                        );
                                        let label_galley = ui.painter().layout_no_wrap(
                                            item.label.clone(),
                                            FontId::proportional(13.0 * scale),
                                            ink,
                                        );
                                        if let Some(subtitle) = item.subtitle.as_ref() {
                                            // 两行：标题在上、说明在下，整体在行内垂直居中。
                                            let subtitle_color =
                                                alpha_color(theme::text_muted(), opacity);
                                            let subtitle_galley = ui.painter().layout_no_wrap(
                                                subtitle.clone(),
                                                FontId::proportional(11.5 * scale),
                                                subtitle_color,
                                            );
                                            let gap = 2.0 * scale;
                                            // galley 会被下面两次 galley() 消费，高度先存下来。
                                            let label_height = label_galley.size().y;
                                            let total =
                                                label_height + gap + subtitle_galley.size().y;
                                            let top = rect.center().y - total * 0.5;
                                            ui.painter().with_clip_rect(label_rect).galley(
                                                pos2(label_rect.left(), top),
                                                label_galley,
                                                ink,
                                            );
                                            ui.painter().with_clip_rect(label_rect).galley(
                                                pos2(label_rect.left(), top + label_height + gap),
                                                subtitle_galley,
                                                subtitle_color,
                                            );
                                        } else {
                                            let label_pos = pos2(
                                                label_rect.left(),
                                                label_rect.center().y - label_galley.size().y * 0.5,
                                            );
                                            ui.painter().with_clip_rect(label_rect).galley(
                                                label_pos,
                                                label_galley,
                                                ink,
                                            );
                                        }

                                        if right_check {
                                            icons::paint(
                                                ui,
                                                Icon::Check,
                                                Rect::from_center_size(
                                                    pos2(
                                                        rect.right() - 14.0 * scale,
                                                        rect.center().y,
                                                    ),
                                                    Vec2::splat(16.0 * scale),
                                                ),
                                                check_color,
                                            );
                                        }

                                        if let Some(galley) = &shortcut_galley {
                                            let shortcut_color =
                                                alpha_color(theme::text_faint(), opacity);
                                            let x = if item.submenu.is_some() {
                                                rect.right() - 28.0 * scale - galley.size().x
                                            } else {
                                                rect.right() - 8.0 * scale - galley.size().x
                                            };
                                            ui.painter().galley(
                                                pos2(x, rect.center().y - galley.size().y * 0.5),
                                                galley.clone(),
                                                shortcut_color,
                                            );
                                        }

                                        if item.submenu.is_some() {
                                            let arrow = Rect::from_center_size(
                                                pos2(rect.right() - 15.0 * scale, rect.center().y),
                                                Vec2::splat(14.0 * scale),
                                            );
                                            icons::paint(
                                                ui,
                                                Icon::ChevronRight,
                                                arrow,
                                                alpha_color(theme::text_faint(), opacity),
                                            );
                                        }

                                        if item.trailing_lock {
                                            // 行右侧的 Premium 锁（附件菜单「清单」）：
                                            // 与快捷键槽位同一右缘，14pt 线性图标 + 淡色，不抢文字。
                                            icons::paint(
                                                ui,
                                                Icon::Lock,
                                                Rect::from_center_size(
                                                    pos2(
                                                        rect.right() - 15.0 * scale,
                                                        rect.center().y,
                                                    ),
                                                    Vec2::splat(14.0 * scale),
                                                ),
                                                alpha_color(theme::text_faint(), opacity),
                                            );
                                        }
                                    }
                                }
                            }

                            // 键盘移动后把高亮行滚回可见区域——**只有键盘滚动**。
                            // 悬停只决定样式，滚动目标只由 move_selection / jump_selection 设置；
                            // 读取后立即清掉，避免指针悬停反复触发滚动和整窗重绘。
                            if let Some(index) = panel.scroll_to.take() {
                                if let Some(rect) = panel.row_rects.get(index) {
                                    if rect.is_finite() && !rect.is_negative() {
                                        ui.scroll_to_rect(*rect, Some(Align::Center));
                                    }
                                }
                            }
                        });
                });
        });

    panel.rect = area_response.response.rect;
    PanelOutput {
        events,
        outside_clicked,
    }
}
