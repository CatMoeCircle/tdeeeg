//! 会话内消息搜索：查询、结果导航、命中区间与高亮。
//!
//! 这里只保存 UI 状态并回报动作；TDLib 请求由 App 执行。结果携带 generation，
//! 迟到的旧响应不会覆盖当前查询。

use std::ops::Range;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Key, Layout, Modifiers, Rect, Sense, Stroke, Ui,
    Vec2,
};

use crate::store::models::{AvatarPhoto, MessageSenderId};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::date_picker::{self, DatePickerState};
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self, ModalChoice, ModalSpec};

const BAR_H: f32 = 48.0;
const INSET_X: f32 = 12.0;
const CONTROL_SIDE: f32 = 30.0;
const FIELD_H: f32 = 32.0;
/// 结果行高：两行（发送者 + 日期 / 命中预览）。
const RESULT_H: f32 = 64.0;
/// 结果卡片默认露出的行数：大约五行，再多要在卡片内滚动。
const RESULT_ROWS_VISIBLE: f32 = 5.0;
/// 结果行头像尺寸。
const RESULT_AVATAR: f32 = 32.0;
const MEMBER_ROW_H: f32 = 44.0;
const MEMBER_AVATAR: f32 = 32.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchAction {
    None,
    /// 查询内容变化；接线方读取 query 并做防抖搜索。
    QueryChanged,
    /// 回车提交当前查询。
    Submit,
    Previous,
    Next,
    Close,
    /// 点击结果或按上下键切换后需要跳转的消息 id。
    Select(i64),
    /// 搜索模式或成员筛选变化（进入成员选择 / 选定成员 / 清除筛选）。
    CriteriaChanged,
    /// 请求打开「跳转到日期」选择器。
    JumpToDate,
}

/// 会话内搜索的输入状态：普通文本、挑选成员、按成员筛选后的文本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchMode {
    #[default]
    Text,
    Members,
    TextByMember,
}

/// 成员选择列表里的一行（App 从用户 / 会话缓存投影）。
#[derive(Debug, Clone)]
pub struct SearchMember {
    pub sender: MessageSenderId,
    pub name: String,
    pub username: String,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    pub deleted: bool,
}

/// 搜索条右侧可选的筛选入口。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BarOptions {
    /// 只有群组 / 超级群才允许按成员筛选。
    pub can_filter_member: bool,
    /// 是否在搜索条里提供「跳转到日期」。
    pub can_jump_date: bool,
}

/// 一条搜索结果（App 从 `MessageView` 投影，UI 只负责排版）。
#[derive(Debug, Clone)]
pub struct SearchRow {
    pub message_id: i64,
    /// 预览文本：正文，其次 caption；都没有时是内容类型。
    pub text: String,
    /// 发送者显示名（频道 / 群组身份用会话标题）。
    pub sender: String,
    /// Unix 秒，用于行右侧的日期。
    pub date: i64,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    pub deleted: bool,
}

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub message_id: i64,
    pub preview: String,
    /// UTF-8 byte range，可直接切消息文本。
    pub ranges: Vec<Range<usize>>,
    pub sender: String,
    pub date: i64,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    pub deleted: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SearchUiState {
    pub open: bool,
    pub query: String,
    pub submitted_query: String,
    pub submitted_sender: Option<MessageSenderId>,
    pub chat_id: Option<i64>,
    pub pending: bool,
    pub generation: u64,
    pub hits: Vec<SearchHit>,
    pub selected: Option<usize>,
    pub mode: SearchMode,
    /// 按成员筛选时的发送者（`TextByMember` 状态有效）。
    pub sender: Option<MessageSenderId>,
    /// 已选成员的显示名（搜索框里 `from:` 后面那段）。
    pub sender_name: String,
    /// 成员选择列表（`Members` 状态）。
    pub members: Vec<SearchMember>,
    pub members_pending: bool,
    pub members_selected: Option<usize>,
    /// 「跳转到日期」日历弹窗状态。
    pub jump_date: Option<JumpDateState>,
    /// 搜索条 + 结果卡片在上一帧占的矩形：指针落在里面时消息列表不再吃滚轮 / 拖拽。
    pub overlay_rect: Option<Rect>,
    /// 上一帧结果卡片实际占的矩形：下一帧在最上方补一块点击 / 拖动屏障。
    results_block_rect: Option<Rect>,
    /// 点了消息区空白处后只收起结果卡片，搜索条 / 查询还在；再点搜索或输入框展开。
    pub results_collapsed: bool,
    focus_pending: bool,
}

impl SearchUiState {
    pub fn open(&mut self, chat_id: Option<i64>) {
        self.open = true;
        self.chat_id = chat_id;
        self.focus_pending = true;
        self.mode = SearchMode::Text;
        self.sender = None;
        self.sender_name.clear();
        self.submitted_sender = None;
        self.members.clear();
        self.members_pending = false;
        self.members_selected = None;
        self.jump_date = None;
        self.overlay_rect = None;
        self.results_block_rect = None;
        self.results_collapsed = false;
        self.invalidate_results();
    }

    pub fn close(&mut self) {
        self.open = false;
        self.focus_pending = false;
        self.pending = false;
        self.hits.clear();
        self.selected = None;
        self.mode = SearchMode::Text;
        self.sender = None;
        self.sender_name.clear();
        self.submitted_sender = None;
        self.members.clear();
        self.members_pending = false;
        self.members_selected = None;
        self.jump_date = None;
        self.overlay_rect = None;
        self.results_block_rect = None;
        self.results_collapsed = false;
    }

    /// 收起结果卡片（搜索条与查询保留，下次点搜索 / 点输入框再展开）。
    pub fn collapse_results(&mut self) {
        self.results_collapsed = true;
        self.results_block_rect = None;
    }

    /// 展开结果卡片；焦点仍交给输入框，方便接着改关键词。
    pub fn expand_results(&mut self) {
        self.results_collapsed = false;
        self.results_block_rect = None;
        self.focus_pending = true;
    }

    pub fn invalidate_results(&mut self) {
        self.pending = false;
        self.hits.clear();
        self.selected = None;
    }

    /// 进入成员选择：清空文本框，占位改为「搜索成员」。
    pub fn enter_members(&mut self) {
        self.mode = SearchMode::Members;
        self.sender = None;
        self.sender_name.clear();
        self.query.clear();
        self.members.clear();
        self.members_pending = true;
        self.members_selected = None;
        self.focus_pending = true;
        self.invalidate_results();
    }

    /// 退出成员筛选，回到普通文本搜索。
    pub fn enter_text(&mut self) {
        self.mode = SearchMode::Text;
        self.sender = None;
        self.sender_name.clear();
        self.query.clear();
        self.members.clear();
        self.members_pending = false;
        self.members_selected = None;
        self.focus_pending = true;
        self.invalidate_results();
    }

    /// 选中成员列表里的第 index 个成员：切到 `TextByMember` 并清空待输入文本。
    pub fn select_member(&mut self, index: usize) -> bool {
        let Some(member) = self.members.get(index) else {
            return false;
        };
        self.sender = Some(member.sender);
        self.sender_name = member.name.clone();
        self.mode = SearchMode::TextByMember;
        self.query.clear();
        self.members.clear();
        self.members_pending = false;
        self.members_selected = None;
        self.focus_pending = true;
        self.pending = false;
        self.hits.clear();
        self.selected = None;
        true
    }

    /// 成员候选回包写入列表。
    pub fn set_members(&mut self, members: Vec<SearchMember>) {
        self.members_pending = false;
        self.members_selected = if members.is_empty() { None } else { Some(0) };
        self.members = members;
    }

    pub fn move_member_selection(&mut self, delta: isize) {
        if self.members.is_empty() {
            self.members_selected = None;
            return;
        }
        let len = self.members.len() as isize;
        let next = match self.members_selected {
            Some(index) => index as isize + delta,
            None if delta < 0 => len - 1,
            None => 0,
        }
        .rem_euclid(len) as usize;
        self.members_selected = Some(next);
    }

    pub fn select_selected_member(&mut self) -> bool {
        let index = self.members_selected.unwrap_or(0);
        self.select_member(index)
    }

    /// 退一层：按成员筛选 → 成员选择 → 普通文本。返回 false 表示已在最外层。
    pub fn step_back(&mut self) -> bool {
        match self.mode {
            SearchMode::TextByMember => {
                self.enter_members();
                true
            }
            SearchMode::Members => {
                self.enter_text();
                true
            }
            SearchMode::Text => false,
        }
    }

    /// 输入框右侧清除钮是否显示：有文本，或处在成员选择 / 按成员筛选状态。
    pub fn has_clear_action(&self) -> bool {
        !self.query.is_empty() || self.mode != SearchMode::Text
    }

    /// 清除钮 / 空文本退格：先清文本，再逐层退回，最后才关闭搜索。
    pub fn clear_or_back(&mut self) -> Option<SearchAction> {
        if !self.query.is_empty() {
            self.query.clear();
            self.invalidate_results();
            self.focus_pending = true;
            Some(SearchAction::QueryChanged)
        } else if self.mode == SearchMode::TextByMember {
            self.enter_members();
            Some(SearchAction::CriteriaChanged)
        } else if self.mode == SearchMode::Members {
            self.enter_text();
            Some(SearchAction::CriteriaChanged)
        } else {
            None
        }
    }

    pub fn submit(&mut self) -> bool {
        let query = self.query.trim().to_owned();
        let empty = query.is_empty() && self.sender.is_none();
        if query == self.submitted_query
            && self.sender == self.submitted_sender
            && (empty || !self.hits.is_empty())
        {
            return false;
        }
        self.submitted_query = query.clone();
        self.submitted_sender = self.sender;
        self.pending = !empty;
        self.hits.clear();
        self.selected = None;
        true
    }

    pub fn set_generation(&mut self, generation: u64) {
        self.generation = generation;
    }

    /// 只接受当前会话、当前代数、当前提交查询的结果。
    pub fn accept_results(
        &mut self,
        generation: u64,
        query: &str,
        sender: Option<MessageSenderId>,
        results: Vec<SearchRow>,
    ) -> bool {
        self.accept_results_for_chat(generation, self.chat_id, query, sender, results)
    }

    /// 额外校验会话 id，防止切会话后迟到的结果写入新会话。
    pub fn accept_results_for_chat(
        &mut self,
        generation: u64,
        chat_id: Option<i64>,
        query: &str,
        sender: Option<MessageSenderId>,
        results: Vec<SearchRow>,
    ) -> bool {
        if !self.open
            || self.chat_id != chat_id
            || generation != self.generation
            || query != self.submitted_query
            || sender != self.submitted_sender
            || self.mode == SearchMode::Members
        {
            return false;
        }
        // 结果会在回包落地后每帧重复写入：同一份结果不能让「当前结果」每帧掉回第一条，
        // 否则用户点了第 N 条，下一帧高亮和计数又回到 1。
        let selected_id = self
            .selected
            .and_then(|index| self.hits.get(index))
            .map(|hit| hit.message_id);
        self.hits = results
            .into_iter()
            .filter(|row| row.message_id != 0)
            .map(|row| SearchHit {
                ranges: match_ranges(&row.text, query),
                message_id: row.message_id,
                preview: row.text,
                sender: row.sender,
                date: row.date,
                accent: row.accent,
                photo: row.photo,
                deleted: row.deleted,
            })
            .collect();
        self.pending = false;
        self.selected = selected_id
            .and_then(|id| self.hits.iter().position(|hit| hit.message_id == id))
            .or_else(|| (!self.hits.is_empty()).then_some(0));
        true
    }

    pub fn selected_hit(&self) -> Option<&SearchHit> {
        self.selected.and_then(|index| self.hits.get(index))
    }

    pub fn move_selection(&mut self, delta: isize) -> Option<i64> {
        if self.hits.is_empty() {
            self.selected = None;
            return None;
        }
        let len = self.hits.len() as isize;
        let next = match self.selected {
            Some(index) => index as isize + delta,
            None if delta < 0 => len - 1,
            None => 0,
        }
        .rem_euclid(len) as usize;
        self.selected = Some(next);
        Some(self.hits[next].message_id)
    }

    pub fn select(&mut self, index: usize) -> Option<i64> {
        let id = self.hits.get(index)?.message_id;
        self.selected = Some(index);
        Some(id)
    }
}

fn chat_highlight_id() -> egui::Id {
    egui::Id::unique("chat-search-highlight-query")
}

/// 会话内搜索生效期间，把「命中词」交给消息正文排版：正文里命中的字按同一份
/// 高亮底色标出来，滚到哪都能定位到关键词（结果列表只标了预览行）。
///
/// 走 ctx 临时数据而不是 `MessageViewData` 字段：正文排版在引用块 / 媒体 caption
/// 等多条路径里复用 `text_body`，逐层加参数会把签名传到每个调用点。
pub fn set_chat_highlight(ctx: &egui::Context, query: Option<&str>) {
    let query = query.map(str::trim).filter(|query| !query.is_empty());
    ctx.data_mut(|data| {
        if let Some(query) = query {
            data.insert_temp(chat_highlight_id(), query.to_owned());
        } else {
            data.remove::<String>(chat_highlight_id());
        }
    });
}

/// 正文里要标的高亮区间（byte range，直接切这段正文）。
pub fn chat_highlight_ranges(ctx: &egui::Context, text: &str) -> Vec<Range<usize>> {
    let Some(query) = ctx.data(|data| data.get_temp::<String>(chat_highlight_id())) else {
        return Vec::new();
    };
    match_ranges(text, &query)
}

/// 大小写不敏感字面命中，返回 UTF-8 byte range。相邻/重叠区间会合并。
pub fn match_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    // 小写化可能扩展字符（如 İ），每个折叠字符仍指回原字符的 byte 区间。
    let mut folded: Vec<(char, usize, usize)> = Vec::new();
    for (start, ch) in text.char_indices() {
        let end = start + ch.len_utf8();
        for lower in ch.to_lowercase() {
            folded.push((lower, start, end));
        }
    }
    if folded.len() < needle.len() {
        return Vec::new();
    }
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for start in 0..=folded.len() - needle.len() {
        if !(0..needle.len()).all(|offset| folded[start + offset].0 == needle[offset]) {
            continue;
        }
        let from = folded[start].1;
        let to = folded[start + needle.len() - 1].2;
        if let Some(last) = ranges.last_mut() {
            if from <= last.end {
                last.end = last.end.max(to);
                continue;
            }
        }
        ranges.push(from..to);
    }
    ranges
}

/// 搜索条。打开时由 SearchUiState.open 请求一次焦点。
pub fn bar(ui: &mut Ui, state: &mut SearchUiState, opts: BarOptions) -> SearchAction {
    if !state.open {
        return SearchAction::None;
    }
    let full = ui.available_rect_before_wrap();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(full.width().max(1.0), BAR_H), Sense::hover());
    // 搜索条压在整个消息区上面：整条先挡住下层点击 / 拖动，输入框 / 按钮随后注册在屏障之上。
    let _ = crate::ui::components::touch::block_rect(
        ui,
        rect,
        ui.scope_id().with("chat_search_bar_block"),
    );
    // 指针落在搜索条 / 结果卡片上时消息列表不再接管滚轮与拖拽（见 message_view）。
    // 结果面板没展开（收起态）时只记搜索条这一段。
    state.overlay_rect = Some(rect);
    let bar = Rect::from_min_max(
        egui::pos2(rect.left() + INSET_X, rect.top() + 5.0),
        egui::pos2(rect.right() - INSET_X, rect.bottom() - 5.0),
    );
    ui.painter().rect(
        bar,
        CornerRadius::same(12),
        theme::card_bg(),
        Stroke::new(1.0, theme::divider()),
        egui::StrokeKind::Inside,
    );

    // 控件全部贴着搜索条自身的竖直中线排，不能按整窗坐标算（否则会跑到窗口顶部）。
    let cy = bar.center().y;
    let mut right = bar.right() - 6.0;
    let close_rect = take_control(&mut right, cy);
    let jump_rect = opts.can_jump_date.then(|| take_control(&mut right, cy));
    let filter_rect = (opts.can_filter_member && state.mode == SearchMode::Text)
        .then(|| take_control(&mut right, cy));
    let next_rect = take_control(&mut right, cy);
    let prev_rect = take_control(&mut right, cy);
    // 命中计数「3/12」：贴着字段右侧、在上一 / 下一左边；没有结果时不占位。
    let counter_rect = (!state.hits.is_empty() && state.mode != SearchMode::Members).then(|| {
        let rect =
            Rect::from_center_size(egui::pos2(right - 21.0, cy), Vec2::new(42.0, CONTROL_SIDE));
        right = rect.left() - 4.0;
        rect
    });

    let field_left = bar.left() + 12.0;
    let controls_left = counter_rect.map_or(prev_rect.left(), |rect| rect.left());
    let field_right = (controls_left - 8.0).max(field_left + 24.0);
    let field_rect = Rect::from_min_max(
        egui::pos2(field_left, cy - FIELD_H * 0.5),
        egui::pos2(field_right, cy + FIELD_H * 0.5),
    );
    let clear_rect = state.has_clear_action().then(|| {
        Rect::from_center_size(egui::pos2(field_rect.right() - 12.0, cy), Vec2::splat(24.0))
    });
    let edit_rect = match clear_rect {
        Some(clear) => Rect::from_min_max(
            field_rect.min,
            egui::pos2(clear.left() - 2.0, field_rect.max.y),
        ),
        None => field_rect,
    };

    let field_id = ui.scope_id().with("chat_message_search_field");
    let was_focused = ui.memory(|memory| memory.has_focus(field_id));
    let mut action = SearchAction::None;
    // 日历弹窗开着时 Esc 归弹窗；其它时候搜索条打开就允许 Esc 收起。
    if state.jump_date.is_none() && consume_exact(ui, Key::Escape, |m| m.is_none()) {
        state.close();
        return SearchAction::Close;
    }
    // 结果面板收起后键盘焦点留在输入框上，可以直接继续改词。
    if was_focused {
        if state.mode == SearchMode::Members {
            if consume_exact(ui, Key::ArrowUp, |m| m.is_none()) {
                state.move_member_selection(-1);
            }
            if consume_exact(ui, Key::ArrowDown, |m| m.is_none()) {
                state.move_member_selection(1);
            }
            if consume_exact(ui, Key::Enter, |m| !m.shift && !m.alt && !m.command)
                && state.select_selected_member()
            {
                action = SearchAction::CriteriaChanged;
            }
        } else {
            let dirty = state.query.trim() != state.submitted_query
                || state.sender != state.submitted_sender;
            // 回车只做「提交当前输入」；已提交的查询再按回车不轮切结果（按住回车
            // 更不该一直跳）。切结果只由上一 / 下一按钮、点击结果行和上下方向键完成。
            if dirty && consume_exact(ui, Key::Enter, |m| !m.shift && !m.alt && !m.command) {
                state.submit();
                action = SearchAction::Submit;
            } else if !dirty && consume_exact(ui, Key::Enter, |m| !m.shift && !m.alt && !m.command)
            {
                // 查询已经提交：回车 = 确认当前选中的那一条（重复按仍是同一条，
                // 不往下轮切）。
                if let Some(id) = state.selected_hit().map(|hit| hit.message_id) {
                    action = SearchAction::Select(id);
                }
            }
        }
        if state.query.is_empty()
            && state.mode != SearchMode::Text
            && consume_exact(ui, Key::Backspace, |m| m.is_none())
        {
            if let Some(step) = state.clear_or_back() {
                action = step;
            }
        }
    }
    // 收起状态下只有真的在改词（打字 / 退格）才展开；回车、Tab 之类不弹回列表。
    if state.results_collapsed
        && ui.ctx().input(|input| {
            input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Text(_)
                        | egui::Event::Key {
                            key: Key::Backspace | Key::Delete,
                            pressed: true,
                            ..
                        }
                )
            })
        })
    {
        state.results_collapsed = false;
    }

    // 点 `from:` 前缀 / 成员名也要能聚焦输入框。
    let field_hit = ui.interact(edit_rect, field_id.with("hit"), Sense::click());

    let hint = match state.mode {
        SearchMode::Members => crate::i18n::tr("SearchMembers", "Search members"),
        SearchMode::Text => crate::i18n::tr("AvatarPreviewSearchMessages", "Search messages"),
        SearchMode::TextByMember => crate::i18n::tr("Search", "Search"),
    };
    let output = {
        let mut field_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(edit_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        if state.mode == SearchMode::TextByMember && state.sender.is_some() {
            let prefix = crate::i18n::tr("SearchFrom", "from:");
            let prefix_galley = field_ui.painter().layout_no_wrap(
                prefix,
                FontId::proportional(14.0),
                theme::text_muted(),
            );
            let prefix_w = prefix_galley.size().x + 4.0;
            let (prefix_rect, _) =
                field_ui.allocate_exact_size(Vec2::new(prefix_w, FIELD_H), Sense::hover());
            field_ui.painter().galley(
                egui::pos2(
                    prefix_rect.left(),
                    prefix_rect.center().y - prefix_galley.size().y * 0.5,
                ),
                prefix_galley,
                theme::text_muted(),
            );
            if !state.sender_name.is_empty() {
                let max_w = (field_ui.available_width() - 72.0).max(24.0);
                let name_galley = truncated_galley(
                    &field_ui,
                    &state.sender_name,
                    FontId::proportional(14.0),
                    theme::brand(),
                    max_w,
                );
                let name_w = name_galley.size().x + 6.0;
                let (name_rect, _) =
                    field_ui.allocate_exact_size(Vec2::new(name_w, FIELD_H), Sense::hover());
                field_ui.painter().galley(
                    egui::pos2(
                        name_rect.left(),
                        name_rect.center().y - name_galley.size().y * 0.5,
                    ),
                    name_galley,
                    theme::brand(),
                );
            }
        }
        egui::TextEdit::singleline(&mut state.query)
            .id(field_id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .desired_width(field_ui.available_width().max(1.0))
            .hint_text(hint)
            .text_color(theme::text_primary())
            .font(FontId::proportional(14.0))
            // 回车由上面的搜索逻辑消费（提交查询）；不让 TextEdit 单行默认的
            // 「回车失焦」把焦点交出去，否则提交后焦点没了，再按回车就落到别处。
            .return_key(None)
            .show(&mut field_ui)
    };
    if output.response.changed() {
        // 手动改关键词就是要重新搜：收起状态一律展开。
        state.results_collapsed = false;
        let trimmed = state.query.trim();
        let from_prefix = crate::i18n::tr("SearchFrom", "from:");
        let typed_from = opts.can_filter_member
            && state.mode == SearchMode::Text
            && (trimmed.eq_ignore_ascii_case("from:") || trimmed == from_prefix.trim());
        if typed_from {
            state.enter_members();
            action = SearchAction::CriteriaChanged;
        } else {
            state.invalidate_results();
            action = SearchAction::QueryChanged;
        }
    }
    // 输入框自己会吃掉点击（TextEdit 盖在同一矩形上），所以「点输入框展开」要看
    // TextEdit 的响应：点进来 / 重新拿到焦点都算。
    if field_hit.clicked() || output.response.clicked() || output.response.gained_focus() {
        ui.memory_mut(|memory| memory.request_focus(field_id));
        state.results_collapsed = false;
    }
    if state.focus_pending {
        ui.memory_mut(|memory| memory.request_focus(field_id));
        state.focus_pending = false;
    }

    if let Some(rect) = clear_rect {
        if icon_button(
            ui,
            rect,
            Icon::Close,
            "chat_search_clear",
            13.0,
            &crate::i18n::tr("Clear", "Clear"),
        ) {
            if let Some(next) = state.clear_or_back() {
                action = next;
            }
        }
    }
    if icon_button(
        ui,
        prev_rect,
        Icon::ArrowUp,
        "chat_search_previous",
        17.0,
        &crate::i18n::tr("AccDescrSearchPrev", "Previous search result"),
    ) {
        state.move_selection(-1);
        action = SearchAction::Previous;
    }
    if icon_button(
        ui,
        next_rect,
        Icon::ArrowDown,
        "chat_search_next",
        17.0,
        &crate::i18n::tr("AccDescrSearchNext", "Next search result"),
    ) {
        state.move_selection(1);
        action = SearchAction::Next;
    }
    if let Some(rect) = filter_rect {
        if icon_button(
            ui,
            rect,
            Icon::User,
            "chat_search_filter_member",
            17.0,
            &crate::i18n::tr("AccDescrSearchByUser", "Filter by user"),
        ) {
            state.enter_members();
            action = SearchAction::CriteriaChanged;
        }
    }
    if let Some(rect) = jump_rect {
        if icon_button(
            ui,
            rect,
            Icon::Calendar,
            "chat_search_jump_date",
            17.0,
            &crate::i18n::tr("JumpToDate", "Jump to Date"),
        ) {
            action = SearchAction::JumpToDate;
        }
    }
    if icon_button(
        ui,
        close_rect,
        Icon::Close,
        "chat_search_close",
        17.0,
        &crate::i18n::tr("Close", "Close"),
    ) {
        state.close();
        action = SearchAction::Close;
    }
    if let Some(rect) = counter_rect {
        // 当前命中 / 命中总数：上一 / 下一按钮之外，用户在列表里也能看出进度。
        let index = state.selected.map_or(0, |index| index + 1);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            format!("{index}/{}", state.hits.len()),
            FontId::proportional(12.0),
            theme::text_muted(),
        );
    }
    action
}

/// 结果卡片的高度上限：默认约五行（再多在卡片内滚动）。
pub fn panel_height(pane_height: f32) -> f32 {
    (RESULT_H * RESULT_ROWS_VISIBLE).min((pane_height * 0.6).max(RESULT_H * 2.0))
}

/// 搜索结果列表；点击消息结果返回 id，点击成员候选则切到按成员筛选。
pub fn results(ui: &mut Ui, state: &mut SearchUiState, max_height: f32) -> SearchAction {
    if !state.open {
        return SearchAction::None;
    }
    // 结果卡片有自己的圆角 / 内边距 / 加载态：用上一帧量到的实际卡片矩形整块封口，
    // 注册在卡片内容之前（卡片里的行按钮仍压在它之上）。
    if let Some(rect) = state.results_block_rect.take() {
        let _ = crate::ui::components::touch::block_rect(
            ui,
            rect,
            ui.scope_id().with("chat_search_results_block"),
        );
    }
    if state.mode == SearchMode::Members {
        return member_results(ui, state, max_height);
    }
    if state.pending && state.hits.is_empty() {
        ui.add_space(8.0);
        ui.vertical_centered(|ui| crate::ui::components::widgets::spinner(ui, 20.0));
        return SearchAction::None;
    }
    if state.hits.is_empty() {
        // 同一查询已经提交过、回包也是空的：画一行「无结果」，否则结果区什么都不出现，
        // 用户无法区分「没搜到」和「还没搜」。查询还在改（与已提交的不同）时不画，
        // 免得每敲一个字都闪一下。
        let answered = !state.pending
            && !state.submitted_query.is_empty()
            && state.query.trim() == state.submitted_query;
        if answered {
            let card = results_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                let (rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width().max(1.0), RESULT_H),
                    Sense::hover(),
                );
                ui.painter().text(
                    egui::pos2(rect.left() + 12.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    crate::i18n::tr("NoResult", "No results"),
                    FontId::proportional(13.5),
                    theme::text_muted(),
                );
            });
            state.results_block_rect = Some(card.response.rect);
            extend_overlay(state, card.response.rect);
        }
        return SearchAction::None;
    }
    let mut action = SearchAction::None;
    let mut clicked_hit = None;
    let card = results_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        crate::ui::components::touch_scroll::prepare(ui, "message_search_scroll");
        crate::ui::components::touch_scroll::vertical("message_search_scroll")
            .max_height(max_height.max(RESULT_H))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, hit) in state.hits.iter().enumerate() {
                    let (_, response) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width().max(1.0), RESULT_H),
                        Sense::click(),
                    );
                    let selected = state.selected == Some(index);
                    if selected || response.hovered() {
                        // V6：圆角行的底色必须同圆角且裁在行矩形里。
                        ui.painter().with_clip_rect(response.rect).rect_filled(
                            response.rect.shrink2(Vec2::new(4.0, 2.0)),
                            CornerRadius::same(8),
                            if selected {
                                theme::selected_bg()
                            } else {
                                theme::hover_bg()
                            },
                        );
                    }
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    paint_hit_row(ui, response.rect, hit);
                    if response.clicked() {
                        clicked_hit = Some((index, hit.message_id));
                    }
                }
            });
    });
    state.results_block_rect = Some(card.response.rect);
    extend_overlay(state, card.response.rect);
    // 点中的那一行同时成为「当前结果」：否则上一 / 下一仍从旧位置出发，跳到的消息
    // 与高亮行对不上。
    if let Some((index, message_id)) = clicked_hit {
        state.selected = Some(index);
        action = SearchAction::Select(message_id);
    }
    action
}

fn member_results(ui: &mut Ui, state: &mut SearchUiState, max_height: f32) -> SearchAction {
    if state.members_pending && state.members.is_empty() {
        ui.add_space(8.0);
        ui.vertical_centered(|ui| crate::ui::components::widgets::spinner(ui, 20.0));
        return SearchAction::None;
    }
    if state.members.is_empty() {
        if !state.query.trim().is_empty() {
            ui.add_space(10.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(crate::i18n::tr("NoResult", "No results"))
                        .color(theme::text_muted())
                        .size(13.0),
                );
            });
        }
        return SearchAction::None;
    }
    let mut action = SearchAction::None;
    let mut clicked_member = None;
    let card = results_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        crate::ui::components::touch_scroll::prepare(ui, "message_search_members_scroll");
        crate::ui::components::touch_scroll::vertical("message_search_members_scroll")
            .max_height(max_height.max(MEMBER_ROW_H))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, member) in state.members.iter().enumerate() {
                    let (rect, response) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width().max(1.0), MEMBER_ROW_H),
                        Sense::click(),
                    );
                    let selected = state.members_selected == Some(index);
                    if selected || response.hovered() {
                        ui.painter().with_clip_rect(rect).rect_filled(
                            rect.shrink2(Vec2::new(4.0, 2.0)),
                            CornerRadius::same(8),
                            if selected {
                                theme::selected_bg()
                            } else {
                                theme::hover_bg()
                            },
                        );
                    }
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let avatar = Rect::from_center_size(
                        egui::pos2(rect.left() + 12.0 + MEMBER_AVATAR * 0.5, rect.center().y),
                        Vec2::splat(MEMBER_AVATAR),
                    );
                    avatars::paint_account(
                        ui,
                        avatar,
                        &member.name,
                        member.accent,
                        member.photo.as_ref(),
                        member.deleted,
                        100,
                        false,
                        Priority::Normal,
                    );
                    let text_left = avatar.right() + 10.0;
                    let max_w = (rect.right() - 12.0 - text_left).max(24.0);
                    let username = if member.username.is_empty() {
                        String::new()
                    } else {
                        format!("@{}", member.username)
                    };
                    let user_galley = if username.is_empty() {
                        None
                    } else {
                        Some(ui.painter().layout_no_wrap(
                            format!(" {username}"),
                            FontId::proportional(13.0),
                            theme::text_muted(),
                        ))
                    };
                    let user_w = user_galley
                        .as_ref()
                        .map(|galley| galley.size().x)
                        .unwrap_or(0.0);
                    let name_max = if user_galley.is_some() {
                        (max_w - user_w).max(24.0)
                    } else {
                        max_w
                    };
                    let name_galley = truncated_galley(
                        ui,
                        &member.name,
                        FontId::proportional(14.0),
                        theme::text_primary(),
                        name_max,
                    );
                    let name_w = name_galley.size().x;
                    let clip = Rect::from_min_max(
                        egui::pos2(text_left, rect.top()),
                        egui::pos2(rect.right() - 12.0, rect.bottom()),
                    );
                    let painter = ui.painter().with_clip_rect(clip);
                    painter.galley(
                        egui::pos2(text_left, rect.center().y - name_galley.size().y * 0.5),
                        name_galley,
                        theme::text_primary(),
                    );
                    if let Some(user_galley) = user_galley {
                        if name_w + user_w <= max_w + 1.0 {
                            painter.galley(
                                egui::pos2(
                                    text_left + name_w,
                                    rect.center().y - user_galley.size().y * 0.5,
                                ),
                                user_galley,
                                theme::text_muted(),
                            );
                        }
                    }
                    if response.clicked() {
                        clicked_member = Some(index);
                    }
                }
            });
    });
    state.results_block_rect = Some(card.response.rect);
    extend_overlay(state, card.response.rect);
    if let Some(index) = clicked_member {
        if state.select_member(index) {
            action = SearchAction::CriteriaChanged;
        }
    }
    action
}

/// 把结果 / 成员卡片的矩形并进「浮层矩形」：指针落在里面时消息列表不吃滚轮与拖拽。
fn extend_overlay(state: &mut SearchUiState, rect: Rect) {
    state.overlay_rect = Some(match state.overlay_rect {
        Some(prev) => prev.union(rect),
        None => rect,
    });
}

/// 一条结果行：头像 + 发送者 + 右侧日期 + 命中预览（命中词高亮）。
fn paint_hit_row(ui: &Ui, rect: Rect, hit: &SearchHit) {
    let avatar = Rect::from_min_size(
        egui::pos2(rect.left() + 8.0, rect.center().y - RESULT_AVATAR * 0.5),
        Vec2::splat(RESULT_AVATAR),
    );
    avatars::paint_account(
        ui,
        avatar,
        &hit.sender,
        hit.accent,
        hit.photo.as_ref(),
        hit.deleted,
        100,
        false,
        Priority::Normal,
    );
    let text_left = avatar.right() + 10.0;
    let date_galley = ui.painter().layout_no_wrap(
        crate::data::text::day_label(hit.date),
        FontId::proportional(12.0),
        theme::text_muted(),
    );
    let date_w = date_galley.size().x;
    let name_max = (rect.right() - 8.0 - date_w - 8.0 - text_left).max(24.0);
    let name_galley = truncated_galley(
        ui,
        &hit.sender,
        FontId::proportional(13.5),
        theme::text_primary(),
        name_max,
    );
    let clip = rect.shrink2(Vec2::new(4.0, 2.0));
    let painter = ui.painter().with_clip_rect(clip);
    painter.galley(
        egui::pos2(text_left, rect.top() + 10.0),
        name_galley,
        theme::text_primary(),
    );
    painter.galley(
        egui::pos2(rect.right() - 8.0 - date_w, rect.top() + 11.0),
        date_galley,
        theme::text_muted(),
    );
    let preview_rect = Rect::from_min_max(
        egui::pos2(text_left, rect.top() + 32.0),
        egui::pos2(rect.right() - 8.0, rect.bottom() - 6.0),
    );
    paint_highlighted(ui, preview_rect, &hit.preview, &hit.ranges);
}

fn paint_highlighted(ui: &Ui, rect: Rect, text: &str, ranges: &[Range<usize>]) {
    // 换行各占 1 字节（\n 与 \r 都是），替换成空格后 byte offset 与 ranges 仍然对得上。
    let clean = text.replace(['\n', '\r'], " ");
    let font = FontId::proportional(13.5);
    // 单行排版交给 LayoutJob：命中段用 TextFormat.background 上色，超长由 egui 收
    // 省略号，不会被卡片边缘硬切。
    let mut job = LayoutJob::default();
    job.wrap.max_width = rect.width().max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let mut section = |text: &str, highlighted: bool| {
        job.append(
            text,
            0.0,
            TextFormat {
                font_id: font.clone(),
                color: theme::text_primary(),
                background: if highlighted {
                    theme::brand_soft()
                } else {
                    Color32::TRANSPARENT
                },
                ..Default::default()
            },
        );
    };
    let mut covered = 0usize;
    for range in ranges {
        let start = range.start.min(clean.len());
        let end = range.end.min(clean.len());
        // range 来自原始文本：只有落在字符边界内才按高亮切段，否则整段按普通文本画。
        if start < covered
            || start >= end
            || !clean.is_char_boundary(start)
            || !clean.is_char_boundary(end)
        {
            continue;
        }
        if covered < start {
            section(&clean[covered..start], false);
        }
        section(&clean[start..end], true);
        covered = end;
    }
    if covered < clean.len() {
        section(&clean[covered..], false);
    }
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        egui::pos2(rect.left(), rect.center().y - galley.size().y * 0.5),
        galley,
        theme::text_primary(),
    );
}

/// 从右往左排一个圆形控件：返回它的矩形，并把游标挪到左侧留出 4pt 间距。
fn take_control(cursor_right: &mut f32, center_y: f32) -> Rect {
    let rect = Rect::from_center_size(
        egui::pos2(*cursor_right - CONTROL_SIDE * 0.5, center_y),
        Vec2::splat(CONTROL_SIDE),
    );
    *cursor_right = rect.left() - 4.0;
    rect
}

/// 搜索条下方结果面板：与搜索条同宽的玻璃卡，避免结果行直接压在消息上。
fn results_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::card_bg())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::same(4))
        .outer_margin(egui::Margin {
            left: INSET_X as i8,
            right: INSET_X as i8,
            top: 4,
            bottom: 0,
        })
}

/// 单行截断排版：超出 max_width 用省略号收尾。
fn truncated_galley(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::single_section(
        text.to_owned(),
        TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_width.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    ui.painter().layout_job(job)
}

fn icon_button(
    ui: &mut Ui,
    rect: Rect,
    icon: Icon,
    id: &str,
    icon_size: f32,
    tooltip: &str,
) -> bool {
    let response = ui.interact(rect, ui.scope_id().with(id), Sense::click());
    if response.hovered() {
        ui.painter()
            .circle_filled(rect.center(), rect.width() * 0.5, theme::hover_bg());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clone().on_hover_text(tooltip.to_owned());
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(icon_size)),
        if response.hovered() {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
    );
    response.clicked()
}

/// 「跳转到日期」弹窗状态：记住发起搜索的会话，避免切会话后误跳。
#[derive(Debug, Clone)]
pub struct JumpDateState {
    pub chat_id: i64,
    pub picker: DatePickerState,
}

impl JumpDateState {
    pub fn new(chat_id: i64, now: i64) -> Self {
        let mut picker = DatePickerState::from_timestamp(now);
        picker.hour = 0;
        picker.minute = 0;
        Self { chat_id, picker }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JumpDateAction {
    None,
    /// 选中了某一天（unix 为该日本地 00:00）。
    Picked {
        chat_id: i64,
        unix_time: i64,
    },
    Cancelled,
}

/// 日历弹窗：内容复用通用日期选择器（只选日期，不显示时间行）。
pub fn date_dialog(ctx: &egui::Context, state: &mut JumpDateState) -> JumpDateAction {
    let mut result = JumpDateAction::None;
    let cell = std::cell::RefCell::new(std::mem::replace(
        &mut state.picker,
        DatePickerState::from_timestamp(0),
    ));
    let title = crate::i18n::tr("JumpToDate", "Jump to Date");
    let spec = ModalSpec::new("chat_search_jump_date", &title, 304.0)
        .content_pad(12.0)
        .dividers(false);
    let outcome = settings_kit::modal_dialog_spec(
        ctx,
        spec,
        |ui: &mut Ui| {
            let mut picker = cell.borrow_mut();
            date_picker::show_with_time(ui, &mut picker, false);
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            if settings_kit::button(ui, &crate::i18n::tr("OK", "OK"), true) {
                let unix_time = cell.borrow().to_timestamp();
                if let Some(unix_time) = unix_time {
                    result = JumpDateAction::Picked {
                        chat_id: state.chat_id,
                        unix_time,
                    };
                    return ModalChoice::Primary;
                }
            }
            ModalChoice::None
        }),
    );
    state.picker = cell.into_inner();
    if outcome.closed && result == JumpDateAction::None {
        result = JumpDateAction::Cancelled;
    }
    result
}

/// 与 TextEdit 的修饰键匹配不同，这里精确消费单次按键，避免 Shift+Enter 被普通 Enter 抢走。
fn consume_exact(ui: &mut Ui, key: Key, predicate: impl FnOnce(Modifiers) -> bool) -> bool {
    let mut consumed = false;
    let mut predicate = Some(predicate);
    ui.input_mut(|input| {
        input.events.retain(|event| {
            if let egui::Event::Key {
                key: event_key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                if *event_key == key && predicate.is_some() {
                    let Some(predicate) = predicate.take() else {
                        return true;
                    };
                    let matches = predicate(*modifiers);
                    if matches {
                        consumed = true;
                        return false;
                    }
                }
            }
            true
        });
    });
    consumed
}
