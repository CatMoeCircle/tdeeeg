//! 动画源：解码 + 解析 + 内容寻址 key + 元数据。

use std::sync::Arc;

use tlottie::Composition;

use crate::{decode, AnimError, Result};

/// 全局播放限制：所有播放器共享（由 AnimCache 持有）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlobalLimits {
    /// 最大显示帧率（同时作为定帧节流上限）。
    pub max_fps: u32,
    /// 最大渲染分辨率（正方形边长，像素）。
    pub max_size: u32,
}

impl Default for GlobalLimits {
    fn default() -> Self {
        Self {
            max_fps: 60,
            max_size: 512,
        }
    }
}

impl GlobalLimits {
    /// 夹取到安全范围（fps 1..=240，size 8..=4096）。
    pub fn sanitized(self) -> Self {
        Self {
            max_fps: self.max_fps.clamp(1, 240),
            max_size: self.max_size.clamp(8, 4096),
        }
    }
}

/// 已解析的动画源。同内容（JSON 字节相同）key 相同，可跨消息/贴纸复用。
pub struct AnimSource {
    key: u64,
    is_tgs: bool,
    comp: Arc<Composition>,
    width: u32,
    height: u32,
    fps: f32,
    in_point: f32,
    out_point: f32,
    frames: u32,
}

impl AnimSource {
    /// 解码（.tgs 自动 gunzip）并解析 Lottie。
    pub fn load(bytes: &[u8]) -> Result<AnimSource> {
        let (json, is_tgs) = decode::from_bytes(bytes)?;
        let key = fnv1a64(&json);
        let comp = Composition::parse(&json, &tlottie::Limits::default())
            .map_err(|e| AnimError::Parse(e.to_string()))?;
        let frames = comp.frame_count().max(1);
        Ok(AnimSource {
            key,
            is_tgs,
            width: comp.width,
            height: comp.height,
            fps: comp.frame_rate,
            in_point: comp.in_point,
            out_point: comp.out_point,
            frames,
            comp: Arc::new(comp),
        })
    }

    /// 内容寻址 key（FNV-1a 64，基于解压后的 JSON 字节）。
    pub fn key(&self) -> u64 {
        self.key
    }

    /// 16 进制 key，便于日志/调试。
    pub fn key_hex(&self) -> String {
        format!("{:016x}", self.key)
    }

    pub fn is_tgs(&self) -> bool {
        self.is_tgs
    }

    /// 组合尺寸（原始 512x512 等）。
    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// 源帧率。
    pub fn fps(&self) -> f32 {
        self.fps
    }

    pub fn in_point(&self) -> f32 {
        self.in_point
    }

    pub fn out_point(&self) -> f32 {
        self.out_point
    }

    /// 可播放帧数（>= 1）。
    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// 源时长（秒）。
    pub fn duration_secs(&self) -> f32 {
        if self.fps > 0.0 {
            self.frames as f32 / self.fps
        } else {
            0.0
        }
    }

    /// 播放帧号 -> Lottie 绝对帧号。
    pub fn frame_at(&self, frame: u32) -> f32 {
        self.in_point + frame.min(self.frames.saturating_sub(1)) as f32
    }

    pub(crate) fn composition(&self) -> Arc<Composition> {
        Arc::clone(&self.comp)
    }
}

/// FNV-1a 64 位：稳定、零依赖，用于内容寻址（不用于安全场景）。
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
