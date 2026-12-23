//! 待发送附件的数据层。
//!
//! 职责：保存草稿里的附件列表（路径 / 种类 / 尺寸 / 描述 / 封面 / 剧透），
//! 给出文件分类与大小校验，以及发送时的相册分组。
//! 不碰 egui、不发 TDLib 请求：UI 只读快照，App 负责发送。

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

/// 附件最终发送类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AttachmentKind {
    Photo,
    Video,
    Animation,
    Audio,
    #[default]
    Document,
}

impl AttachmentKind {
    /// TDLib 内容名（日志 / 调试用）。
    pub fn as_str(self) -> &'static str {
        match self {
            AttachmentKind::Photo => "photo",
            AttachmentKind::Video => "video",
            AttachmentKind::Animation => "animation",
            AttachmentKind::Audio => "audio",
            AttachmentKind::Document => "document",
        }
    }

    /// 相册分组：**媒体组**（图片 + 视频）与**文件组**（文档 + 音乐）两组，动图不进相册。
    ///
    /// TDLib 的 `sendMessageAlbum` 只接受 audio、document、photo 和 video 消息；
    /// **类型不同就另起一组**；动图永远单独一条。
    /// 文档与音乐可以同组，但组内音乐按文档发送（见 `app::chat_actions::build_chunk`）。
    ///
    /// 换句话说：图片/视频不能和文档/音乐混组；文档与音乐可以同组，但组内音乐按文档发送。
    pub fn album_group(self) -> Option<u8> {
        match self {
            AttachmentKind::Photo | AttachmentKind::Video => Some(0),
            AttachmentKind::Document | AttachmentKind::Audio => Some(1),
            AttachmentKind::Animation => None,
        }
    }

    /// 相册里这条附件在**含文档的批次**里是否必须按文档发送。
    ///
    /// TDLib 的相册要求内容同类型
    ///；单条音乐不进相册，
    /// 仍然按 `inputMessageAudio` 发送，保留音乐展示。
    ///
    /// **判定是批次级的**：[album_must_send_as_document] 只看「这一批里有没有文档」，
    /// 不能只按种类判断——纯音乐批次整体按文档发会让接收方收到文件，而不是可播放的音乐条目。
    pub fn needs_document_in_album(self) -> bool {
        matches!(self, AttachmentKind::Audio)
    }

    /// 托盘里的"卡片样式"（文件名 / 大小 / 删除）还是"方块缩略图"。
    pub fn is_card(self) -> bool {
        matches!(
            self,
            AttachmentKind::Document | AttachmentKind::Video | AttachmentKind::Audio
        )
    }

    /// 是否支持剧透遮挡（只有图片 / 视频）。
    pub fn can_spoil(self) -> bool {
        matches!(self, AttachmentKind::Photo | AttachmentKind::Video)
    }

    /// 是否可以设置封面（卡片类：文档 / 视频 / 音频）。
    pub fn can_cover(self) -> bool {
        self.is_card()
    }
}

/// 一个待发送附件。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttachmentItem {
    /// 本地绝对路径（TDLib `inputFileLocal` 直接用）。
    pub path: PathBuf,
    /// 文件名（不带目录）。
    pub name: String,
    /// 文件大小（字节）。
    pub size: u64,
    pub kind: AttachmentKind,
    pub width: i32,
    pub height: i32,
    /// 时长（秒；视频 / 音频）。
    pub duration: i32,
    /// 尺寸探测失败（无法解码）：按文档发送。
    pub probe_failed: bool,
    /// 该文件单独的描述（相册里每个文件可各自带描述）。
    pub caption: String,
    /// 自定义封面（本地路径）。
    pub cover: Option<PathBuf>,
    /// 文档 / 音频的自定义封面生成的 TDLib 缩略图（视频直接把 `cover` 交给 TDLib）。
    ///
    /// 与 `cover` 一起由 `ComposerAttachments::set_cover` 写入 / 清除：
    /// `InputDocument.thumbnail` 与 `InputAudio.album_cover_thumbnail` 只收
    /// `InputThumbnail`（本地 JPEG + 尺寸），不能直接传封面原图。
    pub cover_thumbnail: Option<CoverThumbnail>,
    /// 发送时以剧透遮挡（仅图片 / 视频）。
    pub spoiler: bool,
}

/// 文档 / 音频自定义封面生成的缩略图（TDLib `InputThumbnail` 的本地文件 + 尺寸）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverThumbnail {
    pub path: PathBuf,
    pub width: i32,
    pub height: i32,
}

/// 封面缩略图长边上限（TDLib `InputThumbnail`：宽高不应超过 320）。
const COVER_THUMB_MAX_EDGE: u32 = 320;
/// 封面缩略图大小上限（TDLib `InputThumbnail`：小于 200 KB）。
const COVER_THUMB_MAX_BYTES: usize = 200 * 1024;
/// 封面源文件大小上限（超过就不解码，避免把超大文件整张读进内存）。
const COVER_SOURCE_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// 把用户选的封面图压成 TDLib `InputThumbnail` 可接受的 JPEG：长边 ≤ 320、
/// 白底合成透明通道（透明 PNG 不会变黑底）、体积 < 200 KB，落在 `cache_dir` 下。
///
/// TDLib 的 `InputVideo.cover` 可以直接收本地封面文件，但 `InputDocument.thumbnail` /
/// `InputAudio.album_cover_thumbnail` 只收 `InputThumbnail`，所以文档 / 音频的封面
/// 必须在客户端先生成缩略图；否则用户选了封面也会在发送时被静默丢弃。
pub fn cover_thumbnail(cover: &Path, cache_dir: &Path) -> Result<CoverThumbnail, String> {
    let meta = std::fs::metadata(cover).map_err(|error| format!("读取封面文件失败: {error}"))?;
    if meta.len() > COVER_SOURCE_MAX_BYTES {
        return Err(format!("封面文件过大（{} 字节）", meta.len()));
    }
    let frame = image::ImageReader::open(cover)
        .map_err(|error| format!("打开封面失败: {error}"))?
        .with_guessed_format()
        .map_err(|error| format!("识别封面格式失败: {error}"))?
        .decode()
        .map_err(|error| format!("解码封面失败: {error}"))?;
    let (src_w, src_h) = (frame.width(), frame.height());
    if src_w == 0 || src_h == 0 {
        return Err("封面图片尺寸为空".to_string());
    }
    let resized = if src_w.max(src_h) > COVER_THUMB_MAX_EDGE {
        let scale = f64::from(COVER_THUMB_MAX_EDGE) / f64::from(src_w.max(src_h));
        let width = ((f64::from(src_w) * scale).round() as u32).max(1);
        let height = ((f64::from(src_h) * scale).round() as u32).max(1);
        frame.resize_exact(width, height, image::imageops::FilterType::Lanczos3)
    } else {
        frame
    };
    let (width, height) = (resized.width(), resized.height());
    let bytes = encode_cover_jpeg(&resized)?;
    // 文件名由源文件身份（路径 + 大小 + 修改时间）决定：同一张封面重复选择复用同一份缩略图。
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    cover.hash(&mut hasher);
    meta.len().hash(&mut hasher);
    if let Ok(modified) = meta.modified() {
        modified.hash(&mut hasher);
    }
    let hash = hasher.finish();
    let path = cache_dir.join(format!("cover-{hash:016x}.jpg"));
    if std::fs::metadata(&path)
        .map(|existing| existing.len() == bytes.len() as u64)
        .unwrap_or(false)
    {
        return Ok(CoverThumbnail {
            path,
            width: width as i32,
            height: height as i32,
        });
    }
    std::fs::create_dir_all(cache_dir).map_err(|error| format!("创建封面缓存目录失败: {error}"))?;
    // 先写临时文件再改名：TDLib 读到的总是完整 JPEG。
    let tmp = cache_dir.join(format!("cover-{hash:016x}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, &bytes).map_err(|error| format!("写入封面缩略图失败: {error}"))?;
    if let Err(error) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("保存封面缩略图失败: {error}"));
    }
    Ok(CoverThumbnail {
        path,
        width: width as i32,
        height: height as i32,
    })
}

/// 白底合成 alpha 后编码 JPEG；质量逐级下调直到 < 200 KB。
fn encode_cover_jpeg(frame: &image::DynamicImage) -> Result<Vec<u8>, String> {
    let (width, height) = (frame.width(), frame.height());
    let rgba = frame.to_rgba8();
    let mut rgb = image::RgbImage::from_pixel(width, height, image::Rgb([255, 255, 255]));
    for (x, y, pixel) in rgba.enumerate_pixels() {
        let alpha = f32::from(pixel[3]) / 255.0;
        let target = rgb.get_pixel_mut(x, y);
        for channel in 0..3 {
            let blended = f32::from(pixel[channel]) * alpha + 255.0 * (1.0 - alpha);
            target.0[channel] = blended.round() as u8;
        }
    }
    let mut bytes = Vec::new();
    for quality in [85u8, 75, 65, 55, 45, 35, 25, 15] {
        bytes.clear();
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality);
        image::ImageEncoder::write_image(
            encoder,
            rgb.as_raw(),
            width,
            height,
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|error| format!("封面缩略图编码失败: {error}"))?;
        if bytes.len() < COVER_THUMB_MAX_BYTES {
            return Ok(bytes);
        }
    }
    Err(format!(
        "封面缩略图超过 {} KB",
        COVER_THUMB_MAX_BYTES / 1024
    ))
}

impl AttachmentItem {
    /// 按路径登记（大小 / 名称自己取；分类由 [classify] 决定）。
    pub fn stat(path: &Path) -> Self {
        let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string();
        Self {
            path: path.to_path_buf(),
            name,
            size,
            ..Self::default()
        }
    }

    /// 用于展示的大小文案（1024 进位，≥100 取整）。
    pub fn size_text(&self) -> String {
        format_size(self.size)
    }
}

/// 字节数 → 可读文案。
pub fn format_size(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{} {}", value.round() as u64, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// 常见图片扩展名。
const IMAGE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "heif", "tif", "tiff", "ico",
];
/// 是否图片扩展名（富文本文件块按真实介质接查看器用；与 [classify] 同一份表）。
pub fn is_image_extension(ext: &str) -> bool {
    IMAGE_EXTS.contains(&ext.to_ascii_lowercase().as_str())
}

/// 是否视频扩展名（投票弹窗判断「图片还是视频」用；与 [classify] 同一份表）。
pub fn is_video_extension(ext: &str) -> bool {
    VIDEO_EXTS.contains(&ext.to_ascii_lowercase().as_str())
}

/// 是否音频扩展名（富文本文件块按真实介质接播放器用；与 [classify] 同一份表）。
pub fn is_audio_extension(ext: &str) -> bool {
    AUDIO_EXTS.contains(&ext.to_ascii_lowercase().as_str())
}

/// 常见视频扩展名。
const VIDEO_EXTS: &[&str] = &[
    "mp4", "mov", "mkv", "avi", "webm", "m4v", "mpeg", "mpg", "wmv", "flv", "3gp", "ts", "mts",
    "ogv",
];
/// 常见音频扩展名。
const AUDIO_EXTS: &[&str] = &[
    "mp3", "m4a", "aac", "ogg", "opus", "flac", "wav", "wma", "amr",
];

/// 分类失败的原因（UI 直接 toast）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClassifyRejection {
    /// 超过 4GB 硬上限。
    TooLarge4Gb,
    /// 超过 2GB 且没有 Premium。
    NeedsPremium2Gb,
    /// 相册里放不下（尺寸超限）。
    TooLargeToAlbum,
}

impl ClassifyRejection {
    /// 文案（语言包 key）。
    pub fn text(self) -> String {
        match self {
            ClassifyRejection::TooLarge4Gb => {
                crate::i18n::tr_owned("own.common.file_exceeds_the_4_gb_limit_and_cannot_be_sent")
            }
            ClassifyRejection::NeedsPremium2Gb => {
                crate::i18n::tr_owned("own.common.sending_files_over_2_gb_requires_telegram_premium")
            }
            ClassifyRejection::TooLargeToAlbum => {
                crate::i18n::tr_owned("own.common.file_is_too_large_to_add")
            }
        }
    }
}

/// 分类结果。
#[derive(Debug, Clone, PartialEq)]
pub enum ClassifyOutcome {
    Ok(AttachmentItem),
    /// 拒绝：附原因与"是否以文档兜底"（相册外的超限图片按文档发送）。
    Rejected(ClassifyRejection),
}

const BYTES_2GB: u64 = 2 * 1024 * 1024 * 1024;
const BYTES_4GB: u64 = 4 * 1024 * 1024 * 1024;
/// 相册单组上限（TDLib `sendMessageAlbum` 最多 10 条）。
pub const ALBUM_MAX: usize = 10;
const RATIO_LIMIT: f64 = 20.0;
const DIMENSION_SUM_LIMIT: i64 = 10000;

/// 读取图片尺寸（不解码整张图，只读头部）。
fn probe_image(path: &Path) -> Option<(i32, i32)> {
    image::image_dimensions(path)
        .ok()
        .map(|(w, h)| (w as i32, h as i32))
}

/// 分类并校验一个文件。
///
/// `album` = 当前列表里已经有可组相册的附件（沿用 判定，避免同一批里混入
/// 超尺寸媒体）；`force_document` = 走「文件」菜单，一律按普通文档发送。
pub fn classify(path: &Path, force_document: bool, album: bool, premium: bool) -> ClassifyOutcome {
    let mut item = AttachmentItem::stat(path);
    if item.name.is_empty() {
        item.name = path.to_string_lossy().into_owned();
    }
    if item.size > BYTES_4GB {
        return ClassifyOutcome::Rejected(ClassifyRejection::TooLarge4Gb);
    }
    if item.size > BYTES_2GB && !premium {
        return ClassifyOutcome::Rejected(ClassifyRejection::NeedsPremium2Gb);
    }
    if force_document {
        item.kind = AttachmentKind::Document;
        return ClassifyOutcome::Ok(item);
    }
    let ext = extension(&item.name);
    let is_image = IMAGE_EXTS.contains(&ext.as_str());
    let is_video = VIDEO_EXTS.contains(&ext.as_str());
    // 音频一律按音乐发送（只看扩展名，不解码）。
    if AUDIO_EXTS.contains(&ext.as_str()) {
        item.kind = AttachmentKind::Audio;
        return ClassifyOutcome::Ok(item);
    }
    // 未知类型一律按文档。
    if !is_image && !is_video {
        item.kind = AttachmentKind::Document;
        return ClassifyOutcome::Ok(item);
    }
    // GIF 一律按动图（不进相册）。
    if ext == "gif" {
        item.kind = AttachmentKind::Animation;
        if let Some((w, h)) = probe_image(path) {
            item.width = w;
            item.height = h;
        }
        return ClassifyOutcome::Ok(item);
    }
    if is_video {
        // 视频尺寸/时长由 TDLib 服务端探测（本客户端没有可靠的解码器路径），
        // 只做大小与相册约束判断。宽高为 0 时 TDLib 自己填。
        item.kind = AttachmentKind::Video;
        return ClassifyOutcome::Ok(item);
    }
    match probe_image(path) {
        Some((w, h)) => {
            item.width = w;
            item.height = h;
            let ratio = f64::from(w.max(h)) / f64::from(w.min(h).max(1));
            let sum = i64::from(w) + i64::from(h);
            if ratio > RATIO_LIMIT || sum > DIMENSION_SUM_LIMIT {
                if album {
                    return ClassifyOutcome::Rejected(ClassifyRejection::TooLargeToAlbum);
                }
                // 不在相册里：按文档发送，保留原图。
                item.kind = AttachmentKind::Document;
                return ClassifyOutcome::Ok(item);
            }
            item.kind = AttachmentKind::Photo;
            ClassifyOutcome::Ok(item)
        }
        None => {
            // 探针失败：按文档发送（probeFailed 兜底）。
            item.kind = AttachmentKind::Document;
            item.probe_failed = true;
            ClassifyOutcome::Ok(item)
        }
    }
}

/// 当前列表是否已经处于"相册模式"（不含动图）。
pub fn in_album(items: &[AttachmentItem]) -> bool {
    items.iter().any(|item| item.kind.album_group().is_some())
}

/// 把一个新附件追加进列表；返回实际添加的数量（重复路径不重复添加）。
pub fn push_unique(items: &mut Vec<AttachmentItem>, item: AttachmentItem) -> bool {
    if items.iter().any(|existing| existing.path == item.path) {
        return false;
    }
    items.push(item);
    true
}

/// 本批里某条附件是否必须改成「文档」身份发送（批次级判定）。
///
/// TDLib 的 `sendMessageAlbum` 要求同批内容同类型（`assets/td_api.tl`：「only audio,
/// document, photo and video messages can be grouped」），
/// 因此把**与文档同批**的音乐改按文档发。只有这条规则：
///
/// - 批次里**同时有文档**：音乐按文档发（`inputMessageDocument`），与文档同类型才能进相册。
/// - 纯音乐批次：全部保留 `inputMessageAudio`，接收方看到的是可播放的音乐条目。
///   用户选 2 首歌收到 2 个文件。
pub fn album_must_send_as_document(items: &[AttachmentItem], batch: &[usize]) -> bool {
    let mut has_document = false;
    let mut has_audio = false;
    for index in batch {
        match items.get(*index).map(|item| item.kind) {
            Some(AttachmentKind::Document) => has_document = true,
            Some(AttachmentKind::Audio) => has_audio = true,
            _ => {}
        }
    }
    has_document && has_audio
}

/// 发送时的批次：一批 = 一次 `sendMessage` 或一次 `sendMessageAlbum`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendBatch {
    /// 该批包含的附件下标（按列表顺序）。
    pub indexes: Vec<usize>,
}

/// 是否必须单独发送、不能进任何相册。
///
/// 目前只有一种：**WEBP 文档**。TDLib 服务端在相册里会忽略 `force_file`，
/// 一张 WEBP 文档会让**整册上传失败**
fn needs_own_batch(item: &AttachmentItem) -> bool {
    item.kind == AttachmentKind::Document && item.name.to_ascii_lowercase().ends_with(".webp")
}

/// 把附件按相册规则切分成发送批次（分组 + 10 条上限）。
///
/// 规则：图片 / 视频可混组；音频各自一组；文档各自一组；动图单独发送（不进相册）。
pub fn batches(items: &[AttachmentItem]) -> Vec<SendBatch> {
    let mut out: Vec<SendBatch> = Vec::new();
    let mut index = 0;
    while index < items.len() {
        let Some(group) = items[index].kind.album_group() else {
            out.push(SendBatch {
                indexes: vec![index],
            });
            index += 1;
            continue;
        };
        // WEBP 文档不能进相册（见 [needs_own_batch]）：单独成批。
        if needs_own_batch(&items[index]) {
            out.push(SendBatch {
                indexes: vec![index],
            });
            index += 1;
            continue;
        }
        let mut batch = SendBatch {
            indexes: vec![index],
        };
        let mut next = index + 1;
        while next < items.len() && batch.indexes.len() < ALBUM_MAX {
            // 组内遇到「必须自己一条」的附件（WEBP 文档）：本批到此为止，
            // 由外层循环把它单独发出去。
            if needs_own_batch(&items[next]) {
                break;
            }
            if items[next].kind.album_group() == Some(group) {
                batch.indexes.push(next);
            } else {
                // 不同相册组（含不进相册的动图）：本批到此为止。
                //
                // 这里必须无条件 break：只对「另一个相册组」break 时，遇到
                // album_group() == None 的动图时既不入批也不结束，下标继续往后走，
                // 于是「图片 + GIF + 图片」里的 GIF 永远进不了任何批次（静默丢文件）。
                break;
            }
            next += 1;
        }
        index = batch.indexes.last().copied().unwrap_or(index) + 1;
        out.push(batch);
    }
    out
}
