//! 在 GPU 上保存切换前后的画面，播放时只合成两张纹理。

use std::cell::RefCell;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Context, Pos2, Rect};
use egui_glow::CallbackFn;
use glow::HasContext;

use super::frost::{self, SavedState, Slot};
use crate::theme;

const DURATION: Duration = Duration::from_millis(340);
const CAPTURE_TIMEOUT: Duration = Duration::from_millis(500);
const BACKGROUND_WAIT: Duration = Duration::from_millis(1200);
const WAITING: u8 = 0;
const READY: u8 = 1;
const FAILED: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Old,
    New,
    Playing,
}

#[derive(Clone)]
struct State {
    target_dark: bool,
    origin: Pos2,
    rect: Rect,
    ppp: f32,
    stage: Stage,
    started: Instant,
    scheduled: bool,
    // 绘制回调在帧结束后执行，跨帧共享抓取结果。
    status: Arc<AtomicU8>,
}

fn state_id() -> egui::Id {
    egui::Id::unique("tdeeeg_theme_reveal_state_v2")
}

pub(crate) fn begin(ctx: &Context, origin: Pos2) -> bool {
    let rect = ctx.viewport_rect();
    if rect.width() < 2.0 || rect.height() < 2.0 {
        return false;
    }
    let state = State {
        target_dark: !theme::is_dark(),
        origin: Pos2::new(
            origin.x.clamp(rect.left(), rect.right()),
            origin.y.clamp(rect.top(), rect.bottom()),
        ),
        rect,
        ppp: ctx.pixels_per_point(),
        stage: Stage::Old,
        started: Instant::now(),
        scheduled: false,
        status: Arc::new(AtomicU8::new(WAITING)),
    };
    ctx.data_mut(|data| data.insert_temp(state_id(), Some(state)));
    ctx.request_repaint();
    true
}

pub(crate) fn cancel(ctx: &Context) -> Option<bool> {
    let state = ctx.data_mut(|data| data.remove_temp::<Option<State>>(state_id()).flatten());
    if state.is_some() {
        ctx.request_repaint();
    }
    state.map(|state| state.target_dark)
}

/// 在绘制前推进状态。只有旧画面抓取结束后才切换主题。
pub(crate) fn poll(ctx: &Context) -> Option<bool> {
    let rect = ctx.viewport_rect();
    let ppp = ctx.pixels_per_point();
    let (target, repaint) = ctx.data_mut(|data| {
        let slot = data.get_temp_mut_or_insert_with(state_id(), || None::<State>);
        let Some(state) = slot.as_mut() else {
            return (None, false);
        };
        let resized = rect != state.rect || (ppp - state.ppp).abs() > 0.01;
        let status = state.status.load(Ordering::Acquire);
        if resized
            || status == FAILED
            || (state.stage == Stage::Old && state.started.elapsed() >= CAPTURE_TIMEOUT)
            || (state.stage == Stage::New
                && state.started.elapsed() >= BACKGROUND_WAIT + CAPTURE_TIMEOUT)
        {
            let target = (state.stage == Stage::Old).then_some(state.target_dark);
            *slot = None;
            return (target, false);
        }
        match state.stage {
            Stage::Old if status == READY => {
                state.stage = Stage::New;
                state.started = Instant::now();
                state.scheduled = false;
                state.status = Arc::new(AtomicU8::new(WAITING));
                (Some(state.target_dark), true)
            }
            Stage::New if status == READY => {
                state.stage = Stage::Playing;
                state.started = Instant::now();
                (None, true)
            }
            Stage::Playing if state.started.elapsed() >= DURATION => {
                *slot = None;
                (None, false)
            }
            _ => (None, true),
        }
    });
    if repaint {
        ctx.request_repaint();
    }
    target
}

/// 播放期间跳过页面布局、贴纸和毛玻璃绘制。
pub(crate) fn is_playing(ctx: &Context) -> bool {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_insert_with(state_id(), || None::<State>)
            .as_ref()
            .is_some_and(|state| state.stage == Stage::Playing)
    })
}

enum Draw {
    Capture(Stage, Arc<AtomicU8>),
    Hold,
    Play {
        center: [f32; 2],
        radius: f32,
        dark: bool,
    },
}

/// 在页面和浮层之后提交抓取或合成回调。
pub(crate) fn paint(ctx: &Context) {
    let background_pending = crate::ui::components::chat_background::background_pending(ctx);
    let command = ctx.data_mut(|data| {
        let state = data
            .get_temp_mut_or_insert_with(state_id(), || None::<State>)
            .as_mut()?;
        if state.stage == Stage::Playing {
            let scale = state.ppp;
            let center = [
                (state.origin.x - state.rect.left()) * scale,
                (state.rect.bottom() - state.origin.y) * scale,
            ];
            let max_r = farthest_corner(state.rect, state.origin) * scale + 2.0;
            let progress = state.started.elapsed().as_secs_f32() / DURATION.as_secs_f32();
            return Some(Draw::Play {
                center,
                radius: reveal_radius(max_r, ease_reveal(progress), state.target_dark),
                dark: state.target_dark,
            });
        }
        if state.scheduled {
            return None;
        }
        if state.stage == Stage::New
            && background_pending
            && state.started.elapsed() < BACKGROUND_WAIT
        {
            return Some(Draw::Hold);
        }
        state.scheduled = true;
        // 回调要在本帧 GPU 绘制时写回抓取结果。
        Some(Draw::Capture(state.stage, Arc::clone(&state.status)))
    });
    let Some(command) = command else { return };
    let callback = CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        match &command {
            Draw::Capture(stage, status) => {
                let result = GPU.with(|cell| {
                    let Ok(mut gpu) = cell.try_borrow_mut() else {
                        return Err("GPU busy".to_owned());
                    };
                    if gpu.is_none() {
                        *gpu = Some(Gpu::new(gl)?);
                    }
                    let Some(gpu) = gpu.as_mut() else {
                        return Err("GPU unavailable".to_owned());
                    };
                    gpu.capture(gl, info.screen_size_px, *stage)?;
                    if *stage == Stage::New {
                        // 预热帧先抓新画面，再显示旧画面，避免整窗提前闪到新主题。
                        gpu.draw(gl, info.screen_size_px, None);
                    }
                    Ok(())
                });
                if let Err(error) = result {
                    eprintln!("[theme-reveal] 抓帧失败：{error}");
                    status.store(FAILED, Ordering::Release);
                } else {
                    status.store(READY, Ordering::Release);
                }
            }
            Draw::Hold => GPU.with(|cell| {
                if let Ok(gpu) = cell.try_borrow() {
                    if let Some(gpu) = gpu.as_ref() {
                        gpu.draw(gl, info.screen_size_px, None);
                    }
                }
            }),
            Draw::Play {
                center,
                radius,
                dark,
            } => GPU.with(|cell| {
                if let Ok(gpu) = cell.try_borrow() {
                    if let Some(gpu) = gpu.as_ref() {
                        gpu.draw(gl, info.screen_size_px, Some((*center, *radius, *dark)));
                    }
                }
            }),
        }
    });
    ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::unique("tdeeeg_theme_reveal_layer"),
    ))
    .add(egui::Shape::Callback(egui::PaintCallback {
        rect: ctx.viewport_rect(),
        callback: Arc::new(callback),
    }));
}

thread_local! {
    static GPU: RefCell<Option<Gpu>> = const { RefCell::new(None) };
}

struct Gpu {
    program: glow::Program,
    vao: glow::VertexArray,
    old: Option<(Slot, [u32; 2])>,
    new: Option<(Slot, [u32; 2])>,
}

// 直接混合预乘 RGBA，并覆盖 framebuffer，保留窗口透明区域的 alpha。
const FRAGMENT: &str = r#"
in vec2 v_uv;
out vec4 frag;
uniform sampler2D u_old;
uniform sampler2D u_new;
uniform vec2 u_center;
uniform float u_radius;
uniform int u_dark;
void main() {
    float d = distance(gl_FragCoord.xy, u_center);
    float outside = smoothstep(u_radius - 0.5, u_radius + 0.5, d);
    float old_weight = u_dark == 1 ? outside : 1.0 - outside;
    frag = mix(texture(u_new, v_uv), texture(u_old, v_uv), old_weight);
}
"#;

impl Gpu {
    fn new(gl: &glow::Context) -> Result<Self, String> {
        let program = frost::compile_program(gl, FRAGMENT)?;
        let vao = match unsafe { gl.create_vertex_array() } {
            Ok(vao) => vao,
            Err(error) => {
                unsafe { gl.delete_program(program) };
                return Err(format!("VAO: {error}"));
            }
        };
        Ok(Self {
            program,
            vao,
            old: None,
            new: None,
        })
    }

    fn capture(&mut self, gl: &glow::Context, size: [u32; 2], stage: Stage) -> Result<(), String> {
        if size[0] < 2 || size[1] < 2 {
            return Err("视口不可用".to_owned());
        }
        let saved = SavedState::capture(gl);
        let slot = if stage == Stage::Old {
            &mut self.old
        } else {
            &mut self.new
        };
        let result = (|| {
            if slot.as_ref().is_none_or(|(_, previous)| *previous != size) {
                if let Some((previous, _)) = slot.take() {
                    frost::destroy_slot(gl, previous);
                }
                *slot = Some((frost::create_slot(gl, size, false)?, size));
            }
            if let Some((slot, _)) = slot.as_ref() {
                unsafe {
                    gl.disable(glow::SCISSOR_TEST);
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, saved.draw_fb);
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(slot.fbo));
                    gl.blit_framebuffer(
                        0,
                        0,
                        size[0] as i32,
                        size[1] as i32,
                        0,
                        0,
                        size[0] as i32,
                        size[1] as i32,
                        glow::COLOR_BUFFER_BIT,
                        glow::NEAREST,
                    );
                }
            }
            Ok(())
        })();
        saved.restore(gl);
        result
    }

    fn draw(&self, gl: &glow::Context, size: [u32; 2], reveal: Option<([f32; 2], f32, bool)>) {
        let Some((old, old_size)) = &self.old else {
            return;
        };
        let (new, new_size) = if reveal.is_some() {
            let Some(snapshot) = &self.new else { return };
            (&snapshot.0, &snapshot.1)
        } else {
            (old, old_size)
        };
        if *old_size != size || *new_size != size {
            return;
        }
        let (center, radius, dark) = reveal.unwrap_or(([0.0, 0.0], 0.0, false));
        let saved = SavedState::capture(gl);
        unsafe {
            gl.active_texture(glow::TEXTURE1);
            let previous_unit1 = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
            gl.bind_texture(glow::TEXTURE_2D, Some(new.tex));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(old.tex));
            gl.disable(glow::BLEND);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::SCISSOR_TEST);
            gl.viewport(0, 0, size[0] as i32, size[1] as i32);
            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.vao));
            gl.uniform_1_i32(gl.get_uniform_location(self.program, "u_old").as_ref(), 0);
            gl.uniform_1_i32(gl.get_uniform_location(self.program, "u_new").as_ref(), 1);
            gl.uniform_2_f32(
                gl.get_uniform_location(self.program, "u_center").as_ref(),
                center[0],
                center[1],
            );
            gl.uniform_1_f32(
                gl.get_uniform_location(self.program, "u_radius").as_ref(),
                radius,
            );
            gl.uniform_1_i32(
                gl.get_uniform_location(self.program, "u_dark").as_ref(),
                i32::from(dark),
            );
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, previous_unit1);
        }
        saved.restore(gl);
    }
}

pub(crate) fn destroy(gl: &glow::Context) {
    GPU.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            if let Some(gpu) = slot.take() {
                for (texture, _) in [gpu.old, gpu.new].into_iter().flatten() {
                    frost::destroy_slot(gl, texture);
                }
                unsafe {
                    gl.delete_program(gpu.program);
                    gl.delete_vertex_array(gpu.vao);
                }
            }
        }
    });
}

fn reveal_radius(max_r: f32, eased: f32, target_dark: bool) -> f32 {
    if target_dark {
        max_r * eased
    } else {
        max_r * (1.0 - eased)
    }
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
    .fold(0.0, f32::max)
}

fn ease_reveal(progress: f32) -> f32 {
    let x = progress.clamp(0.0, 1.0);
    if x <= 0.0 || x >= 1.0 {
        return x;
    }
    let (mut low, mut high) = (0.0, 1.0);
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
        let state = State {
            target_dark: true,
            origin: Pos2::ZERO,
            rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 100.0)),
            ppp: 1.0,
            stage: Stage::Old,
            started: Instant::now(),
            scheduled: false,
            status: Arc::new(AtomicU8::new(WAITING)),
        };
        ctx.data_mut(|data| data.insert_temp(state_id(), Some(state)));
        assert_eq!(cancel(&ctx), Some(true));
        assert_eq!(cancel(&ctx), None);
    }
}
