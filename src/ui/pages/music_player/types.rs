//! 播放器公共数据类型：错误、后端 trait、循环模式、曲目、下载态、播放事件与右键菜单动作。

use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

/// 音频设备/文件/解码/跳转错误。转成字符串保存，避免把后端错误类型泄漏到 UI。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioError {
    pub operation: &'static str,
    pub message: String,
}

/// 音频后端异步上报的状态变化：解码线程负责建流 / 解码 / 寻址，UI 线程只收结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioBackendEvent {
    /// 解码器已打开并知道真实时长（0 表示未知）。
    Loaded { duration: Duration },
    /// 建流 / 解码失败，当前曲目无法继续播放。
    Failed(AudioError),
    /// 一次拖动 / 跳转失败；解码线程会尽量回到原来的播放位置，播放状态不因此停止。
    SeekFailed(AudioError),
}

impl AudioError {
    pub fn new(operation: &'static str, message: impl Into<String>) -> Self {
        Self {
            operation,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.operation, self.message)
    }
}

impl std::error::Error for AudioError {}

/// rodio 播放后端的最小接口；状态测试用内存假后端，不要求机器有音频设备。
///
/// 要求 Send：Android 切后台后 MusicPlayerState 会被后台音乐 worker 接管（见
/// ackground.rs），后端对象随状态一起在线程间移动；rodio 的 Player / 音频流本身是 Send。
pub trait AudioBackend: Send {
    /// 停止旧曲目、打开并解码新文件；start 非零时先跳转再开始播放。
    fn load(&mut self, path: &Path, start: Duration, volume: f32) -> Result<Duration, AudioError>;

    fn resume(&mut self) -> Result<(), AudioError>;
    fn pause(&mut self);
    fn stop(&mut self);
    fn seek(&mut self, position: Duration) -> Result<(), AudioError>;
    fn set_volume(&mut self, volume: f32);
    fn position(&self) -> Duration;

    /// 自然播放到队列末尾。stop/load 后的空 sink 不算结束。
    fn is_finished(&self) -> bool;

    /// 边下边播：从可阻塞的字节源解码（TDLib 前缀文件）。默认不支持，调用方回退到整文件下载。
    fn load_stream(
        &mut self,
        _source: std::sync::Arc<dyn crate::tdlib::stream_source::ByteSource>,
        _start: Duration,
        _volume: f32,
    ) -> Result<Duration, AudioError> {
        Err(AudioError::new(
            "stream audio",
            "backend does not support streaming",
        ))
    }

    /// 取走后端线程产生的状态事件；默认空（测试 / 不支持异步的后端不需要实现）。
    fn take_events(&mut self) -> Vec<AudioBackendEvent> {
        Vec::new()
    }
}

/// 单曲、列表循环和随机模式；顺序播放到最后一首会停在末尾。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepeatMode {
    #[default]
    None,
    One,
    All,
    Shuffle,
}

impl RepeatMode {
    pub const ALL: [Self; 4] = [Self::None, Self::One, Self::All, Self::Shuffle];

    pub fn next(self) -> Self {
        match self {
            Self::None => Self::One,
            Self::One => Self::All,
            Self::All => Self::Shuffle,
            Self::Shuffle => Self::None,
        }
    }
}

/// 来自 TDLib 音频消息/资料音乐列表的一首曲目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicTrack {
    pub file_id: i32,
    pub message_id: i64,
    /// 来源会话；0 = 资料音乐/本地调试曲目。用于避免跨会话消息 id 碰撞。
    pub chat_id: i64,
    pub title: String,
    pub performer: String,
    /// TDLib 元数据时长；真实解码时长可用时由播放器覆盖。
    pub duration: Duration,
    pub local_path: Option<PathBuf>,
    pub file_size: i64,
    /// 专辑封面缩略图；没有时 UI 回退到品牌色 + Music 图标。
    pub cover: Option<crate::store::models::AvatarPhoto>,
    /// 是否来自当前用户自己的资料音乐列表（右键显示“移除”而不是“保存”）。
    pub profile_owned: bool,
}

impl MusicTrack {
    pub fn new(
        file_id: i32,
        message_id: i64,
        title: impl Into<String>,
        performer: impl Into<String>,
        duration: Duration,
        file_size: i64,
    ) -> Self {
        Self {
            file_id,
            message_id,
            chat_id: 0,
            title: title.into(),
            performer: performer.into(),
            duration,
            local_path: None,
            file_size,
            cover: None,
            profile_owned: false,
        }
    }

    pub fn with_local_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.local_path = Some(path.into());
        self
    }

    pub fn with_cover(mut self, cover: crate::store::models::AvatarPhoto) -> Self {
        self.cover = Some(cover);
        self
    }

    pub fn with_chat(mut self, chat_id: i64) -> Self {
        self.chat_id = chat_id;
        self
    }

    pub fn with_profile_owned(mut self, owned: bool) -> Self {
        self.profile_owned = owned;
        self
    }

    pub fn same_identity(&self, other: &Self) -> bool {
        self.chat_id == other.chat_id && self.message_id == other.message_id
    }
}

/// 当前曲目正在等待 TDLib 下载落盘。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MusicDownload {
    pub file_id: i32,
    pub message_id: i64,
    pub track_index: usize,
}

/// tick 产生的播放结束/错误事件。Ended 每首自然结束只发一次。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MusicPlayerEvent {
    TrackEnded {
        index: usize,
        file_id: i32,
        message_id: i64,
    },
    PlaybackError(AudioError),
    ContextAction(MusicContextAction),
}

/// 播放列表右键菜单动作；UI 只产出动作，由 App 执行跨层操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MusicContextAction {
    JumpToMessage {
        chat_id: i64,
        message_id: i64,
    },
    RevealFile {
        path: PathBuf,
    },
    SaveAs {
        path: PathBuf,
        suggested_name: String,
    },
    SaveToProfile {
        file_id: i32,
        title: String,
        performer: String,
        duration: i32,
    },
    RemoveFromProfile {
        file_id: i32,
    },
    RemoveFromPlaylist {
        index: usize,
    },
}
