//! Telegram Mini App 宿主核心（平台无关）。
//!
//! 本模块把 Mini App 从「第三方页面」到「原生窗口」的所有可在无窗口、无 TDLib
//! 环境里测试的部分集中起来，平台 WebView 由 platform::WebViewHost 抽象：
//!
//! - policy：启动 URL / origin 校验、运行期导航分类（同源放行 / 外部确认 / 拦截）；
//! - lifecycle：会话状态机（安全模式确认、重复 launch 去重、容量、关闭流程、
//!   sendWebAppData 一次性、updateWebAppMessageSent 收窗）、页面事件处理、
//!   Effect 副作用清单（底栏主次按钮 / open_tg_link / 支付转发都在这里定语义）；
//! - bridge：兼容的 SDK 桥线格式（两种）、事件白名单、频率限制、注入脚本
//! - theme：TDLib themeParameters（0xRRGGBB，发给 TDLib）与 WebApp SDK themeParams
//!   （"#rrggbb"，发给页面）两种形状；
//! - platform：WebView2 运行时 / WebView2Loader.dll 探测、WebViewHost trait，以及外壳
//!   （标题栏 / 底栏，主次按钮 + 次按钮 position）的纯数据契约；
//! - shell_ui：Mini App 窗口的 egui 外壳（40pt 标题栏 + 底栏按钮），与主窗口共用主题/字体；
//! - effects：Effect → 宿主动作（HostAction）的纯函数映射，可脱离窗口单测。
//!
//!
//! | 能力 | 本仓库 |
//! |------|--------|
//! | 窗口/标题栏 | platform::WebViewHost（Windows：**独立顶层窗口** + 自绘 40pt 标题栏 + 独立消息泵线程；Android：原生 `MiniAppSheet` 抽屉 Activity + JNI；其它平台 UnavailableHost / wry） |
//! | 页面 -> 宿主 | bridge::parse_page_message + Manager::page_message |
//! | 宿主 -> 页面 | bridge::receive_event_script |
//! | 打开链路 | open_web_app_request / main_web_app_request / web_app_link_url_request |
//! | 导航安全 | policy::classify_navigation（https 公网 + 同源 + 拦截内部/内网） |
//! | 关闭/发数据 | lifecycle::Manager（Effect 化，可单测） |
//! | 安全模式 | lifecycle::LockdownRules（每次确认，不认信任名单） |
//!
//! 平台后端：Windows = webview2（egui 独立窗口 + WebView2 子窗口）；Android = android
//! （Kotlin `MiniAppSheet` 抽屉 Activity，标题栏 / 菜单 / 底栏由 Kotlin 画，Rust 经 JNI
//! 启动、求值、同步 Chrome 状态并消费 Companion 回调队列）；wry-backend = wry_host。
//!
//! 集成契约（给 UI / 平台层）：
//! 1. App 启动时 Host::new(当前主题调色板) 一次（或 with_backend 注入探测结果）；
//! 2. 打开入口（资料页 Bot 主 Mini App / 内联按钮 / t.me 链接）先发 TDLib 请求
//!    （open_web_app_request 等），拿到 webAppInfo 后用
//!    open_request_from_web_app_info 转成 OpenRequest，再调
//!    Host::request_open(req, lockdown_rules)；
//! 3. 依次执行返回的 effects：CreateWindow 交给 platform 层建 WebView；PageEvent
//!    交给 platform::WebViewHost::evaluate(bridge::receive_event_script(..))；
//!    Chrome 刷新宿主标题栏 / 底栏按钮；OpenExternal 确认后打开（外部链接 / t.me 站内
//!    链接都走这条）；Tdlib 发请求；ForwardToApp 交应用层处理支付（slug）/ 弹窗 /
//!    剪贴板 / 自定义方法等；
//! 4. 页面消息交给 Host::page_message(launch_id, raw, viewport, now_ms)；
//!    加载完成调 on_page_loaded；窗口关闭调 user_close；TDLib updateWebAppMessageSent
//!    调 on_web_app_message_sent；退出调 shutdown。

pub mod bridge;
// Android 原生抽屉后端只在 Android 编译。
#[cfg(target_os = "android")]
pub mod android;
pub mod effects;
pub mod lifecycle;
pub mod native_frame;
pub mod native_window;
pub mod platform;
pub mod policy;
pub mod shell_ui;
pub mod theme;
#[cfg(windows)]
pub mod webview2;
#[cfg(feature = "wry-backend")]
pub mod wry_host;

use serde_json::{json, Value};

pub use effects::{actions_for_effects, ChromeColors, ChromeState, HostAction};
pub use lifecycle::{
    CloseReason, Effect, LockdownRules, Manager, OpenDecision, OpenReject, OpenRequest, OpenStatus,
    Phase, SessionView, Viewport, APPLICATION_NAME, MAX_SESSIONS,
};
pub use platform::{
    assess, assess_with_embedded, initial_window_placement, loader_embedded, viewport_initial_size,
    Backend, BackendStatus, BottomBarChrome, ButtonChrome, HostEvent, SecondaryButtonPosition,
    UnavailableHost, WebViewCreate, WebViewHost, WindowChrome, WindowPlacement, WindowRect,
    MAX_INITIAL_SIZE, MIN_WINDOW_SIZE,
};
pub use policy::{MiniAppUrl, NavBlock, Navigation, Origin, UrlError};
pub use theme::ThemePalette;
#[cfg(feature = "wry-backend")]
pub use wry_host::WryHost;

/// Mini App 宿主：会话状态机 + 已探测的后端 + 当前主题。
pub struct Host {
    manager: Manager,
    backend: BackendStatus,
    palette: ThemePalette,
}

impl Host {
    /// 启动时探测平台后端（无副作用；不可用时 request_open 会带原因拒绝）。
    pub fn new(palette: ThemePalette) -> Self {
        Self::with_backend(palette, BackendStatus::detect())
    }

    /// 注入后端状态（测试 / 未来由 WebView2 后端在启动时提供）。
    pub fn with_backend(palette: ThemePalette, backend: BackendStatus) -> Self {
        Self {
            manager: Manager::new(),
            backend,
            palette,
        }
    }

    pub fn backend(&self) -> &BackendStatus {
        &self.backend
    }

    pub fn palette(&self) -> ThemePalette {
        self.palette
    }

    pub fn manager(&self) -> &Manager {
        &self.manager
    }

    pub fn request_open(&mut self, request: OpenRequest, rules: LockdownRules) -> OpenDecision {
        self.manager.request_open(request, rules, &self.backend)
    }

    pub fn confirm_open(&mut self, token: u64) -> OpenDecision {
        self.manager.confirm_open(token)
    }

    pub fn cancel_open(&mut self, token: u64) -> bool {
        self.manager.cancel_open(token)
    }

    pub fn page_message(
        &mut self,
        launch_id: i64,
        raw: &str,
        viewport: Viewport,
        now_ms: u64,
    ) -> Vec<Effect> {
        self.manager
            .page_message(launch_id, raw, self.palette, viewport, now_ms)
    }

    pub fn on_page_loaded(&mut self, launch_id: i64, viewport: Viewport) -> Vec<Effect> {
        self.manager
            .on_page_loaded(launch_id, self.palette, viewport)
    }

    pub fn on_web_app_message_sent(&mut self, launch_id: i64) -> Vec<Effect> {
        self.manager.on_web_app_message_sent(launch_id)
    }

    pub fn user_close(&mut self, launch_id: i64) -> Vec<Effect> {
        self.manager.user_close(launch_id)
    }

    pub fn shutdown(&mut self) -> Vec<Effect> {
        self.manager.shutdown()
    }

    pub fn navigation(&self, launch_id: i64, target: &str) -> Navigation {
        self.manager.navigation(launch_id, target)
    }

    pub fn session_view(&self, launch_id: i64) -> Option<SessionView> {
        self.manager.session_view(launch_id)
    }
}

/// TDLib openWebApp（内联按钮入口）：返回 webAppInfo，launch_id 参与生命周期。
pub fn open_web_app_request(request: &OpenRequest, palette: ThemePalette) -> Value {
    json!({
        "@type": "openWebApp",
        "chat_id": request.chat_id,
        "bot_user_id": request.bot_user_id,
        "url": request.url,
        // TDLib 1.8.69 的 openWebApp 要求 topic_id / reply_to 字段（无主题 / 非回复时传 null）。
        "topic_id": null,
        "reply_to": null,
        "parameters": palette.open_parameters(APPLICATION_NAME),
    })
}

/// TDLib getMainWebApp（bot 主 Mini App / t.me/bot?startapp= 链接入口）。
/// 没有 launch_id，不参与 updateWebAppMessageSent 生命周期。
pub fn main_web_app_request(
    chat_id: i64,
    bot_user_id: i64,
    start_parameter: &str,
    palette: ThemePalette,
) -> Value {
    json!({
        "@type": "getMainWebApp",
        "chat_id": chat_id,
        "bot_user_id": bot_user_id,
        "start_parameter": start_parameter,
        "parameters": palette.open_parameters(APPLICATION_NAME),
    })
}

/// TDLib getWebAppLinkUrl（t.me/bot/app 链接入口）。
/// 链接入口不代用户授权「bot 给我发消息」（allow_write_access = false），app 需要时
/// 自己发 requestWriteAccess（经 ForwardToApp 交给应用层）。
pub fn web_app_link_url_request(
    chat_id: i64,
    bot_user_id: i64,
    web_app_short_name: &str,
    start_parameter: &str,
    palette: ThemePalette,
) -> Value {
    json!({
        "@type": "getWebAppLinkUrl",
        "chat_id": chat_id,
        "bot_user_id": bot_user_id,
        "web_app_short_name": web_app_short_name,
        "start_parameter": start_parameter,
        "allow_write_access": false,
        "parameters": palette.open_parameters(APPLICATION_NAME),
    })
}

/// TDLib 的 int64 在 JSON 里可能是数字也可能是字符串。
fn as_i64(value: &Value) -> Option<i64> {
    if let Some(number) = value.as_i64() {
        return Some(number);
    }
    value.as_str()?.parse().ok()
}

/// 把 TDLib openWebApp / getMainWebApp 返回的 webAppInfo 转成 OpenRequest。
///
/// 兼容两种历史形状：url 直接是字符串（新 TDLib 1.8.x），或 url 是带 url 字段的
/// 对象（/按 res.url.url 取）。launch_id / bot_user_id / chat_id 允许
/// 是数字或字符串。
pub fn open_request_from_web_app_info(
    info: &Value,
    title: impl Into<String>,
    button_text: impl Into<String>,
) -> Option<OpenRequest> {
    let url = web_app_url_of(info)?;
    Some(OpenRequest {
        url,
        launch_id: info.get("launch_id").and_then(as_i64).unwrap_or(0),
        bot_user_id: info.get("bot_user_id").and_then(as_i64).unwrap_or(0),
        chat_id: info.get("chat_id").and_then(as_i64).unwrap_or(0),
        avatar_chat_id: 0,
        title: title.into(),
        button_text: button_text.into(),
    })
}

/// 从 webAppInfo / mainWebApp / webAppUrl 三种返回形状里取 URL。
///
/// - webAppInfo / mainWebApp：url 是 webAppUrl 对象（取 url.url）；
/// - webAppUrl：url 直接是字符串；
/// - 兼容个别版本把 url 直接写成字符串的 webAppInfo。
fn web_app_url_of(info: &Value) -> Option<String> {
    match info.get("url")? {
        Value::String(raw) => Some(raw.clone()),
        other => other.get("url")?.as_str().map(str::to_owned),
    }
}

/// TDLib getMainWebApp 返回的 mainWebApp（bot 主 Mini App，无 launch_id）。
pub fn open_request_from_main_web_app(
    info: &Value,
    bot_user_id: i64,
    chat_id: i64,
    title: impl Into<String>,
    button_text: impl Into<String>,
) -> Option<OpenRequest> {
    let url = web_app_url_of(info)?;
    Some(OpenRequest {
        url,
        launch_id: 0,
        bot_user_id,
        chat_id,
        avatar_chat_id: 0,
        title: title.into(),
        button_text: button_text.into(),
    })
}

/// TDLib getWebAppLinkUrl 返回的 webAppUrl（t.me/bot/app 链接，无 launch_id）。
pub fn open_request_from_web_app_url(
    info: &Value,
    bot_user_id: i64,
    chat_id: i64,
    title: impl Into<String>,
    button_text: impl Into<String>,
) -> Option<OpenRequest> {
    open_request_from_main_web_app(info, bot_user_id, chat_id, title, button_text)
}
