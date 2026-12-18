//! 手势换算：等比适配、滚轮缩放系数、指针锚定缩放、平移夹取与音量步进。

use super::state::{MAX_ZOOM, MIN_ZOOM};
use eframe::egui::{self, Rect, Vec2};

/// One wheel notch of image zoom.
pub(super) fn scroll_zoom_factor(scroll: f32) -> f32 {
    if scroll > 0.0 {
        1.15
    } else {
        1.0 / 1.15
    }
}

/// Clamp a pan offset so the zoomed image always covers the stage (no empty edge).
pub(super) fn clamp_pan_offset(stage: Rect, base: Rect, zoom: f32, offset: Vec2) -> Vec2 {
    let scale = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    let max = Vec2::new(
        ((base.width() * scale - stage.width()) * 0.5).max(0.0),
        ((base.height() * scale - stage.height()) * 0.5).max(0.0),
    );
    Vec2::new(offset.x.clamp(-max.x, max.x), offset.y.clamp(-max.y, max.y))
}

/// Image rectangle for the current zoom/pan; `fit_inside` supplies the base fit.
pub(super) fn zoomed_rect(stage: Rect, size: (i32, i32), zoom: f32, offset: Vec2) -> Rect {
    let base = fit_inside(stage, size);
    let scale = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    let center = base.center() + clamp_pan_offset(stage, base, scale, offset);
    Rect::from_center_size(center, base.size() * scale)
}

/// Zoom around a stage pointer so the image point under the cursor stays put, then
/// clamp the resulting pan back inside the stage.
pub(super) fn zoom_around(
    stage: Rect,
    size: (i32, i32),
    zoom: f32,
    offset: Vec2,
    factor: f32,
    pointer: egui::Pos2,
) -> (f32, Vec2) {
    let base = fit_inside(stage, size);
    let old = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    let new = (old * factor).clamp(MIN_ZOOM, MAX_ZOOM);
    let old_size = Vec2::new(
        (base.width() * old).max(1.0),
        (base.height() * old).max(1.0),
    );
    let old_center = base.center() + offset;
    let norm = Vec2::new(
        (pointer.x - old_center.x) / old_size.x,
        (pointer.y - old_center.y) / old_size.y,
    );
    let new_size = base.size() * new;
    let new_center = egui::pos2(
        pointer.x - norm.x * new_size.x,
        pointer.y - norm.y * new_size.y,
    );
    (
        new,
        clamp_pan_offset(stage, base, new, new_center - base.center()),
    )
}

pub(super) fn fit_inside(area: Rect, size: (i32, i32)) -> Rect {
    let ratio = if size.0 > 0 && size.1 > 0 {
        size.0 as f32 / size.1 as f32
    } else {
        16.0 / 9.0
    };
    let mut out = area;
    if area.width() / area.height() > ratio {
        out.set_width(area.height() * ratio);
    } else {
        out.set_height(area.width() / ratio);
    }
    Rect::from_center_size(area.center(), out.size())
}

pub(super) fn volume_step(volume: f32, delta: f32) -> f32 {
    (volume + delta).clamp(0.0, 1.0)
}
