//! GIF 预览编码（gif crate + 中位切分量化）。

use std::io::Write;
use std::path::Path;

pub fn write_gif(path: &Path, size: u32, frames: &[Vec<u8>], delay_cs: u16) -> Result<(), String> {
    if frames.is_empty() {
        return Err("没有可编码的帧".into());
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建目录 {} 失败: {e}", parent.display()))?;
        }
    }
    let expected = size as usize * size as usize * 4;
    let file = std::fs::File::create(path)
        .map_err(|e| format!("创建 {} 失败: {e}", path.display()))?;
    let mut writer = std::io::BufWriter::new(file);
    {
        let mut encoder = gif::Encoder::new(&mut writer, size as u16, size as u16, &[])
            .map_err(|e| format!("GIF 编码器初始化失败: {e}"))?;
        encoder
            .set_repeat(gif::Repeat::Infinite)
            .map_err(|e| format!("GIF 循环设置失败: {e}"))?;
        for (index, rgba) in frames.iter().enumerate() {
            if rgba.len() < expected {
                return Err(format!("第 {index} 帧像素长度不足"));
            }
            let mut pixels = rgba[..expected].to_vec();
            let mut frame = gif::Frame::from_rgba_speed(size as u16, size as u16, &mut pixels, 10);
            frame.delay = delay_cs;
            encoder
                .write_frame(&frame)
                .map_err(|e| format!("GIF 写帧失败: {e}"))?;
        }
    }
    writer.flush().map_err(|e| format!("flush GIF 失败: {e}"))?;
    Ok(())
}
