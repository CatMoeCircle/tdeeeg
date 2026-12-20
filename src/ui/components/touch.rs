//! 触摸 / 触控笔长按 → 右键菜单的合成层。
//!
//! 触屏长按应当弹出与桌面一致的右键菜单。egui 0.37 自带的
//! 「长按 = secondary click」只对带 `Sense::click()` 的响应生效：消息区整行命中层是
//! `Sense::hover()`，还有几处直接读 `input.pointer.secondary_clicked()`（原始指针状态，
//! 永远不会包含长按），触控长按于是在这些位置上完全没有反应。
//!
//! 这里维护一份按 `(Id, 按下序号)` 记账的长按状态机，对任意 `Response` 都能用：
//! 起点必须落在响应矩形内、按住超过 `LONG_PRESS_SECS`、位移不超过
//! `LONG_PRESS_MOVE_TOL`、期间没有抬起；同一次按下只返回一次位置。
//!
//! 触发时机还要等 egui 的点击窗口结束（`InputOptions::max_click_duration`，默认 0.8s）：
//! 若 0.5s 就弹菜单，手指在 0.5~0.8s 之间松开时 egui 仍会把这次按压算成左键点击，
//! 于是「长按弹菜单」会和左键动作同时触发（打开会话 / 打开媒体 / 发送消息）。
//! 手指已经移出 6pt 点击容差时，点击本身就不会成立，这时按 500ms 立即触发。
//!
//! 只认触摸/触控笔：`InputState::any_touches()` 只在手指/笔按在屏幕上时为真，
//! 鼠标（含鼠标左键按住）与触控板不会进入状态机，桌面行为保持原样。

use std::collections::HashMap;
use std::time::Duration;

use eframe::egui::{Context, Event, Id, LayerId, Pos2, Rect, Response};

/// 触发长按所需的最短按住时长（秒），保持一致。
pub const LONG_PRESS_SECS: f64 = 0.5;
/// 按住期间允许的最大位移（逻辑像素）。超过即视为拖动/滚动，不再触发长按。
pub const LONG_PRESS_MOVE_TOL: f32 = 8.0;

/// 长按状态机在 egui 数据槽里的 id。
const TRACKER_ID: &str = "tdeeeg_long_press";

/// 一帧的指针采样。抽成纯数据，单测可以直接构造，不依赖 egui 上下文。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerSample {
    /// 当前帧时间（秒），对应`InputState::time`。
    pub now: f64,
    /// 本帧是否有手指/触控笔按在屏幕上（`InputState::any_touches`）。
    pub touch: bool,
    /// 主键是否处于按下状态。
    pub down: bool,
    /// 这次按下是否仍可能被 egui 判成左键点击（`pointer.could_any_button_be_click()`）。
    pub click_possible: bool,
    /// egui 的点击判定窗口（`InputOptions::max_click_duration`，默认 0.8 秒）。
    pub click_window: f64,
    /// 这次按下的起始时刻（egui 的 `pointer.press_start_time()`）。
    pub start_time: Option<f64>,
    /// 这次按下的起点（egui 的 `pointer.press_origin()`）。
    pub origin: Option<Pos2>,
    /// 当前指针位置。
    pub position: Option<Pos2>,
}

/// 一次按下的记账。`fired` 保证同一次长按只触发一次。
#[derive(Clone, Copy, Debug)]
struct Press {
    origin: Pos2,
    fired: bool,
    cancelled: bool,
}

/// 一帧的判定结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LongPressStep {
    /// 未按下 / 不是触摸 / 起点不在该响应上。
    Idle,
    /// 仍在计时，附带距离触发还剩的秒数（用来 request_repaint_after）。
    Pending(f64),
    /// 本次按下已满足长按条件，返回按下位置。
    Fired(Pos2),
}

/// 按 `(Id, 按下序号)` 记账的长按状态机（纯逻辑，可单测）。
#[derive(Clone, Debug, Default)]
pub struct LongPressTracker {
    /// 当前这次按压的起始时刻。变化即视为新的一次按下（按下序号）。
    episode: Option<f64>,
    presses: HashMap<Id, Press>,
}

impl LongPressTracker {
    /// 推进一帧。`on_response` 表示这次按下的起点是否落在该响应内。
    pub fn update(&mut self, id: Id, sample: &PointerSample, on_response: bool) -> LongPressStep {
        // 松开、非触摸（鼠标/触控板）、或按在别的控件上：清掉该响应的账。
        // 鼠标左键长按永远不会变成右键菜单；松手后状态立刻重置，下一次按下重新计时。
        if !sample.touch || !sample.down || !on_response {
            if !sample.down {
                self.presses.clear();
                self.episode = None;
            } else {
                self.presses.remove(&id);
            }
            return LongPressStep::Idle;
        }
        let (Some(start), Some(origin), Some(position)) =
            (sample.start_time, sample.origin, sample.position)
        else {
            return LongPressStep::Idle;
        };
        // 新的按下序号：同一时刻只可能有一次按压，清掉上一次按下留下的残账。
        if self.episode != Some(start) {
            self.presses.clear();
            self.episode = Some(start);
        }
        let press = self.presses.entry(id).or_insert(Press {
            origin,
            fired: false,
            cancelled: false,
        });
        if press.fired {
            return LongPressStep::Idle;
        }
        // 位移超出容忍范围（手指滚列表、拖动）：这次按下作废，回到起点也不再触发。
        if !press.cancelled && press.origin.distance(position) > LONG_PRESS_MOVE_TOL {
            press.cancelled = true;
        }
        if press.cancelled {
            return LongPressStep::Idle;
        }
        let held = (sample.now - start).max(0.0);
        // 还可能是左键点击时多等一个点击窗口：0.5s 就弹菜单的话，0.5~0.8s 之间松手
        // 会被 egui 当成左键点击，长按菜单和左键动作就会同时触发。
        let fire_at = if sample.click_possible {
            LONG_PRESS_SECS.max(sample.click_window)
        } else {
            LONG_PRESS_SECS
        };
        if held >= fire_at {
            press.fired = true;
            return LongPressStep::Fired(press.origin);
        }
        LongPressStep::Pending(fire_at - held)
    }
}

/// 读取当前帧的指针状态。
fn read_sample(ctx: &Context) -> PointerSample {
    // 点击窗口由 egui 的输入选项决定（默认 0.8s）；先读出来再进 input 闭包，避免嵌套读锁。
    let click_window = ctx.options(|options| options.input_options.max_click_duration);
    ctx.input(|input| PointerSample {
        now: input.time,
        // 只认真实的触摸事件；鼠标 / 触控板不会让 any_touches() 为真。
        touch: input.any_touches(),
        down: input.pointer.any_down(),
        click_possible: input.pointer.could_any_button_be_click(),
        click_window,
        start_time: input.pointer.press_start_time(),
        origin: input.pointer.press_origin(),
        position: input
            .pointer
            .interact_pos()
            .or_else(|| input.pointer.latest_pos()),
    })
}

/// 推进该响应在本帧的长按状态。
fn step(ctx: &Context, id: Id, sample: &PointerSample, on_response: bool) -> LongPressStep {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<LongPressTracker>(Id::unique(TRACKER_ID))
            .update(id, sample, on_response)
    })
}

/// 按下点是否被盖在本控件之上的可点击控件接管。
///
/// 长按状态机只看起点是否落在响应矩形里：导航键、输入框吞点击底带这些后画的
/// `Sense::click()` 控件盖在列表行 / 正文之上时，手指按在它们上面仍会被背后
/// 的长按当成自己的，于是右击菜单 / 文本选词「透过」浮层弹出来。
///
/// egui 在每帧开头算好 `InteractionSnapshot::contains_pointer`：所有矩形覆盖指针的
/// 控件都在里面（不像 `hovered` 在按住期间会被收窄成唯一的拖拽控件）。这里从中找
/// click-sensitive 的控件。`target` 为自己的响应时，还必须确认这个控件画在 target
/// 之上；不能只比较矩形包含关系——底部导航项和会话行往往只是部分重叠（长按点落在
/// 两者交集里，但导航项的下半截超出该行的 interact_rect），按包含判断会把真正压在
/// 上面的导航项漏掉，导航项自己的长按也仍会被下面的行误伤。绘制顺序取 egui 自己的
/// 上一帧命中数据 `interactive_rects_last_pass`（后者在上），不猜矩形大小。
/// 鼠标分支不走这里（桌面行为保持原样）。
pub fn click_widget_owns_press(ctx: &Context, pos: Pos2, target: Option<Id>) -> bool {
    // interaction_snapshot 内部持有 ctx 写锁：先把 id 取出来再 read_response，避免嵌套锁。
    let under_pointer: Vec<Id> =
        ctx.interaction_snapshot(|snapshot| snapshot.contains_pointer.iter().copied().collect());
    let target_rect = target.and_then(|id| ctx.read_response(id).map(|resp| resp.interact_rect));
    // 上一帧的可交互矩形按绘制顺序（top 在最后）。其中也含 drag-only 控件，但只用
    // 它比较两个 click 控件的先后，不影响相对顺序。
    let drawn = if target.is_some() {
        ctx.interactive_rects_last_pass()
    } else {
        Vec::new()
    };
    let target_rank = target_rect.and_then(|rect| drawn.iter().rposition(|r| *r == rect));
    under_pointer.into_iter().any(|id| {
        if target == Some(id) {
            return false;
        }
        let Some(resp) = ctx.read_response(id) else {
            return false;
        };
        if !resp.enabled() || !resp.sense.senses_click() || !resp.interact_rect.contains(pos) {
            return false;
        }
        let Some(target_rank) = target_rank else {
            // 无 target（正文选词）或 target 不走交互矩形（hover-only）：保持旧的回退。
            return target_rect.is_none_or(|target| target.contains_rect(resp.interact_rect));
        };
        drawn
            .iter()
            .rposition(|r| *r == resp.interact_rect)
            .is_some_and(|rank| rank > target_rank)
    })
}

/// 触摸/触控笔长按（约 500ms，移动容忍 ~8pt）是否在本次响应上成立。
///
/// 结果按 `(Id, 按下序号)` 记忆，保证同一次长按只触发一次；触发时返回按下位置
/// （可直接交给 `ContextMenu::open_at`）。鼠标左键按住不会触发。
pub fn long_press(ctx: &Context, resp: &Response) -> Option<Pos2> {
    if !resp.enabled() {
        return None;
    }
    let sample = read_sample(ctx);
    // 鼠标/触控板（没有触摸事件）：完全不进入状态机，桌面路径保持原样，
    // 也避免每帧对每个控件都写一次 ctx.data。
    if !sample.touch || !sample.down {
        return None;
    }
    // 起点必须落在响应上：手指按在别处再滑进来不算。
    // 起点若被盖在上面的可点击控件（导航键 / 输入框吞点击底带等）接管，背后列表行
    // 的长按不成立，否则会出现「透过」浮层弹菜单。
    let on_response = sample.origin.is_some_and(|origin| {
        resp.rect.contains(origin) && !click_widget_owns_press(ctx, origin, Some(resp.id))
    });
    match step(ctx, resp.id, &sample, on_response) {
        LongPressStep::Fired(origin) => Some(origin),
        LongPressStep::Pending(remaining) => {
            // 到点必须有帧来判定：没有这行，静止按住时界面不会自己醒过来。
            ctx.request_repaint_after(Duration::from_secs_f64(remaining.max(0.0)));
            None
        }
        LongPressStep::Idle => None,
    }
}

/// 鼠标右键 或 触摸长按 → 右键菜单位置（None = 不弹）。
///
/// 鼠标分支保持原样：只有 `secondary_clicked()` 为真时返回
/// `interact_pointer_pos()`（取不到位置时调用方保持「不弹」）。
/// 触摸设备上统一走自己的长按状态机——egui 自带的长按也会在 ~0.8s 写进
/// `secondary_clicked()`，两套叠在一起会让已经弹出的菜单在手指还按着时再重开一次。
pub fn secondary_or_long_press(ctx: &Context, resp: &Response) -> Option<Pos2> {
    if !ctx.input(|input| input.any_touches()) && resp.secondary_clicked() {
        return resp.interact_pointer_pos();
    }
    long_press(ctx, resp)
}

/// 本帧是否带着触摸输入（含松手帧：winit 先发 `TouchPhase::End` 再发 `PointerGone`，
/// 松手帧 `any_touches()` 已经变成 false，但事件列表里仍有 Touch 事件）。
pub fn touch_in_frame(ctx: &Context) -> bool {
    ctx.input(|input| {
        input.any_touches()
            || input
                .events
                .iter()
                .any(|event| matches!(event, Event::Touch { .. }))
    })
}

/// 触控轻点（不是长按）：手指在 egui 点击窗口内抬起，且没有可点击子控件消费这次点击。
///
/// 返回抬起位置（供消息右键菜单做锚点）；鼠标左键点击 / 滚轮 / 长按都不返回。
/// 消息行的右键命中层只有 `Sense::hover()`，`Response::clicked()` 永远为假，
/// 所以这里读全局指针的 primary click，再用 `interaction_snapshot().clicked`
/// 排除已经被媒体 / 按钮 / 链接 / 菜单遮罩消费掉的点击。
pub fn tap_in_rect(ctx: &Context, rect: Rect, layer_id: LayerId) -> Option<Pos2> {
    let is_touch_tap = ctx.input(|input| {
        input.pointer.primary_clicked()
            && input
                .events
                .iter()
                .any(|event| matches!(event, Event::Touch { .. }))
    });
    if !is_touch_tap {
        return None;
    }
    let pos = ctx.input(|input| {
        input
            .pointer
            .interact_pos()
            .or_else(|| input.pointer.latest_pos())
    })?;
    if !rect.contains(pos) {
        return None;
    }
    // 可点击子控件（媒体、按钮、链接、菜单外点遮罩…）拿走了这次点击：让它们做自己的事。
    if ctx.interaction_snapshot(|snapshot| snapshot.clicked.is_some()) {
        return None;
    }
    // 被更高的浮层（右键菜单 / 工具栏 / 弹窗）盖住时，不穿透到背后的消息行。
    // 只看 Order：根 Ui 自己所在的 layer 是否登记成 Area 与层 id 是否相同无关紧要。
    if ctx
        .layer_id_at(pos)
        .is_some_and(|top| top != layer_id && top.order > layer_id.order)
    {
        return None;
    }
    Some(pos)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{
        pos2, Event, Modifiers, PointerButton, RawInput, Rect, Sense, TouchDeviceId, TouchId,
        TouchPhase, Vec2,
    };

    fn row() -> Rect {
        Rect::from_min_size(pos2(40.0, 40.0), Vec2::new(240.0, 80.0))
    }

    fn at() -> Pos2 {
        pos2(80.0, 80.0)
    }

    fn touch_sample(now: f64, start: f64) -> PointerSample {
        PointerSample {
            now,
            touch: true,
            down: true,
            click_possible: false,
            click_window: 0.8,
            start_time: Some(start),
            origin: Some(at()),
            position: Some(at()),
        }
    }

    fn released_sample(now: f64) -> PointerSample {
        PointerSample {
            now,
            touch: false,
            down: false,
            click_possible: false,
            click_window: 0.8,
            start_time: None,
            origin: None,
            position: None,
        }
    }

    #[test]
    fn touch_long_press_fires_once_after_threshold() {
        let mut tracker = LongPressTracker::default();
        let id = Id::unique("row");
        assert_eq!(
            tracker.update(id, &touch_sample(0.0, 0.0), true),
            LongPressStep::Pending(LONG_PRESS_SECS)
        );
        assert!(matches!(
            tracker.update(id, &touch_sample(0.3, 0.0), true),
            LongPressStep::Pending(_)
        ));
        assert_eq!(
            tracker.update(id, &touch_sample(0.5, 0.0), true),
            LongPressStep::Fired(at())
        );
        // 同一次按下后续帧不再触发
        assert_eq!(
            tracker.update(id, &touch_sample(0.6, 0.0), true),
            LongPressStep::Idle
        );
        assert_eq!(
            tracker.update(id, &touch_sample(2.0, 0.0), true),
            LongPressStep::Idle
        );
    }

    #[test]
    fn mouse_long_press_never_fires() {
        let mut tracker = LongPressTracker::default();
        let id = Id::unique("row");
        let mouse = PointerSample {
            now: 0.0,
            touch: false,
            down: true,
            click_possible: false,
            click_window: 0.8,
            start_time: Some(0.0),
            origin: Some(at()),
            position: Some(at()),
        };
        assert_eq!(tracker.update(id, &mouse, true), LongPressStep::Idle);
        let later = PointerSample { now: 2.0, ..mouse };
        assert_eq!(tracker.update(id, &later, true), LongPressStep::Idle);
    }

    #[test]
    fn movement_beyond_tolerance_cancels_the_press() {
        let mut tracker = LongPressTracker::default();
        let id = Id::unique("row");
        tracker.update(id, &touch_sample(0.1, 0.0), true);
        // 位移 9pt：超过 8pt 容忍度
        let moved = PointerSample {
            position: Some(pos2(89.0, 80.0)),
            ..touch_sample(0.2, 0.0)
        };
        assert_eq!(tracker.update(id, &moved, true), LongPressStep::Idle);
        // 手指回到起点也不再触发
        assert_eq!(
            tracker.update(id, &touch_sample(0.6, 0.0), true),
            LongPressStep::Idle
        );
    }

    #[test]
    fn press_starting_outside_response_does_not_fire() {
        let mut tracker = LongPressTracker::default();
        let id = Id::unique("row");
        // 起点不在响应上：即使按住 0.6s 也不触发
        assert_eq!(
            tracker.update(id, &touch_sample(0.6, 0.0), false),
            LongPressStep::Idle
        );
    }

    #[test]
    fn still_press_waits_for_egui_click_window() {
        let mut tracker = LongPressTracker::default();
        let id = Id::unique("row");
        // 静止按住：0.5s 时 egui 仍可能判成左键点击，先不触发
        let still = PointerSample {
            click_possible: true,
            ..touch_sample(0.5, 0.0)
        };
        assert!(matches!(
            tracker.update(id, &still, true),
            LongPressStep::Pending(_)
        ));
        // 0.82s：点击窗口（0.8s）已过，立即触发
        assert_eq!(
            tracker.update(id, &touch_sample(0.82, 0.0), true),
            LongPressStep::Fired(at())
        );
    }

    #[test]
    fn release_resets_and_next_press_fires_again() {
        let mut tracker = LongPressTracker::default();
        let id = Id::unique("row");
        assert!(matches!(
            tracker.update(id, &touch_sample(0.2, 0.0), true),
            LongPressStep::Pending(_)
        ));
        // 0.25 秒松手：这次按下作废
        assert_eq!(
            tracker.update(id, &released_sample(0.25), true),
            LongPressStep::Idle
        );
        // 第二次按下（新的按下序号）重新计时并触发
        assert!(matches!(
            tracker.update(id, &touch_sample(0.30, 0.25), true),
            LongPressStep::Pending(_)
        ));
        assert_eq!(
            tracker.update(id, &touch_sample(0.80, 0.25), true),
            LongPressStep::Fired(at())
        );
    }

    fn touch_start(at: Pos2) -> Vec<Event> {
        vec![
            Event::Touch {
                device_id: TouchDeviceId(0),
                id: TouchId(0),
                phase: TouchPhase::Start,
                pos: at,
                force: None,
            },
            Event::PointerMoved(at),
            Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    fn touch_end(at: Pos2) -> Vec<Event> {
        vec![
            Event::Touch {
                device_id: TouchDeviceId(0),
                id: TouchId(0),
                phase: TouchPhase::End,
                pos: at,
                force: None,
            },
            Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
            Event::PointerGone,
        ]
    }

    fn press_start(at: Pos2, button: PointerButton) -> Vec<Event> {
        vec![
            Event::PointerMoved(at),
            Event::PointerButton {
                pos: at,
                button,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    fn press_end(at: Pos2, button: PointerButton) -> Vec<Event> {
        vec![Event::PointerButton {
            pos: at,
            button,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]
    }

    /// 跑一帧真实 egui pass：注册一个带 click sense 的响应，在帧内用真实输入探测。
    /// `combined` 为真时走 `secondary_or_long_press`，否则只测 `long_press`。
    fn drive(
        ctx: &Context,
        time: f64,
        events: Vec<Event>,
        combined: bool,
        out: &mut Vec<Option<Pos2>>,
        clicked: &mut Vec<bool>,
    ) {
        let mut raw = RawInput::default();
        raw.time = Some(time);
        raw.events = events;
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 480.0)));
        let mut output = ctx.run_pass(raw, |ctx| {
            ctx.root_ui(|ui| {
                let resp = ui.interact(row(), Id::unique("touch_row"), Sense::click());
                let probe = if combined {
                    secondary_or_long_press(ctx, &resp)
                } else {
                    long_press(ctx, &resp)
                };
                out.push(probe);
                // 同一帧再次询问：同一次长按只能触发一次
                out.push(if combined {
                    secondary_or_long_press(ctx, &resp)
                } else {
                    long_press(ctx, &resp)
                });
                clicked.push(resp.clicked());
            });
        });
        // 纹理增量必须清掉：epaint 在 Drop 时 debug 断言未处理的 delta。
        output.textures_delta.clear();
    }

    #[test]
    fn real_touch_input_long_press_fires_at_threshold_once() {
        let ctx = Context::default();
        let p = at();
        let mut out = Vec::new();
        let mut clicked = Vec::new();
        // 先注册一帧控件矩形：egui 的点击命中用上一帧的控件，否则松手时根本没有 potential_click_id
        drive(
            &ctx,
            0.0,
            vec![Event::PointerMoved(p)],
            false,
            &mut out,
            &mut clicked,
        );
        drive(&ctx, 0.01, touch_start(p), false, &mut out, &mut clicked);
        drive(&ctx, 0.2, Vec::new(), false, &mut out, &mut clicked);
        drive(&ctx, 0.4, Vec::new(), false, &mut out, &mut clicked);
        // 0.55s：还在 egui 的点击窗口内（默认 0.8s），不能弹菜单，否则松手会同时被算成左键
        drive(&ctx, 0.55, Vec::new(), false, &mut out, &mut clicked);
        assert_eq!(out[8], None);
        assert_eq!(out[9], None);
        // 0.82s：点击窗口结束，第一次返回按下位置，同帧第二次必须为 None
        drive(&ctx, 0.82, Vec::new(), false, &mut out, &mut clicked);
        assert_eq!(out[10], Some(p));
        assert_eq!(out[11], None);
        // 松手帧不再触发，也不应该有左键点击（egui 自己的长按已经清掉 potential_click_id）
        drive(&ctx, 0.9, touch_end(p), false, &mut out, &mut clicked);
        assert_eq!(out[12], None);
        assert_eq!(out[13], None);
        assert_eq!(clicked.last(), Some(&false));
    }

    #[test]
    fn real_touch_early_release_does_not_fire() {
        let ctx = Context::default();
        let p = at();
        let mut out = Vec::new();
        let mut clicked = Vec::new();
        // 同样先注册控件矩形，保证这次短按真的会被 egui 判成一次点击
        drive(
            &ctx,
            0.0,
            vec![Event::PointerMoved(p)],
            false,
            &mut out,
            &mut clicked,
        );
        drive(&ctx, 0.01, touch_start(p), false, &mut out, &mut clicked);
        drive(&ctx, 0.2, touch_end(p), false, &mut out, &mut clicked);
        assert_eq!(out[4], None);
        assert_eq!(out[5], None);
        // 短按本身仍应是一次普通左键点击（长按层不能影响轻触）
        assert_eq!(clicked.last(), Some(&true));
    }

    #[test]
    fn mouse_right_click_still_opens_menu() {
        let ctx = Context::default();
        let p = at();
        let mut out = Vec::new();
        let mut clicked = Vec::new();
        // 先把响应注册一帧（命中测试用上一帧的控件矩形）
        drive(
            &ctx,
            0.0,
            vec![Event::PointerMoved(p)],
            true,
            &mut out,
            &mut clicked,
        );
        drive(
            &ctx,
            0.1,
            press_start(p, PointerButton::Secondary),
            true,
            &mut out,
            &mut clicked,
        );
        drive(
            &ctx,
            0.15,
            press_end(p, PointerButton::Secondary),
            true,
            &mut out,
            &mut clicked,
        );
        assert_eq!(out[4], Some(p));
    }

    #[test]
    fn mouse_left_hold_is_not_a_context_menu() {
        let ctx = Context::default();
        let p = at();
        let mut out = Vec::new();
        let mut clicked = Vec::new();
        drive(
            &ctx,
            0.0,
            press_start(p, PointerButton::Primary),
            true,
            &mut out,
            &mut clicked,
        );
        drive(&ctx, 0.6, Vec::new(), true, &mut out, &mut clicked);
        drive(&ctx, 1.2, Vec::new(), true, &mut out, &mut clicked);
        assert_eq!(out[2], None);
        assert_eq!(out[4], None);
        drive(
            &ctx,
            1.25,
            press_end(p, PointerButton::Primary),
            true,
            &mut out,
            &mut clicked,
        );
        assert_eq!(out[6], None);
    }

    /// 对话列表仍走 `secondary_or_long_press`：触摸长按必须继续弹菜单。
    #[test]
    fn combined_touch_long_press_still_fires_for_chat_list() {
        let ctx = Context::default();
        let p = at();
        let mut out = Vec::new();
        let mut clicked = Vec::new();
        drive(
            &ctx,
            0.0,
            vec![Event::PointerMoved(p)],
            true,
            &mut out,
            &mut clicked,
        );
        drive(&ctx, 0.01, touch_start(p), true, &mut out, &mut clicked);
        drive(&ctx, 0.82, Vec::new(), true, &mut out, &mut clicked);
        assert_eq!(out[4], Some(p), "触摸长按应触发对话列表菜单");
        assert_eq!(out[5], None, "同一次长按只触发一次");
    }

    #[test]
    fn touch_tap_on_hover_only_row_is_reported_once() {
        let ctx = Context::default();
        let p = at();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 480.0));
        let run = |time: f64, events: Vec<Event>, child: bool| -> Option<Pos2> {
            let mut raw = RawInput::default();
            raw.time = Some(time);
            raw.events = events;
            raw.screen_rect = Some(screen);
            let mut found = None;
            let mut output = ctx.run_pass(raw, |ctx| {
                ctx.root_ui(|ui| {
                    let resp = ui.interact(row(), Id::unique("touch_hover_row"), Sense::hover());
                    if child {
                        let child_rect = Rect::from_center_size(p, Vec2::splat(20.0));
                        ui.interact(
                            child_rect,
                            Id::unique("touch_child_click"),
                            Sense::click(),
                        );
                    }
                    found = tap_in_rect(ctx, resp.rect, resp.layer_id);
                });
            });
            output.textures_delta.clear();
            found
        };
        // 先注册控件矩形（命中测试用上一帧的控件）。
        assert_eq!(run(0.0, vec![Event::PointerMoved(p)], false), None);
        // 按下帧不算轻点。
        assert_eq!(run(0.1, touch_start(p), false), None);
        // 松手帧（Touch End + 左键 release + PointerGone）：hover-only 的行也能收到轻点。
        assert_eq!(run(0.2, touch_end(p), false), Some(p));
        // 可点击子控件消费了这次点击：消息行不重复弹菜单。
        assert_eq!(run(0.3, vec![Event::PointerMoved(p)], true), None);
        assert_eq!(run(0.4, touch_start(p), true), None);
        assert_eq!(run(0.5, touch_end(p), true), None);
        // 鼠标左键（没有 Touch 事件）不算触控轻点。
        assert_eq!(run(0.6, vec![Event::PointerMoved(p)], false), None);
        assert_eq!(run(0.7, press_start(p, PointerButton::Primary), false), None);
        assert_eq!(run(0.8, press_end(p, PointerButton::Primary), false), None);
    }
}
