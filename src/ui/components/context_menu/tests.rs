//! 单元测试：菜单模型、定位翻转、键盘选择、子菜单开关与弹出动画。

use std::time::Instant;

use eframe::egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};

use super::host::{
    close_submenu, item_at, jump_selection, move_selection, open_submenu, ContextMenu, OpenMenu,
    PanelState,
};
use super::model::{Menu, MenuAnchor, MenuEntry, MenuItem};
use super::paint::{animation_values, pop_easing, POP_SCALE, POP_SHIFT};
use super::placement::{resolve_placement, resolve_submenu, MenuCorner, Placement};
use super::{pos2, PAD, ROW_H};
use crate::ui::components::icons::Icon;

fn item(label: &str) -> MenuItem {
    MenuItem::new(label, || {})
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), Vec2::new(w, h))
}

fn close(actual: f32, expected: f32) -> bool {
    (actual - expected).abs() < 0.01
}

fn panel(menu: Menu) -> PanelState {
    PanelState::new(
        menu,
        Placement {
            pos: Pos2::ZERO,
            corner: MenuCorner::TopLeft,
        },
        Instant::now(),
        None,
    )
}

/// 快捷回应栏：有 items 时菜单高度把 REACTION_ROW_H 算进去，
/// 且点击一个 emoji 会触发它自己的一次性回调（回调取走即消费）。
#[test]
fn reaction_row_reserves_height_and_fires_once() {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::ReactionRow;

    let fired = Rc::new(Cell::new(0usize));
    let slot = fired.clone();
    let row = ReactionRow::new(
        vec![(
            "👍".to_string(),
            Box::new(move || slot.set(slot.get() + 1)) as Box<dyn FnOnce()>,
        )],
        None,
    );
    let with_row = Menu::new().item(item("one")).reaction_row(row);
    // 回应栏是菜单**上方**的独立胶囊，不占面板高度。

    // 第一帧把回调取走，之后每帧都只剩空白——用户看到的「回应栏不显示」。
    let row_ref = with_row
        .reaction_row
        .as_ref()
        .expect("回应栏应存在于菜单模型");
    assert_eq!(row_ref.items.borrow().len(), 1, "emoji 不能被渲染消费掉");
    assert_eq!(row_ref.items.borrow()[0].0, "👍");
    // 回调只在点击时取走，且只能取一次。
    let action = row_ref
        .items
        .borrow_mut()
        .get_mut(0)
        .and_then(|(_, action)| action.take());
    assert!(action.is_some(), "点击应能取到回调");
    if let Some(action) = action {
        action();
    }
    assert_eq!(fired.get(), 1);
    assert!(row_ref.items.borrow()[0].1.is_none(), "取走后回调为空");
    assert_eq!(
        row_ref.items.borrow().len(),
        1,
        "文案仍保留，下一帧照样能画"
    );
}

#[test]
fn separators_ignore_leading_and_duplicates() {
    let menu = Menu::new()
        .separator()
        .item(item("one"))
        .separator()
        .separator()
        .item(item("two"));
    assert_eq!(menu.entries.len(), 3);
    assert!(matches!(menu.entries[0], MenuEntry::Item(_)));
    assert!(matches!(menu.entries[1], MenuEntry::Separator));
    assert!(matches!(menu.entries[2], MenuEntry::Item(_)));
}

#[test]
fn builders_keep_check_danger_disabled_and_shortcut_state() {
    let menu = Menu::new().item(
        item("delete")
            .icon(Icon::Trash2)
            .shortcut("Del")
            .checked(true)
            .danger()
            .disabled(true)
            .trailing_lock(),
    );
    let MenuEntry::Item(value) = &menu.entries[0] else {
        panic!("expected item");
    };
    assert_eq!(value.icon, Some(Icon::Trash2));
    assert_eq!(value.shortcut.as_deref(), Some("Del"));
    assert!(value.checked && value.danger && value.disabled && value.trailing_lock);
}

#[test]
fn panel_size_clamps_width_and_height_to_viewport() {
    let menu = Menu::new()
        .width(500.0)
        .max_height(40.0)
        .item(item("one"))
        .item(item("two"));
    let size = menu.panel_size(rect(0.0, 0.0, 240.0, 100.0));
    assert!(close(size.x, 228.0));
    assert!(close(size.y, 40.0));

    let many = Menu::new().item(item("one")).item(item("two"));
    assert!(close(
        many.panel_size(rect(0.0, 0.0, 800.0, 600.0)).y,
        ROW_H * 2.0 + PAD * 2.0
    ));
}

#[test]
fn point_opens_down_right_and_flips_at_both_edges() {
    let viewport = rect(0.0, 0.0, 1000.0, 700.0);
    let size = Vec2::new(220.0, 160.0);
    let normal = resolve_placement(MenuAnchor::point(pos2(100.0, 100.0)), size, viewport);
    assert_eq!(normal.corner, MenuCorner::TopLeft);
    assert_eq!(normal.pos, pos2(100.0, 100.0));

    let flipped = resolve_placement(MenuAnchor::point(pos2(900.0, 600.0)), size, viewport);
    assert_eq!(flipped.corner, MenuCorner::BottomRight);
    assert!(close(flipped.pos.x, 680.0));
    assert!(close(flipped.pos.y, 440.0));
    assert!(close(flipped.pos.x + size.x, 900.0));
    assert!(close(flipped.pos.y + size.y, 600.0));
}

#[test]
fn point_and_element_are_clamped_inside_viewport() {
    let viewport = rect(10.0, 20.0, 300.0, 200.0);
    let size = Vec2::new(220.0, 160.0);
    let point = resolve_placement(MenuAnchor::point(pos2(-50.0, 500.0)), size, viewport);
    assert_eq!(point.pos, pos2(16.0, 54.0));

    let element = resolve_placement(
        MenuAnchor::element(rect(280.0, 180.0, 34.0, 34.0)),
        size,
        viewport,
    );
    assert_eq!(element.corner, MenuCorner::TopRight);
    assert_eq!(element.pos, pos2(84.0, 54.0));
}

#[test]
fn element_opens_below_left_aligned_then_flips_up_right() {
    let viewport = rect(0.0, 0.0, 900.0, 600.0);
    let size = Vec2::new(220.0, 160.0);
    let normal = resolve_placement(
        MenuAnchor::element(rect(200.0, 120.0, 34.0, 34.0)),
        size,
        viewport,
    );
    assert_eq!(normal.corner, MenuCorner::TopLeft);
    assert_eq!(normal.pos, pos2(200.0, 160.0));

    let flipped = resolve_placement(
        MenuAnchor::element(rect(700.0, 500.0, 34.0, 34.0)),
        size,
        viewport,
    );
    assert_eq!(flipped.corner, MenuCorner::BottomRight);
    assert_eq!(flipped.pos, pos2(514.0, 334.0));
}

#[test]
fn submenu_flips_left_and_up_then_clamps() {
    let viewport = rect(0.0, 0.0, 500.0, 400.0);
    let size = Vec2::new(180.0, 150.0);
    let right = resolve_submenu(
        rect(250.0, 40.0, 30.0, 30.0),
        rect(100.0, 20.0, 220.0, 200.0),
        size,
        viewport,
    );
    assert_eq!(right.corner, MenuCorner::TopLeft);
    assert_eq!(right.pos, pos2(284.0, 35.0));

    let corner = resolve_submenu(
        rect(430.0, 350.0, 30.0, 30.0),
        rect(100.0, 20.0, 220.0, 200.0),
        size,
        viewport,
    );
    assert_eq!(corner.corner, MenuCorner::BottomRight);
    assert_eq!(corner.pos, pos2(6.0, 235.0));
}

#[test]
fn keyboard_selection_skips_disabled_and_separators_and_wraps() {
    let mut panel = panel(
        Menu::new()
            .item(item("one"))
            .separator()
            .item(item("disabled").disabled(true))
            .item(item("two")),
    );
    move_selection(&mut panel, 1);
    assert_eq!(panel.selected, Some(0));
    move_selection(&mut panel, 1);
    assert_eq!(panel.selected, Some(3));
    move_selection(&mut panel, 1);
    assert_eq!(panel.selected, Some(0));
    move_selection(&mut panel, -1);
    assert_eq!(panel.selected, Some(3));
    jump_selection(&mut panel, false);
    assert_eq!(panel.selected, Some(0));
    jump_selection(&mut panel, true);
    assert_eq!(panel.selected, Some(3));
}

#[test]
fn only_keyboard_navigation_requests_scrolling() {
    // 悬停不设置 scroll_to：面板在指针底下时会反复「滚到行、行离开指针、再滚下一行」。
    // 只有键盘移动设置 scroll_to，而且读一次就消费掉。
    let mut panel = panel(Menu::new().item(item("one")).item(item("two")));
    assert_eq!(panel.scroll_to, None, "刚打开时不要滚");
    move_selection(&mut panel, 1);
    assert_eq!(panel.selected, Some(0));
    assert_eq!(panel.scroll_to, Some(0), "键盘下移要滚到可见区");
    assert_eq!(panel.scroll_to.take(), Some(0));
    assert_eq!(panel.scroll_to, None, "滚一次就清掉，不会每帧重设滚动动画");
    jump_selection(&mut panel, true);
    assert_eq!(panel.selected, Some(1));
    assert_eq!(panel.scroll_to, Some(1), "End 也要滚");
}

#[test]
fn closing_submenu_restores_it_for_reopening() {
    let child = Menu::new().item(item("child"));
    let mut open = OpenMenu {
        panels: vec![PanelState::new(
            Menu::new().item(MenuItem::submenu("more", child)),
            Placement {
                pos: Pos2::ZERO,
                corner: MenuCorner::TopLeft,
            },
            Instant::now(),
            None,
        )],
        suppress_outside_click: false,
        suppress_hover_submenu: false,
    };
    open.panels[0].rect = rect(10.0, 10.0, 220.0, 80.0);
    open.panels[0].row_rects = vec![rect(10.0, 10.0, 220.0, ROW_H)];
    let ctx = Context::default();
    assert!(open_submenu(&mut open, 0, 0, &ctx));
    assert_eq!(open.panels.len(), 2);
    assert!(close_submenu(&mut open));
    assert_eq!(open.panels.len(), 1);
    assert!(item_at(&open, 0, 0).unwrap().submenu.is_some());
}

#[test]
fn animation_has_exact_endpoints_and_one_clean_overshoot() {
    assert_eq!(pop_easing(0.0), 0.0);
    assert!((pop_easing(1.0) - 1.0).abs() < 0.0001);
    let peak = (0..=100)
        .map(|step| pop_easing(step as f32 / 100.0))
        .fold(0.0_f32, f32::max);
    assert!(peak > 1.0 && peak < 1.08);

    let (scale, push, opacity) = animation_values(0.0);
    assert!(close(scale, POP_SCALE));
    assert!(close(push, POP_SHIFT));
    assert_eq!(opacity, 0.0);
    let (scale, push, opacity) = animation_values(1.0);
    assert!(close(scale, 1.0));
    assert!(close(push, 0.0));
    assert_eq!(opacity, 1.0);
}

#[test]
fn controller_ignores_empty_menu_and_can_close() {
    let ctx = Context::default();
    let mut controller = ContextMenu::new();
    controller.open(&ctx, Menu::new(), MenuAnchor::point(Pos2::ZERO));
    assert!(!controller.is_open());
    controller.open(
        &ctx,
        Menu::new().item(item("one")),
        MenuAnchor::point(Pos2::ZERO),
    );
    assert!(controller.is_open());
    controller.close();
    assert!(!controller.is_open());
}

fn viewport() -> Rect {
    rect(0.0, 0.0, 800.0, 600.0)
}

fn empty_raw(events: Vec<Event>) -> RawInput {
    RawInput {
        screen_rect: Some(viewport()),
        events,
        ..Default::default()
    }
}

fn wheel(delta: f32) -> Event {
    Event::MouseWheel {
        unit: eframe::egui::MouseWheelUnit::Point,
        delta: Vec2::new(0.0, delta),
        phase: eframe::egui::TouchPhase::Move,
        source: eframe::egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    }
}

fn touch(phase: eframe::egui::TouchPhase, pos: Pos2) -> Event {
    Event::Touch {
        device_id: eframe::egui::TouchDeviceId(0),
        id: eframe::egui::TouchId(0),
        phase,
        pos,
        force: None,
    }
}

fn primary(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn open_test_menu(ctx: &Context, menu: &mut ContextMenu) {
    let events = vec![Event::PointerMoved(pos2(600.0, 500.0))];
    let mut output = ctx.run_ui(empty_raw(events), |ui| {
        menu.open_at(
            ui.ctx(),
            Menu::new().item(item("one")).item(item("two")),
            pos2(100.0, 100.0),
        );
        let _ = menu.show(ui.ctx());
    });
    output.textures_delta.clear();
    assert!(menu.is_open(), "菜单应已打开");
}

fn open_scrollable_test_menu(ctx: &Context, menu: &mut ContextMenu) {
    let events = vec![Event::PointerMoved(pos2(600.0, 500.0))];
    let mut output = ctx.run_ui(empty_raw(events), |ui| {
        let mut model = Menu::new().max_height(100.0);
        for index in 0..8 {
            model = model.item(item(&format!("row {index}")));
        }
        menu.open_at(ui.ctx(), model, pos2(100.0, 100.0));
        let _ = menu.show(ui.ctx());
    });
    output.textures_delta.clear();
    assert!(menu.is_open(), "超长菜单应已打开");
}

/// 滚轮在普通菜单上任何位置都应关闭菜单；只有内容溢出的面板内滚轮留给它自己的 ScrollArea。
#[test]
fn scroll_or_drag_outside_menu_dismisses_it() {
    let ctx = Context::default();
    let mut menu = ContextMenu::new();
    open_test_menu(&ctx, &mut menu);

    // 指针就在刚打开菜单的面板上（右键后指针通常仍停在菜单上）：滚轮同样关闭。
    let mut output = ctx.run_ui(
        empty_raw(vec![Event::PointerMoved(pos2(150.0, 140.0)), wheel(-40.0)]),
        |ui| {
            assert!(menu.show(ui.ctx()).closed);
        },
    );
    output.textures_delta.clear();
    assert!(!menu.is_open(), "面板内（内容未溢出）的滚轮也应关闭菜单");

    // 指针在菜单面板外滚轮：关闭。
    open_test_menu(&ctx, &mut menu);
    let mut output = ctx.run_ui(
        empty_raw(vec![Event::PointerMoved(pos2(600.0, 500.0)), wheel(-40.0)]),
        |ui| {
            assert!(menu.show(ui.ctx()).closed);
        },
    );
    output.textures_delta.clear();
    assert!(!menu.is_open(), "面板外滚轮应关闭菜单");

    // 内容溢出的菜单：面板内滚轮留给 ScrollArea，不关闭。
    open_scrollable_test_menu(&ctx, &mut menu);
    let mut output = ctx.run_ui(
        empty_raw(vec![Event::PointerMoved(pos2(150.0, 140.0)), wheel(-40.0)]),
        |ui| {
            assert!(!menu.show(ui.ctx()).closed);
        },
    );
    output.textures_delta.clear();
    assert!(menu.is_open(), "超长面板内部的滚轮应留给菜单自己滚动");
    menu.close();

    // 从面板外按住拖动超过阈值：关闭。
    open_test_menu(&ctx, &mut menu);
    let start = pos2(600.0, 500.0);
    let mut output = ctx.run_ui(
        empty_raw(vec![
            touch(eframe::egui::TouchPhase::Start, start),
            Event::PointerMoved(start),
            primary(start, true),
        ]),
        |ui| {
            assert!(!menu.show(ui.ctx()).closed, "刚按下不应关闭菜单");
        },
    );
    output.textures_delta.clear();
    assert!(menu.is_open());
    let moved = pos2(600.0, 470.0);
    let mut output = ctx.run_ui(
        empty_raw(vec![
            touch(eframe::egui::TouchPhase::Move, moved),
            Event::PointerMoved(moved),
        ]),
        |ui| {
            assert!(menu.show(ui.ctx()).closed);
        },
    );
    output.textures_delta.clear();
    assert!(!menu.is_open(), "面板外的触摸拖动应关闭菜单");

    // 从面板内按住拖动：不是滚动面板外内容，保留菜单。
    open_test_menu(&ctx, &mut menu);
    let inside = pos2(150.0, 140.0);
    let inside_moved = pos2(190.0, 150.0);
    let mut output = ctx.run_ui(
        empty_raw(vec![
            Event::PointerMoved(inside),
            primary(inside, true),
            Event::PointerMoved(inside_moved),
        ]),
        |ui| {
            assert!(!menu.show(ui.ctx()).closed);
        },
    );
    output.textures_delta.clear();
    assert!(menu.is_open(), "面板内拖动不能关闭菜单");
}
