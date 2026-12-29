//! Android 视频直出：MediaCodec → Surface → SurfaceTexture → OES 纹理。
//!
//! 4K 硬解走 CPU 的代价是每帧一次 av_hwframe_transfer_data（NV12 约 12MB 拷贝）加一次
//! sws_scale（真机 15–22ms），单核跟不上 4K 的帧率，视频就持续落后音频。这里让 MediaCodec
//! 直接解到 Surface，再用 SurfaceTexture 把画面接到 GL 的 GL_TEXTURE_EXTERNAL_OES 纹理上，
//! egui 的 paint callback 只画一个全屏三角形：整条链路没有像素回到 CPU。
//!
//! # 约束
//! - 纹理 / shader / VAO 必须在主 GL 上下文当前时创建（App::new 里），建不出来就整个模块
//!   不可用，调用方继续走 CPU 路径（见 ffmpeg_player 的 Shared::surface_mode）。
//! - updateTexImage 必须在持有该纹理的 GL 上下文的线程上调用（paint callback 内部）。
//! - 同一时刻只有一个视频表面（全屏查看器）；video note / story 继续走 CPU。
//! - eframe 在 Android 上 Suspend/Resume 会重建 GL 上下文：此时纹理与 program 失效，
//!   当前没有做重建（未验证），表现是恢复后画面黑，需要重新打开视频。

use std::ffi::c_void;
use std::num::NonZeroU32;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use eframe::egui;
use eframe::egui_glow;
use glow::{self, HasContext as _};

use super::hdr::{HdrInfo, HdrLuts, Transfer, LUT_SIZE};

/// GL_TEXTURE_EXTERNAL_OES（glow 0.17 没有导出这个常量）。
const TEXTURE_EXTERNAL_OES: u32 = 0x8D65;

/// 顶点着色器：用 gl_VertexID 生成覆盖目标矩形的大三角形（不需要 VBO）。
const VERT_BODY: &str = r#"
uniform vec2 u_screen;
uniform vec2 u_origin;
uniform vec2 u_size;
out vec2 v_uv;
void main() {
    // TRIANGLE_STRIP 的 4 个顶点：(0,0) (1,0) (0,1) (1,1)，正好铺满目标矩形。
    vec2 p = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1));
    // uv.y = 0 在矩形底部（与 Grafika / SurfaceTexture 的约定一致）：
    // SurfaceTexture 的变换矩阵自带一次纵向翻转，两下配合画面才是正的。
    v_uv = p;
    vec2 px = u_origin + p * u_size;
    gl_Position = vec4(px / u_screen * 2.0 - 1.0, 0.0, 1.0);
}
"#;

/// 片元着色器：采样外部纹理，用 SurfaceTexture 的变换矩阵处理裁剪 / 朝向。
///
/// `u_mode == 0`（SDR）保持原来的原样直通，不经过任何 LUT；HDR 走独立分支：
/// 解码传输函数 →（HLG 时做 OOTF）→ BT.2390 色调映射 →（BT.2020 时转 BT.709）→ sRGB。
const FRAG_BODY: &str = r#"
in vec2 v_uv;
out vec4 frag;
uniform samplerExternalOES u_tex;
uniform sampler2D u_decode;
uniform sampler2D u_ootf;
uniform sampler2D u_tone;
uniform mat4 u_st;
uniform int u_mode;
const float LUT_N = 1024.0;
const mat3 BT2020_TO_BT709 = mat3(
    1.660491, -0.124550, -0.018151,
    -0.587641, 1.132900, -0.100579,
    -0.072850, -0.008349, 1.118730
);
float lut(sampler2D map, float x) {
    return texture(map, vec2((clamp(x, 0.0, 1.0) * (LUT_N - 1.0) + 0.5) / LUT_N, 0.5)).r;
}
vec3 srgb_encode(vec3 c) {
    c = clamp(c, 0.0, 1.0);
    return mix(12.92 * c, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, step(vec3(0.0031308), c));
}
void main() {
    vec2 uv = (u_st * vec4(v_uv, 0.0, 1.0)).xy;
    vec3 rgb = texture(u_tex, uv).rgb;
    if (u_mode == 0) {
        frag = vec4(rgb, 1.0);
        return;
    }
    vec3 linear = vec3(lut(u_decode, rgb.r), lut(u_decode, rgb.g), lut(u_decode, rgb.b));
    if (u_mode == 2 || u_mode == 4) {
        float luma = dot(linear, vec3(0.2627, 0.6780, 0.0593));
        linear *= lut(u_ootf, luma);
    }
    linear = clamp(linear, 0.0, 1.0);
    float peak = max(linear.r, max(linear.g, linear.b));
    if (peak <= 0.0) {
        frag = vec4(0.0, 0.0, 0.0, 1.0);
        return;
    }
    // 以最大通道决定压缩增益，三个通道同乘，保持色相与通道比例。
    linear *= lut(u_tone, peak) / peak;
    if (u_mode == 1 || u_mode == 2) {
        linear = BT2020_TO_BT709 * linear;
    }
    frag = vec4(srgb_encode(linear), 1.0);
}
"#;

/// 外部纹理扩展必须写进 #version 之后、任何声明之前（GLSL 规定）。
const FRAG_HEADER: &str =
    "#version 300 es\n#extension GL_OES_EGL_image_external_essl3 : require\nprecision highp float;\n";

type JniEnv = *mut jni_sys::JNIEnv;

static JAVA_VM: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

/// 当前活动的视频表面（同一时刻只有一个全屏视频会走直出）。
static ACTIVE: Mutex<Option<Arc<VideoSurface>>> = Mutex::new(None);

#[link(name = "android")]
extern "C" {
    /// NDK 的 native_window_jni.h：把 Java 的 Surface 换成 ANativeWindow（带一次 acquire）。
    fn ANativeWindow_fromSurface(env: JniEnv, surface: jni_sys::jobject) -> *mut c_void;
}

fn lock_active() -> MutexGuard<'static, Option<Arc<VideoSurface>>> {
    ACTIVE.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// 注入进程的 JavaVM（android_main 启动时调用一次）。
pub fn set_java_vm(vm: *mut c_void) {
    if vm.is_null() {
        eprintln!("[oes] JavaVM 为空，视频直出不可用");
        return;
    }
    JAVA_VM.store(vm, Ordering::Release);
}

/// 当前活动的视频表面；没有 = 走 CPU 路径。
pub fn active() -> Option<Arc<VideoSurface>> {
    lock_active().clone()
}

pub fn set_active(surface: Option<Arc<VideoSurface>>) {
    *lock_active() = surface;
}

/// 交给 FFmpeg MediaCodec 的 ANativeWindow；没有表面时返回空指针。
///
/// 调用方（解码器）会自己再 acquire 一次引用，这里只借用活动表面的句柄。
pub fn native_window() -> *mut c_void {
    active()
        .map(|surface| surface.window)
        .unwrap_or(ptr::null_mut())
}

/// 下一个视频会话是否要直出（App 打开全屏查看器前设置，一次性令牌）。
static REQUEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 请求「下一个视频会话」走 MediaCodec 直出。
///
/// 只有全屏查看器用：video note / story 要 CPU 帧（圆形裁切、叠层都按 ColorImage 画），
/// 一次性令牌保证它们不会误用直出、拿不到帧。
pub fn request_next_session_surface() {
    REQUEST.store(true, Ordering::Release);
}

/// 取走本次「全屏查看器」令牌与对应的 ANativeWindow。
/// 返回的第一项表示是否发过令牌（HDR wgpu SurfaceView 只依赖它，不依赖旧 OES 表面
/// 是否已经创建）；第二项没有请求 / 没有 OES 表面时为空指针。
pub fn take_requested_window() -> (bool, *mut c_void) {
    if REQUEST.swap(false, Ordering::AcqRel) {
        (true, native_window())
    } else {
        (false, ptr::null_mut())
    }
}

/// 清掉直出表面里上一支视频留下的当前帧。
///
/// 关闭播放器、切换视频 / 画质时调用：SurfaceTexture 是进程内复用的，
/// 不清就会在下一支视频首帧出来前把上一支视频的画面画出来。
pub fn clear_current_frame() {
    let Some(surface) = active() else {
        return;
    };
    surface.reset_hdr();
    if let Err(error) = surface.release_current_image() {
        eprintln!("[oes] 清除上一帧失败：{error}");
    }
}

/// 新会话的静态色彩配置：HDR 时启用着色器色调映射，SDR 时保持原样直通。
/// 由打开解码器的后台线程在首帧解码前调用；着色器在 GL 线程读取。
pub fn set_stream_hdr(info: HdrInfo) {
    let Some(surface) = active() else {
        return;
    };
    surface.set_hdr(info);
}

/// 直出画面失败只报一次日志，避免每帧刷 logcat。
pub fn report_paint_error(error: &str) {
    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        eprintln!("[oes] 视频直出画面失败：{error}");
    }
}

/// 让 Surface 的默认缓冲尺寸跟视频分辨率一致（有的机型不设会按 1x1 建缓冲）。
pub fn prepare_default_size(width: u32, height: u32) {
    if let Some(surface) = active() {
        if let Err(error) = surface.set_default_buffer_size(width, height) {
            eprintln!("[oes] 设置 Surface 缓冲尺寸失败：{error}");
        }
    }
}

/// 一个接了 SurfaceTexture 的外部纹理 + 画它的 GL 资源。
pub struct VideoSurface {
    /// GL 外部纹理：SurfaceTexture 把解码输出 attach 到这个纹理名上。
    texture: glow::Texture,
    /// Java 的 android.graphics.SurfaceTexture / Surface（GlobalRef，进程内常驻）。
    surface_texture: jni_sys::jobject,
    surface: jni_sys::jobject,
    /// 交给 MediaCodec 的 native window（ANativeWindow_fromSurface 返回，带引用）。
    window: *mut c_void,
    /// Java 方法 id（与对象无关，可以缓存）。
    method_update: jni_sys::jmethodID,
    method_transform: jni_sys::jmethodID,
    method_set_size: jni_sys::jmethodID,
    method_release_tex: jni_sys::jmethodID,
    program: glow::Program,
    vao: glow::VertexArray,
    /// 着色器模式：0=SDR 直通，1/2=BT.2020 PQ/HLG，3/4=BT.709 PQ/HLG。
    hdr_mode: std::sync::atomic::AtomicI32,
    /// HDR LUT 纹理；GLES 不支持 / 上传失败时为 None，set_hdr 会退回 SDR 直通。
    hdr_luts: Option<HdrTextures>,
}

// 安全性：字段里的 JNI 引用 / native window 只在 GL 线程与解码器（另一个线程）之间
// 传递引用，Java 对象本身是线程安全的 GlobalRef；GL 资源只属于主线程。
unsafe impl Send for VideoSurface {}
unsafe impl Sync for VideoSurface {}

impl VideoSurface {
    /// 建表面：外部纹理 + shader + SurfaceTexture + Surface + ANativeWindow。
    ///
    /// 必须在主 GL 上下文当前时调用（App::new 的 CreationContext 里）。
    pub fn create(gl: &glow::Context, width: u32, height: u32) -> Result<Self, String> {
        let texture =
            unsafe { gl.create_texture() }.map_err(|e| format!("创建外部纹理失败：{e}"))?;
        unsafe {
            gl.bind_texture(TEXTURE_EXTERNAL_OES, Some(texture));
            gl.tex_parameter_i32(
                TEXTURE_EXTERNAL_OES,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                TEXTURE_EXTERNAL_OES,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                TEXTURE_EXTERNAL_OES,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                TEXTURE_EXTERNAL_OES,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.bind_texture(TEXTURE_EXTERNAL_OES, None);
        }
        let texture_name = texture.0.get();
        let program = create_program(gl)?;
        let vao = match unsafe { gl.create_vertex_array() } {
            Ok(vao) => vao,
            Err(error) => {
                unsafe {
                    gl.delete_program(program);
                    gl.delete_texture(texture);
                }
                return Err(format!("创建 VAO 失败：{error}"));
            }
        };
        let java = create_java_surface(texture_name, width, height)?;
        let hdr_luts = match create_hdr_textures(gl) {
            Ok(luts) => Some(luts),
            Err(error) => {
                eprintln!("[oes] HDR 色调映射 LUT 不可用，HDR 将退回直通：{error}");
                None
            }
        };
        eprintln!(
            "[oes] 视频直出就绪：纹理={texture_name} window={:?}",
            java.window
        );
        Ok(Self {
            texture,
            surface_texture: java.surface_texture,
            surface: java.surface,
            window: java.window,
            method_update: java.method_update,
            method_transform: java.method_transform,
            method_set_size: java.method_set_size,
            method_release_tex: java.method_release_tex,
            program,
            vao,
            hdr_mode: std::sync::atomic::AtomicI32::new(0),
            hdr_luts,
        })
    }

    fn reset_hdr(&self) {
        self.hdr_mode.store(0, Ordering::Release);
    }

    fn set_hdr(&self, info: HdrInfo) {
        let mode = if info.is_hdr() && self.hdr_luts.is_some() {
            info.shader_mode()
        } else {
            0
        };
        if info.is_hdr() && mode == 0 {
            eprintln!("[oes] HDR 映射不可用，本次按 SDR 直通播放");
        }
        self.hdr_mode.store(mode, Ordering::Release);
    }

    fn set_default_buffer_size(&self, width: u32, height: u32) -> Result<(), String> {
        with_env(|env, functions| unsafe {
            let call_void = call_void_method(functions)?;
            let args = [
                jni_sys::jvalue {
                    i: width.min(i32::MAX as u32) as jni_sys::jint,
                },
                jni_sys::jvalue {
                    i: height.min(i32::MAX as u32) as jni_sys::jint,
                },
            ];
            call_void(
                env,
                self.surface_texture,
                self.method_set_size,
                args.as_ptr(),
            );
            check_exception(env, functions)
        })
    }

    /// 释放 SurfaceTexture 当前持有的那一帧（关闭 / 切换视频时清残影）。
    ///
    /// 只释放消费者已经拿到的那一帧；真正画之前仍要等新会话的首帧序号 > 0，
    /// 否则 texture 内容未定义。SurfaceTexture.releaseTexImage 可在任意线程调用。
    fn release_current_image(&self) -> Result<(), String> {
        with_env(|env, functions| unsafe {
            let call_void = call_void_method(functions)?;
            call_void(
                env,
                self.surface_texture,
                self.method_release_tex,
                ptr::null(),
            );
            check_exception(env, functions)
        })
    }

    /// 把最新解码帧贴到纹理上，返回显示变换矩阵（列主序，直接喂 mat4）。
    fn update(&self) -> Result<[f32; 16], String> {
        with_env(|env, functions| unsafe {
            let call_void = call_void_method(functions)?;
            let new_float_array = functions
                .NewFloatArray
                .ok_or_else(|| "缺少 NewFloatArray".to_string())?;
            let get_region = functions
                .GetFloatArrayRegion
                .ok_or_else(|| "缺少 GetFloatArrayRegion".to_string())?;
            let delete_local = functions
                .DeleteLocalRef
                .ok_or_else(|| "缺少 DeleteLocalRef".to_string())?;

            call_void(env, self.surface_texture, self.method_update, ptr::null());
            check_exception(env, functions)?;

            let array = new_float_array(env, 16);
            if array.is_null() {
                return Err("分配变换矩阵数组失败".to_string());
            }
            let args = [jni_sys::jvalue { l: array }];
            call_void(
                env,
                self.surface_texture,
                self.method_transform,
                args.as_ptr(),
            );
            let result = check_exception(env, functions);
            let mut matrix = [0.0f32; 16];
            get_region(env, array, 0, 16, matrix.as_mut_ptr());
            delete_local(env, array);
            result.map(|()| matrix)
        })
    }

    /// 在 egui 的 paint callback 里把当前帧画到逻辑矩形 viewport 上。
    pub fn paint(
        &self,
        info: &egui::PaintCallbackInfo,
        painter: &egui_glow::Painter,
    ) -> Result<(), String> {
        let gl = painter.gl();
        let ppp = info.pixels_per_point.max(0.01);
        let screen = [info.screen_size_px[0] as f32, info.screen_size_px[1] as f32];
        if screen[0] < 2.0 || screen[1] < 2.0 {
            return Ok(());
        }
        let view = info.viewport;
        let clip = view.intersect(info.clip_rect);
        if clip.width() <= 0.0 || clip.height() <= 0.0 {
            return Ok(());
        }
        // 目标矩形（物理像素，GL 的 y 轴向上）。
        let left = (view.left() * ppp).round();
        let right = (view.right() * ppp).round();
        let top = (view.top() * ppp).round();
        let bottom = (view.bottom() * ppp).round();
        let size = [(right - left).max(1.0), (bottom - top).max(1.0)];
        let origin = [left.max(0.0), (screen[1] - bottom).max(0.0)];
        // scissor 用裁剪矩形（同样换成 y 向上的像素坐标）。
        let scissor_x = (clip.left() * ppp).floor().max(0.0) as i32;
        let scissor_top = (clip.top() * ppp).floor().max(0.0) as i32;
        let scissor_w = ((clip.right() - clip.left()) * ppp).ceil() as i32;
        let scissor_h = ((clip.bottom() - clip.top()) * ppp).ceil() as i32;
        if scissor_w <= 0 || scissor_h <= 0 {
            return Ok(());
        }
        let scissor_y = (screen[1] as i32 - scissor_top - scissor_h).max(0);

        let matrix = self.update().unwrap_or([
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ]);

        unsafe {
            let prev_program = gl.get_parameter_i32(glow::CURRENT_PROGRAM);
            let prev_vao = gl.get_parameter_i32(glow::VERTEX_ARRAY_BINDING);
            let prev_unit = gl.get_parameter_i32(glow::ACTIVE_TEXTURE);
            let scissor_on = gl.is_enabled(glow::SCISSOR_TEST);
            let blend_on = gl.is_enabled(glow::BLEND);
            let mut prev_viewport = [0i32; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut prev_viewport);

            // egui 给 paint callback 的 GL viewport 是「回调矩形」而不是整个 framebuffer，
            // NDC 只覆盖那小块。我们的着色器按整屏像素算坐标，所以先改回整屏。
            gl.viewport(0, 0, screen[0] as i32, screen[1] as i32);
            gl.disable(glow::BLEND);
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(scissor_x, scissor_y, scissor_w, scissor_h);
            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.vao));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(TEXTURE_EXTERNAL_OES, Some(self.texture));
            set_uniform_i32(gl, self.program, "u_tex", 0);
            // 三个 LUT 采样器必须始终指向独立的纹理单元，不能留默认值 0：
            // 单元 0 绑定的是 samplerExternalOES，默认全为 0 时 GLES 校验会判定
            // sampler2D 与 OES 目标冲突，整个 draw 返回 INVALID_OPERATION、什么都不画。
            // 这样 SDR 视频也会黑屏，直到播过一次 HDR（那次把 1/2/3 写进 uniform）才恢复。
            // u_mode=0 不采样它们，但 uniform 校验与分支无关，所以每帧都要无条件设置。
            set_uniform_i32(gl, self.program, "u_decode", 1);
            set_uniform_i32(gl, self.program, "u_ootf", 2);
            set_uniform_i32(gl, self.program, "u_tone", 3);
            let hdr_mode = self.hdr_mode.load(Ordering::Acquire);
            let hdr = self.hdr_luts.as_ref().filter(|_| hdr_mode != 0);
            set_uniform_i32(
                gl,
                self.program,
                "u_mode",
                if hdr.is_some() { hdr_mode } else { 0 },
            );
            if let Some(luts) = hdr {
                let decode = if hdr_mode == 1 || hdr_mode == 3 {
                    &luts.pq_decode
                } else {
                    &luts.hlg_decode
                };
                gl.active_texture(glow::TEXTURE1);
                gl.bind_texture(glow::TEXTURE_2D, Some(*decode));
                gl.active_texture(glow::TEXTURE2);
                gl.bind_texture(glow::TEXTURE_2D, Some(luts.hlg_ootf));
                gl.active_texture(glow::TEXTURE3);
                gl.bind_texture(glow::TEXTURE_2D, Some(luts.tone_map));
                gl.active_texture(glow::TEXTURE0);
            }
            set_uniform_vec2(gl, self.program, "u_screen", screen[0], screen[1]);
            set_uniform_vec2(gl, self.program, "u_origin", origin[0], origin[1]);
            set_uniform_vec2(gl, self.program, "u_size", size[0], size[1]);
            if let Some(location) = gl.get_uniform_location(self.program, "u_st") {
                gl.uniform_matrix_4_f32_slice(Some(&location), false, &matrix);
            }
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.bind_texture(TEXTURE_EXTERNAL_OES, None);
            if hdr.is_some() {
                for unit in [glow::TEXTURE1, glow::TEXTURE2, glow::TEXTURE3] {
                    gl.active_texture(unit);
                    gl.bind_texture(glow::TEXTURE_2D, None);
                }
                gl.active_texture(glow::TEXTURE0);
            }

            // 还原 egui 缓存过的状态（它自己不会重新绑 program / vao）。
            if let Some(program) = program_from_i32(prev_program) {
                gl.use_program(Some(program));
            }
            if let Some(vao) = vertex_array_from_i32(prev_vao) {
                gl.bind_vertex_array(Some(vao));
            }
            if prev_unit > 0 {
                gl.active_texture(prev_unit as u32);
            }
            gl.viewport(
                prev_viewport[0],
                prev_viewport[1],
                prev_viewport[2],
                prev_viewport[3],
            );
            if !scissor_on {
                gl.disable(glow::SCISSOR_TEST);
            }
            if blend_on {
                gl.enable(glow::BLEND);
            }
        }
        Ok(())
    }
}

/// 三张 LUT 的 GPU 纹理（PQ 解码、HLG 解码、HLG OOTF 增益、共同的高光滚降曲线）。
struct HdrTextures {
    pq_decode: glow::Texture,
    hlg_decode: glow::Texture,
    hlg_ootf: glow::Texture,
    tone_map: glow::Texture,
}

/// 上传 1D LUT 为 RGBA16F 纹理（只采样 R 通道，x 用线性过滤插值）。
fn upload_lut(gl: &glow::Context, lut: &[f32]) -> Result<glow::Texture, String> {
    let mut rgba = Vec::with_capacity(lut.len() * 4);
    for &value in lut {
        rgba.extend_from_slice(&[value, 0.0, 0.0, 1.0]);
    }
    let bytes = unsafe {
        std::slice::from_raw_parts(
            rgba.as_ptr() as *const u8,
            rgba.len() * std::mem::size_of::<f32>(),
        )
    };
    unsafe {
        let texture = gl
            .create_texture()
            .map_err(|error| format!("创建 LUT 纹理失败：{error}"))?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA16F as i32,
            lut.len() as i32,
            1,
            0,
            glow::RGBA,
            glow::FLOAT,
            glow::PixelUnpackData::Slice(Some(bytes)),
        );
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
        gl.bind_texture(glow::TEXTURE_2D, None);
        let error = gl.get_error();
        if error != glow::NO_ERROR {
            gl.delete_texture(texture);
            return Err(format!("上传 LUT 纹理失败：GL 错误 0x{error:x}"));
        }
        Ok(texture)
    }
}

fn create_hdr_textures(gl: &glow::Context) -> Result<HdrTextures, String> {
    let pq = HdrLuts::build(HdrInfo {
        transfer: Some(Transfer::Pq),
        gamut: super::hdr::Gamut::Bt2020,
    })
    .ok_or_else(|| "PQ LUT 生成为空".to_string())?;
    let hlg = HdrLuts::build(HdrInfo {
        transfer: Some(Transfer::Hlg),
        gamut: super::hdr::Gamut::Bt2020,
    })
    .ok_or_else(|| "HLG LUT 生成为空".to_string())?;
    if pq.decode.len() != LUT_SIZE || hlg.tone.len() != LUT_SIZE {
        return Err("LUT 长度不是预期值".to_string());
    }
    let pq_decode = upload_lut(gl, &pq.decode)?;
    let hlg_decode = upload_lut(gl, &hlg.decode)?;
    let hlg_ootf = upload_lut(gl, &hlg.scale)?;
    let tone_map = upload_lut(gl, &hlg.tone)?;
    Ok(HdrTextures {
        pq_decode,
        hlg_decode,
        hlg_ootf,
        tone_map,
    })
}

impl Drop for VideoSurface {
    fn drop(&mut self) {
        with_env(|env, functions| unsafe {
            if let Some(delete_global) = functions.DeleteGlobalRef {
                delete_global(env, self.surface_texture);
                delete_global(env, self.surface);
            }
            Ok(())
        })
        .ok();
        if !self.window.is_null() {
            unsafe { ANativeWindow_release(self.window) };
        }
        // GL 资源在上下文销毁时随进程回收（eframe 的 on_exit 里没有拿这个对象）。
    }
}

#[link(name = "android")]
extern "C" {
    fn ANativeWindow_release(window: *mut c_void);
}

struct JavaSurface {
    surface_texture: jni_sys::jobject,
    surface: jni_sys::jobject,
    window: *mut c_void,
    method_update: jni_sys::jmethodID,
    method_transform: jni_sys::jmethodID,
    method_set_size: jni_sys::jmethodID,
    method_release_tex: jni_sys::jmethodID,
}

fn call_void_method(
    functions: &'static jni_sys::JNINativeInterface_,
) -> Result<
    unsafe extern "system" fn(JniEnv, jni_sys::jobject, jni_sys::jmethodID, *const jni_sys::jvalue),
    String,
> {
    functions
        .CallVoidMethodA
        .ok_or_else(|| "缺少 CallVoidMethodA".to_string())
}

fn with_env<R>(
    run: impl FnOnce(JniEnv, &'static jni_sys::JNINativeInterface_) -> Result<R, String>,
) -> Result<R, String> {
    let vm_raw = JAVA_VM.load(Ordering::Acquire);
    if vm_raw.is_null() {
        return Err("JavaVM 未注册".to_string());
    }
    unsafe {
        let vm = vm_raw as *mut jni_sys::JavaVM;
        let invoke = (*vm)
            .as_ref()
            .ok_or_else(|| "JavaVM 函数表为空".to_string())?;
        let attach = invoke
            .AttachCurrentThread
            .ok_or_else(|| "缺少 AttachCurrentThread".to_string())?;
        let mut raw_env: *mut c_void = ptr::null_mut();
        let rc = attach(vm, &mut raw_env as *mut *mut c_void, ptr::null_mut());
        if rc != 0 || raw_env.is_null() {
            return Err(format!("AttachCurrentThread 失败 rc={rc}"));
        }
        let env = raw_env as JniEnv;
        let functions = (*env)
            .as_ref()
            .ok_or_else(|| "JNI 函数表为空".to_string())?;
        run(env, functions)
    }
}

unsafe fn check_exception(
    env: JniEnv,
    functions: &jni_sys::JNINativeInterface_,
) -> Result<(), String> {
    let check = functions
        .ExceptionCheck
        .ok_or_else(|| "缺少 ExceptionCheck".to_string())?;
    if check(env) == 0 {
        return Ok(());
    }
    if let Some(clear) = functions.ExceptionClear {
        clear(env);
    }
    Err("JNI 调用抛异常（已清除）".to_string())
}

fn create_java_surface(texture: u32, width: u32, height: u32) -> Result<JavaSurface, String> {
    with_env(|env, functions| unsafe {
        let find_class = functions
            .FindClass
            .ok_or_else(|| "缺少 FindClass".to_string())?;
        let get_method = functions
            .GetMethodID
            .ok_or_else(|| "缺少 GetMethodID".to_string())?;
        let new_object = functions
            .NewObjectA
            .ok_or_else(|| "缺少 NewObjectA".to_string())?;
        let new_global = functions
            .NewGlobalRef
            .ok_or_else(|| "缺少 NewGlobalRef".to_string())?;
        let call_void = call_void_method(functions)?;
        let delete_local = functions
            .DeleteLocalRef
            .ok_or_else(|| "缺少 DeleteLocalRef".to_string())?;

        let st_class = find_class(env, c"android/graphics/SurfaceTexture".as_ptr());
        if st_class.is_null() {
            return Err("找不到 android.graphics.SurfaceTexture".to_string());
        }
        let st_ctor = get_method(env, st_class, c"<init>".as_ptr(), c"(I)V".as_ptr());
        check_exception(env, functions)?;
        if st_ctor.is_null() {
            return Err("找不到 SurfaceTexture 构造函数".to_string());
        }
        let constructor_args = [jni_sys::jvalue {
            i: texture as jni_sys::jint,
        }];
        let surface_texture = new_object(env, st_class, st_ctor, constructor_args.as_ptr());
        check_exception(env, functions)?;
        if surface_texture.is_null() {
            return Err("创建 SurfaceTexture 失败".to_string());
        }

        let method_update = get_method(env, st_class, c"updateTexImage".as_ptr(), c"()V".as_ptr());
        let method_transform = get_method(
            env,
            st_class,
            c"getTransformMatrix".as_ptr(),
            c"([F)V".as_ptr(),
        );
        let method_set_size = get_method(
            env,
            st_class,
            c"setDefaultBufferSize".as_ptr(),
            c"(II)V".as_ptr(),
        );
        // releaseTexImage：关闭 / 切换视频时丢掉 SurfaceTexture 当前持有的那一帧，
        // 否则下一支视频首帧没到之前，外部纹理里还是上一支视频的最后一帧。
        let method_release_tex =
            get_method(env, st_class, c"releaseTexImage".as_ptr(), c"()V".as_ptr());
        check_exception(env, functions)?;
        if method_release_tex.is_null() {
            return Err("找不到 SurfaceTexture.releaseTexImage".to_string());
        }

        // 先按视频分辨率设一次默认缓冲（有的机型不设会用 1x1 建缓冲）。
        let size_args = [
            jni_sys::jvalue {
                i: width.min(i32::MAX as u32) as jni_sys::jint,
            },
            jni_sys::jvalue {
                i: height.min(i32::MAX as u32) as jni_sys::jint,
            },
        ];
        call_void(env, surface_texture, method_set_size, size_args.as_ptr());
        check_exception(env, functions)?;

        let surface_class = find_class(env, c"android/view/Surface".as_ptr());
        if surface_class.is_null() {
            return Err("找不到 android.view.Surface".to_string());
        }
        let surface_ctor = get_method(
            env,
            surface_class,
            c"<init>".as_ptr(),
            c"(Landroid/graphics/SurfaceTexture;)V".as_ptr(),
        );
        check_exception(env, functions)?;
        let surface_args = [jni_sys::jvalue { l: surface_texture }];
        let surface = new_object(env, surface_class, surface_ctor, surface_args.as_ptr());
        check_exception(env, functions)?;
        if surface.is_null() {
            return Err("创建 Surface 失败".to_string());
        }

        let window = ANativeWindow_fromSurface(env, surface);
        let surface_texture_global = new_global(env, surface_texture);
        let surface_global = new_global(env, surface);
        delete_local(env, surface_texture);
        delete_local(env, surface);
        delete_local(env, st_class);
        delete_local(env, surface_class);
        if window.is_null() || surface_texture_global.is_null() || surface_global.is_null() {
            return Err("取 ANativeWindow / GlobalRef 失败".to_string());
        }
        Ok(JavaSurface {
            surface_texture: surface_texture_global,
            surface: surface_global,
            window,
            method_update,
            method_transform,
            method_set_size,
            method_release_tex,
        })
    })
}

fn create_program(gl: &glow::Context) -> Result<glow::Program, String> {
    let vertex = compile_shader(
        gl,
        glow::VERTEX_SHADER,
        "#version 300 es\nprecision highp float;\n",
        VERT_BODY,
    )?;
    let fragment = compile_shader(gl, glow::FRAGMENT_SHADER, FRAG_HEADER, FRAG_BODY)?;
    unsafe {
        let program = match gl.create_program() {
            Ok(program) => program,
            Err(error) => {
                gl.delete_shader(vertex);
                gl.delete_shader(fragment);
                return Err(format!("创建 program 失败：{error}"));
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
        gl.detach_shader(program, vertex);
        gl.detach_shader(program, fragment);
        gl.delete_shader(vertex);
        gl.delete_shader(fragment);
        if !linked {
            gl.delete_program(program);
            return Err(format!("链接着色器失败：{log}"));
        }
        Ok(program)
    }
}

fn compile_shader(
    gl: &glow::Context,
    kind: u32,
    header: &str,
    body: &str,
) -> Result<glow::Shader, String> {
    unsafe {
        let shader = gl
            .create_shader(kind)
            .map_err(|e| format!("创建 shader 失败：{e}"))?;
        gl.shader_source(shader, &format!("{header}{body}"));
        gl.compile_shader(shader);
        if gl.get_shader_compile_status(shader) {
            Ok(shader)
        } else {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            Err(format!("编译 shader 失败：{log}"))
        }
    }
}

unsafe fn set_uniform_i32(gl: &glow::Context, program: glow::Program, name: &str, value: i32) {
    if let Some(location) = gl.get_uniform_location(program, name) {
        gl.uniform_1_i32(Some(&location), value);
    }
}

unsafe fn set_uniform_vec2(gl: &glow::Context, program: glow::Program, name: &str, x: f32, y: f32) {
    if let Some(location) = gl.get_uniform_location(program, name) {
        gl.uniform_2_f32(Some(&location), x, y);
    }
}

fn program_from_i32(value: i32) -> Option<glow::Program> {
    NonZeroU32::new(value.max(0) as u32).map(glow::NativeProgram)
}

fn vertex_array_from_i32(value: i32) -> Option<glow::VertexArray> {
    NonZeroU32::new(value.max(0) as u32).map(glow::NativeVertexArray)
}
