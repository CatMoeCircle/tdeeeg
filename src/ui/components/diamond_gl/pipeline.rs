//! 渲染管线：MSAA 离屏目标（颜色 + 深度 renderbuffer）、解析 blit 与 copy pass 合成。
//!
//! 默认 framebuffer 没有深度缓冲，宝石所有绘制都走自己的 MSAA FBO，最后只把颜色
//! 合成到 egui 目标矩形；退出前必须把 framebuffer / viewport / scissor 还给 egui。

use eframe::egui;
use glow::HasContext;

use super::render::Renderer;

// ─────────────────────────── GL 目标 ───────────────────────────

pub(super) struct Targets {
    pub(super) msaa: glow::Framebuffer,
    pub(super) resolved: glow::Framebuffer,
    pub(super) texture: glow::Texture,
    pub(super) color: glow::Renderbuffer,
    pub(super) depth: glow::Renderbuffer,
    pub(super) width: i32,
    pub(super) height: i32,
}

/// copy pass 的 uniform 位置。
pub(super) struct CopyUniforms {
    image: Option<glow::UniformLocation>,
    opacity: Option<glow::UniformLocation>,
    white: Option<glow::UniformLocation>,
    copy_taps: Option<glow::UniformLocation>,
    copy_step: Option<glow::UniformLocation>,
}

pub(super) unsafe fn copy_uniforms(gl: &glow::Context, program: glow::Program) -> CopyUniforms {
    CopyUniforms {
        image: gl.get_uniform_location(program, "image"),
        opacity: gl.get_uniform_location(program, "opacity"),
        white: gl.get_uniform_location(program, "white"),
        copy_taps: gl.get_uniform_location(program, "copyTaps"),
        copy_step: gl.get_uniform_location(program, "copyStep"),
    }
}

impl Renderer {
    // ── 渲染目标 ──

    pub(super) unsafe fn ensure_targets(
        &mut self,
        gl: &glow::Context,
        width: i32,
        height: i32,
    ) -> Result<(), String> {
        if let Some(t) = self.targets.as_ref() {
            if t.width == width && t.height == height {
                return Ok(());
            }
        }
        self.destroy_targets(gl);

        let msaa = gl
            .create_framebuffer()
            .map_err(|e| format!("diamond: framebuffer: {e}"))?;
        let color = gl
            .create_renderbuffer()
            .map_err(|e| format!("diamond: renderbuffer: {e}"))?;
        let depth = gl
            .create_renderbuffer()
            .map_err(|e| format!("diamond: renderbuffer: {e}"))?;

        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(color));
        gl.renderbuffer_storage_multisample(
            glow::RENDERBUFFER,
            self.samples,
            glow::RGBA8,
            width,
            height,
        );
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth));
        gl.renderbuffer_storage_multisample(
            glow::RENDERBUFFER,
            self.samples,
            glow::DEPTH_COMPONENT16,
            width,
            height,
        );

        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(msaa));
        gl.framebuffer_renderbuffer(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::RENDERBUFFER,
            Some(color),
        );
        gl.framebuffer_renderbuffer(
            glow::FRAMEBUFFER,
            glow::DEPTH_ATTACHMENT,
            glow::RENDERBUFFER,
            Some(depth),
        );
        if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
            return Err("incomplete diamond framebuffer".to_owned());
        }

        let texture = gl
            .create_texture()
            .map_err(|e| format!("diamond: createTexture: {e}"))?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MIN_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MAG_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_S,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_T,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            width,
            height,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(None),
        );

        let resolved = gl
            .create_framebuffer()
            .map_err(|e| format!("diamond: framebuffer: {e}"))?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(resolved));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(texture),
            0,
        );
        if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
            return Err("incomplete diamond resolve framebuffer".to_owned());
        }

        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.bind_renderbuffer(glow::RENDERBUFFER, None);
        gl.bind_texture(glow::TEXTURE_2D, None);

        self.targets = Some(Targets {
            msaa,
            resolved,
            texture,
            color,
            depth,
            width,
            height,
        });
        self.width = width;
        self.height = height;
        Ok(())
    }

    pub(super) unsafe fn destroy_targets(&mut self, gl: &glow::Context) {
        if let Some(t) = self.targets.take() {
            gl.delete_framebuffer(t.msaa);
            gl.delete_framebuffer(t.resolved);
            gl.delete_texture(t.texture);
            gl.delete_renderbuffer(t.color);
            gl.delete_renderbuffer(t.depth);
        }
        self.width = 0;
        self.height = 0;
    }

    /// 把 framebuffer / viewport / scissor 还给 egui。
    ///
    /// egui_glow 在回调之后会重新 prepare_painting（viewport / scissor / blend / program），
    /// 但**不会**重绑 framebuffer：回调里换过离屏 FBO 就必须自己换回来，否则这一帧后续
    /// 所有图元都会被画进离屏纹理（滚动时整页内容消失 / 闪烁）。
    unsafe fn restore_egui_state(
        gl: &glow::Context,
        info: &egui::PaintCallbackInfo,
        output: Option<glow::Framebuffer>,
    ) {
        gl.bind_framebuffer(glow::FRAMEBUFFER, output);
        gl.viewport(
            0,
            0,
            info.screen_size_px[0] as i32,
            info.screen_size_px[1] as i32,
        );
        gl.disable(glow::SCISSOR_TEST);
        gl.enable(glow::BLEND);
        gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
        gl.disable(glow::DEPTH_TEST);
        gl.disable(glow::CULL_FACE);
        gl.depth_mask(true);
    }

    /// 把解析后的结果缩到 egui 的 framebuffer 上，并乘整体透明度。
    pub(super) unsafe fn composite(
        &self,
        gl: &glow::Context,
        info: &egui::PaintCallbackInfo,
        output: Option<glow::Framebuffer>,
        render_width: i32,
        render_height: i32,
        alpha: f32,
    ) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let vp = info.viewport_in_pixels();

        // 可见区域 = callback 矩形 ∩ egui 裁切矩形（例如钱包卡圆角 / 滚动区裁切）
        let clip = info.clip_rect_in_pixels();
        let left = vp.left_px.max(clip.left_px);
        let right = (vp.left_px + vp.width_px).min(clip.left_px + clip.width_px);
        let top = vp.top_px.max(clip.top_px);
        let bottom = (vp.top_px + vp.height_px).min(clip.top_px + clip.height_px);
        let scissor_w = right - left;
        let scissor_h = bottom - top;
        if vp.width_px <= 0 || vp.height_px <= 0 || scissor_w <= 0 || scissor_h <= 0 {
            // 不可见也必须把 framebuffer 换回 egui 的，否则整帧后续图元丢失。
            Self::restore_egui_state(gl, info, output);
            return;
        }
        let screen_h = info.screen_size_px[1] as i32;
        let scissor_y = screen_h - bottom;

        gl.bind_framebuffer(glow::FRAMEBUFFER, output);
        gl.viewport(vp.left_px, vp.from_bottom_px, vp.width_px, vp.height_px);
        gl.enable(glow::SCISSOR_TEST);
        gl.scissor(left, scissor_y, scissor_w, scissor_h);
        gl.disable(glow::DEPTH_TEST);
        gl.disable(glow::CULL_FACE);
        gl.enable(glow::BLEND);
        gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);

        let taps = render_width as f32 / vp.width_px as f32;
        let step = taps / 3.0;

        gl.use_program(Some(self.program_copy));
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(targets.texture));
        gl.uniform_1_i32(self.uniforms_copy.image.as_ref(), 0);
        gl.uniform_1_f32(self.uniforms_copy.opacity.as_ref(), alpha.clamp(0.0, 1.0));
        gl.uniform_1_f32(self.uniforms_copy.white.as_ref(), 0.0);
        gl.uniform_1_f32(self.uniforms_copy.copy_taps.as_ref(), taps);
        gl.uniform_2_f32(
            self.uniforms_copy.copy_step.as_ref(),
            step / render_width as f32,
            step / render_height as f32,
        );
        gl.bind_vertex_array(Some(self.empty_vao));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);

        // 恢复成 egui 期望的状态（egui_glow 回调后还会 prepare 一遍，双保险）
        gl.bind_vertex_array(None);
        gl.bind_texture(glow::TEXTURE_2D, None);
        Self::restore_egui_state(gl, info, output);
    }
}
