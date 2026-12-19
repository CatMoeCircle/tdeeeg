//! Mini App 宿主的 App 接线：独立窗口生命周期 + TDLib 打开链路 + 桥接。
//!
//! Mini App 的结构走**独立顶层窗口**（见 miniapp::webview2）：窗口、标题栏、
//! WebView2 和消息泵都在后端自己的线程上；本文件只做三件事：
//! - 打开链路：资料页 Bot 主 Mini App → getMainWebApp → miniapp::Manager::request_open
//!   → Effect::CreateWindow → host.create（拿不到 URL 时明确报错，不假成功）；
//! - 事件泵：每帧 host.poll_events()，把页面消息 / 标题 / 返回 / 关闭请求喂给状态机；
//! - Effect 执行：建窗 / 求值 / TDLib 请求 / 外链确认 / 关闭确认 / 标题栏刷新；
//!   安全模式与外链确认用主窗口里的 egui Modal 弹（Mini App 是独立窗口，不会被挡）。
//!
//! 接线落点：
//! - app/egui_ui.rs 每帧调用 miniapp_frame(ctx)；
//! - app/ui_bridge.rs：ProfileUiAction::OpenBotMiniApp → open_miniapp；
//! - app/updates.rs：handle_update 开头调用 miniapp_handle_update(update)。
//!
//! 调试钩子（只在本机截图 / 验收用，均写在 debug 构建里）：
//! - TD_MINIAPP=https://...   跳过 TDLib 直接打开一个 URL；
//! - TD_MINIAPP_TRACE=1       打印事件 / 动作 / 页面消息（只打日志，不注入任何东西）；
//! - TD_MINIAPP_PROBE=1       页面加载后注入一次假的 SDK 会话（ready / 主按钮 / 返回按钮）；
//! - TD_MINIAPP_MENU=1        页面加载后自动弹一次 ⋯ 菜单（截图验收 popup 用）；
//! - TD_MINIAPP_AVATAR=<path> 指定标题栏头像图片。

use std::collections::BTreeMap;
#[cfg(not(target_os = "android"))]
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::*;

// TDLib 类型层：支付表单 / 发送支付走 typed 构造函数（assets/td_api.tl 生成，禁止手改）。
use crate::tdlib::api::td_api as td;

#[cfg(not(target_os = "android"))]
use crate::miniapp::shell_ui;
use crate::miniapp::{
    actions_for_effects, ChromeState, CloseReason, Effect, HostAction, HostEvent, LockdownRules,
    Manager, OpenDecision, OpenRequest, OpenStatus, UnavailableHost, Viewport, WebViewCreate,
    WebViewHost, WindowRect,
};
#[cfg(not(target_os = "android"))]
use crate::ui::pages::miniapp::MoreAction;
use crate::ui::pages::miniapp::{
    ClosePrompt, ConsentPrompt, ExternalPrompt, MiniAppAction, PopupButton, PopupPrompt,
};

/// 等待 TDLib 回包的打开请求。
#[derive(Debug, Clone)]
struct PendingOpen {
    title: String,
    button_text: String,
    bot_user_id: i64,
    chat_id: i64,
}

/// ⋯ 更多菜单（独立 popup viewport，浮在 WebView2 子窗口上面）。
#[cfg(not(target_os = "android"))]
#[derive(Debug, Clone)]
struct MoreMenu {
    launch_id: i64,
    viewport_id: egui::ViewportId,
    /// 屏幕坐标（点）。
    pos: egui::Pos2,
    size: egui::Vec2,
}

/// 更多菜单的绘制输入 / 输出（闭包 'static，所以放共享状态）。
#[cfg(not(target_os = "android"))]
struct MoreShell {
    palette: crate::miniapp::ThemePalette,
    dark: bool,
    items: Vec<(
        crate::ui::pages::miniapp::MoreAction,
        String,
        crate::ui::components::icons::Icon,
    )>,
    /// 展开帧数 / 焦点 / 选中项：纯 UI 状态由 ui 组件读写。
    ui: crate::ui::pages::miniapp::MiniAppUiState,
}

/// 一个 Mini App 的窗口账本。
///
/// 桌面：egui 独立窗口（外壳由 egui 画，内容区是 WebView2 子窗口），全部字段都用到；
/// Android：原生抽屉 Activity，不建 egui 视口，只复用 url / title / 视口 / 可见性记录，
/// 其余桌面专用字段用 `cfg(not(target_os = "android"))` 剔除以保持 Android 零警告。
#[derive(Debug, Clone)]
struct MiniAppWindow {
    #[cfg(not(target_os = "android"))]
    launch_id: i64,
    /// egui viewport id（每个会话一个独立窗口）。
    #[cfg(not(target_os = "android"))]
    viewport_id: egui::ViewportId,
    url: String,
    /// 窗口标题（bot 名）。
    title: String,
    /// 找 HWND 用的唯一标题（decorations(false)，只在任务栏短暂可见）。
    #[cfg(not(target_os = "android"))]
    title_marker: String,
    /// 初始尺寸（逻辑点）。
    #[cfg(not(target_os = "android"))]
    size: (f32, f32),
    /// egui viewport 的 HWND（第一帧后按标题找到）。
    #[cfg(not(target_os = "android"))]
    hwnd: Option<isize>,
    /// WebView2 是否已经创建。
    #[cfg(not(target_os = "android"))]
    created: bool,
    /// 最近一次下发的物理内容区（避免每帧重复 SetBounds）。
    #[cfg(not(target_os = "android"))]
    bounds: Option<WindowRect>,
    /// 最近一次推给页面的视口（逻辑点，避免每帧重复 viewport_changed）。
    page_viewport: (u32, u32),
    /// 最近一次推给页面的可见性。
    visible: bool,
    /// 最近一次画出来的外壳状态（变了就要求子窗口重绘，否则底栏/配色更新看不见）。
    #[cfg(not(target_os = "android"))]
    last_chrome: Option<crate::miniapp::WindowChrome>,
    /// 是否已经把这个窗口提到前台（新建窗口只做一次，避免每帧抢焦点）。
    #[cfg(not(target_os = "android"))]
    focused_once: bool,
    /// 是否已经按初始尺寸建过窗口（之后尺寸由用户拖动决定）。
    #[cfg(not(target_os = "android"))]
    sized: bool,
    /// 最近一次打印过的 viewport 诊断（仅 TD_MINIAPP_TRACE，去重防刷屏）。
    #[cfg(not(target_os = "android"))]
    diag: String,
}

/// deferred viewport 回调与 App 之间共享的外壳状态。
///
/// egui 的 deferred viewport 回调要求 `Fn + Send + Sync + 'static`，所以状态放 Arc<Mutex>：
/// App 每帧写入 chrome / 主题 / 头像，回调在子窗口重绘时读取并画外壳，把动作写回来。
#[cfg(not(target_os = "android"))]
struct MiniAppShell {
    chrome: crate::miniapp::WindowChrome,
    palette: crate::miniapp::ThemePalette,
    avatar: Option<egui::TextureHandle>,
    output: shell_ui::ShellOutput,
    close_requested: bool,
    focused: bool,
    points_per_pixel: f32,
    outer_rect: Option<egui::Rect>,
    /// 窗口内容区在屏幕上的矩形（点）；⋯ 菜单按它算弹出位置。
    inner_rect: Option<egui::Rect>,
    /// 本帧 Mini App 窗口里有没有按下鼠标（用来收起 ⋯ 菜单）。
    pointer_pressed: bool,
    diag: String,
}

/// Mini App 宿主状态（App 侧；平台窗口在 host 里）。
#[derive(Default)]
pub(crate) struct MiniAppUi {
    /// 会话状态机（容量 / 安全模式 / launch 去重）。
    pub manager: Option<Manager>,
    /// 平台 WebView 后端；None = 本平台没有可用后端（启动时探测一次）。
    pub host: Option<Box<dyn WebViewHost>>,
    /// 探测结果（不可用原因直接给用户看）。
    backend: Option<crate::miniapp::BackendStatus>,
    /// 只探测 / 建宿主一次。
    ensured: bool,
    /// 每个会话的标题栏状态（Effect::Chrome）。
    chrome: BTreeMap<i64, ChromeState>,
    /// 每个会话的导航历史状态（决定返回按钮显隐）。
    can_go_back: BTreeMap<i64, bool>,
    /// 每个会话的 egui 窗口（外壳 + WebView2 子窗口）。
    windows: BTreeMap<i64, MiniAppWindow>,
    /// 每个会话的 bot 头像纹理（有头像时标题栏贴真图）。
    #[cfg(not(target_os = "android"))]
    avatars: BTreeMap<i64, egui::TextureHandle>,
    /// 每个会话的 deferred viewport 共享状态。
    #[cfg(not(target_os = "android"))]
    shells: BTreeMap<i64, std::sync::Arc<std::sync::Mutex<MiniAppShell>>>,
    /// ⋯ 更多菜单的 popup viewport（同一时刻只开一个）。
    #[cfg(not(target_os = "android"))]
    more: Option<MoreMenu>,
    /// 更多菜单的绘制状态（闭包 'static，用 Arc<Mutex> 与 App 交换）。
    #[cfg(not(target_os = "android"))]
    more_shell: Option<std::sync::Arc<std::sync::Mutex<MoreShell>>>,
    /// 更多菜单已弹出的帧数（焦点丢失判断要避开创建后的头几帧）。
    #[cfg(not(target_os = "android"))]
    more_frames: u32,
    /// 每个会话的真实 WebView 内容区尺寸（逻辑点）。
    ///
    /// 这是 viewport_changed 的数据来源：Mini App 用它算 100vh、决定滚动区域；
    /// 一直发写死的初始尺寸会让页面布局和窗口对不上（SDK 的 viewportHeight 也就错）。
    viewport: BTreeMap<i64, Viewport>,
    /// 安全模式确认。
    consent: Option<ConsentPrompt>,
    /// 外链确认。
    external: Option<ExternalPrompt>,
    /// 关闭确认。
    close_prompt: Option<ClosePrompt>,
    /// 网页内弹窗（web_app_open_popup）。
    popup: Option<PopupPrompt>,
    /// 等待 TDLib 回包的自定义方法请求（web_app_invoke_custom_method）。
    custom: BTreeMap<String, PendingCustom>,
    /// 自定义请求序号（@extra 唯一）。
    custom_seq: u64,
    /// 在飞的支付请求（key = 请求 @extra）。
    invoice: BTreeMap<String, PendingInvoice>,
    /// 支付请求序号（@extra 唯一：同一张发票连点两次不会被队列去重吃掉）。
    invoice_seq: u64,
    /// 主窗口里等待用户操作的弹窗（支付确认 / 手动扫码 / 内联查询选会话）。
    app_prompt: Option<AppPrompt>,
    /// 等待回包的打开请求（key = 请求 @extra）。
    pending: BTreeMap<String, PendingOpen>,
    /// 等待 searchPublicChat → getWebAppLinkUrl 两步链路的链接入口请求（key = @extra）。
    links: BTreeMap<String, PendingLink>,
    /// Mini App 打开请求（链接 / 内联按钮）的 @extra 序号（同一机器人可连续点多次）。
    open_seq: u64,
    /// 调试钩子 TD_MINIAPP 是否已处理。
    debug_done: bool,
    /// 调试钩子 TD_MINIAPP_MENU 是否已经弹过一次菜单。
    #[cfg(not(target_os = "android"))]
    menu_debug_done: bool,
}

/// 一条在飞的 Mini App 链接入口请求（key = 请求 @extra）。
///
/// 链接入口分两步：先 searchPublicChat 拿机器人 user id / 标题，
/// 再 getMainWebApp（主 Mini App）或 getWebAppLinkUrl（短名 Mini App）。
#[derive(Debug, Clone)]
struct PendingLink {
    /// 机器人 @用户名（不带 @）。
    username: String,
    start_parameter: String,
    /// None = 主 Mini App；Some(short_name) = 短名 Mini App。
    short_name: Option<String>,
    /// 点击链接时所在会话（0 = 无上下文）；TDLib getMainWebApp / getWebAppLinkUrl 用它。
    chat_id: i64,
    /// searchPublicChat 回包带回的机器人 user id / 标题。
    bot_user_id: i64,
    title: String,
    /// 当前在飞的 @extra（每推进到下一步换一个 key，避免被上一步的 done() 误清）。
    extra: String,
    /// 当前请求处于哪一步。
    stage: LinkStage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkStage {
    /// 等 searchPublicChat 回包。
    Search,
    /// 短名 Mini App：等 searchWebApp 回包。
    FindApp,
    /// 等 getMainWebApp / getWebAppLinkUrl 回包。
    Url,
}

impl Drop for MiniAppUi {
    fn drop(&mut self) {
        // 退出时关掉全部 Mini App 窗口（独立窗口不会跟着主窗口自动消失）。
        if let Some(manager) = self.manager.as_mut() {
            let _ = manager.shutdown();
        }
        #[cfg(not(target_os = "android"))]
        for window in self.windows.values() {
            if let Some(hwnd) = window.hwnd {
                crate::miniapp::native_frame::uninstall(hwnd);
            }
        }
        self.host = None;
    }
}

/// 拿不到真实 WebView 尺寸时的兜底视口（页面加载完成前 / 后端还没上报）。
fn initial_viewport() -> Viewport {
    Viewport::new(720, 680, true)
}

/// TD_MINIAPP 调试钩子的 URL 校验（只接受 https，和 policy 同口径）。
fn debug_url_allowed(url: &str) -> bool {
    url.trim().starts_with("https://") && url.trim().len() > 8
}

/// 一条等待回包的自定义方法请求（TDLib sendCustomRequest）。
#[derive(Debug, Clone)]
struct PendingCustom {
    launch_id: i64,
    req_id: Value,
}

/// 支付链路的阶段。
///
/// getPaymentForm 与 sendPaymentForm 的回包字段完全不同，但都挂在同一族 @extra 下，
/// 所以靠 @extra 的子范围 + 这张表区分，而不是猜回包字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InvoiceStage {
    /// 已发 getPaymentForm，等表单。
    Form,
    /// 已发 sendPaymentForm，等支付结果。
    Pay,
}

/// 一条在飞的支付请求（key = 请求 @extra）。
#[derive(Debug, Clone)]
struct PendingInvoice {
    launch_id: i64,
    slug: String,
    stage: InvoiceStage,
    /// 发出时刻：TDLib 一直不回包时按它超时回收（否则页面 Promise 永远悬挂）。
    started: std::time::Instant,
}

/// 支付确认弹窗（主窗口 modal_dialog 展示商品名 / 说明 / 价格 + 支付 / 取消）。
#[derive(Debug, Clone)]
struct InvoicePrompt {
    launch_id: i64,
    slug: String,
    form_id: i64,
    title: String,
    description: String,
    price: String,
    /// 表单要求姓名 / 电话 / 邮箱 / 收货地址：桌面端没有填写界面，如实拒绝而不是空着发。
    needs_details: bool,
    /// 普通发票必须带凭据（Stars 不需要）：这一个 bool 决定「没有已保存的卡」时是否直接拒绝。
    needs_credentials: bool,
    /// 付款要带的 `InputCredentials`。
    ///
    /// TDLib 对 `paymentFormTypeRegular` 要求显式给凭据（`credentials` 为 null 只适用于
    /// Stars 支付）。桌面端没有收银台界面，所以只取「已保存的卡」这一条路径。
    /// 没有已保存凭据的普通发票在点「支付」时就如实回 failed，不发一个注定被拒的请求。
    credentials: Option<td::InputCredentials>,
}

/// 扫码框（手动输入二维码内容；摄像头解码未实现，标「未验证」，H7）。
#[derive(Debug, Clone, Default)]
struct ScanPrompt {
    launch_id: i64,
    text: String,
}

/// SDK 的 chat_types → 4 个 bool。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct InlineChatTypes {
    users: bool,
    bots: bool,
    groups: bool,
    channels: bool,
}

impl InlineChatTypes {
    /// 页面是否指定了任何会话类型（全 false = 没指定，按「在当前会话预填」处理）。
    fn any(self) -> bool {
        self.users || self.bots || self.groups || self.channels
    }

    /// 某个会话类型是否在 chat_types 允许范围内（V1：入口可见性只由这里判定）。
    fn allows(self, kind: crate::store::models::ChatKind) -> bool {
        use crate::store::models::ChatKind;
        match kind {
            ChatKind::Private | ChatKind::Secret => self.users,
            ChatKind::Bot => self.bots,
            ChatKind::Group => self.groups,
            ChatKind::Channel => self.channels,
            // 收藏夹不是「会话」，内联查询切过去没有意义。
            ChatKind::Saved => false,
        }
    }
}

/// 内联查询选会话弹窗（chat_types 指定了会话类型时才弹）。
#[derive(Debug, Clone)]
struct InlinePrompt {
    launch_id: i64,
    /// bot 的公开用户名（预填 @"@username query" 用）。
    username: String,
    query: String,
    /// 允许的会话（id, 标题），按 chat_types 过滤后取前若干条。
    chats: Vec<(i64, String)>,
}

/// 主窗口里等待用户操作的一个 Mini App 弹窗（同一时刻只开一个）。
///
/// 为什么只有一个字段而不是每类弹窗各一个：支付 / 扫码 / 选会话都要模态交互，
/// 同时开两个只会互相遮挡，而且哪个动作触发的也无从判断。
#[derive(Debug, Clone)]
enum AppPrompt {
    Invoice(InvoicePrompt),
    Scan(ScanPrompt),
    Inline(InlinePrompt),
}

impl AppPrompt {
    fn launch_id(&self) -> i64 {
        match self {
            Self::Invoice(prompt) => prompt.launch_id,
            Self::Scan(prompt) => prompt.launch_id,
            Self::Inline(prompt) => prompt.launch_id,
        }
    }
}

impl App {
    fn miniapp_lockdown_rules(&self) -> LockdownRules {
        LockdownRules {
            enabled: self.settings.security_extra.lockdown_enabled,
            confirm_mini_apps: self.settings.security_extra.lockdown_mini_apps,
        }
    }

    /// Mini App 主题调色板：取客户端当前真实主题（背景 / 卡片 / 文字 / 品牌色），
    /// 不是写死的一套蓝灰。页面按它渲染，和主窗口配色一致。
    fn miniapp_palette(&self) -> crate::miniapp::ThemePalette {
        crate::miniapp::ThemePalette::from_current()
    }

    /// 启动探测 + 建宿主（只做一次；不可用时后续所有操作都返回明确原因）。
    fn miniapp_ensure(&mut self) {
        if self.miniapp.ensured {
            return;
        }
        let status = crate::miniapp::BackendStatus::detect();
        let host: Box<dyn WebViewHost> = if !status.available() {
            Box::new(UnavailableHost::new(status.clone()))
        } else {
            // Android 走已有的 Kotlin MiniAppSheet 抽屉 Activity（JNI 后端），不需要 WebView2 / wry。
            #[cfg(target_os = "android")]
            {
                Box::new(crate::miniapp::android::AndroidSheetHost::new())
            }
            #[cfg(all(not(target_os = "android"), feature = "wry-backend"))]
            {
                Box::new(crate::miniapp::WryHost::new())
            }
            #[cfg(all(not(target_os = "android"), not(feature = "wry-backend"), windows))]
            {
                let user_data = self.data_dir.join("miniapp-webview2");
                Box::new(crate::miniapp::webview2::WebView2Host::new(user_data))
            }
            #[cfg(all(not(target_os = "android"), not(feature = "wry-backend"), not(windows)))]
            {
                // 平台隔离：非 Windows 没有 WebView2，退回不可用宿主并保留原因。
                Box::new(UnavailableHost::new(status.clone()))
            }
        };
        self.miniapp.manager = Some(Manager::new());
        self.miniapp.host = Some(host);
        self.miniapp.backend = Some(status);
        self.miniapp.ensured = true;
    }

    /// 打开资料页 Bot 的主 Mini App（openBotMiniApp 入口）。
    ///
    /// 链路：getMainWebApp（chat_id=0、start_parameter 空、带主题参数）→
    /// 回包 mainWebApp.url.url → Manager::request_open（容量 / 安全模式 / URL 校验）。
    pub(crate) fn open_miniapp(&mut self) {
        self.miniapp_ensure();
        let Some(status) = self.miniapp.backend.clone() else {
            return;
        };
        if !status.available() {
            crate::ui::components::toast::warning(crate::i18n::tr_text(&status.reason_zh()));
            return;
        }
        let Some(data) = self.profile_page.as_ref() else {
            crate::ui::components::toast::warning("请先打开机器人的资料页再打开 Mini App");
            return;
        };
        if data.kind != ProfileKind::Bot {
            crate::ui::components::toast::warning("只有机器人资料页有 Mini App 入口");
            return;
        }
        let Some(bot) = data.bot.as_ref() else {
            crate::ui::components::toast::warning("这个机器人没有 Mini App");
            return;
        };
        if !bot.has_main_web_app {
            crate::ui::components::toast::warning("这个机器人没有主 Mini App");
            return;
        }
        let bot_user_id = data.id;
        let title = if data.title.trim().is_empty() {
            "Mini App".to_owned()
        } else {
            data.title.clone()
        };
        self.miniapp_request_main(0, bot_user_id, title);
    }

    /// 发 getMainWebApp 打开机器人主 Mini App（资料页入口与 TD_MINIAPP_BOT 调试钩子共用）。
    fn miniapp_request_main(&mut self, chat_id: i64, bot_user_id: i64, title: String) {
        // 主 Mini App 没有「点按钮打开」的按钮文案，app 因此不能发数据。
        let button_text = String::new();
        let request =
            crate::miniapp::main_web_app_request(chat_id, bot_user_id, "", self.miniapp_palette());
        let extra = format!("miniapp:main:{bot_user_id}");
        let queued = self.queue.push(
            extra.clone(),
            Priority::High,
            crate::tdlib::api::TdRequest::from(request),
        );
        if !queued {
            crate::ui::components::toast::warning("Mini App 打开请求已在进行中");
            return;
        }
        self.miniapp.pending.insert(
            extra,
            PendingOpen {
                title,
                button_text,
                bot_user_id,
                chat_id,
            },
        );
        crate::ui::components::toast::info("正在打开 Mini App…");
    }

    /// 按 @用户名 解析机器人再打开主 Mini App（t.me/<bot> 链接入口链路：
    /// searchPublicChat → getMainWebApp）。直接拿 user id 调 getMainWebApp 时，
    /// TDLib 对本地没缓存的用户会回 400「User not found」。
    fn miniapp_request_bot_link(&mut self, username: &str) {
        self.miniapp_open_link(username, "", None);
    }

    /// Mini App「链接入口」全链路：searchPublicChat →（短名时 searchWebApp）→
    /// getMainWebApp / getWebAppLinkUrl → Manager::request_open。
    ///
    /// 失败都在对应回包处 toast 具体原因，不退回系统浏览器（官方链接只应落在
    /// 客户端 WebView 里）。`short_name = None` 表示主 Mini App。
    pub(crate) fn miniapp_open_link(
        &mut self,
        username: &str,
        start_parameter: &str,
        short_name: Option<&str>,
    ) {
        self.miniapp_ensure();
        let Some(status) = self.miniapp.backend.clone() else {
            return;
        };
        if !status.available() {
            crate::ui::components::toast::warning(crate::i18n::tr_text(&status.reason_zh()));
            return;
        }
        let username = username.trim().trim_start_matches('@');
        if username.is_empty() {
            crate::ui::components::toast::error("Mini App 打开失败：缺少机器人用户名");
            return;
        }
        self.miniapp.open_seq = self.miniapp.open_seq.wrapping_add(1);
        let extra = format!("miniapp:search:{}:{}", self.miniapp.open_seq, username);
        let queued = self.queue.push(
            extra.clone(),
            Priority::High,
            crate::tdlib::api::TdRequest::from(serde_json::json!({
                "@type": "searchPublicChat",
                "username": username,
            })),
        );
        if !queued {
            crate::ui::components::toast::warning("Mini App 打开请求已在进行中");
            return;
        }
        let entry = PendingLink {
            username: username.to_owned(),
            start_parameter: start_parameter.to_owned(),
            short_name: short_name
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
            chat_id: self.miniapp_link_chat_id(),
            bot_user_id: 0,
            title: String::new(),
            extra: extra.clone(),
            stage: LinkStage::Search,
        };
        self.miniapp.links.insert(extra, entry);
    }

    /// 打开内联键盘 / 富文本里 `inlineKeyboardButtonTypeWebApp` 按钮。
    ///
    /// TDLib `openWebApp` 需要聊天 id 与 bot user id：优先取消息的 via bot
    /// （内联机器人发的消息），没有时私聊 / 机器人会话的对方就是 bot。
    /// 拿不到 bot 必须明确报错，不能当成普通链接交给浏览器。
    pub(crate) fn miniapp_open_web_app_button(
        &mut self,
        message_id: i64,
        button_text: &str,
        url: &str,
    ) {
        self.miniapp_ensure();
        let Some(status) = self.miniapp.backend.clone() else {
            return;
        };
        if !status.available() {
            crate::ui::components::toast::warning(crate::i18n::tr_text(&status.reason_zh()));
            return;
        }
        let url = url.trim();
        if url.is_empty() {
            crate::ui::components::toast::error("Mini App 打开失败：按钮没有可用地址");
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            crate::ui::components::toast::error("Mini App 打开失败：当前没有会话");
            return;
        };
        let Some(message) = self
            .messages
            .iter()
            .find(|message| message.id == message_id)
        else {
            crate::ui::components::toast::error("Mini App 打开失败：找不到按钮所在消息");
            return;
        };
        let Some((bot_user_id, title, button_text)) =
            miniapp_web_app_button_target(message, &self.chats, chat_id, button_text)
        else {
            crate::ui::components::toast::error("这个按钮没有关联的机器人，无法打开 Mini App");
            return;
        };
        self.miniapp.open_seq = self.miniapp.open_seq.wrapping_add(1);
        let extra = format!("miniapp:open:{}", self.miniapp.open_seq);
        let request = crate::miniapp::open_web_app_request(
            &OpenRequest {
                url: url.to_owned(),
                launch_id: 0,
                bot_user_id,
                chat_id,
                title: title.clone(),
                button_text: button_text.clone(),
            },
            self.miniapp_palette(),
        );
        let queued = self.queue.push(
            extra.clone(),
            Priority::High,
            crate::tdlib::api::TdRequest::from(request),
        );
        if !queued {
            crate::ui::components::toast::warning("Mini App 打开请求已在进行中");
            return;
        }
        self.miniapp.pending.insert(
            extra,
            PendingOpen {
                title,
                button_text,
                bot_user_id,
                chat_id,
            },
        );
        crate::ui::components::toast::info("正在打开 Mini App…");
    }

    /// 链接入口的会话上下文：TDLib 用它把 Web App 绑定到当前聊天；
    /// 秘密聊天打不开 Web App（返回 0 = 无上下文）。
    fn miniapp_link_chat_id(&self) -> i64 {
        let Some(chat_id) = self.selected_chat else {
            return 0;
        };
        match self.chats.get(chat_id) {
            Some(chat) if chat.kind != crate::store::models::ChatKind::Secret => chat_id,
            _ => 0,
        }
    }

    /// 链接入口第二步：robot 解析出来后，短名再查 searchWebApp 确认 app 存在。
    /// 每一步换一个新 @extra（`miniapp:search:*` → `miniapp:findapp:*` → `miniapp:url:*`），
    /// 把 links 表里的登记挪到新 key 下；旧 key 的回包不会再命中。
    fn miniapp_link_after_bot(&mut self, old_extra: &str) {
        let Some(mut link) = self.miniapp.links.remove(old_extra) else {
            return;
        };
        match link.short_name.clone() {
            Some(short_name) => {
                self.miniapp.open_seq = self.miniapp.open_seq.wrapping_add(1);
                let extra = format!("miniapp:findapp:{}", self.miniapp.open_seq);
                link.stage = LinkStage::FindApp;
                let queued = self.queue.push(
                    extra.clone(),
                    Priority::High,
                    crate::tdlib::api::TdRequest::from(serde_json::json!({
                        "@type": "searchWebApp",
                        "bot_user_id": link.bot_user_id,
                        "web_app_short_name": short_name,
                    })),
                );
                if !queued {
                    crate::ui::components::toast::error("Mini App 打开失败：搜索 Web App 失败");
                    return;
                }
                link.extra = extra.clone();
                self.miniapp.links.insert(extra, link);
            }
            None => self.miniapp_link_request_url(link),
        }
    }

    /// 链接入口第三步：getMainWebApp（主 Mini App）或 getWebAppLinkUrl（短名）。
    fn miniapp_link_request_url(&mut self, mut link: PendingLink) {
        let palette = self.miniapp_palette();
        let request = match link.short_name.as_deref() {
            Some(short_name) => crate::miniapp::web_app_link_url_request(
                link.chat_id,
                link.bot_user_id,
                short_name,
                &link.start_parameter,
                palette,
            ),
            None => crate::miniapp::main_web_app_request(
                link.chat_id,
                link.bot_user_id,
                &link.start_parameter,
                palette,
            ),
        };
        self.miniapp.open_seq = self.miniapp.open_seq.wrapping_add(1);
        let extra = format!("miniapp:url:{}", self.miniapp.open_seq);
        link.stage = LinkStage::Url;
        let queued = self.queue.push(
            extra.clone(),
            Priority::High,
            crate::tdlib::api::TdRequest::from(request),
        );
        if !queued {
            crate::ui::components::toast::error("Mini App 打开失败：TDLib 请求队列不可用");
            return;
        }
        link.extra = extra.clone();
        self.miniapp.links.insert(extra, link);
        crate::ui::components::toast::info("正在打开 Mini App…");
    }

    fn miniapp_debug_hook(&mut self) {
        if self.miniapp.debug_done {
            return;
        }
        self.miniapp.debug_done = true;
        if !cfg!(debug_assertions) {
            return;
        }
        // TD_MINIAPP_BOT=<bot user id>：跳过资料页，直接用 getMainWebApp 打开该机器人的
        // 主 Mini App（真机验收打开链路 / 页面内容用；仍走完整安全策略与 TDLib 链路）。
        if let Ok(raw) = std::env::var("TD_MINIAPP_BOT") {
            let raw = raw.trim().to_owned();
            match raw.strip_prefix('@') {
                Some(username) if !username.is_empty() => {
                    crate::ui::components::toast::info("TD_MINIAPP_BOT 调试打开 Mini App");
                    self.miniapp_request_bot_link(username);
                    return;
                }
                Some(_) => crate::ui::components::toast::warning("TD_MINIAPP_BOT 的 @用户名 为空"),
                None => match raw.parse::<i64>() {
                    Ok(bot_user_id) if bot_user_id > 0 => {
                        crate::ui::components::toast::info("TD_MINIAPP_BOT 调试打开 Mini App");
                        self.miniapp_request_main(0, bot_user_id, "Mini App".to_owned());
                        return;
                    }
                    _ => crate::ui::components::toast::warning(
                        "TD_MINIAPP_BOT 需要 @用户名 或机器人 user id",
                    ),
                },
            }
        }
        let Ok(url) = std::env::var("TD_MINIAPP") else {
            return;
        };
        let url = url.trim().to_owned();
        if !debug_url_allowed(&url) {
            crate::ui::components::toast::warning("TD_MINIAPP 只接受 https URL（policy 同款校验）");
            return;
        }
        crate::ui::components::toast::info("TD_MINIAPP 调试打开 Mini App");
        let request = OpenRequest {
            url,
            launch_id: 0,
            bot_user_id: 0,
            chat_id: 0,
            title: "Mini App 调试".to_owned(),
            button_text: String::new(),
        };
        self.miniapp_launch_request(request);
    }

    /// 启动一个已经组装好的 OpenRequest（走安全模式 / 容量 / URL 校验）。
    fn miniapp_launch_request(&mut self, request: OpenRequest) {
        self.miniapp_ensure();
        let rules = self.miniapp_lockdown_rules();
        let backend = self
            .miniapp
            .backend
            .clone()
            .unwrap_or_else(crate::miniapp::BackendStatus::detect);
        let Some(manager) = self.miniapp.manager.as_mut() else {
            return;
        };
        let decision = manager.request_open(request, rules, &backend);
        self.miniapp_apply_decision(decision);
    }

    fn miniapp_apply_decision(&mut self, decision: OpenDecision) {
        match decision.status {
            OpenStatus::Rejected(reject) => {
                crate::ui::components::toast::error(crate::i18n::tr_text(&reject.reason_zh()));
            }
            OpenStatus::NeedsConsent { token } => {
                let (title, url) = self
                    .miniapp
                    .manager
                    .as_ref()
                    .and_then(|manager| {
                        manager
                            .sessions()
                            .find(|session| session.phase == crate::miniapp::Phase::Consent)
                            .map(|session| (session.title.clone(), session.url.clone()))
                    })
                    .unwrap_or_else(|| ("Mini App".to_owned(), String::new()));
                self.miniapp.consent = Some(ConsentPrompt { token, title, url });
            }
            OpenStatus::Launching => {
                self.miniapp_run_effects(&decision.effects);
            }
        }
    }

    /// 把状态机产出的 Effect 翻译成宿主动作并执行。
    fn miniapp_run_effects(&mut self, effects: &[Effect]) {
        let actions = actions_for_effects(effects);
        if std::env::var_os("TD_MINIAPP_TRACE").is_some() {
            for action in &actions {
                eprintln!("[miniapp] action {}", miniapp_action_summary(action));
            }
        }
        for action in actions {
            self.miniapp_apply_action(action);
        }
    }

    fn miniapp_apply_action(&mut self, action: HostAction) {
        match action {
            HostAction::Create {
                launch_id,
                url,
                title,
            } => {
                // 只登记「要开一个 egui 窗口」；真正的 viewport 与 WebView2 子窗口由
                // miniapp_drive_viewports 每帧创建（egui viewport 必须先有帧才有 HWND）。
                let state = ChromeState {
                    launch_id,
                    title: title.clone(),
                    back_button: false,
                    header_color: None,
                    background_color: None,
                    expanded: false,
                    main_button: None,
                    secondary_button: None,
                    bottom_bar_color: None,
                    settings_button: false,
                };
                self.miniapp.chrome.insert(launch_id, state);
                #[cfg(not(target_os = "android"))]
                let seq = self.miniapp.windows.len() + 1;
                self.miniapp.windows.insert(
                    launch_id,
                    MiniAppWindow {
                        #[cfg(not(target_os = "android"))]
                        launch_id,
                        #[cfg(not(target_os = "android"))]
                        viewport_id: egui::ViewportId::from_hash_of(format!(
                            "tdeeeg-miniapp-viewport-{launch_id}-{seq}"
                        )),
                        url,
                        title,
                        #[cfg(not(target_os = "android"))]
                        title_marker: format!("tdeeeg-miniapp-title-{launch_id}-{seq}"),
                        #[cfg(not(target_os = "android"))]
                        size: (720.0, 720.0),
                        #[cfg(not(target_os = "android"))]
                        hwnd: None,
                        #[cfg(not(target_os = "android"))]
                        created: false,
                        #[cfg(not(target_os = "android"))]
                        bounds: None,
                        page_viewport: (0, 0),
                        visible: true,
                        #[cfg(not(target_os = "android"))]
                        last_chrome: None,
                        #[cfg(not(target_os = "android"))]
                        focused_once: false,
                        #[cfg(not(target_os = "android"))]
                        sized: false,
                        #[cfg(not(target_os = "android"))]
                        diag: String::new(),
                    },
                );
                // 桌面只登记状态，等 miniapp_drive_viewports 拿到 HWND 再建 WebView；Android
                // 没有 egui 视口，立即经 JNI 启动原生抽屉 Activity。
                #[cfg(target_os = "android")]
                self.miniapp_android_create(launch_id);
            }
            HostAction::Close { launch_id, .. } => {
                if std::env::var_os("TD_MINIAPP_TRACE").is_some() {
                    eprintln!("[miniapp] close launch={launch_id}");
                }
                #[cfg(not(target_os = "android"))]
                if let Some(hwnd) = self.miniapp.windows.get(&launch_id).and_then(|w| w.hwnd) {
                    crate::miniapp::native_frame::uninstall(hwnd);
                }
                if let Some(host) = self.miniapp.host.as_mut() {
                    host.close(launch_id);
                }
                self.miniapp.chrome.remove(&launch_id);
                self.miniapp.can_go_back.remove(&launch_id);
                self.miniapp.viewport.remove(&launch_id);
                self.miniapp.popup = None;
                self.miniapp.consent = None;
                self.miniapp.external = None;
                self.miniapp.close_prompt = None;
                // Android 不跑 miniapp_drive_viewports（桌面由它按会话存活清理窗口记录），
                // 这里同步清掉属于该会话的 egui 书签，避免 windows 表无限残留。
                #[cfg(target_os = "android")]
                {
                    self.miniapp.windows.remove(&launch_id);
                }
            }
            HostAction::Evaluate { launch_id, script } => {
                if let Some(host) = self.miniapp.host.as_mut() {
                    if let Err(error) = host.evaluate(launch_id, &script) {
                        if std::env::var_os("TD_MINIAPP_TRACE").is_some() {
                            eprintln!("[miniapp] evaluate 失败：{error}");
                        }
                    }
                }
            }
            HostAction::Tdlib { request } => {
                self.send(crate::tdlib::api::TdRequest::from(request));
            }
            HostAction::OpenExternal { url, .. } => {
                // Android 的抽屉 Activity 盖在主 egui 窗口上，主窗口 Modal 看不见；改用抽屉里的
                // 原生 AlertDialog 确认后再 ACTION_VIEW。桌面保持原确认弹窗。
                #[cfg(target_os = "android")]
                {
                    if !crate::miniapp::android::confirm_external(&url) {
                        crate::ui::components::toast::warning(
                            "无法打开外部链接：Mini App 面板不可用",
                        );
                    }
                }
                #[cfg(not(target_os = "android"))]
                {
                    self.miniapp.external = Some(ExternalPrompt { url });
                }
            }
            HostAction::ConfirmClose { launch_id } => {
                self.miniapp.close_prompt = Some(ClosePrompt { launch_id });
            }
            HostAction::ForwardToApp {
                launch_id,
                name,
                data,
            } => {
                self.miniapp_forward_to_app(launch_id, &name, &data);
            }
            HostAction::Chrome(state) => {
                let launch_id = state.launch_id;
                self.miniapp.chrome.insert(launch_id, state);
                self.miniapp_refresh_chrome(launch_id);
            }
        }
    }

    /// 重新计算某会话的窗口外壳状态。
    ///
    /// egui 每帧自己重画外壳（标题栏 / 底栏），所以这里只保证状态表是最新的；
    /// 真正读 ChromeState 绘制在 miniapp_drive_viewports 里。
    fn miniapp_refresh_chrome(&mut self, launch_id: i64) {
        let Some(base) = self.miniapp.chrome.get(&launch_id).cloned() else {
            return;
        };
        // 外壳由 egui 每帧重画（miniapp_drive_viewports），这里只保证状态是最新的：
        // 标题栏配色 / 返回按钮 / 底栏按钮都从 ChromeState 现算，不需要再下发给平台层。
        let _ = base;
    }

    /// Android：HostAction::Create 到来时立即经 JNI 启动 Kotlin `MiniAppSheet` 抽屉。
    ///
    /// 桌面把建 WebView 推迟到 miniapp_drive_viewports（egui viewport 先出 HWND）；Android 没有
    /// egui 视口，host.create 内部启动 Activity，事件（Created / PageLoaded / PageMessage）由
    /// Companion 回调写进队列，随后每帧 poll_events 取走。
    #[cfg(target_os = "android")]
    fn miniapp_android_create(&mut self, launch_id: i64) {
        let Some(window) = self.miniapp.windows.get(&launch_id).cloned() else {
            return;
        };
        let create = WebViewCreate {
            launch_id,
            url: window.url.clone(),
            title: window.title.clone(),
            // Android 用 Kotlin 侧自己的 JS 桥（TelegramWebviewProxy / tdeeegNative）+ IPC shim，
            // 不注入 BRIDGE_SCRIPT；字段保留以复用同一 WebViewCreate 契约。
            bridge_script: crate::miniapp::bridge::BRIDGE_SCRIPT,
            parent_hwnd: 0,
            bounds: WindowRect::default(),
        };
        let created = self
            .miniapp
            .host
            .as_mut()
            .map(|host| host.create(&create))
            .unwrap_or_else(|| Err("Mini App 宿主未就绪".to_owned()));
        if std::env::var_os("TD_MINIAPP_TRACE").is_some() {
            eprintln!("[miniapp] android host.create launch={launch_id} -> {created:?}");
        }
        match created {
            Ok(()) => {}
            Err(error) => {
                crate::ui::components::toast::error(format!("Mini App 窗口创建失败：{error}"));
                self.miniapp_close_session(launch_id, CloseReason::UserRequested);
            }
        }
    }

    /// Android：按 egui 屏幕逻辑尺寸 + 系统栏 inset + Kotlin 抽屉头部 / 底栏高度估算 WebView 视口。
    ///
    /// 抽屉与主窗口同为全屏窗口（edge-to-edge），WebView 高度 = 屏高 - 状态栏 - 导航栏 -
    /// 头部 56dp - 分隔线 1dp - 底栏（主/次按钮行数 × 48dp + 内边距 / 行距）。数值与
    /// MiniAppSheet.kt 的 dp 常量保持一致；用于 SDK 的 viewport_changed（CSS 逻辑像素）。
    #[cfg(target_os = "android")]
    fn miniapp_android_viewport(&self, ctx: &egui::Context, launch_id: i64) -> Viewport {
        let screen = ctx.input(|input| input.raw.screen_rect).unwrap_or_else(|| {
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(390.0, 780.0))
        });
        let ppp = ctx.pixels_per_point();
        let (_, top, _, bottom) = crate::app_lifecycle::system_insets_points(ppp);
        let (main, secondary) = self
            .miniapp
            .chrome
            .get(&launch_id)
            .map(|state| (state.main_button.as_ref(), state.secondary_button.as_ref()))
            .unwrap_or((None, None));
        let rows: f32 = match (main.is_some(), secondary.is_some()) {
            (false, false) => 0.0,
            (true, true) if secondary.is_some_and(|button| button.position.is_vertical()) => 2.0,
            _ => 1.0,
        };
        // 与 MiniAppSheet.kt：底部 padding 6+8dp，每行 48dp，两行间距 6dp。
        let bottom_bar = if rows > 0.0 {
            14.0 + rows * 48.0 + (rows - 1.0) * 6.0
        } else {
            0.0
        };
        let width = screen.width().round().max(1.0) as u32;
        let height = (screen.height() - top - bottom - 56.0 - 1.0 - bottom_bar)
            .round()
            .max(1.0) as u32;
        Viewport::new(width, height, true)
    }

    /// Android：每帧刷新各打开会话的视口；尺寸变化（旋转 / 输入法 / 底栏出现）时向页面补发
    /// viewport_changed。首次登记不主动发（Created / on_page_loaded 会补发一次）。
    #[cfg(target_os = "android")]
    fn miniapp_android_sync_viewport(&mut self, ctx: &egui::Context) {
        let launch_ids: Vec<i64> = self.miniapp.windows.keys().copied().collect();
        for launch_id in launch_ids {
            let alive = self
                .miniapp
                .manager
                .as_ref()
                .and_then(|manager| manager.session_view(launch_id))
                .is_some();
            if !alive {
                continue;
            }
            let viewport = self.miniapp_android_viewport(ctx, launch_id);
            let previous = self.miniapp.viewport.insert(launch_id, viewport);
            if let Some(window) = self.miniapp.windows.get_mut(&launch_id) {
                window.page_viewport = (viewport.width, viewport.height);
                window.visible = true;
            }
            if previous.is_some_and(|old| old != viewport) {
                self.miniapp_send_event(
                    launch_id,
                    "viewport_changed",
                    &serde_json::json!({
                        "height": viewport.height,
                        "width": viewport.width,
                        "is_state_stable": true,
                        "is_expanded": true,
                    }),
                );
            }
        }
    }

    /// Android：把每个打开会话的 WindowChrome（标题 / 底栏按钮）与关闭确认开关同步给 Kotlin。
    /// 每帧调用；`miniapp::android::sync_chrome` 会按 (launch_id, JSON) 去重，只在变化时过 JNI。
    #[cfg(target_os = "android")]
    fn miniapp_android_sync_chrome(&mut self) {
        let launch_ids: Vec<i64> = self.miniapp.windows.keys().copied().collect();
        for launch_id in launch_ids {
            let Some(session) = self
                .miniapp
                .manager
                .as_ref()
                .and_then(|manager| manager.session_view(launch_id))
            else {
                continue;
            };
            let chrome = self.miniapp_window_chrome(launch_id);
            let palette = self.miniapp_palette();
            let page_background = self
                .miniapp
                .chrome
                .get(&launch_id)
                .and_then(|state| state.background_color);
            let payload = crate::miniapp::android::chrome_payload(
                &chrome,
                session.close_confirmation,
                palette,
                page_background,
            );
            crate::miniapp::android::sync_chrome(launch_id, &payload);
        }
    }

    /// bot 头像的本地 PNG（资料页缓存下来的文件）。
    #[cfg(not(target_os = "android"))]
    fn miniapp_avatar_path(&self, launch_id: i64) -> Option<std::path::PathBuf> {
        // 调试钩子：TD_MINIAPP_AVATAR=<png/jpg> 直接指定头像（TD_MINIAPP 调试直开没有 bot，
        // 否则只能看到字母圆，没法验收「标题栏贴真头像」）。只在 debug 构建生效。
        #[cfg(debug_assertions)]
        {
            if let Some(path) = std::env::var_os("TD_MINIAPP_AVATAR") {
                let path = std::path::PathBuf::from(path);
                if path.is_file() {
                    return Some(path);
                }
            }
        }
        let bot_user_id = self
            .miniapp
            .manager
            .as_ref()
            .and_then(|manager| manager.session_view(launch_id))
            .map(|view| view.bot_user_id)
            .unwrap_or(0);
        if bot_user_id == 0 {
            return None;
        }
        let data = self.profile_page.as_ref()?;
        if data.id != bot_user_id {
            return None;
        }
        let path = data.photo.as_ref()?.local_path.clone()?;
        path.is_file().then_some(path)
    }

    /// 载入 bot 头像纹理（每会话一次，失败就回退字母圆）。
    #[cfg(not(target_os = "android"))]
    fn miniapp_avatar_texture(
        &mut self,
        ctx: &egui::Context,
        launch_id: i64,
    ) -> Option<egui::TextureHandle> {
        if let Some(texture) = self.miniapp.avatars.get(&launch_id) {
            return Some(texture.clone());
        }
        let path = self.miniapp_avatar_path(launch_id)?;
        let bytes = std::fs::read(&path).ok()?;
        let image = image::load_from_memory(&bytes).ok()?.to_rgba8();
        let (width, height) = image.dimensions();
        if width == 0 || height == 0 {
            return None;
        }
        let texture = ctx.load_texture(
            format!("miniapp-avatar-{launch_id}"),
            egui::ColorImage::from_rgba_unmultiplied(
                [width as usize, height as usize],
                image.as_raw(),
            ),
            egui::TextureOptions::LINEAR,
        );
        self.miniapp.avatars.insert(launch_id, texture.clone());
        Some(texture)
    }

    /// 现算某个会话的窗口外壳状态（标题 / 返回按钮 / 配色 / 底栏）。
    fn miniapp_window_chrome(&self, launch_id: i64) -> crate::miniapp::WindowChrome {
        let palette = self.miniapp_palette();
        let dark = crate::theme::is_dark();
        let Some(base) = self.miniapp.chrome.get(&launch_id).cloned() else {
            return crate::miniapp::WindowChrome::default();
        };
        let mut window = base.window_chrome(palette, dark);
        window.back_visible = base.back_button
            || self
                .miniapp
                .can_go_back
                .get(&launch_id)
                .copied()
                .unwrap_or(false);
        window
    }

    /// 页面事件里必须由 App 层处理的那部分（弹窗 / 剪贴板 / 自定义请求 / 授权）。
    ///
    /// 这些能力要么需要 UI 模态，要么需要走 TDLib 再异步回包，所以状态机只做转发，
    /// 真正干活与回执都在这里；每个分支都必须给页面一个明确结果，不能让它干等。
    fn miniapp_forward_to_app(&mut self, launch_id: i64, name: &str, data: &Value) {
        if std::env::var_os("TD_MINIAPP_TRACE").is_some() {
            let preview: String = data.to_string().chars().take(160).collect();
            eprintln!("[miniapp] forward launch={launch_id} {name} {preview}");
        }
        let trace = std::env::var_os("TD_MINIAPP_TRACE").is_some();
        match name {
            // 网页内弹窗：用主窗口 egui Modal 显示，关闭时回 popup_closed。
            "web_app_open_popup" => self.miniapp_open_popup(launch_id, data),
            // 剪贴板：SDK 读的是宿主系统剪贴板，读不到就回空（不留悬挂 Promise）。
            "web_app_read_text_from_clipboard" => {
                let req_id = data.get("req_id").cloned().unwrap_or(Value::Null);
                let text = miniapp_clipboard_text();
                let payload = match text {
                    Some(text) => serde_json::json!({ "req_id": req_id, "data": text }),
                    None => serde_json::json!({ "req_id": req_id }),
                };
                self.miniapp_send_event(launch_id, "clipboard_text_received", &payload);
            }
            // 自定义方法：走 TDLib sendCustomRequest，回包按 @extra 路由回本会话。
            "web_app_invoke_custom_method" => self.miniapp_invoke_custom_method(launch_id, data),
            // 授权类：本客户端没有 bot 授权 UI，如实回「用户拒绝」，页面按取消处理。
            "web_app_request_write_access" => self.miniapp_send_event(
                launch_id,
                "write_access_requested",
                &serde_json::json!({ "status": "cancelled" }),
            ),
            "web_app_request_phone" => self.miniapp_send_event(
                launch_id,
                "phone_requested",
                &serde_json::json!({ "status": "cancelled" }),
            ),
            // 支付：slug → getPaymentForm(inputInvoiceName) → 主窗口确认 → sendPaymentForm，
            // 结果如实回 invoice_closed（不假装付过款）。
            "web_app_open_invoice" => self.miniapp_open_invoice(launch_id, data),
            // 扫码：本宿主没有摄像头解码，退化为手动输入二维码内容（标未验证，H7）。
            "web_app_open_scan_qr_popup" => self.miniapp_open_scan(launch_id),
            "web_app_close_scan_qr_popup" => self.miniapp_close_scan(launch_id),
            // 分享到动态：桌面端不支持，明确回执而不是假装成功。
            "web_app_share_to_story" => self.miniapp_share_story_unavailable(launch_id, data),
            // 内联查询：chat_types 允许就选会话，否则在当前会话预填 bot 用户名 + query。
            "web_app_switch_inline_query" => self.miniapp_switch_inline_query(launch_id, data),
            _ => {
                if trace {
                    eprintln!("[miniapp] 未处理事件 {name}");
                }
            }
        }
    }

    /// web_app_open_popup：{ title, message, buttons:[{id,type,text}] } → egui Modal。
    fn miniapp_open_popup(&mut self, launch_id: i64, data: &Value) {
        let message = data
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let buttons: Vec<PopupButton> = data
            .get("buttons")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        Some(PopupButton {
                            id: item.get("id")?.as_str()?.to_owned(),
                            kind: item
                                .get("type")
                                .and_then(Value::as_str)
                                .unwrap_or("default")
                                .to_owned(),
                            text: item
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if message.is_empty() || buttons.is_empty() {
            // 无效弹窗：直接回 close（SDK 不会悬挂）。
            self.miniapp_send_event(launch_id, "popup_closed", &serde_json::json!({}));
            return;
        }
        let title = data
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Mini App")
            .to_owned();
        self.miniapp.popup = Some(PopupPrompt {
            launch_id,
            title,
            message,
            buttons,
        });
    }

    /// web_app_invoke_custom_method → TDLib sendCustomRequest，回包由 @extra 路由。
    fn miniapp_invoke_custom_method(&mut self, launch_id: i64, data: &Value) {
        let method = data
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let params = data.get("params").cloned().unwrap_or(Value::Null);
        let req_id = data.get("req_id").cloned().unwrap_or(Value::Null);
        if method.is_empty() {
            self.miniapp_send_event(
                launch_id,
                "custom_method_invoked",
                &serde_json::json!({ "req_id": req_id, "error": "METHOD_INVALID" }),
            );
            return;
        }
        // params 在 TDLib 里是字符串：SDK 传对象，这里序列化后发。
        let parameters = match params {
            Value::String(text) => text,
            Value::Null => String::new(),
            other => other.to_string(),
        };
        self.miniapp.custom_seq += 1;
        let extra = format!("miniapp:custom:{}", self.miniapp.custom_seq);
        self.miniapp
            .custom
            .insert(extra.clone(), PendingCustom { launch_id, req_id });
        let request = serde_json::json!({
            "@type": "sendCustomRequest",
            "method": method,
            "parameters": parameters,
        });
        self.queue.push(
            extra,
            Priority::High,
            crate::tdlib::api::TdRequest::from(request),
        );
    }

    // ── 支付（web_app_open_invoice）──────────────────────────────

    /// 支付第一步：slug -> getPaymentForm(inputInvoiceName{name:slug})。
    ///
    /// 真实的支付链路是「拉表单 -> 用户确认 -> sendPaymentForm -> TDLib 回结果」，
    /// 任何一步没拿到就回 invoice_closed/status=failed（页面拿到确定结果）。
    fn miniapp_open_invoice(&mut self, launch_id: i64, data: &Value) {
        let slug = data
            .get("slug")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if slug.is_empty() {
            eprintln!("[miniapp] 支付：web_app_open_invoice 没有 slug，回 failed");
            crate::ui::components::toast::error("Mini App 支付失败：没有发票标识（slug）");
            self.miniapp_send_event(
                launch_id,
                "invoice_closed",
                &serde_json::json!({ "slug": "", "status": "failed" }),
            );
            return;
        }
        let key = self.miniapp_invoice_key(InvoiceStage::Form, &slug);
        self.miniapp.invoice.insert(
            key.clone(),
            PendingInvoice {
                launch_id,
                slug: slug.clone(),
                stage: InvoiceStage::Form,
                started: std::time::Instant::now(),
            },
        );
        self.queue.push(
            key,
            Priority::High,
            miniapp_payment_request(&slug, None, None),
        );
        crate::ui::components::toast::info("正在获取 Mini App 支付表单…");
    }

    /// 支付请求的 @extra：`miniapp:invoice:{form|pay}:{seq}:{slug}`。
    ///
    /// 带序号是因为队列按 key 去重：同一张发票「拉表单 -> 付款」是两次不同请求，
    /// 用户重开两次支付同样不能被去重吃掉。
    fn miniapp_invoice_key(&mut self, stage: InvoiceStage, slug: &str) -> String {
        self.miniapp.invoice_seq += 1;
        let stage = match stage {
            InvoiceStage::Form => "form",
            InvoiceStage::Pay => "pay",
        };
        format!(
            "miniapp:invoice:{stage}:{}:{slug}",
            self.miniapp.invoice_seq
        )
    }

    /// getPaymentForm 的回包：解析商品信息，弹主窗口确认框。
    ///
    /// 表单类型只区分「能不能在桌面上付」：Stars 与普通（信用卡前置条件满足时）
    /// 都走 sendPaymentForm；需要填写姓名 / 电话 / 邮箱 / 收货地址的表单在桌面端
    /// 没有输入界面，如实回 failed 而不是空着发。
    fn miniapp_handle_payment_form(&mut self, pending: PendingInvoice, update: &Value) {
        let form_id = crate::store::models::int_field(update, "id").unwrap_or(0);
        let slug = pending.slug;
        if form_id == 0 {
            eprintln!("[miniapp] 支付：PaymentForm 没有 id（slug={slug}），回 failed");
            crate::ui::components::toast::error("Mini App 支付失败：Telegram 没有返回支付表单");
            self.miniapp_send_event(
                pending.launch_id,
                "invoice_closed",
                &serde_json::json!({ "slug": slug, "status": "failed" }),
            );
            return;
        }
        let type_kind = update
            .pointer("/type/@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let title = update
            .pointer("/product_info/title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let description = update
            .pointer("/product_info/description/text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let (price, needs_details) = miniapp_payment_summary(update, type_kind);
        // 普通发票要显式给凭据：桌面端只支持「已保存的卡」。Stars 表单不需要凭据。
        let needs_credentials = type_kind == "paymentFormTypeRegular";
        let credentials = miniapp_saved_credentials(update, needs_credentials);
        let title = if title.is_empty() {
            "Mini App 支付".to_owned()
        } else {
            title
        };
        eprintln!("[miniapp] 支付表单：slug={slug} form={form_id} type={type_kind} price={price}");
        self.miniapp.app_prompt = Some(AppPrompt::Invoice(InvoicePrompt {
            launch_id: pending.launch_id,
            slug,
            form_id,
            title,
            description,
            price,
            needs_details,
            needs_credentials,
            credentials,
        }));
    }

    /// 用户点了「支付」：sendPaymentForm -> 等 paymentResult。
    fn miniapp_confirm_invoice(&mut self, prompt: InvoicePrompt) {
        if prompt.needs_details {
            // 桌面端没有收货地址 / 卡信息的填写界面：不假装成功，明确回 failed。
            eprintln!(
                "[miniapp] 支付：表单需要收货信息，桌面端未实现填写界面（slug={}）",
                prompt.slug
            );
            crate::ui::components::toast::error(
                "Mini App 支付失败：该表单需要填写收货信息，桌面端尚未实现（未验证）",
            );
            self.miniapp_send_event(
                prompt.launch_id,
                "invoice_closed",
                &serde_json::json!({ "slug": prompt.slug, "status": "failed" }),
            );
            return;
        }
        // 普通发票没有已保存的卡：桌面端拿不到凭据，TDLib 会拒绝付款。
        // 与其发一个注定失败的请求，不如在本地就说清楚（V3：不许静默 return）。
        if prompt.needs_credentials && prompt.credentials.is_none() {
            eprintln!(
                "[miniapp] 支付：普通发票没有已保存的支付方式（slug={}）",
                prompt.slug
            );
            crate::ui::components::toast::error(
                "Mini App 支付失败：没有已保存的支付方式，请在手机客户端完成支付",
            );
            self.miniapp_send_event(
                prompt.launch_id,
                "invoice_closed",
                &serde_json::json!({ "slug": prompt.slug, "status": "failed" }),
            );
            return;
        }
        let key = self.miniapp_invoice_key(InvoiceStage::Pay, &prompt.slug);
        self.miniapp.invoice.insert(
            key.clone(),
            PendingInvoice {
                launch_id: prompt.launch_id,
                slug: prompt.slug.clone(),
                stage: InvoiceStage::Pay,
                started: std::time::Instant::now(),
            },
        );
        self.queue.push(
            key,
            Priority::High,
            miniapp_payment_request(
                &prompt.slug,
                Some(prompt.form_id),
                prompt.credentials.clone(),
            ),
        );
        crate::ui::components::toast::info("正在支付…");
    }

    /// 用户取消：回 cancelled（页面据此结束 loading，不会误以为已支付）。
    fn miniapp_cancel_invoice(&mut self, prompt: &InvoicePrompt) {
        eprintln!("[miniapp] 支付已取消（slug={}）", prompt.slug);
        self.miniapp_send_event(
            prompt.launch_id,
            "invoice_closed",
            &serde_json::json!({ "slug": prompt.slug, "status": "cancelled" }),
        );
    }

    // ── 扫码（web_app_open_scan_qr_popup）────────────────────────

    /// 打开扫码框。
    ///
    /// 摄像头二维码解码在本仓库没有实现（Cargo.toml 的 qr-code-styling 只用于生成），
    /// 所以这里退化为「手动输入二维码内容」：确认后把文本回给页面，关闭回
    /// scan_qr_popup_closed。摄像头扫码未实现（未验证，H7）。
    fn miniapp_open_scan(&mut self, launch_id: i64) {
        self.miniapp.app_prompt = Some(AppPrompt::Scan(ScanPrompt {
            launch_id,
            text: String::new(),
        }));
    }

    /// 页面主动关闭扫码框（web_app_close_scan_qr_popup）。
    fn miniapp_close_scan(&mut self, launch_id: i64) {
        let same = matches!(
            &self.miniapp.app_prompt,
            Some(AppPrompt::Scan(prompt)) if prompt.launch_id == launch_id
        );
        if same {
            self.miniapp.app_prompt = None;
        }
        self.miniapp_send_event(launch_id, "scan_qr_popup_closed", &serde_json::json!({}));
    }

    // ── 分享到动态（web_app_share_to_story）──────────────────────

    /// 桌面端不支持把 Mini App 内容分享到动态。
    ///
    /// 为什么不是「先记个 TODO」：postStory 需要 inputStoryContentPhoto/Video，
    /// 即必须先有本地 InputFile——media_url 得整份下载 + 解码 + 上传，代价和失败面
    /// 都远大于这个入口的价值。所以这里如实告知并回执，不假装支持（H7：未实现，不是未验证）。
    fn miniapp_share_story_unavailable(&mut self, launch_id: i64, data: &Value) {
        let media_url = data
            .get("media_url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        eprintln!(
            "[miniapp] 分享到动态：桌面端不支持（media_url 长度 {}）",
            media_url.len()
        );
        crate::ui::components::toast::info("动态分享不支持桌面端，请用 Telegram 手机客户端分享");
        // 能做的实事：把 media_url 放进剪贴板，用户可以在手机端自己贴上去。
        if !media_url.trim().is_empty() {
            self.clipboard_pending.push(media_url);
        }
        self.miniapp_send_event(
            launch_id,
            "share_to_story_declined",
            &serde_json::json!({ "error": "UNSUPPORTED" }),
        );
    }

    // ── 内联查询（web_app_switch_inline_query）───────────────────

    /// chat_types 允许的会话里选一个，切换过去并预填 `bot 用户名 + query`。
    ///
    /// SDK 语义：chat_types 任一为真才允许「切到某个会话」；全空表示只在当前会话
    /// 预填。这里按同一分支实现：能选就弹选择框，不能选就直接预填当前会话。
    fn miniapp_switch_inline_query(&mut self, launch_id: i64, data: &Value) {
        let query = data
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let kinds = miniapp_inline_chat_types(data);
        let username = self
            .miniapp
            .manager
            .as_ref()
            .and_then(|manager| manager.session_view(launch_id))
            .and_then(|view| {
                self.users
                    .get(&view.bot_user_id)
                    .and_then(|user| user.username.clone())
            })
            .unwrap_or_default();
        if username.is_empty() {
            eprintln!("[miniapp] 内联查询：拿不到 bot 的公开用户名（launch={launch_id}）");
            crate::ui::components::toast::error("内联查询失败：不知道该用哪个机器人用户名");
            self.miniapp_send_event(
                launch_id,
                "inline_query_switch",
                &serde_json::json!({ "status": "failed" }),
            );
            return;
        }
        if !kinds.any() {
            // 页面没指定会话类型：只在当前会话预填（不切会话）。
            let text = miniapp_inline_text(&username, &query);
            self.miniapp_prefill_draft(&text);
            crate::ui::components::toast::success("已在输入框填入内联查询");
            self.miniapp_send_event(
                launch_id,
                "inline_query_switch",
                &serde_json::json!({ "status": "ok" }),
            );
            return;
        }
        let chats: Vec<(i64, String)> = self
            .chats
            .sorted()
            .into_iter()
            .filter(|chat| kinds.allows(chat.kind))
            .take(20)
            .map(|chat| (chat.id, chat.title.clone()))
            .collect();
        if chats.is_empty() {
            eprintln!("[miniapp] 内联查询：没有匹配 chat_types 的会话");
            crate::ui::components::toast::warning("没有可用的会话，已在当前会话预填内联查询");
            let text = miniapp_inline_text(&username, &query);
            self.miniapp_prefill_draft(&text);
            self.miniapp_send_event(
                launch_id,
                "inline_query_switch",
                &serde_json::json!({ "status": "ok" }),
            );
            return;
        }
        self.miniapp.app_prompt = Some(AppPrompt::Inline(InlinePrompt {
            launch_id,
            username,
            query,
            chats,
        }));
    }

    /// 把 `@bot query` 写进当前会话的输入框（走既有草稿状态，不另存一份）。
    ///
    /// 覆盖原草稿是有意的：内联查询的结果就是要发出去的那条消息，
    /// 留一段旧草稿在输入框里会让用户按发送发出错的东西（与编辑消息时
    /// 快照草稿、退出时恢复的策略相反，因为那边是「临时借用」输入框）。
    fn miniapp_prefill_draft(&mut self, text: &str) {
        self.draft = text.to_owned();
        self.draft_emoji_entities.clear();
        self.draft_formats.clear();
    }
    /// 强制关闭一个会话（同时回执 closeWebApp / 关独立窗口）。
    fn miniapp_close_session(&mut self, launch_id: i64, reason: CloseReason) {
        if std::env::var_os("TD_MINIAPP_TRACE").is_some() {
            eprintln!("[miniapp] close_session launch={launch_id} reason={reason:?}");
        }
        let Some(manager) = self.miniapp.manager.as_mut() else {
            return;
        };
        let effects = manager.force_close(launch_id, reason);
        self.miniapp_run_effects(&effects);
    }

    // ── 弹窗（支付确认 / 手动扫码 / 内联查询选会话）────────────────

    /// 画主窗口里的 Mini App 弹窗（V5：一律走 settings_kit::modal_dialog）。
    fn miniapp_app_prompt_frame(&mut self, ctx: &egui::Context) {
        let Some(prompt) = self.miniapp.app_prompt.clone() else {
            return;
        };
        // 会话已经关掉（用户直接关窗口 / 页面 requestClose）：弹窗跟着收，并给页面回执，
        // 否则页面那颗 Promise 会一直悬挂。
        let alive = self
            .miniapp
            .manager
            .as_ref()
            .and_then(|manager| manager.session_view(prompt.launch_id()))
            .is_some();
        if !alive {
            self.miniapp.app_prompt = None;
            match &prompt {
                AppPrompt::Invoice(invoice) => self.miniapp_cancel_invoice(invoice),
                AppPrompt::Scan(_) => self.miniapp_send_event(
                    prompt.launch_id(),
                    "scan_qr_popup_closed",
                    &serde_json::json!({}),
                ),
                AppPrompt::Inline(_) => self.miniapp_send_event(
                    prompt.launch_id(),
                    "inline_query_switch",
                    &serde_json::json!({ "status": "cancelled" }),
                ),
            }
            return;
        }
        match prompt {
            AppPrompt::Invoice(invoice) => self.miniapp_invoice_modal(ctx, invoice),
            AppPrompt::Scan(scan) => self.miniapp_scan_modal(ctx, scan),
            AppPrompt::Inline(inline) => self.miniapp_inline_modal(ctx, inline),
        }
    }

    /// 支付确认框：商品名 + 说明 + 价格 +「支付 / 取消」。
    fn miniapp_invoice_modal(&mut self, ctx: &egui::Context, prompt: InvoicePrompt) {
        use crate::ui::components::settings_kit::{self, ModalChoice};
        let pay_label = crate::i18n::tr_own("支付");
        let cancel_label = crate::i18n::tr_own("取消");
        let price = if prompt.price.trim().is_empty() {
            crate::i18n::tr_own("金额未知")
        } else {
            prompt.price.clone()
        };
        let description = prompt.description.clone();
        let needs_details = prompt.needs_details;
        let outcome = settings_kit::modal_dialog(
            ctx,
            "miniapp-invoice",
            &prompt.title,
            420.0,
            |ui: &mut egui::Ui| {
                if !description.is_empty() {
                    settings_kit::caption(ui, &description);
                }
                // 价格单独一行、加「价格：」前缀：说明与金额挤在同一段里，
                // 用户会分不清哪个数字要付（这里走 kit 的说明行，不自己画控件）。
                settings_kit::caption(ui, &crate::i18n::tr_fmt("价格：{}", &[price]));
                if needs_details {
                    settings_kit::caption(
                        ui,
                        &crate::i18n::tr_own(
                            "该表单需要收货 / 账单信息，桌面端尚未实现填写界面（未验证）",
                        ),
                    );
                }
            },
            Some(|ui: &mut egui::Ui| -> ModalChoice {
                if settings_kit::button(ui, &pay_label, true) {
                    return ModalChoice::Primary;
                }
                if settings_kit::button(ui, &cancel_label, false) {
                    return ModalChoice::Close;
                }
                ModalChoice::None
            }),
        );
        if outcome.closed {
            self.miniapp.app_prompt = None;
            self.miniapp_cancel_invoice(&prompt);
            return;
        }
        if !outcome.primary {
            return;
        }
        self.miniapp.app_prompt = None;
        self.miniapp_confirm_invoice(prompt);
    }

    /// 扫码框：本宿主没有摄像头解码，只能手动输入二维码内容（未验证，H7）。
    fn miniapp_scan_modal(&mut self, ctx: &egui::Context, prompt: ScanPrompt) {
        use crate::ui::components::settings_kit::{self, ModalChoice};
        let ok_label = crate::i18n::tr_own("确定");
        let cancel_label = crate::i18n::tr_own("取消");
        // 输入缓冲：text_row 需要 &mut String，编辑结果在本帧写回弹窗状态。
        let mut text = prompt.text.clone();
        let outcome = settings_kit::modal_dialog(
            ctx,
            "miniapp-scan",
            &crate::i18n::tr_own("扫码"),
            420.0,
            |ui: &mut egui::Ui| {
                settings_kit::caption(
                    ui,
                    &crate::i18n::tr_own(
                        "摄像头扫码尚未实现（未验证）：请把二维码里的内容粘贴到下面。",
                    ),
                );
                settings_kit::text_row(ui, "二维码内容", "粘贴或输入二维码里的文本", &mut text);
            },
            Some(|ui: &mut egui::Ui| -> ModalChoice {
                if settings_kit::button(ui, &ok_label, true) {
                    return ModalChoice::Primary;
                }
                if settings_kit::button(ui, &cancel_label, false) {
                    return ModalChoice::Close;
                }
                ModalChoice::None
            }),
        );
        let changed = text != prompt.text;
        if changed {
            if let Some(AppPrompt::Scan(state)) = self.miniapp.app_prompt.as_mut() {
                state.text = text.clone();
            }
        }
        if outcome.closed {
            self.miniapp.app_prompt = None;
            self.miniapp_send_event(
                prompt.launch_id,
                "scan_qr_popup_closed",
                &serde_json::json!({}),
            );
            return;
        }
        if !outcome.primary {
            return;
        }
        let content = text.trim().to_owned();
        self.miniapp.app_prompt = None;
        if content.is_empty() {
            crate::ui::components::toast::warning("二维码内容为空，已取消扫码");
            eprintln!(
                "[miniapp] 扫码：用户确认时内容为空（launch={}）",
                prompt.launch_id
            );
            self.miniapp_send_event(
                prompt.launch_id,
                "scan_qr_popup_closed",
                &serde_json::json!({}),
            );
            return;
        }
        // SDK 约定：扫描结果通过 scanQrPopup 回调的返回值给出，回执事件只表示弹层关了，
        // 所以文本与关闭回执一起发（页面按 data.text 取内容）。
        eprintln!("[miniapp] 扫码：手动输入 {} 字符（未验证）", content.len());
        self.miniapp_send_event(
            prompt.launch_id,
            "scan_qr_popup_closed",
            &serde_json::json!({ "text": content }),
        );
        crate::ui::components::toast::success("已把二维码内容交给 Mini App（手动输入，未验证）");
    }

    /// 内联查询选会话框：点一个会话就切过去并预填 `@bot query`。
    fn miniapp_inline_modal(&mut self, ctx: &egui::Context, prompt: InlinePrompt) {
        use crate::ui::components::settings_kit::{self, ModalChoice};
        let cancel_label = crate::i18n::tr_own("取消");
        let mut chosen: Option<i64> = None;
        let chats = prompt.chats.clone();
        let outcome = settings_kit::modal_dialog(
            ctx,
            "miniapp-inline",
            &crate::i18n::tr_own("选择会话"),
            420.0,
            |ui: &mut egui::Ui| {
                settings_kit::caption(
                    ui,
                    &crate::i18n::tr_own("内联查询要在哪个会话里发？选中后会切过去并预填查询。"),
                );
                for (chat_id, title) in &chats {
                    if settings_kit::button(ui, title, false) {
                        chosen = Some(*chat_id);
                    }
                }
            },
            Some(|ui: &mut egui::Ui| -> ModalChoice {
                if settings_kit::button(ui, &cancel_label, false) {
                    return ModalChoice::Close;
                }
                ModalChoice::None
            }),
        );
        let text = miniapp_inline_text(&prompt.username, &prompt.query);
        if outcome.closed {
            self.miniapp.app_prompt = None;
            self.miniapp_send_event(
                prompt.launch_id,
                "inline_query_switch",
                &serde_json::json!({ "status": "cancelled" }),
            );
            return;
        }
        let Some(chat_id) = chosen else {
            return;
        };
        self.miniapp.app_prompt = None;
        eprintln!(
            "[miniapp] 内联查询：切到会话 {chat_id} 并预填（query 长度 {}）",
            prompt.query.len()
        );
        self.open_chat_with_topic(chat_id, None);
        self.miniapp_prefill_draft(&text);
        crate::ui::components::toast::success("已在输入框填入内联查询");
        self.miniapp_send_event(
            prompt.launch_id,
            "inline_query_switch",
            &serde_json::json!({ "status": "ok" }),
        );
    }

    /// 支付回包分派（getPaymentForm / sendPaymentForm）。
    fn miniapp_handle_invoice_response(&mut self, extra: &str, kind: &str, update: &Value) {
        let Some(pending) = self.miniapp.invoice.remove(extra) else {
            return;
        };
        if kind == "error" {
            let code = update.get("code").and_then(Value::as_i64).unwrap_or(0);
            let message = update
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("未知错误")
                .to_owned();
            eprintln!("[miniapp] 支付失败（{}）：{code} {message}", pending.slug);
            crate::ui::components::toast::error(crate::i18n::tr_fmt(
                "Mini App 支付失败（{}）：{}",
                &[code.to_string(), message],
            ));
            self.miniapp_send_event(
                pending.launch_id,
                "invoice_closed",
                &serde_json::json!({ "slug": pending.slug, "status": "failed" }),
            );
            return;
        }
        match pending.stage {
            InvoiceStage::Form => self.miniapp_handle_payment_form(pending, update),
            InvoiceStage::Pay => self.miniapp_handle_payment_result(pending, update),
        }
    }

    /// 支付超时回收：TDLib 不回包时不能干等（页面 Promise 会一直悬挂）。
    fn miniapp_expire_invoices(&mut self) {
        const INVOICE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
        let now = std::time::Instant::now();
        let expired: Vec<String> = self
            .miniapp
            .invoice
            .iter()
            .filter(|(_, pending)| now.duration_since(pending.started) > INVOICE_TIMEOUT)
            .map(|(key, _)| key.clone())
            .collect();
        for key in expired {
            let Some(pending) = self.miniapp.invoice.remove(&key) else {
                continue;
            };
            eprintln!(
                "[miniapp] 支付超时未回包（slug={}），回 failed",
                pending.slug
            );
            crate::ui::components::toast::error("Mini App 支付超时，请重试");
            self.miniapp_send_event(
                pending.launch_id,
                "invoice_closed",
                &serde_json::json!({ "slug": pending.slug, "status": "failed" }),
            );
        }
    }

    /// 支付结果（sendPaymentForm 的 paymentResult 回包）。
    ///
    /// 官方语义：success=false 且 verification_url 非空 = 还要在浏览器里完成额外验证，
    /// 这种情况同样不能回「已支付」——回 failed，并把验证链接放进剪贴板由用户自己决定。
    fn miniapp_handle_payment_result(&mut self, pending: PendingInvoice, update: &Value) {
        let success = update
            .get("success")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let verification = update
            .get("verification_url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if success {
            eprintln!("[miniapp] 支付成功（slug={}）", pending.slug);
            crate::ui::components::toast::success("Mini App 支付成功");
            self.miniapp_send_event(
                pending.launch_id,
                "invoice_closed",
                &miniapp_invoice_closed_payload(&pending.slug, "paid"),
            );
            return;
        }
        eprintln!(
            "[miniapp] 支付未成功（slug={}，需要额外验证={}）",
            pending.slug,
            !verification.is_empty()
        );
        if !verification.is_empty() {
            // 额外验证链接交给用户：自动打开外部页面等于替用户做主，只复制 + 提示。
            self.clipboard_pending.push(verification);
            crate::ui::components::toast::warning("支付还需要额外验证，验证链接已复制到剪贴板");
        } else {
            crate::ui::components::toast::error("Mini App 支付未完成");
        }
        self.miniapp_send_event(
            pending.launch_id,
            "invoice_closed",
            &serde_json::json!({ "slug": pending.slug, "status": "failed" }),
        );
    }
    /// 每帧驱动：事件泵 + egui 外壳窗口 + 确认框。
    pub(crate) fn miniapp_frame(&mut self, ctx: &egui::Context) {
        self.miniapp_ensure();
        self.miniapp_debug_hook();
        // Android：抽屉里的 WebView 尺寸按当前屏幕 / 系统栏 / 底栏换算成视口；先更新再收事件，
        // on_page_loaded 的 viewport_changed / safe_area 才能拿到真实尺寸。
        #[cfg(target_os = "android")]
        self.miniapp_android_sync_viewport(ctx);
        let events = self
            .miniapp
            .host
            .as_mut()
            .map(|host| host.poll_events())
            .unwrap_or_default();
        for event in events {
            self.miniapp_dispatch_host_event(event);
        }
        // Android：标题 / 底栏主次按钮 / 关闭确认开关由 Kotlin 原生绘制，这里把 ChromeState 同步过去。
        #[cfg(target_os = "android")]
        self.miniapp_android_sync_chrome();
        // 桌面：每个会话一个 egui 独立 viewport（标题栏 / 底栏自绘）+ WebView 子窗口。
        // Android 的抽屉是原生 Activity，不创建 egui viewport / 窗口 / 外壳。
        #[cfg(not(target_os = "android"))]
        self.miniapp_drive_viewports(ctx);
        #[cfg(not(target_os = "android"))]
        self.miniapp_more_menu(ctx);
        self.miniapp_prompts(ctx);
        self.miniapp_expire_invoices();
        self.miniapp_app_prompt_frame(ctx);
        // WebView2 回调在后端线程的消息泵里产生，保持低频轮询把事件收回来。
        if !self.miniapp.chrome.is_empty() || self.miniapp.consent.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    /// 打开 ⋯ 更多菜单（top_left = ⋯ 按钮在屏幕上的左上角）。
    #[cfg(not(target_os = "android"))]
    fn miniapp_open_more(&mut self, launch_id: i64, top_left: egui::Pos2) {
        let palette = self.miniapp_palette();
        let settings_visible = self
            .miniapp
            .chrome
            .get(&launch_id)
            .map(|state| state.settings_button)
            .unwrap_or(false);
        let items = crate::ui::pages::miniapp::more_menu_items(settings_visible);
        let width = 216.0;
        let item_h = 36.0;
        let size = egui::vec2(width, item_h * items.len() as f32 + 8.0);
        // 右边缘对齐 ⋯ 按钮，向下展开到标题栏下面。
        let pos = egui::pos2(
            (top_left.x + shell_ui::BUTTON_SIZE) - width,
            top_left.y + shell_ui::BUTTON_SIZE + 6.0,
        );
        self.miniapp.more = Some(MoreMenu {
            launch_id,
            viewport_id: egui::ViewportId::from_hash_of(format!("miniapp-more-{launch_id}")),
            pos,
            size,
        });
        self.miniapp.more_shell = Some(Arc::new(Mutex::new(MoreShell {
            palette,
            dark: crate::theme::is_dark(),
            items,
            ui: crate::ui::pages::miniapp::MiniAppUiState::default(),
        })));
        self.miniapp.more_frames = 0;
    }

    /// 画 / 收 ⋯ 菜单。
    ///
    /// 为什么另开一个 popup viewport：WebView2 是原生子窗口，永远画在宿主客户区最上层，
    /// 在 Mini App 窗口里画的 egui 菜单会被页面整个盖住。popup 是独立顶层窗口，
    /// 浮在页面上面；失去焦点 / Esc / 选中项后收起，并把焦点还给 Mini App 窗口。
    #[cfg(not(target_os = "android"))]
    fn miniapp_more_menu(&mut self, ctx: &egui::Context) {
        let Some(menu) = self.miniapp.more.clone() else {
            return;
        };
        // 会话已经关掉（关闭按钮 / 页面 requestClose / TDLib 回执）：把弹窗一起收掉。
        if !self.miniapp.windows.contains_key(&menu.launch_id) {
            ctx.send_viewport_cmd_to(menu.viewport_id, egui::ViewportCommand::Close);
            self.miniapp.more = None;
            self.miniapp.more_shell = None;
            return;
        }
        let Some(shared) = self.miniapp.more_shell.clone() else {
            self.miniapp.more = None;
            return;
        };
        self.miniapp.more_frames = self.miniapp.more_frames.saturating_add(1);
        // 新开的 popup 窗口默认不会被激活（和 Mini App 主窗口一样），第一帧显式要焦点，
        // 否则下面的「失焦即收起」会立刻把它关掉。
        if self.miniapp.more_frames == 1 {
            ctx.send_viewport_cmd_to(menu.viewport_id, egui::ViewportCommand::Focus);
        }
        let builder = egui::ViewportBuilder::default()
            .with_title("Mini App")
            .with_decorations(false)
            .with_resizable(false)
            .with_inner_size(menu.size)
            .with_position(menu.pos)
            .with_always_on_top()
            .with_taskbar(false);
        let draw_state = shared.clone();
        ctx.show_viewport_deferred(menu.viewport_id, builder, move |ui, _class| {
            let (palette, dark, items, mut ui_state) = {
                let state = draw_state
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                (
                    state.palette,
                    state.dark,
                    state.items.clone(),
                    state.ui.clone(),
                )
            };
            let data = crate::ui::pages::miniapp::MoreMenuData {
                palette,
                dark,
                items: &items,
            };
            crate::ui::pages::miniapp::show_more_menu(ui, &mut ui_state, &data);
            let mut state = draw_state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            state.ui = ui_state;
        });

        let (chosen, mut close) = {
            let mut state = shared.lock().unwrap_or_else(|poison| poison.into_inner());
            (state.ui.chosen.take(), state.ui.close)
        };
        // 在 Mini App 窗口里按下鼠标（含标题栏按钮）也收起菜单：popup 未必能拿到焦点，
        // 只靠失焦判断会漏掉这种情况。
        let clicked_app = self
            .miniapp
            .shells
            .get(&menu.launch_id)
            .map(|shell| {
                shell
                    .lock()
                    .map(|state| state.pointer_pressed)
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if clicked_app && self.miniapp.more_frames > 2 {
            close = true;
        }
        if chosen.is_some() || close {
            ctx.send_viewport_cmd_to(menu.viewport_id, egui::ViewportCommand::Close);
            if let Some(window) = self.miniapp.windows.get(&menu.launch_id) {
                ctx.send_viewport_cmd_to(window.viewport_id, egui::ViewportCommand::Focus);
            }
            self.miniapp.more = None;
            self.miniapp.more_shell = None;
            if let Some(action) = chosen {
                self.handle_miniapp_action(
                    ctx,
                    MiniAppAction::MoreMenu {
                        launch_id: menu.launch_id,
                        action,
                    },
                );
            }
        } else {
            ctx.request_repaint();
        }
    }

    /// 执行更多菜单里的动作。
    #[cfg(not(target_os = "android"))]
    fn miniapp_run_more_action(&mut self, ctx: &egui::Context, launch_id: i64, action: MoreAction) {
        match action {
            MoreAction::Settings => self.miniapp_send_event(
                launch_id,
                "settings_button_pressed",
                &serde_json::json!({}),
            ),
            MoreAction::Reload => {
                if let Some(host) = self.miniapp.host.as_mut() {
                    let _ = host.evaluate(launch_id, "location.reload()");
                }
            }
            MoreAction::OpenInBrowser => {
                if let Some(url) = self.miniapp.windows.get(&launch_id).map(|w| w.url.clone()) {
                    Self::open_external_link(ctx, &url);
                }
            }
            MoreAction::CopyLink => {
                if let Some(url) = self.miniapp.windows.get(&launch_id).map(|w| w.url.clone()) {
                    ctx.copy_text(url);
                    crate::ui::components::toast::success(crate::i18n::tr_own("链接已复制"));
                }
            }
        }
    }

    /// 每个 Mini App 一个 egui 窗口：外壳用 egui 画，内容区挂 WebView2 子窗口。
    ///
    /// 顺序很重要：先画外壳拿到内容区矩形（逻辑点）→ 换算成物理像素 → 首次 find HWND 后
    /// 建 WebView2 → 之后每次尺寸变化才 set_bounds（避免每帧跨线程发命令）。
    #[cfg(not(target_os = "android"))]
    fn miniapp_drive_viewports(&mut self, ctx: &egui::Context) {
        let launch_ids: Vec<i64> = self.miniapp.windows.keys().copied().collect();
        for launch_id in launch_ids {
            let Some(window) = self.miniapp.windows.get(&launch_id).cloned() else {
                continue;
            };
            let alive = self
                .miniapp
                .manager
                .as_ref()
                .and_then(|manager| manager.session_view(launch_id))
                .is_some();
            if !alive {
                if let Some(hwnd) = window.hwnd {
                    crate::miniapp::native_frame::uninstall(hwnd);
                }
                self.miniapp.windows.remove(&launch_id);
                ctx.send_viewport_cmd_to(window.viewport_id, egui::ViewportCommand::Close);
                continue;
            }

            let chrome = self.miniapp_window_chrome(launch_id);
            let palette = self.miniapp_palette();
            // 还没拿到 HWND 时用唯一标题当窗口名，方便按标题反查（拿到后换回 bot 名）。
            // 初始尺寸：460x720，按显示器收缩；不写死 720x720。
            let initial_size = if window.sized {
                window.size
            } else {
                let monitor = ctx.input(|input| {
                    input
                        .viewport()
                        .monitor_size
                        .unwrap_or(egui::vec2(1280.0, 800.0))
                });
                crate::miniapp::viewport_initial_size((monitor.x, monitor.y))
            };
            let avatar_texture = self.miniapp_avatar_texture(ctx, launch_id);
            let builder_title = if window.hwnd.is_some() {
                window.title.clone()
            } else {
                window.title_marker.clone()
            };
            let builder = egui::ViewportBuilder::default()
                .with_title(builder_title)
                .with_inner_size([initial_size.0, initial_size.1])
                .with_min_inner_size([
                    crate::miniapp::MIN_WINDOW_SIZE.0,
                    crate::miniapp::MIN_WINDOW_SIZE.1,
                ])
                .with_decorations(false)
                .with_resizable(true);

            // 输入必须走 **deferred** viewport：eframe 的 immediate viewport 只把画面渲染到
            // 独立窗口，鼠标/键盘事件不会路由进去（实际 hover 冻结、点击收不到 → 标题栏
            // 拖不动、按钮点不动）。deferred 是 egui 多窗口的正规路径，事件按窗口分发。
            let shared = self
                .miniapp
                .shells
                .entry(launch_id)
                .or_insert_with(|| {
                    Arc::new(Mutex::new(MiniAppShell {
                        chrome: crate::miniapp::WindowChrome::default(),
                        palette: crate::miniapp::ThemePalette::dark(),
                        avatar: None,
                        output: shell_ui::ShellOutput::default(),
                        close_requested: false,
                        focused: true,
                        points_per_pixel: 1.0,
                        outer_rect: None,
                        inner_rect: None,
                        pointer_pressed: false,
                        diag: String::new(),
                    }))
                })
                .clone();
            // 外壳状态变了（底栏按钮 / 返回箭头 / 配色 / 标题）：deferred viewport 不会自动
            // 重绘，必须显式请求，否则页面侧的事件（比如 web_app_setup_main_button）画不出来。
            let chrome_changed = self
                .miniapp
                .windows
                .get(&launch_id)
                .and_then(|entry| entry.last_chrome.clone())
                .as_ref()
                != Some(&chrome);
            if chrome_changed {
                ctx.request_repaint_of(window.viewport_id);
                if let Some(entry) = self.miniapp.windows.get_mut(&launch_id) {
                    entry.last_chrome = Some(chrome.clone());
                }
            }
            {
                let mut state = shared.lock().unwrap_or_else(|poison| poison.into_inner());
                state.chrome = chrome.clone();
                state.palette = palette;
                state.avatar = avatar_texture.clone();
            }
            let callback_state = shared.clone();
            ctx.show_viewport_deferred(window.viewport_id, builder, move |viewport_ui, _class| {
                let (chrome, palette, avatar) = {
                    let state = callback_state
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner());
                    (state.chrome.clone(), state.palette, state.avatar.clone())
                };
                let output = shell_ui::show(viewport_ui.ctx(), &chrome, palette, avatar.as_ref());
                let mut state = callback_state
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                state.close_requested = viewport_ui
                    .ctx()
                    .input(|input| input.viewport().close_requested());
                state.focused = viewport_ui
                    .ctx()
                    .input(|input| input.viewport().focused.unwrap_or(true));
                state.points_per_pixel = viewport_ui.ctx().pixels_per_point();
                state.outer_rect = viewport_ui.ctx().input(|input| input.viewport().outer_rect);
                state.inner_rect = viewport_ui.ctx().input(|input| input.viewport().inner_rect);
                state.pointer_pressed =
                    viewport_ui.ctx().input(|input| input.pointer.any_pressed());
                state.diag = format!(
                    "deferred inner={:?} ppp={:.3} shell_content={:?}",
                    viewport_ui.ctx().input(|input| input.viewport().inner_rect),
                    state.points_per_pixel,
                    output.content_rect,
                );
                // 拖动不在这里做：标题栏命中测试回 HTCAPTION，拖动 / 双击最大化 /
                // Aero Snap 全部交给系统（见 miniapp::native_frame）。
                let close_now = state.close_requested;
                // 只合并本帧的动作，几何（内容区 / 热区）保持到下一次重绘：
                // deferred viewport 不是每帧都跑回调，直接整体替换会把上一帧的
                // 热区冲成默认值（表现为按钮区域被判成 HTCAPTION、点不动）。
                state.output.content_rect = output.content_rect;
                state.output.more_button_rect = output.more_button_rect;
                state.output.hit_zones = output.hit_zones;
                state.output.actions.extend(output.actions);
                if close_now {
                    // 先取消，交给状态机决定（app 可能要求关闭确认）。
                    viewport_ui
                        .ctx()
                        .send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
            });
            let (shell, close_requested, points_per_pixel, focused, diag, inner_rect) = {
                let mut state = shared.lock().unwrap_or_else(|poison| poison.into_inner());
                let actions = std::mem::take(&mut state.output.actions);
                let mut shell = state.output.clone();
                shell.actions = actions;
                (
                    shell,
                    state.close_requested,
                    state.points_per_pixel,
                    state.focused,
                    state.diag.clone(),
                    state.inner_rect,
                )
            };
            // 诊断只在 geometry 变化时打一行，避免每帧刷屏（排查窗口尺寸/外壳布局用）。
            if std::env::var_os("TD_MINIAPP_TRACE").is_some()
                && self
                    .miniapp
                    .windows
                    .get(&launch_id)
                    .map(|w| w.diag.as_str())
                    != Some(diag.as_str())
            {
                eprintln!("[miniapp] viewport launch={launch_id} {diag}");
                if let Some(entry) = self.miniapp.windows.get_mut(&launch_id) {
                    entry.diag = diag.clone();
                }
            }

            // 内容区换算与标题栏命中热区都要用 points_per_pixel（见下面第 3 / 4 步）。
            if !window.sized {
                if let Some(entry) = self.miniapp.windows.get_mut(&launch_id) {
                    entry.sized = true;
                    entry.size = initial_size;
                }
            }

            // 0) 新窗口提到前台：eframe/winit 建出来的 viewport 窗口只被 ShowWindow，
            //    不会被激活，用户看到的是「窗口开在浏览器后面」——表现为“什么都没有”。
            //    只做一次，之后尊重用户自己的窗口焦点。
            if !window.focused_once {
                ctx.send_viewport_cmd_to(window.viewport_id, egui::ViewportCommand::Focus);
                if let Some(entry) = self.miniapp.windows.get_mut(&launch_id) {
                    entry.focused_once = true;
                }
            }

            // 1) 外壳动作
            if std::env::var_os("TD_MINIAPP_TRACE").is_some() && !shell.actions.is_empty() {
                eprintln!("[miniapp] shell actions {:?}", shell.actions);
            }
            for action in shell.actions {
                match action {
                    shell_ui::ShellAction::More => {
                        // 更多菜单用独立 popup viewport 弹：WebView2 是原生子窗口，
                        // egui 在本窗口里画的菜单会被它盖住。
                        let screen =
                            inner_rect.map(|rect| rect.min + shell.more_button_rect.min.to_vec2());
                        if let Some(screen) = screen {
                            self.miniapp_open_more(launch_id, screen);
                        }
                    }
                    shell_ui::ShellAction::Back => {
                        self.miniapp_send_event(
                            launch_id,
                            "back_button_pressed",
                            &serde_json::json!({}),
                        );
                    }
                    shell_ui::ShellAction::Settings => {
                        self.miniapp_send_event(
                            launch_id,
                            "settings_button_pressed",
                            &serde_json::json!({}),
                        );
                    }
                    shell_ui::ShellAction::Close => {
                        if let Some(manager) = self.miniapp.manager.as_mut() {
                            let effects = manager.user_close(launch_id);
                            self.miniapp_run_effects(&effects);
                        }
                    }
                    shell_ui::ShellAction::MainButton => {
                        if let Some(manager) = self.miniapp.manager.as_mut() {
                            let effects = manager.main_button_pressed(launch_id);
                            self.miniapp_run_effects(&effects);
                        }
                    }
                    shell_ui::ShellAction::SecondaryButton => {
                        if let Some(manager) = self.miniapp.manager.as_mut() {
                            let effects = manager.secondary_button_pressed(launch_id);
                            self.miniapp_run_effects(&effects);
                        }
                    }
                }
            }
            if close_requested {
                if let Some(manager) = self.miniapp.manager.as_mut() {
                    let effects = manager.user_close(launch_id);
                    self.miniapp_run_effects(&effects);
                }
            }

            // 2) 可见性（页面据此暂停 / 恢复动画）
            // ⋯ 菜单弹窗会抢走 Mini App 窗口的焦点：这期间不要给页面发 visibility_changed，
            // 否则页面会以为窗口被隐藏（暂停动画 / 视频）。
            let more_open = self
                .miniapp
                .more
                .as_ref()
                .map(|menu| menu.launch_id)
                .is_some();
            if focused != window.visible && !more_open {
                if let Some(entry) = self.miniapp.windows.get_mut(&launch_id) {
                    entry.visible = focused;
                }
                self.miniapp_send_event(
                    launch_id,
                    "visibility_changed",
                    &serde_json::json!({ "is_visible": focused }),
                );
            }

            // 3) 内容区（逻辑点 → 物理像素）+ 页面视口
            let content = shell.content_rect;
            let bounds = WindowRect {
                x: (content.left() * points_per_pixel).round() as i32,
                y: (content.top() * points_per_pixel).round() as i32,
                width: (content.width() * points_per_pixel).round().max(0.0) as i32,
                height: (content.height() * points_per_pixel).round().max(0.0) as i32,
            };
            let page_viewport = (
                content.width().round().max(0.0) as u32,
                content.height().round().max(0.0) as u32,
            );
            if page_viewport != (0, 0) && page_viewport != window.page_viewport {
                if let Some(entry) = self.miniapp.windows.get_mut(&launch_id) {
                    entry.page_viewport = page_viewport;
                }
                self.miniapp.viewport.insert(
                    launch_id,
                    Viewport::new(page_viewport.0, page_viewport.1, true),
                );
                self.miniapp_send_event(
                    launch_id,
                    "viewport_changed",
                    &serde_json::json!({
                        "height": page_viewport.1,
                        "width": page_viewport.0,
                        "is_state_stable": true,
                        "is_expanded": true,
                    }),
                );
            }

            // 4) WebView 宿主：首次按标题找到原生窗口后创建，之后只在尺寸变化时下发。
            // 窗口发现走 `miniapp::native_window`（Windows HWND / Linux X11 / macOS NSView），
            // 找不到就每帧重试——viewport 窗口创建与首帧之间有延迟，属正常现象。
            if window.hwnd.is_none() {
                if let Some(hwnd) =
                    crate::miniapp::native_window::find_own_window(&window.title_marker)
                {
                    if let Some(entry) = self.miniapp.windows.get_mut(&launch_id) {
                        entry.hwnd = Some(hwnd);
                    }
                    // 标题栏原生拖动 / 缩放：给 viewport 窗口挂命中测试（幂等；非 Windows 是空实现）。
                    crate::miniapp::native_frame::install(hwnd);
                }
            }
            let Some(hwnd) = self
                .miniapp
                .windows
                .get(&launch_id)
                .and_then(|entry| entry.hwnd)
            else {
                continue;
            };
            // 每帧同步标题栏热区（物理像素）：按钮区域回 HTCLIENT，其余整条 HTCAPTION。
            {
                let zones: Vec<[f32; 4]> = shell
                    .hit_zones
                    .iter()
                    .map(|zone| {
                        [
                            zone.min.x * points_per_pixel,
                            zone.min.y * points_per_pixel,
                            zone.max.x * points_per_pixel,
                            zone.max.y * points_per_pixel,
                        ]
                    })
                    .collect();
                crate::miniapp::native_frame::set_hit_area(
                    hwnd,
                    shell_ui::HEADER_HEIGHT * points_per_pixel,
                    &zones,
                );
            }
            // 调试钩子 TD_MINIAPP_MENU=1：页面加载后自动弹一次 ⋯ 菜单（截图验收用，
            // 因为菜单是独立 popup viewport，没法用普通点击脚本打开）。
            if cfg!(debug_assertions)
                && !self.miniapp.menu_debug_done
                && std::env::var_os("TD_MINIAPP_MENU").is_some()
                && window.created
            {
                if let Some(inner) = inner_rect {
                    // 等外壳跑过一帧、⋯ 按钮有真实布局再弹（否则拿到的是默认空矩形）。
                    if shell.more_button_rect.width() > 1.0 {
                        self.miniapp.menu_debug_done = true;
                        let top_left = inner.min + shell.more_button_rect.min.to_vec2();
                        self.miniapp_open_more(launch_id, top_left);
                    }
                }
            }
            if bounds.width <= 0 || bounds.height <= 0 {
                continue;
            }
            if !window.created {
                let create = WebViewCreate {
                    launch_id,
                    url: window.url.clone(),
                    title: window.title.clone(),
                    bridge_script: crate::miniapp::bridge::BRIDGE_SCRIPT,
                    parent_hwnd: hwnd,
                    bounds,
                };
                let created = self
                    .miniapp
                    .host
                    .as_mut()
                    .map(|host| host.create(&create))
                    .unwrap_or_else(|| Err("Mini App 宿主未就绪".to_owned()));
                if std::env::var_os("TD_MINIAPP_TRACE").is_some() {
                    eprintln!(
                        "[miniapp] host.create launch={} hwnd=0x{:X} bounds={:?} -> {created:?}",
                        window.launch_id, hwnd, bounds
                    );
                }
                match created {
                    Ok(()) => {
                        if let Some(entry) = self.miniapp.windows.get_mut(&launch_id) {
                            entry.created = true;
                            entry.bounds = Some(bounds);
                        }
                    }
                    Err(error) => {
                        crate::ui::components::toast::error(format!(
                            "Mini App 窗口创建失败：{error}"
                        ));
                        self.miniapp_close_session(launch_id, CloseReason::UserRequested);
                    }
                }
            } else if window.bounds != Some(bounds) {
                if let Some(host) = self.miniapp.host.as_mut() {
                    let _ = host.set_bounds(launch_id, bounds);
                }
                if let Some(entry) = self.miniapp.windows.get_mut(&launch_id) {
                    entry.bounds = Some(bounds);
                }
            }
        }
    }

    fn miniapp_dispatch_host_event(&mut self, event: HostEvent) {
        let palette = self.miniapp_palette();
        if std::env::var_os("TD_MINIAPP_TRACE").is_some() {
            eprintln!("[miniapp] event {}", miniapp_event_summary(&event));
        }
        match event {
            HostEvent::Created { launch_id } => {
                // 控制器就绪：创建期间发的 viewport / visibility 会被丢弃（那时还没有
                // WebView），这里按外壳已经算好的值补发一次。
                let (viewport, visible) = self
                    .miniapp
                    .windows
                    .get(&launch_id)
                    .map(|window| (window.page_viewport, window.visible))
                    .unwrap_or(((0, 0), true));
                if viewport != (0, 0) {
                    self.miniapp
                        .viewport
                        .insert(launch_id, Viewport::new(viewport.0, viewport.1, true));
                    self.miniapp_send_event(
                        launch_id,
                        "viewport_changed",
                        &serde_json::json!({
                            "height": viewport.1,
                            "width": viewport.0,
                            "is_state_stable": true,
                            "is_expanded": true,
                        }),
                    );
                }
                self.miniapp_send_event(
                    launch_id,
                    "visibility_changed",
                    &serde_json::json!({ "is_visible": visible }),
                );
            }
            HostEvent::CreateFailed { launch_id, error } => {
                crate::ui::components::toast::error(format!("Mini App 创建失败：{error}"));
                self.miniapp_close_session(launch_id, CloseReason::UserRequested);
            }
            HostEvent::PageLoaded { launch_id, error } => {
                if let Some(error) = error {
                    crate::ui::components::toast::error(error);
                }
                let viewport = viewport_of(&self.miniapp, launch_id);
                let Some(manager) = self.miniapp.manager.as_mut() else {
                    return;
                };
                let effects = manager.on_page_loaded(launch_id, palette, viewport);
                self.miniapp_run_effects(&effects);
                self.miniapp_debug_probe(launch_id);
            }
            HostEvent::PageMessage { launch_id, raw } => {
                if std::env::var_os("TD_MINIAPP_TRACE").is_some() {
                    let preview: String = raw.chars().take(140).collect();
                    eprintln!("[miniapp] PageMessage raw={preview}");
                }
                let raw = crate::miniapp::bridge::normalize_web_message(&raw);
                let viewport = viewport_of(&self.miniapp, launch_id);
                let Some(manager) = self.miniapp.manager.as_mut() else {
                    return;
                };
                let effects =
                    manager.page_message(launch_id, &raw, palette, viewport, miniapp_now_ms());
                self.miniapp_run_effects(&effects);
            }
            HostEvent::TitleChanged { launch_id, title } => {
                if let Some(state) = self.miniapp.chrome.get_mut(&launch_id) {
                    if !title.trim().is_empty() {
                        state.title = title;
                    }
                }
                self.miniapp_refresh_chrome(launch_id);
            }
            HostEvent::NavigationChanged {
                launch_id,
                can_go_back,
            } => {
                self.miniapp.can_go_back.insert(launch_id, can_go_back);
                self.miniapp_refresh_chrome(launch_id);
            }
            HostEvent::MainButtonPressed { launch_id } => {
                let effects = self
                    .miniapp
                    .manager
                    .as_mut()
                    .map(|manager| manager.main_button_pressed(launch_id))
                    .unwrap_or_default();
                self.miniapp_run_effects(&effects);
            }
            HostEvent::SecondaryButtonPressed { launch_id } => {
                let effects = self
                    .miniapp
                    .manager
                    .as_mut()
                    .map(|manager| manager.secondary_button_pressed(launch_id))
                    .unwrap_or_default();
                self.miniapp_run_effects(&effects);
            }
            // 返回按钮的点击由 egui 外壳处理（见 miniapp_drive_viewports）。
            HostEvent::NavigationRequested { url, .. } => {
                #[cfg(target_os = "android")]
                {
                    if !crate::miniapp::android::confirm_external(&url) {
                        crate::ui::components::toast::warning(
                            "无法打开外部链接：Mini App 面板不可用",
                        );
                    }
                }
                #[cfg(not(target_os = "android"))]
                {
                    self.miniapp.external = Some(ExternalPrompt { url });
                }
            }
            HostEvent::NavigationBlocked { launch_id: _, url } => {
                crate::ui::components::toast::warning(crate::i18n::tr_fmt(
                    "Mini App 导航已被安全策略拦截：{}",
                    &[miniapp_url_host(&url).to_string()],
                ));
            }
            HostEvent::CloseRequested { launch_id } => {
                let Some(manager) = self.miniapp.manager.as_mut() else {
                    return;
                };
                let effects = manager.user_close(launch_id);
                self.miniapp_run_effects(&effects);
            }
            HostEvent::WindowClosed { launch_id } => {
                // 窗口已经没了（比如用户直接销毁 / 渲染进程挂了）：清掉会话，不再发 Close。
                self.miniapp.chrome.remove(&launch_id);
                self.miniapp.can_go_back.remove(&launch_id);
                let Some(manager) = self.miniapp.manager.as_mut() else {
                    return;
                };
                let effects = manager.force_close(launch_id, CloseReason::UserRequested);
                self.miniapp_run_effects(&effects);
            }
            HostEvent::RenderProcessFailed { launch_id, reason } => {
                crate::ui::components::toast::error(reason);
                self.miniapp_close_session(launch_id, CloseReason::UserRequested);
            } // 视口 / 可见性 / 底栏按钮都改由 egui 外壳驱动（miniapp_drive_viewports）。
        }
    }

    /// 向某个 Mini App 页面求值一条 SDK 事件（页面已经销毁时静默忽略）。
    fn miniapp_send_event(&mut self, launch_id: i64, name: &str, data: &Value) {
        let script = crate::miniapp::bridge::receive_event_script(name, data);
        if let Some(host) = self.miniapp.host.as_mut() {
            if let Err(error) = host.evaluate(launch_id, &script) {
                if std::env::var_os("TD_MINIAPP_TRACE").is_some() {
                    eprintln!("[miniapp] evaluate {name} 失败：{error}");
                }
            }
        }
    }

    /// 调试：页面加载完成后主动走一次 SDK 桥，验证注入脚本与消息通道（TD_MINIAPP_PROBE=1）。
    ///
    /// 注意：探针会往**真实页面**注入假的 `web_app_ready` / 主按钮 / 返回按钮，
    /// 所以不能挂在 TD_MINIAPP_TRACE 上：一开 trace 就会污染真实 Mini App 的外壳
    /// （BotFather 的窗口会凭空多出返回箭头和「确认」按钮）。单独用
    /// TD_MINIAPP_PROBE 打开，trace 只负责打日志。
    fn miniapp_debug_probe(&mut self, launch_id: i64) {
        if std::env::var_os("TD_MINIAPP_PROBE").is_none() {
            return;
        }
        // 模拟一次真实 SDK 会话：ready → 主按钮 → 返回按钮 → 自定义方法。
        // 主按钮 / 返回按钮走的是「页面事件 → 宿主外壳」这条数据通路（画在窗口上），
        // 自定义方法走「页面 → TDLib → 页面」的异步回包通路，日志里能逐条看到。
        let script = concat!(
            "(function(){try{",
            "var post=function(n,d){var p=window.TelegramWebviewProxy;if(p&&p.postEvent){p.postEvent(n,JSON.stringify(d||{}));return;}var b=window.chrome&&window.chrome.webview;if(b){b.postMessage(JSON.stringify([n,JSON.stringify(d||{})]));}};",
            "post('web_app_ready',{});",
            "setTimeout(function(){post('web_app_setup_main_button',{is_visible:true,text:'确认',is_active:true,is_progress_visible:false});},300);",
            "setTimeout(function(){post('web_app_setup_back_button',{is_visible:true});},600);",
            "setTimeout(function(){post('web_app_invoke_custom_method',{req_id:'probe-1',method:'getOption',params:{name:'version'}});},900);",
            "}catch(e){}})();"
        );
        if let Some(host) = self.miniapp.host.as_mut() {
            if let Err(error) = host.evaluate(launch_id, script) {
                eprintln!("[miniapp] 调试探针失败：{error}");
            }
        }
    }

    fn miniapp_prompts(&mut self, ctx: &egui::Context) {
        let data = crate::ui::pages::miniapp::MiniAppData {
            consent: self.miniapp.consent.as_ref(),
            external: self.miniapp.external.as_ref(),
            close: self.miniapp.close_prompt.as_ref(),
            popup: self.miniapp.popup.as_ref(),
        };
        let actions = crate::ui::pages::miniapp::show(ctx, &data);
        for action in actions {
            self.handle_miniapp_action(ctx, action);
        }
    }

    /// 把 ui 组件的动作映射到既有 App 方法（不新增业务逻辑）。
    fn handle_miniapp_action(&mut self, ctx: &egui::Context, action: MiniAppAction) {
        match action {
            MiniAppAction::ConsentCancel { token } => {
                if let Some(manager) = self.miniapp.manager.as_mut() {
                    manager.cancel_open(token);
                }
                self.miniapp.consent = None;
            }
            MiniAppAction::ConsentConfirm { token } => {
                self.miniapp.consent = None;
                let decision = self
                    .miniapp
                    .manager
                    .as_mut()
                    .map(|manager| manager.confirm_open(token));
                if let Some(decision) = decision {
                    self.miniapp_apply_decision(decision);
                }
            }
            MiniAppAction::PopupClosed {
                launch_id,
                button_id,
            } => {
                self.miniapp.popup = None;
                let payload = match button_id {
                    Some(id) => serde_json::json!({ "button_id": id }),
                    None => serde_json::json!({}),
                };
                self.miniapp_send_event(launch_id, "popup_closed", &payload);
            }
            MiniAppAction::OpenExternal { url } => {
                Self::open_external_link(ctx, &url);
                self.miniapp.external = None;
            }
            MiniAppAction::ExternalDismissed => {
                self.miniapp.external = None;
            }
            MiniAppAction::CloseConfirmed { launch_id } => {
                self.miniapp.close_prompt = None;
                self.miniapp_close_session(launch_id, CloseReason::UserRequested);
            }
            MiniAppAction::CloseDismissed => {
                self.miniapp.close_prompt = None;
            }
            MiniAppAction::MoreMenu { launch_id, action } => {
                #[cfg(not(target_os = "android"))]
                self.miniapp_run_more_action(ctx, launch_id, action);
                // Android 的 ⋯ 菜单由 Kotlin 原生 PopupMenu 承担（重载 / 条款 / 举报），
                // 不会产生 egui 的 MoreMenu 动作；保留分支只为 match 穷举。
                #[cfg(target_os = "android")]
                let _ = (ctx, launch_id, action);
            }
        }
    }

    /// TDLib 回包 / update 路由（updates.rs 的 handle_update 开头调用）。
    ///
    /// 返回 true 表示这条 update 已经由 Mini App 处理，调用方直接 return。
    pub(crate) fn miniapp_handle_update(&mut self, update: &Value) -> bool {
        let kind = update
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let extra = update
            .get("@extra")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if kind == "updateWebAppMessageSent" {
            let Some(launch_id) = crate::store::models::int_field(update, "web_app_launch_id")
            else {
                return true;
            };
            let Some(manager) = self.miniapp.manager.as_mut() else {
                return true;
            };
            let effects = manager.on_web_app_message_sent(launch_id);
            self.miniapp_run_effects(&effects);
            return true;
        }
        // 支付：getPaymentForm / sendPaymentForm 的回包（miniapp:invoice:{form|pay}:...）。
        if extra.starts_with("miniapp:invoice:") {
            self.miniapp_handle_invoice_response(extra, kind, update);
            return true;
        }
        if let Some(key) = extra.strip_prefix("miniapp:custom:") {
            // 自定义方法回包：把结果 / 错误原样回给页面。
            let key = format!("miniapp:custom:{key}");
            if let Some(pending) = self.miniapp.custom.remove(&key) {
                if kind == "error" {
                    let message = update
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("UNKNOWN_ERROR");
                    self.miniapp_send_event(
                        pending.launch_id,
                        "custom_method_invoked",
                        &serde_json::json!({
                            "req_id": pending.req_id,
                            "error": message,
                        }),
                    );
                } else {
                    // customRequestResult 的 result 是 JSON 字符串：解析后再给页面，
                    // 否则 SDK 的 invokeCustomMethod() 拿到的是被转义过的字符串。
                    let raw = update
                        .get("result")
                        .and_then(Value::as_str)
                        .unwrap_or("null");
                    let result: Value =
                        serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_owned()));
                    self.miniapp_send_event(
                        pending.launch_id,
                        "custom_method_invoked",
                        &serde_json::json!({ "req_id": pending.req_id, "result": result }),
                    );
                }
            }
            return true;
        }
        if !extra.starts_with("miniapp:") {
            return false;
        }
        // Mini App 链接入口：searchPublicChat →（searchWebApp）→ getMainWebApp /
        // getWebAppLinkUrl 多步回包，每一步用新 @extra 推进（见 miniapp_link_after_bot）。
        if extra.starts_with("miniapp:search:")
            || extra.starts_with("miniapp:findapp:")
            || extra.starts_with("miniapp:url:")
        {
            if let Some(mut link) = self.miniapp.links.remove(extra) {
                if kind == "error" {
                    let message = update
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("未知错误");
                    crate::ui::components::toast::error(crate::i18n::tr_fmt(
                        "Mini App 打开失败：找不到 @{}（{message}）",
                        &[link.username.clone(), message.to_owned()],
                    ));
                    return true;
                }
                match link.stage {
                    LinkStage::Search => {
                        if kind != "chat" {
                            return true;
                        }
                        let bot_user_id = update
                            .pointer("/type/user_id")
                            .and_then(|v| crate::store::models::int_of(v))
                            .unwrap_or(0);
                        let is_bot = update
                            .pointer("/type/@type")
                            .and_then(Value::as_str)
                            .map(|kind| kind == "chatTypePrivate")
                            .unwrap_or(false)
                            && bot_user_id > 0;
                        let title = update
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .trim()
                            .to_owned();
                        if !is_bot {
                            crate::ui::components::toast::error(crate::i18n::tr_fmt(
                                "Mini App 打开失败：@{} 不是机器人",
                                &[link.username.clone()],
                            ));
                            return true;
                        }
                        link.bot_user_id = bot_user_id;
                        link.title = if title.is_empty() {
                            format!("@{}", link.username)
                        } else {
                            title
                        };
                    }
                    LinkStage::FindApp => {
                        // searchWebApp 回包：foundWebApp 才继续；失败原因已由 error 分支报出。
                        if kind != "foundWebApp" {
                            return true;
                        }
                        if let Some(found) = update.get("web_app") {
                            let title = found
                                .get("title")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .trim()
                                .to_owned();
                            if !title.is_empty() {
                                link.title = title;
                            }
                        }
                    }
                    LinkStage::Url => {
                        // 最终 URL 回包：mainWebApp / webAppUrl（兼容个别版本的 webAppInfo）。
                        let request = match kind {
                            "mainWebApp" => crate::miniapp::open_request_from_main_web_app(
                                update,
                                link.bot_user_id,
                                link.chat_id,
                                link.title.clone(),
                                String::new(),
                            ),
                            "webAppUrl" => crate::miniapp::open_request_from_web_app_url(
                                update,
                                link.bot_user_id,
                                link.chat_id,
                                link.title.clone(),
                                String::new(),
                            ),
                            "webAppInfo" => crate::miniapp::open_request_from_web_app_info(
                                update,
                                link.title.clone(),
                                String::new(),
                            )
                            .map(|mut request| {
                                request.bot_user_id = link.bot_user_id;
                                request.chat_id = link.chat_id;
                                request
                            }),
                            other => {
                                crate::ui::components::toast::error(crate::i18n::tr_named(
                                    "Mini App 打开失败：TDLib 返回了意外的回包类型 {other}",
                                    &[("other", other)],
                                ));
                                return true;
                            }
                        };
                        match request {
                            Some(request) => self.miniapp_launch_request(request),
                            None => crate::ui::components::toast::error(crate::i18n::tr_own(
                                "Mini App 打开失败：TDLib 没有返回可用 URL",
                            )),
                        }
                        return true;
                    }
                }
                let stage = link.stage;
                self.miniapp.links.insert(extra.to_owned(), link);
                match stage {
                    LinkStage::Search => self.miniapp_link_after_bot(extra),
                    LinkStage::FindApp => {
                        if let Some(link) = self.miniapp.links.remove(extra) {
                            self.miniapp_link_request_url(link);
                        }
                    }
                    LinkStage::Url => {}
                }
            }
            return true;
        }
        if kind == "error" {
            let code = update.get("code").and_then(Value::as_i64).unwrap_or(0);
            let message = update
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("未知错误")
                .to_owned();
            if self.miniapp.pending.remove(extra).is_some() {
                crate::ui::components::toast::error(format!(
                    "Mini App 打开失败（{code}）：{message}"
                ));
            }
            return true;
        }
        if let Some(pending) = self.miniapp.pending.remove(extra) {
            let request = match kind {
                "mainWebApp" => crate::miniapp::open_request_from_main_web_app(
                    update,
                    pending.bot_user_id,
                    pending.chat_id,
                    pending.title,
                    pending.button_text,
                ),
                "webAppInfo" => crate::miniapp::open_request_from_web_app_info(
                    update,
                    pending.title,
                    pending.button_text,
                )
                .map(|mut request| {
                    request.bot_user_id = pending.bot_user_id;
                    request.chat_id = pending.chat_id;
                    request
                }),
                "webAppUrl" => crate::miniapp::open_request_from_web_app_url(
                    update,
                    pending.bot_user_id,
                    pending.chat_id,
                    pending.title,
                    pending.button_text,
                ),
                other => {
                    crate::ui::components::toast::error(crate::i18n::tr_named(
                        "Mini App 打开失败：TDLib 返回了意外的回包类型 {other}",
                        &[("other", other)],
                    ));
                    return true;
                }
            };
            match request {
                Some(request) => self.miniapp_launch_request(request),
                None => {
                    crate::ui::components::toast::error("Mini App 打开失败：TDLib 没有返回可用 URL")
                }
            }
            return true;
        }
        false
    }
}

/// 支付请求构造（纯函数：getPaymentForm / sendPaymentForm 只差 payment_form_id）。
///
/// form_id = None 表示「拉表单」；Some(id) 表示「付款」——两者用的都是 Mini App 的
/// 发票 slug，所以统一走 inputInvoiceName，避免两处各拼一份 InputInvoice。
fn miniapp_payment_request(
    slug: &str,
    form_id: Option<i64>,
    credentials: Option<td::InputCredentials>,
) -> crate::tdlib::api::TdRequest {
    let invoice = td::InputInvoice::inputInvoiceName {
        name: slug.to_owned(),
    };
    match form_id {
        None => td::get_payment_form(invoice).into(),
        Some(form_id) => {
            let request = td::send_payment_form(invoice, form_id, String::new(), String::new(), 0);
            // 有已保存的卡就把凭据带上（普通发票必须带，否则 TDLib 直接拒绝）；
            // Stars 走表单本身的 paymentFormTypeStars，不需要凭据。
            match credentials {
                Some(credentials) => request.credentials(credentials).into(),
                None => request.into(),
            }
        }
    }
}

/// invoice_closed 的载荷（status 只允许 paid / cancelled / failed）。
///
/// 单独抽出来的理由：三条路径（成功 / 失败 / 取消）都要发同一个事件，写散在各处
/// 一旦漏掉 slug，页面就分不清是哪张发票结束了。
fn miniapp_invoice_closed_payload(slug: &str, status: &str) -> Value {
    serde_json::json!({ "slug": slug, "status": status })
}
/// 支付表单的价格文案 + 是否需要收货信息（纯映射，方便单测）。
///
/// 三种表单类型各自的金额来源不同：Stars 直接给星数；普通发票给 LabeledPricePart
/// 列表（全部相加，取第一个 label 当说明）；Star 订阅给「每周期多少星」。
fn miniapp_payment_summary(update: &Value, type_kind: &str) -> (String, bool) {
    match type_kind {
        "paymentFormTypeStars" => {
            let stars = crate::store::models::int_at(update, "/type/star_count").unwrap_or(0);
            (miniapp_stars_text(stars), false)
        }
        "paymentFormTypeStarSubscription" => {
            let stars =
                crate::store::models::int_at(update, "/type/pricing/star_count").unwrap_or(0);
            let period = crate::store::models::int_at(update, "/type/pricing/period").unwrap_or(0);
            let days = if period > 0 { period / 86_400 } else { 0 };
            (
                crate::i18n::tr_fmt(
                    "{} / {} 天",
                    &[miniapp_stars_text(stars), days.max(1).to_string()],
                ),
                false,
            )
        }
        "paymentFormTypeRegular" => {
            let currency = update
                .pointer("/type/invoice/currency")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let parts = update
                .pointer("/type/invoice/price_parts")
                .and_then(Value::as_array)
                .map(|parts| parts.as_slice())
                .unwrap_or_default();
            let total: i64 = parts
                .iter()
                .filter_map(|part| crate::store::models::int_field(part, "amount"))
                .sum();
            // 需要收货信息（姓名 / 电话 / 邮箱 / 地址）的发票：桌面端没有填写界面。
            let needs_details = [
                "/type/invoice/need_name",
                "/type/invoice/need_phone_number",
                "/type/invoice/need_email_address",
                "/type/invoice/need_shipping_address",
            ]
            .iter()
            .any(|pointer| {
                update
                    .pointer(pointer)
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            });
            (miniapp_money_text(total, currency), needs_details)
        }
        // 未知表单类型：不给金额（弹窗会显示「金额未知」），但仍允许尝试支付。
        _ => (String::new(), false),
    }
}

/// 普通发票的付款凭据：只取第一张**已保存的卡**。
///
/// TDLib 的 `sendPaymentForm.credentials` 对 `paymentFormTypeRegular` 是必填（为 null 只适用于
/// Stars）。桌面端没有收银台（不能收卡号），所以只走「已保存凭据」这条路：
/// `paymentFormTypeRegular.saved_credentials[0].id` → `inputCredentialsSaved`。
///
/// Stars / Star 订阅表单不需要凭据，返回 None 让调用方跳过校验。
fn miniapp_saved_credentials(
    update: &Value,
    needs_credentials: bool,
) -> Option<td::InputCredentials> {
    if !needs_credentials {
        return None;
    }
    let id = update
        .pointer("/type/saved_credentials")
        .and_then(Value::as_array)?
        .first()?
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())?
        .to_owned();
    Some(td::InputCredentials::inputCredentialsSaved {
        saved_credentials_id: id,
    })
}

/// Stars 金额文案（TDLib 的 star_count 就是星数，不做 /100）。
fn miniapp_stars_text(stars: i64) -> String {
    if stars <= 0 {
        return String::new();
    }
    crate::i18n::tr_fmt("{} Stars", &[stars.to_string()])
}

/// 法币金额文案：amount 是最小单位（分），按 100 换算成两位小数。
fn miniapp_money_text(amount: i64, currency: &str) -> String {
    let major = amount as f64 / 100.0;
    match currency {
        "USD" => format!("US$ {major:.2}"),
        "EUR" => format!("€ {major:.2}"),
        "CNY" => format!("¥ {major:.2}"),
        "RUB" => format!("₽ {major:.2}"),
        other if other.is_empty() => format!("{major:.2}"),
        other => format!("{major:.2} {other}"),
    }
}

/// SDK 的 chat_types 数组 -> 4 个 bool（缺失 / 非数组一律按「没指定」处理）。
fn miniapp_inline_chat_types(data: &Value) -> InlineChatTypes {
    let mut kinds = InlineChatTypes::default();
    let Some(items) = data.get("chat_types").and_then(Value::as_array) else {
        return kinds;
    };
    for item in items {
        match item.as_str().unwrap_or_default() {
            "users" => kinds.users = true,
            "bots" => kinds.bots = true,
            "groups" => kinds.groups = true,
            "channels" => kinds.channels = true,
            _ => {}
        }
    }
    kinds
}

/// 内联查询预填文本：`@bot` 后再接 query（query 为空就只填用户名）。
fn miniapp_inline_text(username: &str, query: &str) -> String {
    let handle = if username.starts_with('@') {
        username.to_owned()
    } else {
        format!("@{username}")
    };
    if query.trim().is_empty() {
        format!("{handle} ")
    } else {
        format!("{handle} {query}")
    }
}

/// 内联键盘 WebApp 按钮 →（bot_user_id, 标题, 按钮文案）。
///
/// 规则：优先消息的 via bot（内联机器人发的消息，群组里也能用）；
/// 没有 via bot 时，只有机器人私聊的对方才能当 bot。拿不到 bot 返回 None，
/// 调用方必须给出可见错误（不把按钮当成普通 http 链接丢给浏览器）。
fn miniapp_web_app_button_target(
    message: &crate::store::models::MessageView,
    chats: &crate::store::chats::ChatStore,
    chat_id: i64,
    button_text: &str,
) -> Option<(i64, String, String)> {
    let button_text = button_text.to_owned();
    if message.via_bot_user_id > 0 {
        let title = if message.sender_id == message.via_bot_user_id {
            message.sender.clone()
        } else {
            String::new()
        };
        let title = if title.trim().is_empty() {
            "Mini App".to_owned()
        } else {
            title
        };
        return Some((message.via_bot_user_id, title, button_text));
    }
    let chat = chats.get(chat_id)?;
    if !matches!(
        chat.kind,
        crate::store::models::ChatKind::Bot | crate::store::models::ChatKind::Private
    ) {
        return None;
    }
    let bot_user_id = chat.user_id?;
    if bot_user_id <= 0 {
        return None;
    }
    let title = if chat.title.trim().is_empty() {
        "Mini App".to_owned()
    } else {
        chat.title.clone()
    };
    Some((bot_user_id, title, button_text))
}
/// 读系统剪贴板文本（web_app_read_text_from_clipboard）。
///
/// 只有 Windows 后端有 Mini App，所以这里只在 Windows 上真正读取；其它平台返回
/// None（页面会收到空结果，与「剪贴板为空」同义，不会悬挂）。
fn miniapp_clipboard_text() -> Option<String> {
    #[cfg(windows)]
    {
        windows_clipboard_text()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Windows 剪贴板读取（CF_UNICODETEXT = 13）。
///
/// 只用于 Mini App 的 web_app_read_text_from_clipboard；失败一律返回 None，
/// 不 panic、不弹错误框（页面把 None 当「剪贴板为空」）。
#[cfg(windows)]
fn windows_clipboard_text() -> Option<String> {
    use windows::Win32::Foundation::{HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
            return None;
        }
        if OpenClipboard(Some(HWND::default())).is_err() {
            return None;
        }
        let handle = GetClipboardData(CF_UNICODETEXT);
        let _ = CloseClipboard();
        let handle = handle.ok()?;
        let memory = HGLOBAL(handle.0);
        let ptr = GlobalLock(memory) as *const u16;
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
        let _ = GlobalUnlock(memory);
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }
}

/// 只显示 host：日志 / 提示里不打印完整 URL（可能带认证参数）。
fn miniapp_url_host(url: &str) -> String {
    crate::ui::pages::miniapp::url_host(url)
}

fn miniapp_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn miniapp_action_summary(action: &HostAction) -> String {
    match action {
        HostAction::Create { launch_id, url, .. } => {
            // 只打 host + initData 是否存在 / URL 长度：URL 里带认证 hash，不能整条写日志。
            format!(
                "Create launch={launch_id} host={} init_data={} len={}",
                miniapp_url_host(url),
                url.contains("tgWebAppData="),
                url.len()
            )
        }
        HostAction::Close { launch_id, reason } => format!("Close launch={launch_id} {reason:?}"),
        HostAction::Evaluate { launch_id, script } => {
            format!("Evaluate launch={launch_id} len={}", script.len())
        }
        HostAction::Tdlib { request } => format!(
            "Tdlib {}",
            request.get("@type").and_then(Value::as_str).unwrap_or("?")
        ),
        HostAction::OpenExternal { launch_id, url } => format!(
            "OpenExternal launch={launch_id} host={}",
            miniapp_url_host(url)
        ),
        HostAction::ConfirmClose { launch_id } => format!("ConfirmClose launch={launch_id}"),
        HostAction::ForwardToApp {
            launch_id, name, ..
        } => {
            format!("ForwardToApp launch={launch_id} {name}")
        }
        HostAction::Chrome(state) => {
            format!(
                "Chrome launch={} back={}",
                state.launch_id, state.back_button
            )
        }
    }
}

fn miniapp_event_summary(event: &HostEvent) -> String {
    match event {
        HostEvent::Created { launch_id } => format!("Created launch={launch_id}"),
        HostEvent::CreateFailed { launch_id, error } => {
            format!("CreateFailed launch={launch_id} {error}")
        }
        HostEvent::PageLoaded { launch_id, error } => {
            format!("PageLoaded launch={launch_id} error={}", error.is_some())
        }
        HostEvent::PageMessage { launch_id, raw } => {
            format!("PageMessage launch={launch_id} len={}", raw.len())
        }
        HostEvent::TitleChanged { launch_id, title } => {
            format!("TitleChanged launch={launch_id} title={title}")
        }
        HostEvent::NavigationChanged {
            launch_id,
            can_go_back,
        } => format!("NavigationChanged launch={launch_id} can_go_back={can_go_back}"),
        HostEvent::MainButtonPressed { launch_id } => {
            format!("MainButtonPressed launch={launch_id}")
        }
        HostEvent::SecondaryButtonPressed { launch_id } => {
            format!("SecondaryButtonPressed launch={launch_id}")
        }
        HostEvent::NavigationRequested { launch_id, url } => format!(
            "NavigationRequested launch={launch_id} host={}",
            miniapp_url_host(url)
        ),
        HostEvent::NavigationBlocked { launch_id, url } => format!(
            "NavigationBlocked launch={launch_id} host={}",
            miniapp_url_host(url)
        ),
        HostEvent::CloseRequested { launch_id } => format!("CloseRequested launch={launch_id}"),
        HostEvent::WindowClosed { launch_id } => format!("WindowClosed launch={launch_id}"),
        HostEvent::RenderProcessFailed { launch_id, reason } => {
            format!("RenderProcessFailed launch={launch_id} {reason}")
        }
    }
}

/// 读某会话的真实内容区尺寸（没有上报过就用兜底视口）。
fn viewport_of(ui: &MiniAppUi, launch_id: i64) -> Viewport {
    ui.viewport
        .get(&launch_id)
        .copied()
        .unwrap_or_else(initial_viewport)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_viewport_is_stable_and_expanded() {
        let viewport = initial_viewport();
        assert_eq!(viewport.width, 720);
        assert_eq!(viewport.height, 680);
        assert!(viewport.is_expanded);
        assert!(viewport.is_state_stable);
    }

    #[test]
    fn debug_url_requires_https() {
        assert!(debug_url_allowed("https://example.com"));
        assert!(debug_url_allowed("  https://example.com/x  "));
        assert!(!debug_url_allowed("http://example.com"));
        assert!(!debug_url_allowed("file:///C:/x.html"));
        assert!(!debug_url_allowed("https://"));
        assert!(!debug_url_allowed(""));
    }

    #[test]
    fn url_host_is_sanitized_for_logs() {
        assert_eq!(
            miniapp_url_host("https://app.example/big/path?token=secret"),
            "app.example"
        );
        assert_eq!(miniapp_url_host("not a url"), "（无效链接）");
    }

    // ── 支付 / 扫码 / 分享 / 内联查询 ─────────────────────────────

    /// 拉表单：必须是 getPaymentForm + inputInvoiceName{name: slug}（slug 就是 Mini App
    /// web_app_open_invoice 给的那个发票名，换成 inputInvoiceTelegram 会打错发票）。
    #[test]
    fn invoice_open_builds_get_payment_form_for_slug() {
        let request = miniapp_payment_request("mini-app-invoice", None, None);
        let value = request.value();
        assert_eq!(value["@type"], "getPaymentForm");
        assert_eq!(value["input_invoice"]["@type"], "inputInvoiceName");
        assert_eq!(value["input_invoice"]["name"], "mini-app-invoice");
        // 支付表单请求不能带 payment_form_id 之类的付款字段（那是 sendPaymentForm）。
        assert!(value.get("payment_form_id").is_none());
    }

    /// 付款：同一张发票 + 表单 id，order_info / shipping / tip 都按「桌面端不支持」留空。
    #[test]
    fn invoice_pay_builds_send_payment_form() {
        let request = miniapp_payment_request("mini-app-invoice", Some(42), None);
        let value = request.value();
        assert_eq!(value["@type"], "sendPaymentForm");
        assert_eq!(value["input_invoice"]["@type"], "inputInvoiceName");
        assert_eq!(value["input_invoice"]["name"], "mini-app-invoice");
        assert_eq!(value["payment_form_id"], 42);
        assert_eq!(value["order_info_id"], "");
        assert_eq!(value["shipping_option_id"], "");
        assert_eq!(value["tip_amount"], 0);
    }

    /// 普通发票从 saved_credentials 里取第一张已保存的卡；Stars 表单不需要凭据。
    #[test]
    fn saved_credentials_pick_the_first_saved_card() {
        let regular = serde_json::json!({
            "id": 9,
            "type": {
                "@type": "paymentFormTypeRegular",
                "saved_credentials": [
                    { "@type": "savedCredentials", "id": "card-1", "title": "Visa *4242" },
                    { "@type": "savedCredentials", "id": "card-2", "title": "MasterCard *1111" }
                ]
            }
        });
        let credentials =
            miniapp_saved_credentials(&regular, true).expect("有已保存的卡就必须带上凭据");
        let value = serde_json::to_value(&credentials).unwrap_or(Value::Null);
        assert_eq!(value["@type"], "inputCredentialsSaved");
        assert_eq!(value["saved_credentials_id"], "card-1");

        // 拒绝侧：没有已保存的卡 → None（调用方据此如实回 failed，不发注定被拒的请求）。
        let no_card = serde_json::json!({
            "id": 9,
            "type": { "@type": "paymentFormTypeRegular", "saved_credentials": [] }
        });
        assert!(miniapp_saved_credentials(&no_card, true).is_none());

        // Stars 表单不需要凭据：即使表单里没有 saved_credentials 也不该返回 None 阻断。
        let stars =
            serde_json::json!({ "type": { "@type": "paymentFormTypeStars", "star_count": 5 } });
        assert!(miniapp_saved_credentials(&stars, false).is_none());
    }

    /// 付款请求带凭据时必须有 credentials 字段；不带时整个字段缺席（Stars）。
    #[test]
    fn invoice_pay_carries_credentials_only_when_given() {
        let credentials = td::InputCredentials::inputCredentialsSaved {
            saved_credentials_id: "card-1".to_owned(),
        };
        let paid = miniapp_payment_request("slug", Some(7), Some(credentials));
        let paid_value = paid.value();
        assert_eq!(paid_value["credentials"]["@type"], "inputCredentialsSaved");
        assert_eq!(paid_value["credentials"]["saved_credentials_id"], "card-1");

        let bare = miniapp_payment_request("slug", Some(7), None);
        let bare_value = bare.value();
        assert!(
            bare_value.get("credentials").is_none(),
            "没有凭据时不能发一个 null credentials 的付款请求"
        );
    }

    /// 回执载荷：三种状态都带 slug（页面靠它区分是哪张发票结束），状态值只用 SDK 认的三个。
    #[test]
    fn invoice_closed_payload_carries_slug_and_status() {
        for status in ["paid", "cancelled", "failed"] {
            let payload = miniapp_invoice_closed_payload("abc", status);
            assert_eq!(payload["slug"], "abc");
            assert_eq!(payload["status"], status);
        }
    }

    /// Stars 表单按星数显示，不除以 100（法币最小单位才是分）。
    #[test]
    fn payment_summary_reads_stars_and_regular_price() {
        let stars = serde_json::json!({
            "id": 1,
            "type": { "@type": "paymentFormTypeStars", "star_count": 250 },
            "product_info": { "title": "示例" },
        });
        let (price, needs_details) = miniapp_payment_summary(&stars, "paymentFormTypeStars");
        assert!(price.contains("250"), "价格应含星数: {price}");
        assert!(!needs_details);

        let regular = serde_json::json!({
            "type": {
                "@type": "paymentFormTypeRegular",
                "invoice": {
                    "currency": "USD",
                    "price_parts": [
                        { "label": "商品", "amount": 500 },
                        { "label": "运费", "amount": 250 },
                    ],
                    "need_shipping_address": true,
                },
            },
        });
        let (price, needs_details) = miniapp_payment_summary(&regular, "paymentFormTypeRegular");
        // 500 + 250 分 = 7.50 美元（按分换算，不是按元）。
        assert!(price.contains("7.50"), "价格应按最小单位换算: {price}");
        // 需要收货地址：桌面端没有填写界面，必须如实标出来。
        assert!(needs_details);
    }

    /// chat_types：缺失 / 空数组 = 没指定（只在当前会话预填）；只认 SDK 的四种名字。
    #[test]
    fn inline_chat_types_parse_sdk_names() {
        let none = miniapp_inline_chat_types(&serde_json::json!({ "query": "x" }));
        assert!(!none.any());
        let empty = miniapp_inline_chat_types(&serde_json::json!({ "chat_types": [] }));
        assert!(!empty.any());
        let some = miniapp_inline_chat_types(&serde_json::json!({
            "chat_types": ["users", "groups", "unknown_kind"],
        }));
        assert!(some.any());
        assert!(some.users);
        assert!(some.groups);
        assert!(!some.bots);
        assert!(!some.channels);
    }

    /// 入口可见性（V1）：只有 chat_types 里的类型能被选中，收藏夹一律不进列表。
    #[test]
    fn inline_chat_types_filter_chat_kinds() {
        use crate::store::models::ChatKind;
        let users = miniapp_inline_chat_types(&serde_json::json!({ "chat_types": ["users"] }));
        assert!(users.allows(ChatKind::Private));
        assert!(users.allows(ChatKind::Secret));
        assert!(!users.allows(ChatKind::Group));
        assert!(!users.allows(ChatKind::Bot));
        assert!(!users.allows(ChatKind::Saved));

        let groups = miniapp_inline_chat_types(&serde_json::json!({
            "chat_types": ["groups", "channels", "bots"],
        }));
        assert!(groups.allows(ChatKind::Group));
        assert!(groups.allows(ChatKind::Channel));
        assert!(groups.allows(ChatKind::Bot));
        assert!(!groups.allows(ChatKind::Private));
        assert!(!groups.allows(ChatKind::Saved));
    }

    /// 预填文本：用户名带不带 @ 都能拼出合法的 @handle query。
    #[test]
    fn inline_text_normalizes_username() {
        assert_eq!(miniapp_inline_text("demo_bot", "cat"), "@demo_bot cat");
        assert_eq!(miniapp_inline_text("@demo_bot", "cat"), "@demo_bot cat");
        // 没有 query 时只留用户名 + 一个空格，光标停在后面等用户输入。
        assert_eq!(miniapp_inline_text("@demo_bot", "  "), "@demo_bot ");
    }
    // ── 入口接线：内联按钮 / 链接 / 按钮目标解析 ──────────────────

    fn miniapp_chat(
        id: i64,
        kind: crate::store::models::ChatKind,
        user_id: Option<i64>,
        title: &str,
    ) -> crate::store::models::ChatItem {
        crate::store::models::ChatItem {
            id,
            kind,
            user_id,
            title: title.to_owned(),
            ..Default::default()
        }
    }

    fn ready_backend(app: &mut App) {
        app.miniapp.backend = Some(crate::miniapp::BackendStatus {
            backend: crate::miniapp::Backend::WebView2,
            runtime_version: None,
            loader_present: true,
            reason: None,
        });
        app.miniapp.ensured = true;
    }

    fn link(username: &str, short_name: Option<&str>, extra: &str) -> PendingLink {
        PendingLink {
            username: username.to_owned(),
            start_parameter: String::new(),
            short_name: short_name.map(str::to_owned),
            chat_id: 0,
            bot_user_id: 0,
            title: String::new(),
            extra: extra.to_owned(),
            stage: LinkStage::Search,
        }
    }

    #[test]
    fn web_app_button_target_uses_via_bot_first() {
        let mut chats = crate::store::chats::ChatStore::new();
        chats.insert(miniapp_chat(
            7,
            crate::store::models::ChatKind::Bot,
            Some(42),
            "DemoBot",
        ));
        let mut message = crate::store::models::MessageView::default();
        message.via_bot_user_id = 99;
        message.sender_id = 99;
        message.sender = "Inline".to_owned();
        let (bot, title, text) =
            miniapp_web_app_button_target(&message, &chats, 7, "Play").unwrap();
        assert_eq!(bot, 99, "内联机器人优先于会话对方");
        assert_eq!(title, "Inline");
        assert_eq!(text, "Play");
    }

    #[test]
    fn web_app_button_target_falls_back_to_private_bot_chat() {
        let mut chats = crate::store::chats::ChatStore::new();
        chats.insert(miniapp_chat(
            7,
            crate::store::models::ChatKind::Bot,
            Some(42),
            "DemoBot",
        ));
        let message = crate::store::models::MessageView::default();
        let (bot, title, text) =
            miniapp_web_app_button_target(&message, &chats, 7, "Open").unwrap();
        assert_eq!(bot, 42);
        assert_eq!(title, "DemoBot");
        assert_eq!(text, "Open");
        // 群组里没有 via bot：无法确定 Web App 的提供者，必须返回 None（调用方 toast 错误）。
        chats.insert(miniapp_chat(
            8,
            crate::store::models::ChatKind::Group,
            None,
            "Group",
        ));
        assert!(miniapp_web_app_button_target(&message, &chats, 8, "Open").is_none());
    }

    #[test]
    fn link_entry_queues_search_public_chat_with_step_extra() {
        let mut app = App::new_headless();
        ready_backend(&mut app);
        app.selected_chat = Some(7);
        app.chats.insert(miniapp_chat(
            7,
            crate::store::models::ChatKind::Private,
            Some(42),
            "Walt",
        ));
        app.miniapp_open_link("@walt_bot", "startarg", Some("shop"));
        let entry = app
            .miniapp
            .links
            .values()
            .next()
            .expect("链接入口登记在飞请求");
        assert_eq!(entry.username, "walt_bot");
        assert_eq!(entry.start_parameter, "startarg");
        assert_eq!(entry.short_name.as_deref(), Some("shop"));
        assert_eq!(entry.chat_id, 7, "非秘密聊天的当前会话作为上下文");
        assert_eq!(entry.stage, LinkStage::Search);
        let snapshot = app.queue.snapshot();
        let pending = snapshot["pending"].as_array().cloned().unwrap_or_default();
        assert!(pending
            .iter()
            .any(|item| item["@type"] == "searchPublicChat"));
    }

    #[test]
    fn link_entry_skips_chat_context_for_secret_chat() {
        let mut app = App::new_headless();
        app.selected_chat = Some(9);
        app.chats.insert(miniapp_chat(
            9,
            crate::store::models::ChatKind::Secret,
            Some(42),
            "Secret",
        ));
        assert_eq!(app.miniapp_link_chat_id(), 0);
        app.selected_chat = Some(7);
        app.chats.insert(miniapp_chat(
            7,
            crate::store::models::ChatKind::Group,
            None,
            "Group",
        ));
        assert_eq!(app.miniapp_link_chat_id(), 7, "群组也可以作为打开上下文");
    }

    #[test]
    fn miniapp_routes_link_search_response_to_bot_step() {
        let mut app = App::new_headless();
        app.miniapp.links.insert(
            "miniapp:search:1:demo_bot".to_owned(),
            link("demo_bot", None, "miniapp:search:1:demo_bot"),
        );
        let update = serde_json::json!({
            "@type": "chat",
            "@extra": "miniapp:search:1:demo_bot",
            "id": 100,
            "title": "Demo",
            "type": { "@type": "chatTypePrivate", "user_id": 42 }
        });
        assert!(app.miniapp_handle_update(&update));
        let entry = app
            .miniapp
            .links
            .values()
            .find(|entry| entry.stage == LinkStage::Url)
            .expect("主 Mini App 链接应推进到取 URL 阶段");
        assert_eq!(entry.bot_user_id, 42);
        assert_eq!(entry.title, "Demo");
        assert_ne!(
            entry.extra, "miniapp:search:1:demo_bot",
            "每一步换新 @extra"
        );
        let snapshot = app.queue.snapshot();
        let pending = snapshot["pending"].as_array().cloned().unwrap_or_default();
        let request = pending
            .iter()
            .find(|item| item["@type"] == "getMainWebApp")
            .expect("主 Mini App 应发 getMainWebApp");
        assert_eq!(request["key"], entry.extra);

        let url_key = entry.extra.clone();
        // 最后一步：mainWebApp 回到入口，走完整安全策略 / 容量检查后进入启动阶段。
        ready_backend(&mut app);
        assert!(app.miniapp_handle_update(&serde_json::json!({
            "@type": "mainWebApp",
            "@extra": url_key,
            "url": { "url": "https://app.example/main", "require_same_origin": true },
            "mode": { "@type": "webAppOpenModeFullSize" }
        })));
        assert!(
            app.miniapp.links.is_empty(),
            "最后一步拿到 URL 后清理在飞状态"
        );
    }

    #[test]
    fn miniapp_routes_short_name_link_through_search_web_app() {
        let mut app = App::new_headless();
        app.miniapp.links.insert(
            "miniapp:search:2:demo_bot".to_owned(),
            link("demo_bot", Some("shop"), "miniapp:search:2:demo_bot"),
        );
        assert!(app.miniapp_handle_update(&serde_json::json!({
            "@type": "chat",
            "@extra": "miniapp:search:2:demo_bot",
            "id": 100,
            "title": "Demo",
            "type": { "@type": "chatTypePrivate", "user_id": 42 }
        })));
        let find_key = app
            .miniapp
            .links
            .iter()
            .find(|(_, entry)| entry.stage == LinkStage::FindApp)
            .map(|(key, _)| key.clone())
            .expect("进入 searchWebApp 阶段");
        assert_ne!(find_key, "miniapp:search:2:demo_bot", "每一步换新 @extra");
        let snapshot = app.queue.snapshot();
        let pending = snapshot["pending"].as_array().cloned().unwrap_or_default();
        assert!(pending.iter().any(|item| item["@type"] == "searchWebApp"));
        assert!(app.miniapp_handle_update(&serde_json::json!({
            "@type": "foundWebApp",
            "@extra": find_key,
            "web_app": { "title": "Shop", "short_name": "shop" },
            "request_write_access": false,
            "skip_confirmation": false
        })));
        let snapshot = app.queue.snapshot();
        let pending = snapshot["pending"].as_array().cloned().unwrap_or_default();
        let request = pending
            .iter()
            .find(|item| item["@type"] == "getWebAppLinkUrl")
            .expect("短名链接应发 getWebAppLinkUrl");
        let entry = app
            .miniapp
            .links
            .values()
            .find(|entry| entry.stage == LinkStage::Url)
            .expect("进入取 URL 阶段");
        assert_eq!(request["key"].as_str(), Some(entry.extra.as_str()));
        assert_eq!(entry.title, "Shop");

        // webAppUrl 回包 → request_open（webAppUrl 没有 launch_id，不参与 sendData 生命周期）。
        let url_key = entry.extra.clone();
        assert!(app.miniapp_handle_update(&serde_json::json!({
            "@type": "webAppUrl",
            "@extra": url_key,
            "url": "https://app.example/shop",
            "require_same_origin": false
        })));
        assert!(app.miniapp.links.is_empty(), "拿到 URL 后清理在飞状态");
    }

    #[test]
    fn miniapp_link_final_url_rejected_when_backend_unavailable() {
        let mut app = App::new_headless();
        app.miniapp.backend = Some(crate::miniapp::BackendStatus {
            backend: crate::miniapp::Backend::None,
            runtime_version: None,
            loader_present: false,
            reason: Some("没有可用的 WebView 后端".to_owned()),
        });
        app.miniapp.ensured = true;
        app.miniapp_open_link("demo_bot", "", None);
        assert!(
            app.miniapp.links.is_empty(),
            "后端不可用时入口必须直接拒绝，不登记在飞请求也不发 TDLib 请求"
        );
        assert!(app.queue.snapshot()["pending"]
            .as_array()
            .map(Vec::is_empty)
            .unwrap_or(true));
    }

    #[test]
    fn miniapp_link_rejects_empty_username() {
        let mut app = App::new_headless();
        ready_backend(&mut app);
        for name in ["", "  ", "@"] {
            app.miniapp_open_link(name, "", None);
        }
        assert!(app.miniapp.links.is_empty());
        assert!(app.queue.snapshot()["pending"]
            .as_array()
            .map(Vec::is_empty)
            .unwrap_or(true));
    }

    #[test]
    fn miniapp_link_failure_is_reported_and_cleared() {
        let mut app = App::new_headless();
        app.miniapp.links.insert(
            "miniapp:search:4:ghost".to_owned(),
            link("ghost", None, "miniapp:search:4:ghost"),
        );
        assert!(app.miniapp_handle_update(&serde_json::json!({
            "@type": "error",
            "@extra": "miniapp:search:4:ghost",
            "code": 400,
            "message": "Username not found"
        })));
        assert!(app.miniapp.links.is_empty(), "失败后必须清理在飞状态");
        assert!(app.queue.snapshot()["pending"]
            .as_array()
            .map(Vec::is_empty)
            .unwrap_or(true));
    }

    #[test]
    fn miniapp_web_app_button_without_chat_sends_nothing() {
        let mut app = App::new_headless();
        ready_backend(&mut app);
        app.miniapp_open_web_app_button(1, "Play", "https://app.example/");
        assert!(
            app.miniapp.pending.is_empty(),
            "没有会话上下文时不发 openWebApp"
        );
        let snapshot = app.queue.snapshot();
        assert!(snapshot["pending"]
            .as_array()
            .map(Vec::is_empty)
            .unwrap_or(true));
    }

    #[test]
    fn message_view_parses_via_bot_user_id() {
        let view = crate::store::models::message_from_json(
            &serde_json::json!({
                "id": 5,
                "via_bot_user_id": "99",
                "content": { "@type": "messageText", "text": { "@type": "formattedText", "text": "hi" } }
            }),
            &std::collections::HashMap::new(),
        );
        assert_eq!(view.via_bot_user_id, 99);
    }

    #[test]
    fn action_and_event_summaries_do_not_leak_query() {
        let action = HostAction::OpenExternal {
            launch_id: 1,
            url: "https://example.com/x?secret=1".to_owned(),
        };
        let summary = miniapp_action_summary(&action);
        assert!(summary.contains("example.com"));
        assert!(!summary.contains("secret"));

        let event = HostEvent::NavigationRequested {
            launch_id: 1,
            url: "https://example.com/x?secret=1".to_owned(),
        };
        let summary = miniapp_event_summary(&event);
        assert!(summary.contains("example.com"));
        assert!(!summary.contains("secret"));
    }
}
