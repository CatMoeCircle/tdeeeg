//! 独立原生视频窗口（只给桌面 HDR 视频的 wgpu 呈现层使用）。
//!
//! 主界面继续由 eframe/glow 画在主窗口里；HDR 视频另开一个原生窗口承载
//! wgpu Surface，因此二者不共享交换链 / 图形 API。Windows 当前实现是挂在主窗口
//! 客户区的独立子 HWND：它拥有自己的 DXGI 交换链，位置 / 可见性跟随媒体查看器里
//! 的视频矩形；子窗口返回 HTTRANSPARENT，鼠标 / 触摸仍由主窗口的 egui 控件接收。
//! 查看器的控制层可见时用窗口区域（SetWindowRgn）在视频上挖出对应矩形，让 glow
//! 绘制的信息卡 / 控制条 / 加载指示器不被 wgpu 子窗口盖住。
//!
//! 其它桌面平台的独立窗口在下方按 `cfg` 分别实现（Windows / Linux X11 / macOS）；
//! 未实现的平台返回明确错误，由上层记录日志并走原有 SDR 回退，不阻止视频播放。

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::num::NonZeroIsize;
    use std::sync::Once;

    use raw_window_handle::{
        RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
    };
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{
        GetLastError, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, HGDIOBJ, RGN_DIFF,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, LoadCursorW, LoadIconW, RegisterClassExW,
        SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, HICON, HTTRANSPARENT, HWND_TOP,
        IDC_ARROW, IDI_APPLICATION, MA_NOACTIVATE, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE,
        WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCHITTEST, WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS,
        WS_EX_NOACTIVATE, WS_EX_NOPARENTNOTIFY, WS_EX_TRANSPARENT,
    };

    const CLASS_NAME: PCWSTR = w!("TdeeegHdrWgpuVideoOverlay");

    pub struct NativeOverlayWindow {
        hwnd: HWND,
        last_region: Option<(u32, u32, Vec<(i32, i32, i32, i32)>)>,
    }

    unsafe extern "system" fn overlay_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            // 鼠标 / 触摸穿透到父窗口：查看器的点击、双击、滚轮缩放由 egui 处理，
            // 独立视频窗口不抢焦点也不消费输入。
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            // 视频只由 wgpu 交换链呈现，窗口本身不参与 GDI 擦背景 / 绘制。
            WM_ERASEBKGND => LRESULT(1),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn register_class() -> Result<HINSTANCE, String> {
        static REGISTERED: Once = Once::new();
        let module = unsafe { GetModuleHandleW(None) }
            .map_err(|error| format!("取主程序模块句柄失败：{error}"))?;
        let instance = HINSTANCE(module.0);
        // RegisterClassExW 对同一进程只成功一次；Once 内等待时失败原因只在真正调用方
        // 能拿到，因此每次创建前检查该类是否已注册：ERROR_CLASS_ALREADY_EXISTS 也算成功。
        REGISTERED.call_once(|| {
            let class = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(overlay_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default(),
                hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
                hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH::default(),
                lpszMenuName: PCWSTR::null(),
                lpszClassName: CLASS_NAME,
                hIconSm: HICON::default(),
            };
            unsafe {
                if RegisterClassExW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                    eprintln!("[hdr-wgpu] RegisterClassExW 失败：{:?}", GetLastError());
                }
            }
        });
        Ok(instance)
    }

    impl NativeOverlayWindow {
        pub fn new(parent: isize, title: &str) -> Result<Self, String> {
            if parent == 0 {
                return Err("父窗口句柄为空".into());
            }
            let instance = register_class()?;
            let parent_hwnd = HWND(parent as *mut c_void);
            let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            let hwnd = unsafe {
                CreateWindowExW(
                    // 工具视频层：不激活、不出现任务栏 / Alt+Tab；鼠标穿透交给主窗口。
                    WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY | WS_EX_TRANSPARENT,
                    CLASS_NAME,
                    PCWSTR(title.as_ptr()),
                    WS_CHILD | WS_CLIPSIBLINGS,
                    0,
                    0,
                    16,
                    16,
                    Some(parent_hwnd),
                    None,
                    Some(instance),
                    None,
                )
            }
            .map_err(|error| format!("创建 HDR 视频独立子窗口失败：{error}"))?;
            Ok(Self {
                hwnd,
                last_region: None,
            })
        }

        pub fn raw_handles(&self) -> (RawDisplayHandle, RawWindowHandle) {
            let hwnd = NonZeroIsize::new(self.hwnd.0 as isize).unwrap_or(NonZeroIsize::MIN);
            (
                RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
                RawWindowHandle::Win32(Win32WindowHandle::new(hwnd)),
            )
        }

        /// 位置 / 尺寸均为父窗口客户区内的物理像素。
        pub fn set_bounds(&mut self, x: i32, y: i32, width: u32, height: u32) {
            let width = width.max(1) as i32;
            let height = height.max(1) as i32;
            // 尺寸变化后旧区域坐标系不再有效，强制下一次 set_region 重建。
            if let Some((w, h, _)) = &self.last_region {
                if *w != width as u32 || *h != height as u32 {
                    self.last_region = None;
                }
            }
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOP),
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE,
                );
            }
        }

        pub fn set_visible(&mut self, visible: bool) {
            unsafe {
                let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }

        /// 挖掉 `holes`（窗口本地物理像素矩形）后，视频只在这些洞以外的区域呈现给用户，
        /// 洞内露出主窗口 glow 画的控制层 / 标题卡 / 加载圈。
        pub fn set_region(&mut self, width: u32, height: u32, holes: &[(i32, i32, i32, i32)]) {
            let width = width.max(1);
            let height = height.max(1);
            let mut clipped: Vec<(i32, i32, i32, i32)> = Vec::new();
            for &(left, top, right, bottom) in holes {
                let l = left.clamp(0, width as i32);
                let t = top.clamp(0, height as i32);
                let r = right.clamp(0, width as i32);
                let b = bottom.clamp(0, height as i32);
                if r > l && b > t {
                    clipped.push((l, t, r, b));
                }
            }
            if self
                .last_region
                .as_ref()
                .is_some_and(|(w, h, old)| *w == width && *h == height && *old == clipped)
            {
                return;
            }
            unsafe {
                if clipped.is_empty() {
                    let _ = SetWindowRgn(self.hwnd, None, true);
                } else {
                    let region = CreateRectRgn(0, 0, width as i32, height as i32);
                    if region.is_invalid() {
                        return;
                    }
                    for &(l, t, r, b) in &clipped {
                        let hole = CreateRectRgn(l, t, r, b);
                        if hole.is_invalid() {
                            continue;
                        }
                        let _ = CombineRgn(Some(region), Some(region), Some(hole), RGN_DIFF);
                        let _ = DeleteObject(HGDIOBJ(hole.0));
                    }
                    if SetWindowRgn(self.hwnd, Some(region), true) == 0 {
                        // 失败时所有权仍在调用方，释放避免泄漏。
                        let _ = DeleteObject(HGDIOBJ(region.0));
                        return;
                    }
                }
            }
            self.last_region = Some((width, height, clipped));
        }

        pub fn raise(&mut self) {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOP),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE
                        | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                        | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE,
                );
            }
        }

        #[cfg(target_os = "android")]
        pub fn generation(&self) -> u64 {
            0
        }
    }

    impl Drop for NativeOverlayWindow {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

#[cfg(windows)]
pub use win::NativeOverlayWindow;

#[cfg(target_os = "android")]
mod android {
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};
    use std::sync::Mutex;

    use raw_window_handle::{
        AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
    };

    type JniEnv = *mut jni_sys::JNIEnv;
    type JObject = jni_sys::jobject;
    /// 可重试的暂时状态（锁屏 / 切后台 / 旋转时 SurfaceView 正在重建），不是永久失败。
    pub const ANDROID_SURFACE_PENDING: &str = "HDR_SURFACE_PENDING";

    static JAVA_VM: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    static ACTIVITY_CLASS: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    static CURRENT_WINDOW: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    static GENERATION: AtomicU64 = AtomicU64::new(0);
    static RETIRED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

    #[link(name = "android")]
    extern "C" {
        fn ANativeWindow_fromSurface(env: JniEnv, surface: JObject) -> *mut c_void;
        fn ANativeWindow_release(window: *mut c_void);
    }

    pub fn set_java_vm(vm: *mut c_void) {
        if !vm.is_null() {
            JAVA_VM.store(vm, Ordering::Release);
        }
    }

    fn with_env<R>(
        run: impl FnOnce(JniEnv, &'static jni_sys::JNINativeInterface_) -> Result<R, String>,
    ) -> Result<R, String> {
        let vm_raw = JAVA_VM.load(Ordering::Acquire);
        if vm_raw.is_null() {
            return Err("JavaVM 未注册".into());
        }
        unsafe {
            let vm = vm_raw as *mut jni_sys::JavaVM;
            let invoke = (*vm).as_ref().ok_or("JavaVM 函数表为空")?;
            let attach = invoke
                .AttachCurrentThread
                .ok_or("缺少 AttachCurrentThread")?;
            let mut raw_env: *mut c_void = ptr::null_mut();
            let rc = attach(vm, &mut raw_env as *mut *mut c_void, ptr::null_mut());
            if rc != 0 || raw_env.is_null() {
                return Err(format!("AttachCurrentThread 失败 rc={rc}"));
            }
            let env = raw_env as JniEnv;
            let functions = (*env).as_ref().ok_or("JNI 函数表为空")?;
            run(env, functions)
        }
    }

    /// TdeeegApp.onCreate 经 app_lifecycle 的 nativeOnActivityClassAttached 同步转交 Activity
    /// Class，缓存成全局引用供 JNI 静态方法调用（原生线程 FindClass 找不到应用类）。
    pub fn register_activity_class(env_raw: *mut c_void, class: jni_sys::jclass) -> bool {
        if env_raw.is_null() || class.is_null() {
            return false;
        }
        unsafe {
            let env = env_raw as JniEnv;
            let Some(functions) = (*env).as_ref() else {
                return false;
            };
            let Some(new_global) = functions.NewGlobalRef else {
                return false;
            };
            let global = new_global(env, class);
            if global.is_null() {
                return false;
            }
            let old = ACTIVITY_CLASS.swap(global as *mut c_void, Ordering::AcqRel);
            if !old.is_null() {
                if let Some(delete_global) = functions.DeleteGlobalRef {
                    delete_global(env, old as JObject);
                }
            }
            true
        }
    }

    /// Kotlin SurfaceHolder.Callback：surfaceCreated 传 Surface（转 ANativeWindow），
    /// surfaceDestroyed 传 null。旧 window 延后到 wgpu Surface 释放后再 release。
    fn set_native_surface(env: JniEnv, surface: JObject) {
        let new_window = if surface.is_null() {
            ptr::null_mut()
        } else {
            unsafe { ANativeWindow_fromSurface(env, surface) }
        };
        let old = CURRENT_WINDOW.swap(new_window, Ordering::AcqRel);
        if !old.is_null() {
            if let Ok(mut retired) = RETIRED.lock() {
                retired.push(old as usize);
            }
        }
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }

    #[no_mangle]
    pub extern "system" fn Java_com_catmoecircle_tdeeeg_TdeeegActivity_nativeOnHdrSurface(
        env_raw: *mut c_void,
        _this: JObject,
        surface: JObject,
    ) {
        let env = env_raw as JniEnv;
        if env.is_null() {
            return;
        }
        set_native_surface(env, surface);
    }

    fn call_activity(
        name: &std::ffi::CStr,
        signature: &std::ffi::CStr,
        args: &[jni_sys::jvalue],
    ) -> Result<jni_sys::jboolean, String> {
        with_env(|env, functions| unsafe {
            let get_static = functions
                .GetStaticMethodID
                .ok_or("缺少 GetStaticMethodID")?;
            let call_static = functions
                .CallStaticBooleanMethodA
                .ok_or("缺少 CallStaticBooleanMethodA")?;
            let new_local = functions.NewLocalRef.ok_or("缺少 NewLocalRef")?;
            let delete_local = functions.DeleteLocalRef.ok_or("缺少 DeleteLocalRef")?;
            let cached = ACTIVITY_CLASS.load(Ordering::Acquire) as JObject;
            if cached.is_null() {
                return Err("TdeeegActivity Class 尚未缓存".into());
            }
            let class = new_local(env, cached);
            if class.is_null() {
                return Err("NewLocalRef(TdeeegActivity) 失败".into());
            }
            let id = get_static(env, class, name.as_ptr(), signature.as_ptr());
            if id.is_null() {
                delete_local(env, class);
                return Err(format!("找不到 TdeeegActivity.{name:?}"));
            }
            let result = call_static(env, class, id, args.as_ptr());
            if let Some(check) = functions.ExceptionCheck {
                if check(env) != 0 {
                    if let Some(clear) = functions.ExceptionClear {
                        clear(env);
                    }
                    delete_local(env, class);
                    return Err("TdeeegActivity HDR SurfaceView JNI 异常（已清除）".into());
                }
            }
            delete_local(env, class);
            Ok(result)
        })
    }

    fn show_hdr_surface(left: i32, top: i32, right: i32, bottom: i32) -> Result<bool, String> {
        let args = [
            jni_sys::jvalue { i: left },
            jni_sys::jvalue { i: top },
            jni_sys::jvalue { i: right },
            jni_sys::jvalue { i: bottom },
        ];
        call_activity(c"showHdrSurface", c"(IIII)Z", &args).map(|value| value != 0)
    }

    fn hide_hdr_surface() -> Result<(), String> {
        call_activity(c"hideHdrSurface", c"()Z", &[]).map(|_| ())
    }

    pub struct NativeOverlayWindow {
        last_bounds: Option<(i32, i32, u32, u32)>,
        visible: bool,
        generation: u64,
    }

    impl NativeOverlayWindow {
        /// 首次 HDR 视频：让 Kotlin 建一个置于窗口之上的原生 SurfaceView，等 surfaceCreated
        /// 回调把 ANativeWindow 交过来（JNI 调用阻塞到 Surface 就绪或 1.5s 超时）。
        pub fn new(_parent: isize, _title: &str) -> Result<Self, String> {
            let live = show_hdr_surface(0, 0, 16, 16)?;
            let ptr = CURRENT_WINDOW.load(Ordering::Acquire);
            if !live || ptr.is_null() {
                return Err(format!(
                    "{ANDROID_SURFACE_PENDING}：Android SurfaceView 尚未创建出 ANativeWindow"
                ));
            }
            Ok(Self {
                last_bounds: Some((0, 0, 16, 16)),
                visible: true,
                generation: GENERATION.load(Ordering::Acquire),
            })
        }

        pub fn raw_handles(&self) -> (RawDisplayHandle, RawWindowHandle) {
            let ptr = CURRENT_WINDOW.load(Ordering::Acquire);
            // 调用方确保 surfaceCreated 已回调（指针非空）；NonNull 是 raw handle 的类型要求。
            let non_null = std::ptr::NonNull::new(ptr)
                .unwrap_or_else(|| std::ptr::NonNull::<c_void>::dangling());
            let handle = AndroidNdkWindowHandle::new(non_null);
            (
                RawDisplayHandle::Android(AndroidDisplayHandle::new()),
                RawWindowHandle::AndroidNdk(handle),
            )
        }

        /// 位置 / 尺寸为单位：屏幕物理像素（Activity edge-to-edge，内容原点即屏幕左上）。
        pub fn set_bounds(&mut self, x: i32, y: i32, width: u32, height: u32) {
            let width = width.max(1);
            let height = height.max(1);
            if self.last_bounds == Some((x, y, width, height)) {
                return;
            }
            self.last_bounds = Some((x, y, width, height));
            if self.visible {
                if let Err(error) = show_hdr_surface(x, y, x + width as i32, y + height as i32) {
                    eprintln!("[hdr-wgpu] 更新 Android SurfaceView 位置失败：{error}");
                }
            }
        }

        pub fn set_visible(&mut self, visible: bool) {
            if self.visible == visible {
                return;
            }
            self.visible = visible;
            let result = if visible {
                let (x, y, w, h) = self.last_bounds.unwrap_or((0, 0, 16, 16));
                show_hdr_surface(x, y, x + w as i32, y + h as i32).map(|_| ())
            } else {
                hide_hdr_surface()
            };
            if let Err(error) = result {
                eprintln!("[hdr-wgpu] Android SurfaceView 显隐失败：{error}");
            }
        }

        pub fn set_region(&mut self, _width: u32, _height: u32, _holes: &[(i32, i32, i32, i32)]) {
            // Android SurfaceView 无法像 Win32 SetWindowRgn 那样挖任意区域洞：
            // 上层布局在 Android 上收窄呈现矩形来避开控制层（见 mod.rs::sync_layout）。
        }

        pub fn raise(&mut self) {}

        pub fn generation(&self) -> u64 {
            self.generation
        }
    }

    impl Drop for NativeOverlayWindow {
        fn drop(&mut self) {
            // SurfaceView 保留给下次 HDR 会话复用；只在 Activity 销毁时由 Kotlin 清理。
            let _ = hide_hdr_surface();
        }
    }

    pub fn android_generation() -> u64 {
        GENERATION.load(Ordering::Acquire)
    }

    pub fn release_retired_windows() {
        let retired: Vec<usize> = RETIRED
            .lock()
            .map(|mut list| std::mem::take(&mut *list))
            .unwrap_or_default();
        for pointer in retired {
            if pointer != 0 {
                unsafe { ANativeWindow_release(pointer as *mut c_void) };
            }
        }
    }
}

#[cfg(target_os = "android")]
pub use android::{
    android_generation, register_activity_class, release_retired_windows, set_java_vm,
    NativeOverlayWindow, ANDROID_SURFACE_PENDING,
};

#[cfg(not(any(windows, target_os = "android")))]
mod other {
    use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

    /// 非 Windows 桌面：独立原生窗口的 wgpu Surface 实现待接入（见 docs/hdr-playback.md）。
    pub struct NativeOverlayWindow;

    impl NativeOverlayWindow {
        pub fn new(_parent: isize, _title: &str) -> Result<Self, String> {
            Err("当前桌面平台尚未接入 wgpu 独立 HDR 视频窗口".into())
        }
        pub fn raw_handles(&self) -> (RawDisplayHandle, RawWindowHandle) {
            // 不会走到：new 恒返回 Err。
            (
                RawDisplayHandle::Windows(raw_window_handle::WindowsDisplayHandle::new()),
                RawWindowHandle::Win32(raw_window_handle::Win32WindowHandle::new(
                    std::num::NonZeroIsize::MIN,
                )),
            )
        }
        pub fn set_bounds(&mut self, _x: i32, _y: i32, _width: u32, _height: u32) {}
        pub fn set_visible(&mut self, _visible: bool) {}
        pub fn set_region(&mut self, _width: u32, _height: u32, _holes: &[(i32, i32, i32, i32)]) {}
        pub fn raise(&mut self) {}
        #[cfg(target_os = "android")]
        pub fn generation(&self) -> u64 {
            0
        }
    }
}

#[cfg(not(any(windows, target_os = "android")))]
pub use other::NativeOverlayWindow;
