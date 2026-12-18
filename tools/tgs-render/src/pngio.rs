//! 最小的 RGBA8 PNG 写出（走 png crate）。

use std::path::Path;

pub fn write_rgba(path: &Path, width: u32, height: u32, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建目录 {} 失败: {e}", parent.display()))?;
        }
    }
    let expected = width as usize * height as usize * 4;
    if data.len() != expected {
        return Err(format!(
            "像素长度不符: {} != {expected} ({width}x{height})",
            data.len()
        ));
    }
    let file = std::fs::File::create(path)
        .map_err(|e| format!("创建 {} 失败: {e}", path.display()))?;
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| format!("写 PNG 头失败: {e}"))?;
    writer
        .write_image_data(data)
        .map_err(|e| format!("写 PNG 数据失败: {e}"))?;
    writer.finish().map_err(|e| format!("结束 PNG 写入失败: {e}"))?;
    Ok(())
}
