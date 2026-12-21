//! 手势换算：等比适配、缩放锚点、边界阻尼、收尾动画曲线与音量步进。

use super::state::{MAX_ZOOM, MIN_ZOOM};
use crate::ui::components::page_swipe::ease_out_quint;
use eframe::egui::{self, Pos2, Rect, Vec2};

/// 滚轮缩放：按滚动量连续换算，一次平滑滚动的多帧增量相乘后总和恰好等于
/// `exp(总滚动量 * 系数)`，不会再像固定 1.15 那样把一次滚轮放大很多档。
pub(super) fn scroll_zoom_factor(scroll: f32) -> f32 {
    (scroll * 0.0022).exp().clamp(0.65, 1.45)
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

/// 越界拖动阻尼：靠近边界时仍然跟手，但位移逐渐收敛到一个固定上限，松手后再回弹。
///
/// `offset` 是手指已越过边界的原始位移，`limit` 是阻尼饱和后的最大视觉位移。
pub(super) fn rubber_band(offset: f32, limit: f32) -> f32 {
    if !offset.is_finite() || limit <= 0.0 {
        return 0.0;
    }
    let x = offset.abs() / limit;
    offset.signum() * limit * (1.0 - 1.0 / (x + 1.0))
}

/// 下滑关闭时背景的剩余不透明度：位移越大越接近透明。
pub(super) fn dismiss_backdrop_alpha(offset_y: f32, height: f32) -> f32 {
    (1.0 - offset_y.abs() / height.max(1.0) * 1.35).clamp(0.12, 1.0)
}

/// 下滑关闭的轻微缩小：画面跟着手指离开，而不是生硬整块平移。
pub(super) fn dismiss_scale(offset_y: f32, height: f32) -> f32 {
    (1.0 - offset_y.abs() / height.max(1.0) * 0.16).clamp(0.84, 1.0)
}

/// 一段标量缓动（位移、透明度、相册出现进度共用）。
#[derive(Clone, Copy, Debug)]
pub(super) struct Motion {
    from: f32,
    to: f32,
    start_time: f64,
    duration: f32,
    done: bool,
}

impl Motion {
    pub(super) fn new(from: f32, to: f32, now: f64, duration: f32) -> Self {
        Self {
            from,
            to,
            start_time: now,
            duration: duration.max(0.001),
            done: false,
        }
    }

    pub(super) fn done(&self) -> bool {
        self.done
    }

    pub(super) fn sample(&mut self, now: f64) -> f32 {
        if self.done {
            return self.to;
        }
        let p = ((now - self.start_time) as f32 / self.duration).clamp(0.0, 1.0);
        let value = self.from + (self.to - self.from) * ease_out_quint(p);
        if p >= 1.0 {
            self.done = true;
            self.to
        } else {
            value
        }
    }
}

/// 双击缩放动画：倍率与平移一起插值，保证放大时锚点不发生跳变。
#[derive(Clone, Copy, Debug)]
pub(super) struct ZoomMotion {
    from_zoom: f32,
    to_zoom: f32,
    from_offset: Vec2,
    to_offset: Vec2,
    start_time: f64,
    duration: f32,
}

impl ZoomMotion {
    pub(super) fn new(
        from_zoom: f32,
        to_zoom: f32,
        from_offset: Vec2,
        to_offset: Vec2,
        now: f64,
        duration: f32,
    ) -> Self {
        Self {
            from_zoom,
            to_zoom,
            from_offset,
            to_offset,
            start_time: now,
            duration: duration.max(0.001),
        }
    }

    pub(super) fn sample(&mut self, now: f64) -> (f32, Vec2, bool) {
        let p = ((now - self.start_time) as f32 / self.duration).clamp(0.0, 1.0);
        let eased = ease_out_quint(p);
        (
            self.from_zoom + (self.to_zoom - self.from_zoom) * eased,
            self.from_offset + (self.to_offset - self.from_offset) * eased,
            p >= 1.0,
        )
    }
}

/// 相册缩略图带的选中项变形：从 `from_message_id` 滑到 `to_message_id`。
///
/// `start_progress` 让「主图拖到一半后松手提交」能直接从当前变形进度继续，
/// 不会在换页第一帧跳回 0。
#[derive(Clone, Copy, Debug)]
pub(super) struct AlbumMotion {
    pub(super) from_message_id: i64,
    pub(super) to_message_id: i64,
    start_progress: f32,
    start_time: f64,
    duration: f32,
}

impl AlbumMotion {
    pub(super) fn new(
        from_message_id: i64,
        to_message_id: i64,
        start_progress: f32,
        now: f64,
        duration: f32,
    ) -> Self {
        Self {
            from_message_id,
            to_message_id,
            start_progress: start_progress.clamp(0.0, 0.98),
            start_time: now,
            duration: duration.max(0.001),
        }
    }

    pub(super) fn sample(&self, now: f64) -> (f32, bool) {
        let p = ((now - self.start_time) as f32 / self.duration).clamp(0.0, 1.0);
        let remaining = 1.0 - self.start_progress;
        let value = self.start_progress + remaining * ease_out_quint(p);
        (value, p >= 1.0)
    }
}

/// 缩略图带单项布局（屏幕坐标）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct AlbumLayoutItem {
    pub(super) image: Rect,
}

/// 计算以 `selected` 为中心时的缩略图带布局。
///
/// 基准尺寸来自官方 Android `GroupedPhotosListView`：42×56、间距 1；当前项按原图比例
/// 展开，最大宽 84，并在左右各留 8pt 内边距。
pub(super) fn album_layout(
    band: Rect,
    aspects: &[f32],
    selected: usize,
) -> Vec<AlbumLayoutItem> {
    const MIN_W: f32 = 42.0;
    const MAX_W: f32 = 84.0;
    const HEIGHT: f32 = 56.0;
    const GAP: f32 = 1.0;
    const PAD_X: f32 = 8.0;
    const TOP: f32 = 10.0;
    if aspects.is_empty() {
        return Vec::new();
    }
    let selected = selected.min(aspects.len() - 1);
    let ratio = if aspects[selected].is_finite() && aspects[selected] > 0.0 {
        aspects[selected]
    } else {
        MIN_W / HEIGHT
    };
    let selected_image_w = (ratio * HEIGHT).clamp(MIN_W, MAX_W);
    let selected_slot_w = selected_image_w + PAD_X * 2.0;
    let mut slots = vec![(0.0_f32, MIN_W); aspects.len()];
    let center_x = band.center().x;
    let selected_left = center_x - selected_slot_w * 0.5;
    slots[selected] = (selected_left, selected_image_w);
    let mut cursor = selected_left - GAP;
    for index in (0..selected).rev() {
        cursor -= MIN_W;
        slots[index] = (cursor, MIN_W);
        cursor -= GAP;
    }
    cursor = selected_left + selected_slot_w + GAP;
    for index in selected + 1..aspects.len() {
        slots[index] = (cursor, MIN_W);
        cursor += MIN_W + GAP;
    }
    slots
        .into_iter()
        .enumerate()
        .map(|(index, (slot_x, width))| {
            let x = if index == selected {
                slot_x + PAD_X
            } else {
                slot_x
            };
            AlbumLayoutItem {
                image: Rect::from_min_size(
                    Pos2::new(x, band.top() + TOP),
                    Vec2::new(width, HEIGHT),
                ),
            }
        })
        .collect()
}

/// 把两个选中态布局按 `progress` 连续插值：主图拖动时当前项缩小、下一项放大并滑向中心。
pub(super) fn interpolate_album_layout(
    from: &[AlbumLayoutItem],
    to: &[AlbumLayoutItem],
    progress: f32,
) -> Vec<AlbumLayoutItem> {
    let progress = progress.clamp(0.0, 1.0);
    from.iter()
        .zip(to)
        .map(|(a, b)| {
            let x = a.image.left() + (b.image.left() - a.image.left()) * progress;
            let y = a.image.top() + (b.image.top() - a.image.top()) * progress;
            let width = a.image.width() + (b.image.width() - a.image.width()) * progress;
            AlbumLayoutItem {
                image: Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, a.image.height())),
            }
        })
        .collect()
}

pub(super) fn volume_step(volume: f32, delta: f32) -> f32 {
    (volume + delta).clamp(0.0, 1.0)
}
