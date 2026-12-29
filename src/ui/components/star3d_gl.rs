//!
//! 模型、材质（assets/star/，Apache-2.0，见 THIRD_PARTY.md）与逐像素光照来自 star3d：star.binobj、start_texture.png、
//! flecks.png；WGSL 公式手工翻译为桌面 GLSL 330 core，Android GLES 3.0+ 编译前
//! 由 `components::glsl_compat` 转为 GLSL ES 300。2× 离屏纹理 + 线性缩小替代 wgpu
//! 的 4× MSAA，深度测试、预乘 Alpha 和 egui 状态恢复保持一致。

use std::cell::RefCell;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU8, Ordering};

use eframe::egui;
use egui_glow::CallbackFn;
use glow::HasContext;

use crate::ui::components::glsl_compat;

const FIELD_OF_VIEW: f32 = 53.13;
const NEAR_PLANE: f32 = 1.0;
const FAR_PLANE: f32 = 200.0;
const EYE_DISTANCE: f32 = 100.0;
const STARS_GRADIENT_1: u32 = 0xFE_C846;
const STARS_GRADIENT_2: u32 = 0xEC_920A;

#[derive(Clone, Copy, Debug)]
pub struct DrawParams {
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub lift: f32,
    pub alpha: f32,
    pub x_offset: f32,
    pub width_px: i32,
    pub height_px: i32,
}

static STATE: AtomicU8 = AtomicU8::new(0);
const STATE_READY: u8 = 1;
const STATE_FAILED: u8 = 2;

thread_local! {
    static RENDERER: RefCell<Slot> = const { RefCell::new(Slot::Empty) };
}

enum Slot {
    Empty,
    Ready(Renderer),
    Failed,
}

/// 首帧返回 true（尚未初始化）；失败后永久回退静态正面星图。
pub fn available() -> bool {
    STATE.load(Ordering::Relaxed) != STATE_FAILED
}

/// GL 是否已经初始化成功，用于首帧先铺静态占位图。
pub fn ready() -> bool {
    STATE.load(Ordering::Relaxed) == STATE_READY
}

pub fn paint(ui: &egui::Ui, rect: egui::Rect, params: DrawParams) {
    if !available() || rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    if params.width_px <= 0 || params.height_px <= 0 {
        return;
    }
    let callback = CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        RENDERER.with(|slot| {
            let mut slot = slot.borrow_mut();
            if matches!(*slot, Slot::Failed) {
                return;
            }
            if matches!(*slot, Slot::Empty) {
                match unsafe { Renderer::new(gl) } {
                    Ok(renderer) => {
                        *slot = Slot::Ready(renderer);
                        STATE.store(STATE_READY, Ordering::Relaxed);
                    }
                    Err(error) => {
                        eprintln!("[star3d] GL 初始化失败（{error}），回退静态贴图");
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

/// 必须在 eframe::App::on_exit、GL 上下文仍 current 时调用。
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

type Mat4 = [f32; 16];

#[derive(Clone, Copy)]
struct StarUniforms {
    mvp: Option<glow::UniformLocation>,
    world: Option<glow::UniformLocation>,
    gradient_1: Option<glow::UniformLocation>,
    gradient_2: Option<glow::UniformLocation>,
    x_offset: Option<glow::UniformLocation>,
    alpha: Option<glow::UniformLocation>,
    white: Option<glow::UniformLocation>,
    star_texture: Option<glow::UniformLocation>,
    flecks_texture: Option<glow::UniformLocation>,
}

#[derive(Clone, Copy)]
struct CopyUniforms {
    image: Option<glow::UniformLocation>,
    opacity: Option<glow::UniformLocation>,
}

struct Targets {
    framebuffer: glow::Framebuffer,
    texture: glow::Texture,
    depth: glow::Renderbuffer,
    width: i32,
    height: i32,
}

struct Renderer {
    star_program: glow::Program,
    copy_program: glow::Program,
    star_uniforms: StarUniforms,
    copy_uniforms: CopyUniforms,
    vao: glow::VertexArray,
    vertex_buffer: glow::Buffer,
    vertex_count: i32,
    empty_vao: glow::VertexArray,
    star_texture: glow::Texture,
    flecks_texture: glow::Texture,
    targets: Option<Targets>,
}

impl Renderer {
    unsafe fn new(gl: &glow::Context) -> Result<Self, String> {
        let vertices = parse_model(crate::assets::bytes("assets/star/star.binobj"))?;
        if vertices.is_empty() || vertices.len() % 8 != 0 {
            return Err("star.binobj 顶点布局非法".to_owned());
        }

        let star_program = build_program(
            gl,
            crate::assets::text("assets/star/shaders/star.vert"),
            crate::assets::text("assets/star/shaders/star.frag"),
            "star",
        )?;
        let copy_program = build_program(
            gl,
            crate::assets::text("assets/star/shaders/copy.vert"),
            crate::assets::text("assets/star/shaders/copy.frag"),
            "star-copy",
        )?;
        let (vao, vertex_buffer) = create_mesh(gl, &vertices)?;
        let empty_vao = gl
            .create_vertex_array()
            .map_err(|error| format!("star: createVertexArray: {error}"))?;
        let star_texture = upload_texture(
            gl,
            crate::assets::bytes("assets/star/start_texture.png"),
            "star texture",
        )?;
        let flecks_texture = upload_texture(
            gl,
            crate::assets::bytes("assets/star/flecks.png"),
            "star normal map",
        )?;

        let loc = |name: &str| gl.get_uniform_location(star_program, name);
        let star_uniforms = StarUniforms {
            mvp: loc("u_mvp"),
            world: loc("u_world"),
            gradient_1: loc("u_gradient_color_1"),
            gradient_2: loc("u_gradient_color_2"),
            x_offset: loc("u_x_offset"),
            alpha: loc("u_alpha"),
            white: loc("u_white"),
            star_texture: loc("u_star_texture"),
            flecks_texture: loc("u_flecks_texture"),
        };
        let copy_uniforms = CopyUniforms {
            image: gl.get_uniform_location(copy_program, "u_image"),
            opacity: gl.get_uniform_location(copy_program, "u_opacity"),
        };

        let renderer = Self {
            star_program,
            copy_program,
            star_uniforms,
            copy_uniforms,
            vao,
            vertex_buffer,
            vertex_count: (vertices.len() / 8) as i32,
            empty_vao,
            star_texture,
            flecks_texture,
            targets: None,
        };
        let gl_version = gl.version();
        if gl_version.is_embedded {
            eprintln!(
                "[star3d] OpenGL ES {}.{} GLSL ES 300 初始化成功",
                gl_version.major, gl_version.minor
            );
        }
        Ok(renderer)
    }

    unsafe fn ensure_targets(
        &mut self,
        gl: &glow::Context,
        width: i32,
        height: i32,
    ) -> Result<(), String> {
        if self
            .targets
            .as_ref()
            .is_some_and(|target| target.width == width && target.height == height)
        {
            return Ok(());
        }
        self.destroy_targets(gl);

        let texture = gl
            .create_texture()
            .map_err(|error| format!("star: createTexture: {error}"))?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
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
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            width,
            height,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(None),
        );

        let depth = gl
            .create_renderbuffer()
            .map_err(|error| format!("star: createRenderbuffer: {error}"))?;
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth));
        gl.renderbuffer_storage(glow::RENDERBUFFER, glow::DEPTH_COMPONENT24, width, height);

        let framebuffer = gl
            .create_framebuffer()
            .map_err(|error| format!("star: createFramebuffer: {error}"))?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(texture),
            0,
        );
        gl.framebuffer_renderbuffer(
            glow::FRAMEBUFFER,
            glow::DEPTH_ATTACHMENT,
            glow::RENDERBUFFER,
            Some(depth),
        );
        if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.bind_renderbuffer(glow::RENDERBUFFER, None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.delete_framebuffer(framebuffer);
            gl.delete_renderbuffer(depth);
            gl.delete_texture(texture);
            return Err("star framebuffer incomplete".to_owned());
        }

        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.bind_renderbuffer(glow::RENDERBUFFER, None);
        gl.bind_texture(glow::TEXTURE_2D, None);
        self.targets = Some(Targets {
            framebuffer,
            texture,
            depth,
            width,
            height,
        });
        Ok(())
    }

    unsafe fn destroy_targets(&mut self, gl: &glow::Context) {
        if let Some(targets) = self.targets.take() {
            gl.delete_framebuffer(targets.framebuffer);
            gl.delete_texture(targets.texture);
            gl.delete_renderbuffer(targets.depth);
        }
    }

    unsafe fn draw(
        &mut self,
        gl: &glow::Context,
        info: &egui::PaintCallbackInfo,
        params: &DrawParams,
    ) {
        let viewport = info.viewport_in_pixels();
        let clip = info.clip_rect_in_pixels();
        let left = viewport.left_px.max(clip.left_px);
        let right = (viewport.left_px + viewport.width_px).min(clip.left_px + clip.width_px);
        let top = viewport.top_px.max(clip.top_px);
        let bottom = (viewport.top_px + viewport.height_px).min(clip.top_px + clip.height_px);
        let output = {
            let id = gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING);
            NonZeroU32::new(id as u32).map(glow::NativeFramebuffer)
        };
        if viewport.width_px <= 0 || viewport.height_px <= 0 || right <= left || bottom <= top {
            Self::restore_egui_state(gl, info, output);
            return;
        }

        let width = params.width_px.max(1);
        let height = params.height_px.max(1);
        if let Err(error) = self.ensure_targets(gl, width, height) {
            eprintln!("[star3d] {error}");
            Self::restore_egui_state(gl, info, output);
            return;
        }
        // ensure_targets 刚成功；拿不到就恢复 GPU 状态后返回，不 panic（H12）。
        let Some(targets) = self.targets.as_ref() else {
            Self::restore_egui_state(gl, info, output);
            return;
        };

        let rotation = mat_multiply(
            &mat_translation(0.0, params.lift, 0.0),
            &mat_multiply(
                &mat_rotation_x(-params.pitch_deg.to_radians()),
                &mat_rotation_y(-params.yaw_deg.to_radians()),
            ),
        );
        let view = mat_translation(0.0, 0.0, -EYE_DISTANCE);
        let mvp = mat_multiply(
            &perspective(width as f32 / height as f32),
            &mat_multiply(&view, &rotation),
        );

        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(targets.framebuffer));
        gl.viewport(0, 0, width, height);
        gl.disable(glow::SCISSOR_TEST);
        gl.disable(glow::BLEND);
        gl.disable(glow::CULL_FACE);
        gl.enable(glow::DEPTH_TEST);
        gl.depth_func(glow::LESS);
        gl.depth_mask(true);
        gl.color_mask(true, true, true, true);
        gl.clear_color(0.0, 0.0, 0.0, 0.0);
        gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);

        gl.use_program(Some(self.star_program));
        gl.uniform_matrix_4_f32_slice(self.star_uniforms.mvp.as_ref(), false, &mvp);
        gl.uniform_matrix_4_f32_slice(self.star_uniforms.world.as_ref(), false, &rotation);
        let gradient_1 = channel3(STARS_GRADIENT_1);
        let gradient_2 = channel3(STARS_GRADIENT_2);
        gl.uniform_3_f32(
            self.star_uniforms.gradient_1.as_ref(),
            gradient_1[0],
            gradient_1[1],
            gradient_1[2],
        );
        gl.uniform_3_f32(
            self.star_uniforms.gradient_2.as_ref(),
            gradient_2[0],
            gradient_2[1],
            gradient_2[2],
        );
        gl.uniform_1_f32(self.star_uniforms.x_offset.as_ref(), params.x_offset);
        gl.uniform_1_f32(
            self.star_uniforms.alpha.as_ref(),
            params.alpha.clamp(0.0, 1.0),
        );
        gl.uniform_1_f32(self.star_uniforms.white.as_ref(), 0.0);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(self.star_texture));
        gl.uniform_1_i32(self.star_uniforms.star_texture.as_ref(), 0);
        gl.active_texture(glow::TEXTURE1);
        gl.bind_texture(glow::TEXTURE_2D, Some(self.flecks_texture));
        gl.uniform_1_i32(self.star_uniforms.flecks_texture.as_ref(), 1);
        gl.bind_vertex_array(Some(self.vao));
        gl.draw_arrays(glow::TRIANGLES, 0, self.vertex_count);

        gl.bind_framebuffer(glow::FRAMEBUFFER, output);
        gl.viewport(
            viewport.left_px,
            viewport.from_bottom_px,
            viewport.width_px,
            viewport.height_px,
        );
        gl.enable(glow::SCISSOR_TEST);
        gl.scissor(
            left,
            info.screen_size_px[1] as i32 - bottom,
            right - left,
            bottom - top,
        );
        gl.disable(glow::DEPTH_TEST);
        gl.disable(glow::CULL_FACE);
        gl.enable(glow::BLEND);
        gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
        gl.use_program(Some(self.copy_program));
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(targets.texture));
        gl.uniform_1_i32(self.copy_uniforms.image.as_ref(), 0);
        gl.uniform_1_f32(self.copy_uniforms.opacity.as_ref(), 1.0);
        gl.bind_vertex_array(Some(self.empty_vao));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);

        gl.bind_vertex_array(None);
        gl.bind_texture(glow::TEXTURE_2D, None);
        Self::restore_egui_state(gl, info, output);
    }

    unsafe fn restore_egui_state(
        gl: &glow::Context,
        info: &egui::PaintCallbackInfo,
        output: Option<glow::Framebuffer>,
    ) {
        gl.bind_framebuffer(glow::FRAMEBUFFER, output);
        gl.viewport(
            0,
            0,
            info.screen_size_px[0] as i32,
            info.screen_size_px[1] as i32,
        );
        gl.disable(glow::SCISSOR_TEST);
        gl.enable(glow::BLEND);
        gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
        gl.disable(glow::DEPTH_TEST);
        gl.disable(glow::CULL_FACE);
        gl.depth_mask(true);
    }

    unsafe fn destroy(&mut self, gl: &glow::Context) {
        self.destroy_targets(gl);
        gl.delete_program(self.star_program);
        gl.delete_program(self.copy_program);
        gl.delete_vertex_array(self.vao);
        gl.delete_buffer(self.vertex_buffer);
        gl.delete_vertex_array(self.empty_vao);
        gl.delete_texture(self.star_texture);
        gl.delete_texture(self.flecks_texture);
    }
}

unsafe fn build_program(
    gl: &glow::Context,
    vertex_source: &str,
    fragment_source: &str,
    label: &str,
) -> Result<glow::Program, String> {
    let vertex_source = glsl_compat::source_for_context(gl, vertex_source)
        .map_err(|error| format!("star {label} vertex shader: {error}"))?;
    let fragment_source = glsl_compat::source_for_context(gl, fragment_source)
        .map_err(|error| format!("star {label} fragment shader: {error}"))?;
    let vertex = compile_shader(gl, glow::VERTEX_SHADER, &vertex_source, label)?;
    let fragment = compile_shader(gl, glow::FRAGMENT_SHADER, &fragment_source, label)?;
    let program = match gl.create_program() {
        Ok(program) => program,
        Err(error) => {
            gl.delete_shader(vertex);
            gl.delete_shader(fragment);
            return Err(format!("star {label}: createProgram: {error}"));
        }
    };
    gl.attach_shader(program, vertex);
    gl.attach_shader(program, fragment);
    gl.link_program(program);
    let linked = gl.get_program_link_status(program);
    let log = if linked {
        String::new()
    } else {
        gl.get_program_info_log(program)
    };
    gl.delete_shader(vertex);
    gl.delete_shader(fragment);
    if !linked {
        gl.delete_program(program);
        return Err(format!("star {label} program link: {log}"));
    }
    Ok(program)
}

unsafe fn compile_shader(
    gl: &glow::Context,
    shader_type: u32,
    source: &str,
    label: &str,
) -> Result<glow::Shader, String> {
    let shader = gl
        .create_shader(shader_type)
        .map_err(|error| format!("star {label}: createShader: {error}"))?;
    gl.shader_source(shader, source);
    gl.compile_shader(shader);
    if gl.get_shader_compile_status(shader) {
        return Ok(shader);
    }
    let log = gl.get_shader_info_log(shader);
    gl.delete_shader(shader);
    let stage = if shader_type == glow::VERTEX_SHADER {
        "vertex"
    } else {
        "fragment"
    };
    Err(format!("star {label} {stage} shader: {log}"))
}

unsafe fn create_mesh(
    gl: &glow::Context,
    vertices: &[f32],
) -> Result<(glow::VertexArray, glow::Buffer), String> {
    let vao = gl
        .create_vertex_array()
        .map_err(|error| format!("star: createVertexArray: {error}"))?;
    let buffer = gl
        .create_buffer()
        .map_err(|error| format!("star: createBuffer: {error}"))?;
    gl.bind_vertex_array(Some(vao));
    gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
    let bytes = std::slice::from_raw_parts(vertices.as_ptr() as *const u8, vertices.len() * 4);
    gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
    for (index, size, offset) in [(0u32, 3i32, 0u32), (1, 3, 12), (2, 2, 24)] {
        gl.enable_vertex_attrib_array(index);
        gl.vertex_attrib_pointer_f32(index, size, glow::FLOAT, false, 32, offset as i32);
    }
    gl.bind_vertex_array(None);
    gl.bind_buffer(glow::ARRAY_BUFFER, None);
    Ok((vao, buffer))
}

unsafe fn upload_texture(
    gl: &glow::Context,
    bytes: &[u8],
    label: &str,
) -> Result<glow::Texture, String> {
    let decoded = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|error| format!("{label}: PNG 解码失败: {error}"))?
        .to_rgba8();
    let (width, height) = (decoded.width(), decoded.height());
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(format!("{label}: 尺寸非法 {width}x{height}"));
    }
    let texture = gl
        .create_texture()
        .map_err(|error| format!("{label}: createTexture: {error}"))?;
    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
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
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::REPEAT as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::REPEAT as i32);
    gl.tex_image_2d(
        glow::TEXTURE_2D,
        0,
        glow::RGBA8 as i32,
        width as i32,
        height as i32,
        0,
        glow::RGBA,
        glow::UNSIGNED_BYTE,
        glow::PixelUnpackData::Slice(Some(decoded.as_raw())),
    );
    gl.bind_texture(glow::TEXTURE_2D, None);
    Ok(texture)
}

/// big-endian .binobj：位置 / UV / 法线三个 float 数组 + 索引三元组。
fn parse_model(data: &[u8]) -> Result<Vec<f32>, String> {
    struct Reader<'a> {
        data: &'a [u8],
        offset: usize,
    }
    impl<'a> Reader<'a> {
        fn int(&mut self) -> Result<i32, String> {
            if self.data.len() - self.offset < 4 {
                return Err("star.binobj 提前结束".to_owned());
            }
            let bytes = &self.data[self.offset..self.offset + 4];
            self.offset += 4;
            Ok(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        }
        fn float(&mut self) -> Result<f32, String> {
            Ok(f32::from_bits(self.int()? as u32))
        }
        fn floats(&mut self) -> Result<Vec<f32>, String> {
            let count = self.int()?;
            if count < 0 || (count as usize) > (self.data.len() - self.offset) / 4 {
                return Err("star.binobj 数组长度非法".to_owned());
            }
            let mut values = Vec::with_capacity(count as usize);
            for _ in 0..count {
                values.push(self.float()?);
            }
            Ok(values)
        }
    }

    let mut reader = Reader { data, offset: 0 };
    let positions = reader.floats()?;
    let coordinates = reader.floats()?;
    let normals = reader.floats()?;
    let count = reader.int()?;
    if count < 0 || (count as usize) > (data.len() - reader.offset) / 12 {
        return Err("star.binobj 索引数量非法".to_owned());
    }
    let has_coordinate = |index: i64| index >= 0 && index < coordinates.len() as i64;
    let mut vertices = Vec::with_capacity(count as usize * 8);
    for _ in 0..count {
        let position = reader.int()? as i64;
        let texture = reader.int()? as i64;
        let normal = reader.int()? as i64;
        let p = position * 3;
        let n = normal * 3;
        if p < 0 || p + 2 >= positions.len() as i64 || n < 0 || n + 2 >= normals.len() as i64 {
            return Err("star.binobj 索引越界".to_owned());
        }
        vertices.extend_from_slice(&positions[p as usize..p as usize + 3]);
        vertices.extend_from_slice(&normals[n as usize..n as usize + 3]);
        let t = texture * 2;
        vertices.push(if has_coordinate(t) {
            coordinates[t as usize]
        } else {
            0.0
        });
        vertices.push(if has_coordinate(t + 1) {
            1.0 - coordinates[t as usize + 1]
        } else {
            0.0
        });
    }
    if vertices.iter().any(|value| !value.is_finite()) {
        return Err("star.binobj 含非有限浮点数".to_owned());
    }
    Ok(vertices)
}

fn channel3(color: u32) -> [f32; 3] {
    [
        ((color >> 16) & 0xFF) as f32 / 255.0,
        ((color >> 8) & 0xFF) as f32 / 255.0,
        (color & 0xFF) as f32 / 255.0,
    ]
}

fn mat_multiply(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [0.0f32; 16];
    for column in 0..4 {
        for row in 0..4 {
            let mut sum = 0.0;
            for k in 0..4 {
                sum += a[k * 4 + row] * b[column * 4 + k];
            }
            out[column * 4 + row] = sum;
        }
    }
    out
}

fn mat_rotation_x(radians: f32) -> Mat4 {
    let (c, s) = (radians.cos(), radians.sin());
    [
        1.0, 0.0, 0.0, 0.0, 0.0, c, -s, 0.0, 0.0, s, c, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn mat_rotation_y(radians: f32) -> Mat4 {
    let (c, s) = (radians.cos(), radians.sin());
    [
        c, 0.0, -s, 0.0, 0.0, 1.0, 0.0, 0.0, s, 0.0, c, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn mat_translation(x: f32, y: f32, z: f32) -> Mat4 {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, y, z, 1.0,
    ]
}

fn perspective(aspect: f32) -> Mat4 {
    let f = 1.0 / (FIELD_OF_VIEW.to_radians() / 2.0).tan();
    [
        f / aspect,
        0.0,
        0.0,
        0.0,
        0.0,
        f,
        0.0,
        0.0,
        0.0,
        0.0,
        FAR_PLANE / (NEAR_PLANE - FAR_PLANE),
        -1.0,
        0.0,
        0.0,
        NEAR_PLANE * FAR_PLANE / (NEAR_PLANE - FAR_PLANE),
        0.0,
    ]
}
