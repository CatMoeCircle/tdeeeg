//! 进程启动：桌面 `main` 与 Android `android_main` 共用的那一套。
//!
//! **为什么放在 lib 里**：Android 的 `NativeActivity` 加载的是 **cdylib**
//! （`libtdeeeg_lib.so`），然后 dlsym `android_main`。这个符号只能由 lib 目标导出；
//! 写在 `src/main.rs` 里只会编进 bin，运行时找不到入口 → 一打开就闪退。

use std::sync::mpsc;
use std::sync::Mutex;

use crate::{app, instance, paths, theme};

/// 应用图标（圆角透明底）。
///
/// 运行时用来设置窗口图标（任务栏 / Alt-Tab / Linux 窗口管理器）；Windows exe 文件本身的
/// 图标由 build.rs 把 assets/app/icon.ico 编进资源段。
fn app_icon() -> eframe::egui::IconData {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(crate::assets::bytes(
        "assets/app/icon-512.png",
    )));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    // 内置图标解析失败不该炸整个进程：退化成无图标（H12 / V3）。
    let Ok(mut reader) = decoder.read_info() else {
        eprintln!("[icon] 应用图标 PNG 解码失败，跳过窗口图标");
        return eframe::egui::IconData::default();
    };
    let mut buf = vec![0; reader.output_buffer_size()];
    let Ok(info) = reader.next_frame(&mut buf) else {
        eprintln!("[icon] 应用图标 PNG 读取失败，跳过窗口图标");
        return eframe::egui::IconData::default();
    };
    if info.color_type != png::ColorType::Rgba {
        // 非 RGBA（例如调色板 PNG）不该崩：宁可用默认图标（H12）。
        eprintln!("[icon] 应用图标不是 RGBA PNG，跳过窗口图标");
        return eframe::egui::IconData::default();
    }
    buf.truncate(info.buffer_size());
    eframe::egui::IconData {
        rgba: buf,
        width: info.width,
        height: info.height,
    }
}

/// 把 panic 落到数据目录：Android 上 stderr 在 logcat 里不一定看得到，
/// 闪退时至少能 `adb pull /data/user/0/<包名>/files/crash.log` 拿到原因。
fn install_panic_log() {
    let path = paths::default_data_dir().join("crash.log");
    std::panic::set_hook(Box::new(move |info| {
        eprintln!("[panic] {info}");
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            use std::io::Write as _;
            let _ = writeln!(file, "[{stamp}] {info}");
        }
    }));
}

/// 启动前的一次性准备：动态库搜索路径、系统字体、单实例锁。
///
/// 桌面与 Android 入口共用；Android 上进程入口是 `android_main`，`main` 不会被调用。
fn initialize() -> SingleInstance {
    install_panic_log();
    // 资源不再编进二进制（见 src/assets.rs）：发布包缺 assets/ 时集中报一次，
    // 界面各调用点随后按各自的降级路径收尾。
    if let Some(problem) = crate::assets::startup_check() {
        eprintln!("[assets] {problem}");
    }
    // 先把 <exe>/bin 加进 DLL 搜索路径：tdjson.dll 的传递依赖、TFLite 运行时都在那里。
    // Android 上是 no-op：原生库在 APK 的 jniLibs 里，由 linker 按 soname 解析。
    paths::prepare_dll_search();
    theme::install_system_font();

    // 双进程构建：这里只解析 `--in-process`（出现即强制同进程 TDLib）并如实报告运行模式。
    // 真正的开关只有一处：`ipc::TdClient::start` 里的 `ipc::forced_in_process()`（同样扫描
    // argv，不引入新的环境变量）。core 的拉起保持惰性——首次打开账户（App 初始化路径）
    // 时才 spawn + 握手，避免窗口出现前先阻塞十几秒。
    #[cfg(feature = "dual-process")]
    {
        let in_process = std::env::args().any(|arg| arg == "--in-process");
        if in_process {
            eprintln!("[app] --in-process：强制同进程 TDLib，不启动 tdeeeg-core");
        } else {
            eprintln!("[app] 双进程模式：core 在首次打开账户时由 ipc 惰性拉起");
        }
    }

    // 单实例：先占数据目录的进程锁，再让 App 去 spawn core / 打开 TDLib。
    // 已有实例在跑时把 argv 转交过去，本进程直接退出（绝不能拉起第二套 core）。
    // 拿不到锁、也拿不到「已有实例」结论时只告警并继续启动（单实例保护尽力而为，
    // 不再 exit(1)）：最坏情况是两个进程抢同一个 TDLib 目录，由 core 的 open 校验兜底。
    acquire_single_instance()
}

/// 桌面入口（`src/main.rs` 直接调它）。
pub fn run() -> eframe::Result<()> {
    let primary = initialize();
    launch(primary, native_options(None))
}

/// Android 的进程入口：由 android-activity 在 Activity 起好后调用。
///
/// `android_main` 是系统约定的符号名（APK 用 NativeActivity 启动，见 Cargo.toml 的
/// cdylib 说明）；内部 / 外部数据目录只能从这里的 Activity 取，所以它是启动时第一个
/// 碰 `paths` 的动作（见 src/paths.rs 的 Android 段）。
#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: StartupApp) {
    // 必须先注入 AssetManager：字体 / 语言包都从 APK 的 assets/ 读，缺了会让字体解析
    // panic（harfrust failed to parse font），表现就是启动即闪退。
    crate::assets::set_asset_manager(app.asset_manager());
    // FFmpeg 的 MediaCodec 要靠 JVM 查硬件 codec 名，必须在任何解码器打开前注册。
    crate::tdlib::media::ffmpeg_decoder::register_java_vm(app.vm_as_ptr());
    // 视频直出（MediaCodec → SurfaceTexture → OES 纹理）也要靠同一个 JVM 建 Surface。
    crate::tdlib::media::android_surface::set_java_vm(app.vm_as_ptr());
    // HDR 视频的独立 SurfaceView + wgpu 呈现层也要经 JNI 调 TdeeegActivity。
    crate::tdlib::media::hdr_wgpu::set_java_vm(app.vm_as_ptr());
    // 音乐播放的系统媒体会话（MediaSession / 通知栏 / 锁屏）经 JNI 调 Kotlin 桥，用同一个 JVM。
    crate::smtc::set_java_vm(app.vm_as_ptr());
    // 系统栏图标明暗切换（媒体查看器全屏浮层 / 深色主题）也要走 JNI 调 TdeeegActivity。
    crate::app_lifecycle::set_java_vm(app.vm_as_ptr());
    // 数据目录只能从 Activity 取；不注入的话 android_roots() 永远是 None，
    // native_library_dir() 也就拿不到插件目录，播放器会报 no such element factory。
    {
        let internal = app.internal_data_path();
        let external = app.external_data_path();
        if let Some(internal) = internal {
            crate::paths::set_android_roots(internal, external);
        }
    }
    let primary = initialize();
    // 启动分段日志：Android 上没有控制台，这几行是判断「慢」还是「卡死」的唯一线索
    // （实测 .so 冷加载 + TDLib 初始化合计十几秒）。
    eprintln!("[app] initialize 完成，准备建窗口");
    let options = native_options(Some(app));
    eprintln!("[app] native_options 完成，进入 launch");
    if let Err(error) = launch(primary, options) {
        eprintln!("[app] 启动失败：{error}");
    }
    // Activity 结束（用户点关闭 / 系统回收）后必须让**进程**也退出：
    // 1) winit 的 EventLoop 一个进程只能建一次，进程留着的话下次从桌面点图标会
    //    因为「重复建 event loop」直接失败，看起来就是「点了没反应」；
    // 2) TDLib 接收线程 / 激活转发线程都还在，进程不会自己结束。
    // exit(0) 之前 launch 已经发过 SHUTDOWN（dual-process），日志也已 flush 到 stderr。
    eprintln!("[app] android_main 结束，退出进程");
    std::process::exit(0);
}

/// Android 入口收到的 Activity 句柄；其它平台没有这个对象，用 `()` 占位，
/// 这样 `native_options` 只需要写一份。
#[cfg(target_os = "android")]
type StartupApp = winit::platform::android::activity::AndroidApp;
#[cfg(not(target_os = "android"))]
type StartupApp = ();

/// 窗口与 eframe 选项。位置 / 尺寸记忆跟数据目录走（不依赖 eframe 的 persistence）。
fn native_options(android_app: Option<StartupApp>) -> eframe::NativeOptions {
    // 非 Android 平台没有 Activity 句柄：参数只为共用签名而存在。
    #[cfg(not(target_os = "android"))]
    let _ = android_app;

    let viewport = eframe::egui::ViewportBuilder::default()
        .with_title("tdeeeg")
        .with_icon(app_icon())
        // 去掉 Windows 原生标题栏：改用 egui 自绘标题栏 + 窗口按钮
        .with_decorations(false)
        // 允许亚克力透出（无此选项时视口不透明，DWM 背景被挡住）
        .with_transparent(true)
        .with_resizable(true);
    // 桌面才有窗口位置 / 尺寸记忆与最小尺寸。Android 的 surface 由系统按屏幕 / 旋转给，
    // 恢复桌面的 1100×680 / 760 最小宽度会把手机竖屏直接撑成横屏两栏布局。
    #[cfg(not(target_os = "android"))]
    let viewport = {
        let mut viewport = viewport
            .with_inner_size([1100.0, 680.0])
            .with_min_inner_size([760.0, 480.0]);
        // 窗口位置 / 尺寸记忆：几何跟数据目录走（不依赖 eframe 的 persistence feature）。
        if let Some(saved) = crate::window_state::load(&paths::resolve_data_dir()) {
            viewport = crate::window_state::apply_viewport(viewport, &saved);
        }
        viewport
    };
    eframe::NativeOptions {
        viewport,
        // 输入框的图片 / 文件粘贴需要自己按内容类型分派；若保留 egui-winit 默认处理，
        // 它会在混合剪贴板上固定先取文本，并吞掉文件列表-only 的 Ctrl+V。
        clipboard_shortcuts: false,
        // Android 上 eframe 要求必须给 Activity 句柄，否则事件循环建不起来。
        #[cfg(target_os = "android")]
        android_app,
        ..Default::default()
    }
}

/// 真正把窗口跑起来；「已有实例」时直接返回（argv 已转交给主实例）。
fn launch(primary: SingleInstance, options: eframe::NativeOptions) -> eframe::Result<()> {
    if let SingleInstance::Exit = &primary {
        return Ok(());
    }
    // 锁句柄活到这个函数结束 = 持锁（drop 即释放）。绑定出来一是要「真的读一次那个
    // 字段」（否则 dead_code 会报 field 0 is never read），二是让生命周期显式可见。
    let _held: Option<instance::Primary> = match primary {
        SingleInstance::Primary(handle) => Some(handle),
        SingleInstance::ContinueWithoutLock | SingleInstance::Exit => None,
    };
    let result = eframe::run_native(
        "tdeeeg",
        options,
        Box::new(|cc| {
            // 激活转发线程需要视口上下文：拿到就交给它（Focus + request_repaint）。
            if let Ok(mut slot) = UI_CONTEXT.lock() {
                *slot = Some(cc.egui_ctx.clone());
            }
            Ok(Box::new(app::App::new(cc)))
        }),
    );
    // 任何退出路径（正常关闭 / 渲染错误）都要发 SHUTDOWN：`static SHARED` 不会析构，
    // 否则 core 只能靠父进程看门狗在 ≤2s 后强杀（04 §8.1）。Secondary / 无窗口路径
    // 不会走到这里；on_exit 已经调过一次时这里是幂等 no-op。
    #[cfg(feature = "dual-process")]
    crate::ipc::shutdown_shared();
    result
}

/// eframe 建出来的 egui 视口上下文：激活转发线程用它把已有窗口提到前台。
///
/// 主实例在 App 的 creator 闭包里写入；没有窗口的生命周期里恒为 `None`。
static UI_CONTEXT: Mutex<Option<eframe::egui::Context>> = Mutex::new(None);

/// 单实例结果：区分「已有实例（转交后退出）」「没拿到锁但允许继续」「本进程持有锁」。
enum SingleInstance {
    /// 本进程是主实例；句柄必须活到进程结束（drop = 释放进程锁）。
    Primary(instance::Primary),
    /// 单实例保护初始化失败：打印 warning 后继续启动（尽力而为）。
    ContinueWithoutLock,
    /// 已有实例在运行：argv 已转交（或转交失败），调用方直接返回 Ok(()).
    Exit,
}

/// 单实例保护：必须在 spawn core / 打开 TDLib 之前调用——TDLib 的 LevelDB 目录只能被
/// 一个进程打开。回调跑在监听线程里，只做「塞 channel」——UI 与前台化都在
/// [`start_activation_forwarder`] 里做。
fn acquire_single_instance() -> SingleInstance {
    let data_dir = paths::resolve_data_dir();
    let (activation_tx, activation_rx) = mpsc::channel::<instance::ActivationRequest>();
    let acquired = instance::acquire(&data_dir, std::env::args().collect(), move |request| {
        // 监听线程只入队：任何 UI / 前台化动作都不能在这里做（会阻塞下一次 accept）。
        let _ = activation_tx.send(request);
    });
    match acquired {
        Ok(instance::Acquire::Primary(primary)) => {
            start_activation_forwarder(activation_rx);
            SingleInstance::Primary(primary)
        }
        Ok(instance::Acquire::Secondary(secondary)) => {
            match &secondary.error {
                Some(error) => {
                    eprintln!("[instance] 已有实例在运行，但命令行转交失败: {error}（本进程退出）");
                }
                None => eprintln!(
                    "[instance] 已有实例在运行（pid={:?}），命令行已转交，本进程退出",
                    secondary.primary_pid
                ),
            }
            SingleInstance::Exit
        }
        Err(error) => {
            // 单实例保护尽力而为：锁 / 监听初始化失败时继续启动，不让用户起不来。
            // 最坏情况是两个实例抢同一个 TDLib 目录，由 core 侧账户目录校验兜底。
            eprintln!("[instance] 单实例初始化失败: {error}（继续启动，单实例保护不可用）");
            SingleInstance::ContinueWithoutLock
        }
    }
}

/// 激活请求 → UI：监听线程只入队，这里在后台线程里把它转成 egui 视口指令。
///
/// 用 `ViewportCommand::Focus` + `request_repaint` 把已有窗口提到前台（走 winit，跨平台），
/// 不直接调系统 API，也不阻塞监听线程。
///
/// TODO(wire): 第二次启动带的参数（例如 `--in-process`）还没有「打开什么」的 UI 语义，
/// 先只做前台化；等 UI 侧有消费入口再把 `args` 接给 App。
fn start_activation_forwarder(requests: mpsc::Receiver<instance::ActivationRequest>) {
    let spawned = std::thread::Builder::new()
        .name("tdeeeg-activation-ui".to_string())
        .spawn(move || {
            while let Ok(request) = requests.recv() {
                eprintln!(
                    "[instance] 收到第二次启动的激活请求（{} 个参数，cwd={}）",
                    request.args.len(),
                    request.cwd
                );
                let context = UI_CONTEXT.lock().ok().and_then(|slot| slot.clone());
                match context {
                    Some(context) => {
                        // 托盘可能已经把窗口藏起来了：只发 Focus 不会显示，统一走 reveal。
                        crate::tray::reveal_main_window(&context);
                    }
                    // 窗口还没建好（极早期被激活）：没有 ctx 可用，只留日志。
                    None => eprintln!("[instance] egui 上下文尚未就绪，本次激活只记日志"),
                }
            }
        });
    if let Err(error) = spawned {
        eprintln!("[instance] 启动激活转发线程失败: {error}");
    }
}
