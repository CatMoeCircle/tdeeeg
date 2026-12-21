//! 宿主：菜单控制器、面板栈、键盘/指针事件与子菜单开关。

use std::time::Instant;

use eframe::egui::{Context, Event, Id, Key, LayerId, Modifiers, Pos2, Rect, Vec2};

use super::model::{Menu, MenuAction, MenuAnchor, MenuEntry, MenuItem};
use super::paint::{animation_progress, pop_freeze, render_panel, PanelEvent};
use super::placement::{
    resolve_placement, resolve_submenu, MenuCorner, Placement, SCREEN_MARGIN,
};

pub(super) struct PanelState {
    pub(super) menu: Menu,
    pub(super) selected: Option<usize>,
    /// 键盘移动后需要滚到可见区的条目下标；悬停不动滚动位置（见 paint::render_panel 末尾）。
    pub(super) scroll_to: Option<usize>,
    pub(super) pos: Pos2,
    pub(super) corner: MenuCorner,
    pub(super) rect: Rect,
    pub(super) row_rects: Vec<Rect>,
    pub(super) started: Instant,
    /// 子菜单来源（父面板深度, 条目下标）；根面板为 None。
    pub(super) source: Option<(usize, usize)>,
}

impl PanelState {
    pub(super) fn new(
        menu: Menu,
        placement: Placement,
        started: Instant,
        source: Option<(usize, usize)>,
    ) -> Self {
        Self {
            menu,
            selected: None,
            scroll_to: None,
            pos: placement.pos,
            corner: placement.corner,
            rect: Rect::NOTHING,
            row_rects: Vec::new(),
            started,
            source,
        }
    }
}

pub(super) struct OpenMenu {
    pub(super) panels: Vec<PanelState>,
    /// 打开菜单的那一次点击不能立即被外部点击层吃掉。
    pub(super) suppress_outside_click: bool,
    /// 键盘关闭子菜单后，静止的鼠标不要立刻通过 hover 再打开。
    pub(super) suppress_hover_submenu: bool,
}

/// 从菜单面板外发起的拖动超过这个距离就视为滚动 / 拖选背后的内容，关闭菜单。
const DISMISS_DRAG_DISTANCE: f32 = 8.0;

/// 菜单打开期间，滚轮滚动或面板外的拖动应关闭菜单。
///
/// 全屏点击层在 Foreground，会挡住背后列表的滚轮与触摸滑动；必须在它吞掉输入之前
/// 关闭菜单，把这次滚动交还给列表。只有内容确实溢出、指针又在对应面板内时，
/// 才把滚轮留给菜单自己的 ScrollArea。
fn scrolling_outside_menu(ctx: &Context, open: &OpenMenu) -> bool {
    let viewport = ctx.viewport_rect();
    let over_panel = |pos: Pos2| open.panels.iter().any(|panel| panel.rect.contains(pos));
    let wheel_over_scrollable_panel = |pos: Pos2| {
        open.panels.iter().any(|panel| {
            panel.rect.contains(pos)
                && panel.menu.rows_height() + super::PAD * 2.0
                    > panel.menu.panel_size(viewport).y + 0.5
        })
    };
    ctx.input(|input| {
        let pointer = input
            .pointer
            .interact_pos()
            .or_else(|| input.pointer.latest_pos());
        let wheel_outside =
            input.events.iter().any(
                |event| matches!(event, Event::MouseWheel { delta, .. } if *delta != Vec2::ZERO),
            ) && pointer.is_none_or(|pos| !wheel_over_scrollable_panel(pos));
        let drag_outside = input.pointer.primary_down()
            && input
                .pointer
                .press_origin()
                .is_some_and(|origin| !over_panel(origin))
            && input
                .pointer
                .press_origin()
                .zip(pointer)
                .is_some_and(|(origin, pos)| origin.distance(pos) > DISMISS_DRAG_DISTANCE);
        wheel_outside || drag_outside
    })
}

/// 一帧的菜单交互结果。动作通过 ContextMenu::take_action 取走。
#[derive(Clone, Copy, Debug, Default)]
pub struct MenuResponse {
    /// 被激活的条目在所属面板中的下标。
    pub activated: Option<usize>,
    /// 根菜单是否已关闭。
    pub closed: bool,
    /// 是否有待取走的动作。
    pub has_action: bool,
    /// 本帧是否新展开了子菜单。
    pub submenu_opened: bool,
}

/// 每个控制器独立的根 id。
///
/// `egui::Id::unique` 在 egui 0.37 里是对参数做**确定性哈希**（不是自增计数器）：
/// 所有 `ContextMenu::new()` 若都用 `Id::unique("context_menu")` 会拿到同一个 id，
/// 不同菜单于是共享同一批 Area / ScrollArea id（同帧出现时互相覆盖、串状态）。
/// 这里配一个进程内自增计数器，保证每个控制器都是真正的唯一根 id。
fn next_context_menu_id() -> Id {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
    Id::unique("context_menu").with(NEXT_ID.fetch_add(1, Ordering::Relaxed))
}

/// 通用菜单控制器。在应用状态里持有一个实例，每帧调用 show。
pub struct ContextMenu {
    id: Id,
    open: Option<OpenMenu>,
    action: Option<MenuAction>,
}

impl Default for ContextMenu {
    fn default() -> Self {
        Self::new()
    }
}

impl ContextMenu {
    pub fn new() -> Self {
        Self::with_id(next_context_menu_id())
    }

    /// 用稳定 id 创建，适合需要跨帧重建控制器的场景。
    pub fn with_id(id: Id) -> Self {
        Self {
            id,
            open: None,
            action: None,
        }
    }

    /// 打开菜单。空菜单会关闭当前菜单。
    pub fn open(&mut self, ctx: &Context, menu: Menu, anchor: MenuAnchor) {
        if menu.is_empty() {
            self.close();
            return;
        }
        let viewport = ctx.viewport_rect();
        let panel_size = menu.panel_size(viewport);
        // 菜单列表本身贴着锚点（右键位置）展开；快捷回应胶囊只悬在菜单上方。
        // 不能把整块菜单按胶囊高度向下推，否则右键点会落到胶囊右上角、
        // 菜单跑到鼠标左下角。
        let has_reaction_row = menu.reaction_row.is_some();
        let bar_visible = menu
            .reaction_row
            .as_ref()
            .is_some_and(|row| !row.items.borrow().is_empty());
        let mut placement = resolve_placement(anchor, panel_size, viewport);
        if has_reaction_row {
            if let MenuAnchor::Point(point) = anchor {
                // 回应菜单固定用菜单左边缘贴住右键点，内容向右展开；
                // 靠右边缘只夹取到视口内，不把整个菜单翻到鼠标左侧。
                let min_x = viewport.left() + SCREEN_MARGIN;
                let max_x =
                    (viewport.right() - SCREEN_MARGIN - panel_size.x).max(min_x);
                placement.pos.x = point.x.clamp(min_x, max_x);
                placement.corner = match placement.corner {
                    MenuCorner::TopLeft | MenuCorner::TopRight => MenuCorner::TopLeft,
                    MenuCorner::BottomLeft | MenuCorner::BottomRight => MenuCorner::BottomLeft,
                };
            }
        }
        if bar_visible {
            // 视口上缘放不下胶囊时，只把菜单整体往下让出胶囊高度；
            // 其余情况保持菜单左上角就在右键位置。
            let min_y = viewport.top()
                + SCREEN_MARGIN
                + super::reaction_bar::BAR_H
                + super::reaction_bar::GAP;
            let max_y = (viewport.bottom() - SCREEN_MARGIN - panel_size.y)
                .max(viewport.top() + SCREEN_MARGIN);
            if placement.pos.y < min_y {
                placement.pos.y = min_y.min(max_y);
            }
        }
        self.open = Some(OpenMenu {
            panels: vec![PanelState::new(menu, placement, Instant::now(), None)],
            suppress_outside_click: true,
            suppress_hover_submenu: false,
        });
    }

    pub fn open_at(&mut self, ctx: &Context, menu: Menu, point: Pos2) {
        self.open(ctx, menu, MenuAnchor::Point(point));
    }

    pub fn open_at_element(&mut self, ctx: &Context, menu: Menu, bounds: Rect) {
        self.open(ctx, menu, MenuAnchor::Element(bounds));
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// 根面板带有快捷回应栏时原地替换其格子（异步权限 / 可用回应回包）。
    pub fn update_reaction_items(
        &mut self,
        items: Vec<(crate::data::emoji::EmojiRef, Box<dyn FnOnce()>)>,
        show_more: bool,
    ) -> bool {
        let Some(open) = self.open.as_mut() else {
            return false;
        };
        let Some(row) = open
            .panels
            .first()
            .and_then(|panel| panel.menu.reaction_row.as_ref())
        else {
            return false;
        };
        row.set_items(items);
        row.set_more_visible(show_more);
        true
    }

    pub fn close(&mut self) {
        self.open = None;
    }

    /// 取走动作。菜单在动作产生时已经关闭；调用方可以安全地打开其它窗口/菜单。
    pub fn take_action(&mut self) -> Option<MenuAction> {
        self.action.take()
    }

    /// 把展开中的面板抬到本菜单层的最上层（子菜单跟着父面板一起抬）。
    ///
    /// egui 只在 Area 首次出现或被按下时自动 `move_to_top`。宿主本身是 Foreground
    /// 浮层（例如 `egui::Modal` 的全屏 backdrop）时，那个浮层会在任意一次按下后抬到
    /// 顶，而已存在的菜单层不会被自动抬起，菜单就会落在浮层下面、点不到。
    /// 菜单 `show` 之后调用本方法把它抬回来。
    pub fn bring_to_front(&self, ctx: &Context) {
        let Some(open) = self.open.as_ref() else {
            return;
        };
        for depth in 0..open.panels.len() {
            ctx.move_to_top(LayerId::new(
                super::MENU_ORDER,
                self.id.with(("context_menu_panel", depth)),
            ));
        }
    }

    /// 渲染并处理菜单。必须在应用每帧的 UI 代码中调用。
    pub fn show(&mut self, ctx: &Context) -> MenuResponse {
        let Some(mut open) = self.open.take() else {
            return MenuResponse {
                has_action: self.action.is_some(),
                ..MenuResponse::default()
            };
        };
        let mut response = MenuResponse::default();

        // 滚动 / 拖动背后的内容：菜单先收起，本帧不画全屏点击层，让列表接住这次滚动。
        if scrolling_outside_menu(ctx, &open) {
            response.closed = true;
            response.has_action = self.action.is_some();
            return response;
        }

        if open.suppress_outside_click {
            let still_opening_click =
                ctx.input(|input| input.pointer.any_down() || input.pointer.any_click());
            if !still_opening_click {
                open.suppress_outside_click = false;
            }
        }

        if open.suppress_hover_submenu && ctx.input(|input| input.pointer.delta() != Vec2::ZERO) {
            open.suppress_hover_submenu = false;
        }

        let mut close_all = false;
        let mut activate = None;
        let mut open_selected_submenu = false;
        let depth = open.panels.len() - 1;
        ctx.input_mut(|input| {
            if input.consume_key(Modifiers::NONE, Key::Escape) {
                if open.panels.len() > 1 {
                    close_submenu(&mut open);
                    open.suppress_hover_submenu = true;
                } else {
                    close_all = true;
                }
            } else if input.consume_key(Modifiers::NONE, Key::ArrowDown) {
                move_selection(&mut open.panels[depth], 1);
            } else if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
                move_selection(&mut open.panels[depth], -1);
            } else if input.consume_key(Modifiers::NONE, Key::Home) {
                jump_selection(&mut open.panels[depth], false);
            } else if input.consume_key(Modifiers::NONE, Key::End) {
                jump_selection(&mut open.panels[depth], true);
            } else if input.consume_key(Modifiers::NONE, Key::ArrowRight) {
                open_selected_submenu = true;
            } else if input.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                if open.panels.len() > 1 {
                    close_submenu(&mut open);
                    open.suppress_hover_submenu = true;
                }
            } else if input.consume_key(Modifiers::NONE, Key::Enter) {
                activate = open.panels[depth].selected;
            }
        });

        if close_all {
            response.closed = true;
            response.has_action = self.action.is_some();
            return response;
        }

        if open_selected_submenu {
            if let Some(index) = open.panels[depth].selected {
                response.submenu_opened |= open_submenu(&mut open, depth, index, ctx);
            }
        }
        if let Some(index) = activate {
            let (closed, action) = activate_item(&mut open, depth, index, ctx);
            response.activated = Some(index);
            response.submenu_opened |= !closed && action.is_none();
            if closed {
                self.action = action;
                response.closed = true;
                response.has_action = self.action.is_some();
                return response;
            }
        }

        // 快捷回应胶囊：画在根面板**上方**，与菜单同宽、一起移动。
        // 必须在渲染面板之前取矩形（面板位置在本帧 render_panel 里才最终确定，
        // 所以先用上一帧的 rect；首帧为空时退回锚点位置）。
        let mut reaction_clicked = false;
        if let Some(menu) = open.panels.first().map(|panel| &panel.menu) {
            if let Some(row) = menu.reaction_row.clone() {
                // 用未缩放的 pos + 目标尺寸：`panel.rect` 是上一帧**动画中**的矩形，
                // 弹出动画前几帧还缩小着，拿它对齐会让胶囊比菜单窄一截。
                let size = menu.panel_size(ctx.viewport_rect());
                let root_rect = Rect::from_min_size(open.panels[0].pos, size);
                if let Some(output) = super::reaction_bar::show(ctx, &row, root_rect, 1.0) {
                    reaction_clicked = output.clicked;
                }
            }
        }
        if reaction_clicked {
            response.closed = true;
            response.has_action = self.action.is_some();
            return response;
        }

        let mut depth = 0;
        while depth < open.panels.len() {
            let panel_output = render_panel(ctx, &mut open.panels[depth], depth, self.id);
            // 点击面板外：关闭整组菜单，同时吞掉这次点击（全屏点击层与根面板同层，
            // 排在面板内容之前，见 render_panel 开头说明）。
            if panel_output.outside_clicked && !open.suppress_outside_click {
                response.closed = true;
                break;
            }
            for event in panel_output.events {
                match event {
                    PanelEvent::Hover(index) => {
                        if let Some(child) = open.panels.get(depth + 1) {
                            if child.source != Some((depth, index)) {
                                truncate_panels(&mut open, depth + 1);
                            }
                        }
                        if !open.suppress_hover_submenu
                            && item_at(&open, depth, index)
                                .is_some_and(|item| item.submenu.is_some())
                        {
                            response.submenu_opened |= open_submenu(&mut open, depth, index, ctx);
                        }
                    }
                    PanelEvent::Click(index) => {
                        if item_at(&open, depth, index).is_some_and(|item| item.submenu.is_some()) {
                            response.submenu_opened |= open_submenu(&mut open, depth, index, ctx);
                        } else {
                            let (closed, action) = activate_item(&mut open, depth, index, ctx);
                            response.activated = Some(index);
                            if closed {
                                self.action = action;
                                response.closed = true;
                                break;
                            }
                        }
                    }
                }
            }
            depth += 1;
        }

        if response.closed {
            response.has_action = self.action.is_some();
            return response;
        }

        let now = Instant::now();
        let animating = open
            .panels
            .iter()
            .any(|panel| animation_progress(panel.started, now) < 1.0 && pop_freeze().is_none());
        if animating {
            ctx.request_repaint();
        }

        self.open = Some(open);
        response.has_action = self.action.is_some();
        response
    }
}

fn selectable_indices(menu: &Menu) -> Vec<usize> {
    menu.entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| match entry {
            MenuEntry::Item(item) if !item.disabled => Some(index),
            _ => None,
        })
        .collect()
}

pub(super) fn move_selection(panel: &mut PanelState, delta: isize) {
    let selectable = selectable_indices(&panel.menu);
    if selectable.is_empty() {
        return;
    }
    let current = panel
        .selected
        .and_then(|index| selectable.iter().position(|candidate| *candidate == index));
    let next = match current {
        Some(current) => {
            let len = selectable.len() as isize;
            (current as isize + delta).rem_euclid(len) as usize
        }
        None if delta < 0 => selectable.len() - 1,
        None => 0,
    };
    panel.selected = Some(selectable[next]);
    // 只有键盘移动才滚动：悬停也滚会把指针下的行顶走，形成「一直在滚」的死循环。
    panel.scroll_to = panel.selected;
}

pub(super) fn jump_selection(panel: &mut PanelState, last: bool) {
    let selectable = selectable_indices(&panel.menu);
    panel.selected = if last {
        selectable.last().copied()
    } else {
        selectable.first().copied()
    };
    panel.scroll_to = panel.selected;
}

pub(super) fn item_at(open: &OpenMenu, depth: usize, index: usize) -> Option<&MenuItem> {
    match open.panels.get(depth)?.menu.entries.get(index)? {
        MenuEntry::Item(item) => Some(item),
        MenuEntry::Separator => None,
    }
}

fn item_at_mut(open: &mut OpenMenu, depth: usize, index: usize) -> Option<&mut MenuItem> {
    match open.panels.get_mut(depth)?.menu.entries.get_mut(index)? {
        MenuEntry::Item(item) => Some(item),
        MenuEntry::Separator => None,
    }
}

/// 关闭最深子菜单并把子菜单数据还回父项，父项之后还能再次展开。
pub(super) fn close_submenu(open: &mut OpenMenu) -> bool {
    if open.panels.len() <= 1 {
        return false;
    }
    // 上面已经判过 len() > 1；取不到直接当作没关成（H12）。
    let Some(panel) = open.panels.pop() else {
        return false;
    };
    if let Some((parent_depth, index)) = panel.source {
        if let Some(item) = item_at_mut(open, parent_depth, index) {
            item.submenu = Some(panel.menu);
        }
    }
    true
}

fn truncate_panels(open: &mut OpenMenu, keep_len: usize) {
    while open.panels.len() > keep_len {
        close_submenu(open);
    }
}

pub(super) fn open_submenu(open: &mut OpenMenu, depth: usize, index: usize, ctx: &Context) -> bool {
    let Some(parent_panel) = open.panels.get(depth) else {
        return false;
    };
    let Some(row) = parent_panel.row_rects.get(index).copied() else {
        return false;
    };
    if !row.is_finite() || row.is_negative() {
        return false;
    }
    if let Some(child) = open.panels.get(depth + 1) {
        if child.source == Some((depth, index)) {
            return false;
        }
    }

    let viewport = ctx.viewport_rect();
    let (_size, placement) = {
        let Some(item) = item_at(open, depth, index) else {
            return false;
        };
        let Some(menu) = &item.submenu else {
            return false;
        };
        if item.disabled || menu.is_empty() {
            return false;
        }
        let size = menu.panel_size(viewport);
        (
            size,
            resolve_submenu(row, parent_panel.rect, size, viewport),
        )
    };

    truncate_panels(open, depth + 1);
    // 上面已经取过并判过 submenu；再取不到就当作没开成（H12）。
    let Some(menu) = item_at_mut(open, depth, index).and_then(|item| item.submenu.take()) else {
        return false;
    };
    open.panels.push(PanelState::new(
        menu,
        placement,
        Instant::now(),
        Some((depth, index)),
    ));
    open.suppress_hover_submenu = false;
    true
}

/// 返回（是否关闭整组菜单，待执行动作）。
fn activate_item(
    open: &mut OpenMenu,
    depth: usize,
    index: usize,
    ctx: &Context,
) -> (bool, Option<MenuAction>) {
    let Some(item) = item_at(open, depth, index) else {
        return (false, None);
    };
    if item.disabled {
        return (false, None);
    }
    if item.submenu.is_some() {
        open_submenu(open, depth, index, ctx);
        return (false, None);
    }
    let action = item_at_mut(open, depth, index).and_then(|item| item.action.take());
    (action.is_some(), action)
}
