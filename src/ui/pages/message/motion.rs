//! 消息出现 / 消失动效（参考 Unigram）。
//!
//! - 新消息：整段可见行按新行高度上推，默认 250ms；自己刚发出的文本 / 骰子
//!   走 Unigram 的 sendout 节奏（500ms，首段几乎透明，随后与上推一起落位）。
//! - 删除消息：Unigram 的 message dust。出站气泡向右吹散、入站向左；左侧先起波，
//!   260ms 扫过整条消息，每层再漂移 448~728ms。这里不截 GPU 快照，改为按气泡矩形
//!   生成同样的确定性粒子（同样的扫描延迟、72/-28 漂移、随机速度 / 摆动 / 收缩 / 淡出）。
//!
//! 本模块只放纯函数与绘制；行快照与生命周期在 [`super::window::RowWindow`]。

use eframe::egui::{self, Color32, Painter, Pos2, Rect, Vec2};

use crate::store::message::{MessageContent, MessageView, SendingState};

/// Unigram ChatView: 普通新增行的 Offset.Y 动画时长（毫秒）。
pub(super) const ENTER_PUSH_SECS: f32 = 0.25;
/// Unigram ChatView: 本地待发消息 sendout 的 outer 时长（毫秒）。
pub(super) const ENTER_SEND_OUT_SECS: f32 = 0.50;
/// Unigram CompositionDustParticles / Layers: 扫描波从气泡一端到另一端。
pub(super) const DUST_SWEEP_SECS: f32 = 0.26;
/// Unigram CompositionDustParticles / Layers: 单层 / 单粒子的基准漂移时长。
pub(super) const DUST_LAYER_SECS: f32 = 0.56;
/// 单层最长寿命倍率（StretchMin 0.8 + StretchRange 0.5）。
const DUST_STRETCH_MAX: f32 = 1.3;
/// 一轮尘埃的最长寿命：扫描 + 最长层时长。
pub(super) const DUST_MAX_AGE_SECS: f32 = DUST_SWEEP_SECS + DUST_LAYER_SECS * DUST_STRETCH_MAX;

const DUST_LAYERS: usize = 16;
const DUST_SCATTER: f32 = 0.3;
const DUST_DRIFT_X: f32 = 72.0;
const DUST_DRIFT_Y: f32 = -28.0;
const DUST_SWING: f32 = 1.2;
const DUST_SPEED_MIN: f32 = 0.45;
const DUST_SPEED_RANGE: f32 = 1.3;
const DUST_SCALE_MIN: f32 = 0.72;
const DUST_SCALE_RANGE: f32 = 0.62;
/// 自制合成粒子上限；Unigram 的粒子版是 800，这里减少绘制调用但保持同样密度感。
const DUST_MAX_PARTICLES: f32 = 420.0;
const DUST_MIN_STEP: f32 = 4.0;

/// 新消息入场种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EnterKind {
    /// 普通新增消息：与 Unigram 的列表偏移一致，向上滑入。
    Push,
    /// 本地待发文本 / 骰子：Unigram 的 sendout，稍慢并带淡入。
    SendOut,
}

/// 一条新消息行的入场计时。
#[derive(Clone, Copy, Debug)]
pub(super) struct EnterAnim {
    pub start: f64,
    pub duration: f32,
    pub kind: EnterKind,
    /// 该行布局高度：所有可见行向下偏移它再归零，就是 Unigram 的 `Offset.Y: diff -> 0`。
    pub height: f32,
}

impl EnterAnim {
    pub(super) fn new(kind: EnterKind, start: f64, height: f32) -> Self {
        let duration = match kind {
            EnterKind::Push => ENTER_PUSH_SECS,
            EnterKind::SendOut => ENTER_SEND_OUT_SECS,
        };
        Self {
            start,
            duration,
            kind,
            height,
        }
    }

    pub(super) fn progress(&self, now: f64) -> f32 {
        if self.duration <= 0.0 {
            return 1.0;
        }
        ((now - self.start) as f32 / self.duration).clamp(0.0, 1.0)
    }

    /// 整行透明度：Unigram 的普通新增不淡入；sendout 的 500ms 里在 1/3 处开始、
    /// 后 2/3 完成淡入，这里取等价平滑曲线。
    pub(super) fn alpha(&self, now: f64) -> f32 {
        let p = self.progress(now);
        match self.kind {
            EnterKind::Push => 1.0,
            EnterKind::SendOut => smoothstep(0.16, 0.78, p),
        }
    }

    /// 发送中的气泡从右侧轻微收回，给 sendout 一点方向感（Unigram 是内容形态变换，
    /// egui 立即模式下不做离屏栅格化，保留淡入 + 上推并把水平收束压到 8pt）。
    pub(super) fn horizontal_shift(&self, now: f64) -> f32 {
        match self.kind {
            EnterKind::Push => 0.0,
            EnterKind::SendOut => (1.0 - self.progress(now)) * 8.0,
        }
    }
}

/// 是否走 Unigram sendout（仅自己发出的待发文本 / 骰子，单条非相册）。
pub(super) fn enter_kind_for(messages: &[MessageView]) -> EnterKind {
    let [first] = messages else {
        return EnterKind::Push;
    };
    let sendout = first.outgoing
        && first.sending == SendingState::Sending
        && matches!(
            first.content,
            MessageContent::Text(_) | MessageContent::Dice(_)
        );
    if sendout {
        EnterKind::SendOut
    } else {
        EnterKind::Push
    }
}

/// 删除尘埃的吹散方向：Unigram 出站向右、入站向左。
pub(super) fn dust_direction(outgoing: bool) -> f32 {
    if outgoing {
        1.0
    } else {
        -1.0
    }
}

/// 幽灵行的底图不透明度：前半段像快照一样还在，随后让位给已经散开的粒子。
pub(super) fn ghost_alpha(elapsed: f32) -> f32 {
    1.0 - smoothstep(0.0, DUST_SWEEP_SECS * 1.55, elapsed.max(0.0))
}

/// 本帧气泡外框在 egui 临时数据里的 key。
fn bubble_rect_id(message_id: i64) -> egui::Id {
    egui::Id::unique(("message-bubble-rect", message_id))
}

/// 消息行画出气泡后登记外框，供撤回 / 删除时的尘埃限定在气泡内。
pub(super) fn note_bubble_rect(ctx: &egui::Context, message_id: i64, rect: Rect) {
    if rect.is_positive() {
        ctx.data_mut(|data| data.insert_temp(bubble_rect_id(message_id), rect));
    }
}

/// 取走本帧气泡外框；取走即清掉，避免服务消息 / 下一行误用上一条的矩形。
pub(super) fn take_bubble_rect(ctx: &egui::Context, message_id: i64) -> Option<Rect> {
    let id = bubble_rect_id(message_id);
    ctx.data_mut(|data| {
        let rect = data.get_temp::<Rect>(id);
        data.remove::<Rect>(id);
        rect
    })
}

/// 简单的一元 smoothstep，输入会先夹到 `[0, 1]` 再按区间平滑。
pub(super) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() <= f32::EPSILON {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Unigram 的尘土缓动：cubic-bezier(0.1, 0.6, 0.2, 1)。
pub(super) fn dust_ease(x: f32) -> f32 {
    cubic_bezier(0.1, 0.6, 0.2, 1.0, x.clamp(0.0, 1.0))
}

/// CSS 风格 cubic-bezier：控制点固定 (0,0)、(p1x,p1y)、(p2x,p2y)、(1,1)。
/// 用二分反解 x(t)；验证由单测覆盖，不依赖第三方缓动 crate。
fn cubic_bezier(p1x: f32, p1y: f32, p2x: f32, p2y: f32, x: f32) -> f32 {
    let sample = |t: f32, a: f32, b: f32| {
        let mt = 1.0 - t;
        3.0 * mt * mt * t * a + 3.0 * mt * t * t * b + t * t * t
    };
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    let mut t = x;
    for _ in 0..18 {
        let value = sample(t, p1x, p2x);
        if (value - x).abs() <= 1e-5 {
            break;
        }
        if value < x {
            lo = t;
        } else {
            hi = t;
        }
        t = (lo + hi) * 0.5;
    }
    sample(t, p1y, p2y)
}

fn splitmix64(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = value;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn hash_u64(seed: u64, a: u64, b: u64, c: u64) -> u64 {
    let mixed = seed
        ^ a.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ b.wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ c.wrapping_mul(0x1656_67B1_9E37_79F9);
    splitmix64(mixed)
}

fn unit(hash: u64) -> f32 {
    // 取高 24 位到 [0,1)：旧显卡 / 单精度也足够细。
    ((hash >> 40) as u32 as f64 / (1u64 << 24) as f64) as f32
}

#[derive(Clone, Copy)]
struct LayerMotion {
    delay: f32,
    duration: f32,
    speed: f32,
    swing: f32,
    scale: f32,
}

fn layer_motion(seed: u64, order: usize) -> LayerMotion {
    let a = unit(hash_u64(seed, order as u64, 1, 0));
    let b = unit(hash_u64(seed, order as u64, 2, 0));
    let c = unit(hash_u64(seed, order as u64, 3, 0));
    let d = unit(hash_u64(seed, order as u64, 4, 0));
    layer_motion_from(a, b, c, d, order)
}

fn layer_motion_from(
    jitter: f32,
    duration_r: f32,
    speed_r: f32,
    swing_r: f32,
    order: usize,
) -> LayerMotion {
    LayerMotion {
        // 每层在自身槽内抖动，波前不机械等距。
        delay: (order as f32 + jitter) / DUST_LAYERS as f32 * DUST_SWEEP_SECS,
        duration: DUST_LAYER_SECS * (0.8 + duration_r * 0.5),
        speed: DUST_SPEED_MIN + speed_r * DUST_SPEED_RANGE,
        swing: swing_r * 2.0 - 1.0,
        scale: DUST_SCALE_MIN + swing_r * DUST_SCALE_RANGE,
    }
}

/// 某个横向掩码层在扫描波里的顺序：入站从右往左（倒序），出站从左往右。
fn wave_order(mask_index: usize, direction: f32) -> usize {
    if direction < 0.0 {
        DUST_LAYERS - 1 - mask_index.min(DUST_LAYERS - 1)
    } else {
        mask_index.min(DUST_LAYERS - 1)
    }
}

/// 画出一轮删除尘埃。`bubble` 是被删除气泡的屏幕矩形（不是整行），`fill` 是气泡底色，
/// `ink` 是气泡内文字色。粒子参数全部由 `seed` 决定，跨帧稳定。
pub(super) fn paint_dust(
    painter: &Painter,
    clip: Rect,
    bubble: Rect,
    fill: Color32,
    ink: Color32,
    outgoing: bool,
    seed: u64,
    elapsed: f32,
) {
    let bubble = bubble.intersect(clip);
    if bubble.width() < 2.0 || bubble.height() < 2.0 || elapsed >= DUST_MAX_AGE_SECS {
        return;
    }
    let direction = dust_direction(outgoing);
    let area = bubble.width() * bubble.height();
    let step = (area / DUST_MAX_PARTICLES).sqrt().max(DUST_MIN_STEP);
    let columns = ((bubble.width() / step).ceil() as usize).max(1);
    let rows = ((bubble.height() / step).ceil() as usize).max(1);
    let cell_w = bubble.width() / columns as f32;
    let cell_h = bubble.height() / rows as f32;

    for col in 0..columns {
        let fx = (col as f32 + 0.5) / columns as f32;
        for row in 0..rows {
            let cell = (row * columns + col) as u64;
            let r_mask = unit(hash_u64(seed, cell, 11, 0));
            let biased = fx * (1.0 - DUST_SCATTER) + r_mask * DUST_SCATTER;
            let mask_index = ((biased * DUST_LAYERS as f32).floor() as usize).min(DUST_LAYERS - 1);
            let order = wave_order(mask_index, direction);
            let motion = layer_motion(seed, order);
            // 同一层内再加一点逐粒子的出发抖动，避免每层像整块贴纸。
            let jitter = unit(hash_u64(seed, cell, 12, 0)) * 0.035;
            let delay = motion.delay + jitter;
            let local = ((elapsed - delay) / motion.duration.max(0.001)).clamp(0.0, 1.0);
            let alive = elapsed <= delay + motion.duration;
            if !alive {
                continue;
            }
            let eased = dust_ease(local);
            let fx_in_cell = 0.2 + unit(hash_u64(seed, cell, 13, 0)) * 0.6;
            let fy_in_cell = 0.2 + unit(hash_u64(seed, cell, 14, 0)) * 0.6;
            let base = Pos2::new(
                bubble.left() + (col as f32 + fx_in_cell) * cell_w,
                bubble.top() + (row as f32 + fy_in_cell) * cell_h,
            );
            let drift = Vec2::new(
                direction * DUST_DRIFT_X * motion.speed,
                DUST_DRIFT_Y * motion.speed + motion.swing * DUST_DRIFT_Y.abs() * DUST_SWING,
            ) * eased;
            // Unigram Particles 缩到 0.2；Layers 的 0.72~1.34 是图层缩放。粒子用收缩
            // 更接近“变成灰”的观感，同时保留 layer 的随机倍率让各层快慢不一。
            let shrink =
                (1.0 - (0.58 + (motion.scale - DUST_SCALE_MIN) * 0.4) * eased).clamp(0.15, 1.0);
            let base_size = (cell_w.min(cell_h) * 0.52).clamp(1.6, 5.0);
            let size = base_size * shrink;
            if size < 0.45 {
                continue;
            }
            let alpha = ((1.0 - local) * 235.0).round() as u8;
            if alpha == 0 {
                continue;
            }
            let tone = unit(hash_u64(seed, cell, 15, 0));
            let use_ink = unit(hash_u64(seed, cell, 16, 0)) > 0.9;
            let color = particle_color(fill, ink, use_ink, tone, alpha);
            painter.rect_filled(
                Rect::from_center_size(base + drift, Vec2::splat(size)),
                0.6,
                color,
            );
        }
    }
}

fn particle_color(fill: Color32, ink: Color32, use_ink: bool, tone: f32, alpha: u8) -> Color32 {
    let mut src = if use_ink {
        Color32::from_rgb(
            ((fill.r() as u16 + ink.r() as u16) / 2) as u8,
            ((fill.g() as u16 + ink.g() as u16) / 2) as u8,
            ((fill.b() as u16 + ink.b() as u16) / 2) as u8,
        )
    } else {
        fill
    };
    // 亮度抖动：让相邻粒子有纸屑 / 粉尘的层次，而不是一块纯色。
    let delta = (tone - 0.5) * 48.0;
    let adjust =
        |c: u8| (c as f32 + delta * if c > 180 { -1.0 } else { 1.0 }).clamp(0.0, 255.0) as u8;
    src = Color32::from_rgb(adjust(src.r()), adjust(src.g()), adjust(src.b()));
    // 出站浅绿 / 入站白底在浅色壁纸上都偏淡，入站稍微压暗一点，保证尘埃可见。
    if !use_ink {
        let floor = 150u8;
        if src.r() > floor && src.g() > floor && src.b() > floor {
            let shade = 0.82 + tone * 0.1;
            src = Color32::from_rgb(
                (src.r() as f32 * shade) as u8,
                (src.g() as f32 * shade) as u8,
                (src.b() as f32 * shade) as u8,
            );
        }
    }
    Color32::from_rgba_unmultiplied(src.r(), src.g(), src.b(), alpha)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::message::{DiceItem, TextContent};

    fn text(id: i64, outgoing: bool, sending: SendingState) -> MessageView {
        MessageView {
            id,
            outgoing,
            sending,
            content: MessageContent::Text(TextContent::default()),
            ..Default::default()
        }
    }

    #[test]
    fn easing_matches_unigram_dust_curve_endpoints_and_is_monotonic() {
        assert_eq!(dust_ease(0.0), 0.0);
        assert!((dust_ease(1.0) - 1.0).abs() < 1e-4);
        let mut last = 0.0;
        for step in 0..=20 {
            let value = dust_ease(step as f32 / 20.0);
            assert!(value >= last - 1e-4, "尘土缓动必须单调：{last} -> {value}");
            last = value;
        }
        // 该曲线前段很快：0.2 输入已经越过 0.65。
        assert!(dust_ease(0.2) > 0.65, "0.2 -> {}", dust_ease(0.2));
    }

    #[test]
    fn sendout_only_for_pending_outgoing_text_or_dice() {
        assert_eq!(
            enter_kind_for(&[text(1, true, SendingState::Sending)]),
            EnterKind::SendOut
        );
        assert_eq!(
            enter_kind_for(&[text(1, true, SendingState::Sent)]),
            EnterKind::Push
        );
        assert_eq!(
            enter_kind_for(&[text(1, false, SendingState::Sending)]),
            EnterKind::Push
        );
        let dice = MessageView {
            id: 2,
            outgoing: true,
            sending: SendingState::Sending,
            content: MessageContent::Dice(DiceItem::default()),
            ..Default::default()
        };
        assert_eq!(enter_kind_for(&[dice.clone()]), EnterKind::SendOut);
        // 相册 / 多消息单元永远走普通上推。
        assert_eq!(
            enter_kind_for(&[text(1, true, SendingState::Sending), dice]),
            EnterKind::Push
        );
    }

    #[test]
    fn enter_progress_is_clamped_and_sendout_fades_in() {
        let push = EnterAnim::new(EnterKind::Push, 10.0, 80.0);
        assert_eq!(push.progress(9.0), 0.0);
        assert_eq!(push.progress(10.0), 0.0);
        assert_eq!(push.alpha(10.1), 1.0);
        assert_eq!(push.horizontal_shift(10.1), 0.0);
        assert_eq!(push.progress(12.0), 1.0);

        let send = EnterAnim::new(EnterKind::SendOut, 10.0, 80.0);
        assert_eq!(send.progress(10.0), 0.0);
        assert_eq!(send.alpha(10.0), 0.0);
        assert!(send.alpha(10.3) > 0.0 && send.alpha(10.3) < 1.0);
        assert!((send.alpha(10.5) - 1.0).abs() < 1e-4);
        assert!(send.horizontal_shift(10.0) > 0.0);
        assert_eq!(send.horizontal_shift(10.5), 0.0);
    }

    #[test]
    fn dust_wave_runs_from_outgoing_side_towards_incoming_side() {
        assert_eq!(dust_direction(true), 1.0);
        assert_eq!(dust_direction(false), -1.0);
        // 出站：最右列掩码 order=15 最后离开；入站：最左列掩码 order=15 最后离开。
        assert_eq!(wave_order(0, 1.0), 0);
        assert_eq!(wave_order(15, 1.0), 15);
        assert_eq!(wave_order(15, -1.0), 0);
        assert_eq!(wave_order(0, -1.0), 15);
        let seed = 0x1234_5678_9ABC_DEF0;
        let first = layer_motion(seed, 0);
        let last = layer_motion(seed, 15);
        assert!(first.delay < last.delay);
        assert!(last.delay < DUST_SWEEP_SECS);
        assert!(first.duration >= DUST_LAYER_SECS * 0.8);
        assert!(first.duration <= DUST_LAYER_SECS * DUST_STRETCH_MAX);
        assert!(DUST_MAX_AGE_SECS > 0.9 && DUST_MAX_AGE_SECS < 1.0);
    }

    #[test]
    fn ghost_fades_out_before_particles_finish() {
        assert_eq!(ghost_alpha(0.0), 1.0);
        assert!(ghost_alpha(0.25) < 1.0);
        assert_eq!(ghost_alpha(DUST_SWEEP_SECS * 1.55), 0.0);
        assert_eq!(ghost_alpha(2.0), 0.0);
    }
}
