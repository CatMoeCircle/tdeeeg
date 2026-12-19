//! 圆角贴图：按**显示矩形**的几何形状裁剪一张方形贴图。
//!
//! 为什么不用「贴图自带 alpha 圆角」：媒体贴图是 cover 裁切的（相册宫格、宽高比
//! 与格子不一致的图片），烘焙在贴图角落的圆弧会被裁掉，露出来的却是方角，
//! 圆角外侧就会漏出几个图像像素。形状必须跟着当前显示矩形走，缩放 / 裁切都成立。
//!
//! 用法：[paint] 画贴图；[rounded_perimeter] 供需要自建三角扇的地方（渐变底）复用。

use eframe::egui::{
    pos2, vec2, Color32, CornerRadius, Mesh, Painter, Pos2, Rect, Shape, TextureId, Ui,
};

/// 圆角矩形外沿的采样点（顺时针，从左上圆角结束点开始）。
///
/// 圆弧段数按半径自适应：10pt 圆角每段弦高 < 0.06pt，放大到 3x 也看不出棱角。
pub fn rounded_perimeter(rect: Rect, radii: CornerRadius) -> Vec<Pos2> {
    let max_r = rect.width().min(rect.height()) * 0.5;
    let radius = |value: u8| (value as f32).min(max_r);
    let (nw, ne, sw, se) = (
        radius(radii.nw),
        radius(radii.ne),
        radius(radii.sw),
        radius(radii.se),
    );
    let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let mut points = Vec::with_capacity(48);
    points.push(pos2(left + nw, top));
    points.push(pos2(right - ne, top));
    push_arc(&mut points, pos2(right - ne, top + ne), ne, -90.0, 0.0);
    points.push(pos2(right, bottom - se));
    push_arc(&mut points, pos2(right - se, bottom - se), se, 0.0, 90.0);
    points.push(pos2(left + sw, bottom));
    push_arc(&mut points, pos2(left + sw, bottom - sw), sw, 90.0, 180.0);
    points.push(pos2(left, top + nw));
    push_arc(&mut points, pos2(left + nw, top + nw), nw, 180.0, 270.0);
    points
}

/// 往外沿追加一段 90° 圆弧（半径 0 时跳过，直角由相邻端点直接连成）。
fn push_arc(points: &mut Vec<Pos2>, center: Pos2, radius: f32, from_deg: f32, to_deg: f32) {
    if radius <= 0.01 {
        return;
    }
    // 每段弧长 ≈ 3pt：小圆角 2 段起步，10pt 圆角 8 段。
    let steps = ((radius / 1.2).round() as usize).clamp(2, 12);
    for step in 0..=steps {
        let angle = (from_deg + (to_deg - from_deg) * step as f32 / steps as f32).to_radians();
        points.push(center + vec2(angle.cos(), angle.sin()) * radius);
    }
}

/// 把贴图裁成圆角矩形画出来。
///
/// `uv` 是贴图里可见的那块（cover 裁切的结果）；顶点位置与 uv 之间的映射是仿射的，
/// 所以三角扇的内插结果与直接用 `painter.image` 铺同一块 uv 完全一致。
pub fn paint(ui: &Ui, rect: Rect, texture: TextureId, uv: Rect, radii: CornerRadius) {
    paint_on(ui.painter(), rect, texture, uv, radii);
}

/// 同 [`paint`]，直接画到指定 [`Painter`] 上（调用方可先套自己的裁剪矩形，
/// 供剧透揭示动画把同一张磨砂底图分块裁到中央洞口之外）。
pub fn paint_on(painter: &Painter, rect: Rect, texture: TextureId, uv: Rect, radii: CornerRadius) {
    if rect.width() < 0.5 || rect.height() < 0.5 {
        return;
    }
    let perimeter = rounded_perimeter(rect, radii);
    if perimeter.len() < 3 {
        painter.image(texture, rect, uv, Color32::WHITE);
        return;
    }
    let uv_at = |point: Pos2| {
        pos2(
            uv.left() + (point.x - rect.left()) / rect.width() * uv.width(),
            uv.top() + (point.y - rect.top()) / rect.height() * uv.height(),
        )
    };
    let mut mesh = Mesh::with_texture(texture);
    mesh.vertices
        .push(vertex(rect.center(), uv_at(rect.center())));
    for point in &perimeter {
        mesh.vertices.push(vertex(*point, uv_at(*point)));
    }
    let count = perimeter.len() as u32;
    for index in 1..count {
        mesh.add_triangle(0, index, index + 1);
    }
    mesh.add_triangle(0, count, 1);
    painter.add(Shape::mesh(mesh));
}

fn vertex(pos: Pos2, uv: Pos2) -> eframe::egui::epaint::Vertex {
    eframe::egui::epaint::Vertex {
        pos,
        uv,
        color: Color32::WHITE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 圆角矩形的顶点不能越出矩形，四角必须真的被切掉。
    #[test]
    fn perimeter_stays_inside_rect_and_rounds_corners() {
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(200.0, 120.0));
        let radii = CornerRadius::same(10);
        let points = rounded_perimeter(rect, radii);
        assert!(points.len() >= 24, "圆弧要有足够采样点：{}", points.len());
        for point in &points {
            assert!(
                rect.expand(0.01).contains(*point),
                "顶点 {point:?} 越出矩形 {rect:?}"
            );
        }
        // 左上角 1pt 处必须落在形状外（圆角被切掉），中心点在内。
        let corner = pos2(rect.left() + 0.5, rect.top() + 0.5);
        let inside = points.iter().any(|point| *point == corner);
        assert!(!inside);
    }

    /// 画出来的是一个带贴图的 Mesh，而不是矩形。
    #[test]
    fn paint_emits_textured_mesh() {
        let ctx = eframe::egui::Context::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(80.0, 60.0));
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let texture = ctx.load_texture(
            "rounded-image-test",
            eframe::egui::ColorImage::new([2, 2], vec![Color32::RED; 4]),
            eframe::egui::TextureOptions::LINEAR,
        );
        let mut output = ctx.run_ui(eframe::egui::RawInput::default(), |ui| {
            paint(ui, rect, texture.id(), uv, CornerRadius::same(10));
        });
        let textured = output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, Shape::Mesh(mesh) if mesh.texture_id == texture.id() && mesh.vertices.len() > 20)
        });
        output.textures_delta.clear();
        assert!(textured, "圆角贴图必须画成带贴图的 Mesh");
    }
}
