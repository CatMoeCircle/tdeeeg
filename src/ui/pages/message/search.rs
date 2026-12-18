//! 会话内消息搜索：查询、结果导航、命中区间与高亮。
//!
//! 这里只保存 UI 状态并回报动作；TDLib 请求由 App 执行。结果携带 generation，
//! 迟到的旧响应不会覆盖当前查询。

use std::ops::Range;

use eframe::egui::{self, CornerRadius, FontId, Key, Modifiers, Rect, Sense, Stroke, Ui, Vec2};

use crate::theme;
use crate::ui::components::icons::{self, Icon};

const BAR_H: f32 = 48.0;
const INSET_X: f32 = 12.0;
const CONTROL_SIDE: f32 = 30.0;
const FIELD_H: f32 = 32.0;
const RESULT_H: f32 = 42.0;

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
}

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub message_id: i64,
    pub preview: String,
    /// UTF-8 byte range，可直接切消息文本。
    pub ranges: Vec<Range<usize>>,
}

#[derive(Debug, Clone, Default)]
pub struct SearchUiState {
    pub open: bool,
    pub query: String,
    pub submitted_query: String,
    pub chat_id: Option<i64>,
    pub pending: bool,
    pub generation: u64,
    pub hits: Vec<SearchHit>,
    pub selected: Option<usize>,
    focus_pending: bool,
}

impl SearchUiState {
    pub fn open(&mut self, chat_id: Option<i64>) {
        self.open = true;
        self.chat_id = chat_id;
        self.focus_pending = true;
        self.invalidate_results();
    }

    pub fn close(&mut self) {
        self.open = false;
        self.focus_pending = false;
        self.pending = false;
        self.hits.clear();
        self.selected = None;
    }

    pub fn invalidate_results(&mut self) {
        self.pending = false;
        self.hits.clear();
        self.selected = None;
    }

    pub fn submit(&mut self) -> bool {
        let query = self.query.trim().to_owned();
        if query == self.submitted_query && (query.is_empty() || !self.hits.is_empty()) {
            return false;
        }
        self.submitted_query = query.clone();
        self.pending = !query.is_empty();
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
        results: Vec<(i64, String)>,
    ) -> bool {
        self.accept_results_for_chat(generation, self.chat_id, query, results)
    }

    /// 额外校验会话 id，防止切会话后迟到的结果写入新会话。
    pub fn accept_results_for_chat(
        &mut self,
        generation: u64,
        chat_id: Option<i64>,
        query: &str,
        results: Vec<(i64, String)>,
    ) -> bool {
        if !self.open
            || self.chat_id != chat_id
            || generation != self.generation
            || query != self.submitted_query
        {
            return false;
        }
        self.hits = results
            .into_iter()
            .filter(|(id, _)| *id != 0)
            .map(|(message_id, preview)| SearchHit {
                message_id,
                ranges: match_ranges(&preview, query),
                preview,
            })
            .collect();
        self.pending = false;
        self.selected = if self.hits.is_empty() { None } else { Some(0) };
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
pub fn bar(ui: &mut Ui, state: &mut SearchUiState) -> SearchAction {
    if !state.open {
        return SearchAction::None;
    }
    let full = ui.available_rect_before_wrap();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(full.width().max(1.0), BAR_H), Sense::hover());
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

    let close_rect = control_rect(bar.right() - 6.0);
    let next_rect = control_rect(close_rect.left() - 4.0);
    let prev_rect = control_rect(next_rect.left() - 4.0);
    let field_rect = Rect::from_min_max(
        egui::pos2(bar.left() + 12.0, bar.center().y - FIELD_H * 0.5),
        egui::pos2(prev_rect.left() - 8.0, bar.center().y + FIELD_H * 0.5),
    );
    let field_id = ui.scope_id().with("chat_message_search_field");
    let was_focused = ui.memory(|memory| memory.has_focus(field_id));
    let mut action = SearchAction::None;
    if was_focused {
        if consume_exact(ui, Key::Escape, |m| m.is_none()) {
            state.close();
            return SearchAction::Close;
        }
        let dirty = state.query.trim() != state.submitted_query;
        if dirty && consume_exact(ui, Key::Enter, |m| !m.shift && !m.alt && !m.command) {
            state.submit();
            action = SearchAction::Submit;
        } else if consume_exact(ui, Key::Enter, |m| m.shift && !m.alt && !m.command) {
            state.move_selection(-1);
            action = SearchAction::Previous;
        } else if !dirty && consume_exact(ui, Key::Enter, |m| !m.shift && !m.alt && !m.command) {
            state.move_selection(1);
            action = SearchAction::Next;
        }
    }

    let output = {
        let mut field_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(field_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        egui::TextEdit::singleline(&mut state.query)
            .id(field_id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .hint_text(crate::i18n::tr("AvatarPreviewSearchMessages", "搜索消息"))
            .text_color(theme::text_primary())
            .font(FontId::proportional(14.0))
            .show(&mut field_ui)
    };
    if output.response.changed() {
        state.invalidate_results();
        action = SearchAction::QueryChanged;
    }
    if state.focus_pending {
        ui.memory_mut(|memory| memory.request_focus(field_id));
        state.focus_pending = false;
    }

    if icon_button(ui, prev_rect, Icon::ArrowUp, "chat_search_previous") {
        state.move_selection(-1);
        action = SearchAction::Previous;
    }
    if icon_button(ui, next_rect, Icon::ArrowDown, "chat_search_next") {
        state.move_selection(1);
        action = SearchAction::Next;
    }
    if icon_button(ui, close_rect, Icon::Close, "chat_search_close") {
        state.close();
        action = SearchAction::Close;
    }
    action
}

/// 搜索结果列表；点击结果返回消息 id，由 App 补页并请求跳转。
pub fn results(ui: &mut Ui, state: &SearchUiState, max_height: f32) -> SearchAction {
    if !state.open {
        return SearchAction::None;
    }
    if state.pending && state.hits.is_empty() {
        ui.add_space(8.0);
        ui.vertical_centered(|ui| crate::ui::components::widgets::spinner(ui, 20.0));
        return SearchAction::None;
    }
    if state.hits.is_empty() {
        return SearchAction::None;
    }
    let mut action = SearchAction::None;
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
                    ui.painter().rect_filled(
                        response.rect,
                        CornerRadius::same(8),
                        if selected {
                            theme::selected_bg()
                        } else {
                            theme::hover_bg()
                        },
                    );
                }
                let text_rect = Rect::from_min_max(
                    egui::pos2(response.rect.left() + 12.0, response.rect.top() + 6.0),
                    egui::pos2(response.rect.right() - 12.0, response.rect.bottom() - 6.0),
                );
                paint_highlighted(ui, text_rect, &hit.preview, &hit.ranges);
                if response.clicked() {
                    action = SearchAction::Select(hit.message_id);
                }
            }
        });
    action
}

fn paint_highlighted(ui: &Ui, rect: Rect, text: &str, ranges: &[Range<usize>]) {
    let clean = text.replace(['\n', '\r'], " ");
    let font = FontId::proportional(13.5);
    let painter = ui.painter().with_clip_rect(rect);
    let mut cursor = rect.left();
    let mut covered = 0usize;
    let mut range_index = 0usize;
    while covered < clean.len() && cursor < rect.right() {
        while range_index < ranges.len() && ranges[range_index].end <= covered {
            range_index += 1;
        }
        let highlighted = range_index < ranges.len()
            && ranges[range_index].start <= covered
            && covered < ranges[range_index].end;
        let end = if highlighted {
            ranges[range_index].end.min(clean.len())
        } else if range_index < ranges.len() {
            ranges[range_index].start.min(clean.len())
        } else {
            clean.len()
        };
        if end <= covered {
            break;
        }
        // range 来自原始文本；替换换行后 byte offset 可能失效，安全地退回整段无高亮。
        if !clean.is_char_boundary(covered) || !clean.is_char_boundary(end) {
            painter.text(
                egui::pos2(rect.left(), rect.center().y),
                egui::Align2::LEFT_CENTER,
                &clean,
                font.clone(),
                theme::text_primary(),
            );
            return;
        }
        let segment = &clean[covered..end];
        let galley =
            painter.layout_no_wrap(segment.to_owned(), font.clone(), theme::text_primary());
        let width = galley.size().x;
        if highlighted {
            painter.rect_filled(
                Rect::from_min_size(
                    egui::pos2(cursor, rect.center().y - galley.size().y * 0.5),
                    galley.size(),
                ),
                CornerRadius::same(3),
                theme::brand_soft(),
            );
        }
        painter.galley(
            egui::pos2(cursor, rect.center().y - galley.size().y * 0.5),
            galley,
            theme::text_primary(),
        );
        cursor += width;
        covered = end;
    }
}

fn control_rect(center_x: f32) -> Rect {
    Rect::from_center_size(egui::pos2(center_x, BAR_H * 0.5), Vec2::splat(CONTROL_SIDE))
}

fn icon_button(ui: &mut Ui, rect: Rect, icon: Icon, id: &str) -> bool {
    let response = ui.interact(rect, ui.scope_id().with(id), Sense::click());
    if response.hovered() {
        ui.painter()
            .circle_filled(rect.center(), rect.width() * 0.5, theme::hover_bg());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(17.0)),
        if response.hovered() {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
    );
    response.clicked()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_ranges_are_case_insensitive_utf8_and_merged() {
        assert_eq!(match_ranges("Hello hello", "HELLO"), vec![0..5, 6..11]);
        let text = "你好 ÄBC";
        let ranges = match_ranges(text, "äbc");
        assert_eq!(ranges, vec![7..11]);
        assert!(text.is_char_boundary(ranges[0].start));
        assert!(text.is_char_boundary(ranges[0].end));
        assert!(match_ranges("abc", " ").is_empty());
    }

    #[test]
    fn stale_search_results_are_rejected() {
        let mut state = SearchUiState::default();
        state.open(Some(7));
        state.query = "needle".into();
        state.submit();
        state.set_generation(4);
        assert!(!state.accept_results(3, "needle", vec![(1, "old".into())]));
        assert!(state.accept_results(4, "needle", vec![(1, "a needle".into())]));
        assert_eq!(state.selected_hit().unwrap().message_id, 1);
    }

    #[test]
    fn cross_chat_results_are_rejected_even_with_matching_generation() {
        let mut state = SearchUiState::default();
        state.open(Some(7));
        state.query = "needle".into();
        state.submit();
        state.set_generation(4);
        assert!(!state.accept_results_for_chat(
            4,
            Some(8),
            "needle",
            vec![(1, "wrong chat".into())]
        ));
        assert!(state.hits.is_empty());
    }

    #[test]
    fn selection_wraps_in_both_directions() {
        let mut state = SearchUiState::default();
        state.hits = vec![
            SearchHit {
                message_id: 1,
                preview: "a".into(),
                ranges: vec![],
            },
            SearchHit {
                message_id: 2,
                preview: "b".into(),
                ranges: vec![],
            },
        ];
        state.selected = None;
        assert_eq!(state.move_selection(-1), Some(2));
        assert_eq!(state.move_selection(1), Some(1));
        assert_eq!(state.move_selection(1), Some(2));
    }
}
