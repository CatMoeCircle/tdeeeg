//! 手机底部导航的液态玻璃：真实背景抓帧、分离式模糊与圆角透镜合成。
//!
//! 只服务底栏，不替换 Frost：Frost 负责页头/渐隐等大面积毛玻璃，这里的一帧只处理
//! 胶囊周围一小块（约 100pt 高），抓取后降采样做两次高斯，再按圆角 SDF 合成：
//! - 外栏：regular 厚玻璃（低通、提高饱和度与亮度、主题膜色、边缘内折、细高光）；
//! - 选中透镜：同一张背景上的更强弯折 + 轻微色散，叠加品牌浅膜；
//! - 折射采样沿外法线的反方向，只发生在边缘厚度内；内部保持模糊背景。
//!
//! 契约：只在 egui_glow 的 paint callback 里碰 GL；GL 对象在首次成功绘制时创建，
//! App::on_exit 释放。着色器沿用 Frost 的 GL 3.3 → GLES 3.0 双尝试；创建失败只记一次
//! 日志并永久禁用，由底栏回退到主题玻璃面，不 panic。绘制后恢复 egui 的 GL 状态。
//!
//! 方向参考：Apple HIG 的 Liquid Glass 功能层与 regular 可读性；Kyant0 的
//! AndroidLiquidGlass（Backdrop 的 blur + lens + dispersion）。这里是独立实现，
//! 不包含其代码；算法与颜色按本项目的 60pt 胶囊和主题体系重新取值。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Color32, Rect};
use egui_glow::CallbackFn;
use glow::HasContext;

use super::frost;

/// 抓取带在胶囊四周的外扩（逻辑点）：覆盖最大折射位移和模糊采样半径。
const BAND_PAD_PT: f32 = 24.0;
/// 背景低通半径（逻辑点）：与 Kyant0 示例的 8dp 同级，避免糊成一片。
const BLUR_PT: f32 = 8.0;
/// 分离式高斯单侧 taps 上限；底栏很小，不需要 Frost 的 40。
const MAX_TAPS: i32 = 32;

/// 页面层从 ctx 取渲染器句柄的 key（App 每帧放入 clone，类似 Frost）。
pub fn handle_id() -> egui::Id {
    egui::Id::unique("tdeeeg_bottom_nav_glass_handle")
}

/// 当前上下文是否有可用的底栏玻璃渲染器；底栏底部渐隐据此让出真实的滚动内容。
pub fn available_in_ctx(ctx: &egui::Context) -> bool {
    ctx.data(|d| {
        d.get_temp::<BottomNavGlass>(handle_id())
            .is_some_and(|glass| glass.available())
    })
}

/// 底栏液态玻璃渲染器。clone 共享同一个 GL 资源槽；App 持有一份负责销毁。
#[derive(Clone)]
pub struct BottomNavGlass {
    gpu: Arc<Mutex<Option<Gpu>>>,
    disabled: Arc<AtomicBool>,
    logged: Arc<AtomicBool>,
}

impl Default for BottomNavGlass {
    fn default() -> Self {
        Self::new()
    }
}

/// 一帧底栏的材质参数（几何在逻辑点；颜色为 straight alpha）。
#[derive(Clone, Copy)]
pub struct NavGlassPaint {
    pub bar: Rect,
    /// 按压圆泡的当前几何（随 press 胀大，可越过外栏上下沿）。
    pub lens: Rect,
    /// egui 实际允许绘制的区域（不能越过内容卡片 / 屏幕）。
    pub clip: Rect,
    pub bar_radius: f32,
    pub lens_radius: f32,
    pub tint: Color32,
    /// 玻璃外投影颜色（只用 alpha；默认透明）。
    pub shadow: Color32,
    /// 圆泡里把经过的图标 / 标签染成的强调色（主题 brand）。
    pub accent: Color32,
    /// 按压强度 0..1.2：圆泡的折射、色散、内阴影与放大都按它渐入。
    pub press: f32,
    pub dark: bool,
    /// 圆泡快照里的头像矩形（逻辑点）；只用于保护头像不被墨色阈值染色。
    pub avatar: Option<Rect>,
}

impl BottomNavGlass {
    pub fn new() -> Self {
        Self {
            gpu: Arc::new(Mutex::new(None)),
            disabled: Arc::new(AtomicBool::new(false)),
            logged: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 渲染器是否仍可用；首次编译失败后下一帧起为 false。
    pub fn available(&self) -> bool {
        !self.disabled.load(Ordering::Relaxed)
    }

    /// 第一遍：外栏玻璃与静止选中胶囊的中性膜。必须在导航图标 / 标签之前提交，
    /// 抓到的才是页面背景而不是底栏自己。
    pub fn paint_bar(&self, ui: &egui::Ui, params: NavGlassPaint) -> bool {
        self.submit(ui, params, Pass::Bar)
    }

    /// 第三遍：按压圆泡。必须在导航内容与品牌色放大副本之后提交，抓帧才包含
    /// 底栏自己的图标与标签——参考录屏里气泡内的放大重影正是这样来的。
    pub fn paint_bubble(&self, ui: &egui::Ui, params: NavGlassPaint) -> bool {
        self.submit(ui, params, Pass::Bubble)
    }

    fn submit(&self, ui: &egui::Ui, params: NavGlassPaint, pass: Pass) -> bool {
        if !self.available() {
            return false;
        }
        let b = params.bar;
        let l = params.lens;
        let finite = b.width().is_finite()
            && b.height().is_finite()
            && b.width() > 8.0
            && b.height() > 8.0
            && l.width().is_finite()
            && l.height().is_finite()
            && l.width() > 2.0
            && l.height() > 2.0;
        if !finite || params.bar_radius <= 0.0 || params.lens_radius <= 0.0 {
            return false;
        }
        // 两个阶段共用同一个抓取带：尺寸跨帧稳定，GL 目标纹理不用每帧重建；
        // 24pt 外扩也足以罩住按压缩放后的圆泡（它只比外栏高约 6pt）。
        let band = b.expand(BAND_PAD_PT).intersect(params.clip);
        if band.width() < 2.0 || band.height() < 2.0 {
            return false;
        }
        let ctx = ui.ctx().clone();
        let gpu = Arc::clone(&self.gpu);
        let disabled = Arc::clone(&self.disabled);
        let logged = Arc::clone(&self.logged);
        let tint = params.tint.to_srgba_unmultiplied();
        let accent = params.accent.to_srgba_unmultiplied();
        let shadow = params.shadow.to_srgba_unmultiplied();
        let press = params.press.clamp(0.0, 1.2);
        let dark = params.dark;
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
                            eprintln!("[nav-glass] 液态玻璃不可用（{e}），回退主题玻璃面");
                        }
                        disabled.store(true, Ordering::Relaxed);
                        ctx.request_repaint();
                        return;
                    }
                }
            }
            let Some(gpu) = slot.as_mut() else {
                return;
            };
            let args = GlassArgs {
                bar: b,
                lens: l,
                band,
                // 合成用全屏三角形写整屏，裁剪范围必须是抓取带本身，不能是整个 ui
                // 的 clip（否则会把带边缘的像素钳到整块 clip 上）。
                clip: band,
                bar_radius: params.bar_radius,
                lens_radius: params.lens_radius,
                tint,
                accent,
                shadow,
                press,
                dark,
                avatar: params.avatar,
                pass,
            };
            if let Err(e) = gpu.draw(gl, &args, info.screen_size_px, info.pixels_per_point) {
                if !logged.swap(true, Ordering::Relaxed) {
                    eprintln!("[nav-glass] 合成失败（{e}），回退主题玻璃面");
                }
                disabled.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            }
        });
        ui.painter().add(egui::Shape::Callback(egui::PaintCallback {
            rect: band,
            callback: Arc::new(callback),
        }));
        true
    }

    /// 释放 GL 资源；由 App::on_exit 在上下文仍 current 时调用。
    pub fn destroy(&self, gl: &glow::Context) {
        if let Ok(mut slot) = self.gpu.lock() {
            if let Some(gpu) = slot.as_mut() {
                gpu.destroy(gl);
            }
            *slot = None;
        }
    }
}

/// 同一次底栏绘制里的两个玻璃阶段：外栏（含静止选中膜）与按压圆泡。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    Bar,
    Bubble,
}

/// 一帧抓取与合成的不可变参数。
struct GlassArgs {
    bar: Rect,
    lens: Rect,
    band: Rect,
    clip: Rect,
    bar_radius: f32,
    lens_radius: f32,
    tint: [u8; 4],
    accent: [u8; 4],
    shadow: [u8; 4],
    press: f32,
    dark: bool,
    avatar: Option<Rect>,
    pass: Pass,
}

struct Gpu {
    vao: glow::VertexArray,
    blur: glow::Program,
    composite: glow::Program,
    float_rt: bool,
    samples: i32,
    targets: Option<Targets>,
}

#[derive(Clone, Copy)]
struct Slot {
    tex: glow::Texture,
    fbo: glow::Framebuffer,
}

struct Targets {
    size: [u32; 2],
    src: glow::Texture,
    src_fbo: glow::Framebuffer,
    half_a: Slot,
    half_b: Slot,
}

impl Targets {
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
        let half_a = match create_slot(gl, half, float_rt) {
            Ok(slot) => slot,
            Err(e) => {
                unsafe {
                    gl.delete_framebuffer(src_fbo);
                    gl.delete_texture(src);
                }
                return Err(e);
            }
        };
        let half_b = match create_slot(gl, half, float_rt) {
            Ok(slot) => slot,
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
            size,
            src,
            src_fbo,
            half_a,
            half_b,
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

impl Gpu {
    fn new(gl: &glow::Context) -> Result<Self, String> {
        let blur = frost::compile_program(gl, BLUR_FRAG)?;
        let composite = match frost::compile_program(gl, GLASS_FRAG) {
            Ok(program) => program,
            Err(e) => {
                unsafe { gl.delete_program(blur) };
                return Err(e);
            }
        };
        let vao = match unsafe { gl.create_vertex_array() } {
            Ok(vao) => vao,
            Err(e) => {
                unsafe {
                    gl.delete_program(blur);
                    gl.delete_program(composite);
                }
                return Err(format!("VAO: {e}"));
            }
        };
        let samples = unsafe { gl.get_parameter_i32(glow::SAMPLES) };
        Ok(Self {
            vao,
            blur,
            composite,
            float_rt: true,
            samples,
            targets: None,
        })
    }

    fn destroy(&mut self, gl: &glow::Context) {
        if let Some(targets) = self.targets.take() {
            targets.destroy(gl);
        }
        unsafe {
            gl.delete_program(self.blur);
            gl.delete_program(self.composite);
            gl.delete_vertex_array(self.vao);
        }
    }

    fn ensure_targets(&mut self, gl: &glow::Context, size: [u32; 2]) -> Result<(), String> {
        if self.targets.as_ref().is_some_and(|t| t.size == size) {
            return Ok(());
        }
        if let Some(old) = self.targets.take() {
            old.destroy(gl);
        }
        let first = Targets::new(gl, size, self.float_rt);
        let targets = match first {
            Ok(targets) => targets,
            Err(_) if self.float_rt => {
                self.float_rt = false;
                Targets::new(gl, size, false)?
            }
            Err(e) => return Err(e),
        };
        self.targets = Some(targets);
        Ok(())
    }

    /// 抓取 → 横向高斯 → 纵向高斯 → 外栏合成 → 选中透镜合成。
    fn draw(
        &mut self,
        gl: &glow::Context,
        args: &GlassArgs,
        screen: [u32; 2],
        ppp: f32,
    ) -> Result<(), String> {
        if screen[0] < 2 || screen[1] < 2 || !ppp.is_finite() || ppp <= 0.0 {
            return Ok(());
        }
        let screen_w = screen[0] as i32;
        let screen_h = screen[1] as i32;
        let band = args.band;
        let left = (band.left() * ppp).floor() as i32;
        let top = (band.top() * ppp).floor() as i32;
        let right = (band.right() * ppp).ceil() as i32;
        let bottom = (band.bottom() * ppp).ceil() as i32;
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
        // 先保存再创建缓存目标：ensure_targets 会绑定自己的 FBO，若之后才读
        // DRAW_FRAMEBUFFER_BINDING，第一帧就会把 egui 的 framebuffer 当成离屏目标。
        let saved = SavedState::capture(gl);
        // ensure_targets 会创建并绑定纹理；先切回 TEXTURE0，保存的状态里包含它的绑定。
        unsafe { gl.active_texture(glow::TEXTURE0) };
        let result = match self.ensure_targets(gl, [width, height]) {
            Ok(()) => match self.targets.as_ref() {
                Some(targets) => self.run(RunArgs {
                    gl,
                    args,
                    ppp,
                    screen,
                    left,
                    top,
                    width,
                    height,
                    draw_fb: saved.draw_fb,
                    read_fb: saved.read_fb,
                    targets,
                }),
                None => Ok(()),
            },
            Err(e) => Err(e),
        };
        saved.restore(gl);
        result
    }

    fn run(&self, a: RunArgs<'_>) -> Result<(), String> {
        let RunArgs {
            gl,
            args,
            ppp,
            screen,
            left,
            top,
            width,
            height,
            draw_fb,
            read_fb,
            targets,
        } = a;
        let screen_h = screen[1] as i32;
        let band_gl_y = screen_h - top - height as i32;
        let half_w = (width + 1) / 2;
        let half_h = (height + 1) / 2;
        let (sigma_half, taps) = blur_kernel(BLUR_PT, ppp, width);
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.disable(glow::DEPTH_TEST);
            gl.active_texture(glow::TEXTURE0);
            // 1) 抓取胶囊及周边：MSAA 时 blit-resolve，否则直接 copy。
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read_fb);
            if self.samples > 0 {
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(targets.src_fbo));
                gl.blit_framebuffer(
                    left,
                    band_gl_y,
                    left + width as i32,
                    band_gl_y + height as i32,
                    0,
                    0,
                    width as i32,
                    height as i32,
                    glow::COLOR_BUFFER_BIT,
                    glow::NEAREST,
                );
            } else {
                gl.bind_framebuffer(glow::FRAMEBUFFER, read_fb);
                gl.bind_texture(glow::TEXTURE_2D, Some(targets.src));
                gl.copy_tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    left,
                    band_gl_y,
                    width as i32,
                    height as i32,
                );
            }
            // 2) 横向高斯（gamma 源 → linear，半分辨率）。
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(targets.half_a.fbo));
            gl.viewport(0, 0, half_w as i32, half_h as i32);
            gl.use_program(Some(self.blur));
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_texture(glow::TEXTURE_2D, Some(targets.src));
            set_i32(gl, self.blur, "u_src", 0);
            set_i32(gl, self.blur, "u_taps", taps);
            set_i32(gl, self.blur, "u_decode", 1);
            set_f32(gl, self.blur, "u_sigma", sigma_half);
            set_vec2(gl, self.blur, "u_step", 2.0 / width as f32, 0.0);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            // 3) 纵向高斯（linear → linear）。
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(targets.half_b.fbo));
            gl.bind_texture(glow::TEXTURE_2D, Some(targets.half_a.tex));
            set_i32(gl, self.blur, "u_decode", 0);
            set_vec2(gl, self.blur, "u_step", 0.0, 1.0 / half_h as f32);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            // 4) 合成：全屏三角形，覆盖原 framebuffer 的底栏区域。
            gl.bind_framebuffer(glow::FRAMEBUFFER, draw_fb);
            gl.viewport(0, 0, screen[0] as i32, screen[1] as i32);
            gl.enable(glow::BLEND);
            gl.blend_func_separate(
                glow::ONE,
                glow::ONE_MINUS_SRC_ALPHA,
                glow::ONE,
                glow::ONE_MINUS_SRC_ALPHA,
            );
            gl.use_program(Some(self.composite));
            gl.bind_vertex_array(Some(self.vao));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(targets.src));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(targets.half_b.tex));
            set_i32(gl, self.composite, "u_src", 0);
            set_i32(gl, self.composite, "u_blur", 1);
            set_vec2(
                gl,
                self.composite,
                "u_band_origin",
                left as f32,
                band_gl_y as f32,
            );
            set_vec2(
                gl,
                self.composite,
                "u_band_size",
                width as f32,
                height as f32,
            );
            set_vec2(
                gl,
                self.composite,
                "u_clip_origin",
                args.clip.left() * ppp,
                screen_h as f32 - args.clip.bottom() * ppp,
            );
            set_vec2(
                gl,
                self.composite,
                "u_clip_size",
                args.clip.width() * ppp,
                args.clip.height() * ppp,
            );
            set_f32(gl, self.composite, "u_ppp", ppp);
            set_vec4(
                gl,
                self.composite,
                "u_accent",
                args.accent[0] as f32 / 255.0,
                args.accent[1] as f32 / 255.0,
                args.accent[2] as f32 / 255.0,
                1.0,
            );
            set_f32(
                gl,
                self.composite,
                "u_dark",
                if args.dark { 1.0 } else { 0.0 },
            );
            let rect_of = |r: Rect| -> [f32; 4] {
                [
                    r.left() * ppp,
                    screen_h as f32 - r.bottom() * ppp,
                    r.width() * ppp,
                    r.height() * ppp,
                ]
            };
            let avatar_rect = args.avatar.map(rect_of).unwrap_or([0.0; 4]);
            set_vec4(
                gl,
                self.composite,
                "u_avatar",
                avatar_rect[0],
                avatar_rect[1],
                avatar_rect[2],
                avatar_rect[3],
            );
            let tint_to_f = |c: [u8; 4]| -> [f32; 4] {
                [
                    c[0] as f32 / 255.0,
                    c[1] as f32 / 255.0,
                    c[2] as f32 / 255.0,
                    c[3] as f32 / 255.0,
                ]
            };
            let draw_layer = |layer: &LayerDraw| {
                set_vec4(
                    gl,
                    self.composite,
                    "u_rect",
                    layer.rect[0],
                    layer.rect[1],
                    layer.rect[2],
                    layer.rect[3],
                );
                set_f32(gl, self.composite, "u_radius", layer.radius);
                set_vec4(
                    gl,
                    self.composite,
                    "u_tint",
                    layer.tint[0],
                    layer.tint[1],
                    layer.tint[2],
                    layer.tint[3],
                );
                set_f32(gl, self.composite, "u_refract_h", layer.refract_h);
                set_f32(gl, self.composite, "u_refract", layer.refract);
                set_f32(gl, self.composite, "u_dispersion", layer.dispersion);
                set_f32(gl, self.composite, "u_gain", layer.gain);
                set_f32(gl, self.composite, "u_saturation", layer.saturation);
                set_f32(gl, self.composite, "u_specular", layer.specular);
                set_f32(gl, self.composite, "u_opacity", layer.opacity);
                set_f32(gl, self.composite, "u_rim_dark", layer.rim_dark);
                set_f32(gl, self.composite, "u_inner_alpha", layer.inner_alpha);
                set_f32(gl, self.composite, "u_inner_radius", layer.inner_radius);
                set_f32(gl, self.composite, "u_depth_effect", layer.depth_effect);
                set_f32(gl, self.composite, "u_detail", layer.detail);
                set_f32(gl, self.composite, "u_zoom", layer.zoom);
                set_f32(gl, self.composite, "u_ink_tint", layer.ink_tint);
                set_f32(gl, self.composite, "u_shadow_alpha", layer.shadow_alpha);
                set_f32(gl, self.composite, "u_shadow_soft", layer.shadow_soft);
                set_f32(gl, self.composite, "u_shadow_dy", layer.shadow_dy);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
            };
            let (gain, saturation, specular, rim_dark, gain_press) = if args.dark {
                (1.035, 1.16, 0.30, 0.12, 0.05)
            } else {
                (1.055, 1.18, 0.42, 0.10, 0.07)
            };
            let shadow_alpha = args.shadow[3] as f32 / 255.0;
            match args.pass {
                Pass::Bar => {
                    // 外栏：参考 Kyant 的 lens(24dp, 24dp)。边缘按圆角 SDF 梯度弯折，
                    // 只有贴近边缘的一圈向内折，内部仍是均匀磨砂。
                    draw_layer(&LayerDraw {
                        rect: rect_of(args.bar),
                        radius: args.bar_radius * ppp,
                        tint: tint_to_f(args.tint),
                        refract_h: 24.0 * ppp,
                        refract: 22.0 * ppp,
                        dispersion: 0.0,
                        gain,
                        saturation,
                        specular,
                        opacity: 1.0,
                        rim_dark,
                        inner_alpha: 0.0,
                        inner_radius: 0.0,
                        depth_effect: 0.0,
                        // 外栏内部只走高斯模糊（regular 材质的可读性），只有贴边一圈
                        // 才混入原图细节；圆泡才需要清晰的放大副本。
                        detail: 0.0,
                        zoom: 1.0,
                        ink_tint: 0.0,
                        shadow_alpha,
                        shadow_soft: 8.0 * ppp,
                        shadow_dy: 3.5 * ppp,
                    });
                }
                Pass::Bubble => {
                    // 按压圆泡：lens(10dp·progress, 14dp·progress, chromaticAberration)。
                    // 采样向内折 → 边缘内容被放大；depthEffect 让中心附近也有轻微向内
                    // 的球形弯折，圆泡才像一整颗液滴，而不只是描了一圈粗边。
                    // 抓帧时底栏内容已画完，所以它放大的是自己的图标、标签与品牌副本。
                    let p = args.press.clamp(0.0, 1.2);
                    let ramp = ((p - 0.05) / 0.4).clamp(0.0, 1.0);
                    // 圆泡表面：参考 onDrawSurface 的黑 3%（深色主题用白 3%）。
                    let film = if args.dark { 1.0 } else { 0.0 };
                    draw_layer(&LayerDraw {
                        rect: rect_of(args.lens),
                        radius: args.lens_radius * ppp,
                        tint: [film, film, film, 0.03 * ramp],
                        refract_h: (12.0 + 4.0 * ramp) * ppp,
                        refract: (10.0 + 10.0 * ramp) * ppp,
                        dispersion: 1.0 * ramp,
                        gain: gain + gain_press * ramp,
                        saturation: saturation + 0.04 * ramp,
                        specular: 0.62 * ramp,
                        opacity: ramp,
                        rim_dark: 0.16 * ramp,
                        inner_alpha: 0.22 * ramp,
                        inner_radius: (4.0 + 6.0 * ramp) * ppp,
                        depth_effect: 0.35 * ramp,
                        detail: 1.0,
                        zoom: 1.0 + 0.20 * ramp,
                        ink_tint: ramp,
                        shadow_alpha: shadow_alpha * 0.72 * ramp,
                        shadow_soft: 8.0 * ppp,
                        shadow_dy: 3.0 * ppp,
                    });
                }
            }
            gl.active_texture(glow::TEXTURE0);
        }
        Ok(())
    }
}

struct LayerDraw {
    rect: [f32; 4],
    radius: f32,
    tint: [f32; 4],
    refract_h: f32,
    refract: f32,
    dispersion: f32,
    gain: f32,
    saturation: f32,
    specular: f32,
    opacity: f32,
    rim_dark: f32,
    inner_alpha: f32,
    inner_radius: f32,
    depth_effect: f32,
    detail: f32,
    zoom: f32,
    ink_tint: f32,
    shadow_alpha: f32,
    shadow_soft: f32,
    shadow_dy: f32,
}

struct RunArgs<'a> {
    gl: &'a glow::Context,
    args: &'a GlassArgs,
    ppp: f32,
    screen: [u32; 2],
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    draw_fb: Option<glow::Framebuffer>,
    read_fb: Option<glow::Framebuffer>,
    targets: &'a Targets,
}

/// 模糊核：与 Frost 同口径，逻辑半径连续换算到半分辨率 sigma。
fn blur_kernel(blur_points: f32, ppp: f32, src_w: u32) -> (f32, i32) {
    let radius_phys = (blur_points.max(0.0) * ppp).max(0.0);
    let sigma_full = (radius_phys / 3.0).max(0.35);
    let half_w = (src_w + 1) / 2;
    let sigma_half = (sigma_full * half_w as f32 / src_w as f32).max(0.35);
    let taps = (sigma_half * 3.0).ceil().clamp(1.0, MAX_TAPS as f32) as i32;
    (sigma_half, taps)
}

/// 全屏三角形；`v_uv` 来自 gl_VertexID（与 Frost 同款，无需 VBO）。
const BLUR_FRAG: &str = r#"
in vec2 v_uv;
out vec4 frag;
uniform sampler2D u_src;
uniform vec2 u_step;
uniform float u_sigma;
uniform int u_taps;
uniform int u_decode;
vec3 srgb_to_linear(vec3 c) {
    vec3 low = c / 12.92;
    vec3 high = pow((c + 0.055) / 1.055, vec3(2.4));
    return mix(high, low, vec3(lessThanEqual(c, vec3(0.04045))));
}
void main() {
    vec4 center = texture(u_src, v_uv);
    if (u_decode == 1) { center.rgb = srgb_to_linear(center.rgb); }
    vec4 sum = center;
    float wsum = 1.0;
    float s2 = max(2.0 * u_sigma * u_sigma, 1e-4);
    for (int i = 1; i <= u_taps; ++i) {
        float fi = float(i);
        float w = exp(-(fi * fi) / s2);
        vec2 uv_a = clamp(v_uv + u_step * fi, vec2(0.0), vec2(1.0));
        vec2 uv_b = clamp(v_uv - u_step * fi, vec2(0.0), vec2(1.0));
        vec4 a = texture(u_src, uv_a);
        vec4 b = texture(u_src, uv_b);
        if (u_decode == 1) {
            a.rgb = srgb_to_linear(a.rgb);
            b.rgb = srgb_to_linear(b.rgb);
        }
        sum += (a + b) * w;
        wsum += 2.0 * w;
    }
    frag = sum / wsum;
}
"#;

/// 圆角玻璃合成。折射几何照 Kyant 的圆角 SDF 梯度 + 深度效应（gradSdRoundedRect，
/// gradRadius = min(radius*1.5, halfSize)），色散用 7 个波长采样（红→紫），
/// 另外叠加主题膜、细高光、顶部内阴影与下缘暗边。全部是独立实现的重写。
const GLASS_FRAG: &str = r#"
in vec2 v_uv;
out vec4 frag;
uniform sampler2D u_src;
uniform sampler2D u_blur;
uniform vec2 u_band_origin;
uniform vec2 u_band_size;
uniform vec2 u_clip_origin;
uniform vec2 u_clip_size;
uniform vec4 u_rect;
uniform float u_radius;
uniform vec4 u_tint;
uniform float u_refract_h;
uniform float u_refract;
uniform float u_dispersion;
uniform float u_gain;
uniform float u_saturation;
uniform float u_specular;
uniform float u_opacity;
uniform float u_rim_dark;
uniform float u_inner_alpha;
uniform float u_inner_radius;
uniform float u_depth_effect;
uniform float u_detail;
uniform float u_zoom;
uniform float u_ink_tint;
uniform vec4 u_accent;
uniform float u_dark;
uniform float u_ppp;
uniform float u_shadow_alpha;
uniform float u_shadow_soft;
uniform float u_shadow_dy;
uniform vec4 u_avatar;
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
float sd_round_box(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + vec2(r);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2(0.0))) - r;
}
vec2 grad_sd_round_box(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + vec2(r);
    vec2 s = vec2(p.x < 0.0 ? -1.0 : 1.0, p.y < 0.0 ? -1.0 : 1.0);
    if (q.x > 0.0 || q.y > 0.0) { return s * normalize(max(q, vec2(0.0))); }
    float gx = step(q.y, q.x);
    return s * vec2(gx, 1.0 - gx);
}
vec2 sd_normal(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + vec2(r);
    vec2 s = vec2(p.x < 0.0 ? -1.0 : 1.0, p.y < 0.0 ? -1.0 : 1.0);
    if (q.x > 0.0 && q.y > 0.0) { return normalize(s * q); }
    if (q.x > q.y) { return vec2(s.x, 0.0); }
    return vec2(0.0, s.y);
}
vec2 band_uv(vec2 px) {
    return clamp((px - u_band_origin) / max(u_band_size, vec2(1.0)), vec2(0.0), vec2(1.0));
}
vec3 sharp_at(vec2 px) {
    return srgb_to_linear(texture(u_src, band_uv(px)).rgb);
}
vec3 blurred_at(vec2 px) {
    return texture(u_blur, band_uv(px)).rgb;
}
vec3 detail_at(vec2 px, float sharp_mix, vec2 center) {
    // 圆泡：以泡心为轴把快照放大 u_zoom 倍（参考的 pressScale 1.2）。
    vec2 at = center + (px - center) / max(u_zoom, 0.5);
    return mix(blurred_at(at), sharp_at(at), sharp_mix);
}
float avatar_mask_at(vec2 source_px) {
    if (u_avatar.z <= 0.0 || u_avatar.w <= 0.0) { return 0.0; }
    vec2 half_size = u_avatar.zw * 0.5;
    float radius = min(half_size.x, half_size.y);
    float d = length(source_px - (u_avatar.xy + half_size)) - radius;
    return 1.0 - smoothstep(-0.5, 0.5, d);
}
void main() {
    vec2 q = abs(gl_FragCoord.xy - (u_clip_origin + u_clip_size * 0.5)) - u_clip_size * 0.5;
    float clip_cov = clamp(0.5 - (length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0)), 0.0, 1.0);
    if (clip_cov <= 0.0) { frag = vec4(0.0); return; }
    vec2 half_size = u_rect.zw * 0.5;
    float rad = min(u_radius, min(half_size.x, half_size.y));
    vec2 p = gl_FragCoord.xy - (u_rect.xy + half_size);
    float sd = sd_round_box(p, half_size, rad);
    float cov = clamp(0.5 - sd, 0.0, 1.0);
    if (cov <= 0.0) {
        // 外投影只在玻璃之外画黑色，不把背景先糊一遍：投到玻璃矩形外的像素
        // 仍是透明的黑色，不会把页面内容变灰。
        float sd_sh = sd_round_box(p + vec2(0.0, u_shadow_dy), half_size, rad);
        float sa = (1.0 - smoothstep(-u_shadow_soft, u_shadow_soft, sd_sh)) * u_shadow_alpha * clip_cov;
        frag = vec4(0.0, 0.0, 0.0, sa);
        return;
    }
    float depth = max(-sd, 0.0);
    float h = max(u_refract_h, 1.0);
    float t = clamp(1.0 - depth / h, 0.0, 1.0);
    float edge = t * t * (3.0 - 2.0 * t);
    // 圆角 SDF 梯度指向外侧；深度效应把中心附近的法线也拉向径向，让整颗圆泡
    // 都有向内折的球面感，而不是只在最外一圈做窄边。
    float grad_radius = min(rad * 1.5, min(half_size.x, half_size.y));
    vec2 grad = grad_sd_round_box(p, half_size, grad_radius);
    grad = normalize(grad + u_depth_effect * normalize(p + vec2(1e-4, 1e-4)));
    float bend = (1.0 - sqrt(max(1.0 - t * t, 0.0))) * u_refract;
    vec2 offset = -grad * bend;
    // 贴近边缘时保留更多原始清晰度（细高光 / 边线），圆泡内大部分面积是清晰放大副本。
    float sharp_mix = clamp(u_detail + (1.0 - u_detail) * 0.55 * exp(-depth / max(u_ppp * 2.1, 0.01)), 0.0, 1.0);
    vec2 center = u_rect.xy + half_size;
    vec3 color;
    if (u_dispersion > 0.0) {
        // 色散随象限变号：同一颗气泡四个角的红蓝边错位方向不同，像真透镜。
        float intensity = u_dispersion * (p.x * p.y) / max(half_size.x * half_size.y, 1.0);
        vec2 dis = offset * intensity;
        color = vec3(0.0);
        vec3 s = detail_at(gl_FragCoord.xy + offset + dis, sharp_mix, center);
        color.r += s.r / 3.5;
        s = detail_at(gl_FragCoord.xy + offset + dis * (2.0 / 3.0), sharp_mix, center);
        color.r += s.r / 3.5; color.g += s.g / 7.0;
        s = detail_at(gl_FragCoord.xy + offset + dis * (1.0 / 3.0), sharp_mix, center);
        color.r += s.r / 3.5; color.g += s.g / 3.5;
        s = detail_at(gl_FragCoord.xy + offset, sharp_mix, center);
        color.g += s.g / 3.5;
        s = detail_at(gl_FragCoord.xy + offset - dis * (1.0 / 3.0), sharp_mix, center);
        color.g += s.g / 3.5; color.b += s.b / 3.0;
        s = detail_at(gl_FragCoord.xy + offset - dis * (2.0 / 3.0), sharp_mix, center);
        color.b += s.b / 3.0;
        s = detail_at(gl_FragCoord.xy + offset - dis, sharp_mix, center);
        color.r += s.r / 7.0; color.b += s.b / 3.0;
    } else {
        color = detail_at(gl_FragCoord.xy + offset, sharp_mix, center);
    }
    vec2 source_px = center + (gl_FragCoord.xy + offset - center) / max(u_zoom, 0.5);
    float avatar_mask = avatar_mask_at(source_px);
    float luma = dot(color, vec3(0.2126, 0.7152, 0.0722));
    // 圆泡内只把「墨色」像素（图标 / 标签）染成主题强调色：浅色主题取暗像素，
    // 深色主题取亮像素；泡面的浅底 / 深底不动，否则整个圆泡会糊成一片蓝。
    if (u_ink_tint > 0.0) {
        float ink_mask = mix(1.0 - smoothstep(0.18, 0.55, luma), smoothstep(0.30, 0.72, luma), u_dark);
        ink_mask *= 1.0 - avatar_mask;
        vec3 accent_lin = srgb_to_linear(u_accent.rgb);
        color = mix(color, accent_lin, u_ink_tint * ink_mask);
    }
    float saturation = mix(1.0, u_saturation, edge);
    float gain = mix(1.0, u_gain, edge);
    color = mix(vec3(luma), color, saturation) * gain;
    vec3 tint = srgb_to_linear(u_tint.rgb);
    color = mix(color, tint, u_tint.a * edge);
    vec2 n = sd_normal(p, half_size, rad);
    vec3 light_dir = normalize(vec3(-0.42, 0.9, 0.25));
    float facing = max(dot(n, light_dir.xy), 0.0);
    float top_edge = exp(-depth / max(u_ppp * 1.25, 0.01));
    float sheen = u_specular * (0.16 + 0.84 * pow(facing, 2.0)) * top_edge;
    color += vec3(sheen);
    // 顶部内阴影：从顶边向内衰减（Kyant InnerShadow offset=radius）。
    float top_d = half_size.y - p.y;
    float inner = 1.0 - smoothstep(0.0, max(u_inner_radius, 1.0), top_d);
    color *= 1.0 - u_inner_alpha * inner * inner;
    float lower = max(-n.y, 0.0);
    float rim = exp(-depth / max(u_ppp * 3.8, 0.01));
    color *= 1.0 - u_rim_dark * lower * rim;
    float alpha = cov * clip_cov * u_opacity;
    frag = vec4(clamp(linear_to_srgb(clamp(color, 0.0, 1.0)), 0.0, 1.0) * alpha, alpha);
}
"#;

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

unsafe fn set_i32(gl: &glow::Context, program: glow::Program, name: &str, value: i32) {
    if let Some(loc) = gl.get_uniform_location(program, name) {
        gl.uniform_1_i32(Some(&loc), value);
    }
}

unsafe fn set_f32(gl: &glow::Context, program: glow::Program, name: &str, value: f32) {
    if let Some(loc) = gl.get_uniform_location(program, name) {
        gl.uniform_1_f32(Some(&loc), value);
    }
}

unsafe fn set_vec2(gl: &glow::Context, program: glow::Program, name: &str, x: f32, y: f32) {
    if let Some(loc) = gl.get_uniform_location(program, name) {
        gl.uniform_2_f32(Some(&loc), x, y);
    }
}

unsafe fn set_vec4(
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

/// 进入前读一遍，结束原样写回（Frost 同款状态契约；额外恢复纹理单元 1）。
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
    tex_0: Option<glow::Texture>,
    tex_1: Option<glow::Texture>,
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
            let tex_0 = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
            gl.active_texture(glow::TEXTURE1);
            let tex_1 = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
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
                tex_0,
                tex_1,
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
            gl.bind_texture(glow::TEXTURE_2D, self.tex_0);
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, self.tex_1);
            gl.active_texture(self.active_texture as u32);
            gl.use_program(self.program);
            gl.bind_vertex_array(self.vao);
        }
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

#[cfg(test)]
mod tests {
    use super::blur_kernel;

    #[test]
    fn blur_scales_continuously_with_dpi() {
        // 逻辑半径固定：物理半径随 ppp 线性增长，半分辨率目标的 sigma 同步翻倍，
        // 不会出现 2^N 的量化台阶。
        let (s1, t1) = blur_kernel(8.0, 1.0, 720);
        let (s2, t2) = blur_kernel(8.0, 2.0, 1440);
        assert!((s2 - s1 * 2.0).abs() < 0.01);
        assert_eq!(t2, t1 * 2);
        assert!(t1 >= 1 && t1 <= super::MAX_TAPS);
    }

    #[test]
    fn blur_has_bounded_taps() {
        let (sigma, taps) = blur_kernel(1000.0, 4.0, 2000);
        assert!(sigma.is_finite() && sigma > 0.0);
        assert_eq!(taps, super::MAX_TAPS);
    }
}
