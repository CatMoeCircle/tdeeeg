//! TDLib 接入：tdjson 动态库 FFI + 阻塞接收线程。
//!
//! - 不再有 Tauri `State` / `AppHandle` / `emit`：update 直接进 mpsc 通道
//!   由 eframe 的 update 每帧取走并更新状态。
//! - 单账户单客户端（多账户注册表见 `src/accounts.rs`）。

use std::ffi::{c_char, c_double, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;

use libloading::Library;
use serde_json::Value;

use self::api::td_api as td;

pub mod api;
pub mod downloads;
pub mod file_stream;
pub mod queue;
pub mod stream_source;
pub mod trace;
pub mod uploads;

// The task scope excludes src/lib.rs; mount the playback adapter here instead
// of creating a second crate-root module declaration.
#[path = "../media/mod.rs"]
pub mod media;

pub use file_stream::{observe, shared, take_requests};
pub use media::RangeServer;

/// 构建期由 build.rs 从 `.env` 注入的 API 凭据。
/// Telegram 的 api_id/api_hash 是应用级凭据（不是用户密钥）
const BUILTIN_API_ID: &str = match option_env!("TD_BUILTIN_API_ID") {
    Some(value) => value,
    None => "",
};
const BUILTIN_API_HASH: &str = match option_env!("TD_BUILTIN_API_HASH") {
    Some(value) => value,
    None => "",
};

type CreateFn = unsafe extern "C" fn() -> *mut c_void;
type SendFn = unsafe extern "C" fn(*mut c_void, *const c_char);
type ReceiveFn = unsafe extern "C" fn(*mut c_void, c_double) -> *const c_char;
type DestroyFn = unsafe extern "C" fn(*mut c_void);

/// tdjson 句柄 + 已解析的符号。
pub struct TdLib {
    _lib: Library,
    client: *mut c_void,
    send_fn: SendFn,
    destroy_fn: DestroyFn,
    /// 通知接收线程在下一轮检查时退出。
    stop: Arc<AtomicBool>,
    /// 接收线程句柄：Drop 时先停线程再销毁 client，避免 receive-after-destroy 崩溃。
    receiver: Option<JoinHandle<()>>,
    /// 脱敏诊断轨迹：每个 client 独立，避免多账户互相覆盖。
    trace: trace::Trace,
}

impl TdLib {
    /// 加载动态库、创建客户端、启动接收线程。
    pub fn start(data_dir: &std::path::Path) -> Result<(Self, Receiver<Value>), String> {
        // TDLib 只会创建最后一层目录，父目录不存在时报 "拒绝访问"；
        // 这里先建好 TDLib/ 与 files/，父目录也跟着建出来。
        let db_dir = data_dir.join("TDLib");
        std::fs::create_dir_all(&db_dir)
            .map_err(|e| format!("创建数据目录 {} 失败: {e}", db_dir.display()))?;
        // 媒体缓存目录：桌面与数据库同根（`<账户目录>/files`）；Android 在应用专属外部
        // 目录（`Android/data/<包名>/files/tdlib/…`），外部不可用时 prepare_files_dir 已退回内部。
        crate::paths::prepare_files_dir(data_dir)?;

        let lib_path = find_library()?;
        let lib = unsafe { Library::new(&lib_path) }
            .map_err(|e| format!("加载 {} 失败: {e}", lib_path.display()))?;

        let create: CreateFn = *unsafe { lib.get(b"td_json_client_create") }
            .map_err(|e| format!("缺少 td_json_client_create: {e}"))?;
        let send_fn: SendFn = *unsafe { lib.get(b"td_json_client_send") }
            .map_err(|e| format!("缺少 td_json_client_send: {e}"))?;
        let receive: ReceiveFn = *unsafe { lib.get(b"td_json_client_receive") }
            .map_err(|e| format!("缺少 td_json_client_receive: {e}"))?;
        let destroy_fn: DestroyFn = *unsafe { lib.get(b"td_json_client_destroy") }
            .map_err(|e| format!("缺少 td_json_client_destroy: {e}"))?;

        let client = unsafe { create() };
        if client.is_null() {
            return Err("td_json_client_create 返回空指针".to_owned());
        }

        // TDLib 默认 verbosity=5（debug），会把每条 net_query 刷进终端；
        // 正式客户端只要 warning，排障时再临时调高。
        // 这里保留 expect 属 H12 例外一：set_log_verbosity_level(1) 是编译期常量请求，
        // 序列化不会失败、也不会含 NUL；真失败说明 typestate 层坏了，静默继续更糟。
        let quiet = CString::new(
            serde_json::to_string(&td::set_log_verbosity_level(1))
                .expect("常量 set_log_verbosity_level 序列化失败（编译期可证明不会发生）"),
        )
        .expect("常量请求序列化出 NUL（编译期可证明不会发生）");
        unsafe { (send_fn)(client, quiet.as_ptr()) };

        let trace = trace::Trace::new(data_dir, client as usize);
        let (tx, rx) = channel::<Value>();
        let stop = Arc::new(AtomicBool::new(false));
        // 降级：接收线程起不来时先销毁 client，再让上层走错误路径（不 panic，也不留半个客户端）。
        let Some(receiver) =
            spawn_receiver(client as usize, receive, tx, stop.clone(), trace.clone())
        else {
            unsafe { (destroy_fn)(client) };
            return Err(
                "TDLib 接收线程启动失败：客户端已销毁，请检查系统线程资源后重试".to_owned(),
            );
        };

        Ok((
            Self {
                _lib: lib,
                client,
                send_fn,
                destroy_fn,
                stop,
                receiver: Some(receiver),
                trace,
            },
            rx,
        ))
    }

    /// 发送一个 TDLib 请求（`@extra` 由调用方决定是否带）。
    pub fn send(&self, request: &Value) -> Result<(), String> {
        let text = serde_json::to_string(request).map_err(|e| e.to_string())?;
        let c = CString::new(text).map_err(|e| e.to_string())?;
        self.trace.request(request);
        unsafe { (self.send_fn)(self.client, c.as_ptr()) };
        Ok(())
    }

    /// 仅用于日志/验收：tdjson client 指针在生命周期内保持唯一。
    pub fn id(&self) -> usize {
        self.client as usize
    }

    /// 当前 client 的脱敏诊断快照。
    pub fn trace_snapshot(&self) -> Value {
        self.trace.snapshot()
    }
}

impl Drop for TdLib {
    fn drop(&mut self) {
        // 先让接收线程退出并 join，再销毁 client；否则线程可能正卡在
        // td_json_client_receive 里，destroy 之后调用会直接崩（0xC0000409）。
        self.stop.store(true, Ordering::Relaxed);
        if let Some(receiver) = self.receiver.take() {
            let _ = receiver.join();
        }
        unsafe { (self.destroy_fn)(self.client) };
    }
}

unsafe impl Send for TdLib {}

/// tdjson 动态库的候选路径：TDJSON_DIR（显式覆盖）→ exe/bin → exe 同级 → cwd/bin。
fn find_library() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let name = "tdjson.dll";
    #[cfg(target_os = "macos")]
    let name = "libtdjson.dylib";
    #[cfg(all(unix, not(target_os = "macos")))]
    let name = "libtdjson.so";

    if let Some(dir) = std::env::var_os("TDJSON_DIR") {
        let candidate = PathBuf::from(dir).join(name);
        if candidate.exists() {
            return Ok(candidate);
        }
    }

    // Android：APK 里 `jniLibs/<abi>/libtdjson.so` 由系统解包到应用私有目录，已经在
    // linker 命名空间的搜索路径上，直接给 soname 让 linker 解析——安卓没有 exe 同级目录
    // 可探（`native_file` 在那里恒为 None）。
    #[cfg(target_os = "android")]
    {
        return Ok(PathBuf::from(name));
    }

    #[cfg(not(target_os = "android"))]
    {
        if let Some(found) = crate::paths::native_file(name) {
            return Ok(found);
        }

        Err(format!(
            "未找到 {name}：请放到可执行文件同级或 bin/，或设置 TDJSON_DIR"
        ))
    }
}

/// 接收线程：阻塞读并解析成 JSON，经 mpsc 交给 UI 线程。
///
/// 启动失败返回 `None`（由 `TdLib::start` 转成错误），不 panic。
fn spawn_receiver(
    client: usize,
    receive: ReceiveFn,
    tx: Sender<Value>,
    stop: Arc<AtomicBool>,
    trace: trace::Trace,
) -> Option<JoinHandle<()>> {
    // 降级：线程创建失败时打印原因并返回 None，调用方销毁 client 后走错误路径。
    let spawned = std::thread::Builder::new()
        .name("tdlib-receive".to_owned())
        .spawn(move || {
            let ptr = client as *mut c_void;
            while !stop.load(Ordering::Relaxed) {
                // 50ms 超时：让线程有机会在退出/空闲时响应
                let res = unsafe { receive(ptr, 0.05) };
                if res.is_null() {
                    continue;
                }
                let json_str = unsafe { CStr::from_ptr(res) }
                    .to_string_lossy()
                    .into_owned();
                let Ok(value) = serde_json::from_str::<Value>(&json_str) else {
                    continue;
                };
                trace.incoming(&value);
                if tx.send(value).is_err() {
                    // UI 已退出，线程随之结束
                    break;
                }
            }
        });
    match spawned {
        Ok(handle) => Some(handle),
        Err(error) => {
            eprintln!("[tdlib] 无法启动 tdlib 接收线程：{error}");
            None
        }
    }
}

/// 数据根目录：默认便携式（exe 同级 `data/`；开发构建用仓库 `run-data/`；
/// 示例数据构建单独用 `data-demo/` / `run-data-demo/`，和正式客户端互不影响），
/// 自定义位置由 exe 同级的 `tdeeeg-data-location.txt` 引导；不再使用 AppData。
pub fn default_data_dir() -> PathBuf {
    crate::paths::resolve_data_dir()
}

/// setTdlibParameters 请求体。
/// 启动 TDLib 的参数：API 凭据优先用登录设置里的自定义值，缺失时回退
/// 构建期从 `.env` 注入的凭据。运行时不依赖环境变量。
#[derive(Clone, Debug, Default)]
pub struct TdlibConfig {
    /// 使用 Telegram 测试数据中心（登录设置 → API）
    pub use_test_dc: bool,
    /// 自定义 API ID（登录设置里填过才有效）
    pub api_id: Option<i64>,
    /// 自定义 API Hash
    pub api_hash: Option<String>,
    /// TDLib system_language_code（设置 → 语言）
    pub system_language_code: String,
}

/// 传给 TDLib `setTdlibParameters` 的 `device_model`。
///
/// Android：设备名（`ro.product.model`）→ 设备代号（`ro.product.device`）→ `Android`。
/// 桌面：Windows 读 SMBIOS 的 `SystemProductName`（读不到退回 `BaseBoardProduct`），
/// Linux 读 DMI 的 `product_name`（读不到退回 `board_name`），macOS 读 `hw.model`；
/// 都读不到时退回系统名。任何平台都不再把桌面的 `Desktop` 发给 Telegram。
fn tdlib_device_model() -> String {
    #[cfg(target_os = "android")]
    let model = pick_device_model(
        android_system_property(c"ro.product.model").as_deref(),
        android_system_property(c"ro.product.device").as_deref(),
    );
    #[cfg(not(target_os = "android"))]
    let model = desktop_device_model();
    model.unwrap_or_else(|| device_model_os_fallback().to_owned())
}

/// 设备名完全读不到时的兜底：用系统名，不再回退到 `Desktop`。
fn device_model_os_fallback() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "Windows"
    }
    #[cfg(target_os = "macos")]
    {
        "macOS"
    }
    #[cfg(target_os = "linux")]
    {
        "Linux"
    }
    #[cfg(target_os = "android")]
    {
        "Android"
    }
    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        std::env::consts::OS
    }
}

/// 设备名的选择规则：先取设备名，空白或主板占位符时退回设备代号；都不可用返回 `None`。
fn pick_device_model(model: Option<&str>, codename: Option<&str>) -> Option<String> {
    [model, codename]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty() && !is_placeholder_device_name(value))
        .map(str::to_owned)
}

/// 主板固件里常见的占位字符串，不能当设备名发给 Telegram。
fn is_placeholder_device_name(value: &str) -> bool {
    [
        "System Product Name",
        "System Manufacturer",
        "To be filled by O.E.M.",
        "Default string",
        "Not Applicable",
        "Not Specified",
    ]
    .iter()
    .any(|placeholder| value.eq_ignore_ascii_case(placeholder))
}

/// 桌面设备名：Windows 读固件写入注册表的 SMBIOS 字符串。
#[cfg(target_os = "windows")]
fn desktop_device_model() -> Option<String> {
    pick_device_model(
        windows_bios_string("SystemProductName").as_deref(),
        windows_bios_string("BaseBoardProduct").as_deref(),
    )
}

/// 读 `HKLM\HARDWARE\DESCRIPTION\System\BIOS` 下的 SMBIOS 字符串值。
#[cfg(target_os = "windows")]
fn windows_bios_string(value: &str) -> Option<String> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

    let name: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buffer = [0u16; 256];
    let mut bytes = (buffer.len() * std::mem::size_of::<u16>()) as u32;
    // SAFETY: `name` 以 NUL 结尾且在本调用期间存活；`buffer` 有 256 个 u16，
    // `bytes` 是它的字节数；RegGetValueW 只在成功时写入该缓冲区。
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("HARDWARE\\DESCRIPTION\\System\\BIOS"),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    // 注册表字符串以 NUL 结尾，`bytes` 含结尾 NUL。
    let chars = (bytes as usize / std::mem::size_of::<u16>()).saturating_sub(1);
    Some(String::from_utf16_lossy(&buffer[..chars.min(buffer.len())]))
}

/// 桌面设备名：Linux 读 DMI（ARM 板卡没有 DMI 时读 device-tree 的 model）。
#[cfg(target_os = "linux")]
fn desktop_device_model() -> Option<String> {
    fn read(path: &str) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }
    pick_device_model(
        read("/sys/class/dmi/id/product_name").as_deref(),
        read("/sys/class/dmi/id/board_name").as_deref(),
    )
    .or_else(|| {
        pick_device_model(
            read("/proc/device-tree/model").as_deref(),
            read("/sys/firmware/devicetree/base/model").as_deref(),
        )
    })
}

/// 桌面设备名：macOS 读 sysctl 的 `hw.model`。
#[cfg(target_os = "macos")]
fn desktop_device_model() -> Option<String> {
    fn sysctl_string(name: &CStr) -> Option<String> {
        let mut len = 0usize;
        // SAFETY: 只查询所需长度：oldp 为 null、oldlenp 指向本函数的 len。
        let status = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if status != 0 || len == 0 {
            return None;
        }
        let mut buffer = vec![0u8; len];
        // SAFETY: `buffer` 长度至少为 len 字节，oldlenp 指向同一个 len。
        let status = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                buffer.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if status != 0 {
            return None;
        }
        buffer.truncate(len);
        String::from_utf8(buffer).ok()
    }
    let model = sysctl_string(c"hw.model");
    pick_device_model(model.as_deref(), None)
}

/// 未接固件读取的其它桌面系统：返回 `None`，由调用方退回系统名。
#[cfg(not(any(
    target_os = "android",
    target_os = "windows",
    target_os = "linux",
    target_os = "macos"
)))]
fn desktop_device_model() -> Option<String> {
    None
}

/// 读 Android 系统属性（`ro.product.model` / `ro.product.device`）。
///
/// 用 bionic 一直导出的 `__system_property_get`（NDK r28 仍可用），不依赖 JVM attach，
/// 避免调用线程不是 UI 线程时拿不到 `JNIEnv`。
#[cfg(target_os = "android")]
fn android_system_property(name: &CStr) -> Option<String> {
    // bionic 的旧式属性读取接口；Android 所有受支持 API 级别都导出。
    extern "C" {
        fn __system_property_get(name: *const c_char, value: *mut c_char) -> std::ffi::c_int;
    }
    // PROP_VALUE_MAX：系统属性值的最大长度（含结尾 NUL）。
    const PROP_VALUE_MAX: usize = 92;
    let mut buf = [0 as c_char; PROP_VALUE_MAX];
    // SAFETY: `name` 是有效的 C 字符串；`buf` 由本函数独占，长度为 PROP_VALUE_MAX，
    // bionic 最多写入 PROP_VALUE_MAX 字节并保证以 NUL 结尾。
    let len = unsafe { __system_property_get(name.as_ptr(), buf.as_mut_ptr()) };
    if len <= 0 {
        return None;
    }
    // SAFETY: 上面的调用保证 `buf` 以 NUL 结尾，且长度不超过 PROP_VALUE_MAX。
    let value = unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned();
    Some(value)
}

/// setTdlibParameters 请求体。
///
/// 凭据来源：登录设置里的自定义 API ID / Hash → 构建期注入的 `.env` 凭据。
/// 两者都没有时返回错误（开屏会展示错误并提供登录设置入口，而不是干等授权态）。
pub fn set_tdlib_parameters(
    dir: &std::path::Path,
    config: &TdlibConfig,
) -> Result<crate::tdlib::api::TdRequest, String> {
    let api_id = match config.api_id {
        Some(id) if id > 0 => id,
        _ => {
            let raw = BUILTIN_API_ID.trim();
            if raw.is_empty() {
                return Err(
                    "缺少 API 凭据：请在登录设置里填写自定义 API ID / Hash，\n或把 TG_API_ID / TG_API_HASH 写进项目根目录的 .env 后重新构建"
                        .to_owned(),
                );
            }
            raw.parse::<i64>()
                .map_err(|_| "构建期注入的 TG_API_ID 不是数字".to_owned())?
        }
    };
    let api_id =
        i32::try_from(api_id).map_err(|_| "API ID 超出 TDLib 请求的 int32 范围".to_owned())?;
    let api_hash = match &config.api_hash {
        Some(hash) if !hash.is_empty() => hash.clone(),
        _ => {
            let hash = BUILTIN_API_HASH.trim();
            if hash.is_empty() {
                return Err(
                    "缺少 API 凭据：请在登录设置里填写自定义 API ID / Hash，\n或把 TG_API_ID / TG_API_HASH 写进项目根目录的 .env 后重新构建"
                        .to_owned(),
                );
            }
            hash.to_owned()
        }
    };
    #[cfg(debug_assertions)]
    eprintln!(
        "[tdlib] setTdlibParameters api_id={api_id} api_hash_len={} use_test_dc={}",
        api_hash.len(),
        config.use_test_dc
    );
    let system_language_code = if config.system_language_code.is_empty() {
        "zh-hans".to_owned()
    } else {
        config.system_language_code.clone()
    };

    // 数据库留在数据目录（Android 上是内部存储 `/data/user/0/<包名>/files/TDLib`）；
    // 媒体缓存走 paths::prepare_files_dir（Android 上是应用专属外部目录）。
    let files_dir = crate::paths::prepare_files_dir(dir)?;

    // enable_storage_optimizer / ignore_file_names 在当前 TDLib 声明层中不存在：
    // 声明层没有这两个字段，传了也无法编译，这里不再发送。
    Ok(td::set_tdlib_parameters(
        config.use_test_dc,
        dir.join("TDLib").to_string_lossy().into_owned(),
        files_dir.to_string_lossy().into_owned(),
        String::new(),
        true,
        true,
        true,
        true,
        api_id,
        api_hash,
        system_language_code,
        tdlib_device_model(),
        std::env::consts::OS.to_owned(),
        env!("CARGO_PKG_VERSION").to_owned(),
    )
    .into())
}

#[cfg(test)]
mod tests {
    use super::pick_device_model;

    #[test]
    fn device_model_prefers_device_name() {
        assert_eq!(
            pick_device_model(Some("Pixel 9"), Some("tokay")).as_deref(),
            Some("Pixel 9")
        );
    }

    #[test]
    fn device_model_falls_back_to_codename() {
        assert_eq!(
            pick_device_model(Some(""), Some("tokay")).as_deref(),
            Some("tokay")
        );
        assert_eq!(
            pick_device_model(Some("   "), Some(" tokay ")).as_deref(),
            Some("tokay")
        );
        assert_eq!(
            pick_device_model(None, Some("tokay")).as_deref(),
            Some("tokay")
        );
    }

    #[test]
    fn device_model_handles_missing_properties() {
        assert_eq!(pick_device_model(None, None), None);
        assert_eq!(pick_device_model(Some(""), Some("  ")), None);
    }

    #[test]
    fn device_model_skips_firmware_placeholders() {
        assert_eq!(
            pick_device_model(Some("System Product Name"), Some("B660M")).as_deref(),
            Some("B660M")
        );
        assert_eq!(
            pick_device_model(Some("To be filled by O.E.M."), None),
            None
        );
    }

    #[test]
    fn device_model_never_falls_back_to_desktop() {
        let model = super::tdlib_device_model();
        assert_ne!(model, "Desktop");
        assert!(!model.trim().is_empty());
    }
}
