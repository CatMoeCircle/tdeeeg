//! 着色器：三套 GLSL 源码的程序编译、uniform 位置表与逐帧 uniform 上传。
//!
//! uniform 名 / 属性名保持一致（便于逐条对照算法）；
//! GLSL 源码来自 assets/diamond/shaders，运行时按需读取（见 src/assets.rs）。

use glow::HasContext;

use crate::ui::components::glsl_compat;

use super::render::Renderer;
use super::{FRAME_FLOATS, LIGHTS};

// ─────────────────────────── 着色器源码 ───────────────────────────

/// 钻石 / 闪光着色器共用的 uniform 位置缓存（名字与着色器源码一致）。
pub(super) struct EffectUniforms {
    model: Option<glow::UniformLocation>,
    inverse_model: Option<glow::UniformLocation>,
    projection: Option<glow::UniformLocation>,
    parameters: Option<glow::UniformLocation>,
    viewport: Option<glow::UniformLocation>,
    sparkle_shape: Option<glow::UniformLocation>,
    sparkle_halo: Option<glow::UniformLocation>,
    facet_projection: Option<glow::UniformLocation>,
    appearance: Option<glow::UniformLocation>,
    reference_crown_flash: Option<glow::UniformLocation>,
    reference_pavilion_flash: Option<glow::UniformLocation>,
    lights: [Option<glow::UniformLocation>; LIGHTS],
    anchor_position: [Option<glow::UniformLocation>; 8],
    anchor_normal: [Option<glow::UniformLocation>; 8],
    planes: Option<glow::UniformLocation>,
    pub(super) base_instance: Option<glow::UniformLocation>,
}

/// 9 个光照 uniform 的名字，顺序必须与 42-float 帧表里的位置一致（frame[n*4..]）。
const LIGHT_NAMES: [&str; LIGHTS] = [
    "u.crownGradient",
    "u.pavilionGradient",
    "u.lightSweep",
    "u.crownSweep",
    "u.rightCrownSweep",
    "u.leftCrownSweep",
    "u.pavilionSweep",
    "u.rightPavilionSweep",
    "u.leftPavilionSweep",
];

pub(super) unsafe fn build_program(
    gl: &glow::Context,
    vertex_source: &str,
    fragment_source: &str,
    label: &str,
) -> Result<glow::Program, String> {
    let vertex_source = glsl_compat::source_for_context(gl, vertex_source)
        .map_err(|error| format!("diamond {label} vertex shader: {error}"))?;
    let fragment_source = glsl_compat::source_for_context(gl, fragment_source)
        .map_err(|error| format!("diamond {label} fragment shader: {error}"))?;
    let vertex = compile_shader(gl, glow::VERTEX_SHADER, &vertex_source, label)?;
    let fragment = compile_shader(gl, glow::FRAGMENT_SHADER, &fragment_source, label)?;
    let program = match gl.create_program() {
        Ok(program) => program,
        Err(e) => {
            gl.delete_shader(vertex);
            gl.delete_shader(fragment);
            return Err(format!("diamond {label}: createProgram: {e}"));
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
        return Err(format!("diamond {label} program link: {log}"));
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
        .map_err(|e| format!("diamond {label}: createShader: {e}"))?;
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
    Err(format!("diamond {label} {stage} shader: {log}"))
}

pub(super) unsafe fn effect_uniforms(gl: &glow::Context, program: glow::Program) -> EffectUniforms {
    let loc = |name: &str| gl.get_uniform_location(program, name);
    EffectUniforms {
        model: loc("u.model"),
        inverse_model: loc("u.inverseModel"),
        projection: loc("u.projection"),
        parameters: loc("u.parameters"),
        viewport: loc("u.viewport"),
        sparkle_shape: loc("u.sparkleShape"),
        sparkle_halo: loc("u.sparkleHalo"),
        facet_projection: loc("u.facetProjection"),
        appearance: loc("u.appearance"),
        reference_crown_flash: loc("u.referenceCrownFlash"),
        reference_pavilion_flash: loc("u.referencePavilionFlash"),
        lights: std::array::from_fn(|n| loc(LIGHT_NAMES[n])),
        anchor_position: std::array::from_fn(|n| loc(&format!("anchors[{n}].position"))),
        anchor_normal: std::array::from_fn(|n| loc(&format!("anchors[{n}].normal"))),
        planes: loc("planes[0]"),
        base_instance: loc("baseInstance"),
    }
}

/// `setup` 的输入：目标 GL 上下文 / program / uniform 位置 + 这一帧的动态参数。
pub(super) struct SetupArgs<'a> {
    pub(super) gl: &'a glow::Context,
    pub(super) program: glow::Program,
    pub(super) uniforms: &'a EffectUniforms,
    pub(super) frame: &'a [f32; FRAME_FLOATS],
    pub(super) seconds: f32,
    pub(super) angle: f32,
    pub(super) visibility: f32,
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) palette: u8,
}

impl Renderer {
    /// 上传一帧的 uniform（两个 effect 着色器共用同一套名字 / 顺序）。
    pub(super) unsafe fn setup(&self, args: &SetupArgs<'_>) {
        let SetupArgs {
            gl,
            program,
            uniforms: u,
            frame,
            seconds,
            angle,
            visibility,
            width,
            height,
            palette,
        } = *args;
        gl.use_program(Some(program));
        gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &self.model);
        gl.uniform_matrix_4_f32_slice(u.inverse_model.as_ref(), false, &self.inverse);
        gl.uniform_matrix_4_f32_slice(u.projection.as_ref(), false, &self.projection_matrix);
        gl.uniform_4_f32(u.parameters.as_ref(), seconds, 0.72, 1.0, 1.0);
        gl.uniform_4_f32(
            u.facet_projection.as_ref(),
            self.facet_projection[0],
            self.facet_projection[1],
            self.facet_projection[2],
            self.facet_projection[3],
        );
        gl.uniform_4_f32(u.appearance.as_ref(), palette as f32, 0.0, 0.0, 0.0);
        gl.uniform_4_f32(u.reference_crown_flash.as_ref(), 0.0, 0.0, 0.0, 0.0);
        gl.uniform_4_f32(u.reference_pavilion_flash.as_ref(), 0.0, 0.0, 0.0, 0.0);

        for n in 0..8 {
            gl.uniform_4_f32_slice(
                u.anchor_position[n].as_ref(),
                &self.anchors[n * 8..n * 8 + 4],
            );
            gl.uniform_4_f32_slice(
                u.anchor_normal[n].as_ref(),
                &self.anchors[n * 8 + 4..n * 8 + 8],
            );
        }

        gl.uniform_4_f32(u.viewport.as_ref(), width as f32, height as f32, 17.0, 0.0);
        gl.uniform_4_f32(
            u.sparkle_shape.as_ref(),
            frame[36],
            frame[37],
            frame[38],
            frame[39],
        );
        gl.uniform_4_f32(
            u.sparkle_halo.as_ref(),
            frame[40],
            angle,
            self.horizontal_scale,
            visibility,
        );
        for n in 0..LIGHTS {
            gl.uniform_4_f32_slice(u.lights[n].as_ref(), &frame[n * 4..n * 4 + 4]);
        }
        gl.uniform_4_f32_slice(u.planes.as_ref(), &self.planes);
    }
}
