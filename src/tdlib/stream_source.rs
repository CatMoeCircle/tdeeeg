//! Player-independent byte source contract shared by native playback backends.
//!
//! The trait deliberately mirrors the small AVIO-style surface needed by both
//! GStreamer and libmpv. Implementations must be interruptible: a blocking
//! `read_at`/`wait_range` call must observe [ByteSource::cancel] and return
//! [SourceError::Cancelled] instead of waiting for the underlying transport to
//! finish. A source that cannot make progress before its own deadline returns
//! [SourceError::Timeout].

use std::fmt;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Extra readable bytes requested before a player is considered safely buffered.
pub const STREAM_SLACK_BYTES: u64 = 1024 * 1024;

/// Errors understood by every playback backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// Playback was closed, switched, or explicitly cancelled.
    Cancelled,
    /// The HTTP client that requested this read went away (seek / new range).
    /// Unlike [SourceError::Cancelled] this must not cancel the shared playback
    /// session, only the read that asked for it.
    Abandoned,
    /// The source's deadline elapsed before the requested range became readable.
    Timeout(Duration),
    /// An I/O, TDLib, or protocol failure. The string is suitable for diagnostics.
    Failed(String),
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("source cancelled"),
            Self::Abandoned => f.write_str("source read abandoned"),
            Self::Timeout(timeout) => write!(f, "source timed out after {timeout:?}"),
            Self::Failed(message) => write!(f, "source failed: {message}"),
        }
    }
}

impl std::error::Error for SourceError {}

impl From<io::Error> for SourceError {
    fn from(error: io::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

/// Cloneable cancellation flag.
///
/// The flag itself does not wake sleepers. An implementation using a condition
/// variable must call `notify_all` after [CancelToken::cancel]; this is the
/// same contract used by [crate::tdlib::file_stream::FileStreamService].
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Random-access, potentially streaming byte source.
///
/// # Contract
///
/// - `len` is the total byte length and must be stable for a source instance.
/// - For `offset < len()` and a non-empty buffer, `read_at` blocks until at
///   least one byte can be returned. Returning `Ok(0)` before EOF is forbidden;
///   demuxers interpret it as end-of-stream.
/// - `read_at` returns `Ok(0)` for an empty buffer or `offset >= len()`.
/// - `cancel` interrupts all blocked operations for this source. Implementations
///   must wake their waiters; polling with a short timeout is also acceptable.
/// - `wait_range` may block until the whole range is available. The default
///   implementation only probes the first byte.
/// - Implementations are `Send + Sync`; backends may read from worker threads.
pub trait ByteSource: Send + Sync {
    fn len(&self) -> u64;

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, SourceError>;

    /// Like [ByteSource::read_at], but must return [SourceError::Abandoned] as
    /// soon as `abandoned` becomes true instead of waiting for data. HTTP
    /// transports use this when a player opens a newer range request: the older
    /// socket is no longer read and its blocked read must not compete with the
    /// new one for the single TDLib download window.
    fn read_at_abandonable(
        &self,
        offset: u64,
        buf: &mut [u8],
        abandoned: &AtomicBool,
    ) -> Result<usize, SourceError> {
        if abandoned.load(Ordering::Relaxed) {
            return Err(SourceError::Abandoned);
        }
        self.read_at(offset, buf)
    }

    /// Non-blocking hint useful for pulling a demuxer index before playback.
    fn prefetch(&self, _offset: u64, _len: u64) {}

    /// Bytes readable at `offset` right now, without blocking.
    ///
    /// The seek path uses it to decide whether a jump can be handed to the
    /// player immediately or has to wait for the download to catch up. Local
    /// sources are fully available, which is what the default expresses.
    fn available_from(&self, offset: u64) -> u64 {
        self.len().saturating_sub(offset)
    }

    fn wait_range(&self, offset: u64, len: u64) -> Result<(), SourceError> {
        if len == 0 || offset >= self.len() {
            return Ok(());
        }
        let mut probe = [0u8; 1];
        self.read_at(offset, &mut probe).map(|_| ())
    }

    /// Time at which the current wait began, for buffering UI.
    fn waiting_since(&self) -> Option<Instant> {
        None
    }

    fn cancel(&self) {}

    fn is_cancelled(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FirstByteSource;

    impl ByteSource for FirstByteSource {
        fn len(&self) -> u64 {
            8
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, SourceError> {
            if buf.is_empty() || offset >= self.len() {
                return Ok(0);
            }
            buf[0] = offset as u8;
            Ok(1)
        }
    }

    #[test]
    fn default_wait_range_probes_first_byte_and_accepts_eof() {
        let source = FirstByteSource;
        assert_eq!(source.wait_range(3, 100), Ok(()));
        assert_eq!(source.wait_range(8, 1), Ok(()));
        assert_eq!(source.wait_range(0, 0), Ok(()));
    }

    #[test]
    fn cancellation_tokens_share_state() {
        let first = CancelToken::new();
        let second = first.clone();
        assert!(!first.is_cancelled());
        second.cancel();
        assert!(first.is_cancelled());
    }

    struct BlockingSource {
        state: Arc<(Mutex<bool>, std::sync::Condvar)>,
        started: Arc<AtomicBool>,
    }

    impl ByteSource for BlockingSource {
        fn len(&self) -> u64 {
            1
        }

        fn read_at(&self, _offset: u64, _buf: &mut [u8]) -> Result<usize, SourceError> {
            self.started.store(true, Ordering::SeqCst);
            let (lock, cv) = &*self.state;
            let mut cancelled = lock.lock().unwrap_or_else(|error| error.into_inner());
            while !*cancelled {
                cancelled = cv
                    .wait_timeout(cancelled, Duration::from_millis(10))
                    .unwrap_or_else(|error| error.into_inner())
                    .0;
            }
            Err(SourceError::Cancelled)
        }

        fn cancel(&self) {
            let (lock, cv) = &*self.state;
            *lock.lock().unwrap_or_else(|error| error.into_inner()) = true;
            cv.notify_all();
        }

        fn is_cancelled(&self) -> bool {
            self.state
                .0
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
        }
    }

    #[test]
    fn cancel_wakes_a_blocked_read() {
        let source = Arc::new(BlockingSource {
            state: Default::default(),
            started: Arc::new(AtomicBool::new(false)),
        });
        let worker = {
            let source = Arc::clone(&source);
            std::thread::spawn(move || {
                let mut byte = [0u8; 1];
                source.read_at(0, &mut byte)
            })
        };
        while !source.started.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        let cancelled_at = Instant::now();
        source.cancel();
        assert_eq!(worker.join().unwrap(), Err(SourceError::Cancelled));
        assert!(cancelled_at.elapsed() < Duration::from_millis(50));
    }
}
