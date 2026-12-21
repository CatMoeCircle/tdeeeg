//! 静态图片字节的统一解码入口。
//!
//! 相机 / 手机上传的 JPEG、WebP 可能带 EXIF orientation；直接取像素会把横竖方向
//! 和长宽比都画错。这里先按内容嗅探格式，读出 orientation 并应用到像素上，再交给
//! 各页面的缩放 / 圆角 / 贴图缓存。格式不支持或字节损坏仍按解码失败返回。

use std::io::Cursor;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder as _, ImageReader, RgbaImage};

/// 按内容嗅探格式并解码，已应用 EXIF orientation。
///
/// orientation 元数据损坏时退回 `NoTransforms`，不因 EXIF 解析失败丢掉整张图。
pub fn decode(bytes: &[u8]) -> image::ImageResult<DynamicImage> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// 按内容嗅探格式并解码为 RGBA8，已应用 EXIF orientation。
pub fn decode_rgba(bytes: &[u8]) -> image::ImageResult<RgbaImage> {
    Ok(decode(bytes)?.to_rgba8())
}
