// HDR 视频专用全屏呈现着色器（独立 wgpu 窗口，不参与 egui/glow 主界面）。
//
// 输入有两条路（u.input_mode）：0 = RGBA16 源编码 R′G′B′（桌面 / Android 的
// swscale 回退）；1 / 2 = Android MediaCodec 的 8-bit 平面 YUV420P（limited /
// full range），片元内先按 BT.2020（或 BT.709）NCL 转成源传递函数下的 R′G′B′。
// 输入没有任何 CPU 色调映射。片元着色器在线性光里完成：
//   PQ / HLG 解码 → 绝对亮度（cd/m²）→ BT.2390 EETF 到目标峰值 → 目标输出编码。
// 输出模式由 uniform 选择，与表面格式 / SurfaceColorSpace 一一对应：
//   0 = SDR 8-bit 非 sRGB 表面，着色器做 sRGB OETF（手动编码）
//   1 = SDR *Srgb 表面，输出线性 709，硬件写 sRGB
//   2 = scRGB（Rgba16Float + ExtendedSrgbLinear）：线性 709，1.0 = 当前系统 SDR 白
//   3 = HDR10 PQ（Rgb10a2Unorm + Bt2100Pq）：BT.2020 + PQ 编码，交给系统/面板

struct Uniforms {
    // 1 = PQ（ST 2084），2 = HLG（ARIB STD-B67）；SDR 视频不会走这个管线。
    source_transfer: f32,
    // 1 = BT.2020 源色域，0 = BT.709 源色域。
    source_gamut: f32,
    // 0..3 见文件头注释。
    output_mode: f32,
    // 目标峰值（cd/m²）：SDR = 203，HDR = 面板 / 系统报告的峰值。
    target_peak_nits: f32,
    // 源内容标称峰值（HDR10 常用 1000 nit 静态曲线）。
    source_peak_nits: f32,
    // scRGB 输出 1.0 对应的绝对亮度（系统 SDR 白，cd/m²）。
    sdr_white_nits: f32,
    // 0 = RGBA16，1 = YUV420P limited range，2 = YUV420P full range。
    input_mode: f32,
    // 源画面宽高比 / 目标交换链宽高比：不一致时居中 contain（黑边），不拉伸。
    source_aspect: f32,
    target_aspect: f32,
    _pad1: f32,
    _pad2: f32,
    _pad3: f32,
}

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var video_tex: texture_2d<f32>;
@group(0) @binding(2) var video_sampler: sampler;
@group(0) @binding(3) var y_tex: texture_2d<f32>;
@group(0) @binding(4) var u_tex: texture_2d<f32>;
@group(0) @binding(5) var v_tex: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VsOut {
    // 覆盖整个交换链的大三角形；uv (0,0) 是源纹理左上角。
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(2.0, 1.0),
        vec2<f32>(0.0, -1.0),
    );
    var out: VsOut;
    out.pos = vec4<f32>(positions[index], 0.0, 1.0);
    out.uv = uvs[index];
    return out;
}

// SMPTE ST 2084 EOTF：归一化 PQ 电信号 → 绝对亮度（cd/m²，0..10000）。
fn pq_eotf_nits(code: vec3<f32>) -> vec3<f32> {
    let n = clamp(code, vec3<f32>(0.0), vec3<f32>(1.0));
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 4096.0 * 128.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 4096.0 * 32.0;
    let c3 = 2392.0 / 4096.0 * 32.0;
    let powered = pow(n, vec3<f32>(1.0 / m2));
    let numerator = max(powered - vec3<f32>(c1), vec3<f32>(0.0));
    let denominator = vec3<f32>(c2) - vec3<f32>(c3) * powered;
    return vec3<f32>(10000.0) * pow(numerator / denominator, vec3<f32>(1.0 / m1));
}

fn pq_eotf_nits_scalar(code: f32) -> f32 {
    let n = clamp(code, 0.0, 1.0);
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 4096.0 * 128.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 4096.0 * 32.0;
    let c3 = 2392.0 / 4096.0 * 32.0;
    let powered = pow(n, 1.0 / m2);
    let numerator = max(powered - c1, 0.0);
    let denominator = c2 - c3 * powered;
    return 10000.0 * pow(numerator / denominator, 1.0 / m1);
}

// SMPTE ST 2084 逆 EOTF：绝对亮度（cd/m²）→ 归一化 PQ 电信号。
fn pq_oetf_nits_scalar(nits: f32) -> f32 {
    let l = clamp(nits / 10000.0, 0.0, 1.0);
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 4096.0 * 128.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 4096.0 * 32.0;
    let c3 = 2392.0 / 4096.0 * 32.0;
    let powered = pow(l, m1);
    return pow((c1 + c2 * powered) / (1.0 + c3 * powered), m2);
}

// ARIB STD-B67 HLG 逆 OETF：每个通道从电信号还原场景线性光（0..1）。
fn hlg_inverse_oetf(code: vec3<f32>) -> vec3<f32> {
    let a = 0.17883277;
    let b = 0.28466892;
    let c = 0.55991073;
    let low = code * code / vec3<f32>(3.0);
    let high = (exp((code - vec3<f32>(c)) / vec3<f32>(a)) + vec3<f32>(b)) / vec3<f32>(12.0);
    return select(high, low, code <= vec3<f32>(0.5));
}

// ITU-R BT.2390 EETF（黑位不抬升）：把 nits 从 source_peak 平滑压到 target_peak。
// target_peak >= source_peak 时退化为 clamp 到 source_peak（不做高光压缩）。
fn bt2390_eetf(nits: f32, source_peak: f32, target_peak: f32) -> f32 {
    if nits <= 0.0 {
        return 0.0;
    }
    let src_peak = max(source_peak, 1.0);
    let dst_peak = max(target_peak, 1.0);
    let src_max = pq_oetf_nits_scalar(src_peak);
    let dst_max = pq_oetf_nits_scalar(dst_peak);
    let pq = pq_oetf_nits_scalar(nits);
    let e1 = min(pq / src_max, 1.0);
    let max_lum = dst_max / src_max;
    let ks = 1.5 * max_lum - 0.5;
    var e2 = e1;
    if ks >= 1.0 {
        e2 = min(e1, max_lum);
    } else if e1 > ks {
        let t = (e1 - ks) / (1.0 - ks);
        let t2 = t * t;
        let t3 = t2 * t;
        e2 = (2.0 * t3 - 3.0 * t2 + 1.0) * ks
            + (t3 - 2.0 * t2 + t) * (1.0 - ks)
            + (-2.0 * t3 + 3.0 * t2) * max_lum;
    }
    return pq_eotf_nits_scalar(e2 * src_max);
}

// ITU-R BT.2087 BT.2020 → BT.709（D65）线性矩阵，与 src/media/hdr.rs 同系数。
fn bt2020_to_bt709(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        1.660491 * rgb.r - 0.587641 * rgb.g - 0.072850 * rgb.b,
        -0.124550 * rgb.r + 1.132900 * rgb.g - 0.008349 * rgb.b,
        -0.018151 * rgb.r - 0.100579 * rgb.g + 1.118730 * rgb.b,
    );
}

fn srgb_oetf(linear: vec3<f32>) -> vec3<f32> {
    let x = clamp(linear, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = x * vec3<f32>(12.92);
    let high = vec3<f32>(1.055) * pow(x, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(high, low, x <= vec3<f32>(0.0031308));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // 保持画面宽高比：Android 为避开控制条收窄 SurfaceView 时也只会出现黑边，
    // 不把整个人像 / 视频压扁；控制层自动隐藏后矩形恢复、黑边消失。
    let source_aspect = max(u.source_aspect, 0.0001);
    let target_aspect = max(u.target_aspect, 0.0001);
    var uv = in.uv;
    if target_aspect > source_aspect {
        uv = (in.uv - vec2<f32>(0.5)) * vec2<f32>(target_aspect / source_aspect, 1.0) + vec2<f32>(0.5);
    } else {
        uv = (in.uv - vec2<f32>(0.5)) * vec2<f32>(1.0, source_aspect / target_aspect) + vec2<f32>(0.5);
    }
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    // 源信号：统一还原为 0..1 的源传递函数下非线性 R′G′B′。
    let input_mode = i32(round(u.input_mode));
    var encoded: vec3<f32>;
    if input_mode >= 1 {
        let y_sample = textureSample(y_tex, video_sampler, uv).r;
        let u_sample = textureSample(u_tex, video_sampler, uv).r;
        let v_sample = textureSample(v_tex, video_sampler, uv).r;
        var yy: f32;
        var cb: f32;
        var cr: f32;
        if input_mode == 1 {
            // BT.2100 窄范围：Y 16..235，Cb/Cr 16..240，中心 128。
            yy = (y_sample - 16.0 / 255.0) * (255.0 / 219.0);
            cb = (u_sample - 128.0 / 255.0) * (255.0 / 224.0);
            cr = (v_sample - 128.0 / 255.0) * (255.0 / 224.0);
        } else {
            yy = y_sample;
            cb = u_sample - 128.0 / 255.0;
            cr = v_sample - 128.0 / 255.0;
        }
        if u.source_gamut > 0.5 {
            // BT.2020 NCL（Kr=0.2627，Kb=0.0593，Kg=0.6780）。
            encoded = vec3<f32>(
                yy + 1.4746 * cr,
                yy - 0.164553 * cb - 0.571353 * cr,
                yy + 1.8814 * cb,
            );
        } else {
            // BT.709 NCL（Kr=0.2126，Kb=0.0722，Kg=0.7152）。
            encoded = vec3<f32>(
                yy + 1.5748 * cr,
                yy - 0.187324 * cb - 0.468124 * cr,
                yy + 1.8556 * cb,
            );
        }
    } else {
        // RGBA16Unorm 采样后是 0..1 的源编码非线性 R′G′B′。
        encoded = textureSample(video_tex, video_sampler, uv).rgb;
    }
    let clamped_encoded = clamp(encoded, vec3<f32>(0.0), vec3<f32>(1.0));
    let is_pq = u.source_transfer < 1.5;
    let source_luts = vec3<f32>(0.2627, 0.6780, 0.0593);

    // 1) 还原到绝对线性亮度（BT.2020 / 源色域，cd/m²）。
    var linear_nits: vec3<f32>;
    if is_pq {
        linear_nits = pq_eotf_nits(clamped_encoded);
    } else {
        let scene = hlg_inverse_oetf(clamped_encoded);
        let scene_luma = dot(scene, source_luts);
        // BT.2100 HLG OOTF：显示线性光 = 场景线性光 × Y^(γ-1)，γ=1.2，峰值归 1000 nit。
        linear_nits = scene * pow(max(scene_luma, 0.0), 0.2) * vec3<f32>(1000.0);
    }

    // 2) 以最大通道统一增益做 BT.2390 高光滚降到目标峰值（保持三通道比例 / 色相）。
    let peak = max(linear_nits.r, max(linear_nits.g, linear_nits.b));
    var mapped_nits = vec3<f32>(0.0);
    if peak > 0.00001 {
        let mapped_peak = bt2390_eetf(peak, u.source_peak_nits, u.target_peak_nits);
        mapped_nits = linear_nits * (mapped_peak / peak);
    }

    // 3) 按输出交换链语义编码。
    let mode = i32(round(u.output_mode));
    if mode == 2 {
        // scRGB：BT.709 线性扩展色域，1.0 = 系统 SDR 白；允许 >1 表示高光。
        var rgb = mapped_nits;
        if u.source_gamut > 0.5 {
            rgb = bt2020_to_bt709(rgb);
        }
        rgb = clamp(rgb / vec3<f32>(max(u.sdr_white_nits, 1.1547)), vec3<f32>(0.0), vec3<f32>(64.0));
        return vec4<f32>(rgb, 1.0);
    }
    if mode == 3 {
        // HDR10 PQ：保持 BT.2020，直接编码到封装 / 面板的绝对 PQ 电信号。
        let rgb = clamp(mapped_nits, vec3<f32>(0.0), vec3<f32>(10000.0));
        return vec4<f32>(
            vec3<f32>(
                pq_oetf_nits_scalar(rgb.r),
                pq_oetf_nits_scalar(rgb.g),
                pq_oetf_nits_scalar(rgb.b),
            ),
            1.0,
        );
    }
    var rgb709 = mapped_nits;
    if u.source_gamut > 0.5 {
        rgb709 = bt2020_to_bt709(mapped_nits);
    }
    let relative = clamp(rgb709 / vec3<f32>(max(u.target_peak_nits, 1.0)), vec3<f32>(0.0), vec3<f32>(1.0));
    if mode == 1 {
        // SDR *Srgb 交换链：硬件写 sRGB OETF，着色器提交线性光。
        return vec4<f32>(relative, 1.0);
    }
    // SDR 非 sRGB 交换链：着色器自己编码 sRGB，直接写 0..1 的非线性值。
    return vec4<f32>(srgb_oetf(relative), 1.0);
}
