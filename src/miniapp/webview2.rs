//! Windows WebView2 后端：**挂在 egui viewport 窗口里的子窗口**。
//!
//! 架构：egui 画外壳，WebView2 只装网页内容。
//!
//! 1. App 在主线程用 egui 的 deferred/immediate viewport 开一个无边框窗口，用 egui 画
//!    40pt 标题栏与底栏（和主窗口同一套主题、字体、控件）；
//! 2. App 把这个 viewport 的 HWND 交给本模块，本模块在 worker 线程上建一个
//!    \`WS_CHILD\` 子窗口（父窗口是那个 viewport），WebView2 控制器挂在这个子窗口上；
//! 3. App 每帧按 egui 布局算出内容区矩形（物理像素）下发 \`set_bounds\`，子窗口与控制器
//!    跟着走；标题栏 / 底栏 / 配色全部由 egui 负责，这里不再画任何像素。
//!
//! 为什么 WebView2 还在 worker 线程：WebView2 的 COM 对象有线程亲和性，而且
//! \`CreateCoreWebView2Controller\` 在 egui 帧回调里同步创建会稳定返回 \`E_ABORT\`。
//! worker 线程自己跑消息泵 + 官方 \`wait_for_async_operation\`，窗口 / 控制器都在这一条线程上，
//! 只有「父窗口属于主线程」这一点是跨线程的（Win32 允许，子窗口消息仍归自己的线程）。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    take_pwstr, AddScriptToExecuteOnDocumentCreatedCompletedHandler,
    CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, DocumentTitleChangedEventHandler,
    ExecuteScriptCompletedHandler, NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, ProcessFailedEventHandler, WebMessageReceivedEventHandler,
    WindowCloseRequestedEventHandler,
};
use windows::core::{w, Interface, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{InvalidateRect, HBRUSH};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::miniapp::platform::{BackendStatus, HostEvent, WebViewCreate, WebViewHost, WindowRect};
use crate::miniapp::policy::{classify_navigation, MiniAppUrl, Navigation};

/// 线程唤醒消息（PostThreadMessage）。
const WM_APP_WAKE: u32 = 0x8000 + 0x1;
/// 子窗口类名（每个进程注册一次）。
const CHILD_CLASS: PCWSTR = w!("tdeeeg-miniapp-webview");

/// 主线程发给 worker 的命令。
enum Command {
    Create { job: CreateJob },
    SetBounds { launch_id: i64, bounds: WindowRect },
    Navigate { launch_id: i64, url: String },
    Evaluate { launch_id: i64, script: String },
    Close { launch_id: i64 },
    Shutdown,
}

/// 一次待创建的 WebView2（父窗口 + 内容区矩形由 App 的 egui 布局给出）。
#[derive(Clone)]
struct CreateJob {
    /// \`CreateCoreWebView2Controller\` 重试次数（E_ABORT 时下一轮消息泵再试）。
    attempts: u8,
    launch_id: i64,
    url: String,
    bridge_script: &'static str,
    /// 父窗口 HWND（egui viewport 的窗口，属于主线程）。
    parent: isize,
    /// 内容区（相对父窗口客户区，物理像素）。
    bounds: WindowRect,
}

/// 一个存活会话的运行时状态。
struct LiveWindow {
    hwnd: HWND,
    launch_id: i64,
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
    /// 正在按主线程命令销毁（区分「App 关窗」和「父窗口被销毁」）。
    closing: bool,
}

/// worker 线程状态。
struct Worker {
    events: Sender<HostEvent>,
    commands: Receiver<Command>,
    env: Option<ICoreWebView2Environment>,
    env_error: Option<String>,
    data_dir: PathBuf,
    windows: Vec<LiveWindow>,
    /// 等下一次消息泵迭代再建控制器（不能在 WebView2 环境回调里重入创建控制器，
    /// 否则 CreateCoreWebView2Controller 会返回 E_ABORT）。
    ready: VecDeque<CreateJob>,
}

thread_local! {
    static WORKER: RefCell<Option<Rc<RefCell<Worker>>>> = const { RefCell::new(None) };
}

fn worker_state() -> Option<Rc<RefCell<Worker>>> {
    WORKER.with(|slot| slot.borrow().clone())
}

/// Windows WebView2 宿主（子窗口模式）：内容区交给 WebView2，外壳由 egui 画。
pub struct WebView2Host {
    status: BackendStatus,
    data_dir: PathBuf,
    events: Option<Receiver<HostEvent>>,
    commands: Option<Sender<Command>>,
    thread_id: u32,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl WebView2Host {
    /// 用 user data 目录创建宿主；不可用时 create() 返回原因。
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            status: BackendStatus::detect(),
            data_dir,
            events: None,
            commands: None,
            thread_id: 0,
            thread: None,
        }
    }

    /// 注入探测结果（测试用）。
    pub fn with_status(data_dir: PathBuf, status: BackendStatus) -> Self {
        Self {
            status,
            data_dir,
            events: None,
            commands: None,
            thread_id: 0,
            thread: None,
        }
    }

    fn ensure_runtime(&mut self) -> Result<(), String> {
        if let Some(thread) = &self.thread {
            if !thread.is_finished() {
                return Ok(());
            }
        }
        let (event_tx, event_rx) = mpsc::channel();
        let (command_tx, command_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<u32, String>>();
        let data_dir = self.data_dir.clone();
        let handle = std::thread::Builder::new()
            .name("tdeeeg-miniapp".to_owned())
            .spawn(move || worker_main(event_tx, command_rx, data_dir, ready_tx))
            .map_err(|error| format!("启动 Mini App 线程失败：{error}"))?;
        let thread_id = match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(thread_id)) => thread_id,
            Ok(Err(error)) => return Err(error),
            Err(_) => return Err("Mini App 线程启动超时".to_owned()),
        };
        self.events = Some(event_rx);
        self.commands = Some(command_tx);
        self.thread_id = thread_id;
        self.thread = Some(handle);
        Ok(())
    }

    fn send_command(&self, command: Command) -> Result<(), String> {
        let Some(commands) = self.commands.as_ref() else {
            return Err("Mini App 线程尚未启动".to_owned());
        };
        commands
            .send(command)
            .map_err(|_| "Mini App 线程已退出".to_owned())?;
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_APP_WAKE, WPARAM(0), LPARAM(0)) };
        Ok(())
    }
}

impl WebViewHost for WebView2Host {
    fn backend(&self) -> BackendStatus {
        self.status.clone()
    }

    fn create(&mut self, create: &WebViewCreate) -> Result<(), String> {
        if !self.status.available() {
            return Err(self.status.reason_zh());
        }
        MiniAppUrl::parse(&create.url).map_err(|error| error.reason_zh().to_owned())?;
        self.ensure_runtime()?;
        let job = CreateJob {
            attempts: 0,
            launch_id: create.launch_id,
            url: create.url.clone(),
            bridge_script: create.bridge_script,
            parent: create.parent_hwnd,
            bounds: create.bounds,
        };
        // 异步语义：命令入队即返回，窗口 / 控制器成功或失败通过 HostEvent::Created /
        // CreateFailed 回报（首次起 WebView2 环境要几秒，不能阻塞 egui 帧）。
        self.send_command(Command::Create { job })
    }

    fn set_bounds(&mut self, launch_id: i64, bounds: WindowRect) -> Result<(), String> {
        self.send_command(Command::SetBounds { launch_id, bounds })
    }

    fn evaluate(&mut self, launch_id: i64, script: &str) -> Result<(), String> {
        self.send_command(Command::Evaluate {
            launch_id,
            script: script.to_owned(),
        })
    }

    fn navigate(&mut self, launch_id: i64, url: &str) -> Result<(), String> {
        self.send_command(Command::Navigate {
            launch_id,
            url: url.to_owned(),
        })
    }

    fn close(&mut self, launch_id: i64) {
        let _ = self.send_command(Command::Close { launch_id });
    }

    fn poll_events(&mut self) -> Vec<HostEvent> {
        let Some(events) = self.events.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        while let Ok(event) = events.try_recv() {
            out.push(event);
        }
        out
    }
}

impl Drop for WebView2Host {
    fn drop(&mut self) {
        let _ = self.send_command(Command::Shutdown);
        // 不 join：worker 收到 Shutdown 后会销毁子窗口并退出；进程退出时由系统回收。
    }
}

/// worker 线程入口：CoInitialize(STA) + 注册子窗口类 + 消息泵。
fn worker_main(
    events: Sender<HostEvent>,
    commands: Receiver<Command>,
    data_dir: PathBuf,
    ready: Sender<Result<u32, String>>,
) {
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if com.is_err() {
        let _ = ready.send(Err(format!("Mini App 线程 COM 初始化失败：{com:?}")));
        return;
    }
    let worker = Rc::new(RefCell::new(Worker {
        events,
        commands,
        env: None,
        env_error: None,
        data_dir,
        windows: Vec::new(),
        ready: VecDeque::new(),
    }));
    WORKER.with(|slot| *slot.borrow_mut() = Some(worker.clone()));
    register_child_class();
    // 先主动创建线程消息队列再告诉主线程 tid，否则 PostThreadMessageW 可能打在
    // 「还没有消息队列」的线程上失败（本机踩过 create 超时）。
    let mut warm: MSG = unsafe { std::mem::zeroed() };
    let _ = unsafe { PeekMessageW(&mut warm, None, 0, 0, PM_NOREMOVE) };
    // 20ms 线程定时器：让消息泵周期性醒来处理命令队列。
    let _ = unsafe { SetTimer(None, 0, 20, None) };
    let thread_id = unsafe { GetCurrentThreadId() };
    trace(&format!("worker 就绪 tid={thread_id}"));
    let _ = ready.send(Ok(thread_id));

    trace("进入消息泵");
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        let result = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if result.0 <= 0 {
            break;
        }
        if msg.message == WM_APP_WAKE || msg.message == WM_TIMER {
            drain_commands(&worker);
            continue;
        }
        let _ = unsafe { TranslateMessage(&msg) };
        unsafe { DispatchMessageW(&msg) };
    }
    WORKER.with(|slot| *slot.borrow_mut() = None);
}

/// 处理排队的命令（先取出再执行，避免持有 RefCell 借用时触发回调重入）。
fn drain_commands(worker: &Rc<RefCell<Worker>>) {
    let ready: Vec<CreateJob> = {
        let mut state = worker.borrow_mut();
        state.ready.drain(..).collect()
    };
    for job in ready {
        start_controller(worker, &job);
    }
    let commands: Vec<Command> = {
        let state = worker.borrow();
        state.commands.try_iter().collect()
    };
    for command in commands {
        handle_command(worker, command);
    }
}

fn handle_command(worker: &Rc<RefCell<Worker>>, command: Command) {
    match command {
        Command::Create { job } => {
            let launch_id = job.launch_id;
            trace(&format!("收到 Create 命令 launch={launch_id}"));
            // 顺序：先建 WebView2 环境（wait_for_async_operation 会泵消息，首次起浏览器
            // 需要几秒），再建子窗口 + 控制器，全部成功后才报 Created。
            let outcome = ensure_environment_sync(worker)
                .and_then(|()| create_child_window(worker, job.clone()))
                .and_then(|()| create_controller_sync(worker, &job));
            if let Err(error) = outcome {
                send_event(worker, HostEvent::CreateFailed { launch_id, error });
            }
        }
        Command::SetBounds { launch_id, bounds } => {
            let Some(hwnd) = window_hwnd(worker, launch_id) else {
                return;
            };
            // 子窗口铺满内容区（物理像素，相对父窗口客户区）。
            let _ = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    bounds.x,
                    bounds.y,
                    bounds.width.max(0),
                    bounds.height.max(0),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            resize_controller(worker, launch_id);
        }
        Command::Navigate { launch_id, url } => {
            with_webview(worker, launch_id, |webview| {
                let _ = unsafe { webview.Navigate(&HSTRING::from(url.as_str())) };
            });
        }
        Command::Evaluate { launch_id, script } => {
            let handler = ExecuteScriptCompletedHandler::create(Box::new(|_hr, _result| Ok(())));
            with_webview(worker, launch_id, |webview| {
                let _ = unsafe { webview.ExecuteScript(&HSTRING::from(script.as_str()), &handler) };
            });
        }
        Command::Close { launch_id } => {
            let (hwnd, controller) = {
                let mut state = worker.borrow_mut();
                let Some(index) = state
                    .windows
                    .iter()
                    .position(|window| window.launch_id == launch_id)
                else {
                    return;
                };
                state.windows[index].closing = true;
                (
                    state.windows[index].hwnd,
                    state.windows[index].controller.clone(),
                )
            };
            if let Some(controller) = controller {
                let _ = unsafe { controller.Close() };
            }
            if !hwnd.is_invalid() {
                let _ = unsafe { DestroyWindow(hwnd) };
            }
        }
        Command::Shutdown => {
            let windows: Vec<(HWND, Option<ICoreWebView2Controller>)> = {
                let mut state = worker.borrow_mut();
                for window in state.windows.iter_mut() {
                    window.closing = true;
                }
                state
                    .windows
                    .iter()
                    .map(|window| (window.hwnd, window.controller.clone()))
                    .collect()
            };
            for (hwnd, controller) in windows {
                if let Some(controller) = controller {
                    let _ = unsafe { controller.Close() };
                }
                if !hwnd.is_invalid() {
                    let _ = unsafe { DestroyWindow(hwnd) };
                }
            }
            unsafe { PostQuitMessage(0) }
        }
    }
}

/// 后端线程日志（TD_MINIAPP_TRACE=1 时打到 stderr，截图验收取证用）。
fn trace(message: &str) {
    if std::env::var_os("TD_MINIAPP_TRACE").is_some() {
        eprintln!("[miniapp][win] {message}");
    }
}

fn send_event(worker: &Rc<RefCell<Worker>>, event: HostEvent) {
    let events = worker.borrow().events.clone();
    let _ = events.send(event);
}

fn window_hwnd(worker: &Rc<RefCell<Worker>>, launch_id: i64) -> Option<HWND> {
    let state = worker.borrow();
    state
        .windows
        .iter()
        .find(|window| window.launch_id == launch_id)
        .map(|window| window.hwnd)
}

fn with_webview(worker: &Rc<RefCell<Worker>>, launch_id: i64, action: impl FnOnce(&ICoreWebView2)) {
    let state = worker.borrow();
    let Some(window) = state
        .windows
        .iter()
        .find(|window| window.launch_id == launch_id)
    else {
        return;
    };
    if let Some(webview) = window.webview.as_ref() {
        action(webview);
    }
}

/// 子窗口过程：只需要响应 WM_SIZE（同步控制器尺寸）与 WM_ERASEBKGND（别闪白）。
unsafe extern "system" fn child_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            if let Some(worker) = worker_state() {
                let launch_id = {
                    let state = worker.borrow();
                    state
                        .windows
                        .iter()
                        .find(|window| window.hwnd == hwnd)
                        .map(|window| window.launch_id)
                };
                if let Some(launch_id) = launch_id {
                    resize_controller(&worker, launch_id);
                }
            }
            LRESULT(0)
        }
        // 子窗口本身不画像素：内容由 WebView2 的子 HWND 填充，这里直接吞掉重绘。
        WM_PAINT => LRESULT(0),
        WM_DESTROY => {
            // 父窗口（egui viewport）被直接销毁时，子窗口跟着没：通知 App 收会话。
            if let Some(worker) = worker_state() {
                let (launch_id, closing) = {
                    let mut state = worker.borrow_mut();
                    match state.windows.iter().position(|window| window.hwnd == hwnd) {
                        Some(index) => {
                            let window = state.windows.remove(index);
                            (Some(window.launch_id), window.closing)
                        }
                        None => (None, true),
                    }
                };
                if let (Some(launch_id), false) = (launch_id, closing) {
                    send_event(&worker, HostEvent::WindowClosed { launch_id });
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// 注册子窗口类（进程内一次）。
fn register_child_class() {
    static REGISTERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if REGISTERED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let Ok(hinstance) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(child_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: HINSTANCE(hinstance.0),
        hIcon: HICON::default(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        hbrBackground: HBRUSH::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: CHILD_CLASS,
        hIconSm: HICON::default(),
    };
    unsafe {
        RegisterClassExW(&class);
    }
}

unsafe impl Send for WebView2Host {}

/// 在父窗口（egui viewport）里建内容区子窗口。
fn create_child_window(worker: &Rc<RefCell<Worker>>, job: CreateJob) -> Result<(), String> {
    trace("开始建子窗口");
    let hinstance = unsafe { GetModuleHandleW(None) }
        .map_err(|error| format!("取主程序模块句柄失败：{error}"))?;
    let parent = HWND(job.parent as *mut core::ffi::c_void);
    if parent.is_invalid() {
        return Err("Mini App 父窗口无效（egui viewport 还没就绪）".to_owned());
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOPARENTNOTIFY,
            CHILD_CLASS,
            &HSTRING::from("tdeeeg-miniapp-content"),
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN,
            job.bounds.x,
            job.bounds.y,
            job.bounds.width.max(0),
            job.bounds.height.max(0),
            Some(parent),
            None,
            Some(HINSTANCE(hinstance.0)),
            None,
        )
    }
    .map_err(|error| format!("创建 Mini App 内容子窗口失败：{error}"))?;
    {
        let mut state = worker.borrow_mut();
        state.windows.push(LiveWindow {
            hwnd,
            launch_id: job.launch_id,
            controller: None,
            webview: None,
            closing: false,
        });
    }
    trace(&format!(
        "子窗口已创建 launch={} hwnd=0x{:X} parent=0x{:X}",
        job.launch_id, hwnd.0 as isize, job.parent
    ));
    Ok(())
}

/// 建 WebView2 环境（同步等待；worker 线程自己的消息泵里跑，不会和 egui 抢线程）。
fn ensure_environment_sync(worker: &Rc<RefCell<Worker>>) -> Result<(), String> {
    if worker.borrow().env.is_some() {
        return Ok(());
    }
    if let Some(error) = worker.borrow().env_error.clone() {
        return Err(error);
    }
    let data_dir = worker.borrow().data_dir.clone();
    let user_data = HSTRING::from(
        std::path::Path::new(&data_dir)
            .to_string_lossy()
            .to_string(),
    );
    let options: ICoreWebView2EnvironmentOptions = CoreWebView2EnvironmentOptions::default().into();
    let env_out: Rc<RefCell<Option<ICoreWebView2Environment>>> = Rc::new(RefCell::new(None));
    let env_slot = env_out.clone();
    let result = CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| {
            unsafe {
                CreateCoreWebView2EnvironmentWithOptions(
                    PCWSTR::null(),
                    &user_data,
                    &options,
                    &handler,
                )
            }
            .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |hr, env| {
            hr?;
            *env_slot.borrow_mut() = env;
            Ok(())
        }),
    );
    match result {
        Ok(()) => {
            let env = env_out.borrow_mut().take();
            let Some(env) = env else {
                return Err("创建 WebView2 环境失败：COM 未返回环境对象".to_owned());
            };
            worker.borrow_mut().env = Some(env);
            trace("WebView2 环境就绪");
            Ok(())
        }
        Err(error) => {
            let message = format!("创建 WebView2 环境失败：{error}");
            worker.borrow_mut().env_error = Some(message.clone());
            Err(message)
        }
    }
}

fn create_controller_sync(worker: &Rc<RefCell<Worker>>, job: &CreateJob) -> Result<(), String> {
    let env = worker
        .borrow()
        .env
        .clone()
        .ok_or_else(|| "WebView2 环境未就绪".to_owned())?;
    let hwnd =
        window_hwnd(worker, job.launch_id).ok_or_else(|| "Mini App 子窗口已被销毁".to_owned())?;
    trace(&format!("创建控制器 launch={}", job.launch_id));
    let controller_out: Rc<RefCell<Option<ICoreWebView2Controller>>> = Rc::new(RefCell::new(None));
    let controller_slot = controller_out.clone();
    let result = CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| {
            unsafe { env.CreateCoreWebView2Controller(hwnd, &handler) }
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |hr, controller| {
            hr?;
            *controller_slot.borrow_mut() = controller;
            Ok(())
        }),
    );
    match result {
        Ok(()) => match controller_out.borrow_mut().take() {
            Some(controller) => {
                attach_controller(worker, job, hwnd, controller);
                Ok(())
            }
            None => Err("创建 WebView2 控制器失败：COM 未返回控制器对象".to_owned()),
        },
        Err(error) => Err(format!("创建 WebView2 控制器失败：{error}")),
    }
}

/// 给某个子窗口创建 WebView2 控制器（异步；完成回调在 worker 消息泵里跑）。
fn start_controller(worker: &Rc<RefCell<Worker>>, job: &CreateJob) {
    let (Some(env), Some(hwnd)) = (
        worker.borrow().env.clone(),
        window_hwnd(worker, job.launch_id),
    ) else {
        return;
    };
    let worker_for_callback = worker.clone();
    let job = job.clone();
    let launch_id = job.launch_id;
    trace(&format!("创建控制器 launch={launch_id}"));
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
        move |hr: windows::core::Result<()>, controller: Option<ICoreWebView2Controller>| {
            match (hr, controller) {
                (Ok(()), Some(controller)) => {
                    attach_controller(&worker_for_callback, &job, hwnd, controller);
                }
                (Err(error), _) => {
                    trace(&format!("创建控制器失败 attempt={} {error}", job.attempts));
                    if job.attempts < 4 {
                        // E_ABORT / 忙：下一轮消息泵再试（环境刚就绪时的竞态）。
                        let mut retry = job.clone();
                        retry.attempts += 1;
                        std::thread::sleep(Duration::from_millis(150));
                        {
                            let mut state = worker_for_callback.borrow_mut();
                            state.ready.push_back(retry);
                        }
                        let thread_id = unsafe { GetCurrentThreadId() };
                        let _ = unsafe {
                            PostThreadMessageW(thread_id, WM_APP_WAKE, WPARAM(0), LPARAM(0))
                        };
                    } else {
                        send_event(
                            &worker_for_callback,
                            HostEvent::CreateFailed {
                                launch_id,
                                error: format!("创建 WebView2 控制器失败：{error}"),
                            },
                        );
                    }
                }
                (Ok(()), None) => {
                    send_event(
                        &worker_for_callback,
                        HostEvent::CreateFailed {
                            launch_id,
                            error: "创建 WebView2 控制器失败：COM 未返回控制器对象".to_owned(),
                        },
                    );
                }
            }
            Ok(())
        },
    ));
    if let Err(error) = unsafe { env.CreateCoreWebView2Controller(hwnd, &handler) } {
        send_event(
            worker,
            HostEvent::CreateFailed {
                launch_id,
                error: format!("创建 WebView2 控制器失败：{error}"),
            },
        );
    }
}

/// 控制器就绪：设尺寸 / 可见 / 事件回调 / 注入桥脚本 / 导航。
fn attach_controller(
    worker: &Rc<RefCell<Worker>>,
    job: &CreateJob,
    _hwnd: HWND,
    controller: ICoreWebView2Controller,
) {
    let launch_id = job.launch_id;
    let webview = match unsafe { controller.CoreWebView2() } {
        Ok(webview) => webview,
        Err(error) => {
            send_event(
                worker,
                HostEvent::CreateFailed {
                    launch_id,
                    error: format!("创建 WebView2 页面失败：{error}"),
                },
            );
            let _ = unsafe { controller.Close() };
            return;
        }
    };
    let events = worker.borrow().events.clone();
    {
        let mut state = worker.borrow_mut();
        if let Some(window) = state
            .windows
            .iter_mut()
            .find(|window| window.launch_id == launch_id)
        {
            window.controller = Some(controller.clone());
            window.webview = Some(webview.clone());
        }
    }
    if let Ok(controller3) = controller.cast::<ICoreWebView2Controller3>() {
        unsafe {
            let _ = controller3.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS);
            let _ = controller3.SetShouldDetectMonitorScaleChanges(true);
        }
    }
    resize_controller(worker, launch_id);
    let _ = unsafe { controller.SetIsVisible(true) };

    // 导航策略：同源放行 / https 公网转宿主确认 / 其余拦截。
    {
        let events = events.clone();
        let origin = MiniAppUrl::parse(&job.url).map(|url| url.origin()).ok();
        let handler = NavigationStartingEventHandler::create(Box::new(move |_webview, args| {
            let Some(args) = args else {
                return Ok(());
            };
            let mut raw = PWSTR::null();
            unsafe { args.Uri(&mut raw) }?;
            let url = take_pwstr(raw);
            let Some(origin) = origin.as_ref() else {
                let _ = unsafe { args.SetCancel(true) };
                return Ok(());
            };
            match classify_navigation(origin, &url) {
                Navigation::Allow => {}
                Navigation::External { url } => {
                    let _ = unsafe { args.SetCancel(true) };
                    let _ = events.send(HostEvent::NavigationRequested { launch_id, url });
                }
                Navigation::Block(_) => {
                    let _ = unsafe { args.SetCancel(true) };
                    let _ = events.send(HostEvent::NavigationBlocked { launch_id, url });
                }
            }
            Ok(())
        }));
        let mut token = 0i64;
        let _ = unsafe { webview.add_NavigationStarting(&handler, &mut token) };
    }

    // 导航完成：页面加载 + 返回按钮显隐（导航历史）。
    {
        let events = events.clone();
        let webview_for_history = webview.clone();
        let handler = NavigationCompletedEventHandler::create(Box::new(move |_webview, args| {
            let success = args
                .as_ref()
                .map(|args| {
                    let mut ok = BOOL(0);
                    let _ = unsafe { args.IsSuccess(&mut ok) };
                    ok.as_bool()
                })
                .unwrap_or(false);
            let mut can_go_back = BOOL(0);
            let _ = unsafe { webview_for_history.CanGoBack(&mut can_go_back) };
            let _ = events.send(HostEvent::PageLoaded {
                launch_id,
                error: if success {
                    None
                } else {
                    Some("Mini App 页面加载失败".to_owned())
                },
            });
            let _ = events.send(HostEvent::NavigationChanged {
                launch_id,
                can_go_back: can_go_back.as_bool(),
            });
            Ok(())
        }));
        let mut token = 0i64;
        let _ = unsafe { webview.add_NavigationCompleted(&handler, &mut token) };
    }

    // 页面 -> 宿主消息（SDK 桥）。
    {
        let events = events.clone();
        let handler = WebMessageReceivedEventHandler::create(Box::new(move |_webview, args| {
            let Some(args) = args else {
                return Ok(());
            };
            let mut raw = PWSTR::null();
            let message = match unsafe { args.TryGetWebMessageAsString(&mut raw) } {
                Ok(()) => take_pwstr(raw),
                Err(_) => {
                    let mut raw = PWSTR::null();
                    match unsafe { args.WebMessageAsJson(&mut raw) } {
                        Ok(()) => take_pwstr(raw),
                        Err(_) => String::new(),
                    }
                }
            };
            if !message.is_empty() {
                let _ = events.send(HostEvent::PageMessage {
                    launch_id,
                    raw: message,
                });
            }
            Ok(())
        }));
        let mut token = 0i64;
        let _ = unsafe { webview.add_WebMessageReceived(&handler, &mut token) };
    }

    // 文档标题变化：egui 标题栏可跟随（App 决定怎么用）。
    {
        let events = events.clone();
        let handler = DocumentTitleChangedEventHandler::create(Box::new(move |webview, _args| {
            let Some(webview) = webview else {
                return Ok(());
            };
            let mut raw = PWSTR::null();
            if unsafe { webview.DocumentTitle(&mut raw) }.is_ok() {
                let title = take_pwstr(raw);
                if !title.trim().is_empty() {
                    let _ = events.send(HostEvent::TitleChanged { launch_id, title });
                }
            }
            Ok(())
        }));
        let mut token = 0i64;
        let _ = unsafe { webview.add_DocumentTitleChanged(&handler, &mut token) };
    }

    // window.open / 新窗口：不开新窗口，交给宿主确认后走系统浏览器。
    {
        let events = events.clone();
        let handler = NewWindowRequestedEventHandler::create(Box::new(move |_webview, args| {
            let Some(args) = args else {
                return Ok(());
            };
            let mut raw = PWSTR::null();
            unsafe { args.Uri(&mut raw) }?;
            let url = take_pwstr(raw);
            let _ = unsafe { args.SetHandled(true) };
            if !url.is_empty() {
                let _ = events.send(HostEvent::NavigationRequested { launch_id, url });
            }
            Ok(())
        }));
        let mut token = 0i64;
        let _ = unsafe { webview.add_NewWindowRequested(&handler, &mut token) };
    }

    // 页面自己 window.close()。
    {
        let events = events.clone();
        let handler = WindowCloseRequestedEventHandler::create(Box::new(move |_webview, _args| {
            let _ = events.send(HostEvent::CloseRequested { launch_id });
            Ok(())
        }));
        let mut token = 0i64;
        let _ = unsafe { webview.add_WindowCloseRequested(&handler, &mut token) };
    }

    // 渲染进程崩溃：交给主线程提示并收窗。
    {
        let events = events.clone();
        let handler = ProcessFailedEventHandler::create(Box::new(move |_webview, args| {
            let kind = args
                .as_ref()
                .map(|args| {
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(0);
                    let _ = unsafe { args.ProcessFailedKind(&mut kind) };
                    format!("{kind:?}")
                })
                .unwrap_or_else(|| "unknown".to_owned());
            let _ = events.send(HostEvent::RenderProcessFailed {
                launch_id,
                reason: format!("WebView2 渲染进程异常：{kind}"),
            });
            Ok(())
        }));
        let mut token = 0i64;
        let _ = unsafe { webview.add_ProcessFailed(&handler, &mut token) };
    }

    // 注入桥脚本：脚本挂载成功后再导航（保证注入先于页面脚本）。
    {
        let script = HSTRING::from(job.bridge_script);
        let url = HSTRING::from(job.url.as_str());
        let webview_for_nav = webview.clone();
        let events = events.clone();
        let handler = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
            move |hr: windows::core::Result<()>, _script_id: String| {
                match hr {
                    Ok(()) => {
                        let _ = unsafe { webview_for_nav.Navigate(&url) };
                        let _ = events.send(HostEvent::Created { launch_id });
                    }
                    Err(error) => {
                        let _ = events.send(HostEvent::CreateFailed {
                            launch_id,
                            error: format!("注入 Mini App SDK 桥失败：{error}"),
                        });
                    }
                }
                Ok(())
            },
        ));
        if let Err(error) =
            unsafe { webview.AddScriptToExecuteOnDocumentCreated(&script, &handler) }
        {
            send_event(
                worker,
                HostEvent::CreateFailed {
                    launch_id,
                    error: format!("注入 Mini App SDK 桥失败：{error}"),
                },
            );
        }
    }
}

/// 控制器跟随子窗口客户区（物理像素，左上角 0,0）。
fn resize_controller(worker: &Rc<RefCell<Worker>>, launch_id: i64) {
    let state = worker.borrow();
    let Some(window) = state
        .windows
        .iter()
        .find(|window| window.launch_id == launch_id)
    else {
        return;
    };
    let Some(controller) = window.controller.clone() else {
        return;
    };
    let mut client = RECT::default();
    if unsafe { GetClientRect(window.hwnd, &mut client) }.is_err() {
        return;
    }
    let rect = RECT {
        left: 0,
        top: 0,
        right: client.right.max(0),
        bottom: client.bottom.max(0),
    };
    let _ = unsafe { controller.SetBounds(rect) };
    let _ = unsafe { InvalidateRect(Some(window.hwnd), None, false) };
}

/// 按标题在本进程里找顶层窗口（egui viewport 的 HWND）。
///
/// egui 0.37 没有把 viewport 的原生句柄暴露给调用方，所以 App 先用一个唯一标题
/// 建 viewport，第一帧按标题找到 HWND，再换成真正的 bot 标题。
pub fn find_window_by_title(pid: u32, title: &str) -> Option<isize> {
    let mut state = FindState {
        pid,
        want: title.to_owned(),
        found: None,
    };
    let _ = unsafe {
        EnumWindows(
            Some(find_proc),
            LPARAM(&mut state as *mut FindState as isize),
        )
    };
    state.found
}

struct FindState {
    pid: u32,
    want: String,
    found: Option<isize>,
}

unsafe extern "system" fn find_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = unsafe { &mut *(lparam.0 as *mut FindState) };
    let mut pid = 0u32;
    let _ = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid != state.pid {
        return BOOL(1);
    }
    let mut buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if len <= 0 {
        return BOOL(1);
    }
    let text = String::from_utf16_lossy(&buf[..len as usize]);
    if text == state.want {
        state.found = Some(hwnd.0 as isize);
        return BOOL(0);
    }
    BOOL(1)
}

/// 当前进程 id（找自己窗口用）。
pub fn current_pid() -> u32 {
    unsafe { GetCurrentProcessId() }
}

/// 当前 DPI（App 侧算物理像素用；没有窗口时按 96）。
pub fn dpi_of(hwnd: isize) -> u32 {
    if hwnd == 0 {
        return 96;
    }
    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    if hwnd.is_invalid() {
        return 96;
    }
    unsafe { GetDpiForWindow(hwnd) }.max(96)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unavailable_status() -> BackendStatus {
        BackendStatus {
            backend: crate::miniapp::platform::Backend::None,
            runtime_version: None,
            loader_present: false,
            reason: Some("缺少 WebView2 运行时".to_owned()),
        }
    }

    #[test]
    fn unavailable_host_reports_reason() {
        let mut host = WebView2Host::with_status(PathBuf::from("."), unavailable_status());
        let create = WebViewCreate::default();
        let error = host.create(&create).unwrap_err();
        assert!(error.contains("WebView2"));
    }

    #[test]
    fn create_rejects_non_https_url() {
        let mut host = WebView2Host::with_status(PathBuf::from("."), unavailable_status());
        let create = WebViewCreate {
            url: "http://example.com/".to_owned(),
            ..WebViewCreate::default()
        };
        assert!(host.create(&create).is_err());
    }

    #[test]
    fn set_bounds_before_create_does_not_panic() {
        let mut host = WebView2Host::with_status(PathBuf::from("."), unavailable_status());
        assert!(host
            .set_bounds(
                7,
                WindowRect {
                    x: 0,
                    y: 40,
                    width: 100,
                    height: 100
                }
            )
            .is_err());
        assert!(host.poll_events().is_empty());
    }
}
