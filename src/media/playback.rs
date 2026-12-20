//! One active native playback session. Local files play directly; remote TDLib
//! files are exposed through a loopback HTTP Range server backed by windowed downloads.
use super::ffmpeg_player::FFmpegPlayer;
use super::types::{MediaKind, PlayerEvent, VideoFrame};
use crate::tdlib::media::RangeServer;
use crate::tdlib::stream_source::ByteSource;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 播放位置连续这么久不动就认为在等数据（正常暂停由 is_playing 排除）。
const STALL_AFTER: Duration = Duration::from_millis(600);
/// seek 后新帧迟迟不到时，超过这个时间才显示加载提示，避免快速 seek 闪一下。
const SEEK_LOAD_AFTER: Duration = Duration::from_millis(150);
/// 音轨 / 字幕轨清单的刷新间隔（`g_object_get_property` 每帧两次不划算）。
const TRACKS_REFRESH: Duration = Duration::from_millis(500);

/// 播放位置/画面连续 `STALL_AFTER` 没有推进时视为在等数据；暂停和片尾不算。
fn show_loading(
    playing: bool,
    position: i64,
    duration: i64,
    position_idle: Duration,
    frame_idle: Duration,
    video: bool,
) -> bool {
    if !playing {
        return false;
    }
    let near_end = duration > 0 && position >= duration.saturating_sub(250);
    !near_end && position_idle >= STALL_AFTER && (!video || frame_idle >= STALL_AFTER)
}

/// 卡顿自动暂停：下载进度至少再推进这么多字节才恢复（避免反复「恢复→立刻又卡住」）。
const STALL_RESUME_BYTES: u64 = 256 * 1024;
/// 卡顿期间查下载进度的最小间隔（要拿 TDLib 文件锁，不能每帧查）。
const STALL_CHECK_INTERVAL: Duration = Duration::from_millis(150);

/// 要不要因为卡顿把管线停住（纯函数，便于单测）。
fn should_pause_for_stall(
    streaming: bool,
    playing: bool,
    stalled: bool,
    already_paused: bool,
) -> bool {
    streaming && playing && stalled && !already_paused
}

/// 卡顿停管线是否适用于当前会话：视频还没出过第一帧时不允许。
///
/// 停了就没有新包，首帧永远解不出来，时钟也被钉在 0 —— 直出模式按 pts 控速送包，
/// 位置不动就只送得进一个包，之后整支视频永久停在「缓冲」（见 tick_stall_pause）。
fn stall_pause_applies(kind: SessionKind, frames: u64) -> bool {
    kind != SessionKind::Video || frames > 0
}

/// 卡顿暂停后要不要恢复：只有下载进度真的推进了才恢复（纯函数，便于单测）。
fn should_resume_from_stall(paused: bool, loaded_enough: bool) -> bool {
    paused && loaded_enough
}

/// seek 目标位置至少要能连续读到这么多字节，才值得下发 flush seek。
const SEEK_READY_BYTES: u64 = 512 * 1024;
/// seek 前预取的窗口大小（从目标偏移开始下，边下边播）。
const SEEK_PREFETCH_BYTES: u64 = 2 * 1024 * 1024;
/// 重建管线后最多等这么久让它 preroll，超时就照常下发 seek。
const SEEK_PREROLL_WAIT: Duration = Duration::from_millis(400);
/// 目标区间最多等这么久：等不到就放弃跳转、回原位置继续播并提示用户。
const SEEK_WAIT_MAX: Duration = Duration::from_secs(20);
/// 已经下发、却一直等不到新帧的兜底时长：目标区间没下载时容器不报错，只是再也
/// 没有帧（SEEK_WAIT_MAX 只管「还没下发」的待定 seek）。超时就提示并退回原位置。
const SEEK_LAND_WAIT: Duration = Duration::from_secs(8);
/// 跳转落位比目标早这么多毫秒就算「没到位」：目标区还没下载时，容器只能退到可解码的
/// 位置（真机表现：拖到 95% 却停在已加载末端 20:19/23:50）。留 5s 余量是因为正常 seek
/// 会落到目标前最近的关键帧，GOP 长一点本来就要往回退一两秒。
const SEEK_LAND_TOLERANCE_MS: i64 = 5_000;

/// 等待数据到位的待定 seek。
#[derive(Debug, Clone, Copy)]
struct PendingSeek {
    target_ms: i64,
    /// 目标位置对应的字节偏移（按「字节 ≈ 时长比例」估算，只用于预取与就绪判定）。
    byte_offset: u64,
    /// 发起 seek 时时长还未知，byte_offset 是临时值，拿到时长后必须重算。
    offset_provisional: bool,
    resume_playback: bool,
    /// 松手后的落位：真正下发跳转后先停在目标帧，等这一帧发布再按 `resume_playback` 续播。
    hold_frame: bool,
    started: Instant,
}

/// 已经下发、正在等第一帧的 seek。
#[derive(Debug, Clone, Copy)]
struct SeekFlight {
    started: Instant,
    frames_at: u64,
    /// seek 前的位置：目标区间一直没数据时回退到这里。
    origin_ms: i64,
    /// 发起这次 seek 时是不是「要播」：暂停中拖的进度条不该被超时兜底打断。
    resume_playback: bool,
}

/// 时长 → 字节偏移。流式会话没有 demuxer 索引，只能按码率比例估算：
/// 只要能把预取窗口放到目标附近就够用。
fn seek_byte_offset(size: u64, duration_ms: i64, target_ms: i64) -> u64 {
    if size == 0 || duration_ms <= 0 {
        return 0;
    }
    let target = u128::try_from(target_ms.max(0)).unwrap_or(0);
    let offset = (size as u128 * target) / duration_ms as u128;
    u64::try_from(offset.min(size as u128)).unwrap_or(size)
}

fn resolved_pending_offset(
    size: u64,
    duration_ms: i64,
    target_ms: i64,
    provisional: bool,
) -> Option<u64> {
    if !provisional || target_ms <= 0 || duration_ms <= 0 {
        return None;
    }
    Some(seek_byte_offset(size, duration_ms, target_ms))
}

/// 待定 seek 能不能下发了：目标区间可读，且管线已经 preroll（或等够时间）。
fn seek_required_bytes(size: u64, offset: u64) -> u64 {
    SEEK_READY_BYTES.min(size.saturating_sub(offset))
}

fn should_resume_after_seek(
    was_playing: bool,
    paused_for_seek: bool,
    paused_for_stall: bool,
) -> bool {
    was_playing || paused_for_seek || paused_for_stall
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingSeekToggle {
    CancelAndPause,
    PlayWhenReady,
}

fn pending_seek_toggle(resume_playback: bool) -> PendingSeekToggle {
    if resume_playback {
        PendingSeekToggle::CancelAndPause
    } else {
        PendingSeekToggle::PlayWhenReady
    }
}

fn reports_playing(player_playing: bool, paused_for_stall: bool, pending_resume: bool) -> bool {
    player_playing || paused_for_stall || pending_resume
}

fn seek_is_ready(available: u64, required: u64, prerolled: bool, waited: Duration) -> bool {
    available >= required && (prerolled || waited >= SEEK_PREROLL_WAIT)
}

/// 当前需要的那一段缓冲填充度（0..100）。`required == 0`（已到文件末尾）算满。
fn buffer_percent(available: u64, required: u64) -> i32 {
    if required == 0 {
        return 100;
    }
    let percent = (available.min(required) as f64 * 100.0 / required as f64).floor();
    percent.clamp(0.0, 100.0) as i32
}

/// 目标区间等太久了：放弃这次跳转，别让播放器一直停在缓冲态。
fn seek_wait_expired(waited: Duration) -> bool {
    waited >= SEEK_WAIT_MAX
}

/// seek 下发后等了这么久还是没有新帧：目标区间多半还没下载下来。
fn seek_landing_expired(waited: Duration) -> bool {
    waited >= SEEK_LAND_WAIT
}

/// 跳转是不是明显没落到目标位置（早于目标超过容差）。
///
/// 目标区的数据还没下载时，下发到容器的 seek 只能落到「本地可解码的位置」——用户看到
/// 的就是「拖到 95%，播放器却停在已加载末端」。这种情况必须给提示，不能让拖动看起来生效了。
fn seek_landed_short(requested_ms: i64, landed_ms: i64) -> bool {
    requested_ms > 0 && landed_ms.saturating_add(SEEK_LAND_TOLERANCE_MS) < requested_ms
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    Video,
    Audio,
}
impl SessionKind {
    pub fn gst(self) -> MediaKind {
        match self {
            Self::Video => MediaKind::Video,
            Self::Audio => MediaKind::Audio,
        }
    }
}

pub struct MediaSession {
    pub message_id: i64,
    /// UI 侧唯一的播放来源标识（普通消息 = 消息 id；富文本块 = 该块的稳定 key）。
    /// 一条富消息里可以同时有多条语音，不能只看 `message_id`。
    pub source_key: u64,
    pub title: String,
    pub kind: SessionKind,
    /// TDLib 文件 id / 总大小（本地会话为 0）；流式加载进度用。
    file_id: i32,
    size: u64,
    player: FFmpegPlayer,
    server: Option<RangeServer>,
    pub error: Option<String>,
    pub buffering: i32,
    pub video_size: Option<(i32, i32)>,
    pub volume: f32,
    pub looping: bool,
    /// 已协商的视频输出尺寸（GPU 链路上等于显示尺寸，而不是源码分辨率）。
    output_size: Option<(u32, u32)>,
    /// 正在等数据：seek 后重新缓冲、播放中网络卡住时都为 true。
    pub loading: bool,
    /// 最近一帧到达时间（视频会话判断卡顿用）。
    last_frame_at: Instant,
    /// 已收到的视频帧数；seek 时记下，收到新帧即结束加载态。
    frames: u64,
    /// 已下发的 seek 在等新帧：落位判定与超时回退都用它。
    seeking: Option<SeekFlight>,
    /// 最近一次用户 seek 的发起位置（毫秒）：目标区间一直没数据时回退到这里。
    seek_origin_ms: i64,
    /// 已经为这次用户 seek 自动回退过一次：避免回退失败后反复回退。
    seek_fallback_done: bool,
    last_position_ms: i64,
    last_position_at: Instant,
    /// 文件里的音轨 / 字幕轨数量（playbin n-audio / n-text，poll 时刷新）。
    audio_tracks: usize,
    subtitle_tracks: usize,
    /// 轨道显示名（playbin3 的流清单；空 = 退回「音轨 N / 字幕 N」）。
    audio_track_labels: Vec<String>,
    subtitle_track_labels: Vec<String>,
    /// 下一次刷新音轨 / 字幕轨清单的时间（playbin 属性查询不便宜，不能每帧都查）。
    tracks_refresh_at: Instant,
    /// 当前选中的音轨（0 起）/ 字幕轨（-1 = 关闭）。
    audio_index: i32,
    subtitle_index: i32,
    /// 卡顿等数据时把管线停住：下载跟不上时 playbin 仍在 PLAYING，时钟照走 →
    /// 进度条继续前进、数据一到画面直接跳过一段（用户看到的就是「缓冲时没有暂停」）。
    paused_for_stall: bool,
    /// 停住那一刻的已下载字节数：恢复判定用它看下载进度有没有推进。
    stall_bytes: u64,
    /// 恢复检查节流（查 TDLib 下载进度要拿锁，不能每帧查）。
    stall_check_at: Instant,
    /// 流式会话的字节源：seek 前预取目标窗口，并判断数据是否已经可读。
    source: Option<Arc<dyn ByteSource>>,
    /// 目标区间还在下载时的待定 seek：等数据到位再下发，避免管线干等。
    pending_seek: Option<PendingSeek>,
    /// 这次 seek 已经重建过一次管线（避免「失败 → 重建 → 再失败」死循环）。
    seek_rebuilt: bool,
    /// 最近一次下发的 seek 目标（毫秒）：落位后用来判断有没有被容器退回可解码范围。
    seek_requested_ms: i64,
    /// 待定 seek 期间是我们主动暂停了管线：落位后要把播放恢复回去。
    paused_for_seek: bool,
    /// 是否已经替用户决定过字幕开／关（自动打开只做一次，之后听用户的）。
    subtitle_decided: bool,
}
impl std::fmt::Debug for MediaSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaSession")
            .field("message_id", &self.message_id)
            .field("source_key", &self.source_key)
            .field("title", &self.title)
            .field("kind", &self.kind)
            .field("error", &self.error)
            .field("buffering", &self.buffering)
            .field("video_size", &self.video_size)
            .finish()
    }
}
/// 会话起点记一条运行时能力日志（`TD_TRACE` 打开时）：裁剪清单漏了插件时，
/// 这里能直接看到「哪个格式没解码器」，而不是只看到黑屏（V3 / H7）。
fn log_runtime_capabilities(player: &FFmpegPlayer) {
    if std::env::var_os("TD_TRACE").is_none() {
        return;
    }
    let missing: Vec<&str> = player
        .capability_report()
        .into_iter()
        .filter(|(_, ok)| !ok)
        .map(|(name, _)| name)
        .collect();
    let hardware: Vec<String> = player
        .hardware_decoders()
        .into_iter()
        .map(|(codec, element)| format!("{codec}={element}"))
        .collect();
    if missing.is_empty() {
        eprintln!("[gst] runtime capabilities ok; hardware: {hardware:?}");
    } else {
        eprintln!("[gst] runtime missing: {missing:?}; hardware: {hardware:?}");
    }
}

impl MediaSession {
    pub fn local(
        kind: SessionKind,
        message_id: i64,
        title: String,
        path: &Path,
        runtime_root: &Path,
    ) -> Result<Self, String> {
        let player = FFmpegPlayer::new(kind.gst(), runtime_root)?;
        log_runtime_capabilities(&player);
        let mut session = Self {
            message_id,
            source_key: message_id.max(0) as u64,
            title,
            kind,
            file_id: 0,
            size: 0,
            player,
            server: None,
            source: None,
            error: None,
            buffering: 100,
            video_size: None,
            volume: 0.7,
            looping: false,
            output_size: None,
            loading: false,
            last_frame_at: Instant::now(),
            frames: 0,
            seeking: None,
            last_position_ms: 0,
            last_position_at: Instant::now(),
            audio_tracks: 1,
            subtitle_tracks: 0,
            audio_track_labels: Vec::new(),
            subtitle_track_labels: Vec::new(),
            tracks_refresh_at: Instant::now(),
            audio_index: 0,
            subtitle_index: -1,
            paused_for_stall: false,
            stall_bytes: 0,
            stall_check_at: Instant::now(),
            pending_seek: None,
            seek_rebuilt: false,
            seek_requested_ms: 0,
            paused_for_seek: false,
            subtitle_decided: false,
            seek_origin_ms: 0,
            seek_fallback_done: false,
        };
        // 本地文件与流式会话都打开字幕支路：字幕解码就在解封装线程里顺带完成，
        // 流式 MKV 的字幕包随视频窗口一起到达，不需要等整份下载完。
        session.player.set_text_output(true);
        session.player.load(&path.to_string_lossy())?;
        session.player.volume(0.7)?;
        session.player.play()?;
        Ok(session)
    }
    pub fn tdlib(
        kind: SessionKind,
        message_id: i64,
        title: String,
        file_id: i32,
        size: u64,
        runtime_root: &Path,
    ) -> Result<Self, String> {
        if file_id <= 0 || size == 0 {
            return Err("媒体文件信息不完整".into());
        }
        let source: Arc<dyn ByteSource> =
            Arc::new(crate::tdlib::file_stream::shared().source(file_id, size));
        Self::streaming(kind, message_id, title, file_id, size, source, runtime_root)
    }

    /// 流式会话：字节源可注入（生产是 TDLib 的窗口下载，单测可用受控源）。
    pub(crate) fn streaming(
        kind: SessionKind,
        message_id: i64,
        title: String,
        file_id: i32,
        size: u64,
        source: Arc<dyn ByteSource>,
        runtime_root: &Path,
    ) -> Result<Self, String> {
        // 两个并发连接：播放器 seek 时会先丢掉旧 HTTP 请求再发新的 range 请求，
        // 新请求要能立刻占用一个连接槽位。RangeServer 在新 GET 到达时抢占旧请求
        // （见 range_server::begin_stream），file_stream 也用请求 epoch 仲裁窗口，
        // 旧读不会再和 seek 后的新读互相取消彼此的 TDLib 下载。
        let server = RangeServer::with_concurrency(Arc::clone(&source), 2)
            .map_err(|error| error.to_string())?;
        let uri = format!("{}/media", server.url());
        // 流式会话同样打开字幕支路：字幕事件与视频/音频交错在同一个 TDLib 窗口里，
        // 不需要额外下载；ASS 原样渲染走 FFmpegPlayer 的独立渲染线程。
        let mut player = FFmpegPlayer::new(kind.gst(), runtime_root)?;
        player.set_text_output(true);
        log_runtime_capabilities(&player);
        let mut session = Self {
            message_id,
            source_key: message_id.max(0) as u64,
            title,
            kind,
            file_id,
            size,
            player,
            server: Some(server),
            source: Some(source),
            error: None,
            buffering: 100,
            video_size: None,
            volume: 0.7,
            looping: false,
            output_size: None,
            loading: false,
            last_frame_at: Instant::now(),
            frames: 0,
            seeking: None,
            last_position_ms: 0,
            last_position_at: Instant::now(),
            audio_tracks: 1,
            subtitle_tracks: 0,
            audio_track_labels: Vec::new(),
            subtitle_track_labels: Vec::new(),
            tracks_refresh_at: Instant::now(),
            audio_index: 0,
            subtitle_index: -1,
            paused_for_stall: false,
            stall_bytes: 0,
            stall_check_at: Instant::now(),
            pending_seek: None,
            seek_rebuilt: false,
            seek_requested_ms: 0,
            paused_for_seek: false,
            subtitle_decided: false,
            seek_origin_ms: 0,
            seek_fallback_done: false,
        };
        if std::env::var_os("TD_STREAM_LOG").is_some() {
            eprintln!("[stream] session file={file_id} size={size} uri={uri}");
        }
        session.player.load(&uri)?;
        session.player.volume(0.7)?;
        session.player.play()?;
        Ok(session)
    }
    pub fn set_video_window(&mut self, hwnd: isize) -> Result<(), String> {
        self.player.set_video_window(hwnd)
    }

    /// MediaCodec 直出的帧序号；None = 走 CPU 帧路径（pull_frame 才有帧）。
    pub fn surface_serial(&self) -> Option<u64> {
        if self.player.surface_mode() {
            Some(self.player.surface_serial())
        } else {
            None
        }
    }

    /// Android 直出：本会话是否已经真正上屏过至少一帧。
    ///
    /// SurfaceTexture / 外部纹理是全局复用的。新会话的 serial 从 0 开始；首帧没到前
    /// 不能把纹理画出来，否则显示的会是上一支视频残留的最后一帧。
    pub fn surface_frame_ready(&self) -> bool {
        self.player.surface_mode() && self.player.surface_serial() > 0
    }

    /// Changes the video output size. Small changes (window drags) are skipped so
    /// the pipeline is not renegotiated on every frame.
    pub fn set_output_size(&mut self, width: u32, height: u32) {
        if self.output_size == Some((width, height)) {
            return;
        }
        if let Some((current_w, current_h)) = self.output_size {
            let dx = (current_w as f32 - width as f32).abs() / current_w.max(1) as f32;
            let dy = (current_h as f32 - height as f32).abs() / current_h.max(1) as f32;
            if dx < 0.08 && dy < 0.08 {
                return;
            }
        }
        if self.player.set_output_size(width, height).is_ok() {
            self.output_size = Some((width, height));
        }
    }

    pub fn output_size(&self) -> Option<(u32, u32)> {
        self.player.output_size()
    }

    /// Pulls the next available RGBA video frame without blocking.
    pub fn pull_frame(&mut self) -> Option<VideoFrame> {
        // Android 直出：没有 CPU 帧，但「有没有新画面」对 loading / 卡顿判定同样重要，
        // 用解码线程的上屏序号冒充帧计数。
        if self.player.surface_mode() {
            let serial = self.player.surface_serial();
            if serial != self.frames {
                self.frames = serial;
                self.last_frame_at = Instant::now();
            }
            return None;
        }
        let frame = self.player.pull_frame();
        if frame.is_some() {
            self.frames = self.frames.wrapping_add(1);
            self.last_frame_at = Instant::now();
        }
        frame
    }

    /// UI 已把当前视频帧上传 / 提交到呈现层：通知播放器可以开始走起播时钟。
    ///
    /// 播放器内部按帧代次校验；还没发布过当前代次的帧时这里是无操作。
    pub fn mark_frame_presented(&mut self) {
        self.player.mark_frame_presented();
    }

    /// 桌面：本会话是否是走 wgpu 独立呈现层的 HDR 视频（PQ / HLG）。
    /// SDR 视频与音频恒为 false，继续走原有 glow 纹理路径。
    pub fn hdr_video(&self) -> bool {
        self.kind == SessionKind::Video && self.player.hdr_info().is_some()
    }

    /// 桌面 HDR：本会话是否已经收到过至少一帧（首帧前 UI 显示加载态）。
    pub fn hdr_frame_ready(&self) -> bool {
        self.hdr_video() && self.player.hdr_frame_ready()
    }

    /// 桌面 HDR：取解码线程发布的最新源信号帧；没有新帧返回 None。
    /// 与 `pull_frame` 一样推进帧计数 / 卡顿时间，只是不经过 egui 纹理上传。
    pub fn pull_hdr_frame(&mut self) -> Option<Arc<super::hdr::HdrFrame>> {
        let frame = self.player.take_hdr_frame()?;
        self.frames = self.frames.wrapping_add(1);
        self.last_frame_at = Instant::now();
        Some(frame)
    }
    pub fn toggle(&mut self) -> Result<(), String> {
        if let Some(pending) = self.pending_seek {
            match pending_seek_toggle(pending.resume_playback) {
                PendingSeekToggle::CancelAndPause => {
                    // 正在播放时发起的跳转：按钮显示为暂停，点击取消跳转并停在原位置。
                    self.pending_seek = None;
                    self.paused_for_seek = false;
                    self.loading = false;
                    return self.player.pause();
                }
                PendingSeekToggle::PlayWhenReady => {
                    // 暂停时发起的跳转：按钮显示为播放，保留目标位置并在数据到位后起播。
                    if let Some(pending) = self.pending_seek.as_mut() {
                        pending.resume_playback = true;
                        pending.started = Instant::now();
                    }
                    return Ok(());
                }
            }
        }
        if self.player.is_holding_for_frame() {
            // 松手后正在等目标帧：本来要续播的，按暂停键取消自动续播（目标帧仍会渲染出来
            // 并停住）；原本暂停的，按播放键让它在目标帧出来后起播。
            if self.player.resumes_after_held_frame() {
                self.player.cancel_resume_after_held_frame();
                return Ok(());
            }
            let now = Instant::now();
            let result = self.player.play();
            if result.is_ok() {
                self.last_position_at = now;
                self.last_frame_at = now;
            }
            return result;
        }
        self.paused_for_stall = false;
        let now = Instant::now();
        self.last_position_at = now;
        self.last_frame_at = now;
        if self.player.is_playing() {
            self.player.pause()
        } else {
            self.player.play()
        }
    }
    pub fn pause(&mut self) -> Result<(), String> {
        // 用户主动暂停：排队中的跳转作废，别等暂停之后又自己跳走；
        // 也不再有「等新帧」这回事，超时回退必须一起停掉，否则暂停后被强行跳走。
        self.pending_seek = None;
        self.seeking = None;
        self.paused_for_seek = false;
        self.paused_for_stall = false;
        self.player.pause()
    }

    /// 应用从后台回来：如果切后台时这段播放被停住了（共享时钟 / rodio 输出），
    /// 把会话状态一并落到暂停（清掉待定 seek / 等帧，播放器 state 置 Paused）。
    /// 回来之后保持暂停，不会自动续播。返回是否发生了这次暂停。
    pub fn pause_if_backgrounded(&mut self) -> bool {
        if !self.player.take_background_paused() {
            return false;
        }
        let _ = self.pause();
        true
    }

    pub fn seek_ms(&mut self, position_ms: i64) -> Result<(), String> {
        // 用户主动跳转：记下当前位置，作为「目标区间一直没数据」时的回退点。
        self.seek_origin_ms = self.player.position_ms();
        self.seek_fallback_done = false;
        self.request_seek(position_ms, false, false)
    }

    /// 进度条松手后的跳转（拖动过程不调用，松手时只调一次）。
    ///
    /// 与 `seek_ms` 的区别：在播的会话先停住时钟 / 音频并把位置钉在目标上，
    /// 等目标帧真正发布后再续播；松手前本来就是暂停的，只把画面推到目标帧并保持暂停。
    pub fn seek_ms_on_release(&mut self, position_ms: i64) -> Result<(), String> {
        self.seek_origin_ms = self.player.position_ms();
        self.seek_fallback_done = false;
        self.request_seek(position_ms, false, self.kind == SessionKind::Video)
    }

    /// 下发跳转。force_resume 表示这次跳转本身就要恢复播放（超时退回原位置时用：
    /// 那时管线可能已经被卡顿判定暂停，不能按「原来没在播」处理）。
    /// hold_frame：松手落位，视频要等目标帧发布后再按 resume 续播（见 seek_ms_on_release）。
    fn request_seek(
        &mut self,
        position_ms: i64,
        force_resume: bool,
        hold_frame: bool,
    ) -> Result<(), String> {
        let target_ms = self.player.clamp_target_ms(position_ms);
        let Some(source) = self.source.as_ref().map(Arc::clone) else {
            // 本地文件整份都在磁盘上，直接跳。
            let resume =
                force_resume || self.player.is_playing() || self.player.resumes_after_held_frame();
            return self.apply_seek(target_ms, 0, resume, hold_frame);
        };
        let duration = self.player.duration_ms();
        let byte_offset = seek_byte_offset(self.size, duration, target_ms);
        let offset_provisional = target_ms > 0 && duration <= 0;
        // 连续松手跳转：新目标还落在上一次预取窗口里就别再换窗口，
        // 否则每次松手都会 cancel 掉刚开起来的 TDLib 下载，永远下不满。
        let keep_window = self.pending_seek.is_some_and(|pending| {
            byte_offset >= pending.byte_offset
                && byte_offset < pending.byte_offset.saturating_add(SEEK_PREFETCH_BYTES)
        });
        if !keep_window {
            source.prefetch(byte_offset, SEEK_PREFETCH_BYTES);
        }
        let available = source.available_from(byte_offset);
        let required = seek_required_bytes(self.size, byte_offset);
        if seek_is_ready(available, required, self.prerolled(), Duration::ZERO) {
            // 卡顿暂停或上一次待定 seek 暂停的管线，跳回已缓存位置后都应恢复；
            // 否则恢复逻辑会等待新的下载量，而这个区域本来就不需要再下载。
            let was_playing = self.player.is_playing();
            let paused_for_seek = std::mem::take(&mut self.paused_for_seek);
            let paused_for_stall = std::mem::take(&mut self.paused_for_stall);
            let resume = force_resume
                || should_resume_after_seek(was_playing, paused_for_seek, paused_for_stall)
                || self.player.resumes_after_held_frame();
            self.pending_seek = None;
            let result = self.apply_seek(target_ms, byte_offset, resume, hold_frame);
            if result.is_ok() && resume {
                // 松手落位由播放器在目标帧发布后自己续播，这里不能提前把时钟放跑。
                if !hold_frame {
                    let _ = self.player.play();
                }
                self.last_position_at = Instant::now();
                self.last_frame_at = self.last_position_at;
            }
            if std::env::var_os("TD_STREAM_LOG").is_some() {
                eprintln!(
                    "[stream] seek apply target={target_ms}ms byte={byte_offset} available={available}"
                );
            }
            return result;
        }
        // 目标还没下载：先停住管线，等数据到位再下发 flush seek。
        //
        // 为什么不能马上跳：flush seek 会把 sink 冲掉并干等这一段数据，TDLib 若
        // 几十秒才给（或干脆被别的窗口抢走），用户看到的就是「一直卡在这里」，
        // 而且管线不会自己恢复 —— 只能靠重建。等数据再跳，管线始终是活的。
        let resume_playback = force_resume
            || self.player.is_playing()
            || self.player.resumes_after_held_frame()
            || self.paused_for_stall
            || self.paused_for_seek;
        self.paused_for_stall = false;
        self.pending_seek = Some(PendingSeek {
            target_ms,
            byte_offset,
            offset_provisional,
            resume_playback,
            hold_frame,
            started: Instant::now(),
        });
        self.seeking = None;
        self.error = None;
        self.loading = true;
        if self.player.is_playing() || self.player.is_holding_for_frame() {
            let _ = self.player.pause();
            if resume_playback {
                self.paused_for_seek = true;
            }
        }
        if std::env::var_os("TD_STREAM_LOG").is_some() {
            eprintln!(
                "[stream] seek pending target={target_ms}ms byte={byte_offset} available={}",
                source.available_from(byte_offset)
            );
        }
        Ok(())
    }

    /// 管线是否已经 preroll（时长 / 位置 / 帧任一已知）。
    fn prerolled(&self) -> bool {
        self.player.duration_ms() > 0 || self.player.position_ms() > 0 || self.frames > 0
    }

    /// 下发 seek；被拒绝时按同一 URI 重建管线一次（flush 已经把旧管线冲掉了）。
    fn apply_seek(
        &mut self,
        target_ms: i64,
        byte_offset: u64,
        resume_playback: bool,
        hold_frame: bool,
    ) -> Result<(), String> {
        let seek_result = if hold_frame {
            self.player
                .seek_ms_holding_frame(target_ms, resume_playback)
        } else {
            self.player.seek_ms(target_ms)
        };
        match seek_result {
            Ok(()) => {
                self.seek_rebuilt = false;
                self.seek_requested_ms = target_ms;
                // 记下 seek 起点 / 帧计数 / 回退点：新帧到达前显示加载提示，
                // 一直等不到就退回原位置（见 refresh_load_state）。
                let now = Instant::now();
                self.seeking = Some(SeekFlight {
                    started: now,
                    frames_at: self.frames,
                    origin_ms: self.seek_origin_ms,
                    resume_playback,
                });
                self.last_position_ms = target_ms;
                self.last_position_at = now;
                Ok(())
            }
            Err(error) => {
                if self.rebuild_after_seek_failure(
                    target_ms,
                    byte_offset,
                    resume_playback,
                    hold_frame,
                ) {
                    // 重建后由 poll() 在数据 / preroll 就绪时重新落位，先不报错。
                    Ok(())
                } else {
                    Err(error)
                }
            }
        }
    }

    /// seek 被拒（未 preroll / 段区间非法）之后管线不会自己恢复：重建一次。
    ///
    /// 返回 true 表示已经重建并在等数据后重新落位。
    fn rebuild_after_seek_failure(
        &mut self,
        target_ms: i64,
        byte_offset: u64,
        resume_playback: bool,
        hold_frame: bool,
    ) -> bool {
        if self.seek_rebuilt {
            return false;
        }
        let Some(uri) = self.player.uri().map(str::to_owned) else {
            return false;
        };
        if self.player.load(&uri).is_err() {
            return false;
        }
        self.seek_rebuilt = true;
        self.paused_for_stall = false;
        self.seeking = None;
        self.loading = true;
        self.pending_seek = Some(PendingSeek {
            target_ms,
            byte_offset,
            offset_provisional: target_ms > 0 && self.player.duration_ms() <= 0,
            resume_playback,
            hold_frame,
            started: Instant::now(),
        });
        self.paused_for_seek = true;
        // 松手落位要等数据到位、真正下发 seek 后才由播放器在目标帧上续播；
        // 这里提前 play 会让重建后的新管线在旧位置直接跑起来。
        if resume_playback && !hold_frame {
            let _ = self.player.play();
        }
        true
    }

    /// 待定 seek 的就绪推进：数据到位就下发，等太久就放弃并提示。
    fn progress_pending_seek(&mut self, events: &mut Vec<PlayerEvent>) {
        let Some(mut pending) = self.pending_seek else {
            return;
        };
        // 新会话（尤其画质切换）可能在 duration 还没查到时先收到 seek；那时
        // 「时间 → 字节」只能退成 0。等 demuxer 给出时长后必须重新预取目标区间，
        // 否则会下载片头却把 flush seek 发到中段，又回到「目标数据没到」的卡死路径。
        let duration = self.player.duration_ms();
        if let Some(resolved) = resolved_pending_offset(
            self.size,
            duration,
            pending.target_ms,
            pending.offset_provisional,
        ) {
            if let Some(source) = &self.source {
                source.prefetch(resolved, SEEK_PREFETCH_BYTES);
            }
            pending.byte_offset = resolved;
            pending.offset_provisional = false;
            pending.started = Instant::now();
            self.pending_seek = Some(pending);
        }
        let waited = pending.started.elapsed();
        let available = self
            .source
            .as_ref()
            .map(|source| source.available_from(pending.byte_offset))
            .unwrap_or(u64::MAX);
        let required = seek_required_bytes(self.size, pending.byte_offset);
        if seek_is_ready(available, required, self.prerolled(), waited) {
            self.pending_seek = None;
            match self.apply_seek(
                pending.target_ms,
                pending.byte_offset,
                pending.resume_playback,
                pending.hold_frame,
            ) {
                Ok(()) => {
                    // 只恢复 seek 前正在播放的会话；用户主动暂停时保留暂停态。
                    self.paused_for_seek = false;
                    self.paused_for_stall = false;
                    self.last_frame_at = Instant::now();
                    // 松手落位的续播由播放器等目标帧发布后自己做（见 seek_ms_on_release）。
                    if pending.resume_playback && !pending.hold_frame {
                        let _ = self.player.play();
                    }
                }
                Err(error) => events.push(PlayerEvent::Error(error)),
            }
            return;
        }
        if seek_wait_expired(waited) {
            eprintln!(
                "[stream] 待定 seek 等数据超时（{:.1}s），目标 {}ms",
                waited.as_secs_f32(),
                pending.target_ms
            );
            self.pending_seek = None;
            self.paused_for_seek = false;
            self.paused_for_stall = false;
            self.last_position_at = Instant::now();
            self.last_frame_at = self.last_position_at;
            if pending.resume_playback {
                let _ = self.player.play();
                events.push(PlayerEvent::Notice(
                    "跳转的位置还没下载完，先继续播放".to_string(),
                ));
            } else {
                events.push(PlayerEvent::Notice(
                    "跳转的位置还没下载完，已保留原播放位置".to_string(),
                ));
            }
        }
    }

    /// Sets playback speed, clamped to the -supported 0.5x...2.0x range.
    pub fn set_rate(&mut self, rate: f64) -> Result<(), String> {
        self.player.set_rate(rate)
    }

    /// Returns the current playback speed.
    pub fn rate(&self) -> f64 {
        self.player.rate()
    }
    pub fn seek_ratio(&mut self, ratio: f32) -> Result<(), String> {
        let duration = self.player.duration_ms();
        if duration <= 0 {
            return Ok(());
        }
        self.seek_ms((duration as f64 * ratio.clamp(0.0, 1.0) as f64).round() as i64)
    }
    /// 进度条松手：`ratio` 是松手时滑块的落点（0..=1），只在松手时调用一次。
    pub fn seek_ratio_on_release(&mut self, ratio: f32) -> Result<(), String> {
        let duration = self.player.duration_ms();
        if duration <= 0 {
            return Ok(());
        }
        self.seek_ms_on_release((duration as f64 * ratio.clamp(0.0, 1.0) as f64).round() as i64)
    }
    pub fn set_volume(&mut self, volume: f32) -> Result<(), String> {
        self.volume = volume.clamp(0.0, 1.0);
        self.player.volume(self.volume)
    }
    pub fn set_loop(&mut self, looping: bool) {
        self.looping = looping;
        self.player.set_loop(looping);
    }
    /// 取走播放器的循环 seek 统计（次数 / 总耗时 / 最大耗时），交给性能探针。
    pub fn take_loop_stats(&mut self) -> Option<(u32, Duration, Duration)> {
        self.player.take_loop_stats()
    }

    pub fn poll(&mut self) -> Vec<PlayerEvent> {
        let mut events = self.player.poll();
        // 轨道清单在 preroll 之后才有效，但 `g_object_get_property` 每帧两次并不便宜：
        // 降到 500ms 一次。轨道数不会中途变，用户切轨走的是 select_* 明确接口。
        let now = Instant::now();
        if now >= self.tracks_refresh_at {
            self.tracks_refresh_at = now + TRACKS_REFRESH;
            self.audio_tracks = self.player.audio_track_count();
            self.subtitle_tracks = self.player.subtitle_track_count();
            // 轨数很少（个位数）且 500ms 才刷一次：直接拷一份，UI 层拿快照更省事。
            self.audio_track_labels = self.player.audio_track_names().to_vec();
            self.subtitle_track_labels = self.player.subtitle_track_names().to_vec();
        }
        // 第一字幕轨已由 FFmpegPlayer 在打开容器时预打开并自动选中（它知道轨表到达的
        // 第一时间）；这里只同步选中态，不再重复下发 SelectSubtitle——重复选轨会重新
        // 打开解码器并清空刚解出的 ASS 事件，0.05s 的开场字幕因此丢失。
        let player_subtitle = self.player.current_subtitle_track();
        if !self.subtitle_decided && player_subtitle >= 0 {
            self.subtitle_decided = true;
        }
        self.subtitle_index = player_subtitle;
        for event in &events {
            match event {
                PlayerEvent::Error(message) => {
                    self.error = Some(message.clone());
                    self.pending_seek = None;
                    self.seeking = None;
                    self.paused_for_seek = false;
                    self.paused_for_stall = false;
                    self.loading = false;
                }
                PlayerEvent::Buffering(percent) => self.buffering = *percent,
                PlayerEvent::VideoSize(width, height) => self.video_size = Some((*width, *height)),
                _ => {}
            }
        }
        self.refresh_load_state(&mut events);
        self.tick_stall_pause();
        self.progress_pending_seek(&mut events);
        events
    }

    /// 卡顿（位置与画面都停、且还在播放）时把管线停住，等下载进度推进再续播。
    ///
    /// 为什么必须停管线：TDLib 的 Range 流下载跟不上时，playbin 仍停在 PLAYING，
    /// 播放时钟照走 —— 画面冻着、进度条继续前进，等数据到了一步跳过一大段。
    /// 用户看到的就是「缓冲时没有暂停、还在往后播」。
    fn tick_stall_pause(&mut self) {
        if self.pending_seek.is_some() || self.player.is_holding_for_frame() {
            // 待定 seek 自己会停管线并等数据；松手后等目标帧也是有意停住的，
            // 都不能再按卡顿插一脚（否则会把等帧续播取消掉）。
            return;
        }
        let streaming = self.server.is_some();
        // 视频还没出过第一帧时不能停管线（见 stall_pause_applies）。
        let stalled = self.error.is_none()
            && (self.loading || self.seeking.is_some())
            && stall_pause_applies(self.kind, self.frames);
        if should_pause_for_stall(
            streaming,
            self.player.is_playing(),
            stalled,
            self.paused_for_stall,
        ) && self.player.pause().is_ok()
        {
            self.paused_for_stall = true;
            self.stall_bytes = self.downloaded_bytes();
            self.stall_check_at = Instant::now() + STALL_CHECK_INTERVAL;
            if std::env::var_os("TD_STREAM_LOG").is_some() {
                eprintln!("[stream] stall pause at {}ms", self.player.position_ms());
            }
        }
        if self.paused_for_stall {
            // 暂停期间 UI 要一直显示「正在缓冲…」（show_loading 会因为 is_playing 变假而翻成 false）。
            self.loading = true;
            let now = Instant::now();
            if now < self.stall_check_at {
                return;
            }
            self.stall_check_at = now + STALL_CHECK_INTERVAL;
            let done = self.downloaded_bytes();
            let loaded_enough = done.saturating_sub(self.stall_bytes) >= STALL_RESUME_BYTES
                || (self.size > 0 && done >= self.size);
            if should_resume_from_stall(self.paused_for_stall, loaded_enough)
                && self.player.play().is_ok()
            {
                self.paused_for_stall = false;
                // 从暂停恢复：位置 / 帧时间戳重置，否则下一帧立刻又被判成卡顿。
                self.last_position_at = now;
                self.last_frame_at = now;
                if std::env::var_os("TD_STREAM_LOG").is_some() {
                    eprintln!("[stream] stall resume at {}ms", self.player.position_ms());
                }
            }
        }
    }

    /// 已下载字节数（本地会话返回 0）。
    fn downloaded_bytes(&self) -> u64 {
        if self.file_id <= 0 {
            return 0;
        }
        crate::tdlib::file_stream::shared()
            .download_progress(self.file_id)
            .map(|(done, _)| done.max(0) as u64)
            .unwrap_or(0)
    }

    /// 更新 `loading`：seek 后等新帧，或播放中位置长时间不动（后续内容还在下载）。
    fn refresh_load_state(&mut self, events: &mut Vec<PlayerEvent>) {
        if self.pending_seek.is_some() {
            // 目标区间还在下载：一直显示缓冲态，别让「位置没动」再判成卡顿。
            self.loading = true;
            return;
        }
        let now = Instant::now();
        let position = self.player.position_ms();
        if position != self.last_position_ms {
            self.last_position_ms = position;
            self.last_position_at = now;
        }
        if let Some(flight) = self.seeking {
            if self.frames != flight.frames_at {
                self.seeking = None;
                // 新帧到了：如果落位比目标早一截，说明目标区还没下载、容器退回了
                // 可解码范围。补一条可见提示（V3），别让用户以为拖动生效了。
                if seek_landed_short(self.seek_requested_ms, position) {
                    eprintln!(
                        "[stream] seek 落位早于目标：target={}ms landed={}ms",
                        self.seek_requested_ms, position
                    );
                    self.seek_requested_ms = 0;
                    events.push(PlayerEvent::Notice(
                        "目标位置还没下载，已跳到可播放位置".to_string(),
                    ));
                }
            } else {
                let waited = now.saturating_duration_since(flight.started);
                // 下发成功的 seek 也会永久等下去：目标区间没数据时容器不报错，只是
                // 再也没有新帧，而 SEEK_WAIT_MAX 只管「还没下发」的待定 seek。
                // 流式会话等这么久还没有帧，就提示并退回 seek 前的位置，别停在目标
                // 位置静默缓冲（真机：拖到 95% 后永久停在 22:50，没有任何提示）。
                if flight.resume_playback
                    && self.server.is_some()
                    && !self.seek_fallback_done
                    && seek_landing_expired(waited)
                {
                    eprintln!(
                        "[stream] seek 等帧超时（{:.1}s 无新帧），退回 {}ms",
                        waited.as_secs_f32(),
                        flight.origin_ms
                    );
                    self.seeking = None;
                    self.seek_fallback_done = true;
                    self.loading = false;
                    self.paused_for_stall = false;
                    self.paused_for_seek = false;
                    self.last_position_at = now;
                    self.last_frame_at = now;
                    events.push(PlayerEvent::Notice(
                        "跳转的位置还没下载完，已回到原位置继续播放".to_string(),
                    ));
                    // 回退本身也是一次跳转：原位置的数据本来就在本地，通常立刻落位。
                    if let Err(error) = self.request_seek(flight.origin_ms, true, false) {
                        events.push(PlayerEvent::Error(error));
                    }
                    return;
                }
                if !flight.resume_playback && seek_landing_expired(waited) {
                    // 暂停中松手跳转：目标帧一直没出来也只是保持暂停，别把加载指示器
                    // 永久挂在画面上（FFmpegPlayer 自己的等帧超时也会放手）。
                    self.seeking = None;
                    self.loading = false;
                    return;
                }
                self.loading = waited >= SEEK_LOAD_AFTER;
                return;
            }
        }
        if self.error.is_some() {
            self.loading = false;
            return;
        }
        // 卡顿暂停期间 is_playing() 已经是 false，再用 show_loading 会把它判成
        // 「没在播」→ 指示器消失，用户看到的是「在播但画面/位置不动」的静默卡死
        // （真机实测：停在 2:29 四十多秒，界面上没有任何缓冲提示）。
        if self.paused_for_stall {
            self.loading = true;
            return;
        }
        self.loading = show_loading(
            self.player.is_playing(),
            position,
            self.player.duration_ms(),
            now.saturating_duration_since(self.last_position_at),
            now.saturating_duration_since(self.last_frame_at),
            self.kind == SessionKind::Video,
        );
    }
    pub fn position_ms(&self) -> i64 {
        // 待定 seek 期间显示用户拖到的位置：视频是暂停的，进度条停在旧位置
        // 会让人以为没拖动。
        if let Some(pending) = self.pending_seek {
            return pending.target_ms;
        }
        self.player.position_ms()
    }
    pub fn duration_ms(&self) -> i64 {
        self.player.duration_ms()
    }
    pub fn is_playing(&self) -> bool {
        // 卡顿自动暂停、以及播放中发起的待定 seek，仍按「在播」上报；暂停中
        // 发起的 seek 保持暂停态，播放键不会错误地显示成暂停。
        reports_playing(
            self.player.is_playing() || self.player.resumes_after_held_frame(),
            self.paused_for_stall,
            self.pending_seek
                .is_some_and(|pending| pending.resume_playback),
        )
    }
    pub fn wants_animation(&self) -> bool {
        // 松手后等目标帧（哪怕原本是暂停态）也要持续要帧，目标帧一到就能马上上屏。
        self.is_playing()
            || self.buffering < 100
            || self.loading
            || self.player.is_holding_for_frame()
            || self.player.is_waiting_for_first_frame()
    }

    /// 已缓存区间（0..1，按文件字节折算）：查看器画灰色缓存条用。
    /// 本地文件视为整段可用。
    pub fn buffered_ranges(&self) -> Vec<(f32, f32)> {
        if self.server.is_none() {
            return vec![(0.0, 1.0)];
        }
        if self.file_id <= 0 || self.size == 0 {
            return Vec::new();
        }
        let total = self.size as f64;
        crate::tdlib::file_stream::shared()
            .buffered_ranges(self.file_id)
            .into_iter()
            .filter_map(|(start, end)| {
                let begin = (start as f64 / total).clamp(0.0, 1.0) as f32;
                let end = (end as f64 / total).clamp(0.0, 1.0) as f32;
                (end > begin).then_some((begin, end))
            })
            .collect()
    }
    /// 当前播放 / 跳转目标位置的缓冲进度（0..100）；本地会话或没有源时返回 None。
    ///
    /// 不能再用整份文件的下载百分比：流式播放时 TDLib 可能已经下好了当前位置需要的
    /// 一整段（例如 15MB），但整份 380MB 文件才 4%，界面却一直显示「缓冲 4%」，
    /// 看起来像卡在开头。这里只算「从当前位置起、首帧/起播需要的这一段」的可用比例：
    /// 够了就返回 100（查看器显示「正在解码…」），不够才按这段的填充度显示百分比。
    pub fn load_percent(&self) -> Option<i32> {
        let source = self.source.as_ref()?;
        if self.file_id <= 0 || self.size == 0 {
            return None;
        }
        let target_ms = if let Some(pending) = self.pending_seek {
            pending.target_ms
        } else if self.seeking.is_some() && self.seek_requested_ms > 0 {
            self.seek_requested_ms
        } else {
            self.position_ms().max(0)
        };
        let duration = self.player.duration_ms();
        let offset = seek_byte_offset(self.size, duration, target_ms);
        let required = seek_required_bytes(self.size, offset);
        let available = source.available_from(offset);
        Some(buffer_percent(available, required))
    }

    /// 音轨数量（至少 1；只有 >1 时查看器才显示音轨按钮）。
    pub fn audio_track_count(&self) -> usize {
        self.audio_tracks
    }

    /// 字幕轨数量（0 = 没有字幕，查看器不显示字幕按钮）。
    pub fn subtitle_track_count(&self) -> usize {
        self.subtitle_tracks
    }

    /// 音轨显示名（可能与数量不等长，缺失的由 UI 兜底成「音轨 N」）。
    pub fn audio_track_labels(&self) -> Vec<String> {
        self.audio_track_labels.clone()
    }

    /// 字幕轨显示名。
    pub fn subtitle_track_labels(&self) -> Vec<String> {
        self.subtitle_track_labels.clone()
    }

    /// 当前该显示的字幕文本（关闭字幕时为 None）。文本由播放器的文本 appsink 收集，
    /// 查看器自己画在画面底部。
    pub fn subtitle_text(&self) -> Option<String> {
        if self.subtitle_index < 0 {
            return None;
        }
        self.player.subtitle_text().map(str::to_owned)
    }

    /// 取 ASS 原样渲染的叠加层更新（有更新才返回；`image = None` 表示撤掉旧叠加层）。
    pub fn take_subtitle_overlay(
        &mut self,
    ) -> Option<crate::tdlib::media::types::SubtitleOverlayUpdate> {
        self.player.take_subtitle_overlay()
    }

    /// 当前字幕轨是否是 ASS/SSA：ASS 轨在叠加层还没渲染好时不要退回纯文本（会闪跳）。
    pub fn current_subtitle_is_ass(&self) -> bool {
        self.player.current_subtitle_is_ass()
    }

    /// 当前音轨下标（0 起）。
    pub fn selected_audio_track(&self) -> i32 {
        self.audio_index
    }

    /// 当前字幕轨下标；-1 = 关闭。
    pub fn selected_subtitle_track(&self) -> i32 {
        self.subtitle_index
    }

    /// 切换音轨（playbin current-audio）。
    pub fn select_audio_track(&mut self, index: i32) -> Result<(), String> {
        self.player.select_audio_track(index)?;
        self.audio_index = index;
        Ok(())
    }

    /// 切换字幕轨；`-1` 关闭字幕（playbin current-text）。
    ///
    /// 用户选过之后自动打开不再生效（哪怕选的是「关闭」）。
    pub fn select_subtitle_track(&mut self, index: i32) -> Result<(), String> {
        self.subtitle_decided = true;
        self.player.select_subtitle_track(index)?;
        self.subtitle_index = index;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loading_needs_a_real_stall() {
        assert!(!show_loading(
            true,
            1000,
            10_000,
            Duration::from_millis(100),
            Duration::from_millis(100),
            true
        ));
        assert!(show_loading(
            true,
            1000,
            10_000,
            STALL_AFTER,
            STALL_AFTER,
            true
        ));
        // 用户暂停时不显示加载态。
        assert!(!show_loading(
            false,
            1000,
            10_000,
            STALL_AFTER,
            STALL_AFTER,
            true
        ));
        // 音频没有帧，只看播放位置。
        assert!(show_loading(
            true,
            1000,
            10_000,
            STALL_AFTER,
            Duration::ZERO,
            false
        ));
        // 片尾停住是正常结束。
        assert!(!show_loading(
            true,
            9_900,
            10_000,
            STALL_AFTER,
            STALL_AFTER,
            true
        ));
    }

    /// 只有「流式 + 正在播 + 卡住 + 还没暂停」才自动暂停；本地文件、已暂停都不碰。
    #[test]
    fn stall_pause_only_for_streaming_playback() {
        assert!(should_pause_for_stall(true, true, true, false));
        assert!(
            !should_pause_for_stall(false, true, true, false),
            "本地文件不因卡顿暂停"
        );
        assert!(
            !should_pause_for_stall(true, false, true, false),
            "已经不在播就不重复暂停"
        );
        assert!(
            !should_pause_for_stall(true, true, false, false),
            "没卡住不暂停"
        );
        assert!(
            !should_pause_for_stall(true, true, true, true),
            "已经暂停过了"
        );
    }

    /// 时长 → 字节偏移：边界钳好，时长未知时退回 0（不预取）。
    #[test]
    fn seek_byte_offset_maps_time_to_bytes() {
        assert_eq!(seek_byte_offset(8_000, 10_000, 5_000), 4_000);
        assert_eq!(seek_byte_offset(8_000, 10_000, 0), 0);
        assert_eq!(seek_byte_offset(8_000, 10_000, 20_000), 8_000);
        assert_eq!(
            seek_byte_offset(8_000, 0, 5_000),
            0,
            "时长未知时只能从 0 预取"
        );
        assert_eq!(seek_byte_offset(0, 10_000, 5_000), 0);
        assert_eq!(seek_byte_offset(8_000, 10_000, -100), 0);
    }

    #[test]
    fn pending_seek_resolves_its_offset_after_duration_becomes_known() {
        assert_eq!(resolved_pending_offset(8_000, 0, 5_000, true), None);
        assert_eq!(
            resolved_pending_offset(8_000, 10_000, 5_000, true),
            Some(4_000)
        );
        assert_eq!(
            resolved_pending_offset(8_000, 10_000, 5_000, false),
            None,
            "时长已知时算出的偏移不需要二次改写"
        );
    }

    /// 待定 seek 只在「数据够 + 管线 preroll」时下发；等太久要放手（不能永远缓冲）。
    #[test]
    fn pending_seek_waits_for_data_and_preroll() {
        assert!(
            !seek_is_ready(0, SEEK_READY_BYTES, true, Duration::ZERO),
            "没有数据不能跳"
        );
        assert!(
            !seek_is_ready(SEEK_READY_BYTES, SEEK_READY_BYTES, false, Duration::ZERO),
            "管线还没 preroll 先等一下"
        );
        assert!(seek_is_ready(
            SEEK_READY_BYTES,
            SEEK_READY_BYTES,
            true,
            Duration::ZERO
        ));
        assert!(
            seek_is_ready(SEEK_READY_BYTES, SEEK_READY_BYTES, false, SEEK_PREROLL_WAIT),
            "重建管线后迟迟不 preroll 也要照常下发"
        );
        assert!(!seek_is_ready(
            SEEK_READY_BYTES - 1,
            SEEK_READY_BYTES,
            true,
            SEEK_WAIT_MAX
        ));
        assert!(!seek_wait_expired(SEEK_WAIT_MAX - Duration::from_millis(1)));
        assert!(seek_wait_expired(SEEK_WAIT_MAX));
    }

    #[test]
    fn seek_readiness_near_eof_uses_remaining_file_bytes() {
        let size = 2 * SEEK_READY_BYTES;
        let offset = size - 128 * 1024;
        let required = seek_required_bytes(size, offset);
        assert_eq!(required, 128 * 1024);
        assert!(seek_is_ready(required, required, true, Duration::ZERO));
        assert_eq!(seek_required_bytes(size, size), 0);
    }

    #[test]
    fn seek_resumes_a_stall_paused_session_without_new_download() {
        assert!(should_resume_after_seek(false, false, true));
        assert!(should_resume_after_seek(false, true, false));
        assert!(should_resume_after_seek(true, false, false));
        assert!(!should_resume_after_seek(false, false, false));
    }

    #[test]
    fn seek_that_lands_short_of_the_target_is_reported() {
        // 拖到 22s、实际落在 12s（目标区没下载，容器退回了可解码范围）：要提示。
        assert!(seek_landed_short(22_000, 12_000));
        // 正常 seek 落到目标前最近的关键帧（退 2s）：不算没到位。
        assert!(!seek_landed_short(22_000, 20_000));
        assert!(!seek_landed_short(22_000, 22_000));
        // 目标 / 落位为 0（片头、时长未知）时不提示。
        assert!(!seek_landed_short(0, 0));
        assert!(!seek_landed_short(0, 12_000));
    }

    /// 已下发却一直没新帧的 seek：超时必须能收尾，不能永久停在目标位置。
    #[test]
    fn seek_landing_timeout_is_bounded() {
        assert!(!seek_landing_expired(
            SEEK_LAND_WAIT - Duration::from_millis(1)
        ));
        assert!(seek_landing_expired(SEEK_LAND_WAIT));
        // 比「待定 seek」的等待短：数据没到先走 pending，两条提示不会撞在一起。
        assert!(SEEK_LAND_WAIT < SEEK_WAIT_MAX);
    }

    /// 缓冲百分比只看当前需要的窗口，不是整份文件：当前位置已有 15MB、只需 0.5MB
    /// 时必须是 100%（正在解码），不能因为整份 380MB 才 4% 就一直写「缓冲 4%」。
    #[test]
    fn buffer_percent_measures_the_needed_window_not_the_whole_file() {
        let required = SEEK_READY_BYTES;
        assert_eq!(buffer_percent(0, required), 0);
        assert_eq!(buffer_percent(required / 2, required), 50);
        assert_eq!(buffer_percent(required - 1, required), 99);
        assert_eq!(buffer_percent(required, required), 100);
        // 整份文件下了 4% 也可能远大于当前窗口：照样算满。
        assert_eq!(buffer_percent(15 * 1024 * 1024, required), 100);
        assert_eq!(buffer_percent(0, 0), 100);
    }

    /// 视频首帧之前不许按卡顿停管线（会把首帧饿死，见 stall_pause_applies）。
    #[test]
    fn stall_pause_waits_for_the_first_video_frame() {
        assert!(!stall_pause_applies(SessionKind::Video, 0));
        assert!(stall_pause_applies(SessionKind::Video, 1));
        // 纯音频没有首帧概念，照常按卡顿停。
        assert!(stall_pause_applies(SessionKind::Audio, 0));
    }

    #[test]
    fn pending_seek_toggle_preserves_the_pre_seek_play_intent() {
        assert_eq!(pending_seek_toggle(true), PendingSeekToggle::CancelAndPause);
        assert_eq!(pending_seek_toggle(false), PendingSeekToggle::PlayWhenReady);
    }

    #[test]
    fn paused_pending_seek_does_not_report_playing() {
        assert!(!reports_playing(false, false, false));
        assert!(reports_playing(false, false, true));
        assert!(reports_playing(false, true, false));
        assert!(reports_playing(true, false, false));
    }

    /// 有字幕轨时自动打开第一条；用户选过（开着或关掉）就不再动。

    /// 恢复看「确实暂停了 + 下载进度够」；只看进度会反复「恢复→立刻又卡」。
    #[test]
    fn stall_resume_needs_progress() {
        assert!(should_resume_from_stall(true, true));
        assert!(!should_resume_from_stall(true, false), "下载没推进不能恢复");
        assert!(!should_resume_from_stall(false, true), "没暂停过就无需恢复");
    }
}
