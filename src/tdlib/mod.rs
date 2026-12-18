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
        "Desktop".to_owned(),
        std::env::consts::OS.to_owned(),
        env!("CARGO_PKG_VERSION").to_owned(),
    )
    .into())
}
