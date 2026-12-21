//! Shared message-media preview cache.
//!
//! The avatar pipeline remains the single owner of TDLib download scheduling. This
//! module adds aspect-preserving media textures, local-file previews, display-time
//! rounded clipping, and a small per-file state machine for retry presentation.
//!
//! Decodable formats follow the `image` features enabled in Cargo.toml; callers keep
//! unsupported formats on thumbnail or placeholder paths instead of reporting a
//! permanent decode error.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, ColorImage, Context, CornerRadius, Rect, TextureHandle, TextureOptions, Ui,
};

use crate::store::{media_files, models::AvatarPhoto};
use crate::tdlib::queue::Priority;

const MAX_EDGE: u32 = 1024;
const MAX_ENTRIES: usize = 256;
const READ_RETRY: Duration = Duration::from_secs(2);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(45);

/// 每帧上传预算：张数与像素数都卡。上传是 GPU 侧拷贝（1024×768 一张约 3 MB），
/// 一屏新进入四五张一起传，同样会把这一帧的预算吃掉。
const UPLOAD_MAX_PER_FRAME: usize = 2;
const UPLOAD_MAX_PIXELS_PER_FRAME: usize = 2_500_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadState {
    Ready,
    Pending,
    Idle,
    Failed,
    Unavailable,
}

#[derive(Debug, Clone, Copy)]
pub struct Preview {
    pub state: LoadState,
    pub painted: bool,
}

/// 预览贴图在目标矩形里的填充方式（等价 CSS `object-fit` + `object-position`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// 等比铺满、居中裁切：缩略图 / 相册宫格 / 地图瓦片。
    Cover,
    /// 等比铺满、顶部对齐裁切：长截图预览要先露出抬头（页面标题 / 首条消息），
    /// 居中对齐会直接裁掉正中间的内容。
    CoverTop,
}

impl Preview {
    pub const fn none(state: LoadState) -> Self {
        Self {
            state,
            painted: false,
        }
    }
}

/// 头像缩略图旧管线只吃单值圆角：按显示矩形的最大圆角兜底。
fn thumb_radius_pct(rect: Rect, radii: CornerRadius) -> u8 {
    let short = rect.width().min(rect.height()).max(1.0);
    let radius = radii.nw.max(radii.ne).max(radii.sw).max(radii.se);
    if radius == 0 {
        0
    } else {
        ((radius as f32 * 200.0 / short).ceil() as u8).clamp(1, 100)
    }
}

#[derive(Default)]
struct Entry {
    texture: Option<TextureHandle>,
    rgba: Option<DecodedImage>,
    /// 解码后的原始像素尺寸：上传后 `rgba` 会被释放，但 cover/UV 仍需用它。
    size: Option<(usize, usize)>,
    source: Option<PathBuf>,
    pending: Option<PathBuf>,
    failed_at: Option<Instant>,
    decode_failed: bool,
    used: u64,
}

struct DecodedImage {
    width: usize,
    height: usize,
    /// 上传前临时持有的 RGBA；贴图进缓存后立即释放。
    pixels: Vec<u8>,
}

struct DecodeResult {
    key: i64,
    source: PathBuf,
    image: Option<DecodedImage>,
}

thread_local! {
    static ENTRIES: RefCell<HashMap<i64, Entry>> = RefCell::new(HashMap::new());
    static DECODING: RefCell<HashSet<i64>> = RefCell::new(HashSet::new());
    static DECODE_TX: RefCell<Option<Sender<(i64, PathBuf, Vec<u8>)>>> = RefCell::new(None);
    static DECODE_RX: RefCell<Option<Receiver<DecodeResult>>> = RefCell::new(None);
    /// 上传预算按帧（egui pass）计，不按 `pump()` 调用次数：一屏多个媒体格时
    /// 一帧会调很多次 `pump()`，按调用次数算等于没有预算。
    static UPLOAD_PASS: Cell<u64> = Cell::new(u64::MAX);
    static UPLOAD_USED: Cell<(usize, usize)> = Cell::new((0, 0));
    static FRAME: RefCell<u64> = RefCell::new(0);
    static DOWNLOAD_MARKS: RefCell<HashMap<i32, Instant>> = RefCell::new(HashMap::new());
}

pub fn resolve_local(file_id: i32, explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit.filter(|path| path.is_file()) {
        return Some(path.to_path_buf());
    }
    if file_id > 0 {
        return media_files::get(file_id).filter(|path| path.is_file());
    }
    None
}

pub fn download_state(file_id: i32, explicit: Option<&Path>) -> LoadState {
    if resolve_local(file_id, explicit).is_some() {
        return LoadState::Ready;
    }
    if file_id <= 0 {
        return LoadState::Unavailable;
    }
    if explicit.is_some_and(|path| !path.as_os_str().is_empty()) {
        return LoadState::Failed;
    }
    DOWNLOAD_MARKS.with(|marks| {
        let marks = marks.borrow();
        match marks.get(&file_id) {
            Some(at) if at.elapsed() < DOWNLOAD_TIMEOUT => LoadState::Pending,
            Some(_) => LoadState::Failed,
            None => LoadState::Idle,
        }
    })
}

pub fn mark_requested(file_id: i32) {
    if file_id > 0 {
        DOWNLOAD_MARKS.with(|marks| {
            marks.borrow_mut().insert(file_id, Instant::now());
        });
    }
}

pub fn invalidate(file_id: i32, path: Option<&Path>) {
    ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        if file_id > 0 {
            entries.remove(&(file_id as i64));
        }
        if let Some(path) = path {
            entries.remove(&path_key(path));
        }
    });
    DECODING.with(|decoding| {
        let mut decoding = decoding.borrow_mut();
        if file_id > 0 {
            decoding.remove(&(file_id as i64));
        }
        if let Some(path) = path {
            decoding.remove(&path_key(path));
        }
    });
    if file_id > 0 {
        DOWNLOAD_MARKS.with(|marks| {
            marks.borrow_mut().remove(&file_id);
        });
    }
}

pub fn request(ui: &Ui, rect: Rect, file_id: i32, priority: Priority) -> bool {
    if file_id <= 0 || rect.width() < 1.0 || rect.height() < 1.0 || !ui.is_rect_visible(rect) {
        return false;
    }
    invalidate(file_id, None);
    mark_requested(file_id);
    let photo = AvatarPhoto {
        file_id,
        ..AvatarPhoto::default()
    };
    crate::ui::components::avatars::paint(ui, rect, "", 0, Some(&photo), 0, false, priority);
    ui.ctx().request_repaint();
    true
}

/// 查看器首帧同步解码的体积上限。
///
/// 本地文件已经下载完成时，查看器打开的第一帧必须直接出图——异步解码会让用户先看到
/// 一圈加载指示器（就是「明明已经下载好了却还在加载」）。这里只对常规大小的图片同步
/// 解码（几 MB 的 JPEG 在 UI 线程上几十毫秒），超大文件仍交给后台线程，避免卡死。
const SYNC_DECODE_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// 查看器一帧的解码结果。
pub struct ViewerImage {
    /// 当前可以直接绘制的贴图（全尺寸还没好时是低一档的备用尺寸）。
    pub texture: Option<TextureHandle>,
    pub state: LoadState,
    /// [Self::texture] 是否就是最优先（全尺寸）候选。
    pub preferred_ready: bool,
}

impl ViewerImage {
    fn none(state: LoadState) -> Self {
        Self {
            texture: None,
            state,
            preferred_ready: false,
        }
    }
}

/// 图片查看器用：按候选顺序（全尺寸 → 已下载的其它尺寸）挑一张**能立刻画出来**的贴图。
///
/// 与 [paint] 的区别：不画占位、不裁切，只返回长边 ≤ MAX_EDGE 的贴图，由
/// `media_viewer::show_image` 自己按等比 fit 绘制。
///
/// 关键行为：
/// - 全尺寸文件已经落盘：第一帧同步解码并返回，不再闪加载圈；
/// - 全尺寸还没下载：立刻画已经下载好的最大尺寸（不再空转 spinner），同时排全尺寸下载；
/// - 只有真正一张本地文件都没有时才返回 `None` + Pending；
/// - 缓存键与消息格子共用（`file_id`），消息里已经解码过的图打开查看器直接复用，
///   不会重新读盘/重新解码。
pub fn viewer_texture_best(
    ctx: &Context,
    photos: &[&AvatarPhoto],
    fallback_file_id: i32,
    priority: Priority,
) -> ViewerImage {
    pump(ctx);
    trim();

    // 候选去重：同一 file_id 只保留第一次出现（调用方按优先级排序）。
    let mut candidates: Vec<(i32, Option<PathBuf>)> = Vec::new();
    for photo in photos {
        let file_id = if photo.file_id > 0 {
            photo.file_id
        } else {
            fallback_file_id
        };
        if file_id <= 0 && photo.local_path.is_none() {
            continue;
        }
        if candidates.iter().any(|(id, _)| *id == file_id) {
            continue;
        }
        let local = resolve_local(photo.file_id, photo.local_path.as_deref()).or_else(|| {
            (file_id != photo.file_id)
                .then(|| resolve_local(file_id, None))
                .flatten()
        });
        candidates.push((file_id, local));
    }
    if candidates.is_empty() && fallback_file_id > 0 {
        candidates.push((fallback_file_id, resolve_local(fallback_file_id, None)));
    }
    let Some((preferred_id, _)) = candidates.first().cloned() else {
        return ViewerImage::none(LoadState::Unavailable);
    };

    // 全尺寸没落盘就排 TDLib 下载；即使先用低一档顶上，也要在后台补全。
    if candidates[0].1.is_none() {
        crate::ui::components::avatars::request_download(preferred_id, priority);
        mark_requested(preferred_id);
    }

    let mut pending = false;
    let mut preferred_failed = false;
    for (index, (file_id, local)) in candidates.iter().enumerate() {
        let Some(path) = local.as_deref() else {
            continue;
        };
        if *file_id > 0 {
            crate::ui::components::avatars::note_file(*file_id, path);
        }
        let key = key_for(*file_id, path);
        // 消息格子可能已经解码好同一张图：直接复用，不重新读盘。
        if let Some(texture) = texture_handle(ctx, key, path, false) {
            return ViewerImage {
                texture: Some(texture),
                state: LoadState::Ready,
                preferred_ready: index == 0,
            };
        }
        // 本地文件已就绪却还没解码：第一帧同步解码，保证打开即出图。
        if sync_decode_ready(key, path) && decode_sync(key, path) {
            if let Some(texture) = texture_handle(ctx, key, path, false) {
                return ViewerImage {
                    texture: Some(texture),
                    state: LoadState::Ready,
                    preferred_ready: index == 0,
                };
            }
        }
        if schedule_decode(key, path) == LoadState::Failed {
            if index == 0 {
                preferred_failed = true;
            }
            continue;
        }
        pending = true;
    }

    let state = if candidates[0].1.is_some() {
        if preferred_failed && !pending {
            LoadState::Failed
        } else {
            LoadState::Pending
        }
    } else {
        LoadState::Pending
    };
    ViewerImage::none(state)
}

/// 调试/本地预览：直接解码一个本地图片文件给查看器用（不需要 TDLib photo 句柄）。
pub fn viewer_texture_local(ctx: &Context, path: &Path) -> (Option<TextureHandle>, LoadState) {
    pump(ctx);
    trim();
    if !path.is_file() {
        return (None, LoadState::Failed);
    }
    let photo = AvatarPhoto {
        local_path: Some(path.to_path_buf()),
        ..AvatarPhoto::default()
    };
    let image = viewer_texture_best(ctx, &[&photo], 0, Priority::Normal);
    (image.texture, image.state)
}

/// 取（必要时按每帧预算上传）一张图的唯一贴图。
///
/// 圆角不再烘进贴图：同一张图在气泡、宫格、查看器里复用同一张原始纹理，圆角由
/// [rounded_image::paint] 按当前显示矩形裁剪。查看器首帧传 `false` 立即上传，
/// 消息流传 `true` 服从每帧张数 / 像素预算；超预算时下一帧再试。
fn texture_handle(
    ctx: &Context,
    key: i64,
    path: &Path,
    respect_upload_budget: bool,
) -> Option<TextureHandle> {
    let frame = FRAME.with(|frame| *frame.borrow());
    let (texture, pending) = ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let entry = entries.entry(key).or_default();
        entry.used = frame;
        if entry.source.as_deref() != Some(path) || entry.decode_failed {
            return (None, None);
        }
        let pending = entry.rgba.as_ref().map(|image| (image.width, image.height));
        (entry.texture.clone(), pending)
    });
    if let Some(texture) = texture {
        return Some(texture);
    }
    let (width, height) = pending?;
    if respect_upload_budget && !claim_upload_budget(ctx, width.saturating_mul(height)) {
        ctx.request_repaint();
        return None;
    }
    let image = ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let entry = entries.get_mut(&key)?;
        if entry.source.as_deref() != Some(path) || entry.decode_failed {
            return None;
        }
        entry.rgba.take()
    })?;
    let texture = ctx.load_texture(
        format!("message-media-{key}"),
        ColorImage::from_rgba_unmultiplied([image.width, image.height], &image.pixels),
        TextureOptions::LINEAR,
    );
    ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        if let Some(entry) = entries.get_mut(&key) {
            if entry.source.as_deref() == Some(path) && entry.rgba.is_none() {
                entry.texture = Some(texture.clone());
            }
        }
    });
    Some(texture)
}

/// 按 egui pass 扣减上传预算；第一张永远放行，避免超大图把队列永久堵死。
fn claim_upload_budget(ctx: &Context, pixels: usize) -> bool {
    claim_upload_budget_for_pass(ctx.cumulative_pass_nr(), pixels)
}

fn claim_upload_budget_for_pass(pass: u64, pixels: usize) -> bool {
    UPLOAD_USED.with(|used| {
        UPLOAD_PASS.with(|last| {
            if last.get() != pass {
                last.set(pass);
                used.set((0, 0));
            }
            let (uploaded, sent_pixels) = used.get();
            if uploaded >= UPLOAD_MAX_PER_FRAME {
                return false;
            }
            if uploaded > 0 && sent_pixels.saturating_add(pixels) > UPLOAD_MAX_PIXELS_PER_FRAME {
                return false;
            }
            used.set((uploaded + 1, sent_pixels.saturating_add(pixels)));
            true
        })
    })
}

pub fn paint(
    ui: &Ui,
    rect: Rect,
    file_id: i32,
    local_path: Option<&Path>,
    thumbnail: Option<&AvatarPhoto>,
    radii: CornerRadius,
    allow_full: bool,
    priority: Priority,
) -> Preview {
    paint_fit(
        ui,
        rect,
        file_id,
        local_path,
        thumbnail,
        radii,
        allow_full,
        priority,
        Fit::Cover,
    )
}

/// 同 [paint]，但可以指定贴图填充方式（长截图预览按顶部对齐裁切）。
pub fn paint_fit(
    ui: &Ui,
    rect: Rect,
    file_id: i32,
    local_path: Option<&Path>,
    thumbnail: Option<&AvatarPhoto>,
    radii: CornerRadius,
    allow_full: bool,
    priority: Priority,
    fit: Fit,
) -> Preview {
    pump(ui.ctx());
    // 头像缩略图管线只能吃单值百分比，按最大的角兜底。
    let thumb_pct = thumb_radius_pct(rect, radii);
    trim();
    if rect.width() < 1.0 || rect.height() < 1.0 || !ui.is_rect_visible(rect) {
        return Preview::none(LoadState::Unavailable);
    }

    let resolved = resolve_local(file_id, local_path);
    if allow_full {
        if let Some(path) = resolved.as_deref() {
            if file_id > 0 {
                crate::ui::components::avatars::note_file(file_id, path);
            }
            let key = key_for(file_id, path);
            if let Some(texture) = texture_handle(ui.ctx(), key, path, true) {
                draw_cover(ui, rect, texture.id(), key, fit, radii);
                return Preview {
                    state: LoadState::Ready,
                    painted: true,
                };
            }
            let state = schedule_decode(key, path);
            if state == LoadState::Failed {
                return Preview::none(LoadState::Failed);
            }
            if let Some(photo) = thumbnail {
                let painted = crate::ui::components::avatars::paint(
                    ui,
                    rect,
                    "",
                    0,
                    Some(photo),
                    thumb_pct,
                    false,
                    priority,
                );
                return Preview {
                    state: LoadState::Pending,
                    painted,
                };
            }
            return Preview::none(LoadState::Pending);
        }
        if local_path.is_some() {
            return Preview::none(LoadState::Failed);
        }
    }

    if let Some(photo) = thumbnail {
        if let Some(path) = resolve_local(photo.file_id, photo.local_path.as_deref()) {
            if photo.file_id > 0 {
                crate::ui::components::avatars::note_file(photo.file_id, &path);
            }
            let key = key_for(photo.file_id, &path);
            if let Some(texture) = texture_handle(ui.ctx(), key, &path, true) {
                draw_cover(ui, rect, texture.id(), key, fit, radii);
                return Preview {
                    state: LoadState::Ready,
                    painted: true,
                };
            }
            let state = schedule_decode(key, &path);
            let mut painted = false;
            if photo.mini.is_some() {
                painted = crate::ui::components::avatars::paint(
                    ui,
                    rect,
                    "",
                    0,
                    Some(photo),
                    thumb_pct,
                    false,
                    priority,
                );
            }
            return Preview { state, painted };
        }
        let painted = crate::ui::components::avatars::paint(
            ui,
            rect,
            "",
            0,
            Some(photo),
            thumb_pct,
            false,
            priority,
        );
        if photo.file_id > 0 {
            mark_requested(photo.file_id);
        }
        return Preview {
            state: LoadState::Pending,
            painted,
        };
    }

    if allow_full && file_id > 0 {
        let photo = AvatarPhoto {
            file_id,
            ..AvatarPhoto::default()
        };
        crate::ui::components::avatars::paint(
            ui,
            rect,
            "",
            0,
            Some(&photo),
            thumb_pct,
            false,
            priority,
        );
        mark_requested(file_id);
        return Preview::none(download_state(file_id, local_path));
    }

    Preview::none(download_state(file_id, local_path))
}

pub fn pump(ctx: &Context) {
    FRAME.with(|frame| *frame.borrow_mut() += 1);
    let results: Vec<DecodeResult> = DECODE_RX.with(|rx| {
        let borrowed = rx.borrow();
        let Some(rx) = borrowed.as_ref() else {
            return Vec::new();
        };
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    });
    if !results.is_empty() {
        ENTRIES.with(|entries| {
            let mut entries = entries.borrow_mut();
            for result in results {
                DECODING.with(|decoding| {
                    decoding.borrow_mut().remove(&result.key);
                });
                let entry = entries.entry(result.key).or_default();
                if entry.pending.as_deref() != Some(result.source.as_path()) {
                    continue;
                }
                entry.pending = None;
                match result.image {
                    Some(image) => {
                        entry.size = Some((image.width, image.height));
                        entry.rgba = Some(image);
                        entry.source = Some(result.source);
                        entry.failed_at = None;
                        entry.decode_failed = false;
                        entry.texture = None;
                    }
                    None => {
                        entry.rgba = None;
                        entry.size = None;
                        entry.texture = None;
                        entry.source = Some(result.source);
                        entry.decode_failed = true;
                        entry.failed_at = Some(Instant::now());
                    }
                }
            }
        });
        ctx.request_repaint();
    }
}

/// 这一帧能不能同步解码：没有正在后台解码、也没被判过永久失败。
fn sync_decode_ready(key: i64, path: &Path) -> bool {
    ENTRIES.with(|entries| {
        let entries = entries.borrow();
        match entries.get(&key) {
            Some(entry) => {
                entry.pending.is_none()
                    && !(entry.source.as_deref() == Some(path) && entry.decode_failed)
            }
            None => true,
        }
    })
}

/// 在 UI 线程上直接解码一次（只在文件已落盘且体积可控时调用），把结果写进缓存。
///
/// 这是「打开查看器先闪一圈加载」的根治手段：本地已经有完整文件时，异步解码至少
/// 要下一帧才有结果，用户看到的就是一次多余的重加载。返回 false 表示没解码（文件
/// 太大 / 读失败 / 解码失败），调用方继续走后台线程。
fn decode_sync(key: i64, path: &Path) -> bool {
    let allowed = std::fs::metadata(path)
        .map(|meta| meta.len() > 0 && meta.len() <= SYNC_DECODE_MAX_BYTES)
        .unwrap_or(false);
    if !allowed {
        return false;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    let decoded = decode_bytes(&bytes);
    ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let entry = entries.entry(key).or_default();
        match decoded {
            Some(image) => {
                entry.size = Some((image.width, image.height));
                entry.rgba = Some(image);
                entry.source = Some(path.to_path_buf());
                entry.pending = None;
                entry.failed_at = None;
                entry.decode_failed = false;
                entry.texture = None;
                true
            }
            None => {
                entry.rgba = None;
                entry.size = None;
                entry.texture = None;
                entry.source = Some(path.to_path_buf());
                entry.pending = None;
                entry.decode_failed = true;
                entry.failed_at = Some(Instant::now());
                false
            }
        }
    })
}

fn schedule_decode(key: i64, path: &Path) -> LoadState {
    let frame = FRAME.with(|frame| *frame.borrow());
    let should_decode = ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let entry = entries.entry(key).or_default();
        entry.used = frame;
        if (entry.rgba.is_some() || entry.texture.is_some())
            && entry.source.as_deref() == Some(path)
        {
            return false;
        }
        if entry.pending.as_deref() == Some(path) {
            return false;
        }
        if entry.decode_failed && entry.source.as_deref() == Some(path) {
            return false;
        }
        if entry.failed_at.is_some_and(|at| at.elapsed() < READ_RETRY) {
            return false;
        }
        if entry.source.as_deref() != Some(path) {
            entry.rgba = None;
            entry.size = None;
            entry.texture = None;
            entry.source = None;
            entry.pending = None;
            entry.failed_at = None;
            entry.decode_failed = false;
        }
        true
    });
    if !should_decode {
        return ENTRIES.with(|entries| {
            let entries = entries.borrow();
            let entry = entries.get(&key);
            match entry {
                Some(entry) if entry.decode_failed => LoadState::Failed,
                Some(entry) if entry.pending.is_some() => LoadState::Pending,
                _ => LoadState::Pending,
            }
        });
    }
    match std::fs::read(path) {
        Ok(bytes) if !bytes.is_empty() => {
            if queue_decode(key, path.to_path_buf(), bytes) {
                ENTRIES.with(|entries| {
                    entries.borrow_mut().entry(key).or_default().pending = Some(path.to_path_buf());
                });
                LoadState::Pending
            } else {
                LoadState::Pending
            }
        }
        _ => {
            ENTRIES.with(|entries| {
                entries.borrow_mut().entry(key).or_default().failed_at = Some(Instant::now());
            });
            LoadState::Failed
        }
    }
}

/// 铺贴图，并按当前显示矩形裁成圆角。
///
/// 圆角只由显示矩形决定（[rounded_image::paint]）：同一张原始贴图可以在气泡、
/// 宫格、查看器里复用，不会再为不同圆角组合烘出多张贴图。
fn draw_cover(
    ui: &Ui,
    rect: Rect,
    texture: egui::TextureId,
    key: i64,
    fit: Fit,
    radii: CornerRadius,
) {
    let size = ENTRIES.with(|entries| entries.borrow().get(&key).and_then(|entry| entry.size));
    let Some((width, height)) = size else {
        return;
    };
    let uv = cover_uv_fit(width as f32, height as f32, rect, fit);
    crate::ui::components::rounded_image::paint(ui, rect, texture, uv, radii);
}

fn cover_uv_fit(texture_w: f32, texture_h: f32, rect: Rect, fit: Fit) -> Rect {
    if texture_w <= 0.0 || texture_h <= 0.0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    }
    let texture_ratio = texture_w / texture_h;
    let target_ratio = rect.width() / rect.height();
    if texture_ratio > target_ratio {
        let visible = target_ratio / texture_ratio;
        let left = (1.0 - visible) * 0.5;
        Rect::from_min_max(egui::pos2(left, 0.0), egui::pos2(left + visible, 1.0))
    } else {
        let visible = texture_ratio / target_ratio;
        // 竖向裁切（长图预览）：默认居中，CoverTop 贴顶——先把截图抬头露出来。
        let top = match fit {
            Fit::Cover => (1.0 - visible) * 0.5,
            Fit::CoverTop => 0.0,
        };
        Rect::from_min_max(egui::pos2(0.0, top), egui::pos2(1.0, top + visible))
    }
}

fn key_for(file_id: i32, path: &Path) -> i64 {
    if file_id > 0 {
        file_id as i64
    } else {
        path_key(path)
    }
}

fn path_key(path: &Path) -> i64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in path.as_os_str().to_string_lossy().as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    -((hash & 0x7fff_ffff_ffff_ffff).max(1) as i64)
}

fn ensure_worker() {
    DECODE_RX.with(|rx| {
        if rx.borrow().is_some() {
            return;
        }
        let (result_tx, result_rx) = channel::<DecodeResult>();
        let (work_tx, work_rx) = channel::<(i64, PathBuf, Vec<u8>)>();
        DECODE_TX.with(|slot| *slot.borrow_mut() = Some(work_tx));
        let spawned = std::thread::Builder::new()
            .name("message-media-decode".to_owned())
            .spawn(move || {
                while let Ok((key, source, bytes)) = work_rx.recv() {
                    let image = decode_bytes(&bytes);
                    if result_tx.send(DecodeResult { key, source, image }).is_err() {
                        break;
                    }
                }
            });
        if spawned.is_ok() {
            *rx.borrow_mut() = Some(result_rx);
        }
    });
}

fn queue_decode(key: i64, source: PathBuf, bytes: Vec<u8>) -> bool {
    ensure_worker();
    let queued = DECODING.with(|decoding| decoding.borrow_mut().insert(key));
    if !queued {
        return false;
    }
    let sent = DECODE_TX.with(|tx| {
        tx.borrow()
            .as_ref()
            .map(|tx| tx.send((key, source, bytes)).is_ok())
            .unwrap_or(false)
    });
    if !sent {
        DECODING.with(|decoding| {
            decoding.borrow_mut().remove(&key);
        });
    }
    sent
}

fn decode_bytes(bytes: &[u8]) -> Option<DecodedImage> {
    let rgba = crate::ui::components::image_decode::decode_rgba(bytes).ok()?;
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let resized = if width.max(height) > MAX_EDGE {
        let scale = MAX_EDGE as f32 / width.max(height) as f32;
        let new_w = ((width as f32 * scale).round() as u32).max(1);
        let new_h = ((height as f32 * scale).round() as u32).max(1);
        image::imageops::resize(&rgba, new_w, new_h, image::imageops::FilterType::Triangle)
    } else {
        rgba
    };
    Some(DecodedImage {
        width: resized.width() as usize,
        height: resized.height() as usize,
        pixels: resized.into_raw(),
    })
}

fn trim() {
    ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        if entries.len() <= MAX_ENTRIES {
            return;
        }
        let mut keys: Vec<(i64, u64)> = entries
            .iter()
            .map(|(key, entry)| (*key, entry.used))
            .collect();
        keys.sort_by_key(|(_, used)| *used);
        let remove = keys.len().saturating_sub(MAX_ENTRIES);
        for (key, _) in keys.into_iter().take(remove) {
            entries.remove(&key);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_budget_caps_count_and_pixels_per_pass() {
        assert!(claim_upload_budget_for_pass(101, 1_200_000));
        assert!(claim_upload_budget_for_pass(101, 1_200_000));
        assert!(!claim_upload_budget_for_pass(101, 10));
        assert!(claim_upload_budget_for_pass(102, 1_200_000));
    }

    #[test]
    fn upload_budget_always_allows_first_oversized_image() {
        assert!(claim_upload_budget_for_pass(
            201,
            UPLOAD_MAX_PIXELS_PER_FRAME * 2
        ));
        assert!(!claim_upload_budget_for_pass(201, 1));
    }

    #[test]
    fn thumb_radius_uses_largest_corner() {
        let rect = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        let radii = CornerRadius {
            nw: 16,
            ne: 0,
            sw: 4,
            se: 8,
        };
        assert_eq!(thumb_radius_pct(rect, radii), 32);
        assert_eq!(thumb_radius_pct(rect, CornerRadius::ZERO), 0);
    }
}
