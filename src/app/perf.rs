//! 调试模式（设置里连点版本号解锁的 `debug_mode`）HUD 的进程指标采样。
//!
//! 只读进程级数字：CPU 占用、常驻内存、帧率 / 帧耗时、运行时长。系统调用节流到
//! 500ms 一次；HUD 关闭时一次都不读。
//!
//! 平台实现：
//! - Windows：`GetProcessTimes`（CPU 时间）+ `GetProcessMemoryInfo`（工作集）；
//! - Linux：`/proc/self/schedstat`（累计 CPU 纳秒）+ `/proc/self/status`（VmRSS）；
//! - Android：`clock_gettime(CLOCK_PROCESS_CPUTIME_ID)`（累计 CPU 时间；失败回落
//!   `/proc/self/stat` / `getrusage`）+ `/proc/self/statm`（当前 RSS 页数 ×
//!   `sysconf(_SC_PAGESIZE)`；失败回落 `/proc/self/status` / `getrusage.ru_maxrss`）；
//! - macOS：`getrusage`（CPU 时间；内存用 ru_maxrss 峰值近似，未在真机验证）。

use std::time::{Duration, Instant};

/// 一次采样后的只读读数，由 `ui::layout::debug_hud` 画成两行灰字。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PerfStats {
    /// 进程 CPU 占用，按核心数归一到整机 0–100%。
    pub(crate) cpu_percent: f32,
    /// 进程常驻内存（字节）。
    pub(crate) mem_bytes: u64,
    /// 指数平滑后的帧耗时（毫秒）；FPS 由它反算。
    pub(crate) frame_ms: f32,
    /// 进程运行时长。
    pub(crate) uptime: Duration,
    /// 进程 id。
    pub(crate) pid: u32,
    /// 逻辑核心数（解释 CPU% 的基准）。
    pub(crate) cores: u32,
}

/// 两次系统采样之间的最小间隔（主循环空闲时是 5fps，500ms 一采足够）。
const SAMPLE_INTERVAL: Duration = Duration::from_millis(500);
/// 帧耗时的指数平滑系数：越小越稳，越大越跟手。
const FRAME_SMOOTHING: f32 = 0.15;
/// CPU 占用的指数平滑系数（0.5 ≈ 一秒多追上真实值）。
const CPU_SMOOTHING: f32 = 0.5;

/// 采样器：挂在 `App` 上，每帧 `tick`，HUD 打开时才有读数。
pub(crate) struct PerfMonitor {
    start: Instant,
    last_sample: Instant,
    /// 上一次采到的进程 CPU 累计时间；None = 没有基线（刚启动 / 刚打开 HUD）。
    last_cpu: Option<Duration>,
    last_cpu_at: Instant,
    frame_seen: bool,
    stats: PerfStats,
}

impl PerfMonitor {
    pub(crate) fn new() -> Self {
        let now = Instant::now();
        Self {
            start: now,
            last_sample: now,
            last_cpu: cpu_time(),
            last_cpu_at: now,
            frame_seen: false,
            stats: PerfStats {
                pid: std::process::id(),
                cores: std::thread::available_parallelism()
                    .map(|n| n.get() as u32)
                    .unwrap_or(0),
                ..PerfStats::default()
            },
        }
    }

    /// 每帧调用一次。`dt` 是本帧间隔（秒，egui 的 `stable_dt`），`enabled` = debug_mode。
    pub(crate) fn tick(&mut self, now: Instant, dt: f32, enabled: bool) {
        if !enabled {
            // HUD 关着就完全不采样；同时清空读数与 CPU 基线，重新打开后从下一次
            // 采样起算，不会把关闭期间的时间算成一次 CPU 尖峰。
            self.last_cpu = None;
            self.frame_seen = false;
            self.stats = PerfStats {
                pid: self.stats.pid,
                cores: self.stats.cores,
                ..PerfStats::default()
            };
            return;
        }
        if dt > 0.0 {
            let frame_ms = dt * 1000.0;
            if self.frame_seen {
                self.stats.frame_ms += (frame_ms - self.stats.frame_ms) * FRAME_SMOOTHING;
            } else {
                self.stats.frame_ms = frame_ms;
                self.frame_seen = true;
            }
        }
        self.stats.uptime = now.saturating_duration_since(self.start);
        if now.saturating_duration_since(self.last_sample) < SAMPLE_INTERVAL {
            return;
        }
        self.last_sample = now;
        if let Some(cpu) = cpu_time() {
            if let Some(prev) = self.last_cpu {
                let wall = now
                    .saturating_duration_since(self.last_cpu_at)
                    .as_secs_f32();
                if wall > 0.05 {
                    let used = cpu.saturating_sub(prev).as_secs_f32();
                    // 全部核心跑满 = 100%，和任务管理器的「进程 CPU」口径一致。
                    let total = used / wall * 100.0;
                    let normalized = if self.stats.cores > 0 {
                        total / self.stats.cores as f32
                    } else {
                        total
                    };
                    self.stats.cpu_percent += (normalized - self.stats.cpu_percent) * CPU_SMOOTHING;
                }
            }
            self.last_cpu = Some(cpu);
            self.last_cpu_at = now;
        }
        if let Some(bytes) = mem_bytes() {
            self.stats.mem_bytes = bytes;
        }
    }

    pub(crate) fn stats(&self) -> PerfStats {
        self.stats
    }
}

// ── Windows ────────────────────────────────────────────────────────────

#[cfg(windows)]
fn cpu_time() -> Option<Duration> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: 本进程伪句柄 + 四个栈上 FILETIME；API 只写这四个输出。
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
        .ok()?;
    }
    Some(filetime_duration(kernel) + filetime_duration(user))
}

/// FILETIME（100ns 刻度）→ Duration。
#[cfg(windows)]
fn filetime_duration(time: windows::Win32::Foundation::FILETIME) -> Duration {
    let ticks = ((time.dwHighDateTime as u64) << 32) | time.dwLowDateTime as u64;
    Duration::from_nanos(ticks.saturating_mul(100))
}

#[cfg(windows)]
fn mem_bytes() -> Option<u64> {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;

    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: counters 是栈上可写结构，size 就是它自己的大小；API 只写它。
    unsafe {
        GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size).ok()?;
    }
    Some(counters.WorkingSetSize as u64)
}

// ── Linux ──────────────────────────────────────────────────────────────

#[cfg(target_os = "linux")]
fn cpu_time() -> Option<Duration> {
    // schedstat 首字段是「累计在 CPU 上执行」的纳秒数，比 /proc/self/stat 的
    // jiffies 少一次 CLK_TCK 猜测。
    let text = std::fs::read_to_string("/proc/self/schedstat").ok()?;
    let ns: u64 = text.split_whitespace().next()?.parse().ok()?;
    Some(Duration::from_nanos(ns))
}

#[cfg(target_os = "linux")]
fn mem_bytes() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = text.lines().find(|line| line.starts_with("VmRSS:"))?;
    let kb: u64 = line["VmRSS:".len()..]
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(kb * 1024)
}

// ── Android ────────────────────────────────────────────────────────────

/// 解析 `/proc/self/statm` 的常驻页数（第二个字段）并换算成字节。
///
/// Android 15+ 的 16KB 页设备必须按系统实际页大小换算，不能写死 4096。
#[cfg(any(target_os = "android", test))]
fn android_parse_statm_rss(text: &str, page_size: u64) -> Option<u64> {
    let resident: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
    resident.checked_mul(page_size)
}

/// 从 `/proc/self/status` 的 `VmRSS:` 行解析常驻内存（字节）。
#[cfg(any(target_os = "android", test))]
fn android_parse_vmrss(text: &str) -> Option<u64> {
    let line = text.lines().find(|line| line.starts_with("VmRSS:"))?;
    let kb: u64 = line["VmRSS:".len()..]
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    kb.checked_mul(1024)
}

/// 解析 `/proc/self/stat` 的 utime + stime（field 14/15，单位 jiffy）为 CPU 时间。
///
/// comm 字段在括号里且可能包含空格 / 右括号，所以从最后一个 `)` 后开始数字段。
#[cfg(any(target_os = "android", test))]
fn android_parse_proc_stat_cpu(text: &str, ticks_per_sec: u64) -> Option<Duration> {
    let (_, tail) = text.rsplit_once(')')?;
    let mut fields = tail.split_whitespace();
    let _state = fields.next()?;
    // tail 从 field 3 (state) 开始；utime 是 field 14 → 跳过 11 个字段。
    let utime: u64 = fields.nth(10)?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    let ticks = utime.checked_add(stime)?;
    let hz = ticks_per_sec.max(1);
    Some(Duration::from_secs_f64(ticks as f64 / hz as f64))
}

#[cfg(target_os = "android")]
fn android_page_size() -> u64 {
    // SAFETY: sysconf 是只读查询；返回 <= 0 表示系统不支持该查询，回落常规 4KB。
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if size > 0 {
        size as u64
    } else {
        4096
    }
}

#[cfg(target_os = "android")]
fn android_rusage() -> Option<libc::rusage> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: RUSAGE_SELF 只写 usage 指向的结构；返回 0 表示成功。
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    if rc != 0 {
        return None;
    }
    // SAFETY: 上一行返回 0，结构已被内核填满。
    Some(unsafe { usage.assume_init() })
}

#[cfg(target_os = "android")]
fn cpu_time() -> Option<Duration> {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime 只写传入的 timespec；返回 0 表示成功。
    if unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) } == 0 {
        let secs = ts.tv_sec.max(0) as u64;
        let nanos = ts.tv_nsec.clamp(0, 999_999_999) as u32;
        return Some(Duration::new(secs, nanos));
    }
    // 老内核 / ROM 不支持进程 CPU 时钟时，从 /proc/self/stat 的 jiffies 兜底。
    if let Ok(text) = std::fs::read_to_string("/proc/self/stat") {
        // SAFETY: sysconf 是只读查询；失败按 Linux 常见 100Hz 处理。
        let raw_hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        let hz = if raw_hz > 0 { raw_hz as u64 } else { 100 };
        if let Some(cpu) = android_parse_proc_stat_cpu(&text, hz) {
            return Some(cpu);
        }
    }
    let usage = android_rusage()?;
    let secs = usage.ru_utime.tv_sec as f64
        + usage.ru_utime.tv_usec as f64 / 1_000_000.0
        + usage.ru_stime.tv_sec as f64
        + usage.ru_stime.tv_usec as f64 / 1_000_000.0;
    (secs.is_finite() && secs >= 0.0).then(|| Duration::from_secs_f64(secs))
}

#[cfg(target_os = "android")]
fn mem_bytes() -> Option<u64> {
    if let Ok(text) = std::fs::read_to_string("/proc/self/statm") {
        if let Some(bytes) = android_parse_statm_rss(&text, android_page_size()) {
            return Some(bytes);
        }
    }
    if let Ok(text) = std::fs::read_to_string("/proc/self/status") {
        if let Some(bytes) = android_parse_vmrss(&text) {
            return Some(bytes);
        }
    }
    // 部分 ROM 的 SELinux 策略会隐藏 /proc/self/*；getrusage 峰值 RSS 兜底（KiB）。
    let usage = android_rusage()?;
    let kb = usage.ru_maxrss.max(0) as u64;
    (kb > 0).then_some(kb.saturating_mul(1024))
}

// ── macOS ──────────────────────────────────────────────────────────────

#[cfg(target_os = "macos")]
fn cpu_time() -> Option<Duration> {
    let usage = self_usage()?;
    Some(Duration::from_secs_f64(
        timeval_secs(usage.ru_utime) + timeval_secs(usage.ru_stime),
    ))
}

#[cfg(target_os = "macos")]
fn mem_bytes() -> Option<u64> {
    // macOS 的 ru_maxrss 是「峰值常驻」字节数：没有免权限的当前 RSS 接口，
    // 调试 HUD 用峰值近似（只在真机调参时参考，未在真机验证）。
    Some(self_usage()?.ru_maxrss as u64)
}

#[cfg(target_os = "macos")]
fn self_usage() -> Option<libc::rusage> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: RUSAGE_SELF 只写 usage 指向的结构；返回 0 表示成功。
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    if rc != 0 {
        return None;
    }
    // SAFETY: 上一行返回 0，结构已被内核填满。
    Some(unsafe { usage.assume_init() })
}

#[cfg(target_os = "macos")]
fn timeval_secs(tv: libc::timeval) -> f64 {
    tv.tv_sec as f64 + tv.tv_usec as f64 / 1_000_000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_statm_rss_uses_actual_page_size() {
        // Android 15+ 的 16KB 页设备：同样页数必须是 4KB 设备的 4 倍。
        assert_eq!(
            android_parse_statm_rss("10000 2500 800 1 0 900 0\n", 4096),
            Some(2500 * 4096)
        );
        assert_eq!(
            android_parse_statm_rss("10000 2500 800 1 0 900 0\n", 16384),
            Some(2500 * 16384)
        );
        assert_eq!(android_parse_statm_rss("", 4096), None);
    }

    #[test]
    fn android_vmrss_parses_kilobytes() {
        let status = "Name:\ttdeeeg\nState:\tR (running)\nVmRSS:\t  128456 kB\n";
        assert_eq!(android_parse_vmrss(status), Some(128_456 * 1024));
        assert_eq!(android_parse_vmrss("Name:\ttdeeeg\n"), None);
    }

    #[test]
    fn android_proc_stat_cpu_handles_spaces_and_closing_paren_in_comm() {
        // comm = "my (app) name"，字段 3 起是 R S 1 ...；utime=120, stime=80（100Hz）。
        let mut fields = vec![
            "R", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "120", "80",
        ];
        fields.extend(["0"; 20]);
        let stat = format!("1234 (my (app) name) {}", fields.join(" "));
        assert_eq!(
            android_parse_proc_stat_cpu(&stat, 100),
            Some(Duration::from_secs(2))
        );
        assert_eq!(android_parse_proc_stat_cpu("garbage", 100), None);
    }
}

// ── 其它平台 ────────────────────────────────────────────────────────────

#[cfg(not(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_os = "macos"
)))]
fn cpu_time() -> Option<Duration> {
    None
}

#[cfg(not(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_os = "macos"
)))]
fn mem_bytes() -> Option<u64> {
    None
}
