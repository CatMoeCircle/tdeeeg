//! WebM 贴纸的「预解码帧序列」播放：整段解一次，之后只换 UV。
//!
//! ## 为什么整段预解码
//!
//! 实时流式解码是一条贴纸一路解码线程、靠背压把出帧压到原始帧率，一屏几十格时
//! 常驻内存和重建抖动都压不住。旧实现走外部 ffmpeg.exe 子进程（100 格 8 秒内建了
//! 101 条子进程）；现在统一用进程内 FFmpeg（Windows 为共享 DLL，其它平台为静态库），
//! 不再有外部可执行文件。
//!
//! WebM 贴纸是**有限的循环片段**（本地样本 0~3s，中位数 1.2s），更适合
//! 「解一次 → 帧序列排进图集纹理 → 播放只改 UV」：
//!
//! - 每张只解码一次（`sticker_inprocess`，强制 `libvpx-vp9` 保留透明通道）；
//! - 帧按 `ceil(sqrt(n))` 列排进一张图集纹理；帧间隔取解码帧的 duration / pts；
//! - 稳定态零解码、零上传，一帧只是每格一次 `painter.image`；
//! - 内存按字节预算 +「最久没进视口」淘汰，超预算的格子停在缩略图，不再抖动。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use eframe::egui::{self, Color32, ColorImage, Rect, TextureHandle, TextureOptions, Ui};

/// 这条链路负责的最大画布边长（像素）。消息页大图 / 高 DPI 下也够用；图集内存
/// 按「帧数 × 边长²」涨，单张超过 [MAX_ENTRY_BYTES] 会按整数倍抽帧。
/// Android 保持旧的 256 上限（移动端内存更紧，图集链路此前只负责到这一档）。
#[cfg(target_os = "android")]
pub const MAX_SIDE: u32 = 256;
#[cfg(not(target_os = "android"))]
pub const MAX_SIDE: u32 = 512;
/// 解码画布下限。
const MIN_SIDE: u32 = 32;
/// 画布档位：和流式链路一样按 64px 取整，尺寸微调不会触发重新解码。
const CANVAS_BUCKET: u32 = 64;
/// 全部图集纹理的字节预算。
const MAX_BYTES: usize = 512 * 1024 * 1024;
/// 单张上限：超过就按整数倍抽帧（时间戳合并，循环时长不变）。
const MAX_ENTRY_BYTES: usize = 24 * 1024 * 1024;
/// 每帧最多上传的图集字节（`ColorImage` 的预乘 + 纹理创建都在 UI 线程）。
const UPLOAD_BYTES_PER_FRAME: usize = 4 * 1024 * 1024;
/// 解码线程数：单张贴纸解码 ~0.3ms/帧 + 进程启动，2 条足够铺满一屏，
/// 又不会和 UI 抢核心。
const DECODE_THREADS: usize = 2;
/// 排队上限：快速滚动时不无限堆任务。
const MAX_QUEUE: usize = 512;
/// 已解码、等上传预算的结果上限。
const MAX_READY: usize = 64;
/// 淘汰 / 解码失败后的冷却时间（秒）：冷却期内停在缩略图，避免抖动重试。
const RETRY_SECS: f64 = 6.0;
/// 空闲卸载：离开视口超过这么久就丢掉图集。
const IDLE_SECS: f64 = 20.0;
/// 空闲清扫间隔（帧）。
const SWEEP_FRAMES: u64 = 120;
/// 播放重绘间隔（毫秒）：图集播放一帧只是改 UV，代价 ≈ 一次 draw，所以
/// 一屏上百张也按 60fps 重绘（流式链路那种「多张压到 30fps」在这里没必要）。
const FRAME_INTERVAL_MS: u64 = 16;
/// 解码等待期间的重绘间隔：收到结果就上传，不必每帧扫。
const PENDING_INTERVAL_MS: u64 = 30;

/// 一次绘制结果的三种状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FramePaint {
    /// 已经画出（图集纹理）。
    Painted,
    /// 排队 / 解码中：调用方先画缩略图。
    Pending,
    /// 这条链路不接管（没有 libvpx-vp9、画布太大）：调用方画缩略图。
    Unavailable,
}

/// 本机能否走预解码链路：看链接进来的 FFmpeg 有没有 `libvpx-vp9`。
pub fn available() -> bool {
    super::sticker_inprocess::available()
}

/// 把 WebM 贴纸画进 rect；第一次调用会排一次解码任务。
pub fn paint(ui: &Ui, path: &Path, rect: Rect, tint: Color32) -> FramePaint {
    if rect.width() <= 0.0 || rect.height() <= 0.0 || !available() {
        return FramePaint::Unavailable;
    }
    let side = canvas_side(ui.ctx().pixels_per_point(), rect);
    if side > MAX_SIDE {
        return FramePaint::Unavailable;
    }
    RUNTIME.with(|cell| cell.borrow_mut().paint(ui, path, side, rect, tint))
}

/// 滚动途中：只画已经就绪的图集，不推进、不排队、不要重绘。
pub fn paint_cached(ui: &Ui, path: &Path, rect: Rect) -> bool {
    if !available() {
        return false;
    }
    RUNTIME.with(|cell| cell.borrow().paint_cached(ui, path, rect))
}

/// 文件被替换 / 删除。
pub fn forget(path: &Path) {
    RUNTIME.with(|cell| {
        let mut runtime = cell.borrow_mut();
        runtime.entries.remove(path);
        runtime.pending.remove(path);
        runtime.queue.retain(|(queued, _)| queued != path);
        runtime.queued.remove(path);
        runtime.dropped.remove(path);
    });
}

/// 账号切换 / 缓存重置。
pub fn clear() {
    RUNTIME.with(|cell| *cell.borrow_mut() = FramesRuntime::default());
}

thread_local! {
    /// 全进程共用一个实例：预算、队列与解码线程都是进程级资源。
    static RUNTIME: std::cell::RefCell<FramesRuntime> =
        std::cell::RefCell::new(FramesRuntime::default());
}

/// 图集元数据：帧在 cols×rows 网格里的位置与时间轴（不含 GL 句柄，便于单测）。
#[derive(Clone, Debug)]
struct Atlas {
    side: u32,
    cols: u32,
    rows: u32,
    frames: u32,
    durations_ms: Vec<u16>,
    total_ms: f64,
    bytes: usize,
}

impl Atlas {
    /// 当前该播第几帧：按累积时长取，超过循环长度就取模。
    fn frame_at(&self, time_ms: f64) -> usize {
        let total = self.total_ms.max(1.0);
        let local = time_ms.rem_euclid(total);
        let mut acc = 0.0;
        for (index, duration) in self.durations_ms.iter().enumerate() {
            acc += f64::from(*duration);
            if local < acc {
                return index;
            }
        }
        (self.frames as usize).saturating_sub(1)
    }

    /// 帧在图集里的 UV：内缩半个像素，避免 LINEAR 采样吃到相邻帧。
    fn uv(&self, index: usize) -> Rect {
        let cols = self.cols.max(1);
        let rows = self.rows.max(1);
        let side = self.side.max(1) as f32;
        let index = index.min((self.frames as usize).saturating_sub(1));
        let col = (index as u32 % cols) as f32;
        let row = (index as u32 / cols) as f32;
        let width = cols as f32 * side;
        let height = rows as f32 * side;
        let inset = 0.5;
        Rect::from_min_max(
            egui::pos2(
                (col * side + inset) / width,
                (row * side + inset) / height,
            ),
            egui::pos2(
                ((col + 1.0) * side - inset) / width,
                ((row + 1.0) * side - inset) / height,
            ),
        )
    }
}

/// 一张贴纸的图集 + 纹理。
struct Entry {
    atlas: Atlas,
    texture: TextureHandle,
    seen_frame: u64,
    last_visible_at: f64,
}

/// 解码结果（帧已经排进图集缓冲区）。
struct Decoded {
    atlas: Atlas,
    rgba: Vec<u8>,
}

struct Pending {
    rx: Receiver<Decoded>,
}

#[derive(Default)]
struct FramesRuntime {
    entries: HashMap<PathBuf, Entry>,
    pending: HashMap<PathBuf, Pending>,
    queue: VecDeque<(PathBuf, u32)>,
    queued: HashSet<PathBuf>,
    /// 解码完、等上传预算的结果。
    ready: VecDeque<(PathBuf, Decoded)>,
    /// 失败 / 被淘汰的文件 → 冷却截止时间。
    dropped: HashMap<PathBuf, f64>,
    in_flight: usize,
    total_bytes: usize,
    swept_frame: u64,
    /// 上次收结果 / 上传的帧号：一帧只跑一次，否则 100 格会把上传预算放大 100 倍。
    polled_frame: Option<u64>,
}

impl FramesRuntime {
    fn paint(
        &mut self,
        ui: &Ui,
        path: &Path,
        side: u32,
        rect: Rect,
        tint: Color32,
    ) -> FramePaint {
        let ctx = ui.ctx().clone();
        let frame_nr = ctx.cumulative_frame_nr();
        let now = ui.input(|input| input.time);
        let visible = ui.is_rect_visible(rect);
        if self.polled_frame != Some(frame_nr) {
            self.polled_frame = Some(frame_nr);
            self.poll(&ctx, now, frame_nr);
            self.pump_queue(now);
        }

        if let Some(entry) = self.entries.get_mut(path) {
            entry.seen_frame = frame_nr;
            entry.last_visible_at = now;
            if visible {
                let index = entry.atlas.frame_at(now * 1000.0);
                let uv = entry.atlas.uv(index);
                ui.painter().image(entry.texture.id(), rect, uv, tint);
            }
            if side > entry.atlas.side {
                // 画得比解码画布大：这一帧先按小的画，下一帧调度重建。
                self.request(path, side);
            }
            // Android 的窗口焦点事件不如桌面可靠；图集播放只由可见性门控，
            // 否则失焦帧会让 WebM 贴纸停在第一帧（TGS / WebP 另有主循环档位兜底）。
            if visible && (cfg!(target_os = "android") || ctx.input(|input| input.focused)) {
                ctx.request_repaint_after(Duration::from_millis(FRAME_INTERVAL_MS));
            }
            return FramePaint::Painted;
        }
        if self.dropped.get(path).is_some_and(|until| now < *until) {
            return FramePaint::Pending;
        }
        if visible {
            self.request(path, side);
        }
        FramePaint::Pending
    }

    fn paint_cached(&self, ui: &Ui, path: &Path, rect: Rect) -> bool {
        let Some(entry) = self.entries.get(path) else {
            return false;
        };
        if ui.is_rect_visible(rect) {
            let index = entry.atlas.frame_at(ui.input(|input| input.time) * 1000.0);
            let uv = entry.atlas.uv(index);
            ui.painter()
                .image(entry.texture.id(), rect, uv, Color32::WHITE);
        }
        true
    }

    /// 排一次解码（按路径 + 目标画布去重）。
    fn request(&mut self, path: &Path, side: u32) {
        if self.queued.contains(path) || self.pending.contains_key(path) {
            return;
        }
        if self.queue.len() >= MAX_QUEUE {
            return;
        }
        if self
            .entries
            .get(path)
            .is_some_and(|entry| entry.atlas.side >= side)
        {
            return;
        }
        let path = path.to_path_buf();
        self.queued.insert(path.clone());
        self.queue.push_back((path, side));
    }

    /// 把队列里的任务交给解码线程（最多 2×线程数在飞）。
    fn pump_queue(&mut self, now: f64) {
        while self.in_flight < DECODE_THREADS * 2 {
            let Some((path, side)) = self.queue.pop_front() else {
                return;
            };
            self.queued.remove(&path);
            let (tx, rx) = channel();
            if !submit(Job { path: path.clone(), side, tx }) {
                self.dropped.insert(path, now + RETRY_SECS);
                continue;
            }
            self.in_flight += 1;
            self.pending.insert(path, Pending { rx });
        }
    }

    /// 每帧一次：收结果、按预算上传、淘汰超预算 / 空闲条目。
    fn poll(&mut self, ctx: &egui::Context, now: f64, frame_nr: u64) {
        let mut finished: Vec<(PathBuf, Option<Decoded>)> = Vec::new();
        self.pending.retain(|path, job| match job.rx.try_recv() {
            Ok(decoded) => {
                finished.push((path.clone(), Some(decoded)));
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => {
                finished.push((path.clone(), None));
                false
            }
        });
        for (path, decoded) in finished {
            self.in_flight = self.in_flight.saturating_sub(1);
            match decoded {
                Some(decoded) if decoded.atlas.frames > 0 => {
                    self.ready.push_back((path, decoded));
                }
                _ => {
                    if std::env::var_os("TD_TRACE").is_some() {
                        eprintln!("[sticker-frames] {} 解码失败", path.display());
                    }
                    self.dropped.insert(path, now + RETRY_SECS);
                }
            }
        }
        // 结果积压时只保最新的：内存优先给正在看的那屏。
        while self.ready.len() > MAX_READY {
            self.ready.pop_front();
        }

        let mut uploaded = 0usize;
        while uploaded < UPLOAD_BYTES_PER_FRAME {
            let Some((path, decoded)) = self.ready.pop_front() else {
                break;
            };
            if self.dropped.get(&path).is_some_and(|until| now < *until) {
                continue;
            }
            if self
                .entries
                .get(&path)
                .is_some_and(|entry| entry.atlas.side >= decoded.atlas.side)
            {
                continue;
            }
            uploaded += decoded.rgba.len();
            self.insert(ctx, path, decoded, now, frame_nr);
        }

        if frame_nr.saturating_sub(self.swept_frame) >= SWEEP_FRAMES {
            self.swept_frame = frame_nr;
            self.entries
                .retain(|_, entry| now - entry.last_visible_at <= IDLE_SECS);
            self.dropped.retain(|_, until| now < *until);
            self.recount();
        }
        if !self.pending.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(PENDING_INTERVAL_MS));
        }
    }

    fn insert(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        decoded: Decoded,
        now: f64,
        frame_nr: u64,
    ) {
        let atlas = decoded.atlas;
        let image = ColorImage::from_rgba_unmultiplied(
            [
                (atlas.cols * atlas.side) as usize,
                (atlas.rows * atlas.side) as usize,
            ],
            &decoded.rgba,
        );
        let name = format!("sticker-frames:{}", path.display());
        let texture = ctx.load_texture(name, image, TextureOptions::LINEAR);
        if let Some(old) = self.entries.remove(&path) {
            self.total_bytes = self.total_bytes.saturating_sub(old.atlas.bytes);
        }
        self.total_bytes += atlas.bytes;
        self.entries.insert(
            path,
            Entry {
                atlas,
                texture,
                seen_frame: frame_nr,
                last_visible_at: now,
            },
        );
        self.enforce_budget(now, frame_nr);
    }

    /// 超预算：先淘汰离屏最久的；全都在屏上时淘汰「最久没进视口」的那张并冷却，
    /// 让它停在缩略图上，而不是每帧反复解码。
    fn enforce_budget(&mut self, now: f64, frame_nr: u64) {
        while self.total_bytes > MAX_BYTES {
            let offscreen = self
                .entries
                .iter()
                .filter(|(_, entry)| entry.seen_frame + 2 < frame_nr)
                .min_by_key(|(_, entry)| entry.last_visible_at as i64)
                .map(|(path, _)| path.clone());
            let victim = offscreen.or_else(|| {
                self.entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_visible_at as i64)
                    .map(|(path, _)| path.clone())
            });
            let Some(victim) = victim else {
                break;
            };
            if let Some(entry) = self.entries.remove(&victim) {
                self.total_bytes = self.total_bytes.saturating_sub(entry.atlas.bytes);
            }
            self.dropped.insert(victim, now + RETRY_SECS);
        }
    }

    fn recount(&mut self) {
        self.total_bytes = self
            .entries
            .values()
            .map(|entry| entry.atlas.bytes)
            .sum();
    }
}

/// 解码画布：逻辑尺寸 × DPI，按 64px 取整（与流式链路同一档位）。
fn canvas_side(pixels_per_point: f32, rect: Rect) -> u32 {
    let side = (rect.width().max(rect.height()) * pixels_per_point).ceil() as u32;
    let side = side.clamp(MIN_SIDE, MAX_SIDE);
    side.div_ceil(CANVAS_BUCKET).max(1) * CANVAS_BUCKET
}

/// 一条解码任务。
struct Job {
    path: PathBuf,
    side: u32,
    tx: Sender<Decoded>,
}

/// 把任务交给进程级的解码线程池；线程池起不来返回 false。
fn submit(job: Job) -> bool {
    workers().send(job).is_ok()
}

fn workers() -> &'static Sender<Job> {
    static SENDER: OnceLock<Sender<Job>> = OnceLock::new();
    SENDER.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for index in 0..DECODE_THREADS {
            let rx = Arc::clone(&rx);
            let spawned = std::thread::Builder::new()
                .name(format!("sticker-frames-{index}"))
                .spawn(move || loop {
                    let job = match rx.lock() {
                        Ok(guard) => guard.recv(),
                        Err(_) => return,
                    };
                    match job {
                        Ok(job) => run_job(job),
                        Err(_) => return,
                    }
                });
            if let Err(error) = spawned {
                eprintln!("[sticker-frames] 解码线程启动失败：{error}");
            }
        }
        tx
    })
}

fn run_job(job: Job) {
    let decoded = decode(&job.path, job.side);
    // 接收端可能已经放弃（切页 / 清缓存）：忽略发送错误。
    let _ = job.tx.send(decoded);
}

/// 一次性解码整段：`-i` 不加 `-re` / `-stream_loop`，读完即止。
fn decode(path: &Path, side: u32) -> Decoded {
    let empty = Decoded {
        atlas: Atlas {
            side,
            cols: 1,
            rows: 1,
            frames: 0,
            durations_ms: Vec::new(),
            total_ms: 0.0,
            bytes: 0,
        },
        rgba: Vec::new(),
    };
    let Some(native) = super::sticker_inprocess::decode(path, side) else {
        return empty;
    };
    let frame_bytes = (side as usize)
        .saturating_mul(side as usize)
        .saturating_mul(4);
    if frame_bytes == 0 {
        return empty;
    }
    let frames = native.rgba.len() / frame_bytes;
    if frames == 0 {
        return empty;
    }
    let durations_ms = if native.durations_ms.len() == frames {
        native.durations_ms
    } else {
        vec![40; frames]
    };
    let mut decoded = pack(side, &native.rgba, frames, durations_ms);
    // 单张超预算就按整数倍抽帧（时间戳合并，循环时长不变）。
    while decoded.rgba.len() > MAX_ENTRY_BYTES && decoded.atlas.frames > 2 {
        decoded = decimate(&decoded);
    }
    decoded
}

/// 帧序列排进图集：`cols = ceil(sqrt(n))`，按行拷贝。
fn pack(side: u32, raw: &[u8], frames: usize, durations_ms: Vec<u16>) -> Decoded {
    let cols = (frames as f64).sqrt().ceil().max(1.0) as u32;
    let rows = (frames as u32).div_ceil(cols.max(1));
    let row_bytes = (side as usize) * 4;
    let atlas_width = (cols as usize) * row_bytes;
    let mut rgba = vec![0u8; atlas_width * (rows as usize) * (side as usize)];
    let frame_bytes = (side as usize) * (side as usize) * 4;
    for index in 0..frames {
        let col = index % cols as usize;
        let row = index / cols as usize;
        let src = &raw[index * frame_bytes..(index + 1) * frame_bytes];
        for line in 0..side as usize {
            let dst_at = (row * side as usize + line) * atlas_width + col * row_bytes;
            let src_at = line * row_bytes;
            rgba[dst_at..dst_at + row_bytes]
                .copy_from_slice(&src[src_at..src_at + row_bytes]);
        }
    }
    Decoded {
        atlas: Atlas {
            side,
            cols,
            rows,
            frames: frames as u32,
            total_ms: durations_ms
                .iter()
                .map(|duration| f64::from(*duration))
                .sum(),
            bytes: rgba.len(),
            durations_ms,
        },
        rgba,
    }
}

/// 抽掉奇数帧，帧间隔合并到前一帧（循环时长不变）。
fn decimate(decoded: &Decoded) -> Decoded {
    let side = decoded.atlas.side as usize;
    let row_bytes = side * 4;
    let src_cols = decoded.atlas.cols.max(1) as usize;
    let src_atlas_width = src_cols * row_bytes;
    let kept = (decoded.atlas.frames as usize).div_ceil(2);
    let cols = (kept as f64).sqrt().ceil().max(1.0) as u32;
    let rows = (kept as u32).div_ceil(cols.max(1));
    let atlas_width = (cols as usize) * row_bytes;
    let mut rgba = vec![0u8; atlas_width * (rows as usize) * side];
    let mut durations: Vec<u16> = Vec::with_capacity(kept);
    let mut target = 0usize;
    for index in 0..decoded.atlas.frames as usize {
        if index % 2 != 0 {
            if let Some(last) = durations.last_mut() {
                *last = (*last).saturating_add(decoded.atlas.durations_ms[index]);
            }
            continue;
        }
        let col = target % cols as usize;
        let row = target / cols as usize;
        let src_col = index % src_cols;
        let src_row = index / src_cols;
        for line in 0..side {
            let dst_at = (row * side + line) * atlas_width + col * row_bytes;
            let src_at = (src_row * side + line) * src_atlas_width + src_col * row_bytes;
            rgba[dst_at..dst_at + row_bytes]
                .copy_from_slice(&decoded.rgba[src_at..src_at + row_bytes]);
        }
        durations.push(decoded.atlas.durations_ms[index]);
        target += 1;
    }
    Decoded {
        atlas: Atlas {
            side: decoded.atlas.side,
            cols,
            rows,
            frames: target as u32,
            total_ms: durations.iter().map(|duration| f64::from(*duration)).sum(),
            bytes: rgba.len(),
            durations_ms: durations,
        },
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 画布档位：按 64px 取整、上限 512（覆盖消息页高 DPI 大图）。
    #[test]
    fn canvas_buckets_and_caps() {
        let square = |side: f32| Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(side, side));
        assert_eq!(canvas_side(1.0, square(100.0)), 128);
        assert_eq!(canvas_side(1.0, square(160.0)), 192);
        assert_eq!(canvas_side(1.0, square(200.0)), 256);
        assert_eq!(canvas_side(1.0, square(8.0)), CANVAS_BUCKET);
        if MAX_SIDE >= 320 {
            assert_eq!(canvas_side(2.0, square(160.0)), 320);
        }
        assert_eq!(canvas_side(2.0, square(400.0)), MAX_SIDE);
    }

    /// 图集排布与 UV：5 帧 → 3 列 2 行，相邻帧不重叠，向内缩半个像素。
    #[test]
    fn packs_frames_into_grid_and_maps_uv() {
        let side = 4u32;
        let frames = 5usize;
        let raw = vec![7u8; frames * (side * side * 4) as usize];
        let decoded = pack(side, &raw, frames, vec![40; frames]);
        assert_eq!((decoded.atlas.cols, decoded.atlas.rows), (3, 2));
        let atlas = &decoded.atlas;
        let uv0 = atlas.uv(0);
        let uv1 = atlas.uv(1);
        assert!(uv0.right() <= uv1.left(), "相邻帧 UV 不能重叠");
        assert!(uv0.min.x > 0.0 && uv0.max.x < 1.0, "必须内缩半个像素");
        assert!(atlas.uv(3).min.y > 0.0, "第 4 帧换到第二行");
        assert!(
            (atlas.uv(4).min.y - atlas.uv(3).min.y).abs() < f32::EPSILON,
            "同一行 y 相同"
        );
    }

    /// 时间 → 帧序号：按累积时长取，循环取模。
    #[test]
    fn picks_frame_by_elapsed_time() {
        let mut atlas = Atlas {
            side: 4,
            cols: 2,
            rows: 2,
            frames: 4,
            durations_ms: vec![100, 100, 100, 100],
            total_ms: 400.0,
            bytes: 0,
        };
        assert_eq!(atlas.frame_at(0.0), 0);
        assert_eq!(atlas.frame_at(150.0), 1);
        assert_eq!(atlas.frame_at(399.0), 3);
        assert_eq!(atlas.frame_at(450.0), 0, "400ms 循环取模");
        atlas.durations_ms = vec![500];
        assert_eq!(atlas.frame_at(1234.0), 0);
    }

    /// 抽帧后帧数减半、总时长不变。
    #[test]
    fn decimation_keeps_total_duration() {
        let side = 2u32;
        let frames = 6usize;
        let raw = vec![1u8; frames * (side * side * 4) as usize];
        let decoded = pack(side, &raw, frames, vec![30; frames]);
        let half = decimate(&decoded);
        assert_eq!(half.atlas.frames, 3);
        assert_eq!(half.atlas.total_ms, decoded.atlas.total_ms);
    }
}
