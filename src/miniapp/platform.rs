//! WebView 后端探测与宿主抽象（Mini App = egui viewport 窗口 + WebView2 子窗口）。
//!
//! 本仓库是 egui 原生客户端；Mini App 需要一个「平台 WebView 后端」
//! 并且是**独立顶层窗口**（不是嵌在 egui 主窗口里的子窗口）：
//! 独立窗口有自己的标题栏 / 最小尺寸 / 关闭确认，egui 主窗口只负责会话状态机与
//! 事件泵。平台差异全部压缩在本模块的 trait 后面：
//!
//! 1. BackendStatus：启动前的可用性探测。Windows 上读取 WebView2 Runtime 版本
//!    （HKLM/HKCU EdgeUpdate Clients 注册表）和 WebView2Loader 是否可用
//!    （MSVC 下 webview2-com-sys 静态链接 WebView2LoaderStatic，不需要 DLL；
//!    GNU 工具链才需要随包分发 DLL）。Android 上由 Kotlin `MiniAppSheet` Activity
//!    承载系统 WebView，编译期即视为可用（运行时 JNI 失败由 create 报错）。其它平台
//!    如实报告「宿主未接入」。
//! 2. WebViewHost：平台后端（Windows 实现见 webview2 子模块：独立窗口 + 自己的
//!    消息泵线程 + WebView2 控制器；Android 实现见 android 子模块：原生抽屉 Activity
//!    + JNI 回调队列）。UnavailableHost 是占位实现，所有操作返回明确错误，UI 据此
//!    提示用户，不 panic。
//! 3. WindowChrome / ButtonChrome / BottomBarChrome / WindowPlacement：窗口标题栏与
//!    底栏的纯数据（标题 / 返回按钮 / 主题色 / settings 按钮 / 主次按钮 + 次按钮
//!    position: left/top/right/bottom），以及初始尺寸换算，都可跨平台单测。
//! 4. HostEvent：后端 → App 的事件队列（含页面消息、标题栏 / 底栏按钮点击、视口、
//!    窗口可见性、导航请求），App 每帧 poll_events 取走。
//!
//! 线程模型：egui 窗口与外壳在**主线程**；WebView2 子窗口与控制器在**后端消息泵线程**
//! （COM 对象线程亲和，且在 egui 帧回调里同步创建控制器会稳定 E_ABORT）。所以 trait 只有
//! 「发命令 + 取事件」两类操作，具体实现内部用 mpsc 通道；子窗口建在 worker 线程、父窗口
//! 属于主线程，这种跨线程父子关系 Win32 允许（实际可行）。

use std::path::PathBuf;

/// 可用的平台 WebView 后端种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// Windows WebView2（Microsoft Edge WebView2 Runtime）。
    WebView2,
    /// Linux WebKitGTK（本仓库尚未接入）。
    WebKitGtk,
    /// macOS WKWebView（本仓库尚未接入）。
    WkWebView,
    /// wry 跨平台后端（feature wry-backend：Windows WebView2 / macOS WKWebView / Linux WebKitGTK）。
    Wry,
    /// Android 原生 WebView 抽屉（Kotlin `com.catmoecircle.tdeeeg.MiniAppSheet` Activity）。
    AndroidSheet,
    /// 没有任何可用后端。
    None,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Backend::WebView2 => "WebView2",
            Backend::WebKitGtk => "WebKitGTK",
            Backend::WkWebView => "WKWebView",
            Backend::Wry => "wry",
            Backend::AndroidSheet => "AndroidSheet",
            Backend::None => "none",
        }
    }
}

/// 启动前的后端可用性。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendStatus {
    pub backend: Backend,
    /// WebView2 运行时版本（注册表 pv；其它平台为 None）。
    pub runtime_version: Option<String>,
    /// WebView2Loader 可用（DLL 随包分发或已静态链接进 exe）。
    pub loader_present: bool,
    /// 不可用原因；None 表示可用。
    pub reason: Option<String>,
}

impl BackendStatus {
    /// 当前平台探测（无副作用，可在启动时调用一次）。
    pub fn detect() -> Self {
        // Android 走原生 Activity 抽屉，优先于编译期可选的 wry（wry 在 Android 上未接入）。
        #[cfg(target_os = "android")]
        {
            android_sheet_status()
        }
        #[cfg(all(not(target_os = "android"), feature = "wry-backend"))]
        {
            // wry 是编译期可选的跨平台后端；编入即视为可用（运行期缺少系统 WebView
            // 时 wry 的 build_as_child 会返回错误，宿主会把它作为 CreateFailed 上报）。
            BackendStatus {
                backend: Backend::Wry,
                runtime_version: None,
                loader_present: true,
                reason: None,
            }
        }
        #[cfg(all(not(target_os = "android"), not(feature = "wry-backend")))]
        {
            #[cfg(windows)]
            {
                let runtime = webview2_runtime_version();
                assess_with_embedded(
                    runtime.as_deref(),
                    webview2_loader_present(),
                    loader_embedded(),
                )
            }
            #[cfg(not(windows))]
            {
                BackendStatus {
                    backend: Backend::None,
                    runtime_version: None,
                    loader_present: false,
                    reason: Some(crate::i18n::tr_text(
                        "Mini App 宿主目前只接入 Windows WebView2（独立窗口）；用 wry-backend feature 可在 Linux/macOS 上启用 wry WebView（未验证）",
                    )),
                }
            }
        }
    }

    /// 是否真的可以创建 Mini App 窗口。
    pub fn available(&self) -> bool {
        self.reason.is_none()
            && matches!(
                self.backend,
                Backend::WebView2 | Backend::Wry | Backend::AndroidSheet
            )
    }

    /// 不可用原因（面向用户）；可用时给空字符串。
    pub fn reason_zh(&self) -> String {
        self.reason.clone().unwrap_or_default()
    }
}

/// Android 原生抽屉后端的状态：Kotlin Activity 与 JNI 导出随 APK 一起编译，
/// 不需要 WebView2 Runtime / loader；JNI 启动失败由 AndroidSheetHost::create 上报。
/// 单独成纯函数，桌面单测也能验证 `available()` / `name()` 口径（探测本身仍只在 Android 用）。
pub fn android_sheet_status() -> BackendStatus {
    BackendStatus {
        backend: Backend::AndroidSheet,
        runtime_version: None,
        loader_present: true,
        reason: None,
    }
}

/// WebView2Loader 是否已静态链接进 exe。
///
/// webview2-com-sys 在 MSVC 工具链下链接 WebView2LoaderStatic（静态库），把
/// loader 链进二进制，运行期不需要 WebView2Loader.dll；GNU 工具链才链接
/// WebView2Loader.dll 的导入库、需要随包分发。本仓库 Windows 发布用 MSVC，
/// 因此正常构建里 loader 恒可用；GNU 构建如实要求 DLL。
pub fn loader_embedded() -> bool {
    cfg!(all(target_os = "windows", target_env = "msvc"))
}

/// 纯函数：根据「运行时版本 + loader 是否在」推导状态（便于跨平台单测）。
pub fn assess(runtime_version: Option<&str>, loader_present: bool) -> BackendStatus {
    assess_with_embedded(runtime_version, loader_present, false)
}

/// 纯函数：把「loader 静态链接」也算成可用（Windows MSVC 正常构建走这里）。
pub fn assess_with_embedded(
    runtime_version: Option<&str>,
    loader_present: bool,
    loader_embedded: bool,
) -> BackendStatus {
    let loader_ok = loader_present || loader_embedded;
    match (runtime_version, loader_ok) {
        (Some(version), true) => BackendStatus {
            backend: Backend::WebView2,
            runtime_version: Some(version.to_owned()),
            loader_present: true,
            reason: None,
        },
        (Some(version), false) => BackendStatus {
            backend: Backend::WebView2,
            runtime_version: Some(version.to_owned()),
            loader_present: false,
            reason: Some(format!(
                "WebView2 运行时已安装（v{version}），但 WebView2Loader 未随包分发，无法创建 Mini App 窗口"
            )),
        },
        (None, _) => BackendStatus {
            backend: Backend::WebView2,
            runtime_version: None,
            loader_present: loader_ok,
            reason: Some(
                "未检测到 Microsoft Edge WebView2 Runtime，无法创建 Mini App 窗口".to_owned(),
            ),
        },
    }
}

/// 次按钮相对主按钮的位置（web_app_setup_secondary_button 的 position 字段）。
///
/// /// 次要按钮位置：left / top / right / bottom，
/// bottom；缺省 / 未知值都回退 left（Bot API 的默认值
/// Left）。top / bottom 时主次按钮上下两行，底栏高度翻倍。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SecondaryButtonPosition {
    /// 次按钮在左、主按钮在右（默认）。
    #[default]
    Left,
    /// 次按钮在主按钮上方（两行）。
    Top,
    /// 主按钮在左、次按钮在右。
    Right,
    /// 次按钮在主按钮下方（两行）。
    Bottom,
}

impl SecondaryButtonPosition {
    /// 解析 SDK 的 position 字符串；未知值回退默认（left）
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "right" => Self::Right,
            "top" => Self::Top,
            "bottom" => Self::Bottom,
            _ => Self::Left,
        }
    }

    /// 是否上下两行布局（top / bottom）。
    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

/// 主按钮 / 次按钮的外观（WebApp MainButton / SecondaryButton）。
///
/// 由页面通过 web_app_setup_main_button / web_app_setup_secondary_button 下发，
/// 宿主画在 Mini App 窗口底栏。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ButtonChrome {
    pub text: String,
    /// 按钮底色（0xRRGGBB；None 回退主题 button_color）。
    pub background: Option<u32>,
    /// 文字色（0xRRGGBB；None 回退主题 button_text_color）。
    pub foreground: Option<u32>,
    /// 可点（is_active）。
    pub active: bool,
    /// 文字换成转圈（is_progress_visible）。
    pub progress: bool,
    /// 次按钮的相对位置（只有次按钮消费这个字段；主按钮恒在底栏主位）。
    pub position: SecondaryButtonPosition,
}

/// Mini App 窗口底栏（主 / 次按钮；都没有时不占内容高度）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BottomBarChrome {
    pub main: Option<ButtonChrome>,
    pub secondary: Option<ButtonChrome>,
    /// 底栏背景（0xRRGGBB；None 回退主题 bottom_bar_bg_color）。
    pub background: Option<u32>,
}

impl BottomBarChrome {
    /// 是否要占位（有任意一个按钮）。
    pub fn is_visible(&self) -> bool {
        self.main.is_some() || self.secondary.is_some()
    }

    /// 次按钮的相对位置（没有次按钮时回默认 left；布局先看 rows()）。
    pub fn secondary_position(&self) -> SecondaryButtonPosition {
        self.secondary
            .as_ref()
            .map(|button| button.position)
            .unwrap_or_default()
    }

    /// 底栏行数：主次按钮都在、且次按钮在 top / bottom 时是两行（高度翻倍）。
    ///
    /// 只有一个按钮时不可能是两行；left / right 时主次并排，仍是一行。
    pub fn rows(&self) -> u32 {
        if self.main.is_some()
            && self.secondary.is_some()
            && self.secondary_position().is_vertical()
        {
            2
        } else {
            1
        }
    }
}

/// Mini App 独立窗口的标题栏状态（宿主自绘 40pt 标题栏）+ 底栏按钮。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowChrome {
    /// 对应的 Mini App 会话（launch_id；路由命令用）。
    pub launch_id: i64,
    /// 窗口标题（bot 名 / 页面标题）。
    pub title: String,
    /// 是否显示返回按钮（有导航历史 / app 声明 back button 时）。
    pub back_visible: bool,
    /// 标题栏背景色（0xRRGGBB）。
    pub background: u32,
    /// 标题栏前景色（0xRRGGBB，文字 / 图标）。
    pub foreground: u32,
    /// 是否深色（DWM 原生边框 / 阴影配色跟随）。
    pub dark: bool,
    /// 页面声明了 settings 按钮（web_app_setup_settings_button）。
    pub settings_visible: bool,
    /// 底栏主 / 次按钮（没有时底栏不占高度）。
    pub bottom_bar: BottomBarChrome,
}

impl Default for WindowChrome {
    fn default() -> Self {
        Self {
            launch_id: 0,
            title: "Mini App".to_owned(),
            back_visible: false,
            background: 0x1e293b,
            foreground: 0xffffff,
            dark: true,
            settings_visible: false,
            bottom_bar: BottomBarChrome::default(),
        }
    }
}

/// 内容区矩形（物理像素，相对父窗口客户区左上角）。
///
/// egui 布局出来的是逻辑点，交给 WebView2 前必须换成物理像素（高 DPI 下差 1.5~2 倍），
/// 所以这个类型只表示物理像素，转换在 App 侧统一做。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// 在宿主窗口里创建 WebView2 子窗口的参数。
#[derive(Debug, Clone)]
pub struct WebViewCreate {
    pub launch_id: i64,
    /// 已通过 policy 校验的 https URL。
    pub url: String,
    pub title: String,
    /// 注入脚本（bridge::BRIDGE_SCRIPT）：文档创建时先于页面脚本执行。
    pub bridge_script: &'static str,
    /// 父窗口 HWND（egui viewport 的窗口；WebView2 子窗口挂在它下面）。
    pub parent_hwnd: isize,
    /// 初始内容区（物理像素）。
    pub bounds: WindowRect,
}

impl Default for WebViewCreate {
    fn default() -> Self {
        Self {
            launch_id: 0,
            url: String::new(),
            title: "Mini App".to_owned(),
            bridge_script: crate::miniapp::bridge::BRIDGE_SCRIPT,
            parent_hwnd: 0,
            bounds: WindowRect::default(),
        }
    }
}

/// 平台 WebView 推给 App 的事件。
///
/// 独立窗口 / WebView2 都在后端自己的消息泵线程上，回调不能直接借用 App，
/// 所以后端把事件塞进队列，由 App 每帧 poll_events() 取走并驱动状态机。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostEvent {
    /// 窗口 + 控制器创建完成（已开始导航）。
    Created { launch_id: i64 },
    /// 创建失败（运行时缺失 / COM 失败 / 窗口创建失败）。
    CreateFailed { launch_id: i64, error: String },
    /// 顶层导航完成（失败也发，error 非空表示失败）。
    PageLoaded {
        launch_id: i64,
        error: Option<String>,
    },
    /// 页面通过 SDK 桥发来的一条消息（原始线格式，App 侧 normalize + 解析）。
    PageMessage { launch_id: i64, raw: String },
    /// 文档标题变化（窗口标题跟随）。
    TitleChanged { launch_id: i64, title: String },
    /// 导航历史 / 当前 URL 变化（决定标题栏返回按钮显隐）。
    NavigationChanged { launch_id: i64, can_go_back: bool },
    /// 原生底栏主按钮被点击（Android 抽屉由 Kotlin 画底栏；桌面由 egui 外壳直接驱动 Manager）。
    MainButtonPressed { launch_id: i64 },
    /// 原生底栏次按钮被点击（Android 抽屉由 Kotlin 画底栏；桌面由 egui 外壳直接驱动 Manager）。
    SecondaryButtonPressed { launch_id: i64 },

    /// 页面发起的导航被判为外部链接：后端已取消导航，请 App 确认后用系统浏览器打开。
    NavigationRequested { launch_id: i64, url: String },
    /// 页面导航被安全策略拦截（非 https / 内网 / t.me 等）。
    NavigationBlocked { launch_id: i64, url: String },
    /// 用户点了窗口关闭按钮 / Alt+F4：App 先走关闭确认逻辑。
    CloseRequested { launch_id: i64 },
    /// 窗口已经销毁（后端 Close 之后 / 用户强制关）。
    WindowClosed { launch_id: i64 },
    /// 渲染进程崩溃 / 无响应。
    RenderProcessFailed { launch_id: i64, reason: String },
}

/// 平台 WebView 宿主：在 App 提供的父窗口里装一个 WebView2 子窗口。
///
/// 外壳（标题栏 / 底栏 / 配色）由 egui 画，宿主只管内容区：创建、改尺寸、求值、关闭、
/// 以及把页面侧事件排队交给 App。
pub trait WebViewHost {
    fn backend(&self) -> BackendStatus;
    fn create(&mut self, create: &WebViewCreate) -> Result<(), String>;
    /// 同步内容区（父窗口客户区坐标，物理像素）。
    fn set_bounds(&mut self, launch_id: i64, bounds: WindowRect) -> Result<(), String>;
    fn evaluate(&mut self, launch_id: i64, script: &str) -> Result<(), String>;
    fn navigate(&mut self, launch_id: i64, url: &str) -> Result<(), String>;
    fn close(&mut self, launch_id: i64);
    /// 取走自上次调用以来后端产生的事件（非阻塞；无事件返回空）。
    fn poll_events(&mut self) -> Vec<HostEvent>;
}

/// 没有真实后端时的占位实现：所有操作返回带原因的错误，不 panic。
pub struct UnavailableHost {
    status: BackendStatus,
}

impl UnavailableHost {
    pub fn new(status: BackendStatus) -> Self {
        Self { status }
    }
}

impl WebViewHost for UnavailableHost {
    fn backend(&self) -> BackendStatus {
        self.status.clone()
    }

    fn create(&mut self, _create: &WebViewCreate) -> Result<(), String> {
        Err(self.status.reason_zh())
    }

    fn navigate(&mut self, _launch_id: i64, _url: &str) -> Result<(), String> {
        Err(self.status.reason_zh())
    }

    fn set_bounds(&mut self, _launch_id: i64, _bounds: WindowRect) -> Result<(), String> {
        Err(self.status.reason_zh())
    }

    fn evaluate(&mut self, _launch_id: i64, _script: &str) -> Result<(), String> {
        Err(self.status.reason_zh())
    }

    fn close(&mut self, _launch_id: i64) {}

    fn poll_events(&mut self) -> Vec<HostEvent> {
        Vec::new()
    }
}

/// WebView2Loader.dll 是否随包分发：先看 exe 同目录，再看 exe/bin。
pub fn webview2_loader_present() -> bool {
    loader_candidates().iter().any(|path| path.is_file())
}

fn loader_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join("WebView2Loader.dll"));
            paths.push(dir.join("bin").join("WebView2Loader.dll"));
        }
    }
    paths
}

/// 独立窗口初始位置 / 尺寸（逻辑点 → 由平台层按 DPI 放大）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowPlacement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Mini App 窗口的最小尺寸（逻辑点，下限附近）。
pub const MIN_WINDOW_SIZE: (f32, f32) = (320.0, 480.0);
/// 初始尺寸上限（逻辑点）。
///
/// Mini App 是移动优先的页面：都开**竖屏**窗口，避免 BotFather 这类页面
/// 在大宽度下被拉成两栏。
pub const MAX_INITIAL_SIZE: (f32, f32) = (460.0, 780.0);

/// Mini App 窗口的初始尺寸（逻辑点）。
///
/// 宽 460（移动端比例），高最多 720；屏幕矮时按工作区 85% 收缩
/// 再夹进最小 360x480。
pub fn viewport_initial_size(monitor: (f32, f32)) -> (f32, f32) {
    let (monitor_w, monitor_h) = (monitor.0.max(320.0), monitor.1.max(480.0));
    let width = 460.0_f32.min(monitor_w * 0.9).max(MIN_WINDOW_SIZE.0);
    let height = 720.0_f32.min(monitor_h * 0.85).max(MIN_WINDOW_SIZE.1);
    (width.round(), height.round())
}

/// 纯函数：算独立窗口的初始矩形（逻辑点）。
///
/// - 尺寸：宽取主窗口的 80%、高取主窗口的 90%，夹在 320x480 与 460x780 之间（竖屏）；
/// - 位置：在主窗口客户区里居中，再夹进工作区（避免出屏）。
pub fn initial_window_placement(
    owner: (f32, f32, f32, f32),
    work_area: (f32, f32, f32, f32),
) -> WindowPlacement {
    let (owner_x, owner_y, owner_w, owner_h) = owner;
    let (work_x, work_y, work_w, work_h) = work_area;
    let width = (owner_w * 0.8).clamp(MIN_WINDOW_SIZE.0, MAX_INITIAL_SIZE.0);
    let height = (owner_h * 0.9).clamp(MIN_WINDOW_SIZE.1, MAX_INITIAL_SIZE.1);
    let mut x = owner_x + (owner_w - width) * 0.5;
    let mut y = owner_y + (owner_h - height) * 0.5;
    if work_w > 0.0 {
        x = x.clamp(work_x, (work_x + work_w - width).max(work_x));
    }
    if work_h > 0.0 {
        y = y.clamp(work_y, (work_y + work_h - height).max(work_y));
    }
    WindowPlacement {
        x: x.round() as i32,
        y: y.round() as i32,
        width: width.round() as i32,
        height: height.round() as i32,
    }
}

/// 读 WebView2 运行时版本：HKLM(WOW6432Node) / HKCU 的 EdgeUpdate Clients 键。
#[cfg(all(windows, not(feature = "wry-backend")))]
fn webview2_runtime_version() -> Option<String> {
    const GUID: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    let sources: [(windows::Win32::System::Registry::HKEY, String); 3] = [
        (
            windows::Win32::System::Registry::HKEY_LOCAL_MACHINE,
            format!("SOFTWARE\\WOW6432Node\\Microsoft\\EdgeUpdate\\Clients\\{GUID}"),
        ),
        (
            windows::Win32::System::Registry::HKEY_LOCAL_MACHINE,
            format!("SOFTWARE\\Microsoft\\EdgeUpdate\\Clients\\{GUID}"),
        ),
        (
            windows::Win32::System::Registry::HKEY_CURRENT_USER,
            format!("SOFTWARE\\Microsoft\\EdgeUpdate\\Clients\\{GUID}"),
        ),
    ];
    for (root, subkey) in sources {
        if let Some(version) = read_registry_sz(root, &subkey, "pv") {
            if !version.trim().is_empty() {
                return Some(version);
            }
        }
    }
    None
}

#[cfg(all(windows, not(feature = "wry-backend")))]
fn read_registry_sz(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    value: &str,
) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};

    let subkey: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let value: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buffer = [0u16; 256];
    let mut size = (buffer.len() * std::mem::size_of::<u16>()) as u32;
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let chars = (size as usize / std::mem::size_of::<u16>()).saturating_sub(1);
    Some(String::from_utf16_lossy(&buffer[..chars.min(buffer.len())]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assess_requires_runtime_and_loader() {
        let ready = assess(Some("158.0.4370.45"), true);
        assert!(ready.available());
        assert_eq!(ready.backend, Backend::WebView2);
        assert_eq!(ready.runtime_version.as_deref(), Some("158.0.4370.45"));

        let no_loader = assess(Some("158.0.4370.45"), false);
        assert!(!no_loader.available());
        assert!(no_loader.reason_zh().contains("WebView2Loader"));

        let no_runtime = assess(None, true);
        assert!(!no_runtime.available());
        assert!(no_runtime.reason_zh().contains("WebView2 Runtime"));
    }

    #[test]
    fn embedded_loader_counts_as_available() {
        let embedded = assess_with_embedded(Some("158.0.4370.45"), false, true);
        assert!(embedded.available());
        assert!(embedded.loader_present);
        let no_runtime = assess_with_embedded(None, false, true);
        assert!(!no_runtime.available());
        assert!(no_runtime.reason_zh().contains("WebView2 Runtime"));
        assert_eq!(
            loader_embedded(),
            cfg!(all(target_os = "windows", target_env = "msvc"))
        );
    }

    #[test]
    fn initial_placement_centers_on_owner() {
        let placement =
            initial_window_placement((0.0, 0.0, 1600.0, 1000.0), (0.0, 0.0, 1920.0, 1080.0));
        // 竖屏上限 460x780（1600*0.8=1280 截到 460，1000*0.9=900 截到 780）
        assert_eq!((placement.width, placement.height), (460, 780));
        assert_eq!(placement.x, 570);
        assert_eq!(placement.y, 110);
    }

    #[test]
    fn initial_placement_shrinks_with_small_owner() {
        let placement =
            initial_window_placement((100.0, 50.0, 800.0, 600.0), (0.0, 0.0, 1920.0, 1080.0));
        // 800*0.8 = 640 → 截到宽度上限 460；600*0.9 = 540 在区间内
        assert_eq!((placement.width, placement.height), (460, 540));
        assert_eq!(placement.x, 100 + (800 - 460) / 2);
        assert_eq!(placement.y, 50 + (600 - 540) / 2);
    }

    #[test]
    fn initial_placement_respects_minimum_and_work_area() {
        let tiny = initial_window_placement((0.0, 0.0, 100.0, 100.0), (0.0, 0.0, 1920.0, 1080.0));
        assert_eq!((tiny.width, tiny.height), (320, 480));
        let clamped =
            initial_window_placement((1800.0, 1000.0, 400.0, 300.0), (0.0, 0.0, 1920.0, 1080.0));
        assert!(clamped.x + clamped.width <= 1920);
        assert!(clamped.y + clamped.height <= 1080);
    }

    #[test]
    fn window_chrome_default_is_dark_header() {
        let chrome = WindowChrome::default();
        assert_eq!(chrome.launch_id, 0);
        assert_eq!(chrome.background, 0x1e293b);
        assert_eq!(chrome.foreground, 0xffffff);
        assert!(chrome.dark);
        assert!(!chrome.back_visible);
    }

    #[test]
    fn unavailable_host_never_panics_and_reports_reason() {
        let mut host = UnavailableHost::new(assess(None, false));
        let create = WebViewCreate {
            launch_id: 1,
            url: "https://app.example/".to_owned(),
            title: "Demo".to_owned(),
            bridge_script: crate::miniapp::bridge::BRIDGE_SCRIPT,
            parent_hwnd: 0,
            bounds: WindowRect {
                x: 0,
                y: 40,
                width: 320,
                height: 480,
            },
        };
        let error = host.create(&create).unwrap_err();
        assert!(error.contains("WebView2"));
        assert!(host.navigate(1, "https://app.example/x").is_err());
        assert!(host.evaluate(1, "1+1").is_err());
        assert!(host.set_bounds(1, WindowRect::default()).is_err());
        host.close(1);
        assert!(host.poll_events().is_empty());
        assert_eq!(host.backend().backend, Backend::WebView2);
    }

    #[test]
    fn loader_candidates_are_under_exe_dir() {
        let candidates = loader_candidates();
        assert!(candidates
            .iter()
            .all(|path| path.ends_with("WebView2Loader.dll")));
        assert!(candidates.len() >= 2);
    }

    #[test]
    fn wry_status_is_available_without_webview2_runtime() {
        let status = BackendStatus {
            backend: Backend::Wry,
            runtime_version: None,
            loader_present: true,
            reason: None,
        };
        assert!(status.available());
        assert_eq!(status.backend.name(), "wry");
        assert_eq!(status.reason_zh(), "");
    }

    #[test]
    fn android_sheet_status_is_available_without_webview2_runtime() {
        let status = android_sheet_status();
        assert_eq!(status.backend, Backend::AndroidSheet);
        assert_eq!(status.backend.name(), "AndroidSheet");
        assert!(status.available());
        assert_eq!(status.reason_zh(), "");
        assert_eq!(status.runtime_version, None);
        assert!(status.loader_present);
        // 后端种类必须是可用的真实后端，不能退回 None / 占位。
        assert_ne!(status.backend, Backend::None);
    }

    #[test]
    fn detect_is_stable_and_honest() {
        let status = BackendStatus::detect();
        if status.available() {
            assert!(matches!(
                status.backend,
                Backend::WebView2 | Backend::Wry | Backend::AndroidSheet
            ));
            if status.backend == Backend::WebView2 {
                assert!(status.runtime_version.is_some());
            }
            assert!(status.loader_present);
        } else {
            assert!(!status.reason_zh().is_empty());
        }
        assert_eq!(status.available(), status.reason.is_none());
    }

    fn button(text: &str, position: SecondaryButtonPosition) -> ButtonChrome {
        ButtonChrome {
            text: text.to_owned(),
            background: None,
            foreground: None,
            active: true,
            progress: false,
            position,
        }
    }

    #[test]
    fn secondary_position_parses_sdk_values_and_defaults_to_left() {
        assert_eq!(
            SecondaryButtonPosition::default(),
            SecondaryButtonPosition::Left
        );
        assert_eq!(
            SecondaryButtonPosition::parse("left"),
            SecondaryButtonPosition::Left
        );
        assert_eq!(
            SecondaryButtonPosition::parse("RIGHT"),
            SecondaryButtonPosition::Right
        );
        assert_eq!(
            SecondaryButtonPosition::parse(" top "),
            SecondaryButtonPosition::Top
        );
        assert_eq!(
            SecondaryButtonPosition::parse("Bottom"),
            SecondaryButtonPosition::Bottom
        );
        // 没有约定的值 兜底 left，不能画到不存在的布局上。
        assert_eq!(
            SecondaryButtonPosition::parse("diagonal"),
            SecondaryButtonPosition::Left
        );
        assert_eq!(
            SecondaryButtonPosition::parse(""),
            SecondaryButtonPosition::Left
        );
        assert!(!SecondaryButtonPosition::Left.is_vertical());
        assert!(!SecondaryButtonPosition::Right.is_vertical());
        assert!(SecondaryButtonPosition::Top.is_vertical());
        assert!(SecondaryButtonPosition::Bottom.is_vertical());
    }

    #[test]
    fn bottom_bar_rows_double_only_for_vertical_secondary() {
        let mut bar = BottomBarChrome::default();
        assert!(!bar.is_visible());
        assert_eq!(bar.rows(), 1);

        bar.main = Some(button("Go", SecondaryButtonPosition::Left));
        assert!(bar.is_visible());
        assert_eq!(bar.rows(), 1);
        // 只有主按钮时次按钮位置是默认值，不参与布局。
        assert_eq!(bar.secondary_position(), SecondaryButtonPosition::Left);

        bar.secondary = Some(button("Back", SecondaryButtonPosition::Right));
        assert_eq!(bar.rows(), 1);
        bar.secondary = Some(button("Back", SecondaryButtonPosition::Left));
        assert_eq!(bar.rows(), 1);
        bar.secondary = Some(button("Back", SecondaryButtonPosition::Top));
        assert_eq!(bar.rows(), 2);
        assert_eq!(bar.secondary_position(), SecondaryButtonPosition::Top);
        bar.secondary = Some(button("Back", SecondaryButtonPosition::Bottom));
        assert_eq!(bar.rows(), 2);

        // 只有次按钮时即使 position 是 top/bottom 也只有一行（没有主按钮可叠）。
        let mut solo = BottomBarChrome::default();
        solo.secondary = Some(button("Back", SecondaryButtonPosition::Bottom));
        assert_eq!(solo.rows(), 1);
    }
}
