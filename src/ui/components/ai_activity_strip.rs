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
//! 颜色只走 theme，图标用 crate::ui::components::icons 的 Lucide：
//! thinking 用 Brain、tool 用 Wrench。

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
/// 与输入卡同一个横向外边距（输入条的 OUTER_PAD_X）：两块卡片左右对齐才能连成一体。
/// 内容块横向缩进：比输入卡（OUTER_PAD_X = 12）再往里收一点，
/// 视觉上是「贴在输入框上方的白色内衬」。
const CARD_INSET: f32 = 18.0;
/// 白色内容块自己的圆角（四角，含底边），与输入卡圆角形成嵌套关系。
const CARD_RADIUS: u8 = 14;
const HEADER_H: f32 = 32.0;
const AVATAR: f32 = 20.0;
const HEADER_ICON: f32 = 12.0;
const EXPAND_BTN: f32 = 28.0;
const LIST_MAX_H: f32 = 240.0;
/// 展开后顶部拖拽条的高度（圆点在其中居中）。
const GRIP_H: f32 = 12.0;
const GRIP_W: f32 = 36.0;
const GRIP_BAR_H: f32 = 4.0;
/// 展开列表高度可手动调整的范围；默认仍是 LIST_MAX_H。
const LIST_MIN_H: f32 = 72.0;
const LIST_MAX_RESIZE_H: f32 = 420.0;
/// 触控长按多久才进入调高（避免和点击 / 滚动混淆）。
const LONG_PRESS_SECS: f64 = 0.32;
const APPROVAL_H: f32 = 36.0;
const THOUGHT_DONE_H: f32 = 22.0;
const PAD_X: f32 = 12.0;
const ROW_ICON: f32 = 14.0;
/// 正文左边界：与头行文字同一条线（头像右缘 + 8）。
const TEXT_LEFT: f32 = PAD_X + AVATAR + 8.0;
/// 图标列宽：正文左边界 - 图标左边界，保证头像 / Brain / Wrench 同一竖列。
const ICON_COL: f32 = TEXT_LEFT - (PAD_X + (AVATAR - ROW_ICON) * 0.5);
/// 行首缩进只给分组内的子行。
const INDENT: f32 = 0.0;
const NESTED_INDENT: f32 = 16.0;
/// 详情块正文与条目正文同一条左边界。
const DETAIL_INDENT: f32 = TEXT_LEFT - PAD_X;
const DETAIL_NESTED_INDENT: f32 = DETAIL_INDENT + 16.0;
const COPY_BTN: f32 = 20.0;
/// 输入 / 输出代码块可见区的最大高度；内容超过时在块内滚动查看。
const PRE_MAX_H: f32 = 120.0;
/// 代码块「标签 → 灰底块」的间距、块内上下留白、块与下一块之间的间距。
const PRE_LABEL_H: f32 = 14.0;
const PRE_LABEL_GAP: f32 = 2.0;
const PRE_BODY_PAD_Y: f32 = 5.0;
const PRE_BLOCK_GAP: f32 = 4.0;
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

#[derive(Debug, Clone, Copy, Default)]
struct StripResize {
    start_y: f32,
    start_h: f32,
    touch: bool,
    active: bool,
}

/// 活动条自己的界面状态（展开、逐条展开、工具组展开、手动调高 + 思考行状态机）。
#[derive(Debug, Default)]
pub struct AiStripState {
    pub expanded: bool,
    pub open_ids: HashSet<String>,
    pub open_groups: HashSet<String>,
    thought: ThoughtLineState,
    was_busy: bool,
    show_thought_done: bool,
    needs_repaint: bool,
    /// 用户拖动顶部边缘后列表的目标高度（未设置 = 默认 240）。
    manual_list_h: Option<f32>,
    /// 上一帧实际画出的整条高度，用来精确给消息区留白。
    last_height: f32,
    /// 上一帧测量时的展开状态；和当前不一致时不能用旧高度。
    last_height_expanded: bool,
    resize: Option<StripResize>,
    /// 上一帧展开列表的**内容**高度（不是容器高度）：展开态据此收到实际内容，
    /// 内容比 240pt 短时按实际内容高度收起。
    list_content_h: f32,
    /// 展开/收起动画期间仍然按展开态绘制内容（由消息页每帧设置）。
    pub render_expanded: bool,
}

impl AiStripState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 本帧之后还需要继续重画吗（跑着 / 结算动画中）。
    pub fn wants_repaint(&self) -> bool {
        self.needs_repaint
    }

    /// 展开列表当前的目标高度（鼠标拖边缘 / 触控长按拖拽修改）。
    pub fn list_height(&self) -> f32 {
        self.manual_list_h
            .unwrap_or(LIST_MAX_H)
            .clamp(LIST_MIN_H, LIST_MAX_RESIZE_H)
    }

    /// 未测量时的展开回退高度：拖拽条 + 已思考行 + 列表高度 + 分隔/留白。
    pub fn fallback_extra_height(&self) -> f32 {
        GRIP_H + THOUGHT_DONE_H + self.list_height() + 12.0
    }

    /// 上一帧已经量过的整条高度；展开状态变化的那一帧返回 None，避免沿用旧值。
    pub fn measured_height(&self) -> Option<f32> {
        (self.last_height > 0.0 && self.last_height_expanded == self.expanded)
            .then_some(self.last_height)
    }

    /// 收起态占的布局高度：头行（+ 审批行）。展开的详细内容不占底部布局，
    /// 向上浮在消息区上、随输入框一起定在底部。
    pub fn collapsed_height(&self, approval: bool) -> f32 {
        HEADER_H + if approval { APPROVAL_H } else { 0.0 }
    }

    /// 展开态完整高度（用于展开/收起动画的目标值）：优先用上一帧实测，
    /// 还没量到时按拖拽条 + 已思考 + 列表高度估算。
    pub fn full_height(&self, approval: bool) -> f32 {
        let mut height = HEADER_H;
        if approval {
            height += APPROVAL_H;
        }
        if self.expanded || self.render_expanded {
            // 按拖动设定的高度算，但内容更短时收到内容高度：
            // 每次直接按拖动值计算，不等上一帧实测，拖动立即生效。
            let list_h = if self.list_content_h > 0.0 {
                self.list_content_h.min(self.list_height())
            } else {
                self.list_height()
            };
            height += GRIP_H + THOUGHT_DONE_H + list_h + 12.0;
        }
        height
    }

    /// 展开后顶部 12pt 拖拽条：鼠标按住移动 / 触控长按 0.32s 后上下拖动调列表高度。
    fn grip(&mut self, ui: &mut Ui, width: f32) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, GRIP_H), Sense::click_and_drag());
        let (down, origin, press_time, now, pos, touches, touch_event) = ui.input(|i| {
            (
                i.pointer.primary_down(),
                i.pointer.press_origin(),
                i.pointer.press_start_time(),
                i.time,
                i.pointer.latest_pos(),
                i.any_touches(),
                i.events
                    .iter()
                    .any(|event| matches!(event, egui::Event::Touch { .. })),
            )
        });
        let mut state = self.resize;
        if down {
            if state.is_none() {
                if let Some(origin) = origin {
                    if rect.contains(origin) {
                        state = Some(StripResize {
                            start_y: origin.y,
                            start_h: self.list_height(),
                            touch: touches || touch_event,
                            active: false,
                        });
                    }
                }
            }
            if let Some(resize) = state.as_mut() {
                let y = pos.map(|p| p.y).unwrap_or(resize.start_y);
                let elapsed = press_time.map(|t| now - t).unwrap_or(0.0);
                if !resize.active {
                    resize.active = if resize.touch {
                        elapsed >= LONG_PRESS_SECS
                    } else {
                        (y - resize.start_y).abs() >= 2.0 || elapsed >= LONG_PRESS_SECS
                    };
                }
                if resize.active {
                    // 往上拖（y 变小）→ 列表变高。
                    let next = (resize.start_h - (y - resize.start_y))
                        .clamp(LIST_MIN_H, LIST_MAX_RESIZE_H);
                    if self.manual_list_h != Some(next) {
                        self.manual_list_h = Some(next);
                        self.needs_repaint = true;
                    }
                }
            }
        } else {
            state = None;
        }
        self.resize = state;
        let active = self.resize.is_some_and(|resize| resize.active);
        let color = if active {
            theme::brand()
        } else {
            theme::text_faint()
        };
        let bar = Rect::from_center_size(rect.center(), Vec2::new(GRIP_W, GRIP_BAR_H));
        ui.painter().rect_filled(bar, CornerRadius::same(2), color);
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
        // 展开/收起动画期间继续画展开内容，避免收起的 180ms 里内容先消失、卡片才缩。
        let expanded_at_start = self.expanded || self.render_expanded;

        // 垂直布局 + 外边距：横向布局在展开态会把 Frame 高度当成单行，导致列表被裁掉。
        let card = egui::Frame::new()
            .fill(card_fill())
            // 四角都圆：白色内容块是一块独立的「内衬卡」，与输入卡分开。
            .corner_radius(CornerRadius::same(CARD_RADIUS))
            .inner_margin(Margin::ZERO)
            .outer_margin(Margin {
                left: CARD_INSET as i8,
                right: CARD_INSET as i8,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                // 外层可能用 bottom_up 把整条贴到输入框上；内部仍保持自上而下。
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    if expanded_at_start {
                        self.grip(ui, width);
                    }
                    self.header(ui, data, now, width, &mut actions);
                    // 「已思考 X」只属于详细内容：折叠的精简栏不显示，展开后放在这一回合顶部。
                    // 放在滚动区外面，展开时一直看得见，不会被列表滚走。
                    if expanded_at_start {
                        self.thought_done_row(ui, data, now, width);
                    }
                    if expanded_at_start {
                        self.list(ui, data, width, &mut actions);
                    }
                    if let Some(approval) = data.approval {
                        self.approval_row(ui, approval, width, &mut actions);
                    }
                });
            });
        let card_rect = card.response.rect;
        self.last_height = card_rect.height();
        self.last_height_expanded = expanded_at_start;

        // 无底色也就不画边框：整块透出壁纸，只有文字与图标。
        let _ = (card_rect, stroke);

        actions
    }
}

fn card_fill() -> Color32 {
    // 不透明表面（不是输入卡那种 70% 半透明）：内容区不能透出壁纸，
    // 滚动长回答时字后面不能有背景图案在动。
    theme::blend(theme::card_bg(), theme::window_bg(), 0.30)
}

fn header_icon(kind: AiEntryKind) -> (Icon, bool) {
    match kind {
        AiEntryKind::Output => (Icon::Sparkles, true),
        AiEntryKind::User => (Icon::User, false),
        AiEntryKind::Thinking => (Icon::Brain, false),
        AiEntryKind::Tool => (Icon::Wrench, false),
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
            // 图标左缘和头像 / Bot / Settings 同一列（距块左 15pt），文字同正文列。
            let inner = Rect::from_min_max(
                Pos2::new(rect.left() + PAD_X + (AVATAR - ROW_ICON) * 0.5, rect.top()),
                Pos2::new(rect.right() - PAD_X - EXPAND_BTN - 4.0, rect.bottom()),
            );
            let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
            let thought = &mut self.thought;
            child.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let _ = thought.show(ui, now, "own.common.thinking", "own.common.thought_for");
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
            None => (
                crate::i18n::tr_owned("own.common.no_ai_activity"),
                theme::text_muted(),
            ),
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
            // 动画要连续出帧：点一下之后主动请求重画，否则手一离开屏幕就停在第一帧。
            ui.ctx().request_repaint();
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
        // 与条目行同一图标列 + 同一正文列。
        let inner = Rect::from_min_max(
            Pos2::new(rect.left() + PAD_X + (AVATAR - ROW_ICON) * 0.5, rect.top()),
            Pos2::new(rect.right() - PAD_X, rect.bottom()),
        );
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
        let thought = &mut self.thought;
        child.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let _ = thought.show(ui, now, "own.common.thinking", "own.common.thought_for");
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
            .max_height(self.list_height())
            .auto_shrink([false, true])
            .stick_to_bottom(true);
        let out = scroll.show(ui, |ui| {
            ui.set_width(width);
            ui.add_space(4.0);
            for row in &rows {
                match row {
                    StripRow::Group { key, items } => {
                        if self.group_header(ui, key, items, width) {
                            toggle_in(&mut self.open_groups, key);
                        }
                        // 用 CollapsingState 自带的展开高度动画：open 状态仍由 open_groups 控制，
                        // 这里只借用它随 openness 裁剪 body 高度 / 记录上次完整高度的实现。
                        let open = self.open_groups.contains(key);
                        let anim_id = egui::Id::unique(("ai_activity_group_anim", key.as_str()));
                        let mut collapse =
                            egui::collapsing_header::CollapsingState::load_with_default_open(
                                ui.ctx(),
                                anim_id,
                                open,
                            );
                        collapse.set_open(open);
                        collapse.show_body_unindented(ui, |ui| {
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
                        });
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
        self.list_content_h = out.content_size.y;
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
            Icon::Wrench,
            Rect::from_min_size(
                Pos2::new(
                    rect.left() + PAD_X + (AVATAR - ROW_ICON) * 0.5,
                    rect.center().y - ROW_ICON * 0.5,
                ),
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
        let text_left = rect.left() + TEXT_LEFT;
        let text_right = rect.right() - PAD_X - ROW_ICON;
        let title = crate::i18n::tr_owned("own.overlays.tool_calls").replacen(
            "{}",
            &items.len().to_string(),
            1,
        );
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
            let fail = crate::i18n::tr_owned("own.overlays.failed_2").replacen(
                "{}",
                &failures.to_string(),
                1,
            );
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
        // 箭头和 body 用同一个动画 id：展开 / 收起时旋转跟着高度一起过渡。
        let openness = ui
            .ctx()
            .animate_bool_responsive(egui::Id::unique(("ai_activity_group_anim", key)), open);
        icons::paint_rotated(
            ui,
            Icon::ChevronDown,
            chevron,
            theme::text_faint(),
            std::f32::consts::PI * (1.0 - openness),
        );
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
        let copy_col = if entry.kind == AiEntryKind::Output {
            COPY_BTN + 4.0
        } else {
            0.0
        };
        // 相对宽度先算（量高只用到宽度）；真正的绝对 x 等行矩形分配完再加上
        // row_rect.left()，让图标和正文都落在卡片内的统一列。
        // content_left 以行矩形左缘为基准。
        let content_w = (width - PAD_X - copy_col - TEXT_LEFT - indent).max(1.0);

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
        let content_left = row_rect.left() + TEXT_LEFT + indent;
        let content_right = (row_rect.left() + width - PAD_X - copy_col).max(content_left + 1.0);
        let content_w = (content_right - content_left).max(1.0);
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
                // 图标与这一行的正文同一中心线、同一左边界。for 循环体里缩进量要减一次，
                // 否则分组内的子行图标会被推到正文后面。
                // 同一列由 ICON_COL 换算得到。
                // 图标左边界 = 正文左边界 - 图标列（content_left 已是整条卡内的绝对 x，
                // 不能再叠 row_rect.left()，否则图标会压到正文上）。
                let icon_x = content_left - ICON_COL;
                let icon_rect = Rect::from_center_size(
                    Pos2::new(icon_x + ROW_ICON * 0.5, origin.y + height * 0.5),
                    Vec2::splat(ROW_ICON),
                );
                icons::paint(
                    ui,
                    if entry.kind == AiEntryKind::Thinking {
                        Icon::Brain
                    } else {
                        Icon::Wrench
                    },
                    icon_rect,
                    theme::text_muted(),
                );
                let color = if entry.status == AiEntryStatus::Error {
                    theme::error()
                } else {
                    theme::text_muted()
                };
                // 右侧只留 running 的省略号；这一回合的思考耗时统一画在详细内容顶部，
                // 不在每条思考行重复。
                let reserve = if entry.status == AiEntryStatus::Running {
                    14.0
                } else {
                    0.0
                };
                let text_rect = Rect::from_min_max(
                    content_rect.min,
                    Pos2::new(
                        (content_rect.right() - reserve).max(content_rect.left() + 1.0),
                        content_rect.bottom(),
                    ),
                );
                paint_single_line(ui, text_rect, &entry.text, BODY_SIZE, color);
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
            // 单条详情的展开 / 收起用 CollapsingState 自带的高度动画（open 状态仍用 open_ids）。
            let open = self.open_ids.contains(&entry.id);
            let anim_id = egui::Id::unique(("ai_activity_entry_anim", entry.id.as_str()));
            let mut collapse = egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                anim_id,
                open,
            );
            collapse.set_open(open);
            collapse.show_body_unindented(ui, |ui| {
                self.detail_block(ui, entry, nested, width);
            });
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
                let id_salt = ui.scope_id().with(("ai_pre", &entry.id));
                y = paint_pre_block(
                    ui,
                    left,
                    y,
                    content_w,
                    crate::i18n::tr_owned("own.ui.input"),
                    entry.input.as_deref(),
                    id_salt.with("in"),
                );
                let _ = paint_pre_block(
                    ui,
                    left,
                    y,
                    content_w,
                    crate::i18n::tr_owned("own.common.output"),
                    entry.output.as_deref(),
                    id_salt.with("out"),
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

        let label = crate::i18n::tr_owned("Confirm");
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

        let approve = crate::i18n::tr_owned("Allow");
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

/// 输入 / 输出块正文的排版任务：**测量和绘制必须用同一份**。
///
/// 正文统一用等宽 11pt / 行高 1.45 排版：测量与绘制共用同一份排版，
/// 量出的高度就是实画高度，避免灰底比文字矮一截、文字压到下一行，
/// 也让块内滚动区按真实内容高度计算。
fn pre_text_job(text: &str, inner_w: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_string(),
        egui::TextFormat {
            font_id: FontId::new(META_SIZE, FontFamily::Monospace),
            color: theme::text_muted(),
            line_height: Some(META_SIZE * 1.45),
            ..Default::default()
        },
    );
    job.wrap.max_width = inner_w.max(1.0);
    job
}

/// 代码块正文的完整排版高度（未按可见高度裁剪）。
fn pre_text_height(ui: &Ui, text: &str, inner_w: f32) -> f32 {
    ui.painter()
        .layout_job(pre_text_job(text, inner_w))
        .size()
        .y
}

/// 一个块占的整行高度：标签 + 间距 + 可见正文 + 块内上下留白 + 块间间距。
///
/// 与 [paint_pre_block] 里的布局共用同一组常量，所以「量出来多高」就是「画出来多高」。
fn pre_block_height(ui: &Ui, value: Option<&str>, width: f32) -> f32 {
    match value {
        None => 0.0,
        Some(text) => {
            let visible_h = pre_text_height(ui, text, width - 12.0).min(PRE_MAX_H);
            PRE_LABEL_H + PRE_LABEL_GAP + visible_h + PRE_BODY_PAD_Y * 2.0 + PRE_BLOCK_GAP
        }
    }
}

/// 画一个「标签 + 灰底等宽块」，返回下一个 y。内容超过 PRE_MAX_H 时块内可滚动。
fn paint_pre_block(
    ui: &mut Ui,
    left: f32,
    top: f32,
    width: f32,
    label: String,
    value: Option<&str>,
    scroll_salt: egui::Id,
) -> f32 {
    let Some(text) = value else {
        return top;
    };
    paint_single_line(
        ui,
        Rect::from_min_size(Pos2::new(left, top), Vec2::new(width, PRE_LABEL_H)),
        &label,
        META_SIZE,
        theme::text_faint(),
    );
    let inner_w = width - 12.0;
    let full_h = pre_text_height(ui, text, inner_w);
    let visible_h = full_h.min(PRE_MAX_H);
    let h = visible_h + PRE_BODY_PAD_Y * 2.0;
    let rect = Rect::from_min_size(
        Pos2::new(left, top + PRE_LABEL_H + PRE_LABEL_GAP),
        Vec2::new(width, h),
    );
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(6),
        theme::blend(theme::card_bg(), theme::text_primary(), 0.06),
    );
    // 块内滚动：内容比可见高度长时在这里上下拖动 / 滚轮查看。
    let mut inner_rect = rect.shrink2(Vec2::new(6.0, PRE_BODY_PAD_Y));
    inner_rect.max.y = inner_rect.min.y + visible_h;
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(inner_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    crate::ui::components::touch_scroll::prepare(&child, scroll_salt);
    let mut scroll = crate::ui::components::touch_scroll::vertical(scroll_salt)
        .max_height(visible_h)
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    // 内容刚好放得下时不留可滚区域（否则会出现「能拖一点点」的假滚动）。
    if full_h <= visible_h + 0.5 {
        scroll = scroll.scroll_source(egui::scroll_area::ScrollSource {
            scroll_bar: false,
            drag: egui::scroll_area::DragScroll::Never,
            mouse_wheel: false,
        });
    }
    scroll.show(&mut child, |ui| {
        ui.set_width(inner_w);
        let galley = ui.painter().layout_job(pre_text_job(text, inner_w));
        let size = galley.size();
        // ScrollArea 内坐标是内容坐标：用当前光标位置（由滚动偏移推导）画 galley，
        // 不能直接用 Pos2::ZERO（那是屏幕原点，滚起来会画到别处）。
        let origin = ui.cursor().min;
        ui.allocate_rect(Rect::from_min_size(origin, size), Sense::hover());
        ui.painter().galley(origin, galley, theme::text_muted());
    });
    rect.bottom() + PRE_BLOCK_GAP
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
