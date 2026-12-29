//! 触屏左右滑动切换分组：手势判定、分页滑动位置与松手收尾动画。
//!
//! 算法共用 `crate::ui::components::page_swipe`：起判 19pt、页宽 1:1 跟手、松手按
//! 1/3 页宽或横向甩动速度提交、收尾 150~600ms 五次 ease-out。
//!
//! 方向锁：一次手势里手指第一下动起来的方向说了算，判成纵向之后本次手势只归列表
//! 滚动，后面横向漂移再大也不会切分组（上下滚列表时手不可能走直线）。

use super::*;
use crate::ui::components::page_swipe::{
    self, Axis, VelocityTracker, REVERSE_RATIO, VERTICAL_SLOP_PX,
};
use eframe::egui::{self, Pos2, Rect};

/// 对话列表分页的横向滑动位置：from 页滑出、to 页滑入，progress 为 0..=1。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FolderPageSlide {
    pub from: usize,
    pub to: usize,
    pub progress: f32,
}

/// 一次单指触控滑动的状态。
#[derive(Clone, Copy, Debug)]
struct FolderTouch {
    id: egui::TouchId,
    start: Pos2,
    last: Pos2,
    /// 本次手势的方向锁（判定前不能抢纵向滚动）
    axis: Axis,
    from: usize,
    target: usize,
    /// 当前分组总数（快速轻扫要判断目标分组是否存在）
    count: usize,
    /// 列表页宽（进度与收尾时长都按它换算）
    width: f32,
    t: f32,
    /// 最近 100ms 的横向速度采样：松手判定与收尾时长都用它
    tracker: VelocityTracker,
}

/// 松手后的收尾动画。
#[derive(Clone, Copy, Debug)]
struct FolderSlide {
    from: usize,
    to: usize,
    start_t: f32,
    end_t: f32,
    /// 当前插值进度（渲染直接用这个值）
    t: f32,
    start_time: f64,
    duration: f32,
}

/// 触屏滑动切分组的运行时状态（挂在 App 上跨帧保存）。
///
/// 只认原始 Event::Touch，不认鼠标/触摸板模拟出来的 Pointer 事件：鼠标拖拽
/// 仍然用于选择文字/滚动，不会被当成切分组。
#[derive(Default)]
pub struct FolderSwipe {
    touch: Option<FolderTouch>,
    anim: Option<FolderSlide>,
    /// 本帧原始手指纵向位移（给“滚到边继续拖”的阈值累计用；鼠标不参与）
    vertical_input: f32,
    /// 本帧是否有手指抬起/取消（触屏“松手后切换”用）
    touch_released: bool,
}

/// 点击分组切换时，高亮和列表页滑动的基准时长（相邻分组）。
const CLICK_SLIDE_SECONDS: f32 = 0.30;

impl FolderSwipe {
    /// 只推进点击分组栏触发的滑动动画，不读取触屏手势。
    ///
    /// 手机单栏里横向手势由整页切换接管，分组页仍可点标签切换并播放这段收尾动画。
    pub fn tick(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        self.advance_anim(now);
        self.vertical_input = 0.0;
        self.touch_released = false;
        self.touch = None;
        if self.anim.is_some() {
            ctx.request_repaint();
        }
    }

    /// 读取本帧原始触控事件并更新手势/动画；返回本帧应切换到的分组下标。
    ///
    /// list_rect 是对话列表整块区域，header_bottom 以下是可开始滑动的内容区；
    /// 在页头（搜索框/分组栏）上起手不参与切分组。
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        list_rect: Rect,
        header_bottom: f32,
        active: usize,
        count: usize,
    ) -> Option<usize> {
        let now = ctx.input(|i| i.time);
        self.advance_anim(now);
        self.vertical_input = 0.0;
        self.touch_released = false;

        let mut commit = None;
        for event in ctx.input(|i| i.events.clone()) {
            let egui::Event::Touch { id, phase, pos, .. } = event else {
                continue;
            };
            match phase {
                egui::TouchPhase::Start => {
                    // 起手落在上层壳层屏障（页头 / 标题行 / 底栏）或更高 Area 浮层上时，
                    // 不建立分组滑动手势，避免在浮层上横滑却切走背后的分组。
                    let blocked = crate::ui::components::touch::pointer_blocked_for_layer(
                        ctx,
                        pos,
                        egui::LayerId::background(),
                        None,
                    ) || !crate::ui::components::touch::layer_owns_point(
                        ctx,
                        pos,
                        egui::LayerId::background(),
                    );
                    if blocked {
                        continue;
                    }
                    self.start_touch(id, pos, now, list_rect, header_bottom, active, count);
                }
                egui::TouchPhase::Move => {
                    self.move_touch(id, pos, now, active, count, list_rect.width());
                }
                egui::TouchPhase::End | egui::TouchPhase::Cancel => {
                    if self.touch.as_ref().is_some_and(|t| t.id == id) {
                        self.touch_released = true;
                    }
                    if let Some(target) = self.end_touch(id, phase, pos, now) {
                        commit = Some(target);
                    }
                }
            }
        }

        if self.anim.is_some() || self.is_dragging() {
            ctx.request_repaint();
        }
        commit
    }

    /// 对话列表页当前是否需要横向滑动；返回 from/to/progress。
    pub fn page_slide(&self) -> Option<FolderPageSlide> {
        let (from, to, t) = if let Some(touch) = &self.touch {
            if touch.axis.is_horizontal() {
                (touch.from, touch.target, touch.t)
            } else {
                return None;
            }
        } else if let Some(anim) = &self.anim {
            (anim.from, anim.to, anim.t)
        } else {
            return None;
        };
        if from == to || t <= 0.001 {
            return None;
        }
        Some(FolderPageSlide {
            from,
            to,
            progress: t.clamp(0.0, 1.0),
        })
    }

    /// 分组栏当前的高亮位置（没有手势/动画时停在 active）。
    pub fn highlight(&self, active: usize) -> FolderHighlight {
        if let Some(touch) = &self.touch {
            if touch.axis.is_horizontal() {
                return FolderHighlight {
                    from: touch.from,
                    to: touch.target,
                    t: touch.t,
                };
            }
        }
        if let Some(anim) = &self.anim {
            return FolderHighlight {
                from: anim.from,
                to: anim.to,
                t: anim.t,
            };
        }
        FolderHighlight::at(active)
    }

    /// 高亮/页面动画或横向手势是否仍在进行（帧尾补重绘用）。
    pub fn is_animating(&self) -> bool {
        self.anim.is_some() || self.is_dragging()
    }

    /// 是否正处在横向滑动中（此时暂时关掉列表的拖拽滚动，避免滑动时上下抖）。
    pub fn is_dragging(&self) -> bool {
        self.touch.as_ref().is_some_and(|t| t.axis.is_horizontal())
    }

    /// 当前列表内容区触摸手势的方向锁；没有进行中的手势（或手势不归列表处理）时为 None。
    pub fn gesture_axis(&self) -> Option<Axis> {
        self.touch.map(|touch| touch.axis)
    }

    /// 本帧手指的纵向位移（手指向下为正）；滚到顶/底继续拖时用于累计阈值。
    pub fn vertical_input(&self) -> f32 {
        self.vertical_input
    }

    /// 本帧是否有手指抬起/取消。
    pub fn touch_released(&self) -> bool {
        self.touch_released
    }

    /// 点击分组栏切换时，高亮和列表页一起滑动；跨的分组越多动画略长。
    pub fn animate_to(&mut self, from: usize, to: usize, now: f64) {
        if from == to {
            return;
        }
        self.touch = None;
        let distance = from.abs_diff(to) as f32;
        let duration = (CLICK_SLIDE_SECONDS * (1.0 + 0.10 * (distance - 1.0).max(0.0))).min(0.45);
        // tabs 动画用五次 ease-out，点击切换与松手收尾统一成同一条曲线。
        self.start_slide(from, to, 0.0, 1.0, now, duration);
    }

    pub(super) fn start_touch(
        &mut self,
        id: egui::TouchId,
        pos: Pos2,
        now: f64,
        list_rect: Rect,
        header_bottom: f32,
        active: usize,
        count: usize,
    ) {
        if count < 2 || self.touch.is_some() {
            return;
        }
        // 只在列表内容区起手；页头、滚动条边缘都不算。
        if !list_rect.contains(pos) || pos.y < header_bottom {
            return;
        }
        // 新手势会打断还没走完的归位动画。
        self.anim = None;
        self.vertical_input = 0.0;
        let mut tracker = VelocityTracker::default();
        tracker.reset(now, pos);
        self.touch = Some(FolderTouch {
            id,
            start: pos,
            last: pos,
            axis: Axis::Undecided,
            from: active.min(count - 1),
            target: active.min(count - 1),
            count,
            width: list_rect.width(),
            t: 0.0,
            tracker,
        });
    }

    pub(super) fn move_touch(
        &mut self,
        id: egui::TouchId,
        pos: Pos2,
        now: f64,
        active: usize,
        count: usize,
        width: f32,
    ) {
        let Some(touch) = &mut self.touch else {
            return;
        };
        if touch.id != id {
            return;
        }
        // 速度采样跟着原始事件走（同一帧多个事件由 tracker 合并成最后位置）。
        touch.tracker.add(now, pos);
        touch.width = width;
        touch.count = count;
        let vertical = pos.y - touch.last.y;
        touch.last = pos;
        self.vertical_input += vertical;
        let dx = pos.x - touch.start.x;
        let dy = pos.y - touch.start.y;

        // 方向锁：一次手势只认一个方向，电平判据统一走共享核心 decide_axis。
        match touch.axis {
            // 已判成纵向：本次手势归列表滚动，横向再漂移也不切分组。
            Axis::Vertical => return,
            Axis::Horizontal => {
                // 反过来也认：锁横向之后手指明显改走纵向（列表页翻起来了），
                // 交还滚动并复位，别把列表钉在滑动页上不动。
                if dy.abs() >= VERTICAL_SLOP_PX && dy.abs() >= dx.abs() * REVERSE_RATIO {
                    touch.axis = Axis::Vertical;
                    touch.target = touch.from;
                    touch.t = 0.0;
                    return;
                }
            }
            Axis::Undecided => match page_swipe::decide_axis(dx, dy) {
                Some(Axis::Vertical) => {
                    touch.axis = Axis::Vertical;
                    return;
                }
                Some(Axis::Horizontal) => {
                    touch.axis = Axis::Horizontal;
                    touch.from = active.min(count.saturating_sub(1));
                }
                _ => return,
            },
        }

        let from = touch.from;
        let target = if dx < 0.0 {
            // 左滑：下一个分组
            (from + 1).min(count.saturating_sub(1))
        } else if dx > 0.0 {
            // 右滑：上一个分组
            from.saturating_sub(1)
        } else {
            from
        };
        touch.target = target;
        // 1:1 跟手：扣掉起判位移后手指走多少页面就平移多少。首组右滑 / 末组左滑
        // 没有目标页，进度停在 0、不平移。
        touch.t = if target == from {
            0.0
        } else {
            page_swipe::drag_progress(dx, width)
        };
    }

    pub(super) fn end_touch(
        &mut self,
        id: egui::TouchId,
        phase: egui::TouchPhase,
        pos: Pos2,
        now: f64,
    ) -> Option<usize> {
        let mut touch = self.touch?;
        if touch.id != id {
            return None;
        }
        self.touch = None;
        // 松手位置也进速度窗口：停住 100ms 再松手时窗口里只剩松手这一帧，速度归零。
        touch.tracker.add(now, pos);
        let velocity = touch.tracker.velocity();
        let width = touch.width.max(1.0);
        let is_end = phase == egui::TouchPhase::End;

        // 整次手势都没走够起判位移（axis 始终 Undecided），松手却是一个快速横向
        // 轻扫：按纯速度方向直接翻一页（|vx| >= 3000px/s）。
        if matches!(touch.axis, Axis::Undecided) {
            if is_end {
                if let Some(dir) = page_swipe::fling_direction(velocity) {
                    let target = if dir < 0.0 {
                        (touch.from + 1).min(touch.count.saturating_sub(1))
                    } else {
                        touch.from.saturating_sub(1)
                    };
                    if target != touch.from {
                        // 从进度 0 补完到目标页；松手时手指一下都没拖，整页都算剩余。
                        let duration = page_swipe::settle_seconds(width, width, velocity.x);
                        self.start_slide(touch.from, target, 0.0, 1.0, now, duration);
                        return Some(target);
                    }
                }
            }
            return None;
        }
        if !touch.axis.is_horizontal() || touch.target == touch.from {
            return None;
        }

        let dir = (pos.x - touch.start.x).signum();
        let t = touch.t;
        let commit = is_end && page_swipe::release_commits(t, dir, velocity);
        if commit {
            // 先补完到目标位置；App 会在本帧把 active_tab 改到 target。
            let remaining = (1.0 - t) * width;
            let duration = page_swipe::settle_seconds(remaining, width, velocity.x);
            self.start_slide(touch.from, touch.target, t, 1.0, now, duration);
            Some(touch.target)
        } else if t > 0.0 {
            // 没过线（或触控被取消）则退回原分组。
            let remaining = t * width;
            let duration = page_swipe::settle_seconds(remaining, width, velocity.x);
            self.start_slide(touch.from, touch.target, t, 0.0, now, duration);
            None
        } else {
            None
        }
    }

    fn start_slide(
        &mut self,
        from: usize,
        to: usize,
        start_t: f32,
        end_t: f32,
        now: f64,
        duration: f32,
    ) {
        self.anim = Some(FolderSlide {
            from,
            to,
            start_t,
            end_t,
            t: start_t,
            start_time: now,
            duration,
        });
    }

    pub(super) fn advance_anim(&mut self, now: f64) {
        let Some(anim) = &mut self.anim else {
            return;
        };
        let p = (((now - anim.start_time) as f32) / anim.duration).clamp(0.0, 1.0);
        // 点击切换和触屏松手统一用五次 ease-out。
        let eased = page_swipe::ease_out_quint(p);
        anim.t = anim.start_t + (anim.end_t - anim.start_t) * eased;
        if p >= 1.0 {
            self.anim = None;
        }
    }
}
