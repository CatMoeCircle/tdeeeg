//! 钱包卡钻石的交互状态机：自转 + 拖拽旋转 + 按住放大（实时 3D）。
//!
//! 源自 Telegram
//! Desktop 的 Scene3DRenderer 弹簧 / 过冲模型）：
//!
//! - 自转：yaw 以 360° / 10.54018445322793s 线性推进，出现后先正对停留 0.22 s（淡入时长）；
//! - 拖拽：yaw += dx * 0.8°、raw pitch += dy * 0.15°；pitch 读取时用
//!   limit * tanh(raw / limit) 软限位（limit 90°），永远逼近但不到达；
//! - 松手：沿 tension=2 的过冲曲线在 0.6 s 内回到按下瞬间的姿态（不跳变）；
//! - 按住：按住即放大到 3×（松开恢复），pressStiffness=300 / pressDampingRatio=0.55 的欠阻尼弹簧，
//!   放大后仍可拖拽、仍自转。
//!
//! 状态只存在本模块的 thread_local 里（页面内状态，不是持久化设置；刷新 / 切页重置可接受）。
//!
//! 调试钩子（截图验收用，启动时读一次环境变量）：
//! - TD_DIAMOND_STATE=spin|drag|zoom：spin 正常自转；drag 固定 yaw=35 / pitch=-18；
//!   zoom 强制放大态；
//! - TD_DIAMOND_PALETTE=blue|ice|cool：配色，默认 ice（钱包卡用 Ice）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

use eframe::egui::{self, Rect, Sense, Ui, Vec2};

use crate::ui::components::diamond::{self, DiamondForm};
use crate::ui::components::diamond_gl::{self, DrawParams};

/// 钻石统一不透明度：走 copy pass 的 uniform（预乘 alpha 合成），能透出卡面蓝色背景。
pub const ALPHA: f32 = 0.90;
/// 自转一圈的秒数。
const SECONDS_PER_TURN: f32 = 10.54018445322793;
/// 出场先正对停留（等于淡入时长）。
const SPIN_START_DELAY: f32 = 0.22;
/// 淡入时长（秒）。
const FADE_SECONDS: f32 = 0.22;
/// 单帧 delta 上限：卡顿后不跳姿态。
const MAX_STEP: f32 = 0.1;
/// 拖拽灵敏度（每逻辑像素的度数）。
const DRAG_YAW_PER_PIXEL: f32 = 0.8;
const DRAG_PITCH_PER_PIXEL: f32 = 0.15;
/// pitch 软限位（度）。
const PITCH_SOFT_LIMIT: f32 = 90.0;
/// 松手回位时长（秒）。
const SETTLE_SECONDS: f32 = 0.6;
/// 点击放大倍数（转账卡片会覆盖成 2.2）。
const PRESS_SCALE: f32 = 3.0;

/// 单颗钻石的绘制选项。
#[derive(Clone, Copy)]
pub struct Options {
    /// 配色：0 蓝 / 1 Ice / 2 Cool。
    pub palette: u8,
    /// 按住是否放大（聊天转账卡片开、交易详情弹窗关）。
    pub press_zoom: bool,
    /// 按住时的放大倍数。
    pub press_scale: f32,
    /// 是否自转。
    pub spin: bool,
    /// 实例 id：每颗石头独立保存姿态 / 拖拽 / 弹簧状态。
    pub id: egui::Id,
    /// 是否应用 TD_DIAMOND_STATE 调试钩子（只有钱包卡需要，截图验收用）。
    pub debug: bool,
}
/// 按压缩放弹簧参数（37 ms 周期对应damping 0.55）。
const PRESS_STIFFNESS: f32 = 300.0;
const PRESS_DAMPING_RATIO: f32 = 0.55;

/// 调试状态（启动时读环境变量，进程内只读一次）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum DebugState {
    Spin,
    Drag,
    Zoom,
}

struct DebugConfig {
    state: DebugState,
    /// 配色索引：0 蓝 / 1 Ice / 2 Cool。
    palette: u8,
}

fn debug_config() -> &'static DebugConfig {
    static CONFIG: OnceLock<DebugConfig> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let state = match std::env::var("TD_DIAMOND_STATE")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "drag" => DebugState::Drag,
            "zoom" => DebugState::Zoom,
            _ => DebugState::Spin,
        };
        let palette = match std::env::var("TD_DIAMOND_PALETTE")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "blue" => 0,
            "cool" => 2,
            _ => 1,
        };
        DebugConfig { state, palette }
    })
}

/// 与 Composition spring 同形状的阻尼弹簧：欠阻尼，会过冲回振。
struct Spring {
    velocity: f32,
    target: f32,
    value: f32,
    stiffness: f32,
    damping_ratio: f32,
}

impl Spring {
    fn new(stiffness: f32, damping_ratio: f32, value: f32) -> Self {
        Self {
            velocity: 0.0,
            target: value,
            value,
            stiffness,
            damping_ratio,
        }
    }

    fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    fn advance(&mut self, delta: f32) -> f32 {
        let step = delta.clamp(0.0, 0.1);
        // 细分积分步长，长帧不会把数值积分炸掉
        let iterations = ((step / (1.0 / 240.0)).ceil() as i32).max(1);
        let dt = step / iterations as f32;
        for _ in 0..iterations {
            let damping = 2.0 * self.damping_ratio * self.stiffness.sqrt();
            let acceleration =
                -self.stiffness * (self.value - self.target) - damping * self.velocity;
            self.velocity += acceleration * dt;
            self.value += self.velocity * dt;
        }
        self.value
    }
}

/// 把倾角压向一个永远到不了的限位。
fn soft_limit(degrees: f32, limit: f32) -> f32 {
    if limit <= 0.0 {
        return degrees;
    }
    limit * (degrees / limit).tanh()
}

/// 同一个角按「相对静止位」测量；松手时走最短路径回去。
fn signed(degrees: f32) -> f32 {
    (degrees + 180.0).rem_euclid(360.0) - 180.0
}

/// tension=2 的过冲曲线。
fn overshoot(t: f32) -> f32 {
    let tension = 2.0;
    let p = t - 1.0;
    p * p * ((tension + 1.0) * p + tension) + 1.0
}

/// 钻石姿态模型。
struct DiamondMotion {
    yaw: f32,
    raw_pitch: f32,
    pitch: f32,
    time: f32,
    yaw_per_second: f32,
    spinning: bool,
    dragging: bool,
    press_scale: f32,

    was_dragging: bool,
    pressed_yaw: f32,
    pressed_pitch: f32,
    settle_yaw: f32,
    settle_pitch: f32,
    /// -1 表示没有回位在进行。
    settle: f32,
    drag_yaw: f32,
    drag_pitch: f32,
    pressed: bool,
    press_spring: Spring,
    /// 按压缩放目标（默认 3.0；聊天转账卡片 2.2）。
    press_scale_target: f32,
}

impl DiamondMotion {
    fn new() -> Self {
        Self {
            yaw: 0.0,
            raw_pitch: 0.0,
            pitch: 0.0,
            time: 0.0,
            yaw_per_second: 0.0,
            spinning: true,
            dragging: false,
            press_scale: 1.0,
            was_dragging: false,
            pressed_yaw: 0.0,
            pressed_pitch: 0.0,
            settle_yaw: 0.0,
            settle_pitch: 0.0,
            settle: -1.0,
            drag_yaw: 0.0,
            drag_pitch: 0.0,
            pressed: false,
            press_spring: Spring::new(PRESS_STIFFNESS, PRESS_DAMPING_RATIO, 1.0),
            press_scale_target: PRESS_SCALE,
        }
    }

    fn set_pressed(&mut self, pressed: bool) {
        if self.pressed == pressed {
            return;
        }
        self.pressed = pressed;
        self.press_spring.set_target(if pressed {
            self.press_scale_target
        } else {
            1.0
        });
    }

    /// 调试用：直接钉到放大态（跳过弹簧动画，截图更确定）。
    fn force_pressed(&mut self) {
        self.pressed = true;
        self.press_spring.value = self.press_scale_target;
        self.press_spring.set_target(self.press_scale_target);
        self.press_scale = self.press_scale_target;
    }

    /// 调试用：固定姿态（不自转、不响应拖拽）。
    fn pin(&mut self, yaw_deg: f32, pitch_deg: f32) {
        self.spinning = false;
        self.dragging = false;
        self.settle = -1.0;
        self.drag_yaw = 0.0;
        self.drag_pitch = 0.0;
        self.yaw = yaw_deg.rem_euclid(360.0);
        self.raw_pitch = pitch_deg;
        self.pitch = soft_limit(pitch_deg, PITCH_SOFT_LIMIT);
    }

    fn begin_drag(&mut self) {
        self.dragging = true;
    }

    fn drag(&mut self, dx: f32, dy: f32) {
        self.drag_yaw += dx * DRAG_YAW_PER_PIXEL;
        self.drag_pitch += dy * DRAG_PITCH_PER_PIXEL;
    }

    fn end_drag(&mut self) {
        self.dragging = false;
    }

    /// 推进一帧姿态；每帧调用一次。
    fn advance(&mut self, delta: f32) {
        let step = delta.clamp(0.0, MAX_STEP);
        self.time += step;
        self.press_scale = self.press_spring.advance(delta);

        let mut turned = 0.0;
        let held = self.time < SPIN_START_DELAY;
        let settling = self.settle >= 0.0;

        if self.spinning && !self.dragging && !settling && !held {
            turned += (360.0 / SECONDS_PER_TURN) * step;
        }

        turned += self.drag_yaw;
        self.drag_yaw = 0.0;

        self.yaw += turned;

        // pitch 原始值不夹，只在读取时压缩：阻力体现在石头的反应而不是指针的输入
        self.raw_pitch += self.drag_pitch;
        self.drag_pitch = 0.0;
        self.pitch = soft_limit(self.raw_pitch, PITCH_SOFT_LIMIT);

        // 收在一圈内，免得样条采样漂出表的范围
        self.yaw = self.yaw.rem_euclid(360.0);
        self.yaw_per_second = if step > 0.0 { turned / step } else { 0.0 };
    }

    /// 处理按下 / 松手的边沿，再推进一帧。指针在两帧之间移动时边沿也只被看到一次。
    fn move_by(&mut self, delta: f32) {
        let dragging = self.dragging;

        if !self.was_dragging && dragging && self.settle < 0.0 {
            // 只在没有回弹在跑时记录：打断回弹的按下继承当下的姿态
            self.pressed_yaw = self.yaw;
            self.pressed_pitch = self.raw_pitch;
        } else if self.was_dragging && !dragging && SETTLE_SECONDS > 0.0 {
            // 松手回到按下那一刻的姿态，而不是回零
            self.settle_yaw = signed(self.yaw - self.pressed_yaw);
            self.settle_pitch = self.raw_pitch - self.pressed_pitch;
            self.settle = 0.0;
        }

        if dragging {
            self.settle = -1.0;
        }

        self.was_dragging = dragging;

        self.advance(delta);

        if self.settle >= 0.0 {
            let before = self.yaw;

            self.settle += delta / SETTLE_SECONDS;
            let remaining = if self.settle >= 1.0 {
                0.0
            } else {
                1.0 - overshoot(self.settle)
            };

            // 两个角按同一个余量回位，石头沿被拖出去的那条弧回来
            self.yaw = self.pressed_yaw + self.settle_yaw * remaining;
            self.raw_pitch = self.pressed_pitch + self.settle_pitch * remaining;
            self.pitch = soft_limit(self.raw_pitch, PITCH_SOFT_LIMIT);

            self.yaw_per_second = if self.time > 0.0 {
                signed(self.yaw - before) / delta.max(1e-6)
            } else {
                0.0
            };

            if self.settle >= 1.0 {
                self.settle = -1.0;
            }
        }
    }
}

/// 页面内的交互状态（thread_local，切页 / 刷新重置可接受）。
struct ViewState {
    motion: DiamondMotion,
    last_time: Option<f64>,
    fade: f32,
}

impl ViewState {
    fn new(debug: &DebugConfig, opts: &Options) -> Self {
        let mut motion = DiamondMotion::new();
        motion.press_scale_target = opts.press_scale;
        motion.spinning = opts.spin;
        if opts.debug {
            match debug.state {
                DebugState::Spin => {}
                DebugState::Drag => motion.pin(35.0, -18.0),
                DebugState::Zoom => motion.force_pressed(),
            }
        }
        Self {
            motion,
            last_time: None,
            fade: 0.0,
        }
    }
}

thread_local! {
    /// 每颗钻石独立一份姿态：消息列表里可能同时有多张转账卡片，不能共用一颗石头的旋转状态。
    static STATES: RefCell<HashMap<egui::Id, ViewState>> = RefCell::new(HashMap::new());
}

/// 一帧的姿态快照（从 thread_local 里取出来后再绘制，避免借用冲突）。
struct Pose {
    yaw: f32,
    pitch: f32,
    time: f32,
    press_scale: f32,
    fade: f32,
}

/// 在钱包卡上画一颗可交互的实时 3D 钻石（默认：Ice、3× 按压放大、自转）。
///
/// base_rect 是钻石的静止显示矩形（设计坐标换算后）；card_rect 用于把放大态夹在卡面内。
/// 内部按每帧自转 / 拖拽推进姿态，并通过 diamond_gl 的 paint callback 渲染；
/// GL 不可用时回退到静态烘焙贴图。
pub fn show(ui: &mut Ui, base_rect: Rect, card_rect: Rect) {
    let debug = debug_config();
    show_opts(
        ui,
        base_rect,
        card_rect,
        Options {
            palette: debug.palette,
            press_zoom: true,
            press_scale: PRESS_SCALE,
            spin: true,
            id: egui::Id::unique("gram_wallet_diamond"),
            debug: true,
        },
    );
}

/// 同 [show]，但配色 / 按压倍数 / 是否自转 / 状态 id 由调用方指定。
///
/// 消息区里可能同时存在多张转账卡片：每张卡片必须用独立 id，否则会共用同一份
/// 旋转 / 拖拽状态。不可见的卡片直接跳过，避免离屏卡片持续请求重绘。
pub fn show_opts(ui: &mut Ui, base_rect: Rect, card_rect: Rect, opts: Options) {
    if !ui.is_rect_visible(base_rect.expand(8.0)) {
        return;
    }
    let debug = debug_config();
    let now = ui.input(|i| i.time);

    // 两条渲染路径的“宝石可见尺寸”必须一致：
    // - 静态贴图是按宝石 bbox 裁过的，base_rect 就是宝石本身；
    // - GL 路径是方形画布，宝石只占画布宽约 65.6%、中心略偏下（取自带烘焙数据实际）。
    // 这里把 GL 画布换算出来，并让交互区域跟着走。
    let gl_ready = diamond_gl::available();
    let gl_base = gl_canvas_rect(base_rect);
    let interact_base = if gl_ready { gl_base } else { base_rect };

    let pose = STATES.with(|slot| {
        let mut slot = slot.borrow_mut();
        let state = slot
            .entry(opts.id)
            .or_insert_with(|| ViewState::new(debug, &opts));

        let dt = match state.last_time {
            Some(last) => ((now - last) as f32).clamp(0.0, MAX_STEP),
            None => 1.0 / 60.0,
        };
        state.last_time = Some(now);
        state.fade = (state.fade + dt / FADE_SECONDS).min(1.0);

        let motion = &mut state.motion;

        // 交互矩形跟随按压缩放：按住放大后整块大钻石都能拖
        let scale = motion.press_scale.clamp(1.0, 4.0);
        let interact = Rect::from_center_size(interact_base.center(), interact_base.size() * scale)
            .expand(3.0);
        let resp = ui.interact(interact, opts.id.with("interact"), Sense::click_and_drag());
        if resp.hovered() || resp.dragged() {
            let held = resp.is_pointer_button_down_on();
            ui.ctx().set_cursor_icon(if resp.dragged() || held {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
        // 按住就放大（松开恢复），按住期间可拖拽旋转 —— 不是“点击切换放大”。
        let held = resp.is_pointer_button_down_on();
        motion.set_pressed(opts.press_zoom && held);
        if resp.drag_started() {
            motion.begin_drag();
        }
        if resp.dragged() {
            let d = resp.drag_delta();
            motion.drag(d.x, d.y);
        }
        if resp.drag_stopped() {
            motion.end_drag();
        }

        if opts.debug {
            match debug.state {
                DebugState::Drag => motion.pin(35.0, -18.0),
                DebugState::Zoom => motion.force_pressed(),
                DebugState::Spin => {}
            }
        }

        motion.move_by(dt);

        Pose {
            yaw: motion.yaw,
            pitch: motion.pitch,
            time: motion.time,
            press_scale: motion.press_scale.clamp(1.0, 4.0),
            fade: state.fade,
        }
    });

    // 持续重绘（约 60 fps）：自转 / 弹簧 / 闪光都靠逐帧推进
    ui.ctx().request_repaint();

    let static_draw = scaled_inside(base_rect, pose.press_scale, card_rect);
    let draw_rect = scaled_inside(gl_base, pose.press_scale, card_rect);

    if gl_ready {
        // GL 路径自己只有钻石本体，底部柔和投影用 egui 画在 callback 之前
        diamond::paint_shadow(ui.painter(), draw_rect);
        let ppp = ui.ctx().pixels_per_point().max(0.01);
        // 放大态用 2×，静止态用 3× 超采样（copy pass 用 3×3 盒式缩回，保边缘抗锯齿）
        let oversample = if pose.press_scale > 1.5 { 2.0 } else { 3.0 };
        let width_px = ((draw_rect.width() * ppp * oversample).round() as i32).clamp(8, 1024);
        let height_px = ((draw_rect.height() * ppp * oversample).round() as i32).clamp(8, 1024);
        diamond_gl::paint(
            ui,
            draw_rect,
            DrawParams {
                width_px,
                height_px,
                yaw_deg: pose.yaw,
                pitch_deg: pose.pitch,
                time: pose.time,
                alpha: ALPHA * pose.fade,
                palette: opts.palette,
            },
        );
    } else {
        let form = match opts.palette {
            0 => DiamondForm::Blue,
            2 => DiamondForm::Cool,
            _ => DiamondForm::Ice,
        };
        let ctx = ui.ctx().clone();
        diamond::paint(ui.painter(), &ctx, form, static_draw);
    }
}

/// GL 方形画布里宝石的可见比例（烘焙数据：504/768）。
const GEM_CANVAS_FILL: f32 = 0.65625;
/// 宝石中心在方形画布里相对中心的下偏移（实际 23.5/768）。
const GEM_CANVAS_OFFSET: f32 = 0.0306;

/// 由“目标宝石宽度”换算出 GL 方形画布矩形：画布略大、中心上移，
/// 使宝石可见部分正好落在 base_rect 上。
fn gl_canvas_rect(base: Rect) -> Rect {
    let side = base.width() / GEM_CANVAS_FILL;
    let center = base.center() - Vec2::new(0.0, GEM_CANVAS_OFFSET * side);
    Rect::from_center_size(center, Vec2::splat(side))
}

/// 按 scale 围绕中心放大，并夹在卡面可见区域内（避免放大后左侧被卡片圆角切掉）。
fn scaled_inside(base: Rect, scale: f32, bounds: Rect) -> Rect {
    let size = base.size() * scale;
    let mut rect = Rect::from_center_size(base.center(), size);
    let margin = 2.0;
    if rect.left() < bounds.left() + margin {
        rect = rect.translate(Vec2::new(bounds.left() + margin - rect.left(), 0.0));
    }
    if rect.right() > bounds.right() - margin {
        rect = rect.translate(Vec2::new(bounds.right() - margin - rect.right(), 0.0));
    }
    if rect.top() < bounds.top() + margin {
        rect = rect.translate(Vec2::new(0.0, bounds.top() + margin - rect.top()));
    }
    if rect.bottom() > bounds.bottom() - margin {
        rect = rect.translate(Vec2::new(0.0, bounds.bottom() - margin - rect.bottom()));
    }
    rect
}
