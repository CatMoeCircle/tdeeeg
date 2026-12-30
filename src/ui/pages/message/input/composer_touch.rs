//! 输入框触控选区：长按选词、两端手柄、选区工具条与实体快捷入口。
//!
//! 输入区仍以 `TextEdit` 作为文本编辑器（保留 IME / 撤销 / AccessKit），本模块只补
//! 它缺少的触控层：
//! - 500ms 长按选完整字素簇 / custom emoji 实体；
//! - 44pt 命中区的两端手柄与选区拖动；
//! - 复制 / 剪切 / 粘贴 / 全选 / 格式面板；
//! - 把选区写回 `TextEditState`，让原生复制、继续输入和实体 byte range 共用一份真源。

use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{
    self,
    text::{CCursor, CCursorRange},
    Color32, Context, CornerRadius, Event, Id, PointerButton, Pos2, Rect, Stroke, TouchId,
    TouchPhase, Ui, Vec2,
};

use crate::store::draft_format::{self, DraftEdit, DraftFormat, FormatKind};
use crate::theme;
use crate::ui::components::icons::{self, Icon};

use super::FormatAction;

const LONG_PRESS_SECS: f64 = crate::ui::components::touch::LONG_PRESS_SECS;
const LONG_PRESS_MOVE_TOL: f32 = crate::ui::components::touch::LONG_PRESS_MOVE_TOL;
const DRAG_START_TOL: f32 = 6.0;
const HANDLE_DRAG_START_TOL: f32 = 3.0;
const HANDLE_RADIUS: f32 = 8.0;
const HANDLE_HIT: f32 = 44.0;
const HANDLE_OFFSET: f32 = 11.0;
const TOOLBAR_BUTTON_H: f32 = 44.0;
const TOOLBAR_GAP: f32 = 2.0;
const TOOLBAR_PAD: f32 = 6.0;
const TOOLBAR_MARGIN: f32 = 8.0;
const TOOLBAR_SELECTION_GAP: f32 = 8.0;
const HANDLE_BELOW_GAP: f32 = 24.0;
const FORMAT_CELL_H: f32 = 44.0;
const FORMAT_GAP: f32 = 4.0;
const FORMAT_COLS: usize = 2;
const CONTROL_TAP_SLOP: f32 = 12.0;

fn state_id() -> Id {
    Id::unique("tdeeeg-composer-touch-state")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolbarAction {
    Copy,
    Cut,
    Paste,
    SelectAll,
    ToggleFormats,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Toolbar(ToolbarAction),
    Format(FormatMenuAction),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FormatMenuAction {
    Toggle(FormatKind),
    InsertDate,
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GestureKind {
    Wait,
    LongPress,
    BodyDrag,
    Handle(Handle),
    Control,
}

#[derive(Clone, Copy, Debug)]
struct Gesture {
    kind: GestureKind,
    origin: Pos2,
    moved: bool,
    press_control: Option<Control>,
}

#[derive(Clone, Copy, Debug)]
struct Selection {
    anchor: usize,
    focus: usize,
}

impl Selection {
    fn range(self) -> Range<usize> {
        if self.anchor <= self.focus {
            self.anchor..self.focus
        } else {
            self.focus..self.anchor
        }
    }
}

#[derive(Clone)]
struct State {
    session_key: Option<i64>,
    gesture: Option<Gesture>,
    touch_id: Option<TouchId>,
    pending_tap: Option<Pos2>,
    wait_started_at: f64,
    selection: Option<Selection>,
    pending_control: Option<Control>,
    format_open: bool,
    pointer: Option<Pos2>,
    field_rect: Rect,
    pill_rect: Rect,
    selection_rect: Rect,
    toolbar_rect: Rect,
    format_rect: Rect,
    toolbar_hits: Vec<(Rect, Control)>,
    format_hits: Vec<(Rect, Control)>,
    handle_hits: Option<(Rect, Rect)>,
    handle_anchors: Option<(Pos2, Pos2)>,
    handle_grab: Option<Vec2>,
    suppress_keyboard: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            session_key: None,
            gesture: None,
            touch_id: None,
            pending_tap: None,
            wait_started_at: 0.0,
            selection: None,
            pending_control: None,
            format_open: false,
            pointer: None,
            field_rect: Rect::NOTHING,
            pill_rect: Rect::NOTHING,
            selection_rect: Rect::NOTHING,
            toolbar_rect: Rect::NOTHING,
            format_rect: Rect::NOTHING,
            toolbar_hits: Vec::new(),
            format_hits: Vec::new(),
            handle_hits: None,
            handle_anchors: None,
            handle_grab: None,
            suppress_keyboard: false,
        }
    }
}

pub(super) struct Prepared {
    pub interactive: bool,
}

pub(super) struct Outcome {
    pub edits: Vec<DraftEdit>,
    pub format_action: Option<FormatAction>,
    pub pasted_image: bool,
    pub pasted_files: Vec<PathBuf>,
}

fn with_state<R>(ctx: &Context, f: impl FnOnce(&mut State) -> R) -> R {
    ctx.data_mut(|data| {
        let state = data.get_temp_mut_or_default::<State>(state_id());
        f(state)
    })
}

fn snapshot(ctx: &Context) -> State {
    ctx.data(|data| data.get_temp::<State>(state_id()).unwrap_or_default())
}

fn clear_selection(state: &mut State) {
    state.selection = None;
    state.format_open = false;
    state.format_rect = Rect::NOTHING;
    state.format_hits.clear();
    state.toolbar_hits.clear();
    state.toolbar_rect = Rect::NOTHING;
    state.selection_rect = Rect::NOTHING;
    state.handle_hits = None;
    state.handle_anchors = None;
    state.handle_grab = None;
}

fn set_suppress(state: &mut State) {
    state.suppress_keyboard = state.selection.is_some()
        || state.gesture.is_some_and(|gesture| {
            matches!(gesture.kind, GestureKind::Wait | GestureKind::LongPress)
        });
}

/// 从消息列表滚动区起手的触摸被输入条接管：整条胶囊（按钮 + 文本区）与子控件都不滚动消息。
pub(crate) fn captures_touch(ctx: &Context, start: Pos2) -> bool {
    let state = snapshot(ctx);
    state.pill_rect.contains(start)
        || state.toolbar_rect.contains(start)
        || state.format_rect.contains(start)
        || state.handle_hits.is_some_and(|(a, b)| {
            (a.is_positive() && a.contains(start)) || (b.is_positive() && b.contains(start))
        })
}

/// Android 长按选词 / 选区操作期间暂缓弹软键盘，普通轻点抬手后再弹。
#[cfg(target_os = "android")]
pub(crate) fn suppresses_soft_keyboard(ctx: &Context) -> bool {
    snapshot(ctx).suppress_keyboard
}

/// 切换会话 / 发送后清掉旧选区。
pub(crate) fn invalidate(ctx: &Context) {
    with_state(ctx, |state| {
        clear_selection(state);
        state.gesture = None;
        state.touch_id = None;
        state.pending_tap = None;
        state.pending_control = None;
        state.suppress_keyboard = false;
    });
}

fn control_at(state: &State, pos: Pos2) -> Option<Control> {
    state
        .format_hits
        .iter()
        .chain(state.toolbar_hits.iter())
        .find_map(|(rect, control)| (rect.expand(4.0).contains(pos)).then_some(*control))
}

fn handle_at(state: &State, origin: Pos2) -> Option<Handle> {
    let (start, end) = state.handle_hits?;
    let in_start = start.is_positive() && start.expand(2.0).contains(origin);
    let in_end = end.is_positive() && end.expand(2.0).contains(origin);
    match (in_start, in_end) {
        (true, true) => {
            if start.center().distance(origin) <= end.center().distance(origin) {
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

fn press(state: &mut State, pos: Pos2, touch_id: Option<TouchId>, now: f64) -> bool {
    state.handle_grab = None;
    if state.selection.is_some() {
        if let Some(control) = control_at(state, pos) {
            state.gesture = Some(Gesture {
                kind: GestureKind::Control,
                origin: pos,
                moved: false,
                press_control: Some(control),
            });
            return false;
        }
        if state.toolbar_rect.expand(4.0).contains(pos)
            || state.format_rect.expand(4.0).contains(pos)
        {
            // 点在工具条 / 格式面板内边距上：吃掉这一下，不能把选区取消。
            state.gesture = Some(Gesture {
                kind: GestureKind::Control,
                origin: pos,
                moved: false,
                press_control: None,
            });
            return false;
        }
        if let Some(handle) = handle_at(state, pos) {
            state.handle_grab = state.handle_anchors.map(|(start, end)| {
                let anchor = match handle {
                    Handle::Start => start,
                    Handle::End => end,
                };
                pos - anchor
            });
            state.format_open = false;
            state.gesture = Some(Gesture {
                kind: GestureKind::Handle(handle),
                origin: pos,
                moved: false,
                press_control: None,
            });
            return false;
        }
        if state.selection_rect.expand(4.0).contains(pos) {
            state.format_open = false;
            state.gesture = Some(Gesture {
                kind: GestureKind::BodyDrag,
                origin: pos,
                moved: false,
                press_control: None,
            });
            return false;
        }
        // 点在输入条按钮上（表情 / 附件 / 发送）时保留文本选区，让表情选择器仍能替换它。
        if state.pill_rect.contains(pos) && !state.field_rect.contains(pos) {
            return true;
        }
        // 点在输入文本区其它位置：取消旧选区，把这次按压交还 TextEdit 落光标。
        clear_selection(state);
        state.suppress_keyboard = false;
        return true;
    }
    if state.field_rect.contains(pos) && touch_id.is_some() {
        state.wait_started_at = now;
        state.gesture = Some(Gesture {
            kind: GestureKind::Wait,
            origin: pos,
            moved: false,
            press_control: None,
        });
        state.suppress_keyboard = true;
        return true;
    }
    true
}

fn release(state: &mut State, pos: Pos2) {
    if let Some(gesture) = state.gesture {
        if gesture.kind == GestureKind::Control {
            if let Some(control) = gesture.press_control {
                let within = match control {
                    Control::Toolbar(_) => pos.distance(gesture.origin) <= CONTROL_TAP_SLOP,
                    Control::Format(_) => pos.distance(gesture.origin) <= CONTROL_TAP_SLOP,
                };
                if within {
                    state.pending_control = Some(control);
                }
            }
        }
    }
    state.gesture = None;
    set_suppress(state);
}

/// TextEdit 之前的帧准备：识别手势归属、决定是否暂时关闭它的指针交互。
pub(super) fn prepare(
    ctx: &Context,
    field_id: Id,
    layer_id: egui::LayerId,
    session_key: i64,
    field_rect: Rect,
    pill_rect: Rect,
    draft: &str,
    emoji_picker_open: bool,
) -> Prepared {
    let now = ctx.input(|input| input.time);
    let hit_zone = field_id.with("composer_hit");
    crate::ui::components::touch::note_hit_target(ctx, hit_zone, pill_rect, layer_id);
    let mut state = snapshot(ctx);
    if state.session_key != Some(session_key) {
        clear_selection(&mut state);
        state.gesture = None;
        state.touch_id = None;
        state.pending_tap = None;
        state.wait_started_at = 0.0;
        state.pending_control = None;
        state.field_rect = Rect::NOTHING;
        state.pill_rect = Rect::NOTHING;
        state.session_key = Some(session_key);
    }
    state.pill_rect = pill_rect.expand(2.0);
    state.field_rect = field_rect.intersect(state.pill_rect);
    if emoji_picker_open {
        // 表情 / 贴纸抽屉打开时只保留已捕获的草稿选区，工具条与手柄让位给抽屉。
        state.gesture = None;
        state.touch_id = None;
        state.pending_tap = None;
        state.pending_control = None;
        state.format_open = false;
        state.toolbar_rect = Rect::NOTHING;
        state.toolbar_hits.clear();
        state.format_rect = Rect::NOTHING;
        state.format_hits.clear();
        state.selection_rect = Rect::NOTHING;
        state.handle_hits = None;
        state.handle_anchors = None;
        set_suppress(&mut state);
        with_state(ctx, |current| *current = state);
        return Prepared { interactive: false };
    }

    let mut touch_start = None;
    let mut touch_move = None;
    let mut touch_end = None;
    let mut touch_cancel = None;
    let mut mouse_press = None;
    let mut mouse_release = None;
    let mut has_touch = false;
    let mut tracked_touch = state.touch_id;
    ctx.input(|input| {
        has_touch = input
            .events
            .iter()
            .any(|event| matches!(event, Event::Touch { .. }));
        for event in &input.events {
            match event {
                Event::Touch { id, phase, pos, .. } => match phase {
                    TouchPhase::Start if tracked_touch.is_none() => {
                        tracked_touch = Some(*id);
                        touch_start = Some((*id, *pos));
                    }
                    TouchPhase::Move if tracked_touch == Some(*id) => {
                        touch_move = Some(*pos);
                        state.pointer = Some(*pos);
                    }
                    TouchPhase::End if tracked_touch == Some(*id) => touch_end = Some(*pos),
                    TouchPhase::Cancel if tracked_touch == Some(*id) => touch_cancel = Some(*id),
                    _ => {}
                },
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    ..
                } if !has_touch && tracked_touch.is_none() => {
                    if *pressed {
                        mouse_press = Some(*pos);
                    } else {
                        mouse_release = Some(*pos);
                    }
                    state.pointer = Some(*pos);
                }
                _ => {}
            }
        }
        if tracked_touch.is_none() && !has_touch {
            if let Some(pos) = input.pointer.latest_pos() {
                state.pointer = Some(pos);
            }
        }
        if state.pointer.is_none() {
            if let Some(pos) = input.pointer.latest_pos() {
                state.pointer = Some(pos);
            }
        }
    });
    state.touch_id = tracked_touch;
    if let Some(pos) = touch_move {
        state.pointer = Some(pos);
    } else if let Some((_, pos)) = touch_start {
        state.pointer = Some(pos);
    }

    // 起点被上层浮层（Area / 菜单 / 弹窗 / 同层屏障）盖住时，这次按压归上层，
    // 不能让输入框的原生触控状态机在背后抢格式钮 / 选区手柄，也不能清掉它的选区。
    let pressed_pos = touch_start
        .map(|(_, pos)| pos)
        .or(mouse_press)
        .filter(|pos| {
            crate::ui::components::touch::raw_pointer_available(
                ctx, *pos, hit_zone, hit_zone, layer_id,
            )
        });
    let touch_id = touch_start.map(|(id, _)| id);
    if let Some(pos) = pressed_pos {
        state.pending_tap = None;
        if state.pill_rect.contains(pos) {
            crate::ui::pages::message::text_selection::clear(ctx);
        } else if state.selection.is_some()
            && !state.toolbar_rect.contains(pos)
            && !state.format_rect.contains(pos)
            && !state.handle_hits.is_some_and(|(a, b)| {
                (a.is_positive() && a.contains(pos)) || (b.is_positive() && b.contains(pos))
            })
        {
            // 点选区外的消息 / 空白：取消输入框选区并收起键盘，不能留幽灵工具条。
            let cursor = state
                .selection
                .map(|selection| selection.focus.min(draft.len()))
                .unwrap_or(draft.len());
            let cursor = crate::data::text::snap_grapheme_range(draft, cursor..cursor).start;
            clear_selection(&mut state);
            state.suppress_keyboard = false;
            super::store_selection_state(ctx, field_id, cursor..cursor, cursor);
            ctx.memory_mut(|memory| memory.stop_text_input());
        }
        state.pending_control = None;
        press(&mut state, pos, touch_id, now);
    }

    if let Some(gesture) = state.gesture {
        if gesture.kind == GestureKind::Wait {
            if let Some(pos) = state.pointer {
                if pos.distance(gesture.origin) > LONG_PRESS_MOVE_TOL {
                    state.gesture = None;
                    state.wait_started_at = 0.0;
                    state.suppress_keyboard = false;
                }
            }
        }
    }

    if let Some(_) = touch_cancel {
        state.gesture = None;
        state.touch_id = None;
        state.pending_tap = None;
        state.wait_started_at = 0.0;
        state.pending_control = None;
        set_suppress(&mut state);
    } else if let Some(pos) = touch_end {
        let wait_origin = state
            .gesture
            .filter(|gesture| gesture.kind == GestureKind::Wait)
            .map(|gesture| gesture.origin);
        let ended_wait = wait_origin.is_some();
        state.pointer = Some(pos);
        release(&mut state, pos);
        state.touch_id = None;
        if ended_wait {
            state.pending_tap = wait_origin;
        }
        if !matches!(state.gesture, Some(gesture) if gesture.kind == GestureKind::Wait) {
            state.wait_started_at = 0.0;
        }
        if ended_wait && ctx.memory(|memory| memory.has_focus(field_id)) {
            // 已经聚焦但曾用系统返回键收起键盘时，轻点抬手要能把键盘叫回来；
            // 若这次已升级为长按选区，gesture 不是 Wait，不会走到这里。
            crate::app_lifecycle::show_soft_keyboard();
        }
    } else if mouse_release.is_some() && !has_touch {
        let pos = mouse_release.unwrap_or(state.pointer.unwrap_or(Pos2::ZERO));
        release(&mut state, pos);
    } else {
        set_suppress(&mut state);
    }
    if state
        .gesture
        .is_some_and(|gesture| gesture.kind != GestureKind::Wait)
    {
        state.wait_started_at = 0.0;
    }

    let interactive = match state.gesture {
        Some(gesture) => gesture.kind == GestureKind::Wait,
        None => state.pending_control.is_none(),
    };
    let pending = state.pending_control.is_some();
    with_state(ctx, |current| *current = state.clone());
    Prepared {
        interactive: interactive && !pending,
    }
}

fn byte_to_cursor(text: &str, byte: usize) -> CCursor {
    CCursor::new(super::byte_to_char_index(text, byte))
}

fn write_selection_state(ctx: &Context, field_id: Id, draft: &str, selection: Selection) {
    let range = selection.range();
    super::store_selection_state(ctx, field_id, range.clone(), selection.focus);
    let mut state = egui::TextEdit::load_state(ctx, field_id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange {
        primary: byte_to_cursor(draft, selection.focus),
        secondary: byte_to_cursor(draft, selection.anchor),
        h_pos: None,
    }));
    egui::TextEdit::store_state(ctx, field_id, state);
}

fn hit_byte(output: &egui::widgets::text_edit::TextEditOutput, draft: &str, pos: Pos2) -> usize {
    let local = pos - output.galley_pos;
    let cursor = output
        .galley
        .cursor_from_pos(local + Vec2::new(output.galley.rect.left(), 0.0));
    let raw = super::char_to_byte(draft, cursor.index.0);
    let range = crate::data::text::grapheme_range_at(draft, raw);
    if raw <= range.start {
        return range.start;
    }
    if raw >= range.end {
        return range.end;
    }
    let start_x = output
        .galley
        .pos_from_cursor(byte_to_cursor(draft, range.start))
        .center()
        .x;
    let end_x = output
        .galley
        .pos_from_cursor(byte_to_cursor(draft, range.end))
        .center()
        .x;
    if (local.x - start_x).abs() <= (local.x - end_x).abs() {
        range.start
    } else {
        range.end
    }
}

fn is_word_cluster(cluster: &str) -> bool {
    let mut chars = cluster.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if chars.next().is_some() {
        return false;
    }
    first.is_alphanumeric() && !is_cjk(first) || first == '_' || first == '\''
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

fn word_range_at(draft: &str, byte: usize, emoji_spans: &[(usize, usize, i64)]) -> Range<usize> {
    let hit = if byte >= draft.len() && byte > 0 {
        byte.saturating_sub(1)
    } else {
        byte
    };
    if let Some((lo, hi, _id)) = emoji_spans
        .iter()
        .copied()
        .find(|&(lo, hi, id)| id > 0 && lo <= hit && hit < hi && lo < hi)
    {
        return lo..hi;
    }
    let cluster = crate::data::text::grapheme_range_at(draft, byte);
    if cluster.is_empty() || !is_word_cluster(&draft[cluster.clone()]) {
        return cluster;
    }
    let mut start = cluster.start;
    let mut end = cluster.end;
    let clusters: Vec<_> = crate::data::text::grapheme_ranges(draft).collect();
    for range in clusters.iter().rev() {
        if range.end > start {
            continue;
        }
        if !is_word_cluster(&draft[range.clone()]) {
            break;
        }
        start = range.start;
    }
    for range in &clusters {
        if range.start < end {
            continue;
        }
        if !is_word_cluster(&draft[range.clone()]) {
            break;
        }
        end = range.end;
    }
    start..end
}

fn char_rect(output: &egui::widgets::text_edit::TextEditOutput, draft: &str, byte: usize) -> Rect {
    let cursor = byte_to_cursor(draft, byte);
    let rect = output.galley.pos_from_cursor(cursor);
    Rect::from_min_max(
        output.galley_pos + rect.min.to_vec2(),
        output.galley_pos + rect.max.to_vec2(),
    )
}

fn selection_rect(
    output: &egui::widgets::text_edit::TextEditOutput,
    draft: &str,
    range: &Range<usize>,
) -> Rect {
    let start = char_rect(output, draft, range.start);
    let end = char_rect(output, draft, range.end.max(range.start));
    start.union(end)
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

fn button_label(action: ToolbarAction) -> (&'static str, Icon) {
    match action {
        ToolbarAction::Copy => ("Copy", Icon::Copy),
        ToolbarAction::Cut => ("Cut", Icon::Paperclip),
        ToolbarAction::Paste => ("Paste", Icon::Type),
        ToolbarAction::SelectAll => ("SelectAll", Icon::Check),
        ToolbarAction::ToggleFormats => ("TextFormatting", Icon::Type),
    }
}

fn format_item(action: FormatMenuAction) -> (&'static str, Icon, Option<FormatKind>) {
    match action {
        FormatMenuAction::Toggle(kind) => (
            kind.label_key(),
            match kind {
                FormatKind::Bold => Icon::Bold,
                FormatKind::Italic => Icon::Italic,
                FormatKind::Underline => Icon::Underline,
                FormatKind::Strike => Icon::Strikethrough,
                FormatKind::Quote => Icon::Quote,
                FormatKind::Code => Icon::Code,
                FormatKind::Spoiler => Icon::EyeOff,
                FormatKind::Date => Icon::Calendar,
            },
            Some(kind),
        ),
        FormatMenuAction::InsertDate => (
            "AccDescrIVInsertDate",
            Icon::Calendar,
            Some(FormatKind::Date),
        ),
        FormatMenuAction::Clear => ("Regular", Icon::Eraser, None),
    }
}

fn localized_label(key: &str, fallback: &str) -> String {
    crate::i18n::tr(key, fallback).to_string()
}

fn measure_label(ui: &Ui, text: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_string(),
            egui::FontId::proportional(13.0),
            theme::text_primary(),
        )
        .size()
        .x
        .min(96.0)
}

fn draw_label_button(ui: &Ui, rect: Rect, icon: Icon, label: &str, active: bool, pressed: bool) {
    let fill = if active || pressed {
        theme::brand_softer()
    } else if rect.contains(ui.ctx().pointer_latest_pos().unwrap_or(Pos2::ZERO)) {
        theme::hover_bg()
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
    }
    let color = if active || pressed {
        theme::brand()
    } else {
        theme::text_primary()
    };
    let label_width = measure_label(ui, label);
    let content_w = 16.0 + 5.0 + label_width;
    let left = rect.center().x - content_w * 0.5;
    let icon_rect =
        Rect::from_center_size(Pos2::new(left + 8.0, rect.center().y), Vec2::splat(16.0));
    icons::paint(ui, icon, icon_rect, color);
    ui.painter().text(
        Pos2::new(icon_rect.right() + 5.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.0),
        color,
    );
}

pub(super) fn apply_direct_edit(
    ctx: &Context,
    field_id: Id,
    draft: &mut String,
    range: Range<usize>,
    replacement: &str,
) -> Option<Range<usize>> {
    let range = crate::data::text::snap_grapheme_range(draft, range);
    let mut next = draft.clone();
    next.replace_range(range.clone(), replacement);
    *draft = next;
    let inserted = range.start..range.start + replacement.len();
    let mut state = egui::TextEdit::load_state(ctx, field_id).unwrap_or_default();
    let cursor = CCursor::new(super::byte_to_char_index(draft, inserted.end));
    state.cursor.set_char_range(Some(CCursorRange::one(cursor)));
    egui::TextEdit::store_state(ctx, field_id, state);
    super::store_selection_state(ctx, field_id, inserted.end..inserted.end, inserted.end);
    with_state(ctx, |state| {
        clear_selection(state);
        state.gesture = None;
        state.pending_control = None;
        state.suppress_keyboard = false;
    });
    Some(inserted)
}

fn execute_control(
    ui: &mut Ui,
    field_id: Id,
    draft: &mut String,
    selection: Selection,
    control: Control,
    edit_log: &mut Vec<DraftEdit>,
    pasted_image: &mut bool,
    pasted_files: &mut Vec<PathBuf>,
) -> Option<FormatAction> {
    let range = selection.range();
    match control {
        Control::Toolbar(ToolbarAction::ToggleFormats) => {
            let mut state = snapshot(ui.ctx());
            state.format_open = !state.format_open;
            with_state(ui.ctx(), |current| *current = state);
            None
        }
        Control::Toolbar(ToolbarAction::Copy) => {
            let selected = draft.get(range.clone()).unwrap_or_default().to_string();
            if !selected.is_empty() {
                ui.ctx().copy_text(selected);
                crate::ui::components::toast::success(crate::i18n::tr(
                    "TextCopied",
                    "已复制文本到剪贴板",
                ));
            }
            let cursor = range.end.min(draft.len());
            super::store_selection_state(ui.ctx(), field_id, cursor..cursor, cursor);
            with_state(ui.ctx(), |state| {
                clear_selection(state);
                state.gesture = None;
                state.suppress_keyboard = false;
            });
            ui.memory_mut(|memory| memory.stop_text_input());
            None
        }
        Control::Toolbar(ToolbarAction::Cut) => {
            let selected = draft.get(range.clone()).unwrap_or_default().to_string();
            if selected.is_empty() {
                return None;
            }
            ui.ctx().copy_text(selected);
            edit_log.push(DraftEdit {
                range: range.clone(),
                replacement: String::new(),
            });
            apply_direct_edit(ui.ctx(), field_id, draft, range, "");
            crate::ui::components::toast::success(crate::i18n::tr(
                "TextCopied",
                "已复制文本到剪贴板",
            ));
            with_state(ui.ctx(), |state| {
                clear_selection(state);
                state.gesture = None;
                state.suppress_keyboard = false;
            });
            ui.memory_mut(|memory| memory.request_focus(field_id));
            None
        }
        Control::Toolbar(ToolbarAction::Paste) => {
            let effect =
                super::paste_from_clipboard(ui.ctx(), field_id, draft, range.clone(), edit_log);
            match effect {
                super::ClipboardPasteEffect::Text => {
                    ui.memory_mut(|memory| memory.request_focus(field_id));
                }
                super::ClipboardPasteEffect::Image => {
                    *pasted_image = true;
                    super::set_composer_cursor(ui.ctx(), draft, range.end..range.end, true);
                }
                super::ClipboardPasteEffect::Files(paths) => {
                    pasted_files.extend(paths);
                    super::set_composer_cursor(ui.ctx(), draft, range.end..range.end, true);
                }
                super::ClipboardPasteEffect::Empty => {}
            }
            None
        }
        Control::Toolbar(ToolbarAction::SelectAll) => {
            let next = Selection {
                anchor: 0,
                focus: draft.len(),
            };
            let mut state = snapshot(ui.ctx());
            state.selection = Some(next);
            state.gesture = None;
            state.pending_control = None;
            state.suppress_keyboard = true;
            with_state(ui.ctx(), |current| *current = state);
            write_selection_state(ui.ctx(), field_id, draft, next);
            ui.memory_mut(|memory| memory.request_focus(field_id));
            None
        }
        Control::Format(action) => {
            with_state(ui.ctx(), |state| state.format_open = false);
            let (kind, unix_time) = match action {
                FormatMenuAction::Toggle(kind) => (Some(kind), 0),
                FormatMenuAction::InsertDate => (Some(FormatKind::Date), 0),
                FormatMenuAction::Clear => (None, 0),
            };
            write_selection_state(ui.ctx(), field_id, draft, selection);
            ui.memory_mut(|memory| memory.request_focus(field_id));
            Some(FormatAction {
                kind,
                range,
                unix_time,
            })
        }
    }
}

fn draw_overlay(
    ui: &mut Ui,
    state: &mut State,
    draft: &str,
    selection: Selection,
    selection_rect: Rect,
    formatting: bool,
    formats: &[DraftFormat],
) {
    let ctx = ui.ctx().clone();
    let viewport = ctx.viewport_rect();
    let range = selection.range();
    let active_bits = draft_format::covered_bits(draft, formats, range.clone());
    let max_toolbar_w = (viewport.width() - TOOLBAR_MARGIN * 2.0).max(180.0);

    let mut actions = vec![
        ToolbarAction::Copy,
        ToolbarAction::Cut,
        ToolbarAction::Paste,
        ToolbarAction::SelectAll,
    ];
    if formatting {
        actions.push(ToolbarAction::ToggleFormats);
    }
    let labels: Vec<(&'static str, Icon, String, f32)> = actions
        .iter()
        .copied()
        .map(|action| {
            let (key, icon) = button_label(action);
            let label = localized_label(key, key);
            let width = (16.0 + 5.0 + measure_label(ui, &label) + 18.0).max(58.0);
            (key, icon, label, width)
        })
        .collect();
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut row = Vec::new();
    let mut row_width = 0.0;
    for (index, (_, _, _, width)) in labels.iter().enumerate() {
        let extra = if row.is_empty() { 0.0 } else { TOOLBAR_GAP };
        if !row.is_empty() && row_width + extra + *width > max_toolbar_w - TOOLBAR_PAD * 2.0 {
            rows.push(std::mem::take(&mut row));
            row_width = 0.0;
        }
        row_width += if row.is_empty() { 0.0 } else { TOOLBAR_GAP } + *width;
        row.push(index);
    }
    if !row.is_empty() {
        rows.push(row);
    }
    let toolbar_w = rows
        .iter()
        .map(|row| {
            row.iter().map(|index| labels[*index].3).sum::<f32>()
                + TOOLBAR_GAP * row.len().saturating_sub(1) as f32
        })
        .fold(58.0, f32::max)
        + TOOLBAR_PAD * 2.0;
    let toolbar_h = rows.len() as f32 * TOOLBAR_BUTTON_H
        + rows.len().saturating_sub(1) as f32 * TOOLBAR_GAP
        + TOOLBAR_PAD * 2.0;

    let space_above = selection_rect.top() - viewport.top() - TOOLBAR_MARGIN;
    let space_below = viewport.bottom() + TOOLBAR_MARGIN - selection_rect.bottom();
    let anchor_top =
        if space_above >= toolbar_h + TOOLBAR_SELECTION_GAP || space_above >= space_below {
            selection_rect.top() - TOOLBAR_SELECTION_GAP - toolbar_h
        } else {
            selection_rect.bottom() + HANDLE_BELOW_GAP
        };
    let min_x = viewport.left() + TOOLBAR_MARGIN;
    let max_x = (viewport.right() - TOOLBAR_MARGIN - toolbar_w).max(min_x);
    let x = (selection_rect.center().x - toolbar_w * 0.5).clamp(min_x, max_x);
    let min_y = viewport.top() + TOOLBAR_MARGIN;
    let max_y = (viewport.bottom() - TOOLBAR_MARGIN - toolbar_h).max(min_y);
    let toolbar_rect = Rect::from_min_size(
        Pos2::new(x, anchor_top.clamp(min_y, max_y)),
        Vec2::new(toolbar_w, toolbar_h),
    );
    state.toolbar_rect = toolbar_rect;
    state.toolbar_hits.clear();

    // 格式面板（2 列 × 5 行）在工具条上方展开；仅富文本输入条显示入口。
    let format_items: Vec<FormatMenuAction> = if formatting && state.format_open {
        vec![
            FormatMenuAction::Toggle(FormatKind::Bold),
            FormatMenuAction::Toggle(FormatKind::Italic),
            FormatMenuAction::Toggle(FormatKind::Underline),
            FormatMenuAction::Toggle(FormatKind::Strike),
            FormatMenuAction::Toggle(FormatKind::Spoiler),
            FormatMenuAction::Toggle(FormatKind::Code),
            FormatMenuAction::Toggle(FormatKind::Quote),
            FormatMenuAction::InsertDate,
            FormatMenuAction::Clear,
        ]
    } else {
        Vec::new()
    };
    let format_rows = format_items.len().div_ceil(FORMAT_COLS);
    let format_w = (360.0_f32).min(viewport.width() - TOOLBAR_MARGIN * 2.0);
    let format_h = if format_items.is_empty() {
        0.0
    } else {
        format_rows as f32 * FORMAT_CELL_H
            + format_rows.saturating_sub(1) as f32 * FORMAT_GAP
            + TOOLBAR_PAD * 2.0
    };
    let format_rect = if format_items.is_empty() {
        Rect::NOTHING
    } else {
        let fx = (toolbar_rect.left() + toolbar_rect.width() * 0.5 - format_w * 0.5).clamp(
            min_x,
            (viewport.right() - TOOLBAR_MARGIN - format_w).max(min_x),
        );
        let fy = (toolbar_rect.top() - TOOLBAR_SELECTION_GAP - format_h)
            .max(viewport.top() + TOOLBAR_MARGIN);
        Rect::from_min_size(Pos2::new(fx, fy), Vec2::new(format_w, format_h))
    };
    state.format_rect = format_rect;
    state.format_hits.clear();

    let pressed_control = state
        .gesture
        .filter(|gesture| gesture.kind == GestureKind::Control)
        .and_then(|gesture| gesture.press_control);
    if !format_items.is_empty() {
        let format_hits = &mut state.format_hits;
        egui::Area::new(Id::unique("tdeeeg-composer-touch-format-panel"))
            .order(egui::Order::Foreground)
            .fixed_pos(format_rect.min)
            .show(&ctx, |ui| {
                ui.set_clip_rect(viewport);
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(format_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                    |mut panel| {
                        egui::Frame::new()
                            .fill(theme::glass_surface())
                            .shadow(theme::glass_shadow())
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(egui::Margin::same(TOOLBAR_PAD as i8))
                            .show(&mut panel, |ui| {
                                let inner = format_rect.size() - Vec2::splat(TOOLBAR_PAD * 2.0);
                                ui.set_min_size(inner);
                                let _ = ui.interact(
                                    format_rect,
                                    ui.scope_id().with("format-panel-hit"),
                                    egui::Sense::click(),
                                );
                                let base = format_rect.min + Vec2::splat(TOOLBAR_PAD);
                                let cell_w = (inner.x - FORMAT_GAP) / 2.0;
                                for (index, action) in format_items.iter().enumerate() {
                                    let row = index / FORMAT_COLS;
                                    let col = index % FORMAT_COLS;
                                    let rect = Rect::from_min_size(
                                        Pos2::new(
                                            base.x + col as f32 * (cell_w + FORMAT_GAP),
                                            base.y + row as f32 * (FORMAT_CELL_H + FORMAT_GAP),
                                        ),
                                        Vec2::new(cell_w, FORMAT_CELL_H),
                                    );
                                    let (key, icon, kind) = format_item(*action);
                                    let fallback =
                                        kind.map(FormatKind::own_label).unwrap_or("常规");
                                    let label = localized_label(key, fallback);
                                    let selected =
                                        kind.is_some_and(|kind| active_bits & kind.bit() != 0);
                                    draw_label_button(
                                        ui,
                                        rect,
                                        icon,
                                        &label,
                                        selected,
                                        pressed_control == Some(Control::Format(*action)),
                                    );
                                    let _ = ui.interact(
                                        rect,
                                        ui.scope_id().with(("format-hit", index)),
                                        egui::Sense::click(),
                                    );
                                    format_hits.push((rect, Control::Format(*action)));
                                }
                            });
                    },
                );
            });
    }
    let toolbar_hits = &mut state.toolbar_hits;
    let format_open = state.format_open;
    egui::Area::new(Id::unique("tdeeeg-composer-touch-toolbar"))
        .order(egui::Order::Foreground)
        .fixed_pos(toolbar_rect.min)
        .show(&ctx, |ui| {
            ui.set_clip_rect(viewport);
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(toolbar_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |mut panel| {
                    egui::Frame::new()
                        .fill(theme::glass_surface())
                        .shadow(theme::glass_shadow())
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(egui::Margin::same(TOOLBAR_PAD as i8))
                        .show(&mut panel, |ui| {
                            let inner = toolbar_rect.size() - Vec2::splat(TOOLBAR_PAD * 2.0);
                            ui.set_min_size(inner);
                            let _ = ui.interact(
                                toolbar_rect,
                                ui.scope_id().with("toolbar-panel-hit"),
                                egui::Sense::click(),
                            );
                            let base = toolbar_rect.min + Vec2::splat(TOOLBAR_PAD);
                            let mut y = 0.0;
                            for row in &rows {
                                let mut x = 0.0;
                                for index in row {
                                    let action = actions[*index];
                                    let (_, icon, label, width) = &labels[*index];
                                    let rect = Rect::from_min_size(
                                        Pos2::new(base.x + x, base.y + y),
                                        Vec2::new(*width, TOOLBAR_BUTTON_H),
                                    );
                                    draw_label_button(
                                        ui,
                                        rect,
                                        *icon,
                                        label,
                                        action == ToolbarAction::ToggleFormats && format_open,
                                        pressed_control == Some(Control::Toolbar(action)),
                                    );
                                    let _ = ui.interact(
                                        rect,
                                        ui.scope_id().with(("toolbar-hit", index)),
                                        egui::Sense::click(),
                                    );
                                    toolbar_hits.push((rect, Control::Toolbar(action)));
                                    x += *width + TOOLBAR_GAP;
                                }
                                y += TOOLBAR_BUTTON_H + TOOLBAR_GAP;
                            }
                        });
                },
            );
        });
    let _ = ui;
}

/// TextEdit 之后的选区状态机 + 绘制；返回本帧由工具条直接产生的编辑 / 格式动作。
pub(super) fn after_edit(
    ui: &mut Ui,
    field_id: Id,
    draft: &mut String,
    output: &egui::widgets::text_edit::TextEditOutput,
    field_rect: Rect,
    pill_rect: Rect,
    formatting: bool,
    formats: &[DraftFormat],
    emoji_spans: &[(usize, usize, i64)],
    emoji_picker_open: bool,
) -> Outcome {
    let ctx = ui.ctx().clone();
    let now = ctx.input(|input| input.time);
    let mut state = snapshot(&ctx);
    state.pill_rect = pill_rect.expand(2.0);
    state.field_rect = field_rect.intersect(state.pill_rect);
    let mut edits = Vec::new();
    let mut format_action = None;
    if emoji_picker_open {
        state.gesture = None;
        state.pending_tap = None;
        state.pending_control = None;
        state.handle_hits = None;
        state.handle_anchors = None;
        state.toolbar_rect = Rect::NOTHING;
        state.toolbar_hits.clear();
        state.format_open = false;
        state.format_rect = Rect::NOTHING;
        state.format_hits.clear();
        with_state(&ctx, |current| *current = state);
        return Outcome {
            edits,
            format_action,
            pasted_image: false,
            pasted_files: Vec::new(),
        };
    }

    if state.selection.is_some_and(|selection| {
        let range = selection.range();
        range.end > draft.len()
            || !draft.is_char_boundary(range.start)
            || !draft.is_char_boundary(range.end)
    }) {
        clear_selection(&mut state);
        state.gesture = None;
        state.suppress_keyboard = false;
    }

    // 触控选区文件是唯一的 host-side 真相：TextEdit 的非触控编辑（键盘 / IME）回到这里时，
    // 更新手柄范围；若用户已打出新文本并折叠光标，则收起触控工具条。
    let touch_frame = crate::ui::components::touch::touch_in_frame(&ctx)
        || ctx.input(|input| input.any_touches());
    // 指针点击 / 拖动只写 `output.state.cursor`，不会回填 `output.cursor_range`；
    // 以 state 为准才能让触控选区跟住鼠标或触摸落点。
    let output_has_selection = output.state.cursor.char_range().is_some_and(|cursor| {
        let (range, _) = super::cursor_bytes(draft, cursor);
        !range.is_empty()
    });
    if state.gesture.is_none() && (state.selection.is_some() || touch_frame || output_has_selection)
    {
        if let Some(cursor) = output.state.cursor.char_range() {
            let (range, primary) = super::cursor_bytes(draft, cursor);
            if range.is_empty() {
                if state.selection.is_some() {
                    clear_selection(&mut state);
                    state.suppress_keyboard = false;
                }
            } else {
                let selection = Selection {
                    anchor: if primary == range.end {
                        range.start
                    } else {
                        range.end
                    },
                    focus: primary,
                };
                state.selection = Some(selection);
                state.suppress_keyboard = true;
            }
        }
    }

    // 首次触摸没有长按：用抬手前的落点主动写光标。egui TextEdit 对触摸屏首次按下只
    // 取得焦点，不会可靠地把光标放到真实命中位置。
    if let Some(origin) = state.pending_tap.take() {
        // 双击 / 三击或拖动已在抬手帧形成原生选区时保留它，不用轻点覆盖。
        if state.selection.is_none() {
            let byte = hit_byte(output, draft, origin);
            clear_selection(&mut state);
            state.gesture = None;
            state.suppress_keyboard = false;
            write_selection_state(
                &ctx,
                field_id,
                draft,
                Selection {
                    anchor: byte,
                    focus: byte,
                },
            );
            ctx.memory_mut(|memory| memory.request_focus(field_id));
        }
    }

    // 等待长按阈值；到点后选完整字素簇（或整条 custom emoji 实体）。
    if let Some(gesture) = state.gesture {
        if gesture.kind == GestureKind::Wait {
            let held = (now - state.wait_started_at).max(0.0);
            if held >= LONG_PRESS_SECS {
                let byte = hit_byte(output, draft, gesture.origin);
                let range = word_range_at(draft, byte, emoji_spans);
                if range.start < range.end {
                    ctx.stop_dragging();
                    ctx.memory_mut(|memory| memory.request_focus(field_id));
                    let selection = Selection {
                        anchor: range.start,
                        focus: range.end,
                    };
                    state.selection = Some(selection);
                    state.gesture = Some(Gesture {
                        kind: GestureKind::LongPress,
                        moved: false,
                        ..gesture
                    });
                    state.wait_started_at = 0.0;
                    state.suppress_keyboard = true;
                    write_selection_state(&ctx, field_id, draft, selection);
                }
            } else {
                ctx.request_repaint_after(Duration::from_secs_f64(
                    (LONG_PRESS_SECS - held).max(0.0),
                ));
            }
        }
    }

    // 手柄拖动 / 长按后继续扩选 / 选区内拖动。等待文本框产出 galley 后才能准确命中。
    if let Some(gesture) = state.gesture {
        let active = ctx.input(|input| input.any_touches() || input.pointer.any_down());
        if active
            && matches!(
                gesture.kind,
                GestureKind::LongPress | GestureKind::Handle(_) | GestureKind::BodyDrag
            )
        {
            let moved = state.pointer.is_some_and(|pos| {
                pos.distance(gesture.origin)
                    > if matches!(gesture.kind, GestureKind::Handle(_)) {
                        HANDLE_DRAG_START_TOL
                    } else {
                        DRAG_START_TOL
                    }
            });
            if moved {
                if let Some(selection) = state.selection.as_mut() {
                    if let Some(pos) = state.pointer {
                        let target_pos = if matches!(gesture.kind, GestureKind::Handle(_)) {
                            state.handle_grab.map_or(pos, |grab| pos - grab)
                        } else {
                            pos
                        };
                        let target = hit_byte(output, draft, target_pos);
                        match gesture.kind {
                            GestureKind::Handle(Handle::Start) => {
                                let end = selection.anchor.max(selection.focus);
                                selection.focus = target.min(end);
                                selection.anchor = end;
                            }
                            GestureKind::Handle(Handle::End) => {
                                let start = selection.anchor.min(selection.focus);
                                selection.anchor = start;
                                selection.focus = target.max(start);
                            }
                            GestureKind::BodyDrag => {
                                if !gesture.moved {
                                    let range = selection.range();
                                    let old_center =
                                        selection_rect(output, draft, &range).center().x;
                                    if pos.x >= old_center {
                                        selection.anchor = range.start;
                                    } else {
                                        selection.anchor = range.end;
                                    }
                                }
                                selection.focus = target;
                            }
                            GestureKind::LongPress => selection.focus = target,
                            _ => {}
                        }
                    }
                }
                if let Some(gesture) = state.gesture.as_mut() {
                    gesture.moved = true;
                }
            }
            if let Some(selection) = state.selection {
                write_selection_state(&ctx, field_id, draft, selection);
            }
        }
    }

    // 工具条 / 格式面板点击在抬手帧统一执行（press 与 release 可落在同一帧）。
    let pending = state.pending_control.take();
    let mut pasted_image = false;
    let mut pasted_files = Vec::new();
    with_state(&ctx, |current| *current = state.clone());
    if let (Some(control), Some(selection)) = (pending, state.selection) {
        let action = execute_control(
            ui,
            field_id,
            draft,
            selection,
            control,
            &mut edits,
            &mut pasted_image,
            &mut pasted_files,
        );
        format_action = action;
    }

    // 刷新本帧快照后再构图（select-all / 删除可能刚更新选区与草稿）。
    state = snapshot(&ctx);
    state.pill_rect = pill_rect.expand(2.0);
    state.field_rect = field_rect
        .union(output.response.rect)
        .intersect(state.pill_rect);
    if state.touch_id.is_none() {
        state.pointer = ctx.input(|input| {
            input
                .pointer
                .interact_pos()
                .or_else(|| input.pointer.latest_pos())
        });
    }
    let Some(selection) = state.selection else {
        state.handle_hits = None;
        state.handle_anchors = None;
        state.selection_rect = Rect::NOTHING;
        with_state(&ctx, |current| *current = state);
        return Outcome {
            edits,
            format_action,
            pasted_image,
            pasted_files,
        };
    };
    let range = selection.range();
    let handle_start_rect = char_rect(output, draft, range.start);
    let handle_end_rect = char_rect(output, draft, range.end);
    state.handle_anchors = Some((handle_start_rect.center(), handle_end_rect.center()));
    let sel_rect = selection_rect(output, draft, &range);
    state.selection_rect = sel_rect;

    let overlay_id = Id::unique("tdeeeg-composer-touch-handles");
    let mut handles = (Rect::NOTHING, Rect::NOTHING);
    egui::Area::new(overlay_id)
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::ZERO)
        .show(&ctx, |ui| {
            ui.set_clip_rect(ctx.viewport_rect());
            handles.0 = paint_handle(ui, handle_start_rect);
            handles.1 = paint_handle(ui, handle_end_rect);
            let _ = ui.interact(
                handles.0,
                ui.scope_id().with("selection-handle-start"),
                egui::Sense::click(),
            );
            let _ = ui.interact(
                handles.1,
                ui.scope_id().with("selection-handle-end"),
                egui::Sense::click(),
            );
        });
    state.handle_hits = Some(handles);

    draw_overlay(
        ui, &mut state, draft, selection, sel_rect, formatting, formats,
    );
    with_state(&ctx, |current| *current = state);
    Outcome {
        edits,
        format_action,
        pasted_image,
        pasted_files,
    }
}
