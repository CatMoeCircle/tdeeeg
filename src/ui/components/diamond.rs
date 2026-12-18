//! Gram 钻石贴图：3D 钻石渲染器的烘焙产物。
//!
//! 钻石**不是** Lottie/TGS 动画，而是真实 3D 渲染的宝石。这里按三种配色
//! 各烘焙一张 256×208 RGBA 贴图：
//!
//! | 形态 | 典型场景 | 本项目用途 |
//! |---|---|---|
//! | `Blue` | 发送面板 / 交易详情 / 转账气泡（蓝） | **预留**（下一步发送面板） |
//! | `Ice` | 钱包卡片 | 钱包卡当前使用 |
//! | `Cool` | Gram 转账气泡（冷蓝 + 白描边） | **预留**（下一步转账卡片） |
//!
//! 目前是静态贴图；自转 / 拖拽的实时 3D 留给后续（烘焙序列帧或实时 WebGL 渲染器）。

use eframe::egui::{self, Color32, Pos2, Rect, TextureHandle, Vec2};

/// 贴图像素尺寸（三形态一致）。
pub const TEX_W: usize = 256;
pub const TEX_H: usize = 208;

/// 钻石三种形态：发送面板 / 钱包卡 / Gram 转账气泡各用一种。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DiamondForm {
    /// 蓝色：发送面板 / 交易详情（预留）。
    Blue,
    /// 冰白：钱包卡片（默认）。
    #[default]
    Ice,
    /// 冷蓝：Gram 转账气泡（预留）。
    Cool,
}

impl DiamondForm {
    fn index(self) -> usize {
        match self {
            Self::Blue => 0,
            Self::Ice => 1,
            Self::Cool => 2,
        }
    }

    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Blue => crate::assets::bytes("assets/diamond/blue.rgba"),
            Self::Ice => crate::assets::bytes("assets/diamond/ice.rgba"),
            Self::Cool => crate::assets::bytes("assets/diamond/cool.rgba"),
        }
    }
}

/// 形态对应的贴图（进程内缓存，每形态只上传一次）。
pub fn texture(ctx: &egui::Context, form: DiamondForm) -> TextureHandle {
    thread_local! {
        static CACHE: std::cell::RefCell<[Option<TextureHandle>; 3]> =
            std::cell::RefCell::new([None, None, None]);
    }
    let index = form.index();
    CACHE.with(|slot| {
        if let Some(texture) = slot.borrow()[index].as_ref() {
            return texture.clone();
        }
        let image = egui::ColorImage::from_rgba_unmultiplied([TEX_W, TEX_H], form.bytes());
        let texture = ctx.load_texture(
            format!("gram_diamond_{index}"),
            image,
            egui::TextureOptions::LINEAR,
        );
        slot.borrow_mut()[index] = Some(texture.clone());
        texture
    })
}

/// 给定绘制宽度时的包围盒高度（贴图宽高比）。
pub fn size_for_width(width: f32) -> Vec2 {
    Vec2::new(width, width * TEX_H as f32 / TEX_W as f32)
}

/// 钻石底部的柔和投影（实时 3D 路径与静态贴图路径共用）。
pub fn paint_shadow(painter: &egui::Painter, rect: Rect) {
    for i in 0..8 {
        let grow = i as f32 * 0.8;
        painter.circle_filled(
            rect.center() + Vec2::new(0.0, rect.height() * 0.40),
            rect.width() * (0.26 + grow * 0.03),
            Color32::from_rgba_unmultiplied(0, 35, 80, 6),
        );
    }
}

/// 画一颗钻石（静态烘焙贴图，GL 不可用时的回退）+ 底部柔和投影。
pub fn paint(painter: &egui::Painter, ctx: &egui::Context, form: DiamondForm, rect: Rect) {
    paint_shadow(painter, rect);
    painter.image(
        texture(ctx, form).id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}
