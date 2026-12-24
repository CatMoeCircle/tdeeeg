//! 封面纹理缓存与光晕：mini 封面贴图、光晕与封面底部压暗。

use crate::theme;
use eframe::egui;
use eframe::egui::{Color32, Pos2, Rect, Ui};
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

const MAX_COVER_TEXTURES: usize = 48;

thread_local! {
    pub(super) static COVER_TEXTURES: RefCell<HashMap<String, Option<egui::TextureHandle>>> =
        RefCell::new(HashMap::new());
}

/// 切换账号：封面缓存键含 TDLib file_id，旧账号的贴图不能留给新账号复用。
pub(crate) fn clear_cover_textures() {
    COVER_TEXTURES.with(|cache| cache.borrow_mut().clear());
}

pub(super) fn cache_cover_texture(key: String, texture: Option<egui::TextureHandle>) {
    COVER_TEXTURES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= MAX_COVER_TEXTURES && !cache.contains_key(&key) {
            // 封面贴图很轻（64² / 192²）；超限时整体释放，避免长会话无限增长。
            cache.clear();
        }
        cache.insert(key, texture);
    });
}

pub(super) fn cover_cache_key(cover: &crate::store::models::AvatarPhoto) -> String {
    let mut hash = DefaultHasher::new();
    cover.file_id.hash(&mut hash);
    cover.id.hash(&mut hash);
    cover.local_path.hash(&mut hash);
    // The playlist retains the original TDLib snapshot; updateFile publishes the
    // completed thumbnail separately. Upgrade mini/backdrop textures when it lands.
    crate::ui::pages::message::media_cache::resolve_local(
        cover.file_id,
        cover.local_path.as_deref(),
    )
    .hash(&mut hash);
    cover.mini.hash(&mut hash);
    format!("music-cover-{:016x}", hash.finish())
}

pub(super) fn decode_cover(cover: &crate::store::models::AvatarPhoto) -> Option<image::RgbaImage> {
    let downloaded = cover
        .local_path
        .as_ref()
        .filter(|path| path.is_file())
        .cloned()
        .or_else(|| crate::store::media_files::get(cover.file_id));
    if let Some(path) = downloaded {
        // TDLib caches may have no extension; sniff bytes, as the media cache does.
        if let Some(image) = std::fs::read(path)
            .ok()
            .and_then(|bytes| crate::ui::components::image_decode::decode_rgba(&bytes).ok())
        {
            return Some(image);
        }
    }
    // 只剩 minithumbnail：先糊成磨砂面再交给播放器放大铺满（封面小图与整块面板
    // 背景都会把它放大十几倍），尺寸保持原样，不裁切。
    cover
        .mini
        .as_ref()
        .and_then(|bytes| crate::ui::components::mini_thumb::frosted_rgba(bytes))
        .and_then(|(width, height, rgba)| image::RgbaImage::from_raw(width, height, rgba))
}

/// 圆角某一行（距上下边 dy）需要向内缩进的水平量。
fn corner_inset(radius: f32, dy: f32) -> f32 {
    if radius <= 0.0 || dy >= radius {
        return 0.0;
    }
    let d = radius - dy;
    radius - (radius * radius - d * d).max(0.0).sqrt()
}

/// 封面光晕：`-inset-3 / scale-105 / blur-2xl / opacity-50`。
/// 封面后面垫一张自身的高斯模糊副本，四周自然洇出一圈跟随封面的颜色。
///
/// 三个必须做对的点（前几版翻车都在这）：
/// 1. 先模糊再放大——直接放大原图只有马赛克；
/// 2. 模糊前四周补透明边，否则模糊被边缘钳制，光晕退化成硬色板；
/// 3. alpha 按「到封面圆角矩形的距离」平滑衰减，**不要**用 `corner_radius` 裁形状——
///    那样外圈就是一块圆角卡片，看着像第二张封面。
pub(super) fn paint_cover_halo(
    ui: &Ui,
    rect: Rect,
    cover: Option<&crate::store::models::AvatarPhoto>,
) {
    // 是 -inset-3（12px）+ blur-2xl（40px）：220pt 封面上约等于「外扩 30 + sigma 12」。
    // 柔光只贴着封面边缘衰减，不向外拖出额外的色雾。
    const PAD_RATIO: f32 = 0.035;
    let Some(cover) = cover else {
        return;
    };
    let local = crate::ui::pages::message::media_cache::resolve_local(
        cover.file_id,
        cover.local_path.as_deref(),
    );
    let mini_only = cover.file_id == 0 && cover.id == 0 && cover.mini.is_some();
    if local.is_none() && !mini_only {
        return;
    }
    let pad = (rect.width().min(rect.height()) * PAD_RATIO).max(1.0);
    let halo = rect.expand(pad);
    let key = format!("music-halo-{}-{PAD_RATIO:.3}", cover_cache_key(cover));
    let cached = COVER_TEXTURES.with(|cache| cache.borrow().get(&key).cloned());
    let texture = cached.unwrap_or_else(|| {
        let texture = decode_cover(cover)
            .and_then(|image| halo_image(image, PAD_RATIO))
            .map(|image| {
                ui.ctx()
                    .load_texture(key.clone(), image, egui::TextureOptions::LINEAR)
            });
        cache_cover_texture(key, texture.clone());
        texture
    });
    let Some(texture) = texture else {
        return;
    };
    egui::Image::new((texture.id(), halo.size()))
        .tint(Color32::from_white_alpha(if theme::is_dark() {
            155
        } else {
            175
        }))
        .paint_at(ui, halo);
}

/// 封面底部压暗（`inset-x-0 bottom-0 h-1/3 bg-linear-to-t from-black/25 to-transparent`）：
/// 给平封面一点体积感，不然贴上去像张纸。
///
/// 一条 mesh、逐行按圆角内缩，下沿跟着封面圆角走，不会在底角糊出方角。
pub(super) fn paint_cover_shade(ui: &Ui, rect: Rect, radius_pct: u8) {
    const H: f32 = 64.0;
    let radius = (rect.width().min(rect.height()) * radius_pct as f32 / 200.0).round() as u8;
    let shade = Rect::from_min_max(
        Pos2::new(rect.left(), rect.bottom() - rect.height() / 3.0),
        rect.max,
    );
    let step = 2.0_f32;
    let mut mesh = egui::epaint::Mesh::default();
    let mut y = shade.top();
    while y < shade.bottom() {
        let y1 = (y + step).min(shade.bottom());
        // t=0 在渐变顶部（透明），t=1 贴着封面下沿（最深）。
        let c0 = Color32::from_black_alpha(
            ((y - shade.top()) / shade.height().max(1.0) * H as f32).round() as u8,
        );
        let c1 = Color32::from_black_alpha(
            ((y1 - shade.top()) / shade.height().max(1.0) * H as f32).round() as u8,
        );
        let inset0 = corner_inset(radius as f32, rect.bottom() - y);
        let inset1 = corner_inset(radius as f32, rect.bottom() - y1);
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(Pos2::new(rect.left() + inset0, y), c0);
        mesh.colored_vertex(Pos2::new(rect.right() - inset0, y), c0);
        mesh.colored_vertex(Pos2::new(rect.left() + inset1, y1), c1);
        mesh.colored_vertex(Pos2::new(rect.right() - inset1, y1), c1);
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
        y = y1;
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// 光晕贴图：封面缩到 [HALO_EDGE] 见方 → 补透明边 → 预乘 alpha 高斯模糊 → 反预乘。
///
/// **不要**再叠一层「到边框距离」的 alpha 掩码：掩码在封面边缘是 1.0，等于把封面原色
/// 满不透明地外扩一圈，看着就是「封面变大了一块」的圆角卡片（前几版翻车点）。
/// 只留模糊本身的 alpha——模糊天然让边缘振幅掉到 ~50% 并向外衰减，才是那团柔光。
fn halo_image(image: image::RgbaImage, pad_ratio: f32) -> Option<egui::ColorImage> {
    const HALO_EDGE: u32 = 96;
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let scale = HALO_EDGE as f32 / width.max(height) as f32;
    let cover = if scale < 1.0 {
        image::imageops::resize(
            &image,
            ((width as f32 * scale).round() as u32).max(1),
            ((height as f32 * scale).round() as u32).max(1),
            image::imageops::FilterType::Triangle,
        )
    } else {
        image
    };
    let pad_ratio = pad_ratio.clamp(0.02, 0.6);
    // 画布 = 封面 + 2×留边，封面居中（留边 = pad_ratio × 封面边长）。
    let pad = ((cover.width() as f32 * pad_ratio).round() as u32).max(2);
    let canvas = cover.width() + pad * 2;
    let off = pad;
    let mut padded = image::RgbaImage::new(canvas, canvas);
    for (x, y, pixel) in cover.enumerate_pixels() {
        // 预乘 alpha：模糊时颜色按覆盖率一起收敛，边缘不会混出黑边。
        let a = pixel[3] as f32 / 255.0;
        padded.put_pixel(
            x + off,
            y + off,
            image::Rgba([
                (pixel[0] as f32 * a).round() as u8,
                (pixel[1] as f32 * a).round() as u8,
                (pixel[2] as f32 * a).round() as u8,
                pixel[3],
            ]),
        );
    }
    // sigma = 留边 / 3：高斯尾部在贴图边界基本归零（用 0.55 时边界还有约 3% 不透明度，
    // 会在光晕外沿留下一圈**方形**浅边，看着就像一块发光的矩形板）。
    let sigma = (off as f32 / 3.0).max(0.8);
    let blurred = image::imageops::blur(&padded, sigma);
    let mut out = blurred;
    // 反预乘回直通 alpha，交给 egui 正常混合。
    for pixel in out.pixels_mut() {
        let a = pixel[3] as f32 / 255.0;
        if a > 0.0 {
            *pixel = image::Rgba([
                (pixel[0] as f32 / a).min(255.0).round() as u8,
                (pixel[1] as f32 / a).min(255.0).round() as u8,
                (pixel[2] as f32 / a).min(255.0).round() as u8,
                pixel[3],
            ]);
        }
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [out.width() as usize, out.height() as usize],
        out.as_raw(),
    ))
}
