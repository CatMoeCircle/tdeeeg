//! 钱包卡的公开数据模型与卡片材质。
//!
//! Palette / CardData / TiltState 是调用方使用的数据类型；MaterialLayers / CardMaterial
//! 是各绘制层的最终颜色（由 DEFAULT_WALLET_CARD_MATERIAL 或礼物配色按 OKLCH 拟合推导）
//! sRGB 与 OKLCH 互转、预乘 alpha 插值、加色合成等颜色工具也集中在这里。

use std::f32::consts::PI;

use eframe::egui::Color32;

// ── 公开数据模型 ────────────────────────────────────────────

/// 礼物配色：TDLib 原始 0xRRGGBB 整数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub center: u32,
    pub edge: u32,
    pub accent: u32,
    pub text: u32,
}

impl Palette {
    /// TDLib `upgradedGiftBackdropColors` → 卡片配色。
    ///
    /// 背景礼物决定整张卡的颜色：
    /// `center / edge` 是卡面渐变两端，`symbol` 是符号点阵的填充色，`text` 是卡面文字。
    pub fn from_colors(colors: crate::store::profile::WalletCardColors) -> Self {
        Self {
            center: colors.center,
            edge: colors.edge,
            accent: colors.symbol,
            text: colors.text,
        }
    }
}

/// 卡面贴纸：按 `areaPosition` 百分比贴的一枚礼物。
///
/// 数据来自 `store::profile::WalletCardSticker`；这里只带绘制需要的东西。
pub struct StickerPlacement {
    pub position: crate::store::profile::AreaPosition,
    /// 礼物模型贴纸（文件落盘后才显示；未落盘时整枚不画）。
    pub sticker: Option<crate::store::message::StickerItem>,
}

/// 一张钱包卡的数据（TDLib userFullInfo.ton_wallet_card）。
pub struct CardData<'a> {
    pub address: &'a str,
    pub gram: f64,
    /// 法币估值文本（`≈ US$12.34`，由 `fiat_label` 生成）；None = 汇率未知，卡面不画这一行。
    pub fiat: Option<&'a str>,
    /// 卡面姓名（name，大卡上转大写显示）。
    pub name: &'a str,
    /// 卡面宽度（逻辑 pt），高度按 243/400。
    pub width: f32,
    /// None = 默认 Gram 蓝卡。
    pub palette: Option<Palette>,
    /// 卡面贴纸：贴在卡面纹理之上、文字之下（`.twc-stickers`
    pub stickers: &'a [StickerPlacement],
    /// 卡面符号点阵用的礼物 symbol 贴纸。
    pub symbol: Option<&'a crate::store::message::StickerItem>,
}

/// 指针拖拽产生的 3D 倾斜状态（跨帧保存）。水平 ±34°、垂直 ±26°，松手回零。
#[derive(Clone, Copy, Debug, Default)]
pub struct TiltState {
    pub tilt_x: f32,
    pub tilt_y: f32,
}

// ── 卡片材质─────────────────────

/// 卡片各层最终颜色（已含透明度）。
#[derive(Clone, Copy)]
pub(super) struct MaterialLayers {
    pub(super) edge_top: Color32,
    pub(super) edge_bottom: Color32,
    pub(super) aurora_core: Color32,
    pub(super) aurora_mid: Color32,
    pub(super) rim_core: Color32,
    pub(super) rim_mid: Color32,
    pub(super) rim_bevel: Color32,
    pub(super) sheen_a: Color32,
    pub(super) sheen_b: Color32,
    pub(super) sheen_c: Color32,
    pub(super) chip_tint: Color32,
    pub(super) shadow: Color32,
    pub(super) glow: Color32,
    /// 法币估值文字色。
    pub(super) fiat: Color32,
    pub(super) unit_shadow: Color32,
    pub(super) address: Color32,
    pub(super) stone_shadow: Color32,
}

/// 卡片 3D 材质：背景 / 侧面 / 极光 / 边缘光 / 镜面高光 / 投影。
#[derive(Clone, Copy)]
pub(super) struct CardMaterial {
    #[cfg(test)]
    pub(super) background: Color32,
    pub(super) accent: Color32,
    pub(super) text: Color32,
    /// 卡面符号点阵的填充色：
    /// 深色卡用白色，其余用比卡面深一档、艳一档的同色相同色。
    pub(super) pattern: Color32,
    /// 符号层整体不透明度（蓝卡 0 = 不画，深色礼物卡 0.32 ——）。
    pub(super) pattern_opacity: f32,
    pub(super) layers: MaterialLayers,
}

/// 礼物 backdrop 配色的亮度基准（STOCK 常量）。
#[cfg(test)]
const STOCK_BACKGROUND_RGB: u32 = 0x0079ff;
const STOCK_ACCENT_RGB: u32 = 0x6ddcff;
const STOCK_DARK_RGB: u32 = 0x088fee;
const STOCK_LIGHT_RGB: u32 = 0x16abf9;

/// 蓝卡材质在着色器里的原始线性色。
const STOCK_PALETTE_REFLECTION: [f32; 3] = [0.090, 0.565, 0.965];
const STOCK_PALETTE_SPARK: [f32; 3] = [0.55, 0.8, 1.0];
const STOCK_PALETTE_BEVEL: [f32; 3] = [0.10, 0.36, 0.85];
const STOCK_PALETTE_EDGE: [f32; 3] = [0.014, 0.085, 0.40];
const STOCK_PALETTE_STREAK: [f32; 3] = [0.30, 0.62, 1.0];

const MATERIAL_SATURATION: f32 = 1.6;

/// 默认蓝卡：保持现有观感，不参与礼物取色。
pub(super) fn default_material() -> CardMaterial {
    CardMaterial {
        #[cfg(test)]
        background: rgb(0x0479e6),
        accent: rgb(0x6ddcff),
        text: Color32::WHITE,
        // 默认蓝卡不铺符号点阵。
        pattern: Color32::WHITE,
        pattern_opacity: 0.0,
        layers: MaterialLayers {
            edge_top: rgb(0x0a4d90),
            edge_bottom: rgb(0x052f5c),
            aurora_core: rgba(0x96ebff, 0.34),
            aurora_mid: rgba(0x34a8ff, 0.20),
            rim_core: Color32::from_white_alpha(242),
            rim_mid: rgba(0xaaeeff, 0.62),
            rim_bevel: rgba(0x5ac8ff, 0.16),
            sheen_a: rgba(0x8ce6ff, 0.18),
            sheen_b: Color32::from_white_alpha(41),
            sheen_c: rgba(0x8ce6ff, 0.14),
            chip_tint: rgba(0xd6f0ff, 0.20),
            shadow: rgba(0x00264a, 0.50),
            glow: rgba(0x5cc6ff, 0.32),
            // 默认色 rgb(168 240 255 / 0.95)。
            fiat: rgba(0xa8f0ff, 0.95),
            unit_shadow: rgba(0x002855, 0.34),
            address: rgba(0x0045d0, 0.85),
            stone_shadow: rgba(0x003264, 0.28),
        },
    }
}

pub(super) fn material_for(palette: Option<Palette>) -> CardMaterial {
    match palette {
        None => default_material(),
        Some(palette) => material_from_palette(palette),
    }
}

pub(super) fn material_from_palette(palette: Palette) -> CardMaterial {
    let center = palette.center & 0x00ff_ffff;
    let edge = palette.edge & 0x00ff_ffff;
    let gift = oklch_of(blend_rgb(center, edge, 0.5));
    let hue = ((gift.h * 180.0) / PI + 360.0) % 360.0;
    // 紫 / 丁香色在同样彩度下看起来更淡：300° 附近补一点彩度、压一点明度。
    let violet = (-((hue - 300.0) / 38.0).powi(2)).exp();
    let chroma = clamp((gift.c * 1.5) / 0.155, 0.15, 1.0) * (1.0 + 0.18 * violet);
    let lightness_shift = -0.025 * violet;

    let c = oklch_of(center);
    let e = oklch_of(edge);
    let darkness = clamp((0.6 - (c.l + e.l) * 0.5) / 0.15, 0.0, 1.0);

    let stock_dark = oklch_of(STOCK_DARK_RGB).l;
    let stock_light = oklch_of(STOCK_LIGHT_RGB).l;

    let tint = |stock: u32| -> u32 {
        let reference = oklch_of(stock);
        let position = clamp(
            (reference.l - stock_dark) / (stock_light - stock_dark),
            -2.0,
            3.0,
        );
        let own = e.l - 0.02 + position * (c.l - e.l);
        let lightness = reference.l + (own - reference.l) * darkness + lightness_shift;

        // 永远不要比背景本身艳太多，粉色尤其容易过头。
        let cap = c.c * 1.2 * (reference.c / 0.173);
        let colorfulness =
            (reference.c * chroma).min(cap) * (1.0 - darkness) + c.c * 1.1 * darkness;

        oklch_rgb(clamp(lightness, 0.05, 0.97), colorfulness, gift.h)
    };

    let tint_shown = |tone: [f32; 3]| -> u32 { tint(to_shown(tone)) };

    let accent_of = |color: u32| -> u32 {
        let o = oklch_of(color);
        if o.l >= 0.8 {
            color
        } else {
            oklch_rgb(0.8, o.c, o.h)
        }
    };

    // 符号点阵色：整张卡深到「再也深不下去」才用白色，否则用比卡面深一档、艳一档的同色相。
    let pattern_tone = oklch_of(tint(STOCK_DARK_RGB));
    let dark_card = e.l < 0.2;
    let pattern = if dark_card {
        0xffffff
    } else {
        oklch_rgb(pattern_tone.l * 0.7, pattern_tone.c * 1.4, pattern_tone.h)
    };
    let pattern_opacity = if dark_card { 0.32 } else { 1.0 };

    let reflection = tint_shown(STOCK_PALETTE_REFLECTION);
    let spark = tint_shown(STOCK_PALETTE_SPARK);
    let bevel = tint_shown(STOCK_PALETTE_BEVEL);
    let edge_tone = tint_shown(STOCK_PALETTE_EDGE);
    let streak = tint_shown(STOCK_PALETTE_STREAK);

    #[cfg(test)]
    let background = tint(STOCK_BACKGROUND_RGB);
    let accent = accent_of(tint(STOCK_ACCENT_RGB));
    let text = palette.text & 0x00ff_ffff;

    CardMaterial {
        #[cfg(test)]
        background: rgb(background),
        accent: rgb(accent),
        text: rgb(text),
        pattern: rgb(pattern),
        pattern_opacity,
        layers: MaterialLayers {
            edge_top: rgb(mix_rgb(edge_tone, 0xffffff, 0.08)),
            edge_bottom: rgb(mix_rgb(edge_tone, 0x000000, 0.45)),
            aurora_core: rgba(spark, 0.34),
            aurora_mid: rgba(reflection, 0.20),
            rim_core: rgba(spark, 0.95),
            rim_mid: rgba(accent, 0.62),
            rim_bevel: rgba(bevel, 0.16),
            sheen_a: rgba(reflection, 0.18),
            sheen_b: Color32::from_white_alpha(41),
            sheen_c: rgba(streak, 0.14),
            chip_tint: rgba(spark, 0.20),
            shadow: rgba(edge_tone, 0.50),
            glow: rgba(accent, 0.32),
            // 礼物卡：用 spark 色 95% 不透明。
            fiat: rgba(spark, 0.95),
            unit_shadow: rgba(edge_tone, 0.34),
            address: rgba(text, 0.85),
            stone_shadow: rgba(edge_tone, 0.28),
        },
    }
}

// ── OKLCH 颜色工具（WalletCardMaterials 的拟合口径一致）──

#[derive(Clone, Copy)]
struct Oklch {
    l: f32,
    c: f32,
    h: f32,
}

fn oklch_of(rgb_value: u32) -> Oklch {
    let r = decode(((rgb_value >> 16) & 0xff) as f32 / 255.0);
    let g = decode(((rgb_value >> 8) & 0xff) as f32 / 255.0);
    let b = decode((rgb_value & 0xff) as f32 / 255.0);

    let l = cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
    let m = cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
    let s = cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);

    let lightness = 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s;
    let a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
    let bb = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;

    Oklch {
        l: lightness,
        c: (a * a + bb * bb).sqrt(),
        h: bb.atan2(a),
    }
}

fn oklch_to_linear(lightness: f32, chroma: f32, hue: f32, rgb: &mut [f32; 3]) {
    let a = chroma * hue.cos();
    let b = chroma * hue.sin();

    let mut l = lightness + 0.3963377774 * a + 0.2158037573 * b;
    let mut m = lightness - 0.1055613458 * a - 0.0638541728 * b;
    let mut s = lightness - 0.0894841775 * a - 1.291485548 * b;

    l = l * l * l;
    m = m * m * m;
    s = s * s * s;

    rgb[0] = 4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s;
    rgb[1] = -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s;
    rgb[2] = -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s;
}

fn out_of_gamut(rgb: &[f32; 3]) -> bool {
    rgb[0] < -0.001
        || rgb[0] > 1.001
        || rgb[1] < -0.001
        || rgb[1] > 1.001
        || rgb[2] < -0.001
        || rgb[2] > 1.001
}

/// OKLCH → sRGB；超出色域时逐步降低彩度，保持明度与色相。
fn oklch_rgb(lightness: f32, chroma: f32, hue: f32) -> u32 {
    let mut chroma = chroma;
    let mut rgb = [0.0; 3];
    oklch_to_linear(lightness, chroma, hue, &mut rgb);

    for _ in 0..40 {
        if !out_of_gamut(&rgb) {
            break;
        }
        chroma *= 0.95;
        oklch_to_linear(lightness, chroma, hue, &mut rgb);
    }

    let mut result = 0u32;
    for (index, value) in rgb.iter().enumerate() {
        let channel = (encode(clamp(*value, 0.0, 1.0)) * 255.0 + 0.5).floor() as u32;
        result |= channel << (16 - 8 * index);
    }
    result
}

fn luminance(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn to_shown(tone: [f32; 3]) -> u32 {
    let r = encode(tone[0].max(0.0));
    let g = encode(tone[1].max(0.0));
    let b = encode(tone[2].max(0.0));
    let lum = luminance(r, g, b);
    to_argb([
        lum + (r - lum) * MATERIAL_SATURATION,
        lum + (g - lum) * MATERIAL_SATURATION,
        lum + (b - lum) * MATERIAL_SATURATION,
    ])
}

fn to_argb(color: [f32; 3]) -> u32 {
    let channel = |v: f32| (v * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u32;
    (channel(color[0]) << 16) | (channel(color[1]) << 8) | channel(color[2])
}

fn decode(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn encode(v: f32) -> f32 {
    if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn cbrt(x: f32) -> f32 {
    if x < 0.0 {
        -(-x).powf(1.0 / 3.0)
    } else {
        x.powf(1.0 / 3.0)
    }
}

pub(super) fn clamp(value: f32, min: f32, max: f32) -> f32 {
    value.max(min).min(max)
}

fn blend_rgb(from: u32, to: u32, ratio: f32) -> u32 {
    let mut result = 0u32;
    for shift in [16u32, 8, 0] {
        let a = ((from >> shift) & 0xff) as f32;
        let b = ((to >> shift) & 0xff) as f32;
        let mixed = (a * (1.0 - ratio) + b * ratio).floor() as u32;
        result |= (mixed & 0xff) << shift;
    }
    result
}

pub(super) fn mix_rgb(from: u32, to: u32, ratio: f32) -> u32 {
    let t = clamp(ratio, 0.0, 1.0);
    let channel = |shift: u32| {
        let a = ((from >> shift) & 0xff) as f32;
        let b = ((to >> shift) & 0xff) as f32;
        (a * (1.0 - t) + b * t).round() as u32
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

pub(super) fn rgb(value: u32) -> Color32 {
    Color32::from_rgb(
        ((value >> 16) & 0xff) as u8,
        ((value >> 8) & 0xff) as u8,
        (value & 0xff) as u8,
    )
}

pub(super) fn rgba(value: u32, alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        ((value >> 16) & 0xff) as u8,
        ((value >> 8) & 0xff) as u8,
        (value & 0xff) as u8,
        (alpha * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

/// 在预乘 alpha 空间线性插值（对透明渐隐最自然）。
pub(super) fn color_lerp(from: Color32, to: Color32, t: f32) -> Color32 {
    let t = clamp(t, 0.0, 1.0);
    let [fr, fg, fb, fa] = from.to_array();
    let [tr, tg, tb, ta] = to.to_array();
    let lerp = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(lerp(fr, tr), lerp(fg, tg), lerp(fb, tb), lerp(fa, ta))
}

/// 调整透明度（颜色分量保持原色）。
pub(super) fn set_color_alpha(color: Color32, alpha: f32) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (alpha * 255.0).round().clamp(0.0, 255.0) as u8)
}

pub(super) fn scale_color_alpha(color: Color32, factor: f32) -> Color32 {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (a as f32 * factor).round().clamp(0.0, 255.0) as u8)
}

/// 把一层柔光转成**加色**（近似 CSS `mix-blend-mode: screen`）。
///
/// epaint 的 mesh 混合是预乘 `ONE, ONE_MINUS_SRC_ALPHA`：alpha=0 而 rgb>0 时结果就是
/// `dst + src`，即纯加色。极光 / 锥形反光 / 镜面高光都是 screen，用普通半透明
/// 叠色会先把底图压暗再提亮（卡面整体发灰），必须走这条加色路径。
pub(super) fn additive(color: Color32) -> Color32 {
    // Color32 本身就是**预乘**的：半透明白 (255,255,255,.16) 存的是 (41,41,41,41)。
    // 想要的加色量正是这三个预乘分量，所以直接保留 rgb、把 alpha 置 0 即可
    // （再乘一次 alpha 会把光晕压成几乎看不见，卡面中心就会像实际那样暗一块）。
    let [r, g, b, _] = color.to_array();
    Color32::from_rgba_premultiplied(r, g, b, 0)
}

/// 预乘 alpha 加法（近似 CSS screen：柔光从卡面「加」出来）。
pub(super) fn add_color(base: Color32, glow: Color32) -> Color32 {
    let [br, bg, bb, ba] = base.to_array();
    let [gr, gg, gb, ga] = glow.to_array();
    Color32::from_rgba_premultiplied(
        br.saturating_add(gr),
        bg.saturating_add(gg),
        bb.saturating_add(gb),
        ba.max(ga),
    )
}

pub(super) fn darken_color(color: Color32, amount: f32) -> Color32 {
    if amount <= 0.0 {
        return color;
    }
    let [r, g, b, a] = color.to_array();
    let f = (1.0 - amount).clamp(0.0, 1.0);
    Color32::from_rgba_premultiplied(
        (r as f32 * f) as u8,
        (g as f32 * f) as u8,
        (b as f32 * f) as u8,
        a,
    )
}
