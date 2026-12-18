//! HDR 视频的静态色彩参数与 HDR→SDR 色调映射。
//!
//! Android 的 MediaCodec 直出只把 Y′CbCr 转成 RGB；桌面 FFmpeg 的 8-bit RGBA 路径也
//! 不认识 HDR。PQ/HLG 仍是 HDR 电信号，BT.2020 也还是 BT.2020。本模块把这层转换
//! 独立成可单测的纯数学：
//! - `android_surface` 把 LUT 上传给 GLES，OES 着色器逐像素采样；
//! - 桌面 `hdr_wgpu` 把源编码 16-bit RGB 上传给 wgpu，由 WGSL 在线性光里完成
//!   PQ/HLG → scRGB / HDR10 PQ 或 SDR sRGB 输出；`map_reference` 是同式的 CPU 参考
//!   实现，供单测、Android CPU 回退与桌面 wgpu 不可用时的回退使用。
//!
//! 映射约定（ITU-R BT.2100 / BT.2408 / BT.2390）：
//! - PQ 或 HLG（1000 nit 参考显示）先还原为线性光，以源峰值 1000 nit 归一；
//! - BT.2390 EETF 把峰值压到 SDR 参考白 203 nit，203 nit 以下保留；
//! - 线性 BT.2020 转 BT.709，最后按 sRGB 编码输出 8-bit SDR 帧缓冲。
//! - 只识别随流恒定的传输函数 / 色域；逐帧动态元数据（HDR10+ / Dolby Vision）
//!   不参与曲线计算，按标称 1000 nit 静态峰值处理。

/// SDR 参考白亮度（ITU-R BT.2408），也是 EETF 的目标峰值。
pub const SDR_WHITE_NITS: f32 = 203.0;
/// HDR10 的常用母版峰值、HLG 的标称参考显示峰值。
pub const HDR_NOMINAL_PEAK_NITS: f32 = 1000.0;
/// GPU 与 CPU 共用的 1D LUT 项数；10-bit 输入在其上线性插值。
pub const LUT_SIZE: usize = 1024;

/// 桌面 HDR 视频交给 wgpu 呈现层的一帧。
///
/// `pixels` 是 swscale 转出的满量程 RGBA16LE（源传递函数、源色域下的
/// 非线性 R′G′B′，**未**做色调映射 / 色域转换），`width × height × 4` 个
/// u16。SDR 视频不产生这种帧，仍走原有 egui 纹理路径。
pub struct HdrFrame {
    pub width: u32,
    pub height: u32,
    pub info: HdrInfo,
    pub pixels: Vec<u16>,
    /// Android MediaCodec 8-bit 平面 YUV420P 快路径：解码线程只打包平面，
    /// Y′CbCr→R′G′B′ 与 HDR 映射都在 wgpu 着色器里完成。桌面 / 回退帧为 None，
    /// 此时使用上面的 RGBA16 `pixels`。
    pub yuv420: Option<Yuv420Frame>,
}

/// 平面 4:2:0 8-bit 帧（源传递函数下的非线性 Y′CbCr，BT.2020 / BT.709 NCL）。
/// 每个平面都紧密排列，无行 padding；chroma 平面尺寸为 `(width+1)/2 × (height+1)/2`。
pub struct Yuv420Frame {
    pub width: u32,
    pub height: u32,
    pub limited_range: bool,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    Pq,
    Hlg,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gamut {
    Bt709,
    Bt2020,
}

/// 一路视频流的静态色彩配置。`transfer == None` 表示走原有 SDR 直通，不做任何变换。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HdrInfo {
    pub transfer: Option<Transfer>,
    pub gamut: Gamut,
}

impl HdrInfo {
    pub const SDR: Self = Self {
        transfer: None,
        gamut: Gamut::Bt709,
    };

    pub const fn is_hdr(&self) -> bool {
        self.transfer.is_some()
    }

    /// 着色器的模式号；0 是 SDR 原样直出。
    pub const fn shader_mode(&self) -> i32 {
        let wide = matches!(self.gamut, Gamut::Bt2020);
        match (self.transfer, wide) {
            (None, _) => 0,
            (Some(Transfer::Pq), true) => 1,
            (Some(Transfer::Pq), false) => 3,
            (Some(Transfer::Hlg), true) => 2,
            (Some(Transfer::Hlg), false) => 4,
        }
    }
}

/// 线性光工作空间的 BT.2020 → BT.709（D65）转换矩阵（ITU-R BT.2087）。
pub const BT2020_TO_BT709: [[f32; 3]; 3] = [
    [1.660_491, -0.587_641, -0.072_850],
    [-0.124_550, 1.132_900, -0.008_349],
    [-0.018_151, -0.100_579, 1.118_730],
];

/// HLG 的 BT.2020 亮度系数（OOTF 的系统伽马加权用亮度，不是逐通道）。
const HLG_LUMA: [f32; 3] = [0.2627, 0.6780, 0.0593];

/// SMPTE ST 2084 EOTF：归一化电信号 → 绝对亮度（cd/m²，0..10000）。
pub fn pq_eotf_nits(code: f32) -> f32 {
    let n = code.clamp(0.0, 1.0);
    if n <= 0.0 {
        return 0.0;
    }
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 4096.0 * 128.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 4096.0 * 32.0;
    let c3 = 2392.0 / 4096.0 * 32.0;
    let powered = n.powf(1.0 / m2);
    let numerator = (powered - c1).max(0.0);
    let denominator = c2 - c3 * powered;
    10_000.0 * (numerator / denominator).powf(1.0 / m1)
}

/// SMPTE ST 2084 的逆 EOTF：绝对亮度（cd/m²）→ 归一化电信号。EETF 在 PQ 域运算。
pub fn pq_oetf_nits(nits: f32) -> f32 {
    let l = (nits / 10_000.0).clamp(0.0, 1.0);
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 4096.0 * 128.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 4096.0 * 32.0;
    let c3 = 2392.0 / 4096.0 * 32.0;
    let powered = l.powf(m1);
    ((c1 + c2 * powered) / (1.0 + c3 * powered)).powf(m2)
}

/// ARIB STD-B67 HLG 逆 OETF：电信号 → 场景线性光（0..1）。
pub fn hlg_inverse_oetf(code: f32) -> f32 {
    let e = code.clamp(0.0, 1.0);
    const A: f32 = 0.178_832_77;
    const B: f32 = 0.284_668_92;
    const C: f32 = 0.559_910_73;
    if e <= 0.5 {
        e * e / 3.0
    } else {
        (((e - C) / A).exp() + B) / 12.0
    }
}

/// HLG OOTF 的亮度相关增益 `Y^(γ-1)`（输出峰值归一为 1000 nit，γ = 1.2）。
pub fn hlg_ootf_scale(scene_luma: f32) -> f32 {
    scene_luma.max(0.0).powf(0.2)
}

/// ITU-R BT.2390 EETF（无黑位抬升）：把 `nits` 从源峰值平滑压到 SDR 参考白。
///
/// 在 PQ 域做分段 Hermite 滚降，膝盖以下是恒等映射；这样暗部和中间调不会被压暗，
/// 只有高光滚到 203 nit。返回线性光亮度（cd/m²）。
pub fn bt2390_eetf(nits: f32, source_peak_nits: f32) -> f32 {
    if nits <= 0.0 {
        return 0.0;
    }
    let peak = source_peak_nits.max(SDR_WHITE_NITS);
    let src_max = pq_oetf_nits(peak);
    let dst_max = pq_oetf_nits(SDR_WHITE_NITS);
    let e1 = (pq_oetf_nits(nits) / src_max).min(1.0);
    let max_lum = dst_max / src_max;
    let ks = 1.5 * max_lum - 0.5;
    let e2 = if ks >= 1.0 {
        e1.min(max_lum)
    } else if e1 <= ks {
        e1
    } else {
        let t = (e1 - ks) / (1.0 - ks);
        let t2 = t * t;
        let t3 = t2 * t;
        (2.0 * t3 - 3.0 * t2 + 1.0) * ks
            + (t3 - 2.0 * t2 + t) * (1.0 - ks)
            + (-2.0 * t3 + 3.0 * t2) * max_lum
    };
    pq_eotf_nits(e2 * src_max)
}

/// sRGB / BT.709 显示编码。
pub fn srgb_oetf(linear: f32) -> f32 {
    let x = linear.clamp(0.0, 1.0);
    if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// 三张 1D LUT：输入解码、HLG OOTF 增益、色调映射（源峰值归一 → SDR 白归一）。
#[derive(Clone, Debug)]
pub struct HdrLuts {
    pub decode: Vec<f32>,
    pub scale: Vec<f32>,
    pub tone: Vec<f32>,
}

impl HdrLuts {
    /// 生成适用于该 HDR 配置的 LUT。SDR 配置不生成（GPU 走原样直通）。
    pub fn build(info: HdrInfo) -> Option<Self> {
        let transfer = info.transfer?;
        let peak = HDR_NOMINAL_PEAK_NITS;
        let mut decode = Vec::with_capacity(LUT_SIZE);
        let mut scale = Vec::with_capacity(LUT_SIZE);
        let mut tone = Vec::with_capacity(LUT_SIZE);
        for index in 0..LUT_SIZE {
            let x = index as f32 / (LUT_SIZE - 1) as f32;
            decode.push(match transfer {
                Transfer::Pq => pq_eotf_nits(x) / peak,
                Transfer::Hlg => hlg_inverse_oetf(x),
            });
            scale.push(match transfer {
                Transfer::Hlg => hlg_ootf_scale(x),
                Transfer::Pq => x,
            });
            tone.push(bt2390_eetf(x * peak, peak) / SDR_WHITE_NITS);
        }
        Some(Self {
            decode,
            scale,
            tone,
        })
    }
}

/// 在 1D LUT 上线性插值，和 GLES 的 `texture(u_lut, ...)` 语义一致。
pub fn sample_lut(lut: &[f32], x: f32) -> f32 {
    if lut.is_empty() {
        return 0.0;
    }
    let pos = x.clamp(0.0, 1.0) * (lut.len() - 1) as f32;
    let low = pos.floor() as usize;
    let high = (low + 1).min(lut.len() - 1);
    let t = pos - low as f32;
    lut[low] * (1.0 - t) + lut[high] * t
}

/// 输入必须是 MediaCodec / OES 输出的非线性 RGB 电信号（0..1，源色域）。
/// 返回经色调映射与色域转换后的 SDR sRGB 电信号（0..1）。这是着色器的 CPU 参考实现。
pub fn map_reference(rgb: [f32; 3], info: HdrInfo, luts: &HdrLuts) -> [f32; 3] {
    if !info.is_hdr() {
        return rgb;
    }
    let transfer = match info.transfer {
        Some(transfer) => transfer,
        None => return rgb,
    };
    let mut linear = [
        sample_lut(&luts.decode, rgb[0]),
        sample_lut(&luts.decode, rgb[1]),
        sample_lut(&luts.decode, rgb[2]),
    ];
    if transfer == Transfer::Hlg {
        let luma = HLG_LUMA[0] * linear[0] + HLG_LUMA[1] * linear[1] + HLG_LUMA[2] * linear[2];
        let gain = sample_lut(&luts.scale, luma);
        for channel in &mut linear {
            *channel *= gain;
        }
    }
    for channel in &mut linear {
        *channel = channel.clamp(0.0, 1.0);
    }
    let peak = linear[0].max(linear[1]).max(linear[2]);
    if peak <= 0.0 {
        return [0.0, 0.0, 0.0];
    }
    let mapped = sample_lut(&luts.tone, peak);
    let gain = mapped / peak;
    for channel in &mut linear {
        *channel *= gain;
    }
    if info.gamut == Gamut::Bt2020 {
        let r = linear[0];
        let g = linear[1];
        let b = linear[2];
        linear = [
            BT2020_TO_BT709[0][0] * r + BT2020_TO_BT709[0][1] * g + BT2020_TO_BT709[0][2] * b,
            BT2020_TO_BT709[1][0] * r + BT2020_TO_BT709[1][1] * g + BT2020_TO_BT709[1][2] * b,
            BT2020_TO_BT709[2][0] * r + BT2020_TO_BT709[2][1] * g + BT2020_TO_BT709[2][2] * b,
        ];
    }
    [
        srgb_oetf(linear[0]),
        srgb_oetf(linear[1]),
        srgb_oetf(linear[2]),
    ]
}

/// 桌面 wgpu 不可用时的 CPU 参考回退：把一帧源编码 HDR 信号按与着色器同式的
/// BT.2390 + BT.2020→709 + sRGB 映射成 8-bit `ColorImage`，交给原有 egui/glow 纹理
/// 路径显示。只在独立 wgpu 呈现层创建 / 渲染失败时调用，不参与正常 HDR 路径。
pub fn map_frame_to_sdr(frame: &HdrFrame) -> eframe::egui::ColorImage {
    let width = frame.width as usize;
    let height = frame.height as usize;
    let Some(luts) = HdrLuts::build(frame.info) else {
        return eframe::egui::ColorImage::new(
            [width.max(1), height.max(1)],
            vec![eframe::egui::Color32::BLACK; width.max(1) * height.max(1)],
        );
    };
    if let Some(yuv) = frame.yuv420.as_ref() {
        return map_yuv420_to_sdr(yuv, frame.info, &luts);
    }
    let mut pixels = Vec::with_capacity(width * height);
    for px in frame.pixels.chunks_exact(4) {
        let r = px[0] as f32 / 65535.0;
        let g = px[1] as f32 / 65535.0;
        let b = px[2] as f32 / 65535.0;
        let mapped = map_reference([r, g, b], frame.info, &luts);
        pixels.push(eframe::egui::Color32::from_rgb(
            (mapped[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (mapped[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (mapped[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        ));
    }
    eframe::egui::ColorImage::new([width, height], pixels)
}

/// YUV420P 8-bit → 非线性 R′G′B′（与 WGSL 的 YUV 分支同式，供 CPU 回退）。
fn yuv420_to_encoded(yuv: &Yuv420Frame, x: usize, y: usize, gamut: Gamut) -> [f32; 3] {
    let width = yuv.width as usize;
    let height = yuv.height as usize;
    let cw = width.div_ceil(2);
    let ch = height.div_ceil(2);
    let luma = yuv.y.get(y * width + x).copied().unwrap_or(16) as f32;
    let cx = (x / 2).min(cw.saturating_sub(1));
    let cy = (y / 2).min(ch.saturating_sub(1));
    let cb = yuv.u.get(cy * cw + cx).copied().unwrap_or(128) as f32;
    let cr = yuv.v.get(cy * cw + cx).copied().unwrap_or(128) as f32;
    let (yn, cbn, crn) = if yuv.limited_range {
        (
            (luma - 16.0) / 219.0,
            (cb - 128.0) / 224.0,
            (cr - 128.0) / 224.0,
        )
    } else {
        (luma / 255.0, (cb - 128.0) / 255.0, (cr - 128.0) / 255.0)
    };
    let (r, g, b) = if gamut == Gamut::Bt2020 {
        (
            yn + 1.4746 * crn,
            yn - 0.164553 * cbn - 0.571353 * crn,
            yn + 1.8814 * cbn,
        )
    } else {
        (
            yn + 1.5748 * crn,
            yn - 0.187324 * cbn - 0.468124 * crn,
            yn + 1.8556 * cbn,
        )
    };
    [r, g, b]
}

fn map_yuv420_to_sdr(yuv: &Yuv420Frame, info: HdrInfo, luts: &HdrLuts) -> eframe::egui::ColorImage {
    let width = yuv.width as usize;
    let height = yuv.height as usize;
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let rgb = yuv420_to_encoded(yuv, x, y, info.gamut);
            let mapped = map_reference(rgb, info, luts);
            pixels.push(eframe::egui::Color32::from_rgb(
                (mapped[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                (mapped[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                (mapped[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            ));
        }
    }
    eframe::egui::ColorImage::new([width, height], pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PQ_WIDE: HdrInfo = HdrInfo {
        transfer: Some(Transfer::Pq),
        gamut: Gamut::Bt2020,
    };
    const HLG_WIDE: HdrInfo = HdrInfo {
        transfer: Some(Transfer::Hlg),
        gamut: Gamut::Bt2020,
    };
    const PQ_NARROW: HdrInfo = HdrInfo {
        transfer: Some(Transfer::Pq),
        gamut: Gamut::Bt709,
    };

    fn close(a: f32, b: f32, tolerance: f32) {
        assert!(
            (a - b).abs() <= tolerance,
            "expected {b} ± {tolerance}, got {a}"
        );
    }

    #[test]
    fn pq_eotf_matches_smpte_2084_reference_points() {
        close(pq_eotf_nits(0.0), 0.0, 1e-6);
        close(pq_eotf_nits(0.508), 100.0, 0.3);
        close(pq_eotf_nits(0.751_827), 1000.0, 0.5);
        close(pq_eotf_nits(1.0), 10_000.0, 1.0);
    }

    #[test]
    fn pq_oetf_round_trips_eotf() {
        for nits in [0.01, 1.0, 50.0, 203.0, 1000.0, 10_000.0] {
            close(
                pq_eotf_nits(pq_oetf_nits(nits)),
                nits,
                nits.max(0.01) * 1e-4,
            );
        }
    }

    #[test]
    fn hlg_inverse_oetf_is_continuous_at_breakpoint_and_reference_white() {
        close(hlg_inverse_oetf(0.0), 0.0, 1e-7);
        close(hlg_inverse_oetf(0.5), 1.0 / 12.0, 1e-6);
        close(hlg_inverse_oetf(0.5 + 1e-4), 1.0 / 12.0 + 1e-4 / 3.0, 1e-5);
        let scene = hlg_inverse_oetf(0.75);
        let nits = scene * hlg_ootf_scale(scene) * HDR_NOMINAL_PEAK_NITS;
        close(nits, 203.15, 0.5);
        let peak = hlg_inverse_oetf(1.0);
        close(
            peak * hlg_ootf_scale(peak) * HDR_NOMINAL_PEAK_NITS,
            1000.0,
            0.2,
        );
    }

    #[test]
    fn bt2390_eetf_is_monotonic_and_maps_peak_to_sdr_white() {
        let mut last = -1.0;
        for nits in [
            0.0, 0.1, 1.0, 10.0, 50.0, 100.0, 203.0, 500.0, 1000.0, 4000.0, 10_000.0,
        ] {
            let mapped = bt2390_eetf(nits, HDR_NOMINAL_PEAK_NITS);
            assert!(
                mapped >= last,
                "{nits} nits mapped backwards: {last} -> {mapped}"
            );
            // f32 的 PQ 往返在峰值有约 0.005 nit 的舍入误差。
            assert!(
                mapped <= SDR_WHITE_NITS + 0.05,
                "{nits} nits overflowed: {mapped}"
            );
            last = mapped;
        }
        close(bt2390_eetf(1000.0, 1000.0), SDR_WHITE_NITS, 0.05);
        // 膝盖以下恒等：暗部 / 中间调不被压暗。
        for nits in [0.5, 10.0] {
            close(bt2390_eetf(nits, 1000.0), nits, 0.02);
        }
        close(bt2390_eetf(100.0, 1000.0), 99.36, 0.05);
        // 高光滚降：203 nit 漫反射白只轻微压缩，不是硬切到白。
        let white = bt2390_eetf(203.0, 1000.0);
        assert!(white > 140.0 && white < 180.0, "203 nit mapped to {white}");
    }

    #[test]
    fn sdr_config_keeps_legacy_passthrough_mode() {
        assert!(!HdrInfo::SDR.is_hdr());
        assert_eq!(HdrInfo::SDR.shader_mode(), 0);
        assert!(HdrLuts::build(HdrInfo::SDR).is_none());
        let rgb = [0.2, 0.5, 0.8];
        assert_eq!(
            map_reference(rgb, HdrInfo::SDR, &HdrLuts::build(PQ_WIDE).unwrap()),
            rgb
        );
    }

    #[test]
    fn shader_mode_distinguishes_transfer_and_gamut() {
        assert_eq!(PQ_WIDE.shader_mode(), 1);
        assert_eq!(HLG_WIDE.shader_mode(), 2);
        assert_eq!(PQ_NARROW.shader_mode(), 3);
        assert_eq!(
            HdrInfo {
                transfer: Some(Transfer::Hlg),
                gamut: Gamut::Bt709
            }
            .shader_mode(),
            4
        );
    }

    #[test]
    fn pq_reference_white_and_black_map_to_sdr_range() {
        let luts = HdrLuts::build(PQ_WIDE).unwrap();
        let black = map_reference([0.0, 0.0, 0.0], PQ_WIDE, &luts);
        assert_eq!(black, [0.0, 0.0, 0.0]);
        let code_203 = pq_oetf_nits(203.0);
        let code_1000 = pq_oetf_nits(1000.0);
        let white = map_reference([code_1000; 3], PQ_WIDE, &luts);
        for channel in white {
            close(channel, 1.0, 0.004);
        }
        let diffuse = map_reference([code_203; 3], PQ_WIDE, &luts);
        for channel in diffuse {
            close(channel, 0.898, 0.01);
        }
        // 不能把 PQ 码值直接当 SDR：1000 nit 的码值约 0.75，直通会让高光变灰。
        assert!(code_1000 < 0.8 && white[0] > 0.99);
    }

    #[test]
    fn hdr_frame_cpu_fallback_matches_reference_for_diffuse_white() {
        let code = (pq_oetf_nits(203.0).clamp(0.0, 1.0) * 65535.0).round() as u16;
        let frame = HdrFrame {
            width: 1,
            height: 1,
            info: PQ_WIDE,
            pixels: vec![code, code, code, u16::MAX],
            yuv420: None,
        };
        let image = map_frame_to_sdr(&frame);
        assert_eq!(image.resolution(), [1, 1]);
        let expected = map_reference(
            [code as f32 / 65535.0; 3],
            PQ_WIDE,
            &HdrLuts::build(PQ_WIDE).unwrap(),
        );
        let pixel = image.pixels()[0];
        let actual = [pixel.r(), pixel.g(), pixel.b()];
        for (got, want) in actual.into_iter().zip(expected) {
            let want = (want.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            assert!(got.abs_diff(want) <= 1, "got {got}, want {want}");
        }
        assert!(
            actual[0] > 200,
            "203 nit PQ diffuse white too dark: {actual:?}"
        );
    }

    #[test]
    fn yuv420_frame_cpu_fallback_maps_white() {
        let frame = HdrFrame {
            width: 1,
            height: 1,
            info: HLG_WIDE,
            pixels: Vec::new(),
            yuv420: Some(Yuv420Frame {
                width: 1,
                height: 1,
                limited_range: true,
                y: vec![235],
                u: vec![128],
                v: vec![128],
            }),
        };
        let image = map_frame_to_sdr(&frame);
        assert_eq!(image.resolution(), [1, 1]);
        let pixel = image.pixels()[0];
        assert!(
            pixel.r() > 200 && pixel.g() > 200 && pixel.b() > 200,
            "limited-range YUV420P white should map to SDR white: {pixel:?}"
        );
    }

    #[test]
    fn hlg_reference_white_and_peak_map_to_sdr_range() {
        let luts = HdrLuts::build(HLG_WIDE).unwrap();
        let peak = map_reference([1.0, 1.0, 1.0], HLG_WIDE, &luts);
        for channel in peak {
            close(channel, 1.0, 0.01);
        }
        let diffuse = map_reference([0.75, 0.75, 0.75], HLG_WIDE, &luts);
        for channel in diffuse {
            close(channel, 0.898, 0.02);
        }
        assert!(
            diffuse[0] > 0.75,
            "HLG 75% should not be treated as SDR 75%"
        );
    }

    #[test]
    fn wide_gamut_conversion_preserves_neutral_and_tames_bt2020_green() {
        let wide = HdrLuts::build(PQ_WIDE).unwrap();
        let narrow = HdrLuts::build(PQ_NARROW).unwrap();
        let grey_code = pq_oetf_nits(100.0);
        let wide_grey = map_reference([grey_code; 3], PQ_WIDE, &wide);
        let narrow_grey = map_reference([grey_code; 3], PQ_NARROW, &narrow);
        for index in 0..3 {
            close(wide_grey[index], narrow_grey[index], 0.004);
        }
        // BT.2020 绿原色换算到 BT.709 后 R/B 为负 → 钳位，G 仍为高光。
        let green_code = pq_oetf_nits(203.0);
        let mapped = map_reference([0.0, green_code, 0.0], PQ_WIDE, &wide);
        assert!(mapped[1] > mapped[0] && mapped[1] > mapped[2]);
        assert!(mapped.iter().all(|c| (0.0..=1.0).contains(c)));
        // 不用 2020→709 矩阵时同一 green 原色更纯（R/B 分量不同），证明色域转换确实生效。
        let unmanaged = map_reference([0.0, green_code, 0.0], PQ_NARROW, &narrow);
        assert!(unmanaged[0] != mapped[0] || unmanaged[1] != mapped[1]);
    }

    #[test]
    fn luts_have_expected_shape_and_monotonic_tone_curve() {
        for info in [PQ_WIDE, HLG_WIDE] {
            let luts = HdrLuts::build(info).unwrap();
            assert_eq!(luts.decode.len(), LUT_SIZE);
            assert_eq!(luts.scale.len(), LUT_SIZE);
            assert_eq!(luts.tone.len(), LUT_SIZE);
            let mut last = -1.0;
            for value in &luts.tone {
                assert!(value.is_finite() && (0.0..=1.000_1).contains(value));
                assert!(*value >= last - 1e-6);
                last = *value;
            }
            assert!(luts.decode.iter().all(|v| v.is_finite()));
        }
    }
}
