//! 卡面装饰层：极光、黑胶同心纹、锥形反光、镜面高光、星点与倾斜边缘光。

use std::cell::RefCell;
use std::f32::consts::PI;

use eframe::egui::{self, Color32, Mesh, Pos2, Rect, Shape, TextureHandle, Vec2};

use super::animation::tilt_factors;
use super::paint::{clamp_inside_rounded, rounded_perimeter, Projection};
use super::state::{additive, color_lerp, scale_color_alpha, CardMaterial, TiltState};
use super::{TILT_MAX_X, TILT_MAX_Y};

fn aurora_color(point: Pos2, rect: Rect, material: &CardMaterial, dx: f32, dy: f32) -> Color32 {
    let element = Rect::from_min_size(
        Pos2::new(
            rect.left() - 0.34 * rect.width(),
            rect.top() - 0.34 * rect.height(),
        ),
        Vec2::new(1.68 * rect.width(), 1.68 * rect.height()),
    );
    let angle = (-dx * 26.0_f32).to_radians();
    let (sin, cos) = (-angle).sin_cos();
    let delta = point - element.center();
    let rotated = Pos2::new(
        element.center().x + delta.x * cos - delta.y * sin,
        element.center().y + delta.x * sin + delta.y * cos,
    );
    let center = Pos2::new(
        element.left() + (34.0 - dx * 46.0) / 100.0 * element.width(),
        element.top() + (42.0 - dy * 40.0) / 100.0 * element.height(),
    );
    let nx = (rotated.x - center.x) / (0.42 * element.width());
    let ny = (rotated.y - center.y) / (0.46 * element.height());
    let t = (nx * nx + ny * ny).sqrt();

    let color = if t <= 0.36 {
        color_lerp(
            material.layers.aurora_core,
            material.layers.aurora_mid,
            t / 0.36,
        )
    } else if t <= 0.72 {
        color_lerp(
            material.layers.aurora_mid,
            Color32::TRANSPARENT,
            (t - 0.36) / 0.36,
        )
    } else {
        Color32::TRANSPARENT
    };
    // .twc-aurora 是 mix-blend-mode: screen（加色），普通半透明叠色会把卡面压灰。
    // 极光压在底图上很轻：0.72 的 screen 在深蓝底上过亮，减到 0.22。
    additive(scale_color_alpha(color, 0.22))
}

/// 静止态极光贴图的缓存键：像素尺寸 + 两端配色。
#[derive(Clone, Copy, PartialEq, Eq)]
struct AuroraKey {
    width: u32,
    height: u32,
    core: [u8; 4],
    mid: [u8; 4],
}

thread_local! {
    /// 静止姿态（dx = dy = 0）的极光贴图：极光是平滑径向渐变，烘焙成半分辨率贴图后
    /// 每帧只剩一个四边形，不用再算 96×96 个顶点的三角函数（拖拽掉帧的主因）。
    static AURORA_TEXTURES: RefCell<Vec<(AuroraKey, TextureHandle)>> = const { RefCell::new(Vec::new()) };
}

/// 点是否落在圆角矩形内（生成极光贴图时做圆角裁剪）。
fn inside_rounded(local: Pos2, rect: Rect, radius: f32) -> bool {
    let r = radius.clamp(0.0, rect.width().min(rect.height()) * 0.5);
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + r, rect.top() + r),
        Pos2::new(rect.right() - r, rect.bottom() - r),
    );
    if inner.contains(local) {
        return true;
    }
    let nearest = Pos2::new(
        local.x.clamp(inner.left(), inner.right()),
        local.y.clamp(inner.top(), inner.bottom()),
    );
    (local - nearest).length() <= r
}

fn aurora_texture(
    ctx: &egui::Context,
    rect: Rect,
    radius: f32,
    material: &CardMaterial,
) -> TextureHandle {
    let ppp = ctx.pixels_per_point().max(0.5);
    // 半分辨率足够：极光本身就是一片平滑色场，放大看不出来。
    let width = ((rect.width() * ppp * 0.5).round() as u32).clamp(8, 1024);
    let height = ((rect.height() * ppp * 0.5).round() as u32).clamp(8, 1024);
    let key = AuroraKey {
        width,
        height,
        core: material.layers.aurora_core.to_array(),
        mid: material.layers.aurora_mid.to_array(),
    };
    if let Some(texture) = AURORA_TEXTURES.with(|cache| {
        cache
            .borrow()
            .iter()
            .find(|(cached, _)| *cached == key)
            .map(|(_, texture)| texture.clone())
    }) {
        return texture;
    }
    let mut pixels = Vec::with_capacity((width * height) as usize * 4);
    for y in 0..height {
        let fy = (y as f32 + 0.5) / height as f32;
        for x in 0..width {
            let fx = (x as f32 + 0.5) / width as f32;
            let local = Pos2::new(
                rect.left() + fx * rect.width(),
                rect.top() + fy * rect.height(),
            );
            if inside_rounded(local, rect, radius) {
                pixels.extend_from_slice(&aurora_color(local, rect, material, 0.0, 0.0).to_array());
            } else {
                pixels.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    let image =
        egui::ColorImage::from_rgba_premultiplied([width as usize, height as usize], &pixels);
    let texture = ctx.load_texture("wallet-aurora", image, egui::TextureOptions::LINEAR);
    AURORA_TEXTURES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 4 {
            cache.clear();
        }
        cache.push((key, texture.clone()));
    });
    texture
}

/// 卡面极光：**始终**走烘焙贴图（跟着卡面一起投影，只是不再随倾斜滑动）。
///
/// 96×96 的颜色网格每帧要算 9k 个顶点的三角函数，debug 构建下光这一层 20–28ms；
/// 降成 24×24 又会在卡面上留下肉眼可见的同心色带（Gouraud 插值的环），正是用户
/// 反馈的「卡片上面糊了一片」。贴图与姿态无关、明暗变化本来就极轻，倾斜时继续用
/// 同一张图：零每帧成本、无banding，卡片倾斜仍然由投影四边形带到位的。
pub(super) fn paint_aurora(
    painter: &egui::Painter,
    ctx: &egui::Context,
    projection: &Projection,
    rect: Rect,
    radius: f32,
    material: &CardMaterial,
    _dx: f32,
    _dy: f32,
) {
    let texture = aurora_texture(ctx, rect, radius, material);
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    let uvs = [
        Pos2::new(0.0, 0.0),
        Pos2::new(1.0, 0.0),
        Pos2::new(1.0, 1.0),
        Pos2::new(0.0, 1.0),
    ];
    let mut mesh = Mesh::with_texture(texture.id());
    for (corner, uv) in corners.iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: projection.project(*corner),
            uv,
            color: Color32::WHITE,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));
}

/// 黑胶同心纹：7.5px 周期、1.2px 白线，soft-light 近似成很低透明度的白。
pub(super) fn paint_vinyl(
    painter: &egui::Painter,
    projection: &Projection,
    rect: Rect,
    radius: f32,
    scale: f32,
    tilting: bool,
) {
    let center = rect.center();
    let step = 7.5 * scale;
    let line = 1.2 * scale;
    let max_radius = rect.width().max(rect.height()) * 0.75;
    // 倾斜中把角数降到 16：这一层是 5% 白细环，运动中看不出差别，但每个顶点都要做
    // 圆角裁剪 + 投影，64 角在 debug 下要 1.7ms。
    let angles = if tilting { 16usize } else { 64usize };
    // `repeating-radial-gradient(... rgb(255 255 255 / .095) 0 1.2px, transparent 1.2px 7.5px)`
    // 卡面会被压出一圈圈暗纹，和 「亮纹」正好反相（截图对比一眼就能看出来）。
    // soft-light 在蓝底上的效果接近轻微提亮，用预乘白色的低 alpha 即可。
    // soft-light 在蓝底上只提亮一点点，直接叠白要再压一档：9.5% 的 soft-light 观感
    // 约等于 5% 的白色叠加（叠满 9.5% 会出现一圈圈明显的「唱片纹」）。
    let color = Color32::from_rgba_premultiplied(8, 8, 8, 8);

    let mut mesh = Mesh::default();
    let mut ring = 0usize;
    while ring as f32 * step <= max_radius {
        let inner_radius = ring as f32 * step;
        let outer_radius = inner_radius + line;
        let base = mesh.vertices.len() as u32;
        for index in 0..=angles {
            let angle = index as f32 / angles as f32 * 2.0 * PI;
            let direction = Vec2::new(angle.cos(), angle.sin());
            let inner = clamp_inside_rounded(rect, radius, center + direction * inner_radius);
            let outer = clamp_inside_rounded(rect, radius, center + direction * outer_radius);
            mesh.colored_vertex(projection.project(outer), color);
            mesh.colored_vertex(projection.project(inner), color);
        }
        for index in 0..angles {
            let a = base + index as u32 * 2;
            mesh.add_triangle(a, a + 1, a + 2);
            mesh.add_triangle(a + 1, a + 3, a + 2);
        }
        ring += 1;
    }
    painter.add(Shape::mesh(mesh));
}

fn sheen_color(point: Pos2, rect: Rect, material: &CardMaterial, dx: f32) -> Color32 {
    let center = rect.center();
    let css_angle =
        ((point.y - center.y).atan2(point.x - center.x).to_degrees() + 90.0 + 360.0) % 360.0;
    let offset = (css_angle - (205.0 + dx * 7.0)).rem_euclid(360.0);
    let stops: [(f32, Color32); 9] = [
        (0.0, Color32::TRANSPARENT),
        (24.0, material.layers.sheen_a),
        (58.0, Color32::TRANSPARENT),
        (114.0, material.layers.sheen_b),
        (162.0, Color32::TRANSPARENT),
        (212.0, material.layers.sheen_c),
        (270.0, Color32::TRANSPARENT),
        (316.0, material.layers.sheen_b),
        (360.0, Color32::TRANSPARENT),
    ];
    for pair in stops.windows(2) {
        let (from, color_from) = pair[0];
        let (to, color_to) = pair[1];
        if offset <= to {
            let t = if to > from {
                (offset - from) / (to - from)
            } else {
                0.0
            };
            // 扫光同样走 screen 混合；强度按实际观感校正（直接叠 0.8 会让卡面偏亮偏绿）。
            return additive(scale_color_alpha(color_lerp(color_from, color_to, t), 0.45));
        }
    }
    Color32::TRANSPARENT
}

/// 锥形反光（sheen）与镜面高光（gloss）**在静止姿态**合成一张烘焙贴图：两者都是加色层
/// 且相邻，逐帧算 24×144 + 72×72 个顶点在 debug 下要 12ms 左右，是拖拽掉帧的第二大来源。
#[derive(Clone, Copy, PartialEq, Eq)]
struct GlowKey {
    width: u32,
    height: u32,
    a: [u8; 4],
    b: [u8; 4],
    c: [u8; 4],
}

thread_local! {
    static GLOW_TEXTURES: RefCell<Vec<(GlowKey, TextureHandle)>> = const { RefCell::new(Vec::new()) };
}

fn glow_texture(
    ctx: &egui::Context,
    rect: Rect,
    radius: f32,
    material: &CardMaterial,
) -> TextureHandle {
    let ppp = ctx.pixels_per_point().max(0.5);
    let width = ((rect.width() * ppp * 0.5).round() as u32).clamp(8, 1024);
    let height = ((rect.height() * ppp * 0.5).round() as u32).clamp(8, 1024);
    let key = GlowKey {
        width,
        height,
        a: material.layers.sheen_a.to_array(),
        b: material.layers.sheen_b.to_array(),
        c: material.layers.sheen_c.to_array(),
    };
    if let Some(texture) = GLOW_TEXTURES.with(|cache| {
        cache
            .borrow()
            .iter()
            .find(|(cached, _)| *cached == key)
            .map(|(_, texture)| texture.clone())
    }) {
        return texture;
    }
    let mut pixels = Vec::with_capacity((width * height) as usize * 4);
    for y in 0..height {
        let fy = (y as f32 + 0.5) / height as f32;
        for x in 0..width {
            let fx = (x as f32 + 0.5) / width as f32;
            let local = Pos2::new(
                rect.left() + fx * rect.width(),
                rect.top() + fy * rect.height(),
            );
            if !inside_rounded(local, rect, radius) {
                pixels.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let sheen = sheen_color(local, rect, material, 0.0).to_array();
            let gloss = gloss_color(local, rect, 0.0, 0.0).to_array();
            // 两层都是预乘 rgb + alpha 0 的加色，合成时饱和相加即可。
            pixels.push(sheen[0].saturating_add(gloss[0]));
            pixels.push(sheen[1].saturating_add(gloss[1]));
            pixels.push(sheen[2].saturating_add(gloss[2]));
            pixels.push(0);
        }
    }
    let image =
        egui::ColorImage::from_rgba_premultiplied([width as usize, height as usize], &pixels);
    let texture = ctx.load_texture("wallet-glow", image, egui::TextureOptions::LINEAR);
    GLOW_TEXTURES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 4 {
            cache.clear();
        }
        cache.push((key, texture.clone()));
    });
    texture
}

/// 锥形反光 + 镜面高光：和极光一样始终走烘焙贴图（倾斜时不再滑动，也就没有
/// 低密度网格的糊边）。两者都是加色层、彼此相邻，合成一张图一次画完。
pub(super) fn paint_glow(
    painter: &egui::Painter,
    ctx: &egui::Context,
    projection: &Projection,
    rect: Rect,
    radius: f32,
    material: &CardMaterial,
    _dx: f32,
    _dy: f32,
) {
    let texture = glow_texture(ctx, rect, radius, material);
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    let uvs = [
        Pos2::new(0.0, 0.0),
        Pos2::new(1.0, 0.0),
        Pos2::new(1.0, 1.0),
        Pos2::new(0.0, 1.0),
    ];
    let mut mesh = Mesh::with_texture(texture.id());
    for (corner, uv) in corners.iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: projection.project(*corner),
            uv,
            color: Color32::WHITE,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));
}

fn gloss_color(point: Pos2, rect: Rect, dx: f32, dy: f32) -> Color32 {
    let center = Pos2::new(
        rect.left() + (50.0 - dx * 40.0) / 100.0 * rect.width(),
        rect.top() + (50.0 - dy * 38.0) / 100.0 * rect.height(),
    );
    let nx = (point.x - center.x) / (0.48 * rect.width());
    let ny = (point.y - center.y) / (0.52 * rect.height());
    let t = (nx * nx + ny * ny).sqrt();
    let color = if t <= 0.45 {
        color_lerp(
            Color32::from_white_alpha(41),
            Color32::from_white_alpha(13),
            t / 0.45,
        )
    } else if t <= 0.72 {
        color_lerp(
            Color32::from_white_alpha(13),
            Color32::TRANSPARENT,
            (t - 0.45) / 0.27,
        )
    } else {
        Color32::TRANSPARENT
    };
    // 高光是 screen（加色）混合；直接加白会亮一档，这里按观感把强度压到 0.55。
    additive(scale_color_alpha(color, 0.55))
}

/// 卡面装饰星点（百分比坐标 + 设计稿尺寸 + 不透明度）。
const SPARKLES: [(f32, f32, f32, f32); 6] = [
    (8.0, 57.0, 9.0, 0.55),
    (31.0, 54.0, 6.0, 0.45),
    (47.0, 31.0, 5.0, 0.4),
    (67.0, 80.0, 8.0, 0.5),
    (89.0, 26.0, 6.0, 0.45),
    (17.0, 84.0, 5.0, 0.38),
];

pub(super) fn paint_sparkles(
    painter: &egui::Painter,
    projection: &Projection,
    rect: Rect,
    scale: f32,
) {
    for (xp, yp, size, opacity) in SPARKLES {
        let center = Pos2::new(
            rect.left() + xp / 100.0 * rect.width(),
            rect.top() + yp / 100.0 * rect.height(),
        );
        let radius = size * scale * 0.5;
        let alpha = (opacity * 255.0).round().clamp(0.0, 255.0) as u8;
        let color = Color32::from_rgba_premultiplied(alpha, alpha, alpha, alpha);

        let mut mesh = Mesh::default();
        mesh.colored_vertex(projection.project(center), color);
        let mut points = Vec::with_capacity(8);
        for index in 0..8 {
            let angle = index as f32 * PI / 4.0;
            let distance = if index % 2 == 0 {
                radius
            } else {
                radius * 0.32
            };
            points
                .push(projection.project(center + Vec2::new(angle.cos(), angle.sin()) * distance));
        }
        for point in &points {
            mesh.colored_vertex(*point, color);
        }
        for index in 0..8u32 {
            mesh.add_triangle(0, index + 1, (index + 1) % 8 + 1);
        }
        painter.add(Shape::mesh(mesh));
    }
}

/// 倾斜时沿卡沿扫过的冷光：只保留外沿 2px 的渐变环。
pub(super) fn paint_rim_light(
    painter: &egui::Painter,
    projection: &Projection,
    rect: Rect,
    radius: f32,
    material: &CardMaterial,
    tilt: TiltState,
    scale: f32,
) {
    let (dx, dy) = tilt_factors(tilt);
    let intensity = (tilt.tilt_x.abs() / TILT_MAX_X)
        .max(tilt.tilt_y.abs() / TILT_MAX_Y)
        .mul_add(3.0, 0.0)
        .clamp(0.0, 1.0);
    if intensity <= 0.01 {
        return;
    }

    let center = Pos2::new(
        rect.left() + (50.0 - dx * 118.0) / 100.0 * rect.width(),
        rect.top() + (50.0 - dy * 118.0) / 100.0 * rect.height(),
    );
    let outer = rounded_perimeter(rect, radius, 8);
    let inner = rounded_perimeter(rect.shrink(2.0 * scale), (radius - 2.0 * scale).max(0.0), 8);
    let count = outer.len().min(inner.len());

    let mut mesh = Mesh::default();
    let color_at = |point: Pos2| {
        let nx = (point.x - center.x) / (0.58 * rect.width());
        let ny = (point.y - center.y) / (0.70 * rect.height());
        let t = (nx * nx + ny * ny).sqrt();
        let color = if t <= 0.3 {
            color_lerp(material.layers.rim_core, material.layers.rim_mid, t / 0.3)
        } else if t <= 0.62 {
            color_lerp(
                material.layers.rim_mid,
                material.layers.rim_bevel,
                (t - 0.3) / 0.32,
            )
        } else if t <= 0.8 {
            color_lerp(
                material.layers.rim_bevel,
                Color32::TRANSPARENT,
                (t - 0.62) / 0.18,
            )
        } else {
            Color32::TRANSPARENT
        };
        scale_color_alpha(color, intensity)
    };

    for index in 0..=count {
        let i = index % count;
        let color = color_at(outer[i]);
        mesh.colored_vertex(projection.project(outer[i]), color);
        mesh.colored_vertex(projection.project(inner[i]), color);
    }
    for index in 0..count as u32 {
        let a = index * 2;
        mesh.add_triangle(a, a + 1, a + 2);
        mesh.add_triangle(a + 1, a + 3, a + 2);
    }
    painter.add(Shape::mesh(mesh));
}
