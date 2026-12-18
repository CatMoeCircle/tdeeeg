//! 贴纸集详情的 TGS 背景渲染。
//!
//! 一屏几十张 TGS 如果都在 egui 主线程逐帧光栅化，单帧会到 60–120ms。
//! 这里把可见格的播放与光栅化分到少量工作线程：UI 线程只上传工作线程
//! 产出的最新帧纹理，不再等待任何 tlottie 渲染。

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use lottie_player::{AnimCache, FrameRef, GlobalLimits, Player};

const FRAME_INTERVAL: Duration = Duration::from_millis(33);
const IDLE_INTERVAL: Duration = Duration::from_millis(100);
const MIN_WORKERS: usize = 3;
const MAX_WORKERS: usize = 6;
const WORKER_CACHE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
struct ReadyFrame {
    seq: u64,
    frame: FrameRef,
}

#[derive(Default)]
struct Shared {
    /// 可见 TGS：路径 → 目标光栅分辨率（物理像素）。
    active: Mutex<HashMap<PathBuf, u32>>,
    /// 各路径最新一帧；工作线程覆盖写，UI 只读最新值。
    frames: Mutex<HashMap<PathBuf, ReadyFrame>>,
    next_seq: AtomicU64,
    stop: AtomicBool,
}

struct Clip {
    player: Player,
    last_tick: Instant,
    has_frame: bool,
}

struct PreviewTexture {
    texture: TextureHandle,
    seq: u64,
    size: [usize; 2],
}

/// 贴纸集网格的异步 TGS 播放器。只应由 UI 线程持有。
pub struct GridTgsAnimator {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
    textures: HashMap<PathBuf, PreviewTexture>,
}

impl GridTgsAnimator {
    pub fn new() -> Self {
        let worker_count = worker_count();
        let shared = Arc::new(Shared::default());
        let mut workers = Vec::with_capacity(worker_count);
        for index in 0..worker_count {
            let shared = Arc::clone(&shared);
            match thread::Builder::new()
                .name(format!("sticker-grid-{index}"))
                .spawn(move || worker_loop(index, worker_count, shared))
            {
                Ok(handle) => workers.push(handle),
                Err(error) => {
                    eprintln!("[sticker-grid] 工作线程启动失败: {error}");
                }
            }
        }
        Self {
            shared,
            workers,
            textures: HashMap::new(),
        }
    }

    /// 更新本帧可见的 TGS 集合。路径或分辨率不变时是空操作。
    pub fn set_active<I>(&mut self, items: I)
    where
        I: IntoIterator<Item = (PathBuf, u32)>,
    {
        let next: HashMap<PathBuf, u32> = items.into_iter().collect();
        let changed = {
            let Ok(mut active) = self.shared.active.lock() else {
                return;
            };
            if *active == next {
                false
            } else {
                active.clone_from(&next);
                true
            }
        };
        if !changed {
            return;
        }
        self.textures.retain(|path, _| next.contains_key(path));
        if let Ok(mut frames) = self.shared.frames.lock() {
            frames.retain(|path, _| next.contains_key(path));
        }
    }

    /// 画工作线程产出的当前帧；还没有可用帧时返回 false，由调用方画缩略图。
    pub fn paint(&mut self, ui: &egui::Ui, path: &Path, rect: egui::Rect) -> bool {
        if !ui.is_rect_visible(rect) {
            return false;
        }
        let Some(ready) = self
            .shared
            .frames
            .lock()
            .ok()
            .and_then(|frames| frames.get(path).cloned())
        else {
            return false;
        };
        let size = [ready.frame.width as usize, ready.frame.height as usize];
        let needs_upload = self
            .textures
            .get(path)
            .is_none_or(|texture| texture.seq != ready.seq || texture.size != size);
        if needs_upload {
            let image = ColorImage::from_rgba_premultiplied(
                size,
                &ready.frame.to_rgba_premultiplied8(),
            );
            if let Some(texture) = self.textures.get_mut(path) {
                if texture.size == size {
                    texture.texture.set(image, TextureOptions::LINEAR);
                } else {
                    texture.texture = ui.ctx().load_texture(
                        format!("sticker-grid:{}", path.display()),
                        image,
                        TextureOptions::LINEAR,
                    );
                }
                texture.seq = ready.seq;
                texture.size = size;
            } else {
                let texture = ui.ctx().load_texture(
                    format!("sticker-grid:{}", path.display()),
                    image,
                    TextureOptions::LINEAR,
                );
                self.textures.insert(
                    path.to_path_buf(),
                    PreviewTexture {
                        texture,
                        seq: ready.seq,
                        size,
                    },
                );
            }
        }
        let Some(texture) = self.textures.get(path) else {
            return false;
        };
        let side = rect.width().min(rect.height());
        let square = egui::Rect::from_center_size(rect.center(), egui::vec2(side, side));
        ui.painter().image(
            texture.texture.id(),
            square,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        true
    }
}

impl Default for GridTgsAnimator {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for GridTgsAnimator {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn worker_count() -> usize {
    thread::available_parallelism()
        .map(|count| (count.get() / 2).clamp(MIN_WORKERS, MAX_WORKERS))
        .unwrap_or(MIN_WORKERS)
}

fn worker_index(path: &Path, workers: usize) -> usize {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    (hasher.finish() as usize) % workers.max(1)
}

fn worker_loop(index: usize, workers: usize, shared: Arc<Shared>) {
    let cache = Arc::new(Mutex::new(AnimCache::new(
        GlobalLimits {
            max_fps: 30,
            max_size: 512,
        },
        WORKER_CACHE_BYTES,
    )));
    let mut clips: HashMap<PathBuf, Clip> = HashMap::new();
    let mut failed: HashSet<PathBuf> = HashSet::new();

    while !shared.stop.load(Ordering::Relaxed) {
        let started = Instant::now();
        let active = shared
            .active
            .lock()
            .map(|active| active.clone())
            .unwrap_or_default();
        clips.retain(|path, _| active.contains_key(path));

        for (path, resolution) in active {
            if worker_index(&path, workers) != index || failed.contains(&path) {
                continue;
            }
            if !clips.contains_key(&path) {
                match load_clip(&cache, &path, resolution) {
                    Ok(clip) => {
                        clips.insert(path.clone(), clip);
                    }
                    Err(error) => {
                        eprintln!("[sticker-grid] {} 载入失败: {error}", path.display());
                        failed.insert(path);
                        continue;
                    }
                }
            }
            let Some(clip) = clips.get_mut(&path) else {
                continue;
            };
            clip.player
                .set_resolution(resolution.clamp(16, 512));
            let now = Instant::now();
            let dt = now.saturating_duration_since(clip.last_tick);
            clip.last_tick = now;
            let tick = clip.player.advance(dt.min(Duration::from_millis(100)));
            if !tick.changed && clip.has_frame {
                continue;
            }
            match clip.player.render() {
                Ok(frame) => {
                    clip.has_frame = true;
                    let seq = shared.next_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    if let Ok(mut frames) = shared.frames.lock() {
                        frames.insert(path, ReadyFrame { seq, frame });
                    }
                }
                Err(error) => {
                    eprintln!("[sticker-grid] {} 渲染失败: {error}", path.display());
                    clips.remove(&path);
                    failed.insert(path);
                }
            }
        }

        let interval = if clips.is_empty() {
            IDLE_INTERVAL
        } else {
            FRAME_INTERVAL
        };
        if let Some(remaining) = interval.checked_sub(started.elapsed()) {
            thread::sleep(remaining);
        }
    }
}

fn load_clip(
    cache: &Arc<Mutex<AnimCache>>,
    path: &Path,
    resolution: u32,
) -> Result<Clip, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let source = cache
        .lock()
        .map_err(|_| "贴纸缓存锁已失效".to_owned())?
        .load(&bytes)
        .map_err(|error| error.to_string())?;
    let mut player = Player::new(Arc::clone(cache), source);
    player.set_resolution(resolution.clamp(16, 512));
    player.set_looping(true);
    player.play();
    Ok(Clip {
        player,
        last_tick: Instant::now(),
        has_frame: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_produces_tgs_frames_without_ui_thread_rendering() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("assets/animations/AuthorizationStateWaitCode.tgs");
        let mut animator = GridTgsAnimator::new();
        animator.set_active([(path.clone(), 48)]);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let ready = animator
                .shared
                .frames
                .lock()
                .ok()
                .and_then(|frames| frames.get(&path).cloned());
            if let Some(ready) = ready {
                assert_eq!(ready.frame.width, 48);
                assert!(!ready.frame.pixels.is_empty());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "工作线程 3 秒内没有产出 TGS 帧"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}
