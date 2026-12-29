//! Web-aligned download manager panel.
//!
//! 左下角悬浮卡片
//! （默认 384x420，左边 80 / 底边 16），标题栏 + 类型 filter chips + 分组列表。
//! 数据只来自 RequestQueue::snapshot：不编造字节数、速度、进度或已完成文件。
//! 调度器没有暂停能力，所以这里不画 暂停按钮，也不显示「已暂停」分区。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2,
};

use serde_json::Value;

use crate::theme;
use crate::ui::components::context_menu::{ContextMenu, Menu, MenuItem};
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;

const PANEL_WIDTH: f32 = 384.0;
const PANEL_HEIGHT: f32 = 460.0;
/// 面板可拖到的最小尺寸（样有下限，避免拖成一条线）。
const PANEL_MIN_WIDTH: f32 = 288.0;
const PANEL_MIN_HEIGHT: f32 = 320.0;
/// 右下角缩放热区边长（resize 把手 16px）。
const GRIP_SIZE: f32 = 16.0;
const PANEL_LEFT: f32 = 80.0;
const PANEL_BOTTOM: f32 = 16.0;
const HEADER_HEIGHT: f32 = 60.0;
const SEARCH_HEIGHT: f32 = 44.0;
const CHIPS_HEIGHT: f32 = 38.0;
const ROW_HEIGHT: f32 = 74.0;
const ROW_PAD: f32 = 16.0;

/// 本地副本丢失时的行内文案。的下载管理器（DownloadsPopup /
/// FileDownloadCell）没有这个状态，按 AGENTS §5.2「 无对应界面时使用
/// 自有 key」登记，译文在 assets/lang/own.json。
const MISSING_FILE_TEXT: &str = "own.downloads.file_deleted";

/// 本地文件存在性缓存的有效期（秒）。
///
/// `Path::is_file()` 是一次系统调用（stat），而且发生在 UI 线程上。下载管理器一屏
/// 十几行，滚动时每帧每行各来一次就是每秒几百上千次 stat；文件在慢盘 / 网络盘/
/// OneDrive 这类按需拉取的位置上，单次 stat 就能到毫秒级，直接掉帧。
/// 1 秒的 TTL 足够让「用户刚在文件管理器里删掉文件」在下一拍就翻牌，又把 stat
/// 次数压到每行每秒最多 1 次。
const PRESENCE_TTL: f64 = 1.0;
/// 每帧最多发起的 stat 次数（缓存未命中的行）。
///
/// 与 `components/sticker.rs` 的 `FrameBudget` 同一个思路：一次滚动可能露出十几行
/// 全新条目，若在这一帧里全查一遍，首帧就是十几 ~ 几十次系统调用；超预算的行先按
/// 「正常」画、下一帧再翻牌（见 [cached_file_exists]）。晚一帧的感叹号好过掉一帧。
const MAX_PRESENCE_CHECKS_PER_FRAME: usize = 8;
/// 缓存条目上限：滚过很长的历史后按过期时间淘汰，内存不随条目数无界增长。
const PRESENCE_CACHE_LIMIT: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadStatus {
    Pending,
    Active,
    /// 用户在面板里按了暂停（TDLib `toggleDownloadIsPaused`）。
    Paused,
    /// 正在上传（本进程刚发出的附件）。
    Uploading,
    /// 上传完成（TDLib 已确认远端副本可用）。
    Uploaded,
    Completed,
    Failed,
}

impl DownloadStatus {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "pending" | "queued" | "waiting" => Some(Self::Pending),
            "active" | "downloading" => Some(Self::Active),
            "paused" => Some(Self::Paused),
            "completed" | "complete" | "done" => Some(Self::Completed),
            "failed" | "error" => Some(Self::Failed),
            // 上传状态（TDLib remote.is_uploading_active / is_uploading_completed）。
            "uploading" => Some(Self::Uploading),
            "uploaded" => Some(Self::Uploaded),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct DownloadItem {
    pub file_id: i32,
    pub status: DownloadStatus,
    pub file_name: String,
    pub size: i64,
    pub downloaded: i64,
    pub speed: f64,
    pub path: Option<PathBuf>,
    pub attempts: u32,
    pub ready_at: f64,
    /// 这条是上传任务（面板里走「上传中 / 已上传」分区与绿色进度条）。
    pub is_upload: bool,
    /// 上传目标会话标题（上传行没有下载那样的来源信息）。
    pub chat_title: String,
}

impl DownloadItem {
    fn from_value(value: &Value) -> Option<Self> {
        let file_id = i64_field(value, "file_id")? as i32;
        if file_id <= 0 {
            return None;
        }
        let status = value
            .get("status")
            .and_then(Value::as_str)
            .and_then(DownloadStatus::parse)?;
        let path = value
            .get("path")
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        let file_name = value
            .get("file_name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                path.as_ref()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| format!("file_{file_id}"));
        Some(Self {
            file_id,
            status,
            file_name,
            size: i64_field(value, "size").unwrap_or_default().max(0),
            downloaded: i64_field(value, "downloaded").unwrap_or_default().max(0),
            speed: value
                .get("speed")
                .and_then(Value::as_f64)
                .unwrap_or_default()
                .max(0.0),
            path,
            attempts: i64_field(value, "attempts").unwrap_or_default().max(0) as u32,
            ready_at: value
                .get("ready_at")
                .and_then(Value::as_f64)
                .unwrap_or_default(),
            is_upload: value
                .get("is_upload")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            chat_title: value
                .get("chat_title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        })
    }

    /// None 表示总大小未知：此时 UI 不能画百分比或进度条。
    pub fn progress(&self) -> Option<f32> {
        match self.status {
            DownloadStatus::Completed | DownloadStatus::Uploaded => Some(1.0),
            _ if self.size > 0 => Some((self.downloaded as f32 / self.size as f32).clamp(0.0, 1.0)),
            _ => None,
        }
    }

    fn kind(&self) -> FileKind {
        FileKind::of(&self.file_name)
    }

    /// 本地副本是否已经不在。
    ///
    /// 判定规则见 [copy_missing]；存在性查询走带 TTL 缓存与每帧预算的
    /// [cached_file_exists]——**不要**在这里直接 `is_file()`（理由见那两条常量的注释）。
    fn copy_missing(&self, ctx: &egui::Context, now: f64) -> bool {
        copy_missing(self.status, self.path.as_deref(), |path| {
            // 本帧的 stat 预算已经用完、这条又没有旧值：先按「还在」画。
            // cache 内部已经 request_repaint，下一帧就能给出真实结果。
            cached_file_exists(ctx, self.file_id, path, now).unwrap_or(true)
        })
    }
}

/// 「本地副本已丢失」的判定：只有 [DownloadStatus::Completed] / [DownloadStatus::Uploaded]
/// （两种都表示「这台机器上已经有这份文件」）才可能丢失，并且必须登记过路径。
///
/// 上传条目的 `path` 通常是 `None`（只发出去、本地没有副本语义）——没有副本就
/// 谈不上「被删除」，不能按缺失画。进行中 / 排队 / 暂停 / 失败同理：它们本来就没有
/// 完整文件。
///
/// 纯函数：存在性由调用方查询后经 `exists` 传入，判定本身不碰文件系统，四种情况
/// （存在 / 不存在 / 上传无 path / 进行中）都能直接单测。
fn copy_missing(
    status: DownloadStatus,
    path: Option<&Path>,
    exists: impl FnOnce(&Path) -> bool,
) -> bool {
    match (status, path) {
        (DownloadStatus::Completed | DownloadStatus::Uploaded, Some(path)) => !exists(path),
        _ => false,
    }
}

/// 存在性查询缓存 + 本帧 stat 预算（UI 线程一份，所有行共享）。
#[derive(Default)]
struct PresenceCache {
    /// `(file_id, path)` → `(是否存在, 查询时刻)`。
    ///
    /// key 带上 file_id：同一条路径可能被不同条目引用（转发同一个文件、上传后再出现
    /// 在下载列表），按条目各自计时，一方被移出列表也不会把另一方带到过期。
    entries: HashMap<(i32, PathBuf), (bool, f64)>,
    /// 上一次统计预算的帧号。
    frame: u64,
    /// 本帧已经发起的 stat 次数。
    checks: usize,
}

thread_local! {
    /// 缓存与预算都只在 UI 线程用，按线程放一份即可（同 sticker 的 FRAME_BUDGET）。
    static PRESENCE: RefCell<PresenceCache> = RefCell::new(PresenceCache::default());
}

/// 带 TTL + 每帧预算的文件存在性查询。
///
/// 返回值：
/// - `Some(true / false)`：TTL 内的缓存命中，或者刚在本帧预算内查完；
/// - `None`：本帧 stat 预算已用完、且这一条连旧值都没有。调用方先按「存在」画，
///   下一帧再来（函数内部已经 [egui::Context::request_repaint]）。
fn cached_file_exists(ctx: &egui::Context, file_id: i32, path: &Path, now: f64) -> Option<bool> {
    PRESENCE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let frame = ctx.cumulative_frame_nr();
        if cache.frame != frame {
            cache.frame = frame;
            cache.checks = 0;
        }
        let key = (file_id, path.to_path_buf());
        if let Some((exists, checked_at)) = cache.entries.get(&key) {
            if now - *checked_at < PRESENCE_TTL {
                return Some(*exists);
            }
        }
        // 本帧预算用完：过期的旧值先用着（省得同一行在「缺失 / 正常」之间来回闪），
        // 连旧值都没有才交给下一帧。
        if cache.checks >= MAX_PRESENCE_CHECKS_PER_FRAME {
            ctx.request_repaint();
            return cache.entries.get(&key).map(|(exists, _)| *exists);
        }
        cache.checks += 1;
        let exists = path.is_file();
        if cache.entries.len() >= PRESENCE_CACHE_LIMIT {
            // 先扔过期项（滚过很长一段历史后大部分都已过期）；仍然满就整体清空，
            // 代价只是下一帧重查一屏可见行。
            cache
                .entries
                .retain(|_, (_, checked_at)| now - *checked_at < PRESENCE_TTL * 4.0);
            if cache.entries.len() >= PRESENCE_CACHE_LIMIT {
                cache.entries.clear();
            }
        }
        cache.entries.insert(key, (exists, now));
        Some(exists)
    })
}

#[derive(Clone, Debug, Default)]
pub struct DownloadsSnapshot {
    pub items: Vec<DownloadItem>,
    /// 上传任务（面板的「正在上传 / 已上传」分区）。
    pub uploads: Vec<DownloadItem>,
    pub pending: usize,
    pub active: usize,
    pub completed: usize,
    pub sent_total: u64,
}

impl DownloadsSnapshot {
    pub fn from_value(value: &Value) -> Self {
        let items = value
            .get("download_items")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(DownloadItem::from_value)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let has_items = value
            .get("download_items")
            .and_then(Value::as_array)
            .is_some();
        let pending = if has_items {
            items
                .iter()
                .filter(|item| item.status == DownloadStatus::Pending)
                .count()
        } else {
            usize_field(value, "download_pending")
        };
        let active = if has_items {
            items
                .iter()
                .filter(|item| item.status == DownloadStatus::Active)
                .count()
        } else {
            usize_field(value, "download_active")
        };
        let completed = if has_items {
            items
                .iter()
                .filter(|item| item.status == DownloadStatus::Completed)
                .count()
        } else {
            usize_field(value, "download_completed_total")
        };
        let uploads = value
            .get("upload_items")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(DownloadItem::from_value)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Self {
            items,
            uploads,
            pending,
            active,
            completed,
            sent_total: value
                .get("sent_total")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum DownloadAction {
    Cancel(i32),
    Retry(i32),
    Open(PathBuf),
    /// 只从「最近完成」列表移除，不删本地文件。
    DismissCompleted(i32),
    /// 清空「最近完成」列表。
    ClearCompleted,
    /// 取消全部排队 / 进行中的下载。
    CancelAll,
    /// 暂停一个正在下载的文件。
    Pause(i32),
    /// 继续一个已暂停的文件。
    Resume(i32),
    /// 在系统文件管理器里定位本地文件。
    Reveal(PathBuf),
    /// 从面板移出一条上传记录（TDLib 没有取消上传的 API，只删展示）。
    DismissUpload(i32),
}

/// 下载分组：顶部单选分组栏、行内图标/配色与移动端页面共用同一份语义。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DownloadGroup {
    #[default]
    All,
    Image,
    Video,
    Audio,
    File,
}

impl DownloadGroup {
    pub const ALL: [Self; 5] = [Self::All, Self::Image, Self::Video, Self::Audio, Self::File];

    pub fn of(name: &str) -> Self {
        let extension = Path::new(name)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        match extension.as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "heic" | "avif" | "svg" => {
                Self::Image
            }
            "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "ts" => Self::Video,
            "mp3" | "m4a" | "aac" | "ogg" | "wav" | "flac" | "opus" => Self::Audio,
            _ => Self::File,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "AllTopicsShort",
            Self::Image => "AttachPhoto",
            Self::Video => "AttachVideo",
            Self::Audio => "AttachMusic",
            Self::File => "FilesDataUsage",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::All => Icon::LayoutGrid,
            Self::Image => Icon::Image,
            Self::Video => Icon::Video,
            Self::Audio => Icon::Music,
            Self::File => Icon::FileText,
        }
    }

    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }

    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|group| *group == self)
            .unwrap_or_default()
    }

    pub fn matches_file_name(self, name: &str) -> bool {
        self == Self::All || self == Self::of(name)
    }

    fn matches(self, item: &DownloadItem) -> bool {
        self.matches_file_name(&item.file_name)
    }

    fn matches_query(self, item: &DownloadItem, query: &str) -> bool {
        if !self.matches(item) {
            return false;
        }
        let query = query.trim().to_lowercase();
        query.is_empty() || item.file_name.to_lowercase().contains(&query)
    }

}

/// 行内类型徽标只表示真实文件类型，因此「全部」不是行类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileKind {
    Image,
    Video,
    Audio,
    File,
}

impl FileKind {
    fn of(name: &str) -> Self {
        match DownloadGroup::of(name) {
            DownloadGroup::Image => Self::Image,
            DownloadGroup::Video => Self::Video,
            DownloadGroup::Audio => Self::Audio,
            DownloadGroup::All | DownloadGroup::File => Self::File,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Image => "AttachPhoto",
            Self::Video => "AttachVideo",
            Self::Audio => "AttachMusic",
            Self::File => "FilesDataUsage",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Image => Icon::Image,
            Self::Video => Icon::Video,
            Self::Audio => Icon::Music,
            Self::File => Icon::FileText,
        }
    }

    /// 图标底色 / 图标色：DownloadRow 的 purple / pink / orange / blue 档。
    fn colors(self) -> (Color32, Color32) {
        let dark = theme::is_dark();
        match self {
            Self::Image => (
                if dark {
                    Color32::from_rgb(0x3b, 0x07, 0x64)
                } else {
                    Color32::from_rgb(0xf3, 0xe8, 0xff)
                },
                Color32::from_rgb(0xa8, 0x55, 0xf7),
            ),
            Self::Video => (
                if dark {
                    Color32::from_rgb(0x50, 0x07, 0x24)
                } else {
                    Color32::from_rgb(0xfc, 0xe7, 0xf3)
                },
                Color32::from_rgb(0xec, 0x48, 0x99),
            ),
            Self::Audio => (
                if dark {
                    Color32::from_rgb(0x43, 0x14, 0x07)
                } else {
                    Color32::from_rgb(0xff, 0xed, 0xd5)
                },
                Color32::from_rgb(0xf9, 0x73, 0x16),
            ),
            Self::File => (
                if dark {
                    Color32::from_rgb(0x17, 0x25, 0x54)
                } else {
                    Color32::from_rgb(0xdb, 0xea, 0xfe)
                },
                Color32::from_rgb(0x3b, 0x82, 0xf6),
            ),
        }
    }
}

#[derive(Clone, Debug)]
struct PanelState {
    /// 顶部单选分组，默认「全部」。
    group: DownloadGroup,
    /// 按文件名搜索下载与上传记录。
    query: String,
    menu_open: bool,
    /// 用户拖拽后的面板尺寸（localStorage 记忆）。
    size: Vec2,
}

impl Default for PanelState {
    fn default() -> Self {
        Self {
            group: DownloadGroup::All,
            query: String::new(),
            menu_open: false,
            size: Vec2::new(PANEL_WIDTH, PANEL_HEIGHT),
        }
    }
}

pub struct PanelOutcome {
    pub actions: Vec<DownloadAction>,
    pub close: bool,
}

fn i64_field(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.parse::<i64>().ok()))
    })
}

fn usize_field(value: &Value, key: &str) -> usize {
    i64_field(value, key).unwrap_or_default().max(0) as usize
}

/// formatSize：B 不带小数，其余保留 1 位。
fn format_size(bytes: i64) -> String {
    if bytes <= 0 {
        return "0 B".to_owned();
    }
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// 行副标题（第二行）：上传 / 下载 / 排队 / 失败 / 已完成各一条。
/// `missing` 为真时整行只给「该文件已被删除」——大小、进度、来源都没有意义了。
fn detail_line(item: &DownloadItem, now: f64, missing: bool) -> String {
    if missing {
        return crate::i18n::tr_owned(MISSING_FILE_TEXT);
    }
    if item.is_upload {
        let uploaded = format_size(item.downloaded.max(0));
        let size = if item.size > 0 {
            format_size(item.size)
        } else {
            crate::i18n::tr_owned("own.legacy.unknown_size")
        };
        let progress = if item.status == DownloadStatus::Uploaded {
            crate::i18n::tr_owned("own.legacy.uploaded_size").replace("{size}", &size)
        } else if item.speed > 0.0 {
            format!(
                "{uploaded} / {size} · {}/s",
                format_size(item.speed.round() as i64)
            )
        } else {
            format!("{uploaded} / {size}")
        };
        // 上传行的来源就是目标会话（上传前 App 已按 chat 标题登记）。
        if item.chat_title.is_empty() {
            return progress;
        }
        return format!("{} · {progress}", item.chat_title);
    }
    match item.status {
        DownloadStatus::Active => {
            let downloaded = format_size(item.downloaded);
            let size = if item.size > 0 {
                format_size(item.size)
            } else {
                crate::i18n::tr_owned("own.legacy.unknown_size")
            };
            if item.speed > 0.0 {
                format!(
                    "{downloaded} / {size} · {}/s",
                    format_size(item.speed.round() as i64)
                )
            } else {
                format!("{downloaded} / {size}")
            }
        }
        DownloadStatus::Pending if item.attempts > 0 && item.ready_at > now => {
            crate::i18n::tr_owned("own.legacy.retrying_in_s").replacen(
                "{}",
                &((item.ready_at - now).ceil() as i64).to_string(),
                1,
            )
        }
        DownloadStatus::Pending => {
            if item.size > 0 {
                crate::i18n::tr_owned("own.legacy.queued_2").replacen(
                    "{}",
                    &format_size(item.size),
                    1,
                )
            } else {
                crate::i18n::tr_owned("own.legacy.queued")
            }
        }
        DownloadStatus::Paused => {
            let downloaded = format_size(item.downloaded);
            let size = if item.size > 0 {
                format_size(item.size)
            } else {
                crate::i18n::tr_owned("own.legacy.unknown_size")
            };
            crate::i18n::tr_owned("own.legacy.paused_downloaded_size")
                .replace("{downloaded}", &downloaded)
                .replace("{size}", &size)
        }
        DownloadStatus::Failed => crate::i18n::tr_owned("own.legacy.attempt_failed").replacen(
            "{}",
            &item.attempts.max(1).to_string(),
            1,
        ),
        // 文件是否还在由调用方按 [cached_file_exists] 的判定走上面的 missing 分支；
        // 这里只管大小，不再各自 stat 一次。
        DownloadStatus::Completed => format_size(item.size),
        // 上传状态在上面按 is_upload 提前返回；这里只为让 match 完整。
        DownloadStatus::Uploading | DownloadStatus::Uploaded => String::new(),
    }
}

/// 上传进度条颜色。
const UPLOAD_GREEN: Color32 = Color32::from_rgb(0x10, 0xb9, 0x81);

/// 右下角缩放手柄：三条 45° 斜线（resize 把手一致）。
/// 悬停 / 拖拽时用主题色，否则用很浅的分隔色，避免抢面板内容的注意力。
fn paint_resize_grip(ui: &Ui, rect: Rect, active: bool) {
    // 颜色：悬停 / 拖拽用品牌色，静止态用比 faint 略深一档的灰，
    // 太淡的把手实际看不见（用户根本不知道这里能拖）。
    let color = if active {
        theme::brand()
    } else if theme::is_dark() {
        Color32::from_rgb(0x6b, 0x72, 0x80)
    } else {
        Color32::from_rgb(0x9c, 0xa3, 0xaf)
    };
    let stroke = Stroke::new(1.4, color);
    // 把手整体内缩 3pt：贴着圆角画会被面板的圆角裁掉一半。
    for index in 0..3 {
        let offset = 5.0 + index as f32 * 4.0;
        let from = Pos2::new(rect.right() - offset - 2.0, rect.bottom() - 4.0);
        let to = Pos2::new(rect.right() - 4.0, rect.bottom() - offset - 2.0);
        ui.painter().line_segment([from, to], stroke);
    }
}

/// 进度条底槽：`bg-gray-200 dark:bg-gray-700`。
fn progress_track() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x37, 0x41, 0x51)
    } else {
        Color32::from_rgb(0xe5, 0xe7, 0xeb)
    }
}

/// 行 hover 底色：`hover:bg-gray-50 dark:hover:bg-gray-800`。
fn row_hover() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x2f, 0x32, 0x38)
    } else {
        Color32::from_rgb(0xf7, 0xf8, 0xfa)
    }
}

/// filter chip 配色：浅色 `bg-blue-50 / bg-gray-50`、深色 `bg-blue-900/40 / bg-gray-800`。
fn chip_palette(selected: bool) -> (Color32, Color32, Color32) {
    if theme::is_dark() {
        if selected {
            (
                Color32::from_rgba_unmultiplied(0x1e, 0x3a, 0x8a, 110),
                Color32::from_rgb(0x93, 0xc5, 0xfd),
                Color32::from_rgb(0x1e, 0x40, 0xaf),
            )
        } else {
            (
                Color32::from_rgb(0x1f, 0x29, 0x37),
                Color32::from_rgb(0x9c, 0xa3, 0xaf),
                Color32::from_rgb(0x37, 0x41, 0x51),
            )
        }
    } else if selected {
        (
            Color32::from_rgb(0xef, 0xf6, 0xff),
            Color32::from_rgb(0x25, 0x63, 0xeb),
            Color32::from_rgb(0x93, 0xc5, 0xfd),
        )
    } else {
        (
            Color32::from_rgb(0xf9, 0xfa, 0xfb),
            Color32::from_rgb(0x6b, 0x72, 0x80),
            Color32::from_rgb(0xe5, 0xe7, 0xeb),
        )
    }
}

/// 文件名中间省略：保留扩展名，正文 60% 头 / 40% 尾。
fn middle_ellipsis(ui: &Ui, name: &str, size: f32, max_w: f32) -> String {
    if text_width(ui, name, size) <= max_w {
        return name.to_owned();
    }
    let dot = name.rfind('.');
    let (body, ext) = match dot {
        Some(index) if index > 0 && name.len() - index <= 8 => (&name[..index], &name[index..]),
        _ => (name, ""),
    };
    let budget = max_w - text_width(ui, "..", size) - text_width(ui, ext, size);
    if budget <= 0.0 {
        return format!("..{ext}");
    }
    let chars: Vec<char> = body.chars().collect();
    let total = text_width(ui, body, size).max(1.0);
    let mut count =
        (((budget / total) * chars.len() as f32).floor() as usize).clamp(1, chars.len());
    loop {
        let mut head = ((count as f32) * 0.6).round().max(1.0) as usize;
        head = head.min(count);
        let tail = count - head;
        let head_part: String = chars[..head].iter().collect();
        let tail_part: String = if tail > 0 {
            chars[chars.len() - tail..].iter().collect()
        } else {
            String::new()
        };
        let candidate = format!("{head_part}..{tail_part}{ext}");
        if text_width(ui, &candidate, size) <= max_w || count <= 1 {
            return candidate;
        }
        count -= 1;
    }
}

fn paint_truncated(ui: &Ui, pos: Pos2, text: &str, size: f32, color: Color32, max_w: f32) {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w.max(8.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(pos, galley, color);
}

fn text_width(ui: &Ui, text: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            FontId::proportional(size),
            theme::text_primary(),
        )
        .size()
        .x
}

fn round_icon_button(ui: &mut Ui, rect: Rect, id: egui::Id, icon: Icon, tint: Color32) -> bool {
    let response = ui.interact(rect, id, Sense::click());
    let color = if response.hovered() {
        ui.painter()
            .circle_filled(rect.center(), rect.width() * 0.5, theme::hover_bg());
        theme::text_primary()
    } else {
        tint
    };
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
        color,
    );
    response.clicked()
}

fn search_field(ui: &mut Ui, rect: Rect, query: &mut String) {
    let radius = rect.height() * 0.5;
    widgets::top_bar_shadow(ui, rect, radius);
    ui.painter()
        .rect_filled(rect, radius, theme::glass_surface());
    ui.painter().rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, theme::list_selected_border()),
        egui::StrokeKind::Inside,
    );
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 14.0 + 7.0, rect.center().y),
        Vec2::splat(14.0),
    );
    icons::paint(ui, Icon::Search, icon_rect, theme::text_faint());

    let has_query = !query.is_empty();
    let clear_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 14.0, rect.center().y),
        Vec2::splat(24.0),
    );
    let clear_clicked = if has_query {
        let response = ui.interact(
            clear_rect,
            ui.scope_id().with("download_search_clear"),
            Sense::click(),
        );
        if response.hovered() {
            ui.painter()
                .circle_filled(clear_rect.center(), 12.0, theme::hover_bg());
        }
        icons::paint(ui, Icon::Close, clear_rect.shrink(6.0), theme::text_muted());
        response.clicked()
    } else {
        false
    };
    let edit_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 36.0, rect.top() + 2.0),
        Pos2::new(
            rect.right() - if has_query { 34.0 } else { 12.0 },
            rect.bottom() - 2.0,
        ),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(edit_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.add(
        egui::TextEdit::singleline(query)
            .id_salt("downloads_search_input")
            .frame(egui::Frame::NONE)
            .hint_text(
                egui::RichText::new(crate::i18n::tr_owned("Search")).color(theme::text_faint()),
            )
            .font(FontId::proportional(12.0))
            .desired_width(edit_rect.width()),
    );
    if clear_clicked {
        query.clear();
    }
    if has_query && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
        query.clear();
    }
}

fn menu_item(
    ui: &mut Ui,
    width: f32,
    icon: Icon,
    label: &str,
    danger: bool,
    enabled: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    if response.hovered() && enabled {
        ui.painter().rect_filled(rect, 0.0, theme::list_hover());
    }
    let color = if !enabled {
        theme::text_faint()
    } else if danger {
        Color32::from_rgb(0xef, 0x44, 0x44)
    } else {
        theme::text_primary()
    };
    icons::paint(
        ui,
        icon,
        Rect::from_min_size(
            Pos2::new(rect.left() + 14.0, rect.center().y - 8.0),
            Vec2::splat(16.0),
        ),
        color,
    );
    widgets::text(
        ui,
        Pos2::new(rect.left() + 40.0, rect.center().y - 8.0),
        label,
        13.0,
        color,
    );
    enabled && response.clicked()
}

fn action_button(ui: &mut Ui, rect: Rect, id: egui::Id, icon: Icon, tint: Color32) -> bool {
    let response = ui.interact(rect, id, Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 8.0, theme::hover_bg());
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
        tint,
    );
    response.clicked()
}

fn type_chip(ui: &Ui, pos: Pos2, kind: FileKind) {
    let (_, color) = kind.colors();
    let label = crate::i18n::tr_owned(kind.label());
    let width = text_width(ui, &label, 10.0) + 10.0;
    let rect = Rect::from_min_size(pos, Vec2::new(width, 16.0));
    ui.painter().rect_filled(
        rect,
        4.0,
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 34),
    );
    ui.painter().text(
        Pos2::new(rect.center().x, rect.top() + 2.0),
        Align2::CENTER_TOP,
        label,
        FontId::proportional(10.0),
        color,
    );
}

fn download_row(
    ui: &mut Ui,
    item: &DownloadItem,
    now: f64,
    menu: &mut DownloadMenu,
) -> Option<DownloadAction> {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, ROW_HEIGHT), Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.painter().rect_filled(rect, 0.0, row_hover());
    }

    let kind = item.kind();
    let (icon_bg, icon_fg) = kind.colors();
    let icon_rect = Rect::from_min_size(
        Pos2::new(rect.left() + ROW_PAD, rect.center().y - 22.0),
        Vec2::splat(44.0),
    );
    ui.painter().rect_filled(icon_rect, 8.0, icon_bg);
    icons::paint(ui, kind.icon(), icon_rect.shrink(12.0), icon_fg);

    let completed = matches!(
        item.status,
        DownloadStatus::Completed | DownloadStatus::Uploaded
    );
    // 每行只判定一次：文件名旁的感叹号、副标题文案、右键菜单、点击打开都按这一份
    // 结果走，避免同一行两处得出不同结论（也避免一行查两次）。
    let missing = item.copy_missing(ui.ctx(), now);
    // 缺失行的文件名右侧要放感叹号，名字的可用宽度先扣掉图标位，否则长名字会把
    // 图标顶到内容区右边界之外，看起来像「什么都没显示」。
    let name_budget = if missing { 18.0 } else { 0.0 };
    let action_count = if hovered {
        match item.status {
            DownloadStatus::Failed | DownloadStatus::Active | DownloadStatus::Paused => 2,
            _ => 1,
        }
    } else {
        0
    };
    let actions_width = action_count as f32 * 30.0;
    let percent_right = rect.right() - ROW_PAD - actions_width;
    let content_left = icon_rect.right() + 12.0;
    let content_right = (percent_right - 8.0).max(content_left + 24.0);

    let name_width = content_right - content_left;
    let display_name = middle_ellipsis(
        ui,
        &item.file_name,
        14.0,
        (name_width - name_budget).max(16.0),
    );
    paint_truncated(
        ui,
        Pos2::new(content_left, rect.top() + 10.0),
        &display_name,
        14.0,
        theme::text_primary(),
        name_width - name_budget,
    );
    if missing {
        // 感叹号紧贴文件名右端（名字是单行截断，正常情况不会顶到图标位）。
        let drawn = text_width(ui, &display_name, 14.0);
        icons::paint(
            ui,
            Icon::AlertTriangle,
            Rect::from_min_size(
                Pos2::new(content_left + drawn + 5.0, rect.top() + 11.0),
                Vec2::splat(13.0),
            ),
            theme::warning(),
        );
    }

    let tag_pos = Pos2::new(content_left, rect.top() + 33.0);
    type_chip(ui, tag_pos, kind);
    let tag_label = crate::i18n::tr_owned(kind.label());
    let tag_w = text_width(ui, &tag_label, 10.0) + 16.0;
    paint_truncated(
        ui,
        Pos2::new(content_left + tag_w, rect.top() + 35.0),
        &detail_line(item, now, missing),
        11.5,
        if missing {
            theme::warning()
        } else {
            theme::text_faint()
        },
        (content_right - content_left - tag_w).max(12.0),
    );

    if !completed {
        if let Some(progress) = item.progress() {
            let track = Rect::from_min_size(
                Pos2::new(content_left, rect.top() + 56.0),
                Vec2::new((content_right - content_left).max(24.0), 6.0),
            );
            ui.painter().rect_filled(track, 3.0, progress_track());
            let fill = Rect::from_min_size(
                track.min,
                Vec2::new(track.width() * progress, track.height()),
            );
            // 上传用绿色进度条。
            let bar = if item.is_upload {
                UPLOAD_GREEN
            } else {
                theme::brand()
            };
            ui.painter().rect_filled(fill, 3.0, bar);
            let percent = format!("{:.0}%", progress * 100.0);
            ui.painter().text(
                Pos2::new(percent_right - 4.0, rect.center().y),
                Align2::RIGHT_CENTER,
                percent,
                FontId::proportional(11.5),
                theme::text_faint(),
            );
        }
    }

    let mut action = None;
    if hovered {
        let mut x = rect.right() - ROW_PAD - 28.0;
        let y = rect.center().y - 14.0;
        let button = |x: f32| Rect::from_min_size(Pos2::new(x, y), Vec2::splat(28.0));
        match item.status {
            DownloadStatus::Failed => {
                if action_button(
                    ui,
                    button(x),
                    ui.scope_id().with(("dl_cancel", item.file_id)),
                    Icon::Close,
                    theme::text_muted(),
                ) {
                    action = Some(DownloadAction::Cancel(item.file_id));
                }
                x -= 30.0;
                if action_button(
                    ui,
                    button(x),
                    ui.scope_id().with(("dl_retry", item.file_id)),
                    Icon::RotateCcw,
                    theme::text_muted(),
                ) {
                    action = Some(DownloadAction::Retry(item.file_id));
                }
            }
            DownloadStatus::Completed => {
                if action_button(
                    ui,
                    button(x),
                    ui.scope_id().with(("dl_dismiss", item.file_id)),
                    Icon::Close,
                    theme::text_muted(),
                ) {
                    action = Some(DownloadAction::DismissCompleted(item.file_id));
                }
            }
            DownloadStatus::Active => {
                if action_button(
                    ui,
                    button(x),
                    ui.scope_id().with(("dl_cancel", item.file_id)),
                    Icon::Close,
                    theme::text_muted(),
                ) {
                    action = Some(DownloadAction::Cancel(item.file_id));
                }
                x -= 30.0;
                if action_button(
                    ui,
                    button(x),
                    ui.scope_id().with(("dl_pause", item.file_id)),
                    Icon::Pause,
                    theme::text_muted(),
                ) {
                    action = Some(DownloadAction::Pause(item.file_id));
                }
            }
            DownloadStatus::Paused => {
                if action_button(
                    ui,
                    button(x),
                    ui.scope_id().with(("dl_cancel", item.file_id)),
                    Icon::Close,
                    theme::text_muted(),
                ) {
                    action = Some(DownloadAction::Cancel(item.file_id));
                }
                x -= 30.0;
                if action_button(
                    ui,
                    button(x),
                    ui.scope_id().with(("dl_resume", item.file_id)),
                    Icon::Play,
                    theme::text_muted(),
                ) {
                    action = Some(DownloadAction::Resume(item.file_id));
                }
            }
            // 上传：TDLib 没有取消上传的 API，只给「移出列表」。
            DownloadStatus::Uploading | DownloadStatus::Uploaded => {
                if action_button(
                    ui,
                    button(x),
                    ui.scope_id().with(("dl_dismiss_upload", item.file_id)),
                    Icon::Close,
                    theme::text_muted(),
                ) {
                    action = Some(DownloadAction::DismissUpload(item.file_id));
                }
            }
            _ => {
                if action_button(
                    ui,
                    button(x),
                    ui.scope_id().with(("dl_cancel", item.file_id)),
                    Icon::Close,
                    theme::text_muted(),
                ) {
                    action = Some(DownloadAction::Cancel(item.file_id));
                }
            }
        }
    }

    if let Some(position) =
        crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &response)
    {
        menu.open(ui.ctx(), item, position, missing);
    }

    // 本地副本已经不在的条目点了也打不开：不当「假按钮」用（V2），
    // 它自己的状态已经在行上写清楚了。
    if action.is_none() && response.clicked() && completed && !missing {
        if let Some(path) = item.path.as_ref() {
            action = Some(DownloadAction::Open(path.clone()));
        }
    }
    action
}

fn section_header(ui: &mut Ui, label: &str, count: Option<usize>) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(rect.left() + ROW_PAD, rect.top() + 7.0),
        label,
        12.0,
        theme::text_faint(),
    );
    if let Some(count) = count {
        let offset = text_width(ui, label, 12.0) + 6.0;
        widgets::text(
            ui,
            Pos2::new(rect.left() + ROW_PAD + offset, rect.top() + 7.0),
            &count.to_string(),
            12.0,
            theme::text_faint(),
        );
    }
}

fn empty_state(ui: &mut Ui, height: f32, filtered: bool) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), height.max(220.0)),
        Sense::hover(),
    );
    let center = rect.center();
    let icon_rect = Rect::from_center_size(center - Vec2::new(0.0, 40.0), Vec2::splat(64.0));
    icons::paint(ui, Icon::Download, icon_rect, theme::text_faint());
    // 原文保持 key / 中文常量，绘制时统一走 tr_owned（避免翻译两次）。
    let title = if filtered {
        "own.downloads.no_matching"
    } else {
        "own.common.no_download_tasks"
    };
    let subtitle = if filtered {
        "own.legacy.try_a_different_type_filter"
    } else {
        "own.legacy.downloaded_files_will_appear_here"
    };
    let title_galley = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned(title),
        FontId::proportional(14.0),
        theme::text_muted(),
    );
    ui.painter().galley(
        Pos2::new(center.x - title_galley.size().x * 0.5, center.y + 2.0),
        title_galley,
        theme::text_muted(),
    );
    let subtitle_galley = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned(subtitle),
        FontId::proportional(11.5),
        theme::text_faint(),
    );
    ui.painter().galley(
        Pos2::new(center.x - subtitle_galley.size().x * 0.5, center.y + 26.0),
        subtitle_galley,
        theme::text_faint(),
    );
}

/// 仅调试截图用的示例数据（TD_DOWNLOADS_DEMO=1）。release 构建里不存在。
#[cfg(debug_assertions)]
pub fn debug_demo_snapshot() -> Option<DownloadsSnapshot> {
    if std::env::var_os("TD_DOWNLOADS_DEMO").is_none() {
        return None;
    }
    let exe = std::env::current_exe().ok();
    let item = |file_id: i32,
                status: DownloadStatus,
                file_name: &str,
                size: i64,
                downloaded: i64,
                speed: f64,
                path: Option<PathBuf>,
                attempts: u32,
                ready_at: f64| DownloadItem {
        file_id,
        status,
        file_name: file_name.to_owned(),
        size,
        downloaded,
        speed,
        path,
        attempts,
        ready_at,
        is_upload: false,
        chat_title: String::new(),
    };
    let items = vec![
        item(
            1,
            DownloadStatus::Active,
            "IMG_20261128_173452_photo_of_the_sunset_over_harbour_with_a_very_long_name.jpg",
            9_700_000,
            4_200_000,
            1_850_000.0,
            None,
            0,
            0.0,
        ),
        item(
            5,
            DownloadStatus::Paused,
            "podcast-episode-128.mp3",
            72_000_000,
            18_400_000,
            0.0,
            None,
            0,
            0.0,
        ),
        item(
            2,
            DownloadStatus::Pending,
            "vacation-video-4k.mp4",
            420_000_000,
            0,
            0.0,
            None,
            0,
            0.0,
        ),
        item(
            3,
            DownloadStatus::Failed,
            "album-track.flac",
            38_000_000,
            0,
            0.0,
            None,
            2,
            999_999_999.0,
        ),
        item(
            4,
            DownloadStatus::Completed,
            "voice-message.ogg",
            182_000,
            182_000,
            0.0,
            exe.clone(),
            0,
            0.0,
        ),
        // 刻意登记一条「路径存在但文件已经不在」的已完成条目：缺失态（感叹号 +
        // 「该文件已被删除」）只有 demo 截图看得到（demo 只用于样式验收，AGENTS §2）。
        // 用 temp 下一个不会存在的深层路径，保证 is_file() 恒为 false。
        item(
            5,
            DownloadStatus::Completed,
            "annual-report.pdf",
            2_400_000,
            2_400_000,
            0.0,
            Some(
                std::env::temp_dir()
                    .join("tdeeeg-demo")
                    .join("deleted-annual-report.pdf"),
            ),
            0,
            0.0,
        ),
    ];
    let pending = items
        .iter()
        .filter(|i| i.status == DownloadStatus::Pending)
        .count();
    let active = items
        .iter()
        .filter(|i| i.status == DownloadStatus::Active)
        .count();
    let completed = items
        .iter()
        .filter(|i| i.status == DownloadStatus::Completed)
        .count();
    // 上传样例（demo 没有真实 TDLib 上传）：一条进行中、一条已完成。
    let uploads = vec![
        DownloadItem {
            file_id: 1001,
            status: DownloadStatus::Uploading,
            file_name: "季度汇报-final-v3.pptx".to_string(),
            size: 24_000_000,
            downloaded: 9_600_000,
            speed: 1_200_000.0,
            path: None,
            attempts: 0,
            ready_at: 0.0,
            is_upload: true,
            chat_title: "设计话题组".to_string(),
        },
        DownloadItem {
            file_id: 1002,
            status: DownloadStatus::Uploaded,
            file_name: "screen-record-20261208.mp4".to_string(),
            size: 58_000_000,
            downloaded: 58_000_000,
            speed: 0.0,
            path: None,
            attempts: 0,
            ready_at: 0.0,
            is_upload: true,
            chat_title: "前端技术群".to_string(),
        },
    ];
    Some(DownloadsSnapshot {
        items,
        uploads,
        pending,
        active,
        completed,
        sent_total: 0,
    })
}

/// 行右键菜单：复用全局 ui::components::context_menu::ContextMenu（与聊天列表 / 消息同一套）。
#[derive(Default)]
pub struct DownloadMenu {
    menu: ContextMenu,
    pending: Rc<RefCell<Option<DownloadAction>>>,
}

impl DownloadMenu {
    /// `missing` = 该条目登记的本地副本已经不在：打开 / 在文件夹中显示点不出结果，
    /// 菜单里直接不画（V2：不放点了没反应的条目）。
    fn open(&mut self, ctx: &egui::Context, item: &DownloadItem, position: Pos2, missing: bool) {
        let pending = Rc::new(RefCell::new(None));
        let mut menu = Menu::new().width(224.0);
        // 上传：只能移出列表（TDLib 没有取消上传），也不该给「打开文件」——
        // 那是本地副本，和「已经发出去」是两件事。
        if item.is_upload {
            let file_id = item.file_id;
            let target = pending.clone();
            menu = menu.item(
                MenuItem::new(crate::i18n::tr_owned("DeleteFromRecent"), move || {
                    *target.borrow_mut() = Some(DownloadAction::DismissUpload(file_id));
                })
                .icon(Icon::Trash2)
                .danger(),
            );
            self.pending = pending;
            self.menu.open_at(ctx, menu, position);
            return;
        }
        if item.status == DownloadStatus::Completed {
            if !missing && item.path.is_some() {
                let path = item.path.clone().unwrap_or_default();
                let target = pending.clone();
                menu = menu.item(
                    MenuItem::new(crate::i18n::tr_owned("OpenFile"), move || {
                        *target.borrow_mut() = Some(DownloadAction::Open(path.clone()));
                    })
                    .icon(Icon::ExternalLink),
                );
                if folder_reveal_supported(cfg!(target_os = "android")) {
                    let path = item.path.clone().unwrap_or_default();
                    let target = pending.clone();
                    menu = menu.item(
                        MenuItem::new(crate::i18n::tr_owned("ShowInFolder"), move || {
                            *target.borrow_mut() = Some(DownloadAction::Reveal(path.clone()));
                        })
                        .icon(Icon::Folder),
                    );
                }
            }
            let file_id = item.file_id;
            let target = pending.clone();
            menu = menu.separator().item(
                MenuItem::new(crate::i18n::tr_owned("DeleteFromRecent"), move || {
                    *target.borrow_mut() = Some(DownloadAction::DismissCompleted(file_id));
                })
                .icon(Icon::Trash2)
                .danger(),
            );
        } else {
            if item.status == DownloadStatus::Failed {
                let file_id = item.file_id;
                let target = pending.clone();
                menu = menu.item(
                    MenuItem::new(
                        crate::i18n::tr_owned("own.overlays.retry_download"),
                        move || {
                            *target.borrow_mut() = Some(DownloadAction::Retry(file_id));
                        },
                    )
                    .icon(Icon::RotateCcw),
                );
            }
            let file_id = item.file_id;
            let target = pending.clone();
            match item.status {
                DownloadStatus::Active => {
                    menu = menu.item(
                        MenuItem::new(
                            crate::i18n::tr_owned("own.overlays.pause_download"),
                            move || {
                                *target.borrow_mut() = Some(DownloadAction::Pause(file_id));
                            },
                        )
                        .icon(Icon::Pause),
                    );
                }
                DownloadStatus::Paused => {
                    menu = menu.item(
                        MenuItem::new(
                            crate::i18n::tr_owned("own.overlays.resume_download"),
                            move || {
                                *target.borrow_mut() = Some(DownloadAction::Resume(file_id));
                            },
                        )
                        .icon(Icon::Play),
                    );
                }
                _ => {}
            }
            let file_id = item.file_id;
            let target = pending.clone();
            menu = menu.item(
                MenuItem::new(
                    crate::i18n::tr_owned("AccActionCancelDownload"),
                    move || {
                        *target.borrow_mut() = Some(DownloadAction::Cancel(file_id));
                    },
                )
                .icon(Icon::Close)
                .danger(),
            );
        }
        self.pending = pending;
        self.menu.open_at(ctx, menu, position);
    }

    /// 每帧渲染菜单，并把菜单项动作转成 DownloadAction。
    pub(crate) fn take_action(&mut self, ctx: &egui::Context) -> Option<DownloadAction> {
        let _ = self.menu.show(ctx);
        if let Some(action) = self.menu.take_action() {
            action();
        }
        self.pending.borrow_mut().take()
    }

    pub fn close(&mut self) {
        self.menu.close();
        self.pending.borrow_mut().take();
    }
}

/// 顶部下载分组栏：复用对话列表 / 资料页同一套 `folder_bar::chat_bar`。
///
/// 桌面弹窗仍保留紧凑的 filter chips；移动端详情页直接用这个函数，避免复制
/// 分组栏的胶囊、横向滚动与选中态逻辑。返回点击后的新分组。
pub(crate) fn group_tabs(
    ui: &mut Ui,
    group: DownloadGroup,
    style: crate::settings::FolderStyle,
    highlight: crate::ui::components::folder_bar::Highlight,
    host: &'static str,
) -> Option<DownloadGroup> {
    let labels: Vec<String> = DownloadGroup::ALL
        .iter()
        .map(|group| crate::i18n::tr_owned(group.label()))
        .collect();
    let tabs: Vec<crate::ui::components::folder_bar::Tab<'_>> = DownloadGroup::ALL
        .iter()
        .zip(labels.iter())
        .map(|(group, label)| crate::ui::components::folder_bar::Tab {
            label: label.as_str(),
            icon: group.icon(),
            badge: None,
        })
        .collect();
    crate::ui::components::folder_bar::chat_bar(
        ui,
        &tabs,
        group.index(),
        style,
        true,
        highlight,
        host,
        crate::ui::components::folder_bar::Width::Full,
    )
    .0
    .map(DownloadGroup::from_index)
}

/// 共享下载列表：按分组与搜索词过滤下载，再按状态输出上传 / 下载 / 暂停 /
/// 失败 / 已完成分区。桌面弹窗与移动端详情页共用这一份，避免两处筛选口径漂移。
///
/// 上传同样服从分组与搜索词：选中「视频」或输入文件名时，只展示匹配的上传。
/// 返回值表示当前是否画出了空态。
pub(crate) fn render_sections(
    ui: &mut Ui,
    snapshot: &DownloadsSnapshot,
    now: f64,
    group: DownloadGroup,
    query: &str,
    menu: &mut DownloadMenu,
    actions: &mut Vec<DownloadAction>,
    min_empty_height: f32,
) -> bool {
    let visible: Vec<&DownloadItem> = snapshot
        .items
        .iter()
        .filter(|item| group.matches_query(item, query))
        .collect();
    let visible_uploads: Vec<&DownloadItem> = snapshot
        .uploads
        .iter()
        .filter(|item| group.matches_query(item, query))
        .collect();
    let uploading: Vec<&DownloadItem> = visible_uploads
        .iter()
        .copied()
        .filter(|item| item.status == DownloadStatus::Uploading)
        .collect();
    let uploaded: Vec<&DownloadItem> = visible_uploads
        .iter()
        .copied()
        .filter(|item| item.status == DownloadStatus::Uploaded)
        .collect();
    let downloading: Vec<&DownloadItem> = visible
        .iter()
        .copied()
        .filter(|item| {
            matches!(
                item.status,
                DownloadStatus::Pending | DownloadStatus::Active
            )
        })
        .collect();
    let paused: Vec<&DownloadItem> = visible
        .iter()
        .copied()
        .filter(|item| item.status == DownloadStatus::Paused)
        .collect();
    let failed: Vec<&DownloadItem> = visible
        .iter()
        .copied()
        .filter(|item| item.status == DownloadStatus::Failed)
        .collect();
    let completed: Vec<&DownloadItem> = visible
        .iter()
        .copied()
        .filter(|item| item.status == DownloadStatus::Completed)
        .collect();

    let has_any = !uploading.is_empty()
        || !uploaded.is_empty()
        || !downloading.is_empty()
        || !paused.is_empty()
        || !failed.is_empty()
        || !completed.is_empty();
    if !has_any {
        let filtered = group != DownloadGroup::All
            || !query.trim().is_empty()
            || !snapshot.items.is_empty()
            || !snapshot.uploads.is_empty();
        empty_state(ui, min_empty_height, filtered);
        return true;
    }

    let mut section_gap = false;
    if !uploading.is_empty() {
        section_header(ui, "own.common.uploading", Some(uploading.len()));
        section_gap = true;
        for item in uploading {
            if let Some(action) = download_row(ui, item, now, menu) {
                actions.push(action);
            }
        }
    }
    if !uploaded.is_empty() {
        if section_gap {
            ui.add_space(4.0);
        }
        section_header(ui, "own.common.uploaded", Some(uploaded.len()));
        section_gap = true;
        for item in uploaded {
            if let Some(action) = download_row(ui, item, now, menu) {
                actions.push(action);
            }
        }
    }
    if !downloading.is_empty() || !paused.is_empty() || !failed.is_empty() || !completed.is_empty()
    {
        ui.add_space(6.0);
    }
    if !downloading.is_empty() {
        section_header(ui, "Downloading", None);
        section_gap = true;
        for item in downloading {
            if let Some(action) = download_row(ui, item, now, menu) {
                actions.push(action);
            }
        }
    }
    if !paused.is_empty() {
        if section_gap {
            ui.add_space(4.0);
        }
        section_header(ui, "own.common.paused", Some(paused.len()));
        section_gap = true;
        for item in paused {
            if let Some(action) = download_row(ui, item, now, menu) {
                actions.push(action);
            }
        }
    }
    if !failed.is_empty() {
        if section_gap {
            ui.add_space(4.0);
        }
        section_header(ui, "own.overlays.failed", None);
        section_gap = true;
        for item in failed {
            if let Some(action) = download_row(ui, item, now, menu) {
                actions.push(action);
            }
        }
    }
    if !completed.is_empty() {
        if section_gap {
            ui.add_space(4.0);
        }
        section_header(ui, "own.common.completed", Some(completed.len()));
        for item in completed {
            if let Some(action) = download_row(ui, item, now, menu) {
                actions.push(action);
            }
        }
    }
    ui.add_space(6.0);
    false
}

/// 左下角悬浮面板。返回本帧动作与关闭请求。
pub fn panel(
    ui: &mut Ui,
    snapshot: &DownloadsSnapshot,
    now: f64,
    menu: &mut DownloadMenu,
) -> PanelOutcome {
    let ctx = ui.ctx().clone();
    let state_id = egui::Id::unique("downloads_panel_state");
    let mut state = ctx
        .data_mut(|data| data.get_temp::<PanelState>(state_id))
        .unwrap_or_default();

    let screen = ctx.content_rect();
    // 尺寸记忆：默认 384x460，用户拖过后用记忆值，并夹在当前窗口内。
    let max_width = (screen.width() - PANEL_LEFT - 24.0).max(288.0);
    let max_height = (screen.height() - 120.0).max(PANEL_MIN_HEIGHT);
    let width = state.size.x.clamp(PANEL_MIN_WIDTH, max_width);
    let height = state.size.y.clamp(PANEL_MIN_HEIGHT, max_height);
    let left = screen.left() + PANEL_LEFT;
    let top = screen.bottom() - PANEL_BOTTOM - height;
    let panel_rect = Rect::from_min_size(Pos2::new(left, top), Vec2::new(width, height));

    let mut actions = Vec::new();
    let mut close = false;
    let mut menu_anchor: Option<Rect> = None;

    egui::Area::new(egui::Id::unique("downloads_panel"))
        .order(egui::Order::Foreground)
        .fixed_pos(panel_rect.min)
        .show(&ctx, |ui| {
            let shadow = egui::epaint::Shadow {
                offset: [0, 12],
                blur: 32,
                spread: 0,
                color: Color32::from_black_alpha(if theme::is_dark() { 140 } else { 46 }),
            };
            egui::Frame::new()
                .fill(theme::card_bg())
                .stroke(Stroke::new(1.0, theme::divider()))
                .corner_radius(egui::CornerRadius::same(12))
                .shadow(shadow)
                .inner_margin(Margin::same(0))
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.set_height(height);
                    ui.set_clip_rect(panel_rect.intersect(ui.clip_rect()));
                    let origin = ui.cursor().min;

                    // 标题栏
                    let header = Rect::from_min_size(origin, Vec2::new(width, HEADER_HEIGHT));
                    ui.allocate_rect(header, Sense::hover());
                    widgets::text(
                        ui,
                        Pos2::new(header.left() + ROW_PAD, header.top() + 12.0),
                        "own.downloads.manager",
                        14.0,
                        theme::text_primary(),
                    );
                    let active = snapshot.pending + snapshot.active;
                    let uploading = snapshot
                        .uploads
                        .iter()
                        .filter(|item| item.status == DownloadStatus::Uploading)
                        .count();
                    // 标题行：有上传先报上传，否则报下载，最后才是空闲。
                    let subtitle = match (uploading, active) {
                        (0, 0) => crate::i18n::tr_owned("own.overlays.idle"),
                        (0, active) => crate::i18n::tr_owned("own.legacy.active_downloading")
                            .replace("{active}", &active.to_string()),
                        (uploading, 0) => crate::i18n::tr_owned("own.legacy.uploading_uploading")
                            .replace("{uploading}", &uploading.to_string()),
                        (uploading, active) => crate::i18n::tr_owned(
                            "own.legacy.uploading_uploading_active_downloading",
                        )
                        .replace("{uploading}", &uploading.to_string())
                        .replace("{active}", &active.to_string()),
                    };
                    widgets::text(
                        ui,
                        Pos2::new(header.left() + ROW_PAD, header.top() + 34.0),
                        &subtitle,
                        11.5,
                        theme::text_muted(),
                    );
                    let close_rect = Rect::from_center_size(
                        Pos2::new(header.right() - ROW_PAD - 14.0, header.center().y),
                        Vec2::splat(32.0),
                    );
                    let menu_rect = close_rect.translate(Vec2::new(-36.0, 0.0));
                    if round_icon_button(
                        ui,
                        menu_rect,
                        egui::Id::unique("downloads_panel").with("dl_menu"),
                        Icon::EllipsisVertical,
                        theme::text_muted(),
                    ) {
                        state.menu_open = !state.menu_open;
                    }
                    if round_icon_button(
                        ui,
                        close_rect,
                        egui::Id::unique("downloads_panel").with("dl_close"),
                        Icon::Close,
                        theme::text_muted(),
                    ) {
                        close = true;
                    }
                    menu_anchor = Some(menu_rect);
                    ui.painter().line_segment(
                        [
                            Pos2::new(header.left(), header.bottom()),
                            Pos2::new(header.right(), header.bottom()),
                        ],
                        Stroke::new(1.0, theme::divider()),
                    );

                    // 搜索框：按文件名过滤下载 / 上传；位于分组栏上方，和移动页保持一致。
                    let search_area = Rect::from_min_size(
                        Pos2::new(header.left(), header.bottom()),
                        Vec2::new(width, SEARCH_HEIGHT),
                    );
                    ui.allocate_rect(search_area, Sense::hover());
                    let search_rect = Rect::from_min_max(
                        Pos2::new(search_area.left() + 12.0, search_area.top() + 4.0),
                        Pos2::new(search_area.right() - 12.0, search_area.bottom() - 4.0),
                    );
                    search_field(ui, search_rect, &mut state.query);

                    // 类型单选分组（与移动端共用同一枚举与选中语义）。
                    let chips = Rect::from_min_size(
                        Pos2::new(header.left(), search_area.bottom()),
                        Vec2::new(width, CHIPS_HEIGHT),
                    );
                    ui.allocate_rect(chips, Sense::hover());
                    let mut x = chips.left() + 12.0;
                    for kind in DownloadGroup::ALL {
                        let label = crate::i18n::tr_owned(kind.label());
                        let chip_w = text_width(ui, &label, 11.0) + 16.0;
                        let chip_rect = Rect::from_min_size(
                            Pos2::new(x, chips.center().y - 11.0),
                            Vec2::new(chip_w, 22.0),
                        );
                        let selected = state.group == kind;
                        let response = ui.interact(
                            chip_rect,
                            egui::Id::unique("downloads_panel").with(("dl_group", kind.index())),
                            Sense::click(),
                        );
                        let (bg, fg, border) = chip_palette(selected);
                        ui.painter().rect(
                            chip_rect,
                            11.0,
                            bg,
                            Stroke::new(1.0, border),
                            egui::StrokeKind::Inside,
                        );
                        ui.painter().text(
                            chip_rect.center(),
                            Align2::CENTER_CENTER,
                            label,
                            FontId::proportional(11.0),
                            fg,
                        );
                        if response.clicked() {
                            state.group = kind;
                        }
                        x += chip_w + 6.0;
                    }
                    ui.painter().line_segment(
                        [
                            Pos2::new(chips.left(), chips.bottom()),
                            Pos2::new(chips.right(), chips.bottom()),
                        ],
                        Stroke::new(1.0, theme::divider()),
                    );

                    // 底部留出 GRIP_SIZE：右下角是缩放手柄的热区，ScrollArea 盖到面板
                    // 最底边的话会把拖拽手势吃掉（手柄就变成点得动、拖不动的假控件）。
                    let list_rect = Rect::from_min_max(
                        Pos2::new(chips.left(), chips.bottom()),
                        Pos2::new(chips.right(), panel_rect.bottom() - GRIP_SIZE),
                    );
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(list_rect)
                            .layout(Layout::top_down(Align::Min)),
                        |ui| {
                            ui.set_clip_rect(list_rect.intersect(ui.clip_rect()));
                            let scroll_salt = "downloads_panel_scroll";
                            crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
                            crate::ui::components::touch_scroll::vertical(scroll_salt)
                                .auto_shrink([false, false])
                                .scroll_bar_visibility(
                                    egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                                )
                                .show(ui, |ui| {
                                    ui.set_width(width);
                                    render_sections(
                                        ui,
                                        snapshot,
                                        now,
                                        state.group,
                                        &state.query,
                                        menu,
                                        &mut actions,
                                        list_rect.height(),
                                    );
                                });
                        },
                    );

                    // 右下角缩放手柄（面板可拖拽调尺寸）。
                    // 必须画在面板自己的 Area 里：放在 Area 外面会被面板边框盖掉，
                    // 用户根本看不到这里能拖。
                    let grip = Rect::from_min_size(
                        Pos2::new(
                            panel_rect.right() - GRIP_SIZE,
                            panel_rect.bottom() - GRIP_SIZE,
                        ),
                        Vec2::splat(GRIP_SIZE),
                    );
                    let grip_response = ui.interact(
                        grip,
                        egui::Id::unique("downloads_panel").with("dl_resize"),
                        Sense::drag(),
                    );
                    if grip_response.hovered() || grip_response.dragged() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
                    }
                    if grip_response.dragged() {
                        let delta = grip_response.drag_delta();
                        state.size = Vec2::new(
                            (state.size.x + delta.x).clamp(PANEL_MIN_WIDTH, max_width),
                            (state.size.y + delta.y).clamp(PANEL_MIN_HEIGHT, max_height),
                        );
                        ui.ctx().request_repaint();
                    }
                    paint_resize_grip(ui, grip, grip_response.hovered() || grip_response.dragged());
                });
        });

    if let Some(action) = menu.take_action(&ctx) {
        actions.push(action);
    }

    // ⋯ 菜单（w-56 悬浮卡片，右侧对齐按钮）
    if state.menu_open {
        if let Some(anchor) = menu_anchor {
            let menu_w = 224.0_f32;
            let menu_pos = Pos2::new(
                (anchor.right() - menu_w).clamp(
                    screen.left() + 8.0,
                    (screen.right() - menu_w - 8.0).max(screen.left() + 8.0),
                ),
                anchor.bottom() + 6.0,
            );
            let popup = egui::Area::new(egui::Id::unique("downloads_panel_menu"))
                .order(egui::Order::Tooltip)
                .fixed_pos(menu_pos)
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(theme::card_bg())
                        .stroke(Stroke::new(1.0, theme::divider()))
                        .corner_radius(12)
                        .shadow(theme::glass_shadow())
                        .inner_margin(Margin::symmetric(0, 4))
                        .show(ui, |ui| {
                            ui.set_width(menu_w);
                            if menu_item(
                                ui,
                                menu_w,
                                Icon::RefreshCw,
                                "own.overlays.reset_filters",
                                false,
                                true,
                            ) {
                                state.group = DownloadGroup::All;
                                state.query.clear();
                                state.menu_open = false;
                            }
                            let (divider, _) =
                                ui.allocate_exact_size(Vec2::new(menu_w, 9.0), Sense::hover());
                            ui.painter().line_segment(
                                [
                                    Pos2::new(divider.left() + 12.0, divider.center().y),
                                    Pos2::new(divider.right() - 12.0, divider.center().y),
                                ],
                                Stroke::new(1.0, theme::divider()),
                            );
                            let can_clear = snapshot.completed > 0;
                            if menu_item(
                                ui,
                                menu_w,
                                Icon::Trash2,
                                "own.common.clear_completed",
                                true,
                                can_clear,
                            ) && can_clear
                            {
                                actions.push(DownloadAction::ClearCompleted);
                                state.menu_open = false;
                            }
                            let active = snapshot.pending + snapshot.active;
                            if menu_item(
                                ui,
                                menu_w,
                                Icon::Ban,
                                "own.common.cancel_all_downloads",
                                true,
                                active > 0,
                            ) && active > 0
                            {
                                actions.push(DownloadAction::CancelAll);
                                state.menu_open = false;
                            }
                        });
                });
            let popup_rect = popup.response.rect;
            let clicked_outside = ctx.input(|input| {
                input.pointer.any_click()
                    && input
                        .pointer
                        .interact_pos()
                        .map(|pos| !popup_rect.contains(pos) && !anchor.contains(pos))
                        .unwrap_or(false)
            });
            if clicked_outside {
                state.menu_open = false;
            }
        }
    }

    if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
        if state.menu_open {
            state.menu_open = false;
        } else {
            close = true;
        }
    }

    ctx.data_mut(|data| data.insert_temp(state_id, state));

    PanelOutcome { actions, close }
}

/// 是否提供「在文件夹中显示」入口：Android 没有可用的桌面文件管理器定位命令，菜单里不显示该项。
pub(crate) fn folder_reveal_supported(android: bool) -> bool {
    !android
}

/// 在系统文件管理器里定位文件。
pub fn reveal_path(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err(crate::i18n::tr_owned(
            "own.overlays.the_local_file_no_longer_exists",
        ));
    }
    #[cfg(target_os = "windows")]
    let spawned = {
        let arg = format!("/select,{}", path.display());
        std::process::Command::new("explorer").arg(arg).spawn()
    };
    #[cfg(target_os = "macos")]
    let spawned = std::process::Command::new("open")
        .arg("-R")
        .arg(path)
        .spawn();
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let spawned = std::process::Command::new("xdg-open")
        .arg(path.parent().unwrap_or(Path::new(".")))
        .spawn();
    spawned.map(|_| ()).map_err(|error| {
        crate::i18n::tr_owned("own.legacy.could_not_open_the_file_manager_error")
            .replace("{error}", &error.to_string())
    })
}

/// 打开已完成的本地文件（不经过命令 shell）。
pub fn open_path(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err(crate::i18n::tr_owned(
            "own.overlays.the_local_file_no_longer_exists",
        ));
    }
    #[cfg(target_os = "windows")]
    let spawned = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let spawned = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let spawned = std::process::Command::new("xdg-open").arg(path).spawn();
    spawned
        .map(|_| ())
        .map_err(|error| format!("无法打开文件：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(file_name: &str) -> DownloadItem {
        DownloadItem {
            file_id: 1,
            status: DownloadStatus::Completed,
            file_name: file_name.to_owned(),
            size: 1,
            downloaded: 1,
            speed: 0.0,
            path: None,
            attempts: 0,
            ready_at: 0.0,
            is_upload: false,
            chat_title: String::new(),
        }
    }

    #[test]
    fn download_groups_cover_all_and_each_file_kind() {
        assert_eq!(DownloadGroup::ALL.len(), 5);
        assert_eq!(DownloadGroup::ALL[0], DownloadGroup::All);
        assert_eq!(DownloadGroup::of("photo.JPG"), DownloadGroup::Image);
        assert_eq!(DownloadGroup::of("clip.mp4"), DownloadGroup::Video);
        assert_eq!(DownloadGroup::of("song.flac"), DownloadGroup::Audio);
        assert_eq!(DownloadGroup::of("report.pdf"), DownloadGroup::File);
        for (index, group) in DownloadGroup::ALL.into_iter().enumerate() {
            assert_eq!(DownloadGroup::from_index(index), group);
            assert_eq!(group.index(), index);
        }
    }

    #[test]
    fn download_group_filter_is_single_select_with_search() {
        let photo = item("sunset.jpg");
        let video = item("SUNSET-clip.mp4");
        assert!(DownloadGroup::All.matches_query(&photo, ""));
        assert!(DownloadGroup::Image.matches_query(&photo, "sunset"));
        assert!(!DownloadGroup::Image.matches_query(&video, ""));
        assert!(DownloadGroup::All.matches_query(&video, "sunset"));
        assert!(!DownloadGroup::All.matches_query(&video, "holiday"));
    }

    #[test]
    fn upload_filter_uses_the_same_group_and_query_rules() {
        let mut upload = item("clip.mp4");
        upload.is_upload = true;
        upload.status = DownloadStatus::Uploading;
        assert!(DownloadGroup::Video.matches_query(&upload, "CLIP"));
        assert!(!DownloadGroup::Image.matches_query(&upload, "clip"));
        assert!(!DownloadGroup::Video.matches_query(&upload, "other"));
    }
}


