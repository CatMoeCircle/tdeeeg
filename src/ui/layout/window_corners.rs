//! 桌面窗口四角圆角。
//!
//! 无边框窗口（`with_decorations(false)`）在 Linux 上没有系统圆角：egui 把壳层底色铺满整个
//! 窗口矩形，四个外角是直角。这里只在 Linux 生效（见 [`ENABLED`]）：Windows 由 DWM 裁系统
//! 圆角，macOS 与 Android 保持原有窗口形态，都不走这里。
//!
//! 做法：整帧画完（含 Toast / 弹窗 / 媒体查看器）后在 Debug 层叠一个全屏 GL 遮罩，只改
//! framebuffer 的 alpha——圆角矩形外部的像素乘 0（变透明），内部乘 1（不变）。窗口本身已是
//! `with_transparent(true)`，透明角就透出桌面。这里不裁 egui 的绘制区域，所以不影响控件布局，
//! 也不会动到内容卡片自己那些圆角。
//!
//! 最大化 / 全屏时跳过（和 Windows 一样：铺满屏幕的窗口四角不圆）。
//! 遮罩创建 / 编译失败时只打一次日志并跳过：窗口退回直角，不影响其它功能（H12）。
//! GL 资源只在 paint callback 里创建，`App::on_exit` 通过 [`destroy`] 释放。

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use eframe::egui;
use egui_glow::CallbackFn;
use glow::HasContext;

/// 窗口外角半径（逻辑点）：与内容卡片的 12pt 圆角一致。
const RADIUS: f32 = 12.0;

/// 是否由本模块画窗口圆角：只在 Linux 生效。
pub const ENABLED: bool = cfg!(target_os = "linux");

/// 遮罩着色器失败只打一次日志（每帧重试会刷屏）。
static LOGGED: AtomicBool = AtomicBool::new(false);

struct Renderer {
    program: glow::Program,
    vao: glow::VertexArray,
}

thread_local! {
    /// 遮罩的 GL 资源。只在 UI 线程的 paint callback 里创建，[`destroy`] 释放。
    static RENDERER: RefCell<Option<Renderer>> = const { RefCell::new(None) };
}

const MASK_FRAG: &str = r#"
out vec4 frag;
uniform vec2 u_size;
uniform float u_radius;
void main() {
    vec2 half_size = u_size * 0.5;
    vec2 q = abs(gl_FragCoord.xy - half_size) - (half_size - vec2(u_radius));
    float d = length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - u_radius;
    // 圆角矩形 SDF：内部 1、外部 0，边缘 1px 抗锯齿。
    float coverage = clamp(0.5 - d, 0.0, 1.0);
    frag = vec4(0.0, 0.0, 0.0, coverage);
}
"#;

/// 在整帧绘制完成后提交圆角遮罩。调用点必须在所有页面 / 浮层 / Toast 之后。
pub fn paint(ctx: &egui::Context) {
    if !ENABLED {
        return;
    }
    // 最大化 / 全屏铺满屏幕时不裁角（和 Windows 系统圆角的行为一致）。
    let edge_to_edge = ctx.input(|input| {
        let viewport = input.viewport();
        viewport.maximized == Some(true) || viewport.fullscreen == Some(true)
    });
    if edge_to_edge {
        return;
    }
    // 整窗（不是去掉系统安全区的 content_rect）：圆角要裁在窗口外缘。
    let rect = ctx.viewport_rect();
    let radius_px = RADIUS * ctx.pixels_per_point();
    let callback = CallbackFn::new(move |info, painter| {
        draw_mask(painter.gl(), info.screen_size_px, radius_px);
    });
    // Debug 层永远最后画：Toast / 弹窗 / 媒体查看器都在它下面，四角统一由这一层裁。
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Debug,
        egui::Id::unique("tdeeeg_window_corners"),
    ));
    painter.add(egui::Shape::Callback(egui::PaintCallback {
        rect,
        callback: Arc::new(callback),
    }));
}

/// 释放遮罩 GL 资源；`App::on_exit` 在上下文仍 current 时调用。
pub fn destroy(gl: &glow::Context) {
    RENDERER.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else {
            return;
        };
        if let Some(renderer) = slot.take() {
            unsafe {
                gl.delete_program(renderer.program);
                gl.delete_vertex_array(renderer.vao);
            }
        }
    });
}

fn draw_mask(gl: &glow::Context, screen: [u32; 2], radius_px: f32) {
    if screen[0] == 0 || screen[1] == 0 {
        return;
    }
    RENDERER.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else {
            return;
        };
        if slot.is_none() {
            match Renderer::new(gl) {
                Ok(renderer) => *slot = Some(renderer),
                Err(error) => {
                    if !LOGGED.swap(true, Ordering::Relaxed) {
                        eprintln!("[window] 窗口圆角遮罩不可用（{error}），退回直角窗口");
                    }
                    return;
                }
            }
        }
        let Some(renderer) = slot.as_ref() else {
            return;
        };
        unsafe {
            // egui_glow 在每次 callback 之后会重新 prepare_painting，这里只负责本次绘制。
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            // 只缩放目标：out = dst * src.a（RGB 与 alpha 同步乘圆角覆盖率）。
            gl.blend_func_separate(glow::ZERO, glow::SRC_ALPHA, glow::ZERO, glow::SRC_ALPHA);
            gl.use_program(Some(renderer.program));
            gl.uniform_2_f32(
                gl.get_uniform_location(renderer.program, "u_size").as_ref(),
                screen[0] as f32,
                screen[1] as f32,
            );
            gl.uniform_1_f32(
                gl.get_uniform_location(renderer.program, "u_radius")
                    .as_ref(),
                radius_px,
            );
            gl.bind_vertex_array(Some(renderer.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
        }
    });
}

impl Renderer {
    fn new(gl: &glow::Context) -> Result<Self, String> {
        let program = crate::ui::layout::frost::compile_program(gl, MASK_FRAG)?;
        let vao = unsafe { gl.create_vertex_array() }.map_err(|error| format!("vao: {error}"))?;
        Ok(Self { program, vao })
    }
}
