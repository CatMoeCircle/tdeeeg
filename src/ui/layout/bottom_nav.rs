//! 手机单栏布局的底部导航（聊天 / 联系人 / 设置 / 个人资料）与整页左右滑动状态。
//!
//! 导航是覆盖在页面内容之上的浮层：页面自己负责底部渐隐背景（和顶部栏的页头渐隐
//! 同一套），这里只画悬浮胶囊、选中态与图标文字。路由切换、过渡动画由
//! `src/app/ui_mobile.rs` 分发。宽屏桌面仍走 `side_nav` 左侧栏。

use eframe::egui::{self, Id, Pos2, Rect, Sense, Ui, Vec2};

use crate::store::models::AvatarPhoto;
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::page_swipe::{
    decide_axis, drag_progress, ease_out_quint, fling_direction, release_commits, settle_seconds,
    Axis, VelocityTracker, REVERSE_RATIO, VERTICAL_SLOP_PX,
};
use crate::ui::components::touch;
use crate::ui::components::widgets;

/// 底部导航栏里的一级页面。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BottomNavRoute {
    Chats,
    Contacts,
    Settings,
    Profile,
}

impl BottomNavRoute {
    /// 从左到右的页面顺序（ViewPager 顺序）。
    pub const ALL: [Self; 4] = [Self::Chats, Self::Contacts, Self::Settings, Self::Profile];

    pub const fn index(self) -> usize {
        match self {
            Self::Chats => 0,
            Self::Contacts => 1,
            Self::Settings => 2,
            Self::Profile => 3,
        }
    }

    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Chats),
            1 => Some(Self::Contacts),
            2 => Some(Self::Settings),
            3 => Some(Self::Profile),
            _ => None,
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Chats => crate::i18n::tr("FilterChats", "聊天"),
            Self::Contacts => crate::i18n::tr("Contacts", "联系人"),
            Self::Settings => crate::i18n::tr("Settings", "设置"),
            Self::Profile => crate::i18n::tr("UserColorTabProfile", "个人资料"),
        }
    }
}

/// 导航胶囊的视觉高度（不含底部手势区与上下间距）。
pub const BAR_H: f32 = 60.0;
/// 胶囊上方的留白。
const TOP_GAP: f32 = 5.0;
/// 胶囊与系统手势区之间的留白。
const BOTTOM_GAP: f32 = 6.0;
/// 单项选中底胶囊的内缩。
const ITEM_INSET: f32 = 4.0;
/// 图标边长。
const ICON: f32 = 24.0;
/// 标签字号。
const LABEL_SIZE: f32 = 12.0;
/// 页面滚动内容末尾需要额外让出的高度（不含系统手势区），防止最后一行被胶囊盖住。
pub const SCROLL_CLEARANCE: f32 = TOP_GAP + BAR_H + BOTTOM_GAP;
/// 底部渐隐带向胶囊上方多延伸的高度，让内容淡出更自然（与顶部栏短尾同一尺度）。
pub const FADE_EXTRA: f32 = 28.0;

/// 胶囊左右离屏幕边缘的间距：按屏宽约 8.5% 收，手机竖屏上观感是浮在中间的胶囊。
fn side_gap(strip_width: f32) -> f32 {
    (strip_width * 0.085).clamp(16.0, 40.0)
}

/// 底部导航渲染所需的只读快照。
pub struct BottomNavData<'a> {
    pub active: BottomNavRoute,
    pub profile_name: &'a str,
    pub profile_accent: u8,
    pub profile_photo: Option<&'a AvatarPhoto>,
}

/// 底部导航产生的动作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BottomNavAction {
    Navigate(BottomNavRoute),
    /// 触摸长按「个人资料」项：打开账号切换浮层（不切换页面）。
    OpenAccountMenu,
}

/// 长按已经消费了本次按压时置位；松手帧即使 egui 仍判成 click，也不能再 Navigate。
fn profile_long_press_guard_id() -> Id {
    Id::unique("mobile_bottom_nav_profile_long_press_guard")
}

/// 一帧的底部导航几何（测试与绘制共用）。
#[derive(Clone, Debug)]
pub struct BottomNavLayout {
    pub bar: Rect,
    pub items: [Rect; 4],
    pub panel_height: f32,
}

/// 计算底部导航的面板高度与各热区。`safe_bottom` 是仍贴在屏幕底边的手势区高度；
/// 键盘 / 表情抽屉已把内容抬起时传 0（见 `ui::bottom_safe_inset`）。
pub fn layout(strip: Rect, safe_bottom: f32) -> BottomNavLayout {
    let safe_bottom = if safe_bottom.is_finite() {
        safe_bottom.max(0.0)
    } else {
        0.0
    };
    let panel_height = TOP_GAP + BAR_H + BOTTOM_GAP + safe_bottom;
    let gap = side_gap(strip.width());
    let bar = Rect::from_min_size(
        Pos2::new(strip.left() + gap, strip.top() + TOP_GAP),
        Vec2::new((strip.width() - gap * 2.0).max(1.0), BAR_H),
    );
    let item_w = bar.width() / 4.0;
    let items = std::array::from_fn(|i| {
        Rect::from_min_size(
            Pos2::new(bar.left() + i as f32 * item_w, bar.top()),
            Vec2::new(item_w, bar.height()),
        )
    });
    BottomNavLayout {
        bar,
        items,
        panel_height,
    }
}

/// 底部导航组件（跨帧状态由 egui 动画记忆保存，无需本地字段）。
#[derive(Default)]
pub struct BottomNavUi;

/// 在底部导航浮层子 UI 内画悬浮胶囊。调用方负责裁剪到屏幕底部条带、并在页面
/// 内容之后绘制（导航压在内容 / 渐隐带之上）。
pub fn show(
    ui: &mut Ui,
    _state: &mut BottomNavUi,
    data: &BottomNavData<'_>,
    layout: &BottomNavLayout,
) -> Vec<BottomNavAction> {
    let mut actions = Vec::new();
    let bar = layout.bar;
    let ctx = ui.ctx();
    let guard_id = profile_long_press_guard_id();
    // 新的一次按下重新开始记账；上一次长按留下的抑制标记不能误伤这次点击。
    if ctx.input(|input| input.pointer.any_pressed()) {
        ctx.data_mut(|data| data.insert_temp(guard_id, false));
    }
    let pointer_released = ctx.input(|input| input.pointer.any_released());

    // 悬浮胶囊：底影 + 乳白玻璃面（深色主题走主题面）。
    let radius = bar.height() * 0.5;
    widgets::hover_shadow(ui, bar.translate(Vec2::new(0.0, 2.0)), radius);
    ui.painter()
        .rect_filled(bar, radius, theme::glass_surface());

    // 选中项背景胶囊在 tab 之间平滑滑动。
    let target = data.active.index() as f32;
    let indicator =
        ui.ctx()
            .animate_value_with_time(Id::unique("mobile_bottom_nav_indicator"), target, 0.24);
    if (indicator - target).abs() > 0.001 {
        ui.ctx().request_repaint();
    }
    let item_w = layout.items[0].width();
    let slide = indicator.clamp(0.0, 3.0) * item_w;
    let indicator_rect = Rect::from_min_size(
        Pos2::new(bar.left() + slide, bar.top()) + Vec2::splat(ITEM_INSET),
        Vec2::new(
            (item_w - ITEM_INSET * 2.0).max(1.0),
            (bar.height() - ITEM_INSET * 2.0).max(1.0),
        ),
    );
    ui.painter().rect_filled(
        indicator_rect,
        (indicator_rect.height() * 0.5).max(0.0),
        theme::brand_soft(),
    );

    for (i, route) in BottomNavRoute::ALL.iter().copied().enumerate() {
        let item = layout.items[i];
        let id = ui.scope_id().with(("mobile_bottom_nav_item", i));
        let resp = ui.interact(item, id, Sense::click());
        let mut suppress_click = false;
        if route == BottomNavRoute::Profile {
            if touch::long_press(ctx, &resp).is_some() {
                // 同一次按压已经变成「打开账号切换」：置位抑制，避免松手时再 Navigate。
                suppress_click = true;
                ctx.data_mut(|data| data.insert_temp(guard_id, true));
                actions.push(BottomNavAction::OpenAccountMenu);
            } else {
                suppress_click = ctx.data(|data| data.get_temp::<bool>(guard_id).unwrap_or(false));
            }
        }
        let active = route == data.active;
        if resp.hovered() && !active {
            ui.painter().rect_filled(
                item.shrink2(Vec2::splat(ITEM_INSET)),
                (item.height() * 0.5 - ITEM_INSET).max(0.0),
                theme::brand_softer(),
            );
        }
        let tint = if active {
            theme::brand()
        } else {
            theme::text_primary()
        };
        let icon_center = Pos2::new(item.center().x, item.top() + 20.0);
        if route == BottomNavRoute::Profile {
            let avatar = Rect::from_center_size(icon_center, Vec2::splat(ICON + 1.0));
            avatars::paint(
                ui,
                avatar,
                data.profile_name,
                data.profile_accent,
                data.profile_photo,
                100,
                false,
                Priority::Low,
            );
        } else {
            let icon = match route {
                BottomNavRoute::Chats => Icon::Chat,
                BottomNavRoute::Contacts => Icon::Contacts,
                BottomNavRoute::Settings => Icon::Settings,
                BottomNavRoute::Profile => unreachable!(),
            };
            icons::paint(
                ui,
                icon,
                Rect::from_center_size(icon_center, Vec2::splat(ICON)),
                tint,
            );
        }
        let label = route.label();
        // 标签用常规字重，选中态只靠主题色区分，避免整条导航看起来又粗又重。
        let galley =
            ui.painter()
                .layout_no_wrap(label, egui::FontId::proportional(LABEL_SIZE), tint);
        ui.painter().galley(
            Pos2::new(item.center().x - galley.size().x * 0.5, item.top() + 35.0),
            galley,
            tint,
        );
        if resp.clicked() && !active && !suppress_click {
            actions.push(BottomNavAction::Navigate(route));
        }
    }
    // 松手帧已经按抑制标记判断过点击，标记到此为止；下一次按下会再次清零。
    if pointer_released && ctx.data(|data| data.get_temp::<bool>(guard_id).unwrap_or(false)) {
        ctx.data_mut(|data| data.insert_temp(guard_id, false));
    }
    actions
}

// ── 整页左右滑动 ────────────────────────────────────────────

/// 当前整页滑动的进度：`from` 滑出、`to` 滑入，progress 0..=1。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageSlide {
    pub from: BottomNavRoute,
    pub to: BottomNavRoute,
    pub progress: f32,
}

impl PageSlide {
    /// 方向：+1 = 去右边的 tab（下一页从右侧进入），-1 = 去左边的 tab。
    pub fn dir(self) -> f32 {
        if self.to.index() >= self.from.index() {
            1.0
        } else {
            -1.0
        }
    }

    /// 指定页面在滑动中的横向偏移（逻辑点）；不在本次过渡里返回 None。
    pub fn offset_for(self, route: BottomNavRoute, width: f32) -> Option<f32> {
        if route == self.from {
            Some(-self.dir() * self.progress * width)
        } else if route == self.to {
            Some(self.dir() * (1.0 - self.progress) * width)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct PagerTouch {
    id: egui::TouchId,
    start: Pos2,
    started_at: f64,
    axis: Axis,
    ignored: bool,
    from: BottomNavRoute,
    target: BottomNavRoute,
    t: f32,
    dir: f32,
}

#[derive(Clone, Copy, Debug)]
struct PagerAnim {
    from: BottomNavRoute,
    to: BottomNavRoute,
    start_t: f32,
    end_t: f32,
    t: f32,
    start_time: f64,
    duration: f32,
}

/// 触屏左右滑动切整页的运行时状态。
#[derive(Default)]
pub struct MobilePager {
    touch: Option<PagerTouch>,
    anim: Option<PagerAnim>,
    velocity: VelocityTracker,
}

const TAP_SECONDS: f32 = 0.28;

impl MobilePager {
    /// 读取本帧触摸事件并推进收尾动画；返回松手后真正切到的目标页。
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        page_rect: Rect,
        active: BottomNavRoute,
    ) -> Option<BottomNavRoute> {
        self.update_with_nested(ctx, page_rect, active, None)
    }

    /// 带一层嵌套横向翻页的更新：`chat_folders = Some((active, count))` 表示当前
    /// 停在对话列表且列表内有多个分组页。此时候选手势优先交给对话列表切分组：
    /// 只有已经在最后一个分组页、继续向左滑（去往联系人）才允许整页导航切走；
    /// 非最后一页的左右滑 / 最后一页的右滑都不驱动整页翻页。
    pub fn update_with_nested(
        &mut self,
        ctx: &egui::Context,
        page_rect: Rect,
        active: BottomNavRoute,
        chat_folders: Option<(usize, usize)>,
    ) -> Option<BottomNavRoute> {
        let now = ctx.input(|i| i.time);
        self.advance_anim(now);
        let mut commit = None;
        ctx.input(|input| {
            for event in &input.events {
                let egui::Event::Touch { id, phase, pos, .. } = event else {
                    continue;
                };
                match phase {
                    egui::TouchPhase::Start => {
                        if self.touch.is_none() && page_rect.contains(*pos) {
                            self.anim = None;
                            // 速度窗口从按下这一刻重新开始，上一段手势的采样不能混进来。
                            self.velocity.reset(now, *pos);
                            self.touch = Some(PagerTouch {
                                id: *id,
                                start: *pos,
                                started_at: now,
                                axis: Axis::Undecided,
                                ignored: false,
                                from: active,
                                target: active,
                                t: 0.0,
                                dir: 0.0,
                            });
                        }
                    }
                    egui::TouchPhase::Move => {
                        if self.touch.is_some_and(|t| t.id == *id) {
                            self.velocity.add(now, *pos);
                            self.move_touch(*id, *pos, page_rect.width(), chat_folders);
                        }
                    }
                    egui::TouchPhase::End | egui::TouchPhase::Cancel => {
                        if let Some(target) =
                            self.end_touch(*id, *phase, *pos, now, page_rect.width(), chat_folders)
                        {
                            commit = Some(target);
                        }
                    }
                }
            }
        });
        if self.anim.is_some() || self.is_dragging() {
            ctx.request_repaint();
        }
        commit
    }

    fn move_touch(
        &mut self,
        id: egui::TouchId,
        pos: Pos2,
        width: f32,
        chat_folders: Option<(usize, usize)>,
    ) {
        let Some(touch) = &mut self.touch else {
            return;
        };
        if touch.id != id {
            return;
        }
        let dx = pos.x - touch.start.x;
        let dy = pos.y - touch.start.y;
        match touch.axis {
            Axis::Vertical => return,
            Axis::Horizontal => {
                // 明显改走纵向：交还页面滚动，取消本次翻页。
                if dy.abs() >= VERTICAL_SLOP_PX && dy.abs() >= dx.abs() * REVERSE_RATIO {
                    touch.axis = Axis::Vertical;
                    touch.target = touch.from;
                    touch.t = 0.0;
                    touch.dir = 0.0;
                    return;
                }
            }
            Axis::Undecided => {
                let Some(axis) = decide_axis(dx, dy) else {
                    return;
                };
                touch.axis = axis;
                if axis == Axis::Vertical {
                    return;
                }
            }
        }
        if !nested_allows_page_switch(chat_folders, dx) {
            // 这次手势属于对话列表内部的分组翻页（或已在边界无页可去）：
            // 锁成忽略态，不拖整页，也不在松手时切底部导航。
            touch.ignored = true;
            touch.axis = Axis::Vertical;
            touch.target = touch.from;
            touch.t = 0.0;
            touch.dir = 0.0;
            return;
        }
        let from = touch.from.index() as i32;
        let target_index = if dx < 0.0 {
            (from + 1).min(3)
        } else if dx > 0.0 {
            (from - 1).max(0)
        } else {
            from
        };
        touch.target = BottomNavRoute::from_index(target_index as usize).unwrap_or(touch.from);
        touch.dir = dx.signum();
        touch.t = if touch.target == touch.from {
            0.0
        } else {
            drag_progress(dx, width)
        };
    }

    fn end_touch(
        &mut self,
        id: egui::TouchId,
        phase: egui::TouchPhase,
        pos: Pos2,
        now: f64,
        width: f32,
        chat_folders: Option<(usize, usize)>,
    ) -> Option<BottomNavRoute> {
        let touch = self.touch?;
        if touch.id != id {
            return None;
        }
        let is_end = phase == egui::TouchPhase::End;
        if is_end {
            // 松手位置也要算进速度窗口，否则最后一帧的移动会丢。
            self.velocity.add(now, pos);
        }
        let velocity = if is_end && now > touch.started_at {
            self.velocity.velocity()
        } else {
            Vec2::ZERO
        };
        self.velocity.clear();
        self.touch = None;
        if touch.ignored {
            return None;
        }
        match touch.axis {
            Axis::Horizontal => {
                if touch.dir == 0.0 {
                    return None;
                }
                let commit = is_end
                    && touch.target != touch.from
                    && release_commits(touch.t, touch.dir, velocity);
                if commit {
                    let remaining_px = (1.0 - touch.t) * width;
                    let duration = settle_seconds(remaining_px, width, velocity.x);
                    self.start_slide(touch.from, touch.target, touch.t, 1.0, now, duration);
                    Some(touch.target)
                } else {
                    if touch.t > 0.0 {
                        let remaining_px = touch.t * width;
                        let duration = settle_seconds(remaining_px, width, velocity.x);
                        self.start_slide(touch.from, touch.target, touch.t, 0.0, now, duration);
                    }
                    None
                }
            }
            Axis::Undecided => {
                // 还没判成横向就松手：纯速度的快速轻扫，方向上确实有目标页才提交。
                if !is_end {
                    return None;
                }
                let dir = fling_direction(velocity)?;
                if !nested_allows_page_switch(chat_folders, dir) {
                    return None;
                }
                let from = touch.from.index() as i32;
                let target_index = if dir < 0.0 {
                    (from + 1).min(3)
                } else {
                    (from - 1).max(0)
                };
                let target = BottomNavRoute::from_index(target_index as usize)?;
                if target == touch.from {
                    return None;
                }
                let duration = settle_seconds(width, width, velocity.x);
                self.start_slide(touch.from, target, 0.0, 1.0, now, duration);
                Some(target)
            }
            Axis::Vertical => None,
        }
    }

    /// 点击底部导航切换：整页从旧页平滑滑到新页。
    pub fn animate_to(&mut self, from: BottomNavRoute, to: BottomNavRoute, now: f64) {
        if from == to {
            return;
        }
        self.touch = None;
        self.velocity.clear();
        let distance = from.index().abs_diff(to.index()) as f32;
        let duration = (TAP_SECONDS + 0.04 * (distance - 1.0).max(0.0)).min(0.42);
        self.start_slide(from, to, 0.0, 1.0, now, duration);
    }

    pub fn page_slide(&self) -> Option<PageSlide> {
        let (from, to, t) = if let Some(touch) = &self.touch {
            if touch.axis.is_horizontal() {
                (touch.from, touch.target, touch.t)
            } else {
                return None;
            }
        } else if let Some(anim) = &self.anim {
            (anim.from, anim.to, anim.t)
        } else {
            return None;
        };
        if from == to || t <= 0.001 {
            return None;
        }
        Some(PageSlide {
            from,
            to,
            progress: t.clamp(0.0, 1.0),
        })
    }

    pub fn is_dragging(&self) -> bool {
        self.touch.as_ref().is_some_and(|t| t.axis.is_horizontal())
    }

    pub fn is_animating(&self) -> bool {
        self.anim.is_some() || self.is_dragging()
    }

    /// 触摸拖动过程中，已经锁定的目标页（用于提前准备目标页数据，如个人资料）。
    pub fn drag_target(&self) -> Option<BottomNavRoute> {
        self.touch
            .as_ref()
            .filter(|t| t.axis.is_horizontal() && t.target != t.from)
            .map(|t| t.target)
    }

    pub fn clear(&mut self) {
        self.touch = None;
        self.anim = None;
        self.velocity.clear();
    }

    fn start_slide(
        &mut self,
        from: BottomNavRoute,
        to: BottomNavRoute,
        start_t: f32,
        end_t: f32,
        now: f64,
        duration: f32,
    ) {
        self.anim = Some(PagerAnim {
            from,
            to,
            start_t,
            end_t,
            t: start_t,
            start_time: now,
            duration,
        });
    }

    fn advance_anim(&mut self, now: f64) {
        let Some(anim) = &mut self.anim else {
            return;
        };
        let p = (((now - anim.start_time) as f32) / anim.duration).clamp(0.0, 1.0);
        anim.t = anim.start_t + (anim.end_t - anim.start_t) * ease_out_quint(p);
        if p >= 1.0 {
            self.anim = None;
        }
    }
}

/// 嵌套横向翻页时，整页导航是否允许跟随本次横向手势 `dx`。
///
/// 对话列表有多个分组页时：
/// - 非最后一页：本次手势全部留给列表切分组（左右滑都不能切导航）；
/// - 最后一页：只有向左滑（去往后面的联系人页）才切导航，右滑仍回上一个分组。
/// 没有嵌套页 / 只有单个分组时返回 true，保留原有整页滑动。
fn nested_allows_page_switch(chat_folders: Option<(usize, usize)>, dx: f32) -> bool {
    let Some((active, count)) = chat_folders else {
        return true;
    };
    if count <= 1 {
        return true;
    }
    active >= count.saturating_sub(1) && dx < 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(phase: egui::TouchPhase, pos: Pos2) -> egui::Event {
        egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(7),
            phase,
            pos,
            force: None,
        }
    }

    fn page_rect() -> Rect {
        Rect::from_min_max(Pos2::ZERO, Pos2::new(390.0, 700.0))
    }

    fn pager_step(
        ctx: &egui::Context,
        pager: &mut MobilePager,
        active: BottomNavRoute,
        events: Vec<egui::Event>,
        time: f64,
    ) -> Option<BottomNavRoute> {
        pager_step_with(ctx, pager, active, None, events, time)
    }

    fn pager_step_with(
        ctx: &egui::Context,
        pager: &mut MobilePager,
        active: BottomNavRoute,
        chat_folders: Option<(usize, usize)>,
        events: Vec<egui::Event>,
        time: f64,
    ) -> Option<BottomNavRoute> {
        let mut commit = None;
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(390.0, 800.0))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |_| {
                commit = pager.update_with_nested(ctx, page_rect(), active, chat_folders);
            },
        );
        out.textures_delta.clear();
        commit
    }

    #[test]
    fn layout_keeps_four_equal_items_inside_the_capsule() {
        let strip = Rect::from_min_size(Pos2::ZERO, Vec2::new(390.0, 82.0));
        let layout = layout(strip, 0.0);
        assert!((layout.bar.left() - side_gap(390.0)).abs() < 0.01);
        assert!((layout.bar.width() - (390.0 - side_gap(390.0) * 2.0)).abs() < 0.01);
        assert!((layout.bar.height() - BAR_H).abs() < 0.01);
        assert_eq!(layout.items.len(), 4);
        for (i, item) in layout.items.iter().enumerate() {
            assert!((item.width() - layout.bar.width() / 4.0).abs() < 0.01);
            assert!(item.left() >= layout.bar.left() - 0.01);
            assert!(item.right() <= layout.bar.right() + 0.01);
            assert!((item.top() - layout.bar.top()).abs() < 0.01);
            assert!((item.bottom() - layout.bar.bottom()).abs() < 0.01);
            if i > 0 {
                assert!((item.left() - layout.items[i - 1].right()).abs() < 0.01);
            }
        }
    }

    #[test]
    fn layout_reserves_the_gesture_inset_below_the_capsule() {
        let panel_height = TOP_GAP + BAR_H + BOTTOM_GAP + 24.0;
        let strip = Rect::from_min_size(Pos2::ZERO, Vec2::new(390.0, panel_height));
        let layout = layout(strip, 24.0);
        assert!((layout.panel_height - panel_height).abs() < 0.01);
        assert!((layout.bar.bottom() + BOTTOM_GAP + 24.0 - strip.bottom()).abs() < 0.01);
    }

    #[test]
    fn bottom_nav_emits_navigation_for_other_tabs() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(390.0, 800.0));
        let data = BottomNavData {
            active: BottomNavRoute::Chats,
            profile_name: "XiaoQvan",
            profile_accent: 5,
            profile_photo: None,
        };
        let strip = Rect::from_min_size(
            Pos2::new(0.0, screen.bottom() - (TOP_GAP + BAR_H + BOTTOM_GAP)),
            Vec2::new(390.0, TOP_GAP + BAR_H + BOTTOM_GAP),
        );
        let layout = self::layout(strip, 0.0);
        let mut state = BottomNavUi;
        let mut actions = Vec::new();
        let mut run = |events: Vec<egui::Event>, actions: &mut Vec<BottomNavAction>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt("mobile_bottom_nav_overlay")
                            .max_rect(strip),
                    );
                    actions.extend(show(&mut child, &mut state, &data, &layout));
                },
            );
            out.textures_delta.clear();
        };
        // 先跑两帧建立命中区，再点「设置」。
        for _ in 0..2 {
            run(Vec::new(), &mut Vec::new());
        }
        let pos = layout.items[2].center();
        for _ in 0..2 {
            run(vec![egui::Event::PointerMoved(pos)], &mut Vec::new());
        }
        for pressed in [true, false] {
            run(
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
                &mut actions,
            );
        }
        assert!(
            actions.contains(&BottomNavAction::Navigate(BottomNavRoute::Settings)),
            "点设置应发出导航动作：{actions:?}"
        );
    }

    fn nav_screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(390.0, 800.0))
    }

    fn nav_strip(screen: Rect) -> Rect {
        Rect::from_min_size(
            Pos2::new(
                screen.left(),
                screen.bottom() - (TOP_GAP + BAR_H + BOTTOM_GAP),
            ),
            Vec2::new(screen.width(), TOP_GAP + BAR_H + BOTTOM_GAP),
        )
    }

    fn nav_data(active: BottomNavRoute) -> BottomNavData<'static> {
        BottomNavData {
            active,
            profile_name: "XiaoQvan",
            profile_accent: 5,
            profile_photo: None,
        }
    }

    fn run_nav_frame(
        ctx: &egui::Context,
        state: &mut BottomNavUi,
        data: &BottomNavData<'_>,
        layout: &BottomNavLayout,
        screen: Rect,
        time: f64,
        events: Vec<egui::Event>,
    ) -> Vec<BottomNavAction> {
        let strip = nav_strip(screen);
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("mobile_bottom_nav_overlay")
                        .max_rect(strip),
                );
                actions.extend(show(&mut child, state, data, layout));
            },
        );
        out.textures_delta.clear();
        actions
    }

    fn touch_events(at: Pos2, pressed: bool) -> Vec<egui::Event> {
        let phase = if pressed {
            egui::TouchPhase::Start
        } else {
            egui::TouchPhase::End
        };
        let mut events = vec![
            egui::Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: egui::TouchId(0),
                phase,
                pos: at,
                force: None,
            },
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        if pressed {
            events.insert(1, egui::Event::PointerMoved(at));
        } else {
            events.push(egui::Event::PointerGone);
        }
        events
    }

    #[test]
    fn long_press_profile_opens_account_menu_without_navigating() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let screen = nav_screen();
        let layout = self::layout(nav_strip(screen), 0.0);
        let data = nav_data(BottomNavRoute::Chats);
        let mut state = BottomNavUi;
        let pos = layout.items[3].center();

        // 先注册一帧控件矩形（egui 的命中测试用上一帧的控件）。
        let mut seen = run_nav_frame(
            &ctx,
            &mut state,
            &data,
            &layout,
            screen,
            0.0,
            vec![egui::Event::PointerMoved(pos)],
        );
        seen.extend(run_nav_frame(
            &ctx,
            &mut state,
            &data,
            &layout,
            screen,
            0.01,
            touch_events(pos, true),
        ));
        for time in [0.2, 0.4, 0.55] {
            seen.extend(run_nav_frame(
                &ctx,
                &mut state,
                &data,
                &layout,
                screen,
                time,
                Vec::new(),
            ));
        }
        assert!(seen.is_empty(), "未到阈值前不应有动作：{seen:?}");

        // 0.82s：越过 egui 点击窗口，长按成立 —— 只发 OpenAccountMenu。
        let at_fire = run_nav_frame(&ctx, &mut state, &data, &layout, screen, 0.82, Vec::new());
        assert_eq!(at_fire, vec![BottomNavAction::OpenAccountMenu]);
        // 松手帧：同一次按压已被长按消费，不能再 Navigate，也不能重复打开。
        let on_release = run_nav_frame(
            &ctx,
            &mut state,
            &data,
            &layout,
            screen,
            0.9,
            touch_events(pos, false),
        );
        assert!(
            on_release.is_empty(),
            "长按松手不应 Navigate：{on_release:?}"
        );
        seen.extend(at_fire);
        assert!(
            !seen.contains(&BottomNavAction::Navigate(BottomNavRoute::Profile)),
            "长按不能顺带切页：{seen:?}"
        );

        // 同一控件上的短按仍是普通点击：Navigate(Profile)，不打开账号菜单。
        let mut tap = run_nav_frame(
            &ctx,
            &mut state,
            &data,
            &layout,
            screen,
            1.2,
            vec![egui::Event::PointerMoved(pos)],
        );
        tap.extend(run_nav_frame(
            &ctx,
            &mut state,
            &data,
            &layout,
            screen,
            1.22,
            touch_events(pos, true),
        ));
        tap.extend(run_nav_frame(
            &ctx,
            &mut state,
            &data,
            &layout,
            screen,
            1.32,
            touch_events(pos, false),
        ));
        assert!(
            tap.contains(&BottomNavAction::Navigate(BottomNavRoute::Profile)),
            "短按个人资料应 Navigate：{tap:?}"
        );
        assert!(
            !tap.contains(&BottomNavAction::OpenAccountMenu),
            "短按不应打开账号菜单：{tap:?}"
        );
    }

    #[test]
    fn long_press_profile_opens_switcher_when_profile_is_already_active() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let screen = nav_screen();
        let layout = self::layout(nav_strip(screen), 0.0);
        let data = nav_data(BottomNavRoute::Profile);
        let mut state = BottomNavUi;
        let pos = layout.items[3].center();

        run_nav_frame(
            &ctx,
            &mut state,
            &data,
            &layout,
            screen,
            0.0,
            vec![egui::Event::PointerMoved(pos)],
        );
        run_nav_frame(
            &ctx,
            &mut state,
            &data,
            &layout,
            screen,
            0.01,
            touch_events(pos, true),
        );
        for time in [0.3, 0.55] {
            assert!(
                run_nav_frame(&ctx, &mut state, &data, &layout, screen, time, Vec::new())
                    .is_empty()
            );
        }
        let fired = run_nav_frame(&ctx, &mut state, &data, &layout, screen, 0.82, Vec::new());
        assert_eq!(fired, vec![BottomNavAction::OpenAccountMenu]);
        assert!(run_nav_frame(
            &ctx,
            &mut state,
            &data,
            &layout,
            screen,
            0.9,
            touch_events(pos, false)
        )
        .is_empty());
    }

    #[test]
    fn mouse_click_profile_still_navigates_and_mouse_hold_never_opens_switcher() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let screen = nav_screen();
        let layout = self::layout(nav_strip(screen), 0.0);
        let data = nav_data(BottomNavRoute::Chats);
        let mut state = BottomNavUi;
        let pos = layout.items[3].center();

        // 鼠标：先移入、按住 0.75s 再松开 —— 仍是左键点击 → Navigate，绝不打开账号菜单。
        let mut seen = run_nav_frame(
            &ctx,
            &mut state,
            &data,
            &layout,
            screen,
            0.0,
            vec![egui::Event::PointerMoved(pos)],
        );
        seen.extend(run_nav_frame(
            &ctx,
            &mut state,
            &data,
            &layout,
            screen,
            0.05,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        ));
        for time in [0.3, 0.6, 0.75] {
            let during = run_nav_frame(&ctx, &mut state, &data, &layout, screen, time, Vec::new());
            assert!(
                !during.contains(&BottomNavAction::OpenAccountMenu),
                "鼠标按住不是触摸长按：{during:?}"
            );
            seen.extend(during);
        }
        let released = run_nav_frame(
            &ctx,
            &mut state,
            &data,
            &layout,
            screen,
            0.78,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        seen.extend(released);
        assert!(
            seen.contains(&BottomNavAction::Navigate(BottomNavRoute::Profile)),
            "鼠标左键仍应切到个人资料：{seen:?}"
        );
        assert!(
            !seen.contains(&BottomNavAction::OpenAccountMenu),
            "鼠标左键不能打开账号切换：{seen:?}"
        );
    }

    #[test]
    fn swipe_left_commits_next_page_and_swipe_right_goes_back() {
        let ctx = egui::Context::default();
        let mut pager = MobilePager::default();

        // 左滑 180pt：扣掉 19pt 起判后走 161/390 ≈ 0.413 页，越过 1/3 提交线。
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Start, Pos2::new(260.0, 320.0))],
            0.10,
        );
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Move, Pos2::new(80.0, 322.0))],
            0.12,
        );
        assert!(pager.is_dragging(), "横向手势应进入翻页拖动");
        assert_eq!(pager.drag_target(), Some(BottomNavRoute::Contacts));
        let slide = pager.page_slide().expect("拖动中应有进度");
        assert!(
            (slide.progress - 161.0 / 390.0).abs() < 0.005,
            "1:1 跟手：180pt 位移（扣 19pt 起判）在 390pt 页宽上是 0.413，实际 {}",
            slide.progress
        );
        let result = pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::End, Pos2::new(80.0, 322.0))],
            0.14,
        );
        assert_eq!(result, Some(BottomNavRoute::Contacts));
        assert!(pager.is_animating(), "松手后补完滑动动画");
        let slide = pager.page_slide().expect("松手后有过渡进度");
        assert_eq!(slide.from, BottomNavRoute::Chats);
        assert_eq!(slide.to, BottomNavRoute::Contacts);
        assert!((slide.progress - 161.0 / 390.0).abs() < 0.005);

        // 从联系人向上滑回聊天：右滑应回到上一页。
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Contacts,
            vec![touch(egui::TouchPhase::Start, Pos2::new(80.0, 320.0))],
            0.50,
        );
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Contacts,
            vec![touch(egui::TouchPhase::Move, Pos2::new(270.0, 322.0))],
            0.52,
        );
        let back = pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Contacts,
            vec![touch(egui::TouchPhase::End, Pos2::new(270.0, 322.0))],
            0.54,
        );
        assert_eq!(back, Some(BottomNavRoute::Chats));
        let slide = pager.page_slide().expect("回滑也有过渡");
        assert_eq!(
            (slide.from, slide.to),
            (BottomNavRoute::Contacts, BottomNavRoute::Chats)
        );
        assert_eq!(slide.dir(), -1.0);
    }

    #[test]
    fn drag_progress_follows_the_finger_one_to_one() {
        let ctx = egui::Context::default();
        let mut pager = MobilePager::default();
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Start, Pos2::new(330.0, 320.0))],
            0.10,
        );
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Move, Pos2::new(116.0, 322.0))],
            0.12,
        );
        assert!(pager.is_dragging());
        assert_eq!(pager.drag_target(), Some(BottomNavRoute::Contacts));
        let slide = pager.page_slide().expect("拖动中应有进度");
        // 390pt 页宽、dx=-214（19pt 起判 + 195pt 跟手）：进度恰好半页。
        assert!(
            (slide.progress - 0.5).abs() < 0.005,
            "1:1 跟手应约 0.5，实际 {}",
            slide.progress
        );
        assert!((slide.offset_for(BottomNavRoute::Chats, 390.0).unwrap() + 195.0).abs() < 0.01);
        assert!((slide.offset_for(BottomNavRoute::Contacts, 390.0).unwrap() - 195.0).abs() < 0.01);
    }

    #[test]
    fn slow_drag_under_one_third_rebounds() {
        let ctx = egui::Context::default();
        let mut pager = MobilePager::default();
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Start, Pos2::new(300.0, 320.0))],
            1.00,
        );
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Move, Pos2::new(240.0, 321.0))],
            1.10,
        );
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Move, Pos2::new(180.0, 321.0))],
            1.20,
        );
        let slide = pager.page_slide().expect("慢拖中应有进度");
        assert!(
            slide.progress < 1.0 / 3.0,
            "慢拖 120pt 只走 101/390≈0.259 页，实际 {}",
            slide.progress
        );
        let commit = pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::End, Pos2::new(180.0, 321.0))],
            1.30,
        );
        assert_eq!(commit, None, "不足 1/3 且速度慢：不切页");
        assert!(pager.is_animating(), "松手后应回弹");
        let slide = pager.page_slide().expect("回弹动画");
        assert_eq!(slide.to, BottomNavRoute::Contacts);
        assert!(
            (slide.progress - 101.0 / 390.0).abs() < 0.005,
            "回弹从当前进度往回走，实际 {}",
            slide.progress
        );
        // 走完收尾时长（上限 600ms）后动画必须结束，不再拖住整页。
        pager_step(&ctx, &mut pager, BottomNavRoute::Chats, Vec::new(), 1.95);
        assert!(!pager.is_animating(), "回弹动画应已结束");
        assert!(pager.page_slide().is_none());
    }

    #[test]
    fn fast_flick_without_drag_commits_in_fling_direction() {
        let ctx = egui::Context::default();
        let mut pager = MobilePager::default();
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Start, Pos2::new(300.0, 320.0))],
            2.00,
        );
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Move, Pos2::new(285.0, 322.0))],
            2.01,
        );
        assert!(!pager.is_dragging(), "dx=-15 还没到 19pt 横向起判");
        let commit = pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::End, Pos2::new(250.0, 322.0))],
            2.02,
        );
        assert_eq!(
            commit,
            Some(BottomNavRoute::Contacts),
            "未判横向的快速轻扫直接提交"
        );
        assert!(pager.is_animating());
        pager_step(&ctx, &mut pager, BottomNavRoute::Chats, Vec::new(), 2.05);
        let slide = pager.page_slide().expect("轻扫提交后应出现收尾进度");
        assert_eq!(
            (slide.from, slide.to),
            (BottomNavRoute::Chats, BottomNavRoute::Contacts)
        );
        assert!(slide.progress > 0.0);
    }

    #[test]
    fn fast_flick_after_short_drag_commits() {
        let ctx = egui::Context::default();
        let mut pager = MobilePager::default();
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Start, Pos2::new(300.0, 320.0))],
            3.00,
        );
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Move, Pos2::new(250.0, 321.0))],
            3.02,
        );
        let slide = pager.page_slide().expect("短拖应有进度");
        assert!(
            slide.progress < 1.0 / 3.0,
            "dx=-50 只走 31/390≈0.079 页，实际 {}",
            slide.progress
        );
        let commit = pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::End, Pos2::new(220.0, 321.0))],
            3.04,
        );
        assert_eq!(
            commit,
            Some(BottomNavRoute::Contacts),
            "短拖 + 顺方向快速轻扫也提交"
        );
        assert!(pager.is_animating());
    }

    #[test]
    fn holding_still_before_release_rebounds() {
        let ctx = egui::Context::default();
        let mut pager = MobilePager::default();
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Start, Pos2::new(300.0, 320.0))],
            4.00,
        );
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Move, Pos2::new(200.0, 321.0))],
            4.05,
        );
        let slide = pager.page_slide().expect("拖动中应有进度");
        assert!(slide.progress < 1.0 / 3.0);
        let commit = pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::End, Pos2::new(200.0, 321.0))],
            4.45,
        );
        assert_eq!(
            commit, None,
            "停住 400ms 再松手，速度窗口归零、不足 1/3 应回弹"
        );
        assert!(pager.is_animating());
        let slide = pager.page_slide().expect("回弹动画");
        assert!(slide.progress < 1.0 / 3.0);
    }

    #[test]
    fn boundary_swipes_keep_progress_at_zero() {
        // 第一页（Chats）右滑：没有上一页，不跟手、不提交、不起动画。
        let ctx = egui::Context::default();
        let mut pager = MobilePager::default();
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Start, Pos2::new(60.0, 320.0))],
            5.00,
        );
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Move, Pos2::new(260.0, 322.0))],
            5.22,
        );
        assert!(pager.page_slide().is_none(), "第一页右滑 t 应保持 0");
        assert_eq!(pager.drag_target(), None);
        let commit = pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::End, Pos2::new(260.0, 322.0))],
            5.24,
        );
        assert_eq!(commit, None);
        assert!(!pager.is_animating());

        // 最后一页（Profile）左滑：没有下一页，同样保持 t=0。
        let mut pager = MobilePager::default();
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Profile,
            vec![touch(egui::TouchPhase::Start, Pos2::new(330.0, 320.0))],
            6.00,
        );
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Profile,
            vec![touch(egui::TouchPhase::Move, Pos2::new(130.0, 322.0))],
            6.22,
        );
        assert!(pager.page_slide().is_none(), "最后一页左滑 t 应保持 0");
        assert_eq!(pager.drag_target(), None);
        let commit = pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Profile,
            vec![touch(egui::TouchPhase::End, Pos2::new(130.0, 322.0))],
            6.24,
        );
        assert_eq!(commit, None);
        assert!(!pager.is_animating());

        // 第一页上的快速右扫：方向上没有目标页，也不能凭空起动画。
        let mut pager = MobilePager::default();
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Start, Pos2::new(200.0, 320.0))],
            7.00,
        );
        pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::Move, Pos2::new(215.0, 321.0))],
            7.01,
        );
        let commit = pager_step(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            vec![touch(egui::TouchPhase::End, Pos2::new(250.0, 321.0))],
            7.02,
        );
        assert_eq!(commit, None, "第一页右扫没有目标页");
        assert!(!pager.is_animating());
    }

    #[test]
    fn tapping_a_tab_animates_from_old_to_new_page() {
        let ctx = egui::Context::default();
        let mut pager = MobilePager::default();
        pager.animate_to(BottomNavRoute::Chats, BottomNavRoute::Settings, 0.0);
        let mut out = ctx.run_ui(
            egui::RawInput {
                time: Some(0.14),
                ..Default::default()
            },
            |_| {},
        );
        out.textures_delta.clear();
        let mut commit = None;
        let page = Rect::from_min_size(Pos2::ZERO, Vec2::new(390.0, 700.0));
        let mut out = ctx.run_ui(
            egui::RawInput {
                time: Some(0.14),
                ..Default::default()
            },
            |_| {
                commit = pager.update(&ctx, page, BottomNavRoute::Settings);
            },
        );
        out.textures_delta.clear();
        assert_eq!(commit, None);
        let slide = pager.page_slide().expect("点击后应有滑动");
        assert_eq!(slide.dir(), 1.0);
        let from_x = slide.offset_for(slide.from, 390.0).unwrap();
        let to_x = slide.offset_for(slide.to, 390.0).unwrap();
        assert!(from_x < 0.0 && to_x > 0.0, "旧页向左滑出，新页从右侧滑入");
    }

    fn nested_swipe(
        route: BottomNavRoute,
        dx: f32,
        chat_folders: Option<(usize, usize)>,
    ) -> (bool, Option<BottomNavRoute>, bool) {
        let ctx = egui::Context::default();
        let mut pager = MobilePager::default();
        let start = if dx < 0.0 {
            Pos2::new(330.0, 320.0)
        } else {
            Pos2::new(60.0, 320.0)
        };
        let end = Pos2::new(start.x + dx, 322.0);
        pager_step_with(
            &ctx,
            &mut pager,
            route,
            chat_folders,
            vec![touch(egui::TouchPhase::Start, start)],
            0.10,
        );
        pager_step_with(
            &ctx,
            &mut pager,
            route,
            chat_folders,
            vec![touch(egui::TouchPhase::Move, end)],
            0.12,
        );
        let dragging = pager.is_dragging();
        let commit = pager_step_with(
            &ctx,
            &mut pager,
            route,
            chat_folders,
            vec![touch(egui::TouchPhase::End, end)],
            0.14,
        );
        (dragging, commit, pager.is_animating())
    }

    fn nested_fling(
        dx: f32,
        chat_folders: Option<(usize, usize)>,
    ) -> (Option<BottomNavRoute>, bool) {
        let ctx = egui::Context::default();
        let mut pager = MobilePager::default();
        let start = if dx < 0.0 {
            Pos2::new(300.0, 320.0)
        } else {
            Pos2::new(200.0, 320.0)
        };
        let mid = Pos2::new(start.x + dx * 0.3, 321.0);
        let end = Pos2::new(start.x + dx, 322.0);
        pager_step_with(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            chat_folders,
            vec![touch(egui::TouchPhase::Start, start)],
            0.10,
        );
        pager_step_with(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            chat_folders,
            vec![touch(egui::TouchPhase::Move, mid)],
            0.11,
        );
        assert!(!pager.is_dragging(), "轻扫起手还没到 19pt 横向起判");
        let commit = pager_step_with(
            &ctx,
            &mut pager,
            BottomNavRoute::Chats,
            chat_folders,
            vec![touch(egui::TouchPhase::End, end)],
            0.12,
        );
        (commit, pager.is_animating())
    }

    #[test]
    fn chat_list_non_last_folder_swipes_never_drive_bottom_navigation() {
        for (folders, dx) in [
            (Some((0, 3)), -200.0),
            (Some((0, 3)), 200.0),
            (Some((1, 3)), -200.0),
            (Some((1, 3)), 200.0),
        ] {
            let (dragging, commit, animating) = nested_swipe(BottomNavRoute::Chats, dx, folders);
            assert!(
                !dragging,
                "非最后分组页的横向手势应留给列表分组：{folders:?} dx={dx}"
            );
            assert_eq!(
                commit, None,
                "非最后分组页不能切底部导航：{folders:?} dx={dx}"
            );
            assert!(!animating, "被列表接管时整页导航不能有收尾动画");
        }
    }

    #[test]
    fn chat_list_last_folder_only_swipe_left_switches_to_contacts() {
        // 最后一页（Groups）继续左滑：放行整页导航到联系人。
        let (dragging, commit, animating) =
            nested_swipe(BottomNavRoute::Chats, -200.0, Some((2, 3)));
        assert!(dragging, "最后一页左滑应带动整页导航");
        assert_eq!(commit, Some(BottomNavRoute::Contacts));
        assert!(animating);

        // 最后一页右滑：回上一个分组，整页导航不参与。
        let (dragging, commit, animating) =
            nested_swipe(BottomNavRoute::Chats, 200.0, Some((2, 3)));
        assert!(!dragging);
        assert_eq!(commit, None);
        assert!(!animating);

        // 只有一个分组时没有嵌套页，保持原有左滑切导航。
        let (dragging, commit, animating) =
            nested_swipe(BottomNavRoute::Chats, -200.0, Some((0, 1)));
        assert!(dragging);
        assert_eq!(commit, Some(BottomNavRoute::Contacts));
        assert!(animating);
    }

    #[test]
    fn nested_fling_respects_folder_concession() {
        let (commit, animating) = nested_fling(-60.0, Some((0, 3)));
        assert_eq!(commit, None, "非最后分组页的快速轻扫也要让给分组");
        assert!(!animating);
        let (commit, animating) = nested_fling(-60.0, Some((2, 3)));
        assert_eq!(commit, Some(BottomNavRoute::Contacts));
        assert!(animating);
        let (commit, animating) = nested_fling(60.0, Some((2, 3)));
        assert_eq!(commit, None, "最后一页右扫归分组，不切导航");
        assert!(!animating);
        let (commit, animating) = nested_fling(-60.0, Some((0, 1)));
        assert_eq!(commit, Some(BottomNavRoute::Contacts));
        assert!(animating);
    }

    #[test]
    fn nested_policy_table() {
        assert!(nested_allows_page_switch(None, -100.0));
        assert!(nested_allows_page_switch(None, 100.0));
        assert!(!nested_allows_page_switch(Some((0, 3)), -100.0));
        assert!(!nested_allows_page_switch(Some((0, 3)), 100.0));
        assert!(!nested_allows_page_switch(Some((1, 3)), -100.0));
        assert!(!nested_allows_page_switch(Some((1, 3)), 100.0));
        assert!(nested_allows_page_switch(Some((2, 3)), -100.0));
        assert!(!nested_allows_page_switch(Some((2, 3)), 100.0));
        assert!(!nested_allows_page_switch(Some((2, 3)), 0.0));
        assert!(nested_allows_page_switch(Some((0, 1)), -100.0));
    }
}
