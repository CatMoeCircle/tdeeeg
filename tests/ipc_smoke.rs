#![cfg(feature = "dual-process")]

//! P1 跨进程冒烟验收：真实 tdeeeg-core 子进程 + tdeeeg-ipc 控制面，不依赖 TDLib 账号。
//!
//! 主链路（对齐 docs/multiprocess/02-ipc-protocol.md §3 与 04-lifecycle-supervision.md §2）：
//! UI 先 local::bind，core 用 local::connect_retry 连上 → core 发 HELLO → UI 校验并回 HELLO_ACK
//! → PING/PONG → SHUTDOWN(graceful=true) → core 退出码 0。第二个测试覆盖握手被拒
//! （HELLO_ACK accepted=false）时 core 以非 0 退出。
//!
//! 几个和任务书字面不一样的落地说明（以仓库实现为准）：
//! - argv：src/bin/tdeeeg_core.rs 的 Args::parse 认的是 "--ipc <name>"，没有 "--ipc-name"。
//!   传 "--ipc-name" 会被当成未知开关忽略，随后因为缺少 "--ipc" 直接退出 3；这里按实现传 --ipc。
//! - "--tdlib-trace off"：解析器显式吞掉该开关的取值（core 不消费），保留传入是为了对齐 04 §2.1 的 argv 契约。
//! - CARGO_BIN_EXE_tdeeeg-core：tdeeeg-core 是 required-features = ["dual-process"] 的 bin，
//!   "cargo test --features dual-process" 正常会为集成测试导出它；万一拿不到（老 cargo / 直接跑测试二进制），
//!   回退到 target/{debug,release}/tdeeeg-core[.exe] 查找；仍然找不到就打印原因并 return 跳过
//!   （不用 ignore 属性：没有 core 的环境是「本机不具备条件」，不是「测试被禁用」）。
//! - 临时目录 / 命名管道（Unix 是 socket 文件）与子进程都由 CoreRun::drop 收尾，断言 panic 也不会留孤儿。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tdeeeg_ipc::frame::Frame;
use tdeeeg_ipc::local::{self, LocalTransport};
use tdeeeg_ipc::message::{
    Hello, HelloAck, Message, Role, Shutdown, KIND_HELLO, KIND_HELLO_ACK, KIND_PING, KIND_PONG,
    KIND_SHUTDOWN, PROTOCOL_VERSION,
};
use tdeeeg_ipc::transport::Transport;

/// 测试固定传入的构建标识：core 只在 HELLO 里回显、在 HELLO_ACK 里比对，
/// 不依赖 build.rs 注入的真实 build id（冒烟不需要同源构建）。
const TEST_BUILD_ID: &str = "0.1.0+ipc-smoke";
/// HELLO_ACK 里的实例代号：P1 不启用数据面，这里固定 7 只为断言握手字段被原样回显。
const ACK_EPOCH: u32 = 7;
/// accept 兜底：契约 02 §2.3 给 UI 的是 10s，冒烟收紧到 5s，失败要快。
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(5);
/// 测试侧等 HELLO：core 进程冷启动 + connect_retry（最多 3s）之后再发 HELLO，5s 留足余量。
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// 02 §5：PING/PONG 2s 一轮，测试侧 2s 没 PONG 即失败。
const PONG_TIMEOUT: Duration = Duration::from_secs(2);
/// SHUTDOWN 后的退出预算（04 §2.1：正常收尾应远小于 5s）。
const EXIT_TIMEOUT: Duration = Duration::from_secs(5);
/// 握手被拒后 core 应在 3s 内退出；5s 是整体退出预算。
const REJECT_EXIT_TIMEOUT: Duration = Duration::from_secs(3);

/// 主链路：UI bind+accept → HELLO → HELLO_ACK → PING/PONG → SHUTDOWN → 退出码 0。
#[test]
fn test_core_process_handshake_and_shutdown() {
    let Some(core_exe) = core_executable() else {
        eprintln!("跳过 test_core_process_handshake_and_shutdown：未找到 tdeeeg-core。需要 cargo test --features dual-process（或用该 feature 先构建 target/debug）");
        return;
    };

    let suffix = unique_suffix("handshake");
    let endpoint = endpoint_name(&suffix);
    let data_dir = temp_data_dir(&suffix);
    let mut run = CoreRun::new(data_dir, &endpoint);

    let listener = local::bind(&endpoint)
        .unwrap_or_else(|error| panic!("绑定控制面端点 {endpoint} 失败: {error}"));
    let app_dir = app_dir();
    run.spawn(&core_exe, &endpoint, &app_dir);

    let transport = listener
        .accept_timeout(ACCEPT_TIMEOUT)
        .unwrap_or_else(|error| panic!("等待 core 连接时 accept 失败: {error}"))
        .unwrap_or_else(|| {
            panic!(
                "core 未在 {ACCEPT_TIMEOUT:?} 内连上控制面 {endpoint}（子进程 pid={}）",
                run.child_pid()
            )
        });

    expect_hello(&transport, run.child_pid(), "主链路");
    // 回 HELLO_ACK：accepted=true、epoch=7、build_id 回显测试传入值、pid 是本测试进程（UI 角色）。
    send_hello_ack(&transport, true, "", TEST_BUILD_ID, ACK_EPOCH);

    // PING → PONG：core 的 serve 循环收到 PING 立刻回 PONG。
    send_frame(&transport, KIND_PING, Vec::new());
    let pong = expect_frame(&transport, KIND_PONG, PONG_TIMEOUT, "PONG");
    assert!(
        pong.payload.is_empty(),
        "PONG payload 必须为空，实际 {} 字节",
        pong.payload.len()
    );

    // SHUTDOWN：graceful=true 走正常收尾（先停 client 再退出，02 §5 / 04 §2.1）。
    let shutdown = Message::Shutdown(Shutdown { graceful: true })
        .encode_payload()
        .unwrap_or_else(|error| panic!("SHUTDOWN 编码失败: {error}"));
    send_frame(&transport, KIND_SHUTDOWN, shutdown);

    let status = run
        .wait_exit(EXIT_TIMEOUT)
        .unwrap_or_else(|| panic!("SHUTDOWN 后 {EXIT_TIMEOUT:?} 内 core 没有退出"));
    assert_eq!(
        status.code(),
        Some(0),
        "SHUTDOWN(graceful=true) 后 core 退出码必须是 0，实际 {status:?}"
    );

    // transport / listener / run 在函数结束时按声明逆序 drop：连接先关，再杀/收尸并清理临时文件。
}

/// 握手被拒：UI 模拟 build_id 不匹配回 accepted=false，core 应立即以非 0 退出（启动失败码 3）。
#[test]
fn test_core_process_handshake_rejected_on_build_id_mismatch() {
    let Some(core_exe) = core_executable() else {
        eprintln!("跳过 test_core_process_handshake_rejected_on_build_id_mismatch：未找到 tdeeeg-core。需要 cargo test --features dual-process（或用该 feature 先构建 target/debug）");
        return;
    };

    let suffix = unique_suffix("reject");
    let endpoint = endpoint_name(&suffix);
    let data_dir = temp_data_dir(&suffix);
    let mut run = CoreRun::new(data_dir, &endpoint);

    let listener = local::bind(&endpoint)
        .unwrap_or_else(|error| panic!("绑定控制面端点 {endpoint} 失败: {error}"));
    let app_dir = app_dir();
    run.spawn(&core_exe, &endpoint, &app_dir);

    let transport = listener
        .accept_timeout(ACCEPT_TIMEOUT)
        .unwrap_or_else(|error| panic!("等待 core 连接时 accept 失败: {error}"))
        .unwrap_or_else(|| {
            panic!(
                "core 未在 {ACCEPT_TIMEOUT:?} 内连上控制面 {endpoint}（子进程 pid={}）",
                run.child_pid()
            )
        });

    // HELLO 本身是合法的：拒绝只发生在 HELLO_ACK（02 §3.2 rejected 分支）。
    expect_hello(&transport, run.child_pid(), "拒绝链路");

    send_hello_ack(
        &transport,
        false,
        "build_id 不匹配：拒绝连接（ipc_smoke 冒烟测试模拟）",
        "0.1.0+ipc-smoke-mismatch",
        0,
    );

    let status = run.wait_exit(REJECT_EXIT_TIMEOUT).unwrap_or_else(|| {
        panic!("HELLO_ACK accepted=false 后 {REJECT_EXIT_TIMEOUT:?} 内 core 没有退出（握手拒绝必须走启动失败路径）")
    });
    assert!(
        !status.success(),
        "握手被拒后 core 必须以非 0 退出，实际 {status:?}"
    );
}

/// 查找 tdeeeg-core 可执行文件：CARGO_BIN_EXE 优先，其次 target/{debug,release}，都没有返回 None（调用方跳过）。
fn core_executable() -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("CARGO_BIN_EXE_tdeeeg-core") {
        let path = PathBuf::from(raw);
        if path.is_file() {
            return Some(path);
        }
    }

    let exe_name = if cfg!(windows) {
        "tdeeeg-core.exe"
    } else {
        "tdeeeg-core"
    };
    let mut candidates: Vec<PathBuf> = Vec::new();

    // 集成测试二进制在 target/<profile>/deps/ 下：上两级就是 target/<profile>。
    if let Ok(test_exe) = std::env::current_exe() {
        if let Some(profile_dir) = test_exe.parent().and_then(|deps| deps.parent()) {
            candidates.push(profile_dir.join(exe_name));
        }
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    candidates.push(manifest_dir.join("target/debug").join(exe_name));
    candidates.push(manifest_dir.join("target/release").join(exe_name));

    candidates.into_iter().find(|path| path.is_file())
}

/// 测试进程自身目录：任务要求 --app-dir 用当前 exe 目录（同时作为 core 的 cwd）。
fn app_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")))
}

/// 端点名：Windows 用命名管道全名；Unix 用 temp_dir 下的短 socket 路径（sun_path 上限 108 字节）。
#[cfg(windows)]
fn endpoint_name(suffix: &str) -> String {
    format!("\\\\.\\pipe\\tdeeeg-smoke-{suffix}")
}

#[cfg(unix)]
fn endpoint_name(suffix: &str) -> String {
    std::env::temp_dir()
        .join(format!("tdeeeg-smoke-{suffix}.sock"))
        .to_string_lossy()
        .into_owned()
}

/// 每个测试独享的临时数据目录（core 会在里面写 logs/core.log）。
fn temp_data_dir(suffix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tdeeeg-ipc-smoke-{suffix}"));
    std::fs::create_dir_all(&dir)
        .unwrap_or_else(|error| panic!("创建临时数据目录 {} 失败: {error}", dir.display()));
    dir
}

/// pid + 时间戳 + 序号：同一进程内两个测试并行跑也不会撞端点/目录。
fn unique_suffix(tag: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{}-{}-{}-{}", std::process::id(), nanos, seq, tag)
}

/// 一次冒烟运行的生命周期：子进程句柄 + 临时目录（Unix 还有 socket 文件），Drop 里统一收尾。
struct CoreRun {
    child: Option<Child>,
    data_dir: PathBuf,
    #[cfg(unix)]
    socket_path: PathBuf,
}

impl CoreRun {
    /// Windows 端点不是文件系统路径，不需要额外清理字段；Unix 记下 socket 文件用于收尾。
    #[cfg(windows)]
    fn new(data_dir: PathBuf, _endpoint: &str) -> Self {
        Self {
            child: None,
            data_dir,
        }
    }

    #[cfg(unix)]
    fn new(data_dir: PathBuf, endpoint: &str) -> Self {
        Self {
            child: None,
            data_dir,
            socket_path: PathBuf::from(endpoint),
        }
    }

    /// 启动 core：argv 对齐 04 §2.1 与 src/bin/tdeeeg_core.rs 的 Args::parse，cwd 固定 app-dir。
    fn spawn(&mut self, exe: &Path, endpoint: &str, app_dir: &Path) {
        let parent_pid = std::process::id().to_string();
        let data_dir = self.data_dir.clone();
        let mut command = Command::new(exe);
        command
            .arg("--role")
            .arg("core")
            .arg("--ipc")
            .arg(endpoint)
            .arg("--parent-pid")
            .arg(parent_pid)
            .arg("--data-dir")
            .arg(&data_dir)
            .arg("--app-dir")
            .arg(app_dir)
            .arg("--build-id")
            .arg(TEST_BUILD_ID)
            .arg("--tdlib-trace")
            .arg("off")
            .current_dir(app_dir)
            // core 不读 stdin；stdout/stderr 保持继承，握手失败时日志能直接出现在测试输出里。
            .stdin(Stdio::null());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW：测试进程可能没有控制台，拉起 core 时不弹窗（0x08000000）。
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }

        self.child = Some(
            command
                .spawn()
                .unwrap_or_else(|error| panic!("启动 core 失败（{}）: {error}", exe.display())),
        );
    }

    fn child_pid(&self) -> u32 {
        self.child.as_ref().expect("core 尚未启动").id()
    }

    /// 轮询等退出：std 没有 wait_timeout，20ms 间隔足够，也不会忙等。
    fn wait_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        let child = self.child.as_mut().expect("core 尚未启动");
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) => {}
                Err(error) => panic!("等待 core 退出失败: {error}"),
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for CoreRun {
    fn drop(&mut self) {
        // 断言 panic / 提前 return 时都不能留下孤儿 core。
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        remove_dir_retrying(&self.data_dir);
        #[cfg(unix)]
        {
            match std::fs::remove_file(&self.socket_path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => eprintln!(
                    "清理 socket 文件 {} 失败: {error}",
                    self.socket_path.display()
                ),
            }
        }
    }
}

/// 等待收集 HELLO：core 连上后的第一帧必须是 HELLO（02 §3.1），并校验协议版本 / 角色 / build_id / pid。
fn expect_hello(transport: &LocalTransport, child_pid: u32, stage: &str) -> Hello {
    let frame = expect_frame(transport, KIND_HELLO, HELLO_TIMEOUT, "HELLO");
    let hello = match Message::decode_payload(frame.kind, &frame.payload) {
        Ok(Message::Hello(hello)) => hello,
        Ok(other) => panic!("[{stage}] HELLO 载荷类型不符: {other:?}"),
        Err(error) => panic!("[{stage}] HELLO 解码失败（协议版本或字节契约不匹配）: {error}"),
    };
    assert_eq!(
        hello.protocol, PROTOCOL_VERSION,
        "[{stage}] HELLO protocol 必须是 1（PROTOCOL_VERSION）"
    );
    assert_eq!(
        hello.role,
        Role::Core,
        "[{stage}] HELLO role 必须是 Core（发起方是 core，UI 只是被连接方）"
    );
    assert_eq!(
        hello.build_id, TEST_BUILD_ID,
        "[{stage}] HELLO build_id 必须回显 --build-id"
    );
    assert_eq!(
        hello.pid, child_pid,
        "[{stage}] HELLO pid 必须是真实子进程 pid（证明 HELLO 来自本测试拉起的 core）"
    );
    hello
}

/// 组装并发送一帧无 request_id 的控制帧。
fn send_frame(transport: &LocalTransport, kind: u16, payload: Vec<u8>) {
    let frame = Frame::new(kind, 0, payload)
        .unwrap_or_else(|error| panic!("构造帧 kind={kind} 失败: {error}"));
    transport
        .send(frame)
        .unwrap_or_else(|error| panic!("发送帧 kind={kind} 失败: {error}"));
}

/// 发送 HELLO_ACK：UI 的握手判决（02 §3.2）。
fn send_hello_ack(
    transport: &LocalTransport,
    accepted: bool,
    reason: &str,
    build_id: &str,
    epoch: u32,
) {
    let ack = HelloAck {
        accepted,
        reason: reason.to_string(),
        build_id: build_id.to_string(),
        pid: std::process::id(),
        epoch,
    };
    let payload = Message::HelloAck(ack)
        .encode_payload()
        .unwrap_or_else(|error| panic!("HELLO_ACK 编码失败: {error}"));
    send_frame(transport, KIND_HELLO_ACK, payload);
}

/// 等某一 kind 的帧；期间收到 core 的 PING 就回 PONG（心跳不该让冒烟失败），
/// 其它帧记录下来，超时时一并报出，便于定位协议错位。
fn expect_frame(transport: &LocalTransport, kind: u16, timeout: Duration, what: &str) -> Frame {
    let deadline = Instant::now() + timeout;
    let mut unexpected: Vec<u16> = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            panic!("{timeout:?} 内没有收到 {what}（kind={kind}），期间收到其它帧: {unexpected:?}");
        }
        match transport.recv_timeout(remaining) {
            Ok(Some(frame)) if frame.kind == kind => return frame,
            Ok(Some(frame)) if frame.kind == KIND_PING => {
                // core 每 2s 一发 PING（02 §5）；回 PONG 维持双向心跳语义。
                send_frame(transport, KIND_PONG, Vec::new());
                unexpected.push(KIND_PING);
            }
            Ok(Some(frame)) => unexpected.push(frame.kind),
            Ok(None) => {}
            Err(error) => panic!("等待 {what} 时控制面断开: {error}"),
        }
    }
}

/// 删除临时目录：Windows 上刚退出的进程句柄可能还没完全释放，短重试几次。
fn remove_dir_retrying(dir: &Path) {
    for attempt in 0..5u32 {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(error) if attempt == 4 => {
                eprintln!("清理临时目录 {} 失败: {error}", dir.display());
                return;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(150)),
        }
    }
}
