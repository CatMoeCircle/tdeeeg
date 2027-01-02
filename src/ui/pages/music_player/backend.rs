//! rodio 音频后端：设备/mixer 生命周期、解码与多声道下混。

use super::clamp_unit;
use super::types::{AudioBackend, AudioBackendEvent, AudioError};
use crate::tdlib::stream_source::{ByteSource, SourceError};
use rodio::mixer::Mixer;
use rodio::source::{SeekError, UniformSourceIterator};
use rodio::{
    ChannelCount, Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, SampleRate, Source,
};
use std::collections::VecDeque;
use std::fs::File;
use std::io::BufReader;
use std::io::{self, Read, Seek, SeekFrom};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// 多声道解码流 → 双声道立体声（5.1 / 7.1 等）。
///
/// rodio 0.23 在自己的 mixer 里把音源转换到设备声道数时只保留前 N 个声道、其余直接丢弃
///（Mixer::add → ChannelCountConverter），设备默认是 2 声道，于是 5.1 的 FC（人声中置）、
/// LFE、SL/SR 全被丢掉；更糟的是 Mixer 在 Player 还没 append 音源时就按空队列取走了
/// channels() == 1 和 current_span_len() == Some(512)，等音源真正开始播放时按 6 声道重新
/// bootstrap，而输入位置已经前进 512 个样本（512 % 6 == 2），整个交织流错位两个样本。
/// 实际（探针见 docs/changes 记录）在 2 声道设备上，5.1 FLAC 的输出是 L = FC、R = LFE：
/// 人声会集中到左声道，伴奏（FL/FR）几乎听不到。
///
/// 所以在交给 rodio 之前先按标准矩阵下混成 2 声道。系数与 ffmpeg 的 5.1 → stereo 默认矩阵
/// 一致（实际拟合：FL 1.0、FC 0.7071、SL 0.7071，LFE 不参与），Windows 自带播放器也是这样
/// 下混的：
///   L = FL + 0.7071·FC + 0.7071·BL，R = FR + 0.7071·FC + 0.7071·BR。
/// 2 声道源逐样本透传（不做任何增益），单声道复制到左右。
struct StereoDownmix<I> {
    inner: I,
    source_channels: usize,
    frame: Vec<f32>,
    pending: Option<[f32; 2]>,
    next: usize,
}

impl<I> StereoDownmix<I>
where
    I: Source<Item = f32>,
{
    /// 中置/环绕下混权重：0.7071（-3 dB）。
    const SIDE_GAIN: f32 = std::f32::consts::FRAC_1_SQRT_2;

    fn new(inner: I) -> Self {
        let source_channels = inner.channels().get() as usize;
        Self {
            inner,
            source_channels,
            frame: vec![0.0; source_channels],
            pending: None,
            next: 0,
        }
    }

    /// 从内层音源读一帧（source_channels 个样本）并算出左右声道。
    fn pull_frame(&mut self) -> Option<[f32; 2]> {
        for slot in self.frame.iter_mut() {
            *slot = self.inner.next()?;
        }
        let f = &self.frame[..];
        let g = Self::SIDE_GAIN;
        // 声道顺序按 Windows/WAVE 约定：1 mono；2 FL FR；3 FL FR FC；4 FL FR BL BR；
        // 5 FL FR FC BL BR；6 FL FR FC LFE BL BR（5.1）；7 FL FR FC LFE BC SL SR；
        // 8 FL FR FC LFE BL BR SL SR（7.1）。8 声道以上按 7.1 取前 8 个声道。
        let pair = match self.source_channels {
            1 => [f[0], f[0]],
            2 => [f[0], f[1]],
            3 => [f[0] + g * f[2], f[1] + g * f[2]],
            4 => [f[0] + g * f[2], f[1] + g * f[3]],
            5 => [f[0] + g * f[2] + g * f[3], f[1] + g * f[2] + g * f[4]],
            6 => [f[0] + g * f[2] + g * f[4], f[1] + g * f[2] + g * f[5]],
            7 => [
                f[0] + g * f[2] + g * f[4] + g * f[5],
                f[1] + g * f[2] + g * f[4] + g * f[6],
            ],
            _ => [
                f[0] + g * f[2] + g * f[4] + g * f[6],
                f[1] + g * f[2] + g * f[5] + g * f[7],
            ],
        };
        Some(pair)
    }
}

impl<I> Iterator for StereoDownmix<I>
where
    I: Source<Item = f32>,
{
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.pending.is_none() {
            self.pending = Some(self.pull_frame()?);
            self.next = 0;
        }
        // 上一行刚填过 pending；拿不到表示源已结束，直接收尾（H12）。
        let pair = self.pending?;
        let sample = pair[self.next];
        self.next += 1;
        if self.next == 2 {
            self.pending = None;
        }
        Some(sample)
    }
}

impl<I> Source for StereoDownmix<I>
where
    I: Source<Item = f32>,
{
    /// 不报告跨度长度：rodio 的 UniformSourceIterator 会按跨度重建重采样器，
    /// 而跨度不保证落在声道帧边界上（上面 512 % 6 == 2 就是这么错位的），这里不限制跨度。
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        ChannelCount::new(2).expect("stereo is non-zero")
    }

    fn sample_rate(&self) -> SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.pending = None;
        self.next = 0;
        self.inner.try_seek(pos)
    }
}

/// 流式读取的缓冲块：与 RangeServer 的 STREAM_CHUNK 一致，减少对 TDLib 前缀的细碎等待。
const STREAM_READ_CHUNK: usize = 64 * 1024;
/// 音频回调每次从共享环形缓冲取到线程本地的样本数（立体声帧 × 2）。
const LOCAL_BUFFER_SAMPLES: usize = 512 * 2;
/// 解码线程每批产出的样本数（立体声帧 × 2）。
const DECODE_CHUNK_SAMPLES: usize = 2048 * 2;
/// 共享环形缓冲的上限（约 170ms @ 48kHz）：够抗调度抖动，又不会让内存随曲目时长增长。
const RING_HIGH_WATER: usize = 8192 * 2;
/// 解码线程等待条件变量时的兜底超时：暂停 / 停止即使漏掉一次 notify 也能自行醒来。
const WORKER_WAIT: Duration = Duration::from_millis(20);

/// 需要 Send + Sync 的读写定位源：本地文件与 TDLib 流式源统一成 trait object 交给解码线程。
trait ReadSeek: Read + Seek + Send + Sync {}
impl<T: Read + Seek + Send + Sync> ReadSeek for T {}

/// 曲目加载来源。
enum LoadKind {
    Local(PathBuf),
    Stream(Arc<dyn ByteSource>),
}

/// 解码线程与音频回调共享的状态。锁只保护短小的环形缓冲 / 位置更新，不跨网络或解码调用持有。
struct Shared {
    ring: VecDeque<f32>,
    generation: u64,
    position_ns: u64,
    duration_ns: u64,
    /// 最新待执行的寻址目标；连续拖动只保留最后一个目标。
    pending_seek: Option<u64>,
    /// 连续寻址开始前的真实播放位置：最终寻址失败时恢复到这里。
    seek_anchor_ns: Option<u64>,
    /// 是否允许 UI 的新寻址打断当前解码读取（打开 / 寻址期间为 false，避免打断自己）。
    abandon_allowed: bool,
    worker_done: bool,
    worker_failed: bool,
}

/// 一首曲目的播放管线：音频回调只读内存，解码 / 网络读取全部在独立线程。
struct TrackControl {
    shared: Mutex<Shared>,
    changed: Condvar,
    paused: AtomicBool,
    stopped: Arc<AtomicBool>,
    /// 新寻址要中断解码线程当前的阻塞读取；打开完成前不置位，避免打断初始化解码器。
    read_abandon: Arc<AtomicBool>,
    finished: AtomicBool,
    /// 与 `shared.generation` 同步：音频回调每条样本只读一次原子值，发现切歌 / 寻址就丢掉本地缓存。
    generation: AtomicU64,
    volume_bits: AtomicU32,
    events: Mutex<VecDeque<AudioBackendEvent>>,
    /// 流式源句柄：停止 / 切歌时主动 cancel，唤醒阻塞在 TDLib 读取上的解码线程。
    source: Mutex<Option<Arc<dyn ByteSource>>>,
}

impl TrackControl {
    fn new(volume: f32, start: Duration, paused: bool) -> Self {
        Self {
            shared: Mutex::new(Shared {
                ring: VecDeque::new(),
                generation: 0,
                position_ns: duration_to_ns(start),
                duration_ns: 0,
                pending_seek: None,
                seek_anchor_ns: None,
                abandon_allowed: false,
                worker_done: false,
                worker_failed: false,
            }),
            changed: Condvar::new(),
            paused: AtomicBool::new(paused),
            stopped: Arc::new(AtomicBool::new(false)),
            read_abandon: Arc::new(AtomicBool::new(false)),
            finished: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            volume_bits: AtomicU32::new(clamp_unit(volume).to_bits()),
            events: Mutex::new(VecDeque::new()),
            source: Mutex::new(None),
        }
    }

    fn lock_shared(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn push_event(&self, event: AudioBackendEvent) {
        self.events
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push_back(event);
    }

    fn take_events(&self) -> Vec<AudioBackendEvent> {
        self.events
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .drain(..)
            .collect()
    }

    fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        {
            let mut shared = self.lock_shared();
            shared.pending_seek = None;
            shared.abandon_allowed = false;
            shared.ring.clear();
            self.read_abandon.store(true, Ordering::Release);
            self.changed.notify_all();
        }
        let source = self
            .source
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        if let Some(source) = source {
            source.cancel();
        }
    }

    fn set_volume(&self, volume: f32) {
        self.volume_bits
            .store(clamp_unit(volume).to_bits(), Ordering::Relaxed);
    }

    fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
        self.changed.notify_all();
    }

    fn position(&self) -> Duration {
        Duration::from_nanos(self.lock_shared().position_ns)
    }
}

/// 音频回调看到的音源：只从共享环形缓冲取 PCM，缓冲空了输出静音，绝不等待网络 / 解码线程。
struct BufferedSource {
    control: Arc<TrackControl>,
    sample_rate: SampleRate,
    channels: ChannelCount,
    generation: u64,
    local: VecDeque<f32>,
}

enum Refill {
    Samples,
    Empty,
    Finished,
}

impl BufferedSource {
    fn new(control: Arc<TrackControl>, sample_rate: SampleRate, channels: ChannelCount) -> Self {
        let generation = control.generation.load(Ordering::Acquire);
        Self {
            control,
            sample_rate,
            channels,
            generation,
            local: VecDeque::with_capacity(LOCAL_BUFFER_SAMPLES),
        }
    }

    /// 把共享缓冲的一小段搬到线程本地；寻址换代时丢弃旧样本。
    fn refill(&mut self) -> Refill {
        let mut shared = self.control.lock_shared();
        if shared.generation != self.generation {
            self.local.clear();
            self.generation = shared.generation;
        }
        if !self.local.is_empty() {
            return Refill::Samples;
        }
        let take = shared.ring.len().min(LOCAL_BUFFER_SAMPLES);
        if take > 0 {
            self.local.extend(shared.ring.drain(..take));
            // 位置按「交给音频回调的样本」推进：最多领先设备实际播放一个本地缓冲（约 11ms）。
            let ns = frames_to_ns(take / self.channels.get() as usize, self.sample_rate);
            let mut position = shared.position_ns.saturating_add(ns);
            if shared.duration_ns > 0 {
                position = position.min(shared.duration_ns);
            }
            shared.position_ns = position;
            self.control.changed.notify_one();
            return Refill::Samples;
        }
        if shared.worker_done {
            // 失败同样走这里：是否自然播完由 next() 检查 worker_failed，失败只发事件。
            return Refill::Finished;
        }
        // 缓冲暂时为空：输出静音并保留音源，设备回调绝不等待解码 / 网络线程。
        Refill::Empty
    }
}

impl Iterator for BufferedSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.control.stopped.load(Ordering::Acquire) {
            return None;
        }
        let generation = self.control.generation.load(Ordering::Acquire);
        if generation != self.generation {
            self.local.clear();
            self.generation = generation;
        }
        if self.control.paused.load(Ordering::Acquire) {
            return Some(0.0);
        }
        match self.refill() {
            Refill::Samples => {}
            Refill::Empty => return Some(0.0),
            Refill::Finished => {
                if !self.control.lock_shared().worker_failed {
                    self.control.finished.store(true, Ordering::Release);
                }
                return None;
            }
        }
        let sample = self.local.pop_front()?;
        let volume = f32::from_bits(self.control.volume_bits.load(Ordering::Relaxed));
        Some(sample * volume)
    }
}

impl Source for BufferedSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> SampleRate {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

fn duration_to_ns(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

fn frames_to_ns(frames: usize, sample_rate: SampleRate) -> u64 {
    let ns = (frames as u128).saturating_mul(1_000_000_000) / sample_rate.get() as u128;
    u64::try_from(ns).unwrap_or(u64::MAX)
}

/// ByteSource（TDLib 边下边写的前缀文件）→ Read + Seek，交给 Symphonia 解码。
/// read_at 在数据未到时阻塞，直到 file_stream 把对应窗口下载好或超时（SourceError → io::Error）。
struct SourceReader {
    source: Arc<dyn ByteSource>,
    pos: u64,
    /// 所属曲目已停止 / 已切歌：阻塞中的 TDLib 读取必须立刻退出，不和新曲目争下载窗口。
    abandoned: Arc<AtomicBool>,
    /// 曲目停止标记：与寻址中断分开，避免寻址结束清标记时把停止也一起清掉。
    stopped: Arc<AtomicBool>,
    /// 记录底层读取错误：rodio 的解码迭代器在 IO 失败时只返回 None，不向上抛错误。
    error: Arc<Mutex<Option<String>>>,
}

impl Read for SourceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(io::Error::other(SourceError::Cancelled.to_string()));
        }
        let read = match self
            .source
            .read_at_abandonable(self.pos, buf, &self.abandoned)
        {
            Ok(read) => read,
            Err(error) => {
                let message = error.to_string();
                // 寻址 / 切歌主动中断读取不算曲目错误：清掉错误槽，交给外层重新定位或退出。
                if error != SourceError::Abandoned && error != SourceError::Cancelled {
                    if let Ok(mut slot) = self.error.lock() {
                        if slot.is_none() {
                            *slot = Some(message.clone());
                        }
                    }
                }
                return Err(io::Error::other(message));
            }
        };
        self.pos = self.pos.saturating_add(read as u64);
        Ok(read)
    }
}

impl Seek for SourceReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let len = i128::from(self.source.len());
        let target = match pos {
            SeekFrom::Start(offset) => i128::from(offset),
            SeekFrom::End(delta) => len + i128::from(delta),
            SeekFrom::Current(delta) => i128::from(self.pos) + i128::from(delta),
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before start",
            ));
        }
        self.pos = u64::try_from(target).unwrap_or(u64::MAX);
        Ok(self.pos)
    }
}

/// 打开 Symphonia 解码器时显式给出字节长度与「可回退」标记。
///
/// `Decoder::new` 用的是默认设置（`byte_len = None`、`is_seekable = false`）：Symphonia 的
/// MP3 解复用器在不可回退的源上，只要目标时间早于当前解码位置就直接返回 `ForwardOnly`
/// （rodio 转成 `RandomAccessNotSupported`，文案是 “needs to know the length … to seek
/// backwards”），所以拖动进度条往回退必然报错；FLAC 的二分查找同样要求 `byte_len`。
/// 给出总长度并标记可回退后，本地文件和 TDLib 前缀流（`SourceReader` 实现 `Seek`）都能双向跳转。
fn open_decoder<R>(reader: R, byte_len: u64) -> Result<Decoder<R>, String>
where
    R: Read + Seek + Send + Sync + 'static,
{
    let builder = Decoder::builder().with_data(reader).with_seekable(true);
    // 长度未知（0）时不要传：MP3 时长估算会拿它当总字节数，0 会在减法/除法里下溢。
    let builder = if byte_len > 0 {
        builder.with_byte_len(byte_len)
    } else {
        builder
    };
    builder.build().map_err(|error| error.to_string())
}

fn worker_wait<'a>(
    control: &TrackControl,
    shared: std::sync::MutexGuard<'a, Shared>,
) -> std::sync::MutexGuard<'a, Shared> {
    match control.changed.wait_timeout(shared, WORKER_WAIT) {
        Ok((shared, _)) => shared,
        Err(poison) => poison.into_inner().0,
    }
}

fn take_reader_error(slot: &Arc<Mutex<Option<String>>>) -> Option<String> {
    slot.lock().ok().and_then(|mut error| error.take())
}

/// 解码线程失败：标记为「非自然结束」，音频回调只输出静音，绝不触发自动下一首。
fn worker_fail(control: &TrackControl, error: AudioError) {
    if control.stopped.load(Ordering::Acquire) {
        return;
    }
    control.lock_shared().worker_failed = true;
    control.push_event(AudioBackendEvent::Failed(error));
}

/// 解码线程的收尾守卫：无论正常结束、失败还是意外 panic，都让音频回调知道不会再有新样本。
struct WorkerDone(Arc<TrackControl>);

impl Drop for WorkerDone {
    fn drop(&mut self) {
        let mut shared = self.0.lock_shared();
        shared.worker_done = true;
        self.0.changed.notify_all();
    }
}

/// 后台解码 / 重采样 / 寻址线程。
///
/// 音频回调只从这里写入的共享环形缓冲取 PCM；这里可以阻塞在网络读取上，绝不会拖住 UI 线程
/// 或设备回调线程。停止 / 切歌通过 stopped + ByteSource::cancel 打断阻塞读取。
fn decode_worker(
    control: Arc<TrackControl>,
    kind: LoadKind,
    start: Duration,
    output_sample_rate: SampleRate,
    output_channels: ChannelCount,
) {
    let guard = WorkerDone(Arc::clone(&control));
    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
        decode_worker_inner(&control, kind, start, output_sample_rate, output_channels);
    }));
    if outcome.is_err() && !control.stopped.load(Ordering::Acquire) {
        worker_fail(
            &control,
            AudioError::new("decode audio", "decoder thread panicked"),
        );
    }
    drop(guard);
}

fn decode_worker_inner(
    control: &Arc<TrackControl>,
    kind: LoadKind,
    start: Duration,
    output_sample_rate: SampleRate,
    output_channels: ChannelCount,
) {
    let (reader, byte_len, stream_error) = match kind {
        LoadKind::Local(path) => {
            let file = match File::open(&path) {
                Ok(file) => file,
                Err(error) => {
                    worker_fail(
                        &control,
                        AudioError::new("open audio file", format!("{}: {error}", path.display())),
                    );
                    return;
                }
            };
            let byte_len = match file.metadata() {
                Ok(metadata) => metadata.len(),
                Err(error) => {
                    worker_fail(
                        &control,
                        AudioError::new("open audio file", format!("{}: {error}", path.display())),
                    );
                    return;
                }
            };
            let reader: Box<dyn ReadSeek> = Box::new(BufReader::new(file));
            (reader, byte_len, None)
        }
        LoadKind::Stream(source) => {
            let byte_len = source.len();
            let error = Arc::new(Mutex::new(None));
            let reader = SourceReader {
                source,
                pos: 0,
                abandoned: Arc::clone(&control.read_abandon),
                stopped: Arc::clone(&control.stopped),
                error: Arc::clone(&error),
            };
            let reader: Box<dyn ReadSeek> =
                Box::new(BufReader::with_capacity(STREAM_READ_CHUNK, reader));
            (reader, byte_len, Some(error))
        }
    };
    let decoder = match open_decoder(reader, byte_len) {
        Ok(decoder) => decoder,
        Err(error) => {
            worker_fail(&control, AudioError::new("decode audio file", error));
            return;
        }
    };
    let duration = decoder.total_duration().unwrap_or(Duration::ZERO);
    let duration_ns = duration_to_ns(duration);
    let requested_start = duration_to_ns(start);
    let initial_start = if duration_ns > 0 {
        requested_start.min(duration_ns)
    } else {
        requested_start
    };
    let effective_start = {
        let mut shared = control.lock_shared();
        shared.duration_ns = duration_ns;
        shared.position_ns = initial_start;
        let queued = shared.pending_seek.take();
        let effective = queued.map_or(initial_start, |target| {
            if duration_ns > 0 {
                target.min(duration_ns)
            } else {
                target
            }
        });
        shared.position_ns = effective;
        shared.generation = shared.generation.wrapping_add(1);
        let generation = shared.generation;
        control.generation.store(generation, Ordering::Release);
        shared.ring.clear();
        effective
    };
    // 先把解码器统一成设备采样率 / 声道数，再交给音频回调；重采样与下混都只在这个线程里做。
    let mut source = UniformSourceIterator::new(
        StereoDownmix::new(decoder),
        output_channels,
        output_sample_rate,
    );
    if effective_start > 0 {
        let target = Duration::from_nanos(effective_start);
        if let Err(error) = source.try_seek(target) {
            worker_fail(
                &control,
                AudioError::new("seek audio file", error.to_string()),
            );
            return;
        }
    }
    {
        let mut shared = control.lock_shared();
        // 打开期间收到的拖动请求已经合并到 effective_start；清掉请求避免重复 seek。
        shared.pending_seek = None;
        shared.seek_anchor_ns = None;
        shared.abandon_allowed = true;
    }
    control.read_abandon.store(false, Ordering::Release);
    control.push_event(AudioBackendEvent::Loaded { duration });

    let mut chunk: Vec<f32> = Vec::with_capacity(DECODE_CHUNK_SAMPLES);
    loop {
        if control.stopped.load(Ordering::Acquire) {
            return;
        }
        let target_ns = {
            let mut shared = control.lock_shared();
            let target = shared.pending_seek.take();
            if target.is_some() {
                // 自己正在寻址：此时读取被中断是预期内的，不能把下一次读取也当成被取消。
                shared.abandon_allowed = false;
                control.read_abandon.store(false, Ordering::Release);
            }
            target
        };
        if let Some(target_ns) = target_ns {
            let target = Duration::from_nanos(target_ns);
            let result = source.try_seek(target);
            if let Err(error) = result {
                let newer_request = control.lock_shared().pending_seek.is_some();
                if newer_request {
                    // 拖动过程中又来了更新的目标：旧目标失败不必报错，直接处理新请求。
                    continue;
                }
                control.push_event(AudioBackendEvent::SeekFailed(AudioError::new(
                    "seek audio",
                    error.to_string(),
                )));
                let anchor_ns = control
                    .lock_shared()
                    .seek_anchor_ns
                    .unwrap_or(effective_start);
                let previous = Duration::from_nanos(anchor_ns);
                if let Err(restore_error) = source.try_seek(previous) {
                    worker_fail(
                        &control,
                        AudioError::new(
                            "seek audio",
                            format!(
                                "failed to seek to target and restore previous position: {restore_error}"
                            ),
                        ),
                    );
                    return;
                }
                let mut shared = control.lock_shared();
                if shared.pending_seek.is_none() {
                    shared.position_ns = anchor_ns;
                    shared.seek_anchor_ns = None;
                }
                drop(shared);
            } else {
                let mut shared = control.lock_shared();
                if shared.pending_seek.is_none() {
                    shared.seek_anchor_ns = None;
                }
                drop(shared);
            }
            {
                let mut shared = control.lock_shared();
                shared.abandon_allowed = true;
                control.read_abandon.store(false, Ordering::Release);
            }
            control.changed.notify_all();
            continue;
        }

        // 等待缓冲腾出空间 / 暂停解除；只持锁判断条件，解码在锁外进行。
        let generation = {
            let mut shared = control.lock_shared();
            loop {
                if control.stopped.load(Ordering::Acquire) {
                    return;
                }
                if shared.pending_seek.is_some() {
                    break None;
                }
                if !shared.abandon_allowed {
                    shared.abandon_allowed = true;
                    control.read_abandon.store(false, Ordering::Release);
                }
                if control.paused.load(Ordering::Acquire) || shared.ring.len() >= RING_HIGH_WATER {
                    shared = worker_wait(control, shared);
                    continue;
                }
                break Some(shared.generation);
            }
        };
        control.read_abandon.store(false, Ordering::Release);
        let Some(generation) = generation else {
            continue;
        };

        chunk.clear();
        let mut ended = false;
        for _ in 0..DECODE_CHUNK_SAMPLES {
            if control.stopped.load(Ordering::Acquire) {
                return;
            }
            if control.generation.load(Ordering::Acquire) != generation {
                break;
            }
            match source.next() {
                Some(sample) => chunk.push(sample),
                None => {
                    ended = true;
                    break;
                }
            }
            if control.paused.load(Ordering::Acquire) {
                // 暂停：只保留本次已经解出的样本，然后回到条件变量等待，不继续读网络。
                break;
            }
        }
        if control.stopped.load(Ordering::Acquire) {
            return;
        }
        if control.generation.load(Ordering::Acquire) != generation {
            continue;
        }
        if ended {
            if let Some(slot) = stream_error.as_ref() {
                if let Some(message) = take_reader_error(slot) {
                    worker_fail(&control, AudioError::new("decode audio stream", message));
                    return;
                }
            }
        }
        if !chunk.is_empty() {
            let mut shared = control.lock_shared();
            if shared.generation == generation {
                shared.ring.extend(chunk.drain(..));
                control.changed.notify_all();
            }
        }
        if ended {
            return;
        }
    }
}

/// rodio/cpal 纯音频实现。MixerDeviceSink 必须存活，否则音频设备会被关闭。
pub struct RodioBackend {
    player: Option<Player>,
    mixer: Option<Mixer>,
    _output: Option<MixerDeviceSink>,
    output_sample_rate: SampleRate,
    output_channels: ChannelCount,
    track: Option<Arc<TrackControl>>,
    volume: f32,
    paused: bool,
    active: bool,
}

impl RodioBackend {
    pub fn new() -> Result<Self, AudioError> {
        let mut output = DeviceSinkBuilder::open_default_sink()
            .map_err(|error| AudioError::new("open audio output", error.to_string()))?;
        output.log_on_drop(false);
        let mixer = output.mixer().clone();
        let config = output.config();
        let output_sample_rate = config.sample_rate();
        let output_channels = config.channel_count();
        Ok(Self {
            player: None,
            mixer: Some(mixer),
            _output: Some(output),
            output_sample_rate,
            output_channels,
            track: None,
            volume: 0.8,
            paused: false,
            active: false,
        })
    }

    /// 用后台解码线程接管一首曲目；UI 线程只负责把「只读内存 PCM」的音源接到 mixer。
    fn start_track(
        &mut self,
        kind: LoadKind,
        start: Duration,
        volume: f32,
    ) -> Result<(), AudioError> {
        self.stop();
        let mixer = self
            .mixer
            .as_ref()
            .ok_or_else(|| AudioError::new("open audio output", "output mixer is unavailable"))?;
        let control = Arc::new(TrackControl::new(volume, start, self.paused));
        if let LoadKind::Stream(source) = &kind {
            *control
                .source
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = Some(Arc::clone(source));
        }
        let worker_control = Arc::clone(&control);
        let worker_start = start;
        let output_sample_rate = self.output_sample_rate;
        let output_channels = self.output_channels;
        let spawned = std::thread::Builder::new()
            .name("music-decode".to_owned())
            .spawn(move || {
                decode_worker(
                    worker_control,
                    kind,
                    worker_start,
                    output_sample_rate,
                    output_channels,
                );
            });
        if let Err(error) = spawned {
            control.stop();
            return Err(AudioError::new(
                "start audio decoder",
                format!("failed to spawn decoder thread: {error}"),
            ));
        }
        let source = BufferedSource::new(
            Arc::clone(&control),
            self.output_sample_rate,
            self.output_channels,
        );
        let (player, queue) = Player::new();
        player.append(source);
        mixer.add(queue);
        player.play();
        self.volume = clamp_unit(volume);
        self.player = Some(player);
        self.track = Some(control);
        self.active = true;
        Ok(())
    }
}

impl Drop for RodioBackend {
    fn drop(&mut self) {
        self.stop();
    }
}

impl AudioBackend for RodioBackend {
    fn load(&mut self, path: &Path, start: Duration, volume: f32) -> Result<Duration, AudioError> {
        // 解码 / 寻址都在后台线程完成；真实时长经 AudioBackendEvent::Loaded 异步回传。
        self.start_track(LoadKind::Local(path.to_path_buf()), start, volume)?;
        Ok(Duration::ZERO)
    }

    fn resume(&mut self) -> Result<(), AudioError> {
        // 允许在 load / load_stream 之前调用：只是清掉暂停意图，随后新建的曲目直接按播放态起流。
        self.paused = false;
        if let Some(track) = &self.track {
            track.set_paused(false);
        }
        Ok(())
    }

    fn pause(&mut self) {
        self.paused = true;
        if let Some(track) = &self.track {
            track.set_paused(true);
        }
    }

    fn stop(&mut self) {
        if let Some(track) = self.track.take() {
            // 先唤醒阻塞在 TDLib 读取上的解码线程，再停掉只读内存的音源；不等待线程退出。
            track.stop();
        }
        if let Some(player) = self.player.take() {
            player.stop();
        }
        self.active = false;
    }

    fn seek(&mut self, position: Duration) -> Result<(), AudioError> {
        let track = self
            .track
            .as_ref()
            .ok_or_else(|| AudioError::new("seek audio", "no track is loaded"))?;
        let mut shared = track.lock_shared();
        let target_ns = duration_to_ns(position);
        let generation = shared.generation.wrapping_add(1);
        shared.generation = generation;
        if shared.abandon_allowed {
            // 解码线程已就绪：清掉旧 PCM，新位置由解码线程执行。
            shared.ring.clear();
            if shared.seek_anchor_ns.is_none() {
                shared.seek_anchor_ns = Some(shared.position_ns);
            }
            shared.pending_seek = Some(target_ns);
            shared.position_ns = target_ns;
            track.generation.store(generation, Ordering::Release);
            track.read_abandon.store(true, Ordering::Release);
        } else {
            // 解码器还没打开：只记录目标位置，打开完成后由解码线程按它起播。
            shared.pending_seek = Some(target_ns);
            shared.position_ns = target_ns;
        }
        track.changed.notify_all();
        Ok(())
    }

    fn set_volume(&mut self, volume: f32) {
        self.volume = clamp_unit(volume);
        if let Some(track) = &self.track {
            track.set_volume(self.volume);
        }
    }

    fn position(&self) -> Duration {
        self.track
            .as_ref()
            .map(|track| track.position())
            .unwrap_or(Duration::ZERO)
    }

    fn is_finished(&self) -> bool {
        self.active
            && self
                .track
                .as_ref()
                .is_some_and(|track| track.finished.load(Ordering::Acquire))
    }

    fn load_stream(
        &mut self,
        source: Arc<dyn ByteSource>,
        start: Duration,
        volume: f32,
    ) -> Result<Duration, AudioError> {
        self.start_track(LoadKind::Stream(source), start, volume)?;
        Ok(Duration::ZERO)
    }

    fn take_events(&mut self) -> Vec<AudioBackendEvent> {
        self.track
            .as_ref()
            .map(|track| track.take_events())
            .unwrap_or_default()
    }
}
