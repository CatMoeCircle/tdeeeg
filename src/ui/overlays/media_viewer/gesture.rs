//! 手势换算：等比适配、缩放锚点、边界阻尼、收尾动画曲线与音量步进。

use super::state::{MAX_ZOOM, MIN_ZOOM};
use crate::ui::components::page_swipe::ease_out_quint;
use crate::ui::components::touch::{LONG_PRESS_MOVE_TOL, LONG_PRESS_SECS};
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
/// 基准缩略图尺寸 42×56、间距 1；当前项按原图比例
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

/// 触控长按加速的倍速：播放器后端的上限是 2.0x。
pub(super) const HOLD_RATE: f64 = 2.0;

/// 一帧长按加速手势的触摸采样。只接受真实触摸；鼠标 / 触控板不进状态机。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct HoldSample {
    pub now: f64,
    /// 触摸仍按在屏幕上，且主指针仍处于按下状态。
    pub down: bool,
    /// 当前为多指手势（第二根手指落下会取消本次长按）。
    pub multi: bool,
    pub start_time: Option<f64>,
    pub origin: Option<Pos2>,
    pub position: Option<Pos2>,
    /// 按下起点落在视频画面内，且没有被上层可点击控件接管。
    pub on_stage: bool,
    /// 当前倍速：长按触发时记住，松手 / 取消时恢复。
    pub rate: f64,
    /// 本次按下是否允许进入长按加速（右方向键长按正在计时 / 加速时拒绝）。
    pub allow_start: bool,
    /// egui 的双击间隔；用于屏蔽长按松手后眨眼内的第二次点击被误判成双击。
    pub double_click_delay: f64,
}

/// 长按加速对 App 的动作请求。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum HoldAction {
    None,
    /// 达到长按时长：临时切到 [`HOLD_RATE`]。
    Start,
    /// 松手或手势取消：恢复到按下前的倍速。
    Stop {
        restore_rate: f64,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum HoldPhase {
    #[default]
    Idle,
    Pending {
        start_time: f64,
        restore_rate: f64,
        allow_start: bool,
    },
    Active {
        restore_rate: f64,
    },
    /// 本次按压已经不再作为点击处理，等全部手指抬起后再归零。
    Swallow,
}

/// 触控视频长按加速：0.5 秒长按进入临时倍速，松手恢复；短按不拦截原有轻点。
///
/// 与全局触摸长按共用时长与触发前位移阈值：位移只在进入加速前过滤误触，
/// 已加速后移动手指不打断 2x（抬手 / 第二根手指才恢复）。只跟踪按下序号（egui 的 `press_start_time`），
/// 不依赖 `Response::long_touched`，因此可以比 egui 的 0.8 秒长按更早触发，
/// 同时自行屏蔽这次按压在 0.8 秒点击窗口内被 egui 判成点击的情况。
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct HoldTracker {
    phase: HoldPhase,
    episode: Option<f64>,
    was_down: bool,
    suppress_click: bool,
    suppress_double_until: Option<f64>,
}

impl HoldTracker {
    pub(super) fn update(&mut self, sample: &HoldSample) -> HoldAction {
        let mut action = HoldAction::None;
        if !sample.down {
            if let HoldPhase::Active { restore_rate } = self.phase {
                action = HoldAction::Stop { restore_rate };
                self.suppress_click = true;
            }
            // 抬手指的这一帧仍属于被吞掉的那次按压；下一帧才清掉点击抑制。
            if self.was_down && self.suppress_click {
                self.suppress_double_until = Some(sample.now + sample.double_click_delay);
            }
            if !self.was_down {
                self.suppress_click = false;
            }
            self.phase = HoldPhase::Idle;
            self.episode = None;
            self.was_down = false;
            return action;
        }
        if !self.was_down {
            // 新的一段触摸：上一段遗留的点击抑制不影响这次按压。
            self.suppress_click = false;
        }
        self.was_down = true;

        // egui 用按下时刻标识一次按压；变化即视为新按下。
        if let Some(start) = sample.start_time {
            if self.episode != Some(start) {
                if let HoldPhase::Active { restore_rate } = self.phase {
                    // 没有收到抬起就开始了新按压（异常路径）：先恢复旧倍速。
                    action = HoldAction::Stop { restore_rate };
                    self.suppress_click = true;
                }
                self.episode = Some(start);
                self.phase = HoldPhase::Idle;
            }
        }

        let moved = match (sample.origin, sample.position) {
            (Some(origin), Some(position)) => origin.distance(position) > LONG_PRESS_MOVE_TOL,
            _ => false,
        };
        let cancelled = sample.multi || moved;
        match self.phase {
            HoldPhase::Idle => {
                if action == HoldAction::None
                    && self.episode.is_some()
                    && self.episode == sample.start_time
                    && sample.on_stage
                    && !cancelled
                {
                    self.phase = HoldPhase::Pending {
                        start_time: sample.start_time.unwrap_or(sample.now),
                        restore_rate: sample.rate,
                        allow_start: sample.allow_start,
                    };
                }
            }
            HoldPhase::Pending {
                start_time,
                restore_rate,
                allow_start,
            } => {
                if cancelled {
                    self.phase = if sample.multi {
                        self.suppress_click = true;
                        HoldPhase::Swallow
                    } else {
                        HoldPhase::Idle
                    };
                } else if sample.now - start_time >= LONG_PRESS_SECS {
                    if allow_start {
                        self.phase = HoldPhase::Active { restore_rate };
                        action = HoldAction::Start;
                    } else {
                        // 被另一个加速源挡住：这次按压仍然算长按手势，只是不加速、也不当成点击。
                        self.phase = HoldPhase::Swallow;
                        self.suppress_click = true;
                    }
                }
            }
            HoldPhase::Active { restore_rate } => {
                // 已进入加速：移动超过长按容忍距离仍继续 2x，只有第二根手指落下才取消；
                // 抬手在上面的 `!sample.down` 分支恢复。
                if sample.multi {
                    self.phase = HoldPhase::Swallow;
                    self.suppress_click = true;
                    action = HoldAction::Stop { restore_rate };
                }
            }
            HoldPhase::Swallow => {}
        }
        action
    }

    pub(super) fn is_active(&self) -> bool {
        matches!(self.phase, HoldPhase::Active { .. })
    }

    /// 正在计时或已加速：别的长按输入源不能再叠加一次倍速，避免彼此恢复竞争。
    pub(super) fn is_busy(&self) -> bool {
        !matches!(self.phase, HoldPhase::Idle)
    }

    /// 还在等待达到长按时长时，距离触发的剩余秒数（调用方据此安排重绘）。
    pub(super) fn pending_remaining(&self, now: f64) -> Option<f64> {
        match self.phase {
            HoldPhase::Pending { start_time, .. } => {
                Some((start_time + LONG_PRESS_SECS - now).max(0.0))
            }
            _ => None,
        }
    }

    /// 这一帧是否需要吞掉 egui 的点击 / 双击（长按松手落在点击窗口内）。
    pub(super) fn suppresses_click(&self) -> bool {
        self.suppress_click
    }

    pub(super) fn suppresses_double_click(&mut self, now: f64) -> bool {
        match self.suppress_double_until {
            Some(until) if now <= until => true,
            Some(_) => {
                self.suppress_double_until = None;
                false
            }
            None => false,
        }
    }
}

/// 键鼠模式长按右方向键的一帧采样。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct KeyHoldSample {
    pub now: f64,
    /// 本帧首次按下右方向键（`repeat == false`，未带 Ctrl / Command）。
    pub pressed: bool,
    /// 本帧收到右方向键抬起事件。
    pub released: bool,
    /// 右方向键当前仍按住（`InputState::key_down`）。
    pub down: bool,
    /// 本次首次按下是否允许进入长按（触控长按正在计时 / 加速时拒绝）。
    pub allow_start: bool,
    pub rate: f64,
}

/// 键鼠长按加速对 App 的动作请求。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum KeyHoldAction {
    None,
    /// 短按右方向键（未达长按时长）：照旧切下一条。
    Next,
    /// 达到长按时长：临时切到 [`HOLD_RATE`]。
    Start,
    /// 松手 / 失焦：恢复到按下前的倍速。
    Stop {
        restore_rate: f64,
    },
}

#[derive(Clone, Copy, Debug, Default)]
enum KeyHoldPhase {
    #[default]
    Idle,
    Pending {
        start_time: f64,
        restore_rate: f64,
    },
    Active {
        restore_rate: f64,
    },
}

/// 键鼠模式的长按右方向键加速：与触控长按共用 0.5 秒阈值和 2x 倍速。
/// 短按在抬手时才发 `Next`，自动重复不触发切条；长按达阈值进入临时倍速，
/// 松手（或窗口失焦导致按键不再按下）恢复按下前倍速，不额外切下一条。
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct KeyHoldTracker {
    phase: KeyHoldPhase,
}

impl KeyHoldTracker {
    pub(super) fn update(&mut self, sample: &KeyHoldSample) -> KeyHoldAction {
        let mut action = KeyHoldAction::None;
        if sample.pressed {
            if let KeyHoldPhase::Active { restore_rate } = self.phase {
                action = KeyHoldAction::Stop { restore_rate };
            }
            self.phase = if sample.allow_start {
                KeyHoldPhase::Pending {
                    start_time: sample.now,
                    restore_rate: sample.rate,
                }
            } else {
                KeyHoldPhase::Idle
            };
        }
        // 抬起事件区分短按；down 变 false 且没有抬起事件（失焦 / 丢事件）只取消，不算轻点。
        let stopped = sample.released || (!sample.down && !sample.pressed);
        if stopped {
            match self.phase {
                KeyHoldPhase::Active { restore_rate } => {
                    self.phase = KeyHoldPhase::Idle;
                    if matches!(action, KeyHoldAction::None) {
                        action = KeyHoldAction::Stop { restore_rate };
                    }
                }
                KeyHoldPhase::Pending { .. } => {
                    if sample.released && matches!(action, KeyHoldAction::None) {
                        action = KeyHoldAction::Next;
                    }
                    self.phase = KeyHoldPhase::Idle;
                }
                KeyHoldPhase::Idle => {
                    self.phase = KeyHoldPhase::Idle;
                }
            }
            return action;
        }
        if let KeyHoldPhase::Pending {
            start_time,
            restore_rate,
        } = self.phase
        {
            if sample.down && sample.now - start_time >= LONG_PRESS_SECS {
                self.phase = KeyHoldPhase::Active { restore_rate };
                if matches!(action, KeyHoldAction::None) {
                    action = KeyHoldAction::Start;
                }
            }
        }
        action
    }

    pub(super) fn is_active(&self) -> bool {
        matches!(self.phase, KeyHoldPhase::Active { .. })
    }

    pub(super) fn is_busy(&self) -> bool {
        !matches!(self.phase, KeyHoldPhase::Idle)
    }

    pub(super) fn pending_remaining(&self, now: f64) -> Option<f64> {
        match self.phase {
            KeyHoldPhase::Pending { start_time, .. } => {
                Some((start_time + LONG_PRESS_SECS - now).max(0.0))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(now: f64) -> HoldSample {
        HoldSample {
            now,
            down: true,
            multi: false,
            start_time: Some(10.0),
            origin: Some(Pos2::new(100.0, 100.0)),
            position: Some(Pos2::new(100.0, 100.0)),
            on_stage: true,
            rate: 1.25,
            allow_start: true,
            double_click_delay: 0.3,
        }
    }

    fn release(mut sample: HoldSample, now: f64) -> HoldSample {
        sample.now = now;
        sample.down = false;
        sample.start_time = None;
        sample.position = None;
        sample
    }

    #[test]
    fn hold_starts_at_threshold_and_restores_previous_rate() {
        let mut tracker = HoldTracker::default();
        let mut sample = touch(10.0);
        assert_eq!(tracker.update(&sample), HoldAction::None);
        assert!(tracker.pending_remaining(10.0).is_some());

        sample.now = 10.4;
        assert_eq!(tracker.update(&sample), HoldAction::None);
        assert!(!tracker.is_active());

        sample.now = 10.5;
        assert_eq!(tracker.update(&sample), HoldAction::Start);
        assert!(tracker.is_active());
        assert_eq!(tracker.pending_remaining(10.5), None);

        sample.now = 11.0;
        assert_eq!(tracker.update(&sample), HoldAction::None);
        assert!(tracker.is_active());

        let up = release(sample, 11.2);
        assert_eq!(tracker.update(&up), HoldAction::Stop { restore_rate: 1.25 });
        assert!(!tracker.is_active());
        assert!(tracker.suppresses_click());
        assert!(tracker.suppresses_double_click(11.3));

        let idle = release(sample, 11.4);
        assert_eq!(tracker.update(&idle), HoldAction::None);
        assert!(!tracker.suppresses_click());
        assert!(tracker.suppresses_double_click(11.5));
        assert!(!tracker.suppresses_double_click(11.6));
    }

    #[test]
    fn short_tap_stays_a_click() {
        let mut tracker = HoldTracker::default();
        let sample = touch(10.0);
        assert_eq!(tracker.update(&sample), HoldAction::None);
        let up = release(sample, 10.2);
        assert_eq!(tracker.update(&up), HoldAction::None);
        assert!(!tracker.is_active());
        assert!(!tracker.suppresses_click());
        assert!(!tracker.suppresses_double_click(10.2));
    }

    #[test]
    fn movement_cancels_pending_and_never_restarts_this_press() {
        let mut tracker = HoldTracker::default();
        let mut sample = touch(10.0);
        assert_eq!(tracker.update(&sample), HoldAction::None);
        sample.now = 10.2;
        sample.position = Some(Pos2::new(112.0, 100.0));
        assert_eq!(tracker.update(&sample), HoldAction::None);
        assert!(!tracker.is_active());
        sample.now = 10.8;
        sample.position = sample.origin;
        assert_eq!(tracker.update(&sample), HoldAction::None);
        assert!(!tracker.is_active());
        let up = release(sample, 10.9);
        assert_eq!(tracker.update(&up), HoldAction::None);
        assert!(!tracker.suppresses_click());
    }

    #[test]
    fn movement_after_activation_keeps_speed_until_release() {
        let mut tracker = HoldTracker::default();
        let mut sample = touch(10.0);
        tracker.update(&sample);
        sample.now = 10.5;
        assert_eq!(tracker.update(&sample), HoldAction::Start);
        assert!(tracker.is_active());

        sample.now = 10.6;
        sample.position = Some(Pos2::new(190.0, 140.0));
        assert_eq!(tracker.update(&sample), HoldAction::None);
        assert!(tracker.is_active());

        sample.now = 10.8;
        sample.position = Some(Pos2::new(260.0, 200.0));
        assert_eq!(tracker.update(&sample), HoldAction::None);
        assert!(tracker.is_active());

        let up = release(sample, 11.0);
        assert_eq!(tracker.update(&up), HoldAction::Stop { restore_rate: 1.25 });
        assert!(!tracker.is_active());
    }

    #[test]
    fn second_touch_cancels_active_hold_once() {
        let mut tracker = HoldTracker::default();
        let mut sample = touch(10.0);
        tracker.update(&sample);
        sample.now = 10.5;
        assert_eq!(tracker.update(&sample), HoldAction::Start);
        sample.now = 10.6;
        sample.multi = true;
        assert_eq!(
            tracker.update(&sample),
            HoldAction::Stop { restore_rate: 1.25 }
        );
        assert!(!tracker.is_active());
        assert!(tracker.suppresses_click());
        sample.now = 10.7;
        sample.multi = false;
        assert_eq!(tracker.update(&sample), HoldAction::None);
        let up = release(sample, 10.8);
        assert_eq!(tracker.update(&up), HoldAction::None);
        assert!(tracker.suppresses_click());
        let idle = release(sample, 10.9);
        tracker.update(&idle);
        assert!(!tracker.suppresses_click());
    }

    #[test]
    fn second_touch_while_pending_swallows_click() {
        let mut tracker = HoldTracker::default();
        let mut sample = touch(10.0);
        tracker.update(&sample);
        sample.now = 10.2;
        sample.multi = true;
        assert_eq!(tracker.update(&sample), HoldAction::None);
        sample.now = 10.3;
        sample.multi = false;
        assert_eq!(tracker.update(&sample), HoldAction::None);
        let up = release(sample, 10.4);
        assert_eq!(tracker.update(&up), HoldAction::None);
        assert!(tracker.suppresses_click());
        assert!(!tracker.is_active());
    }

    #[test]
    fn touch_outside_stage_does_not_hold() {
        let mut tracker = HoldTracker::default();
        let mut sample = touch(10.0);
        sample.on_stage = false;
        tracker.update(&sample);
        sample.now = 11.0;
        assert_eq!(tracker.update(&sample), HoldAction::None);
        assert!(!tracker.is_active());
        let up = release(sample, 11.1);
        assert_eq!(tracker.update(&up), HoldAction::None);
        assert!(!tracker.suppresses_click());
    }

    #[test]
    fn no_touch_never_holds() {
        let mut tracker = HoldTracker::default();
        let mut sample = touch(10.0);
        sample.down = false;
        for step in 0..20 {
            sample.now = 10.0 + step as f64 * 0.1;
            assert_eq!(tracker.update(&sample), HoldAction::None);
        }
        assert!(!tracker.is_active());
        assert!(!tracker.suppresses_click());
    }

    #[test]
    fn later_press_can_hold_again() {
        let mut tracker = HoldTracker::default();
        let sample = touch(10.0);
        tracker.update(&sample);
        let up = release(sample, 10.2);
        tracker.update(&up);
        let idle = release(sample, 10.3);
        tracker.update(&idle);
        let mut next = touch(20.0);
        next.start_time = Some(20.0);
        assert_eq!(tracker.update(&next), HoldAction::None);
        next.now = 20.5;
        assert_eq!(tracker.update(&next), HoldAction::Start);
        assert!(tracker.is_active());
    }

    #[test]
    fn touch_blocked_by_key_hold_is_consumed_without_speed() {
        let mut tracker = HoldTracker::default();
        let mut sample = touch(10.0);
        sample.allow_start = false;
        assert_eq!(tracker.update(&sample), HoldAction::None);
        sample.now = 10.5;
        assert_eq!(tracker.update(&sample), HoldAction::None);
        assert!(!tracker.is_active());
        assert!(tracker.suppresses_click());
        let up = release(sample, 10.6);
        assert_eq!(tracker.update(&up), HoldAction::None);
        assert!(tracker.suppresses_click());
    }

    fn key(now: f64) -> KeyHoldSample {
        KeyHoldSample {
            now,
            pressed: false,
            released: false,
            down: true,
            allow_start: true,
            rate: 1.25,
        }
    }

    #[test]
    fn right_arrow_hold_starts_and_restores_without_next() {
        let mut tracker = KeyHoldTracker::default();
        let mut sample = key(10.0);
        sample.pressed = true;
        assert_eq!(tracker.update(&sample), KeyHoldAction::None);
        assert!(tracker.is_busy());
        assert!(!tracker.is_active());

        sample.pressed = false;
        sample.now = 10.4;
        assert_eq!(tracker.update(&sample), KeyHoldAction::None);
        assert!(tracker.pending_remaining(10.4).is_some());

        sample.now = 10.5;
        assert_eq!(tracker.update(&sample), KeyHoldAction::Start);
        assert!(tracker.is_active());

        sample.now = 10.8;
        assert_eq!(tracker.update(&sample), KeyHoldAction::None);
        assert!(tracker.is_active());

        sample.now = 10.9;
        sample.down = false;
        sample.released = true;
        assert_eq!(
            tracker.update(&sample),
            KeyHoldAction::Stop { restore_rate: 1.25 }
        );
        assert!(!tracker.is_active());
        assert!(!tracker.is_busy());
    }

    #[test]
    fn right_arrow_tap_triggers_next_on_release() {
        let mut tracker = KeyHoldTracker::default();
        let mut sample = key(10.0);
        sample.pressed = true;
        assert_eq!(tracker.update(&sample), KeyHoldAction::None);
        sample.now = 10.05;
        sample.pressed = false;
        sample.down = false;
        sample.released = true;
        assert_eq!(tracker.update(&sample), KeyHoldAction::Next);
        assert!(!tracker.is_busy());
    }

    #[test]
    fn lost_focus_cancels_without_triggering_next_or_speed() {
        let mut tracker = KeyHoldTracker::default();
        let mut sample = key(10.0);
        sample.pressed = true;
        tracker.update(&sample);
        sample.now = 10.2;
        sample.pressed = false;
        sample.down = false;
        assert_eq!(tracker.update(&sample), KeyHoldAction::None);
        assert!(!tracker.is_busy());

        sample = key(20.0);
        sample.pressed = true;
        tracker.update(&sample);
        sample.now = 20.5;
        sample.pressed = false;
        assert_eq!(tracker.update(&sample), KeyHoldAction::Start);
        sample.now = 20.6;
        sample.down = false;
        assert_eq!(
            tracker.update(&sample),
            KeyHoldAction::Stop { restore_rate: 1.25 }
        );
        assert!(!tracker.is_active());
    }

    #[test]
    fn right_arrow_is_blocked_while_touch_hold_is_busy() {
        let mut tracker = KeyHoldTracker::default();
        let mut sample = key(10.0);
        sample.pressed = true;
        sample.allow_start = false;
        assert_eq!(tracker.update(&sample), KeyHoldAction::None);
        sample.pressed = false;
        sample.now = 10.6;
        assert_eq!(tracker.update(&sample), KeyHoldAction::None);
        assert!(!tracker.is_active());
        assert!(!tracker.is_busy());
        sample.now = 10.7;
        sample.down = false;
        sample.released = true;
        assert_eq!(tracker.update(&sample), KeyHoldAction::None);
    }
}
