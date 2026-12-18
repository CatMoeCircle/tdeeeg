//! Mini App 生命周期状态机。
//!
//! 状态机把「UI 副作用」抽象成 Effect 枚举，宿主只负责执行，本身可在无窗口、无
//! TDLib 的单元测试里完整驱动。
//!
//! 流程（WebApp 协议）：
//! 1. 请求打开：校验 URL（policy）→ 校验 WebView 后端 → 容量 → 安全模式确认；
//! 2. 建窗（CreateWindow）→ 页面加载完成（on_page_loaded）→ Active，并补发
//!    theme_changed / viewport_changed；
//! 3. 页面事件：主题 / 视口 / 展开 / 返回键 / 标题栏配色 / 底栏主次按钮（含次按钮
//!    position: left/top/right/bottom）由宿主自答，发数据走 TDLib sendWebAppData
//! （只允许一次，且必须有点击按钮的文案）
//!    "https://t.me" + path_full 交 OpenExternal（仍先确认再打开），web_app_open_link
//!    走同一套导航分类；支付（web_app_open_invoice）等其它已知事件转发给应用层
//!    （ForwardToApp，带 slug，不伪造支付成功回执）；
//! 4. 关闭：页面主动关闭、用户关闭（可被 app 的 closing behavior 拦截一次）、
//!    updateWebAppMessageSent（app 已把数据发到聊天）、同 launch 重新打开、进程退出；
//!    关闭时 launch_id > 0 的回执 closeWebApp，launch_id == 0（链接入口 / 主
//! Mini App）不参与该生命周期。
//!
//! 安全模式（lockdown）：开启且勾选「确认 Mini App」时，每次启动都要确认，
//! 且不采信 updateTrustedMiniAppBots 的信任名单。

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::miniapp::bridge::{self, ParsedEvent, RateLimiter};
use crate::miniapp::platform::{BackendStatus, ButtonChrome, SecondaryButtonPosition};
use crate::miniapp::policy::{self, MiniAppUrl, Navigation, Origin, UrlError};
use crate::miniapp::theme::{self, ThemePalette};

/// 同时打开的 Mini App 上限（安全阀；未限制，正常使用远小于此值）。
pub const MAX_SESSIONS: usize = 8;
/// 下发给 TDLib 的应用名。
pub const APPLICATION_NAME: &str = "tdeeeg";

/// 安全模式（lockdown）快照，调用方从 settings 里取。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LockdownRules {
    pub enabled: bool,
    pub confirm_mini_apps: bool,
}

impl LockdownRules {
    /// 每次启动是否必须先弹确认框。
    pub fn requires_consent(self) -> bool {
        self.enabled && self.confirm_mini_apps
    }
}

/// 一次 Mini App 启动请求（由 TDLib openWebApp / getMainWebApp / getWebAppLinkUrl 的结果组装）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenRequest {
    pub url: String,
    /// TDLib launch_id；链接入口 / 主 Mini App 为 0。
    pub launch_id: i64,
    pub bot_user_id: i64,
    /// 打开上下文聊天；secret chat 在上游会被置 0。
    pub chat_id: i64,
    pub title: String,
    /// 触发按钮的文案：sendWebAppData 必须带它，空字符串表示 app 不能发数据。
    pub button_text: String,
}

impl OpenRequest {
    /// 便捷构造：只关心 URL（测试 / 链接入口用）。
    pub fn from_url(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            title: "Mini App".to_owned(),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// 等用户确认（安全模式）
    Consent,
    /// 已决定建窗，等待页面加载
    Launching,
    /// 页面已加载
    Active,
    /// 用户点了关闭，等 app 回应（closing behavior need_confirmation）
    Closing,
}

/// 宿主视口信息（由窗口尺寸换算，逻辑像素）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
    pub is_expanded: bool,
    pub is_state_stable: bool,
}

impl Viewport {
    pub fn new(width: u32, height: u32, is_expanded: bool) -> Self {
        Self {
            width,
            height,
            is_expanded,
            is_state_stable: true,
        }
    }
}

/// 会话快照（UI / 标题栏读取用，不带内部限流器）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionView {
    pub launch_id: i64,
    pub bot_user_id: i64,
    pub chat_id: i64,
    pub title: String,
    pub button_text: String,
    pub url: String,
    pub origin: Origin,
    pub phase: Phase,
    pub close_confirmation: bool,
    pub back_button: bool,
    pub data_sent: bool,
    pub expanded: bool,
    pub header_color: Option<u32>,
    pub background_color: Option<u32>,
}

pub struct Session {
    pub launch_id: i64,
    pub bot_user_id: i64,
    pub chat_id: i64,
    pub title: String,
    pub button_text: String,
    pub url: String,
    pub origin: Origin,
    pub phase: Phase,
    pub close_confirmation: bool,
    pub back_button: bool,
    pub data_sent: bool,
    pub expanded: bool,
    pub header_color: Option<u32>,
    pub background_color: Option<u32>,
    pub viewport: Viewport,
    /// 底栏主按钮（web_app_setup_main_button；None = 不显示）。
    pub main_button: Option<ButtonChrome>,
    /// 底栏次按钮（web_app_setup_secondary_button；None = 不显示）。
    pub secondary_button: Option<ButtonChrome>,
    /// 标题栏 settings 按钮（web_app_setup_settings_button）。
    pub settings_button: bool,
    /// 底栏背景（web_app_set_bottom_bar_color）。
    pub bottom_bar_color: Option<u32>,
    /// 全屏态（web_app_request_fullscreen / exit_fullscreen 记账）。
    pub fullscreen: bool,
    /// 窗口可见态（visibility_changed 记账）。
    pub visible: bool,
    rate: RateLimiter,
    pending_token: Option<u64>,
}

impl Session {
    pub fn view(&self) -> SessionView {
        SessionView {
            launch_id: self.launch_id,
            bot_user_id: self.bot_user_id,
            chat_id: self.chat_id,
            title: self.title.clone(),
            button_text: self.button_text.clone(),
            url: self.url.clone(),
            origin: self.origin.clone(),
            phase: self.phase,
            close_confirmation: self.close_confirmation,
            back_button: self.back_button,
            data_sent: self.data_sent,
            expanded: self.expanded,
            header_color: self.header_color,
            background_color: self.background_color,
        }
    }
}

/// 打开请求被拒绝的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenReject {
    InvalidLaunchId,
    InvalidUrl(UrlError),
    BackendUnavailable(String),
    TooManySessions,
    ConsentExpired,
}

impl OpenReject {
    /// 面向用户的失败文案。
    pub fn reason_zh(&self) -> String {
        match self {
            OpenReject::InvalidLaunchId => "Mini App 启动 ID 无效".to_owned(),
            OpenReject::InvalidUrl(e) => e.reason_zh().to_owned(),
            OpenReject::BackendUnavailable(reason) => reason.clone(),
            OpenReject::TooManySessions => "同时打开的 Mini App 过多".to_owned(),
            OpenReject::ConsentExpired => "Mini App 启动确认已过期".to_owned(),
        }
    }
}

/// 打开请求的处理结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenStatus {
    /// 已决定建窗（执行 effects 即可）。
    Launching,
    /// 需要先弹安全模式确认；确认后调 confirm_open(token)。
    NeedsConsent {
        token: u64,
    },
    Rejected(OpenReject),
}

/// 会话关闭原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    PageRequested,
    UserRequested,
    DataSent,
    SessionReplaced,
    HostShutdown,
}

/// 状态机产出的副作用，由平台宿主执行。
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// 创建承载页面 + 标题栏的宿主窗口（WebView2 后端会在这里建子 webview）。
    CreateWindow {
        launch_id: i64,
        url: String,
        title: String,
    },
    /// 销毁宿主窗口。
    CloseWindow { launch_id: i64, reason: CloseReason },
    /// 向页面求值一个 SDK 事件（theme_changed / viewport_changed）。
    PageEvent {
        launch_id: i64,
        name: &'static str,
        data: Value,
    },
    /// 刷新宿主标题栏（返回键显隐 / 标题 / 配色 / 展开态 / 底栏按钮）。
    Chrome {
        launch_id: i64,
        title: String,
        back_button: bool,
        header_color: Option<u32>,
        background_color: Option<u32>,
        expanded: bool,
        main_button: Option<ButtonChrome>,
        secondary_button: Option<ButtonChrome>,
        bottom_bar_color: Option<u32>,
        settings_button: bool,
    },
    /// 请 UI 弹「关闭确认」（app 声明了 need_confirmation）。
    ConfirmClose { launch_id: i64 },
    /// 打开系统浏览器（外部 https 链接，需调用方先向用户确认）。
    OpenExternal { launch_id: i64, url: String },
    /// 向 TDLib 发送请求（sendWebAppData / closeWebApp）。
    Tdlib { request: Value },
    /// 已校验的已知事件转发给应用层（支付 / 弹窗 / 生物识别等）。
    ForwardToApp {
        launch_id: i64,
        name: String,
        data: Value,
    },
}

/// 一次打开请求的处理结果 + 需要执行的副作用。
#[derive(Debug, Clone, PartialEq)]
pub struct OpenDecision {
    pub status: OpenStatus,
    pub effects: Vec<Effect>,
}

impl OpenDecision {
    pub fn is_launching(&self) -> bool {
        matches!(self.status, OpenStatus::Launching)
    }

    pub fn reject_reason(&self) -> Option<String> {
        match &self.status {
            OpenStatus::Rejected(reject) => Some(reject.reason_zh()),
            _ => None,
        }
    }
}

fn rejected(reject: OpenReject) -> OpenDecision {
    OpenDecision {
        status: OpenStatus::Rejected(reject),
        effects: Vec::new(),
    }
}

/// 宿主级会话管理器（一个 App 一个实例；线程模型由调用方决定）。
pub struct Manager {
    sessions: BTreeMap<i64, Session>,
    pending: BTreeMap<u64, i64>,
    next_token: u64,
    trusted_bots: Vec<i64>,
}

impl Default for Manager {
    fn default() -> Self {
        Self::new()
    }
}

impl Manager {
    pub fn new() -> Self {
        Self {
            sessions: BTreeMap::new(),
            pending: BTreeMap::new(),
            next_token: 1,
            trusted_bots: Vec::new(),
        }
    }

    pub fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.sessions.values()
    }

    pub fn session(&self, launch_id: i64) -> Option<&Session> {
        self.sessions.get(&launch_id)
    }

    pub fn session_view(&self, launch_id: i64) -> Option<SessionView> {
        self.sessions.get(&launch_id).map(Session::view)
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// updateTrustedMiniAppBots 的信任名单（仅用于免免责声明提示，不绕过安全模式）。
    pub fn set_trusted_bots(&mut self, bots: Vec<i64>) {
        self.trusted_bots = bots;
    }

    pub fn is_trusted(&self, bot_user_id: i64) -> bool {
        self.trusted_bots.contains(&bot_user_id)
    }

    /// 请求打开一个 Mini App。返回的 effects 必须按顺序执行。
    pub fn request_open(
        &mut self,
        req: OpenRequest,
        rules: LockdownRules,
        backend: &BackendStatus,
    ) -> OpenDecision {
        if req.launch_id < 0 {
            return rejected(OpenReject::InvalidLaunchId);
        }
        let url = match MiniAppUrl::parse(&req.url) {
            Ok(url) => url,
            Err(err) => return rejected(OpenReject::InvalidUrl(err)),
        };
        if !backend.available() {
            return rejected(OpenReject::BackendUnavailable(backend.reason_zh()));
        }
        if !self.sessions.contains_key(&req.launch_id) && self.sessions.len() >= MAX_SESSIONS {
            return rejected(OpenReject::TooManySessions);
        }

        let mut effects = Vec::new();
        // 同一 launch 重复打开
        if let Some(old) = self.sessions.remove(&req.launch_id) {
            effects.extend(close_effects(&old, CloseReason::SessionReplaced));
        }

        let mut session = Session {
            launch_id: req.launch_id,
            bot_user_id: req.bot_user_id,
            chat_id: req.chat_id,
            title: if req.title.trim().is_empty() {
                "Mini App".to_owned()
            } else {
                req.title
            },
            button_text: req.button_text,
            url: url.as_string(),
            origin: url.origin(),
            phase: Phase::Launching,
            close_confirmation: false,
            back_button: false,
            data_sent: false,
            expanded: false,
            header_color: None,
            background_color: None,
            viewport: Viewport::default(),
            main_button: None,
            secondary_button: None,
            settings_button: false,
            bottom_bar_color: None,
            fullscreen: false,
            visible: true,
            rate: RateLimiter::default(),
            pending_token: None,
        };

        if rules.requires_consent() {
            let token = self.next_token;
            self.next_token += 1;
            session.phase = Phase::Consent;
            session.pending_token = Some(token);
            self.pending.insert(token, req.launch_id);
            self.sessions.insert(req.launch_id, session);
            OpenDecision {
                status: OpenStatus::NeedsConsent { token },
                effects,
            }
        } else {
            effects.push(Effect::CreateWindow {
                launch_id: session.launch_id,
                url: session.url.clone(),
                title: session.title.clone(),
            });
            self.sessions.insert(req.launch_id, session);
            OpenDecision {
                status: OpenStatus::Launching,
                effects,
            }
        }
    }

    /// 用户确认安全模式弹窗后继续启动。
    pub fn confirm_open(&mut self, token: u64) -> OpenDecision {
        let Some(launch_id) = self.pending.remove(&token) else {
            return rejected(OpenReject::ConsentExpired);
        };
        let Some(session) = self.sessions.get_mut(&launch_id) else {
            return rejected(OpenReject::ConsentExpired);
        };
        if session.pending_token != Some(token) || session.phase != Phase::Consent {
            return rejected(OpenReject::ConsentExpired);
        }
        session.pending_token = None;
        session.phase = Phase::Launching;
        OpenDecision {
            status: OpenStatus::Launching,
            effects: vec![Effect::CreateWindow {
                launch_id,
                url: session.url.clone(),
                title: session.title.clone(),
            }],
        }
    }

    /// 用户取消安全模式弹窗。
    pub fn cancel_open(&mut self, token: u64) -> bool {
        let Some(launch_id) = self.pending.remove(&token) else {
            return false;
        };
        match self.sessions.get(&launch_id) {
            Some(session) if session.pending_token == Some(token) => {
                self.sessions.remove(&launch_id);
                true
            }
            _ => false,
        }
    }

    /// 页面加载完成（WebView on_page_load Finished）：进入 Active 并补发主题 / 视口。
    pub fn on_page_loaded(
        &mut self,
        launch_id: i64,
        palette: ThemePalette,
        viewport: Viewport,
    ) -> Vec<Effect> {
        let Some(session) = self.sessions.get_mut(&launch_id) else {
            return Vec::new();
        };
        if session.phase == Phase::Consent || session.phase == Phase::Closing {
            return Vec::new();
        }
        session.phase = Phase::Active;
        session.viewport = viewport;
        vec![
            theme_effect(session, palette),
            viewport_effect(session, viewport),
            safe_area_effect(session),
            content_safe_area_effect(session),
            chrome_effect(session),
        ]
    }

    /// 解析页面原始消息（含限流）并处理。
    pub fn page_message(
        &mut self,
        launch_id: i64,
        raw: &str,
        palette: ThemePalette,
        viewport: Viewport,
        now_ms: u64,
    ) -> Vec<Effect> {
        let event = match bridge::parse_page_message(raw) {
            Ok(event) => event,
            Err(_) => return Vec::new(),
        };
        self.page_event(launch_id, &event, palette, viewport, now_ms)
    }

    /// 处理一条已解析的页面事件。
    pub fn page_event(
        &mut self,
        launch_id: i64,
        event: &ParsedEvent,
        palette: ThemePalette,
        viewport: Viewport,
        now_ms: u64,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        let mut close_reason = None;
        {
            let Some(session) = self.sessions.get_mut(&launch_id) else {
                return effects;
            };
            if session.phase == Phase::Consent {
                return effects;
            }
            if !session.rate.allow(now_ms) {
                return effects;
            }
            match event.name.as_str() {
                "web_app_ready" => {
                    // SDK 启动握手：把主题 / 视口 / 安全区一次补齐。
                    session.phase = Phase::Active;
                    session.viewport = viewport;
                    effects.push(theme_effect(session, palette));
                    effects.push(viewport_effect(session, viewport));
                    effects.push(safe_area_effect(session));
                    effects.push(content_safe_area_effect(session));
                    effects.push(chrome_effect(session));
                }
                "web_app_request_theme" => effects.push(theme_effect(session, palette)),
                "web_app_request_viewport" => {
                    session.viewport = viewport;
                    effects.push(viewport_effect(session, viewport));
                }
                "web_app_request_safe_area" => effects.push(safe_area_effect(session)),
                "web_app_request_content_safe_area" => {
                    effects.push(content_safe_area_effect(session))
                }
                "web_app_expand" => {
                    session.expanded = true;
                    effects.push(chrome_effect(session));
                    effects.push(viewport_effect(session, viewport));
                }
                "web_app_close" | "web_app_request_close" => {
                    close_reason = Some(CloseReason::PageRequested);
                }
                "web_app_data_send" => {
                    // 没有按钮文案发不了；只允许一次。
                    if !session.data_sent && !session.button_text.is_empty() {
                        if let Some(text) = bridge::parse_data_send(&event.data) {
                            session.data_sent = true;
                            effects.push(Effect::Tdlib {
                                request: json!({
                                    "@type": "sendWebAppData",
                                    "bot_user_id": session.bot_user_id,
                                    "button_text": session.button_text,
                                    "data": text,
                                }),
                            });
                        }
                    }
                }
                "web_app_set_header_color" => {
                    if let Some(color) = theme::parse_color_event(&event.data, palette) {
                        session.header_color = Some(color);
                        effects.push(chrome_effect(session));
                    }
                }
                "web_app_set_background_color" => {
                    if let Some(color) = theme::parse_color_event(&event.data, palette) {
                        session.background_color = Some(color);
                        effects.push(chrome_effect(session));
                    }
                }
                "web_app_setup_back_button" => {
                    // SDK 的字段名是 is_visible（不是 visible）；写错会让返回按钮永远不出现。
                    session.back_button = event
                        .data
                        .get("is_visible")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    effects.push(chrome_effect(session));
                }
                "web_app_setup_main_button" => {
                    session.main_button = parse_button(&event.data);
                    effects.push(chrome_effect(session));
                }
                "web_app_setup_secondary_button" => {
                    session.secondary_button = parse_button(&event.data);
                    effects.push(chrome_effect(session));
                }
                "web_app_setup_settings_button" => {
                    session.settings_button = event
                        .data
                        .get("is_visible")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    effects.push(chrome_effect(session));
                }
                "web_app_set_bottom_bar_color" => {
                    if let Some(color) = theme::parse_color_event(&event.data, palette) {
                        session.bottom_bar_color = Some(color);
                        effects.push(chrome_effect(session));
                    }
                }
                "web_app_request_fullscreen" | "web_app_set_fullscreen" => {
                    // 独立窗口不做系统全屏（未实现），但必须如实回 fullscreen_changed，
                    // 否则 SDK 的 isFullscreen 会一直停在 undefined、页面卡在加载态。
                    session.fullscreen = false;
                    effects.push(fullscreen_effect(session));
                    effects.push(viewport_effect(session, viewport));
                }
                "web_app_exit_fullscreen" => {
                    session.fullscreen = false;
                    effects.push(fullscreen_effect(session));
                    effects.push(viewport_effect(session, viewport));
                }
                "web_app_setup_closing_behavior" => {
                    session.close_confirmation = event
                        .data
                        .get("need_confirmation")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                }
                // ── 本宿主没接入的能力：必须回执失败，否则 SDK 的 Promise 永远不 resolve，
                // 页面会卡在 loading 态（对同类事件同样是回 *_failed）。
                "web_app_start_accelerometer" => effects.push(page_event(
                    session,
                    "accelerometer_failed",
                    json!({ "error": "UNSUPPORTED" }),
                )),
                "web_app_start_device_orientation" => effects.push(page_event(
                    session,
                    "device_orientation_failed",
                    json!({ "error": "UNSUPPORTED" }),
                )),
                "web_app_start_gyroscope" => effects.push(page_event(
                    session,
                    "gyroscope_failed",
                    json!({ "error": "UNSUPPORTED" }),
                )),
                "web_app_biometry_get_available" => effects.push(page_event(
                    session,
                    "biometry_info_received",
                    json!({ "available": false, "type": "unknown", "error": "UNSUPPORTED" }),
                )),
                "web_app_biometry_request_access"
                | "web_app_biometry_update_token"
                | "web_app_biometry_request_auth" => effects.push(page_event(
                    session,
                    "biometry_failed",
                    json!({
                        "req_id": event.data.get("req_id").cloned().unwrap_or(Value::Null),
                        "error": "UNSUPPORTED",
                    }),
                )),
                "web_app_biometry_open_settings" => {}
                "web_app_check_home_screen" => effects.push(page_event(
                    session,
                    "home_screen_checked",
                    json!({ "status": "unsupported" }),
                )),
                "web_app_add_to_home_screen" => effects.push(page_event(
                    session,
                    "home_screen_failed",
                    json!({ "error": "UNSUPPORTED" }),
                )),
                "web_app_set_emoji_status" => effects.push(page_event(
                    session,
                    "emoji_status_failed",
                    json!({ "error": "UNSUPPORTED" }),
                )),
                "web_app_send_prepared_message" => effects.push(page_event(
                    session,
                    "prepared_message_failed",
                    json!({ "error": "UNSUPPORTED" }),
                )),
                // 设备 / 安全存储：没有实现，如实回失败（SDK 会走自己的降级 / 报错）。
                "web_app_device_storage_save_key"
                | "web_app_device_storage_get_key"
                | "web_app_device_storage_clear" => effects.push(page_event(
                    session,
                    "device_storage_failed",
                    json!({
                        "req_id": event.data.get("req_id").cloned().unwrap_or(Value::Null),
                        "error": "UNSUPPORTED",
                    }),
                )),
                "web_app_secure_storage_save_key"
                | "web_app_secure_storage_get_key"
                | "web_app_secure_storage_clear"
                | "web_app_secure_storage_restore_key" => effects.push(page_event(
                    session,
                    "secure_storage_failed",
                    json!({
                        "req_id": event.data.get("req_id").cloned().unwrap_or(Value::Null),
                        "error": "UNSUPPORTED",
                    }),
                )),
                "web_app_open_tg_link" => {
                    // path_full 拼成 "https://t.me" + path_full
                    // 交给客户端自己的链接路由。本仓库不动 WebView 导航：拼出完整 URL 后
                    // 走 Effect::OpenExternal（App 层仍然先向用户确认再打开），
                    // 不直接 navigate，也不跳过 policy 的域名检查。
                    if let Some(url) = telegram_link_url(&event.data) {
                        effects.push(Effect::OpenExternal { launch_id, url });
                    }
                }
                "web_app_open_invoice" => {
                    // 支付是异步链路（getPaymentForm -> 用户确认 -> sendPaymentForm），
                    // 状态机本身没有 TDLib 也没有模态，所以只把 slug 转发给应用层；
                    // 唯一的结果回执 invoice_closed 由 App 在拿到真结果后才发
                    // （lifecycle 这里绝不能回「成功」，那等于假装付过款）。
                    let slug = event
                        .data
                        .get("slug")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    effects.push(Effect::ForwardToApp {
                        launch_id,
                        name: "web_app_open_invoice".to_owned(),
                        data: json!({ "slug": slug }),
                    });
                }
                "web_app_open_link" => {
                    if let Some(url) = event.data.get("url").and_then(Value::as_str) {
                        match policy::classify_navigation(&session.origin, url) {
                            Navigation::Allow => {}
                            Navigation::External { url } => {
                                effects.push(Effect::OpenExternal { launch_id, url })
                            }
                            Navigation::Block(_) => {}
                        }
                    }
                }
                other => effects.push(Effect::ForwardToApp {
                    launch_id,
                    name: other.to_owned(),
                    data: event.data.clone(),
                }),
            }
        }
        if let Some(reason) = close_reason {
            effects.extend(self.force_close(launch_id, reason));
        }
        effects
    }

    /// 用户点了底栏主按钮 → 页面 main_button_pressed。
    ///
    /// 按钮不可点（is_active=false）或正在转圈时不派发，避免页面收到它没准备好的点击。
    pub fn main_button_pressed(&mut self, launch_id: i64) -> Vec<Effect> {
        self.button_pressed(launch_id, true)
    }

    /// 用户点了底栏次按钮 → 页面 secondary_button_pressed。
    pub fn secondary_button_pressed(&mut self, launch_id: i64) -> Vec<Effect> {
        self.button_pressed(launch_id, false)
    }

    fn button_pressed(&mut self, launch_id: i64, main: bool) -> Vec<Effect> {
        let Some(session) = self.sessions.get(&launch_id) else {
            return Vec::new();
        };
        if session.phase != Phase::Active {
            return Vec::new();
        }
        let button = if main {
            session.main_button.as_ref()
        } else {
            session.secondary_button.as_ref()
        };
        let Some(button) = button else {
            return Vec::new();
        };
        if !button.active || button.progress {
            return Vec::new();
        }
        vec![Effect::PageEvent {
            launch_id,
            name: if main {
                "main_button_pressed"
            } else {
                "secondary_button_pressed"
            },
            data: json!({}),
        }]
    }

    /// 用户点标题栏关闭。app 声明 need_confirmation 时先让页面处理一次。
    pub fn user_close(&mut self, launch_id: i64) -> Vec<Effect> {
        let needs_confirm = match self.sessions.get_mut(&launch_id) {
            Some(session) if session.close_confirmation && session.phase == Phase::Active => {
                session.phase = Phase::Closing;
                true
            }
            _ => false,
        };
        if needs_confirm {
            vec![Effect::ConfirmClose { launch_id }]
        } else {
            self.force_close(launch_id, CloseReason::UserRequested)
        }
    }

    /// updateWebAppMessageSent：app 已把数据发到聊天，宿主按 launch_id 收窗。
    /// launch_id == 0（链接入口 / 主 Mini App）不参与，直接忽略。
    pub fn on_web_app_message_sent(&mut self, launch_id: i64) -> Vec<Effect> {
        if launch_id <= 0 || !self.sessions.contains_key(&launch_id) {
            return Vec::new();
        }
        self.force_close(launch_id, CloseReason::DataSent)
    }

    /// 无条件关闭（不询问 app），返回收尾 effects。
    pub fn force_close(&mut self, launch_id: i64, reason: CloseReason) -> Vec<Effect> {
        let Some(session) = self.sessions.remove(&launch_id) else {
            return Vec::new();
        };
        if let Some(token) = session.pending_token {
            self.pending.remove(&token);
        }
        close_effects(&session, reason)
    }

    /// 进程退出 / 切换账号：关闭全部会话。
    pub fn shutdown(&mut self) -> Vec<Effect> {
        let sessions: Vec<Session> = std::mem::take(&mut self.sessions).into_values().collect();
        self.pending.clear();
        sessions
            .iter()
            .flat_map(|session| close_effects(session, CloseReason::HostShutdown))
            .collect()
    }

    /// 页面运行期导航判定（同源放行、外部确认、其余拦截）。
    pub fn navigation(&self, launch_id: i64, target: &str) -> Navigation {
        match self.sessions.get(&launch_id) {
            Some(session) => policy::classify_navigation(&session.origin, target),
            None => Navigation::Block(policy::NavBlock::Malformed),
        }
    }
}

fn close_effects(session: &Session, reason: CloseReason) -> Vec<Effect> {
    let mut effects = Vec::new();
    if session.launch_id > 0 {
        effects.push(Effect::Tdlib {
            request: json!({
                "@type": "closeWebApp",
                "web_app_launch_id": session.launch_id,
            }),
        });
    }
    effects.push(Effect::CloseWindow {
        launch_id: session.launch_id,
        reason,
    });
    effects
}

fn theme_effect(session: &Session, palette: ThemePalette) -> Effect {
    Effect::PageEvent {
        launch_id: session.launch_id,
        name: "theme_changed",
        // 页面要的是 WebApp SDK 的 themeParams（snake_case + "#rrggbb"），不是
        // TDLib themeParameters 对象；给错格式 SDK 读不到 bg_color，主题等于没传。
        data: json!({ "theme_params": palette.to_web_app_theme_params() }),
    }
}

fn viewport_effect(session: &Session, viewport: Viewport) -> Effect {
    Effect::PageEvent {
        launch_id: session.launch_id,
        name: "viewport_changed",
        data: json!({
            "height": viewport.height,
            "width": viewport.width,
            "is_state_stable": viewport.is_state_stable,
            "is_expanded": viewport.is_expanded || session.expanded,
        }),
    }
}

fn chrome_effect(session: &Session) -> Effect {
    Effect::Chrome {
        launch_id: session.launch_id,
        title: session.title.clone(),
        back_button: session.back_button,
        header_color: session.header_color,
        background_color: session.background_color,
        expanded: session.expanded,
        main_button: session.main_button.clone(),
        secondary_button: session.secondary_button.clone(),
        bottom_bar_color: session.bottom_bar_color,
        settings_button: session.settings_button,
    }
}

/// 构造一条宿主 → 页面的 SDK 事件（name 必须是静态字面量）。
fn page_event(session: &Session, name: &'static str, data: Value) -> Effect {
    Effect::PageEvent {
        launch_id: session.launch_id,
        name,
        data,
    }
}

/// safe_area_changed：桌面端没有手机的安全区（刘海 / 手势条），恒定 0。
fn safe_area_effect(session: &Session) -> Effect {
    Effect::PageEvent {
        launch_id: session.launch_id,
        name: "safe_area_changed",
        data: json!({ "top": 0, "right": 0, "bottom": 0, "left": 0 }),
    }
}

/// content_safe_area_changed：同上（内容区安全区也是 0）。
fn content_safe_area_effect(session: &Session) -> Effect {
    Effect::PageEvent {
        launch_id: session.launch_id,
        name: "content_safe_area_changed",
        data: json!({ "top": 0, "right": 0, "bottom": 0, "left": 0 }),
    }
}

/// fullscreen_changed：把宿主真实全屏态回给页面。
fn fullscreen_effect(session: &Session) -> Effect {
    Effect::PageEvent {
        launch_id: session.launch_id,
        name: "fullscreen_changed",
        data: json!({ "is_fullscreen": session.fullscreen }),
    }
}

/// 解析 web_app_setup_main_button / setup_secondary_button 的 payload。
///
/// 字段与 SDK 一致：is_visible / is_active / is_progress_visible / text / color /
/// text_color（颜色是 "#RRGGBB"）。不可见或没有文案 / 图标时返回 None（按钮不显示）。
fn parse_button(data: &Value) -> Option<ButtonChrome> {
    let visible = data
        .get("is_visible")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let text = data
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    // icon_custom_emoji_id 可能是字符串或数字；没有文案但有图标也要显示按钮，
    // 此时用省略号占位（本仓库不渲染自定义 emoji 图标，见 docs/changes）。
    let has_icon = match data.get("icon_custom_emoji_id") {
        Some(Value::String(value)) => !value.trim().is_empty(),
        Some(Value::Number(_)) => true,
        _ => false,
    };
    if !visible || (text.is_empty() && !has_icon) {
        return None;
    }
    Some(ButtonChrome {
        text: if text.is_empty() {
            "…".to_owned()
        } else {
            text
        },
        background: data
            .get("color")
            .and_then(Value::as_str)
            .and_then(theme::parse_hex_color),
        foreground: data
            .get("text_color")
            .and_then(Value::as_str)
            .and_then(theme::parse_hex_color),
        active: data
            .get("is_active")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        progress: data
            .get("is_progress_visible")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        // 位置只有次按钮用得上；主按钮 payload 里没有这个字段，解析成默认 left 即可。
        position: data
            .get("position")
            .and_then(Value::as_str)
            .map(SecondaryButtonPosition::parse)
            .unwrap_or_default(),
    })
}

/// web_app_open_tg_link 的 path_full 拼成完整 t.me 链接。
///
/// 页面给的是站内路径（如 `/durov`），宿主拼 `https://t.me` + path_full 后交给
/// 客户端的链接打开流程。这里**只构造 URL、不直接导航**，也不放宽校验：
/// - 必须以 `/` 开头（否则等于让页面改 authority）；
/// - 不允许控制字符 / 空白 / 反斜杠 / fragment（`#`），也不允许 `//` 开头；
/// - 拼出来后再用 policy 的 Telegram 内部域名判定确认 authority 仍是 t.me。
fn telegram_link_url(data: &Value) -> Option<String> {
    const BASE: &str = "https://t.me";
    let path = data.get("path_full").and_then(Value::as_str)?;
    if !path.starts_with('/') || path.starts_with("//") {
        return None;
    }
    if path
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\' || c == '#')
    {
        return None;
    }
    if path.len() > policy::MAX_URL_LEN.saturating_sub(BASE.len()) {
        return None;
    }
    let url = format!("{BASE}{path}");
    // path_full 已限定以单个 `/` 开头，authority 恒为 t.me；这里显式再验一次，
    // 任何改动导致 URL 指向别的 host 都在这里被挡住（不走页面给的 host）。
    let authority = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split(|c| c == '/' || c == '?').next())
        .unwrap_or_default();
    policy::is_telegram_internal_host(authority).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::miniapp::platform::{Backend, BackendStatus};

    fn available_backend() -> BackendStatus {
        BackendStatus {
            backend: Backend::WebView2,
            runtime_version: Some("158.0.4370.45".to_owned()),
            loader_present: true,
            reason: None,
        }
    }

    fn unavailable_backend() -> BackendStatus {
        BackendStatus {
            backend: Backend::None,
            runtime_version: None,
            loader_present: false,
            reason: Some("缺少 WebView2 运行时".to_owned()),
        }
    }

    fn req(url: &str, launch_id: i64) -> OpenRequest {
        OpenRequest {
            url: url.to_owned(),
            launch_id,
            bot_user_id: 42,
            chat_id: 7,
            title: "Demo".to_owned(),
            button_text: "Open".to_owned(),
        }
    }

    fn palette() -> ThemePalette {
        ThemePalette::dark()
    }

    fn parse(raw: &str) -> ParsedEvent {
        bridge::parse_page_message(raw).expect("测试事件应能解析")
    }

    #[test]
    fn opens_without_lockdown_and_creates_window() {
        let mut manager = Manager::new();
        let decision = manager.request_open(
            req("https://app.example/start", 5),
            LockdownRules::default(),
            &available_backend(),
        );
        assert!(decision.is_launching());
        assert!(matches!(
            decision.effects.as_slice(),
            [Effect::CreateWindow { launch_id: 5, .. }]
        ));
        let view = manager.session_view(5).unwrap();
        assert_eq!(view.phase, Phase::Launching);
        assert_eq!(view.origin.host, "app.example");
        assert_eq!(view.origin.port, 443);
    }

    #[test]
    fn rejects_invalid_urls_and_negative_launch_id() {
        let mut manager = Manager::new();
        let bad_url = manager.request_open(
            req("http://app.example/", 1),
            LockdownRules::default(),
            &available_backend(),
        );
        assert_eq!(
            bad_url.status,
            OpenStatus::Rejected(OpenReject::InvalidUrl(UrlError::BadScheme))
        );
        assert!(bad_url.effects.is_empty());

        let bad_id = manager.request_open(
            req("https://app.example/", -1),
            LockdownRules::default(),
            &available_backend(),
        );
        assert_eq!(
            bad_id.status,
            OpenStatus::Rejected(OpenReject::InvalidLaunchId)
        );
    }

    #[test]
    fn rejects_when_backend_unavailable() {
        let mut manager = Manager::new();
        let decision = manager.request_open(
            req("https://app.example/", 1),
            LockdownRules::default(),
            &unavailable_backend(),
        );
        match decision.status {
            OpenStatus::Rejected(OpenReject::BackendUnavailable(reason)) => {
                assert!(reason.contains("WebView2"), "reason={reason}");
            }
            other => panic!("应因后端不可用被拒绝: {other:?}"),
        }
        assert!(manager.is_empty());
    }

    #[test]
    fn lockdown_requires_consent_on_every_launch() {
        let mut manager = Manager::new();
        let rules = LockdownRules {
            enabled: true,
            confirm_mini_apps: true,
        };
        let decision =
            manager.request_open(req("https://app.example/", 5), rules, &available_backend());
        let token = match decision.status {
            OpenStatus::NeedsConsent { token } => token,
            other => panic!("应要求确认: {other:?}"),
        };
        assert!(decision.effects.is_empty());
        assert_eq!(manager.session(5).unwrap().phase, Phase::Consent);

        let confirmed = manager.confirm_open(token);
        assert!(confirmed.is_launching());
        assert!(matches!(
            confirmed.effects.as_slice(),
            [Effect::CreateWindow { launch_id: 5, .. }]
        ));
        assert_eq!(manager.session(5).unwrap().phase, Phase::Launching);
        // 关闭后再次启动仍然要确认（每次启动都确认，不认信任名单）。
        manager.force_close(5, CloseReason::UserRequested);
        manager.set_trusted_bots(vec![42]);
        let again =
            manager.request_open(req("https://app.example/", 5), rules, &available_backend());
        assert!(matches!(again.status, OpenStatus::NeedsConsent { .. }));
    }

    #[test]
    fn lockdown_consent_can_be_cancelled() {
        let mut manager = Manager::new();
        let rules = LockdownRules {
            enabled: true,
            confirm_mini_apps: true,
        };
        let token = match manager
            .request_open(req("https://app.example/", 5), rules, &available_backend())
            .status
        {
            OpenStatus::NeedsConsent { token } => token,
            other => panic!("应要求确认: {other:?}"),
        };
        assert!(manager.cancel_open(token));
        assert!(manager.is_empty());
        // 过期 token 不会重新启动。
        assert!(manager.confirm_open(token).reject_reason().is_some());
    }

    #[test]
    fn ready_pushes_theme_and_viewport() {
        let mut manager = Manager::new();
        manager.request_open(
            req("https://app.example/", 5),
            LockdownRules::default(),
            &available_backend(),
        );
        let effects = manager.on_page_loaded(5, palette(), Viewport::new(420, 640, false));
        assert_eq!(manager.session(5).unwrap().phase, Phase::Active);
        let names: Vec<_> = effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::PageEvent { name, .. } => Some(*name),
                _ => None,
            })
            .collect();
        // web_app_ready 的回执：主题 + 视口 + 两块安全区（桌面端恒 0）。
        assert_eq!(
            names,
            [
                "theme_changed",
                "viewport_changed",
                "safe_area_changed",
                "content_safe_area_changed"
            ]
        );
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Chrome {
                back_button: false,
                ..
            }
        )));
        // theme_changed 带的是 WebApp SDK 的 themeParams：snake_case + "#rrggbb"。
        // （TDLib 的 themeParameters 对象是 @type + 0xRRGGBB 整数，那是发给 TDLib 的，
        //   不能直接塞给页面——SDK 读 bg_color 会拿到 undefined。）
        let theme = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::PageEvent { name, data, .. } if *name == "theme_changed" => Some(data),
                _ => None,
            })
            .unwrap();
        assert_eq!(theme["theme_params"]["bg_color"], "#1e293b");
        assert!(theme["theme_params"].get("@type").is_none());
    }

    #[test]
    fn data_send_is_sent_once_and_requires_button_text() {
        let mut manager = Manager::new();
        let mut request = req("https://app.example/", 5);
        request.button_text = "Send".to_owned();
        manager.request_open(request, LockdownRules::default(), &available_backend());
        let event = parse(r#"["web_app_data_send", "{\"data\":\"hello\"}"]"#);
        let effects = manager.page_event(5, &event, palette(), Viewport::default(), 10);
        let request = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Tdlib { request } => Some(request.clone()),
                _ => None,
            })
            .expect("应发送 sendWebAppData");
        assert_eq!(request["@type"], "sendWebAppData");
        assert_eq!(request["bot_user_id"], 42);
        assert_eq!(request["button_text"], "Send");
        assert_eq!(request["data"], "hello");
        assert!(manager.session(5).unwrap().data_sent);
        // 第二次发送被忽略（样只允许一次）。
        let again = manager.page_event(5, &event, palette(), Viewport::default(), 20);
        assert!(again.is_empty());
    }

    #[test]
    fn data_send_without_button_text_is_ignored() {
        let mut manager = Manager::new();
        let mut request = req("https://app.example/", 5);
        request.button_text = String::new();
        manager.request_open(request, LockdownRules::default(), &available_backend());
        let event = parse(r#"["web_app_data_send", "{\"data\":\"x\"}"]"#);
        assert!(manager
            .page_event(5, &event, palette(), Viewport::default(), 10)
            .is_empty());
        assert!(!manager.session(5).unwrap().data_sent);
    }

    #[test]
    fn message_sent_closes_matching_launch_only() {
        let mut manager = Manager::new();
        for launch_id in [5, 6] {
            manager.request_open(
                req("https://app.example/", launch_id),
                LockdownRules::default(),
                &available_backend(),
            );
        }
        assert!(
            manager.on_web_app_message_sent(0).is_empty(),
            "launch 0 不参与生命周期"
        );
        assert!(
            manager.on_web_app_message_sent(99).is_empty(),
            "未知 launch 忽略"
        );
        let effects = manager.on_web_app_message_sent(5);
        assert!(manager.session(6).is_some());
        assert!(manager.session(5).is_none());
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Tdlib { request } if request["@type"] == "closeWebApp"
                && request["web_app_launch_id"] == 5
        )));
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::CloseWindow {
                launch_id: 5,
                reason: CloseReason::DataSent
            }
        )));
    }

    #[test]
    fn closing_behavior_asks_page_before_user_close() {
        let mut manager = Manager::new();
        manager.request_open(
            req("https://app.example/", 5),
            LockdownRules::default(),
            &available_backend(),
        );
        manager.on_page_loaded(5, palette(), Viewport::default());
        let event = parse(r#"["web_app_setup_closing_behavior", "{\"need_confirmation\":true}"]"#);
        manager.page_event(5, &event, palette(), Viewport::default(), 10);
        assert!(manager.session(5).unwrap().close_confirmation);

        let first = manager.user_close(5);
        assert!(matches!(
            first.as_slice(),
            [Effect::ConfirmClose { launch_id: 5 }]
        ));
        assert_eq!(manager.session(5).unwrap().phase, Phase::Closing);
        // 用户再次点关闭 = 确认关闭。
        let second = manager.user_close(5);
        assert!(second
            .iter()
            .any(|effect| matches!(effect, Effect::CloseWindow { .. })));
        assert!(manager.session(5).is_none());
    }

    #[test]
    fn page_close_always_closes_immediately() {
        let mut manager = Manager::new();
        manager.request_open(
            req("https://app.example/", 5),
            LockdownRules::default(),
            &available_backend(),
        );
        manager.on_page_loaded(5, palette(), Viewport::default());
        manager.page_event(
            5,
            &parse(r#"["web_app_setup_closing_behavior", "{}"]"#),
            palette(),
            Viewport::default(),
            10,
        );
        let effects = manager.page_event(
            5,
            &parse(r#"["web_app_close", "{}"]"#),
            palette(),
            Viewport::default(),
            20,
        );
        assert!(effects
            .iter()
            .any(|effect| matches!(effect, Effect::CloseWindow { .. })));
        assert!(manager.is_empty());
    }

    #[test]
    fn header_color_back_button_and_expand_update_chrome() {
        let mut manager = Manager::new();
        manager.request_open(
            req("https://app.example/", 5),
            LockdownRules::default(),
            &available_backend(),
        );
        manager.on_page_loaded(5, palette(), Viewport::default());
        let effects = manager.page_event(
            5,
            &parse(r##"["web_app_set_header_color", "{\"color\":\"#3390ec\"}"]"##),
            palette(),
            Viewport::default(),
            10,
        );
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Chrome {
                header_color: Some(0x3390ec),
                ..
            }
        )));
        let effects = manager.page_event(
            5,
            // SDK 发的字段是 is_visible（不是 visible）。
            &parse(r#"["web_app_setup_back_button", "{\"is_visible\":true}"]"#),
            palette(),
            Viewport::default(),
            20,
        );
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Chrome {
                back_button: true,
                ..
            }
        )));
        let effects = manager.page_event(
            5,
            &parse(r#"["web_app_expand", "{}"]"#),
            palette(),
            Viewport::default(),
            30,
        );
        assert!(effects
            .iter()
            .any(|effect| matches!(effect, Effect::Chrome { expanded: true, .. })));
        assert!(manager.session(5).unwrap().expanded);
    }

    #[test]
    fn open_link_is_policy_checked() {
        let mut manager = Manager::new();
        manager.request_open(
            req("https://app.example/", 5),
            LockdownRules::default(),
            &available_backend(),
        );
        manager.on_page_loaded(5, palette(), Viewport::default());
        let external = manager.page_event(
            5,
            &parse(r#"["web_app_open_link", "{\"url\":\"https://other.example/x\"}"]"#),
            palette(),
            Viewport::default(),
            10,
        );
        assert!(external.iter().any(|effect| matches!(
            effect,
            Effect::OpenExternal { url, .. } if url == "https://other.example/x"
        )));
        let blocked = manager.page_event(
            5,
            &parse(r#"["web_app_open_link", "{\"url\":\"https://t.me/x\"}"]"#),
            palette(),
            Viewport::default(),
            20,
        );
        assert!(blocked.is_empty());
        // 同源链接留在 WebView 内，不产生副作用。
        let same = manager.page_event(
            5,
            &parse(r#"["web_app_open_link", "{\"url\":\"https://app.example/inner\"}"]"#),
            palette(),
            Viewport::default(),
            30,
        );
        assert!(same.is_empty());
    }

    /// 扫码 / 分享到动态 / 内联查询走的是「已知但需要宿主模态」的转发通道：
    /// payload 必须原样交给 App（chat_types 丢了就只能在当前会话预填）。
    #[test]
    fn modal_events_forward_payload_verbatim() {
        let mut manager = Manager::new();
        // 本模块没有 data_path_tests 里的 active() 简写：就地开一个 Active 会话，
        // 不为了一个测试复制整份 helper。
        let decision = manager.request_open(
            req("https://app.example/", 1),
            LockdownRules::default(),
            &available_backend(),
        );
        assert!(decision.is_launching());
        manager.on_page_loaded(1, ThemePalette::dark(), Viewport::new(420, 640, true));
        for (raw, name) in [
            (
                r#"["web_app_open_scan_qr_popup", "{}"]"#,
                "web_app_open_scan_qr_popup",
            ),
            (
                r#"["web_app_share_to_story", "{\"media_url\":\"https://x/1.jpg\",\"text\":\"hi\"}"]"#,
                "web_app_share_to_story",
            ),
            (
                r#"["web_app_switch_inline_query", "{\"query\":\"cat\",\"chat_types\":[\"groups\"]}"]"#,
                "web_app_switch_inline_query",
            ),
        ] {
            let effects = manager.page_message(
                1,
                raw,
                ThemePalette::dark(),
                Viewport::new(420, 640, true),
                10,
            );
            let forwarded = effects.iter().find_map(|effect| match effect {
                Effect::ForwardToApp { name: n, data, .. } if n == name => Some(data.clone()),
                _ => None,
            });
            let data = forwarded.unwrap_or_else(|| panic!("{name} 没有转发给应用层"));
            if name == "web_app_switch_inline_query" {
                assert_eq!(data["query"], "cat");
                assert_eq!(data["chat_types"][0], "groups");
            }
            if name == "web_app_share_to_story" {
                assert_eq!(data["media_url"], "https://x/1.jpg");
            }
        }
    }

    #[test]
    fn known_unimplemented_events_are_forwarded_to_app() {
        let mut manager = Manager::new();
        manager.request_open(
            req("https://app.example/", 5),
            LockdownRules::default(),
            &available_backend(),
        );
        let effects = manager.page_event(
            5,
            &parse(r#"["web_app_open_invoice", "{\"slug\":\"x\"}"]"#),
            palette(),
            Viewport::default(),
            10,
        );
        assert!(matches!(
            effects.as_slice(),
            [Effect::ForwardToApp { name, .. }] if name == "web_app_open_invoice"
        ));
    }

    #[test]
    fn rate_limited_events_are_dropped() {
        let mut manager = Manager::new();
        manager.request_open(
            req("https://app.example/", 5),
            LockdownRules::default(),
            &available_backend(),
        );
        let event = parse(r#"["web_app_request_theme", "{}"]"#);
        let mut accepted = 0;
        for i in 0..(bridge::DEFAULT_EVENTS_PER_SECOND + 10) {
            let effects = manager.page_event(5, &event, palette(), Viewport::default(), 5);
            if !effects.is_empty() {
                accepted += 1;
            }
            let _ = i;
        }
        assert_eq!(accepted, bridge::DEFAULT_EVENTS_PER_SECOND as usize);
    }

    #[test]
    fn navigation_and_duplicate_launch_replace() {
        let mut manager = Manager::new();
        manager.request_open(
            req("https://app.example/", 5),
            LockdownRules::default(),
            &available_backend(),
        );
        assert_eq!(
            manager.navigation(5, "https://app.example/x"),
            Navigation::Allow
        );
        assert_eq!(
            manager.navigation(404, "https://app.example/x"),
            Navigation::Block(crate::miniapp::policy::NavBlock::Malformed)
        );
        let replaced = manager.request_open(
            req("https://app.example/next", 5),
            LockdownRules::default(),
            &available_backend(),
        );
        assert!(replaced.is_launching());
        assert!(replaced.effects.iter().any(|effect| matches!(
            effect,
            Effect::CloseWindow {
                launch_id: 5,
                reason: CloseReason::SessionReplaced
            }
        )));
        // 旧 launch 关窗时会回执 closeWebApp。
        assert!(replaced.effects.iter().any(|effect| matches!(
            effect,
            Effect::Tdlib { request } if request["@type"] == "closeWebApp"
        )));
        assert_eq!(manager.len(), 1);
    }

    #[test]
    fn session_limit_enforced() {
        let mut manager = Manager::new();
        for launch_id in 0..(MAX_SESSIONS as i64) {
            let decision = manager.request_open(
                req("https://app.example/", launch_id),
                LockdownRules::default(),
                &available_backend(),
            );
            assert!(decision.is_launching(), "launch {launch_id}");
        }
        let over = manager.request_open(
            req("https://app.example/", MAX_SESSIONS as i64),
            LockdownRules::default(),
            &available_backend(),
        );
        assert_eq!(
            over.status,
            OpenStatus::Rejected(OpenReject::TooManySessions)
        );
        // 同一 launch 重新打开不受上限限制。
        let replace = manager.request_open(
            req("https://app.example/", 0),
            LockdownRules::default(),
            &available_backend(),
        );
        assert!(replace.is_launching());
    }

    #[test]
    fn shutdown_closes_everything() {
        let mut manager = Manager::new();
        manager.request_open(
            req("https://app.example/", 5),
            LockdownRules::default(),
            &available_backend(),
        );
        manager.request_open(
            req("https://app.example/", 0),
            LockdownRules::default(),
            &available_backend(),
        );
        let effects = manager.shutdown();
        assert!(manager.is_empty());
        assert_eq!(
            effects
                .iter()
                .filter(|effect| matches!(effect, Effect::CloseWindow { .. }))
                .count(),
            2
        );
        // launch 0 不回执 closeWebApp。
        assert_eq!(
            effects
                .iter()
                .filter(|effect| matches!(effect, Effect::Tdlib { request } if request["@type"] == "closeWebApp"))
                .count(),
            1
        );
    }
}

/// 数据通路测试（页面 ↔ 宿主）：独立成模块，免得和上面的事件解析单测混在一起。
#[cfg(test)]
mod data_path_tests {
    use super::*;
    use crate::miniapp::platform::{Backend, BackendStatus};

    fn available_backend() -> BackendStatus {
        BackendStatus {
            backend: Backend::WebView2,
            runtime_version: Some("158.0.4370.45".to_owned()),
            loader_present: true,
            reason: None,
        }
    }

    fn req(url: &str, launch_id: i64) -> OpenRequest {
        OpenRequest {
            url: url.to_owned(),
            launch_id,
            bot_user_id: 42,
            chat_id: 7,
            title: "Demo".to_owned(),
            button_text: "Open".to_owned(),
        }
    }

    /// 打开一个已进入 Active 的会话（页面加载完成）。
    fn active(manager: &mut Manager, launch_id: i64) {
        let decision = manager.request_open(
            req("https://app.example/", launch_id),
            LockdownRules::default(),
            &available_backend(),
        );
        assert!(decision.is_launching());
        manager.on_page_loaded(
            launch_id,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
        );
    }

    /// 取某条页面事件的 payload。
    fn page_effect<'a>(effects: &'a [Effect], name: &str) -> Option<&'a Value> {
        effects.iter().find_map(|effect| match effect {
            Effect::PageEvent { name: n, data, .. } if *n == name => Some(data),
            _ => None,
        })
    }

    fn page_effect_names(effects: &[Effect]) -> Vec<&'static str> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::PageEvent { name, .. } => Some(*name),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn ready_handshake_carries_sdk_theme_params_and_real_viewport() {
        let mut manager = Manager::new();
        active(&mut manager, 1);
        let effects = manager.page_message(
            1,
            r#"["web_app_ready", "{}"]"#,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
            10,
        );
        let names = page_effect_names(&effects);
        assert!(names.contains(&"theme_changed"), "names={names:?}");
        assert!(names.contains(&"viewport_changed"), "names={names:?}");
        assert!(names.contains(&"safe_area_changed"), "names={names:?}");
        assert!(
            names.contains(&"content_safe_area_changed"),
            "names={names:?}"
        );

        // 主题必须是 WebApp SDK 形状：#rrggbb 字符串 + snake_case 键；
        // 塞 TDLib themeParameters（@type + 整数）页面读不到，等于没传。
        let theme = page_effect(&effects, "theme_changed").unwrap();
        assert_eq!(theme["theme_params"]["bg_color"], "#1e293b");
        assert_eq!(theme["theme_params"]["text_color"], "#ffffff");
        assert!(theme["theme_params"].get("@type").is_none());

        // 视口必须来自真实内容区尺寸（这里传 420x640），不是写死的兜底值。
        let viewport = page_effect(&effects, "viewport_changed").unwrap();
        assert_eq!(viewport["width"], 420);
        assert_eq!(viewport["height"], 640);
        assert_eq!(viewport["is_expanded"], true);
    }

    #[test]
    fn request_handlers_answer_theme_viewport_and_safe_area() {
        let mut manager = Manager::new();
        active(&mut manager, 1);
        let theme = manager.page_message(
            1,
            r#"["web_app_request_theme", "{}"]"#,
            ThemePalette::light(),
            Viewport::new(300, 500, true),
            10,
        );
        assert_eq!(page_effect_names(&theme), vec!["theme_changed"]);
        assert_eq!(
            page_effect(&theme, "theme_changed").unwrap()["theme_params"]["bg_color"],
            "#f5f5f5"
        );

        let viewport = manager.page_message(
            1,
            r#"["web_app_request_viewport", "{}"]"#,
            ThemePalette::light(),
            Viewport::new(333, 777, true),
            20,
        );
        assert_eq!(
            page_effect(&viewport, "viewport_changed").unwrap()["height"],
            777
        );

        let safe = manager.page_message(
            1,
            r#"["web_app_request_safe_area", "{}"]"#,
            ThemePalette::light(),
            Viewport::new(333, 777, true),
            30,
        );
        assert_eq!(page_effect(&safe, "safe_area_changed").unwrap()["top"], 0);
    }

    #[test]
    fn main_button_round_trip() {
        let mut manager = Manager::new();
        active(&mut manager, 1);
        let effects = manager.page_message(
            1,
            r#"["web_app_setup_main_button", "{\"is_visible\":true,\"text\":\"Go\"}"]"#,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
            10,
        );
        let chrome = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Chrome { main_button, .. } => main_button.clone(),
                _ => None,
            })
            .expect("应下发主按钮");
        assert_eq!(chrome.text, "Go");
        assert!(chrome.active);

        // 用户点按钮 → 页面收到 main_button_pressed。
        let pressed = manager.main_button_pressed(1);
        assert_eq!(page_effect_names(&pressed), vec!["main_button_pressed"]);

        // 按钮被置灰后不再派发（页面没准备好接收点击）。
        manager.page_message(1, r#"["web_app_setup_main_button", "{\"is_visible\":true,\"text\":\"Go\",\"is_active\":false}"]"#, ThemePalette::dark(), Viewport::new(420, 640, true), 20);
        assert!(manager.main_button_pressed(1).is_empty());

        // 隐藏后按钮消失。
        let hidden = manager.page_message(
            1,
            r#"["web_app_setup_main_button", "{\"is_visible\":false}"]"#,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
            30,
        );
        let has_button = hidden.iter().any(|effect| {
            matches!(
                effect,
                Effect::Chrome {
                    main_button: Some(_),
                    ..
                }
            )
        });
        assert!(!has_button, "隐藏后不应再有按钮");
    }

    #[test]
    fn back_button_reads_is_visible_key() {
        let mut manager = Manager::new();
        active(&mut manager, 1);
        let effects = manager.page_message(
            1,
            r#"["web_app_setup_back_button", "{\"is_visible\":true}"]"#,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
            10,
        );
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Chrome {
                back_button: true,
                ..
            }
        )));
    }

    #[test]
    fn unsupported_capabilities_reply_with_failure() {
        let mut manager = Manager::new();
        active(&mut manager, 1);
        let accel = manager.page_message(
            1,
            r#"["web_app_start_accelerometer", "{}"]"#,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
            10,
        );
        assert_eq!(
            page_effect(&accel, "accelerometer_failed").unwrap()["error"],
            "UNSUPPORTED"
        );

        let biometry = manager.page_message(
            1,
            r#"["web_app_biometry_request_auth", "{\"req_id\":7}"]"#,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
            20,
        );
        let failed = page_effect(&biometry, "biometry_failed").unwrap();
        assert_eq!(failed["req_id"], 7);
        assert_eq!(failed["error"], "UNSUPPORTED");

        let storage = manager.page_message(
            1,
            r#"["web_app_device_storage_get_key", "{\"req_id\":9,\"key\":\"k\"}"]"#,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
            30,
        );
        assert_eq!(
            page_effect(&storage, "device_storage_failed").unwrap()["req_id"],
            9
        );
    }

    #[test]
    fn fullscreen_request_is_answered_with_current_state() {
        let mut manager = Manager::new();
        active(&mut manager, 1);
        let effects = manager.page_message(
            1,
            r#"["web_app_request_fullscreen", "{}"]"#,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
            10,
        );
        let fullscreen = page_effect(&effects, "fullscreen_changed").unwrap();
        assert_eq!(fullscreen["is_fullscreen"], false);
    }

    #[test]
    fn secondary_button_position_is_parsed_and_defaults_to_left() {
        let mut manager = Manager::new();
        active(&mut manager, 1);
        let positioned = |effects: &[Effect]| {
            effects.iter().find_map(|effect| match effect {
                Effect::Chrome {
                    secondary_button, ..
                } => secondary_button.clone(),
                _ => None,
            })
        };
        for (raw, expected) in [
            ("top", SecondaryButtonPosition::Top),
            ("bottom", SecondaryButtonPosition::Bottom),
            ("right", SecondaryButtonPosition::Right),
            ("left", SecondaryButtonPosition::Left),
            ("diagonal", SecondaryButtonPosition::Left),
        ] {
            // 线格式是 [事件名, payload JSON 字符串]，所以 payload 里的引号要再转义一层；
            // 用 raw 字符串写，避免 \" 与 format! 的 {{ }} 混在一起看不清。
            let payload = format!(
                r##"["web_app_setup_secondary_button", "{{\"is_visible\":true,\"text\":\"A\",\"position\":\"{raw}\"}}"]"##
            );
            let effects = manager.page_message(
                1,
                &payload,
                ThemePalette::dark(),
                Viewport::new(420, 640, true),
                10,
            );
            let button = positioned(&effects).expect("应下发次按钮");
            assert_eq!(button.position, expected, "position={raw}");
            assert_eq!(button.text, "A");
        }
        // 老版本 SDK 不发 position 时按默认 left（兜底也是 Left）。
        let effects = manager.page_message(
            1,
            r#"["web_app_setup_secondary_button", "{\"is_visible\":true,\"text\":\"A\"}"]"#,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
            20,
        );
        assert_eq!(
            positioned(&effects).unwrap().position,
            SecondaryButtonPosition::Left
        );
    }

    #[test]
    fn open_tg_link_builds_tme_url_without_bypassing_path_checks() {
        let mut manager = Manager::new();
        active(&mut manager, 1);
        let effects = manager.page_message(
            1,
            r#"["web_app_open_tg_link", "{\"path_full\":\"/durov\"}"]"#,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
            10,
        );
        assert_eq!(
            effects,
            vec![Effect::OpenExternal {
                launch_id: 1,
                url: "https://t.me/durov".to_owned(),
            }]
        );
        // 带 query 的站内路径原样保留。
        let with_query = manager.page_message(
            1,
            r#"["web_app_open_tg_link", "{\"path_full\":\"/durov?text=hi\"}"]"#,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
            20,
        );
        assert!(matches!(
            with_query.as_slice(),
            [Effect::OpenExternal { url, .. }] if url == "https://t.me/durov?text=hi"
        ));
        // 缺字段 / 不是以 / 开头 / 空白 / fragment 一律不产出任何副作用
        // （不能把 path_full 变成 authority 或别的主机）。
        for (i, bad) in [
            r#"["web_app_open_tg_link", "{}"]"#,
            r#"["web_app_open_tg_link", "{\"path_full\":\"durov\"}"]"#,
            r#"["web_app_open_tg_link", "{\"path_full\":\"//evil.example\"}"]"#,
            r#"["web_app_open_tg_link", "{\"path_full\":\"/x y\"}"]"#,
            r#"["web_app_open_tg_link", "{\"path_full\":\"/x#frag\"}"]"#,
        ]
        .iter()
        .enumerate()
        {
            let effects = manager.page_message(
                1,
                bad,
                ThemePalette::dark(),
                Viewport::new(420, 640, true),
                30 + i as u64 * 10,
            );
            assert!(
                effects.is_empty(),
                "payload={bad} 不应产出副作用: {effects:?}"
            );
        }
    }

    #[test]
    fn open_invoice_forwards_slug_without_faking_success() {
        let mut manager = Manager::new();
        active(&mut manager, 1);
        let effects = manager.page_message(
            1,
            r#"["web_app_open_invoice", "{\"slug\":\"abc\"}"]"#,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
            10,
        );
        assert_eq!(
            effects,
            vec![Effect::ForwardToApp {
                launch_id: 1,
                name: "web_app_open_invoice".to_owned(),
                data: json!({ "slug": "abc" }),
            }]
        );
        // 绝不回「已支付」之类事件假装成功（App 层只提示未接入）。
        assert!(
            page_effect_names(&effects).is_empty(),
            "不能回成功事件: {:?}",
            page_effect_names(&effects)
        );
        let missing = manager.page_message(
            1,
            r#"["web_app_open_invoice", "{}"]"#,
            ThemePalette::dark(),
            Viewport::new(420, 640, true),
            20,
        );
        assert!(matches!(
            missing.as_slice(),
            [Effect::ForwardToApp { data, .. }] if data["slug"] == ""
        ));
    }
}
