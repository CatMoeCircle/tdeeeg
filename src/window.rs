//! 原生窗口能力：无边框拖动、窗口按钮、Windows 10+ 亚克力背景。
//!
//! 窗口材质与标题栏按钮：无边框窗口 + 原生命中测试。

/// 标题栏右侧是否有 egui 自绘的可点击控件。
#[cfg(windows)]
static TITLEBAR_CLICK_ZONE_ON: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 可点击控件的逻辑 x 范围（左闭右开，单位 pt，相对窗口客户区左边）。
///
/// 原生 HTCAPTION 会吞掉点击，所以 egui 每帧把布局出来的头像组 / emoji 状态 /
/// 动态叠加区间同步过来，hit-test 命中时返回 HTCLIENT，否则这些控件会被当成
/// 标题栏空白处而变成拖动窗口。这些元素都标了 data-tauri-drag-region-exclude。
///
/// 最多两个互不相连的区间：默认模式下 emoji 状态在应用名左边、动态叠加在右边，
/// 中间的应用名仍要能拖动窗口。
#[cfg(windows)]
static TITLEBAR_CLICK_ZONES: [[std::sync::atomic::AtomicU32; 2]; 2] = [
    [
        std::sync::atomic::AtomicU32::new(0),
        std::sync::atomic::AtomicU32::new(0),
    ],
    [
        std::sync::atomic::AtomicU32::new(0),
        std::sync::atomic::AtomicU32::new(0),
    ],
];

/// 当前生效的区间数量（0 = 标题栏里没有需要排除拖动的控件）。
#[cfg(windows)]
static TITLEBAR_CLICK_ZONE_COUNT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// 同步标题栏可点击区间（逻辑点，左闭右开）。
#[cfg(windows)]
pub fn set_titlebar_click_zones(zones: &[(f32, f32)]) {
    let count = zones.len().min(TITLEBAR_CLICK_ZONES.len());
    for (index, (left, right)) in zones.iter().take(count).enumerate() {
        TITLEBAR_CLICK_ZONES[index][0].store(left.to_bits(), std::sync::atomic::Ordering::Relaxed);
        TITLEBAR_CLICK_ZONES[index][1].store(right.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
    TITLEBAR_CLICK_ZONE_COUNT.store(count as u8, std::sync::atomic::Ordering::Relaxed);
    TITLEBAR_CLICK_ZONE_ON.store(count > 0, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(windows))]
pub fn set_titlebar_click_zones(_zones: &[(f32, f32)]) {}

/// 从 eframe 的 CreationContext 里取出原生窗口句柄（Windows 下是 HWND）。
#[cfg(windows)]
pub fn hwnd_from(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = cc.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

/// 非 Windows 平台没有 HWND，也不做亚克力。
#[cfg(not(windows))]
pub fn hwnd_from(_cc: &eframe::CreationContext<'_>) -> Option<isize> {
    None
}

/// 窗口系统背景材质。
///
/// - 登录流程（开屏 / 手机号 / 验证码 / 两步验证）用云母 Mica：壁纸取色、几乎不模糊，
/// 登录页的 `set_window_effect("mica")` 一致
/// - 主界面用亚克力 Acrylic：真实背景模糊，透出桌面。
///
/// Windows 10 没有 Mica，退化为亚克力；非 Windows 返回 None（界面纯色兜底）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Backdrop {
    /// 没有系统材质，界面用纯色兜底
    #[default]
    None,
    /// Windows 11 云母（Mica）
    Mica,
    /// 亚克力（Acrylic，真实背景模糊）
    Acrylic,
}

/// 窗口效果：是否启用了系统材质，以及标题栏按钮是否由系统（DWM）原生绘制。
#[derive(Clone, Copy, Default)]
pub struct WindowEffects {
    pub acrylic: bool,
    /// 初始材质（创建窗口时应用；登录页会在进入时切到 Mica）
    pub backdrop: Backdrop,
    /// true：右上角最小化/最大化/关闭是 DWM 原生画的，egui 不能再画一套（否则重复）
    pub native_caption: bool,
}

/// 给窗口开启亚克力（Windows 10 1803+ / Windows 11 22H2+）。
///
/// 老系统或非 Windows 平台静默返回，界面使用纯色背景兜底。
#[cfg(windows)]
pub fn enable_acrylic(hwnd: isize) -> WindowEffects {
    // 截图对比用的调试钩子：TD_ACRYLIC=0 关闭系统材质（不设 DWMWA_SYSTEMBACKDROP_TYPE），
    // 让两个 UI 都渲染在不透明底色上。亚克力会把桌面壁纸模糊透上来，两次截图背后的桌面
    // 内容/窗口位置不同，整窗像素对比就全是噪声（实际标题栏 strong-diff 99%）。
    //
    // 注意：材质关掉但窗口结构必须保持一致——仍然要 DWMWA_BORDER_COLOR=NONE +
    // DwmExtendFrameIntoClientArea(-1)，否则 DWM 会画回那圈 1px 边框和圆角，截图四周
    // 多出两像素灰边（实际 main strong-diff 因此高 0.5%）。
    let no_material = std::env::var("TD_ACRYLIC")
        .map(|v| v == "0")
        .unwrap_or(false);
    if no_material {
        eprintln!("[acrylic] TD_ACRYLIC=0：关闭系统材质（截图对比用，保留无边框窗口结构）");
        strip_window_frame(hwnd);
        // acrylic=false：两个 UI 都会退回「不透明窗口底色 + 不透明侧栏」这套配色
        // （走 clear_color 兜底），材质关掉后颜色才对得上。
        return WindowEffects {
            acrylic: false,
            backdrop: Backdrop::None,
            native_caption: true,
        };
    }
    let build = build_number();
    if build >= 22621 && enable_backdrop_win11(hwnd) {
        eprintln!("[acrylic] Win11 build {build}: DWMWA_SYSTEMBACKDROP_TYPE 已应用（标题栏按钮用系统原生）");
        return WindowEffects {
            acrylic: true,
            backdrop: Backdrop::Acrylic,
            native_caption: true,
        };
    }
    if build >= 17134 {
        // 浅色：AABBGGRR = A 0xCC + 白色 tint
        unsafe { apply_accent_policy(hwnd, 4, 0xCC_FF_FF_FF) };
        eprintln!("[acrylic] Win10 build {build}: ACCENT_ENABLE_ACRYLICBLURBEHIND 已应用（标题栏按钮自绘）");
        return WindowEffects {
            acrylic: true,
            backdrop: Backdrop::Acrylic,
            native_caption: false,
        };
    }
    eprintln!("[acrylic] build {build} 不支持亚克力，使用纯白背景");
    WindowEffects::default()
}

#[cfg(not(windows))]
pub fn enable_acrylic(_hwnd: isize) -> WindowEffects {
    WindowEffects::default()
}

/// Windows 11 22H2+：系统原生背影材质。
#[cfg(windows)]
fn enable_backdrop_win11(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_TRANSIENTWINDOW,
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_SYSTEMBACKDROP_TYPE,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
    };
    use windows::Win32::UI::Controls::MARGINS;

    let handle = HWND(hwnd as *mut core::ffi::c_void);
    let backdrop: i32 = DWMSBT_TRANSIENTWINDOW.0;
    let result = unsafe {
        DwmSetWindowAttribute(
            handle,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        )
    };
    if let Err(e) = &result {
        eprintln!("[acrylic] DwmSetWindowAttribute 失败: {e}");
    }
    unsafe {
        // 界面固定浅色，材质也强制浅色：否则系统深色模式下亚克力变深灰，
        // 深色文字直接压在上面会看不清。
        let _ = DwmSetWindowAttribute(
            handle,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &0i32 as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
        // 无边框窗口去掉 DWM 自己画的那圈 1px 边框
        let border = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            handle,
            DWMWA_BORDER_COLOR,
            &border as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }

    // 无边框窗口（decorations=false）必须把 DWM 边框延伸到整个客户区，
    // 系统材质才会铺满整窗，而不是只出现在标题栏那一条。
    let margins = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    unsafe {
        if let Err(e) = DwmExtendFrameIntoClientArea(handle, &margins) {
            eprintln!("[acrylic] DwmExtendFrameIntoClientArea 失败: {e}");
        }
    }

    result.is_ok()
}

/// 去掉 DWM 自己画的 1px 边框并把边框扩展到整个客户区（不涉及材质）。
///
/// 无边框窗口即使不开系统材质也要这么做：否则 DWM 会画回圆角 + 1px 边，
/// 截图四周就被加了一圈灰边，和另一个 UI 实现对比时形成整窗假差异。
#[cfg(windows)]
fn strip_window_frame(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
    };
    use windows::Win32::UI::Controls::MARGINS;

    let handle = HWND(hwnd as *mut core::ffi::c_void);
    unsafe {
        let border = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            handle,
            DWMWA_BORDER_COLOR,
            &border as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(handle, &margins);
    }
}

#[cfg(not(windows))]
fn strip_window_frame(_hwnd: isize) {}

/// 标题栏（DWM 原生按钮所在的那条）的高度，单位与 egui 的 point 一致。
#[cfg(windows)]
pub fn caption_height(hwnd: isize, pixels_per_point: f32) -> f32 {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CAPTION_BUTTON_BOUNDS};

    let mut rect = RECT::default();
    let ok = unsafe {
        DwmGetWindowAttribute(
            HWND(hwnd as *mut core::ffi::c_void),
            DWMWA_CAPTION_BUTTON_BOUNDS,
            &mut rect as *mut _ as *mut core::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
    };
    if ok && rect.bottom > rect.top {
        (rect.bottom - rect.top) as f32 / pixels_per_point.max(0.1)
    } else {
        32.0
    }
}

#[cfg(not(windows))]
pub fn caption_height(_hwnd: isize, _pixels_per_point: f32) -> f32 {
    0.0
}

/// 让 DWM 原生画出来的最小化/最大化/关闭真正可点击，让标题栏空白处走系统拖动，
/// 并把 DWM 延伸边框吞掉的四边/四角缩放热区补回来。
///
/// 无边框窗口里 DWM 把三个按钮画在延伸的边框上（窗口激活时可见），WM_NCHITTEST
/// 却全返回 HTCLIENT，所以那些按钮"看得见点不动"。这里接管 WM_NCHITTEST，把它们
/// 翻译成 HTMINBUTTON/HTMAXBUTTON/HTCLOSE，其余消息原样转给 winit 的 wndproc。
#[cfg(windows)]
pub fn install_native_caption(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowLongPtrW, GWLP_WNDPROC};

    unsafe {
        let h = HWND(hwnd as *mut core::ffi::c_void);
        let prev = SetWindowLongPtrW(
            h,
            GWLP_WNDPROC,
            caption_hit_test_proc as *const () as usize as isize,
        );
        PREV_WNDPROC.store(prev, std::sync::atomic::Ordering::SeqCst);
    }
    eprintln!("[acrylic] 已接管 WM_NCHITTEST：原生标题栏按钮、拖动与四边缩放生效");
}

#[cfg(not(windows))]
pub fn install_native_caption(_hwnd: isize) {}

/// 切换窗口背景材质（登录页 Mica / 主界面 Acrylic）并同步明暗。
///
/// 返回实际生效的材质：Windows 10 没有 Mica，会退化成 Acrylic。
#[cfg(windows)]
pub fn set_backdrop(hwnd: isize, kind: Backdrop, dark: bool) -> Backdrop {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW,
        DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    };

    // 明暗 / 材质切换会让 DWM 重建窗口框架，之前给查看器染好的黑边、切好的直角
    // 会被重置回默认；让下一帧重新应用一次（查看器开着时尤其重要）。
    invalidate_viewer_border();

    let handle = HWND(hwnd as *mut core::ffi::c_void);
    let value: i32 = if dark { 1 } else { 0 };
    unsafe {
        let _ = DwmSetWindowAttribute(
            handle,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &value as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
    }

    let build = build_number();
    if build >= 22621 {
        let backdrop = match kind {
            Backdrop::None => DWMSBT_NONE,
            // 云母：壁纸取色，基本不模糊（登录页的 mica）
            Backdrop::Mica => DWMSBT_MAINWINDOW,
            // 亚克力：真实背景模糊（主界面的 acrylic）
            Backdrop::Acrylic => DWMSBT_TRANSIENTWINDOW,
        };
        unsafe {
            // Win11 的 TRANSIENTWINDOW（acrylic）不跟随明暗标记，深色下会一直是浅色磨砂；
            // 所以深色亚克力使用 accent 模糊叠加深色 tint（保留模糊并压暗）。
            // 不启用 SetWindowCompositionAttribute accent：材质统一交给
            // DWMWA_SYSTEMBACKDROP_TYPE（Mica / Acrylic），否则从深色亚克力
            // 切回登录页云母时会被残留的 accent 盖住。
            apply_accent_policy(hwnd, 0, 0);
            let value = backdrop.0;
            let _ = DwmSetWindowAttribute(
                handle,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &value as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            );
        }
        return kind;
    }

    // Windows 10：没有 Mica，统一走 ACCENT_ENABLE_ACRYLICBLURBEHIND。
    if build >= 17134 && kind != Backdrop::None {
        if dark {
            unsafe { apply_accent_policy(hwnd, 0, 0) };
        } else {
            // 浅色：AABBGGRR = A 0xCC + 白色 tint
            unsafe { apply_accent_policy(hwnd, 4, 0xCC_FF_FF_FF) };
        }
        return Backdrop::Acrylic;
    }
    Backdrop::None
}

#[cfg(not(windows))]
pub fn set_backdrop(_hwnd: isize, _kind: Backdrop, _dark: bool) -> Backdrop {
    Backdrop::None
}

/// 查看器（视频 / 图片）整窗铺黑时，DWM 边框的染色状态。
///
/// 0 = 还没设置过，1 = NONE（普通页面），2 = 查看器黑，3 = 系统不支持该属性。
#[cfg(windows)]
static VIEWER_BORDER: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// 查看器窗口的四角状态。
///
/// 0 = 还没设置过，1 = 系统默认圆角，2 = 直角，3 = 系统不支持该属性。
#[cfg(windows)]
static VIEWER_CORNERS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// 上次应用边框 / 四角时窗口的物理矩形（left, top, right, bottom）。
///
/// DWM 在窗口进出全屏、最大化、跨屏或 DPI 变化时会重建窗口框架，把
/// `DWMWA_BORDER_COLOR` / `DWMWA_WINDOW_CORNER_PREFERENCE` 重置回系统默认值。
/// 只按「查看器开 / 关」缓存就会漏掉这些重置：进全屏前染好的黑边被打回默认色，
/// 顶部那条 1px 亮线于是又冒出来（全屏播放时最明显）。窗口矩形一变就重设一次。
#[cfg(windows)]
static VIEWER_FRAME_RECT: std::sync::Mutex<Option<(i32, i32, i32, i32)>> =
    std::sync::Mutex::new(None);

/// 让下一帧重新应用查看器边框与四角（DWM 属性被系统重置后调用，例如换主题）。
#[cfg(windows)]
pub fn invalidate_viewer_border() {
    use std::sync::atomic::Ordering;
    // 系统不支持（3）就保持，别每次换主题都去撞一遍失败的 API。
    if VIEWER_BORDER.load(Ordering::Relaxed) != 3 {
        VIEWER_BORDER.store(0, Ordering::Relaxed);
    }
    if VIEWER_CORNERS.load(Ordering::Relaxed) != 3 {
        VIEWER_CORNERS.store(0, Ordering::Relaxed);
    }
    if let Ok(mut rect) = VIEWER_FRAME_RECT.lock() {
        *rect = None;
    }
}

#[cfg(not(windows))]
pub fn invalidate_viewer_border() {}

/// 媒体查看器打开时，把 DWM 那圈 1px 边框染成查看器底色；四角只在查看器
/// **全屏**（`fullscreen`）时才切成直角，窗口态保留系统默认圆角。
/// 关闭查看器时还原成透明边框 + 系统默认圆角。
///
/// 无边框窗口的客户区比窗口矩形少 1px（Win11 的 DWM border）。普通页面顶部是
/// 标题栏底色，这 1px 透明边看不出来；但查看器整窗铺满主题底色之后，顶部就会露出
/// 一条透出桌面的亮线，全屏播放时尤其明显。
/// DWM 边框在客户区之外，egui 画不到，只能改 `DWMWA_BORDER_COLOR`：
/// 打开查看器时染成和背景同色的查看器底色，关闭时还原 `DWMWA_COLOR_NONE`。
///
/// 四角同理：全屏查看器是整窗铺满的画面，DWM 默认的圆角会把底色切掉一块，四个角
/// 透出桌面；所以全屏期间用 `DWMWA_WINDOW_CORNER_PREFERENCE = DONOTROUND` 切成
/// 直角。窗口态的查看器不是整窗铺满——四周留出底色边、圆角外面是桌面/壁纸，和普通
/// 窗口一样保留系统圆角，退出全屏时立刻还原。
///
/// Windows 10 没有这两个属性（调用会失败），记下来不再每帧重试。
#[cfg(windows)]
pub fn set_viewer_border(hwnd: isize, active: bool, fullscreen: bool) {
    use std::sync::atomic::Ordering;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_DONOTROUND,
    };
    use windows::Win32::UI::Controls::MARGINS;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

    let handle = HWND(hwnd as *mut core::ffi::c_void);
    let mut rect = RECT::default();
    let geometry = match unsafe { GetWindowRect(handle, &mut rect) } {
        Ok(()) => Some((rect.left, rect.top, rect.right, rect.bottom)),
        Err(_) => None,
    };
    let geometry_changed = match geometry {
        Some(geometry) => {
            let mut previous = VIEWER_FRAME_RECT
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            previous.replace(geometry) != Some(geometry)
        }
        None => false,
    };

    let desired_border: u8 = if active { 2 } else { 1 };
    // 只有全屏查看器是整窗铺黑、必须直角（圆角会让四个角透出桌面）；
    // 窗口态查看器保留系统默认圆角。
    let cut_corners = viewer_cut_corners(active, fullscreen);
    let desired_corners: u8 = if cut_corners { 2 } else { 1 };
    let current_border = VIEWER_BORDER.load(Ordering::Relaxed);
    let current_corners = VIEWER_CORNERS.load(Ordering::Relaxed);
    // 两个属性都不受支持（Win10）：别再每帧撞失败的 API。
    if current_border == 3 && current_corners == 3 && !geometry_changed {
        return;
    }
    // 查看器开着时不走缓存：进出全屏是 winit 重建窗口框架的过程，DWM 会在
    // DwmSetWindowAttribute 之后才把属性重置回默认值（实际全屏后顶部那条 1px
    // 边又变回白线），只在状态变化那一帧设一次压不住。一次调用是微秒级，
    // 相对视频渲染可以忽略。
    let must_apply = active
        || geometry_changed
        || current_border != desired_border
        || current_corners != desired_corners;
    if !must_apply {
        return;
    }
    if std::env::var_os("TD_TRACE").is_some()
        && (geometry_changed
            || current_border != desired_border
            || current_corners != desired_corners)
    {
        eprintln!(
            "[border] active={active} fullscreen={fullscreen} cut_corners={cut_corners} geometry_changed={geometry_changed}"
        );
    }

    // 查看器底色取主题卡片底（theme::viewer_backdrop），DWM 边框不支持透明度，
    // 取它的 RGB 染上，和整窗底色无缝。
    // 舞台底半透明时 DWM 边框无法跟随透明度，直接不染色。
    let color: u32 = if active && crate::theme::viewer_backdrop().a() == 255 {
        let backdrop = crate::theme::viewer_backdrop();
        u32::from(backdrop.b()) << 16 | u32::from(backdrop.g()) << 8 | u32::from(backdrop.r())
    } else {
        DWMWA_COLOR_NONE
    };
    let result = unsafe {
        DwmSetWindowAttribute(
            handle,
            DWMWA_BORDER_COLOR,
            &color as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        )
    };
    VIEWER_BORDER.store(
        if result.is_ok() { desired_border } else { 3 },
        Ordering::Relaxed,
    );

    // 查看器期间也要保留 DWM 延伸边框（margins -1）：三个原生 caption 按钮就画在
    // 这圈延伸边框上，收回去（margins 0）整条标题栏连同按钮一起消失。顶部 1px 缝
    // 交给上面 DWMWA_BORDER_COLOR 染成查看器底色兜住。
    let margins = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    let _ = unsafe { DwmExtendFrameIntoClientArea(handle, &margins) };

    let corner = if cut_corners {
        DWMWCP_DONOTROUND
    } else {
        DWMWCP_DEFAULT
    };
    let result = unsafe {
        DwmSetWindowAttribute(
            handle,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        )
    };
    VIEWER_CORNERS.store(
        if result.is_ok() { desired_corners } else { 3 },
        Ordering::Relaxed,
    );
}

/// 查看器是否要把 DWM 四角切成直角：只有「查看器开着 + 处于全屏」才切，
/// 窗口态的查看器和普通页面一样保留系统圆角。
pub fn viewer_cut_corners(active: bool, fullscreen: bool) -> bool {
    active && fullscreen
}

#[cfg(not(windows))]
pub fn set_viewer_border(_hwnd: isize, _active: bool, _fullscreen: bool) {}

#[cfg(windows)]
static PREV_WNDPROC: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// 下一次 `WM_WINDOWPOSCHANGING` 要强制使用的窗口矩形（物理像素）。
///
/// winit 0.30.13 在 Windows 11 24H2 的混合 DPI 拖动里会走 `WM_DPICHANGED` 的
/// “conservative rect + 挪回新 DPI 显示器”分支；窗口跨过缩放边界时这一步可能把
/// 窗口判回旧显示器，触发下一次 DPI 变化并不断放大（上游 #4600 / #4694）。
/// 上游 master 的修法是 Windows 11 直接采用系统在 `lParam` 里给的 suggested rect。
/// 这里不改依赖，改为在 winit 处理 `WM_DPICHANGED` 时拦截它内部同步发出的
/// `WM_WINDOWPOSCHANGING`，把最终位置 / 尺寸改回 suggested rect；缩放因子仍由
/// winit 正常更新。
#[cfg(windows)]
static DPI_WINDOW_POS_OVERRIDE: std::sync::Mutex<Option<[i32; 4]>> = std::sync::Mutex::new(None);

/// 无边框窗口的缩放热区厚度（物理像素）。
///
/// 系统标准可缩放边框 = SM_CXSIZEFRAME + SM_CXPADDEDBORDER（150% DPI 下 5+6=11px），
/// 和资源管理器的缩放边手感一致；取不到 DPI 时退回 8px。
#[cfg(windows)]
fn resize_border_px(hwnd: windows::Win32::Foundation::HWND) -> i32 {
    use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows::Win32::UI::WindowsAndMessaging::{SM_CXPADDEDBORDER, SM_CXSIZEFRAME};

    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 {
            return 8;
        }
        let border = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi)
            + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
        border.max(4)
    }
}

#[cfg(windows)]
unsafe extern "system" fn caption_hit_test_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use core::ffi::c_void;
    use windows::Win32::Foundation::{LRESULT, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CAPTION_BUTTON_BOUNDS};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, GetWindowRect, IsZoomed, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION,
        HTCLIENT, HTCLOSE, HTLEFT, HTMAXBUTTON, HTMINBUTTON, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT,
        WINDOWPOS, WM_DPICHANGED, WM_NCHITTEST, WM_WINDOWPOSCHANGING, WNDPROC,
    };

    // winit 的 `WM_DPICHANGED` 分支会同步调用 `SetWindowPos`：先记下系统给的
    // suggested rect，再在随后进入的 `WM_WINDOWPOSCHANGING` 里覆盖 winit 算出的
    if msg == WM_DPICHANGED && dpi_override_enabled(build_number()) {
        if lparam.0 != 0 {
            let suggested = unsafe { *(lparam.0 as *const RECT) };
            if let Ok(mut slot) = DPI_WINDOW_POS_OVERRIDE.lock() {
                *slot = Some([
                    suggested.left,
                    suggested.top,
                    suggested.right,
                    suggested.bottom,
                ]);
            }
        }
    } else if msg == WM_WINDOWPOSCHANGING && lparam.0 != 0 {
        if let Ok(mut slot) = DPI_WINDOW_POS_OVERRIDE.lock() {
            if let Some(rect) = slot.take() {
                let window_pos = lparam.0 as *mut WINDOWPOS;
                // SAFETY: WM_WINDOWPOSCHANGING 的 lParam 按 Win32 契约就是
                // 可写的 WINDOWPOS*，且消息处理期间指针有效。
                unsafe { apply_dpi_window_pos_override(&mut *window_pos, rect) };
            }
        }
    }

    if msg == WM_NCHITTEST {
        // lParam 是屏幕坐标（低 16 位 x，高 16 位 y）
        let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;

        let mut window = RECT::default();
        let mut buttons = RECT::default();
        let buttons_ok = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_BUTTON_BOUNDS,
            &mut buttons as *mut _ as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
            && buttons.right > buttons.left;

        if GetWindowRect(hwnd, &mut window).is_ok() {
            let cx = x - window.left;
            let cy = y - window.top;
            let width = window.right - window.left;
            let height = window.bottom - window.top;

            // ① 四边 / 四角缩放：必须排在标题栏之前。
            //    DWM 边框被延伸到整个客户区后，系统默认 hit-test 对整窗返回
            //    HTCLIENT，自带的缩放边也一起没了；而顶边又正好落在 caption
            //    那条里，晚一步就被下面的 HTCAPTION 吃掉。这里自己按系统度量
            //    还原缩放热区（最大化时系统本来就没有缩放边，跳过）。
            if !IsZoomed(hwnd).as_bool() && cx >= 0 && cy >= 0 && cx < width && cy < height {
                let border = resize_border_px(hwnd);
                let left = cx < border;
                let right = cx >= width - border;
                let top = cy < border;
                let bottom = cy >= height - border;
                let code = match (left, right, top, bottom) {
                    (true, _, true, _) => HTTOPLEFT,
                    (true, _, _, true) => HTBOTTOMLEFT,
                    (_, true, true, _) => HTTOPRIGHT,
                    (_, true, _, true) => HTBOTTOMRIGHT,
                    (true, _, _, _) => HTLEFT,
                    (_, true, _, _) => HTRIGHT,
                    (_, _, true, _) => HTTOP,
                    (_, _, _, true) => HTBOTTOM,
                    _ => 0,
                };
                if code != 0 {
                    return LRESULT(code as isize);
                }
            }

            // ② 标题栏：原生最小化/最大化/关闭 + 空白处拖动
            if buttons_ok && cy >= buttons.top && cy < buttons.bottom {
                if cx >= buttons.left && cx < buttons.right {
                    // DWM 给的是一个整体区域，三个按钮等分
                    let btn_width = buttons.right - buttons.left;
                    let rel = cx - buttons.left;
                    let code = if rel * 3 < btn_width {
                        HTMINBUTTON
                    } else if rel * 3 < btn_width * 2 {
                        HTMAXBUTTON
                    } else {
                        HTCLOSE
                    };
                    return LRESULT(code as isize);
                }
                if cx >= 0 && cx < width {
                    // ③ egui 自绘的可点击控件（标题栏头像组 / emoji 状态 / 动态叠加）：
                    //    区间由 egui 每帧按布局同步过来，命中返回 HTCLIENT，否则会被
                    // HTCAPTION 吞成「拖动窗口」。对应data-tauri-drag-region-exclude。
                    if TITLEBAR_CLICK_ZONE_ON.load(std::sync::atomic::Ordering::Relaxed) {
                        let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                        let center_y = (buttons.top + buttons.bottom) as f32 * 0.5;
                        // 控件最高 28（emoji 状态 w-7 h-7）→ 中心上下各 14
                        let in_row = (cy as f32) >= center_y - 14.0 * scale
                            && (cy as f32) < center_y + 14.0 * scale;
                        let count = TITLEBAR_CLICK_ZONE_COUNT
                            .load(std::sync::atomic::Ordering::Relaxed)
                            as usize;
                        if in_row {
                            for zone in TITLEBAR_CLICK_ZONES.iter().take(count) {
                                let left = f32::from_bits(
                                    zone[0].load(std::sync::atomic::Ordering::Relaxed),
                                ) * scale;
                                let right = f32::from_bits(
                                    zone[1].load(std::sync::atomic::Ordering::Relaxed),
                                ) * scale;
                                if (cx as f32) >= left && (cx as f32) < right {
                                    return LRESULT(HTCLIENT as isize);
                                }
                            }
                        }
                    }
                    // 标题栏其余部分交给系统：拖动、双击最大化 / Aero Snap 都是原生行为。
                    // 这是 Windows 上标题栏拖动的唯一来源——egui 侧 title_bar 在
                    // native_caption 模式下不要再调 window::start_drag（那是第二条拖动路径）。
                    return LRESULT(HTCAPTION as isize);
                }
            }
        }
    }

    let prev = PREV_WNDPROC.load(std::sync::atomic::Ordering::Relaxed);
    let result = if prev == 0 {
        windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wparam, lparam)
    } else {
        let proc: WNDPROC = std::mem::transmute(prev);
        CallWindowProcW(proc, hwnd, msg, wparam, lparam)
    };
    // 缩放没变时 winit 会在 `WM_DPICHANGED` 里直接返回，不会发
    // `WM_WINDOWPOSCHANGING`；这里兜底清掉，避免污染下一次窗口操作。
    if msg == WM_DPICHANGED {
        if let Ok(mut slot) = DPI_WINDOW_POS_OVERRIDE.lock() {
            *slot = None;
        }
    }
    result
}

/// 系统 suggested rect，Windows 10 继续保留 winit 的 conservative rect 逻辑。
#[cfg(windows)]
fn dpi_override_enabled(build: u32) -> bool {
    build >= 22000
}

/// 把 winit 即将提交的窗口矩形替换成 `WM_DPICHANGED` 的 suggested rect。
///
/// `rect` 是 `[left, top, right, bottom]`（物理像素）；同时清掉 `SWP_NOMOVE` /
/// `SWP_NOSIZE`，否则 Windows 会忽略我们写入的新位置 / 尺寸。
#[cfg(windows)]
fn apply_dpi_window_pos_override(
    window_pos: &mut windows::Win32::UI::WindowsAndMessaging::WINDOWPOS,
    rect: [i32; 4],
) {
    use windows::Win32::UI::WindowsAndMessaging::{SET_WINDOW_POS_FLAGS, SWP_NOMOVE, SWP_NOSIZE};

    window_pos.x = rect[0];
    window_pos.y = rect[1];
    window_pos.cx = (rect[2] - rect[0]).max(1);
    window_pos.cy = (rect[3] - rect[1]).max(1);
    window_pos.flags = SET_WINDOW_POS_FLAGS(window_pos.flags.0 & !(SWP_NOMOVE.0 | SWP_NOSIZE.0));
}

/// 设置 SetWindowCompositionAttribute 的 accent 策略（亚克力模糊 + 自定 tint）。
///
/// `state`：4 = ACCENT_ENABLE_ACRYLICBLURBEHIND，0 = ACCENT_NORMAL（关闭）；
/// `gradient_color` 是 AABBGGRR 排列的 tint 色。
#[cfg(windows)]
unsafe fn apply_accent_policy(hwnd: isize, state: u32, gradient_color: u32) {
    use windows::core::s;
    use windows::core::w;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

    #[repr(C)]
    struct AccentPolicy {
        state: u32,
        flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }

    #[repr(C)]
    struct CompositionAttribData {
        attribute: u32,
        data: *mut core::ffi::c_void,
        size: usize,
    }

    // SetWindowCompositionAttribute 是 user32 的未文档化导出，
    // 没有 .lib 可直接链接，必须运行时 GetProcAddress。
    type SetCompositionFn = unsafe extern "system" fn(HWND, *mut CompositionAttribData) -> i32;

    let Ok(user32) = GetModuleHandleW(w!("user32.dll")) else {
        return;
    };
    let Some(addr) = GetProcAddress(user32, s!("SetWindowCompositionAttribute")) else {
        return;
    };
    let set_composition: SetCompositionFn = std::mem::transmute(addr);

    const WCA_ACCENT_POLICY: u32 = 19;

    let mut policy = AccentPolicy {
        state,
        flags: 2,
        gradient_color,
        animation_id: 0,
    };
    let mut data = CompositionAttribData {
        attribute: WCA_ACCENT_POLICY,
        data: &mut policy as *mut _ as *mut core::ffi::c_void,
        size: std::mem::size_of::<AccentPolicy>(),
    };
    set_composition(HWND(hwnd as *mut core::ffi::c_void), &mut data);
}

/// 系统 build 号。GetVersionEx 会被 manifest 谎报成 6.2，必须用 RtlGetVersion。
#[cfg(windows)]
fn build_number() -> u32 {
    #[repr(C)]
    struct OsVersionInfoExW {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd: [u16; 128],
        sp_major: u16,
        sp_minor: u16,
        suite_mask: u16,
        product_type: u8,
        reserved: u8,
    }

    extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfoExW) -> i32;
    }

    let mut info = OsVersionInfoExW {
        size: std::mem::size_of::<OsVersionInfoExW>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        csd: [0; 128],
        sp_major: 0,
        sp_minor: 0,
        suite_mask: 0,
        product_type: 0,
        reserved: 0,
    };
    unsafe { RtlGetVersion(&mut info) };
    info.build
}

/// 标题栏/窗口按钮所需的视口操作。
pub fn minimize(ctx: &eframe::egui::Context) {
    ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Minimized(true));
}

pub fn toggle_maximize(ctx: &eframe::egui::Context) {
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Maximized(!maximized));
}

pub fn close(ctx: &eframe::egui::Context) {
    ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Close);
}

/// 让 egui 接管拖动：只在「自绘标题栏」（`!native_caption`：Win10 / Linux / macOS）
/// 的响应上调用。
///
/// 原生标题栏（Win11：DWM 窗口按钮 + `caption_hit_test_proc` 的 `HTCAPTION`）不要调用：
/// 拖动 / 双击最大化 / Aero Snap / 触摸拖动都由系统处理，egui 侧再发一次
/// `ViewportCommand::StartDrag` 就是第二条拖动路径（触摸屏上轻点/轻微移动最明显）。
pub fn start_drag(ctx: &eframe::egui::Context) {
    ctx.send_viewport_cmd(eframe::egui::ViewportCommand::StartDrag);
}

#[cfg(test)]
mod tests {
    use super::viewer_cut_corners;

    #[cfg(windows)]
    use super::{apply_dpi_window_pos_override, dpi_override_enabled};
    #[cfg(windows)]
    use windows::Win32::UI::WindowsAndMessaging::{
        SET_WINDOW_POS_FLAGS, SWP_NOMOVE, SWP_NOSIZE, WINDOWPOS,
    };

    /// 只有「查看器开着 + 全屏」才把 DWM 四角切成直角；窗口态 / 关闭查看器都保留系统圆角。
    #[test]
    fn viewer_corners_square_only_when_fullscreen() {
        assert!(viewer_cut_corners(true, true));
        assert!(!viewer_cut_corners(true, false));
        assert!(!viewer_cut_corners(false, false));
        assert!(!viewer_cut_corners(false, true));
    }

    #[cfg(windows)]
    #[test]
    fn mixed_dpi_override_enabled_only_on_windows_11() {
        assert!(!dpi_override_enabled(19045));
        assert!(!dpi_override_enabled(21999));
        assert!(dpi_override_enabled(22000));
        assert!(dpi_override_enabled(26100));
    }

    /// `WM_DPICHANGED` 的 suggested rect 要覆盖 winit 已经算好的位置 / 尺寸，
    /// 并清掉会阻止 Windows 应用新几何的 NOMOVE / NOSIZE 标志。
    #[cfg(windows)]
    #[test]
    fn dpi_suggested_rect_overrides_pending_window_pos() {
        let mut window_pos = WINDOWPOS {
            x: -8,
            y: -8,
            cx: 1920,
            cy: 1080,
            flags: SET_WINDOW_POS_FLAGS(SWP_NOMOVE.0 | SWP_NOSIZE.0),
            ..Default::default()
        };

        apply_dpi_window_pos_override(&mut window_pos, [100, 200, 1200, 900]);

        assert_eq!(
            (window_pos.x, window_pos.y, window_pos.cx, window_pos.cy),
            (100, 200, 1100, 700)
        );
        assert_eq!(
            window_pos.flags.0 & (SWP_NOMOVE.0 | SWP_NOSIZE.0),
            0,
            "必须清掉 NOMOVE / NOSIZE，否则位置和尺寸不会生效"
        );
    }
}
