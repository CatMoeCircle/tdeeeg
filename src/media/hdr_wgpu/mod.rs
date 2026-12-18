//! 桌面 HDR 视频专用 wgpu 独立呈现层。
//!
//! 边界（只对 HDR 视频生效）：
//! - 主界面仍是 eframe/glow；本模块**不替换** egui 的渲染器，也不碰主窗口交换链。
//! - 只有 FFmpeg 色彩标签识别为 PQ（ST 2084）或 HLG（ARIB STD-B67）的视频才创建
//!   独立原生窗口 + wgpu Surface。SDR（含 BT.2020 + SDR）视频一帧都不会进入 wgpu。
//! - 解码仍复用 FFmpeg 硬件解码（Windows D3D11VA / macOS VideoToolbox / Linux VAAPI）；
//!   硬解帧下载到内存后由 swscale 转成 16-bit 源编码 RGBA16，上传到 wgpu 纹理，由
//!   WGSL 着色器在线性光里做传输函数 / 色域 / BT.2390 高光映射，再输出到 wgpu 原生
//!   HDR 交换链（Rgba16Float + ExtendedSrgbLinear scRGB，或 Rgb10a2Unorm + Bt2100Pq）。
//! - 面板 / 系统未处于 HDR 模式或交换链不支持 HDR 色彩空间时，同一个 wgpu 窗口退回
//!   SDR sRGB 交换链，在着色器里做 BT.2390→203 nit→BT.709→sRGB（与 Android 参考映射
//!   同式），不会把 PQ/HLG 电信号直接怼到 SDR 屏幕上。
//! - 独立窗口的位置、显隐、遮挡挖洞由查看器绘制层每帧同步；主窗口继续负责全部
//!   egui 控件和鼠标 / 触摸输入。Windows 用独立子 HWND；Android 用 TdeeegActivity
//!   动态添加的原生 SurfaceView（setDesiredHdrHeadroom 申请 HDR 余量），Android
//!   支持 8-bit 平面 YUV420P 直接上传三张 R8 纹理、着色器内完成 YUV→RGB；
//!   SDR 视频仍走原有 MediaCodec → SurfaceTexture → OES/GLES 直出。

mod window;

use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use eframe::egui::Rect;
use wgpu::util::DeviceExt;

use super::hdr::{HdrFrame, HdrInfo, Transfer};
use crate::tdlib::media::hdr::Gamut;
use window::NativeOverlayWindow;

#[cfg(target_os = "android")]
pub use window::{register_activity_class, set_java_vm};

/// 桌面 HDR 呈现模式（与 WGSL uniform `output_mode` 数值一致）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutputMode {
    /// SDR 8-bit 非 sRGB 表面：着色器自己编码 sRGB 电信号。
    SdrEncoded = 0,
    /// SDR *Srgb 表面：输出线性 BT.709，硬件做 sRGB 编码。
    SdrLinear = 1,
    /// scRGB：Rgba16Float + ExtendedSrgbLinear，线性 BT.709，1.0 = 系统 SDR 白。
    ScRgb = 2,
    /// HDR10：Rgb10a2Unorm + Bt2100Pq，BT.2020 + PQ 电信号。
    Hdr10Pq = 3,
}

impl OutputMode {
    fn is_hdr(self) -> bool {
        matches!(self, Self::ScRgb | Self::Hdr10Pq)
    }

    fn label(self) -> &'static str {
        match self {
            Self::SdrEncoded | Self::SdrLinear => "SDR",
            Self::ScRgb => "HDR scRGB (Rgba16Float + ExtendedSrgbLinear)",
            Self::Hdr10Pq => "HDR10 PQ (Rgb10a2Unorm + Bt2100Pq)",
        }
    }
}

/// 选中的表面配置。
#[derive(Clone, Copy, Debug)]
struct SurfaceChoice {
    format: wgpu::TextureFormat,
    color_space: wgpu::SurfaceColorSpace,
    mode: OutputMode,
}

fn find_surface_choice(
    caps: &wgpu::SurfaceCapabilities,
    display: &wgpu::DisplayHdrInfo,
) -> Option<SurfaceChoice> {
    // 显示端是否处于 HDR：Windows DXGI 用 ColorSpace 判定（coarse = Some(false/true)）；
    // macOS 用 EDR 当前 headroom；Linux 多数后端没有 live 查询（coarse / headroom 都
    // None），此时以交换链是否广告 HDR 色彩空间为准，不擅自把 PQ 输出当 SDR。
    let display_hdr = match display.coarse.and_then(|coarse| coarse.high_dynamic_range) {
        Some(active) => active,
        None => match display.headroom.and_then(|headroom| headroom.current) {
            Some(current) => current.is_finite() && current > 1.05,
            None => true,
        },
    };
    choose_surface(display_hdr, |format, color_space| {
        let want = color_space.to_color_spaces()?;
        caps.format_capabilities
            .iter()
            .any(|entry| entry.format == format && entry.color_spaces.contains(want))
            .then_some(())
    })
}

fn choose_surface(
    display_hdr: bool,
    supported: impl Fn(wgpu::TextureFormat, wgpu::SurfaceColorSpace) -> Option<()>,
) -> Option<SurfaceChoice> {
    let candidates: &[(wgpu::TextureFormat, wgpu::SurfaceColorSpace, OutputMode)] = &[
        (
            wgpu::TextureFormat::Rgba16Float,
            wgpu::SurfaceColorSpace::ExtendedSrgbLinear,
            OutputMode::ScRgb,
        ),
        (
            wgpu::TextureFormat::Rgb10a2Unorm,
            wgpu::SurfaceColorSpace::Bt2100Pq,
            OutputMode::Hdr10Pq,
        ),
        (
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::SurfaceColorSpace::Srgb,
            OutputMode::SdrEncoded,
        ),
        (
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::SurfaceColorSpace::Srgb,
            OutputMode::SdrEncoded,
        ),
        (
            wgpu::TextureFormat::Bgra8UnormSrgb,
            wgpu::SurfaceColorSpace::Srgb,
            OutputMode::SdrLinear,
        ),
        (
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::SurfaceColorSpace::Srgb,
            OutputMode::SdrLinear,
        ),
    ];
    candidates
        .iter()
        .find(|(format, color_space, mode)| {
            (mode.is_hdr() && display_hdr || !mode.is_hdr())
                && supported(*format, *color_space).is_some()
        })
        .map(|(format, color_space, mode)| SurfaceChoice {
            format: *format,
            color_space: *color_space,
            mode: *mode,
        })
}

/// 把当前显示参数折算成 uniform 里的目标峰值与 SDR 白亮度。
fn output_luminance(mode: OutputMode, display: &wgpu::DisplayHdrInfo) -> (f32, f32) {
    let sdr_white = display
        .luminance
        .and_then(|luminance| luminance.sdr_white_nits)
        .filter(|nits| nits.is_finite() && *nits > 1.0)
        .unwrap_or(203.0);
    let (target_peak, sc_rgb_white) = match mode {
        OutputMode::SdrEncoded | OutputMode::SdrLinear => (203.0, 203.0),
        OutputMode::ScRgb => {
            // Apple EDR：headroom.current 是相对 SDR 白的倍数，1.0 = SDR 白；
            // Windows DXGI：tone_map_headroom = max_nits / sdr_white_nits。
            let headroom = display.tone_map_headroom().unwrap_or(1.0);
            let peak = if headroom.is_finite() && headroom > 1.01 {
                sdr_white * headroom
            } else if let Some(max) = display
                .luminance
                .and_then(|luminance| luminance.max_nits)
                .filter(|nits| nits.is_finite() && *nits > 1.0)
            {
                max
            } else {
                1000.0
            };
            (peak.clamp(203.0, 10000.0), sdr_white)
        }
        OutputMode::Hdr10Pq => {
            let peak = display
                .tone_map_headroom()
                .filter(|headroom| headroom.is_finite() && *headroom > 1.01)
                .map(|headroom| sdr_white * headroom)
                .or_else(|| {
                    display
                        .luminance
                        .and_then(|luminance| luminance.max_nits)
                        .filter(|nits| nits.is_finite() && *nits > 1.0)
                })
                .unwrap_or(1000.0);
            (peak.clamp(203.0, 10000.0), 203.0)
        }
    };
    (target_peak, sc_rgb_white)
}

/// f32（0..1 的归一化 16-bit 信号）→ IEEE-754 binary16 位模式（纯 Rust，避免额外依赖）。
fn f32_to_f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let frac = bits & 0x007f_ffff;
    if exp == 0 {
        return sign;
    }
    let unbiased = exp - 127;
    if unbiased > 15 {
        return sign | 0x7c00;
    }
    if unbiased >= -14 {
        let e16 = (unbiased + 15) as u16;
        let mantissa = ((frac + 0x1000) >> 13) as u16;
        // 进位到指数字段时按 f16 正常编码处理（0..1 范围内的最大值不触及 1.0 以上）。
        return sign | ((e16 + (mantissa >> 10)) << 10) | (mantissa & 0x03ff);
    }
    if unbiased < -24 {
        return sign;
    }
    // 次正规数：隐式前导 1 参与右移，最低位四舍五入。
    let mantissa = frac | 0x0080_0000;
    let shift = (-unbiased - 1) as u32;
    let rounded = (mantissa + (1 << (shift.saturating_sub(1)))) >> shift;
    sign | rounded as u16
}

fn f16_lut() -> &'static Vec<u16> {
    static TABLE: OnceLock<Vec<u16>> = OnceLock::new();
    TABLE.get_or_init(|| {
        (0..=u16::MAX)
            .map(|value| f32_to_f16_bits(value as f32 / 65535.0))
            .collect()
    })
}

/// 一个活跃的 HDR 视频 wgpu 窗口（独立交换链 + 独立原生窗口）。
struct ActiveOverlay {
    // surface 必须先于 window 释放：交换链引用窗口句柄。
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    bind_group_layout: wgpu::BindGroupLayout,
    mode: OutputMode,
    config: wgpu::SurfaceConfiguration,
    /// 当前源纹理与绑定组；尺寸变化时重建。
    source_size: (u32, u32),
    source_format: wgpu::TextureFormat,
    /// 当前绑定组的源纹理：`[0]` = RGBA16 源（YUV 模式时为 1×1 占位），
    /// `[1..=3]` = Y / U / V 的 R8Unorm 平面（RGBA 模式时为 1×1 占位）。
    texture_bind: Option<(Vec<wgpu::Texture>, wgpu::BindGroup)>,
    source_is_yuv: bool,
    upload_scratch: Vec<u8>,
    /// 最近一次绘制用的 uniform 内容，只在源帧配置变化时更新。
    active_info: Option<(HdrInfo, [u32; 5])>,
    target_peak_nits: f32,
    sdr_white_nits: f32,
    window: NativeOverlayWindow,
    visible: bool,
    last_bounds: Option<(i32, i32, u32, u32)>,
}

impl ActiveOverlay {
    fn new(parent: usize, title: &str, width: u32, height: u32) -> Result<Self, String> {
        let width = width.max(1);
        let height = height.max(1);
        let mut window = NativeOverlayWindow::new(parent as isize, title)?;
        let (raw_display_handle, raw_window_handle) = window.raw_handles();
        let backends = preferred_backends();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(raw_display_handle),
                raw_window_handle,
            })
        }
        .map_err(|error| format!("创建 wgpu Surface 失败：{error}"))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .map_err(|error| format!("请求支持视频窗口的 wgpu 适配器失败：{error}"))?;
        let adapter_info = adapter.get_info();
        let display = surface.display_hdr_info(&adapter);
        let caps = surface.get_capabilities(&adapter);
        let Some(choice) = find_surface_choice(&caps, &display) else {
            return Err(format!(
                "该显示环境没有可用的 wgpu 交换链格式（adapter={}，caps={:?}，display={display:?}）",
                adapter_info.name, caps.formats
            ));
        };
        // 源纹理优先用 Rgba16Unorm（零转换上传 16-bit 源编码）；需要 wgpu 的
        // TEXTURE_FORMAT_16BIT_NORM。适配器没有该特性时退回核心格式 Rgba16Float，
        // 上传前用 f16 LUT 归一化，不降低 HDR 精度也不依赖可选扩展。
        let normalized_16 = adapter
            .features()
            .contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM);
        let source_format = if normalized_16 {
            wgpu::TextureFormat::Rgba16Unorm
        } else {
            wgpu::TextureFormat::Rgba16Float
        };
        let required_features = if normalized_16 {
            wgpu::Features::TEXTURE_FORMAT_16BIT_NORM
        } else {
            wgpu::Features::empty()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("tdeeeg-hdr-video"),
            required_features,
            // 源 YUV 纹理是视频原始分辨率（例如 1908×3816），超过 downlevel 的
            // 2048 纹理上限；只把分辨率上限提升到适配器实际值，其余保持保守基线。
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        }))
        .map_err(|error| format!("请求 wgpu 设备失败：{error}"))?;

        let mut config = surface
            .get_default_config(&adapter, width, height)
            .ok_or_else(|| "无法读取该 wgpu Surface 的默认配置".to_string())?;
        config.format = choice.format;
        config.color_space = choice.color_space;
        config.present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Fifo) {
            wgpu::PresentMode::Fifo
        } else {
            *caps
                .present_modes
                .first()
                .unwrap_or(&wgpu::PresentMode::Fifo)
        };
        config.desired_maximum_frame_latency = 2;
        config.alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            *caps
                .alpha_modes
                .first()
                .unwrap_or(&wgpu::CompositeAlphaMode::Auto)
        };
        config.width = width;
        config.height = height;
        surface.configure(&device, &config);

        let shader_source = crate::assets::text("assets/shaders/hdr_video.wgsl");
        if shader_source.trim().is_empty() {
            return Err("缺少 HDR 视频着色器 assets/shaders/hdr_video.wgsl".into());
        }
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("hdr-video-wgsl"),
            source: wgpu::ShaderSource::Wgsl(shader_source.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hdr-video-bind-group-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hdr-video-pipeline-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hdr-video-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("hdr-video-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hdr-video-uniform"),
            contents: &[0u8; 48],
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let (target_peak_nits, sdr_white_nits) = output_luminance(choice.mode, &display);
        eprintln!(
            "[hdr-wgpu] 初始化完成：adapter={} backend={:?} surface={} format={:?} color_space={:?} mode={} 目标峰值={target_peak_nits:.1}nit SDR白={sdr_white_nits:.1}nit display={display:?}",
            adapter_info.name,
            adapter_info.backend,
            if choice.format.is_srgb() { "sRGB" } else { "non-sRGB" },
            choice.format,
            choice.color_space,
            choice.mode.label(),
        );
        window.set_bounds(0, 0, width, height);
        window.set_visible(false);
        Ok(Self {
            surface,
            device,
            queue,
            pipeline,
            sampler,
            uniform,
            bind_group_layout,
            mode: choice.mode,
            config,
            source_size: (0, 0),
            source_format,
            texture_bind: None,
            source_is_yuv: false,
            upload_scratch: Vec::new(),
            active_info: None,
            target_peak_nits,
            sdr_white_nits,
            window,
            visible: false,
            last_bounds: None,
        })
    }

    fn sync_bounds(&mut self, x: i32, y: i32, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.last_bounds == Some((x, y, width, height)) {
            return;
        }
        self.last_bounds = Some((x, y, width, height));
        self.window.set_bounds(x, y, width, height);
        if self.config.width != width || self.config.height != height {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
    }

    fn set_visible(&mut self, visible: bool) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        self.window.set_visible(visible);
        if visible {
            self.window.raise();
        }
    }

    fn update_uniform(&mut self, info: HdrInfo, input_mode: f32, source_size: (u32, u32)) {
        let key = (
            info,
            [
                input_mode.round() as u32,
                source_size.0,
                source_size.1,
                self.config.width,
                self.config.height,
            ],
        );
        if self.active_info == Some(key) {
            return;
        }
        self.active_info = Some(key);
        let values: [f32; 12] = [
            match info.transfer {
                Some(Transfer::Pq) => 1.0,
                Some(Transfer::Hlg) => 2.0,
                None => 1.0,
            },
            if info.gamut == Gamut::Bt2020 {
                1.0
            } else {
                0.0
            },
            self.mode as u32 as f32,
            self.target_peak_nits,
            super::hdr::HDR_NOMINAL_PEAK_NITS,
            self.sdr_white_nits,
            input_mode,
            source_size.0.max(1) as f32 / source_size.1.max(1) as f32,
            self.config.width.max(1) as f32 / self.config.height.max(1) as f32,
            0.0,
            0.0,
            0.0,
        ];
        let bytes = unsafe {
            std::slice::from_raw_parts(values.as_ptr() as *const u8, std::mem::size_of_val(&values))
        };
        self.queue.write_buffer(&self.uniform, 0, bytes);
    }

    fn make_texture(
        &self,
        label: &str,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }

    fn ensure_texture(&mut self, width: u32, height: u32, yuv: bool) {
        if self.texture_bind.is_some()
            && self.source_size == (width, height)
            && self.source_is_yuv == yuv
        {
            return;
        }
        let (textures, views) = if yuv {
            let cw = width.div_ceil(2);
            let ch = height.div_ceil(2);
            let rgba = self.make_texture("hdr-video-dummy-rgba16", 1, 1, self.source_format);
            let y = self.make_texture(
                "hdr-video-y-r8",
                width,
                height,
                wgpu::TextureFormat::R8Unorm,
            );
            let u = self.make_texture("hdr-video-u-r8", cw, ch, wgpu::TextureFormat::R8Unorm);
            let v = self.make_texture("hdr-video-v-r8", cw, ch, wgpu::TextureFormat::R8Unorm);
            let views = [
                rgba.create_view(&wgpu::TextureViewDescriptor::default()),
                y.create_view(&wgpu::TextureViewDescriptor::default()),
                u.create_view(&wgpu::TextureViewDescriptor::default()),
                v.create_view(&wgpu::TextureViewDescriptor::default()),
            ];
            (vec![rgba, y, u, v], views)
        } else {
            let rgba =
                self.make_texture("hdr-video-source-rgba16", width, height, self.source_format);
            let y = self.make_texture("hdr-video-dummy-y-r8", 1, 1, wgpu::TextureFormat::R8Unorm);
            let u = self.make_texture("hdr-video-dummy-u-r8", 1, 1, wgpu::TextureFormat::R8Unorm);
            let v = self.make_texture("hdr-video-dummy-v-r8", 1, 1, wgpu::TextureFormat::R8Unorm);
            let views = [
                rgba.create_view(&wgpu::TextureViewDescriptor::default()),
                y.create_view(&wgpu::TextureViewDescriptor::default()),
                u.create_view(&wgpu::TextureViewDescriptor::default()),
                v.create_view(&wgpu::TextureViewDescriptor::default()),
            ];
            (vec![rgba, y, u, v], views)
        };
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hdr-video-bind-group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&views[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&views[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&views[2]),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&views[3]),
                },
            ],
        });
        self.source_size = (width, height);
        self.source_is_yuv = yuv;
        self.texture_bind = Some((textures, bind_group));
    }

    fn upload(&mut self, frame: &HdrFrame) {
        let width = frame.width.max(1);
        let height = frame.height.max(1);
        if let Some(yuv) = frame.yuv420.as_ref() {
            let cw = width.div_ceil(2);
            let ch = height.div_ceil(2);
            let layout_bytes = |w: usize, h: usize| w.checked_mul(h);
            if layout_bytes(width as usize, height as usize) != Some(yuv.y.len())
                || layout_bytes(cw as usize, ch as usize) != Some(yuv.u.len())
                || layout_bytes(cw as usize, ch as usize) != Some(yuv.v.len())
            {
                return;
            }
            self.ensure_texture(width, height, true);
            let Some((textures, _)) = self.texture_bind.as_ref() else {
                return;
            };
            write_r8_plane(&self.queue, &textures[1], width, height, &yuv.y);
            write_r8_plane(&self.queue, &textures[2], cw, ch, &yuv.u);
            write_r8_plane(&self.queue, &textures[3], cw, ch, &yuv.v);
            return;
        }
        self.ensure_texture(width, height, false);
        let Some((textures, _)) = self.texture_bind.as_ref() else {
            return;
        };
        let texture = &textures[0];
        // RGBA16 每像素 8 字节；write_texture 允许行紧密排列（无 256B 行对齐要求）。
        // Rgba16Unorm 逐位复制 u16；Rgba16Float 回退路径逐分量查表转成 f16 位模式。
        let raw_bytes = unsafe {
            std::slice::from_raw_parts(frame.pixels.as_ptr() as *const u8, frame.pixels.len() * 2)
        };
        let bytes: &[u8] = if self.source_format == wgpu::TextureFormat::Rgba16Unorm {
            raw_bytes
        } else {
            let table = f16_lut();
            let byte_len = frame.pixels.len() * 2;
            self.upload_scratch.clear();
            self.upload_scratch.reserve(byte_len);
            for &value in &frame.pixels {
                let bits = table[value as usize];
                self.upload_scratch.extend_from_slice(&bits.to_le_bytes());
            }
            &self.upload_scratch
        };
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 8),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    fn render(&mut self, frame: &HdrFrame) -> Result<(), String> {
        let render_started = std::time::Instant::now();
        if frame.width == 0 || frame.height == 0 {
            return Ok(());
        }
        if self.config.width == 0 || self.config.height == 0 {
            return Ok(());
        }
        let input_mode = match frame.yuv420.as_ref() {
            Some(yuv) if yuv.limited_range => 1.0,
            Some(_) => 2.0,
            None => 0.0,
        };
        self.update_uniform(frame.info, input_mode, (frame.width, frame.height));
        self.upload(frame);
        let uploaded_at = std::time::Instant::now();
        let Some((_, bind_group)) = self.texture_bind.as_ref() else {
            return Ok(());
        };
        let output = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(output)
            | wgpu::CurrentSurfaceTexture::Suboptimal(output) => output,
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                match self.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(output)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(output) => output,
                    wgpu::CurrentSurfaceTexture::Timeout
                    | wgpu::CurrentSurfaceTexture::Occluded => return Ok(()),
                    other => {
                        return Err(format!("wgpu Surface 重新配置后仍无法取帧：{other:?}"));
                    }
                }
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            other => return Err(format!("wgpu Surface 取帧失败：{other:?}")),
        };
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("hdr-video-encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hdr-video-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(Some(encoder.finish()));
        self.queue.present(output);
        if std::env::var_os("TD_MEDIA_PERF").is_some() {
            static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            static UPLOAD_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            static TOTAL_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let count = COUNT.fetch_add(1, Ordering::Relaxed) + 1;
            let upload_ns = uploaded_at
                .saturating_duration_since(render_started)
                .as_nanos() as u64;
            let total_ns = render_started.elapsed().as_nanos() as u64;
            let upload_total = UPLOAD_NS.fetch_add(upload_ns, Ordering::Relaxed) + upload_ns;
            let total_total = TOTAL_NS.fetch_add(total_ns, Ordering::Relaxed) + total_ns;
            if count % 60 == 0 {
                eprintln!(
                    "[hdr-perf] gpu upload+uniform avg={:.2}ms total(render+present) avg={:.2}ms n={count}",
                    upload_total as f64 / count as f64 / 1_000_000.0,
                    total_total as f64 / count as f64 / 1_000_000.0,
                );
            }
        }
        Ok(())
    }
}

fn write_r8_plane(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    data: &[u8],
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

fn preferred_backends() -> wgpu::Backends {
    #[cfg(windows)]
    {
        wgpu::Backends::DX12
    }
    #[cfg(target_os = "macos")]
    {
        wgpu::Backends::METAL
    }
    #[cfg(target_os = "android")]
    {
        wgpu::Backends::VULKAN | wgpu::Backends::GL
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    {
        wgpu::Backends::VULKAN
    }
    #[cfg(not(any(
        windows,
        target_os = "macos",
        target_os = "android",
        all(unix, not(target_os = "macos"), not(target_os = "android"))
    )))]
    {
        wgpu::Backends::all()
    }
}

impl Drop for ActiveOverlay {
    fn drop(&mut self) {
        // 先等 GPU 工作完成、释放纹理绑定，再让字段按声明顺序释放 Surface，最后窗口析构。
        self.texture_bind = None;
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
    }
}

/// 查看器绘制层每帧给出的布局（逻辑点，相对主窗口客户区左上角）。
#[derive(Clone)]
struct OverlayLayoutVictor {
    rect: Rect,
    ppp: f32,
    occluders: Vec<Rect>,
    visible: bool,
}

/// 每个 UI 线程各持一份（App tick / viewer paint / on_exit 都在 UI 线程）。
#[derive(Default)]
struct HostState {
    parent: Option<usize>,
    renderer: Option<ActiveOverlay>,
    latest_frame: Option<Arc<HdrFrame>>,
    layout: Option<OverlayLayoutVictor>,
    visible: bool,
    dirty: bool,
    layout_dirty: bool,
    failed_message: Option<String>,
    title: String,
}

impl HostState {
    fn sync_layout(&mut self) -> Result<(), String> {
        let Some(layout) = self.layout.clone() else {
            return Ok(());
        };
        if self.renderer.is_none() {
            return Ok(());
        }
        if !layout.visible || !self.visible {
            if let Some(renderer) = self.renderer.as_mut() {
                renderer.set_visible(false);
            }
            return Ok(());
        }
        let ppp = if layout.ppp.is_finite() && layout.ppp > 0.01 {
            layout.ppp
        } else {
            1.0
        };
        // Android 的 SurfaceView 无法叠在 NativeActivity 的 glow 控件下面（框架的
        // 原生画面本身也是 SurfaceView，额外 SurfaceView 只能在其上）。控制层可见时
        // 收窄视频矩形以避开顶部信息卡 / 底部控制条，控制层隐藏后恢复完整矩形。
        #[cfg(target_os = "android")]
        let visible_rect = android_visible_rect(layout.rect, &layout.occluders);
        #[cfg(not(target_os = "android"))]
        let visible_rect = layout.rect;
        let x = (visible_rect.left() * ppp).round() as i32;
        let y = (visible_rect.top() * ppp).round() as i32;
        let width = ((visible_rect.width() * ppp).round() as u32).max(1);
        let height = ((visible_rect.height() * ppp).round() as u32).max(1);
        let holes: Vec<(i32, i32, i32, i32)> = layout
            .occluders
            .iter()
            .filter(|hole| hole.width() > 0.0 && hole.height() > 0.0)
            .map(|hole| {
                let left = (hole.left() * ppp).round() as i32 - x;
                let top = (hole.top() * ppp).round() as i32 - y;
                let right = (hole.right() * ppp).round() as i32 - x;
                let bottom = (hole.bottom() * ppp).round() as i32 - y;
                (left, top, right, bottom)
            })
            .collect();
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.sync_bounds(x, y, width, height);
            renderer.window.set_region(width, height, &holes);
            renderer.set_visible(true);
        }
        self.layout_dirty = false;
        Ok(())
    }

    fn render_if_ready(&mut self) -> Result<(), String> {
        #[cfg(target_os = "android")]
        {
            let generation = window::android_generation();
            let stale = self
                .renderer
                .as_ref()
                .is_some_and(|renderer| renderer.window.generation() != generation);
            if stale {
                self.renderer = None;
                self.dirty = true;
                window::release_retired_windows();
            }
        }
        if self.failed_message.is_some() {
            return Ok(());
        }
        if !self.visible {
            if let Some(renderer) = self.renderer.as_mut() {
                renderer.set_visible(false);
            }
            return Ok(());
        }
        let Some(layout) = self.layout.as_ref() else {
            return Ok(());
        };
        if !layout.visible {
            if let Some(renderer) = self.renderer.as_mut() {
                renderer.set_visible(false);
            }
            return Ok(());
        }
        let Some(frame) = self.latest_frame.as_ref().map(Arc::clone) else {
            return Ok(());
        };
        if !self.dirty && !self.layout_dirty {
            return Ok(());
        }
        if self.renderer.is_none() {
            // Android 用独立 SurfaceView，不需要 Win32 父窗口句柄；桌面必须等主窗口。
            let parent = if cfg!(target_os = "android") {
                0
            } else {
                match self.parent {
                    Some(parent) => parent,
                    None => {
                        return Err("主窗口句柄尚未就绪，无法创建 HDR 独立窗口".into());
                    }
                }
            };
            let ppp = if layout.ppp.is_finite() && layout.ppp > 0.01 {
                layout.ppp
            } else {
                1.0
            };
            let width = ((layout.rect.width() * ppp).round() as u32).max(16);
            let height = ((layout.rect.height() * ppp).round() as u32).max(16);
            let title = if self.title.is_empty() {
                "tdeeeg HDR video"
            } else {
                self.title.as_str()
            };
            let renderer = ActiveOverlay::new(parent, title, width, height)?;
            self.renderer = Some(renderer);
            self.sync_layout()?;
        }
        self.sync_layout()?;
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.render(&frame)?;
        }
        self.dirty = false;
        self.layout_dirty = false;
        Ok(())
    }
}

thread_local! {
    static HOST: RefCell<HostState> = RefCell::new(HostState::default());
}

fn report_error(context: &str, error: &str) {
    static LAST: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let message = format!("{context}：{error}");
    let changed = match LAST.lock() {
        Ok(mut slot) => {
            if slot.as_deref() == Some(message.as_str()) {
                false
            } else {
                *slot = Some(message.clone());
                true
            }
        }
        Err(_) => true,
    };
    if changed {
        eprintln!("[hdr-wgpu] {message}");
    }
}

fn report_ok() {
    static LAST: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let had_error = LAST
        .lock()
        .map(|mut slot| slot.take().is_some())
        .unwrap_or(false);
    if had_error {
        eprintln!("[hdr-wgpu] 已恢复");
    }
}

/// 启动时登记主窗口句柄；仅用于在首个 HDR 帧到来时创建独立子窗口。
pub fn set_parent_window(parent: isize) {
    HOST.with(|host| {
        host.borrow_mut().parent = (parent != 0).then_some(parent as usize);
    });
}

/// 每次打开新的 HDR 视频会话时清掉上一支视频的帧和失败状态（不重建 wgpu 设备，
/// 成功创建的窗口/设备可跨会话复用）。
pub fn begin_session(title: &str) {
    HOST.with(|host| {
        let mut state = host.borrow_mut();
        state.latest_frame = None;
        state.title = title.to_string();
        state.failed_message = None;
        state.dirty = false;
        if let Some(renderer) = state.renderer.as_mut() {
            renderer.active_info = None;
            renderer.set_visible(false);
        }
        if let Some(layout) = state.layout.as_mut() {
            layout.visible = false;
        }
    });
}

/// App tick：收到解码线程的新 HDR 源帧后提交给 wgpu 呈现层（UI 线程调用）。
pub fn submit_frame(frame: Arc<HdrFrame>) {
    HOST.with(|host| {
        let mut state = host.borrow_mut();
        state.latest_frame = Some(frame);
        state.dirty = true;
        if state.failed_message.is_some() {
            return;
        }
        if let Err(error) = state.render_if_ready() {
            #[cfg(target_os = "android")]
            if error.contains(window::ANDROID_SURFACE_PENDING) {
                // 锁屏 / 切后台 / 旋转：SurfaceView 暂时没有 ANativeWindow。
                // 不能把整个会话标成永久失败（否则解锁后只能退回 SDR CPU 映射）；
                // 保留 dirty，等 Surface 重建后的下一帧自动重试。
                state.dirty = true;
                report_error("等待 Android HDR SurfaceView", &error);
                return;
            }
            let message = error.clone();
            state.failed_message = Some(message.clone());
            if let Some(renderer) = state.renderer.as_mut() {
                renderer.set_visible(false);
            }
            report_error("渲染 HDR 帧失败", &message);
        } else if state.failed_message.is_none() {
            report_ok();
        }
    });
}

/// 查看器绘制层每帧调用：同步视频画面矩形与需露出 glow 控制层的遮挡矩形。
/// `visible` 为 false（查看器关闭 / 非 HDR）时隐藏独立视频窗口。
pub fn set_layout(rect: Rect, occluders: &[Rect], ppp: f32, visible: bool) {
    HOST.with(|host| {
        let mut state = host.borrow_mut();
        let changed = match &state.layout {
            Some(old) => {
                old.visible != visible
                    || old.rect != rect
                    || (old.ppp - ppp).abs() > 0.0001
                    || old.occluders != occluders
            }
            None => true,
        };
        if !changed {
            return;
        }
        state.layout = Some(OverlayLayoutVictor {
            rect,
            ppp,
            occluders: occluders.to_vec(),
            visible,
        });
        state.layout_dirty = true;
        if visible {
            state.visible = true;
        }
        if let Err(error) = state.render_if_ready() {
            #[cfg(target_os = "android")]
            if error.contains(window::ANDROID_SURFACE_PENDING) {
                state.layout_dirty = true;
                report_error("等待 Android HDR SurfaceView", &error);
                return;
            }
            let message = error.clone();
            state.failed_message = Some(message.clone());
            report_error("同步 HDR 视频布局失败", &message);
        } else if state.failed_message.is_none() {
            report_ok();
        }
    });
}

/// 隐藏独立 wgpu 视频窗口（切换到 SDR 视频 / 关闭查看器时调用）。
pub fn hide() {
    HOST.with(|host| {
        let mut state = host.borrow_mut();
        state.visible = false;
        state.latest_frame = None;
        if let Some(renderer) = state.renderer.as_mut() {
            renderer.set_visible(false);
        }
    });
}

/// 当前是否有待显示的 HDR 源帧（调试 / 测试用）。
pub fn has_pending_frame() -> bool {
    HOST.with(|host| host.borrow().latest_frame.is_some())
}

/// 最近一次 wgpu 错误（供 App 决定是否退回 CPU 色调映射；成功一帧后为 None）。
pub fn last_error() -> Option<String> {
    HOST.with(|host| host.borrow().failed_message.clone())
}

/// wgpu 呈现层是否已在当前会话失败（首次创建或渲染校验错误）。失败后 App 改走
/// CPU 参考色调映射回退，后续帧不再重复尝试创建窗口。
pub fn failed() -> bool {
    last_error().is_some()
}

/// 退回 CPU 色调映射路径时标记本会话不再尝试 wgpu，避免每帧重复报错。
pub fn disable_for_session(reason: &str) {
    HOST.with(|host| {
        let mut state = host.borrow_mut();
        state.failed_message = Some(reason.to_string());
        state.visible = false;
        if let Some(renderer) = state.renderer.as_mut() {
            renderer.set_visible(false);
        }
    });
}

/// 应用退出：释放 Surface / wgpu 资源 / 独立窗口（UI 线程、窗口仍有效时调用）。
pub fn shutdown() {
    HOST.with(|host| {
        let mut state = host.borrow_mut();
        state.renderer = None;
        state.latest_frame = None;
        state.layout = None;
        state.visible = false;
        state.parent = None;
        state.failed_message = None;
        #[cfg(target_os = "android")]
        window::release_retired_windows();
    });
}

/// Android：SurfaceView 只能覆盖在 glow 控件之上，因此把视频矩形收窄到不含遮挡带
/// 的范围。遮挡矩形中心明显偏上 → 下移视频顶边；明显偏下 → 上移视频底边；居中的
/// 加载圈 / 左右切换按钮不处理（保持原矩形）。纯函数便于单测。
#[cfg(target_os = "android")]
fn android_visible_rect(rect: Rect, occluders: &[Rect]) -> Rect {
    let mut top = rect.top();
    let mut bottom = rect.bottom();
    for hole in occluders {
        if hole.width() <= 0.0 || hole.height() <= 0.0 {
            continue;
        }
        if hole.bottom() <= rect.top()
            || hole.top() >= rect.bottom()
            || hole.right() <= rect.left()
            || hole.left() >= rect.right()
        {
            continue;
        }
        let vertical_offset = hole.center().y - rect.center().y;
        if vertical_offset.abs() <= 48.0 {
            continue;
        }
        if vertical_offset < 0.0 {
            top = top.max(hole.bottom() + 4.0);
        } else {
            bottom = bottom.min(hole.top() - 4.0);
        }
    }
    if bottom - top < 64.0 {
        return rect;
    }
    Rect::from_min_max(
        eframe::egui::pos2(rect.left(), top),
        eframe::egui::pos2(rect.right(), bottom),
    )
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr_surface_choice_is_preferred_when_display_is_hdr() {
        // 纯逻辑：通过支持 HDR 的显示查询结果，确保优先 scRGB + 16F，其次 HDR10 PQ。
        // 这里不构造真实 SurfaceCapabilities（平台查询无法在 host 单测里伪造），
        // 单独验证亮度折算：HDR 目标峰值不能落到 203 nit SDR 参考白。
        let mut info = wgpu::DisplayHdrInfo::default();
        info.luminance = Some(wgpu::DisplayLuminance {
            max_nits: Some(1000.0),
            max_full_frame_nits: Some(800.0),
            min_nits: Some(0.005),
            sdr_white_nits: Some(200.0),
        });
        let (target, white) = output_luminance(OutputMode::ScRgb, &info);
        assert!((target - 1000.0).abs() < 0.01);
        assert!((white - 200.0).abs() < 0.01);
        let (sdr_target, _) = output_luminance(OutputMode::SdrEncoded, &info);
        assert!((sdr_target - 203.0).abs() < 0.01);
    }

    #[test]
    fn hdr_display_prefers_scrgb_then_hdr10_pq() {
        let all = choose_surface(true, |_, _| Some(()));
        assert_eq!(all.map(|choice| choice.mode), Some(OutputMode::ScRgb));
        let no_scrgb = choose_surface(true, |format, color_space| {
            if format == wgpu::TextureFormat::Rgb10a2Unorm
                && color_space == wgpu::SurfaceColorSpace::Bt2100Pq
            {
                Some(())
            } else {
                None
            }
        });
        assert_eq!(
            no_scrgb.map(|choice| choice.mode),
            Some(OutputMode::Hdr10Pq)
        );
    }

    #[test]
    fn sdr_display_never_selects_hdr_surface() {
        // 即使适配器广告 HDR 色彩空间，系统 / 显示未处于 HDR 时也只选 SDR 表面。
        let choice = choose_surface(false, |_, _| Some(()));
        let choice = choice.expect("应回退到 SDR");
        assert!(!choice.mode.is_hdr());
        assert_eq!(choice.mode, OutputMode::SdrEncoded);
        assert_eq!(choice.color_space, wgpu::SurfaceColorSpace::Srgb);
    }

    #[test]
    fn sdr_srgb_only_surface_uses_linear_output_mode() {
        let choice = choose_surface(false, |format, color_space| {
            (format == wgpu::TextureFormat::Bgra8UnormSrgb
                && color_space == wgpu::SurfaceColorSpace::Srgb)
                .then_some(())
        });
        let choice = choice.expect("应选中 *Srgb 格式");
        assert_eq!(choice.mode, OutputMode::SdrLinear);
    }

    #[test]
    fn f16_fallback_table_represents_normalized_endpoints() {
        assert_eq!(f32_to_f16_bits(0.0), 0x0000);
        assert_eq!(f32_to_f16_bits(1.0), 0x3c00);
        // 0.5 → 0x3800；65535 归一化 1.0 → f16 1.0。
        assert_eq!(f32_to_f16_bits(0.5), 0x3800);
    }
}
