//! 用户评级等级徽章：把等级画成徽章图形（等级数字从形状里镂空）。
//!
//! 数据来自 `crate::data::profile_rating`（由 `scripts/gen-profile-rating.mjs` 生成）
//!
//! - 72×72 viewBox，取「不超过当前等级的最大档」的那张图形（1~10 / 20 / 30 … 90）；
//! - 等级数字不是**画上去的文字**，而是从图形里**镂空**出来的洞。用 SVG luminance mask
//! （蒙版里填黑、形状填白、数字再填黑），用几何 XOR（`CombineWith(Xor)`）
//!   这里用 tiny-skia 的 `DestinationOut` 擦除，语义与两者一致，还自带抗锯齿边缘；
//! - 颜色跟随主题，所以贴图存成白色 + alpha，绘制时用 tint 上色。
//!
//! 为什么不用 SVG `<text>`：resvg 的文本特性要额外拉进字形解析与字体解析，且每个等级
//! 每次分辨率变化都要重新解说字形；本项目已经有 ttf-parser，直接用系统粗体面的字形轮廓
//! 组 path 更省也更可控（字体面由 `theme` 在启动时选好）。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use eframe::egui::{self, Color32, Pos2, Rect, Ui};
use resvg::tiny_skia::{self, FillRule, Paint, Path, Pixmap, Shader, Transform};

use crate::data::profile_rating::{level_for, Level};

/// 徽章图形的 viewBox 边长。
const VIEWBOX: f32 = 72.0;
/// 等级数字字号（viewBox 单位）。
const GLYPH_SIZE: f32 = 27.0;
/// 数字基线 y（viewBox 单位）。
const GLYPH_BASELINE: f32 = 46.0;
/// 贴图边长范围（物理像素），与 Lucide 图标同口径。
const MIN_TEX: u32 = 8;
const MAX_TEX: u32 = 256;

/// 解析一次的形状 path 缓存（key = 等级档位的 `number`，负等级是 -1）。
static SHAPES: OnceLock<Mutex<HashMap<i32, Option<Arc<Path>>>>> = OnceLock::new();

/// 在 `rect` 里绘制等级徽章。
///
/// `level` 直接传 TDLib 的 `userFullInfo.rating.level`（负数也是合法等级）；
/// 等级 0 / 没有评级时什么都不画（此时控件尺寸为 0，不占位）。
pub fn paint(ui: &Ui, level: i32, rect: Rect, color: Color32) {
    let side = rect.width().min(rect.height());
    if !(side > 0.0) {
        return;
    }
    let Some(data) = level_for(level) else {
        return;
    };
    // 按物理像素取整到 4px 桶：同一等级同一尺寸只光栅化一次。
    let px = ((side * ui.ctx().pixels_per_point()).round() as u32).clamp(MIN_TEX, MAX_TEX);
    let px = ((px + 3) / 4) * 4;
    let tex = texture(ui, data.number, glyph_text(level), px);
    let square = Rect::from_center_size(rect.center(), egui::Vec2::splat(side));
    ui.painter().image(
        tex.id(),
        square,
        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
        color,
    );
}

/// 徽章里要镂空的文字：负等级刻感叹号，正等级刻等级数字（计算）。
fn glyph_text(level: i32) -> String {
    if level < 0 {
        "!".to_string()
    } else {
        level.to_string()
    }
}

/// 取（或光栅化）某等级、某物理尺寸的贴图。
fn texture(ui: &Ui, number: i32, text: String, px: u32) -> egui::TextureHandle {
    let id = egui::Id::unique(("profile_rating_tex", number, text.clone(), px));
    if let Some(tex) = ui.ctx().data_mut(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return tex;
    }
    // 降级：贴图分配失败时返回一张 1x1 透明贴图，徽章本帧不可见但不会 panic。
    let image = rasterize(number, Some(&text), px).unwrap_or_else(transparent_image);
    let tex = ui.ctx().load_texture(
        format!("profile-rating-{number}-{px}"),
        image,
        egui::TextureOptions::LINEAR,
    );
    ui.ctx().data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

/// 降级用：1x1 全透明图像，贴到哪都看不见，但让调用方有合法返回值。
fn transparent_image() -> egui::ColorImage {
    egui::ColorImage::from_rgba_premultiplied([1, 1], &[0, 0, 0, 0])
}

/// 光栅化：画徽章形状，再把 `text` 镂空掉；结果是「白色 + alpha」，绘制时按主题色 tint。
/// 分配失败返回 None（调用方退化成透明贴图）。
fn rasterize(number: i32, text: Option<&str>, px: u32) -> Option<egui::ColorImage> {
    let scale = px as f32 / VIEWBOX;
    let glyph = text.and_then(|text| glyph_path(text, scale));
    rasterize_with_glyph(number, glyph, px)
}

/// 光栅化的实体部分：形状 + 可选的待镂空轮廓；把字形来源与擦除流程解耦，
/// 便于单测验证「系统字体不可用时的兜底轮廓」同样能真正挖出数字。
fn rasterize_with_glyph(number: i32, glyph: Option<Path>, px: u32) -> Option<egui::ColorImage> {
    let scale = px as f32 / VIEWBOX;
    // 降级：贴图分配失败（内存不足 / 尺寸非法）返回 None，调用方退化成透明贴图。
    let Some(mut pixmap) = Pixmap::new(px, px) else {
        eprintln!("[rating-badge] 等级徽章贴图分配失败（{px}px），本帧不画徽章");
        return None;
    };

    if let Some(shape) = shape(number) {
        let white = Paint {
            shader: Shader::SolidColor(tiny_skia::Color::WHITE),
            anti_alias: true,
            ..Default::default()
        };
        pixmap.fill_path(
            &shape,
            &white,
            FillRule::EvenOdd,
            Transform::from_scale(scale, scale),
            None,
        );

        if let Some(glyph) = glyph {
            // 擦除而非覆盖：数字位置留成透明洞，透出徽章后面的背景。
            let erase = Paint {
                blend_mode: tiny_skia::BlendMode::DestinationOut,
                ..white
            };
            pixmap.fill_path(
                &glyph,
                &erase,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }

    Some(egui::ColorImage::from_rgba_premultiplied(
        [px as usize, px as usize],
        pixmap.data(),
    ))
}

/// 取（或解析）某档位的内层形状；解析失败也缓存，避免每帧重试。
fn shape(number: i32) -> Option<Arc<Path>> {
    let cache = SHAPES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
    if !map.contains_key(&number) {
        let parsed = level_for_shape(number)
            .and_then(|level| parse_svg_path(level.inner))
            .map(Arc::new);
        map.insert(number, parsed);
    }
    map.get(&number).and_then(|p| p.clone())
}

/// 按档位号找到对应的形状数据。
fn level_for_shape(number: i32) -> Option<&'static Level> {
    if number < 0 {
        Some(&crate::data::profile_rating::MINUS)
    } else {
        crate::data::profile_rating::LEVELS
            .iter()
            .find(|l| l.number == number)
    }
}

/// 把 SVG path 的 `d` 字符串解析成 tiny-skia 的 Path。
///
/// 不自己 token 化：包一层最小 SVG 交给 usvg（resvg 的解析器，已在依赖里）解析，
/// 与 `ui::components::icons` 处理 Lucide 图标是同一套做法。
fn parse_svg_path(d: &str) -> Option<Path> {
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 72 72\"><path d=\"{d}\"/></svg>"
    );
    let tree =
        resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default()).ok()?;
    match tree.root().children().first()? {
        resvg::usvg::Node::Path(path) => Some(path.data().clone()),
        _ => None,
    }
}

/// 等级数字（或负等级的 `!`）在 viewBox 坐标里的轮廓 path。
///
/// `scale` 是贴图倍率：字形按 viewBox 单位组好，最后整体乘一次，x/y 不用分别换算。
fn glyph_path(text: &str, scale: f32) -> Option<Path> {
    if let Some(face) = crate::theme::rating_font_face() {
        if let Some(path) = glyph_path_with(face, text, scale) {
            return Some(path);
        }
    }
    // 兜底字体（随包 apple.ttf）没有 ASCII `!`：负等级用自绘的感叹号轮廓，
    // 不能因为缺一个字形就让整枚徽章退化成实心块。
    if text == "!" {
        return fallback_bang_path(scale);
    }
    None
}

/// 用指定字体面排出一段文字的字形轮廓 path（坐标已按 `scale` 放大）。
fn glyph_path_with(face: &ttf_parser::Face<'_>, text: &str, scale: f32) -> Option<Path> {
    let units = f32::from(face.units_per_em());
    if units <= 0.0 {
        return None;
    }
    // 字号是 viewBox 单位，先换算成字体单位，最后整体乘贴图倍率。
    let unit_scale = GLYPH_SIZE / units;

    // 逐字取轮廓：先按 horizontal advance 累加宽度，再整体按「居中」回移。
    let mut placed = Vec::new();
    let mut total = 0.0f32;
    for ch in text.chars() {
        let gid = face.glyph_index(ch)?;
        placed.push((gid, total));
        total += f32::from(face.glyph_hor_advance(gid).unwrap_or(0)) * unit_scale;
    }

    let mut builder = GlyphBuilder {
        builder: tiny_skia::PathBuilder::new(),
        scale: unit_scale,
        origin_x: VIEWBOX * 0.5 - total * 0.5,
        cursor: 0.0,
    };
    for (gid, dx) in placed {
        builder.cursor = dx;
        face.outline_glyph(gid, &mut builder)?;
    }

    builder
        .builder
        .finish()?
        .transform(Transform::from_scale(scale, scale))
}

/// 负等级感叹号的兜底轮廓（72×72 viewBox：竖条 + 圆点，居中）。
fn fallback_bang_path(scale: f32) -> Option<Path> {
    let mut d = String::from("M32.6,23.5 H39.4 L38.3,44.5 H33.7 Z ");
    d.push_str(
        "M36,47.6 C38.1,47.6 39.8,49.3 39.8,51.4 C39.8,53.5 38.1,55.2 36,55.2 C33.9,55.2 32.2,53.5 32.2,51.4 C32.2,49.3 33.9,47.6 36,47.6 Z",
    );
    parse_svg_path(&d)?.transform(Transform::from_scale(scale, scale))
}

/// 把 ttf-parser 的字形轮廓写进 tiny-skia 的 PathBuilder。
struct GlyphBuilder {
    builder: tiny_skia::PathBuilder,
    /// 字体单位 → viewBox 单位。
    scale: f32,
    /// 文本整体居中后的左边界（viewBox 单位）。
    origin_x: f32,
    /// 当前字形相对行首的横向偏移（viewBox 单位）。
    cursor: f32,
}

impl GlyphBuilder {
    /// 字体坐标（y 朝上）→ viewBox 坐标（y 朝下，基线 `GLYPH_BASELINE`）。
    fn map(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.origin_x + self.cursor + x * self.scale,
            GLYPH_BASELINE - y * self.scale,
        )
    }
}

impl ttf_parser::OutlineBuilder for GlyphBuilder {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.map(x, y);
        self.builder.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.map(x, y);
        self.builder.line_to(x, y);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (x1, y1) = self.map(x1, y1);
        let (x, y) = self.map(x, y);
        self.builder.quad_to(x1, y1, x, y);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (x1, y1) = self.map(x1, y1);
        let (x2, y2) = self.map(x2, y2);
        let (x, y) = self.map(x, y);
        self.builder.cubic_to(x1, y1, x2, y2, x, y);
    }

    fn close(&mut self) {
        self.builder.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inked(image: &egui::ColorImage) -> usize {
        image.pixels().iter().filter(|p| p.a() > 0).count()
    }

    /// 每个档位的内层形状都能被解析成 path。
    #[test]
    fn every_level_shape_parses() {
        for level in crate::data::profile_rating::LEVELS
            .iter()
            .chain(std::iter::once(&crate::data::profile_rating::MINUS))
        {
            assert!(
                parse_svg_path(level.inner).is_some(),
                "等级 {} 的形状解析失败",
                level.number
            );
        }
    }

    /// 镂空是**真的从形状里挖掉**：带数字的实心面积必须明显小于只有形状的面积。
    #[test]
    fn glyph_is_cut_out_of_the_badge() {
        // 测试代码允许 expect（H12 例外三）：光栅化失败就是测试失败。
        let shape_only = rasterize(10, None, 144).expect("徽章应能光栅化");
        let with_glyph = rasterize(10, Some("10"), 144).expect("徽章应能光栅化");
        assert!(inked(&shape_only) > 0, "徽章没有画出任何内容");

        let removed = inked(&shape_only).saturating_sub(inked(&with_glyph));
        // 两位数字在 144px 的徽章里至少占几百个像素；留足余量避免抗锯齿导致的抖动。
        assert!(
            removed > 200,
            "数字没有从形状里挖掉（只少了 {removed} 个像素）"
        );
    }

    /// 不同等级画出来不是同一张图：档位形状 + 数字都参与。
    #[test]
    fn different_levels_render_differently() {
        let one = rasterize(1, Some("1"), 96).expect("徽章应能光栅化");
        let two = rasterize(2, Some("2"), 96).expect("徽章应能光栅化");
        assert_ne!(one.pixels(), two.pixels());
        let minus = rasterize(-1, Some("!"), 96).expect("徽章应能光栅化");
        assert_ne!(minus.pixels(), one.pixels());
    }

    /// 等级 0 / 没有评级不画徽章（此时控件尺寸为 0）。
    #[test]
    fn level_zero_draws_nothing() {
        assert!(crate::data::profile_rating::level_for(0).is_none());
    }

    /// 系统字体不可用时退到随包字体：0-9 必须都有可解析的轮廓，否则等级数字仍会丢。
    #[test]
    fn bundled_fallback_face_draws_every_digit() {
        let bytes = crate::assets::bytes("assets/fonts/apple.ttf");
        assert!(!bytes.is_empty(), "随包兜底字体不应为空");
        let face = ttf_parser::Face::parse(bytes, 0).expect("随包字体可解析");
        assert!(
            glyph_path_with(&face, "0123456789", 1.0).is_some(),
            "兜底字体必须能刻出全部数字"
        );
    }

    /// 兜底字体的轮廓进入擦除流程后，必须真的把数字从实心形状里挖掉。
    #[test]
    fn bundled_fallback_face_cuts_digits_out_of_badge() {
        let bytes = crate::assets::bytes("assets/fonts/apple.ttf");
        let face = ttf_parser::Face::parse(bytes, 0).expect("随包字体可解析");
        let px = 96u32;
        let glyph = glyph_path_with(&face, "20", px as f32 / VIEWBOX);
        let shape_only = rasterize_with_glyph(20, None, px).expect("徽章应能光栅化");
        let with_glyph = rasterize_with_glyph(20, glyph, px).expect("徽章应能光栅化");
        let removed = inked(&shape_only).saturating_sub(inked(&with_glyph));
        assert!(
            removed > 100,
            "兜底字体的数字没有挖掉（只少了 {removed} 个像素）"
        );
    }

    /// 随包字体没有 `!`：负等级必须由自绘轮廓补上，不能退成实心三角。
    #[test]
    fn missing_bang_uses_fallback_outline() {
        let bytes = crate::assets::bytes("assets/fonts/apple.ttf");
        let face = ttf_parser::Face::parse(bytes, 0).expect("随包字体可解析");
        assert!(glyph_path_with(&face, "!", 1.0).is_none());
        let px = 96u32;
        let bang = fallback_bang_path(px as f32 / VIEWBOX);
        assert!(bang.is_some(), "感叹号兜底轮廓应可解析");
        let shape_only = rasterize_with_glyph(-1, None, px).expect("徽章应能光栅化");
        let with_bang = rasterize_with_glyph(-1, bang, px).expect("徽章应能光栅化");
        let removed = inked(&shape_only).saturating_sub(inked(&with_bang));
        assert!(removed > 20, "感叹号没有挖掉（只少了 {removed} 个像素）");
    }
}
