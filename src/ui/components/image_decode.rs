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

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::jpeg::JpegEncoder;
    use image::Rgba;

    fn jpeg_with_orientation(image: &RgbaImage, orientation: u16) -> Vec<u8> {
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 100)
            .encode_image(image)
            .expect("encode fixture jpeg");
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);

        let mut tiff = Vec::new();
        tiff.extend_from_slice(&[0x49, 0x49, 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00]);
        tiff.extend_from_slice(&[0x01, 0x00]);
        tiff.extend_from_slice(&[0x12, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00]);
        tiff.extend_from_slice(&orientation.to_le_bytes());
        tiff.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]);

        let mut app1 = Vec::new();
        app1.extend_from_slice(&[0xFF, 0xE1]);
        let length = (2 + 6 + tiff.len()) as u16;
        app1.extend_from_slice(&length.to_be_bytes());
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(&tiff);

        let mut out = Vec::with_capacity(jpeg.len() + app1.len());
        out.extend_from_slice(&jpeg[..2]);
        out.extend_from_slice(&app1);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    fn red_left_blue_right() -> RgbaImage {
        RgbaImage::from_fn(16, 8, |x, _| {
            if x < 8 {
                Rgba([240, 20, 20, 255])
            } else {
                Rgba([20, 20, 240, 255])
            }
        })
    }

    #[test]
    fn jpeg_without_exif_keeps_stored_axes() {
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 100)
            .encode_image(&red_left_blue_right())
            .expect("encode jpeg");
        let decoded = decode_rgba(&jpeg).expect("decode jpeg");
        assert_eq!(decoded.dimensions(), (16, 8));
        let left = decoded.get_pixel(3, 4);
        let right = decoded.get_pixel(12, 4);
        assert!(left[0] > left[2], "left half should be red: {left:?}");
        assert!(right[2] > right[0], "right half should be blue: {right:?}");
    }

    #[test]
    fn exif_rotate90_turns_horizontal_into_vertical() {
        let jpeg = jpeg_with_orientation(&red_left_blue_right(), 6);
        let decoded = decode_rgba(&jpeg).expect("decode oriented jpeg");
        assert_eq!(decoded.dimensions(), (8, 16));
        let top = decoded.get_pixel(4, 3);
        let bottom = decoded.get_pixel(4, 12);
        assert!(top[0] > top[2], "rotated top half should be red: {top:?}");
        assert!(
            bottom[2] > bottom[0],
            "rotated bottom half should be blue: {bottom:?}"
        );
    }

    #[test]
    fn invalid_bytes_are_rejected() {
        assert!(decode_rgba(&[0x00, 0x01, 0x02, 0x03]).is_err());
    }
}
