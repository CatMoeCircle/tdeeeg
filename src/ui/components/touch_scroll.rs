//! 触控纵向滚动的手势仲裁。
//!
//! egui 0.38 的 `ScrollArea` 只有在「之前已经收到过触摸事件」后才启用拖拽滚动，
//! 而且命中测试里更小的拖拽控件（可选中的 Label、横向 ScrollArea、文本选区的
//! 隐形拖拽层等）会先抢走这次按压。两者都会让手指落在消息正文 / 文字上时列表不动：
//! 前者是整个应用第一次触摸失效，后者是每个手势的按下帧都选中了上一帧留下的
//! 子控件拖拽 id。
//!
//! 这里给纵向 ScrollArea 一个统一的入口：拖拽源固定为 `Always`，并在原始触摸
//! 手势锁定为纵向之后，把当前手势的拖拽目标明确交给包含落点的纵向滚动区。
//! 横向滑动不接管（横向标签栏 / 横向滚动区仍归它们自己），因此不会破坏左右滑动手势。

use eframe::egui::scroll_area::DragScroll;
use eframe::egui::scroll_area::ScrollSource;
use eframe::egui::{self, Id, IdSalt, Pos2, Rect, ScrollArea, TouchId, TouchPhase, Ui};

/// 一次原始触摸手势的状态；跨帧保存在 egui 临时数据里。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Axis {
    #[default]
    Undecided,
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug)]
struct Gesture {
    /// 已经处理过的帧号，避免同一帧内多次调用重复吞事件。
    frame: u64,
    active: bool,
    id: Option<TouchId>,
    start: Pos2,
    axis: Axis,
}

impl Default for Gesture {
    fn default() -> Self {
        Self {
            frame: u64::MAX,
            active: false,
            id: None,
            start: Pos2::ZERO,
            axis: Axis::Undecided,
        }
    }
}

fn gesture_id() -> Id {
    Id::unique("tdeeeg-touch-scroll-gesture")
}

/// 手指移动多少逻辑点后才锁定方向。小于这个距离时保留给点击 / 长按。
const AXIS_LOCK_DISTANCE: f32 = 8.0;

/// 把本帧的原始 Touch 事件并入手势状态（每帧只处理一次）。
fn advance_frame(ctx: &egui::Context) {
    let frame = ctx.cumulative_frame_nr();
    let mut gesture = match ctx.data(|data| data.get_temp::<Gesture>(gesture_id())) {
        Some(gesture) if gesture.frame == frame => return,
        Some(gesture) => gesture,
        None => Gesture::default(),
    };
    gesture.frame = frame;
    // 只借读本帧事件：处理结果写回临时数据，不 clone 事件列表。
    ctx.input(|input| {
        for event in &input.events {
            let egui::Event::Touch { id, phase, pos, .. } = event else {
                continue;
            };
            match *phase {
                TouchPhase::Start => {
                    // 只跟踪第一根手指；第二根手指（缩放等）不参与滚动手势。
                    if !gesture.active {
                        gesture.active = true;
                        gesture.id = Some(*id);
                        gesture.start = *pos;
                        gesture.axis = Axis::Undecided;
                    }
                }
                TouchPhase::Move => {
                    if gesture.active && gesture.id == Some(*id) && gesture.axis == Axis::Undecided
                    {
                        let delta = *pos - gesture.start;
                        if delta.length() >= AXIS_LOCK_DISTANCE && delta.is_finite() {
                            gesture.axis = if delta.y.abs() >= delta.x.abs() {
                                Axis::Vertical
                            } else {
                                Axis::Horizontal
                            };
                        }
                    }
                }
                TouchPhase::End | TouchPhase::Cancel => {
                    if gesture.id == Some(*id) {
                        gesture.active = false;
                        gesture.id = None;
                        gesture.axis = Axis::Undecided;
                    }
                }
            }
        }
    });
    ctx.data_mut(|data| data.insert_temp(gesture_id(), gesture));
}

/// 当前帧已锁定为纵向的触摸手势：若起点落在 `rect` 内返回起点位置。
fn vertical_gesture_start_in(ctx: &egui::Context, rect: Rect) -> Option<Pos2> {
    advance_frame(ctx);
    ctx.data(|data| {
        data.get_temp::<Gesture>(gesture_id())
            .filter(|gesture| gesture.active && gesture.axis == Axis::Vertical)
            .filter(|gesture| rect.contains(gesture.start))
            .map(|gesture| gesture.start)
    })
}

/// 创建一个启用触控拖拽的纵向滚动区（仍用传入的 `id_salt` 标识）。
pub fn vertical(id_salt: impl egui::AsIdSalt) -> ScrollArea {
    ScrollArea::vertical()
        .id_salt(id_salt)
        .scroll_source(ScrollSource {
            drag: DragScroll::Always,
            ..Default::default()
        })
}

/// 纵向触摸手势锁定后，在 `area.show(...)` 之前把拖拽权交给这个滚动区。
///
/// `id_salt` 必须与传给 [`vertical`] 的完全一致。调用点放在 `show` 前一刻。
pub fn prepare(ui: &Ui, id_salt: impl egui::AsIdSalt) {
    prepare_excluding(ui, id_salt, |_| false);
}

/// 同 [`prepare`]，但 `blocked(start)` 为真时不接管这次手势
/// （例如消息文本选区激活后，拖动选区 / 手柄不能同时滚动列表）。
pub fn prepare_excluding(
    ui: &Ui,
    id_salt: impl egui::AsIdSalt,
    blocked: impl FnOnce(Pos2) -> bool,
) {
    let ctx = ui.ctx();
    let rect = ui.available_rect_before_wrap();
    let Some(start) = vertical_gesture_start_in(ctx, rect) else {
        return;
    };
    if blocked(start) {
        return;
    }
    claim_drag(ui, id_salt);
}

/// 调用方已经判定为纵向的手势：直接把拖拽权交给这个滚动区，
/// 不再依赖 [`advance_frame`] 自己的方向预判（两者可能在慢滑时给出不同结论）。
pub fn claim_vertical_drag(ui: &Ui, id_salt: impl egui::AsIdSalt) {
    claim_drag(ui, id_salt);
}

fn claim_drag(ui: &Ui, id_salt: impl egui::AsIdSalt) {
    let ctx = ui.ctx();
    let rect = ui.available_rect_before_wrap();
    // 上层浮层（Area / 模态）盖住落点时，不应滚动背后的页面。
    if ctx
        .layer_id_at(
            ctx.input(|input| input.pointer.interact_pos())
                .unwrap_or(rect.center()),
        )
        .is_some_and(|layer| layer != ui.layer_id())
    {
        return;
    }
    let scroll_id = ui.make_persistent_id(IdSalt::new(id_salt));
    ctx.set_dragged_id(scroll_id.with("area"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gesture_in_frame(ctx: &egui::Context, raw: &mut egui::RawInput, rect: Rect) -> bool {
        let mut seen = false;
        let mut out = ctx.run_ui(raw.clone(), |_| {
            seen = vertical_gesture_start_in(ctx, rect).is_some();
        });
        out.textures_delta.clear();
        seen
    }

    #[test]
    fn only_a_committed_vertical_touch_takes_over_dragging() {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(390.0, 700.0))),
            ..Default::default()
        };
        let touch = |phase, y: f32| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(0),
            phase,
            pos: Pos2::new(180.0, y),
            force: None,
        };
        let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(390.0, 700.0));
        let top = Rect::from_min_max(Pos2::ZERO, Pos2::new(390.0, 600.0));
        let middle = Rect::from_min_max(Pos2::new(0.0, 100.0), Pos2::new(390.0, 200.0));
        raw.events = vec![touch(TouchPhase::Start, 500.0)];
        assert!(!gesture_in_frame(&ctx, &mut raw, full));
        raw.events = vec![touch(TouchPhase::Move, 497.0)];
        assert!(!gesture_in_frame(&ctx, &mut raw, full), "小于阈值不锁定");
        raw.events = vec![touch(TouchPhase::Move, 470.0)];
        assert!(
            gesture_in_frame(&ctx, &mut raw, top),
            "纵向超过阈值后接管落点所在区域"
        );
        assert!(
            !gesture_in_frame(&ctx, &mut raw, middle),
            "落点不在区域内不接管"
        );
        raw.events = vec![touch(TouchPhase::End, 470.0)];
        assert!(!gesture_in_frame(&ctx, &mut raw, full), "抬手后交出拖拽权");
    }

    #[test]
    fn horizontal_touch_never_steals_vertical_scrolling() {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(390.0, 700.0))),
            ..Default::default()
        };
        let touch = |phase, x: f32| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(0),
            phase,
            pos: Pos2::new(x, 300.0),
            force: None,
        };
        let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(390.0, 700.0));
        raw.events = vec![touch(TouchPhase::Start, 250.0)];
        assert!(!gesture_in_frame(&ctx, &mut raw, full));
        raw.events = vec![touch(TouchPhase::Move, 180.0)];
        assert!(!gesture_in_frame(&ctx, &mut raw, full));
    }

    /// 集成回归：没有「先点一下」的首次触摸、且按下点在一个抢拖拽的子控件上，
    /// 纵向滑动仍必须滚动外层 ScrollArea（问题 1 的两个根因同时覆盖）。
    #[test]
    fn first_vertical_drag_scrolls_even_over_a_draggable_child() {
        use std::cell::Cell;
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(390.0, 500.0))),
            ..Default::default()
        };
        let offset = Cell::new(0.0f32);
        let mut frame = |events: Vec<egui::Event>, t: f64| {
            raw.time = Some(t);
            raw.events = events;
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                prepare(ui, "touch-scroll-test");
                let shown = vertical("touch-scroll-test")
                    .max_height(300.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_width(380.0);
                        for i in 0..30 {
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(380.0, 30.0),
                                egui::Sense::click_and_drag(),
                            );
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                format!("row {i}"),
                                egui::FontId::default(),
                                egui::Color32::BLACK,
                            );
                        }
                    });
                offset.set(shown.state.clamped_offset().y);
            });
            out.textures_delta.clear();
        };
        let touch = |phase, pos| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(0),
            phase,
            pos,
            force: None,
        };
        let start = Pos2::new(180.0, 260.0);
        let events_start = vec![
            touch(TouchPhase::Start, start),
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        // 先渲染几帧稳住 ScrollArea 的尺寸缓存；期间没有任何触摸事件。
        for i in 0..3 {
            frame(vec![], -0.05 + i as f64 * 0.01);
        }
        frame(events_start, 0.0);
        for i in 1..=10 {
            let pos = Pos2::new(start.x, start.y - i as f32 * 12.0);
            frame(
                vec![touch(TouchPhase::Move, pos), egui::Event::PointerMoved(pos)],
                i as f64 * 0.02,
            );
        }
        assert!(
            offset.get() > 50.0,
            "首次纵向触摸拖拽被点中的子控件吞掉了，滚动偏移 = {}",
            offset.get()
        );
        let pos = Pos2::new(start.x, start.y - 120.0);
        frame(
            vec![
                touch(TouchPhase::End, pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerGone,
            ],
            0.3,
        );
    }

    #[test]
    fn blocked_touch_does_not_scroll_the_list() {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(390.0, 500.0))),
            ..Default::default()
        };
        let offset = std::cell::Cell::new(0.0f32);
        let mut frame = |events: Vec<egui::Event>, t: f64| {
            raw.time = Some(t);
            raw.events = events;
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                // 文本选区正在拖动：这次纵向手势不能被滚动区接管。
                prepare_excluding(ui, "blocked-scroll-test", |_| true);
                let shown = vertical("blocked-scroll-test")
                    .max_height(300.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_width(380.0);
                        for i in 0..30 {
                            ui.allocate_exact_size(
                                egui::vec2(380.0, 30.0),
                                egui::Sense::click_and_drag(),
                            );
                            ui.painter().text(
                                egui::pos2(190.0, 15.0 + i as f32 * 30.0),
                                egui::Align2::CENTER_CENTER,
                                format!("row {i}"),
                                egui::FontId::default(),
                                egui::Color32::BLACK,
                            );
                        }
                    });
                offset.set(shown.state.clamped_offset().y);
            });
            out.textures_delta.clear();
        };
        let touch = |phase, pos| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(0),
            phase,
            pos,
            force: None,
        };
        let start = Pos2::new(180.0, 260.0);
        for i in 0..3 {
            frame(vec![], -0.05 + i as f64 * 0.01);
        }
        frame(
            vec![
                touch(TouchPhase::Start, start),
                egui::Event::PointerMoved(start),
                egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            0.0,
        );
        for i in 1..=10 {
            let pos = Pos2::new(start.x, start.y - i as f32 * 12.0);
            frame(
                vec![touch(TouchPhase::Move, pos), egui::Event::PointerMoved(pos)],
                i as f64 * 0.02,
            );
        }
        assert!(
            offset.get() < 0.5,
            "选区拖动期间列表不能跟着滚：offset = {}",
            offset.get()
        );
    }
}
