//! 渲染主流程：4×4 矩阵 / 轮廓数学 / 240 Hz 光照表采样、三遍绘制主循环与烘焙钩子。
//!
//! 烘焙钩子（TD_DIAMOND_BAKE）复用同一遍管线
//! 把 resolve 后的像素 read_pixels 成 PNG 帧序列（供钱包卡静态贴图复用）。

use std::num::NonZeroU32;

use eframe::egui;
use glow::HasContext;

use super::mesh::{create_mesh, deinterleave, load_floats, validate_tables, Mesh};
use super::pipeline::{copy_uniforms, CopyUniforms, Targets};
use super::shader::{build_program, effect_uniforms, EffectUniforms, SetupArgs};
use super::{DrawParams, FRAMES_PER_SECOND, FRAME_COUNT, FRAME_FLOATS};

// ─────────────────────────── 4×4 矩阵（列主序，自己写，不引依赖）───────────────────────────

type Mat4 = [f32; 16];

fn mat_identity() -> Mat4 {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

/// a * b（列主序，逐行相乘）。
fn mat_multiply(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [0.0f32; 16];
    for c in 0..4 {
        let b0 = b[c * 4];
        let b1 = b[c * 4 + 1];
        let b2 = b[c * 4 + 2];
        let b3 = b[c * 4 + 3];
        for r in 0..4 {
            out[c * 4 + r] = a[r] * b0 + a[4 + r] * b1 + a[8 + r] * b2 + a[12 + r] * b3;
        }
    }
    out
}

fn mat_rotation_x(radians: f32) -> Mat4 {
    let c = radians.cos();
    let s = radians.sin();
    [
        1.0, 0.0, 0.0, 0.0, 0.0, c, s, 0.0, 0.0, -s, c, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn mat_rotation_y(radians: f32) -> Mat4 {
    let c = radians.cos();
    let s = radians.sin();
    [
        c, 0.0, -s, 0.0, 0.0, 1.0, 0.0, 0.0, s, 0.0, c, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn mat_rotation_z(radians: f32) -> Mat4 {
    let c = radians.cos();
    let s = radians.sin();
    [
        c, s, 0.0, 0.0, -s, c, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn mat_transpose(a: &Mat4) -> Mat4 {
    let mut out = [0.0f32; 16];
    for r in 0..4 {
        for c in 0..4 {
            out[c * 4 + r] = a[r * 4 + c];
        }
    }
    out
}

/// smoothstep(value)：单参数版本，先把值夹到 [0,1] 再平滑。
fn smoothstep01(value: f32) -> f32 {
    let t = value.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) struct Renderer {
    program_diamond: glow::Program,
    program_sparkle: glow::Program,
    pub(super) program_copy: glow::Program,
    uniforms_diamond: EffectUniforms,
    uniforms_sparkle: EffectUniforms,
    pub(super) uniforms_copy: CopyUniforms,

    mesh_body: Mesh,
    mesh_main: Mesh,
    mesh_small: Mesh,
    pub(super) empty_vao: glow::VertexArray,

    frames: Vec<f32>,
    pub(super) planes: Vec<f32>,
    pub(super) anchors: Vec<f32>,
    widths: Vec<f32>,
    pub(super) facet_projection: Vec<f32>,
    camera: Vec<f32>,

    pub(super) targets: Option<Targets>,
    pub(super) samples: i32,
    pub(super) width: i32,
    pub(super) height: i32,

    pub(super) model: Mat4,
    pub(super) inverse: Mat4,
    pub(super) projection_matrix: Mat4,
    pub(super) horizontal_scale: f32,

    previous_yaw: f32,
    previous_pitch: f32,
    has_previous: bool,
    last_time: Option<f32>,
}

impl Renderer {
    pub(super) unsafe fn new(gl: &glow::Context) -> Result<Self, String> {
        // 9 张烘焙表来自运行时资源目录 assets/diamond/models（见 src/assets.rs）。
        let frames = load_floats(
            crate::assets::bytes("assets/diamond/models/frames.bin"),
            "frames",
        )?;
        let planes = load_floats(
            crate::assets::bytes("assets/diamond/models/planes.bin"),
            "planes",
        )?;
        let anchors = load_floats(
            crate::assets::bytes("assets/diamond/models/anchors.bin"),
            "anchors",
        )?;
        let widths = load_floats(
            crate::assets::bytes("assets/diamond/models/widths.bin"),
            "widths",
        )?;
        let facet_projection = load_floats(
            crate::assets::bytes("assets/diamond/models/facetProjection.bin"),
            "facetProjection",
        )?;
        let camera = load_floats(
            crate::assets::bytes("assets/diamond/models/camera.bin"),
            "camera",
        )?;
        let vertices = load_floats(
            crate::assets::bytes("assets/diamond/models/vertices.bin"),
            "vertices",
        )?;
        let main = load_floats(
            crate::assets::bytes("assets/diamond/models/main.bin"),
            "main",
        )?;
        let small = load_floats(
            crate::assets::bytes("assets/diamond/models/small.bin"),
            "small",
        )?;
        validate_tables(
            &frames,
            &planes,
            &anchors,
            &widths,
            &facet_projection,
            &camera,
            &vertices,
            &main,
            &small,
        )?;

        let program_diamond = build_program(
            gl,
            crate::assets::text("assets/diamond/shaders/diamondVertex.glsl"),
            crate::assets::text("assets/diamond/shaders/diamondFragment.glsl"),
            "diamond",
        )?;
        let program_sparkle = build_program(
            gl,
            crate::assets::text("assets/diamond/shaders/sparkleVertex.glsl"),
            crate::assets::text("assets/diamond/shaders/sparkleFragment.glsl"),
            "sparkle",
        )?;
        let program_copy = build_program(
            gl,
            crate::assets::text("assets/diamond/shaders/fullscreenVertex.glsl"),
            crate::assets::text("assets/diamond/shaders/copyFragment.glsl"),
            "copy",
        )?;

        let vertex_count = vertices.len() / 12;
        let main_count = main.len() / 8;
        let small_count = small.len() / 8;
        let body_arrays = deinterleave(&vertices, 3, vertex_count);
        let main_arrays = deinterleave(&main, 2, main_count);
        let small_arrays = deinterleave(&small, 2, small_count);
        let mesh_body = create_mesh(gl, &body_arrays)?;
        let mesh_main = create_mesh(gl, &main_arrays)?;
        let mesh_small = create_mesh(gl, &small_arrays)?;

        let empty_vao = gl
            .create_vertex_array()
            .map_err(|e| format!("diamond: createVertexArray: {e}"))?;

        let driver_max = gl.get_parameter_i32(glow::MAX_SAMPLES);
        let samples = driver_max.clamp(1, 4);

        let uniforms_diamond = effect_uniforms(gl, program_diamond);
        let uniforms_sparkle = effect_uniforms(gl, program_sparkle);
        let uniforms_copy = copy_uniforms(gl, program_copy);

        let renderer = Self {
            program_diamond,
            program_sparkle,
            program_copy,
            uniforms_diamond,
            uniforms_sparkle,
            uniforms_copy,
            mesh_body,
            mesh_main,
            mesh_small,
            empty_vao,
            frames,
            planes,
            anchors,
            widths,
            facet_projection,
            camera,
            targets: None,
            samples,
            width: 0,
            height: 0,
            model: mat_identity(),
            inverse: mat_identity(),
            projection_matrix: mat_identity(),
            horizontal_scale: 1.0,
            previous_yaw: 0.0,
            previous_pitch: 0.0,
            has_previous: false,
            last_time: None,
        };
        let gl_version = gl.version();
        if gl_version.is_embedded {
            eprintln!(
                "[diamond] OpenGL ES {}.{} GLSL ES 300 初始化成功",
                gl_version.major, gl_version.minor
            );
        }
        Ok(renderer)
    }

    // ── 钻石数学 ──

    /// 某个偏航角下的轮廓半宽（三次样条，91 个采样点）。
    fn width_at(&self, yaw: f32) -> f32 {
        let widths = &self.widths;
        let quarter = std::f32::consts::FRAC_PI_2;
        let folded = yaw - quarter * (yaw / quarter + 0.5).floor();
        let position = ((360.0 * folded.abs()) / std::f32::consts::PI).clamp(0.0, 89.0);
        let index = position.floor() as i32;
        let t = position - index as f32;
        let at = |k: i32| widths[k.clamp(0, widths.len() as i32 - 1) as usize];
        let p0 = at(index);
        let p1 = at(index + 1);
        let slope =
            (p1 - p0) * 3.0 - ((p1 - at(index - 1)) / 2.0) * 2.0 - (at(index + 2) - p0) / 2.0;
        p0 + (p1 - p0) * t + slope * t * (1.0 - t)
    }

    /// 让轮廓保持正对时宽度的额外水平压缩（否则转动时石头会塌成纸片）。
    fn horizontal_squeeze(&self, yaw: f32, pitch: f32) -> f32 {
        let quarter = std::f32::consts::FRAC_PI_2;
        let fold = yaw - quarter * (yaw / quarter + 0.5).floor();
        let wobble = (fold.abs() * 2.0).sin();
        let flatten = 1.0 - 0.035 * wobble * wobble;
        let low = 0.25f32.sin();
        let high = 0.96f32.sin();
        let a = ((pitch + self.camera[0]).sin().abs() - low) / (high - low);
        let ease = smoothstep01(a);
        let width = self.width_at(yaw);
        if width <= 0.0 {
            return 1.0;
        }
        1.0 + (1.0 - ease) * ((flatten * self.widths[0]) / width - 1.0)
    }

    /// Metal 风格透视矩阵（顶点着色器负责把裁剪深度换算回 GL）。
    fn projection(&self, aspect: f32, zoom: f32) -> Mat4 {
        let h = (1.52 / zoom) * f32::max(1.0, 1.0 / aspect);
        let mut m = mat_identity();
        m[0] = 1.0 / (h * aspect);
        m[5] = 1.0 / h;
        let w0 = 1.0 / self.camera[2];
        let wz = -w0 / self.camera[1];
        m[0] *= self.horizontal_scale;
        m[9] = (0.12 / h) * wz;
        m[10] = -w0 / 6.0;
        m[11] = wz;
        m[13] = (0.12 / h) * w0;
        m[14] = 0.5 * w0;
        m[15] = w0;
        m
    }

    /// 240 Hz 光照表的线性插值采样。
    fn frame_at(&self, seconds: f32) -> [f32; FRAME_FLOATS] {
        let loop_frames = (FRAME_COUNT - 1) as f32;
        let mut position = (seconds * FRAMES_PER_SECOND) % loop_frames;
        if position < 0.0 {
            position += loop_frames;
        }
        let index = position.floor() as usize;
        let blend = position - index as f32;
        let a = index * FRAME_FLOATS;
        let b = (index + 1) * FRAME_FLOATS;
        let mut frame = [0.0f32; FRAME_FLOATS];
        for (n, slot) in frame.iter_mut().enumerate() {
            let current = self.frames[a + n];
            *slot = current + (self.frames[b + n] - current) * blend;
        }
        frame
    }

    // ── 绘制主流程 ──

    /// callback 矩形与当前裁切矩形是否有可见交集。
    ///
    /// egui 不会因为回调矩形滚出裁切区就丢掉回调，所以滚动到钻石移出视口后这里仍会被调用。
    fn visible_in_clip(info: &egui::PaintCallbackInfo) -> bool {
        let vp = info.viewport_in_pixels();
        if vp.width_px <= 0 || vp.height_px <= 0 {
            return false;
        }
        let clip = info.clip_rect_in_pixels();
        let left = vp.left_px.max(clip.left_px);
        let right = (vp.left_px + vp.width_px).min(clip.left_px + clip.width_px);
        let top = vp.top_px.max(clip.top_px);
        let bottom = (vp.top_px + vp.height_px).min(clip.top_px + clip.height_px);
        right > left && bottom > top
    }

    pub(super) unsafe fn draw(
        &mut self,
        gl: &glow::Context,
        info: &egui::PaintCallbackInfo,
        p: &DrawParams,
    ) {
        // 钻石完全滚出可视区时整段跳过：既省一次离屏渲染，也不去动 egui 的 framebuffer。
        if !Self::visible_in_clip(info) {
            return;
        }
        let width = p.width_px.max(1);
        let height = p.height_px.max(1);
        if let Err(e) = self.ensure_targets(gl, width, height) {
            eprintln!("[diamond] 渲染目标创建失败: {e}");
            return;
        }

        // 保存 egui 当前绑定的输出 framebuffer（eframe glow 后端是默认 0，
        // 但按契约查询一次更稳），copy pass 最后要回到它上面。
        let output = {
            let id = gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING);
            NonZeroU32::new(id as u32).map(glow::NativeFramebuffer)
        };

        let dt = match self.last_time {
            Some(last) => (p.time - last).max(0.0),
            None => 0.0,
        };
        self.last_time = Some(p.time);

        let frame = self.frame_at(p.time);
        let yaw = p.yaw_deg.to_radians();
        let pitch = p.pitch_deg.to_radians();
        self.horizontal_scale = self.horizontal_squeeze(yaw, pitch + self.camera[0]);

        // 模型：先绕 z 翻滚、再绕 x 俯仰、最后绕 y 偏航（列主序，右乘）
        let mut model = mat_multiply(&mat_rotation_z(0.0), &mat_rotation_x(pitch));
        model = mat_multiply(&model, &mat_rotation_y(yaw));
        self.model = model;
        self.inverse = mat_transpose(&model);

        // 哪个象限正对相机，以及它自带的闪光是否可见
        let mut best = -1.0f32;
        let mut angle = 0.0f32;
        for n in 0..4 {
            let quarter = (n as f32) * std::f32::consts::FRAC_PI_2;
            let facing = (yaw + quarter).cos() * (pitch - self.camera[0]).cos();
            if facing > best {
                best = facing;
                angle = quarter;
            }
        }
        let delta = (yaw - self.previous_yaw)
            .sin()
            .atan2((yaw - self.previous_yaw).cos());
        let rate = if self.has_previous && dt > 0.0 {
            (delta * delta + (pitch - self.previous_pitch).powi(2)).sqrt() / dt
        } else {
            0.596
        };
        self.previous_yaw = yaw;
        self.previous_pitch = pitch;
        self.has_previous = true;

        let visibility =
            smoothstep01(1.0 - best.clamp(-1.0, 1.0).acos() / (std::f32::consts::PI / 15.0))
                * smoothstep01(
                    (((std::f32::consts::PI * 2.0) / 15.0) / rate.max(0.001) - 0.06) / 0.34,
                );

        let zoom = (336.0 / 512.0) * (1.52 / self.widths[0]);
        self.projection_matrix = self.projection(width as f32 / height as f32, zoom);

        let Some(targets) = self.targets.as_ref() else {
            return;
        };

        // 1) 主体 + 闪光，画进 MSAA 目标。
        // 注意：egui 在回调前会开启 SCISSOR_TEST 并把裁剪框设成屏幕坐标；离屏目标是
        // 另一个小尺寸 framebuffer，必须先把 scissor 关掉，否则整个离屏 pass 会被
        // 屏幕坐标的裁剪框整片裁掉（一颗像素都画不出来）。composite 会自己设 scissor。
        gl.disable(glow::SCISSOR_TEST);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(targets.msaa));
        gl.viewport(0, 0, width, height);
        gl.depth_mask(true);
        gl.color_mask(true, true, true, true);
        gl.clear_color(0.0, 0.0, 0.0, 0.0);
        gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        gl.disable(glow::DEPTH_TEST);
        gl.disable(glow::CULL_FACE);
        gl.enable(glow::BLEND);
        gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);

        self.setup(&SetupArgs {
            gl,
            program: self.program_diamond,
            uniforms: &self.uniforms_diamond,
            frame: &frame,
            seconds: p.time,
            angle,
            visibility,
            width,
            height,
            palette: p.palette,
        });

        gl.disable(glow::BLEND);
        gl.enable(glow::DEPTH_TEST);
        gl.enable(glow::CULL_FACE);
        gl.depth_func(glow::LEQUAL);
        gl.front_face(glow::CCW);
        gl.cull_face(glow::BACK);
        self.draw_mesh(gl, self.program_diamond, &self.mesh_body, None);

        self.setup(&SetupArgs {
            gl,
            program: self.program_sparkle,
            uniforms: &self.uniforms_sparkle,
            frame: &frame,
            seconds: p.time,
            angle,
            visibility,
            width,
            height,
            palette: p.palette,
        });
        gl.enable(glow::BLEND);
        gl.disable(glow::CULL_FACE);
        gl.disable(glow::DEPTH_TEST);
        gl.use_program(Some(self.program_sparkle));
        gl.uniform_1_u32(self.uniforms_sparkle.base_instance.as_ref(), 0);
        self.draw_mesh(gl, self.program_sparkle, &self.mesh_main, Some(1));
        gl.uniform_1_u32(self.uniforms_sparkle.base_instance.as_ref(), 1);
        self.draw_mesh(gl, self.program_sparkle, &self.mesh_small, Some(7));

        // 2) 先解析 MSAA，再对整组预乘像素（含闪光）做淡入 / 透明度合成
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(targets.msaa));
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(targets.resolved));
        gl.blit_framebuffer(
            0,
            0,
            width,
            height,
            0,
            0,
            width,
            height,
            glow::COLOR_BUFFER_BIT,
            glow::NEAREST,
        );
        self.composite(gl, info, output, width, height, p.alpha);
    }

    unsafe fn draw_mesh(
        &self,
        gl: &glow::Context,
        program: glow::Program,
        mesh: &Mesh,
        instances: Option<i32>,
    ) {
        gl.use_program(Some(program));
        gl.bind_vertex_array(Some(mesh.vao));
        match instances {
            None => gl.draw_arrays(glow::TRIANGLES, 0, mesh.count),
            Some(count) => gl.draw_arrays_instanced(glow::TRIANGLES, 0, mesh.count, count),
        }
        gl.bind_vertex_array(None);
    }

    pub(super) unsafe fn destroy(&mut self, gl: &glow::Context) {
        self.destroy_targets(gl);
        for program in [
            self.program_diamond,
            self.program_sparkle,
            self.program_copy,
        ] {
            gl.delete_program(program);
        }
        for mesh in [&self.mesh_body, &self.mesh_main, &self.mesh_small] {
            gl.delete_vertex_array(mesh.vao);
            for buffer in &mesh.buffers {
                gl.delete_buffer(*buffer);
            }
        }
        gl.delete_vertex_array(self.empty_vao);
    }
}

// ─────────────── 烘焙帧序列（钱包卡贴图复用，调试钩子触发）──────────────
/// 用当前 GL 上下文把 3D 钻石按 yaw 均匀烘焙成 count 张 PNG。
/// 复用 Renderer 的三遍管线（主体 + sparkle + resolve），只是把结果 read_pixels 出来
/// 而不是 composite 到 egui framebuffer。另一套 blade/wgpu 后端没有 GL callback，
/// 这是拿到 1:1 3D 观感的途径（img() 原生切帧，运行时零 CPU）。
pub fn bake_frames(
    gl: &glow::Context,
    dir: &std::path::Path,
    count: usize,
    size: u32,
    palette: u8,
) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("diamond bake: mkdir: {e}"))?;
    let mut renderer = unsafe { Renderer::new(gl) }?;
    let w = size as i32;
    let h = (size as f32 * 208.0 / 256.0).round() as i32;
    unsafe {
        renderer.ensure_targets(gl, w, h)?;
    }
    // ensure_targets 成功后才走到这里；拿不到就按错误返回，不 panic（H12）。
    let Some(targets) = renderer.targets.as_ref() else {
        return Err("diamond bake: targets missing after ensure".to_string());
    };
    let mut written = 0usize;
    for i in 0..count {
        let yaw = 360.0 * i as f32 / count as f32;
        let pitch = 0.0f32;
        let time = i as f32 / 6.0;
        let frame = renderer.frame_at(time);
        let yr = yaw.to_radians();
        renderer.horizontal_scale = renderer.horizontal_squeeze(yr, pitch + renderer.camera[0]);
        let mut model = mat_multiply(&mat_rotation_z(0.0), &mat_rotation_x(pitch));
        model = mat_multiply(&model, &mat_rotation_y(yr));
        renderer.model = model;
        renderer.inverse = mat_transpose(&model);
        let zoom = (336.0 / 512.0) * (1.52 / renderer.widths[0]);
        renderer.projection_matrix = renderer.projection(w as f32 / h as f32, zoom);
        let mut best = -1.0f32;
        let mut angle = 0.0f32;
        for n in 0..4 {
            let quarter = (n as f32) * std::f32::consts::FRAC_PI_2;
            let facing = (yr + quarter).cos() * (pitch - renderer.camera[0]).cos();
            if facing > best {
                best = facing;
                angle = quarter;
            }
        }
        let visibility =
            smoothstep01(1.0 - best.clamp(-1.0, 1.0).acos() / (std::f32::consts::PI / 15.0));
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(targets.msaa));
            gl.viewport(0, 0, w, h);
            gl.depth_mask(true);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            renderer.setup(&SetupArgs {
                gl,
                program: renderer.program_diamond,
                uniforms: &renderer.uniforms_diamond,
                frame: &frame,
                seconds: time,
                angle,
                visibility,
                width: w,
                height: h,
                palette,
            });
            gl.disable(glow::BLEND);
            gl.enable(glow::DEPTH_TEST);
            gl.enable(glow::CULL_FACE);
            gl.depth_func(glow::LEQUAL);
            gl.front_face(glow::CCW);
            gl.cull_face(glow::BACK);
            renderer.draw_mesh(gl, renderer.program_diamond, &renderer.mesh_body, None);
            renderer.setup(&SetupArgs {
                gl,
                program: renderer.program_sparkle,
                uniforms: &renderer.uniforms_sparkle,
                frame: &frame,
                seconds: time,
                angle,
                visibility,
                width: w,
                height: h,
                palette,
            });
            gl.enable(glow::BLEND);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::DEPTH_TEST);
            gl.use_program(Some(renderer.program_sparkle));
            gl.uniform_1_u32(renderer.uniforms_sparkle.base_instance.as_ref(), 0);
            renderer.draw_mesh(gl, renderer.program_sparkle, &renderer.mesh_main, Some(1));
            gl.uniform_1_u32(renderer.uniforms_sparkle.base_instance.as_ref(), 1);
            renderer.draw_mesh(gl, renderer.program_sparkle, &renderer.mesh_small, Some(7));
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(targets.msaa));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(targets.resolved));
            gl.blit_framebuffer(
                0,
                0,
                w,
                h,
                0,
                0,
                w,
                h,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(targets.resolved));
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            gl.read_pixels(
                0,
                0,
                w,
                h,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut pixels)),
            );
            let stride = w as usize * 4;
            let mut flipped = vec![0u8; pixels.len()];
            for row in 0..h as usize {
                let src = (h as usize - 1 - row) * stride;
                flipped[row * stride..(row + 1) * stride]
                    .copy_from_slice(&pixels[src..src + stride]);
            }
            let buf = image::RgbaImage::from_raw(w as u32, h as u32, flipped)
                .ok_or_else(|| "diamond bake: bad buffer".to_owned())?;
            buf.save_with_format(
                dir.join(format!("yaw_{:03}.png", i)),
                image::ImageFormat::Png,
            )
            .map_err(|e| format!("diamond bake: save: {e}"))?;
        }
        written += 1;
    }
    unsafe {
        renderer.destroy(gl);
    }
    Ok(written)
}
