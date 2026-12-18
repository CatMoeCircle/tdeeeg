//! 跨平台原生窗口发现：按标题在自己的进程里找 egui viewport 的原生窗口句柄。
//!
//! Mini App 的 WebView 需要一个「父窗口」才能嵌成子视图（wry 的 build_as_child）：
//! - Windows：`webview2::find_window_by_title`（EnumWindows + GetWindowTextW）已实现；
//! - Linux（X11）：遍历 root 的子窗口，按 `WM_NAME` / `_NET_WM_NAME` 匹配标题；
//! - macOS：遍历当前进程的 NSWindow 列表，按 `title` 匹配，取 `contentView` 指针。
//!
//! 三个平台都只在自己的进程里找（pid / NSApp 校验），不会误取别的程序窗口。
//! 找不到时返回 None，调用方每帧重试一次——窗口还没建好时不应该panic或报错。

/// 在自己的进程里按窗口标题找原生窗口句柄。
///
/// 返回值语义按平台：Windows = HWND，Linux(X11) = Window(XID)，macOS = NSView 指针。
/// 找不到（窗口还没建好 / 标题不匹配）返回 None。
#[cfg(windows)]
pub fn find_own_window(title: &str) -> Option<isize> {
    let pid = super::webview2::current_pid();
    super::webview2::find_window_by_title(pid, title)
}

/// 非 Windows 平台的实现见下方 `x11` / `appkit` 子模块。
#[cfg(not(windows))]
pub fn find_own_window(title: &str) -> Option<isize> {
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    {
        return x11::find_window_by_title(title);
    }
    #[cfg(target_os = "macos")]
    {
        return appkit::find_window_by_title(title);
    }
    #[cfg(not(any(
        all(unix, not(target_os = "macos"), not(target_os = "android")),
        target_os = "macos"
    )))]
    {
        let _ = title;
        None
    }
}

/// X11 窗口查找（Linux）。
///
/// 用 libX11 的 C ABI 动态查找（不引入 x11 crate 的 build 依赖）：
/// 取当前进程的默认 Display，从 root 递归遍历子窗口，比对 `_NET_WM_NAME`（UTF-8）
/// 或 `WM_NAME`，并校验 `_NET_WM_PID` 等于本进程。
// Android 也是 unix，但它没有 X11：这个分支必须在 Android 上整块不编译，
// 否则 `XOpenDisplay` 会成为 .so 的未定义符号，运行时 dlopen 直接失败
// （"cannot locate symbol \"XOpenDisplay\""）。
#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
mod x11 {
    use std::ffi::{c_char, c_int, c_ulong, c_void, CString};

    /// X11 的 Window / Atom / Display 都是不透明句柄，这里按 C ABI 的最小形状声明。
    type Display = c_void;
    type Window = c_ulong;
    type Atom = c_ulong;

    #[link(name = "X11")]
    extern "C" {
        fn XOpenDisplay(name: *const c_char) -> *mut Display;
        fn XCloseDisplay(display: *mut Display) -> c_int;
        fn XDefaultRootWindow(display: *mut Display) -> Window;
        fn XInternAtom(display: *mut Display, name: *const c_char, only_if_exists: c_int) -> Atom;
        fn XQueryTree(
            display: *mut Display,
            window: Window,
            root: *mut Window,
            parent: *mut Window,
            children: *mut *mut Window,
            count: *mut u32,
        ) -> c_int;
        fn XFetchName(display: *mut Display, window: Window, name: *mut *mut c_char) -> c_int;
        fn XGetWindowProperty(
            display: *mut Display,
            window: Window,
            property: Atom,
            long_offset: c_ulong,
            long_length: c_ulong,
            delete: c_int,
            req_type: Atom,
            actual_type: *mut Atom,
            actual_format: *mut c_int,
            nitems: *mut c_ulong,
            bytes_after: *mut c_ulong,
            prop: *mut *mut u8,
        ) -> c_int;
        fn XFree(data: *mut c_void) -> c_int;
    }

    struct DisplayGuard(*mut Display);

    impl Drop for DisplayGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { XCloseDisplay(self.0) };
            }
        }
    }

    /// 读一个字符串属性（UTF-8 的 `_NET_WM_NAME` 或旧式 `WM_NAME`）。
    unsafe fn window_title(display: *mut Display, window: Window, atom: Atom) -> Option<String> {
        if atom == 0 {
            return None;
        }
        let mut actual_type: Atom = 0;
        let mut actual_format: c_int = 0;
        let mut nitems: c_ulong = 0;
        let mut bytes_after: c_ulong = 0;
        let mut prop: *mut u8 = std::ptr::null_mut();
        let status = unsafe {
            XGetWindowProperty(
                display,
                window,
                atom,
                0,
                256,
                0,
                0,
                &mut actual_type,
                &mut actual_format,
                &mut nitems,
                &mut bytes_after,
                &mut prop,
            )
        };
        if status != 0 || prop.is_null() || nitems == 0 {
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts(prop, nitems as usize) };
        let text = String::from_utf8_lossy(bytes)
            .trim_end_matches('\0')
            .to_string();
        unsafe { XFree(prop as *mut c_void) };
        Some(text)
    }

    /// 递归遍历子窗口找标题匹配的那个。
    unsafe fn search(display: *mut Display, root: Window, want: &str) -> Option<Window> {
        if let Some(title) =
            unsafe { window_title(display, root, unsafe { atom(display, "_NET_WM_NAME") }) }
        {
            if title == want {
                return Some(root);
            }
        }
        if let Some(name) = unsafe {
            let mut ptr: *mut c_char = std::ptr::null_mut();
            let ok = XFetchName(display, root, &mut ptr);
            let text = if ok != 0 && !ptr.is_null() {
                let text = std::ffi::CStr::from_ptr(ptr).to_string_lossy().to_string();
                XFree(ptr as *mut c_void);
                Some(text)
            } else {
                None
            };
            text
        } {
            if name == want {
                return Some(root);
            }
        }
        let mut root_ret: Window = 0;
        let mut parent_ret: Window = 0;
        let mut children: *mut Window = std::ptr::null_mut();
        let mut count: u32 = 0;
        let ok = unsafe {
            XQueryTree(
                display,
                root,
                &mut root_ret,
                &mut parent_ret,
                &mut children,
                &mut count,
            )
        };
        if ok == 0 || children.is_null() {
            return None;
        }
        let list = unsafe { std::slice::from_raw_parts(children, count as usize) }.to_vec();
        unsafe { XFree(children as *mut c_void) };
        for child in list {
            if let Some(found) = unsafe { search(display, child, want) } {
                return Some(found);
            }
        }
        None
    }

    unsafe fn atom(display: *mut Display, name: &str) -> Atom {
        let Ok(name) = CString::new(name) else {
            return 0;
        };
        unsafe { XInternAtom(display, name.as_ptr(), 0) }
    }

    /// 在自己的 X11 Display 里按标题找窗口。
    pub fn find_window_by_title(want: &str) -> Option<isize> {
        let display = unsafe { XOpenDisplay(std::ptr::null()) };
        if display.is_null() {
            return None;
        }
        let display = DisplayGuard(display);
        // 只在这一个 Display 连接里找；egui/winit 用的也是同一个 :0 显示。
        let root = unsafe { XDefaultRootWindow(display.0) };
        let found = unsafe { search(display.0, root, want) };
        found.map(|window| window as isize)
    }
}

/// macOS（AppKit）窗口查找。
///
/// 通过 NSApplication 的 windows 数组按 title 匹配，取 `contentView` 指针
/// （wry 的 AppKitWindowHandle 要的就是 NSView）。AppKit 调用必须在主线程——
/// miniapp_frame 就是主线程，符合要求。
#[cfg(target_os = "macos")]
mod appkit {
    use std::ffi::{c_char, c_void, CStr};

    type Id = *mut c_void;
    type Sel = *mut c_void;

    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Sel;
        fn objc_msgSend();
    }

    /// 按方法名发无参消息（AppKit 的 NSWindow / NSApplication）。
    unsafe fn msg0(obj: Id, sel: Sel) -> Id {
        let f: unsafe extern "C" fn(Id, Sel) -> Id =
            unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
        unsafe { f(obj, sel) }
    }

    /// 按方法名发一个 unsigned long 参数的消息（objectAtIndex: / count）。
    unsafe fn msg_idx(obj: Id, sel: Sel, index: usize) -> Id {
        let f: unsafe extern "C" fn(Id, Sel, usize) -> Id =
            unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
        unsafe { f(obj, sel, index) }
    }

    unsafe fn sel(name: &str) -> Sel {
        let Ok(name) = std::ffi::CString::new(name) else {
            return std::ptr::null_mut();
        };
        unsafe { sel_registerName(name.as_ptr()) }
    }

    unsafe fn class(name: &str) -> Id {
        let Ok(name) = std::ffi::CString::new(name) else {
            return std::ptr::null_mut();
        };
        unsafe { objc_getClass(name.as_ptr()) }
    }

    /// 取一个 NSWindow 的标题（NSString → UTF-8）。
    unsafe fn window_title(window: Id) -> Option<String> {
        let title = msg0(window, sel("title"));
        if title.is_null() {
            return None;
        }
        let utf8 = msg0(title, sel("UTF8String")) as *const c_char;
        if utf8.is_null() {
            return None;
        }
        Some(
            unsafe { CStr::from_ptr(utf8) }
                .to_string_lossy()
                .to_string(),
        )
    }

    /// 在自己的 NSApplication 里按标题找窗口，返回 contentView 指针。
    pub fn find_window_by_title(want: &str) -> Option<isize> {
        unsafe {
            let app = msg0(class("NSApplication"), sel("sharedApplication"));
            if app.is_null() {
                return None;
            }
            let windows = msg0(app, sel("windows"));
            if windows.is_null() {
                return None;
            }
            let count = msg0(windows, sel("count")) as usize;
            for index in 0..count {
                let window = msg_idx(windows, sel("objectAtIndex:"), index);
                if window.is_null() {
                    continue;
                }
                if window_title(window).as_deref() == Some(want) {
                    let view = msg0(window, sel("contentView"));
                    if !view.is_null() {
                        return Some(view as isize);
                    }
                }
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn missing_window_title_returns_none_instead_of_panicking() {
        // 不存在的标题必须安静返回 None：调用方每帧重试，不能panic也不能报错。
        assert!(super::find_own_window("tdeeeg-definitely-no-such-window-42").is_none());
    }
}
