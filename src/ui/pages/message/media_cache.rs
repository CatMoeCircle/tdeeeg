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

/// 消息缩略图 / 宫格纹理的长边上限。
const MAX_EDGE: u32 = 1024;
/// 图片查看器独立解码档的长边上限：按原图上传，不再把 1024 档放大到整屏。
/// 桌面取 4096（覆盖 4K 屏与常见手机原图，单张 RGBA 贴图上限约 64MB）；
/// Android 老设备的 GLES 纹理上限可能只有 2048，保守取 2048。
#[cfg(target_os = "android")]
const VIEWER_MAX_EDGE: u32 = 2048;
#[cfg(not(target_os = "android"))]
const VIEWER_MAX_EDGE: u32 = 4096;
const MAX_ENTRIES: usize = 256;
/// 查看器高清贴图单张几十 MB，单独限制最近使用条数（当前页 + 左右邻页 + 1 个余量）。
const MAX_VIEWER_ENTRIES: usize = 4;
const READ_RETRY: Duration = Duration::from_secs(2);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(45);

/// 贴图缓存档位：消息宫格与查看器的解码上限不同，缓存键必须分档，
/// 否则查看器会复用 1024 档，或被缩略图档覆写。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Tier {
    Grid,
    Viewer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct CacheKey {
    id: i64,
    tier: Tier,
}

impl CacheKey {
    fn new(id: i64, tier: Tier) -> Self {
        Self { id, tier }
    }

    fn max_edge(self) -> u32 {
        match self.tier {
            Tier::Grid => MAX_EDGE,
            Tier::Viewer => VIEWER_MAX_EDGE,
        }
    }

    fn texture_name(self) -> String {
        match self.tier {
            Tier::Grid => format!("message-media-{}", self.id),
            Tier::Viewer => format!("message-media-viewer-{}", self.id),
        }
    }
}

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
    key: CacheKey,
    source: PathBuf,
    image: Option<DecodedImage>,
    /// 发起解码时的缓存代际；切账号 reset 后迟到的旧结果直接丢弃。
    generation: u64,
}

struct DecodeWork {
    key: CacheKey,
    source: PathBuf,
    bytes: Vec<u8>,
    max_edge: u32,
    generation: u64,
}

thread_local! {
    static ENTRIES: RefCell<HashMap<CacheKey, Entry>> = RefCell::new(HashMap::new());
    static DECODING: RefCell<HashSet<CacheKey>> = RefCell::new(HashSet::new());
    static DECODE_TX: RefCell<Option<Sender<DecodeWork>>> = RefCell::new(None);
    static DECODE_RX: RefCell<Option<Receiver<DecodeResult>>> = RefCell::new(None);
    /// 上传预算按帧（egui pass）计，不按 `pump()` 调用次数：一屏多个媒体格时
    /// 一帧会调很多次 `pump()`，按调用次数算等于没有预算。
    static UPLOAD_PASS: Cell<u64> = Cell::new(u64::MAX);
    static UPLOAD_USED: Cell<(usize, usize)> = Cell::new((0, 0));
    static FRAME: RefCell<u64> = RefCell::new(0);
    static DOWNLOAD_MARKS: RefCell<HashMap<i32, Instant>> = RefCell::new(HashMap::new());
    /// 缓存代际：切账号 / 清缓存时 +1，用在飞解码的 generation 过滤旧账号的迟到结果。
    static GENERATION: Cell<u64> = Cell::new(1);
}

/// 清空全部消息媒体缓存（切换账号 / 重建 TDLib 客户端时调用）。
///
/// TDLib 的 `file_id` 只是当前客户端会话内的编号，切账号后同一个 id 可能指向另一个
/// 账户的文件；贴图、解码中标记、下载退避时刻与在飞解码结果都必须一起丢掉，
/// 否则新账号会沿用旧账号的图片 / 贴纸 / 视频缩略图（串号 / 旧路径）。
pub fn reset() {
    GENERATION.with(|generation| generation.set(generation.get().wrapping_add(1).max(1)));
    ENTRIES.with(|entries| entries.borrow_mut().clear());
    DECODING.with(|decoding| decoding.borrow_mut().clear());
    DOWNLOAD_MARKS.with(|marks| marks.borrow_mut().clear());
    UPLOAD_PASS.with(|pass| pass.set(u64::MAX));
    UPLOAD_USED.with(|used| used.set((0, 0)));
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
    let mut ids = Vec::new();
    if file_id > 0 {
        ids.push(file_id as i64);
    }
    if let Some(path) = path {
        ids.push(path_key(path));
    }
    let keys: Vec<CacheKey> = ids
        .iter()
        .flat_map(|id| {
            [
                CacheKey::new(*id, Tier::Grid),
                CacheKey::new(*id, Tier::Viewer),
            ]
        })
        .collect();
    ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        for key in &keys {
            entries.remove(key);
        }
    });
    DECODING.with(|decoding| {
        let mut decoding = decoding.borrow_mut();
        for key in &keys {
            decoding.remove(key);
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
/// 与 [paint] 的区别：不画占位、不裁切，按查看器高清档（长边 ≤ VIEWER_MAX_EDGE）解码，由
/// `media_viewer::show_image` 自己按等比 fit 绘制。
///
/// 关键行为：
/// - 全尺寸文件已经落盘：第一帧同步解码并返回，不再闪加载圈；
/// - 全尺寸还没下载：立刻画已经下载好的最大尺寸（不再空转 spinner），同时排全尺寸下载；
/// - 只有真正一张本地文件都没有时才返回 `None` + Pending；
/// - 缓存键按 [Tier::Viewer] 分档：不与消息格子的 1024 档共用贴图，查看器始终按高清档
///   解码，同时受查看器条目上限约束，避免大贴图长期占显存。
pub fn viewer_texture_best(
    ctx: &Context,
    photos: &[&AvatarPhoto],
    fallback_file_id: i32,
    priority: Priority,
) -> ViewerImage {
    viewer_texture_best_for(ctx, photos, fallback_file_id, priority, Tier::Viewer)
}

fn viewer_texture_best_for(
    ctx: &Context,
    photos: &[&AvatarPhoto],
    fallback_file_id: i32,
    priority: Priority,
    tier: Tier,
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
        let key = CacheKey::new(key_for(*file_id, path), tier);
        // 同档已经解码过同一张图：直接复用，不重新读盘。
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
    local_texture(ctx, path, Tier::Viewer)
}

/// 本地预览图（行内小格子等非查看器用途）：与消息宫格同一档解码上限。
pub fn preview_texture_local(ctx: &Context, path: &Path) -> (Option<TextureHandle>, LoadState) {
    local_texture(ctx, path, Tier::Grid)
}

fn local_texture(ctx: &Context, path: &Path, tier: Tier) -> (Option<TextureHandle>, LoadState) {
    pump(ctx);
    trim();
    if !path.is_file() {
        return (None, LoadState::Failed);
    }
    let photo = AvatarPhoto {
        local_path: Some(path.to_path_buf()),
        ..AvatarPhoto::default()
    };
    let image = viewer_texture_best_for(ctx, &[&photo], 0, Priority::Normal, tier);
    (image.texture, image.state)
}

/// 取（必要时按每帧预算上传）一张图的唯一贴图。
///
/// 圆角不再烘进贴图：圆角由 [rounded_image::paint] 按当前显示矩形裁剪。
/// 查看器首帧传 `false` 立即上传，消息流传 `true` 服从每帧张数 / 像素预算；
/// 超预算时下一帧再试。
fn texture_handle(
    ctx: &Context,
    key: CacheKey,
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
    let options = match key.tier {
        Tier::Grid => TextureOptions::LINEAR,
        Tier::Viewer => viewer_texture_options(),
    };
    let texture = ctx.load_texture(
        key.texture_name(),
        ColorImage::from_rgba_unmultiplied([image.width, image.height], &image.pixels),
        options,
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

/// 查看器高清贴图常以整屏缩小绘制，需要 mipmap 才能避免线性采样在高倍缩小时闪烁 / 发虚。
/// egui_glow 在桌面 GL 上走 glGenerateMipmap；Android GLES 设备差异大，保守退回 LINEAR。
fn viewer_texture_options() -> TextureOptions {
    #[cfg(target_os = "android")]
    {
        TextureOptions::LINEAR
    }
    #[cfg(not(target_os = "android"))]
    {
        TextureOptions {
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..TextureOptions::LINEAR
        }
    }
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
            let key = CacheKey::new(key_for(file_id, path), Tier::Grid);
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
            let key = CacheKey::new(key_for(photo.file_id, &path), Tier::Grid);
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
        let generation = GENERATION.with(|cell| cell.get());
        ENTRIES.with(|entries| {
            let mut entries = entries.borrow_mut();
            for result in results {
                if result.generation != generation {
                    continue;
                }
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
fn sync_decode_ready(key: CacheKey, path: &Path) -> bool {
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
fn decode_sync(key: CacheKey, path: &Path) -> bool {
    let allowed = std::fs::metadata(path)
        .map(|meta| meta.len() > 0 && meta.len() <= SYNC_DECODE_MAX_BYTES)
        .unwrap_or(false);
    if !allowed {
        return false;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    let decoded = decode_bytes(&bytes, key.max_edge());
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

fn schedule_decode(key: CacheKey, path: &Path) -> LoadState {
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
            if queue_decode(key, path.to_path_buf(), bytes, key.max_edge()) {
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
    key: CacheKey,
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
        let (work_tx, work_rx) = channel::<DecodeWork>();
        DECODE_TX.with(|slot| *slot.borrow_mut() = Some(work_tx));
        let spawned = std::thread::Builder::new()
            .name("message-media-decode".to_owned())
            .spawn(move || {
                while let Ok(work) = work_rx.recv() {
                    let image = decode_bytes(&work.bytes, work.max_edge);
                    if result_tx
                        .send(DecodeResult {
                            key: work.key,
                            source: work.source,
                            image,
                            generation: work.generation,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
        if spawned.is_ok() {
            *rx.borrow_mut() = Some(result_rx);
        }
    });
}

fn queue_decode(key: CacheKey, source: PathBuf, bytes: Vec<u8>, max_edge: u32) -> bool {
    ensure_worker();
    let queued = DECODING.with(|decoding| decoding.borrow_mut().insert(key));
    if !queued {
        return false;
    }
    let sent = DECODE_TX.with(|tx| {
        tx.borrow()
            .as_ref()
            .map(|tx| {
                tx.send(DecodeWork {
                    key,
                    source,
                    bytes,
                    max_edge,
                    generation: GENERATION.with(|cell| cell.get()),
                })
                .is_ok()
            })
            .unwrap_or(false)
    });
    if !sent {
        DECODING.with(|decoding| {
            decoding.borrow_mut().remove(&key);
        });
    }
    sent
}

fn decode_bytes(bytes: &[u8], max_edge: u32) -> Option<DecodedImage> {
    let rgba = crate::ui::components::image_decode::decode_rgba(bytes).ok()?;
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let resized = if width.max(height) > max_edge {
        let scale = max_edge as f32 / width.max(height) as f32;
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
        let viewer_count = entries
            .keys()
            .filter(|key| key.tier == Tier::Viewer)
            .count();
        if viewer_count > MAX_VIEWER_ENTRIES {
            let mut viewer: Vec<(CacheKey, u64)> = entries
                .iter()
                .filter(|(key, _)| key.tier == Tier::Viewer)
                .map(|(key, entry)| (*key, entry.used))
                .collect();
            viewer.sort_by_key(|(_, used)| *used);
            for (key, _) in viewer.into_iter().take(viewer_count - MAX_VIEWER_ENTRIES) {
                entries.remove(&key);
            }
        }
        if entries.len() <= MAX_ENTRIES {
            return;
        }
        let mut keys: Vec<(CacheKey, u64)> = entries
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
