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
//! 「有没有实例在跑」永远由**能不能拿到锁**判定，见 [is_instance_running]。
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
#[cfg(any(unix, test))]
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
#[cfg(any(windows, test))]
pub fn pipe_name(data_dir: &Path) -> String {
    format!(r"\\.\pipe\{}", activation_name(data_dir))
}

/// Unix 激活 socket 的候选落点，按优先级排列：
/// `$XDG_RUNTIME_DIR` → `<data_dir>/run/` → `<tmp>/tdeeeg/`。
///
/// 后两个是回退：`XDG_RUNTIME_DIR` 未设置（macOS 常态、部分 Linux 会话）时用数据目录；
/// 数据目录路径太长（macOS 的 `~/Library/Application Support/...` 容易顶到 `sun_path` 上限）
/// 时才退到临时目录。
#[cfg(any(unix, test))]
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
#[cfg(any(unix, test))]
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
#[cfg(any(windows, test))]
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

/// 数据目录当前是否已有实例在跑：**试一次拿锁**，拿到就说明没有实例（随后立刻释放）。
///
/// 这是唯一可靠的判定方式：锁文件常驻磁盘，存在不等于有实例；而 Windows 上锁内容
/// 在持锁期间根本读不到，只能靠锁本身。安装器 / 升级流程用它判断「要不要提示关闭应用」。
pub fn is_instance_running(data_dir: &Path) -> bool {
    let path = lock_file_path(data_dir);
    if !path.exists() {
        return false;
    }
    // 只试锁，**不写**任何内容：探测不应该改掉主实例留下的诊断信息。
    let Ok(file) = open_lock_file(&path) else {
        // 打不开锁文件（权限/占用）时按「有实例」处理：宁可让安装器提示，也别双开写坏数据库。
        return true;
    };
    match try_lock_exclusive(&file) {
        // 拿到了 = 原本没人持锁；file 在这里 drop，锁立刻释放，不会把「探测」变成「占位」。
        Ok(true) => false,
        Ok(false) => true,
        Err(_) => true,
    }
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
    path: PathBuf,
    metadata: LockMetadata,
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
            path: path.to_path_buf(),
            metadata,
        }))
    }

    /// 锁文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 本次启动写进锁文件的元数据。
    pub fn metadata(&self) -> &LockMetadata {
        &self.metadata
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
    lock: InstanceLock,
    endpoint: ActivationEndpoint,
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
        let endpoint = activation_endpoint(data_dir);
        let metadata = LockMetadata::current(&endpoint.display());
        let Some(lock) = InstanceLock::try_acquire(&lock_file_path(data_dir), metadata)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            lock,
            endpoint,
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
        self.server = Some(ActivationServer::start(self.endpoint.clone(), on_activate)?);
        Ok(())
    }

    /// 停监听（幂等）：关掉 socket / 管道，等监听线程退出。
    pub fn stop_listener(&mut self) {
        if let Some(mut server) = self.server.take() {
            server.stop();
        }
    }

    /// 是否正在监听激活连接。
    pub fn is_listening(&self) -> bool {
        self.server.is_some()
    }

    /// 激活端点。
    pub fn endpoint(&self) -> &ActivationEndpoint {
        &self.endpoint
    }

    /// 锁文件路径。
    pub fn lock_path(&self) -> &Path {
        self.lock.path()
    }
}

impl Drop for Primary {
    fn drop(&mut self) {
        self.stop_listener();
        // `lock` 字段在这里随之释放（InstanceLock::drop 解锁）。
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
        primary.start_listener(on_activate)?;
        return Ok(Acquire::Primary(primary));
    }

    let endpoint = activation_endpoint(data_dir);
    let request = ActivationRequest::from_process(args);
    let (delivered, error) = match imp::connect_and_send(&endpoint, request.encode().as_bytes()) {
        Ok(()) => (true, None),
        Err(error) => (false, Some(error.to_string())),
    };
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
    /// 绑定端点并起监听线程。绑定失败会以 `Err` 返回（调用方据此放弃「主实例」身份）。
    pub fn start<F>(endpoint: ActivationEndpoint, on_activate: F) -> io::Result<Self>
    where
        F: Fn(ActivationRequest) + Send + Sync + 'static,
    {
        let listener = imp::Listener::bind(&endpoint)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;
    use std::sync::mpsc;
    use std::time::Duration;

    /// 每次测试一个独立临时目录（同一进程内并发跑也不撞）。
    fn temp_data_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tdeeeg-instance-{label}-{}-{unique}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("创建测试目录");
        dir
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    // ---------- SHA-256 ----------

    #[test]
    fn sha256_matches_fips_vectors() {
        // FIPS 180-4 / NIST 官方示例向量。
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            hex(&sha256(b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu")),
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1"
        );
    }

    #[test]
    fn sha256_one_million_a() {
        let digest = sha256(&vec![b'a'; 1_000_000]);
        assert_eq!(
            hex(&digest),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn sha256_padding_boundaries() {
        // 55/56 是「长度字段跨不跨块」的分界，63/64/65、119/120 是缓冲边界。
        let cases: [(usize, &str); 8] = [
            (
                55,
                "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318",
            ),
            (
                56,
                "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a",
            ),
            (
                63,
                "7d3e74a05d7db15bce4ad9ec0658ea98e3f06eeecf16b4c6fff2da457ddc2f34",
            ),
            (
                64,
                "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb",
            ),
            (
                65,
                "635361c48bb9eab14198e76ea8ab7f1a41685d6ad62aa9146d301d4f17eb0ae0",
            ),
            (
                119,
                "31eba51c313a5c08226adf18d4a359cfdfd8d2e816b13f4af952f7ea6584dcfb",
            ),
            (
                120,
                "2f3d335432c70b580af0e8e1b3674a7c020d683aa5f73aaaedfdc55af904c21c",
            ),
            (
                129,
                "c12cb024a2e5551cca0e08fce8f1c5e314555cc3fef6329ee994a3db752166ae",
            ),
        ];
        for (len, expected) in cases {
            let data = vec![b'a'; len];
            assert_eq!(hex(&sha256(&data)), expected, "长度 {len} 的摘要不符");
        }
        assert_eq!(
            hex(&sha256(b"a")),
            "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb"
        );
    }

    // ---------- 命名 ----------

    #[test]
    fn instance_id_is_stable_and_short() {
        let dir = Path::new("/var/lib/tdeeeg");
        let id = instance_id(dir);
        assert_eq!(id.len(), 8, "实例号必须是 8 个 hex 字符");
        assert!(id
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase()));
        assert_eq!(id, instance_id(dir), "同一路径必须稳定");
        assert_ne!(id, instance_id(Path::new("/var/lib/tdeeeg-other")));
        assert_eq!(activation_name(dir), format!("tdeeeg-{id}"));
    }

    #[test]
    fn instance_id_ignores_trailing_separator() {
        let base = temp_data_dir("trailing");
        let with_separator =
            PathBuf::from(format!("{}{}", base.display(), std::path::MAIN_SEPARATOR));
        assert_eq!(instance_id(&base), instance_id(&with_separator));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn instance_id_distinguishes_data_dirs() {
        let first = temp_data_dir("dir-a");
        let second = temp_data_dir("dir-b");
        assert_ne!(instance_id(&first), instance_id(&second));
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    #[test]
    fn lock_file_lives_in_data_dir() {
        let dir = temp_data_dir("lockpath");
        assert_eq!(lock_file_path(&dir), dir.join(".instance.lock"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pipe_name_uses_pipe_namespace_and_instance_id() {
        let dir = temp_data_dir("pipe");
        let name = pipe_name(&dir);
        assert!(name.starts_with(r"\\.\pipe\tdeeeg-"), "实际：{name}");
        assert_eq!(
            name,
            format!(r"\\.\pipe\tdeeeg-{}", instance_id(&dir)),
            "管道名必须只由数据目录派生"
        );
        assert_eq!(pipe_endpoint(&dir), ActivationEndpoint::Pipe(name));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn socket_path_prefers_xdg_runtime_dir() {
        let dir = temp_data_dir("sock-xdg");
        let runtime = Path::new("/run/user/1000");
        let tmp = Path::new("/tmp");
        let chosen = choose_socket_path(socket_path_candidates(&dir, Some(runtime), tmp));
        assert_eq!(
            chosen,
            runtime.join(format!("{}.sock", activation_name(&dir)))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn socket_path_falls_back_to_data_dir_run() {
        let dir = temp_data_dir("sock-data");
        let tmp = Path::new("/tmp");
        let chosen = choose_socket_path(socket_path_candidates(&dir, None, tmp));
        assert_eq!(
            chosen,
            dir.join("run")
                .join(format!("{}.sock", activation_name(&dir)))
        );
        // 空的 XDG_RUNTIME_DIR 视同未设置。
        let chosen = choose_socket_path(socket_path_candidates(&dir, Some(Path::new("")), tmp));
        assert!(
            chosen.starts_with(dir.join("run")),
            "实际：{}",
            chosen.display()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn socket_path_skips_paths_that_are_too_long() {
        let long = PathBuf::from("/very").join("x".repeat(UNIX_SOCKET_PATH_MAX));
        let dir = long.join("data");
        let runtime = Path::new("/run/user/1000");
        let tmp = Path::new("/tmp");
        let chosen = choose_socket_path(socket_path_candidates(&dir, Some(runtime), tmp));
        // XDG 候选本身够短，仍应优先用它。
        assert_eq!(
            chosen,
            runtime.join(format!("{}.sock", activation_name(&dir)))
        );

        // 只剩超长候选时返回最后一个（调用方 bind 会报错，但不会悄悄截断）。
        let only_long = vec![dir.join("run").join("a.sock")];
        assert_eq!(choose_socket_path(only_long.clone()), only_long[0]);
    }

    #[test]
    fn socket_path_uses_tmp_when_data_dir_is_long() {
        let deep = PathBuf::from("/data").join("n".repeat(UNIX_SOCKET_PATH_MAX));
        let tmp = Path::new("/tmp");
        let chosen = choose_socket_path(socket_path_candidates(&deep, None, tmp));
        assert!(chosen.starts_with(tmp), "实际：{}", chosen.display());
        assert_eq!(
            chosen,
            tmp.join("tdeeeg")
                .join(format!("{}.sock", activation_name(&deep)))
        );
    }

    // ---------- 锁文件元数据 ----------

    #[test]
    fn lock_metadata_roundtrip() {
        let metadata = LockMetadata {
            pid: 4321,
            exe: r"C:\Program Files\tdeeeg\tdeeeg.exe".to_string(),
            activation: "tdeeeg-0a1b2c3d".to_string(),
            started_at: 1_764_000_000,
        };
        let encoded = metadata.encode();
        assert!(encoded.starts_with('{') && encoded.ends_with('}'));
        assert!(!encoded.contains('\n'), "锁文件内容必须是单行");
        assert_eq!(LockMetadata::decode(&encoded), Some(metadata));
    }

    #[test]
    fn lock_metadata_escapes_quotes_and_control_chars() {
        let metadata = LockMetadata {
            pid: 1,
            exe: "a\"b\\c\nd".to_string(),
            activation: "tdeeeg-ffffffff".to_string(),
            started_at: 0,
        };
        let decoded = LockMetadata::decode(&metadata.encode()).expect("应能解回");
        assert_eq!(decoded.exe, metadata.exe);
    }

    #[test]
    fn lock_metadata_rejects_garbage() {
        assert_eq!(LockMetadata::decode(""), None);
        assert_eq!(LockMetadata::decode("not json"), None);
        // 没有 pid 就没有「谁是主实例」的信息，按不可用处理。
        assert_eq!(LockMetadata::decode("{\"exe\":\"x\"}"), None);
        // pid 够解析就算可用，其余字段缺失按空值。
        let partial = LockMetadata::decode("{\"pid\":7}").expect("应能解析");
        assert_eq!(partial.pid, 7);
        assert_eq!(partial.exe, "");
        assert_eq!(partial.started_at, 0);
    }

    #[test]
    fn is_instance_running_tracks_lock_owner() {
        let dir = temp_data_dir("running");
        assert!(!is_instance_running(&dir), "没有任何实例时应当返回 false");

        let mut primary = Primary::try_acquire(&dir)
            .expect("拿锁不应出错")
            .expect("应当是主实例");
        let endpoint = primary.endpoint().clone();
        assert!(is_instance_running(&dir), "主实例持锁期间必须返回 true");
        // 探测不能把主实例的锁抢走：主实例的端点仍然活着。
        primary.start_listener(|_| {}).expect("启动监听");
        assert!(is_instance_running(&dir));

        drop(primary);
        assert!(!is_instance_running(&dir), "主实例退出后应当返回 false");
        assert_eq!(endpoint, activation_endpoint(&dir), "端点必须稳定");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trailing_separator_variants_share_one_instance_id() {
        let base = temp_data_dir("sep-variants");
        let separator = std::path::MAIN_SEPARATOR;
        let variants = [
            PathBuf::from(format!("{}{separator}", base.display())),
            PathBuf::from(format!("{}{separator}{separator}", base.display())),
            base.clone(),
        ];
        let expected = instance_id(&base);
        for variant in variants {
            assert_eq!(
                instance_id(&variant),
                expected,
                "{} 应当与 {} 算出同一个实例号",
                variant.display(),
                base.display()
            );
        }
        #[cfg(windows)]
        {
            // Windows 路径大小写不敏感：大小写不同的同一目录必须同源。
            let upper = PathBuf::from(base.to_string_lossy().to_ascii_uppercase());
            assert_eq!(instance_id(&upper), expected);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    // ---------- 转发请求 ----------

    #[test]
    fn activation_request_roundtrip() {
        let request = ActivationRequest::new(
            "/home/user/project",
            vec![
                "tdeeeg".to_string(),
                "--open".to_string(),
                "带 空格 与中文".to_string(),
                String::new(),
            ],
        );
        let encoded = request.encode();
        assert!(encoded.starts_with(PROTOCOL_VERSION));
        assert!(encoded.ends_with('\n'));
        assert_eq!(ActivationRequest::decode(&encoded), Some(request));
    }

    #[test]
    fn activation_request_escapes_line_breaks() {
        let request = ActivationRequest::new(
            "cwd\nwith\nbreaks",
            vec!["a\tb".to_string(), "c\\d".to_string()],
        );
        let encoded = request.encode();
        assert_eq!(
            encoded.lines().count(),
            4,
            "转义后字段不能把行拆开：{encoded:?}"
        );
        assert_eq!(ActivationRequest::decode(&encoded), Some(request));
    }

    #[test]
    fn activation_request_rejects_bad_input() {
        assert_eq!(ActivationRequest::decode(""), None);
        assert_eq!(ActivationRequest::decode("tdeeeg-activate 2\ncwd\n"), None);
        assert_eq!(
            ActivationRequest::decode("tdeeeg-activate 1\ncwd"),
            None,
            "缺少结尾换行"
        );
        assert_eq!(
            ActivationRequest::decode("tdeeeg-activate 1\nbad\\xescape\n"),
            None
        );
    }

    #[test]
    fn activation_request_allows_empty_args() {
        let request = ActivationRequest::new("/tmp", Vec::new());
        assert_eq!(ActivationRequest::decode(&request.encode()), Some(request));
    }

    // ---------- 进程锁 ----------

    #[test]
    fn lock_is_exclusive_and_released_on_drop() {
        let dir = temp_data_dir("lock");
        let path = lock_file_path(&dir);
        let metadata = LockMetadata {
            pid: 1,
            exe: "exe".to_string(),
            activation: "tdeeeg-00000000".to_string(),
            started_at: 0,
        };

        let first = InstanceLock::try_acquire(&path, metadata.clone())
            .expect("加锁不应出错")
            .expect("第一次应当拿到锁");
        assert_eq!(first.path(), path.as_path());
        assert_eq!(first.metadata(), &metadata);
        // 锁内容已经落到文件里。Unix 的 flock 是 advisory，别的句柄照常可读；
        // Windows 的 LockFileEx 是强制锁，锁住整文件期间任何其它句柄都读不到（见模块文档）。
        #[cfg(unix)]
        assert_eq!(read_lock_metadata(&path), Some(metadata.clone()));
        #[cfg(windows)]
        assert_eq!(
            read_lock_metadata(&path),
            None,
            "Windows 强制锁期间读不到锁内容（预期行为，不是 bug）"
        );

        assert!(
            InstanceLock::try_acquire(
                &path,
                LockMetadata {
                    pid: 2,
                    ..metadata.clone()
                }
            )
            .expect("加锁不应出错")
            .is_none(),
            "同一数据目录的第二个实例必须拿不到锁"
        );

        drop(first);
        assert!(
            InstanceLock::try_acquire(&path, LockMetadata { pid: 3, ..metadata })
                .expect("加锁不应出错")
                .is_some(),
            "前一个实例释放后应能重新拿到锁"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_requires_existing_directory() {
        let dir = temp_data_dir("lock-missing").join("nested");
        let about_dir = LockMetadata {
            pid: 1,
            exe: String::new(),
            activation: String::new(),
            started_at: 0,
        };
        let result = InstanceLock::try_acquire(&lock_file_path(&dir), about_dir);
        match result {
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::NotFound),
            Ok(_) => panic!("目录不存在时应当报错"),
        }
    }

    // ---------- 端到端：主实例 + 第二实例 ----------

    #[test]
    fn second_instance_forwards_args_to_primary() {
        let dir = temp_data_dir("forward");
        let (sender, receiver) = mpsc::channel::<ActivationRequest>();

        let mut primary = Primary::try_acquire(&dir)
            .expect("拿锁不应出错")
            .expect("第一个实例应当是主实例");
        assert!(!primary.is_listening());
        primary
            .start_listener(move |request| {
                let _ = sender.send(request);
            })
            .expect("启动监听");
        assert!(primary.is_listening());

        let args = vec![
            "tdeeeg".to_string(),
            "--open-chat".to_string(),
            "42".to_string(),
        ];
        let secondary = match acquire(&dir, args.clone(), |_| {}).expect("第二实例不应报错")
        {
            Acquire::Secondary(secondary) => secondary,
            Acquire::Primary(_) => panic!("锁被占着时不能再成为主实例"),
        };
        assert!(secondary.delivered, "转发失败：{:?}", secondary.error);
        // pid 只是诊断字段：能不能读到取决于平台锁语义，但「读到的值」必须与文件一致。
        assert_eq!(
            secondary.primary_pid,
            read_lock_metadata(&lock_file_path(&dir)).map(|metadata| metadata.pid)
        );
        #[cfg(unix)]
        assert_eq!(secondary.primary_pid, Some(std::process::id()));

        let request = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("主实例应当收到转发请求");
        assert_eq!(request.args, args);

        drop(primary);
        // 主实例退出后锁与端点都必须立刻可用。
        let rebuilt = Primary::try_acquire(&dir)
            .expect("拿锁不应出错")
            .expect("主实例退出后应当能重新成为主实例");
        drop(rebuilt);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn acquire_reports_secondary_without_primary() {
        let dir = temp_data_dir("no-primary");
        // 锁被占、但端点没有监听者：必须报告「没送达」，而不是假装成功。
        let holder = Primary::try_acquire(&dir)
            .expect("拿锁不应出错")
            .expect("应当是主实例");
        assert!(!holder.is_listening());

        let secondary = match acquire(&dir, vec!["x".to_string()], |_| {}).expect("不应报错") {
            Acquire::Secondary(secondary) => secondary,
            Acquire::Primary(_) => panic!("锁被占着时不能再成为主实例"),
        };
        assert!(!secondary.delivered);
        assert!(secondary.error.is_some(), "失败必须带原因");
        assert_eq!(
            secondary.primary_pid,
            read_lock_metadata(&lock_file_path(&dir)).map(|metadata| metadata.pid)
        );
        drop(holder);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn primary_drop_stops_listener_and_releases_endpoint() {
        let dir = temp_data_dir("drop");
        let mut primary = Primary::try_acquire(&dir)
            .expect("拿锁不应出错")
            .expect("应当是主实例");
        primary.start_listener(|_| {}).expect("启动监听");
        let endpoint = primary.endpoint().clone();
        primary.stop_listener();
        assert!(!primary.is_listening(), "stop_listener 后不应还在监听");
        // 幂等：再停一次不报错。
        primary.stop_listener();
        drop(primary);

        // 端点已经释放：新的主实例可以重新绑定同一端点。
        let mut rebuilt = Primary::try_acquire(&dir)
            .expect("拿锁不应出错")
            .expect("应当能重建主实例");
        assert_eq!(rebuilt.endpoint(), &endpoint);
        rebuilt.start_listener(|_| {}).expect("重新启动监听");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn acquire_returns_primary_on_empty_directory() {
        let dir = temp_data_dir("primary");
        let primary =
            match acquire(&dir, vec!["tdeeeg".to_string()], |_| {}).expect("不应报错") {
                Acquire::Primary(primary) => primary,
                Acquire::Secondary(_) => panic!("空数据目录应当是主实例"),
            };
        assert!(primary.is_listening(), "acquire 拿到的主实例必须已在监听");
        assert_eq!(primary.lock_path(), lock_file_path(&dir).as_path());
        drop(primary);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
