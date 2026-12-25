//! Effect → 宿主动作的纯函数映射，以及独立窗口标题栏 / 底栏（主次按钮）配色。
//!
//! lifecycle::Manager 只产出与平台无关的 Effect；本模块把 Effect 翻译成
//! App 真正要执行的 HostAction（建独立窗口 / 求值 / 发 TDLib 请求 / 开系统浏览器…），
//! 这样「effect 分发」可以在没有窗口、没有 TDLib 的环境里单测。
//!
//! Mini App 窗口的外壳（40pt 标题栏 + 底栏）由 egui 每帧重画（`shell_ui`）：`WindowChrome`
//! （标题 / 返回按钮 / 配色 / settings 按钮 / 底栏主次按钮，次按钮带 position）是
//! **给 egui 外壳的输入**，平台层只负责 WebView2 子窗口的创建 / 尺寸 / 求值。

use serde_json::Value;

use crate::miniapp::bridge;
use crate::miniapp::lifecycle::{CloseReason, Effect};
use crate::miniapp::platform::{BottomBarChrome, ButtonChrome, WindowChrome};
use crate::miniapp::theme::ThemePalette;

/// 宿主真正要执行的动作。
#[derive(Debug, Clone, PartialEq)]
pub enum HostAction {
    /// 打开独立 Mini App 窗口（位置 / 尺寸由平台层决定）。
    Create {
        launch_id: i64,
        url: String,
        title: String,
    },
    /// 销毁独立窗口。
    Close { launch_id: i64, reason: CloseReason },
    /// 向页面求值（SDK 事件）。
    Evaluate { launch_id: i64, script: String },
    /// 向 TDLib 发请求（sendWebAppData / closeWebApp）。
    Tdlib { request: Value },
    /// 外部链接：App 先确认，再交给系统浏览器。
    OpenExternal { launch_id: i64, url: String },
    /// app 声明了 need_confirmation：宿主弹「确认关闭」。
    ConfirmClose { launch_id: i64 },
    /// 已知事件转发给应用层（支付 / 弹窗 / 生物识别等；本轮只记录，不假装实现）。
    ForwardToApp {
        launch_id: i64,
        name: String,
        data: Value,
    },
    /// 刷新独立窗口标题栏（标题 / 返回按钮 / 配色）。
    Chrome(ChromeState),
}

/// 窗口 Chrome 状态（Effect::Chrome 解析结果）：标题栏 + 底栏主次按钮。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChromeState {
    pub launch_id: i64,
    pub title: String,
    pub back_button: bool,
    pub header_color: Option<u32>,
    pub background_color: Option<u32>,
    pub expanded: bool,
    /// 底栏主按钮（web_app_setup_main_button）。
    pub main_button: Option<ButtonChrome>,
    /// 底栏次按钮（web_app_setup_secondary_button）。
    pub secondary_button: Option<ButtonChrome>,
    /// 底栏背景（web_app_set_bottom_bar_color）；None 回退主题。
    pub bottom_bar_color: Option<u32>,
    /// 标题栏 settings 按钮（web_app_setup_settings_button）。
    pub settings_button: bool,
}

/// 标题栏实际配色（0xRRGGBB）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChromeColors {
    pub background: u32,
    pub foreground: u32,
}

impl ChromeState {
    /// 标题栏配色：app 指定的 header 色优先，其次主题 header 色；前景按亮度取黑/白。
    pub fn colors(&self, palette: ThemePalette) -> ChromeColors {
        let background = self.header_color.unwrap_or(palette.header_background);
        ChromeColors {
            background,
            foreground: ThemePalette::contrast_on(background),
        }
    }

    /// 转成平台层的窗口标题栏状态（返回按钮 = app 声明 或 导航历史，由 App 补）。
    pub fn window_chrome(&self, palette: ThemePalette, dark: bool) -> WindowChrome {
        let colors = self.colors(palette);
        WindowChrome {
            launch_id: self.launch_id,
            title: if self.title.trim().is_empty() {
                "Mini App".to_owned()
            } else {
                self.title.clone()
            },
            show_avatar: true,
            footer: None,
            back_visible: self.back_button,
            background: colors.background,
            foreground: colors.foreground,
            dark,
            settings_visible: self.settings_button,
            bottom_bar: BottomBarChrome {
                main: self.main_button.clone(),
                secondary: self.secondary_button.clone(),
                background: self.bottom_bar_color,
            },
        }
    }
}

/// 把一串 Effect 翻译成宿主动作（顺序与 effects 一致）。
pub fn actions_for_effects(effects: &[Effect]) -> Vec<HostAction> {
    effects
        .iter()
        .map(|effect| match effect {
            Effect::CreateWindow {
                launch_id,
                url,
                title,
            } => HostAction::Create {
                launch_id: *launch_id,
                url: url.clone(),
                title: title.clone(),
            },
            Effect::CloseWindow { launch_id, reason } => HostAction::Close {
                launch_id: *launch_id,
                reason: *reason,
            },
            Effect::PageEvent {
                launch_id,
                name,
                data,
            } => HostAction::Evaluate {
                launch_id: *launch_id,
                script: bridge::receive_event_script(name, data),
            },
            Effect::Tdlib { request } => HostAction::Tdlib {
                request: request.clone(),
            },
            Effect::OpenExternal { launch_id, url } => HostAction::OpenExternal {
                launch_id: *launch_id,
                url: url.clone(),
            },
            Effect::ConfirmClose { launch_id } => HostAction::ConfirmClose {
                launch_id: *launch_id,
            },
            Effect::ForwardToApp {
                launch_id,
                name,
                data,
            } => HostAction::ForwardToApp {
                launch_id: *launch_id,
                name: name.clone(),
                data: data.clone(),
            },
            Effect::Chrome {
                launch_id,
                title,
                back_button,
                header_color,
                background_color,
                expanded,
                main_button,
                secondary_button,
                bottom_bar_color,
                settings_button,
            } => HostAction::Chrome(ChromeState {
                launch_id: *launch_id,
                title: title.clone(),
                back_button: *back_button,
                header_color: *header_color,
                background_color: *background_color,
                expanded: *expanded,
                main_button: main_button.clone(),
                secondary_button: secondary_button.clone(),
                bottom_bar_color: *bottom_bar_color,
                settings_button: *settings_button,
            }),
        })
        .collect()
}
