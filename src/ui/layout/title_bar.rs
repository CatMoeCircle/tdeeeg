//! 标题栏组件：应用名 / 头像组 / emoji 状态 / 动态叠加 / 自绘窗口按钮。
//!
//! 只负责绘制与本地交互，输出 [\`TitleBarAction\`]；原生窗口调用与业务状态由
//! \`src/app/ui_shell.rs\` 分发。

use eframe::egui::{self, Color32, Pos2, Rect, Ui};

use crate::store::models::AvatarPhoto;
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::connection_status;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::story_ring;
use crate::ui::layout::debug_hud::{self, DebugHudData};
use crate::ui::overlays::mobile_title_menu::{self, MobileTitleMenuAction};

/// 标题栏左侧组左内边距。
const TITLEBAR_PAD: f32 = 8.0;
/// 标题栏左侧组子项间距。
const TITLEBAR_GAP: f32 = 4.0;
/// 自绘窗口按钮宽度（最小化 / 最大化 / 关闭）。
///
/// Linux（Yaru）用 24pt 圆形按钮、圆心间距 37pt；点击热区取同宽格子，
/// 其余平台保持原来的 44×32 矩形按钮。
#[cfg(not(target_os = "linux"))]
const WINDOW_BTN_W: f32 = 44.0;
#[cfg(target_os = "linux")]
const WINDOW_BTN_W: f32 = 37.0;
/// 关闭按钮圆心距窗口右缘：非 Linux 是 44pt 格子的中点；
/// Linux 是 10pt 右边距 + 12pt 半径 = 22pt。
const WINDOW_BTN_CLOSE_CENTER: f32 = 22.0;
/// Linux 圆形按钮直径（Ubuntu / Yaru：24px 圆）。
#[cfg(target_os = "linux")]
const UBUNTU_BTN_DIAMETER: f32 = 24.0;
/// Linux 按钮图标边长：参考图字形约 8px（Lucide 24 视框内字形占 18/24）。
#[cfg(target_os = "linux")]
const UBUNTU_ICON_SIZE: f32 = 11.0;
/// 单栏标题栏右上角「更多」按钮的热区边长。
const MORE_BTN_SIZE: f32 = 36.0;
/// Android 竖屏下放到对话列表顶部的顶部栏高度。
pub const ANDROID_PORTRAIT_HEIGHT: f32 = 56.0;

/// 标题栏内容的尺寸规格：桌面 / Android 横屏沿用原值，Android 竖屏用放大规格。
#[derive(Clone, Copy)]
struct TitleBarContent {
    title_size: f32,
    status_hit: f32,
    status_icon: f32,
    more_hit: f32,
    more_icon: f32,
    more_radius: f32,
    story_stack: story_ring::TitlebarStackLayout,
    pad: f32,
    gap: f32,
    /// 标题右缘到状态**可点击热区**左缘的间距；状态的图标在热区内居中，
    /// 安卓竖屏用 0 抵消热区内边距，使视觉墨迹间距与左侧动态→标题一致。
    status_gap: f32,
}

const TITLEBAR_CONTENT: TitleBarContent = TitleBarContent {
    title_size: 14.0,
    status_hit: 28.0,
    status_icon: 22.0,
    more_hit: MORE_BTN_SIZE,
    more_icon: 20.0,
    more_radius: 10.0,
    story_stack: story_ring::TITLEBAR_STACK_LAYOUT,
    pad: TITLEBAR_PAD,
    gap: TITLEBAR_GAP,
    status_gap: TITLEBAR_GAP,
};

/// Android 竖屏顶部栏：加高、内容放大，左侧动态 → 标题，右侧状态 → 更多。
///
/// 状态图标 28pt 居中在 36pt 热区内（左右各 4pt 透明留白），所以标题→状态的
/// 热区间距取 0，视觉留白约等于动态→标题的 8pt；若用同样的 8pt 布局间距，
/// 右侧视觉会多出 4pt 热区内边距和居中留白，看起来比左侧远。
const ANDROID_PORTRAIT_CONTENT: TitleBarContent = TitleBarContent {
    title_size: 20.0,
    status_hit: 36.0,
    status_icon: 28.0,
    more_hit: 48.0,
    more_icon: 24.0,
    more_radius: 14.0,
    story_stack: story_ring::TitlebarStackLayout {
        avatar: 32.0,
        overlap: 5.5,
        arrow: 24.0,
        arrow_gap: 4.0,
    },
    pad: 12.0,
    gap: 8.0,
    status_gap: 0.0,
};

/// Android 竖屏顶部栏的动态叠层规格；供布局和回归校验共用同一份定义。
pub fn android_portrait_story_stack() -> story_ring::TitlebarStackLayout {
    ANDROID_PORTRAIT_CONTENT.story_stack
}

/// 渲染标题栏所需的只读快照。
#[derive(Clone)]
pub struct TitleBarData<'a> {
    /// 标题栏高度（逻辑像素），Win11 跟系统标题栏一致。
    pub height: f32,
    /// Android 竖屏下放到对话列表顶部的顶部栏：用放大规格，动态在左、状态在右。
    /// 桌面标题栏与 Android 横屏为 false，保持原布局。
    pub android_portrait: bool,
    /// 原生标题栏由 DWM 绘制按钮与拖动，egui 侧只排左侧内容。
    pub native_caption: bool,
    /// 头像显示在标题栏（titlebar 模式）还是侧边导航顶部。
    pub avatar_in_titlebar: bool,
    /// 当前用户昵称（未 trim，头像首字母用原文）。
    pub profile_name: &'a str,
    /// 头像渐变配色下标。
    pub profile_accent: u8,
    /// 自己的头像照片。
    pub profile_photo: Option<&'a AvatarPhoto>,
    /// 是否 Premium（决定 emoji 状态槽位是否显示）。
    pub premium: bool,
    /// 会员 emoji 状态的自定义 emoji id；None 时画品牌色星标。
    pub emoji_status: Option<i64>,
    /// TDLib 非就绪态的状态文案（已去掉末尾省略号，三点动画由本模块追加）。
    /// None = 已连接，标题栏显示应用名。
    pub connection: Option<&'a str>,
    /// 是否绘制右上角的自绘窗口按钮（最小化 / 最大化 / 还原 / 关闭）。
    /// Android 是触屏全屏形态，没有系统窗口操作，必须为 false（整块控制栏都不该出现）。
    pub window_controls: bool,
    /// 自绘标题栏拖动区的 egui id（由 App 提供，保持跨模块唯一）。
    pub drag_id: egui::Id,
    /// 调试模式下的系统读数；None = 不画标题栏 HUD（debug_mode 关闭）。
    pub debug: Option<DebugHudData>,
    /// 底部导航布局 / 手机单栏下，标题栏右侧显示「更多」按钮（浮层菜单含下载 / 夜间模式）。
    pub downloads_button: bool,
    /// 下载管理器是否展开。
    pub downloads_open: bool,
    /// 发现的新版本号（`None` = 没有更新提示可显示）。
    pub update_version: Option<&'a str>,
    /// 原生标题栏（Win11）三个系统按钮区的左缘（逻辑 pt，相对窗口客户区）；
    /// `None` 时按 egui 自绘按钮的固定格子推算。
    pub caption_controls_left: Option<f32>,
}

/// 标题栏产生的动作，业务层逐条分发。
#[derive(Clone, Debug, PartialEq)]
pub enum TitleBarAction {
    /// 自绘标题栏空白处开始拖动窗口。
    StartDrag,
    /// 点了标题栏头像组：打开账户菜单。
    OpenAccountMenu,
    /// 自绘窗口按钮：关闭。
    WindowClose,
    /// 自绘窗口按钮：最小化。
    WindowMinimize,
    /// 自绘窗口按钮：最大化 / 还原。
    WindowMaximize,
    /// 「更多」菜单的「下载」条目：开关下载管理器。
    ToggleDownloads,
    /// 手机单栏标题栏右侧的「更多」按钮：开合浮层菜单（开合状态由菜单组件自己维护）。
    ToggleMoreMenu,
    /// 「更多」菜单的「夜间模式」条目：切换明暗主题。
    ToggleTheme { origin: Pos2 },
    /// 把 egui 自己绘制的可点击区间同步给原生标题栏 hit-test。
    SetClickZones(Vec<(f32, f32)>),
    /// 点了更新提示胶囊：打开对应 Release 页面。
    OpenUpdate,
}

/// 标题栏没有需要跨帧保留的 UI 局部状态。
#[derive(Default)]
pub struct TitleBarUi;

pub fn show(ui: &mut Ui, _state: &mut TitleBarUi, data: &TitleBarData<'_>) -> Vec<TitleBarAction> {
    let mut actions = Vec::new();

    egui::Panel::top("title_bar")
        .show_separator_line(false)
        .frame(egui::Frame::new())
        .show(ui, |ui| {
            actions.extend(show_row(ui, _state, data, true));
        });

    actions
}

/// 把标题栏内容画进当前布局的顶部一行（不创建顶部 Panel）。
///
/// Android 竖屏窄布局把原顶部栏的状态 / 名称 / 故事 / 下载入口下放到对话列表顶部时
/// 复用同一套绘制；`allow_drag = false` 表示不注册窗口拖动交互（列表页头空白区域
/// 不应发起窗口拖动）。
pub fn show_row(
    ui: &mut Ui,
    _state: &mut TitleBarUi,
    data: &TitleBarData<'_>,
    allow_drag: bool,
) -> Vec<TitleBarAction> {
    let mut actions = Vec::new();
    if !data.downloads_button {
        // 宽屏 / 旋转离开单栏布局时清掉可能残留的菜单开合状态。
        mobile_title_menu::close(ui.ctx());
    }

    let bar_h = data.height;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, bar_h), egui::Sense::hover());
    let content = if data.android_portrait {
        ANDROID_PORTRAIT_CONTENT
    } else {
        TITLEBAR_CONTENT
    };
    let more_rect = data
        .downloads_button
        .then(|| more_button_rect(rect, data.window_controls, content.more_hit));
    let (min_rect, max_rect, close_rect, window_controls_left) = window_button_rects(rect);
    // 没有窗口按钮时，右侧整段都归内容区（Android）：拖动区 / 文本裁剪 / 调试 HUD
    // 都以窗口右缘为界，不能再给根本不存在的三个按钮留位置。
    let controls_left = if data.window_controls {
        data.caption_controls_left.unwrap_or(window_controls_left)
    } else {
        rect.right()
    };
    // 标题栏空白区域的拖动只保留一条路径，否则轻点一下就会进入拖拽模式
    // （触摸屏上尤其明显）：
    // - 原生标题栏（Win11 native_caption）：caption_hit_test_proc 对标题栏
    //   空白处回 HTCAPTION，拖动 / 双击最大化 / Aero Snap / 触摸拖动都由
    //   系统处理，egui 侧不再 interact。若这里再搭一块 click_and_drag，
    //   手指轻微移动就会超过 egui 的 max_click_dist（6pt）而触发
    //   drag_started，再发一次 ViewportCommand::StartDrag —— 和原生
    //   HTCAPTION 叠成两条拖动路径，还会把头像组 / emoji 状态的轻点吃掉。
    // - 自绘标题栏（Win10 / Linux / macOS）：系统没有 caption，仍由 egui
    //   在标题栏空白处发起拖动，右端止于窗口按钮左缘（min_rect.left()）。
    if allow_drag && !data.native_caption {
        let drag_rect =
            Rect::from_min_max(rect.left_top(), Pos2::new(controls_left, rect.bottom()));
        let drag = ui.interact(drag_rect, data.drag_id, egui::Sense::click_and_drag());
        if drag.drag_started() {
            actions.push(TitleBarAction::StartDrag);
        }
    }

    let is_titlebar_mode = data.avatar_in_titlebar;
    let cy = rect.center().y;
    // 更新提示胶囊的占位：先算宽度，标题 / 头像组的裁剪右缘要让到它左侧，避免叠字。
    // 没有更新提示时胶囊宽 0，行为与原来完全一致。
    let pill_w = data
        .window_controls
        .then(|| data.update_version.filter(|v| !v.is_empty()))
        .flatten()
        .map(|version| update_pill_width(ui, version))
        .unwrap_or(0.0);
    let pill_right = match more_rect {
        Some(more) => more.left() - 4.0,
        None => controls_left - 8.0,
    };
    let right_limit = if pill_w > 0.0 {
        (pill_right - pill_w).min(controls_left)
    } else {
        controls_left
    };
    // egui 自绘的可点击区间：同步给原生 WM_NCHITTEST，避免被当成拖动区
    // （对应data-tauri-drag-region-exclude）
    let mut click_zones: Vec<(f32, f32)> = Vec::new();

    if data.android_portrait {
        // Android 竖屏下放顶部栏：动态在左，标题紧接其后，状态贴标题右侧（不是最右）；
        // 最右仍留给「更多」按钮。
        let right = more_rect.map_or(controls_left, |more| more.left());
        let mut x = rect.left() + content.pad;
        let stack_w = story_stack(ui, x, cy, content.story_stack);
        if stack_w > 0.0 {
            click_zones.push((x, x + stack_w));
            x += stack_w + content.gap;
        }
        // 状态固定贴标题右侧，提前留出它的位置；标题过长时先截断标题，不能挤掉状态。
        let status_reserve = if data.premium {
            content.status_hit + content.status_gap
        } else {
            0.0
        };
        let title_limit = (right - status_reserve).max(x);
        let text_clip = Rect::from_min_max(rect.left_top(), Pos2::new(title_limit, rect.bottom()));
        let title_w =
            paint_title(ui, x, cy, data, content.title_size, text_clip).min(title_limit - x);
        x += title_w + content.status_gap;
        if let Some(chip) = emoji_status(ui, x, cy, data, content.status_hit, content.status_icon) {
            click_zones.push((chip.left(), chip.right()));
            x = chip.right();
        }
        if let Some(debug) = data.debug.as_ref() {
            debug_hud::paint(ui, rect, x + 16.0, right, debug);
        }
    } else {
        // ── 左侧组──
        // 默认模式：[emoji 状态] TDEEEG
        // titlebar 模式：TDEEEG [w-2.5 占位] [头像 24 + 名称 14] [emoji 状态]
        // 连接异常时两处的 TDEEEG 都换成状态文案 + 三点动画。
        //                 [StoryRingStack 占位]
        let mut x = rect.left() + content.pad;
        // 默认模式：emoji 状态在应用名左侧
        if !is_titlebar_mode {
            if let Some(chip) =
                emoji_status(ui, x, cy, data, content.status_hit, content.status_icon)
            {
                click_zones.push((chip.left(), chip.right()));
                x = chip.right() + content.gap;
            }
        }

        // 左侧组不能让长名称压到窗口按钮下面：
        // 文本裁剪到按钮区左缘，超出部分直接裁掉；没有窗口按钮（Android）时可用到右缘。
        let text_clip = Rect::from_min_max(rect.left_top(), Pos2::new(right_limit, rect.bottom()));
        x += paint_title(ui, x, cy, data, content.title_size, text_clip) + content.gap;

        if is_titlebar_mode {
            // spacer w-2.5（10pt），前后各一个 gap-1
            x += 10.0 + TITLEBAR_GAP;

            // 头像 + 名称按钮
            let avatar_rect = Rect::from_min_size(Pos2::new(x, cy - 12.0), egui::vec2(24.0, 24.0));
            let name = data.profile_name.trim().to_string();
            let name_galley = if name.is_empty() {
                None
            } else {
                Some(ui.painter().layout_no_wrap(
                    name,
                    egui::FontId::proportional(14.0),
                    theme::text_primary(),
                ))
            };
            let name_block_w = name_galley
                .as_ref()
                .map(|g| 8.0 + g.size().x)
                .unwrap_or_default();
            let group = Rect::from_min_size(
                Pos2::new(x, cy - 14.0),
                egui::vec2(24.0 + name_block_w, 28.0),
            );
            let resp = ui.interact(
                group,
                ui.scope_id().with("titlebar_profile"),
                egui::Sense::click(),
            );
            // hover:opacity-80：头像 + 名称整体淡到 80%
            if resp.hovered() {
                ui.set_opacity(0.8);
            }
            // 动态圆环占位（StoryRing size=24，由 lead 接 story_ring）
            let ringed = story_ring::titlebar_story_ring(ui, avatar_rect);
            // 有动态时头像内缩到环内（24 外径 → 18 头像），否则保持 24
            let face_rect = if ringed {
                Rect::from_center_size(avatar_rect.center(), egui::Vec2::splat(18.0))
            } else {
                avatar_rect
            };
            avatars::paint(
                ui,
                face_rect,
                data.profile_name,
                data.profile_accent,
                data.profile_photo,
                100,
                false,
                Priority::Low,
            );
            if let Some(g) = name_galley {
                ui.painter().with_clip_rect(text_clip).galley(
                    Pos2::new(avatar_rect.right() + 8.0, cy - g.size().y * 0.5),
                    g,
                    theme::text_primary(),
                );
            }
            if resp.hovered() {
                ui.set_opacity(1.0);
            }
            if resp.clicked() {
                // 点击标题栏头像组打开账户菜单
                actions.push(TitleBarAction::OpenAccountMenu);
            }
            // 头像组（含右侧 emoji 状态）整体算一个可点击区间
            let group_left = group.left();
            let mut group_right = group.right();
            x = group.right() + content.gap;

            // 头像组右侧的 emoji 状态
            if let Some(chip) =
                emoji_status(ui, x, cy, data, content.status_hit, content.status_icon)
            {
                group_right = chip.right();
                x = chip.right() + content.gap;
            }
            click_zones.push((group_left, group_right));
        }

        // 动态叠加占位（StoryRingStack class="ml-1"；默认 / titlebar 两种模式
        // 都显示在左侧组末尾）。接入点见 story_ring::titlebar_story_stack。
        let stack_left = x + 4.0;
        let stack_w = story_stack(ui, stack_left, cy, content.story_stack);
        if stack_w > 0.0 {
            click_zones.push((stack_left, stack_left + stack_w));
        }

        // 调试 HUD：紧接左侧组，靠左显示；宽度够就是一行（和标题同字号），
        // 不够才折成两行小字。画在窗口按钮之前，按钮压在它上面。
        if let Some(debug) = data.debug.as_ref() {
            let hud_left = x + 4.0 + stack_w + 20.0;
            debug_hud::paint(ui, rect, hud_left, controls_left, debug);
        }
    }

    // 更新提示胶囊：三窗口按钮左侧（主题色描边 + 浅色底 + 主题色文本）。
    // 单栏窄窗的「更多」按钮也占这段，胶囊排在它左侧，不与它重叠。
    if data.window_controls {
        if let Some(version) = data.update_version.filter(|version| !version.is_empty()) {
            if let Some(rect) = update_pill(ui, pill_right, cy, version, &mut actions) {
                click_zones.push((rect.left(), rect.right()));
            }
        }
    }
    // 可点击区间同步给原生标题栏 hit-test
    actions.push(TitleBarAction::SetClickZones(click_zones));

    if let Some(more_rect) = more_rect {
        // 单栏标题栏右上角：三个点「更多」按钮（开浮层菜单：下载 / 夜间模式）。
        // 桌面窄窗仍带窗口控制按钮：更多钮排在三个窗口按钮左侧，不叠到关闭钮上。
        let menu_open = mobile_title_menu::is_open(ui.ctx(), more_rect);
        let resp = ui.interact(
            more_rect,
            ui.scope_id().with("titlebar_more"),
            egui::Sense::click(),
        );
        if resp.hovered() || menu_open {
            ui.painter().rect_filled(
                more_rect,
                content.more_radius,
                if menu_open {
                    theme::selected_bg()
                } else {
                    theme::hover_bg()
                },
            );
        }
        icons::paint(
            ui,
            Icon::EllipsisVertical,
            Rect::from_center_size(more_rect.center(), egui::Vec2::splat(content.more_icon)),
            if menu_open {
                theme::brand()
            } else {
                theme::text_muted()
            },
        );
        if resp.clicked() {
            actions.push(TitleBarAction::ToggleMoreMenu);
            mobile_title_menu::toggle(ui.ctx(), more_rect);
        }
        // 点击当帧就弹出；菜单自己处理选中关闭 / 点击外部 / Esc。
        if mobile_title_menu::is_open(ui.ctx(), more_rect) {
            for menu_action in mobile_title_menu::show(ui.ctx(), more_rect, data.downloads_open) {
                match menu_action {
                    MobileTitleMenuAction::ToggleDownloads => {
                        actions.push(TitleBarAction::ToggleDownloads)
                    }
                    MobileTitleMenuAction::ToggleTheme { origin } => {
                        actions.push(TitleBarAction::ToggleTheme { origin })
                    }
                }
            }
        }
    }

    if !data.native_caption && data.window_controls {
        window_button(ui, min_rect, Icon::Minimize, &mut actions);
        window_button(ui, max_rect, Icon::Maximize, &mut actions);
        window_button(ui, close_rect, Icon::Close, &mut actions);
    }

    actions
}

/// 单栏标题栏右上角「更多」按钮：靠右 8pt，桌面热区 36×36、Android 竖屏 48×48；
/// 带桌面窗口按钮时排在三个窗口按钮左侧（与旧下载入口同一落位）。
fn more_button_rect(bar: Rect, window_controls: bool, hit: f32) -> Rect {
    let right_limit = if window_controls {
        window_button_rects(bar).3
    } else {
        bar.right()
    };
    Rect::from_center_size(
        Pos2::new(right_limit - 8.0 - hit * 0.5, bar.center().y),
        egui::Vec2::splat(hit),
    )
}

/// 更新提示胶囊的尺寸常量（布局裁剪与绘制共用一份）。
const UPDATE_PILL_HEIGHT: f32 = 24.0;
const UPDATE_PILL_PAD_X: f32 = 10.0;
const UPDATE_PILL_ICON: f32 = 14.0;
const UPDATE_PILL_GAP: f32 = 4.0;

/// 更新提示胶囊的宽度（`v` + 版本号，图标 + 文本）。
fn update_pill_width(ui: &Ui, version: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(
        format!("v{version}"),
        theme::medium_font(12.0),
        theme::brand(),
    );
    UPDATE_PILL_PAD_X * 2.0 + UPDATE_PILL_ICON + UPDATE_PILL_GAP + galley.size().x
}

/// 顶部栏更新提示胶囊：三窗口按钮左侧，圆形胶囊（两端全圆），
/// 主题色描边 + 主题色浅底 + 主题色文本，内容 = 更新图标 + 版本号。
///
/// `right` 是胶囊右缘（窗口按钮区左缘再留 8pt）；返回实际占用的矩形（用于点击区间）。
fn update_pill(
    ui: &mut Ui,
    right: f32,
    cy: f32,
    version: &str,
    actions: &mut Vec<TitleBarAction>,
) -> Option<Rect> {
    let galley = ui.painter().layout_no_wrap(
        format!("v{version}"),
        theme::medium_font(12.0),
        theme::brand(),
    );
    let width = update_pill_width(ui, version);
    let rect = Rect::from_min_size(
        Pos2::new(right - width, cy - UPDATE_PILL_HEIGHT * 0.5),
        egui::vec2(width, UPDATE_PILL_HEIGHT),
    );
    let resp = ui.interact(
        rect,
        ui.scope_id().with("titlebar_update_pill"),
        egui::Sense::click(),
    );
    let radius = UPDATE_PILL_HEIGHT * 0.5;
    let fill = if resp.hovered() {
        theme::blend(theme::brand_soft(), theme::brand(), 0.10)
    } else {
        theme::brand_soft()
    };
    ui.painter().rect_filled(rect, radius, fill);
    ui.painter().rect_stroke(
        rect,
        radius,
        egui::Stroke::new(1.0, theme::brand()),
        egui::StrokeKind::Inside,
    );
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + UPDATE_PILL_PAD_X + UPDATE_PILL_ICON * 0.5, cy),
        egui::Vec2::splat(UPDATE_PILL_ICON),
    );
    icons::paint(ui, Icon::RefreshCw, icon_rect, theme::brand());
    let text_pos = Pos2::new(
        icon_rect.right() + UPDATE_PILL_GAP,
        cy - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, theme::brand());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        actions.push(TitleBarAction::OpenUpdate);
    }
    Some(rect)
}

/// 三个自绘窗口按钮的点击格与控件区左缘（拖动区 / 文本裁剪 / 「更多」按钮布局共用）。
fn window_button_rects(bar: Rect) -> (Rect, Rect, Rect, f32) {
    let cell = egui::vec2(WINDOW_BTN_W, bar.height());
    let close_rect = Rect::from_center_size(
        Pos2::new(bar.right() - WINDOW_BTN_CLOSE_CENTER, bar.center().y),
        cell,
    );
    let max_rect = close_rect.translate(egui::vec2(-WINDOW_BTN_W, 0.0));
    let min_rect = max_rect.translate(egui::vec2(-WINDOW_BTN_W, 0.0));
    (min_rect, max_rect, close_rect, min_rect.left())
}

/// 标题栏 emoji 状态：只有 Premium 用户显示。
///
/// 桌面 28×28 圆角热区、内容 22px（Android 竖屏由调用方传放大尺寸）：有自定义 emoji 状态时画
/// 缓存的 custom emoji，否则画品牌色星标。返回绘制区域；非 Premium 返回 None（不占位）。
/// 未接线：点击会弹出 emoji 状态选择器，egui 的选择器目前只挂在资料页。
fn emoji_status(
    ui: &Ui,
    x: f32,
    cy: f32,
    data: &TitleBarData<'_>,
    hit: f32,
    icon: f32,
) -> Option<Rect> {
    if !data.premium {
        return None;
    }
    let rect = Rect::from_min_size(Pos2::new(x, cy - hit * 0.5), egui::Vec2::splat(hit));
    let resp = ui.interact(
        rect,
        ui.scope_id().with("titlebar_emoji_status"),
        egui::Sense::click(),
    );
    if resp.hovered() {
        // hover:bg-blue-500/10（主题色 10%）
        ui.painter()
            .circle_filled(rect.center(), hit * 0.5, theme::brand_soft());
    }
    let icon = Rect::from_center_size(rect.center(), egui::Vec2::splat(icon));
    let painted = data
        .emoji_status
        .map(|id| crate::ui::components::emoji::paint_cached(ui, id, icon))
        .unwrap_or(false);
    if !painted {
        // PremiumStatusIcon：自定义 emoji 未就绪时回退到星形图标，品牌色
        crate::ui::components::tg_icons::paint(
            ui,
            crate::ui::components::tg_icons::TgIcon::Star,
            icon,
            theme::brand(),
        );
    }
    Some(rect)
}

/// 标题栏左侧应用名：text-sm（14pt）font-medium（Android 竖屏 20pt）；连接异常时换成
/// 状态文案 + 三点动画。返回实际占用宽度（不含尾部间距）。
fn paint_title(
    ui: &Ui,
    x: f32,
    cy: f32,
    data: &TitleBarData<'_>,
    size: f32,
    text_clip: Rect,
) -> f32 {
    if let Some(label) = data.connection.filter(|label| !label.is_empty()) {
        let measured = connection_status::measure(ui, label, size);
        connection_status::paint(
            ui,
            Pos2::new(x, cy - measured.y * 0.5),
            label,
            size,
            theme::text_primary(),
            text_clip,
        );
        measured.x
    } else {
        let title = ui.painter().layout_no_wrap(
            String::from("TDEEEG"),
            theme::medium_font(size),
            theme::text_primary(),
        );
        let title_w = title.size().x;
        ui.painter().with_clip_rect(text_clip).galley(
            Pos2::new(x, cy - title.size().y * 0.5),
            title,
            theme::text_primary(),
        );
        title_w
    }
}

/// 标题栏动态叠加。
///
/// 返回叠加区实际占用宽度（0 = 不显示、不占位）。
fn story_stack(ui: &Ui, x: f32, cy: f32, layout: story_ring::TitlebarStackLayout) -> f32 {
    let count = story_ring::snapshot().chips.len();
    let width = layout.total_width(count);
    if width <= 0.0 {
        return 0.0;
    }
    story_ring::titlebar_story_stack(
        ui,
        Rect::from_min_size(
            Pos2::new(x, cy - layout.avatar * 0.5),
            egui::vec2(width, layout.avatar),
        ),
        layout,
    );
    width
}

/// 自绘窗口按钮（Windows 10 / Linux / macOS；Win11 原生标题栏不画）。
fn window_button(ui: &mut Ui, rect: Rect, icon: Icon, actions: &mut Vec<TitleBarAction>) {
    let id = ui.scope_id().with(("win_btn", icon as u8));
    let resp = ui.interact(rect, id, egui::Sense::click());

    paint_window_button(ui, &resp, rect, icon);

    if resp.clicked() {
        match icon {
            Icon::Close => actions.push(TitleBarAction::WindowClose),
            Icon::Maximize => actions.push(TitleBarAction::WindowMaximize),
            Icon::Minimize => actions.push(TitleBarAction::WindowMinimize),
            _ => {}
        }
    }
}

/// Linux（Ubuntu / Yaru）：24pt 圆形底 + 深色线性图标；
/// 底色是前景色 10%，悬停 15%，按下 25%，关闭按钮悬停不变红。
#[cfg(target_os = "linux")]
fn paint_window_button(ui: &Ui, resp: &egui::Response, rect: Rect, icon: Icon) {
    let fill = if resp.is_pointer_button_down_on() {
        theme::window_control_active_fill()
    } else if resp.hovered() {
        theme::window_control_hover_fill()
    } else {
        theme::window_control_fill()
    };
    let center = rect.center();
    ui.painter()
        .circle_filled(center, UBUNTU_BTN_DIAMETER * 0.5, fill);
    let foreground = theme::window_control_foreground();
    if icon == Icon::Maximize
        && ui
            .ctx()
            .input(|input| input.viewport().maximized.unwrap_or(false))
    {
        paint_restore_glyph(ui, center, foreground);
        return;
    }
    let glyph = Rect::from_center_size(center, egui::Vec2::splat(ubuntu_icon_size(icon)));
    icons::paint(ui, icon, glyph, foreground);
}

/// Linux 圆形按钮内的图标边长：Lucide 的方框路径占视框 18/24（加描边 20/24），
/// 比 Yaru 的 8px 方框大一圈；缩到 9.5pt 后与 minimize / close 的视觉尺寸一致。
#[cfg(target_os = "linux")]
fn ubuntu_icon_size(icon: Icon) -> f32 {
    match icon {
        Icon::Maximize => 9.5,
        _ => UBUNTU_ICON_SIZE,
    }
}

/// 最大化态的「还原」图标（Ubuntu Yaru `window-restore-symbolic`）：
/// 整体 8×8，前窗 6×6 实色 1pt 描边，后窗是上边 + 右边的 L 形（50% 透明度），
/// 比 Lucide `copy` 更贴近 Ubuntu 的窗口按钮字形。
#[cfg(target_os = "linux")]
fn paint_restore_glyph(ui: &Ui, center: Pos2, color: Color32) {
    let left = center.x - 4.0;
    let top = center.y - 4.0;
    let back = theme::with_alpha(color, 0.5);
    let painter = ui.painter();
    painter.rect_filled(
        Rect::from_min_size(Pos2::new(left + 2.0, top), egui::vec2(6.0, 1.0)),
        0.0,
        back,
    );
    painter.rect_filled(
        Rect::from_min_size(Pos2::new(left + 7.0, top), egui::vec2(1.0, 6.0)),
        0.0,
        back,
    );
    painter.rect_stroke(
        Rect::from_min_size(Pos2::new(left, top + 2.0), egui::vec2(6.0, 6.0)),
        0.0,
        egui::Stroke::new(1.0, color),
        egui::StrokeKind::Inside,
    );
}

/// 其余平台保持原矩形窗口按钮（Windows 10 / macOS）。
#[cfg(not(target_os = "linux"))]
fn paint_window_button(ui: &Ui, resp: &egui::Response, rect: Rect, icon: Icon) {
    if resp.hovered() {
        let bg = match icon {
            Icon::Close => Color32::from_rgb(0xe8, 0x11, 0x23),
            _ => theme::hover_bg(),
        };
        ui.painter().rect_filled(rect, 0.0, bg);
    }

    let tint = if resp.hovered() && icon == Icon::Close {
        Color32::WHITE
    } else {
        theme::text_primary()
    };
    let glyph = Rect::from_center_size(rect.center(), egui::vec2(10.0, 10.0));
    icons::paint(ui, icon, glyph, tint);
}
