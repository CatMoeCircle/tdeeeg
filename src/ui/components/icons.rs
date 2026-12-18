//! Lucide 图标绘制：把 lucide_data.rs 里的路径包成 SVG，用 resvg 光栅化成贴图后按主题色 tint。
//! 图标数据来自 lucide（ISC License，见 THIRD_PARTY.md），光栅化由 resvg（MPL-2.0）完成。
//!
//! 视觉规范（lucide v1.0.0）：24x24 viewBox、
//! stroke-width 2、圆角端点、纯描边无填充。路径数据由 scripts/gen-lucide.mjs 生成
//! 渲染交给成熟的 resvg（path 分词 / 曲线展平 / 描边都不手写）。

use eframe::egui::{self, Color32, Pos2, Ui};

// 生成的数据和本文件同级（src/ui/lucide_data.rs）。这里用 include! 并入本模块
// 避免为了加一行 mod 去改 ui/mod.rs；生成文件里的 super::icons::Icon 指回本模块。
include!("lucide_data.rs");

// 图标枚举 + ALL 常量已搬到共享数据层；通过 re-export 保持 crate::ui::components::icons::Icon 路径可用。
pub use crate::data::icons::Icon;
#[cfg(test)]
pub use crate::data::icons::ALL;

/// 贴图边长范围（物理像素）。图标显示尺寸 13~64pt，按实际 DPR 取桶即可清晰。
const MIN_TEX: u32 = 8;
const MAX_TEX: u32 = 256;

/// 在给定矩形里绘制图标：等比缩放、居中，颜色通过贴图 tint 施加。
pub fn paint(ui: &Ui, icon: Icon, rect: egui::Rect, color: Color32) {
    let side = rect.width().min(rect.height());
    if !(side > 0.0) {
        return;
    }
    // 按物理像素取整到 4px 桶：同一图标同一尺寸只光栅化一次，避免拉伸模糊。
    let px = ((side * ui.ctx().pixels_per_point()).round() as u32).clamp(MIN_TEX, MAX_TEX);
    let px = ((px + 3) / 4) * 4;
    let tex = texture(ui, icon, px);
    let square = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(side));
    ui.painter().image(
        tex.id(),
        square,
        egui::Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
        color,
    );
}

/// 在给定矩形里绘制图标，并绕矩形中心旋转 `radians`。
///
/// 旋转在绘制阶段对已缓存的贴图四边形做（不重新光栅化）
/// Tailwind 的 `rotate-45`：图钉转 45° 就是 Telegram 那个斜向图钉。
/// 注意 45° 后的外接框会放大约 √2，调用方按需要留出空隙。
pub fn paint_rotated(ui: &Ui, icon: Icon, rect: egui::Rect, color: Color32, radians: f32) {
    let side = rect.width().min(rect.height());
    if !(side > 0.0) {
        return;
    }
    let px = ((side * ui.ctx().pixels_per_point()).round() as u32).clamp(MIN_TEX, MAX_TEX);
    let px = ((px + 3) / 4) * 4;
    let tex = texture(ui, icon, px);
    let center = rect.center();
    let half = side * 0.5;
    let (sin, cos) = radians.sin_cos();
    let corner = |dx: f32, dy: f32| {
        Pos2::new(
            center.x + dx * cos - dy * sin,
            center.y + dx * sin + dy * cos,
        )
    };
    let mut mesh = egui::Mesh::with_texture(tex.id());
    for (dx, dy, uv) in [
        (-half, -half, Pos2::new(0.0, 0.0)),
        (half, -half, Pos2::new(1.0, 0.0)),
        (half, half, Pos2::new(1.0, 1.0)),
        (-half, half, Pos2::new(0.0, 1.0)),
    ] {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: corner(dx, dy),
            uv,
            color,
        });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    ui.painter().add(egui::Shape::mesh(mesh));
}

fn texture(ui: &Ui, icon: Icon, px: u32) -> egui::TextureHandle {
    let id = egui::Id::unique(("lucide_icon_tex", icon as usize, px));
    if let Some(tex) = ui.ctx().data_mut(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return tex;
    }
    let image = rasterize(icon, px);
    let tex = ui.ctx().load_texture(
        format!("lucide-{}-{px}", icon as usize),
        image,
        egui::TextureOptions::LINEAR,
    );
    ui.ctx().data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

/// 把图标的 path 数据包成 SVG，交给 resvg 光栅化成白色图标贴图（后续按主题色 tint）。
fn rasterize(icon: Icon, px: u32) -> egui::ColorImage {
    // lucide 规范：24x24 viewBox、stroke-width 2、round cap/join、纯描边无填充。
    let mut svg = String::with_capacity(2048);
    svg.push_str(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" \
         fill=\"none\" stroke=\"#ffffff\" stroke-width=\"2\" \
         stroke-linecap=\"round\" stroke-linejoin=\"round\">",
    );
    for d in paths(icon) {
        svg.push_str("<path d=\"");
        svg.push_str(d);
        svg.push_str("\"/>");
    }
    svg.push_str("</svg>");

    let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default())
        .expect("内置 Lucide 图标 SVG 解析失败");
    let size = tree.size();
    let scale = px as f32 / size.width().max(1.0);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px).expect("图标贴图分配失败");
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    egui::ColorImage::from_rgba_premultiplied([px as usize, px as usize], pixmap.data())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个 Lucide 图标都能被 resvg 渲染出内容。
    #[test]
    fn all_icons_render_with_ink() {
        for icon in ALL {
            let image = rasterize(*icon, 64);
            let inked = image.pixels().iter().filter(|p| p.a() > 0).count();
            assert!(inked > 20, "{icon:?}: 渲染结果为空（{inked}）");
        }
    }
}
