//! 应用前后台生命周期 → 媒体播放适配（Android）。
//!
//! Android 上，Activity 暂停 / 停止（按 Home、切到别的应用、息屏）后 eframe 会挂起窗口：
//! winit 不再派发重绘，`App::ui` 也不再执行。但 FFmpeg 的解封装 / 视频 / 音频输出线程
//! 还活着，视频就会在后台继续出声、继续解码。这里在 Java 主线程收到「所有 Activity 都已
//! 停止」时同步停住正在播放的 FFmpeg 播放器（只碰线程安全的共享时钟与 rodio 输出），
//! 回到前台后在 `App::ui` 开头取一次 `take_resumed()`，把会话状态一并落到暂停态，
//! 用户返回后看到的是暂停住的画面，而不是自动续播。
//!
//! 音乐播放器（rodio）不走这里：它要在后台继续播放，由 `smtc` 的系统媒体会话接管。
//!
//! 非 Android 平台没有这条生命周期（桌面窗口失焦不算后台），`on_background` /
//! `on_foreground` 没有调用点，`take_resumed()` 恒为 false。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
#[cfg(target_os = "android")]
use std::sync::Mutex;
use std::sync::OnceLock;

static BACKGROUND: AtomicBool = AtomicBool::new(false);
static RESUMED_PENDING: AtomicBool = AtomicBool::new(false);
/// Android 视频查看器本次查看期间是否点过旋转按钮（改过 requestedOrientation）。
/// 退出查看器时只有它为真才需要走 JNI 恢复 manifest 的 user 方向。
#[cfg(target_os = "android")]
static VIEWER_ORIENTATION_OVERRIDDEN: AtomicBool = AtomicBool::new(false);

/// egui 上下文：Android 返回键从 Java 主线程进来，需要靠它唤醒 UI 线程。
static UI_CONTEXT: OnceLock<eframe::egui::Context> = OnceLock::new();
/// Java 返回键只置这个标记；真正的返回动作在下一帧由 `App::handle_android_back` 执行。
static BACK_REQUESTED: AtomicBool = AtomicBool::new(false);
/// 上一帧 UI 是否有可返回的层级：Java 侧同步读取，决定吞掉返回键还是让任务退到后台。
static BACK_AVAILABLE: AtomicBool = AtomicBool::new(false);
/// Android 系统栏 / 刘海 inset（物理像素）：由 TdeeegActivity 的 WindowInsets 监听上报。
/// winit 0.30 对 InsetsChanged 只打 TODO，不转给 egui；API 35+ 强制 edge-to-edge 后
/// 必须由 App 自己把这些位置让出来，否则标题栏会压在状态栏下面。
static INSET_LEFT: AtomicI32 = AtomicI32::new(0);
static INSET_TOP: AtomicI32 = AtomicI32::new(0);
static INSET_RIGHT: AtomicI32 = AtomicI32::new(0);
static INSET_BOTTOM: AtomicI32 = AtomicI32::new(0);
/// Android 稳定顶部 inset（物理像素）：不受状态栏显隐影响（API 30+ 忽略可见性；
/// 旧版 stableInsetTop）。视频查看器隐藏状态栏时实时 `INSET_TOP` 会变 0，信息卡仍按这个
/// 高度避让，避免唤出控制层时先顶到最上再被状态栏顶下去。0 = 未上报（回落实时 top）。
static STABLE_TOP: AtomicI32 = AtomicI32::new(0);
/// Android 输入法高度（物理像素，含导航栏区域）：API 30+ 来自 WindowInsets.Type.ime()，
/// 旧版本由 systemWindowInsetBottom 减导航栏得到。键盘弹起时整个界面缩到键盘上方。
static INSET_IME_BOTTOM: AtomicI32 = AtomicI32::new(0);
/// Android 输入法桥：上一帧是否有 TextEdit 持焦。只在焦点真发生变化时请求 / 收起键盘。
#[cfg(target_os = "android")]
static IME_BRIDGE_FOCUSED: AtomicBool = AtomicBool::new(false);

/// Android 技能文件选择器回传结果（Kotlin 在后台线程调用后写入，UI 线程每帧取走）。
#[cfg(target_os = "android")]
#[derive(Debug, Clone, Default)]
pub struct AndroidSkillPickResult {
    /// Kotlin 写入缓存目录的临时文件路径（Rust 导入技能目录后删除）。
    pub paths: Vec<String>,
    /// Kotlin 侧直接跳过的数量（非 .md / 读取失败 / 过大等）。
    pub skipped: usize,
    /// 错误码：空 = 正常；launch_failed / mkdir_failed 等。
    pub error: String,
}

#[cfg(target_os = "android")]
enum AndroidSkillPickState {
    Idle,
    Picking,
    Done(AndroidSkillPickResult),
}

#[cfg(target_os = "android")]
static SKILL_PICK: Mutex<AndroidSkillPickState> = Mutex::new(AndroidSkillPickState::Idle);

#[cfg(target_os = "android")]
fn skill_pick_state() -> std::sync::MutexGuard<'static, AndroidSkillPickState> {
    match SKILL_PICK.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// App 建好 egui 上下文后登记（桌面也登记，返回键入口只存在于 Android）。
pub fn set_ui_context(ctx: &eframe::egui::Context) {
    let _ = UI_CONTEXT.set(ctx.clone());
}

/// 后台线程完成需要界面可见的工作（如音频设备初始化）后唤醒 UI 线程。
pub fn wake_ui() {
    if let Some(ctx) = UI_CONTEXT.get() {
        ctx.request_repaint();
    }
}

/// 是否应该吞掉这次 Android 返回键（上一帧 UI 有可返回层级）。
pub fn back_available() -> bool {
    BACK_AVAILABLE.load(Ordering::Acquire)
}

/// 每帧刷新「返回键是否有事可做」；由 `App::ui` 调用。
pub fn set_back_available(available: bool) {
    BACK_AVAILABLE.store(available, Ordering::Release);
}

/// Java 返回键：置一次性标记并唤醒 UI 线程；返回值只报告上一帧是否仍有可返回层级
/// （Kotlin 侧不再据此决定 finish，真正动作统一由下一帧 Rust 执行）。
///
/// 这里不能直接操作 `App`（状态归 UI 线程独占），真正的逐级返回在下一帧执行。
pub fn request_back() -> bool {
    BACK_REQUESTED.store(true, Ordering::Release);
    if let Some(ctx) = UI_CONTEXT.get() {
        ctx.request_repaint();
    }
    back_available()
}

/// 取走「Android 返回键」的一次性标记（UI 线程每帧开头调用）。
pub fn take_back_requested() -> bool {
    BACK_REQUESTED.swap(false, Ordering::AcqRel)
}

/// Android 系统栏 / 刘海 / 输入法 inset（物理像素），由 TdeeegActivity 上报。
/// `bottom` 只算系统栏 / 刘海；输入法高度单独放进 `ime_bottom`。
pub fn set_system_insets(left: i32, top: i32, right: i32, bottom: i32, ime_bottom: i32) {
    INSET_LEFT.store(left.max(0), Ordering::Release);
    INSET_TOP.store(top.max(0), Ordering::Release);
    INSET_RIGHT.store(right.max(0), Ordering::Release);
    INSET_BOTTOM.store(bottom.max(0), Ordering::Release);
    INSET_IME_BOTTOM.store(ime_bottom.max(0), Ordering::Release);
    if let Some(ctx) = UI_CONTEXT.get() {
        ctx.request_repaint();
    }
}

/// 记录 Android 稳定顶部 inset（物理像素，不受状态栏显隐影响）；由 TdeeegActivity 的
/// WindowInsets 监听经 `nativeSetStableTop` 上报。负数当 0（回落实时 top）。
pub fn set_stable_top(top: i32) {
    STABLE_TOP.store(top.max(0), Ordering::Release);
    if let Some(ctx) = UI_CONTEXT.get() {
        ctx.request_repaint();
    }
}

/// 系统栏 inset 换算成 egui 逻辑点（left/top/right/bottom）。ppp 非法时按 1 处理。
pub fn system_insets_points(ppp: f32) -> (f32, f32, f32, f32) {
    let ppp = if ppp.is_finite() && ppp > 0.01 {
        ppp
    } else {
        1.0
    };
    (
        INSET_LEFT.load(Ordering::Acquire) as f32 / ppp,
        INSET_TOP.load(Ordering::Acquire) as f32 / ppp,
        INSET_RIGHT.load(Ordering::Acquire) as f32 / ppp,
        INSET_BOTTOM.load(Ordering::Acquire) as f32 / ppp,
    )
}

/// 稳定顶部 inset 换算成 egui 逻辑点：不受状态栏显隐影响的顶部避让高度。
///
/// Android 视频查看器隐藏控制 UI 时会隐藏状态栏（实时 top 变 0），信息卡仍要按状态栏
/// 高度避开图标，否则唤回时先顶到最上面、状态栏出现后才往下跳。未上报（稳定 top 为 0）
/// 时回落到实时 inset top；桌面没有系统栏上报，恒为 0。ppp 非法时按 1 处理。
pub fn stable_top_inset_points(ppp: f32) -> f32 {
    let ppp = if ppp.is_finite() && ppp > 0.01 {
        ppp
    } else {
        1.0
    };
    let stable = STABLE_TOP.load(Ordering::Acquire);
    let top = if stable > 0 {
        stable
    } else {
        INSET_TOP.load(Ordering::Acquire)
    };
    top as f32 / ppp
}

/// Android 输入法高度（逻辑点）。键盘收起时为 0。
pub fn ime_inset_points(ppp: f32) -> f32 {
    let ppp = if ppp.is_finite() && ppp > 0.01 {
        ppp
    } else {
        1.0
    };
    INSET_IME_BOTTOM.load(Ordering::Acquire) as f32 / ppp
}

/// 输入法实际要占用的底部高度（逻辑点）：等价于键盘高度与底部导航栏高度的较大者
///（部分系统版本的 IME inset 不含导航栏区域）；键盘收起时恒为 0。
pub fn ime_reserved_points(ppp: f32) -> f32 {
    let ime = ime_inset_points(ppp);
    if ime > 0.5 {
        ime.max(system_insets_points(ppp).3)
    } else {
        0.0
    }
}

/// 通知 Android 系统栏切换图标明暗（`dark = true` 深色背景 → 浅色图标）。
///
/// 只在状态变化时真正走 JNI：UI 线程每帧可以无脑调用。桌面端是 no-op。
pub fn sync_system_bar_appearance(dark: bool) {
    #[cfg(target_os = "android")]
    {
        static LAST: AtomicI32 = AtomicI32::new(-1);
        let next = i32::from(dark);
        if LAST.swap(next, Ordering::AcqRel) != next {
            if let Err(error) = android_bar::set_dark(dark) {
                eprintln!("[android] 系统栏图标明暗切换失败：{error}");
            }
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = dark;
}

/// 视频查看器是否应保持 Android 顶部状态栏可见（纯逻辑，桌面单测可覆盖）。
///
/// 只有「视频查看器打开且控制 UI 隐藏」才隐藏状态栏；打开初态 `ui_visible=true`、控制 UI
/// 显示、图片查看器（调用方传 `video_viewer_open=false`）、查看器关闭 / 非查看器都保持可见。
pub fn video_viewer_status_bar_visible(video_viewer_open: bool, ui_visible: bool) -> bool {
    !(video_viewer_open && !ui_visible)
}

/// 视频查看器控制 UI 显隐 → Android 顶部状态栏显隐联动（每帧由 `App::ui` 开头调用一次）。
///
/// 期望值只在变化时真正走 JNI（与 `sync_system_bar_appearance` 同一模式）；桌面 no-op。
/// 视频查看器不在前台时，顺带把查看期间改过的屏幕方向恢复成 manifest 的 user 方向
///（只有真的点过旋转才走 JNI，见 `restore_viewer_orientation`）。
pub fn sync_video_viewer_status_bar(video_viewer_open: bool, ui_visible: bool) {
    #[cfg(target_os = "android")]
    {
        if !video_viewer_open {
            restore_viewer_orientation();
        }
        static LAST: AtomicI32 = AtomicI32::new(-1);
        let visible = video_viewer_status_bar_visible(video_viewer_open, ui_visible);
        let next = i32::from(visible);
        if LAST.swap(next, Ordering::AcqRel) != next {
            if let Err(error) = android_bar::set_status_bar_visible(visible) {
                eprintln!("[android] 状态栏显隐切换失败：{error}");
            }
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = (video_viewer_open, ui_visible);
}

/// Android 视频查看器的旋转按钮：按当前方向在竖屏 ↔ 横屏之间切换。桌面 no-op。
///
/// 成功调过 Kotlin `toggleOrientation()` 后记下标记，退出查看器时才需要恢复 manifest 的
/// `SCREEN_ORIENTATION_USER`（见 `restore_viewer_orientation`）。
pub fn toggle_orientation() {
    #[cfg(target_os = "android")]
    match android_bar::toggle_orientation() {
        Ok(()) => VIEWER_ORIENTATION_OVERRIDDEN.store(true, Ordering::Release),
        Err(error) => eprintln!("[android] 切换横竖屏失败：{error}"),
    }
}

/// 退出视频查看器（或不再处于视频查看器）后恢复 manifest 的 `SCREEN_ORIENTATION_USER`。
///
/// 只有本次查看期间真的切过方向才走 JNI；`swap(false)` 保证每个旋转会话只恢复一次，
/// 反复调用（每帧的同步路径）不会产生 JNI 调用。桌面 no-op。
pub fn restore_viewer_orientation() {
    #[cfg(target_os = "android")]
    if VIEWER_ORIENTATION_OVERRIDDEN.swap(false, Ordering::AcqRel) {
        if let Err(error) = android_bar::restore_orientation() {
            eprintln!("[android] 恢复屏幕方向失败：{error}");
        }
    }
}

/// Kotlin `ImeBridgeView` 的 `InputConnection` 转过来的输入事件。
///
/// winit 0.30 的 Android NativeActivity 后端只把原生 `KeyEvent` 送进事件循环，
/// 软键盘通过 `InputConnection` 提交的文本（字母、词语组合、中文候选、自动纠错等）
/// 根本进不了 winit——只有部分输入法对数字 / 符号退化发送按键事件时才能打出来。
/// Kotlin 侧把一个 1×1 的可聚焦 View 挂到窗口上作为 IME 编辑目标，把
/// `setComposingText` / `commitText` / `deleteSurroundingText` / `performEditorAction`
/// 经 JNI 转成这里的队列；Rust 在下一帧开头把它们注入 egui 的输入事件。
#[cfg(target_os = "android")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AndroidImeEvent {
    /// 已确定的文本（英文单词 / 中文候选 / 粘贴 / 表情等）。
    Commit(String),
    /// 组合中的预编辑文本；空串表示取消当前组合。
    Preedit(String),
    /// 删除光标前 N 个码点（退格）。
    DeleteBefore(usize),
    /// 删除光标后 N 个码点（前向删除）。
    DeleteAfter(usize),
    /// `deleteSurroundingText` / `deleteSurroundingTextInCodePoints`：
    /// 计数单位分别是 UTF-16 code unit / Unicode scalar，不是字素簇。
    DeleteSurrounding {
        before: usize,
        after: usize,
        code_points: bool,
    },
    /// 回车 / 输入法动作键。
    Enter,
    /// 输入法发送的方向 / 导航键（见 Kotlin `ImeBridgeView` 的映射常量）。
    Key(u8),
}

#[cfg(target_os = "android")]
static ANDROID_IME_EVENTS: Mutex<Vec<AndroidImeEvent>> = Mutex::new(Vec::new());

/// Kotlin 输入法桥发来的事件入队并唤醒 UI 线程（由 Java 主线程调用）。
#[cfg(target_os = "android")]
pub fn push_android_ime_event(event: AndroidImeEvent) {
    {
        let mut queue = ANDROID_IME_EVENTS
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        queue.push(event);
    }
    if let Some(ctx) = UI_CONTEXT.get() {
        ctx.request_repaint();
    }
}

/// 取走当前排队的 Android 输入法事件（FIFO、一次性）。
#[cfg(target_os = "android")]
fn take_android_ime_events() -> Vec<AndroidImeEvent> {
    let mut queue = ANDROID_IME_EVENTS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    std::mem::take(&mut *queue)
}

/// 每帧只取一条会修改文本的 IME 事件，保证下一条事件使用已经更新过的草稿 / 选区。
#[cfg(target_os = "android")]
fn take_next_android_ime_event() -> (Option<AndroidImeEvent>, bool) {
    let mut queue = ANDROID_IME_EVENTS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if queue.is_empty() {
        return (None, false);
    }
    let event = queue.remove(0);
    (Some(event), !queue.is_empty())
}

#[cfg(target_os = "android")]
fn android_ime_key_event(key: eframe::egui::Key) -> eframe::egui::Event {
    eframe::egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: eframe::egui::Modifiers::NONE,
    }
}

/// 把一条 Kotlin 输入法桥事件翻译成 egui 输入事件。
///
/// 文本走 `Event::Ime`（而不是 `Event::Text`）：`TextEdit` 只有在 IME `Commit` 时才会
/// 清掉先前的预编辑区间；`Text` 会把预编辑文本和提交文本叠在一起。回车 / 退格走
/// `Event::Key`；`deleteSurroundingText` 的 UTF-16 / codepoint 计数按当前输入框文本
/// 换算成字素簇覆盖的 scalar 数，再交给 `ComposerBuffer` 做原子删除。
#[cfg(target_os = "android")]
fn android_ime_event_to_egui(
    ctx: &eframe::egui::Context,
    event: AndroidImeEvent,
    composer_focused: bool,
) -> Vec<eframe::egui::Event> {
    use eframe::egui::{Event, ImeEvent, Key};
    match event {
        AndroidImeEvent::Commit(text) => {
            if text.is_empty() {
                Vec::new()
            } else if text == "\n" || text == "\r" || text == "\r\n" {
                vec![android_ime_key_event(Key::Enter)]
            } else {
                vec![Event::Ime(ImeEvent::Commit(text))]
            }
        }
        AndroidImeEvent::Preedit(text) => vec![Event::Ime(ImeEvent::Preedit {
            text,
            active_range_chars: None,
        })],
        AndroidImeEvent::DeleteBefore(count) => {
            vec![android_ime_key_event(Key::Backspace); count.max(1)]
        }
        AndroidImeEvent::DeleteAfter(count) => {
            vec![android_ime_key_event(Key::Delete); count.max(1)]
        }
        AndroidImeEvent::DeleteSurrounding {
            before,
            after,
            code_points,
        } => {
            let (before_chars, after_chars) = if composer_focused {
                if let Some((draft, range)) =
                    crate::ui::pages::message::input::composer_ime_snapshot(ctx)
                {
                    crate::data::text::surrounding_delete_chars(
                        &draft,
                        range,
                        before,
                        after,
                        code_points,
                    )
                } else {
                    (before, after)
                }
            } else {
                (before, after)
            };
            if before_chars == 0 && after_chars == 0 {
                Vec::new()
            } else {
                vec![Event::Ime(ImeEvent::DeleteSurrounding {
                    before_chars,
                    after_chars,
                })]
            }
        }
        AndroidImeEvent::Enter => vec![android_ime_key_event(Key::Enter)],
        AndroidImeEvent::Key(code) => {
            let key = match code {
                0 => Key::ArrowLeft,
                1 => Key::ArrowRight,
                2 => Key::ArrowUp,
                3 => Key::ArrowDown,
                4 => Key::Home,
                5 => Key::End,
                6 => Key::Tab,
                7 => Key::Escape,
                _ => return Vec::new(),
            };
            vec![android_ime_key_event(key)]
        }
    }
}

/// 每帧开头把 Android 输入法桥排队的事件注入本帧 egui 输入（桌面 no-op）。
///
/// 只在有 TextEdit 持焦时消费：焦点已经离开（用户点了空白 / 弹窗关闭）时残留的
/// 提交文本直接丢弃，避免下一帧把旧输入写进别的输入框。事件在 UI 绘制之前放进
/// `InputState.events`，本帧稍后绘制的 TextEdit 会在自己的事件循环里读到它们。
pub fn inject_android_ime_events(ctx: &eframe::egui::Context) {
    #[cfg(target_os = "android")]
    {
        if !ctx.text_edit_focused() {
            let _ = take_android_ime_events();
            return;
        }
        let (event, has_more) = take_next_android_ime_event();
        let Some(event) = event else {
            return;
        };
        let composer_focused = ctx
            .data(|data| {
                data.get_temp::<eframe::egui::Id>(
                    crate::ui::pages::message::input::composer_field_key(),
                )
            })
            .is_some_and(|field_id| ctx.memory(|memory| memory.has_focus(field_id)));
        let events = android_ime_event_to_egui(ctx, event, composer_focused);
        if !events.is_empty() {
            ctx.input_mut(|input| input.events.extend(events));
        }
        if has_more {
            ctx.request_repaint();
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = ctx;
}

/// 主动重新请求 Android 输入法弹出（输入框每次被点都调用）。桌面端是 no-op。
///
/// egui-winit 只在 IME 允许状态 false→true 时调 `showSoftInput`；系统返回键收起键盘后
/// 焦点还在 TextEdit 上，之后反复点输入框不会再次触发。这里直接调 Kotlin 侧
/// `TdeeegActivity.showSoftKeyboard()`：它先让 1×1 的 `ImeBridgeView` 拿到焦点
/// （这样输入法才会走 `InputConnection` 而不是只发原生 KeyEvent），再请求软键盘。
pub fn show_soft_keyboard() {
    #[cfg(target_os = "android")]
    {
        if let Err(error) = android_bar::show_soft_keyboard() {
            eprintln!("[android] 重新弹出输入法失败：{error}");
        }
    }
}

/// 收起 Android 输入法并清掉 `ImeBridgeView` 的焦点（TextEdit 失焦时调用）。桌面 no-op。
pub fn hide_soft_keyboard() {
    #[cfg(target_os = "android")]
    {
        if let Err(error) = android_bar::hide_soft_keyboard() {
            eprintln!("[android] 收起输入法失败：{error}");
        }
    }
}

/// 本帧是否发生了一次落在「当前聚焦控件」矩形内的主指针按下。
///
/// egui 每次按下都会给被点的 TextEdit `request_focus`（并清掉别处的焦点），所以帧尾
/// `focused()` 就是本次点中的输入框；再确认按下点落在它的矩形内，就能把「点中输入框」
/// 和「点空白 / 按钮」区分开：点空白时 egui 已经把焦点交还，`focused()` 为 None。
#[cfg(target_os = "android")]
fn pointer_press_in_focused_widget(ctx: &eframe::egui::Context) -> bool {
    if !ctx.text_edit_focused() {
        return false;
    }
    let Some(press) = ctx.input(|input| {
        input.events.iter().find_map(|event| match event {
            eframe::egui::Event::PointerButton {
                pos,
                button: eframe::egui::PointerButton::Primary,
                pressed: true,
                ..
            } => Some(*pos),
            _ => None,
        })
    }) else {
        return false;
    };
    let Some(focused) = ctx.memory(|memory| memory.focused()) else {
        return false;
    };
    ctx.read_response(focused)
        .is_some_and(|response| response.rect.contains(press))
}

/// 键盘当前未显示（IME inset 为 0）且本帧点中了聚焦输入框时，才需要主动重新请求软键盘。
///
/// 键盘已经显示时再调 `showSoftInput` 会让部分输入法重复弹起 / 闪一下；同一输入框
/// 重复点击只应保持键盘现状，不能反复「打开」。拆成纯函数便于单测允许 / 拒绝两侧。
#[cfg(target_os = "android")]
fn should_ask_software_keyboard(pressed_on_focused_input: bool, ime_visible: bool) -> bool {
    pressed_on_focused_input && !ime_visible
}

#[cfg(target_os = "android")]
fn ime_press_interrupt_id() -> eframe::egui::Id {
    eframe::egui::Id::unique("tdeeeg-android-ime-press-interrupt")
}

/// 记录「本帧按在聚焦输入框内」：`output_hook` 据此抑制 egui 的 `interrupt_ime`。
///
/// egui 的 TextEdit 在每次按下（包括已聚焦的同一输入框）都会 `interrupt_ime()`，
/// egui-winit 收到 `should_interrupt_composition` 后会执行 `set_ime_allowed(false)` +
/// `set_ime_allowed(true)` = `hideSoftInput` + `showSoftInput`；键盘已显示时这表现为
/// 「重复点击 → 输入法关了再开 / 重复打开」。重新显示已经由 `handle_text_press_ime`
/// 在键盘确实隐藏时负责，这里把同一帧的中断标记清掉。
#[cfg(target_os = "android")]
fn set_ime_press_interrupt(ctx: &eframe::egui::Context, pressed: bool) {
    ctx.data_mut(|data| data.insert_temp(ime_press_interrupt_id(), pressed));
}

/// 取走并清除上一帧记录的输入法中断抑制标记（`App::output_hook` 调用）。
#[cfg(target_os = "android")]
pub fn take_ime_press_interrupt(ctx: &eframe::egui::Context) -> bool {
    ctx.data_mut(|data| {
        data.remove_temp::<bool>(ime_press_interrupt_id())
            .unwrap_or(false)
    })
}

/// 帧尾统一处理「点中输入框」的 Android 输入法行为（桌面 no-op）。
///
/// 1. 全部 TextEdit 通用（设置页 / 搜索框 / 弹窗 / 聊天输入条）：系统返回键收起键盘后焦点
///    还在输入框上，再点它时 egui-winit 的「允许 IME」状态没有变化，不会重新 `showSoftInput`；
///    键盘确认隐藏（IME inset 为 0）时由这里补一次 `show_soft_keyboard()`。
/// 2. 键盘已经显示时重复点击输入框 / 在同一输入框里换光标，不再重复请求键盘，
///    并让 `App::output_hook` 清掉本帧的 `should_interrupt_composition`，避免 hide+show。
pub fn handle_text_press_ime(ctx: &eframe::egui::Context) {
    #[cfg(target_os = "android")]
    {
        let pressed = pointer_press_in_focused_widget(ctx);
        set_ime_press_interrupt(ctx, pressed);
        let suppress =
            crate::ui::pages::message::input::composer_touch::suppresses_soft_keyboard(ctx);
        let ime_visible = ime_inset_points(ctx.pixels_per_point()) > 0.5;
        // 新聚焦的输入框由帧尾 `sync_ime_bridge` 统一请求键盘（只请求一次）；
        // 这里只处理「已经在输入框上，但键盘被系统返回键收起后再次点中」。
        if !suppress
            && IME_BRIDGE_FOCUSED.load(Ordering::Acquire)
            && should_ask_software_keyboard(pressed, ime_visible)
        {
            show_soft_keyboard();
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = ctx;
}

/// 帧尾同步 Android 输入法桥的焦点状态（桌面 no-op）。
///
/// TextEdit 获得焦点 → 请求键盘并让 `ImeBridgeView` 成为输入法的编辑目标；
/// TextEdit 失焦 → 收起键盘、清掉桥的焦点并丢弃残留输入事件。
pub fn sync_ime_bridge(ctx: &eframe::egui::Context) {
    #[cfg(target_os = "android")]
    {
        let focused = ctx.text_edit_focused();
        let was = IME_BRIDGE_FOCUSED.load(Ordering::Acquire);
        let suppress =
            crate::ui::pages::message::input::composer_touch::suppresses_soft_keyboard(ctx);
        if focused && !was {
            if !suppress {
                show_soft_keyboard();
                IME_BRIDGE_FOCUSED.store(true, Ordering::Release);
            }
        } else if !focused && was {
            IME_BRIDGE_FOCUSED.store(false, Ordering::Release);
            hide_soft_keyboard();
            let _ = take_android_ime_events();
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = ctx;
}

/// 上一帧的键盘高度 / 聚焦输入框：用来识别「键盘刚弹起 / 换高」与「键盘已显示时换了一个
/// 输入框」，只在那一刻把被挡住的输入框滚回可视区，之后不再跟用户的手动滚动较劲。
#[derive(Clone, Copy, Default)]
struct ImeRevealState {
    ime: f32,
    focused: Option<eframe::egui::Id>,
}

fn ime_reveal_state_id() -> eframe::egui::Id {
    eframe::egui::Id::unique("tdeeeg-ime-reveal-state")
}

fn ime_reveal_pending_id() -> eframe::egui::Id {
    eframe::egui::Id::unique("tdeeeg-ime-reveal-pending")
}

/// 键盘弹起后，焦点输入框可能被键盘盖到滚动区可视区之外。
///
/// egui 的 `TextEdit` 只在自身矩形可见时才写出 `IMEOutput`（文字光标 / 输入法位置）。
/// 被滚出可视区后它不再写，egui-winit 就会把「允许 IME」从 true 翻成 false、`hideSoftInput`
/// 收起刚弹出的键盘；下一帧键盘收起、输入框又可见、再次弹出——表现为键盘闪一下就消失。
///
/// 在包含该输入框的 `ScrollArea` 内容闭包里调用：键盘刚弹起 / 换高，或键盘已显示时换到
/// 另一个输入框，且该输入框落在可视区下沿（键盘上沿）之下时，把它滚回可视区（无动画）。
/// 滚动生效前的一两帧（ScrollArea 的偏移更新与下一帧排版）输入框仍被裁掉，由
/// `keep_ime_output` 沿用上一帧的 IME 输出兜住；输入框重新可见后请求自动结束。之后用户
/// 手动滚走输入框不拉回（键盘按 egui-winit 的默认行为收起）。桌面恒为 no-op。
pub fn keep_focused_input_above_keyboard(ui: &eframe::egui::Ui) {
    let ctx = ui.ctx();
    let ime = ime_inset_points(ctx.pixels_per_point());
    let focused = if ctx.text_edit_focused() {
        ctx.memory(|memory| memory.focused())
    } else {
        None
    };
    let previous = ctx.data_mut(|data| {
        let previous = data
            .get_temp::<ImeRevealState>(ime_reveal_state_id())
            .unwrap_or_default();
        data.insert_temp(ime_reveal_state_id(), ImeRevealState { ime, focused });
        previous
    });
    let Some(focused) = focused else {
        return;
    };
    if ime <= 0.5 {
        return;
    }
    let keyboard_opened = ime > previous.ime + 0.5;
    let focus_moved = previous.focused != Some(focused);
    if !(keyboard_opened || focus_moved) {
        return;
    }
    let Some(response) = ctx.read_response(focused) else {
        return;
    };
    // 只处理落在本层滚动区里的输入框：弹窗 / 下拉的输入框在别的 Layer，不能滚背后页面。
    if response.layer_id != ui.layer_id() {
        return;
    }
    let rect = response.rect;
    if !(rect.is_finite() && rect.is_positive()) {
        return;
    }
    // 滚动区的可视区下沿：页面把上沿扩到了页头顶（内容可滚到遮罩后面），下沿仍是
    // 键盘上沿（`App::ui` 先让出输入法面板，页面才拿到这块高度）。
    if rect.bottom() > ui.clip_rect().bottom() + 0.5 {
        ui.scroll_to_rect_animation(rect, None, eframe::egui::style::ScrollAnimation::none());
        // 本帧输入框仍被裁掉（`TextEdit` 不会写 IMEOutput），由输出钩子沿用上一帧的
        // IME 输出兜住，别让 egui-winit 在滚动生效前收起键盘。
        ctx.data_mut(|data| data.insert_temp(ime_reveal_pending_id(), true));
    }
}

/// `keep_focused_input_above_keyboard` 已请求把输入框滚回可视区、但输入框这一帧仍被裁掉：
/// 沿用上一帧的 `IMEOutput`，避免「输入框被键盘挡住 → IME 输出消失 → egui-winit 收起
/// 键盘 → 输入框又可见 → 键盘再次弹出」的闪烁。没有待兑现的滚动请求、或已失焦时返回
/// `None`，不拦着 egui-winit 按常规收起键盘（例如用户自己把输入框滚走、或点了别处失焦）。
#[cfg(target_os = "android")]
fn keep_ime_output_for_reveal(
    platform_ime: Option<eframe::egui::output::IMEOutput>,
    text_edit_focused: bool,
    reveal_pending: bool,
    last: &mut Option<eframe::egui::output::IMEOutput>,
) -> Option<eframe::egui::output::IMEOutput> {
    if let Some(ime) = platform_ime {
        *last = Some(ime);
        return Some(ime);
    }
    if text_edit_focused && reveal_pending {
        return *last;
    }
    if !text_edit_focused {
        *last = None;
    }
    None
}

/// Android `App::output_hook`：兑现 `keep_focused_input_above_keyboard` 的滚动请求。
/// 桌面 no-op。
#[cfg(target_os = "android")]
pub fn keep_ime_output(ctx: &eframe::egui::Context, output: &mut eframe::egui::FullOutput) {
    static LAST_IME: Mutex<Option<eframe::egui::output::IMEOutput>> = Mutex::new(None);
    let mut last = LAST_IME.lock().unwrap_or_else(|poison| poison.into_inner());
    let focused = ctx.text_edit_focused();
    if let Some(ime) = output.platform_output.ime {
        // 输入框这一帧可见（自己写出了 IME 输出，带上了最新光标位置）：滚动已到位，
        // 请求结束。
        *last = Some(ime);
        ctx.data_mut(|data| {
            data.remove_temp::<bool>(ime_reveal_pending_id());
        });
        return;
    }
    // 滚动请求发出后、输入框回到可视区之前（ScrollArea 的偏移下一帧才反映到排版上）：
    // 请求一直挂到输入框重新写出 IME 输出为止，期间沿用上一帧输出。
    let reveal_pending = ctx.data_mut(|data| {
        data.get_temp::<bool>(ime_reveal_pending_id())
            .unwrap_or(false)
    });
    output.platform_output.ime = keep_ime_output_for_reveal(
        output.platform_output.ime,
        focused,
        reveal_pending,
        &mut last,
    );
    if !focused {
        // 已失焦：放弃还没兑现的滚动请求，不拦着键盘收起。
        ctx.data_mut(|data| {
            data.remove_temp::<bool>(ime_reveal_pending_id());
        });
    }
}

/// 应用当前是否在后台（Android：所有 Activity 都已停止）。其它平台恒为 false。
pub fn is_background() -> bool {
    BACKGROUND.load(Ordering::Acquire)
}

/// 应用进入后台（Android 由 `TdeeegApp` 的 Activity 生命周期回调在 Java 主线程调用）。
pub fn on_background() {
    if BACKGROUND.swap(true, Ordering::AcqRel) {
        return;
    }
    // 视频 / 查看器里的音频：立刻停住共享时钟与 rodio 输出。Activity 暂停后 eframe 不再跑
    // App::ui，等不到下一帧再处理，所以这里只碰线程安全的共享控制柄。
    crate::tdlib::media::ffmpeg_player::pause_for_background();
    // 音乐要接着放：叫醒后台音乐 worker，由它从帧尾停车位接管 MusicPlayerState
    // （tick、应用系统媒体按钮命令、更新通知 / 锁屏卡片）。
    crate::ui::pages::music_player::on_app_background();
}

/// 应用回到前台。下一次 `App::ui` 开头会通过 `take_resumed()` 取到一次性通知。
pub fn on_foreground() {
    if !BACKGROUND.swap(false, Ordering::AcqRel) {
        return;
    }
    RESUMED_PENDING.store(true, Ordering::Release);
    // 让后台音乐 worker 尽快把播放器交还停车位（App::ui 开头会等它）。
    crate::ui::pages::music_player::on_app_foreground();
}

/// 取走「从后台回来」的一次性通知（UI 线程每帧开头调用）。
pub fn take_resumed() -> bool {
    RESUMED_PENDING.swap(false, Ordering::AcqRel)
}

/// Kotlin `TdeeegApp` 的 Activity 生命周期回调：应用进入后台（Java 主线程）。
///
/// 符号名是 JNI 短名约定：`Java_<包>_<类>_<方法>`，实例 native 方法前两个参数是
/// `JNIEnv*` 与 `jobject`。Kotlin 侧包了一层 try/catch，原生库未加载时不会崩。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_TdeeegApp_nativeOnAppBackground(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
) {
    on_background();
}

/// Kotlin `TdeeegApp` 的 Activity 生命周期回调：应用回到前台（Java 主线程）。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_TdeeegApp_nativeOnAppForeground(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
) {
    on_foreground();
}

/// Kotlin `TdeeegActivity` 的 WindowInsets 监听：系统栏 / 刘海占位（物理像素）。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_TdeeegActivity_nativeSetInsets(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    left: jni_sys::jint,
    top: jni_sys::jint,
    right: jni_sys::jint,
    bottom: jni_sys::jint,
    ime_bottom: jni_sys::jint,
) {
    set_system_insets(left, top, right, bottom, ime_bottom);
}

/// Kotlin `TdeeegActivity` 的 WindowInsets 监听：稳定顶部 inset（物理像素，不受状态栏
/// 显隐影响，API 30+ 忽略可见性 / 旧版 stableInsetTop），供媒体查看器信息卡稳定避让。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_TdeeegActivity_nativeSetStableTop(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    top: jni_sys::jint,
) {
    set_stable_top(top);
}

/// Kotlin `TdeeegActivity.onBackPressed` / 预测性返回回调：返回 true 表示 App 自己消费
/// （有可返回层级），false 表示根页面（由 Rust 侧把任务移到后台，见 [`move_task_to_back`]）。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_TdeeegActivity_nativeBackPressed(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
) -> jni_sys::jboolean {
    if request_back() {
        jni_sys::JNI_TRUE
    } else {
        jni_sys::JNI_FALSE
    }
}

/// Kotlin `TdeeegActivity.nativeOnSkillFilesPicked`：技能文件选择结果回传。
/// `paths_json` 是 JSON 字符串数组（缓存目录里的临时 .md 文件路径）；`error` 为空表示正常。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_TdeeegActivity_nativeOnSkillFilesPicked(
    env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    paths_json: jni_sys::jstring,
    skipped: jni_sys::jint,
    error: jni_sys::jstring,
) {
    let paths_text = unsafe { android_jni_string(env, paths_json) }.unwrap_or_default();
    let paths: Vec<String> = serde_json::from_str(&paths_text).unwrap_or_default();
    let error = unsafe { android_jni_string(env, error) }.unwrap_or_default();
    let result = AndroidSkillPickResult {
        paths,
        skipped: skipped.max(0) as usize,
        error,
    };
    *skill_pick_state() = AndroidSkillPickState::Done(result);
}

/// 调 Kotlin `TdeeegActivity.pickSkillFiles()` 打开系统文件选择器（SAF）。
#[cfg(target_os = "android")]
pub fn pick_android_skill_files() -> Result<(), String> {
    {
        let mut state = skill_pick_state();
        if matches!(*state, AndroidSkillPickState::Picking) {
            return Err("busy".to_string());
        }
        *state = AndroidSkillPickState::Picking;
    }
    match android_bar::pick_skill_files() {
        Ok(true) => Ok(()),
        Ok(false) => {
            *skill_pick_state() = AndroidSkillPickState::Idle;
            Err("no_activity".to_string())
        }
        Err(error) => {
            *skill_pick_state() = AndroidSkillPickState::Idle;
            Err(error)
        }
    }
}

/// 调 Kotlin `TdeeegActivity.pickFiles(specJson)` 打开系统文档选择器（SAF）。
///
/// `spec_json` 形如 `{"mimeTypes":["image/*"],"allowMultiple":true}`；选中的文件由 Kotlin
/// 后台线程复制到 cacheDir 后经 `nativeOnFilesPicked` 回传（见 `crate::filedlg`）。
#[cfg(target_os = "android")]
pub fn pick_android_files(spec_json: &str) -> Result<bool, String> {
    android_bar::pick_files(spec_json)
}

/// 取走 Android 文件选择器的回传结果（一次性）。
#[cfg(target_os = "android")]
pub fn take_android_skill_pick_result() -> Option<AndroidSkillPickResult> {
    let mut state = skill_pick_state();
    if matches!(*state, AndroidSkillPickState::Done(_)) {
        if let AndroidSkillPickState::Done(result) =
            std::mem::replace(&mut *state, AndroidSkillPickState::Idle)
        {
            return Some(result);
        }
    }
    None
}

/// Android 另存为结果（Kotlin 后台线程复制完成后经 JNI 回传，UI 线程每帧取走）。
#[cfg(target_os = "android")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndroidSaveResult {
    /// 实际写入公共下载目录后的绝对路径（显示给用户）。
    pub path: String,
    /// 非空 = 失败码（permission_denied / source_missing / insert_failed / write_failed / no_activity / bad_result）。
    pub error: String,
}

#[cfg(target_os = "android")]
static SAVE_RESULTS: Mutex<Vec<AndroidSaveResult>> = Mutex::new(Vec::new());

/// 解析 Kotlin 回传的 `{"path":...}` / `{"error":...}` JSON。缺字段按失败处理。
#[cfg(target_os = "android")]
fn parse_android_save_result(text: &str) -> AndroidSaveResult {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return AndroidSaveResult {
            path: String::new(),
            error: "bad_result".to_string(),
        };
    };
    let path = value
        .get("path")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let error = value
        .get("error")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    if path.is_empty() {
        AndroidSaveResult {
            path,
            error: if error.is_empty() {
                "bad_result".to_string()
            } else {
                error
            },
        }
    } else {
        AndroidSaveResult { path, error }
    }
}

/// 调 Kotlin `TdeeegActivity.saveToDownloads(source, name)` 开始另存为。
///
/// 真正复制在 Kotlin 后台线程完成（API 26–28 首次还要等存储权限），结果经
/// `nativeOnSaveToDownloadsResult` 回来，UI 线程用 `take_android_save_result()` 取。
/// 返回 Err 表示连任务都没启动（没有窗口 / JNI 失败）。
#[cfg(target_os = "android")]
pub fn save_to_android_downloads(
    source: &std::path::Path,
    suggested_name: &str,
) -> Result<(), String> {
    let source = source.to_string_lossy();
    let started = android_bar::save_to_downloads(&source, suggested_name)?;
    if started {
        Ok(())
    } else {
        Err("no_activity".to_string())
    }
}

/// 取走一条 Android 另存为结果（一次性）。
#[cfg(target_os = "android")]
pub fn take_android_save_result() -> Option<AndroidSaveResult> {
    let mut results = SAVE_RESULTS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    results.pop()
}

/// Kotlin `TdeeegActivity.nativeOnSaveToDownloadsResult`：另存为完成 / 失败回传。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_TdeeegActivity_nativeOnSaveToDownloadsResult(
    env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    result_json: jni_sys::jstring,
) {
    let text = unsafe { android_jni_string(env, result_json) }.unwrap_or_default();
    let result = parse_android_save_result(&text);
    SAVE_RESULTS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .push(result);
    wake_ui();
}

/// 把 Java `jstring` 读成 Rust `String`：走 UTF-16（`GetStringChars`）而不是 modified
/// UTF-8，中文之外的 emoji / 代理对也能无损还原。
#[cfg(target_os = "android")]
pub(crate) unsafe fn android_jni_string(
    env_raw: *mut core::ffi::c_void,
    string: jni_sys::jstring,
) -> Option<String> {
    if env_raw.is_null() || string.is_null() {
        return None;
    }
    let env = env_raw as *mut jni_sys::JNIEnv;
    let functions = (*env).as_ref()?;
    let get_length = functions.GetStringLength?;
    let get_chars = functions.GetStringChars?;
    let release_chars = functions.ReleaseStringChars?;
    let length = get_length(env, string);
    if length <= 0 {
        return Some(String::new());
    }
    let chars = get_chars(env, string, std::ptr::null_mut());
    if chars.is_null() {
        return None;
    }
    let slice = std::slice::from_raw_parts(chars, length as usize);
    let text = String::from_utf16_lossy(slice);
    release_chars(env, string, chars);
    Some(text)
}

/// Kotlin `ImeBridgeView.nativeCommit`：输入法提交了已确定的文本。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_ImeBridgeView_nativeCommit(
    env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    text: jni_sys::jstring,
) {
    if let Some(text) = unsafe { android_jni_string(env, text) } {
        push_android_ime_event(AndroidImeEvent::Commit(text));
    }
}

/// Kotlin `ImeBridgeView.nativePreedit`：输入法更新了组合中的预编辑文本。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_ImeBridgeView_nativePreedit(
    env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    text: jni_sys::jstring,
) {
    if let Some(text) = unsafe { android_jni_string(env, text) } {
        push_android_ime_event(AndroidImeEvent::Preedit(text));
    }
}

/// Kotlin `ImeBridgeView.nativeDeleteBefore`：退格 / 删除光标前文本。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_ImeBridgeView_nativeDeleteBefore(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    count: jni_sys::jint,
) {
    if count > 0 {
        push_android_ime_event(AndroidImeEvent::DeleteBefore(count as usize));
    }
}

/// Kotlin `ImeBridgeView.nativeDeleteAfter`：删除光标后文本。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_ImeBridgeView_nativeDeleteAfter(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    count: jni_sys::jint,
) {
    if count > 0 {
        push_android_ime_event(AndroidImeEvent::DeleteAfter(count as usize));
    }
}

/// Kotlin `ImeBridgeView.nativeDeleteSurrounding`：按 UTF-16 / codepoint 单位请求删除。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_ImeBridgeView_nativeDeleteSurrounding(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    before_length: jni_sys::jint,
    after_length: jni_sys::jint,
    code_points: jni_sys::jboolean,
) {
    let before = before_length.max(0) as usize;
    let after = after_length.max(0) as usize;
    if before > 0 || after > 0 {
        push_android_ime_event(AndroidImeEvent::DeleteSurrounding {
            before,
            after,
            code_points: code_points != 0,
        });
    }
}

/// Kotlin `ImeBridgeView.nativeEnter`：输入法回车 / 动作键。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_ImeBridgeView_nativeEnter(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
) {
    push_android_ime_event(AndroidImeEvent::Enter);
}

/// Kotlin `ImeBridgeView.nativeKey`：输入法发出的方向 / 导航键。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_ImeBridgeView_nativeKey(
    _env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    code: jni_sys::jint,
) {
    if (0..=u8::MAX as i32).contains(&code) {
        push_android_ime_event(AndroidImeEvent::Key(code as u8));
    }
}

/// 注入 JavaVM（android_main 启动时调用一次），给系统栏图标明暗切换的 JNI 用。
#[cfg(target_os = "android")]
pub fn set_java_vm(vm: *mut core::ffi::c_void) {
    android_bar::set_java_vm(vm);
}

/// 供其它 Android JNI 模块（如 Mini App 抽屉）复用同一个 JavaVM；未注册时返回空指针。
#[cfg(target_os = "android")]
pub(crate) fn android_java_vm() -> *mut core::ffi::c_void {
    android_bar::java_vm()
}

/// 供其它 Android JNI 模块复用的 `TdeeegActivity` Class 全局引用（`TdeeegApp.onCreate` 注入）。
#[cfg(target_os = "android")]
pub(crate) fn android_activity_class() -> *mut core::ffi::c_void {
    android_bar::activity_class()
}

/// Kotlin `TdeeegApp.onCreate` 把 `TdeeegActivity::class.java` 交过来缓存成全局引用；
/// 后续原生线程调 `setDarkSystemBars` / `moveToBack` 不必再做 FindClass。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_TdeeegApp_nativeOnActivityClassAttached(
    env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    activity_class: jni_sys::jclass,
) -> jni_sys::jboolean {
    let registered = android_bar::register_activity_class(env, activity_class);
    // HDR 视频的 Android SurfaceView 也经 TdeeegActivity 静态方法操作，复用同一 Class 缓存。
    let hdr_registered =
        crate::tdlib::media::hdr_wgpu::register_activity_class(env, activity_class);
    jni_sys::jboolean::from(registered && hdr_registered)
}

/// Android 根页面返回：把任务整体移到后台，不结束 Activity / 进程（保留页面状态与登录态）。
/// 桌面 / 其它平台是 no-op。
pub fn move_task_to_back() {
    #[cfg(target_os = "android")]
    if let Err(error) = android_bar::move_to_back() {
        eprintln!("[android] 返回键退到后台失败：{error}");
    }
}

/// 把 egui 的复制命令交给 Android 系统剪贴板。
///
/// `egui-winit` 0.38 的 Clipboard 在 Android 上被排除在 arboard 之外，`CopyText`
/// 只更新进程内回退字符串。保留命令让它继续更新回退剪贴板（应用内粘贴仍可用），
/// 这里额外调用 Kotlin `ClipboardManager.setPrimaryClip` 写入系统剪贴板。
#[cfg(target_os = "android")]
pub(crate) fn write_android_clipboard(commands: &[eframe::egui::OutputCommand]) {
    for error in write_copy_text_commands(commands, android_bar::write_clipboard_text) {
        eprintln!("[android] 写入系统剪贴板失败：{error}");
        crate::ui::components::toast::error("own.common.copy_failed");
    }
}

/// 一次系统剪贴板快照：文本、位图与文件列表可能同时存在。
#[derive(Clone, Default)]
pub struct ClipboardContent {
    text: Option<String>,
    image: Option<eframe::egui::ColorImage>,
    files: Vec<PathBuf>,
}

#[derive(Clone, Default)]
pub enum ClipboardPayload {
    Text(String),
    Image(eframe::egui::ColorImage),
    Files(Vec<PathBuf>),
    #[default]
    Empty,
}

impl ClipboardContent {
    pub fn is_empty(&self) -> bool {
        self.text.is_none() && self.image.is_none() && self.files.is_empty()
    }

    /// 主输入框接受图片附件：文件列表 > 位图 > 文本，避免混合剪贴板只插文本。
    pub fn for_composer(self) -> ClipboardPayload {
        if !self.files.is_empty() {
            ClipboardPayload::Files(self.files)
        } else if let Some(image) = self.image {
            ClipboardPayload::Image(image)
        } else if let Some(text) = self.text {
            ClipboardPayload::Text(text)
        } else {
            ClipboardPayload::Empty
        }
    }

    /// 普通文本框保持 egui-winit 的文本优先；无文本时才透传位图。
    pub fn for_text(self) -> ClipboardPayload {
        if let Some(text) = self.text {
            ClipboardPayload::Text(text)
        } else if let Some(image) = self.image {
            ClipboardPayload::Image(image)
        } else {
            ClipboardPayload::Empty
        }
    }
}

/// 读取完整剪贴板快照。
///
/// 桌面复用 egui-winit 同版本 arboard（显式启用 `image-data`），同时支持位图与
/// Explorer / Finder 复制的文件列表；Android 由 Kotlin ClipboardManager 把 URI
/// 内容暂存到 cacheDir 后返回路径，不把 `content://` 当文本插入输入框。
pub fn read_clipboard_content() -> Result<ClipboardContent, String> {
    #[cfg(target_os = "android")]
    {
        let text = android_bar::read_clipboard_text()?;
        let files = android_bar::read_clipboard_files()?;
        let text = (!text.is_empty()).then(|| text.replace("\r\n", "\n"));
        Ok(ClipboardContent {
            text,
            image: None,
            files,
        })
    }
    #[cfg(not(target_os = "android"))]
    {
        let mut clipboard =
            arboard::Clipboard::new().map_err(|error| format!("打开剪贴板失败：{error}"))?;
        let mut first_error = None;
        let text = match clipboard.get_text() {
            Ok(text) if !text.is_empty() => Some(text.replace("\r\n", "\n")),
            Ok(_) => None,
            Err(error) if matches!(error, arboard::Error::ContentNotAvailable) => None,
            Err(error) => {
                first_error = Some(format!("读取剪贴板文本失败：{error}"));
                None
            }
        };
        let mut image = match clipboard.get_image() {
            Ok(image) => Some(eframe::egui::ColorImage::from_rgba_unmultiplied(
                [image.width, image.height],
                &image.bytes,
            )),
            Err(error) if matches!(error, arboard::Error::ContentNotAvailable) => None,
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(format!("读取剪贴板图片失败：{error}"));
                }
                None
            }
        };
        if image.is_none() {
            #[cfg(target_os = "windows")]
            {
                image = windows_clipboard_bitmap();
            }
        }
        let files = match clipboard.get().file_list() {
            Ok(files) => files,
            Err(arboard::Error::ContentNotAvailable) => Vec::new(),
            Err(error) => {
                eprintln!("[clipboard] 读取文件列表失败：{error}");
                Vec::new()
            }
        };
        let content = ClipboardContent { text, image, files };
        if content.is_empty() {
            if let Some(error) = first_error {
                return Err(error);
            }
        }
        Ok(content)
    }
}

/// `arboard` 在 Windows 只读 PNG / `CF_DIBV5`；旧程序只放 `CF_DIB` / `CF_BITMAP` 时，
/// 用同版本传递依赖 `clipboard-win` 取回 BMP 再解码，避免整张图片被当作空剪贴板。
#[cfg(target_os = "windows")]
fn windows_clipboard_bitmap() -> Option<eframe::egui::ColorImage> {
    let bmp: Vec<u8> = clipboard_win::get_clipboard(clipboard_win::formats::Bitmap).ok()?;
    let rgba = image::load_from_memory(&bmp).ok()?.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    Some(eframe::egui::ColorImage::from_rgba_unmultiplied(
        [width as usize, height as usize],
        rgba.as_raw(),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardShortcut {
    Cut,
    Copy,
    Paste,
}

/// 复刻 egui-winit 的剪贴板快捷键判定；`NativeOptions::clipboard_shortcuts` 关闭后由
/// `App::raw_input_hook` 统一处理，这样主输入框才能把图片 / 文件排在文本之前。
pub fn clipboard_shortcut(event: &eframe::egui::Event) -> Option<ClipboardShortcut> {
    use eframe::egui::{Event, Key};
    let Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    let windows = cfg!(target_os = "windows");
    if *key == Key::Cut
        || (modifiers.command_only() && *key == Key::X)
        || (windows && modifiers.shift && *key == Key::Delete)
    {
        Some(ClipboardShortcut::Cut)
    } else if *key == Key::Copy
        || (modifiers.command_only() && *key == Key::C)
        || (windows && modifiers.ctrl && *key == Key::Insert)
    {
        Some(ClipboardShortcut::Copy)
    } else if *key == Key::Paste
        || (modifiers.command_only() && *key == Key::V)
        || (windows && modifiers.shift && *key == Key::Insert)
    {
        Some(ClipboardShortcut::Paste)
    } else {
        None
    }
}

/// 依次把 `CopyText` 命令交给平台写入函数，返回失败信息；其它命令原样忽略。
#[cfg(target_os = "android")]
fn write_copy_text_commands(
    commands: &[eframe::egui::OutputCommand],
    mut write: impl FnMut(&str) -> Result<(), String>,
) -> Vec<String> {
    let mut failures = Vec::new();
    for command in commands {
        if let eframe::egui::OutputCommand::CopyText(text) = command {
            if let Err(error) = write(text) {
                failures.push(error);
            }
        }
    }
    failures
}

/// 调 Kotlin `TdeeegActivity.setDarkSystemBars(boolean)`：切换系统栏图标明暗。
/// 与 smtc 的 evidence 一样走 JNI 静态方法（UI 线程已经 attached，FindClass 能拿到应用类）。
#[cfg(target_os = "android")]
mod android_bar {
    use std::ffi::{c_void, CStr};
    use std::path::PathBuf;
    use std::ptr;
    use std::sync::atomic::{AtomicPtr, Ordering};

    static JAVA_VM: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    /// `TdeeegActivity` 的全局类引用：原生线程默认走系统类加载器 `FindClass` 找不到 APK 类，
    /// 由 `TdeeegApp.onCreate`（应用类加载器）把 Class 交进来缓存，后续派生局部引用。
    static ACTIVITY_CLASS: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

    pub(super) fn set_java_vm(vm: *mut c_void) {
        if !vm.is_null() {
            JAVA_VM.store(vm, Ordering::Release);
        }
    }

    pub(super) fn java_vm() -> *mut c_void {
        JAVA_VM.load(Ordering::Acquire)
    }

    pub(super) fn activity_class() -> *mut c_void {
        ACTIVITY_CLASS.load(Ordering::Acquire)
    }

    /// 缓存 `TdeeegActivity::class.java` 的全局引用；成功返回 true。
    pub(super) fn register_activity_class(
        env_raw: *mut c_void,
        activity_class: jni_sys::jclass,
    ) -> bool {
        if env_raw.is_null() || activity_class.is_null() {
            return false;
        }
        unsafe {
            let env = env_raw as *mut jni_sys::JNIEnv;
            let Some(functions) = (*env).as_ref() else {
                return false;
            };
            let Some(new_global) = functions.NewGlobalRef else {
                return false;
            };
            let global = new_global(env, activity_class);
            if global.is_null() {
                return false;
            }
            let old = ACTIVITY_CLASS.swap(global.cast(), Ordering::AcqRel);
            if !old.is_null() {
                if let Some(delete_global) = functions.DeleteGlobalRef {
                    delete_global(env, old.cast());
                }
            }
            true
        }
    }

    pub(super) fn set_dark(dark: bool) -> Result<(), String> {
        call_static(
            c"setDarkSystemBars",
            c"(Z)V",
            &[JniArg::Bool(dark)],
            JniReturn::Void,
        )
        .map(|_| ())
    }

    /// 顶部状态栏显示 / 隐藏（视频查看器控制 UI 显隐联动）。
    pub(super) fn set_status_bar_visible(visible: bool) -> Result<(), String> {
        call_static(
            c"setStatusBarVisible",
            c"(Z)V",
            &[JniArg::Bool(visible)],
            JniReturn::Void,
        )
        .map(|_| ())
    }

    pub(super) fn toggle_orientation() -> Result<(), String> {
        call_static(c"toggleOrientation", c"()V", &[], JniReturn::Void).map(|_| ())
    }

    pub(super) fn restore_orientation() -> Result<(), String> {
        call_static(c"restoreOrientation", c"()V", &[], JniReturn::Void).map(|_| ())
    }

    pub(super) fn show_soft_keyboard() -> Result<(), String> {
        call_static(c"showSoftKeyboard", c"()V", &[], JniReturn::Void).map(|_| ())
    }

    pub(super) fn hide_soft_keyboard() -> Result<(), String> {
        call_static(c"hideSoftKeyboard", c"()V", &[], JniReturn::Void).map(|_| ())
    }

    /// 根页面返回：调 Kotlin `TdeeegActivity.moveToBack()` → `moveTaskToBack(true)`。
    /// 返回 `false` 表示任务没能移到后台（Activity 不存在 / 已销毁 / 系统拒绝）。
    pub(super) fn move_to_back() -> Result<(), String> {
        let moved = call_static(c"moveToBack", c"()Z", &[], JniReturn::Bool)?;
        if moved {
            Ok(())
        } else {
            Err("moveTaskToBack 返回 false".to_string())
        }
    }

    /// 拉起 Android 系统文件选择器（SAF）选择技能 Markdown。
    pub(super) fn pick_skill_files() -> Result<bool, String> {
        call_static(c"pickSkillFiles", c"()Z", &[], JniReturn::Bool)
    }

    /// 拉起 Android 系统文档选择器（SAF），参数是 JSON 规格（MIME 类型 + 是否多选）。
    pub(super) fn pick_files(spec_json: &str) -> Result<bool, String> {
        call_static(
            c"pickFiles",
            c"(Ljava/lang/String;)Z",
            &[JniArg::Str(spec_json)],
            JniReturn::Bool,
        )
    }

    /// 另存为：把应用内的本地文件复制到公共下载目录。
    pub(super) fn save_to_downloads(source: &str, display_name: &str) -> Result<bool, String> {
        call_static(
            c"saveToDownloads",
            c"(Ljava/lang/String;Ljava/lang/String;)Z",
            &[JniArg::Str(source), JniArg::Str(display_name)],
            JniReturn::Bool,
        )
    }

    /// 经 Kotlin `ClipboardManager` 写入系统剪贴板；返回是否确认写入成功。
    pub(super) fn write_clipboard_text(text: &str) -> Result<(), String> {
        let written = call_static(
            c"setClipboardText",
            c"(Ljava/lang/String;)Z",
            &[JniArg::Str(text)],
            JniReturn::Bool,
        )?;
        if written {
            Ok(())
        } else {
            Err("系统剪贴板不可用".to_string())
        }
    }

    /// 读取 Kotlin `ClipboardManager` 的纯文本；无内容返回空串。
    pub(super) fn read_clipboard_text() -> Result<String, String> {
        call_static_string(c"getClipboardText", c"()Ljava/lang/String;")
    }

    /// 读取剪贴板里的 URI / Intent 文件并复制到 cacheDir；返回 JSON 路径数组。
    pub(super) fn read_clipboard_files() -> Result<Vec<PathBuf>, String> {
        let json = call_static_string(c"getClipboardFiles", c"()Ljava/lang/String;")?;
        serde_json::from_str::<Vec<String>>(&json)
            .map(|paths| paths.into_iter().map(PathBuf::from).collect())
            .map_err(|error| format!("解析剪贴板文件列表失败：{error}"))
    }

    enum JniArg<'a> {
        Bool(bool),
        Str(&'a str),
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum JniReturn {
        Void,
        Bool,
    }

    /// 调 `TdeeegActivity` 的静态方法。优先用缓存的 Class 派生局部引用，未缓存时退回
    /// `FindClass`（UI 线程已经 attached，可以拿到应用类）。字符串参数按 UTF-16 创建
    /// （`NewString`），中文文件名 / 路径不会像 modified UTF-8 那样失真。
    fn call_static(
        method: &CStr,
        signature: &CStr,
        args: &[JniArg<'_>],
        ret: JniReturn,
    ) -> Result<bool, String> {
        let vm_raw = JAVA_VM.load(Ordering::Acquire);
        if vm_raw.is_null() {
            return Err("JavaVM 未注册".to_string());
        }
        const CLASS: &CStr = c"com/catmoecircle/tdeeeg/TdeeegActivity";
        let method_name = String::from_utf8_lossy(method.to_bytes());
        unsafe {
            let vm = vm_raw as *mut jni_sys::JavaVM;
            let invoke = (*vm)
                .as_ref()
                .ok_or_else(|| "JavaVM 函数表为空".to_string())?;
            let attach = invoke
                .AttachCurrentThread
                .ok_or_else(|| "缺少 AttachCurrentThread".to_string())?;
            let mut raw_env: *mut c_void = ptr::null_mut();
            let rc = attach(vm, &mut raw_env, ptr::null_mut());
            if rc != 0 || raw_env.is_null() {
                return Err(format!("AttachCurrentThread 失败 rc={rc}"));
            }
            let env = raw_env as *mut jni_sys::JNIEnv;
            let functions = (*env)
                .as_ref()
                .ok_or_else(|| "JNI 函数表为空".to_string())?;
            let find_class = functions
                .FindClass
                .ok_or_else(|| "缺少 FindClass".to_string())?;
            let get_static = functions
                .GetStaticMethodID
                .ok_or_else(|| "缺少 GetStaticMethodID".to_string())?;
            let call_bool = if ret == JniReturn::Bool {
                Some(
                    functions
                        .CallStaticBooleanMethodA
                        .ok_or_else(|| "缺少 CallStaticBooleanMethodA".to_string())?,
                )
            } else {
                None
            };
            let call_void = if ret == JniReturn::Bool {
                None
            } else {
                Some(
                    functions
                        .CallStaticVoidMethodA
                        .ok_or_else(|| "缺少 CallStaticVoidMethodA".to_string())?,
                )
            };
            let exception_check = functions
                .ExceptionCheck
                .ok_or_else(|| "缺少 ExceptionCheck".to_string())?;
            let exception_clear = functions
                .ExceptionClear
                .ok_or_else(|| "缺少 ExceptionClear".to_string())?;
            let delete_local = functions
                .DeleteLocalRef
                .ok_or_else(|| "缺少 DeleteLocalRef".to_string())?;
            let new_string = if args.iter().any(|arg| matches!(arg, JniArg::Str(_))) {
                Some(
                    functions
                        .NewString
                        .ok_or_else(|| "缺少 NewString".to_string())?,
                )
            } else {
                None
            };

            // 优先使用应用类加载器交来的 Class 缓存；否则退回 FindClass。
            let cached = ACTIVITY_CLASS.load(Ordering::Acquire) as jni_sys::jobject;
            let mut class = ptr::null_mut();
            if !cached.is_null() {
                if let Some(new_local) = functions.NewLocalRef {
                    class = new_local(env, cached);
                }
            }
            if class.is_null() {
                class = find_class(env, CLASS.as_ptr());
            }
            if class.is_null() {
                if exception_check(env) != 0 {
                    exception_clear(env);
                }
                return Err("找不到 TdeeegActivity".to_string());
            }
            let id = get_static(env, class, method.as_ptr(), signature.as_ptr());
            if id.is_null() || exception_check(env) != 0 {
                exception_clear(env);
                delete_local(env, class);
                return Err(format!("找不到 TdeeegActivity.{method_name}"));
            }
            // 字符串参数先创建成局部引用，调用结束后统一释放；失败时也释放已创建的。
            let mut jstrings: Vec<jni_sys::jstring> = Vec::new();
            let mut values: Vec<jni_sys::jvalue> = Vec::with_capacity(args.len());
            for arg in args {
                match arg {
                    JniArg::Bool(value) => values.push(jni_sys::jvalue {
                        z: jni_sys::jboolean::from(*value),
                    }),
                    JniArg::Str(text) => {
                        let Some(new_string) = new_string else {
                            for item in &jstrings {
                                delete_local(env, *item);
                            }
                            delete_local(env, class);
                            return Err(format!("缺少 NewString（{method_name}）"));
                        };
                        let utf16: Vec<u16> = text.encode_utf16().collect();
                        let created =
                            new_string(env, utf16.as_ptr(), utf16.len() as jni_sys::jsize);
                        if created.is_null() {
                            for item in &jstrings {
                                delete_local(env, *item);
                            }
                            delete_local(env, class);
                            if exception_check(env) != 0 {
                                exception_clear(env);
                            }
                            return Err(format!("创建 {method_name} 的字符串参数失败"));
                        }
                        jstrings.push(created);
                        values.push(jni_sys::jvalue { l: created });
                    }
                }
            }
            let mut bool_value = false;
            if let Some(call) = call_bool {
                bool_value = call(env, class, id, values.as_ptr()) != 0;
            } else if let Some(call) = call_void {
                call(env, class, id, values.as_ptr());
            }
            let mut result = Ok(bool_value);
            if exception_check(env) != 0 {
                exception_clear(env);
                result = Err(format!("{method_name} 抛 Java 异常（已清除）"));
            }
            for item in &jstrings {
                delete_local(env, *item);
            }
            delete_local(env, class);
            result
        }
    }

    /// 调用返回 `java.lang.String` 的无参静态方法，并按 UTF-16 读回 Rust `String`。
    fn call_static_string(method: &CStr, signature: &CStr) -> Result<String, String> {
        let vm_raw = JAVA_VM.load(Ordering::Acquire);
        if vm_raw.is_null() {
            return Err("JavaVM 未注册".to_string());
        }
        const CLASS: &CStr = c"com/catmoecircle/tdeeeg/TdeeegActivity";
        let method_name = String::from_utf8_lossy(method.to_bytes());
        unsafe {
            let vm = vm_raw as *mut jni_sys::JavaVM;
            let invoke = (*vm)
                .as_ref()
                .ok_or_else(|| "JavaVM 函数表为空".to_string())?;
            let attach = invoke
                .AttachCurrentThread
                .ok_or_else(|| "缺少 AttachCurrentThread".to_string())?;
            let mut raw_env: *mut c_void = ptr::null_mut();
            let rc = attach(vm, &mut raw_env, ptr::null_mut());
            if rc != 0 || raw_env.is_null() {
                return Err(format!("AttachCurrentThread 失败 rc={rc}"));
            }
            let env = raw_env as *mut jni_sys::JNIEnv;
            let functions = (*env)
                .as_ref()
                .ok_or_else(|| "JNI 函数表为空".to_string())?;
            let find_class = functions
                .FindClass
                .ok_or_else(|| "缺少 FindClass".to_string())?;
            let get_static = functions
                .GetStaticMethodID
                .ok_or_else(|| "缺少 GetStaticMethodID".to_string())?;
            let call_object = functions
                .CallStaticObjectMethodA
                .ok_or_else(|| "缺少 CallStaticObjectMethodA".to_string())?;
            let exception_check = functions
                .ExceptionCheck
                .ok_or_else(|| "缺少 ExceptionCheck".to_string())?;
            let exception_clear = functions
                .ExceptionClear
                .ok_or_else(|| "缺少 ExceptionClear".to_string())?;
            let delete_local = functions
                .DeleteLocalRef
                .ok_or_else(|| "缺少 DeleteLocalRef".to_string())?;

            let cached = ACTIVITY_CLASS.load(Ordering::Acquire) as jni_sys::jobject;
            let mut class = ptr::null_mut();
            if !cached.is_null() {
                if let Some(new_local) = functions.NewLocalRef {
                    class = new_local(env, cached);
                }
            }
            if class.is_null() {
                class = find_class(env, CLASS.as_ptr());
            }
            if class.is_null() {
                if exception_check(env) != 0 {
                    exception_clear(env);
                }
                return Err("找不到 TdeeegActivity".to_string());
            }
            let id = get_static(env, class, method.as_ptr(), signature.as_ptr());
            if id.is_null() || exception_check(env) != 0 {
                exception_clear(env);
                delete_local(env, class);
                return Err(format!("找不到 TdeeegActivity.{method_name}"));
            }
            let value = call_object(env, class, id, ptr::null());
            delete_local(env, class);
            if exception_check(env) != 0 {
                exception_clear(env);
                if !value.is_null() {
                    delete_local(env, value.cast());
                }
                return Err(format!("{method_name} 抛 Java 异常（已清除）"));
            }
            if value.is_null() {
                return Ok(String::new());
            }
            let text = super::android_jni_string(env.cast(), value.cast()).unwrap_or_default();
            delete_local(env, value.cast());
            Ok(text)
        }
    }
}
