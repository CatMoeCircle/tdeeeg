//! 滚轮选择器（iOS 闹钟那种上下滚动的列表）。
//!
//! 只画一列滚轮：中间高亮带标出当前值，滚动停下后自动吸附到最近一行。多列并排
//! （时 / 分、年 / 月）由调用方用 `ui.horizontal` 组合，本组件不关心列数。
//!
//! 选中值由「哪一行离视口中心最近」决定：egui 0.37 的 `ScrollAreaState.offset` 是私有的，
//! 所以这里在绘制时记下每行矩形，再按中心距离取最近行，避免依赖内部字段。

use std::cell::RefCell;

use eframe::egui::{self, CornerRadius, Sense, Ui, Vec2};

use crate::theme;

/// 单行高度（pt）。
pub const ROW_H: f32 = 28.0;
/// 滚轮默认高度：正好 3 行（上 / 中 / 下各一行），不露出半截行。
pub const HEIGHT: f32 = ROW_H * 3.0;

/// 滚轮状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WheelState {
    pub selected: usize,
    pub count: usize,
}

impl WheelState {
    pub fn new(selected: usize, count: usize) -> Self {
        Self {
            selected: selected.min(count.saturating_sub(1)),
            count: count.max(1),
        }
    }

    /// 选项数量变化时把选中夹进范围（例如 1 月 → 2 月，日数从 31 变 28）。
    pub fn clamp(&mut self) {
        self.count = self.count.max(1);
        self.selected = self.selected.min(self.count - 1);
    }
}

/// 各行矩形里离视口中心最近的那一行下标。
pub fn nearest_row(rows: &[egui::Rect], viewport_center: f32) -> usize {
    let mut best = 0usize;
    let mut best_distance = f32::INFINITY;
    for (index, rect) in rows.iter().enumerate() {
        let distance = (rect.center().y - viewport_center).abs();
        if distance < best_distance {
            best_distance = distance;
            best = index;
        }
    }
    best
}
/// 画一列滚轮，返回选中是否发生变化。
///
/// `label` 把下标渲染成文字（例如 `format!("{:02}", index)`）。
pub fn wheel(
    ui: &mut Ui,
    id: egui::Id,
    state: &mut WheelState,
    width: f32,
    height: f32,
    label: impl Fn(usize) -> String,
) -> bool {
    state.clamp();
    let before = state.selected;
    let pad = ((height - ROW_H) * 0.5).max(0.0);
    let init_key = id.with("wheel-init");
    let initialized = ui
        .data(|data| data.get_temp::<bool>(init_key))
        .unwrap_or(false);
    let last = ui
        .data(|data| data.get_temp::<usize>(id.with("wheel-selected")))
        .unwrap_or(state.selected);
    crate::ui::components::touch_scroll::prepare(ui, id);
    let mut area = crate::ui::components::touch_scroll::vertical(id)
        .max_width(width)
        .max_height(height)
        .auto_shrink([false, false]);
    // 首帧 / 外部改选中：把目标行滚到中间。
    if !initialized || last != state.selected {
        area = area.vertical_scroll_offset(state.selected as f32 * ROW_H);
        ui.data_mut(|data| data.insert_temp(init_key, true));
    }
    let rows: RefCell<Vec<egui::Rect>> = RefCell::new(Vec::with_capacity(state.count));
    let out = area.show(ui, |ui| {
        // 滚轮永远竖向：外层可能是 `ui.horizontal`（并排两列），不强制的话
        // 所有选项会横着排开，把弹窗撑到满屏。
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.set_width(width);
            ui.add_space(pad);
            for index in 0..state.count {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::hover());
                rows.borrow_mut().push(rect);
                let active = index == state.selected;
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    label(index),
                    egui::FontId::proportional(if active { 15.0 } else { 13.0 }),
                    if active {
                        theme::text_primary()
                    } else {
                        theme::text_faint()
                    },
                );
            }
            ui.add_space(pad);
        });
    });
    let rows = rows.into_inner();
    let dragging = ui.input(|input| input.pointer.any_down());
    if !dragging && !rows.is_empty() {
        state.selected = nearest_row(&rows, out.inner_rect.center().y);
    }
    // 中间高亮带：画在滚轮之上，提示「这一行才是选中值」。
    // 必须和视口求交：否则滚到边界时这条灰底会顶出滚轮、糊到外层浮层上。
    let band = egui::Rect::from_min_size(
        egui::pos2(
            out.inner_rect.left(),
            out.inner_rect.center().y - ROW_H * 0.5,
        ),
        Vec2::new(out.inner_rect.width().min(width), ROW_H),
    )
    .intersect(out.inner_rect);
    ui.painter()
        .rect_filled(band, CornerRadius::same(6), theme::hover_bg());
    ui.painter().text(
        band.center(),
        egui::Align2::CENTER_CENTER,
        label(state.selected),
        egui::FontId::proportional(15.0),
        theme::text_primary(),
    );
    ui.data_mut(|data| data.insert_temp(id.with("wheel-selected"), state.selected));
    state.selected != before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(index: usize) -> egui::Rect {
        egui::Rect::from_min_size(
            egui::pos2(0.0, index as f32 * ROW_H),
            Vec2::new(40.0, ROW_H),
        )
    }

    #[test]
    fn nearest_row_picks_the_row_closest_to_center() {
        let rows: Vec<egui::Rect> = (0..5).map(row).collect();
        // 第 2 行中心 = 2*28 + 14 = 70。
        assert_eq!(nearest_row(&rows, 70.0), 2);
        // 稍微偏一点仍应吸附到第 2 行，而不是跳到相邻行。
        assert_eq!(nearest_row(&rows, 75.0), 2);
        assert_eq!(nearest_row(&rows, 100.0), 3);
    }

    #[test]
    fn nearest_row_handles_empty_and_edges() {
        assert_eq!(nearest_row(&[], 0.0), 0);
        let rows: Vec<egui::Rect> = (0..3).map(row).collect();
        assert_eq!(nearest_row(&rows, -100.0), 0);
        assert_eq!(nearest_row(&rows, 10_000.0), 2);
    }

    #[test]
    fn wheel_state_clamps_when_count_shrinks() {
        let mut state = WheelState::new(30, 31);
        state.count = 28;
        state.clamp();
        assert_eq!(state.selected, 27);
        let mut empty = WheelState::new(5, 0);
        empty.clamp();
        assert_eq!((empty.selected, empty.count), (0, 1));
    }
}
