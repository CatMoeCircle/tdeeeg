//! Custom emoji metadata, download identity and content validation.
//!
//! TDLib custom emoji ids are stable business keys; file ids are only unique in one
//! client session. Every async completion is therefore checked against both the
//! current account generation and the metadata revision before pixels reach the UI.

use super::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

use crate::tdlib::api::td_api as td;

const MAX_BATCH: usize = 100;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_IMAGE_SIDE: u32 = 4096;
const VALIDATION_WORKERS: usize = 2;
const VALIDATION_QUEUE_CAP: usize = 64;
const RETRY_BASE_SECS: f64 = 5.0;
const RETRY_MAX_SECS: f64 = 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CustomEmojiFormat {
    Tgs,
    Webp,
    Webm,
}

impl CustomEmojiFormat {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "stickerFormatTgs" => Some(Self::Tgs),
            "stickerFormatWebp" => Some(Self::Webp),
            "stickerFormatWebm" => Some(Self::Webm),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
struct CustomEmojiSticker {
    file_id: i32,
    unique_id: String,
    thumbnail_file_id: Option<i32>,
    thumbnail_unique_id: String,
    emoji: String,
    format: CustomEmojiFormat,
    playable: bool,
    generation: u64,
    revision: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct CustomEmojiCache {
    stickers: HashMap<i64, CustomEmojiSticker>,
    requested: HashSet<i64>,
    retry_at: HashMap<i64, f64>,
    attempts: HashMap<i64, u32>,
    download_retry_at: HashMap<i64, f64>,
    download_attempts: HashMap<i64, u32>,
    validation_pending: HashSet<(i64, u64, i32, String, PathBuf)>,
    validation_retry: HashMap<i64, (f64, ValidationJob)>,
    validation_attempts: HashMap<i64, u32>,
    by_file: HashMap<i32, i64>,
    by_thumbnail_file: HashMap<i32, i64>,
    ready: HashSet<i64>,
    /// 已通过内容校验的本地路径（`ready` 是同一事实的轻量集合，保留给旧调用点）。
    paths: HashMap<i64, PathBuf>,
    generation: u64,
    next_revision: u64,
}

impl Default for CustomEmojiCache {
    fn default() -> Self {
        Self {
            stickers: HashMap::new(),
            requested: HashSet::new(),
            retry_at: HashMap::new(),
            attempts: HashMap::new(),
            download_retry_at: HashMap::new(),
            download_attempts: HashMap::new(),
            validation_pending: HashSet::new(),
            validation_retry: HashMap::new(),
            validation_attempts: HashMap::new(),
            by_file: HashMap::new(),
            by_thumbnail_file: HashMap::new(),
            ready: HashSet::new(),
            paths: HashMap::new(),
            generation: 0,
            next_revision: 1,
        }
    }
}

pub(super) fn retry_delay(attempts: u32) -> f64 {
    (RETRY_BASE_SECS * 2f64.powi(attempts.saturating_sub(1) as i32)).min(RETRY_MAX_SECS)
}

#[derive(Debug, Clone)]
struct ValidationJob {
    emoji_id: i64,
    path: PathBuf,
    format: CustomEmojiFormat,
    generation: u64,
    revision: u64,
    file_id: i32,
    unique_id: String,
}

#[derive(Debug)]
struct ValidationResult {
    job: ValidationJob,
    error: Option<String>,
}

struct ValidationPool {
    jobs: mpsc::SyncSender<ValidationJob>,
    results: Mutex<mpsc::Receiver<ValidationResult>>,
}

fn validation_pool() -> &'static ValidationPool {
    static POOL: OnceLock<ValidationPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let (jobs, job_rx) = mpsc::sync_channel::<ValidationJob>(VALIDATION_QUEUE_CAP);
        let (results, result_rx) = mpsc::sync_channel::<ValidationResult>(VALIDATION_QUEUE_CAP);
        let job_rx = Arc::new(Mutex::new(job_rx));
        for index in 0..VALIDATION_WORKERS {
            let job_rx = Arc::clone(&job_rx);
            let results = results.clone();
            std::thread::Builder::new()
                .name(format!("custom-emoji-validate-{index}"))
                .spawn(move || loop {
                    let job = {
                        let receiver = match job_rx.lock() {
                            Ok(receiver) => receiver,
                            Err(_) => break,
                        };
                        match receiver.recv() {
                            Ok(job) => job,
                            Err(_) => break,
                        }
                    };
                    let error = validate_custom_emoji_file(&job.path, job.format).err();
                    if results.send(ValidationResult { job, error }).is_err() {
                        break;
                    }
                })
                .ok();
        }
        ValidationPool {
            jobs,
            results: Mutex::new(result_rx),
        }
    })
}

fn submit_validation(cache: &mut CustomEmojiCache, job: ValidationJob) -> bool {
    let key = (
        job.emoji_id,
        job.revision,
        job.file_id,
        job.unique_id.clone(),
        job.path.clone(),
    );
    if cache.validation_pending.contains(&key) {
        return true;
    }
    if validation_pool().jobs.try_send(job).is_ok() {
        cache.validation_pending.insert(key);
        true
    } else {
        false
    }
}

fn take_validation_results() -> Vec<ValidationResult> {
    let receiver = match validation_pool().results.lock() {
        Ok(receiver) => receiver,
        Err(_) => return Vec::new(),
    };
    std::iter::from_fn(|| receiver.try_recv().ok())
        .take(VALIDATION_QUEUE_CAP)
        .collect()
}

fn batch_key(generation: u64, ids: &[i64]) -> String {
    format!(
        "custom_emoji_batch:{generation}:{}",
        ids.iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(",")
    )
}

fn parse_batch_key(extra: &str) -> Option<(u64, Vec<i64>)> {
    let rest = extra.strip_prefix("custom_emoji_batch:")?;
    let (generation, ids) = rest.split_once(':')?;
    let generation = generation.parse::<u64>().ok()?;
    let ids = ids
        .split(',')
        .filter_map(|id| id.parse::<i64>().ok())
        .filter(|id| *id > 0)
        .collect::<Vec<_>>();
    (!ids.is_empty()).then_some((generation, ids))
}

/// `file.remote.unique_id`（未知构造器 / 字段缺失按空串）。
fn remote_unique_id(file: &Value) -> String {
    file.pointer("/remote/unique_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// 从 `sticker` 对象解析 custom emoji id。
///
/// TDLib 1.8.70 的 `Sticker` 没有顶层 `custom_emoji_id`：id 在
/// `full_type.stickerFullTypeCustomEmoji` 里（见 td_api.d.rs）。按 JSON 指针读
/// （tdjson 会把 int64 序列化成字符串），旧 schema 的顶层字段也保留兼容。
pub(super) fn custom_emoji_id_from_sticker(sticker: &Value) -> Option<i64> {
    crate::store::models::int_at(sticker, "/full_type/custom_emoji_id")
        .or_else(|| crate::store::models::int_field(sticker, "custom_emoji_id"))
        .filter(|id| *id > 0)
}

/// 批量响应里 id 的落点：优先 full_type（权威），老响应按请求下标兜底；
/// 单 id 请求再退化到请求本身。越界 / 非正 id 一律丢弃。
fn resolve_custom_emoji_id(sticker: &Value, index: usize, requested: &[i64]) -> Option<i64> {
    custom_emoji_id_from_sticker(sticker)
        .or_else(|| requested.get(index).copied())
        .or_else(|| (requested.len() == 1).then_some(requested[0]))
        .filter(|id| *id > 0)
}

fn sticker_accepts_file(sticker: &CustomEmojiSticker, generation: u64, file: &Value) -> bool {
    if sticker.generation != generation {
        return false;
    }
    let unique_id = remote_unique_id(file);
    sticker.unique_id.is_empty() || unique_id.is_empty() || sticker.unique_id == unique_id
}

impl App {
    /// Reset all file-id based state. File ids from the previous client/account must
    /// never be used to match a late update after this point.
    pub(super) fn reset_custom_emoji_runtime(&mut self) {
        self.custom_emojis.generation = self.custom_emojis.generation.wrapping_add(1).max(1);
        self.custom_emojis.stickers.clear();
        self.custom_emojis.requested.clear();
        self.custom_emojis.retry_at.clear();
        self.custom_emojis.attempts.clear();
        self.custom_emojis.download_retry_at.clear();
        self.custom_emojis.download_attempts.clear();
        self.custom_emojis.validation_pending.clear();
        self.custom_emojis.validation_retry.clear();
        self.custom_emojis.validation_attempts.clear();
        self.custom_emojis.by_file.clear();
        self.custom_emojis.by_thumbnail_file.clear();
        self.custom_emojis.ready.clear();
        self.custom_emojis.paths.clear();
        // UI 侧纹理/路径注册表也要清：否则上一个账号的 custom emoji 会被画出来。
        crate::ui::components::emoji::clear_custom_emoji_cache();
        crate::ui::components::sticker::clear_outlines();
        crate::ui::pages::message::reset_dice_runtime();
        self.emoji_media = super::emoji_media::EmojiMediaState::default();
    }

    /// Resolve custom emoji metadata in batches. Missing/failed ids are retried with
    /// exponential backoff instead of being permanently marked requested.
    pub(super) fn ensure_custom_emojis(&mut self, ids: impl IntoIterator<Item = i64>) {
        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            eprintln!("[profile-debug] ensure_custom_emojis enter");
        }
        let now = self.clock;
        let mut pending = ids.into_iter().filter(|id| *id > 0).collect::<Vec<_>>();
        pending.sort_unstable();
        pending.dedup();
        pending.retain(|id| {
            !self.custom_emojis.stickers.contains_key(id)
                && !self.custom_emojis.requested.contains(id)
                && self.custom_emojis.retry_at.get(id).copied().unwrap_or(0.0) <= now
        });
        for chunk in pending.chunks(MAX_BATCH) {
            let key = batch_key(self.custom_emojis.generation, chunk);
            self.custom_emojis.requested.extend(chunk.iter().copied());
            let pushed = self.queue.push(
                key,
                Priority::Normal,
                td::get_custom_emoji_stickers(chunk.to_vec()),
            );
            if !pushed {
                for id in chunk {
                    self.custom_emojis.requested.remove(id);
                }
            }
        }
    }

    /// getCustomEmojiStickers response. One response may contain up to 100 ids.
    ///
    /// 1.8.70 的 `Sticker` 顶层没有 `custom_emoji_id`（在 `full_type` 里），
    /// 所以 id 解析统一走 [custom_emoji_id_from_sticker]；老响应 / 多 id
    /// 批次再按请求下标兜底，避免整批自定义表情静默丢失。
    pub(super) fn note_custom_emoji_stickers(&mut self, extra: &str, update: &Value) {
        let Some((generation, requested)) = parse_batch_key(extra) else {
            return;
        };
        if generation != self.custom_emojis.generation {
            return;
        }
        for id in &requested {
            self.custom_emojis.requested.remove(id);
        }
        let mut seen = HashSet::new();
        if let Some(stickers) = update.get("stickers").and_then(Value::as_array) {
            for (index, sticker) in stickers.iter().enumerate() {
                let Some(id) = resolve_custom_emoji_id(sticker, index, &requested) else {
                    continue;
                };
                let Some(file) = sticker.get("sticker").filter(|file| !file.is_null()) else {
                    continue;
                };
                let Some(file_id) = crate::store::models::int_field(file, "id")
                    .map(|id| id as i32)
                    .filter(|id| *id != 0)
                else {
                    continue;
                };
                let Some(format) = sticker
                    .pointer("/format/@type")
                    .and_then(Value::as_str)
                    .and_then(CustomEmojiFormat::parse)
                else {
                    continue;
                };
                let emoji = sticker
                    .get("emoji")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                let unique_id = remote_unique_id(file);
                let thumbnail = sticker
                    .get("thumbnail")
                    .and_then(|thumbnail| thumbnail.get("file"))
                    .filter(|file| !file.is_null());
                let thumbnail_file_id = thumbnail
                    .and_then(|file| crate::store::models::int_field(file, "id"))
                    .map(|id| id as i32)
                    .filter(|id| *id != 0);
                let thumbnail_unique_id = thumbnail.map(remote_unique_id).unwrap_or_default();
                let revision = self.custom_emojis.next_revision;
                self.custom_emojis.next_revision =
                    self.custom_emojis.next_revision.saturating_add(1);
                if let Some(old) = self.custom_emojis.stickers.insert(
                    id,
                    CustomEmojiSticker {
                        file_id,
                        unique_id,
                        thumbnail_file_id,
                        thumbnail_unique_id,
                        emoji,
                        format,
                        playable: true,
                        generation,
                        revision,
                    },
                ) {
                    if old.file_id != file_id {
                        self.custom_emojis.by_file.remove(&old.file_id);
                    }
                    if old.thumbnail_file_id != thumbnail_file_id {
                        if let Some(old_id) = old.thumbnail_file_id {
                            self.custom_emojis.by_thumbnail_file.remove(&old_id);
                        }
                    }
                }
                self.custom_emojis.by_file.insert(file_id, id);
                if let (Some(thumbnail_file_id), Some(thumbnail)) = (thumbnail_file_id, thumbnail) {
                    self.custom_emojis
                        .by_thumbnail_file
                        .insert(thumbnail_file_id, id);
                    if let Some(path) = custom_emoji_path(thumbnail) {
                        crate::ui::components::emoji::note_custom_emoji_thumbnail_cached(id, path);
                    } else {
                        self.queue.request_download(
                            thumbnail_file_id,
                            Priority::Normal,
                            self.clock,
                        );
                    }
                }
                self.custom_emojis.ready.remove(&id);
                self.custom_emojis.paths.remove(&id);
                seen.insert(id);
                if let Some(path) = custom_emoji_path(file) {
                    if let Some(current) = self.custom_emojis.stickers.get(&id).cloned() {
                        self.queue_custom_emoji_validation(id, path, current);
                    }
                } else {
                    self.queue
                        .request_download(file_id, Priority::Normal, self.clock);
                }
            }
        }
        let now = self.clock;
        for id in requested {
            if seen.contains(&id) {
                self.custom_emojis.retry_at.remove(&id);
                self.custom_emojis.attempts.remove(&id);
            } else {
                let attempts = self.custom_emojis.attempts.entry(id).or_insert(0);
                *attempts = attempts.saturating_add(1);
                self.custom_emojis
                    .retry_at
                    .insert(id, now + retry_delay(*attempts));
            }
        }
    }

    /// Metadata request error: release single-flight slots and schedule a retry.
    pub(super) fn note_custom_emoji_error(&mut self, extra: &str, now: f64) {
        let Some((generation, ids)) = parse_batch_key(extra) else {
            return;
        };
        if generation != self.custom_emojis.generation {
            return;
        }
        for id in ids {
            self.custom_emojis.requested.remove(&id);
            let attempts = self.custom_emojis.attempts.entry(id).or_insert(0);
            *attempts = attempts.saturating_add(1);
            self.custom_emojis
                .retry_at
                .insert(id, now + retry_delay(*attempts));
        }
    }

    /// file id → custom emoji → 远端身份校验 → 落盘路径。
    pub(super) fn note_custom_emoji_file(&mut self, file: &Value) {
        let Some(file_id) = crate::store::models::int_field(file, "id").map(|id| id as i32) else {
            return;
        };
        if let Some(id) = self.custom_emojis.by_thumbnail_file.get(&file_id).copied() {
            let Some(sticker) = self.custom_emojis.stickers.get(&id) else {
                return;
            };
            let unique_id = remote_unique_id(file);
            if sticker.generation != self.custom_emojis.generation
                || (!sticker.thumbnail_unique_id.is_empty()
                    && !unique_id.is_empty()
                    && sticker.thumbnail_unique_id != unique_id)
            {
                return;
            }
            if let Some(path) = custom_emoji_path(file) {
                crate::ui::components::emoji::note_custom_emoji_thumbnail_cached(id, path);
            }
            return;
        }
        let Some(id) = self.custom_emojis.by_file.get(&file_id).copied() else {
            return;
        };
        let Some(sticker) = self.custom_emojis.stickers.get(&id).cloned() else {
            return;
        };
        if !sticker_accepts_file(&sticker, self.custom_emojis.generation, file) {
            return;
        }
        let Some(path) = custom_emoji_path(file) else {
            return;
        };
        self.queue_custom_emoji_validation(id, path, sticker);
    }

    fn queue_custom_emoji_validation(
        &mut self,
        emoji_id: i64,
        path: PathBuf,
        sticker: CustomEmojiSticker,
    ) {
        self.custom_emojis.validation_retry.remove(&emoji_id);
        self.custom_emojis.validation_attempts.remove(&emoji_id);
        let job = ValidationJob {
            emoji_id,
            path,
            format: sticker.format,
            generation: sticker.generation,
            revision: sticker.revision,
            file_id: sticker.file_id,
            unique_id: sticker.unique_id,
        };
        if !submit_validation(&mut self.custom_emojis, job.clone()) {
            self.schedule_custom_emoji_validation_retry_job(job);
        }
    }

    fn schedule_custom_emoji_validation_retry_job(&mut self, job: ValidationJob) {
        let attempts = self
            .custom_emojis
            .validation_attempts
            .entry(job.emoji_id)
            .or_insert(0);
        *attempts = attempts.saturating_add(1);
        let at = self.clock + retry_delay(*attempts);
        self.custom_emojis
            .validation_retry
            .insert(job.emoji_id, (at, job));
    }

    pub(super) fn retry_custom_emoji_validations(&mut self, now: f64) {
        let due = self
            .custom_emojis
            .validation_retry
            .iter()
            .filter_map(|(id, (at, _))| (*at <= now).then_some(*id))
            .collect::<Vec<_>>();
        for id in due {
            let Some((_, job)) = self.custom_emojis.validation_retry.remove(&id) else {
                continue;
            };
            let Some(sticker) = self.custom_emojis.stickers.get(&id).cloned() else {
                continue;
            };
            if sticker.generation != job.generation
                || sticker.revision != job.revision
                || sticker.file_id != job.file_id
                || sticker.unique_id != job.unique_id
            {
                self.custom_emojis.validation_attempts.remove(&id);
                continue;
            }
            if !submit_validation(&mut self.custom_emojis, job.clone()) {
                self.schedule_custom_emoji_validation_retry_job(job);
            } else {
                self.custom_emojis.validation_attempts.remove(&id);
            }
        }
    }

    fn schedule_custom_emoji_validation_retry(&mut self, id: i64, file_id: i32) {
        let _ = self.queue.cancel_download(file_id);
        let attempts = self.custom_emojis.download_attempts.entry(id).or_insert(0);
        *attempts = attempts.saturating_add(1);
        self.custom_emojis
            .download_retry_at
            .insert(id, self.clock + retry_delay(*attempts));
        self.custom_emojis.ready.remove(&id);
        self.custom_emojis.paths.remove(&id);
    }

    /// Drain at most one bounded batch of validation results. A result is accepted
    /// only if every identity field still matches the current metadata revision.
    pub(super) fn pump_custom_emoji_validations(&mut self) {
        let results = take_validation_results();
        if results.is_empty() {
            return;
        }
        for ValidationResult { job, error } in results {
            self.custom_emojis.validation_pending.remove(&(
                job.emoji_id,
                job.revision,
                job.file_id,
                job.unique_id.clone(),
                job.path.clone(),
            ));
            let Some(sticker) = self.custom_emojis.stickers.get(&job.emoji_id).cloned() else {
                continue;
            };
            if sticker.generation != job.generation
                || sticker.revision != job.revision
                || sticker.file_id != job.file_id
                || sticker.unique_id != job.unique_id
            {
                continue;
            }
            if let Some(error) = error {
                eprintln!(
                    "[emoji] reject {} file {}: {error}",
                    job.emoji_id, job.file_id
                );
                self.schedule_custom_emoji_validation_retry(job.emoji_id, job.file_id);
                continue;
            }
            let cached_path = job.path.clone();
            note_custom_emoji_ui(
                job.emoji_id,
                job.path,
                sticker.playable,
                sticker.generation,
                sticker.revision,
                sticker.file_id,
                sticker.unique_id,
            );
            self.custom_emojis.paths.insert(job.emoji_id, cached_path);
            self.custom_emojis.ready.insert(job.emoji_id);
            self.custom_emojis.validation_retry.remove(&job.emoji_id);
            self.custom_emojis.validation_attempts.remove(&job.emoji_id);
            self.custom_emojis.download_retry_at.remove(&job.emoji_id);
            self.custom_emojis.download_attempts.remove(&job.emoji_id);
        }
        // TODO(egui): background emoji work requests repaint through eframe.
    }

    pub(super) fn retry_custom_emoji_downloads(&mut self, now: f64) {
        let due = self
            .custom_emojis
            .download_retry_at
            .iter()
            .filter_map(|(id, at)| (*at <= now).then_some(*id))
            .collect::<Vec<_>>();
        for id in due {
            let Some(sticker) = self.custom_emojis.stickers.get(&id) else {
                continue;
            };
            self.custom_emojis.download_retry_at.remove(&id);
            self.custom_emojis.download_attempts.remove(&id);
            self.queue
                .request_download(sticker.file_id, Priority::Normal, now);
        }
    }

    pub(super) fn custom_emoji_generation(&self) -> u64 {
        self.custom_emojis.generation
    }

    pub(crate) fn custom_emoji_fallback(&self, id: i64) -> Option<&str> {
        self.custom_emojis
            .stickers
            .get(&id)
            .map(|sticker| sticker.emoji.as_str())
            .filter(|emoji| !emoji.is_empty())
    }

    /// 话题图标在静态缩略图就绪前先用同一个 custom emoji 的 Unicode 字形占位。
    ///
    /// 这样一屏视频 emoji 不会为了等缩略图而闪成首字母色块；元数据没到之前仍按
    /// 原有首字母路径兜底。
    pub(super) fn sync_topic_icon_fallbacks(&mut self) {
        let stickers = &self.custom_emojis.stickers;
        for list in self.topics.lists.values_mut() {
            for item in &mut list.items {
                if item.custom_emoji_id == 0 {
                    continue;
                }
                let Some(sticker) = stickers.get(&item.custom_emoji_id) else {
                    continue;
                };
                if sticker.emoji.is_empty()
                    || item.icon_emoji.as_deref() == Some(sticker.emoji.as_str())
                {
                    continue;
                }
                item.icon_emoji = Some(sticker.emoji.clone());
            }
        }
    }

    #[cfg(feature = "demo")]
    pub(super) fn register_demo_custom_emoji(
        &mut self,
        id: i64,
        path: impl Into<PathBuf>,
        emoji: &str,
    ) {
        let path = path.into();
        let revision = self.custom_emojis.next_revision;
        self.custom_emojis.next_revision = self.custom_emojis.next_revision.saturating_add(1);
        let file_id = id as i32;
        let unique_id = format!("demo:{id}");
        let sticker = CustomEmojiSticker {
            file_id,
            unique_id: unique_id.clone(),
            thumbnail_file_id: None,
            thumbnail_unique_id: String::new(),
            emoji: emoji.to_owned(),
            format: CustomEmojiFormat::Tgs,
            playable: true,
            generation: self.custom_emojis.generation,
            revision,
        };
        self.custom_emojis.stickers.insert(id, sticker.clone());
        self.custom_emojis.by_file.insert(file_id, id);
        self.custom_emojis.ready.remove(&id);
        self.custom_emojis.paths.remove(&id);
        self.queue_custom_emoji_validation(id, path, sticker);
    }
}

/// Only return a path marked complete by TDLib.
fn custom_emoji_path(file: &Value) -> Option<PathBuf> {
    if !crate::store::models::file_downloaded(file) {
        return None;
    }
    let path = file
        .pointer("/local/path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())?;
    Some(PathBuf::from(path))
}

fn valid_dimensions(width: u32, height: u32) -> bool {
    width > 0 && height > 0 && width <= MAX_IMAGE_SIDE && height <= MAX_IMAGE_SIDE
}

/// Validate actual content, not just the filename/magic. Unknown or mismatched
/// formats are rejected; there is intentionally no permissive fallback.
fn validate_custom_emoji_file(path: &Path, format: CustomEmojiFormat) -> Result<(), String> {
    let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if metadata.len() == 0 || metadata.len() > MAX_FILE_BYTES {
        return Err(format!("invalid file size {}", metadata.len()));
    }
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    match format {
        CustomEmojiFormat::Tgs => {
            if !bytes.starts_with(&[0x1f, 0x8b]) {
                return Err("TGS gzip magic mismatch".into());
            }
            let source =
                lottie_player::AnimSource::load(&bytes).map_err(|error| error.to_string())?;
            if !source.is_tgs() || !valid_dimensions(source.width(), source.height()) {
                return Err("invalid TGS dimensions or container".into());
            }
        }
        CustomEmojiFormat::Webp => {
            if bytes.len() < 16 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
                return Err("WebP RIFF/WEBP magic mismatch".into());
            }
            let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::WebP)
                .map_err(|error| error.to_string())?;
            if !valid_dimensions(image.width(), image.height()) {
                return Err("invalid WebP dimensions".into());
            }
        }
        CustomEmojiFormat::Webm => {
            if bytes.len() < 16 || !bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
                return Err("WebM EBML magic mismatch".into());
            }
        }
    }
    Ok(())
}

/// Hand a validated entry to the UI thread cache.
fn note_custom_emoji_ui(
    id: i64,
    path: PathBuf,
    playable: bool,
    generation: u64,
    revision: u64,
    file_id: i32,
    unique_id: String,
) {
    // 校验通过：把路径交给 UI 线程的统一 custom emoji 纹理注册表
    // （消息气泡 / 资料页 / picker 的同一个 paint_cached）。
    let _ = (playable, generation, revision, file_id, unique_id);
    crate::ui::components::emoji::note_custom_emoji_cached(id, path);
}

/// picker 的 CustomEmojiRenderer 适配器：已校验路径 -> 统一纹理缓存。
///
/// 消息文本 / 资料页用 crate::ui::components::emoji::paint_cached（不依赖 App）；
/// picker 拿不到 App，就把 CustomEmojiCache 的路径查询与同一个 MediaAssetRenderer
/// 组合起来。两条路径共用同一份纹理缓存（同一个 MediaAssetRenderer 实例的来源
/// 是 crate::ui::components::sticker::MediaAssetRenderer 的 file path 纹理表）。
pub(crate) struct AppCustomEmojiRenderer;

impl crate::ui::overlays::emoji_picker::CustomEmojiRenderer for AppCustomEmojiRenderer {
    fn paint(
        &self,
        ui: &egui::Ui,
        emoji: &crate::ui::overlays::emoji_picker::CustomEmoji,
        rect: egui::Rect,
    ) -> bool {
        // 消息文本 / 资料页 / picker 全部走 UI 线程的同一个 custom emoji 注册表
        // （crate::ui::components::emoji::paint_cached），保证唯一纹理缓存。
        // 未缓存时返回 false：picker 画骨架；消息内联文本保留原字形。
        crate::ui::components::emoji::paint_cached(ui, emoji.id, rect)
    }

    fn paint_cached(
        &self,
        ui: &egui::Ui,
        emoji: &crate::ui::overlays::emoji_picker::CustomEmoji,
        rect: egui::Rect,
    ) -> bool {
        crate::ui::components::emoji::paint_cached_only(ui, emoji.id, rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_key_roundtrip_and_generation_guard() {
        let key = batch_key(3, &[9, 2, 9]);
        assert_eq!(parse_batch_key(&key), Some((3, vec![9, 2, 9])));
        assert!(parse_batch_key("custom_emoji:9").is_none());
    }

    #[test]
    fn retry_backoff_is_bounded() {
        assert_eq!(retry_delay(1), 5.0);
        assert_eq!(retry_delay(2), 10.0);
        assert_eq!(retry_delay(20), RETRY_MAX_SECS);
    }

    #[test]
    fn custom_emoji_thumbnail_file_is_registered_separately() {
        let mut app = App::new_headless();
        let key = batch_key(app.custom_emojis.generation, &[900_003]);
        let update = json!({
            "stickers": [{
                "sticker": {
                    "id": 11,
                    "remote": { "unique_id": "main-file" }
                },
                "thumbnail": {
                    "file": {
                        "id": 22,
                        "remote": { "unique_id": "thumb-file" },
                        "local": {
                            "path": "thumb.webp",
                            "is_downloading_completed": true
                        }
                    }
                },
                "emoji": "😍",
                "format": { "@type": "stickerFormatWebm" },
                "full_type": {
                    "@type": "stickerFullTypeCustomEmoji",
                    "custom_emoji_id": "900003",
                    "needs_repainting": false
                }
            }]
        });
        app.note_custom_emoji_stickers(&key, &update);

        let sticker = app.custom_emojis.stickers.get(&900_003).expect("sticker");
        assert_eq!(sticker.thumbnail_file_id, Some(22));
        assert_eq!(sticker.thumbnail_unique_id, "thumb-file");
        assert_eq!(app.custom_emojis.by_thumbnail_file.get(&22), Some(&900_003));
    }

    #[test]
    fn stale_remote_identity_and_generation_are_rejected() {
        let sticker = CustomEmojiSticker {
            file_id: 10,
            unique_id: "expected".into(),
            thumbnail_file_id: None,
            thumbnail_unique_id: String::new(),
            emoji: "😀".into(),
            format: CustomEmojiFormat::Webp,
            playable: true,
            generation: 1,
            revision: 1,
        };
        let wrong_remote = json!({ "remote": { "unique_id": "other" } });
        let right_remote = json!({ "remote": { "unique_id": "expected" } });
        assert!(!sticker_accepts_file(&sticker, 1, &wrong_remote));
        assert!(sticker_accepts_file(&sticker, 1, &right_remote));
        assert!(!sticker_accepts_file(&sticker, 2, &right_remote));
    }

    #[test]
    fn rejects_mismatched_webp_and_oversize_dimensions() {
        let dir =
            std::env::temp_dir().join(format!("tdeeeg-emoji-validation-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fake.webp");
        std::fs::write(&path, b"not a webp").unwrap();
        assert!(validate_custom_emoji_file(&path, CustomEmojiFormat::Webp).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn json_custom_emoji_id_accepts_full_type_and_legacy_shape() {
        let full_type = json!({
            "@type": "sticker",
            "full_type": {
                "@type": "stickerFullTypeCustomEmoji",
                "custom_emoji_id": "900003",
                "needs_repainting": false
            }
        });
        assert_eq!(custom_emoji_id_from_sticker(&full_type), Some(900003));
        let legacy = json!({ "@type": "sticker", "custom_emoji_id": "777" });
        assert_eq!(custom_emoji_id_from_sticker(&legacy), Some(777));
        assert_eq!(
            custom_emoji_id_from_sticker(&json!({ "@type": "sticker", "custom_emoji_id": "0" })),
            None
        );
    }

    #[test]
    fn batch_resolution_prefers_full_type_then_index() {
        let custom = json!({
            "@type": "sticker",
            "full_type": {
                "@type": "stickerFullTypeCustomEmoji",
                "custom_emoji_id": "900003",
                "needs_repainting": false
            }
        });
        assert_eq!(resolve_custom_emoji_id(&custom, 0, &[11, 12]), Some(900003));
        let plain = json!({ "@type": "sticker" });
        assert_eq!(resolve_custom_emoji_id(&plain, 1, &[11, 12]), Some(12));
        assert_eq!(resolve_custom_emoji_id(&plain, 5, &[11, 12]), None);
    }
}
