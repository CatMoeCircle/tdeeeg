//! 输入框右键菜单：撤销 / 重做 / 剪切 / 复制 / 粘贴 / 删除 / 格式设置 ▸ / 全选。
//!
//! 复用项目通用的 `context_menu` 宿主（与顶栏「更多」、消息右键同一套事件与关闭行为），
//! 「格式设置」用它的子菜单能力展开 `format_bar::submenu` 那一列格式项。
//!
//! 宿主含 `FnOnce` 闭包，不能放 egui 临时数据；按项目既有做法用 `thread_local` 持有。

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui::{self, Pos2};

use crate::store::draft_format::DraftFormat;
use crate::ui::components::context_menu::{ContextMenu, Menu, MenuAnchor, MenuItem};
use crate::ui::components::icons::Icon;
use crate::ui::pages::message::format_bar::{self, FormatBarData};
use crate::ui::pages::message::input::{EditCommand, FormatMenuAction};

/// 一帧的菜单数据。
pub struct ComposerMenuData<'a> {
    pub text: &'a str,
    /// 打开菜单那一刻的选区（UTF-8 byte）；空 = 没有选中文字。
    pub selection: std::ops::Range<usize>,
    pub formats: &'a [DraftFormat],
    pub can_undo: bool,
    pub can_redo: bool,
    pub has_selection: bool,
    pub can_paste: bool,
}

/// 菜单产生的动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerMenuAction {
    /// 编辑命令（撤销 / 剪切 / 复制 / 粘贴 / 删除 / 全选）。
    /// 附带**开菜单那一刻**的光标 / 选区（UTF-8 byte）；Undo/Redo 忽略区间。
    Edit(EditCommand, std::ops::Range<usize>),
    /// 格式设置子菜单里的条目，附带**开菜单那一刻**的选区（UTF-8 byte）。
    ///
    /// 不能等点中条目时再读 TextEdit 的选区：点菜单已经让输入框失焦、选区也没了。
    Format(FormatMenuAction, std::ops::Range<usize>),
}

struct Host {
    menu: ContextMenu,
    slot: Rc<RefCell<Option<ComposerMenuAction>>>,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

/// 在 pointer 处打开输入框右键菜单。
pub fn open(ctx: &egui::Context, pointer: Pos2, data: ComposerMenuData<'_>) {
    let slot: Rc<RefCell<Option<ComposerMenuAction>>> = Rc::new(RefCell::new(None));
    let menu = build(&data, Rc::clone(&slot));
    let mut context_menu = ContextMenu::with_id(egui::Id::unique("tdeeeg-composer-context-menu"));
    context_menu.open(ctx, menu, MenuAnchor::point(pointer));
    HOST.with(|host| {
        *host.borrow_mut() = Some(Host {
            menu: context_menu,
            slot,
        });
    });
}

/// 渲染菜单并取走这一帧的动作（None = 没有动作）。
pub fn show(ctx: &egui::Context) -> Option<ComposerMenuAction> {
    HOST.with(|cell| {
        let mut host_ref = cell.borrow_mut();
        let Some(host) = host_ref.as_mut() else {
            return None;
        };
        host.menu.show(ctx);
        if let Some(run) = host.menu.take_action() {
            run();
        }
        let action = host.slot.borrow_mut().take();
        let still_open = host.menu.is_open();
        if !still_open {
            *host_ref = None;
        }
        action
    })
}

/// 输入框右键菜单是否展开（Android 系统返回键先收菜单）。
pub fn is_open() -> bool {
    HOST.with(|host| {
        host.borrow()
            .as_ref()
            .is_some_and(|host| host.menu.is_open())
    })
}

/// 收起菜单（切会话 / 点别处时调用）。
pub fn close() {
    HOST.with(|host| *host.borrow_mut() = None);
}

fn build(data: &ComposerMenuData<'_>, slot: Rc<RefCell<Option<ComposerMenuAction>>>) -> Menu {
    // 每个条目各要一份 `FnOnce`：共享同一个 slot 只能靠 Rc 克隆。
    let push = |command: EditCommand, slot: &Rc<RefCell<Option<ComposerMenuAction>>>| {
        let slot = Rc::clone(slot);
        let selection = data.selection.clone();
        move || *slot.borrow_mut() = Some(ComposerMenuAction::Edit(command, selection.clone()))
    };
    let undo = crate::i18n::tr("Undo", "own.profile.revoke");
    let redo = crate::i18n::tr("Redo", "Redo");
    let cut = crate::i18n::tr("Cut", "Cut");
    let copy = crate::i18n::tr("Copy", "Copy");
    let paste = crate::i18n::tr("Paste", "Paste");
    let delete = crate::i18n::tr("Delete", "Delete");
    let select_all = crate::i18n::tr("SelectAll", "SelectAll");
    let formatting = crate::i18n::tr("TextFormatting", "Formatting");

    // 格式子菜单：点击同样走 slot，区间用**打开菜单那一刻**的选区。
    let format_slot = Rc::clone(&slot);
    let format_selection = data.selection.clone();
    let emit_selection = format_selection.clone();
    let format_menu = format_bar::submenu(
        data.text,
        data.selection.clone(),
        &FormatBarData {
            formats: data.formats,
        },
        move |action| {
            *format_slot.borrow_mut() =
                Some(ComposerMenuAction::Format(action, emit_selection.clone()));
        },
    );

    Menu::new()
        .width(232.0)
        .item(
            MenuItem::new(undo, push(EditCommand::Undo, &slot))
                .icon(Icon::RotateCcw)
                .shortcut("Ctrl+Z")
                .disabled(!data.can_undo),
        )
        .item(
            MenuItem::new(redo, push(EditCommand::Redo, &slot))
                .icon(Icon::RefreshCw)
                .shortcut("Ctrl+Y")
                .disabled(!data.can_redo),
        )
        .separator()
        .item(
            MenuItem::new(cut, push(EditCommand::Cut, &slot))
                .icon(Icon::Paperclip)
                .shortcut("Ctrl+X")
                .disabled(!data.has_selection),
        )
        .item(
            MenuItem::new(copy, push(EditCommand::Copy, &slot))
                .icon(Icon::Copy)
                .shortcut("Ctrl+C")
                .disabled(!data.has_selection),
        )
        .item(
            MenuItem::new(paste, push(EditCommand::Paste, &slot))
                .icon(Icon::Type)
                .shortcut("Ctrl+V")
                .disabled(!data.can_paste),
        )
        .separator()
        .item(
            MenuItem::new(delete, push(EditCommand::Delete, &slot))
                .icon(Icon::Trash2)
                .disabled(!data.has_selection),
        )
        .separator()
        .item(MenuItem::submenu(formatting, format_menu).icon(Icon::Type))
        .separator()
        .item(
            MenuItem::new(select_all, push(EditCommand::SelectAll, &slot))
                .icon(Icon::Check)
                .shortcut("Ctrl+A"),
        )
}
