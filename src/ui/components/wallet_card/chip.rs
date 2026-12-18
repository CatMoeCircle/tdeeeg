//! QR 银牌芯片：银色渐变、soft-light 叠卡面光场、凹槽与金属高光、命中检测与绘制。

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Shape, Stroke, Ui, Vec2};

use super::paint::{
    intersect_rect, lightness_to_rgb, proj_rounded_color, rounded_perimeter, sample_lightness,
    thin_rect, Projection,
};
use super::state::{add_color, clamp, color_lerp, darken_color, rgb, rgba, CardMaterial};
use super::TILT_DEAD_ZONE;

// ── QR 银牌芯片 ─────────────────────────────────────────────

fn gradient_stops(stops: &[(f32, Color32)], t: f32) -> Color32 {
    let t = clamp(t, 0.0, 1.0);
    if stops.is_empty() {
        return Color32::TRANSPARENT;
    }
    for pair in stops.windows(2) {
        let (from, color_from) = pair[0];
        let (to, color_to) = pair[1];
        if t <= to {
            let local = if to > from {
                (t - from) / (to - from)
            } else {
                0.0
            };
            return color_lerp(color_from, color_to, local);
        }
    }
    stops
        .last()
        .map(|(_, color)| *color)
        .unwrap_or(Color32::TRANSPARENT)
}

/// CSS `mix-blend-mode: soft-light` 的 W3C 公式（逐通道，0..1 归一化）。
fn soft_light_channel(base: f32, blend: f32) -> f32 {
    if blend <= 0.5 {
        base - (1.0 - 2.0 * blend) * base * (1.0 - base)
    } else {
        let d = if base <= 0.25 {
            ((16.0 * base - 12.0) * base + 4.0) * base
        } else {
            base.sqrt()
        };
        base + (2.0 * blend - 1.0) * (d - base)
    }
}

/// 卡面光场在某个卡内点上的颜色（0..1 归一化坐标）。
///
/// 芯片把卡面光场当 `background-image` 再 `background-blend-mode: soft-light` 叠在银面上
/// 于是整个芯片会跟着卡片的光晕一起明暗；没有这一步，芯片就是一块纯白的「贴纸」。
fn field_color_at(u: f32, v: f32) -> [f32; 3] {
    let x = u.clamp(0.0, 1.0) * 2.0 - 1.0;
    let y = 1.0 - v.clamp(0.0, 1.0) * 2.0;
    let lightness = sample_lightness(x, y);
    let rgb = lightness_to_rgb(lightness);
    [rgb[0] / 255.0, rgb[1] / 255.0, rgb[2] / 255.0]
}

fn soft_light(base: Color32, field: [f32; 3]) -> Color32 {
    let [r, g, b, a] = base.to_array();
    let mix = |channel: u8, blend: f32| {
        let base = channel as f32 / 255.0;
        (soft_light_channel(base, blend.clamp(0.0, 1.0)) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_premultiplied(mix(r, field[0]), mix(g, field[1]), mix(b, field[2]), a)
}

fn chip_plate_color(
    point: Pos2,
    chip: Rect,
    material: &CardMaterial,
    scale: f32,
    mini: bool,
    dx: f32,
    dy: f32,
) -> Color32 {
    let u = point.x - chip.left();
    let v = point.y - chip.top();
    let width = chip.width().max(1.0);
    let height = chip.height().max(1.0);

    let mut color = if mini {
        // .wcm-chip: linear-gradient(160deg, #fbfcfd 0%, #dfe3e8 38%, #f4f6f8 58%, #c9ced5 100%)
        let angle = 160.0_f32.to_radians();
        let (sin, cos) = angle.sin_cos();
        let axis = Vec2::new(sin, -cos);
        let length = (width * sin.abs()) + (height * cos.abs());
        let t = ((u - width * 0.5) * axis.x + (v - height * 0.5) * axis.y) / length.max(1.0) + 0.5;
        gradient_stops(
            &[
                (0.0, rgb(0xfbfcfd)),
                (0.38, rgb(0xdfe3e8)),
                (0.58, rgb(0xf4f6f8)),
                (1.0, rgb(0xc9ced5)),
            ],
            t,
        )
    } else {
        // .twc-chip: 银白竖向渐变 + 内阴影（上暗下亮）
        gradient_stops(
            &[
                (0.0, rgb(0xdde2e8)),
                (0.32, rgb(0xe7ebf0)),
                (0.62, rgb(0xf2f5f8)),
                (0.82, rgb(0xf9fbfc)),
                (1.0, rgb(0xe6eaef)),
            ],
            v / height,
        )
    };

    // .twc-chip 的 `background-blend-mode: soft-light`：银面叠卡面光场（260% 放大、
    // 取 46%/42% 处），芯片才有「跟着卡一起明暗」的金属感。少了这一步芯片就是死白的贴纸。
    if !mini {
        let u_unit = (u / width - 0.46) * 2.6 + 0.5;
        let v_unit = (v / height - 0.42) * 2.6 + 0.5;
        color = soft_light(color, field_color_at(u_unit, v_unit));
    }

    if !mini {
        // 凹槽内壁：顶部被槽口挡光压暗、左右压一点、底部吃光。
        let top = 3.0 * scale;
        if v < top {
            color = darken_color(color, 0.22 * (1.0 - v / top.max(0.1)));
        }
        let side = 1.0 * scale;
        if u < side {
            color = darken_color(color, 0.10);
        }
        if width - u < side {
            color = darken_color(color, 0.05);
        }
        if height - v < side {
            color = color_lerp(color, Color32::WHITE, 0.15);
        }

        // 金属高光：随 3D 倾斜在芯片上移动。
        let expanded = Rect::from_min_max(
            chip.min - Vec2::new(0.35 * width, 0.35 * height),
            chip.max + Vec2::new(0.35 * width, 0.35 * height),
        );
        let glow_center = Pos2::new(
            expanded.left() + (50.0 - dx * 42.0) / 100.0 * expanded.width(),
            expanded.top() + (38.0 - dy * 34.0) / 100.0 * expanded.height(),
        );
        let nx = (point.x - glow_center.x) / (0.54 * expanded.width());
        let ny = (point.y - glow_center.y) / (0.60 * expanded.height());
        let t = (nx * nx + ny * ny).sqrt();
        let glow = if t <= 0.46 {
            color_lerp(
                Color32::from_white_alpha(153),
                material.layers.chip_tint,
                t / 0.46,
            )
        } else if t <= 0.74 {
            color_lerp(
                material.layers.chip_tint,
                Color32::TRANSPARENT,
                (t - 0.46) / 0.28,
            )
        } else {
            Color32::TRANSPARENT
        };
        color = add_color(color, glow);
    }

    color
}

fn paint_rounded_outline(
    painter: &egui::Painter,
    projection: &Projection,
    rect: Rect,
    radius: f32,
    steps: usize,
    stroke: Stroke,
) {
    let points = rounded_perimeter(rect, radius, steps)
        .into_iter()
        .map(|point| projection.project(point))
        .collect::<Vec<_>>();
    painter.add(Shape::closed_line(points, stroke));
}

/// 芯片 glyph（viewBox 24×24）：三个定位角 + 右下角点阵。
fn paint_chip_glyph(painter: &egui::Painter, projection: &Projection, chip: Rect) {
    let side = 0.46 * chip.width().min(chip.height());
    let unit = side / 24.0;
    let origin = Pos2::new(chip.center().x - side * 0.5, chip.center().y - side * 0.5);
    let ink = Color32::from_rgb(0x5b, 0x61, 0x68);

    let strokes = [
        (2.2, 2.2, 7.4, 7.4, 1.6),
        (14.4, 2.2, 7.4, 7.4, 1.6),
        (2.2, 14.4, 7.4, 7.4, 1.6),
    ];
    for (x, y, width, height, radius) in strokes {
        let rect = Rect::from_min_size(
            Pos2::new(origin.x + x * unit, origin.y + y * unit),
            Vec2::new(width * unit, height * unit),
        );
        paint_rounded_outline(
            painter,
            projection,
            rect,
            radius * unit,
            4,
            Stroke::new(1.9 * unit, ink),
        );
    }

    let dots = [
        (14.4, 14.4, 2.6, 2.6, 0.7),
        (19.2, 14.4, 2.6, 2.6, 0.7),
        (16.8, 17.2, 2.6, 2.6, 0.7),
        (14.4, 19.4, 2.6, 2.6, 0.7),
        (19.2, 19.4, 2.6, 2.6, 0.7),
    ];
    for (x, y, width, height, radius) in dots {
        let rect = Rect::from_min_size(
            Pos2::new(origin.x + x * unit, origin.y + y * unit),
            Vec2::new(width * unit, height * unit),
        );
        let points = rounded_perimeter(rect, radius * unit, 4)
            .into_iter()
            .map(|point| projection.project(point))
            .collect::<Vec<_>>();
        painter.add(Shape::convex_polygon(points, ink, Stroke::NONE));
    }
}

fn chip_rect(card: Rect, scale: f32) -> Rect {
    Rect::from_min_size(
        Pos2::new(card.left() + 289.0 * scale, card.top() + 88.0 * scale),
        Vec2::new(56.0 * scale, 42.0 * scale),
    )
}

fn point_in_poly(poly: &[Pos2], point: Pos2) -> bool {
    let mut sign = 0.0f32;
    for index in 0..poly.len() {
        let a = poly[index];
        let b = poly[(index + 1) % poly.len()];
        let cross = (b.x - a.x) * (point.y - a.y) - (b.y - a.y) * (point.x - a.x);
        if cross.abs() < 1e-5 {
            continue;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return false;
        }
    }
    true
}

/// 芯片点击：按下 / 松手都在芯片内、且位移小于死区才算点击（拖卡片不会误触）。
fn chip_clicked(ui: &Ui, quad: &[Pos2], press_id: egui::Id) -> bool {
    let (pressed, released, position) = ui.input(|input| {
        (
            input.pointer.primary_pressed(),
            input.pointer.primary_released(),
            input.pointer.interact_pos(),
        )
    });

    if pressed {
        if let Some(position) = position {
            if point_in_poly(quad, position) {
                ui.ctx().data_mut(|data| {
                    data.insert_temp(press_id, Some((position.x, position.y)));
                });
            }
        }
    }

    if released {
        let start = ui
            .ctx()
            .data(|data| data.get_temp::<Option<(f32, f32)>>(press_id))
            .flatten();
        ui.ctx().data_mut(|data| {
            data.insert_temp(press_id, Option::<(f32, f32)>::None);
        });
        if let (Some((x, y)), Some(position)) = (start, position) {
            let moved = ((position.x - x).powi(2) + (position.y - y).powi(2)).sqrt();
            return moved < TILT_DEAD_ZONE && point_in_poly(quad, position);
        }
    }
    false
}

/// 画芯片，返回本帧是否点了芯片。actionable 决定 hover 手势与可点性。
pub(super) fn paint_chip(
    painter: &egui::Painter,
    ui: &Ui,
    projection: &Projection,
    card: Rect,
    material: &CardMaterial,
    scale: f32,
    mini: bool,
    dx: f32,
    dy: f32,
    actionable: bool,
) -> bool {
    let chip = chip_rect(card, scale);
    let radius = 8.0 * scale;

    // 芯片压在卡面上的一层薄投影（box-shadow 0 2px 4px rgb(0 20 45 / 0.12)）。
    painter.add(
        egui::epaint::Shadow {
            offset: [0, (2.0 * scale).round().clamp(0.0, 127.0) as i8],
            blur: (4.0 * scale).round().clamp(1.0, 255.0) as u8,
            spread: 0,
            color: rgba(0x00142d, 0.22),
        }
        .as_shape(
            chip,
            CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8),
        ),
    );

    // 芯片上叠了光场（soft-light），网格太粗会把光晕切成格子。
    // 每个顶点都要跑一遍 81 项切比雪夫光场 + soft-light；倾斜中降到 6×12（运动中看不出）。
    let (plate_rings, plate_steps) = if dx.abs() > 0.002 || dy.abs() > 0.002 {
        (6, 12)
    } else {
        (10, 24)
    };
    let plate = proj_rounded_color(
        projection,
        chip,
        radius,
        plate_rings,
        plate_steps,
        |point| chip_plate_color(point, chip, material, scale, mini, dx, dy),
    );
    painter.add(Shape::mesh(plate));

    let quad = [
        projection.project(chip.left_top()),
        projection.project(chip.right_top()),
        projection.project(chip.right_bottom()),
        projection.project(chip.left_bottom()),
    ];
    let mut min = Pos2::new(f32::INFINITY, f32::INFINITY);
    let mut max = Pos2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
    for point in quad {
        min.x = min.x.min(point.x);
        min.y = min.y.min(point.y);
        max.x = max.x.max(point.x);
        max.y = max.y.max(point.y);
    }
    let clipped = painter.with_clip_rect(intersect_rect(
        painter.clip_rect(),
        Rect::from_min_max(min, max).expand(1.0),
    ));

    let border = if mini { rgb(0xb9bec6) } else { rgb(0x9aa1a9) };
    paint_rounded_outline(
        &clipped,
        projection,
        chip,
        radius,
        4,
        Stroke::new(1.0 * scale, border),
    );
    if !mini {
        let groove = thin_rect(chip, chip.width() * 0.11, chip.height() * 0.11);
        paint_rounded_outline(
            &clipped,
            projection,
            groove,
            6.0 * scale,
            4,
            Stroke::new(1.0 * scale, Color32::from_white_alpha(115)),
        );
    }

    paint_chip_glyph(&clipped, projection, chip);

    if actionable {
        if let Some(position) = ui.input(|input| input.pointer.hover_pos()) {
            if point_in_poly(&quad, position) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        }
        return chip_clicked(ui, &quad, ui.scope_id().with("wallet_chip_press"));
    }
    false
}
