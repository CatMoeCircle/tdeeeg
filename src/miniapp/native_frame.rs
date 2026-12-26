//! Mini App viewport 窗口的 Win32 命中测试：Windows 原生拖动 / 双击最大化 / 四边缩放。
//!
//! 为什么需要它：Mini App 窗口是 eframe 的无边框 viewport，标题栏由 egui 画。如果只在
//! Aero Snap、拖到屏幕顶最大化、双击最大化、Win11 贴靠布局，手感明显不对。
//!
//! 这里跟主窗口 window.rs 的做法完全一致：用 SetWindowLongPtrW(GWLP_WNDPROC) 接管控件
//! 窗口过程，接管 WM_NCHITTEST：
//! - 标题栏（40pt * DPI）里，除「返回 / 更多 / 关闭」按钮热区回 HTCLIENT 外，
//!   整条回 HTCAPTION，拖动与双击最大化交给系统；
//! - 四边 / 四角按系统度量还原缩放热区（无边框窗口 DWM 延伸后系统默认全是 HTCLIENT）；
//! - 其余区域回 HTCLIENT，按钮与底栏的点击照常走 egui。
//!
//! 热区由 shell_ui 每帧按布局给出（逻辑点），App 换算成物理像素后调 set_hit_area。
//! 注意：绝不能用 SetWindowSubclass —— winit 自己会重设 GWLP_WNDPROC，子类化会被绕过
//! （实际运行：install 返回成功但一条消息都收不到）。直接替换 wndproc 并在下一帧校验
//! 是否被改回去，被改回就重新接管。

#[cfg(windows)]
#[derive(Debug, Clone, Default)]
struct HitArea {
    /// 标题栏高度（物理像素）。
    header_h: f32,
    /// 标题栏按钮热区（物理像素，客户区坐标，x0/y0/x1/y1）。
    zones: Vec<[f32; 4]>,
    /// 被我们替换掉的原窗口过程（CallWindowProcW 用）。
    #[cfg(windows)]
    prev_proc: isize,
}

#[cfg(windows)]
fn table() -> &'static std::sync::Mutex<std::collections::HashMap<isize, HitArea>> {
    static TABLE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<isize, HitArea>>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// 给 Mini App viewport 窗口接管 wndproc（幂等）。
#[cfg(windows)]
pub fn install(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    install_locked(hwnd);
}

#[cfg(not(windows))]
pub fn install(_hwnd: isize) {}

#[cfg(windows)]
fn install_locked(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowLongPtrW, GWLP_WNDPROC};

    let handle = HWND(hwnd as *mut core::ffi::c_void);
    let ours = mini_wnd_proc as *const () as isize;
    // 锁中毒时按「上次写入的数据仍然可用」继续：这里只是一张热区表，
    // 崩掉会让整个 Mini App 窗口失去拖动 / 缩放（H12 锁例外，理由同 src/ipc）。
    let mut table = table().lock().unwrap_or_else(|poison| poison.into_inner());
    let entry = table.entry(hwnd).or_default();
    let current = unsafe { SetWindowLongPtrW(handle, GWLP_WNDPROC, ours) };
    if current != 0 && current != ours {
        entry.prev_proc = current;
    }
    if std::env::var_os("TD_MINIAPP_TRACE").is_some() {
        eprintln!(
            "[miniapp][hit] install hwnd=0x{hwnd:X} prev=0x{:X}",
            entry.prev_proc
        );
    }
}

/// 每帧同步标题栏热区（物理像素，客户区坐标），顺便确认 wndproc 没被 winit 改回去。
pub fn set_hit_area(hwnd: isize, header_h: f32, zones: &[[f32; 4]]) {
    #[cfg(windows)]
    {
        if hwnd == 0 {
            return;
        }
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GWLP_WNDPROC};
        let ours = mini_wnd_proc as *const () as isize;
        let current =
            unsafe { GetWindowLongPtrW(HWND(hwnd as *mut core::ffi::c_void), GWLP_WNDPROC) };
        if current != ours {
            // winit（或系统）重设过窗口过程：重新接管，否则拖动/缩放会静默失效。
            install_locked(hwnd);
        }
        if let Some(state) = table()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .get_mut(&hwnd)
        {
            state.header_h = header_h;
            state.zones.clear();
            state.zones.extend_from_slice(zones);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, header_h, zones);
    }
}

/// 窗口销毁时还原原窗口过程（幂等）。
#[cfg(windows)]
pub fn uninstall(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowLongPtrW, GWLP_WNDPROC};

    if hwnd == 0 {
        return;
    }
    // 锁中毒时按「上次写入的数据仍然可用」继续：这里只是一张热区表，
    // 崩掉会让 Mini App 窗口失去拖动 / 缩放（H12 锁例外，理由同 src/ipc）。
    let prev = table()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .remove(&hwnd)
        .map(|state| state.prev_proc);
    if let Some(prev) = prev {
        if prev != 0 {
            unsafe {
                SetWindowLongPtrW(HWND(hwnd as *mut core::ffi::c_void), GWLP_WNDPROC, prev);
            }
        }
    }
}

#[cfg(not(windows))]
pub fn uninstall(_hwnd: isize) {}

#[cfg(windows)]
unsafe extern "system" fn mini_wnd_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, WM_NCDESTROY, WM_NCHITTEST, WNDPROC,
    };

    let key = hwnd.0 as isize;
    let prev = table()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get(&key)
        .map(|state| state.prev_proc)
        .unwrap_or(0);

    if msg == WM_NCHITTEST {
        if let Some(code) = hit_test(hwnd, lparam) {
            return LRESULT(code as isize);
        }
    }
    if msg == WM_NCDESTROY {
        table()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&key);
    }
    // 标题栏 / 缩放边的左键按下必须由 DefWindowProc 处理（它内部进入系统拖动与缩放
    // 的模态循环）。winit 的窗口过程会自己吞掉 WM_NCLBUTTONDOWN，所以这里直接绕过它。
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_NCLBUTTONDOWN
        || msg == windows::Win32::UI::WindowsAndMessaging::WM_NCLBUTTONDBLCLK
    {
        let code = wparam.0 as i32;
        if (2..=10).contains(&code) {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            return windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(
                hwnd, msg, wparam, lparam,
            );
        }
    }
    if prev != 0 {
        let prev_proc: WNDPROC = std::mem::transmute(prev);
        return CallWindowProcW(prev_proc, hwnd, msg, wparam, lparam);
    }
    windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// 返回命中的 HT* 代码；None 表示交回默认窗口过程。
#[cfg(windows)]
unsafe fn hit_test(
    hwnd: windows::Win32::Foundation::HWND,
    lparam: windows::Win32::Foundation::LPARAM,
) -> Option<i32> {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, IsZoomed, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT,
        HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, SM_CXPADDEDBORDER, SM_CXSIZEFRAME,
    };

    let state = table()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get(&(hwnd.0 as isize))
        .cloned()?;

    let x = (lparam.0 & 0xffff) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32;
    let mut point = POINT { x, y };
    let _ = ScreenToClient(hwnd, &mut point);
    let mut client = RECT::default();
    if GetClientRect(hwnd, &mut client).is_err() {
        return None;
    }
    let width = client.right - client.left;
    let height = client.bottom - client.top;
    let cx = point.x;
    let cy = point.y;
    if width <= 0 || height <= 0 || cx < 0 || cy < 0 || cx >= width || cy >= height {
        return None;
    }

    // 标题栏：按钮热区回 HTCLIENT，其余回 HTCAPTION（系统拖动 / 双击最大化 / Snap）。
    let header = state.header_h.max(1.0) as i32;
    if cy < header {
        let hit_button = state.zones.iter().any(|zone| {
            (cx as f32) >= zone[0]
                && (cx as f32) < zone[2]
                && (cy as f32) >= zone[1]
                && (cy as f32) < zone[3]
        });
        return Some(if hit_button {
            HTCLIENT as i32
        } else {
            HTCAPTION as i32
        });
    }

    // 四边 / 四角缩放（最大化时系统本来没有缩放边）。
    if !IsZoomed(hwnd).as_bool() {
        let dpi = GetDpiForWindow(hwnd).max(96);
        let border = (GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi)
            + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi))
        .max(4);
        let left = cx < border;
        let right = cx >= width - border;
        let top = cy < border;
        let bottom = cy >= height - border;
        let code = match (left, right, top, bottom) {
            (true, _, true, _) => Some(HTTOPLEFT),
            (true, _, _, true) => Some(HTBOTTOMLEFT),
            (_, true, true, _) => Some(HTTOPRIGHT),
            (_, true, _, true) => Some(HTBOTTOMRIGHT),
            (true, _, _, _) => Some(HTLEFT),
            (_, true, _, _) => Some(HTRIGHT),
            (_, _, true, _) => Some(HTTOP),
            (_, _, _, true) => Some(HTBOTTOM),
            _ => None,
        };
        if let Some(code) = code {
            return Some(code as i32);
        }
    }
    Some(HTCLIENT as i32)
}
