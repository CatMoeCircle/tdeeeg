//! TDLib range downloading for native players.
//!
//! TDLib keeps one active download range per file. This service therefore owns
//! one serialized window per `file_id`, caches the contiguous prefix reported by
//! `getFileDownloadedPrefixSize`/`updateFile`, and replaces the window when a
//! reader seeks elsewhere. All transport calls are queued as JSON; the App UI
//! pump drains [take_requests] and sends them through its existing TDLib client.
//!
//! Blocking readers use a condition variable plus a short timeout. Cancellation
//! wakes them immediately and a stalled range has a finite deadline.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::tdlib::api::{td_api as td, TdRequest};
use crate::tdlib::stream_source::{ByteSource, SourceError, STREAM_SLACK_BYTES};

/// Maximum range passed to TDLib in one `downloadFile` request.
pub const STREAM_WINDOW_MAX: u64 = 8 * 1024 * 1024;
/// Default deadline for a blocking range wait.
pub const DEFAULT_ENSURE_TIMEOUT: Duration = Duration::from_secs(30);

const PLAY_PRIORITY: i32 = 32;
const STALL_RESEND: Duration = Duration::from_secs(10);
/// 文件尾部窗口（MP4 的 moov 常在这里）：优先下载完再恢复顺序读，
/// 否则顺序读的 offset 会不停把尾部窗口取消掉。
const TAIL_WINDOW: u64 = 4 * 1024 * 1024;
const STREAM_RETRY: Duration = Duration::from_secs(1);
const PREFIX_REFRESH: Duration = Duration::from_millis(400);
const CANCEL_POLL: Duration = Duration::from_millis(20);
const LOCAL_PATH_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PREFIX_RANGES: usize = 64;
/// A reader superseded by a newer HTTP range request may only take the download
/// window back after this much quiet time. This is the backstop that keeps an
/// abandoned request from fighting a fresh seek: the superseded reader keeps
/// waiting while the newer one downloads.
const SUPERSEDED_GRACE: Duration = Duration::from_millis(600);

/// Requests are handed to the existing UI-thread TDLib pump instead of calling
/// tdjson from player worker threads.
static REQUEST_QUEUE: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static SERVICE: OnceLock<Arc<FileStreamService>> = OnceLock::new();

struct GlobalSink;

impl RequestSink for GlobalSink {
    fn send(&self, request: Value) {
        if let Ok(mut queue) = REQUEST_QUEUE.lock() {
            queue.push(request);
        }
    }
}

/// Process-wide single-account stream service.
pub fn shared() -> &'static Arc<FileStreamService> {
    SERVICE.get_or_init(|| FileStreamService::new(Arc::new(GlobalSink)))
}

/// Drain all requests queued by the stream service. The App UI pump calls this
/// before sending its normal per-frame TDLib requests.
pub fn take_requests() -> Vec<Value> {
    REQUEST_QUEUE
        .lock()
        .map(|mut queue| std::mem::take(&mut *queue))
        .unwrap_or_default()
}

/// Forward a TDLib update or response to the stream service.
pub fn observe(update: &Value) {
    shared().observe(update);
}

/// Transport outlet. The global implementation only queues; tests may inject a
/// sink that synthesizes TDLib updates.
pub trait RequestSink: Send + Sync {
    fn send(&self, request: Value);
}

fn typed_request(request: impl Into<TdRequest>) -> Value {
    request.into().into_value()
}

fn saturating_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrefixApi {
    Unknown,
    Supported,
    Unsupported,
}

struct Inflight {
    offset: u64,
    limit: u64,
    epoch: u64,
}

struct FileState {
    size: u64,
    local_path: Option<PathBuf>,
    /// Sorted, disjoint, contiguous ranges: (start, exclusive end).
    prefixes: Vec<(u64, u64)>,
    downloaded_hint: u64,
    inflight: Option<Inflight>,
    /// Monotonic counter bumped every time a reader claims the download window.
    window_epoch: u64,
    last_window_request: Instant,
    users: usize,
    waiters: usize,
    cancelled: bool,
    cancel_sent: bool,
    last_error: Option<String>,
    last_progress: Instant,
    /// At least one stream request has been issued by this service.
    owned: bool,
    /// Another TDLib consumer was already downloading before our first request.
    external: bool,
    completed: bool,
    retry_after: Option<Instant>,
    last_prefix_at: Instant,
    waiting_since: Option<Instant>,
}

impl FileState {
    fn new(size: u64) -> Self {
        Self {
            size,
            local_path: None,
            prefixes: Vec::new(),
            downloaded_hint: 0,
            inflight: None,
            window_epoch: 0,
            last_window_request: Instant::now(),
            users: 0,
            waiters: 0,
            cancelled: false,
            cancel_sent: false,
            last_error: None,
            last_progress: Instant::now(),
            owned: false,
            external: false,
            completed: false,
            retry_after: None,
            last_prefix_at: Instant::now(),
            waiting_since: None,
        }
    }
}

struct State {
    files: HashMap<i32, FileState>,
    prefix_api: PrefixApi,
    seq: u64,
}

/// Windowed TDLib download service shared by all playback sources.
pub struct FileStreamService {
    state: Mutex<State>,
    cv: Condvar,
    sink: Arc<dyn RequestSink>,
    diagnostics: bool,
}

impl FileStreamService {
    pub fn new(sink: Arc<dyn RequestSink>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                files: HashMap::new(),
                prefix_api: PrefixApi::Unknown,
                seq: 0,
            }),
            cv: Condvar::new(),
            sink,
            diagnostics: std::env::var_os("TD_STREAM_LOG").is_some(),
        })
    }

    /// Register a consumer. Re-registering a cancelled entry starts a new
    /// playback lifetime after its previous readers have stopped.
    pub fn register(&self, file_id: i32, size: u64) {
        let mut state = self.lock();
        let entry = state
            .files
            .entry(file_id)
            .or_insert_with(|| FileState::new(size));
        entry.size = size;
        entry.users = entry.users.saturating_add(1);
        entry.cancelled = false;
        entry.cancel_sent = false;
        entry.last_error = None;
        entry.retry_after = None;
        entry.inflight = None;
        entry.waiting_since = None;
        entry.window_epoch = entry.window_epoch.wrapping_add(1);
        self.cv.notify_all();
    }

    /// Release one consumer. The last release cancels only a download owned by
    /// this service; manually started/full-file downloads remain untouched.
    pub fn release(&self, file_id: i32) {
        let mut cancel = false;
        {
            let mut state = self.lock();
            if let Some(entry) = state.files.get_mut(&file_id) {
                entry.users = entry.users.saturating_sub(1);
                if entry.users == 0 {
                    entry.cancelled = true;
                    entry.inflight = None;
                    if entry.owned && !entry.external && !entry.cancel_sent {
                        entry.cancel_sent = true;
                        cancel = true;
                    }
                    if entry.waiters == 0 {
                        state.files.remove(&file_id);
                    }
                }
            }
        }
        self.cv.notify_all();
        if cancel {
            self.send_cancel(file_id);
        }
    }

    /// Interrupt all current readers for a file and stop an owned download.
    pub fn cancel(&self, file_id: i32) {
        let mut cancel = false;
        {
            let mut state = self.lock();
            if let Some(entry) = state.files.get_mut(&file_id) {
                entry.cancelled = true;
                entry.inflight = None;
                if entry.owned && !entry.external && !entry.cancel_sent {
                    entry.cancel_sent = true;
                    cancel = true;
                }
                if entry.users == 0 && entry.waiters == 0 {
                    state.files.remove(&file_id);
                }
            }
        }
        self.cv.notify_all();
        if cancel {
            self.send_cancel(file_id);
        }
    }

    fn send_cancel(&self, file_id: i32) {
        if self.diagnostics {
            eprintln!("[stream] cancel file={file_id}");
        }
        self.sink
            .send(typed_request(td::cancel_download_file(file_id, false)));
    }

    pub fn len(&self, file_id: i32) -> Option<u64> {
        self.lock().files.get(&file_id).map(|entry| entry.size)
    }

    /// 整份文件的已下载字节 / 总字节（卡顿恢复判定用；界面缓冲百分比改为按
    /// 当前播放/跳转位置附近的窗口计算，见 `MediaSession::load_percent`）。
    pub fn download_progress(&self, file_id: i32) -> Option<(u64, u64)> {
        let state = self.lock();
        let entry = state.files.get(&file_id)?;
        let downloaded = entry
            .prefixes
            .iter()
            .map(|(start, end)| end.saturating_sub(*start))
            .fold(0u64, u64::saturating_add)
            .min(entry.size);
        Some((downloaded, entry.size))
    }

    /// 现在就能从 `offset` 连续读到多少字节（不阻塞，供 seek 判定用）。
    pub fn available_from(&self, file_id: i32, offset: u64) -> u64 {
        self.lock()
            .files
            .get(&file_id)
            .map(|entry| prefix_covered(entry, offset))
            .unwrap_or(0)
    }

    pub fn waiting_since(&self, file_id: i32) -> Option<Instant> {
        self.lock()
            .files
            .get(&file_id)
            .and_then(|entry| entry.waiting_since)
    }

    /// Ensure `[offset, offset + len)` is readable, subject to the default
    /// 30-second deadline.
    pub fn ensure_range(&self, file_id: i32, offset: u64, len: u64) -> Result<(), SourceError> {
        self.ensure_range_inner(file_id, offset, len, DEFAULT_ENSURE_TIMEOUT, None)
    }

    /// Ensure a range for one HTTP request. Flips to abort with
    /// [SourceError::Abandoned] when `abandoned` is set (the player opened a
    /// newer range request and stopped reading this socket).
    pub fn ensure_range_abandonable(
        &self,
        file_id: i32,
        offset: u64,
        len: u64,
        abandoned: &AtomicBool,
    ) -> Result<(), SourceError> {
        self.ensure_range_inner(
            file_id,
            offset,
            len,
            DEFAULT_ENSURE_TIMEOUT,
            Some(abandoned),
        )
    }

    fn ensure_range_inner(
        &self,
        file_id: i32,
        offset: u64,
        len: u64,
        timeout: Duration,
        abandoned: Option<&AtomicBool>,
    ) -> Result<(), SourceError> {
        if len == 0 {
            return Ok(());
        }
        let mut epoch = {
            let mut state = self.lock();
            let Some(entry) = state.files.get_mut(&file_id) else {
                return Err(SourceError::Failed("file is not registered".to_owned()));
            };
            if offset >= entry.size || len > entry.size - offset {
                return Err(SourceError::Failed(format!(
                    "range {offset}+{len} is outside file {file_id} size {}",
                    entry.size
                )));
            }
            entry.waiters = entry.waiters.saturating_add(1);
            entry.window_epoch
        };

        let started = Instant::now();
        // The window start this reader last claimed, so an aborted reader can
        // release it instead of leaving the next request waiting on a download
        // nobody is reading any more.
        let mut claimed: Option<u64> = None;
        let result = (|| -> Result<(), SourceError> {
            loop {
                if abandoned.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                    // The player opened a newer range request; drop this read
                    // without touching a window someone else might own.
                    self.release_claimed_window(file_id, claimed);
                    return Err(SourceError::Abandoned);
                }
                let now = Instant::now();
                let (covered, error, request, refresh_prefix, api, seq) = {
                    let mut state = self.lock();
                    let api = state.prefix_api;
                    state.seq = state.seq.wrapping_add(1);
                    let seq = state.seq;
                    let Some(entry) = state.files.get_mut(&file_id) else {
                        return Err(SourceError::Cancelled);
                    };
                    if entry.cancelled {
                        return Err(SourceError::Cancelled);
                    }
                    // 窗口下载完整落地后释放占用：被抢占的旧读/尾部等待者才能继续。
                    if entry.inflight.as_ref().is_some_and(|inflight| {
                        prefix_covered(entry, inflight.offset) >= inflight.limit
                    }) {
                        entry.inflight = None;
                    }
                    let available = prefix_covered(entry, offset);
                    let covered = available >= len;
                    let wanted = len.saturating_add(STREAM_SLACK_BYTES);
                    if available >= wanted {
                        entry.waiting_since = None;
                    } else if entry.waiting_since.is_none() {
                        entry.waiting_since = Some(now);
                    }

                    let error = entry.last_error.clone();
                    let mut request = None;
                    if !covered && error.is_none() {
                        let wanted_end = offset.saturating_add(wanted).min(entry.size);
                        let inflight_covers = entry.inflight.as_ref().is_some_and(|inflight| {
                            inflight.offset <= offset
                                && inflight.offset.saturating_add(inflight.limit) >= wanted_end
                        });
                        let acquire = if inflight_covers {
                            false
                        } else {
                            match &entry.inflight {
                                Some(inflight) => {
                                    let tail_start = entry.size.saturating_sub(TAIL_WINDOW);
                                    let want_tail = offset >= tail_start;
                                    let inflight_tail = inflight.offset >= tail_start;
                                    if inflight_tail
                                        && !want_tail
                                        && entry.last_progress.elapsed() < STALL_RESEND
                                    {
                                        // 尾部请求（MP4 moov）优先；顺序读等它完成，
                                        // 不再抢窗口（否则两边互相 cancel）。但尾部长时间
                                        // 无进展时必须让播放读接管，不能把整段 playback
                                        // 一起饿死。
                                        false
                                    } else if epoch < entry.window_epoch {
                                        // 更新的 HTTP range 请求已经接管窗口：不要再抢。
                                        false
                                    } else if inflight.offset == offset {
                                        entry.last_progress.elapsed() >= STALL_RESEND
                                    } else {
                                        true
                                    }
                                }
                                None => {
                                    if entry.retry_after.is_some_and(|at| now < at) {
                                        false
                                    } else if epoch < entry.window_epoch
                                        && entry.last_window_request.elapsed() < SUPERSEDED_GRACE
                                    {
                                        false
                                    } else {
                                        true
                                    }
                                }
                            }
                        };
                        if acquire {
                            // 从读者真正需要的偏移开始下载，而不是从 8MB 对齐的窗口
                            // 起点：seek 到窗口中段时首字节无需等前面几 MB 下完。
                            let limit =
                                STREAM_WINDOW_MAX.min(entry.size.saturating_sub(offset).max(1));
                            entry.window_epoch = entry.window_epoch.wrapping_add(1);
                            epoch = entry.window_epoch;
                            entry.last_window_request = now;
                            entry.last_progress = now;
                            entry.inflight = Some(Inflight {
                                offset,
                                limit,
                                epoch,
                            });
                            entry.last_error = None;
                            entry.retry_after = None;
                            entry.owned = true;
                            claimed = Some(epoch);
                            request = Some((offset, limit));
                        }
                    }
                    let refresh_prefix = !covered
                        && error.is_none()
                        && request.is_none()
                        && entry.inflight.is_some()
                        && entry.last_progress.elapsed() >= PREFIX_REFRESH
                        && entry.last_prefix_at.elapsed() >= PREFIX_REFRESH;
                    if refresh_prefix {
                        entry.last_prefix_at = now;
                    }
                    (covered, error, request, refresh_prefix, api, seq)
                };

                if let Some(error) = error {
                    return Err(SourceError::Failed(error));
                }
                if covered {
                    return Ok(());
                }
                if let Some((start, limit)) = request {
                    self.send_window_request(file_id, start, limit, api, seq);
                } else if refresh_prefix {
                    self.send_prefix_query(file_id, offset);
                }

                let elapsed = started.elapsed();
                if elapsed >= timeout {
                    return Err(SourceError::Timeout(timeout));
                }
                let state = self.lock();
                let wait = CANCEL_POLL.min(timeout.saturating_sub(elapsed));
                let _ = self
                    .cv
                    .wait_timeout(state, wait)
                    .unwrap_or_else(|error| error.into_inner());
            }
        })();

        if matches!(
            result,
            Err(SourceError::Abandoned) | Err(SourceError::Timeout(_))
        ) {
            self.release_claimed_window(file_id, claimed);
        }

        let mut remove = false;
        {
            let mut state = self.lock();
            if let Some(entry) = state.files.get_mut(&file_id) {
                entry.waiters = entry.waiters.saturating_sub(1);
                remove = entry.users == 0 && entry.waiters == 0 && entry.cancelled;
            }
            if remove {
                state.files.remove(&file_id);
            }
        }
        self.cv.notify_all();
        result
    }

    /// Clears the in-flight download window when it is still the one this
    /// reader claimed. Other readers (a seek, the MP4 moov probe) can then take
    /// the window immediately instead of waiting for a dead request.
    fn release_claimed_window(&self, file_id: i32, claimed: Option<u64>) {
        let Some(claimed) = claimed else {
            return;
        };
        {
            let mut state = self.lock();
            if let Some(entry) = state.files.get_mut(&file_id) {
                if entry
                    .inflight
                    .as_ref()
                    .is_some_and(|inflight| inflight.epoch == claimed)
                {
                    entry.inflight = None;
                }
            }
        }
        self.cv.notify_all();
    }

    /// 非阻塞预取：把下载窗口挪到 `offset`，但不等数据。
    ///
    /// seek 之前调用：管线一旦下发 seek 就会干等这一段数据，
    /// 现下先让 TDLib 开始下，等数据真到了再下发 seek，播放器就不会停在半空。
    /// 正在下的尾部窗口（MP4 的 moov）优先，不抢；已经有窗口覆盖目标就什么都不做。
    pub fn prefetch(&self, file_id: i32, offset: u64, len: u64) {
        let (api, seq, limit) = {
            let mut state = self.lock();
            let api = state.prefix_api;
            state.seq = state.seq.wrapping_add(1);
            let seq = state.seq;
            let Some(entry) = state.files.get_mut(&file_id) else {
                return;
            };
            if entry.cancelled || offset >= entry.size {
                return;
            }
            let want = len.max(1).min(entry.size - offset);
            if prefix_covered(entry, offset) >= want {
                return;
            }
            let tail_start = entry.size.saturating_sub(TAIL_WINDOW);
            if let Some(inflight) = &entry.inflight {
                let inflight_end = inflight.offset.saturating_add(inflight.limit);
                if inflight_end >= offset.saturating_add(want) && inflight.offset <= offset {
                    return;
                }
                if inflight.offset >= tail_start
                    && offset < tail_start
                    && entry.last_progress.elapsed() < STALL_RESEND
                {
                    return;
                }
            }
            let limit = STREAM_WINDOW_MAX.min(entry.size.saturating_sub(offset).max(1));
            entry.window_epoch = entry.window_epoch.wrapping_add(1);
            entry.last_window_request = Instant::now();
            entry.last_progress = Instant::now();
            entry.inflight = Some(Inflight {
                offset,
                limit,
                epoch: entry.window_epoch,
            });
            entry.last_error = None;
            entry.retry_after = None;
            entry.owned = true;
            (api, seq, limit)
        };
        self.send_window_request(file_id, offset, limit, api, seq);
    }

    fn send_prefix_query(&self, file_id: i32, start: u64) {
        self.sink.send(typed_request(
            td::get_file_downloaded_prefix_size(file_id, saturating_i64(start))
                .with_extra(&format!("stream:prefix:{file_id}:{start}")),
        ));
    }

    /// Sends the TDLib requests for a window the caller already claimed under
    /// the state lock (see [Self::ensure_range_inner]).
    fn send_window_request(&self, file_id: i32, start: u64, limit: u64, api: PrefixApi, seq: u64) {
        if api != PrefixApi::Unsupported {
            self.send_prefix_query(file_id, start);
        }
        if self.diagnostics {
            eprintln!(
                "[stream] downloadFile file={file_id} offset={start} limit={limit} seq={seq}"
            );
        }
        self.sink.send(typed_request(
            td::download_file(
                file_id,
                PLAY_PRIORITY,
                saturating_i64(start),
                saturating_i64(limit),
                false,
            )
            .with_extra(&format!("stream:dl:{file_id}:{seq}")),
        ));
    }

    /// 已缓存区间（绝对字节偏移，按起点排序、互不重叠）：查看器画灰色缓存条用。
    pub fn buffered_ranges(&self, file_id: i32) -> Vec<(u64, u64)> {
        self.lock()
            .files
            .get(&file_id)
            .map(|entry| entry.prefixes.clone())
            .unwrap_or_default()
    }

    /// Consume a TDLib response/update. Unknown and unrelated messages are
    /// ignored; malformed fields are treated as absent rather than panicking.
    pub fn observe(&self, update: &Value) {
        let kind = update
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let extra = update
            .get("@extra")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "fileDownloadedPrefixSize" => self.observe_prefix_size(update, extra),
            "file" => self.observe_file(update),
            "updateFile" => {
                if let Some(file) = update.get("file") {
                    self.observe_file(file);
                }
            }
            "error" => self.observe_error(update, extra),
            _ => {}
        }
    }

    fn observe_prefix_size(&self, update: &Value, extra: &str) {
        let Some((file_id, offset)) = parse_prefix_extra(extra) else {
            return;
        };
        let size = update.get("size").and_then(json_u64).unwrap_or(0);
        let mut state = self.lock();
        state.prefix_api = PrefixApi::Supported;
        if let Some(entry) = state.files.get_mut(&file_id) {
            if size > 0 {
                remember_prefix(entry, offset, size);
                entry.last_progress = Instant::now();
                entry.retry_after = None;
            }
        }
        drop(state);
        self.cv.notify_all();
    }

    fn observe_file(&self, file: &Value) {
        let Some(file_id) = file.get("id").and_then(json_i64) else {
            return;
        };
        if std::env::var_os("TD_STREAM_LOG").is_some() {
            let size = file.get("size").and_then(json_u64).unwrap_or(0);
            let local = file.get("local");
            if size >= 1_000_000 {
                eprintln!(
                    "[stream] file id={file_id} size={size} active={:?} prefix={:?} done={:?}",
                    local
                        .and_then(|local| local.get("is_downloading_active"))
                        .and_then(Value::as_bool),
                    local
                        .and_then(|local| local.get("downloaded_prefix_size"))
                        .and_then(json_u64),
                    local
                        .and_then(|local| local.get("is_downloading_completed"))
                        .and_then(Value::as_bool)
                );
            }
        }
        let file_id = file_id as i32;
        let mut state = self.lock();
        let prefix_api = state.prefix_api;
        let Some(entry) = state.files.get_mut(&file_id) else {
            return;
        };
        if let Some(size) = file.get("size").and_then(json_u64) {
            if size > 0 {
                entry.size = size;
            }
        }

        if let Some(local) = file.get("local") {
            if let Some(path) = local.get("path").and_then(Value::as_str) {
                if !path.is_empty() {
                    entry.local_path = Some(PathBuf::from(path));
                }
            }
            let downloaded = local.get("downloaded_size").and_then(json_u64);
            let active = local.get("is_downloading_active").and_then(Value::as_bool);
            // 老版本 / 手写测试可能不带 active 标志；此时有下载字节就保守地
            // 认为别的消费者在用。明确 false 才说明只是历史缓存。
            if !entry.owned && active.unwrap_or_else(|| downloaded.is_some_and(|size| size > 0)) {
                entry.external = true;
            }

            let prefix = local
                .get("downloaded_prefix_size")
                .and_then(json_u64)
                .unwrap_or(0);
            if prefix > 0 {
                let base = local.get("download_offset").and_then(json_u64).unwrap_or(0);
                remember_prefix(entry, base, prefix);
                entry.last_progress = Instant::now();
                entry.retry_after = None;
            }

            if let Some(downloaded) = downloaded {
                if downloaded > entry.downloaded_hint {
                    entry.downloaded_hint = downloaded;
                    entry.last_progress = Instant::now();
                }
                if prefix_api == PrefixApi::Unsupported {
                    if let Some(inflight) = &entry.inflight {
                        let end = inflight.offset.saturating_add(inflight.limit);
                        if downloaded >= end {
                            remember_prefix(entry, inflight.offset, inflight.limit);
                        }
                    }
                }
            }

            if local
                .get("is_downloading_completed")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                entry.completed = true;
                entry.retry_after = None;
                entry.inflight = None;
                entry.last_progress = Instant::now();
                remember_prefix(entry, 0, entry.size);
            }
        }
        drop(state);
        self.cv.notify_all();
    }

    fn observe_error(&self, update: &Value, extra: &str) {
        let message = update
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown TDLib error");
        if let Some((file_id, _)) = parse_prefix_extra(extra) {
            let mut state = self.lock();
            if message.to_ascii_lowercase().contains("unknown method") {
                state.prefix_api = PrefixApi::Unsupported;
            } else if let Some(entry) = state.files.get_mut(&file_id) {
                entry.last_error = Some(message.to_owned());
            }
        } else if let Some(file_id) = parse_stream_extra(extra) {
            {
                let mut state = self.lock();
                if let Some(entry) = state.files.get_mut(&file_id) {
                    entry.inflight = None;
                    entry.retry_after = Some(Instant::now() + STREAM_RETRY);
                }
            }
            if std::env::var_os("TD_STREAM_LOG").is_some() {
                eprintln!("[stream] download error file={file_id} extra={extra} message={message}");
            }
        }
        self.cv.notify_all();
    }

    /// Create a source and keep its file registered until the source is dropped.
    pub fn source(self: &Arc<Self>, file_id: i32, size: u64) -> TdlibByteSource {
        self.register(file_id, size);
        TdlibByteSource {
            service: Arc::clone(self),
            file_id,
            len: size,
            file: Mutex::new(None),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
}

/// [ByteSource] backed by a TDLib file's shared local prefix file.
pub struct TdlibByteSource {
    service: Arc<FileStreamService>,
    file_id: i32,
    len: u64,
    /// Reopen if TDLib switches temporary files.
    file: Mutex<Option<(PathBuf, File)>>,
}

impl TdlibByteSource {
    pub fn file_id(&self) -> i32 {
        self.file_id
    }

    fn read_at_inner(
        &self,
        offset: u64,
        buf: &mut [u8],
        abandoned: Option<&AtomicBool>,
    ) -> Result<usize, SourceError> {
        if buf.is_empty() || offset >= self.len {
            return Ok(0);
        }
        let want = buf.len().min((self.len - offset) as usize);
        match abandoned {
            Some(abandoned) => self.service.ensure_range_abandonable(
                self.file_id,
                offset,
                want as u64,
                abandoned,
            )?,
            None => self
                .service
                .ensure_range(self.file_id, offset, want as u64)?,
        }
        let path = self.wait_local_path(abandoned)?;

        let mut cache = self.file.lock().unwrap_or_else(|error| error.into_inner());
        let needs_open = cache
            .as_ref()
            .map(|(cached, _)| cached != &path)
            .unwrap_or(true);
        if needs_open {
            let file = open_shared(&path)?;
            *cache = Some((path.clone(), file));
        }
        // 上一段 needs_open 分支保证了 cache 为 Some；拿不到就按 I/O 错误返回，不 panic（H12）。
        let Some((_, file)) = cache.as_mut() else {
            return Err(SourceError::Failed("file cache lost after open".into()));
        };
        file.seek(SeekFrom::Start(offset))?;
        let read = file.read(&mut buf[..want])?;
        if read == 0 {
            return Err(SourceError::Failed(
                "TDLib local file ended before its reported length".to_owned(),
            ));
        }
        Ok(read)
    }

    fn wait_local_path(&self, abandoned: Option<&AtomicBool>) -> Result<PathBuf, SourceError> {
        let started = Instant::now();
        loop {
            if abandoned.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return Err(SourceError::Abandoned);
            }
            let elapsed = started.elapsed();
            {
                let state = self.service.lock();
                let Some(entry) = state.files.get(&self.file_id) else {
                    // A successful ensure_range followed by disappearance means
                    // the last consumer released us while the path was pending.
                    return Err(SourceError::Cancelled);
                };
                if entry.cancelled {
                    return Err(SourceError::Cancelled);
                }
                if let Some(path) = entry.local_path.clone() {
                    return Ok(path);
                }
            }
            if elapsed >= LOCAL_PATH_TIMEOUT {
                return Err(SourceError::Timeout(LOCAL_PATH_TIMEOUT));
            }
            let state = self.service.lock();
            let wait = CANCEL_POLL.min(LOCAL_PATH_TIMEOUT.saturating_sub(elapsed));
            let _ = self
                .service
                .cv
                .wait_timeout(state, wait)
                .unwrap_or_else(|error| error.into_inner());
        }
    }
}

impl ByteSource for TdlibByteSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, SourceError> {
        self.read_at_inner(offset, buf, None)
    }

    fn read_at_abandonable(
        &self,
        offset: u64,
        buf: &mut [u8],
        abandoned: &AtomicBool,
    ) -> Result<usize, SourceError> {
        self.read_at_inner(offset, buf, Some(abandoned))
    }

    fn wait_range(&self, offset: u64, len: u64) -> Result<(), SourceError> {
        self.service.ensure_range(self.file_id, offset, len)
    }

    fn prefetch(&self, offset: u64, len: u64) {
        self.service.prefetch(self.file_id, offset, len);
    }

    fn available_from(&self, offset: u64) -> u64 {
        self.service.available_from(self.file_id, offset)
    }

    fn cancel(&self) {
        self.service.cancel(self.file_id);
    }

    fn is_cancelled(&self) -> bool {
        self.service
            .lock()
            .files
            .get(&self.file_id)
            .map(|entry| entry.cancelled)
            .unwrap_or(true)
    }

    fn waiting_since(&self) -> Option<Instant> {
        self.service.waiting_since(self.file_id)
    }
}

impl Drop for TdlibByteSource {
    fn drop(&mut self) {
        self.service.release(self.file_id);
    }
}

/// Windows TDLib keeps a write handle open while its prefix file grows. Sharing
/// read/write/delete allows the player to read that file concurrently.
fn open_shared(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x0000_0001;
        const FILE_SHARE_WRITE: u32 = 0x0000_0002;
        const FILE_SHARE_DELETE: u32 = 0x0000_0004;
        options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE);
    }
    options.open(path)
}

fn remember_prefix(entry: &mut FileState, offset: u64, available: u64) {
    if available == 0 || offset >= entry.size {
        return;
    }
    let end = offset.saturating_add(available).min(entry.size);
    let mut ranges = Vec::with_capacity(entry.prefixes.len() + 1);
    ranges.push((offset, end));
    ranges.append(&mut entry.prefixes);
    ranges.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match merged.last_mut() {
            Some((_, last_end)) if start <= *last_end => *last_end = (*last_end).max(end),
            _ => merged.push((start, end)),
        }
    }
    if merged.len() > MAX_PREFIX_RANGES {
        merged.drain(..merged.len() - MAX_PREFIX_RANGES);
    }
    entry.prefixes = merged;
}

fn prefix_covered(entry: &FileState, offset: u64) -> u64 {
    entry
        .prefixes
        .iter()
        .rev()
        .find(|(start, end)| *start <= offset && offset < *end)
        .map(|(_, end)| end - offset)
        .unwrap_or(0)
}

fn parse_prefix_extra(extra: &str) -> Option<(i32, u64)> {
    let mut parts = extra.strip_prefix("stream:prefix:")?.split(':');
    let file_id = parts.next()?.parse().ok()?;
    let offset = parts.next()?.parse().ok()?;
    Some((file_id, offset))
}

fn parse_stream_extra(extra: &str) -> Option<i32> {
    extra
        .strip_prefix("stream:dl:")?
        .split(':')
        .next()?
        .parse()
        .ok()
}

fn json_u64(value: &Value) -> Option<u64> {
    if let Some(number) = value.as_u64() {
        return Some(number);
    }
    if let Some(number) = value.as_i64() {
        return u64::try_from(number).ok();
    }
    value.as_str()?.parse().ok()
}

fn json_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|number| i64::try_from(number).ok()))
        .or_else(|| value.as_str()?.parse().ok())
}
