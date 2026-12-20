//! 输入框富文本「格式设置」子菜单。
//!
//! 输入框右击弹出的是完整右键菜单（撤销 / 剪切 / 复制 / 粘贴 … / 格式设置 ▸ / 全选），
//! 本模块只负责其中「格式设置」这一级：返回一个 `context_menu::Menu`，由输入区的
//! `ContextMenu` 宿主以子菜单形式展开。
//!
//! 格式操作通过右键菜单提供：不占输入区布局，也不随选区自动出现。

use std::ops::Range;
use std::rc::Rc;

use crate::store::draft_format::{self, DraftFormat, FormatKind};
use crate::ui::components::context_menu::{Menu, MenuItem};
use crate::ui::components::icons::Icon;
use crate::ui::pages::message::input::FormatMenuAction;

/// 格式子菜单的只读数据。
pub struct FormatBarData<'a> {
    pub formats: &'a [DraftFormat],
}

const FORMATS: [(FormatKind, Icon); 7] = [
    (FormatKind::Bold, Icon::Bold),
    (FormatKind::Italic, Icon::Italic),
    (FormatKind::Underline, Icon::Underline),
    (FormatKind::Strike, Icon::Strikethrough),
    (FormatKind::Quote, Icon::Quote),
    (FormatKind::Code, Icon::Code),
    (FormatKind::Spoiler, Icon::EyeOff),
];

/// 构建「格式设置」子菜单。
///
/// `text` / `selection` 用来给已覆盖的格式打勾；`emit` 把点击送到输入区。
pub fn submenu(
    text: &str,
    selection: Range<usize>,
    data: &FormatBarData<'_>,
    emit: impl Fn(FormatMenuAction) + 'static,
) -> Menu {
    let active = draft_format::covered_bits(text, data.formats, selection);
    // 多个条目各要一份 `FnOnce`，共享同一个回调只能靠 Rc。
    let emit: Rc<dyn Fn(FormatMenuAction)> = Rc::new(emit);
    let mut menu = Menu::new();
    for (kind, icon) in FORMATS {
        let is_active = active & kind.bit() != 0;
        let label = crate::i18n::tr(kind.label_key(), kind.own_label()).to_string();
        let emit = Rc::clone(&emit);
        let mut item = MenuItem::new(label, move || emit(FormatMenuAction::Toggle(kind)))
            .icon(icon)
            .shortcut(kind.shortcut());
        if is_active {
            item = item.checked(true);
        }
        menu = menu.item(item);
    }
    // 日期不是纯格式位：要先选时间点，再插入带 unix_time 的实体。
    let date_label = crate::i18n::tr("AccDescrIVInsertDate", "AccDescrIVInsertDate");
    let emit_date = Rc::clone(&emit);
    menu = menu.item(
        MenuItem::new(date_label, move || emit_date(FormatMenuAction::InsertDate))
            .icon(Icon::Calendar),
    );
    // 「常规」= 清除格式（Ctrl+Shift+N）。
    let regular = crate::i18n::tr("Regular", "Regular");
    menu = menu.item(
        MenuItem::new(regular, move || emit(FormatMenuAction::Clear))
            .icon(Icon::Eraser)
            .shortcut("Ctrl+Shift+N"),
    );
    menu
}
