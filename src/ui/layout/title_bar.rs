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

/// 标题栏左侧组左内边距。
const TITLEBAR_PAD: f32 = 8.0;
/// 标题栏左侧组子项间距。
const TITLEBAR_GAP: f32 = 4.0;

/// 渲染标题栏所需的只读快照。
#[derive(Clone)]
pub struct TitleBarData<'a> {
    /// 标题栏高度（逻辑像素），Win11 跟系统标题栏一致。
    pub height: f32,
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
    /// 底部导航布局下，把原顶部导航里的下载入口收进标题栏右侧。
    pub downloads_button: bool,
    /// 下载管理器是否展开。
    pub downloads_open: bool,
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
    /// 手机单栏标题栏右侧的下载入口。
    ToggleDownloads,
    /// 把 egui 自己绘制的可点击区间同步给原生标题栏 hit-test。
    SetClickZones(Vec<(f32, f32)>),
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

    let bar_h = data.height;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, bar_h), egui::Sense::hover());
    let btn_w = 44.0;
    let btn_h = bar_h;
    let close_rect = Rect::from_min_size(
        Pos2::new(rect.right() - btn_w, rect.top()),
        egui::vec2(btn_w, btn_h),
    );
    let max_rect = close_rect.translate(egui::vec2(-btn_w, 0.0));
    let min_rect = max_rect.translate(egui::vec2(-btn_w, 0.0));
    // 没有窗口按钮时，右侧整段都归内容区（Android）：拖动区 / 文本裁剪 / 调试 HUD
    // 都以窗口右缘为界，不能再给根本不存在的三个按钮留 132pt。
    let controls_left = if data.window_controls {
        min_rect.left()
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

    // ── 左侧组──
    // 默认模式：[emoji 状态] TDEEEG
    // titlebar 模式：TDEEEG [w-2.5 占位] [头像 24 + 名称 14] [emoji 状态]
    // 连接异常时两处的 TDEEEG 都换成状态文案 + 三点动画。
    //                 [StoryRingStack 占位]
    let is_titlebar_mode = data.avatar_in_titlebar;
    let cy = rect.center().y;
    let mut x = rect.left() + TITLEBAR_PAD;
    // egui 自绘的可点击区间：同步给原生 WM_NCHITTEST，避免被当成拖动区
    // （对应data-tauri-drag-region-exclude）
    let mut click_zones: Vec<(f32, f32)> = Vec::new();

    // 默认模式：emoji 状态在应用名左侧
    if !is_titlebar_mode {
        if let Some(chip) = emoji_status(ui, x, cy, data) {
            click_zones.push((chip.left(), chip.right()));
            x = chip.right() + TITLEBAR_GAP;
        }
    }

    // 左侧组不能让长名称压到窗口按钮下面：
    // 文本裁剪到按钮区左缘，超出部分直接裁掉；没有窗口按钮（Android）时可用到右缘。
    let text_clip = Rect::from_min_max(rect.left_top(), Pos2::new(controls_left, rect.bottom()));

    // 应用名：text-sm（14pt）font-medium；连接异常时换成状态文案 +
    // 三点动画。
    if let Some(label) = data.connection.filter(|label| !label.is_empty()) {
        let size = connection_status::measure(ui, label, 14.0);
        connection_status::paint(
            ui,
            Pos2::new(x, cy - size.y * 0.5),
            label,
            14.0,
            theme::text_primary(),
            text_clip,
        );
        x += size.x + TITLEBAR_GAP;
    } else {
        let title = ui.painter().layout_no_wrap(
            String::from("TDEEEG"),
            egui::FontId::proportional(14.0),
            theme::text_primary(),
        );
        let title_w = title.size().x;
        ui.painter().with_clip_rect(text_clip).galley(
            Pos2::new(x, cy - title.size().y * 0.5),
            title,
            theme::text_primary(),
        );
        x += title_w + TITLEBAR_GAP;
    }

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
        x = group.right() + TITLEBAR_GAP;

        // 头像组右侧的 emoji 状态
        if let Some(chip) = emoji_status(ui, x, cy, data) {
            group_right = chip.right();
            x = chip.right() + TITLEBAR_GAP;
        }
        click_zones.push((group_left, group_right));
    }

    // 动态叠加占位（StoryRingStack class="ml-1"；默认 / titlebar 两种模式
    // 都显示在左侧组末尾）。接入点见 story_ring::titlebar_story_stack。
    let stack_left = x + 4.0;
    let stack_w = story_stack(ui, stack_left, cy);
    if stack_w > 0.0 {
        click_zones.push((stack_left, stack_left + stack_w));
    }

    // 调试 HUD：紧接左侧组，靠左显示；宽度够就是一行（和标题同字号），
    // 不够才折成两行小字。画在窗口按钮之前，按钮压在它上面。
    if let Some(debug) = data.debug.as_ref() {
        let hud_left = x + 4.0 + stack_w + 20.0;
        debug_hud::paint(ui, rect, hud_left, controls_left, debug);
    }

    // 可点击区间同步给原生标题栏 hit-test
    actions.push(TitleBarAction::SetClickZones(click_zones));

    if data.downloads_button {
        // 桌面窄窗仍带窗口控制按钮：下载钮排在三个窗口按钮左侧，不叠到关闭钮上。
        let right_limit = if data.window_controls {
            rect.right() - btn_w * 3.0
        } else {
            rect.right()
        };
        let rect = Rect::from_center_size(
            Pos2::new(right_limit - 8.0 - 18.0, cy),
            egui::Vec2::splat(36.0),
        );
        let resp = ui.interact(
            rect,
            ui.scope_id().with("titlebar_downloads"),
            egui::Sense::click(),
        );
        if resp.hovered() || data.downloads_open {
            ui.painter().rect_filled(
                rect,
                10.0,
                if data.downloads_open {
                    theme::selected_bg()
                } else {
                    theme::hover_bg()
                },
            );
        }
        icons::paint(
            ui,
            Icon::Download,
            Rect::from_center_size(rect.center(), egui::Vec2::splat(20.0)),
            if data.downloads_open {
                theme::brand()
            } else {
                theme::text_muted()
            },
        );
        if resp.clicked() {
            actions.push(TitleBarAction::ToggleDownloads);
        }
    }

    if !data.native_caption && data.window_controls {
        window_button(ui, min_rect, Icon::Minimize, &mut actions);
        window_button(ui, max_rect, Icon::Maximize, &mut actions);
        window_button(ui, close_rect, Icon::Close, &mut actions);
    }

    actions
}

/// 标题栏 emoji 状态：只有 Premium 用户显示。
///
/// 28×28 圆角热区，内容 22px：有自定义 emoji 状态时画
/// 缓存的 custom emoji，否则画品牌色星标。返回绘制区域；非 Premium 返回 None（不占位）。
/// 未接线：点击会弹出 emoji 状态选择器，egui 的选择器目前只挂在资料页。
fn emoji_status(ui: &Ui, x: f32, cy: f32, data: &TitleBarData<'_>) -> Option<Rect> {
    if !data.premium {
        return None;
    }
    let rect = Rect::from_min_size(Pos2::new(x, cy - 14.0), egui::Vec2::splat(28.0));
    let resp = ui.interact(
        rect,
        ui.scope_id().with("titlebar_emoji_status"),
        egui::Sense::click(),
    );
    if resp.hovered() {
        // hover:bg-blue-500/10（主题色 10%）
        ui.painter()
            .circle_filled(rect.center(), 14.0, theme::brand_soft());
    }
    let icon = Rect::from_center_size(rect.center(), egui::Vec2::splat(22.0));
    let painted = data
        .emoji_status
        .map(|id| crate::ui::components::emoji::paint_cached(ui, id, icon))
        .unwrap_or(false);
    if !painted {
        // PremiumStatusIcon：tgico 星形 glyph，品牌色
        crate::ui::components::tg_icons::paint(
            ui,
            crate::ui::components::tg_icons::TgIcon::Star,
            icon,
            theme::brand(),
        );
    }
    Some(rect)
}

/// 标题栏右侧动态叠加。
///
/// 返回叠加区实际占用宽度（0 = 不显示、不占位）。
fn story_stack(ui: &Ui, x: f32, cy: f32) -> f32 {
    let count = story_ring::snapshot().chips.len();
    let width = story_ring::titlebar_stack_total_width(count);
    if width <= 0.0 {
        return 0.0;
    }
    story_ring::titlebar_story_stack(
        ui,
        Rect::from_min_size(Pos2::new(x, cy - 11.0), egui::vec2(width, 22.0)),
    );
    width
}

/// 自绘窗口按钮（Windows 10 / Linux / macOS；Win11 原生标题栏不画）。
fn window_button(ui: &mut Ui, rect: Rect, icon: Icon, actions: &mut Vec<TitleBarAction>) {
    let id = ui.scope_id().with(("win_btn", icon as u8));
    let resp = ui.interact(rect, id, egui::Sense::click());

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

    if resp.clicked() {
        match icon {
            Icon::Close => actions.push(TitleBarAction::WindowClose),
            Icon::Maximize => actions.push(TitleBarAction::WindowMaximize),
            Icon::Minimize => actions.push(TitleBarAction::WindowMinimize),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(window_controls: bool) -> TitleBarData<'static> {
        TitleBarData {
            height: 32.0,
            native_caption: false,
            window_controls,
            avatar_in_titlebar: false,
            profile_name: "",
            profile_accent: 0,
            profile_photo: None,
            premium: false,
            emoji_status: None,
            connection: None,
            debug: None,
            downloads_button: false,
            downloads_open: false,
            drag_id: egui::Id::unique("title-bar-test-drag"),
        }
    }

    /// 点标题栏右上角（三个窗口按钮中关闭钮的中心）：有窗口按钮时必须关窗；
    /// Android 那种 `window_controls=false` 必须什么都不发生。
    fn click_top_right(window_controls: bool) -> Vec<TitleBarAction> {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let data = data(window_controls);
        let mut state = TitleBarUi::default();
        let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let pos = Pos2::new(800.0 - 22.0, 16.0);

        // 先让指针落在按钮上两帧：egui 的命中测试用的是上一帧的交互区。
        for _ in 0..2 {
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(screen);
            input.events.push(egui::Event::PointerMoved(pos));
            let mut output = ctx.run_ui(input, |ui| {
                let _ = show(ui, &mut state, &data);
            });
            output.textures_delta.clear();
        }

        let mut actions = Vec::new();
        for pressed in [true, false] {
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(screen);
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            let mut output = ctx.run_ui(input, |ui| {
                actions.extend(show(ui, &mut state, &data));
            });
            output.textures_delta.clear();
        }
        actions
    }

    #[test]
    fn window_controls_are_optional_for_touch_fullscreen_platforms() {
        // Windows / Linux / macOS：右上角三个按钮存在，关闭钮能发出 WindowClose。
        let desktop = click_top_right(true);
        assert!(
            desktop
                .iter()
                .any(|action| matches!(action, TitleBarAction::WindowClose)),
            "桌面端右上角关闭钮应发出 WindowClose：{desktop:?}"
        );

        // Android：同一位置的整块窗口控制栏都不存在，点击不能产生任何窗口动作。
        let android = click_top_right(false);
        assert!(
            !android.iter().any(|action| matches!(
                action,
                TitleBarAction::WindowClose
                    | TitleBarAction::WindowMinimize
                    | TitleBarAction::WindowMaximize
            )),
            "没有窗口按钮时不应产生窗口动作：{android:?}"
        );
    }

    /// 下放到对话列表顶部的行复用同一套绘制：右侧下载入口仍要发出 ToggleDownloads，
    /// 且不出现桌面窗口按钮动作。
    #[test]
    fn inline_row_keeps_download_action_without_window_controls() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let mut data = data(false);
        data.downloads_button = true;
        let mut state = TitleBarUi::default();
        let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let pos = Pos2::new(800.0 - 8.0 - 18.0, 16.0);

        for _ in 0..2 {
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(screen);
            input.events.push(egui::Event::PointerMoved(pos));
            let mut output = ctx.run_ui(input, |ui| {
                let _ = show_row(ui, &mut state, &data, false);
            });
            output.textures_delta.clear();
        }

        let mut actions = Vec::new();
        for pressed in [true, false] {
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(screen);
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            let mut output = ctx.run_ui(input, |ui| {
                actions.extend(show_row(ui, &mut state, &data, false));
            });
            output.textures_delta.clear();
        }

        assert!(
            actions
                .iter()
                .any(|action| matches!(action, TitleBarAction::ToggleDownloads)),
            "下放行的下载入口应发出 ToggleDownloads：{actions:?}"
        );
        assert!(
            !actions.iter().any(|action| matches!(
                action,
                TitleBarAction::WindowClose
                    | TitleBarAction::WindowMinimize
                    | TitleBarAction::WindowMaximize
            )),
            "Android 行不应产生窗口按钮动作：{actions:?}"
        );
    }
}
