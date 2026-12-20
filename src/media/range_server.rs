//! Minimal loopback HTTP byte-range server for native playback backends.
//!
//! One [ByteSource] is exposed over HTTP/1.1 without external crates. The server
//! binds only to `127.0.0.1` on an ephemeral port by default. Requests are served
//! by worker threads; the default concurrency is one so a seeking player cannot
//! make TDLib issue competing windows. A higher limit can be selected for local
//! or already-buffered sources.
//!
//! Each connection handles one request and is closed afterwards. This keeps the
//! implementation small and is sufficient for libmpv/GStreamer HTTP inputs.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::tdlib::stream_source::{ByteSource, SourceError};

const MAX_HEADER_BYTES: usize = 16 * 1024;
const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
const IO_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_CHUNK: usize = 64 * 1024;

/// One live GET served by the loopback server. A newer range request (the
/// player seeking) supersedes every older one: the old read is aborted and its
/// socket closed, so it can no longer compete for the single TDLib download
/// window. Without aborting the old request, it keeps re-claiming the window
/// and cancels the seek request's download indefinitely.
struct ActiveRequest {
    id: u64,
    abandoned: Arc<AtomicBool>,
}

/// Loopback HTTP server exposing an [Arc<dyn ByteSource>].
pub struct RangeServer {
    state: Arc<ServerState>,
    acceptor: Option<JoinHandle<()>>,
}

impl RangeServer {
    /// Bind `127.0.0.1:0` and serialize requests.
    pub fn bind(source: Arc<dyn ByteSource>) -> io::Result<Self> {
        Self::with_concurrency(source, 1)
    }

    /// Bind `127.0.0.1:0` with a caller-selected concurrency limit.
    /// Values below one are clamped to one.
    pub fn with_concurrency(
        source: Arc<dyn ByteSource>,
        max_connections: usize,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let state = Arc::new(ServerState {
            source,
            listener,
            address,
            closed: AtomicBool::new(false),
            limit: Arc::new(RequestLimit {
                max: max_connections.max(1),
                active: Mutex::new(0),
                cv: Condvar::new(),
            }),
            next_connection: AtomicU64::new(1),
            workers: Mutex::new(Vec::new()),
            streams: Mutex::new(HashMap::new()),
            active: Mutex::new(Vec::new()),
        });
        let acceptor_state = Arc::clone(&state);
        let acceptor = thread::Builder::new()
            .name("range-server-accept".to_owned())
            .spawn(move || accept_loop(acceptor_state))?;
        Ok(Self {
            state,
            acceptor: Some(acceptor),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.state.address
    }

    /// HTTP origin suitable for `libmpv`/`GStreamer` (no trailing slash).
    pub fn url(&self) -> String {
        format!("http://{}", self.state.address)
    }

    /// Stop accepting, cancel the source to unblock readers, and shut down all
    /// active sockets. Dropping the server performs the same cleanup and joins
    /// its threads.
    pub fn close(&self) {
        if self.state.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.state.source.cancel();
        self.state.limit.cv.notify_all();
        let streams: Vec<_> = self
            .state
            .streams
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .values()
            .cloned()
            .collect();
        for stream in streams {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        // Wake the non-blocking accept loop promptly.
        let _ = TcpStream::connect(self.state.address);
    }
}

impl Drop for RangeServer {
    fn drop(&mut self) {
        self.close();
        if let Some(acceptor) = self.acceptor.take() {
            let _ = acceptor.join();
        }
        let workers = std::mem::take(
            &mut *self
                .state
                .workers
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        );
        for worker in workers {
            let _ = worker.join();
        }
    }
}

struct ServerState {
    source: Arc<dyn ByteSource>,
    listener: TcpListener,
    address: SocketAddr,
    closed: AtomicBool,
    limit: Arc<RequestLimit>,
    next_connection: AtomicU64,
    workers: Mutex<Vec<JoinHandle<()>>>,
    streams: Mutex<HashMap<u64, Arc<TcpStream>>>,
    active: Mutex<Vec<ActiveRequest>>,
}

struct RequestLimit {
    max: usize,
    active: Mutex<usize>,
    cv: Condvar,
}

struct RequestPermit {
    limit: Arc<RequestLimit>,
}

impl RequestLimit {
    fn acquire(self: &Arc<Self>, closed: &AtomicBool) -> Option<RequestPermit> {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            if closed.load(Ordering::SeqCst) {
                return None;
            }
            if *active < self.max {
                *active += 1;
                return Some(RequestPermit {
                    limit: Arc::clone(self),
                });
            }
            active = self
                .cv
                .wait_timeout(active, Duration::from_millis(20))
                .unwrap_or_else(|error| error.into_inner())
                .0;
        }
    }
}

impl Drop for RequestPermit {
    fn drop(&mut self) {
        let mut active = self
            .limit
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *active = active.saturating_sub(1);
        self.limit.cv.notify_all();
    }
}

fn accept_loop(state: Arc<ServerState>) {
    loop {
        if state.closed.load(Ordering::SeqCst) {
            break;
        }
        match state.listener.accept() {
            Ok((stream, _)) => {
                if state.closed.load(Ordering::SeqCst) {
                    drop(stream);
                    continue;
                }
                let worker_state = Arc::clone(&state);
                let worker = thread::Builder::new()
                    .name("range-server-request".to_owned())
                    .spawn(move || serve_worker(worker_state, stream))
                    .ok();
                let mut workers = state
                    .workers
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                workers.retain(|worker| !worker.is_finished());
                // 线程起不来只影响这一个请求：记一笔就继续接下一个（H12 / V3）。
                if let Some(worker) = worker {
                    workers.push(worker);
                } else {
                    eprintln!("[range-server] 请求线程启动失败，跳过本次请求");
                }
            }
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::Interrupted =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => break,
        }
    }
}

fn serve_worker(state: Arc<ServerState>, stream: TcpStream) {
    // The listener is nonblocking (accept is polled). Windows sockets inherit
    // that mode, which turned large `write_all` calls into spurious
    // WSAEWOULDBLOCK failures and truncated range responses; explicitly switch
    // the connection back to blocking so the write timeout applies instead.
    if let Err(error) = stream.set_nonblocking(false) {
        if std::env::var_os("TD_STREAM_LOG").is_some() {
            eprintln!("[stream] set_nonblocking(false) failed: {error}");
        }
        return;
    }
    let id = state.next_connection.fetch_add(1, Ordering::Relaxed);
    if let Ok(tracked) = stream.try_clone() {
        state
            .streams
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(id, Arc::new(tracked));
    }
    let result = serve_connection(Arc::clone(&state), stream, id);
    if std::env::var_os("TD_STREAM_LOG").is_some() {
        eprintln!("[stream] worker {id} finished: {result:?}");
    }
    // Close explicitly: a superseded worker may still be blocked writing to a
    // socket whose client already stopped reading, and the tracked clone would
    // otherwise keep the socket alive.
    if let Some(socket) = state
        .streams
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&id)
    {
        let _ = socket.shutdown(std::net::Shutdown::Both);
    }
    state
        .active
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .retain(|request| request.id != id);
    if state.closed.load(Ordering::SeqCst) || matches!(result, Err(SourceError::Cancelled)) {
        state.source.cancel();
    }
}

impl ServerState {
    /// Registers a new GET and supersedes every older live stream. The player
    /// reads a single HTTP source, so a second in-flight range request means the
    /// first one was abandoned by a seek; keeping it alive made both readers
    /// cancel each other's TDLib download window.
    fn begin_stream(&self, id: u64, abandoned: Arc<AtomicBool>) {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for request in active.iter() {
            if request.id == id {
                continue;
            }
            request.abandoned.store(true, Ordering::SeqCst);
            // 只标记遗弃，**不**主动 shutdown 旧连接。
            //
            // 这里不能 `shutdown(Both)` 直接拆旧 socket：FFmpeg 的 http 协议层在打开时会
            // 并发发多个连接探测 / 读取，新连接一进来就把旧连接拆掉，旧的那条会在刚写完
            // 响应头、body 还没开始发的时候被关闭，表现为
            //   Stream ends prematurely at 0, should be <file size>
            // 然后整个 URL 打不开（真机实测）。
            // 旧请求本身会在下一次 read 前检查 abandoned 并自行退出，不需要强杀。
        }
        active.push(ActiveRequest { id, abandoned });
    }
}

struct HttpRequest {
    method: String,
    headers: HashMap<String, String>,
}

fn read_request<R: BufRead>(reader: &mut R) -> io::Result<HttpRequest> {
    let mut request_line = String::new();
    read_line_limited(reader, &mut request_line, MAX_HEADER_BYTES)?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing method"))?;
    let _target = parts
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing target"))?;
    let version = parts
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing HTTP version"))?;
    if parts.next().is_some() || (version != "HTTP/1.1" && version != "HTTP/1.0") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid request line",
        ));
    }

    let mut headers = HashMap::new();
    let mut total = request_line.len() + 2;
    loop {
        let mut line = String::new();
        read_line_limited(reader, &mut line, MAX_HEADER_BYTES)?;
        total += line.len() + 2;
        if total > MAX_HEADER_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "headers too large",
            ));
        }
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid header"));
        };
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
    }
    Ok(HttpRequest {
        method: method.to_owned(),
        headers,
    })
}

fn read_line_limited<R: BufRead>(
    reader: &mut R,
    line: &mut String,
    limit: usize,
) -> io::Result<()> {
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete request",
            ));
        }
        let newline = buffer.iter().position(|byte| *byte == b'\n');
        let count = newline.map(|index| index + 1).unwrap_or(buffer.len());
        if line.len() + count > limit {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "line too large"));
        }
        let text = std::str::from_utf8(&buffer[..count])
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        line.push_str(text);
        reader.consume(count);
        if newline.is_some() {
            if line.ends_with('\n') {
                line.pop();
            }
            if line.ends_with('\r') {
                line.pop();
            }
            return Ok(());
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ByteRange {
    start: u64,
    /// Inclusive end, matching the HTTP header.
    end: u64,
}

impl ByteRange {
    fn len(self) -> u64 {
        self.end - self.start + 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RangeError {
    Malformed,
    Unsatisfiable,
}

fn parse_range_header(value: &str, total: u64) -> Result<ByteRange, RangeError> {
    let value = value.trim();
    let Some(prefix) = value.get(..6) else {
        return Err(RangeError::Malformed);
    };
    if !prefix.eq_ignore_ascii_case("bytes=") {
        return Err(RangeError::Malformed);
    }
    let spec = &value[6..];
    if spec.contains(',') {
        // Multi-range responses need multipart/byteranges, which players do not
        // require. Rejecting is safer than silently returning the wrong bytes.
        return Err(RangeError::Malformed);
    }
    if let Some(suffix) = spec.strip_prefix('-') {
        let suffix: u64 = suffix.trim().parse().map_err(|_| RangeError::Malformed)?;
        if suffix == 0 || total == 0 {
            return Err(RangeError::Unsatisfiable);
        }
        return Ok(ByteRange {
            start: total.saturating_sub(suffix),
            end: total - 1,
        });
    }
    let Some((start, end)) = spec.split_once('-') else {
        return Err(RangeError::Malformed);
    };
    let start: u64 = start.trim().parse().map_err(|_| RangeError::Malformed)?;
    let end = if end.trim().is_empty() {
        total.checked_sub(1).ok_or(RangeError::Unsatisfiable)?
    } else {
        end.trim().parse().map_err(|_| RangeError::Malformed)?
    };
    if start > end || start >= total {
        return Err(RangeError::Unsatisfiable);
    }
    Ok(ByteRange {
        start,
        end: end.min(total - 1),
    })
}

fn serve_connection(
    state: Arc<ServerState>,
    stream: TcpStream,
    id: u64,
) -> Result<(), SourceError> {
    stream
        .set_read_timeout(Some(HEADER_TIMEOUT))
        .map_err(SourceError::from)?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(SourceError::from)?;
    let mut reader = BufReader::new(stream);
    let request = match read_request(&mut reader) {
        Ok(request) => request,
        Err(_) => {
            write_error_head(reader.get_mut(), 400, "Bad Request", None, None)?;
            return Ok(());
        }
    };
    if std::env::var_os("TD_STREAM_LOG").is_some() {
        eprintln!(
            "[stream] request {} range={:?}",
            request.method,
            request.headers.get("range")
        );
    }
    if request.method != "GET" && request.method != "HEAD" {
        write_error_head(
            reader.get_mut(),
            405,
            "Method Not Allowed",
            None,
            Some("GET, HEAD"),
        )?;
        return Ok(());
    }

    let total = state.source.len();
    let range = match request.headers.get("range") {
        Some(value) => match parse_range_header(value, total) {
            Ok(range) => Some(range),
            Err(_) => {
                write_error_head(
                    reader.get_mut(),
                    416,
                    "Range Not Satisfiable",
                    Some(format!("bytes */{total}")),
                    None,
                )?;
                return Ok(());
            }
        },
        None => None,
    };
    let (start, length, status, content_range) = match range {
        Some(range) => (
            range.start,
            range.len(),
            206,
            Some(format!("bytes {}-{}/{}", range.start, range.end, total)),
        ),
        None => (0, total, 200, None),
    };

    if request.method == "HEAD" {
        write_success_head(reader.get_mut(), status, length, content_range.as_deref())?;
        return Ok(());
    }
    let abandoned = Arc::new(AtomicBool::new(false));
    state.begin_stream(id, Arc::clone(&abandoned));
    let Some(_permit) = state.limit.acquire(&state.closed) else {
        return Ok(());
    };
    if abandoned.load(Ordering::SeqCst) {
        return Err(SourceError::Abandoned);
    }
    stream_range(
        &state,
        reader.get_mut(),
        start,
        length,
        status,
        content_range.as_deref(),
        &abandoned,
    )
}

fn stream_range(
    state: &ServerState,
    stream: &mut TcpStream,
    mut offset: u64,
    mut remaining: u64,
    status: u16,
    content_range: Option<&str>,
    abandoned: &Arc<AtomicBool>,
) -> Result<(), SourceError> {
    // 状态行和响应头立刻发出，body 跟着下载进度写：seek 到还没下载的区间时
    // 超时报错，flush seek 之后的管线再也起不来。
    write_success_head(stream, status, remaining, content_range)?;
    let mut buffer = [0u8; STREAM_CHUNK];
    while remaining > 0 {
        if state.closed.load(Ordering::SeqCst) || state.source.is_cancelled() {
            return Err(SourceError::Cancelled);
        }
        if abandoned.load(Ordering::SeqCst) {
            return Err(SourceError::Abandoned);
        }
        let want = remaining.min(STREAM_CHUNK as u64) as usize;
        // 头已经发出去了：读失败只能关连接（客户端按截断的响应体报错），
        // 不能再补一个错误状态码。
        let read = state
            .source
            .read_at_abandonable(offset, &mut buffer[..want], abandoned)?;
        if read == 0 || read > want {
            return Err(SourceError::Failed(
                "source returned an invalid read length".into(),
            ));
        }
        stream
            .write_all(&buffer[..read])
            .map_err(SourceError::from)?;
        offset += read as u64;
        remaining -= read as u64;
    }
    Ok(())
}

fn write_success_head(
    stream: &mut TcpStream,
    status: u16,
    length: u64,
    content_range: Option<&str>,
) -> io::Result<()> {
    let reason = if status == 206 {
        "Partial Content"
    } else {
        "OK"
    };
    let mut head = String::new();
    let _ = write!(
        head,
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {length}\r\nAccept-Ranges: bytes\r\nContent-Type: application/octet-stream\r\n"
    );
    if let Some(content_range) = content_range {
        let _ = write!(head, "Content-Range: {content_range}\r\n");
    }
    head.push_str("Connection: close\r\n\r\n");
    stream.write_all(head.as_bytes())
}

fn write_error_head(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_range: Option<String>,
    allow: Option<&str>,
) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: 0\r\nAccept-Ranges: bytes\r\nConnection: close\r\n"
    );
    if let Some(content_range) = content_range {
        let _ = write!(head, "Content-Range: {content_range}\r\n");
    }
    if let Some(allow) = allow {
        let _ = write!(head, "Allow: {allow}\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())
}
