//! Android Mini App 后端：WebViewHost ↔ Kotlin `MiniAppSheet`（系统 WebView 抽屉 Activity）。
//!
//! 架构（Android 不支持桌面那套 egui 独立 viewport + 子窗口，抽屉由 Kotlin 原生绘制）：
//! 1. `create` → JNI 调 `MiniAppSheet.launch(url, title, bot, session)`，由主 Activity
//!    启动透明主题的 `MiniAppSheet`（底部可折叠 WebView 抽屉）；`launch_id` 即 `session`。
//! 2. 页面 → 宿主：Kotlin 的 JS 桥（`TelegramWebviewProxy` / `window.ipc`）回调
//!    `Companion.onPageMessage(session, json)` → 本模块的全局事件队列 `HostEvent::PageMessage`；
//!    `onPageFinished` → `onPageLoaded(session, url, canGoBack)`；`onReceivedTitle` →
//!    `onTitleChanged`；`onDestroy` → `onClosed`（用户关 / 宿主关）。
//! 3. 宿主 → 页面：`evaluate` → JNI `MiniAppSheet.eval(script)`（`evaluateJavascript`）。
//! 4. 导航策略：Kotlin `shouldOverrideUrlLoading` 同步调 `onShouldNavigate(session, url) → boolean`
//!    （true = 留在 WebView）。Rust 按会话初始 origin 走 `policy::classify_navigation`：同源放行；
//!    外链取消导航并排队 `NavigationRequested`；其余排队 `NavigationBlocked`。
//! 5. 外壳：Kotlin 自己画标题栏 / 菜单 / 底栏主次按钮；App 每帧把 `ChromeState` 与 App
//!    主题调色板编成 JSON 经 `MiniAppSheet.applyChrome(session, json)` 同步标题、底栏、
//!    关闭确认开关与配色（展开态 header 色 / 收起态跟随 App 的标题栏色 / 菜单与系统栏）。
//!    主 / 次按钮点击 → `onMainButtonPressed` / `onSecondaryButtonPressed` →
//!    `HostEvent::MainButtonPressed` / `SecondaryButtonPressed` → Manager 的按钮状态机。
//! 6. 外部链接确认：`confirmExternal(url)` 在抽屉 Activity 里弹原生 AlertDialog，
//!    确认后 ACTION_VIEW 交系统浏览器（主 egui 窗口的 Modal 被抽屉 Activity 挡住，不能用）。
//!
//! JNI 符号（Kotlin 侧是 `companion object` 里的 `private external fun`，字节码是
//! `MiniAppSheet$Companion` 的实例方法，签名带 `(JNIEnv*, jobject, ...)`；`$` 在 JNI 短名里
//! 写成 `_00024`）：
//! - `Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onPageMessage` `(JLjava/lang/String;)V`
//! - `Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onPageLoaded` `(JLjava/lang/String;Z)V`
//! - `Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onPageFailed` `(JLjava/lang/String;)V`
//! - `Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onTitleChanged` `(JLjava/lang/String;)V`
//! - `Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onNavigation` `(JLjava/lang/String;)V`
//! - `Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onShouldNavigate` `(JLjava/lang/String;)Z`
//! - `Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onClosed` `(J)V`
//! - `Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onMainButtonPressed` `(J)V`
//! - `Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onSecondaryButtonPressed` `(J)V`
//!
//! Rust → Kotlin（`MiniAppSheet` 的 `@JvmStatic` 方法，JNI 走已缓存的
//! `TdeeegActivity` Class → `miniAppHost()` 取 `MiniAppSheet::class.java`，避免原生线程
//! `FindClass` 找不到应用类）：`launch` / `eval` / `reload` / `navigate` / `close` /
//! `isOpen` / `applyChrome` / `confirmExternal`；`open` 保留旧契约（只作用于已存在面板）。
//!
//! 同一时刻只有一个抽屉：不同 `launch_id` 的第二个 `create` 返回明确错误（App toast 并收掉
//! 新会话）；同一 `launch_id` 的重开（Manager 先 CloseWindow 再 CreateWindow）以及旧面板正在
//! 关闭时的 `create` 会排队，等旧 Activity 的 `onClosed` 到达后再启动，避免旧 `onDestroy`
//! 误伤新会话。宿主主动 `close` 的会话不再发 `WindowClosed`（Manager 已收掉）；只有用户 /
//! 系统关掉面板时 `onClosed` 才映射为 `WindowClosed`，让 App 清理状态机。

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use serde_json::{json, Value};

use super::platform::{
    android_sheet_status, BackendStatus, ButtonChrome, HostEvent, SecondaryButtonPosition,
    WebViewCreate, WebViewHost, WindowChrome, WindowRect,
};
use super::policy::{classify_navigation, Navigation, Origin};
use super::theme::ThemePalette;

/// `onPageFailed` 映射到 `HostEvent::PageLoaded { error }` 时的前缀。
const PAGE_LOAD_ERROR_PREFIX: &str = "Mini App 页面加载失败：";

/// 一个已登记到桥上的面板会话：初始 origin 用于运行期导航分类。
#[derive(Debug, Clone)]
struct SheetSession {
    origin: Origin,
    /// 宿主已要求关闭（`Host.close`）：此后该会话的回调只等 `onClosed` 清理，不再产生事件；
    /// 且 `onClosed` 不再映射成 `WindowClosed`（Manager 已经收掉会话，避免误伤同 id 新会话）。
    closing: bool,
}

/// 桥状态（桌面单测直接构造；Android 运行时由 `BRIDGE` 全局静态持有）。
///
/// Kotlin 回调是静态导出函数，拿不到 `AndroidSheetHost` 实例，所以会话表 / 事件队列必须
/// 全局可达；`AndroidSheetHost::poll_events` 在 UI 线程一帧一次取走队列。
#[derive(Debug)]
struct SheetBridgeState {
    sessions: BTreeMap<i64, SheetSession>,
    events: VecDeque<HostEvent>,
}

impl SheetBridgeState {
    const fn new() -> Self {
        Self {
            sessions: BTreeMap::new(),
            events: VecDeque::new(),
        }
    }

    fn has_session(&self, launch_id: i64) -> bool {
        self.sessions.contains_key(&launch_id)
    }

    fn is_closing(&self, launch_id: i64) -> bool {
        self.sessions
            .get(&launch_id)
            .is_some_and(|session| session.closing)
    }

    /// 新会话启动前登记 origin；顺便丢掉同 launch_id 残留的旧事件（launch_id=0 会被多次复用）。
    fn register_session(&mut self, launch_id: i64, origin: Origin) {
        self.sessions.insert(
            launch_id,
            SheetSession {
                origin,
                closing: false,
            },
        );
        self.events
            .retain(|event| event_launch_id(event) != Some(launch_id));
    }

    #[cfg(target_os = "android")]
    fn remove_session(&mut self, launch_id: i64) {
        self.sessions.remove(&launch_id);
        self.events
            .retain(|event| event_launch_id(event) != Some(launch_id));
    }

    /// 标记「宿主已请求关闭」：返回 false 表示会话已不在（或已被关闭），调用方可直接清理。
    fn mark_closing(&mut self, launch_id: i64) -> bool {
        let Some(session) = self.sessions.get_mut(&launch_id) else {
            return false;
        };
        session.closing = true;
        self.events
            .retain(|event| event_launch_id(event) != Some(launch_id));
        true
    }

    fn drain_events(&mut self) -> Vec<HostEvent> {
        self.events.drain(..).collect()
    }

    /// 仅对仍然存在且未进入关闭流程的会话推事件。
    fn push_for(&mut self, launch_id: i64, event: HostEvent) {
        if self
            .sessions
            .get(&launch_id)
            .is_some_and(|session| !session.closing)
        {
            self.events.push_back(event);
        }
    }

    fn page_message(&mut self, launch_id: i64, raw: String) {
        self.push_for(launch_id, HostEvent::PageMessage { launch_id, raw });
    }

    fn page_loaded(&mut self, launch_id: i64, can_go_back: bool) {
        let alive = self
            .sessions
            .get(&launch_id)
            .is_some_and(|session| !session.closing);
        if !alive {
            return;
        }
        self.events.push_back(HostEvent::PageLoaded {
            launch_id,
            error: None,
        });
        self.events.push_back(HostEvent::NavigationChanged {
            launch_id,
            can_go_back,
        });
    }

    fn page_failed(&mut self, launch_id: i64, error: String) {
        self.push_for(
            launch_id,
            HostEvent::PageLoaded {
                launch_id,
                error: Some(format!("{PAGE_LOAD_ERROR_PREFIX}{error}")),
            },
        );
    }

    fn title_changed(&mut self, launch_id: i64, title: String) {
        if !title.trim().is_empty() {
            self.push_for(launch_id, HostEvent::TitleChanged { launch_id, title });
        }
    }

    /// Kotlin 菜单（使用条款 / 举报）等已知外链：直接请 App 确认后打开。
    fn navigation_requested(&mut self, launch_id: i64, url: String) {
        self.push_for(launch_id, HostEvent::NavigationRequested { launch_id, url });
    }

    /// `shouldOverrideUrlLoading` 的同步策略判定：返回 true = 允许 WebView 继续加载。
    fn should_navigate(&mut self, launch_id: i64, url: &str) -> bool {
        let Some(session) = self.sessions.get(&launch_id) else {
            return false;
        };
        if session.closing {
            return false;
        }
        match classify_navigation(&session.origin, url) {
            Navigation::Allow => true,
            Navigation::External { url } => {
                self.events
                    .push_back(HostEvent::NavigationRequested { launch_id, url });
                false
            }
            Navigation::Block(_) => {
                self.events.push_back(HostEvent::NavigationBlocked {
                    launch_id,
                    url: url.to_owned(),
                });
                false
            }
        }
    }

    /// Kotlin `onClosed`：移除会话；只有非宿主主动关闭（用户点 X / 返回 / 系统销毁）才发
    /// `WindowClosed`，让 App 走 force_close 清理。
    fn closed(&mut self, launch_id: i64) {
        let Some(session) = self.sessions.remove(&launch_id) else {
            return;
        };
        if !session.closing {
            self.events.push_back(HostEvent::WindowClosed { launch_id });
        }
    }

    fn button_pressed(&mut self, launch_id: i64, main: bool) {
        let event = if main {
            HostEvent::MainButtonPressed { launch_id }
        } else {
            HostEvent::SecondaryButtonPressed { launch_id }
        };
        self.push_for(launch_id, event);
    }
}

fn event_launch_id(event: &HostEvent) -> Option<i64> {
    match event {
        HostEvent::Created { launch_id }
        | HostEvent::CreateFailed { launch_id, .. }
        | HostEvent::PageLoaded { launch_id, .. }
        | HostEvent::PageMessage { launch_id, .. }
        | HostEvent::TitleChanged { launch_id, .. }
        | HostEvent::NavigationChanged { launch_id, .. }
        | HostEvent::MainButtonPressed { launch_id }
        | HostEvent::SecondaryButtonPressed { launch_id }
        | HostEvent::NavigationRequested { launch_id, .. }
        | HostEvent::NavigationBlocked { launch_id, .. }
        | HostEvent::CloseRequested { launch_id }
        | HostEvent::WindowClosed { launch_id }
        | HostEvent::RenderProcessFailed { launch_id, .. } => Some(*launch_id),
    }
}

static BRIDGE: Mutex<SheetBridgeState> = Mutex::new(SheetBridgeState::new());

fn with_bridge<R>(f: impl FnOnce(&mut SheetBridgeState) -> R) -> R {
    let mut bridge = BRIDGE.lock().unwrap_or_else(|poison| poison.into_inner());
    f(&mut bridge)
}

/// 把 App 现算的 `WindowChrome` 编成 Kotlin `applyChrome` 消费的 JSON（纯函数，桌面可测）。
///
/// 颜色统一 `#rrggbb`（None → JSON null）；`main` / `secondary` 为 null 表示按钮不显示。
/// `secondary.position` 为 `left/right/top/bottom`，与 `SecondaryButtonPosition` 一一对应。
///
/// 除展开态标题栏配色（`header_bg` / `header_fg`）外，还带 App 当前调色板：
/// `app_header_*` 给收起后的标题栏（跟随宿主 App 而不是网页声明的 header 色），
/// `app_bg` / `app_fg` / `app_accent` / `dark` 给更多菜单与系统栏，
/// `page_bg` / `bar_bg` 给 WebView 与底部安全区（`bar_bg` = 页面底栏色或主题兜底）。
pub fn chrome_payload(
    window: &WindowChrome,
    close_confirmation: bool,
    app_palette: ThemePalette,
    page_background: Option<u32>,
) -> String {
    fn hex(color: Option<u32>) -> Option<String> {
        color.map(|rgb| format!("#{:06x}", rgb & 0x00ff_ffff))
    }

    fn button(value: Option<&ButtonChrome>, with_position: bool) -> Value {
        let Some(button) = value else {
            return Value::Null;
        };
        let mut object = json!({
            "text": button.text,
            "bg": hex(button.background),
            "fg": hex(button.foreground),
            "active": button.active,
            "progress": button.progress,
        });
        if with_position {
            let position = match button.position {
                SecondaryButtonPosition::Left => "left",
                SecondaryButtonPosition::Right => "right",
                SecondaryButtonPosition::Top => "top",
                SecondaryButtonPosition::Bottom => "bottom",
            };
            object["position"] = json!(position);
        }
        object
    }

    let app_header_bg = app_palette.header_background;
    let app_header_fg = ThemePalette::contrast_on(app_header_bg);
    let page_bg = page_background.unwrap_or(app_palette.background);
    let bar_bg = window
        .bottom_bar
        .background
        .unwrap_or(app_palette.bottom_bar_background);

    json!({
        "title": window.title,
        "close_confirmation": close_confirmation,
        "main": button(window.bottom_bar.main.as_ref(), false),
        "secondary": button(window.bottom_bar.secondary.as_ref(), true),
        "bottom_bar_color": hex(window.bottom_bar.background),
        "bar_bg": hex(Some(bar_bg)),
        "page_bg": hex(Some(page_bg)),
        "header_bg": hex(Some(window.background)),
        "header_fg": hex(Some(window.foreground)),
        "app_header_bg": hex(Some(app_header_bg)),
        "app_header_fg": hex(Some(app_header_fg)),
        "app_bg": hex(Some(app_palette.background)),
        "app_fg": hex(Some(app_palette.text)),
        "app_accent": hex(Some(app_palette.button)),
        "dark": window.dark,
    })
    .to_string()
}

/// Android 原生抽屉宿主。`JavaVM` / `TdeeegActivity` Class 由 `app_lifecycle` 在
/// `android_main` / `TdeeegApp.onCreate` 注入；本结构只保留当前活动会话与排队中的重开请求。
pub struct AndroidSheetHost {
    status: BackendStatus,
    /// 当前占用抽屉的 launch_id（含等待 onClosed 的 closing 状态）。
    active: Option<i64>,
    /// 旧面板正在关闭时到来的 create：等 `onClosed` 后按原参数启动。
    pending: Option<WebViewCreate>,
}

impl Default for AndroidSheetHost {
    fn default() -> Self {
        Self::new()
    }
}

impl AndroidSheetHost {
    pub fn new() -> Self {
        Self {
            status: android_sheet_status(),
            active: None,
            pending: None,
        }
    }

    #[cfg(target_os = "android")]
    fn launch_now(&mut self, create: &WebViewCreate) -> Result<(), String> {
        let url = super::policy::MiniAppUrl::parse(&create.url)
            .map_err(|error| error.reason_zh().to_owned())?;
        with_bridge(|bridge| bridge.register_session(create.launch_id, url.origin()));
        // bot 用户名在 WebViewCreate / Host 里拿不到（只有 bot_user_id）；Kotlin 仅在标题为空时
        // 用 @bot 兜底，而标题来自 Manager（空标题会回退 "Mini App"），所以传空串即可。
        if let Err(error) = jni::launch(&create.url, &create.title, "", create.launch_id) {
            with_bridge(|bridge| bridge.remove_session(create.launch_id));
            return Err(error);
        }
        self.active = Some(create.launch_id);
        with_bridge(|bridge| {
            bridge.push_for(
                create.launch_id,
                HostEvent::Created {
                    launch_id: create.launch_id,
                },
            )
        });
        Ok(())
    }

    #[cfg(target_os = "android")]
    fn reap_session(&mut self, launch_id: i64) {
        with_bridge(|bridge| bridge.remove_session(launch_id));
        if self.active == Some(launch_id) {
            self.active = None;
        }
    }
}

impl WebViewHost for AndroidSheetHost {
    fn backend(&self) -> BackendStatus {
        self.status.clone()
    }

    #[cfg(target_os = "android")]
    fn create(&mut self, create: &WebViewCreate) -> Result<(), String> {
        if self.pending.is_some() {
            return Err("上一个 Mini App 面板正在关闭，请稍后重试".to_owned());
        }
        // 先归一化 URL，避免为非法地址启动 Activity。
        let url = super::policy::MiniAppUrl::parse(&create.url)
            .map_err(|error| error.reason_zh().to_owned())?;
        let _ = url;
        match self.active {
            Some(current) if !with_bridge(|bridge| bridge.has_session(current)) => {
                // onClosed 已到但还没被 poll_events 结算：直接按无活动会话处理。
                self.active = None;
                self.launch_now(create)
            }
            Some(current) => {
                // 旧面板正在关闭（或 Manager 将同 id 替换重开）：排队，等 onClosed 再启动。
                if with_bridge(|bridge| bridge.is_closing(current)) {
                    self.pending = Some(create.clone());
                    return Ok(());
                }
                if current == create.launch_id {
                    Err(format!("Mini App 会话 {} 已打开", create.launch_id))
                } else {
                    Err("Android 端一次只能打开一个 Mini App，请先关闭当前面板".to_owned())
                }
            }
            None => self.launch_now(create),
        }
    }

    #[cfg(not(target_os = "android"))]
    fn create(&mut self, _create: &WebViewCreate) -> Result<(), String> {
        Err("AndroidSheetHost 仅在 Android 上可用".to_owned())
    }

    fn set_bounds(&mut self, _launch_id: i64, _bounds: WindowRect) -> Result<(), String> {
        // Android 抽屉是原生 Activity，尺寸 / inset 由 Kotlin 自己按屏幕与系统栏处理。
        Ok(())
    }

    #[cfg(target_os = "android")]
    fn evaluate(&mut self, launch_id: i64, script: &str) -> Result<(), String> {
        if self.active != Some(launch_id) {
            return Err(format!("Mini App 会话 {launch_id} 未打开"));
        }
        if with_bridge(|bridge| bridge.is_closing(launch_id)) {
            return Err(format!("Mini App 会话 {launch_id} 已关闭"));
        }
        jni::eval(script)
    }

    #[cfg(not(target_os = "android"))]
    fn evaluate(&mut self, _launch_id: i64, _script: &str) -> Result<(), String> {
        Err("AndroidSheetHost 仅在 Android 上可用".to_owned())
    }

    #[cfg(target_os = "android")]
    fn navigate(&mut self, launch_id: i64, url: &str) -> Result<(), String> {
        if self.active != Some(launch_id) {
            return Err(format!("Mini App 会话 {launch_id} 未打开"));
        }
        // 与页面内导航同一套策略；外链 / 拦截会排队事件，由 App 弹确认或 toast。
        if !with_bridge(|bridge| bridge.should_navigate(launch_id, url)) {
            return Err("Mini App 导航被安全策略拦截".to_owned());
        }
        jni::navigate(url)
    }

    #[cfg(not(target_os = "android"))]
    fn navigate(&mut self, _launch_id: i64, _url: &str) -> Result<(), String> {
        Err("AndroidSheetHost 仅在 Android 上可用".to_owned())
    }

    #[cfg(target_os = "android")]
    fn close(&mut self, launch_id: i64) {
        if self.active != Some(launch_id) {
            return;
        }
        if !with_bridge(|bridge| bridge.mark_closing(launch_id)) {
            self.active = None;
            return;
        }
        // 面板已经不在了（Activity 被系统 / 用户先销毁）：不会再有 onClosed，直接清理。
        match jni::is_open() {
            Ok(true) => {
                if let Err(error) = jni::close() {
                    eprintln!("[miniapp-android] 关闭面板失败：{error}");
                    self.reap_session(launch_id);
                }
            }
            Ok(false) => self.reap_session(launch_id),
            Err(error) => {
                eprintln!("[miniapp-android] 查询面板状态失败：{error}");
                self.reap_session(launch_id);
            }
        }
    }

    #[cfg(not(target_os = "android"))]
    fn close(&mut self, launch_id: i64) {
        if self.active == Some(launch_id) {
            self.active = None;
        }
        self.pending = None;
    }

    fn poll_events(&mut self) -> Vec<HostEvent> {
        // 1) onClosed 回调可能已移除会话：同步清掉 active（关闭流程结束）。
        if let Some(current) = self.active {
            if !with_bridge(|bridge| bridge.has_session(current)) {
                self.active = None;
            }
        }
        // 2) 取走已排队事件（先送出旧会话的 WindowClosed）。
        let events = with_bridge(|bridge| bridge.drain_events());
        #[cfg(target_os = "android")]
        let mut events = events;
        // 3) 无活动会话且有排队的 create：现在启动。
        if self.active.is_none() {
            if let Some(create) = self.pending.take() {
                #[cfg(target_os = "android")]
                match self.launch_now(&create) {
                    Ok(()) => events.extend(with_bridge(|bridge| bridge.drain_events())),
                    Err(error) => events.push(HostEvent::CreateFailed {
                        launch_id: create.launch_id,
                        error,
                    }),
                }
                #[cfg(not(target_os = "android"))]
                {
                    let _ = create;
                }
            }
        }
        events
    }
}

/// 让 Kotlin 在抽屉里弹原生确认框；确认后用系统浏览器打开。返回 true 表示已交给面板。
#[cfg(target_os = "android")]
pub fn confirm_external(url: &str) -> bool {
    let allowed = url.starts_with("https://") || url.starts_with("http://");
    if !allowed || url.chars().any(char::is_control) {
        return false;
    }
    match jni::confirm_external(url) {
        Ok(shown) => shown,
        Err(error) => {
            eprintln!("[miniapp-android] 弹出外部链接确认失败：{error}");
            false
        }
    }
}

/// 把 `ChromeState` 同步到 Kotlin 面板（同一 launch_id + 同一 JSON 不重复过 JNI）。
#[cfg(target_os = "android")]
pub fn sync_chrome(launch_id: i64, payload: &str) {
    static LAST: Mutex<Option<(i64, String)>> = Mutex::new(None);
    {
        let last = LAST.lock().unwrap_or_else(|poison| poison.into_inner());
        if last
            .as_ref()
            .is_some_and(|(last_id, last_payload)| *last_id == launch_id && last_payload == payload)
        {
            return;
        }
    }
    match jni::apply_chrome(launch_id, payload) {
        // 面板还没创建 / 还是旧会话：不记 LAST，下一帧重试。
        Ok(false) => {}
        Ok(true) => {
            let mut last = LAST.lock().unwrap_or_else(|poison| poison.into_inner());
            *last = Some((launch_id, payload.to_owned()));
        }
        Err(error) => eprintln!("[miniapp-android] 同步面板状态失败：{error}"),
    }
}

// ── Kotlin → Rust：Companion native 回调 ───────────────────────────────

#[cfg(target_os = "android")]
fn callback_string(env: *mut core::ffi::c_void, string: jni_sys::jstring) -> Option<String> {
    // SAFETY: env / string 来自 JVM 的回调参数；非空校验与 UTF-16 读取在 helper 内完成。
    unsafe { crate::app_lifecycle::android_jni_string(env, string) }
}

/// `MiniAppSheet$Companion.onPageMessage(session, json)`：JS 桥 / tdeeeg-ipc 页面消息。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onPageMessage(
    env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    session: jni_sys::jlong,
    json: jni_sys::jstring,
) {
    if let Some(json) = callback_string(env, json) {
        with_bridge(|bridge| bridge.page_message(session, json));
        crate::app_lifecycle::wake_ui();
    }
}

/// `MiniAppSheet$Companion.onPageLoaded(session, url, canGoBack)`：主框架加载完成。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onPageLoaded(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    session: jni_sys::jlong,
    _url: jni_sys::jstring,
    can_go_back: jni_sys::jboolean,
) {
    with_bridge(|bridge| bridge.page_loaded(session, can_go_back != 0));
    crate::app_lifecycle::wake_ui();
}

/// `MiniAppSheet$Companion.onPageFailed(session, message)`：主框架加载失败。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onPageFailed(
    env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    session: jni_sys::jlong,
    message: jni_sys::jstring,
) {
    let message = callback_string(env, message).unwrap_or_else(|| "未知错误".to_owned());
    with_bridge(|bridge| bridge.page_failed(session, message));
    crate::app_lifecycle::wake_ui();
}

/// `MiniAppSheet$Companion.onTitleChanged(session, title)`：文档标题变化。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onTitleChanged(
    env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    session: jni_sys::jlong,
    title: jni_sys::jstring,
) {
    if let Some(title) = callback_string(env, title) {
        with_bridge(|bridge| bridge.title_changed(session, title));
        crate::app_lifecycle::wake_ui();
    }
}

/// `MiniAppSheet$Companion.onNavigation(session, url)`：Kotlin 菜单已知外链 → 请 App 确认。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onNavigation(
    env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    session: jni_sys::jlong,
    url: jni_sys::jstring,
) {
    if let Some(url) = callback_string(env, url) {
        with_bridge(|bridge| bridge.navigation_requested(session, url));
        crate::app_lifecycle::wake_ui();
    }
}

/// `MiniAppSheet$Companion.onShouldNavigate(session, url) → allow`：同步导航策略判定。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onShouldNavigate(
    env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    session: jni_sys::jlong,
    url: jni_sys::jstring,
) -> jni_sys::jboolean {
    let Some(url) = callback_string(env, url) else {
        return jni_sys::JNI_FALSE;
    };
    let allow = with_bridge(|bridge| bridge.should_navigate(session, &url));
    crate::app_lifecycle::wake_ui();
    if allow {
        jni_sys::JNI_TRUE
    } else {
        jni_sys::JNI_FALSE
    }
}

/// `MiniAppSheet$Companion.onClosed(session)`：抽屉销毁（用户 / 系统关闭时映射 WindowClosed）。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onClosed(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    session: jni_sys::jlong,
) {
    with_bridge(|bridge| bridge.closed(session));
    crate::app_lifecycle::wake_ui();
}

/// `MiniAppSheet$Companion.onMainButtonPressed(session)`：原生底栏主按钮点击。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onMainButtonPressed(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    session: jni_sys::jlong,
) {
    with_bridge(|bridge| bridge.button_pressed(session, true));
    crate::app_lifecycle::wake_ui();
}

/// `MiniAppSheet$Companion.onSecondaryButtonPressed(session)`：原生底栏次按钮点击。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_MiniAppSheet_00024Companion_onSecondaryButtonPressed(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    session: jni_sys::jlong,
) {
    with_bridge(|bridge| bridge.button_pressed(session, false));
    crate::app_lifecycle::wake_ui();
}

// ── Rust → Kotlin：JNI 调 `MiniAppSheet` 静态方法 ───────────────────────

#[cfg(target_os = "android")]
mod jni {
    use std::ffi::{c_void, CStr};
    use std::ptr;
    use std::sync::atomic::{AtomicPtr, Ordering};

    /// `MiniAppSheet` 的 Class 全局引用：首次经 `TdeeegActivity.miniAppHost()` 取得（应用类
    /// 加载器），之后复用，避免原生线程 FindClass 找不到 APK 类。
    static SHEET_CLASS: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

    /// 传给 `CallStatic*MethodA` 的参数。字符串走 UTF-16 `NewString`，支持 emoji / 中文。
    enum Arg<'a> {
        Long(i64),
        Str(&'a str),
    }

    fn with_env<R>(
        f: impl FnOnce(*mut jni_sys::JNIEnv, &jni_sys::JNINativeInterface_) -> Result<R, String>,
    ) -> Result<R, String> {
        let vm_raw = crate::app_lifecycle::android_java_vm();
        if vm_raw.is_null() {
            return Err("JavaVM 未注册".to_owned());
        }
        // SAFETY: vm_raw 由 android_main 注入，是有效的 JavaVM*；AttachCurrentThread 对已
        // attach 的线程是 no-op，返回当前线程的 JNIEnv*。函数表引用只在本次调用期间使用。
        unsafe {
            let vm = vm_raw as *mut jni_sys::JavaVM;
            let invoke = (*vm)
                .as_ref()
                .ok_or_else(|| "JavaVM 函数表为空".to_owned())?;
            let attach = invoke
                .AttachCurrentThread
                .ok_or_else(|| "缺少 AttachCurrentThread".to_owned())?;
            let mut raw_env: *mut c_void = ptr::null_mut();
            let rc = attach(vm, &mut raw_env, ptr::null_mut());
            if rc != 0 || raw_env.is_null() {
                return Err(format!("AttachCurrentThread 失败 rc={rc}"));
            }
            let env = raw_env as *mut jni_sys::JNIEnv;
            let functions = (*env).as_ref().ok_or_else(|| "JNI 函数表为空".to_owned())?;
            f(env, functions)
        }
    }

    fn clear_exception(env: *mut jni_sys::JNIEnv, functions: &jni_sys::JNINativeInterface_) {
        if let Some(check) = functions.ExceptionCheck {
            // SAFETY: env 是本次 JNI 调用的有效 JNIEnv*。
            if unsafe { check(env) } != 0 {
                if let Some(clear) = functions.ExceptionClear {
                    // SAFETY: 同上；清除挂起的 Java 异常，避免影响后续 JNI 调用。
                    unsafe { clear(env) };
                }
            }
        }
    }

    /// 取 `MiniAppSheet` 的局部 jclass：优先全局缓存；首次经已缓存的 TdeeegActivity Class
    /// 调 `miniAppHost()`（应用类加载器返回 `MiniAppSheet::class.java`）。
    unsafe fn sheet_class(
        env: *mut jni_sys::JNIEnv,
        functions: &jni_sys::JNINativeInterface_,
    ) -> Result<jni_sys::jclass, String> {
        let new_local = functions
            .NewLocalRef
            .ok_or_else(|| "缺少 NewLocalRef".to_owned())?;
        let delete_local = functions
            .DeleteLocalRef
            .ok_or_else(|| "缺少 DeleteLocalRef".to_owned())?;
        let cached = SHEET_CLASS.load(Ordering::Acquire) as jni_sys::jclass;
        if !cached.is_null() {
            let local = new_local(env, cached.cast()).cast::<jni_sys::_jobject>();
            if local.is_null() {
                return Err("无法派生 MiniAppSheet Class 局部引用".to_owned());
            }
            return Ok(local);
        }

        let activity_global = crate::app_lifecycle::android_activity_class() as jni_sys::jclass;
        let base: jni_sys::jclass = if !activity_global.is_null() {
            new_local(env, activity_global.cast()).cast()
        } else {
            let find_class = functions
                .FindClass
                .ok_or_else(|| "缺少 FindClass".to_owned())?;
            find_class(env, c"com/catmoecircle/tdeeeg/TdeeegActivity".as_ptr()).cast()
        };
        if base.is_null() {
            clear_exception(env, functions);
            return Err("找不到 TdeeegActivity（Class 缓存未注册）".to_owned());
        }
        let get_static = functions
            .GetStaticMethodID
            .ok_or_else(|| "缺少 GetStaticMethodID".to_owned())?;
        let host_id = get_static(
            env,
            base,
            c"miniAppHost".as_ptr(),
            c"()Ljava/lang/Class;".as_ptr(),
        );
        if host_id.is_null() {
            clear_exception(env, functions);
            delete_local(env, base.cast());
            return Err("找不到 TdeeegActivity.miniAppHost（Kotlin 侧未同步？）".to_owned());
        }
        let call_object = functions
            .CallStaticObjectMethodA
            .ok_or_else(|| "缺少 CallStaticObjectMethodA".to_owned())?;
        let local_sheet = call_object(env, base, host_id, ptr::null());
        delete_local(env, base.cast());
        if local_sheet.is_null() {
            clear_exception(env, functions);
            return Err("TdeeegActivity.miniAppHost 返回空 Class".to_owned());
        }
        let new_global = functions
            .NewGlobalRef
            .ok_or_else(|| "缺少 NewGlobalRef".to_owned())?;
        let global = new_global(env, local_sheet);
        if global.is_null() {
            delete_local(env, local_sheet.cast());
            clear_exception(env, functions);
            return Err("无法缓存 MiniAppSheet Class 全局引用".to_owned());
        }
        let old = SHEET_CLASS.swap(global.cast(), Ordering::AcqRel);
        if !old.is_null() {
            if let Some(delete_global) = functions.DeleteGlobalRef {
                delete_global(env, old.cast());
            }
        }
        // local_sheet 仍是本次调用的局部引用，由调用方负责 DeleteLocalRef。
        Ok(local_sheet.cast())
    }

    unsafe fn new_jstring(
        env: *mut jni_sys::JNIEnv,
        functions: &jni_sys::JNINativeInterface_,
        text: &str,
    ) -> Result<jni_sys::jstring, String> {
        let new_string = functions
            .NewString
            .ok_or_else(|| "缺少 NewString".to_owned())?;
        let units: Vec<u16> = text.encode_utf16().collect();
        let len = i32::try_from(units.len()).map_err(|_| "字符串过长，无法传给 JNI".to_owned())?;
        let raw = if units.is_empty() {
            // 空串：NewString 允许 len=0 且指针非空即可（用悬垂但对齐的指针会 UB，给一个静态 u16）。
            static EMPTY: [u16; 1] = [0];
            EMPTY.as_ptr()
        } else {
            units.as_ptr()
        };
        let string = new_string(env, raw, len);
        if string.is_null() {
            clear_exception(env, functions);
            return Err("NewString 返回空".to_owned());
        }
        Ok(string)
    }

    /// 调 `MiniAppSheet` 的静态方法。`returns_bool` = true 时返回 Java boolean（false = 调用成功
    /// 且返回 false；void 调用成功也返回 false）。
    fn call_static(
        method: &CStr,
        signature: &CStr,
        args: &[Arg<'_>],
        returns_bool: bool,
    ) -> Result<bool, String> {
        with_env(|env, functions| {
            // SAFETY 说明：env / functions 来自 with_env 的已 attach 线程；以下仅在本次调用内
            // 使用局部引用，并在返回前 DeleteLocalRef；所有可能为空的函数表项都用 ok_or_else 处理。
            unsafe {
                let delete_local = functions
                    .DeleteLocalRef
                    .ok_or_else(|| "缺少 DeleteLocalRef".to_owned())?;
                let exception_check = functions
                    .ExceptionCheck
                    .ok_or_else(|| "缺少 ExceptionCheck".to_owned())?;
                // 字符串参数先全部创建；失败时清理已创建的部分。
                let mut strings: Vec<jni_sys::jstring> = Vec::new();
                for arg in args {
                    if let Arg::Str(text) = arg {
                        match new_jstring(env, functions, text) {
                            Ok(string) => strings.push(string),
                            Err(error) => {
                                for string in strings {
                                    delete_local(env, string.cast());
                                }
                                return Err(error);
                            }
                        }
                    }
                }
                let class = match sheet_class(env, functions) {
                    Ok(class) => class,
                    Err(error) => {
                        for string in strings {
                            delete_local(env, string.cast());
                        }
                        return Err(error);
                    }
                };
                let mut jargs: Vec<jni_sys::jvalue> = Vec::with_capacity(args.len());
                let mut string_index = 0usize;
                for arg in args {
                    match arg {
                        Arg::Long(value) => jargs.push(jni_sys::jvalue { j: *value }),
                        Arg::Str(_) => {
                            let string = strings
                                .get(string_index)
                                .copied()
                                .unwrap_or(ptr::null_mut());
                            string_index += 1;
                            jargs.push(jni_sys::jvalue { l: string.cast() });
                        }
                    }
                }
                let method_name = method.to_string_lossy();
                let get_static = functions
                    .GetStaticMethodID
                    .ok_or_else(|| "缺少 GetStaticMethodID".to_owned())?;
                let method_id = get_static(env, class, method.as_ptr(), signature.as_ptr());
                let result = if method_id.is_null() || exception_check(env) != 0 {
                    if exception_check(env) != 0 {
                        if let Some(clear) = functions.ExceptionClear {
                            clear(env);
                        }
                    }
                    Err(format!("找不到 MiniAppSheet.{method_name}"))
                } else {
                    let raw_args = if jargs.is_empty() {
                        ptr::null()
                    } else {
                        jargs.as_ptr()
                    };
                    if returns_bool {
                        if let Some(call) = functions.CallStaticBooleanMethodA {
                            let value = call(env, class, method_id, raw_args) != 0;
                            if exception_check(env) != 0 {
                                clear_exception(env, functions);
                                Err(format!("{method_name} 抛 Java 异常（已清除）"))
                            } else {
                                Ok(value)
                            }
                        } else {
                            Err("缺少 CallStaticBooleanMethodA".to_owned())
                        }
                    } else if let Some(call) = functions.CallStaticVoidMethodA {
                        call(env, class, method_id, raw_args);
                        if exception_check(env) != 0 {
                            clear_exception(env, functions);
                            Err(format!("{method_name} 抛 Java 异常（已清除）"))
                        } else {
                            Ok(false)
                        }
                    } else {
                        Err("缺少 CallStaticVoidMethodA".to_owned())
                    }
                };
                for string in strings {
                    delete_local(env, string.cast());
                }
                delete_local(env, class.cast());
                result
            }
        })
    }

    pub(super) fn launch(url: &str, title: &str, bot: &str, session: i64) -> Result<(), String> {
        call_static(
            c"launch",
            c"(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;J)V",
            &[
                Arg::Str(url),
                Arg::Str(title),
                Arg::Str(bot),
                Arg::Long(session),
            ],
            false,
        )
        .map(|_| ())
    }

    pub(super) fn eval(script: &str) -> Result<(), String> {
        call_static(
            c"eval",
            c"(Ljava/lang/String;)V",
            &[Arg::Str(script)],
            false,
        )
        .map(|_| ())
    }

    pub(super) fn navigate(url: &str) -> Result<(), String> {
        call_static(
            c"navigate",
            c"(Ljava/lang/String;)V",
            &[Arg::Str(url)],
            false,
        )
        .map(|_| ())
    }

    pub(super) fn close() -> Result<(), String> {
        call_static(c"close", c"()V", &[], false).map(|_| ())
    }

    pub(super) fn is_open() -> Result<bool, String> {
        call_static(c"isOpen", c"()Z", &[], true)
    }

    pub(super) fn apply_chrome(session: i64, json: &str) -> Result<bool, String> {
        call_static(
            c"applyChrome",
            c"(JLjava/lang/String;)Z",
            &[Arg::Long(session), Arg::Str(json)],
            true,
        )
    }

    pub(super) fn confirm_external(url: &str) -> Result<bool, String> {
        call_static(
            c"confirmExternal",
            c"(Ljava/lang/String;)Z",
            &[Arg::Str(url)],
            true,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::miniapp::effects::ChromeState;
    use crate::miniapp::platform::Backend;
    use crate::miniapp::theme::ThemePalette;

    fn origin() -> Origin {
        Origin {
            host: "app.example".to_owned(),
            port: 443,
        }
    }

    fn bridge_with_session(launch_id: i64) -> SheetBridgeState {
        let mut bridge = SheetBridgeState::new();
        bridge.register_session(launch_id, origin());
        bridge
    }

    #[test]
    fn host_reports_android_sheet_backend_and_rejects_unknown_session() {
        let mut host = AndroidSheetHost::new();
        assert_eq!(host.backend().backend, Backend::AndroidSheet);
        assert!(host.backend().available());
        assert!(host.evaluate(42, "1+1").is_err());
        assert!(host.navigate(42, "https://app.example/x").is_err());
        assert!(host.set_bounds(42, WindowRect::default()).is_ok());
        host.close(42);
        assert!(host.poll_events().is_empty());
    }

    #[test]
    fn callbacks_map_to_page_messages_title_and_history() {
        let mut bridge = bridge_with_session(7);
        bridge.page_message(7, r#"["web_app_ready","{}"]"#.to_owned());
        bridge.title_changed(7, "  ".to_owned());
        bridge.title_changed(7, "Bot App".to_owned());
        bridge.page_loaded(7, true);
        let events = bridge.drain_events();
        assert_eq!(
            events,
            vec![
                HostEvent::PageMessage {
                    launch_id: 7,
                    raw: r#"["web_app_ready","{}"]"#.to_owned(),
                },
                HostEvent::TitleChanged {
                    launch_id: 7,
                    title: "Bot App".to_owned(),
                },
                HostEvent::PageLoaded {
                    launch_id: 7,
                    error: None,
                },
                HostEvent::NavigationChanged {
                    launch_id: 7,
                    can_go_back: true,
                },
            ]
        );
        // 未登记 / 已关闭会话的事件直接丢弃，不污染队列。
        bridge.page_message(99, "x".to_owned());
        assert!(bridge.drain_events().is_empty());
    }

    #[test]
    fn page_failure_uses_page_loaded_error_and_survives_app() {
        let mut bridge = bridge_with_session(3);
        bridge.page_failed(3, "net::ERR_NAME_NOT_RESOLVED".to_owned());
        assert_eq!(
            bridge.drain_events(),
            vec![HostEvent::PageLoaded {
                launch_id: 3,
                error: Some("Mini App 页面加载失败：net::ERR_NAME_NOT_RESOLVED".to_owned()),
            }]
        );
    }

    #[test]
    fn navigation_policy_allows_same_origin_and_queues_external_or_blocked() {
        let mut bridge = bridge_with_session(1);
        // 同源子路径放行，不产生事件。
        assert!(bridge.should_navigate(1, "https://app.example/sub?a=1#frag"));
        assert!(bridge.drain_events().is_empty());
        // 外部 https：取消导航 + 排队确认事件（URL 用 policy 规范化后的）。
        assert!(!bridge.should_navigate(1, "https://other.example/x?y=1#frag"));
        assert_eq!(
            bridge.drain_events(),
            vec![HostEvent::NavigationRequested {
                launch_id: 1,
                url: "https://other.example/x?y=1".to_owned(),
            }]
        );
        // 非 https / Telegram 内部域名 / 内网 IP：拦截并排队 NavigationBlocked。
        for target in [
            "javascript:alert(1)",
            "tg://resolve?domain=x",
            "https://t.me/durov",
            "https://127.0.0.1/",
        ] {
            assert!(!bridge.should_navigate(1, target), "{target} 应被拦截");
            assert!(matches!(
                bridge.drain_events().as_slice(),
                [HostEvent::NavigationBlocked { launch_id: 1, .. }]
            ));
        }
        // 未登记会话一律拒绝，且不生成事件。
        assert!(!bridge.should_navigate(42, "https://app.example/"));
        assert!(bridge.drain_events().is_empty());
    }

    #[test]
    fn user_close_maps_to_window_closed_but_host_close_does_not() {
        let mut bridge = bridge_with_session(5);
        bridge.closed(5);
        assert!(!bridge.has_session(5));
        assert_eq!(
            bridge.drain_events(),
            vec![HostEvent::WindowClosed { launch_id: 5 }]
        );
        // 重复 onClosed 不重复发事件。
        bridge.closed(5);
        assert!(bridge.drain_events().is_empty());

        let mut bridge = bridge_with_session(6);
        assert!(bridge.mark_closing(6));
        bridge.page_message(6, "late".to_owned());
        bridge.closed(6);
        assert!(!bridge.has_session(6));
        assert!(
            bridge.drain_events().is_empty(),
            "宿主主动关闭的会话不应再发 WindowClosed，避免误伤同 launch_id 新会话"
        );
    }

    #[test]
    fn closing_session_drops_late_callbacks_and_blocks_navigation() {
        let mut bridge = bridge_with_session(9);
        bridge.page_loaded(9, false);
        let _ = bridge.drain_events();
        assert!(bridge.mark_closing(9));
        assert!(bridge.is_closing(9));
        assert!(!bridge.should_navigate(9, "https://app.example/next"));
        bridge.page_message(9, "late".to_owned());
        bridge.title_changed(9, "late".to_owned());
        bridge.page_loaded(9, true);
        bridge.button_pressed(9, true);
        assert!(bridge.drain_events().is_empty());
    }

    #[test]
    fn button_and_navigation_callbacks_map_to_host_events() {
        let mut bridge = bridge_with_session(11);
        bridge.button_pressed(11, true);
        bridge.button_pressed(11, false);
        bridge.navigation_requested(11, "https://telegram.org/tos".to_owned());
        assert_eq!(
            bridge.drain_events(),
            vec![
                HostEvent::MainButtonPressed { launch_id: 11 },
                HostEvent::SecondaryButtonPressed { launch_id: 11 },
                HostEvent::NavigationRequested {
                    launch_id: 11,
                    url: "https://telegram.org/tos".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn chrome_payload_carries_title_buttons_and_close_confirmation() {
        let state = ChromeState {
            launch_id: 3,
            title: "Demo".to_owned(),
            back_button: false,
            header_color: None,
            background_color: None,
            expanded: false,
            main_button: Some(ButtonChrome {
                text: "确认".to_owned(),
                background: Some(0x3390ec),
                foreground: Some(0xffffff),
                active: true,
                progress: false,
                position: SecondaryButtonPosition::Left,
            }),
            secondary_button: Some(ButtonChrome {
                text: "取消".to_owned(),
                background: None,
                foreground: None,
                active: false,
                progress: true,
                position: SecondaryButtonPosition::Top,
            }),
            bottom_bar_color: Some(0x101010),
            settings_button: false,
        };
        let app_palette = ThemePalette::dark();
        let window = state.window_chrome(app_palette, true);
        let payload: Value =
            serde_json::from_str(&chrome_payload(&window, true, app_palette, None))
                .expect("合法 JSON");
        assert_eq!(payload["title"], "Demo");
        assert_eq!(payload["close_confirmation"], true);
        assert_eq!(payload["main"]["text"], "确认");
        assert_eq!(payload["main"]["bg"], "#3390ec");
        assert_eq!(payload["main"]["fg"], "#ffffff");
        assert_eq!(payload["main"]["active"], true);
        assert_eq!(payload["secondary"]["text"], "取消");
        assert_eq!(payload["secondary"]["bg"], Value::Null);
        assert_eq!(payload["secondary"]["active"], false);
        assert_eq!(payload["secondary"]["progress"], true);
        assert_eq!(payload["secondary"]["position"], "top");
        assert_eq!(payload["bottom_bar_color"], "#101010");
        assert_eq!(payload["bar_bg"], "#101010");
        assert_eq!(payload["page_bg"], "#1e293b");
        assert_eq!(payload["header_bg"], "#26324a");
        assert_eq!(payload["header_fg"], "#ffffff");
        assert_eq!(payload["app_header_bg"], "#26324a");
        assert_eq!(payload["app_header_fg"], "#ffffff");
        assert_eq!(payload["app_bg"], "#1e293b");
        assert_eq!(payload["app_fg"], "#ffffff");
        assert_eq!(payload["app_accent"], "#2aabee");
        assert_eq!(payload["dark"], true);

        let empty = ChromeState {
            launch_id: 4,
            title: "Mini App".to_owned(),
            back_button: false,
            header_color: None,
            background_color: None,
            expanded: false,
            main_button: None,
            secondary_button: None,
            bottom_bar_color: None,
            settings_button: false,
        };
        let window = empty.window_chrome(app_palette, true);
        let payload: Value =
            serde_json::from_str(&chrome_payload(&window, false, app_palette, None))
                .expect("合法 JSON");
        assert_eq!(payload["main"], Value::Null);
        assert_eq!(payload["secondary"], Value::Null);
        assert_eq!(payload["close_confirmation"], false);
        assert_eq!(payload["bottom_bar_color"], Value::Null);
        assert_eq!(payload["bar_bg"], "#26324a");
        assert_eq!(payload["page_bg"], "#1e293b");
    }

    #[test]
    fn chrome_payload_keeps_app_colors_for_collapsed_header_and_page_background() {
        let app_palette = ThemePalette::light();
        let state = ChromeState {
            launch_id: 8,
            title: "Colored".to_owned(),
            back_button: false,
            // 页面声明蓝色标题栏：展开态用页面色，收起态仍回 App 的浅色主题。
            header_color: Some(0x3390ec),
            background_color: Some(0x101820),
            expanded: false,
            main_button: None,
            secondary_button: None,
            bottom_bar_color: Some(0x202830),
            settings_button: false,
        };
        let window = state.window_chrome(app_palette, false);
        let payload: Value =
            serde_json::from_str(&chrome_payload(&window, false, app_palette, Some(0x101820)))
                .expect("合法 JSON");
        assert_eq!(payload["header_bg"], "#3390ec");
        assert_eq!(payload["header_fg"], "#ffffff");
        assert_eq!(payload["app_header_bg"], "#f5f5f5");
        assert_eq!(payload["app_header_fg"], "#000000");
        assert_eq!(payload["bar_bg"], "#202830");
        assert_eq!(payload["page_bg"], "#101820");
        assert_eq!(payload["app_accent"], "#2aabee");
        assert_eq!(payload["dark"], false);
    }
}
