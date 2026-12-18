//! WRY 跨平台 Mini App WebView 宿主（feature `wry-backend`）。
//!
//! 用 wry 0.57 的 `WebViewBuilder::build_as_child` 在 egui viewport 的原生窗口里
//! 挂一个子 WebView：Windows = WebView2、macOS = WKWebView、Linux = WebKitGTK（X11）。
//! 外壳（标题栏 / 底栏）仍由 egui 画，本模块只实现 platform::WebViewHost trait。
//!
//! - Windows / macOS：子窗口 / 子视图必须在父窗口所属线程创建；App 的 viewport 回调
//!   在主线程，所以 create 直接在调用线程执行（不另起 worker）。
//! - Linux：wry 的 X11 子 WebView 需要 `gtk::init` 且事件循环由 egui/winit 驱动；
//!   create 在调用线程执行，bounds 用物理像素下发给 WebView::set_bounds。
//! - 页面 → 宿主：window.ipc.postMessage → wry 的 ipc_handler(Request<String>)，
//!   request.uri() 是页面 URL，body() 是 bridge 脚本发来的线格式文本；
//!   宿主 → 页面：WebView::evaluate_script(receive_event_script(...))。

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Sender};

use wry::{
    dpi::{PhysicalPosition, PhysicalSize},
    http::Request,
    Rect, WebView, WebViewBuilder,
};

use super::platform::{Backend, BackendStatus, HostEvent, WebViewCreate, WebViewHost, WindowRect};
use super::policy::{classify_navigation, MiniAppUrl, Navigation};

/// 一个已创建的 WebView 会话。
struct WrySession {
    webview: WebView,
    bounds: WindowRect,
}

/// 页面消息回调：把线格式文本和来源 URL 送回 App 的事件队列。
fn ipc_sender(launch_id: i64, tx: Sender<HostEvent>) -> impl Fn(Request<String>) + 'static {
    move |request| {
        if request.body().len() > super::bridge::MAX_MESSAGE_BYTES {
            return;
        }
        let _ = tx.send(HostEvent::PageMessage {
            launch_id,
            raw: request.into_body(),
        });
    }
}

/// wry 跨平台宿主。
pub struct WryHost {
    status: BackendStatus,
    sessions: BTreeMap<i64, WrySession>,
    events: Vec<HostEvent>,
}

impl WryHost {
    pub fn new() -> Self {
        Self {
            status: BackendStatus {
                backend: Backend::Wry,
                runtime_version: None,
                loader_present: true,
                reason: None,
            },
            sessions: BTreeMap::new(),
            events: Vec::new(),
        }
    }

    fn rect(bounds: WindowRect) -> Rect {
        Rect {
            position: PhysicalPosition::new(bounds.x, bounds.y).into(),
            size: PhysicalSize::new(bounds.width.max(1) as u32, bounds.height.max(1) as u32).into(),
        }
    }

    fn target_session(&mut self, launch_id: i64) -> Result<&mut WrySession, String> {
        self.sessions
            .get_mut(&launch_id)
            .ok_or_else(|| format!("Mini App 会话 {launch_id} 的 WebView 不存在"))
    }
}

impl Default for WryHost {
    fn default() -> Self {
        Self::new()
    }
}

impl WebViewHost for WryHost {
    fn backend(&self) -> BackendStatus {
        self.status.clone()
    }

    fn create(&mut self, create: &WebViewCreate) -> Result<(), String> {
        if self.sessions.contains_key(&create.launch_id) {
            return Err(format!("Mini App 会话 {} 已创建", create.launch_id));
        }
        if create.parent_hwnd == 0 {
            return Err("Mini App 父窗口句柄无效，无法挂载 wry WebView".to_owned());
        }
        if create.bounds.width <= 0 || create.bounds.height <= 0 {
            return Err("Mini App 内容区尺寸无效，无法创建 wry WebView".to_owned());
        }

        // 平台专属父窗口句柄：wry 的 build_as_child 接受 HasWindowHandle；
        // App 传进来的是平台原始句柄（Windows HWND / macOS NSView / Linux XID）。
        #[cfg(target_os = "windows")]
        let parent = {
            use std::num::NonZeroIsize;
            use wry::raw_window_handle::{RawWindowHandle, Win32WindowHandle, WindowHandle};
            let hwnd = NonZeroIsize::new(create.parent_hwnd)
                .ok_or_else(|| "Mini App HWND 不能为零".to_owned())?;
            let raw = RawWindowHandle::Win32(Win32WindowHandle::new(hwnd));
            // SAFETY: create.parent_hwnd 来自 egui viewport 的原生 HWND，仍有效。
            unsafe { WindowHandle::borrow_raw(raw) }
        };
        #[cfg(target_os = "macos")]
        let parent = {
            use std::ptr::NonNull;
            use wry::raw_window_handle::{AppKitWindowHandle, RawWindowHandle, WindowHandle};
            let view = NonNull::new(create.parent_hwnd as *mut core::ffi::c_void)
                .ok_or_else(|| "Mini App NSView 指针为空".to_owned())?;
            let raw = RawWindowHandle::AppKit(AppKitWindowHandle::new(view));
            // SAFETY: parent_hwnd 是 egui viewport 的 NSView 指针；build_as_child 在主线程调用。
            unsafe { WindowHandle::borrow_raw(raw) }
        };
        #[cfg(target_os = "linux")]
        let parent = {
            use std::ffi::c_ulong;
            use wry::raw_window_handle::{RawWindowHandle, WindowHandle, XlibWindowHandle};
            if create.parent_hwnd <= 0 {
                return Err("Mini App X11 窗口句柄无效".to_owned());
            }
            let raw = RawWindowHandle::Xlib(XlibWindowHandle::new(create.parent_hwnd as c_ulong));
            // SAFETY: parent_hwnd 是 egui viewport 的 Xlib Window ID（非零）。
            unsafe { WindowHandle::borrow_raw(raw) }
        };

        let (tx, rx) = mpsc::channel();
        let launch_id = create.launch_id;
        let message_tx = tx.clone();
        let load_tx = tx.clone();
        let title_tx = tx.clone();
        let bounds = create.bounds;

        let nav_tx = tx.clone();
        // 导航安全策略与 WebView2 宿主同一口径：同源 / http(s) 放行，外部链接交回 App。
        // 根 URL 的 origin 在创建时确定，之后所有运行期导航都以它为「同源」基准。
        let app_origin = MiniAppUrl::parse(&create.url).ok().map(|url| url.origin());
        let builder = WebViewBuilder::new()
            .with_url(&create.url)
            .with_initialization_script(create.bridge_script)
            .with_ipc_handler(ipc_sender(launch_id, message_tx))
            .with_bounds(Self::rect(bounds))
            .with_navigation_handler(move |url| {
                let Some(origin) = app_origin.as_ref() else {
                    // 根 URL 都没解析成功：拒绝一切后续导航（安全优先）。
                    let _ = nav_tx.send(HostEvent::NavigationBlocked { launch_id, url });
                    return false;
                };
                match classify_navigation(origin, &url) {
                    Navigation::Allow => true,
                    Navigation::External { url } => {
                        let _ = nav_tx.send(HostEvent::NavigationRequested { launch_id, url });
                        false
                    }
                    Navigation::Block(_) => {
                        let _ = nav_tx.send(HostEvent::NavigationBlocked { launch_id, url });
                        false
                    }
                }
            })
            .with_on_page_load_handler(move |event, _url| {
                if matches!(event, wry::PageLoadEvent::Finished) {
                    let _ = load_tx.send(HostEvent::PageLoaded {
                        launch_id,
                        error: None,
                    });
                }
            })
            .with_document_title_changed_handler(move |title| {
                let _ = title_tx.send(HostEvent::TitleChanged { launch_id, title });
            });

        let webview = builder
            .build_as_child(&parent)
            .map_err(|err| format!("wry WebView 创建失败：{err}"))?;

        self.sessions
            .insert(create.launch_id, WrySession { webview, bounds });
        self.events.push(HostEvent::Created {
            launch_id: create.launch_id,
        });
        // 把页面消息 / 标题 / 加载事件先排进队列；下一帧 poll_events 一并取走。
        while let Ok(event) = rx.try_recv() {
            self.events.push(event);
        }
        Ok(())
    }

    fn set_bounds(&mut self, launch_id: i64, bounds: WindowRect) -> Result<(), String> {
        let session = self.target_session(launch_id)?;
        if bounds.width <= 0 || bounds.height <= 0 {
            return Err("Mini App 内容区尺寸无效".to_owned());
        }
        session
            .webview
            .set_bounds(Self::rect(bounds))
            .map_err(|err| format!("wry set_bounds 失败：{err}"))?;
        session.bounds = bounds;
        Ok(())
    }

    fn evaluate(&mut self, launch_id: i64, script: &str) -> Result<(), String> {
        let session = self.target_session(launch_id)?;
        session
            .webview
            .evaluate_script(script)
            .map_err(|err| format!("wry evaluate_script 失败：{err}"))
    }

    fn navigate(&mut self, launch_id: i64, url: &str) -> Result<(), String> {
        let session = self.target_session(launch_id)?;
        session
            .webview
            .load_url(url)
            .map_err(|err| format!("wry load_url 失败：{err}"))
    }

    fn close(&mut self, launch_id: i64) {
        if self.sessions.remove(&launch_id).is_some() {
            self.events.push(HostEvent::WindowClosed { launch_id });
        }
    }

    fn poll_events(&mut self) -> Vec<HostEvent> {
        std::mem::take(&mut self.events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wry_host_reports_wry_backend_and_rejects_missing_session() {
        let mut host = WryHost::new();
        assert_eq!(host.backend().backend, Backend::Wry);
        assert!(host.backend().available());
        assert_eq!(
            host.evaluate(42, "1+1").unwrap_err(),
            "Mini App 会话 42 的 WebView 不存在"
        );
        assert_eq!(
            host.set_bounds(42, WindowRect::default()).unwrap_err(),
            "Mini App 会话 42 的 WebView 不存在"
        );
        assert!(host.navigate(42, "https://example.com").is_err());
        host.close(42);
        assert!(host.poll_events().is_empty());
    }

    #[test]
    fn rect_uses_physical_pixels_and_minimum_size() {
        let rect = WryHost::rect(WindowRect {
            x: 10,
            y: 20,
            width: 320,
            height: 480,
        });
        assert_eq!(rect.position, PhysicalPosition::new(10, 20).into());
        assert_eq!(rect.size, PhysicalSize::new(320, 480).into());
        let tiny = WryHost::rect(WindowRect {
            x: 0,
            y: 0,
            width: 0,
            height: -4,
        });
        assert_eq!(tiny.size, PhysicalSize::new(1, 1).into());
    }
}
