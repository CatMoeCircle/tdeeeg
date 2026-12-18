//! tlottie 像素格式（0xAABBGGRR，小端内存为 R,G,B,A 预乘）与直通 alpha 的转换。

/// 预乘 RGBA(u32) -> 直通 alpha 的 [R, G, B, A]。
pub(crate) fn straight_pixel(pixel: u32) -> [u8; 4] {
    let alpha = (pixel >> 24) & 0xff;
    if alpha == 0 {
        [0, 0, 0, 0]
    } else if alpha == 255 {
        [
            (pixel & 0xff) as u8,
            ((pixel >> 8) & 0xff) as u8,
            ((pixel >> 16) & 0xff) as u8,
            255,
        ]
    } else {
        let unpremultiply = |channel: u32| (((channel * 255) + alpha / 2) / alpha).min(255) as u8;
        [
            unpremultiply(pixel & 0xff),
            unpremultiply((pixel >> 8) & 0xff),
            unpremultiply((pixel >> 16) & 0xff),
            alpha as u8,
        ]
    }
}
