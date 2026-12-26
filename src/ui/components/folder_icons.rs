//! 文件夹图标绘制：`data::folder_icons` 的码点 → `telegram.ttf` 字形。

use eframe::egui::{Color32, Rect, Ui};

use crate::ui::components::telegram_symbols;

/// 在 `rect` 里画下标对应的文件夹图标（描边字形，颜色由调用方决定）。
pub fn paint(ui: &Ui, index: usize, rect: Rect, color: Color32) {
    telegram_symbols::paint_codepoint(ui, crate::data::folder_icons::glyph(index), rect, color);
}
