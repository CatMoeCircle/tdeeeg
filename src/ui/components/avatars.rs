//! 头像照片：TDLib 文件 → 解码 → 纹理 → 圆形/圆角绘制。
//!
//! - **先占位、后覆盖**：照片没到之前用内置渐变 + 首字母（`widgets::avatar` 的同款画法），
//!   到了之后覆盖上去，界面不会先空一块；
//! - **懒加载 + 限流**：只有真正被画到（且落在视口内）的头像才下载
//!   （`updateNewChat` 一次推几百条会话，不可能全下）；请求经 `tdlib::queue` 去重并按优先级排队；
//! - **本地缓存优先**：`file.local.path` 已有（TDLib 落盘 / 上次下载）且**下载已完成**就直接解码；
//! **已下载完成的真实文件先上屏**
//!   连本地文件都没有时才铺 minithumbnail；
//! - **minithumbnail 兜底**：本地还没有大图时先画 minithumbnail，并且**先糊成磨砂面**
//!   （`ui::components::mini_thumb`）再放大铺上去——几十像素的小图直接放大是马赛克，磨砂后只剩构图色块；
//! - **路径失效重建**：TDLib 存储优化会删掉落盘文件（`updateFile` 变回未完成、path 清空），
//!   旧路径必须作废并按 `file_id` 重新下载，否则头像会永远停在 minithumbnail；
//! - **跨档位复用高清贴图**：缓存键是选定档位的 `file_id`，同一张照片在列表用 small、
//!   资料页 hero 用 big。高清档已经解码后再换档位绘制必须复用那份贴图（`PHOTO_FULL`），
//!   不能 cache miss 后回退 minithumbnail——否则就是「高清已就绪，组件仍画低清图」。
//!
//! 缓存身份（最容易写错、也是「窜图」的根源）：
//! - TDLib 1.8.70 的 `photo` / `chatPhotoInfo` **没有 `id` 字段**（只有 `profilePhoto` 有），
//!   所以消息图片、群/频道头像的 `AvatarPhoto::id` 恒为 0。缓存键必须优先用 `file_id`，
//!   绝不能拿 `photo.id` 当键（否则所有缩略图共用同一张纹理）；
//! - `file_id` 是 i32，不能把 i64 的 `photo.id` 截断成 i32 再混进同一个键空间（会撞键）；
//! - 只有「下载完成」的本地文件才允许解码：下载中的文件路径也可能非空，直接读会把
//!   半张 JPEG 解码成「加载一半」的灰图，而且 RGBA 一旦缓存就不会再刷新。
//!
//! 解码在后台线程做（JPEG 解码 + 等比裁切 + 缩放到 128px + 圆角 alpha 遮罩），
//! 结果经 mpsc 回到 UI 线程，由 `pump` 收下并在 `paint` 时按圆角档位烘焙贴图。
//! 每个解码结果都带来源路径，`pump` 只接受「当前仍期望的那份文件」的结果——照片换了、
//! 文件重下、条目被淘汰之后的旧结果一律丢弃，避免把 A 的像素贴到 B 上。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, Rect, TextureHandle, TextureOptions, Vec2};

use crate::store::models::AvatarPhoto;
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::widgets;

/// 解码目标边长：列表行最大 48pt、资料页 hero 96pt，按 2x DPI 取 128 足够清晰；
/// 再大只是白烧内存（一张 128×128 RGBA = 64KB）。
const TEX: usize = 128;

/// 缓存上限：超过后按「最久没被画到」淘汰。
const MAX_ENTRIES: usize = 512;

/// 同一个文件多久没等到 updateFile 就允许重发一次 downloadFile。
/// 不能用永久去重：TDLib 偶尔会静默丢掉下载请求，头像会永远停在 minithumbnail。
/// 用墙钟而不是帧数——主界面空闲时会降到 5fps，按帧算会把重试拖到几分钟后。
const REQUEST_RETRY: Duration = Duration::from_secs(30);

/// 本地文件读取失败后隔多久再试，避免每帧读盘。
const READ_RETRY: Duration = Duration::from_secs(2);

/// 首帧同步解码阈值（pt）：资料页 hero 这类大圆头像在打开的第一帧直读本地完整文件，
/// 避免「先画首字母 / minithumbnail，再被后台解码结果覆盖」的闪一下。会话列表里的小
/// 头像仍走后台线程——首屏一次同步解码几十张小图会明显拖慢第一帧。
const SYNC_DECODE_SIDE: f32 = 64.0;

#[derive(Default)]
struct Entry {
    /// 每个圆角档位烘好的大图贴图（100% = 圆形，0 = 方）。
    textures: HashMap<u8, TextureHandle>,
    /// 每个圆角档位烘好的 minithumbnail 贴图。
    mini_textures: HashMap<u8, TextureHandle>,
    /// 大图解码结果（未烘焙遮罩的原始 RGBA），烘焙完还留着复用其它档位。
    rgba: Option<Vec<u8>>,
    /// minithumbnail 解码结果（解一次，按档位复用）。
    mini_rgba: Option<Vec<u8>>,
    /// 当前 `rgba` 来自哪个本地文件（过滤过期解码结果用）。
    source: Option<PathBuf>,
    /// 已提交给后台线程、还没回来的文件路径。
    pending: Option<PathBuf>,
    /// 上次读盘失败的时刻（暂时不再重试，新的 updateFile 会清掉）。
    failed_at: Option<Instant>,
    /// 文件内容解码失败（永久，直到换了新路径 / 重新下载）。
    decode_failed: bool,
    /// minithumbnail 解码失败。
    mini_failed: bool,
    /// 最近一次被画到的帧序号（LRU 淘汰用）。
    used: u64,
}

#[derive(Debug)]
struct DecodeResult {
    key: i64,
    source: PathBuf,
    rgba: Option<Vec<u8>>,
}

thread_local! {
    static ENTRIES: RefCell<HashMap<i64, Entry>> = RefCell::new(HashMap::new());
    /// updateFile / file 回复确认「下载完成」的本地路径（file_id → path）。
    static FILES: RefCell<HashMap<i32, PathBuf>> = RefCell::new(HashMap::new());
    /// 本帧需要下载的文件（file_id → 优先级）。
    static REQUESTS: RefCell<HashMap<i32, Priority>> = RefCell::new(HashMap::new());
    /// 已发过下载请求的文件（file_id → 请求时刻），避免每帧重复入队。
    static REQUESTED: RefCell<HashMap<i32, Instant>> = RefCell::new(HashMap::new());
    /// TDLib 明确报告「本地已没有完整文件」的 file_id（存储优化清缓存）：
    /// 不再使用 `AvatarPhoto.local_path` 快照读盘，改为重新排队下载；
    /// 新的 updateFile 完成时由 `note_file` 清掉。
    static STALE: RefCell<HashSet<i32>> = RefCell::new(HashSet::new());
    static PHOTO_FULL: RefCell<HashMap<i64, i64>> = RefCell::new(HashMap::new());
    /// 正在后台解码的缓存键。
    static DECODING: RefCell<HashSet<i64>> = RefCell::new(HashSet::new());
    static DECODE_TX: RefCell<Option<Sender<(i64, PathBuf, Vec<u8>)>>> = const { RefCell::new(None) };
    static DECODE_RX: RefCell<Option<Receiver<DecodeResult>>> = const { RefCell::new(None) };
    static FRAME: RefCell<u64> = const { RefCell::new(0) };
}

/// 头像缓存键：`file_id` 在同一个 TDLib 会话内唯一且为正，优先用它；没有文件
/// （只能画 minithumbnail）时退回 `-photo.id` 命名空间（`file_id` 恒为正，不会撞）。
/// 两者都没有时返回 `None`——宁可不画缩略图，也不能拿 0 当键让所有头像共用一张图。
fn cache_key(photo: &AvatarPhoto) -> Option<i64> {
    if photo.file_id != 0 {
        Some(photo.file_id as i64)
    } else if photo.id != 0 {
        Some(-photo.id)
    } else {
        None
    }
}

/// TDLib `updateFile` / `file` 回复：下载完成后把本地路径交给贴图管线。
///
/// **必须确认 `local.is_downloading_completed`**：下载中的文件 `path` 也可能非空，
/// 读它会得到半张 JPEG（解码成灰边图），而且 RGBA 缓存后不会自动刷新。
pub fn note_file(file_id: i32, path: &Path) {
    if file_id == 0 || path.as_os_str().is_empty() {
        return;
    }
    FILES.with(|files| {
        files.borrow_mut().insert(file_id, path.to_path_buf());
    });
    REQUESTS.with(|reqs| {
        reqs.borrow_mut().remove(&file_id);
    });
    REQUESTED.with(|requested| {
        requested.borrow_mut().remove(&file_id);
    });
    // 文件重新落盘：之前的「本地已删除」判定作废。
    STALE.with(|stale| {
        stale.borrow_mut().remove(&file_id);
    });
    // 同一个文件重新下载 / 换了落盘路径：旧 RGBA 作废，下一帧按新文件重新解码。
    // 但「同一路径」的重复 updateFile 不能打断进行中的解码、也不能丢掉已解好的像素。
    ENTRIES.with(|entries| {
        if let Some(entry) = entries.borrow_mut().get_mut(&(file_id as i64)) {
            if entry.source.as_deref() == Some(path) || entry.pending.as_deref() == Some(path) {
                return;
            }
            entry.rgba = None;
            entry.source = None;
            entry.pending = None;
            entry.failed_at = None;
            entry.decode_failed = false;
            entry.textures.clear();
        }
    });
}

/// TDLib 报告某个文件的本地完整副本已经不存在（存储优化删缓存 / 文件被清理）。
///
/// 只作废「路径」状态，不丢已解码的像素：磁盘文件没了，内存里的纹理仍然有效。
/// 但 `AvatarPhoto.local_path` 是创建时的快照，必须靠 [STALE] 让它失效——否则
/// `schedule` 会一直读一个不存在的文件，头像永远停在 minithumbnail，也不会重新下载。
pub fn forget_file(file_id: i32) {
    if file_id == 0 {
        return;
    }
    STALE.with(|stale| {
        stale.borrow_mut().insert(file_id);
    });
    FILES.with(|files| {
        files.borrow_mut().remove(&file_id);
    });
    REQUESTS.with(|reqs| {
        reqs.borrow_mut().remove(&file_id);
    });
    // 重新下载要能立刻发出去：清掉「刚请求过」的去重时间戳。
    REQUESTED.with(|requested| {
        requested.borrow_mut().remove(&file_id);
    });
    ENTRIES.with(|entries| {
        if let Some(entry) = entries.borrow_mut().get_mut(&(file_id as i64)) {
            // 在飞的解码结果来自旧路径，清掉 pending 让 [pump] 丢弃它。
            entry.pending = None;
        }
    });
}

/// 取走本帧需要下载的头像文件（file_id + 优先级），由 `App` 交给请求队列。
pub fn take_requests() -> Vec<(i32, Priority)> {
    let out = REQUESTS.with(|reqs| {
        let mut reqs = reqs.borrow_mut();
        if reqs.is_empty() {
            return Vec::new();
        }
        let drained: Vec<(i32, Priority)> = reqs.drain().collect();
        let mut out: Vec<(i32, Priority)> = Vec::with_capacity(drained.len());
        for (file_id, priority) in drained {
            let fresh = REQUESTED.with(|requested| {
                let mut requested = requested.borrow_mut();
                match requested.get(&file_id) {
                    Some(at) if at.elapsed() < REQUEST_RETRY => false,
                    _ => {
                        requested.insert(file_id, Instant::now());
                        true
                    }
                }
            });
            if fresh {
                out.push((file_id, priority));
            }
        }
        out
    });
    if std::env::var_os("TD_TRACE").is_some() && !out.is_empty() {
        eprintln!("[avatar] take {} requests", out.len());
    }
    out
}

/// 非绘制场景（图片查看器）请求某张照片的 TDLib 下载：只入队，不画占位。
///
/// 队列由 [take_requests] 每帧取走，去重与 30 秒重试规则和头像一致。
pub fn request_download(file_id: i32, priority: Priority) {
    if file_id <= 0 {
        return;
    }
    REQUESTS.with(|requests| {
        requests.borrow_mut().entry(file_id).or_insert(priority);
    });
}

/// 每帧调用一次：推进帧序号、收下后台解码结果。
pub fn pump(ctx: &egui::Context) {
    FRAME.with(|frame| *frame.borrow_mut() += 1);
    let results: Vec<DecodeResult> = DECODE_RX.with(|rx| {
        let borrowed = rx.borrow();
        let Some(rx) = borrowed.as_ref() else {
            return Vec::new();
        };
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    });
    if results.is_empty() {
        return;
    }
    ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        for result in results {
            DECODING.with(|set| {
                set.borrow_mut().remove(&result.key);
            });
            let entry = entries.entry(result.key).or_default();
            // 只接受「当前仍期望的路径」的结果：照片换了、文件重下、条目被淘汰后的
            // 旧结果直接丢弃，否则 A 的像素会贴到 B 上（窜图）。
            if entry.pending.as_deref() != Some(result.source.as_path()) {
                continue;
            }
            entry.pending = None;
            match result.rgba {
                Some(rgba) => {
                    entry.rgba = Some(rgba);
                    entry.source = Some(result.source);
                    entry.failed_at = None;
                    entry.decode_failed = false;
                    // 大图到了：旧的圆角贴图作废，下帧按当前档位重烘；minithumbnail 可以释放。
                    entry.textures.clear();
                    entry.mini_textures.clear();
                    entry.mini_rgba = None;
                }
                None => {
                    // 文件字节在、但解不出来：等新的 updateFile 换路径，不要每帧重试。
                    entry.decode_failed = true;
                    entry.failed_at = Some(Instant::now());
                }
            }
        }
    });
    ctx.request_repaint();
}

fn ensure_worker() {
    DECODE_RX.with(|rx| {
        if rx.borrow().is_some() {
            return;
        }
        let (tx, r) = channel::<DecodeResult>();
        let (work_tx, work_rx) = channel::<(i64, PathBuf, Vec<u8>)>();
        DECODE_TX.with(|slot| *slot.borrow_mut() = Some(work_tx));
        let spawn = std::thread::Builder::new()
            .name("avatar-decode".to_owned())
            .spawn(move || {
                while let Ok((key, source, bytes)) = work_rx.recv() {
                    let rgba = decode_to_rgba(&bytes);
                    if tx.send(DecodeResult { key, source, rgba }).is_err() {
                        break;
                    }
                }
            });
        if spawn.is_ok() {
            *rx.borrow_mut() = Some(r);
        }
    });
}

fn queue_decode(key: i64, source: PathBuf, bytes: Vec<u8>) -> bool {
    ensure_worker();
    let queued = DECODING.with(|set| set.borrow_mut().insert(key));
    if !queued {
        return false;
    }
    let sent = DECODE_TX.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|tx| tx.send((key, source, bytes)).is_ok())
            .unwrap_or(false)
    });
    if !sent {
        DECODING.with(|set| {
            set.borrow_mut().remove(&key);
        });
    }
    sent
}

/// 图片字节 → 128×128 RGBA（等比缩放到短边 128 后居中裁切，等价 CSS `cover`）。
pub fn decode_to_rgba(bytes: &[u8]) -> Option<Vec<u8>> {
    let image = image::load_from_memory(bytes).ok()?;
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        return None;
    }
    let side = width.min(height) as f32;
    let scale = TEX as f32 / side;
    let new_w = ((width as f32 * scale).round() as u32).max(1);
    let new_h = ((height as f32 * scale).round() as u32).max(1);
    let resized = image.to_rgba8();
    let resized = image::imageops::resize(
        &resized,
        new_w,
        new_h,
        image::imageops::FilterType::Triangle,
    );
    let off_x = (new_w as i32 - TEX as i32) / 2;
    let off_y = (new_h as i32 - TEX as i32) / 2;
    let mut out = vec![0u8; TEX * TEX * 4];
    for y in 0..TEX as i32 {
        for x in 0..TEX as i32 {
            let sx = (x + off_x).clamp(0, new_w as i32 - 1) as u32;
            let sy = (y + off_y).clamp(0, new_h as i32 - 1) as u32;
            let pixel = resized.get_pixel(sx, sy);
            let dst = ((y as usize) * TEX + x as usize) * 4;
            out[dst..dst + 4].copy_from_slice(&pixel.0);
        }
    }
    Some(out)
}

/// 把原始 RGBA 按圆角档位烘成带 alpha 遮罩的贴图（与 `widgets::avatar_texture` 同一套 SDF）。
fn bake(ctx: &egui::Context, kind: &str, key: i64, bucket: u8, rgba: &[u8]) -> TextureHandle {
    let half = TEX as f32 * 0.5;
    let radius = half * (bucket.min(100) as f32 / 100.0);
    let mut out = Vec::with_capacity(rgba.len());
    for y in 0..TEX {
        let py = (y as f32 + 0.5) - half;
        for x in 0..TEX {
            let px = (x as f32 + 0.5) - half;
            // 圆角矩形 SDF（IQ）：直角区域是到边的距离，圆角处退化成圆。
            // 0.5 覆盖率，整块头像会半透明。
            let qx = px.abs() - (half - radius);
            let qy = py.abs() - (half - radius);
            let d = (qx.max(0.0) * qx.max(0.0) + qy.max(0.0) * qy.max(0.0)).sqrt()
                + qx.max(qy).min(0.0)
                - radius;
            let alpha = ((0.5 - d).clamp(0.0, 1.0) * 255.0).round() as u32;
            let src = (y * TEX + x) * 4;
            let r = rgba[src] as u32;
            let g = rgba[src + 1] as u32;
            let b = rgba[src + 2] as u32;
            // egui 期望预乘 alpha
            out.push(((r * alpha) / 255) as u8);
            out.push(((g * alpha) / 255) as u8);
            out.push(((b * alpha) / 255) as u8);
            out.push(alpha as u8);
        }
    }
    let image = egui::ColorImage::from_rgba_premultiplied([TEX, TEX], &out);
    ctx.load_texture(
        format!("{kind}-{key}-{bucket}"),
        image,
        TextureOptions::LINEAR,
    )
}

/// 取（必要时烘焙）当前圆角档位的大图贴图。
fn full_texture(ctx: &egui::Context, key: i64, bucket: u8, frame: u64) -> Option<egui::TextureId> {
    ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let entry = entries.entry(key).or_default();
        entry.used = frame;
        // take 出来烘完再放回：避免每帧 clone 一份 64KB 的 RGBA。
        if let Some(rgba) = entry.rgba.take() {
            if !entry.textures.contains_key(&bucket) {
                let tex = bake(ctx, "avatar-photo", key, bucket, &rgba);
                entry.textures.insert(bucket, tex);
            }
            entry.rgba = Some(rgba);
        }
        entry.textures.get(&bucket).map(|tex| tex.id())
    })
}

/// 取（必要时解码 + 烘焙）当前圆角档位的 minithumbnail 贴图。
/// 该缓存键是否已经能画出完整像素（已解码 RGBA，或当前圆角档位已烘焙贴图）。
fn full_pixels_ready(key: i64, bucket: u8) -> bool {
    ENTRIES.with(|entries| {
        entries
            .borrow()
            .get(&key)
            .is_some_and(|entry| entry.rgba.is_some() || entry.textures.contains_key(&bucket))
    })
}

/// 本帧该用哪个缓存键的完整贴图：当前档位优先，其次同一张照片已经就绪的其它档位。
///
/// 返回 None 表示这张头像还没有任何可用完整像素（调用方才允许退回 minithumbnail）。
fn ready_full_key(photo: &AvatarPhoto, key: i64, bucket: u8) -> Option<i64> {
    if full_pixels_ready(key, bucket) {
        return Some(key);
    }
    if photo.id == 0 {
        return None;
    }
    let alias = PHOTO_FULL.with(|map| map.borrow().get(&photo.id).copied())?;
    (alias != key && full_pixels_ready(alias, bucket)).then_some(alias)
}

/// 记录「这张照片的完整像素在哪个缓存键上」，供同一张照片的其它尺寸档位复用。
fn remember_full_key(photo: &AvatarPhoto, key: i64) {
    if photo.id == 0 {
        return;
    }
    PHOTO_FULL.with(|map| {
        map.borrow_mut().insert(photo.id, key);
    });
}

fn mini_texture(
    ctx: &egui::Context,
    key: i64,
    bucket: u8,
    photo: &AvatarPhoto,
    frame: u64,
) -> Option<egui::TextureId> {
    ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let entry = entries.entry(key).or_default();
        entry.used = frame;
        if entry.mini_rgba.is_none() && !entry.mini_failed {
            // minithumbnail 是真正的低清底图（几十像素，要放大十几倍）：先烘成磨砂面，
            // 大图上屏前它是一层平滑的色雾，而不是被放大的马赛克。
            match photo
                .mini
                .as_deref()
                .and_then(|bytes| crate::ui::components::mini_thumb::frosted_square(bytes, TEX))
            {
                Some(rgba) => entry.mini_rgba = Some(rgba),
                None => entry.mini_failed = true,
            }
        }
        if let Some(rgba) = entry.mini_rgba.take() {
            if !entry.mini_textures.contains_key(&bucket) {
                let tex = bake(ctx, "avatar-mini", key, bucket, &rgba);
                entry.mini_textures.insert(bucket, tex);
            }
            entry.mini_rgba = Some(rgba);
        }
        entry.mini_textures.get(&bucket).map(|tex| tex.id())
    })
}

/// 方形 minithumbnail 贴图（不做圆角），交给调用方按几何形状裁剪。
///
/// 剧透遮罩要的不是「圆角贴图」：贴图的圆角是按纹理像素烘焙的，放大十几倍后
/// 与屏幕上的 10pt 圆角对不上，圆角外侧就会漏出一圈底色。
pub fn mini_texture_square(ui: &egui::Ui, photo: Option<&AvatarPhoto>) -> Option<egui::TextureId> {
    let photo = photo?;
    let key = cache_key(photo)?;
    let frame = FRAME.with(|f| *f.borrow());
    mini_texture(ui.ctx(), key, 0, photo, frame)
}

/// 只画 minithumbnail 的磨砂版本：给剧透遮罩用。
///
/// 与 [paint] 的区别是**即使大图已就绪也只用 minithumbnail**——剧透只能露出模糊构图，
/// 不能因为本地已经有原图就把清晰内容透出来。没有 minithumbnail 时返回 false，
/// 调用方自己铺一层中性底色。
pub fn paint_mini(ui: &egui::Ui, rect: Rect, photo: Option<&AvatarPhoto>, radius_pct: u8) -> bool {
    let Some(photo) = photo else {
        return false;
    };
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let Some(key) = cache_key(photo) else {
        return false;
    };
    let bucket = (radius_pct.min(100) / 5) * 5;
    let frame = FRAME.with(|f| *f.borrow());
    let Some(id) = mini_texture(ui.ctx(), key, bucket, photo, frame) else {
        return false;
    };
    ui.painter().image(
        id,
        rect,
        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    true
}

/// 已注销 / 空账户头像的归档灰渐变
/// （`linear-gradient(#B8C2CC, #9EAAB5)`，即 `--peer-avatar-archive-top/bottom`）。
pub fn deleted_colors() -> (Color32, Color32) {
    (
        Color32::from_rgb(0xB8, 0xC2, 0xCC),
        Color32::from_rgb(0x9E, 0xAA, 0xB5),
    )
}

/// 展示名是否为 TDLib 的隐藏账户名（`HiddenName`）。
///
/// 已删除账户 / 空账户在数据层统一用 `HiddenName` 作为展示名（例如中文语言包为
/// 「已删除账户」）。部分列表只把展示名交给头像组件、没有单独的 `deleted` 字段，
/// 这时用这个判定兜底，避免把隐藏账户名当成普通昵称画成首字母。
pub fn is_deleted_account_name(title: &str) -> bool {
    let title = title.trim();
    !title.is_empty() && title == crate::i18n::tr("HiddenName", "已注销账户")
}

/// 已注销 / 空账户（TDLib `userTypeDeleted` / `userTypeUnknown`）头像：
///
/// TDLib 规定 `userTypeUnknown`（空用户，除 id 外没有任何资料）必须按已注销账号处理，
/// 所以两种账号共用这一个画法。
/// `radius_pct` 跟随调用方（会话列表按用户设置的头像圆角，资料页 hero 固定 100）；
/// 图标占头像边长的 60%。
pub fn paint_deleted(ui: &egui::Ui, rect: Rect, radius_pct: u8) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let (top, bottom) = deleted_colors();
    widgets::gradient_fill(ui, rect, top, bottom, radius_pct);
    let side = rect.width().min(rect.height());
    crate::ui::components::tgico::paint(
        ui,
        "avatar-deletedaccount",
        Rect::from_center_size(rect.center(), Vec2::splat(side * 0.6)),
        Color32::from_white_alpha(235),
    );
}

/// 账号头像（用户 / 会话）：已删除账户、空账户和隐藏账户名一律画幽灵头像，
/// 不进入照片 / 首字母 / 在线绿点分支；其余账号仍走 [paint]。
///
/// `deleted` 来自数据层（TDLib `userTypeDeleted` / `userTypeUnknown`）。展示名兜底
/// 见 [is_deleted_account_name]，供只携带名字的旧视图模型使用。
pub fn paint_account(
    ui: &egui::Ui,
    rect: Rect,
    title: &str,
    accent: u8,
    photo: Option<&AvatarPhoto>,
    deleted: bool,
    radius_pct: u8,
    online: bool,
    priority: Priority,
) -> bool {
    if deleted || is_deleted_account_name(title) {
        if !ui.is_rect_visible(rect) {
            return false;
        }
        paint_deleted(ui, rect, radius_pct);
        return true;
    }
    paint(ui, rect, title, accent, photo, radius_pct, online, priority)
}

/// 画一个头像：有照片画照片，否则渐变 + 首字母；`online` 时右下角加在线绿点。
///
/// 媒体缩略图也复用这条管线，但传空标题：没有真实像素时不画渐变问号，返回 `false`
/// 交给消息部件画闪烁骨架。
///
/// `radius_pct` 语义同 `widgets::avatar`（0 = 方形，100 = 圆形）。
/// `priority`：当前屏幕上用户正在看的头像给 High，列表滚动里的给 Normal。
pub fn paint(
    ui: &egui::Ui,
    rect: Rect,
    title: &str,
    accent: u8,
    photo: Option<&AvatarPhoto>,
    radius_pct: u8,
    online: bool,
    priority: Priority,
) -> bool {
    // 视口过滤：完全在裁剪区外的头像既不画、也不解码/下载。
    // 会话列表 / 消息列表 / 资料页网格都是「全量 allocate、靠 clip 裁掉」，
    // 没有这道门就会把所有离屏头像的 downloadFile 一次性发出去。
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let ctx = ui.ctx();
    let bucket = (radius_pct.min(100) / 5) * 5;
    let frame = FRAME.with(|f| *f.borrow());
    let mut painted = false;

    if let Some(photo) = photo {
        if let Some(key) = cache_key(photo) {
            // 1) 大图已解码：按当前圆角档位烘焙后直接画。
            //
            //    当前档位的文件还没下载、但同一张照片的其它档位已经有完整像素时
            //    （列表 small 已解码、资料页 hero 要 big），复用那份高清贴图；
            //    只有这张照片完全没有完整像素时才允许走 minithumbnail。
            let mut full_ready = false;
            if let Some(full_key) = ready_full_key(photo, key, bucket) {
                if let Some(id) = full_texture(ctx, full_key, bucket, frame) {
                    remember_full_key(photo, full_key);
                    ui.painter().image(
                        id,
                        rect,
                        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    painted = true;
                    full_ready = true;
                }
            } else if is_large_circle(rect, radius_pct) && sync_decode_ready_file(photo, key, frame)
            {
                // 2) 首帧直读：大圆头像（资料页 hero / 编辑资料头像）的本地文件已完整时
                //    当帧同步解码上屏，第一帧就是真实照片，不再闪一帧首字母 / minithumbnail。
                //    后台解码至少晚一帧，首帧只能退回占位——这正是打开资料页时
                //    「先首字母 / 糊图、再变清晰」的来源。
                remember_full_key(photo, key);
                if let Some(id) = full_texture(ctx, key, bucket, frame) {
                    ui.painter().image(
                        id,
                        rect,
                        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    painted = true;
                    full_ready = true;
                }
            }
            if !full_ready {
                if let Some(id) = mini_texture(ctx, key, bucket, photo, frame) {
                    // 3) minithumbnail 兜底：分辨率低但已经是这张照片的真实画面；
                    //    大图还没到时仍要排下载 / 解码，不能因为「已经有画面」就不升级
                    ui.painter().image(
                        id,
                        rect,
                        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    painted = true;
                }
                // 4) 大图没到：排下载 / 解码（minithumbnail 只是临时兜底）
                schedule(photo, key, priority, frame);
            }
        }
    }

    // 媒体缩略图复用这里时 title 传空串：不能退回「渐变 + 首字母」头像占位
    // （空标题会画出问号），否则会和调用方叠的闪烁骨架混在一起。媒体没有真实像素时
    // 只返回 false，由消息部件画统一的骨架。
    if !painted && avatar_fallback_allowed(title) {
        widgets::avatar(ui, rect, title, accent, radius_pct, false);
    }
    if online {
        let center = Pos2::new(rect.right() - 3.0, rect.bottom() - 3.0);
        ui.painter().circle_filled(center, 6.0, Color32::WHITE);
        ui.painter().circle_filled(center, 4.0, theme::ONLINE_GREEN);
    }
    painted
}

/// 空标题只出现在媒体缩略图调用里：那里没有真实像素时由消息部件画骨架，
/// 不能再画「渐变 + 首字母」（空标题的首字母是问号）。
fn avatar_fallback_allowed(title: &str) -> bool {
    !title.trim().is_empty()
}

/// 是否为大圆头像（资料页 hero / 编辑资料头像）：首帧同步解码只对这类头像生效。
///
/// 消息图片 / 媒体宫格的圆角小（`radius_pct < 50`），保持后台解码，避免首屏一次同步
/// 解很多张大图；半径 100 的圆形头像单张解码通常 1~3ms，值得换掉首帧占位闪烁。
fn is_large_circle(rect: Rect, radius_pct: u8) -> bool {
    radius_pct >= 50 && rect.width().min(rect.height()) >= SYNC_DECODE_SIDE
}

/// 本地已完整下载的头像文件路径：`updateFile` 确认过的最新路径（`FILES`）优先；
/// 没有更新时用创建 `AvatarPhoto` 时的快照，但被 `STALE` 标记的作废。
fn ready_local_path(photo: &AvatarPhoto) -> Option<PathBuf> {
    let stale = STALE.with(|stale| stale.borrow().contains(&photo.file_id));
    FILES
        .with(|files| files.borrow().get(&photo.file_id).cloned())
        .or_else(|| {
            if stale {
                None
            } else {
                photo.local_path.clone()
            }
        })
}

/// 大圆头像首帧同步解码：本地文件已经下载完成时，当帧读盘 + 解码，让第一帧就是真实
/// 照片（后台线程解码的结果至少晚一帧，首帧只能画 minithumbnail / 首字母）。
///
/// 只解一次：结果写进 `ENTRIES`，之后按贴图缓存复用；读盘失败按 `READ_RETRY` 冷却重试，
/// 字节解不出来则等新的 `updateFile`（与后台路径同一套状态机）。
fn sync_decode_ready_file(photo: &AvatarPhoto, key: i64, frame: u64) -> bool {
    let Some(path) = ready_local_path(photo) else {
        return false;
    };
    let allowed = ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let entry = entries.entry(key).or_default();
        entry.used = frame;
        if entry.rgba.is_some() || entry.decode_failed || entry.pending.is_some() {
            return false;
        }
        if let Some(failed) = entry.failed_at {
            if failed.elapsed() < READ_RETRY {
                return false;
            }
        }
        true
    });
    if !allowed {
        return false;
    }
    match std::fs::read(&path) {
        Ok(bytes) if !bytes.is_empty() => match decode_to_rgba(&bytes) {
            Some(rgba) => {
                ENTRIES.with(|entries| {
                    let mut entries = entries.borrow_mut();
                    let entry = entries.entry(key).or_default();
                    entry.rgba = Some(rgba);
                    entry.source = Some(path);
                    entry.pending = None;
                    entry.failed_at = None;
                    entry.decode_failed = false;
                    entry.textures.clear();
                    entry.mini_textures.clear();
                    entry.mini_rgba = None;
                });
                true
            }
            None => {
                // 字节在、但解不出来：等新的 updateFile 换路径，不要每帧重试。
                ENTRIES.with(|entries| {
                    let mut entries = entries.borrow_mut();
                    let entry = entries.entry(key).or_default();
                    entry.decode_failed = true;
                    entry.failed_at = Some(Instant::now());
                });
                false
            }
        },
        _ => {
            // 文件读不到：作废旧快照路径并按 file_id 重新排下载（调用方随后 schedule）。
            mark_local_path_missing(photo.file_id, key);
            false
        }
    }
}

/// 本地快照路径读不到：作废旧路径并按 `file_id` 重新排队下载（下载完成后 `note_file`
/// 会清掉 `STALE`）。内存里已有像素时只记失败冷却，不丢画面。
fn mark_local_path_missing(file_id: i32, key: i64) {
    let had_pixels = ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let entry = entries.entry(key).or_default();
        entry.pending = None;
        entry.failed_at = Some(Instant::now());
        if entry.rgba.is_some() {
            // 内存里已经有像素：只是这条新路径读不到，不用重新下载。
            return true;
        }
        entry.source = None;
        entry.decode_failed = false;
        entry.textures.clear();
        false
    });
    if had_pixels {
        return;
    }
    STALE.with(|stale| {
        stale.borrow_mut().insert(file_id);
    });
    FILES.with(|files| {
        files.borrow_mut().remove(&file_id);
    });
}

/// 决定这张照片要不要下载 / 解码：本地已有完整文件就立刻解码，否则按 file_id 排下载请求。
///
/// **已下载完成的大图先上屏**
/// 没有完整文件才退回 minithumbnail 并开始下载 / 解码。
fn schedule(photo: &AvatarPhoto, key: i64, priority: Priority, frame: u64) {
    // 1) 本地已有「下载完成」的文件：读一次、丢给后台解码。
    //
    // `photo.local_path` 是创建 AvatarPhoto 时的快照：TDLib 存储优化删了缓存之后它仍然
    // 指向已不存在的文件。`STALE` 里的 file_id 表示「TDLib 已确认本地没有完整文件」，
    // 这时不能再用快照路径读盘，直接落到下面重新排队下载。
    let path = ready_local_path(photo);
    if let Some(path) = path {
        if schedule_from_local(photo.file_id, key, &path, frame) {
            trim(frame);
            return;
        }
        // 旧路径读不到：schedule_from_local 已把它作废，接着按 file_id 重新排下载。
    }

    // 2) 还没有本地文件：按 file_id 排一个下载请求（同一文件由 REQUESTED 去重 + 超时重发）。
    if photo.file_id == 0 {
        return;
    }
    let known = ENTRIES.with(|entries| {
        entries
            .borrow()
            .get(&key)
            .map(|entry| entry.rgba.is_some() || entry.decode_failed)
            .unwrap_or(false)
    });
    if known {
        return;
    }
    REQUESTS.with(|reqs| {
        let mut reqs = reqs.borrow_mut();
        let slot = reqs.entry(photo.file_id).or_insert(priority);
        if priority < *slot {
            *slot = priority;
        }
    });
    trim(frame);
}

/// 把本地完整文件交给后台解码。返回 `false` 表示这份文件已经不可用（读不到 / 空文件），
/// 调用方应作废旧路径并按 `file_id` 重新排队下载。
fn schedule_from_local(file_id: i32, key: i64, path: &Path, frame: u64) -> bool {
    // 只有「没有可用像素、不在解码、不在读盘失败冷却期」才需要读盘。
    let need_read = ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let entry = entries.entry(key).or_default();
        entry.used = frame;
        if entry.rgba.is_some() {
            // 已有像素：只有换了文件（且没有别的解码在飞）才需要重解。
            return entry.source.as_deref() != Some(path) && entry.pending.is_none();
        }
        if entry.decode_failed || entry.pending.is_some() {
            return false;
        }
        if let Some(failed) = entry.failed_at {
            if failed.elapsed() < READ_RETRY {
                return false;
            }
        }
        true
    });
    if !need_read {
        return true;
    }
    match std::fs::read(path) {
        Ok(bytes) if !bytes.is_empty() => {
            if queue_decode(key, path.to_path_buf(), bytes) {
                ENTRIES.with(|entries| {
                    entries.borrow_mut().entry(key).or_default().pending = Some(path.to_path_buf());
                });
            } else {
                // 同一个 key 已有解码在飞（它的结果会被当成旧路径丢掉）：别每帧重复读盘。
                ENTRIES.with(|entries| {
                    entries.borrow_mut().entry(key).or_default().failed_at = Some(Instant::now());
                });
            }
            true
        }
        _ => {
            // 文件暂时读不到：多半是 TDLib 存储优化删了缓存（也可能刚写完还没落盘）。
            // 旧路径作废 → 按 file_id 重新排队下载；下载完成后 `note_file` 会清掉 STALE。
            mark_local_path_missing(file_id, key);
            // 内存里已有像素时不需要重新下载（返回 true 表示「已处理」）。
            ENTRIES.with(|entries| {
                entries
                    .borrow()
                    .get(&key)
                    .is_some_and(|entry| entry.rgba.is_some())
            })
        }
    }
}

/// LRU 淘汰：只淘汰「本帧没被画到」的条目（贴图仍被上一帧引用时 egui 不会崩，
/// 但下一帧会重解码），上限之外按最久未使用清掉，避免长会话把内存撑爆。
fn trim(frame: u64) {
    ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        if entries.len() <= MAX_ENTRIES {
            return;
        }
        let mut aged: Vec<(i64, u64)> = entries
            .iter()
            .filter(|(_, entry)| entry.used + 2 < frame && entry.pending.is_none())
            .map(|(key, entry)| (*key, entry.used))
            .collect();
        aged.sort_by_key(|(_, used)| *used);
        for (key, _) in aged {
            if entries.len() <= MAX_ENTRIES {
                break;
            }
            entries.remove(&key);
        }
        // 被淘汰条目的贴图不能再当照片级高清别名。
        PHOTO_FULL.with(|aliases| {
            aliases
                .borrow_mut()
                .retain(|_, key| entries.contains_key(key));
        });
    });
}

/// 清空全部头像状态（重建 TDLib 客户端 / 切换账号时调用）。
///
/// TDLib 的 `file_id` 只是「当前客户端会话内」的编号：客户端重建后同一个 id 可能
/// 指向完全不同的文件，不清理就会把旧账号 / 旧文件的像素贴到新数据上（窜图）。
pub fn reset() {
    ENTRIES.with(|entries| entries.borrow_mut().clear());
    FILES.with(|files| files.borrow_mut().clear());
    REQUESTS.with(|reqs| reqs.borrow_mut().clear());
    REQUESTED.with(|requested| requested.borrow_mut().clear());
    STALE.with(|stale| stale.borrow_mut().clear());
    PHOTO_FULL.with(|aliases| aliases.borrow_mut().clear());
    DECODING.with(|decoding| decoding.borrow_mut().clear());
}

/// 测试用：某个 file_id 是否已被判定为「本地没有完整文件」（快照路径已作废）。
#[cfg(test)]
pub(crate) fn is_forgotten_for_test(file_id: i32) -> bool {
    STALE.with(|stale| stale.borrow().contains(&file_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_account_name_matches_localized_hidden_name_only() {
        let hidden = crate::i18n::tr("HiddenName", "已注销账户");
        assert!(is_deleted_account_name(&hidden));
        assert!(is_deleted_account_name(&format!(" {hidden} ")));
        assert!(!is_deleted_account_name(""));
        assert!(!is_deleted_account_name("   "));
        assert!(!is_deleted_account_name("Alice"));
        assert!(!is_deleted_account_name(&format!("{hidden} 2")));
    }

    fn photo(id: i64, file_id: i32) -> AvatarPhoto {
        AvatarPhoto {
            id,
            mini: None,
            file_id,
            local_path: None,
        }
    }

    /// 媒体缩略图复用头像管线时传空标题，不能画出「渐变 + 问号」占位；
    /// 真实头像仍保留首字母兜底。
    #[test]
    fn empty_title_skips_avatar_fallback() {
        assert!(!avatar_fallback_allowed(""));
        assert!(!avatar_fallback_allowed("   "));
        assert!(avatar_fallback_allowed("Alice"));
        assert!(avatar_fallback_allowed("产品设计群"));
    }

    /// 媒体缩略图还没有任何真实像素时不能画「渐变 + 问号」；返回 false 让消息部件画骨架。
    #[test]
    fn media_thumbnail_without_pixels_paints_nothing() {
        reset();
        let ctx = egui::Context::default();
        let photo = photo(0, 7001);
        let mut painted = true;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(200.0, 200.0))),
                ..Default::default()
            },
            |ui| {
                painted = paint(
                    ui,
                    Rect::from_min_size(Pos2::ZERO, egui::vec2(160.0, 160.0)),
                    "",
                    0,
                    Some(&photo),
                    0,
                    false,
                    Priority::Normal,
                );
            },
        );
        output.textures_delta.clear();
        assert!(!painted);
        assert!(
            output.shapes.is_empty(),
            "媒体占位不能画渐变问号，实际 shape 数 {}",
            output.shapes.len()
        );
        reset();
    }

    /// 消息图片 / 群头像（TDLib `photo`、`chatPhotoInfo`）没有 `id`，
    /// 必须靠 file_id 区分，不能被 0 归并成同一个键。
    #[test]
    fn cache_key_separates_photos_without_id() {
        let a = photo(0, 101);
        let b = photo(0, 202);
        assert_eq!(cache_key(&a), Some(101));
        assert_eq!(cache_key(&b), Some(202));
        assert_ne!(cache_key(&a), cache_key(&b));
    }

    /// `profilePhoto.id` 是 i64，不能 as i32 截断后和 file_id 混用（会撞键）。
    #[test]
    fn cache_key_keeps_full_photo_id() {
        let a = photo(6_102_931_749_210_123_456, 0);
        let b = photo(6_102_931_749_210_123_457, 0);
        assert!(cache_key(&a).is_some());
        assert_ne!(cache_key(&a), cache_key(&b));
    }

    /// 既没有 file_id 也没有 photo.id：宁可退化成渐变占位，也不能所有头像共用一个键。
    #[test]
    fn cache_key_requires_identity() {
        assert_eq!(cache_key(&photo(0, 0)), None);
    }

    /// 同一路径的重复 updateFile 不能打断进行中的解码（否则要白等一轮解码）。
    #[test]
    fn note_file_keeps_inflight_decode_for_same_path() {
        reset();
        let path = PathBuf::from("C:/avatars/pending.jpg");
        ENTRIES.with(|entries| {
            entries.borrow_mut().entry(77).or_default().pending = Some(path.clone());
        });
        note_file(77, &path);
        ENTRIES.with(|entries| {
            assert_eq!(
                entries
                    .borrow()
                    .get(&77)
                    .and_then(|entry| entry.pending.clone()),
                Some(path.clone()),
                "同一路径的 updateFile 不应清掉 pending"
            );
        });
        // 换路径才需要作废旧状态。
        let next = PathBuf::from("C:/avatars/next.jpg");
        note_file(77, &next);
        ENTRIES.with(|entries| {
            assert!(
                entries
                    .borrow()
                    .get(&77)
                    .and_then(|entry| entry.pending.clone())
                    .is_none(),
                "换了落盘路径必须重解"
            );
        });
        reset();
    }

    /// 快照 `local_path` 指向已经被 TDLib 清掉的文件：必须作废旧路径并重新排下载，
    #[test]
    fn vanished_local_path_marks_stale_and_requeues_download() {
        reset();
        let mut photo = photo(0, 88);
        photo.local_path = Some(PathBuf::from("C:/avatars/gone-88.jpg"));
        let key = cache_key(&photo).expect("file_id 可作缓存键");
        schedule(&photo, key, Priority::Normal, 10);
        assert!(is_forgotten_for_test(88), "读不到的快照路径必须作废");
        assert!(
            REQUESTS.with(|reqs| reqs.borrow().contains_key(&88)),
            "作废旧路径后必须重新排队 downloadFile"
        );
        // 重新下载完成的 updateFile 到达：STALE 清掉、新路径可用。
        note_file(88, &PathBuf::from("C:/avatars/ready-88.jpg"));
        assert!(!is_forgotten_for_test(88));
        assert_eq!(
            FILES.with(|files| files.borrow().get(&88).cloned()),
            Some(PathBuf::from("C:/avatars/ready-88.jpg"))
        );
        reset();
    }

    /// TDLib 清掉落盘文件时，内存里已解码的像素仍然有效，不能把纹理一起丢掉；
    /// 但在飞的旧路径解码结果必须放弃。
    #[test]
    fn forget_file_keeps_decoded_pixels() {
        reset();
        ENTRIES.with(|entries| {
            let mut entries = entries.borrow_mut();
            let entry = entries.entry(99).or_default();
            entry.rgba = Some(vec![7u8; TEX * TEX * 4]);
            entry.source = Some(PathBuf::from("C:/avatars/99.jpg"));
            entry.pending = Some(PathBuf::from("C:/avatars/99.jpg"));
        });
        forget_file(99);
        ENTRIES.with(|entries| {
            let entries = entries.borrow();
            let entry = entries.get(&99).expect("条目保留");
            assert!(entry.rgba.is_some(), "已解码像素不该丢");
            assert!(entry.pending.is_none(), "旧路径的在飞解码要放弃");
        });
        assert!(is_forgotten_for_test(99));
        reset();
    }

    /// 本地完整图片 → 128×128 RGBA：非正方形按短边等比放大后居中裁切（CSS `cover` 语义）。
    #[test]
    fn decode_to_rgba_covers_square() {
        let source = image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 40, 10, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(source)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("编码 PNG");
        let rgba = decode_to_rgba(&bytes).expect("解码 PNG");
        assert_eq!(rgba.len(), TEX * TEX * 4);
        assert_eq!(&rgba[0..4], &[200, 40, 10, 255]);
    }

    /// 资料页 hero 这类大圆头像：本地文件已下载完成时首帧同步解码，第一帧就是真实照片，
    /// 不再先闪一帧首字母 / minithumbnail 再被后台解码结果覆盖。
    #[test]
    fn large_avatar_sync_decodes_ready_file_on_first_frame() {
        reset();
        let path = std::env::temp_dir().join(format!(
            "tdeeeg-avatar-first-frame-{}.png",
            std::process::id()
        ));
        let source = image::RgbaImage::from_pixel(96, 96, image::Rgba([10, 120, 200, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(source)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("编码 PNG");
        std::fs::write(&path, &bytes).expect("写临时头像");
        let mut photo = photo(0, 9090);
        photo.local_path = Some(path.clone());
        let key = cache_key(&photo).expect("file_id 可作缓存键");
        assert!(
            sync_decode_ready_file(&photo, key, 1),
            "首帧应同步解码本地已完整下载的文件"
        );
        ENTRIES.with(|entries| {
            let entries = entries.borrow();
            let entry = entries.get(&key).expect("条目存在");
            assert!(entry.rgba.is_some(), "首帧同步解码后应有像素");
            assert!(entry.pending.is_none(), "同步解码不经过后台线程");
        });
        // 只解一次：已有像素后下一帧直接走贴图缓存。
        assert!(!sync_decode_ready_file(&photo, key, 2));
        let _ = std::fs::remove_file(&path);
        reset();
    }

    /// 还没下载完成的文件不能同步解码：首帧仍走 minithumbnail 占位 + 排队下载。
    #[test]
    fn first_frame_sync_decode_skips_undownloaded_file() {
        reset();
        let photo = photo(0, 9091);
        let key = cache_key(&photo).expect("file_id 可作缓存键");
        assert!(!sync_decode_ready_file(&photo, key, 1));
        reset();
    }

    /// 高清贴图已就绪时绝不能回退 minithumbnail：
    /// 同一张照片在列表档（small）解码完成后，资料页 hero 用另一个档位（big，file_id 不同、
    /// 本地还没下载）绘制时，必须复用已就绪的高清贴图，而不是画 mini。
    #[test]
    fn ready_full_texture_never_falls_back_to_mini() {
        reset();
        let ctx = egui::Context::default();
        let full_photo = photo(4242, 501);
        let full_key = cache_key(&full_photo).expect("file_id 可作缓存键");
        // 模拟后台解码完成：缓存里已经有高清 RGBA。
        ENTRIES.with(|entries| {
            let mut entries = entries.borrow_mut();
            let entry = entries.entry(full_key).or_default();
            entry.rgba = Some(vec![9u8; TEX * TEX * 4]);
            entry.source = Some(PathBuf::from("C:/avatars/full-501.jpg"));
        });
        // 画一次：烘焙当前圆角档位贴图，并记下「照片级」高清缓存键。
        assert_eq!(ready_full_key(&full_photo, full_key, 100), Some(full_key));
        let full_texture_id = full_texture(&ctx, full_key, 100, 1).expect("高清贴图已烘焙");
        remember_full_key(&full_photo, full_key);

        // 同一张照片换档位：另一个 file_id、本地没下载、只有 minithumbnail。
        let mut tier_photo = photo(4242, 502);
        tier_photo.mini = Some(vec![0u8; 4]);
        let tier_key = cache_key(&tier_photo).expect("file_id 可作缓存键");
        assert_ne!(tier_key, full_key);
        let resolved =
            ready_full_key(&tier_photo, tier_key, 100).expect("高清已就绪时不得退回 minithumbnail");
        assert_eq!(resolved, full_key, "应复用同一张照片的高清缓存键");
        assert_eq!(
            full_texture(&ctx, resolved, 100, 2),
            Some(full_texture_id),
            "同一份高清贴图应被复用"
        );
        reset();
    }
}
