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
// Android 原生抽屉后端的 JNI 部分只在 Android 编译；纯状态 / 载荷逻辑在桌面单测里也编译。
#[cfg(any(target_os = "android", test))]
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

    /// 主题切换时更新（下一次 theme_changed / 新窗口使用新调色板）。
    pub fn set_palette(&mut self, palette: ThemePalette) {
        self.palette = palette;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::miniapp::lifecycle::{CloseReason, OpenStatus};
    use crate::miniapp::platform::{Backend, BackendStatus};

    fn palette() -> ThemePalette {
        ThemePalette::dark()
    }

    fn available() -> BackendStatus {
        BackendStatus {
            backend: Backend::WebView2,
            runtime_version: Some("158.0.4370.45".to_owned()),
            loader_present: true,
            reason: None,
        }
    }

    fn open_to_ready(host: &mut Host, launch_id: i64) {
        let request = OpenRequest {
            url: "https://app.example/start".to_owned(),
            launch_id,
            bot_user_id: 42,
            chat_id: 7,
            title: "Demo".to_owned(),
            button_text: "Open".to_owned(),
        };
        let decision = host.request_open(request, LockdownRules::default());
        assert!(decision.is_launching(), "{:?}", decision.status);
        host.on_page_loaded(launch_id, Viewport::new(420, 640, false));
    }

    #[test]
    fn tdlib_requests_carry_theme_parameters() {
        let request = OpenRequest {
            url: "https://app.example/x".to_owned(),
            launch_id: 9,
            bot_user_id: 42,
            chat_id: 7,
            title: "Demo".to_owned(),
            button_text: "Open".to_owned(),
        };
        let open = open_web_app_request(&request, palette());
        assert_eq!(open["@type"], "openWebApp");
        assert_eq!(open["chat_id"], 7);
        assert_eq!(open["bot_user_id"], 42);
        assert_eq!(open["url"], "https://app.example/x");
        // TDLib 1.8.69 的 openWebApp 必含 topic_id / reply_to（无主题时 null）。
        assert!(open.get("topic_id").is_some_and(Value::is_null));
        assert!(open.get("reply_to").is_some_and(Value::is_null));
        // // TDLib JSON 的对象标签是 "@type"：getMainWebApp 的
        // parameters 是 webAppOpenParameters 变体，缺 @type 会被 TDLib 直接 400 拒绝。
        assert_eq!(open["parameters"]["@type"], "webAppOpenParameters");
        assert_eq!(open["parameters"]["theme"]["@type"], "themeParameters");
        assert_eq!(open["parameters"]["theme"]["background_color"], 0x1e293b);
        assert_eq!(open["parameters"]["application_name"], "tdeeeg");
        assert_eq!(
            open["parameters"]["mode"]["@type"],
            "webAppOpenModeFullSize"
        );

        let main = main_web_app_request(0, 42, "startarg", palette());
        assert_eq!(main["@type"], "getMainWebApp");
        assert_eq!(main["start_parameter"], "startarg");
        assert!(main.get("launch_id").is_none());

        let link = web_app_link_url_request(0, 42, "shop", "p1", palette());
        assert_eq!(link["@type"], "getWebAppLinkUrl");
        assert_eq!(link["web_app_short_name"], "shop");
        assert_eq!(link["start_parameter"], "p1");
        assert_eq!(link["allow_write_access"], false);
    }

    #[test]
    fn web_app_info_parses_both_shapes() {
        let modern = json!({
            "launch_id": "123",
            "url": "https://app.example/x",
            "bot_user_id": 42,
        });
        let request = open_request_from_web_app_info(&modern, "T", "B").unwrap();
        assert_eq!(request.launch_id, 123);
        assert_eq!(request.url, "https://app.example/x");
        assert_eq!(request.bot_user_id, 42);

        let legacy = json!({
            "launch_id": 456,
            "url": { "url": "https://app.example/y" },
            "bot_user_id": "77",
            "chat_id": 9,
        });
        let request = open_request_from_web_app_info(&legacy, "T", "B").unwrap();
        assert_eq!(request.launch_id, 456);
        assert_eq!(request.url, "https://app.example/y");
        assert_eq!(request.bot_user_id, 77);
        assert_eq!(request.chat_id, 9);
        assert_eq!(request.title, "T");
        assert_eq!(request.button_text, "B");

        assert!(open_request_from_web_app_info(&json!({}), "T", "B").is_none());
        assert!(open_request_from_web_app_info(&json!({ "url": 1 }), "T", "B").is_none());
    }

    #[test]
    fn main_web_app_and_link_url_build_link_requests() {
        // getMainWebApp 返回 { url: { url, require_same_origin }, mode }
        let main = json!({
            "url": { "url": "https://app.example/main", "require_same_origin": true },
            "mode": { "@type": "webAppOpenModeFullSize" }
        });
        let request = open_request_from_main_web_app(&main, 42, 0, "Bot", "").unwrap();
        assert_eq!(request.url, "https://app.example/main");
        assert_eq!(request.launch_id, 0);
        assert_eq!(request.bot_user_id, 42);
        assert_eq!(request.chat_id, 0);
        assert_eq!(request.button_text, "");
        assert!(request.button_text.is_empty());

        // getWebAppLinkUrl 返回 webAppUrl：{ url: "https://...", require_same_origin }
        let link = json!({ "url": "https://app.example/shop", "require_same_origin": false });
        let request = open_request_from_web_app_url(&link, 42, 9, "Shop", "Open").unwrap();
        assert_eq!(request.url, "https://app.example/shop");
        assert_eq!(request.launch_id, 0);
        assert_eq!(request.chat_id, 9);

        // 空 URL / 结构不对 → None（调用方必须报错，不能假成功）。
        assert!(open_request_from_main_web_app(&json!({}), 42, 0, "T", "B").is_none());
        assert!(open_request_from_main_web_app(&json!({ "url": {} }), 42, 0, "T", "B").is_none());
        assert!(open_request_from_web_app_url(&json!({ "url": "" }), 42, 0, "T", "B").is_some());
        // 空字符串会走到 OpenRequest，request_open 再用 policy 拒绝（不在这里吞掉）。
        assert_eq!(
            open_request_from_web_app_url(&json!({ "url": "" }), 42, 0, "T", "B")
                .unwrap()
                .url,
            ""
        );
    }

    #[test]
    fn host_end_to_end_lifecycle() {
        let mut host = Host::with_backend(palette(), available());
        open_to_ready(&mut host, 5);
        assert_eq!(host.session_view(5).unwrap().phase, super::Phase::Active);

        let effects = host.page_message(
            5,
            r#"["web_app_data_send", "{\"data\":\"hello\"}"]"#,
            Viewport::default(),
            10,
        );
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Tdlib { request } if request["@type"] == "sendWebAppData"
        )));

        // updateWebAppMessageSent 收窗（launch_id 匹配才收）。
        let effects = host.on_web_app_message_sent(5);
        assert!(host.session_view(5).is_none());
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Tdlib { request } if request["@type"] == "closeWebApp"
                && request["web_app_launch_id"] == 5
        )));
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::CloseWindow {
                reason: CloseReason::DataSent,
                ..
            }
        )));
    }

    #[test]
    fn host_rejects_with_reason_when_backend_unavailable() {
        let mut host = Host::with_backend(
            palette(),
            BackendStatus {
                backend: Backend::None,
                runtime_version: None,
                loader_present: false,
                reason: Some("没有可用的 WebView 后端".to_owned()),
            },
        );
        let request = OpenRequest::from_url("https://app.example/");
        let decision = host.request_open(request, LockdownRules::default());
        assert!(matches!(decision.status, OpenStatus::Rejected(_)));
        assert_eq!(
            decision.reject_reason().as_deref(),
            Some("没有可用的 WebView 后端")
        );
    }

    #[test]
    fn host_lockdown_consent_roundtrip() {
        let mut host = Host::with_backend(palette(), available());
        let rules = LockdownRules {
            enabled: true,
            confirm_mini_apps: true,
        };
        let decision = host.request_open(OpenRequest::from_url("https://app.example/"), rules);
        let token = match decision.status {
            OpenStatus::NeedsConsent { token } => token,
            other => panic!("应要求确认: {other:?}"),
        };
        assert!(host.session_view(0).is_some());
        let confirmed = host.confirm_open(token);
        assert!(confirmed
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::CreateWindow { launch_id: 0, .. })));
        assert_eq!(host.session_view(0).unwrap().phase, super::Phase::Launching);
    }

    #[test]
    fn host_navigation_policy_applies() {
        let mut host = Host::with_backend(palette(), available());
        open_to_ready(&mut host, 5);
        assert_eq!(
            host.navigation(5, "https://app.example/inner"),
            Navigation::Allow
        );
        assert!(matches!(
            host.navigation(5, "http://app.example/inner"),
            Navigation::Block(_)
        ));
    }
}
