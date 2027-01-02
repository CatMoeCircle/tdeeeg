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
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, TextureHandle, TextureOptions, Vec2};

use crate::store::models::{AvatarAnimation, AvatarPhoto};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::telegram_symbols::{self, Symbol};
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

/// 动态头像的解码画布档位（像素）：按显示矩形 × DPI 向上取档。
///
/// 聊天列表 48pt / 消息 36pt / 资料页 hero 96pt 在 1x–2x 下分别落在 48–96 / 40–80 /
/// 96–192 档；小头像用 192 解码会白烧十几倍显存，所以每种显示尺寸各自解码一档，
/// 缓存键包含 `(file_id, side)`。
const ANIMATED_SIDES: [u32; 9] = [32, 40, 48, 64, 80, 96, 128, 160, 192];

/// 动态头像帧图集的总内存预算（RGBA 纹理像素，含未使用图集格）。
///
/// 121 帧 96px ≈ 4.5MB、192px ≈ 18MB；列表同时出现多个动态头像时按最久未用淘汰，
/// 超过预算且都在屏上时宁可不加载新的一段，也不无限涨内存。
const ANIMATED_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// 动态头像解码失败 / 被淘汰后的冷却时间：冷却期内停在静态头像，避免抖动重试。
const ANIMATED_RETRY: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Entry {
    /// 每个圆角档位烘好的大图贴图（100% = 圆形，0 = 方）。
    textures: HashMap<u8, TextureHandle>,
    /// 大图解码结果（未烘焙遮罩的原始 RGBA），烘焙完还留着复用其它档位。
    rgba: Option<Vec<u8>>,
    /// minithumbnail 的原始比例磨砂贴图：按目标矩形 cover 裁切，不再预先裁成方形。
    mini_texture: Option<TextureHandle>,
    /// 当前 `rgba` 来自哪个本地文件（过滤过期解码结果用）。
    source: Option<PathBuf>,
    /// 已提交给后台线程、还没回来的文件路径。
    pending: Option<PathBuf>,
    /// 这条缓存最近一次是由哪个 TDLib `file_id` 命中的：`note_file` / `forget_file`
    /// 只拿得到 `file_id`，靠它反查需要作废的条目。
    file_id: i32,
    /// 这条缓存对应的稳定文件身份（`file.remote.unique_id`，可能为空）。
    /// 同一 `photo.id` 的不同尺寸档位复用高清贴图时，用它确认是同一份文件。
    unique_id: String,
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

/// 一段已解码的动态头像：帧按 `ceil(sqrt(n))` 列排进一张图集纹理，播放只改 UV。
struct AnimatedAtlas {
    /// 每帧边长（像素）。
    side: u32,
    cols: u32,
    rows: u32,
    durations_ms: Vec<u16>,
    total_ms: f64,
    texture: TextureHandle,
    /// 这张图集纹理占用的 RGBA 字节数（LRU 内存预算）。
    bytes: usize,
    /// 上次被画到的帧号（LRU 淘汰用）。
    used: u64,
    /// 第一次真正画到时的 trace 只打一次，避免每帧刷日志。
    logged: bool,
    /// 上次 trace 的 30 帧档位（只在 TD_TRACE 下每 30 帧打一行，验证播放持续推进）。
    trace_bucket: i32,
}

/// 动态头像缓存键：同一个视频在不同显示尺寸下各自一张图集。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct AnimatedKey {
    file_id: i32,
    side: u32,
}

impl AnimatedAtlas {
    /// 当前该播第几帧：按累积时长取，超过循环长度就取模（无限循环）。
    fn frame_at(&self, time_ms: f64) -> usize {
        let total = self.total_ms.max(1.0);
        if self.durations_ms.is_empty() {
            return 0;
        }
        let local = time_ms.rem_euclid(total);
        let mut acc = 0.0;
        for (index, duration) in self.durations_ms.iter().enumerate() {
            acc += f64::from(*duration);
            if local < acc {
                return index;
            }
        }
        self.durations_ms.len().saturating_sub(1)
    }

    /// 帧在图集里的 UV：内缩半个像素，避免 LINEAR 采样吃到相邻帧。
    fn uv(&self, index: usize) -> Rect {
        let cols = self.cols.max(1);
        let rows = self.rows.max(1);
        let side = self.side.max(1) as f32;
        let index = index.min(self.durations_ms.len().saturating_sub(1));
        let col = (index as u32 % cols) as f32;
        let row = (index as u32 / cols) as f32;
        let width = cols as f32 * side;
        let height = rows as f32 * side;
        let inset = 0.5;
        Rect::from_min_max(
            egui::pos2((col * side + inset) / width, (row * side + inset) / height),
            egui::pos2(
                ((col + 1.0) * side - inset) / width,
                ((row + 1.0) * side - inset) / height,
            ),
        )
    }
}

/// 动态头像解码线程的产物：已经排好图集的 RGBA + 时间轴。
struct AnimatedDecoded {
    side: u32,
    cols: u32,
    rows: u32,
    durations_ms: Vec<u16>,
    total_ms: f64,
    rgba: Vec<u8>,
}

/// 一个正在解码的动态头像。
struct AnimatedPending {
    /// 动画文件的 `file_id`（缓存身份；视频与静态 JPEG 是两个不同的文件）。
    key: AnimatedKey,
    rx: Receiver<Option<AnimatedDecoded>>,
}

thread_local! {
    static ENTRIES: RefCell<HashMap<i64, Entry>> = RefCell::new(HashMap::new());
    /// updateFile / file 回复确认「下载完成」的本地路径（file_id → path）。
    static FILES: RefCell<HashMap<i32, PathBuf>> = RefCell::new(HashMap::new());
    /// 落盘路径对应的文件身份（file_id → remote.unique_id）：`file_id` 被 TDLib
    /// 回收后重新分配给另一份文件时，用它识别出旧路径已经不属于当前照片。
    static FILE_IDS: RefCell<HashMap<i32, String>> = RefCell::new(HashMap::new());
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
    /// 动态头像：动画文件 `file_id` → 帧图集（播放中）或冷却截止时间（失败 / 被淘汰）。
    ///
    /// 键必须是 `file_id` 而不是本地路径：TDLib 存储优化会删缓存再重下到同一个路径，
    /// 按路径当键会让「同一份素材」在重新落盘后白白丢一次解码结果。
    static ANIMATED: RefCell<HashMap<AnimatedKey, AnimatedFrame>> = RefCell::new(HashMap::new());
    /// 正在解码的动态头像（同一时刻只有一路）。
    static ANIMATED_PENDING: RefCell<Option<AnimatedPending>> = const { RefCell::new(None) };
    /// 已解码、等上传的动态头像（上传预算每帧一段，避免掉帧）。
    static ANIMATED_READY: RefCell<VecDeque<(AnimatedKey, AnimatedDecoded)>> =
        const { RefCell::new(VecDeque::new()) };
    /// 动态头像的快照路径（`AvatarPhoto.animation.local_path`）：只有 TDLib 已经缓存的
    /// 文件才没有 `updateFile` 回包，这条兜底保证那些头像也能直接解码。
    static ANIMATION_SNAPSHOTS: RefCell<HashMap<i32, PathBuf>> =
        RefCell::new(HashMap::new());
    /// 本帧真正画到屏幕上的「有动态版本但还没有视频句柄」的静态头像
    /// （`AvatarPhoto.file_id`）。
    ///
    /// 动态头像的 full info 只对这些用户补拉：频道消息里的转发来源 / via bot /
    /// 回应者等字段对应的用户可能根本没有绘制头像，不能在收到 update 时就拉。
    static VISIBLE_ANIMATION: RefCell<HashSet<i32>> = RefCell::new(HashSet::new());
}

/// 动态头像缓存里的一项：要么是能播的图集，要么是冷却截止时间。
enum AnimatedFrame {
    Ready(AnimatedAtlas),
    Cooling(Instant),
}

/// 头像缓存键（优先级从稳定到易失）：
/// 1. `file.remote.unique_id` 的 64 位哈希（`-` 命名空间）：TDLib 保证同一文件跨重启、
///    跨账号都相同，`file_id` 被回收复用时不会撞键；
/// 2. `file_id`（正数命名空间）：`unique_id` 缺失时的旧路径兼容，只在当前 TDLib
///    会话内唯一；
/// 3. `-photo.id`：没有文件、只能画 minithumbnail 时用稳定照片 id。
/// 都没有返回 `None`——宁可不画缩略图，也不能拿 0 当键让所有头像共用一张图。
fn cache_key(photo: &AvatarPhoto) -> Option<i64> {
    if !photo.file_unique_id.is_empty() {
        Some(unique_key(&photo.file_unique_id))
    } else if photo.file_id != 0 {
        Some(photo.file_id as i64)
    } else if photo.id != 0 {
        Some(-photo.id)
    } else {
        None
    }
}

/// 稳定文件标识 → 缓存键：FNV-1a 64 位哈希后映射到负数命名空间，与 `file_id`
/// （正数）和 `-photo.id` 天然隔离；再兜底成 `i64::MIN`，避免哈希成 0 撞空键。
fn unique_key(unique_id: &str) -> i64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in unique_id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let positive = (hash & 0x7fff_ffff_ffff_ffff).max(1);
    -(positive as i64)
}

/// TDLib `updateFile` / `file` 回复：下载完成后把本地路径交给贴图管线。
///
/// **必须确认 `local.is_downloading_completed`**：下载中的文件 `path` 也可能非空，
/// 读它会得到半张 JPEG（解码成灰边图），而且 RGBA 缓存后不会自动刷新。
pub fn note_file(file_id: i32, path: &Path) {
    note_file_inner(file_id, None, path);
}

/// 同 [note_file]，但带上 TDLib `file.remote.unique_id`：把「这个 file_id 当前指向
/// 哪份文件」记下来，供 [ready_local_path] 在 `file_id` 被回收后识别旧路径。
pub fn note_file_with_id(file_id: i32, unique_id: &str, path: &Path) {
    note_file_inner(file_id, Some(unique_id), path);
}

fn note_file_inner(file_id: i32, unique_id: Option<&str>, path: &Path) {
    if file_id == 0 || path.as_os_str().is_empty() {
        return;
    }
    // 同一个 file_id 的落盘路径变了，说明它对应的已经不是同一份本地文件。
    let previous_path = FILES.with(|files| files.borrow_mut().insert(file_id, path.to_path_buf()));
    let previous_unique = FILE_IDS.with(|ids| ids.borrow().get(&file_id).cloned());
    let unique_id = unique_id.filter(|id| !id.is_empty());
    if let Some(unique_id) = unique_id {
        FILE_IDS.with(|ids| {
            ids.borrow_mut().insert(file_id, unique_id.to_owned());
        });
    }
    REQUESTS.with(|reqs| {
        reqs.borrow_mut().remove(&file_id);
    });
    REQUESTED.with(|requested| {
        requested.borrow_mut().remove(&file_id);
    });
    STALE.with(|stale| {
        stale.borrow_mut().remove(&file_id);
    });
    let path_changed = previous_path.as_deref() != Some(path);
    let identity_changed = matches!(
        (previous_unique.as_deref(), unique_id),
        (Some(old), Some(new)) if old != new
    );
    // 同一路径、同一文件身份的重复 updateFile 不能打断进行中的解码、也不能丢掉已解好的像素。
    if !path_changed && !identity_changed {
        return;
    }
    // 路径变了但这次没带文件身份：旧登记不再可信，清掉等下次带 unique_id 的调用重登。
    if path_changed && unique_id.is_none() {
        FILE_IDS.with(|ids| {
            ids.borrow_mut().remove(&file_id);
        });
    }
    invalidate_by_file_id(file_id, path);
}

/// 把 `file_id` 当前对应的缓存条目作废（路径换了 / 文件身份变了）。
///
/// 缓存键现在是稳定文件标识而不是 `file_id`，所以遍历条目按 `entry.file_id` 匹配；
/// 找不到就什么都不做——新键的条目本来就不存在，下一帧会按新文件重新解码。
fn invalidate_by_file_id(file_id: i32, path: &Path) {
    let mut released_keys: Vec<i64> = Vec::new();
    ENTRIES.with(|entries| {
        for (key, entry) in entries.borrow_mut().iter_mut() {
            if entry.file_id != file_id {
                continue;
            }
            // 同一路径的重复确认且像素已属于它：保留。
            if entry.source.as_deref() == Some(path) && entry.pending.is_none() {
                continue;
            }
            entry.rgba = None;
            entry.source = None;
            if entry.pending.as_deref() != Some(path) {
                // 旧路径的在飞解码结果不会再被接受，立刻作废并释放「正在解码」标记。
                entry.pending = None;
                released_keys.push(*key);
            }
            entry.failed_at = None;
            entry.decode_failed = false;
            entry.textures.clear();
            entry.mini_texture = None;
            entry.mini_failed = false;
        }
    });
    if !released_keys.is_empty() {
        DECODING.with(|set| {
            let mut set = set.borrow_mut();
            for key in released_keys {
                set.remove(&key);
            }
        });
    }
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
    FILE_IDS.with(|ids| {
        ids.borrow_mut().remove(&file_id);
    });
    REQUESTS.with(|reqs| {
        reqs.borrow_mut().remove(&file_id);
    });
    // 重新下载要能立刻发出去：清掉「刚请求过」的去重时间戳。
    REQUESTED.with(|requested| {
        requested.borrow_mut().remove(&file_id);
    });
    // 在飞的解码结果来自旧路径，清掉 pending 让 [pump] 丢弃它。
    ENTRIES.with(|entries| {
        for entry in entries.borrow_mut().values_mut() {
            if entry.file_id == file_id {
                entry.pending = None;
            }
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

/// 取走本帧画到屏幕上的、还需要补拉动态头像 full info 的静态头像 file_id。
pub fn take_animation_requests() -> Vec<i32> {
    VISIBLE_ANIMATION.with(|set| set.borrow_mut().drain().collect())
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
    pump_animated(ctx);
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
                    entry.mini_texture = None;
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

/// 收下动态头像的解码结果、按预算上传图集（每帧最多一段）。
///
/// 解码在独立线程做（H.264 整段解码几十毫秒起，绝不能在 UI 线程里跑）；
/// 上传走 `ColorImage` 也要几毫秒，所以每帧只放一段，剩下的排队。
fn pump_animated(ctx: &egui::Context) {
    // 1) 收结果：同一时刻只有一路在飞，简单判断即可。
    let finished = ANIMATED_PENDING.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(pending) = slot.as_ref() else {
            return None;
        };
        match pending.rx.try_recv() {
            Ok(decoded) => {
                let key = pending.key;
                *slot = None;
                Some((key, decoded))
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                let key = pending.key;
                *slot = None;
                Some((key, None))
            }
        }
    });
    if let Some((key, decoded)) = finished {
        if std::env::var_os("TD_TRACE").is_some() {
            eprintln!(
                "[avatar-anim] result file={} side={} ok={}",
                key.file_id,
                key.side,
                decoded.is_some()
            );
        }
        match decoded {
            Some(decoded) => {
                ANIMATED_READY.with(|ready| ready.borrow_mut().push_back((key, decoded)))
            }
            None => {
                // 解不出来：冷却期内停在静态头像，别每帧重试同一份坏文件。
                ANIMATED.with(|cache| {
                    cache
                        .borrow_mut()
                        .insert(key, AnimatedFrame::Cooling(Instant::now() + ANIMATED_RETRY));
                });
            }
        }
    }

    // 2) 上传预算：每帧一段。
    let ready = ANIMATED_READY.with(|ready| ready.borrow_mut().pop_front());
    if let Some((key, decoded)) = ready {
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [
                (decoded.cols * decoded.side) as usize,
                (decoded.rows * decoded.side) as usize,
            ],
            &decoded.rgba,
        );
        let texture = ctx.load_texture(
            format!("avatar-anim:{}:{}", key.file_id, key.side),
            image,
            TextureOptions::LINEAR,
        );
        let bytes =
            (decoded.cols * decoded.side) as usize * (decoded.rows * decoded.side) as usize * 4;
        let frame = FRAME.with(|frame| *frame.borrow());
        ANIMATED.with(|cache| {
            cache.borrow_mut().insert(
                key,
                AnimatedFrame::Ready(AnimatedAtlas {
                    side: decoded.side,
                    cols: decoded.cols,
                    rows: decoded.rows,
                    durations_ms: decoded.durations_ms,
                    total_ms: decoded.total_ms,
                    texture,
                    bytes,
                    used: frame,
                    logged: false,
                    trace_bucket: -1,
                }),
            );
        });
        trim_animated(frame);
    }
    if ANIMATED_PENDING.with(|slot| slot.borrow().is_some()) {
        ctx.request_repaint_after(Duration::from_millis(30));
    }
    if ANIMATED_READY.with(|ready| !ready.borrow().is_empty()) {
        ctx.request_repaint();
    }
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
    let image = crate::ui::components::image_decode::decode_rgba(bytes).ok()?;
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        return None;
    }
    let side = width.min(height) as f32;
    let scale = TEX as f32 / side;
    let new_w = ((width as f32 * scale).round() as u32).max(1);
    let new_h = ((height as f32 * scale).round() as u32).max(1);
    let resized =
        image::imageops::resize(&image, new_w, new_h, image::imageops::FilterType::Triangle);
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

/// 绘制前校验：这条缓存里的像素是否仍属于当前照片的本地文件。
///
/// `paint()` 在进入 `schedule_from_local` 之前会先经 `ready_full_key()` 直接命中
/// `entry.textures`；如果本地路径已经换了（TDLib 把同一个 `file_id` 指向了新照片、
/// 或同一 `unique_id` 的落盘路径变了），必须先在这里把旧像素/贴图作废，否则那一帧
/// 仍会画出上一张照片。返回 `true` 表示刚刚作废过。
///
/// 只在 `source` 有值且与当前期望路径不同时才动手：`source` 为空表示还没解码过，
/// 没有旧图可画；`pending` 在飞时也一并清掉，让 [pump] 丢弃旧路径的结果。
fn drop_stale_pixels(photo: &AvatarPhoto, key: i64) -> bool {
    let Some(path) = ready_local_path(photo) else {
        return false;
    };
    ENTRIES.with(|entries| {
        let mut borrowed = entries.borrow_mut();
        let Some(entry) = borrowed.get_mut(&key) else {
            return false;
        };
        let has_pixels = entry.rgba.is_some() || !entry.textures.is_empty();
        let path_changed = entry
            .source
            .as_deref()
            .is_some_and(|source| source != path.as_path());
        let pending_stale = entry
            .pending
            .as_deref()
            .is_some_and(|pending| pending != path.as_path());
        if !(has_pixels && path_changed) && !pending_stale {
            return false;
        }
        if has_pixels && path_changed {
            entry.rgba = None;
            entry.source = None;
            entry.textures.clear();
            entry.mini_texture = None;
            entry.mini_failed = false;
            entry.decode_failed = false;
            entry.failed_at = None;
        }
        if pending_stale {
            entry.pending = None;
            // 旧路径的解码结果已经不会被接受：立刻释放「正在解码」标记，
            // 否则新文件要等到 READ_RETRY 冷却结束才允许重新读盘。
            DECODING.with(|set| {
                set.borrow_mut().remove(&key);
            });
        }
        true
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
    if alias == key || !full_pixels_ready(alias, bucket) {
        return None;
    }
    // 同一张照片的其它尺寸档位可以复用高清贴图，但必须是同一份文件：
    // `unique_id` 都存在且不同时，说明这个 `photo.id` 已经被复用给了另一张照片。
    if !photo.file_unique_id.is_empty() {
        let alias_identity = ENTRIES.with(|entries| {
            entries
                .borrow()
                .get(&alias)
                .map(|entry| entry.unique_id.clone())
                .unwrap_or_default()
        });
        if !alias_identity.is_empty() && alias_identity != photo.file_unique_id {
            return None;
        }
    }
    Some(alias)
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

/// minithumbnail 的原始比例磨砂贴图（宽高比不变，边长 ≤ `FROST_MAX`）。
///
/// 这里不再把底图预裁成方形：方形贴图铺进宽图 / 竖图时只能拉伸。
/// 调用方按当前显示矩形做 cover 裁切（见 [rounded_image::cover_uv]）。
fn mini_texture_of(
    ctx: &egui::Context,
    key: i64,
    photo: &AvatarPhoto,
    frame: u64,
) -> Option<(egui::TextureId, Vec2)> {
    ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let entry = entries.entry(key).or_default();
        entry.used = frame;
        if entry.mini_texture.is_none() && !entry.mini_failed {
            match photo
                .mini
                .as_deref()
                .and_then(crate::ui::components::mini_thumb::frosted_rgba)
            {
                Some((width, height, rgba)) if width > 0 && height > 0 => {
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [width as usize, height as usize],
                        &rgba,
                    );
                    let texture = ctx.load_texture(
                        format!("avatar-mini-{key}"),
                        image,
                        TextureOptions::LINEAR,
                    );
                    entry.mini_texture = Some(texture);
                }
                _ => entry.mini_failed = true,
            }
        }
        entry
            .mini_texture
            .as_ref()
            .map(|texture| (texture.id(), texture.resolution_vec2()))
    })
}

/// 只有 minithumbnail 时（没有可下载文件）也能按内容拿到稳定的缓存键。
fn mini_only_key(bytes: &[u8]) -> i64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    -((hash & 0x7fff_ffff_ffff_ffff).max(1) as i64)
}

/// 缓存键：优先用 `file_id` / `photo.id`；两者都没有但带 base64 底图时按内容哈希兜底。
fn cache_key_or_mini(photo: &AvatarPhoto) -> Option<i64> {
    cache_key(photo).or_else(|| photo.mini.as_deref().map(mini_only_key))
}

/// 把百分比圆角换算成当前显示矩形的像素圆角（与原先烘焙在方形贴图上的半径一致）。
fn radii_from_pct(rect: Rect, radius_pct: u8) -> CornerRadius {
    let radius = rect.width().min(rect.height()) * 0.5 * (radius_pct.min(100) as f32 / 100.0);
    CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8)
}

/// 把 minithumbnail 按 cover 等比铺满 `rect`（`align_top` 时贴顶）并按 `radii` 裁剪。
fn paint_mini_cover(
    ui: &egui::Ui,
    rect: Rect,
    key: i64,
    photo: &AvatarPhoto,
    radii: CornerRadius,
    align_top: bool,
    frame: u64,
) -> bool {
    let Some((texture, size)) = mini_texture_of(ui.ctx(), key, photo, frame) else {
        return false;
    };
    let uv = crate::ui::components::rounded_image::cover_uv(size, rect.size(), align_top);
    crate::ui::components::rounded_image::paint(ui, rect, texture, uv, radii);
    true
}

/// 取原始比例的 minithumbnail 磨砂贴图（id + 像素尺寸），供调用方自行做 cover 裁切。
///
/// 剧透遮罩等「即使大图已就绪也只用 minithumbnail」的场景直接用它，再由调用方按
/// 显示矩形计算 uv；贴图不带烘焙圆角。
pub fn mini_texture_cover(
    ui: &egui::Ui,
    photo: Option<&AvatarPhoto>,
) -> Option<(egui::TextureId, Vec2)> {
    let photo = photo?;
    let key = cache_key_or_mini(photo)?;
    let frame = FRAME.with(|f| *f.borrow());
    mini_texture_of(ui.ctx(), key, photo, frame)
}

/// 消息媒体格的 minithumbnail 底图：按显示矩形 cover 裁切、按 `radii` 圆角裁剪。
///
/// 只负责绘制；下载 / 解码由调用方的媒体状态机负责。
pub fn paint_media_mini(
    ui: &egui::Ui,
    rect: Rect,
    photo: &AvatarPhoto,
    radii: CornerRadius,
    align_top: bool,
) -> bool {
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let Some(key) = cache_key_or_mini(photo) else {
        return false;
    };
    let frame = FRAME.with(|f| *f.borrow());
    paint_mini_cover(ui, rect, key, photo, radii, align_top, frame)
}

/// 只画 minithumbnail 的磨砂版本（按显示矩形 cover 裁切）：给会话列表尾部小图等场景用。
///
/// 与 [paint] 的区别是**即使大图已就绪也只用 minithumbnail**。没有 minithumbnail
/// 时返回 false，调用方自己铺中性底色。
pub fn paint_mini(ui: &egui::Ui, rect: Rect, photo: Option<&AvatarPhoto>, radius_pct: u8) -> bool {
    let Some(photo) = photo else {
        return false;
    };
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let Some(key) = cache_key_or_mini(photo) else {
        return false;
    };
    let frame = FRAME.with(|f| *f.borrow());
    let radii = radii_from_pct(rect, radius_pct);
    paint_mini_cover(ui, rect, key, photo, radii, false, frame)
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
    !title.is_empty() && title == crate::i18n::tr("HiddenName", "HiddenName")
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
    telegram_symbols::paint_symbol(
        ui,
        Symbol::DeletedAccount,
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
        // 有动态版本但还没有视频句柄：记下来，由 App 按需补拉 full info。
        // 只有真的画到屏幕上（上面已过视口过滤）的头像才记录。
        if photo.has_animation && photo.animation.is_none() && photo.file_id != 0 {
            VISIBLE_ANIMATION.with(|set| set.borrow_mut().insert(photo.file_id));
        }
        if let Some(key) = cache_key_or_mini(photo) {
            // 0) 止血：本地文件已经换了（或同一个 file_id 被 TDLib 指向了新照片），
            //    先作废旧像素 / 贴图，再进入下面的「命中旧贴图直接画」分支。
            drop_stale_pixels(photo, key);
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
                // 3) minithumbnail 兜底：分辨率低但已经是这张照片的真实画面；
                //    按当前显示矩形 cover 裁切（不再把方图拉成宽图 / 竖图）。
                //    大图还没到时仍要排下载 / 解码，不能因为「已经有画面」就不升级。
                let radii = radii_from_pct(rect, radius_pct);
                painted = paint_mini_cover(ui, rect, key, photo, radii, false, frame);
                // 4) 大图没到：排下载 / 解码（minithumbnail 只是临时兜底）
                schedule(photo, key, priority, frame);
            }
        }
        // 5) 动态头像：静态图已经铺好之后，视频落盘了就在同一个矩形上循环播放。
        //    视频没就绪（还没下载完 / 解码中）时什么都不做，静态头像继续显示。
        if painted {
            paint_animated(ui, rect, photo, radius_pct, priority);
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

/// 动态头像的视频本地路径：`updateFile` 确认过的最新路径优先，快照被 `STALE` 作废时不用。
///
/// 和静态图的 [ready_local_path] 同一套规则，但用动画自己的 `file_id`——
/// 视频与静态 JPEG 是**两个不同的文件**，混用会把 JPEG 当 MP4 解。
fn ready_animation_path(animation: &AvatarAnimation) -> Option<PathBuf> {
    if STALE.with(|stale| stale.borrow().contains(&animation.file_id)) {
        return None;
    }
    FILES
        .with(|files| files.borrow().get(&animation.file_id).cloned())
        .or_else(|| animation.local_path.clone())
}

/// 按显示矩形 × 当前 DPI 选解码档位：聊天列表 / 消息 / 资料页 hero 各自取够用的最小档。
fn animated_side(rect: Rect, pixels_per_point: f32) -> Option<u32> {
    let side = rect.width().min(rect.height());
    if !side.is_finite() || side < 16.0 {
        return None;
    }
    let needed = (side * pixels_per_point.max(1.0)).ceil() as u32;
    Some(
        ANIMATED_SIDES
            .iter()
            .copied()
            .find(|candidate| *candidate >= needed)
            .unwrap_or(ANIMATED_SIDES[ANIMATED_SIDES.len() - 1]),
    )
}

/// 把动态头像画进 `rect`：有帧图集就按时间轴取帧、按圆角裁切；否则排下载 / 解码。
///
/// 静态照片必须先铺好（调用方只在 `painted` 为真时才进来），所以这里**永远不画占位**，
/// 视频没就绪时安静地留在静态头像上——不会出现「先黑一下再出动画」。
fn paint_animated(
    ui: &egui::Ui,
    rect: Rect,
    photo: &AvatarPhoto,
    radius_pct: u8,
    priority: Priority,
) {
    let Some(animation) = photo.animation.as_ref() else {
        return;
    };
    let Some(side) = animated_side(rect, ui.ctx().pixels_per_point()) else {
        return;
    };
    let key = AnimatedKey {
        file_id: animation.file_id,
        side,
    };
    let frame = FRAME.with(|f| *f.borrow());
    let radii = radii_from_pct(rect, radius_pct);
    // 记下这份快照路径：TDLib 已经缓存过的动画不会再发 `updateFile`，解码线程要从
    // `ANIMATION_SNAPSHOTS` 里取路径（`FILES` 只收 `updateFile` / `file` 回包）。
    if let Some(path) = ready_animation_path(animation) {
        ANIMATION_SNAPSHOTS.with(|snapshots| {
            snapshots.borrow_mut().insert(animation.file_id, path);
        });
    }
    let painted = ANIMATED.with(|cache| {
        let mut cache = cache.borrow_mut();
        let Some(AnimatedFrame::Ready(atlas)) = cache.get_mut(&key) else {
            return false;
        };
        atlas.used = frame;
        if !atlas.logged {
            atlas.logged = true;
            if std::env::var_os("TD_TRACE").is_some() {
                eprintln!(
                    "[avatar-anim] paint file={} side={} rect={:.0}",
                    animation.file_id,
                    atlas.side,
                    rect.width()
                );
            }
        }
        let now = ui.input(|input| input.time) * 1000.0;
        let index = atlas.frame_at(now);
        if std::env::var_os("TD_TRACE").is_some() {
            let bucket = (index / 30) as i32;
            if bucket != atlas.trace_bucket {
                atlas.trace_bucket = bucket;
                eprintln!(
                    "[avatar-anim] frame file={} side={} index={} time_ms={:.0} focused={}",
                    animation.file_id,
                    atlas.side,
                    index,
                    now,
                    ui.ctx().input(|input| input.focused)
                );
            }
        }
        let uv = atlas.uv(index);
        crate::ui::components::rounded_image::paint(ui, rect, atlas.texture.id(), uv, radii);
        true
    });
    if painted {
        // 只在焦点窗口里推进：失焦时整窗不重绘，动画自然停在当前帧。
        if cfg!(target_os = "android") || ui.ctx().input(|input| input.focused) {
            ui.ctx()
                .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
        }
        return;
    }
    // 没有帧图集：按动画自己的 file_id 排下载 / 解码。下载完成后 `note_file` 会给路径。
    let file_id = animation.file_id;
    let ready = ready_animation_path(animation).is_some();
    if !ready {
        // 视频还没落盘：先请 TDLib 下载，静态头像继续显示。
        REQUESTS.with(|reqs| {
            let mut reqs = reqs.borrow_mut();
            let slot = reqs.entry(file_id).or_insert(priority);
            if priority < *slot {
                *slot = priority;
            }
        });
    }
    request_animated(ui.ctx(), key, ready, frame);
}

/// 排一次动态头像解码（同一时刻只跑一段，避免切页时堆任务抢核）。
fn request_animated(ctx: &egui::Context, key: AnimatedKey, have_file: bool, frame: u64) {
    if key.file_id == 0 {
        return;
    }
    trim_animated(frame);
    // 已经能播 / 还在失败冷却期：什么都不用做。
    let settled = ANIMATED.with(|cache| {
        let mut cache = cache.borrow_mut();
        let Some(entry) = cache.get(&key) else {
            return false;
        };
        match entry {
            AnimatedFrame::Ready(_) => true,
            AnimatedFrame::Cooling(until) => {
                if Instant::now() < *until {
                    return true;
                }
                cache.remove(&key);
                false
            }
        }
    });
    if settled {
        return;
    }
    // 同一时刻只跑一段：别的头像正在解码时等下一帧，不堆任务。
    if ANIMATED_PENDING.with(|slot| slot.borrow().is_some()) {
        ctx.request_repaint_after(Duration::from_millis(30));
        return;
    }
    if ANIMATED_READY.with(|ready| ready.borrow().iter().any(|(queued, _)| *queued == key)) {
        return;
    }
    if !have_file {
        return;
    }
    // 内存预算已经用满（且屏上活跃图集都还不能淘汰）：这一帧先留在静态头像上，
    // 不为了多播一段把整屏纹理无限撑大。
    let ready_bytes = ANIMATED.with(|cache| animated_ready_bytes(&cache.borrow()));
    if ready_bytes >= ANIMATED_BUDGET_BYTES {
        return;
    }
    // 路径从通道里取：`note_file` 随时可能把落盘位置换掉，解码线程用当帧最新那份。
    // TDLib 已经缓存过的素材不会再发 `updateFile`，所以还要看创建 `AvatarPhoto` 时的快照。
    let source = FILES
        .with(|files| files.borrow().get(&key.file_id).cloned())
        .or_else(|| {
            ANIMATION_SNAPSHOTS.with(|snapshots| snapshots.borrow().get(&key.file_id).cloned())
        });
    let Some(source) = source else {
        if std::env::var_os("TD_TRACE").is_some() {
            eprintln!(
                "[avatar-anim] no local path file={} side={}",
                key.file_id, key.side
            );
        }
        return;
    };
    if std::env::var_os("TD_TRACE").is_some() {
        eprintln!(
            "[avatar-anim] spawn file={} side={} path={}",
            key.file_id,
            key.side,
            source.display()
        );
    }
    spawn_animated(ctx, key, source, frame);
}

/// 起一条解码线程并把结果接进 `ANIMATED_PENDING`。
fn spawn_animated(ctx: &egui::Context, key: AnimatedKey, source: PathBuf, frame: u64) {
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new()
        .name("avatar-anim".to_owned())
        .spawn(move || {
            let _ = tx.send(decode_animated(&source, key.side));
        });
    if spawned.is_err() {
        ANIMATED.with(|cache| {
            cache
                .borrow_mut()
                .insert(key, AnimatedFrame::Cooling(Instant::now() + ANIMATED_RETRY));
        });
        return;
    }
    // 解码要几十毫秒起：让主循环在结果回来时还有帧可画（`pump_animated` 每帧收结果）。
    ctx.request_repaint_after(Duration::from_millis(30));
    ANIMATED_PENDING.with(|slot| {
        *slot.borrow_mut() = Some(AnimatedPending { key, rx });
    });
    trim_animated(frame);
}

/// 当前所有动态头像帧图集占用的 RGBA 字节数。
fn animated_ready_bytes(cache: &HashMap<AnimatedKey, AnimatedFrame>) -> usize {
    cache
        .values()
        .filter_map(|entry| match entry {
            AnimatedFrame::Ready(atlas) => Some(atlas.bytes),
            AnimatedFrame::Cooling(_) => None,
        })
        .sum()
}

/// 按内存预算做 LRU 淘汰：只淘汰最近两帧没被画到的条目，屏上正在播的不会互踢。
fn trim_animated(frame: u64) {
    ANIMATED.with(|cache| {
        let mut cache = cache.borrow_mut();
        let mut total = animated_ready_bytes(&cache);
        if total <= ANIMATED_BUDGET_BYTES {
            return;
        }
        let mut aged: Vec<(AnimatedKey, u64, usize)> = cache
            .iter()
            .filter_map(|(key, entry)| match entry {
                AnimatedFrame::Ready(atlas) if atlas.used + 2 < frame => {
                    Some((*key, atlas.used, atlas.bytes))
                }
                _ => None,
            })
            .collect();
        aged.sort_by_key(|(_, used, _)| *used);
        for (key, _, bytes) in aged {
            if total <= ANIMATED_BUDGET_BYTES {
                break;
            }
            if cache.remove(&key).is_some() {
                total = total.saturating_sub(bytes);
            }
        }
    });
}

/// 解码整段动态头像并排进图集（在解码线程里跑）。
fn decode_animated(path: &Path, side: u32) -> Option<AnimatedDecoded> {
    let native = crate::tdlib::media::avatar_video::decode(path, side)?;
    let frames = native.rgba.len() / (side as usize * side as usize * 4);
    if frames == 0 {
        return None;
    }
    let durations_ms = if native.durations_ms.len() == frames {
        native.durations_ms
    } else {
        vec![40; frames]
    };
    let cols = (frames as f64).sqrt().ceil().max(1.0) as u32;
    let rows = (frames as u32).div_ceil(cols.max(1));
    let row_bytes = side as usize * 4;
    let atlas_width = cols as usize * row_bytes;
    let frame_bytes = side as usize * side as usize * 4;
    let mut rgba = vec![0u8; atlas_width * rows as usize * side as usize];
    for index in 0..frames {
        let col = index % cols as usize;
        let row = index / cols as usize;
        let src = &native.rgba[index * frame_bytes..(index + 1) * frame_bytes];
        for line in 0..side as usize {
            let dst_at = (row * side as usize + line) * atlas_width + col * row_bytes;
            let src_at = line * row_bytes;
            rgba[dst_at..dst_at + row_bytes].copy_from_slice(&src[src_at..src_at + row_bytes]);
        }
    }
    let total_ms = durations_ms.iter().map(|ms| f64::from(*ms)).sum();
    if std::env::var_os("TD_TRACE").is_some() {
        eprintln!(
            "[avatar-anim] decoded frames={frames} side={side} total_ms={total_ms:.0} first_durations={:?}",
            &durations_ms.iter().take(6).collect::<Vec<_>>()
        );
    }
    Some(AnimatedDecoded {
        side,
        cols,
        rows,
        durations_ms,
        total_ms,
        rgba,
    })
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
///
/// `file_id` 只是会话内句柄：TDLib 回收后重新分配时，`FILES` 里的旧路径已经属于
/// 另一张照片。用 [FILE_IDS] 里记录的文件身份校验，对不上就当作没有落盘路径。
fn ready_local_path(photo: &AvatarPhoto) -> Option<PathBuf> {
    let stale = STALE.with(|stale| stale.borrow().contains(&photo.file_id));
    let known_path = FILES.with(|files| files.borrow().get(&photo.file_id).cloned());
    let known_identity = FILE_IDS.with(|ids| ids.borrow().get(&photo.file_id).cloned());
    let path_matches = match (known_identity.as_deref(), photo.file_unique_id.as_str()) {
        // 两边都知道文件身份：必须一致，否则这个 file_id 已经被回收给了别的文件。
        (Some(known), current) if !known.is_empty() && !current.is_empty() => known == current,
        // 任一方没有身份信息：只能沿用旧行为，靠路径本身兜底。
        _ => true,
    };
    if path_matches {
        if let Some(path) = known_path {
            return Some(path);
        }
    }
    if stale {
        return None;
    }
    photo.local_path.clone()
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
        entry.file_id = photo.file_id;
        if !photo.file_unique_id.is_empty() {
            entry.unique_id = photo.file_unique_id.clone();
        }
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
                    entry.mini_texture = None;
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
        if schedule_from_local(photo.file_id, &photo.file_unique_id, key, &path, frame) {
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
///
/// **路径变了就立刻丢旧像素**：`entry.textures` 里还是上一份文件的烘焙结果，若等到
/// 后台解码落地才清，中间每一帧 `full_texture()` 都会把那张不相关的旧图原样画出来
/// （后台队列越忙窗口越长，表现为偶发串图）。宁可退回 minithumbnail，也不画旧图。
fn schedule_from_local(file_id: i32, unique_id: &str, key: i64, path: &Path, frame: u64) -> bool {
    // 只有「没有可用像素、不在解码、不在读盘失败冷却期」才需要读盘。
    let need_read = ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut();
        let entry = entries.entry(key).or_default();
        entry.used = frame;
        entry.file_id = file_id;
        if !unique_id.is_empty() {
            entry.unique_id = unique_id.to_owned();
        }
        // 止血：缓存里的像素/贴图已经属于另一份文件时，先立刻作废，再决定要不要重读。
        // 不能等后台解码结果落地才清——中间每一帧 `full_texture()` 都会把旧图原样画出来。
        // 注意 `rgba` 可能已被 `full_texture()` 烘成贴图后仍保留，也可能为空但 `textures`
        // 非空，所以判断依据是 `source` 而不是 `rgba.is_some()`。
        let has_pixels = entry.rgba.is_some() || !entry.textures.is_empty();
        let path_changed = entry.source.as_deref().is_some_and(|source| source != path);
        if has_pixels && path_changed {
            entry.rgba = None;
            entry.source = None;
            entry.textures.clear();
            entry.mini_texture = None;
            entry.mini_failed = false;
            entry.decode_failed = false;
            entry.failed_at = None;
            // 只作废来自旧路径的在飞解码；新路径已经在解码中时保留 pending。
            if entry
                .pending
                .as_deref()
                .is_some_and(|pending| pending != path)
            {
                entry.pending = None;
                DECODING.with(|set| {
                    set.borrow_mut().remove(&key);
                });
            }
        }
        if entry.rgba.is_some() {
            // 已有当前路径的像素：不用重读。
            return false;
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
                    let mut borrowed = entries.borrow_mut();
                    let entry = borrowed.entry(key).or_default();
                    entry.pending = Some(path.to_path_buf());
                    entry.file_id = file_id;
                    if !unique_id.is_empty() {
                        entry.unique_id = unique_id.to_owned();
                    }
                });
            } else {
                // 同一个 key 已有解码在飞（它的结果会被当成旧路径丢掉）：别每帧重复读盘。
                ENTRIES.with(|entries| {
                    let mut borrowed = entries.borrow_mut();
                    let entry = borrowed.entry(key).or_default();
                    entry.failed_at = Some(Instant::now());
                    entry.file_id = file_id;
                    if !unique_id.is_empty() {
                        entry.unique_id = unique_id.to_owned();
                    }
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
    FILE_IDS.with(|ids| ids.borrow_mut().clear());
    REQUESTS.with(|reqs| reqs.borrow_mut().clear());
    REQUESTED.with(|requested| requested.borrow_mut().clear());
    STALE.with(|stale| stale.borrow_mut().clear());
    PHOTO_FULL.with(|aliases| aliases.borrow_mut().clear());
    DECODING.with(|decoding| decoding.borrow_mut().clear());
    // 动态头像的帧图集同样是「当前客户端会话内」的纹理：客户端重建后清掉。
    ANIMATED.with(|cache| cache.borrow_mut().clear());
    ANIMATED_PENDING.with(|slot| *slot.borrow_mut() = None);
    ANIMATED_READY.with(|ready| ready.borrow_mut().clear());
    ANIMATION_SNAPSHOTS.with(|snapshots| snapshots.borrow_mut().clear());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(file_id: i32, unique_id: &str, id: i64) -> AvatarPhoto {
        AvatarPhoto {
            id,
            file_id,
            file_unique_id: unique_id.to_owned(),
            ..AvatarPhoto::default()
        }
    }

    #[test]
    fn cache_key_prefers_stable_unique_id_over_recyclable_file_id() {
        let before = photo(42, "stable-a", 0);
        let reused = photo(42, "stable-b", 0);
        let first = cache_key(&before).expect("key");
        let second = cache_key(&reused).expect("key");
        assert_ne!(
            first, second,
            "同一个 file_id 被回收给新文件后必须落到不同缓存键"
        );
        // 文件 id 换号（重新下载后 TDLib 给新 file_id）但内容没变：仍应命中同一缓存。
        let renamed = photo(77, "stable-a", 0);
        assert_eq!(first, cache_key(&renamed).expect("key"));
    }

    #[test]
    fn cache_key_falls_back_to_file_id_then_photo_id() {
        assert_eq!(cache_key(&photo(42, "", 0)), Some(42));
        assert_eq!(cache_key(&photo(0, "", 99)), Some(-99));
        assert_eq!(cache_key(&photo(0, "", 0)), None);
    }

    #[test]
    fn unique_key_is_stable_negative_and_never_zero() {
        let a = unique_key("photo-a");
        assert_eq!(a, unique_key("photo-a"));
        assert!(a < 0);
        assert_ne!(a, unique_key("photo-b"));
        // 与 file_id 的正数命名空间天然隔离。
        assert_ne!(a, 42);
    }

    #[test]
    fn drop_stale_pixels_clears_old_pixels_immediately_when_path_changed() {
        // 模拟：同一个缓存键上已经有上一份文件的像素，但当前照片的本地路径已经变了。
        let key = unique_key("stable-a");
        ENTRIES.with(|entries| {
            let mut entries = entries.borrow_mut();
            let entry = entries.entry(key).or_default();
            entry.rgba = Some(vec![1, 2, 3, 4]);
            entry.source = Some(PathBuf::from("old.jpg"));
            entry.pending = Some(PathBuf::from("old.jpg"));
            entry.decode_failed = false;
        });
        let current = AvatarPhoto {
            id: 0,
            file_id: 42,
            file_unique_id: "stable-a".to_owned(),
            local_path: Some(PathBuf::from("new.jpg")),
            ..AvatarPhoto::default()
        };
        // 缓存里还有旧像素，而当前文件路径已经变了：必须在绘制前立刻作废。
        assert!(drop_stale_pixels(&current, key));
        ENTRIES.with(|entries| {
            let entries = entries.borrow();
            let entry = entries.get(&key).expect("entry");
            assert!(entry.rgba.is_none());
            assert!(entry.source.is_none());
            assert!(entry.textures.is_empty());
            assert!(entry.mini_texture.is_none());
            assert!(entry.pending.is_none());
        });
    }
}
