//! 内容寻址 + 带字节预算 LRU 的渲染缓存。

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::sync::Arc;

use tlottie::{CPURenderer, RenderOptions};

use crate::pixel::straight_pixel;
use crate::source::{AnimSource, GlobalLimits};
use crate::{AnimError, Result};

/// 一次缓存查询/渲染的累计统计。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub frame_hits: u64,
    pub frame_misses: u64,
    pub frames_rendered: u64,
    pub evictions: u64,
    pub cached_frames: usize,
    pub cached_bytes: usize,
    pub cached_renderers: usize,
    pub sources: usize,
}

/// 只读帧数据（预乘 RGBA，tlottie 原生格式）。可克隆、可跨线程传递。
#[derive(Clone)]
pub struct FrameRef {
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<Vec<u32>>,
}

impl FrameRef {
    pub fn byte_len(&self) -> usize {
        self.pixels.len() * 4
    }

    /// 直通 alpha 的 RGBA8（PNG / 非预乘纹理上传用）。
    pub fn to_rgba8(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.pixels.len() * 4];
        for (index, &pixel) in self.pixels.iter().enumerate() {
            let base = index * 4;
            out[base..base + 4].copy_from_slice(&straight_pixel(pixel));
        }
        out
    }

    /// 预乘 alpha 的 RGBA8（小端内存字节序即 R,G,B,A）。
    pub fn to_rgba_premultiplied8(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.pixels.len() * 4];
        for (index, &pixel) in self.pixels.iter().enumerate() {
            out[index * 4..index * 4 + 4].copy_from_slice(&pixel.to_le_bytes());
        }
        out
    }
}

type FrameKey = (u64, u32, u32);
type RendererKey = (u64, u32);

/// 带权重预算的懒淘汰 LRU。
struct WeightedLru<K, V> {
    map: HashMap<K, (V, usize, u64)>,
    order: VecDeque<(K, u64)>,
    bytes: usize,
    budget: usize,
    clock: u64,
    evictions: u64,
}

impl<K: Eq + Hash + Clone, V> WeightedLru<K, V> {
    fn new(budget: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            budget,
            clock: 0,
            evictions: 0,
        }
    }

    fn len(&self) -> usize {
        self.map.len()
    }

    fn bytes(&self) -> usize {
        self.bytes
    }

    fn evictions(&self) -> u64 {
        self.evictions
    }

    fn contains(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        if !self.map.contains_key(key) {
            return None;
        }
        self.clock += 1;
        let stamp = self.clock;
        self.order.push_back((key.clone(), stamp));
        let entry = self.map.get_mut(key)?;
        entry.2 = stamp;
        Some(&mut entry.0)
    }

    fn insert(&mut self, key: K, value: V, weight: usize) {
        self.clock += 1;
        let stamp = self.clock;
        if let Some(entry) = self.map.get_mut(&key) {
            self.bytes = self.bytes.saturating_sub(entry.1) + weight;
            entry.0 = value;
            entry.1 = weight;
            entry.2 = stamp;
        } else {
            self.bytes += weight;
            self.map.insert(key.clone(), (value, weight, stamp));
        }
        self.order.push_back((key, stamp));
        self.evict();
    }

    fn evict(&mut self) {
        while self.bytes > self.budget {
            let Some((key, stamp)) = self.order.pop_front() else {
                break;
            };
            let is_current = self
                .map
                .get(&key)
                .map(|entry| entry.2 == stamp)
                .unwrap_or(false);
            if is_current {
                if let Some(entry) = self.map.remove(&key) {
                    self.bytes = self.bytes.saturating_sub(entry.1);
                    self.evictions += 1;
                }
            }
        }
        self.compact();
    }

    /// 淘汰记录堆积过多时清理（保留每个 key 的最新 stamp）。
    fn compact(&mut self) {
        if self.order.len() <= self.map.len() * 4 + 64 {
            return;
        }
        let map = &self.map;
        self.order
            .retain(|(key, stamp)| map.get(key).map(|entry| entry.2 == *stamp).unwrap_or(false));
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.bytes = 0;
        self.clock = 0;
        self.evictions = 0;
    }
}

/// 动画渲染缓存：解析结果 + 已渲染帧 + 渲染器（scratch 复用）。
pub struct AnimCache {
    limits: GlobalLimits,
    frame_budget: usize,
    sources: HashMap<u64, Arc<AnimSource>>,
    frames: WeightedLru<FrameKey, Arc<Vec<u32>>>,
    renderers: WeightedLru<RendererKey, CPURenderer>,
    frame_hits: u64,
    frame_misses: u64,
    frames_rendered: u64,
}

impl AnimCache {
    /// frame_budget 为已渲染帧的字节预算（如 64 MiB）；0 表示不缓存帧。
    pub fn new(limits: GlobalLimits, frame_budget: usize) -> Self {
        Self {
            limits: limits.sanitized(),
            frame_budget,
            sources: HashMap::new(),
            frames: WeightedLru::new(frame_budget),
            // 渲染器最多复用 8 个（每个 ~ 一个动画的光栅 scratch）
            renderers: WeightedLru::new(8),
            frame_hits: 0,
            frame_misses: 0,
            frames_rendered: 0,
        }
    }

    pub fn limits(&self) -> GlobalLimits {
        self.limits
    }

    /// 更新全局限制（最大帧率/最大分辨率）；播放器每次取值都读这里。
    pub fn set_limits(&mut self, limits: GlobalLimits) {
        self.limits = limits.sanitized();
    }

    pub fn frame_budget(&self) -> usize {
        self.frame_budget
    }

    /// 载入动画（.tgs / .json），按内容去重；重复内容直接复用已有 Arc。
    pub fn load(&mut self, bytes: &[u8]) -> Result<Arc<AnimSource>> {
        let source = AnimSource::load(bytes)?;
        Ok(self.insert_source(Arc::new(source)))
    }

    /// 插入已解析的动画源（去重）。
    pub fn insert_source(&mut self, source: Arc<AnimSource>) -> Arc<AnimSource> {
        if let Some(existing) = self.sources.get(&source.key()) {
            return Arc::clone(existing);
        }
        self.sources.insert(source.key(), Arc::clone(&source));
        source
    }

    /// 取一帧：命中缓存直接返回；否则渲染并写入帧缓存。
    pub fn frame(&mut self, source: &Arc<AnimSource>, size: u32, frame: u32) -> Result<FrameRef> {
        let size = size.clamp(1, self.limits.max_size);
        let frame = frame.min(source.frames().saturating_sub(1));
        let key = (source.key(), size, frame);
        if let Some(pixels) = self.frames.get_mut(&key) {
            self.frame_hits += 1;
            return Ok(FrameRef {
                width: size,
                height: size,
                pixels: Arc::clone(pixels),
            });
        }
        self.frame_misses += 1;
        let rendered = self.render_frame(source, size, frame)?;
        let pixels = Arc::new(rendered);
        let weight = size as usize * size as usize * 4;
        self.frames.insert(key, Arc::clone(&pixels), weight);
        Ok(FrameRef {
            width: size,
            height: size,
            pixels,
        })
    }

    /// 直接渲染一帧（不查/不写帧缓存）。
    pub fn render_frame(
        &mut self,
        source: &Arc<AnimSource>,
        size: u32,
        frame: u32,
    ) -> Result<Vec<u32>> {
        let size = size.clamp(1, self.limits.max_size);
        let frame = frame.min(source.frames().saturating_sub(1));
        let count = (size as usize)
            .checked_mul(size as usize)
            .ok_or_else(|| AnimError::Render("画布尺寸溢出".into()))?;
        let mut pixels = vec![0u32; count];
        let value = source.frame_at(frame);
        let renderer = self.renderer_for(source, size);
        renderer
            .render(value, &mut pixels, size, size, RenderOptions::default())
            .map_err(|e| AnimError::Render(e.to_string()))?;
        self.frames_rendered += 1;
        Ok(pixels)
    }

    fn renderer_for(&mut self, source: &Arc<AnimSource>, size: u32) -> &mut CPURenderer {
        let key = (source.key(), size);
        if self.renderers.get_mut(&key).is_none() {
            self.renderers
                .insert(key, CPURenderer::from_shared(source.composition()), 1);
        }
        self.renderers
            .get_mut(&key)
            .expect("渲染器刚插入，必然存在")
    }

    /// 预渲染当前分辨率下最多 budget 容量的帧（顺序从 0 开始），返回新渲染的帧数。
    pub fn prewarm(&mut self, source: &Arc<AnimSource>, size: u32) -> Result<usize> {
        let size = size.clamp(1, self.limits.max_size);
        let frame_bytes = size as usize * size as usize * 4;
        if frame_bytes == 0 || self.frame_budget == 0 {
            return Ok(0);
        }
        let capacity = (self.frame_budget / frame_bytes).min(source.frames() as usize);
        let mut rendered = 0;
        for frame in 0..capacity as u32 {
            let key = (source.key(), size, frame);
            if self.frames.contains(&key) {
                continue;
            }
            self.frame(source, size, frame)?;
            rendered += 1;
        }
        Ok(rendered)
    }

    /// 帧缓存是否包含该帧。
    pub fn contains_frame(&self, source: &Arc<AnimSource>, size: u32, frame: u32) -> bool {
        let size = size.clamp(1, self.limits.max_size);
        let frame = frame.min(source.frames().saturating_sub(1));
        self.frames.contains(&(source.key(), size, frame))
    }

    pub fn stats(&self) -> CacheStats {
        CacheStats {
            frame_hits: self.frame_hits,
            frame_misses: self.frame_misses,
            frames_rendered: self.frames_rendered,
            evictions: self.frames.evictions(),
            cached_frames: self.frames.len(),
            cached_bytes: self.frames.bytes(),
            cached_renderers: self.renderers.len(),
            sources: self.sources.len(),
        }
    }

    /// 清空帧、渲染器与动画源缓存，并重置统计。
    pub fn clear(&mut self) {
        self.frames.clear();
        self.renderers.clear();
        self.sources.clear();
        self.frame_hits = 0;
        self.frame_misses = 0;
        self.frames_rendered = 0;
    }
}
