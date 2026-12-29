//! 3D 钻石渲染器（纯 Rust / glow）。
//!
//! WebGL2 GLSL ES 300 → 桌面 GLSL 330 core 只做语法适配；Android GLES 3.0+
//! 在编译前再切回 GLSL ES 300（见 `components::glsl_compat`），保留
//! uniform 名 / 属性名 / 算法 / 三遍管线：
//!
//! 1. 主体：MSAA 离屏目标 + 深度测试 + 背面剔除（凸体不开深度也能看，但保留原顺序）；
//! 2. 闪光：8 个锚点实例化的星芒 / 光晕，预乘 alpha 混合叠加；
//! 3. copy pass：把 MSAA resolve 后的纹理缩回显示尺寸，并乘整体透明度（含 3×3 盒式
//!    降采样，超采样时不会把 1px 抗锯齿边丢成硬台阶）。
//!
//! 素材（9 张 .bin 模型表约 524 KB + 6 个 GLSL）放在
//! assets/diamond/models 与 assets/diamond/shaders，运行时按需读取（见 src/assets.rs），
//! 首次初始化时读盘一次。素材是 Telegram 官方烘焙数据（GPL-3.0，与本项目一致）。
//!
//! # 与 egui 的契约
//!
//! - 只能在 egui_glow 的 paint callback 里碰 GL（此时上下文 current）；
//! - GL 资源（着色器 / VAO / FBO）跨帧缓存，首次在 callback 内创建（懒加载），
//!   因此 available() 在首帧返回 true（未知），真失败后永久返回 false，调用方回退静态贴图；
//! - callback 内自己绑定 / 恢复 framebuffer、viewport、scissor、blend、depth、cull、
//!   depth mask，退出前把状态还原成 egui 期望的样子（egui_glow 在回调后还会再
//!   prepare 一遍，双保险）；
//! - 默认 framebuffer 没有深度缓冲：宝石所有绘制都走自己的 MSAA FBO，最后只把
//!   颜色合成到默认 framebuffer 的目标矩形上。
//!
//! 模块按职责拆分，对外路径为 `crate::ui::components::diamond_gl`：
//! `shader` 三套 GLSL 源码 / 程序编译 / uniform 位置表与逐帧上传、
//! `mesh` 模型表解析与网格上传、`pipeline` MSAA 离屏目标与 copy pass 合成、
//! `render` 矩阵与轮廓数学 / 绘制主流程 / 烘焙钩子。

mod mesh;
mod pipeline;
mod render;
mod shader;

use std::cell::RefCell;
use std::sync::atomic::{AtomicU8, Ordering};

use eframe::egui;
use egui_glow::CallbackFn;

use render::Renderer;

pub use render::bake_frames;

// ─────────────────────────── 共享常量 ───────────────────────────
/// 逐帧光照表：1441 帧 × 42 float。
const FRAME_FLOATS: usize = 42;
/// 光照表采样率（Hz）。
const FRAMES_PER_SECOND: f32 = 240.0;
/// 一轮光照循环的帧数（最后一帧与第一帧重合，步进用 1440）。
const FRAME_COUNT: usize = 1441;
/// 光照 uniform 数量（crownGradient / pavilionGradient / lightSweep / 6 条 sweep）。
const LIGHTS: usize = 9;

// ─────────────────────────── 对外 API ───────────────────────────

/// 一次绘制的入参（由调用方按姿态 / 配色填好）。
#[derive(Clone, Copy, Debug)]
pub struct DrawParams {
    /// 离屏渲染目标宽度（物理像素，已含超采样）。
    pub width_px: i32,
    /// 离屏渲染目标高度（物理像素，已含超采样）。
    pub height_px: i32,
    /// 偏航角（度）。
    pub yaw_deg: f32,
    /// 俯仰角（度，已做软限位）。
    pub pitch_deg: f32,
    /// 场景时钟（秒）：决定 240 Hz 光照表采样点。
    pub time: f32,
    /// 整体不透明度（走 copy pass 的 uniform，预乘 alpha 合成）。
    pub alpha: f32,
    /// 配色：0 蓝 / 1 Ice / 2 Cool。
    pub palette: u8,
}

/// GL 初始化状态：0 未知 / 1 成功 / 2 失败（失败后永久回退静态贴图）。
static STATE: AtomicU8 = AtomicU8::new(0);
const STATE_OK: u8 = 1;
const STATE_FAILED: u8 = 2;

thread_local! {
    /// 跨帧缓存的渲染器。只在主线程（UI + paint callback）访问。
    static RENDERER: RefCell<Slot> = const { RefCell::new(Slot::Empty) };
}

enum Slot {
    Empty,
    Ready(Renderer),
    Failed,
}

/// GL 渲染器是否可用。
///
/// 首次调用（还没画过）返回 true——真失败要等第一次 paint callback 里编译完着色器
/// 才知道；失败后立刻置为 false，调用方下一帧起改画静态烘焙贴图。
pub fn available() -> bool {
    STATE.load(Ordering::Relaxed) != STATE_FAILED
}

/// 在 egui 的 paint callback 里渲染一颗钻石。
///
/// rect 是钻石在屏幕上的显示矩形（逻辑点，会作为 callback 的 viewport）；
/// params.width_px / height_px 是离屏渲染目标的物理像素尺寸（通常 =
/// rect 物理尺寸 × 超采样倍数）。copy pass 会把它缩回 rect 并乘以 params.alpha。
pub fn paint(ui: &egui::Ui, rect: egui::Rect, params: DrawParams) {
    if !available() || rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    if params.width_px <= 0 || params.height_px <= 0 {
        return;
    }
    let callback = CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        // 调试钩子：TD_DIAMOND_BAKE=<dir> 时把真实 3D 钻石烘焙成帧序列（供静态贴图复用）。
        // 只在 egui 验收二进制里用一次，产出 PNG 到指定目录。
        if let Ok(dir) = std::env::var("TD_DIAMOND_BAKE") {
            static BAKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !BAKED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                match bake_frames(gl, std::path::Path::new(&dir), 36, 256, 1) {
                    Ok(n) => eprintln!("[diamond] baked {n} frames into {dir}"),
                    Err(e) => eprintln!("[diamond] bake failed: {e}"),
                }
            }
        }
        RENDERER.with(|slot| {
            let mut slot = slot.borrow_mut();
            if matches!(*slot, Slot::Failed) {
                return;
            }
            if matches!(*slot, Slot::Empty) {
                // 首次：在 GL 上下文 current 时创建（编译着色器 / 上传模型表 / 建网格）
                match unsafe { Renderer::new(gl) } {
                    Ok(renderer) => {
                        *slot = Slot::Ready(renderer);
                        STATE.store(STATE_OK, Ordering::Relaxed);
                    }
                    Err(e) => {
                        eprintln!("[diamond] 3D 渲染器初始化失败（{e}），回退静态贴图");
                        *slot = Slot::Failed;
                        STATE.store(STATE_FAILED, Ordering::Relaxed);
                        return;
                    }
                }
            }
            if let Slot::Ready(renderer) = &mut *slot {
                unsafe { renderer.draw(gl, &info, &params) };
            }
        });
    });
    ui.painter().add(egui::Shape::Callback(egui::PaintCallback {
        rect,
        callback: std::sync::Arc::new(callback),
    }));
}

/// 释放 GL 资源。必须从 eframe::App::on_exit 调（此时上下文仍 current）。
pub fn destroy(gl: &glow::Context) {
    RENDERER.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Slot::Ready(renderer) = &mut *slot {
            unsafe { renderer.destroy(gl) };
        }
        *slot = Slot::Empty;
    });
    STATE.store(0, Ordering::Relaxed);
}
