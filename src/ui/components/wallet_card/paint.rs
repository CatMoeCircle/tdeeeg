//! 绘制原语：透视投影、圆角 Mesh、卡面光场底图与卡面/文字绘制。
//!
//! 光场底图按（像素宽, 像素高, 配色）缓存纹理；Projection 负责 rotateX/rotateY 透视投影；
//! rounded_mesh 系列给出圆角裁剪的 Mesh；paint_tracked_text 系列负责卡面字距排版。

use std::cell::RefCell;

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Mesh, Pos2, Rect, Shape, Stroke, TextureHandle,
    TextureOptions, Vec2,
};

use super::state::{color_lerp, mix_rgb, CardMaterial, Palette, TiltState};
use super::{PERSPECTIVE, THICKNESS_LAYERS, THICKNESS_STEP};

// ── 卡面底图：81 系数八阶切比雪夫光场──────────

/// T_m(x)·T_n(y) 的系数，按行主序、m 为 x 方向下标（原值）。
const CARD_COEFFICIENTS: [f32; 81] = [
    118.0459, -0.1993, -1.9499, -0.3581, -0.1884, 0.0752, -0.0598, -0.0315, 0.0823, 0.5941,
    22.9577, 0.2901, -3.9166, -0.1754, 0.3298, -0.0608, 0.0092, 0.0263, 7.0904, -0.7712, 5.2530,
    -0.6835, -1.6036, -0.0401, 0.1089, 0.0695, 0.0446, -1.0808, -4.8400, -0.7890, 4.5892, -0.0112,
    -1.7080, -0.1678, 0.7630, 0.0268, -4.1491, 1.4799, -0.4228, 0.1035, 1.8677, -0.3253, -0.8088,
    0.0105, 0.3258, 0.8774, 0.7157, 0.7613, -2.0285, -0.0873, 1.6007, -0.1436, -0.7490, -0.0764,
    1.6674, -0.6969, -0.8391, 0.2396, -0.8686, 0.1778, 0.8620, -0.2154, -0.4107, -0.9459, 0.0717,
    -0.2927, 1.0214, 0.4710, -1.0809, -0.0763, 1.4813, -0.0732, -1.1380, 0.7543, 1.4322, -0.2560,
    -0.0463, 0.1971, -0.4624, 0.1627, 0.8466,
];
const FIELD_MIDPOINT: f32 = 117.12;
const GREEN_OFFSET: f32 = 6.651125809;
const GREEN_SCALE: f32 = 0.825496426;
const RED_SLOPE: f32 = 0.488476;
const RED_OFFSET: f32 = -50.37209;
const BLUE_BASE: f32 = 250.0;
const BLUE_SPAN: f32 = 5.0;
const BAYER_4: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

pub(super) fn sample_lightness(x: f32, y: f32) -> f32 {
    let mut tx = [0.0f32; 9];
    let mut ty = [0.0f32; 9];
    tx[0] = 1.0;
    tx[1] = x;
    ty[0] = 1.0;
    ty[1] = y;
    for n in 2..9 {
        tx[n] = 2.0 * x * tx[n - 1] - tx[n - 2];
        ty[n] = 2.0 * y * ty[n - 1] - ty[n - 2];
    }
    let mut value = 0.0;
    for m in 0..9 {
        for n in 0..9 {
            value += CARD_COEFFICIENTS[m * 9 + n] * tx[m] * ty[n];
        }
    }
    value
}

pub(super) fn lightness_to_rgb(lightness: f32) -> [f32; 3] {
    let green = (lightness - GREEN_OFFSET) / GREEN_SCALE;
    let red = RED_SLOPE * green + RED_OFFSET;
    let ramp = ((green - 107.0) / 56.0).clamp(0.0, 1.0);
    let blue = BLUE_BASE + ramp * BLUE_SPAN;
    [red, green, blue]
}

/// 底图缓存键：像素尺寸 + 礼物配色（蓝卡用 gift=false）。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct SurfaceKey {
    width: u32,
    height: u32,
    gift: bool,
    center: u32,
    edge: u32,
}

thread_local! {
    /// 卡面底图按（宽, 高, 配色）缓存；最多 6 张，超出整体清空（正常只会用到 2~3 张）。
    static SURFACE_CACHE: RefCell<Vec<(SurfaceKey, TextureHandle)>> = const { RefCell::new(Vec::new()) };
}

fn surface_texture(ctx: &egui::Context, rect: Rect, palette: Option<Palette>) -> TextureHandle {
    // 贴图按**物理像素**生成（物理像素 = 逻辑像素 × 设备像素比）：150% 缩放下卡片有
    // 705 物理像素宽，若仍按固定 2× 逻辑像素（固定 2× 是 940）再拉伸，卡面就会比屏幕软一层。
    let ppp = ctx.pixels_per_point().max(0.5);
    // 大卡底图是极平滑的光场：按物理像素的一半生成，肉眼无差别，但生成成本只有 1/4
    // （81 项切比雪夫逐像素采样，debug 下一次要几百毫秒，正好卡在「点开大卡」那一下）。
    let scale = if rect.width() * ppp > 256.0 { 0.5 } else { 1.0 };
    let mut width_px = (rect.width() * ppp * scale).round().max(1.0);
    let mut height_px = (rect.height() * ppp * scale).round().max(1.0);
    // 上限只防止异常调用撑爆显存（4K 下 470pt 卡片约 940 物理像素，远低于此）。
    if width_px > 2048.0 {
        let factor = 2048.0 / width_px;
        width_px = 2048.0;
        height_px = (height_px * factor).round().max(1.0);
    }

    let key = match palette {
        Some(p) => SurfaceKey {
            width: width_px as u32,
            height: height_px as u32,
            gift: true,
            center: p.center & 0x00ff_ffff,
            edge: p.edge & 0x00ff_ffff,
        },
        None => SurfaceKey {
            width: width_px as u32,
            height: height_px as u32,
            gift: false,
            center: 0,
            edge: 0,
        },
    };

    if let Some(texture) = SURFACE_CACHE.with(|cache| {
        cache
            .borrow()
            .iter()
            .find(|(cached, _)| *cached == key)
            .map(|(_, texture)| texture.clone())
    }) {
        return texture;
    }

    let w = key.width as usize;
    let h = key.height as usize;
    let mut pixels = vec![0u8; w * h * 4];
    match palette {
        None => {
            for y in 0..h {
                // p.y 在图像顶部为 +1
                let py = 1.0 - (2.0 * (y as f32 + 0.5)) / h as f32;
                for x in 0..w {
                    let px = (2.0 * (x as f32 + 0.5)) / w as f32 - 1.0;
                    let raw = sample_lightness(px, py);
                    // 底图是 sRGB PNG 由浏览器解码；本端把 8bit 值直接当线性值上传
                    // 红通道因此整体偏暗约 12（实际 35 vs 48）。这里按同一观感把亮度轴
                    // 轻微上抬，蓝通道保持不变（它本来就已对齐）。
                    let lightness = FIELD_MIDPOINT + (raw - FIELD_MIDPOINT) * 1.06 + 6.0;
                    let [red, green, blue] = lightness_to_rgb(lightness);
                    let dither = (BAYER_4[(y & 3) * 4 + (x & 3)] as f32 / 16.0 - 0.5) * 0.9;
                    let offset = (y * w + x) * 4;
                    pixels[offset] = (red + dither).clamp(0.0, 255.0) as u8;
                    pixels[offset + 1] = (green + dither).clamp(0.0, 255.0) as u8;
                    pixels[offset + 2] = blue.clamp(0.0, 255.0) as u8;
                    pixels[offset + 3] = 255;
                }
            }
        }
        Some(palette) => {
            let center = palette.center & 0x00ff_ffff;
            let edge = palette.edge & 0x00ff_ffff;
            for y in 0..h {
                let fy = (y as f32 + 0.5) / h as f32;
                for x in 0..w {
                    let fx = (x as f32 + 0.5) / w as f32;
                    // radial-gradient(120% 150% at 34% 42%, center 0%, edge 100%)
                    let nx = (fx - 0.34) / 1.20;
                    let ny = (fy - 0.42) / 1.50;
                    let t = (nx * nx + ny * ny).sqrt().clamp(0.0, 1.0);
                    let color = mix_rgb(center, edge, t);
                    let offset = (y * w + x) * 4;
                    pixels[offset] = ((color >> 16) & 0xff) as u8;
                    pixels[offset + 1] = ((color >> 8) & 0xff) as u8;
                    pixels[offset + 2] = (color & 0xff) as u8;
                    pixels[offset + 3] = 255;
                }
            }
        }
    }

    let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &pixels);
    let texture = ctx.load_texture(
        format!(
            "wallet_card_surface_{}_{}_{}",
            key.width,
            key.height,
            key.center ^ key.edge
        ),
        image,
        TextureOptions::LINEAR,
    );

    SURFACE_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 6 {
            cache.clear();
        }
        cache.push((key, texture.clone()));
    });
    texture
}

// ── 透视投影────────────

#[derive(Clone, Copy)]
pub(super) struct Projection {
    origin: Pos2,
    perspective: f32,
    yaw: f32,
    pitch: f32,
}

impl Projection {
    pub(super) fn new(rect: Rect, tilt: TiltState) -> Self {
        Self {
            origin: Pos2::new(
                rect.left() + rect.width() * 0.5,
                rect.top() + rect.height() * 0.45,
            ),
            perspective: PERSPECTIVE,
            yaw: tilt.tilt_y.to_radians(),
            pitch: tilt.tilt_x.to_radians(),
        }
    }

    /// 卡面局部点（z=0，屏幕 px）→ 屏幕点与透视缩放系数。
    fn point(&self, local: Pos2, z: f32) -> (Pos2, f32) {
        let x = local.x - self.origin.x;
        let y = local.y - self.origin.y;

        // CSS transform: rotateX(...) rotateY(...)：先绕 Y 轴，再绕 X 轴。
        let (sy, cy) = self.yaw.sin_cos();
        let x1 = x * cy + z * sy;
        let z1 = -x * sy + z * cy;

        let (sx, cx) = self.pitch.sin_cos();
        let y1 = y * cx - z1 * sx;
        let z2 = y * sx + z1 * cx;

        let k = self.perspective / (self.perspective - z2);
        (Pos2::new(self.origin.x + x1 * k, self.origin.y + y1 * k), k)
    }

    pub(super) fn project(&self, local: Pos2) -> Pos2 {
        self.point(local, 0.0).0
    }

    pub(super) fn scale_at(&self, local: Pos2) -> f32 {
        self.point(local, 0.0).1
    }

    pub(super) fn bbox(&self, rect: Rect) -> Rect {
        let corners = [
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            rect.left_bottom(),
        ];
        let mut min = Pos2::new(f32::INFINITY, f32::INFINITY);
        let mut max = Pos2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
        for corner in corners {
            let point = self.project(corner);
            min.x = min.x.min(point.x);
            min.y = min.y.min(point.y);
            max.x = max.x.max(point.x);
            max.y = max.y.max(point.y);
        }
        Rect::from_min_max(min, max)
    }
}

// ── 圆角矩形 / Mesh 基础 ─────────────────────────────────────

/// 圆角矩形外沿采样点（顺时针，从右上角开始）；半径 0 时仍返回同样数量的点，
/// 保证多层 Mesh 的顶点数一致（内环收缩到 0 时三角化不会错位）。
pub(super) fn rounded_perimeter(rect: Rect, radius: f32, steps: usize) -> Vec<Pos2> {
    let r = radius.clamp(0.0, rect.width().min(rect.height()) * 0.5);
    let mut points = Vec::with_capacity(4 * (steps + 1));
    let corners = [
        (Pos2::new(rect.right() - r, rect.top() + r), -90.0f32),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0),
        (Pos2::new(rect.left() + r, rect.bottom() - r), 90.0),
        (Pos2::new(rect.left() + r, rect.top() + r), 180.0),
    ];
    for (center, start) in corners {
        for i in 0..=steps {
            let angle = (start + 90.0 * i as f32 / steps as f32).to_radians();
            points.push(Pos2::new(
                center.x + angle.cos() * r,
                center.y + angle.sin() * r,
            ));
        }
    }
    points
}

pub(super) fn rounded_rect_sdf(rect: Rect, radius: f32, point: Pos2) -> f32 {
    let half = rect.size() * 0.5;
    let r = radius.clamp(0.0, half.x.min(half.y));
    let qx = (point.x - rect.center().x).abs() - (half.x - r);
    let qy = (point.y - rect.center().y).abs() - (half.y - r);
    let outside = Vec2::new(qx.max(0.0), qy.max(0.0)).length();
    outside + qx.max(qy).min(0.0) - r
}

/// 把圆外的点沿「卡片中心 → 点」的方向夹回圆角矩形边界。
pub(super) fn clamp_inside_rounded(rect: Rect, radius: f32, point: Pos2) -> Pos2 {
    if rounded_rect_sdf(rect, radius, point) <= 0.0 {
        return point;
    }
    let center = rect.center();
    let direction = point - center;
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    for _ in 0..10 {
        let mid = (lo + hi) * 0.5;
        let candidate = center + direction * mid;
        if rounded_rect_sdf(rect, radius, candidate) <= 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    // 二分收敛后取内侧端点：中点的 SDF 可能略大于 0（刚好落在边界外），
    // 调用方（芯片/贴纸夹取）要求点确实在圆角矩形以内。
    center + direction * lo
}

pub(super) fn thin_rect(rect: Rect, inset_x: f32, inset_y: f32) -> Rect {
    Rect::from_min_max(
        Pos2::new(rect.left() + inset_x, rect.top() + inset_y),
        Pos2::new(rect.right() - inset_x, rect.bottom() - inset_y),
    )
}

pub(super) fn intersect_rect(a: Rect, b: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(a.min.x.max(b.min.x), a.min.y.max(b.min.y)),
        Pos2::new(a.max.x.min(b.max.x), a.max.y.min(b.max.y)),
    )
}

/// 圆角矩形内的分层环 Mesh：连接外沿到中心，用于贴图 / 逐顶点渐变，天然是圆角裁剪。
fn rounded_mesh(
    rect: Rect,
    radius: f32,
    rings: usize,
    steps: usize,
    mut vertex: impl FnMut(Pos2) -> (Pos2, Pos2, Color32),
) -> Mesh {
    let mut mesh = Mesh::default();
    let count = 4 * (steps + 1);
    for ring in 0..rings {
        let fraction = ring as f32 / rings as f32;
        let inset = fraction * rect.width().min(rect.height()) * 0.5 * 0.999;
        let ring_rect = rect.shrink(inset);
        let ring_radius = (radius - inset).max(0.0);
        for point in rounded_perimeter(ring_rect, ring_radius, steps) {
            let (position, uv, color) = vertex(point);
            mesh.vertices.push(egui::epaint::Vertex {
                pos: position,
                uv,
                color,
            });
        }
    }

    for ring in 0..rings.saturating_sub(1) {
        let base = ring * count;
        for i in 0..count {
            let a = (base + i) as u32;
            let b = (base + (i + 1) % count) as u32;
            let c = (base + count + i) as u32;
            let d = (base + count + (i + 1) % count) as u32;
            mesh.add_triangle(a, b, c);
            mesh.add_triangle(b, d, c);
        }
    }

    let center = rect.center();
    let (center_position, center_uv, center_color) = vertex(center);
    let center_index = mesh.vertices.len() as u32;
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center_position,
        uv: center_uv,
        color: center_color,
    });
    let last = (rings - 1) * count;
    for i in 0..count {
        let a = (last + i) as u32;
        let b = (last + (i + 1) % count) as u32;
        mesh.add_triangle(a, b, center_index);
    }
    mesh
}

fn proj_rounded_texture(
    projection: &Projection,
    rect: Rect,
    radius: f32,
    rings: usize,
    steps: usize,
    texture: &TextureHandle,
    uv: impl Fn(Pos2) -> Pos2,
) -> Mesh {
    let mut mesh = rounded_mesh(rect, radius, rings, steps, |point| {
        (projection.project(point), uv(point), Color32::WHITE)
    });
    mesh.texture_id = texture.id();
    mesh
}

pub(super) fn proj_rounded_color(
    projection: &Projection,
    rect: Rect,
    radius: f32,
    rings: usize,
    steps: usize,
    color_at: impl Fn(Pos2) -> Color32,
) -> Mesh {
    rounded_mesh(rect, radius, rings, steps, |point| {
        (projection.project(point), Pos2::ZERO, color_at(point))
    })
}

// ── 卡面绘制 ────────────────────────────────────────────────

/// 平滑的盒阴影（近似）：叠 N 圈同心圆角矩形，边缘没有阶梯。
///
/// 为什么不用 `egui::epaint::Shadow`：它的 blur 把阴影按固定步长拆成若干偏移矩形，
/// 在小尺寸卡片（84×51 的缩略卡）上会露出**阶梯状重影**——右侧边缘出现一排错位的
/// 半透明竖条。同心圆角矩形叠加是连续的 alpha 累加，任意尺寸都是平滑衰减。
///
/// `color` 给的是阴影**最深处**的颜色（通常是黑色低 alpha 或材质中性色）；
/// 内部按圈数把它摊薄，累加后中心接近给定 alpha、外圈趋近 0。
pub(super) fn paint_box_shadow(
    painter: &egui::Painter,
    rect: Rect,
    radius: f32,
    offset: Vec2,
    blur: f32,
    color: Color32,
) {
    if rect.width() < 1.0 || rect.height() < 1.0 || blur <= 0.0 {
        return;
    }
    // 圈数越多越平滑；超过模糊半径对应的像素后肉眼已分辨不出，12 圈足够。
    const RINGS: usize = 12;
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    for i in 0..RINGS {
        // k: 0 = 最外圈（最大、最淡），趋近 1 = 核心
        let k = (i as f32 + 1.0) / RINGS as f32;
        let grow = blur * (1.0 - k);
        // 每圈 alpha 递减，累加后边缘平滑；总和不刻意归一，取视觉上与 CSS 接近的曲线。
        let ring_alpha = (a as f32 / RINGS as f32) * (2.2 * k).min(1.6);
        let ring = Rect::from_center_size(
            rect.center() + offset,
            Vec2::new(rect.width() + grow * 2.0, rect.height() + grow * 2.0),
        );
        let ring_radius = (radius + grow).round().clamp(0.0, 255.0) as u8;
        painter.rect_filled(
            ring,
            CornerRadius::same(ring_radius),
            Color32::from_rgba_unmultiplied(r, g, b, ring_alpha.round().clamp(0.0, 255.0) as u8),
        );
    }
}

pub(super) fn paint_shadows(
    painter: &egui::Painter,
    bounds: Rect,
    radius: f32,
    material: &CardMaterial,
    scale: f32,
    tilt: TiltState,
) {
    let spread = (20.0 * scale).min(bounds.width().min(bounds.height()) * 0.5);
    let shadow_rect = bounds.shrink(spread);
    let corners = CornerRadius::same(((radius - spread).max(0.0)).round().clamp(0.0, 255.0) as u8);

    // 0 24px 48px -20px var(--twc-shadow)
    painter.add(
        egui::epaint::Shadow {
            offset: [0, (24.0 * scale).round().clamp(0.0, 127.0) as i8],
            blur: (48.0 * scale).round().clamp(1.0, 255.0) as u8,
            spread: 0,
            color: material.layers.shadow,
        }
        .as_shape(shadow_rect, corners),
    );
    // 0 2px 6px rgb(0 30 60 / 0.14)
    painter.add(
        egui::epaint::Shadow {
            offset: [0, (2.0 * scale).round().clamp(0.0, 127.0) as i8],
            blur: (6.0 * scale).round().clamp(1.0, 255.0) as u8,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(0, 30, 60, 36),
        }
        .as_shape(
            bounds,
            CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8),
        ),
    );

    // 倾斜时整卡泛出一层与卡片同色相的光（.twc.is-tilting .twc-face 第三层阴影）。
    if tilt.tilt_x.abs() + tilt.tilt_y.abs() > 0.5 {
        painter.add(
            egui::epaint::Shadow {
                offset: [0, 0],
                blur: (28.0 * scale).round().clamp(1.0, 255.0) as u8,
                spread: (2.0 * scale).round().clamp(0.0, 127.0) as u8,
                color: material.layers.glow,
            }
            .as_shape(
                bounds,
                CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8),
            ),
        );
    }
}

/// 卡片厚度：同形状沿 Z 轴向后叠 18 层，倾斜时露出的侧边。
pub(super) fn paint_thickness(
    painter: &egui::Painter,
    projection: &Projection,
    rect: Rect,
    radius: f32,
    material: &CardMaterial,
    scale: f32,
    tilt: TiltState,
) {
    if tilt.tilt_x.abs() + tilt.tilt_y.abs() < 0.4 {
        return;
    }
    let steps = 8;
    let points = rounded_perimeter(rect, radius, steps);

    for layer in (1..=THICKNESS_LAYERS).rev() {
        let z = -(layer as f32) * THICKNESS_STEP * scale;
        let mut mesh = Mesh::default();
        let color_at = |point: Pos2| {
            let t = ((point.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
            color_lerp(material.layers.edge_top, material.layers.edge_bottom, t)
        };
        let center = rect.center();
        let (center_position, _) = projection.point(center, z);
        mesh.colored_vertex(center_position, color_at(center));
        for point in &points {
            let (position, _) = projection.point(*point, z);
            mesh.colored_vertex(position, color_at(*point));
        }
        let n = points.len() as u32;
        for index in 0..n {
            mesh.add_triangle(0, index + 1, (index + 1) % n + 1);
        }
        painter.add(Shape::mesh(mesh));
    }
}

pub(super) fn paint_surface(
    painter: &egui::Painter,
    ctx: &egui::Context,
    projection: &Projection,
    rect: Rect,
    radius: f32,
    palette: Option<Palette>,
    crop: f32,
    tilting: bool,
) {
    let texture = surface_texture(ctx, rect, palette);
    let center = rect.center();
    let crop_x = rect.width().max(1.0) * crop;
    let crop_y = rect.height().max(1.0) * crop;
    // 贴图网格的密度直接决定卡面清晰度：UV 是按顶点线性插值的，粗网格会把整张光场底图
    // 抹成一片，并在卡面留下一圈圈同心色带。
    //
    // 但**静止姿态的投影是恒等变换**，UV 插值对大三角形也是精确的：这时 2×2 就够，
    // 48×120（5760 个顶点 / 11k 三角形）纯属每帧白算。倾斜中才需要细网格，
    // 运动中也降到 16×48（拖拽时肉眼分辨不出）。
    let (rings, steps) = if tilting { (10, 24) } else { (2, 2) };
    let mesh = proj_rounded_texture(projection, rect, radius, rings, steps, &texture, |point| {
        Pos2::new(
            0.5 + (point.x - center.x) / crop_x,
            0.5 + (point.y - center.y) / crop_y,
        )
    });
    painter.add(Shape::mesh(mesh));
}

/// .twc-face 的 inset 0 1px 0 白色高光。
pub(super) fn paint_face_highlight(
    painter: &egui::Painter,
    projection: &Projection,
    rect: Rect,
    radius: f32,
) {
    let mut points = Vec::with_capacity(10);
    for i in 0..=8 {
        let x = rect.left() + radius + (rect.width() - 2.0 * radius) * i as f32 / 8.0;
        points.push(projection.project(Pos2::new(x, rect.top() + 0.5)));
    }
    painter.add(Shape::line(
        points,
        Stroke::new(1.0, Color32::from_white_alpha(56)),
    ));
}

// ── 文字 ────────────────────────────────────────────────────

/// 卡面文字的字体。`.twc-amount` / `.twc-unit` / `.twc-name` 都带 font-weight
/// egui 的 `FontId` 没有字重，只能换字体面（见 `theme::medium_font/bold_font`）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CardWeight {
    Regular,
    Medium,
    Bold,
}

fn card_font(weight: CardWeight, size: f32) -> FontId {
    match weight {
        CardWeight::Regular => FontId::proportional(size),
        CardWeight::Medium => crate::theme::medium_font(size),
        CardWeight::Bold => crate::theme::bold_font(size),
    }
}

#[derive(Clone, Copy)]
pub(super) struct TrackedStyle {
    pub(super) size: f32,
    pub(super) color: Color32,
    pub(super) weight: CardWeight,
    pub(super) tracking: f32,
}

/// 画一行带字距的卡面文字（；egui 没有字距，只能逐字累加）。
///
/// 返回值是这行的总宽度（含字距），单位是**卡面局部坐标**（`project` 之前的设计坐标，
/// 不是屏幕像素）：逐字按各自落点的透视系数取字号后，累加的是 `width / k`。
pub(super) fn paint_tracked_text(
    painter: &egui::Painter,
    projection: &Projection,
    local: Pos2,
    text: &str,
    style: TrackedStyle,
    shadow: Option<(Color32, Vec2)>,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let mut cursor = 0.0f32;
    for ch in text.chars() {
        // 每个字按**自己落点**的透视缩放取字号：整行共用一个 k 时，卡片一倾斜，
        // 远端的字仍按近端大小画，看起来就浮在卡面上（和卡面透视对不上）。
        let anchor = local + Vec2::new(cursor, 0.0);
        let k = projection.scale_at(anchor).clamp(0.2, 4.0);
        let font = card_font(style.weight, (style.size * k).max(0.5));
        let at = projection.project(anchor);
        if let Some((shadow_color, offset)) = shadow {
            let galley = painter.layout_no_wrap(ch.to_string(), font.clone(), shadow_color);
            painter.galley(at + offset * k, galley, shadow_color);
        }
        let galley = painter.layout_no_wrap(ch.to_string(), font.clone(), style.color);
        let width = galley.size().x;
        painter.galley(at, galley, style.color);
        // cursor 是**卡面局部坐标**：galley 宽度是屏幕像素，必须除以本字的 k 再累加；
        // 直接加屏幕宽度会让字距随透视缩放漂移（另一半「文字不贴着卡面」的原因）。
        cursor += width / k + style.tracking;
    }
    // 末尾那个字后面不留字距（与浏览器一致）。
    (cursor - style.tracking).max(0.0)
}

/// 同一段文字按指定字重排成一整行时的宽度（含字距），用于在画之前做排版计算。
pub(super) fn measure_tracked(
    painter: &egui::Painter,
    text: &str,
    size: f32,
    weight: CardWeight,
    tracking: f32,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let font = card_font(weight, size);
    let mut width = 0.0;
    for ch in text.chars() {
        width += painter
            .layout_no_wrap(ch.to_string(), font.clone(), Color32::WHITE)
            .size()
            .x
            + tracking;
    }
    (width - tracking).max(0.0)
}

/// 按整行排版（含字距），供投影网格文本复用。
pub(super) fn layout_tracked_galley(
    painter: &egui::Painter,
    text: &str,
    size: f32,
    weight: CardWeight,
    tracking: f32,
    color: Color32,
) -> std::sync::Arc<egui::text::Galley> {
    layout_tracked_galley_with_font(painter, text, card_font(weight, size), tracking, color)
}

pub(super) fn layout_tracked_galley_with_font(
    painter: &egui::Painter,
    text: &str,
    font_id: FontId,
    tracking: f32,
    color: Color32,
) -> std::sync::Arc<egui::text::Galley> {
    let format = egui::TextFormat {
        font_id,
        color,
        extra_letter_spacing: tracking,
        ..Default::default()
    };
    painter.layout_job(egui::text::LayoutJob::single_section(
        text.to_owned(),
        format,
    ))
}

/// 把整行 galley 的 tessellated 字形网格按卡面透视逐顶点投影。
///
/// 逐字排版每帧都会为每个字符生成一个不同的字号（透视缩放），会导致 epaint
/// 的 galley 缓存全部失效：48 字符地址 + 余额 + 卡名在 debug 下要 10–40ms。
/// 这里整行只排版一次，再把字形网格顶点映射到卡面；透视缩放由顶点变换完成，
/// 既保住 3D 观感，也把每帧文本成本压到一个 Mesh。
pub(super) fn paint_galley_projected(
    painter: &egui::Painter,
    projection: &Projection,
    origin: Pos2,
    galley: &egui::text::Galley,
    rotate_90: bool,
    x_scale: f32,
    shadow: Option<(Color32, Vec2)>,
) {
    let [font_w, font_h] = painter.ctx().fonts(|fonts| fonts.font_image_resolution());
    let uv_normalizer = Vec2::new(1.0 / font_w.max(1) as f32, 1.0 / font_h.max(1) as f32);
    let mut mesh = Mesh::default();
    if let Some((shadow_color, offset)) = shadow {
        append_projected_galley(
            &mut mesh,
            projection,
            origin,
            galley,
            rotate_90,
            x_scale,
            offset,
            Some(shadow_color),
            uv_normalizer,
        );
    }
    append_projected_galley(
        &mut mesh,
        projection,
        origin,
        galley,
        rotate_90,
        x_scale,
        Vec2::ZERO,
        None,
        uv_normalizer,
    );
    if !mesh.vertices.is_empty() {
        painter.add(Shape::mesh(mesh));
    }
}

fn append_projected_galley(
    mesh: &mut Mesh,
    projection: &Projection,
    origin: Pos2,
    galley: &egui::text::Galley,
    rotate_90: bool,
    x_scale: f32,
    offset: Vec2,
    color_override: Option<Color32>,
    uv_normalizer: Vec2,
) {
    for row in &galley.rows {
        let source = &row.row.visuals.mesh;
        if source.indices.is_empty() {
            continue;
        }
        if mesh.vertices.is_empty() {
            mesh.texture_id = source.texture_id;
        }
        let base = mesh.vertices.len() as u32;
        let row_origin = origin + row.pos.to_vec2();
        for vertex in &source.vertices {
            let mut local = row_origin + vertex.pos.to_vec2();
            if rotate_90 {
                let delta = local - origin;
                local = origin + Vec2::new(-delta.y, delta.x);
            } else if x_scale != 1.0 {
                local.x = origin.x + (local.x - origin.x) * x_scale;
            }
            mesh.vertices.push(egui::epaint::Vertex {
                pos: projection.project(local + offset),
                uv: (vertex.uv.to_vec2() * uv_normalizer).to_pos2(),
                color: color_override.unwrap_or(vertex.color),
            });
        }
        mesh.indices
            .extend(source.indices.iter().map(|index| base + *index));
    }
}

pub(super) fn paint_text_at(
    painter: &egui::Painter,
    projection: &Projection,
    local: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    shadow: Option<(Color32, Vec2)>,
    bold: bool,
) {
    let weight = if bold {
        CardWeight::Bold
    } else {
        CardWeight::Regular
    };
    paint_tracked_text(
        painter,
        projection,
        local,
        text,
        TrackedStyle {
            size,
            color,
            weight,
            tracking: 0.0,
        },
        shadow,
    );
}

/// CSS `line-height: L` 的行盒比 egui 的 galley 矮多少（负半行距）。
///
/// CSS 行盒把字形居中在 `font-size × L` 的盒子里，而 egui 的 galley 顶是字体 ascent
/// （雅黑 UI 是 1.0156 em）。两者相差 (galley 高 - 行盒高) / 2，卡面文字要往上提这么多
/// 才落在同一条线上；否则所有文字都会整体偏低 3~7pt。
/// 与 [paint_tracked_text] 相同，但整行按 `x_scale` 横向压窄（压到 0.9）。
///
/// epaint 的 `TextShape` 不支持横向缩放，这里把每个字的落点按比例收拢（字宽本身不变），
/// 视觉上等同 scaleX——`.twc-unit` 的字距本来就靠 letter-spacing，压缩后不会互相压边。
pub(super) fn paint_tracked_text_x(
    painter: &egui::Painter,
    projection: &Projection,
    local: Pos2,
    text: &str,
    style: TrackedStyle,
    x_scale: f32,
    shadow: Option<(Color32, Vec2)>,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let mut cursor = 0.0f32;
    for ch in text.chars() {
        let anchor = local + Vec2::new(cursor * x_scale, 0.0);
        let k = projection.scale_at(anchor).clamp(0.2, 4.0);
        let font = card_font(style.weight, (style.size * k).max(0.5));
        let at = projection.project(anchor);
        if let Some((shadow_color, offset)) = shadow {
            let galley = painter.layout_no_wrap(ch.to_string(), font.clone(), shadow_color);
            painter.galley(at + offset * k, galley, shadow_color);
        }
        let galley = painter.layout_no_wrap(ch.to_string(), font.clone(), style.color);
        let width = galley.size().x;
        painter.galley(at, galley, style.color);
        cursor += width / k + style.tracking;
    }
    ((cursor - style.tracking) * x_scale).max(0.0)
}
