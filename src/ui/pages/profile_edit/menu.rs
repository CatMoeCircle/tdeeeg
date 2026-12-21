//! 编辑页列表行的右键菜单与触控底部动作面板。
//!
//! 菜单条目全部来自权限判定层；这里只负责把同一条目模型渲染成两种适合当前输入
//! 方式的形态：鼠标右键锚定到指针/按钮，触摸与窄屏从底部滑入。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use crate::theme;
use crate::ui::components::context_menu::{ContextMenu, Menu, MenuItem};
use crate::ui::components::icons::{self, Icon};
use eframe::egui::{
    self, Align, CornerRadius, CursorIcon, Id, Key, Layout, Margin, Modifiers, Order, Pos2, Rect,
    Sense, Ui, Vec2,
};

use super::motion::{self, LayoutClass};
use super::prims::{self, fade};
use super::state::{
    EditMenuEntry, EditMenuRequest, GroupConfirm, GroupEditAction, GroupEditOutcome, GroupEditState,
};
use super::types::{GroupEditData, GroupInviteLinkRow, InviteLinkDraft};

thread_local! {
    static MENU_HOST: RefCell<Option<MenuHost>> = const { RefCell::new(None) };
    static SHEET_HOST: RefCell<Option<SheetHost>> = const { RefCell::new(None) };
}

struct MenuHost {
    menu: ContextMenu,
    action: Rc<RefCell<Option<GroupEditAction>>>,
}

struct SheetHost {
    request: EditMenuRequest,
    started: Instant,
}

struct SheetOutput {
    action: Option<GroupEditAction>,
    closed: bool,
}

/// 编辑页动作菜单是否展开。
pub(super) fn is_open() -> bool {
    MENU_HOST.with(|host| {
        host.borrow()
            .as_ref()
            .is_some_and(|host| host.menu.is_open())
    }) || SHEET_HOST.with(|host| host.borrow().is_some())
}

/// 收起当前菜单；页面切换、返回与 Android 返回键共用。
pub(super) fn close() {
    MENU_HOST.with(|host| {
        let mut slot = host.borrow_mut();
        if let Some(host) = slot.as_mut() {
            host.menu.close();
        }
        *slot = None;
    });
    SHEET_HOST.with(|host| {
        host.borrow_mut().take();
    });
}

/// 记录动作菜单请求；`anchor` 是按钮矩形，`touch` 决定是否采用底部面板。
pub(super) fn request_at(
    state: &mut GroupEditState,
    position: Pos2,
    anchor: Option<Rect>,
    touch: bool,
    items: Vec<EditMenuEntry>,
) {
    state.menu = if items.is_empty() {
        None
    } else {
        Some(EditMenuRequest {
            position,
            anchor,
            touch,
            items,
        })
    };
}

fn entry(label: String, icon: Icon, action: GroupEditAction) -> EditMenuEntry {
    EditMenuEntry {
        label,
        subtitle: None,
        icon,
        action,
        danger: false,
        separator_before: false,
    }
}

fn danger_entry(label: String, icon: Icon, action: GroupEditAction) -> EditMenuEntry {
    EditMenuEntry {
        danger: true,
        ..entry(label, icon, action)
    }
}

/// 邀请链接行动作条目；主链接不可编辑/撤销，已撤销链接只提供复制与删除。
pub(super) fn invite_entries(link: &GroupInviteLinkRow) -> Vec<EditMenuEntry> {
    let mut entries = vec![entry(
        crate::i18n::tr("CopyLink", "Copy Link"),
        Icon::Link2,
        GroupEditAction::Copy(link.invite_link.clone()),
    )];
    if link.is_revoked {
        entries.push(danger_entry(
            crate::i18n::tr("DeleteLink", "Delete Link"),
            Icon::Trash2,
            GroupEditAction::DeleteRevokedInviteLink(link.invite_link.clone()),
        ));
        return entries;
    }
    if !link.is_primary && !link.is_expired {
        entries.push(entry(
            crate::i18n::tr("Edit", "Edit"),
            Icon::Pencil,
            GroupEditAction::EditInviteLink(link.invite_link.clone()),
        ));
        entries.push(danger_entry(
            crate::i18n::tr("RevokeLink", "Revoke Link"),
            Icon::Ban,
            GroupEditAction::RevokeInviteLink(link.invite_link.clone()),
        ));
    }
    entries
}

fn build_context_menu(items: Vec<EditMenuEntry>) -> (Menu, Rc<RefCell<Option<GroupEditAction>>>) {
    let action_slot = Rc::new(RefCell::new(None));
    let mut menu = Menu::new().width(264.0).max_height(440.0);
    let mut any = false;
    let mut previous_danger = false;
    for item in items {
        let should_separate = item.separator_before || (item.danger && !previous_danger);
        if any && should_separate {
            menu = menu.separator();
        }
        any = true;
        previous_danger = item.danger;
        let slot = action_slot.clone();
        let action = item.action;
        let mut entry = MenuItem::new(item.label, move || {
            *slot.borrow_mut() = Some(action);
        })
        .icon(item.icon);
        if let Some(subtitle) = item.subtitle {
            entry = entry.subtitle(subtitle);
        }
        if item.danger {
            entry = entry.danger();
        }
        menu = menu.item(entry);
    }
    (menu, action_slot)
}

fn open_desktop_menu(ctx: &egui::Context, request: EditMenuRequest) {
    let EditMenuRequest {
        position,
        anchor,
        items,
        ..
    } = request;
    let (menu, action_slot) = build_context_menu(items);
    if menu.is_empty() {
        return;
    }
    MENU_HOST.with(|host| {
        let mut guard = host.borrow_mut();
        let host = guard.get_or_insert_with(|| MenuHost {
            menu: ContextMenu::new(),
            action: Rc::new(RefCell::new(None)),
        });
        if let Some(anchor) = anchor {
            host.menu.open_at_element(ctx, menu, anchor);
        } else {
            host.menu.open_at(ctx, menu, position);
        }
        host.action = action_slot;
    });
}

fn open_sheet_menu(request: EditMenuRequest) {
    close_desktop_menu();
    SHEET_HOST.with(|host| {
        *host.borrow_mut() = Some(SheetHost {
            request,
            started: Instant::now(),
        });
    });
}

fn close_desktop_menu() {
    MENU_HOST.with(|host| {
        let mut slot = host.borrow_mut();
        if let Some(host) = slot.as_mut() {
            host.menu.close();
        }
        *slot = None;
    });
}

fn sheet_progress(ctx: &egui::Context, started: Instant) -> f32 {
    let seconds = motion::duration(ctx, 0.22);
    if seconds <= 0.0 {
        return 1.0;
    }
    let progress = (started.elapsed().as_secs_f32() / seconds).clamp(0.0, 1.0);
    if progress < 1.0 {
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
    motion::ease_out_cubic(progress)
}

fn show_action_sheet(ctx: &egui::Context, host: &SheetHost) -> SheetOutput {
    let viewport = ctx.viewport_rect();
    let row_h = 56.0;
    let bottom_inset = crate::ui::bottom_safe_inset(ctx, viewport.bottom()).max(0.0);
    let count = host.request.items.len() as f32;
    let panel_h = (30.0 + row_h * count + bottom_inset + 18.0).min(viewport.height() - 48.0);
    let panel_w = (viewport.width() - 16.0).clamp(280.0, 480.0);
    let progress = sheet_progress(ctx, host.started);
    let ease = motion::ease_out_cubic(progress);
    let x = viewport.center().x - panel_w * 0.5;
    let base_y = viewport.bottom() - panel_h - 6.0;
    let y = base_y + (1.0 - ease) * 28.0;
    let panel_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(panel_w, panel_h));
    let area_id = Id::unique("group_edit_action_sheet");
    let drag_origin_id = area_id.with("drag_origin_y");
    let mut output = SheetOutput {
        action: None,
        closed: false,
    };
    if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
        output.closed = true;
        return output;
    }

    egui::Area::new(area_id)
        .order(Order::Foreground)
        .fixed_pos(viewport.min)
        .interactable(true)
        .show(ctx, |ui| {
            let scrim = ui.interact(viewport, area_id.with("scrim"), Sense::click());
            ui.painter()
                .rect_filled(viewport, 0.0, fade(theme::scrim(), ease));
            let pointer = ctx.input(|input| {
                input
                    .pointer
                    .interact_pos()
                    .or_else(|| input.pointer.latest_pos())
            });
            if scrim.clicked() && pointer.is_none_or(|pos| !panel_rect.contains(pos)) {
                output.closed = true;
            }

            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(panel_rect)
                    .layout(Layout::top_down(Align::Min)),
                |ui| {
                    ui.set_width(panel_w);
                    ui.set_opacity(0.25 + 0.75 * ease);
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    egui::Frame::new()
                        .fill(theme::card_bg())
                        .stroke(egui::Stroke::new(1.0, theme::divider()))
                        .corner_radius(CornerRadius {
                            nw: 20,
                            ne: 20,
                            sw: 0,
                            se: 0,
                        })
                        .shadow(theme::glass_shadow())
                        .inner_margin(Margin {
                            left: 10,
                            right: 10,
                            top: 8,
                            bottom: (bottom_inset + 12.0).min(110.0) as i8,
                        })
                        .show(ui, |ui| {
                            ui.set_width((panel_w - 20.0).max(1.0));
                            let (handle_rect, handle) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 22.0),
                                Sense::drag(),
                            );
                            ui.painter().rect_filled(
                                Rect::from_center_size(
                                    Pos2::new(handle_rect.center().x, handle_rect.center().y + 2.0),
                                    Vec2::new(38.0, 4.0),
                                ),
                                CornerRadius::same(2),
                                theme::divider(),
                            );
                            if handle.drag_started() {
                                let start =
                                    pointer.map(|pos| pos.y).unwrap_or(handle_rect.center().y);
                                ctx.data_mut(|data| data.insert_temp(drag_origin_id, start));
                            }
                            if handle.drag_stopped() {
                                let end =
                                    pointer.map(|pos| pos.y).unwrap_or(handle_rect.center().y);
                                let start = ctx
                                    .data_mut(|data| data.remove_temp::<f32>(drag_origin_id))
                                    .unwrap_or(end);
                                if end - start > 44.0 {
                                    output.closed = true;
                                }
                            }

                            let body_h = (panel_h - 58.0 - bottom_inset).max(row_h);
                            let scroll_salt = area_id.with("rows_scroll");
                            crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
                            crate::ui::components::touch_scroll::vertical(scroll_salt)
                                .max_height(body_h)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    let mut previous_danger = false;
                                    for item in host.request.items.iter() {
                                        let separated = item.separator_before
                                            || (item.danger && !previous_danger);
                                        previous_danger = item.danger;
                                        let (rect, response) = ui.allocate_exact_size(
                                            Vec2::new(ui.available_width(), row_h),
                                            Sense::click(),
                                        );
                                        let hover = motion::hover_amount(ctx, &response, true);
                                        let press = motion::press_amount(ctx, &response, true);
                                        let bg_alpha = hover.max(press * 0.8);
                                        if bg_alpha > 0.01 {
                                            ui.painter().with_clip_rect(rect).rect_filled(
                                                rect.shrink2(Vec2::new(4.0, 3.0)),
                                                CornerRadius::same(12),
                                                fade(
                                                    if item.danger {
                                                        fade(theme::error(), 0.12)
                                                    } else {
                                                        prims::row_hover()
                                                    },
                                                    bg_alpha,
                                                ),
                                            );
                                        }
                                        if separated {
                                            ui.painter().rect_filled(
                                                Rect::from_min_size(
                                                    Pos2::new(rect.left() + 12.0, rect.top()),
                                                    Vec2::new((rect.width() - 24.0).max(1.0), 1.0),
                                                ),
                                                0.0,
                                                theme::divider(),
                                            );
                                        }
                                        let ink = if item.danger {
                                            theme::error()
                                        } else {
                                            theme::text_primary()
                                        };
                                        let icon_rect = Rect::from_center_size(
                                            Pos2::new(rect.left() + 28.0, rect.center().y),
                                            Vec2::splat(20.0),
                                        );
                                        icons::paint(ui, item.icon, icon_rect, ink);
                                        let text_left = rect.left() + 52.0;
                                        let text_w = (rect.right() - 14.0 - text_left).max(40.0);
                                        if let Some(subtitle) = item.subtitle.as_deref() {
                                            prims::truncate_text(
                                                ui,
                                                Pos2::new(text_left, rect.center().y - 17.0),
                                                &item.label,
                                                15.0,
                                                ink,
                                                text_w,
                                            );
                                            prims::truncate_text(
                                                ui,
                                                Pos2::new(text_left, rect.center().y + 4.0),
                                                subtitle,
                                                12.0,
                                                theme::text_faint(),
                                                text_w,
                                            );
                                        } else {
                                            prims::truncate_text(
                                                ui,
                                                Pos2::new(text_left, rect.center().y - 9.0),
                                                &item.label,
                                                15.0,
                                                ink,
                                                text_w,
                                            );
                                        }
                                        if response.hovered() {
                                            ctx.set_cursor_icon(CursorIcon::PointingHand);
                                        }
                                        if response.clicked() {
                                            output.action = Some(item.action.clone());
                                            output.closed = true;
                                        }
                                    }
                                });
                        });
                },
            );
        });
    output
}

/// 每帧渲染菜单；页面在布局完成后调用，并取走本帧被选中的动作。
pub(super) fn group_edit_menu(ui: &Ui, state: &mut GroupEditState, out: &mut GroupEditOutcome) {
    let ctx = ui.ctx();
    if let Some(request) = state.menu.take() {
        let compact = motion::layout_class(ui) == LayoutClass::Compact;
        let sheet = request.touch || compact || motion::touch_target(ctx, ui);
        if sheet {
            open_sheet_menu(request);
        } else {
            SHEET_HOST.with(|host| {
                host.borrow_mut().take();
            });
            open_desktop_menu(ctx, request);
        }
    }

    let mut picked: Option<GroupEditAction> = None;
    MENU_HOST.with(|host| {
        let mut slot = host.borrow_mut();
        let Some(open) = slot.as_mut() else {
            return;
        };
        let _ = open.menu.show(ctx);
        if let Some(run) = open.menu.take_action() {
            run();
        }
        picked = open.action.borrow_mut().take();
        if !open.menu.is_open() {
            *slot = None;
        }
    });

    let sheet_host = SHEET_HOST.with(|host| host.borrow_mut().take());
    if let Some(open) = sheet_host {
        let sheet_output = show_action_sheet(ctx, &open);
        if sheet_output.action.is_some() {
            picked = sheet_output.action;
        }
        if !sheet_output.closed {
            SHEET_HOST.with(|host| {
                *host.borrow_mut() = Some(open);
            });
        }
    }
    if let Some(action) = picked {
        out.push(action);
    }
}

/// 页面内弹窗动作：邀请链接编辑/撤销在本地打开对应弹窗，其余交给 App。
pub(super) fn consume_page_local_actions(
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let mut keep = Vec::with_capacity(out.actions.len());
    for action in std::mem::take(&mut out.actions) {
        match action {
            GroupEditAction::EditInviteLink(link) => {
                if let Some(row) = data
                    .invite_links
                    .iter()
                    .find(|row| row.invite_link == link && !row.is_primary && !row.is_revoked)
                {
                    state.invite_edit = Some(InviteLinkDraft {
                        link: row.invite_link.clone(),
                        name: row.name.clone(),
                        member_limit: row.member_limit,
                        expiration_date: row.expiration_date,
                        creates_join_request: row.creates_join_request,
                    });
                } else {
                    keep.push(GroupEditAction::EditInviteLink(link));
                }
            }
            GroupEditAction::RevokeInviteLink(link) => {
                if data
                    .invite_links
                    .iter()
                    .any(|row| row.invite_link == link && !row.is_primary && !row.is_revoked)
                {
                    state.confirm = Some(GroupConfirm::RevokeInviteLink);
                    state.revoke_link = Some(link);
                } else {
                    keep.push(GroupEditAction::RevokeInviteLink(link));
                }
            }
            other => keep.push(other),
        }
    }
    out.actions = keep;
}
