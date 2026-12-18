//! 毛玻璃（真实背景模糊）：grab-pass 实现（抓 framebuffer → 分离式高斯 → 带纵向渐隐的合成）。
//!
//! 为什么自己驱动 GL，而不是继续用 backdrop-blur-glow：
//! 1. 后端的 dual-Kawase 半径只能落在 2^N 物理像素（log2 量化）。同一段 UI 在 100% / 150%
//!    缩放下，实际模糊半径会差到近两倍，磨砂强度会随设备变化。
//!    这里改成**分离式高斯**：sigma 按物理像素连续解析（sigma = 半径 / 3），DPI 只改变
//!    物理尺寸，不改变「看起来有多糊」。
//! 2. 后端的合成只有整块 opacity，没有纵向 coverage 渐变。页头 / 资料页顶栏的模糊层下沿
//!    必然是硬边（一条线），调用方只能再叠一层同色遮罩去盖。这里把纵向渐隐做进合成：
//!    coverage = 圆角覆盖率 × mix(底部 alpha, 顶部 alpha, t)，模糊层可以自己柔和收边。
//! 3. 模糊的采样域限制在圆角形状内部（两趟高斯都按圆角覆盖率加权并归一化）：圆角外那四个
//!    「角方块」里的像素（通常是窗口透明层或卡片外内容）不参与模糊计算，否则模糊结果会把
//!    方块里的颜色摊进玻璃角，玻璃角看起来就是一块方形错色。
//!
//! - 回调必须排在「要被模糊的内容之后、前景控件之前」——它抓的是此刻 framebuffer 里的像素；
//! - GL 资源只在 paint callback 里创建（此时上下文 current），App::on_exit 里销毁；
//! - 构造 / 运行失败时把渲染器标记为禁用（只打一次日志），调用方退回半透明近似；
//! - 颜色：framebuffer 是 gamma 编码 + 预乘 alpha，模糊在 linear 光下做（和主题色混合一致），
//!   合成时再编码回 sRGB；申请不到 RGBA16F 时退回 RGBA8（暗部略有色带，观感不受影响）。
//!
//! 性能：抓取后立刻降到半分辨率做两趟高斯（taps 上限 24），整个 callback 只有 2 次 blur
//! draw + 1 次 composite draw，和旧后端（dual-Kawase 金字塔）同量级或更省。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Color32, Rect};
use egui_glow::CallbackFn;
use glow::HasContext;

/// 毛玻璃渲染器。跨帧持有 GL 资源（程序 / VAO / 抓取纹理 / ping-pong 槽）。
///
/// 内部状态全在 Arc 里，clone 只是共享同一个渲染器（App 持有一份负责 on_exit 释放，
/// 页面层通过 egui ctx 取一份 clone 来画毛玻璃）。
#[derive(Clone)]
pub struct Frost {
    gpu: Arc<Mutex<Option<Gpu>>>,
    /// 构造 / 运行失败后永久关闭，调用方退回半透明同色层。
    disabled: Arc<AtomicBool>,
    /// 失败日志只打一次，避免每帧刷屏。
    logged: Arc<AtomicBool>,
    /// 已经抓到可用的整窗快照（拖拽冻结期间用它代替整页重绘）。
    snapshot_ready: Arc<AtomicBool>,
}

/// 页面层从 egui ctx 取毛玻璃渲染器用的 key（App 每帧把 clone 放进来）。
pub fn handle_id() -> egui::Id {
    egui::Id::unique("tdeeeg_frost_handle")
}

/// 一层毛玻璃的合成参数（几何 + 模糊半径 + 圆角 + 纵向 coverage）。
///
/// 调用方在**本地**攒好这些参数再一次性交给 [`Frost::frost_passes`]：
/// 抓取与合成必须在同一个 paint callback 里按顺序做完，否则第二趟抓到的
/// framebuffer 里已经叠着第一趟的模糊层，页头会被抠出一个看得见的矩形。
#[derive(Clone, Copy, Debug)]
pub struct BackdropPass {
    /// 目标矩形（逻辑点）。
    pub rect: Rect,
    /// 四个角各自的圆角半径（逻辑点）。页头只圆上面两个角时，
    /// 下沿必须是 0，否则模糊层会把页头底边啃出两个圆弧缺口。
    pub corners: egui::CornerRadius,
    /// 模糊半径（逻辑点）。
    pub blur_radius: f32,
    /// 玻璃膜 tint（straight alpha）。
    pub tint: Color32,
    /// 顶部 / 底部的 coverage（纵向渐隐）。
    pub coverage_top: f32,
    pub coverage_bottom: f32,
}

impl BackdropPass {
    pub fn new(rect: Rect, corner_radius: f32, blur_radius: f32) -> Self {
        Self {
            rect,
            corners: egui::CornerRadius::same(corner_radius as u8),
            blur_radius,
            tint: Color32::TRANSPARENT,
            coverage_top: 1.0,
            coverage_bottom: 1.0,
        }
    }

    /// 四角半径显式指定（页头这类只圆上面两个角的矩形用）。
    pub fn with_corners(mut self, corners: egui::CornerRadius) -> Self {
        self.corners = corners;
        self
    }
}

impl Default for Frost {
    fn default() -> Self {
        Self::new()
    }
}

impl Frost {
    pub fn new() -> Self {
        Self {
            gpu: Arc::new(Mutex::new(None)),
            disabled: Arc::new(AtomicBool::new(false)),
            logged: Arc::new(AtomicBool::new(false)),
            snapshot_ready: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 渲染器是否可用；false 时调用方应该用 backdrop::paint_cover（半透明同色层）兜底。
    pub fn available(&self) -> bool {
        !self.disabled.load(Ordering::Relaxed)
    }

    /// 在 rect（egui 逻辑点）上铺一层毛玻璃，coverage 全满。
    ///
    /// 调用位置有硬性要求：背景（列表行等）已经提交、页头控件尚未提交。
    /// paint callback 按绘制顺序执行，抓的就是它之前的 framebuffer 内容。
    pub fn frost(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        corner_radius: f32,
        blur_radius: f32,
        tint: Color32,
    ) {
        let mut pass = BackdropPass::new(rect, corner_radius, blur_radius);
        pass.tint = tint;
        self.frost_passes(ui, &[pass]);
    }

    /// 同 frost，但 coverage 从顶部 coverage_top 线性渐变到底部 coverage_bottom。
    ///
    /// coverage_bottom = 0 时模糊层在下沿完全溶进下方内容，不会留下硬边——
    /// 页头 / 资料页顶栏的渐隐带直接用这个，不需要再叠同色遮罩。
    pub fn frost_faded(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        corner_radius: f32,
        blur_radius: f32,
        tint: Color32,
        coverage_top: f32,
        coverage_bottom: f32,
    ) {
        let mut pass = BackdropPass::new(rect, corner_radius, blur_radius);
        pass.tint = tint;
        pass.coverage_top = coverage_top;
        pass.coverage_bottom = coverage_bottom;
        self.frost_passes(ui, &[pass]);
    }

    /// 同一帧的多层毛玻璃一次性提交。
    ///
    /// 为什么必须成批：合成是「抓 framebuffer → 模糊 → 盖回去」，每层都会改写它自己的矩形。
    /// 若两层各自发一个 callback，第二层抓到的画面里已经叠着第一层的模糊结果，
    /// 两块矩形若相邻（页头顶栏 + 页头主体），交界处就会出现一条被重复模糊的接缝。
    /// 这里用一个 callback 按顺序把每层做完，层与层之间不插入其它绘制，画面才干净。
    ///
    /// 返回是否真的提交了绘制（渲染器不可用 / 参数无效时为 false）。
    pub fn frost_passes(&self, ui: &egui::Ui, passes: &[BackdropPass]) -> bool {
        if !self.available() {
            return false;
        }
        // 抓取 + 合成是裸 GL 绘制，绕开 egui 的裁剪矩形：不在这里夹一下，
        // 目标矩形越过卡片边缘的那一截（比如页头右侧让出 4pt 内容缝的位置）
        // 会被真的画到窗口底色上，页头边上就多出一条压暗的竖条。
        let clip = ui.clip_rect();
        let passes: Vec<BackdropPass> = passes
            .iter()
            .map(|pass| BackdropPass {
                rect: pass.rect.intersect(clip),
                ..*pass
            })
            .filter(|pass| {
                pass.rect.width() > 1.0
                    && pass.rect.height() > 1.0
                    && (pass.coverage_top.clamp(0.0, 1.0) > 0.001
                        || pass.coverage_bottom.clamp(0.0, 1.0) > 0.001)
            })
            .collect();
        if passes.is_empty() {
            return false;
        }
        // 回调矩形的并集：两趟模糊都必须落在 egui 的裁剪范围内，
        // 否则被裁掉的那一趟连抓取都不会发生。
        let bounds = passes
            .iter()
            .fold(passes[0].rect, |acc, pass| acc.union(pass.rect));
        let gpu = Arc::clone(&self.gpu);
        let disabled = Arc::clone(&self.disabled);
        let logged = Arc::clone(&self.logged);
        let callback = CallbackFn::new(move |info, painter| {
            let gl = painter.gl();
            let Ok(mut slot) = gpu.lock() else {
                return;
            };
            if slot.is_none() {
                match Gpu::new(gl) {
                    Ok(g) => *slot = Some(g),
                    Err(e) => {
                        if !logged.swap(true, Ordering::Relaxed) {
                            eprintln!("[frost] 毛玻璃不可用（{e}），退回半透明近似");
                        }
                        disabled.store(true, Ordering::Relaxed);
                        return;
                    }
                }
            }
            let Some(gpu) = slot.as_mut() else {
                return;
            };
            let ppp = info.pixels_per_point.max(0.01);
            for pass in &passes {
                let args = DrawArgs {
                    gl,
                    ppp,
                    screen: info.screen_size_px,
                    rect: pass.rect,
                    corners: pass.corners,
                    blur_radius: pass.blur_radius,
                    tint: pass.tint.to_srgba_unmultiplied(),
                    cov_top: pass.coverage_top.clamp(0.0, 1.0),
                    cov_bottom: pass.coverage_bottom.clamp(0.0, 1.0),
                };
                if let Err(e) = gpu.draw(args) {
                    if !logged.swap(true, Ordering::Relaxed) {
                        eprintln!("[frost] 合成失败: {e}");
                    }
                }
            }
        });
        ui.painter().add(egui::Shape::Callback(egui::PaintCallback {
            rect: bounds,
            callback: Arc::new(callback),
        }));
        true
    }

    /// 本帧是否有可用的整窗快照。
    pub fn snapshot_ready(&self) -> bool {
        self.snapshot_ready.load(Ordering::Relaxed)
    }

    /// 丢掉当前快照（拖拽结束 / 窗口尺寸变化时）。
    pub fn drop_snapshot(&self) {
        self.snapshot_ready.store(false, Ordering::Relaxed);
    }

    /// 抓一帧整窗快照（在要截取的那一刻调用：内容已提交、前景浮层尚未提交）。
    ///
    /// 用在拖拽冻结：抓完之后拖拽期间只把快照贴回 framebuffer + 画钱包浮层，
    /// 整页（会话列表 / 资料页）不再重绘，帧成本从 ~10ms 降到 ~1ms。
    pub fn capture_snapshot(&self, painter: &egui::Painter) {
        if !self.available() {
            return;
        }
        let gpu = Arc::clone(&self.gpu);
        let disabled = Arc::clone(&self.disabled);
        let logged = Arc::clone(&self.logged);
        let ready = Arc::clone(&self.snapshot_ready);
        let rect = painter.ctx().content_rect();
        let callback = CallbackFn::new(move |info, painter| {
            let gl = painter.gl();
            let Ok(mut slot) = gpu.lock() else {
                return;
            };
            if slot.is_none() {
                match Gpu::new(gl) {
                    Ok(g) => *slot = Some(g),
                    Err(e) => {
                        if !logged.swap(true, Ordering::Relaxed) {
                            eprintln!("[frost] 快照不可用（{e}）");
                        }
                        disabled.store(true, Ordering::Relaxed);
                        return;
                    }
                }
            }
            let Some(gpu) = slot.as_mut() else {
                return;
            };
            let saved = SavedState::capture(gl);
            if gpu
                .capture_frame(gl, saved.draw_fb, info.screen_size_px)
                .is_ok()
            {
                ready.store(true, Ordering::Relaxed);
            }
            saved.restore(gl);
        });
        painter.add(egui::Shape::Callback(egui::PaintCallback {
            rect,
            callback: Arc::new(callback),
        }));
    }

    /// 把整窗快照原样贴回去（不模糊）。返回是否真的提交了绘制。
    pub fn draw_snapshot(&self, painter: &egui::Painter) -> bool {
        if !self.snapshot_ready() {
            return false;
        }
        let gpu = Arc::clone(&self.gpu);
        let rect = painter.ctx().content_rect();
        let callback = CallbackFn::new(move |info, painter| {
            let gl = painter.gl();
            let Ok(mut slot) = gpu.lock() else {
                return;
            };
            let Some(gpu) = slot.as_mut() else {
                return;
            };
            let _ = gpu.blit_snapshot(gl, info.screen_size_px);
        });
        painter.add(egui::Shape::Callback(egui::PaintCallback {
            rect,
            callback: Arc::new(callback),
        }));
        true
    }

    /// 释放 GL 资源。必须从 eframe::App::on_exit 调（此时上下文仍 current）。
    pub fn destroy(&self, gl: &glow::Context) {
        self.snapshot_ready.store(false, Ordering::Relaxed);
        if let Ok(mut slot) = self.gpu.lock() {
            if let Some(gpu) = slot.as_mut() {
                gpu.destroy(gl);
            }
            *slot = None;
        }
    }
}

// ── GL 实现 ────────────────────────────────────────────────

/// 全屏三角形（gl_VertexID 生成，不需要 VBO）。
const VERT_BODY: &str = r#"
out vec2 v_uv;
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    v_uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const BLUR_FRAG: &str = r#"
in vec2 v_uv;
out vec4 frag;
uniform sampler2D u_src;
uniform vec2 u_step;
uniform float u_sigma;
uniform int u_taps;
uniform int u_decode;
uniform vec2 u_shape;
uniform vec4 u_radius;

vec3 srgb_to_linear(vec3 c) {
    vec3 low = c / 12.92;
    vec3 high = pow((c + 0.055) / 1.055, vec3(2.4));
    return mix(high, low, vec3(lessThanEqual(c, vec3(0.04045))));
}

// 圆角矩形 SDF（内负外正），和合成着色器 / epaint 的圆角几何一致。
float sd_round_box(vec2 p, vec2 half_size, vec4 radii) {
    vec2 q = abs(p);
    float r = (p.x < 0.0)
        ? ((p.y > 0.0) ? radii.x : radii.z)
        : ((p.y > 0.0) ? radii.y : radii.w);
    vec2 d = q - half_size + vec2(r);
    return min(max(d.x, d.y), 0.0) + length(max(d, vec2(0.0))) - r;
}

// 采样点在圆角形状内的覆盖率：圆角外的「角方块」与矩形外一律为 0，不参与模糊。
float rounded_coverage(vec2 uv) {
    vec2 half_size = u_shape * 0.5;
    float d = sd_round_box(uv * u_shape - half_size, half_size, u_radius);
    return 1.0 - smoothstep(-0.5, 0.5, d);
}

void main() {
    vec4 center = texture(u_src, v_uv);
    if (u_decode == 1) {
        center.rgb = srgb_to_linear(center.rgb);
    }
    float w0 = rounded_coverage(v_uv);
    vec4 sum = center * w0;
    float wsum = w0;
    float s2 = max(2.0 * u_sigma * u_sigma, 1e-4);
    for (int i = 1; i <= u_taps; ++i) {
        float fi = float(i);
        float w = exp(-(fi * fi) / s2);
        vec2 uv_a = v_uv + u_step * fi;
        vec2 uv_b = v_uv - u_step * fi;
        float wa = w * rounded_coverage(uv_a);
        float wb = w * rounded_coverage(uv_b);
        vec4 a = texture(u_src, uv_a);
        vec4 b = texture(u_src, uv_b);
        if (u_decode == 1) {
            a.rgb = srgb_to_linear(a.rgb);
            b.rgb = srgb_to_linear(b.rgb);
        }
        sum += a * wa + b * wb;
        wsum += wa + wb;
    }
    if (wsum < 1e-5) {
        // 完全落在圆角形状外的像素（会被合成阶段裁掉，不参与最终画面）。
        frag = center;
        return;
    }
    frag = sum / wsum;
}
"#;

const COMPOSITE_FRAG: &str = r#"
in vec2 v_uv;
out vec4 frag;
uniform sampler2D u_src;
uniform vec2 u_origin;
uniform vec2 u_size;
uniform vec4 u_tint;
uniform vec4 u_radius;
uniform float u_cov_top;
uniform float u_cov_bottom;

vec3 srgb_to_linear(vec3 c) {
    vec3 low = c / 12.92;
    vec3 high = pow((c + 0.055) / 1.055, vec3(2.4));
    return mix(high, low, vec3(lessThanEqual(c, vec3(0.04045))));
}

vec3 linear_to_srgb(vec3 c) {
    vec3 low = c * 12.92;
    vec3 high = 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055;
    return mix(high, low, vec3(lessThanEqual(c, vec3(0.0031308))));
}

// 圆角矩形 SDF（内负外正），和 epaint 的圆角几何一致。
// 四角半径可以不同：按象限取 (nw, ne, sw, se)。注意 framebuffer 的 y 向上，
// p.y > 0 才是「北」（屏幕上方）——映射反了就会把页头下沿抠成圆角。
float sd_round_box(vec2 p, vec2 half_size, vec4 radii) {
    vec2 q = abs(p);
    float r = (p.x < 0.0)
        ? ((p.y > 0.0) ? radii.x : radii.z)
        : ((p.y > 0.0) ? radii.y : radii.w);
    vec2 d = q - half_size + vec2(r);
    return min(max(d.x, d.y), 0.0) + length(max(d, vec2(0.0))) - r;
}

void main() {
    vec2 px = gl_FragCoord.xy;
    vec2 t = (px - u_origin) / u_size;
    vec2 uv = clamp(t, 0.0, 1.0);
    vec4 b = texture(u_src, uv); // linear 光、预乘 alpha

    // 玻璃膜：straight alpha 的 tint 叠在模糊底图上（linear 空间混合）。
    vec3 tint = srgb_to_linear(u_tint.rgb);
    float ta = u_tint.a;
    vec3 rgb = b.rgb * (1.0 - ta) + tint * ta;
    float alpha = b.a * (1.0 - ta) + ta;

    // 圆角覆盖率 + 纵向渐隐：coverage 同时乘到 rgb / alpha（预乘输出）。
    vec2 half_size = u_size * 0.5;
    float d = sd_round_box(px - (u_origin + half_size), half_size, u_radius);
    float cov = 1.0 - smoothstep(-0.5, 0.5, d);
    float fade = mix(u_cov_bottom, u_cov_top, clamp(t.y, 0.0, 1.0));
    float a = cov * fade;
    frag = vec4(clamp(linear_to_srgb(rgb), 0.0, 1.0) * a, a);
}
"#;

/// 直接采样（不模糊）的合成程序：把抓帧快照原样贴回去。
const SNAP_FRAG: &str = r#"
in vec2 v_uv;
out vec4 frag;
uniform sampler2D u_src;
void main() {
    frag = texture(u_src, v_uv);
}
"#;

/// 模糊核：逻辑半径 + DPI →（半分辨率下的 sigma，单侧 taps）。
///
/// 这是「不同设备糊得一样」的唯一来源：sigma 由物理半径连续换算（sigma = 半径 / 3），
/// 半分辨率纹理再按比例折算，所以 100% / 125% / 150% / 200% 下同一个 `blur_points`
/// 得到的物理模糊半径 ≈ blur_points × ppp，看起来一样糊。旧后端的 dual-Kawase 会把半径
/// 量化到 2^N 物理像素（log2 层级），才会出现「这台机器糊、那台机器清」。
///
/// taps 上限 40（半分辨率下等于 80 物理像素半径 / 200% 缩放下的 40pt），再大也看不出来，
/// 只烧 GPU。上限不能太低：24 在 175% 以上会把 32pt 的半径截断，DPI 一致性就被破坏了。
const MAX_TAPS: f32 = 40.0;

fn blur_kernel(blur_points: f32, ppp: f32, src_w: u32) -> (f32, i32) {
    let radius_phys = (blur_points.max(0.0) * ppp).max(0.0);
    let sigma_full = (radius_phys / 3.0).max(0.35);
    let half_w = (src_w + 1) / 2;
    let sigma_half = (sigma_full * half_w as f32 / src_w as f32).max(0.35);
    let taps = (sigma_half * 3.0).ceil().clamp(1.0, MAX_TAPS) as i32;
    (sigma_half, taps)
}

/// 一个渲染槽：纹理 + 它挂着的 FBO。
#[derive(Clone, Copy)]
struct Slot {
    tex: glow::Texture,
    fbo: glow::Framebuffer,
}

/// 当前抓取尺寸对应的全部纹理。
struct Slots {
    /// 抓取到的背景（RGBA8，gamma 编码，和 framebuffer 逐像素一致）。
    src: glow::Texture,
    /// src 挂的 FBO：MSAA 上下文里 blit-resolve 用。
    src_fbo: glow::Framebuffer,
    /// 半分辨率 ping-pong（linear 光）。
    half_a: Slot,
    half_b: Slot,
    size: [u32; 2],
}

impl Slots {
    fn new(gl: &glow::Context, size: [u32; 2], float_rt: bool) -> Result<Self, String> {
        let src = create_texture(gl, size, false)?;
        let src_fbo = match attach_fbo(gl, src) {
            Ok(fbo) => fbo,
            Err(e) => {
                unsafe { gl.delete_texture(src) };
                return Err(e);
            }
        };
        let half = [(size[0] + 1) / 2, (size[1] + 1) / 2];
        let half_a = create_slot(gl, half, float_rt)?;
        let half_b = match create_slot(gl, half, float_rt) {
            Ok(s) => s,
            Err(e) => {
                destroy_slot(gl, half_a);
                unsafe {
                    gl.delete_framebuffer(src_fbo);
                    gl.delete_texture(src);
                }
                return Err(e);
            }
        };
        Ok(Self {
            src,
            src_fbo,
            half_a,
            half_b,
            size,
        })
    }

    fn destroy(&self, gl: &glow::Context) {
        destroy_slot(gl, self.half_a);
        destroy_slot(gl, self.half_b);
        unsafe {
            gl.delete_framebuffer(self.src_fbo);
            gl.delete_texture(self.src);
        }
    }
}

/// 一次毛玻璃的几何 / 参数（物理像素 + 0..1 的系数）。
struct Band {
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    half_w: u32,
    half_h: u32,
    /// 四角圆角的物理像素半径（nw, ne, sw, se）。
    radius_px: [f32; 4],
    sigma_half: f32,
    taps: i32,
    tint: [u8; 4],
    cov_top: f32,
    cov_bottom: f32,
    screen: [u32; 2],
}

/// 同时缓存的抓取纹理尺寸上限（页头 + 输入条 + 多行输入框的几档高度）。
const MAX_SLOTS: usize = 4;

/// 毛玻璃 GL 资源。所有字段都只在上下文 current 的时候创建 / 使用 / 销毁。
struct Gpu {
    vao: glow::VertexArray,
    blur: glow::Program,
    composite: glow::Program,
    /// 中间缓冲能否用 RGBA16F（linear 光精度更好）；不行就用 RGBA8。
    float_rt: bool,
    /// 默认 framebuffer 的 MSAA 采样数：>0 时抓取要走 blit-resolve。
    samples: i32,
    /// 按尺寸缓存的抓取纹理（最近使用的在末尾）。页头 / 输入条高度不同，
    /// 一帧里会交替用两种尺寸，不能只留一份。
    slots: Vec<Slots>,
    /// 整窗快照（纹理 + 它的 FBO + 尺寸）：拖拽冻结用，跨帧保留。
    snapshot: Option<(glow::Texture, glow::Framebuffer, [u32; 2])>,
    /// 把快照原样贴回 framebuffer 的程序（全屏三角形，无 VBO）。
    snap_program: glow::Program,
}

/// `draw` 的参数：GL 上下文 + 一块毛玻璃的物理像素几何与合成系数。
///
/// 参数较多，收进结构体（`clippy::too_many_arguments` 不允许用 allow 压掉）。
struct DrawArgs<'a> {
    gl: &'a glow::Context,
    ppp: f32,
    screen: [u32; 2],
    rect: Rect,
    corners: egui::CornerRadius,
    blur_radius: f32,
    tint: [u8; 4],
    cov_top: f32,
    cov_bottom: f32,
}

impl Gpu {
    fn new(gl: &glow::Context) -> Result<Self, String> {
        let blur = compile_program(gl, BLUR_FRAG)?;
        let composite = match compile_program(gl, COMPOSITE_FRAG) {
            Ok(p) => p,
            Err(e) => {
                unsafe { gl.delete_program(blur) };
                return Err(e);
            }
        };
        let snap_program = match compile_program(gl, SNAP_FRAG) {
            Ok(p) => p,
            Err(e) => {
                unsafe {
                    gl.delete_program(blur);
                    gl.delete_program(composite);
                }
                return Err(e);
            }
        };
        let vao = unsafe { gl.create_vertex_array() }.map_err(|e| format!("VAO: {e}"))?;
        let samples = unsafe { gl.get_parameter_i32(glow::SAMPLES) };
        Ok(Self {
            vao,
            blur,
            composite,
            float_rt: true,
            samples,
            slots: Vec::new(),
            snapshot: None,
            snap_program,
        })
    }

    fn destroy(&mut self, gl: &glow::Context) {
        for slots in self.slots.drain(..) {
            slots.destroy(gl);
        }
        if let Some((tex, fbo, _)) = self.snapshot.take() {
            unsafe {
                gl.delete_framebuffer(fbo);
                gl.delete_texture(tex);
            }
        }
        unsafe {
            gl.delete_program(self.blur);
            gl.delete_program(self.composite);
            gl.delete_program(self.snap_program);
            gl.delete_vertex_array(self.vao);
        }
    }

    /// 把当前 framebuffer 整窗拷进快照纹理（MSAA 时走 blit-resolve）。
    fn capture_frame(
        &mut self,
        gl: &glow::Context,
        read_fb: Option<glow::Framebuffer>,
        screen: [u32; 2],
    ) -> Result<(), String> {
        if screen[0] < 2 || screen[1] < 2 {
            return Ok(());
        }
        let need_new = match self.snapshot {
            Some((_, _, size)) => size != screen,
            None => true,
        };
        if need_new {
            if let Some((tex, fbo, _)) = self.snapshot.take() {
                unsafe {
                    gl.delete_framebuffer(fbo);
                    gl.delete_texture(tex);
                }
            }
            let tex = create_texture(gl, screen, false)?;
            let fbo = match attach_fbo(gl, tex) {
                Ok(fbo) => fbo,
                Err(e) => {
                    unsafe { gl.delete_texture(tex) };
                    return Err(e);
                }
            };
            self.snapshot = Some((tex, fbo, screen));
        }
        let Some((_, fbo, _)) = self.snapshot else {
            return Ok(());
        };
        let saved = SavedState::capture(gl);
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read_fb);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(fbo));
            gl.blit_framebuffer(
                0,
                0,
                screen[0] as i32,
                screen[1] as i32,
                0,
                0,
                screen[0] as i32,
                screen[1] as i32,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, saved.draw_fb);
        }
        saved.restore(gl);
        Ok(())
    }

    /// 把整窗快照原样贴回 framebuffer（不模糊）。
    fn blit_snapshot(&mut self, gl: &glow::Context, screen: [u32; 2]) -> Result<(), String> {
        let Some((tex, _, size)) = self.snapshot else {
            return Ok(());
        };
        if size != screen {
            return Ok(());
        }
        let saved = SavedState::capture(gl);
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.disable(glow::DEPTH_TEST);
            gl.use_program(Some(self.snap_program));
            gl.bind_vertex_array(Some(self.vao));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            if let Some(loc) = gl.get_uniform_location(self.snap_program, "u_src") {
                gl.uniform_1_i32(Some(&loc), 0);
            }
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
        saved.restore(gl);
        Ok(())
    }

    /// ppp / screen 来自 egui::PaintCallbackInfo；rect 是逻辑点。
    fn draw(&mut self, args: DrawArgs<'_>) -> Result<(), String> {
        let DrawArgs {
            gl,
            ppp,
            screen,
            rect,
            corners,
            blur_radius,
            tint,
            cov_top,
            cov_bottom,
        } = args;
        let screen_w = screen[0] as i32;
        let screen_h = screen[1] as i32;
        if screen_w <= 1 || screen_h <= 1 {
            return Ok(());
        }
        // 逻辑点 → 物理像素，并夹到屏幕内（贴边 / 滚出屏幕时不画屏幕外的部分）。
        let left = (rect.left() * ppp).round() as i32;
        let top = (rect.top() * ppp).round() as i32;
        let right = (rect.right() * ppp).round() as i32;
        let bottom = (rect.bottom() * ppp).round() as i32;
        if right <= 0 || bottom <= 0 || left >= screen_w || top >= screen_h {
            return Ok(());
        }
        let left = left.clamp(0, screen_w - 1);
        let top = top.clamp(0, screen_h - 1);
        let right = right.clamp(left + 1, screen_w);
        let bottom = bottom.clamp(top + 1, screen_h);
        let width = (right - left) as u32;
        let height = (bottom - top) as u32;
        if width < 2 || height < 2 {
            return Ok(());
        }

        // 圆角半径（物理像素）。模糊在圆角形状内部做加权归一化，形状外的角方块不参与计算，
        // 所以抓取源保持完整矩形、不做内缩（内缩再把 uv 钳到内框会在每个角摊出一块方形
        // 错色的区域）。
        let radius_px = [
            (corners.nw as f32 * ppp).max(0.0),
            (corners.ne as f32 * ppp).max(0.0),
            (corners.sw as f32 * ppp).max(0.0),
            (corners.se as f32 * ppp).max(0.0),
        ];

        // 物理像素半径按 DPI 连续解析（这是与旧后端最大的差别：不再量化到 2^N）。
        let half_w = (width + 1) / 2;
        let half_h = (height + 1) / 2;
        let (sigma_half, taps) = blur_kernel(blur_radius, ppp, width);

        // 尺寸相关的纹理按尺寸缓存：页头 / 输入条这类不同高度的矩形交替绘制时，
        // 不再每帧 destroy + create（同一尺寸跨帧直接复用）。
        let key = [width, height];
        let mut index = match self.slots.iter().position(|slot| slot.size == key) {
            Some(index) => index,
            None => {
                let created = match Slots::new(gl, key, self.float_rt) {
                    Ok(slots) => slots,
                    Err(_) if self.float_rt => {
                        // 显卡不支持 RGBA16F 渲染：退回 RGBA8，模糊仍在 linear 空间算。
                        self.float_rt = false;
                        Slots::new(gl, key, false).map_err(|e| format!("抓取纹理创建失败: {e}"))?
                    }
                    Err(e) => return Err(format!("抓取纹理创建失败: {e}")),
                };
                if self.slots.len() >= MAX_SLOTS {
                    if let Some(oldest) = self.slots.first() {
                        oldest.destroy(gl);
                    }
                    self.slots.remove(0);
                }
                self.slots.push(created);
                self.slots.len() - 1
            }
        };
        // 最近使用的挪到末尾：超出 MAX_SLOTS 时先淘汰最久没用的。
        if index + 1 != self.slots.len() {
            let slot = self.slots.remove(index);
            self.slots.push(slot);
            index = self.slots.len() - 1;
        }
        let slot = &self.slots[index];

        let saved = SavedState::capture(gl);
        let band = Band {
            left,
            top,
            width,
            height,
            half_w,
            half_h,
            radius_px,
            sigma_half,
            taps,
            tint,
            cov_top,
            cov_bottom,
            screen,
        };
        let result = self.run(gl, &band, saved.draw_fb, slot);
        saved.restore(gl);
        result
    }

    /// 抓取 → 横向高斯（同时降采样）→ 纵向高斯 → 合成。
    fn run(
        &self,
        gl: &glow::Context,
        band: &Band,
        read_fb: Option<glow::Framebuffer>,
        slots: &Slots,
    ) -> Result<(), String> {
        let screen_h = band.screen[1] as i32;
        // GL 原点在左下：抓取区域的左下角 y。
        let origin_y = screen_h - band.top - band.height as i32;
        let src_x = band.left;

        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.disable(glow::DEPTH_TEST);
            gl.active_texture(glow::TEXTURE0);

            // 1) 抓取背景
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read_fb);
            if self.samples > 0 {
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(slots.src_fbo));
                gl.blit_framebuffer(
                    src_x,
                    origin_y,
                    src_x + band.width as i32,
                    origin_y + band.height as i32,
                    0,
                    0,
                    band.width as i32,
                    band.height as i32,
                    glow::COLOR_BUFFER_BIT,
                    glow::NEAREST,
                );
            } else {
                gl.bind_texture(glow::TEXTURE_2D, Some(slots.src));
                gl.copy_tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    src_x,
                    origin_y,
                    band.width as i32,
                    band.height as i32,
                );
            }

            // 2) 横向高斯（源是全分辨率，输出降到半分辨率）
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(slots.half_a.fbo));
            gl.viewport(0, 0, band.half_w as i32, band.half_h as i32);
            gl.use_program(Some(self.blur));
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_texture(glow::TEXTURE_2D, Some(slots.src));
            uniform_i32(gl, self.blur, "u_src", 0);
            uniform_i32(gl, self.blur, "u_taps", band.taps);
            uniform_i32(gl, self.blur, "u_decode", 1);
            uniform_f32(gl, self.blur, "u_sigma", band.sigma_half);
            uniform_vec2(
                gl,
                self.blur,
                "u_shape",
                band.width as f32,
                band.height as f32,
            );
            uniform_vec4(
                gl,
                self.blur,
                "u_radius",
                band.radius_px[0],
                band.radius_px[1],
                band.radius_px[2],
                band.radius_px[3],
            );
            uniform_vec2(gl, self.blur, "u_step", 2.0 / band.width as f32, 0.0);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // 3) 纵向高斯
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(slots.half_b.fbo));
            gl.viewport(0, 0, band.half_w as i32, band.half_h as i32);
            gl.bind_texture(glow::TEXTURE_2D, Some(slots.half_a.tex));
            uniform_i32(gl, self.blur, "u_decode", 0);
            uniform_vec2(gl, self.blur, "u_step", 0.0, 1.0 / band.half_h as f32);
            uniform_vec2(
                gl,
                self.blur,
                "u_shape",
                band.width as f32,
                band.height as f32,
            );
            uniform_vec4(
                gl,
                self.blur,
                "u_radius",
                band.radius_px[0],
                band.radius_px[1],
                band.radius_px[2],
                band.radius_px[3],
            );
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // 4) 合成：cover 整个 framebuffer（AA 边 + 纵向渐隐都由着色器生成）
            gl.bind_framebuffer(glow::FRAMEBUFFER, read_fb);
            gl.viewport(0, 0, band.screen[0] as i32, band.screen[1] as i32);
            gl.enable(glow::BLEND);
            gl.blend_func_separate(
                glow::ONE,
                glow::ONE_MINUS_SRC_ALPHA,
                glow::ONE,
                glow::ONE_MINUS_SRC_ALPHA,
            );
            gl.use_program(Some(self.composite));
            gl.bind_texture(glow::TEXTURE_2D, Some(slots.half_b.tex));
            uniform_i32(gl, self.composite, "u_src", 0);
            uniform_vec2(
                gl,
                self.composite,
                "u_origin",
                band.left as f32,
                (screen_h - band.top - band.height as i32) as f32,
            );
            uniform_vec2(
                gl,
                self.composite,
                "u_size",
                band.width as f32,
                band.height as f32,
            );
            uniform_vec4(
                gl,
                self.composite,
                "u_tint",
                band.tint[0] as f32 / 255.0,
                band.tint[1] as f32 / 255.0,
                band.tint[2] as f32 / 255.0,
                band.tint[3] as f32 / 255.0,
            );
            uniform_vec4(
                gl,
                self.composite,
                "u_radius",
                band.radius_px[0],
                band.radius_px[1],
                band.radius_px[2],
                band.radius_px[3],
            );
            uniform_f32(gl, self.composite, "u_cov_top", band.cov_top);
            uniform_f32(gl, self.composite, "u_cov_bottom", band.cov_bottom);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
        Ok(())
    }
}

// ── GL 小工具 ─────────────────────────────────────────────

fn compile_program(gl: &glow::Context, frag_body: &str) -> Result<glow::Program, String> {
    // 先按桌面 GL 3.3 编译；失败再按 GLES 3.0（少见的 GLES / ANGLE 环境）重试。
    let mut last = String::new();
    for header in [
        "#version 330 core\n",
        "#version 300 es\nprecision highp float;\nprecision highp int;\n",
    ] {
        let vert = compile_shader(gl, glow::VERTEX_SHADER, header, VERT_BODY);
        let frag = compile_shader(gl, glow::FRAGMENT_SHADER, header, frag_body);
        let (vert, frag) = match (vert, frag) {
            (Ok(v), Ok(f)) => (v, f),
            (v, f) => {
                if let Ok(v) = v {
                    unsafe { gl.delete_shader(v) };
                }
                if let Ok(f) = f {
                    unsafe { gl.delete_shader(f) };
                }
                last = "shader 编译失败".to_owned();
                continue;
            }
        };
        let program = unsafe { gl.create_program() }.map_err(|e| format!("program: {e}"))?;
        let linked = unsafe {
            gl.attach_shader(program, vert);
            gl.attach_shader(program, frag);
            gl.link_program(program);
            let ok = gl.get_program_link_status(program);
            let log = if ok {
                String::new()
            } else {
                gl.get_program_info_log(program)
            };
            gl.detach_shader(program, vert);
            gl.detach_shader(program, frag);
            gl.delete_shader(vert);
            gl.delete_shader(frag);
            (ok, log)
        };
        if linked.0 {
            return Ok(program);
        }
        last = linked.1;
        unsafe { gl.delete_program(program) };
    }
    Err(last)
}

fn compile_shader(
    gl: &glow::Context,
    kind: u32,
    header: &str,
    body: &str,
) -> Result<glow::Shader, String> {
    unsafe {
        let shader = gl.create_shader(kind).map_err(|e| format!("shader: {e}"))?;
        gl.shader_source(shader, &format!("{header}{body}"));
        gl.compile_shader(shader);
        if gl.get_shader_compile_status(shader) {
            Ok(shader)
        } else {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            Err(log)
        }
    }
}

fn create_texture(
    gl: &glow::Context,
    size: [u32; 2],
    float_rt: bool,
) -> Result<glow::Texture, String> {
    let w = size[0].max(1) as i32;
    let h = size[1].max(1) as i32;
    unsafe {
        let tex = gl.create_texture().map_err(|e| format!("texture: {e}"))?;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        if float_rt {
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA16F as i32,
                w,
                h,
                0,
                glow::RGBA,
                glow::HALF_FLOAT,
                glow::PixelUnpackData::Slice(None),
            );
        } else {
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                w,
                h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
        }
        // 纹理过滤必须线性：合成时半分辨率底图要放大回全分辨率。
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MIN_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MAG_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_S,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_T,
            glow::CLAMP_TO_EDGE as i32,
        );
        Ok(tex)
    }
}

fn attach_fbo(gl: &glow::Context, tex: glow::Texture) -> Result<glow::Framebuffer, String> {
    unsafe {
        let fbo = gl
            .create_framebuffer()
            .map_err(|e| format!("framebuffer: {e}"))?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(tex),
            0,
        );
        let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        if status != glow::FRAMEBUFFER_COMPLETE {
            gl.delete_framebuffer(fbo);
            return Err(format!("framebuffer incomplete: 0x{status:X}"));
        }
        Ok(fbo)
    }
}

fn create_slot(gl: &glow::Context, size: [u32; 2], float_rt: bool) -> Result<Slot, String> {
    let tex = create_texture(gl, size, float_rt)?;
    match attach_fbo(gl, tex) {
        Ok(fbo) => Ok(Slot { tex, fbo }),
        Err(e) => {
            unsafe { gl.delete_texture(tex) };
            Err(e)
        }
    }
}

fn destroy_slot(gl: &glow::Context, slot: Slot) {
    unsafe {
        gl.delete_framebuffer(slot.fbo);
        gl.delete_texture(slot.tex);
    }
}

unsafe fn uniform_i32(gl: &glow::Context, program: glow::Program, name: &str, value: i32) {
    if let Some(loc) = gl.get_uniform_location(program, name) {
        gl.uniform_1_i32(Some(&loc), value);
    }
}

unsafe fn uniform_f32(gl: &glow::Context, program: glow::Program, name: &str, value: f32) {
    if let Some(loc) = gl.get_uniform_location(program, name) {
        gl.uniform_1_f32(Some(&loc), value);
    }
}

unsafe fn uniform_vec2(gl: &glow::Context, program: glow::Program, name: &str, x: f32, y: f32) {
    if let Some(loc) = gl.get_uniform_location(program, name) {
        gl.uniform_2_f32(Some(&loc), x, y);
    }
}

unsafe fn uniform_vec4(
    gl: &glow::Context,
    program: glow::Program,
    name: &str,
    x: f32,
    y: f32,
    z: f32,
    w: f32,
) {
    if let Some(loc) = gl.get_uniform_location(program, name) {
        gl.uniform_4_f32(Some(&loc), x, y, z, w);
    }
}

/// 本渲染器改动的全部 GL 状态：进入前读一遍，结束后原样写回。
/// egui 在 callback 前后都按自己的缓存重绑，但状态被我们改脏会直接影响后续 primitive。
struct SavedState {
    draw_fb: Option<glow::Framebuffer>,
    read_fb: Option<glow::Framebuffer>,
    viewport: [i32; 4],
    scissor_box: [i32; 4],
    scissor: bool,
    blend: bool,
    depth: bool,
    blend_src_rgb: i32,
    blend_dst_rgb: i32,
    blend_src_a: i32,
    blend_dst_a: i32,
    blend_eq_rgb: i32,
    blend_eq_a: i32,
    active_texture: i32,
    tex_2d_unit0: Option<glow::Texture>,
    program: Option<glow::Program>,
    vao: Option<glow::VertexArray>,
}

impl SavedState {
    fn capture(gl: &glow::Context) -> Self {
        unsafe {
            let mut viewport = [0_i32; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport);
            let mut scissor_box = [0_i32; 4];
            gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut scissor_box);
            let active_texture = gl.get_parameter_i32(glow::ACTIVE_TEXTURE);
            gl.active_texture(glow::TEXTURE0);
            let tex_2d_unit0 = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
            gl.active_texture(active_texture as u32);
            Self {
                draw_fb: gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING),
                read_fb: gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING),
                viewport,
                scissor_box,
                scissor: gl.is_enabled(glow::SCISSOR_TEST),
                blend: gl.is_enabled(glow::BLEND),
                depth: gl.is_enabled(glow::DEPTH_TEST),
                blend_src_rgb: gl.get_parameter_i32(glow::BLEND_SRC_RGB),
                blend_dst_rgb: gl.get_parameter_i32(glow::BLEND_DST_RGB),
                blend_src_a: gl.get_parameter_i32(glow::BLEND_SRC_ALPHA),
                blend_dst_a: gl.get_parameter_i32(glow::BLEND_DST_ALPHA),
                blend_eq_rgb: gl.get_parameter_i32(glow::BLEND_EQUATION_RGB),
                blend_eq_a: gl.get_parameter_i32(glow::BLEND_EQUATION_ALPHA),
                active_texture,
                tex_2d_unit0,
                program: gl.get_parameter_program(glow::CURRENT_PROGRAM),
                vao: gl.get_parameter_vertex_array(glow::VERTEX_ARRAY_BINDING),
            }
        }
    }

    fn restore(&self, gl: &glow::Context) {
        unsafe {
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, self.draw_fb);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, self.read_fb);
            gl.viewport(
                self.viewport[0],
                self.viewport[1],
                self.viewport[2],
                self.viewport[3],
            );
            gl.scissor(
                self.scissor_box[0],
                self.scissor_box[1],
                self.scissor_box[2],
                self.scissor_box[3],
            );
            set_enabled(gl, glow::SCISSOR_TEST, self.scissor);
            set_enabled(gl, glow::BLEND, self.blend);
            set_enabled(gl, glow::DEPTH_TEST, self.depth);
            gl.blend_func_separate(
                self.blend_src_rgb as u32,
                self.blend_dst_rgb as u32,
                self.blend_src_a as u32,
                self.blend_dst_a as u32,
            );
            gl.blend_equation_separate(self.blend_eq_rgb as u32, self.blend_eq_a as u32);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, self.tex_2d_unit0);
            gl.active_texture(self.active_texture as u32);
            gl.use_program(self.program);
            gl.bind_vertex_array(self.vao);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::blur_kernel;

    /// 同一个逻辑半径在不同 DPI 下应当得到几乎相同的「看起来的半径」（pt）。
    ///
    /// 旧后端的 dual-Kawase 会把物理半径量化到 2^N，100% 与 200% 之间能差近两倍；
    /// 这里要求 1.0 / 1.25 / 1.5 / 1.75 / 2.0 之间的偏差不超过 10%。
    #[test]
    fn blur_radius_is_dpi_independent_in_points() {
        let src_w = 2200;
        for blur_pt in [8.0_f32, 16.0, 24.0, 32.0] {
            let mut apparent = Vec::new();
            for ppp in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
                let (sigma_half, taps) = blur_kernel(blur_pt, ppp, src_w);
                // 半分辨率下每个 tap 走 2 个物理像素；3 sigma 截断 → 半径 ≈ taps × 2 px。
                let fine = src_w as f32 / ((src_w + 1) / 2) as f32;
                let radius_phys = taps as f32 * 2.0 * fine;
                let _ = sigma_half;
                apparent.push(radius_phys / ppp);
            }
            let min = apparent.iter().cloned().fold(f32::INFINITY, f32::min);
            let max = apparent.iter().cloned().fold(0.0, f32::max);
            assert!(
                (max - min) / max < 0.10,
                "blur_pt={blur_pt} 在 100%~200% 之间观感半径差太多：{apparent:?}"
            );
        }
    }

    #[test]
    fn blur_kernel_clamps_taps_and_handles_zero() {
        let (_, taps) = blur_kernel(24.0, 1.5, 2000);
        assert!(taps >= 1);
        let (_, taps) = blur_kernel(200.0, 2.0, 2000);
        assert_eq!(taps, 40);
        let (sigma, taps) = blur_kernel(0.0, 1.0, 2000);
        assert!(sigma >= 0.35 && taps >= 1);
    }
}

fn set_enabled(gl: &glow::Context, capability: u32, enabled: bool) {
    unsafe {
        if enabled {
            gl.enable(capability);
        } else {
            gl.disable(capability);
        }
    }
}
