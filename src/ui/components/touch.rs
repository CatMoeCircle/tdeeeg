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

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use eframe::egui::{Context, Event, Id, LayerId, Pos2, Rect, Response, Sense, Ui};

/// 触发长按所需的最短按住时长（秒），保持一致。
pub const LONG_PRESS_SECS: f64 = 0.5;
/// 按住期间允许的最大位移（逻辑像素）。超过即视为拖动/滚动，不再触发长按。
pub const LONG_PRESS_MOVE_TOL: f32 = 8.0;

/// 长按状态机在 egui 数据槽里的 id。
const TRACKER_ID: &str = "tdeeeg_long_press";

/// 整区命中屏障 / 原始指针目标的绘制顺序在 egui 数据槽里的 id。
const POINTER_SURFACES_ID: &str = "tdeeeg_pointer_surfaces";

/// 本帧需要告诉原始指针判定“谁在上面”的交互面。
///
/// egui 的 click 命中只认上一帧注册的 widget，且 `layer_id_at` 只回答 Area 层；
/// 同层页头带、置顶卡、底栏这些整区阻挡没有自己的层号，只能靠后注册的顺序压住内容。
/// 这里按帧记下它们的绘制顺序与有效矩形（同样是给下一帧命中用），
/// 让实体/右键/长按等原始指针分支只在“确实没有被上层屏障接管”时生效。
#[derive(Clone, Default)]
struct PointerSurfaces {
    frame: u64,
    prev_frame: u64,
    next: u64,
    prev_order: HashMap<Id, u64>,
    prev_barriers: HashSet<Id>,
    prev_rects: HashMap<Id, Rect>,
    prev_layers: HashMap<Id, LayerId>,
    order: HashMap<Id, u64>,
    barriers: HashSet<Id>,
    rects: HashMap<Id, Rect>,
    layers: HashMap<Id, LayerId>,
}

impl PointerSurfaces {
    fn roll(&mut self, frame: u64) {
        if self.frame == frame {
            return;
        }
        self.prev_order = std::mem::take(&mut self.order);
        self.prev_barriers = std::mem::take(&mut self.barriers);
        self.prev_rects = std::mem::take(&mut self.rects);
        self.prev_layers = std::mem::take(&mut self.layers);
        self.prev_frame = self.frame;
        self.frame = frame;
        self.next = 0;
    }

    fn note(&mut self, frame: u64, id: Id, rect: Rect, layer_id: LayerId) {
        self.roll(frame);
        self.next += 1;
        self.order.insert(id, self.next);
        self.rects.insert(id, rect);
        self.layers.insert(id, layer_id);
    }

    fn block(&mut self, frame: u64, id: Id, rect: Rect, layer_id: LayerId) {
        self.note(frame, id, rect, layer_id);
        self.barriers.insert(id);
    }
}

fn surfaces_id() -> Id {
    Id::unique(POINTER_SURFACES_ID)
}

/// 当前判定应参考的“上一帧完整命中面”：读取发生在帧中时取 prev，
/// 若本帧尚未登记过任何目标（状态还停在第 N-1 帧）则取 current。
fn previous_maps(
    surfaces: &PointerSurfaces,
    frame: u64,
) -> Option<(
    &HashMap<Id, u64>,
    &HashSet<Id>,
    &HashMap<Id, Rect>,
    &HashMap<Id, LayerId>,
)> {
    if surfaces.frame == frame {
        (surfaces.prev_frame.saturating_add(1) == frame).then_some((
            &surfaces.prev_order,
            &surfaces.prev_barriers,
            &surfaces.prev_rects,
            &surfaces.prev_layers,
        ))
    } else if surfaces.frame.saturating_add(1) == frame {
        Some((
            &surfaces.order,
            &surfaces.barriers,
            &surfaces.rects,
            &surfaces.layers,
        ))
    } else {
        None
    }
}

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
    /// 本次按压里曾不在目标上（或在屏障下）的目标：同一次按压不再恢复触发。
    rejected: HashSet<Id>,
}

impl LongPressTracker {
    /// 推进一帧。`on_response` 表示这次按下的起点是否落在该响应内。
    pub fn update(&mut self, id: Id, sample: &PointerSample, on_response: bool) -> LongPressStep {
        // 松开 / 非触摸（鼠标、触控板）直接收摊，下一次按下重新计时。
        if !sample.touch || !sample.down {
            if !sample.down {
                self.presses.clear();
                self.rejected.clear();
                self.episode = None;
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
            self.rejected.clear();
            self.episode = Some(start);
        }
        // 起点不在该目标上 / 被上层控件或屏障接管：同一次按压里就算目标随后滑进来
        // 也不能重新入账、更不能按原始按下时间立刻判成长按。
        if !on_response {
            self.presses.remove(&id);
            self.rejected.insert(id);
            return LongPressStep::Idle;
        }
        if self.rejected.contains(&id) {
            return LongPressStep::Idle;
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

/// 上一帧是否有一块位于 `layer_id` 之上（或同层、同层内晚于 `target`）的屏障盖住该点。
///
/// 不同层的屏障只按层序判断：前台弹窗里的滚动区不会被底层页头屏障误挡。
/// 同层屏障按上一帧实际登记顺序判断，屏障自身的子控件（登记在屏障之后）不会被自己的背景挡住；
/// `target = None` 表示该层任意屏障都算盖住（消息行 / 正文选区 / 滚动背景）。
pub fn pointer_blocked_for_layer(
    ctx: &Context,
    pos: Pos2,
    layer_id: LayerId,
    target: Option<Id>,
) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|data| {
        let surfaces = data.get_temp_mut_or_default::<PointerSurfaces>(surfaces_id());
        let Some((order, barriers, rects, layers)) = previous_maps(surfaces, frame) else {
            return false;
        };
        let target_order = target.and_then(|id| order.get(&id).copied());
        if target.is_some() && target_order.is_none() {
            return false;
        }
        barriers.iter().any(|id| {
            if !rects.get(id).is_some_and(|rect| rect.contains(pos)) {
                return false;
            }
            let Some(barrier_layer) = layers.get(id) else {
                return false;
            };
            if *barrier_layer != layer_id {
                return barrier_layer.order > layer_id.order;
            }
            target_order.is_none_or(|target_order| {
                order
                    .get(id)
                    .is_some_and(|barrier_order| *barrier_order > target_order)
            })
        })
    })
}

/// 最近一帧的屏障是否盖住了该原始指针目标（目标层从登记表取；未登记的 target 不拦）。
pub fn pointer_blocked_for(ctx: &Context, pos: Pos2, target: Option<Id>) -> bool {
    if let Some(target_id) = target {
        let frame = ctx.cumulative_frame_nr();
        let layer = ctx.data_mut(|data| {
            let surfaces = data.get_temp_mut_or_default::<PointerSurfaces>(surfaces_id());
            let (_, _, _, layers) = previous_maps(surfaces, frame)?;
            layers.get(&target_id).copied()
        });
        let Some(layer_id) = layer else {
            return false;
        };
        return pointer_blocked_for_layer(ctx, pos, layer_id, Some(target_id));
    }
    let layer_id = ctx.layer_id_at(pos).unwrap_or_else(LayerId::background);
    pointer_blocked_for_layer(ctx, pos, layer_id, None)
}

/// egui 的层归属：目标层确实压在当前指针所在层之下（含同 Order 的其它 Area）。
/// `layer_id_at` 不提供 widget 级信息，这里只用于挡住另一个 Area 层，
/// 同层内联屏障交给 [`pointer_blocked_for`]。
pub fn layer_owns_point(ctx: &Context, pos: Pos2, layer_id: LayerId) -> bool {
    match ctx.layer_id_at(pos) {
        None => true,
        Some(top) => top == layer_id || top.order < layer_id.order,
    }
}

/// 原始指针分支专用的“该点仍属于这个表面”判定：不在上层屏障下面、也没有被更高层 Area 盖住。
pub fn surface_owns_pointer(ctx: &Context, pos: Pos2, zone_id: Id, layer_id: LayerId) -> bool {
    layer_owns_point(ctx, pos, layer_id)
        && !pointer_blocked_for_layer(ctx, pos, layer_id, Some(zone_id))
}

/// 原始点击回退：egui 本帧把点击判给了别的 widget（含同层遮挡者）、或本表面被屏障压住时，
/// 不允许再绕过 `Response::clicked()` 直接执行。
pub fn raw_pointer_available(
    ctx: &Context,
    pos: Pos2,
    target_id: Id,
    zone_id: Id,
    layer_id: LayerId,
) -> bool {
    surface_owns_pointer(ctx, pos, zone_id, layer_id)
        && ctx.interaction_snapshot(|snapshot| {
            snapshot.clicked.is_none_or(|clicked| clicked == target_id)
        })
}

/// 登记一个不注册控件的原始指针命中目标（例如输入条格式菜单热区）。
/// 每帧调用一次，供下一帧判定它相对屏障的绘制顺序。
pub fn note_hit_target(ctx: &Context, id: Id, rect: Rect, layer_id: LayerId) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|data| {
        let surfaces = data.get_temp_mut_or_default::<PointerSurfaces>(surfaces_id());
        surfaces.note(frame, id, rect, layer_id);
    });
}

/// 不可穿透的整区命中面：同时挡点击与触摸拖动（只挡点击时，滚动区仍会接走拖拽）。
/// 必须放在下层内容之后、本区自身可交互子控件之前；id 要跨帧稳定。
pub fn block_rect(ui: &Ui, rect: Rect, id: Id) -> Response {
    // 裸 CLICK | DRAG：不需要键盘焦点，但让 egui 把命中同时判给它而不是背后滚动区。
    let response = ui.interact(rect, id, Sense::CLICK | Sense::DRAG);
    let frame = ui.ctx().cumulative_frame_nr();
    let visible = response.interact_rect;
    ui.ctx().data_mut(|data| {
        let surfaces = data.get_temp_mut_or_default::<PointerSurfaces>(surfaces_id());
        surfaces.block(frame, id, visible, response.layer_id);
    });
    response
}

fn last_pass_rect(ctx: &Context, id: Id) -> Option<Rect> {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|data| {
        let surfaces = data.get_temp_mut_or_default::<PointerSurfaces>(surfaces_id());
        let (_, _, rects, _) = previous_maps(surfaces, frame)?;
        rects.get(&id).copied()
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
    // 同层整区屏障（后画的页头带 / 置顶卡 / 底栏等）先按实际登记顺序裁决。
    if pointer_blocked_for(ctx, pos, target) {
        return true;
    }
    if let Some(target_id) = target {
        if let Some(target_resp) = ctx.read_response(target_id) {
            if !layer_owns_point(ctx, pos, target_resp.layer_id) {
                return true;
            }
        }
    }
    // interaction_snapshot 内部持有 ctx 写锁：先把 id 取出来再 read_response，避免嵌套锁。
    let under_pointer: Vec<Id> =
        ctx.interaction_snapshot(|snapshot| snapshot.contains_pointer.iter().copied().collect());
    let target_rect = target.and_then(|id| {
        last_pass_rect(ctx, id).or_else(|| ctx.read_response(id).map(|resp| resp.interact_rect))
    });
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
        let candidate_rect = last_pass_rect(ctx, id).unwrap_or(resp.interact_rect);
        if !resp.enabled() || !resp.sense.senses_click() || !candidate_rect.contains(pos) {
            return false;
        }
        let Some(target_rank) = target_rank else {
            // 无 target（正文选词）或 target 不走交互矩形（hover-only）：保持旧的回退。
            return target_rect.is_none_or(|target| target.contains_rect(candidate_rect));
        };
        drawn
            .iter()
            .rposition(|r| *r == candidate_rect)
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
    // 每帧都登记目标顺序（即使当前不是触摸）：长按在若干帧后触发时，
    // 需要拿上一帧真实的绘制顺序判断上方屏障，不能拿松手/按住时的当前位置重猜。
    note_hit_target(ctx, resp.id, resp.interact_rect, resp.layer_id);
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
        resp.interact_rect.contains(origin)
            && layer_owns_point(ctx, origin, resp.layer_id)
            && !click_widget_owns_press(ctx, origin, Some(resp.id))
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
    // 被同层整区屏障（页头带 / 置顶卡 / 搜索条 / 底栏）或更高的 Area 层盖住时，
    // 不穿透到背后的消息行。
    if pointer_blocked_for_layer(ctx, pos, layer_id, None) || !layer_owns_point(ctx, pos, layer_id)
    {
        return None;
    }
    Some(pos)
}
