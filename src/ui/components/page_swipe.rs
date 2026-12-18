//! 触屏横向翻页手势的公共数值与算法：方向锁、跟手进度、甩动判定、松手收尾。
//!
//! 对话列表分组页与手机单栏整页导航必须共用这一份数值与算法，否则同一台手机上
//! 两套翻页手感会不一致。
//!
//! 行为规格（坐标换算到逻辑点）：
//! - 起判：`|dx| >= 0.3cm`（≈19pt）且 `|dx| > |dy|`；平台靠子列表
//!   `requestDisallowInterceptTouchEvent` 让纵向滚动优先，本项目没有这条链路，
//!   所以纵向仍用 10pt 先到先得的锁（见 [`decide_axis`]）。
//! - 跟手：页面位移 = 手指位移，即 `progress = |dx| / 页宽`（不是 80~160pt 走完一页）；
//!   分组栏高亮也用同一个 progress。
//! - 松手：`|dx| >= 页宽 / 3` 就翻页；否则 `|vx| >= 3500px/s`（≈1200pt/s）且
//!   `|vx| >= |vy|` 的快速轻扫也翻页；其余回弹。
//! - 收尾：时长 = `4 * 1000 * distance / |vx|`，夹在 150~600ms，
//!   曲线是五次 ease-out（`t^5 + 1`），不是三次。

use eframe::egui::{Pos2, Vec2};

/// 横向起判位移：0.3cm ≈ 19pt（与屏幕密度无关）。
pub const TOUCH_SLOP_PX: f32 = 19.0;
/// 纵向先到先得的判定位移：本项目没有系统级手势拦截，必须更早锁纵向。
pub const VERTICAL_SLOP_PX: f32 = 10.0;
/// 横向起判要求横向位移压过纵向的倍数：斜着滚列表时的横向漂移不能抢成翻页。
pub const AXIS_RATIO: f32 = 2.0;
/// 锁成横向后，纵向位移到这个比例就交还列表滚动。
pub const REVERSE_RATIO: f32 = 2.0;
/// 松手提交线：走满页宽的 1/3（`|x| < width / 3`）。
pub const COMMIT_FRACTION: f32 = 1.0 / 3.0;
/// 快速轻扫的提交速度：约 1200pt/s（3500px/s 按 2.75 密度折算）。
pub const FLING_VELOCITY: f32 = 1200.0;
/// 还没判成横向就松手时的甩动速度：约 1100pt/s（3000px/s 折算）。
pub const FLING_VELOCITY_BEFORE_DRAG: f32 = 1100.0;
/// 速度上限，避免单帧抖动算出离谱的时长。
pub const MAX_VELOCITY: f32 = 8000.0;
/// 收尾动画时长上下限（150~600ms）。
const SETTLE_MIN_SECONDS: f32 = 0.150;
const SETTLE_MAX_SECONDS: f32 = 0.600;
/// 速度采样窗口：最近 100ms。
const VELOCITY_WINDOW: f64 = 0.1;
const VELOCITY_SAMPLES: usize = 8;

/// 一次手势的方向锁：判完即锁，本次手势不再改判。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// 还没判定：上下滚和左右翻页都还有可能
    Undecided,
    /// 横向翻页：页面跟手平移
    Horizontal,
    /// 纵向滚动：本次手势交给列表，横向漂移不再翻页
    Vertical,
}

impl Axis {
    pub fn is_horizontal(self) -> bool {
        matches!(self, Axis::Horizontal)
    }
}

/// 方向锁：纵向先到先得，横向必须同时走够 19pt 且明显压过纵向。
///
/// 返回 `None` 表示还定不下来（两个方向都没走够），调用方保持 `Undecided` 继续等。
pub fn decide_axis(dx: f32, dy: f32) -> Option<Axis> {
    if dy.abs() >= VERTICAL_SLOP_PX && dy.abs() >= dx.abs() {
        return Some(Axis::Vertical);
    }
    if dx.abs() >= TOUCH_SLOP_PX && dx.abs() >= dy.abs() * AXIS_RATIO {
        return Some(Axis::Horizontal);
    }
    None
}

/// 跟手进度：手指横向位移（减掉起判吃掉的那一段）除以页宽，1:1 跟手。
pub fn drag_progress(dx: f32, width: f32) -> f32 {
    if width <= 1.0 {
        return 0.0;
    }
    ((dx.abs() - TOUCH_SLOP_PX).max(0.0) / width).min(1.0)
}

/// 松手后是否翻页：走满 1/3 页宽，或顺着拖动方向的快速轻扫。
///
/// `drag_dir` = 本次拖动方向（-1 左滑去下一页 / +1 右滑去上一页）。
pub fn release_commits(progress: f32, drag_dir: f32, velocity: Vec2) -> bool {
    if progress >= COMMIT_FRACTION {
        return true;
    }
    let vx = velocity.x;
    vx.abs() >= FLING_VELOCITY && vx.abs() >= velocity.y.abs() && vx * drag_dir > 0.0
}

/// 还没判成横向就松手时，纯速度能否构成一次翻页；返回翻页方向（±1）。
pub fn fling_direction(velocity: Vec2) -> Option<f32> {
    let vx = velocity.x;
    if vx.abs() >= FLING_VELOCITY_BEFORE_DRAG && vx.abs() > velocity.y.abs() {
        Some(vx.signum())
    } else {
        None
    }
}

/// 收尾动画时长（秒）：按速度与剩余距离算，夹在 150~600ms。
///
/// `remaining_px` 是还要移动的像素距离（提交时的剩余 / 回弹时的已走距离），
/// `vx` 是松手瞬间的横向速度（有速度就按速度算，没速度按剩余页数算）。
pub fn settle_seconds(remaining_px: f32, width: f32, vx: f32) -> f32 {
    let width = width.max(1.0);
    let dx = remaining_px.abs();
    let half = width * 0.5;
    let ratio = (dx / width).min(1.0);
    let distance = half + half * distance_influence_for_snap_duration(ratio);
    let speed = vx.abs();
    let ms = if speed > 1.0 {
        4.0 * (1000.0 * distance / speed).round()
    } else {
        (dx / width + 1.0) * 100.0
    };
    (ms / 1000.0).clamp(SETTLE_MIN_SECONDS, SETTLE_MAX_SECONDS)
}

/// 把剩余距离压到中间段，避免短距离时长过短。
fn distance_influence_for_snap_duration(f: f32) -> f32 {
    ((f - 0.5) * 0.3 * std::f32::consts::PI / 2.0).sin()
}

/// 五次 ease-out 插值。
pub fn ease_out_quint(p: f32) -> f32 {
    let t = p.clamp(0.0, 1.0) - 1.0;
    t * t * t * t * t + 1.0
}

/// 松手判定用的小窗口速度追踪（100ms 窗）。
#[derive(Clone, Copy, Debug, Default)]
struct Sample {
    time: f64,
    pos: Pos2,
}

/// 一次手势内的速度采样：同一帧里的多个 Move 只留最后位置，跨帧按 100ms 窗求平均速度。
#[derive(Clone, Copy, Debug, Default)]
pub struct VelocityTracker {
    samples: [Sample; VELOCITY_SAMPLES],
    len: usize,
}

impl VelocityTracker {
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// 手指按下：清空历史，从这一帧开始采样。
    pub fn reset(&mut self, time: f64, pos: Pos2) {
        self.len = 1;
        self.samples[0] = Sample { time, pos };
    }

    pub fn add(&mut self, time: f64, pos: Pos2) {
        if self.len > 0 {
            let last = self.samples[self.len - 1];
            // egui 一帧里的 Touch 事件共用同一个时间戳：只更新位置，别把 dt 压成 0。
            if time <= last.time + 0.000_5 {
                self.samples[self.len - 1] = Sample {
                    time: last.time,
                    pos,
                };
                return;
            }
        }
        if self.len == VELOCITY_SAMPLES {
            self.samples.copy_within(1.., 0);
            self.len -= 1;
        }
        self.samples[self.len] = Sample { time, pos };
        self.len += 1;
    }

    /// 松手瞬间的速度（pt/s，+x 向右 / +y 向下）。
    pub fn velocity(&self) -> Vec2 {
        if self.len < 2 {
            return Vec2::ZERO;
        }
        let newest = self.samples[self.len - 1];
        let mut oldest = newest;
        for sample in self.samples.iter().take(self.len) {
            if newest.time - sample.time <= VELOCITY_WINDOW {
                oldest = *sample;
                break;
            }
        }
        let dt = (newest.time - oldest.time) as f32;
        if dt <= 0.001 {
            return Vec2::ZERO;
        }
        let v = (newest.pos - oldest.pos) / dt;
        let speed = v.length();
        if speed > MAX_VELOCITY {
            v * (MAX_VELOCITY / speed)
        } else {
            v
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn axis_lock_prefers_vertical_drift_early() {
        // 斜着滚列表：先横后纵的典型漂移也必须锁纵向。
        assert_eq!(decide_axis(12.0, 12.0), Some(Axis::Vertical));
        assert_eq!(decide_axis(5.0, 40.0), Some(Axis::Vertical));
        // 还没走够：保持待定。
        assert_eq!(decide_axis(9.0, 9.0), None);
        // 横向要压过纵向两倍才起判。
        assert_eq!(decide_axis(20.0, 15.0), None);
        assert_eq!(decide_axis(30.0, 15.0), Some(Axis::Horizontal));
    }

    #[test]
    fn drag_progress_is_one_to_one_with_the_finger() {
        // 400pt 页宽：走 119pt（扣掉 19pt 起判）恰好 25%，不是「80pt 就走完一页」。
        assert!(close(drag_progress(119.0, 400.0), 0.25));
        assert!(close(drag_progress(-219.0, 400.0), 0.5));
        // 起判那段不算位移，进度从 0 开始。
        assert!(close(drag_progress(18.0, 400.0), 0.0));
        // 超过一页封在 1。
        assert!(close(drag_progress(2000.0, 400.0), 1.0));
    }

    #[test]
    fn release_commits_after_one_third_page() {
        assert!(!release_commits(0.30, -1.0, Vec2::ZERO));
        assert!(release_commits(0.34, -1.0, Vec2::ZERO));
        assert!(release_commits(1.0, 1.0, Vec2::ZERO));
    }

    #[test]
    fn release_commits_on_fling_in_drag_direction() {
        // 短距离但快速左扫：提交。
        assert!(release_commits(0.1, -1.0, Vec2::new(-1300.0, 40.0)));
        // 速度不够：回弹。
        assert!(!release_commits(0.1, -1.0, Vec2::new(-900.0, 40.0)));
        // 方向相反（甩回去）：回弹。
        assert!(!release_commits(0.1, -1.0, Vec2::new(1300.0, 40.0)));
        // 纵向比横向还快：当成滚列表，回弹。
        assert!(!release_commits(0.1, -1.0, Vec2::new(-1300.0, 1500.0)));
    }

    #[test]
    fn fling_without_drag_needs_a_fast_horizontal_flick() {
        assert_eq!(
            fling_direction(Vec2::new(-1150.0, 30.0)),
            Some(-1.0),
            "快速轻扫要把方向吐出来"
        );
        assert_eq!(fling_direction(Vec2::new(-600.0, 30.0)), None);
        assert_eq!(fling_direction(Vec2::new(-1200.0, 1400.0)), None);
    }

    #[test]
    fn settle_duration_uses_velocity_and_is_capped() {
        // 松手时几乎停住（速度≈0）：按剩余页数算，短距离只会用下限 150ms。
        assert!(close(settle_seconds(120.0, 400.0, 0.0), SETTLE_MIN_SECONDS));
        // 同样距离带着慢速离手：时长明显更长，不会一闪而过。
        let slow = settle_seconds(120.0, 400.0, 800.0);
        assert!(slow > SETTLE_MIN_SECONDS + 0.2, "slow={slow}");
        // 速度越快时长越短。
        let fast = settle_seconds(120.0, 400.0, 2500.0);
        assert!(fast < slow, "fast={fast} slow={slow}");
        // 封顶 600ms：极慢速度不能拖出长动画。
        assert!(close(
            settle_seconds(400.0, 400.0, 30.0),
            SETTLE_MAX_SECONDS
        ));
    }

    #[test]
    fn ease_out_quint_starts_and_ends_on_time() {
        assert!(close(ease_out_quint(0.0), 0.0));
        assert!(close(ease_out_quint(1.0), 1.0));
        // 五次 ease-out 前 20% 就已经走掉大半距离。
        assert!(ease_out_quint(0.2) > 0.65);
    }

    #[test]
    fn velocity_tracker_reads_the_last_100ms() {
        let mut tracker = VelocityTracker::default();
        tracker.reset(10.0, Pos2::new(0.0, 0.0));
        tracker.add(10.05, Pos2::new(100.0, 0.0));
        // 同帧多事件：只留最后一个位置，时间戳不动。
        tracker.add(10.05, Pos2::new(140.0, 0.0));
        let v = tracker.velocity();
        assert!(close(v.x, 140.0 / 0.05));
        assert!(close(v.y, 0.0));
    }

    #[test]
    fn velocity_tracker_drops_stale_samples() {
        let mut tracker = VelocityTracker::default();
        tracker.reset(1.0, Pos2::new(0.0, 0.0));
        tracker.add(1.16, Pos2::new(50.0, 0.0));
        // 停住 300ms 再松手：窗口里只剩松手这一帧，速度归零。
        tracker.add(1.46, Pos2::new(50.0, 0.0));
        assert!(close(tracker.velocity().x, 0.0));
    }
}
