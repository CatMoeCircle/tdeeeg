//! 3D 倾斜交互：指针拖拽更新姿态、松手按 cubic-bezier 回零（跨帧状态）。

use std::cell::RefCell;

use eframe::egui::{self, Pos2, Rect, Response, Sense, Ui};

use super::state::TiltState;
use super::{
    TILT_DEAD_ZONE, TILT_MAX_X, TILT_MAX_Y, TILT_NORMALIZED_LIMIT, TILT_SENSITIVITY,
    TILT_SETTLE_SECONDS,
};

pub(super) fn tilt_factors(tilt: TiltState) -> (f32, f32) {
    (tilt.tilt_y / TILT_MAX_Y, -tilt.tilt_x / TILT_MAX_X)
}

// ── 3D 倾斜交互 ─────────────────────────────────────────────

#[derive(Clone, Copy, Default)]
struct TiltRuntime {
    dragging: bool,
    press_origin: Option<Pos2>,
    settling: bool,
    settle_from: TiltState,
    settle_start: f64,
}

thread_local! {
    static TILT_RUNTIME: RefCell<Vec<(egui::Id, TiltRuntime)>> = const { RefCell::new(Vec::new()) };
}

fn with_tilt_runtime<R>(id: egui::Id, run: impl FnOnce(&mut TiltRuntime) -> R) -> R {
    TILT_RUNTIME.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.len() > 24 {
            slot.clear();
        }
        if let Some(index) = slot.iter().position(|(key, _)| *key == id) {
            run(&mut slot[index].1)
        } else {
            let mut runtime = TiltRuntime::default();
            let result = run(&mut runtime);
            slot.push((id, runtime));
            result
        }
    })
}

/// 三次贝塞尔缓动：控制点 (x1,y1)/(x2,y2)，输入进度 t → 输出进度（二分求参数）。
pub(super) fn cubic_bezier(t: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let coord = |s: f32, p1: f32, p2: f32| {
        3.0 * (1.0 - s).powi(2) * s * p1 + 3.0 * (1.0 - s) * s * s * p2 + s * s * s
    };
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    for _ in 0..12 {
        let mid = (lo + hi) * 0.5;
        if coord(mid, x1, x2) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    coord((lo + hi) * 0.5, y1, y2)
}

/// cubic-bezier(0.2, 0.8, 0.2, 1)：卡片松手回零的缓动。
fn cubic_bezier_out(t: f32) -> f32 {
    cubic_bezier(t, 0.2, 0.8, 0.2, 1.0)
}

/// 指针拖拽更新 3D 倾斜（死区 4pt，松手弹簧式回零），返回交互 Response。
pub fn tilt_interaction(ui: &Ui, rect: Rect, tilt: &mut TiltState) -> Response {
    let id = ui
        .scope_id()
        .with(("wallet_card_tilt", rect.width() as i32));
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let now = ui.input(|input| input.time);
    let (press_origin, down, position) = ui.input(|input| {
        (
            input.pointer.press_origin(),
            input.pointer.any_down(),
            input.pointer.interact_pos(),
        )
    });
    let owned = response.is_pointer_button_down_on();

    with_tilt_runtime(id, |runtime| {
        if down {
            if let Some(origin) = press_origin {
                if runtime.press_origin.is_none() {
                    runtime.press_origin = Some(origin);
                }
            }
            if !runtime.dragging {
                if let (Some(origin), Some(position), true) =
                    (runtime.press_origin, position, owned)
                {
                    if (position - origin).length() >= TILT_DEAD_ZONE {
                        runtime.dragging = true;
                        runtime.settling = false;
                    }
                }
            }
            if runtime.dragging {
                if let (Some(origin), Some(position)) = (runtime.press_origin, position) {
                    let dx = (((position.x - origin.x) / rect.width().max(1.0)) * TILT_SENSITIVITY)
                        .clamp(-TILT_NORMALIZED_LIMIT, TILT_NORMALIZED_LIMIT);
                    let dy = (((position.y - origin.y) / rect.height().max(1.0))
                        * TILT_SENSITIVITY)
                        .clamp(-TILT_NORMALIZED_LIMIT, TILT_NORMALIZED_LIMIT);
                    *tilt = TiltState {
                        tilt_x: -dy * TILT_MAX_X,
                        tilt_y: dx * TILT_MAX_Y,
                    };
                    // 这里**不要** request_repaint：鼠标移动本身每帧都会来一个输入事件，
                    // 强制重绘只会让拖拽期间退化成「能跑多快跑多快」的忙循环
                    // （实际 debug 下 90+ fps、CPU 吃满一个核）。
                }
            }
        } else {
            if runtime.dragging {
                runtime.dragging = false;
                runtime.settling = true;
                runtime.settle_from = *tilt;
                runtime.settle_start = now;
                ui.ctx().request_repaint();
            }
            runtime.press_origin = None;
        }

        if runtime.settling && !runtime.dragging {
            let progress =
                ((now - runtime.settle_start) as f32 / TILT_SETTLE_SECONDS).clamp(0.0, 1.0);
            if progress >= 1.0 {
                *tilt = TiltState::default();
                runtime.settling = false;
            } else {
                let eased = cubic_bezier_out(progress);
                *tilt = TiltState {
                    tilt_x: runtime.settle_from.tilt_x * (1.0 - eased),
                    tilt_y: runtime.settle_from.tilt_y * (1.0 - eased),
                };
                ui.ctx().request_repaint();
            }
        }
    });

    response
}
