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

    pub fn is_closed(&self) -> bool {
        self.state.closed.load(Ordering::SeqCst)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tdlib::stream_source::CancelToken;
    use std::io::Read;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    struct MemorySource {
        bytes: Vec<u8>,
        cancel: CancelToken,
        reads: AtomicUsize,
    }

    impl MemorySource {
        fn new(bytes: Vec<u8>) -> Self {
            Self {
                bytes,
                cancel: CancelToken::new(),
                reads: AtomicUsize::new(0),
            }
        }
    }

    impl ByteSource for MemorySource {
        fn len(&self) -> u64 {
            self.bytes.len() as u64
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, SourceError> {
            if self.cancel.is_cancelled() {
                return Err(SourceError::Cancelled);
            }
            if buf.is_empty() || offset >= self.len() {
                return Ok(0);
            }
            let start = offset as usize;
            let count = buf.len().min(self.bytes.len() - start);
            buf[..count].copy_from_slice(&self.bytes[start..start + count]);
            self.reads.fetch_add(1, Ordering::SeqCst);
            Ok(count)
        }

        fn cancel(&self) {
            self.cancel.cancel();
        }

        fn is_cancelled(&self) -> bool {
            self.cancel.is_cancelled()
        }
    }

    struct HttpResponse {
        status: u16,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    }

    fn raw_request(address: SocketAddr, method: &str, range: Option<&str>) -> Vec<u8> {
        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request = format!("{method} /media HTTP/1.1\r\nHost: localhost\r\n");
        if let Some(range) = range {
            let _ = write!(request, "Range: {range}\r\n");
        }
        request.push_str("Connection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        response
    }

    fn request(address: SocketAddr, method: &str, range: Option<&str>) -> HttpResponse {
        let response = raw_request(address, method, range);
        let split = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("response header terminator");
        let head = String::from_utf8_lossy(&response[..split]);
        let mut lines = head.lines();
        let status = lines
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|status| status.parse().ok())
            .expect("HTTP status");
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
            }
        }
        HttpResponse {
            status,
            headers,
            body: response[split + 4..].to_vec(),
        }
    }

    /// 「等数据」的流被关闭时，RangeServer::drop 必须先让阻塞读返回再 join，
    /// 否则 UI 线程会被钉在 pthread_join 上 >5s（真机 ANR 的线程栈见 docs/changes）。
    #[test]
    fn drop_is_bounded_while_a_reader_waits_for_data() {
        struct NullSink;

        impl crate::tdlib::file_stream::RequestSink for NullSink {
            fn send(&self, _request: serde_json::Value) {}
        }

        // 真实 file_stream 服务 + 没有 TDLib 数据：worker 会停在 ensure_range 里等下载。
        let service = crate::tdlib::file_stream::FileStreamService::new(Arc::new(NullSink));
        let source: Arc<dyn ByteSource> = Arc::new(service.source(7, 4 * 1024 * 1024));
        let server = RangeServer::bind(Arc::clone(&source)).expect("bind range server");
        let address = server.local_addr();
        // 客户端只发请求、不等数据。
        let client = thread::spawn(move || {
            let mut stream = TcpStream::connect(address).expect("connect range server");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            let request = concat!(
                "GET /media HTTP/1.1\r\n",
                "Host: localhost\r\n",
                "Range: bytes=0-1048575\r\n",
                "Connection: close\r\n\r\n"
            );
            stream.write_all(request.as_bytes()).expect("write request");
            let mut scratch = [0u8; 256];
            let _ = stream.read(&mut scratch);
        });
        thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        drop(server);
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(1),
            "RangeServer::drop 应在一秒内返回，实际 {elapsed:?}"
        );
        let _ = client.join();
    }

    fn sample_source() -> Arc<MemorySource> {
        Arc::new(MemorySource::new(
            b"0123456789abcdefghijklmnopqrstuvwxyz".to_vec(),
        ))
    }

    #[test]
    fn parses_closed_open_and_suffix_ranges() {
        assert_eq!(
            parse_range_header("bytes=0-0", 10),
            Ok(ByteRange { start: 0, end: 0 })
        );
        assert_eq!(
            parse_range_header("bytes=3-20", 10),
            Ok(ByteRange { start: 3, end: 9 })
        );
        assert_eq!(
            parse_range_header("bytes=8-", 10),
            Ok(ByteRange { start: 8, end: 9 })
        );
        assert_eq!(
            parse_range_header("bytes=-3", 10),
            Ok(ByteRange { start: 7, end: 9 })
        );
        assert_eq!(
            parse_range_header("bytes=-99", 10),
            Ok(ByteRange { start: 0, end: 9 })
        );
        assert_eq!(
            parse_range_header("items=0-1", 10),
            Err(RangeError::Malformed)
        );
        assert_eq!(
            parse_range_header("bytes=0-1,3-4", 10),
            Err(RangeError::Malformed)
        );
        assert_eq!(
            parse_range_header("bytes=4-2", 10),
            Err(RangeError::Unsatisfiable)
        );
        assert_eq!(
            parse_range_header("bytes=10-", 10),
            Err(RangeError::Unsatisfiable)
        );
        assert_eq!(
            parse_range_header("bytes=-0", 10),
            Err(RangeError::Unsatisfiable)
        );
        assert_eq!(
            parse_range_header("字节范围=0-1", 10),
            Err(RangeError::Malformed),
            "非 ASCII 头不能按字节切出非法字符串边界"
        );
    }

    #[test]
    fn range_get_returns_206_and_exact_bytes() {
        let source = sample_source();
        let server = RangeServer::bind(source.clone()).unwrap();
        assert!(server.local_addr().ip().is_loopback());
        let response = request(server.local_addr(), "GET", Some("bytes=3-8"));
        assert_eq!(response.status, 206);
        assert_eq!(
            response.headers.get("accept-ranges").map(String::as_str),
            Some("bytes")
        );
        assert_eq!(
            response.headers.get("content-range").map(String::as_str),
            Some("bytes 3-8/36")
        );
        assert_eq!(
            response.headers.get("content-length").map(String::as_str),
            Some("6")
        );
        assert_eq!(response.body, b"345678");
    }

    #[test]
    fn head_reports_range_without_a_body() {
        let source = sample_source();
        let server = RangeServer::bind(source.clone()).unwrap();
        let response = request(server.local_addr(), "HEAD", Some("bytes=4-7"));
        assert_eq!(response.status, 206);
        assert_eq!(
            response.headers.get("content-length").map(String::as_str),
            Some("4")
        );
        assert_eq!(
            response.headers.get("content-range").map(String::as_str),
            Some("bytes 4-7/36")
        );
        assert!(response.body.is_empty());
        assert_eq!(source.reads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn out_of_bounds_range_returns_416() {
        let source = sample_source();
        let server = RangeServer::bind(source).unwrap();
        let response = request(server.local_addr(), "GET", Some("bytes=100-200"));
        assert_eq!(response.status, 416);
        assert_eq!(
            response.headers.get("content-range").map(String::as_str),
            Some("bytes */36")
        );
        assert_eq!(
            response.headers.get("content-length").map(String::as_str),
            Some("0")
        );
        assert!(response.body.is_empty());
    }

    #[test]
    fn get_without_range_returns_the_whole_source() {
        let source = sample_source();
        let expected = source.bytes.clone();
        let server = RangeServer::bind(source).unwrap();
        let response = request(server.local_addr(), "GET", None);
        assert_eq!(response.status, 200);
        assert_eq!(
            response.headers.get("content-length").map(String::as_str),
            Some("36")
        );
        assert_eq!(response.body, expected);
    }

    #[test]
    fn continuous_seeks_return_the_requested_ranges() {
        let source = sample_source();
        let server = RangeServer::bind(source.clone()).unwrap();
        for (header, expected) in [
            ("bytes=0-3", &b"0123"[..]),
            ("bytes=20-25", &b"klmnop"[..]),
            ("bytes=2-6", &b"23456"[..]),
            ("bytes=32-35", &b"wxyz"[..]),
        ] {
            let response = request(server.local_addr(), "GET", Some(header));
            assert_eq!(response.status, 206, "range {header}");
            assert_eq!(response.body, expected, "range {header}");
        }
    }

    struct BlockingSource {
        state: Arc<(Mutex<bool>, Condvar)>,
        started: AtomicBool,
        waiters: AtomicUsize,
        cancels: AtomicUsize,
    }

    impl ByteSource for BlockingSource {
        fn len(&self) -> u64 {
            1024
        }

        fn read_at(&self, _offset: u64, _buf: &mut [u8]) -> Result<usize, SourceError> {
            self.started.store(true, Ordering::SeqCst);
            self.waiters.fetch_add(1, Ordering::SeqCst);
            let (lock, cv) = &*self.state;
            let mut cancelled = lock.lock().unwrap_or_else(|error| error.into_inner());
            while !*cancelled {
                cancelled = cv
                    .wait_timeout(cancelled, Duration::from_millis(10))
                    .unwrap_or_else(|error| error.into_inner())
                    .0;
            }
            drop(cancelled);
            self.waiters.fetch_sub(1, Ordering::SeqCst);
            Err(SourceError::Cancelled)
        }

        fn cancel(&self) {
            self.cancels.fetch_add(1, Ordering::SeqCst);
            let (lock, cv) = &*self.state;
            *lock.lock().unwrap_or_else(|error| error.into_inner()) = true;
            cv.notify_all();
        }

        fn is_cancelled(&self) -> bool {
            *self
                .state
                .0
                .lock()
                .unwrap_or_else(|error| error.into_inner())
        }
    }

    #[test]
    fn closing_server_cancels_a_blocked_fake_source() {
        let source = Arc::new(BlockingSource {
            state: Default::default(),
            started: AtomicBool::new(false),
            waiters: AtomicUsize::new(0),
            cancels: AtomicUsize::new(0),
        });
        let server = RangeServer::bind(source.clone()).unwrap();
        let client = {
            let address = server.local_addr();
            std::thread::spawn(move || raw_request(address, "GET", Some("bytes=0-10")))
        };
        let started = Instant::now();
        while !source.started.load(Ordering::SeqCst) && started.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(source.started.load(Ordering::SeqCst));
        server.close();
        assert!(server.is_closed());
        let response = client.join().unwrap();
        // 响应头先发（见 stream_range 的注释）：被取消时客户端拿到的是「有头、
        // 没有 body 字节」的响应。极端时序下 socket 可能在写头之前就关了。
        if !response.is_empty() {
            assert!(
                String::from_utf8_lossy(&response).starts_with("HTTP/1.1 206"),
                "cancelled stream should already carry a 206 head: {response:?}"
            );
            let head_end = response
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .map(|index| index + 4);
            assert_eq!(
                head_end,
                Some(response.len()),
                "cancelled stream must not write body bytes"
            );
        }
        assert!(source.cancels.load(Ordering::SeqCst) > 0);
        assert!(wait_until(Duration::from_secs(2), || {
            source.waiters.load(Ordering::SeqCst) == 0
        }));
    }

    /// 被更新的请求抢占时，旧 socket 会被服务端直接关掉：读错误是正常结果。
    fn request_allow_close(address: SocketAddr, range: &str) -> Vec<u8> {
        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let request = format!(
            "GET /media HTTP/1.1\r\nHost: localhost\r\nRange: {range}\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = Vec::new();
        let _ = stream.read_to_end(&mut response);
        response
    }

    /// offset 0 的读取一直阻塞，直到被新的 range 请求标记为 abandoned。
    struct SupersedeSource {
        bytes: Vec<u8>,
        blocked: AtomicBool,
        cancels: AtomicUsize,
    }

    impl ByteSource for SupersedeSource {
        fn len(&self) -> u64 {
            self.bytes.len() as u64
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, SourceError> {
            let start = offset as usize;
            let count = buf.len().min(self.bytes.len() - start);
            buf[..count].copy_from_slice(&self.bytes[start..start + count]);
            Ok(count)
        }

        fn read_at_abandonable(
            &self,
            offset: u64,
            buf: &mut [u8],
            abandoned: &AtomicBool,
        ) -> Result<usize, SourceError> {
            if offset == 0 {
                self.blocked.store(true, Ordering::SeqCst);
                while !abandoned.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(5));
                }
                return Err(SourceError::Abandoned);
            }
            self.read_at(offset, buf)
        }

        fn cancel(&self) {
            self.cancels.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn newer_range_request_abandons_the_older_blocked_read() {
        let source = Arc::new(SupersedeSource {
            bytes: (0..=255).collect(),
            blocked: AtomicBool::new(false),
            cancels: AtomicUsize::new(0),
        });
        let server = RangeServer::with_concurrency(source.clone(), 2).unwrap();
        let address = server.local_addr();
        let older = std::thread::spawn(move || request_allow_close(address, "bytes=0-9"));
        assert!(wait_until(Duration::from_secs(2), || {
            source.blocked.load(Ordering::SeqCst)
        }));
        // seek：新请求到达后必须先关闭旧连接、拿到窗口，而不是和旧读互相取消。
        let response = request(server.local_addr(), "GET", Some("bytes=100-103"));
        assert_eq!(response.status, 206);
        assert_eq!(response.body, vec![100u8, 101, 102, 103]);
        // 响应头先发（见 stream_range）：被抢占的请求可能已经拿到 206 头，
        // 但绝不能写出 body 字节。
        let older_response = older.join().unwrap();
        if !older_response.is_empty() {
            assert!(
                String::from_utf8_lossy(&older_response).starts_with("HTTP/1.1 206"),
                "abandoned request should carry a 206 head: {older_response:?}"
            );
            let head_end = older_response
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .map(|index| index + 4);
            assert_eq!(
                head_end,
                Some(older_response.len()),
                "abandoned request must not write a body"
            );
        }
        assert_eq!(
            source.cancels.load(Ordering::SeqCst),
            0,
            "abandoning one request must not cancel the shared playback source"
        );
    }

    /// HEAD 不带 Range 时要报完整长度（播放器用它判定文件可 seek）。
    #[test]
    fn head_without_range_reports_full_length() {
        let source = sample_source();
        let server = RangeServer::bind(source.clone()).unwrap();
        let response = request(server.local_addr(), "HEAD", None);
        assert_eq!(response.status, 200);
        assert_eq!(
            response.headers.get("content-length").map(String::as_str),
            Some("36")
        );
        assert!(response.headers.get("content-range").is_none());
        assert!(response.body.is_empty());
        assert_eq!(
            source.reads.load(Ordering::SeqCst),
            0,
            "HEAD 不能触发一次真实的字节读取"
        );
    }

    /// MP4 / MKV 的解复用器常发 `bytes=0-`（开放式结尾）：必须回 206 并带完整
    /// Content-Range，播放器据此确认服务端支持 seek。
    #[test]
    fn open_ended_range_returns_206_for_whole_file() {
        let source = sample_source();
        let server = RangeServer::bind(source).unwrap();
        let response = request(server.local_addr(), "GET", Some("bytes=0-"));
        assert_eq!(response.status, 206);
        assert_eq!(
            response.headers.get("content-range").map(String::as_str),
            Some("bytes 0-35/36")
        );
        assert_eq!(
            response.headers.get("content-length").map(String::as_str),
            Some("36")
        );
        assert_eq!(response.body.len(), 36);
    }

    /// 首字节迟迟不来（TDLib 还没把这段下下来）时，响应头必须先发出去。
    ///
    /// flush seek 之后的管线再也起不来（用户看到的卡死）。
    struct DelayedSource {
        release: Arc<(Mutex<bool>, Condvar)>,
        started: Arc<AtomicBool>,
    }

    impl ByteSource for DelayedSource {
        fn len(&self) -> u64 {
            32
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, SourceError> {
            self.started.store(true, Ordering::SeqCst);
            let (lock, cv) = &*self.release;
            let mut ready = lock.lock().unwrap_or_else(|error| error.into_inner());
            while !*ready {
                ready = cv
                    .wait_timeout(ready, Duration::from_millis(10))
                    .unwrap_or_else(|error| error.into_inner())
                    .0;
            }
            drop(ready);
            let start = usize::try_from(offset).unwrap_or(usize::MAX);
            if start >= 32 || buf.is_empty() {
                return Ok(0);
            }
            let count = buf.len().min(32 - start);
            buf[..count].fill(b'x');
            Ok(count)
        }
    }

    #[test]
    fn response_headers_arrive_before_the_first_body_byte() {
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let source = Arc::new(DelayedSource {
            release: Arc::clone(&release),
            started: Arc::new(AtomicBool::new(false)),
        });
        let server = RangeServer::bind(source.clone()).unwrap();
        let address = server.local_addr();
        let (sender, receiver) = std::sync::mpsc::channel();
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(address).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            stream
                .write_all(
                    b"GET /media HTTP/1.1\r\nHost: localhost\r\nRange: bytes=0-3\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                match stream.read(&mut byte) {
                    Ok(1) => head.push(byte[0]),
                    _ => break,
                }
            }
            let _ = sender.send(String::from_utf8_lossy(&head).into_owned());
            let mut rest = Vec::new();
            let _ = stream.read_to_end(&mut rest);
        });
        // 源的第一块数据还卡着：响应头必须已经到客户端手里。
        let head = receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("source 还没给字节时，响应头也应当已经发出");
        assert!(head.starts_with("HTTP/1.1 206"), "{head:?}");
        // 响应头先发、随后才去读源：源线程可能还没被调度到，直接断言会有竞态。
        // 头已经到了就说明 handler 已在处理这个请求，等它真正开始读源（数据仍被卡住）。
        assert!(
            wait_until(Duration::from_millis(500), || source
                .started
                .load(Ordering::SeqCst)),
            "响应头到达后，服务端应已开始读取源数据"
        );
        // 放行数据，收尾。
        let (lock, cv) = &*release;
        *lock.lock().unwrap_or_else(|error| error.into_inner()) = true;
        cv.notify_all();
        client.join().unwrap();
    }

    /// MKV / MP4 的解复用器会先读片尾（Cues / moov）再回到开头：两次 range 必须
    /// 各自返回正确字节，不能被「新请求抢占旧请求」的逻辑串了数据。
    #[test]
    fn demuxer_style_tail_seek_then_restart_returns_matching_bytes() {
        let source = sample_source();
        let server = RangeServer::bind(source).unwrap();
        let address = server.local_addr();
        let tail = request(address, "GET", Some("bytes=28-35"));
        assert_eq!(tail.status, 206);
        assert_eq!(tail.body, b"stuvwxyz");
        let start = request(address, "GET", Some("bytes=0-7"));
        assert_eq!(start.status, 206);
        assert_eq!(start.body, b"01234567");
    }

    fn wait_until(timeout: Duration, mut predicate: impl FnMut() -> bool) -> bool {
        let started = Instant::now();
        while started.elapsed() < timeout {
            if predicate() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        predicate()
    }
}
