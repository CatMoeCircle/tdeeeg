//! 卡面符号点阵：礼物 symbol 贴纸按六边形点阵铺在卡面上。
//!
//! 落点由固定 hash 抖动、互相推开、补空隙、靠边缩小并淡出得到：同一张卡每次渲染的
//! 位置完全一致，按设计稿尺寸缓存一次。
//!
//! 颜色只取 CardMaterial::pattern（由礼物 backdrop 推导，见 state::material_from_palette），
//! 不写死常量（AGENTS §6.1）；默认蓝卡 pattern_opacity == 0，整层不画。

use eframe::egui::{self, Color32, Mesh, Pos2, Rect, Shape, Ui, Vec2};

use crate::store::message::StickerItem;

use super::media::{paint_quad, texture, Tint};
use super::paint::Projection;
use super::state::{set_color_alpha, CardMaterial};

/// 点阵调参基准高度（TUNING_HEIGHT， 的 TuningHeight 一致）。
const TUNING_HEIGHT: f32 = 205.0;

/// 符号贴图边长（像素）：点阵格子最大约 26pt，2× DPI 取 64 足够。
const SYMBOL_TEXTURE: u32 = 64;

/// 一个符号落点：中心坐标、边长、不透明度（设计稿单位）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PatternSlot {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) size: f32,
    pub(super) alpha: f32,
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// C# unchecked int + 线性同余的确定性伪随机（-1..1）。
fn rnd(seed: i32, salt: i32) -> f32 {
    let v = (seed ^ salt.wrapping_mul(83_492_791))
        .wrapping_mul(1_103_515_245)
        .wrapping_add(12_345);
    (((v as u32) >> 8) & 0xffff) as f32 / 65535.0 * 2.0 - 1.0
}

/// 六边形抖动点阵的落点（保留原浮点运算顺序，抖动图案才稳定）。
pub(super) fn slots(width: f32, height: f32) -> Vec<PatternSlot> {
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let k = height / TUNING_HEIGHT;
    let row = 50.0 * k;
    let col = (row * 2.0) / 3.0_f32.sqrt();
    let base_size = 22.0 * k;
    let sizes = [1.12_f32, 0.95, 0.78];

    let mut xs: Vec<f32> = Vec::new();
    let mut ys: Vec<f32> = Vec::new();
    let mut ss: Vec<f32> = Vec::new();
    let mut alphas: Vec<f32> = Vec::new();

    let n = (width / col).floor() as i32 + 2;
    for r in -3i32..3 {
        let offset = if (r & 1) != 0 { col / 2.0 } else { 0.0 };
        for c in -n..=n {
            let seed = ((r + 7).wrapping_mul(73_856_093)) ^ ((c + 31).wrapping_mul(19_349_663));
            let x = width / 2.0 + c as f32 * col + offset + 0.27 * col * rnd(seed, 1);
            let y = height / 2.0 + (r as f32 + 0.5) * row + 0.27 * row * rnd(seed, 2);
            if x < -col || x > width + col || y < -row || y > height + row {
                continue;
            }
            let pick = (2 * r + c + i32::from(rnd(seed, 3) > 0.55)).rem_euclid(3);
            xs.push(x);
            ys.push(y);
            ss.push(
                sizes[pick as usize]
                    * base_size
                    * (1.0 + 0.05 * ((8.2 * x) / width + (3.1 * y) / height).sin()),
            );
            alphas.push(0.41 + 0.03 * rnd(seed, 4));
        }
    }

    // 互相推开，避免符号叠在一起。
    for _ in 0..8 {
        for i in 0..xs.len() {
            for j in (i + 1)..xs.len() {
                let dx = xs[j] - xs[i];
                let dy = ys[j] - ys[i];
                let d = (dx * dx + dy * dy).sqrt();
                let minimum = 0.62 * row + 0.3 * (ss[i] + ss[j]);
                if d > 0.01 && d < minimum {
                    let push = ((minimum - d) * 0.25) / d;
                    xs[i] -= dx * push;
                    ys[i] -= dy * push;
                    xs[j] += dx * push;
                    ys[j] += dy * push;
                }
            }
        }
    }

    // 补空隙。
    let mut y = row / 4.0;
    while y < height {
        let mut x = col / 4.0;
        while x < width {
            let mut nearest = f32::MAX;
            for i in 0..xs.len() {
                let dx = xs[i] - x;
                let dy = ys[i] - y;
                nearest = nearest.min((dx * dx + dy * dy).sqrt());
            }
            if nearest > 0.8 * row {
                xs.push(x);
                ys.push(y);
                ss.push(base_size * 0.78);
                alphas.push(0.41);
            }
            x += col / 4.0;
        }
        y += row / 4.0;
    }

    let mut out = Vec::new();
    for i in 0..xs.len() {
        let (x, y) = (xs[i], ys[i]);
        let edge = x.min(width - x).min(y.min(height - y));
        let shrink = 0.72 + 0.28 * smooth(9.0 * k, 40.0 * k, edge);
        let size = ss[i] * shrink;
        if edge < size / 2.0 + 4.0 * k {
            continue;
        }
        out.push(PatternSlot {
            x,
            y,
            size,
            alpha: alphas[i]
                * smooth(0.0, 0.2 * width, x.min(width - x))
                * smooth(0.0, 0.2 * height, y.min(height - y)),
        });
    }
    out
}

// 点阵落点缓存：同一张卡（设计稿尺寸相同）每帧落点完全一致，算一次就够。
// 键取设计稿尺寸的千分之一取整，避免 DPI 抖动让缓存无限增长。
thread_local! {
    // 点阵落点缓存（键是设计稿尺寸，值是一次算好的落点表）。
    static SLOT_CACHE: std::cell::RefCell<Vec<((u32, u32), Vec<PatternSlot>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn cached_slots(width: f32, height: f32, scale: f32) -> Vec<PatternSlot> {
    let key = (
        (width / scale.max(0.01) * 1000.0).round().max(0.0) as u32,
        (height / scale.max(0.01) * 1000.0).round().max(0.0) as u32,
    );
    SLOT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((_, slots)) = cache.iter().find(|(cached, _)| *cached == key) {
            return slots.clone();
        }
        let slots = slots(width, height);
        if cache.len() >= 4 {
            cache.clear();
        }
        cache.push((key, slots.clone()));
        slots
    })
}

/// 没有 symbol 贴纸文件时的兜底符号：四角星。
///
/// 这不是伪造礼物的图案：它只表明「这一层是礼物符号点阵」，
/// 礼物 symbol 文件落盘后自动换成真图（在这种情况干脆不铺点阵）。
fn star(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let h = size * 0.5;
    // 四角星（.twc-sparkle 的同形轮廓）：四个尖角在正方向，四个腰在 0.18 处收进去。
    let waist = h * 0.18;
    let ring = [
        Pos2::new(center.x, center.y - h),
        Pos2::new(center.x + waist, center.y - waist),
        Pos2::new(center.x + h, center.y),
        Pos2::new(center.x + waist, center.y + waist),
        Pos2::new(center.x, center.y + h),
        Pos2::new(center.x - waist, center.y + waist),
        Pos2::new(center.x - h, center.y),
        Pos2::new(center.x - waist, center.y - waist),
    ];
    // 三角扇必须从**中心点**出发：直接拿环上第一个尖角当扇心，会连出四个反向三角形，
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, color);
    for point in ring {
        mesh.colored_vertex(point, color);
    }
    let count = ring.len() as u32;
    for index in 0..count {
        mesh.add_triangle(0, index + 1, (index + 1) % count + 1);
    }
    painter.add(Shape::mesh(mesh));
}

fn symbol_path(symbol: &StickerItem) -> Option<std::path::PathBuf> {
    if let Some(path) = &symbol.local_path {
        if path.is_file() {
            return Some(path.clone());
        }
    }
    crate::store::media_files::get(symbol.file_id).filter(|path| path.is_file())
}

/// 卡面点阵层：铺在材质之上、贴纸与文字之下。
pub(super) fn paint_pattern(
    ui: &Ui,
    painter: &egui::Painter,
    projection: &Projection,
    rect: Rect,
    material: &CardMaterial,
    symbol: Option<&StickerItem>,
    scale: f32,
) {
    if material.pattern_opacity <= 0.0 || rect.width() < 1.0 {
        return;
    }
    let slots = cached_slots(rect.width(), rect.height(), scale);
    if slots.is_empty() {
        return;
    }
    let path = symbol.and_then(symbol_path);
    // 一张贴图铺满整层：符号文件按材质色染一次（Tint::Replace），逐格只改顶点 alpha。
    // 每个落点都单独染一张的话，22 个格子就是 22 张贴图，缓存直接被冲掉。
    let texture = path.as_deref().and_then(|path| {
        texture(
            ui.ctx(),
            path,
            SYMBOL_TEXTURE,
            Tint::Replace(material.pattern),
        )
    });
    for slot in slots {
        let alpha = (slot.alpha * material.pattern_opacity).clamp(0.0, 1.0);
        let local = Pos2::new(rect.left() + slot.x, rect.top() + slot.y);
        let screen = projection.project(local);
        // 符号尺寸跟着投影缩放：卡片倾斜时点阵和卡面一起远小近大。
        let side = slot.size * projection.scale_at(local).clamp(0.2, 4.0);
        let cell = Rect::from_center_size(screen, Vec2::splat(side));
        // 顶点色是**预乘**的（贴图也是预乘）：只会把贴图按 alpha 压淡，不会改变色相。
        let tint = Color32::from_white_alpha((alpha * 255.0).round().clamp(0.0, 255.0) as u8);
        match &texture {
            Some(texture) => paint_quad(
                painter,
                [
                    cell.left_top(),
                    cell.right_top(),
                    cell.right_bottom(),
                    cell.left_bottom(),
                ],
                texture,
                tint,
            ),
            None => star(
                painter,
                screen,
                side,
                set_color_alpha(material.pattern, alpha),
            ),
        }
    }
    // symbol 贴纸还在下载：排一次下载并稍后重绘（点阵先用兜底符号占位）。
    if let Some(symbol) = symbol {
        if path.is_none() && symbol.file_id > 0 {
            crate::ui::components::avatars::request_download(
                symbol.file_id,
                crate::tdlib::queue::Priority::Low,
            );
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 点阵落点必须在卡内、尺寸为正、不透明度在 0..1 之间。
    #[test]
    fn slots_stay_inside_the_card() {
        let slots = slots(400.0, 243.0);
        assert!(!slots.is_empty(), "设计稿尺寸必须铺出点阵");
        for slot in &slots {
            assert!(slot.x >= 0.0 && slot.x <= 400.0, "x 出界: {slot:?}");
            assert!(slot.y >= 0.0 && slot.y <= 243.0, "y 出界: {slot:?}");
            assert!(slot.size > 0.0, "尺寸必须为正: {slot:?}");
            assert!(
                (0.0..=1.0).contains(&slot.alpha),
                "不透明度必须在 0..1: {slot:?}"
            );
        }
    }

    /// 同一尺寸的落点必须完全一致（确定性 hash，不允许每帧抖动）。
    #[test]
    fn slots_are_deterministic() {
        assert_eq!(slots(400.0, 243.0), slots(400.0, 243.0));
    }

    /// 小卡（84×51）按同一比例铺点阵：格子按尺寸等比缩小，且必须落在小卡内。
    #[test]
    fn mini_card_pattern_scales_with_the_card() {
        let big = slots(400.0, 243.0);
        let mini = slots(84.0, 51.0);
        assert!(!mini.is_empty(), "缩略卡也要有点阵");
        assert!(
            mini.iter()
                .all(|slot| slot.x >= 0.0 && slot.x <= 84.0 && slot.y >= 0.0 && slot.y <= 51.0),
            "缩略卡的点阵不能跑出卡外"
        );
        // 边长按卡宽等比缩放（84 / 400 ≈ 0.21）。
        let big_max = big.iter().fold(0.0_f32, |acc, slot| acc.max(slot.size));
        let mini_max = mini.iter().fold(0.0_f32, |acc, slot| acc.max(slot.size));
        assert!(
            mini_max < big_max * 0.35,
            "缩略卡格子必须等比缩小：{mini_max} vs {big_max}"
        );
    }
}
