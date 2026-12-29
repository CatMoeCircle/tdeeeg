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

/// 当前触摸手势的起点（不管方向是否已经锁定）。
fn active_gesture_start(ctx: &egui::Context) -> Option<Pos2> {
    advance_frame(ctx);
    ctx.data(|data| {
        data.get_temp::<Gesture>(gesture_id())
            .filter(|gesture| gesture.active)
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
    // 登记滚动区自己的原始触控热区：后面判「起手是否被屏障盖住」时要区分
    // 盖在滚动区上的浮层屏障、与滚动区内部的祖先屏障（如搜索结果卡）。
    let zone = ui
        .make_persistent_id(egui::IdSalt::new(&id_salt))
        .with("drag_zone");
    crate::ui::components::touch::note_hit_target(ctx, zone, rect, ui.layer_id());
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
    let scroll_id = ui.make_persistent_id(IdSalt::new(&id_salt));
    let zone = scroll_id.with("drag_zone");
    crate::ui::components::touch::note_hit_target(ctx, zone, rect, ui.layer_id());
    // 起手点必须真的落在这个滚动表面上：
    // - 起手在页头 / 置顶卡 / 底栏等同层整区屏障内时不接管（否则原始 Touch 仲裁会
    //   绕过 egui 的拖拽命中，手指在顶栏上竖滑仍滚走背后的消息）；
    // - 上层 Area / 模态盖住起点时同样不接管。用按下的起点而不是当前指针，
    //   否则滑动过程中指针划过别的浮层就会把正在进行的滚动打断。
    let point = active_gesture_start(ctx)
        .or_else(|| ctx.input(|input| input.pointer.interact_pos()))
        .unwrap_or(rect.center());
    if crate::ui::components::touch::pointer_blocked_for_layer(
        ctx,
        point,
        ui.layer_id(),
        Some(zone),
    ) {
        return;
    }
    if ctx
        .layer_id_at(point)
        .is_some_and(|layer| layer != ui.layer_id())
    {
        return;
    }
    ctx.set_dragged_id(scroll_id.with("area"));
}
