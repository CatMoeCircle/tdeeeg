//! tdeeeg-video：视频壁纸解码 worker（P2 多进程拆分，契约见 docs/multiprocess/）。
//!
//! 职责（数据面消费者是「视频壁纸/背景解码帧」）：
//! - 只解码、不渲染：Media Foundation 的 IMFSourceReader 解出 RGB32 帧，转成 RGBA8 写进
//!   UI 创建的三槽共享内存帧环（crates/tdeeeg-shm 的 Publisher / Segment），不碰 egui / GL /
//!   窗口句柄，因此可以独立进程、独立失败域；
//! - 控制面客户端（口径同 tdeeeg-core，02 §2.3）：UI 先 bind 监听，worker 用
//!   local::connect_retry 连过去，立刻发 HELLO(role=Worker) 并等 HELLO_ACK（2s）；
//! - 数据面协商（03 §4.5）：SHM_ANNEX(12) → Segment::open → SHM_READY(13)；
//!   FRAME_FORMAT(14) → 校验 width * height * 4 == frame_pixel_bytes 后按声明几何输出；
//! - 解码主循环在本进程主线程（单生产者）：一帧一次 ReadSample，按 PTS 控速，EOF 重开 reader
//!   循环播放；每帧前后用 recv_timeout 非阻塞轮询控制面，及时消化
//!   STOP / SHUTDOWN / 控制面 EOF / 新段 / 新几何；
//! - 退出语义：SHUTDOWN 或控制面 socket EOF → exit 0；启动失败（argv / 连接 / 握手）→ exit 3；
//!   解码失败 → 先发 EVENT 再 exit 4，UI 据此回退进程内解码（03 §8.4 第 1 级）。
//!
//! 平台边界（decoder worker 仅 Windows）：本文件在非 Windows 上也能编译，
//! 但 main 只打印「不支持」并 exit 2；Media Foundation 相关代码全部包在 cfg(windows) 里，
//! 不做 #[allow] 抑制，也不让任何平台因为缺少 MF 而不能编译。
//!
//! 未验证项（落地后需真机验收）：
//! - 与 UI 侧真实 spawn 链路的 argv / 端点名 / 段路径约定（本文件只按契约实现，没有真实 UI 对端）；
//! - UI 侧 REQUEST 的具体 JSON 形状：02 §5 只规定 REQUEST = account + 原始 TDLib JSON 字节，
//!   这里按「@type 含 stop/pause 即停；否则取 path/file/input/video 里第一个字符串」做兼容解析
//!   （见 video_path_from_json），UI 侧冻结形状后应改成显式协议；
//! - 1600 级 RGBA8 帧环在真实壁纸码流上的丢帧率与 CPU 占用（06 §3 的 P2 验收指标）。

// 非 Windows：不编译 Media Foundation 实现，直接报不支持（契约要求 exit 2，不是 panic）。
#[cfg(not(windows))]
fn main() {
    eprintln!(
        "[video] tdeeeg-video 目前只有 Windows 实现（Media Foundation），当前平台不支持，退出码 2"
    );
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    std::process::exit(video::run());
}

#[cfg(windows)]
mod video {
    use std::ffi::OsString;
    use std::fs::{File, OpenOptions};
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use serde_json::Value;
    use tdeeeg_ipc::frame::Frame;
    use tdeeeg_ipc::local::{self, LocalTransport};
    use tdeeeg_ipc::message::{
        Event, FrameFormat, Hello, HelloAck, Message, Role, ShmAnnex, ShmReady, KIND_ACCOUNT_OP,
        KIND_DATA_REF, KIND_EVENT, KIND_FRAME_FORMAT, KIND_HELLO, KIND_HELLO_ACK, KIND_PING,
        KIND_PONG, KIND_REQUEST, KIND_RESPONSE, KIND_SHM_ANNEX, KIND_SHM_READY, KIND_SHUTDOWN,
        KIND_UPDATE, PROTOCOL_VERSION,
    };
    use tdeeeg_ipc::transport::Transport;
    use tdeeeg_shm::{Publisher, Segment};
    use windows::core::HSTRING;
    use windows::Win32::Media::MediaFoundation::{
        IMFAttributes, IMFSample, IMFSourceReader, MFCreateAttributes, MFCreateMediaType,
        MFCreateSourceReaderFromURL, MFMediaType_Video, MFStartup, MFVideoFormat_RGB32,
        MFSTARTUP_FULL, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
        MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_ALL_STREAMS,
        MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    // ---------------------------------------------------------------------------
    // 契约常量
    // ---------------------------------------------------------------------------

    /// HELLO 里声明的共享内存 ABI（02 §3.1）。与 tdeeeg_shm::ABI_VERSION 同值，握手层要 u16。
    const PROTOCOL_ABI: u16 = 1;
    /// 段 header / SHM_ANNEX.abi_version 的 ABI 版本（03 §5：字段位移/语义变化必须 +1）。
    const SHM_ABI_VERSION: u32 = 1;
    /// 像素格式：1 = RGBA8（03 §4.5，pitch = width * 4）。
    const PIXEL_FORMAT_RGBA8: u32 = 1;
    /// 段 header 里 producer_pid 的偏移（03 §5 表：offset 112，u32 小端）。
    const PRODUCER_PID_OFFSET: usize = 112;
    /// 壁纸解码的尺寸上限（与 src/ui/layout/video_wallpaper.rs 的 MAX_DIM 对齐）。
    ///
    /// 几何由 UI 在 FRAME_FORMAT 里声明（03 §4.5），worker 按声明输出；超过这个值只告警不拒绝
    /// ——硬上限在段容量（frame_pixel_bytes 不超过 11 MB）里，重复拒绝会让降级路径变复杂。
    const MAX_DIM: u32 = 1600;

    /// EVENT code（02 §10）。数据面错误一律非 fatal（控制面继续），但本 worker 在解码失败时
    /// 按 04 §2.1 的启动期失败口径退出 4，让 UI 走 03 §8.4 的进程内解码回退。
    const EVENT_SHM_UNAVAILABLE: u16 = 0x0006;
    const EVENT_SHM_ABI_MISMATCH: u16 = 0x0007;
    const EVENT_UNSUPPORTED: u16 = 0x000C;

    /// 退出码（与 02 §2.3 / 04 §2.1 的 core 口径对齐：启动失败 3、正常 0）。
    const EXIT_OK: i32 = 0;
    const EXIT_STARTUP_FAILURE: i32 = 3;
    /// 解码失败：已发 EVENT，进程退出让 UI 回退（03 §8.4 第 1 级）。
    const EXIT_DECODE_FAILURE: i32 = 4;

    /// HELLO 发出后等 HELLO_ACK 的硬超时（02 §3.2）。
    const HELLO_ACK_TIMEOUT: Duration = Duration::from_secs(2);
    /// 控制面连接重试预算（02 §2.3 步骤 4：被启动的一端最多重试 3s）。
    const CONNECT_BUDGET: Duration = Duration::from_secs(3);
    const CONNECT_INTERVAL: Duration = Duration::from_millis(100);
    /// 心跳间隔 / 对端无响应告警阈值（02 §5 补充约定）。
    const PING_INTERVAL: Duration = Duration::from_secs(2);
    const PONG_TIMEOUT: Duration = Duration::from_secs(10);
    /// 无可解码内容时阻塞等控制帧的粒度（不忙等）。
    const IDLE_TICK: Duration = Duration::from_millis(50);
    /// 控速时每次 sleep 的分片：保证 STOP/SHUTDOWN 最多延迟一个分片被处理。
    const PACE_SLICE: Duration = Duration::from_millis(10);
    /// 长时间没有段/格式/视频路径时的取证日志间隔。
    const IDLE_LOG_INTERVAL: Duration = Duration::from_secs(30);
    /// 每发布多少帧记一条 INFO（避免 30 fps 刷屏）。
    const PUBLISH_LOG_EVERY: u64 = 600;

    // ---------------------------------------------------------------------------
    // 入口
    // ---------------------------------------------------------------------------

    /// 进程入口：argv → 连控制面 → 握手 → MF 初始化 → 服务循环。返回进程退出码。
    pub fn run() -> i32 {
        let args = match Args::parse(std::env::args_os().skip(1)) {
            Ok(args) => args,
            Err(error) => {
                eprintln!("[video] argv 解析失败: {error}");
                return EXIT_STARTUP_FAILURE;
            }
        };

        // role 必须是 video：同一个发布布局里还有 core，拉错 exe 时立刻拒绝（04 §2.1）。
        if args.role != "video" {
            eprintln!("[video] --role 必须是 video，实际是 {:?}", args.role);
            return EXIT_STARTUP_FAILURE;
        }

        let mut worker = match Worker::new(args) {
            Ok(worker) => worker,
            Err(code) => return code,
        };
        let code = worker.serve();
        worker.log.info(format!("video worker 退出，code={code}"));
        code
    }

    // ---------------------------------------------------------------------------
    // argv（02 §2.3 / 04 §2.1 同风格；worker 不读 TD_* 调试环境变量）
    // ---------------------------------------------------------------------------

    /// worker 的启动参数。数据目录 / app 目录 / 端点名全部由 UI 解析后以绝对路径下发。
    #[derive(Debug, Clone)]
    struct Args {
        /// --role：必须是 video。
        role: String,
        /// --ipc-name（兼容写成 --ipc）：控制面端点名字，由 UI 权威生成。
        ipc_name: String,
        /// --data-dir：绝对路径数据目录（worker 不调 resolve_data_dir）。
        data_dir: PathBuf,
        /// --app-dir：主程序目录（只用于日志对账，worker 不从它推任何路径）。
        app_dir: PathBuf,
        /// --build-id：构建标识（HELLO 回显 + 日志对账）。
        build_id: String,
        /// --epoch：本次实例代号（只记日志；数据面 epoch 以 HELLO_ACK / SHM_ANNEX 为准）。
        epoch: u32,
        /// --input：视频文件绝对路径；不传则等 UI 用 REQUEST 下发。
        input: Option<PathBuf>,
        /// --parent-pid：UI 进程 pid（只记日志；存活兜底是控制面 EOF，见 04 §3.3）。
        parent_pid: Option<u32>,
    }

    impl Args {
        fn parse(argv: impl Iterator<Item = OsString>) -> Result<Self, String> {
            let mut role: Option<String> = None;
            let mut ipc_name: Option<String> = None;
            let mut data_dir: Option<String> = None;
            let mut app_dir: Option<String> = None;
            let mut build_id: Option<String> = None;
            let mut input: Option<String> = None;
            let mut parent_pid: Option<u32> = None;
            let mut epoch: u32 = 0;

            let mut argv = argv.peekable();
            while let Some(raw) = argv.next() {
                let flag = raw.to_string_lossy().into_owned();
                match flag.as_str() {
                    "--role" => role = Some(next_value(&mut argv, "--role")?),
                    // 02 §2.3 的表格写 --ipc，P2 的 worker 侧口头约定是 --ipc-name：两个都收，
                    // 避免 UI 侧改名时出现「静默连不上」。
                    "--ipc-name" | "--ipc" => {
                        ipc_name = Some(next_value(&mut argv, flag.as_str())?)
                    }
                    "--data-dir" => data_dir = Some(next_value(&mut argv, "--data-dir")?),
                    "--app-dir" => app_dir = Some(next_value(&mut argv, "--app-dir")?),
                    "--build-id" => build_id = Some(next_value(&mut argv, "--build-id")?),
                    "--input" => input = Some(next_value(&mut argv, "--input")?),
                    "--epoch" => {
                        let value = next_value(&mut argv, "--epoch")?;
                        epoch = value
                            .parse::<u32>()
                            .map_err(|_| format!("--epoch 不是合法 u32: {value}"))?;
                    }
                    "--parent-pid" => {
                        let value = next_value(&mut argv, "--parent-pid")?;
                        parent_pid = Some(
                            value
                                .parse::<u32>()
                                .map_err(|_| format!("--parent-pid 不是合法 pid: {value}"))?,
                        );
                    }
                    // 契约里存在但 worker 不消费的参数：显式吃掉取值，避免被当成位置参数。
                    "--log-level" | "--tdlib-trace" => {
                        let _ = next_value(&mut argv, flag.as_str())?;
                    }
                    other if other.starts_with("--") => {
                        // 未知开关不阻断启动（前向兼容），但要留下证据。
                        eprintln!("[video] 忽略未知参数: {other}");
                    }
                    _ => {}
                }
            }

            let role = role.ok_or_else(|| "缺少 --role".to_string())?;
            let ipc_name = ipc_name.ok_or_else(|| "缺少 --ipc-name".to_string())?;
            let data_dir = PathBuf::from(data_dir.ok_or_else(|| "缺少 --data-dir".to_string())?);
            let app_dir = PathBuf::from(app_dir.ok_or_else(|| "缺少 --app-dir".to_string())?);
            let build_id = build_id.unwrap_or_else(video_build_id);
            let input = input.map(PathBuf::from);

            if !data_dir.is_absolute() {
                return Err(format!("--data-dir 必须是绝对路径: {}", data_dir.display()));
            }
            if !app_dir.is_absolute() {
                return Err(format!("--app-dir 必须是绝对路径: {}", app_dir.display()));
            }
            if ipc_name.trim().is_empty() {
                return Err("--ipc-name 不能为空".to_string());
            }
            if let Some(path) = input.as_ref() {
                if !path.is_absolute() {
                    return Err(format!("--input 必须是绝对路径: {}", path.display()));
                }
            }

            Ok(Self {
                role,
                ipc_name,
                data_dir,
                app_dir,
                build_id,
                epoch,
                input,
                parent_pid,
            })
        }
    }

    /// 取一个开关后面的取值。
    fn next_value<I: Iterator<Item = OsString>>(
        argv: &mut I,
        flag: &str,
    ) -> Result<String, String> {
        argv.next()
            .map(|value| value.to_string_lossy().into_owned())
            .ok_or_else(|| format!("{flag} 缺少取值"))
    }

    /// worker 自身的编译期构建标识（<版本>+<git hash>-<profile> 简化版）。
    fn video_build_id() -> String {
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        format!("{}+video-{profile}", env!("CARGO_PKG_VERSION"))
    }

    /// 从端点名里取实例号（02 §3.1 的 nonce）：取倒数第二段数字，解析不出就填 0。
    ///
    /// Windows 管道名形如 \.\pipe\tdeeeg-<sid>-<nonce>-<pid>；Unix 端点名里没有实例号。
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

    // ---------------------------------------------------------------------------
    // 日志：<data_dir>/logs/video.log（04 §9：每个进程独立落 <role>.log）
    // ---------------------------------------------------------------------------

    struct Logger {
        file: Option<File>,
        path: PathBuf,
    }

    impl Logger {
        /// 建 logs/ 并打开 video.log（追加）。失败只降到 stderr，不阻断启动。
        fn open(data_dir: &Path) -> Self {
            let dir = data_dir.join("logs");
            let path = dir.join("video.log");
            let file = std::fs::create_dir_all(&dir).ok().and_then(|()| {
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .ok()
            });
            Self { file, path }
        }

        fn log(&mut self, level: &str, message: impl AsRef<str>) {
            let line = format!("[{}] {level} {}\n", wall_clock(), message.as_ref());
            if let Some(file) = self.file.as_mut() {
                let _ = file.write_all(line.as_bytes());
                let _ = file.flush();
            }
            eprint!("{line}");
        }

        fn info(&mut self, message: impl AsRef<str>) {
            self.log("INFO", message);
        }

        fn warn(&mut self, message: impl AsRef<str>) {
            self.log("WARN", message);
        }

        fn error(&mut self, message: impl AsRef<str>) {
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

    // ---------------------------------------------------------------------------
    // 握手（02 §3.1 / §3.2：worker 连上 UI 后立刻发 HELLO，2s 内等 HELLO_ACK）
    // ---------------------------------------------------------------------------

    fn handshake(
        transport: &LocalTransport,
        args: &Args,
        log: &mut Logger,
    ) -> Result<HelloAck, String> {
        let hello = Hello {
            protocol: PROTOCOL_VERSION,
            abi: PROTOCOL_ABI,
            role: Role::Worker,
            pid: std::process::id(),
            build_id: args.build_id.clone(),
            app_dir: args.app_dir.to_string_lossy().into_owned(),
            data_dir: args.data_dir.to_string_lossy().into_owned(),
            nonce: nonce_from_ipc_name(&args.ipc_name),
        };
        let payload = Message::Hello(hello)
            .encode_payload()
            .map_err(|error| format!("HELLO 编码失败: {error}"))?;
        let frame = Frame::new(KIND_HELLO, 0, payload)
            .map_err(|error| format!("HELLO 组帧失败: {error}"))?;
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
                            "构建标识不一致：video={} ui={}（02 §3.4 要求同源构建）",
                            args.build_id, ack.build_id
                        ));
                    }
                    return Ok(ack);
                }
                Ok(None) => continue,
                Err(error) => return Err(format!("等待 HELLO_ACK 时控制面断开: {error}")),
            }
        }
    }

    // ---------------------------------------------------------------------------
    // 运行态
    // ---------------------------------------------------------------------------

    /// 当前 attach 的段。Segment 独占拥有映射，Publisher 每帧现建（见 publish_frame），
    /// 这样不必自引用结构，也不需要把段泄漏成 'static。
    struct ActiveSegment {
        segment: Segment,
        epoch: u32,
        path: PathBuf,
    }

    /// 已打开的 MF 源读取器 + 它被协商出来的输出几何（用于判断是否需要重开）。
    struct ActiveReader {
        reader: IMFSourceReader,
        path: PathBuf,
        width: u32,
        height: u32,
    }

    struct Worker {
        log: Logger,
        transport: LocalTransport,
        /// 生产者 pid（写进 SHM_READY，并由段 header 绑定，03 §5）。
        pid: u32,
        /// 当前视频路径：--input 或 UI 的 REQUEST 指定；None = 还没得解码。
        input: Option<PathBuf>,
        /// 已 attach 的段；None = 数据面未就绪（控制面继续服务）。
        segment: Option<ActiveSegment>,
        /// UI 在 FRAME_FORMAT 里声明的几何；None = 未声明或校验失败（停写，03 §8.1）。
        format: Option<FrameFormat>,
        reader: Option<ActiveReader>,
        /// 复用同一块缓冲区：每帧最多一次 resize，不重复分配 5.76 MB。
        pixels: Vec<u8>,
        /// PTS 时间轴基准：首帧 pts 与它到达的墙上时间（MF 的 pts 单位是 100ns）。
        pts_base: i64,
        clock_base: Instant,
        have_pts_base: bool,
        /// 已发布帧数（只用于日志降噪）。
        published: u64,
        saw_pong: bool,
        last_pong: Instant,
    }

    impl Worker {
        /// 连控制面 + 握手 + 初始化 MF；任何一步失败都返回进程退出码。
        fn new(args: Args) -> Result<Self, i32> {
            let mut log = Logger::open(&args.data_dir);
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
                "构建标识：video={} argv={}",
                video_build_id(),
                args.build_id
            ));
            if let Some(input) = args.input.as_ref() {
                log.info(format!("启动参数指定视频: {}", input.display()));
            }

            // 控制面：UI 先 bind，worker 连过去；最多重试 3s（02 §2.3 步骤 4）。
            let transport =
                match local::connect_retry(&args.ipc_name, CONNECT_BUDGET, CONNECT_INTERVAL) {
                    Ok(transport) => transport,
                    Err(error) => {
                        log.error(format!("连接控制面 {} 失败: {error}", args.ipc_name));
                        return Err(EXIT_STARTUP_FAILURE);
                    }
                };
            log.info("控制面已连接，开始握手");

            let ack = match handshake(&transport, &args, &mut log) {
                Ok(ack) => ack,
                Err(reason) => {
                    log.error(format!("握手失败: {reason}"));
                    return Err(EXIT_STARTUP_FAILURE);
                }
            };
            log.info(format!(
                "握手完成：ui_pid={} ui_epoch={} ui_build_id={}",
                ack.pid, ack.epoch, ack.build_id
            ));

            if let Err(error) = mf_init() {
                log.error(format!("Media Foundation 初始化失败: {error}"));
                return Err(EXIT_STARTUP_FAILURE);
            }
            log.info("Media Foundation 已就绪（RGB32 → RGBA8，帧投递到三槽共享内存帧环）");

            Ok(Self {
                log,
                transport,
                pid: std::process::id(),
                input: args.input,
                segment: None,
                format: None,
                reader: None,
                pixels: Vec::new(),
                pts_base: 0,
                clock_base: Instant::now(),
                have_pts_base: false,
                published: 0,
                saw_pong: false,
                last_pong: Instant::now(),
            })
        }

        /// 服务循环：轮询控制面 → 心跳 → 能解码就解一帧。返回进程退出码。
        fn serve(&mut self) -> i32 {
            let mut last_ping = Instant::now();
            let mut last_pong_warned = Instant::now();
            let mut last_idle_log = Instant::now();

            loop {
                // 每帧前先清控制面：SHUTDOWN / EOF / STOP 都在这里被及时消化（02 §5）。
                if let Some(code) = self.poll_control(Duration::ZERO) {
                    return code;
                }

                if last_ping.elapsed() >= PING_INTERVAL {
                    last_ping = Instant::now();
                    self.send_empty(KIND_PING);
                    if self.saw_pong
                        && self.last_pong.elapsed() > PONG_TIMEOUT
                        && last_pong_warned.elapsed() > PONG_TIMEOUT
                    {
                        last_pong_warned = Instant::now();
                        self.log
                            .warn("UI 10s 未回 PONG（控制面可能变慢，继续观察，不主动退出）");
                    }
                }

                if self.decode_ready() {
                    match self.pump_frame() {
                        Ok(Some(code)) => return code,
                        Ok(None) => {}
                        Err(message) => {
                            // 解码失败是启动期失败口径（04 §2.1）：发 EVENT 让 UI 回退进程内解码，
                            // 然后本进程退出非 0，由 UI 侧 supervisor 决定是否再拉（03 §8.4）。
                            self.log.error(format!("解码失败，进程退出: {message}"));
                            self.event(EVENT_SHM_UNAVAILABLE, &message);
                            return EXIT_DECODE_FAILURE;
                        }
                    }
                } else {
                    if last_idle_log.elapsed() >= IDLE_LOG_INTERVAL {
                        last_idle_log = Instant::now();
                        self.log.info(format!(
                            "等待解码条件：segment={} format={} input={}",
                            self.segment.is_some(),
                            self.format.is_some(),
                            self.input.is_some()
                        ));
                    }
                    if let Some(code) = self.poll_control(IDLE_TICK) {
                        return code;
                    }
                }
            }
        }

        /// 当前是否具备解码条件：段 + 几何 + 视频路径三者齐全。
        fn decode_ready(&self) -> bool {
            self.segment.is_some() && self.format.is_some() && self.input.is_some()
        }

        // ----- 控制面 -------------------------------------------------------

        /// 轮询一帧控制消息。返回 Some(code) 表示要求进程退出。
        fn poll_control(&mut self, timeout: Duration) -> Option<i32> {
            match self.transport.recv_timeout(timeout) {
                Ok(Some(frame)) => self.handle_frame(frame),
                Ok(None) => None,
                Err(error) => {
                    // 04 §3.3：控制面 EOF 是「UI 已消失」的可靠兜底，快速路径直接 exit 0。
                    self.log
                        .warn(format!("控制面不可读，按对端消失处理: {error}"));
                    Some(EXIT_OK)
                }
            }
        }

        fn handle_frame(&mut self, frame: Frame) -> Option<i32> {
            let Frame {
                kind,
                request_id,
                payload,
                ..
            } = frame;
            match kind {
                KIND_SHUTDOWN => {
                    let graceful = match Message::decode_payload(KIND_SHUTDOWN, &payload) {
                        Ok(Message::Shutdown(shutdown)) => shutdown.graceful,
                        _ => true,
                    };
                    self.log
                        .info(format!("收到 SHUTDOWN（graceful={graceful}），准备退出"));
                    Some(EXIT_OK)
                }
                KIND_PING => {
                    self.send_empty(KIND_PONG);
                    None
                }
                KIND_PONG => {
                    self.saw_pong = true;
                    self.last_pong = Instant::now();
                    None
                }
                KIND_SHM_ANNEX => {
                    self.on_annex(&payload);
                    None
                }
                KIND_FRAME_FORMAT => {
                    self.on_frame_format(&payload);
                    None
                }
                KIND_REQUEST => {
                    self.on_request(&payload);
                    None
                }
                KIND_HELLO => {
                    self.log
                        .warn("收到方向错误的 HELLO（worker 才是发起方），已忽略");
                    None
                }
                KIND_HELLO_ACK => {
                    self.log.warn("重复的 HELLO_ACK 已忽略");
                    None
                }
                KIND_ACCOUNT_OP => {
                    self.event(EVENT_UNSUPPORTED, "video worker 不接受 ACCOUNT_OP");
                    None
                }
                KIND_DATA_REF | KIND_SHM_READY => {
                    // 02 §5：这两个 kind 的方向是「生产者→UI」/「对端→UI」，UI 不该发过来。
                    self.event(
                        EVENT_UNSUPPORTED,
                        &format!("收到方向错误的数据面消息 kind={kind}"),
                    );
                    None
                }
                KIND_RESPONSE | KIND_UPDATE | KIND_EVENT => {
                    self.log.warn(format!(
                        "收到方向错误的消息 kind={kind} request_id={request_id}，已忽略"
                    ));
                    None
                }
                _ => {
                    self.event(EVENT_UNSUPPORTED, "未知消息 kind");
                    None
                }
            }
        }

        /// 发一个空 payload 的控制帧（PING / PONG，02 §4 规则 8）。
        fn send_empty(&mut self, kind: u16) {
            match Frame::empty(kind) {
                Ok(frame) => {
                    if let Err(error) = self.transport.send(frame) {
                        self.log
                            .warn(format!("写控制面失败（kind={kind}）: {error}"));
                    }
                }
                Err(error) => self.log.warn(format!("组空帧失败（kind={kind}）: {error}")),
            }
        }

        /// 发一条 EVENT（02 §10）。失败只记日志：控制面断了由读循环收尾。
        fn event(&mut self, code: u16, message: &str) {
            let event = Event {
                code,
                account: String::new(),
                message: message.to_string(),
            };
            let payload = match Message::Event(event).encode_payload() {
                Ok(payload) => payload,
                Err(error) => {
                    self.log.warn(format!("EVENT 编码失败: {error}"));
                    return;
                }
            };
            match Frame::new(KIND_EVENT, 0, payload) {
                Ok(frame) => {
                    if let Err(error) = self.transport.send(frame) {
                        self.log
                            .warn(format!("发送 EVENT（code=0x{code:04X}）失败: {error}"));
                    }
                }
                Err(error) => self.log.warn(format!("EVENT 组帧失败: {error}")),
            }
        }

        // ----- 数据面：SHM_ANNEX / SHM_READY ------------------------------

        /// SHM_ANNEX(12)：open 段 → 绑定 producer_pid → 回 SHM_READY(13)。
        ///
        /// 失败不重试、不影响控制面（03 §4.4：accepted=false → 关数据面、控制面继续）。
        fn on_annex(&mut self, payload: &[u8]) {
            let annex = match Message::decode_payload(KIND_SHM_ANNEX, payload) {
                Ok(Message::ShmAnnex(annex)) => annex,
                Ok(_) => {
                    self.event(EVENT_UNSUPPORTED, "SHM_ANNEX 解出的不是 ShmAnnex");
                    return;
                }
                Err(error) => {
                    self.event(EVENT_UNSUPPORTED, &format!("SHM_ANNEX 解码失败: {error}"));
                    return;
                }
            };

            match self.attach(&annex) {
                Ok(epoch) => {
                    self.log.info(format!(
                        "段已 attach：epoch={epoch} path={}（等待 FRAME_FORMAT）",
                        annex.path
                    ));
                    self.send_shm_ready(true, epoch, "");
                }
                Err((code, reason)) => {
                    self.log
                        .error(format!("attach 段失败（epoch={}）: {reason}", annex.epoch));
                    // 03 §4.5：accepted=0 时 reason 必须带；同时补一条 EVENT 让 UI/诊断页可见。
                    self.send_shm_ready(false, annex.epoch, &reason);
                    self.event(code, &reason);
                }
            }
        }

        /// 打开并绑定段。成功返回段 epoch；失败返回 (EVENT code, reason)。
        fn attach(&mut self, annex: &ShmAnnex) -> Result<u32, (u16, String)> {
            if annex.path.trim().is_empty() {
                return Err((EVENT_SHM_UNAVAILABLE, "SHM_ANNEX 的 path 为空".to_string()));
            }
            let path = PathBuf::from(&annex.path);
            if !path.is_absolute() {
                // 03 §4.1：段路径只由 UI 下发绝对路径，生产者不做拼接、不推导。
                return Err((
                    EVENT_SHM_UNAVAILABLE,
                    format!("SHM_ANNEX 的 path 不是绝对路径: {}", annex.path),
                ));
            }
            if annex.abi_version != SHM_ABI_VERSION {
                return Err((
                    EVENT_SHM_ABI_MISMATCH,
                    format!(
                        "段 ABI 版本 {} 不受支持（本 worker 只认 {SHM_ABI_VERSION}）",
                        annex.abi_version
                    ),
                ));
            }

            // 同 epoch + 同路径重发是幂等的（02 §5）：不重新 open，直接回 accepted。
            if let Some(active) = self.segment.as_ref() {
                if active.path == path && active.epoch == annex.epoch {
                    return Ok(active.epoch);
                }
            }

            let segment = Segment::open(&path).map_err(|error| {
                (
                    EVENT_SHM_UNAVAILABLE,
                    format!("open 段 {} 失败: {error}", path.display()),
                )
            })?;
            let epoch = segment.epoch();
            if epoch != annex.epoch {
                // 03 §8.2：一个新段必然带一个新 epoch，不符说明拿到的是旧段/旧声明。
                return Err((
                    EVENT_SHM_ABI_MISMATCH,
                    format!(
                        "段 epoch {epoch} 与 SHM_ANNEX 声明的 {} 不一致（旧段？）",
                        annex.epoch
                    ),
                ));
            }

            // 03 §5：producer_pid = 0 表示未绑定，attach 时 CAS 绑定；绑定失败说明段已被别的生产者占用。
            Publisher::new(&segment, self.pid);
            match header_producer_pid(segment.header()) {
                Some(bound) if bound == self.pid => {}
                Some(bound) => {
                    return Err((
                        EVENT_SHM_ABI_MISMATCH,
                        format!(
                            "段 producer_pid 已是 {bound}（本进程 {}），拒绝 attach",
                            self.pid
                        ),
                    ));
                }
                None => {
                    return Err((
                        EVENT_SHM_ABI_MISMATCH,
                        "段 header 不足 128 字节，读不到 producer_pid".to_string(),
                    ));
                }
            }

            // 换段：解码侧状态全部作废（几何随新段重建，等 UI 重发 FRAME_FORMAT）。
            self.reader = None;
            self.format = None;
            self.pixels.clear();
            self.segment = Some(ActiveSegment {
                segment,
                epoch,
                path,
            });
            Ok(epoch)
        }

        /// 回 SHM_READY(13)：attach 与 §8.1 校验的唯一结果通道。
        fn send_shm_ready(&mut self, accepted: bool, epoch: u32, reason: &str) {
            let ready = ShmReady {
                accepted,
                epoch,
                producer_pid: self.pid,
                reason: reason.to_string(),
            };
            let payload = match Message::ShmReady(ready).encode_payload() {
                Ok(payload) => payload,
                Err(error) => {
                    self.log.warn(format!("SHM_READY 编码失败: {error}"));
                    return;
                }
            };
            match Frame::new(KIND_SHM_READY, 0, payload) {
                Ok(frame) => {
                    if let Err(error) = self.transport.send(frame) {
                        self.log.warn(format!("发送 SHM_READY 失败: {error}"));
                    }
                }
                Err(error) => self.log.warn(format!("SHM_READY 组帧失败: {error}")),
            }
        }

        // ----- 数据面：FRAME_FORMAT ---------------------------------------

        /// FRAME_FORMAT(14)：校验 width * height * 4 == frame_pixel_bytes（03 §8.1）。
        ///
        /// 不符即停写 + EVENT 0x0006（reason format_mismatch），UI 重建段；worker 不 panic、
        /// 不退出（数据面坏了控制面还活着）。
        fn on_frame_format(&mut self, payload: &[u8]) {
            let format = match Message::decode_payload(KIND_FRAME_FORMAT, payload) {
                Ok(Message::FrameFormat(format)) => format,
                Ok(_) => {
                    self.event(EVENT_UNSUPPORTED, "FRAME_FORMAT 解出的不是 FrameFormat");
                    return;
                }
                Err(error) => {
                    self.event(
                        EVENT_UNSUPPORTED,
                        &format!("FRAME_FORMAT 解码失败: {error}"),
                    );
                    return;
                }
            };

            let Some(frame_pixel_bytes) = self
                .segment
                .as_ref()
                .map(|active| active.segment.frame_pixel_bytes())
            else {
                // 02 §5：无数据面时收到数据面消息 → EVENT 0x000C。
                self.event(
                    EVENT_UNSUPPORTED,
                    "尚未 SHM_ANNEX 就收到 FRAME_FORMAT，已忽略",
                );
                return;
            };

            if format.pixel_format != PIXEL_FORMAT_RGBA8 {
                self.event(
                    EVENT_UNSUPPORTED,
                    &format!(
                        "pixel_format={} 不受支持（本 worker 只支持 1=RGBA8）",
                        format.pixel_format
                    ),
                );
                return;
            }

            let declared = u64::from(format.width) * u64::from(format.height) * 4;
            if format.width == 0 || format.height == 0 || declared != u64::from(frame_pixel_bytes) {
                let reason = format!(
                    "format_mismatch: 声明 {}x{}x4 = {declared}，段 frame_pixel_bytes = {frame_pixel_bytes}",
                    format.width, format.height
                );
                self.log.error(reason.clone());
                self.format = None;
                self.reader = None;
                self.pixels.clear();
                self.event(EVENT_SHM_UNAVAILABLE, &reason);
                return;
            }

            if format.width.max(format.height) > MAX_DIM {
                self.log.warn(format!(
                    "FRAME_FORMAT 长边 {} 超过壁纸上限 {MAX_DIM}（03 §4.5 建议 1600 以内），按声明输出",
                    format.width.max(format.height)
                ));
            }

            if self.format != Some(format) {
                self.format = Some(format);
                // 几何变化必须重开 reader 重新协商 MF 的输出类型（同段内改几何在契约里等价于重建段）。
                self.reader = None;
                self.log.info(format!(
                    "收到 FRAME_FORMAT：{}x{} RGBA8（段容量 {frame_pixel_bytes} 字节）",
                    format.width, format.height
                ));
            }
        }

        // ----- 视频路径：REQUEST ------------------------------------------

        /// UI 的 REQUEST：本 worker 只认「换视频 / 停」两种语义（见文件头未验证项）。
        fn on_request(&mut self, payload: &[u8]) {
            let request = match Message::decode_payload(KIND_REQUEST, payload) {
                Ok(Message::Request(request)) => request,
                Ok(_) => {
                    self.event(EVENT_UNSUPPORTED, "REQUEST 解出的不是 Request");
                    return;
                }
                Err(error) => {
                    self.event(EVENT_UNSUPPORTED, &format!("REQUEST 解码失败: {error}"));
                    return;
                }
            };
            let value: Value = match serde_json::from_slice(&request.json) {
                Ok(value) => value,
                Err(error) => {
                    self.event(
                        EVENT_UNSUPPORTED,
                        &format!("REQUEST 的 JSON 无法解析: {error}"),
                    );
                    return;
                }
            };

            if let Some(kind) = value.get("@type").and_then(Value::as_str) {
                let lowered = kind.to_ascii_lowercase();
                if lowered.contains("stop") || lowered.contains("pause") {
                    self.stop_decode(kind);
                    return;
                }
            }

            match video_path_from_json(&value) {
                Some(path) => {
                    self.set_input(path.clone());
                    self.log
                        .info(format!("REQUEST 指定视频: {}", path.display()));
                }
                None => self.event(
                    EVENT_UNSUPPORTED,
                    "REQUEST 里没有可识别的视频路径（期望 path/file/input/video 字段）",
                ),
            }
        }

        /// 换视频：路径变化时丢掉当前 reader，下一轮重开。
        fn set_input(&mut self, path: PathBuf) {
            if self.input.as_ref() != Some(&path) {
                self.input = Some(path);
                self.reader = None;
                self.have_pts_base = false;
            }
        }

        /// 停解码（保留段与控制面，等 UI 再下一条 REQUEST）。
        fn stop_decode(&mut self, reason: &str) {
            self.reader = None;
            self.input = None;
            self.have_pts_base = false;
            self.log.info(format!("停止解码：{reason}"));
        }

        // ----- 解码主循环 -------------------------------------------------

        /// 解一帧：读样本 → RGB32 转 RGBA8 → publish → 按 PTS 控速。
        ///
        /// 返回 Ok(Some(code)) 表示控速期间收到了要求退出的控制消息；Err 表示解码失败（fatal）。
        fn pump_frame(&mut self) -> Result<Option<i32>, String> {
            let Some((path, width, height)) = self.decode_target() else {
                return Ok(None);
            };
            if !self.reader_matches(&path, width, height) {
                self.open_reader(&path, width, height)?;
            }

            // 每帧前先轮询控制面（非阻塞）：STOP / SHUTDOWN / EOF / 新几何都在这里被及时消化。
            if let Some(code) = self.poll_control(Duration::ZERO) {
                return Ok(Some(code));
            }

            let (ended, pts, sample) = {
                let Some(active) = self.reader.as_ref() else {
                    // 本轮开头的控制面轮询可能刚改了状态（新几何 / 新段 / 换视频），reader 已作废：
                    // 下一轮重开即可，不是解码错误，绝不能在这里退出进程。
                    return Ok(None);
                };
                let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
                let mut flags = 0u32;
                let mut pts = 0i64;
                let mut sample: Option<IMFSample> = None;
                // SAFETY: ReadSample 的输出参数都是本作用域内的栈变量，reader 在本作用域内存活。
                unsafe {
                    active.reader.ReadSample(
                        stream,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut pts),
                        Some(&mut sample),
                    )
                }
                .map_err(|error| {
                    format!("ReadSample 失败（{}）: {error}", active.path.display())
                })?;
                (
                    flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0,
                    pts,
                    sample,
                )
            };

            if ended {
                // 循环播放：重开 reader（与 src/ui/layout/video_wallpaper.rs 同口径，比 seek 简单）。
                self.reader = None;
                self.have_pts_base = false;
                self.log.info("视频到达 EOF，重新打开 reader 循环播放");
                return Ok(None);
            }
            let Some(sample) = sample else {
                // 空样本（流切换/中断）：本轮没帧可发，下一轮继续。
                return Ok(None);
            };

            // 首帧定基准：解码出来的第一帧就是 t=0，与容器起始偏移无关。
            if !self.have_pts_base {
                self.pts_base = pts;
                self.clock_base = Instant::now();
                self.have_pts_base = true;
            }

            fill_from_sample(&sample, width, height, &mut self.pixels)?;
            match self.publish_frame() {
                Ok(sequence) => {
                    self.published = self.published.wrapping_add(1);
                    if self.published.is_multiple_of(PUBLISH_LOG_EVERY) {
                        self.log.info(format!(
                            "已发布 {} 帧（最新 frame_seq={sequence}）",
                            self.published
                        ));
                    }
                }
                Err(message) => {
                    // 03 §8.1 生产者自检失败（epoch / producer_pid 已被改）：立即停写、等 UI 重发
                    // SHM_ANNEX。数据面掉了不是 fatal（02 §10：0x0006/0x0007 非 fatal）。
                    self.log.error(format!("{message}，停止写数据面"));
                    self.event(EVENT_SHM_UNAVAILABLE, &format!("segment_stale: {message}"));
                    self.segment = None;
                    self.format = None;
                    self.reader = None;
                    self.pixels.clear();
                    return Ok(None);
                }
            }

            // 按 PTS 控速：解码远比播放快，不控速会瞬间跑完整个视频（pts 单位 100ns → ms）。
            let due = self.clock_base
                + Duration::from_millis(((pts - self.pts_base).max(0) / 10_000) as u64);
            loop {
                let now = Instant::now();
                if now >= due {
                    break;
                }
                std::thread::sleep((due - now).min(PACE_SLICE));
                if let Some(code) = self.poll_control(Duration::ZERO) {
                    return Ok(Some(code));
                }
            }
            Ok(None)
        }

        /// 当前解码目标：几何（FRAME_FORMAT）+ 路径 + 段三者缺一不可。
        fn decode_target(&self) -> Option<(PathBuf, u32, u32)> {
            let format = self.format?;
            let input = self.input.as_ref()?;
            self.segment.as_ref()?;
            Some((input.clone(), format.width, format.height))
        }

        fn reader_matches(&self, path: &Path, width: u32, height: u32) -> bool {
            self.reader.as_ref().is_some_and(|active| {
                active.path == path && active.width == width && active.height == height
            })
        }

        /// 按 FRAME_FORMAT 声明的几何打开 MF reader（输出 RGB32，再由 MF 的 video processor 缩放）。
        fn open_reader(&mut self, path: &Path, width: u32, height: u32) -> Result<(), String> {
            let reader = open_reader_raw(path, width, height)?;
            self.log.info(format!(
                "MF reader 就绪：{} → RGB32 {width}x{height}",
                path.display()
            ));
            self.reader = Some(ActiveReader {
                reader,
                path: path.to_path_buf(),
                width,
                height,
            });
            self.clock_base = Instant::now();
            self.have_pts_base = false;
            Ok(())
        }

        /// 把 RGBA8 帧发布到三槽环。Publisher 每帧现建：它只是段的轻量视图（CAS + 拷贝几个
        /// 定长字段），这样不必把 Segment 泄漏成 'static 来满足 Publisher<'a> 的自引用。
        fn publish_frame(&mut self) -> Result<u64, String> {
            let Some(active) = self.segment.as_ref() else {
                return Err("尚未 attach 段".to_string());
            };
            let publisher = Publisher::new(&active.segment, self.pid);
            publisher
                .publish(&self.pixels)
                .map_err(|error| format!("publish 失败（段已废旧？）: {error}"))
        }
    }

    // ---------------------------------------------------------------------------
    // Media Foundation（只有 cfg(windows) 编译这一段）
    // ---------------------------------------------------------------------------

    /// COM（MTA）+ MFStartup 各一次；失败按启动期失败处理。
    fn mf_init() -> Result<(), String> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|error| format!("MFStartup: {error}"))
        }
    }

    /// 打开源读取器并把输出类型协商成「RGB32 + 声明几何」。
    ///
    /// 打开 MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING 才有色彩转换 / 缩放 MFT，
    /// 否则 RGB32 输出协商不出来（与 src/ui/layout/video_wallpaper.rs 同口径）。
    fn open_reader_raw(path: &Path, width: u32, height: u32) -> Result<IMFSourceReader, String> {
        if !path.is_file() {
            return Err(format!("视频文件不存在: {}", path.display()));
        }
        if width == 0 || height == 0 {
            return Err(format!("非法的输出几何: {width}x{height}"));
        }
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        unsafe {
            let mut attributes: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attributes, 2)
                .map_err(|error| format!("MFCreateAttributes: {error}"))?;
            let attributes = attributes.ok_or_else(|| "MFCreateAttributes 返回空".to_string())?;
            attributes
                .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
                .map_err(|error| format!("启用视频处理失败: {error}"))?;

            let url = HSTRING::from(path.display().to_string());
            let reader = MFCreateSourceReaderFromURL(&url, &attributes).map_err(|error| {
                format!("MFCreateSourceReaderFromURL({}): {error}", path.display())
            })?;

            reader
                .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
                .map_err(|error| format!("取消全流选择失败: {error}"))?;
            reader
                .SetStreamSelection(stream, true)
                .map_err(|error| format!("选择视频流失败: {error}"))?;

            let media_type =
                MFCreateMediaType().map_err(|error| format!("MFCreateMediaType: {error}"))?;
            media_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|error| format!("设置主类型失败: {error}"))?;
            media_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
                .map_err(|error| format!("设置子类型（RGB32）失败: {error}"))?;
            media_type
                .SetUINT64(
                    &MF_MT_FRAME_SIZE,
                    ((width as u64) << 32) | u64::from(height),
                )
                .map_err(|error| format!("设置输出帧尺寸失败: {error}"))?;
            reader
                .SetCurrentMediaType(stream, None, &media_type)
                .map_err(|error| format!("SetCurrentMediaType(RGB32 {width}x{height}): {error}"))?;
            Ok(reader)
        }
    }

    /// 把 IMF 样本的 RGB32 转成 RGBA8（alpha=255）写进 out。
    ///
    /// MF 的 RGB32 在内存里是 BGRA、自上而下（src/ui/layout/video_wallpaper.rs 的格式结论：
    /// 绿色顶条翻到下面去了，说明不是 DIB 那种自下而上），所以这里只做 BGRA→RGBA，不做翻转。
    fn fill_from_sample(
        sample: &IMFSample,
        width: u32,
        height: u32,
        out: &mut Vec<u8>,
    ) -> Result<(), String> {
        let frame_bytes = (width as usize) * (height as usize) * 4;
        out.resize(frame_bytes, 0);
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }
            .map_err(|error| format!("ConvertToContiguousBuffer: {error}"))?;
        let mut pointer: *mut u8 = std::ptr::null_mut();
        let mut length: u32 = 0;
        unsafe { buffer.Lock(&mut pointer, None, Some(&mut length)) }
            .map_err(|error| format!("样本 Lock 失败: {error}"))?;
        // SAFETY: Lock 成功时 pointer/length 描述一块本进程可读的连续缓冲区，长度由 MF 给出；
        // 在 Unlock 之前一直有效，且该缓冲区与本进程的 out 不重叠。
        let source = unsafe { std::slice::from_raw_parts(pointer, length as usize) };
        let pitch = row_pitch(source.len(), width, height);
        let converted = bgra_to_rgba(source, width as usize, height as usize, pitch, out);
        let unlock = unsafe { buffer.Unlock() };
        unlock.map_err(|error| format!("样本 Unlock 失败: {error}"))?;
        if !converted {
            return Err(format!(
                "样本字节数 {length} 与声明几何 {width}x{height}（pitch={pitch}）不符"
            ));
        }
        Ok(())
    }

    /// BGRA → RGBA（alpha 固定 255）。几何/跨度先校验，任何越界都返回 false 而不是 panic。
    fn bgra_to_rgba(
        source: &[u8],
        width: usize,
        height: usize,
        pitch: usize,
        out: &mut [u8],
    ) -> bool {
        let row_bytes = width * 4;
        if pitch < row_bytes || width == 0 || height == 0 {
            return false;
        }
        if source.len() < pitch * height || out.len() < row_bytes * height {
            return false;
        }
        for y in 0..height {
            let source_row = y * pitch;
            let target_row = y * row_bytes;
            for x in 0..width {
                let from = source_row + x * 4;
                let to = target_row + x * 4;
                out[to] = source[from + 2];
                out[to + 1] = source[from + 1];
                out[to + 2] = source[from];
                out[to + 3] = 255;
            }
        }
        true
    }

    /// 行跨度：正常是 width * 4（03 §4.5 冻结的 pitch 口径）；个别 MFT 会给出更宽的行，
    /// 这里按「总长 / 高度」反推，推不出来就退回紧凑行宽（随后由 bgra_to_rgba 的长度校验兜底）。
    fn row_pitch(length: usize, width: u32, height: u32) -> usize {
        let tight = (width as usize) * 4;
        let height = height as usize;
        if height == 0 || length == tight * height {
            return tight;
        }
        if length.is_multiple_of(height) {
            let candidate = length / height;
            if candidate >= tight {
                return candidate;
            }
        }
        tight
    }

    // ---------------------------------------------------------------------------
    // 小工具
    // ---------------------------------------------------------------------------

    /// 段 header 里的 producer_pid（03 §5：offset 112，u32 小端）。
    fn header_producer_pid(header: &[u8]) -> Option<u32> {
        let bytes = header.get(PRODUCER_PID_OFFSET..PRODUCER_PID_OFFSET + 4)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// 从 REQUEST 的 JSON 里取视频路径：字段名在 UI 侧冻结前先做兼容解析。
    fn video_path_from_json(value: &Value) -> Option<PathBuf> {
        for key in ["path", "file", "input", "video"] {
            if let Some(text) = value.get(key).and_then(Value::as_str) {
                if !text.trim().is_empty() {
                    return Some(PathBuf::from(text));
                }
            }
        }
        None
    }
}
