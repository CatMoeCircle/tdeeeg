//! 表情面板的贴纸 / GIF 数据与本地文件缓存（App 侧接线）。
//!
//! UI 侧的 pane 布局 / 动作契约在 `ui::overlays::emoji_picker::media_contract`；本文件负责：
//! - 发 `getInstalledStickerSets(stickerTypeRegular)` / `getTrendingStickerSets` /
//!   `getStickerSet` / `getSavedAnimations`，并把回包解析成契约；
//! - 用 `RequestQueue::request_download` 调度每个格子的文件，从 `updateFile` /
//!   `file` 回包同步 `MediaCache`（下载中 / 就绪 / 失败都不假成功）；
//! - 渲染器实现（TGS -> lottie-player，WebP/JPEG/GIF 首帧 -> image）；
//! - 选择 -> `sendSticker` / `sendAnimation`；custom emoji 贴纸仍走输入框 entity 路径。
//!
//! 接线落点：
//! - `ui_bridge::open_composer_emoji`：打开面板时补 pane 状态；
//! - `ui_bridge::render_ui_bridge`：每帧 `emoji_media_sync` 并把 pane / 渲染器塞进
//!   `PickerOptions`，再 `handle_emoji_media_action` 处理 picker 的媒体动作；
//! - `updates`：贴纸集 / 动图回包与文件更新。

use super::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::tdlib::api::td_api as td;
use crate::tdlib::downloads::DownloadScope;
use crate::ui::components::sticker::MediaAssetRenderer;
use crate::ui::overlays::emoji_picker::media_contract::{
    GifContract, MediaAction, MediaCache, MediaFormat, MediaPane, MediaPaneState,
    MediaTileRenderer, StickerContract, StickerGroupContract, StickerGroupKind, StickerSetContract,
};

/// 贴纸 / GIF 搜索防抖（秒），300ms。
const SEARCH_DEBOUNCE_SECS: f64 = 0.3;
/// 贴纸搜索结果：集合数与直接命中的贴纸数上限（20 / 30）。
const STICKER_SEARCH_SETS: i32 = 20;
const STICKER_SEARCH_STICKERS: i32 = 30;
/// 动图搜索机器人用户名兜底（getOption("animation_search_bot_username") 拿不到时）。
const GIF_BOT_DEFAULT: &str = "gif";
/// 推荐 emoji 合集一次取 20 个。
const TRENDING_EMOJI_LIMIT: i32 = 20;
/// 单个文件下载失败后的重试间隔（秒）。
const DOWNLOAD_RETRY_SECS: f64 = 5.0;
/// 元数据请求超时后重新放行的间隔（秒）。
const METADATA_TIMEOUT_SECS: f64 = 30.0;

fn sets_key(generation: u64) -> String {
    format!("emoji_media_sets:{generation}")
}

fn trending_key(generation: u64) -> String {
    format!("emoji_media_trending:{generation}")
}

/// 自定义 emoji 合集目录（`getInstalledStickerSets(stickerTypeCustomEmoji)`）。
fn custom_sets_key(generation: u64) -> String {
    format!("emoji_media_custom_sets:{generation}")
}

/// 推荐 emoji 合集（`getTrendingStickerSets(stickerTypeCustomEmoji, 0, 20)`）。
fn trending_emoji_key(generation: u64) -> String {
    format!("emoji_media_trending_emoji:{generation}")
}

fn set_key(generation: u64, set_id: i64) -> String {
    format!("emoji_media_set:{generation}:{set_id}")
}

fn gifs_key(generation: u64) -> String {
    format!("emoji_media_gifs:{generation}")
}

fn favorites_key(generation: u64) -> String {
    format!("emoji_media_favorites:{generation}")
}

fn recent_key(generation: u64) -> String {
    format!("emoji_media_recent:{generation}")
}

fn group_info_key(generation: u64) -> String {
    format!("emoji_media_group_info:{generation}")
}

fn sticker_search_sets_key(generation: u64, rev: u64) -> String {
    format!("emoji_media_search_sets:{generation}:{rev}")
}

fn sticker_search_stickers_key(generation: u64, rev: u64) -> String {
    format!("emoji_media_search_stickers:{generation}:{rev}")
}

fn sticker_search_remote_key(generation: u64, rev: u64) -> String {
    format!("emoji_media_search_remote:{generation}:{rev}")
}

fn gif_bot_key(generation: u64) -> String {
    format!("emoji_media_gif_bot:{generation}")
}

fn gif_bot_chat_key(generation: u64) -> String {
    format!("emoji_media_gif_bot_chat:{generation}")
}

fn gif_page_key(generation: u64, rev: u64) -> String {
    format!("emoji_media_gif_page:{generation}:{rev}")
}

fn toggle_favorite_key(generation: u64, file_id: i32) -> String {
    format!("emoji_media_toggle_favorite:{generation}:{file_id}")
}

fn remove_recent_key(generation: u64, file_id: i32) -> String {
    format!("emoji_media_remove_recent:{generation}:{file_id}")
}

fn toggle_saved_key(generation: u64, file_id: i32) -> String {
    format!("emoji_media_toggle_saved:{generation}:{file_id}")
}

/// 按 key 取第 3 段（搜索 revision / 动作里的 file_id）。
fn key_payload(extra: &str) -> Option<i64> {
    extra.split(':').nth(2)?.parse::<i64>().ok()
}

fn send_sticker_key(chat_id: i64, file_id: i32, now: i64) -> String {
    format!("emoji_media_send_sticker:{chat_id}:{file_id}:{now}")
}

fn send_gif_key(chat_id: i64, file_id: i32, now: i64) -> String {
    format!("emoji_media_send_gif:{chat_id}:{file_id}:{now}")
}

/// 从请求 key 里取 generation（贴纸集目录 / 动图列表都按 custom emoji generation 失效）。
fn key_generation(extra: &str) -> Option<u64> {
    extra.split(':').nth(1)?.parse::<u64>().ok()
}

/// 本地文件三态。None 表示还没请求过（Missing），由 host 决定何时入队下载。
#[derive(Debug, Clone, PartialEq, Eq)]
enum LocalFileState {
    Downloading,
    Ready(PathBuf),
    Failed,
}

/// 贴纸 / GIF 格的本地渲染器：复用 ui::components::sticker 的统一资产渲染器。
#[derive(Default)]
pub(crate) struct EmojiMediaRenderer {
    assets: MediaAssetRenderer,
}

impl EmojiMediaRenderer {
    /// 贴纸格先画哪个：WebM 本体能播时先画本体（在视口内无限循环）。WebM 只走
    /// 进程内 FFmpeg（`media::sticker_frames`），没有 libvpx-vp9 解码器时优先缩略图，
    /// 免得为一张静态图白下一份视频。
    /// 其它格式（TGS / WebP / GIF）一律本体优先、缩略图兜底。
    fn sticker_order(sticker: &StickerContract) -> [&MediaCache; 2] {
        let webm_unplayable = matches!(sticker.format, MediaFormat::Webm)
            && !crate::tdlib::media::sticker_video::supported();
        if webm_unplayable {
            [&sticker.thumb, &sticker.cache]
        } else {
            [&sticker.cache, &sticker.thumb]
        }
    }
}

impl MediaTileRenderer for EmojiMediaRenderer {
    fn paint_sticker(&self, ui: &egui::Ui, sticker: &StickerContract, rect: egui::Rect) -> bool {
        for cache in Self::sticker_order(sticker) {
            if let MediaCache::Ready(path) = cache {
                if self.assets.paint_path(ui, std::path::Path::new(path), rect) {
                    return true;
                }
            }
        }
        false
    }

    fn paint_gif(&self, ui: &egui::Ui, gif: &GifContract, rect: egui::Rect) -> bool {
        match &gif.cache {
            MediaCache::Ready(path) => self.assets.paint_path(ui, std::path::Path::new(path), rect),
            _ => false,
        }
    }

    /// 滚动途中：已加载的贴纸继续清晰显示，但不推进动画 / 不再解码。
    fn paint_sticker_cached(
        &self,
        ui: &egui::Ui,
        sticker: &StickerContract,
        rect: egui::Rect,
    ) -> bool {
        for cache in Self::sticker_order(sticker) {
            if let MediaCache::Ready(path) = cache {
                if self
                    .assets
                    .paint_cached(ui, std::path::Path::new(path), rect)
                {
                    return true;
                }
            }
        }
        false
    }

    fn paint_gif_cached(&self, ui: &egui::Ui, gif: &GifContract, rect: egui::Rect) -> bool {
        match &gif.cache {
            MediaCache::Ready(path) => {
                self.assets
                    .paint_cached(ui, std::path::Path::new(path), rect)
            }
            _ => false,
        }
    }
}

/// 贴纸 / GIF 面板状态（数据 + 下载进度），App 字段 emoji_media。
pub(crate) struct EmojiMediaState {
    /// 面板数据模型；打开表情面板时由 App 补。
    pub pane: Option<MediaPaneState>,
    /// picker 的 MediaTileRenderer 实现。
    pub renderer: EmojiMediaRenderer,
    /// 调试钩子 TD_EMOJI_MEDIA 只触发一次（截图验收用）。
    pub debug_opened: bool,
    /// file_id -> 本地状态（只记录 tracked 的媒体文件）。
    files: HashMap<i32, LocalFileState>,
    tracked: HashSet<i32>,
    /// 上一帧交给下载调度器的「可见 file_id 兴趣集合」。
    ///
    /// 滚动 / 关面板时据此把旧位置的排队整批收敛掉：只影响 EmojiMedia 作用域，
    /// 不会误伤头像 / 媒体等其它下载。
    interest: Option<HashSet<i32>>,
    file_retry_at: HashMap<i32, f64>,
    /// Visible outline requests retained until reply, including queue overflow/timeouts.
    outline_requests: HashSet<i32>,
    sets_requested: bool,
    sets_requested_at: f64,
    sets_attempts: u32,
    sets_retry_at: f64,
    gifs_requested: bool,
    gifs_requested_at: f64,
    gifs_attempts: u32,
    gifs_retry_at: f64,
    set_requests: HashMap<i64, f64>,
    set_attempts: HashMap<i64, u32>,
    set_retry_at: HashMap<i64, f64>,
    /// set_id -> 已解析的贴纸（切回已加载过的 set 不重复请求）。
    sets_cache: HashMap<i64, Vec<StickerContract>>,
    /// 收藏 / 最近（getFavoriteStickers / getRecentStickers）的请求状态。
    sources_requested: bool,
    sources_requested_at: f64,
    sources_attempts: u32,
    sources_retry_at: f64,
    favorites: Vec<StickerContract>,
    recent: Vec<StickerContract>,
    /// 已安装集合的种子（标题 / 总数 / covers），lazy 分组按它构建。
    installed: Vec<InstalledSetSeed>,
    /// 当前会话的群组贴纸包 id（supergroupFullInfo.sticker_set_id，0 = 没有）。
    group_set_id: i64,
    /// 已查过 full info 的 supergroup id（换会话才重新查）。
    group_supergroup_id: i64,
    group_info_requested: bool,
    group_info_at: f64,
    group_info_attempts: u32,
    group_info_retry_at: f64,
    /// 已经发过 getStickerSet 的分组 key（lazy 分组只请求一次）。
    lazy_requested: HashSet<String>,
    /// 贴纸搜索防抖：查询 + 截止时间（秒）。
    pending_sticker_query: Option<(String, f64)>,
    sticker_query: String,
    search_rev: u64,
    search_set_groups: Vec<StickerGroupContract>,
    /// 远端搜索（searchStickerSets）到的集合：与已安装搜索结果分开存，避免互相覆盖。
    search_remote_groups: Vec<StickerGroupContract>,
    search_sticker_group: Option<StickerGroupContract>,
    search_sets_done: bool,
    search_stickers_done: bool,
    /// 自定义 emoji 合集目录（按 generation 缓存，不每帧发请求）。
    custom_sets: Vec<StickerSetContract>,
    custom_sets_requested: bool,
    custom_sets_requested_at: f64,
    custom_sets_attempts: u32,
    custom_sets_retry_at: f64,
    /// 推荐 emoji 合集（trendingStickerSets）；`is_premium` 的集合非会员带锁标。
    trending_emoji: Vec<StickerSetContract>,
    trending_emoji_requested: bool,
    trending_emoji_attempts: u32,
    trending_emoji_retry_at: f64,
    /// 已保存动图（getSavedAnimations），合并时 is_saved 恒为真。
    gif_saved: Vec<GifContract>,
    /// 推荐 / 搜索结果（inline query 分页）。
    gif_feed: Vec<GifContract>,
    gif_query: String,
    pending_gif_query: Option<(String, f64)>,
    /// 空查询的推荐页只自动拉一次（换查询 / 清空时重置）。
    gif_auto_requested: bool,
    gif_page_inflight: bool,
    gif_page_at: f64,
    gif_page_rev: u64,
    /// 在飞那一页的 offset（空 = 首页，回包替换 feed 而不是追加）。
    gif_page_offset: String,
    /// 机器人就绪后要补发的分页请求：(query, offset, rev)。
    gif_wanted: Option<(String, String, u64)>,
    gif_next_offset: String,
    gif_has_more: bool,
    /// getOption("animation_search_bot_username") 的结果；空 = 还没查。
    gif_bot_username: String,
    gif_bot_user_id: i64,
    gif_bot_requested: bool,
    gif_bot_at: f64,
    #[cfg(feature = "demo")]
    demo_loaded: bool,
}

impl Default for EmojiMediaState {
    fn default() -> Self {
        Self {
            pane: None,
            renderer: EmojiMediaRenderer::default(),
            debug_opened: false,
            files: HashMap::new(),
            tracked: HashSet::new(),
            interest: None,
            file_retry_at: HashMap::new(),
            outline_requests: HashSet::new(),
            sets_requested: false,
            sets_requested_at: 0.0,
            sets_attempts: 0,
            sets_retry_at: 0.0,
            gifs_requested: false,
            gifs_requested_at: 0.0,
            gifs_attempts: 0,
            gifs_retry_at: 0.0,
            set_requests: HashMap::new(),
            set_attempts: HashMap::new(),
            set_retry_at: HashMap::new(),
            sets_cache: HashMap::new(),
            sources_requested: false,
            sources_requested_at: 0.0,
            sources_attempts: 0,
            sources_retry_at: 0.0,
            favorites: Vec::new(),
            recent: Vec::new(),
            installed: Vec::new(),
            group_set_id: 0,
            group_supergroup_id: 0,
            group_info_requested: false,
            group_info_at: 0.0,
            group_info_attempts: 0,
            group_info_retry_at: 0.0,
            lazy_requested: HashSet::new(),
            pending_sticker_query: None,
            sticker_query: String::new(),
            search_rev: 0,
            search_set_groups: Vec::new(),
            search_remote_groups: Vec::new(),
            search_sticker_group: None,
            search_sets_done: true,
            search_stickers_done: true,
            custom_sets: Vec::new(),
            custom_sets_requested: false,
            custom_sets_requested_at: 0.0,
            custom_sets_attempts: 0,
            custom_sets_retry_at: 0.0,
            trending_emoji: Vec::new(),
            trending_emoji_requested: false,
            trending_emoji_attempts: 0,
            trending_emoji_retry_at: 0.0,
            gif_saved: Vec::new(),
            gif_feed: Vec::new(),
            gif_query: String::new(),
            pending_gif_query: None,
            gif_auto_requested: false,
            gif_page_inflight: false,
            gif_page_at: 0.0,
            gif_page_rev: 0,
            gif_page_offset: String::new(),
            gif_wanted: None,
            gif_next_offset: String::new(),
            gif_has_more: false,
            gif_bot_username: String::new(),
            gif_bot_user_id: 0,
            gif_bot_requested: false,
            gif_bot_at: 0.0,
            #[cfg(feature = "demo")]
            demo_loaded: false,
        }
    }
}

/// 下载状态 -> 契约缓存态。只有真正落盘完成才给 Ready。
fn resolve_cache(state: Option<&LocalFileState>, retry_at: Option<f64>, now: f64) -> MediaCache {
    match state {
        Some(LocalFileState::Ready(path)) => MediaCache::Ready(path.to_string_lossy().into_owned()),
        Some(LocalFileState::Downloading) => MediaCache::Downloading,
        Some(LocalFileState::Failed) => {
            let _ = (retry_at, now);
            MediaCache::Failed
        }
        None => MediaCache::Missing,
    }
}

/// File JSON -> 本地三态；None 表示还没开始下载（也没完成）。
fn local_file_state(file: &Value) -> Option<LocalFileState> {
    let local = file.get("local")?;
    let path = local
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let completed = local
        .get("is_downloading_completed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if completed && !path.is_empty() {
        return Some(LocalFileState::Ready(PathBuf::from(path)));
    }
    if local
        .get("is_downloading_active")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Some(LocalFileState::Downloading);
    }
    None
}

fn file_id_of(file: &Value) -> Option<i32> {
    crate::store::models::int_field(file, "id").map(|id| id as i32)
}

/// 文件对象的 thumbnail（null / 缺失视为没有缩略图）。
fn thumbnail_file(thumbnail: Option<&Value>) -> Option<&Value> {
    thumbnail
        .and_then(|thumbnail| thumbnail.get("file"))
        .filter(|file| !file.is_null())
}

fn thumbnail_file_id(thumbnail: Option<&Value>) -> (i32, MediaCache) {
    let Some(file) = thumbnail_file(thumbnail) else {
        return (0, MediaCache::Missing);
    };
    let cache = resolve_cache(local_file_state(file).as_ref(), None, 0.0);
    (file_id_of(file).unwrap_or(0), cache)
}

fn sticker_from_json(set_id: i64, sticker: &Value) -> Option<StickerContract> {
    let file = sticker.get("sticker").filter(|file| !file.is_null())?;
    let file_id = file_id_of(file)?;
    let format = match sticker.pointer("/format/@type").and_then(Value::as_str) {
        Some("stickerFormatTgs") => MediaFormat::Tgs,
        Some("stickerFormatWebp") => MediaFormat::Webp,
        Some("stickerFormatWebm") => MediaFormat::Webm,
        _ => return None,
    };
    let int_of = |pointer: &str| crate::store::models::int_at(sticker, pointer).unwrap_or(0);
    let custom_emoji_id = super::custom_emoji::custom_emoji_id_from_sticker(sticker);
    let thumbnail = sticker.get("thumbnail").filter(|thumb| !thumb.is_null());
    let (thumbnail_file_id, thumb) = thumbnail_file_id(thumbnail);
    let cache = resolve_cache(local_file_state(file).as_ref(), None, 0.0);
    // 会员贴纸：`stickerFullTypeRegular.premium_animation` 非空时只有 Premium 能发。
    let premium = sticker
        .pointer("/full_type/premium_animation")
        .is_some_and(|animation| !animation.is_null());
    Some(StickerContract {
        set_id,
        file_id,
        emoji: sticker
            .get("emoji")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        format,
        cache,
        custom_emoji_id,
        width: int_of("/width").max(0) as u32,
        height: int_of("/height").max(0) as u32,
        thumbnail_file_id,
        thumb,
        is_favorite: false,
        premium,
    })
}

/// `getFavoriteStickers` / `getRecentStickers` / `getStickers` 的一项：set_id 在
/// 贴纸对象自身的 `set_id` 里，其余字段与 `getStickerSet` 的贴纸一致。
fn sticker_from_listing(sticker: &Value) -> Option<StickerContract> {
    let set_id = crate::store::models::int_field(sticker, "set_id").unwrap_or(0);
    sticker_from_json(set_id, sticker)
}

/// `{"@type":"stickers","stickers":[...]}` 回包。
fn parse_stickers(update: &Value) -> Vec<StickerContract> {
    update
        .get("stickers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(sticker_from_listing)
        .collect()
}

/// `stickerSetInfo.covers`：懒加载分组的占位封面。
fn parse_covers(set: &Value) -> Vec<StickerContract> {
    set.get("covers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(sticker_from_listing)
        .collect()
}

/// 已安装集合的种子：`stickerSetInfo` 的 id / 标题 / 总数 / 封面。
#[derive(Debug, Clone, PartialEq, Eq)]
struct InstalledSetSeed {
    id: i64,
    title: String,
    size: usize,
    covers: Vec<StickerContract>,
}

fn parse_installed_sets(update: &Value) -> Vec<InstalledSetSeed> {
    let Some(sets) = update.get("sets").and_then(Value::as_array) else {
        return Vec::new();
    };
    sets.iter()
        .filter_map(|set| {
            let id = crate::store::models::int_field(set, "id")?;
            let covers = parse_covers(set);
            let size = crate::store::models::int_field(set, "size")
                .unwrap_or(0)
                .max(0) as usize;
            Some(InstalledSetSeed {
                id,
                title: set
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                size: size.max(covers.len()),
                covers,
            })
        })
        .collect()
}

/// 集合列表合并：按 id 去重（同一 generation 的重复回包不叠加）。
fn merge_set_contracts(existing: &mut Vec<StickerSetContract>, incoming: Vec<StickerSetContract>) {
    for set in incoming {
        if let Some(slot) = existing.iter_mut().find(|item| item.id == set.id) {
            *slot = set;
        } else {
            existing.push(set);
        }
    }
}

/// 单个契约贴纸的本地状态同步（主文件 + 缩略图）。
fn sync_contract_cache(
    sticker: &mut StickerContract,
    files: &HashMap<i32, LocalFileState>,
    retry_at: &HashMap<i32, f64>,
    now: f64,
) {
    sticker.cache = resolve_cache(
        files.get(&sticker.file_id),
        retry_at.get(&sticker.file_id).copied(),
        now,
    );
    sticker.thumb = if sticker.thumbnail_file_id > 0 {
        resolve_cache(
            files.get(&sticker.thumbnail_file_id),
            retry_at.get(&sticker.thumbnail_file_id).copied(),
            now,
        )
    } else {
        MediaCache::Missing
    };
}

/// 搜索结果里的集合：每组 key 前缀区分来源（`search-set:`）。
fn parse_set_groups(update: &Value, key_prefix: &str) -> Vec<StickerGroupContract> {
    parse_installed_sets(update)
        .into_iter()
        .map(|seed| StickerGroupContract {
            key: format!("{key_prefix}{}", seed.id),
            title: seed.title,
            set_id: seed.id,
            kind: StickerGroupKind::Installed,
            size: seed.size,
            lazy: true,
            stickers: seed.covers,
        })
        .collect()
}

fn parse_sticker_sets(update: &Value) -> Vec<StickerSetContract> {
    let Some(sets) = update.get("sets").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for set in sets {
        let Some(id) = crate::store::models::int_field(set, "id") else {
            continue;
        };
        // 封面与会员标记：胶囊画封面贴纸，非会员在胶囊上看到锁标（与分组视图共用 parse_covers）。
        let covers = parse_covers(set);
        let cover = covers.first().cloned();
        let emoji = cover
            .as_ref()
            .map(|cover| cover.emoji.clone())
            .filter(|emoji| !emoji.is_empty())
            .unwrap_or_else(|| "★".to_owned());
        let premium = set
            .get("is_premium")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| covers.iter().any(|cover| cover.premium));
        out.push(StickerSetContract {
            id,
            title: set
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            emoji,
            installed: set
                .get("is_installed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            cover,
            premium,
        });
    }
    out
}

fn parse_sticker_set(update: &Value) -> Option<(i64, Vec<StickerContract>)> {
    let id = crate::store::models::int_field(update, "id")?;
    let contracts = update
        .get("stickers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|sticker| sticker_from_json(id, sticker))
        .collect::<Vec<_>>();
    Some((id, contracts))
}

/// 单个 `animation` 对象 -> GIF 契约；`is_saved` 由调用方按「已保存动图」列表给出。
fn gif_from_animation(animation: &Value, is_saved: bool) -> Option<GifContract> {
    let file = animation.get("animation").filter(|file| !file.is_null())?;
    let file_id = file_id_of(file)?;
    let int_of = |key: &str| crate::store::models::int_field(animation, key).unwrap_or(0);
    let thumbnail = animation.get("thumbnail").filter(|thumb| !thumb.is_null());
    let (thumb_id, thumb_cache) = thumbnail_file_id(thumbnail);
    let (preview_id, cache) = if thumb_id > 0 {
        (thumb_id, thumb_cache)
    } else {
        (
            file_id,
            resolve_cache(local_file_state(file).as_ref(), None, 0.0),
        )
    };
    Some(GifContract {
        file_id,
        thumbnail_file_id: if thumb_id > 0 { thumb_id } else { preview_id },
        width: int_of("width").max(0) as u32,
        height: int_of("height").max(0) as u32,
        duration: int_of("duration") as i32,
        cache,
        is_saved,
    })
}

fn parse_animations(update: &Value) -> Vec<GifContract> {
    update
        .get("animations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|animation| gif_from_animation(animation, false))
        .collect()
}

/// `inlineQueryResults`：只取 `inlineQueryResultAnimation` 里的 animation。
///
/// 返回 (结果列表, next_offset)；next_offset 非空表示还有下一页。
fn parse_inline_gifs(update: &Value) -> (Vec<GifContract>, String) {
    let next = update
        .get("next_offset")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let results = update
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|result| {
            result.get("@type").and_then(Value::as_str) == Some("inlineQueryResultAnimation")
        })
        .filter_map(|result| result.get("animation"))
        .filter_map(|animation| gif_from_animation(animation, false))
        .collect();
    (results, next)
}

/// `supergroupFullInfo.sticker_set_id`：当前会话的群组贴纸包（0 = 没有）。
fn parse_group_set_id(update: &Value) -> Option<i64> {
    let full = update.get("supergroup_full_info").unwrap_or(update);
    crate::store::models::int_field(full, "sticker_set_id")
}

/// 贴纸分组（浏览模式）：收藏 -> 最近 -> 已安装集合 -> 群组贴纸包。
///
/// 顺序固定（UI 每帧只读，不做二次排序）；「最近」里剔除已收藏的贴纸；
/// 已加载过的集合直接用 `loaded`，没加载的停在
/// `covers` 占位并标 `lazy`。
fn build_sticker_groups(
    favorites: &[StickerContract],
    recent: &[StickerContract],
    installed: &[InstalledSetSeed],
    loaded: &HashMap<i64, Vec<StickerContract>>,
    group_set: Option<StickerGroupContract>,
) -> Vec<StickerGroupContract> {
    let mut groups = Vec::new();
    if !favorites.is_empty() {
        groups.push(StickerGroupContract {
            key: "favorite".to_string(),
            title: crate::i18n::tr("FavoriteStickers", "收藏"),
            set_id: 0,
            kind: StickerGroupKind::Favorites,
            size: favorites.len(),
            lazy: false,
            stickers: favorites.to_vec(),
        });
    }
    let favorite_ids: HashSet<i32> = favorites.iter().map(|sticker| sticker.file_id).collect();
    let recent: Vec<StickerContract> = recent
        .iter()
        .filter(|sticker| !favorite_ids.contains(&sticker.file_id))
        .cloned()
        .collect();
    if !recent.is_empty() {
        groups.push(StickerGroupContract {
            key: "recent".to_string(),
            title: crate::i18n::tr("RecentStickers", "最近使用"),
            set_id: 0,
            kind: StickerGroupKind::Recent,
            size: recent.len(),
            lazy: false,
            stickers: recent,
        });
    }
    for seed in installed {
        let (stickers, lazy) = match loaded.get(&seed.id) {
            // H11：分组契约要跨帧持有 stickers，而 sets_cache 是下一次重建还要读的缓存，两份必须各有一份。
            Some(list) => (list.clone(), false),
            // H11：种子（installed）跨重建保留封面（下面 groups.retain 与本函数的 lazy 占位都靠它），只能复制进快照。
            None => (seed.covers.clone(), true),
        };
        let size = seed.size.max(stickers.len());
        groups.push(StickerGroupContract {
            key: format!("set:{}", seed.id),
            // H11：种子跨重建保留标题（下一次重建还要用），String 很小，复制一份。
            title: seed.title.clone(),
            set_id: seed.id,
            kind: StickerGroupKind::Installed,
            size,
            lazy,
            stickers,
        });
    }
    if let Some(group) = group_set {
        groups.push(group);
    }
    groups
}

/// 搜索态取搜索结果，清空查询回到浏览分组（浏览分组由来源重新构建，不缓存旧快照）。
fn search_or_browse(
    querying: bool,
    browse: Vec<StickerGroupContract>,
    search: Vec<StickerGroupContract>,
) -> Vec<StickerGroupContract> {
    if querying {
        search
    } else {
        browse
    }
}

/// 懒加载：该分组还需要补 `getStickerSet` 时返回 set id；已请求过的 key 记在
/// `requested` 里（只请求一次，失败时由调用方移除后重试）。
fn group_to_lazy_request(
    groups: &[StickerGroupContract],
    key: &str,
    requested: &HashSet<String>,
) -> Option<i64> {
    let group = groups.iter().find(|group| group.key == key)?;
    if !group.lazy || group.set_id == 0 || requested.contains(&group.key) {
        return None;
    }
    match group.kind {
        StickerGroupKind::Installed | StickerGroupKind::Group => Some(group.set_id),
        StickerGroupKind::Favorites | StickerGroupKind::Recent => None,
    }
}

/// 收藏 / 取消收藏：把同一张贴纸在所有来源里的勾选态一起翻转。
fn flip_favorite_flag(stickers: &mut [StickerContract], file_id: i32, favorite: bool) {
    for sticker in stickers.iter_mut() {
        if sticker.file_id == file_id {
            sticker.is_favorite = favorite;
        }
    }
}

/// GIF 列表合并：浏览模式「已保存动图」在最前，其次推荐 / 搜索流（按 file_id
/// 去重）；`is_saved` 始终以已保存列表为准。
fn merge_gif_lists(
    saved: &[GifContract],
    feed: &[GifContract],
    searching: bool,
) -> Vec<GifContract> {
    let saved_ids: HashSet<i32> = saved.iter().map(|gif| gif.file_id).collect();
    let mut out = Vec::new();
    if !searching {
        for gif in saved {
            // H11：gif_saved 是下一次刷新的缓存（收藏态翻转也读它），输出只能复制一份。
            let mut gif = gif.clone();
            gif.is_saved = true;
            out.push(gif);
        }
    }
    for gif in feed {
        if !searching && saved_ids.contains(&gif.file_id) {
            continue;
        }
        // H11：gif_feed 要留着继续分页 / 下次刷新，输出只能复制一份。
        let mut gif = gif.clone();
        gif.is_saved = saved_ids.contains(&gif.file_id);
        out.push(gif);
    }
    out
}

/// 选贴纸 -> sendSticker 的 inputMessageContent。
fn sticker_message_content(sticker: &StickerContract) -> td::InputMessageContent {
    td::InputMessageContent::inputMessageSticker {
        sticker: td::InputSticker::inputSticker {
            sticker: td::InputFile::inputFileId {
                id: sticker.file_id,
            },
            thumbnail: None,
            width: sticker.width as i32,
            height: sticker.height as i32,
        },
        emoji: sticker.emoji.clone(),
    }
}

/// 选 GIF -> sendAnimation 的 inputMessageContent。
fn gif_message_content(gif: &GifContract) -> td::InputMessageContent {
    td::InputMessageContent::inputMessageAnimation {
        animation: td::InputAnimation::inputAnimation {
            animation: td::InputFile::inputFileId { id: gif.file_id },
            thumbnail: None,
            added_sticker_file_ids: Vec::new(),
            duration: gif.duration,
            width: gif.width as i32,
            height: gif.height as i32,
        },
        caption: None,
        show_caption_above_media: false,
        has_spoiler: false,
    }
}

// Visible placeholders, not whole sticker sets, drive these offline requests.
impl App {
    pub(super) fn pump_sticker_outlines(&mut self) {
        if self.mock || self.tdlib.is_none() {
            return;
        }
        self.emoji_media.outline_requests.extend(
            crate::ui::components::sticker::take_missing_outlines()
                .into_iter()
                .filter(|id| *id > 0),
        );
        let generation = self.custom_emoji_generation();
        for &file_id in &self.emoji_media.outline_requests {
            // Queue deduplication is by file id within the active TDLib generation.
            // Retain until reply so queue overflow, send failure, and timeout retry.
            // true normalizes 100-unit custom emoji outlines to 512; ordinary
            // sticker paths are unchanged. Never request the clicked (3x) variant.
            let key = format!("sticker_outline:{generation}:{file_id}");
            self.queue.push(
                key,
                Priority::Normal,
                td::get_sticker_outline_svg_path(file_id, true, false),
            );
        }
    }

    /// Consume only our correlated replies, including empty/unsupported outlines.
    pub(super) fn note_sticker_outline(&mut self, extra: &str, update: &Value) -> bool {
        let Some(rest) = extra.strip_prefix("sticker_outline:") else {
            return false;
        };
        let Some((generation, file_id)) = rest.split_once(':') else {
            return true;
        };
        let generation = generation.parse::<u64>().ok();
        let file_id = file_id.parse::<i32>().ok().filter(|id| *id > 0);
        if generation != Some(self.custom_emoji_generation()) {
            return true;
        }
        if let Some(file_id) = file_id {
            self.emoji_media.outline_requests.remove(&file_id);
            let path = if update.get("@type").and_then(Value::as_str) == Some("text") {
                update
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            } else {
                // Unsupported older TDLib / unknown outline: stop re-requesting,
                // and leave the neutral loading placeholder instead of an emoji.
                ""
            };
            crate::ui::components::sticker::register_outline(file_id, path.to_owned());
        }
        true
    }
}

impl App {
    /// 打开 composer 表情面板时调用：补一个空 pane（已加载数据保留，切 tab 不闪）。
    pub(crate) fn emoji_media_open(&mut self) {
        if self.emoji_media.pane.is_none() {
            self.emoji_media.pane = Some(MediaPaneState::default());
        }
    }

    /// 每帧同步（只在本帧要画 composer picker 时调用）。
    pub(crate) fn emoji_media_sync(&mut self) {
        let composer_picker = matches!(
            self.emoji_picker.as_ref().map(|picker| picker.host),
            Some(crate::ui::overlays::emoji_picker::Host::Composer)
        );
        if !composer_picker {
            // 面板已关闭 / 换到别的宿主：撤掉本作用域还没开始的排队，
            // 别让旧位置的贴纸继续占着 TDLib 的下载队列。
            if self.emoji_media.interest.is_some() {
                self.emoji_media_reduce_download_scope(HashSet::new());
            }
            return;
        }
        if self.emoji_media.pane.is_none() {
            self.emoji_media.pane = Some(MediaPaneState::default());
        }
        #[cfg(feature = "demo")]
        self.emoji_media_ensure_demo();
        self.emoji_media_refresh_premium_user();
        // 胶囊行只在合集 / 会员态真的变化时重建：这两个来源都由 update 推送
        // 驱动，每帧无脑 clone 十几张封面贴纸纯属白烧 CPU。
        self.emoji_media_tick_set_pills();
        self.emoji_media_request_metadata();
        self.emoji_media_request_visible_lazy_groups();
        self.emoji_media_tick_search();
        self.emoji_media_ensure_gif_feed();
        self.emoji_media_request_files();
        self.emoji_media_sync_caches();
    }

    /// 贴纸集目录 / 收藏 / 最近 / 群组贴纸包 / 已保存动图的按需请求（带单飞与退避）。
    fn emoji_media_request_metadata(&mut self) {
        if self.mock {
            return;
        }
        let now = self.clock;
        let generation = self.custom_emoji_generation();
        let pane = self.emoji_media.pane.as_ref().and_then(|pane| pane.pane);
        let supergroup_id = self
            .selected_chat
            .and_then(|chat_id| self.chat_by_id(chat_id))
            .and_then(|chat| chat.supergroup_id);
        let media = &mut self.emoji_media;

        // 1) 贴纸集目录：面板打开或切到贴纸 tab 且目录为空时拉一次。
        if !media.sets_requested
            && media.installed.is_empty()
            && (pane.is_none() || pane == Some(MediaPane::Sticker))
            && now >= media.sets_retry_at
        {
            let key = sets_key(generation);
            if self.queue.push(
                key,
                Priority::Normal,
                td::get_installed_sticker_sets(td::StickerType::stickerTypeRegular),
            ) {
                media.sets_requested = true;
                media.sets_requested_at = now;
                media.sets_attempts = 0;
                let _ = self.queue.push(
                    trending_key(generation),
                    Priority::Low,
                    td::get_trending_sticker_sets(td::StickerType::stickerTypeRegular, 0, 100),
                );
            } else if media.sets_requested_at > 0.0
                && now - media.sets_requested_at > METADATA_TIMEOUT_SECS
            {
                media.sets_requested = false;
                media.sets_attempts = media.sets_attempts.saturating_add(1);
                media.sets_retry_at = now + super::custom_emoji::retry_delay(media.sets_attempts);
            }
        }

        // 2) 收藏 / 最近：打开贴纸 tab 时补齐一次；update* 推送会让它重新失效。
        if !media.sources_requested
            && (pane.is_none() || pane == Some(MediaPane::Sticker))
            && now >= media.sources_retry_at
        {
            let favorite_key = favorites_key(generation);
            if self
                .queue
                .push(favorite_key, Priority::Normal, td::get_favorite_stickers())
            {
                media.sources_requested = true;
                media.sources_requested_at = now;
                media.sources_attempts = 0;
                let _ = self.queue.push(
                    recent_key(generation),
                    Priority::Normal,
                    td::get_recent_stickers(false),
                );
            } else if media.sources_requested_at > 0.0
                && now - media.sources_requested_at > METADATA_TIMEOUT_SECS
            {
                media.sources_requested = false;
                media.sources_attempts = media.sources_attempts.saturating_add(1);
                media.sources_retry_at =
                    now + super::custom_emoji::retry_delay(media.sources_attempts);
            }
        }

        // 3) 群组贴纸包：当前会话是超级群 / 频道时查一次 full info 拿 sticker_set_id。
        match supergroup_id.filter(|id| *id > 0) {
            Some(supergroup_id) => {
                if media.group_supergroup_id != supergroup_id {
                    media.group_supergroup_id = supergroup_id;
                    media.group_set_id = 0;
                    media.group_info_requested = false;
                }
                if !media.group_info_requested && now >= media.group_info_retry_at {
                    let key = group_info_key(generation);
                    if self.queue.push(
                        key,
                        Priority::Low,
                        td::get_supergroup_full_info(supergroup_id),
                    ) {
                        media.group_info_requested = true;
                        media.group_info_at = now;
                    } else if media.group_info_at > 0.0
                        && now - media.group_info_at > METADATA_TIMEOUT_SECS
                    {
                        media.group_info_requested = false;
                        media.group_info_attempts = media.group_info_attempts.saturating_add(1);
                        media.group_info_retry_at =
                            now + super::custom_emoji::retry_delay(media.group_info_attempts);
                    }
                }
            }
            None => {
                media.group_supergroup_id = 0;
                media.group_set_id = 0;
                media.group_info_requested = true;
            }
        }

        // 5) 自定义 emoji 合集 / 推荐合集：按 generation 缓存，只拉一次（update 推送才失效）。
        if !media.custom_sets_requested
            && media.custom_sets.is_empty()
            && now >= media.custom_sets_retry_at
        {
            let key = custom_sets_key(generation);
            if self.queue.push(
                key,
                Priority::Normal,
                td::get_installed_sticker_sets(td::StickerType::stickerTypeCustomEmoji),
            ) {
                media.custom_sets_requested = true;
                media.custom_sets_requested_at = now;
                media.custom_sets_attempts = 0;
                let _ = self.queue.push(
                    trending_emoji_key(generation),
                    Priority::Low,
                    td::get_trending_sticker_sets(
                        td::StickerType::stickerTypeCustomEmoji,
                        0,
                        TRENDING_EMOJI_LIMIT,
                    ),
                );
            } else if media.custom_sets_requested_at > 0.0
                && now - media.custom_sets_requested_at > METADATA_TIMEOUT_SECS
            {
                media.custom_sets_requested = false;
                media.custom_sets_attempts = media.custom_sets_attempts.saturating_add(1);
                media.custom_sets_retry_at =
                    now + super::custom_emoji::retry_delay(media.custom_sets_attempts);
            }
        }

        // 4) 已保存动图：切到 GIF tab 时拉一次（updateSavedAnimations 会让它重新失效）。
        if pane == Some(MediaPane::Gif) && !media.gifs_requested && now >= media.gifs_retry_at {
            let key = gifs_key(generation);
            if self
                .queue
                .push(key, Priority::Normal, td::get_saved_animations())
            {
                media.gifs_requested = true;
                media.gifs_requested_at = now;
                media.gifs_attempts = 0;
            } else if media.gifs_requested_at > 0.0
                && now - media.gifs_requested_at > METADATA_TIMEOUT_SECS
            {
                media.gifs_requested = false;
                media.gifs_attempts = media.gifs_attempts.saturating_add(1);
                media.gifs_retry_at = now + super::custom_emoji::retry_delay(media.gifs_attempts);
            }
        }
    }

    /// 群的群组贴纸包契约（标题走 key；贴纸来自 getStickerSet 缓存）。
    fn emoji_media_group_contract(&self) -> Option<StickerGroupContract> {
        let set_id = self.emoji_media.group_set_id;
        if set_id == 0 {
            return None;
        }
        let (stickers, lazy) = match self.emoji_media.sets_cache.get(&set_id) {
            Some(list) => (list.clone(), false),
            None => (Vec::new(), true),
        };
        let size = stickers.len();
        Some(StickerGroupContract {
            key: "group".to_string(),
            title: crate::i18n::tr("GroupStickers", "群组表情包"),
            set_id,
            kind: StickerGroupKind::Group,
            size,
            lazy,
            stickers,
        })
    }

    /// 把浏览分组或搜索分组写回 `MediaPaneState`（顺序固定：收藏 -> 最近 -> 已安装
    /// -> 群组；搜索时为「直接命中 -> 命中集合」）。UI 每帧只读，这里只在数据变化时重建。
    fn emoji_media_refresh_groups(&mut self) {
        // demo 夹具的 pane 是手搓的（收藏 / 最近 / 已安装三组 + 收藏态），
        // 真实数据缓存这时是空的，重建会把分组清掉；demo 只用于样式截图，直接保留夹具。
        if self.mock {
            return;
        }
        let querying = !self.emoji_media.sticker_query.trim().is_empty();
        let browse = if querying {
            Vec::new()
        } else {
            let group = self.emoji_media_group_contract();
            // H11：`installed` 仍按引用传。种子要跨重建保留封面 / 标题（下次刷新与
            // `emoji_media_apply_favorite` 的封面翻转都读它），整份搬走会让已安装分组消失。
            build_sticker_groups(
                &self.emoji_media.favorites,
                &self.emoji_media.recent,
                &self.emoji_media.installed,
                &self.emoji_media.sets_cache,
                group,
            )
        };
        let mut search = Vec::new();
        if querying {
            if let Some(group) = self.emoji_media.search_sticker_group.clone() {
                search.push(group);
            }
            search.extend(self.emoji_media.search_set_groups.iter().cloned());
            // 远端集合按 set_id 去重后追加在已安装搜索结果之后。
            let mut seen: HashSet<i64> = search.iter().map(|group| group.set_id).collect();
            for group in self.emoji_media.search_remote_groups.iter() {
                if seen.insert(group.set_id) {
                    search.push(group.clone());
                }
            }
        }
        let mut groups = search_or_browse(querying, browse, search);
        groups.retain(|group| group.size > 0 || !group.stickers.is_empty());
        let searching = querying
            && (self.emoji_media.pending_sticker_query.is_some()
                || !(self.emoji_media.search_sets_done && self.emoji_media.search_stickers_done));
        if self.emoji_media.pane.is_none() {
            return;
        }
        let active = self.emoji_media.pane.as_ref().and_then(|pane| {
            pane.active_group
                .clone()
                .filter(|key| groups.iter().any(|group| &group.key == key))
                .or_else(|| groups.first().map(|group| group.key.clone()))
        });
        // H11：只记活跃分组的下标，贴纸列表直接借用，避免复制整组数据。
        let active_index = active
            .as_ref()
            .and_then(|key| groups.iter().position(|group| &group.key == key));
        let Some(pane) = self.emoji_media.pane.as_mut() else {
            return;
        };
        match active_index {
            Some(index) => {
                let group = &groups[index];
                // H11：pane.stickers（当前分组格子）与 pane.sticker_groups（滚动分组）各要一份，这里保留一份。
                pane.stickers = group.stickers.clone();
                pane.active_set = if group.set_id > 0 {
                    Some(group.set_id)
                } else {
                    None
                };
            }
            None => {
                pane.stickers.clear();
                pane.active_set = None;
            }
        }
        pane.active_group = active;
        pane.sticker_groups = groups;
        pane.sticker_searching = searching;
        pane.loading = false;
        if let Some(key) = self
            .emoji_media
            .pane
            .as_ref()
            .and_then(|pane| pane.active_group.clone())
        {
            self.emoji_media_request_lazy_group(&key);
        }
    }

    /// 滚到可视区的懒加载分组直接补拉贴纸集。
    ///
    /// 贴纸面板是「收藏 / 最近 / 每个已安装集合 …」的纵向分组，只有点了顶部
    /// 胶囊才会补拉是不够的——用户是滚下去的（也是在分组头进入视口时
    /// 发 `GetStickerSet`）。这里只处理 picker 回填的可见 key。
    fn emoji_media_request_visible_lazy_groups(&mut self) {
        if self.mock {
            return;
        }
        let visible: Vec<String> = self
            .emoji_picker
            .as_ref()
            .map(|picker| picker.media_visible().0.to_vec())
            .unwrap_or_default();
        for key in visible {
            self.emoji_media_request_lazy_group(&key);
        }
    }

    /// lazy 分组补拉 `getStickerSet`：同一个分组只请求一次，失败时撤回标记后重试。
    fn emoji_media_request_lazy_group(&mut self, key: &str) {
        if self.mock {
            return;
        }
        let Some(set_id) = self.emoji_media.pane.as_ref().and_then(|pane| {
            group_to_lazy_request(&pane.sticker_groups, key, &self.emoji_media.lazy_requested)
        }) else {
            return;
        };
        let now = self.clock;
        let generation = self.custom_emoji_generation();
        let media = &mut self.emoji_media;
        if !media.lazy_requested.insert(key.to_string()) {
            return;
        }
        if self.queue.push(
            set_key(generation, set_id),
            Priority::Normal,
            td::get_sticker_set(set_id),
        ) {
            media.set_requests.insert(set_id, now);
        } else {
            // 排队已满 / 已有同 key 在飞：撤掉标记，下一帧继续尝试（不写失败态）。
            media.lazy_requested.remove(key);
        }
    }

    /// 搜索防抖到点后的推进、GIF 机器人 / 分页请求的超时收敛（每帧一次）。
    fn emoji_media_tick_search(&mut self) {
        if self.mock {
            return;
        }
        let now = self.clock;
        if let Some((query, at)) = self.emoji_media.pending_sticker_query.clone() {
            if now >= at {
                self.emoji_media.pending_sticker_query = None;
                self.emoji_media_start_sticker_search(query);
            }
        }
        if let Some((query, at)) = self.emoji_media.pending_gif_query.clone() {
            if now >= at {
                self.emoji_media.pending_gif_query = None;
                self.emoji_media_start_gif_search(query);
            }
        }
        // 机器人还没解析出来但已经挂起了一页：解析完成后补发。
        if self.emoji_media.gif_wanted.is_some()
            && !self.emoji_media.gif_page_inflight
            && self.emoji_media.gif_bot_user_id > 0
        {
            self.emoji_media_dispatch_gif_page();
        }
        let stuck_bot = self.emoji_media.gif_bot_requested
            && self.emoji_media.gif_bot_at > 0.0
            && now - self.emoji_media.gif_bot_at > METADATA_TIMEOUT_SECS;
        if stuck_bot {
            let media = &mut self.emoji_media;
            media.gif_bot_requested = false;
            media.gif_wanted = None;
            media.gif_page_inflight = false;
            crate::ui::components::toast::error("GIF 搜索服务暂时不可用，请稍后重试");
            self.emoji_media_refresh_gifs();
        }
        let stuck_page = self.emoji_media.gif_page_inflight
            && self.emoji_media.gif_page_at > 0.0
            && now - self.emoji_media.gif_page_at > METADATA_TIMEOUT_SECS;
        if stuck_page {
            let media = &mut self.emoji_media;
            media.gif_page_inflight = false;
            media.gif_page_offset.clear();
            media.gif_has_more = false;
            crate::ui::components::toast::error("GIF 列表加载超时，请稍后重试");
            self.emoji_media_refresh_gifs();
        }
    }

    /// 贴纸搜索：searchInstalledStickerSets（命中集合）+ getStickers（直接命中贴纸）
    /// 两路并行；清空查询立即回到浏览分组。
    fn emoji_media_start_sticker_search(&mut self, query: String) {
        if self.mock {
            return;
        }
        let trimmed = query.trim().to_string();
        let generation = self.custom_emoji_generation();
        let chat_id = self.selected_chat.unwrap_or(0);
        {
            let media = &mut self.emoji_media;
            media.sticker_query = trimmed.clone();
            media.search_set_groups.clear();
            media.search_remote_groups.clear();
            media.search_sticker_group = None;
            if trimmed.is_empty() {
                media.search_sets_done = true;
                media.search_stickers_done = true;
                media.search_rev = media.search_rev.wrapping_add(1);
            } else {
                media.search_rev = media.search_rev.wrapping_add(1);
                media.search_sets_done = false;
                media.search_stickers_done = false;
            }
        }
        if trimmed.is_empty() {
            self.emoji_media_refresh_groups();
            return;
        }
        let rev = self.emoji_media.search_rev;
        let sets_queued = self.queue.push(
            sticker_search_sets_key(generation, rev),
            Priority::Normal,
            td::search_installed_sticker_sets(
                td::StickerType::stickerTypeRegular,
                trimmed.clone(),
                STICKER_SEARCH_SETS,
            ),
        );
        let stickers_queued = self.queue.push(
            sticker_search_stickers_key(generation, rev),
            Priority::Normal,
            td::get_stickers(
                td::StickerType::stickerTypeRegular,
                trimmed.clone(),
                STICKER_SEARCH_STICKERS,
                chat_id,
            ),
        );
        // 第三阶段：远端表情包；失败 / 空不影响前两阶段。
        let _ = self.queue.push(
            sticker_search_remote_key(generation, rev),
            Priority::Low,
            td::search_sticker_sets(td::StickerType::stickerTypeRegular, trimmed),
        );
        {
            let media = &mut self.emoji_media;
            if !sets_queued {
                media.search_sets_done = true;
            }
            if !stickers_queued {
                media.search_stickers_done = true;
            }
        }
        if !sets_queued && !stickers_queued {
            crate::ui::components::toast::error("贴纸搜索请求排队已满，请稍后重试");
        }
        self.emoji_media_refresh_groups();
    }

    /// GIF 搜索：走动图搜索机器人的 inline query；空查询回到推荐页。
    fn emoji_media_start_gif_search(&mut self, query: String) {
        if self.mock {
            return;
        }
        let trimmed = query.trim().to_string();
        {
            let media = &mut self.emoji_media;
            media.gif_query = trimmed.clone();
            media.gif_feed.clear();
            media.gif_next_offset.clear();
            media.gif_has_more = false;
            media.gif_page_inflight = false;
            media.gif_page_offset.clear();
            media.gif_wanted = None;
            media.gif_auto_requested = true;
        }
        if self.emoji_media.pane.as_ref().and_then(|pane| pane.pane) != Some(MediaPane::Gif) {
            return;
        }
        self.emoji_media_want_gif_page(trimmed, String::new());
        self.emoji_media_refresh_gifs();
    }

    /// GIF tab 空查询时自动拉一次推荐页（inline query 首页就是热门推荐）。
    fn emoji_media_ensure_gif_feed(&mut self) {
        if self.mock {
            return;
        }
        if self.emoji_media.pane.as_ref().and_then(|pane| pane.pane) != Some(MediaPane::Gif) {
            return;
        }
        if !self.emoji_media.gif_query.trim().is_empty()
            || self.emoji_media.gif_auto_requested
            || self.emoji_media.gif_page_inflight
        {
            return;
        }
        self.emoji_media.gif_auto_requested = true;
        self.emoji_media_want_gif_page(String::new(), String::new());
    }

    /// 记下要拉的一页 GIF；机器人还没解析出来就先挂起，解析完补发。
    fn emoji_media_want_gif_page(&mut self, query: String, offset: String) {
        if self.mock {
            return;
        }
        let media = &mut self.emoji_media;
        media.gif_page_rev = media.gif_page_rev.wrapping_add(1);
        media.gif_wanted = Some((query, offset, media.gif_page_rev));
        self.emoji_media_dispatch_gif_page();
    }

    fn emoji_media_dispatch_gif_page(&mut self) {
        let Some((query, offset, rev)) = self.emoji_media.gif_wanted.clone() else {
            return;
        };
        if rev != self.emoji_media.gif_page_rev {
            // 已被更新的查询取代：丢掉旧页。
            self.emoji_media.gif_wanted = None;
            return;
        }
        if self.emoji_media.gif_bot_user_id < 0 {
            // 机器人已确认不可用：丢掉挂起的页，不再每帧重试。
            self.emoji_media.gif_wanted = None;
            return;
        }
        if self.emoji_media.gif_bot_user_id == 0 {
            self.emoji_media_ensure_gif_bot();
            return;
        }
        let bot_user_id = self.emoji_media.gif_bot_user_id;
        let chat_id = self.selected_chat.unwrap_or(0);
        let generation = self.custom_emoji_generation();
        let now = self.clock;
        let queued = self.queue.push(
            gif_page_key(generation, rev),
            Priority::Normal,
            td::get_inline_query_results(bot_user_id, chat_id, query, offset.clone()),
        );
        let media = &mut self.emoji_media;
        if queued {
            media.gif_wanted = None;
            media.gif_page_inflight = true;
            media.gif_page_at = now;
            media.gif_page_offset = offset;
        } else {
            media.gif_page_inflight = false;
        }
        self.emoji_media_refresh_gifs();
    }

    /// 解析动图搜索机器人：getOption("animation_search_bot_username") -> searchPublicChat。
    fn emoji_media_ensure_gif_bot(&mut self) {
        if self.mock || self.emoji_media.gif_bot_requested || self.emoji_media.gif_bot_user_id != 0
        {
            return;
        }
        let generation = self.custom_emoji_generation();
        let now = self.clock;
        if self.emoji_media.gif_bot_username.is_empty() {
            let key = gif_bot_key(generation);
            if self.queue.push(
                key,
                Priority::Low,
                td::get_option("animation_search_bot_username".to_string()),
            ) {
                let media = &mut self.emoji_media;
                media.gif_bot_requested = true;
                media.gif_bot_at = now;
            }
            return;
        }
        let username = self.emoji_media.gif_bot_username.clone();
        let key = gif_bot_chat_key(generation);
        if self
            .queue
            .push(key, Priority::Low, td::search_public_chat(username))
        {
            let media = &mut self.emoji_media;
            media.gif_bot_requested = true;
            media.gif_bot_at = now;
        }
    }

    /// 已保存动图 + 推荐 / 搜索结果合并写回 pane（浏览模式已保存置顶）。
    fn emoji_media_refresh_gifs(&mut self) {
        let (list, has_more, searching, query) = {
            let media = &self.emoji_media;
            let query = media.gif_query.clone();
            let querying = !query.trim().is_empty();
            (
                merge_gif_lists(&media.gif_saved, &media.gif_feed, querying),
                media.gif_has_more,
                media.gif_page_inflight || media.pending_gif_query.is_some(),
                query,
            )
        };
        let Some(pane) = self.emoji_media.pane.as_mut() else {
            return;
        };
        pane.gifs = list;
        pane.gif_has_more = has_more;
        pane.gif_searching = searching;
        pane.gif_query = query;
        pane.loading = false;
    }

    /// `updateSavedAnimations` 推送：已保存动图失效，面板开着时下一帧重新拉。
    pub(crate) fn emoji_media_invalidate_saved_animations(&mut self) {
        let media = &mut self.emoji_media;
        media.gifs_requested = false;
        media.gifs_retry_at = 0.0;
    }

    /// `updateFavoriteStickers` / `updateRecentStickers` 推送：收藏 / 最近失效。
    pub(crate) fn emoji_media_invalidate_sticker_sources(&mut self) {
        let media = &mut self.emoji_media;
        media.sources_requested = false;
        media.sources_retry_at = 0.0;
    }

    /// `updateInstalledStickerSets(stickerTypeCustomEmoji)`：自定义 emoji 合集失效重拉。
    pub(crate) fn emoji_media_invalidate_custom_sets(&mut self) {
        let media = &mut self.emoji_media;
        media.custom_sets_requested = false;
        media.custom_sets_retry_at = 0.0;
        media.custom_sets.clear();
        self.emoji_media_refresh_set_pills();
    }

    /// `updateTrendingStickerSets`：推荐 emoji 合集失效重拉。
    pub(crate) fn emoji_media_invalidate_trending_sets(&mut self) {
        let media = &mut self.emoji_media;
        media.trending_emoji_requested = false;
        media.trending_emoji_retry_at = 0.0;
        media.trending_emoji.clear();
        self.emoji_media_refresh_set_pills();
    }

    /// 每帧轻量检查：合集或会员态与 pane 里的不一致时才重建胶囊行。
    ///
    /// `refresh_set_pills` 会把两份合集整段 clone 进 pane；面板开着时每帧都做
    /// 一次是纯粹的白烧（十几张封面贴纸 + 每张的路径字符串）。
    fn emoji_media_tick_set_pills(&mut self) {
        let premium = self.emoji_media_premium_user();
        let stale = match self.emoji_media.pane.as_ref() {
            Some(pane) => {
                pane.premium_user != premium
                    || pane.custom_emoji_sets.len() != self.emoji_media.custom_sets.len()
                    || pane.trending_sets.len() != self.emoji_media.trending_emoji.len()
                    || pane
                        .custom_emoji_sets
                        .iter()
                        .zip(self.emoji_media.custom_sets.iter())
                        .any(|(a, b)| a.id != b.id)
                    || pane
                        .trending_sets
                        .iter()
                        .zip(self.emoji_media.trending_emoji.iter())
                        .any(|(a, b)| a.id != b.id)
            }
            None => false,
        };
        if stale {
            self.emoji_media_refresh_set_pills();
        }
    }

    /// 把自定义 / 推荐 emoji 合集与会员态写回 pane（胶囊行只读这一份）。
    fn emoji_media_refresh_set_pills(&mut self) {
        if self.mock {
            // demo 的胶囊夹具是手搓的，真实缓存为空；每帧覆盖会把截图用的合集清掉。
            return;
        }
        let premium_user = self.emoji_media_premium_user();
        let custom = self.emoji_media.custom_sets.clone();
        let trending = self.emoji_media.trending_emoji.clone();
        if let Some(pane) = self.emoji_media.pane.as_mut() {
            pane.custom_emoji_sets = custom;
            pane.trending_sets = trending;
            pane.premium_user = premium_user;
        }
    }

    /// 当前用户是否 Premium：`getMe` 存下来的自有用户 `is_premium`。
    pub(crate) fn emoji_media_premium_user(&self) -> bool {
        self.self_user_id
            .and_then(|id| self.users.get(&id))
            .map(|user| user.is_premium)
            .unwrap_or(false)
    }

    /// 会员态刷新：me / user 更新时调用，面板开着就同步到 pane。
    pub(crate) fn emoji_media_refresh_premium_user(&mut self) {
        if self.mock {
            // demo 固定非会员视角（锁标 / PremiumRequired 截图验收）。
            return;
        }
        let premium = self.emoji_media_premium_user();
        if let Some(pane) = self.emoji_media.pane.as_mut() {
            if pane.premium_user != premium {
                pane.premium_user = premium;
            }
        }
    }

    /// 为当前 pane 里可见的格子调度文件下载（只调用 request_download，不自己算路径）。
    ///
    /// 分段虚拟化的贴纸分组只排「上一帧真的画进可视区」的格子：一个已安装集合
    /// 就有几十张，整目录入队会把 `DOWNLOAD_PENDING_MAX` 占满、把缩略图挤到
    /// 最后，表现就是「打开很久只有骨架」。可见集合由 picker 每帧回填。
    fn emoji_media_request_files(&mut self) {
        if self.mock {
            return;
        }
        let Some(picker) = self.emoji_picker.as_ref() else {
            // 面板已关闭：撤掉本作用域还没开始的排队，别让上一位用户留下的
            // 几百张贴纸继续占着 TDLib 下载队列。
            if self.emoji_media.interest.is_some() {
                self.emoji_media_reduce_download_scope(HashSet::new());
            }
            return;
        };
        let scrolling = picker.media_is_scrolling();
        let (_, visible_thumbs, visible_mains) = picker.media_visible();
        let mut thumbs = visible_thumbs.to_vec();
        let mut mains = visible_mains.to_vec();
        let visible_covers = picker.media_visible_covers().to_vec();
        if scrolling {
            // 滚动途中不按旧视口下载：先把本作用域的排队撤掉，等停下来（settle）
            // 再按新视口重新入队。旧位置的图留在队列里正是「停下后一直不出图」的根源。
            if self.emoji_media.interest.is_some() {
                self.emoji_media_reduce_download_scope(HashSet::new());
            }
            return;
        }
        // 只给真正画进视口的格子排下载。picker 在滚动途中不登记可见集合，
        // 宿主因此不会提交「只是路过」的格子或离屏的合集封面。
        if let Some(pane) = self.emoji_media.pane.as_ref() {
            for file_id in visible_covers {
                let cover = pane
                    .custom_emoji_sets
                    .iter()
                    .chain(pane.trending_sets.iter())
                    .filter_map(|set| set.cover.as_ref())
                    .find(|cover| cover.file_id == file_id);
                let Some(cover) = cover else {
                    continue;
                };
                if cover.thumbnail_file_id > 0 {
                    thumbs.push(cover.thumbnail_file_id);
                }
                mains.push(cover.file_id);
            }
        }
        let mut keep: HashSet<i32> = HashSet::new();
        keep.extend(thumbs.iter().copied());
        keep.extend(mains.iter().copied());
        // 可见集合变化就收敛一次：未发出的丢、已发出的让 TDLib 撤未开始的。
        if self.emoji_media.interest.as_ref() != Some(&keep) {
            self.emoji_media_reduce_download_scope(keep);
        }
        if thumbs.is_empty() && mains.is_empty() {
            return;
        }
        thumbs.sort_unstable();
        thumbs.dedup();
        mains.sort_unstable();
        mains.dedup();
        // 缩略图先下（能立刻出真实缩略图），完整文件随后。
        self.emoji_media_enqueue_downloads(&thumbs, Priority::Normal);
        self.emoji_media_enqueue_downloads(&mains, Priority::Low);
    }

    /// 把表情 / 贴纸面板的下载兴趣集合收敛到 `keep`。
    ///
    /// 未开始排队的立即丢弃；已交给 TDLib 的用 `cancelDownloadFile(only_if_pending=true)`
    /// 撤掉还没开始的那些（已开始的不打断）。其它作用域（头像 / 媒体）不受影响。
    fn emoji_media_reduce_download_scope(&mut self, keep: HashSet<i32>) {
        let now = self.clock;
        let cancels = self
            .queue
            .reduce_download_scope(DownloadScope::EmojiMedia, &keep, now);
        for cancel in cancels {
            if let Err(error) = self.send_result(crate::tdlib::api::TdRequest::from(cancel)) {
                eprintln!("[emoji-media] 取消未开始的下载失败: {error}");
            }
        }
        // 滚动取消会让文件落到 Failed 并带 5s 退避；重新可见时要立刻重试，
        // 不能让人对着骨架再等一轮退避。
        for file_id in &keep {
            self.emoji_media.file_retry_at.remove(file_id);
        }
        self.emoji_media.interest = Some(keep);
    }

    fn emoji_media_enqueue_downloads(&mut self, file_ids: &[i32], priority: Priority) {
        let now = self.clock;
        let media = &mut self.emoji_media;
        for &file_id in file_ids {
            if file_id <= 0 {
                continue;
            }
            if matches!(media.files.get(&file_id), Some(LocalFileState::Ready(_))) {
                continue;
            }
            if media
                .file_retry_at
                .get(&file_id)
                .is_some_and(|at| *at > now)
            {
                continue;
            }
            media.tracked.insert(file_id);
            if !self.queue.request_download_scoped(
                file_id,
                priority,
                now,
                DownloadScope::EmojiMedia,
            ) {
                // 已经在别的模块下载 / 排队满：下一帧再看（updateFile 会补状态）。
                media.file_retry_at.insert(file_id, now + 2.0);
                continue;
            }
            media.files.insert(file_id, LocalFileState::Downloading);
            media.file_retry_at.remove(&file_id);
        }
    }

    /// 把 files 表投影到契约的 MediaCache（逐帧调用，格子状态永不假成功）。
    fn emoji_media_sync_caches(&mut self) {
        if self.mock {
            // demo 夹具直接给 Ready(path)，不经过下载调度；别被空 files 表覆盖成 Missing。
            return;
        }
        let now = self.clock;
        let media = &mut self.emoji_media;
        let files = &media.files;
        let retry_at = &media.file_retry_at;
        let Some(pane) = media.pane.as_mut() else {
            return;
        };
        for sticker in pane.stickers.iter_mut() {
            sticker.cache = resolve_cache(
                files.get(&sticker.file_id),
                retry_at.get(&sticker.file_id).copied(),
                now,
            );
            sticker.thumb = if sticker.thumbnail_file_id > 0 {
                resolve_cache(
                    files.get(&sticker.thumbnail_file_id),
                    retry_at.get(&sticker.thumbnail_file_id).copied(),
                    now,
                )
            } else {
                MediaCache::Missing
            };
        }
        for set in pane
            .custom_emoji_sets
            .iter_mut()
            .chain(pane.trending_sets.iter_mut())
        {
            if let Some(cover) = set.cover.as_mut() {
                sync_contract_cache(cover, files, retry_at, now);
            }
        }
        // 分组网格里的格子状态必须一起同步：贴纸面板画的是 `sticker_groups`，
        // 只同步 `pane.stickers`（单集合平铺）会让分组格子永远停在骨架。
        for group in pane.sticker_groups.iter_mut() {
            for sticker in group.stickers.iter_mut() {
                sync_contract_cache(sticker, files, retry_at, now);
            }
        }
        for gif in pane.gifs.iter_mut() {
            let preview = if gif.thumbnail_file_id > 0 {
                gif.thumbnail_file_id
            } else {
                gif.file_id
            };
            gif.cache = resolve_cache(files.get(&preview), retry_at.get(&preview).copied(), now);
        }
    }

    /// 已安装贴纸集目录回包。
    /// `getInstalledStickerSets` / `getTrendingStickerSets` / `searchInstalledStickerSets` 回包。
    pub(super) fn note_emoji_media_sticker_sets(&mut self, extra: &str, update: &Value) {
        let installed = extra.starts_with("emoji_media_sets:");
        let trending = extra.starts_with("emoji_media_trending:");
        let search = extra.starts_with("emoji_media_search_sets:");
        let remote = extra.starts_with("emoji_media_search_remote:");
        let custom = extra.starts_with("emoji_media_custom_sets:");
        let trending_emoji = extra.starts_with("emoji_media_trending_emoji:");
        if !installed && !trending && !search && !remote && !custom && !trending_emoji {
            return;
        }
        if key_generation(extra) != Some(self.custom_emoji_generation()) {
            return;
        }
        if (search || remote) && key_payload(extra) != Some(self.emoji_media.search_rev as i64) {
            return; // 旧查询的回包
        }
        let sets = parse_sticker_sets(update);
        if custom || trending_emoji {
            // 自定义 / 推荐 emoji 合集：写进 pane 的胶囊行，不进贴纸分组目录。
            let list_premium = update
                .get("is_premium")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if list_premium {
                eprintln!(
                    "[emoji_media] 推荐 emoji 合集含会员贴纸（{} 个集合）",
                    sets.len()
                );
            }
            if custom {
                merge_set_contracts(&mut self.emoji_media.custom_sets, sets);
                self.emoji_media.custom_sets_attempts = 0;
            } else {
                merge_set_contracts(&mut self.emoji_media.trending_emoji, sets);
                self.emoji_media.trending_emoji_attempts = 0;
            }
            self.emoji_media_refresh_set_pills();
            return;
        }
        if let Some(media) = self.emoji_media.pane.as_mut() {
            for set in sets {
                if !media.sticker_sets.iter().any(|item| item.id == set.id) {
                    media.sticker_sets.push(set);
                }
            }
        }
        if search {
            self.emoji_media.search_set_groups = parse_set_groups(update, "search-set:");
            self.emoji_media.search_sets_done = true;
        } else if remote {
            self.emoji_media.search_remote_groups = parse_set_groups(update, "search-set:");
        } else if installed {
            self.emoji_media.installed = parse_installed_sets(update);
            self.emoji_media.sets_attempts = 0;
        }
        self.emoji_media_refresh_groups();
    }

    /// `getFavoriteStickers` / `getRecentStickers` / `getStickers` 回包（统一是 `stickers`）。
    pub(super) fn note_emoji_media_stickers(&mut self, extra: &str, update: &Value) {
        if key_generation(extra) != Some(self.custom_emoji_generation()) {
            return;
        }
        if extra.starts_with("emoji_media_favorites:") {
            let mut stickers = parse_stickers(update);
            for sticker in stickers.iter_mut() {
                sticker.is_favorite = true;
            }
            self.emoji_media.favorites = stickers;
            self.emoji_media_refresh_groups();
            return;
        }
        if extra.starts_with("emoji_media_recent:") {
            let favorites = self.emoji_media_favorite_ids();
            let mut stickers = parse_stickers(update);
            for sticker in stickers.iter_mut() {
                sticker.is_favorite = favorites.contains(&sticker.file_id);
            }
            self.emoji_media.recent = stickers;
            self.emoji_media_refresh_groups();
            return;
        }
        if !extra.starts_with("emoji_media_search_stickers:") {
            return;
        }
        if key_payload(extra) != Some(self.emoji_media.search_rev as i64) {
            return; // 旧查询的回包
        }
        let favorites = self.emoji_media_favorite_ids();
        let mut stickers = parse_stickers(update);
        for sticker in stickers.iter_mut() {
            sticker.is_favorite = favorites.contains(&sticker.file_id);
        }
        let query = self.emoji_media.sticker_query.trim().to_string();
        self.emoji_media.search_sticker_group = Some(StickerGroupContract {
            key: "search-stickers".to_string(),
            title: format!(
                "{}「{}」",
                crate::i18n::tr("MediaStickerSearchTitle", "贴纸"),
                query
            ),
            set_id: 0,
            kind: StickerGroupKind::Installed,
            size: stickers.len(),
            lazy: false,
            stickers,
        });
        self.emoji_media.search_stickers_done = true;
        self.emoji_media_refresh_groups();
    }

    /// `getStickerSet` 回包（regular 贴纸集 / 群组贴纸包）。
    pub(super) fn note_emoji_media_set(&mut self, extra: &str, update: &Value) {
        let Some(rest) = extra.strip_prefix("emoji_media_set:") else {
            return;
        };
        let mut parts = rest.split(':');
        let generation = parts.next().and_then(|value| value.parse::<u64>().ok());
        let set_id = parts.next().and_then(|value| value.parse::<i64>().ok());
        let (Some(generation), Some(set_id)) = (generation, set_id) else {
            return;
        };
        if generation != self.custom_emoji_generation() {
            return;
        }
        self.emoji_media.set_requests.remove(&set_id);
        match parse_sticker_set(update) {
            Some((parsed_id, stickers)) => {
                self.emoji_media
                    .sets_cache
                    // H11：sets_cache 是下一次重建要读的缓存；原始 Vec 在下面移交给 pane.stickers，这里先给缓存留一份。
                    .insert(parsed_id, stickers.clone());
                self.emoji_media.set_retry_at.remove(&parsed_id);
                self.emoji_media.set_attempts.remove(&parsed_id);
                let media = &mut self.emoji_media;
                if let Some(pane) = media.pane.as_mut() {
                    for group in pane.sticker_groups.iter_mut() {
                        if group.set_id == parsed_id {
                            // H11：滚动分组与 pane.stickers（当前分组）是两份容器，原件在下面移动给 pane.stickers，这里复制一份。
                            group.stickers = stickers.clone();
                            group.size = stickers.len();
                            group.lazy = false;
                        }
                    }
                    if pane.active_set == Some(parsed_id) {
                        pane.stickers = stickers;
                    }
                    pane.loading = false;
                }
                self.emoji_media_refresh_groups();
            }
            None => {
                // 回包不是 stickerSet（版本不一致 / 空包）：撤回 lazy 标记，退避后重试。
                eprintln!("[emoji_media] getStickerSet {set_id} 回包不是 stickerSet");
                let attempts = self.emoji_media.set_attempts.entry(set_id).or_insert(0);
                *attempts = attempts.saturating_add(1);
                self.emoji_media.set_retry_at.insert(
                    set_id,
                    self.clock + super::custom_emoji::retry_delay(*attempts),
                );
                let keys = self
                    .emoji_media
                    .pane
                    .as_ref()
                    .map(|pane| {
                        pane.sticker_groups
                            .iter()
                            .filter(|group| group.set_id == set_id)
                            .map(|group| group.key.clone())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                for key in keys {
                    self.emoji_media.lazy_requested.remove(&key);
                }
            }
        }
    }

    /// `getSavedAnimations` 回包：整份已保存动图（is_saved = true）。
    pub(super) fn note_emoji_media_gifs(&mut self, extra: &str, update: &Value) {
        if !extra.starts_with("emoji_media_gifs:") {
            return;
        }
        if key_generation(extra) != Some(self.custom_emoji_generation()) {
            return;
        }
        let mut gifs = parse_animations(update);
        for gif in gifs.iter_mut() {
            gif.is_saved = true;
        }
        let media = &mut self.emoji_media;
        media.gifs_requested = true;
        media.gifs_attempts = 0;
        media.gif_saved = gifs;
        self.emoji_media_refresh_gifs();
    }

    /// `inlineQueryResults` 回包：首页替换，续页按 file_id 追加去重。
    pub(super) fn note_emoji_media_inline_results(&mut self, extra: &str, update: &Value) {
        if !extra.starts_with("emoji_media_gif_page:") {
            return;
        }
        if key_generation(extra) != Some(self.custom_emoji_generation()) {
            return;
        }
        if key_payload(extra) != Some(self.emoji_media.gif_page_rev as i64) {
            return; // 旧查询的页
        }
        let first_page = self.emoji_media.gif_page_offset.is_empty();
        let (results, next_offset) = parse_inline_gifs(update);
        let media = &mut self.emoji_media;
        if first_page {
            media.gif_feed = results;
        } else {
            let existing: HashSet<i32> = media.gif_feed.iter().map(|gif| gif.file_id).collect();
            media.gif_feed.extend(
                results
                    .into_iter()
                    .filter(|gif| !existing.contains(&gif.file_id)),
            );
        }
        media.gif_next_offset = next_offset;
        media.gif_has_more = !media.gif_next_offset.is_empty();
        media.gif_page_inflight = false;
        media.gif_page_offset.clear();
        self.emoji_media_refresh_gifs();
    }

    /// `getOption("animation_search_bot_username")` 回包。
    pub(super) fn note_emoji_media_gif_bot(&mut self, extra: &str, update: &Value) {
        if !extra.starts_with("emoji_media_gif_bot:") {
            return;
        }
        if key_generation(extra) != Some(self.custom_emoji_generation()) {
            return;
        }
        let username = update
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let media = &mut self.emoji_media;
        media.gif_bot_requested = false;
        media.gif_bot_username = if username.is_empty() {
            GIF_BOT_DEFAULT.to_string()
        } else {
            username
        };
        self.emoji_media_ensure_gif_bot();
    }

    /// `searchPublicChat` 回包：取机器人 user id（getInlineQueryResults 要 user id）。
    pub(super) fn note_emoji_media_bot_chat(&mut self, extra: &str, chat: &Value) {
        if !extra.starts_with("emoji_media_gif_bot_chat:") {
            return;
        }
        if key_generation(extra) != Some(self.custom_emoji_generation()) {
            return;
        }
        let user_id = crate::store::models::int_at(chat, "/type/user_id").unwrap_or(0);
        let media = &mut self.emoji_media;
        media.gif_bot_requested = false;
        if user_id <= 0 {
            // -1 = 本会话确认不可用，避免每次搜索都重试同一个机器人。
            media.gif_bot_user_id = -1;
            crate::ui::components::toast::error("GIF 搜索机器人不可用");
            return;
        }
        media.gif_bot_user_id = user_id;
        self.emoji_media_dispatch_gif_page();
    }

    /// `supergroupFullInfo` 回包：群组贴纸包 id（0 = 没有）。
    pub(super) fn note_emoji_media_group_info(&mut self, extra: &str, update: &Value) {
        if !extra.starts_with("emoji_media_group_info:") {
            return;
        }
        if key_generation(extra) != Some(self.custom_emoji_generation()) {
            return;
        }
        let media = &mut self.emoji_media;
        media.group_info_requested = true;
        media.group_info_attempts = 0;
        media.group_set_id = parse_group_set_id(update).unwrap_or(0);
        self.emoji_media_refresh_groups();
    }

    /// 收藏 / 移除最近 / 保存动图的 `ok` 回包：落本地状态并给 toast。
    pub(super) fn note_emoji_media_ok(&mut self, extra: &str) {
        if key_generation(extra) != Some(self.custom_emoji_generation()) {
            return;
        }
        let Some(file_id) = key_payload(extra).map(|value| value as i32) else {
            return;
        };
        if extra.starts_with("emoji_media_toggle_favorite:") {
            let favorite = !self
                .emoji_media
                .favorites
                .iter()
                .any(|sticker| sticker.file_id == file_id);
            self.emoji_media_apply_favorite(file_id, favorite);
            let (key, fallback) = if favorite {
                ("AddedToFavorites", "已加入收藏")
            } else {
                ("RemovedFromFavorites", "已移出收藏")
            };
            crate::ui::components::toast::success(crate::i18n::tr(key, fallback));
            return;
        }
        if extra.starts_with("emoji_media_remove_recent:") {
            self.emoji_media_remove_recent_item(file_id);
            crate::ui::components::toast::success(crate::i18n::tr(
                "MediaRemovedFromRecent",
                "已从最近使用中移除",
            ));
            return;
        }
        if extra.starts_with("emoji_media_toggle_saved:") {
            self.emoji_media_apply_saved(file_id);
        }
    }

    fn emoji_media_favorite_ids(&self) -> HashSet<i32> {
        self.emoji_media
            .favorites
            .iter()
            .map(|sticker| sticker.file_id)
            .collect()
    }

    fn emoji_media_find_sticker(&self, file_id: i32) -> Option<StickerContract> {
        let media = &self.emoji_media;
        media
            .favorites
            .iter()
            .find(|sticker| sticker.file_id == file_id)
            .or_else(|| {
                media
                    .recent
                    .iter()
                    .find(|sticker| sticker.file_id == file_id)
            })
            .or_else(|| {
                media
                    .sets_cache
                    .values()
                    .flat_map(|list| list.iter())
                    .find(|sticker| sticker.file_id == file_id)
            })
            .or_else(|| {
                media.pane.as_ref().and_then(|pane| {
                    pane.stickers
                        .iter()
                        .find(|sticker| sticker.file_id == file_id)
                })
            })
            .cloned()
    }

    /// 收藏状态落地：翻转所有来源里的勾选态，收藏分组随之增删。
    fn emoji_media_apply_favorite(&mut self, file_id: i32, favorite: bool) {
        let mut sticker = self.emoji_media_find_sticker(file_id);
        if favorite && sticker.is_none() {
            crate::ui::components::toast::error("贴纸数据已失效，请重新打开表情面板");
            return;
        }
        let media = &mut self.emoji_media;
        flip_favorite_flag(&mut media.favorites, file_id, favorite);
        flip_favorite_flag(&mut media.recent, file_id, favorite);
        for seed in media.installed.iter_mut() {
            flip_favorite_flag(&mut seed.covers, file_id, favorite);
        }
        for list in media.sets_cache.values_mut() {
            flip_favorite_flag(list, file_id, favorite);
        }
        if let Some(group) = media.search_sticker_group.as_mut() {
            flip_favorite_flag(&mut group.stickers, file_id, favorite);
        }
        for group in media.search_set_groups.iter_mut() {
            flip_favorite_flag(&mut group.stickers, file_id, favorite);
        }
        if let Some(pane) = media.pane.as_mut() {
            for group in pane.sticker_groups.iter_mut() {
                flip_favorite_flag(&mut group.stickers, file_id, favorite);
            }
            flip_favorite_flag(&mut pane.stickers, file_id, favorite);
        }
        if favorite {
            if let Some(sticker) = sticker.as_mut() {
                sticker.is_favorite = true;
                if !media.favorites.iter().any(|item| item.file_id == file_id) {
                    media.favorites.push(sticker.clone());
                }
            }
        } else {
            media.favorites.retain(|item| item.file_id != file_id);
        }
        self.emoji_media_refresh_groups();
    }

    fn emoji_media_remove_recent_item(&mut self, file_id: i32) {
        {
            let media = &mut self.emoji_media;
            media.recent.retain(|sticker| sticker.file_id != file_id);
            if let Some(pane) = media.pane.as_mut() {
                for group in pane.sticker_groups.iter_mut() {
                    if group.kind == StickerGroupKind::Recent {
                        group.stickers.retain(|sticker| sticker.file_id != file_id);
                        group.size = group.stickers.len();
                    }
                }
            }
        }
        self.emoji_media_refresh_groups();
    }

    /// 动图保存状态落地：已保存列表增删 + toast。
    fn emoji_media_apply_saved(&mut self, file_id: i32) {
        let saved = self
            .emoji_media
            .gif_saved
            .iter()
            .any(|gif| gif.file_id == file_id);
        if saved {
            self.emoji_media
                .gif_saved
                .retain(|gif| gif.file_id != file_id);
            crate::ui::components::toast::success(crate::i18n::tr(
                "MediaGifRemoved",
                "已移出已保存动图",
            ));
        } else {
            let gif = self
                .emoji_media
                .gif_feed
                .iter()
                .find(|gif| gif.file_id == file_id)
                .or_else(|| {
                    self.emoji_media
                        .pane
                        .as_ref()
                        .and_then(|pane| pane.gifs.iter().find(|gif| gif.file_id == file_id))
                })
                .cloned();
            match gif {
                Some(mut gif) => {
                    gif.is_saved = true;
                    self.emoji_media.gif_saved.insert(0, gif);
                    crate::ui::components::toast::success(crate::i18n::tr(
                        "MediaGifSaved",
                        "已加入已保存动图",
                    ));
                }
                None => {
                    crate::ui::components::toast::error("动图数据已失效，请重新打开表情面板");
                }
            }
        }
        self.emoji_media_refresh_gifs();
    }

    /// 文件更新（updateFile / file 回包）：只处理自己 tracked 的 file_id。
    pub(crate) fn note_emoji_media_file(&mut self, file: &Value) {
        let Some(file_id) = file_id_of(file) else {
            return;
        };
        if !self.emoji_media.tracked.contains(&file_id) {
            return;
        }
        match local_file_state(file) {
            Some(LocalFileState::Ready(path)) => {
                self.emoji_media
                    .files
                    .insert(file_id, LocalFileState::Ready(path));
            }
            Some(LocalFileState::Downloading) => {
                self.emoji_media
                    .files
                    .insert(file_id, LocalFileState::Downloading);
            }
            Some(LocalFileState::Failed) | None => {
                // 下载被取消 / 失败：从 Downloading 收敛到 Failed，退避后重试。
                if matches!(
                    self.emoji_media.files.get(&file_id),
                    Some(LocalFileState::Downloading)
                ) {
                    self.emoji_media
                        .files
                        .insert(file_id, LocalFileState::Failed);
                    self.emoji_media
                        .file_retry_at
                        .insert(file_id, self.clock + DOWNLOAD_RETRY_SECS);
                }
            }
        }
    }

    /// 媒体请求失败的统一收敛（toast + 退避重试，不静默）。
    pub(super) fn note_emoji_media_error(&mut self, extra: &str, message: &str) {
        if extra.starts_with("emoji_media_send_") {
            crate::ui::components::toast::error(format!("发送失败：{message}"));
            return;
        }
        if extra.starts_with("emoji_media_sets:") {
            self.emoji_media.sets_requested = false;
            self.emoji_media.sets_attempts = self.emoji_media.sets_attempts.saturating_add(1);
            self.emoji_media.sets_retry_at =
                self.clock + super::custom_emoji::retry_delay(self.emoji_media.sets_attempts);
            crate::ui::components::toast::error(format!("贴纸面板加载失败：{message}"));
            return;
        }
        if let Some(rest) = extra.strip_prefix("emoji_media_set:") {
            if let Some(set_id) = rest
                .split(':')
                .nth(1)
                .and_then(|value| value.parse::<i64>().ok())
            {
                self.emoji_media.set_requests.remove(&set_id);
                let attempts = self.emoji_media.set_attempts.entry(set_id).or_insert(0);
                *attempts = attempts.saturating_add(1);
                self.emoji_media.set_retry_at.insert(
                    set_id,
                    self.clock + super::custom_emoji::retry_delay(*attempts),
                );
                let keys = self
                    .emoji_media
                    .pane
                    .as_ref()
                    .map(|pane| {
                        pane.sticker_groups
                            .iter()
                            .filter(|group| group.set_id == set_id)
                            .map(|group| group.key.clone())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                for key in keys {
                    self.emoji_media.lazy_requested.remove(&key);
                }
            }
            crate::ui::components::toast::error(format!("贴纸集加载失败：{message}"));
            return;
        }
        if extra.starts_with("emoji_media_gifs:") {
            self.emoji_media.gifs_requested = false;
            self.emoji_media.gifs_attempts = self.emoji_media.gifs_attempts.saturating_add(1);
            self.emoji_media.gifs_retry_at =
                self.clock + super::custom_emoji::retry_delay(self.emoji_media.gifs_attempts);
            crate::ui::components::toast::error(format!("GIF 列表加载失败：{message}"));
            return;
        }
        if extra.starts_with("emoji_media_custom_sets:")
            || extra.starts_with("emoji_media_trending_emoji:")
        {
            // 自定义 / 推荐 emoji 合集失败：退避重试，等等再拉，不打断贴纸目录。
            let media = &mut self.emoji_media;
            if extra.starts_with("emoji_media_custom_sets:") {
                media.custom_sets_requested = false;
                media.custom_sets_attempts = media.custom_sets_attempts.saturating_add(1);
                media.custom_sets_retry_at =
                    self.clock + super::custom_emoji::retry_delay(media.custom_sets_attempts);
            } else {
                media.trending_emoji_requested = false;
                media.trending_emoji_attempts = media.trending_emoji_attempts.saturating_add(1);
                media.trending_emoji_retry_at =
                    self.clock + super::custom_emoji::retry_delay(media.trending_emoji_attempts);
            }
            crate::ui::components::toast::error(format!("自定义表情合集加载失败：{message}"));
            return;
        }
        if extra.starts_with("emoji_media_favorites:") || extra.starts_with("emoji_media_recent:") {
            let media = &mut self.emoji_media;
            media.sources_requested = false;
            media.sources_attempts = media.sources_attempts.saturating_add(1);
            media.sources_retry_at =
                self.clock + super::custom_emoji::retry_delay(media.sources_attempts);
            crate::ui::components::toast::error(format!("收藏 / 最近贴纸加载失败：{message}"));
            return;
        }
        if extra.starts_with("emoji_media_group_info:") {
            let media = &mut self.emoji_media;
            media.group_info_requested = false;
            media.group_info_attempts = media.group_info_attempts.saturating_add(1);
            media.group_info_retry_at =
                self.clock + super::custom_emoji::retry_delay(media.group_info_attempts);
            crate::ui::components::toast::error(format!("群组贴纸包加载失败：{message}"));
            return;
        }
        if extra.starts_with("emoji_media_search_remote:") {
            // 远端集合只是补充：失败只记日志，不弹 toast 打扰搜索。
            eprintln!("[emoji_media] 远端贴纸包搜索失败：{message}");
            self.emoji_media_refresh_groups();
            return;
        }
        if extra.starts_with("emoji_media_search_sets:")
            || extra.starts_with("emoji_media_search_stickers:")
        {
            let media = &mut self.emoji_media;
            if extra.starts_with("emoji_media_search_sets:") {
                media.search_sets_done = true;
            } else {
                media.search_stickers_done = true;
            }
            crate::ui::components::toast::error(format!("贴纸搜索失败：{message}"));
            self.emoji_media_refresh_groups();
            return;
        }
        if extra.starts_with("emoji_media_gif_bot:")
            || extra.starts_with("emoji_media_gif_bot_chat:")
        {
            let media = &mut self.emoji_media;
            media.gif_bot_requested = false;
            media.gif_bot_user_id = -1;
            media.gif_wanted = None;
            media.gif_page_inflight = false;
            crate::ui::components::toast::error(format!("GIF 搜索机器人不可用：{message}"));
            self.emoji_media_refresh_gifs();
            return;
        }
        if extra.starts_with("emoji_media_gif_page:") {
            let media = &mut self.emoji_media;
            media.gif_page_inflight = false;
            media.gif_page_offset.clear();
            media.gif_has_more = false;
            crate::ui::components::toast::error(format!("GIF 加载失败：{message}"));
            self.emoji_media_refresh_gifs();
            return;
        }
        if extra.starts_with("emoji_media_toggle_favorite:") {
            crate::ui::components::toast::error(format!("收藏操作失败：{message}"));
            return;
        }
        if extra.starts_with("emoji_media_remove_recent:") {
            crate::ui::components::toast::error(format!("移除最近使用失败：{message}"));
            return;
        }
        if extra.starts_with("emoji_media_toggle_saved:") {
            crate::ui::components::toast::error(format!("动图保存失败：{message}"));
        }
    }

    /// picker 的媒体动作分发。
    pub(crate) fn handle_emoji_media_action(&mut self, action: MediaAction) {
        match action {
            MediaAction::ShowPane(pane) => {
                if let Some(state) = self.emoji_media.pane.as_mut() {
                    match pane {
                        Some(pane) => {
                            state.select(crate::ui::overlays::emoji_picker::Host::Composer, pane);
                        }
                        None => state.pane = None,
                    }
                }
                if pane == Some(MediaPane::Gif) {
                    self.emoji_media_request_metadata();
                    self.emoji_media_ensure_gif_feed();
                } else if pane == Some(MediaPane::Sticker) {
                    self.emoji_media_request_metadata();
                    self.emoji_media_refresh_groups();
                }
            }
            MediaAction::OpenStickerSet { set_id } => {
                if set_id > 0 {
                    let key = format!("set:{set_id}");
                    if let Some(pane) = self.emoji_media.pane.as_mut() {
                        pane.active_group = Some(key.clone());
                    }
                    self.emoji_media.set_retry_at.remove(&set_id);
                    self.emoji_media_refresh_groups();
                    self.emoji_media_request_lazy_group(&key);
                }
            }
            MediaAction::OpenGroup { key } => {
                if let Some(pane) = self.emoji_media.pane.as_mut() {
                    pane.active_group = Some(key.clone());
                }
                self.emoji_media_refresh_groups();
                self.emoji_media_request_lazy_group(&key);
            }
            MediaAction::SelectSticker { set_id, file_id } => {
                self.emoji_media_select_sticker(set_id, file_id)
            }
            MediaAction::SelectGif { file_id } => self.emoji_media_select_gif(file_id),
            MediaAction::SearchGifs { query, .. } => self.emoji_media_queue_gif_query(query),
            MediaAction::SearchMedia { pane, query } => match pane {
                MediaPane::Sticker => self.emoji_media_queue_sticker_query(query),
                MediaPane::Gif => self.emoji_media_queue_gif_query(query),
            },
            MediaAction::ToggleFavoriteSticker { file_id } => {
                self.emoji_media_toggle_favorite(file_id)
            }
            MediaAction::RemoveRecentSticker { file_id } => self.emoji_media_remove_recent(file_id),
            MediaAction::ToggleSavedGif { file_id } => self.emoji_media_toggle_saved_gif(file_id),
            MediaAction::PremiumRequired => {
                // 会员贴纸 / 推荐包：非会员发不出去（TDLib 会拒绝），提示订阅并留日志。
                eprintln!(
                    "[emoji_media] 非会员点了会员专属内容（premium={}）",
                    self.emoji_media_premium_user()
                );
                crate::ui::components::toast::warning(crate::i18n::tr(
                    "stickerPanel.needsPremium",
                    "需要 Telegram Premium",
                ));
            }
            MediaAction::LoadMore => self.emoji_media_load_more_gifs(),
        }
    }

    /// 贴纸搜索框输入：记下防抖截止时间，到点由 `emoji_media_tick_search` 发请求。
    fn emoji_media_queue_sticker_query(&mut self, query: String) {
        if query.trim().is_empty() {
            self.emoji_media.pending_sticker_query = None;
            self.emoji_media_start_sticker_search(String::new());
            return;
        }
        self.emoji_media.pending_sticker_query = Some((query, self.clock + SEARCH_DEBOUNCE_SECS));
        self.emoji_media_refresh_groups();
    }

    /// GIF 搜索框输入：与贴纸同一条防抖路径（空查询回到推荐页）。
    fn emoji_media_queue_gif_query(&mut self, query: String) {
        if query.trim().is_empty() {
            self.emoji_media.pending_gif_query = None;
            self.emoji_media_start_gif_search(String::new());
            return;
        }
        self.emoji_media.pending_gif_query = Some((query, self.clock + SEARCH_DEBOUNCE_SECS));
        self.emoji_media_refresh_gifs();
    }

    fn emoji_media_toggle_favorite(&mut self, file_id: i32) {
        if self.mock {
            return;
        }
        let Some(sticker) = self.emoji_media_find_sticker(file_id) else {
            crate::ui::components::toast::error("贴纸数据已失效，请重新打开表情面板");
            return;
        };
        let remove = sticker.is_favorite;
        let generation = self.custom_emoji_generation();
        let key = toggle_favorite_key(generation, file_id);
        let input = td::InputFile::inputFileId { id: file_id };
        let queued = if remove {
            self.queue
                .push(key, Priority::Normal, td::remove_favorite_sticker(input))
        } else {
            self.queue
                .push(key, Priority::Normal, td::add_favorite_sticker(input))
        };
        if !queued {
            crate::ui::components::toast::error("收藏请求排队已满，请稍后重试");
        }
    }

    fn emoji_media_remove_recent(&mut self, file_id: i32) {
        if self.mock {
            return;
        }
        let generation = self.custom_emoji_generation();
        let key = remove_recent_key(generation, file_id);
        let input = td::InputFile::inputFileId { id: file_id };
        if !self.queue.push(
            key,
            Priority::Normal,
            td::remove_recent_sticker(false, input),
        ) {
            crate::ui::components::toast::error("最近使用请求排队已满，请稍后重试");
        }
    }

    fn emoji_media_toggle_saved_gif(&mut self, file_id: i32) {
        if self.mock {
            return;
        }
        let saved = self
            .emoji_media
            .gif_saved
            .iter()
            .any(|gif| gif.file_id == file_id);
        let generation = self.custom_emoji_generation();
        let key = toggle_saved_key(generation, file_id);
        let input = td::InputFile::inputFileId { id: file_id };
        let queued = if saved {
            self.queue
                .push(key, Priority::Normal, td::remove_saved_animation(input))
        } else {
            self.queue
                .push(key, Priority::Normal, td::add_saved_animation(input))
        };
        if !queued {
            crate::ui::components::toast::error("动图保存请求排队已满，请稍后重试");
        }
    }

    fn emoji_media_load_more_gifs(&mut self) {
        if self.mock {
            return;
        }
        if self.emoji_media.gif_page_inflight || self.emoji_media.pending_gif_query.is_some() {
            return;
        }
        if !self.emoji_media.gif_has_more {
            return;
        }
        let offset = self.emoji_media.gif_next_offset.clone();
        if offset.is_empty() {
            return;
        }
        let query = self.emoji_media.gif_query.clone();
        self.emoji_media_want_gif_page(query, offset);
    }

    fn emoji_media_select_sticker(&mut self, set_id: i64, file_id: i32) {
        let sticker = self
            .emoji_media
            .sets_cache
            .get(&set_id)
            .and_then(|stickers| stickers.iter().find(|item| item.file_id == file_id))
            .cloned()
            .or_else(|| {
                self.emoji_media.pane.as_ref().and_then(|pane| {
                    pane.stickers
                        .iter()
                        .find(|item| item.file_id == file_id)
                        .cloned()
                })
            });
        let Some(sticker) = sticker else {
            crate::ui::components::toast::error("贴纸数据已失效，请重新打开表情面板");
            return;
        };
        if let Some(custom_emoji_id) = sticker.custom_emoji_id {
            self.composer_insert_custom_emoji(custom_emoji_id);
            return;
        }
        // 示例数据构建没有真实会话，直接把“已发送”写进消息列表；正式构建整块不参与编译。
        #[cfg(feature = "demo")]
        if self.mock {
            self.push_demo_media_message(format!("[示例数据] 贴纸 {}", sticker.emoji));
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            crate::ui::components::toast::warning("请先选择一个会话");
            return;
        };
        let key = send_sticker_key(chat_id, file_id, unix_now());
        let mut request = td::send_message(chat_id, sticker_message_content(&sticker));
        if let Some(topic) = self.outgoing_topic_input() {
            request = request.topic_id(topic);
        }
        if !self.queue.push(key, Priority::High, request) {
            crate::ui::components::toast::error("贴纸发送失败：请求排队已满，请稍后重试");
        }
    }

    fn emoji_media_select_gif(&mut self, file_id: i32) {
        let gif = self
            .emoji_media
            .gif_saved
            .iter()
            .find(|item| item.file_id == file_id)
            .cloned()
            .or_else(|| {
                self.emoji_media
                    .gif_feed
                    .iter()
                    .find(|item| item.file_id == file_id)
                    .cloned()
            })
            .or_else(|| {
                self.emoji_media.pane.as_ref().and_then(|pane| {
                    pane.gifs
                        .iter()
                        .find(|item| item.file_id == file_id)
                        .cloned()
                })
            });
        let Some(gif) = gif else {
            crate::ui::components::toast::error("GIF 数据已失效，请重新打开表情面板");
            return;
        };
        #[cfg(feature = "demo")]
        if self.mock {
            self.push_demo_media_message("[示例数据] GIF".to_owned());
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            crate::ui::components::toast::warning("请先选择一个会话");
            return;
        };
        let key = send_gif_key(chat_id, file_id, unix_now());
        let mut request = td::send_message(chat_id, gif_message_content(&gif));
        if let Some(topic) = self.outgoing_topic_input() {
            request = request.topic_id(topic);
        }
        if !self.queue.push(key, Priority::High, request) {
            crate::ui::components::toast::error("GIF 发送失败：请求排队已满，请稍后重试");
        }
    }

    /// custom emoji 贴纸仍走输入框 entity 路径（与表情 picker 的 Select 一致）。
    fn composer_insert_custom_emoji(&mut self, custom_emoji_id: i64) {
        let value = crate::data::emoji::EmojiRef::Custom(custom_emoji_id);
        let Some(text) = self.composer_emoji_text(&value) else {
            crate::ui::components::toast::warning("自定义表情仍在加载，请稍后再试");
            return;
        };
        let old = self.draft.clone();
        self.draft.push_str(&text);
        let next = self.draft.clone();
        let range = old.len()..next.len();
        self.reconcile_composer_entities(&old, &next);
        self.note_composer_emoji_inserted(&value, range);
        self.record_emoji_used(&value);
    }

    #[cfg(feature = "demo")]
    fn push_demo_media_message(&mut self, text: String) {
        let id = self
            .messages
            .iter()
            .map(|message| message.id)
            .max()
            .unwrap_or(0)
            + 1;
        self.messages.push(MessageView {
            id,
            outgoing: true,
            sender: "我".to_owned(),
            text: text.clone(),
            date: unix_now(),
            content: crate::store::message::MessageContent::Text(
                crate::store::message::TextContent {
                    text,
                    preview: None,
                    entities: Vec::new(),
                },
            ),
            read: true,
            accent: id.rem_euclid(8) as u8,
            ..MessageView::default()
        });
        self.messages_loaded = true;
    }

    /// demo 消息气泡：一条内联 custom emoji 消息，用来验收消息文本 overlay
    /// 与 picker 使用同一个纹理注册表（id 由 init.rs 的 demo 夹具注册）。
    #[cfg(feature = "demo")]
    fn push_demo_custom_emoji_message(&mut self) {
        const TEXT: &str = "😀 消息内联 custom emoji 渲染验证";
        if self.messages.iter().any(|message| message.text == TEXT) {
            return;
        }
        let id = self
            .messages
            .iter()
            .map(|message| message.id)
            .max()
            .unwrap_or(0)
            + 1;
        self.messages.push(MessageView {
            id,
            outgoing: false,
            sender: "Demo".to_owned(),
            text: TEXT.to_owned(),
            date: unix_now(),
            content: crate::store::message::MessageContent::Text(
                crate::store::message::TextContent {
                    text: TEXT.to_owned(),
                    preview: None,
                    entities: vec![crate::store::message::TextEntity {
                        kind: "textEntityTypeCustomEmoji".to_owned(),
                        offset: 0,
                        length: 2,
                        url: String::new(),
                        user_id: 0,
                        custom_emoji_id: Some(900_001),
                        ..Default::default()
                    }],
                },
            ),
            read: true,
            ..MessageView::default()
        });
    }

    /// demo 构建的媒体 pane 夹具：用仓库内真实 TGS 素材（只编译进 demo）。
    #[cfg(feature = "demo")]
    fn emoji_media_ensure_demo(&mut self) {
        if self.emoji_media.demo_loaded {
            return;
        }
        self.emoji_media.demo_loaded = true;
        if self.emoji_media.pane.as_ref().is_some_and(|pane| {
            !pane.stickers.is_empty() || !pane.sticker_sets.is_empty() || !pane.gifs.is_empty()
        }) {
            return;
        }
        const FIXTURES: [(&str, &str); 8] = [
            ("AuthorizationStateWaitCode", "🔐"),
            ("AuthorizationStateWaitEmailAddress", "✉️"),
            ("AuthorizationStateWaitEmailCode", "🔢"),
            ("AuthorizationStateWaitPassword", "🗝️"),
            ("AuthorizationStateWaitRegistration", "📝"),
            ("BusinessBots", "🤖"),
            ("BusinessLocation", "📍"),
            ("ChangeNumber", "📱"),
        ];
        // TD_EMOJI_LOADING=1：强制「下载中」夹具——一半格子有就绪缩略图（真实 PNG，
        // 验证完整文件未就绪时先画缩略图），另一半只有 shimmer 骨架。
        let loading = std::env::var_os("TD_EMOJI_LOADING").is_some();
        let thumb_path = std::path::PathBuf::from("assets/app/icon-512.png")
            .to_string_lossy()
            .into_owned();
        let set_id = 900_100_i64;
        let mut stickers = Vec::new();
        let mut gifs = Vec::new();
        for (index, (asset, emoji)) in FIXTURES.iter().enumerate() {
            let path = std::path::PathBuf::from("assets/animations")
                .join(format!("{asset}.tgs"))
                .to_string_lossy()
                .into_owned();
            let has_thumb = loading && index % 2 == 0;
            let sticker_cache = if loading {
                MediaCache::Downloading
            } else {
                MediaCache::Ready(path.clone())
            };
            let thumb = if has_thumb {
                MediaCache::Ready(thumb_path.clone())
            } else {
                MediaCache::Missing
            };
            stickers.push(StickerContract {
                set_id,
                file_id: 900_200 + index as i32,
                emoji: (*emoji).to_owned(),
                format: MediaFormat::Tgs,
                cache: sticker_cache,
                custom_emoji_id: None,
                width: 512,
                height: 512,
                thumbnail_file_id: if has_thumb { 900_400 + index as i32 } else { 0 },
                thumb,
                is_favorite: false,
                // 第 3 张示例贴纸标会员：验收非会员的锁标与点击拦截。
                premium: index == 2,
            });
            let gif_cache = if loading {
                if index % 2 == 0 {
                    MediaCache::Ready(thumb_path.clone())
                } else {
                    MediaCache::Missing
                }
            } else {
                MediaCache::Ready(path)
            };
            gifs.push(GifContract {
                file_id: 900_300 + index as i32,
                thumbnail_file_id: if loading && index % 2 == 0 {
                    900_400 + index as i32
                } else {
                    0
                },
                width: 512,
                height: 512,
                duration: 2,
                cache: gif_cache,
                is_saved: false,
            });
        }
        let mut pane = MediaPaneState::default();
        // 保留调试钩子 TD_EMOJI_PANE 已经选中的 tab。
        pane.pane = self.emoji_media.pane.as_ref().and_then(|pane| pane.pane);
        pane.sticker_sets = vec![StickerSetContract {
            id: set_id,
            title: "Demo Stickers".to_owned(),
            emoji: "🔐".to_owned(),
            installed: true,
            cover: None,
            premium: false,
        }];
        pane.active_set = Some(set_id);
        pane.active_group = Some(format!("set:{set_id}"));
        pane.stickers = stickers.clone();
        // GIF 夹具：偶数下标标成「已保存」，用于验收 ★ 角标与右键「取消收藏」。
        pane.gifs = gifs.clone();
        for (index, gif) in pane.gifs.iter_mut().enumerate() {
            gif.is_saved = index % 2 == 0;
        }
        // demo 截图走新分组模型：收藏 / 最近 / 已安装三组，覆盖分组标题、
        // 胶囊高亮、收藏态与「从最近中删除」菜单项。
        let mut favorites = stickers.iter().take(2).cloned().collect::<Vec<_>>();
        for sticker in &mut favorites {
            sticker.is_favorite = true;
        }
        let recent = stickers.iter().skip(2).take(2).cloned().collect::<Vec<_>>();
        pane.active_group = Some("favorite".to_string());
        pane.sticker_groups = vec![
            StickerGroupContract {
                key: "favorite".to_string(),
                title: crate::i18n::tr("FavoriteStickers", "收藏"),
                set_id: 0,
                kind: StickerGroupKind::Favorites,
                size: favorites.len(),
                lazy: false,
                stickers: favorites,
            },
            StickerGroupContract {
                key: "recent".to_string(),
                title: crate::i18n::tr("RecentStickers", "最近使用"),
                set_id: 0,
                kind: StickerGroupKind::Recent,
                size: recent.len(),
                lazy: false,
                stickers: recent,
            },
            StickerGroupContract {
                key: format!("set:{set_id}"),
                title: "Demo Stickers".to_string(),
                set_id,
                kind: StickerGroupKind::Installed,
                size: stickers.len(),
                lazy: false,
                stickers: stickers.clone(),
            },
        ];
        // 自定义 emoji 合集（2 个）：胶囊行画圆形封面，封面贴纸走同一条下载 / 缓存调度。
        let cover_of = |index: usize, cover_set_id: i64, premium: bool| {
            let mut sticker = stickers[index].clone();
            sticker.set_id = cover_set_id;
            sticker.custom_emoji_id = Some(900_500 + cover_set_id);
            sticker.premium = premium;
            sticker
        };
        pane.custom_emoji_sets = vec![
            StickerSetContract {
                id: 900_500,
                title: "Emoji Pack A".to_string(),
                emoji: stickers[0].emoji.clone(),
                installed: true,
                cover: Some(cover_of(0, 900_500, false)),
                premium: false,
            },
            StickerSetContract {
                id: 900_501,
                title: "Emoji Pack B".to_string(),
                emoji: stickers[1].emoji.clone(),
                installed: true,
                cover: Some(cover_of(1, 900_501, false)),
                premium: false,
            },
        ];
        // 推荐 emoji 合集（2 个）：第二个是会员包，非会员在胶囊上看到锁标。
        pane.trending_sets = vec![
            StickerSetContract {
                id: 900_502,
                title: "Trending Emoji".to_string(),
                emoji: stickers[2].emoji.clone(),
                installed: false,
                cover: Some(cover_of(2, 900_502, false)),
                premium: false,
            },
            StickerSetContract {
                id: 900_503,
                title: "Trending Premium".to_string(),
                emoji: stickers[3].emoji.clone(),
                installed: false,
                cover: Some(cover_of(3, 900_503, true)),
                premium: true,
            },
        ];
        // 截图验收用非会员视角：锁标与 PremiumRequired 提示都能看到。
        pane.premium_user = false;
        self.emoji_media.sets_cache.insert(set_id, stickers);
        // 已保存 GIF 与 pane 用同一份夹具（is_saved 已在上面统一置过）。
        self.emoji_media.gif_saved = pane.gifs.clone();
        self.emoji_media.gif_feed = Vec::new();
        self.emoji_media.pane = Some(pane);
        self.push_demo_custom_emoji_message();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media_sticker(file_id: i32) -> StickerContract {
        StickerContract {
            set_id: 7,
            file_id,
            emoji: "😀".to_owned(),
            format: MediaFormat::Tgs,
            cache: MediaCache::Missing,
            custom_emoji_id: None,
            width: 512,
            height: 512,
            thumbnail_file_id: 0,
            thumb: MediaCache::Missing,
            is_favorite: false,
            premium: false,
        }
    }

    fn media_gif(file_id: i32) -> GifContract {
        GifContract {
            file_id,
            thumbnail_file_id: 0,
            width: 320,
            height: 180,
            duration: 3,
            cache: MediaCache::Missing,
            is_saved: false,
        }
    }

    #[test]
    fn request_keys_are_namespaced_and_parse_generation() {
        assert_eq!(sets_key(3), "emoji_media_sets:3");
        assert_eq!(trending_key(3), "emoji_media_trending:3");
        assert_eq!(set_key(3, 42), "emoji_media_set:3:42");
        assert_eq!(gifs_key(3), "emoji_media_gifs:3");
        assert_eq!(key_generation(&sets_key(3)), Some(3));
        assert_eq!(key_generation(&set_key(3, 42)), Some(3));
        assert_eq!(key_generation("emoji_media_gifs"), None);
        // 发送 key 与元数据 key 前缀不串（updates.rs 按前缀路由 error）。
        assert!(send_sticker_key(5, 9, 100).starts_with("emoji_media_send_sticker:5:9:"));
        assert!(send_gif_key(5, 9, 100).starts_with("emoji_media_send_gif:5:9:"));
    }

    #[test]
    fn sticker_content_is_send_sticker_with_file_id_and_dims() {
        let mut sticker = media_sticker(33);
        sticker.width = 512;
        sticker.height = 480;
        sticker.emoji = "👍".to_owned();
        let value = serde_json::to_value(sticker_message_content(&sticker)).unwrap();
        assert_eq!(value["@type"], "inputMessageSticker");
        assert_eq!(value["sticker"]["@type"], "inputSticker");
        assert_eq!(value["sticker"]["sticker"]["@type"], "inputFileId");
        assert_eq!(value["sticker"]["sticker"]["id"], 33);
        assert_eq!(value["sticker"]["width"], 512);
        assert_eq!(value["sticker"]["height"], 480);
        assert_eq!(value["emoji"], "👍");
    }

    #[test]
    fn gif_content_is_send_animation_with_file_id_and_duration() {
        let gif = media_gif(44);
        let value = serde_json::to_value(gif_message_content(&gif)).unwrap();
        assert_eq!(value["@type"], "inputMessageAnimation");
        assert_eq!(value["animation"]["@type"], "inputAnimation");
        assert_eq!(value["animation"]["animation"]["@type"], "inputFileId");
        assert_eq!(value["animation"]["animation"]["id"], 44);
        assert_eq!(value["animation"]["duration"], 3);
        assert_eq!(value["animation"]["width"], 320);
    }

    #[test]
    fn resolve_cache_never_reports_missing_as_ready() {
        assert_eq!(resolve_cache(None, None, 0.0), MediaCache::Missing);
        assert_eq!(
            resolve_cache(Some(&LocalFileState::Downloading), None, 0.0),
            MediaCache::Downloading
        );
        assert_eq!(
            resolve_cache(Some(&LocalFileState::Failed), None, 0.0),
            MediaCache::Failed
        );
        let ready = resolve_cache(
            Some(&LocalFileState::Ready(PathBuf::from("/tmp/a.tgs"))),
            None,
            0.0,
        );
        assert_eq!(ready, MediaCache::Ready("/tmp/a.tgs".to_owned()));
    }

    fn local_file_json(path: &str, completed: bool, active: bool) -> serde_json::Value {
        serde_json::json!({
            "@type": "localFile",
            "path": path,
            "can_be_downloaded": true,
            "can_be_deleted": true,
            "is_downloading_active": active,
            "is_downloading_completed": completed,
            "download_offset": 0,
            "downloaded_prefix_size": 0,
            "downloaded_size": 0
        })
    }

    fn file_json(id: i32, path: &str, completed: bool, active: bool) -> serde_json::Value {
        serde_json::json!({
            "@type": "file",
            "id": id,
            "size": 1024,
            "expected_size": 1024,
            "local": local_file_json(path, completed, active),
            "remote": {
                "@type": "remoteFile",
                "id": "remote",
                "unique_id": "unique",
                "is_uploading_active": false,
                "is_uploading_completed": true,
                "uploaded_size": 0
            }
        })
    }

    #[test]
    fn file_local_state_only_ready_when_completed() {
        assert_eq!(
            local_file_state(&file_json(5, "/tmp/x.tgs", true, false)),
            Some(LocalFileState::Ready(PathBuf::from("/tmp/x.tgs")))
        );
        assert_eq!(
            local_file_state(&file_json(5, "", false, true)),
            Some(LocalFileState::Downloading)
        );
        assert_eq!(local_file_state(&file_json(5, "", false, false)), None);
    }

    #[test]
    fn parses_installed_sticker_sets_fixture() {
        let update = serde_json::json!({
            "@type": "stickerSets",
            "total_count": 1,
            "sets": [{
                "@type": "stickerSetInfo",
                "id": "7001",
                "title": "Cats",
                "name": "cats",
                "is_owned": false,
                "is_installed": true,
                "is_archived": false,
                "is_official": false,
                "sticker_type": { "@type": "stickerTypeRegular" },
                "needs_repainting": false,
                "is_allowed_as_chat_emoji_status": false,
                "is_viewed": true,
                "size": 12,
                "covers": [{
                    "@type": "sticker",
                    "id": 1,
                    "set_id": 7001,
                    "width": 512,
                    "height": 512,
                    "emoji": "🐱",
                    "format": { "@type": "stickerFormatTgs" },
                    "full_type": { "@type": "stickerFullTypeRegular", "premium_animation": null },
                    "sticker": file_json(11, "/tmp/cat.tgs", true, false)
                }]
            }]
        });
        let sets = parse_sticker_sets(&update);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].id, 7001);
        assert_eq!(sets[0].title, "Cats");
        assert!(sets[0].installed);
        assert_eq!(sets[0].emoji, "🐱");
    }

    #[test]
    fn parses_sticker_set_with_cached_and_missing_files() {
        let update = serde_json::json!({
            "@type": "stickerSet",
            "id": "7001",
            "title": "Cats",
            "name": "cats",
            "is_owned": false,
            "is_installed": true,
            "is_archived": false,
            "is_official": false,
            "sticker_type": { "@type": "stickerTypeRegular" },
            "needs_repainting": false,
            "is_allowed_as_chat_emoji_status": false,
            "is_viewed": true,
            "emojis": [],
            "stickers": [
                {
                    "@type": "sticker",
                    "id": 1,
                    "set_id": 7001,
                    "width": 512,
                    "height": 512,
                    "emoji": "🐱",
                    "format": { "@type": "stickerFormatTgs" },
                    "full_type": { "@type": "stickerFullTypeRegular", "premium_animation": null },
                    "sticker": file_json(11, "/tmp/cat.tgs", true, false)
                },
                {
                    "@type": "sticker",
                    "id": 2,
                    "set_id": 7001,
                    "width": 512,
                    "height": 512,
                    "emoji": "🐶",
                    "format": { "@type": "stickerFormatWebp" },
                    "full_type": { "@type": "stickerFullTypeRegular", "premium_animation": null },
                    "sticker": file_json(12, "", false, false)
                }
            ]
        });
        let (set_id, stickers) = parse_sticker_set(&update).expect("stickerSet 必须能解析");
        assert_eq!(set_id, 7001);
        assert_eq!(stickers.len(), 2);
        assert_eq!(stickers[0].cache, MediaCache::Ready("/tmp/cat.tgs".into()));
        assert_eq!(stickers[1].cache, MediaCache::Missing);
        assert_eq!(stickers[1].format, MediaFormat::Webp);
        assert_eq!(stickers[0].width, 512);
    }

    #[test]
    fn premium_sticker_only_when_regular_with_premium_animation() {
        let sticker = |full_type: serde_json::Value| {
            serde_json::json!({
                "@type": "sticker",
                "id": 1,
                "set_id": 7001,
                "width": 512,
                "height": 512,
                "emoji": "🐱",
                "format": { "@type": "stickerFormatTgs" },
                "full_type": full_type,
                "sticker": file_json(11, "", false, false)
            })
        };
        // 带 premium_animation：会员贴纸。
        let premium = sticker(serde_json::json!({
            "@type": "stickerFullTypeRegular",
            "premium_animation": file_json(12, "", false, false)
        }));
        assert!(sticker_from_json(7001, &premium).expect("要能解析").premium);
        // premium_animation 为 null：普通贴纸。
        let regular = sticker(serde_json::json!({
            "@type": "stickerFullTypeRegular",
            "premium_animation": null
        }));
        assert!(!sticker_from_json(7001, &regular).expect("要能解析").premium);
    }

    #[test]
    fn trending_sets_take_first_cover_and_mark_list_premium() {
        let update = serde_json::json!({
            "@type": "trendingStickerSets",
            "total_count": 1,
            "is_premium": true,
            "sets": [{
                "@type": "stickerSetInfo",
                "id": "7100",
                "title": "Trending Emoji",
                "name": "trending",
                "is_installed": false,
                "size": 3,
                "covers": [
                    {
                        "@type": "sticker",
                        "id": 5,
                        "set_id": 7100,
                        "width": 100,
                        "height": 100,
                        "emoji": "😺",
                        "format": { "@type": "stickerFormatWebp" },
                        "full_type": { "@type": "stickerFullTypeCustomEmoji", "custom_emoji_id": "777" },
                        "sticker": file_json(51, "/tmp/cover.webp", true, false)
                    },
                    {
                        "@type": "sticker",
                        "id": 6,
                        "set_id": 7100,
                        "width": 100,
                        "height": 100,
                        "emoji": "🐈",
                        "format": { "@type": "stickerFormatWebp" },
                        "full_type": { "@type": "stickerFullTypeCustomEmoji", "custom_emoji_id": "778" },
                        "sticker": file_json(52, "", false, false)
                    }
                ]
            }]
        });
        let sets = parse_sticker_sets(&update);
        assert_eq!(sets.len(), 1);
        let set = &sets[0];
        let cover = set.cover.as_ref().expect("covers 第一张必须是封面");
        assert_eq!(cover.file_id, 51);
        assert_eq!(cover.emoji, "😺");
        assert_eq!(cover.cache, MediaCache::Ready("/tmp/cover.webp".into()));
        assert_eq!(set.emoji, "😺");
        assert!(!set.premium, "封面不是会员贴纸时 set 不算会员包");
    }

    #[test]
    fn custom_emoji_sets_merge_dedupes_by_id() {
        let set = |id: i64, title: &str| StickerSetContract {
            id,
            title: title.to_string(),
            emoji: "🔐".to_string(),
            installed: true,
            cover: None,
            premium: false,
        };
        let mut existing = vec![set(1, "A")];
        merge_set_contracts(&mut existing, vec![set(1, "A2"), set(2, "B")]);
        assert_eq!(existing.len(), 2, "同 id 的合集不能重复追加");
        assert_eq!(existing[0].title, "A2", "重复回包要覆盖成最新一份");
        assert_eq!(existing[1].id, 2);
        // 再来一次相同批次：数量不变。
        merge_set_contracts(&mut existing, vec![set(1, "A2"), set(2, "B")]);
        assert_eq!(existing.len(), 2);
    }

    #[test]
    fn parses_animations_and_prefers_thumbnail() {
        let update = serde_json::json!({
            "@type": "animations",
            "animations": [{
                "@type": "animation",
                "duration": 4,
                "width": 320,
                "height": 180,
                "file_name": "a.mp4",
                "mime_type": "video/mp4",
                "has_stickers": false,
                "thumbnail": {
                    "@type": "thumbnail",
                    "format": { "@type": "thumbnailFormatJpeg" },
                    "width": 90,
                    "height": 50,
                    "file": file_json(21, "/tmp/a.jpg", true, false)
                },
                "animation": file_json(20, "/tmp/a.mp4", true, false)
            }]
        });
        let gifs = parse_animations(&update);
        assert_eq!(gifs.len(), 1);
        assert_eq!(gifs[0].file_id, 20);
        assert_eq!(gifs[0].thumbnail_file_id, 21);
        assert_eq!(gifs[0].duration, 4);
        assert_eq!(gifs[0].cache, MediaCache::Ready("/tmp/a.jpg".into()));
    }

    #[test]
    fn unknown_payloads_do_not_panic() {
        assert!(parse_sticker_sets(&serde_json::json!({"@type": "error"})).is_empty());
        assert!(parse_sticker_set(&serde_json::json!({"@type": "error"})).is_none());
        assert!(parse_animations(&serde_json::json!({"@type": "error"})).is_empty());
    }

    #[cfg(feature = "demo")]
    #[test]
    fn demo_fixture_assets_are_real_tgs_files() {
        for asset in [
            "AuthorizationStateWaitCode",
            "AuthorizationStateWaitEmailAddress",
            "AuthorizationStateWaitEmailCode",
            "AuthorizationStateWaitPassword",
            "AuthorizationStateWaitRegistration",
            "BusinessBots",
            "BusinessLocation",
            "ChangeNumber",
        ] {
            let path = std::path::Path::new("assets/animations").join(format!("{asset}.tgs"));
            let bytes = std::fs::read(&path).expect("demo 媒体夹具素材必须存在");
            assert_eq!(&bytes[..2], &[0x1f, 0x8b], "{asset} 不是 gzip 压缩的 TGS");
        }
    }

    fn group(key: &str, kind: StickerGroupKind) -> StickerGroupContract {
        StickerGroupContract {
            key: key.to_string(),
            title: key.to_string(),
            set_id: 0,
            kind,
            size: 1,
            lazy: false,
            stickers: vec![media_sticker(1)],
        }
    }

    #[test]
    fn sticker_groups_follow_fixed_order_and_recent_excludes_favorites() {
        let favorite = media_sticker(1);
        let recent_same = media_sticker(1);
        let recent_other = media_sticker(2);
        let installed = vec![InstalledSetSeed {
            id: 90,
            title: "Cats".to_string(),
            size: 12,
            covers: vec![media_sticker(3)],
        }];
        let group_set = StickerGroupContract {
            key: "group".to_string(),
            title: "Group".to_string(),
            set_id: 91,
            kind: StickerGroupKind::Group,
            size: 0,
            lazy: true,
            stickers: Vec::new(),
        };
        let groups = build_sticker_groups(
            &[favorite],
            &[recent_same, recent_other],
            &installed,
            &HashMap::new(),
            Some(group_set),
        );
        let keys = groups
            .iter()
            .map(|group| group.key.as_str())
            .collect::<Vec<_>>();
        assert_eq!(keys, ["favorite", "recent", "set:90", "group"]);
        assert_eq!(groups[0].kind, StickerGroupKind::Favorites);
        assert_eq!(groups[1].kind, StickerGroupKind::Recent);
        // 最近里剔除已收藏的贴纸（file_id 1），只剩 file_id 2。
        assert_eq!(groups[1].stickers.len(), 1);
        assert_eq!(groups[1].stickers[0].file_id, 2);
        assert!(groups[2].lazy);
        assert_eq!(groups[2].size, 12);
        assert!(!groups[0].lazy);
        assert_eq!(groups[3].kind, StickerGroupKind::Group);
    }

    #[test]
    fn lazy_group_is_requested_only_once_and_uses_cache_after_load() {
        let seed = InstalledSetSeed {
            id: 90,
            title: "Cats".to_string(),
            size: 4,
            covers: vec![media_sticker(3)],
        };
        let loaded = HashMap::new();
        let groups = build_sticker_groups(&[], &[], &[seed.clone()], &loaded, None);
        let mut requested = HashSet::new();
        assert_eq!(
            group_to_lazy_request(&groups, "set:90", &requested),
            Some(90)
        );
        requested.insert("set:90".to_string());
        assert_eq!(group_to_lazy_request(&groups, "set:90", &requested), None);
        // 收藏 / 最近不是懒加载分组，永远不补请求。
        let mut favorite = media_sticker(5);
        favorite.is_favorite = true;
        let favorites = build_sticker_groups(&[favorite], &[], &[], &HashMap::new(), None);
        assert_eq!(
            group_to_lazy_request(&favorites, "favorite", &HashSet::new()),
            None
        );
        // getStickerSet 回包后 lazy 变 false，size 取总数、贴纸取真实列表。
        let mut loaded = HashMap::new();
        loaded.insert(90, vec![media_sticker(3), media_sticker(4)]);
        let groups = build_sticker_groups(&[], &[], &[seed], &loaded, None);
        assert!(!groups[0].lazy);
        assert_eq!(groups[0].size, 4);
        assert_eq!(groups[0].stickers.len(), 2);
    }

    #[test]
    fn clearing_query_restores_browse_groups() {
        let browse = vec![group("favorite", StickerGroupKind::Favorites)];
        let search = vec![group("search-stickers", StickerGroupKind::Installed)];
        let while_searching = search_or_browse(true, browse.clone(), search.clone());
        assert_eq!(while_searching[0].key, "search-stickers");
        let restored = search_or_browse(false, browse, search);
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].key, "favorite");
    }

    #[test]
    fn gif_merge_puts_saved_first_and_dedupes_feed() {
        let mut saved = media_gif(1);
        saved.is_saved = true;
        let feed = vec![media_gif(1), media_gif(2)];
        let browse = merge_gif_lists(std::slice::from_ref(&saved), &feed, false);
        assert_eq!(browse.len(), 2);
        assert_eq!(browse[0].file_id, 1);
        assert!(browse[0].is_saved);
        assert_eq!(browse[1].file_id, 2);
        assert!(!browse[1].is_saved);
        let search = merge_gif_lists(&[saved], &feed, true);
        assert_eq!(search.len(), 2);
        assert!(search[0].is_saved, "搜索结果里已保存的动图仍要标星");
        assert!(!search[1].is_saved);
    }

    #[test]
    fn favorite_flag_flips_on_every_copy_of_a_sticker() {
        let mut stickers = vec![media_sticker(7), media_sticker(8)];
        flip_favorite_flag(&mut stickers, 8, true);
        assert!(!stickers[0].is_favorite);
        assert!(stickers[1].is_favorite);
        flip_favorite_flag(&mut stickers, 8, false);
        assert!(!stickers[1].is_favorite);
    }

    #[test]
    fn inline_results_only_keep_animation_items() {
        let update = serde_json::json!({
            "@type": "inlineQueryResults",
            "next_offset": "page-2",
            "results": [
                {
                    "@type": "inlineQueryResultAnimation",
                    "id": "a",
                    "title": "cat",
                    "animation": {
                        "@type": "animation",
                        "duration": 3,
                        "width": 320,
                        "height": 180,
                        "animation": file_json(30, "/tmp/a.mp4", false, false),
                        "thumbnail": {
                            "@type": "thumbnail",
                            "file": file_json(31, "/tmp/a.jpg", true, false)
                        }
                    }
                },
                { "@type": "inlineQueryResultArticle", "id": "b" }
            ]
        });
        let (gifs, next) = parse_inline_gifs(&update);
        assert_eq!(next, "page-2");
        assert_eq!(gifs.len(), 1);
        assert_eq!(gifs[0].file_id, 30);
        assert_eq!(gifs[0].thumbnail_file_id, 31);
        assert_eq!(gifs[0].cache, MediaCache::Ready("/tmp/a.jpg".into()));
        assert!(!gifs[0].is_saved);
    }

    #[test]
    fn media_keys_are_namespaced_and_carry_their_payload() {
        assert_eq!(favorites_key(3), "emoji_media_favorites:3");
        assert_eq!(recent_key(3), "emoji_media_recent:3");
        assert_eq!(group_info_key(3), "emoji_media_group_info:3");
        assert_eq!(sticker_search_sets_key(3, 9), "emoji_media_search_sets:3:9");
        assert_eq!(
            sticker_search_stickers_key(3, 9),
            "emoji_media_search_stickers:3:9"
        );
        assert_eq!(gif_bot_key(3), "emoji_media_gif_bot:3");
        assert_eq!(gif_bot_chat_key(3), "emoji_media_gif_bot_chat:3");
        assert_eq!(gif_page_key(3, 9), "emoji_media_gif_page:3:9");
        assert_eq!(toggle_favorite_key(3, 8), "emoji_media_toggle_favorite:3:8");
        assert_eq!(remove_recent_key(3, 8), "emoji_media_remove_recent:3:8");
        assert_eq!(toggle_saved_key(3, 8), "emoji_media_toggle_saved:3:8");
        assert_eq!(key_payload(&sticker_search_sets_key(3, 9)), Some(9));
        assert_eq!(key_payload(&toggle_favorite_key(3, 8)), Some(8));
        assert_eq!(key_generation(&favorites_key(3)), Some(3));
    }
}
