//! 明暗主题切换的圆形揭示过渡。
//!
//! 点击入口只登记目标方向、圆心并请求抓取当前帧；下一帧拿到旧主题快照后，
//! 才应用新主题，再把旧快照按圆形区域盖回去：
//! - 切深色：旧画面在圆外，圆从按钮中心向外扩散；
//! - 切浅色：旧画面在圆内，圆从四周向按钮中心收缩。
//!
//! 快照通过 `Context::request_screenshot` 获取，由 eframe 在当前帧绘制完成后
//! 回传。过渡状态只存在 egui 临时数据里，不进入设置，也不依赖 App 字段。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, epaint::Vertex, Color32, Context, Mesh, Painter, Pos2, Rect, TextureHandle,
    TextureOptions,
};

use crate::theme;

/// 与 web 端 `setModeWithReveal` 对齐的时长。
const DURATION: Duration = Duration::from_millis(340);
/// 圆形边缘的羽化宽度（逻辑点）。
const FEATHER: f32 = 1.0;
/// 圆周分段数：大窗口下边缘仍保持平滑，成本只随一帧几何增长。
const SEGMENTS: usize = 160;
/// 抓帧异常时的兜底时间：超时后直接完成主题切换，不让界面卡在旧主题。
const CAPTURE_TIMEOUT: Duration = Duration::from_millis(500);
const UV_FULL: Rect = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0));

#[derive(Clone)]
struct PendingCapture {
    slot: Arc<Mutex<Option<Arc<egui::ColorImage>>>>,
}

#[derive(Clone)]
enum State {
    Pending {
        target_dark: bool,
        origin: Pos2,
        rect: Rect,
        pixels_per_point: f32,
        started: Instant,
        capture: PendingCapture,
    },
    Animating {
        target_dark: bool,
        origin: Pos2,
        rect: Rect,
        pixels_per_point: f32,
        started: Instant,
        texture: TextureHandle,
    },
}

impl State {
    fn target_dark(&self) -> bool {
        match self {
            Self::Pending { target_dark, .. } | Self::Animating { target_dark, .. } => *target_dark,
        }
    }
}

fn state_id() -> egui::Id {
    egui::Id::unique("tdeeeg_theme_reveal_state_v1")
}

/// 开始一次揭示过渡。返回 `false` 表示当前视口不可用，调用方应直接切换。
pub(crate) fn begin(ctx: &Context, origin: Pos2) -> bool {
    let rect = ctx.viewport_rect();
    if rect.width() < 2.0 || rect.height() < 2.0 {
        return false;
    }
    let capture = PendingCapture {
        slot: Arc::new(Mutex::new(None)),
    };
    let slot = Arc::clone(&capture.slot);
    let repaint_ctx = ctx.clone();
    ctx.request_screenshot(move |image| {
        if let Ok(mut guard) = slot.lock() {
            *guard = Some(image);
        }
        repaint_ctx.request_repaint();
    });
    let state = State::Pending {
        target_dark: !theme::is_dark(),
        origin: clamp_origin(rect, origin),
        rect,
        pixels_per_point: ctx.pixels_per_point(),
        started: Instant::now(),
        capture,
    };
    ctx.data_mut(|data| data.insert_temp(state_id(), state));
    ctx.request_repaint();
    true
}

/// 取消进行中的过渡并返回原目标主题；迟到的截图回调会写入孤立槽位并被忽略。
pub(crate) fn cancel(ctx: &Context) -> Option<bool> {
    let state = ctx.data_mut(|data| {
        let state = data.get_temp::<State>(state_id());
        data.remove::<State>(state_id());
        state
    });
    let target_dark = state.as_ref().map(State::target_dark);
    if state.is_some() {
        ctx.request_repaint();
    }
    target_dark
}

/// 推进抓帧状态。返回 `Some(target_dark)` 时调用方应立即应用目标主题；
/// 若快照已就绪，本函数同时把状态切到动画阶段。
pub(crate) fn poll(ctx: &Context) -> Option<bool> {
    let state = ctx.data(|data| data.get_temp::<State>(state_id()))?;
    match state {
        State::Pending {
            target_dark,
            origin,
            rect,
            pixels_per_point,
            started,
            capture,
        } => {
            let image = capture.slot.lock().ok().and_then(|guard| guard.clone());
            let ppp_changed = (ctx.pixels_per_point() - pixels_per_point).abs() > 0.01;
            if ppp_changed || started.elapsed() >= CAPTURE_TIMEOUT {
                let _ = cancel(ctx);
                return Some(target_dark);
            }
            if let Some(image) = image.filter(|image| image.width() > 0 && image.height() > 0) {
                let texture =
                    ctx.load_texture("tdeeeg_theme_reveal_old", image, TextureOptions::LINEAR);
                let state = State::Animating {
                    target_dark,
                    origin,
                    rect,
                    pixels_per_point: ctx.pixels_per_point(),
                    started: Instant::now(),
                    texture,
                };
                ctx.data_mut(|data| data.insert_temp(state_id(), state));
                ctx.request_repaint();
                return Some(target_dark);
            }
            ctx.request_repaint_after(Duration::from_millis(50));
            None
        }
        State::Animating { .. } => None,
    }
}

/// 在整帧绘制完成后提交旧主题快照的圆形蒙版。
pub(crate) fn paint(ctx: &Context) {
    let Some(state) = ctx.data(|data| data.get_temp::<State>(state_id())) else {
        return;
    };
    let State::Animating {
        target_dark,
        origin,
        rect,
        pixels_per_point,
        started,
        texture,
    } = state
    else {
        ctx.request_repaint_after(Duration::from_millis(50));
        return;
    };
    if ctx.viewport_rect() != rect || (ctx.pixels_per_point() - pixels_per_point).abs() > 0.01 {
        let _ = cancel(ctx);
        return;
    }
    let progress = (started.elapsed().as_secs_f32() / DURATION.as_secs_f32()).clamp(0.0, 1.0);
    if progress >= 1.0 {
        let _ = cancel(ctx);
        return;
    }
    let eased = ease_reveal(progress);
    let max_r = farthest_corner(rect, origin) + 2.0;
    let radius = reveal_radius(max_r, eased, target_dark);
    let layer = egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::unique("tdeeeg_theme_reveal_layer"),
    );
    let painter = ctx.layer_painter(layer).with_clip_rect(rect);
    if target_dark {
        paint_outside(&painter, rect, &texture, origin, radius, max_r);
    } else {
        paint_inside(&painter, rect, &texture, origin, radius, max_r);
    }
    ctx.request_repaint();
}

fn reveal_radius(max_r: f32, eased: f32, target_dark: bool) -> f32 {
    if target_dark {
        max_r * eased
    } else {
        max_r * (1.0 - eased)
    }
}

fn clamp_origin(rect: Rect, origin: Pos2) -> Pos2 {
    Pos2::new(
        origin.x.clamp(rect.left(), rect.right()),
        origin.y.clamp(rect.top(), rect.bottom()),
    )
}

fn farthest_corner(rect: Rect, origin: Pos2) -> f32 {
    [
        rect.left_top(),
        rect.right_top(),
        rect.left_bottom(),
        rect.right_bottom(),
    ]
    .into_iter()
    .map(|corner| corner.distance(origin))
    .fold(0.0_f32, f32::max)
}

/// `cubic-bezier(0.22, 0.61, 0.36, 1)`，与 web 端 View Transitions 一致。
fn ease_reveal(progress: f32) -> f32 {
    let x = progress.clamp(0.0, 1.0);
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let mut low = 0.0;
    let mut high = 1.0;
    for _ in 0..20 {
        let mid = (low + high) * 0.5;
        if cubic_bezier(mid, 0.22, 0.36) < x {
            low = mid;
        } else {
            high = mid;
        }
    }
    cubic_bezier((low + high) * 0.5, 0.61, 1.0)
}

fn cubic_bezier(t: f32, p1: f32, p2: f32) -> f32 {
    let u = 1.0 - t;
    3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t
}

fn paint_full(painter: &Painter, rect: Rect, texture: &TextureHandle) {
    painter.image(texture.id(), rect, UV_FULL, Color32::WHITE);
}

fn paint_inside(
    painter: &Painter,
    rect: Rect,
    texture: &TextureHandle,
    center: Pos2,
    radius: f32,
    max_r: f32,
) {
    if radius <= 0.1 {
        return;
    }
    if radius >= max_r - 0.5 {
        paint_full(painter, rect, texture);
        return;
    }
    let mut mesh = Mesh::with_texture(texture.id());
    let center_index = mesh.vertices.len() as u32;
    mesh.vertices
        .push(textured_vertex(center, rect, Color32::WHITE));
    let inner_r = (radius - FEATHER).max(0.0);
    let outer_index = add_ring(
        &mut mesh,
        center,
        rect,
        radius,
        Color32::from_white_alpha(0),
    );
    if inner_r > 0.01 {
        let inner_index = add_ring(&mut mesh, center, rect, inner_r, Color32::WHITE);
        for i in 0..SEGMENTS as u32 {
            mesh.add_triangle(center_index, inner_index + i, inner_index + i + 1);
        }
        add_ring_quads(&mut mesh, inner_index, outer_index);
    } else {
        for i in 0..SEGMENTS as u32 {
            mesh.add_triangle(center_index, outer_index + i, outer_index + i + 1);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn paint_outside(
    painter: &Painter,
    rect: Rect,
    texture: &TextureHandle,
    center: Pos2,
    radius: f32,
    max_r: f32,
) {
    if radius <= 0.1 {
        paint_full(painter, rect, texture);
        return;
    }
    if radius >= max_r - 0.5 {
        return;
    }
    let inner_r = (radius - FEATHER * 0.5).max(0.0);
    let opaque_r = (radius + FEATHER * 0.5).min(max_r);
    let mut mesh = Mesh::with_texture(texture.id());
    let inner_index = add_ring(
        &mut mesh,
        center,
        rect,
        inner_r,
        Color32::from_white_alpha(0),
    );
    let opaque_index = add_ring(&mut mesh, center, rect, opaque_r, Color32::WHITE);
    if opaque_r - inner_r > 0.01 {
        add_ring_quads(&mut mesh, inner_index, opaque_index);
    }
    if max_r - opaque_r > 0.01 {
        let outer_index = add_ring(&mut mesh, center, rect, max_r, Color32::WHITE);
        add_ring_quads(&mut mesh, opaque_index, outer_index);
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn add_ring(mesh: &mut Mesh, center: Pos2, rect: Rect, radius: f32, color: Color32) -> u32 {
    let start = mesh.vertices.len() as u32;
    for index in 0..=SEGMENTS {
        let angle = index as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        let pos = center + egui::vec2(angle.cos(), angle.sin()) * radius;
        mesh.vertices.push(textured_vertex(pos, rect, color));
    }
    start
}

fn add_ring_quads(mesh: &mut Mesh, inner: u32, outer: u32) {
    for index in 0..SEGMENTS as u32 {
        let a = inner + index;
        let b = a + 1;
        let c = outer + index;
        let d = c + 1;
        mesh.add_triangle(a, c, b);
        mesh.add_triangle(b, c, d);
    }
}

fn textured_vertex(pos: Pos2, rect: Rect, color: Color32) -> Vertex {
    Vertex {
        pos,
        uv: Pos2::new(
            (pos.x - rect.left()) / rect.width(),
            (pos.y - rect.top()) / rect.height(),
        ),
        color,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_radius_reverses_for_light_target() {
        assert_eq!(reveal_radius(100.0, 0.0, true), 0.0);
        assert_eq!(reveal_radius(100.0, 1.0, true), 100.0);
        assert_eq!(reveal_radius(100.0, 0.0, false), 100.0);
        assert_eq!(reveal_radius(100.0, 1.0, false), 0.0);
    }

    #[test]
    fn reveal_easing_is_bounded_and_monotonic() {
        let mut previous = 0.0;
        for step in 0..=20 {
            let value = ease_reveal(step as f32 / 20.0);
            assert!((0.0..=1.0).contains(&value));
            assert!(value + 0.0001 >= previous);
            previous = value;
        }
    }

    #[test]
    fn cancel_returns_pending_target_for_repeat_click() {
        let ctx = Context::default();
        let state = State::Pending {
            target_dark: true,
            origin: Pos2::ZERO,
            rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 100.0)),
            pixels_per_point: 1.0,
            started: Instant::now(),
            capture: PendingCapture {
                slot: Arc::new(Mutex::new(None)),
            },
        };
        ctx.data_mut(|data| data.insert_temp(state_id(), state));
        assert_eq!(cancel(&ctx), Some(true));
        assert_eq!(cancel(&ctx), None);
    }
}
