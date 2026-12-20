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
