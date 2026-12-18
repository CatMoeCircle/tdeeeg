//! 卡面贴纸 / 符号点阵共用的本地文件贴图：TGS 首帧或静态图片 → egui 纹理。
//!
//! 卡面是静态的（贴纸不播放动画，卡面同样是定格画面），所以这里只取首帧；
//! 纹理按（路径, 边长, 着色）缓存，落盘后只解码一次。
//!
//! 着色语义同 SVG 滤镜：`feFlood` 填色 + 按 alpha 合成，只保留贴纸轮廓与
//! 透明度（前者是符号点阵，整层必须是材质的 pattern 色）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, TextureHandle, TextureOptions};

use crate::ui::components::sticker::{classify_media_bytes, MediaKind};

/// 贴纸着色方式。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Tint {
    /// 用给定颜色替换 RGB、只保留 alpha（符号点阵 / 占位符号）。
    Replace(Color32),
    /// 保留原色，并加一圈白描边（卡面给收藏礼物贴纸的白边）。
    ///
    /// 只有**贴纸本身没有自带描边**时才用这一档：礼物贴纸的图源有时已经画好白边，
    /// 再叠一圈会变成两道边。调用方按贴纸数据判断（见 `we` 的 `has_own_outline`）。
    KeepOutlined,
}

impl Tint {
    fn key(self) -> [u8; 4] {
        match self {
            Self::KeepOutlined => [0, 0, 0, 1],
            Self::Replace(color) => color.to_array(),
        }
    }

    /// 白描边半径（像素，按贴图尺寸的固定档位；feMorphology radius 是 2
    /// 在 256px 贴图上等价于约 2）。贴图越大描边越细，所以按边长给档位。
    fn outline_radius(self, size: u32) -> usize {
        match self {
            Self::KeepOutlined => ((size as f32 / 128.0).round() as usize).clamp(1, 4),
            _ => 0,
        }
    }
}

type CacheKey = (PathBuf, u32, [u8; 4]);

thread_local! {
    /// 文件 → 贴图（按边长 / 着色分档）。上限 64 张，超出整体清空。
    static TEXTURES: RefCell<HashMap<CacheKey, Option<TextureHandle>>> =
        RefCell::new(HashMap::new());
}

/// 本地贴纸文件 → 贴图；读不到 / 解不出来（视频贴纸、坏文件）返回 None。
pub(super) fn texture(
    ctx: &egui::Context,
    path: &Path,
    size: u32,
    tint: Tint,
) -> Option<TextureHandle> {
    let size = size.clamp(16, 512);
    let key = (path.to_path_buf(), size, tint.key());
    if let Some(cached) = TEXTURES.with(|cache| cache.borrow().get(&key).cloned()) {
        return cached;
    }
    let texture = load(ctx, path, size, tint);
    TEXTURES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.insert(key, texture.clone());
    });
    texture
}

fn load(ctx: &egui::Context, path: &Path, size: u32, tint: Tint) -> Option<TextureHandle> {
    let bytes = std::fs::read(path).ok()?;
    let image = match classify_media_bytes(&bytes)? {
        MediaKind::Tgs => tgs_image(&bytes, size)?,
        MediaKind::Image => {
            let decoded = image::load_from_memory(&bytes).ok()?;
            let rgba = decoded.to_rgba8();
            egui::ColorImage::from_rgba_unmultiplied(
                [rgba.width() as usize, rgba.height() as usize],
                rgba.as_raw(),
            )
        }
        // 视频贴纸（WebM）没有帧解码管线：返回 None，卡面不显示这枚贴纸。
        MediaKind::Video => return None,
    };
    // 白描边先做（按原图 alpha 膨胀），再上色：顺序反过来会把描边一起染色。
    //
    // 「有的贴纸自带白边，那就用自带的」：先看边缘，图源本身已经有描边就直接用，
    // 不再叠第二圈（叠两圈会变成双线，比没描边更难看）。
    let radius = tint.outline_radius(size);
    let image = if radius > 0 && !has_own_outline(&image) {
        with_white_outline(&image, radius)
    } else {
        image
    };
    let image = apply_tint(image, tint);
    Some(ctx.load_texture(
        format!("wallet-media:{}:{size}:{:?}", path.display(), tint.key()),
        image,
        TextureOptions::LINEAR,
    ))
}

/// TGS 首帧 → 正方形贴图（tlottie 按目标尺寸重新光栅化，不是位图缩放）。
fn tgs_image(bytes: &[u8], size: u32) -> Option<egui::ColorImage> {
    let (json, _) = lottie_player::decode::from_bytes(bytes).ok()?;
    let pixels = lottie_player::render_frame_pixels(&json, size, 0.0, false, true).ok()?;
    let colors: Vec<Color32> = pixels
        .iter()
        .map(|pixel| {
            Color32::from_rgba_premultiplied(
                (pixel & 0xff) as u8,
                ((pixel >> 8) & 0xff) as u8,
                ((pixel >> 16) & 0xff) as u8,
                ((pixel >> 24) & 0xff) as u8,
            )
        })
        .collect();
    Some(egui::ColorImage::new(
        [size as usize, size as usize],
        colors,
    ))
}

/// 贴纸白描边：按 alpha 膨胀 `radius` 像素后填白，等价
/// `feMorphology operator="dilate" radius="2"` + `feFlood #fff` + `feComposite in`。
///
/// 为什么不用「叠几层偏移的贴图」模拟：那是链式 alpha 叠加，贴纸自带的半透明软边
/// 会一层层叠成不透明，描边会变厚变脏。膨胀取的是**邻域 alpha 的最大值**，
/// 半透明区域膨胀后仍然是它自己的半透明，边界干净。
///
/// 输入输出都是 (颜色, alpha) 序列，方便单测。
pub(super) fn dilate_alpha(
    width: usize,
    height: usize,
    alpha_at: impl Fn(usize, usize) -> u8,
    radius: usize,
) -> Vec<u8> {
    let mut out = vec![0u8; width * height];
    if radius == 0 {
        for y in 0..height {
            for x in 0..width {
                out[y * width + x] = alpha_at(x, y);
            }
        }
        return out;
    }
    // 可分离最大值滤波：先横后竖，代价 O(w·h·r) 而不是 O(w·h·r²)。
    let mut horizontal = vec![0u8; width * height];
    for y in 0..height {
        for x in 0..width {
            let lo = x.saturating_sub(radius);
            let hi = (x + radius).min(width.saturating_sub(1));
            let mut best = 0u8;
            for sx in lo..=hi {
                best = best.max(alpha_at(sx, y));
            }
            horizontal[y * width + x] = best;
        }
    }
    for y in 0..height {
        let lo = y.saturating_sub(radius);
        let hi = (y + radius).min(height.saturating_sub(1));
        for x in 0..width {
            let mut best = 0u8;
            for sy in lo..=hi {
                best = best.max(horizontal[sy * width + x]);
            }
            out[y * width + x] = best;
        }
    }
    out
}

/// 给一张已解码的贴图加白描边（膨胀后填白，再用原图覆盖在上层）。
///
/// 结果贴图四周各扩 `radius` 像素，避免描边被原图边界裁掉；
/// 采样时调用方要按扩边后的尺寸画（见 [outlined_size]）。
fn with_white_outline(image: &egui::ColorImage, radius: usize) -> egui::ColorImage {
    let [w, h] = image.resolution();
    if w == 0 || h == 0 || radius == 0 {
        return image.clone();
    }
    let src_pixels = image.pixels();
    let dilated = dilate_alpha(
        w,
        h,
        |x, y| src_pixels[y * w + x].to_srgba_unmultiplied()[3],
        radius,
    );
    let out_w = w + radius * 2;
    let out_h = h + radius * 2;
    let mut pixels = vec![Color32::TRANSPARENT; out_w * out_h];
    // 先铺膨胀得到的白边
    for y in 0..h {
        for x in 0..w {
            let alpha = dilated[y * w + x];
            if alpha == 0 {
                continue;
            }
            pixels[(y + radius) * out_w + (x + radius)] =
                Color32::from_rgba_unmultiplied(255, 255, 255, alpha);
        }
    }
    // 再把原图按 alpha 覆盖到中间
    for y in 0..h {
        for x in 0..w {
            let src = src_pixels[y * w + x];
            let dst = &mut pixels[(y + radius) * out_w + (x + radius)];
            let sa = src.to_srgba_unmultiplied()[3] as f32 / 255.0;
            let [dr, dg, db, da] = dst.to_srgba_unmultiplied();
            let da_f = da as f32 / 255.0;
            let out_a = sa + da_f * (1.0 - sa);
            if out_a <= 0.0 {
                continue;
            }
            let [sr, sg, sb, _] = src.to_srgba_unmultiplied();
            let blend = |s: u8, d: u8| -> u8 {
                (((s as f32 * sa) + (d as f32 * da_f * (1.0 - sa))) / out_a)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            *dst = Color32::from_rgba_unmultiplied(
                blend(sr, dr),
                blend(sg, dg),
                blend(sb, db),
                (out_a * 255.0).round().clamp(0.0, 255.0) as u8,
            );
        }
    }
    egui::ColorImage::new([out_w, out_h], pixels)
}

/// 贴纸图源是否**自带**一圈白描边。
///
/// 用户要求：「贴纸需要有白色的描边……可能有的贴纸自带，那就使用自带的」。
/// 礼物贴纸的图源有一部分本身已经画好白边（比如白兔那张），再叠一圈会变成两道边。
///
/// 判定：看贴图最外一圈像素里有没有**明显不透明**的像素。
/// - 自带描边的图：边缘就是那圈白边，alpha 很高；
/// - 没描边的图：物体居中、四边是透明留白，边缘 alpha 接近 0。
///
/// 取边缘 2 像素宽的边框统计，阈值 0.6：既能认出实心白边，也不会被抗锯齿的
/// 半透明粉尘误判成「有描边」。
fn has_own_outline(image: &egui::ColorImage) -> bool {
    let [w, h] = image.resolution();
    if w < 4 || h < 4 {
        return false;
    }
    let band = 2usize;
    let mut strong = 0usize;
    let mut total = 0usize;
    for y in 0..h {
        for x in 0..w {
            let on_border = x < band || y < band || x + band >= w || y + band >= h;
            if !on_border {
                continue;
            }
            total += 1;
            if image.pixels()[y * w + x].to_srgba_unmultiplied()[3] >= 153 {
                strong += 1;
            }
        }
    }
    total > 0 && (strong as f32 / total as f32) >= 0.6
}

/// 按 [Tint] 重写像素：Replace 只保留 alpha（feFlood + feComposite in 的等价做法）。
fn apply_tint(image: egui::ColorImage, tint: Tint) -> egui::ColorImage {
    let color = match tint {
        // 两种「保留原色」都返回原图：描边在进这里之前就已经按像素画好了。
        Tint::KeepOutlined => return image,
        Tint::Replace(color) => color,
    };
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    let pixels: Vec<Color32> = image
        .pixels()
        .iter()
        .map(|pixel| {
            let alpha = pixel.to_srgba_unmultiplied()[3];
            Color32::from_rgba_unmultiplied(r, g, b, alpha)
        })
        .collect();
    egui::ColorImage::new(image.resolution(), pixels)
}

/// 把贴图画进四边形（uv 线性插值，与卡面底图同一近似口径）。
///
/// `tint` 走顶点色：贴图是**预乘** RGBA，顶点色也按预乘传（`rgb × alpha`），
/// 相乘后正是 CSS 那种「按 alpha 上色」的结果，且不必为每个不透明度另存一张贴图。
pub(super) fn paint_quad(
    painter: &egui::Painter,
    quad: [egui::Pos2; 4],
    texture: &TextureHandle,
    tint: Color32,
) {
    let uvs = [
        egui::Pos2::new(0.0, 0.0),
        egui::Pos2::new(1.0, 0.0),
        egui::Pos2::new(1.0, 1.0),
        egui::Pos2::new(0.0, 1.0),
    ];
    let mut mesh = egui::Mesh::with_texture(texture.id());
    for (corner, uv) in quad.iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: *corner,
            uv,
            color: tint,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dilate_alpha_expands_the_alpha_mask() {
        // 3×3，只有中心不透明：半径 1 的膨胀应把整个 3×3 都变成 255。
        let alpha = |x: usize, y: usize| if x == 1 && y == 1 { 255u8 } else { 0 };
        let dilated = dilate_alpha(3, 3, alpha, 1);
        assert!(dilated.iter().all(|a| *a == 255), "半径 1 应覆盖整张 3×3");

        // 半径 0 是恒等变换。
        let same = dilate_alpha(3, 3, alpha, 0);
        assert_eq!(same[4], 255);
        assert_eq!(same[0], 0);
    }

    #[test]
    fn dilate_alpha_keeps_semi_transparent_values() {
        // 半透明区域膨胀后仍是半透明：不能像链式叠加那样被叠成不透明。
        let alpha = |x: usize, _y: usize| if x == 1 { 128u8 } else { 0 };
        let dilated = dilate_alpha(3, 1, alpha, 1);
        assert_eq!(dilated, vec![128, 128, 128], "膨胀取邻域最大值，不累加");
    }

    #[test]
    fn own_outline_is_detected_from_opaque_border() {
        // 四周不透明、中间透明：图源自带描边。
        let w = 8usize;
        let h = 8usize;
        let mut pixels = vec![Color32::TRANSPARENT; w * h];
        for y in 0..h {
            for x in 0..w {
                let border = x < 2 || y < 2 || x + 2 >= w || y + 2 >= h;
                if border {
                    pixels[y * w + x] = Color32::WHITE;
                }
            }
        }
        let framed = egui::ColorImage::new([w, h], pixels);
        assert!(has_own_outline(&framed), "边缘不透明应判定为自带描边");

        // 物体居中、四边留白：没有描边。
        let mut inner = vec![Color32::TRANSPARENT; w * h];
        inner[3 * w + 3] = Color32::WHITE;
        let plain = egui::ColorImage::new([w, h], inner);
        assert!(!has_own_outline(&plain), "边缘全透明应判定为没有描边");
    }

    #[test]
    fn replace_tint_keeps_alpha_only() {
        let image = egui::ColorImage::new(
            [2, 1],
            vec![
                Color32::from_rgba_unmultiplied(255, 0, 0, 255),
                Color32::from_rgba_unmultiplied(0, 255, 0, 0),
            ],
        );
        let tinted = apply_tint(image, Tint::Replace(Color32::from_rgb(10, 20, 30)));
        assert_eq!(
            tinted.pixels()[0].to_srgba_unmultiplied(),
            [10, 20, 30, 255]
        );
        // 全透明像素仍然是全透明（只替换 RGB，不动 alpha）。
        assert_eq!(tinted.pixels()[1].to_srgba_unmultiplied()[3], 0);
    }

    #[test]
    fn outlined_tint_returns_original_pixels() {
        // 用不透明像素：半透明 Color32 是预乘存储，往返会有 ±1 的量化误差。
        let image =
            egui::ColorImage::new([1, 1], vec![Color32::from_rgba_unmultiplied(1, 2, 3, 255)]);
        let same = apply_tint(image, Tint::KeepOutlined);
        assert_eq!(same.pixels()[0].to_srgba_unmultiplied(), [1, 2, 3, 255]);
    }
}
