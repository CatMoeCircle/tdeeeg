//! 播放器：自动分辨率 + 定帧播放、倒放、指定帧、停止帧、单帧显示。

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::cache::{AnimCache, CacheStats, FrameRef};
use crate::source::{AnimSource, GlobalLimits};
use crate::Result;

/// 一次时钟推进的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tick {
    /// 显示帧是否变化（调用方据此重渲染/上传纹理）。
    pub changed: bool,
    /// 当前显示帧（播放帧号，0 起）。
    pub frame: u32,
    /// 非循环播放到结尾。
    pub finished: bool,
    /// 到达停止帧并自动暂停。
    pub stopped: bool,
}

/// 定帧动画播放器。
///
/// 播放按源帧率实时推进（position 以源帧为单位），显示帧受有效帧率
/// （min(源帧率, 全局最大帧率, 播放器上限)）节流：超过上限的帧会被丢弃，
/// 但动画总时长不变。
pub struct Player {
    cache: Arc<Mutex<AnimCache>>,
    source: Arc<AnimSource>,

    // 自动分辨率
    display: (u32, u32),
    scale: f32,
    resolution: u32,

    // 播放配置
    max_fps: u32,
    speed: f32,
    playing: bool,
    reversed: bool,
    looping: bool,
    single_frame: bool,
    stop_frame: Option<u32>,

    // 播放状态
    frame: u32,
    position: f64,
    /// 距离上一次显示帧更新的累计时间（ms），用于帧率节流。
    emit_accum_ms: f64,
}

impl Player {
    /// 创建播放器（默认 256px 分辨率、循环、正放、暂停）。
    pub fn new(cache: Arc<Mutex<AnimCache>>, source: Arc<AnimSource>) -> Self {
        let limits = {
            let cache = cache.lock().unwrap_or_else(|poison| poison.into_inner());
            cache.limits()
        };
        let mut resolution = 256.min(limits.max_size).max(8);
        resolution = (resolution / 8) * 8;
        resolution = resolution.max(8).min(limits.max_size);
        Self {
            cache,
            source,
            display: (0, 0),
            scale: 1.0,
            resolution,
            max_fps: 0,
            speed: 1.0,
            playing: false,
            reversed: false,
            looping: true,
            single_frame: false,
            stop_frame: None,
            frame: 0,
            position: 0.0,
            emit_accum_ms: 0.0,
        }
    }

    fn cache_lock(&self) -> MutexGuard<'_, AnimCache> {
        self.cache
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn cache(&self) -> &Arc<Mutex<AnimCache>> {
        &self.cache
    }

    pub fn source(&self) -> &Arc<AnimSource> {
        &self.source
    }

    pub fn cache_stats(&self) -> CacheStats {
        self.cache_lock().stats()
    }

    /// 全局限制（来自 AnimCache）。
    pub fn limits(&self) -> GlobalLimits {
        self.cache_lock().limits()
    }

    // ---- 自动分辨率 ----

    /// 设置控件逻辑尺寸 + DPI 缩放；返回分辨率是否变化。
    ///
    /// 分辨率 = clamp(ceil(max(w,h) * scale), 16, 全局最大分辨率)，向上吸附到 8px 网格。
    pub fn set_display(&mut self, width: u32, height: u32, scale: f32) -> bool {
        if width == 0 || height == 0 {
            return false;
        }
        self.display = (width, height);
        if scale.is_finite() && scale > 0.0 {
            self.scale = scale;
        }
        self.refresh_resolution()
    }

    pub fn set_scale(&mut self, scale: f32) -> bool {
        if scale.is_finite() && scale > 0.0 {
            self.scale = scale;
            self.refresh_resolution()
        } else {
            false
        }
    }

    /// 显式设置渲染分辨率（仍受全局最大分辨率限制）；返回是否变化。
    pub fn set_resolution(&mut self, pixels: u32) -> bool {
        let limits = self.limits();
        let resolution = pixels.clamp(8, limits.max_size);
        if resolution != self.resolution {
            self.resolution = resolution;
            true
        } else {
            false
        }
    }

    fn refresh_resolution(&mut self) -> bool {
        let limits = self.limits();
        let longest = self.display.0.max(self.display.1) as f64;
        let wanted = (longest * self.scale as f64).ceil().max(1.0);
        let wanted = wanted.min(limits.max_size as f64);
        let snapped = (((wanted as u32) + 7) / 8 * 8).min(limits.max_size).max(8);
        if snapped != self.resolution {
            self.resolution = snapped;
            true
        } else {
            false
        }
    }

    /// 当前渲染分辨率（正方形边长）。
    pub fn resolution(&self) -> u32 {
        self.resolution
    }

    pub fn display_size(&self) -> (u32, u32) {
        self.display
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    // ---- 播放配置 ----

    /// 有效帧率 = min(源帧率, 全局最大帧率, 播放器上限)。
    pub fn effective_fps(&self) -> u32 {
        let limits = self.limits();
        let source_fps = self.source.fps().round().max(1.0) as u32;
        let mut fps = source_fps.min(limits.max_fps.max(1));
        if self.max_fps > 0 {
            fps = fps.min(self.max_fps);
        }
        fps.max(1)
    }

    /// 播放器级帧率上限（0 = 跟随全局）。
    pub fn set_max_fps(&mut self, fps: u32) {
        self.max_fps = fps;
    }

    pub fn max_fps(&self) -> u32 {
        self.max_fps
    }

    /// 播放倍速（0.05..=8.0）。
    pub fn set_speed(&mut self, speed: f32) {
        if speed.is_finite() {
            self.speed = speed.clamp(0.05, 8.0);
        }
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }

    pub fn is_looping(&self) -> bool {
        self.looping
    }

    pub fn set_reversed(&mut self, reversed: bool) {
        self.reversed = reversed;
    }

    pub fn is_reversed(&self) -> bool {
        self.reversed
    }

    // ---- 播放控制 ----

    /// 开始播放（会关闭单帧显示模式）。
    pub fn play(&mut self) {
        self.single_frame = false;
        if self.playing {
            return;
        }
        self.playing = true;
        self.emit_accum_ms = 0.0;
    }

    pub fn pause(&mut self) {
        self.playing = false;
    }

    /// 停止（pause 的别名，语义更直观）。
    pub fn stop(&mut self) {
        self.pause();
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn toggle(&mut self) {
        if self.playing {
            self.pause();
        } else {
            self.play();
        }
    }

    /// 指定帧开始正放。
    pub fn play_from(&mut self, frame: u32) {
        self.reversed = false;
        self.seek(frame);
        self.play();
    }

    /// 指定帧开始倒放。
    pub fn play_reverse_from(&mut self, frame: u32) {
        self.reversed = true;
        self.seek(frame);
        self.play();
    }

    /// 从当前帧开始倒放。
    pub fn play_reverse(&mut self) {
        self.reversed = true;
        self.play();
    }

    /// 播放指定区间 [from, to]（to 作为停止帧）。
    pub fn play_range(&mut self, from: u32, to: u32) {
        self.set_stop_frame(Some(to));
        self.play_from(from);
    }

    /// 跳到指定帧（暂停状态不变），可选帧号会被夹取到有效范围。
    pub fn seek(&mut self, frame: u32) {
        let target = frame.min(self.frame_count().saturating_sub(1));
        self.frame = target;
        self.position = target as f64;
        self.emit_accum_ms = 0.0;
    }

    /// 设置停止帧：播放到该帧自动暂停（正放/倒放都生效）。
    pub fn set_stop_frame(&mut self, frame: Option<u32>) {
        self.stop_frame = frame.map(|frame| frame.min(self.frame_count().saturating_sub(1)));
    }

    pub fn stop_frame(&self) -> Option<u32> {
        self.stop_frame
    }

    /// 手动步进（帧级），会暂停播放。正数前进、负数后退，循环模式下环绕。
    pub fn step(&mut self, delta: i32) -> Tick {
        self.pause();
        let frames = self.frame_count() as i64;
        let mut target = self.frame as i64 + i64::from(delta);
        if self.looping {
            target = target.rem_euclid(frames);
        } else {
            target = target.clamp(0, frames - 1);
        }
        self.seek(target as u32);
        Tick {
            changed: true,
            frame: self.frame,
            finished: false,
            stopped: false,
        }
    }

    /// 单帧显示模式：只显示当前帧，时钟推进无效。
    pub fn set_single_frame_mode(&mut self, on: bool) {
        self.single_frame = on;
        if on {
            self.playing = false;
        }
    }

    pub fn is_single_frame_mode(&self) -> bool {
        self.single_frame
    }

    /// 只显示一张指定帧（暂停 + 进入单帧模式 + 渲染），适合列表缩略图/静态预览。
    pub fn show_single_frame(&mut self, frame: u32) -> Result<FrameRef> {
        self.set_single_frame_mode(true);
        self.seek(frame);
        self.render()
    }

    // ---- 时钟推进 ----

    /// 推进时钟，返回显示帧变化。
    pub fn advance(&mut self, dt: Duration) -> Tick {
        self.advance_ms(dt.as_secs_f64() * 1000.0)
    }

    /// 以毫秒推进时钟（便于确定性测试）。单次 dt 夹取到 250ms，避免卡顿后跳帧过多。
    pub fn advance_ms(&mut self, dt_ms: f64) -> Tick {
        if !self.playing || self.single_frame || !(dt_ms > 0.0) || !dt_ms.is_finite() {
            return Tick {
                changed: false,
                frame: self.frame,
                finished: false,
                stopped: false,
            };
        }
        let frames = self.frame_count();
        if frames <= 1 {
            self.playing = false;
            return Tick {
                changed: false,
                frame: 0,
                finished: true,
                stopped: false,
            };
        }
        let dt_ms = dt_ms.min(250.0);
        let source_fps = self.source.fps().max(1.0) as f64;
        let frames_f = f64::from(frames);

        self.emit_accum_ms += dt_ms;
        let direction = if self.reversed { -1.0 } else { 1.0 };
        self.position += direction * dt_ms * source_fps / 1000.0 * f64::from(self.speed);

        let mut finished = false;
        let mut stopped = false;

        if let Some(stop) = self.stop_frame {
            let reached = if self.reversed {
                self.position <= f64::from(stop)
            } else {
                self.position >= f64::from(stop)
            };
            if reached {
                self.position = f64::from(stop);
                stopped = true;
                self.playing = false;
            }
        }

        if !stopped {
            if self.reversed {
                if self.position < 0.0 {
                    if self.looping {
                        while self.position < 0.0 {
                            self.position += frames_f;
                        }
                    } else {
                        self.position = 0.0;
                        finished = true;
                        self.playing = false;
                    }
                }
            } else if self.position >= frames_f {
                if self.looping {
                    while self.position >= frames_f {
                        self.position -= frames_f;
                    }
                } else {
                    self.position = frames_f - 1.0;
                    finished = true;
                    self.playing = false;
                }
            }
        }

        let candidate = (self.position.floor().max(0.0) as u32).min(frames - 1);
        let interval = self.frame_interval();
        // 帧率节流：固定节奏累积，超过有效帧率预算的更新直接丢弃（时长不变）。
        if self.emit_accum_ms > interval * 2.0 {
            self.emit_accum_ms = interval;
        }
        let mut changed = false;
        if stopped || finished {
            if self.frame != candidate {
                self.frame = candidate;
                changed = true;
            }
        } else if candidate != self.frame && self.emit_accum_ms + 1.0e-9 >= interval {
            self.emit_accum_ms = (self.emit_accum_ms - interval).max(0.0);
            self.frame = candidate;
            changed = true;
        }

        Tick {
            changed,
            frame: self.frame,
            finished,
            stopped,
        }
    }

    fn frame_interval(&self) -> f64 {
        1000.0 / f64::from(self.effective_fps())
    }

    // ---- 渲染 / 预渲染 ----

    pub fn frame_count(&self) -> u32 {
        self.source.frames()
    }

    /// 当前显示帧号。
    pub fn frame(&self) -> u32 {
        self.frame
    }

    /// 渲染当前帧（命中缓存则零渲染开销）。
    pub fn render(&mut self) -> Result<FrameRef> {
        self.render_frame(self.frame)
    }

    /// 渲染任意帧（不改变播放状态），适合缩略图/静态图。
    pub fn render_frame(&mut self, frame: u32) -> Result<FrameRef> {
        let resolution = self.resolution;
        self.cache_lock().frame(&self.source, resolution, frame)
    }

    /// 预渲染接下来 ahead 帧（方向感知、循环感知），返回新渲染帧数。
    pub fn prefetch(&mut self, ahead: u32) -> Result<usize> {
        let frames = self.frame_count() as i64;
        let direction: i64 = if self.reversed { -1 } else { 1 };
        let resolution = self.resolution;
        let mut rendered = 0;
        for step in 1..=i64::from(ahead) {
            let raw = i64::from(self.frame) + direction * step;
            let index = if self.looping {
                raw.rem_euclid(frames)
            } else if raw < 0 || raw >= frames {
                break;
            } else {
                raw
            };
            let before = self.cache_stats().frames_rendered;
            self.cache_lock()
                .frame(&self.source, resolution, index as u32)?;
            if self.cache_stats().frames_rendered > before {
                rendered += 1;
            }
        }
        Ok(rendered)
    }

    /// 预渲染整个动画（受帧缓存预算限制），返回新渲染帧数。
    pub fn prewarm(&mut self) -> Result<usize> {
        let resolution = self.resolution;
        self.cache_lock().prewarm(&self.source, resolution)
    }

    /// 帧缓存是否已包含该帧。
    pub fn is_frame_cached(&self, frame: u32) -> bool {
        let resolution = self.resolution;
        self.cache_lock()
            .contains_frame(&self.source, resolution, frame)
    }
}
