//! 单实例保护：数据目录进程锁 + 「第二次启动」的激活转发。
//!
//! 目标：同一个数据目录只允许一个 UI 实例（ADR-08，TDLib 的 LevelDB 目录只能一个进程打开）。
//! 第二次启动必须**尽早**发现「已有实例在跑」，把命令行参数交给主实例后直接退出，
//! 绝不能再拉起一套 core / TDLib。
//!
//! # 结构
//!
//! ``text
//! <data_dir>/.instance.lock        进程锁（std::fs 打开 + 平台锁，见下）
//! tdeeeg-<sha8>                    激活端点名，sha8 = sha256(<data_dir 绝对路径>) 前 8 个 hex
//!   Windows: \\.\pipe\tdeeeg-<sha8>            命名管道（内核对象，不落盘）
//!   Unix:    $XDG_RUNTIME_DIR/tdeeeg-<sha8>.sock
//!            回退 <data_dir>/run/tdeeeg-<sha8>.sock
//!            再回退 <tmp>/tdeeeg/tdeeeg-<sha8>.sock（sun_path 有长度上限）
//! ``
//!
//! 端点名由数据目录稳定派生：主实例与第二实例**各自独立算**，但结果必须一致，所以这里
//! 只有一套名字（不带 pid / 随机数），派生逻辑写死在本文件的纯函数里，可以被单测钉住。
//!
//! # 平台锁
//!
//! 锁文件用 `std::fs` 打开后加**整文件独占锁**：
//!
//! - Unix：`flock(LOCK_EX | LOCK_NB)`（advisory，本仓库所有实例都走这段代码，够用）；
//! - Windows：`LockFileEx(LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY)`。
//!
//! 两条都由标准库的平台层提供（`std::fs::File::try_lock`，Rust 1.89 稳定）。
//! 没有另引 crate：`windows` 0.61 的 `LockFileEx` / `CreateNamedPipeW` 分别被
//! `Win32_Storage_FileSystem`、`Win32_System_Pipes` 门控，而本仓库 Cargo.toml 目前没开
//! 这两个 feature；为一段 20 行的锁/管道代码去动全局依赖特性不划算，所以这里直接用标准库 +
//! 最小 `extern "system"` 声明（命名管道 2 个 kernel32 函数，见 `imp`）。
//!
//! 锁随句柄关闭自动释放（崩溃也算），所以**退出时不删锁文件**：删掉会让两个进程锁到不同
//! inode，反而破坏互斥。文件内容只是给人/安装器看的诊断信息（[LockMetadata]）。
//!
//! 两个平台的锁语义有差别，调用方要按此理解 [read_lock_metadata] 的结果：
//!
//! | 平台 | 语义 | 持锁期间别的句柄读锁文件 |
//! |---|---|---|
//! | Unix | `flock`，advisory | 可以读到（读不影响锁） |
//! | Windows | `LockFileEx`，**mandatory** | 读不到（`ERROR_LOCK_VIOLATION`） |
//!
//! 所以 [Secondary::primary_pid] 在 Windows 上通常是 `None`——它只是诊断字段；
//! 「有没有实例在跑」永远由**能不能拿到锁**判定（[acquire] 即如此）。
//!
//! # 用法
//!
//! ``no_run
//! use tdeeeg_lib::instance::{self, Acquire};
//! # fn demo() -> std::io::Result<()> {
//! let data_dir = std::path::Path::new("run-data");
//! match instance::acquire(data_dir, vec!["tdeeeg".into()], |request| {
//!     // 主实例：把窗口提到前台（UI 线程自己决定怎么做）
//!     eprintln!("收到第二次启动：{:?}", request.args);
//! })? {
//!     Acquire::Primary(primary) => {
//!         // 继续启动；primary 活到进程结束，Drop 时释放锁与监听线程
//!         drop(primary);
//!     }
//!     Acquire::Secondary(secondary) => {
//!         // 已经转发给主实例，直接退出
//!         eprintln!("已有实例：delivered={}", secondary.delivered);
//!     }
//! }
//! # Ok(())
//! # }
//! ``

use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 锁文件名，放在数据目录根下。
pub const LOCK_FILE_NAME: &str = ".instance.lock";
/// 激活端点名 / 管道名的前缀。
pub const ACTIVATION_PREFIX: &str = "tdeeeg-";
/// 激活转发的协议首行；第二个实例与主实例必须同版本，否则拒绝（不猜、不兼容）。
pub const PROTOCOL_VERSION: &str = "tdeeeg-activate 1";
/// 一次转发请求的字节上限：超过即丢弃，防止对端把主实例读爆。
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
/// Unix socket 路径上限的保守值（Linux `sun_path` 108、macOS 104，留出 NUL 余量）。
#[cfg(unix)]
const UNIX_SOCKET_PATH_MAX: usize = 100;
/// 停监听时反复唤醒的总预算；超时就放弃 join（见 [ActivationServer::stop]）。
const STOP_TIMEOUT: Duration = Duration::from_secs(3);
/// 每次唤醒尝试之间的间隔。
const WAKE_RETRY_DELAY: Duration = Duration::from_millis(10);

// ---------------------------------------------------------------------------
// SHA-256（FIPS 180-4）
// ---------------------------------------------------------------------------

/// 初始哈希值。
const SHA256_H0: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

/// 轮常量。
const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

/// 增量 SHA-256。这里只需要「把一段路径字节摘要成 32 字节」，为它引 `sha2` 不划算。
struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffered: usize,
    total: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: SHA256_H0,
            buffer: [0; 64],
            buffered: 0,
            total: 0,
        }
    }

    fn update(&mut self, data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        self.absorb(data);
    }

    fn finish(mut self) -> [u8; 32] {
        let bit_len = self.total.wrapping_mul(8);
        let mut pad = [0u8; 64];
        pad[0] = 0x80;
        // 补到「下一块的第 56 字节」，再写 8 字节大端长度。
        let zeros = if self.buffered < 56 {
            55 - self.buffered
        } else {
            119 - self.buffered
        };
        self.absorb(&pad[..1 + zeros]);
        self.absorb(&bit_len.to_be_bytes());
        debug_assert_eq!(self.buffered, 0, "SHA-256 收尾后不应还有缓冲");
        let mut out = [0u8; 32];
        for (index, word) in self.state.iter().enumerate() {
            out[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    /// 只吃数据、不改 `total`（收尾补位用）。
    fn absorb(&mut self, mut data: &[u8]) {
        if self.buffered > 0 {
            let take = (64 - self.buffered).min(data.len());
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&data[..take]);
            self.buffered += take;
            data = &data[take..];
            if self.buffered == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffered = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buffered = data.len();
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (index, word) in w.iter_mut().take(16).enumerate() {
            let chunk = &block[index * 4..index * 4 + 4];
            *word = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for index in 16..64 {
            let s0 = w[index - 15].rotate_right(7)
                ^ w[index - 15].rotate_right(18)
                ^ (w[index - 15] >> 3);
            let s1 = w[index - 2].rotate_right(17)
                ^ w[index - 2].rotate_right(19)
                ^ (w[index - 2] >> 10);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }
        let mut a = self.state[0];
        let mut b = self.state[1];
        let mut c = self.state[2];
        let mut d = self.state[3];
        let mut e = self.state[4];
        let mut f = self.state[5];
        let mut g = self.state[6];
        let mut h = self.state[7];
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[index])
                .wrapping_add(w[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, value) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(value);
        }
    }
}

/// 一段字节的 SHA-256 摘要。
fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finish()
}

// ---------------------------------------------------------------------------
// 命名（纯函数：主实例与第二实例必须算出同一个名字）
// ---------------------------------------------------------------------------

/// 把数据目录规范化成「绝对、无尾部分隔符」的形式，Windows 上再统一小写。
///
/// 只做字符串层面的规范化，不碰文件系统（`std::path::absolute` 不要求目录存在）：
/// 两个实例各自跑一遍必须得到同一份字节，否则摘要不同 → 算出两个端点名 → 单实例失效。
pub fn normalize_data_dir(data_dir: &Path) -> PathBuf {
    let absolute = std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    // 一律降到字符串再统一处理：`Path` 的 `file_name()` 会吃掉尾部分隔符，但
    // `to_string_lossy()` 不会，而摘要吃的正是这份文本——两边不一致就会算出两个端点。
    let mut text = absolute.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        // Windows 路径大小写不敏感：`D:\Data` 与 `d:\data` 必须同源，否则同目录会算出两个端点。
        text.make_ascii_lowercase();
    }
    // 去掉尾部分隔符（`D:\data\` 与 `D:\data` 必须同源）；文件系统根保留（`/`、`C:\`）。
    while text.len() > 1 && text.ends_with(std::path::MAIN_SEPARATOR) {
        let trimmed = text.len() - std::path::MAIN_SEPARATOR.len_utf8();
        if text[..trimmed].ends_with(':') {
            break;
        }
        text.truncate(trimmed);
    }
    PathBuf::from(text)
}

/// 实例号：`sha256(<规范化后的数据目录>)` 的前 8 个 hex 字符。
pub fn instance_id(data_dir: &Path) -> String {
    let normalized = normalize_data_dir(data_dir);
    let digest = sha256(normalized.to_string_lossy().as_bytes());
    digest[..4]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 激活端点名（不含平台目录/前缀细节）：`tdeeeg-<sha8>`。
pub fn activation_name(data_dir: &Path) -> String {
    format!("{ACTIVATION_PREFIX}{}", instance_id(data_dir))
}

/// 锁文件路径：`<data_dir>/.instance.lock`。
pub fn lock_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(LOCK_FILE_NAME)
}

/// Windows 命名管道全名：`\\.\pipe\tdeeeg-<sha8>`。
#[cfg(windows)]
pub fn pipe_name(data_dir: &Path) -> String {
    format!(r"\\.\pipe\{}", activation_name(data_dir))
}

/// Unix 激活 socket 的候选落点，按优先级排列：
/// `$XDG_RUNTIME_DIR` → `<data_dir>/run/` → `<tmp>/tdeeeg/`。
///
/// 后两个是回退：`XDG_RUNTIME_DIR` 未设置（macOS 常态、部分 Linux 会话）时用数据目录；
/// 数据目录路径太长（macOS 的 `~/Library/Application Support/...` 容易顶到 `sun_path` 上限）
/// 时才退到临时目录。
#[cfg(unix)]
pub fn socket_path_candidates(
    data_dir: &Path,
    runtime_dir: Option<&Path>,
    tmp_dir: &Path,
) -> Vec<PathBuf> {
    let file_name = format!("{}.sock", activation_name(data_dir));
    let mut candidates = Vec::with_capacity(3);
    if let Some(runtime_dir) = runtime_dir.filter(|dir| !dir.as_os_str().is_empty()) {
        candidates.push(runtime_dir.join(&file_name));
    }
    candidates.push(data_dir.join("run").join(&file_name));
    candidates.push(
        tmp_dir
            .join(ACTIVATION_PREFIX.trim_end_matches('-'))
            .join(&file_name),
    );
    candidates
}

/// 选出第一个长度不超过 [UNIX_SOCKET_PATH_MAX] 的候选；全都超长时返回最后一个
/// （调用方 bind 时会拿到明确的 `EINVAL`/`ENAMETOOLONG`，比悄悄用一个截断路径好）。
#[cfg(unix)]
pub fn choose_socket_path(candidates: Vec<PathBuf>) -> PathBuf {
    let mut fallback = PathBuf::new();
    for candidate in candidates {
        if candidate.as_os_str().len() <= UNIX_SOCKET_PATH_MAX {
            return candidate;
        }
        fallback = candidate;
    }
    fallback
}

/// 激活端点。Windows 只有命名管道，Unix 只有域 socket。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivationEndpoint {
    /// Windows 命名管道全名（含 `\\.\pipe\` 前缀）。
    Pipe(String),
    /// Unix 域 socket 文件路径。
    Socket(PathBuf),
}

impl ActivationEndpoint {
    /// 日志/诊断用的可读形式。
    pub fn display(&self) -> String {
        match self {
            Self::Pipe(name) => name.clone(),
            Self::Socket(path) => path.display().to_string(),
        }
    }
}

/// Windows 端点：命名管道。
#[cfg(windows)]
pub fn pipe_endpoint(data_dir: &Path) -> ActivationEndpoint {
    ActivationEndpoint::Pipe(pipe_name(data_dir))
}

/// 当前平台上的激活端点（用真实的环境变量 / 临时目录解析）。
pub fn activation_endpoint(data_dir: &Path) -> ActivationEndpoint {
    #[cfg(windows)]
    {
        pipe_endpoint(data_dir)
    }
    #[cfg(unix)]
    {
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let tmp_dir = std::env::temp_dir();
        let candidates = socket_path_candidates(data_dir, runtime_dir.as_deref(), &tmp_dir);
        ActivationEndpoint::Socket(choose_socket_path(candidates))
    }
    #[cfg(not(any(windows, unix)))]
    {
        // 其它平台没有可用的本地 socket 实现：中文注释里说明降级，避免编译失败。
        ActivationEndpoint::Pipe(activation_name(data_dir))
    }
}

/// 当前平台上的全部激活端点候选（按优先级；绑定失败时继续试下一个）。
///
/// Unix 的候选来自 [socket_path_candidates]：`$XDG_RUNTIME_DIR` → `<data_dir>/run` →
/// `<tmp>/tdeeeg`。沙箱 / 容器里 XDG 运行时目录可能不可写，只选第一个会在 bind 时
/// 失败并丢掉单实例保护；这里把长度合法的候选全部返回，由调用方逐个尝试。
pub fn activation_endpoints(data_dir: &Path) -> Vec<ActivationEndpoint> {
    #[cfg(windows)]
    {
        vec![pipe_endpoint(data_dir)]
    }
    #[cfg(unix)]
    {
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let tmp_dir = std::env::temp_dir();
        let candidates = socket_path_candidates(data_dir, runtime_dir.as_deref(), &tmp_dir);
        let mut endpoints: Vec<ActivationEndpoint> = candidates
            .iter()
            .filter(|path| path.as_os_str().len() <= UNIX_SOCKET_PATH_MAX)
            .cloned()
            .map(ActivationEndpoint::Socket)
            .collect();
        if endpoints.is_empty() {
            endpoints.push(ActivationEndpoint::Socket(choose_socket_path(candidates)));
        }
        endpoints
    }
    #[cfg(not(any(windows, unix)))]
    {
        vec![ActivationEndpoint::Pipe(activation_name(data_dir))]
    }
}

// ---------------------------------------------------------------------------
// 锁文件内容（诊断用；不是互斥的依据）
// ---------------------------------------------------------------------------

/// 锁文件里的诊断信息：谁持有锁、什么时候开始的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockMetadata {
    /// 主实例 pid。
    pub pid: u32,
    /// 主实例 exe 路径。
    pub exe: String,
    /// 主实例的激活端点名（安装器 / 支持人员对账用）。
    pub activation: String,
    /// 主实例启动时间（Unix 秒）。
    pub started_at: u64,
}

impl LockMetadata {
    /// 以当前进程身份构造元数据。
    pub fn current(activation: &str) -> Self {
        Self {
            pid: std::process::id(),
            exe: std::env::current_exe()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            activation: activation.to_string(),
            started_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        }
    }

    /// 序列化成单行 JSON（手写，字段固定，不需要 serde）。
    pub fn encode(&self) -> String {
        format!(
            "{{\"pid\":{},\"exe\":\"{}\",\"activation\":\"{}\",\"started_at\":{}}}",
            self.pid,
            json_escape(&self.exe),
            json_escape(&self.activation),
            self.started_at
        )
    }

    /// 宽松解析：`pid` 缺失即视为不可用；其余字段缺失按空值处理。
    pub fn decode(text: &str) -> Option<Self> {
        let pid = json_field(text, "pid")?.parse().ok()?;
        Some(Self {
            pid,
            exe: json_field(text, "exe")
                .map(json_unescape)
                .unwrap_or_default(),
            activation: json_field(text, "activation")
                .map(json_unescape)
                .unwrap_or_default(),
            started_at: json_field(text, "started_at")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0),
        })
    }
}

/// 读锁文件里的元数据；文件不存在 / 内容损坏 / 正在被强制锁住都返回 `None`
/// （只影响诊断，不影响互斥）。
pub fn read_lock_metadata(path: &Path) -> Option<LockMetadata> {
    let text = std::fs::read_to_string(path).ok()?;
    LockMetadata::decode(&text)
}

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", control as u32));
            }
            other => out.push(other),
        }
    }
    out
}

fn json_unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => break,
        }
    }
    out
}

/// 取一个 JSON 字段的原始值片段（字符串内容不含首尾引号，数字就是数字文本）。
fn json_field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let start = text.find(&needle)? + needle.len();
    let rest = text[start..].trim_start().strip_prefix(':')?.trim_start();
    if let Some(stripped) = rest.strip_prefix('"') {
        let bytes = stripped.as_bytes();
        let mut end = 0;
        while end < bytes.len() {
            match bytes[end] {
                b'\\' => end += 2,
                b'"' => return Some(&stripped[..end]),
                _ => end += 1,
            }
        }
        None
    } else {
        let end = rest
            .find(|ch: char| !ch.is_ascii_digit())
            .unwrap_or(rest.len());
        if end == 0 {
            None
        } else {
            Some(&rest[..end])
        }
    }
}

// ---------------------------------------------------------------------------
// 转发请求
// ---------------------------------------------------------------------------

/// 第二实例发给主实例的一次激活请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivationRequest {
    /// 第二实例的工作目录。
    pub cwd: String,
    /// 第二实例的命令行参数（含 argv[0]）。
    pub args: Vec<String>,
}

impl ActivationRequest {
    /// 直接构造。
    pub fn new(cwd: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            cwd: cwd.into(),
            args,
        }
    }

    /// 以当前进程的 argv + cwd 构造（主实例收到后据此决定「前台化 / 打开什么」）。
    pub fn from_process(args: Vec<String>) -> Self {
        let cwd = std::env::current_dir()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self { cwd, args }
    }

    /// 线格式（一行一条，字段内的换行被转义）：
    ///
    /// ``text
    /// tdeeeg-activate 1
    /// <cwd>
    /// <arg 1>
    /// ...
    /// ``
    pub fn encode(&self) -> String {
        let mut out = String::with_capacity(64 + self.args.iter().map(String::len).sum::<usize>());
        out.push_str(PROTOCOL_VERSION);
        out.push('\n');
        out.push_str(&escape_field(&self.cwd));
        out.push('\n');
        for arg in &self.args {
            out.push_str(&escape_field(arg));
            out.push('\n');
        }
        out
    }

    /// 解析线格式；版本行不符或转义非法返回 `None`（不猜、不兼容）。
    pub fn decode(text: &str) -> Option<Self> {
        let body = text.strip_suffix('\n')?;
        let mut lines = body.split('\n');
        if lines.next()? != PROTOCOL_VERSION {
            return None;
        }
        let cwd = unescape_field(lines.next()?)?;
        let mut args = Vec::new();
        for line in lines {
            args.push(unescape_field(line)?);
        }
        Some(Self { cwd, args })
    }
}

/// 字段内转义：反斜杠 / 换行 / 回车 / 制表符（中文与路径原样保留）。
fn escape_field(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

/// 字段反转义；遇到未知转义返回 `None`（宁可丢一次转发，也不要把乱码参数交给主实例）。
fn unescape_field(value: &str) -> Option<String> {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next()? {
            '\\' => out.push('\\'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            _ => return None,
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// 进程锁
// ---------------------------------------------------------------------------

/// 数据目录的独占锁。活到进程结束（或显式 Drop），期间别的实例拿不到。
pub struct InstanceLock {
    file: File,
}

/// 打开（或创建）锁文件，读写模式——读是为了写诊断内容，写是为了 Windows 的强制锁。
fn open_lock_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("打开实例锁 {} 失败：{error}", path.display()),
            )
        })
}

/// 试加整文件独占锁：`Ok(true)` = 拿到，`Ok(false)` = 已被别的实例持有。
fn try_lock_exclusive(file: &File) -> io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

impl InstanceLock {
    /// 尝试拿锁：`Ok(Some)` = 拿到（主实例），`Ok(None)` = 已被别的实例持有。
    ///
    /// 拿到后立刻把元数据写进锁文件（诊断用；写失败不影响互斥，只记一条告警）。
    pub fn try_acquire(path: &Path, metadata: LockMetadata) -> io::Result<Option<Self>> {
        let mut file = open_lock_file(path)?;
        if !try_lock_exclusive(&file).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("锁定实例锁 {} 失败：{error}", path.display()),
            )
        })? {
            return Ok(None);
        }
        let written = (|| -> io::Result<()> {
            file.set_len(0)?;
            file.seek(SeekFrom::Start(0))?;
            file.write_all(metadata.encode().as_bytes())?;
            file.flush()
        })();
        if let Err(error) = written {
            eprintln!("[instance] 写实例锁内容失败（不影响互斥）：{error}");
        }
        Ok(Some(Self {
            file,
        }))
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        // 解锁再关句柄：两步都做，退出路径上也不会把锁留给下一个实例（句柄关闭本身也会释放）。
        let _ = self.file.unlock();
    }
}

// ---------------------------------------------------------------------------
// 注册结果
// ---------------------------------------------------------------------------

/// 第二实例的转发结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Secondary {
    /// 请求是否成功送达主实例（写成功即算送达：协议不要求回执，见模块文档）。
    pub delivered: bool,
    /// 失败原因（`delivered == false` 时非空）。
    pub error: Option<String>,
    /// 从锁文件读到的主实例 pid（诊断用，可能拿不到）。
    pub primary_pid: Option<u32>,
    /// 本次尝试连的端点。
    pub endpoint: ActivationEndpoint,
}

/// 拿到锁的实例：持有进程锁，可选地监听激活连接。
pub struct Primary {
    /// 只持有不解锁：字段活到 Primary 析构，由 InstanceLock::drop 释放单实例锁。
    _lock: InstanceLock,
    /// 激活端点候选：绑定时逐个尝试，实际绑成功的是 [ActivationServer] 里的那个。
    endpoints: Vec<ActivationEndpoint>,
    server: Option<ActivationServer>,
}

impl Primary {
    /// 只拿锁、不监听（调用方想在 spawn core 前先占位时用）。
    pub fn try_acquire(data_dir: &Path) -> io::Result<Option<Self>> {
        std::fs::create_dir_all(data_dir).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("创建数据目录 {} 失败：{error}", data_dir.display()),
            )
        })?;
        // 锁文件里的诊断字段写首选端点；实际绑定的端点可能因不可写而落到后面的候选。
        let endpoint = activation_endpoint(data_dir);
        let metadata = LockMetadata::current(&endpoint.display());
        let Some(lock) = InstanceLock::try_acquire(&lock_file_path(data_dir), metadata)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            _lock: lock,
            endpoints: activation_endpoints(data_dir),
            server: None,
        }))
    }

    /// 起激活监听线程：每收到一次「第二次启动」就在监听线程里回调一次。
    ///
    /// 回调跑在独立线程里，别在回调里做阻塞 UI 的事——把事件塞进 channel 交给 UI 主线程。
    pub fn start_listener<F>(&mut self, on_activate: F) -> io::Result<()>
    where
        F: Fn(ActivationRequest) + Send + Sync + 'static,
    {
        if self.server.is_some() {
            return Ok(());
        }
        self.server = Some(ActivationServer::start(&self.endpoints, on_activate)?);
        Ok(())
    }

    /// 停监听（幂等）：关掉 socket / 管道，等监听线程退出。
    pub fn stop_listener(&mut self) {
        if let Some(mut server) = self.server.take() {
            server.stop();
        }
    }

}

impl Drop for Primary {
    fn drop(&mut self) {
        self.stop_listener();
        // `_lock` 字段在这里随之释放（InstanceLock::drop 解锁）。
    }
}

/// [acquire] 的结果。
pub enum Acquire {
    /// 本进程是主实例：继续启动，[Primary] 要活到进程结束。
    Primary(Primary),
    /// 已有主实例：参数已转发（或转发失败），调用方应当退出。
    Secondary(Secondary),
}

/// 单实例入口：拿到锁就起监听并返回 [Acquire::Primary]；
/// 拿不到锁就连接主实例转发参数并返回 [Acquire::Secondary]。
///
/// `args` 一般是 `std::env::args().collect()`，主实例通过回调拿到它。
pub fn acquire<F>(data_dir: &Path, args: Vec<String>, on_activate: F) -> io::Result<Acquire>
where
    F: Fn(ActivationRequest) + Send + Sync + 'static,
{
    if let Some(mut primary) = Primary::try_acquire(data_dir)? {
        // 监听起不来（端点全不可写）时不能把已经拿到的锁丢掉：那样第二次启动会
        // 成为第二个主实例，和本实例抢同一个 TDLib 数据库。锁继续持有，只是不能
        // 转交命令行 / 唤起窗口。
        if let Err(error) = primary.start_listener(on_activate) {
            eprintln!(
                "[instance] 绑定激活端点失败：{error}（单实例锁继续生效，第二次启动不会转交）"
            );
        }
        return Ok(Acquire::Primary(primary));
    }

    let request = ActivationRequest::from_process(args);
    let endpoints = activation_endpoints(data_dir);
    let mut delivered = false;
    let mut error = None;
    let mut endpoint = endpoints
        .first()
        .cloned()
        .unwrap_or_else(|| activation_endpoint(data_dir));
    for candidate in &endpoints {
        match imp::connect_and_send(candidate, request.encode().as_bytes()) {
            Ok(()) => {
                delivered = true;
                error = None;
                endpoint = candidate.clone();
                break;
            }
            Err(cause) => {
                endpoint = candidate.clone();
                error = Some(cause.to_string());
            }
        }
    }
    Ok(Acquire::Secondary(Secondary {
        delivered,
        error,
        primary_pid: read_lock_metadata(&lock_file_path(data_dir)).map(|metadata| metadata.pid),
        endpoint,
    }))
}

// ---------------------------------------------------------------------------
// 激活监听
// ---------------------------------------------------------------------------

/// 监听线程用的回调类型（跨连接共享，所以要 `Sync`）。
type Handler = Arc<dyn Fn(ActivationRequest) + Send + Sync + 'static>;

/// 激活监听线程：`Drop` 时一定会停并 join。
pub struct ActivationServer {
    endpoint: ActivationEndpoint,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ActivationServer {
    /// 按顺序绑定激活端点并起监听线程；首个绑定成功的端点生效，全部失败才返回 `Err`。
    pub fn start<F>(endpoints: &[ActivationEndpoint], on_activate: F) -> io::Result<Self>
    where
        F: Fn(ActivationRequest) + Send + Sync + 'static,
    {
        let mut last_error = None;
        let mut bound = None;
        for endpoint in endpoints {
            match imp::Listener::bind(endpoint) {
                Ok(listener) => {
                    bound = Some((endpoint.clone(), listener));
                    break;
                }
                Err(error) => last_error = Some(error),
            }
        }
        let Some((endpoint, listener)) = bound else {
            return Err(last_error.unwrap_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "没有可用的激活端点")
            }));
        };
        let handler: Handler = Arc::new(on_activate);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("tdeeeg-activation".to_string())
            .spawn(move || {
                if let Err(error) = listener.serve(worker_stop, handler) {
                    eprintln!("[instance] 激活监听退出：{error}");
                }
            })?;
        Ok(Self {
            endpoint,
            stop,
            thread: Some(thread),
        })
    }

    /// 停止监听（幂等）：置停止位 → 自连唤醒阻塞中的监听线程 → 等它退出。
    ///
    /// 单次唤醒可能正好撞在「上一个连接已派发、下一个监听实例还没建好」的空档上，
    /// 所以这里反复敲到线程自己退出为止（上限 [STOP_TIMEOUT]）。超时就放弃 join 直接返回：
    /// 监听线程是守护性的，进程退出时会被一起收走，**绝不能因为关不掉它把 UI 主线程挂住**。
    pub fn stop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        self.stop.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + STOP_TIMEOUT;
        while !thread.is_finished() && Instant::now() < deadline {
            imp::wake(&self.endpoint);
            std::thread::sleep(WAKE_RETRY_DELAY);
        }
        if thread.is_finished() {
            let _ = thread.join();
        }
    }

    /// 本次监听连的端点。
    pub fn endpoint(&self) -> &ActivationEndpoint {
        &self.endpoint
    }
}

impl Drop for ActivationServer {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---------------------------------------------------------------------------
// 平台层
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod imp {
    //! Windows：命名管道。`CreateNamedPipeW` 在 `Win32_System_Pipes` 下，本仓库 Cargo.toml
    //! 没开该 feature；为了不动全局依赖（也不引新 crate），这里只声明用到的 2 个 kernel32 函数。
    //! 错误码统一走 `io::Error::last_os_error()`，不单独声明 `GetLastError`。

    use super::*;
    use std::ffi::{c_void, OsStr};
    use std::io::Read;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
    use std::ptr;
    use std::time::Duration;

    type Handle = *mut c_void;

    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;
    const PIPE_BUFFER_BYTES: u32 = 64 * 1024;
    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    /// 客户端连上后服务端才调用 `ConnectNamedPipe` 的错误码（属成功）。
    const ERROR_PIPE_CONNECTED: i32 = 535;
    /// 客户端连上又立刻断开时的错误码（等价于「空连接」，也按连接成功处理）。
    const ERROR_NO_DATA: i32 = 232;
    /// 所有管道实例都在忙。
    const ERROR_PIPE_BUSY: i32 = 231;
    /// 客户端重试间隔与次数（给「服务端正在准备下一个实例」的窗口兜底）。
    const CLIENT_RETRY: usize = 40;
    const CLIENT_RETRY_DELAY: Duration = Duration::from_millis(10);

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(
            name: *const u16,
            open_mode: u32,
            pipe_mode: u32,
            max_instances: u32,
            out_buffer_size: u32,
            in_buffer_size: u32,
            default_timeout: u32,
            security_attributes: *const c_void,
        ) -> Handle;
        fn ConnectNamedPipe(pipe: Handle, overlapped: *mut c_void) -> i32;
    }

    /// 监听器：`bind` 时先建好「第一个实例」，之后 `serve` 循环为每个连接新建一个实例。
    pub struct Listener {
        name: String,
        pending: Option<File>,
    }

    impl Listener {
        pub fn bind(endpoint: &ActivationEndpoint) -> io::Result<Self> {
            let ActivationEndpoint::Pipe(name) = endpoint else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Windows 上的激活端点必须是命名管道",
                ));
            };
            let pending = create_pipe(name, true).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("创建激活命名管道 {name} 失败（可能已有实例在监听）：{error}"),
                )
            })?;
            Ok(Self {
                name: name.clone(),
                pending: Some(pending),
            })
        }

        pub fn serve(mut self, stop: Arc<AtomicBool>, handler: Handler) -> io::Result<()> {
            loop {
                let pipe = match self.pending.take() {
                    Some(pipe) => pipe,
                    None => create_pipe(&self.name, false)?,
                };
                if let Err(error) = connect_pipe(&pipe) {
                    if stop.load(Ordering::SeqCst) {
                        return Ok(());
                    }
                    // 单个实例连接失败不影响监听：丢掉这个实例，下一轮重开。
                    eprintln!("[instance] 激活管道连接失败：{error}");
                    continue;
                }
                if stop.load(Ordering::SeqCst) {
                    // 自己唤醒自己：停止信号已到，丢掉这个连接直接退出。
                    return Ok(());
                }
                let handler = Arc::clone(&handler);
                std::thread::spawn(move || handle_connection(pipe, &handler));
            }
        }
    }

    fn create_pipe(name: &str, first: bool) -> io::Result<File> {
        let name_wide: Vec<u16> = OsStr::new(name)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let open_mode = if first {
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            PIPE_ACCESS_DUPLEX
        };
        // SAFETY: name_wide 是以 NUL 结尾的 UTF-16 缓冲，调用期间一直存活；其余参数都是标量；
        // 最后一个参数传空指针表示默认安全属性。
        let handle = unsafe {
            CreateNamedPipeW(
                name_wide.as_ptr(),
                open_mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                PIPE_BUFFER_BYTES,
                PIPE_BUFFER_BYTES,
                0,
                ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 句柄由 CreateNamedPipeW 新建、归本函数所有，交给 File 独占持有（Drop 关句柄）。
        Ok(unsafe { File::from_raw_handle(handle as RawHandle) })
    }

    fn connect_pipe(pipe: &File) -> io::Result<()> {
        let handle = pipe.as_raw_handle() as Handle;
        // SAFETY: handle 是仍然有效的管道实例句柄；同步（非 OVERLAPPED）模式下传空指针。
        if unsafe { ConnectNamedPipe(handle, ptr::null_mut()) } != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(code) if code == ERROR_PIPE_CONNECTED || code == ERROR_NO_DATA => Ok(()),
            _ => Err(error),
        }
    }

    fn handle_connection(pipe: File, handler: &Handler) {
        let mut buffer = Vec::new();
        // 读满或到上限为止；客户端写完就关（不等回执），所以这里会读到 EOF。
        if pipe
            .take(MAX_REQUEST_BYTES as u64)
            .read_to_end(&mut buffer)
            .is_err()
        {
            return;
        }
        if let Some(request) = ActivationRequest::decode(&String::from_utf8_lossy(&buffer)) {
            handler(request);
        }
    }

    /// 第二实例：连主实例的管道并写一份请求。
    pub fn connect_and_send(endpoint: &ActivationEndpoint, payload: &[u8]) -> io::Result<()> {
        let ActivationEndpoint::Pipe(name) = endpoint else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Windows 上的激活端点必须是命名管道",
            ));
        };
        let mut last_error = None;
        for attempt in 0..CLIENT_RETRY {
            match OpenOptions::new().read(true).write(true).open(name) {
                Ok(mut pipe) => {
                    pipe.write_all(payload)?;
                    pipe.flush()?;
                    return Ok(());
                }
                Err(error) => {
                    let retry = matches!(
                        error.raw_os_error(),
                        Some(ERROR_PIPE_BUSY) | Some(ERROR_NO_DATA)
                    ) || error.kind() == io::ErrorKind::NotFound;
                    last_error = Some(error);
                    if !retry || attempt + 1 == CLIENT_RETRY {
                        break;
                    }
                    std::thread::sleep(CLIENT_RETRY_DELAY);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| io::Error::other(format!("连接激活管道 {name} 失败"))))
    }

    /// 唤醒阻塞在 `ConnectNamedPipe` 上的监听线程。
    pub fn wake(endpoint: &ActivationEndpoint) {
        if let ActivationEndpoint::Pipe(name) = endpoint {
            for _ in 0..CLIENT_RETRY {
                if OpenOptions::new().read(true).write(true).open(name).is_ok() {
                    return;
                }
                std::thread::sleep(CLIENT_RETRY_DELAY);
            }
        }
    }
}

#[cfg(unix)]
mod imp {
    //! Unix：域 socket（`flock` 锁由标准库负责，见模块文档）。

    use super::*;
    use std::io::Read;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::Duration;

    /// 读单次激活请求的超时：对端写完就关，正常情况下立刻 EOF；超时只是兜底。
    const READ_TIMEOUT: Duration = Duration::from_secs(5);

    pub struct Listener {
        listener: UnixListener,
        path: PathBuf,
    }

    impl Listener {
        pub fn bind(endpoint: &ActivationEndpoint) -> io::Result<Self> {
            let ActivationEndpoint::Socket(path) = endpoint else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Unix 上的激活端点必须是域 socket",
                ));
            };
            if let Some(dir) = path.parent() {
                std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(dir)
                    .map_err(|error| {
                        io::Error::new(
                            error.kind(),
                            format!("创建激活 socket 目录 {} 失败：{error}", dir.display()),
                        )
                    })?;
            }
            if path.exists() {
                // 残留判定：连得上 = 有活实例（锁没拿到但监听还在，属异常，别硬抢）；
                // 连不上 = 上次崩溃留下的死文件，可以删。
                if UnixStream::connect(path).is_ok() {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        format!("激活 socket 已有监听者：{}", path.display()),
                    ));
                }
                let _ = std::fs::remove_file(path);
            }
            let listener = UnixListener::bind(path).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("绑定激活 socket {} 失败：{error}", path.display()),
                )
            })?;
            // socket 权限 0600：同机其它用户不能连进来（激活通道只服务同用户的第二实例）。
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            Ok(Self {
                listener,
                path: path.clone(),
            })
        }

        pub fn serve(self, stop: Arc<AtomicBool>, handler: Handler) -> io::Result<()> {
            loop {
                match self.listener.accept() {
                    Ok((stream, _address)) => {
                        if stop.load(Ordering::SeqCst) {
                            break;
                        }
                        let handler = Arc::clone(&handler);
                        std::thread::spawn(move || handle_connection(stream, &handler));
                    }
                    Err(error) => {
                        if stop.load(Ordering::SeqCst) {
                            break;
                        }
                        if error.kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        return Err(error);
                    }
                }
            }
            Ok(())
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            // 只删自己 bind 出来的路径（构造成功后 self.path 一定属于本实例）。
            let _ = std::fs::remove_file(&self.path);
        }
    }

    fn handle_connection(stream: UnixStream, handler: &Handler) {
        let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
        let mut buffer = Vec::new();
        if stream
            .take(MAX_REQUEST_BYTES as u64)
            .read_to_end(&mut buffer)
            .is_err()
        {
            return;
        }
        if let Some(request) = ActivationRequest::decode(&String::from_utf8_lossy(&buffer)) {
            handler(request);
        }
    }

    /// 第二实例：连主实例的 socket 并写一份请求（写完即走，不等回执）。
    pub fn connect_and_send(endpoint: &ActivationEndpoint, payload: &[u8]) -> io::Result<()> {
        let ActivationEndpoint::Socket(path) = endpoint else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Unix 上的激活端点必须是域 socket",
            ));
        };
        let mut stream = UnixStream::connect(path).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("连接激活 socket {} 失败：{error}", path.display()),
            )
        })?;
        stream.write_all(payload)?;
        stream.flush()
    }

    /// 唤醒阻塞在 `accept` 上的监听线程。
    pub fn wake(endpoint: &ActivationEndpoint) {
        if let ActivationEndpoint::Socket(path) = endpoint {
            let _ = UnixStream::connect(path);
        }
    }
}
