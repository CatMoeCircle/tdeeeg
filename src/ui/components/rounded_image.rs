//! 圆角贴图：按**显示矩形**的几何形状裁剪一张方形贴图。
//!
//! 为什么不用「贴图自带 alpha 圆角」：媒体贴图是 cover 裁切的（相册宫格、宽高比
//! 与格子不一致的图片），烘焙在贴图角落的圆弧会被裁掉，露出来的却是方角，
//! 圆角外侧就会漏出几个图像像素。形状必须跟着当前显示矩形走，缩放 / 裁切都成立。
//!
//! 用法：[paint] 画贴图；[rounded_perimeter] 供需要自建三角扇的地方（渐变底）复用。

use eframe::egui::{
    pos2, vec2, Color32, CornerRadius, Mesh, Painter, Pos2, Rect, Shape, TextureId, Ui, Vec2,
};

/// `object-fit: cover` 的 uv 区间：按原比例等比铺满目标矩形并裁掉多余部分。
///
/// 默认居中裁切；`align_top` 为真时纵向贴顶（长截图预览先露出抬头）。
pub fn cover_uv(image_size: Vec2, target_size: Vec2, align_top: bool) -> Rect {
    if image_size.x <= 0.0 || image_size.y <= 0.0 || target_size.x <= 0.0 || target_size.y <= 0.0 {
        return Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    }
    let image_ratio = image_size.x / image_size.y;
    let target_ratio = target_size.x / target_size.y;
    if image_ratio > target_ratio {
        // 原图更宽：左右裁切，居中。
        let visible = target_ratio / image_ratio;
        let left = (1.0 - visible) * 0.5;
        Rect::from_min_max(pos2(left, 0.0), pos2(left + visible, 1.0))
    } else {
        // 原图更高：上下裁切，默认居中，长截图可贴顶。
        let visible = image_ratio / target_ratio;
        let top = if align_top {
            0.0
        } else {
            (1.0 - visible) * 0.5
        };
        Rect::from_min_max(pos2(0.0, top), pos2(1.0, top + visible))
    }
}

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
