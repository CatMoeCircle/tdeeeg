//! tdeeeg-core：TDLib 会话宿主进程（见 docs/multiprocess/）。
//!
//! 职责：
//! - **唯一加载 tdjson 的进程**：每个账户一个 TdLib client，池化在 HashMap<account, TdLib>；
//! - **控制面客户端**（口径 A，按 02 §2.3）：UI 先 bind 监听，core 用 local::connect_retry 连过去；
//! - 连上后立刻发 HELLO(kind=1)，等 HELLO_ACK(kind=2)：2s 内没等到或 accepted=false 即 exit 3；
//! - 服务循环：REQUEST 交给 td_json_client_send；client 收到的回包 / update **原样**封装成
//!   RESPONSE / UPDATE 发回；ACCOUNT_OP 按 02 §8 语义；PING / PONG 心跳；
//!   SHUTDOWN 先停 client 接收线程再 destroy、随后 exit 0；对端消失（EOF）走同一收尾；
//! - 账户目录删除（reinit / remove）只能由 core 做：TDLib 的文件句柄在本进程里。
//!
//! 契约来源：
//! - docs/multiprocess/02-ipc-protocol.md：帧、消息表、account 路由、ACCOUNT_OP 状态机、错误码；
//! - docs/multiprocess/04-lifecycle-supervision.md：argv、退出码、守护（EOF 看门狗）、日志落点。
//!
//! 本文件只做进程编排，不重写 TDLib 访问层：FFI 与接收线程仍由 tdeeeg_lib::tdlib::TdLib
//! 提供（start / send / Drop 保证「先停接收线程再 destroy」）。
//!
//! 未验证项（与 02 §14 / 04 §12 一致，落地后需真机验收）：
//! - interprocess 在 Windows 命名管道 / Unix UDS 上的真实行为、残留 socket 的语义；
//! - tdjson 在发布包 bin/ 布局下的实际命中（本文件只做三档预检并写日志，真正加载在 TdLib::start）；
//! - Windows / macOS 的父进程存活探测（本文件只在 Linux 上直接读 /proc，其余平台交给 socket EOF 看门狗）。

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use tdeeeg_lib::accounts::valid_account_id;
use tdeeeg_lib::tdlib::TdLib;
use tdeeeg_ipc::frame::Frame;
use tdeeeg_ipc::local::{self, LocalTransport};
use tdeeeg_ipc::message::{
    AccountOp, Event, Hello, Message, Response, Role, Update, KIND_ACCOUNT_OP, KIND_DATA_REF,
    KIND_EVENT, KIND_FRAME_FORMAT, KIND_HELLO, KIND_HELLO_ACK, KIND_PING, KIND_PONG, KIND_REQUEST,
    KIND_RESPONSE, KIND_SHM_ANNEX, KIND_SHM_READY, KIND_SHUTDOWN, KIND_UPDATE, PROTOCOL_VERSION,
};
use tdeeeg_ipc::transport::{Transport, TransportHandle};

// ---------------------------------------------------------------------------
// 协议常量
// ---------------------------------------------------------------------------

/// HELLO 里声明的共享内存 ABI 版本（02 §3.1）。本期不启用数据面，只做握手声明。
const ABI_VERSION: u16 = 1;

/// 启动期失败退出码（02 §2.3 / 04 §2.1：找不到 tdjson、连不上 UI、握手被拒）。
const EXIT_STARTUP_FAILURE: i32 = 3;
/// 正常退出（SHUTDOWN、shutdown_all、对端 EOF）。
const EXIT_OK: i32 = 0;

/// HELLO 发出后等 HELLO_ACK 的硬超时（02 §3.2）。
const HELLO_ACK_TIMEOUT: Duration = Duration::from_secs(2);
/// 控制面连接重试预算（02 §2.3 步骤 4：core 侧最多重试 3s）。
const CONNECT_BUDGET: Duration = Duration::from_secs(3);
const CONNECT_INTERVAL: Duration = Duration::from_millis(100);
/// close() 后等 authorizationStateClosed 的上限（02 §8，沿用 runtime.rs 的 5s）。
const CLOSE_WAIT: Duration = Duration::from_secs(5);
/// 服务循环的读超时：让心跳、父进程检查、退出标志能被及时处理。
const RECV_TICK: Duration = Duration::from_millis(100);
/// 心跳发送间隔（02 §5：PING 每 2s 一发）。
const PING_INTERVAL: Duration = Duration::from_secs(2);
/// 父进程存活检查间隔（04 §3.3）。
const PARENT_CHECK_INTERVAL: Duration = Duration::from_secs(2);
/// 删账户目录的重试节奏：25 次 × 200ms（02 §8）。
const DELETE_ATTEMPTS: u32 = 25;
const DELETE_BACKOFF: Duration = Duration::from_millis(200);
/// @extra → request_id 关联表的软上限：超过就整体清空（只影响 trace，不影响业务）。
const REQUEST_MAP_LIMIT: usize = 8192;
/// 停止某个 client 后等它的转发线程收尾的上限。
const PUMP_JOIN_BUDGET: Duration = Duration::from_secs(2);

/// ACCOUNT_OP 的 op 编码（02 §8）。
const OP_OPEN: u8 = 1;
const OP_CLOSE: u8 = 2;
const OP_REINIT: u8 = 3;
const OP_SHUTDOWN_ALL: u8 = 4;
const OP_REMOVE: u8 = 5;

/// EVENT 的 code 编号（02 §10）。crate 目前只提供裸 u16，编号在这里按文档固化。
const EVENT_ACCOUNT_NOT_FOUND: u16 = 0x0002;
const EVENT_ACCOUNT_BUSY: u16 = 0x0003;
const EVENT_ACCOUNT_OPEN_FAILED: u16 = 0x0004;
const EVENT_ALREADY_OPEN: u16 = 0x0005;
const EVENT_REINIT_FAILED: u16 = 0x000A;
const EVENT_UNSUPPORTED: u16 = 0x000C;
const EVENT_INVALID_ACCOUNT: u16 = 0x000E;
const EVENT_REMOVE_FAILED: u16 = 0x000F;

/// ACCOUNT_OP 完成的成功回执。
///
/// 02 §8 多处引用「EVENT OpDone」，但 §10 的 code 表只编到 0x000F，没给 OpDone 编号
/// （02 §14 已把「EVENT 的字节布局与编号」列为设计补齐项）。这里取 0x0010：
/// UI 可以当作「该 op 已完成」处理，也可以忽略。
const EVENT_OP_DONE: u16 = 0x0010;

// ---------------------------------------------------------------------------
// argv（04 §2.1 的契约；core 不读 TD_* 调试环境变量）
// ---------------------------------------------------------------------------

/// core 的启动参数。全部来自 argv：数据目录、app 目录、端点名都由 UI 解析后传绝对路径。
#[derive(Debug, Clone)]
struct Args {
    /// --role：必须是 core（同一个 exe 可被误启动，靠它立刻拒绝）。
    role: String,
    /// --ipc：控制面端点**名**（不是路径，由 UI 生成后权威下发）。
    ipc_name: String,
    /// --parent-pid：UI 进程 pid（存活校验 + 日志对账）。
    parent_pid: Option<u32>,
    /// --data-dir：绝对路径数据目录（core 不调 resolve_data_dir）。
    data_dir: PathBuf,
    /// --app-dir：主程序目录（tdjson 第三档搜索位置）。
    app_dir: PathBuf,
    /// --build-id：UI 期望的构建标识（握手回显 + 同源自检）。
    build_id: String,
    /// --epoch：本次实例代号（仅日志用；数据面本期不启用）。
    epoch: u32,
}

impl Args {
    fn parse(argv: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let mut role: Option<String> = None;
        let mut ipc_name: Option<String> = None;
        let mut parent_pid: Option<u32> = None;
        let mut data_dir: Option<String> = None;
        let mut app_dir: Option<String> = None;
        let mut build_id: Option<String> = None;
        let mut epoch: u32 = 0;

        let mut argv = argv.peekable();
        while let Some(raw) = argv.next() {
            let flag = raw.to_string_lossy().into_owned();
            match flag.as_str() {
                "--role" => role = Some(next_value(&mut argv, "--role")?),
                "--ipc" | "--ipc-name" => ipc_name = Some(next_value(&mut argv, "--ipc")?),
                "--parent-pid" => {
                    let value = next_value(&mut argv, "--parent-pid")?;
                    parent_pid = Some(
                        value
                            .parse::<u32>()
                            .map_err(|_| format!("--parent-pid 不是合法 pid: {value}"))?,
                    );
                }
                "--data-dir" => data_dir = Some(next_value(&mut argv, "--data-dir")?),
                "--app-dir" => app_dir = Some(next_value(&mut argv, "--app-dir")?),
                "--build-id" => build_id = Some(next_value(&mut argv, "--build-id")?),
                "--epoch" => {
                    let value = next_value(&mut argv, "--epoch")?;
                    epoch = value
                        .parse::<u32>()
                        .map_err(|_| format!("--epoch 不是合法 u32: {value}"))?;
                }
                // 契约里存在但 core 侧当前不消费的参数：显式吃掉取值，避免被当成位置参数。
                "--log-level" | "--tdlib-trace" => {
                    let _ = next_value(&mut argv, flag.as_str())?;
                }
                other if other.starts_with("--") => {
                    // 未知开关不阻断启动（前向兼容），但要留下证据。
                    eprintln!("[core] 忽略未知参数: {other}");
                }
                _ => {}
            }
        }

        let role = role.ok_or_else(|| "缺少 --role".to_string())?;
        let ipc_name = ipc_name.ok_or_else(|| "缺少 --ipc".to_string())?;
        let data_dir = PathBuf::from(data_dir.ok_or_else(|| "缺少 --data-dir".to_string())?);
        let app_dir = PathBuf::from(app_dir.ok_or_else(|| "缺少 --app-dir".to_string())?);
        let build_id = build_id.unwrap_or_else(core_build_id);

        if !data_dir.is_absolute() {
            return Err(format!("--data-dir 必须是绝对路径: {}", data_dir.display()));
        }
        if !app_dir.is_absolute() {
            return Err(format!("--app-dir 必须是绝对路径: {}", app_dir.display()));
        }
        if ipc_name.trim().is_empty() {
            return Err("--ipc 不能为空".to_string());
        }

        Ok(Self {
            role,
            ipc_name,
            parent_pid,
            data_dir,
            app_dir,
            build_id,
            epoch,
        })
    }
}

/// 取一个开关后面的取值。
fn next_value<I: Iterator<Item = OsString>>(argv: &mut I, flag: &str) -> Result<String, String> {
    argv.next()
        .map(|value| value.to_string_lossy().into_owned())
        .ok_or_else(|| format!("{flag} 缺少取值"))
}

/// core 自身的编译期构建标识。
///
/// 02 §3.3 建议的 <版本>+<git 短 hash>[.dirty]-<profile> 依赖 build.rs 的 git 注入，
/// 而仓库目前只注入 API 凭据（见 src/tdlib/mod.rs 顶部）。这里退化为 <版本>+core-<profile>：
/// 够用来区分 dev / release 与版本号，git 短 hash 待 P2 补。
fn core_build_id() -> String {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    format!("{}+core-{profile}", env!("CARGO_PKG_VERSION"))
}

// ---------------------------------------------------------------------------
// 日志：<data_dir>/logs/core.log（02 §11 / 04 §9；路径与文件名是新增约定）
// ---------------------------------------------------------------------------

struct Logger {
    file: Mutex<Option<File>>,
    path: PathBuf,
}

impl Logger {
    /// 建 logs/ 并打开 core.log（追加）。失败只降到 stderr，不阻断启动。
    fn open(data_dir: &Path) -> Arc<Self> {
        let dir = data_dir.join("logs");
        let path = dir.join("core.log");
        let file = std::fs::create_dir_all(&dir).ok().and_then(|()| {
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .ok()
        });
        Arc::new(Self {
            file: Mutex::new(file),
            path,
        })
    }

    fn log(&self, level: &str, message: impl AsRef<str>) {
        let line = format!("[{}] {level} {}\n", wall_clock(), message.as_ref());
        if let Ok(mut slot) = self.file.lock() {
            if let Some(file) = slot.as_mut() {
                let _ = file.write_all(line.as_bytes());
                let _ = file.flush();
            }
        }
        eprint!("{line}");
    }

    fn info(&self, message: impl AsRef<str>) {
        self.log("INFO", message);
    }

    fn warn(&self, message: impl AsRef<str>) {
        self.log("WARN", message);
    }

    fn error(&self, message: impl AsRef<str>) {
        self.log("ERROR", message);
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

/// 日志时间戳：<unix 秒>.<毫秒>。不引时间库，排障只需要可比的绝对时间。
fn wall_clock() -> String {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}.{:03}", elapsed.as_secs(), elapsed.subsec_millis())
}

fn lock_map(map: &Mutex<HashMap<String, u32>>) -> MutexGuard<'_, HashMap<String, u32>> {
    map.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    let args = match Args::parse(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("[core] argv 解析失败: {error}");
            return EXIT_STARTUP_FAILURE;
        }
    };

    // role 必须是 core：同一个 exe 被当成 core 拉起时立刻拒绝（04 §2.1）。
    if args.role != "core" {
        eprintln!("[core] --role 必须是 core，实际是 {:?}", args.role);
        return EXIT_STARTUP_FAILURE;
    }

    let log = Logger::open(&args.data_dir);
    log.info(format!(
        "启动：pid={} parent_pid={:?} epoch={} data_dir={} app_dir={} ipc={} build_id={}",
        std::process::id(),
        args.parent_pid,
        args.epoch,
        args.data_dir.display(),
        args.app_dir.display(),
        args.ipc_name,
        args.build_id
    ));
    log.info(format!("日志文件: {}", log.path().display()));
    log.info(format!(
        "构建标识：core={} argv={}",
        core_build_id(),
        args.build_id
    ));

    // 父进程校验：能读到自身 ppid 的平台才硬校验，其余平台交给 socket EOF 看门狗。
    match (our_parent_pid(), args.parent_pid) {
        (Some(actual), Some(expected)) if actual != expected => {
            log.error(format!(
                "--parent-pid={expected} 与真实父进程 {actual} 不符，拒绝启动"
            ));
            return EXIT_STARTUP_FAILURE;
        }
        (None, Some(expected)) => {
            log.warn(format!(
                "本平台读不到自身 ppid，--parent-pid={expected} 只用于日志与存活探测"
            ));
        }
        _ => {}
    }

    // tdjson 三档预检（04 §2.1）：自身目录 → 自身目录/bin → app-dir/bin。
    // 真正的加载在 TdLib::start 里（它自己按 TDJSON_DIR → exe/bin → exe → cwd/bin 找），
    // 这里只把结果写进日志：三档全不中时给出可读的早期信号。
    match locate_tdjson(&args.app_dir) {
        Some(path) => log.info(format!("tdjson 预检命中: {}", path.display())),
        None => log.warn(
            "tdjson 三档预检未命中（自身目录 / 自身目录/bin / app-dir/bin），交给 TdLib::start 继续找",
        ),
    }

    // 控制面：UI 先 bind，core 连过去；最多重试 3s（02 §2.3 步骤 4）。
    let transport = match local::connect_retry(&args.ipc_name, CONNECT_BUDGET, CONNECT_INTERVAL) {
        Ok(transport) => transport,
        Err(error) => {
            log.error(format!("连接控制面 {} 失败: {error}", args.ipc_name));
            return EXIT_STARTUP_FAILURE;
        }
    };
    log.info("控制面已连接，开始握手");

    if let Err(reason) = handshake(&transport, &args, &log) {
        log.error(format!("握手失败: {reason}"));
        return EXIT_STARTUP_FAILURE;
    }

    // 写句柄共享同一条连接、同一个写锁（local.rs 的 try_clone）：转发线程只管发，读仍归主循环。
    let handle: TransportHandle = match transport.try_clone() {
        Ok(clone) => Arc::new(clone),
        Err(error) => {
            log.error(format!("复制控制面写句柄失败: {error}"));
            return EXIT_STARTUP_FAILURE;
        }
    };
    let sender = Sender {
        handle,
        log: log.clone(),
    };
    let mut core = Core::new(log.clone(), args.data_dir.clone(), sender);
    let code = core.serve(&transport, args.parent_pid);
    // 无论走哪条退出路径，都要先把 client 停掉（TdLib::Drop：停接收线程 → destroy）。
    core.shutdown_all("退出收尾");
    log.info(format!("core 退出，code={code}"));
    code
}

/// 握手：发 HELLO，2s 内等 HELLO_ACK（02 §3.1 / §3.2）。
fn handshake(transport: &LocalTransport, args: &Args, log: &Logger) -> Result<(), String> {
    let hello = Hello {
        protocol: PROTOCOL_VERSION,
        abi: ABI_VERSION,
        role: Role::Core,
        pid: std::process::id(),
        build_id: args.build_id.clone(),
        app_dir: args.app_dir.to_string_lossy().into_owned(),
        data_dir: args.data_dir.to_string_lossy().into_owned(),
        nonce: nonce_from_ipc_name(&args.ipc_name),
    };
    let payload = Message::Hello(hello)
        .encode_payload()
        .map_err(|error| format!("HELLO 编码失败: {error}"))?;
    let frame =
        Frame::new(KIND_HELLO, 0, payload).map_err(|error| format!("HELLO 组帧失败: {error}"))?;
    transport
        .send(frame)
        .map_err(|error| format!("发送 HELLO 失败: {error}"))?;

    let deadline = Instant::now() + HELLO_ACK_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(format!(
                "{}s 内没有收到 HELLO_ACK",
                HELLO_ACK_TIMEOUT.as_secs()
            ));
        }
        match transport.recv_timeout(remaining) {
            Ok(Some(frame)) => {
                if frame.kind != KIND_HELLO_ACK {
                    return Err(format!("握手首帧不是 HELLO_ACK（kind={}）", frame.kind));
                }
                let ack = match Message::decode_payload(KIND_HELLO_ACK, &frame.payload) {
                    Ok(Message::HelloAck(ack)) => ack,
                    Ok(_) => return Err("HELLO_ACK 解出的不是 HelloAck".to_string()),
                    Err(error) => return Err(format!("HELLO_ACK 解码失败: {error}")),
                };
                if !ack.accepted {
                    return Err(format!("UI 拒绝连接: {}", ack.reason));
                }
                if ack.build_id != args.build_id {
                    log.warn(format!(
                        "构建标识不一致：core={} ui={}（02 §3.4 要求同源构建）",
                        args.build_id, ack.build_id
                    ));
                }
                log.info(format!(
                    "握手完成：ui_pid={} epoch={} ui_build_id={}",
                    ack.pid, ack.epoch, ack.build_id
                ));
                return Ok(());
            }
            Ok(None) => continue,
            Err(error) => return Err(format!("等待 HELLO_ACK 时连接断开: {error}")),
        }
    }
}

/// 从端点名里取实例号（02 §3.1 的 nonce）。
///
/// Windows 管道名形如 \\.\pipe\tdeeeg-<sid>-<nonce>-<pid>，取倒数第二段数字；
/// Linux 的 <hash>.sock 与 macOS 的 core.sock 里没有可解析的实例号，填 0（02 §2.2）。
fn nonce_from_ipc_name(name: &str) -> u64 {
    let tail = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let stem = tail.split('.').next().unwrap_or(tail);
    let parts: Vec<&str> = stem.split('-').collect();
    parts
        .len()
        .checked_sub(2)
        .and_then(|index| parts.get(index))
        .and_then(|nonce| nonce.parse::<u64>().ok())
        .unwrap_or(0)
}

#[cfg(windows)]
fn tdjson_file_name() -> &'static str {
    "tdjson.dll"
}

#[cfg(target_os = "macos")]
fn tdjson_file_name() -> &'static str {
    "libtdjson.dylib"
}

#[cfg(all(unix, not(target_os = "macos")))]
fn tdjson_file_name() -> &'static str {
    "libtdjson.so"
}

/// tdjson 三档定位（04 §2.1）：自身目录 → 自身目录/bin → app-dir/bin。
fn locate_tdjson(app_dir: &Path) -> Option<PathBuf> {
    let name = tdjson_file_name();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    [
        exe_dir.join(name),
        exe_dir.join("bin").join(name),
        app_dir.join("bin").join(name),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file())
}

// ---------------------------------------------------------------------------
// 父进程存活（04 §3.3）
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn our_parent_pid() -> Option<u32> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // comm 字段可能含空格与括号，取最后一个 ')' 之后：state(0) ppid(1) ...
    let rest = stat.rsplit_once(')')?.1.trim();
    rest.split_whitespace().nth(1)?.parse::<u32>().ok()
}

#[cfg(not(target_os = "linux"))]
fn our_parent_pid() -> Option<u32> {
    None
}

#[cfg(target_os = "linux")]
fn parent_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// Windows / macOS 不做主动探测（未验证），由控制面 socket EOF 兜底。
#[cfg(not(target_os = "linux"))]
fn parent_alive(_pid: u32) -> bool {
    true
}

// ---------------------------------------------------------------------------
// 出站帧
// ---------------------------------------------------------------------------

/// 出站帧的薄封装：持有一个可克隆的发送句柄 + 日志。
///
/// 传输层保证「一帧一次 write_all」，句柄内部串行化；每个账户的转发线程各自持有 clone，
/// 于是**同一账户内的输出顺序**天然等于该 client 接收线程拿到顺序（02 §9）。
#[derive(Clone)]
struct Sender {
    handle: TransportHandle,
    log: Arc<Logger>,
}

impl Sender {
    fn frame(&self, kind: u16, request_id: u32, payload: Vec<u8>) -> Result<(), String> {
        let frame = Frame::new(kind, request_id, payload)
            .map_err(|error| format!("组帧失败（kind={kind}）: {error}"))?;
        self.handle
            .send(frame)
            .map_err(|error| format!("写控制面失败: {error}"))
    }

    fn message(&self, message: &Message, request_id: u32) -> Result<(), String> {
        let payload = message
            .encode_payload()
            .map_err(|error| format!("消息编码失败: {error}"))?;
        self.frame(message.kind(), request_id, payload)
    }

    /// PING / PONG：空 payload、request_id=0（02 §4 规则 8）。
    fn control(&self, kind: u16) -> Result<(), String> {
        let frame = Frame::empty(kind).map_err(|error| format!("组帧失败: {error}"))?;
        self.handle
            .send(frame)
            .map_err(|error| format!("写控制面失败: {error}"))
    }

    /// 发一条 EVENT（02 §10）。失败只记日志：控制面断了由读循环收尾。
    fn event(&self, code: u16, account: &str, message: &str) {
        let event = Event {
            code,
            account: account.to_string(),
            message: message.to_string(),
        };
        if let Err(error) = self.message(&Message::Event(event), 0) {
            self.log.warn(format!("发送 EVENT 失败: {error}"));
        }
    }

    /// 发一条 RESPONSE / UPDATE：payload 就是 TDLib 的 JSON 原始字节（02 §6.1）。
    /// 返回 false 表示写失败（转发线程据此退出，控制面读循环会走同一收尾）。
    fn td_json(&self, response: bool, account: &str, json: Vec<u8>, request_id: u32) -> bool {
        let message = if response {
            Message::Response(Response {
                account: account.to_string(),
                json,
            })
        } else {
            Message::Update(Update {
                account: account.to_string(),
                json,
            })
        };
        match self.message(&message, request_id) {
            Ok(()) => true,
            Err(error) => {
                self.log.warn(format!("发送 TDLib 输出失败: {error}"));
                false
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 账户池
// ---------------------------------------------------------------------------

/// 一个已打开的账户：TdLib client + 它的转发线程。
struct Account {
    id: String,
    dir: PathBuf,
    client: Option<TdLib>,
    /// 转发线程看到 authorizationStateClosed 时置位（close 语义的等待条件）。
    closed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    pump: Option<JoinHandle<()>>,
}

impl Account {
    fn open(
        id: &str,
        dir: &Path,
        sender: &Sender,
        log: &Arc<Logger>,
        requests: Arc<Mutex<HashMap<String, u32>>>,
    ) -> Result<Self, String> {
        let (client, updates) = TdLib::start(dir)?;
        log.info(format!(
            "账户 {id} client 就绪 id={} dir={}",
            client.id(),
            dir.display()
        ));

        let closed = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        // 降级：转发线程起不来就没法把 TDLib 输出送到 UI —— 直接返回错误，由调用方回事件给 UI。
        let Some(pump) = spawn_pump(
            id.to_string(),
            updates,
            sender.clone(),
            requests,
            closed.clone(),
            stop.clone(),
            log.clone(),
        ) else {
            return Err(format!("账户 {id} 的转发线程启动失败"));
        };

        Ok(Self {
            id: id.to_string(),
            dir: dir.to_path_buf(),
            client: Some(client),
            closed,
            stop,
            pump: Some(pump),
        })
    }

    /// close 的完整步骤（02 §8）：发 close() → 等 authorizationStateClosed（≤5s）
    /// → Drop（先停接收线程再 destroy）。超时也继续，不能卡死重登/退出流程。
    fn shutdown(&mut self, log: &Logger) {
        if let Some(client) = self.client.take() {
            let close = serde_json::json!({ "@type": "close" });
            if let Err(error) = client.send(&close) {
                log.warn(format!("账户 {} 发送 close 失败: {error}", self.id));
            }
            let deadline = Instant::now() + CLOSE_WAIT;
            while Instant::now() < deadline {
                if self.closed.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if !self.closed.load(Ordering::Relaxed) {
                log.warn(format!(
                    "账户 {} 等 authorizationStateClosed 超时（{}s），继续销毁",
                    self.id,
                    CLOSE_WAIT.as_secs()
                ));
            }
            // Drop：stop 接收线程 → join → td_json_client_destroy（见 src/tdlib/mod.rs）。
            drop(client);
            log.info(format!("账户 {} client 已销毁", self.id));
        }

        self.stop.store(true, Ordering::Relaxed);
        if let Some(pump) = self.pump.take() {
            if !join_with_budget(pump, PUMP_JOIN_BUDGET) {
                log.warn(format!("账户 {} 转发线程未在预算内退出，已脱离", self.id));
            }
        }
    }
}

/// 每个账户一条转发线程：TDLib 输出 → RESPONSE / UPDATE。
///
/// 形状沿用 src/tdlib/mod.rs 的「一个 client 一条阻塞接收线程 → mpsc」；这里多做的事只有两件：
/// 1. 按 @extra 把回包关联回 UI 的 request_id（02 §7：request_id 由 UI 分配、core 原样回填）；
/// 2. 把 authorizationStateClosed 记到共享标志上，供 close 等待。
/// 启动失败返回 `None`（由 `Account::open` 转成打开失败错误），不 panic。
fn spawn_pump(
    account: String,
    updates: Receiver<Value>,
    sender: Sender,
    requests: Arc<Mutex<HashMap<String, u32>>>,
    closed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    log: Arc<Logger>,
) -> Option<JoinHandle<()>> {
    // 降级：线程起不来时不 panic —— 返回 None 让 Account::open 走错误路径。
    // log 要同时给线程和失败分支用：跨线程共享同一份日志器，才 clone Arc（H11 允许）。
    let error_log = Arc::clone(&log);
    let spawned = std::thread::Builder::new()
        .name(format!("td-pump-{account}"))
        .spawn(move || loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let value = match updates.recv_timeout(Duration::from_millis(200)) {
                Ok(value) => value,
                Err(RecvTimeoutError::Timeout) => continue,
                // client 被销毁后发送端随之消失：正常退出路径。
                Err(RecvTimeoutError::Disconnected) => break,
            };

            if value.get("@type").and_then(Value::as_str) == Some("authorizationStateClosed") {
                closed.store(true, Ordering::Relaxed);
            }

            let extra = value
                .get("@extra")
                .and_then(Value::as_str)
                .filter(|key| !key.is_empty())
                .map(str::to_owned);
            let (is_response, request_id) = match extra {
                Some(key) => (true, lock_map(&requests).remove(&key).unwrap_or(0)),
                None => (false, 0),
            };

            let json = match serde_json::to_vec(&value) {
                Ok(json) => json,
                Err(error) => {
                    log.warn(format!("账户 {account} 的 TDLib 输出无法序列化: {error}"));
                    continue;
                }
            };
            // 发送是在这个线程里同步阻塞的：句柄内部有锁，保证一帧一次 write_all（02 §4 规则 4）。
            // 写失败说明控制面已断，直接退出；控制面读循环会走同一收尾。
            if !sender.td_json(is_response, &account, json, request_id) {
                log.warn(format!("账户 {account} 的转发线程因写失败退出"));
                break;
            }
        });
    match spawned {
        Ok(handle) => Some(handle),
        Err(error) => {
            error_log.error(format!("TDLib 转发线程启动失败: {error}"));
            None
        }
    }
}

// ---------------------------------------------------------------------------
// 服务循环
// ---------------------------------------------------------------------------

struct Core {
    log: Arc<Logger>,
    data_dir: PathBuf,
    sender: Sender,
    accounts: HashMap<String, Account>,
    /// @extra → request_id：REQUEST 进来时登记，回包时取出（02 §7）。
    requests: Arc<Mutex<HashMap<String, u32>>>,
    shutdown_requested: bool,
    saw_pong: bool,
    last_pong: Instant,
    unsupported_warned: bool,
    heartbeat_warned: Instant,
}

impl Core {
    fn new(log: Arc<Logger>, data_dir: PathBuf, sender: Sender) -> Self {
        Self {
            log,
            data_dir,
            sender,
            accounts: HashMap::new(),
            requests: Arc::new(Mutex::new(HashMap::new())),
            shutdown_requested: false,
            saw_pong: false,
            last_pong: Instant::now(),
            unsupported_warned: false,
            heartbeat_warned: Instant::now(),
        }
    }

    /// 主循环：读帧 → 分发；同时做心跳与父进程检查。返回进程退出码。
    fn serve(&mut self, transport: &LocalTransport, parent_pid: Option<u32>) -> i32 {
        let mut last_rx = Instant::now();
        let mut last_ping = Instant::now();
        let mut last_parent_check = Instant::now();

        loop {
            match transport.recv_timeout(RECV_TICK) {
                Ok(Some(frame)) => {
                    last_rx = Instant::now();
                    if let Some(code) = self.handle_frame(frame) {
                        return code;
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    // 对端消失（EOF / 管道断开）：04 §3.3 的快速路径——不等 SHUTDOWN、直接收尾退出。
                    self.log
                        .warn(format!("控制面不可读，按对端消失处理: {error}"));
                    break;
                }
            }

            if self.shutdown_requested {
                break;
            }

            // 心跳：每 2s 一发 PING；对端 10s 没有 PONG 只告警，不作为退出条件
            // （EOF 才是可靠兜底；两侧 PONG 实现不同步时不该误杀 core，见 02 §5 补充约定）。
            if last_ping.elapsed() >= PING_INTERVAL {
                last_ping = Instant::now();
                if let Err(error) = self.sender.control(KIND_PING) {
                    self.log.warn(format!("发送 PING 失败: {error}"));
                }
                if self.saw_pong
                    && self.last_pong.elapsed() > Duration::from_secs(10)
                    && self.heartbeat_warned.elapsed() > Duration::from_secs(10)
                {
                    self.heartbeat_warned = Instant::now();
                    self.log
                        .warn("对端 10s 未回 PONG（控制面可能变慢，继续观察）");
                }
            }

            if last_parent_check.elapsed() >= PARENT_CHECK_INTERVAL {
                last_parent_check = Instant::now();
                if let Some(pid) = parent_pid {
                    if !parent_alive(pid) {
                        self.log
                            .warn(format!("父进程 {pid} 已消失，按对端消失处理"));
                        break;
                    }
                }
            }

            // 长时间完全静默也留一条证据，方便对账「UI 卡住」与「core 卡住」。
            if last_rx.elapsed() > Duration::from_secs(30) {
                last_rx = Instant::now();
                self.log.info("控制面 30s 无入站帧（仅心跳维持）");
            }
        }

        EXIT_OK
    }

    /// 处理一帧。返回 Some(code) 表示要求进程退出。
    fn handle_frame(&mut self, frame: Frame) -> Option<i32> {
        let Frame {
            kind,
            request_id,
            payload,
            ..
        } = frame;
        match kind {
            KIND_REQUEST => {
                self.handle_request(request_id, &payload);
                None
            }
            KIND_ACCOUNT_OP => self.handle_account_op(&payload),
            KIND_PING => {
                if let Err(error) = self.sender.control(KIND_PONG) {
                    self.log.warn(format!("回复 PONG 失败: {error}"));
                }
                None
            }
            KIND_PONG => {
                self.saw_pong = true;
                self.last_pong = Instant::now();
                None
            }
            KIND_SHUTDOWN => {
                let graceful = match Message::decode_payload(KIND_SHUTDOWN, &payload) {
                    Ok(Message::Shutdown(shutdown)) => shutdown.graceful,
                    _ => true,
                };
                self.log
                    .info(format!("收到 SHUTDOWN（graceful={graceful}），开始收尾"));
                self.shutdown_requested = true;
                None
            }
            KIND_DATA_REF | KIND_SHM_ANNEX | KIND_SHM_READY | KIND_FRAME_FORMAT => {
                // 本期不启用数据面：收到即 Unsupported，只记一次（02 §5 补充约定）。
                if !self.unsupported_warned {
                    self.unsupported_warned = true;
                    self.log
                        .info("收到数据面帧但数据面未启用，回 EVENT Unsupported");
                }
                self.sender.event(
                    EVENT_UNSUPPORTED,
                    "",
                    "本版本未启用共享内存数据面（DATA_REF/SHM_ANNEX/SHM_READY/FRAME_FORMAT）",
                );
                None
            }
            KIND_HELLO_ACK => {
                self.log.warn("重复的 HELLO_ACK 已忽略");
                None
            }
            KIND_HELLO => {
                self.log
                    .warn("收到方向错误的 HELLO（core 才是发起方），已忽略");
                None
            }
            KIND_RESPONSE | KIND_UPDATE | KIND_EVENT => {
                self.log.warn(format!(
                    "收到方向错误的消息 kind={kind} request_id={request_id}，已忽略"
                ));
                None
            }
            _ => {
                self.sender.event(EVENT_UNSUPPORTED, "", "未知消息 kind");
                None
            }
        }
    }

    /// REQUEST → td_json_client_send（02 §5 / §6.1 / §12）。
    fn handle_request(&mut self, request_id: u32, payload: &[u8]) {
        let (account, json) = match Message::decode_payload(KIND_REQUEST, payload) {
            Ok(Message::Request(request)) => (request.account, request.json),
            Ok(_) => {
                self.sender
                    .event(EVENT_UNSUPPORTED, "", "REQUEST 帧解出的不是 Request");
                return;
            }
            Err(error) => {
                self.sender
                    .event(EVENT_UNSUPPORTED, "", &format!("REQUEST 解码失败: {error}"));
                return;
            }
        };

        if !valid_account_id(&account) {
            self.sender.event(
                EVENT_INVALID_ACCOUNT,
                "",
                &format!("account 不合法: {account:?}"),
            );
            return;
        }

        // §12：不信任 payload，但必须做一次可解析性校验，否则错误会丢在 TDLib 日志里、丢掉 request_id 关联。
        let value: Value = match serde_json::from_slice(&json) {
            Ok(value) => value,
            Err(error) => {
                self.sender.event(
                    EVENT_UNSUPPORTED,
                    &account,
                    &format!("TDLib JSON 无法解析，帧已丢弃: {error}"),
                );
                return;
            }
        };

        let Some(client) = self
            .accounts
            .get(&account)
            .and_then(|acc| acc.client.as_ref())
        else {
            self.sender.event(
                EVENT_ACCOUNT_NOT_FOUND,
                &account,
                "REQUEST 指向未打开的账户，帧已丢弃",
            );
            return;
        };

        // 先登记 @extra → request_id，再发送：响应可能比这里的后续代码先到（另一个线程）。
        if let Some(key) = value
            .get("@extra")
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty())
        {
            let mut map = lock_map(&self.requests);
            if map.len() >= REQUEST_MAP_LIMIT {
                // 只影响 trace 关联，清空比无限增长安全（回包拿不到 id 时按 0 处理）。
                map.clear();
            }
            map.insert(key.to_string(), request_id);
        }

        if let Err(error) = client.send(&value) {
            self.sender.event(
                EVENT_ACCOUNT_OPEN_FAILED,
                &account,
                &format!("td_json_client_send 失败: {error}"),
            );
            return;
        }
        self.log.info(format!(
            "REQUEST account={account} request_id={request_id} 已转发"
        ));
    }

    fn handle_account_op(&mut self, payload: &[u8]) -> Option<i32> {
        let op = match Message::decode_payload(KIND_ACCOUNT_OP, payload) {
            Ok(Message::AccountOp(op)) => op,
            Ok(_) => {
                self.sender
                    .event(EVENT_UNSUPPORTED, "", "ACCOUNT_OP 帧解出的不是 AccountOp");
                return None;
            }
            Err(error) => {
                self.sender.event(
                    EVENT_UNSUPPORTED,
                    "",
                    &format!("ACCOUNT_OP 解码失败: {error}"),
                );
                return None;
            }
        };
        let AccountOp { op, account, dir } = op;

        match op {
            OP_OPEN => {
                self.op_open(account, &dir);
                None
            }
            OP_CLOSE => {
                self.op_close(account);
                None
            }
            OP_REINIT => {
                self.op_reinit(account, &dir);
                None
            }
            OP_SHUTDOWN_ALL => {
                self.log.info("收到 shutdown_all：关闭全部 client 后退出");
                self.shutdown_all("shutdown_all");
                self.sender.event(EVENT_OP_DONE, "", "shutdown_all 完成");
                Some(EXIT_OK)
            }
            OP_REMOVE => {
                self.op_remove(account, &dir);
                None
            }
            other => {
                self.sender.event(
                    EVENT_UNSUPPORTED,
                    &account,
                    &format!("未知 ACCOUNT_OP op={other}"),
                );
                None
            }
        }
    }

    /// open（02 §8 op 1）：幂等；已 open 且 dir 相同 → AlreadyOpen（成功语义），dir 不同 → AccountBusy。
    fn op_open(&mut self, id: String, dir: &str) {
        if !valid_account_id(&id) {
            self.sender.event(
                EVENT_INVALID_ACCOUNT,
                "",
                &format!("account 不合法: {id:?}"),
            );
            return;
        }
        let dir = match self.validate_dir(&id, dir) {
            Ok(dir) => dir,
            Err(error) => {
                self.sender.event(EVENT_INVALID_ACCOUNT, &id, &error);
                return;
            }
        };
        if let Some(existing) = self.accounts.get(&id) {
            if existing.dir == dir {
                self.sender
                    .event(EVENT_ALREADY_OPEN, &id, "账户已打开（幂等成功）");
            } else {
                self.sender.event(
                    EVENT_ACCOUNT_BUSY,
                    &id,
                    &format!("账户已用另一个目录打开: {}", existing.dir.display()),
                );
            }
            return;
        }

        match Account::open(&id, &dir, &self.sender, &self.log, self.requests.clone()) {
            Ok(account) => {
                self.accounts.insert(id.clone(), account);
                self.op_done(&id, "open");
            }
            Err(error) => self.sender.event(EVENT_ACCOUNT_OPEN_FAILED, &id, &error),
        }
    }

    /// close（02 §8 op 2）：未知账户不算失败。
    fn op_close(&mut self, id: String) {
        if !valid_account_id(&id) {
            self.sender.event(
                EVENT_INVALID_ACCOUNT,
                "",
                &format!("account 不合法: {id:?}"),
            );
            return;
        }
        match self.accounts.remove(&id) {
            Some(mut account) => {
                account.shutdown(&self.log);
                self.op_done(&id, "close");
            }
            None => self
                .sender
                .event(EVENT_ACCOUNT_NOT_FOUND, &id, "close 未知账户（不是失败）"),
        }
    }

    /// reinit（02 §8 op 3）：close → Drop → 删库（25×200ms）→ 重建。
    fn op_reinit(&mut self, id: String, dir: &str) {
        if !valid_account_id(&id) {
            self.sender.event(
                EVENT_INVALID_ACCOUNT,
                "",
                &format!("account 不合法: {id:?}"),
            );
            return;
        }
        let dir = match self.validate_dir(&id, dir) {
            Ok(dir) => dir,
            Err(error) => {
                self.sender.event(EVENT_INVALID_ACCOUNT, &id, &error);
                return;
            }
        };

        // 步骤 1–2：存在就 close + Drop（超时也继续第 3 步，不能卡死重登流程）。
        if let Some(mut existing) = self.accounts.remove(&id) {
            existing.shutdown(&self.log);
        }

        // 步骤 3：删 <dir>/TDLib。全部失败就中止、**不重建**——否则 TDLib 会从旧库恢复出同一个授权态。
        if let Err(error) = remove_tdlib_db(&dir) {
            self.sender.event(EVENT_REINIT_FAILED, &id, &error);
            return;
        }

        // 步骤 4：重建 client。步骤 5（setTdlibParameters + bootstrap）由 UI 用普通 REQUEST 驱动。
        match Account::open(&id, &dir, &self.sender, &self.log, self.requests.clone()) {
            Ok(account) => {
                self.accounts.insert(id.clone(), account);
                self.op_done(&id, "reinit");
            }
            Err(error) => self.sender.event(EVENT_ACCOUNT_OPEN_FAILED, &id, &error),
        }
    }

    /// remove（02 §8 op 5）：先按 close 全步骤销毁 client，再删账户目录。
    fn op_remove(&mut self, id: String, dir: &str) {
        if !valid_account_id(&id) {
            self.sender.event(
                EVENT_INVALID_ACCOUNT,
                "",
                &format!("account 不合法: {id:?}"),
            );
            return;
        }
        let dir = match self.validate_dir(&id, dir) {
            Ok(dir) => dir,
            Err(error) => {
                self.sender.event(EVENT_INVALID_ACCOUNT, &id, &error);
                return;
            }
        };

        // 文件句柄在 core：必须先销毁 client，否则目录删不干净（04 §7.2）。
        let known = match self.accounts.remove(&id) {
            Some(mut existing) => {
                existing.shutdown(&self.log);
                true
            }
            None => false,
        };

        // validate_dir 对已存在的目录做过 canonicalize + 前缀校验（02 §8 规则 4），这里直接删。
        match remove_dir_retrying(&dir) {
            Ok(()) => {
                if known {
                    self.op_done(&id, "remove");
                } else {
                    // 未知账户：UI 视为已删除（幂等成功），目录也已经清掉了。
                    self.sender.event(
                        EVENT_ACCOUNT_NOT_FOUND,
                        &id,
                        "remove 未知账户（目录已清理，按已删除处理）",
                    );
                }
            }
            Err(error) => self.sender.event(EVENT_REMOVE_FAILED, &id, &error),
        }
    }

    /// shutdown_all / 退出收尾：逐个 close 完整步骤。
    fn shutdown_all(&mut self, reason: &str) {
        let ids: Vec<String> = self.accounts.keys().cloned().collect();
        if !ids.is_empty() {
            self.log
                .info(format!("关闭 {} 个 client（{reason}）", ids.len()));
        }
        for id in ids {
            if let Some(mut account) = self.accounts.remove(&id) {
                account.shutdown(&self.log);
            }
        }
        self.accounts.clear();
    }

    fn op_done(&self, account: &str, op: &str) {
        self.sender
            .event(EVENT_OP_DONE, account, &format!("{op} 完成"));
    }

    /// dir 校验（02 §8）：绝对路径、不含 ..、规范化后位于 --data-dir 之下、
    /// 末级目录名是合法账户 id 且等于 account（防止 UI 传错把别的目录删掉）。
    fn validate_dir(&self, account: &str, dir: &str) -> Result<PathBuf, String> {
        let raw = Path::new(dir);
        if !raw.is_absolute() {
            return Err(format!("dir 必须是绝对路径: {dir}"));
        }
        if raw
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(format!("dir 不允许包含 .. : {dir}"));
        }
        let target = normalize_lexically(raw);
        let name = target
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| format!("dir 末级路径不是合法账户目录: {}", target.display()))?;
        if !valid_account_id(name) {
            return Err(format!("dir 末级目录名不是合法账户 id: {name}"));
        }
        if name != account {
            return Err(format!(
                "dir 末级目录名 {name} 与 account {account} 不一致，拒绝操作"
            ));
        }

        let root = std::fs::canonicalize(&self.data_dir).unwrap_or_else(|_| self.data_dir.clone());
        if target.exists() {
            // 存在就 canonicalize：符号链接逃逸会在这里被拆穿（02 §12「路径逃逸」）。
            let canonical = std::fs::canonicalize(&target)
                .map_err(|error| format!("dir 无法规范化: {}: {error}", target.display()))?;
            if !canonical.starts_with(&root) {
                return Err(format!(
                    "dir 规范化后不在数据目录之下: {} （data_dir={}）",
                    canonical.display(),
                    root.display()
                ));
            }
            if canonical.file_name().and_then(|name| name.to_str()) != Some(account) {
                return Err(format!(
                    "dir 规范化后的末级目录名与 account 不一致: {}",
                    canonical.display()
                ));
            }
            return Ok(canonical);
        }

        // 尚不存在的目录（首次 open）：按规范化后的父目录做前缀校验。
        let parent = target.parent().map(normalize_lexically).unwrap_or_default();
        let parent = std::fs::canonicalize(&parent).unwrap_or(parent);
        if !parent.starts_with(&root) {
            return Err(format!(
                "dir 不在数据目录之下: {} （data_dir={}）",
                target.display(),
                root.display()
            ));
        }
        Ok(target)
    }
}

// ---------------------------------------------------------------------------
// 文件系统工具
// ---------------------------------------------------------------------------

/// 词法规范化：只去掉 . 组件（.. 已在入口被拒绝）。
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        path.to_path_buf()
    } else {
        out
    }
}

/// 删 <dir>/TDLib，25 次 × 200ms（02 §8 步骤 3）。
fn remove_tdlib_db(account_dir: &Path) -> Result<(), String> {
    let db = account_dir.join("TDLib");
    if !db.exists() {
        return Ok(());
    }
    remove_dir_retrying(&db)
}

/// 带重试的目录删除：Windows 上杀毒 / 索引器会短暂占住句柄。
fn remove_dir_retrying(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        return Ok(());
    }
    let mut last_error = String::new();
    for attempt in 0..DELETE_ATTEMPTS {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return Ok(()),
            Err(error) => {
                last_error = error.to_string();
                if attempt + 1 < DELETE_ATTEMPTS {
                    std::thread::sleep(DELETE_BACKOFF);
                }
            }
        }
    }
    Err(format!(
        "删除目录失败（{DELETE_ATTEMPTS} 次重试后放弃）{}: {last_error}",
        dir.display()
    ))
}

/// 有预算地 join 线程：超时即脱离（tdjson 接收线程已由 TdLib::Drop join 过，这里只是转发线程）。
fn join_with_budget(handle: JoinHandle<()>, budget: Duration) -> bool {
    let deadline = Instant::now() + budget;
    while Instant::now() < deadline {
        if handle.is_finished() {
            let _ = handle.join();
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}
