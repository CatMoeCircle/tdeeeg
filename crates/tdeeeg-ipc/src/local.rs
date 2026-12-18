//! 本地 socket 传输：Windows 命名管道 / Unix domain socket，统一由 interprocess 2.4 抽象。
//!
//! 端点名形态（冻结口径）：
//! - Windows：给了完整 \\.\pipe\\<name> 就原样用，否则拼成 \\.\pipe\\<name>；
//! - Unix：给了绝对路径就原样用，否则拼到 std::env::temp_dir()/tdeeeg-<name>.sock。
//!
//! ## 读侧线程
//!
//! interprocess 2.4.10 的 Windows 命名管道**不支持接收超时**（set_recv_timeout 与
//! RecvHalf::set_timeout 直接返回 Unsupported，源码 os/windows/named_pipe/local_socket/stream.rs），
//! 只有 Unix UDS 才有 SO_RCVTIMEO。为了三平台同一套语义（且不靠轮询空转 CPU），
//! 这里统一用「阻塞读线程 + 有界通道」：读线程按帧推进（半帧字节由 FrameReader 内部保留），
//! recv_timeout 退化成通道超时，语义与 socket 读超时一致：
//! 超时 Ok(None)、对端关闭 Err(ConnectionClosed)。
//! 有界通道同时给了背压：消费端变慢 → 读线程阻塞 → socket 接收缓冲填满 → 对端写阻塞
//! （契约第 9 节「控制面消息不丢」）。
//!
//! ## 生命周期边界（未验证，按契约第 14 节记录）
//!
//! 读线程持有底层连接的读句柄，所以 drop LocalTransport 不会立刻关闭 socket：
//! 对端要看到 EOF，得等本进程读线程退出（对端关闭 / 进程退出）或进程被杀。
//! 拆链路径由超时驱动（握手 2s/10s、SHUTDOWN 后强杀），不依赖这一条。

use std::{
    io,
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use interprocess::local_socket::{
    traits::{Listener as ListenerTrait, Stream as StreamTrait},
    GenericFilePath, Listener, ListenerNonblockingMode, ListenerOptions, Stream, ToFsName,
};

use crate::{
    error::{Error, Result},
    frame::{Frame, FrameReader, FrameWriter},
    transport::Transport,
};

/// 读线程 → recv_timeout 的有界通道容量（帧）。
const READER_QUEUE_CAPACITY: usize = 1024;
/// accept_timeout 的 accept 轮询间隔。
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(2);
/// connect_retry 的最小重试间隔（0 会让重试退化成忙等）。
const CONNECT_RETRY_MIN_INTERVAL: Duration = Duration::from_millis(5);

/// 端点名解析：裸名补成平台默认形态，完整名/绝对路径原样使用。
#[cfg(windows)]
fn resolve_endpoint(name: &str) -> String {
    const PIPE_PREFIX: &str = "\\\\.\\pipe\\";
    if name.starts_with(PIPE_PREFIX) {
        name.to_owned()
    } else {
        format!("{PIPE_PREFIX}{name}")
    }
}

#[cfg(unix)]
fn resolve_endpoint(name: &str) -> String {
    if std::path::Path::new(name).is_absolute() {
        return name.to_owned();
    }
    std::env::temp_dir()
        .join(format!("tdeeeg-{name}.sock"))
        .to_string_lossy()
        .into_owned()
}

/// 把端点名映射成 interprocess 的名字（Windows 走命名管道路径，Unix 走 socket 文件路径）。
fn endpoint_name(endpoint: &str) -> Result<interprocess::local_socket::Name<'static>> {
    endpoint
        .to_fs_name::<GenericFilePath>()
        .map(|name| name.into_owned())
        .map_err(Error::Io)
}

/// 绑定端点（先启动的一端；契约第 2.3 节里是 UI）。
///
/// 端点已被占用时返回 I/O 错误（AddrInUse）：是「旧实例还在」还是「崩溃残留」由调用方判定。
pub fn bind(name: &str) -> Result<LocalListener> {
    LocalListener::bind(name)
}

/// 已绑定、等待连接的服务端端点。
pub struct LocalListener {
    listener: Listener,
    name: String,
}

impl LocalListener {
    /// 绑定端点，见 bind。
    pub fn bind(name: &str) -> Result<Self> {
        let endpoint = resolve_endpoint(name);
        let listener: Listener = ListenerOptions::new()
            .name(endpoint_name(&endpoint)?)
            .create_sync()
            .map_err(Error::Io)?;
        #[cfg(unix)]
        {
            // 契约第 12 节：socket 文件权限 0600（父目录 0700 由数据目录创建方负责）。
            // interprocess 2.4.10 没有公开的 mode 构建器（只有 crate 内部 set_mode），
            // 所以 bind 之后用 std 补一次权限。
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&endpoint, std::fs::Permissions::from_mode(0o600))
                .map_err(Error::Io)?;
        }
        Ok(Self {
            listener,
            name: endpoint,
        })
    }

    /// 本端点解析后的完整名字（Windows 是 \\.\pipe\\...，Unix 是 socket 文件路径）。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 阻塞等待一个客户端连接。
    pub fn accept(&self) -> Result<LocalTransport> {
        let stream = ListenerTrait::accept(&self.listener).map_err(Error::Io)?;
        LocalTransport::spawn(stream)
    }

    /// 在 timeout 内等待一个客户端连接；Ok(None) = 超时（契约第 2.3 节的 10s accept 兜底）。
    ///
    /// 等待期间把 listener 切到非阻塞 accept 并轮询，返回前恢复原模式。
    /// Windows 命名管道本来就要求周期性调用 accept（见 interprocess 的
    /// traits::Listener::accept 平台说明），轮询正好满足这一点。
    pub fn accept_timeout(&self, timeout: Duration) -> Result<Option<LocalTransport>> {
        let deadline = Instant::now() + timeout;
        ListenerTrait::set_nonblocking(&self.listener, ListenerNonblockingMode::Accept)
            .map_err(Error::Io)?;
        let accepted: Result<Option<LocalTransport>> = loop {
            match ListenerTrait::accept(&self.listener) {
                Ok(stream) => break LocalTransport::spawn(stream).map(Some),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        break Ok(None);
                    }
                    thread::sleep(ACCEPT_POLL_INTERVAL);
                }
                Err(error) => break Err(Error::Io(error)),
            }
        };
        ListenerTrait::set_nonblocking(&self.listener, ListenerNonblockingMode::Neither)
            .map_err(Error::Io)?;
        accepted
    }
}

/// 连接端点（后启动的一端）。单次尝试，阻塞到成功或确定失败。
pub fn connect(name: &str) -> Result<LocalTransport> {
    let endpoint = resolve_endpoint(name);
    let stream = <Stream as StreamTrait>::connect(endpoint_name(&endpoint)?).map_err(Error::Io)?;
    LocalTransport::spawn(stream)
}

/// 在 budget 内反复尝试连接（契约第 2.3 节：core 侧最多重试 3s）。
///
/// 预算耗尽时返回**最后一次**的 I/O 错误，保留最具体的诊断信息。
pub fn connect_retry(name: &str, budget: Duration, interval: Duration) -> Result<LocalTransport> {
    let interval = interval.max(CONNECT_RETRY_MIN_INTERVAL);
    let deadline = Instant::now() + budget;
    loop {
        match connect(name) {
            Ok(transport) => return Ok(transport),
            Err(error) => {
                if Instant::now() >= deadline {
                    return Err(error);
                }
                thread::sleep(interval);
            }
        }
    }
}

/// 已连接的本地 socket 传输端点。
///
/// try_clone 出来的句柄共享同一个连接、同一条读线程和同一个写锁，
/// 因此可以一个给读线程、一个给写线程，写入仍然一帧一次、不交错。
pub struct LocalTransport {
    inner: Arc<Inner>,
}

struct Inner {
    sink: LocalSink,
    // trait 的 recv_timeout 是 &self，std mpsc 的 Receiver 不是 Sync，所以用 Mutex 做 interior mutability。
    receiver: Mutex<Receiver<Frame>>,
    reader_error: Arc<Mutex<Option<Error>>>,
}

impl Inner {
    /// 读线程终止原因；没有具体错误时按对端关闭处理。
    fn take_error(&self) -> Error {
        self.reader_error
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
            .unwrap_or(Error::ConnectionClosed)
    }
}

impl LocalTransport {
    /// 起读线程并返回端点；线程启动失败即视为连接建立失败。
    fn spawn(stream: Stream) -> Result<Self> {
        let stream = Arc::new(stream);
        let (sender, receiver) = mpsc::sync_channel(READER_QUEUE_CAPACITY);
        let reader_error = Arc::new(Mutex::new(None));
        let thread_stream = Arc::clone(&stream);
        let thread_error = Arc::clone(&reader_error);
        thread::Builder::new()
            .name("tdeeeg-ipc-reader".to_string())
            .spawn(move || read_frames(thread_stream.as_ref(), sender, thread_error))
            .map_err(Error::Io)?;
        Ok(Self {
            inner: Arc::new(Inner {
                sink: LocalSink {
                    stream,
                    write_lock: Mutex::new(()),
                },
                receiver: Mutex::new(receiver),
                reader_error,
            }),
        })
    }

    /// 克隆一个共享同一连接的句柄（读线程、写锁、错误槽都共享）。
    pub fn try_clone(&self) -> Result<Self> {
        Ok(Self {
            inner: Arc::clone(&self.inner),
        })
    }
}

impl Transport for LocalTransport {
    fn send(&self, frame: Frame) -> Result<()> {
        self.inner.sink.send_frame(&frame)
    }

    fn recv_timeout(&self, timeout: Duration) -> Result<Option<Frame>> {
        let receiver = self
            .inner
            .receiver
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        match receiver.recv_timeout(timeout) {
            Ok(frame) => Ok(Some(frame)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(self.inner.take_error()),
        }
    }
}

/// LocalTransport 的写端：同一个 socket 句柄 + 一把写锁。
struct LocalSink {
    stream: Arc<Stream>,
    write_lock: Mutex<()>,
}

impl LocalSink {
    fn send_frame(&self, frame: &Frame) -> Result<()> {
        // 写锁保证每帧一次 write_all、帧之间不交错（契约第 4 节规则 4）。
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        FrameWriter::new(self.stream.as_ref()).write_frame(frame)
    }
}

/// 读线程主体：阻塞读帧 → 有界通道；EOF / I/O 错误终止并把原因留给 recv_timeout。
fn read_frames(stream: &Stream, sender: SyncSender<Frame>, error: Arc<Mutex<Option<Error>>>) {
    let mut reader = FrameReader::new(stream);
    loop {
        match reader.read_frame() {
            Ok(frame) => {
                if sender.send(frame).is_err() {
                    // 接收端（LocalTransport）已经 drop，读线程随之退出。
                    return;
                }
            }
            Err(failure) => {
                *error.lock().unwrap_or_else(|poison| poison.into_inner()) =
                    Some(classify(failure));
                return;
            }
        }
    }
}

/// 帧层把干净 EOF 报成 Io(UnexpectedEof)；传输层契约要求对端关闭是 ConnectionClosed。
fn classify(failure: Error) -> Error {
    match failure {
        Error::Io(io_error) if io_error.kind() == io::ErrorKind::UnexpectedEof => {
            Error::ConnectionClosed
        }
        other => other,
    }
}
