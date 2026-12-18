//! Shared message-media preview cache.
//!
//! The avatar pipeline remains the single owner of TDLib download scheduling. This
//! module adds aspect-preserving media textures, local-file previews, rounded
//! variants, and a small per-file state machine for retry presentation.
//!
//! The frozen Cargo.toml enables image's PNG/JPEG decoders only. Callers keep
//! GIF/WebP/WebM on thumbnail or placeholder paths instead of reporting a
//! permanent decode error for a format this build cannot decode.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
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

/// 小图同步烘焙上限：≤ 128×128（头像尺寸上限附近）的圆角遮罩只有一万多次 SDF，
/// UI 线程上做完直接出图，比「先画占位、下一帧再换真图」更稳（不会闪一下）。
const SYNC_BAKE_MAX_PIXELS: usize = 128 * 128;
/// 后台同时在跑的烘焙任务上限；排满时调用方继续画占位，下一帧再排。
const MAX_INFLIGHT_BAKES: usize = 8;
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

/// 把屏幕上的目标圆角（pt）按显示矩形的短边换算成贴图四角的百分比档位。
///
/// 贴图烘焙用的圆角是「相对短边的百分比」，而屏幕上的圆角是 pt：两者必须按
/// 当前显示矩形反算，屏幕上的 10pt 内圆角才不会被旧的 5% 粗档压小。
///
/// 逐角独立换算：相册宫格只有外侧四角是圆的，格子之间是方角；媒体格的方角必须保持不透明。
pub fn corner_pcts(rect: Rect, radii: CornerRadius) -> Corners {
    let short = rect.width().min(rect.height()).max(1.0);
    // 向上取整：烘焙半径宁可略大于几何圆角（多出来的那一圈由气泡/相册底色的
    // 角遮罩补掉），不能略小——小一点就会在圆角里侧露出一道占位渐变的月牙。
    let pct = |radius: u8| {
        if radius == 0 {
            0
        } else {
            ((radius as f32 * 200.0 / short).ceil() as u8).clamp(1, 100)
        }
    };
    [pct(radii.nw), pct(radii.ne), pct(radii.sw), pct(radii.se)]
}

/// 四角里最大的百分比：只能吃单值的旧管线（头像缩略图）按它兜底。
fn max_pct(corners: Corners) -> u8 {
    corners.iter().copied().max().unwrap_or(0)
}

/// 四角全方：不做圆角遮罩，直接用原始像素上传。
fn is_square(corners: Corners) -> bool {
    corners.iter().all(|pct| *pct == 0)
}

/// 四个角的圆角档位（NW, NE, SW, SE），相对贴图短边的百分比。
///
/// 媒体格的圆角是逐角决定的（宫格内部方角、气泡内侧四角圆），所以贴图必须能
/// **逐角**烘焙：整图统一圆角会把本该是图像的方角也抠成透明，透出下面的占位渐变。
pub type Corners = [u8; 4];

#[derive(Default)]
struct Entry {
    textures: HashMap<Corners, TextureHandle>,
    rgba: Option<DecodedImage>,
    source: Option<PathBuf>,
    pending: Option<PathBuf>,
    failed_at: Option<Instant>,
    decode_failed: bool,
    /// 已经排进后台烘焙、还没回结果的圆角档位（同一档位只投递一次）。
    baking: HashSet<Corners>,
    /// 解码代次：像素一换就 +1，用来丢掉旧像素的在途烘焙结果。
    generation: u64,
    used: u64,
}

struct DecodedImage {
    width: usize,
    height: usize,
    /// RGBA 像素。`Arc` 共享：后台烘焙线程要拿同一份快照，UI 线程不能为每张图
    /// 再整块拷一次（1024×768 一张就是 3 MB）。
    pixels: Arc<Vec<u8>>,
}

struct DecodeResult {
    key: i64,
    source: PathBuf,
    image: Option<DecodedImage>,
}

/// 投递给烘焙线程的任务：整图圆角遮罩不能在 UI 线程上跑。
struct BakeJob {
    key: i64,
    corners: Corners,
    source: PathBuf,
    generation: u64,
    width: usize,
    height: usize,
    /// 已解码的 RGBA 快照（与 `Entry::rgba` 共享同一块内存，不做像素拷贝）。
    pixels: Arc<Vec<u8>>,
}

/// 烘焙线程的产出：已经预乘 alpha 的 RGBA，UI 线程只负责 `load_texture` 上传。
struct BakeResult {
    key: i64,
    corners: Corners,
    source: PathBuf,
    generation: u64,
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

thread_local! {
    static ENTRIES: RefCell<HashMap<i64, Entry>> = RefCell::new(HashMap::new());
    static DECODING: RefCell<HashSet<i64>> = RefCell::new(HashSet::new());
    static DECODE_TX: RefCell<Option<Sender<(i64, PathBuf, Vec<u8>)>>> = RefCell::new(None);
    static DECODE_RX: RefCell<Option<Receiver<DecodeResult>>> = RefCell::new(None);
    static BAKE_TX: RefCell<Option<Sender<BakeJob>>> = RefCell::new(None);
    static BAKE_RX: RefCell<Option<Receiver<BakeResult>>> = RefCell::new(None);
    static BAKE_PENDING: RefCell<VecDeque<BakeResult>> = RefCell::new(VecDeque::new());
    static BAKE_INFLIGHT: Cell<usize> = Cell::new(0);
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
        if let Some(texture) = texture_handle(ctx, key, path, [0; 4]) {
            return ViewerImage {
                texture: Some(texture),
                state: LoadState::Ready,
                preferred_ready: index == 0,
            };
        }
        // 本地文件已就绪却还没解码：第一帧同步解码，保证打开即出图。
        if sync_decode_ready(key, path) && decode_sync(key, path) {
            if let Some(texture) = texture_handle(ctx, key, path, [0; 4]) {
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

fn texture_handle(ctx: &Context, key: i64, path: &Path, corners: Corners) -> Option<TextureHandle> {
    texture(ctx, key, path, corners)?;
    // 媒体格需要按显示矩形反算圆角百分比，5% 粗档会把同心圆角算得过小；
    // 这里按 1% 粒度缓存，牺牲少量纹理档位换取几何准确。
    ENTRIES.with(|entries| {
        entries
            .borrow()
            .get(&key)
            .and_then(|entry| entry.textures.get(&corners))
            .cloned()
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
    // 贴图按四角分别烘焙：媒体可能有方角，方角必须保住像素。
    let corners = corner_pcts(rect, radii);
    // 头像缩略图管线只能吃单值百分比，按最大的角兜底。
    let thumb_pct = max_pct(corners);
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
            if let Some(texture) = texture(ui.ctx(), key, path, corners) {
                draw_cover(ui, rect, texture, key, fit, radii);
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
            if let Some(texture) = texture(ui.ctx(), key, &path, corners) {
                draw_cover(ui, rect, texture, key, fit, radii);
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
                        entry.rgba = Some(image);
                        entry.source = Some(result.source);
                        entry.failed_at = None;
                        entry.decode_failed = false;
                        // 像素换了：旧贴图和还在路上的圆角烘焙结果一起作废（代次 +1，
                        // 结果回来时校验不过就丢，绝不会把旧像素贴到新图上）。
                        entry.textures.clear();
                        entry.baking.clear();
                        entry.generation += 1;
                    }
                    None => {
                        entry.source = Some(result.source);
                        entry.decode_failed = true;
                        entry.failed_at = Some(Instant::now());
                        entry.baking.clear();
                        entry.generation += 1;
                    }
                }
            }
        });
        ctx.request_repaint();
    }
    // 圆角烘焙的结果先全部收下（后台线程不受帧约束），再按「每帧上传预算」逐张
    // 上传——上传本身是 GPU 侧拷贝，一屏四五张 1024×768 一起传同样会拉长这一帧。
    let received = collect_bake_results();
    let uploaded = upload_pending_bakes(ctx);
    let waiting = BAKE_PENDING.with(|pending| !pending.borrow().is_empty());
    if received || uploaded || waiting {
        // 预算用尽 / 还有排队的结果：继续要帧，否则剩下的会一直卡在队列里。
        ctx.request_repaint();
    }
}

/// 后台烘焙线程：与解码线程同一套模型（每线程一对 channel，UI 线程只收发）。
///
/// 线程随 UI 线程的 thread-local 存活：`BAKE_TX` 被 drop 后 `recv()` 出错，线程退出，
/// 不需要额外清理逻辑。
fn ensure_bake_worker() {
    BAKE_RX.with(|rx| {
        if rx.borrow().is_some() {
            return;
        }
        let (result_tx, result_rx) = channel::<BakeResult>();
        let (work_tx, work_rx) = channel::<BakeJob>();
        BAKE_TX.with(|slot| *slot.borrow_mut() = Some(work_tx));
        let spawned = std::thread::Builder::new()
            .name("message-media-bake".to_string())
            .spawn(move || {
                while let Ok(job) = work_rx.recv() {
                    let pixels = rounded_mask_pixels(
                        job.width,
                        job.height,
                        job.corners,
                        job.pixels.as_slice(),
                    );
                    let result = BakeResult {
                        key: job.key,
                        corners: job.corners,
                        source: job.source,
                        generation: job.generation,
                        width: job.width,
                        height: job.height,
                        pixels,
                    };
                    if result_tx.send(result).is_err() {
                        break;
                    }
                }
            });
        if spawned.is_ok() {
            *rx.borrow_mut() = Some(result_rx);
        }
    });
}

fn bake_inflight() -> usize {
    BAKE_INFLIGHT.with(|inflight| inflight.get())
}

/// 把一张大图的圆角遮罩排给烘焙线程。
///
/// 同一 `(key, 圆角档位)` 只投递一次（`Entry::baking` 去重），投递成功后本帧直接返回，
/// UI 线程继续画占位，不在这里做任何逐像素运算。
fn queue_bake(
    key: i64,
    corners: Corners,
    source: &Path,
    generation: u64,
    pixels: Arc<Vec<u8>>,
    width: usize,
    height: usize,
) -> bool {
    if bake_inflight() >= MAX_INFLIGHT_BAKES {
        return false;
    }
    ensure_bake_worker();
    let accepted = ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let entry = entries.entry(key).or_default();
        entry.generation == generation && entry.baking.insert(corners)
    });
    if !accepted {
        return false;
    }
    let job = BakeJob {
        key,
        corners,
        source: source.to_path_buf(),
        generation,
        width,
        height,
        pixels,
    };
    let sent = BAKE_TX.with(|tx| {
        tx.borrow()
            .as_ref()
            .map(|tx| tx.send(job).is_ok())
            .unwrap_or(false)
    });
    if !sent {
        ENTRIES.with(|entries| {
            entries
                .borrow_mut()
                .entry(key)
                .or_default()
                .baking
                .remove(&corners);
        });
        return false;
    }
    BAKE_INFLIGHT.with(|inflight| inflight.set(inflight.get() + 1));
    true
}

/// 收下后台已完成的烘焙结果（只收不上传，上传预算由 [upload_pending_bakes] 管）。
fn collect_bake_results() -> bool {
    let results: Vec<BakeResult> = BAKE_RX.with(|rx| {
        let borrowed = rx.borrow();
        let Some(rx) = borrowed.as_ref() else {
            return Vec::new();
        };
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    });
    if results.is_empty() {
        return false;
    }
    let count = results.len();
    BAKE_INFLIGHT.with(|inflight| inflight.set(inflight.get().saturating_sub(count)));
    BAKE_PENDING.with(|pending| pending.borrow_mut().extend(results));
    true
}

/// 按每帧预算上传烘焙结果；超预算的留在 [BAKE_PENDING]，下一帧继续（不丢结果）。
///
/// 预算是**按帧**算的（`cumulative_pass_nr`），不是按 [pump] 调用次数：一个相册页
/// 一帧会调很多次 `paint` → `pump`，按调用次数算等于没有预算。
fn upload_pending_bakes(ctx: &Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    let (mut uploaded, mut pixels) = UPLOAD_USED.with(|used| {
        UPLOAD_PASS.with(|last| {
            if last.get() == pass {
                used.get()
            } else {
                last.set(pass);
                used.set((0, 0));
                (0, 0)
            }
        })
    });
    let start = uploaded;
    while uploaded < UPLOAD_MAX_PER_FRAME {
        let next = BAKE_PENDING.with(|pending| pending.borrow_mut().pop_front());
        let Some(result) = next else {
            break;
        };
        let size = result.width * result.height;
        // 第一张永远放行：再大的图也不能把队列永久堵死。
        if uploaded > start && pixels + size > UPLOAD_MAX_PIXELS_PER_FRAME {
            BAKE_PENDING.with(|pending| pending.borrow_mut().push_front(result));
            break;
        }
        pixels += size;
        uploaded += 1;
        merge_bake_result(ctx, result);
    }
    UPLOAD_USED.with(|used| used.set((uploaded, pixels)));
    uploaded > start
}

/// 把一张烘焙好的贴图交给 egui，并校验它仍然属于当前像素。
///
/// 三道校验：条目还在（没被 [trim] 淘汰）、代次没变（没重新解码）、来源路径一致
/// （`invalidate` / 换图后不会把 A 的像素贴到 B 上）。
fn merge_bake_result(ctx: &Context, result: BakeResult) -> bool {
    ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let Some(entry) = entries.get_mut(&result.key) else {
            return false;
        };
        if entry.generation != result.generation
            || entry.source.as_deref() != Some(result.source.as_path())
            || entry.rgba.is_none()
        {
            return false;
        }
        entry.baking.remove(&result.corners);
        let texture = ctx.load_texture(
            texture_name(result.key, result.corners),
            ColorImage::from_rgba_premultiplied(
                [result.width, result.height],
                result.pixels.as_slice(),
            ),
            TextureOptions::LINEAR,
        );
        entry.textures.insert(result.corners, texture);
        true
    })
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
                entry.rgba = Some(image);
                entry.source = Some(path.to_path_buf());
                entry.pending = None;
                entry.failed_at = None;
                entry.decode_failed = false;
                entry.textures.clear();
                entry.baking.clear();
                entry.generation += 1;
                true
            }
            None => {
                entry.rgba = None;
                entry.source = Some(path.to_path_buf());
                entry.pending = None;
                entry.decode_failed = true;
                entry.failed_at = Some(Instant::now());
                entry.textures.clear();
                entry.baking.clear();
                entry.generation += 1;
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
        if entry.rgba.is_some() && entry.source.as_deref() == Some(path) {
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
            entry.source = None;
            entry.pending = None;
            entry.failed_at = None;
            entry.decode_failed = false;
            entry.textures.clear();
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

/// 一次 [texture] 的处置结果。
enum TexturePlan {
    /// 这一帧就能画：四角全方（查看器）和小图都是同步烘焙出来的。
    Ready(egui::TextureId),
    /// 还没解码好 / 解码失败：使用静态占位。
    Missing,
    /// 已排进后台烘焙（或排队已满）：这一帧画占位，结果回来后下一帧换上。
    Baking,
    /// 需要把像素快照交给烘焙线程。
    Queue {
        pixels: Arc<Vec<u8>>,
        width: usize,
        height: usize,
        generation: u64,
    },
}

/// 取某个圆角档位组合的贴图。
///
/// 大图的整图圆角遮罩**不再在 UI 线程上跑**：排进烘焙线程后本帧返回 `None`，调用方
/// 继续画现有占位（低清缩略图 / 骨架），[pump] 收回结果再上传。四角全方（查看器专用）
/// 和小图（[SYNC_BAKE_MAX_PIXELS] 以内）仍然同步，保证「打开即出图」不闪占位。
fn texture(ctx: &Context, key: i64, path: &Path, corners: Corners) -> Option<egui::TextureId> {
    let frame = FRAME.with(|frame| *frame.borrow());
    let plan = ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let entry = entries.entry(key).or_default();
        entry.used = frame;
        if entry.source.as_deref() != Some(path) || entry.decode_failed {
            return TexturePlan::Missing;
        }
        if let Some(texture) = entry.textures.get(&corners) {
            return TexturePlan::Ready(texture.id());
        }
        let Some(image) = entry.rgba.take() else {
            return TexturePlan::Missing;
        };
        let plan = if is_square(corners) || image.width * image.height <= SYNC_BAKE_MAX_PIXELS {
            let texture = bake(ctx, key, corners, &image);
            let id = texture.id();
            entry.textures.insert(corners, texture);
            TexturePlan::Ready(id)
        } else if entry.baking.contains(&corners) || bake_inflight() >= MAX_INFLIGHT_BAKES {
            TexturePlan::Baking
        } else {
            TexturePlan::Queue {
                pixels: Arc::clone(&image.pixels),
                width: image.width,
                height: image.height,
                generation: entry.generation,
            }
        };
        // `rgba` 是这块像素的唯一样本：同步烘焙时临时取出来，结束必须放回去。
        entry.rgba = Some(image);
        plan
    });
    match plan {
        TexturePlan::Ready(id) => Some(id),
        TexturePlan::Missing => None,
        TexturePlan::Baking => {
            // 等后台结果 / 等排队位置：下一帧再看一眼，别等用户再操作才换图。
            ctx.request_repaint();
            None
        }
        TexturePlan::Queue {
            pixels,
            width,
            height,
            generation,
        } => {
            queue_bake(key, corners, path, generation, pixels, width, height);
            ctx.request_repaint();
            None
        }
    }
}

/// 铺贴图，并按当前显示矩形裁成圆角。
///
/// 圆角由几何决定（[rounded_image::paint]），不吃贴图里烘焙好的 alpha 圆角：
/// cover 裁切会把贴图角落的圆弧切掉，只剩方角，圆角外侧就会漏出图像像素。
fn draw_cover(
    ui: &Ui,
    rect: Rect,
    texture: egui::TextureId,
    key: i64,
    fit: Fit,
    radii: CornerRadius,
) {
    let size = ENTRIES.with(|entries| {
        let entries = entries.borrow();
        let entry = entries.get(&key)?;
        let image = entry.rgba.as_ref()?;
        Some((image.width as f32, image.height as f32))
    });
    let Some((width, height)) = size else {
        return;
    };
    let uv = cover_uv_fit(width, height, rect, fit);
    crate::ui::components::rounded_image::paint(ui, rect, texture, uv, radii);
}

/// 圆角矩形覆盖率（0..=255，1px 抗锯齿），按 IQ 的 box SDF 计算。
///
/// `radius = 0` 时就是普通矩形：内部必须是不透明（旧公式漏了
/// `min(max(qx,qy),0)` 项，radius 很小时内部覆盖率只有 0.5，整张图发灰）。
fn rounded_coverage(px: f32, py: f32, half_w: f32, half_h: f32, radius: f32) -> u8 {
    let qx = px.abs() - (half_w - radius);
    let qy = py.abs() - (half_h - radius);
    let d = (qx.max(0.0) * qx.max(0.0) + qy.max(0.0) * qy.max(0.0)).sqrt() + qx.max(qy).min(0.0)
        - radius;
    (((0.5 - d).clamp(0.0, 1.0)) * 255.0).round() as u8
}

/// 整图圆角遮罩的逐像素结果（**预乘 alpha** 的 RGBA 字节）。
///
/// 纯 CPU、不碰 egui：[bake] 只在 UI 线程上用它在小图上直接出贴图，大图交给后台
/// 烘焙线程——逐像素 SDF 在 1024×768 上是七十多万次计算，放在 UI 线程就是掉帧尖峰。
/// 四角各自取自己的半径（宫格内部是方角）；`pixels` 必须是
/// `width * height * 4` 的 RGBA。
fn rounded_mask_pixels(width: usize, height: usize, corners: Corners, pixels: &[u8]) -> Vec<u8> {
    let width_f = width as f32;
    let height_f = height as f32;
    let half = width_f.min(height_f) * 0.5;
    let radii = corners.map(|pct| half * (pct.min(100) as f32 / 100.0));
    let mut out = Vec::with_capacity(pixels.len());
    for y in 0..height {
        let py = (y as f32 + 0.5) - height_f * 0.5;
        for x in 0..width {
            let px = (x as f32 + 0.5) - width_f * 0.5;
            let radius = corner_radius(px, py, &radii);
            let alpha = rounded_coverage(px, py, width_f * 0.5, height_f * 0.5, radius) as u32;
            let src = (y * width + x) * 4;
            let r = pixels[src] as u32;
            let g = pixels[src + 1] as u32;
            let b = pixels[src + 2] as u32;
            let a = pixels[src + 3] as u32;
            out.push(((r * alpha) / 255) as u8);
            out.push(((g * alpha) / 255) as u8);
            out.push(((b * alpha) / 255) as u8);
            out.push(((a * alpha) / 255) as u8);
        }
    }
    out
}

/// 贴图名带上四角档位：同一张图在气泡（上圆下方）与宫格（四角圆）里是两张贴图。
fn texture_name(key: i64, corners: Corners) -> String {
    format!(
        "message-media-{key}-{}-{}-{}-{}",
        corners[0], corners[1], corners[2], corners[3]
    )
}

/// 像素所在象限对应角的半径（NW / NE / SW / SE）。
fn corner_radius(px: f32, py: f32, radii: &[f32; 4]) -> f32 {
    match (px >= 0.0, py >= 0.0) {
        (false, false) => radii[0],
        (true, false) => radii[1],
        (false, true) => radii[2],
        (true, true) => radii[3],
    }
}

fn bake(ctx: &Context, key: i64, corners: Corners, image: &DecodedImage) -> TextureHandle {
    // 而旧公式在 radius=0 时把内部像素算成 0.5 覆盖率，整张图半透明——压在深色
    // 遮罩上就是用户看到的「打开图片发灰」。顺带省掉整张图的逐像素运算。
    if is_square(corners) {
        return ctx.load_texture(
            texture_name(key, corners),
            ColorImage::from_rgba_unmultiplied(
                [image.width, image.height],
                image.pixels.as_slice(),
            ),
            TextureOptions::LINEAR,
        );
    }
    let out = rounded_mask_pixels(image.width, image.height, corners, image.pixels.as_slice());
    ctx.load_texture(
        texture_name(key, corners),
        ColorImage::from_rgba_premultiplied([image.width, image.height], &out),
        TextureOptions::LINEAR,
    )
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
    let image = image::load_from_memory(bytes).ok()?;
    let rgba = image.to_rgba8();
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
        pixels: Arc::new(resized.into_raw()),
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
    fn write_test_png(name: &str, width: u32, height: u32) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("tdeeeg-viewer-{name}-{}.png", std::process::id()));
        let rgba = image::RgbaImage::from_fn(width, height, |x, y| {
            if (x + y) % 2 == 0 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        });
        image::DynamicImage::ImageRgba8(rgba)
            .save(&path)
            .expect("write png");
        path
    }

    /// 本地文件已经下载完成：第一帧就必须出图，不能再走「异步解码 → 先闪加载圈」。
    #[test]
    fn viewer_texture_decodes_local_image_on_first_frame() {
        let path = write_test_png("first-frame", 8, 4);
        let photo = AvatarPhoto {
            local_path: Some(path.clone()),
            ..AvatarPhoto::default()
        };
        let ctx = egui::Context::default();
        let image = viewer_texture_best(&ctx, &[&photo], 0, Priority::Normal);
        let _ = std::fs::remove_file(&path);
        let texture = image.texture.expect("本地图片应在第一帧同步解码并返回纹理");
        assert_eq!(texture.resolution(), [8, 4]);
        assert!(image.preferred_ready);
    }

    /// 同一张图第二次打开查看器：直接复用已解码的贴图，不再读盘/解码。
    #[test]
    fn viewer_texture_reuses_cached_texture() {
        let path = write_test_png("reuse", 8, 4);
        let photo = AvatarPhoto {
            local_path: Some(path.clone()),
            ..AvatarPhoto::default()
        };
        let ctx = egui::Context::default();
        assert!(viewer_texture_best(&ctx, &[&photo], 0, Priority::Normal)
            .texture
            .is_some());
        // 第一次已经把 RGBA 和贴图都缓存下来：把同一路径换成另一尺寸的图，
        // 第二次仍应返回初次解码的 8x4 贴图（说明没有重新读盘/解码）。
        let _ = std::fs::remove_file(&path);
        let wider = write_test_png("reuse", 16, 8);
        let second = viewer_texture_best(&ctx, &[&photo], 0, Priority::Normal);
        let _ = std::fs::remove_file(&wider);
        let texture = second.texture.expect("第二次打开应复用缓存贴图");
        assert_eq!(texture.resolution(), [8, 4]);
        assert!(second.preferred_ready);
    }

    /// 全尺寸还没下载时先用已经下载好的最大尺寸顶上，不能只画 spinner。
    #[test]
    fn viewer_texture_falls_back_to_ready_size() {
        let path = write_test_png("fallback", 8, 4);
        let preferred = AvatarPhoto {
            file_id: 7001,
            ..AvatarPhoto::default()
        };
        let fallback = AvatarPhoto {
            file_id: 7002,
            local_path: Some(path.clone()),
            ..AvatarPhoto::default()
        };
        let ctx = egui::Context::default();
        let image = viewer_texture_best(&ctx, &[&preferred, &fallback], 0, Priority::Normal);
        let _ = std::fs::remove_file(&path);
        let texture = image.texture.expect("应立刻画已下载的备用尺寸");
        assert_eq!(texture.resolution(), [8, 4]);
        assert!(!image.preferred_ready);
        assert_eq!(image.state, LoadState::Ready);
    }

    #[test]
    fn rounded_coverage_is_opaque_inside_and_clear_outside() {
        assert_eq!(rounded_coverage(0.0, 0.0, 50.0, 50.0, 0.0), 255);
        assert_eq!(rounded_coverage(49.0, 49.0, 50.0, 50.0, 0.0), 255);
        assert_eq!(rounded_coverage(51.0, 0.0, 50.0, 50.0, 0.0), 0);
        assert_eq!(rounded_coverage(0.0, 0.0, 50.0, 50.0, 50.0), 255);
        assert_eq!(rounded_coverage(49.0, 49.0, 50.0, 50.0, 50.0), 0);
        assert!((rounded_coverage(50.0, 0.0, 50.0, 50.0, 50.0) as i32 - 128).abs() <= 2);
    }

    #[test]
    fn cover_uv_crops_without_stretching() {
        let square = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        let wide = cover_uv_fit(400.0, 200.0, square, Fit::Cover);
        assert!((wide.width() - 0.5).abs() < 1e-4);
        assert_eq!(wide.height(), 1.0);
        let tall = cover_uv_fit(200.0, 400.0, square, Fit::Cover);
        assert_eq!(tall.width(), 1.0);
        assert!((tall.height() - 0.5).abs() < 1e-4);
    }

    /// 长截图预览按顶部对齐裁切：竖向只取上段，横向仍然居中（不是裁剪宽度）。
    #[test]
    fn cover_top_crops_from_the_top_only() {
        let rect = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(240.0, 320.0));
        // 1:4 的竖长图（长截图）：可见高度 = 320 / (240 * 4) = 1/3。
        let top = cover_uv_fit(240.0, 960.0, rect, Fit::CoverTop);
        assert_eq!(top.min.x, 0.0);
        assert_eq!(top.max.x, 1.0, "竖向裁切不该动横向 UV");
        assert_eq!(top.min.y, 0.0, "长图要从顶部开始露");
        assert!((top.height() - 1.0 / 3.0).abs() < 1e-4, "{top:?}");
        // 居中裁切作对照：上下各裁 1/3。
        let center = cover_uv_fit(240.0, 960.0, rect, Fit::Cover);
        assert!((center.min.y - 1.0 / 3.0).abs() < 1e-4, "{center:?}");
        // 横图本来就够宽，CoverTop 与 Cover 完全一致（不能把横图挤变形）。
        let wide = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
        assert_eq!(
            cover_uv_fit(800.0, 200.0, wide, Fit::CoverTop),
            cover_uv_fit(800.0, 200.0, wide, Fit::Cover),
        );
    }

    #[test]
    fn path_keys_are_stable_and_nonzero() {
        let path = Path::new("C:/td/media/example.png");
        assert_eq!(path_key(path), path_key(path));
        assert_ne!(path_key(path), 0);
        assert_ne!(path_key(path), path_key(Path::new("C:/td/media/other.png")));
    }

    #[test]
    fn decode_preserves_aspect_ratio() {
        let rgba = image::RgbaImage::from_fn(4, 2, |x, y| {
            if (x + y) % 2 == 0 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 128])
            }
        });
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let decoded = decode_bytes(&png).expect("PNG should decode");
        assert_eq!((decoded.width, decoded.height), (4, 2));
        assert_eq!(decoded.pixels.len(), 4 * 2 * 4);
    }

    #[test]
    fn download_state_marks_pending_timeout_and_local_ready() {
        let file_id = 9_876_540;
        DOWNLOAD_MARKS.with(|marks| marks.borrow_mut().remove(&file_id));
        assert_eq!(download_state(file_id, None), LoadState::Idle);
        mark_requested(file_id);
        assert_eq!(download_state(file_id, None), LoadState::Pending);
        DOWNLOAD_MARKS.with(|marks| {
            marks.borrow_mut().insert(
                file_id,
                Instant::now() - DOWNLOAD_TIMEOUT - Duration::from_secs(1),
            );
        });
        assert_eq!(download_state(file_id, None), LoadState::Failed);
        let path =
            std::env::temp_dir().join(format!("tdeeeg-media-state-{}.png", std::process::id()));
        std::fs::write(&path, b"not decoded in this test").unwrap();
        assert_eq!(download_state(file_id, Some(&path)), LoadState::Ready);
        let _ = std::fs::remove_file(path);
    }

    // ---- 圆角烘焙移出 UI 线程：遮罩公式 / 去重 / 每帧上传预算 / 小图快路径 ----

    /// 逐像素烘焙的基准实现，作为圆角遮罩的金标准。
    ///
    /// 抽出来的 [rounded_mask_pixels] 必须和它逐字节一致——圆角是既成视觉常量，
    /// 任何「顺手优化」都不许改像素。
    fn reference_rounded_mask(width: usize, height: usize, bucket: u8, pixels: &[u8]) -> Vec<u8> {
        let width = width as f32;
        let height = height as f32;
        let half = width.min(height) * 0.5;
        let radius = half * (bucket.min(100) as f32 / 100.0);
        let columns = width as usize;
        let rows = height as usize;
        let mut out = Vec::with_capacity(pixels.len());
        for y in 0..rows {
            let py = (y as f32 + 0.5) - height * 0.5;
            for x in 0..columns {
                let px = (x as f32 + 0.5) - width * 0.5;
                let alpha = rounded_coverage(px, py, width * 0.5, height * 0.5, radius) as u32;
                let src = (y * columns + x) * 4;
                let r = pixels[src] as u32;
                let g = pixels[src + 1] as u32;
                let b = pixels[src + 2] as u32;
                let a = pixels[src + 3] as u32;
                out.push(((r * alpha) / 255) as u8);
                out.push(((g * alpha) / 255) as u8);
                out.push(((b * alpha) / 255) as u8);
                out.push(((a * alpha) / 255) as u8);
            }
        }
        out
    }

    fn test_image(width: usize, height: usize) -> DecodedImage {
        let mut pixels = vec![0u8; width * height * 4];
        for (index, pixel) in pixels.chunks_mut(4).enumerate() {
            pixel[0] = (index % 251) as u8;
            pixel[1] = ((index / 7) % 251) as u8;
            pixel[2] = 128;
            pixel[3] = 255;
        }
        DecodedImage {
            width,
            height,
            pixels: Arc::new(pixels),
        }
    }

    /// 直接塞一条「已解码」的缓存条目（不走真实图片文件），返回它的解码代次。
    fn seed_decoded_entry(key: i64, path: &Path, image: DecodedImage) -> u64 {
        ENTRIES.with(|entries| {
            let mut entries = entries.borrow_mut();
            let entry = entries.entry(key).or_default();
            entry.rgba = Some(image);
            entry.source = Some(path.to_path_buf());
            entry.decode_failed = false;
            entry.generation += 1;
            entry.generation
        })
    }

    fn has_texture(key: i64, bucket: u8) -> bool {
        ENTRIES.with(|entries| {
            entries
                .borrow()
                .get(&key)
                .is_some_and(|entry| entry.textures.contains_key(&[bucket; 4]))
        })
    }

    fn pending_bakes() -> usize {
        BAKE_PENDING.with(|pending| pending.borrow().len())
    }

    fn push_bake_result(
        key: i64,
        bucket: u8,
        path: &Path,
        generation: u64,
        width: usize,
        height: usize,
    ) {
        BAKE_PENDING.with(|pending| {
            pending.borrow_mut().push_back(BakeResult {
                key,
                corners: [bucket; 4],
                source: path.to_path_buf(),
                generation,
                width,
                height,
                pixels: vec![0xff; width * height * 4],
            });
        });
    }

    /// 模拟「下一帧」：真实运行时由 `cumulative_pass_nr` 区分帧，单测里的
    /// `egui::Context` 没跑过 `run_ui`，pass 恒为 0。
    fn next_upload_frame() {
        UPLOAD_PASS.with(|last| last.set(u64::MAX));
    }

    /// 四角相同时圆角遮罩与改动前逐像素一致：0 = 原像素，100 = 角透明、中心不透明。
    #[test]
    fn rounded_mask_matches_previous_pixel_loop() {
        let (width, height) = (24usize, 16usize);
        let pixels: Vec<u8> = (0..width * height * 4).map(|i| (i % 253) as u8).collect();
        for bucket in [0u8, 37, 100] {
            assert_eq!(
                rounded_mask_pixels(width, height, [bucket; 4], &pixels),
                reference_rounded_mask(width, height, bucket, &pixels),
                "bucket={bucket} 必须与旧逐像素循环完全一致"
            );
        }
        // 四角全方（查看器用）：没有遮罩，字节原样保留。
        assert_eq!(rounded_mask_pixels(width, height, [0; 4], &pixels), pixels);
        // bucket=100：左上角完全透明、正中心完全不透明。源像素 alpha 取 255，
        // 输出的 alpha 通道就等于遮罩覆盖度本身。
        let opaque: Vec<u8> = (0..width * height * 4)
            .map(|i| if i % 4 == 3 { 255 } else { (i % 253) as u8 })
            .collect();
        let full = rounded_mask_pixels(width, height, [100; 4], &opaque);
        assert_eq!(full[3], 0, "圆角档的角落必须透明");
        let center = ((height / 2) * width + width / 2) * 4;
        assert_eq!(full[center + 3], 255, "正中心必须不透明");
    }

    /// 同一 (key, 圆角档位) 重复请求只投递一次；另一组圆角是另一份任务。
    #[test]
    fn bake_requests_are_deduplicated_per_bucket() {
        let ctx = egui::Context::default();
        let path = Path::new("C:/td/media/dedup.png");
        let key = 8_801_001;
        seed_decoded_entry(key, path, test_image(256, 256));
        // 256×256 远超小图阈值：不会同步烘焙，返回 None 让调用方画占位。
        assert_eq!(texture(&ctx, key, path, [42; 4]), None);
        assert_eq!(texture(&ctx, key, path, [42; 4]), None);
        assert_eq!(bake_inflight(), 1, "同一 (key, 圆角档位) 只能投递一次");
        assert!(has_texture(key, 42) == false);
        assert!(ENTRIES.with(|entries| entries
            .borrow()
            .get(&key)
            .is_some_and(|entry| entry.baking.contains(&[42; 4]))));
        // 换一档（窗口 / 分栏宽度变化）是另一份任务。
        assert_eq!(texture(&ctx, key, path, [43; 4]), None);
        assert_eq!(bake_inflight(), 2);
    }

    /// 小图（≤128×128）与四角全方仍然同步烘焙：这一帧就拿到贴图，不排队。
    #[test]
    fn small_images_bake_synchronously() {
        let ctx = egui::Context::default();
        let path = Path::new("C:/td/media/thumb.png");
        let key = 8_804_001;
        seed_decoded_entry(key, path, test_image(64, 64));
        assert!(
            texture(&ctx, key, path, [50; 4]).is_some(),
            "小图必须同步出贴图"
        );
        assert_eq!(bake_inflight(), 0);
        assert!(has_texture(key, 50));
        // 大图的方形档（图片查看器）同样同步：不做遮罩，只是 load_texture。
        let viewer = 8_804_002;
        let viewer_path = Path::new("C:/td/media/viewer.png");
        seed_decoded_entry(viewer, viewer_path, test_image(300, 200));
        assert!(
            texture(&ctx, viewer, viewer_path, [0; 4]).is_some(),
            "四角全方必须同步出贴图"
        );
        assert_eq!(bake_inflight(), 0);
    }

    /// 每帧上传预算：一次 pump 最多传预算张数，同帧重复 pump 不重复吃预算，
    /// 剩余结果在后续帧补齐（不丢结果）。
    #[test]
    fn upload_budget_spreads_results_across_frames() {
        let ctx = egui::Context::default();
        let path = Path::new("C:/td/media/budget.png");
        for index in 0..5i64 {
            let key = 8_802_000 + index;
            let generation = seed_decoded_entry(key, path, test_image(32, 32));
            push_bake_result(key, 30, path, generation, 256, 256);
        }
        assert_eq!(pending_bakes(), 5);
        let textured = || (0..5i64).filter(|i| has_texture(8_802_000 + i, 30)).count();
        pump(&ctx);
        assert_eq!(textured(), UPLOAD_MAX_PER_FRAME, "一帧最多上传预算张数");
        // 同一帧里一屏多个媒体格会多次调用 pump()：预算按帧算，不能重复吃。
        pump(&ctx);
        assert_eq!(
            textured(),
            UPLOAD_MAX_PER_FRAME,
            "同帧多次 pump 不重复吃预算"
        );
        next_upload_frame();
        pump(&ctx);
        assert_eq!(textured(), UPLOAD_MAX_PER_FRAME * 2);
        assert_eq!(pending_bakes(), 5 - UPLOAD_MAX_PER_FRAME * 2);
        next_upload_frame();
        pump(&ctx);
        assert_eq!(textured(), 5, "预算用尽的结果要在后续帧补齐，不能丢");
        assert_eq!(pending_bakes(), 0);
    }

    /// 像素预算：两张 1600×1000 加起来超 2.5M，一帧只传第一张。
    #[test]
    fn upload_budget_caps_pixels_per_frame() {
        let ctx = egui::Context::default();
        let path = Path::new("C:/td/media/pixels.png");
        for index in 0..2i64 {
            let key = 8_803_000 + index;
            let generation = seed_decoded_entry(key, path, test_image(32, 32));
            push_bake_result(key, 10, path, generation, 1600, 1000);
        }
        pump(&ctx);
        assert!(has_texture(8_803_000, 10));
        assert!(!has_texture(8_803_001, 10), "2.5M 像素预算被第一张吃满");
        assert_eq!(pending_bakes(), 1);
    }

    /// 旧像素 / 别的图的在途结果必须丢掉：代次或来源对不上就不能贴。
    #[test]
    fn stale_bake_results_are_dropped() {
        let ctx = egui::Context::default();
        let path = Path::new("C:/td/media/stale.png");
        let key = 8_805_001;
        let generation = seed_decoded_entry(key, path, test_image(64, 64));
        push_bake_result(key, 20, path, generation - 1, 64, 64);
        push_bake_result(
            8_805_002,
            21,
            Path::new("C:/td/media/other.png"),
            generation,
            64,
            64,
        );
        assert!(upload_pending_bakes(&ctx));
        assert!(!has_texture(key, 20), "旧代次的结果不能贴");
        assert!(!has_texture(8_805_002, 21), "别的图的结果不能贴");
    }

    /// 基准（手动跑，默认跳过；设 TD_PERF=1 才执行）：
    /// TD_PERF=1 cargo test --release --lib media_bake -- --nocapture
    ///
    /// 量的是圆角遮罩的纯 CPU 成本：改动前它整段跑在 UI 线程的 `bake()` 里，
    /// 一屏新进入几张图就是一次几十毫秒的掉帧尖峰；改动后同一份计算搬到烘焙线程，
    /// 这里的数字就是每张图「后台要花多久」。
    #[test]
    fn bench_media_bake_cost() {
        if std::env::var_os("TD_PERF").is_none() {
            return;
        }
        use std::time::Instant;
        // 真实上限：解码长边 1024（16:9 的照片大约就是 1024×768），再取一半尺寸对照。
        for (width, height) in [(1024usize, 768usize), (512, 384)] {
            let pixels: Vec<u8> = (0..width * height * 4).map(|i| (i % 251) as u8).collect();
            // 预热一轮，避开首次分配 / 分支预测的偏差。
            let warm = rounded_mask_pixels(width, height, [50; 4], &pixels);
            std::hint::black_box(&warm);
            let rounds = 5u32;
            let start = Instant::now();
            for _ in 0..rounds {
                let out = rounded_mask_pixels(width, height, [50; 4], &pixels);
                std::hint::black_box(&out);
            }
            let per_image = start.elapsed().as_secs_f64() * 1000.0 / rounds as f64;
            eprintln!(
                "[bench] media_bake {width}x{height} bucket=50: {per_image:.2} ms/张（{} 像素）",
                width * height
            );
        }
    }
}
