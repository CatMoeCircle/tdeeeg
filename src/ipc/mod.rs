//! UI 侧 IPC 客户端：双进程模式下 UI 进程与 tdeeeg-core 之间的唯一控制面。
//!
//! 设计出处：docs/multiprocess/02-ipc-protocol.md（§2 传输与时序、§3 握手、§5 消息表、§8 账户状态机）
//! 与 docs/multiprocess/04-lifecycle-supervision.md（§2 spawn 参数、§5 重启退避）。
//!
//! 本模块只做「传输 + 路由」，不做业务：
//! - 进程级单例 CoreConnection：bind 监听 → spawn core → accept → 收 HELLO → 回 HELLO_ACK → reader / 心跳；
//! - 每账户句柄 CoreClient：一个 account 字符串 + 一条 mpsc::Receiver<Value>；
//! - TdClient：UI 侧统一入口，双进程（Remote）与单进程（Local / tdlib::TdLib）二选一。
//!
//! 连接方向（02 §2.3）：**UI 先 bind 监听**，core 被 spawn 后 connect 过来；UI 先收 HELLO（core→UI），
//! 校验 protocol / abi / role / build_id / nonce / data_dir / app_dir 后回 HELLO_ACK（UI→core）。
//! 方向不能反：core 是「被启动的一端」，端点名字由 UI 权威决定（名字经 --ipc 传给 core，
//! 实例号 nonce 不单独传，core 从端点名反解后回显，02 §3.1）。
//!
//! 字节格式全部来自 P0 crate crates/tdeeeg-ipc（Frame 12 字节头、Message 的 payload 编解码），
//! 本模块不重复实现线格式，只负责「谁的帧、给哪个账户、什么时候判死」。
//!
//! 重连分两层：心跳超时 / 读线程 EOF 只把连接标记 dead 并让所有账户通道 EOF；对方被判定
//! 死亡后 `CoreConnection::shared()` 会原地重建连接（spawn + 握手），重开账户与重发
//! bootstrap 由上层 App（runtime.rs 的 tick_core_recovery，后台线程执行）负责，退避、
//! 5 分钟窗口与 toast 仍在上层（04 §5）。账户的 close 也不由 Drop 触发
//! （02 §8）：CoreClient 只是句柄，账户生命周期由 App 显式调用 close_account 控制。

pub mod shm;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tdeeeg_ipc::local;
use tdeeeg_ipc::message::{
    self, AccountOp, Event, Hello, HelloAck, Request, Response, Role, Shutdown, Update,
    PROTOCOL_VERSION,
};
use tdeeeg_ipc::{Frame, Message, TransportHandle};

// ---------------------------------------------------------------------------
// 协议常量（帧头 kind 见 tdeeeg_ipc::message，这里只列本模块用到的）
// ---------------------------------------------------------------------------

/// 共享内存 ABI 版本（02 §3.1 Hello.abi；当前不启用数据面，但握手仍要协商）。
const ABI_VERSION: u16 = 1;

/// ACCOUNT_OP.op：打开账户（02 §8）。
const OP_OPEN: u8 = 1;
/// ACCOUNT_OP.op：关闭账户。
const OP_CLOSE: u8 = 2;
/// ACCOUNT_OP.op：清库重建账户。
const OP_REINIT: u8 = 3;
/// ACCOUNT_OP.op：销毁账户并删除目录。
const OP_REMOVE: u8 = 5;

/// EVENT code：重复 open（幂等成功，02 §10）。
const EVENT_ALREADY_OPEN: u16 = 0x0005;
/// EVENT code：ACCOUNT_OP 成功完成（core 侧 EVENT_OP_DONE）。
///
/// 02 §5 的 EVENT 只定义了错误码表，成功路径由实现补了 0x0010；UI 必须把它
/// 当成功处理，否则每次 open 都会被误判成「core 拒绝打开账户」。
const EVENT_OP_DONE: u16 = 0x0010;

// ---------------------------------------------------------------------------
// 时序常量（02 §2.3、§5；04 §1.2、§8.1）
// ---------------------------------------------------------------------------

/// accept 上限：core 要先加载 tdjson 再连回来（02 §2.3 第 5 步）。
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(10);
/// accept 之后等 HELLO 并完成握手的上限（02 §2.3 第 7 步；超时杀 core）。
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
/// 读线程的轮询粒度：Transport::recv_timeout 的阻塞上限，超时后回到循环检查连接状态
/// （这样 shutdown 时读线程能在 250ms 内自己退出，不需要强杀）。
const READER_POLL: Duration = Duration::from_millis(250);
/// 心跳间隔：PING 每 2s 一发（02 §5 补充约定）。
const PING_INTERVAL: Duration = Duration::from_secs(2);
/// 无 PONG 判死阈值（02 §5 补充约定）。
const PONG_TIMEOUT: Duration = Duration::from_secs(10);
/// 优雅退出：发 SHUTDOWN 后等子进程退出的上限，超时强杀（04 §8.1 第 5 步）。
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);
/// 控制帧（ACCOUNT_OP / SHUTDOWN / PING）等写队列腾位置的上限。
/// 写队列按 1024 帧预算（02 §9），只有 core 完全不读才会走到这里。
const CONTROL_ENQUEUE_TIMEOUT: Duration = Duration::from_secs(2);
/// open_account 等 core 回 EVENT 的上限：core 内是 TdLib::start 等价路径，
/// 要加载动态库 + 建 TDLib 数据库，04 §1.2 给单账户的预算是 15s。
const OPEN_REPLY_TIMEOUT: Duration = Duration::from_secs(15);
/// 写队列上限：与 tdlib::queue 的 PENDING_LIMIT = 1024 同量级（02 §9）。
const WRITE_QUEUE_LIMIT: usize = 1024;
/// 握手后本实例的段代号（02 §3.2：当前只有一次连接，段代号恒为 1）。
const EPOCH: u32 = 1;

/// Windows 子进程不弹控制台窗口。
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ---------------------------------------------------------------------------
// TdClient：UI 侧统一句柄
// ---------------------------------------------------------------------------

/// UI 侧统一的 TDLib 句柄：双进程走 CoreClient，单进程走 crate::tdlib::TdLib。
///
/// 方法形状刻意与 TdLib 对齐（start / send / id / trace_snapshot），
/// 这样 app.rs 的 tdlib 字段换成 Option<TdClient> 时调用点形状不变。
pub enum TdClient {
    /// 单进程：UI 进程内直接加载 tdjson。
    Local(crate::tdlib::TdLib),
    /// 双进程：core 进程内的 client，这里只是每账户句柄。
    #[cfg(feature = "dual-process")]
    Remote(CoreClient),
}

impl TdClient {
    /// 打开一个账户的 TDLib 句柄。
    ///
    /// 双进程开启且没有被 --in-process 强制回退时走 Remote（启动 / 复用 core + open_account）；
    /// 否则走 Local（TdLib::start，行为与今天完全一致）。
    pub fn start(dir: &Path, account_id: &str) -> Result<(Self, Receiver<Value>), String> {
        #[cfg(feature = "dual-process")]
        if !forced_in_process() {
            // 05 §6 / 01 §8：缺 core 二进制时自动回退同进程并提示一次；其它连接错误仍然上报。
            let connection = match CoreConnection::shared() {
                Ok(connection) => Some(connection),
                Err(error) if missing_core_binary(&error) => {
                    notify_fallback(&error);
                    None
                }
                Err(error) => return Err(error),
            };
            if let Some(connection) = connection {
                match connection.open_account(account_id, dir) {
                    Ok(updates) => {
                        return Ok((
                            Self::Remote(CoreClient::new(connection, account_id)),
                            updates,
                        ));
                    }
                    Err(error) if missing_core_binary(&error) => notify_fallback(&error),
                    Err(error) => return Err(error),
                }
            }
        }
        let _ = account_id;
        let (client, updates) = crate::tdlib::TdLib::start(dir)?;
        Ok((Self::Local(client), updates))
    }

    /// 发送一个 TDLib 请求（@extra 由调用方决定是否带）。
    pub fn send(&self, request: &Value) -> Result<(), String> {
        match self {
            Self::Local(client) => client.send(request),
            #[cfg(feature = "dual-process")]
            Self::Remote(client) => client.send(request),
        }
    }

    /// 仅用于日志 / 验收的稳定标识。
    pub fn id(&self) -> usize {
        match self {
            Self::Local(client) => client.id(),
            #[cfg(feature = "dual-process")]
            Self::Remote(client) => client.id(),
        }
    }

    /// 当前连接的脱敏诊断快照。
    pub fn trace_snapshot(&self) -> Value {
        match self {
            Self::Local(client) => client.trace_snapshot(),
            #[cfg(feature = "dual-process")]
            Self::Remote(client) => client.trace_snapshot(),
        }
    }
}

impl Drop for TdClient {
    fn drop(&mut self) {
        // Local：TdLib 自己的 Drop 先停接收线程再 destroy，这里不插手。
        // Remote：只释放句柄，不发 close（02 §8：账户生命周期由 App 显式控制）。
    }
}

/// 判断错误是否属于「本机没有 core 可执行文件」——只有这种情况允许静默回退。
fn missing_core_binary(error: &str) -> bool {
    error.starts_with("未找到 core 可执行文件")
}

/// 「缺 core 回退」提示只弹一次 toast（后续只留 stderr，避免每次重连都刷屏）。
static FIRST_FALLBACK: AtomicBool = AtomicBool::new(false);

/// 回退同进程时提示一次（toast + stderr；不改变任何设置）。
fn notify_fallback(error: &str) {
    eprintln!("[ipc] {error}；已回退为同进程模式");
    if !FIRST_FALLBACK.swap(true, Ordering::SeqCst) {
        crate::ui::components::toast::warning("未找到 core 进程，已回退为同进程模式");
    }
}

/// --in-process 强制回退：命令行里出现该开关时，即使开了双进程也走进程内 TDLib。
///
/// 这是 01 §8「core 起不来时以同进程模式重启」的逃生口，也是排障时对比两种模式的最短路径。
pub fn forced_in_process() -> bool {
    std::env::args().any(|arg| arg == "--in-process")
}

// ---------------------------------------------------------------------------
// CoreClient：每账户句柄
// ---------------------------------------------------------------------------

/// 双进程模式下单个账户的句柄：Arc<CoreConnection> + account 字符串。
///
/// 与 TdLib 一样是「句柄」而不是「账户」本身：Drop 不关账户（02 §8），
/// 账户的 open / close / reinit / remove 全部由 App 通过 CoreConnection 显式驱动。
pub struct CoreClient {
    /// 进程级连接单例；心跳判死后 is_alive 返回 false，上层据此走重启状态机。
    connection: Arc<CoreConnection>,
    /// 账户 id（纯 ASCII 数字，与 accounts::valid_account_id 同一规则）。
    account: String,
}

impl CoreClient {
    fn new(connection: Arc<CoreConnection>, account: &str) -> Self {
        Self {
            connection,
            account: account.to_string(),
        }
    }

    /// 发送一个业务请求：account 路由正确性由这里保证（02 §6.1）。
    pub fn send(&self, request: &Value) -> Result<(), String> {
        self.connection.send_request(&self.account, request)
    }

    /// 稳定 id：远端账户没有进程内指针，用 account 的稳定哈希（与 TdLib::id 一样只用于日志）。
    pub fn id(&self) -> usize {
        stable_hash(self.account.as_bytes())
    }

    /// 脱敏诊断快照：模式 + 账户 + 连接状态。
    pub fn trace_snapshot(&self) -> Value {
        let mut snapshot = self.connection.trace_snapshot();
        if let Some(object) = snapshot.as_object_mut() {
            object.insert("mode".to_string(), json!("remote"));
            object.insert("account".to_string(), json!(self.account));
            object.insert("client_id".to_string(), json!(self.id()));
        }
        snapshot
    }

    /// 连接是否还活着（心跳 10s 无 PONG 或读线程 EOF 即 false）。
    pub fn is_alive(&self) -> bool {
        self.connection.is_alive()
    }

    /// 账户 id（UI 侧路由键，与 inactive_tdlib 同键空间）。
    pub fn account(&self) -> &str {
        &self.account
    }

    /// 显式关闭该账户（02 §8 op=2）：只发命令 + 注销通道；
    /// 等 authorizationStateClosed 属于 UI 侧 close_active_runtime 的职责（runtime.rs 的 5s deadline）。
    pub fn close_account(&self) -> Result<(), String> {
        self.connection.close_account(&self.account)
    }

    /// 清库重建该账户（02 §8 op=3），返回新的 update 接收端。
    pub fn reinit_account(&self, dir: &Path) -> Result<Receiver<Value>, String> {
        self.connection.reinit_account(&self.account, dir)
    }

    /// 销毁该账户并删除目录（02 §8 op=5）。
    ///
    /// 必须带账户绝对路径：core 的 op=5 会先校验目录再删（dir 为空会被直接拒掉）。
    pub fn remove_account(&self, dir: &Path) -> Result<(), String> {
        self.connection.remove_account(&self.account, dir)
    }
}

/// account 的稳定哈希：FNV-1a 64 位（不引额外依赖，跨进程 / 跨启动稳定）。
fn stable_hash(bytes: &[u8]) -> usize {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (hash ^ (hash >> 32)) as usize
}

// ---------------------------------------------------------------------------
// 写队列（单写者线程；背压只用阻塞表达，02 §4 第 4 条 / §9）
// ---------------------------------------------------------------------------

/// writer 线程的收件箱：只有它调 Transport::send，帧不会交错。
struct WriterQueue {
    queue: Mutex<VecDeque<Frame>>,
    wakeup: Condvar,
    closed: AtomicBool,
}

impl WriterQueue {
    fn new() -> Self {
        Self {
            queue: Mutex::new(VecDeque::new()),
            wakeup: Condvar::new(),
            closed: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<Frame>> {
        match self.queue.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// 入队一帧；队列已满 / 已关闭时立即返回错误，由调用方决定重试还是报错。
    fn try_push(&self, frame: &Frame) -> Result<(), String> {
        if self.closed.load(Ordering::Relaxed) {
            return Err("IPC 写队列已关闭".to_string());
        }
        let mut queue = self.lock();
        if queue.len() >= WRITE_QUEUE_LIMIT {
            return Err("IPC 写队列已满".to_string());
        }
        queue.push_back(frame.clone());
        drop(queue);
        self.wakeup.notify_all();
        Ok(())
    }

    /// 控制帧入队：队列满时按 5ms 粒度重试到 timeout（控制面消息不丢）。
    fn push_blocking(&self, frame: Frame, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.try_push(&frame) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    if Instant::now() >= deadline || self.closed.load(Ordering::Relaxed) {
                        return Err(format!("IPC 控制帧入队失败: {error}"));
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// writer 线程取下一帧；None = 队列已关闭且已排空。
    fn take(&self) -> Option<Frame> {
        let mut queue = self.lock();
        loop {
            if let Some(frame) = queue.pop_front() {
                return Some(frame);
            }
            if self.closed.load(Ordering::Relaxed) {
                return None;
            }
            queue = match self.wakeup.wait(queue) {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }

    /// 关闭队列并唤醒 writer 线程。
    fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        self.wakeup.notify_all();
    }
}

// ---------------------------------------------------------------------------
// 连接状态
// ---------------------------------------------------------------------------

/// 心跳 / 读线程 / 上层共用的连接状态。
struct ConnectionState {
    /// 是否还活着；心跳超时或读线程 EOF 置 false。
    alive: AtomicBool,
    /// 最后一次收到 PONG 的时刻（心跳判定用）。
    last_pong: Mutex<Instant>,
    /// 当前段 / 实例代号（02 §3.2 HELLO_ACK.epoch）。
    epoch: Mutex<u32>,
}

impl ConnectionState {
    fn new() -> Self {
        Self {
            alive: AtomicBool::new(true),
            last_pong: Mutex::new(Instant::now()),
            epoch: Mutex::new(0),
        }
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn mark_dead(&self, reason: &str) {
        if self.alive.swap(false, Ordering::SeqCst) {
            eprintln!("[ipc] 连接已判死: {reason}");
        }
    }

    fn touch_pong(&self) {
        let mut last = match self.last_pong.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *last = Instant::now();
    }

    fn pong_idle(&self) -> Duration {
        match self.last_pong.lock() {
            Ok(last) => last.elapsed(),
            Err(poisoned) => poisoned.into_inner().elapsed(),
        }
    }

    fn epoch(&self) -> u32 {
        match self.epoch.lock() {
            Ok(epoch) => *epoch,
            Err(poisoned) => *poisoned.into_inner(),
        }
    }

    fn set_epoch(&self, epoch: u32) {
        match self.epoch.lock() {
            Ok(mut slot) => *slot = epoch,
            Err(poisoned) => *poisoned.into_inner() = epoch,
        }
    }
}

/// open_account 等 core 的 EVENT 时用的上报槽。
struct OpenWaiter {
    result: Mutex<Option<Result<(), String>>>,
    done: Condvar,
}

impl OpenWaiter {
    fn new() -> Self {
        Self {
            result: Mutex::new(None),
            done: Condvar::new(),
        }
    }

    fn resolve(&self, outcome: Result<(), String>) {
        let mut slot = match self.result.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if slot.is_none() {
            *slot = Some(outcome);
        }
        drop(slot);
        self.done.notify_all();
    }

    /// 等结果；None = 超时（core 一直没回 EVENT）。
    fn wait(&self, timeout: Duration) -> Option<Result<(), String>> {
        let deadline = Instant::now() + timeout;
        let mut slot = match self.result.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        loop {
            if let Some(outcome) = slot.as_ref() {
                return Some(match outcome {
                    Ok(()) => Ok(()),
                    Err(reason) => Err(reason.clone()),
                });
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let wait_for = deadline.saturating_duration_since(now);
            slot = match self.done.wait_timeout(slot, wait_for) {
                Ok((guard, _)) => guard,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
    }
}

// ---------------------------------------------------------------------------
// 握手（02 §3）
// ---------------------------------------------------------------------------

/// HELLO_ACK（02 §3.2）：UI → core，被拒时带 reason（core 收到后 exit 3）。
fn hello_ack(accepted: bool, reason: &str, epoch: u32) -> HelloAck {
    HelloAck {
        accepted,
        reason: reason.to_string(),
        build_id: build_id(),
        pid: std::process::id(),
        epoch,
    }
}

/// 校验 HELLO（02 §3.4 拒绝条件表）；失败时返回给 core 的人类可读理由。
fn verify_hello(hello: &Hello, nonce: u64, data_dir: &Path, app_dir: &Path) -> Result<(), String> {
    if hello.protocol != PROTOCOL_VERSION {
        return Err(format!(
            "协议版本不符: core={} ui={PROTOCOL_VERSION}",
            hello.protocol
        ));
    }
    if hello.abi != ABI_VERSION {
        return Err(format!("ABI 版本不符: core={} ui={ABI_VERSION}", hello.abi));
    }
    if hello.role != Role::Core {
        return Err(format!("对端 role={:?} 不是 Core", hello.role));
    }
    let expected_build = build_id();
    if hello.build_id != expected_build {
        return Err(format!(
            "构建标识不符: core={} ui={expected_build}（疑似旧 core 残留或更新装了一半）",
            hello.build_id
        ));
    }
    if hello.nonce != nonce {
        return Err(format!(
            "nonce 不符: core={} ui={nonce}（疑似残留 core）",
            hello.nonce
        ));
    }
    let data_text = trim_separators(&data_dir.to_string_lossy());
    if trim_separators(&hello.data_dir) != data_text {
        return Err(format!(
            "data_dir 不符: core={} ui={data_text}",
            hello.data_dir
        ));
    }
    let app_text = trim_separators(&app_dir.to_string_lossy());
    if trim_separators(&hello.app_dir) != app_text {
        return Err(format!(
            "app_dir 不符: core={} ui={app_text}",
            hello.app_dir
        ));
    }
    Ok(())
}

/// 比较路径字符串时抹平末尾分隔符差异（Windows 反斜杠 / Unix 斜杠）。
fn trim_separators(text: &str) -> String {
    text.trim_end_matches(['/', '\\']).to_string()
}

/// 构建标识：版本号 + 编译 profile（02 §3.3）。
///
/// 仓库的 build.rs 只注入 API 凭据与 Windows 资源，没有 git hash 注入，所以这里不臆造 hash，
/// 只用能保证两端一致的两项；真要有 git hash，由 build.rs 统一注入后再拼进来。
fn build_id() -> String {
    format!("{}+{}", env!("CARGO_PKG_VERSION"), build_profile())
}

/// 编译 profile：debug_assertions 只区分 debug / release 两类构建。
fn build_profile() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    }
}

// ---------------------------------------------------------------------------
// CoreConnection：进程级单例
// ---------------------------------------------------------------------------

/// 进程级重连计数（诊断用）：每次因为旧连接判死而原地重建时 +1，进程内累计。
/// core 被杀一次就 +1，是 core 自动恢复最直接的验收信号。
static RECONNECT_COUNT: AtomicU32 = AtomicU32::new(0);

/// 进程级连接槽：None = 还没连过；Some = 当前连接（判死后由 `shared` 原地替换）。
///
/// 原实现是 `OnceLock<Arc<CoreConnection>>`：core 一死只能返回 Err「等待上层重启」，
/// 没有任何恢复路径。改成可替换的槽位后，`shared()` 自己就能重建连接（spawn + 握手），
/// 上层（App）只负责重新 open_account / 重发 bootstrap。
static SHARED: Mutex<Option<Arc<CoreConnection>>> = Mutex::new(None);

/// 取连接槽（锁中毒时按未中毒处理：槽里只有一个 Arc，不会留下半写状态）。
fn shared_slot() -> std::sync::MutexGuard<'static, Option<Arc<CoreConnection>>> {
    match SHARED.lock() {
        Ok(slot) => slot,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// 当前连接的诊断行（还没连过时为 None），供恢复日志与排障使用。
pub fn shared_status_line() -> Option<String> {
    // 初始化 / 重建连接时会在锁内做 spawn + accept + 握手（04 §1.2，最坏约 12s）。
    // 这个函数只做诊断（设置页开发者选项也会调用），必须 try_lock：等锁会把 UI 线程
    // 一起卡住，形成同步阻塞。
    match SHARED.try_lock() {
        Ok(slot) => slot.as_ref().map(|connection| connection.status_line()),
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned
            .into_inner()
            .as_ref()
            .map(|connection| connection.status_line()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

/// 进程级重连次数（诊断用；跨连接累计，首次连接不算）。
pub fn shared_reconnect_count() -> u32 {
    RECONNECT_COUNT.load(Ordering::Relaxed)
}

/// 进程级 IPC 连接单例（可重建的 `Mutex<Option<Arc<CoreConnection>>>`）。
///
/// 一个 UI 进程只连一个 core（01 §3）：所有账户共用同一条控制面，靠 HashMap<account, Sender>
/// 分发（02 §6.3）。连接判死后 `shared` 会在锁内重建并换槽；重建失败时槽位留空，
/// 下一次调用会重新尝试（重试次数由上层收敛，04 §5）。
pub struct CoreConnection {
    /// 数据目录（open_account 校验 dir 落在它之下，02 §8）。
    data_dir: PathBuf,
    /// 主程序目录（--app-dir，同时也是 core 的 cwd，04 §2.3）。
    app_dir: PathBuf,
    /// 端点名；Windows 是命名管道名，Unix 是 socket 文件路径。
    ipc_name: String,
    /// 实例号：编进端点名，并在 HELLO.nonce 里回显校验（02 §2.2）。
    nonce: u64,
    /// 写队列（单写者线程的唯一入口）。
    outbox: Arc<WriterQueue>,
    /// 连接状态（存活 / 心跳 / epoch）。
    state: Arc<ConnectionState>,
    /// 读线程分发的账户表：account → 该账户的 update 通道。
    routes: Arc<Mutex<HashMap<String, Sender<Value>>>>,
    /// open_account 的等待槽：account → 等 EVENT 的上报位。
    open_waiters: Arc<Mutex<HashMap<String, Arc<OpenWaiter>>>>,
    /// 已打开账户账本：account → 账户目录（open / reinit 成功写入，close / remove 移除）。
    ///
    /// 只做 UI 侧簿记：新连接是空表，App 重新 `TdClient::start` 每个账户时填回来；
    /// 判死后路由表会被读线程清空，账本仍能回答「死之前开着哪些账户」。
    open_accounts: Mutex<HashMap<String, PathBuf>>,
    /// core 子进程句柄（shutdown 用它等退出 / 强杀）。
    child: Mutex<Option<Child>>,
    /// core 的 pid（HELLO.pid；日志与强杀用）。
    pid: Mutex<Option<u32>>,
    /// 已起的后台线程：写线程、心跳线程（读线程刻意不 join，见 shutdown 注释）。
    workers: Mutex<Vec<std::thread::JoinHandle<()>>>,
}

impl CoreConnection {
    /// 取进程级连接；首次调用会 spawn core 并完成握手，旧连接判死时**原地重建**。
    ///
    /// core 被杀后的路径：心跳 / 读线程把连接标记 dead → 本函数发现
    /// `!is_alive()` → spawn 新 core + 握手 → 换槽返回新连接。重开账户与重发 bootstrap
    /// 由 App 的 `tick_core_recovery`（app/runtime.rs）在后台线程接着做，本函数不碰业务状态。
    ///
    /// 锁粒度：整个初始化（spawn + accept + 握手，最坏约 12s）持锁，只允许别的调用方阻塞
    /// 等待；**不允许递归**——初始化路径（connect → spawn_core → handshake）不得回调
    /// `shared()`，否则会自锁。
    pub fn shared() -> Result<Arc<Self>, String> {
        let mut slot = shared_slot();
        if let Some(connection) = slot.as_ref() {
            if connection.is_alive() {
                return Ok(Arc::clone(connection));
            }
            eprintln!(
                "[ipc] 旧连接已判死（{}），开始重建进程级连接",
                connection.status_line()
            );
        }
        let replacing = slot.is_some();
        // 旧连接先摘出并在锁内收尾：Drop 会 reap 已经退出的 core 子进程，并在 Unix 上
        // 清掉 <data_dir>/run/core.sock——必须排在 bind 新端点之前，否则旧连接的清理会
        // 删掉新 listener 刚建好的 socket 文件（Unix 上两次连接共用同一个端点路径）。
        let stale = slot.take();
        drop(stale);
        // connect 失败时槽位留空，下一次调用重新 spawn（次数由 App 收敛，不在这里重试）。
        let connection = Arc::new(Self::connect()?);
        *slot = Some(Arc::clone(&connection));
        drop(slot);
        if replacing {
            let count = RECONNECT_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
            eprintln!(
                "[ipc] core 重连成功（第 {count} 次），{}",
                connection.status_line()
            );
        } else {
            eprintln!("[ipc] {}", connection.status_line());
        }
        Ok(connection)
    }

    /// 建立连接：解析路径 → bind 监听 → spawn core → accept → 握手 → 起线程。
    fn connect() -> Result<Self, String> {
        let data_dir = crate::paths::resolve_data_dir();
        let app_dir = crate::paths::exe_dir();
        let nonce = instance_nonce();
        let ipc_name = endpoint_name(&data_dir, nonce)?;

        std::fs::create_dir_all(&data_dir)
            .map_err(|error| format!("创建数据目录 {} 失败: {error}", data_dir.display()))?;

        // 02 §2.3 第 2 步：UI 先 bind；名字由 UI 权威决定，core 只是连进来。
        let listener = Arc::new(
            local::bind(&ipc_name).map_err(|error| format!("IPC 监听 {ipc_name} 失败: {error}"))?,
        );

        // 第 3 步：spawn core（失败时给出「改用 --in-process」的提示）。
        let child = spawn_core(&ipc_name, &data_dir, &app_dir)?;
        let child_slot = Arc::new(Mutex::new(Some(child)));

        // 第 5 步：accept 有 10s 上限。LocalListener::accept 是阻塞调用（IPC crate 没有超时版），
        // 所以放到接受方线程里做，主线程用 recv_timeout 施加预算。
        let (accept_tx, accept_rx) = channel::<Result<TransportHandle, String>>();
        let accept_listener = Arc::clone(&listener);
        let accept_thread = std::thread::Builder::new()
            .name("ipc-accept".to_string())
            .spawn(move || {
                let outcome = match accept_listener.accept() {
                    Ok(handle) => Ok(Arc::new(handle) as TransportHandle),
                    Err(error) => Err(format!("接受 core 连接失败: {error}")),
                };
                let _ = accept_tx.send(outcome);
            });
        if let Err(error) = accept_thread {
            kill_slot(&child_slot);
            return Err(format!("启动 accept 线程失败: {error}"));
        }
        let transport = match accept_rx.recv_timeout(ACCEPT_TIMEOUT) {
            Ok(Ok(transport)) => transport,
            Ok(Err(error)) => {
                kill_slot(&child_slot);
                return Err(error);
            }
            Err(RecvTimeoutError::Timeout) => {
                kill_slot(&child_slot);
                return Err(format!("等待 core 连入超时（上限 {ACCEPT_TIMEOUT:?}）"));
            }
            Err(RecvTimeoutError::Disconnected) => {
                kill_slot(&child_slot);
                return Err("accept 线程意外退出".to_string());
            }
        };

        // 第 6/7/8 步：收 HELLO → 校验 → 回 HELLO_ACK（2s 预算，02 §3.2）。
        // 握手放在主线程：此时写线程还没起，「只有 writer 写」的规则不被破坏。
        // nonce 期望值从端点名反解（core 只回显它能从 --ipc 解析到的那个值，02 §3.1）。
        let expected_nonce = nonce_from_endpoint(&ipc_name);
        let epoch = match handshake(&transport, expected_nonce, &data_dir, &app_dir) {
            Ok(epoch) => epoch,
            Err(reason) => {
                kill_slot(&child_slot);
                return Err(format!("与 core 握手失败: {reason}"));
            }
        };
        let state = Arc::new(ConnectionState::new());
        state.set_epoch(epoch);
        let outbox = Arc::new(WriterQueue::new());
        let routes: Arc<Mutex<HashMap<String, Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let open_waiters: Arc<Mutex<HashMap<String, Arc<OpenWaiter>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        let mut workers = spawn_writer_and_heartbeat(
            Arc::clone(&transport),
            Arc::clone(&outbox),
            Arc::clone(&state),
        );
        if let Some(reader) = spawn_reader(
            Arc::clone(&transport),
            Arc::clone(&outbox),
            Arc::clone(&state),
            Arc::clone(&routes),
            Arc::clone(&open_waiters),
        ) {
            workers.push(reader);
        }
        let core_pid = {
            let slot = match child_slot.lock() {
                Ok(slot) => slot,
                Err(poisoned) => poisoned.into_inner(),
            };
            slot.as_ref().map(Child::id)
        };
        // 先单独取出 Child：临时 MutexGuard 若留在结构体字面量里，会活得比 child_slot 更久（借用检查）。
        let child = match child_slot.lock() {
            Ok(mut slot) => slot.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };

        Ok(Self {
            data_dir,
            app_dir,
            ipc_name,
            nonce,
            outbox,
            state,
            routes,
            open_waiters,
            open_accounts: Mutex::new(HashMap::new()),
            child: Mutex::new(child),
            pid: Mutex::new(core_pid),
            workers: Mutex::new(workers),
        })
    }

    /// 连接是否还活着（心跳超时 / 读线程 EOF 之后为 false）。
    pub fn is_alive(&self) -> bool {
        self.state.is_alive()
    }

    /// 当前段 / 实例代号（02 §3.2）。
    pub fn epoch(&self) -> u32 {
        self.state.epoch()
    }

    /// core 的 pid（HELLO.pid；诊断用；还没拿到时为 0）。
    pub fn pid(&self) -> u32 {
        let slot = match self.pid.lock() {
            Ok(slot) => slot,
            Err(poisoned) => poisoned.into_inner(),
        };
        (*slot).unwrap_or(0)
    }

    /// 最后一次 PONG 距今的毫秒数（心跳阈值见 PONG_TIMEOUT）。
    fn pong_age_ms(&self) -> u64 {
        u64::try_from(self.state.pong_idle().as_millis()).unwrap_or(u64::MAX)
    }

    /// 一行诊断（验收 / 日志用）：`core pid=.. epoch=.. alive=.. last_pong_ms=.. accounts=..`。
    ///
    /// `accounts` 取 open_accounts 账本，不是路由表条目数：判死后读线程会清空路由表，
    /// 账本才保留「死之前开着哪些账户」。
    pub fn status_line(&self) -> String {
        format!(
            "core pid={} epoch={} alive={} last_pong_ms={} accounts={}",
            self.pid(),
            self.epoch(),
            self.is_alive(),
            self.pong_age_ms(),
            self.open_accounts().len()
        )
    }

    /// 进程级重连次数（诊断用；跨连接累计，首次连接不算）。
    pub fn reconnect_count(&self) -> u32 {
        RECONNECT_COUNT.load(Ordering::Relaxed)
    }

    /// 已打开账户的 (account, 目录) 快照，按 account 排序。
    pub fn open_accounts(&self) -> Vec<(String, PathBuf)> {
        open_accounts_snapshot(&self.open_accounts)
    }

    /// 当前已注册的账户 id（诊断快照用）。
    pub fn account_ids(&self) -> Vec<String> {
        let routes = match self.routes.lock() {
            Ok(routes) => routes,
            Err(poisoned) => poisoned.into_inner(),
        };
        let mut ids: Vec<String> = routes.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// 连接级诊断快照（CoreClient::trace_snapshot 在它上面补账户字段）。
    pub fn trace_snapshot(&self) -> Value {
        json!({
            "mode": "remote",
            "alive": self.is_alive(),
            "epoch": self.epoch(),
            "pid": self.pid(),
            "ipc": self.ipc_name,
            "nonce": self.nonce,
            "data_dir": self.data_dir.to_string_lossy(),
            "app_dir": self.app_dir.to_string_lossy(),
            "accounts": self.account_ids(),
        })
    }

    /// 打开账户并拿到 update 通道（02 §8 op=1）。
    ///
    /// 幂等：已打开过就直接换新通道、不再发 ACCOUNT_OP（重复 open 被 core 判 AlreadyOpen 也等同成功）。
    pub fn open_account(&self, account: &str, dir: &Path) -> Result<Receiver<Value>, String> {
        if !self.is_alive() {
            return Err("IPC 连接已失效，无法打开账户".to_string());
        }
        if !crate::accounts::valid_account_id(account) {
            return Err(format!("账户 id 非法: {account}"));
        }
        validate_account_dir(dir, &self.data_dir, account)?;
        let dir_text = dir.to_string_lossy().into_owned();

        let (tx, rx) = channel::<Value>();
        let already_registered = {
            let mut routes = match self.routes.lock() {
                Ok(routes) => routes,
                Err(poisoned) => poisoned.into_inner(),
            };
            routes.insert(account.to_string(), tx).is_some()
        };
        // 账本先记上：账户在本连接上就是「已打开」；下面任何失败分支都会再摘掉。
        remember_open_account(&self.open_accounts, account, dir);
        if already_registered {
            // 已注册 = core 侧账户本来就开着，直接复用，不再发 ACCOUNT_OP。
            return Ok(rx);
        }

        let waiter = Arc::new(OpenWaiter::new());
        if let Ok(mut waiters) = self.open_waiters.lock() {
            waiters.insert(account.to_string(), Arc::clone(&waiter));
        }
        let frame = account_op_frame(OP_OPEN, account, &dir_text)?;
        if let Err(error) = self.outbox.push_blocking(frame, CONTROL_ENQUEUE_TIMEOUT) {
            forget_waiter(&self.open_waiters, account);
            forget_open_account(&self.open_accounts, account);
            return Err(error);
        }
        match waiter.wait(OPEN_REPLY_TIMEOUT) {
            Some(Ok(())) => Ok(rx),
            Some(Err(reason)) => {
                forget_waiter(&self.open_waiters, account);
                forget_open_account(&self.open_accounts, account);
                if let Ok(mut routes) = self.routes.lock() {
                    routes.remove(account);
                }
                Err(format!("core 拒绝打开账户 {account}: {reason}"))
            }
            None => {
                forget_waiter(&self.open_waiters, account);
                if !self.is_alive() {
                    forget_open_account(&self.open_accounts, account);
                    if let Ok(mut routes) = self.routes.lock() {
                        routes.remove(account);
                    }
                    return Err(format!("打开账户 {account} 时 IPC 连接断开"));
                }
                // core 没回 EVENT 但连接还在：按已打开处理，让 update 自然追平
                // （01 §8：单账户失败不影响其它账户，当前不做重试）。
                eprintln!(
                    "[ipc] 账户 {account} 的 open 未在 {OPEN_REPLY_TIMEOUT:?} 内确认，按已打开处理"
                );
                Ok(rx)
            }
        }
    }

    /// 关闭账户（02 §8 op=2）：发命令 + 注销通道 + 摘账本。
    pub fn close_account(&self, account: &str) -> Result<(), String> {
        let outcome = self.account_op(OP_CLOSE, account, "", "关闭");
        if let Ok(mut routes) = self.routes.lock() {
            routes.remove(account);
        }
        forget_open_account(&self.open_accounts, account);
        outcome
    }

    /// 清库重建账户（02 §8 op=3）：注销旧通道、注册新通道，返回新的 update 接收端。
    pub fn reinit_account(&self, account: &str, dir: &Path) -> Result<Receiver<Value>, String> {
        if !self.is_alive() {
            return Err("IPC 连接已失效，无法重建账户".to_string());
        }
        validate_account_dir(dir, &self.data_dir, account)?;
        let dir_text = dir.to_string_lossy().into_owned();
        let (tx, rx) = channel::<Value>();
        if let Ok(mut routes) = self.routes.lock() {
            routes.insert(account.to_string(), tx);
        }
        remember_open_account(&self.open_accounts, account, dir);
        let frame = account_op_frame(OP_REINIT, account, &dir_text)?;
        self.outbox.push_blocking(frame, CONTROL_ENQUEUE_TIMEOUT)?;
        Ok(rx)
    }

    /// 销毁账户并删除目录（02 §8 op=5）：带绝对路径，core 销毁 client 后删目录。
    pub fn remove_account(&self, account: &str, dir: &Path) -> Result<(), String> {
        if !self.is_alive() {
            return Err(format!("IPC 连接已失效，无法销毁账户 {account}"));
        }
        validate_account_dir(dir, &self.data_dir, account)?;
        let dir_text = dir.to_string_lossy().into_owned();
        let outcome = self.account_op(OP_REMOVE, account, &dir_text, "销毁");
        if let Ok(mut routes) = self.routes.lock() {
            routes.remove(account);
        }
        forget_open_account(&self.open_accounts, account);
        outcome
    }

    /// close / remove 共用的控制帧路径。
    fn account_op(&self, op: u8, account: &str, dir: &str, label: &str) -> Result<(), String> {
        if !self.is_alive() {
            return Err(format!("IPC 连接已失效，无法{label}账户 {account}"));
        }
        let frame = account_op_frame(op, account, dir)?;
        self.outbox.push_blocking(frame, CONTROL_ENQUEUE_TIMEOUT)
    }

    /// 发一个业务请求（REQUEST，account + 原始 TDLib JSON，02 §5 kind=3）。
    fn send_request(&self, account: &str, request: &Value) -> Result<(), String> {
        if !self.is_alive() {
            return Err("IPC 连接已失效".to_string());
        }
        let json = serde_json::to_vec(request).map_err(|error| error.to_string())?;
        let payload = Message::Request(Request {
            account: account.to_string(),
            json,
        })
        .encode_payload()
        .map_err(|error| error.to_string())?;
        let frame = Frame::new(message::KIND_REQUEST, next_request_id(), payload)
            .map_err(|error| error.to_string())?;
        // 业务帧不阻塞：队列满说明 core 已经读不动了，交给上层报错（不要卡住 UI 线程）。
        self.outbox.try_push(&frame)
    }

    /// 优雅退出（02 §5 kind=10 + 04 §8.1 第 5 步）：
    /// 发 SHUTDOWN → 关写队列 → join 写线程 / 心跳线程 → 等子进程（≤2s）→ 超时强杀 → 清理端点。
    pub fn shutdown(&self) {
        if let Ok(payload) = Message::Shutdown(Shutdown { graceful: true }).encode_payload() {
            if let Ok(frame) = Frame::new(message::KIND_SHUTDOWN, 0, payload) {
                let _ = self.outbox.push_blocking(frame, SHUTDOWN_GRACE);
            }
        }
        self.state.mark_dead("本进程主动关闭连接");
        self.outbox.close();

        let workers = match self.workers.lock() {
            Ok(mut workers) => std::mem::take(&mut *workers),
            Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
        };
        for worker in workers {
            let _ = worker.join();
        }

        let child = match self.child.lock() {
            Ok(mut slot) => slot.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(mut child) = child {
            let deadline = Instant::now() + SHUTDOWN_GRACE;
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) => {}
                    Err(error) => {
                        eprintln!("[ipc] 查询 core 退出状态失败: {error}");
                        break;
                    }
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        cleanup_endpoint(&self.ipc_name, &self.data_dir);
    }
}

/// 进程退出收尾：从连接槽摘下共享连接并优雅关闭（幂等；无连接时 no-op）。
///
/// `static SHARED` 本身不会析构，`CoreConnection::shutdown` 否则永远是死代码：core
/// 只能靠父进程看门狗在 ≤2s 后强杀（04 §8.1）。`on_exit` 与 `main` 都会调它，第二次
/// 进这里槽位已空、直接返回；Secondary（没有窗口、没有连接）也不会误触发。
pub fn shutdown_shared() {
    // 后台线程可能正在 `shared()` 里持有锁做 spawn + 握手（最坏约 12s）；退出路径用
    // 有界重试而不是无限等锁——撞上重建中就直接跳过优雅收尾（进程马上就没了）。
    let deadline = Instant::now() + SHUTDOWN_GRACE;
    let connection = loop {
        match SHARED.try_lock() {
            Ok(mut slot) => break slot.take(),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => break poisoned.into_inner().take(),
            Err(std::sync::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    eprintln!("[ipc] 退出收尾：IPC 连接正在重建，跳过优雅关闭");
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    };
    if let Some(connection) = connection {
        eprintln!("[ipc] 退出收尾：发送 SHUTDOWN 并等待 core 退出");
        connection.shutdown();
    }
}

/// 用当前进程级连接销毁账户并删目录（02 §8 op=5），**不新建连接**。
///
/// 账户被 close 之后 UI 侧已经没有 CoreClient 句柄（例如退出登录先切走账户），但目录
/// 仍必须由 core 删（TDLib 文件句柄在 core 进程里）。core 对未知账户的 remove 是幂等
/// 成功并且照样删目录，所以只要连接还活着就能交给 core；没有连接时返回错误，由调用方
/// 退化到 Local 分支。
pub fn remove_account_shared(account: &str, dir: &Path) -> Result<(), String> {
    // 调用点在 UI 线程：连接正在重建时不能等锁（那会把界面卡到握手结束），直接报错
    // 让调用方走 Local 兜底分支。
    let connection = match SHARED.try_lock() {
        Ok(slot) => match slot.as_ref() {
            Some(connection) if connection.is_alive() => Arc::clone(connection),
            Some(_) => return Err("IPC 连接已失效，无法销毁账户".to_string()),
            None => return Err("IPC 连接尚未建立，无法销毁账户".to_string()),
        },
        Err(std::sync::TryLockError::Poisoned(poisoned)) => match poisoned.into_inner().as_ref() {
            Some(connection) if connection.is_alive() => Arc::clone(connection),
            _ => return Err("IPC 连接状态不可用，无法销毁账户".to_string()),
        },
        Err(std::sync::TryLockError::WouldBlock) => {
            return Err("IPC 连接正在重建，暂时无法销毁账户".to_string())
        }
    };
    connection.remove_account(account, dir)
}

// ---------------------------------------------------------------------------
// open_accounts 账本（纯逻辑：不碰 socket / 子进程，单测直接覆盖）
// ---------------------------------------------------------------------------

/// 记账：账户已打开（open_account / reinit_account 成功后调用；同名覆盖目录）。
fn remember_open_account(book: &Mutex<HashMap<String, PathBuf>>, account: &str, dir: &Path) {
    let mut book = match book.lock() {
        Ok(book) => book,
        Err(poisoned) => poisoned.into_inner(),
    };
    book.insert(account.to_string(), dir.to_path_buf());
}

/// 销账：账户已关闭（close / remove，或 open 失败回滚；不存在的键是空操作）。
fn forget_open_account(book: &Mutex<HashMap<String, PathBuf>>, account: &str) {
    let mut book = match book.lock() {
        Ok(book) => book,
        Err(poisoned) => poisoned.into_inner(),
    };
    book.remove(account);
}

/// 账本快照（按 account 排序，日志 / 验收输出稳定）。
fn open_accounts_snapshot(book: &Mutex<HashMap<String, PathBuf>>) -> Vec<(String, PathBuf)> {
    let book = match book.lock() {
        Ok(book) => book,
        Err(poisoned) => poisoned.into_inner(),
    };
    let mut rows: Vec<(String, PathBuf)> = book
        .iter()
        .map(|(account, dir)| (account.clone(), dir.clone()))
        .collect();
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    rows
}

impl Drop for CoreConnection {
    fn drop(&mut self) {
        // 进程正常退出：只做最小收尾（关队列 + 杀子进程），完整顺序由 App 调 shutdown。
        self.outbox.close();
        let child = match self.child.lock() {
            Ok(mut slot) => slot.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
        cleanup_endpoint(&self.ipc_name, &self.data_dir);
    }
}

/// 握手（02 §3）：收 HELLO → 校验 → 回 HELLO_ACK；成功返回本实例 epoch。
///
/// 在主线程同步执行：writer 线程此时还没启动，「只有 writer 写 socket」的规则不被破坏。
fn handshake(
    transport: &TransportHandle,
    nonce: u64,
    data_dir: &Path,
    app_dir: &Path,
) -> Result<u32, String> {
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let first = loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(format!("{HANDSHAKE_TIMEOUT:?} 内未收到 HELLO"));
        }
        match transport.recv_timeout(deadline.saturating_duration_since(now)) {
            Ok(Some(frame)) => break frame,
            Ok(None) => continue,
            Err(error) => return Err(format!("读取 HELLO 失败: {error}")),
        }
    };
    if first.kind != message::KIND_HELLO {
        return Err(format!(
            "首帧 kind={} 不是 HELLO({})，拒绝连接",
            first.kind,
            message::KIND_HELLO
        ));
    }
    let hello = match Message::decode_payload(first.kind, &first.payload) {
        Ok(Message::Hello(hello)) => hello,
        Ok(_) => return Err("HELLO 载荷类型不符".to_string()),
        Err(error) => return Err(format!("HELLO 解码失败（版本不匹配的典型表现）: {error}")),
    };
    let verdict = verify_hello(&hello, nonce, data_dir, app_dir);
    let ack = match &verdict {
        Ok(()) => hello_ack(true, "", EPOCH),
        Err(reason) => hello_ack(false, reason, 0),
    };
    let payload = Message::HelloAck(ack)
        .encode_payload()
        .map_err(|error| format!("HELLO_ACK 编码失败: {error}"))?;
    let frame = Frame::new(message::KIND_HELLO_ACK, 0, payload)
        .map_err(|error| format!("HELLO_ACK 组帧失败: {error}"))?;
    transport
        .send(frame)
        .map_err(|error| format!("发送 HELLO_ACK 失败: {error}"))?;
    verdict?;
    Ok(EPOCH)
}

/// 读线程：分帧解码 → demux（02 §6.3）。握手已由 handshake 完成。
///
/// 用 recv_timeout 轮询而不是阻塞 recv：shutdown 时把状态置 dead，线程最多 READER_POLL 后自行退出，
/// 不需要强杀线程（IPC crate 没有「关断对端」的接口）。
fn spawn_reader(
    transport: TransportHandle,
    outbox: Arc<WriterQueue>,
    state: Arc<ConnectionState>,
    routes: Arc<Mutex<HashMap<String, Sender<Value>>>>,
    open_waiters: Arc<Mutex<HashMap<String, Arc<OpenWaiter>>>>,
) -> Option<std::thread::JoinHandle<()>> {
    let spawn_state = Arc::clone(&state);
    let spawned = std::thread::Builder::new()
        .name("ipc-reader".to_string())
        .spawn(move || {
            let state = spawn_state;
            loop {
                if !state.is_alive() {
                    break;
                }
                match transport.recv_timeout(READER_POLL) {
                    Ok(Some(frame)) => {
                        if !dispatch_frame(frame, &outbox, &routes, &open_waiters, &state) {
                            break;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        state.mark_dead(&format!("读 IPC 失败: {error}"));
                        break;
                    }
                }
            }
            // 读线程结束 = 连接报废：清空路由表，让所有账户的 Receiver 立刻 EOF。
            if let Ok(mut routes) = routes.lock() {
                routes.clear();
            }
            outbox.close();
            state.mark_dead("读线程退出");
        });
    match spawned {
        Ok(handle) => Some(handle),
        Err(error) => {
            state.mark_dead(&format!("启动读线程失败: {error}"));
            None
        }
    }
}

/// 写线程 + 心跳线程（握手成功后启动）。
fn spawn_writer_and_heartbeat(
    transport: TransportHandle,
    outbox: Arc<WriterQueue>,
    state: Arc<ConnectionState>,
) -> Vec<std::thread::JoinHandle<()>> {
    let mut workers = Vec::new();

    let write_outbox = Arc::clone(&outbox);
    let write_state = Arc::clone(&state);
    let write_transport = Arc::clone(&transport);
    match std::thread::Builder::new()
        .name("ipc-writer".to_string())
        .spawn(move || {
            while let Some(frame) = write_outbox.take() {
                if let Err(error) = write_transport.send(frame) {
                    write_state.mark_dead(&format!("写 IPC 失败: {error}"));
                    break;
                }
            }
            write_outbox.close();
        }) {
        Ok(handle) => workers.push(handle),
        Err(error) => state.mark_dead(&format!("启动写线程失败: {error}")),
    }

    // 心跳：每 2s 发 PING，连续 10s 无 PONG 判死（02 §5）。
    let ping_outbox = Arc::clone(&outbox);
    let ping_state = Arc::clone(&state);
    match std::thread::Builder::new()
        .name("ipc-heartbeat".to_string())
        .spawn(move || {
            loop {
                std::thread::sleep(PING_INTERVAL);
                if !ping_state.is_alive() {
                    break;
                }
                let ping = match Frame::empty(message::KIND_PING) {
                    Ok(frame) => frame,
                    Err(error) => {
                        ping_state.mark_dead(&format!("PING 组帧失败: {error}"));
                        break;
                    }
                };
                if ping_outbox.push_blocking(ping, PING_INTERVAL).is_err() {
                    ping_state.mark_dead("PING 入队失败（写线程已停）");
                    break;
                }
                if ping_state.pong_idle() > PONG_TIMEOUT {
                    ping_state.mark_dead(&format!("{PONG_TIMEOUT:?} 未收到 PONG"));
                    break;
                }
            }
            ping_outbox.close();
        }) {
        Ok(handle) => workers.push(handle),
        Err(error) => state.mark_dead(&format!("启动心跳线程失败: {error}")),
    }

    workers
}

/// 读线程的分发（02 §6.3 demux）。返回 false 表示该断链。
fn dispatch_frame(
    frame: Frame,
    outbox: &Arc<WriterQueue>,
    routes: &Arc<Mutex<HashMap<String, Sender<Value>>>>,
    open_waiters: &Arc<Mutex<HashMap<String, Arc<OpenWaiter>>>>,
    state: &Arc<ConnectionState>,
) -> bool {
    let decoded = match Message::decode_payload(frame.kind, &frame.payload) {
        Ok(message) => message,
        Err(error) => {
            eprintln!("[ipc] 丢弃无法解码的 kind={} 帧: {error}", frame.kind);
            return true;
        }
    };
    match decoded {
        Message::Response(Response { account, json })
        | Message::Update(Update { account, json }) => {
            let value: Value = match serde_json::from_slice(&json) {
                Ok(value) => value,
                Err(error) => {
                    eprintln!("[ipc] 账户 {account} 的消息 JSON 解析失败: {error}");
                    return true;
                }
            };
            let sender = match routes.lock() {
                Ok(routes) => routes.get(&account).cloned(),
                Err(poisoned) => poisoned.into_inner().get(&account).cloned(),
            };
            match sender {
                Some(sender) => {
                    if sender.send(value).is_err() {
                        // close 与迟到 update 的竞态（02 §6.3）：正常现象，不是错误。
                        eprintln!("[ipc] 账户 {account} 的通道已关闭，丢弃迟到消息");
                    }
                }
                None => eprintln!(
                    "[ipc] 收到未知账户 {account} 的 kind={} 帧（关闭与迟到 update 的竞态）",
                    frame.kind
                ),
            }
            true
        }
        Message::Event(Event {
            code,
            account,
            message,
        }) => {
            handle_event(code, &account, &message, open_waiters);
            true
        }
        Message::Ping => {
            // 对端 PING 立即回 PONG（02 §5），走写线程保证单写者。
            if let Ok(pong) = Frame::empty(message::KIND_PONG) {
                if outbox.try_push(&pong).is_err() {
                    eprintln!("[ipc] PONG 入队失败（写队列关闭或已满）");
                }
            }
            true
        }
        Message::Pong => {
            state.touch_pong();
            true
        }
        Message::Hello(_) | Message::HelloAck(_) => {
            state.mark_dead("握手完成后又收到 HELLO / HELLO_ACK");
            false
        }
        Message::Shutdown(_) => {
            state.mark_dead("core 通过 SHUTDOWN 帧关闭连接");
            false
        }
        other => {
            // 本版本不处理的合法消息（当前不启用数据面 11–14）：只记日志，不断链。
            eprintln!("[ipc] 忽略本版本不处理的 kind={} 帧", other.kind());
            true
        }
    }
}

/// EVENT（02 §5 kind=6 / §10 错误码表）：当前只消费 AlreadyOpen，其余按日志落地。
fn handle_event(
    code: u16,
    account: &str,
    text: &str,
    open_waiters: &Arc<Mutex<HashMap<String, Arc<OpenWaiter>>>>,
) {
    eprintln!("[ipc] EVENT 0x{code:04X} account={account} msg={text}");
    if account.is_empty() {
        return;
    }
    let waiter = match open_waiters.lock() {
        Ok(waiters) => waiters.get(account).cloned(),
        Err(poisoned) => poisoned.into_inner().get(account).cloned(),
    };
    let Some(waiter) = waiter else {
        return;
    };
    if code == EVENT_ALREADY_OPEN || code == EVENT_OP_DONE {
        waiter.resolve(Ok(()));
    } else {
        waiter.resolve(Err(format!("EVENT 0x{code:04X}: {text}")));
    }
    forget_waiter(open_waiters, account);
}

/// 从等待表摘掉一个账户（成功 / 失败 / 超时都要摘，避免表里留死槽）。
fn forget_waiter(open_waiters: &Arc<Mutex<HashMap<String, Arc<OpenWaiter>>>>, account: &str) {
    match open_waiters.lock() {
        Ok(mut waiters) => {
            waiters.remove(account);
        }
        Err(poisoned) => {
            poisoned.into_inner().remove(account);
        }
    }
}

/// 组一个 ACCOUNT_OP 帧（02 §8 载荷：op + account + dir）。
fn account_op_frame(op: u8, account: &str, dir: &str) -> Result<Frame, String> {
    let payload = Message::AccountOp(AccountOp {
        op,
        account: account.to_string(),
        dir: dir.to_string(),
    })
    .encode_payload()
    .map_err(|error| format!("ACCOUNT_OP 编码失败: {error}"))?;
    Frame::new(message::KIND_ACCOUNT_OP, 0, payload)
        .map_err(|error| format!("ACCOUNT_OP 组帧失败: {error}"))
}

/// 请求号：从 1 开始单调递增，回绕到 0 时跳回 1（02 §4 第 6 条）。
fn next_request_id() -> u32 {
    static COUNTER: AtomicU32 = AtomicU32::new(1);
    loop {
        let current = COUNTER.fetch_add(1, Ordering::Relaxed);
        if current != 0 {
            return current;
        }
    }
}

// ---------------------------------------------------------------------------
// spawn core（04 §2.1 / §2.3；02 §2.2 端点命名）
// ---------------------------------------------------------------------------

/// core 可执行文件名（Windows）。
#[cfg(windows)]
const CORE_EXE: &str = "tdeeeg-core.exe";
/// core 可执行文件名（Unix）。
#[cfg(unix)]
const CORE_EXE: &str = "tdeeeg-core";

/// 解析 core 可执行文件：<exe>/bin/<name> → <exe>/<name>（发布布局与 dev 布局，04 §2.1）。
fn core_executable(app_dir: &Path) -> Result<PathBuf, String> {
    let candidates = [app_dir.join("bin").join(CORE_EXE), app_dir.join(CORE_EXE)];
    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }
    Err(format!(
        "未找到 core 可执行文件 {CORE_EXE}：已查找 {}；请用 --features dual-process 构建，或加 --in-process 以同进程模式启动",
        candidates
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(" / ")
    ))
}

/// spawn tdeeeg-core（04 §2.1 argv / §2.3 cwd 与 stdio）。
///
/// 端点名用 --ipc 传（core 侧解析的就是这个名字，02 §2.3 第 3 步）；实例号不单独传，
/// core 从端点名里反解（02 §3.1 的 nonce 回显），所以两端的 nonce 来源只有一个。
fn spawn_core(ipc_name: &str, data_dir: &Path, app_dir: &Path) -> Result<Child, String> {
    let exe = core_executable(app_dir)?;
    let _ = std::fs::create_dir_all(data_dir.join("logs"));

    let mut command = Command::new(&exe);
    command
        .arg("--role")
        .arg("core")
        .arg("--ipc")
        .arg(ipc_name)
        .arg("--parent-pid")
        .arg(std::process::id().to_string())
        .arg("--data-dir")
        .arg(data_dir)
        .arg("--app-dir")
        .arg(app_dir)
        .arg("--build-id")
        .arg(build_id())
        .arg("--epoch")
        .arg(EPOCH.to_string())
        // cwd 固定 app-dir：Finder / .desktop 启动时 cwd 可能是 /（04 §2.3）。
        .current_dir(app_dir)
        // core 自己把 stdout/stderr 重定向到 core.log；UI 不建转发管道（04 §2.3）。
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    command
        .spawn()
        .map_err(|error| format!("启动 core 失败（{}）: {error}", exe.display()))
}

/// 杀掉共享槽里的子进程（accept / 握手失败时用，避免留下孤儿 core）。
fn kill_slot(child: &Arc<Mutex<Option<Child>>>) {
    let mut slot = match child.lock() {
        Ok(slot) => slot,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(mut process) = slot.take() {
        let _ = process.kill();
        let _ = process.wait();
    }
}

// ---------------------------------------------------------------------------
// 端点命名 / 实例号 / 清理（02 §2.2、§12）
// ---------------------------------------------------------------------------

/// 从端点名反解实例号（与 core 侧 nonce_from_ipc_name 同一规则，02 §3.1）。
///
/// Windows：\\.\pipe\tdeeeg-<sid>-<nonce>-<pid> 取倒数第二段数字；
/// Unix：<data_dir>/run/core.sock 里没有实例号，core 会回显 0（02 §2.2）。
fn nonce_from_endpoint(name: &str) -> u64 {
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

/// 实例号：SystemTime 纳秒 + pid 派生（不引 rand）。
fn instance_nonce() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let pid = u64::from(std::process::id());
    let mixed = nanos.rotate_left(17) ^ pid.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    // 非 0：HELLO.nonce 用 0 表示「端点名不含实例号」（macOS），这里不能撞上。
    mixed | 1
}

/// 端点名（02 §2.2）：Windows 命名管道名；Unix 是 <data_dir>/run/core.sock 路径。
#[cfg(windows)]
fn endpoint_name(data_dir: &Path, nonce: u64) -> Result<String, String> {
    let _ = data_dir;
    let session = windows_session_id()?;
    let pid = std::process::id();
    Ok(format!(r"\\.\pipe\tdeeeg-{session}-{nonce}-{pid}"))
}

/// 端点名（Unix）：<data_dir>/run/core.sock，目录 0700。
#[cfg(unix)]
fn endpoint_name(data_dir: &Path, nonce: u64) -> Result<String, String> {
    let _ = nonce;
    let run_dir = data_dir.join("run");
    std::fs::create_dir_all(&run_dir)
        .map_err(|error| format!("创建 UDS 目录 {} 失败: {error}", run_dir.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&run_dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| format!("设置 {} 权限 0700 失败: {error}", run_dir.display()))?;
    Ok(run_dir.join("core.sock").to_string_lossy().into_owned())
}

/// Windows 会话 id：命名管道按会话隔离，名字里带上避免跨会话撞名。
#[cfg(windows)]
fn windows_session_id() -> Result<u32, String> {
    // 直接声明 kernel32 的 ProcessIdToSessionId：Cargo.toml 里 windows crate 没有开
    // Win32_System_RemoteDesktop 特性，为一个会话号新增 feature 不值得（04 §2）。
    unsafe extern "system" {
        fn ProcessIdToSessionId(process_id: u32, session_id: *mut u32) -> i32;
    }
    let mut session = 0u32;
    let ok = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    if ok == 0 {
        return Err("取 Windows 会话 id 失败（ProcessIdToSessionId）".to_string());
    }
    Ok(session)
}

/// 退出时清理 Unix socket 文件（Windows 命名管道随进程销毁，无需清理）。
fn cleanup_endpoint(ipc_name: &str, data_dir: &Path) {
    #[cfg(unix)]
    {
        let expected = data_dir.join("run").join("core.sock");
        if Path::new(ipc_name) == expected.as_path() {
            let _ = std::fs::remove_file(&expected);
        }
    }
    #[cfg(windows)]
    {
        let _ = (ipc_name, data_dir);
    }
}

/// 账户目录校验（02 §8 core 侧四条校验的 UI 侧镜像）：
/// 绝对路径、不含 ..、位于 --data-dir 之下、末级目录名等于账户 id。
fn validate_account_dir(dir: &Path, data_dir: &Path, account: &str) -> Result<(), String> {
    if !dir.is_absolute() {
        return Err(format!("账户目录必须是绝对路径: {}", dir.display()));
    }
    if dir
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(format!("账户目录不允许包含 ..: {}", dir.display()));
    }
    let data_text = trim_separators(&data_dir.to_string_lossy());
    let dir_text = trim_separators(&dir.to_string_lossy());
    let inside = dir_text == data_text
        || dir_text.starts_with(&format!("{data_text}/"))
        || dir_text.starts_with(&format!("{data_text}\\"));
    if !inside {
        return Err(format!(
            "账户目录 {} 不在数据目录 {} 之下",
            dir.display(),
            data_dir.display()
        ));
    }
    let leaf = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if leaf != account {
        return Err(format!(
            "账户目录末级目录 {leaf} 与账户 id {account} 不一致"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 单元测试（只覆盖纯逻辑，不 spawn core、不碰 socket）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_hash_is_deterministic_and_distinct() {
        assert_eq!(stable_hash(b"12345"), stable_hash(b"12345"));
        assert_ne!(stable_hash(b"12345"), stable_hash(b"12346"));
    }

    #[test]
    fn build_id_carries_version_and_profile() {
        let id = build_id();
        assert!(id.starts_with(env!("CARGO_PKG_VERSION")));
        assert!(id.ends_with(build_profile()));
    }

    #[test]
    fn account_dir_validation_rejects_escape_attempts() {
        // 用 temp_dir 拼路径，避免 Unix 字面路径在 Windows 上被当作相对路径。
        let data_dir = std::env::temp_dir().join("tdeeeg-data");
        let inside = data_dir.join("12345");
        let outside = std::env::temp_dir().join("other").join("12345");
        let escape = data_dir.join("..").join("other").join("12345");
        assert!(validate_account_dir(&inside, &data_dir, "12345").is_ok());
        assert!(validate_account_dir(&outside, &data_dir, "12345").is_err());
        assert!(validate_account_dir(&escape, &data_dir, "12345").is_err());
        assert!(validate_account_dir(&data_dir.join("999"), &data_dir, "12345").is_err());
        assert!(validate_account_dir(Path::new("12345"), &data_dir, "12345").is_err());
    }

    #[test]
    fn separators_are_trimmed_for_path_compare() {
        assert_eq!(trim_separators("/a/b/"), "/a/b");
        assert_eq!(trim_separators(r"C:\a\b\"), "C:\\a\\b");
        assert_eq!(trim_separators("/a/b///"), "/a/b");
    }

    #[test]
    fn nonce_is_never_zero() {
        assert_ne!(instance_nonce(), 0);
    }

    #[test]
    fn request_ids_never_return_zero() {
        for _ in 0..3 {
            assert_ne!(next_request_id(), 0);
        }
    }

    #[test]
    fn account_op_frame_is_well_formed() {
        let frame = account_op_frame(OP_OPEN, "42", "/data/42").expect("组帧成功");
        assert_eq!(frame.kind, message::KIND_ACCOUNT_OP);
        assert_eq!(frame.flags, 0);
        assert_eq!(frame.request_id, 0);
        match Message::decode_payload(frame.kind, &frame.payload).expect("解码成功") {
            Message::AccountOp(op) => {
                assert_eq!(op.op, OP_OPEN);
                assert_eq!(op.account, "42");
                assert_eq!(op.dir, "/data/42");
            }
            other => panic!("期望 AccountOp，实际 {other:?}"),
        }
    }

    #[test]
    fn remove_account_op_carries_absolute_dir() {
        // op=5 必须带绝对路径：空 dir 会被 core 的 validate_dir 直接拒掉。
        let dir = std::env::temp_dir().join("42");
        let dir_text = dir.to_string_lossy().into_owned();
        let frame = account_op_frame(OP_REMOVE, "42", &dir_text).expect("组帧成功");
        assert_eq!(frame.kind, message::KIND_ACCOUNT_OP);
        match Message::decode_payload(frame.kind, &frame.payload).expect("解码成功") {
            Message::AccountOp(op) => {
                assert_eq!(op.op, OP_REMOVE);
                assert_eq!(op.account, "42");
                assert!(Path::new(&op.dir).is_absolute());
                assert_eq!(op.dir, dir_text);
            }
            other => panic!("期望 AccountOp，实际 {other:?}"),
        }
    }

    /// remove 的目录校验与 open / reinit 共用同一套规则（纯逻辑，不 spawn）。
    #[test]
    fn remove_account_validates_dir_and_keeps_book() {
        let connection = test_instance(7);
        let account = "4242";
        // 相对路径 / 末级目录不匹配：直接拒，且不入队控制帧。
        assert!(connection
            .remove_account(account, Path::new(account))
            .is_err());
        assert!(connection
            .remove_account(account, &std::env::temp_dir().join("4243"))
            .is_err());
        // 合法绝对路径：入队成功并摘账本。
        let dir = std::env::temp_dir().join(account);
        remember_open_account(&connection.open_accounts, account, &dir);
        assert!(connection.remove_account(account, &dir).is_ok());
        assert!(connection.open_accounts().is_empty());
    }

    #[test]
    fn hello_verification_rejects_mismatched_build_and_nonce() {
        let data_dir = Path::new("/data");
        let app_dir = Path::new("/app");
        let hello = Hello {
            protocol: PROTOCOL_VERSION,
            abi: ABI_VERSION,
            role: Role::Core,
            pid: 42,
            build_id: build_id(),
            app_dir: "/app".to_string(),
            data_dir: "/data".to_string(),
            nonce: 7,
        };
        assert!(verify_hello(&hello, 7, data_dir, app_dir).is_ok());
        assert!(verify_hello(&hello, 8, data_dir, app_dir).is_err());

        let mut stale = hello.clone();
        stale.build_id = "0.0.0+debug".to_string();
        assert!(verify_hello(&stale, 7, data_dir, app_dir).is_err());

        let mut wrong_role = hello.clone();
        wrong_role.role = Role::Ui;
        assert!(verify_hello(&wrong_role, 7, data_dir, app_dir).is_err());

        let mut wrong_dir = hello;
        wrong_dir.data_dir = "/other".to_string();
        assert!(verify_hello(&wrong_dir, 7, data_dir, app_dir).is_err());
    }

    #[test]
    fn hello_ack_rejection_carries_reason() {
        let ack = hello_ack(false, "版本不符", 0);
        assert!(!ack.accepted);
        assert_eq!(ack.reason, "版本不符");
        assert_eq!(ack.pid, std::process::id());
        assert_eq!(ack.epoch, 0);
        assert_eq!(ack.build_id, build_id());
    }

    /// 造一个不连 core 的实例：只覆盖纯逻辑（status_line / open_accounts 账本）。
    ///
    /// ipc_name 为空、data_dir 指向临时目录：Drop 里的 cleanup_endpoint 只做路径比较，
    /// Windows 分支本来就是空操作，Unix 分支也删不到真实文件，不会有副作用。
    fn test_instance(pid: u32) -> CoreConnection {
        let state = ConnectionState::new();
        state.set_epoch(7);
        CoreConnection {
            data_dir: std::env::temp_dir(),
            app_dir: std::env::temp_dir(),
            ipc_name: String::new(),
            nonce: 0,
            outbox: Arc::new(WriterQueue::new()),
            state: Arc::new(state),
            routes: Arc::new(Mutex::new(HashMap::new())),
            open_waiters: Arc::new(Mutex::new(HashMap::new())),
            open_accounts: Mutex::new(HashMap::new()),
            child: Mutex::new(None),
            pid: Mutex::new(Some(pid)),
            workers: Mutex::new(Vec::new()),
        }
    }

    /// 诊断行必须带 pid / epoch / alive / last_pong_ms / accounts（验收直接看这一行）。
    #[test]
    fn status_line_reports_pid_epoch_alive_and_accounts() {
        let connection = test_instance(4242);
        assert_eq!(connection.pid(), 4242);
        assert_eq!(connection.epoch(), 7);
        assert!(connection.is_alive());
        let line = connection.status_line();
        for expected in [
            "pid=4242",
            "epoch=7",
            "alive=true",
            "last_pong_ms=",
            "accounts=0",
        ] {
            assert!(line.contains(expected), "status_line 缺 {expected}: {line}");
        }
        remember_open_account(
            &connection.open_accounts,
            "111",
            &std::env::temp_dir().join("111"),
        );
        assert!(connection.status_line().contains("accounts=1"));

        // 判死后 alive 位必须跟着变：恢复逻辑正是靠它决定要不要重建连接。
        connection.state.mark_dead("单测模拟 core 死亡");
        assert!(!connection.is_alive());
        assert!(connection.status_line().contains("alive=false"));
        assert_eq!(connection.reconnect_count(), shared_reconnect_count());
    }

    /// open_accounts 账本增删 + 幂等（不 spawn core）。
    #[test]
    fn open_accounts_book_tracks_open_and_close() {
        let connection = test_instance(517);
        assert!(connection.open_accounts().is_empty());
        let first = std::env::temp_dir().join("tdeeeg-data").join("111");
        let second = std::env::temp_dir().join("tdeeeg-data").join("222");
        remember_open_account(&connection.open_accounts, "111", &first);
        remember_open_account(&connection.open_accounts, "222", &second);
        assert_eq!(
            connection.open_accounts(),
            vec![
                ("111".to_string(), first.clone()),
                ("222".to_string(), second.clone())
            ]
        );
        // 重复 open（core 侧 AlreadyOpen）只覆盖目录，不新增条目。
        remember_open_account(&connection.open_accounts, "111", &first);
        assert_eq!(connection.open_accounts().len(), 2);
        forget_open_account(&connection.open_accounts, "111");
        assert_eq!(
            connection.open_accounts(),
            vec![("222".to_string(), second)]
        );
        // 摘不存在的账户不 panic、不改变账本。
        forget_open_account(&connection.open_accounts, "missing");
        assert_eq!(connection.open_accounts().len(), 1);
    }
}
