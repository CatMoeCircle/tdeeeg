//! 彩色 emoji 渲染（`assets/fonts/apple.ttf`：单 strike 64×64 位图 @ 50 ppem）。
//!
//! License: 字体单列许可未确认，商用分发前需复核；见 THIRD_PARTY.md。
//!
//! egui 自带字体光栅化器只支持轮廓字体，而这个字体是 CBDT/CBLC 彩色位图。
//! 这里用项目已有的 `ttf-parser` 取 CBDT 位图（PNG 压缩），`png` 解码成 RGBA，
//! 按字符缓存在 egui 临时数据里；`widgets::text` 逐段混排文字与 emoji 图片。

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use eframe::egui::{
    self, Color32, ColorImage, FontPriority, GlyphBitmap, GlyphRasterizer, GlyphRasterizerRequest,
    Pos2, RasterizedGlyph, Rect, TextureHandle, TextureOptions, Ui, Vec2,
};

/// emoji 字体字节（assets/fonts/apple.ttf，由 src/assets.rs 缓存）。
fn apple_font() -> &'static [u8] {
    crate::assets::bytes("assets/fonts/apple.ttf")
}

fn face() -> Option<&'static ttf_parser::Face<'static>> {
    static FACE: OnceLock<Option<ttf_parser::Face<'static>>> = OnceLock::new();
    FACE.get_or_init(|| ttf_parser::Face::parse(apple_font(), 0).ok())
        .as_ref()
}

/// emoji 位图边长 ÷ 同行文字字号。
///
/// 这里保留 1.22 只为不改变既有观感：**垂直锚点与 同一套口径，差别只在整体缩放**。
const GLYPH_SCALE: f32 = 1.22;

/// 取不到 CBDT 锚点时的兜底比例（本字体 strike 的 horiBearingY ÷ 位图高 = 54 / 64）。
const DEFAULT_TOP_RATIO: f32 = 0.84375;

static RASTERIZER: OnceLock<GlyphRasterizer> = OnceLock::new();

/// 光栅化调用计数是**全局**的，下面两个测试都要先清零再断言 > 0。
/// cargo test 默认多线程跑，两个测试会互相把计数清掉，偶发 `calls == 0` 失败
/// （与字体链改动无关，纯测试竞争）。用一把锁把它们串起来。
#[cfg(test)]
pub(crate) static RASTERIZE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[cfg(test)]
pub(crate) static RASTERIZE_CALLS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Install Apple Color Emoji as an egui-native color glyph rasterizer.
/// Highest priority makes it override system monochrome/tofu glyphs everywhere,
/// including labels, TextEdit, chat lists and direct painter.galley calls.
pub fn install(ctx: &egui::Context) {
    let rasterizer = RASTERIZER.get_or_init(|| {
        GlyphRasterizer::new("tdeeeg::apple-color-emoji", rasterize_cluster)
            .with_priority(FontPriority::Highest)
    });
    ctx.add_glyph_rasterizer(rasterizer.clone());

    // 预热表情目录：首次解析/字体过滤 ~1800 条要花 20~30ms（debug 构建更慢），
    // 放到后台线程，避免第一次打开表情选择器时吃掉首帧。
    static WARM: std::sync::Once = std::sync::Once::new();
    WARM.call_once(|| {
        std::thread::spawn(|| {
            let _ = crate::data::emoji::catalog();
            // 顺手建好反查索引（find 的惰性 HashMap）。
            let _ = crate::data::emoji::find("😀");
        });
    });
}

fn rasterize_cluster(request: &GlyphRasterizerRequest<'_>) -> Option<RasterizedGlyph> {
    if !egui::has_emoji_presentation(request.cluster) && !request.cluster.chars().any(is_emoji) {
        return None;
    }
    let face = face()?;
    let gid = shaped_glyph(request.cluster)?;
    let source = decoded_glyph_image(face, ttf_parser::GlyphId(gid))?;
    let side = (request.font_size_px * GLYPH_SCALE).clamp(1.0, 256.0);
    let [src_w, src_h] = source.resolution();
    let scale = side / src_w.max(src_h) as f32;
    let width = ((src_w as f32 * scale).round() as u32).max(1);
    let height = ((src_h as f32 * scale).round() as u32).max(1);
    let src_pixels = source.pixels();
    let rgba = image::RgbaImage::from_fn(src_w as u32, src_h as u32, |x, y| {
        let p = src_pixels[y as usize * src_w + x as usize];
        let [r, g, b, a] = p.to_srgba_unmultiplied();
        image::Rgba([r, g, b, a])
    });
    let resized =
        image::imageops::resize(&rgba, width, height, image::imageops::FilterType::Triangle);
    let mut pixels = Vec::with_capacity(width as usize * height as usize);
    for p in resized.pixels() {
        pixels.push(Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]));
    }
    #[cfg(test)]
    RASTERIZE_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Some(RasterizedGlyph {
        bitmap: GlyphBitmap {
            image: ColorImage::new([width as usize, height as usize], pixels),
            // 顶缘按 CBDT 的 horiBearingY 相对基线摆放（见 glyph_top_ratio），
            // 水平方向在推进宽度里居中：只有位图不是正方形时才需要补偿。
            offset_px: Vec2::new(
                (side - width as f32) * 0.5,
                -(height as f32)
                    * glyph_top_ratio(face, ttf_parser::GlyphId(gid)).unwrap_or(DEFAULT_TOP_RATIO),
            ),
            is_color: true,
        },
        advance_px: side,
    })
}

/// 该字符是否是 Apple 表情字体里的彩色 emoji。
pub fn is_emoji(ch: char) -> bool {
    if (ch as u32) < 0x00A9 {
        return false;
    }
    let Some(face) = face() else { return false };
    let Some(gid) = face.glyph_index(ch) else {
        return false;
    };
    face.glyph_raster_image(gid, 64).is_some()
}

#[cfg(test)]
fn decoded_image(ch: char) -> Option<ColorImage> {
    let face = face()?;
    let gid = face.glyph_index(ch)?;
    decoded_glyph_image(face, gid)
}

fn decoded_glyph_image(
    face: &ttf_parser::Face<'_>,
    gid: ttf_parser::GlyphId,
) -> Option<ColorImage> {
    let img = face.glyph_raster_image(gid, 64)?;
    if img.format != ttf_parser::RasterImageFormat::PNG {
        return None;
    }
    let mut decoder = png::Decoder::new(Cursor::new(img.data));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];
    let width = info.width as usize;
    let height = info.height as usize;
    let mut pixels = Vec::with_capacity(width * height);
    match info.color_type {
        png::ColorType::Rgba => {
            for c in bytes.chunks_exact(4) {
                pixels.push(Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]));
            }
        }
        png::ColorType::Rgb => {
            for c in bytes.chunks_exact(3) {
                pixels.push(Color32::from_rgb(c[0], c[1], c[2]));
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for c in bytes.chunks_exact(2) {
                pixels.push(Color32::from_rgba_unmultiplied(c[0], c[0], c[0], c[1]));
            }
        }
        png::ColorType::Grayscale => {
            for c in bytes.iter() {
                pixels.push(Color32::from_rgb(*c, *c, *c));
            }
        }
        png::ColorType::Indexed => return None,
    }
    Some(ColorImage::new([width, height], pixels))
}

fn texture(ctx: &egui::Context, ch: char) -> Option<GlyphTexture> {
    let gid = face()?.glyph_index(ch)?;
    texture_for_glyph(ctx, gid.0)
}

/// 一张 emoji 纹理 + 它在基线之上的锚点比例。
#[derive(Clone)]
struct GlyphTexture {
    tex: TextureHandle,
    /// 位图顶缘在基线上方的高度 ÷ 位图高度（见 [`glyph_top_ratio`]）。
    top_ratio: f32,
}

fn texture_for_glyph(ctx: &egui::Context, gid: u16) -> Option<GlyphTexture> {
    let id = egui::Id::unique(("apple_emoji_glyph_tex", gid));
    if let Some(hit) = ctx.data_mut(|d| d.get_temp::<GlyphTexture>(id)) {
        return Some(hit);
    }
    let face = face()?;
    let image = decoded_glyph_image(face, ttf_parser::GlyphId(gid))?;
    let tex = ctx.load_texture(
        format!("apple-emoji-glyph-{gid}"),
        image,
        TextureOptions::LINEAR,
    );
    let hit = GlyphTexture {
        tex: tex.clone(),
        top_ratio: glyph_top_ratio(face, ttf_parser::GlyphId(gid)).unwrap_or(DEFAULT_TOP_RATIO),
    };
    ctx.data_mut(|d| d.insert_temp(id, hit.clone()));
    Some(hit)
}

/// CBDT 位图的垂直锚点：位图顶缘在基线上方的高度 ÷ 位图高度（本字体 = 54 / 64）。
///
/// 浏览器就是按这个比例把彩色位图贴在基线上的（CBDT `bigGlyphMetrics.horiBearingY`，
/// 单位是 strike 像素）。ttf-parser 的 `RasterGlyphImage::y` 是**底缘**、且沿用字体的
/// y 轴向上约定（`y = horiBearingY - height`，负值 = 底缘在基线下方），所以
/// 顶缘在基线上方的高度 = y + height；屏幕坐标里位图 top = 基线 - side × 本比例。
fn glyph_top_ratio(face: &ttf_parser::Face<'_>, gid: ttf_parser::GlyphId) -> Option<f32> {
    let image = face.glyph_raster_image(gid, 64)?;
    if image.height == 0 {
        return None;
    }
    let height = f32::from(image.height);
    let top = f32::from(image.y) + height;
    Some(top / height)
}

/// Apple 国旗是两个字 regional indicator 在 GSUB 里的连字，
/// 用 rustybuzz 取连字后的 glyph id（egui 自带的字体光栅化不做 shaping）。
fn shaped_flag_glyph(flag: &str) -> Option<u16> {
    shaped_glyph(flag)
}

fn shaped_glyph(cluster: &str) -> Option<u16> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<u16>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(gid) = cache.lock().ok()?.get(cluster) {
        return *gid;
    }
    let gid = shape_cluster(cluster);
    cache.lock().ok()?.insert(cluster.to_owned(), gid);
    gid
}

fn shape_cluster(cluster: &str) -> Option<u16> {
    static FACE: OnceLock<Option<rustybuzz::Face<'static>>> = OnceLock::new();
    let shaped_face = FACE
        .get_or_init(|| rustybuzz::Face::from_slice(apple_font(), 0))
        .as_ref()?;
    let mut buffer = rustybuzz::UnicodeBuffer::new();
    buffer.push_str(cluster);
    buffer.guess_segment_properties();
    let glyphs = rustybuzz::shape(shaped_face, &[], buffer);
    glyphs
        .glyph_infos()
        .iter()
        .find(|info| {
            info.glyph_id != 0
                && face()
                    .and_then(|font| {
                        font.glyph_raster_image(ttf_parser::GlyphId(info.glyph_id as u16), 64)
                    })
                    .is_some()
        })
        .map(|info| info.glyph_id as u16)
}

/// 画一个国旗 emoji（两个字 regional indicator）。返回 false 表示不是国旗/字体无连字。
pub fn paint_flag(ui: &Ui, flag: &str, x: f32, top: f32, size: f32) -> bool {
    let chars: Vec<char> = flag
        .chars()
        .filter(|ch| *ch != '\u{FE0F}' && *ch != '\u{200D}')
        .collect();
    if chars.len() != 2
        || !chars
            .iter()
            .all(|ch| (0x1F1E6..=0x1F1FF).contains(&(*ch as u32)))
    {
        return false;
    }
    let Some(gid) = shaped_flag_glyph(flag) else {
        return false;
    };
    let Some(hit) = texture_for_glyph(ui.ctx(), gid) else {
        return false;
    };
    paint_glyph(ui, &hit, x, top, size);
    true
}

/// emoji 的推进宽度（= 位图边长）。
///
/// 推进宽度必须**等于**位图边长：
/// - 大于位图 → emoji 和相邻字符之间留一条缝；
/// - 小于位图 → 相邻两个 emoji 互相压边（1.18 推进配 1.22 位图会重叠 4%）。
pub fn advance(size: f32) -> f32 {
    size * GLYPH_SCALE
}

/// 给定行内基线与位图边长 → 位图矩形（纯函数，单测直接验证基线关系）。
///
/// 口径保持一致：浏览器按 CBDT 的 `horiBearingY`（顶缘到基线的距离）把位图
/// 贴在基线上，`top_ratio` 就是同一个比例（见 [`glyph_top_ratio`]）。
/// 水平方向从 pen 起画满整个推进宽度：本端推进宽度 == 位图边长，所以 CBDT 的左轴承
/// 被吸收掉，否则位图会和后一个字符重叠
/// （推进宽度用 hmtx 的 1.465 em，位图只占 1.28 em，两侧轴承正好落在富余）。
fn glyph_rect(x: f32, baseline_y: f32, side: f32, top_ratio: f32) -> Rect {
    Rect::from_min_size(
        Pos2::new(x, baseline_y - side * top_ratio),
        Vec2::splat(side),
    )
}

/// 行顶 → 基线的距离（同一行文字共用这条基线）。
///
/// epaint 布局时把每个字形的 `pos.y` 直接设成该字体面的 ascent（`text_layout.rs`），
/// 所以 `painter.galley(pos, ..)` 画出来的基线就是 `pos.y + ascent`。这里量一个最小
/// galley 读同一条基线，不再用 0.08 之类的魔法比例去猜；结果缓存在 egui Context 的
/// 临时数据里（键 = 字号 × DPI，因为 epaint 会把 ascent 取整到物理像素）。
fn row_ascent(ui: &Ui, size: f32) -> f32 {
    let id = egui::Id::unique((
        "emoji_row_ascent",
        size.to_bits(),
        ui.ctx().pixels_per_point().to_bits(),
    ));
    if let Some(ascent) = ui.ctx().data(|data| data.get_temp::<f32>(id)) {
        return ascent;
    }
    let galley = ui.painter().layout_no_wrap(
        "M".to_owned(),
        egui::FontId::proportional(size),
        Color32::WHITE,
    );
    let ascent = galley
        .rows
        .first()
        .and_then(|row| row.row.glyphs.first())
        .map(|glyph| glyph.pos.y)
        .filter(|y| y.is_finite() && *y > 0.0)
        // 字体链异常（连 'M' 都没有字形）时按 0.8 倍字号兜底。
        .unwrap_or(size * 0.8);
    ui.ctx().data_mut(|data| data.insert_temp(id, ascent));
    ascent
}

/// 按行顶贴一张 emoji 位图：基线与同一行 `painter.galley` 完全一致。
///
/// 本位图字体只有一个 strike（64×64 @ 50 ppem），位图都是正方形，所以按 `advance` 边长
/// 等比缩放即可；非正方形的组合字形由 [`rasterize_cluster`] 那条路径按最长边适配。
fn paint_glyph(ui: &Ui, hit: &GlyphTexture, x: f32, row_top: f32, size: f32) {
    let baseline = row_top + row_ascent(ui, size);
    let rect = glyph_rect(x, baseline, advance(size), hit.top_ratio);
    ui.painter().image(
        hit.tex.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// 把一个 emoji 的**视觉方框**（不是行框）居中画在 `rect` 里，返回是否画成功。
///
/// 选择器格子 / 回应药丸的图标槽要的是「位图本身居中」，而 [`paint_text`] 的 `y`
/// 是行顶（还要再加 ascent）。这段换算收在这里，调用方不用再自己乘 1.22、减 0.08。
pub fn paint_centered(ui: &Ui, rect: Rect, text: &str, size: f32, color: Color32) -> bool {
    let Some(top_ratio) = text
        .chars()
        .find(|ch| is_emoji(*ch))
        .and_then(|ch| texture(ui.ctx(), ch))
        .map(|hit| hit.top_ratio)
    else {
        return false;
    };
    let side = advance(size);
    let ascent = row_ascent(ui, size);
    // 位图顶缘由 paint_glyph 算成 `row_top + ascent - side * top_ratio`，反解行顶。
    let row_top = rect.center().y - side * 0.5 - ascent + side * top_ratio;
    let width = measure_text(ui, text, size);
    paint_text(
        ui,
        Pos2::new(rect.center().x - width * 0.5, row_top),
        text,
        size,
        color,
    );
    true
}

/// 画一个 emoji（top = 文本行顶部），返回推进宽度。
pub fn paint_char(ui: &Ui, ch: char, x: f32, top: f32, size: f32) -> f32 {
    if let Some(hit) = texture(ui.ctx(), ch) {
        paint_glyph(ui, &hit, x, top, size);
    }
    advance(size)
}

fn is_regional_indicator(ch: char) -> bool {
    matches!(ch as u32, 0x1F1E6..=0x1F1FF)
}

/// 组合序列里不占独立可见字形的码位：变体选择符、键帽、肤色修饰符、tag 序列。
fn is_sequence_modifier(cp: u32) -> bool {
    matches!(
        cp,
        0xFE0E | 0xFE0F | 0x20E3 | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F
    )
}

fn consume_sequence_suffix(s: &str, mut end: usize) -> usize {
    while let Some(ch) = s[end..].chars().next() {
        if !is_sequence_modifier(ch as u32) {
            break;
        }
        end += ch.len_utf8();
    }
    end
}

/// 一个 emoji 组合序列的结束下标。
///
/// 覆盖：基码位 + 变体/肤色/键帽/tag、国旗的两个区域指示符、以及任意多段 ZWJ 连接
/// （家庭 / 职业 / 彩虹旗等）。普通文字按单字符分段即可。
fn cluster_end(s: &str, start: usize) -> usize {
    let Some(first) = s[start..].chars().next() else {
        return s.len();
    };
    let mut end = start + first.len_utf8();
    if is_regional_indicator(first) {
        if let Some(second) = s[end..].chars().next() {
            if is_regional_indicator(second) {
                end += second.len_utf8();
            }
        }
        return end;
    }
    end = consume_sequence_suffix(s, end);
    let zwj = '\u{200D}';
    while s[end..].starts_with(zwj) {
        end += zwj.len_utf8();
        let Some(next) = s[end..].chars().next() else {
            break;
        };
        end += next.len_utf8();
        end = consume_sequence_suffix(s, end);
    }
    end
}

/// 整串塑形后恰好得到一个彩色字形时返回该字形。
///
/// apple.ttf 的 GSUB 里其实有国旗连字、ZWJ 家庭/职业序列、肤色组合和键帽连字；
/// 只有真正合成单字形才算支持，否则返回 None 让调用方退回逐码位绘制。
fn shaped_single_glyph(cluster: &str) -> Option<u16> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<u16>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(gid) = cache.lock().ok()?.get(cluster) {
        return *gid;
    }
    let gid = shape_single_cluster(cluster);
    cache.lock().ok()?.insert(cluster.to_owned(), gid);
    gid
}

fn shape_single_cluster(cluster: &str) -> Option<u16> {
    static FACE: OnceLock<Option<rustybuzz::Face<'static>>> = OnceLock::new();
    let shaped_face = FACE
        .get_or_init(|| rustybuzz::Face::from_slice(apple_font(), 0))
        .as_ref()?;
    let mut buffer = rustybuzz::UnicodeBuffer::new();
    buffer.push_str(cluster);
    buffer.guess_segment_properties();
    let glyphs = rustybuzz::shape(shaped_face, &[], buffer);
    let infos = glyphs.glyph_infos();
    let info = infos.first().filter(|_| infos.len() == 1)?;
    let gid = u16::try_from(info.glyph_id).ok()?;
    face()?.glyph_raster_image(ttf_parser::GlyphId(gid), 64)?;
    Some(gid)
}

fn flush_measure(painter: &egui::Painter, run: &mut String, font: &egui::FontId) -> f32 {
    if run.is_empty() {
        return 0.0;
    }
    let galley = painter.layout_no_wrap(std::mem::take(run), font.clone(), Color32::WHITE);
    galley.size().x
}

/// 单行文字宽度：emoji 用推进宽度，组合序列整体算一个字形。
///
/// 选择器里 emoji 格子要按这个宽度居中，所以必须和 `paint_text` 用同一套分段逻辑，
/// 否则组合 emoji 会被按码位个数算宽（居中偏移 / 溢出）。
pub fn measure_text(ui: &Ui, content: &str, size: f32) -> f32 {
    let font = egui::FontId::proportional(size);
    let painter = ui.painter();
    let mut width = 0.0;
    let mut run = String::new();
    let mut index = 0;
    while index < content.len() {
        let end = cluster_end(content, index);
        let cluster = &content[index..end];
        index = end;
        let mut chars = cluster.chars();
        let first = chars.next().unwrap_or(' ');
        if chars.next().is_none() {
            if is_emoji(first) {
                width += flush_measure(painter, &mut run, &font);
                width += advance(size);
            } else if !is_sequence_modifier(first as u32) {
                run.push(first);
            }
            continue;
        }
        if shaped_single_glyph(cluster).is_some() {
            width += flush_measure(painter, &mut run, &font);
            width += advance(size);
            continue;
        }
        for ch in cluster.chars() {
            if is_sequence_modifier(ch as u32) {
                continue;
            }
            if is_emoji(ch) {
                width += flush_measure(painter, &mut run, &font);
                width += advance(size);
            } else {
                run.push(ch);
            }
        }
    }
    width + flush_measure(painter, &mut run, &font)
}

/// 把一段已排好版的文字（egui Galley，支持换行）里的 emoji 字形覆盖成 Apple 彩色位图。
///
/// 布局仍交给 egui（换行/对齐正确），这里只按每个 emoji 字形的基线位置贴图片，
/// 覆盖掉系统字体画出的单色 emoji。
pub fn overlay_galley(ui: &Ui, galley: &egui::Galley, origin: Pos2) {
    overlay_galley_tinted(ui, galley, origin, Color32::WHITE);
}

/// galley 里的这个字形还需不需要补一张 Apple 彩色位图。
///
/// `is_color` 为真说明 egui 已经用 [`rasterize_cluster`] 画过 Apple 位图
/// （`Painter::galley` 会保留彩色字形的原色、只跟随文字 alpha 淡出），
/// 再贴一张只会和它大小/位置不一致地重影；只有系统字体画出来的单色 emoji 才要覆盖。
fn overlay_needed(is_color: bool, ch: char) -> bool {
    !is_color && is_emoji(ch)
}

/// 同 [overlay_galley]，但按 `tint` 着色：Toast 淡出时 emoji 也要一起变淡。
///
/// 只补系统单色字形（见 [`overlay_needed`]）；已经由彩色光栅器画过的字形直接跳过。
pub fn overlay_galley_tinted(ui: &Ui, galley: &egui::Galley, origin: Pos2, tint: Color32) {
    for placed in &galley.rows {
        let row_origin = origin + placed.pos.to_vec2();
        for glyph in &placed.row.glyphs {
            if !overlay_needed(glyph.is_color, glyph.chr) {
                continue;
            }
            let Some(hit) = texture(ui.ctx(), glyph.chr) else {
                continue;
            };
            let baseline = row_origin.y + glyph.pos.y;
            let x = row_origin.x + glyph.pos.x;
            // 兜底路径：拿不到字号，用这一行的行高当位图边长；装了彩色光栅器时走不到这里。
            let side = glyph.line_height.max(glyph.font_height).max(1.0);
            let rect = glyph_rect(x, baseline, side, hit.top_ratio);
            ui.painter().image(
                hit.tex.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
                tint,
            );
        }
    }
}

fn flush_run(
    painter: &egui::Painter,
    run: &mut String,
    x: f32,
    top: f32,
    font: &egui::FontId,
    color: Color32,
) -> f32 {
    if run.is_empty() {
        return 0.0;
    }
    let galley = painter.layout_no_wrap(std::mem::take(run), font.clone(), color);
    painter.galley(Pos2::new(x, top), galley.clone(), color);
    galley.size().x
}

/// 单行混排文字 + emoji，返回总宽度（供 widgets::text 使用）。
///
/// `pos.y` 是这一行的**行顶**（和 `painter.galley` 的 y 同口径）：文字直接按行顶排版，
/// emoji 则先换算到行基线再贴图（见 [`row_ascent`] / [`glyph_rect`]）。
///
/// 组合 emoji（国旗 / ZWJ 家庭 / 肤色 / 键帽）按 grapheme cluster 整串塑形后贴一张
/// 彩色位图；字体没有对应连字时退回逐码位绘制。
pub fn paint_text(ui: &Ui, pos: Pos2, content: &str, size: f32, color: Color32) -> f32 {
    let painted = paint_text_inner(ui, pos, content, size, color);
    // 所有走 emoji 混排的文字（含 widgets::text）最终都到这里：
    // 统一补「文案键」标记线，页面自绘也覆盖得到。
    crate::ui::components::widgets::paint_i18n_marker(ui, pos, content, painted, size);
    painted
}

fn paint_text_inner(ui: &Ui, pos: Pos2, content: &str, size: f32, color: Color32) -> f32 {
    let font = egui::FontId::proportional(size);
    let painter = ui.painter();
    let mut x = pos.x;
    let start = x;
    let mut run = String::new();
    let mut index = 0;
    while index < content.len() {
        let end = cluster_end(content, index);
        let cluster = &content[index..end];
        index = end;
        let mut chars = cluster.chars();
        let first = chars.next().unwrap_or(' ');
        if chars.next().is_none() {
            if is_emoji(first) {
                x += flush_run(painter, &mut run, x, pos.y, &font, color);
                x += paint_char(ui, first, x, pos.y, size);
            } else if !is_sequence_modifier(first as u32) {
                run.push(first);
            }
            continue;
        }
        if let Some(gid) = shaped_single_glyph(cluster) {
            if let Some(tex) = texture_for_glyph(ui.ctx(), gid) {
                x += flush_run(painter, &mut run, x, pos.y, &font, color);
                paint_glyph(ui, &tex, x, pos.y, size);
                x += advance(size);
                continue;
            }
        }
        // 字体没有该组合的连字：退回逐码位（跳过修饰符，避免画出方框）。
        for ch in cluster.chars() {
            if is_sequence_modifier(ch as u32) {
                continue;
            }
            if is_emoji(ch) {
                x += flush_run(painter, &mut run, x, pos.y, &font, color);
                x += paint_char(ui, ch, x, pos.y, size);
            } else {
                run.push(ch);
            }
        }
    }
    x += flush_run(painter, &mut run, x, pos.y, &font, color);
    x - start
}

/// 已校验 custom emoji 的本地路径注册表（UI 线程）。
///
/// App 在内容校验通过后调用 note_custom_emoji_cached；消息气泡 / 资料页 /
/// picker 都通过 paint_cached 用同一份纹理缓存绘制。放在 UI 线程而不是 App 里，
/// 是为了让不持有 App 的绘制代码（消息文本、资料页 hero）也能复用。
#[derive(Default)]
struct CustomEmojiPaintCache {
    paths: HashMap<i64, PathBuf>,
    /// TDLib 生成的静态缩略图（列表 / 小图标优先用它，避免为每个 WEBM 开播放器）。
    thumbnails: HashMap<i64, PathBuf>,
    renderer: crate::ui::components::sticker::MediaAssetRenderer,
    /// 本帧画到但还没缓存的 id（宿主每帧取走并请求下载）。
    missing: Vec<i64>,
    missing_seen: std::collections::HashSet<i64>,
}

impl CustomEmojiPaintCache {
    /// 已缓存路径；未缓存时登记到 missing（同一 id 只登记一次，直到被取走）。
    fn path(&mut self, id: i64) -> Option<PathBuf> {
        if let Some(path) = self.paths.get(&id) {
            return Some(path.clone());
        }
        if self.missing_seen.insert(id) {
            self.missing.push(id);
        }
        None
    }

    /// 静态缩略图路径；未缓存时同样登记 missing，让 App 去拉 metadata / 缩略图。
    fn thumbnail(&mut self, id: i64) -> Option<PathBuf> {
        if let Some(path) = self.thumbnails.get(&id) {
            return Some(path.clone());
        }
        if self.missing_seen.insert(id) {
            self.missing.push(id);
        }
        None
    }
}

thread_local! {
    static CUSTOM_EMOJI_PAINT: RefCell<CustomEmojiPaintCache> = RefCell::new(CustomEmojiPaintCache::default());
}

/// 内容校验通过的 custom emoji 落盘路径登记（重复 id 覆盖）。
pub fn note_custom_emoji_cached(id: i64, path: std::path::PathBuf) {
    if id <= 0 {
        return;
    }
    CUSTOM_EMOJI_PAINT.with(|cache| {
        cache.borrow_mut().paths.insert(id, path);
    });
}

/// 内容已下载的 static thumbnail 路径登记（话题列表等小图标只画它）。
pub fn note_custom_emoji_thumbnail_cached(id: i64, path: std::path::PathBuf) {
    if id <= 0 {
        return;
    }
    CUSTOM_EMOJI_PAINT.with(|cache| {
        cache.borrow_mut().thumbnails.insert(id, path);
    });
}

/// 清掉某个 custom emoji 的路径/纹理缓存（重新下载 / 校验失败时）。
pub fn forget_custom_emoji(id: i64) {
    CUSTOM_EMOJI_PAINT.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(path) = cache.paths.remove(&id) {
            cache.renderer.forget(&path);
        }
        if let Some(path) = cache.thumbnails.remove(&id) {
            cache.renderer.forget(&path);
        }
    });
}

/// 账号切换 / 缓存重置时清空全部 custom emoji。
pub fn clear_custom_emoji_cache() {
    CUSTOM_EMOJI_PAINT.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.paths.clear();
        cache.thumbnails.clear();
        cache.missing.clear();
        cache.missing_seen.clear();
    });
}

/// 画一个已缓存的 custom emoji：成功返回 true，未缓存/解码失败返回 false
/// 调用方负责未就绪时的共享骨架，不应保留 custom emoji 的 Unicode 替代字形。
pub fn paint_cached(ui: &Ui, id: i64, rect: Rect) -> bool {
    if id <= 0 {
        return false;
    }
    CUSTOM_EMOJI_PAINT.with(|cell| {
        let mut cache = cell.borrow_mut();
        let Some(path) = cache.path(id) else {
            return false;
        };
        cache.renderer.paint_path(
            ui,
            &path,
            rect.shrink(rect.width().min(rect.height()) * 0.06),
        )
    })
}

/// 滚动途中：只画已经缓存好的 custom emoji 纹理，不登记缺失（不排 TDLib 下载）、
/// 对 TGS 也不推进动画。未缓存返回 false，调用方继续画骨架。
pub fn paint_cached_only(ui: &Ui, id: i64, rect: Rect) -> bool {
    if id <= 0 {
        return false;
    }
    CUSTOM_EMOJI_PAINT.with(|cell| {
        let cache = cell.borrow();
        let Some(path) = cache.paths.get(&id) else {
            return false;
        };
        cache.renderer.paint_cached(
            ui,
            path,
            rect.shrink(rect.width().min(rect.height()) * 0.06),
        )
    })
}

/// 画 custom emoji 的静态缩略图：列表行 / 小图标专用。
///
/// 缩略图由 TDLib 生成并在 `updateFile` 完成后登记；只解码一帧，不启动 TGS/WEBM
/// 播放器，所以一屏十几张话题图标也不会争抢 6 个视频解码槽。
pub fn paint_cached_thumbnail(ui: &Ui, id: i64, rect: Rect) -> bool {
    if id <= 0 {
        return false;
    }
    CUSTOM_EMOJI_PAINT.with(|cell| {
        let path = {
            let mut cache = cell.borrow_mut();
            let Some(path) = cache.thumbnail(id) else {
                return false;
            };
            path
        };
        let cache = cell.borrow();
        cache.renderer.paint_still_image(
            ui,
            &path,
            rect.shrink(rect.width().min(rect.height()) * 0.06),
        )
    })
}

// ── 消息右键菜单顶部回应胶囊的动态 emoji（TGS）────────────────────────
//
// Telegram 的回应胶囊画的是**动态 emoji**（`getEmojiReaction` 的 select 动画），
// 不是静态字形。这里和 custom emoji 用同一套 `MediaAssetRenderer`：
// App 把 TDLib 下发的 TGS 落盘后 `note_reaction_anim_cached`，
// 胶囊绘制时 `paint_reaction_anim`；没就绪时回退静态文字 emoji。

/// 反应动画的本地路径注册表（UI 线程，按 emoji 文本索引）。
#[derive(Default)]
struct ReactionAnimPaintCache {
    paths: HashMap<String, PathBuf>,
    renderer: crate::ui::components::sticker::MediaAssetRenderer,
    /// 本帧画到但还没缓存的 emoji（宿主每帧取走并请求 `getEmojiReaction`）。
    missing: Vec<String>,
    missing_seen: std::collections::HashSet<String>,
    /// 已被 TDLib 明确告知「没有动画」的 emoji：回退静态字形，不再画骨架。
    unavailable: std::collections::HashSet<String>,
}

impl ReactionAnimPaintCache {
    fn path(&mut self, emoji: &str) -> Option<PathBuf> {
        if let Some(path) = self.paths.get(emoji) {
            return Some(path.clone());
        }
        // 确认没有动画的 emoji 不再每帧登记 missing（否则宿主会一直重问 TDLib）。
        if self.unavailable.contains(emoji) {
            return None;
        }
        if self.missing_seen.insert(emoji.to_string()) {
            self.missing.push(emoji.to_string());
        }
        None
    }
}

thread_local! {
    static REACTION_ANIM_PAINT: RefCell<ReactionAnimPaintCache> =
        RefCell::new(ReactionAnimPaintCache::default());
}

/// 反应动画 TGS 落盘路径登记（重复 emoji 覆盖）。
pub fn note_reaction_anim_cached(emoji: &str, path: std::path::PathBuf) {
    if emoji.is_empty() {
        return;
    }
    REACTION_ANIM_PAINT.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.unavailable.remove(emoji);
        cache.paths.insert(emoji.to_string(), path);
    });
}

/// 宿主确认 TDLib 对某个 emoji **没有可用动画**（`getEmojiReaction` 没给 sticker /
/// 请求失败）：调用点据此回退静态字形，不能留一块永远不消失的骨架。
pub fn note_reaction_anim_unavailable(emoji: &str) {
    if emoji.is_empty() {
        return;
    }
    REACTION_ANIM_PAINT.with(|cache| {
        cache.borrow_mut().unavailable.insert(emoji.to_string());
    });
}

/// 这个 emoji 是否已被确认「没有动画」（见 [note_reaction_anim_unavailable]）。
pub fn reaction_anim_unavailable(emoji: &str) -> bool {
    if emoji.is_empty() {
        return false;
    }
    REACTION_ANIM_PAINT.with(|cache| cache.borrow().unavailable.contains(emoji))
}

/// 画一个已缓存反应动画：成功返回 true；未缓存返回 false 并登记 missing。
pub fn paint_reaction_anim(ui: &Ui, emoji: &str, rect: Rect) -> bool {
    if emoji.is_empty() || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return false;
    }
    REACTION_ANIM_PAINT.with(|cell| {
        let mut cache = cell.borrow_mut();
        let Some(path) = cache.path(emoji) else {
            return false;
        };
        cache.renderer.paint_path(ui, &path, rect)
    })
}

/// 取走本帧登记过的「需要动画但还没有」的 emoji（宿主据此发 `getEmojiReaction`）。
pub fn take_missing_reaction_anims() -> Vec<String> {
    REACTION_ANIM_PAINT.with(|cell| {
        let mut cache = cell.borrow_mut();
        let taken = std::mem::take(&mut cache.missing);
        cache.missing_seen.clear();
        taken
    })
}

/// 账号切换 / 缓存重置时清空反应动画。
pub fn clear_reaction_anim_cache() {
    REACTION_ANIM_PAINT.with(|cell| {
        let mut cache = cell.borrow_mut();
        cache.paths.clear();
        cache.missing.clear();
        cache.missing_seen.clear();
        cache.unavailable.clear();
    });
}

/// 低透明度平铺（资料页背景）：返回 false 表示该 id 还没缓存（同时登记 missing）。
pub fn paint_tiled(ui: &Ui, id: i64, rect: Rect, tile_px: f32, alpha: f32) -> bool {
    if id <= 0 || tile_px < 4.0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return false;
    }
    let tint = Color32::from_white_alpha((alpha.clamp(0.0, 1.0) * 255.0).round() as u8);
    CUSTOM_EMOJI_PAINT.with(|cell| {
        let mut cache = cell.borrow_mut();
        let Some(path) = cache.path(id) else {
            return false;
        };
        let renderer = &cache.renderer;
        let mut painted = false;
        let mut y = rect.top();
        while y < rect.bottom() {
            let mut x = rect.left();
            while x < rect.right() {
                let tile = Rect::from_min_size(Pos2::new(x, y), Vec2::splat(tile_px));
                if renderer.paint_path_tinted(ui, &path, tile, tint) {
                    painted = true;
                }
                x += tile_px;
            }
            y += tile_px;
        }
        painted
    })
}

/// Unigram `MessageReplyPattern._clones`：(x, y, 边长, 不透明度)。
///
/// 8 个固定克隆共用同一个 custom emoji 源；坐标是相对 122pt 宽图案盒左上角的
/// 逻辑像素（与 Unigram 模板 `Grid Width="122"` 同口径）。
const REPLY_PATTERN_CLONES: [(f32, f32, f32, f32); 8] = [
    (9.0, 5.0, 20.0, 0.1),
    (41.0, 12.0, 19.0, 0.2),
    (64.0, 0.0, 13.0, 0.2),
    (77.0, 18.0, 15.0, 0.3),
    (103.0, 7.0, 19.0, 0.4),
    (23.0, 33.0, 13.0, 0.2),
    (58.0, 37.0, 19.0, 0.3),
    (99.0, 34.0, 15.0, 0.4),
];

/// 图案盒宽度：最右克隆 103 + 19 = 122（Unigram `MessageReplyPattern` 的 Grid 宽度）。
const REPLY_PATTERN_WIDTH: f32 = 122.0;

/// 纯函数：8 个克隆在 `rect` 里的矩形与不透明度。
///
/// 图案盒以 `rect` 的**右上角**对齐（origin = `(rect.right() - 122, rect.top())`），
/// 所以图案占 `rect` 右上 122×56 的区域；超出 `rect` 的部分由绘制时裁剪。
fn reply_pattern_layout(rect: Rect) -> [(Rect, f32); REPLY_PATTERN_CLONES.len()] {
    let origin_x = rect.right() - REPLY_PATTERN_WIDTH;
    let origin_y = rect.top();
    REPLY_PATTERN_CLONES.map(|(x, y, size, alpha)| {
        (
            Rect::from_min_size(Pos2::new(origin_x + x, origin_y + y), Vec2::splat(size)),
            alpha,
        )
    })
}

/// 画回复块右上角的对端 custom emoji 背景图案（Unigram `MessageReplyPattern`）。
///
/// 按 8 个固定克隆位置（见 [`REPLY_PATTERN_CLONES`]）把同一个已缓存 custom emoji
/// 以 `tint` × 各自不透明度画成低透明图案；图案盒贴 `rect` 右上角并整体裁剪在
/// `rect` 内（同时尊重父级 clip）。
///
/// - `id` 为 `None` / `<= 0`：直接返回 `false`，不登记 missing；
/// - 未缓存：通过 [`CustomEmojiPaintCache`] 登记 missing 并返回 `false`，
///   不画任何替代字形，由宿主下一帧补拉；
/// - 已缓存并成功画出至少一个克隆：返回 `true`。
pub fn paint_reply_pattern(ui: &Ui, id: Option<i64>, rect: Rect, tint: Color32) -> bool {
    let Some(id) = id.filter(|id| *id > 0) else {
        return false;
    };
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return false;
    }
    let layout = reply_pattern_layout(rect);
    CUSTOM_EMOJI_PAINT.with(|cell| {
        let mut cache = cell.borrow_mut();
        let Some(path) = cache.path(id) else {
            return false;
        };
        let renderer = &cache.renderer;
        // 父级 clip 与 rect 求交：set_clip_rect 是替换语义，必须先交集。
        let clip = rect.intersect(ui.clip_rect());
        let mut painted = false;
        if clip.width() > 0.0 && clip.height() > 0.0 {
            // 本函数签名固定为 `&Ui`（UI 组按约定调用），而 `Ui::new_child` 需要
            // `&mut Ui`：用同一 ctx / 图层 / style 建一个只用于这段绘制的子 Ui，
            // 再把它自己的 clip 设为 rect ∩ 父级 clip。
            let mut child = Ui::new(
                ui.ctx().clone(),
                ui.scope_id().with(("reply_pattern", id)),
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layer_id(ui.layer_id())
                    .style(ui.style().clone()),
            );
            child.set_clip_rect(clip);
            for (clone_rect, opacity) in layout {
                if !clone_rect.intersects(clip) {
                    continue;
                }
                // Unigram 用 ReplacementColor 把图案压成单色再乘 0.1..0.4；这里的
                // MediaAssetRenderer 只做纹理着色，保留 TGS 原色，直接照搬亮度会
                // 盖过回复文字，因此再降一档透明度。
                let clone_tint = tint.gamma_multiply(opacity * 0.5);
                if renderer.paint_path_tinted(&child, &path, clone_rect, clone_tint) {
                    painted = true;
                }
            }
        }
        painted
    })
}

/// 取走本帧画到但未缓存的 custom emoji id（宿主请求下载用，取走后可重新登记）。
pub fn take_missing_custom_emojis() -> Vec<i64> {
    CUSTOM_EMOJI_PAINT.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.missing_seen.clear();
        std::mem::take(&mut cache.missing)
    })
}

/// 给已排版的 galley 叠 custom emoji 位图（消息正文 / 清单 / 资料简介共用）。
///
/// `spans` 是 `(起始 char 下标, 结束 char 下标, custom_emoji_id)`，下标相对**整段文本**；
/// `char_base` 是这段 galley 对应文本在整个字符串里的起始 char 下标（按段落分次绘制时用）。
///
/// 两个视觉约定：
/// - 原字符的位置只负责排版（调用方把它画成透明色），视觉由贴图顶替；
/// - 贴图还没下载好时画**共享骨架**（[crate::ui::components::sticker::paint_placeholder]），
///   并登记进 [`take_missing_custom_emojis`] 让属主去下载——绝不退化回系统 emoji 字形。
pub fn paint_custom_emoji_spans(
    ui: &Ui,
    origin: Pos2,
    galley: &egui::Galley,
    char_base: usize,
    spans: &[(usize, usize, i64)],
) {
    if spans.is_empty() {
        return;
    }
    let mut char_cursor = 0usize;
    for placed in &galley.rows {
        let row_start = char_cursor;
        let row_chars = placed.row.glyphs.len();
        char_cursor = row_start + row_chars + usize::from(placed.ends_with_newline);
        let row_end = row_start + row_chars;
        for &(lo, hi, id) in spans {
            // span 是整段文本的绝对 char 下标；本行覆盖 [char_base + row_start, char_base + row_end)。
            let from = lo.max(char_base + row_start) - char_base;
            let to = hi.min(char_base + row_end) - char_base;
            if from >= to {
                continue;
            }
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            for glyph in placed
                .row
                .glyphs
                .get((from - row_start)..(to - row_start))
                .unwrap_or_default()
            {
                min_x = min_x.min(glyph.pos.x);
                max_x = max_x.max(glyph.pos.x + glyph.advance_width);
            }
            if !min_x.is_finite() || max_x <= min_x {
                continue;
            }
            let line = egui::Rect::from_min_max(
                origin + egui::vec2(min_x, placed.pos.y),
                origin + egui::vec2(max_x, placed.pos.y + placed.row.size.y),
            );
            let side = line.height().min(line.width()).max(8.0);
            let square = egui::Rect::from_center_size(line.center(), egui::vec2(side, side));
            if !paint_cached(ui, id, square) {
                // custom emoji id 不是 TDLib file_id，不能用于轮廓缓存查询。
                crate::ui::components::sticker::paint_placeholder(ui, square, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_emoji_available() {
        assert!(is_emoji('😀'), "apple.ttf 里应有 😀 的彩色位图");
        assert!(is_emoji('🎉'));
        assert!(!is_emoji('a'));
        assert!(decoded_image('😀').is_some());
    }

    #[test]
    fn global_rasterizer_handles_emoji_clusters_and_ignores_text() {
        for cluster in ["😀", "🎉", "🇨🇳", "👩‍💻", "👍🏽"] {
            let glyph = rasterize_cluster(&egui::GlyphRasterizerRequest {
                cluster,
                family: &egui::FontFamily::Proportional,
                font_size_px: 18.0,
                subpixel_offset_px: 0.0,
            })
            .expect(cluster);
            assert!(glyph.bitmap.is_color, "{cluster} should stay color");
            assert!(
                !glyph.bitmap.image.pixels().is_empty(),
                "{cluster} should have pixels"
            );
            assert!(glyph.advance_px > 0.0);
        }
        assert!(rasterize_cluster(&egui::GlyphRasterizerRequest {
            cluster: "hello",
            family: &egui::FontFamily::Proportional,
            font_size_px: 18.0,
            subpixel_offset_px: 0.0,
        })
        .is_none());
    }

    #[test]
    fn direct_galley_path_invokes_apple_rasterizer() {
        let _guard = RASTERIZE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        RASTERIZE_CALLS.store(0, std::sync::atomic::Ordering::Relaxed);
        let ctx = egui::Context::default();
        install(&ctx);
        let mut visuals = egui::Visuals::light();
        visuals.panel_fill = egui::Color32::BLACK;
        visuals.override_text_color = Some(egui::Color32::WHITE);
        ctx.set_visuals(visuals);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(160.0, 80.0))),
            ..Default::default()
        };
        let mut output = ctx.run_pass(input, |ctx| {
            ctx.root_ui(|ui| {
                let painter = ui.painter();
                let galley = painter.layout_no_wrap(
                    "😀".to_owned(),
                    egui::FontId::proportional(36.0),
                    egui::Color32::WHITE,
                );
                painter.galley(Pos2::new(20.0, 10.0), galley, egui::Color32::WHITE);
            });
        });
        let primitives = ctx.tessellate(output.shapes, 1.0);
        let _ = primitives;
        let calls = RASTERIZE_CALLS.load(std::sync::atomic::Ordering::Relaxed);
        output.textures_delta.clear();
        assert!(
            calls > 0,
            "direct painter.galley should invoke Apple rasterizer"
        );
    }

    #[test]
    fn apple_flag_ligature_available() {
        let gid = shaped_flag_glyph("🇨🇳").expect("apple.ttf 里应有 CN 国旗连字");
        let face = face().expect("apple.ttf 可解析");
        assert!(
            decoded_glyph_image(face, ttf_parser::GlyphId(gid)).is_some(),
            "CN 国旗连字应有 CBDT 位图"
        );
    }

    /// 纯函数：14/16/22 三种字号下，emoji 位图矩形与基线的几何关系。
    ///
    /// 口径是「浏览器按 CBDT 的 horiBearingY 把位图贴在基线上」，所以位图必须
    /// **跨过**基线：顶缘在基线上方 top_ratio、底缘在基线下方 (1 - top_ratio)，
    /// 而不是按行框居中、也不是用一个固定的 0.08 魔法偏移。
    #[test]
    fn emoji_bitmap_sits_on_the_text_baseline() {
        for size in [14.0f32, 16.0, 22.0] {
            let side = advance(size);
            let baseline = 100.0;
            let rect = glyph_rect(0.0, baseline, side, DEFAULT_TOP_RATIO);
            assert!(
                (rect.width() - side).abs() < 1e-3,
                "size={size}: 位图宽必须等于推进宽度"
            );
            assert!((rect.height() - side).abs() < 1e-3, "size={size}: 位图高");
            assert!(
                rect.top() < baseline - 0.5 * side,
                "size={size}: 顶缘要明显高于基线"
            );
            let below = rect.bottom() - baseline;
            assert!(
                (below - side * (1.0 - DEFAULT_TOP_RATIO)).abs() < 1e-3,
                "size={size}: 底缘探出基线 {below}，应为位图高 × (1 - top_ratio)"
            );
            // 视觉重心在基线上方 (top_ratio - 0.5) × 边长处（84% 的位图在基线之上）。
            let center = rect.center().y - baseline;
            assert!(
                (center + (DEFAULT_TOP_RATIO - 0.5) * side).abs() < 1e-3,
                "size={size}: 视觉重心 {center} 应为基线之上 (top_ratio - 0.5) × 边长"
            );
            assert!(center < 0.0 && center > -0.5 * side);
        }
    }

    /// 纯函数：正文中文字体（微软雅黑 UI，hhea 2080 / -521 @ 2048）的行框里，
    /// emoji 不会顶出行沿，也不会掉到下一行去。
    #[test]
    fn emoji_bitmap_fits_the_text_row() {
        const ASCENT_EM: f32 = 2080.0 / 2048.0;
        const DESCENT_EM: f32 = 521.0 / 2048.0;
        for size in [14.0f32, 16.0, 22.0] {
            let row_top = 50.0;
            let row_height = size * (ASCENT_EM + DESCENT_EM);
            let baseline = row_top + size * ASCENT_EM;
            let rect = glyph_rect(0.0, baseline, advance(size), DEFAULT_TOP_RATIO);
            assert!(
                rect.top() >= row_top - 1.0,
                "size={size}: 顶缘 {} 顶出行顶 {row_top}",
                rect.top()
            );
            assert!(
                rect.bottom() <= row_top + row_height + 1e-3,
                "size={size}: 底缘 {} 掉出行底 {}",
                rect.bottom(),
                row_top + row_height
            );
            let center = rect.center().y;
            assert!(
                center > row_top && center < row_top + row_height,
                "size={size}: 视觉中心 {center} 应在行内"
            );
        }
    }

    /// 真实 egui 布局：`row_ascent` 量到的基线必须和 `painter.galley` 用的一致。
    #[test]
    fn row_ascent_matches_galley_baseline() {
        let ctx = egui::Context::default();
        install(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(240.0, 120.0))),
            ..Default::default()
        };
        let mut samples = Vec::new();
        let mut output = ctx.run_pass(input, |ctx| {
            ctx.root_ui(|ui| {
                for size in [14.0f32, 16.0, 22.0] {
                    let galley = ui.painter().layout_no_wrap(
                        "M中".to_string(),
                        egui::FontId::proportional(size),
                        egui::Color32::WHITE,
                    );
                    samples.push((
                        size,
                        galley.rows[0].row.glyphs[0].pos.y,
                        row_ascent(ui, size),
                    ));
                }
            });
        });
        // 字体/纹理 delta 不落地就丢弃会 panic（epaint 的调试断言）。
        output.textures_delta.clear();
        for (size, baseline, ascent) in samples {
            assert!(
                (baseline - ascent).abs() < 0.01,
                "size={size}: galley 基线 {baseline} != row_ascent {ascent}"
            );
        }
    }

    /// 真实 egui 布局：彩色光栅器贴出来的位图必须落在同一行基线上，推进宽度 = 位图边长。
    #[test]
    fn rasterizer_places_emoji_on_the_row_baseline() {
        let _guard = RASTERIZE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let ctx = egui::Context::default();
        install(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(240.0, 120.0))),
            ..Default::default()
        };
        let mut samples = Vec::new();
        let mut output = ctx.run_pass(input, |ctx| {
            ctx.root_ui(|ui| {
                for size in [14.0f32, 16.0, 22.0] {
                    let galley = ui.painter().layout_no_wrap(
                        "😀".to_string(),
                        egui::FontId::proportional(size),
                        egui::Color32::WHITE,
                    );
                    let glyph = &galley.rows[0].row.glyphs[0];
                    samples.push((
                        size,
                        glyph.pos.y,
                        glyph.uv_rect.offset.y,
                        glyph.uv_rect.size.y,
                        glyph.is_color,
                    ));
                }
            });
        });
        // 同上：先把纹理 delta 处理掉再断言。
        output.textures_delta.clear();
        for (size, baseline, offset_y, bitmap_h, is_color) in samples {
            let side = advance(size);
            assert!(is_color, "size={size}: emoji 必须走彩色光栅器");
            assert!(
                (bitmap_h - side).abs() < 0.51,
                "size={size}: 位图高 {bitmap_h} != 推进宽度 {side}"
            );
            // 位图顶缘（屏幕坐标）= 基线 + offset；必须等于「基线 - 边长 × top_ratio」。
            let top = baseline + offset_y;
            let expected = baseline - side * DEFAULT_TOP_RATIO;
            assert!(
                (top - expected).abs() < 0.51,
                "size={size}: 位图顶缘 {top} != 基线 - 边长 × top_ratio = {expected}"
            );
        }
    }

    /// overlay 只补系统单色字形，不再和彩色位图重影。
    #[test]
    fn overlay_only_covers_monochrome_glyphs() {
        assert!(
            !overlay_needed(true, '😀'),
            "彩色光栅器画过的字形不能再贴一张"
        );
        assert!(overlay_needed(false, '😀'), "系统单色 emoji 才需要覆盖");
        assert!(!overlay_needed(false, 'a'));
        assert!(!overlay_needed(true, 'a'));
    }

    /// 纯几何：8 个克隆的位置 / 边长 / 不透明度与 Unigram `_clones` 完全一致，
    /// 图案盒（122×56）贴 rect 右上角对齐。
    #[test]
    fn reply_pattern_layout_matches_unigram_clones_top_right() {
        let rect = Rect::from_min_size(Pos2::new(40.0, 70.0), Vec2::new(300.0, 90.0));
        let layout = reply_pattern_layout(rect);
        assert_eq!(layout.len(), 8);
        let expected: [(f32, f32, f32, f32); 8] = [
            (9.0, 5.0, 20.0, 0.1),
            (41.0, 12.0, 19.0, 0.2),
            (64.0, 0.0, 13.0, 0.2),
            (77.0, 18.0, 15.0, 0.3),
            (103.0, 7.0, 19.0, 0.4),
            (23.0, 33.0, 13.0, 0.2),
            (58.0, 37.0, 19.0, 0.3),
            (99.0, 34.0, 15.0, 0.4),
        ];
        let mut max_right = f32::NEG_INFINITY;
        let mut min_top = f32::INFINITY;
        let mut max_bottom = f32::NEG_INFINITY;
        let mut min_left = f32::INFINITY;
        for ((clone_rect, alpha), (x, y, size, expected_alpha)) in
            layout.iter().zip(expected.iter())
        {
            let expected_min = Pos2::new(rect.right() - 122.0 + x, rect.top() + y);
            assert!(
                (clone_rect.min.x - expected_min.x).abs() < 1e-3
                    && (clone_rect.min.y - expected_min.y).abs() < 1e-3,
                "克隆位置应为 ({x},{y})，实际 {:?}",
                clone_rect.min
            );
            assert_eq!(clone_rect.size(), Vec2::splat(*size));
            assert_eq!(*alpha, *expected_alpha);
            max_right = max_right.max(clone_rect.right());
            min_top = min_top.min(clone_rect.top());
            max_bottom = max_bottom.max(clone_rect.bottom());
            min_left = min_left.min(clone_rect.left());
        }
        assert!(
            (max_right - rect.right()).abs() < 1e-3,
            "最右克隆的右缘应贴 rect 右边（图案盒宽 122）"
        );
        assert!(
            (min_top - rect.top()).abs() < 1e-3,
            "最上克隆顶缘应贴 rect 顶边"
        );
        assert!(
            (max_bottom - min_top - 56.0).abs() < 1e-3,
            "图案盒高应为 56"
        );
        assert!(
            (max_right - min_left - 113.0).abs() < 1e-3,
            "克隆的横向跨度应为 122 - 9 = 113（最左克隆 x=9，最右右缘 x=122）"
        );
        assert!(
            (min_left - (rect.right() - 122.0) - 9.0).abs() < 1e-3,
            "最左克隆应落在图案盒 x=9，图案盒宽 122 贴 rect 右边"
        );
    }

    /// 窄 rect：图案盒仍以 rect 右边为锚点，左侧克隆会伸到 rect 外 —— 必须靠裁剪
    /// 限制在 rect 内；最右克隆完整落在 rect 内。
    #[test]
    fn reply_pattern_layout_on_narrow_rect_needs_clipping() {
        let rect = Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(100.0, 44.0));
        let layout = reply_pattern_layout(rect);
        // origin_x = 100 - 122 = -22；克隆 0（x=9,size=20）占 [-13, 7]，左半在 rect 外。
        assert!(
            layout[0].0.left() < rect.left(),
            "窄 rect 下左侧克隆应伸出 rect"
        );
        assert!(layout[0].0.intersects(rect), "但仍有一部分在 rect 内可见");
        let clipped = layout[0].0.intersect(rect);
        assert!((clipped.left() - 0.0).abs() < 1e-3);
        assert!((clipped.width() - 7.0).abs() < 1e-3);
        // 最右克隆（x=103, size=19）右缘正好是 rect.right()。
        assert!((layout[4].0.right() - rect.right()).abs() < 1e-3);
        assert!(layout[4].0.intersects(rect));
    }

    /// 非法 / 缺失 id：直接 false，不画替代字形；未缓存的正 id 登记 missing 后返回 false。
    #[test]
    fn paint_reply_pattern_rejects_invalid_ids_and_registers_missing() {
        clear_custom_emoji_cache();
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(200.0, 80.0));
        let mut results = Vec::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            results.push(paint_reply_pattern(ui, None, rect, Color32::WHITE));
            results.push(paint_reply_pattern(ui, Some(0), rect, Color32::WHITE));
            results.push(paint_reply_pattern(ui, Some(-7), rect, Color32::WHITE));
            results.push(paint_reply_pattern(
                ui,
                Some(424_242),
                rect,
                Color32::from_rgb(0x40, 0x8a, 0xcf),
            ));
        });
        output.textures_delta.clear();
        assert_eq!(results, [false, false, false, false]);
        assert!(
            output.shapes.is_empty(),
            "未缓存 / 非法 id 不得画任何替代字形或形状"
        );
        let missing = take_missing_custom_emojis();
        assert_eq!(missing, [424_242], "未缓存的正 id 应恰好登记一次 missing");
        clear_custom_emoji_cache();
    }

    /// 空 / 负尺寸 rect：即使 id 合法也不登记、不绘制。
    #[test]
    fn paint_reply_pattern_rejects_empty_rect() {
        clear_custom_emoji_cache();
        let ctx = egui::Context::default();
        let mut results = Vec::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            results.push(paint_reply_pattern(
                ui,
                Some(313_131),
                Rect::from_min_size(Pos2::new(4.0, 4.0), Vec2::new(0.0, 20.0)),
                Color32::WHITE,
            ));
            results.push(paint_reply_pattern(
                ui,
                Some(313_131),
                Rect::from_min_size(Pos2::new(4.0, 4.0), Vec2::new(20.0, -1.0)),
                Color32::WHITE,
            ));
        });
        output.textures_delta.clear();
        assert_eq!(results, [false, false]);
        assert!(take_missing_custom_emojis().is_empty());
        clear_custom_emoji_cache();
    }
}
