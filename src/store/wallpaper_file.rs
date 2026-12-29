//! 本地壁纸文件：把任意受支持的图片规范成 TDLib `inputBackgroundLocal` 要求的 JPEG。

use std::path::{Path, PathBuf};

const JPEG_QUALITY: u8 = 92;

/// 返回可交给 TDLib 的 JPEG 路径；已是 JPEG 时原样返回，不重复转码。
pub fn ensure_jpeg(path: &Path) -> Result<PathBuf, String> {
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "jpg" | "jpeg") {
        return Ok(path.to_path_buf());
    }
    let bytes = std::fs::read(path).map_err(|error| format!("读取图片失败：{error}"))?;
    let image =
        image::load_from_memory(&bytes).map_err(|error| format!("解码图片失败：{error}"))?;
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut rgb = image::RgbImage::from_pixel(width, height, image::Rgb([255, 255, 255]));
    for (x, y, pixel) in rgba.enumerate_pixels() {
        let alpha = f32::from(pixel[3]) / 255.0;
        let target = rgb.get_pixel_mut(x, y);
        for channel in 0..3 {
            target.0[channel] =
                (f32::from(pixel[channel]) * alpha + 255.0 * (1.0 - alpha)).round() as u8;
        }
    }
    let mut jpeg = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY);
    image::ImageEncoder::write_image(
        encoder,
        rgb.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgb8,
    )
    .map_err(|error| format!("编码 JPEG 失败：{error}"))?;
    let dir = crate::tdlib::default_data_dir().join("wallpapers");
    std::fs::create_dir_all(&dir).map_err(|error| format!("创建壁纸目录失败：{error}"))?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    use std::hash::{Hash, Hasher};
    path.hash(&mut hasher);
    jpeg.len().hash(&mut hasher);
    let out = dir.join(format!("wallpaper-{:016x}.jpg", hasher.finish()));
    std::fs::write(&out, &jpeg).map_err(|error| format!("写入 JPEG 失败：{error}"))?;
    Ok(out)
}
