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
    decide_axis, drag_progress, fling_direction, release_commits, settle_seconds, Axis,
    VelocityTracker, REVERSE_RATIO, VERTICAL_SLOP_PX,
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
            Self::Chats => crate::i18n::tr("FilterChats", "FilterChats"),
            Self::Contacts => crate::i18n::tr("Contacts", "AutodownloadContacts"),
            Self::Settings => crate::i18n::tr("Settings", "Settings"),
            Self::Profile => crate::i18n::tr("UserColorTabProfile", "UserColorTabProfile"),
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

/// 按内容区域与底部系统安全区计算导航几何。
///
/// 账户切换浮层需要隐藏底栏，但仍要让「个人资料」胶囊和上方菜单沿用同一组锚点，
/// 因此直接复用这里的几何，不在浮层里另算一套边距。
pub fn layout_for_area(area: Rect, safe_bottom: f32) -> BottomNavLayout {
    let safe_bottom = if safe_bottom.is_finite() {
        safe_bottom.max(0.0)
    } else {
        0.0
    };
    let panel_height = TOP_GAP + BAR_H + BOTTOM_GAP + safe_bottom;
    let strip = Rect::from_min_max(
        Pos2::new(area.left(), area.bottom() - panel_height),
        area.max,
    );
    layout(strip, safe_bottom)
}

/// 「个人资料」项在账号菜单打开时命中底栏原有项矩形，背景沿用选中态的内缩几何。
pub fn profile_highlight_rect(layout: &BottomNavLayout) -> Rect {
    layout.items[BottomNavRoute::Profile.index()].shrink2(Vec2::splat(ITEM_INSET))
}

/// 底栏单项的头像 / 图标与标签排版；普通态和高亮态共用，不能各自另画一套。
fn paint_item_content(
    ui: &mut Ui,
    item: Rect,
    route: BottomNavRoute,
    data: &BottomNavData<'_>,
    tint: egui::Color32,
) {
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
    let galley = ui
        .painter()
        .layout_no_wrap(label, egui::FontId::proportional(LABEL_SIZE), tint);
    ui.painter().galley(
        Pos2::new(item.center().x - galley.size().x * 0.5, item.top() + 35.0),
        galley,
        tint,
    );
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
    let ctx = ui.ctx().clone();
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
            if touch::long_press(&ctx, &resp).is_some() {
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
        paint_item_content(ui, item, route, data, tint);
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

/// 账号菜单打开时，在模糊背景之上重新突出底栏原「个人资料」项。
///
/// 不新建横向胶囊：背景沿用选中项的内缩矩形，头像在上、标签在下，
/// 内容直接复用 [`paint_item_content`]，与普通底栏项保持同一套几何。
pub fn show_profile_highlight(
    ui: &mut Ui,
    data: &BottomNavData<'_>,
    layout: &BottomNavLayout,
) -> bool {
    let item = layout.items[BottomNavRoute::Profile.index()];
    let fill = profile_highlight_rect(layout);
    let radius = (fill.height() * 0.5).max(0.0);
    widgets::glass_shadow(ui, fill, radius as u8);
    // 长按不是取消选中：沿用普通选中项的品牌浅底与品牌色内容。
    ui.painter().rect_filled(fill, radius, theme::brand_soft());
    let response = ui.interact(
        item,
        ui.scope_id().with("mobile_bottom_nav_profile_highlight"),
        Sense::click(),
    );
    paint_item_content(ui, item, BottomNavRoute::Profile, data, theme::brand());
    response.clicked()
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
        // 必须先离开 `ctx.input` 的闭包再查屏障：`Context::input` 持有 egui 全局写锁，
        // 闭包内再调用 `ctx.data_mut` / `layer_id_at` 会在 Android 首个触摸事件里自锁死。
        let touches: Vec<(egui::TouchId, egui::TouchPhase, Pos2)> = ctx.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| {
                    let egui::Event::Touch { id, phase, pos, .. } = event else {
                        return None;
                    };
                    Some((*id, *phase, *pos))
                })
                .collect()
        });
        for (id, phase, pos) in touches {
            match phase {
                egui::TouchPhase::Start => {
                    let blocked = crate::ui::components::touch::pointer_blocked_for_layer(
                        ctx,
                        pos,
                        egui::LayerId::background(),
                        None,
                    ) || !crate::ui::components::touch::layer_owns_point(
                        ctx,
                        pos,
                        egui::LayerId::background(),
                    );
                    if self.touch.is_none() && page_rect.contains(pos) && !blocked {
                        self.anim = None;
                        // 速度窗口从按下这一刻重新开始，上一段手势的采样不能混进来。
                        self.velocity.reset(now, pos);
                        self.touch = Some(PagerTouch {
                            id,
                            start: pos,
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
                    if self.touch.is_some_and(|t| t.id == id) {
                        self.velocity.add(now, pos);
                        self.move_touch(id, pos, page_rect.width(), chat_folders);
                    }
                }
                egui::TouchPhase::End | egui::TouchPhase::Cancel => {
                    if let Some(target) =
                        self.end_touch(id, phase, pos, now, page_rect.width(), chat_folders)
                    {
                        commit = Some(target);
                    }
                }
            }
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

    /// 当前根 tab 切换应固定铺底的页面背景。
    ///
    /// 拖动中保持起始页背景；松手确认或点击切页后切到目标页背景；回弹则保持/恢复起始页。
    pub fn background_page(&self) -> Option<BottomNavRoute> {
        if let Some(touch) = &self.touch {
            if touch.axis.is_horizontal() && touch.t > 0.001 {
                return Some(touch.from);
            }
        }
        let anim = self.anim.as_ref()?;
        (anim.t > 0.001 && anim.t < 0.999).then_some(if anim.end_t >= 0.5 {
            anim.to
        } else {
            anim.from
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
        anim.t = anim.start_t
            + (anim.end_t - anim.start_t) * crate::ui::components::search_bar::ease_standard(p);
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

    #[test]
    fn touch_event_does_not_reenter_context_input_lock() {
        let ctx = egui::Context::default();
        let pos = egui::pos2(180.0, 420.0);
        let _ = ctx.begin_pass(egui::RawInput {
            events: vec![egui::Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: egui::TouchId(0),
                phase: egui::TouchPhase::Start,
                pos,
                force: None,
            }],
            ..Default::default()
        });
        let mut pager = MobilePager::default();
        let _ = pager.update_with_nested(
            &ctx,
            Rect::from_min_max(Pos2::ZERO, egui::pos2(360.0, 720.0)),
            BottomNavRoute::Chats,
            None,
        );
        let mut output = ctx.end_pass();
        output.textures_delta.clear();
    }

}
