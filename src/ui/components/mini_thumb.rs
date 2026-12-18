//! minithumbnail 磨砂：TDLib 内嵌的几十像素底图，统一先糊成一层磨砂面再绘制。
//!
//! 背景：TDLib 的 `minithumbnail`（base64 内嵌 JPEG）只有 30~90 像素。大图还没下载完时，
//! 它要先顶在 48pt 的会话列表头像、200pt 的资料页动态格、整屏的故事查看器上——也就是把
//! 几十像素的小图放大十几倍，马赛克色块、JPEG 振铃、硬边全被放大到肉眼可见，这就是
//! 「原图放大太丑」的来源。
//!
//! 这里的做法是把小图烘成一层**磨砂面**：按 cover 居中裁切 → 缩到很小的边长 →
//! 高斯模糊 → 再升采样回目标边长。抹掉的是像素结构，留下的是整张图的大色块；
//! 之后的放大是对一片平滑色场做线性采样，放大多少倍都不会再出现马赛克。
//!
//! 调用方（`avatars` / `music_player` / `story_viewer` / `profile_content`）只把结果
//! 当普通贴图画出去，不需要再关心放大倍数。

use image::imageops::FilterType;
use image::RgbaImage;

/// 磨砂在低分辨率上做：边长超过它就先缩下来再刷，模糊半径按小图给，代价可以忽略。
pub const FROST_MAX: u32 = 64;

/// 高斯 sigma 相对边长的比例（约 1/16 边长）：足以抹掉 minithumbnail 的像素结构
/// （源图一个像素放大后是 5~10pt 的一块马赛克），又保留「哪儿亮哪儿暗」的构图。
const FROST_SIGMA_RATIO: f32 = 1.0 / 16.0;

/// 图片字节 → `side × side` 正方形磨砂 RGBA（cover 居中裁切，等价 CSS `object-fit: cover`）。
///
/// 缓冲区形状与 `avatars::decode_to_rgba` 一致（边长 `side` 的方图），
/// 现成的圆角遮罩 / 贴图烘焙可以直接复用。
pub fn frosted_square(bytes: &[u8], side: usize) -> Option<Vec<u8>> {
    if side == 0 {
        return None;
    }
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let frosted = frost(&cover_square(&image));
    let side = side.min(u32::MAX as usize) as u32;
    Some(image::imageops::resize(&frosted, side, side, FilterType::Triangle).into_raw())
}

/// 图片字节 → 磨砂后的 `(宽, 高, RGBA)`（不裁切、保持长宽比）。
///
/// 故事封面 / 故事查看器 / 播放器封面这类要按比例铺的贴图用它：模糊只在低分辨率上发生，
/// 返回的尺寸比原图小，但对着一片平滑色场放大本来就看不出差别。
pub fn frosted_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let frosted = frost(&image);
    let (width, height) = frosted.dimensions();
    Some((width, height, frosted.into_raw()))
}

/// 已解码的图片 → 磨砂（不裁切、保持长宽比）。给已经在别处解好的封面用。
pub fn frosted_image(image: &RgbaImage) -> RgbaImage {
    frost(image)
}

/// 低分辨率磨砂：先缩到 [FROST_MAX] 以内再模糊，避免对大图做代价高的卷积。
fn frost(image: &RgbaImage) -> RgbaImage {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return image.clone();
    }
    let scale = (FROST_MAX as f32 / width.max(height) as f32).min(1.0);
    let small = if scale < 1.0 {
        let w = ((width as f32 * scale).round() as u32).max(1);
        let h = ((height as f32 * scale).round() as u32).max(1);
        image::imageops::resize(image, w, h, FilterType::Triangle)
    } else {
        image.clone()
    };
    // sigma 下限 1.0：即使源图只有几像素也要糊开，否则「磨砂」退化成原样放大。
    let sigma = (small.width().max(small.height()) as f32 * FROST_SIGMA_RATIO).max(1.0);
    image::imageops::blur(&small, sigma)
}

/// cover 语义的中心方形裁切（短边为准），短边不足时原样返回。
fn cover_square(image: &RgbaImage) -> RgbaImage {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return RgbaImage::new(1, 1);
    }
    let side = width.min(height);
    let x = (width - side) / 2;
    let y = (height - side) / 2;
    image::imageops::crop_imm(image, x, y, side, side).to_image()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 硬边黑白棋盘：磨砂后中段应该出现灰阶，而不是非黑即白的放大马赛克。
    fn checkerboard(side: u32, cell: u32) -> Vec<u8> {
        let mut image = RgbaImage::new(side, side);
        for y in 0..side {
            for x in 0..side {
                let on = ((x / cell) + (y / cell)) % 2 == 0;
                let value = if on { 255 } else { 0 };
                image.put_pixel(x, y, image::Rgba([value, value, value, 255]));
            }
        }
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("编码 PNG");
        bytes
    }

    #[test]
    fn frosted_square_keeps_requested_side_and_blurs() {
        let bytes = checkerboard(16, 4);
        let rgba = frosted_square(&bytes, 64).expect("磨砂解码");
        assert_eq!(rgba.len(), 64 * 64 * 4);
        // 中心一圈必须被糊成中间调：原图这里是非黑即白的硬边棋盘。
        let mid_pixel = (32 * 64 + 32) * 4;
        assert!(
            (30..=225).contains(&rgba[mid_pixel]),
            "磨砂后中心仍然是纯色 {}，说明没有真正模糊",
            rgba[mid_pixel]
        );
        // alpha 通道不能被模糊破坏（图片本身不透明）。
        assert_eq!(rgba[mid_pixel + 3], 255);
    }

    #[test]
    fn frosted_rgba_keeps_aspect_ratio() {
        let mut image = RgbaImage::new(80, 40);
        for (_, _, pixel) in image.enumerate_pixels_mut() {
            *pixel = image::Rgba([200, 40, 40, 255]);
        }
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("编码 PNG");
        let (width, height, rgba) = frosted_rgba(&bytes).expect("磨砂解码");
        // 不裁切：2:1 的比例保持，长边压到 FROST_MAX。
        assert_eq!((width, height), (FROST_MAX, FROST_MAX / 2));
        assert_eq!(rgba.len() as u32, width * height * 4);
    }

    #[test]
    fn frosted_rgba_keeps_tiny_source_dimensions() {
        // 4×4 这种极小图不放大也不裁切（音乐播放器单测按原尺寸断言）。
        let mut image = RgbaImage::new(4, 4);
        for (_, _, pixel) in image.enumerate_pixels_mut() {
            *pixel = image::Rgba([10, 20, 30, 255]);
        }
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("编码 PNG");
        let (width, height, _) = frosted_rgba(&bytes).expect("磨砂解码");
        assert_eq!((width, height), (4, 4));
    }

    #[test]
    fn broken_bytes_are_rejected() {
        assert!(frosted_square(b"not an image", 64).is_none());
        assert!(frosted_rgba(b"not an image").is_none());
    }
}
