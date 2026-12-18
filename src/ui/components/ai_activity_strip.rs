//! AI 活动条。
//!
//! 贴着聊天输入框顶部冒出来的小卡：比输入框窄（左右各留 8pt）、上圆角 16、下边不圆不画线，
//! 与输入框连成一体。**只渲染 props、不读 App / Settings**：entries / approval / busy 由调用方喂，
//! 交互结果通过 [AiStripAction] 回传（审核、复制、展开切换）。
//!
//! 固定形态：
//! - 折叠：永远只有一行（头行）—— 头像 + 最新一条内容 + 右侧展开按钮；
//! - 跑这一轮时头行整行让给 ThoughtLine（呼吸 + 实时计时）；
//! - 跑完之后「已思考 X」下放到头行下面一行并常驻；
//! - 展开：下方是完整输出 / 工具调用链，最高 240pt 内滚、贴底跟随最新一条；
//! - 待审核：卡片最下方再多一行（琥珀底），在滚动区外面，长上下文也一直看得见；
//! - 工具调用：跑着时逐条实时显示；结束后若 collapse_tool_calls，相邻调用收成一行
//!   「N 次工具调用 · 工具名…」，点开再逐条展开。
//!
//! 颜色只走 theme，图标用 crate::ui::components::icons 的 Lucide（Brain / Wrench 不在枚举里，
//! 用 Sparkles 的近似：thinking 用 Bot、tool 用 Settings；上下箭头用旋转的 ChevronDown）。

use std::collections::HashSet;

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontFamily, FontId, Layout, Margin, Pos2, Rect, Response,
    Sense, Stroke, Ui, UiBuilder, Vec2,
};

use crate::theme;
use crate::ui::components::ai_markdown;
use crate::ui::components::ai_thought_line::ThoughtLineState;
use crate::ui::components::icons::{self, Icon};

// ── 尺寸（Tailwind 换算：px ≈ pt）────────────────────────────
const CARD_INSET: f32 = 8.0;
const CARD_RADIUS: u8 = 16;
const HEADER_H: f32 = 36.0;
const AVATAR: f32 = 20.0;
const HEADER_ICON: f32 = 12.0;
const EXPAND_BTN: f32 = 28.0;
const LIST_MAX_H: f32 = 240.0;
const APPROVAL_H: f32 = 36.0;
const THOUGHT_DONE_H: f32 = 22.0;
const PAD_X: f32 = 12.0;
const ROW_ICON: f32 = 14.0;
const INDENT: f32 = 12.0;
const NESTED_INDENT: f32 = 24.0;
const DETAIL_INDENT: f32 = 34.0;
const DETAIL_NESTED_INDENT: f32 = 46.0;
const COPY_BTN: f32 = 20.0;
const PRE_MAX_H: f32 = 96.0;
const BODY_SIZE: f32 = 13.0;
const META_SIZE: f32 = 11.0;

// ── 数据 ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiEntryKind {
    User,
    Thinking,
    Output,
    Tool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiEntryStatus {
    Running,
    Ok,
    Error,
}

impl Default for AiEntryStatus {
    fn default() -> Self {
        Self::Ok
    }
}

/// 活动条的一条（AiActivityEntry 一一对应）。
#[derive(Debug, Clone)]
pub struct AiActivityEntry {
    pub id: String,
    pub kind: AiEntryKind,
    /// 折叠行文字；tool = 工具名
    pub text: String,
    /// tool 的完整入参（JSON 字符串，展开看）
    pub input: Option<String>,
    /// tool 的结果
    pub output: Option<String>,
    pub status: AiEntryStatus,
    /// thinking 耗时（毫秒）
    pub thought_ms: Option<u64>,
}

impl AiActivityEntry {
    pub fn new(id: impl Into<String>, kind: AiEntryKind, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind,
            text: text.into(),
            input: None,
            output: None,
            status: AiEntryStatus::Ok,
            thought_ms: None,
        }
    }

    /// 这条能不能展开：思考恒可；工具要有入参或结果。
    pub fn can_open(&self) -> bool {
        match self.kind {
            AiEntryKind::Thinking => true,
            AiEntryKind::Tool => self.input.is_some() || self.output.is_some(),
            _ => false,
        }
    }
}

/// 待确认的工具调用（ApprovalRequest 的摘要）。
#[derive(Debug, Clone)]
pub struct AiApprovalLine {
    pub title: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiStripAction {
    Approve,
    Reject,
    Copy(String),
    ToggleExpanded,
}

/// 每帧喂给活动条的只读数据。
pub struct AiStripData<'a> {
    pub entries: &'a [AiActivityEntry],
    pub approval: Option<&'a AiApprovalLine>,
    pub busy: bool,
    pub collapse_tool_calls: bool,
}

/// 活动条自己的界面状态（展开、逐条展开、工具组展开 + 思考行状态机）。
#[derive(Debug, Default)]
pub struct AiStripState {
    pub expanded: bool,
    pub open_ids: HashSet<String>,
    pub open_groups: HashSet<String>,
    thought: ThoughtLineState,
    was_busy: bool,
    show_thought_done: bool,
    needs_repaint: bool,
}

impl AiStripState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 本帧之后还需要继续重画吗（跑着 / 结算动画中）。
    pub fn wants_repaint(&self) -> bool {
        self.needs_repaint
    }

    fn sync_busy(&mut self, data: &AiStripData<'_>, now: f64) {
        if data.busy != self.was_busy {
            self.thought.set_working(data.busy, now);
            if !data.busy {
                self.show_thought_done = self.thought.elapsed(now) > 0.0;
                // 结束后收起工具详情（本轮的工具条目详情不再展开）
                let tools: Vec<String> = data
                    .entries
                    .iter()
                    .filter(|entry| entry.kind == AiEntryKind::Tool)
                    .map(|entry| entry.id.clone())
                    .collect();
                for id in tools {
                    self.open_ids.remove(&id);
                }
            }
            self.open_groups.clear();
            self.was_busy = data.busy;
        }
        if data.entries.is_empty() {
            self.show_thought_done = false;
        }
        self.needs_repaint = data.busy || self.thought.animating(now);
    }

    /// 渲染整条活动条，返回本帧要交给业务层的动作。
    pub fn show(&mut self, ui: &mut Ui, data: &AiStripData<'_>, now: f64) -> Vec<AiStripAction> {
        let mut actions: Vec<AiStripAction> = Vec::new();
        self.sync_busy(data, now);

        let width = (ui.available_width() - CARD_INSET * 2.0).max(1.0);
        let stroke = Stroke::new(1.0, theme::divider());

        // 垂直布局 + 外边距：横向布局在展开态会把 Frame 高度当成单行，导致列表被裁掉。
        let card = egui::Frame::new()
            .fill(card_fill())
            .corner_radius(CornerRadius {
                nw: CARD_RADIUS,
                ne: CARD_RADIUS,
                sw: 0,
                se: 0,
            })
            .inner_margin(Margin::ZERO)
            .outer_margin(Margin {
                left: CARD_INSET as i8,
                right: CARD_INSET as i8,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                self.header(ui, data, now, width, &mut actions);
                self.thought_done_row(ui, data, now, width);
                if self.expanded {
                    self.list(ui, data, width, &mut actions);
                }
                if let Some(approval) = data.approval {
                    self.approval_row(ui, approval, width, &mut actions);
                }
            });
        let card_rect = card.response.rect;

        // 顶边 + 左右边框；底边不画（与输入框连成一体）
        ui.painter()
            .line_segment([card_rect.left_top(), card_rect.right_top()], stroke);
        ui.painter()
            .line_segment([card_rect.left_top(), card_rect.left_bottom()], stroke);
        ui.painter()
            .line_segment([card_rect.right_top(), card_rect.right_bottom()], stroke);

        actions
    }
}

fn card_fill() -> Color32 {
    // color-mix(app-bg-container 70%, transparent) 叠在聊天区上 → 用 card 向窗口底拉 30%
    theme::blend(theme::card_bg(), theme::window_bg(), 0.30)
}

fn header_icon(kind: AiEntryKind) -> (Icon, bool) {
    match kind {
        AiEntryKind::Output => (Icon::Sparkles, true),
        AiEntryKind::User => (Icon::User, false),
        AiEntryKind::Thinking => (Icon::Bot, false),
        AiEntryKind::Tool => (Icon::Settings, false),
    }
}

impl AiStripState {
    fn header(
        &mut self,
        ui: &mut Ui,
        data: &AiStripData<'_>,
        now: f64,
        width: f32,
        actions: &mut Vec<AiStripAction>,
    ) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, HEADER_H), Sense::hover());

        // 跑这一轮：头行整行让给「正在思考」（右侧展开按钮照旧在）
        if data.busy {
            let inner = Rect::from_min_max(
                Pos2::new(rect.left() + PAD_X, rect.top()),
                Pos2::new(rect.right() - PAD_X - EXPAND_BTN - 4.0, rect.bottom()),
            );
            let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
            let thought = &mut self.thought;
            child.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let _ = thought.show(ui, now, "正在思考…", "已思考");
            });
            self.expand_button(ui, rect, actions);
            return;
        }

        let latest = data.entries.last();
        let (icon, brand) = latest
            .map(|entry| header_icon(entry.kind))
            .unwrap_or((Icon::Sparkles, false));
        let center = Pos2::new(rect.left() + PAD_X + AVATAR * 0.5, rect.center().y);
        ui.painter().circle_filled(
            center,
            AVATAR * 0.5,
            if brand {
                theme::brand()
            } else {
                theme::hover_bg()
            },
        );
        icons::paint(
            ui,
            icon,
            Rect::from_center_size(center, Vec2::splat(HEADER_ICON)),
            if brand {
                theme::on_brand()
            } else {
                theme::text_muted()
            },
        );

        let expand_rect = Rect::from_min_size(
            Pos2::new(
                rect.right() - PAD_X - EXPAND_BTN,
                rect.center().y - EXPAND_BTN * 0.5,
            ),
            Vec2::splat(EXPAND_BTN),
        );
        let text_rect = Rect::from_min_max(
            Pos2::new(center.x + AVATAR * 0.5 + 8.0, rect.top()),
            Pos2::new(expand_rect.left() - 4.0, rect.bottom()),
        );
        let (text, color) = match latest {
            None => (crate::i18n::tr_own("暂无 AI 活动"), theme::text_muted()),
            Some(entry) => {
                let text = if entry.kind == AiEntryKind::Output {
                    ai_markdown::plain_preview(&entry.text)
                } else {
                    entry.text.clone()
                };
                let color = if entry.status == AiEntryStatus::Error {
                    theme::error()
                } else {
                    theme::text_primary()
                };
                (text, color)
            }
        };
        paint_single_line(ui, text_rect, &text, BODY_SIZE, color);

        let _ = expand_rect;
        self.expand_button(ui, rect, actions);
    }

    /// 右侧展开按钮（28x28）：展开 → 向下箭头，折叠 → 向上箭头（旋转 180 的 ChevronDown）。
    fn expand_button(&mut self, ui: &mut Ui, rect: Rect, actions: &mut Vec<AiStripAction>) {
        let expand_rect = Rect::from_min_size(
            Pos2::new(
                rect.right() - PAD_X - EXPAND_BTN,
                rect.center().y - EXPAND_BTN * 0.5,
            ),
            Vec2::splat(EXPAND_BTN),
        );
        let id = ui.scope_id().with("ai_strip_expand");
        if icon_button(ui, expand_rect, id).clicked() {
            self.expanded = !self.expanded;
            actions.push(AiStripAction::ToggleExpanded);
        }
        let chevron = expand_rect.shrink(7.0);
        if self.expanded {
            icons::paint(ui, Icon::ChevronDown, chevron, theme::text_faint());
        } else {
            icons::paint_rotated(
                ui,
                Icon::ChevronDown,
                chevron,
                theme::text_faint(),
                std::f32::consts::PI,
            );
        }
    }

    /// 跑完之后「已思考 X」下放成一行（常驻，直到 entries 被清空）。
    fn thought_done_row(&mut self, ui: &mut Ui, data: &AiStripData<'_>, now: f64, width: f32) {
        if data.busy || !self.show_thought_done {
            return;
        }
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, THOUGHT_DONE_H), Sense::hover());
        let inner = Rect::from_min_max(
            Pos2::new(rect.left() + PAD_X, rect.top()),
            Pos2::new(rect.right() - PAD_X, rect.bottom()),
        );
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
        let thought = &mut self.thought;
        child.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let _ = thought.show(ui, now, "正在思考…", "已思考");
        });
    }

    fn list(
        &mut self,
        ui: &mut Ui,
        data: &AiStripData<'_>,
        width: f32,
        actions: &mut Vec<AiStripAction>,
    ) {
        // 滚动区顶部的分隔线
        let top = ui.cursor().min;
        ui.painter().line_segment(
            [top, Pos2::new(top.x + width, top.y)],
            Stroke::new(1.0, theme::divider()),
        );

        let rows = build_rows(data.entries, data.collapse_tool_calls, data.busy);
        let scroll_salt = ui.scope_id().with("ai_strip_list");
        crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
        let scroll = crate::ui::components::touch_scroll::vertical(scroll_salt)
            .max_height(LIST_MAX_H)
            .auto_shrink([false, true])
            .stick_to_bottom(true);
        scroll.show(ui, |ui| {
            ui.set_width(width);
            ui.add_space(4.0);
            for row in &rows {
                match row {
                    StripRow::Group { key, items } => {
                        if self.group_header(ui, key, items, width) {
                            toggle_in(&mut self.open_groups, key);
                        }
                        if self.open_groups.contains(key) {
                            for (index, entry) in items {
                                self.entry_row(
                                    ui,
                                    *entry,
                                    *index,
                                    true,
                                    width,
                                    data.entries,
                                    actions,
                                );
                            }
                        }
                    }
                    StripRow::Entry {
                        entry,
                        index,
                        nested,
                    } => {
                        self.entry_row(ui, *entry, *index, *nested, width, data.entries, actions);
                    }
                }
            }
            ui.add_space(4.0);
        });
    }

    fn group_header(
        &mut self,
        ui: &mut Ui,
        key: &str,
        items: &[(usize, &AiActivityEntry)],
        width: f32,
    ) -> bool {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
        let hovered = rect.contains(
            ui.input(|input| input.pointer.hover_pos())
                .unwrap_or(Pos2::ZERO),
        );
        if hovered {
            ui.painter()
                .rect_filled(rect, CornerRadius::ZERO, theme::hover_bg());
        }
        let open = self.open_groups.contains(key);

        icons::paint(
            ui,
            Icon::Settings,
            Rect::from_min_size(
                Pos2::new(rect.left() + PAD_X, rect.center().y - ROW_ICON * 0.5),
                Vec2::splat(ROW_ICON),
            ),
            theme::text_muted(),
        );

        let mut names: Vec<&str> = Vec::new();
        for (_, entry) in items {
            let name = entry.text.trim();
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
        let names = names.get(..3).unwrap_or(&names).join(" · ");
        let failures = items
            .iter()
            .filter(|(_, entry)| entry.status == AiEntryStatus::Error)
            .count();
        let text_left = rect.left() + PAD_X + ROW_ICON + 8.0;
        let text_right = rect.right() - PAD_X - ROW_ICON;
        let title =
            crate::i18n::tr_text("{} 次工具调用").replacen("{}", &items.len().to_string(), 1);
        let title_w = measure_width(ui, &title, BODY_SIZE);
        paint_single_line(
            ui,
            Rect::from_min_max(
                Pos2::new(text_left, rect.top()),
                Pos2::new(text_left + title_w + 4.0, rect.bottom()),
            ),
            &title,
            BODY_SIZE,
            theme::text_muted(),
        );
        let names_left = text_left + title_w + 10.0;
        if names_left < text_right {
            paint_single_line(
                ui,
                Rect::from_min_max(
                    Pos2::new(names_left, rect.top()),
                    Pos2::new(text_right, rect.bottom()),
                ),
                &names,
                META_SIZE,
                theme::text_faint(),
            );
        }
        if failures > 0 {
            let fail = crate::i18n::tr_text("{} 次失败").replacen("{}", &failures.to_string(), 1);
            paint_single_line(
                ui,
                Rect::from_min_max(
                    Pos2::new(text_right - 60.0, rect.top()),
                    Pos2::new(text_right, rect.bottom()),
                ),
                &fail,
                META_SIZE,
                theme::error(),
            );
        }
        let chevron = Rect::from_min_size(
            Pos2::new(
                rect.right() - PAD_X - ROW_ICON,
                rect.center().y - ROW_ICON * 0.5,
            ),
            Vec2::splat(ROW_ICON),
        );
        if open {
            icons::paint(ui, Icon::ChevronDown, chevron, theme::text_faint());
        } else {
            icons::paint_rotated(
                ui,
                Icon::ChevronDown,
                chevron,
                theme::text_faint(),
                std::f32::consts::PI,
            );
        }
        ui.interact(rect, ui.scope_id().with(("ai_group", key)), Sense::click())
            .clicked()
    }

    fn entry_row(
        &mut self,
        ui: &mut Ui,
        entry: &AiActivityEntry,
        index: usize,
        nested: bool,
        width: f32,
        entries: &[AiActivityEntry],
        actions: &mut Vec<AiStripAction>,
    ) {
        let indent = if nested { NESTED_INDENT } else { INDENT };
        let icon_col = if entry.kind == AiEntryKind::Thinking || entry.kind == AiEntryKind::Tool {
            ROW_ICON + 8.0
        } else {
            0.0
        };
        let copy_col = if entry.kind == AiEntryKind::Output {
            COPY_BTN + 4.0
        } else {
            0.0
        };
        let content_left = PAD_X + indent + icon_col;
        let content_right = (width - PAD_X - copy_col).max(content_left + 1.0);
        let content_w = (content_right - content_left).max(1.0);

        // 高度：用户气泡 / 单行 / 换行正文 / markdown
        let (height, bubble) = match entry.kind {
            AiEntryKind::User => {
                let wrap = (content_w * 0.85 - 20.0).max(40.0);
                let size = measure_size(ui, &entry.text, BODY_SIZE, wrap);
                (size.y + 12.0, Some((size.x + 20.0, size.y + 12.0)))
            }
            AiEntryKind::Thinking | AiEntryKind::Tool => (BODY_SIZE * 1.5, None),
            AiEntryKind::Output => {
                if entry.status == AiEntryStatus::Running {
                    let size = measure_size(ui, &entry.text, BODY_SIZE, content_w);
                    (size.y, None)
                } else {
                    let blocks = ai_markdown::parse(&entry.text);
                    let h = ai_markdown::measure_width(ui, &blocks, BODY_SIZE, content_w);
                    (h.max(BODY_SIZE * 1.5), None)
                }
            }
        };

        let (pad_top, pad_bottom) = row_padding(entry.kind, index, entries);
        let row_h = pad_top + height + pad_bottom;
        let (row_rect, row_resp) = ui.allocate_exact_size(Vec2::new(width, row_h), Sense::click());
        let origin = Pos2::new(row_rect.left(), row_rect.top() + pad_top);
        let content_rect = Rect::from_min_size(
            Pos2::new(content_left, origin.y),
            Vec2::new(content_w, height),
        );

        match entry.kind {
            AiEntryKind::User => {
                // 靠右的气泡（brand 14% 底，右下角小圆）
                let (bubble_w, bubble_h) = bubble.unwrap_or((content_w, height));
                let bubble_rect = Rect::from_min_size(
                    Pos2::new(content_right - bubble_w, origin.y),
                    Vec2::new(bubble_w, bubble_h),
                );
                let fill = theme::blend(theme::window_bg(), theme::brand(), 0.14);
                ui.painter().rect_filled(
                    bubble_rect,
                    CornerRadius {
                        nw: 16,
                        ne: 16,
                        sw: 6,
                        se: 16,
                    },
                    fill,
                );
                let job = wrapped_job(
                    &entry.text,
                    BODY_SIZE,
                    theme::text_primary(),
                    (bubble_w - 20.0).max(1.0),
                );
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(
                    bubble_rect.min + Vec2::new(10.0, 6.0),
                    galley,
                    theme::text_primary(),
                );
            }
            AiEntryKind::Thinking | AiEntryKind::Tool => {
                if entry.kind == AiEntryKind::Thinking {
                    icons::paint(
                        ui,
                        Icon::Bot,
                        Rect::from_min_size(
                            Pos2::new(content_left - icon_col - ROW_ICON * 0.0, origin.y + 3.0),
                            Vec2::splat(ROW_ICON),
                        ),
                        theme::text_muted(),
                    );
                } else {
                    icons::paint(
                        ui,
                        Icon::Settings,
                        Rect::from_min_size(
                            Pos2::new(content_left - icon_col, origin.y + 3.0),
                            Vec2::splat(ROW_ICON),
                        ),
                        theme::text_muted(),
                    );
                }
                let color = if entry.status == AiEntryStatus::Error {
                    theme::error()
                } else {
                    theme::text_muted()
                };
                paint_single_line(ui, content_rect, &entry.text, BODY_SIZE, color);
                // 思考耗时：跑完常驻
                if entry.kind == AiEntryKind::Thinking {
                    if let Some(ms) = entry.thought_ms {
                        let label = format!(
                            "{} {}",
                            crate::i18n::tr_own("已思考"),
                            crate::ui::components::ai_thought_line::format_elapsed(
                                ms as f64 / 1000.0
                            )
                        );
                        paint_single_line(
                            ui,
                            Rect::from_min_max(
                                Pos2::new(content_rect.right() - 92.0, origin.y),
                                Pos2::new(content_rect.right(), origin.y + height),
                            ),
                            &label,
                            META_SIZE,
                            theme::text_faint(),
                        );
                    }
                }
                if entry.status == AiEntryStatus::Running {
                    paint_single_line(
                        ui,
                        Rect::from_min_max(
                            Pos2::new(content_rect.right() - 10.0, origin.y),
                            Pos2::new(content_rect.right(), origin.y + height),
                        ),
                        "…",
                        META_SIZE,
                        theme::text_faint(),
                    );
                }
            }
            AiEntryKind::Output => {
                if entry.status == AiEntryStatus::Running {
                    let color = theme::text_primary();
                    let job = wrapped_job(&entry.text, BODY_SIZE, color, content_w);
                    let galley = ui.painter().layout_job(job);
                    ui.painter().galley(content_rect.min, galley, color);
                } else {
                    let mut child = ui.new_child(UiBuilder::new().max_rect(content_rect));
                    let blocks = ai_markdown::parse(&entry.text);
                    ai_markdown::paint(&mut child, &blocks, BODY_SIZE);
                }
                // 复制按钮（hover 才明显）
                let copy_rect = Rect::from_min_size(
                    Pos2::new(row_rect.right() - PAD_X - COPY_BTN, origin.y),
                    Vec2::splat(COPY_BTN),
                );
                if icon_button(ui, copy_rect, ui.scope_id().with(("ai_copy", &entry.id))).clicked()
                {
                    actions.push(AiStripAction::Copy(entry.text.clone()));
                }
                // 只有鼠标在这一行上才把复制按钮点亮（group-hover 才显现）
                let copy_alpha = if row_resp.hovered() { 1.0 } else { 0.30 };
                icons::paint(
                    ui,
                    Icon::Copy,
                    copy_rect.shrink(4.0),
                    with_alpha(theme::text_faint(), copy_alpha),
                );
            }
        }

        // 思考 / 工具：点整行展开详情
        if entry.can_open() {
            let row_resp = row_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            if row_resp.clicked() {
                let id = entry.id.clone();
                toggle_in(&mut self.open_ids, &id);
            }
            if self.open_ids.contains(&entry.id) {
                self.detail_block(ui, entry, nested, width);
            }
        }
    }

    /// 条目详情：思考=完整内容；工具=入参 + 结果。
    fn detail_block(&mut self, ui: &mut Ui, entry: &AiActivityEntry, nested: bool, width: f32) {
        let indent = if nested {
            DETAIL_NESTED_INDENT
        } else {
            DETAIL_INDENT
        };
        let left = PAD_X + indent;
        let content_w = (width - left - PAD_X).max(1.0);
        match entry.kind {
            AiEntryKind::Thinking => {
                let size = measure_size(ui, &entry.text, BODY_SIZE - 1.0, content_w - 10.0);
                let h = size.y + 8.0;
                let (rect, _) = ui.allocate_exact_size(Vec2::new(width, h), Sense::hover());
                let bar = Rect::from_min_size(
                    Pos2::new(rect.left() + left, rect.top() + 4.0),
                    Vec2::new(2.0, h - 8.0),
                );
                ui.painter()
                    .rect_filled(bar, CornerRadius::same(1), theme::divider());
                let job = wrapped_job(
                    &entry.text,
                    BODY_SIZE - 1.0,
                    theme::text_muted(),
                    content_w - 10.0,
                );
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(
                    Pos2::new(rect.left() + left + 8.0, rect.top() + 4.0),
                    galley,
                    theme::text_muted(),
                );
            }
            AiEntryKind::Tool => {
                let mut used = 0.0f32;
                used += pre_block_height(ui, entry.input.as_deref(), content_w);
                used += pre_block_height(ui, entry.output.as_deref(), content_w);
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(width, used + 4.0), Sense::hover());
                let mut y = rect.top() + 2.0;
                y = paint_pre_block(
                    ui,
                    left,
                    y,
                    content_w,
                    crate::i18n::tr_own("输入"),
                    entry.input.as_deref(),
                );
                let _ = paint_pre_block(
                    ui,
                    left,
                    y,
                    content_w,
                    crate::i18n::tr_own("输出"),
                    entry.output.as_deref(),
                );
            }
            _ => {}
        }
    }

    fn approval_row(
        &mut self,
        ui: &mut Ui,
        approval: &AiApprovalLine,
        width: f32,
        actions: &mut Vec<AiStripAction>,
    ) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, APPROVAL_H), Sense::hover());
        let bg = theme::blend(theme::card_bg(), theme::warning(), 0.14);
        ui.painter().rect_filled(rect, CornerRadius::ZERO, bg);
        let line = theme::blend(theme::warning(), theme::card_bg(), 0.35);
        ui.painter()
            .line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0, line));

        let label = crate::i18n::tr_own("确认");
        let label_w = measure_width(ui, &label, BODY_SIZE) + 4.0;
        paint_single_line(
            ui,
            Rect::from_min_max(
                Pos2::new(rect.left() + PAD_X, rect.top()),
                Pos2::new(rect.left() + PAD_X + label_w, rect.bottom()),
            ),
            &label,
            BODY_SIZE,
            theme::warning(),
        );

        // 右侧：允许（宽 48）+ 拒绝（24）
        let approve_rect = Rect::from_min_size(
            Pos2::new(rect.right() - PAD_X - 48.0, rect.center().y - 12.0),
            Vec2::new(48.0, 24.0),
        );
        let reject_rect = Rect::from_min_size(
            Pos2::new(approve_rect.left() - 4.0 - 24.0, rect.center().y - 12.0),
            Vec2::splat(24.0),
        );

        if icon_button(ui, reject_rect, ui.scope_id().with("ai_reject")).clicked() {
            actions.push(AiStripAction::Reject);
        }
        icons::paint(
            ui,
            Icon::Close,
            reject_rect.shrink(6.0),
            theme::text_muted(),
        );

        let approve = crate::i18n::tr_own("允许");
        let approve_resp = ui.interact(
            approve_rect,
            ui.scope_id().with("ai_approve"),
            Sense::click(),
        );
        ui.painter()
            .rect_filled(approve_rect, CornerRadius::same(6), theme::brand());
        paint_centered(ui, approve_rect, &approve, META_SIZE, theme::on_brand());
        if approve_resp.clicked() {
            actions.push(AiStripAction::Approve);
        }
        approve_resp.on_hover_cursor(egui::CursorIcon::PointingHand);

        // 中间标题（右侧留给按钮）
        let title_rect = Rect::from_min_max(
            Pos2::new(rect.left() + PAD_X + label_w + 8.0, rect.top()),
            Pos2::new(reject_rect.left() - 8.0, rect.bottom()),
        );
        let hover = if let Some(reason) = &approval.reason {
            title_rect
                .contains(
                    ui.input(|input| input.pointer.hover_pos())
                        .unwrap_or(Pos2::ZERO),
                )
                .then(|| reason.clone())
        } else {
            None
        };
        paint_single_line(
            ui,
            title_rect,
            &approval.title,
            BODY_SIZE,
            theme::text_primary(),
        );
        if let Some(reason) = hover {
            paint_tooltip(ui, title_rect, &reason);
        }
    }
}

// ── 纯逻辑：行分组（可单测）────────────────────────────────────────

/// 展开区实际画的一行：普通条目，或一组相邻的工具调用。
pub enum StripRow<'a> {
    Entry {
        entry: &'a AiActivityEntry,
        index: usize,
        nested: bool,
    },
    Group {
        key: String,
        items: Vec<(usize, &'a AiActivityEntry)>,
    },
}

/// 什么时候把相邻工具调用收成一组：**这一轮已结束**且开关打开。
/// 跑的时候不分组 —— 用户要看它此刻在调什么工具。
pub fn build_rows<'a>(
    entries: &'a [AiActivityEntry],
    collapse_tool_calls: bool,
    busy: bool,
) -> Vec<StripRow<'a>> {
    let group_tools = collapse_tool_calls && !busy;
    let mut out: Vec<StripRow<'a>> = Vec::new();
    let mut i = 0usize;
    while i < entries.len() {
        let entry = &entries[i];
        if group_tools && entry.kind == AiEntryKind::Tool {
            let mut items = vec![(i, entry)];
            let mut j = i + 1;
            while j < entries.len() && entries[j].kind == AiEntryKind::Tool {
                items.push((j, &entries[j]));
                j += 1;
            }
            out.push(StripRow::Group {
                key: format!("g:{}", entry.id),
                items,
            });
            i = j;
            continue;
        }
        out.push(StripRow::Entry {
            entry,
            index: i,
            nested: false,
        });
        i += 1;
    }
    out
}

fn toggle_in(set: &mut HashSet<String>, key: &str) {
    if !set.remove(key) {
        set.insert(key.to_string());
    }
}

fn row_padding(kind: AiEntryKind, index: usize, entries: &[AiActivityEntry]) -> (f32, f32) {
    let is_prose = |kind: AiEntryKind| matches!(kind, AiEntryKind::Output | AiEntryKind::User);
    match kind {
        // 用户气泡之间要留缝
        AiEntryKind::User => (4.0, 4.0),
        // 思考 / 工具调用固定留边距
        AiEntryKind::Thinking | AiEntryKind::Tool => (6.0, 6.0),
        AiEntryKind::Output => {
            let prev = index.checked_sub(1).and_then(|i| entries.get(i));
            let next = entries.get(index + 1);
            let top = if prev.map(|p| !is_prose(p.kind)).unwrap_or(false) {
                6.0
            } else {
                0.0
            };
            let bottom = if next.map(|n| !is_prose(n.kind)).unwrap_or(false) {
                6.0
            } else {
                0.0
            };
            (top, bottom)
        }
    }
}

// ── 绘制小工具 ──────────────────────────────────────────────────────

fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    let a = (color.a() as f32 * alpha.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a)
}

fn text_format(size: f32, color: Color32) -> egui::TextFormat {
    egui::TextFormat {
        font_id: FontId::new(size, FontFamily::Proportional),
        color,
        line_height: Some(size * 1.5),
        ..Default::default()
    }
}

fn wrapped_job(text: &str, size: f32, color: Color32, width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::single_section(text.to_string(), text_format(size, color));
    job.wrap.max_width = width.max(1.0);
    job
}

fn measure_size(ui: &Ui, text: &str, size: f32, width: f32) -> Vec2 {
    ui.painter()
        .layout_job(wrapped_job(text, size, theme::text_primary(), width))
        .size()
}

fn measure_width(ui: &Ui, text: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_string(),
            FontId::new(size, FontFamily::Proportional),
            theme::text_primary(),
        )
        .size()
        .x
}

/// 单行 + 省略号。
fn paint_single_line(ui: &Ui, rect: Rect, text: &str, size: f32, color: Color32) {
    if rect.width() <= 1.0 || text.is_empty() {
        return;
    }
    let mut job = egui::text::LayoutJob::single_section(text.to_string(), text_format(size, color));
    job.wrap.max_width = rect.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    let y = rect.center().y - galley.size().y * 0.5;
    ui.painter()
        .galley(Pos2::new(rect.left(), y), galley, color);
}

/// 居中单行（按钮文字）。
fn paint_centered(ui: &Ui, rect: Rect, text: &str, size: f32, color: Color32) {
    let mut job = egui::text::LayoutJob::single_section(text.to_string(), text_format(size, color));
    job.wrap.max_width = rect.width();
    job.wrap.max_rows = 1;
    let galley = ui.painter().layout_job(job);
    let pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(pos, galley, color);
}

fn icon_button(ui: &mut Ui, rect: Rect, id: egui::Id) -> Response {
    let resp = ui.interact(rect, id, Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), theme::hover_bg());
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn paint_tooltip(ui: &Ui, anchor: Rect, text: &str) {
    let width = (text.chars().count() as f32 * BODY_SIZE * 0.62).clamp(80.0, 260.0);
    let size = measure_size(ui, text, META_SIZE, width - 12.0);
    let rect = Rect::from_min_size(
        Pos2::new(anchor.left(), anchor.bottom() + 4.0),
        Vec2::new(width, size.y + 8.0),
    );
    ui.painter()
        .rect_filled(rect, CornerRadius::same(6), theme::popover_bg());
    let job = wrapped_job(text, META_SIZE, theme::text_muted(), width - 12.0);
    let galley = ui.painter().layout_job(job);
    ui.painter()
        .galley(rect.min + Vec2::new(6.0, 4.0), galley, theme::text_muted());
}

fn pre_block_height(ui: &Ui, value: Option<&str>, width: f32) -> f32 {
    match value {
        None => 0.0,
        Some(text) => {
            let size = measure_size(ui, text, META_SIZE, width - 12.0);
            size.y.min(PRE_MAX_H) + 18.0
        }
    }
}

/// 画一个「标签 + 灰底等宽块」，返回下一个 y。
fn paint_pre_block(
    ui: &Ui,
    left: f32,
    top: f32,
    width: f32,
    label: String,
    value: Option<&str>,
) -> f32 {
    let Some(text) = value else {
        return top;
    };
    paint_single_line(
        ui,
        Rect::from_min_size(Pos2::new(left, top), Vec2::new(width, 14.0)),
        &label,
        META_SIZE,
        theme::text_faint(),
    );
    let inner_w = width - 12.0;
    let size = measure_size(ui, text, META_SIZE, inner_w);
    let h = size.y.min(PRE_MAX_H) + 10.0;
    let rect = Rect::from_min_size(Pos2::new(left, top + 16.0), Vec2::new(width, h));
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(6),
        theme::blend(theme::card_bg(), theme::text_primary(), 0.06),
    );
    let mut job = egui::text::LayoutJob::single_section(
        text.to_string(),
        egui::TextFormat {
            font_id: FontId::new(META_SIZE, FontFamily::Monospace),
            color: theme::text_muted(),
            line_height: Some(META_SIZE * 1.45),
            ..Default::default()
        },
    );
    job.wrap.max_width = inner_w;
    let galley = ui.painter().layout_job(job);
    let clip = ui.painter().with_clip_rect(rect.shrink(6.0));
    clip.galley(rect.min + Vec2::new(6.0, 5.0), galley, theme::text_muted());
    rect.bottom() + 4.0
}

/// 动作式入口：只读 data + 活动条状态，画整条并返回动作（业务由 App 分发）。
///
/// 画完按 `wants_repaint || busy` 请求 100ms 后的重绘。
pub fn entry(ui: &mut Ui, state: &mut AiStripState, data: &AiStripData<'_>) -> Vec<AiStripAction> {
    let now = ui.input(|input| input.time);
    let actions = state.show(ui, data, now);
    if state.wants_repaint() || data.busy {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, kind: AiEntryKind) -> AiActivityEntry {
        AiActivityEntry::new(id, kind, id)
    }

    #[test]
    fn groups_adjacent_tools_only_when_idle_and_enabled() {
        let entries = vec![
            entry("a", AiEntryKind::Tool),
            entry("b", AiEntryKind::Tool),
            entry("c", AiEntryKind::Output),
            entry("d", AiEntryKind::Tool),
        ];

        let rows = build_rows(&entries, true, false);
        assert_eq!(rows.len(), 3);
        match &rows[0] {
            StripRow::Group { key, items } => {
                assert_eq!(key, "g:a");
                assert_eq!(items.len(), 2);
                assert_eq!(items[1].0, 1);
            }
            _ => panic!("相邻工具调用应成组"),
        }

        // busy 时不分
        let rows = build_rows(&entries, true, true);
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|row| matches!(row, StripRow::Entry { .. })));

        // 关掉折叠开关也不分
        let rows = build_rows(&entries, false, false);
        assert_eq!(rows.len(), 4);
    }

    #[test]
    fn toggle_in_flips_membership() {
        let mut set = HashSet::new();
        toggle_in(&mut set, "x");
        assert!(set.contains("x"));
        toggle_in(&mut set, "x");
        assert!(set.is_empty());
    }

    #[test]
    fn entry_open_state_depends_on_payload() {
        let mut thinking = entry("t", AiEntryKind::Thinking);
        thinking.thought_ms = Some(1200);
        assert!(thinking.can_open());

        let mut tool = entry("w", AiEntryKind::Tool);
        assert!(!tool.can_open());
        tool.input = Some("{}".into());
        assert!(tool.can_open());

        assert!(!entry("o", AiEntryKind::Output).can_open());
        let mut strip = AiStripState::new();
        assert!(!strip.expanded);
        strip.expanded = true;
        assert!(strip.expanded);
    }

    #[test]
    fn row_padding_tightens_between_prose() {
        let entries = vec![
            entry("o1", AiEntryKind::Output),
            entry("o2", AiEntryKind::Output),
            entry("t", AiEntryKind::Tool),
            entry("o3", AiEntryKind::Output),
        ];
        assert_eq!(row_padding(AiEntryKind::Output, 0, &entries), (0.0, 0.0));
        assert_eq!(row_padding(AiEntryKind::Output, 1, &entries), (0.0, 6.0));
        assert_eq!(row_padding(AiEntryKind::Thinking, 2, &entries), (6.0, 6.0));
        assert_eq!(row_padding(AiEntryKind::Output, 3, &entries), (6.0, 0.0));
    }
}
