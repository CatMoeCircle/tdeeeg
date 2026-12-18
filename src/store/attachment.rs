//! 待发送附件的数据层。
//!
//! 职责：保存草稿里的附件列表（路径 / 种类 / 尺寸 / 描述 / 封面 / 剧透），
//! 给出文件分类与大小校验，以及发送时的相册分组。
//! 不碰 egui、不发 TDLib 请求：UI 只读快照，App 负责发送。

use std::path::{Path, PathBuf};

use serde_json::Value;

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
    /// 发送时以剧透遮挡（仅图片 / 视频）。
    pub spoiler: bool,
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
/// 是否视频扩展名（投票弹窗判断「图片还是视频」用；与 [classify] 同一份表）。
pub fn is_video_extension(ext: &str) -> bool {
    VIDEO_EXTS.contains(&ext.to_ascii_lowercase().as_str())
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
                crate::i18n::web("preview.fileTooLarge4gb", "文件超过 4GB 上限，无法发送")
            }
            ClassifyRejection::NeedsPremium2Gb => crate::i18n::web(
                "preview.fileNeedPremium2gb",
                "发送超过 2GB 的文件需要 Telegram Premium",
            ),
            ClassifyRejection::TooLargeToAlbum => {
                crate::i18n::web("preview.fileTooLargeToAlbum", "文件太大无法添加")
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

/// TDLib `file` 对象里的本地路径（上传完成后回填，用于失败重试 / 日志）。
pub fn file_local_path(file: &Value) -> Option<PathBuf> {
    file.pointer("/local/path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, kind: AttachmentKind) -> AttachmentItem {
        AttachmentItem {
            path: PathBuf::from(name),
            name: name.to_string(),
            kind,
            ..AttachmentItem::default()
        }
    }

    #[test]
    fn size_text_matches_web() {
        assert_eq!(format_size(0), "0 B");
        // `formatSize`：>= 100 取整，< 100 保留一位小数。
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(format_size(150 * 1024), "150 KB");
        assert_eq!(format_size(40 * 1024), "40.0 KB");
    }

    #[test]
    fn album_groups_follow_tdlib_rules() {
        // 媒体组：图片 + 视频可以互混。
        assert_eq!(AttachmentKind::Photo.album_group(), Some(0));
        assert_eq!(AttachmentKind::Video.album_group(), Some(0));
        // 文件组：文档 + 音乐可以同组（组内音乐按文档发送）。
        assert_eq!(AttachmentKind::Document.album_group(), Some(1));
        assert_eq!(AttachmentKind::Audio.album_group(), Some(1));
        assert_eq!(
            AttachmentKind::Document.album_group(),
            AttachmentKind::Audio.album_group()
        );
        // 动图永远不进相册。
        assert_eq!(AttachmentKind::Animation.album_group(), None);
        // 媒体组 ≠ 文件组：图片 / 视频不能和文档 / 音乐混组。
        assert_ne!(
            AttachmentKind::Photo.album_group(),
            AttachmentKind::Document.album_group()
        );
        assert_ne!(
            AttachmentKind::Video.album_group(),
            AttachmentKind::Audio.album_group()
        );
    }

    /// 相册里只有音乐需要改用「文档」身份（TDLib 相册同类型约束 / 处理）。
    #[test]
    fn only_audio_needs_document_identity_in_album() {
        assert!(AttachmentKind::Audio.needs_document_in_album());
        for kind in [
            AttachmentKind::Photo,
            AttachmentKind::Video,
            AttachmentKind::Document,
            AttachmentKind::Animation,
        ] {
            assert!(!kind.needs_document_in_album(), "{kind:?} 不该被改写");
        }
    }

    /// 批次级判定：只有「文档 + 音乐」同批时音乐才改成文档身份；纯音乐批次保持音乐。
    #[test]
    fn album_document_identity_is_batch_level() {
        let mut doc = item("a.pdf", AttachmentKind::Document);
        doc.caption = String::new();
        let audio = item("b.mp3", AttachmentKind::Audio);
        // 文档 + 音乐同批：需要改写身份（否则 TDLib 相册类型不一致）。
        assert!(album_must_send_as_document(
            &[doc.clone(), audio.clone()],
            &[0, 1]
        ));
        // 纯音乐批次：不改写，保留 inputMessageAudio。
        assert!(!album_must_send_as_document(
            &[audio.clone(), item("c.mp3", AttachmentKind::Audio)],
            &[0, 1]
        ));
        // 纯文档批次：没有音乐要改写。
        assert!(!album_must_send_as_document(&[doc], &[0]));
        // 下标越界不能 panic（防御性：调用方传脏下标）。
        assert!(!album_must_send_as_document(&[], &[0, 3]));
    }

    /// 文档 + 音乐进同一个相册（文件组），图片 + 视频进另一个（媒体组）。
    ///
    /// 分组是**按选择顺序连续**的：遇到类型变化就另起一组，
    /// `AddAlbum()` 另起一组，不会为了凑组去重排用户选的文件。
    #[test]
    fn batches_group_files_together_but_never_with_media() {
        // 连续的文件组：文档 + 音乐 + 文档 → 一个相册。
        let files = vec![
            item("a.pdf", AttachmentKind::Document),
            item("b.mp3", AttachmentKind::Audio),
            item("c.zip", AttachmentKind::Document),
        ];
        let file_batches = batches(&files);
        assert_eq!(file_batches.len(), 1, "文档与音乐应同组: {file_batches:?}");
        assert_eq!(file_batches[0].indexes, vec![0, 1, 2]);

        // 连续的媒体组：图片 + 视频 → 一个相册。
        let media = vec![
            item("a.png", AttachmentKind::Photo),
            item("b.mp4", AttachmentKind::Video),
        ];
        let media_batches = batches(&media);
        assert_eq!(media_batches.len(), 1);
        assert_eq!(media_batches[0].indexes, vec![0, 1]);

        // 连续的两段：媒体组一段 + 文件组一段 → 两个相册。
        let grouped = vec![
            item("a.png", AttachmentKind::Photo),
            item("b.mp4", AttachmentKind::Video),
            item("c.pdf", AttachmentKind::Document),
            item("d.mp3", AttachmentKind::Audio),
        ];
        let grouped_batches = batches(&grouped);
        assert_eq!(
            grouped_batches.len(),
            2,
            "媒体与文件必须分两组: {grouped_batches:?}"
        );
        assert_eq!(grouped_batches[0].indexes, vec![0, 1]);
        assert_eq!(grouped_batches[1].indexes, vec![2, 3]);

        // 交错顺序：各成一组，不重排用户的选择顺序。
        let interleaved = vec![
            item("a.png", AttachmentKind::Photo),
            item("b.pdf", AttachmentKind::Document),
            item("c.mp4", AttachmentKind::Video),
            item("d.mp3", AttachmentKind::Audio),
        ];
        let interleaved_batches = batches(&interleaved);
        assert_eq!(interleaved_batches.len(), 4, "交错时按顺序各成一组");
        assert_eq!(interleaved_batches[0].indexes, vec![0]);
        assert_eq!(interleaved_batches[1].indexes, vec![1]);
        assert_eq!(interleaved_batches[2].indexes, vec![2]);
        assert_eq!(interleaved_batches[3].indexes, vec![3]);
    }

    #[test]
    fn batches_keep_media_together_and_cap_at_ten() {
        let mut items: Vec<AttachmentItem> = (0..12)
            .map(|i| item(&format!("p{i}.png"), AttachmentKind::Photo))
            .collect();
        items.push(item("a.mp3", AttachmentKind::Audio));
        items.push(item("g.gif", AttachmentKind::Animation));
        items.push(item("d.pdf", AttachmentKind::Document));
        let batches = batches(&items);
        assert_eq!(batches.len(), 5);
        assert_eq!(batches[0].indexes.len(), 10);
        assert_eq!(batches[1].indexes, vec![10, 11]);
        assert_eq!(batches[2].indexes, vec![12]);
        assert_eq!(batches[3].indexes, vec![13]);
        assert_eq!(batches[4].indexes, vec![14]);
    }

    #[test]
    fn batches_never_mix_different_album_groups() {
        let items = vec![
            item("a.png", AttachmentKind::Photo),
            item("b.pdf", AttachmentKind::Document),
            item("c.png", AttachmentKind::Photo),
        ];
        let batches = batches(&items);
        assert_eq!(batches.len(), 3, "不同相册组不能合并成一批");
        assert_eq!(batches[0].indexes, vec![0]);
        assert_eq!(batches[1].indexes, vec![1]);
        assert_eq!(batches[2].indexes, vec![2]);
    }

    #[test]
    fn animation_between_photos_is_never_dropped() {
        let items = vec![
            item("a.png", AttachmentKind::Photo),
            item("b.gif", AttachmentKind::Animation),
            item("c.png", AttachmentKind::Photo),
        ];
        let batches = batches(&items);
        let mut covered: Vec<usize> = batches.iter().flat_map(|b| b.indexes.clone()).collect();
        covered.sort_unstable();
        assert_eq!(covered, vec![0, 1, 2], "每个附件都必须落在某个批次里");
        assert_eq!(batches[0].indexes, vec![0]);
        assert_eq!(batches[1].indexes, vec![1], "动图单独成批");
        assert_eq!(batches[2].indexes, vec![2]);
    }

    /// WEBP 文档必须单独发送：相册里服务端会忽略 force_file，整册会失败。
    #[test]
    fn webp_document_never_joins_an_album() {
        let items = vec![
            item("a.pdf", AttachmentKind::Document),
            item("b.webp", AttachmentKind::Document),
            item("c.pdf", AttachmentKind::Document),
        ];
        let out = batches(&items);
        let covered: Vec<usize> = out.iter().flat_map(|b| b.indexes.clone()).collect();
        assert_eq!(covered, vec![0, 1, 2], "三个附件都要发出去");
        assert_eq!(out.len(), 3, "WEBP 文档必须自己一条: {out:?}");
        assert!(out.iter().all(|batch| batch.indexes.len() == 1));
    }

    #[test]
    fn duplicate_paths_are_ignored() {
        let mut items = Vec::new();
        assert!(push_unique(
            &mut items,
            item("a.png", AttachmentKind::Photo)
        ));
        assert!(!push_unique(
            &mut items,
            item("a.png", AttachmentKind::Photo)
        ));
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn force_document_skips_image_detection() {
        let outcome = classify(Path::new("missing.png"), true, false, true);
        match outcome {
            ClassifyOutcome::Ok(item) => assert_eq!(item.kind, AttachmentKind::Document),
            ClassifyOutcome::Rejected(reason) => panic!("不应被拒绝: {reason:?}"),
        }
    }

    #[test]
    fn animation_never_joins_album() {
        let items = vec![
            item("a.gif", AttachmentKind::Animation),
            item("b.png", AttachmentKind::Photo),
        ];
        assert!(!in_album(&items[..1]));
        assert!(in_album(&items));
    }
}
