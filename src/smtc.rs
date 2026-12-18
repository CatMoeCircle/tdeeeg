//! 系统媒体控件（Windows SMTC / Android MediaSession）与媒体键：
//! 宿主进程发布音乐播放会话，系统媒体面板 / 通知栏 / 锁屏与键盘（耳机）媒体键能控制
//! rodio 播放器。本仓库用 egui 状态机直接喂数据，不再经前端 IPC。
//!
//! - Windows：WinRT `SystemMediaTransportControls`，用
//!   `ISystemMediaTransportControlsInterop::GetForWindow` 绑定主窗口（需要 HWND）。
//! - Android：`android.media.session.MediaSession` + `Notification.MediaStyle` + 媒体前台服务，
//!   经 JNI 调 `com.catmoecircle.tdeeeg.MediaPlaybackSession`（packaging/android/kotlin，见本文件 `imp`）。
//!   切后台后由 `ui::pages::music_player::background` 的 worker 接着 tick / 处理系统按钮。
//! - 其它平台（Linux / macOS）为空实现（媒体键交互未验证，见 H7）。
//!
//! 数据流：`app::music_play::tick_music_player` 每帧把播放器快照交给 `publish`
//!（Android 后台期间由音乐 worker 调同一个 `publish`）；系统按钮回调只把动作塞进队列
//!（WinRT / MediaSession 回调可能在别的线程），下一帧或后台 worker 由 `poll_commands`
//! 取走并作用到播放器。
//! 快照在模块内做差异比较：内容相同不重复调 WinRT（否则 60fps 每帧
//! ClearAll + Update 会把系统媒体面板刷死），位置变化超过阈值才推时间轴。
//!
//! 应用身份：媒体面板里的应用名 / 图标由「进程 AUMID → 开始菜单快捷方式」决定，
//! `prepare_identity` 在会话创建前设好 AUMID（release 构建再补一条带同一 ID 的快捷方式）。

use std::time::Duration;

/// 一次要发布的「正在播放」快照；`None` 表示没有曲目、清空系统会话。
pub struct NowPlaying<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub cover_path: Option<&'a std::path::Path>,
    pub playing: bool,
    pub position: Duration,
    pub duration: Duration,
}

/// 系统媒体键 / 媒体面板按钮要求播放器执行的动作。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MediaCommand {
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    Seek(f64),
}

/// 绑定主窗口、注册系统按钮回调；幂等。
pub fn init(hwnd: isize) {
    imp::init(hwnd);
}

/// 发布 / 更新正在播放（实现里做差异比较，相同快照不重复调 WinRT）。
pub fn publish(now: Option<&NowPlaying<'_>>) {
    imp::publish(now);
}

/// 取走系统按钮产生的待执行动作（每帧调用一次）；顺带跑 `TD_SMTC_TEST` 的定时清理。
pub fn poll_commands() -> Vec<MediaCommand> {
    imp::poll_commands()
}

/// 清空系统会话（退出 / 播放器销毁）；幂等。
pub fn shutdown() {
    imp::shutdown();
}

/// 进程 / 快捷方式共用的 AppUserModelID：Windows 媒体面板按它去开始菜单找同名快捷方式，
/// 把快捷方式的文件名与图标当作面板里显示的应用名、应用图标。
///
/// 三处必须完全一致，改就三处一起改：
/// - 进程：`imp::install_process_identity` 的 `SetCurrentProcessExplicitAppUserModelID`
/// - 快捷方式：开始菜单里那条 `tdeeeg.lnk` 的 `System.AppUserModel.ID`（安装器建在
///   `Programs\tdeeeg\` 子目录里就复用它，便携版在 `Programs\` 根下新建）
/// - 安装器：`packaging/windows/tdeeeg.nsi` 的开始菜单项（文件名与 `APP_DISPLAY_NAME` 一致）
pub const APP_USER_MODEL_ID: &str = "tdeeeg.egui";

/// 媒体面板里显示的应用名；也是开始菜单快捷方式的文件名（去掉 `.lnk`）。
pub const APP_DISPLAY_NAME: &str = "tdeeeg";

/// 绑定进程的应用身份：设 AUMID，release 构建再补一条带同一 ID 的开始菜单快捷方式。
/// 必须在 SMTC 会话创建之前调用（Windows 在会话注册时才按 AUMID 解析应用名 / 图标），幂等。
pub fn prepare_identity() {
    imp::prepare_identity();
}

/// 开始菜单快捷方式的路径（纯逻辑）：媒体面板只认「AUMID 与进程一致的快捷方式」，
/// 这两条路径是 Windows 的固定约定，单测按纯路径拼接验证。
#[cfg(any(target_os = "windows", test))]
mod shortcut_path {
    use std::path::{Path, PathBuf};

    /// 快捷方式文件名；应用名就是去掉 `.lnk` 的这个名字。
    pub(super) const FILE_NAME: &str = "tdeeeg.lnk";

    /// `%APPDATA%\Microsoft\Windows\Start Menu\Programs`。
    pub(super) fn programs_dir(appdata: &Path) -> PathBuf {
        appdata
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
    }

    /// 便携版的快捷方式：直接放在 `Programs` 根下。
    pub(super) fn from_appdata(appdata: &Path) -> PathBuf {
        programs_dir(appdata).join(FILE_NAME)
    }

    /// 安装器（`packaging/windows/tdeeeg.nsi`）建的那条：在 `Programs\tdeeeg\` 子目录里。
    /// 存在就复用它并补写 AUMID，避免开始菜单里多出一条同名项。
    pub(super) fn installed(appdata: &Path) -> PathBuf {
        programs_dir(appdata).join("tdeeeg").join(FILE_NAME)
    }
}

/// 发布差异比较（纯逻辑）：Windows 实现与单元测试共用，一行 WinRT 都不碰。
#[cfg(any(target_os = "windows", target_os = "android", test))]
mod diff {
    use super::NowPlaying;
    use std::time::Duration;

    /// 位置差超过它才重推时间轴：系统媒体面板只展示到秒级，更细的刷新没有意义，
    /// 还会让每帧一次 `UpdateTimelineProperties` 阻塞 UI 线程。
    pub(super) const TIMELINE_POSITION_EPSILON: Duration = Duration::from_millis(500);

    /// 已成功发布到系统会话的快照（差异比较的唯一依据）。
    ///
    /// `position` 记的是**上一次真正推给系统的位置**，不是每帧的实时位置：
    /// 否则阈值永远攒不起来（每帧只差 16ms）。
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub(super) struct Published {
        /// 系统会话里当前是否有曲目（init 后 / 清空后为 false）。
        pub(super) has_track: bool,
        pub(super) title: String,
        pub(super) artist: String,
        pub(super) album: String,
        pub(super) cover_path: Option<std::path::PathBuf>,
        pub(super) playing: bool,
        pub(super) position: Duration,
        pub(super) duration: Duration,
    }

    impl Published {
        /// 把待发布快照转成差异比较用的指纹。
        pub(super) fn from_now(now: &NowPlaying<'_>) -> Self {
            Self {
                has_track: true,
                title: now.title.to_string(),
                artist: now.artist.to_string(),
                album: now.album.to_string(),
                cover_path: now.cover_path.map(std::path::Path::to_path_buf),
                playing: now.playing,
                position: now.position,
                duration: now.duration,
            }
        }
    }

    /// 一次 `publish` 需要调用的 WinRT 部分；全 false 表示快照没变、一个调用都不发。
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(super) struct PublishPlan {
        /// 元数据整块重发（SetIsEnabled + ClearAll + 类型/标题/作者/专辑/封面 + Update）。
        pub(super) metadata: bool,
        /// 时间轴（SetStartTime / SetEndTime / SetPosition / SetMinSeekTime / SetMaxSeekTime）。
        pub(super) timeline: bool,
        /// 播放状态（SetPlaybackStatus Playing / Paused）。
        pub(super) playback: bool,
        /// 清空系统会话（ClearAll + 时间轴归零 + Closed + 禁用），只发生一次。
        pub(super) clear: bool,
    }

    impl PublishPlan {
        /// 快照没变：`publish` 连 WinRT 调用都不做。
        pub(super) fn is_idle(self) -> bool {
            self == Self::default()
        }

        /// 诊断日志里的组成部分标签；只在真的推送时输出，避免每帧刷屏。
        /// 仅 Windows 实现与单测用（Android 后端不打印这份标签，别让它变成 dead_code 警告）。
        #[cfg(any(target_os = "windows", test))]
        pub(super) fn label(self) -> String {
            let mut parts: Vec<&str> = Vec::new();
            if self.clear {
                parts.push("clear");
            }
            if self.metadata {
                parts.push("metadata");
            }
            if self.timeline {
                parts.push("timeline");
            }
            if self.playback {
                parts.push("playback");
            }
            parts.join("+")
        }
    }

    /// 位置差的绝对值：解码器回退 / 拖动都会让位置前后跳，按绝对值算阈值。
    pub(super) fn position_delta(a: Duration, b: Duration) -> Duration {
        if a > b {
            a - b
        } else {
            b - a
        }
    }

    /// 纯函数：比较上次发布与当前快照，得出这次要推 WinRT 的部分。
    pub(super) fn plan_publish(last: &Published, now: Option<&Published>) -> PublishPlan {
        let Some(now) = now else {
            // 无曲目：只在上一帧还有曲目时清一次；清完 has_track=false，之后每帧都保持安静。
            return PublishPlan {
                clear: last.has_track,
                ..PublishPlan::default()
            };
        };
        if !last.has_track {
            // 首次有曲目 / 刚清空后重新开播：整块重发。
            return PublishPlan {
                metadata: true,
                timeline: true,
                playback: true,
                clear: false,
            };
        }
        let metadata = last.title != now.title
            || last.artist != now.artist
            || last.album != now.album
            || last.cover_path != now.cover_path;
        // 换曲时元数据变了要整块推，时间轴也跟着全量；只有「解码时长覆盖元数据时长」
        // 这种时长单独变化的场景才只推时间轴。
        let timeline = metadata
            || last.duration != now.duration
            || position_delta(last.position, now.position) > TIMELINE_POSITION_EPSILON;
        PublishPlan {
            metadata,
            timeline,
            playback: last.playing != now.playing,
            clear: false,
        }
    }

    /// 播放状态 → 诊断日志里的名字（对应WinRT `MediaPlaybackStatus` 的两个取值）。
    /// 仅 Windows 实现与单测用（Android 后端不需要这份诊断标签）。
    #[cfg(any(target_os = "windows", test))]
    pub(super) fn playback_status_label(playing: bool) -> &'static str {
        if playing {
            "Playing"
        } else {
            "Paused"
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::diff::{plan_publish, playback_status_label, PublishPlan, Published};
    use super::{MediaCommand, NowPlaying};
    use std::collections::VecDeque;
    use std::path::{Component, Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use windows::core::{factory, Interface, HSTRING};
    use windows::Foundation::{TimeSpan, TypedEventHandler};
    use windows::Media::{
        MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
        SystemMediaTransportControls, SystemMediaTransportControlsButton,
        SystemMediaTransportControlsButtonPressedEventArgs,
        SystemMediaTransportControlsDisplayUpdater, SystemMediaTransportControlsTimelineProperties,
    };
    use windows::Storage::StorageFile;
    use windows::Storage::Streams::RandomAccessStreamReference;
    use windows::Win32::Foundation::{HWND, PROPERTYKEY};
    use windows::Win32::System::Com::StructuredStorage::{PropVariantToStringAlloc, PROPVARIANT};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, STGM_READ,
    };
    use windows::Win32::System::WinRT::{
        ISystemMediaTransportControlsInterop, RoInitialize, RO_INIT_MULTITHREADED,
    };
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{
        IShellLinkW, SetCurrentProcessExplicitAppUserModelID, ShellLink,
    };

    /// `TD_SMTC_TEST` 调试钩子：无登录态、不播真实音频也能验收 init → 元数据 → 播放状态 →
    /// 时间轴 → 清理全链路（运行期验收用）。
    const TEST_ENV: &str = "TD_SMTC_TEST";
    const TEST_TITLE: &str = "tdeeeg SMTC 测试";
    const TEST_ARTIST: &str = "tdeeeg";
    /// 测试会话保持时长，到点自动清理。
    const TEST_DURATION: Duration = Duration::from_secs(20);
    /// 虚构曲目时长。
    const TEST_TRACK_DURATION: Duration = Duration::from_secs(30);

    struct SmtcState {
        controls: SystemMediaTransportControls,
        /// ButtonPressed / PlaybackPositionChangeRequested 的注册 token
        /// （窗口只绑一次，退出即进程结束，不需要主动反注册）。
        _button_token: i64,
        _seek_token: i64,
        /// 上次成功发布到系统会话的快照。
        last: Published,
        /// 上一次持续失败的描述：同样的错误只报一次，避免每帧刷屏。
        last_error: Option<String>,
    }

    static STATE: Mutex<Option<SmtcState>> = Mutex::new(None);

    /// 系统按钮回调只把动作塞进队列：回调可能在任意线程，不能直接碰播放器。
    static COMMANDS: Mutex<VecDeque<MediaCommand>> = Mutex::new(VecDeque::new());

    /// `TD_SMTC_TEST` 的运行期状态；未开钩子时恒为 None。
    static TEST: Mutex<Option<TestSession>> = Mutex::new(None);

    struct TestSession {
        started: Instant,
        /// 上一次推进到的时间轴秒数：每整秒推一次，验证阈值逻辑又不刷屏。
        last_second: u64,
    }

    fn secs_to_timespan(secs: f64) -> TimeSpan {
        // WinRT TimeSpan 单位是 100ns。
        let duration = if secs.is_finite() && secs > 0.0 {
            (secs * 10_000_000.0) as i64
        } else {
            0
        };
        TimeSpan { Duration: duration }
    }

    fn timespan_to_secs(span: TimeSpan) -> f64 {
        span.Duration as f64 / 10_000_000.0
    }

    /// 往队列尾部放一个媒体键动作；锁中毒时静默丢弃（UI 线程已 panic，重绘无意义）。
    fn push_command(command: MediaCommand) {
        if let Ok(mut queue) = COMMANDS.lock() {
            queue.push_back(command);
        }
    }

    /// 建 `SystemMediaTransportControls`：WinRT 工厂取 interop，再按 HWND 绑会话。
    fn create_controls(window: HWND) -> Result<SystemMediaTransportControls, String> {
        let interop =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()
                .map_err(|error| {
                    format!("GetActivationFactory(ISystemMediaTransportControlsInterop)：{error}")
                })?;
        unsafe { interop.GetForWindow(window) }
            .map_err(|error| format!("ISystemMediaTransportControlsInterop::GetForWindow：{error}"))
    }

    /// COM/WinRT 套间兜底：winit 主线程一般已由拖放支持初始化（OleInitialize = STA），
    /// 正常不会走到这里。若首次绑定因套间未初始化失败，先试 MTA（WinRT 桌面应用推荐，
    /// 回调可能来自任意线程），MTA 不行再试 STA（主线程通常已是 STA，此时会返回
    /// RPC_E_CHANGED_MODE，但套间已经就绪，直接重试即可）。
    fn create_controls_with_apartment_fallback(
        window: HWND,
    ) -> Result<SystemMediaTransportControls, String> {
        let mut failures: Vec<String> = Vec::new();
        match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            Ok(()) => eprintln!("[smtc] 已初始化 WinRT MTA 套间，重试绑定"),
            Err(error) => {
                failures.push(format!("RoInitialize(MTA)：{error}"));
                // windows crate 里 CoInitializeEx 直接返回 HRESULT（RoInitialize 才是 Result），
                // 用 .ok() 归一：S_FALSE（已初始化）>= 0 也算成功，不会被当成失败。
                match unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok() {
                    Ok(()) => eprintln!("[smtc] 已初始化 COM STA 套间，重试绑定"),
                    Err(error) => failures.push(format!("CoInitializeEx(STA)：{error}")),
                }
            }
        }
        match create_controls(window) {
            Ok(controls) => Ok(controls),
            Err(error) => {
                failures.push(format!("重试 GetForWindow：{error}"));
                Err(failures.join("；"))
            }
        }
    }

    /// `System.AppUserModel.ID`（propkey.h 的 `PKEY_AppUserModel_ID`：fmtid 9f4c2855-…，pid 5）。
    /// windows crate 只把这份 PKEY 生成在 `Win32_Storage_EnhancedStorage` 下，为一个常量
    /// 多开一个 feature 不值当，这里按文档里的 GUID 直接声明。
    const PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
        pid: 5,
    };

    /// 诊断输出：应用身份注册只在 `TD_TRACE` 下打日志，启动路径保持安静。
    fn trace(message: &str) {
        if std::env::var_os("TD_TRACE").is_some() {
            eprintln!("{message}");
        }
    }

    /// COM 套间兜底：`prepare_identity` 比 SMTC 的 `GetForWindow` 更早跑，
    /// 主线程的 OLE 可能还没初始化。已初始化时这里返回 S_FALSE / RPC_E_CHANGED_MODE，
    /// 两种都说明套间就绪，可以继续。
    fn prepare_com_apartment() {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    }

    pub fn prepare_identity() {
        prepare_com_apartment();
        install_process_identity();
        ensure_start_menu_shortcut();
    }

    /// 进程级 AUMID：没有它 Windows 用隐式 ID 去查快捷方式，媒体面板就显示「未知应用」。
    fn install_process_identity() {
        let app_id = HSTRING::from(super::APP_USER_MODEL_ID);
        match unsafe { SetCurrentProcessExplicitAppUserModelID(&app_id) } {
            Ok(()) => trace(&format!(
                "[smtc] AppUserModelID = {}（媒体面板按它解析应用名 / 图标）",
                super::APP_USER_MODEL_ID
            )),
            Err(error) => trace(&format!(
                "[smtc] 设置 AppUserModelID 失败：{error}（媒体面板可能显示未知应用）"
            )),
        }
    }

    /// 应用身份的自注册：媒体面板只认 AUMID 相同的开始菜单快捷方式。
    /// - 安装器建的那条（`Programs\tdeeeg\tdeeeg.lnk`）在：复用它，AUMID 不对就补写；
    /// - 便携版（解压即用）没有：在 `Programs\tdeeeg.lnk` 新建一条。
    ///
    /// dev 构建不写（不碰开发者机器的开始菜单），失败只留日志：
    /// 注册不上不影响播放与媒体键。
    fn ensure_start_menu_shortcut() {
        if cfg!(debug_assertions) {
            return;
        }
        let Some(appdata) = std::env::var_os("APPDATA").map(std::path::PathBuf::from) else {
            trace("[smtc] %APPDATA% 缺失，跳过开始菜单快捷方式注册");
            return;
        };
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                trace(&format!(
                    "[smtc] 取 current_exe 失败，跳过开始菜单快捷方式注册：{error}"
                ));
                return;
            }
        };
        let installed = super::shortcut_path::installed(&appdata);
        let path = if installed.is_file() {
            installed
        } else {
            super::shortcut_path::from_appdata(&appdata)
        };
        if path.is_file() {
            match read_shortcut_aumid(&path) {
                Ok(aumid) if aumid == super::APP_USER_MODEL_ID => {
                    trace(&format!(
                        "[smtc] 开始菜单快捷方式已注册：{}",
                        path.display()
                    ));
                    return;
                }
                Ok(aumid) => trace(&format!(
                    "[smtc] 开始菜单快捷方式 AUMID 是 {aumid}，补写：{}",
                    path.display()
                )),
                Err(error) => trace(&format!(
                    "[smtc] 读开始菜单快捷方式 AUMID 失败（{error}），补写：{}",
                    path.display()
                )),
            }
        }
        if let Some(parent) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                trace(&format!(
                    "[smtc] 创建开始菜单目录失败（{}）：{error}",
                    parent.display()
                ));
                return;
            }
        }
        match write_shortcut(&path, &exe) {
            Ok(()) => trace(&format!(
                "[smtc] 已注册开始菜单快捷方式：{}",
                path.display()
            )),
            Err(error) => trace(&format!(
                "[smtc] 注册开始菜单快捷方式失败（媒体面板可能显示未知应用）：{error}"
            )),
        }
    }

    /// 写一条指向当前 exe、带 `System.AppUserModel.ID` 的快捷方式。
    /// 图标取 exe 里编进去的 `assets/app/icon.ico`（`SetIconLocation(exe, 0)`）。
    fn write_shortcut(path: &std::path::Path, exe: &std::path::Path) -> Result<(), String> {
        let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
            .map_err(|error| format!("CoCreateInstance(ShellLink)：{error}"))?;
        let exe_wide = HSTRING::from(exe.to_string_lossy().as_ref());
        unsafe {
            link.SetPath(&exe_wide)
                .map_err(|error| format!("IShellLinkW::SetPath：{error}"))?;
            link.SetIconLocation(&exe_wide, 0)
                .map_err(|error| format!("IShellLinkW::SetIconLocation：{error}"))?;
            link.SetDescription(&HSTRING::from(super::APP_DISPLAY_NAME))
                .map_err(|error| format!("IShellLinkW::SetDescription：{error}"))?;
        }
        let store: IPropertyStore = link
            .cast()
            .map_err(|error| format!("IShellLinkW → IPropertyStore：{error}"))?;
        // 快捷方式属性里只写 AUMID；显示名取快捷方式文件名（tdeeeg.lnk），
        // 图标取上面 SetIconLocation 指向的 exe。
        let app_id = PROPVARIANT::from(super::APP_USER_MODEL_ID);
        unsafe {
            store
                .SetValue(&PKEY_APP_USER_MODEL_ID, &app_id)
                .map_err(|error| format!("IPropertyStore::SetValue：{error}"))?;
        }
        unsafe {
            store
                .Commit()
                .map_err(|error| format!("IPropertyStore::Commit：{error}"))?;
        }
        let persist: IPersistFile = link
            .cast()
            .map_err(|error| format!("IShellLinkW → IPersistFile：{error}"))?;
        let path_wide = HSTRING::from(path.to_string_lossy().as_ref());
        unsafe { persist.Save(&path_wide, false) }
            .map_err(|error| format!("IPersistFile::Save：{error}"))
    }

    /// 读快捷方式里的 `System.AppUserModel.ID`：只用于「已经写过就跳过」的幂等判断。
    fn read_shortcut_aumid(path: &std::path::Path) -> Result<String, String> {
        let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
            .map_err(|error| format!("CoCreateInstance(ShellLink)：{error}"))?;
        let persist: IPersistFile = link
            .cast()
            .map_err(|error| format!("IShellLinkW → IPersistFile：{error}"))?;
        let path_wide = HSTRING::from(path.to_string_lossy().as_ref());
        unsafe { persist.Load(&path_wide, STGM_READ) }
            .map_err(|error| format!("IPersistFile::Load：{error}"))?;
        let store: IPropertyStore = link
            .cast()
            .map_err(|error| format!("IShellLinkW → IPropertyStore：{error}"))?;
        let value = unsafe { store.GetValue(&PKEY_APP_USER_MODEL_ID) }
            .map_err(|error| format!("IPropertyStore::GetValue：{error}"))?;
        let raw = unsafe { PropVariantToStringAlloc(&value) }
            .map_err(|error| format!("PropVariantToStringAlloc：{error}"))?;
        let text =
            unsafe { raw.to_string() }.map_err(|error| format!("PWSTR::to_string：{error}"))?;
        unsafe { CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void)) };
        Ok(text)
    }

    pub fn init(hwnd: isize) {
        let mut guard = match STATE.lock() {
            Ok(guard) => guard,
            Err(_) => {
                eprintln!("[smtc] 状态锁中毒，跳过初始化");
                return;
            }
        };
        if guard.is_some() {
            return; // 幂等：窗口只绑一次
        }
        let window = HWND(hwnd as *mut core::ffi::c_void);
        let controls = match create_controls(window) {
            Ok(controls) => controls,
            Err(first) => {
                eprintln!("[smtc] 首次绑定失败：{first}");
                match create_controls_with_apartment_fallback(window) {
                    Ok(controls) => controls,
                    Err(error) => {
                        eprintln!("[smtc] 系统媒体控件不可用：{error}");
                        return;
                    }
                }
            }
        };
        // 启动时先禁用：IsEnabled 默认是 true，不显式关会挂出一张空媒体卡。
        let _ = controls.SetIsEnabled(false);
        let _ = controls.SetIsPlayEnabled(true);
        let _ = controls.SetIsPauseEnabled(true);
        let _ = controls.SetIsStopEnabled(true);
        let _ = controls.SetIsNextEnabled(true);
        let _ = controls.SetIsPreviousEnabled(true);

        // 媒体键回调：只入队，真正的播放器操作留给 UI 线程。
        let button_token = match controls.ButtonPressed(&TypedEventHandler::<
            SystemMediaTransportControls,
            SystemMediaTransportControlsButtonPressedEventArgs,
        >::new(|_sender, args| {
            let Some(args) = args.as_ref() else {
                return Ok(());
            };
            let command = match args.Button()? {
                SystemMediaTransportControlsButton::Play => MediaCommand::Play,
                SystemMediaTransportControlsButton::Pause => MediaCommand::Pause,
                SystemMediaTransportControlsButton::Stop => MediaCommand::Stop,
                SystemMediaTransportControlsButton::Next => MediaCommand::Next,
                SystemMediaTransportControlsButton::Previous => MediaCommand::Previous,
                _ => return Ok(()),
            };
            push_command(command);
            Ok(())
        })) {
            Ok(token) => token,
            Err(error) => {
                eprintln!("[smtc] 注册 ButtonPressed 失败：{error}");
                return;
            }
        };

        let seek_token =
            match controls.PlaybackPositionChangeRequested(&TypedEventHandler::<
                SystemMediaTransportControls,
                PlaybackPositionChangeRequestedEventArgs,
            >::new(|_sender, args| {
                let Some(args) = args.as_ref() else {
                    return Ok(());
                };
                let position = timespan_to_secs(args.RequestedPlaybackPosition()?);
                push_command(MediaCommand::Seek(position));
                Ok(())
            })) {
                Ok(token) => token,
                Err(error) => {
                    eprintln!("[smtc] 注册 PlaybackPositionChangeRequested 失败：{error}");
                    return;
                }
            };
        *guard = Some(SmtcState {
            controls,
            _button_token: button_token,
            _seek_token: seek_token,
            last: Published::default(),
            last_error: None,
        });
        drop(guard);
        eprintln!("[smtc] 已绑定主窗口（hwnd=0x{hwnd:X}），系统媒体控件就绪");
        begin_test_if_requested();
    }

    /// 整块推送元数据（类型 / 标题 / 作者 / 专辑 / 封面），任何一步失败都带接口名返回。
    fn push_metadata(
        controls: &SystemMediaTransportControls,
        now: &NowPlaying<'_>,
    ) -> Result<(), String> {
        controls
            .SetIsEnabled(true)
            .map_err(|error| format!("SetIsEnabled(true)：{error}"))?;
        let updater = controls
            .DisplayUpdater()
            .map_err(|error| format!("DisplayUpdater：{error}"))?;
        // ClearAll 会丢掉上一曲的缩略图：无封面的曲目切歌时必须清掉。
        updater
            .ClearAll()
            .map_err(|error| format!("DisplayUpdater.ClearAll：{error}"))?;
        updater
            .SetType(MediaPlaybackType::Music)
            .map_err(|error| format!("DisplayUpdater.SetType：{error}"))?;
        let music = updater
            .MusicProperties()
            .map_err(|error| format!("MusicProperties：{error}"))?;
        music
            .SetTitle(&HSTRING::from(now.title))
            .map_err(|error| format!("MusicProperties.SetTitle：{error}"))?;
        music
            .SetArtist(&HSTRING::from(now.artist))
            .map_err(|error| format!("MusicProperties.SetArtist：{error}"))?;
        music
            .SetAlbumTitle(&HSTRING::from(now.album))
            .map_err(|error| format!("MusicProperties.SetAlbumTitle：{error}"))?;
        // 封面失败不阻断元数据发布（本地封面常常还没下载完 / 路径已失效）。
        if let Some(path) = now.cover_path {
            if let Err(error) = set_thumbnail(&updater, path) {
                eprintln!("[smtc] 封面跳过（{}）：{error}", path.display());
            }
        }
        updater
            .Update()
            .map_err(|error| format!("DisplayUpdater.Update：{error}"))
    }

    /// 本地封面文件 → 系统缩略图（StorageFile → RandomAccessStreamReference）。
    fn set_thumbnail(
        updater: &SystemMediaTransportControlsDisplayUpdater,
        path: &std::path::Path,
    ) -> Result<(), String> {
        if !path.is_file() {
            return Err("文件不存在".to_string());
        }
        // WinRT 只认「绝对路径 + 反斜杠」：TDLib 给的封面路径常是正斜杠，
        // 原样传会 0x800700A1（UNABLE_TO_MASK_PATH），封面永远是空的。
        let api_path = winrt_file_path(path).ok_or_else(|| "路径无法规范化".to_string())?;
        let hstring = HSTRING::from(api_path);
        let file = StorageFile::GetFileFromPathAsync(&hstring)
            .and_then(|operation| operation.get())
            .map_err(|error| format!("StorageFile::GetFileFromPathAsync：{error}"))?;
        let reference = RandomAccessStreamReference::CreateFromFile(&file)
            .map_err(|error| format!("RandomAccessStreamReference::CreateFromFile：{error}"))?;
        updater
            .SetThumbnail(&reference)
            .map_err(|error| format!("DisplayUpdater.SetThumbnail：{error}"))
    }

    /// WinRT `StorageFile::GetFileFromPathAsync` 只吃「绝对路径 + 反斜杠」：
    /// 正斜杠 / 相对路径都会 0x800700A1（UNABLE_TO_MASK_PATH）。这里按组件重拼
    /// （去掉 `.`、就地消化 `..`），不留正斜杠，也不加 `\\?\` 前缀（WinRT 同样不认）。
    fn winrt_file_path(path: &Path) -> Option<String> {
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().ok()?.join(path)
        };
        let mut normalized = PathBuf::new();
        for component in absolute.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    normalized.pop();
                }
                other => normalized.push(other.as_os_str()),
            }
        }
        let text = normalized.to_string_lossy().replace('/', "\\");
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// 封面路径规范化单测：WinRT 只吃反斜杠绝对路径。
    #[cfg(test)]
    mod winrt_path_tests {
        use super::winrt_file_path;
        use std::path::Path;

        #[test]
        fn forward_slashes_become_backslashes() {
            assert_eq!(
                winrt_file_path(Path::new("D:/GitHub/tdeeeg/assets/app/icon-512.png"))
                    .expect("规范化绝对路径"),
                r"D:\GitHub\tdeeeg\assets\app\icon-512.png"
            );
        }

        #[test]
        fn relative_path_is_anchored_and_backslash_only() {
            let normalized =
                winrt_file_path(Path::new("assets/app/icon-512.png")).expect("规范化相对路径");
            assert!(Path::new(&normalized).is_absolute());
            assert!(!normalized.contains('/'));
        }

        #[test]
        fn dot_segments_are_collapsed() {
            assert_eq!(
                winrt_file_path(Path::new("D:/a/./b/../c.png")).expect("规范化"),
                r"D:\a\c.png"
            );
        }
    }

    /// 时间轴：起止 / 当前位置 / 可拖动范围（全部 100ns 单位）。
    fn push_timeline(
        controls: &SystemMediaTransportControls,
        position: Duration,
        duration: Duration,
    ) -> Result<(), String> {
        let timeline = SystemMediaTransportControlsTimelineProperties::new()
            .map_err(|error| format!("TimelineProperties::new：{error}"))?;
        let total = secs_to_timespan(duration.as_secs_f64());
        // 时长未知（元数据没给且还没解码完）时 End 归零，位置也归零，
        // 免得系统进度条显示「位置 > 总长」。
        let current = if duration.is_zero() {
            TimeSpan { Duration: 0 }
        } else {
            secs_to_timespan(position.min(duration).as_secs_f64())
        };
        timeline
            .SetStartTime(TimeSpan { Duration: 0 })
            .map_err(|error| format!("TimelineProperties.SetStartTime：{error}"))?;
        timeline
            .SetEndTime(total)
            .map_err(|error| format!("TimelineProperties.SetEndTime：{error}"))?;
        timeline
            .SetPosition(current)
            .map_err(|error| format!("TimelineProperties.SetPosition：{error}"))?;
        timeline
            .SetMinSeekTime(TimeSpan { Duration: 0 })
            .map_err(|error| format!("TimelineProperties.SetMinSeekTime：{error}"))?;
        timeline
            .SetMaxSeekTime(total)
            .map_err(|error| format!("TimelineProperties.SetMaxSeekTime：{error}"))?;
        controls
            .UpdateTimelineProperties(&timeline)
            .map_err(|error| format!("UpdateTimelineProperties：{error}"))
    }

    /// 清空系统会话：Win11 浮窗对「只 Stopped」的会话会留残影，
    /// 所以顺序先清显示，再归零时间轴，最后 Closed + 禁用。
    fn clear_session(controls: &SystemMediaTransportControls) -> Result<(), String> {
        let updater = controls
            .DisplayUpdater()
            .map_err(|error| format!("DisplayUpdater：{error}"))?;
        report("DisplayUpdater.ClearAll", updater.ClearAll());
        report("DisplayUpdater.Update", updater.Update());
        match SystemMediaTransportControlsTimelineProperties::new() {
            Ok(timeline) => {
                report(
                    "TimelineProperties.SetStartTime",
                    timeline.SetStartTime(TimeSpan { Duration: 0 }),
                );
                report(
                    "TimelineProperties.SetEndTime",
                    timeline.SetEndTime(TimeSpan { Duration: 0 }),
                );
                report(
                    "TimelineProperties.SetPosition",
                    timeline.SetPosition(TimeSpan { Duration: 0 }),
                );
                report(
                    "TimelineProperties.SetMinSeekTime",
                    timeline.SetMinSeekTime(TimeSpan { Duration: 0 }),
                );
                report(
                    "TimelineProperties.SetMaxSeekTime",
                    timeline.SetMaxSeekTime(TimeSpan { Duration: 0 }),
                );
                report(
                    "UpdateTimelineProperties",
                    controls.UpdateTimelineProperties(&timeline),
                );
            }
            Err(error) => eprintln!("[smtc] TimelineProperties::new 失败：{error}"),
        }
        report(
            "SetPlaybackStatus(Closed)",
            controls.SetPlaybackStatus(MediaPlaybackStatus::Closed),
        );
        controls
            .SetIsEnabled(false)
            .map_err(|error| format!("SetIsEnabled(false)：{error}"))
    }

    /// 清理路径上的 WinRT 调用逐个报错（失败不阻断后续步骤，也不 panic）。
    fn report(api: &str, result: windows::core::Result<()>) {
        if let Err(error) = result {
            eprintln!("[smtc] {api} 失败：{error}");
        }
    }

    /// 按 plan 推送；每一步成功后才更新 `last` 的对应字段。
    fn apply(
        state: &mut SmtcState,
        plan: PublishPlan,
        now: Option<&NowPlaying<'_>>,
    ) -> Result<(), String> {
        if plan.clear {
            clear_session(&state.controls)?;
            state.last = Published::default();
            eprintln!("[smtc] 无曲目，系统媒体会话已清空");
            return Ok(());
        }
        let Some(now) = now else {
            return Ok(());
        };
        if plan.metadata {
            push_metadata(&state.controls, now)?;
            state.last.has_track = true;
            state.last.title = now.title.to_string();
            state.last.artist = now.artist.to_string();
            state.last.album = now.album.to_string();
            state.last.cover_path = now.cover_path.map(std::path::Path::to_path_buf);
        }
        if plan.timeline {
            push_timeline(&state.controls, now.position, now.duration)?;
            // 位置只在真正推送时更新：否则每 16ms 的实时位置会让阈值永远攒不起来。
            state.last.position = now.position;
            state.last.duration = now.duration;
        }
        if plan.playback {
            let status = if now.playing {
                MediaPlaybackStatus::Playing
            } else {
                MediaPlaybackStatus::Paused
            };
            state
                .controls
                .SetPlaybackStatus(status)
                .map_err(|error| format!("SetPlaybackStatus：{error}"))?;
            state.last.playing = now.playing;
        }
        // 诊断日志：换曲打完整一行，纯暂停/继续只打状态；纯时间轴推进不打（太频繁）。
        if plan.metadata {
            eprintln!(
                "[smtc] 发布曲目：{} — {}（{}s，{}，{}）",
                now.title,
                now.artist,
                now.duration.as_secs(),
                playback_status_label(now.playing),
                plan.label(),
            );
        } else if plan.playback {
            eprintln!("[smtc] 播放状态 → {}", playback_status_label(now.playing));
        }
        Ok(())
    }

    pub fn publish(now: Option<&NowPlaying<'_>>) {
        let mut guard = match STATE.lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };
        let Some(state) = guard.as_mut() else {
            return; // 还没 init（或 init 失败）：没有系统会话可发
        };
        let snapshot = now.map(Published::from_now);
        let plan = plan_publish(&state.last, snapshot.as_ref());
        if plan.is_idle() {
            return;
        }
        match apply(state, plan, now) {
            Ok(()) => state.last_error = None,
            Err(error) => {
                // 播放时每帧都会重试，同样的失败只报一次，不刷屏。
                if state.last_error.as_deref() != Some(error.as_str()) {
                    eprintln!("[smtc] 推送失败（{}）：{error}", plan.label());
                    state.last_error = Some(error);
                }
            }
        }
    }

    pub fn poll_commands() -> Vec<MediaCommand> {
        test_tick();
        match COMMANDS.lock() {
            Ok(mut queue) => queue.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }

    pub fn shutdown() {
        if let Ok(mut test) = TEST.lock() {
            *test = None;
        }
        let state = match STATE.lock() {
            Ok(mut guard) => guard.take(),
            Err(_) => None,
        };
        if let Some(state) = state {
            // 退出前先关会话：不清的话 Win11 媒体浮窗会留一张残留卡片。
            if let Err(error) = clear_session(&state.controls) {
                eprintln!("[smtc] 退出清理失败：{error}");
            }
            eprintln!("[smtc] 媒体会话已关闭");
        }
        if let Ok(mut queue) = COMMANDS.lock() {
            queue.clear();
        }
    }

    /// 测试用虚构曲目快照。
    fn test_now_playing(position_secs: u64) -> NowPlaying<'static> {
        let max_position = TEST_TRACK_DURATION.as_secs().saturating_sub(1);
        NowPlaying {
            title: TEST_TITLE,
            artist: TEST_ARTIST,
            album: "",
            cover_path: None,
            playing: true,
            position: Duration::from_secs(position_secs.min(max_position)),
            duration: TEST_TRACK_DURATION,
        }
    }

    /// `TD_SMTC_TEST=1` 时发布虚构曲目，并把清理时间点记下来（`poll_commands` 每帧推进）。
    fn begin_test_if_requested() {
        let enabled =
            std::env::var_os(TEST_ENV).is_some_and(|value| value.to_string_lossy() != "0");
        if !enabled {
            return;
        }
        publish(Some(&test_now_playing(0)));
        if let Ok(mut slot) = TEST.lock() {
            *slot = Some(TestSession {
                started: Instant::now(),
                last_second: 0,
            });
        }
        eprintln!(
            "[smtc] TD_SMTC_TEST：已发布虚构曲目「{TEST_TITLE}」，约 {}s 后自动清理",
            TEST_DURATION.as_secs()
        );
    }

    /// 测试会话推进：每整秒推一次位置（验证时间轴阈值），到点自动 clear。
    fn test_tick() {
        let Ok(mut slot) = TEST.lock() else {
            return;
        };
        let Some(elapsed) = slot.as_ref().map(|session| session.started.elapsed()) else {
            return;
        };
        if elapsed < TEST_DURATION {
            let second = elapsed.as_secs();
            if let Some(session) = slot.as_mut() {
                if second <= session.last_second {
                    return;
                }
                session.last_second = second;
            }
            drop(slot);
            publish(Some(&test_now_playing(second)));
            return;
        }
        *slot = None;
        drop(slot);
        // 用户中途真的放了歌就不动真实会话（只清测试曲目）。
        if published_title().as_deref() != Some(TEST_TITLE) {
            eprintln!("[smtc] TD_SMTC_TEST 结束：会话已被真实播放覆盖，跳过清理");
            return;
        }
        publish(None);
        eprintln!("[smtc] TD_SMTC_TEST 结束：测试会话已清理");
    }

    /// 当前系统会话里的曲目标题（诊断用；未初始化 / 无曲目时 None）。
    fn published_title() -> Option<String> {
        let guard = STATE.lock().ok()?;
        guard
            .as_ref()
            .filter(|state| state.last.has_track)
            .map(|state| state.last.title.clone())
    }

    /// 应用身份的单测：走真实 COM 在临时目录写一条 .lnk，再把 AUMID 读回来。
    /// 只验证 Windows 这一层（快捷方式是否生成、属性是否写进去），媒体面板的显示效果
    /// 无法在单测里验证（见 H7）。
    #[cfg(test)]
    mod identity_tests {
        use super::super::{shortcut_path, APP_USER_MODEL_ID};
        use super::{read_shortcut_aumid, write_shortcut};

        #[test]
        fn shortcut_carries_app_user_model_id() {
            super::prepare_com_apartment();
            let dir =
                std::env::temp_dir().join(format!("tdeeeg-smtc-identity-{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("建临时目录");
            let shortcut = dir.join(shortcut_path::FILE_NAME);
            let _ = std::fs::remove_file(&shortcut);
            let exe = std::env::current_exe().expect("current_exe");
            write_shortcut(&shortcut, &exe).expect("写快捷方式");
            assert!(shortcut.is_file(), "快捷方式文件应存在");
            assert_eq!(
                read_shortcut_aumid(&shortcut).expect("读回 AUMID"),
                APP_USER_MODEL_ID
            );
            let _ = std::fs::remove_file(&shortcut);
            let _ = std::fs::remove_dir(&dir);
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "android")))]
mod imp {
    use super::{MediaCommand, NowPlaying};

    /// 非 Windows：没有 SMTC，媒体键交互未验证（H7）。
    pub fn init(_hwnd: isize) {}

    /// 非 Windows：没有 AppUserModelID 这回事，空实现。
    pub fn prepare_identity() {}

    pub fn publish(_now: Option<&NowPlaying<'_>>) {}

    pub fn poll_commands() -> Vec<MediaCommand> {
        Vec::new()
    }

    pub fn shutdown() {}
}

/// 注入进程的 JavaVM（android_main 启动时调用一次）：Android 系统媒体会话要经 JNI 调
/// `com.catmoecircle.tdeeeg.MediaPlaybackSession`。
#[cfg(target_os = "android")]
pub fn set_java_vm(vm: *mut std::ffi::c_void) {
    imp::set_java_vm(vm);
}

/// Kotlin `MediaPlaybackSession` 的系统媒体回调 → Rust（Java 主线程）。
///
/// 通知栏按钮 / 锁屏控制 / 蓝牙耳机 / 媒体键都走这里：只把动作塞进队列（与 Windows
/// SMTC 的 `push_command` 同一套 `MediaCommand`），由音乐播放器下一次 tick 应用并
/// 通过 `publish` 把新状态推回系统。数值与 Kotlin 侧 `CMD_*` 常量一一对应：
/// 0 Play / 1 Pause / 2 Stop / 3 Next / 4 Previous / 5 Seek（毫秒）。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_MediaPlaybackSession_nativeOnMediaCommand(
    _env: *mut std::ffi::c_void,
    _this: *mut std::ffi::c_void,
    command: jni_sys::jint,
    value: jni_sys::jlong,
) {
    let command = match command {
        0 => MediaCommand::Play,
        1 => MediaCommand::Pause,
        2 => MediaCommand::Stop,
        3 => MediaCommand::Next,
        4 => MediaCommand::Previous,
        5 => MediaCommand::Seek(value as f64 / 1000.0),
        _ => return,
    };
    imp::push_command(command);
}

/// Kotlin `TdeeegApp.onCreate` → Rust：缓存 `MediaPlaybackSession::class.java` 的全局引用。
///
/// `android_main` 是 android-activity 起的原生线程，后台音乐 worker 更是自建 pthread：
/// 这些线程里的 JNI `FindClass` 不一定能拿到应用的 PathClassLoader，直接按类名查
/// `com/catmoecircle/tdeeeg/MediaPlaybackSession` 会失败（表现就是播放音乐时系统媒体会话从未注册）。
/// 由 Application 在自己的类加载器里把 Class 对象直接传过来，后续所有 JNI 调用只认这个缓存。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_TdeeegApp_nativeOnMediaBridgeAttached(
    env: *mut std::ffi::c_void,
    _this: *mut std::ffi::c_void,
    bridge_class: jni_sys::jclass,
) -> jni_sys::jboolean {
    jni_sys::jboolean::from(imp::register_bridge_class(env, bridge_class))
}

/// Android 的「系统播放器」后端：MediaSession + MediaStyle 通知 + 前台服务。
///
/// 数据流与 Windows SMTC 相同：`app::music_play::tick_music_player` 每帧把播放器快照交给
/// `publish`，这里按 `diff::plan_publish` 去重后经 JNI 调
/// `com.catmoecircle.tdeeeg.MediaPlaybackSession`（Kotlin）：`update` 推曲目 / 播放状态 / 进度，
/// `clear` 撤通知与会话，`shutdown` 退出时释放。Kotlin 侧把系统按钮回调转给上面的
/// `nativeOnMediaCommand`，本模块只入队，`poll_commands` 由音乐 ticker 取走。
///
/// 线程：`publish` 可能在 UI 线程或后台音乐 worker 线程调用（`Mutex` 串行）；
/// JNI 调用在 `with_env` 里 AttachCurrentThread，不假定调用线程已经 attached。
#[cfg(target_os = "android")]
mod imp {
    use super::diff::{plan_publish, Published};
    use super::{MediaCommand, NowPlaying};
    use std::collections::VecDeque;
    use std::ffi::{c_void, CStr};
    use std::ptr;
    use std::sync::atomic::{AtomicPtr, Ordering};
    use std::sync::{Mutex, MutexGuard};
    use std::time::Duration;

    type JniEnv = *mut jni_sys::JNIEnv;
    type JObject = jni_sys::jobject;

    /// 媒体会话桥的类名（JNI 内部名，斜杠分隔）；仅在没收到 Application 回调时兜底 FindClass。
    const BRIDGE_CLASS_NAME: &CStr = c"com/catmoecircle/tdeeeg/MediaPlaybackSession";
    /// `update(String title, String artist, String album, String coverPath, boolean playing, long positionMs, long durationMs)`。
    const UPDATE_SIGNATURE: &CStr =
        c"(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;ZJJ)V";

    static JAVA_VM: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    /// `TdeeegApp.onCreate` 传进来的 `MediaPlaybackSession` jclass（全局引用）。
    /// 用应用自己的 Class 对象绕开原生线程 FindClass 只能看到系统类的问题。
    static BRIDGE_CLASS_REF: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    static COMMANDS: Mutex<VecDeque<MediaCommand>> = Mutex::new(VecDeque::new());
    /// 上一次成功推给 Kotlin 的快照（差异比较的唯一依据）；None = 系统侧目前没有会话。
    static PUBLISHED: Mutex<Option<Published>> = Mutex::new(None);
    /// `publish` / `shutdown` 串行化：快照比较 + 推送 + 记录必须是一个整体。
    static PUBLISH_LOCK: Mutex<()> = Mutex::new(());

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn set_java_vm(vm: *mut c_void) {
        if vm.is_null() {
            eprintln!("[smtc] JavaVM 为空，Android 系统媒体会话不可用");
            return;
        }
        JAVA_VM.store(vm, Ordering::Release);
    }

    /// 没有 AppUserModelID 这回事（Windows 专用），空实现。
    pub fn prepare_identity() {}

    /// Android 不需要显式绑定窗口：会话在第一次 `publish` 时由 Kotlin 侧懒创建。
    pub fn init(_hwnd: isize) {}

    /// 系统媒体按钮 / 通知栏按钮的命令入队（Java 主线程回调）。
    pub(super) fn push_command(command: MediaCommand) {
        lock(&COMMANDS).push_back(command);
    }

    pub fn poll_commands() -> Vec<MediaCommand> {
        lock(&COMMANDS).drain(..).collect()
    }

    pub fn shutdown() {
        let _guard = lock(&PUBLISH_LOCK);
        if let Err(error) = call_static_void("shutdown") {
            eprintln!("[smtc] Android 媒体会话释放失败：{error}");
        }
        *lock(&PUBLISHED) = None;
    }

    pub fn publish(now: Option<&NowPlaying<'_>>) {
        let _guard = lock(&PUBLISH_LOCK);
        let last = lock(&PUBLISHED).clone().unwrap_or_default();
        let current = now.map(Published::from_now);
        let plan = plan_publish(&last, current.as_ref());
        if plan.is_idle() {
            return;
        }
        if plan.clear {
            if let Err(error) = call_static_void("clear") {
                eprintln!("[smtc] Android 媒体会话清空失败：{error}");
                return;
            }
            *lock(&PUBLISHED) = None;
            return;
        }
        let (Some(now), Some(current)) = (now, current) else {
            return;
        };
        if let Err(error) = update_session(now) {
            // 推送失败（原生库未就绪 / JNI 异常）不记录快照，下一帧还会重试。
            eprintln!("[smtc] Android 媒体会话更新失败：{error}");
            return;
        }
        *lock(&PUBLISHED) = Some(current);
    }

    fn millis_i64(duration: Duration) -> i64 {
        i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
    }

    /// Kotlin `TdeeegApp.onCreate` 在主线程把 `MediaPlaybackSession::class.java` 传进来，
    /// 这里转成全局引用长期持有；后续 UI 线程 / 后台音乐 worker 都从这里取。
    pub(super) fn register_bridge_class(env_raw: *mut c_void, class: jni_sys::jclass) -> bool {
        if env_raw.is_null() || class.is_null() {
            eprintln!("[smtc] 注册 Android 媒体会话桥失败：空引用");
            return false;
        }
        unsafe {
            let env = env_raw as JniEnv;
            let Some(functions) = (*env).as_ref() else {
                eprintln!("[smtc] 注册 Android 媒体会话桥失败：JNIEnv 函数表为空");
                return false;
            };
            let Some(new_global) = functions.NewGlobalRef else {
                eprintln!("[smtc] 注册 Android 媒体会话桥失败：缺少 NewGlobalRef");
                return false;
            };
            let global = new_global(env, class as JObject);
            if global.is_null() {
                if let (Some(check), Some(clear)) =
                    (functions.ExceptionCheck, functions.ExceptionClear)
                {
                    if check(env) != 0 {
                        clear(env);
                    }
                }
                eprintln!("[smtc] 注册 Android 媒体会话桥失败：NewGlobalRef 返回空");
                return false;
            }
            let old = BRIDGE_CLASS_REF.swap(global as *mut c_void, Ordering::AcqRel);
            if !old.is_null() {
                if let Some(delete_global) = functions.DeleteGlobalRef {
                    delete_global(env, old as JObject);
                }
            }
            eprintln!("[smtc] Android 媒体会话桥类已缓存（应用类加载器）");
            true
        }
    }

    /// 取一个 `MediaPlaybackSession` 的局部类引用。
    ///
    /// 正常路径：从 Application 传入并缓存的全局引用派生出局部引用（任何线程都有效）。
    /// 兜底路径：还没收到 Application 回调时按类名 `FindClass`（仅系统类加载器可见的线程有效）。
    fn bridge_class(
        env: JniEnv,
        functions: &'static jni_sys::JNINativeInterface_,
    ) -> Result<jni_sys::jclass, String> {
        unsafe {
            let cached = BRIDGE_CLASS_REF.load(Ordering::Acquire);
            if !cached.is_null() {
                let new_local = functions
                    .NewLocalRef
                    .ok_or_else(|| "缺少 NewLocalRef".to_string())?;
                let local = new_local(env, cached as JObject);
                if local.is_null() {
                    if let (Some(check), Some(clear)) =
                        (functions.ExceptionCheck, functions.ExceptionClear)
                    {
                        if check(env) != 0 {
                            clear(env);
                        }
                    }
                    return Err("从缓存派生 MediaPlaybackSession 局部引用失败".to_string());
                }
                return Ok(local as jni_sys::jclass);
            }
            let find_class = functions
                .FindClass
                .ok_or_else(|| "缺少 FindClass".to_string())?;
            let class = find_class(env, BRIDGE_CLASS_NAME.as_ptr());
            if class.is_null() {
                if let (Some(check), Some(clear)) =
                    (functions.ExceptionCheck, functions.ExceptionClear)
                {
                    if check(env) != 0 {
                        clear(env);
                    }
                }
                return Err(
                    "找不到 MediaPlaybackSession（未收到 Application 的类缓存回调）".to_string(),
                );
            }
            Ok(class)
        }
    }

    /// 在当前线程拿到 JNIEnv（未 attached 的线程先 AttachCurrentThread）。
    fn with_env<R>(
        run: impl FnOnce(JniEnv, &'static jni_sys::JNINativeInterface_) -> Result<R, String>,
    ) -> Result<R, String> {
        let vm_raw = JAVA_VM.load(Ordering::Acquire);
        if vm_raw.is_null() {
            return Err("JavaVM 未注册".to_string());
        }
        unsafe {
            let vm = vm_raw as *mut jni_sys::JavaVM;
            let invoke = (*vm)
                .as_ref()
                .ok_or_else(|| "JavaVM 函数表为空".to_string())?;
            let attach = invoke
                .AttachCurrentThread
                .ok_or_else(|| "缺少 AttachCurrentThread".to_string())?;
            let mut raw_env: *mut c_void = ptr::null_mut();
            let rc = attach(vm, &mut raw_env as *mut *mut c_void, ptr::null_mut());
            if rc != 0 || raw_env.is_null() {
                return Err(format!("AttachCurrentThread 失败 rc={rc}"));
            }
            let env = raw_env as JniEnv;
            let functions = (*env)
                .as_ref()
                .ok_or_else(|| "JNI 函数表为空".to_string())?;
            run(env, functions)
        }
    }

    /// 调 Kotlin 侧无参静态方法（clear / shutdown），顺带清掉可能的 Java 异常。
    fn call_static_void(method: &str) -> Result<(), String> {
        let name = std::ffi::CString::new(method).map_err(|error| error.to_string())?;
        with_env(|env, functions| unsafe {
            let get_static = functions
                .GetStaticMethodID
                .ok_or_else(|| "缺少 GetStaticMethodID".to_string())?;
            let call_static = functions
                .CallStaticVoidMethodA
                .ok_or_else(|| "缺少 CallStaticVoidMethodA".to_string())?;
            let exception_check = functions
                .ExceptionCheck
                .ok_or_else(|| "缺少 ExceptionCheck".to_string())?;
            let exception_clear = functions
                .ExceptionClear
                .ok_or_else(|| "缺少 ExceptionClear".to_string())?;
            let delete_local = functions
                .DeleteLocalRef
                .ok_or_else(|| "缺少 DeleteLocalRef".to_string())?;

            let class = bridge_class(env, functions)?;
            let id = get_static(env, class, name.as_ptr(), c"()V".as_ptr());
            let mut result = Ok(());
            if id.is_null() || exception_check(env) != 0 {
                exception_clear(env);
                result = Err(format!("找不到静态方法 {method}()V"));
            } else {
                call_static(env, class, id, ptr::null());
                if exception_check(env) != 0 {
                    exception_clear(env);
                    result = Err(format!("{method} 抛 Java 异常（已清除）"));
                }
            }
            delete_local(env, class);
            result
        })
    }

    /// 把一份快照推给 Kotlin：标题 / 歌手 / 专辑 / 封面路径用 UTF-16 `NewString` 构造，
    /// 中文、emoji 都不会因 modified UTF-8 出错。
    fn update_session(now: &NowPlaying<'_>) -> Result<(), String> {
        let cover = now.cover_path.map(|path| path.to_string_lossy().into_owned());
        with_env(|env, functions| unsafe {
            let get_static = functions
                .GetStaticMethodID
                .ok_or_else(|| "缺少 GetStaticMethodID".to_string())?;
            let call_static = functions
                .CallStaticVoidMethodA
                .ok_or_else(|| "缺少 CallStaticVoidMethodA".to_string())?;
            let new_string = functions
                .NewString
                .ok_or_else(|| "缺少 NewString".to_string())?;
            let exception_check = functions
                .ExceptionCheck
                .ok_or_else(|| "缺少 ExceptionCheck".to_string())?;
            let exception_clear = functions
                .ExceptionClear
                .ok_or_else(|| "缺少 ExceptionClear".to_string())?;
            let delete_local = functions
                .DeleteLocalRef
                .ok_or_else(|| "缺少 DeleteLocalRef".to_string())?;

            let class = bridge_class(env, functions)?;
            let result = (|| -> Result<(), String> {
                let id = get_static(
                    env,
                    class,
                    c"update".as_ptr(),
                    UPDATE_SIGNATURE.as_ptr(),
                );
                if id.is_null() || exception_check(env) != 0 {
                    exception_clear(env);
                    return Err("找不到静态方法 update(...)".to_string());
                }
                let make = |text: &str| -> Result<jni_sys::jstring, String> {
                    let units: Vec<jni_sys::jchar> = text.encode_utf16().collect();
                    let string =
                        new_string(env, units.as_ptr(), units.len() as jni_sys::jsize);
                    if string.is_null() {
                        return Err("NewString 返回空".to_string());
                    }
                    Ok(string)
                };
                let title = make(now.title)?;
                let artist = make(now.artist)?;
                let album = make(now.album)?;
                let cover_string = match cover.as_deref() {
                    Some(path) => make(path)?,
                    None => ptr::null_mut(),
                };
                let args = [
                    jni_sys::jvalue {
                        l: title as JObject,
                    },
                    jni_sys::jvalue {
                        l: artist as JObject,
                    },
                    jni_sys::jvalue {
                        l: album as JObject,
                    },
                    jni_sys::jvalue {
                        l: cover_string as JObject,
                    },
                    jni_sys::jvalue {
                        z: jni_sys::jboolean::from(now.playing),
                    },
                    jni_sys::jvalue {
                        j: millis_i64(now.position),
                    },
                    jni_sys::jvalue {
                        j: millis_i64(now.duration),
                    },
                ];
                call_static(env, class, id, args.as_ptr());
                let ok = exception_check(env) == 0;
                if !ok {
                    exception_clear(env);
                }
                delete_local(env, title as JObject);
                delete_local(env, artist as JObject);
                delete_local(env, album as JObject);
                if !cover_string.is_null() {
                    delete_local(env, cover_string as JObject);
                }
                if ok {
                    Ok(())
                } else {
                    Err("update 抛 Java 异常（已清除）".to_string())
                }
            })();
            delete_local(env, class);
            result
        })
    }
}
#[cfg(test)]
mod tests {
    use super::diff::{
        plan_publish, playback_status_label, position_delta, PublishPlan, Published,
    };
    use super::NowPlaying;
    use std::path::Path;
    use std::time::Duration;

    fn playing_at(position_ms: u64) -> NowPlaying<'static> {
        NowPlaying {
            title: "城市夜航",
            artist: "林晚",
            album: "",
            cover_path: None,
            playing: true,
            position: Duration::from_millis(position_ms),
            duration: Duration::from_secs(214),
        }
    }

    fn paused_at(position_ms: u64) -> NowPlaying<'static> {
        NowPlaying {
            playing: false,
            ..playing_at(position_ms)
        }
    }

    fn plan_of(last: &Published, now: Option<&NowPlaying<'_>>) -> PublishPlan {
        plan_publish(last, now.map(Published::from_now).as_ref())
    }

    #[test]
    fn first_track_publishes_everything() {
        let now = playing_at(0);
        let plan = plan_of(&Published::default(), Some(&now));
        assert_eq!(
            plan,
            PublishPlan {
                metadata: true,
                timeline: true,
                playback: true,
                clear: false,
            }
        );
    }

    #[test]
    fn identical_snapshot_sends_nothing() {
        let now = playing_at(73_000);
        let last = Published::from_now(&now);
        assert!(plan_of(&last, Some(&now)).is_idle());
    }

    #[test]
    fn position_needs_more_than_half_a_second() {
        let last = Published::from_now(&playing_at(0));
        // 阈值内（含边界 0.5s）：一个 WinRT 调用都不发。
        assert!(plan_of(&last, Some(&playing_at(400))).is_idle());
        assert!(plan_of(&last, Some(&playing_at(500))).is_idle());
        // 超过阈值：只推时间轴。
        let plan = plan_of(&last, Some(&playing_at(600)));
        assert!(!plan.metadata && !plan.playback && !plan.clear);
        assert!(plan.timeline);
        // 位置回退也按绝对值算（拖动 / 解码器回退）。
        let last = Published::from_now(&playing_at(5_000));
        assert!(plan_of(&last, Some(&playing_at(4_600))).is_idle());
        assert!(plan_of(&last, Some(&playing_at(4_400))).timeline);
    }

    #[test]
    fn pause_only_pushes_playback_status() {
        let now = playing_at(12_000);
        let last = Published::from_now(&now);
        let plan = plan_of(&last, Some(&paused_at(12_000)));
        assert_eq!(
            plan,
            PublishPlan {
                metadata: false,
                timeline: false,
                playback: true,
                clear: false,
            }
        );
    }

    #[test]
    fn track_change_republishes_metadata_and_timeline() {
        let last = Published::from_now(&playing_at(1_000));
        let mut next = playing_at(1_000);
        next.title = "第二首";
        let plan = plan_of(&last, Some(&next));
        assert_eq!(
            plan,
            PublishPlan {
                metadata: true,
                timeline: true,
                playback: false,
                clear: false,
            }
        );
    }

    #[test]
    fn cover_or_album_change_republishes_metadata() {
        let last = Published::from_now(&playing_at(2_000));
        let mut cover = playing_at(2_000);
        cover.cover_path = Some(Path::new("C:/covers/night.jpg"));
        assert!(plan_of(&last, Some(&cover)).metadata);

        let mut album = playing_at(2_000);
        album.album = "夜航";
        assert!(plan_of(&last, Some(&album)).metadata);
    }

    #[test]
    fn duration_change_pushes_timeline_only() {
        let last = Published::from_now(&playing_at(2_000));
        let mut now = playing_at(2_000);
        // 解码器时长覆盖 TDLib 元数据时长：标题作者不变，只更时间轴。
        now.duration = Duration::from_secs(200);
        let plan = plan_of(&last, Some(&now));
        assert!(!plan.metadata && !plan.playback && plan.timeline);
    }

    #[test]
    fn clear_happens_once_after_a_track_was_published() {
        let track = Published::from_now(&playing_at(1_000));
        // 上一帧有曲目：清一次。
        let plan = plan_of(&track, None);
        assert_eq!(
            plan,
            PublishPlan {
                clear: true,
                ..PublishPlan::default()
            }
        );
        // 清完以后 has_track=false：之后每帧无曲目都保持安静（不重复 ClearAll）。
        assert!(plan_of(&Published::default(), None).is_idle());
        // 从来没有曲目时同样不能碰系统会话（init 已经 SetIsEnabled(false) 过）。
        assert!(plan_of(&Published::default(), None).is_idle());
    }

    #[test]
    fn plan_labels_list_each_pushed_part() {
        assert_eq!(PublishPlan::default().label(), "");
        assert_eq!(
            PublishPlan {
                metadata: true,
                timeline: true,
                playback: true,
                clear: false,
            }
            .label(),
            "metadata+timeline+playback"
        );
        assert_eq!(
            PublishPlan {
                clear: true,
                ..PublishPlan::default()
            }
            .label(),
            "clear"
        );
        assert_eq!(
            PublishPlan {
                timeline: true,
                ..PublishPlan::default()
            }
            .label(),
            "timeline"
        );
    }

    #[test]
    fn playback_status_labels_match_winrt_values() {
        assert_eq!(playback_status_label(true), "Playing");
        assert_eq!(playback_status_label(false), "Paused");
    }

    #[test]
    fn position_delta_is_absolute() {
        let zero = Duration::ZERO;
        let half = Duration::from_millis(500);
        assert_eq!(position_delta(zero, half), half);
        assert_eq!(position_delta(half, zero), half);
        assert_eq!(position_delta(half, half), Duration::ZERO);
    }

    #[test]
    fn snapshot_captures_track_identity_fields() {
        let mut now = playing_at(1_000);
        now.cover_path = Some(Path::new("C:/covers/night.jpg"));
        let snapshot = Published::from_now(&now);
        assert!(snapshot.has_track);
        assert_eq!(snapshot.title, "城市夜航");
        assert_eq!(snapshot.artist, "林晚");
        assert_eq!(snapshot.album, "");
        assert_eq!(
            snapshot.cover_path.as_deref(),
            Some(Path::new("C:/covers/night.jpg"))
        );
        assert!(snapshot.playing);
        assert_eq!(snapshot.position, Duration::from_secs(1));
        assert_eq!(snapshot.duration, Duration::from_secs(214));
    }

    #[test]
    fn app_identity_constants_are_the_installer_contract() {
        // 进程 AUMID / 快捷方式属性 / 安装器里的名字必须一致，改动时三处一起改。
        assert_eq!(super::APP_USER_MODEL_ID, "tdeeeg.egui");
        assert_eq!(super::APP_DISPLAY_NAME, "tdeeeg");
        assert!(super::APP_USER_MODEL_ID.contains('.'));
    }

    #[test]
    fn start_menu_shortcut_paths_use_display_name() {
        let appdata = Path::new("C:/Users/me/AppData/Roaming");
        let portable = super::shortcut_path::from_appdata(appdata);
        assert_eq!(
            portable,
            Path::new(
                "C:/Users/me/AppData/Roaming/Microsoft/Windows/Start Menu/Programs/tdeeeg.lnk"
            )
        );
        // 安装器那条在同一目录的 tdeeeg 子目录里：运行期优先复用它。
        let installed = super::shortcut_path::installed(appdata);
        assert_eq!(
            installed,
            Path::new(
                "C:/Users/me/AppData/Roaming/Microsoft/Windows/Start Menu/Programs/tdeeeg/tdeeeg.lnk"
            )
        );
        assert_ne!(portable, installed);
        // 媒体面板显示的应用名 = 快捷方式文件名去掉后缀，必须与 APP_DISPLAY_NAME 一致。
        for path in [&portable, &installed] {
            assert_eq!(
                path.file_stem().and_then(|stem| stem.to_str()),
                Some(super::APP_DISPLAY_NAME)
            );
        }
    }
}
