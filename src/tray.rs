//! 系统托盘：Windows 用 Shell_NotifyIconW，Linux 用 StatusNotifierItem + DBusMenu（ksni）。
//! 托盘图标、左键唤起主窗、菜单「显示窗口 / 退出」、「关闭按钮 = 隐藏到后台」。
//!
//! - 平台边界：Windows / Linux 有托盘实现；其它平台 install 返回 false、关闭按钮保持普通退出语义
//!   （app/system_integration.rs 按 is_installed() 决策「取消并隐藏」还是「放行退出」）。
//!   Linux Wayland 协议没有隐藏顶层窗口的请求（winit 的 `set_visible(false)` 是空操作），
//!   关闭时退化为最小化（进程与 TDLib 仍在后台运行）。
//! - 本文件只做外壳交互（图标 / 消息窗口 / 菜单 / 唤起 / 隐藏细节）；「关闭请求 → 隐藏」的 App 侧决策不在这里。
//!
//! ## Windows 托盘消息窗口（自动化验收用）
//!
//! - 窗口类名：TdeeegTrayWindow（PowerShell 用 FindWindowW 找它）
//! - 托盘图标 uID：1；回调消息：WM_APP + 1（0x8001），lParam 低 16 位是鼠标消息
//! - 右键菜单 id：1001 = 显示窗口、1002 = 退出（MENU_OPEN/MENU_EXIT 同值）
//!
//! ## 调试钩子
//!
//! TD_TRAY_TEST=show|hide|menu-show|menu-quit：安装托盘后等 3 秒执行一次对应动作
//! （Windows 用托盘窗口 SetTimer，menu-* 走 WM_COMMAND；Linux 在测试线程里直接调用与菜单
//! 相同的处理函数）；不设该变量时零行为。
//!
//! 验证（TD_TRAY_TEST 调试钩子）见 docs/changes 记录。

use std::sync::atomic::{AtomicBool, Ordering};

/// 托盘图标是否已安装：关闭按钮是否改成「隐藏到托盘」的唯一判据。
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// 用户是否已从托盘菜单请求退出：App 收到关闭请求时据此放行（否则取消并隐藏）。
static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);

/// 托盘是否已安装。
pub fn is_installed() -> bool {
    INSTALLED.load(Ordering::Relaxed)
}

/// 是否已请求退出（托盘菜单「退出」）。
pub fn quit_requested() -> bool {
    QUIT_REQUESTED.load(Ordering::Relaxed)
}

/// 安装托盘图标；成功返回 true（失败时关闭按钮不应改成隐藏，否则窗口会「关不掉也看不到」）。
///
/// 必须在 UI 主线程（App::new）调用：消息窗口建在这个线程上，WndProc 由 winit 的消息泵
/// 在同一线程派发（见文件末尾 imp 的线程模型说明）。
pub fn install(ctx: &eframe::egui::Context) -> bool {
    imp::install(ctx)
}

/// 显示并聚焦主窗口：托盘左键 / 菜单「显示窗口」/ 第二次启动的激活转发共用。
///
/// 只用跨平台的 egui 视口指令，所以即使托盘没装（非 Windows / 安装失败）也安全：
/// 隐藏 → 显示、最小化 → 还原、再抢焦点，最后请求重绘让 winit 立刻处理这批指令。
pub fn reveal_main_window(ctx: &eframe::egui::Context) {
    use eframe::egui::ViewportCommand;

    let minimized = ctx.input(|input| input.viewport().minimized.unwrap_or(false));
    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    if minimized {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    }
    ctx.send_viewport_cmd(ViewportCommand::Focus);
    ctx.request_repaint();
}

/// 隐藏主窗口到后台（关闭按钮走这里）：Windows / Linux X11 隐藏窗口；Wayland 改为最小化。
/// 进程、TDLib 与后台音乐都继续运行，只有托盘菜单「退出」才真正退出。
pub fn hide_main_window(ctx: &eframe::egui::Context) {
    imp::hide(ctx)
}

/// 移除托盘图标（退出时）；幂等。
pub fn shutdown() {
    imp::shutdown();
}

/// TD_TRAY_TEST 的取值（Windows / Linux 共用）：安装托盘后 3 秒自动执行一次托盘动作。
#[cfg(any(windows, target_os = "linux"))]
mod hook {
    /// 自动化验收用的托盘动作。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum TrayHook {
        /// 等效左键唤起。
        Show,
        /// 隐藏主窗口（模拟「关闭到托盘」，但不发关闭请求）。
        Hide,
        /// 菜单「显示窗口」的同一条处理路径。
        MenuShow,
        /// 菜单「退出」的同一条处理路径。
        MenuQuit,
    }

    /// 环境变量取值 → 钩子动作；未知取值返回 None（只打一行日志，不做事）。
    pub(super) fn tray_hook_from_name(name: &str) -> Option<TrayHook> {
        match name {
            "show" => Some(TrayHook::Show),
            "hide" => Some(TrayHook::Hide),
            "menu-show" => Some(TrayHook::MenuShow),
            "menu-quit" => Some(TrayHook::MenuQuit),
            _ => None,
        }
    }
}

/// 菜单 id / 回调消息 / 调试钩子的纯映射。
///
/// 全部是不碰 Win32 的纯函数，随 Windows 实现一起编译。
#[cfg(windows)]
mod action {
    use super::hook::TrayHook;

    /// 「显示窗口」菜单项 id（MENU_OPEN）。
    pub(super) const MENU_ID_SHOW: usize = 1001;
    /// 「退出」菜单项 id（MENU_EXIT）。
    pub(super) const MENU_ID_QUIT: usize = 1002;

    /// Win32 鼠标消息号：NOTIFYICONDATAW 回调的 lParam 低 16 位。直接写数值而不是引 windows
    /// crate 常量，纯映射函数不引入 Win32 调用（windows crate 只在 Windows 编译）。
    const MOUSE_LBUTTONUP: u32 = 0x0202;
    const MOUSE_LBUTTONDBLCLK: u32 = 0x0203;
    const MOUSE_RBUTTONUP: u32 = 0x0205;

    /// 托盘交互要执行的动作。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum TrayAction {
        /// 显示并聚焦主窗口。
        Reveal,
        /// 弹出右键菜单。
        PopupMenu,
        /// 请求退出。
        Quit,
        /// 其它鼠标消息（悬停 / 激活回调等）：忽略。
        None,
    }

    /// 菜单项 id → 动作。TPM_RETURNCMD 的返回值、WM_COMMAND 的低 16 位都走这里。
    pub(super) fn action_for_menu_id(id: usize) -> TrayAction {
        match id {
            MENU_ID_SHOW => TrayAction::Reveal,
            MENU_ID_QUIT => TrayAction::Quit,
            _ => TrayAction::None,
        }
    }

    /// 托盘回调 lParam → 动作。
    ///
    /// 未调用 NIM_SETVERSION 时 lParam 就是鼠标消息本身；为了同时兼容 NOTIFYICON_VERSION_4
    /// （lParam 低 16 位是消息、高 16 位是图标 uID）这里统一只看低 16 位。
    pub(super) fn action_for_icon_callback(lparam: isize) -> TrayAction {
        let message = (lparam as usize & 0xFFFF) as u32;
        match message {
            MOUSE_LBUTTONUP | MOUSE_LBUTTONDBLCLK => TrayAction::Reveal,
            MOUSE_RBUTTONUP => TrayAction::PopupMenu,
            _ => TrayAction::None,
        }
    }

    /// 钩子定时器 id 基址：WM_TIMER 按 id 反查动作，不用额外共享状态。
    const HOOK_TIMER_BASE: usize = 0x5400;

    /// 钩子动作 → SetTimer id。
    pub(super) fn hook_timer_id(hook: TrayHook) -> usize {
        HOOK_TIMER_BASE
            + match hook {
                TrayHook::Show => 1,
                TrayHook::Hide => 2,
                TrayHook::MenuShow => 3,
                TrayHook::MenuQuit => 4,
            }
    }

    /// SetTimer id → 钩子动作；不是钩子的 id 返回 None（WM_TIMER 交给 DefWindowProc）。
    pub(super) fn hook_from_timer_id(id: usize) -> Option<TrayHook> {
        match id.checked_sub(HOOK_TIMER_BASE)? {
            1 => Some(TrayHook::Show),
            2 => Some(TrayHook::Hide),
            3 => Some(TrayHook::MenuShow),
            4 => Some(TrayHook::MenuQuit),
            _ => None,
        }
    }
}

#[cfg(windows)]
mod imp {
    //! Windows 实现：注册专用消息窗口类 + 0x0 顶层窗口承载 NOTIFYICONDATAW 回调。
    //!
    //! 线程模型：窗口在 install 所在的 UI 主线程创建，winit 的事件循环在本线程
    //! GetMessage/DispatchMessage，所以 WndProc 回到 UI 主线程；回调里只改原子量 + 发
    //! egui 视口指令（Context 的 send_viewport_cmd / request_repaint 是线程安全队列），
    //! 唯一的阻塞操作是 TrackPopupMenuEx——原生模态菜单，本来就要阻塞消息循环直到用户选择。

    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
    use std::sync::Mutex;

    use eframe::egui::{self, ViewportCommand};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{
        GetLastError, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::HBRUSH;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        ExtractIconExW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
        NOTIFYICONDATAW, NOTIFY_ICON_MESSAGE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
        DestroyWindow, GetCursorPos, KillTimer, LoadIconW, PostMessageW, RegisterClassW,
        RegisterWindowMessageW, SetForegroundWindow, SetTimer, ShowWindow, TrackPopupMenuEx,
        HCURSOR, HICON, IDI_APPLICATION, MF_STRING, SW_SHOWNOACTIVATE, TPM_RETURNCMD,
        TPM_RIGHTBUTTON, WM_APP, WM_COMMAND, WM_NULL, WM_TIMER, WNDCLASSW, WNDCLASS_STYLES,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };

    use super::action::{
        action_for_icon_callback, action_for_menu_id, hook_from_timer_id, hook_timer_id,
        TrayAction, MENU_ID_QUIT, MENU_ID_SHOW,
    };
    use super::hook::{tray_hook_from_name, TrayHook};
    use super::{INSTALLED, QUIT_REQUESTED};

    /// 托盘消息窗口的窗口类名（自动化验收用 FindWindowW 找它）。
    const WINDOW_CLASS_NAME: PCWSTR = w!("TdeeegTrayWindow");
    /// 窗口标题（消息窗口不显示，仅调试时辨识）。
    const WINDOW_TITLE: PCWSTR = w!("tdeeeg tray");
    /// TaskbarCreated 广播消息名：Explorer 重启后所有顶层窗口都会收到。
    const TASKBAR_CREATED_NAME: PCWSTR = w!("TaskbarCreated");
    /// 托盘图标 id（同一个窗口上可以挂多个图标，这里固定 1）。
    const ICON_UID: u32 = 1;
    /// 托盘图标回调消息号：WM_APP + 1。
    const CALLBACK_MESSAGE: u32 = WM_APP + 1;
    /// 托盘 tooltip。
    const TOOLTIP: &str = "tdeeeg";

    /// 托盘消息窗口 HWND（0 = 未创建 / 已销毁）。
    static WINDOW: AtomicIsize = AtomicIsize::new(0);
    /// 托盘图标 HICON（0 = 未加载 / 已销毁）。
    static ICON: AtomicIsize = AtomicIsize::new(0);
    /// 图标句柄是否归我们所有（ExtractIconExW 得到的要 DestroyIcon；LoadIconW 的系统图标不能）。
    static ICON_OWNED: AtomicBool = AtomicBool::new(false);
    /// RegisterWindowMessageW("TaskbarCreated") 的结果（0 = 注册失败，忽略广播）。
    static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
    /// 回调里要用的 egui 上下文：install 时存，shutdown 时清。
    static CONTEXT: Mutex<Option<egui::Context>> = Mutex::new(None);

    pub(super) fn install(ctx: &egui::Context) -> bool {
        // 已经装过：只刷新回调用的 ctx（窗口 / 图标仍归第一次安装管理）。
        if INSTALLED.load(Ordering::Relaxed) {
            store_context(ctx);
            return true;
        }
        store_context(ctx);

        let Some(hwnd) = (unsafe { create_message_window() }) else {
            eprintln!("[tray] 创建托盘消息窗口失败: {:?}", unsafe {
                GetLastError()
            });
            return false;
        };
        // 先登记句柄再装图标：失败路径统一走 shutdown()（幂等）完成清理。
        WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);
        let icon = unsafe { load_tray_icon() };
        ICON.store(icon.0 as isize, Ordering::Relaxed);
        if !unsafe { notify_icon(NIM_ADD, hwnd, icon) } {
            eprintln!("[tray] Shell_NotifyIconW(NIM_ADD) 失败: {:?}", unsafe {
                GetLastError()
            });
            shutdown();
            return false;
        }
        // Explorer 重启后会广播 TaskbarCreated：注册一次，WndProc 收到后重新 NIM_ADD。
        let taskbar_created = unsafe { RegisterWindowMessageW(TASKBAR_CREATED_NAME) };
        if taskbar_created == 0 {
            eprintln!("[tray] RegisterWindowMessageW(TaskbarCreated) 失败，Explorer 重启后图标不会自动恢复");
        }
        TASKBAR_CREATED.store(taskbar_created, Ordering::Relaxed);

        // 只有图标真的挂上通知区，关闭按钮才允许改成「隐藏到托盘」。
        INSTALLED.store(true, Ordering::Relaxed);
        eprintln!(
            "[tray] 消息窗口 hwnd=0x{:x} class=TdeeegTrayWindow uID={ICON_UID} callback=0x{CALLBACK_MESSAGE:x}",
            hwnd.0 as isize
        );
        start_test_hook(hwnd);
        true
    }

    /// 关闭按钮 → 隐藏窗口到托盘（真实关闭决策在 App::handle_main_close_request）。
    pub(super) fn hide(ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        ctx.request_repaint();
        eprintln!("[tray] 关闭按钮 → 隐藏到托盘（托盘菜单「退出」才真正退出）");
    }

    pub(super) fn shutdown() {
        // 幂等：所有句柄先 swap 成 0，重复调用不会二次释放。
        let hwnd = HWND(WINDOW.swap(0, Ordering::Relaxed) as *mut core::ffi::c_void);
        unsafe {
            if !hwnd.0.is_null() {
                let mut data = NOTIFYICONDATAW::default();
                data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                data.hWnd = hwnd;
                data.uID = ICON_UID;
                // Explorer 可能已经清掉通知区（TaskbarCreated 之前）：失败不影响后续销毁。
                let _ = Shell_NotifyIconW(NIM_DELETE, &data);
                let _ = DestroyWindow(hwnd);
            }
            let icon = HICON(ICON.swap(0, Ordering::Relaxed) as *mut core::ffi::c_void);
            if !icon.0.is_null() && ICON_OWNED.swap(false, Ordering::Relaxed) {
                // 只销毁 ExtractIconExW 取到的图标；LoadIconW(IDI_APPLICATION) 是系统共享句柄。
                let _ = DestroyIcon(icon);
            }
        }
        TASKBAR_CREATED.store(0, Ordering::Relaxed);
        INSTALLED.store(false, Ordering::Relaxed);
        if let Ok(mut slot) = CONTEXT.lock() {
            *slot = None;
        }
    }

    /// 注册窗口类并创建 0x0 顶层窗口。
    ///
    /// 为什么是「0x0 + 屏幕外 + SW_SHOWNOACTIVATE」而不是纯隐藏窗口：
    /// TrackPopupMenu 的菜单消失行为依赖前台窗口，隐藏窗口的 SetForegroundWindow 必然失败，
    /// 所以这里让窗口「可见但不聚焦」——0x0 且坐标 -32000,-32000，屏幕上什么都看不到；
    /// 创建时不抢焦点（SW_SHOWNOACTIVATE），之后右键菜单前再 SetForegroundWindow 一次。
    /// 无论那次是否成功，TrackPopupMenuEx 返回后都补 PostMessageW(WM_NULL) 兜底（经典做法，
    /// 系统托盘也用同款）。
    /// 消息专用窗口收不到 TaskbarCreated 广播，Explorer 重启后图标就回不来了。
    unsafe fn create_message_window() -> Option<HWND> {
        let module = GetModuleHandleW(None).ok()?;
        let instance = HINSTANCE(module.0);
        let class = WNDCLASSW {
            style: WNDCLASS_STYLES(0),
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: HICON::default(),
            hCursor: HCURSOR::default(),
            hbrBackground: HBRUSH::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: WINDOW_CLASS_NAME,
        };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return None;
        }
        // WS_EX_TOOLWINDOW：0x0 窗口虽然「可见」，也不能出现在任务栏 / Alt+Tab 里。
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            WINDOW_CLASS_NAME,
            WINDOW_TITLE,
            WS_POPUP,
            -32000,
            -32000,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
        .ok()?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Some(hwnd)
    }

    /// 加载托盘图标：优先当前 exe 资源段里的图标（build.rs 把 assets/app/icon.ico 编进去），
    /// 失败退回系统默认应用图标。
    unsafe fn load_tray_icon() -> HICON {
        if let Ok(exe) = std::env::current_exe() {
            use std::os::windows::ffi::OsStrExt;
            let path: Vec<u16> = exe
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let mut large = HICON::default();
            let count = ExtractIconExW(
                PCWSTR(path.as_ptr()),
                0,
                Some(&mut large as *mut HICON),
                None,
                1,
            );
            if count > 0 && !large.0.is_null() {
                ICON_OWNED.store(true, Ordering::Relaxed);
                return large;
            }
        }
        // 兜底：系统默认应用图标（共享句柄，不能 DestroyIcon）。
        LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
    }

    /// NIM_ADD / NIM_DELETE 的公用封装；返回 Shell_NotifyIconW 是否成功。
    unsafe fn notify_icon(message: NOTIFY_ICON_MESSAGE, hwnd: HWND, icon: HICON) -> bool {
        let mut data = NOTIFYICONDATAW::default();
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = ICON_UID;
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = CALLBACK_MESSAGE;
        data.hIcon = icon;
        // szTip 是定长 [u16; 128]：逐字拷贝，剩余保持 0（= 结尾）。
        let tip = wide(TOOLTIP);
        let len = tip.len().min(data.szTip.len());
        data.szTip[..len].copy_from_slice(&tip[..len]);
        Shell_NotifyIconW(message, &data).as_bool()
    }

    /// Explorer 重启后重新挂图标（旧图标随 Explorer 一起没了）。
    unsafe fn readd_icon(hwnd: HWND) {
        let icon = HICON(ICON.load(Ordering::Relaxed) as *mut core::ffi::c_void);
        let icon = if icon.0.is_null() {
            let icon = load_tray_icon();
            ICON.store(icon.0 as isize, Ordering::Relaxed);
            icon
        } else {
            icon
        };
        if notify_icon(NIM_ADD, hwnd, icon) {
            eprintln!("[tray] Explorer 重启（TaskbarCreated）：托盘图标已重新添加");
        } else {
            eprintln!("[tray] Explorer 重启后重新添加托盘图标失败");
        }
    }

    /// 窗口消息处理。只跑在 UI 主线程（winit 消息泵），所以这里可以安全地碰 egui 上下文。
    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == CALLBACK_MESSAGE {
            match action_for_icon_callback(lparam.0) {
                TrayAction::Reveal => reveal_from_context(),
                TrayAction::PopupMenu => show_context_menu(hwnd),
                TrayAction::Quit | TrayAction::None => {}
            }
            return LRESULT(0);
        }
        if msg == WM_COMMAND {
            // 低 16 位是菜单 id，高 16 位是通知码（这里只关心 id）。
            let id = (wparam.0 & 0xFFFF) as usize;
            run_action(action_for_menu_id(id));
            return LRESULT(0);
        }
        if msg == WM_TIMER {
            if let Some(hook) = hook_from_timer_id(wparam.0) {
                let _ = KillTimer(Some(hwnd), wparam.0);
                run_hook(hwnd, hook);
                return LRESULT(0);
            }
        }
        let taskbar_created = TASKBAR_CREATED.load(Ordering::Relaxed);
        if taskbar_created != 0 && msg == taskbar_created {
            readd_icon(hwnd);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    /// 菜单 id / WM_COMMAND 的动作分发。
    fn run_action(action: TrayAction) {
        match action {
            TrayAction::Reveal => reveal_from_context(),
            TrayAction::Quit => request_quit(),
            // 菜单 id 不会产生 PopupMenu；None 是未知 id，忽略。
            TrayAction::PopupMenu | TrayAction::None => {}
        }
    }

    /// 按 TD_TRAY_TEST 执行一次钩子动作。
    ///
    /// TD_TRAY_TEST 取值（安装后 3 秒执行一次，不设则零行为）：
    /// - show：等效左键唤起（reveal_main_window）
    /// - hide：主窗口 Visible(false)，模拟「关闭到托盘」
    /// - menu-show：向托盘窗口 PostMessageW(WM_COMMAND, 1001)
    /// - menu-quit：向托盘窗口 PostMessageW(WM_COMMAND, 1002)
    fn run_hook(hwnd: HWND, hook: TrayHook) {
        match hook {
            TrayHook::Show => reveal_from_context(),
            TrayHook::Hide => hide_main_window(),
            TrayHook::MenuShow => unsafe {
                let _ = PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(MENU_ID_SHOW), LPARAM(0));
            },
            TrayHook::MenuQuit => unsafe {
                let _ = PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(MENU_ID_QUIT), LPARAM(0));
            },
        }
    }

    /// 弹出原生右键菜单（CreatePopupMenu → TrackPopupMenuEx → DestroyMenu）。
    unsafe fn show_context_menu(hwnd: HWND) {
        let Ok(menu) = CreatePopupMenu() else {
            eprintln!("[tray] CreatePopupMenu 失败，右键菜单不可用");
            return;
        };
        // 菜单文案走自有文案（tr_owned）：
        // 品牌名，不能直接用在 tdeeeg 上（i18n 映射需要改 src/i18n.rs，不在本文件范围）。
        let show_text = wide(&crate::i18n::tr_owned("own.appdata.show_window"));
        let quit_text = wide(&crate::i18n::tr_owned("own.appdata.leave"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_ID_SHOW, PCWSTR(show_text.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, MENU_ID_QUIT, PCWSTR(quit_text.as_ptr()));

        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        // 前台窗口是菜单能正常消失的前提：先试一次（窗口以 SW_SHOWNOACTIVATE 可见，
        // 比纯隐藏窗口更容易成功），失败由下面 WM_NULL 兜底。
        let _ = SetForegroundWindow(hwnd);
        let command = TrackPopupMenuEx(
            menu,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            cursor.x,
            cursor.y,
            hwnd,
            None,
        );
        // 经典兜底：菜单返回后补一条 WM_NULL，否则菜单可能残留在屏幕上 / 下一次右键无响应。
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        if command.as_bool() {
            run_action(action_for_menu_id(command.0 as usize));
        }
    }

    /// 从 static 里取出 egui 上下文并唤起主窗口（托盘点击回调路径）。
    fn reveal_from_context() {
        if let Some(ctx) = context() {
            eprintln!("[tray] 托盘点击 → 显示主窗口");
            super::reveal_main_window(&ctx);
        } else {
            eprintln!("[tray] 托盘点击：egui 上下文缺失，无法显示主窗口");
        }
    }

    /// 隐藏主窗口（TD_TRAY_TEST=hide 用；真实关闭路径在 system_integration）。
    fn hide_main_window() {
        if let Some(ctx) = context() {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            ctx.request_repaint();
            eprintln!("[tray] TD_TRAY_TEST=hide：主窗口已隐藏（模拟关闭到托盘）");
        }
    }

    /// 托盘菜单「退出」：置退出标记并请求关闭主窗口。
    ///
    /// 关闭请求会被 App::handle_main_close_request 看到——因为 QUIT_REQUESTED 已置位，
    /// 它不再取消关闭，于是 winit 正常退出、on_exit 里再调 shutdown() 清图标。
    fn request_quit() {
        QUIT_REQUESTED.store(true, Ordering::Relaxed);
        match context() {
            Some(ctx) => {
                eprintln!("[tray] 托盘菜单「退出」→ 请求关闭主窗口");
                ctx.send_viewport_cmd(ViewportCommand::Close);
                ctx.request_repaint();
            }
            None => eprintln!("[tray] 托盘菜单「退出」：egui 上下文缺失，无法请求关闭"),
        }
    }

    /// 安装调试钩子；未设置 TD_TRAY_TEST 时什么都不做。
    fn start_test_hook(hwnd: HWND) {
        let Ok(mode) = std::env::var("TD_TRAY_TEST") else {
            return;
        };
        match tray_hook_from_name(&mode) {
            Some(hook) => {
                let timer = hook_timer_id(hook);
                unsafe {
                    SetTimer(Some(hwnd), timer, 3_000, None);
                }
                eprintln!(
                    "[tray] TD_TRAY_TEST={mode}：3 秒后自动执行 {hook:?}（timer={timer:#x}）"
                );
            }
            None => eprintln!(
                "[tray] TD_TRAY_TEST={mode} 无效，支持：show | hide | menu-show | menu-quit"
            ),
        }
    }

    fn context() -> Option<egui::Context> {
        CONTEXT.lock().ok().and_then(|slot| slot.clone())
    }

    fn store_context(ctx: &egui::Context) {
        if let Ok(mut slot) = CONTEXT.lock() {
            *slot = Some(ctx.clone());
        }
    }

    /// UTF-8 → 以 0 结尾的 UTF-16（Win32 W 系 API / NOTIFYICONDATAW 的文本缓冲）。
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }
}

#[cfg(target_os = "linux")]
mod imp {
    //! Linux 实现：StatusNotifierItem + DBusMenu（ksni 0.3.9，基于 zbus 5 / async-io）。
    //!
    //! 线程模型：ksni 的 blocking API 自己起执行器线程；菜单 / 激活回调跑在那条线程上，
    //! 只碰原子量 + egui 视口指令（Context 的 send_viewport_cmd / request_repaint 线程安全）。
    //! 图标走 `icon_pixmap`（由 assets/app/icon-512.png 解码成 16/32/64 三档 ARGB32）：
    //! 开发 / 打包环境都不保证 hicolor 主题里装了 `tdeeeg` 图标，不依赖图标主题。

    use std::sync::atomic::Ordering;
    use std::sync::{LazyLock, Mutex};
    use std::time::Duration;

    use eframe::egui::{self, ViewportCommand};
    use ksni::blocking::TrayMethods as _;

    use super::hook::{tray_hook_from_name, TrayHook};
    use super::{INSTALLED, QUIT_REQUESTED};

    /// 托盘菜单文案的自有键（与 Windows 托盘一致）。
    const SHOW_KEY: &str = "own.appdata.show_window";
    const QUIT_KEY: &str = "own.appdata.leave";

    /// 托盘服务句柄：install 成功后存入，shutdown 时取走并停机。
    static HANDLE: Mutex<Option<ksni::blocking::Handle<LinuxTray>>> = Mutex::new(None);
    /// 回调里要用的 egui 上下文：install 时存，shutdown 时清。
    static CONTEXT: Mutex<Option<egui::Context>> = Mutex::new(None);

    /// 托盘图标（16 / 32 / 64 px，ARGB32 网络字节序）。
    static ICONS: LazyLock<Vec<ksni::Icon>> = LazyLock::new(|| {
        use image::imageops::FilterType;
        let bytes = crate::assets::bytes("assets/app/icon-512.png");
        let Ok(source) = image::load_from_memory_with_format(bytes, image::ImageFormat::Png) else {
            eprintln!("[tray] 应用图标解码失败，Linux 托盘没有图标 pixmap");
            return Vec::new();
        };
        let source = source.to_rgba8();
        let mut icons = Vec::new();
        for size in [16u32, 32, 64] {
            let rgba = image::imageops::resize(&source, size, size, FilterType::Lanczos3);
            let mut data = rgba.into_raw();
            for pixel in data.chunks_exact_mut(4) {
                pixel.rotate_right(1); // RGBA → ARGB（SNI icon_pixmap 要求网络字节序）
            }
            icons.push(ksni::Icon {
                width: size as i32,
                height: size as i32,
                data,
            });
        }
        icons
    });

    struct LinuxTray;

    impl ksni::Tray for LinuxTray {
        fn id(&self) -> String {
            "tdeeeg".to_string()
        }

        fn title(&self) -> String {
            "tdeeeg".to_string()
        }

        fn category(&self) -> ksni::Category {
            ksni::Category::Communications
        }

        fn status(&self) -> ksni::Status {
            ksni::Status::Active
        }

        fn icon_name(&self) -> String {
            // 不依赖图标主题里是否装了 tdeeeg：有的宿主查不到主题图标时只显示占位符，
            // 不回退 pixmap；空串让它直接使用 icon_pixmap。
            String::new()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            ICONS.clone()
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::StandardItem;
            vec![
                StandardItem {
                    label: crate::i18n::tr_owned(SHOW_KEY),
                    activate: Box::new(|_| reveal_from_context()),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: crate::i18n::tr_owned(QUIT_KEY),
                    activate: Box::new(|_| request_quit()),
                    ..Default::default()
                }
                .into(),
            ]
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            reveal_from_context();
        }
    }

    pub(super) fn install(ctx: &egui::Context) -> bool {
        if INSTALLED.load(Ordering::Relaxed) {
            store_context(ctx);
            return true;
        }
        store_context(ctx);
        // 真正注册到 org.kde.StatusNotifierWatcher；失败（没有会话总线 / 托盘宿主不支持 SNI）
        // 就返回 false，关闭按钮保持普通退出语义，不会把窗口藏到一个看不见的地方。
        match LinuxTray.spawn() {
            Ok(handle) => {
                if let Ok(mut slot) = HANDLE.lock() {
                    *slot = Some(handle);
                }
                INSTALLED.store(true, Ordering::Relaxed);
                eprintln!("[tray] Linux 托盘已安装（StatusNotifierItem + DBusMenu）");
                start_test_hook();
                true
            }
            Err(error) => {
                eprintln!("[tray] Linux 托盘安装失败（关闭按钮保持普通退出）: {error}");
                false
            }
        }
    }

    pub(super) fn shutdown() {
        // 先停机再从 static 里移除：Handle 的 Drop 不会主动注销，shutdown 才会让
        // StatusNotifierItem 从托盘消失并释放总线上的 well-known name。
        let handle = HANDLE.lock().ok().and_then(|mut slot| slot.take());
        if let Some(handle) = handle {
            handle.shutdown().wait();
        }
        INSTALLED.store(false, Ordering::Relaxed);
        if let Ok(mut slot) = CONTEXT.lock() {
            *slot = None;
        }
    }

    /// 关闭按钮 → 后台驻留：X11 真正隐藏窗口（winit 走 XUnmapWindow）；
    /// Wayland 没有隐藏顶层窗口的协议请求，只能最小化，进程照常驻留。
    pub(super) fn hide(ctx: &egui::Context) {
        if wayland_session() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            eprintln!(
                "[tray] 关闭按钮 → 最小化到后台（Wayland 无法隐藏窗口，托盘菜单「退出」才真正退出）"
            );
        } else {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            eprintln!("[tray] 关闭按钮 → 隐藏到托盘（托盘菜单「退出」才真正退出）");
        }
        ctx.request_repaint();
    }

    /// 当前 winit 后端是否 Wayland：与 winit 的选择一致，WAYLAND_DISPLAY / WAYLAND_SOCKET
    /// 非空优先于 DISPLAY（XWayland 下 DISPLAY 也会设置）。
    fn wayland_session() -> bool {
        let non_empty = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        non_empty("WAYLAND_DISPLAY") || non_empty("WAYLAND_SOCKET")
    }

    fn hide_from_context() {
        if let Some(ctx) = context() {
            hide(&ctx);
        } else {
            eprintln!("[tray] 隐藏：egui 上下文缺失");
        }
    }

    fn reveal_from_context() {
        if let Some(ctx) = context() {
            eprintln!("[tray] 托盘激活 → 显示主窗口");
            super::reveal_main_window(&ctx);
        } else {
            eprintln!("[tray] 托盘激活：egui 上下文缺失，无法显示主窗口");
        }
    }

    /// 托盘菜单「退出」：置退出标记并请求关闭主窗口。
    ///
    /// 关闭请求会被 App::handle_main_close_request 看到——因为 QUIT_REQUESTED 已置位，
    /// 它不再取消关闭，于是 winit 正常退出、on_exit 里再调 shutdown() 清掉托盘项。
    fn request_quit() {
        QUIT_REQUESTED.store(true, Ordering::Relaxed);
        match context() {
            Some(ctx) => {
                eprintln!("[tray] 托盘菜单「退出」→ 请求关闭主窗口");
                ctx.send_viewport_cmd(ViewportCommand::Close);
                ctx.request_repaint();
            }
            None => eprintln!("[tray] 托盘菜单「退出」：egui 上下文缺失，无法请求关闭"),
        }
    }

    /// 安装调试钩子；未设置 TD_TRAY_TEST 时什么都不做。
    fn start_test_hook() {
        let Ok(mode) = std::env::var("TD_TRAY_TEST") else {
            return;
        };
        let Some(hook) = tray_hook_from_name(&mode) else {
            eprintln!("[tray] TD_TRAY_TEST={mode} 无效，支持：show | hide | menu-show | menu-quit");
            return;
        };
        eprintln!("[tray] TD_TRAY_TEST={mode}：3 秒后自动执行 {hook:?}");
        let spawned = std::thread::Builder::new()
            .name("tdeeeg-tray-test".to_string())
            .spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                match hook {
                    // menu-show / menu-quit 与菜单回调走同一个函数（见 menu() 里的 activate）。
                    TrayHook::Show | TrayHook::MenuShow => reveal_from_context(),
                    TrayHook::Hide => hide_from_context(),
                    TrayHook::MenuQuit => request_quit(),
                }
            });
        if let Err(error) = spawned {
            eprintln!("[tray] 启动托盘测试钩子线程失败: {error}");
        }
    }

    fn context() -> Option<egui::Context> {
        CONTEXT.lock().ok().and_then(|slot| slot.clone())
    }

    fn store_context(ctx: &egui::Context) {
        if let Ok(mut slot) = CONTEXT.lock() {
            *slot = Some(ctx.clone());
        }
    }
}

#[cfg(all(not(windows), not(target_os = "linux")))]
mod imp {
    //! 其它平台（macOS / Android 等）：托盘保持空实现；关闭按钮走普通退出语义。

    use eframe::egui;

    pub(super) fn install(_ctx: &egui::Context) -> bool {
        false
    }

    pub(super) fn shutdown() {}

    pub(super) fn hide(_ctx: &egui::Context) {}
}
