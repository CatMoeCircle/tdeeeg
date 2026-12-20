//! rodio 音频后端：设备/mixer 生命周期、解码与多声道下混。

use super::clamp_unit;
use super::types::{AudioBackend, AudioError};
use crate::tdlib::stream_source::ByteSource;
use rodio::mixer::Mixer;
use rodio::source::SeekError;
use rodio::{
    ChannelCount, Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, SampleRate, Source,
};
use std::fs::File;
use std::io::BufReader;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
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

/// ByteSource（TDLib 边下边写的前缀文件）→ Read + Seek，交给 Symphonia 解码。
/// read_at 在数据未到时阻塞，直到 file_stream 把对应窗口下载好或超时（SourceError → io::Error）。
struct SourceReader {
    source: Arc<dyn ByteSource>,
    pos: u64,
}

impl Read for SourceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self
            .source
            .read_at(self.pos, buf)
            .map_err(|error| io::Error::other(error.to_string()))?;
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

/// rodio/cpal 纯音频实现。MixerDeviceSink 必须存活，否则音频设备会被关闭。
pub struct RodioBackend {
    player: Option<Player>,
    mixer: Option<Mixer>,
    _output: Option<MixerDeviceSink>,
    volume: f32,
    active: bool,
}

impl RodioBackend {
    pub fn new() -> Result<Self, AudioError> {
        let mut output = DeviceSinkBuilder::open_default_sink()
            .map_err(|error| AudioError::new("open audio output", error.to_string()))?;
        output.log_on_drop(false);
        let mixer = output.mixer().clone();
        Ok(Self {
            player: None,
            mixer: Some(mixer),
            _output: Some(output),
            volume: 0.8,
            active: false,
        })
    }
}

impl Drop for RodioBackend {
    fn drop(&mut self) {
        self.stop();
    }
}

impl AudioBackend for RodioBackend {
    fn load(&mut self, path: &Path, start: Duration, volume: f32) -> Result<Duration, AudioError> {
        self.stop();
        let mixer = self
            .mixer
            .as_ref()
            .ok_or_else(|| AudioError::new("open audio output", "output mixer is unavailable"))?;
        let file = File::open(path).map_err(|error| {
            AudioError::new("open audio file", format!("{}: {error}", path.display()))
        })?;
        let byte_len = file
            .metadata()
            .map_err(|error| {
                AudioError::new("open audio file", format!("{}: {error}", path.display()))
            })?
            .len();
        let decoder = open_decoder(BufReader::new(file), byte_len).map_err(|error| {
            AudioError::new("decode audio file", format!("{}: {error}", path.display()))
        })?;
        let duration = decoder.total_duration().unwrap_or(Duration::ZERO);
        // 5.1 / 7.1 等多声道文件先下混成 2 声道再交给 rodio，见 StereoDownmix。
        let source = StereoDownmix::new(decoder);

        // 先建 Player、把音源 append 进队列，最后才接到 mixer 上：rodio 的 Mixer 只在 add 那一刻
        // 读一次音源的声道数/采样率，队列还空着接进去会拿到 1 声道 + 44100 的默认值，
        // 开头 512 个样本会按错误声道数/采样率转换（多声道交织流会因此整体错位，见 StereoDownmix）。
        let (player, queue) = Player::new();
        player.set_volume(clamp_unit(volume));
        // 先暂停再 append/seek，避免起播位置之前的声音漏出。
        player.pause();
        player.append(source);
        mixer.add(queue);
        if !start.is_zero() {
            if let Err(error) = player.try_seek(start) {
                // 不在 UI 线程等音频线程退出：音源可能被网络读卡住，等待会冻住整个界面。
                player.stop();
                return Err(AudioError::new(
                    "seek audio file",
                    format!("{}: {error}", path.display()),
                ));
            }
        }
        player.play();
        self.volume = clamp_unit(volume);
        self.player = Some(player);
        self.active = true;
        Ok(duration)
    }

    fn resume(&mut self) -> Result<(), AudioError> {
        let player = self
            .player
            .as_ref()
            .ok_or_else(|| AudioError::new("resume audio", "no track is loaded"))?;
        player.play();
        Ok(())
    }

    fn pause(&mut self) {
        if let Some(player) = &self.player {
            player.pause();
        }
    }

    fn stop(&mut self) {
        if let Some(player) = self.player.take() {
            // `stop` 只是把停止标记交给音频线程；旧音源可能正阻塞在 TDLib 网络读取上，
            // `sleep_until_end` 会一起卡住调用线程（UI 线程），所以这里不等待。
            // 停止标记会让旧音源只输出静音，立即接新 Player 不会叠音。
            player.stop();
        }
        self.active = false;
    }

    fn seek(&mut self, position: Duration) -> Result<(), AudioError> {
        let player = self
            .player
            .as_ref()
            .ok_or_else(|| AudioError::new("seek audio", "no track is loaded"))?;
        player
            .try_seek(position)
            .map_err(|error| AudioError::new("seek audio", error.to_string()))
    }

    fn set_volume(&mut self, volume: f32) {
        self.volume = clamp_unit(volume);
        if let Some(player) = &self.player {
            player.set_volume(self.volume);
        }
    }

    fn position(&self) -> Duration {
        self.player
            .as_ref()
            .map(|player| player.get_pos())
            .unwrap_or(Duration::ZERO)
    }

    fn is_finished(&self) -> bool {
        self.active && self.player.as_ref().is_some_and(|player| player.empty())
    }

    fn load_stream(
        &mut self,
        source: Arc<dyn ByteSource>,
        start: Duration,
        volume: f32,
    ) -> Result<Duration, AudioError> {
        self.stop();
        let mixer = self
            .mixer
            .as_ref()
            .ok_or_else(|| AudioError::new("open audio output", "output mixer is unavailable"))?;
        // 与 load 用同一个构造入口（open_decoder）：TDLib 前缀流的长度已知，显式传 byte_len
        // 才能回退 seek；SourceReader 实现 Seek，读不到数据时 read_at 会阻塞等 TDLib。
        let byte_len = source.len();
        let reader = BufReader::with_capacity(STREAM_READ_CHUNK, SourceReader { source, pos: 0 });
        let decoder = open_decoder(reader, byte_len)
            .map_err(|error| AudioError::new("decode audio stream", error))?;
        let duration = decoder.total_duration().unwrap_or(Duration::ZERO);
        let source = StereoDownmix::new(decoder);
        // 与 load 相同的接线顺序（先 append 再接 mixer），原因见 load。
        let (player, queue) = Player::new();
        player.set_volume(clamp_unit(volume));
        player.pause();
        player.append(source);
        mixer.add(queue);
        if !start.is_zero() {
            if let Err(error) = player.try_seek(start) {
                // 同 load：流式音源可能阻塞在网络读上，绝不能在 UI 线程等它退出。
                player.stop();
                return Err(AudioError::new("seek audio stream", error.to_string()));
            }
        }
        player.play();
        self.volume = clamp_unit(volume);
        self.player = Some(player);
        self.active = true;
        Ok(duration)
    }
}
