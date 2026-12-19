//! 程序化滚动的缓动曲线与时长（消息定位 / 置底 / 表情选择器导航共用）。
//!
//! egui 的 `ScrollArea` 只会按固定速度线性插值；程序化跳转如果照搬，会像被
//! 传送带匀速拖过去。这里统一用「距离自适应时长 + ease-in-out cubic」：起步、
//! 加速、减速收尾，长跳转多给一点时间但按平方根增长，短跳转也不会慢得拖沓。

/// 最短缓动时长（秒）。
const MIN_DURATION: f32 = 0.16;
/// 最长缓动时长（秒）。跨整段历史的跳转也不能慢成慢动作。
const MAX_DURATION: f32 = 0.50;
/// 时长曲线的基准距离（约一屏消息），超过后时长增长放缓。
const BASE_DISTANCE: f32 = 2000.0;

/// 滚动距离（pt）→ 缓动时长（秒）。按距离的平方根增长（次线性）。
pub fn duration_for_distance(distance: f32) -> f32 {
    let distance = distance.abs();
    if distance <= 0.5 {
        return 0.0;
    }
    (0.12 + 0.38 * (distance / BASE_DISTANCE).sqrt()).clamp(MIN_DURATION, MAX_DURATION)
}

/// 缓入缓出（cubic）：两端速度为 0，中段最快，不是匀速滑行。
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        let f = -2.0 * t + 2.0;
        1.0 - f * f * f / 2.0
    }
}

/// 一段 from → to 的程序化滚动：只描述曲线与时长，不持有时间源。
///
/// 调用方自己保存开始时间（egui 时间或 `Instant`），每帧把经过的秒数交给
/// [`ScrollMove::sample`]。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollMove {
    from: f32,
    to: f32,
    duration: f32,
}

impl ScrollMove {
    pub fn new(from: f32, to: f32) -> Self {
        Self {
            from,
            to,
            duration: duration_for_distance(to - from),
        }
    }

    pub fn from(&self) -> f32 {
        self.from
    }

    pub fn to(&self) -> f32 {
        self.to
    }

    pub fn duration(&self) -> f32 {
        self.duration
    }

    pub fn distance(&self) -> f32 {
        (self.to - self.from).abs()
    }

    /// 运动途中修订落点（例如消息行高刚量准、内容总高变化）：保持起点与时长，
    /// 终点平滑改到新值，不需要重启整段动画。
    pub fn set_to(&mut self, to: f32) {
        self.to = to;
    }

    /// 按已过去的秒数取样，返回 (当前偏移, 是否完成)。
    pub fn sample(&self, elapsed: f32) -> (f32, bool) {
        if self.duration <= 0.0 {
            return (self.to, true);
        }
        let t = (elapsed.max(0.0) / self.duration).clamp(0.0, 1.0);
        if t >= 1.0 {
            return (self.to, true);
        }
        let eased = ease_in_out_cubic(t);
        (self.from + (self.to - self.from) * eased, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_grows_sublinearly_and_is_clamped() {
        assert_eq!(duration_for_distance(0.0), 0.0);
        assert_eq!(duration_for_distance(0.4), 0.0);
        let near = duration_for_distance(100.0);
        let far = duration_for_distance(1600.0);
        assert!(near < far, "远一点要走得久一点");
        assert!(far < near * 16.0, "距离 16 倍，时长不能也拖成 16 倍");
        assert!(near >= MIN_DURATION && near <= MAX_DURATION);
        assert_eq!(duration_for_distance(50_000.0), MAX_DURATION);
    }

    #[test]
    fn curve_is_monotonic_and_not_linear() {
        let far = 800.0;
        let mv = ScrollMove::new(0.0, far);
        let mut last = 0.0;
        for step in 0..=60 {
            let t = step as f32 / 60.0;
            let (offset, done) = mv.sample(t * mv.duration());
            assert!(offset >= last, "缓动必须单调向前");
            assert!(offset <= far + 0.001);
            last = offset;
            if step < 60 {
                assert!(!done);
            }
        }
        let (quarter, _) = mv.sample(mv.duration() * 0.25);
        let (middle, _) = mv.sample(mv.duration() * 0.5);
        assert!(quarter < 0.1 * far, "前四分之一才刚起步，不能匀速");
        assert!((middle - far * 0.5).abs() < 0.01);
        let (end, done) = mv.sample(mv.duration());
        assert!(done);
        assert_eq!(end, far);
    }

    #[test]
    fn retargeting_keeps_start_and_ends_at_new_target() {
        let mut mv = ScrollMove::new(100.0, 500.0);
        mv.set_to(620.0);
        let (middle, _) = mv.sample(mv.duration() * 0.5);
        assert!(middle > 100.0 && middle < 620.0);
        let (end, done) = mv.sample(mv.duration());
        assert!(done);
        assert_eq!(end, 620.0);
    }
}
