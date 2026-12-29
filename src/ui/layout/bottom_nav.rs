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
use crate::ui::layout::bottom_nav_glass;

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
    /// 外观设置中的液态玻璃开关；关闭时退回主题玻璃面。
    pub liquid_glass: bool,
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

fn item_avatar_rect(item: Rect) -> Rect {
    let icon_center = Pos2::new(item.center().x, item.top() + 20.0);
    Rect::from_center_size(icon_center, Vec2::splat(ICON + 1.0))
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
        let avatar = item_avatar_rect(item);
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

/// 液态玻璃选中透镜的运动状态：位置用轻度过冲的弹簧，按压用更快的小弹簧。
///
/// 存在 egui temp data 里（与旧 `animate_value_with_time` 相同），不引入 App 字段；
/// 位置跨 tab 不瞬移，按压松开后有回弹，速度让透镜短暂横向拉伸（液体跟手感）。
/// 按住底栏左右滑：`dragging` 期间透镜跟着手指走，`drag_index` 只记录候选页，
/// 真正 Navigate 等松手才返回，避免拖动途中页面跟着来回切。
#[derive(Clone, Copy, Debug, Default)]
struct NavGlassMotion {
    pos: f32,
    vel: f32,
    press: f32,
    press_vel: f32,
    last_time: f64,
    started: bool,
    dragging: bool,
    drag_origin_x: f32,
    drag_from: f32,
    press_item: Option<usize>,
}

impl NavGlassMotion {
    /// 位置弹簧略欠阻尼：松手 / 松指后可见一次回弹（约 10% 过冲），不是硬停。
    const POS_STIFFNESS: f32 = 420.0;
    const POS_DAMPING: f32 = 24.0;
    const PRESS_STIFFNESS: f32 = 760.0;
    const PRESS_DAMPING: f32 = 32.0;

    fn step(&mut self, target: f32, pressed: bool, now: f64, dt: f32) -> bool {
        if !self.started {
            self.pos = target;
            self.press = 0.0;
            self.last_time = now;
            self.started = true;
        }
        // 离屏回来 / 卡顿后的巨大 dt 不能把弹簧积分炸掉：按 50ms 封顶，再切小步。
        let dt = if self.last_time > 0.0 {
            dt.clamp(0.0, 0.05)
        } else {
            0.0
        };
        self.last_time = now;
        let press_target = if pressed { 1.0 } else { 0.0 };
        let steps = (dt / 0.008).ceil().max(1.0) as usize;
        let h = dt / steps as f32;
        for _ in 0..steps {
            let ax = -Self::POS_STIFFNESS * (self.pos - target) - Self::POS_DAMPING * self.vel;
            self.vel += ax * h;
            self.pos += self.vel * h;
            let ap = -Self::PRESS_STIFFNESS * (self.press - press_target)
                - Self::PRESS_DAMPING * self.press_vel;
            self.press_vel += ap * h;
            self.press += self.press_vel * h;
        }
        let moving = (self.pos - target).abs() > 0.002
            || self.vel.abs() > 0.02
            || (self.press - press_target).abs() > 0.002
            || self.press_vel.abs() > 0.02;
        if !moving {
            self.pos = target;
            self.vel = 0.0;
            self.press = press_target;
            self.press_vel = 0.0;
        }
        moving
    }
}

/// 按住后开始跟手拖动所需的最小横向位移（逻辑点）。小于它仍按点击处理。
const NAV_DRAG_START_PT: f32 = 6.0;

/// 透镜中心在 tab 单位里的最近索引（0..=3）。
fn nearest_tab_index(pos: f32) -> usize {
    pos.round().clamp(0.0, 3.0) as usize
}

/// 本帧指针的只读快照；底栏的拖动读它，避免在 ctx.data_mut 闭包里再拿 ctx 锁。
#[derive(Clone, Copy)]
struct NavPointer {
    pressed: bool,
    down: bool,
    released: bool,
    pos: Option<Pos2>,
    origin: Option<Pos2>,
}

/// 横坐标落在第几个底栏项里（调用方保证在 bar 内）。
fn nav_item_index_at(bar: Rect, item_w: f32, x: f32) -> usize {
    (((x - bar.left()) / item_w.max(1.0)).floor() as i32).clamp(0, 3) as usize
}

fn nav_glass_motion_id() -> Id {
    Id::unique("mobile_bottom_nav_glass_motion")
}

/// 在底部导航浮层子 UI 内画悬浮胶囊。调用方负责裁剪到屏幕底部条带、并在页面
/// 内容之后绘制（导航压在内容 / 渐隐带之上）。
///
/// 绘制顺序：外栏玻璃 → 普通导航内容 → 抓取「内容之后」的快照 → 品牌色的放大副本
/// （只裁到气泡周围）→ 圆泡透镜。圆泡用这份快照做折射与色散，因此它像真的放大镜
/// 一样放大并染色经过的图标、标签，而不仅是移动一个色块。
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
    let pointer = ctx.input(|input| NavPointer {
        pressed: input.pointer.any_pressed(),
        down: input.pointer.any_down(),
        released: input.pointer.any_released(),
        pos: input
            .pointer
            .interact_pos()
            .or_else(|| input.pointer.latest_pos()),
        origin: input.pointer.press_origin(),
    });
    let pointer_released = pointer.released;

    // 先把四项的命中层都注册好：玻璃必须在文字/图标之前提交（回调按顺序抓帧），
    // 而按下反馈又需要先知道哪一项被按住。命中层的顺序与逐项绘制时完全一致。
    // 用 click_and_drag：按下后移动超过 egui 的点击阈值即成为拖动，松手不再算 click。
    let responses: Vec<_> = (0..BottomNavRoute::ALL.len())
        .map(|i| {
            let item = layout.items[i];
            let id = ui.scope_id().with(("mobile_bottom_nav_item", i));
            ui.interact(item, id, Sense::click_and_drag())
        })
        .collect();
    let any_item_down = responses
        .iter()
        .any(|resp| resp.is_pointer_button_down_on());
    let item_w = layout.items[0].width();
    let now = ctx.input(|input| input.time);
    let dt = ctx.input(|input| input.stable_dt);
    let mut release_target = None;
    let mut drag_swallow_click = false;
    let active_index = data.active.index();
    let (indicator, press, moving, dragging) = ctx.data_mut(|data| {
        let motion =
            data.get_temp_mut_or_insert_with(nav_glass_motion_id(), NavGlassMotion::default);
        let active = active_index;
        if pointer.pressed {
            motion.dragging = false;
            motion.drag_origin_x = pointer.origin.or(pointer.pos).map_or(0.0, |p| p.x);
            motion.drag_from = motion.pos;
            // 底栏任何位置按住都能开始滑（用户要的是整条底栏的拖动）；但只有
            // 按住当前选中项时圆泡才先胀起来，未选中项仍是普通点击、拖起来才跟手。
            motion.press_item = pointer.pos.and_then(|p| {
                (p.y >= bar.top() && p.y <= bar.bottom() && p.x >= bar.left() && p.x <= bar.right())
                    .then(|| nav_item_index_at(bar, item_w, p.x))
            });
        }
        if motion.press_item.is_some() && pointer.down {
            if !motion.dragging
                && pointer
                    .pos
                    .is_some_and(|p| (p.x - motion.drag_origin_x).abs() >= NAV_DRAG_START_PT)
            {
                motion.dragging = true;
                motion.vel = 0.0;
                // 从没被选中的项起手：一旦越过阈值，圆泡就在手指所在项出现，
                // 再从那里继续跟手，而不是从旧的选中位置突然滑过来。
                if let Some(idx) = motion.press_item {
                    if idx != active {
                        motion.pos = idx as f32;
                        motion.drag_from = idx as f32;
                    }
                }
            }
            if motion.dragging {
                if let Some(p) = pointer.pos {
                    let raw = motion.drag_from + (p.x - motion.drag_origin_x) / item_w;
                    motion.pos = raw.clamp(0.0, 3.0);
                    motion.vel = 0.0;
                }
            }
        }
        let mut release_index = None;
        if pointer.released {
            if motion.dragging {
                let idx = nearest_tab_index(motion.pos);
                release_index = Some(idx);
                release_target = (idx != active).then(|| BottomNavRoute::ALL[idx]);
                motion.dragging = false;
                drag_swallow_click = true;
            }
            motion.press_item = None;
        } else if !pointer.down && !pointer.pressed {
            motion.dragging = false;
            motion.press_item = None;
        }
        // 松手帧就先朝候选索引收拢，不等下一帧 data.active 更新，避免先弹回旧项再跳。
        let target = if motion.dragging {
            motion.pos
        } else if let Some(idx) = release_index {
            idx as f32
        } else {
            active as f32
        };
        // 只有按住当前选中项（或已经拖起来）才胀圆泡，与参考录屏一致；
        // 直接点别的项仍是松手即切换的普通点击，不先胀一颗在旧位置上的泡。
        let is_pressed = motion.dragging || (any_item_down && motion.press_item == Some(active));
        let moving = motion.step(target, is_pressed, now, dt);
        (
            motion.pos,
            motion.press.clamp(0.0, 1.2),
            moving,
            motion.dragging,
        )
    });
    if moving {
        ctx.request_repaint();
    }
    let slide = indicator.clamp(0.0, 3.0) * item_w;
    let center = Pos2::new(bar.left() + slide + item_w * 0.5, bar.center().y);
    let base_size = Vec2::new(
        (item_w - ITEM_INSET * 2.0).max(1.0),
        (bar.height() - ITEM_INSET * 2.0).max(1.0),
    );
    // 参考录屏：静止的选中底只是 52pt 胶囊；按住后整块按压缩放（约 1.39 倍），
    // 高度超过外栏上下沿，成为一颗圆泡。宽度取同一缩放比，略窄于单项宽。
    let rest = Rect::from_center_size(center, base_size);
    let lens_press = if data.liquid_glass { press } else { 0.0 };
    let mut lens = Rect::from_center_size(
        center,
        Vec2::new(
            base_size.x * (1.0 + 0.22 * lens_press),
            base_size.y * (1.0 + 0.39 * lens_press),
        ),
    );
    // 没有底部手势区时圆泡下沿会略越过裁剪线：整体上移刚好留住，不裁掉圆角。
    let clip_now = ui.clip_rect();
    if lens.bottom() > clip_now.bottom() - 0.5 {
        lens = lens.translate(Vec2::new(0.0, clip_now.bottom() - 0.5 - lens.bottom()));
    }
    // 按住时普通内容先让位给品牌色副本；松手回弹到 0.08 以下再恢复选中蓝。
    // 液态玻璃关闭时不进入圆泡模式，避免普通选中胶囊被按压缩放。
    let bubble_mode = data.liquid_glass && (press > 0.08 || dragging);
    let paint = bottom_nav_glass::NavGlassPaint {
        bar,
        lens,
        clip: ui.clip_rect(),
        bar_radius: bar.height() * 0.5,
        lens_radius: lens.height() * 0.5,
        tint: theme::bottom_nav_glass_tint(),
        shadow: theme::bottom_nav_glass_shadow(),
        accent: theme::brand(),
        press,
        dark: theme::is_dark(),
        avatar: Some(item_avatar_rect(
            layout.items[BottomNavRoute::Profile.index()],
        )),
    };

    let glass = data.liquid_glass.then(|| {
        ctx.data(|data| {
            data.get_temp::<bottom_nav_glass::BottomNavGlass>(bottom_nav_glass::handle_id())
        })
    });
    // 整页转场时底栏会被抓成静态 mesh：液态玻璃是裸 GL callback，不进快照，
    // 所以抓帧期间退回同一套主题色的实体玻璃面，等转场结束再恢复折射。
    let snapshot = crate::ui::layout::page_transition::PageTransition::frost_suppressed(&ctx);
    let glass_painted = !snapshot
        && glass
        .as_ref()
        .and_then(|glass| glass.as_ref())
        .is_some_and(|glass| glass.paint_bar(ui, paint));
    if !glass_painted {
        // 无 GL / 着色器不可用：沿用旧的乳白玻璃面 + 品牌浅底，不画没有背景的透明层。
        let radius = bar.height() * 0.5;
        widgets::hover_shadow(ui, bar.translate(Vec2::new(0.0, 2.0)), radius);
        ui.painter()
            .rect_filled(bar, radius, theme::glass_surface());
    }
    // 静止选中胶囊：参考录屏是中性灰膜（不是品牌色）。按压时灰膜让位给圆泡表面。
    let rest_tint = if data.liquid_glass {
        theme::bottom_nav_glass_rest_tint()
    } else {
        theme::brand_soft()
    };
    let rest_alpha = if data.liquid_glass {
        (1.0 - press.clamp(0.0, 1.0)).max(0.0)
    } else {
        1.0
    };
    if rest_alpha > 0.01 {
        let [r, g, b, a] = rest_tint.to_srgba_unmultiplied();
        ui.painter().rect_filled(
            rest,
            (rest.height() * 0.5).max(0.0),
            egui::Color32::from_rgba_unmultiplied(r, g, b, (a as f32 * rest_alpha) as u8),
        );
    }

    for (i, route) in BottomNavRoute::ALL.iter().copied().enumerate() {
        let item = layout.items[i];
        let resp = &responses[i];
        let mut suppress_click = false;
        if route == BottomNavRoute::Profile {
            if touch::long_press(&ctx, resp).is_some() {
                // 同一次按压已经变成「打开账号切换」：置位抑制，避免松手时再 Navigate。
                suppress_click = true;
                ctx.data_mut(|data| data.insert_temp(guard_id, true));
                actions.push(BottomNavAction::OpenAccountMenu);
            } else {
                suppress_click = ctx.data(|data| data.get_temp::<bool>(guard_id).unwrap_or(false));
            }
        }
        let active = route == data.active;
        if resp.hovered() && !active && !bubble_mode {
            // 半透明品牌膜；圆角与透镜一致并裁在命中项内（V6），不能盖住液态透镜。
            let hover = item.shrink2(Vec2::splat(ITEM_INSET));
            ui.painter()
                .with_clip_rect(item.intersect(ui.clip_rect()))
                .rect_filled(
                    hover,
                    (hover.height() * 0.5).max(0.0),
                    theme::bottom_nav_glass_hover(),
                );
        }
        let tint = if active && !bubble_mode {
            theme::brand()
        } else {
            theme::text_primary()
        };
        paint_item_content(ui, item, route, data, tint);
        if resp.clicked() && !active && !suppress_click && !drag_swallow_click {
            actions.push(BottomNavAction::Navigate(route));
        }
    }

    if glass_painted && press > 0.005 {
        // 圆泡本身在内容之后提交：抓帧已经包含底栏的图标 / 标签。着色器以泡心为轴
        // 放大采样并把这些墨色像素染成强调色（参考录屏的放大染色重影）。
        if let Some(Some(glass)) = glass.as_ref() {
            glass.paint_bubble(ui, paint);
        }
    }
    if let Some(route) = release_target {
        actions.push(BottomNavAction::Navigate(route));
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

    #[test]
    fn drag_release_rounds_to_nearest_tab() {
        // 录屏里手指在两项之间松手：必须吸附到最近的一项，而不是看起点或方向。
        assert_eq!(nearest_tab_index(0.0), 0);
        assert_eq!(nearest_tab_index(0.49), 0);
        assert_eq!(nearest_tab_index(0.51), 1);
        assert_eq!(nearest_tab_index(1.5), 2);
        assert_eq!(nearest_tab_index(2.49), 2);
        assert_eq!(nearest_tab_index(3.0), 3);
        // 拖出两端时仍钳在 0..=3，不会越界取页。
        assert_eq!(nearest_tab_index(-0.6), 0);
        assert_eq!(nearest_tab_index(3.6), 3);
    }

    #[test]
    fn drag_hit_index_uses_item_columns() {
        let strip = Rect::from_min_max(Pos2::ZERO, Pos2::new(400.0, 80.0));
        let layout = layout(strip, 0.0);
        let w = layout.items[0].width();
        for i in 0..4 {
            let x = layout.items[i].center().x;
            assert_eq!(nav_item_index_at(layout.bar, w, x), i);
        }
    }
}
