//! 消息正文的文本选择。
//!
//! 两套入口，互不替代：
//! - 鼠标：在正文里按住拖动选择；右击沿用消息菜单，并在有选区时追加「引用」，
//!   「复制文本」只复制选中片段。
//! - 触控：长按选词，出现顶部工具条（复制 / 引用 / 全选）与两端拖拽手柄；
//!   选区内直接拖动可继续扩选，拖手柄只改对应一端。
//!
//! 状态只放在 egui 临时数据里（同一时间只有一条消息的选区）；正文本身仍是
//! `text.rs` 自绘的 galley，这里只负责命中、画高亮 / 手柄与工具条。

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{
    self, Color32, Context, CornerRadius, CursorIcon, Event, Galley, Id, Pos2, Rect, Sense, Stroke,
    TouchPhase, Ui, Vec2,
};

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;

/// 长按开始选词所需的时间（与其它长按入口一致）。
const LONG_PRESS_SECS: f64 = crate::ui::components::touch::LONG_PRESS_SECS;
/// 长按开始前的移动容忍（超过即视为滚动）。
const LONG_PRESS_MOVE_TOL: f32 = crate::ui::components::touch::LONG_PRESS_MOVE_TOL;
/// 正文命中区相对正文排版矩形的外扩：气泡内边距（左右 8 / 上下 6）里长按也按正文选词，
/// 而不是掉到行级长按菜单上。
const TOUCH_BODY_PAD: Vec2 = Vec2::new(8.0, 6.0);
/// 手柄圆形半径与命中区放大（触控目标至少 ~44pt，视觉仍保持小圆点）。
const HANDLE_RADIUS: f32 = 8.0;
const HANDLE_HIT: f32 = 44.0;
/// 手柄圆心相对光标底边的偏移：手指按在手柄上时，目标光标在它上方这一截。
const HANDLE_OFFSET: f32 = 11.0;
/// 手柄拖动开始前的位移容忍（按住手柄微微抖动不立刻改选区）。
const HANDLE_DRAG_START_TOL: f32 = 3.0;
/// 长按选词 / 在选区内按下后，位移超过它才进入拖动扩选（防止静止按住时选区被压回按下点）。
const TOUCH_DRAG_START_TOL: f32 = 6.0;
/// 顶部工具条高度 / 按钮高度。
const TOOLBAR_H: f32 = 44.0;
const BUTTON_H: f32 = 32.0;
/// 工具条与消息区边缘 / 选区之间的间距。
const TOOLBAR_MARGIN: f32 = 8.0;
const TOOLBAR_GAP: f32 = 8.0;
/// 放到选区下方时额外让开触控手柄（手柄底端约在选区下 24pt）。
const TOOLBAR_BELOW_GAP: f32 = TOOLBAR_GAP + HANDLE_HIT;

const STORE_ID: &str = "tdeeeg-message-text-selection";
const BODIES_ID: &str = "tdeeeg-message-text-bodies";
const TOOLBAR_ID: &str = "tdeeeg-text-selection-toolbar";

/// 一段已排版的正文（一个段落或整段无实体文本）。
#[derive(Clone)]
pub struct Segment {
    pub origin: Pos2,
    /// 实际可见矩形（可折叠引用折叠后只保留可见部分）。
    pub rect: Rect,
    pub galley: Arc<Galley>,
    /// 本段首字在整条消息里的 char 下标。
    pub char_base: usize,
    /// 本段字符数。
    pub char_len: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Mouse,
    Touch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    Start,
    End,
}

/// 正文里的一个字符游标（按整条消息的 char 下标计）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cursor {
    message_id: i64,
    index: usize,
}

/// 选区：anchor 是长按 / 按下时的固定端，focus 是拖动端；两端可以落在不同消息里。
#[derive(Clone)]
struct Selection {
    chat_id: i64,
    anchor: Cursor,
    focus: Cursor,
    mode: Mode,
    handle: Option<Handle>,
}

#[derive(Clone, Copy)]
struct TouchWait {
    message_id: i64,
    origin: Pos2,
    start: f64,
    cancelled: bool,
}

#[derive(Clone)]
struct Store {
    chat_id: Option<i64>,
    /// 当前会话是否允许引用（Saved / Secret 隐藏工具条里的「引用」）。
    quote_allowed: bool,
    selection: Option<Selection>,
    touch: Option<TouchWait>,
    /// 当前触摸手势的归属 id：第二根手指按下不会重置正在进行的拖拽。
    touch_id: Option<egui::TouchId>,
    /// 本次触控拖动开始前的位置：还没离开点击容差时不改选区（长按选词后静止按住不会立刻塌掉）。
    drag_origin: Option<Pos2>,
    /// 拖手柄时记录「按下点 - 手柄对应光标中心」的偏移：
    /// 之后按 `pointer - offset` 命中字符，手指不必压到正文上，也不会因手柄在下一行而跳行。
    handle_grab: Option<Vec2>,
    /// 本次按下刚由长按产生了选区：松手那一帧不要把这次按压再当成轻点去弹菜单。
    long_press_tap: bool,
    /// 这次按压先被用来「点空白取消选区」：到手指完全抬起的下一帧之前都不弹消息菜单。
    dismissed_gesture: bool,
    /// 最近一次处理触控状态机的 pass（多段正文同帧只处理一次）。
    gesture_frame: u64,
    /// 本帧选区的精确屏幕矩形：工具条贴着它浮动。
    selection_rect: Option<Rect>,
    toolbar_rect: Rect,
    handle_hits: Option<(Rect, Rect)>,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            chat_id: None,
            quote_allowed: true,
            selection: None,
            touch: None,
            touch_id: None,
            drag_origin: None,
            handle_grab: None,
            long_press_tap: false,
            dismissed_gesture: false,
            gesture_frame: 0,
            selection_rect: None,
            toolbar_rect: Rect::NOTHING,
            handle_hits: None,
        }
    }
}

/// 一条已画出的消息正文快照：每帧登记正文矩形与排版结果，供长按起点命中、手指标题 / 句柄拖动时在消息内夹取字符。
/// 注意：选区只允许落在一条消息里；这些快照不用于把相邻消息的正文拼进选区。
#[derive(Clone)]
struct BodySnapshot {
    message_id: i64,
    text: String,
    char_len: usize,
    segments: Vec<Segment>,
    body_rect: Rect,
    /// 最近一次画出的 pass（`Context::cumulative_frame_nr`）。
    frame: u64,
    /// 消息在列表里的显示顺序（从 0 递增）。
    order: usize,
}

#[derive(Clone, Default)]
struct Bodies {
    entries: HashMap<i64, BodySnapshot>,
    /// 本帧已画出的消息 id（从屏幕上到下）。
    order: Vec<i64>,
    /// 上一帧画出过的顺序：本帧刚开始时其余消息还没画到，拖动命中 / 选区计算用它兜底。
    prev_order: Vec<i64>,
    frame: u64,
}

impl Bodies {
    /// 消息在列表里的显示顺序下标；不在最近两帧里的消息退回它最后一次画出的顺序。
    fn position(&self, message_id: i64) -> Option<usize> {
        if let Some(index) = self.order.iter().position(|id| *id == message_id) {
            return Some(index);
        }
        if let Some(index) = self.prev_order.iter().position(|id| *id == message_id) {
            return Some(index);
        }
        self.entries.get(&message_id).map(|entry| entry.order)
    }
}

fn with_bodies<R>(ctx: &Context, f: impl FnOnce(&mut Bodies) -> R) -> R {
    ctx.data_mut(|data| {
        let bodies = data.get_temp_mut_or_default::<Bodies>(Id::unique(BODIES_ID));
        f(bodies)
    })
}

pub fn set_quote_allowed(ctx: &Context, allowed: bool) {
    with_store(ctx, |store| store.quote_allowed = allowed);
}

fn with_store<R>(ctx: &Context, f: impl FnOnce(&mut Store) -> R) -> R {
    ctx.data_mut(|data| {
        let store = data.get_temp_mut_or_default::<Store>(Id::unique(STORE_ID));
        f(store)
    })
}

fn snapshot(ctx: &Context) -> Store {
    ctx.data(|data| {
        data.get_temp::<Store>(Id::unique(STORE_ID))
            .unwrap_or_default()
    })
}

/// 会话切换后消息 id 不再唯一：清掉旧选区与正文矩形。
pub fn set_chat(ctx: &Context, chat_id: i64) {
    let changed = with_store(ctx, |store| {
        if store.chat_id != Some(chat_id) {
            store.chat_id = Some(chat_id);
            store.selection = None;
            store.touch = None;
            store.touch_id = None;
            store.drag_origin = None;
            store.handle_grab = None;
            store.long_press_tap = false;
            store.dismissed_gesture = false;
            store.gesture_frame = 0;
            store.selection_rect = None;
            store.handle_hits = None;
            store.toolbar_rect = Rect::NOTHING;
            true
        } else {
            false
        }
    });
    if changed {
        ctx.data_mut(|data| {
            data.remove_temp::<Bodies>(Id::unique(BODIES_ID));
        });
    }
}

/// Android 系统返回键：当前是否有文本选区 / 触摸选词等待态。
pub fn has_active_selection(ctx: &Context) -> bool {
    let store = snapshot(ctx);
    store.selection.is_some() || store.touch.is_some()
}

pub fn clear(ctx: &Context) {
    with_store(ctx, |store| {
        store.selection = None;
        store.touch = None;
        store.touch_id = None;
        store.drag_origin = None;
        store.handle_grab = None;
        store.long_press_tap = false;
        store.dismissed_gesture = false;
        store.selection_rect = None;
        store.handle_hits = None;
        store.toolbar_rect = Rect::NOTHING;
    });
}

/// 触控选区正在接管这次触摸：`touch_scroll::prepare` 据此不把纵向手势抢给列表滚动。
///
/// 只看按下点是否落在选区正文 / 手柄 / 工具条上；选区存在时在别处滑动仍可正常滚动列表。
pub fn captures_touch(ctx: &Context, start: Pos2) -> bool {
    let store = snapshot(ctx);
    let Some(selection) = store
        .selection
        .as_ref()
        .filter(|selection| selection.mode == Mode::Touch)
    else {
        return false;
    };
    selection_claims_point(ctx, &store, selection, start)
}

/// 这次松手是长按选词后的抬手：不要同时弹消息菜单。
pub fn suppress_tap_menu(ctx: &Context) -> bool {
    let store = snapshot(ctx);
    store.long_press_tap
        || store.dismissed_gesture
        || store
            .selection
            .as_ref()
            .is_some_and(|selection| selection.mode == Mode::Touch)
}

/// 触控行级长按菜单是否应让位：文本选区已经激活 / 正在拖动手柄 / 刚长按选词 /
/// 刚被这次按压用来取消选区。否则按住选区手柄 0.8s 会在手柄下方那条消息上误弹菜单。
pub fn row_menu_blocked(ctx: &Context) -> bool {
    let store = snapshot(ctx);
    store.long_press_tap
        || store.dismissed_gesture
        || store.touch.is_some()
        || store
            .selection
            .as_ref()
            .is_some_and(|selection| selection.mode == Mode::Touch)
}

/// 当前选区（单条消息内）的选中片段，以及它在原文里的 UTF-16 起始位置。
pub fn selected_text_for(ctx: &Context, message_id: i64) -> Option<(String, usize)> {
    let selection = snapshot(ctx).selection?;
    with_bodies(ctx, |bodies| {
        let bodies = &*bodies;
        let entry = bodies.entries.get(&message_id)?;
        let range = range_for_in(bodies, &selection, message_id, entry.char_len)?;
        slice_trimmed(&entry.text, range)
    })
}

/// 当前选区的完整选中文本（选区只包含一条消息；去掉首尾空白，与原单消息选择一致）。
fn selected_text_all(ctx: &Context, selection: &Selection) -> Option<String> {
    with_bodies(ctx, |bodies| {
        let bodies = &*bodies;
        let (start, end) = ordered_cursors_in(bodies, selection);
        let start_pos = bodies.position(start.message_id)?;
        let end_pos = bodies.position(end.message_id)?;
        let (lo, hi) = if start_pos <= end_pos {
            (start_pos, end_pos)
        } else {
            (end_pos, start_pos)
        };
        let mut ids: Vec<i64> = bodies
            .order
            .iter()
            .copied()
            .filter(|id| bodies.entries.contains_key(id))
            .collect();
        for endpoint in [start.message_id, end.message_id] {
            if !ids.contains(&endpoint) && bodies.entries.contains_key(&endpoint) {
                ids.push(endpoint);
            }
        }
        ids.sort_by_key(|id| bodies.position(*id).unwrap_or(usize::MAX));
        let mut parts: Vec<String> = Vec::new();
        for id in ids {
            let Some(position) = bodies.position(id) else {
                continue;
            };
            if position < lo || position > hi {
                continue;
            }
            let Some(entry) = bodies.entries.get(&id) else {
                continue;
            };
            let Some(range) = range_for_in(bodies, selection, id, entry.char_len) else {
                continue;
            };
            let chars: Vec<char> = entry.text.chars().collect();
            let Some(slice) = chars.get(range) else {
                continue;
            };
            let piece: String = slice.iter().collect();
            if !piece.is_empty() {
                parts.push(piece);
            }
        }
        let joined = parts.join("\n");
        let trimmed = joined.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
}

/// 通用复制快捷键：消息正文选区存在时消费 egui 的 `Event::Copy`。
///
/// `egui-winit` 会把 Ctrl+C / Cmd+C 转成 `Event::Copy`，不会留下 `Key::C`。
/// 这项处理由调用方放在控件绘制之前，避免聚焦中的输入框也响应同一次复制。
pub fn handle_copy_shortcut(ctx: &Context) -> bool {
    let Some(selection) = snapshot(ctx).selection else {
        return false;
    };
    let Some(text) = selected_text_all(ctx, &selection) else {
        return false;
    };
    let requested = ctx.input_mut(|input| {
        let before = input.events.len();
        input.events.retain(|event| !matches!(event, Event::Copy));
        input.events.len() != before
    });
    if !requested {
        return false;
    }
    ctx.copy_text(text);
    crate::ui::components::toast::success(crate::i18n::tr("TextCopied", "已复制文本到剪贴板"));
    true
}

/// 按公式「原文 char 区间 → 去掉首尾空白后的文本 + UTF-16 起点」取片段。
fn slice_trimmed(text: &str, range: Range<usize>) -> Option<(String, usize)> {
    if range.is_empty() {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let raw: String = chars.get(range.clone())?.iter().collect();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let leading = raw.len() - raw.trim_start().len();
    let leading_utf16: usize = raw[..leading].chars().map(char::len_utf16).sum();
    let position: usize = chars
        .iter()
        .take(range.start)
        .map(|ch| ch.len_utf16())
        .sum::<usize>()
        + leading_utf16;
    Some((trimmed.to_string(), position))
}

fn cursor_before_in(bodies: &Bodies, a: Cursor, b: Cursor) -> bool {
    let oa = bodies.position(a.message_id);
    let ob = bodies.position(b.message_id);
    match (oa, ob) {
        (Some(x), Some(y)) if x != y => x < y,
        (Some(_), Some(_)) if a.message_id != b.message_id => a.message_id < b.message_id,
        _ => a.index <= b.index,
    }
}

/// 选区视觉上的起点 / 终点（按消息显示顺序、再按消息内字符下标）。
fn ordered_cursors_in(bodies: &Bodies, selection: &Selection) -> (Cursor, Cursor) {
    if cursor_before_in(bodies, selection.focus, selection.anchor) {
        (selection.focus, selection.anchor)
    } else {
        (selection.anchor, selection.focus)
    }
}

/// 某条消息在选区里的 char 区间；不在选区返回 None。范围夹在消息长度以内。
fn range_for_in(
    bodies: &Bodies,
    selection: &Selection,
    message_id: i64,
    text_len: usize,
) -> Option<Range<usize>> {
    let (start, end) = ordered_cursors_in(bodies, selection);
    let start_pos = bodies.position(start.message_id)?;
    let end_pos = bodies.position(end.message_id)?;
    if start.message_id == end.message_id {
        if message_id != start.message_id {
            return None;
        }
        let lo = start.index.min(end.index).min(text_len);
        let hi = start.index.max(end.index).min(text_len);
        return Some(lo..hi);
    }
    if message_id == start.message_id {
        return Some(start.index.min(text_len)..text_len);
    }
    if message_id == end.message_id {
        return Some(0..end.index.min(text_len));
    }
    let msg_pos = bodies.position(message_id)?;
    (msg_pos > start_pos && msg_pos < end_pos).then_some(0..text_len)
}

/// 当前会话里选区视觉起点的消息 id（锚点消息没有片段时的兜底）。
fn ordered_cursors(ctx: &Context, selection: &Selection) -> (Cursor, Cursor) {
    with_bodies(ctx, |bodies| ordered_cursors_in(bodies, selection))
}

/// 这次按压是否落在正文上（触控长按用来压住整行的右键菜单）。
pub fn press_in_text(ctx: &Context, message_id: i64, pos: Pos2) -> bool {
    with_bodies(ctx, |bodies| {
        bodies
            .entries
            .get(&message_id)
            .is_some_and(|entry| press_region(entry.body_rect).contains(pos))
    })
}

/// 正文 + 气泡内边距的触控命中区。
fn press_region(body_rect: Rect) -> Rect {
    body_rect.expand2(TOUCH_BODY_PAD)
}

#[cfg(test)]
pub fn body_rect_for(ctx: &Context, message_id: i64) -> Option<Rect> {
    with_bodies(ctx, |bodies| {
        bodies.entries.get(&message_id).map(|entry| entry.body_rect)
    })
}

#[cfg(test)]
pub fn handle_hits_for_test(ctx: &Context) -> Option<(Rect, Rect)> {
    snapshot(ctx).handle_hits
}

/// 触控长按文本时让消息菜单让位；鼠标右键仍然照常弹菜单。
pub fn swallows_touch_context(ctx: &Context, message_id: i64, pos: Pos2) -> bool {
    if !crate::ui::components::touch::touch_in_frame(ctx) {
        return false;
    }
    // 轻点（松手帧 any_touches 已为 false）不是长按：即使点在正文上也要让它正常弹菜单。
    row_menu_blocked(ctx)
        || (ctx.input(|input| input.any_touches()) && press_in_text(ctx, message_id, pos))
}

/// 按下点命中：在本帧 / 上一帧画出过的正文里找 `pos` 对应的那条消息与字符。
/// `require_inside` 为真时只认落在正文命中区（含气泡内边距）里的按压（长按起点）；
/// 拖动时允许落在消息之间的空白 / 屏幕边缘，按纵向最近消息夹到首尾字符。
fn hit_body_cursor(ctx: &Context, pos: Pos2, require_inside: bool) -> Option<Cursor> {
    let frame = ctx.cumulative_frame_nr();
    with_bodies(ctx, |bodies| {
        let mut best: Option<(i64, f32)> = None;
        for entry in bodies.entries.values() {
            if entry.frame + 1 < frame {
                continue;
            }
            if require_inside && !press_region(entry.body_rect).contains(pos) {
                continue;
            }
            let distance = axis_distance(entry.body_rect, pos.y);
            if best.is_none_or(|(_, best_distance)| distance < best_distance) {
                best = Some((entry.message_id, distance));
            }
        }
        let (message_id, _) = best?;
        let entry = bodies.entries.get(&message_id)?;
        let index = hit(&entry.segments, pos).unwrap_or(entry.char_len);
        Some(Cursor {
            message_id,
            index: index.min(entry.char_len),
        })
    })
}

/// 落在正文命中区（正文 + 气泡内边距）里的那条消息与光标。
fn text_body_at(ctx: &Context, pos: Pos2) -> Option<Cursor> {
    hit_body_cursor(ctx, pos, true)
}

/// 某条消息内部按屏幕位置命中光标（长按选词用）。
fn hit_in_message(ctx: &Context, message_id: i64, pos: Pos2) -> Option<usize> {
    with_bodies(ctx, |bodies| {
        bodies
            .entries
            .get(&message_id)
            .and_then(|entry| hit(&entry.segments, pos).map(|index| index.min(entry.char_len)))
    })
}

/// 在选区所属的那条消息内按屏幕位置命中光标（不松手拖动 / 拖手柄）。
///
/// 选区只允许落在一条消息里：手指拖到别的消息或空白处时，纵向位置在目标消息的
/// galley 里被夹到首 / 尾（`cursor_from_pos` 对上方返回 begin、下方返回 end），
/// 不会切换消息，也不会把其他消息的正文选进来。
fn hit_in_selection_message(ctx: &Context, message_id: i64, pos: Pos2) -> Option<Cursor> {
    let index = hit_in_message(ctx, message_id, pos)?;
    Some(Cursor { message_id, index })
}

/// 游标对应的屏幕矩形中心：拖手柄时记录「手指 − 光标中心」的抓取偏移。
fn cursor_center(ctx: &Context, cursor: Cursor) -> Option<Pos2> {
    with_bodies(ctx, |bodies| {
        bodies
            .entries
            .get(&cursor.message_id)
            .and_then(|entry| char_rect(&entry.segments, cursor.index))
            .map(|rect| rect.center())
    })
}

fn cursor_before(ctx: &Context, a: Cursor, b: Cursor) -> bool {
    with_bodies(ctx, |bodies| cursor_before_in(bodies, a, b))
}

/// 这次按压是否落在选区正文（含气泡内边距）、两端手柄或工具条上。
fn selection_claims_point(ctx: &Context, store: &Store, selection: &Selection, pos: Pos2) -> bool {
    if store.toolbar_rect.expand(4.0).contains(pos) {
        return true;
    }
    if store.handle_hits.is_some_and(|(start_hit, end_hit)| {
        (start_hit.is_positive() && start_hit.expand(2.0).contains(pos))
            || (end_hit.is_positive() && end_hit.expand(2.0).contains(pos))
    }) {
        return true;
    }
    selection_claims_body(ctx, selection, pos)
}

/// 按压点是否落在选区覆盖的消息正文上（含气泡内边距）。
fn selection_claims_body(ctx: &Context, selection: &Selection, pos: Pos2) -> bool {
    with_bodies(ctx, |bodies| {
        let bodies = &*bodies;
        bodies.entries.values().any(|entry| {
            press_region(entry.body_rect).contains(pos)
                && range_for_in(bodies, selection, entry.message_id, entry.char_len)
                    .is_some_and(|range| !range.is_empty())
        })
    })
}

/// 当前消息在本帧选区里的字符区间；选区只属于一条消息，其余消息返回 None。
fn selected_range_for(
    ctx: &Context,
    selection: &Selection,
    message_id: i64,
    text_len: usize,
) -> Option<Range<usize>> {
    with_bodies(ctx, |bodies| {
        range_for_in(&*bodies, selection, message_id, text_len)
    })
}

/// 两支手柄里按中哪一支：两手柄重叠时取圆心更近的。
fn pick_handle(store: &Store, origin: Pos2) -> Option<Handle> {
    let (start_hit, end_hit) = store.handle_hits?;
    let in_start = start_hit.is_positive() && start_hit.expand(2.0).contains(origin);
    let in_end = end_hit.is_positive() && end_hit.expand(2.0).contains(origin);
    match (in_start, in_end) {
        (true, true) => {
            if start_hit.center().distance(origin) <= end_hit.center().distance(origin) {
                Some(Handle::Start)
            } else {
                Some(Handle::End)
            }
        }
        (true, false) => Some(Handle::Start),
        (false, true) => Some(Handle::End),
        (false, false) => None,
    }
}

/// 每帧只跑一次的全局触控状态机：长按选词、手势归属、静止按住、拖手柄 / 拖选区。
/// 选区始终限制在按下选词的那一条消息内（拖到相邻消息 / 空白只会夹到该消息首尾）。
fn advance_touch(ctx: &Context, now: f64) {
    let any_touches = ctx.input(|input| input.any_touches());
    let touch_start = ctx.input(|input| {
        input.events.iter().find_map(|event| {
            if let Event::Touch {
                id,
                phase: TouchPhase::Start,
                pos,
                ..
            } = event
            {
                Some((*id, *pos))
            } else {
                None
            }
        })
    });
    let pointer = ctx.input(|input| {
        input
            .pointer
            .interact_pos()
            .or_else(|| input.pointer.latest_pos())
    });
    let down = ctx.input(|input| input.pointer.any_down());
    let chat_id = snapshot(ctx).chat_id.unwrap_or(0);
    let mut store = snapshot(ctx);

    if !any_touches {
        // 手指已经抬起：长按计时 / 拖动位移 / 手柄归属都作废；选区与两端手柄保留。
        store.touch = None;
        store.touch_id = None;
        store.drag_origin = None;
        store.handle_grab = None;
        if let Some(selection) = store.selection.as_mut() {
            selection.handle = None;
        }
    }

    // 按下：只有第一根手指决定这次手势归谁。
    if let Some((touch_id, origin)) = touch_start {
        if store.touch_id.is_none() {
            let active_touch = store
                .selection
                .as_ref()
                .filter(|selection| selection.mode == Mode::Touch)
                .cloned();
            if let Some(selection) = active_touch {
                let picked = pick_handle(&store, origin);
                let in_body = selection_claims_body(ctx, &selection, origin);
                if picked.is_some() || in_body {
                    let grab = picked.and_then(|handle| {
                        let cursor = with_bodies(ctx, |bodies| {
                            let (start_cursor, end_cursor) = ordered_cursors_in(bodies, &selection);
                            if handle == Handle::Start {
                                start_cursor
                            } else {
                                end_cursor
                            }
                        });
                        cursor_center(ctx, cursor).map(|center| origin - center)
                    });
                    if let Some(current) = store.selection.as_mut() {
                        current.handle = picked;
                    }
                    // 手柄拖动的抓取偏移在按下瞬间固定：之后用 pointer - offset 命中字符，
                    // 手柄圆心在正文下方 11pt 也不会把目标光标拽到下一行 / 整段末尾；

                    store.handle_grab = grab;
                    store.drag_origin = Some(origin);
                    store.touch_id = Some(touch_id);
                    store.long_press_tap = false;
                }
                store.touch = None;
            } else if let Some(cursor) = text_body_at(ctx, origin) {
                // 起点被盖在正文之上的可点击控件（输入框吞点击底带 / TextEdit）接管：
                // 这次按压归它，背后滚到输入条下的正文不能被长按选词。
                let claimed =
                    crate::ui::components::touch::click_widget_owns_press(ctx, origin, None);
                if claimed {
                    store.touch = None;
                    store.touch_id = None;
                } else {
                    store.selection = None;
                    store.handle_hits = None;
                    store.handle_grab = None;
                    store.drag_origin = None;
                    store.long_press_tap = false;
                    store.touch = Some(TouchWait {
                        message_id: cursor.message_id,
                        origin,
                        start: now,
                        cancelled: false,
                    });
                    store.touch_id = Some(touch_id);
                }
            }
        }
    }

    // 长按计时：按住不动到阈值后选中按下位置所在的词。
    if let Some(wait) = store.touch {
        if !any_touches || !down {
            store.touch = None;
            store.touch_id = None;
        } else if pointer.is_some_and(|pos| pos.distance(wait.origin) > LONG_PRESS_MOVE_TOL) {
            store.touch = Some(TouchWait {
                cancelled: true,
                ..wait
            });
            store.touch_id = None;
        } else if !wait.cancelled {
            let held = (now - wait.start).max(0.0);
            if held >= LONG_PRESS_SECS {
                ctx.stop_dragging();
                let text = with_bodies(ctx, |bodies| {
                    bodies
                        .entries
                        .get(&wait.message_id)
                        .map(|entry| entry.text.clone())
                })
                .unwrap_or_default();
                if let Some(index) = hit_in_message(ctx, wait.message_id, wait.origin) {
                    let word = word_range(&text, index);
                    store.selection = Some(Selection {
                        chat_id,
                        anchor: Cursor {
                            message_id: wait.message_id,
                            index: word.start,
                        },
                        focus: Cursor {
                            message_id: wait.message_id,
                            index: word.end,
                        },
                        mode: Mode::Touch,
                        handle: None,
                    });
                    store.touch = None;
                    // 松手若还在 egui 的点击窗口内，这一下不能被当成轻点再弹消息菜单。
                    store.long_press_tap = true;
                    // 选词后手指没离开容差前不改焦点（否则静止按住时选区会被压回按下点）。
                    store.drag_origin = Some(wait.origin);
                    store.handle_grab = None;
                } else {
                    store.touch = None;
                    store.touch_id = None;
                }
            } else {
                ctx.request_repaint_after(Duration::from_secs_f64(
                    (LONG_PRESS_SECS - held).max(0.0),
                ));
            }
        }
    }

    // 已有选区：只有接管了这次触摸且离开容忍位移才推进；只在选区所属消息内夹取。
    if let Some(selection) = store.selection.as_mut() {
        if selection.mode == Mode::Touch && any_touches && down && store.touch_id.is_some() {
            if let Some(pos) = pointer {
                let tolerance = if store.handle_grab.is_some() {
                    HANDLE_DRAG_START_TOL
                } else {
                    TOUCH_DRAG_START_TOL
                };
                let moved = store
                    .drag_origin
                    .is_none_or(|origin| pos.distance(origin) > tolerance);
                if moved {
                    // 手柄圆心画在正文下方 11pt：按住手柄时用按下瞬间记录的抓取偏移
                    // 映射回手柄对应的字符（不跳行）。选区始终限制在选区所属的那条消息里，
                    // 拖到这条消息之外只会把它夹到正文首 / 尾，不会跨选到相邻消息。
                    let target = match (selection.handle, store.handle_grab) {
                        (Some(_), Some(offset)) => pos - offset,
                        _ => pos,
                    };
                    if let Some(hit) =
                        hit_in_selection_message(ctx, selection.anchor.message_id, target)
                    {
                        let reversed = cursor_before(ctx, selection.focus, selection.anchor);
                        match selection.handle {
                            // 手柄 0 永远在视觉左侧：反向选择时它对应的是 focus。
                            Some(Handle::Start) => {
                                if reversed {
                                    selection.focus = hit;
                                } else {
                                    selection.anchor = hit;
                                }
                            }
                            Some(Handle::End) => {
                                if reversed {
                                    selection.anchor = hit;
                                } else {
                                    selection.focus = hit;
                                }
                            }
                            None => selection.focus = hit,
                        }
                    }
                    store.drag_origin = None;
                }
            }
        }
    }

    with_store(ctx, |current| *current = store);
}

/// 一段正文绘制完成后调用：登记快照、每帧推进一次触控状态机、画选区高亮 / 手柄。
///
/// 同一帧里每条消息调用一次；各自登记正文矩形 / 快照，再统一推进一次触控状态机并画各自的高亮。
pub fn body(ui: &Ui, message_id: i64, text: &str, segments: &[Segment], body_rect: Rect) {
    // 气泡宽度探测阶段（invisible + sizing_pass）也会走一遍正文绘制：
    // 那里不能登记命中区、也不能改选区状态。
    if ui.is_sizing_pass() || segments.is_empty() || body_rect.height() <= 0.0 {
        return;
    }
    let ctx = ui.ctx();
    let frame = ctx.cumulative_frame_nr();
    let now = ctx.input(|input| input.time);
    let char_len = text.chars().count();
    let chat_id = snapshot(ctx).chat_id.unwrap_or(0);

    // 1. 登记本帧正文快照（每帧每条消息一次，供长按命中与选区文字提取）。
    with_bodies(ctx, |bodies| {
        if bodies.frame != frame {
            bodies.prev_order = std::mem::take(&mut bodies.order);
            bodies.frame = frame;
            // 只保留最近的快照：选区端点被滚动得很远时不再有正文可命中（选区通常会随点击收起）。
            bodies
                .entries
                .retain(|_, entry| frame.saturating_sub(entry.frame) < 600);
        }
        let order = if let Some(position) = bodies.order.iter().position(|id| *id == message_id) {
            // 同一帧重画同一条消息（极端布局重试）：保持它原有的顺序位置。
            position
        } else {
            let order = bodies.order.len();
            bodies.order.push(message_id);
            order
        };
        bodies.entries.insert(
            message_id,
            BodySnapshot {
                message_id,
                text: text.to_string(),
                char_len,
                segments: segments.to_vec(),
                body_rect,
                frame,
                order,
            },
        );
    });

    // 2. 本帧第一次正文绘制时推进全局触控状态机（长按 / 拖动 / 手柄）。
    let first_in_frame = with_store(ctx, |store| {
        if store.gesture_frame != frame {
            store.gesture_frame = frame;
            true
        } else {
            false
        }
    });
    if first_in_frame {
        advance_touch(ctx, now);
        // 本帧的高亮矩形与手柄命中区在绘制过程中重新累计（上一帧的 handle_hits 已供按下归属判断用完）。
        with_store(ctx, |store| {
            store.selection_rect = None;
            store.handle_hits = if store
                .selection
                .as_ref()
                .is_some_and(|selection| selection.mode == Mode::Touch)
            {
                Some((Rect::NOTHING, Rect::NOTHING))
            } else {
                None
            };
        });
    }

    let mut store = snapshot(ctx);
    let touch_frame = crate::ui::components::touch::touch_in_frame(ctx);

    // 3. 鼠标拖拽选择（只在非触摸帧注册；触控走上面的全局状态机）。
    if !touch_frame {
        let response = ui
            .interact(
                body_rect,
                ui.scope_id().with(("text-select", message_id)),
                Sense::drag(),
            )
            .on_hover_cursor(CursorIcon::Text);
        if response.drag_started_by(egui::PointerButton::Primary) {
            let origin = ctx
                .input(|input| input.pointer.press_origin())
                .or_else(|| response.interact_pointer_pos())
                .unwrap_or(body_rect.center());
            if let Some(index) = hit(segments, origin) {
                let cursor = Cursor {
                    message_id,
                    index: index.min(char_len),
                };
                store.selection = Some(Selection {
                    chat_id,
                    anchor: cursor,
                    focus: cursor,
                    mode: Mode::Mouse,
                    handle: None,
                });
            }
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                if let Some(index) = hit(segments, pos) {
                    if let Some(selection) = store.selection.as_mut() {
                        if selection.mode == Mode::Mouse
                            && selection.anchor.message_id == message_id
                        {
                            selection.focus = Cursor {
                                message_id,
                                index: index.min(char_len),
                            };
                        }
                    }
                }
            }
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            if let Some(selection) = store.selection.as_ref() {
                if selection.mode == Mode::Mouse && selection.anchor == selection.focus {
                    store.selection = None;
                }
            }
        }
    }

    // 4. 画本消息里的选区高亮与两端手柄（选区只落在一条消息里）。
    let mut painted: Option<Rect> = None;
    let mut start_handle: Option<Rect> = None;
    let mut end_handle: Option<Rect> = None;
    if let Some(selection) = store.selection.as_ref() {
        if selection.chat_id == chat_id {
            if let Some(range) = selected_range_for(ctx, selection, message_id, char_len) {
                if !range.is_empty() {
                    painted = paint_highlight(ui, segments, &range);
                    if selection.mode == Mode::Touch {
                        let (start_cursor, end_cursor) = ordered_cursors(ctx, selection);
                        if start_cursor.message_id == message_id {
                            if let Some(cursor) = char_rect(segments, start_cursor.index) {
                                start_handle = Some(paint_handle(ui, cursor));
                            }
                        }
                        if end_cursor.message_id == message_id {
                            if let Some(cursor) = char_rect(segments, end_cursor.index) {
                                end_handle = Some(paint_handle(ui, cursor));
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(rect) = painted {
        store.selection_rect = Some(store.selection_rect.map_or(rect, |old| old.union(rect)));
    }
    if store
        .selection
        .as_ref()
        .is_some_and(|selection| selection.mode == Mode::Touch && selection.chat_id == chat_id)
    {
        let hits = store
            .handle_hits
            .get_or_insert((Rect::NOTHING, Rect::NOTHING));
        if let Some(rect) = start_handle {
            hits.0 = rect;
        }
        if let Some(rect) = end_handle {
            hits.1 = rect;
        }
    }

    with_store(ctx, |current| *current = store);
}

/// 每帧 UI 结束后调用一次：Esc 清选区；点选区之外取消选区且这一下不弹消息菜单。
pub fn after_frame(ctx: &Context) {
    // 只在手指完全抬起、且本帧没有任何指针 / 触摸事件的下一帧清掉一次性抑制标记。
    // 注意本函数在消息绘制之前调用：松手帧的 Touch End / PointerButton release 事件仍在，
    // 不能在这一帧就把标记清掉，否则同帧后面的行上下文会误弹菜单。
    let pointer_activity = ctx.input(|input| {
        input.pointer.any_down()
            || input.events.iter().any(|event| {
                matches!(
                    event,
                    Event::Touch { .. } | Event::PointerButton { .. } | Event::PointerMoved(_)
                )
            })
    });
    let touch_started = ctx.input(|input| {
        input.events.iter().any(|event| {
            matches!(
                event,
                Event::Touch {
                    phase: TouchPhase::Start,
                    ..
                }
            )
        })
    });
    if touch_started || !pointer_activity {
        with_store(ctx, |store| {
            store.long_press_tap = false;
            store.dismissed_gesture = false;
        });
    }
    let store = snapshot(ctx);
    let Some(selection) = store.selection.clone() else {
        return;
    };
    let escape = ctx.input(|input| input.key_pressed(egui::Key::Escape));
    if escape {
        clear(ctx);
        return;
    }
    let pressed = ctx.input(|input| input.pointer.any_pressed());
    if !pressed {
        return;
    }
    let Some(pos) = ctx.input(|input| {
        input
            .pointer
            .interact_pos()
            .or_else(|| input.pointer.press_origin())
    }) else {
        return;
    };
    if !selection_claims_point(ctx, &store, &selection, pos) {
        clear(ctx);
        // 这次按压已经用来取消选区：到手指抬起的下一帧之前都不弹消息菜单。
        with_store(ctx, |store| store.dismissed_gesture = true);
    }
}

/// 触控选区顶部的浮动工具条：复制 / 引用 / 全选 / 关闭。
pub fn toolbar(ui: &Ui, pane: Rect) {
    let store = snapshot(ui.ctx());
    let Some(selection) = store.selection.clone() else {
        return;
    };
    if selection.mode != Mode::Touch {
        return;
    }
    let Some(selected_text) = selected_text_all(ui.ctx(), &selection) else {
        return;
    };
    let quote_allowed = store.quote_allowed;
    // 按钮宽度 + 间距 + 内边距，与 `toolbar_button` 的分配严格一致；不再有关闭按钮，
    // 点选区外任意位置即可取消选中。
    let width = toolbar_width(quote_allowed);
    let fallback = with_bodies(ui.ctx(), |bodies| {
        let (start_cursor, _) = ordered_cursors_in(bodies, &selection);
        bodies
            .entries
            .get(&start_cursor.message_id)
            .map(|entry| entry.body_rect)
    });
    let anchor = store
        .selection_rect
        .filter(|rect| rect.is_positive())
        .or(fallback)
        .unwrap_or(pane);
    let pos = toolbar_pos(pane, anchor, width, TOOLBAR_H);
    let mut copy = false;
    let mut quote = false;
    let mut select_all = false;
    let response = egui::Area::new(Id::unique(TOOLBAR_ID))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(theme::glass_surface())
                .shadow(theme::glass_shadow())
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::symmetric(6, 6))
                .show(ui, |ui| {
                    ui.set_min_height(TOOLBAR_H - 12.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        copy = toolbar_button(ui, "复制", Icon::Copy, 74.0);
                        if quote_allowed {
                            quote = toolbar_button(ui, "引用", Icon::Quote, 74.0);
                        }
                        select_all = toolbar_button(ui, "全选", Icon::Check, 92.0);
                    });
                });
        });
    let rect = response.response.rect;
    with_store(ui.ctx(), |current| current.toolbar_rect = rect);

    if copy {
        ui.ctx().copy_text(selected_text);
        crate::ui::components::toast::success(crate::i18n::tr("TextCopied", "已复制文本到剪贴板"));
        clear(ui.ctx());
    } else if quote {
        if let Some((message_id, text, position)) = selected_quote(ui.ctx()) {
            super::emit_message_event(
                ui.ctx(),
                super::MessageUiEvent::QuoteText {
                    message_id,
                    text,
                    position: i32::try_from(position).unwrap_or(i32::MAX),
                },
            );
        }
        clear(ui.ctx());
    } else if select_all {
        // 全选：选中锚点所在的整条消息正文（保持单条消息内「全选」的既有语义）。
        let message_id = selection.anchor.message_id;
        let Some(char_len) = with_bodies(ui.ctx(), |bodies| {
            bodies.entries.get(&message_id).map(|entry| entry.char_len)
        }) else {
            return;
        };
        with_store(ui.ctx(), |current| {
            if let Some(current_selection) = current.selection.as_mut() {
                current_selection.anchor = Cursor {
                    message_id,
                    index: 0,
                };
                current_selection.focus = Cursor {
                    message_id,
                    index: char_len,
                };
                current_selection.handle = None;
            }
        });
    }
}

/// 触控选区工具条宽度：复制(74) / 引用(74，可隐藏) / 全选(92)，项间距 2，左右内边距 6。
fn toolbar_width(quote_allowed: bool) -> f32 {
    if quote_allowed {
        12.0 + 74.0 + 2.0 + 74.0 + 2.0 + 92.0
    } else {
        12.0 + 74.0 + 2.0 + 92.0
    }
}

/// 引用动作的目标消息与片段：取选区所在消息里的选中部分。
fn selected_quote(ctx: &Context) -> Option<(i64, String, usize)> {
    let selection = snapshot(ctx).selection?;
    let message_id = selection.anchor.message_id;
    if let Some((text, position)) = selected_text_for(ctx, message_id) {
        return Some((message_id, text, position));
    }
    let (start_cursor, _) = ordered_cursors(ctx, &selection);
    if start_cursor.message_id != message_id {
        if let Some((text, position)) = selected_text_for(ctx, start_cursor.message_id) {
            return Some((start_cursor.message_id, text, position));
        }
    }
    None
}

/// 工具条锚点：优先在选区上方；上方放不下就放到下方，并夹在消息区内。
fn toolbar_pos(pane: Rect, anchor: Rect, width: f32, height: f32) -> Pos2 {
    let min_x = pane.left() + TOOLBAR_MARGIN;
    let max_x = (pane.right() - TOOLBAR_MARGIN - width).max(min_x);
    let x = (anchor.center().x - width * 0.5).clamp(min_x, max_x);
    let space_above = anchor.top() - (pane.top() + TOOLBAR_MARGIN);
    let space_below = (pane.bottom() - TOOLBAR_MARGIN) - anchor.bottom();
    let y = if space_above >= height + TOOLBAR_GAP || space_above >= space_below {
        anchor.top() - TOOLBAR_GAP - height
    } else {
        anchor.bottom() + TOOLBAR_BELOW_GAP
    };
    let min_y = pane.top() + TOOLBAR_MARGIN;
    let max_y = (pane.bottom() - TOOLBAR_MARGIN - height).max(min_y);
    Pos2::new(x, y.clamp(min_y, max_y))
}

fn toolbar_button(ui: &mut Ui, label: &str, icon: Icon, width: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, BUTTON_H), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), theme::hover_bg());
    }
    let icon_rect = Rect::from_center_size(
        Pos2::new(
            rect.left() + if label.is_empty() { width * 0.5 } else { 18.0 },
            rect.center().y,
        ),
        Vec2::splat(16.0),
    );
    icons::paint(ui, icon, icon_rect, theme::text_primary());
    if !label.is_empty() {
        widgets::text(
            ui,
            Pos2::new(icon_rect.right() + 6.0, rect.center().y - 7.5),
            label,
            13.0,
            theme::text_primary(),
        );
    }
    response.clicked()
}

fn hit(segments: &[Segment], pos: Pos2) -> Option<usize> {
    let segment = segments
        .iter()
        .filter(|segment| segment.rect.height() > 0.0)
        .min_by(|a, b| {
            let da = axis_distance(a.rect, pos.y);
            let db = axis_distance(b.rect, pos.y);
            da.total_cmp(&db)
        })?;
    let local = pos - segment.origin;
    let index = segment.galley.cursor_from_pos(local).index.0;
    Some(segment.char_base + index.min(segment.char_len))
}

fn axis_distance(rect: Rect, y: f32) -> f32 {
    if y < rect.top() {
        rect.top() - y
    } else if y > rect.bottom() {
        y - rect.bottom()
    } else {
        0.0
    }
}

fn word_range(text: &str, index: usize) -> Range<usize> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return 0..0;
    }
    let hit = index.min(chars.len() - 1);
    let ch = chars[hit];
    if ch.is_whitespace() || is_cjk(ch) || !is_word_char(ch) {
        return hit..hit + 1;
    }
    let mut start = hit;
    while start > 0 {
        let prev = chars[start - 1];
        if !is_word_char(prev) || is_cjk(prev) {
            break;
        }
        start -= 1;
    }
    let mut end = hit + 1;
    while end < chars.len() {
        let next = chars[end];
        if !is_word_char(next) || is_cjk(next) {
            break;
        }
        end += 1;
    }
    start..end
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '\''
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2FA1F
            | 0x3040..=0x30FF
            | 0xAC00..=0xD7AF
    )
}

/// 画选区高亮并返回整块选中文字的屏幕矩形（工具条锚点）。
fn paint_highlight(ui: &Ui, segments: &[Segment], range: &Range<usize>) -> Option<Rect> {
    if range.is_empty() {
        return None;
    }
    let painter = ui.painter().with_clip_rect(ui.clip_rect());
    let fill = theme::text_selection_bg();
    let mut bounds = Rect::NOTHING;
    for segment in segments {
        let seg_lo = range.start.max(segment.char_base);
        let seg_hi = range.end.min(segment.char_base + segment.char_len);
        if seg_lo >= seg_hi {
            continue;
        }
        let rel_lo = seg_lo - segment.char_base;
        let rel_hi = seg_hi - segment.char_base;
        let mut char_cursor = 0usize;
        for placed in &segment.galley.rows {
            let row_start = char_cursor;
            let row_chars = placed.row.glyphs.len();
            char_cursor += row_chars + usize::from(placed.ends_with_newline);
            let from = rel_lo.max(row_start);
            let to = rel_hi.min(row_start + row_chars);
            if from >= to {
                continue;
            }
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            for glyph in placed
                .row
                .glyphs
                .get((from - row_start)..(to - row_start))
                .unwrap_or_default()
            {
                min_x = min_x.min(glyph.pos.x);
                max_x = max_x.max(glyph.pos.x + glyph.advance_width);
            }
            if !min_x.is_finite() || max_x <= min_x {
                continue;
            }
            let rect = Rect::from_min_max(
                segment.origin + Vec2::new(min_x, placed.pos.y),
                segment.origin + Vec2::new(max_x, placed.pos.y + placed.row.size.y),
            )
            .intersect(segment.rect);
            if rect.width() > 0.0 && rect.height() > 0.0 {
                painter.rect_filled(rect, CornerRadius::same(2), fill);
                bounds = bounds.union(rect);
            }
        }
    }
    bounds.is_positive().then_some(bounds)
}

fn paint_handle(ui: &Ui, cursor: Rect) -> Rect {
    let center = Pos2::new(cursor.center().x, cursor.bottom() + HANDLE_OFFSET);
    let painter = ui.painter();
    painter.line_segment(
        [
            Pos2::new(center.x, cursor.bottom()),
            Pos2::new(center.x, center.y - HANDLE_RADIUS),
        ],
        Stroke::new(2.0, theme::brand()),
    );
    painter.circle(
        center,
        HANDLE_RADIUS,
        theme::brand(),
        Stroke::new(1.5, Color32::WHITE),
    );
    Rect::from_center_size(center, Vec2::splat(HANDLE_HIT))
}

fn char_rect(segments: &[Segment], index: usize) -> Option<Rect> {
    let segment = segments.iter().find(|segment| {
        index >= segment.char_base && index <= segment.char_base + segment.char_len
    })?;
    let local = egui::text::CCursor::new(index - segment.char_base);
    let rect = segment.galley.pos_from_cursor(local);
    Some(Rect::from_min_max(
        segment.origin + rect.min.to_vec2(),
        segment.origin + rect.max.to_vec2(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::message::{MessageContent, MessageView, TextContent};
    use eframe::egui::{Modifiers, PointerButton, RawInput, TouchDeviceId, TouchId};

    fn selected_text_for_sample(
        text: &str,
        anchor: usize,
        focus: usize,
    ) -> Option<(String, usize)> {
        slice_trimmed(text, anchor.min(focus)..anchor.max(focus))
    }

    #[test]
    fn selected_text_trims_and_reports_utf16_position() {
        let text = "  hi 😀  ";
        let (value, position) =
            selected_text_for_sample(text, 0, text.chars().count()).expect("有选中文本");
        assert_eq!(value, "hi 😀");
        assert_eq!(position, 2);
    }

    #[test]
    fn selected_text_keeps_inner_spaces() {
        let text = "a  b";
        let (value, _) = selected_text_for_sample(text, 0, 4).expect("有选中文本");
        assert_eq!(value, "a  b");
    }

    #[test]
    fn collapsed_selection_has_no_text() {
        assert!(selected_text_for_sample("hello", 2, 2).is_none());
    }

    #[test]
    fn word_range_expands_ascii_word_only() {
        assert_eq!(word_range("hello world", 1), 0..5);
        assert_eq!(word_range("hello world", 6), 6..11);
        assert_eq!(word_range("hi, there", 1), 0..2);
        assert_eq!(word_range("hi, there", 2), 2..3);
    }

    #[test]
    fn word_range_selects_one_cjk_character() {
        assert_eq!(word_range("你好世界", 2), 2..3);
    }

    #[test]
    fn word_range_on_whitespace_is_one_character() {
        assert_eq!(word_range("a b", 1), 1..2);
    }

    #[test]
    fn toolbar_sits_above_the_selection() {
        let pane = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let anchor = Rect::from_min_size(Pos2::new(100.0, 200.0), Vec2::new(200.0, 20.0));
        let pos = toolbar_pos(pane, anchor, toolbar_width(true), TOOLBAR_H);
        assert_eq!(pos.y, 200.0 - TOOLBAR_GAP - TOOLBAR_H);
        assert_eq!(pos.x, 200.0 - toolbar_width(true) * 0.5);
    }

    #[test]
    fn toolbar_drops_below_when_top_is_tight() {
        let pane = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let anchor = Rect::from_min_size(Pos2::new(100.0, 2.0), Vec2::new(200.0, 20.0));
        let pos = toolbar_pos(pane, anchor, toolbar_width(true), TOOLBAR_H);
        assert_eq!(pos.y, 22.0 + TOOLBAR_BELOW_GAP);
    }

    #[test]
    fn toolbar_stays_inside_pane() {
        let pane = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let anchor = Rect::from_min_size(Pos2::new(700.0, 300.0), Vec2::new(80.0, 20.0));
        let pos = toolbar_pos(pane, anchor, toolbar_width(true), TOOLBAR_H);
        assert_eq!(pos.x, 800.0 - TOOLBAR_MARGIN - toolbar_width(true));
    }

    #[test]
    fn toolbar_has_no_close_button() {
        // 复制(74) + 引用(74) + 全选(92) + 间距 2×2 + 内边距 12 = 256；没有隐藏的关闭钮占位。
        assert_eq!(toolbar_width(true), 256.0);
        // 不可引用（Saved / Secret）：复制(74) + 全选(92) + 间距 2 + 内边距 12 = 180。
        assert_eq!(toolbar_width(false), 180.0);
    }

    fn text_message(id: i64, text: &str) -> MessageView {
        MessageView {
            id,
            content: MessageContent::Text(TextContent {
                text: text.to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn run_text(ctx: &Context, msg: &MessageView, input: RawInput) {
        let mut output = ctx.run_ui(input, |ui| {
            crate::ui::pages::message::text::draw(ui, msg);
        });
        output.textures_delta.clear();
    }

    fn raw_input(time: f64, events: Vec<Event>) -> RawInput {
        RawInput {
            time: Some(time),
            events,
            ..Default::default()
        }
    }

    fn touch_event(phase: TouchPhase, pos: Pos2) -> Event {
        Event::Touch {
            device_id: TouchDeviceId(0),
            id: TouchId(0),
            phase,
            pos,
            force: None,
        }
    }

    fn pointer_primary(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn pointer_secondary(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn mouse_drag_selects_message_text() {
        let ctx = Context::default();
        let _ = crate::theme::setup(&ctx);
        let msg = text_message(77, "hello world");
        run_text(&ctx, &msg, raw_input(0.0, Vec::new()));
        let body = body_rect_for(&ctx, msg.id).expect("正文矩形");
        let start = body.left_center() + Vec2::new(2.0, 0.0);
        let end = body.right_center() - Vec2::new(2.0, 0.0);

        run_text(
            &ctx,
            &msg,
            raw_input(
                0.1,
                vec![Event::PointerMoved(start), pointer_primary(start, true)],
            ),
        );
        run_text(
            &ctx,
            &msg,
            raw_input(0.2, vec![Event::PointerMoved(start + Vec2::new(24.0, 0.0))]),
        );
        run_text(&ctx, &msg, raw_input(0.3, vec![Event::PointerMoved(end)]));
        run_text(
            &ctx,
            &msg,
            raw_input(0.4, vec![pointer_primary(end, false)]),
        );

        let (text, position) = selected_text_for(&ctx, msg.id).expect("拖拽后应有选区");
        assert!(text.starts_with("hello"), "应选中正文：{text:?}");
        assert_eq!(position, 0);

        // 右键不移动：不能把已有选区压成光标位置（菜单还要拿它做「引用」）。
        let inside = body.center();
        run_text(
            &ctx,
            &msg,
            raw_input(0.5, vec![pointer_secondary(inside, true)]),
        );
        run_text(
            &ctx,
            &msg,
            raw_input(0.6, vec![pointer_secondary(inside, false)]),
        );
        assert!(
            selected_text_for(&ctx, msg.id).is_some(),
            "右键不应清掉/折叠已有选区"
        );
    }

    #[test]
    fn copy_shortcut_copies_active_message_selection() {
        let ctx = Context::default();
        let _ = crate::theme::setup(&ctx);
        let msg = text_message(78, "hello world");
        run_text(&ctx, &msg, raw_input(0.0, Vec::new()));
        let body = body_rect_for(&ctx, msg.id).expect("正文矩形");
        let start = body.left_center() + Vec2::new(2.0, 0.0);
        let end = body.right_center() - Vec2::new(2.0, 0.0);

        run_text(
            &ctx,
            &msg,
            raw_input(
                0.1,
                vec![Event::PointerMoved(start), pointer_primary(start, true)],
            ),
        );
        run_text(
            &ctx,
            &msg,
            raw_input(0.2, vec![Event::PointerMoved(start + Vec2::new(24.0, 0.0))]),
        );
        run_text(&ctx, &msg, raw_input(0.3, vec![Event::PointerMoved(end)]));
        run_text(
            &ctx,
            &msg,
            raw_input(0.4, vec![pointer_primary(end, false)]),
        );
        let (expected, _) = selected_text_for(&ctx, msg.id).expect("拖拽后应有选区");

        let mut output = ctx.run_ui(raw_input(0.5, vec![Event::Copy]), |ui| {
            assert!(handle_copy_shortcut(ui.ctx()), "应消费通用复制事件");
            assert!(
                !ui.input(|input| input
                    .events
                    .iter()
                    .any(|event| matches!(event, Event::Copy))),
                "复制事件应在控件处理前被消费"
            );
            crate::ui::pages::message::text::draw(ui, &msg);
        });
        output.textures_delta.clear();
        let copied: Vec<&str> = output
            .platform_output
            .commands
            .iter()
            .filter_map(|command| match command {
                egui::OutputCommand::CopyText(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(copied, vec![expected.as_str()]);
        assert!(
            selected_text_for(&ctx, msg.id).is_some(),
            "快捷键复制后保留选区"
        );
    }

    #[test]
    fn copy_shortcut_leaves_event_for_widgets_without_selection() {
        let ctx = Context::default();
        let mut output = ctx.run_ui(raw_input(0.0, vec![Event::Copy]), |ui| {
            assert!(!handle_copy_shortcut(ui.ctx()));
            assert!(
                ui.input(|input| input
                    .events
                    .iter()
                    .any(|event| matches!(event, Event::Copy))),
                "没有消息选区时不能拦截其他控件的复制事件"
            );
        });
        output.textures_delta.clear();
        assert!(!output
            .platform_output
            .commands
            .iter()
            .any(|command| matches!(command, egui::OutputCommand::CopyText(_))));
    }

    #[test]
    fn touch_toolbar_is_anchored_to_the_selection() {
        let ctx = Context::default();
        let _ = crate::theme::setup(&ctx);
        let msg = text_message(99, "hello world");
        run_text(&ctx, &msg, raw_input(0.0, Vec::new()));
        let body = body_rect_for(&ctx, msg.id).expect("正文矩形");
        let start = body.left_center() + Vec2::new(2.0, 0.0);
        let end = body.right_center() - Vec2::new(2.0, 0.0);
        run_text(
            &ctx,
            &msg,
            raw_input(
                0.1,
                vec![Event::PointerMoved(start), pointer_primary(start, true)],
            ),
        );
        run_text(
            &ctx,
            &msg,
            raw_input(0.2, vec![Event::PointerMoved(start + Vec2::new(24.0, 0.0))]),
        );
        run_text(&ctx, &msg, raw_input(0.3, vec![Event::PointerMoved(end)]));
        run_text(
            &ctx,
            &msg,
            raw_input(0.4, vec![pointer_primary(end, false)]),
        );
        with_store(&ctx, |store| {
            if let Some(selection) = store.selection.as_mut() {
                selection.mode = Mode::Touch;
            }
        });

        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            let pane = ui.max_rect();
            crate::ui::pages::message::text::draw(ui, &msg);
            toolbar(ui, pane);
        });
        output.textures_delta.clear();

        let store = snapshot(&ctx);
        let selection_rect = store.selection_rect.expect("选区矩形");
        let toolbar_rect = store.toolbar_rect;
        assert!(toolbar_rect.is_positive(), "工具条应该画出来");
        assert!(
            toolbar_rect.top() >= selection_rect.bottom() + HANDLE_HIT,
            "正文在顶部时工具条应贴在选区下方，实际选区 {:?} 工具条 {:?}",
            selection_rect,
            toolbar_rect
        );
    }

    #[test]
    fn touch_long_press_selects_a_word() {
        let ctx = Context::default();
        let _ = crate::theme::setup(&ctx);
        let msg = text_message(88, "hello world");
        run_text(&ctx, &msg, raw_input(0.0, Vec::new()));
        let body = body_rect_for(&ctx, msg.id).expect("正文矩形");
        let at = body.left_center() + Vec2::new(2.0, 0.0);

        run_text(
            &ctx,
            &msg,
            raw_input(
                0.0,
                vec![
                    touch_event(TouchPhase::Start, at),
                    Event::PointerMoved(at),
                    pointer_primary(at, true),
                ],
            ),
        );
        run_text(
            &ctx,
            &msg,
            raw_input(
                0.2,
                vec![touch_event(TouchPhase::Move, at), Event::PointerMoved(at)],
            ),
        );
        run_text(
            &ctx,
            &msg,
            raw_input(
                0.6,
                vec![touch_event(TouchPhase::Move, at), Event::PointerMoved(at)],
            ),
        );

        let (text, _) = selected_text_for(&ctx, msg.id).expect("长按后应选词");
        assert_eq!(text, "hello");
        assert!(has_selection(&ctx, msg.id));

        // 长按后不松手直接往右拖：选区跟着手指扩到整句。
        let end = body.right_center() - Vec2::new(2.0, 0.0);
        run_text(
            &ctx,
            &msg,
            raw_input(
                0.65,
                vec![touch_event(TouchPhase::Move, end), Event::PointerMoved(end)],
            ),
        );
        let (text, _) = selected_text_for(&ctx, msg.id).expect("拖拽后仍有选区");
        assert_eq!(text, "hello world", "长按后拖动应继续扩选");

        run_text(
            &ctx,
            &msg,
            raw_input(
                0.7,
                vec![
                    touch_event(TouchPhase::End, at),
                    pointer_primary(at, false),
                    Event::PointerGone,
                ],
            ),
        );
        assert!(
            has_selection(&ctx, msg.id),
            "松手后选区应保留，等待工具条操作"
        );
    }

    /// 长按选第一个词并松手，返回正文矩形与松手后的手柄命中区。
    fn select_first_word_by_long_press(ctx: &Context, msg: &MessageView) -> (Rect, (Rect, Rect)) {
        let body = body_rect_for(ctx, msg.id).expect("正文矩形");
        let at = body.left_center() + Vec2::new(2.0, 0.0);
        run_text(
            ctx,
            msg,
            raw_input(
                0.0,
                vec![
                    touch_event(TouchPhase::Start, at),
                    Event::PointerMoved(at),
                    pointer_primary(at, true),
                ],
            ),
        );
        run_text(
            ctx,
            msg,
            raw_input(
                0.3,
                vec![touch_event(TouchPhase::Move, at), Event::PointerMoved(at)],
            ),
        );
        run_text(
            ctx,
            msg,
            raw_input(
                0.6,
                vec![touch_event(TouchPhase::Move, at), Event::PointerMoved(at)],
            ),
        );
        assert_eq!(
            selected_text_for(ctx, msg.id).map(|(text, _)| text),
            Some("hello".to_string()),
            "长按后应选中 hello"
        );
        run_text(
            ctx,
            msg,
            raw_input(
                0.7,
                vec![
                    touch_event(TouchPhase::End, at),
                    pointer_primary(at, false),
                    Event::PointerGone,
                ],
            ),
        );
        let hits = snapshot(ctx).handle_hits.expect("松手后应画出手柄命中区");
        (body, hits)
    }

    #[test]
    fn touch_long_press_selection_survives_stationary_frames() {
        let ctx = Context::default();
        let _ = crate::theme::setup(&ctx);
        let msg = text_message(188, "hello world");
        run_text(&ctx, &msg, raw_input(0.0, Vec::new()));
        let body = body_rect_for(&ctx, msg.id).expect("正文矩形");
        let at = body.left_center() + Vec2::new(2.0, 0.0);
        run_text(
            &ctx,
            &msg,
            raw_input(
                0.0,
                vec![
                    touch_event(TouchPhase::Start, at),
                    Event::PointerMoved(at),
                    pointer_primary(at, true),
                ],
            ),
        );
        run_text(
            &ctx,
            &msg,
            raw_input(
                0.3,
                vec![touch_event(TouchPhase::Move, at), Event::PointerMoved(at)],
            ),
        );
        run_text(
            &ctx,
            &msg,
            raw_input(
                0.6,
                vec![touch_event(TouchPhase::Move, at), Event::PointerMoved(at)],
            ),
        );
        assert_eq!(
            selected_text_for(&ctx, msg.id).map(|(text, _)| text),
            Some("hello".to_string())
        );
        // 真实设备上手指静止按住时仍会有定时重绘帧：选区不能被压回按下点。
        for t in [0.7_f64, 0.9, 1.2, 1.5] {
            run_text(
                &ctx,
                &msg,
                raw_input(
                    t,
                    vec![touch_event(TouchPhase::Move, at), Event::PointerMoved(at)],
                ),
            );
            assert_eq!(
                selected_text_for(&ctx, msg.id).map(|(text, _)| text),
                Some("hello".to_string()),
                "静止按住第 {t}s 帧时选词不能塌掉"
            );
        }
        // 之后真正拖动仍能扩选。
        let end = body.right_center() - Vec2::new(2.0, 0.0);
        run_text(
            &ctx,
            &msg,
            raw_input(
                1.6,
                vec![touch_event(TouchPhase::Move, end), Event::PointerMoved(end)],
            ),
        );
        assert_eq!(
            selected_text_for(&ctx, msg.id).map(|(text, _)| text),
            Some("hello world".to_string())
        );
    }

    #[test]
    fn touch_start_handle_drag_follows_finger_instead_of_jumping() {
        let ctx = Context::default();
        let _ = crate::theme::setup(&ctx);
        let msg = text_message(189, "hello world");
        run_text(&ctx, &msg, raw_input(0.0, Vec::new()));
        let (body, hits) = select_first_word_by_long_press(&ctx, &msg);
        let handle = hits.0.center();
        // 按在 Start 手柄上（位于正文下方 11pt）：按下帧不能改选区。
        run_text(
            &ctx,
            &msg,
            raw_input(
                0.8,
                vec![
                    touch_event(TouchPhase::Start, handle),
                    Event::PointerMoved(handle),
                    pointer_primary(handle, true),
                ],
            ),
        );
        assert_eq!(
            selected_text_for(&ctx, msg.id).map(|(text, _)| text),
            Some("hello".to_string()),
            "只按住手柄不改选区"
        );
        // 往右拖一点（仍远在正文下方）：目标光标应跟随手指水平位置，落在 hello 内部，
        // 而不是因为手柄圆心在末行下方 5pt 之外被 cursor_from_pos 直接判成整段末尾。
        let dx = body.width() * 0.12;
        let moved = handle + Vec2::new(dx, 0.0);
        run_text(
            &ctx,
            &msg,
            raw_input(
                0.85,
                vec![
                    touch_event(TouchPhase::Move, moved),
                    Event::PointerMoved(moved),
                ],
            ),
        );
        let (text, _) = selected_text_for(&ctx, msg.id).expect("拖手柄后选区仍在");
        assert!(
            text != "hello" && "hello".ends_with(&text),
            "拖 Start 手柄应把选区起点右移到 hello 内部，实际选中 {text:?}"
        );
    }

    #[test]
    fn touch_end_handle_drag_shrinks_instead_of_jumping_to_end() {
        let ctx = Context::default();
        let _ = crate::theme::setup(&ctx);
        let msg = text_message(190, "hello world");
        run_text(&ctx, &msg, raw_input(0.0, Vec::new()));
        let (body, hits) = select_first_word_by_long_press(&ctx, &msg);
        let handle = hits.1.center();
        run_text(
            &ctx,
            &msg,
            raw_input(
                0.8,
                vec![
                    touch_event(TouchPhase::Start, handle),
                    Event::PointerMoved(handle),
                    pointer_primary(handle, true),
                ],
            ),
        );
        let dx = body.width() * 0.12;
        let moved = handle - Vec2::new(dx, 0.0);
        run_text(
            &ctx,
            &msg,
            raw_input(
                0.85,
                vec![
                    touch_event(TouchPhase::Move, moved),
                    Event::PointerMoved(moved),
                ],
            ),
        );
        let (text, _) = selected_text_for(&ctx, msg.id).expect("拖手柄后选区仍在");
        assert!(
            text != "hello" && "hello".starts_with(&text),
            "拖 End 手柄应把选区终点左移到 hello 内部，实际选中 {text:?}"
        );
    }

    #[test]
    fn active_touch_selection_claims_scroll_gestures_inside_its_body_and_handles() {
        let ctx = Context::default();
        let _ = crate::theme::setup(&ctx);
        let msg = text_message(191, "hello world");
        run_text(&ctx, &msg, raw_input(0.0, Vec::new()));
        let body = body_rect_for(&ctx, msg.id).expect("正文矩形");
        assert!(!captures_touch(&ctx, body.center()), "没有选区时不接管触摸");
        let (_body, hits) = select_first_word_by_long_press(&ctx, &msg);
        assert!(
            captures_touch(&ctx, body.center()),
            "选区正文上的拖动归选区"
        );
        assert!(captures_touch(&ctx, hits.0.center()), "手柄拖动归选区");
        assert!(captures_touch(&ctx, hits.1.center()), "另一端手柄也归选区");
        assert!(
            !captures_touch(&ctx, body.left_top() + Vec2::new(-30.0, -30.0)),
            "选区外仍可滚动列表"
        );
    }

    /// 多消息纵向排版（与真实消息列表相同：after_frame 在绘制之前调用、依次画每条消息）。
    fn run_messages(ctx: &Context, messages: &[MessageView], mut input: RawInput) {
        if input.screen_rect.is_none() {
            input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(520.0, 900.0)));
        }
        let mut output = ctx.run_ui(input, |ui| {
            after_frame(ui.ctx());
            for (index, msg) in messages.iter().enumerate() {
                if index > 0 {
                    ui.add_space(18.0);
                }
                crate::ui::pages::message::text::draw(ui, msg);
            }
        });
        output.textures_delta.clear();
    }

    fn touch_gesture(phase: TouchPhase, pos: Pos2, pressed: Option<bool>) -> Vec<Event> {
        let mut events = vec![touch_event(phase, pos)];
        if phase != TouchPhase::Cancel {
            events.push(Event::PointerMoved(pos));
        }
        if let Some(pressed) = pressed {
            events.push(pointer_primary(pos, pressed));
        }
        if phase == TouchPhase::End {
            events.push(Event::PointerGone);
        }
        events
    }

    /// 选区只允许落在按下选词的那一条消息里。
    /// 拖 End 手柄到第二条消息（甚至拖到第二条下方），只能把第一条的选区夹到末尾，
    /// 不能把第二条消息的正文选进来。
    #[test]
    fn touch_end_handle_drag_never_selects_the_next_message() {
        let ctx = Context::default();
        let _ = crate::theme::setup(&ctx);
        let first = text_message(201, "hello world");
        let second = text_message(202, "second line");
        let messages = vec![first.clone(), second.clone()];
        run_messages(&ctx, &messages, raw_input(0.0, Vec::new()));
        let first_body = body_rect_for(&ctx, first.id).expect("第一条正文矩形");
        let second_body = body_rect_for(&ctx, second.id).expect("第二条正文矩形");
        assert!(
            second_body.top() > first_body.bottom(),
            "两条消息应上下排列：first={first_body:?} second={second_body:?}"
        );

        // 长按第一条选中 hello。
        let at = first_body.left_center() + Vec2::new(2.0, 0.0);
        run_messages(
            &ctx,
            &messages,
            raw_input(0.1, touch_gesture(TouchPhase::Start, at, Some(true))),
        );
        for t in [0.3_f64, 0.6] {
            run_messages(
                &ctx,
                &messages,
                raw_input(t, touch_gesture(TouchPhase::Move, at, None)),
            );
        }
        run_messages(
            &ctx,
            &messages,
            raw_input(0.7, touch_gesture(TouchPhase::End, at, Some(false))),
        );
        let selection = snapshot(&ctx).selection.expect("长按后应有选区");
        assert_eq!(
            selected_text_all(&ctx, &selection).as_deref(),
            Some("hello")
        );

        // 按住 End 手柄往下拖到第二条消息正中。
        let hits = snapshot(&ctx).handle_hits.expect("应有手柄命中区");
        let handle = hits.1.center();
        run_messages(
            &ctx,
            &messages,
            raw_input(0.8, touch_gesture(TouchPhase::Start, handle, Some(true))),
        );
        let finger = second_body.left_center() + Vec2::new(second_body.width() * 0.55, 0.0);
        run_messages(
            &ctx,
            &messages,
            raw_input(0.85, touch_gesture(TouchPhase::Move, finger, None)),
        );
        let selection = snapshot(&ctx).selection.expect("拖到第二条消息上选区仍在");
        let all = selected_text_all(&ctx, &selection).expect("选区应能拼出文本");
        assert!(
            all.starts_with("hello") && !all.contains("second"),
            "选区不能跨到第二条消息：实际 {all:?}"
        );
        assert_eq!(
            selection.anchor.message_id, first.id,
            "选区锚点必须留在第一条消息"
        );
        assert_eq!(
            selection.focus.message_id, first.id,
            "选区焦点不能被拖到第二条消息"
        );
        assert!(
            !has_selection(&ctx, second.id) && selected_text_for(&ctx, second.id).is_none(),
            "第二条消息不应有选区 / 高亮"
        );
        // 继续拖到第二条消息下方：只能夹到第一条末尾。
        let below = Pos2::new(finger.x, second_body.bottom() + 80.0);
        run_messages(
            &ctx,
            &messages,
            raw_input(0.9, touch_gesture(TouchPhase::Move, below, None)),
        );
        let selection = snapshot(&ctx).selection.expect("继续下拖后选区仍在");
        assert_eq!(
            selected_text_all(&ctx, &selection).as_deref(),
            Some("hello world"),
            "拖出第一条消息后最多选到第一条末尾，不能选别的消息"
        );
        assert!(!has_selection(&ctx, second.id));
        run_messages(
            &ctx,
            &messages,
            raw_input(0.95, touch_gesture(TouchPhase::End, below, Some(false))),
        );
        let selection = snapshot(&ctx).selection.expect("松手后选区应保留");
        assert_eq!(
            selected_text_all(&ctx, &selection).as_deref(),
            Some("hello world")
        );
        assert_eq!(selection.focus.message_id, first.id);
    }

    /// 回归：拖 Start 手柄往上到第一条消息，只能把第二条消息的起点夹到开头，
    /// 不会把第一条消息的正文选进来。
    #[test]
    fn touch_start_handle_drag_never_selects_the_previous_message() {
        let ctx = Context::default();
        let _ = crate::theme::setup(&ctx);
        let first = text_message(211, "previous note");
        let second = text_message(212, "hello world");
        let messages = vec![first.clone(), second.clone()];
        run_messages(&ctx, &messages, raw_input(0.0, Vec::new()));
        let first_body = body_rect_for(&ctx, first.id).expect("第一条正文矩形");
        let second_body = body_rect_for(&ctx, second.id).expect("第二条正文矩形");

        // 长按第二条选 hello。
        let at = second_body.left_center() + Vec2::new(2.0, 0.0);
        run_messages(
            &ctx,
            &messages,
            raw_input(0.1, touch_gesture(TouchPhase::Start, at, Some(true))),
        );
        for t in [0.3_f64, 0.6] {
            run_messages(
                &ctx,
                &messages,
                raw_input(t, touch_gesture(TouchPhase::Move, at, None)),
            );
        }
        run_messages(
            &ctx,
            &messages,
            raw_input(0.7, touch_gesture(TouchPhase::End, at, Some(false))),
        );
        let hits = snapshot(&ctx).handle_hits.expect("应有手柄命中区");
        let handle = hits.0.center();
        run_messages(
            &ctx,
            &messages,
            raw_input(0.8, touch_gesture(TouchPhase::Start, handle, Some(true))),
        );
        let finger = first_body.left_center() + Vec2::new(first_body.width() * 0.6, 0.0);
        run_messages(
            &ctx,
            &messages,
            raw_input(0.85, touch_gesture(TouchPhase::Move, finger, None)),
        );
        let selection = snapshot(&ctx).selection.expect("向上拖后选区仍在");
        let all = selected_text_all(&ctx, &selection).expect("选区应能拼出文本");
        assert!(
            !all.contains("previous") && !all.contains("note"),
            "向上拖不能把第一条消息的正文选进来：实际 {all:?}"
        );
        assert_eq!(
            all, "hello",
            "起点本来就在第二条开头，往上拖出消息不能把起点挪到第一条、也不能把选区扩成整句：实际 {all:?}"
        );
        assert_eq!(
            selection.anchor.message_id, second.id,
            "选区锚点必须留在第二条消息"
        );
        assert_eq!(
            selection.focus.message_id, second.id,
            "选区焦点必须留在第二条消息"
        );
        assert!(
            !has_selection(&ctx, first.id) && selected_text_for(&ctx, first.id).is_none(),
            "第一条消息不应有选区 / 高亮"
        );
        // 再拖到第一条上方：同样只夹到第二条开头，不会跳消息。
        let above = Pos2::new(finger.x, first_body.top() - 60.0);
        run_messages(
            &ctx,
            &messages,
            raw_input(0.9, touch_gesture(TouchPhase::Move, above, None)),
        );
        let selection = snapshot(&ctx).selection.expect("向上拖出屏幕后选区仍在");
        assert_eq!(
            selected_text_all(&ctx, &selection).as_deref(),
            Some("hello")
        );
        assert_eq!(selection.anchor.message_id, second.id);
        assert!(!has_selection(&ctx, first.id));
    }

    /// 回归：长按选词后不松手直接拖到第二条消息，也只能在第一条消息内扩选（夹到末尾），
    /// 不能把相邻消息选进来。
    #[test]
    fn touch_long_press_drag_without_release_stays_in_the_pressed_message() {
        let ctx = Context::default();
        let _ = crate::theme::setup(&ctx);
        let first = text_message(221, "hello world");
        let second = text_message(222, "second line");
        let messages = vec![first.clone(), second.clone()];
        run_messages(&ctx, &messages, raw_input(0.0, Vec::new()));
        let first_body = body_rect_for(&ctx, first.id).expect("第一条正文矩形");
        let second_body = body_rect_for(&ctx, second.id).expect("第二条正文矩形");
        let at = first_body.left_center() + Vec2::new(2.0, 0.0);
        run_messages(
            &ctx,
            &messages,
            raw_input(0.1, touch_gesture(TouchPhase::Start, at, Some(true))),
        );
        for t in [0.3_f64, 0.6] {
            run_messages(
                &ctx,
                &messages,
                raw_input(t, touch_gesture(TouchPhase::Move, at, None)),
            );
        }
        assert_eq!(
            selected_text_for(&ctx, first.id).map(|(text, _)| text),
            Some("hello".to_string())
        );
        // 不松手直接把手指拖到第二条消息正中。
        let finger = second_body.left_center() + Vec2::new(second_body.width() * 0.55, 0.0);
        run_messages(
            &ctx,
            &messages,
            raw_input(0.65, touch_gesture(TouchPhase::Move, finger, None)),
        );
        let selection = snapshot(&ctx).selection.expect("不松手拖动后选区仍在");
        let all = selected_text_all(&ctx, &selection).expect("选区应能拼出文本");
        assert_eq!(
            all, "hello world",
            "拖到第二条消息上只能把第一条的选区夹到末尾，不能选第二条：实际 {all:?}"
        );
        assert_eq!(selection.anchor.message_id, first.id);
        assert_eq!(selection.focus.message_id, first.id);
        assert!(
            !has_selection(&ctx, second.id) && selected_text_for(&ctx, second.id).is_none(),
            "第二条消息不应被选中"
        );
        run_messages(
            &ctx,
            &messages,
            raw_input(0.75, touch_gesture(TouchPhase::End, finger, Some(false))),
        );
        let selection = snapshot(&ctx).selection.expect("松手后选区应保留");
        assert_eq!(
            selected_text_all(&ctx, &selection).as_deref(),
            Some("hello world")
        );
        assert!(!has_selection(&ctx, second.id));
    }
}
