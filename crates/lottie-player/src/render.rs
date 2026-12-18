//! 单帧光栅化：直接驱动 tlottie 的 `CPURenderer` 出图。
//!
//! 与 [`crate::Player`] 的分工：`Player` 负责播放时序（定帧、帧率节流、倒放、停止帧）与缓存；
//! 本模块只负责「把指定帧渲成像素」，供批量渲染、缩略图、GIF 导出等一次性出图场景使用。
//! CLI 工具 `tools/tgs-render` 的 render / sheet / gif / batch / bench 都走这里。

use tlottie::{CPURenderer, Composition, Limits, RenderOptions};

use crate::pixel::straight_pixel;
use crate::{AnimError, Result};

/// 固定尺寸的单帧渲染器：复用同一份 tlottie 渲染器与像素缓冲。
pub struct FrameRenderer {
    renderer: CPURenderer,
    pixels: Vec<u32>,
    size: u32,
}

impl FrameRenderer {
    /// 以目标边长（像素）创建渲染器；tlottie 按目标尺寸重新光栅化，不是位图缩放。
    pub fn new(comp: Composition, size: u32) -> Result<FrameRenderer> {
        if size == 0 {
            return Err(AnimError::Render("size 不能为 0".into()));
        }
        let count = (size as usize)
            .checked_mul(size as usize)
            .ok_or_else(|| AnimError::Render("画布尺寸溢出".into()))?;
        Ok(FrameRenderer {
            renderer: CPURenderer::new(comp),
            pixels: vec![0u32; count],
            size,
        })
    }

    /// 底层 Composition（读取 in/out point、帧数、帧率）。
    pub fn composition(&self) -> &Composition {
        self.renderer.composition()
    }

    /// 输出边长。
    pub fn size(&self) -> u32 {
        self.size
    }

    /// 渲染一帧到内部缓冲（帧号按源时间轴，通常为 `in_point + index`）。
    pub fn render(&mut self, frame: f32) -> Result<()> {
        self.renderer
            .render(
                frame,
                &mut self.pixels,
                self.size,
                self.size,
                RenderOptions::default(),
            )
            .map_err(|e| AnimError::Render(format!("帧 {frame} 渲染失败: {e}")))
    }

    /// 内部缓冲的预乘 RGBA（0xAABBGGRR）。
    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    /// 直通 alpha 的 RGBA8（PNG / 非预乘纹理上传用）。
    pub fn to_rgba8(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.pixels.len() * 4];
        for (index, &pixel) in self.pixels.iter().enumerate() {
            let base = index * 4;
            out[base..base + 4].copy_from_slice(&straight_pixel(pixel));
        }
        out
    }

    /// 合成到不透明背景，RGBA8（alpha 恒为 255，供 GIF / 拼图使用）。
    pub fn composite(&self, bg: [u8; 3]) -> Vec<u8> {
        let mut out = vec![255u8; self.pixels.len() * 4];
        for (index, &pixel) in self.pixels.iter().enumerate() {
            let alpha = (pixel >> 24) & 0xff;
            let inv = 255 - alpha;
            let base = index * 4;
            for channel in 0..3 {
                let premultiplied = (pixel >> (channel * 8)) & 0xff;
                out[base + channel] =
                    (premultiplied + (bg[channel] as u32 * inv + 127) / 255).min(255) as u8;
            }
        }
        out
    }
}

/// 一次性渲染（自行解析 JSON，可切换 alpha_only / 抗锯齿），用于对照测试与首帧出图。
pub fn render_frame_pixels(
    json: &[u8],
    size: u32,
    frame: f32,
    alpha_only: bool,
    antialias: bool,
) -> Result<Vec<u32>> {
    if size == 0 {
        return Err(AnimError::Render("size 不能为 0".into()));
    }
    let comp = Composition::parse(json, &Limits::default())
        .map_err(|e| AnimError::Parse(e.to_string()))?;
    let count = (size as usize)
        .checked_mul(size as usize)
        .ok_or_else(|| AnimError::Render("画布尺寸溢出".into()))?;
    let mut pixels = vec![0u32; count];
    let mut renderer = CPURenderer::new(comp);
    let options = RenderOptions {
        alpha_only,
        antialias,
        ..RenderOptions::default()
    };
    renderer
        .render(frame, &mut pixels, size, size, options)
        .map_err(|e| AnimError::Render(format!("渲染失败: {e}")))?;
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEMO: &[u8] = include_bytes!("../tests/fixtures/demo.json");

    fn demo_comp() -> Composition {
        Composition::parse(DEMO, &Limits::default()).expect("demo.json 可解析")
    }

    #[test]
    fn renderer_render_matches_one_shot_pixels() {
        let mut renderer = FrameRenderer::new(demo_comp(), 48).expect("创建渲染器");
        let frame = renderer.composition().in_point + 1.0;
        renderer.render(frame).expect("渲染");
        let one_shot = render_frame_pixels(DEMO, 48, frame, false, true).expect("一次性渲染");
        assert_eq!(renderer.pixels(), one_shot.as_slice());
    }

    #[test]
    fn composite_is_opaque() {
        let mut renderer = FrameRenderer::new(demo_comp(), 32).expect("创建渲染器");
        let frame = renderer.composition().in_point;
        renderer.render(frame).expect("渲染");
        assert_eq!(renderer.to_rgba8().len(), 32 * 32 * 4);
        let composited = renderer.composite([10, 20, 30]);
        assert_eq!(composited.len(), 32 * 32 * 4);
        assert!(composited.chunks_exact(4).all(|pixel| pixel[3] == 255));
    }
}
