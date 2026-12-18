//! 运行时文件布局：可执行文件、`bin/` 原生依赖与资源查找。
//!
//! 发布包契约（Windows / Linux / macOS 一致）：
//!
//! ```text
//! tdeeeg(.exe)         主程序
//! assets/                   运行时资源：图标 / 字体 / TGS / shader / 模型 / 语言包
//!                           （不再编进二进制，查找规则见 src/assets.rs）
//! bin/tdjson.dll            TDLib（必需；缺失时主界面无法登录/同步真实数据）
//! bin/tensorflowlite_c.dll  语言识别运行时（可选；缺失时翻译门控降级）
//! avcodec-*.dll 等           FFmpeg 运行时（Windows 必需；与主程序同级，视频/壁纸/贴纸共用）
//! ```
//!
//! 为什么原生依赖统一放 `bin/`：
//! - 绿色版解压即用，安装版覆盖升级 / 卸载只动 exe + bin/ 两样东西；
//! - tdjson 这类库自带的传递依赖靠 `SetDllDirectoryW(bin)` 在 bin/ 里解析，
//!   不往系统目录写文件，也不用用户配 PATH；
//! - 搜索顺序仍保留 exe 同级，兼容开发目录（`cargo build` 时 build.rs 把库放在
//!   `<profile>/` 与 `<profile>/bin/`）。

use std::path::{Path, PathBuf};

/// 可执行文件所在目录；取不到时退化为当前工作目录。
pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 按发布布局找一个原生文件：
/// `<exe>/bin/<name>` → `<exe>/<name>` → `<cwd>/bin/<name>`（开发目录兜底）。
#[cfg(not(target_os = "android"))]
pub fn native_file(name: &str) -> Option<PathBuf> {
    let exe = exe_dir();
    for candidate in [
        exe.join("bin").join(name),
        exe.join(name),
        PathBuf::from("bin").join(name),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Android 上没有可找的「原生文件目录」：原生库都在 APK 的 `jniLibs/<abi>/` 里，
/// 系统解包后由 linker 按 soname 解析（见 `src/tdlib/mod.rs::find_library` 与
/// `crates/langdetect/src/runtime.rs::load_library` 的 Android 分支）。
#[cfg(target_os = "android")]
pub fn native_file(name: &str) -> Option<PathBuf> {
    let _ = name;
    None
}

// 数据目录位置覆盖文件：放在 exe 同级，记录用户自定义的绝对路径；默认没有它时用便携目录。
// 示例数据构建用另一套文件名（`-demo` 后缀）：两类构建共用同一个 exe 目录
// （target/debug）或同一个发布目录，共用一个引导文件的话，demo 里改一次数据目录，
// 正式客户端重启后也会跟着换目录。
/// 正式构建的引导文件名。
#[cfg(not(feature = "demo"))]
pub const DATA_LOCATION_FILE: &str = "tdeeeg-data-location.txt";
/// 示例数据构建的引导文件名（与正式构建隔离）。
#[cfg(feature = "demo")]
pub const DATA_LOCATION_FILE: &str = "tdeeeg-data-location-demo.txt";

/// 便携数据目录的文件夹名：`(发布版, 开发版)`。
///
/// 示例数据构建用独立的一套（`data-demo` / `run-data-demo`）：demo 同样会写 settings.json、
/// accounts.json 和语言包缓存，和正式客户端共用一个目录的话，跑一次截图就会改掉真实账户的
/// 偏好设置（参见 `app/ui_state.rs` 里 TD_SETTINGS_FIXED 的注释）。两类构建共用同一个
/// exe 目录 / 同一个仓库根目录，只靠文件名区分。
pub fn portable_dir_names() -> (&'static str, &'static str) {
    if cfg!(feature = "demo") {
        ("data-demo", "run-data-demo")
    } else {
        ("data", "run-data")
    }
}

/// 默认便携数据目录。
pub fn portable_data_dir() -> PathBuf {
    let (release, dev) = portable_dir_names();
    #[cfg(debug_assertions)]
    {
        let _ = release;
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(dev)
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = dev;
        exe_dir().join(release)
    }
}

/// 平台兜底数据目录：exe 目录不可写时使用。
pub fn system_data_dir() -> PathBuf {
    let name = "tdeeeg";
    if let Some(base) = std::env::var_os("APPDATA").map(PathBuf::from) {
        return base.join(name);
    }
    if let Some(base) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        return base.join(name);
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        return home.join(".local/share").join(name);
    }
    std::env::temp_dir().join(name)
}

fn is_writable_dir(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".tdeeeg-write-test-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// exe 同级的引导文件（便携目录可写时用）。
pub fn binary_bootstrap_file() -> PathBuf {
    exe_dir().join(DATA_LOCATION_FILE)
}

/// 系统兜底目录里的引导文件（exe 目录不可写时用）。
pub fn fallback_bootstrap_file() -> PathBuf {
    system_data_dir().join(DATA_LOCATION_FILE)
}

fn read_bootstrap(path: &Path) -> Option<PathBuf> {
    let raw = std::fs::read_to_string(path).ok()?;
    let raw = raw.trim();
    if raw.is_empty() {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

/// 读取自定义数据目录；优先 exe 同级引导，其次系统兜底目录里的引导。
pub fn custom_data_dir() -> Option<PathBuf> {
    read_bootstrap(&binary_bootstrap_file()).or_else(|| read_bootstrap(&fallback_bootstrap_file()))
}

// ── Android 目录布局 ──────────────────────────────────────────
//
// 安卓没有「exe 同级目录」，也没有可写的 HOME：内部 / 外部数据目录只能从 Activity 侧
// 的 Java API 取。进程入口（`src/main.rs` 的 `android_main`）在启动最早期注入一次：
//
// ```text
// /data/user/0/<包名>/files/                          ← 内部：TDLib 数据库、settings.json、语言包缓存
// /data/user/0/<包名>/files/TDLib/                     ← TDLib 的 LevelDB
// /storage/emulated/0/Android/data/<包名>/files/tdlib/ ← 外部：TDLib 的 files 缓存（大文件）
// ```
//
// 为什么分家：数据库要快、且不能被系统当缓存清理，放内部私有目录；媒体缓存体积大、
// 用户要能自己清，放应用专属外部目录（卸载随包删除，不需要任何存储权限）。
// 非 Android 平台不受影响：`files_dir` 仍是原来的 `<账户目录>/files`。

/// TDLib 媒体缓存在 Android 外部存储下的子目录名。
#[cfg(any(test, target_os = "android"))]
const TDLIB_CACHE_DIR: &str = "tdlib";

/// Android 上由 Activity 注入的两个根目录。
#[cfg(target_os = "android")]
#[derive(Debug, Clone)]
pub struct AndroidRoots {
    /// `Context.getFilesDir()`：`/data/user/0/<包名>/files`
    pub internal: PathBuf,
    /// `Context.getExternalFilesDir(null)`：`/storage/emulated/0/Android/data/<包名>/files`。
    /// 外部存储不可用（未挂载 / 无权限）时为 `None`，缓存退回内部目录。
    pub external: Option<PathBuf>,
}

#[cfg(target_os = "android")]
static ANDROID_ROOTS: std::sync::OnceLock<AndroidRoots> = std::sync::OnceLock::new();

/// 注入 Android 内部 / 外部数据目录（只生效一次；重复调用忽略并告警）。
#[cfg(target_os = "android")]
pub fn set_android_roots(internal: PathBuf, external: Option<PathBuf>) {
    if ANDROID_ROOTS
        .set(AndroidRoots { internal, external })
        .is_err()
    {
        eprintln!("[paths] Android 数据目录已注入过，本次忽略");
    }
}

/// 已注入的 Android 根目录。
#[cfg(target_os = "android")]
pub fn android_roots() -> Option<&'static AndroidRoots> {
    ANDROID_ROOTS.get()
}

/// 注入失败时的兜底：从 `/proc/self/cmdline` 取包名，推出 `/data/user/0/<包名>/files`。
///
/// 正常启动不会走到（Activity 一定会给 `internal_data_path`），但它比「退到不可写的
/// 当前目录 / 临时目录」安全得多：至少落在应用私有区。
#[cfg(target_os = "android")]
fn android_fallback_data_dir() -> Option<PathBuf> {
    let raw = std::fs::read("/proc/self/cmdline").ok()?;
    let first = raw.split(|byte| *byte == 0).next()?;
    let name = std::str::from_utf8(first).ok()?;
    // 同一应用的多进程会带 `:remote` 之类后缀，数据目录只认包名主体。
    let package = name.split(':').next().filter(|part| !part.is_empty())?;
    Some(PathBuf::from("/data/user/0").join(package).join("files"))
}

/// TDLib 的媒体缓存目录（每个账户一份）。
///
/// - 桌面：`<数据目录>/files`（与 `TDLib/` 同级，保持既有布局，升级不受影响）
/// - Android：`<外部目录>/tdlib/<账户目录相对路径>`；外部目录不可用时用内部 `<数据目录>/files`
pub fn files_dir(data_dir: &Path) -> PathBuf {
    #[cfg(not(target_os = "android"))]
    {
        data_dir.join("files")
    }
    #[cfg(target_os = "android")]
    {
        match android_roots() {
            Some(roots) => match roots.external.as_ref() {
                Some(external) => mirror_under(external, &roots.internal, data_dir),
                None => data_dir.join("files"),
            },
            None => data_dir.join("files"),
        }
    }
}

/// 把内部数据目录的相对位置映射到外部缓存根下：
/// `/data/.../files` → `<外部>/tdlib`，`/data/.../files/accounts/42` → `<外部>/tdlib/accounts/42`。
#[cfg(any(test, target_os = "android"))]
fn mirror_under(external: &Path, internal_root: &Path, data_dir: &Path) -> PathBuf {
    let rel = data_dir
        .strip_prefix(internal_root)
        .unwrap_or(Path::new(""));
    external.join(TDLIB_CACHE_DIR).join(rel)
}

/// 取 TDLib 媒体缓存目录并确保存在；Android 外部存储不可写时退回内部目录，
/// 不让客户端因为存储策略起不来（退回时打日志）。
pub fn prepare_files_dir(data_dir: &Path) -> Result<PathBuf, String> {
    let preferred = files_dir(data_dir);
    match std::fs::create_dir_all(&preferred) {
        Ok(()) => Ok(preferred),
        Err(error) => {
            #[cfg(not(target_os = "android"))]
            {
                Err(format!(
                    "创建文件目录 {} 失败：{error}",
                    preferred.display()
                ))
            }
            #[cfg(target_os = "android")]
            {
                let fallback = data_dir.join("files");
                std::fs::create_dir_all(&fallback).map_err(|fallback_error| {
                    format!(
                        "创建文件目录失败（外部 {}：{error}；内部 {}：{fallback_error}）",
                        preferred.display(),
                        fallback.display()
                    )
                })?;
                eprintln!(
                    "[paths] 外部缓存目录 {} 不可用（{error}），已退回内部目录 {}",
                    preferred.display(),
                    fallback.display()
                );
                Ok(fallback)
            }
        }
    }
}

/// 默认数据目录（Android）：Activity 注入的内部应用目录；未注入时按包名推断。
#[cfg(target_os = "android")]
pub fn default_data_dir() -> PathBuf {
    let dir = android_roots()
        .map(|roots| roots.internal.clone())
        .or_else(android_fallback_data_dir)
        .unwrap_or_else(|| std::env::temp_dir().join("tdeeeg"));
    if let Err(error) = std::fs::create_dir_all(&dir) {
        eprintln!("[paths] 创建数据目录 {} 失败：{error}", dir.display());
    }
    dir
}

/// 默认数据目录：优先便携目录；exe 目录不可写时自动降级到系统数据目录。
#[cfg(not(target_os = "android"))]
pub fn default_data_dir() -> PathBuf {
    let portable = portable_data_dir();
    if is_writable_dir(&portable) {
        portable
    } else {
        let fallback = system_data_dir();
        let _ = std::fs::create_dir_all(&fallback);
        fallback
    }
}

/// 当前实际数据目录（Android）：只有一个来源——Activity 注入的内部应用目录。
///
/// 不读 `tdeeeg-data-location.txt` 引导文件：安卓侧的「数据存放位置」需要 SAF 目录
/// 选择器，还没接（未验证，见 docs/changes）。
#[cfg(target_os = "android")]
pub fn resolve_data_dir() -> PathBuf {
    default_data_dir()
}

/// 当前实际数据目录：自定义 > 默认（便携优先，不可写时系统目录）。
#[cfg(not(target_os = "android"))]
pub fn resolve_data_dir() -> PathBuf {
    custom_data_dir().unwrap_or_else(default_data_dir)
}

/// 设置/清除自定义数据目录。
/// - Some(path)：必须是绝对路径，创建目录后把路径写进 exe 同级引导文件；
/// - None：删除引导文件，回到默认便携目录。
/// 修改后需要重启应用才能切换 TDLib / 设置 / 语言包所在目录。
fn write_bootstrap(path: &Path, value: Option<&Path>) -> Result<(), String> {
    match value {
        Some(value) => {
            std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))
                .map_err(|e| format!("创建引导文件目录失败：{e}"))?;
            std::fs::write(path, value.to_string_lossy().as_bytes())
                .map_err(|e| format!("写入引导文件 {} 失败：{e}", path.display()))
        }
        None => {
            if path.exists() {
                std::fs::remove_file(path)
                    .map_err(|e| format!("删除引导文件 {} 失败：{e}", path.display()))?;
            }
            Ok(())
        }
    }
}

pub fn set_custom_data_dir(path: Option<&Path>) -> Result<PathBuf, String> {
    match path {
        Some(path) => {
            if !path.is_absolute() {
                return Err("请选择绝对路径".to_owned());
            }
            if !is_writable_dir(path) {
                return Err(format!("数据目录不可写：{}", path.display()));
            }
            let binary = binary_bootstrap_file();
            let fallback = fallback_bootstrap_file();
            if is_writable_dir(&exe_dir()) && write_bootstrap(&binary, Some(path)).is_ok() {
                let _ = write_bootstrap(&fallback, None);
                return Ok(path.to_path_buf());
            }
            write_bootstrap(&fallback, Some(path))?;
            let _ = write_bootstrap(&binary, None);
            Ok(path.to_path_buf())
        }
        None => {
            let _ = write_bootstrap(&binary_bootstrap_file(), None);
            let _ = write_bootstrap(&fallback_bootstrap_file(), None);
            Ok(default_data_dir())
        }
    }
}

/// 启动时把 `bin/` 加进动态库搜索路径；创建窗口、加载 TDLib 之前调用一次即可。
///
/// Windows：`SetDllDirectoryW(bin)` 让 tdjson.dll 的传递依赖也在 `bin/` 里解析，
/// 同时移除「当前目录」这条不安全的默认搜索路径。其它平台由 RPATH / $ORIGIN 处理
/// （见 packaging/ 下的脚本），这里不需要额外动作。

#[cfg(test)]
mod data_location_tests {
    use super::*;

    #[test]
    fn custom_data_dir_roundtrip() {
        let bootstrap = binary_bootstrap_file();
        let previous = std::fs::read(&bootstrap).ok();
        let dir = std::env::temp_dir().join(format!("tdeeeg-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let saved = set_custom_data_dir(Some(&dir)).expect("set custom dir");
        assert_eq!(saved, dir);
        assert_eq!(resolve_data_dir(), dir);
        assert_eq!(custom_data_dir().as_deref(), Some(dir.as_path()));

        set_custom_data_dir(None).expect("reset dir");
        assert_eq!(resolve_data_dir(), portable_data_dir());
        assert!(custom_data_dir().is_none());

        let _ = std::fs::remove_dir_all(&dir);
        if let Some(bytes) = previous {
            let _ = std::fs::write(&bootstrap, bytes);
        } else {
            let _ = std::fs::remove_file(&bootstrap);
        }
    }

    /// 示例数据构建必须落在自己的目录，不能和正式客户端共用 settings.json / accounts.json。
    #[test]
    fn demo_folder_is_isolated() {
        let (release, dev) = portable_dir_names();
        if cfg!(feature = "demo") {
            assert_eq!((release, dev), ("data-demo", "run-data-demo"));
            assert!(DATA_LOCATION_FILE.contains("-demo"));
        } else {
            assert_eq!((release, dev), ("data", "run-data"));
            assert!(!DATA_LOCATION_FILE.contains("demo"));
        }
        let name = portable_data_dir()
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let expected = if cfg!(debug_assertions) { dev } else { release };
        assert_eq!(name, expected);
    }

    /// 桌面布局不变：TDLib 的 files 缓存仍在账户目录下的 `files/`。
    #[test]
    fn files_dir_keeps_desktop_layout() {
        assert_eq!(
            files_dir(Path::new("/data/tdeeeg")),
            Path::new("/data/tdeeeg/files")
        );
    }

    /// Android 外部缓存镜像内部目录结构：账户子目录必须跟着走，
    /// 否则多账户会共用同一个 TDLib files 目录。
    #[test]
    fn android_cache_mirrors_account_subdirs() {
        let external = Path::new("/storage/emulated/0/Android/data/app/files");
        let internal = Path::new("/data/user/0/app/files");
        assert_eq!(
            mirror_under(external, internal, internal),
            Path::new("/storage/emulated/0/Android/data/app/files/tdlib")
        );
        assert_eq!(
            mirror_under(external, internal, &internal.join("accounts/42")),
            Path::new("/storage/emulated/0/Android/data/app/files/tdlib/accounts/42")
        );
    }
}

/// 媒体播放层的数据目录。
///
/// libav* 是链接进二进制的，播放层不需要外部运行库：这个函数只提供一个可写目录给
/// 播放层做缓存占位，永远返回有效路径。保留函数是为了让 `MediaSession::local/tdlib`
/// 的签名不变。
pub fn media_runtime_dir() -> PathBuf {
    resolve_data_dir()
}

pub fn prepare_dll_search() {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        use windows::core::PCWSTR;
        use windows::Win32::System::LibraryLoader::SetDllDirectoryW;

        let dir = exe_dir().join("bin");
        if !dir.is_dir() {
            return;
        }
        let mut wide: Vec<u16> = dir.as_os_str().encode_wide().collect();
        wide.push(0);
        // SAFETY: `wide` 是带 NUL 的 UTF-16 缓冲，调用期间一直存活。
        unsafe {
            let _ = SetDllDirectoryW(PCWSTR(wide.as_ptr()));
        }
    }
}
