//! 消息流跳转辅助：滚动到底、未读分隔、历史 sentinel 与目标高亮。
//!
//! 这些组件不持有 App 数据。接线方传入 scroll metrics / 消息 id，并按返回动作
//! 调用已有的 history、pinned、reply slice API。

use eframe::egui::{self, Color32, CornerRadius, Rect, Sense, Stroke, Ui, Vec2};

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::scroll_anim::ScrollMove;

// 离底超过 150 显示回到底部按钮，回到 150 内隐藏。
const SCROLL_SHOW_DISTANCE: f32 = 150.0;
const SCROLL_HIDE_DISTANCE: f32 = 150.0;
const BOTTOM_EPSILON: f32 = 2.0;
const TOP_EPSILON: f32 = 24.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ScrollMetrics {
    pub offset: f32,
    pub max_offset: f32,
    pub viewport_height: f32,
    pub content_height: f32,
}

impl ScrollMetrics {
    pub fn from_values(
        offset: f32,
        max_offset: f32,
        viewport_height: f32,
        content_height: f32,
    ) -> Self {
        Self {
            offset: offset.max(0.0),
            max_offset: max_offset.max(0.0),
            viewport_height: viewport_height.max(0.0),
            content_height: content_height.max(0.0),
        }
    }

    pub fn distance_from_bottom(&self) -> f32 {
        (self.max_offset - self.offset).max(0.0)
    }

    pub fn at_bottom(&self) -> bool {
        self.distance_from_bottom() <= BOTTOM_EPSILON
    }

    pub fn at_top(&self) -> bool {
        self.max_offset > 0.0 && self.offset <= TOP_EPSILON
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScrollButtonState {
    /// 带滞回，避免临界点每帧闪烁。
    pub visible: bool,
}

impl ScrollButtonState {
    pub fn update(&mut self, metrics: ScrollMetrics) -> bool {
        if !self.visible && metrics.distance_from_bottom() > SCROLL_SHOW_DISTANCE {
            self.visible = true;
        } else if self.visible && metrics.distance_from_bottom() < SCROLL_HIDE_DISTANCE {
            self.visible = false;
        }
        self.visible
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnreadMarker {
    pub before_message_id: i64,
    pub count: usize,
}

/// 计算未读分隔位置。消息必须按 id 正序；无法推断时返回 None。
pub fn unread_marker(
    messages: &[i64],
    last_read_id: i64,
    unread_count: usize,
) -> Option<UnreadMarker> {
    if messages.is_empty() || unread_count == 0 {
        return None;
    }
    let index = if last_read_id > 0 {
        messages.iter().position(|id| *id > last_read_id)?
    } else {
        messages
            .len()
            .saturating_sub(unread_count.min(messages.len()))
    };
    let count = (messages.len() - index).min(unread_count);
    (count > 0).then_some(UnreadMarker {
        before_message_id: messages[index],
        count,
    })
}

#[derive(Debug, Clone, Default)]
pub struct JumpState {
    /// App 已排好补页、等待消息流定位的目标。
    pub target: Option<i64>,
    pub highlight_message: Option<i64>,
    pub highlight_frames: u32,
    pub unread: Option<UnreadMarker>,
    pub scroll_button: ScrollButtonState,
    /// 目标已经画出（`target` 清掉）后接手的缓动滚动。
    pub scroll_motion: Option<MessageScrollAnim>,
    /// 本轮 force_bottom 的贴底缓动已落地，剩下只等内容高度稳定。
    pub bottom_scroll_settled: bool,
}

/// 正在缓动到的位置：某条消息的居中位，或会话底部。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollGoal {
    Message(i64),
    Bottom,
}

/// 消息流的一段缓动滚动；时间使用 egui 的输入时钟（秒）。
#[derive(Debug, Clone, Copy)]
pub struct MessageScrollAnim {
    pub goal: ScrollGoal,
    pub motion: ScrollMove,
    pub started: f64,
}

impl MessageScrollAnim {
    /// 距离太近（小于 1pt）不值得播动画：返回 None，调用方直接视为已到位。
    pub fn new(goal: ScrollGoal, from: f32, to: f32, now: f64) -> Option<Self> {
        let motion = ScrollMove::new(from, to);
        (motion.distance() > 0.5).then_some(Self {
            goal,
            motion,
            started: now,
        })
    }

    pub fn sample(&self, now: f64) -> (f32, bool) {
        self.motion.sample((now - self.started).max(0.0) as f32)
    }
}

impl JumpState {
    pub fn request_message(&mut self, message_id: i64) {
        if message_id != 0 {
            self.target = Some(message_id);
            // 新的定位请求接管：上一段跳转 / 置底缓动立刻作废。
            self.scroll_motion = None;
            self.bottom_scroll_settled = false;
        }
    }

    /// 放弃当前跳转（目标已删除 / 无权限 / 补页没带回目标）。
    ///
    /// 只清待跳转，不动高亮：已经定位成功的那一条继续按帧淡出。
    pub fn cancel(&mut self) {
        self.target = None;
        self.scroll_motion = None;
    }

    /// 目标已经绘制到可见区域；清除待跳转并开始短暂高亮。
    pub fn target_visible(&mut self, message_id: i64) -> bool {
        if self.target != Some(message_id) {
            return false;
        }
        self.target = None;
        self.highlight_message = Some(message_id);
        self.highlight_frames = 24;
        true
    }

    pub fn tick(&mut self) {
        // 滚动途中的目标高亮先不倒数，等落位之后再淡出。
        if self.scroll_motion.is_some() {
            return;
        }
        if self.highlight_frames == 0 {
            self.highlight_message = None;
        } else {
            self.highlight_frames -= 1;
        }
    }

    pub fn clear_unread(&mut self) {
        self.unread = None;
    }
}

/// 滚动到底按钮。viewport 必须是消息可视区（不含输入区）。
pub fn scroll_to_bottom_button(
    ui: &mut Ui,
    viewport: Rect,
    state: &mut ScrollButtonState,
    metrics: ScrollMetrics,
    unread_count: usize,
) -> bool {
    if !state.update(metrics) || viewport.width() <= 0.0 || viewport.height() <= 0.0 {
        return false;
    }
    // `w-10 h-10`（40），bottom = 输入区实际高度 + 8。
    let side = 40.0;
    let rect = Rect::from_center_size(
        egui::pos2(
            viewport.right() - side * 0.5 - 16.0,
            viewport.bottom() - side * 0.5 - 8.0,
        ),
        Vec2::splat(side),
    );
    let response = ui.interact(
        rect,
        ui.scope_id().with("chat_scroll_to_bottom"),
        Sense::click(),
    );
    // （无描边）。
    let fill = if response.hovered() {
        theme::hover_bg()
    } else {
        theme::card_bg()
    };
    crate::ui::components::widgets::glass_shadow(ui, rect, CornerRadius::same(20));
    ui.painter().rect_filled(rect, CornerRadius::same(20), fill);
    icons::paint(
        ui,
        Icon::ArrowDown,
        Rect::from_center_size(rect.center(), Vec2::splat(20.0)),
        if response.hovered() {
            theme::brand()
        } else {
            theme::text_muted()
        },
    );
    if unread_count > 0 {
        // 18pt 角标，中心在右上角外 1/4。
        let badge_center = egui::pos2(rect.right() - 5.0, rect.top() + 5.0);
        ui.painter()
            .circle_filled(badge_center, 9.0, theme::error());
        let label = if unread_count > 99 {
            "99+".to_owned()
        } else {
            unread_count.to_string()
        };
        ui.painter().text(
            badge_center,
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(10.0),
            theme::contrast_text(theme::error()),
        );
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HistorySentinelOutcome {
    pub visible: bool,
    pub request: bool,
}

/// 顶部历史 sentinel 占的高度。加载完历史 / 没有更多时这 34pt 整块消失，它属于
/// 消息前面的「内容前缀」：高度变化会让整段消息位移，`RowWindow::prepare` 的
/// 偏移补偿要把它算进去（见 message_view 的 `prefix_inset`）。
pub const HISTORY_SENTINEL_HEIGHT: f32 = 34.0;

/// 顶部历史 sentinel。只有真正进入可视区且未被 loading/pending 挡住时才请求。
pub fn history_sentinel(ui: &mut Ui, loading: bool, has_more: bool) -> HistorySentinelOutcome {
    if !has_more && !loading {
        return HistorySentinelOutcome::default();
    }
    let (_, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(1.0), HISTORY_SENTINEL_HEIGHT),
        Sense::hover(),
    );
    let visible = ui.is_rect_visible(response.rect);
    let mut content = ui.new_child(egui::UiBuilder::new().max_rect(response.rect).layout(
        egui::Layout::centered_and_justified(egui::Direction::TopDown),
    ));
    if loading {
        crate::ui::components::widgets::spinner(&mut content, 18.0);
    } else {
        content.label(
            egui::RichText::new(crate::i18n::tr("Loading", "加载中…"))
                .size(12.0)
                .color(theme::text_muted()),
        );
    }
    HistorySentinelOutcome {
        visible,
        request: visible && has_more && !loading,
    }
}

pub fn should_request_history(outcome: HistorySentinelOutcome) -> bool {
    outcome.visible && outcome.request
}

/// 未读分隔线；接线方在 before_message_id 对应的行之前调用。
pub fn unread_separator(ui: &mut Ui, count: usize) {
    if count == 0 {
        return;
    }
    // `my-3`（上下 12）、`gap-3`（12）、`text-xs font-medium`，两侧 h-px 蓝线。
    ui.add_space(12.0);
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(1.0), 16.0),
        Sense::hover(),
    );
    let y = rect.center().y;
    let label = crate::i18n::tr("UnreadMessages", "未读消息");
    let color = brand_soft_line();
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(12.0),
        theme::brand(),
    );
    let text_w = galley.size().x;
    let center_x = rect.center().x;
    ui.painter().line_segment(
        [
            egui::pos2(rect.left(), y),
            egui::pos2(center_x - text_w * 0.5 - 12.0, y),
        ],
        Stroke::new(1.0, color),
    );
    ui.painter().line_segment(
        [
            egui::pos2(center_x + text_w * 0.5 + 12.0, y),
            egui::pos2(rect.right(), y),
        ],
        Stroke::new(1.0, color),
    );
    ui.painter().galley(
        egui::pos2(center_x - text_w * 0.5, y - galley.size().y * 0.5),
        galley,
        theme::brand(),
    );
    ui.add_space(4.0);
}

/// 未读分隔线颜色：`bg-blue-400/70`（深色 `bg-blue-500/70`）。
fn brand_soft_line() -> Color32 {
    let [r, g, b, _] = theme::brand().to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, 178)
}

/// 目标消息的短暂高亮框；在消息行绘制后叠加。
pub fn highlight_rect(ui: &Ui, state: &JumpState, message_id: i64, rect: Rect) {
    if state.highlight_message != Some(message_id) || state.highlight_frames == 0 {
        return;
    }
    let alpha = ((state.highlight_frames.min(12) as f32 / 12.0) * 70.0) as u8;
    let brand = theme::brand();
    let [r, g, b, _] = brand.to_srgba_unmultiplied();
    ui.painter().rect(
        rect,
        CornerRadius::same(10),
        Color32::from_rgba_unmultiplied(r, g, b, alpha),
        Stroke::new(1.5, theme::brand()),
        egui::StrokeKind::Inside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_button_uses_hysteresis() {
        // isAtBottom() 阈值 = 150：离底 <=150 隐藏，>150 显示。
        let mut state = ScrollButtonState::default();
        // 离底 400-300=100 → 隐藏
        assert!(!state.update(ScrollMetrics::from_values(300.0, 400.0, 200.0, 600.0)));
        // 离底 400-100=300 → 显示
        assert!(state.update(ScrollMetrics::from_values(100.0, 400.0, 200.0, 600.0)));
        // 离底 400-260=140 → 隐藏
        assert!(!state.update(ScrollMetrics::from_values(260.0, 400.0, 200.0, 600.0)));
        // 离底 400-240=160 → 显示
        assert!(state.update(ScrollMetrics::from_values(240.0, 400.0, 200.0, 600.0)));
    }

    #[test]
    fn unread_boundary_prefers_last_read_then_count_fallback() {
        assert_eq!(
            unread_marker(&[10, 20, 30, 40], 20, 2),
            Some(UnreadMarker {
                before_message_id: 30,
                count: 2
            })
        );
        assert_eq!(
            unread_marker(&[10, 20, 30, 40], 0, 2),
            Some(UnreadMarker {
                before_message_id: 30,
                count: 2
            })
        );
        assert_eq!(unread_marker(&[10, 20], 20, 3), None);
        assert_eq!(unread_marker(&[10, 20], 0, 0), None);
    }

    /// 目标被删除 / 无权限时放弃跳转：待跳转清空，高亮不会被错放到别的消息上。
    #[test]
    fn cancel_drops_pending_target() {
        let mut state = JumpState::default();
        state.request_message(42);
        assert_eq!(state.target, Some(42));
        state.cancel();
        assert_eq!(state.target, None);
        assert_eq!(state.highlight_message, None);
        // 取消之后再画到这条也不该被当成跳转命中。
        assert!(!state.target_visible(42));
    }

    #[test]
    fn jump_visible_consumes_target_and_starts_highlight() {
        let mut state = JumpState::default();
        state.request_message(42);
        assert!(state.target_visible(42));
        assert_eq!(state.target, None);
        assert_eq!(state.highlight_message, Some(42));
        assert!(!state.target_visible(42));
    }

    #[test]
    fn sentinel_only_requests_when_visible_and_idle() {
        assert!(should_request_history(HistorySentinelOutcome {
            visible: true,
            request: true
        }));
        assert!(!should_request_history(HistorySentinelOutcome {
            visible: false,
            request: true
        }));
        assert!(!should_request_history(HistorySentinelOutcome {
            visible: true,
            request: false
        }));
    }
}
