//! FFmpeg 播放器状态机：解封装 → 解码 → 按时间戳出帧，音频输出交给 rodio。
//!
//! # 公开 API
//!
//! 事件类型 `PlayerEvent`、媒体类型 `MediaKind`、`VideoFrame`、`SubtitleCue` /
//! `active_subtitle` 统一从 `super::types` 复用，不另立一套。
//!
//! 解码核心的纯 FFI 部分（打开容器、选流、开解码器、错误文本、软解名映射）复用
//! `src/media/ffmpeg_decoder.rs`；本文件只补它还没有的：seek、按时间戳出帧、音频 PCM
//! 提取、字幕文本抽取、线程驱动与状态机。
//!
//! # 线程模型（一写一读，锁内不做 FFI）
//!
//!   UI 线程 (FFmpegPlayer)                    解码线程 (Worker，独占 AVFormatContext)
//!     clock.play/pause/seek  ───────────────▶  只读 clock 决定「这一帧到点没有」
//!     pull_frame()  ◀──────── FrameSlot   ◀──  按 pts 发布 VideoFrame
//!     poll()        ◀──────── events 队列 ◀──  EndOfStream / Error / Notice
//!     rodio Player  ◀──────── AudioQueue  ◀──  解码出的 f32 立体声 PCM
//!     command tx    ─────────────────────────▶  Attach/Seek/切轨/Stop
//!
//! - **位置时钟**由 UI 线程写（play/pause/seek 立即生效，进度条不等解码线程），
//!   解码线程只读它做节流：帧的 pts 早于「时钟 + 5ms」就发布，落后太多就丢帧
//!   （与视频壁纸 `layout/video_wallpaper.rs` 的丢旧帧策略一致）。
//! - 保调变速：rodio 按设备时钟拉数据，独立音频生产线程在 1× 时原样透传 PCM；
//!   其余倍率通过 FFmpeg `atempo`（WSOLA 时间伸缩）保持音高。`AudioQueue` 容量固定
//!   （约 2 秒源 PCM），队列满时解码线程停手，天然形成背压。
//! - 锁只保护小状态（clock / 帧槽 / 事件 / PCM 队列 / 字幕），所有 FFmpeg 调用都在
//!   各自独占线程内完成；`atempo` 在 `ffmpeg-audio` 线程执行，rodio 回调只从有界
//!   预缓冲出队，锁内不碰 FFI。
//!
//! # 当前实现的边界（TODO，按优先级）
//!
//! 1. **视频硬解未落地**：`ffmpeg_decoder::open_decoder` 可能返回
//!    d3d11va/vaapi/mediacodec 硬解上下文，其输出帧在 GPU 内存里，`sws_scale` 读不了。
//!    这里探测到硬解就主动退回软解（软解永远可用）。TODO：
//!    `av_hwframe_transfer_data` 拷回系统内存后再转 RGBA。
//! 2. **字幕只有文本轨**：按 `avcodec_decode_subtitle2` 取
//!    `AVSubtitleRect::text`（缺省时退到 `ass` 字段并剥掉样式前缀），不渲染 ASS
//!    样式、不支持 PGS 图形字幕。TODO：ASS 渲染器 + 图形字幕。
//! 3. **切轨要重定位**：切音轨 / 字幕轨会 flush 解码器并 seek 回当前位置，听觉上可能有
//!    几十毫秒的重复。TODO：切轨只 flush 对应解码器，不重定位容器。
//! 4. **流式加载进度是近似值**：`buffered_ranges` / `load_percent` 用「demuxer
//!    已读到的最大 pts / 总时长」估算；真实字节进度在 `playback.rs` 的 TDLib 层
//!    （本文件不持有 `ByteSource`）。本地文件直接报整段可用。
//! 5. **循环播放的 seek 在解码线程内同步做**：短循环（2–6s）会有可感知的抖动。
//! 6. **缩放走 CPU sws**：`set_output_size` 只影响 sws 的目标分辨率，没有 GPU 缩放。
//! 7. **多音轨不同采样率**：`AudioQueue` 的采样率在打开时固定（rodio 音源声明后
//!    不能变），中途换到采样率不同的音轨时按原采样率硬播。TODO：换轨时重建 rodio 音源。

use std::collections::VecDeque;
use std::ffi::{c_int, c_void, CStr, CString};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use eframe::egui::ColorImage;
use ffmpeg_sys_next as sys;
use rodio::{ChannelCount, DeviceSinkBuilder, MixerDeviceSink, Player, SampleRate, Source};

// 事件 / 帧 / 轨道类型统一来自 types 模块，不另立一套。
use super::ffmpeg_decoder::{error_text, TrackInfo};
use super::hdr::{HdrFrame, HdrInfo};
/// FFmpeg 9.x 的 SWS_FAST_BILINEAR（enum SwsFlags 成员，bindgen 不导出宏）。
const SWS_FAST_BILINEAR: c_int = 1;
use super::ass_render::AssRenderer;
use super::types::{
    active_subtitle, MediaKind, PlayerEvent, SubtitleCue, SubtitleOverlayUpdate, VideoFrame,
};

/// 速率下限。
pub const MIN_PLAYBACK_RATE: f64 = 0.5;
/// 速率上限。
pub const MAX_PLAYBACK_RATE: f64 = 2.0;

/// 帧 pts 只要不晚于「时钟 + 这个余量」就立即发布（画面不会提前闪）。
const PRESENT_LEAD_MS: i64 = 5;
/// 落后超过这个差值的帧直接丢（解码跟不上 / UI 卡顿之后不要补偿式快放）。
const MAX_FRAME_LAG_MS: i64 = 120;
static HDR_LAG_DROPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static HDR_OVERWRITE_PUBLISHED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static HDR_OVERWRITE_DROPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static HDR_PUBLISHED_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// 画面多久没更新就算「饿了」，此时迟到帧也照发。
const STARVE_MS: u64 = 50;
static LAST_PUBLISH_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn monotonic_us() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}
fn publish_starved() -> bool {
    monotonic_us().saturating_sub(LAST_PUBLISH_US.load(Ordering::Relaxed)) >= STARVE_MS * 1000
}
/// 音频队列容量（秒）：队列满时解码线程停手，形成背压。
const AUDIO_QUEUE_SECONDS: u32 = 2;
/// 解码线程空闲时的轮询间隔（等帧到点 / 等音频队列腾空）。
/// 松手后等目标帧的最长时间：超时也按原意图收尾（在播的续播、暂停的保持暂停），
/// 不能让画面 / 时钟永远钉在目标位置等一个不会来的帧。
const HELD_FRAME_TIMEOUT: Duration = Duration::from_millis(1500);

/// 硬解「送包正常但一直收不到帧」多久才判定不可用、降级软解。
///
/// MediaCodec 要等十几帧的输出延迟才吐第一帧，4K 更久；按包数判会误降级。
const HARDWARE_FRAME_TIMEOUT: Duration = Duration::from_secs(4);

const IDLE_POLL: Duration = Duration::from_millis(2);
/// 暂停 / 结束后等命令的阻塞时长（命令到达会立刻唤醒，这个值只决定最长延迟）。
const COMMAND_WAIT: Duration = Duration::from_millis(20);
/// 字幕条目最多保留多少条（只留当前位置前后一小段）。
const MAX_SUBTITLE_CUES: usize = 128;
/// ASS 事件表最多保留多少条（解封装只领先约 1s，正常远小于这个数）。
const MAX_ASS_EVENTS: usize = 256;
/// ASS 带动画标签的事件（\fade / \move / \t / \k）两次重绘的最小间隔；静态事件只渲染一次。
const ASS_ANIM_FRAME_MS: u64 = 90;
/// ASS 渲染线程的空闲轮询间隔（同时响应 abort）。
const ASS_IDLE_POLL: Duration = Duration::from_millis(15);

/// 播放状态；解码线程只认时钟，
/// 不认这个枚举，它只用于 UI 侧的 `is_playing` / toggle 语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlayerState {
    /// 没有装载媒体（stop 之后 / 初始状态）。
    Null,
    /// 已装载但暂停。
    Paused,
    /// 正在播放。
    Playing,
    /// 片尾（未开启循环）。
    Ended,
}

/// 「松手后先出目标帧再续播」的等待状态（见 FFmpegPlayer::seek_ms_holding_frame）。
#[derive(Debug, Clone, Copy)]
struct HeldSeek {
    /// 这次 seek 的视频代次：只有这一代发布的帧才算目标帧。
    epoch: u32,
    /// 目标帧出来后是否自动续播（松手前在播）。
    resume: bool,
    started: Instant,
}

/// 播放时钟：位置的唯一真值。UI 线程写，解码线程只读。
#[derive(Debug)]
struct Clock {
    /// 上一次 play/pause/seek 时锚定的位置。
    base_ms: i64,
    /// base_ms 对应的墙上时刻。
    anchor: Instant,
    /// 是否在走。
    playing: bool,
    /// 倍速（影响位置推进速度）。
    rate: f64,
}

impl Clock {
    fn new() -> Self {
        Self {
            base_ms: 0,
            anchor: Instant::now(),
            playing: false,
            rate: 1.0,
        }
    }

    /// 当前播放位置（毫秒）。暂停时就是 base_ms。
    fn position_ms(&self) -> i64 {
        if !self.playing {
            return self.base_ms;
        }
        let elapsed = self.anchor.elapsed().as_secs_f64() * 1000.0 * self.rate;
        self.base_ms.saturating_add(elapsed.max(0.0) as i64)
    }

    fn play(&mut self) {
        if !self.playing {
            self.anchor = Instant::now();
            self.playing = true;
        }
    }

    fn pause(&mut self) {
        if self.playing {
            self.base_ms = self.position_ms();
            self.playing = false;
        }
    }

    /// 直接把位置钉到 ms（seek / 片尾 / 起播）。播放态不变。
    fn set_position(&mut self, ms: i64) {
        self.base_ms = ms.max(0);
        self.anchor = Instant::now();
    }

    fn set_rate(&mut self, rate: f64) {
        self.base_ms = self.position_ms();
        self.anchor = Instant::now();
        self.rate = rate;
    }
}

/// 帧槽：解码线程只放「已经到点」的最新一帧，UI 取走即空。
///
/// 只留最新一帧（不排队）是刻意的：UI 掉帧时不该回放积压帧，取帧一律 drain 到最新。
struct FrameSlot {
    frame: Option<VideoFrame>,
}

/// 一条已解码的 ASS 字幕事件：原始 Dialogue 行（带样式名/边距/标签）+ 起止毫秒。
#[derive(Clone, Debug, PartialEq, Eq)]
struct AssEvent {
    start_ms: i64,
    end_ms: i64,
    /// 交给 ASS 渲染器的完整 `Dialogue: Layer,Start,End,Style,Name,...` 行。
    line: String,
    /// 正文里含持续动画标签（\move/\t/\k 等）：整个事件期间按帧节流重绘。
    continuous_animation: bool,
    /// \fade/\fad 的淡入结束时刻：只有它之前需要重绘。
    fade_in_end_ms: i64,
    /// \fade/\fad 的淡出开始时刻：只有它之后需要重绘；两者之间是静态画面。
    fade_out_start_ms: i64,
}

/// FFmpegPlayer 与 ASS 渲染线程共享的输入/输出。
///
/// 输入侧由解封装线程写事件（`events`）、装载线程写轨道头/字体/输出尺寸（`headers`/`fonts`/
/// `render_size`）、UI 线程写选中的轨（`selected`）；渲染线程只读输入、写 `overlay` 与
/// `overlay_serial`。锁内只做小结构拷贝，渲染（几十到几百毫秒）在锁外完成。
struct AssRenderInput {
    /// 每条字幕轨的 ASS 头（extradata）；`None` 表示该轨不是 ASS/SSA（走纯文本通路）。
    headers: Vec<Option<String>>,
    /// MKV 附件里的字体文件字节（ttf/otf/ttc），装载时一次拷贝，渲染器重建时读。
    fonts: Vec<Vec<u8>>,
    /// 字体集合每次变化（新装载 / 卸载）自增，渲染线程据此重建 FontDatabase / Renderer。
    fonts_epoch: u64,
    /// 叠加层输出分辨率（按视频源尺寸等比缩小到不超过 1920x1080）。
    render_size: Option<(u32, u32)>,
    /// 当前选中的 ASS 字幕轨（0 基序号）；-1 = 当前不是 ASS 轨。
    selected: i32,
    /// 当前 ASS 轨已解码出的事件（只保留当前时间附近）。
    events: Vec<AssEvent>,
    /// 事件表被清空 / 换轨时自增；渲染线程看到它变化就丢掉「上一帧还是同一组事件」的缓存。
    revision: u64,
    /// 最近一次渲染完成的叠加层（预乘 RGBA）。None = 当前没有 ASS 字幕。
    overlay: Option<Arc<ColorImage>>,
    overlay_serial: u64,
}

impl AssRenderInput {
    fn new() -> Self {
        Self {
            headers: Vec::new(),
            fonts: Vec::new(),
            fonts_epoch: 0,
            render_size: None,
            selected: -1,
            events: Vec::new(),
            revision: 0,
            overlay: None,
            overlay_serial: 0,
        }
    }
}

/// 撤掉当前叠加层并让序号前进（UI 看到新序号 + image=None 才会把旧纹理清掉）。
fn clear_ass_overlay(ass: &mut AssRenderInput) {
    if ass.overlay.take().is_some() {
        ass.overlay_serial = ass.overlay_serial.wrapping_add(1);
    }
}

/// 预渲染好的下一帧：到 `target_ms` 且激活事件组相同时直接发布，不必现场再渲染。
struct PreparedAssOverlay {
    target_ms: i64,
    key: Vec<(i64, i64, String)>,
    /// 目标时刻这一组事件没有淡入淡出/持续动画：整段静态，晚到时也能直接发布。
    static_frame: bool,
    image: Arc<ColorImage>,
}

fn ass_event_key(events: &[AssEvent]) -> Vec<(i64, i64, String)> {
    events
        .iter()
        .map(|event| (event.start_ms, event.end_ms, event.line.clone()))
        .collect()
}

fn ass_events_at(events: &[AssEvent], at_ms: i64) -> Vec<AssEvent> {
    events
        .iter()
        .filter(|event| event.start_ms <= at_ms && at_ms < event.end_ms)
        .cloned()
        .collect()
}

/// 下一个值得预渲染的非空事件组。
///
/// 不能只取「当前事件结束」：比如上一句 5.0s 结束、下一句 5.1s 才开始，如果等到 5.0s
/// 才看下一帧，100ms 的渲染时间就全落在空隙里了。这里跳过空的时间点，直接找下一组
/// 和当前不同、且非空的激活事件，趁当前字幕还在屏幕上时先画好。
fn next_ass_prefetch(
    events: &[AssEvent],
    now_ms: i64,
    current_key: &[(i64, i64, String)],
) -> Option<(i64, Vec<AssEvent>)> {
    let mut times: Vec<i64> = events
        .iter()
        .flat_map(|event| [event.start_ms, event.end_ms])
        .filter(|at| *at > now_ms)
        .collect();
    times.sort_unstable();
    times.dedup();
    for at in times {
        let at_events = ass_events_at(events, at);
        if at_events.is_empty() {
            continue;
        }
        if ass_event_key(&at_events) == current_key {
            continue;
        }
        return Some((at, at_events));
    }
    None
}

fn ass_events_animated(events: &[AssEvent], now_ms: i64) -> bool {
    events.iter().any(|event| {
        event.continuous_animation
            || now_ms < event.fade_in_end_ms
            || now_ms >= event.fade_out_start_ms
    })
}

/// 把当前激活事件拼成临时 ASS 脚本并渲染一帧。
fn render_ass_overlay_frame(
    renderer: &mut AssRenderer,
    header: &str,
    events: &[AssEvent],
    at_ms: i64,
) -> Result<Arc<ColorImage>, String> {
    // libass（Windows、Linux / macOS 的 avfilter ass 滤镜；安卓直调 libass.so）自己按
    // PlayRes/输出尺寸换算模糊与描边，直接给原始事件行，不修改任何 \blur / \be 数值。
    let extra: usize = events.iter().map(|event| event.line.len() + 1).sum();
    let mut script_text = String::with_capacity(header.len() + extra + 2);
    script_text.push_str(header);
    if !script_text.ends_with('\n') {
        script_text.push('\n');
    }
    for event in events {
        script_text.push_str(&event.line);
        script_text.push('\n');
    }
    renderer.render_script(&script_text, at_ms)
}

/// 尝试预渲染「下一组激活事件」。成功则放进 `prepared`，失败记下 key 避免 15ms 重试刷屏。
fn prepare_next_ass_overlay(
    renderer: &mut AssRenderer,
    header: &str,
    events: &[AssEvent],
    target_ms: i64,
    prepared: &mut Option<PreparedAssOverlay>,
    failed: &mut Option<(i64, Vec<(i64, i64, String)>)>,
) -> Option<String> {
    let key = ass_event_key(events);
    if prepared
        .as_ref()
        .is_some_and(|entry| entry.target_ms == target_ms && entry.key == key)
    {
        return None;
    }
    if failed
        .as_ref()
        .is_some_and(|(at, failed_key)| *at == target_ms && *failed_key == key)
    {
        return None;
    }
    let static_frame = !ass_events_animated(events, target_ms);
    match render_ass_overlay_frame(renderer, header, events, target_ms) {
        Ok(image) => {
            if std::env::var_os("TD_TRACE").is_some() {
                eprintln!(
                    "[ffmpeg] ASS 预渲染完成 target={target_ms}ms events={} size={:?}",
                    events.len(),
                    image.resolution()
                );
            }
            *prepared = Some(PreparedAssOverlay {
                target_ms,
                key,
                static_frame,
                image,
            });
            *failed = None;
            None
        }
        Err(error) => {
            *prepared = None;
            *failed = Some((target_ms, key));
            Some(error)
        }
    }
}
/// 解码线程与 UI 线程共享的小状态（见文件头「线程模型」）。
struct Shared {
    clock: Mutex<Clock>,
    frame: Mutex<FrameSlot>,
    /// 桌面 HDR 视频最新一帧：交 wgpu 独立呈现层；SDR 会话永远为空。
    hdr_frame: Mutex<Option<Arc<HdrFrame>>>,
    /// 本路视频的 HDR 配置；None = 普通 SDR（保持原有 glow 帧路径）。
    hdr_info: Mutex<Option<HdrInfo>>,
    /// 本会话是否已发布过桌面 HDR 源帧（给 UI 决定加载态）。
    hdr_published: AtomicBool,
    events: Mutex<Vec<PlayerEvent>>,
    /// 音频样本队列（解码线程写，rodio 音源读）。
    audio: Arc<AudioQueue>,
    /// 总时长（ms），装载时由解封装结果填一次。
    duration_ms: AtomicI64,
    /// demuxer 已经读到的最大 pts（ms）：流式会话用它近似「已缓冲到哪」。
    read_ahead_ms: AtomicI64,
    /// 是否已经播到片尾。
    ended: AtomicBool,
    /// 预滚中：已请求起播但首帧还没上屏。
    ///
    /// 这段时间时钟**不前进**（位置钉在 0），但解码线程要保持工作，否则首帧永远
    /// 解不出来、起播永远挂起。首帧由 UI 取走并上传到画面后，经
    /// `mark_frame_presented` 才清掉并真正起播。
    preroll: AtomicBool,
    /// 首帧是否已经解码并发布到帧槽。
    ///
    /// 只表示解码线程有帧可给 UI，不表示画面已经显示；起播必须等 UI 的
    /// `mark_frame_presented` 回执，否则时钟会跑在首帧上屏之前。
    first_frame: AtomicBool,
    /// 是否循环播放（解码线程在 EOS 分支读它）。
    looping: AtomicBool,
    /// 视频输出尺寸（sws 的目标分辨率），None = 跟随源分辨率。
    output_size: Mutex<Option<(u32, u32)>>,
    /// 已解出的字幕条目（只留当前位置附近）。
    cues: Mutex<Vec<SubtitleCue>>,
    /// 后台打开完成后回传的轨道表（音轨, 字幕轨）。
    ///
    /// `load` 不在 UI 线程打开容器（网络流会阻塞几十秒，界面直接卡死），
    /// 打开结果由 worker 线程写到这里，UI 侧读它拿轨道标签。
    tracks: Mutex<Option<(Vec<TrackInfo>, Vec<TrackInfo>)>>,
    /// 后台打开时读到的音频采样率（建 rodio 输出要用）。
    sample_rate: std::sync::atomic::AtomicU32,
    /// 视频线程最近解出的帧 pts（ms）。解封装线程用它判断视频积压 / 是否落后。
    video_pts_ms: AtomicI64,
    /// 视频线程已经吐完片尾延迟帧；解封装线程等它置位后再报 EndOfStream。
    video_eos_done: AtomicBool,
    /// 视频是否走 MediaCodec 直出（帧直接进 Surface，UI 用外部纹理画）。
    surface_mode: AtomicBool,
    /// 本次会话已确认没有可解码的视频链（无视频轨或视频解码器打开失败）。
    video_unavailable: AtomicBool,
    /// 关闭中：给 FFmpeg 的 AVIOInterruptCB 用。置位后阻塞中的 avio 读 / 打开
    /// 以 AVERROR_EXIT 返回，Drop 里的线程 join 才有界（见 FFmpegPlayer::drop）。
    abort: AtomicBool,
    /// 视频代次：每次 seek / 装载自增。解封装线程给视频消息打上当时的代次，
    /// 视频线程发布帧时丢掉旧代次的；松手等帧也靠它区分「目标帧」和旧位置的残帧。
    video_epoch: AtomicU32,
    /// 最近一次真正发布到帧槽（或 Surface）的帧代次；UI 据此判断目标帧到了没有。
    published_epoch: AtomicU32,
    /// 最近一次由 UI 确认已经上传 / 提交、可以上屏的帧代次。
    /// `u32::MAX` = 本次装载还没有任何画面呈现；松手等帧与起播都以它为准。
    presented_epoch: AtomicU32,
    /// 已经上屏的 Surface 帧数：UI 按它触发重绘 / 判断画面是否在动。
    surface_serial: std::sync::atomic::AtomicU64,
    /// 当前视频时间原点：首帧实际发布时的 (epoch, pts_ms)。音频用它裁掉前导 PCM
    /// 或补静音，保证首次起播与 seek 后都落在同一条内容时间轴上。
    video_origin: Mutex<Option<(u32, i64)>>,
    /// ASS 原样渲染的输入/输出（选中轨、事件表、字体、叠加层位图）。
    ass: Mutex<AssRenderInput>,
    /// 后台暂停用：当前 rodio 播放器的弱引用（AudioOutput 创建后登记，停掉即失效）。
    audio_player: Mutex<Option<Weak<Player>>>,
    /// 应用切后台时这个播放器正在播（或预滚等首帧）：置 true，回到前台由
    /// `FFmpegPlayer::take_background_paused()` 取走，把会话状态一起落到暂停。
    background_paused: AtomicBool,
}

impl Shared {
    fn new() -> Self {
        Self {
            clock: Mutex::new(Clock::new()),
            frame: Mutex::new(FrameSlot { frame: None }),
            hdr_frame: Mutex::new(None),
            hdr_info: Mutex::new(None),
            hdr_published: AtomicBool::new(false),
            events: Mutex::new(Vec::new()),
            audio: Arc::new(AudioQueue::new()),
            duration_ms: AtomicI64::new(0),
            read_ahead_ms: AtomicI64::new(0),
            ended: AtomicBool::new(false),
            preroll: AtomicBool::new(false),
            first_frame: AtomicBool::new(false),
            looping: AtomicBool::new(false),
            output_size: Mutex::new(None),
            cues: Mutex::new(Vec::new()),
            tracks: Mutex::new(None),
            sample_rate: std::sync::atomic::AtomicU32::new(48_000),
            video_pts_ms: AtomicI64::new(0),
            video_eos_done: AtomicBool::new(false),
            surface_mode: AtomicBool::new(false),
            video_unavailable: AtomicBool::new(false),
            abort: AtomicBool::new(false),
            video_epoch: AtomicU32::new(0),
            published_epoch: AtomicU32::new(0),
            presented_epoch: AtomicU32::new(u32::MAX),
            surface_serial: std::sync::atomic::AtomicU64::new(0),
            video_origin: Mutex::new(None),
            ass: Mutex::new(AssRenderInput::new()),
            audio_player: Mutex::new(None),
            background_paused: AtomicBool::new(false),
        }
    }

    fn push_event(&self, event: PlayerEvent) {
        lock_mutex(&self.events).push(event);
    }

    fn position_ms(&self) -> i64 {
        lock_mutex(&self.clock).position_ms()
    }

    fn clock_playing(&self) -> bool {
        lock_mutex(&self.clock).playing
    }

    fn note_video_origin(&self, epoch: u32, pts_ms: i64) {
        let mut origin = lock_mutex(&self.video_origin);
        if origin.map_or(true, |(stored, _)| stored != epoch) {
            *origin = Some((epoch, pts_ms));
        }
    }

    fn clear_video_origin(&self) {
        *lock_mutex(&self.video_origin) = None;
    }

    fn video_origin(&self) -> Option<(u32, i64)> {
        *lock_mutex(&self.video_origin)
    }

    /// 登记当前音频输出：后台暂停要直接对 rodio Player 调 pause（跨线程安全）。
    fn set_audio_player(&self, player: &Arc<Player>) {
        *lock_mutex(&self.audio_player) = Some(Arc::downgrade(player));
    }

    /// 应用切到后台：原地停住共享时钟与音频输出（任何线程都可调用，只拿短锁 / 原子操作）。
    ///
    /// 返回是否真的打断了一段正在进行的播放（或预滚等首帧）；`pending_start` 等
    /// UI 线程独占字段不在这里碰，留给回前台后的 `FFmpegPlayer::pause()`。
    fn pause_for_background(&self) -> bool {
        let mut clock = lock_mutex(&self.clock);
        let was_active = clock.playing || self.preroll.load(Ordering::Relaxed);
        clock.pause();
        drop(clock);
        if was_active {
            // 预滚期间解码线程靠 preroll 标志保持解码，不清掉它切后台后仍空转解首帧。
            self.preroll.store(false, Ordering::Relaxed);
            self.background_paused.store(true, Ordering::Release);
        }
        if let Some(player) = lock_mutex(&self.audio_player)
            .as_ref()
            .and_then(Weak::upgrade)
        {
            player.pause();
        }
        was_active
    }

    /// 取走「切后台时打断了播放」的标记（回到前台后的第一帧由 UI 线程调用）。
    fn take_background_paused(&self) -> bool {
        self.background_paused.swap(false, Ordering::AcqRel)
    }

    /// Surface 直出的一帧已经交给 SurfaceTexture：记序号、刷新画面新鲜度。
    #[cfg(target_os = "android")]
    fn note_surface_frame(&self, epoch: u32) {
        // 与 CPU 帧同一口径：代次先发布（Release），再推进序列号 / 首帧标记。
        self.published_epoch.store(epoch, Ordering::Release);
        self.surface_serial.fetch_add(1, Ordering::Relaxed);
        LAST_PUBLISH_US.store(monotonic_us(), Ordering::Relaxed);
        self.first_frame.store(true, Ordering::Relaxed);
    }

    /// 发布一帧 CPU 画面。`epoch` 是解封装时打上的视频代次：seek / 装载之后旧代次的
    /// 帧一律丢弃，屏幕和 `published_epoch` 只认当前代次（松手等帧就是靠它判定目标帧到了）。
    fn publish_frame(&self, image: Arc<ColorImage>, epoch: u32) -> bool {
        if epoch != self.video_epoch.load(Ordering::Relaxed) {
            return false;
        }
        LAST_PUBLISH_US.store(monotonic_us(), Ordering::Relaxed);
        lock_mutex(&self.frame).frame = Some(VideoFrame {
            image,
            // TODO：复用像素缓冲，原地覆写省掉每帧分配。
            buffer_reused: false,
        });
        // 帧已经放进槽里之后再更新代次（Release）：UI 看到代次匹配就能安全取到这一帧。
        self.published_epoch.store(epoch, Ordering::Release);
        self.first_frame.store(true, Ordering::Relaxed);
        true
    }

    /// 发布一帧桌面 HDR 源信号（16-bit 源编码 R′G′B′）。与 `publish_frame` 同一代次 /
    /// 首帧口径；SDR 帧槽不经过这里。
    fn publish_hdr_frame(&self, frame: Arc<HdrFrame>, epoch: u32) -> bool {
        if epoch != self.video_epoch.load(Ordering::Relaxed) {
            return false;
        }
        LAST_PUBLISH_US.store(monotonic_us(), Ordering::Relaxed);
        *lock_mutex(&self.hdr_frame) = Some(frame);
        let published = HDR_PUBLISHED_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
        if std::env::var_os("TD_MEDIA_PERF").is_some() && published % 60 == 0 {
            eprintln!(
                "[hdr-perf] publish n={published} lag_drops={} overwrite_pub={} overwrite_drop={}",
                HDR_LAG_DROPS.load(Ordering::Relaxed),
                HDR_OVERWRITE_PUBLISHED.load(Ordering::Relaxed),
                HDR_OVERWRITE_DROPPED.load(Ordering::Relaxed),
            );
        }
        self.hdr_published.store(true, Ordering::Release);
        self.published_epoch.store(epoch, Ordering::Release);
        self.first_frame.store(true, Ordering::Relaxed);
        true
    }

    /// 按帧种类发布：SDR 进 egui 纹理帧槽，HDR 进 wgpu 帧槽。
    fn publish_decoded(&self, frame: DecodedFrame, epoch: u32) -> bool {
        match frame {
            DecodedFrame::Sdr(image) => self.publish_frame(image, epoch),
            DecodedFrame::Hdr(frame) => self.publish_hdr_frame(frame, epoch),
        }
    }
}

/// ASS 原样渲染线程：只把「当前激活事件」交给平台 ASS 渲染器（Windows 与 Linux / macOS
/// 都是 avfilter 内置 libass；安卓直调独立 libass.so）做 CPU 光栅化，结果（预乘 RGBA，
/// 整帧）写回 `Shared.ass.overlay`，UI 取走后作为纹理盖在视频矩形上。
///
/// 缓存策略（1080p 一次渲染约 0.1s，不能每帧做）：
/// - 静态事件（没有 \fade/\move/\t/\k 等动画标签）按「激活事件集合」只渲染一次，
///   视频帧继续播放时复用同一张纹理；
/// - 带动画标签的事件按 `ASS_ANIM_FRAME_MS` 节流重绘；暂停时位置/事件没变就跳过；
/// - 没有激活事件 / 非 ASS 轨 / 关闭字幕时发一次 `image = None` 让查看器撤掉叠加层。
fn ass_render_loop(shared: Arc<Shared>) {
    let mut renderer: Option<AssRenderer> = None;
    // (fonts_epoch, selected, render_size, play_res)；变化时重建渲染器与字体库。
    let mut built_key: Option<(u64, i32, (u32, u32), (u32, u32))> = None;
    let mut last_static_key: Option<Vec<(i64, i64, String)>> = None;
    let mut last_anim: Option<(Vec<(i64, i64, String)>, i64, Instant)> = None;
    let mut last_revision = u64::MAX;
    let mut had_overlay = false;
    let mut last_error: Option<String> = None;
    // 预渲染的下一帧：静态对白在上一句还显示时就渲染好，切到下一句时直接发布。
    let mut prepared: Option<PreparedAssOverlay> = None;
    let mut prefetch_failed: Option<(i64, Vec<(i64, i64, String)>)> = None;

    loop {
        if shared.abort.load(Ordering::SeqCst) {
            break;
        }
        let now_ms = shared.position_ms().max(0);
        let snapshot = {
            let ass = lock_mutex(&shared.ass);
            let selected = ass.selected;
            let header = if selected >= 0 {
                ass.headers
                    .get(selected as usize)
                    .and_then(|header| header.clone())
            } else {
                None
            };
            let enabled = header.is_some() && ass.render_size.is_some();
            let (active, next_ms, next_active) = if enabled {
                let active = ass_events_at(&ass.events, now_ms);
                let active_key = ass_event_key(&active);
                let prefetch = next_ass_prefetch(&ass.events, now_ms, &active_key);
                let (next_ms, next_active) = prefetch
                    .map(|(at, events)| (Some(at), events))
                    .unwrap_or((None, Vec::new()));
                (active, next_ms, next_active)
            } else {
                (Vec::new(), None, Vec::new())
            };
            (
                selected,
                header,
                ass.render_size,
                ass.fonts_epoch,
                ass.revision,
                active,
                next_ms,
                next_active,
            )
        };
        let (selected, header, render_size, fonts_epoch, revision, active, next_ms, next_active) =
            snapshot;
        if revision != last_revision {
            last_revision = revision;
            last_static_key = None;
            last_anim = None;
            prepared = None;
            prefetch_failed = None;
        }
        let (Some(header), Some(size)) = (header, render_size) else {
            prepared = None;
            prefetch_failed = None;
            last_static_key = None;
            last_anim = None;
            if had_overlay {
                let mut ass = lock_mutex(&shared.ass);
                clear_ass_overlay(&mut ass);
                had_overlay = false;
            }
            thread::sleep(ASS_IDLE_POLL);
            continue;
        };
        if active.is_empty() && next_active.is_empty() {
            prepared = None;
            prefetch_failed = None;
            last_static_key = None;
            last_anim = None;
            if had_overlay {
                let mut ass = lock_mutex(&shared.ass);
                clear_ass_overlay(&mut ass);
                had_overlay = false;
            }
            thread::sleep(ASS_IDLE_POLL);
            continue;
        }
        let play_res = parse_ass_resolution(&header);
        let wanted = (fonts_epoch, selected, size, play_res);
        if built_key.as_ref() != Some(&wanted) {
            let fonts = lock_mutex(&shared.ass).fonts.clone();
            match AssRenderer::new(size.0, size.1, play_res, &fonts) {
                Ok(created) => {
                    renderer = Some(created);
                    built_key = Some(wanted);
                    last_static_key = None;
                    last_anim = None;
                    prepared = None;
                    prefetch_failed = None;
                    last_error = None;
                    if std::env::var_os("TD_TRACE").is_some() {
                        eprintln!(
                            "[ffmpeg] ASS 渲染后端：{}",
                            if cfg!(any(windows, target_os = "linux", target_os = "macos")) {
                                "libass(avfilter)"
                            } else if cfg!(target_os = "android") {
                                "libass"
                            } else {
                                "unsupported"
                            }
                        );
                    }
                }
                Err(error) => {
                    renderer = None;
                    built_key = Some(wanted);
                    prepared = None;
                    prefetch_failed = None;
                    last_static_key = None;
                    last_anim = None;
                    if last_error.as_deref() != Some(error.as_str()) {
                        eprintln!("[ffmpeg] ASS 渲染器初始化失败：{error}");
                        last_error = Some(error);
                    }
                    if had_overlay {
                        let mut ass = lock_mutex(&shared.ass);
                        clear_ass_overlay(&mut ass);
                        had_overlay = false;
                    }
                    thread::sleep(ASS_IDLE_POLL);
                    continue;
                }
            }
        }
        let Some(renderer) = renderer.as_mut() else {
            prepared = None;
            thread::sleep(ASS_IDLE_POLL);
            continue;
        };
        let active_key = ass_event_key(&active);
        let active_animated = ass_events_animated(&active, now_ms);

        // 预渲染结果已经到点且事件组完全一致：直接发布，不再现场渲染。
        // 但如果时钟一次跳过了淡入/淡出阶段，缓存帧已经过期，宁可现场渲染当前状态。
        if prepared.as_ref().is_some_and(|entry| {
            entry.target_ms <= now_ms
                && (entry.key != active_key
                    || (entry.static_frame && active_animated)
                    || (!entry.static_frame
                        && (!active_animated
                            || now_ms.saturating_sub(entry.target_ms) > ASS_ANIM_FRAME_MS as i64)))
        }) {
            prepared = None;
        }
        let prepared_ready = prepared.as_ref().is_some_and(|entry| {
            entry.target_ms <= now_ms
                && entry.key == active_key
                && ((entry.static_frame && !active_animated)
                    || (!entry.static_frame
                        && active_animated
                        && now_ms.saturating_sub(entry.target_ms) <= ASS_ANIM_FRAME_MS as i64))
        });
        if prepared_ready {
            if let Some(entry) = prepared.take() {
                if std::env::var_os("TD_TRACE").is_some() {
                    eprintln!(
                        "[ffmpeg] ASS 预渲染命中 target={}ms now={now_ms}ms events={}",
                        entry.target_ms,
                        active.len()
                    );
                }
                let published = {
                    let mut ass = lock_mutex(&shared.ass);
                    if ass.revision != revision || ass.selected != selected {
                        false
                    } else {
                        ass.overlay = Some(entry.image);
                        ass.overlay_serial = ass.overlay_serial.wrapping_add(1);
                        true
                    }
                };
                if published {
                    had_overlay = true;
                    last_error = None;
                    if active_animated {
                        last_anim = Some((active_key, now_ms, Instant::now()));
                        last_static_key = None;
                    } else {
                        last_static_key = Some(active_key);
                        last_anim = None;
                    }
                } else {
                    last_static_key = None;
                    last_anim = None;
                }
                thread::sleep(ASS_IDLE_POLL);
                continue;
            }
        }

        if active.is_empty() {
            if had_overlay {
                let mut ass = lock_mutex(&shared.ass);
                clear_ass_overlay(&mut ass);
                had_overlay = false;
            }
            last_static_key = None;
            last_anim = None;
            if !next_active.is_empty() {
                if let Some(target_ms) = next_ms {
                    if let Some(error) = prepare_next_ass_overlay(
                        renderer,
                        &header,
                        &next_active,
                        target_ms,
                        &mut prepared,
                        &mut prefetch_failed,
                    ) {
                        if last_error.as_deref() != Some(error.as_str()) {
                            eprintln!("[ffmpeg] ASS 预渲染失败：{error}");
                            last_error = Some(error);
                        }
                    }
                }
            }
            thread::sleep(ASS_IDLE_POLL);
            continue;
        }

        if active_animated {
            if let Some((last_key, last_now, at)) = &last_anim {
                if *last_key == active_key && *last_now == now_ms {
                    thread::sleep(ASS_IDLE_POLL);
                    continue;
                }
                if at.elapsed() < Duration::from_millis(ASS_ANIM_FRAME_MS) {
                    thread::sleep(ASS_IDLE_POLL);
                    continue;
                }
            }
        } else if last_static_key.as_ref() == Some(&active_key) {
            // 当前静态字幕已经显示；趁这段空闲预渲染下一组激活事件。
            if !next_active.is_empty() {
                if let Some(target_ms) = next_ms {
                    let next_key = ass_event_key(&next_active);
                    if next_key != active_key {
                        if let Some(error) = prepare_next_ass_overlay(
                            renderer,
                            &header,
                            &next_active,
                            target_ms,
                            &mut prepared,
                            &mut prefetch_failed,
                        ) {
                            if last_error.as_deref() != Some(error.as_str()) {
                                eprintln!("[ffmpeg] ASS 预渲染失败：{error}");
                                last_error = Some(error);
                            }
                        }
                    }
                }
            } else {
                prepared = None;
            }
            thread::sleep(ASS_IDLE_POLL);
            continue;
        }

        // 当前帧不在预渲染缓存里：现场渲染。渲染期间旧叠加层继续显示，
        // 不会先 clear 再慢慢画；下一轮再预渲染下一组事件。
        match render_ass_overlay_frame(renderer, &header, &active, now_ms) {
            Ok(image) => {
                let published = {
                    let mut ass = lock_mutex(&shared.ass);
                    // 渲染期间输入被清空/换轨/seek：结果作废，下一轮按新输入重来。
                    if ass.revision != revision || ass.selected != selected {
                        false
                    } else {
                        ass.overlay = Some(image);
                        ass.overlay_serial = ass.overlay_serial.wrapping_add(1);
                        true
                    }
                };
                if published {
                    had_overlay = true;
                    last_error = None;
                    if active_animated {
                        last_anim = Some((active_key, now_ms, Instant::now()));
                        last_static_key = None;
                    } else {
                        last_static_key = Some(active_key);
                        last_anim = None;
                    }
                } else {
                    last_static_key = None;
                    last_anim = None;
                }
            }
            Err(error) => {
                if last_error.as_deref() != Some(error.as_str()) {
                    eprintln!("[ffmpeg] ASS 字幕渲染失败：{error}");
                    last_error = Some(error);
                }
                // 记下这一组事件已尝试过，别每 15ms 重试刷屏；事件/时间变了再试。
                if active_animated {
                    last_anim = Some((active_key, now_ms, Instant::now()));
                } else {
                    last_static_key = Some(active_key);
                }
            }
        }
        thread::sleep(ASS_IDLE_POLL);
    }
}
/// 互斥锁取值：中毒时取回内部数据继续用（播放器状态不需要因为一次 panic 整体失效）。
///
/// 这是 H12 允许的「锁 poisoning」例外，不写 unwrap()。
fn lock_mutex<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// 进程内还活着的 FFmpeg 播放器（弱引用）：应用切后台时逐个停住。
static LIVE_PLAYERS: Mutex<Vec<Weak<Shared>>> = Mutex::new(Vec::new());

/// 新建播放器时登记；已销毁的弱引用顺手清掉，列表不会随开关视频无限增长。
fn register_live_player(shared: &Arc<Shared>) {
    let mut live = lock_mutex(&LIVE_PLAYERS);
    live.retain(|weak| weak.strong_count() > 0);
    live.push(Arc::downgrade(shared));
}

/// 应用切到后台（Android Activity 停止，由 Java 主线程的 JNI 回调调用）：
/// 把进程里所有存活的 FFmpeg 播放器原地暂停——共享时钟停走、rodio 输出静音、
/// 预滚停止；解码线程看到时钟不再前进后阻塞等命令，不再后台解码出声。
///
/// 只动 `Shared` 里的线程安全控制柄；UI 线程独占的 `FFmpegPlayer` / `MediaSession`
/// 字段留给回到前台后的 `take_resumed()` 路径（见 `src/app_lifecycle.rs`）。
pub fn pause_for_background() {
    let live: Vec<Weak<Shared>> = lock_mutex(&LIVE_PLAYERS).clone();
    for weak in live {
        if let Some(shared) = weak.upgrade() {
            shared.pause_for_background();
        }
    }
}

/// 音频源内部队列的初始容量。
const AUDIO_SOURCE_LOOKAHEAD_FRAMES: usize = 6_144;
/// 音频样本队列：解码线程 try_push，AudioSource 按帧成批取走。
///
/// 空队列不阻塞音频线程，直接补静音（见 AudioSource）。片尾只标记结束而保留已排队的
/// PCM 供尾部 flush；卸载时 `close` 丢弃缓存并保持静音，等待下一次 reset 复用音源。
struct AudioQueue {
    samples: Mutex<VecDeque<f32>>,
    wake: Condvar,
    ring: Mutex<Weak<AudioRing>>,
    closed: AtomicBool,
    sample_rate: AtomicU32,
    /// 当前播放倍速（f64 位模式）；AudioSource 在音频线程无锁读取。
    playback_rate: AtomicU64,
    /// clear / reset / close 时递增，让 AudioSource 丢掉旧位置的缓存与游标。
    generation: AtomicU64,
    /// 当前 generation 首个实际保留音频样本的有效 PTS（微秒）；MIN = 尚未写入。
    first_pts_us: AtomicI64,
    /// 本 generation 是否等待视频首帧 PTS 作为播放时间原点；切音轨 / 纯音频为 false。
    anchor_to_video: AtomicBool,
    /// 最近一次音频队列变化：生产者线程据此醒来而不用空转。
    changed: AtomicU64,
    capacity: usize,
}

struct AudioBatch {
    generation: u64,
    skipped_frames: u64,
    added_frames: usize,
    closed: bool,
}

impl AudioQueue {
    fn new() -> Self {
        Self {
            samples: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
            ring: Mutex::new(Weak::new()),
            closed: AtomicBool::new(false),
            sample_rate: AtomicU32::new(48_000),
            playback_rate: AtomicU64::new(1.0_f64.to_bits()),
            generation: AtomicU64::new(0),
            first_pts_us: AtomicI64::new(i64::MIN),
            anchor_to_video: AtomicBool::new(false),
            changed: AtomicU64::new(0),
            capacity: AUDIO_QUEUE_SECONDS as usize * 48_000 * 2,
        }
    }

    fn set_sample_rate(&self, rate: u32) {
        if rate > 0 {
            self.sample_rate.store(rate, Ordering::Relaxed);
        }
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate.load(Ordering::Relaxed).max(8_000)
    }

    fn set_playback_rate(&self, rate: f64) {
        let rate = if rate.is_finite() {
            rate.clamp(MIN_PLAYBACK_RATE, MAX_PLAYBACK_RATE)
        } else {
            1.0
        };
        let bits = rate.to_bits();
        if self.playback_rate.load(Ordering::Acquire) != bits {
            self.playback_rate.store(bits, Ordering::Release);
            self.changed.fetch_add(1, Ordering::Release);
            self.wake.notify_all();
            if let Some(ring) = self.attached_ring() {
                ring.set_rate(rate);
            }
        }
    }

    fn playback_rate(&self) -> f64 {
        let rate = f64::from_bits(self.playback_rate.load(Ordering::Acquire));
        if rate.is_finite() {
            rate.clamp(MIN_PLAYBACK_RATE, MAX_PLAYBACK_RATE)
        } else {
            1.0
        }
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn attach_ring(&self, ring: &Arc<AudioRing>) {
        *lock_mutex(&self.ring) = Arc::downgrade(ring);
    }

    fn attached_ring(&self) -> Option<Arc<AudioRing>> {
        lock_mutex(&self.ring).upgrade()
    }

    fn sync_ring_generation(&self) {
        if let Some(ring) = self.attached_ring() {
            ring.clear_for_generation(self.generation());
        }
    }

    /// 新会话接管：清掉旧会话残留并解除 close；由解码线程收到 Attach 时调用，
    /// 确保不会误删新会话刚解出的开头 PCM。
    fn reset_with_anchor(&self, anchor_to_video: bool) {
        let mut samples = lock_mutex(&self.samples);
        samples.clear();
        self.closed.store(false, Ordering::Release);
        self.first_pts_us.store(i64::MIN, Ordering::Release);
        self.anchor_to_video
            .store(anchor_to_video, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.changed.fetch_add(1, Ordering::Release);
        drop(samples);
        self.sync_ring_generation();
        self.wake.notify_all();
    }

    /// 写入样本，返回实际写入的个数（队列满时可能少写，调用方下一轮续写）。
    fn try_push(&self, samples: &[f32], first_pts_us: Option<i64>) -> usize {
        if samples.is_empty() {
            return 0;
        }
        let mut queue = lock_mutex(&self.samples);
        if self.closed.load(Ordering::Acquire) {
            return 0;
        }
        let room = self.capacity.saturating_sub(queue.len());
        let written = room.min(samples.len());
        queue.extend(samples[..written].iter().copied());
        if written > 0 {
            if let Some(pts_us) = first_pts_us {
                let _ = self.first_pts_us.compare_exchange(
                    i64::MIN,
                    pts_us,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                );
            }
        }
        drop(queue);
        self.changed.fetch_add(1, Ordering::Release);
        self.wake.notify_all();
        written
    }

    fn first_pts_us(&self) -> Option<i64> {
        let value = self.first_pts_us.load(Ordering::Acquire);
        (value != i64::MIN).then_some(value)
    }

    fn anchor_to_video(&self) -> bool {
        self.anchor_to_video.load(Ordering::Acquire)
    }

    /// 一次锁内跳过过时的旧帧，再把队列里全部立体声帧直接追加到 `output`。
    ///
    /// generation 与调用方不一致时不消费队列，交由 AudioSource 重置后重新取。
    fn take_frames(
        &self,
        expected_generation: u64,
        skip_frames: u64,
        max_frames: usize,
        output: &mut VecDeque<[f32; 2]>,
    ) -> AudioBatch {
        let mut samples = lock_mutex(&self.samples);
        let generation = self.generation.load(Ordering::Acquire);
        let closed = self.closed.load(Ordering::Acquire);
        if generation != expected_generation {
            return AudioBatch {
                generation,
                skipped_frames: 0,
                added_frames: 0,
                closed,
            };
        }
        let available_frames = samples.len() / 2;
        let skipped_frames = usize::try_from(skip_frames)
            .unwrap_or(usize::MAX)
            .min(available_frames);
        if skipped_frames > 0 {
            samples.drain(..skipped_frames * 2);
        }
        let take_frames = max_frames.min(samples.len() / 2);
        let mut added_frames = 0;
        for _ in 0..take_frames {
            let Some(left) = samples.pop_front() else {
                break;
            };
            let Some(right) = samples.pop_front() else {
                samples.push_front(left);
                break;
            };
            output.push_back([left, right]);
            added_frames += 1;
        }
        AudioBatch {
            generation,
            skipped_frames: skipped_frames as u64,
            added_frames,
            closed,
        }
    }

    /// 丢掉已排队的样本并开启新 generation（seek / 切轨 / 降级重启）。
    fn clear_with_anchor(&self, anchor_to_video: bool) {
        let mut samples = lock_mutex(&self.samples);
        samples.clear();
        self.closed.store(false, Ordering::Release);
        self.first_pts_us.store(i64::MIN, Ordering::Release);
        self.anchor_to_video
            .store(anchor_to_video, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.changed.fetch_add(1, Ordering::Release);
        drop(samples);
        self.sync_ring_generation();
        self.wake.notify_all();
    }

    /// 当前会话到达片尾：只标记「不会再有新样本」，不清空已排队的 PCM，也不推进
    /// generation，让 AudioSource / atempo 能把尾部缓冲完整播放出来。
    fn finish(&self) {
        self.closed.store(true, Ordering::Release);
        self.changed.fetch_add(1, Ordering::Release);
        self.wake.notify_all();
    }

    /// Seek 生效前就推进代次：UI 从 Ended 重播时先重启音频流，不能等解码线程处理
    /// 异步 Seek。解码线程稍后的 `clear_with_anchor` 会再推进一次，音源看到任一
    /// 新代次都会清掉旧 PCM、EOS 与 atempo 状态。
    fn begin_seek(&self, anchor_to_video: bool) {
        let mut samples = lock_mutex(&self.samples);
        samples.clear();
        self.closed.store(false, Ordering::Release);
        self.first_pts_us.store(i64::MIN, Ordering::Release);
        self.anchor_to_video
            .store(anchor_to_video, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.changed.fetch_add(1, Ordering::Release);
        drop(samples);
        self.sync_ring_generation();
        self.wake.notify_all();
    }

    /// 片尾 / 循环重启：生成新代次并解除结束标记。
    fn restart(&self, anchor_to_video: bool) {
        self.reset_with_anchor(anchor_to_video);
    }

    fn close(&self) {
        let mut samples = lock_mutex(&self.samples);
        samples.clear();
        self.closed.store(true, Ordering::Release);
        self.first_pts_us.store(i64::MIN, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.changed.fetch_add(1, Ordering::Release);
        drop(samples);
        self.sync_ring_generation();
        self.wake.notify_all();
    }

    fn changed_at(&self) -> u64 {
        self.changed.load(Ordering::Acquire)
    }

    fn wake_wait(&self, since: u64, timeout: Duration) {
        let guard = lock_mutex(&self.samples);
        if self.changed_at() == since {
            let _ = self.wake.wait_timeout(guard, timeout);
        }
    }
}

/// 解码线程 → rodio 的桥：把 PCM 队列包成一个 rodio::Source。
///
/// 声道数锁定 2（解码线程已按标准矩阵下混，见 downmix_stereo）；采样率在打开时固定
/// （rodio 的音源声明后不能变）。1× 原样透传，非 1× 由 `atempo` 在音频线程做保调
/// 时间伸缩。
///
/// 不能直接依赖 `Player::set_speed`：rodio mixer 的 `UniformSourceIterator` 在添加音源时
/// 就固定了输入采样率，当前音源不报告 span 边界时，之后改播放器倍速不会改变实际消费率。
struct AudioSource {
    queue: Arc<AudioQueue>,
    shared: Weak<Shared>,
    sample_rate: SampleRate,
    generation: u64,
    /// 从 `buffer_start` 开始的连续源帧。
    frames: VecDeque<[f32; 2]>,
    /// `frames.front()` 对应的源帧下标；帧被取出或跳过时前移。
    buffer_start: u64,
    closed: bool,
    /// 当前 generation 从视频首帧 / 当前时钟起算已经取走的源帧数。
    source_cursor: f64,
    /// 已在对齐起点之前消耗掉的输出帧数（用于延后音频起点直到源游标归零）。
    audio_lead_frames: u64,
    /// 当前 generation 是否已完成音频起点对齐。
    aligned: bool,
    /// 倍率上限到 2× 的保调时间伸缩器；1× 旁路。
    stretcher: TempoStretcher,
    target_rate: f64,
}

impl AudioSource {
    fn new(queue: Arc<AudioQueue>, sample_rate: SampleRate, shared: Weak<Shared>) -> Self {
        let generation = queue.generation();
        let closed = queue.is_closed();
        Self {
            queue,
            shared,
            sample_rate,
            generation,
            frames: VecDeque::with_capacity(AUDIO_SOURCE_LOOKAHEAD_FRAMES),
            buffer_start: 0,
            closed,
            source_cursor: 0.0,
            audio_lead_frames: 0,
            aligned: false,
            stretcher: TempoStretcher::new(sample_rate.get() as u32),
            target_rate: 1.0,
        }
    }

    fn reset_stream(&mut self, generation: u64, closed: bool) {
        self.generation = generation;
        self.frames.clear();
        self.buffer_start = 0;
        self.closed = closed;
        self.source_cursor = 0.0;
        self.audio_lead_frames = 0;
        self.aligned = false;
        self.stretcher.reset();
    }

    fn ensure_generation(&mut self) -> bool {
        let generation = self.queue.generation();
        if generation != self.generation {
            self.reset_stream(generation, self.queue.is_closed());
            true
        } else {
            false
        }
    }

    fn discard_before(&mut self, index: u64) {
        while self.buffer_start < index {
            if self.frames.pop_front().is_none() {
                break;
            }
            self.buffer_start = self.buffer_start.saturating_add(1);
        }
    }

    /// 从队列补一批帧；返回实际新增的帧数。generation 变化时清空整条流并返回 0。
    fn fetch_frames(&mut self, skip_frames: u64) -> usize {
        let want = AUDIO_SOURCE_LOOKAHEAD_FRAMES.saturating_sub(self.frames.len());
        if want == 0 {
            return 0;
        }
        let batch = self
            .queue
            .take_frames(self.generation, skip_frames, want, &mut self.frames);
        if batch.generation != self.generation {
            self.reset_stream(batch.generation, batch.closed);
            return 0;
        }
        self.closed = batch.closed;
        self.buffer_start = self.buffer_start.saturating_add(batch.skipped_frames);
        batch.added_frames
    }

    /// 取下一帧已按视频首帧对齐的源 PCM；尚未对齐或欠载时返回 None。
    fn next_source_frame(&mut self) -> Option<[f32; 2]> {
        for _ in 0..4 {
            if self.queue.generation() != self.generation {
                self.reset_stream(self.queue.generation(), self.queue.is_closed());
                continue;
            }

            let need_index = self.source_cursor.max(0.0);
            let integer = need_index.floor() as u64;
            let fraction = need_index - integer as f64;
            self.discard_before(integer);

            let target_end = integer.saturating_add(if fraction > 1e-9 { 2 } else { 1 });
            while !self.closed
                && self.buffer_start.saturating_add(self.frames.len() as u64) < target_end
            {
                let skip = if self.frames.is_empty() && self.buffer_start < integer {
                    integer - self.buffer_start
                } else {
                    0
                };
                let added = self.fetch_frames(skip);
                if self.queue.generation() != self.generation {
                    break;
                }
                if added == 0 {
                    break;
                }
            }

            if self.queue.generation() != self.generation {
                continue;
            }
            if self.buffer_start == integer {
                if let Some(current) = self.frames.front().copied() {
                    let sample = if fraction > 1e-9 {
                        if let Some(next) = self.frames.get(1).copied() {
                            let fraction = fraction as f32;
                            [
                                current[0] + (next[0] - current[0]) * fraction,
                                current[1] + (next[1] - current[1]) * fraction,
                            ]
                        } else if self.closed {
                            let tail = (1.0 - fraction) as f32;
                            [current[0] * tail, current[1] * tail]
                        } else {
                            return None;
                        }
                    } else {
                        current
                    };
                    self.frames.pop_front();
                    self.buffer_start = self.buffer_start.saturating_add(1);
                    self.source_cursor += 1.0;
                    return Some(sample);
                }
            }
            if self.closed {
                return None;
            }
            return None;
        }
        None
    }

    fn anchor_cursor(&self) -> Option<f64> {
        let base_pts_us = self.queue.first_pts_us()?;
        let origin_us = if self.queue.anchor_to_video() {
            let shared = self.shared.upgrade()?;
            let current_epoch = shared.video_epoch.load(Ordering::Acquire);
            let (origin_epoch, pts_ms) = shared.video_origin()?;
            if origin_epoch != current_epoch {
                return None;
            }
            pts_ms.saturating_mul(1_000)
        } else {
            // 纯音频没有视频首帧：以音频内容自身起点为时间轴原点。
            0
        };
        Some(
            origin_us.saturating_sub(base_pts_us) as f64 * self.sample_rate.get() as f64
                / 1_000_000.0,
        )
    }

    fn next_stereo_frame(&mut self) -> Option<[f32; 2]> {
        self.ensure_generation();
        let target_rate = self.queue.playback_rate();
        if !self.aligned {
            let Some(cursor) = self.anchor_cursor() else {
                return None;
            };
            self.source_cursor = cursor;
            self.aligned = true;
            if cursor < -1e-9 {
                self.audio_lead_frames = ((-cursor).ceil().max(0.0) / target_rate).ceil() as u64;
                self.source_cursor = 0.0;
            }
        }

        let lead = self.audio_lead_frames;
        if (target_rate - 1.0).abs() <= 1e-9 {
            self.stretcher.set_tempo(target_rate);
            if lead > 0 {
                self.audio_lead_frames -= 1;
                return Some([0.0, 0.0]);
            }
            if let Some(frame) = self.stretcher.pop_input() {
                return Some(frame);
            }
            let generation = self.generation;
            let next = self.next_source_frame();
            if self.generation != generation {
                return None;
            }
            return next;
        }

        self.stretcher.set_tempo(target_rate);
        let closed = self.closed;
        let mut output: Option<[f32; 2]> = None;
        let input_water = self.sample_rate.get() as usize / 24 * 2;
        let target_input = input_water.max(TempoStretcher::INPUT_CHUNK_FRAMES * 2);
        while lead == 0
            && self.stretcher.input_len() < target_input
            && self.stretcher.output_len() < TempoStretcher::OUTPUT_LOW_WATER
        {
            let generation = self.generation;
            let Some(frame) = self.next_source_frame() else {
                break;
            };
            if self.generation != generation {
                break;
            }
            self.stretcher.push_input(frame);
        }
        if lead == 0 {
            self.stretcher
                .next_frame(closed, lead, &mut |frame| output = Some(frame));
        }
        if lead > 0 {
            self.audio_lead_frames = self.audio_lead_frames.saturating_sub(1);
            return Some([0.0, 0.0]);
        }
        output
    }

    fn fill_batch(&mut self, limit: usize) -> Vec<[f32; 2]> {
        let mut batch = Vec::with_capacity(limit);
        while batch.len() < limit {
            let Some(frame) = self.next_stereo_frame() else {
                break;
            };
            batch.push(frame);
        }
        batch
    }
}

/// 独立生产线程与 rodio 音源之间的有界预缓冲。
struct AudioRing {
    frames: Mutex<VecDeque<[f32; 2]>>,
    changing: Condvar,
    generation: AtomicU64,
    epoch: AtomicU64,
    playback_rate: AtomicU64,
    running: AtomicBool,
}

const AUDIO_RING_LOW_WATER: usize = 2_048;
const AUDIO_RING_HIGH_WATER: usize = 8_192;

impl AudioRing {
    fn new(generation: u64) -> Self {
        Self {
            frames: Mutex::new(VecDeque::with_capacity(AUDIO_RING_HIGH_WATER)),
            changing: Condvar::new(),
            generation: AtomicU64::new(generation),
            epoch: AtomicU64::new(0),
            playback_rate: AtomicU64::new(1.0_f64.to_bits()),
            running: AtomicBool::new(true),
        }
    }

    fn len(&self) -> usize {
        lock_mutex(&self.frames).len()
    }

    fn append(&self, generation: u64, rate: f64, batch: &[[f32; 2]]) {
        let mut frames = lock_mutex(&self.frames);
        if self.generation.load(Ordering::Acquire) != generation
            || f64::from_bits(self.playback_rate.load(Ordering::Acquire)) != rate
        {
            return;
        }
        frames.extend(batch.iter().copied());
        if frames.len() > AUDIO_RING_HIGH_WATER {
            let excess = frames.len() - AUDIO_RING_HIGH_WATER;
            frames.drain(..excess);
        }
    }

    fn clear_for_generation(&self, generation: u64) {
        let mut frames = lock_mutex(&self.frames);
        frames.clear();
        self.generation.store(generation, Ordering::Release);
        self.epoch.fetch_add(1, Ordering::AcqRel);
        self.changing.notify_all();
    }

    fn rate_epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    fn set_rate(&self, rate: f64) {
        let bits = rate.to_bits();
        if self.playback_rate.load(Ordering::Acquire) != bits {
            let mut frames = lock_mutex(&self.frames);
            frames.clear();
            self.epoch.fetch_add(1, Ordering::AcqRel);
            self.playback_rate.store(bits, Ordering::Release);
            self.changing.notify_all();
        }
    }

    fn take_prepared(&self, expected_epoch: u64) -> Vec<[f32; 2]> {
        let mut frames = lock_mutex(&self.frames);
        if self.epoch.load(Ordering::Acquire) != expected_epoch {
            frames.clear();
            return Vec::new();
        }
        let mut batch = Vec::with_capacity(AUDIO_RING_LOW_WATER.min(frames.len()));
        while batch.len() < AUDIO_RING_LOW_WATER {
            let Some(frame) = frames.pop_front() else {
                break;
            };
            batch.push(frame);
        }
        if !batch.is_empty() {
            self.changing.notify_one();
        }
        batch
    }

    fn stop(&self) {
        self.running.store(false, Ordering::Release);
        self.changing.notify_all();
    }
}

/// 实时音频线程只从 `AudioRing` 弹帧；FFmpeg 对齐、WSOLA 与分配都在独立线程完成。
struct AudioSourcePlayer {
    ring: Arc<AudioRing>,
    sample_rate: SampleRate,
    pending_right: Option<f32>,
    ready: VecDeque<[f32; 2]>,
    ready_epoch: u64,
    ready_rate: u64,
}

impl Iterator for AudioSourcePlayer {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let epoch = self.ring.rate_epoch();
        let rate = self.ring.playback_rate.load(Ordering::Acquire);
        if epoch != self.ready_epoch || rate != self.ready_rate {
            self.ready.clear();
            self.pending_right = None;
            self.ready_epoch = epoch;
            self.ready_rate = rate;
        }
        if let Some(right) = self.pending_right.take() {
            return Some(right);
        }
        if self.ready.is_empty() {
            self.ready = self.ring.take_prepared(epoch).into();
        }
        let [left, right] = self.ready.pop_front().unwrap_or([0.0, 0.0]);
        self.pending_right = Some(right);
        Some(left)
    }
}

impl Source for AudioSourcePlayer {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        ChannelCount::new(2).expect("stereo is non-zero")
    }

    fn sample_rate(&self) -> SampleRate {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }

    fn try_seek(&mut self, _: Duration) -> Result<(), rodio::source::SeekError> {
        Ok(())
    }
}

struct AudioProducer {
    source: AudioSource,
    ring: Arc<AudioRing>,
}

impl AudioProducer {
    fn run(mut self) {
        let queue = Arc::clone(&self.source.queue);
        let ring = self.ring.clone();
        while ring.running.load(Ordering::Acquire) {
            let generation = queue.generation();
            if generation != self.source.generation {
                ring.clear_for_generation(generation);
                self.source.reset_stream(generation, queue.is_closed());
            }
            let rate = queue.playback_rate();
            if (rate - self.source.target_rate).abs() > 1e-9 {
                self.source.target_rate = rate;
                // 倍率刚变时先填充一小段，ring 空窗不会把前一倍率的旧输出拖到新倍率。
                let warm = self.source.sample_rate.get() as usize / 8;
                let batch = self.source.fill_batch(warm);
                ring.append(generation, rate, &batch);
                continue;
            }
            let desired = AUDIO_RING_HIGH_WATER.saturating_sub(ring.len());
            let before_rate_epoch = ring.rate_epoch();
            let batch = self.source.fill_batch(desired);
            if batch.is_empty() {
                queue.wake_wait(queue.changed_at(), Duration::from_millis(20));
                continue;
            }
            if ring.generation.load(Ordering::Acquire) == generation
                && ring.rate_epoch() == before_rate_epoch
                && queue.generation() == generation
                && queue.playback_rate() == rate
            {
                ring.append(generation, rate, &batch);
            }
        }
    }
}

/// rodio 输出设备 + 本次会话的 Player。
///
/// MixerDeviceSink 必须存活到播放结束，否则音频设备会被关掉（同
/// `ui/pages/music_player/backend.rs` 的 RodioBackend）。
struct AudioOutput {
    _device: MixerDeviceSink,
    player: Arc<Player>,
    ring: Arc<AudioRing>,
    producer: Option<JoinHandle<()>>,
}

impl AudioOutput {
    fn open(queue: Arc<AudioQueue>, shared: Arc<Shared>) -> Result<Self, String> {
        let mut device =
            DeviceSinkBuilder::open_default_sink().map_err(|error| error.to_string())?;
        device.log_on_drop(false);
        let mixer = device.mixer().clone();
        let rate =
            SampleRate::new(queue.sample_rate()).ok_or_else(|| "音频采样率无效".to_string())?;
        let ring = Arc::new(AudioRing::new(queue.generation()));
        let initial_rate = queue.playback_rate();
        ring.set_rate(initial_rate);
        queue.attach_ring(&ring);
        let producer_ring = Arc::clone(&ring);
        let mut producer_source =
            AudioSource::new(Arc::clone(&queue), rate, Arc::downgrade(&shared));
        producer_source.target_rate = initial_rate;
        let producer = thread::Builder::new()
            .name("ffmpeg-audio".to_string())
            .spawn(move || {
                AudioProducer {
                    source: producer_source,
                    ring: producer_ring,
                }
                .run()
            })
            .map_err(|error| format!("启动音频处理线程失败：{error}"))?;
        let (player, player_queue) = Player::new();
        let player = Arc::new(player);
        // 新 Player 默认立即播放；视频预滚等首帧期间必须先保持暂停，由 start_playback
        // 与播放时钟同刻放行。
        player.pause();
        // 顺序与 RodioBackend 一致：先 append 音源再接 mixer。Mixer 只在 add 那一刻读一次
        // 声道数 / 采样率，空队列接进去会拿到默认值，整段 PCM 会错位。
        player.append(AudioSourcePlayer {
            ring: Arc::clone(&ring),
            sample_rate: rate,
            pending_right: None,
            ready: VecDeque::new(),
            ready_epoch: ring.rate_epoch(),
            ready_rate: ring.playback_rate.load(Ordering::Acquire),
        });
        mixer.add(player_queue);
        shared.set_audio_player(&player);
        // 起播后若 producer 还没填满首缓冲，Player 的回调会先补零；不阻塞 UI，
        // 让 producer 自己把首块填到低水位。
        Ok(Self {
            _device: device,
            player,
            ring,
            producer: Some(producer),
        })
    }

    fn play(&self) {
        self.player.play();
    }

    fn pause(&self) {
        self.player.pause();
    }

    fn set_gain(&self, gain: f32) {
        self.player.set_volume(gain.clamp(0.0, 1.0));
    }

    fn stop(&self) {
        self.player.stop();
        self.ring.stop();
    }
}

impl Drop for AudioOutput {
    fn drop(&mut self) {
        self.ring.stop();
        if let Some(producer) = self.producer.take() {
            let _ = producer.join();
        }
    }
}

/// UI 线程 → 解码线程的命令。
enum WorkerCommand {
    /// 接管一个已经打开的容器（load 在 UI 线程同步打开，错误能直接返回给调用方）。
    Attach(Box<DecodeSession>),
    /// 定位到 ms（UI 线程已经把 clock 钉好了，这里只动 demuxer / 解码器）。
    /// `epoch` 是这次跳转的视频代次，随后的视频包 / Seek 消息都带着它。
    Seek { position_ms: i64, epoch: u32 },
    /// 硬解已降级为软解：回到当前播放位置所在关键帧重启，避免旧 GOP 已被吃掉后
    /// 软解从 P/B 帧起步永远出不了画面。epoch 不匹配时丢弃，防与 UI seek 竞态。
    RecoverVideo { epoch: u32 },
    /// 切换音轨（参数是 AVFormatContext.streams 的下标）。
    SelectAudio(usize),
    /// 切换字幕轨（参数是字幕轨的 0 基序号；-1 = 关闭）。
    SelectSubtitle(i32),
    /// 卸载当前会话（保留线程，等下一次 Attach）。
    Detach,
    /// 退出解码线程。
    Shutdown,
}

/// FFmpeg 的中断回调：返回 1 让阻塞中的 avio 读 / 打开提前以 AVERROR_EXIT 失败。
///
/// 「等数据」的流里解封装线程会一直停在 av_read_frame 的 HTTP body 读上；FFmpeg 的
/// 网络层每 100ms 轮询一次这个回调，所以置位后最坏约 100ms 就会返回，Drop 里的 join
/// 才有界（真机 ANR 的根因就是这里没有回调，栈见 docs/changes）。
///
/// # Safety
///
/// opaque 必须是 Shared::abort 的地址：所有者是 DecodeSession 的 _shared，
/// 保证容器存活期间该 AtomicBool 不会被释放。
unsafe extern "C" fn interrupt_on_abort(opaque: *mut c_void) -> c_int {
    if opaque.is_null() {
        return 0;
    }
    let abort = unsafe { &*(opaque as *const AtomicBool) };
    c_int::from(abort.load(Ordering::Relaxed))
}

/// 已打开的容器 + 音频 / 字幕解码链。
///
/// 视频链不在这里：load 打开容器后立刻把它移交给视频解码线程（VideoTask）。
/// 4K 硬解的一次收帧 + 缩放要几十毫秒，和音频共用一个线程时音频包读不及时，
/// PCM 队列被抽空就是持续的爆音（真机实测）。容器（AVFormatContext）仍然只由
/// 解封装线程碰，跨线程的只有已经复制好的编码参数与独占的 AVPacket。
///
/// 所有裸指针都只属于解封装线程（load 里临时在 UI 线程构造，随后整包 move 过去），
/// 所以显式标记 Send：这是所有权移动，不存在并发访问。
struct DecodeSession {
    format: *mut sys::AVFormatContext,
    packet: *mut sys::AVPacket,
    frame: *mut sys::AVFrame,
    audio: Option<AudioDecoder>,
    subtitle: Option<SubtitleDecoder>,
    video_stream: Option<usize>,
    /// 只在 open 里填一次；load 把它 move 给视频线程后为 None。
    video: Option<VideoTask>,
    /// 视频解码是否接上了 MediaCodec 直出（帧进 Surface，不进 CPU）。
    surface: bool,
    audio_tracks: Vec<TrackInfo>,
    subtitle_tracks: Vec<TrackInfo>,
    /// 每条字幕轨的 ASS 头（extradata 文本）；非 ASS 轨为 None。与 subtitle_tracks 同序号。
    ass_headers: Vec<Option<String>>,
    /// MKV 附件里的字体文件字节（只有字体附件；重的拷贝在装载线程做一次）。
    fonts: Vec<Vec<u8>>,
    duration_ms: i64,
    /// 中断标志的所有者：interrupt_callback 的 opaque 指向 Shared::abort，
    /// 这里持一份 Arc 保证容器存活期间该地址有效（打开线程 / 解封装线程各持一份）。
    _shared: Arc<Shared>,
}

// 安全性：DecodeSession 由 UI 线程构造后整体 move 给解封装线程，之后只被它使用；
// FFmpeg 的 AVFormatContext 不允许多线程并发访问，移动语义正好满足。
unsafe impl Send for DecodeSession {}

impl Drop for DecodeSession {
    fn drop(&mut self) {
        unsafe {
            if !self.packet.is_null() {
                sys::av_packet_free(&mut self.packet);
            }
            if !self.frame.is_null() {
                sys::av_frame_free(&mut self.frame);
            }
            if !self.format.is_null() {
                sys::avformat_close_input(&mut self.format);
            }
        }
    }
}

impl DecodeSession {
    /// 打开容器：读流信息、列轨道、给默认视频 / 音轨建解码器。字幕链等 UI 选择再建。
    fn open(
        uri: &str,
        surface: *mut std::ffi::c_void,
        shared: Arc<Shared>,
        enable_subtitles: bool,
        wgpu_hdr_requested: bool,
    ) -> Result<Self, String> {
        unsafe {
            sys::avformat_network_init();
        }
        let url = CString::new(uri).map_err(|_| "URL 含 NUL 字节".to_string())?;

        // 先分配容器再挂中断回调：让 avformat_open_input 自己分配的话，打开阶段
        // 阻塞在网络读里（等 range 服务器的字节）就无法被 Drop 打断。
        let mut format = unsafe { sys::avformat_alloc_context() };
        if format.is_null() {
            return Err("分配解封装上下文失败".to_string());
        }
        unsafe {
            (*format).interrupt_callback = sys::AVIOInterruptCB {
                callback: Some(interrupt_on_abort),
                opaque: &shared.abort as *const AtomicBool as *mut c_void,
            };
        }
        // 远端 MKV 的 underrun 与短暂断连：给足缓冲并允许自动重连（与 ffmpeg_decoder 一致）。
        let mut options: *mut sys::AVDictionary = ptr::null_mut();
        for (key, value) in [
            ("buffer_size", "8388608"),
            ("reconnect", "1"),
            ("reconnect_streamed", "1"),
            ("reconnect_delay_max", "4"),
        ] {
            if let (Ok(key), Ok(value)) = (CString::new(key), CString::new(value)) {
                unsafe {
                    sys::av_dict_set(&mut options, key.as_ptr(), value.as_ptr(), 0);
                }
            }
        }
        let opened = unsafe {
            sys::avformat_open_input(&mut format, url.as_ptr(), ptr::null_mut(), &mut options)
        };
        unsafe {
            sys::av_dict_free(&mut options);
        }
        if opened < 0 {
            return Err(format!("打开 {uri} 失败：{}", error_text(opened)));
        }
        if unsafe { sys::avformat_find_stream_info(format, ptr::null_mut()) } < 0 {
            let mut owned = format;
            unsafe { sys::avformat_close_input(&mut owned) };
            return Err(format!("读取 {uri} 的流信息失败"));
        }

        let mut video_stream = None;
        let mut audio_tracks = Vec::new();
        let mut subtitle_tracks = Vec::new();
        let mut ass_headers: Vec<Option<String>> = Vec::new();
        let mut fonts: Vec<Vec<u8>> = Vec::new();
        let count = unsafe { (*format).nb_streams } as usize;
        for index in 0..count {
            let stream = unsafe { *(*format).streams.add(index) };
            if stream.is_null() {
                continue;
            }
            let codecpar = unsafe { (*stream).codecpar };
            if codecpar.is_null() {
                continue;
            }
            let codec_type = unsafe { (*codecpar).codec_type };
            if codec_type == sys::AVMediaType::AVMEDIA_TYPE_VIDEO && video_stream.is_none() {
                // 封面图（attached_pic）不是视频：纯音频文件不该被当成视频会话。
                let is_cover = unsafe {
                    (*stream).disposition & sys::AV_DISPOSITION_ATTACHED_PIC as c_int != 0
                };
                if !is_cover {
                    video_stream = Some(index);
                }
            } else if codec_type == sys::AVMediaType::AVMEDIA_TYPE_AUDIO {
                audio_tracks.push(TrackInfo {
                    stream_index: index,
                    ordinal: audio_tracks.len(),
                    label: stream_label(stream),
                    language: metadata_value(stream, "language"),
                });
            } else if codec_type == sys::AVMediaType::AVMEDIA_TYPE_SUBTITLE {
                let codec_id = unsafe { (*codecpar).codec_id };
                ass_headers.push(if codec_id == sys::AVCodecID::AV_CODEC_ID_ASS {
                    unsafe { ass_header_from_parameters(codecpar) }
                } else {
                    None
                });
                subtitle_tracks.push(TrackInfo {
                    stream_index: index,
                    ordinal: subtitle_tracks.len(),
                    label: stream_label(stream),
                    language: metadata_value(stream, "language"),
                });
            } else if codec_type == sys::AVMediaType::AVMEDIA_TYPE_ATTACHMENT {
                // ASS 的字体附件（mkvmerge 会把字幕组内嵌字体放在 Attachments 里）。
                // 只有字体才交给字幕渲染器；其它附件（封面/文本）忽略。
                let filename = metadata_value(stream, "filename").unwrap_or_default();
                let mimetype = metadata_value(stream, "mimetype").unwrap_or_default();
                if attachment_is_font(&filename, &mimetype) {
                    let data = unsafe { (*codecpar).extradata };
                    let size = unsafe { (*codecpar).extradata_size };
                    if !data.is_null() && size > 0 {
                        fonts.push(unsafe {
                            std::slice::from_raw_parts(data as *const u8, size as usize).to_vec()
                        });
                    }
                }
            }
        }

        let duration_ms = unsafe {
            let micros = (*format).duration;
            if micros > 0 {
                micros * 1000 / 1_000_000
            } else {
                0
            }
        };

        let packet = unsafe { sys::av_packet_alloc() };
        if packet.is_null() {
            let mut owned = format;
            unsafe { sys::avformat_close_input(&mut owned) };
            return Err("av_packet_alloc 失败".into());
        }
        let frame = unsafe { sys::av_frame_alloc() };
        if frame.is_null() {
            let mut owned_packet = packet;
            let mut owned_format = format;
            unsafe {
                sys::av_packet_free(&mut owned_packet);
                sys::avformat_close_input(&mut owned_format);
            }
            return Err("av_frame_alloc 失败".into());
        }

        let mut session = Self {
            format,
            packet,
            frame,
            video: None,
            audio: None,
            subtitle: None,
            video_stream,
            surface: false,
            audio_tracks,
            subtitle_tracks,
            ass_headers,
            fonts,
            duration_ms,
            _shared: shared,
        };

        // 默认打开第一条视频流、第一条音轨；字幕轨由 select_subtitle_track 决定。
        if let Some(index) = session.video_stream {
            session.video = session.open_video(index, surface, wgpu_hdr_requested);
            // 只有真的拿到硬解上下文 + Surface 才算直出；软解兜底时仍走 CPU 路径。
            session.surface = !surface.is_null()
                && session
                    .video
                    .as_ref()
                    .is_some_and(|task| task.decoder.hardware && !task.decoder.hdr_wgpu);
        }
        if let Some(track) = session.audio_tracks.first() {
            let index = track.stream_index;
            session.audio = session.open_audio(index);
        }
        // 第一字幕轨在解封装线程开跑之前就打开：0.05s 的开场字幕/屏幕字不能等 UI
        // 500ms 后才选轨——那时包早被读过去了。这条路径不 seek 容器，只建解码器。
        if enable_subtitles {
            if let Some(track) = session.subtitle_tracks.first() {
                let index = track.stream_index;
                session.subtitle = session.open_subtitle(index);
            }
        }
        Ok(session)
    }

    fn stream_parameters(&self, index: usize) -> Option<*mut sys::AVCodecParameters> {
        let count = unsafe { (*self.format).nb_streams } as usize;
        if index >= count {
            return None;
        }
        let stream = unsafe { *(*self.format).streams.add(index) };
        if stream.is_null() {
            return None;
        }
        let codecpar = unsafe { (*stream).codecpar };
        (!codecpar.is_null()).then_some(codecpar)
    }

    /// 视频链：优先复用 ffmpeg_decoder::open_decoder 的硬解选择，随后整条链移交给
    /// 视频线程（见 VideoTask）。
    fn open_video(
        &mut self,
        index: usize,
        surface: *mut std::ffi::c_void,
        wgpu_hdr_requested: bool,
    ) -> Option<VideoTask> {
        let params = self.stream_parameters(index)?;
        // Android 全屏 HDR 查看器改走 wgpu SurfaceView：不把 ANativeWindow 交给 MediaCodec
        // 直出，而是让它返回 CPU 可读帧，再转 16-bit RGBA 上传 wgpu。SDR 仍走原有的
        // MediaCodec → SurfaceTexture → OES 零拷贝直出。
        #[cfg(target_os = "android")]
        let decoder_surface =
            if wgpu_hdr_requested && super::ffmpeg_decoder::stream_hdr_info(params).is_hdr() {
                ptr::null_mut()
            } else {
                surface
            };
        #[cfg(not(target_os = "android"))]
        let decoder_surface = surface;
        let (context, hardware) =
            match super::ffmpeg_decoder::open_decoder_with_surface(params, decoder_surface) {
                Ok(opened) => opened,
                Err(error) => {
                    eprintln!("[ffmpeg] 视频解码器打开失败：{error}");
                    return None;
                }
            };
        // 解码器输出帧的 pts 按 pkt_timebase 换算：必须设成流的 time_base，
        // 否则 MediaCodec 会把裸 pts 当微秒再原样吐回（B 帧/负 dts 下时间戳不可靠）。
        let time_base = session_time_base(self, index);
        unsafe {
            (*context).pkt_timebase = time_base;
        }
        // 硬解保留：GPU 帧在 frame_to_image 里用 av_hwframe_transfer_data 下载到系统
        // 内存再转 RGBA（sws 读不了显存帧）。真的解不出帧时 empty_runs 会把它自动
        // 降级成软解（降级在视频线程里用下面复制的编码参数重建）。
        let sw_frame = if hardware {
            unsafe { sys::av_frame_alloc() }
        } else {
            ptr::null_mut()
        };
        let frame = unsafe { sys::av_frame_alloc() };
        // 编码参数复制一份交给视频线程：原参数属于解封装线程的容器，不能跨线程借用；
        // 解码器重建（硬解降级软解）要用它。
        let copied = unsafe { sys::avcodec_parameters_alloc() };
        let copied_ok =
            !copied.is_null() && unsafe { sys::avcodec_parameters_copy(copied, params) } >= 0;
        if (hardware && sw_frame.is_null()) || frame.is_null() || !copied_ok {
            let mut owned = context;
            unsafe {
                if !sw_frame.is_null() {
                    let mut sw = sw_frame;
                    sys::av_frame_free(&mut sw);
                }
                if !frame.is_null() {
                    let mut f = frame;
                    sys::av_frame_free(&mut f);
                }
                if !copied.is_null() {
                    let mut c = copied;
                    sys::avcodec_parameters_free(&mut c);
                }
                sys::avcodec_free_context(&mut owned);
            }
            return None;
        }
        // 平均帧率只用于日志 / 排障：判断「解码吞吐够不够」要拿它和实际发布帧率比。
        let fps = unsafe {
            let streams = (*self.format).streams;
            let stream = *streams.add(index);
            let rate = (*stream).avg_frame_rate;
            if rate.den > 0 {
                rate.num as f64 / rate.den as f64
            } else {
                0.0
            }
        };
        let video_hdr = {
            // 解码器打开时 MediaCodec 已从输出 MediaFormat 补齐色彩标签；优先用它，
            // 没有 HDR 标签再退回容器 / 码流参数。必须在第一帧解码前配置好表面，
            // 否则 OES 着色器会按 SDR 直通把 PQ/HLG 电信号直接写到 SDR 帧缓冲。
            let from_stream = super::ffmpeg_decoder::stream_hdr_info(params);
            let from_decoder = super::ffmpeg_decoder::decoder_hdr_info(context);
            if from_decoder.is_hdr() {
                from_decoder
            } else {
                from_stream
            }
        };
        let wgpu_hdr_active = video_hdr.is_hdr() && wgpu_hdr_requested;
        // 只有 PQ / HLG 且是走 wgpu 的查看器会话才交给独立呈现层；SDR / 圆视频 / 故事不创建资源。
        *lock_mutex(&self._shared.hdr_info) = wgpu_hdr_active.then_some(video_hdr);
        if wgpu_hdr_active {
            eprintln!(
                "[hdr] {} HDR 视频：{:?}（{} 解码，{}x{}），走 wgpu 独立呈现层",
                if cfg!(target_os = "android") {
                    "安卓"
                } else {
                    "桌面"
                },
                video_hdr,
                if hardware { "硬件" } else { "软件" },
                unsafe { (*params).width },
                unsafe { (*params).height },
            );
        }
        #[cfg(target_os = "android")]
        if !surface.is_null() && hardware && !wgpu_hdr_active {
            super::android_surface::set_stream_hdr(video_hdr);
            if video_hdr.is_hdr() {
                eprintln!("[hdr] 安卓直出 HDR：{:?}", video_hdr);
            }
            super::android_surface::prepare_default_size(
                unsafe { (*params).width }.max(1) as u32,
                unsafe { (*params).height }.max(1) as u32,
            );
        }
        #[cfg(target_os = "android")]
        if video_hdr.is_hdr() && !wgpu_hdr_active && (surface.is_null() || !hardware) {
            eprintln!("[hdr] 安卓 CPU 帧 HDR：{:?}", video_hdr);
        }
        eprintln!(
            "[ffmpeg] 视频解码器就绪：{}（{}x{}，{:.2}fps）",
            if hardware { "硬解" } else { "软解" },
            unsafe { (*params).width },
            unsafe { (*params).height },
            fps,
        );
        Some(VideoTask {
            decoder: VideoDecoder {
                context,
                hardware,
                sw_frame,
                frame,
                empty_runs: 0,
                stall_since: None,
                sws: ptr::null_mut(),
                sws_key: None,
                hdr: video_hdr,
                hdr_wgpu: wgpu_hdr_active,
                #[cfg(target_os = "android")]
                hdr_luts: None,
                hdr_sws: ptr::null_mut(),
                hdr_frame: ptr::null_mut(),
                hdr_out: None,
            },
            params: copied,
            time_base,
        })
    }

    fn open_audio(&mut self, index: usize) -> Option<AudioDecoder> {
        let params = self.stream_parameters(index)?;
        match open_decoder_context(params) {
            Ok(context) => {
                let time_base = session_time_base(self, index);
                unsafe {
                    (*context).pkt_timebase = time_base;
                }
                Some(AudioDecoder {
                    context,
                    stream_index: index,
                    time_base,
                })
            }
            Err(error) => {
                eprintln!("[ffmpeg] 音频解码器打开失败：{error}");
                None
            }
        }
    }

    fn open_subtitle(&mut self, index: usize) -> Option<SubtitleDecoder> {
        let params = self.stream_parameters(index)?;
        let ass = unsafe { (*params).codec_id } == sys::AVCodecID::AV_CODEC_ID_ASS;
        match open_decoder_context(params) {
            Ok(context) => {
                // 字幕解码器也要 pkt_timebase：avcodec_decode_subtitle2 只有在它非零时
                // 才用包时长补 end_display_time。缺了它每条字幕都只剩 1ms，画面里一闪即逝。
                let time_base = session_time_base(self, index);
                unsafe {
                    (*context).pkt_timebase = time_base;
                }
                Some(SubtitleDecoder {
                    context,
                    stream_index: index,
                    ass,
                })
            }
            Err(error) => {
                eprintln!("[ffmpeg] 字幕解码器打开失败：{error}");
                None
            }
        }
    }

    /// 定位：AV_TIME_BASE 微秒时间基 + AVSEEK_FLAG_BACKWARD（落到目标前最近的关键帧）。
    fn seek(&mut self, position_ms: i64) -> Result<(), String> {
        let target = position_ms.max(0);
        let timestamp = target
            .checked_mul(1000)
            .ok_or_else(|| "seek 位置过大".to_string())?;
        let result = unsafe {
            sys::av_seek_frame(
                self.format,
                -1,
                timestamp,
                sys::AVSEEK_FLAG_BACKWARD as c_int,
            )
        };
        if result < 0 {
            return Err(format!("seek 到 {target}ms 失败：{}", error_text(result)));
        }
        // 视频链在另一个线程，它的 flush 由 Seek 消息负责（见 VideoMsg::Seek）。
        for decoder in [self.subtitle.as_mut().map(|subtitle| subtitle.context)]
            .into_iter()
            .flatten()
        {
            unsafe { sys::avcodec_flush_buffers(decoder) };
        }
        // 音频解码器重建而不是只 flush：真机 HDR 视频（AAC，MP4）循环 / seek 回 0 后
        // avcodec_flush_buffers 虽清空了旧帧，但同一解码器实例接着吐出的全是全零 PCM
        // （首轮峰值 0.7–0.9，第二轮起一直 0.000，日志同时出现 AAC PCE 采样率索引与容器
        // 不一致的警告）。重新 open 解码器让编码参数 / PCE 状态回到初始值，声音恢复。
        if let Some(index) = self.audio.as_ref().map(|audio| audio.stream_index) {
            self.audio = self.open_audio(index);
        }
        Ok(())
    }

    /// flush 音频 / 字幕解码器（EOS 时把延迟帧吐出来）；视频链由 Drain 消息负责。
    fn flush_decoders(&mut self) {
        for decoder in [
            self.audio.as_mut().map(|audio| audio.context),
            self.subtitle.as_mut().map(|subtitle| subtitle.context),
        ]
        .into_iter()
        .flatten()
        {
            unsafe {
                sys::avcodec_send_packet(decoder, ptr::null());
            }
        }
    }
}

/// 一条视频解码链（FFI 上下文 + 缩放缓存）。
struct VideoDecoder {
    context: *mut sys::AVCodecContext,
    /// 这个上下文是不是硬解（用于解码失败时自动降级到软解）。
    hardware: bool,
    /// 硬解帧下载用的系统内存帧（软解时为 null）。
    sw_frame: *mut sys::AVFrame,
    /// 连续「送包成功但一帧都没收到」的次数（仅用于日志）。
    empty_runs: u32,
    /// 硬解「一直没出帧」的起始时刻；出帧即清空。
    ///
    /// MediaCodec 的 `receive_frame` 初始阶段会持续返回 EAGAIN（解码器还在预滚，
    /// 4K 要等十几帧），这不是失败。按包数判定会在 8 包（约 0.27s）就误判成
    /// 「硬解不可用」而白白降级 —— 真机日志里就是这么发生的。改成按时长判定。
    stall_since: Option<Instant>,
    sws: *mut sys::SwsContext,
    /// sws 缓存对应的 (源宽, 源高, 源像素格式, 目标宽, 目标高)；变化时重建。
    sws_key: Option<(i32, i32, i32, u32, u32)>,
    /// 收帧用的帧（视频线程独占；音频 / 字幕用解封装线程里的那一份）。
    frame: *mut sys::AVFrame,
    /// 本路视频的 HDR 配置：Android CPU 回退做色调映射，桌面决定是否走 wgpu。
    hdr: super::hdr::HdrInfo,
    /// 本路 HDR 是否交给 wgpu 独立呈现层（桌面查看器 / Android 全屏查看器）；false 时
    /// 保留原有 CPU / GLES 路径（圆视频、故事、非查看器）。
    hdr_wgpu: bool,
    /// 安卓 CPU 帧路径的 LUT / swscale 新帧 API 上下文（首次需要时创建）。
    #[cfg(target_os = "android")]
    hdr_luts: Option<super::hdr::HdrLuts>,
    /// HDR 源信号转换用的 16-bit RGBA swscale 输出（Android 色调映射 / 桌面 wgpu 共用）。
    hdr_sws: *mut sys::SwsContext,
    hdr_frame: *mut sys::AVFrame,
    hdr_out: Option<(u32, u32)>,
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        unsafe {
            if !self.sws.is_null() {
                sys::sws_freeContext(self.sws);
                self.sws = ptr::null_mut();
            }
            if !self.hdr_sws.is_null() {
                sys::sws_free_context(&mut self.hdr_sws);
            }
            if !self.hdr_frame.is_null() {
                sys::av_frame_free(&mut self.hdr_frame);
            }
            if !self.sw_frame.is_null() {
                sys::av_frame_free(&mut self.sw_frame);
            }
            if !self.frame.is_null() {
                sys::av_frame_free(&mut self.frame);
            }
            if !self.context.is_null() {
                sys::avcodec_free_context(&mut self.context);
            }
        }
    }
}

impl VideoDecoder {
    /// 硬解帧在显存里时先下载到系统内存；下载缓冲 `sw_frame` 由本解码器独占。
    fn ensure_software_frame(
        &mut self,
        frame: *mut sys::AVFrame,
    ) -> Result<*mut sys::AVFrame, String> {
        if frame.is_null() {
            return Err("解码帧为空".into());
        }
        if self.hardware && unsafe { !(*frame).hw_frames_ctx.is_null() } {
            if self.sw_frame.is_null() {
                return Err("硬解帧下载缓冲未分配".into());
            }
            unsafe {
                sys::av_frame_unref(self.sw_frame);
                let rc = sys::av_hwframe_transfer_data(self.sw_frame, frame, 0);
                if rc < 0 {
                    // 每秒几十帧都会走到这里，只打前几次，避免刷屏。
                    static ERRORS: std::sync::atomic::AtomicUsize =
                        std::sync::atomic::AtomicUsize::new(0);
                    if ERRORS.fetch_add(1, Ordering::Relaxed) < 3 {
                        eprintln!(
                            "[ffmpeg] 硬解帧下载失败：{}（源格式 {}）",
                            error_text(rc),
                            (*frame).format
                        );
                    }
                    return Err(format!("硬解帧下载失败：{}", error_text(rc)));
                }
            }
            return Ok(self.sw_frame);
        }
        Ok(frame)
    }

    /// 本帧按路类型走 SDR 纹理帧或桌面 HDR 源帧；SDR 与以前完全同一路径。
    fn decode_output(
        &mut self,
        frame: *mut sys::AVFrame,
        output_size: Option<(u32, u32)>,
    ) -> Result<DecodedFrame, String> {
        let frame = self.ensure_software_frame(frame)?;
        if self.hdr.is_hdr() && self.hdr_wgpu {
            return self
                .frame_to_hdr_frame(frame, output_size)
                .map(DecodedFrame::Hdr);
        }
        self.frame_to_image(frame, output_size)
            .map(DecodedFrame::Sdr)
    }

    /// 一帧 → Arc<ColorImage>（按输出尺寸缩放；未设置时用源分辨率）。
    fn frame_to_image(
        &mut self,
        frame: *mut sys::AVFrame,
        output_size: Option<(u32, u32)>,
    ) -> Result<Arc<ColorImage>, String> {
        // 硬解帧在显存里时先下载到系统内存（decode_output 已统一调用 ensure_software_frame，
        // 这里再兜一次直接调用本方法的旧路径；已下载帧没有 hw_frames_ctx，不会重复搬运）。
        let frame = self.ensure_software_frame(frame)?;
        #[cfg(target_os = "android")]
        if self.hdr.is_hdr() {
            return self.frame_to_image_hdr(frame, output_size);
        }
        let (src_w, src_h, src_fmt) = unsafe { ((*frame).width, (*frame).height, (*frame).format) };
        if src_w <= 0 || src_h <= 0 {
            return Err("解出一帧尺寸无效的画面".into());
        }
        // 验收用：只在首帧打一次，核对真实解码输出（硬解/软解、像素格式、plane 数）。
        {
            static ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !ONCE.swap(true, Ordering::Relaxed) {
                let planes = unsafe {
                    let f = &*frame;
                    (0..4).filter(|i| !f.data[*i].is_null()).count()
                };
                let fmt_name = unsafe {
                    let desc = sys::av_pix_fmt_desc_get(std::mem::transmute::<
                        i32,
                        sys::AVPixelFormat,
                    >(src_fmt));
                    if desc.is_null() {
                        "?".to_string()
                    } else {
                        std::ffi::CStr::from_ptr((*desc).name)
                            .to_string_lossy()
                            .into_owned()
                    }
                };
                eprintln!(
                    "[ffmpeg] 首帧：{}x{} pix_fmt={fmt_name} planes={planes} 硬解={}",
                    src_w, src_h, self.hardware
                );
            }
        }
        let (out_w, out_h) = output_size.unwrap_or((src_w as u32, src_h as u32));
        let key = (src_w, src_h, src_fmt, out_w, out_h);
        if self.sws.is_null() || self.sws_key != Some(key) {
            unsafe {
                if !self.sws.is_null() {
                    sys::sws_freeContext(self.sws);
                }
                self.sws = sys::sws_getContext(
                    src_w,
                    src_h,
                    std::mem::transmute::<i32, sys::AVPixelFormat>(src_fmt),
                    out_w as c_int,
                    out_h as c_int,
                    sys::AVPixelFormat::AV_PIX_FMT_RGBA,
                    // 4K→1080p 下采样用 FAST_BILINEAR：画质差异肉眼难辨，
                    // Android 单核上耗时约减半（4K HEVC 实测 ffmpeg-player 线程 85%）。
                    SWS_FAST_BILINEAR,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null(),
                );
            }
            if self.sws.is_null() {
                return Err("创建 sws 缩放上下文失败".into());
            }
            self.sws_key = Some(key);
        }

        // sws 直接写进 Color32 缓冲（视频不透明，RGBA 与预乘 RGBA 等价），
        // 省掉 from_rgba_unmultiplied 的第二遍逐像素拷贝。
        let stride = out_w as usize * 4;
        let mut pixels = vec![eframe::egui::Color32::BLACK; out_w as usize * out_h as usize];
        let mut dst_data: [*mut u8; 4] = [ptr::null_mut(); 4];
        let mut dst_linesize: [c_int; 4] = [0; 4];
        dst_data[0] = pixels.as_mut_ptr() as *mut u8;
        dst_linesize[0] = stride as c_int;
        let scaled = unsafe {
            sys::sws_scale(
                self.sws,
                (*frame).data.as_ptr() as *const *const u8,
                (*frame).linesize.as_ptr(),
                0,
                src_h,
                dst_data.as_mut_ptr(),
                dst_linesize.as_mut_ptr(),
            )
        };
        if scaled <= 0 {
            return Err("sws_scale 失败".into());
        }
        let image = ColorImage::new([out_w as usize, out_h as usize], pixels);
        Ok(Arc::new(image))
    }

    /// HDR 源信号 → 16-bit RGBA（swscale 只做 YUV→源色域 RGB16 + 缩放，不做色调映射）。
    ///
    /// 不走 swscale 内置色调映射：它对 PQ 默认按 10000 nit 源峰值处理，偏暗且与
    /// Android/桌面 GPU 公式不一致；这里只借新帧 API `sws_scale_frame` 读取源矩阵 /
    /// 范围并转换到 RGBA64LE（保留 16-bit 精度与源传递函数），映射由 GPU 或
    /// `hdr::map_reference` 统一完成。
    ///
    /// 返回 `(out_w, out_h)`；结果在 `self.hdr_frame.data[0]`，每像素 8 字节 RGBA16LE，
    /// 保留源传递函数与源色域的非线性 R′G′B′，供 Android CPU 参考映射与桌面 wgpu 共用。
    fn convert_hdr_to_rgba64(
        &mut self,
        frame: *mut sys::AVFrame,
        output_size: Option<(u32, u32)>,
    ) -> Result<(u32, u32), String> {
        use super::hdr::{Gamut, Transfer};
        if frame.is_null() {
            return Err("HDR 帧为空".into());
        }
        let (src_w, src_h) = unsafe { ((*frame).width, (*frame).height) };
        if src_w <= 0 || src_h <= 0 {
            return Err("解出一帧尺寸无效的 HDR 画面".into());
        }
        let (out_w, out_h) = output_size.unwrap_or((src_w as u32, src_h as u32));
        if out_w == 0 || out_h == 0 {
            return Err("HDR 输出尺寸为 0".into());
        }
        unsafe {
            if self.hdr_sws.is_null() {
                let sws = sys::sws_alloc_context();
                if sws.is_null() {
                    return Err("分配 HDR swscale 上下文失败".into());
                }
                self.hdr_sws = sws;
            }
            if self.hdr_frame.is_null() {
                self.hdr_frame = sys::av_frame_alloc();
                if self.hdr_frame.is_null() {
                    return Err("分配 HDR 输出帧失败".into());
                }
            }
            if self.hdr_out != Some((out_w, out_h)) {
                sys::av_frame_unref(self.hdr_frame);
                (*self.hdr_frame).format = sys::AVPixelFormat::AV_PIX_FMT_RGBA64LE as i32;
                (*self.hdr_frame).width = out_w as i32;
                (*self.hdr_frame).height = out_h as i32;
                (*self.hdr_frame).color_range = sys::AVColorRange::AVCOL_RANGE_JPEG;
                // 目标帧保持源传递函数与色域：swscale 不做色调映射 / 色域压缩，
                // 只产出 16-bit 满量程的源编码 RGB，后面的映射与 GPU 路径完全同式。
                (*self.hdr_frame).color_primaries = if self.hdr.gamut == Gamut::Bt2020 {
                    sys::AVColorPrimaries::AVCOL_PRI_BT2020
                } else {
                    sys::AVColorPrimaries::AVCOL_PRI_BT709
                };
                (*self.hdr_frame).color_trc = match self.hdr.transfer {
                    Some(Transfer::Pq) => sys::AVColorTransferCharacteristic::AVCOL_TRC_SMPTE2084,
                    Some(Transfer::Hlg) => {
                        sys::AVColorTransferCharacteristic::AVCOL_TRC_ARIB_STD_B67
                    }
                    None => sys::AVColorTransferCharacteristic::AVCOL_TRC_BT709,
                };
                (*self.hdr_frame).colorspace = sys::AVColorSpace::AVCOL_SPC_RGB;
                let rc = sys::av_frame_get_buffer(self.hdr_frame, 32);
                if rc < 0 {
                    return Err(format!("分配 HDR 输出帧缓冲失败：{}", error_text(rc)));
                }
                self.hdr_out = Some((out_w, out_h));
            }

            // 下载后的硬解帧不带色彩标签：按本路视频的 HDR 配置补齐，swscale 才能选对
            // 传递函数 / 矩阵；未标范围按视频常见的 limited range 处理。
            (*frame).color_trc = match self.hdr.transfer {
                Some(Transfer::Pq) => sys::AVColorTransferCharacteristic::AVCOL_TRC_SMPTE2084,
                Some(Transfer::Hlg) => sys::AVColorTransferCharacteristic::AVCOL_TRC_ARIB_STD_B67,
                None => sys::AVColorTransferCharacteristic::AVCOL_TRC_BT709,
            };
            (*frame).color_primaries = if self.hdr.gamut == Gamut::Bt2020 {
                sys::AVColorPrimaries::AVCOL_PRI_BT2020
            } else {
                sys::AVColorPrimaries::AVCOL_PRI_BT709
            };
            (*frame).colorspace = if self.hdr.gamut == Gamut::Bt2020 {
                sys::AVColorSpace::AVCOL_SPC_BT2020_NCL
            } else {
                sys::AVColorSpace::AVCOL_SPC_BT709
            };
            if (*frame).color_range == sys::AVColorRange::AVCOL_RANGE_UNSPECIFIED {
                (*frame).color_range = sys::AVColorRange::AVCOL_RANGE_MPEG;
            }
            let scaled = sys::sws_scale_frame(self.hdr_sws, self.hdr_frame, frame);
            if scaled < 0 {
                return Err(format!("HDR swscale 转换失败：{}", error_text(scaled)));
            }
            let stride = (*self.hdr_frame).linesize[0];
            let data = (*self.hdr_frame).data[0];
            if data.is_null() || stride < out_w as i32 * 8 {
                return Err("HDR swscale 输出缓冲无效".into());
            }
        }
        Ok((out_w, out_h))
    }

    /// 安卓 CPU 帧路径的 HDR→SDR：`convert_hdr_to_rgba64` 给源编码 16-bit RGB，
    /// 随后用 `hdr::map_reference` 逐像素线性化 / BT.2390 / 色域 / sRGB；与 GPU 同式。
    /// 不用 swscale 的 `intent=perceptual`：实测比统一 BT.2390 映射暗很多。
    #[cfg(target_os = "android")]
    fn frame_to_image_hdr(
        &mut self,
        frame: *mut sys::AVFrame,
        output_size: Option<(u32, u32)>,
    ) -> Result<Arc<ColorImage>, String> {
        let (out_w, out_h) = self.convert_hdr_to_rgba64(frame, output_size)?;
        if self.hdr_luts.is_none() {
            self.hdr_luts = super::hdr::HdrLuts::build(self.hdr);
            if self.hdr_luts.is_none() {
                return Err("HDR 色调映射 LUT 不可用".into());
            }
        }
        let info = self.hdr;
        let Some(luts) = self.hdr_luts.as_ref() else {
            return Err("HDR 色调映射 LUT 不可用".into());
        };
        let mut pixels = Vec::with_capacity(out_w as usize * out_h as usize);
        unsafe {
            let hdr_frame = self.hdr_frame;
            if hdr_frame.is_null() {
                return Err("HDR swscale 输出缓冲无效".into());
            }
            let stride = (*hdr_frame).linesize[0];
            let data = (*hdr_frame).data[0];
            if data.is_null() || stride < out_w as i32 * 8 {
                return Err("HDR swscale 输出缓冲无效".into());
            }
            for row in 0..out_h as usize {
                let line =
                    std::slice::from_raw_parts(data.add(row * stride as usize), out_w as usize * 8);
                pixels.extend(line.chunks_exact(8).map(|px| {
                    let r = (u16::from_le_bytes([px[0], px[1]]) as f32) / 65535.0;
                    let g = (u16::from_le_bytes([px[2], px[3]]) as f32) / 65535.0;
                    let b = (u16::from_le_bytes([px[4], px[5]]) as f32) / 65535.0;
                    let mapped = super::hdr::map_reference([r, g, b], info, luts);
                    eframe::egui::Color32::from_rgb(
                        (mapped[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                        (mapped[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                        (mapped[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                    )
                }));
            }
        }
        Ok(Arc::new(ColorImage::new(
            [out_w as usize, out_h as usize],
            pixels,
        )))
    }

    /// 桌面 HDR 源帧 → `HdrFrame`：把 swscale 的 RGBA16LE 拷进 `Vec<u16>`，不做 CPU
    /// 色调映射 / 色域转换，由 wgpu 着色器在线性光里完成并输出到原生 HDR 交换链。
    fn frame_to_hdr_frame(
        &mut self,
        frame: *mut sys::AVFrame,
        output_size: Option<(u32, u32)>,
    ) -> Result<Arc<HdrFrame>, String> {
        // Android：MediaCodec 无 Surface 时输出 8-bit 平面 YUV420P。直接打包三平面
        // 上传 wgpu（着色器做 YUV→RGB + HDR 编码），避免 4K60 每帧在 CPU 跑
        // swscale 到 RGBA64 的瓶颈。其它像素格式仍回退 swscale RGBA16 路径。
        #[cfg(target_os = "android")]
        if let Some(yuv_frame) = self.frame_to_yuv420_hdr(frame)? {
            return Ok(Arc::new(yuv_frame));
        }
        let (out_w, out_h) = self.convert_hdr_to_rgba64(frame, output_size)?;
        let info = self.hdr;
        let hdr_frame = self.hdr_frame;
        if hdr_frame.is_null() {
            return Err("HDR swscale 输出缓冲无效".into());
        }
        let width = out_w as usize;
        let height = out_h as usize;
        let mut pixels = Vec::with_capacity(width * height * 4);
        unsafe {
            let stride = (*hdr_frame).linesize[0];
            let data = (*hdr_frame).data[0];
            if data.is_null() || stride < out_w as i32 * 8 {
                return Err("HDR swscale 输出缓冲无效".into());
            }
            for row in 0..height {
                let line = std::slice::from_raw_parts(
                    data.add(row * stride as usize) as *const u16,
                    width * 4,
                );
                pixels.extend_from_slice(line);
            }
        }
        Ok(Arc::new(HdrFrame {
            width: out_w,
            height: out_h,
            info,
            pixels,
            yuv420: None,
        }))
    }

    /// Android HDR 快路径：把 AV_PIX_FMT_YUV420P 的 Y / U / V 平面紧密打包，
    /// 不做 CPU 缩放 / 矩阵 / 色调映射。输出尺寸等于源尺寸，由 wgpu 采样器缩放
    /// 到视频呈现矩形。其它格式返回 None，调用方继续 swscale RGBA16。
    #[cfg(target_os = "android")]
    fn frame_to_yuv420_hdr(
        &mut self,
        frame: *mut sys::AVFrame,
    ) -> Result<Option<HdrFrame>, String> {
        use std::sync::atomic::AtomicBool;
        static LOGGED: AtomicBool = AtomicBool::new(false);
        unsafe {
            if frame.is_null() {
                return Err("HDR 帧为空".into());
            }
            let format = (*frame).format;
            let w = (*frame).width;
            let h = (*frame).height;
            let expected = sys::AVPixelFormat::AV_PIX_FMT_YUV420P as i32;
            if format != expected || w <= 0 || h <= 0 {
                if !LOGGED.swap(true, Ordering::Relaxed) {
                    eprintln!(
                        "[hdr] 安卓 HDR 帧格式 {format:?}（{w}x{h}）不是平面 YUV420P，回退 swscale RGBA64 路径"
                    );
                }
                return Ok(None);
            }
            let width = w as usize;
            let height = h as usize;
            let copy_started = std::time::Instant::now();
            let cw = width.div_ceil(2);
            let ch = height.div_ceil(2);
            let data = [(*frame).data[0], (*frame).data[1], (*frame).data[2]];
            let lines = [
                (*frame).linesize[0],
                (*frame).linesize[1],
                (*frame).linesize[2],
            ];
            let dims = [(width, height), (cw, ch), (cw, ch)];
            let mut planes: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
            for plane in 0..3 {
                let (pw, ph) = dims[plane];
                let stride = lines[plane];
                if data[plane].is_null() || stride < pw as i32 {
                    if !LOGGED.swap(true, Ordering::Relaxed) {
                        eprintln!(
                            "[hdr] 安卓 HDR YUV420P 平面 {plane} 无效（stride={stride}，数据空={}），回退 swscale RGBA64",
                            data[plane].is_null()
                        );
                    }
                    return Ok(None);
                }
                let stride = stride as usize;
                let mut packed = Vec::with_capacity(pw * ph);
                for row in 0..ph {
                    let line = std::slice::from_raw_parts(data[plane].add(row * stride), pw);
                    packed.extend_from_slice(line);
                }
                planes[plane] = packed;
            }
            if !LOGGED.swap(true, Ordering::Relaxed) {
                eprintln!(
                    "[hdr] 安卓 HDR YUV420P GPU 快路径：{}x{} 平面 Y={} U/V={} linesize={:?} range={:?}",
                    width, height, planes[0].len(), planes[1].len(), lines, (*frame).color_range
                );
            }
            let [y, u, v] = planes;
            if std::env::var_os("TD_MEDIA_PERF").is_some() {
                static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                static TOTAL_NS: std::sync::atomic::AtomicU64 =
                    std::sync::atomic::AtomicU64::new(0);
                let count = COUNT.fetch_add(1, Ordering::Relaxed) + 1;
                let total = TOTAL_NS
                    .fetch_add(copy_started.elapsed().as_nanos() as u64, Ordering::Relaxed)
                    + copy_started.elapsed().as_nanos() as u64;
                if count % 60 == 0 {
                    eprintln!(
                        "[hdr-perf] yuv pack avg={:.2}ms n={count} published={} lag_drops={} overwrite_pub={} overwrite_drop={}",
                        total as f64 / count as f64 / 1_000_000.0,
                        HDR_PUBLISHED_COUNT.load(Ordering::Relaxed),
                        HDR_LAG_DROPS.load(Ordering::Relaxed),
                        HDR_OVERWRITE_PUBLISHED.load(Ordering::Relaxed),
                        HDR_OVERWRITE_DROPPED.load(Ordering::Relaxed),
                    );
                }
            }
            let limited_range = (*frame).color_range != sys::AVColorRange::AVCOL_RANGE_JPEG;
            Ok(Some(HdrFrame {
                width: w as u32,
                height: h as u32,
                info: self.hdr,
                pixels: Vec::new(),
                yuv420: Some(super::hdr::Yuv420Frame {
                    width: w as u32,
                    height: h as u32,
                    limited_range,
                    y,
                    u,
                    v,
                }),
            }))
        }
    }
}

struct AudioDecoder {
    context: *mut sys::AVCodecContext,
    stream_index: usize,
    time_base: sys::AVRational,
}

impl Drop for AudioDecoder {
    fn drop(&mut self) {
        unsafe {
            if !self.context.is_null() {
                sys::avcodec_free_context(&mut self.context);
            }
        }
    }
}

struct SubtitleDecoder {
    context: *mut sys::AVCodecContext,
    stream_index: usize,
    /// ASS/SSA 轨：解码出的原始 Dialogue 行要交给 ASS 渲染器（保留样式/位置）。
    ass: bool,
}

impl Drop for SubtitleDecoder {
    fn drop(&mut self) {
        unsafe {
            if !self.context.is_null() {
                sys::avcodec_free_context(&mut self.context);
            }
        }
    }
}

/// 解码线程每一步的结论（决定循环怎么走）。
enum Step {
    /// 有进展，立刻进入下一步。
    Progress,
    /// 暂时没事可做（等帧到点 / 音频队列满 / 等命令）。
    Idle,
    /// 本轮读到片尾。
    EndOfStream,
}

/// 视频队列最多积压多少包（内存上限；正常播放靠 PCM 队列背压，到不了这个数）。
const MAX_VIDEO_PACKETS: usize = 300;
/// 视频解码位置落后播放时钟多少毫秒就判定「跟不上」：丢掉旧 GOP，从下一个关键帧
/// 重新对齐。画面会跳一下，但播放位置和音频不再被它拖住（CPU 转换跟不上 4K 时用）。
const VIDEO_RESYNC_LAG_MS: i64 = 2_000;
/// 解封装最多按**解码顺序 DTS** 领先播放位置多少毫秒。不能按显示顺序 PTS 判断：
/// B 帧流的 PTS 会先跳到一秒以后、实际解码时间只到几百毫秒，提前停读会让解码器
/// 凑不够重排所需输入，首帧永远出不来。
const READ_AHEAD_LIMIT_MS: i64 = 1_000;
/// Surface 直出时视频线程最多领先播放位置多少毫秒：解得太靠前会一次性把整段帧
/// 交给 Surface 队列，画面就跑到声音前面（真机实测解码位置一度领先 2.5 秒）。
const SURFACE_DECODE_AHEAD_MS: i64 = 80;
/// 直出稳态：最多提前多久把包送进解码器（毫秒）。送早了帧会堆在 Surface 队列里被
/// UI 一口气 latch 掉（低帧率视频变成「快进几帧 + 冻住」）；送晚了（硬解输出延迟 +
/// B 帧重排）又会掉帧。100ms 能覆盖 4K 硬解 30–50ms 的出帧延迟。
#[cfg(target_os = "android")]
const SURFACE_SEND_LEAD_MS: i64 = 100;
/// 直出预滚（首帧 / seek 后首帧还没出来）的送包提前量。
///
/// MediaCodec 必须连续吃进若干包才会吐第一帧；B 帧流的包 pts 还是跳着来的
/// （真机实测 1080p24 动画第二包 pts=291ms、垂直 HEVC 第二包 pts=533ms）。
/// 预滚阶段如果仍按 100ms 控速，第二包就永远送不进解码器，首帧永远出不来，
/// 界面一直黑屏挂在「缓冲」。预滚时放宽到 600ms，首帧一出来立刻切回稳态档。
#[cfg(target_os = "android")]
const SURFACE_PREROLL_LEAD_MS: i64 = 600;
/// 预滚阶段至少直接送进解码器的包数：容器起始时间戳偏大时也不会被 due 拦住。
#[cfg(target_os = "android")]
const SURFACE_PREROLL_MIN_PACKETS: u32 = 8;

/// 直出包现在该不该送进解码器（纯函数，便于单测）。
///
/// `dts_ms` 是解码顺序时间戳（不能用 pts：B 帧流的 pts 会跳到未来几帧之后）。
/// 预滚阶段允许更大的提前量，直到解码器吐出第一帧；稳态再收紧到 100ms，
/// 防止整段帧堆进 Surface 队列导致「快进几帧 + 冻住」。
#[cfg(target_os = "android")]
fn surface_packet_due(
    dts_ms: i64,
    position_ms: i64,
    first_publish: bool,
    preroll_sent: u32,
) -> bool {
    if !first_publish && preroll_sent < SURFACE_PREROLL_MIN_PACKETS {
        return true;
    }
    let lead = if first_publish {
        SURFACE_SEND_LEAD_MS
    } else {
        SURFACE_PREROLL_LEAD_MS
    };
    dts_ms <= position_ms.saturating_add(lead)
}
/// 视频线程等消息的最短间隔（有待发布帧时用它掐点，与 IDLE_POLL 同量级）。
const VIDEO_POLL: Duration = Duration::from_millis(2);
/// 片尾等视频线程吐完延迟帧的最长时间。
const VIDEO_DRAIN_TIMEOUT: Duration = Duration::from_millis(1_500);

/// 解封装线程 → 视频解码线程的消息。
enum VideoMsg {
    /// 接管一条视频解码链。
    Attach(Box<VideoTask>),
    /// 一个视频包（自带 pts，单位 ms）。
    Packet(Box<VideoPacket>),
    /// 定位：flush 解码器、丢掉待发布帧；`epoch` 是新的视频代次。
    Seek { epoch: u32 },
    /// 片尾：把解码器里的延迟帧吐完，然后置位 Shared::video_eos_done。
    Drain,
    /// 视频落后太多：flush 解码器，之后只接受关键帧（解封装线程先丢包再发 Resync）。
    Resync,
    /// 卸载会话。
    Detach,
    /// 退出视频线程。
    Shutdown,
}

/// 视频线程独占的一包数据（AVPacket 所有权随本结构移动，Drop 时释放）。
struct VideoPacket {
    packet: *mut sys::AVPacket,
    /// 包 pts（ms，已按流的 time_base 换算），帧本身没有 pts 时兜底用。
    pts_ms: i64,
    /// 包 dts（ms，解码顺序，夹到 >= 0）：直出按它控速。B 帧流的 pts 顺序
    /// 是跳的（0, 533, 266…），拿 pts 做「到点才送」会把第二包永久扣住。
    #[cfg(target_os = "android")]
    dts_ms: i64,
    /// 解封装时的视频代次（与 Shared::video_epoch 对应）。
    epoch: u32,
}

// 安全性：VideoPacket 从解封装线程 move 到视频线程，之后只被后者访问。
unsafe impl Send for VideoPacket {}

impl Drop for VideoPacket {
    fn drop(&mut self) {
        if !self.packet.is_null() {
            let mut packet = self.packet;
            unsafe { sys::av_packet_free(&mut packet) };
            self.packet = ptr::null_mut();
        }
    }
}

/// 移交给视频线程的一整条视频解码链。
struct VideoTask {
    decoder: VideoDecoder,
    /// 编码参数副本：原参数属于解封装线程的容器，不能跨线程借用；硬解降级软解时要用。
    params: *mut sys::AVCodecParameters,
    /// 帧 pts 换算成毫秒要用的时间基。
    time_base: sys::AVRational,
}

// 安全性：VideoTask 整体 move 给视频线程，之后只被该线程使用。
unsafe impl Send for VideoTask {}

impl Drop for VideoTask {
    fn drop(&mut self) {
        if !self.params.is_null() {
            unsafe { sys::avcodec_parameters_free(&mut self.params) };
            self.params = ptr::null_mut();
        }
    }
}

/// 视频线程的邮箱：解封装线程塞包，视频线程按顺序取。
///
/// 不用 mpsc 是因为「视频落后时要丢掉已排队的一整段包」得能撤回队列——mpsc 只能排队，
/// 被丢的包还会先被解码一遍，等于白花几十毫秒。
struct VideoMailbox {
    state: Mutex<VideoMailboxState>,
    wake: Condvar,
}

struct VideoMailboxState {
    queue: VecDeque<VideoMsg>,
    /// 队列里的视频包数量（不含控制消息）。
    packets: usize,
    /// 邮箱已关闭（视频线程退出）。
    closed: bool,
}

impl VideoMailbox {
    fn new() -> Self {
        Self {
            state: Mutex::new(VideoMailboxState {
                queue: VecDeque::new(),
                packets: 0,
                closed: false,
            }),
            wake: Condvar::new(),
        }
    }

    fn send(&self, message: VideoMsg) {
        let mut state = lock_mutex(&self.state);
        if matches!(message, VideoMsg::Packet(_)) {
            state.packets += 1;
        }
        state.queue.push_back(message);
        drop(state);
        self.wake.notify_one();
    }

    /// 队列里还有多少视频包没被取走（解封装线程据此背压，内存有界）。
    fn packet_count(&self) -> usize {
        lock_mutex(&self.state).packets
    }

    /// 取一条**急件**（跳过视频包与 Drain）。
    ///
    /// 解码节流期间也要能立刻响应 seek / 卸载；但 Drain 必须留在队列里按顺序处理，
    /// 提前执行会让后面排队的包落在「解码器已 EOF」之后（真机实测会误判硬解坏掉、
    /// 循环播放时降级软解）。
    fn take_control(&self) -> Option<VideoMsg> {
        let mut state = lock_mutex(&self.state);
        let index = state.queue.iter().position(|message| match message {
            VideoMsg::Packet(_) | VideoMsg::Drain => false,
            _ => true,
        });
        match index {
            Some(index) => state.queue.remove(index),
            // 邮箱已关闭但队列里只剩视频包 / Drain：照样让调用方退出。
            None => state.closed.then_some(VideoMsg::Shutdown),
        }
    }

    /// 丢掉所有还没解码的视频包（视频落后时重新对齐用）。
    fn clear_packets(&self) {
        let mut state = lock_mutex(&self.state);
        state
            .queue
            .retain(|message| !matches!(message, VideoMsg::Packet(_)));
        state.packets = 0;
    }

    /// 取一条消息；超时返回 None。
    fn recv(&self, timeout: Duration) -> Option<VideoMsg> {
        let mut state = lock_mutex(&self.state);
        if state.queue.is_empty() && !state.closed {
            let (next, _) = self
                .wake
                .wait_timeout(state, timeout)
                .unwrap_or_else(|poison| poison.into_inner());
            state = next;
        }
        if state.closed {
            // 关闭后不再解码排队的包：直接返回 Shutdown，join 立刻返回。
            state.queue.clear();
            state.packets = 0;
            return Some(VideoMsg::Shutdown);
        }
        if let Some(message) = state.queue.pop_front() {
            if matches!(message, VideoMsg::Packet(_)) {
                state.packets = state.packets.saturating_sub(1);
            }
            return Some(message);
        }
        None
    }

    fn close(&self) {
        let mut state = lock_mutex(&self.state);
        if !state.closed {
            state.closed = true;
            // 必须往队列里塞一条 Shutdown：视频线程在「等帧到点 / 直出排队」的节流分支里
            // 只取控制消息（take_control），不看 closed 标志。只置标志的话它会一直按 2ms
            // 轮询下去，Drop 里的 join 永不返回（真机表现：退出查看器后 ANR）。
            state.queue.push_back(VideoMsg::Shutdown);
        }
        drop(state);
        self.wake.notify_all();
    }
}

/// 解封装线程：读包 → 音频就地解码，视频包转给视频线程。
///
/// 音频和视频拆成两个线程是 4K 播放的前提：解封装线程里只剩「读包 + 音频解码 + 字幕」，
/// 一帧 4K 视频的收帧 / 缩放（几十毫秒）不再挡住音频包的读取，PCM 队列不会被抽空。
struct DemuxWorker {
    shared: Arc<Shared>,
    mailbox: Arc<VideoMailbox>,
    session: Option<DecodeSession>,
    /// 还没塞进音频队列的 PCM（队列满时留到下一轮）。
    pending_audio: Vec<f32>,
    pending_audio_at: usize,
    /// 本轮已经吐过 EOS，避免每轮都重复报。
    eos_reported: bool,
    /// 当前音频代次还没向 AudioQueue 写入首个有效 PTS。
    audio_anchor_pending: bool,
    /// `pending_audio` 首帧（即下一代次首个保留样本）的有效 PTS（微秒）。
    pending_audio_pts_us: Option<i64>,
    /// 视频落后太多，正在丢旧 GOP 等关键帧。
    video_resync: bool,
    /// 最近一次入队的视频包解码时间 DTS（ms，钳到非负）；i64::MIN 表示还没有视频包。
    video_read_dts_ms: i64,
    /// 当前视频代次（Attach / Seek 时更新），随视频消息一起交给视频线程。
    epoch: u32,
    /// 等视频线程吐完片尾延迟帧的起点。
    eos_wait: Option<Instant>,
}

impl DemuxWorker {
    fn new(shared: Arc<Shared>, mailbox: Arc<VideoMailbox>) -> Self {
        Self {
            shared,
            mailbox,
            session: None,
            pending_audio: Vec::new(),
            pending_audio_at: 0,
            eos_reported: false,
            audio_anchor_pending: true,
            pending_audio_pts_us: None,
            video_resync: false,
            video_read_dts_ms: i64::MIN,
            epoch: 0,
            eos_wait: None,
        }
    }

    /// 线程入口：先非阻塞收命令；有会话且时钟在走才解码。
    fn run(mut self, commands: Receiver<WorkerCommand>) {
        loop {
            // 播放器正在 Drop：容器随时会被释放，立刻退出线程（见 FFmpegPlayer::drop）。
            if self.shared.abort.load(Ordering::SeqCst) {
                return;
            }
            // 1) 非阻塞收割命令（切轨 / seek 要尽快生效）。
            loop {
                match commands.try_recv() {
                    Ok(command) => {
                        if !self.apply_command(command) {
                            return;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }

            // 2) 暂停 / 没会话 / 片尾：阻塞等命令，别空转烧 CPU。
            // 预滚期间也要解码（否则首帧永远出不来，起播会一直挂着）。
            let ready = self.session.is_some()
                && (self.shared.clock_playing() || self.shared.preroll.load(Ordering::Relaxed))
                && !self.shared.ended.load(Ordering::Relaxed);
            if !ready {
                match commands.recv_timeout(COMMAND_WAIT) {
                    Ok(command) => {
                        if !self.apply_command(command) {
                            return;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
                continue;
            }

            // 3) 解码一步；空闲时小睡让出 CPU（这段时间命令下一轮才处理，2ms 足够）。
            match self.step() {
                Step::Progress => {}
                Step::Idle => thread::sleep(IDLE_POLL),
                Step::EndOfStream => thread::sleep(COMMAND_WAIT),
            }
        }
    }

    /// 处理一条命令；返回 false 表示线程退出。
    fn apply_command(&mut self, command: WorkerCommand) -> bool {
        match command {
            WorkerCommand::Attach(session) => {
                let anchor_to_video = session.video_stream.is_some()
                    && !self.shared.video_unavailable.load(Ordering::Acquire);
                self.session = Some(*session);
                self.reset_pending();
                self.shared.audio.reset_with_anchor(anchor_to_video);
                // load 已经推进过代次：新会话的包从当前代次开始算。
                self.epoch = self.shared.video_epoch.load(Ordering::Acquire);
                self.shared.video_pts_ms.store(0, Ordering::Relaxed);
                self.shared.video_eos_done.store(false, Ordering::Relaxed);
                true
            }
            WorkerCommand::Seek { position_ms, epoch } => {
                self.reset_for_seek(position_ms, epoch);
                true
            }
            WorkerCommand::RecoverVideo { epoch } => {
                if epoch != self.shared.video_epoch.load(Ordering::Acquire) {
                    return true;
                }
                let duration = self.shared.duration_ms.load(Ordering::Relaxed);
                let position_ms = clamp_seek_ms(
                    self.shared.position_ms(),
                    (duration > 0).then_some(duration),
                );
                self.reset_for_seek(position_ms, epoch);
                true
            }
            WorkerCommand::SelectAudio(stream_index) => {
                self.pending_audio.clear();
                self.pending_audio_at = 0;
                self.audio_anchor_pending = true;
                self.pending_audio_pts_us = None;
                self.shared.audio.clear_with_anchor(false);
                if let Some(session) = self.session.as_mut() {
                    // 只换音频解码器，**不** seek 容器：容器重定位会把视频包拉回关键帧，
                    // 而视频线程没有一起 flush（旧包会重新灌进已经解到后面的解码器），
                    // 实测表现为掉帧甚至永久卡在「视频落后 → 等下一个关键帧」。
                    // 新解码器从下一条该轨的包开始解，最多晚一个音频帧（约 21ms）。
                    let opened = session.open_audio(stream_index);
                    session.audio = opened;
                }
                true
            }
            WorkerCommand::SelectSubtitle(index) => {
                let Some(session) = self.session.as_mut() else {
                    return true;
                };
                // 换轨只换解码器 + 清旧字幕，不 seek 容器（理由同 SelectAudio）。
                // 新轨从下一条包开始产出；正在屏幕上的旧轨对白会在切换时消失。
                session.subtitle = None;
                if index >= 0 {
                    let stream_index = session
                        .subtitle_tracks
                        .get(index as usize)
                        .map(|track| track.stream_index);
                    if let Some(stream_index) = stream_index {
                        let opened = session.open_subtitle(stream_index);
                        session.subtitle = opened;
                    }
                }
                lock_mutex(&self.shared.cues).clear();
                let mut ass = lock_mutex(&self.shared.ass);
                ass.events.clear();
                ass.revision = ass.revision.wrapping_add(1);
                ass.selected = if index >= 0
                    && ass
                        .headers
                        .get(index as usize)
                        .is_some_and(|header| header.is_some())
                {
                    index
                } else {
                    -1
                };
                true
            }
            WorkerCommand::Detach => {
                self.session = None;
                self.reset_pending();
                self.mailbox.clear_packets();
                self.mailbox.send(VideoMsg::Detach);
                {
                    let mut ass = lock_mutex(&self.shared.ass);
                    ass.events.clear();
                    ass.revision = ass.revision.wrapping_add(1);
                    ass.selected = -1;
                }
                true
            }
            WorkerCommand::Shutdown => false,
        }
    }

    fn reset_pending(&mut self) {
        self.pending_audio.clear();
        self.pending_audio_at = 0;
        self.eos_reported = false;
        self.audio_anchor_pending = true;
        self.pending_audio_pts_us = None;
        self.eos_wait = None;
        self.video_resync = false;
        self.video_read_dts_ms = i64::MIN;
    }

    fn reset_for_seek(&mut self, position_ms: i64, epoch: u32) {
        let anchor_to_video = self
            .session
            .as_ref()
            .is_some_and(|session| session.video_stream.is_some())
            && !self.shared.video_unavailable.load(Ordering::Acquire);
        self.epoch = epoch;
        self.reset_pending();
        self.shared.audio.clear_with_anchor(anchor_to_video);
        self.shared.clear_video_origin();
        lock_mutex(&self.shared.cues).clear();
        {
            let mut ass = lock_mutex(&self.shared.ass);
            ass.events.clear();
            ass.revision = ass.revision.wrapping_add(1);
        }
        // 视频线程的 flush 与「解码位置」由它自己按 Seek 消息重置；这里先把
        // 落后判定的基准钉到目标位置，免得刚 seek 完就被判成跟不上。
        self.shared
            .video_pts_ms
            .store(position_ms, Ordering::Relaxed);
        // 队列里的旧包属于旧位置，留着会被当成新帧解出来。
        self.mailbox.clear_packets();
        self.mailbox.send(VideoMsg::Seek { epoch });
        if let Some(session) = self.session.as_mut() {
            if let Err(error) = session.seek(position_ms) {
                self.shared.push_event(PlayerEvent::Error(error));
            }
        }
    }

    /// 解一步：先消化待写音频，再看视频要不要重新对齐，最后读一个包分发。
    fn step(&mut self) -> Step {
        // 1) 待写入的 PCM 先写完（队列满就下一轮再续）。
        if !self.pending_audio.is_empty() {
            let rest = &self.pending_audio[self.pending_audio_at..];
            let first_pts_us = if self.audio_anchor_pending {
                self.pending_audio_pts_us
            } else {
                None
            };
            let written = self.shared.audio.try_push(rest, first_pts_us);
            self.pending_audio_at += written;
            if written > 0 && self.audio_anchor_pending {
                self.audio_anchor_pending = false;
                self.pending_audio_pts_us = None;
            }
            if self.pending_audio_at < self.pending_audio.len() {
                return Step::Idle;
            }
            self.pending_audio.clear();
            self.pending_audio_at = 0;
        }

        // 2) 视频已经跟不上播放位置：丢掉旧 GOP，等下一个关键帧重新对齐。
        if self.video_should_resync() {
            self.begin_video_resync();
        }

        // 3) 领先量有界：只读到播放位置前 1 秒。停手的时间由 PCM 队列顶着，不会断音频。
        if self.has_video() && self.video_read_dts_ms != i64::MIN {
            let ahead = self
                .video_read_dts_ms
                .saturating_sub(self.shared.position_ms());
            if ahead > READ_AHEAD_LIMIT_MS {
                return Step::Idle;
            }
        }

        // 4) 读一个包。
        //
        // 这里**不**因为「视频解码落后」而停手读包：读包同时负责喂音频，一停音频
        // 就会断供（真机实测：视频追不上时 PCM 队列被抽干，每秒 3 次欠载）。
        // 视频本身的落后由 video_should_resync 处理，不用让音频陪葬。
        let (packet, format) = match self.session.as_mut() {
            Some(session) => (session.packet, session.format),
            None => return Step::Idle,
        };
        let read = unsafe { sys::av_read_frame(format, packet) };
        if read < 0 {
            // EOF：flush 一次拿到解码器里的延迟帧，下一轮再报 EOS。
            if !self.eos_reported {
                self.eos_reported = true;
                self.shared.video_eos_done.store(false, Ordering::Relaxed);
                if let Some(session) = self.session.as_mut() {
                    session.flush_decoders();
                }
                self.mailbox.send(VideoMsg::Drain);
                return Step::Progress;
            }
            // 等视频线程把排队的帧吐完再报 EOS（有时限：解不出画面也不能把播放器钉死）。
            if !self.shared.video_eos_done.load(Ordering::Relaxed) {
                let since = *self.eos_wait.get_or_insert_with(Instant::now);
                if since.elapsed() < VIDEO_DRAIN_TIMEOUT {
                    return Step::Idle;
                }
            }
            return self.finish_end_of_stream();
        }

        let stream_index = unsafe { (*packet).stream_index } as usize;
        let pts_ms = self.packet_pts_ms(stream_index, packet);
        if pts_ms > 0 {
            let read_ahead = self.shared.read_ahead_ms.load(Ordering::Relaxed);
            if pts_ms > read_ahead {
                self.shared.read_ahead_ms.store(pts_ms, Ordering::Relaxed);
            }
        }

        let dts_ms = self.packet_dts_ms(stream_index, packet, pts_ms);
        // 按流的类型分发（同一时刻只有一条链持有该 stream_index）。
        let step = match self.stream_kind(stream_index) {
            0 => self.dispatch_video_packet(packet, pts_ms, dts_ms),
            1 => self.decode_audio_packet(),
            2 => self.decode_subtitle_packet(stream_index, pts_ms),
            _ => Step::Progress,
        };
        // 读包之后必须 unref，否则 demuxer 的缓冲会一直涨。
        unsafe { sys::av_packet_unref(packet) };
        step
    }

    /// 0 = 视频 / 1 = 音频 / 2 = 字幕 / 3 = 其他（丢弃）。
    fn stream_kind(&self, stream_index: usize) -> u8 {
        let Some(session) = self.session.as_ref() else {
            return 3;
        };
        if session.video_stream == Some(stream_index) {
            0
        } else if session
            .audio
            .as_ref()
            .is_some_and(|audio| audio.stream_index == stream_index)
        {
            1
        } else if session
            .subtitle
            .as_ref()
            .is_some_and(|subtitle| subtitle.stream_index == stream_index)
        {
            2
        } else {
            3
        }
    }

    /// 包 dts → 毫秒（解码顺序，负值夹到 0）；流没有有效 dts 时退回 pts。
    fn packet_dts_ms(
        &self,
        stream_index: usize,
        packet: *mut sys::AVPacket,
        fallback_pts_ms: i64,
    ) -> i64 {
        let Some(session) = self.session.as_ref() else {
            return fallback_pts_ms;
        };
        if packet.is_null() {
            return fallback_pts_ms;
        }
        unsafe {
            let streams = (*session.format).streams;
            if streams.is_null() || stream_index >= (*session.format).nb_streams as usize {
                return fallback_pts_ms;
            }
            let stream = *streams.add(stream_index);
            if stream.is_null() {
                return fallback_pts_ms;
            }
            let dts = (*packet).dts;
            if dts == sys::AV_NOPTS_VALUE {
                return fallback_pts_ms;
            }
            let time_base = (*stream).time_base;
            if time_base.den <= 0 {
                return fallback_pts_ms;
            }
            let numerator = dts
                .saturating_mul(time_base.num as i64)
                .saturating_mul(1000);
            (numerator / time_base.den as i64).max(0)
        }
    }

    /// 包 pts → 毫秒（按所属流的 time_base）。
    fn packet_pts_ms(&self, stream_index: usize, packet: *mut sys::AVPacket) -> i64 {
        let Some(session) = self.session.as_ref() else {
            return 0;
        };
        if packet.is_null() {
            return 0;
        }
        unsafe {
            let streams = (*session.format).streams;
            if streams.is_null() || stream_index >= (*session.format).nb_streams as usize {
                return 0;
            }
            let stream = *streams.add(stream_index);
            if stream.is_null() {
                return 0;
            }
            let pts = (*packet).pts;
            if pts < 0 {
                0
            } else {
                pts_to_ms(pts, (*stream).time_base)
            }
        }
    }

    /// 视频包交给视频线程：按关键帧重新对齐，按 pts 控制读入量。
    fn dispatch_video_packet(
        &mut self,
        packet: *mut sys::AVPacket,
        pts_ms: i64,
        dts_ms: i64,
    ) -> Step {
        if packet.is_null() {
            return Step::Progress;
        }
        let key = unsafe { (*packet).flags & sys::AV_PKT_FLAG_KEY != 0 };
        if self.video_resync {
            if !key {
                // 旧 GOP 剩下的包：解码出来也是错的，直接丢。
                return Step::Progress;
            }
            self.video_resync = false;
            self.mailbox.clear_packets();
            self.mailbox.send(VideoMsg::Resync);
        }
        if self.mailbox.packet_count() >= MAX_VIDEO_PACKETS {
            // 缓冲已满：丢掉这段并等下一个关键帧（继续读包才能继续喂音频）。
            self.begin_video_resync();
            return Step::Progress;
        }
        // 复制一包交给视频线程（只加引用计数，不拷像素数据）；原包稍后统一 unref。
        let cloned = unsafe { sys::av_packet_clone(packet) };
        if cloned.is_null() {
            return Step::Progress;
        }
        self.video_read_dts_ms = self.video_read_dts_ms.max(dts_ms);
        self.mailbox.send(VideoMsg::Packet(Box::new(VideoPacket {
            packet: cloned,
            pts_ms,
            #[cfg(target_os = "android")]
            dts_ms,
            epoch: self.epoch,
        })));
        Step::Progress
    }

    /// 视频解码位置落后播放时钟太多，或者已经读得太靠前之外还落后：都算「跟不上」。
    fn has_video(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.video_stream.is_some())
    }

    fn video_should_resync(&self) -> bool {
        if self.video_resync {
            return false;
        }
        let Some(session) = self.session.as_ref() else {
            return false;
        };
        if session.video_stream.is_none() || !self.shared.clock_playing() {
            return false;
        }
        let behind = self.shared.position_ms() - self.shared.video_pts_ms.load(Ordering::Relaxed);
        behind > VIDEO_RESYNC_LAG_MS
    }

    fn begin_video_resync(&mut self) {
        eprintln!(
            "[ffmpeg] 视频落后 {}ms（pos={} vpts={} 队列 {} 包），跳过旧 GOP 等下一个关键帧",
            self.shared.position_ms() - self.shared.video_pts_ms.load(Ordering::Relaxed),
            self.shared.position_ms(),
            self.shared.video_pts_ms.load(Ordering::Relaxed),
            self.mailbox.packet_count(),
        );
        self.video_resync = true;
        self.video_read_dts_ms = i64::MIN;
        self.mailbox.clear_packets();
    }

    /// 解一个音频包，把 f32 立体声塞进待写队列。
    fn decode_audio_packet(&mut self) -> Step {
        let Some(session) = self.session.as_mut() else {
            return Step::Progress;
        };
        let packet = session.packet;
        let frame = session.frame;
        let Some(audio) = session.audio.as_mut() else {
            return Step::Progress;
        };
        let context = audio.context;
        let stream_time_base = audio.time_base;
        if unsafe { sys::avcodec_send_packet(context, packet) } < 0 {
            return Step::Progress;
        }
        loop {
            let received = unsafe { sys::avcodec_receive_frame(context, frame) };
            if received < 0 {
                break;
            }
            if let Some((samples, sample_rate)) = frame_to_stereo_f32(frame) {
                if self.audio_anchor_pending
                    && self.pending_audio.is_empty()
                    && self.pending_audio_pts_us.is_none()
                {
                    let packet_pts = unsafe { (*packet).pts };
                    self.pending_audio_pts_us = Some(effective_audio_pts_us(
                        frame,
                        packet_pts,
                        stream_time_base,
                        sample_rate,
                    ));
                    if std::env::var_os("TD_TRACE").is_some() {
                        eprintln!(
                            "[ffmpeg] audio origin pts={}us sample_rate={sample_rate}",
                            self.pending_audio_pts_us.unwrap_or_default()
                        );
                    }
                }
                self.shared.audio.set_sample_rate(sample_rate);
                // 上一轮的 PCM 一定已经写完才会走到这里（见 step 第 1 步），所以直接续写。
                self.pending_audio.extend_from_slice(&samples);
                self.pending_audio_at = 0;
            } else if std::env::var_os("TD_TRACE").is_some() {
                static UNSUPPORTED: std::sync::atomic::AtomicUsize =
                    std::sync::atomic::AtomicUsize::new(0);
                if UNSUPPORTED.fetch_add(1, Ordering::Relaxed) < 3 {
                    unsafe {
                        eprintln!(
                            "[ffmpeg] 音频帧无法转换：format={} channels={} rate={} samples={}",
                            (*frame).format,
                            (*frame).ch_layout.nb_channels,
                            (*frame).sample_rate,
                            (*frame).nb_samples
                        );
                    }
                }
            }
            unsafe { sys::av_frame_unref(frame) };
        }
        Step::Progress
    }

    /// 解一个字幕包，产出文本 cue 写进共享清单。
    fn decode_subtitle_packet(&mut self, _stream_index: usize, packet_pts_ms: i64) -> Step {
        let Some(session) = self.session.as_mut() else {
            return Step::Progress;
        };
        let packet = session.packet;
        let Some(subtitle) = session.subtitle.as_mut() else {
            return Step::Progress;
        };
        let decoded = unsafe {
            decode_subtitle_packet(subtitle.context, packet, packet_pts_ms, subtitle.ass)
        };
        if !decoded.ass_raw.is_empty() {
            // ASS/SSA：保留原始事件行（样式名/边距/标签），只取当前时间附近的。
            let now = self.shared.position_ms();
            let mut ass = lock_mutex(&self.shared.ass);
            for raw in decoded.ass_raw {
                let Some(line) = ass_dialogue_line(&raw.raw, raw.start_ms, raw.end_ms) else {
                    continue;
                };
                let (continuous_animation, fade_in_end_ms, fade_out_start_ms) =
                    ass_event_animation(&raw.raw, raw.start_ms, raw.end_ms);
                ass.events.push(AssEvent {
                    start_ms: raw.start_ms,
                    end_ms: raw.end_ms,
                    continuous_animation,
                    fade_in_end_ms,
                    fade_out_start_ms,
                    line,
                });
            }
            ass.events.sort_by_key(|event| event.start_ms);
            ass.events.retain(|event| event.end_ms + 5_000 >= now);
            if ass.events.len() > MAX_ASS_EVENTS {
                let drop_count = ass.events.len() - MAX_ASS_EVENTS;
                ass.events.drain(..drop_count);
            }
            // 追加事件不 bump revision：渲染线程按「当前激活事件集合」判断是否需要重绘，
            // 长字幕期间读到后面的新事件不该把正在显示的这一屏反复重渲。
        }
        if decoded.cues.is_empty() {
            return Step::Progress;
        }
        let now = self.shared.position_ms();
        let mut shared_cues = lock_mutex(&self.shared.cues);
        shared_cues.extend(decoded.cues);
        shared_cues.sort_by_key(|cue| cue.start_ms);
        // 只留当前位置附近，别让长片的字幕表无限增长。
        shared_cues.retain(|cue| cue.end_ms + 5_000 >= now);
        if shared_cues.len() > MAX_SUBTITLE_CUES {
            let drop_count = shared_cues.len() - MAX_SUBTITLE_CUES;
            shared_cues.drain(..drop_count);
        }
        Step::Progress
    }

    /// 片尾：循环就回片头，否则钉住位置并报 EndOfStream。
    fn finish_end_of_stream(&mut self) -> Step {
        let duration = self.shared.duration_ms.load(Ordering::Relaxed);
        if self.shared.looping.load(Ordering::Relaxed) {
            if let Some(session) = self.session.as_mut() {
                let anchor_to_video = session.video_stream.is_some()
                    && !self.shared.video_unavailable.load(Ordering::Acquire);
                match session.seek(0) {
                    Ok(()) => {
                        let Some(next_epoch) = self.reserve_loop_epoch() else {
                            return Step::Progress;
                        };
                        self.reset_pending();
                        self.shared.clear_video_origin();
                        // 循环时音频源必须继续拉流：reset 会清空队列并保持未关闭，
                        // 再确保 rodio Player 处于播放态（防止上一次 EOS 让输出停在暂停）。
                        self.shared.audio.restart(anchor_to_video);
                        if let Some(player) = lock_mutex(&self.shared.audio_player)
                            .as_ref()
                            .and_then(Weak::upgrade)
                        {
                            player.play();
                        }
                        self.shared.read_ahead_ms.store(0, Ordering::Relaxed);
                        self.shared.video_pts_ms.store(0, Ordering::Relaxed);
                        self.shared.video_eos_done.store(false, Ordering::Relaxed);
                        self.mailbox.send(VideoMsg::Seek { epoch: next_epoch });
                        lock_mutex(&self.shared.clock).set_position(0);
                        lock_mutex(&self.shared.cues).clear();
                        {
                            let mut ass = lock_mutex(&self.shared.ass);
                            ass.events.clear();
                            ass.revision = ass.revision.wrapping_add(1);
                        }
                        return Step::Progress;
                    }
                    Err(error) => self.shared.push_event(PlayerEvent::Error(error)),
                }
            }
        }
        self.shared.ended.store(true, Ordering::Relaxed);
        self.shared.audio.finish();
        {
            let mut clock = lock_mutex(&self.shared.clock);
            clock.set_position(duration);
            clock.pause();
        }
        self.shared.push_event(PlayerEvent::EndOfStream);
        Step::EndOfStream
    }

    /// 循环回片头时独占推进视频代次；若 UI 同时发起了 seek，则让命令先在下一轮处理。
    fn reserve_loop_epoch(&mut self) -> Option<u32> {
        let next = self.epoch.wrapping_add(1);
        self.shared
            .video_epoch
            .compare_exchange(self.epoch, next, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| {
                self.epoch = next;
                next
            })
    }
}

/// 视频线程解出但还没到发布时机的帧：图像 + pts + 解码时的视频代次。
/// 待发布的一帧：SDR 是 egui 纹理帧，HDR 是桌面 wgpu 源帧（16-bit 源编码 RGB）。
enum DecodedFrame {
    Sdr(Arc<ColorImage>),
    Hdr(Arc<HdrFrame>),
}

struct PendingFrame {
    frame: DecodedFrame,
    pts_ms: i64,
    epoch: u32,
}

/// 视频解码线程：独占视频解码链，按 pts 出帧。
struct VideoWorker {
    shared: Arc<Shared>,
    mailbox: Arc<VideoMailbox>,
    /// 降级成功后向解封装线程请求回关键帧重启。
    commands: Sender<WorkerCommand>,
    task: Option<VideoTask>,
    /// 已解出但还没到点的视频帧（图像 + pts）。
    pending_video: Option<PendingFrame>,
    /// 本次装载是否已经发布过视频帧。
    ///
    /// 用来判断「首帧落后」：硬解首帧要 2~3 秒才出来、起播时下载也常常还没跟上，
    /// 这期间时钟已经走了，首帧会落后一两秒。若按常规规则当「太晚」丢掉，之后每帧
    /// 都追不上，画面永远出不来（真机实测）。首帧改为把时钟拉回它的 pts。
    first_publish: bool,
    /// 片尾 drain 已经处理过。
    drained: bool,
    /// 当前视频代次（Attach / Seek 时更新）：drain 出的帧按它打标。
    epoch: u32,
    /// 直出模式下还没到点的下一包（按 dts 控速，见 surface_packet_due）。
    #[cfg(target_os = "android")]
    surface_next: Option<VideoPacket>,
    /// 预滚阶段已经送进解码器的包数（见 SURFACE_PREROLL_MIN_PACKETS）。
    #[cfg(target_os = "android")]
    surface_preroll_sent: u32,
    /// 安卓直出：已解出、等播放时钟到点才交给 Surface 的帧（按 pts 升序）。
    ///
    /// 不能收到一帧就立刻 `release_buffer(render=1)`：解码器比时钟提前 40–150ms 出帧，
    /// 这些未来帧堆在 BufferQueue 里被 SurfaceTexture 提前 latch，视频就跑到音频前面
    /// （MKV 24fps 实测提前 40–55ms，加上预滚额外上屏的一帧约有 90ms 音画差）。
    #[cfg(target_os = "android")]
    pending_surface: std::collections::VecDeque<PendingSurfaceFrame>,
}

#[cfg(target_os = "android")]
struct PendingSurfaceFrame {
    /// `av_frame_clone` 出来的独立引用：持有 MediaCodec 输出缓冲直到真正上屏。
    frame: *mut sys::AVFrame,
    pts_ms: i64,
    epoch: u32,
}

/// 安卓直出：解码器吐出的当前帧先入队；只有首帧立即上屏建立预览 / 首帧信号，
/// 其余等到播放时钟走到它的 pts 再 `render=1`。暂停 / 预滚期间多解出来的帧直接
/// 不渲染归还，避免它们在 SurfaceTexture 队列里提前上屏。
#[cfg(target_os = "android")]
fn queue_surface_frame(
    frame: *mut sys::AVFrame,
    pts_ms: i64,
    epoch: u32,
    shared: &Shared,
    first_publish: &mut bool,
    pending: &mut std::collections::VecDeque<PendingSurfaceFrame>,
) -> Result<(), String> {
    let current = epoch == shared.video_epoch.load(Ordering::Relaxed);
    if !current || !*first_publish {
        // 首帧（或已发起新 seek 后的旧代次帧）：前者立即上屏并让时钟对齐它的 pts，
        // 后者由 release_surface_frame 按代次 render=0 归还。
        return release_surface_frame(frame, pts_ms, first_publish, shared, epoch).map(|_| ());
    }
    if !shared.clock_playing() {
        return discard_surface_frame(frame);
    }
    let cloned = unsafe { sys::av_frame_clone(frame) };
    if cloned.is_null() {
        return Err("复制 Surface 帧失败".into());
    }
    pending.push_back(PendingSurfaceFrame {
        frame: cloned,
        pts_ms,
        epoch,
    });
    Ok(())
}

impl Drop for VideoWorker {
    fn drop(&mut self) {
        #[cfg(target_os = "android")]
        self.discard_pending_surface();
    }
}

impl VideoWorker {
    fn new(
        shared: Arc<Shared>,
        mailbox: Arc<VideoMailbox>,
        commands: Sender<WorkerCommand>,
    ) -> Self {
        Self {
            shared,
            mailbox,
            commands,
            task: None,
            pending_video: None,
            first_publish: false,
            drained: false,
            epoch: 0,
            #[cfg(target_os = "android")]
            surface_next: None,
            #[cfg(target_os = "android")]
            surface_preroll_sent: 0,
            #[cfg(target_os = "android")]
            pending_surface: std::collections::VecDeque::new(),
        }
    }

    fn run(mut self) {
        loop {
            // 播放器正在 Drop：直接退出，不等邮箱关闭（见 FFmpegPlayer::drop）。
            if self.shared.abort.load(Ordering::SeqCst) {
                return;
            }
            self.flush_surface_send();
            self.publish_due();
            #[cfg(target_os = "android")]
            self.release_due_surface_frames();
            if self.hardware_stall_expired() {
                let packets = self
                    .task
                    .as_ref()
                    .map(|task| task.decoder.empty_runs)
                    .unwrap_or(0);
                eprintln!(
                    "[ffmpeg] 硬解 {packets} 包 / {:.1}s 无可用输出，降级软解",
                    HARDWARE_FRAME_TIMEOUT.as_secs_f32()
                );
                self.rebuild_as_software();
                continue;
            }
            // Surface 直出：解码位置不能超前播放位置太多，否则整段帧一次性交给
            // Surface 队列，画面会跑到声音前面。解码节流期间照样响应控制消息。
            if self.shared.surface_mode.load(Ordering::Relaxed)
                && self.first_publish
                && self.shared.clock_playing()
            {
                let ahead =
                    self.shared.video_pts_ms.load(Ordering::Relaxed) - self.shared.position_ms();
                if ahead > SURFACE_DECODE_AHEAD_MS {
                    match self.mailbox.take_control() {
                        Some(message) => {
                            if !self.handle(message) {
                                return;
                            }
                        }
                        None => thread::sleep(VIDEO_POLL),
                    }
                    continue;
                }
            }
            // 解码节流：手上有「还没到点」的帧时先别取新包。
            //
            // 解封装线程会一次把一秒左右的包推进邮箱；如果全解完，单槽里只剩最后一帧，
            // 中间的帧全被覆盖丢掉，画面就变成一跳一跳（4K 硬解一次还能连吐多帧）。
            // 等手上的帧到点再解下一包，出帧节奏才跟显示节奏一致。
            let pacing = match self.pending_video.as_ref() {
                None => false,
                Some(frame) => {
                    let ahead = frame.pts_ms - self.shared.position_ms();
                    !(self.shared.clock_playing() || self.shared.preroll.load(Ordering::Relaxed))
                        || ahead > PRESENT_LEAD_MS
                }
            };
            if pacing {
                // 节流期间也要能立刻响应 seek / 卸载：只取控制消息，不取视频包。
                match self.mailbox.take_control() {
                    Some(message) => {
                        if !self.handle(message) {
                            return;
                        }
                    }
                    None => thread::sleep(VIDEO_POLL),
                }
                continue;
            }
            // 直出：手上这包还没到点时不取新包——取过来就必须立刻解掉（不能乱序），
            // 等于没控速。等它到点的这段时间只处理控制消息。
            #[cfg(target_os = "android")]
            if self.surface_next.is_some() {
                match self.mailbox.take_control() {
                    Some(message) => {
                        if !self.handle(message) {
                            return;
                        }
                    }
                    None => thread::sleep(VIDEO_POLL),
                }
                continue;
            }
            let wait = if self.pending_video.is_some() {
                VIDEO_POLL
            } else {
                COMMAND_WAIT
            };
            if let Some(message) = self.mailbox.recv(wait) {
                if !self.handle(message) {
                    return;
                }
            }
        }
    }

    /// 处理一条消息；返回 false 表示视频线程退出。
    fn handle(&mut self, message: VideoMsg) -> bool {
        match message {
            VideoMsg::Shutdown => return false,
            VideoMsg::Attach(task) => {
                #[cfg(target_os = "android")]
                self.discard_pending_surface();
                self.task = Some(*task);
                self.pending_video = None;
                self.first_publish = false;
                self.drained = false;
                self.epoch = self.shared.video_epoch.load(Ordering::Acquire);
                #[cfg(target_os = "android")]
                {
                    self.surface_next = None;
                    self.surface_preroll_sent = 0;
                }
                self.shared.video_pts_ms.store(0, Ordering::Relaxed);
                self.shared.video_eos_done.store(false, Ordering::Relaxed);
            }
            VideoMsg::Packet(packet) => self.handle_video_packet(*packet),
            VideoMsg::Seek { epoch } => {
                #[cfg(target_os = "android")]
                self.discard_pending_surface();
                self.epoch = epoch;
                self.flush_decoder();
                self.pending_video = None;
                self.first_publish = false;
                self.drained = false;
                #[cfg(target_os = "android")]
                {
                    self.surface_next = None;
                    self.surface_preroll_sent = 0;
                }
            }
            VideoMsg::Resync => {
                #[cfg(target_os = "android")]
                self.discard_pending_surface();
                self.flush_decoder();
                self.pending_video = None;
                #[cfg(target_os = "android")]
                {
                    self.surface_next = None;
                    self.surface_preroll_sent = 0;
                }
            }
            VideoMsg::Drain => self.drain(),
            VideoMsg::Detach => {
                #[cfg(target_os = "android")]
                self.discard_pending_surface();
                self.task = None;
                self.pending_video = None;
                self.drained = false;
                #[cfg(target_os = "android")]
                {
                    self.surface_next = None;
                    self.surface_preroll_sent = 0;
                }
            }
        }
        true
    }

    /// 硬解已积压足够数据却持续没有可用输出时，解封装线程早已因预读上限停手，
    /// 不再有新包触发 decode_packet 里的超时检查；这里补一个独立的空闲检查。
    fn hardware_stall_expired(&self) -> bool {
        let Some(task) = self.task.as_ref() else {
            return false;
        };
        if !task.decoder.hardware {
            return false;
        }
        let Some(since) = task.decoder.stall_since else {
            return false;
        };
        if since.elapsed() < HARDWARE_FRAME_TIMEOUT {
            return false;
        }
        let position = self.shared.position_ms();
        let buffered_ahead = self
            .shared
            .read_ahead_ms
            .load(Ordering::Relaxed)
            .saturating_sub(position);
        buffered_ahead >= READ_AHEAD_LIMIT_MS.saturating_sub(100)
    }

    /// 把到点的直出帧按 pts 顺序交给 Surface。调用点在视频线程主循环每轮开头。
    #[cfg(target_os = "android")]
    fn release_due_surface_frames(&mut self) {
        let now = self.shared.position_ms();
        let playing = self.shared.clock_playing();
        while self
            .pending_surface
            .front()
            .is_some_and(|head| head.pts_ms <= now || !playing)
        {
            let Some(head) = self.pending_surface.pop_front() else {
                break;
            };
            let mut frame = head.frame;
            let result = if playing && head.epoch == self.shared.video_epoch.load(Ordering::Relaxed)
            {
                release_surface_frame(
                    frame,
                    head.pts_ms,
                    &mut self.first_publish,
                    &self.shared,
                    head.epoch,
                )
                .map(|_| ())
            } else {
                discard_surface_frame(frame)
            };
            if let Err(error) = result {
                self.shared.push_event(PlayerEvent::Notice(error));
            }
            unsafe { sys::av_frame_free(&mut frame) };
        }
        if self.drained && self.pending_surface.is_empty() {
            self.shared.video_eos_done.store(true, Ordering::Relaxed);
        }
    }

    /// 立即归还所有等待上屏的克隆帧，render=0（seek / 卸载 / 重同步 / 切软解）。
    #[cfg(target_os = "android")]
    fn discard_pending_surface(&mut self) {
        while let Some(mut head) = self.pending_surface.pop_front() {
            if let Err(error) = discard_surface_frame(head.frame) {
                self.shared.push_event(PlayerEvent::Notice(error));
            }
            unsafe { sys::av_frame_free(&mut head.frame) };
        }
    }

    /// 直出模式按 pts 送包：到点才送，避免解码器一口气把未来的帧交给 Surface 队列。
    fn flush_surface_send(&mut self) {
        #[cfg(target_os = "android")]
        {
            let Some(packet) = self.surface_next.take() else {
                return;
            };
            // 暂停 / 未起播时先留着，恢复播放后再按 dts 送。
            if !(self.shared.clock_playing() || self.shared.preroll.load(Ordering::Relaxed)) {
                self.surface_next = Some(packet);
                return;
            }
            let due = surface_packet_due(
                packet.dts_ms,
                self.shared.position_ms(),
                self.first_publish,
                self.surface_preroll_sent,
            );
            if !due {
                self.surface_next = Some(packet);
                return;
            }
            if !self.first_publish {
                self.surface_preroll_sent = self.surface_preroll_sent.saturating_add(1);
            }
            self.decode_packet(&packet);
        }
    }

    /// 收到视频包：直出模式先按 pts 排队，其余直接送解码器。
    fn handle_video_packet(&mut self, packet: VideoPacket) {
        #[cfg(target_os = "android")]
        if self.shared.surface_mode.load(Ordering::Relaxed) {
            // 槽里还有没到点的包：先把它送掉（顺序不能乱），再收新的。
            if let Some(previous) = self.surface_next.take() {
                self.decode_packet(&previous);
            }
            self.surface_next = Some(packet);
            return;
        }
        self.decode_packet(&packet);
    }

    /// 待发布帧按 pts 出帧（不出提前帧，也不积压多帧）。
    fn publish_due(&mut self) {
        let Some(frame) = self.pending_video.take() else {
            return;
        };
        // 旧代次的帧（seek / 装载之前解的）一律丢弃：松手等帧的判定只看当前代次。
        if frame.epoch != self.shared.video_epoch.load(Ordering::Relaxed) {
            return;
        }
        let PendingFrame {
            frame,
            pts_ms,
            epoch,
        } = frame;
        // 暂停 / 未起播时帧先留着，恢复播放后再按 pts 出（松手等帧会打开 preroll）。
        if !(self.shared.clock_playing() || self.shared.preroll.load(Ordering::Relaxed)) {
            self.pending_video = Some(PendingFrame {
                frame,
                pts_ms,
                epoch,
            });
            return;
        }
        // 首帧（含 seek 后的第一帧）不等时钟，直接对齐时钟后发布。
        //
        // 「等时钟到点才发布」会和「等首帧才起播」互相等待：预滚期间时钟是停的，
        // 而首帧 pts 通常 > 0，于是它永远「太早」发不出去，预滚只能等超时；
        // 反过来若超时先起播，首帧又可能落后一大截被判「太晚」丢掉。真机与
        // 桌面测试都撞上过这两种情况。先把时钟钉到首帧的 pts 再发布，两头都解开。
        if !self.first_publish {
            lock_mutex(&self.shared.clock).set_position(pts_ms);
            if self.shared.publish_decoded(frame, epoch) {
                self.first_publish = true;
                self.shared.note_video_origin(epoch, pts_ms);
            }
            return;
        }
        let now = self.shared.position_ms();
        if pts_ms > now + PRESENT_LEAD_MS {
            self.pending_video = Some(PendingFrame {
                frame,
                pts_ms,
                epoch,
            });
            return;
        }
        // 迟到也发：画面已经饿了 STARVE_MS 没更新时，宁可晚一点也要出帧，
        // 否则视频输出相对音频时钟有固定延迟（MediaCodec 管线）时会一帧不出、定格。
        if pts_ms >= now - MAX_FRAME_LAG_MS || publish_starved() {
            let _ = self.shared.publish_decoded(frame, epoch);
        }
    }

    /// 送一个视频包并收帧；收到的帧按 pts 放进待发布槽。
    fn decode_packet(&mut self, packet: &VideoPacket) {
        let Some(task) = self.task.as_mut() else {
            return;
        };
        if task.decoder.context.is_null() || packet.packet.is_null() {
            return;
        }
        let context = task.decoder.context;
        let frame = task.decoder.frame;
        let time_base = task.time_base;
        let output_size = *lock_mutex(&self.shared.output_size);
        let epoch = packet.epoch;
        // 已经发起了更新的 seek / 装载：旧代次的包直接丢掉，别喂给解码器。
        if epoch != self.shared.video_epoch.load(Ordering::Relaxed) {
            return;
        }
        let mut fallback = false;

        let mut sent = unsafe { sys::avcodec_send_packet(context, packet.packet) };
        if sent == sys::AVERROR_EOF {
            // 片尾已经 flush 过（Drain）之后又收到包：解码器处于 EOF，不再收包。
            // 这不是硬解坏了，绝不能因此降级软解（否则循环播放会掉到 CPU 路径）。
            return;
        }
        if sent == sys::AVERROR(sys::EAGAIN) {
            // 解码器输入队列短暂满了（Surface 直出时由 BufferQueue 背压）：等一会儿再送
            // 同一个包。丢包会让后面的参考帧全错，所以宁可在这里等。
            for _ in 0..100 {
                thread::sleep(Duration::from_millis(1));
                sent = unsafe { sys::avcodec_send_packet(context, packet.packet) };
                if sent != sys::AVERROR(sys::EAGAIN) {
                    break;
                }
            }
        }
        if sent < 0 {
            // 送包失败也要计入「限时降级」：硬解不支持该编码时这里是直接报错的
            // （例如 AV1 硬解 rc=-40 Function not implemented），不会走到下面的
            // 「收不到帧」判断，不在这里兜住就永远不会降级。
            if task.decoder.hardware {
                static SEND_ERRS: std::sync::atomic::AtomicUsize =
                    std::sync::atomic::AtomicUsize::new(0);
                if SEND_ERRS.fetch_add(1, Ordering::Relaxed) < 4 {
                    eprintln!("[ffmpeg] 送包失败 rc={sent}：{}", error_text(sent));
                }
                // 连续送包失败说明该编码的硬解根本不受支持（AV1 常见），这种是硬伤，
                // 累计几次就地降级；时间兜底只用来兜间歇性失败。
                // AVERROR_EXTERNAL 是 MediaCodec 的硬失败（如 10bit 4K HEVC 的
                // dequeue status=-10000），后面不会恢复，立刻降级，不等 8 次 / 4s 黑屏。
                task.decoder.empty_runs += 1;
                task.decoder.stall_since.get_or_insert_with(Instant::now);
                let fatal = sent == sys::AVERROR_EXTERNAL;
                if fatal || task.decoder.empty_runs >= 8 {
                    fallback = true;
                }
            }
            if fallback {
                self.rebuild_as_software();
            }
            return;
        }

        let mut got_frame = false;
        let mut hardware_output_ok = false;
        loop {
            let received = unsafe { sys::avcodec_receive_frame(context, frame) };
            if received < 0 {
                // EAGAIN 只是「解码器暂时没帧」，属于正常节流，不当作错误；只有真实
                // 解码错误才提示用户（硬解不支持时在这里暴露）。
                if received != sys::AVERROR(sys::EAGAIN) && received != sys::AVERROR_EOF {
                    self.shared.push_event(PlayerEvent::Notice(format!(
                        "视频解码出错：{}",
                        error_text(received)
                    )));
                }
                break;
            }
            got_frame = true;
            let frame_pts = unsafe { (*frame).pts };
            let pts_ms = if frame_pts >= 0 {
                pts_to_ms(frame_pts, time_base)
            } else {
                packet.pts_ms
            };
            // 已经落后时钟超过 MAX_FRAME_LAG_MS 的帧注定会被丢：在 sws 转换前就丢，
            // 4K 下每帧省 ~15ms，播放才能追上时钟（真机实测转换后再丢导致几乎不出帧）。
            self.shared.video_pts_ms.store(pts_ms, Ordering::Relaxed);
            // Android 直出：帧在 Surface 里，交给 SurfaceTexture 上屏即可，没有 CPU 图像。
            // 这里必须每帧都 release（否则 MediaCodec 的 buffer 不归还、解码停摆），迟到
            // 的帧也照发——直出的背压由 BufferQueue 自己控制，不需要我们在 CPU 侧丢帧。
            #[cfg(target_os = "android")]
            if is_mediacodec_frame(frame) {
                match queue_surface_frame(
                    frame,
                    pts_ms,
                    epoch,
                    &self.shared,
                    &mut self.first_publish,
                    &mut self.pending_surface,
                ) {
                    Ok(()) => hardware_output_ok = true,
                    Err(error) => self.shared.push_event(PlayerEvent::Notice(error)),
                }
                unsafe { sys::av_frame_unref(frame) };
                continue;
            }
            // 解码过程中 UI 又发起了新的 seek：这一帧作废（直出帧上面已按代次 render=0 归还）。
            if epoch != self.shared.video_epoch.load(Ordering::Relaxed) {
                hardware_output_ok = true;
                unsafe { sys::av_frame_unref(frame) };
                continue;
            }
            let lag_ms = self.shared.position_ms() - pts_ms;
            if self.first_publish && lag_ms > MAX_FRAME_LAG_MS && !publish_starved() {
                HDR_LAG_DROPS.fetch_add(1, Ordering::Relaxed);
                hardware_output_ok = true;
                unsafe { sys::av_frame_unref(frame) };
                continue;
            }
            let decode_out_started = Instant::now();
            let decoded = task.decoder.decode_output(frame, output_size);
            if std::env::var_os("TD_MEDIA_PERF").is_some() {
                static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                static TOTAL_NS: std::sync::atomic::AtomicU64 =
                    std::sync::atomic::AtomicU64::new(0);
                let count = COUNT.fetch_add(1, Ordering::Relaxed) + 1;
                let elapsed = decode_out_started.elapsed().as_nanos() as u64;
                let total = TOTAL_NS.fetch_add(elapsed, Ordering::Relaxed) + elapsed;
                if count % 60 == 0 {
                    eprintln!(
                        "[hdr-perf] decode_output avg={:.2}ms n={count}",
                        total as f64 / count as f64 / 1_000_000.0
                    );
                }
            }
            match decoded {
                Ok(image) => {
                    hardware_output_ok = true;
                    // MediaCodec 一次 receive 可能连吐多帧；单槽直接覆盖会把还没发布的帧
                    // 整批丢掉（真机 480 帧只发布 7 帧）。覆盖前先把到点的旧帧发出去。
                    if let Some(old) = self.pending_video.take() {
                        let PendingFrame {
                            frame: old_image,
                            pts_ms: old_pts,
                            epoch: old_epoch,
                        } = old;
                        let now = self.shared.position_ms();
                        if old_epoch == epoch {
                            if !self.first_publish {
                                lock_mutex(&self.shared.clock).set_position(old_pts);
                                if self.shared.publish_decoded(old_image, old_epoch) {
                                    self.first_publish = true;
                                    self.shared.note_video_origin(old_epoch, old_pts);
                                }
                            } else if old_pts >= now - MAX_FRAME_LAG_MS || publish_starved() {
                                // 一次 receive 连吐多帧（B 帧重排 / MediaCodec 输出突发）时，
                                // 旧帧即使比呈现提前量稍早也不能丢：丢掉会变成 60fps 源只出
                                // 约 22fps（真机 1908×3816 HLG 60fps 卡顿根因）。这里直接发布，
                                // 让 UI 的帧槽取走；超前量最多一次解码突发（几十 ms），正常
                                // 单帧路径仍由 publish_due 按 PRESENT_LEAD_MS 节流。
                                // 突发内若旧帧还没到点，先按呈现提前量等它到点再发布：
                                // 连续把多帧塞进单槽会互相覆盖，UI 仍只看到约一半的帧。
                                if old_pts > now + PRESENT_LEAD_MS
                                    && (self.shared.clock_playing()
                                        || self.shared.preroll.load(Ordering::Relaxed))
                                {
                                    let wait_ms =
                                        (old_pts - now - PRESENT_LEAD_MS).clamp(1, 34) as u64;
                                    thread::sleep(Duration::from_millis(wait_ms));
                                }
                                HDR_OVERWRITE_PUBLISHED.fetch_add(1, Ordering::Relaxed);
                                let _ = self.shared.publish_decoded(old_image, old_epoch);
                            }
                            if old_pts < now - MAX_FRAME_LAG_MS && !publish_starved() {
                                HDR_OVERWRITE_DROPPED.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                    self.pending_video = Some(PendingFrame {
                        frame: image,
                        pts_ms,
                        epoch,
                    });
                }
                Err(error) => {
                    static ERRORS: std::sync::atomic::AtomicUsize =
                        std::sync::atomic::AtomicUsize::new(0);
                    if ERRORS.fetch_add(1, Ordering::Relaxed) < 3 {
                        self.shared.push_event(PlayerEvent::Notice(error));
                    }
                }
            }
            unsafe { sys::av_frame_unref(frame) };
        }

        // 硬解自动降级：某些 GPU 会「送包成功但一帧都收不到」（例如本机 AV1 硬解、
        // 或 12bit 内容走硬解），限时无输出就换软解重建，否则整段视频黑屏。
        if task.decoder.hardware {
            if hardware_output_ok {
                task.decoder.empty_runs = 0;
                task.decoder.stall_since = None;
            } else {
                task.decoder.empty_runs += 1;
                // 连续收到帧却都转换失败，说明硬解输出路径不可用，3 帧即可降级；
                // 纯 EAGAIN / 无帧仍按时长兜底，避免误伤 MediaCodec 预滚。
                let since = *task.decoder.stall_since.get_or_insert_with(Instant::now);
                let output_failed = got_frame && task.decoder.empty_runs >= 3;
                if output_failed || since.elapsed() >= HARDWARE_FRAME_TIMEOUT {
                    eprintln!(
                        "[ffmpeg] 硬解 {} 包 / {:.1}s 无可用输出，降级软解",
                        task.decoder.empty_runs,
                        since.elapsed().as_secs_f32()
                    );
                    fallback = true;
                }
            }
        }
        if fallback {
            self.rebuild_as_software();
        }
    }

    fn flush_decoder(&mut self) {
        let Some(task) = self.task.as_mut() else {
            return;
        };
        if !task.decoder.context.is_null() {
            unsafe { sys::avcodec_flush_buffers(task.decoder.context) };
        }
        // seek / 重对齐后「多久没收到帧」必须重新计时：否则跳到还没下载的区间、
        // 等数据的那几分钟会被算进「硬解限时无帧」，数据一到就误判硬解坏掉、
        // 白降软解（真机：拖到未下载区后立刻打印「硬解 4 包 / 145.4s 无帧」）。
        task.decoder.empty_runs = 0;
        task.decoder.stall_since = None;
    }

    /// 片尾：把解码器里的延迟帧解完，然后把最后一帧发掉，最后告知解封装线程。
    fn drain(&mut self) {
        if self.drained {
            self.shared.video_eos_done.store(true, Ordering::Relaxed);
            return;
        }
        self.drained = true;
        let epoch = self.epoch;
        #[cfg(target_os = "android")]
        if let Some(packet) = self.surface_next.take() {
            self.decode_packet(&packet);
        }
        if let Some(task) = self.task.as_mut() {
            let context = task.decoder.context;
            let frame = task.decoder.frame;
            if !context.is_null() && !frame.is_null() {
                unsafe { sys::avcodec_send_packet(context, ptr::null()) };
                loop {
                    let received = unsafe { sys::avcodec_receive_frame(context, frame) };
                    if received < 0 {
                        break;
                    }
                    let frame_pts = unsafe { (*frame).pts };
                    let pts_ms = if frame_pts >= 0 {
                        pts_to_ms(frame_pts, task.time_base)
                    } else {
                        0
                    };
                    #[cfg(target_os = "android")]
                    if is_mediacodec_frame(frame) {
                        if let Err(error) = queue_surface_frame(
                            frame,
                            pts_ms,
                            epoch,
                            &self.shared,
                            &mut self.first_publish,
                            &mut self.pending_surface,
                        ) {
                            self.shared.push_event(PlayerEvent::Notice(error));
                        }
                        unsafe { sys::av_frame_unref(frame) };
                        continue;
                    }
                    // 已经发起了新的 seek：旧代次的延迟帧作废。
                    if epoch != self.shared.video_epoch.load(Ordering::Relaxed) {
                        unsafe { sys::av_frame_unref(frame) };
                        continue;
                    }
                    let output_size = *lock_mutex(&self.shared.output_size);
                    match task.decoder.decode_output(frame, output_size) {
                        Ok(image) => {
                            self.pending_video = Some(PendingFrame {
                                frame: image,
                                pts_ms,
                                epoch,
                            })
                        }
                        Err(error) => self.shared.push_event(PlayerEvent::Notice(error)),
                    }
                    unsafe { sys::av_frame_unref(frame) };
                }
            }
        }
        // 片尾剩下的最后一帧直接发掉（不再等时钟，反正后面不会再有新帧）。
        if let Some(frame) = self.pending_video.take() {
            if frame.epoch == self.shared.video_epoch.load(Ordering::Relaxed) {
                if !self.first_publish {
                    lock_mutex(&self.shared.clock).set_position(frame.pts_ms);
                }
                if self.shared.publish_decoded(frame.frame, frame.epoch) {
                    if !self.first_publish {
                        self.first_publish = true;
                        self.shared.note_video_origin(frame.epoch, frame.pts_ms);
                    }
                }
            }
        }
        // 直出：drain 出的帧可能还在等时钟到点，等队列释放完由
        // release_due_surface_frames 置位；CPU 路径没有等待队列，仍在这里置位。
        #[cfg(target_os = "android")]
        let waiting_surface = !self.pending_surface.is_empty();
        #[cfg(not(target_os = "android"))]
        let waiting_surface = false;
        if !waiting_surface {
            self.shared.video_eos_done.store(true, Ordering::Relaxed);
        }
    }

    /// 把当前视频解码器重建成软解（硬解对该流不可用时调用）。
    fn rebuild_as_software(&mut self) {
        #[cfg(target_os = "android")]
        self.discard_pending_surface();
        let Some(task) = self.task.as_mut() else {
            return;
        };
        if task.decoder.context.is_null() {
            return;
        }
        let context = match open_software_video_decoder(task.params) {
            Ok(context) => context,
            Err(error) => {
                eprintln!("[ffmpeg] 重建软解解码器失败：{error}");
                self.shared
                    .push_event(PlayerEvent::Error(format!("切换软解失败：{error}")));
                return;
            }
        };
        let frame = unsafe { sys::av_frame_alloc() };
        if frame.is_null() {
            let mut owned = context;
            unsafe { sys::avcodec_free_context(&mut owned) };
            return;
        }
        unsafe {
            (*context).pkt_timebase = task.time_base;
        }
        eprintln!("[ffmpeg] 已重建为软解解码器");
        // 软解出的是系统内存帧：必须同时把输出路径从 MediaCodec 直出切回 CPU 帧。
        // 只换解码器不清这个标志，播放会话仍按 surface_mode 走外部纹理、pull_frame
        // 永远返回 None —— 帧解出来没人取，真机表现就是打印「已切换到软件解码」之后
        // 仍然黑屏零帧（QA 回合第 8 条）。
        self.shared.surface_mode.store(false, Ordering::Relaxed);
        let hdr = task.decoder.hdr;
        let hdr_wgpu = task.decoder.hdr_wgpu;
        // 旧的 VideoDecoder 在赋值时由 Drop 释放（上下文 / sws / 帧缓冲）。
        task.decoder = VideoDecoder {
            context,
            hardware: false,
            sw_frame: ptr::null_mut(),
            frame,
            empty_runs: 0,
            stall_since: None,
            sws: ptr::null_mut(),
            sws_key: None,
            hdr,
            hdr_wgpu,
            #[cfg(target_os = "android")]
            hdr_luts: None,
            hdr_sws: ptr::null_mut(),
            hdr_frame: ptr::null_mut(),
            hdr_out: None,
        };
        self.shared.push_event(PlayerEvent::Notice(
            "硬解不可用，已切换到软件解码".to_string(),
        ));
        self.pending_video = None;
        self.drained = false;
        self.first_publish = false;
        #[cfg(target_os = "android")]
        {
            self.surface_next = None;
            self.surface_preroll_sent = 0;
        }
        // 已喂给失败硬解的关键帧不会自动回来；让解封装线程回到当前播放位置所在
        // 关键帧重新喂给新软解，否则队列里只剩 P/B 帧，会永久停在「正在解码」。
        let _ = self
            .commands
            .send(WorkerCommand::RecoverVideo { epoch: self.epoch });
    }
}

/// 流的 time_base（帧 pts 换算用）。
fn session_time_base(session: &DecodeSession, stream_index: usize) -> sys::AVRational {
    unsafe {
        let streams = (*session.format).streams;
        if streams.is_null() || stream_index >= (*session.format).nb_streams as usize {
            return sys::AVRational { num: 1, den: 1000 };
        }
        let stream = *streams.add(stream_index);
        if stream.is_null() {
            sys::AVRational { num: 1, den: 1000 }
        } else {
            (*stream).time_base
        }
    }
}

/// FFmpeg 播放器。
pub struct FFmpegPlayer {
    kind: MediaKind,
    uri: Option<String>,
    state: PlayerState,
    volume: f32,
    rate: f64,
    output_size: Option<(u32, u32)>,
    video_size_cache: Option<(i32, i32)>,
    duration_cache: Option<i64>,
    position_cache: Option<i64>,
    /// 文件里的音轨 / 字幕轨（装载时由解封装结果填一次）。
    audio_tracks: Vec<TrackInfo>,
    subtitle_tracks: Vec<TrackInfo>,
    /// 当前音轨（0 起）/ 字幕轨（-1 = 关闭）。
    audio_index: i32,
    subtitle_index: i32,
    /// 是否给字幕建解码器（本地与流式会话都启用；由调用方在 load 前设置）。
    text_output: bool,
    subtitle_text_cache: Option<String>,
    shared: Arc<Shared>,
    audio_output: Option<AudioOutput>,
    /// 已经调过 `play()` 但首帧还没上屏：等 `mark_frame_presented` 再真正起播。
    pending_start: bool,
    /// 本次装载是否已经有一帧真正交给 UI 上屏（同一会话的后续播放不再等新首帧）。
    has_presented_frame: bool,
    /// 松手后的跳转正在等目标帧发布；None = 没有在等。
    held_seek: Option<HeldSeek>,
    commands: Sender<WorkerCommand>,
    worker: Option<JoinHandle<()>>,
    /// 视频线程的邮箱（解封装线程往里转发视频包，UI 线程往里送 Attach / Seek）。
    video_mailbox: Arc<VideoMailbox>,
    video_worker: Option<JoinHandle<()>>,
    /// ASS 原样渲染线程（纯 CPU，锁外渲染；只渲染当前激活事件，静态字幕复用结果）。
    ass_worker: Option<JoinHandle<()>>,
    /// 已经交给 UI 的叠加层序号：`take_subtitle_overlay` 只在有更新时返回。
    overlay_seen: u64,
    /// MediaCodec 直出用的 ANativeWindow（Android；空 = 走 CPU 转换）。
    video_surface: *mut std::ffi::c_void,
}

impl FFmpegPlayer {
    /// 建播放器。
    ///
    /// runtime_root 只为保持构造函数签名一致：FFmpeg 走链接进来的 libav*，
    /// 不需要可重定位的运行库目录，参数被忽略。
    pub fn new(kind: MediaKind, runtime_root: &Path) -> Result<Self, String> {
        let _ = runtime_root;
        let shared = Arc::new(Shared::new());
        // 登记到进程级列表：Android 切后台时 app_lifecycle 会统一暂停这些共享控制柄。
        register_live_player(&shared);
        let mailbox = Arc::new(VideoMailbox::new());
        let (sender, receiver) = mpsc::channel();
        let video_commands = sender.clone();
        // 解封装 / 音频一条线程，视频解码另一条：4K 硬解的一次收帧 + 缩放要几十毫秒，
        // 放在同一条线程里音频包读不及时，PCM 队列被抽空就是持续爆音（真机实测）。
        let worker = {
            let shared = Arc::clone(&shared);
            let mailbox = Arc::clone(&mailbox);
            thread::Builder::new()
                .name("ffmpeg-demux".to_string())
                .spawn(move || DemuxWorker::new(shared, mailbox).run(receiver))
                .map_err(|error| format!("启动解码线程失败：{error}"))?
        };
        let video_worker = {
            let shared = Arc::clone(&shared);
            let mailbox = Arc::clone(&mailbox);
            thread::Builder::new()
                .name("ffmpeg-video".to_string())
                .spawn(move || VideoWorker::new(shared, mailbox, video_commands).run())
                .map_err(|error| format!("启动视频解码线程失败：{error}"))?
        };
        let ass_worker = {
            let shared = Arc::clone(&shared);
            thread::Builder::new()
                .name("ffmpeg-ass".to_string())
                .spawn(move || ass_render_loop(shared))
                .map_err(|error| format!("启动 ASS 字幕渲染线程失败：{error}"))?
        };
        Ok(Self {
            kind,
            uri: None,
            state: PlayerState::Null,
            volume: 1.0,
            rate: 1.0,
            output_size: None,
            video_size_cache: None,
            duration_cache: None,
            position_cache: None,
            audio_tracks: Vec::new(),
            subtitle_tracks: Vec::new(),
            audio_index: -1,
            subtitle_index: -1,
            text_output: false,
            subtitle_text_cache: None,
            shared,
            audio_output: None,
            pending_start: false,
            has_presented_frame: false,
            held_seek: None,
            commands: sender,
            worker: Some(worker),
            video_mailbox: mailbox,
            video_worker: Some(video_worker),
            ass_worker: Some(ass_worker),
            overlay_seen: 0,
            video_surface: ptr::null_mut(),
        })
    }

    /// 装载媒体。打开容器在调用线程同步完成，错误能直接返回给 UI（V3）。
    pub fn load(&mut self, uri: &str) -> Result<(), String> {
        if self.worker.is_none() {
            return Err("解码线程已经退出".into());
        }
        self.unload();
        // 上一次会话可能是在 Drop 里被中断的；新会话打开前清掉中断标志。
        self.shared.abort.store(false, Ordering::Relaxed);
        *lock_mutex(&self.shared.hdr_frame) = None;
        *lock_mutex(&self.shared.hdr_info) = None;
        self.shared.hdr_published.store(false, Ordering::Release);
        self.held_seek = None;
        // 新会话换一个视频代次：上一支视频 / 上一次 seek 还没发完的帧会因代次不符被丢掉。
        self.bump_video_epoch();
        self.uri = Some(uri.to_string());
        self.state = PlayerState::Paused;
        self.audio_output = None;
        self.audio_tracks.clear();
        self.subtitle_tracks.clear();
        self.audio_index = -1;
        self.subtitle_index = -1;
        self.duration_cache = None;
        self.video_size_cache = None;
        self.subtitle_text_cache = None;
        *lock_mutex(&self.shared.tracks) = None;
        {
            // 新会话的 ASS 输入从零开始：旧轨的头/字体/事件/叠加层都不能沿用。
            let mut ass = lock_mutex(&self.shared.ass);
            ass.headers.clear();
            ass.fonts.clear();
            ass.fonts_epoch = ass.fonts_epoch.wrapping_add(1);
            ass.render_size = None;
            ass.selected = -1;
            ass.events.clear();
            ass.revision = ass.revision.wrapping_add(1);
            clear_ass_overlay(&mut ass);
        }
        self.pending_start = false;
        self.has_presented_frame = false;
        self.shared.preroll.store(false, Ordering::Relaxed);
        self.shared.first_frame.store(false, Ordering::Relaxed);
        self.shared
            .presented_epoch
            .store(u32::MAX, Ordering::Release);
        self.shared.duration_ms.store(0, Ordering::Relaxed);
        self.shared.ended.store(false, Ordering::Relaxed);
        {
            let mut clock = lock_mutex(&self.shared.clock);
            clock.set_position(0);
            clock.pause();
            clock.rate = self.rate;
        }
        self.shared.audio.set_playback_rate(self.rate);

        // 后台线程打开容器 —— **不能**在这里同步打开。
        //
        // 网络流的 `avformat_open_input` 要从 RangeServer 读字节，而字节来自 TDLib 下载，
        // 打开一次可能要等几十秒。同步做会把 UI 线程按住，真机表现就是「点视频后播放器
        // 界面一直不出来，最后系统弹出应用无响应（ANR）」。
        //
        // 打开结果通过 `Attach` 交给解码线程；轨道表 / 采样率 / 时长写进 `Shared`，
        // UI 在 `poll` 里接手（填字段、建 rodio 输出、选字幕）。
        self.shared.surface_mode.store(false, Ordering::Relaxed);
        self.shared
            .video_unavailable
            .store(false, Ordering::Release);
        // Android：全屏查看器会先请求一次直出令牌，这里取走对应的 Surface。
        #[cfg(target_os = "android")]
        let wgpu_hdr_requested = {
            let (viewer_requested, requested) = super::android_surface::take_requested_window();
            if viewer_requested {
                // 保留旧直出链路给 SDR 视频使用；HDR 解码器在 open_video 里改走 CPU 可读帧 → wgpu。
                if !requested.is_null() {
                    self.video_surface = requested;
                }
            }
            viewer_requested
        };
        #[cfg(not(target_os = "android"))]
        let wgpu_hdr_requested = self.kind == MediaKind::Video;
        let commands = self.commands.clone();
        let shared = Arc::clone(&self.shared);
        let mailbox = Arc::clone(&self.video_mailbox);
        let uri_owned = uri.to_string();
        let kind = self.kind;
        let enable_subtitles = self.text_output;
        // 裸指针不能跨线程捕获（Send）：按整数带进后台线程，用的时候再转回指针。
        let surface = self.video_surface as usize;
        std::thread::spawn(move || {
            let mut session = match DecodeSession::open(
                &uri_owned,
                surface as *mut std::ffi::c_void,
                Arc::clone(&shared),
                enable_subtitles,
                wgpu_hdr_requested,
            ) {
                Ok(session) => session,
                Err(error) => {
                    shared.push_event(PlayerEvent::Error(error));
                    return;
                }
            };
            if kind == MediaKind::Audio && session.audio.is_none() {
                shared.push_event(PlayerEvent::Error("文件里没有可播放的音频轨".into()));
                return;
            }
            if kind == MediaKind::Video {
                let has_video = session.video.is_some();
                shared
                    .video_unavailable
                    .store(!has_video, Ordering::Release);
                if !has_video {
                    if session.audio.is_none() {
                        shared.push_event(PlayerEvent::Error("文件里没有可播放的音视频轨".into()));
                        return;
                    }
                    let message = if session.video_stream.is_some() {
                        "视频解码器不可用，仅播放声音"
                    } else {
                        "这个媒体没有视频轨，只有声音"
                    };
                    shared.push_event(PlayerEvent::Notice(message.into()));
                } else if !session.audio_tracks.is_empty() && session.audio.is_none() {
                    shared.push_event(PlayerEvent::Notice(
                        "音轨解码器不可用，本次播放没有声音".into(),
                    ));
                }
            }
            if session.surface {
                // 直出：帧进 Surface，UI 不再走 CPU 帧/纹理上传这条路。
                shared.surface_mode.store(true, Ordering::Relaxed);
                eprintln!("[ffmpeg] 视频输出：MediaCodec 直出（帧进 Surface，不做 CPU 转换）");
            }
            // 直出路径没有 CPU 帧可以「拿首帧补尺寸」，视频尺寸只能从编码参数给 UI；
            // 页面的显示矩形（fit_inside）和外部纹理的绘制都靠它。
            let video_size = session
                .video_stream
                .and_then(|index| session.stream_parameters(index))
                .map(|params| unsafe { ((*params).width, (*params).height) })
                .filter(|(width, height)| *width > 0 && *height > 0);
            if let Some((width, height)) = video_size {
                shared.push_event(PlayerEvent::VideoSize(width, height));
            }
            {
                // 把 ASS 渲染需要的输入交给渲染线程：每条字幕轨的头、字体附件、输出尺寸。
                // 第一字幕轨已在 DecodeSession::open 里预先打开（enable_subtitles），
                // 这里把选中轨同步成 0，渲染线程才能从第一条事件开始收集。
                let ass_headers = std::mem::take(&mut session.ass_headers);
                let ass_fonts = std::mem::take(&mut session.fonts);
                let first_track_is_ass = ass_headers.first().is_some_and(|header| header.is_some());
                let mut ass = lock_mutex(&shared.ass);
                ass.headers = ass_headers;
                ass.fonts = ass_fonts;
                ass.fonts_epoch = ass.fonts_epoch.wrapping_add(1);
                // 窗口/查看器可能已经在 open 完成前同步过输出尺寸（set_output_size 先到）；
                // 这时以它为准，避免后到的源尺寸把已经算好的显示分辨率覆盖回 1920x1080。
                let output_hint = *lock_mutex(&shared.output_size);
                ass.render_size = output_hint
                    .map(|(width, height)| (width.max(2) & !1, height.max(2) & !1))
                    .or_else(|| {
                        video_size.and_then(|(width, height)| ass_overlay_size(width, height))
                    });
                ass.events.clear();
                ass.revision = ass.revision.wrapping_add(1);
                ass.selected = if enable_subtitles && first_track_is_ass {
                    0
                } else {
                    -1
                };
                if std::env::var_os("TD_TRACE").is_some() {
                    eprintln!(
                        "[ffmpeg] ASS 输入：{} 条字幕头，{} 个字体附件，叠加层 {:?}",
                        ass.headers.len(),
                        ass.fonts.len(),
                        ass.render_size
                    );
                }
            }
            let duration = session.duration_ms;
            if let Some(rate) = session
                .audio_tracks
                .first()
                .and_then(|track| session.stream_parameters(track.stream_index))
                .map(|params| unsafe { (*params).sample_rate })
                .filter(|rate| *rate > 0)
            {
                shared.sample_rate.store(rate as u32, Ordering::Relaxed);
            }
            let audio_tracks = std::mem::take(&mut session.audio_tracks);
            // 字幕轨在会话里必须留一份：解封装线程收到 SelectSubtitle 后按序号查
            // stream_index，取走了就永远选不中（跨线程要各持一份，见 H11）。
            let subtitle_tracks = session.subtitle_tracks.clone();
            shared.duration_ms.store(duration, Ordering::Relaxed);
            *lock_mutex(&shared.tracks) = Some((audio_tracks, subtitle_tracks));
            if duration > 0 {
                shared.push_event(PlayerEvent::DurationMs(duration));
            }
            // 先把视频链交给视频线程，再让解封装线程开始读包：顺序反了会先丢包。
            if let Some(video) = session.video.take() {
                mailbox.send(VideoMsg::Attach(Box::new(video)));
            }
            if commands
                .send(WorkerCommand::Attach(Box::new(session)))
                .is_err()
            {
                shared.push_event(PlayerEvent::Error("解码线程已退出".into()));
            }
        });
        Ok(())
    }
    pub fn play(&mut self) -> Result<(), String> {
        if self.uri.is_none() {
            return Err("还没有装载媒体".into());
        }
        if let Some(held) = self.held_seek.as_mut() {
            // 还在等松手跳转的目标帧：记下「帧出来就播」，由 poll 在目标帧到达后续播。
            held.resume = true;
            return Ok(());
        }
        if self.state == PlayerState::Ended {
            // 不能等异步 Seek 才解除 closed：音频线程可能在那之前一直读到旧代次的
            // EOS / closed 状态并输出静音。先同步推进代次，解码线程收到 Seek 后再清一次。
            self.seek_ms(0)?;
        }
        if self.state == PlayerState::Playing {
            return Ok(());
        }
        // 视频会话必须等首帧真正上屏再起播：解码出帧只代表帧槽里有数据，UI 还要
        // 取走、缩放 / 上传纹理并提交绘制。提前走时钟会让「正在解码」期间进度先跑，
        // 也会让首帧因为落后时钟被丢弃。首帧尚未解码时打开 preroll 让解码线程先跑。
        if self.kind == MediaKind::Video
            && !self.has_presented_frame
            && !self.shared.video_unavailable.load(Ordering::Acquire)
        {
            self.pending_start = true;
            if !self.shared.first_frame.load(Ordering::Relaxed) {
                self.shared.preroll.store(true, Ordering::Relaxed);
            }
            return Ok(());
        }
        self.start_playback();
        Ok(())
    }

    /// 真正开始走时钟 + 放音频（首帧上屏回执后由 `mark_frame_presented` 调用，
    /// 或已有在屏画面时由 `play` 调用）。
    fn start_playback(&mut self) {
        self.held_seek = None;
        self.pending_start = false;
        self.shared.preroll.store(false, Ordering::Relaxed);
        lock_mutex(&self.shared.clock).play();
        if let Some(output) = &self.audio_output {
            output.play();
            output.set_gain(self.volume);
        }
        self.state = PlayerState::Playing;
    }

    pub fn pause(&mut self) -> Result<(), String> {
        if self.uri.is_none() {
            return Err("还没有装载媒体".into());
        }
        if self.held_seek.take().is_some() {
            // 等帧被用户取消：别再让解码线程为预滚空转。
            self.shared.preroll.store(false, Ordering::Relaxed);
        }
        // 取消挂起的「等首帧再起播」：暂停之后 poll 不能再把它自动续播（后台暂停回来的
        // 会话也是走这里落到暂停态）。预滚也一起停掉，别让解码线程空转。
        self.pending_start = false;
        self.shared.preroll.store(false, Ordering::Relaxed);
        lock_mutex(&self.shared.clock).pause();
        if let Some(output) = &self.audio_output {
            output.pause();
        }
        if self.state == PlayerState::Playing {
            self.state = PlayerState::Paused;
        }
        Ok(())
    }

    /// 从后台暂停后回到前台：切后台时这段播放被共享时钟 / 音频输出停住过，
    /// 取走标记（调用方随即把 MediaSession 状态落到暂停）。
    pub fn take_background_paused(&self) -> bool {
        self.shared.take_background_paused()
    }

    /// 在播放 / 暂停之间切换（查看器播放按钮直接用这个）。
    pub fn toggle(&mut self) -> Result<(), String> {
        if self.is_playing() || self.resumes_after_held_frame() {
            self.pause()
        } else {
            self.play()
        }
    }

    /// 是否正在等「松手跳转后的目标帧」（见 `seek_ms_holding_frame`）。
    pub fn is_holding_for_frame(&self) -> bool {
        self.held_seek.is_some()
    }

    /// 等目标帧出来之后会不会自动续播。
    pub fn resumes_after_held_frame(&self) -> bool {
        self.held_seek.is_some_and(|held| held.resume)
    }

    /// UI 确认当前视频帧已经取走并上传 / 提交到呈现层。
    ///
    /// 起播时钟只在这里推进：解码线程发布首帧只说明帧槽里有数据，不能代表
    /// 用户已经能看到画面。各渲染入口在纹理上传 / Surface 提交 / HDR 帧提交后调用。
    pub fn mark_frame_presented(&mut self) {
        if self.kind != MediaKind::Video {
            return;
        }
        let current = self.shared.video_epoch.load(Ordering::Acquire);
        let published = self.shared.published_epoch.load(Ordering::Acquire);
        if published != current {
            return;
        }
        self.shared
            .presented_epoch
            .store(current, Ordering::Release);
        self.has_presented_frame = true;
        if let Some(held) = self.held_seek {
            if held.epoch == current {
                if held.resume {
                    self.start_playback();
                } else {
                    self.held_seek = None;
                    self.shared.preroll.store(false, Ordering::Relaxed);
                }
            }
        }
        if self.pending_start {
            self.start_playback();
        }
    }

    /// 是否正在等首帧上屏后起播（主循环据此保持轮询，不能降到空闲档）。
    pub fn is_waiting_for_first_frame(&self) -> bool {
        self.pending_start
    }

    /// 等目标帧期间用户按了暂停：取消自动续播，但目标帧仍会渲染出来（渲染完保持暂停）。
    pub fn cancel_resume_after_held_frame(&mut self) {
        if let Some(held) = self.held_seek.as_mut() {
            held.resume = false;
        }
    }

    /// 推进视频代次并返回新代次（每次 seek / 装载一次）。
    fn bump_video_epoch(&self) -> u32 {
        let epoch = self
            .shared
            .video_epoch
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        // 先递增再清旧原点：旧视频线程即使在这个间隙回写，也会因代次不匹配被音频忽略。
        self.shared.clear_video_origin();
        epoch
    }

    /// 停止并卸载：保留播放器对象，下一次 load 重新建会话。
    pub fn stop(&mut self) -> Result<(), String> {
        self.unload();
        self.state = PlayerState::Null;
        Ok(())
    }

    /// seek 目标按已知时长收边（playback.rs 的 seek_ratio 也依赖它）。
    pub fn clamp_target_ms(&self, position_ms: i64) -> i64 {
        clamp_seek_ms(position_ms, self.duration_cache)
    }

    pub fn seek_ms(&mut self, position_ms: i64) -> Result<(), String> {
        if self.uri.is_none() {
            return Err("还没有装载媒体".into());
        }
        let target = clamp_seek_ms(position_ms, self.duration_cache);
        let epoch = self.bump_video_epoch();
        if let Some(held) = self.held_seek.take() {
            self.shared.preroll.store(false, Ordering::Relaxed);
            if held.resume {
                // 之前正等着目标帧自动续播：普通跳转仍保持「在播」的意图。
                self.state = PlayerState::Playing;
                lock_mutex(&self.shared.clock).play();
            }
        }
        let ended = self.state == PlayerState::Ended;
        lock_mutex(&self.shared.clock).set_position(target);
        self.shared.ended.store(false, Ordering::Relaxed);
        if ended {
            let anchor_to_video = self.kind == MediaKind::Video
                && !self.shared.video_unavailable.load(Ordering::Acquire);
            self.shared.audio.begin_seek(anchor_to_video);
        }
        self.shared.read_ahead_ms.store(target, Ordering::Relaxed);
        self.subtitle_text_cache = None;
        if let Some(output) = &self.audio_output {
            if self.shared.clock_playing() {
                output.play();
            } else {
                output.pause();
            }
            output.set_gain(self.volume);
        }
        self.commands
            .send(WorkerCommand::Seek {
                position_ms: target,
                epoch,
            })
            .map_err(|_| "解码线程已退出".to_string())?;
        self.position_cache = Some(target);
        if self.state == PlayerState::Ended {
            self.state = PlayerState::Paused;
        }
        Ok(())
    }

    /// 松手后的跳转：先把时钟停住并钉到目标，等目标帧真正发布后再恢复播放。
    ///
    /// 与 `seek_ms` 的区别：`seek_ms` 不改变时钟的播放态（在播就立刻继续走），
    /// 目标帧还没解出来时声音和进度已经往前跑。这里改成：
    /// 1. 先暂停时钟与音频，位置显示在目标上；
    /// 2. 打开 `preroll` 让解封装 / 视频线程在暂停态下也把目标帧解出来；
    /// 3. `poll` 看到目标代次的帧发布后，按 `resume` 决定是否续播。
    ///
    /// `resume == false`（松手前本来就是暂停）时只把画面推到目标帧并保持暂停。
    pub fn seek_ms_holding_frame(&mut self, position_ms: i64, resume: bool) -> Result<(), String> {
        if self.uri.is_none() {
            return Err("还没有装载媒体".into());
        }
        if self.kind != MediaKind::Video {
            // 纯音频没有帧可等：沿用普通跳转；需要续播时立即恢复。
            self.seek_ms(position_ms)?;
            if resume && !self.is_playing() {
                self.play()?;
            }
            return Ok(());
        }
        let target = clamp_seek_ms(position_ms, self.duration_cache);
        let epoch = self.bump_video_epoch();
        // 先停时钟再钉位置：pause() 会把 base 记成「当前位置」，顺序反了目标会被覆盖。
        {
            let mut clock = lock_mutex(&self.shared.clock);
            clock.pause();
            clock.set_position(target);
        }
        if let Some(output) = &self.audio_output {
            output.pause();
        }
        self.state = PlayerState::Paused;
        self.pending_start = false;
        self.shared.preroll.store(true, Ordering::Relaxed);
        self.shared.ended.store(false, Ordering::Relaxed);
        self.shared.read_ahead_ms.store(target, Ordering::Relaxed);
        self.subtitle_text_cache = None;
        // 跳转前还没被 UI 取走的旧帧作废：否则下一帧 pull 到的是旧位置画面，
        // 会被 MediaSession 误当成「目标帧到了」。
        lock_mutex(&self.shared.frame).frame = None;
        self.held_seek = Some(HeldSeek {
            epoch,
            resume,
            started: Instant::now(),
        });
        if self
            .commands
            .send(WorkerCommand::Seek {
                position_ms: target,
                epoch,
            })
            .is_err()
        {
            self.held_seek = None;
            self.shared.preroll.store(false, Ordering::Relaxed);
            return Err("解码线程已退出".to_string());
        }
        self.position_cache = Some(target);
        Ok(())
    }

    /// 倍速：播放时钟与音频源保调时间伸缩同步改速，音量保持不变。
    pub fn set_rate(&mut self, rate: f64) -> Result<(), String> {
        let rate = clamp_rate(rate)?;
        if self.uri.is_none() {
            return Err("还没有装载媒体".into());
        }
        lock_mutex(&self.shared.clock).set_rate(rate);
        self.shared.audio.set_playback_rate(rate);
        self.rate = rate;
        Ok(())
    }

    pub fn rate(&self) -> f64 {
        self.rate
    }

    pub fn volume(&mut self, volume: f32) -> Result<(), String> {
        if !volume.is_finite() {
            return Err("volume must be finite".into());
        }
        self.volume = clamp_volume(volume);
        if let Some(output) = &self.audio_output {
            output.set_gain(self.volume);
        }
        Ok(())
    }

    pub fn set_loop(&mut self, looping: bool) {
        // 解码线程在 EOS 分支读这个原子位（见 Shared::looping）；本对象不必再存一份。
        self.shared.looping.store(looping, Ordering::Relaxed);
    }

    /// 取事件：EndOfStream / Error / Notice / PositionMs / DurationMs。
    ///
    /// 位置与时长事件「变了才报」，UI 直接消费。
    pub fn poll(&mut self) -> Vec<PlayerEvent> {
        let mut events = std::mem::take(&mut *lock_mutex(&self.shared.events));

        // 接手后台 `load` 打开的容器：轨道表就绪后填本地字段、建 rodio 输出。
        // （`load` 不能在 UI 线程等网络流，见那里的注释。）
        // 松手后的跳转：目标代次的帧已经由 UI 确认上屏 → 开始播；超时也按原意图收尾。
        if let Some(held) = self.held_seek {
            let frame_ready = self.shared.presented_epoch.load(Ordering::Acquire) == held.epoch;
            let timed_out = held.started.elapsed() >= HELD_FRAME_TIMEOUT;
            if frame_ready || timed_out {
                if timed_out && !frame_ready && std::env::var_os("TD_TRACE").is_some() {
                    eprintln!(
                        "[ffmpeg] 松手等目标帧超时（{}ms），epoch={}，resume={}",
                        held.started.elapsed().as_millis(),
                        held.epoch,
                        held.resume
                    );
                }
                if held.resume {
                    self.start_playback();
                } else {
                    self.held_seek = None;
                    self.shared.preroll.store(false, Ordering::Relaxed);
                }
            }
        }

        let opened = lock_mutex(&self.shared.tracks).take();
        let tracks_opened = opened.is_some();
        if let Some((audio_tracks, subtitle_tracks)) = opened {
            self.audio_index = if audio_tracks.is_empty() { -1 } else { 0 };
            self.audio_tracks = audio_tracks;
            self.subtitle_tracks = subtitle_tracks;
            if self.audio_output.is_none() && !self.audio_tracks.is_empty() {
                let queue = Arc::clone(&self.shared.audio);
                queue.set_sample_rate(self.shared.sample_rate.load(Ordering::Relaxed));
                match AudioOutput::open(Arc::clone(&queue), Arc::clone(&self.shared)) {
                    Ok(output) => {
                        output.set_gain(self.volume);
                        if self.state == PlayerState::Playing && self.shared.clock_playing() {
                            output.play();
                        }
                        self.audio_output = Some(output);
                    }
                    Err(error) => events.push(PlayerEvent::Notice(format!(
                        "音频设备打不开，本次播放没有声音：{error}"
                    ))),
                }
            }
            // 第一字幕轨在打开容器时就预打开了（见 DecodeSession::open）：这里只把
            // 选中态同步成 0，不再发 SelectSubtitle（那会触发容器 seek，且重复清空事件）。
            self.subtitle_index = if self.text_output && !self.subtitle_tracks.is_empty() {
                0
            } else {
                -1
            };
        }

        if self.kind == MediaKind::Video
            && self.pending_start
            && !self.has_presented_frame
            && self.shared.video_unavailable.load(Ordering::Acquire)
        {
            if self.audio_output.is_some() {
                // 没有可解码的视频链但有音轨：不必等永远不存在的首帧，直接走纯音频。
                self.start_playback();
            } else if tracks_opened {
                self.pending_start = false;
                self.shared.preroll.store(false, Ordering::Relaxed);
                if !self.audio_tracks.is_empty()
                    && !events
                        .iter()
                        .any(|event| matches!(event, PlayerEvent::Error(_)))
                {
                    events.push(PlayerEvent::Error(
                        "音频输出不可用，无法播放这个媒体".into(),
                    ));
                }
            }
        }

        let duration = self.shared.duration_ms.load(Ordering::Relaxed);
        if duration > 0 && self.duration_cache != Some(duration) {
            self.duration_cache = Some(duration);
            events.push(PlayerEvent::DurationMs(duration));
        }
        let position = self.shared.position_ms();
        if self.position_cache != Some(position) {
            self.position_cache = Some(position);
            events.push(PlayerEvent::PositionMs(position));
        }
        if self.shared.ended.load(Ordering::Relaxed) {
            if self.state == PlayerState::Playing {
                self.state = PlayerState::Ended;
                if let Some(output) = &self.audio_output {
                    output.pause();
                }
            } else if self.pending_start
                && !self.has_presented_frame
                && !self.shared.video_unavailable.load(Ordering::Acquire)
            {
                // 视频解码到 EOF 仍未产出任何可上屏帧：不能把 UI 永远挂在「正在解码」。
                self.pending_start = false;
                self.shared.preroll.store(false, Ordering::Relaxed);
                events.push(PlayerEvent::Error("视频解码没有产生可显示的画面".into()));
            }
        }
        if events
            .iter()
            .any(|event| matches!(event, PlayerEvent::Error(_)))
        {
            // 解码失败之后不要继续把状态显示成「正在播放」（V3：错误必须有可见结果）。
            // 正在等首帧 / 等目标帧时也取消起播，不能失败后还留着 preroll 空转。
            self.state = PlayerState::Paused;
            self.pending_start = false;
            self.held_seek = None;
            self.shared.preroll.store(false, Ordering::Relaxed);
            lock_mutex(&self.shared.clock).pause();
            if let Some(output) = &self.audio_output {
                output.pause();
            }
        }

        // 字幕：按当前位置从共享 cue 表里挑一条（文本由解码线程产出）。
        let subtitle = if self.subtitle_index >= 0 {
            let cues = lock_mutex(&self.shared.cues);
            active_subtitle(&cues, position).map(str::to_owned)
        } else {
            None
        };
        self.subtitle_text_cache = subtitle;

        events
    }

    #[cfg(test)]
    fn audio_debug_stats(&self) -> (usize, bool, u64, u64, u64) {
        match &self.audio_output {
            Some(output) => (
                output.ring.len(),
                self.shared.audio.is_closed(),
                self.shared.audio.generation(),
                output.ring.rate_epoch(),
                output.ring.playback_rate.load(Ordering::Acquire),
            ),
            None => (
                0,
                self.shared.audio.is_closed(),
                self.shared.audio.generation(),
                0,
                0,
            ),
        }
    }

    /// 当前播放位置（毫秒）。直接读时钟，不等 poll。
    pub fn position_ms(&self) -> i64 {
        let position = self.shared.position_ms();
        match self.duration_cache {
            Some(duration) if duration > 0 => position.clamp(0, duration),
            _ => position.max(0),
        }
    }

    pub fn duration_ms(&self) -> i64 {
        self.duration_cache.unwrap_or(0)
    }

    pub fn is_playing(&self) -> bool {
        self.state == PlayerState::Playing && !self.shared.ended.load(Ordering::Relaxed)
    }

    /// 已缓冲区间（0..1）。本地文件整段可用；流式会话用 demuxer 已读到的 pts 近似。
    pub fn buffered_ranges(&self) -> Vec<(f32, f32)> {
        if !self.is_streaming() {
            return vec![(0.0, 1.0)];
        }
        let duration = self.duration_ms();
        if duration <= 0 {
            return Vec::new();
        }
        let ahead = self.shared.read_ahead_ms.load(Ordering::Relaxed);
        if ahead <= 0 {
            return Vec::new();
        }
        let ratio = (ahead as f64 / duration as f64).clamp(0.0, 1.0) as f32;
        (ratio > 0.0).then_some((0.0, ratio)).into_iter().collect()
    }

    /// 流式会话的加载百分比（0..100）；本地文件和未知时长返回 None（与 MediaSession 口径一致）。
    pub fn load_percent(&self) -> Option<i32> {
        let (_, end) = *self.buffered_ranges().first()?;
        self.is_streaming()
            .then_some((end * 100.0).round().clamp(0.0, 100.0) as i32)
    }

    /// 取走最新一帧（没有新帧返回 None）。UI 每帧调用。
    pub fn pull_frame(&mut self) -> Option<VideoFrame> {
        if self.kind != MediaKind::Video {
            return None;
        }
        let frame = lock_mutex(&self.shared.frame).frame.take();
        if let Some(frame) = &frame {
            let size = [frame.image.width(), frame.image.height()];
            self.video_size_cache = Some((size[0] as i32, size[1] as i32));
        }
        frame
    }

    /// 本路视频是否是需要 wgpu 独立呈现层的桌面 HDR 视频（PQ / HLG）。
    /// SDR 会话（含 BT.2020+SDR）恒为 None，不走任何 wgpu 代码。
    pub fn hdr_info(&self) -> Option<HdrInfo> {
        *lock_mutex(&self.shared.hdr_info)
    }

    /// 桌面 HDR 会话是否已经收到并发布过至少一帧。
    pub fn hdr_frame_ready(&self) -> bool {
        self.shared.hdr_published.load(Ordering::Acquire)
    }

    /// 取走最新一帧 HDR 源信号（桌面用；没有新帧返回 None）。
    pub fn take_hdr_frame(&mut self) -> Option<Arc<HdrFrame>> {
        if self.kind != MediaKind::Video {
            return None;
        }
        let frame = lock_mutex(&self.shared.hdr_frame).take()?;
        self.video_size_cache = Some((frame.width as i32, frame.height as i32));
        Some(frame)
    }

    /// 源视频分辨率（最近一帧的尺寸）；还没有帧时为 None。
    pub fn video_size(&self) -> Option<(i32, i32)> {
        self.video_size_cache
    }

    pub fn audio_track_count(&self) -> usize {
        self.audio_tracks.len()
    }

    pub fn subtitle_track_count(&self) -> usize {
        if self.text_output {
            self.subtitle_tracks.len()
        } else {
            0
        }
    }

    pub fn audio_track_labels(&self) -> Vec<String> {
        self.audio_tracks
            .iter()
            .map(|track| track.label.clone())
            .collect()
    }

    pub fn subtitle_track_labels(&self) -> Vec<String> {
        self.subtitle_tracks
            .iter()
            .map(|track| track.label.clone())
            .collect()
    }

    /// 兼容接口（playback.rs 用它取轨名）。
    pub fn audio_track_names(&self) -> Vec<String> {
        self.audio_track_labels()
    }

    pub fn subtitle_track_names(&self) -> Vec<String> {
        self.subtitle_track_labels()
    }

    /// 当前音轨下标（0 起）；没有音轨时 -1。
    pub fn current_audio_track(&self) -> i32 {
        self.audio_index
    }

    /// 当前字幕轨下标；-1 = 关闭。
    pub fn current_subtitle_track(&self) -> i32 {
        self.subtitle_index
    }

    /// 切换音轨（UI 的 sound_index 语义：同类型内的 0 基序号）。
    pub fn select_audio_track(&mut self, index: i32) -> Result<(), String> {
        if self.uri.is_none() {
            return Err("还没有装载媒体".into());
        }
        let Some(track) = self.audio_tracks.get(index.max(0) as usize) else {
            return Err("音轨下标无效".into());
        };
        let stream_index = track.stream_index;
        self.commands
            .send(WorkerCommand::SelectAudio(stream_index))
            .map_err(|_| "解码线程已退出".to_string())?;
        self.audio_index = index.max(0);
        Ok(())
    }

    /// 切换字幕轨；index = -1 关闭字幕。
    pub fn select_subtitle_track(&mut self, index: i32) -> Result<(), String> {
        if self.uri.is_none() {
            return Err("还没有装载媒体".into());
        }
        if index >= 0 && self.subtitle_tracks.get(index as usize).is_none() {
            return Err("字幕轨下标无效".into());
        }
        if index != self.subtitle_index {
            // 换轨/关闭立即撤掉旧叠加层：ASS 渲染线程可能正在渲染，等它下一次
            // 轮询会晚几十到几百毫秒，期间旧样式会盖在新轨纯文本/新 cue 上。
            {
                let mut ass = lock_mutex(&self.shared.ass);
                clear_ass_overlay(&mut ass);
                ass.events.clear();
                ass.revision = ass.revision.wrapping_add(1);
            }
            self.subtitle_text_cache = None;
            lock_mutex(&self.shared.cues).clear();
        }
        self.commands
            .send(WorkerCommand::SelectSubtitle(index))
            .map_err(|_| "解码线程已退出".to_string())?;
        self.subtitle_index = index;
        if index < 0 {
            self.subtitle_text_cache = None;
        }
        Ok(())
    }

    /// 当前该显示的字幕文本（由 poll() 从 cue 表里挑好）。
    pub fn subtitle_text(&self) -> Option<&str> {
        self.subtitle_text_cache.as_deref()
    }

    /// 当前选中的字幕轨是否是 ASS/SSA。UI 用它决定「暂时还没有叠加层时要不要画纯文本」：
    /// ASS 轨等渲染线程出图，不要让纯文本先闪一下再换成原样样式。
    pub fn current_subtitle_is_ass(&self) -> bool {
        if self.subtitle_index < 0 {
            return false;
        }
        let ass = lock_mutex(&self.shared.ass);
        ass.headers
            .get(self.subtitle_index as usize)
            .is_some_and(|header| header.is_some())
    }

    /// 是否给字幕建解码器。必须在 load 之前调用。
    ///
    /// 打开容器后会预先打开第一条字幕轨（ASS 原样渲染 / 纯文本都要），不等后续
    /// 选轨命令——否则 0.05s 的开场字幕会在选轨前被解封装线程读过去而丢失。
    pub fn set_text_output(&mut self, enabled: bool) {
        self.text_output = enabled;
    }

    /// 取 ASS 叠加层更新（自上次取走后有变化才返回）。`image = None` 表示撤掉旧叠加层。
    pub fn take_subtitle_overlay(&mut self) -> Option<SubtitleOverlayUpdate> {
        let ass = lock_mutex(&self.shared.ass);
        if ass.overlay_serial == self.overlay_seen {
            return None;
        }
        let update = SubtitleOverlayUpdate {
            serial: ass.overlay_serial,
            image: ass.overlay.clone(),
        };
        drop(ass);
        self.overlay_seen = update.serial;
        Some(update)
    }

    /// 视频输出窗口。本实现出的是 CPU RGBA 帧（交给 egui 上传纹理），没有原生 overlay，
    /// 因此只校验类型不做动作。
    pub fn set_video_window(&mut self, window_handle: isize) -> Result<(), String> {
        if self.kind != MediaKind::Video {
            return Err("set_video_window is only valid for video players".into());
        }
        let _ = window_handle;
        Ok(())
    }

    /// 设置输出分辨率（sws 的缩放目标）。UI 拖窗口时会频繁调用，值不变直接返回。
    pub fn set_output_size(&mut self, width: u32, height: u32) -> Result<(), String> {
        if self.kind != MediaKind::Video {
            return Ok(());
        }
        if width == 0 || height == 0 {
            return Err("输出尺寸不能为 0".into());
        }
        if self.output_size == Some((width, height)) {
            return Ok(());
        }
        *lock_mutex(&self.shared.output_size) = Some((width, height));
        self.output_size = Some((width, height));
        // ASS 叠加层跟视频输出同尺寸渲染：视频纹理是多少物理像素，字幕就栅格化多少，
        // 避免 1920x1080 叠加层被缩到窗口后笔画变细、发虚、像半透明。
        let overlay = Some(((width.max(2)) & !1, (height.max(2)) & !1));
        let mut ass = lock_mutex(&self.shared.ass);
        if ass.render_size != overlay {
            ass.render_size = overlay;
            ass.revision = ass.revision.wrapping_add(1);
        }
        Ok(())
    }

    pub fn output_size(&self) -> Option<(u32, u32)> {
        self.output_size
    }

    /// 当前装载的 URI（seek 失败后按同地址重建会话时用）。
    pub fn uri(&self) -> Option<&str> {
        self.uri.as_deref()
    }

    /// 设置 MediaCodec 直出的 ANativeWindow（Android；空 = CPU 转换路径）。
    ///
    /// 必须在 load 之前调用：解码器在 load 的后台线程里创建，随后整条视频链接管
    /// 帧的上屏（见 media/android_surface.rs）。
    pub fn set_video_surface(&mut self, window: *mut std::ffi::c_void) {
        self.video_surface = window;
    }

    /// 视频是否走 MediaCodec 直出（UI 用外部纹理画，pull_frame 永远返回 None）。
    pub fn surface_mode(&self) -> bool {
        self.shared.surface_mode.load(Ordering::Relaxed)
    }

    /// 直出帧序号：每上屏一帧 +1，UI 按它触发重绘。
    pub fn surface_serial(&self) -> u64 {
        self.shared.surface_serial.load(Ordering::Relaxed) as u64
    }

    /// 本机可用的硬件解码器。FFmpeg 的硬解帧当前还没接回系统内存（见 TODO 1），
    /// 所以按「无可用的硬解元素」上报，接线同事据此走软解日志分支。
    pub fn hardware_decoders(&self) -> Vec<(&'static str, &'static str)> {
        Vec::new()
    }

    /// 运行时能力清单（迁移期先只报软解能力；硬解见 TODO 1）。
    pub fn capability_report(&self) -> Vec<(&'static str, bool)> {
        vec![
            ("h264 (software)", true),
            ("hevc (software)", true),
            ("vp8/vp9/av1 (software)", true),
            ("hardware decode", false),
            ("subtitle text tracks", true),
            ("subtitle bitmap tracks", false),
        ]
    }

    /// 循环 seek 统计。本实现没有常驻 loop worker（TODO 5），固定返回 None。
    pub fn take_loop_stats(&mut self) -> Option<(u32, Duration, Duration)> {
        None
    }

    /// 卸载会话：停音频、清共享状态、通知解码线程丢弃容器。
    fn unload(&mut self) {
        if let Some(output) = self.audio_output.take() {
            output.stop();
        }
        self.held_seek = None;
        self.shared.preroll.store(false, Ordering::Relaxed);
        self.pending_start = false;
        self.has_presented_frame = false;
        self.shared
            .presented_epoch
            .store(u32::MAX, Ordering::Release);
        self.shared.audio.close();
        {
            let mut clock = lock_mutex(&self.shared.clock);
            clock.pause();
            clock.set_position(0);
        }
        self.shared.ended.store(false, Ordering::Relaxed);
        self.shared.read_ahead_ms.store(0, Ordering::Relaxed);
        lock_mutex(&self.shared.frame).frame = None;
        *lock_mutex(&self.shared.hdr_frame) = None;
        *lock_mutex(&self.shared.hdr_info) = None;
        self.shared.hdr_published.store(false, Ordering::Release);
        lock_mutex(&self.shared.cues).clear();
        lock_mutex(&self.shared.events).clear();
        {
            let mut ass = lock_mutex(&self.shared.ass);
            ass.headers.clear();
            ass.fonts.clear();
            ass.fonts_epoch = ass.fonts_epoch.wrapping_add(1);
            ass.render_size = None;
            ass.selected = -1;
            ass.events.clear();
            ass.revision = ass.revision.wrapping_add(1);
            clear_ass_overlay(&mut ass);
        }
        let _ = self.commands.send(WorkerCommand::Detach);
        self.uri = None;
        self.duration_cache = None;
        self.position_cache = None;
        self.audio_tracks.clear();
        self.subtitle_tracks.clear();
        self.audio_index = -1;
        self.subtitle_index = -1;
        self.subtitle_text_cache = None;
        self.video_size_cache = None;
        self.state = PlayerState::Null;
    }

    fn is_streaming(&self) -> bool {
        self.uri.as_deref().is_some_and(is_streaming_uri)
    }
}

impl Drop for FFmpegPlayer {
    fn drop(&mut self) {
        // 先置中断标志再 join：解封装线程可能正阻塞在 range 服务器的 HTTP body 读里
        // （「等数据」的流），FFmpeg 的网络层每 100ms 轮询一次这个回调，置位后
        // av_read_frame / avformat_open_input 以 AVERROR_EXIT 返回，join 才有界。
        // 不置位的真机表现：关闭查看器 → UI 线程卡在 pthread_join → 5s 后 ANR，只能强杀。
        let started = Instant::now();
        let diagnostics = std::env::var_os("TD_STREAM_LOG").is_some();
        self.shared.abort.store(true, Ordering::SeqCst);
        self.shared.audio.close();
        if let Some(output) = self.audio_output.take() {
            output.stop();
        }
        let _ = self.commands.send(WorkerCommand::Shutdown);
        if diagnostics {
            eprintln!("[ffmpeg] drop: 等解封装线程退出");
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // 解封装线程退出后再关视频邮箱，否则视频线程还会被塞新包。
        self.video_mailbox.close();
        if let Some(video_worker) = self.video_worker.take() {
            if diagnostics {
                eprintln!("[ffmpeg] drop: 等视频线程退出");
            }
            let _ = video_worker.join();
        }
        // ASS 渲染线程在锁外做 CPU 渲染（最坏一百多毫秒），abort 已置位，join 等它收尾。
        if let Some(ass_worker) = self.ass_worker.take() {
            let _ = ass_worker.join();
        }
        eprintln!(
            "[ffmpeg] 播放器线程已退出，Drop 用时 {:?}",
            started.elapsed()
        );
    }
}

/// MediaCodec 直出的输出缓冲（FFmpeg 的 libavcodec/mediacodec.h 结构，bindings 没导出）。
#[cfg(target_os = "android")]
#[repr(C)]
struct AVMediaCodecBuffer {
    _private: [u8; 0],
}

#[cfg(target_os = "android")]
extern "C" {
    /// 归还一个 MediaCodec 输出缓冲；render = 1 表示同时渲染到 Surface。
    fn av_mediacodec_release_buffer(buffer: *mut AVMediaCodecBuffer, render: c_int) -> c_int;
}

/// 这一帧是不是 MediaCodec 直出的 Surface 帧。
#[cfg(target_os = "android")]
fn is_mediacodec_frame(frame: *mut sys::AVFrame) -> bool {
    !frame.is_null()
        && unsafe { (*frame).format == sys::AVPixelFormat::AV_PIX_FMT_MEDIACODEC as i32 }
}

/// 把一帧 Surface 画面交给合成层。
///
/// 出帧节奏靠「按 pts 送包」控制（见 `SURFACE_SEND_LEAD_MS`），这里收到就立刻上屏：
/// MediaCodec 的输出缓冲直接进 Surface 队列，如果送包不控速，队列里会堆着「未来」
/// 的帧，UI 以 60fps latch 时会一口气消费好几帧再停住——24fps 动画看起来就是
/// 「快进几帧 + 冻住」（真机实测贴图每秒只拿到 5–9 个新帧，而解码是 24 帧/秒）。
#[cfg(target_os = "android")]
fn release_surface_frame(
    frame: *mut sys::AVFrame,
    pts_ms: i64,
    first_publish: &mut bool,
    shared: &Shared,
    epoch: u32,
) -> Result<(), String> {
    if frame.is_null() {
        return Err("Surface 帧为空".to_string());
    }
    // 旧代次的帧（seek 之前解的）只归还缓冲、不上屏：既不盖掉目标画面，
    // 也不让「等目标帧」误判为已经到了。
    let current = epoch == shared.video_epoch.load(Ordering::Relaxed);
    unsafe {
        let buffer = (*frame).data[3] as *mut AVMediaCodecBuffer;
        if buffer.is_null() {
            return Err("Surface 帧没有 MediaCodec 输出缓冲".to_string());
        }
        let render = if current { 1 } else { 0 };
        let rc = av_mediacodec_release_buffer(buffer, render);
        if rc < 0 {
            return Err(format!("Surface 帧上屏失败：{}", error_text(rc)));
        }
    }
    if !current {
        return Ok(());
    }
    if !*first_publish {
        // 首帧把时钟对齐到它的 pts（与 CPU 路径 publish_due 的首帧语义一致）。
        lock_mutex(&shared.clock).set_position(pts_ms);
        *first_publish = true;
        shared.note_video_origin(epoch, pts_ms);
        eprintln!("[ffmpeg] 直出首帧 pts={pts_ms}ms");
    }
    shared.note_surface_frame(epoch);
    Ok(())
}

/// 归还一帧 MediaCodec 输出但不渲染（提前解出的预滚帧 / 旧代次帧 / 暂停期间多解的帧）。
#[cfg(target_os = "android")]
fn discard_surface_frame(frame: *mut sys::AVFrame) -> Result<(), String> {
    if frame.is_null() {
        return Err("Surface 帧为空".to_string());
    }
    unsafe {
        let buffer = (*frame).data[3] as *mut AVMediaCodecBuffer;
        if buffer.is_null() {
            return Err("Surface 帧没有 MediaCodec 输出缓冲".to_string());
        }
        let rc = av_mediacodec_release_buffer(buffer, 0);
        if rc < 0 {
            return Err(format!("Surface 帧归还失败：{}", error_text(rc)));
        }
    }
    Ok(())
}

/// 把时间基换算成毫秒。
fn pts_to_ms(pts: i64, time_base: sys::AVRational) -> i64 {
    if pts < 0 || time_base.den <= 0 {
        return 0;
    }
    let numerator = pts
        .saturating_mul(time_base.num as i64)
        .saturating_mul(1000);
    numerator / time_base.den as i64
}

fn ticks_to_us(ticks: i64, time_base: sys::AVRational) -> Option<i64> {
    if time_base.den <= 0 || time_base.num <= 0 {
        return None;
    }
    let value = i128::from(ticks)
        .saturating_mul(i128::from(time_base.num))
        .saturating_mul(1_000_000)
        / i128::from(time_base.den);
    i64::try_from(value).ok()
}

/// 解码器可能已裁掉编码器 priming，但 `AVFrame.pts` 仍指向未裁剪的起点；
/// `duration - nb_samples` 才是首个实际保留样本的偏移。结果按微秒返回。
fn effective_audio_pts_us(
    frame: *mut sys::AVFrame,
    packet_pts: i64,
    stream_time_base: sys::AVRational,
    sample_rate: u32,
) -> i64 {
    if frame.is_null() {
        return 0;
    }
    unsafe {
        let frame_tb = (*frame).time_base;
        let time_base = if frame_tb.num > 0 && frame_tb.den > 0 {
            frame_tb
        } else if stream_time_base.num > 0 && stream_time_base.den > 0 {
            stream_time_base
        } else {
            sys::AVRational {
                num: 1,
                den: sample_rate.max(1) as c_int,
            }
        };
        let pts_ticks = if (*frame).best_effort_timestamp != sys::AV_NOPTS_VALUE {
            (*frame).best_effort_timestamp
        } else if (*frame).pts != sys::AV_NOPTS_VALUE {
            (*frame).pts
        } else if packet_pts != sys::AV_NOPTS_VALUE {
            packet_pts
        } else {
            0
        };
        let pts_us = ticks_to_us(pts_ticks, time_base).unwrap_or(0);
        let samples_us = if sample_rate > 0 {
            i64::from((*frame).nb_samples.max(0)).saturating_mul(1_000_000) / i64::from(sample_rate)
        } else {
            0
        };
        let duration_us = if (*frame).duration > 0 {
            ticks_to_us((*frame).duration, time_base).unwrap_or(samples_us)
        } else {
            samples_us
        };
        pts_us.saturating_add(duration_us.saturating_sub(samples_us).max(0))
    }
}

/// 打开软解视频上下文（硬解上下文不可用时用）。
fn open_software_video_decoder(
    params: *mut sys::AVCodecParameters,
) -> Result<*mut sys::AVCodecContext, String> {
    let codec_id = unsafe { (*params).codec_id };
    // 注意用 software_decoder_name 而不是 base_decoder_name：
    // AV1 的软解必须走 libdav1d（内置 av1 只做硬解，会一帧都出不来）。
    let base = super::ffmpeg_decoder::software_decoder_name(codec_id)
        .ok_or_else(|| "不支持的视频编码".to_string())?;
    let name = CString::new(base).map_err(|_| "解码器名无效".to_string())?;
    let decoder = unsafe { sys::avcodec_find_decoder_by_name(name.as_ptr()) };
    if decoder.is_null() {
        return Err(format!("找不到软解解码器 {base}"));
    }
    let context = unsafe { sys::avcodec_alloc_context3(decoder) };
    if context.is_null() {
        return Err("avcodec_alloc_context3 失败".into());
    }
    if unsafe { sys::avcodec_parameters_to_context(context, params) } < 0
        || unsafe { sys::avcodec_open2(context, decoder, ptr::null_mut()) } < 0
    {
        let mut owned = context;
        unsafe { sys::avcodec_free_context(&mut owned) };
        return Err(format!("打开软解解码器 {base} 失败"));
    }
    Ok(context)
}

/// 按流的 codecpar 打开任意解码器（音频 / 字幕）。
fn open_decoder_context(
    params: *mut sys::AVCodecParameters,
) -> Result<*mut sys::AVCodecContext, String> {
    let codec_id = unsafe { (*params).codec_id };
    let decoder = unsafe { sys::avcodec_find_decoder(codec_id) };
    if decoder.is_null() {
        return Err(format!("找不到解码器（codec id {codec_id:?}）"));
    }
    let context = unsafe { sys::avcodec_alloc_context3(decoder) };
    if context.is_null() {
        return Err("avcodec_alloc_context3 失败".into());
    }
    if unsafe { sys::avcodec_parameters_to_context(context, params) } < 0
        || unsafe { sys::avcodec_open2(context, decoder, ptr::null_mut()) } < 0
    {
        let mut owned = context;
        unsafe { sys::avcodec_free_context(&mut owned) };
        return Err(format!("打开解码器失败（codec id {codec_id:?}）"));
    }
    Ok(context)
}

/// 解出一帧音频并下混成 f32 立体声（交错）。
///
/// 返回 (samples, 源采样率)；覆盖 FFmpeg 的全部标量采样格式。
fn frame_to_stereo_f32(frame: *mut sys::AVFrame) -> Option<(Vec<f32>, u32)> {
    if frame.is_null() {
        return None;
    }
    unsafe {
        let channels = (*frame).ch_layout.nb_channels.max(1) as usize;
        let sample_rate = (*frame).sample_rate.max(0) as u32;
        let nb_samples = (*frame).nb_samples.max(0) as usize;
        if nb_samples == 0 || sample_rate == 0 {
            return None;
        }
        let format = std::mem::transmute::<i32, sys::AVSampleFormat>((*frame).format);
        let planar = matches!(
            format,
            sys::AVSampleFormat::AV_SAMPLE_FMT_FLTP
                | sys::AVSampleFormat::AV_SAMPLE_FMT_DBLP
                | sys::AVSampleFormat::AV_SAMPLE_FMT_S64P
                | sys::AVSampleFormat::AV_SAMPLE_FMT_S16P
                | sys::AVSampleFormat::AV_SAMPLE_FMT_S32P
                | sys::AVSampleFormat::AV_SAMPLE_FMT_U8P
        );
        // 声道数超过 8 时按 7.1 取前 8 个（与 downmix_stereo 的约定一致）。
        let usable_channels = channels.min(8);
        let mut planes: Vec<Vec<f32>> = Vec::with_capacity(usable_channels);
        for channel in 0..usable_channels {
            let mut channel_samples = Vec::with_capacity(nb_samples);
            for index in 0..nb_samples {
                match read_sample(frame, format, planar, channel, index, channels) {
                    Some(value) => channel_samples.push(value),
                    None => return None,
                }
            }
            planes.push(channel_samples);
        }
        let mixed = downmix_stereo(&planes);
        Some((mixed, sample_rate))
    }
}

/// 读一个样本并归一化到 f32。
///
/// 安全性：调用方保证 frame 非空、channel/index 在解码出的帧范围内。
unsafe fn read_sample(
    frame: *mut sys::AVFrame,
    format: sys::AVSampleFormat,
    planar: bool,
    channel: usize,
    index: usize,
    channels: usize,
) -> Option<f32> {
    if frame.is_null() || channel >= 8 || channels == 0 {
        return None;
    }
    let data = (*frame).data;
    let base = if planar { data[channel] } else { data[0] };
    if base.is_null() {
        return None;
    }
    let element = if planar {
        index
    } else {
        index * channels + channel
    };
    match format {
        sys::AVSampleFormat::AV_SAMPLE_FMT_FLT | sys::AVSampleFormat::AV_SAMPLE_FMT_FLTP => {
            let ptr = base as *const f32;
            Some(ptr.add(element).read_unaligned())
        }
        sys::AVSampleFormat::AV_SAMPLE_FMT_DBL | sys::AVSampleFormat::AV_SAMPLE_FMT_DBLP => {
            let ptr = base as *const f64;
            Some(ptr.add(element).read_unaligned() as f32)
        }
        sys::AVSampleFormat::AV_SAMPLE_FMT_S64 | sys::AVSampleFormat::AV_SAMPLE_FMT_S64P => {
            let ptr = base as *const i64;
            Some((ptr.add(element).read_unaligned() as f64 / 9_223_372_036_854_775_808.0) as f32)
        }
        sys::AVSampleFormat::AV_SAMPLE_FMT_S16 | sys::AVSampleFormat::AV_SAMPLE_FMT_S16P => {
            let ptr = base as *const i16;
            Some(ptr.add(element).read_unaligned() as f32 / 32_768.0)
        }
        sys::AVSampleFormat::AV_SAMPLE_FMT_S32 | sys::AVSampleFormat::AV_SAMPLE_FMT_S32P => {
            let ptr = base as *const i32;
            Some(ptr.add(element).read_unaligned() as f32 / 2_147_483_648.0)
        }
        sys::AVSampleFormat::AV_SAMPLE_FMT_U8 | sys::AVSampleFormat::AV_SAMPLE_FMT_U8P => {
            let value = *base.add(element);
            Some((value as f32 - 128.0) / 128.0)
        }
        _ => None,
    }
}

/// 标准下混矩阵（与 ui/pages/music_player/backend.rs 的 StereoDownmix 一致）：
/// 中置 / 环绕权重 0.7071，LFE 不参与。
fn downmix_stereo(planes: &[Vec<f32>]) -> Vec<f32> {
    let channels = planes.len();
    let frames = planes.first().map(Vec::len).unwrap_or(0);
    let gain = std::f32::consts::FRAC_1_SQRT_2;
    let sample = |channel: usize, index: usize| -> f32 {
        planes
            .get(channel)
            .and_then(|plane| plane.get(index))
            .copied()
            .unwrap_or(0.0)
    };
    let mut out = Vec::with_capacity(frames * 2);
    for index in 0..frames {
        let (left, right) = match channels {
            0 => (0.0, 0.0),
            1 => (sample(0, index), sample(0, index)),
            2 => (sample(0, index), sample(1, index)),
            3 => (
                sample(0, index) + gain * sample(2, index),
                sample(1, index) + gain * sample(2, index),
            ),
            4 => (
                sample(0, index) + gain * sample(2, index),
                sample(1, index) + gain * sample(3, index),
            ),
            5 => (
                sample(0, index) + gain * sample(2, index) + gain * sample(3, index),
                sample(1, index) + gain * sample(2, index) + gain * sample(4, index),
            ),
            6 => (
                sample(0, index) + gain * sample(2, index) + gain * sample(4, index),
                sample(1, index) + gain * sample(2, index) + gain * sample(5, index),
            ),
            7 => (
                sample(0, index)
                    + gain * sample(2, index)
                    + gain * sample(4, index)
                    + gain * sample(5, index),
                sample(1, index)
                    + gain * sample(2, index)
                    + gain * sample(4, index)
                    + gain * sample(6, index),
            ),
            _ => (
                sample(0, index)
                    + gain * sample(2, index)
                    + gain * sample(4, index)
                    + sample(6, index),
                sample(1, index)
                    + gain * sample(2, index)
                    + gain * sample(5, index)
                    + sample(7, index),
            ),
        };
        out.push(left.clamp(-1.0, 1.0));
        out.push(right.clamp(-1.0, 1.0));
    }
    out
}

/// 一个字幕包里解码出的两种产物：纯文本 cue（所有文本字幕的降级显示）与 ASS 原始事件行
/// （只有 ASS/SSA 轨且调用方要求时才有，交给 libass 原样渲染）。
struct DecodedSubtitles {
    cues: Vec<SubtitleCue>,
    ass_raw: Vec<AssRawEvent>,
}

struct AssRawEvent {
    start_ms: i64,
    end_ms: i64,
    /// FFmpeg `ass` 解码器给出的原始行：`ReadOrder,Layer,Style,Name,MarginL,MarginR,MarginV,Effect,Text`。
    raw: String,
}

/// 解一个字幕包。
///
/// 纯文本 cue 覆盖文本型字幕（SubRip / ASS / mov_text 等）；图形字幕（PGS / DVD Sub）没有
/// 可读文本，直接跳过（见文件头 TODO 2）。`collect_ass` 为真时额外保留 ASS 原始行。
unsafe fn decode_subtitle_packet(
    context: *mut sys::AVCodecContext,
    packet: *mut sys::AVPacket,
    packet_pts_ms: i64,
    collect_ass: bool,
) -> DecodedSubtitles {
    let mut decoded = DecodedSubtitles {
        cues: Vec::new(),
        ass_raw: Vec::new(),
    };
    if context.is_null() || packet.is_null() {
        return decoded;
    }
    let mut subtitle: sys::AVSubtitle = std::mem::zeroed();
    let mut got: c_int = 0;
    let consumed = sys::avcodec_decode_subtitle2(context, &mut subtitle, &mut got, packet);
    if consumed < 0 || got == 0 {
        return decoded;
    }
    // AVSubtitle 的显示时间是相对包 pts 的毫秒偏移（时间基见 ffmpeg 的 subtitle 解码器约定）。
    // pkt_timebase 已在 open_subtitle 里设成流的 time_base，否则 end_display_time 永远是 0。
    let start_ms = packet_pts_ms + subtitle.start_display_time as i64;
    let end_ms = (packet_pts_ms + subtitle.end_display_time as i64).max(start_ms + 1);
    let mut text = String::new();
    let mut raw_lines: Vec<String> = Vec::new();
    for index in 0..subtitle.num_rects as usize {
        let rect = *subtitle.rects.add(index);
        if collect_ass && !rect.is_null() && !(*rect).ass.is_null() {
            let raw = CStr::from_ptr((*rect).ass).to_string_lossy();
            for line in raw.lines() {
                if !line.trim().is_empty() {
                    raw_lines.push(line.to_string());
                }
            }
        }
        if let Some(fragment) = subtitle_rect_text(rect) {
            if !fragment.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&fragment);
            }
        }
    }
    sys::avsubtitle_free(&mut subtitle);
    if !text.trim().is_empty() {
        decoded.cues.push(SubtitleCue {
            start_ms,
            end_ms,
            text,
        });
    }
    if collect_ass {
        decoded.ass_raw = raw_lines
            .into_iter()
            .map(|raw| AssRawEvent {
                start_ms,
                end_ms,
                raw,
            })
            .collect();
    }
    decoded
}

/// 从一条 AVSubtitleRect 取文本：优先 text（纯文本字幕），其次 ass（剥样式）。
///
/// 安全性：调用方保证 rect 来自刚解码出的 AVSubtitle。
unsafe fn subtitle_rect_text(rect: *mut sys::AVSubtitleRect) -> Option<String> {
    if rect.is_null() {
        return None;
    }
    let text = (*rect).text;
    if !text.is_null() {
        let value = CStr::from_ptr(text).to_string_lossy().into_owned();
        return Some(normalize_subtitle_text(&value));
    }
    let ass = (*rect).ass;
    if !ass.is_null() {
        let value = CStr::from_ptr(ass).to_string_lossy().into_owned();
        return Some(normalize_subtitle_text(&strip_ass_prefix(&value)));
    }
    None
}

/// FFmpeg ass 解码器给出的行是 ReadOrder,Layer,Style,Name,MarginL,MarginR,MarginV,Effect,Text，
/// 前 8 个逗号之后才是正文。
fn strip_ass_prefix(line: &str) -> String {
    let mut rest = line;
    for _ in 0..8 {
        match rest.find(',') {
            Some(index) => rest = &rest[index + 1..],
            None => return line.to_string(),
        }
    }
    rest.to_string()
}

/// 字幕文本清洗：去 ASS 覆盖标签花括号、反斜杠 N / n 换行、反斜杠 h 空格。
fn normalize_subtitle_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut in_override = false;
    let mut chars = text.chars();
    while let Some(character) = chars.next() {
        match character {
            '{' => in_override = true,
            '}' => in_override = false,
            '\\' if !in_override => match chars.next() {
                Some('N') | Some('n') => output.push('\n'),
                Some('h') => output.push(' '),
                Some(other) => output.push(other),
                None => break,
            },
            _ if !in_override => output.push(character),
            _ => {}
        }
    }
    output.trim().to_string()
}

/// 附件流是不是字体：mimetype 以 font/ 开头，或文件名是 ttf/otf/ttc/otc。
fn attachment_is_font(filename: &str, mimetype: &str) -> bool {
    if mimetype.to_ascii_lowercase().starts_with("font/") {
        return true;
    }
    let lower = filename.to_ascii_lowercase();
    [".ttf", ".otf", ".ttc", ".otc"]
        .iter()
        .any(|extension| lower.ends_with(extension))
}

/// 从 ASS 字幕流的 extradata 取 [Script Info] + [V4+ Styles] 头，并补上 [Events] 的
/// Format 行（libass 解析完整脚本；事件行由解封装线程按包追加）。
///
/// # Safety
/// params 必须是打开容器内仍存活的 AVCodecParameters。
unsafe fn ass_header_from_parameters(params: *mut sys::AVCodecParameters) -> Option<String> {
    if params.is_null() {
        return None;
    }
    let data = (*params).extradata;
    let size = (*params).extradata_size;
    let text = if data.is_null() || size <= 0 {
        String::new()
    } else {
        let bytes = std::slice::from_raw_parts(data as *const u8, size as usize);
        String::from_utf8_lossy(bytes).into_owned()
    };
    Some(normalize_ass_header(text))
}

/// 把 ASS extradata 规整成「[Script Info] / [V4+ Styles] / [Events] 到下一个段头为止」。
///
/// MKV 的 ASS extradata 常带 `[Events]` 里的一堆 Comment，后面还有 `[Aegisub Extradata]`
/// 之类的私有段。渲染时我们把 Dialogue 行直接追加到字符串末尾，如果不截掉后面的段，
/// 事件就落在 `[Aegisub Extradata]` 里，libass 不会渲染（真机实测全透明）。
fn normalize_ass_header(mut text: String) -> String {
    let lower = text.to_ascii_lowercase();
    let Some(events_start) = lower.find("[events]") else {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(
            "\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        );
        return text;
    };
    let events_line_end = text[events_start..]
        .find('\n')
        .map(|offset| events_start + offset + 1)
        .unwrap_or(text.len());
    let mut section_end = text.len();
    let mut offset = events_line_end;
    for line in text[events_line_end..].split_inclusive('\n') {
        if line.trim_start().starts_with('[') {
            section_end = offset;
            break;
        }
        offset += line.len();
    }
    text.truncate(section_end);
    let has_event_format = text[events_line_end..].lines().any(|line| {
        line.trim_start()
            .to_ascii_lowercase()
            .starts_with("format:")
    });
    if !has_event_format {
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(
            "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        );
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// 毫秒 → ASS 的 `H:MM:SS.cc`（厘秒精度，向下取整与 libass 一致）。
fn ass_time_text(ms: i64) -> String {
    let centis = (ms.max(0) / 10) as u64;
    format!(
        "{}:{:02}:{:02}.{:02}",
        centis / 360_000,
        (centis / 6_000) % 60,
        (centis / 100) % 60,
        centis % 100
    )
}

/// FFmpeg `ass` 解码器输出的行（`ReadOrder,Layer,Style,Name,MarginL,MarginR,MarginV,Effect,Text`）
/// → 标准 ASS `Dialogue: Layer,Start,End,Style,Name,MarginL,MarginR,MarginV,Effect,Text`。
/// 样式名、边距、覆盖标签原样保留，交给 libass 规则渲染。
fn ass_dialogue_line(raw: &str, start_ms: i64, end_ms: i64) -> Option<String> {
    let mut fields = raw.splitn(9, ',');
    let _read_order = fields.next()?;
    let layer = fields.next()?;
    let style = fields.next()?;
    let name = fields.next()?;
    let margin_l = fields.next()?;
    let margin_r = fields.next()?;
    let margin_v = fields.next()?;
    let effect = fields.next()?;
    let text = fields.next()?;
    Some(format!(
        "Dialogue: {layer},{start},{end},{style},{name},{margin_l},{margin_r},{margin_v},{effect},{text}",
        start = ass_time_text(start_ms),
        end = ass_time_text(end_ms),
    ))
}

/// 事件正文里的动画范围：
/// - `continuous_animation`：\move / \t / 卡拉OK 等全程变化，事件期间都要节流重绘；
/// - `fade_in_end_ms` / `fade_out_start_ms`：\fade/\fad 的淡入结束、淡出开始；两者之间
///   画面是静态的，只需要渲染一次（10 秒的片头字幕就不会整段烧 CPU）。
/// \blur/\bord/\shad/\pos/\clip 等静态标签不算动画。
fn ass_event_animation(raw: &str, start_ms: i64, end_ms: i64) -> (bool, i64, i64) {
    let continuous = ["\\t(", "\\move(", "\\kf", "\\ko", "\\kt", "\\k", "\\K"]
        .iter()
        .any(|tag| raw.contains(tag));
    let mut fade_in_end_ms = start_ms;
    let mut fade_out_start_ms = end_ms;
    for tag in ["\\fade(", "\\fad("] {
        let Some(position) = raw.find(tag) else {
            continue;
        };
        let rest = &raw[position + tag.len()..];
        let Some(close) = rest.find(')') else {
            break;
        };
        let mut numbers = rest[..close]
            .split(',')
            .filter_map(|value| value.trim().parse::<i64>().ok());
        if let (Some(fade_in), Some(fade_out)) = (numbers.next(), numbers.next()) {
            fade_in_end_ms = start_ms.saturating_add(fade_in.max(0));
            fade_out_start_ms = end_ms.saturating_sub(fade_out.max(0)).max(fade_in_end_ms);
        }
        break;
    }
    (continuous, fade_in_end_ms, fade_out_start_ms)
}

/// 叠加层渲染分辨率：跟随视频宽高比，最大 1920x1080（4K 源不渲染 4K 全屏叠加层）。
fn ass_overlay_size(width: i32, height: i32) -> Option<(u32, u32)> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let (width_f, height_f) = (width as f64, height as f64);
    let scale = (1920.0 / width_f).min(1080.0 / height_f).min(1.0);
    let out_width = ((width_f * scale).round() as u32).max(2) & !1;
    let out_height = ((height_f * scale).round() as u32).max(2) & !1;
    Some((out_width, out_height))
}

/// ASS 脚本自身的坐标分辨率（PlayResX/Y；没有则退回 LayoutResX/Y，再没有按 1920x1080）。
fn parse_ass_resolution(header: &str) -> (u32, u32) {
    let mut play = (None, None);
    let mut layout = (None, None);
    for line in header.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let Ok(number) = value.trim().parse::<u32>() else {
            continue;
        };
        if number < 16 {
            continue;
        }
        match key.trim().to_ascii_lowercase().as_str() {
            "playresx" => play.0 = Some(number),
            "playresy" => play.1 = Some(number),
            "layoutresx" => layout.0 = Some(number),
            "layoutresy" => layout.1 = Some(number),
            _ => {}
        }
    }
    match play {
        (Some(width), Some(height)) => (width, height),
        _ => match layout {
            (Some(width), Some(height)) => (width, height),
            _ => (1920, 1080),
        },
    }
}
/// 轨道标签：标题 > 语言 > 「轨道 N」（与 ffmpeg_decoder::stream_label 同口径）。
fn stream_label(stream: *mut sys::AVStream) -> String {
    if let Some(title) = metadata_value(stream, "title") {
        return title;
    }
    if let Some(language) = metadata_value(stream, "language") {
        return language;
    }
    let index = unsafe { (*stream).index };
    format!("轨道 {}", index + 1)
}

/// 读流元数据字段。
fn metadata_value(stream: *mut sys::AVStream, key: &str) -> Option<String> {
    let key = CString::new(key).ok()?;
    unsafe {
        let entry = sys::av_dict_get((*stream).metadata, key.as_ptr(), ptr::null(), 0);
        if entry.is_null() {
            None
        } else {
            Some(
                CStr::from_ptr((*entry).value)
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    }
}

/// 速率收边。
fn clamp_rate(rate: f64) -> Result<f64, String> {
    if !rate.is_finite() {
        return Err("playback rate must be finite".into());
    }
    Ok(rate.clamp(MIN_PLAYBACK_RATE, MAX_PLAYBACK_RATE))
}

/// FFmpeg avfilter 的最小 opaque 句柄集合。
///
/// `ffmpeg-sys-next` 的默认特性未生成 avfilter 绑定，且这里只需稳定 C API，
/// 因此与 `ass_render.rs` 一样直接声明 FFI；不展开库内部结构体，保证 9.1 系列 ABI 兼容。
mod avfilter_ffi {
    use std::ffi::{c_char, c_int, c_uint, c_void};

    use ffmpeg_sys_next as sys;

    #[repr(C)]
    pub struct AVFilterGraph {
        _opaque: [u8; 0],
    }

    #[repr(C)]
    pub struct AVFilterContext {
        _opaque: [u8; 0],
    }

    #[repr(C)]
    pub struct AVFilter {
        _opaque: [u8; 0],
    }

    pub const AV_BUFFERSRC_FLAG_KEEP_REF: c_int = 1 << 3;

    extern "C" {
        pub fn avfilter_graph_alloc() -> *mut AVFilterGraph;
        pub fn avfilter_graph_free(graph: *mut *mut AVFilterGraph);
        pub fn avfilter_get_by_name(name: *const c_char) -> *const AVFilter;
        pub fn avfilter_graph_create_filter(
            filt_ctx: *mut *mut AVFilterContext,
            filt: *const AVFilter,
            name: *const c_char,
            args: *const c_char,
            opaque: *mut c_void,
            graph_ctx: *mut AVFilterGraph,
        ) -> c_int;
        pub fn avfilter_link(
            src: *mut AVFilterContext,
            srcpad: c_uint,
            dst: *mut AVFilterContext,
            dstpad: c_uint,
        ) -> c_int;
        pub fn avfilter_graph_config(graph: *mut AVFilterGraph, log_ctx: *mut c_void) -> c_int;
        pub fn avfilter_graph_send_command(
            graph: *mut AVFilterGraph,
            target: *const c_char,
            cmd: *const c_char,
            arg: *const c_char,
            res: *mut c_char,
            res_len: c_int,
            flags: c_int,
        ) -> c_int;
        pub fn av_buffersrc_add_frame_flags(
            ctx: *mut AVFilterContext,
            frame: *mut sys::AVFrame,
            flags: c_int,
        ) -> c_int;
        pub fn av_buffersink_get_frame(
            ctx: *mut AVFilterContext,
            frame: *mut sys::AVFrame,
        ) -> c_int;
    }
}

/// 解码线程 → rodio 的保调变速器：`atempo` 以 WSOLA 改倍率而不改采样率 / 音高。
///
/// 只在音频线程使用；`1×` 直接旁路，避免无谓的 WSOLA 固定延迟和失真。倍率变化
/// （含 1× ↔ 非 1×）会重建 graph，避免旧 graph 内残留 PCM 带着旧速度继续输出。
/// 输入固定为 packed f32 双声道（与 `downmix_stereo` 输出一致），输出采样率不变。
struct TempoStretcher {
    graph: *mut avfilter_ffi::AVFilterGraph,
    source: *mut avfilter_ffi::AVFilterContext,
    sink: *mut avfilter_ffi::AVFilterContext,
    input: *mut sys::AVFrame,
    output: *mut sys::AVFrame,
    sample_rate: u32,
    tempo: f64,
    bypassed: bool,
    started: bool,
    failed: bool,
    flushed: bool,
    input_queue: VecDeque<[f32; 2]>,
    output_queue: VecDeque<[f32; 2]>,
    input_pts: i64,
}

impl TempoStretcher {
    fn push_input(&mut self, frame: [f32; 2]) {
        self.input_queue.push_back(frame);
    }

    fn pop_input(&mut self) -> Option<[f32; 2]> {
        self.input_queue.pop_front()
    }

    fn input_len(&self) -> usize {
        self.input_queue.len()
    }

    fn output_len(&self) -> usize {
        self.output_queue.len()
    }

    fn new(sample_rate: u32) -> Self {
        Self {
            graph: ptr::null_mut(),
            source: ptr::null_mut(),
            sink: ptr::null_mut(),
            input: ptr::null_mut(),
            output: ptr::null_mut(),
            sample_rate: sample_rate.max(8_000),
            tempo: 1.0,
            bypassed: true,
            started: false,
            failed: false,
            flushed: false,
            input_queue: VecDeque::new(),
            output_queue: VecDeque::new(),
            input_pts: 0,
        }
    }

    fn reset(&mut self) {
        self.free_graph();
        self.bypassed = true;
        self.started = false;
        self.flushed = false;
        self.input_queue.clear();
        self.output_queue.clear();
        self.input_pts = 0;
        self.tempo = 1.0;
        self.failed = false;
    }

    fn set_tempo(&mut self, tempo: f64) {
        let changed = (self.tempo - tempo).abs() > 1e-9;
        self.tempo = tempo;
        if self.bypassed && (tempo - 1.0).abs() > 1e-9 {
            self.bypassed = false;
            self.started = false;
            self.flushed = false;
            self.input_pts = 0;
            self.failed = false;
        } else if !self.bypassed && (tempo - 1.0).abs() <= 1e-9 {
            // 预填到 input_queue 的 PCM 已成为 playback clock 的一部分，切回 1× 也
            // 必须先放完，不能连同 cursor 一起丢弃造成跳音。
            self.free_graph();
            self.bypassed = true;
            self.started = false;
            self.flushed = false;
            self.output_queue.clear();
            self.input_pts = 0;
            self.tempo = 1.0;
            self.failed = false;
        } else if changed && !self.bypassed {
            // 倍率切换保留输入队列：已从 AudioQueue 取出的 PCM 不能丢。只重建
            // 已产生的 WSOLA 输出与图，源游标仍由 AudioSource 按实际输入推进。
            self.clear_output_queue();
            self.rebuild_graph_keep_input();
        } else if !self.bypassed && self.tempo != 1.0 && self.graph.is_null() && !self.failed {
            self.rebuild_graph_keep_input();
        }
    }

    fn rebuild_graph(&mut self) {
        self.free_graph();
        self.bypassed = false;
        self.started = false;
        self.flushed = false;
        self.failed = false;
        self.input_queue.clear();
        self.output_queue.clear();
        self.input_pts = 0;
    }

    fn rebuild_graph_keep_input(&mut self) {
        let input = std::mem::take(&mut self.input_queue);
        self.rebuild_graph();
        self.input_queue = input;
    }

    fn free_graph(&mut self) {
        unsafe {
            if !self.input.is_null() {
                sys::av_frame_free(&mut self.input);
            }
            if !self.output.is_null() {
                sys::av_frame_free(&mut self.output);
            }
            if !self.graph.is_null() {
                avfilter_ffi::avfilter_graph_free(&mut self.graph);
            }
        }
        self.source = ptr::null_mut();
        self.sink = ptr::null_mut();
    }

    fn ensure_graph(&mut self) -> bool {
        if self.failed {
            return false;
        }
        if !self.graph.is_null() {
            return true;
        }
        let rate = self.sample_rate;
        let filter =
            match unsafe { avfilter_ffi::avfilter_get_by_name(b"atempo\0".as_ptr().cast()) } {
                filter if !filter.is_null() => filter,
                _ => {
                    self.failed = true;
                    return false;
                }
            };
        let abuffer =
            match unsafe { avfilter_ffi::avfilter_get_by_name(b"abuffer\0".as_ptr().cast()) } {
                filter if !filter.is_null() => filter,
                _ => {
                    self.failed = true;
                    return false;
                }
            };
        let abuffersink =
            match unsafe { avfilter_ffi::avfilter_get_by_name(b"abuffersink\0".as_ptr().cast()) } {
                filter if !filter.is_null() => filter,
                _ => {
                    self.failed = true;
                    return false;
                }
            };
        let graph = unsafe { avfilter_ffi::avfilter_graph_alloc() };
        if graph.is_null() {
            self.failed = true;
            return false;
        }
        let source_args =
            format!("time_base=1/{rate}:sample_rate={rate}:sample_fmt=flt:channel_layout=stereo");
        let sink_args = CString::new(format!(
            "sample_formats=flt:samplerates={rate}:channel_layouts=stereo"
        ));
        let source_args = match CString::new(source_args) {
            Ok(args) => args,
            Err(_) => {
                let mut graph = graph;
                unsafe { avfilter_ffi::avfilter_graph_free(&mut graph) };
                self.failed = true;
                return false;
            }
        };
        let sink_args = match sink_args {
            Ok(args) => args,
            Err(_) => {
                let mut graph = graph;
                unsafe { avfilter_ffi::avfilter_graph_free(&mut graph) };
                self.failed = true;
                return false;
            }
        };
        let mut source = ptr::null_mut();
        let mut sink = ptr::null_mut();
        let mut tempo_ctx = ptr::null_mut();
        let created = (|| -> c_int {
            let rc = unsafe {
                avfilter_ffi::avfilter_graph_create_filter(
                    &mut source,
                    abuffer,
                    b"in\0".as_ptr().cast(),
                    source_args.as_ptr(),
                    ptr::null_mut(),
                    graph,
                )
            };
            if rc < 0 {
                return rc;
            }
            let rc = unsafe {
                avfilter_ffi::avfilter_graph_create_filter(
                    &mut tempo_ctx,
                    filter,
                    b"tempo\0".as_ptr().cast(),
                    b"tempo=1.0\0".as_ptr().cast(),
                    ptr::null_mut(),
                    graph,
                )
            };
            if rc < 0 {
                return rc;
            }
            let rc = unsafe {
                avfilter_ffi::avfilter_graph_create_filter(
                    &mut sink,
                    abuffersink,
                    b"out\0".as_ptr().cast(),
                    sink_args.as_ptr(),
                    ptr::null_mut(),
                    graph,
                )
            };
            if rc < 0 {
                return rc;
            }
            let rc = unsafe { avfilter_ffi::avfilter_link(source, 0, tempo_ctx, 0) };
            if rc < 0 {
                return rc;
            }
            let rc = unsafe { avfilter_ffi::avfilter_link(tempo_ctx, 0, sink, 0) };
            if rc < 0 {
                return rc;
            }
            unsafe { avfilter_ffi::avfilter_graph_config(graph, ptr::null_mut()) }
        })();
        if created < 0 {
            let mut graph = graph;
            unsafe { avfilter_ffi::avfilter_graph_free(&mut graph) };
            self.failed = true;
            return false;
        }
        let input = unsafe { sys::av_frame_alloc() };
        let output = unsafe { sys::av_frame_alloc() };
        if input.is_null() || output.is_null() {
            if !input.is_null() {
                let mut frame = input;
                unsafe { sys::av_frame_free(&mut frame) };
            }
            if !output.is_null() {
                let mut frame = output;
                unsafe { sys::av_frame_free(&mut frame) };
            }
            let mut graph = graph;
            unsafe { avfilter_ffi::avfilter_graph_free(&mut graph) };
            self.failed = true;
            return false;
        }
        self.graph = graph;
        self.source = source;
        self.sink = sink;
        self.input = input;
        self.output = output;
        self.apply_tempo();
        !self.failed
    }

    fn apply_tempo(&mut self) {
        if self.graph.is_null() {
            return;
        }
        if let Ok(value) = CString::new(format!("{:.6}", self.tempo)) {
            let rc = unsafe {
                avfilter_ffi::avfilter_graph_send_command(
                    self.graph,
                    b"tempo\0".as_ptr().cast(),
                    b"tempo\0".as_ptr().cast(),
                    value.as_ptr(),
                    ptr::null_mut(),
                    0,
                    0,
                )
            };
            if rc < 0 {
                self.failed = true;
            }
        } else {
            self.failed = true;
        }
    }

    fn clear_output_queue(&mut self) {
        self.output_queue.clear();
        self.input_pts = 0;
        self.started = false;
        self.flushed = false;
        if self.output.is_null() || self.sink.is_null() {
            return;
        }
        while unsafe { avfilter_ffi::av_buffersink_get_frame(self.sink, self.output) } >= 0 {
            unsafe { sys::av_frame_unref(self.output) };
        }
    }

    fn feed_frame(&mut self, frame: &[[f32; 2]]) -> bool {
        if frame.is_empty() || self.input.is_null() || self.source.is_null() {
            return false;
        }
        unsafe {
            sys::av_frame_unref(self.input);
            (*self.input).format = sys::AVSampleFormat::AV_SAMPLE_FMT_FLT as c_int;
            (*self.input).sample_rate = self.sample_rate as c_int;
            (*self.input).nb_samples = frame.len() as c_int;
            (*self.input).pts = self.input_pts;
            (*self.input).ch_layout.order = sys::AVChannelOrder::AV_CHANNEL_ORDER_NATIVE;
            (*self.input).ch_layout.nb_channels = 2;
            (*self.input).ch_layout.u.mask = sys::AV_CH_LAYOUT_STEREO as u64;
            if sys::av_frame_get_buffer(self.input, 0) < 0 {
                return false;
            }
            if sys::av_frame_make_writable(self.input) < 0 {
                return false;
            }
            let data = (*self.input).data[0];
            let linesize = (*self.input).linesize[0] as usize;
            if data.is_null() || linesize < frame.len() * 2 * std::mem::size_of::<f32>() {
                return false;
            }
            let samples = std::slice::from_raw_parts_mut(data as *mut f32, frame.len() * 2);
            for (index, [left, right]) in frame.iter().enumerate() {
                samples[index * 2] = *left;
                samples[index * 2 + 1] = *right;
            }
            self.input_pts = self.input_pts.saturating_add(frame.len() as i64);
            avfilter_ffi::av_buffersrc_add_frame_flags(
                self.source,
                self.input,
                avfilter_ffi::AV_BUFFERSRC_FLAG_KEEP_REF,
            ) >= 0
        }
    }

    fn drain_output(&mut self) -> bool {
        if self.output.is_null() || self.sink.is_null() {
            return false;
        }
        let mut produced = false;
        loop {
            let rc = unsafe { avfilter_ffi::av_buffersink_get_frame(self.sink, self.output) };
            if rc < 0 {
                break;
            }
            let nb_samples = unsafe { (*self.output).nb_samples.max(0) as usize };
            let data = unsafe { (*self.output).data[0] };
            let linesize = unsafe { (*self.output).linesize[0] };
            let format_ok = unsafe {
                (*self.output).format == sys::AVSampleFormat::AV_SAMPLE_FMT_FLT as c_int
                    && (*self.output).ch_layout.nb_channels == 2
            };
            if !format_ok {
                self.failed = true;
                unsafe { sys::av_frame_unref(self.output) };
                break;
            }
            if !data.is_null() && linesize > 0 && nb_samples > 0 {
                let samples = unsafe {
                    std::slice::from_raw_parts(
                        data as *const f32,
                        (nb_samples * 2).min(linesize as usize / std::mem::size_of::<f32>()),
                    )
                };
                for chunk in samples.chunks_exact(2) {
                    self.output_queue.push_back([chunk[0], chunk[1]]);
                }
                produced = true;
            }
            unsafe { sys::av_frame_unref(self.output) };
        }
        produced
    }

    /// 向 graph 持续喂入输入队列，并在需要时把输出补到队列里；源关闭后做最终 EOF flush。
    fn next_frame(
        &mut self,
        closed: bool,
        lead_frames: u64,
        write: &mut dyn FnMut([f32; 2]),
    ) -> bool {
        if self.bypassed {
            return false;
        }
        if !self.ensure_graph() {
            return false;
        }
        if lead_frames > 0 {
            return false;
        }
        let target = Self::INPUT_CHUNK_FRAMES;
        // 高、低水位之间留滞回区：低于低水位才补到高水位，避免每次只剩尾数就喂入
        // 一小块，把 WSOLA 的连续窗口切碎。
        let want_output = self.output_queue.len() < Self::OUTPUT_LOW_WATER;
        while (want_output || self.output_queue.is_empty())
            && self.output_queue.len() < Self::OUTPUT_HIGH_WATER
            && !self.input_queue.is_empty()
        {
            let chunk_len = target.min(self.input_queue.len());
            let mut input = Vec::with_capacity(target);
            for _ in 0..chunk_len {
                if let Some(frame) = self.input_queue.pop_front() {
                    input.push(frame);
                }
            }
            if !self.feed_frame(&input) {
                self.failed = true;
                break;
            }
            self.started = true;
            self.drain_output();
            if self.failed {
                break;
            }
        }
        if closed && self.input_queue.is_empty() && !self.source.is_null() && !self.flushed {
            unsafe {
                avfilter_ffi::av_buffersrc_add_frame_flags(self.source, ptr::null_mut(), 0);
            }
            self.drain_output();
            self.flushed = true;
        }
        if let Some(frame) = self.output_queue.pop_front() {
            write(frame);
            true
        } else {
            false
        }
    }

    const INPUT_CHUNK_FRAMES: usize = 1_024;
    /// `atempo` 在 48 kHz 下的 WSOLA 窗口约 2048 帧；输出低于低水位时补到高水位，
    /// 让 WSOLA 连续处理数个完整输入块，避免每轮耗尽后再喂料造成顿挫。
    const OUTPUT_LOW_WATER: usize = 2_048;
    const OUTPUT_HIGH_WATER: usize = 4_096;
}

impl Drop for TempoStretcher {
    fn drop(&mut self) {
        self.free_graph();
    }
}

// 安全性：TempoStretcher 只作为 AudioSource 的字段随 rodio 音频线程独占移动，
// 内部 opaque 指针不会在多个线程间并发访问。
unsafe impl Send for TempoStretcher {}

/// 音量收边。
fn clamp_volume(volume: f32) -> f32 {
    if volume.is_finite() {
        volume.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// seek 目标收边：负数归 0，给了时长就收到 [0, duration]。
fn clamp_seek_ms(position_ms: i64, duration_ms: Option<i64>) -> i64 {
    let clamped = position_ms.max(0);
    match duration_ms {
        Some(duration) if duration > 0 => clamped.min(duration),
        _ => clamped,
    }
}

/// 是否流式 URI（看协议前缀即可；TDLib 的 RangeServer 也是 http）。
fn is_streaming_uri(uri: &str) -> bool {
    let lower = uri.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("rtmp://")
        || lower.starts_with("rtsp://")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ended_restart_reopens_audio_before_playback() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let media = root.join("target/atempo-orig.wav");
        if !media.exists() {
            return;
        }
        let mut player = FFmpegPlayer::new(MediaKind::Audio, root).expect("create ffmpeg player");
        player.load(&media.to_string_lossy()).expect("load wav");
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_track = false;
        while Instant::now() < deadline {
            let events = player.poll();
            if events
                .iter()
                .any(|event| matches!(event, PlayerEvent::DurationMs(duration) if *duration > 0))
            {
                saw_track = true;
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(saw_track, "wav should expose a duration");
        player.play().expect("play wav");
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && player.state != PlayerState::Ended {
            player.poll();
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(player.state, PlayerState::Ended);
        let generation = player.audio_debug_stats().2;
        player.play().expect("replay wav");
        let deadline = Instant::now() + Duration::from_millis(200);
        let mut stats = player.audio_debug_stats();
        while Instant::now() < deadline && stats.0 == 0 {
            thread::sleep(Duration::from_millis(2));
            stats = player.audio_debug_stats();
        }
        assert!(
            stats.0 > 0,
            "prebuffer should refill after replay (len={} closed={} generation={})",
            stats.0,
            stats.1,
            stats.2
        );
        assert!(!stats.1, "EOS flag must clear synchronously");
        assert!(
            stats.2 > generation,
            "new audio generation must start before seek"
        );
    }

    #[test]
    fn looping_audio_refills_after_second_boundary() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let media = root.join("target/tempo-smoke.wav");
        if !media.exists() {
            return;
        }
        let mut player = FFmpegPlayer::new(MediaKind::Audio, root).expect("create ffmpeg player");
        player.load(&media.to_string_lossy()).expect("load wav");
        player.set_loop(true);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && player.audio_debug_stats().3 == 0 {
            player.poll();
            thread::sleep(Duration::from_millis(5));
        }
        player.play().expect("play wav");
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && player.state != PlayerState::Playing {
            player.poll();
            thread::sleep(Duration::from_millis(5));
        }
        let start_generation = player.audio_debug_stats().2;
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut looped = false;
        while Instant::now() < deadline {
            player.poll();
            let stats = player.audio_debug_stats();
            if stats.2 > start_generation && stats.0 > 0 && !stats.1 {
                looped = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            looped,
            "loop should start a fresh generation and refill audio"
        );
    }

    #[test]
    fn rate_switch_replaces_precomputed_audio() {
        let queue = AudioQueue::new();
        let ring = Arc::new(AudioRing::new(queue.generation()));
        queue.attach_ring(&ring);
        ring.append(0, 1.0, &[[0.25, 0.25]; 512]);
        assert_eq!(ring.len(), 512);
        let epoch = ring.rate_epoch();
        queue.set_playback_rate(1.5);
        assert!(ring.rate_epoch() > epoch);
        assert_eq!(ring.take_prepared(epoch).len(), 0);
        assert_eq!(ring.len(), 0);
        ring.append(0, 1.5, &[[0.5, 0.5]; 256]);
        assert_eq!(ring.len(), 256);
    }

    #[test]
    fn video_file_loops_twice_with_audio_buffer() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let media = root.join("target/loop2s.mp4");
        if !media.exists() {
            return;
        }
        for rate in [1.0, 2.0] {
            let mut player =
                FFmpegPlayer::new(MediaKind::Video, root).expect("create video player");
            player.load(&media.to_string_lossy()).expect("load mp4");
            player.set_loop(true);
            player.set_rate(rate).expect("set rate");
            let deadline = Instant::now() + Duration::from_secs(4);
            while Instant::now() < deadline && player.audio_debug_stats().3 == 0 {
                player.poll();
                thread::sleep(Duration::from_millis(5));
            }
            player.play().expect("play mp4");
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline && player.state != PlayerState::Playing {
                player.poll();
                if player.pull_frame().is_some() {
                    player.mark_frame_presented();
                }
                thread::sleep(Duration::from_millis(10));
            }
            let start_generation = player.audio_debug_stats().2;
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut looped = false;
            while Instant::now() < deadline {
                player.poll();
                if player.pull_frame().is_some() {
                    player.mark_frame_presented();
                }
                let stats = player.audio_debug_stats();
                if stats.2 > start_generation && stats.0 > 0 && !stats.1 {
                    looped = true;
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert!(looped, "mp4 at {rate}x must refill audio after first pass");
        }
    }

    #[test]
    fn ended_video_replay_waits_for_audio_generation() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let media = root.join("target/loop2s.mp4");
        if !media.exists() {
            return;
        }
        for rate in [1.0, 2.0] {
            let mut player =
                FFmpegPlayer::new(MediaKind::Video, root).expect("create video player");
            player.load(&media.to_string_lossy()).expect("load mp4");
            player.set_rate(rate).expect("set rate");
            let deadline = Instant::now() + Duration::from_secs(4);
            while Instant::now() < deadline && player.audio_debug_stats().3 == 0 {
                player.poll();
                thread::sleep(Duration::from_millis(5));
            }
            player.play().expect("play mp4");
            let deadline = Instant::now() + Duration::from_secs(6);
            while Instant::now() < deadline && player.state != PlayerState::Ended {
                player.poll();
                if player.pull_frame().is_some() {
                    player.mark_frame_presented();
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(player.state, PlayerState::Ended, "mp4 should reach EOS");
            let generation = player.audio_debug_stats().2;
            player.play().expect("replay mp4");
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut replayed = false;
            while Instant::now() < deadline {
                player.poll();
                if player.pull_frame().is_some() {
                    player.mark_frame_presented();
                }
                let stats = player.audio_debug_stats();
                if stats.2 > generation && stats.0 > 0 && !stats.1 {
                    replayed = true;
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert!(
                replayed,
                "mp4 at {rate}x must refill audio when replayed from Ended"
            );
        }
    }

    #[test]
    fn tempo_stretcher_keeps_continuous_output() {
        let shared = Arc::new(Shared::new());
        shared.audio.set_sample_rate(48_000);
        shared.audio.set_playback_rate(1.5);
        let samples: Vec<f32> = (0..48_000)
            .flat_map(|index| {
                let phase = index as f32 * 2.0 * std::f32::consts::PI * 440.0 / 48_000.0;
                [phase.sin() * 0.5, phase.sin() * 0.5]
            })
            .collect();
        shared.audio.try_push(&samples, Some(0));
        let mut source = AudioSource::new(
            Arc::clone(&shared.audio),
            SampleRate::new(48_000).expect("rate"),
            Arc::downgrade(&shared),
        );
        source.target_rate = 1.5;
        let frames = source.fill_batch(24_000);
        assert!(frames.len() >= 24_000, "atempo should produce steady audio");
        let silent_run = frames
            .windows(128)
            .filter(|window| window.iter().all(|frame| frame[0].abs() < 0.0001))
            .count();
        assert_eq!(
            silent_run, 0,
            "atempo output should not contain silent gaps"
        );
    }

    #[test]
    fn video_boundary_audio_source_is_not_permanently_silent() {
        let shared = Arc::new(Shared::new());
        shared.audio.set_sample_rate(48_000);
        shared.audio.set_playback_rate(2.0);
        shared.audio.begin_seek(false);
        let samples: Vec<f32> = (0..9_600)
            .flat_map(|index| {
                let phase = index as f32 * 2.0 * std::f32::consts::PI * 440.0 / 48_000.0;
                [phase.sin() * 0.5, phase.sin() * 0.5]
            })
            .collect();
        assert_eq!(shared.audio.try_push(&samples, Some(0)), samples.len());
        let mut source = AudioSource::new(
            Arc::clone(&shared.audio),
            SampleRate::new(48_000).expect("rate"),
            Arc::downgrade(&shared),
        );
        source.target_rate = 2.0;
        let first = source.fill_batch(9_600);
        assert!(
            first.iter().any(|frame| frame[0].abs() > 0.001),
            "first generation must emit steady audio"
        );
        shared.audio.finish();
        let tail: Vec<_> = (0..256).flat_map(|_| source.fill_batch(1)).collect();
        assert!(
            tail.iter().any(|frame| frame[0].abs() > 0.001),
            "EOS should still emit the queued tail"
        );
        shared.audio.restart(false);
        assert_eq!(shared.audio.try_push(&samples, Some(0)), samples.len());
        let second = source.fill_batch(9_600);
        assert!(
            second.iter().any(|frame| frame[0].abs() > 0.001),
            "second generation must recover from EOS"
        );
    }

    #[test]
    fn audio_output_reopens_after_stop() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let media = root.join("target/atempo-orig.wav");
        if !media.exists() {
            return;
        }
        let mut player = FFmpegPlayer::new(MediaKind::Audio, root).expect("create player");
        player.load(&media.to_string_lossy()).expect("load wav");
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && player.audio_debug_stats().3 == 0 {
            player.poll();
            thread::sleep(Duration::from_millis(5));
        }
        player.play().expect("play wav");
        thread::sleep(Duration::from_millis(120));
        player.pause().expect("pause wav");
        thread::sleep(Duration::from_millis(30));
        player.play().expect("resume wav");
        thread::sleep(Duration::from_millis(80));
        let stats = player.audio_debug_stats();
        assert!(stats.0 > 0, "resume should keep the output prebuffer");
    }
}
