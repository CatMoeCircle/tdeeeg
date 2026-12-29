//! 消息输入区（ChatDetail/ 的发送行）。
//!
//! 保留原 bar/height_for API；新增回复/编辑上下文、附件、草稿变化、@ mention 与
//! 快捷键事件。业务状态仍由 App 持有，本模块只绘制并回报交互。

use std::any::TypeId;
use std::ops::Range;
use std::path::PathBuf;

use eframe::egui::{
    self,
    text::{CCursor, CCursorRange, CharIndex},
    CornerRadius, Key, Modifiers, Rect, RichText, Sense, Stroke, Ui, Vec2,
};

use crate::store::attachment::AttachmentItem;
use crate::store::draft_format::{self, DraftEdit, DraftFormat, FormatKind};
use crate::store::models::MessageSenderId;
use crate::store::permissions::AttachRights;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::{emoji, peer_accent};
use crate::ui::pages::message::attachments::menu::{
    self, AttachMenuAction, AttachMenuData, AttachMenuState,
};
use crate::ui::pages::message::attachments::tray;
use crate::ui::pages::message::format_menu;
use crate::ui::pages::message::sender_picker::{
    self, SenderEntry, SenderPickerAction, SenderPickerData, SenderPickerState,
};

pub(crate) mod composer_touch;

pub(crate) const PAD_TOP: f32 = 10.0;
pub(crate) const PAD_BOTTOM: f32 = 10.0;
const PILL_H_MIN: f32 = 52.0;
const BTN: f32 = 40.0;
/// 胶囊左右内边距。
const BTN_INSET: f32 = 8.0;
/// 发送区按钮间距。
const BTN_GAP: f32 = 8.0;
/// 输入区左右外边距：普通输入条与 AI 输入卡共用同一个值，
/// 免得两种输入框的左右边距各写一份、慢慢漂移。
pub(crate) const OUTER_PAD_X: f32 = 12.0;
/// AI 切换钮显隐过渡时长（草稿从空到有内容 / 清空时宽度与透明度一起过渡）。
const AI_SWITCH_ANIM_SECS: f32 = 0.2;
// 输入胶囊；CSS 的 rounded-4xl(32) 在 52 高的胶囊上会被夹到 26（按短边等比缩放）。
const CAP_RADIUS: f32 = 26.0;
const FIELD_MAX_H: f32 = 160.0;
const FIELD_FONT: f32 = 14.0;
/// 文字区到右侧按钮前的内边距（叠加 12pt 控制区间距），由 field_rect 让出来。
const FIELD_PAD_X: f32 = 8.0;
/// 左侧附件按钮（回形针）右缘到输入文字起点的间距。
/// 图标在 40pt 触控区里居中（20pt 图标天然再留 10pt），视觉间距约 14pt。
const ATTACH_TEXT_GAP: f32 = 4.0;
/// 文字上下内边距（textarea = 8）：胶囊高 = 文字高 + 2 × 这里。
const FIELD_PAD_Y: f32 = 8.0;
// 回复/编辑横幅 `px-3 py-2` + 两行 text-xs（16 行高）= 48。
const MODE_H: f32 = 48.0;
const CONTEXT_GAP: f32 = 8.0;

/// 当前草稿需要的输入区总高（旧 App 接线可直接使用）。
pub fn height_for(ui: &Ui, draft: &str, show_ai: bool) -> f32 {
    height_for_context(ui, draft, show_ai, &InputContext::default())
}

pub fn height_for_context(ui: &Ui, draft: &str, show_ai: bool, context: &InputContext) -> f32 {
    let full_width = if ui.available_width().is_finite() {
        ui.available_width()
    } else {
        320.0
    };
    let show_sender = sender_picker::visible(context.sender, &context.senders);
    let ai_switch = ai_switch_progress(ui, show_ai, draft, context);
    let field_h = field_height(
        ui,
        full_width,
        draft,
        &context.formats,
        ai_switch,
        show_sender,
    );
    let pill_h = (field_h + FIELD_PAD_Y * 2.0).max(PILL_H_MIN);
    let context_h = context_height((full_width - OUTER_PAD_X * 2.0).max(220.0), context);
    // 格式菜单是右击弹出的浮层（Foreground Area），不占输入区的高度：
    (PAD_TOP + context_h + if context_h > 0.0 { CONTEXT_GAP } else { 0.0 } + pill_h + PAD_BOTTOM)
        .clamp(PILL_H_MIN + PAD_TOP + PAD_BOTTOM, 380.0)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ComposerMode {
    #[default]
    Compose,
    Reply,
    Edit,
}

/// App 的 ComposerState 投影；不保存可变业务数据。
#[derive(Debug, Clone, Default)]
pub struct InputContext<'a> {
    pub mode: ComposerMode,
    pub message_id: Option<i64>,
    pub preview: String,
    /// 回复目标的强调色（与消息内回复块同一口径）；未知时 None。
    pub reply_accent: Option<u8>,
    /// 回复目标的自定义 emoji 图案 id；None = 不铺底纹。
    pub reply_background_emoji: Option<i64>,
    /// 编辑横幅数据：编辑媒体说明时带缩略图；None = 回复 / 编辑文本正文。
    pub edit_banner: Option<&'a crate::store::message::EditBanner>,
    /// 待发送附件（数据层的完整模型；托盘只读它渲染）。
    pub attachments: &'a [AttachmentItem],
    /// 托盘当前选中的附件下标（App 的 ComposerState 持有，托盘只读）。
    pub attachments_selected: Option<usize>,
    /// 曲别针附件菜单是否展开（App 是唯一翻转点，这里只读）。
    pub attach_menu_open: bool,
    /// 附件菜单七项的可见性（`store::permissions::SendRights::attach()` 的结果）。
    pub attach_rights: AttachRights,
    /// 清单需要 Telegram Premium 且当前不是 Premium（菜单右侧画锁）。
    pub premium_locked: bool,
    /// 输入框占位文案覆盖（评论线程用「发表评论…」；None = 普通「写点什么…」）。
    pub placeholder: Option<String>,
    /// 当前发送身份（`chat.message_sender_id`）；None = 会话不支持切换身份。
    pub sender: Option<MessageSenderId>,
    /// 可选的发送身份列表（少于两个时不画选择器）。
    pub senders: Vec<SenderEntry>,
    /// 草稿富文本格式（只读投影）：正文实时样式与格式条高亮都用它。
    pub formats: Vec<DraftFormat>,
    /// 草稿里的 custom emoji：`(UTF-8 byte start, end, custom_emoji_id)`。
    pub emoji_spans: Vec<(usize, usize, i64)>,
    /// 会话 / 帖子键：切换时丢弃上一页遗留的触控选区。
    pub session_key: i64,
    /// 这个输入条是否支持富文本格式（主输入区 true；评论线程等未接线的输入条 false，
    /// 免得 Ctrl+B 被吞掉却什么都不发生）。
    pub formatting: bool,
    /// 移动端表情 / 贴纸抽屉是否正开着：开着时表情钮换成键盘图标（图3），
    /// 再点一下关抽屉、把焦点还给输入框弹出键盘。
    pub emoji_picker_open: bool,
    /// 表情 / 贴纸选择器（任意布局）当前是否打开：选择期间保留草稿选区供替换，
    /// 但隐藏触控工具条，避免盖在 picker 上。
    pub picker_open: bool,
}

impl InputContext<'_> {
    pub fn edit(message_id: i64, preview: impl Into<String>) -> Self {
        Self {
            mode: ComposerMode::Edit,
            message_id: Some(message_id),
            preview: preview.into(),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionQuery {
    /// @ 在草稿中的 UTF-8 byte 起点。
    pub start: usize,
    /// mention token 终点（不含光标后的空白）。
    pub end: usize,
    pub query: String,
}

/// 消息开头输入 `/` 时的命令查询（`start` = `/` 的 UTF-8 byte 起点）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandQuery {
    pub start: usize,
    pub end: usize,
    /// 不含前导 `/` 的命令名前缀。
    pub query: String,
}

/// 输入区交互结果。旧字段保持兼容；新增字段默认 false/None。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InputOutcome {
    pub send: bool,
    pub emoji_anchor: Option<Rect>,
    pub ai_clicked: bool,
    pub attach_clicked: bool,
    /// 文本或自定义 emoji byte range 需要重新对齐。
    pub draft_changed: bool,
    pub cancel_mode: bool,
    /// 托盘本帧的动作（删除 / 选中 / 描述 / 剧透 / 封面），由 App 落到 ComposerState。
    pub attachment_actions: Vec<tray::TrayAction>,
    /// 点击曲别针附件菜单的某一项（None = 本帧没有动作）。
    pub attach_menu_action: Option<AttachMenuAction>,
    /// 附件菜单需要关闭（选中某项 / 点空白 / Esc）：App 负责把展开态置 false。
    pub attach_menu_close: bool,
    /// 空草稿按 ArrowUp，编辑最近一条自己发送的消息。
    pub edit_last_requested: bool,
    pub mention: Option<MentionQuery>,
    /// 草稿以 `/` 开头时命中的 Bot 命令查询。
    pub command: Option<CommandQuery>,
    pub paste_images: usize,
    pub dropped_files: Vec<PathBuf>,
    /// 发送身份选择器的交互结果（None = 本帧没有动作）。
    pub sender_action: Option<SenderPickerAction>,
    /// 格式条 / 快捷键产生的格式动作（App 在草稿上执行）。
    pub format_action: Option<FormatAction>,
    /// 输入框右键菜单里的编辑命令（撤销 / 剪切 / 复制 / 粘贴 / 删除 / 全选）。
    pub edit_command: Option<EditCommand>,
    /// TextEdit 内发生的精确编辑序列（相对每步当时的草稿文本）。
    pub text_edits: Vec<DraftEdit>,
    /// TextEdit 的撤销 / 重做恢复了旧文本时，回传对应的实体快照，
    /// 避免用文本 diff 猜测两个相同 fallback 的 custom emoji 身份。
    pub restore_entities: Option<ComposerEntitySnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerEntitySnapshot {
    pub draft: String,
    pub emoji_spans: Vec<(usize, usize, i64)>,
    pub formats: Vec<DraftFormat>,
}

/// 格式动作：`kind = None` 表示清除格式；`range` 是 UTF-8 byte 区间（空 = 没选中文字）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatAction {
    pub kind: Option<FormatKind>,
    pub range: Range<usize>,
    /// 插入日期时选中的时间点（Unix 秒）；其它格式为 0。
    pub unix_time: i64,
}

/// 撤销 / 重做可用性（菜单灰显用）。
#[derive(Debug, Clone, Copy, Default)]
pub struct UndoAvailability {
    pub can_undo: bool,
    pub can_redo: bool,
}

/// 输入框右键菜单里的编辑命令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditCommand {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Delete,
    SelectAll,
}

/// 「格式设置」子菜单被点中的条目（区间由开菜单那一刻的选区决定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatMenuAction {
    Toggle(FormatKind),
    InsertDate,
    Clear,
}

/// 快捷键命中的格式命令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatShortcut {
    Toggle(FormatKind),
    Clear,
}

#[derive(Clone, Debug)]
struct ComposerSelectionState {
    range: Range<usize>,
    primary: usize,
}

fn composer_selection_id(field_id: egui::Id) -> egui::Id {
    field_id.with("text-selection-state")
}

fn composer_session_id(field_id: egui::Id) -> egui::Id {
    field_id.with("text-session-key")
}

fn char_to_byte_index(text: &str, char_index: usize) -> usize {
    char_to_byte(text, char_index)
}

fn byte_to_char_index(text: &str, byte: usize) -> usize {
    let byte = byte.min(text.len());
    let mut byte = byte;
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    text[..byte].chars().count()
}

fn snap_collapsed_cursor(text: &str, byte: usize) -> usize {
    let range = crate::data::text::grapheme_range_at(text, byte);
    if byte <= range.start {
        return range.start;
    }
    if byte >= range.end {
        return range.end;
    }
    let lo = byte_to_char_index(text, range.start);
    let at = byte_to_char_index(text, byte);
    let hi = byte_to_char_index(text, range.end);
    if at.saturating_sub(lo) < hi.saturating_sub(at) {
        range.start
    } else {
        range.end
    }
}

fn composer_byte_at_pointer(
    output: &egui::widgets::text_edit::TextEditOutput,
    draft: &str,
    pos: egui::Pos2,
) -> usize {
    let local = pos - output.galley_pos;
    let cursor = output
        .galley
        .cursor_from_pos(local + egui::vec2(output.galley.rect.left(), 0.0));
    let raw = char_to_byte(draft, cursor.index.0);
    snap_collapsed_cursor(draft, raw)
}

fn cursor_bytes(text: &str, range: CCursorRange) -> (Range<usize>, usize) {
    cursor_bytes_with_nav(text, range, false, false)
}

fn cursor_bytes_with_nav(
    text: &str,
    range: CCursorRange,
    move_left: bool,
    move_right: bool,
) -> (Range<usize>, usize) {
    let chars = range.as_sorted_char_range();
    let raw_start = char_to_byte_index(text, chars.start.0);
    let raw_end = char_to_byte_index(text, chars.end.0);
    if raw_start == raw_end {
        let cluster = crate::data::text::grapheme_range_at(text, raw_start);
        let cursor = if cluster.start < raw_start && raw_start < cluster.end {
            if move_right {
                cluster.end
            } else if move_left {
                cluster.start
            } else {
                snap_collapsed_cursor(text, raw_start)
            }
        } else {
            raw_start
        };
        return (cursor..cursor, cursor);
    }
    let snapped = crate::data::text::snap_grapheme_range(text, raw_start..raw_end);
    let forward = range.primary.index >= range.secondary.index;
    let primary = if forward { snapped.end } else { snapped.start };
    (snapped, primary)
}

fn store_selection_state(
    ctx: &egui::Context,
    field_id: egui::Id,
    range: Range<usize>,
    primary: usize,
) {
    ctx.data_mut(|data| {
        data.insert_temp(
            composer_selection_id(field_id),
            ComposerSelectionState { range, primary },
        );
    });
}

fn load_selection_state(ctx: &egui::Context, field_id: egui::Id) -> Option<ComposerSelectionState> {
    ctx.data(|data| data.get_temp::<ComposerSelectionState>(composer_selection_id(field_id)))
}

/// 当前输入框的光标 / 选区（UTF-8 byte）。表情选择器会先让 TextEdit 失焦，
/// 因此不能在点选表情时再读实时 focus 状态，必须读取输入组件每帧留下的快照。
pub(crate) fn composer_selection(ctx: &egui::Context, draft: &str) -> Range<usize> {
    let Some(field_id) = ctx.data(|data| data.get_temp::<egui::Id>(composer_field_key())) else {
        return draft.len()..draft.len();
    };
    if let Some(state) = load_selection_state(ctx, field_id) {
        if state.range.end <= draft.len()
            && draft.is_char_boundary(state.range.start)
            && draft.is_char_boundary(state.range.end)
        {
            return state.range;
        }
    }
    if let Some(state) = egui::TextEdit::load_state(ctx, field_id) {
        if let Some(range) = state.cursor.char_range() {
            return cursor_bytes(draft, range).0;
        }
    }
    draft.len()..draft.len()
}

/// 外部编辑完成后把光标准确放到新位置；`focus` 为 false 时保持选择器打开且不弹键盘。
pub(crate) fn set_composer_cursor(
    ctx: &egui::Context,
    draft: &str,
    range: Range<usize>,
    focus: bool,
) {
    composer_touch::invalidate(ctx);
    let Some(field_id) = ctx.data(|data| data.get_temp::<egui::Id>(composer_field_key())) else {
        return;
    };
    let range = crate::data::text::snap_grapheme_range(draft, range);
    let primary = range.end;
    store_selection_state(ctx, field_id, range.clone(), primary);
    let mut state = egui::TextEdit::load_state(ctx, field_id).unwrap_or_default();
    let cursor = CCursorRange {
        primary: CCursor::new(byte_to_char_index(draft, primary)),
        secondary: CCursor::new(byte_to_char_index(draft, range.start)),
        h_pos: None,
    };
    state.cursor.set_char_range(Some(cursor));
    egui::TextEdit::store_state(ctx, field_id, state);
    #[cfg(target_os = "android")]
    ctx.data_mut(|data| {
        data.insert_temp(
            composer_ime_snapshot_id(),
            ComposerImeSnapshot {
                draft: draft.to_string(),
                selection: range.clone(),
            },
        );
    });
    if focus {
        ctx.memory_mut(|memory| memory.request_focus(field_id));
    }
}

/// 包住 `String` 的 `TextBuffer`：所有删除先扩到完整字素簇，并把精确 byte 区间记下来。
///
/// 自定义 emoji 与草稿格式都按 byte range 绑定文字。若仍直接让 egui 的 `String`
/// 实现删除单个 scalar，组合 emoji 会被拆碎，两个相同 fallback 的 custom emoji 也无法
/// 判断删的是哪一个；这里把每次真实编辑交给 App 按顺序重放实体。
struct ComposerBuffer<'a> {
    text: &'a mut String,
    edits: &'a mut Vec<DraftEdit>,
    replaced_text: &'a mut Option<String>,
}

impl ComposerBuffer<'_> {
    fn byte_from_char_index(&self, index: CharIndex) -> usize {
        char_to_byte(self.text, index.0)
    }

    fn record_delete(&mut self, range: Range<usize>) -> Range<usize> {
        let range = crate::data::text::snap_grapheme_range(self.text, range);
        if range.start < range.end {
            self.edits.push(DraftEdit {
                range: range.clone(),
                replacement: String::new(),
            });
            self.text.drain(range.clone());
        }
        range
    }
}

impl egui::TextBuffer for ComposerBuffer<'_> {
    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        self.text
    }

    fn insert_text(&mut self, text: &str, char_index: CharIndex) -> usize {
        if text.is_empty() {
            return 0;
        }
        let byte = self.byte_from_char_index(char_index);
        self.edits.push(DraftEdit {
            range: byte..byte,
            replacement: text.to_string(),
        });
        self.text.insert_str(byte, text);
        text.chars().count()
    }

    fn delete_char_range(&mut self, char_range: Range<CharIndex>) {
        let start = self.byte_from_char_index(char_range.start);
        let end = self.byte_from_char_index(char_range.end);
        self.record_delete(start..end);
    }

    fn delete_previous_char(&mut self, cursor: CCursor) -> CCursor {
        let end = self.byte_from_char_index(cursor.index);
        let start = crate::data::text::previous_grapheme_boundary(self.text, end);
        if start >= end {
            return cursor;
        }
        self.record_delete(start..end);
        CCursor::new(byte_to_char_index(self.text, start))
    }

    fn delete_next_char(&mut self, cursor: CCursor) -> CCursor {
        let start = self.byte_from_char_index(cursor.index);
        let end = crate::data::text::next_grapheme_boundary(self.text, start);
        if end <= start {
            return cursor;
        }
        self.record_delete(start..end);
        CCursor::new(byte_to_char_index(self.text, start))
    }

    fn delete_selected_ccursor_range(&mut self, [min, max]: [CCursor; 2]) -> CCursor {
        let start = self.byte_from_char_index(min.index.min(max.index));
        let end = self.byte_from_char_index(min.index.max(max.index));
        let removed = self.record_delete(start..end);
        CCursor::new(byte_to_char_index(self.text, removed.start))
    }

    fn delete_surrounding_chars(
        &mut self,
        mut cursor_range: CCursorRange,
        before_chars: usize,
        after_chars: usize,
    ) -> CCursorRange {
        let [min, max] = cursor_range.sorted_cursors();
        let min_byte = self.byte_from_char_index(min.index);
        let max_byte = self.byte_from_char_index(max.index);
        let before_start = if before_chars > 0 {
            self.byte_from_char_index(CharIndex(min.index.0.saturating_sub(before_chars)))
        } else {
            min_byte
        };
        let after_char = max
            .index
            .0
            .saturating_add(after_chars)
            .min(self.text.chars().count());
        let after_end = if after_chars > 0 {
            self.byte_from_char_index(CharIndex(after_char))
        } else {
            max_byte
        };
        // 先删选区后的文本：不会改变选区前的字符下标。
        if after_end > max_byte {
            let _ = self.record_delete(max_byte..after_end);
        }
        if min_byte > before_start {
            let before = crate::data::text::snap_grapheme_range(self.text, before_start..min_byte);
            let removed_chars = self.text[before.clone()].chars().count();
            let _ = self.record_delete(before);
            if removed_chars > 0 {
                cursor_range.primary.index.0 =
                    cursor_range.primary.index.0.saturating_sub(removed_chars);
                cursor_range.secondary.index.0 =
                    cursor_range.secondary.index.0.saturating_sub(removed_chars);
            }
        }
        cursor_range
    }

    fn clear(&mut self) {
        if !self.text.is_empty() {
            self.edits.push(DraftEdit {
                range: 0..self.text.len(),
                replacement: String::new(),
            });
            self.text.clear();
        }
    }

    fn replace_with(&mut self, text: &str) {
        if self.text == text {
            return;
        }
        *self.replaced_text = Some(text.to_string());
        let edit = draft_format::common_edit(self.text, text);
        let range = edit.prefix..edit.old_end;
        let replacement = text[edit.prefix..edit.new_end].to_string();
        self.edits.push(DraftEdit {
            range: range.clone(),
            replacement: replacement.clone(),
        });
        self.text.replace_range(range, &replacement);
    }

    fn take(&mut self) -> String {
        let old = std::mem::take(self.text);
        if !old.is_empty() {
            self.edits.push(DraftEdit {
                range: 0..old.len(),
                replacement: String::new(),
            });
        }
        old
    }

    fn type_id(&self) -> TypeId {
        TypeId::of::<ComposerBuffer<'static>>()
    }
}

#[derive(Clone, Default)]
struct ComposerHistory {
    session_key: Option<i64>,
    entries: Vec<ComposerEntitySnapshot>,
    index: usize,
}

fn composer_history_id(field_id: egui::Id) -> egui::Id {
    field_id.with("composer-entity-history")
}

fn sync_composer_history(
    ctx: &egui::Context,
    field_id: egui::Id,
    session_key: i64,
    current: &ComposerEntitySnapshot,
) {
    ctx.data_mut(|data| {
        let history =
            data.get_temp_mut_or_default::<ComposerHistory>(composer_history_id(field_id));
        if history.session_key != Some(session_key) {
            history.session_key = Some(session_key);
            history.entries.clear();
            history.index = 0;
        }
        if history.entries.is_empty() {
            history.entries.push(current.clone());
            history.index = 0;
            return;
        }
        if history
            .entries
            .get(history.index)
            .is_some_and(|entry| entry == current)
        {
            return;
        }
        history.entries.truncate(history.index.saturating_add(1));
        history.entries.push(current.clone());
        const MAX_HISTORY: usize = 128;
        if history.entries.len() > MAX_HISTORY {
            let excess = history.entries.len() - MAX_HISTORY;
            history.entries.drain(..excess);
        }
        history.index = history.entries.len().saturating_sub(1);
    });
}

fn restore_composer_history(
    ctx: &egui::Context,
    field_id: egui::Id,
    session_key: i64,
    target: &str,
    undo: bool,
    redo: bool,
) -> Option<ComposerEntitySnapshot> {
    ctx.data_mut(|data| {
        let history =
            data.get_temp_mut_or_default::<ComposerHistory>(composer_history_id(field_id));
        if history.session_key != Some(session_key) || history.entries.is_empty() {
            return None;
        }
        let matches = |entry: &ComposerEntitySnapshot| entry.draft == target;
        let backward = (0..history.index)
            .rev()
            .find(|index| matches(&history.entries[*index]));
        let forward = (history.index.saturating_add(1)..history.entries.len())
            .find(|index| matches(&history.entries[*index]));
        let found = if undo {
            backward
        } else if redo {
            forward
        } else {
            backward.or(forward)
        }?;
        history.index = found;
        history.entries.get(found).cloned()
    })
}

fn composer_history_availability(ctx: &egui::Context, field_id: egui::Id) -> UndoAvailability {
    ctx.data_mut(|data| {
        let history =
            data.get_temp_mut_or_default::<ComposerHistory>(composer_history_id(field_id));
        let Some(current) = history.entries.get(history.index) else {
            return UndoAvailability::default();
        };
        UndoAvailability {
            can_undo: history.entries[..history.index]
                .iter()
                .rev()
                .any(|entry| entry.draft != current.draft),
            can_redo: history.entries[history.index.saturating_add(1)..]
                .iter()
                .any(|entry| entry.draft != current.draft),
        }
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InputShortcut {
    #[default]
    None,
    Send,
    Newline,
    EditLast,
    Cancel,
}

/// 纯快捷键分类，便于单测与 Root 复用。
pub fn shortcut_for(
    key: Key,
    modifiers: Modifiers,
    draft_empty: bool,
    can_send: bool,
    mode: ComposerMode,
) -> InputShortcut {
    let plain = modifiers.is_none();
    match key {
        Key::Escape if mode != ComposerMode::Compose && plain => InputShortcut::Cancel,
        Key::ArrowUp if draft_empty && plain => InputShortcut::EditLast,
        Key::Enter if modifiers.shift && !modifiers.alt && !modifiers.command => {
            InputShortcut::Newline
        }
        Key::Enter if plain && can_send => InputShortcut::Send,
        _ => InputShortcut::None,
    }
}

/// 旧接线：无回复/编辑上下文。
pub fn bar(ui: &mut Ui, draft: &mut String, show_ai: bool) -> InputOutcome {
    let mut picker = SenderPickerState::default();
    bar_with_context(ui, draft, show_ai, &InputContext::default(), &mut picker)
}

/// 状态化输入区。Root 将 App.chat_actions.composer 投影成 InputContext。
pub fn bar_with_context(
    ui: &mut Ui,
    draft: &mut String,
    show_ai: bool,
    context: &InputContext<'_>,
    picker: &mut SenderPickerState,
) -> InputOutcome {
    let mut outcome = InputOutcome::default();
    // App 把展开态归零（切会话 / 选中项 / 点外部）时同步清掉菜单宿主，
    // 否则线程页、AI 输入框、成员底栏这些不画输入条的分支会留下幽灵面板。
    if !context.attach_menu_open {
        menu::close();
    }
    // 托盘的 UI 状态跨帧保存在 egui 临时数据里：描述草稿是正在编辑的文本，
    // 每帧重建会让输入框的字一帧就消失。选中项以 App 的投影为准（唯一真源）。
    let mut tray_state = ui
        .ctx()
        .data(|data| data.get_temp::<tray::TrayState>(tray_state_id()))
        .unwrap_or_default();
    if tray_state.selected != context.attachments_selected {
        tray_state.selected = context.attachments_selected;
        tray_state.caption_draft.clear();
    }
    let avail = ui.available_rect_before_wrap();
    let full_w = avail.width();
    let show_sender = sender_picker::visible(context.sender, &context.senders);
    let ai_switch = ai_switch_progress(ui, show_ai, draft, context);
    let ai_visible = show_ai && draft.trim().is_empty();
    // 文字宽度 / 高度只在这里算一次：height_for_context 走同一组函数，
    // 否则底部条高和实际画出来的胶囊对不上。
    let field_w = field_width(full_w, ai_switch, show_sender);
    let field_h = field_height(ui, full_w, draft, &context.formats, ai_switch, show_sender);
    let pill_h = (field_h + FIELD_PAD_Y * 2.0).max(PILL_H_MIN);
    let context_h = context_height(
        (ui.available_width() - OUTER_PAD_X * 2.0).max(220.0),
        context,
    );
    let context_gap = if context_h > 0.0 { CONTEXT_GAP } else { 0.0 };
    let band_h = PAD_TOP + context_h + context_gap + pill_h + PAD_BOTTOM;
    let row = Rect::from_min_size(
        egui::pos2(avail.left(), avail.bottom() - band_h),
        egui::vec2(full_w.max(1.0), band_h),
    );
    ui.allocate_rect(row, Sense::hover());
    let pill = Rect::from_min_size(
        egui::pos2(row.left() + OUTER_PAD_X, row.bottom() - PAD_BOTTOM - pill_h),
        egui::vec2((full_w - OUTER_PAD_X * 2.0).max(220.0), pill_h),
    );
    let drag_active = ui.input(|input| !input.raw.hovered_files.is_empty());

    if context_h > 0.0 {
        let mut context_top = row.top() + PAD_TOP;
        if context.mode != ComposerMode::Compose {
            let mode_rect = Rect::from_min_size(
                egui::pos2(pill.left(), context_top),
                egui::vec2(pill.width(), MODE_H),
            );
            outcome.cancel_mode = draw_mode_banner(ui, mode_rect, context);
            context_top += MODE_H + CONTEXT_GAP;
        }
        let tray_h = tray::height(
            pill.width(),
            &tray::TrayData {
                items: &context.attachments,
            },
            context.attachments_selected,
        );
        if tray_h > 0.0 {
            let tray_rect = Rect::from_min_size(
                egui::pos2(pill.left(), context_top),
                egui::vec2(pill.width(), tray_h),
            );
            outcome.attachment_actions = tray::show(
                ui,
                tray_rect,
                &tray::TrayData {
                    items: &context.attachments,
                },
                &mut tray_state,
            );
            ui.ctx()
                .data_mut(|data| data.insert_temp(tray_state_id(), tray_state.clone()));
        }
    }

    // 输入胶囊同样走真实背景模糊：消息从背后滚过时被高斯糊开
    // 胶囊自己的半透明底色仍负责对比度。毛玻璃不可用时退回纯半透明。
    if let Some(frost) = ui.ctx().data(|data| {
        data.get_temp::<crate::ui::layout::frost::Frost>(crate::ui::layout::frost::handle_id())
    }) {
        frost.frost(ui, pill, CAP_RADIUS, 18.0, egui::Color32::TRANSPARENT);
    }

    // 松 `shadow-lg`。
    crate::ui::components::widgets::glass_shadow(ui, pill, CornerRadius::same(CAP_RADIUS as u8));
    ui.painter().rect(
        pill,
        CornerRadius::same(CAP_RADIUS as u8),
        pill_fill(),
        Stroke::new(
            1.0,
            if drag_active {
                theme::brand()
            } else {
                theme::divider()
            },
        ),
        egui::StrokeKind::Inside,
    );
    let center_y = pill.center().y;
    let send_rect = Rect::from_center_size(
        egui::pos2(pill.right() - BTN_INSET - BTN * 0.5, center_y),
        Vec2::splat(BTN),
    );
    let emoji_rect = Rect::from_center_size(
        egui::pos2(send_rect.left() - BTN_GAP - BTN * 0.5, center_y),
        Vec2::splat(BTN),
    );
    let sender_shift = if show_sender {
        sender_picker::BUTTON + sender_picker::BUTTON_GAP
    } else {
        0.0
    };
    let attach_rect = Rect::from_center_size(
        egui::pos2(pill.left() + sender_shift + BTN_INSET + BTN * 0.5, center_y),
        Vec2::splat(BTN),
    );
    // 发送身份选择器：只有多种身份时才出现。
    let mut sender_rect = None;
    if show_sender {
        let data = SenderPickerData {
            current: context.sender,
            entries: &context.senders,
        };
        let (opened, rect) =
            sender_picker::button(ui, picker, &data, pill.left() + BTN_INSET, center_y);
        sender_rect = Some(rect);
        if opened {
            outcome.sender_action = None;
            // 身份列表面板与附件菜单共用 Foreground 层：同时展开会互相遮挡（后开的全屏点击层
            // 会吃掉对另一块的点击），打开身份列表时先把附件菜单收起。
            menu::close();
            outcome.attach_menu_close = true;
        }
    }
    let ai_rect = (ai_switch > 0.001).then(|| {
        let side = BTN * ai_switch;
        let right = emoji_rect.left() - BTN_GAP * ai_switch;
        Rect::from_center_size(egui::pos2(right - side * 0.5, center_y), Vec2::splat(side))
    });
    // 文字区 = 胶囊里「附件按钮右缘 + 4pt」到「右侧按钮左边 12 + 8pt」之间，
    // 竖向只占文字自身高度、以胶囊中线为中心——单行时文字正好落在正中，
    // 不会贴着胶囊上沿。上下内边距算在 pill_h 里。
    let field_rect = Rect::from_min_size(
        egui::pos2(
            attach_rect.right() + ATTACH_TEXT_GAP,
            center_y - field_h * 0.5,
        ),
        egui::vec2(field_w, field_h),
    );
    // 曲别针按钮由 menu 画（外观 / 展开态都在那里）；点击只回报，翻转展开态是 App 的事。
    let mut menu_state = AttachMenuState {
        open: context.attach_menu_open,
    };
    // 按钮外观 / 展开态都由 menu::button 画。它在点击时内部翻转 open，所以
    // 「本帧 open 与投影进来的展开态不一致」就是「这一帧被点了」——ub 只回报点击，
    // 真正的展开态由 App 翻转（InputContext.attach_menu_open 下一帧再投影回来）。
    let attach_was_open = context.attach_menu_open;
    let attach_now_open = menu::button(ui, &mut menu_state, attach_rect, drag_active);
    outcome.attach_clicked = attach_now_open != attach_was_open;
    let attach_menu_anchor = attach_rect;

    let field_id = ui.scope_id().with("tdeeeg-message-input");
    // App 侧（移动端键盘 / 表情抽屉切换）要判断输入框是否拿到了焦点：把 id 记进 ctx。
    ui.ctx()
        .data_mut(|data| data.insert_temp(composer_field_key(), field_id));
    let session_changed = ui
        .ctx()
        .data(|data| data.get_temp::<i64>(composer_session_id(field_id)))
        != Some(context.session_key);
    if session_changed {
        ui.ctx().data_mut(|data| {
            data.remove::<ComposerSelectionState>(composer_selection_id(field_id));
            data.insert_temp(composer_session_id(field_id), context.session_key);
        });
        egui::TextEdit::store_state(
            ui.ctx(),
            field_id,
            egui::widgets::text_edit::TextEditState::default(),
        );
    }
    if ui
        .data_mut(|data| data.remove_temp::<bool>(composer_focus_request_id()))
        .unwrap_or(false)
    {
        ui.memory_mut(|memory| memory.request_focus(field_id));
    }
    let was_focused = ui.memory(|memory| memory.has_focus(field_id));
    let touch_prepared = composer_touch::prepare(
        ui.ctx(),
        field_id,
        ui.layer_id(),
        context.session_key,
        field_rect,
        pill,
        draft,
        context.picker_open,
    );
    let can_send = !draft.trim().is_empty() || !context.attachments.is_empty();
    let mut format_shortcut = None;
    // 附件菜单展开时先让菜单吃掉键盘：Esc / 上下键 / Enter 归通用菜单宿主所有。
    // 若不设这道门，回复 / 编辑态下 Esc 会先被 take_shortcut 当成「取消回复」吃掉，
    // 表现为「菜单按 Esc 关不掉，反而退出了回复」。
    if was_focused && !menu::is_open() {
        match take_shortcut(ui, draft.trim().is_empty(), can_send, context.mode) {
            InputShortcut::Send => outcome.send = true,
            InputShortcut::EditLast => outcome.edit_last_requested = true,
            InputShortcut::Cancel => outcome.cancel_mode = true,
            InputShortcut::Newline | InputShortcut::None => {}
        }
        // 格式快捷键必须在 TextEdit 之前取走：否则 Ctrl+B 之类会先被文本编辑当成普通按键处理。
        if context.formatting {
            format_shortcut = take_format_shortcut(ui);
        }
    }

    // 上一帧菜单产生的编辑命令：在 TextEdit 之前注入，由它自己的编辑逻辑执行。
    if let Some(command) = ui.data(|data| data.get_temp::<EditCommand>(pending_edit_id())) {
        ui.data_mut(|data| data.remove::<EditCommand>(pending_edit_id()));
        inject_edit_command(ui, command);
    }
    // 右击要在 TextEdit 之前先认出来：egui 的 TextEdit 用 `pointer.any_pressed()`
    // 判断「开始拖动/点选」，它对右键按下同样为真，于是右击会把光标挪到点击处、
    // 顺手清掉选区——表现为「右击后选中的文字没了，格式菜单也拿不到区间」。
    // 只有右击落在输入框上才算：否则在消息区右击也会弹出格式菜单。
    // 输入条本身装在底部浮层带里，先登记这块原始指针热区，再按上层屏障 / Area 归属过滤：
    // 弹窗、菜单或别的浮层盖住输入框时，右键不能隔着它们打开输入格式菜单。
    let format_zone = field_id.with("format_menu_hit");
    crate::ui::components::touch::note_hit_target(ui.ctx(), format_zone, pill, ui.layer_id());
    let right_click = if context.formatting {
        ui.input(|input| {
            input
                .pointer
                .secondary_pressed()
                .then(|| input.pointer.interact_pos())
        })
        .flatten()
        .filter(|pos| {
            pill.contains(*pos)
                && crate::ui::components::touch::raw_pointer_available(
                    ui.ctx(),
                    *pos,
                    format_zone,
                    format_zone,
                    ui.layer_id(),
                )
        })
    } else {
        None
    };
    // 右击前的选区 / 光标：从上一帧存下的完整状态里取（TextEdit 本帧会清选区）。
    let selection_state_before_right_click =
        load_selection_state(ui.ctx(), field_id).filter(|state| {
            state.range.end <= draft.len()
                && draft.is_char_boundary(state.range.start)
                && draft.is_char_boundary(state.range.end)
                && draft.is_char_boundary(state.primary)
        });

    let mut layouter = |ui: &Ui, buffer: &dyn egui::TextBuffer, wrap_width: f32| {
        composer_layouter(
            ui,
            buffer.as_str(),
            &context.formats,
            &context.emoji_spans,
            wrap_width,
        )
    };
    let before = draft.clone();
    let current_snapshot = ComposerEntitySnapshot {
        draft: draft.clone(),
        emoji_spans: context.emoji_spans.clone(),
        formats: context.formats.clone(),
    };
    sync_composer_history(ui.ctx(), field_id, context.session_key, &current_snapshot);
    let undo_state = composer_history_availability(ui.ctx(), field_id);
    let (undo_requested, redo_requested) = ui.input(|input| {
        input
            .events
            .iter()
            .fold((false, false), |(undo, redo), event| {
                let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                else {
                    return (undo, redo);
                };
                if !modifiers.command || modifiers.alt {
                    return (undo, redo);
                }
                match *key {
                    Key::Z if modifiers.shift => (undo, true),
                    Key::Z => (true, redo),
                    Key::Y => (undo, true),
                    _ => (undo, redo),
                }
            })
    });
    let mut recorded_edits = Vec::new();
    let mut replaced_text = None;
    let mut output = {
        let mut field_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(field_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let mut buffer = ComposerBuffer {
            text: draft,
            edits: &mut recorded_edits,
            replaced_text: &mut replaced_text,
        };
        egui::TextEdit::multiline(&mut buffer)
            .id(field_id)
            // 右击那一帧关掉交互：egui 的 TextEdit 用 `pointer.any_pressed()` 判断按下，
            // 右键按下同样为真，会把光标挪到点击处、清掉选区（用户看到的「选中被清空」）。
            // `Sense::hover()` 时 TextEdit 不处理指针，选区原样保留，下一帧自动恢复交互。
            .interactive(right_click.is_none() && touch_prepared.interactive)
            // 只画文字：底色 / 描边 / 圆角都由下面的胶囊负责。
            // 这里的 `.frame(NONE)` 会让 egui 丢掉 `.margin(..)`（builder.rs 里只有 frame 为
            // None 时才会把 margin 写进 frame.inner_margin），所以内边距改由 field_rect 让出来。
            .frame(egui::Frame::NONE)
            // 字体与 field_height 量高度用的是同一个：否则字数一多行高就对不上，
            // 文字会从 field_rect 里溢出来。
            .font(field_font())
            // 草稿的粗体 / 斜体 / 下划线 / 等宽 / 引用 / 剧透在这里实时渲染。
            .layouter(&mut layouter)
            // egui 的 TextEdit 不写 desired_width 时按 style.spacing.text_edit_width（默认 280pt）
            // 分配宽度、按一行文字的高度分配高度：胶囊里的输入框实际只有左边一小块可点，
            // 右边一大片点上去没有反应。这里让它铺满上层算好的 field_rect。
            .desired_width(field_w)
            .min_size(egui::vec2(field_w, field_h))
            .align(egui::Align2::LEFT_TOP)
            .hint_text(if drag_active {
                crate::i18n::tr_owned("own.message.release_to_attach").to_owned()
            } else {
                context
                    .placeholder
                    .clone()
                    .unwrap_or_else(|| crate::i18n::tr_owned("own.common.write_something"))
            })
            .text_color(theme::text_primary())
            .desired_rows(1)
            .show(&mut field_ui)
    };
    outcome.text_edits = recorded_edits;
    if let Some(target) = replaced_text.as_deref() {
        if target == draft {
            outcome.restore_entities = restore_composer_history(
                ui.ctx(),
                field_id,
                context.session_key,
                target,
                undo_requested,
                redo_requested,
            );
        }
    }
    // 光标 / 选区端点吸附到完整字素簇；同时把吸附结果写回 TextEditState，
    // 下一帧的方向键、复制和继续输入都从同一个合法位置出发。
    if let Some(cursor_range) = output.cursor_range {
        let (move_left, move_right) = ui.input(|input| {
            let pressed = |key| {
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key {
                            key: event_key,
                            pressed: true,
                            ..
                        } if *event_key == key
                    )
                })
            };
            (pressed(Key::ArrowLeft), pressed(Key::ArrowRight))
        });
        let (range, primary) = cursor_bytes_with_nav(draft, cursor_range, move_left, move_right);
        let snapped = CCursorRange {
            primary: CCursor::new(byte_to_char_index(draft, primary)),
            secondary: CCursor::new(byte_to_char_index(
                draft,
                if primary == range.end {
                    range.start
                } else {
                    range.end
                },
            )),
            h_pos: None,
        };
        if output.state.cursor.char_range() != Some(snapped) {
            output.state.cursor.set_char_range(Some(snapped));
            egui::TextEdit::store_state(ui.ctx(), field_id, output.state.clone());
        }
        output.cursor_range = Some(snapped);
        store_selection_state(ui.ctx(), field_id, range, primary);
    } else if output.response.gained_focus() {
        // 首次点击聚焦发生在 TextEdit 内部：output.cursor_range 本帧仍为 None，
        // 但 state 已经按点击位置写好。这里要同步快照，不能用上一帧的末尾光标覆盖。
        if let Some(cursor) = output.state.cursor.char_range() {
            let (range, primary) = cursor_bytes(draft, cursor);
            store_selection_state(ui.ctx(), field_id, range, primary);
        }
    } else if was_focused {
        if let Some(state) = load_selection_state(ui.ctx(), field_id) {
            output.state.cursor.set_char_range(Some(CCursorRange {
                primary: CCursor::new(byte_to_char_index(draft, state.primary)),
                secondary: CCursor::new(byte_to_char_index(
                    draft,
                    if state.primary == state.range.end {
                        state.range.start
                    } else {
                        state.range.end
                    },
                )),
                h_pos: None,
            }));
            egui::TextEdit::store_state(ui.ctx(), field_id, output.state.clone());
        }
    } else if !context.picker_open {
        // 普通失焦（点消息 / 空白）后旧选区已经不可见，不能留给后续表情插入或菜单误用。
        // picker 打开期间是例外：刚才的选区正是待替换范围，必须保留到点选表情之后。
        let cursor = load_selection_state(ui.ctx(), field_id)
            .map(|state| state.primary.min(draft.len()))
            .unwrap_or(draft.len());
        let cursor = crate::data::text::snap_grapheme_range(draft, cursor..cursor).start;
        store_selection_state(ui.ctx(), field_id, cursor..cursor, cursor);
        let mut state = egui::TextEdit::load_state(ui.ctx(), field_id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(byte_to_char_index(
                draft, cursor,
            )))));
        egui::TextEdit::store_state(ui.ctx(), field_id, state);
    }
    // 输入框里的剧透要和正文同一套粒子（而不是普通灰底）。TextEdit 已经把文字按正常颜色
    // 画出来了，这里按草稿实体的 byte 区间在 galley 上叠一层粒子；光标 / 选区 / 编辑
    // 仍由 TextEdit 自己处理。
    paint_composer_custom_emojis(ui, &output, draft, &context.emoji_spans);
    if context.formatting {
        let spans = spoiler_spans(draft, &context.formats);
        if !spans.is_empty() {
            let style = crate::ui::components::spoiler::editor_style(theme::text_primary());
            let now = ui.input(|input| input.time);
            crate::ui::components::spoiler::paint_galley_runs(
                ui,
                output.galley_pos,
                &output.galley,
                output.text_clip_rect,
                draft,
                &spans,
                now,
                style,
                field_id.value(),
            );
        }
    }
    let touch = composer_touch::after_edit(
        ui,
        field_id,
        draft,
        &output,
        field_rect,
        pill,
        context.formatting,
        &context.formats,
        &context.emoji_spans,
        context.picker_open,
    );
    let composer_touch::Outcome {
        edits: touch_edits,
        format_action: touch_format_action,
        pasted_image: touch_pasted_image,
        pasted_files: touch_pasted_files,
    } = touch;
    let touch_edited = !touch_edits.is_empty();
    let mut direct_edited = touch_edited;
    let mut manual_pasted_image = touch_pasted_image;
    let mut manual_pasted_files = touch_pasted_files;
    outcome.text_edits.extend(touch_edits);
    if touch_format_action.is_some() {
        outcome.format_action = touch_format_action;
    }
    outcome.draft_changed = before != *draft;
    // 选区（UTF-8 byte）：TextEdit 的 cursor_range 是字符下标，实体一律按 byte 存。
    let selection = if touch_edited {
        0..0
    } else {
        output
            .cursor_range
            .map(|range| {
                let chars = range.as_sorted_char_range();
                char_to_byte(draft, chars.start.0)..char_to_byte(draft, chars.end.0)
            })
            .unwrap_or(0..0)
    };
    // 右击时保留上一帧的选区；没有选区时把光标落到右击位置（工具条按钮 / 按钮外区域
    // 仍沿用上一帧光标），这样粘贴和无选区插入日期不会固定跑到文本开头。
    let menu_selection = if right_click.is_some() {
        let previous = selection_state_before_right_click.as_ref();
        if previous.is_some_and(|state| !state.range.is_empty()) {
            previous.map(|state| state.range.clone()).unwrap_or(0..0)
        } else {
            let pointer_caret = right_click
                .filter(|pos| output.response.rect.contains(*pos))
                .map(|pos| composer_byte_at_pointer(&output, draft, pos));
            let caret = pointer_caret
                .or_else(|| previous.map(|state| state.primary))
                .unwrap_or(draft.len())
                .min(draft.len());
            caret..caret
        }
    } else {
        selection.clone()
    };
    if let Some(shortcut) = format_shortcut {
        outcome.format_action = Some(FormatAction {
            kind: match shortcut {
                FormatShortcut::Toggle(kind) => Some(kind),
                FormatShortcut::Clear => None,
            },
            range: selection.clone(),
            unix_time: 0,
        });
    }
    // 输入框右键菜单：整张菜单（撤销 / 重做 / 剪切 / 复制 / 粘贴 / 删除 /
    // 格式设置 ▸ / 全选），「格式设置」是子菜单。只在输入框上右击时打开，
    // 不随选区自动出现，占 0 布局高度（Foreground 浮层）。
    if context.formatting {
        let selection_for_menu = menu_selection.clone();
        if let Some(pointer) = right_click {
            let clipboard_content = match crate::app_lifecycle::read_clipboard_content() {
                Ok(content) => content,
                Err(error) => {
                    eprintln!("[composer] 读取剪贴板失败：{error}");
                    crate::app_lifecycle::ClipboardContent::default()
                }
            };
            let can_paste = !clipboard_content.is_empty();
            ui.data_mut(|data| {
                data.insert_temp(clipboard_paste_id(), clipboard_content);
            });
            format_menu::open(
                ui.ctx(),
                pointer,
                format_menu::ComposerMenuData {
                    text: draft,
                    selection: selection_for_menu.clone(),
                    formats: &context.formats,
                    can_undo: undo_state.can_undo,
                    can_redo: undo_state.can_redo,
                    has_selection: !selection_for_menu.is_empty(),
                    can_paste,
                },
            );
            menu::close();
        }
        if let Some(action) = format_menu::show(ui.ctx()) {
            match action {
                format_menu::ComposerMenuAction::Format(action, range) => {
                    // 区间来自开菜单那一刻（见 ComposerMenuAction::Format 的说明）。
                    outcome.format_action = Some(FormatAction {
                        kind: match action {
                            FormatMenuAction::Toggle(kind) => Some(kind),
                            FormatMenuAction::InsertDate => Some(FormatKind::Date),
                            FormatMenuAction::Clear => None,
                        },
                        range,
                        unix_time: 0,
                    });
                    ui.memory_mut(|memory| memory.request_focus(field_id));
                }
                format_menu::ComposerMenuAction::Edit(command, menu_range) => {
                    let range = if menu_range.end <= draft.len()
                        && draft.is_char_boundary(menu_range.start)
                        && draft.is_char_boundary(menu_range.end)
                    {
                        crate::data::text::snap_grapheme_range(draft, menu_range)
                    } else {
                        0..0
                    };
                    match command {
                        EditCommand::Undo | EditCommand::Redo => {
                            // 撤销 / 重做由 TextEdit 自己的 undoer 处理，下一帧注入按键。
                            ui.data_mut(|data| data.insert_temp(pending_edit_id(), command));
                            outcome.edit_command = Some(command);
                            ui.memory_mut(|memory| memory.request_focus(field_id));
                            ui.ctx().request_repaint();
                        }
                        EditCommand::Copy => {
                            let text = draft.get(range).unwrap_or_default().to_string();
                            if !text.is_empty() {
                                ui.ctx().copy_text(text);
                                crate::ui::components::toast::success(crate::i18n::tr(
                                    "TextCopied",
                                    "已复制文本到剪贴板",
                                ));
                            }
                            ui.memory_mut(|memory| memory.request_focus(field_id));
                        }
                        EditCommand::Cut => {
                            let text = draft.get(range.clone()).unwrap_or_default().to_string();
                            if !text.is_empty() {
                                ui.ctx().copy_text(text);
                                outcome.text_edits.push(DraftEdit {
                                    range: range.clone(),
                                    replacement: String::new(),
                                });
                                composer_touch::apply_direct_edit(
                                    ui.ctx(),
                                    field_id,
                                    draft,
                                    range,
                                    "",
                                );
                                direct_edited = true;
                                outcome.draft_changed = true;
                                crate::ui::components::toast::success(crate::i18n::tr(
                                    "TextCopied",
                                    "已复制文本到剪贴板",
                                ));
                            }
                            ui.memory_mut(|memory| memory.request_focus(field_id));
                        }
                        EditCommand::Delete => {
                            if range.start < range.end {
                                outcome.text_edits.push(DraftEdit {
                                    range: range.clone(),
                                    replacement: String::new(),
                                });
                                composer_touch::apply_direct_edit(
                                    ui.ctx(),
                                    field_id,
                                    draft,
                                    range,
                                    "",
                                );
                                direct_edited = true;
                                outcome.draft_changed = true;
                            }
                            ui.memory_mut(|memory| memory.request_focus(field_id));
                        }
                        EditCommand::Paste => {
                            let cached = ui.data_mut(|data| {
                                data.remove_temp::<crate::app_lifecycle::ClipboardContent>(
                                    clipboard_paste_id(),
                                )
                            });
                            let effect = if let Some(content) = cached {
                                apply_clipboard_content(
                                    ui.ctx(),
                                    field_id,
                                    draft,
                                    range.clone(),
                                    content,
                                    &mut outcome.text_edits,
                                )
                            } else {
                                paste_from_clipboard(
                                    ui.ctx(),
                                    field_id,
                                    draft,
                                    range.clone(),
                                    &mut outcome.text_edits,
                                )
                            };
                            match effect {
                                ClipboardPasteEffect::Text => {
                                    direct_edited = true;
                                    outcome.draft_changed = true;
                                }
                                ClipboardPasteEffect::Image => {
                                    manual_pasted_image = true;
                                    set_composer_cursor(
                                        ui.ctx(),
                                        draft,
                                        range.end..range.end,
                                        true,
                                    );
                                }
                                ClipboardPasteEffect::Files(paths) => {
                                    manual_pasted_files.extend(paths);
                                    set_composer_cursor(
                                        ui.ctx(),
                                        draft,
                                        range.end..range.end,
                                        true,
                                    );
                                }
                                ClipboardPasteEffect::Empty => {}
                            }
                            ui.memory_mut(|memory| memory.request_focus(field_id));
                        }
                        EditCommand::SelectAll => {
                            let range = 0..draft.len();
                            store_selection_state(ui.ctx(), field_id, range.clone(), draft.len());
                            let mut state =
                                egui::TextEdit::load_state(ui.ctx(), field_id).unwrap_or_default();
                            state.cursor.set_char_range(Some(CCursorRange::two(
                                CCursor::new(0),
                                CCursor::new(draft.chars().count()),
                            )));
                            egui::TextEdit::store_state(ui.ctx(), field_id, state);
                            ui.memory_mut(|memory| memory.request_focus(field_id));
                        }
                    }
                }
            }
        }
        if !format_menu::is_open() {
            ui.data_mut(|data| {
                let _ = data
                    .remove_temp::<crate::app_lifecycle::ClipboardContent>(clipboard_paste_id());
            });
        }
    }
    let cursor_byte = if direct_edited {
        composer_selection(ui.ctx(), draft).end
    } else {
        output
            .cursor_range
            .map(|range| {
                draft
                    .char_indices()
                    .nth(range.primary.index.into())
                    .map(|(byte, _)| byte)
                    .unwrap_or(draft.len())
            })
            .unwrap_or(draft.len())
    };
    outcome.mention = mention_at_cursor(draft, cursor_byte);
    outcome.command = command_at_cursor(draft, cursor_byte);
    outcome.paste_images = if was_focused || manual_pasted_image {
        ui.input(|input| {
            input
                .events
                .iter()
                .filter(|event| matches!(event, egui::Event::PasteImage(_)))
                .count()
        })
    } else {
        0
    };
    outcome.dropped_files = ui.input(|input| {
        input
            .raw
            .dropped_files
            .iter()
            .map(|file| PathBuf::from(file.path()))
            .collect()
    });
    outcome.dropped_files.extend(manual_pasted_files);

    if outcome.send || outcome.edit_last_requested || outcome.cancel_mode {
        ui.memory_mut(|memory| memory.request_focus(field_id));
    }
    if let Some(rect) = ai_rect {
        if ai_visible {
            outcome.ai_clicked = circle_button_with_opacity(
                ui,
                rect,
                "composer_ai",
                Icon::Sparkles,
                false,
                true,
                ai_switch,
            );
        } else {
            paint_circle_button(ui, rect, Icon::Sparkles, false, true, false, ai_switch);
        }
        if outcome.ai_clicked {
            let cursor = composer_selection(ui.ctx(), draft).end;
            store_selection_state(ui.ctx(), field_id, cursor..cursor, cursor);
            composer_touch::invalidate(ui.ctx());
        }
    }
    let emoji_icon = if context.emoji_picker_open {
        Icon::Keyboard
    } else {
        Icon::Smile
    };
    let emoji_clicked = circle_button(ui, emoji_rect, "composer_emoji", emoji_icon, false, true);
    if emoji_clicked {
        outcome.emoji_anchor = Some(emoji_rect);
    }
    if circle_button(ui, send_rect, "composer_send", Icon::Send, true, can_send) {
        outcome.send = true;
        composer_touch::invalidate(ui.ctx());
        store_selection_state(ui.ctx(), field_id, draft.len()..draft.len(), draft.len());
    }
    // 身份列表画在输入胶囊之上（向上展开）：放在最后画，避免被胶囊 / 按钮盖住。
    if let Some(anchor) = sender_rect {
        let data = SenderPickerData {
            current: context.sender,
            entries: &context.senders,
        };
        let (action, still_open) = sender_picker::panel(ui, picker, &data, anchor);
        if !still_open {
            picker.open = false;
        }
        if !matches!(action, SenderPickerAction::None) {
            outcome.sender_action = Some(action);
        }
    }
    // 附件菜单面板放在最后画（Area + Order::Foreground，不会被胶囊 / 身份面板盖住）。
    // 附件菜单面板放在最后画（ContextMenu 自建 Foreground Area，不会被胶囊 / 身份面板盖住）。
    // 「是否展开」的唯一真源仍是 App 的 attach_menu_open，这里只持有菜单宿主本身。
    let menu_data = AttachMenuData {
        rights: &context.attach_rights,
        premium_locked: context.premium_locked,
    };
    let (menu_action, menu_still_open) =
        menu::panel(ui, &mut menu_state, &menu_data, attach_menu_anchor);
    if let Some(action) = menu_action {
        outcome.attach_menu_action = Some(action);
        outcome.attach_menu_close = true;
    } else if context.attach_menu_open && !menu_still_open {
        // 菜单自己关掉（点外部 / Esc / 无可选项）也要回传，App 才能把展开态归零；
        // 漏掉这一支，下一帧 panel 看到 App 仍是展开态会重新 open，表现为「关不掉」。
        outcome.attach_menu_close = true;
    }
    #[cfg(target_os = "android")]
    {
        let ime_selection = composer_selection(ui.ctx(), draft);
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                composer_ime_snapshot_id(),
                ComposerImeSnapshot {
                    draft: draft.clone(),
                    selection: ime_selection,
                },
            );
        });
    }
    outcome
}

/// 输入框 TextEdit 的 egui Id 在 ctx 临时数据里的 key（App 用它判断输入框是否聚焦）。
pub(crate) fn composer_field_key() -> egui::Id {
    egui::Id::unique("tdeeeg-composer-field-id")
}

#[cfg(target_os = "android")]
#[derive(Clone)]
struct ComposerImeSnapshot {
    draft: String,
    selection: Range<usize>,
}

#[cfg(target_os = "android")]
fn composer_ime_snapshot_id() -> egui::Id {
    egui::Id::unique("tdeeeg-composer-ime-snapshot")
}

/// 最近一帧真正绘制过的输入条文本与选区。
///
/// Android IME 在下一帧绘制前换算 `deleteSurroundingText`；主会话与评论线程共用同一个
/// `field_id`，所以必须用这个逐帧快照，不能固定读取 `App::draft`。
#[cfg(target_os = "android")]
pub(crate) fn composer_ime_snapshot(ctx: &egui::Context) -> Option<(String, Range<usize>)> {
    ctx.data(|data| {
        data.get_temp::<ComposerImeSnapshot>(composer_ime_snapshot_id())
            .map(|snapshot| (snapshot.draft, snapshot.selection))
    })
}

fn composer_focus_request_id() -> egui::Id {
    egui::Id::unique("tdeeeg-composer-focus-request")
}

/// 请求下一帧把焦点交给输入条：移动端从表情抽屉切回键盘时调用，输入框重新聚焦后
/// egui-winit 会调 Android 的 showSoftInput，键盘随 inset 一起升起。
pub(crate) fn request_composer_focus(ctx: &egui::Context) {
    ctx.data_mut(|data| data.insert_temp(composer_focus_request_id(), true));
    ctx.request_repaint();
}

/// 光标位于 @token 内时返回 mention 查询；邮箱地址不触发。
pub fn mention_at_cursor(draft: &str, cursor: usize) -> Option<MentionQuery> {
    let mut cursor = cursor.min(draft.len());
    while !draft.is_char_boundary(cursor) {
        cursor = cursor.saturating_sub(1);
    }
    let prefix = &draft[..cursor];
    let relative = prefix.rfind('@')?;
    let start = relative;
    let query = &prefix[start + 1..];
    if query.chars().any(|ch| ch.is_whitespace() || ch == '@') {
        return None;
    }
    if let Some(before) = prefix[..start].chars().last() {
        if !before.is_whitespace() && !matches!(before, '(' | '[' | '{') {
            return None;
        }
    }
    Some(MentionQuery {
        start,
        end: cursor,
        query: query.to_owned(),
    })
}

/// 光标位于消息开头的 `/command` token 内时返回命令查询；命令后跟空白即停止。
///
/// 只认消息开头（忽略前导空白）的斜杠，正文 / URL 中间的 `/` 不触发命令菜单。
pub fn command_at_cursor(draft: &str, cursor: usize) -> Option<CommandQuery> {
    let mut cursor = cursor.min(draft.len());
    while !draft.is_char_boundary(cursor) {
        cursor = cursor.saturating_sub(1);
    }
    let prefix = &draft[..cursor];
    let start = prefix.rfind('/')?;
    if !prefix[..start].trim().is_empty() {
        return None;
    }
    let query = &prefix[start + 1..];
    if query
        .chars()
        .any(|ch| ch.is_whitespace() || ch == '/' || ch == '@')
    {
        return None;
    }
    Some(CommandQuery {
        start,
        end: cursor,
        query: query.to_owned(),
    })
}

/// 用完整 @username 替换当前 token，并保留光标后的正文。
pub fn replace_mention(
    draft: &mut String,
    mention: &MentionQuery,
    replacement: &str,
) -> Option<Range<usize>> {
    let (range, insertion) = mention_replacement(draft, mention, replacement)?;
    draft.replace_range(range, &insertion);
    Some(mention.start..mention.start + replacement.len())
}

/// 计算 mention 替换的精确编辑，交由 App 的统一草稿入口执行（同步实体与光标）。
pub fn mention_replacement(
    draft: &str,
    mention: &MentionQuery,
    replacement: &str,
) -> Option<(Range<usize>, String)> {
    token_replacement(draft, mention.start, mention.end, replacement)
}

/// 计算 `/command` token 的替换编辑；与 mention 共用「末尾补一个空格」规则。
pub fn command_replacement(
    draft: &str,
    command: &CommandQuery,
    replacement: &str,
) -> Option<(Range<usize>, String)> {
    token_replacement(draft, command.start, command.end, replacement)
}

fn token_replacement(
    draft: &str,
    start: usize,
    end: usize,
    replacement: &str,
) -> Option<(Range<usize>, String)> {
    if start > end
        || end > draft.len()
        || !draft.is_char_boundary(start)
        || !draft.is_char_boundary(end)
    {
        return None;
    }
    let mut insertion = replacement.to_owned();
    let suffix_starts_space = draft[end..].chars().next().is_some_and(char::is_whitespace);
    if !insertion.ends_with(' ') && !suffix_starts_space {
        insertion.push(' ');
    }
    Some((start..end, insertion))
}

fn context_height(width: f32, context: &InputContext<'_>) -> f32 {
    let mut height = if context.mode != ComposerMode::Compose {
        MODE_H
    } else {
        0.0
    };
    let tray_h = tray::height(
        width,
        &tray::TrayData {
            items: &context.attachments,
        },
        context.attachments_selected,
    );
    if tray_h > 0.0 {
        if height > 0.0 {
            height += CONTEXT_GAP;
        }
        height += tray_h;
    }
    height
}

fn draw_mode_banner(ui: &mut Ui, rect: Rect, context: &InputContext<'_>) -> bool {
    // 回复条 px-3 py-2 rounded-2xl（16），编辑条同几何但用橙色语义色。
    ui.painter().rect(
        rect,
        CornerRadius::same(16),
        theme::card_bg(),
        Stroke::new(1.0, theme::divider()),
        egui::StrokeKind::Inside,
    );
    let (icon, label, accent) = match context.mode {
        ComposerMode::Reply => (
            Icon::Reply,
            crate::i18n::tr("Reply", "Reply"),
            theme::peer_accent_color(context.reply_accent),
        ),
        ComposerMode::Edit => (
            Icon::Pencil,
            crate::i18n::tr("Edit", "Edit"),
            theme::warning(),
        ),
        ComposerMode::Compose => return false,
    };
    if context.mode == ComposerMode::Reply {
        // 与 Unigram ChatView.ComposerHeaderReference 复用 MessageReply 同口径：
        // 10% 对端强调色底 + 右上自定义 emoji 图案；图标 / 标题取对端强调主色。
        let radius = CornerRadius::same(16);
        peer_accent::paint_surface(ui, rect, radius, context.reply_accent);
        let _ = emoji::paint_reply_pattern(ui, context.reply_background_emoji, rect, accent);
    }
    // 编辑媒体说明：左侧换成媒体缩略图（与回复条同几何，左边显示被编辑消息的小图）；
    // 没有缩略图时仍画图标。
    let thumbnail = context
        .edit_banner
        .filter(|banner| banner.caption && (banner.photo.is_some() || banner.file_id > 0));
    let mut text_left = rect.left() + 36.0;
    if let Some(banner) = thumbnail {
        // 横幅 48 高、上下各 8（py-2）：小图最高 32。
        let side = (rect.height() - 16.0).clamp(16.0, 32.0);
        let thumb_rect = Rect::from_min_size(
            egui::pos2(rect.left() + 12.0, rect.center().y - side * 0.5),
            Vec2::splat(side),
        );
        crate::ui::pages::message::media_cache::paint(
            ui,
            thumb_rect,
            banner.file_id,
            banner.local_path.as_deref(),
            banner.photo.as_ref(),
            CornerRadius::same(6),
            false,
            crate::tdlib::queue::Priority::Normal,
        );
        text_left = thumb_rect.right() + 8.0;
    }
    if thumbnail.is_none() {
        // 左侧 px-3（12）+ w-4 图标（16）：中心 = 12 + 8。
        icons::paint(
            ui,
            icon,
            Rect::from_center_size(
                egui::pos2(rect.left() + 20.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            accent,
        );
    }
    // w-6 h-6 关闭钮，右侧 px-3。
    let close_rect = Rect::from_center_size(
        egui::pos2(rect.right() - 24.0, rect.center().y),
        Vec2::splat(24.0),
    );
    // 文本从图标 / 缩略图右侧 gap-2（8）起，上下 py-2（8）。
    let text_rect = Rect::from_min_max(
        egui::pos2(text_left, rect.top() + 8.0),
        egui::pos2(close_rect.left() - 8.0, rect.bottom() - 8.0),
    );
    let mut text_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    text_ui.spacing_mut().item_spacing.y = 0.0;
    text_ui.add(
        egui::Label::new(
            RichText::new(label)
                .font(theme::bold_font(12.0))
                .color(accent),
        )
        .truncate(),
    );
    text_ui.add(
        egui::Label::new(
            RichText::new(&context.preview)
                .size(12.0)
                .color(theme::text_muted()),
        )
        .truncate(),
    );
    let response = ui.interact(
        close_rect,
        ui.scope_id().with("composer_cancel_mode"),
        Sense::click(),
    );
    icons::paint(
        ui,
        Icon::Close,
        Rect::from_center_size(close_rect.center(), Vec2::splat(14.0)),
        if response.hovered() {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
    );
    response.clicked()
}

/// 输入区文字字体：TextEdit 与 field_height 量高度必须用同一个，否则换行行高对不上。
fn field_font() -> egui::FontId {
    egui::FontId::proportional(FIELD_FONT)
}

fn field_height(
    ui: &Ui,
    full_w: f32,
    draft: &str,
    formats: &[DraftFormat],
    ai_switch: f32,
    show_sender: bool,
) -> f32 {
    let wrap = field_width(full_w, ai_switch, show_sender).max(80.0);
    let text = if draft.is_empty() {
        crate::i18n::tr_owned("own.common.write_something")
    } else {
        draft.to_owned()
    };
    // 草稿要走和 TextEdit 完全相同的布局器：粗体 / 等宽会改变行高，用纯文本量高会裁字。
    let galley = composer_layouter(ui, &text, formats, &[], wrap);
    // 只取文字自身高度：胶囊高 = 这里 + 上下内边距（FIELD_PAD_Y × 2），居中由调用方保证。
    // 只取文字自身高度再做下限夹取，保证单行文字在胶囊中垂直居中。
    galley.size().y.clamp(FIELD_FONT, FIELD_MAX_H)
}

fn field_width(full_w: f32, ai_switch: f32, show_sender: bool) -> f32 {
    let pill_w = (full_w - OUTER_PAD_X * 2.0).max(220.0);
    // 身份选择器占 40 直径 + 8 间距：附件按钮与输入框整体右移。
    let sender_shift = if show_sender {
        sender_picker::BUTTON + sender_picker::BUTTON_GAP
    } else {
        0.0
    };
    let attach_right = OUTER_PAD_X + sender_shift + BTN_INSET + BTN;
    let send_center = OUTER_PAD_X + pill_w - BTN_INSET - BTN * 0.5;
    let emoji_left = send_center - BTN * 0.5 - BTN_GAP - BTN;
    let controls_left = emoji_left - (BTN + BTN_GAP) * ai_switch;
    let text_left = attach_right + ATTACH_TEXT_GAP;
    let text_right = controls_left - 12.0 - FIELD_PAD_X;
    (text_right - text_left).max(80.0)
}

fn ai_switch_progress(ui: &Ui, show_ai: bool, draft: &str, context: &InputContext<'_>) -> f32 {
    let visible = show_ai && draft.trim().is_empty();
    let duration = if ui.ctx().global_style().animation_time <= 0.0 {
        0.0
    } else {
        AI_SWITCH_ANIM_SECS
    };
    ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::unique(("tdeeeg-composer-ai-switch", context.session_key)),
        visible,
        duration,
        crate::ui::components::search_bar::ease_standard,
    )
}

/// 输入框正文的布局器：把草稿格式映射成 TextFormat；光标 / 选区仍由同一份 galley 计算，
/// 所以只是「看起来变了」，编辑行为不受影响。
fn composer_layouter(
    ui: &Ui,
    text: &str,
    formats: &[DraftFormat],
    emoji_spans: &[(usize, usize, i64)],
    wrap_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap_width;
    let color = theme::text_primary();
    let mut bounds = Vec::with_capacity(emoji_spans.len() * 2);
    for &(start, end, id) in emoji_spans {
        if id > 0
            && start < end
            && end <= text.len()
            && text.is_char_boundary(start)
            && text.is_char_boundary(end)
        {
            bounds.push(start);
            bounds.push(end);
        }
    }
    let segments = draft_format::segments(text, formats, &bounds);
    for (start, end, mask) in segments {
        let mut format = egui::TextFormat {
            font_id: field_font(),
            color,
            ..Default::default()
        };
        if mask & FormatKind::Bold.bit() != 0 {
            format.font_id = theme::bold_font(FIELD_FONT);
        }
        if mask & FormatKind::Italic.bit() != 0 {
            format.italics = true;
        }
        if mask & FormatKind::Underline.bit() != 0 {
            format.underline = Stroke::new(1.0, color);
        }
        if mask & FormatKind::Strike.bit() != 0 {
            format.strikethrough = Stroke::new(1.0, color);
        }
        if mask & FormatKind::Code.bit() != 0 {
            format.font_id = theme::mono_font(FIELD_FONT);
            format.background = theme::hover_bg();
        }
        if mask & FormatKind::Quote.bit() != 0 {
            format.background = theme::brand_softer();
        }
        // 剧透的视觉由 canvas 上叠的粒子遮罩负责（见下方的 `paint_editor_spoilers`）；
        // 这里不再铺纯灰底，否则文字会被灰色块压住、和正文的粒子效果不一致。
        // 日期实体在草稿里就显示成链接色：插入后能立刻看出这段是日期而不是普通文字。
        if mask & FormatKind::Date.bit() != 0 {
            format.color = theme::brand();
        }
        // custom emoji 的 fallback 字形只占位；真实贴图在 TextEdit 完成后叠画。
        if emoji_spans
            .iter()
            .any(|&(lo, hi, id)| id > 0 && lo <= start && end <= hi)
        {
            format.color = egui::Color32::TRANSPARENT;
            format.underline = Stroke::NONE;
            format.strikethrough = Stroke::NONE;
        }
        job.append(&text[start..end], 0.0, format);
    }
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

/// 把草稿里 custom emoji 的真实贴图叠在透明 fallback 字形上。
///
/// 输入区的 TextEdit 仍使用 fallback 文本参与光标、选区和 IME 定位；这里只负责视觉替换。
/// 未下载完成时 `paint_custom_emoji_spans` 会画共享骨架并登记下载请求。
fn paint_composer_custom_emojis(
    ui: &mut Ui,
    output: &egui::widgets::text_edit::TextEditOutput,
    draft: &str,
    emoji_spans: &[(usize, usize, i64)],
) {
    let spans: Vec<(usize, usize, i64)> = emoji_spans
        .iter()
        .filter_map(|&(start, end, id)| {
            if id <= 0
                || start >= end
                || end > draft.len()
                || !draft.is_char_boundary(start)
                || !draft.is_char_boundary(end)
            {
                return None;
            }
            Some((
                byte_to_char_index(draft, start),
                byte_to_char_index(draft, end),
                id,
            ))
        })
        .collect();
    if spans.is_empty() {
        return;
    }
    let clip = output.text_clip_rect;
    if clip.width() <= 0.0 || clip.height() <= 0.0 {
        return;
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(clip)
            .layout(egui::Layout::left_to_right(egui::Align::Min)),
    );
    child.set_clip_rect(clip.intersect(ui.clip_rect()));
    emoji::paint_custom_emoji_spans(&child, output.galley_pos, &output.galley, 0, &spans);
    let Some(cursor) = output.cursor_range else {
        return;
    };
    if cursor.is_empty() {
        return;
    }
    let chars = cursor.as_sorted_char_range();
    let selected = chars.start.0..chars.end.0;
    let highlight = egui::Color32::from_rgba_unmultiplied(
        theme::brand().r(),
        theme::brand().g(),
        theme::brand().b(),
        72,
    );
    for (start, end, _) in spans {
        let from = start.max(selected.start);
        let to = end.min(selected.end);
        if from >= to {
            continue;
        }
        let start_pos =
            output.galley.pos_from_cursor(CCursor::new(from)).min + output.galley_pos.to_vec2();
        let end_pos =
            output.galley.pos_from_cursor(CCursor::new(to)).max + output.galley_pos.to_vec2();
        let rect = Rect::from_min_max(start_pos, end_pos).intersect(clip.intersect(ui.clip_rect()));
        if rect.width() > 0.0 && rect.height() > 0.0 {
            child
                .painter()
                .rect_filled(rect, CornerRadius::same(2), highlight);
        }
    }
}

/// 草稿里所有剧透片段的 byte 区间（左闭右开），供编辑器叠粒子遮罩用。
fn spoiler_spans(text: &str, formats: &[DraftFormat]) -> Vec<(usize, usize)> {
    draft_format::segments(text, formats, &[])
        .into_iter()
        .filter(|(start, end, mask)| start < end && mask & FormatKind::Spoiler.bit() != 0)
        .map(|(start, end, _)| (start, end))
        .collect()
}

/// 字符下标 → UTF-8 byte 下标。
fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len())
}

/// 快捷键 → 格式命令（FormattedTextBox 的 Formatting 子菜单）。
fn format_for_key(key: Key, modifiers: Modifiers) -> Option<FormatShortcut> {
    if !modifiers.command || modifiers.alt {
        return None;
    }
    match key {
        Key::B if !modifiers.shift => Some(FormatShortcut::Toggle(FormatKind::Bold)),
        Key::I if !modifiers.shift => Some(FormatShortcut::Toggle(FormatKind::Italic)),
        Key::U if !modifiers.shift => Some(FormatShortcut::Toggle(FormatKind::Underline)),
        Key::X if modifiers.shift => Some(FormatShortcut::Toggle(FormatKind::Strike)),
        Key::P if modifiers.shift => Some(FormatShortcut::Toggle(FormatKind::Spoiler)),
        Key::M if modifiers.shift => Some(FormatShortcut::Toggle(FormatKind::Code)),
        Key::Period if modifiers.shift => Some(FormatShortcut::Toggle(FormatKind::Quote)),
        Key::N if modifiers.shift => Some(FormatShortcut::Clear),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClipboardPasteEffect {
    Text,
    Image,
    Files(Vec<PathBuf>),
    Empty,
}

fn clipboard_paste_id() -> egui::Id {
    egui::Id::unique("tdeeeg-composer-clipboard-paste")
}

/// 把统一剪贴板内容落到主输入框：文本插草稿，位图 / 文件交给 App 追加附件。
pub(crate) fn apply_clipboard_content(
    ctx: &egui::Context,
    field_id: egui::Id,
    draft: &mut String,
    range: Range<usize>,
    content: crate::app_lifecycle::ClipboardContent,
    edits: &mut Vec<DraftEdit>,
) -> ClipboardPasteEffect {
    use crate::app_lifecycle::ClipboardPayload;
    match content.for_composer() {
        ClipboardPayload::Text(text) if !text.is_empty() => {
            edits.push(DraftEdit {
                range: range.clone(),
                replacement: text.clone(),
            });
            let _ = composer_touch::apply_direct_edit(ctx, field_id, draft, range, &text);
            ClipboardPasteEffect::Text
        }
        ClipboardPayload::Image(image) => {
            ctx.input_mut(|input| {
                input
                    .events
                    .push(egui::Event::PasteImage(std::sync::Arc::new(image)));
            });
            ClipboardPasteEffect::Image
        }
        ClipboardPayload::Files(paths) => ClipboardPasteEffect::Files(paths),
        _ => {
            crate::ui::components::toast::info(crate::i18n::tr_owned("own.common.clipboard_empty"));
            ClipboardPasteEffect::Empty
        }
    }
}

pub(crate) fn paste_from_clipboard(
    ctx: &egui::Context,
    field_id: egui::Id,
    draft: &mut String,
    range: Range<usize>,
    edits: &mut Vec<DraftEdit>,
) -> ClipboardPasteEffect {
    match crate::app_lifecycle::read_clipboard_content() {
        Ok(content) => apply_clipboard_content(ctx, field_id, draft, range, content, edits),
        Err(error) => {
            eprintln!("[composer] 读取剪贴板失败：{error}");
            crate::ui::components::toast::error(crate::i18n::tr_owned("own.common.paste_failed"));
            ClipboardPasteEffect::Empty
        }
    }
}

/// 待注入的编辑命令（菜单那一帧写入，下一帧 TextEdit 之前执行）。
fn pending_edit_id() -> egui::Id {
    egui::Id::unique("tdeeeg-composer-pending-edit")
}

/// 把右键菜单的编辑命令翻译成 TextEdit 认得的输入事件。
///
/// 命令在菜单那一帧产生，而菜单点击已经让输入框失焦；这里记成「待注入」，
/// 下一帧在 TextEdit 之前塞进事件队列，由 TextEdit 自己的编辑逻辑执行。
fn inject_edit_command(ui: &mut Ui, command: EditCommand) {
    let key = match command {
        EditCommand::Undo => Key::Z,
        EditCommand::Redo => Key::Y,
        // 其余编辑命令在菜单点击当帧已经由 TextEditState / 草稿精确编辑执行。
        _ => return,
    };
    ui.input_mut(|input| {
        input.events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        });
    });
}

/// 在 TextEdit 之前取走格式快捷键。
fn take_format_shortcut(ui: &mut Ui) -> Option<FormatShortcut> {
    let mut hit = None;
    ui.input_mut(|input| {
        input.events.retain(|event| {
            if hit.is_some() {
                return true;
            }
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                return true;
            };
            match format_for_key(*key, *modifiers) {
                Some(shortcut) => {
                    hit = Some(shortcut);
                    false
                }
                None => true,
            }
        });
    });
    hit
}

fn circle_button(
    ui: &mut Ui,
    rect: Rect,
    id_salt: &str,
    icon: Icon,
    brand: bool,
    enabled: bool,
) -> bool {
    circle_button_with_opacity(ui, rect, id_salt, icon, brand, enabled, 1.0)
}

fn circle_button_with_opacity(
    ui: &mut Ui,
    rect: Rect,
    id_salt: &str,
    icon: Icon,
    brand: bool,
    enabled: bool,
    opacity: f32,
) -> bool {
    let response = ui.interact(rect, ui.scope_id().with(id_salt), Sense::click());
    let hovered = enabled && response.hovered();
    paint_circle_button(ui, rect, icon, brand, enabled, hovered, opacity);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    enabled && response.clicked()
}

fn paint_circle_button(
    ui: &mut Ui,
    rect: Rect,
    icon: Icon,
    brand: bool,
    enabled: bool,
    hovered: bool,
    opacity: f32,
) {
    let opacity = opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return;
    }
    if hovered {
        let fill = if brand {
            theme::brand()
        } else {
            theme::hover_bg()
        };
        ui.painter().circle_filled(
            rect.center(),
            rect.width() * 0.5,
            fill.gamma_multiply(opacity),
        );
    }
    let color = if !enabled {
        theme::text_faint()
    } else if brand && hovered {
        theme::on_brand()
    } else if hovered {
        theme::text_primary()
    } else {
        theme::text_muted()
    };
    icons::paint(
        ui,
        icon,
        rect.shrink(rect.width() * 0.25),
        color.gamma_multiply(opacity),
    );
}

fn pill_fill() -> egui::Color32 {
    // 输入胶囊与页头 / 置顶卡共用近白玻璃面：浅色不再被下方阴影透成灰色。
    theme::message_glass_surface()
}

/// 托盘 UI 状态（选中项 / 描述草稿）在 egui 临时数据里的 key。
fn tray_state_id() -> egui::Id {
    egui::Id::unique("tdeeeg-composer-tray-state")
}

/// 在 TextEdit 之前精确取走快捷键；Shift+Enter 留给 TextEdit 换行。
fn take_shortcut(
    ui: &mut Ui,
    draft_empty: bool,
    can_send: bool,
    mode: ComposerMode,
) -> InputShortcut {
    let mut shortcut = InputShortcut::None;
    ui.input_mut(|input| {
        input.events.retain(|event| {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                if shortcut != InputShortcut::None {
                    return true;
                }
                let classified = shortcut_for(*key, *modifiers, draft_empty, can_send, mode);
                if matches!(
                    classified,
                    InputShortcut::Send | InputShortcut::EditLast | InputShortcut::Cancel
                ) {
                    shortcut = classified;
                    return false;
                }
            }
            true
        });
    });
    shortcut
}
