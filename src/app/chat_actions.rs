//! P0 核心聊天动作：输入组合、消息选择、删除/编辑/置顶/转发/举报/翻译。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use super::*;
use crate::store::attachment::{AttachmentItem, AttachmentKind, CoverThumbnail};
use crate::store::message::{MessageContent, TextContent};
use crate::store::models::{ChatKind, MessageView};
use crate::tdlib::api::td_api as td;
use crate::ui::overlays::p0::{
    DeleteAdmin, DeleteCommunity, DeleteDraft, DeleteRequest, DeleteSender, DeleteSenderKey,
    ForwardOptions,
};
use crate::ui::pages::message::schedule_dialog::ScheduleRequest;

#[derive(Default)]
pub(crate) struct ChatActions {
    pub composer: ComposerState,
    /// 按会话 / 话题缓存的草稿与防抖同步状态。
    pub(super) draft_sync: super::draft_sync::DraftSync,
    /// 草稿附件（选择器 / 托盘 / 发送批次共用，见 `app/chat_attachments.rs`）。
    ///
    /// 挂在这里而不是 App 顶层：账户投影按字段 `mem::take` 整个 ChatActions，
    /// 切账户时自动保存 / 恢复 / 重置。
    pub composer_attachments: super::chat_attachments::ComposerAttachments,
    pub selection: HashSet<i64>,
    pub search: SearchState,
    pub new_chat: NewChatState,
    pub translated: HashMap<(i64, i64), String>,
    /// 每条译文由哪个提供方生成：决定右键菜单 / 译文块是否提供「使用 AI 校准」。
    pub translated_by: HashMap<(i64, i64), crate::translate::Provider>,
    /// 全部翻译自动产生的译文（关闭时只清这一批，保留手动翻译）。
    pub translated_auto: HashSet<(i64, i64)>,
    pub scheduled: HashMap<i64, Vec<MessageView>>,
    /// 可用的发送身份（getChatAvailableMessageSenders 的缓存，按会话）。
    ///
    /// 只缓存成功结果：请求失败时删除条目，下次打开会话 / 每帧检查会重试。
    pub senders: HashMap<i64, Vec<SenderOption>>,
    /// 已经排过 getChatAvailableMessageSenders 的会话（避免每帧重复发请求）。
    pub senders_requested: HashSet<i64>,
}

impl ChatActions {
    /// 统一写入译文与来源提供方（所有翻译落库点都走这里）。
    pub(crate) fn set_translation(
        &mut self,
        chat_id: i64,
        message_id: i64,
        text: String,
        provider: crate::translate::Provider,
    ) {
        self.translated.insert((chat_id, message_id), text);
        self.translated_by.insert((chat_id, message_id), provider);
    }

    /// 统一移除译文与来源提供方。
    pub(crate) fn remove_translation(&mut self, chat_id: i64, message_id: i64) {
        self.translated.remove(&(chat_id, message_id));
        self.translated_by.remove(&(chat_id, message_id));
    }

    /// 这条消息当前译文的来源提供方；None = 没有译文 / 来源未知。
    pub(crate) fn translation_provider(
        &self,
        chat_id: i64,
        message_id: i64,
    ) -> Option<crate::translate::Provider> {
        self.translated_by.get(&(chat_id, message_id)).copied()
    }
}

/// 一个可选的发送身份（TDLib chatMessageSender 的投影）。
///
/// needs_premium = 该身份要 Telegram Premium 才能用：选择器里画锁、点击只 toast
/// 提示订阅，不调用 setChatMessageSender（否则服务端会拒绝，界面还会显示成已选中）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SenderOption {
    pub sender: crate::store::models::MessageSenderId,
    pub needs_premium: bool,
}

/// 解析翻译请求的 @extra：`p0_translate:{chat_id}:{message_id}[:{target}]`。
pub(crate) fn parse_translate_extra(extra: &str) -> Option<(i64, i64)> {
    let mut parts = extra.strip_prefix("p0_translate:")?.split(':');
    let chat_id = parts.next()?.parse::<i64>().ok()?;
    let message_id = parts.next()?.parse::<i64>().ok()?;
    Some((chat_id, message_id))
}

/// 一条消息自身可翻译的正文：文本正文 / 媒体 caption / 文件（文档·音频）caption / 富文本纯文本。
///
/// 不能用 `content.plain_text()` 一把抓：它给 `File` 返回的是**文件名**、给贴纸 / 投票 / 位置
/// 返回空，而翻译只该翻「正文 / caption」（TDLib `translateMessageText` 的语义也是 text or caption）。
pub(crate) fn message_translatable_text(message: &MessageView) -> String {
    match &message.content {
        MessageContent::Text(text) => text.text.trim().to_string(),
        MessageContent::Media(media) => media.caption.trim().to_string(),
        MessageContent::File(file) => file.caption.trim().to_string(),
        MessageContent::Rich(rich) => rich.plain_text().trim().to_string(),
        _ => String::new(),
    }
}

/// 取一条消息用于翻译的文本。
///
/// 相册（`album_id != 0`）里 caption 只挂在其中一条消息上（本仓库取组内最后一条非空
/// caption 渲染），右键组内任意一张都要能翻到整组的 caption。
pub(crate) fn message_text_for_translation(messages: &[MessageView], message_id: i64) -> String {
    let Some(message) = messages.iter().find(|message| message.id == message_id) else {
        return String::new();
    };
    let own = message_translatable_text(message);
    if !own.trim().is_empty() {
        return own;
    }
    if message.album_id != 0 {
        return messages
            .iter()
            .filter(|sibling| sibling.album_id == message.album_id)
            .map(message_translatable_text)
            .find(|text| !text.trim().is_empty())
            .unwrap_or_default();
    }
    String::new()
}

#[derive(Clone, Default)]
pub(crate) struct ComposerState {
    /// 曲别针菜单是否展开（UI 只读投影；翻转只在 App 处理 `attach_clicked`）。
    pub attach_menu_open: bool,
    pub reply_to: Option<i64>,
    /// 手选片段引用（TDLib `inputTextQuote`）；普通回复为 None。
    pub reply_quote: Option<ComposerQuote>,
    /// 回复到投票选项：TDLib `poll_option_id` + 输入条预览文案。
    pub reply_poll_option: Option<ComposerPollOption>,
    pub editing: Option<i64>,
    /// 编辑目标：正文走 `editMessageText`，媒体 / 文件说明走 `editMessageCaption`。
    pub editing_target: Option<crate::store::message::EditTarget>,
    /// 进入编辑前的输入区快照：取消编辑 / 提交成功后按它恢复。
    ///
    pub editing_backup: Option<ComposerBackup>,
    /// 被编辑消息的原始正文 / 说明与实体：提交时按文本差异平移，把草稿格式表达不了
    /// 的实体（链接 / 自定义 emoji）原样带回给 TDLib。
    pub editing_seed: Option<ComposerEditSeed>,
    pub scheduling_state: Option<Value>,
    pub disable_notification: bool,
}

/// 进入编辑前的输入区快照（取消编辑 / 提交成功后恢复）。
#[derive(Clone, Default)]
pub(crate) struct ComposerBackup {
    pub draft: String,
    pub emoji: Vec<super::emoji::DraftEmojiEntity>,
    pub formats: Vec<crate::store::draft_format::DraftFormat>,
}

/// 被编辑消息的原始正文 / 说明与实体（TDLib UTF-16 offset）。
#[derive(Clone, Default)]
pub(crate) struct ComposerEditSeed {
    pub text: String,
    pub entities: Vec<crate::store::message::TextEntity>,
}

/// 手选引用的正文与原文位置（UTF-16 code unit）。
#[derive(Clone, Default)]
pub(crate) struct ComposerQuote {
    pub text: String,
    pub position: i32,
}

#[derive(Clone, Default)]
pub(crate) struct ComposerPollOption {
    pub id: String,
    pub text: String,
}

/// TDLib 实体类型名 → 草稿格式（只有基础格式能进 `DraftFormatState`）。
fn draft_format_kind(td_kind: &str) -> Option<crate::store::draft_format::FormatKind> {
    use crate::store::draft_format::FormatKind;
    match td_kind {
        "textEntityTypeBold" => Some(FormatKind::Bold),
        "textEntityTypeItalic" => Some(FormatKind::Italic),
        "textEntityTypeUnderline" => Some(FormatKind::Underline),
        "textEntityTypeStrikethrough" => Some(FormatKind::Strike),
        "textEntityTypeSpoiler" => Some(FormatKind::Spoiler),
        // 多行等宽（Pre / PreCode）在草稿里同样按 Mono 处理（entities_json 自己按换行分化）。
        "textEntityTypeCode" | "textEntityTypePre" | "textEntityTypePreCode" => {
            Some(FormatKind::Code)
        }
        "textEntityTypeBlockQuote" | "textEntityTypeExpandableBlockQuote" => {
            Some(FormatKind::Quote)
        }
        "textEntityTypeDateTime" => Some(FormatKind::Date),
        _ => None,
    }
}

/// 把消息实体里的基础格式预填进草稿格式状态。
///
/// 只在进入编辑时调用一次：之后打字由 `DraftFormatState::reconcile` 平移，提交时由
/// `entities_json` 重建实体，因此编辑带粗体 / 链接的消息不会一改就丢格式。
fn seed_draft_formats(
    formats: &mut crate::store::draft_format::DraftFormatState,
    text: &str,
    entities: &[crate::store::message::TextEntity],
) {
    for entity in entities {
        let Some(kind) = draft_format_kind(&entity.kind) else {
            continue;
        };
        let (Some(start), Some(end)) = (
            crate::store::message::utf16_offset_to_byte(text, entity.offset),
            crate::store::message::utf16_offset_to_byte(
                text,
                entity.offset.saturating_add(entity.length),
            ),
        ) else {
            continue;
        };
        if start < end {
            if kind == crate::store::draft_format::FormatKind::Date {
                formats.insert_date(text, start..end, entity.unix_time, entity.date_formatting);
            } else {
                formats.toggle(text, start..end, kind);
            }
        }
    }
}

/// 按快照恢复草稿格式：先清空再逐条套回（日期走 `insert_date`，其它走 `toggle`）。
fn restore_draft_formats(
    formats: &mut crate::store::draft_format::DraftFormatState,
    text: &str,
    saved: &[crate::store::draft_format::DraftFormat],
) {
    use crate::store::draft_format::FormatKind;
    formats.clear();
    for format in saved {
        if format.kind == FormatKind::Date {
            formats.insert_date(
                text,
                format.start..format.end,
                format.unix_time,
                format.formatting,
            );
        } else {
            formats.toggle(text, format.start..format.end, format.kind);
        }
    }
}

/// store 层实体 → TDLib `formattedText.entities` 的 JSON 形状（交给 `text_entities` 消费）。
///
/// 只保留 `text_entities` 认识的类型：基础格式 / 日期与 custom emoji 已由草稿模型重建，
/// 这里只带回链接、提及等无法在草稿里编辑的实体。
fn store_entity_json(entity: &crate::store::message::TextEntity) -> Option<Value> {
    use serde_json::json;
    if entity.length <= 0 || entity.offset < 0 {
        return None;
    }
    let ty = match entity.kind.as_str() {
        "textEntityTypeBold"
        | "textEntityTypeItalic"
        | "textEntityTypeUnderline"
        | "textEntityTypeStrikethrough"
        | "textEntityTypeSpoiler"
        | "textEntityTypeCode"
        | "textEntityTypePre"
        | "textEntityTypeBlockQuote"
        | "textEntityTypeExpandableBlockQuote"
        | "textEntityTypeUrl"
        | "textEntityTypeEmailAddress"
        | "textEntityTypePhoneNumber"
        | "textEntityTypeMention"
        | "textEntityTypeHashtag"
        | "textEntityTypeCashtag"
        | "textEntityTypeBotCommand"
        | "textEntityTypeBankCardNumber"
        | "textEntityTypeTonAddress" => json!({ "@type": entity.kind }),
        "textEntityTypeTextUrl" if !entity.url.is_empty() => json!({
            "@type": "textEntityTypeTextUrl",
            "url": entity.url,
        }),
        "textEntityTypeCustomEmoji" => match entity.custom_emoji_id {
            Some(id) if id > 0 => json!({
                "@type": "textEntityTypeCustomEmoji",
                "custom_emoji_id": id,
            }),
            _ => return None,
        },
        _ => return None,
    };
    Some(json!({
        "@type": "textEntity",
        "offset": entity.offset,
        "length": entity.length,
        "type": ty,
    }))
}
#[derive(Clone, Default)]
pub(crate) struct SearchState {
    pub query: String,
    pub results: Vec<MessageView>,
    pub chat_id: Option<i64>,
    pub pending: bool,
    pub generation: u64,
    /// 最近一次消息搜索带上的发送者筛选（用于校验迟到回包）。
    pub sender: Option<crate::store::models::MessageSenderId>,
    /// 成员候选请求代号：输入变化 / 退出成员选择时递增，旧回包按它丢弃。
    pub members_generation: u64,
    /// 最近一次成员候选回包的发送者列表（用户信息回包后按它重建行）。
    pub member_ids: Vec<crate::store::models::MessageSenderId>,
    /// 「跳转到日期」请求代号。
    pub jump_generation: u64,
}

#[derive(Clone, Default)]
pub(crate) struct NewChatState {
    pub photo: Option<PathBuf>,
    pub description: String,
    pub pending_photo: Option<(Option<PathBuf>, String)>,
}

pub(super) fn formatted(text: &str, entities: Vec<td::TextEntity>) -> td::FormattedText {
    td::FormattedText::formattedText {
        text: text.to_owned(),
        entities,
    }
}

/// 草稿里的实体是 UI 侧生成的 TDLib JSON 形状，手工转成声明层实体（解析失败/未知类型丢弃）。
fn text_entities(values: Vec<Value>) -> Vec<td::TextEntity> {
    values
        .into_iter()
        .filter_map(|value| {
            let offset = value.get("offset").and_then(Value::as_i64)? as i32;
            let length = value.get("length").and_then(Value::as_i64)? as i32;
            let ty = value.get("type")?;
            let kind = ty.get("@type").and_then(Value::as_str)?;
            let r#type = match kind {
                "textEntityTypeBold" => td::TextEntityType::textEntityTypeBold,
                "textEntityTypeItalic" => td::TextEntityType::textEntityTypeItalic,
                "textEntityTypeUnderline" => td::TextEntityType::textEntityTypeUnderline,
                "textEntityTypeStrikethrough" => td::TextEntityType::textEntityTypeStrikethrough,
                "textEntityTypeSpoiler" => td::TextEntityType::textEntityTypeSpoiler,
                "textEntityTypeCode" => td::TextEntityType::textEntityTypeCode,
                "textEntityTypePre" => td::TextEntityType::textEntityTypePre,
                "textEntityTypeBlockQuote" => td::TextEntityType::textEntityTypeBlockQuote,
                "textEntityTypeExpandableBlockQuote" => {
                    td::TextEntityType::textEntityTypeExpandableBlockQuote
                }
                "textEntityTypeUrl" => td::TextEntityType::textEntityTypeUrl,
                "textEntityTypeEmailAddress" => td::TextEntityType::textEntityTypeEmailAddress,
                "textEntityTypePhoneNumber" => td::TextEntityType::textEntityTypePhoneNumber,
                "textEntityTypeMention" => td::TextEntityType::textEntityTypeMention,
                "textEntityTypeHashtag" => td::TextEntityType::textEntityTypeHashtag,
                "textEntityTypeCashtag" => td::TextEntityType::textEntityTypeCashtag,
                "textEntityTypeBotCommand" => td::TextEntityType::textEntityTypeBotCommand,
                "textEntityTypeBankCardNumber" => td::TextEntityType::textEntityTypeBankCardNumber,
                "textEntityTypeTonAddress" => td::TextEntityType::textEntityTypeTonAddress,
                "textEntityTypeTextUrl" => td::TextEntityType::textEntityTypeTextUrl {
                    url: ty
                        .get("url")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                },
                "textEntityTypePreCode" => td::TextEntityType::textEntityTypePreCode {
                    language: ty
                        .get("language")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                },
                "textEntityTypeCustomEmoji" => td::TextEntityType::textEntityTypeCustomEmoji {
                    custom_emoji_id: ty
                        .get("custom_emoji_id")
                        .and_then(crate::store::models::int_of)?,
                },
                "textEntityTypeDateTime" => td::TextEntityType::textEntityTypeDateTime {
                    unix_time: ty
                        .get("unix_time")
                        .and_then(crate::store::models::int_of)
                        .unwrap_or(0) as i32,
                    formatting_type: date_time_formatting(ty.get("formatting_type")),
                },
                _ => return None,
            };
            Some(td::TextEntity::textEntity {
                offset,
                length,
                r#type,
            })
        })
        .collect()
}

fn date_time_formatting(value: Option<&Value>) -> Option<td::DateTimeFormattingType> {
    let value = value?;
    match value.get("@type").and_then(Value::as_str)? {
        "dateTimeFormattingTypeRelative" => {
            Some(td::DateTimeFormattingType::dateTimeFormattingTypeRelative)
        }
        "dateTimeFormattingTypeAbsolute" => {
            Some(td::DateTimeFormattingType::dateTimeFormattingTypeAbsolute {
                time_precision: date_time_part(value.get("time_precision")),
                date_precision: date_time_part(value.get("date_precision")),
                show_day_of_week: value
                    .get("show_day_of_week")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        }
        _ => None,
    }
}

fn date_time_part(value: Option<&Value>) -> td::DateTimePartPrecision {
    match value
        .and_then(|part| part.get("@type"))
        .and_then(Value::as_str)
    {
        Some("dateTimePartPrecisionLong") => td::DateTimePartPrecision::dateTimePartPrecisionLong,
        Some("dateTimePartPrecisionShort") => td::DateTimePartPrecision::dateTimePartPrecisionShort,
        _ => td::DateTimePartPrecision::dateTimePartPrecisionNone,
    }
}

pub(super) fn local_file(path: &Path) -> td::InputFile {
    td::InputFile::inputFileLocal {
        path: path.to_string_lossy().into_owned(),
    }
}

/// 文档 / 音频的自定义封面缩略图 → TDLib `InputThumbnail`。
///
/// TDLib 要求缩略图是本地 JPEG（≤320px、<200KB）；文件由
/// `store::attachment::cover_thumbnail` 在用户选封面时生成。
fn input_thumbnail(thumb: &CoverThumbnail) -> td::InputThumbnail {
    td::InputThumbnail::inputThumbnail {
        thumbnail: local_file(&thumb.path),
        width: thumb.width,
        height: thumb.height,
    }
}

/// 一个附件 → TDLib 输入内容（按 `AttachmentItem::kind` 选构造器）。
///
/// 宽高 / 时长取分类时探测到的值（0 = 交给 TDLib 服务端探测）；
/// `has_spoiler` 只对图片 / 视频生效。
///
/// `force_document`：相册里「文件组」的音乐要按文档发（TDLib 只允许同类型入册）。
fn attachment_content(
    item: &AttachmentItem,
    caption: td::FormattedText,
    force_document: bool,
) -> td::InputMessageContent {
    let file = local_file(&item.path);
    let spoiler = item.spoiler && item.kind.can_spoil();
    let kind = if force_document {
        AttachmentKind::Document
    } else {
        item.kind
    };
    match kind {
        AttachmentKind::Photo => td::InputMessageContent::inputMessagePhoto {
            photo: td::InputPhoto::inputPhoto {
                photo: file,
                thumbnail: None,
                video: None,
                added_sticker_file_ids: Vec::new(),
                width: item.width,
                height: item.height,
            },
            caption: Some(caption),
            show_caption_above_media: false,
            self_destruct_type: None,
            has_spoiler: spoiler,
        },
        AttachmentKind::Video => td::InputMessageContent::inputMessageVideo {
            video: td::InputVideo::inputVideo {
                video: file,
                thumbnail: None,
                // 自定义封面（托盘「添加封面」）走 inputFileLocal，TDLib 自己转缩略图。
                cover: item.cover.as_deref().map(local_file),
                start_timestamp: 0,
                added_sticker_file_ids: Vec::new(),
                duration: item.duration,
                width: item.width,
                height: item.height,
                supports_streaming: false,
            },
            caption: Some(caption),
            show_caption_above_media: false,
            self_destruct_type: None,
            has_spoiler: spoiler,
        },
        AttachmentKind::Animation => td::InputMessageContent::inputMessageAnimation {
            animation: td::InputAnimation::inputAnimation {
                animation: file,
                thumbnail: None,
                added_sticker_file_ids: Vec::new(),
                duration: item.duration,
                width: item.width,
                height: item.height,
            },
            caption: Some(caption),
            show_caption_above_media: false,
            // 动图不支持剧透（只有图片 / 视频能遮）。
            has_spoiler: false,
        },
        AttachmentKind::Audio => td::InputMessageContent::inputMessageAudio {
            audio: td::InputAudio::inputAudio {
                audio: file,
                // 音频只收 InputThumbnail（本地生成的 JPEG），见 cover_thumbnail。
                album_cover_thumbnail: item.cover_thumbnail.as_ref().map(input_thumbnail),
                duration: item.duration,
                title: String::new(),
                performer: String::new(),
            },
            caption: Some(caption),
        },
        AttachmentKind::Document => td::InputMessageContent::inputMessageDocument {
            document: td::InputDocument::inputDocument {
                document: file,
                // 文档只收 InputThumbnail（本地生成的 JPEG），见 cover_thumbnail。
                // 相册里改成文档发送的音乐也走这里，自定义封面同样带上。
                thumbnail: item.cover_thumbnail.as_ref().map(input_thumbnail),
                disable_content_type_detection: false,
            },
            caption: Some(caption),
        },
    }
}

/// 发送请求 key 的进程内单调序号。
///
/// `RequestQueue::push` 按 key 去重：key 相同且仍在队列 / 飞行中时直接返回 `false`。
/// 会被当成重复请求**静默丢弃**，而发送方照样清空了草稿与附件——消息彻底丢失。
/// 单调序号保证每个发送动作的 key 唯一；进程重启后从 0 重来也没关系，那时队列是空的。
static SEND_SEQ: AtomicU64 = AtomicU64::new(0);

fn next_send_seq() -> u64 {
    SEND_SEQ.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

fn send_queue_key(chat_id: i64) -> String {
    format!("p0_send:{chat_id}:{}", next_send_seq())
}

fn send_album_queue_key(chat_id: i64, chunk_key: &str) -> String {
    format!("p0_send_album:{chat_id}:{}:{chunk_key}", next_send_seq())
}

/// 入队失败的统一处理（AGENTS.md V3：不许静默）。
///
/// `push` 返回 `false` 只说明「没进队列」（同 key 在飞 / 队列满），消息一定没发出去，
/// 所以必须 toast + 日志；调用方据此保留草稿与附件，不要清空。
fn report_queue_rejected(key: &str) {
    eprintln!("[send] 请求未能入队（key={key}）：队列已满或同一请求仍在飞行中");
    crate::ui::components::toast::error("消息发送失败：请求排队已满或重复，请稍后重试");
}

/// 一次发送动作：单条 `sendMessage` 或一次 `sendMessageAlbum`（>1 条）。
struct SendChunk {
    /// 批次序号（拼进 `p0_send_album:<chat>:<seq>:<key>` 的 @extra）。
    key: String,
    /// true = 走 `sendMessageAlbum`。
    album: bool,
    contents: Vec<td::InputMessageContent>,
}

/// 本次发送应走普通消息还是 ephemeral 消息。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EphemeralSendTarget {
    None,
    Bot(i64),
    /// 目标是 ephemeral 消息，但当前数据里解析不出接收机器人，不能冒险按普通消息发出去。
    UnknownBot,
}

/// 附件列表 + 草稿正文 → 发送批次（纯函数，单测直接断言分批规则）。
///
/// 分批由 `store::attachment::batches` 给出（图片 + 视频同组、音频 / 文档各自成组、
/// 动图单独、每组最多 10 条）；这里只负责把描述 / 正文挂到正确的条目上。
///
/// 覆盖兜底（防御性冗余）：发送路径绝不能丢文件，所以对 `batches` 没覆盖到的下标补一条
/// 单条批次（顺序排在后面）。`store::attachment::batches` 的「动图夹在两张图片之间被跳过」
fn build_send_plan(
    items: &[AttachmentItem],
    text: &str,
    entities: &[td::TextEntity],
) -> Vec<SendChunk> {
    let draft_caption = trim_draft_caption(text, entities);
    let mut indexes: Vec<Vec<usize>> = crate::store::attachment::batches(items)
        .into_iter()
        .map(|batch| batch.indexes)
        .collect();
    let mut covered = vec![false; items.len()];
    for batch in &indexes {
        for index in batch {
            if let Some(slot) = covered.get_mut(*index) {
                *slot = true;
            }
        }
    }
    for (index, seen) in covered.iter().enumerate() {
        if !seen {
            indexes.push(vec![index]);
        }
    }
    let empty_caption = DraftCaption::default();
    indexes
        .iter()
        .enumerate()
        .map(|(order, batch)| {
            build_chunk(
                items,
                batch,
                if order == 0 {
                    &draft_caption
                } else {
                    &empty_caption
                },
                order,
            )
        })
        .collect()
}

#[derive(Clone, Default)]
struct DraftCaption {
    text: String,
    entities: Vec<td::TextEntity>,
}

/// 草稿说明去掉首尾空白，并把 entities 的 UTF-16 offset 同步裁到 trim 后的文本。
fn trim_draft_caption(text: &str, entities: &[td::TextEntity]) -> DraftCaption {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return DraftCaption::default();
    }
    let start = text.len() - text.trim_start().len();
    let end = text.trim_end().len();
    let mut shifted = Vec::new();
    for entity in entities {
        let td::TextEntity::textEntity {
            offset,
            length,
            r#type,
        } = entity;
        let Some(old_start) = crate::store::message::utf16_offset_to_byte(text, *offset) else {
            continue;
        };
        let Some(old_end) =
            crate::store::message::utf16_offset_to_byte(text, offset.saturating_add(*length))
        else {
            continue;
        };
        let new_start = old_start.max(start);
        let new_end = old_end.min(end);
        if new_start >= new_end {
            continue;
        }
        shifted.push(td::TextEntity::textEntity {
            offset: crate::store::draft_format::utf16_len(&text[start..new_start]),
            length: crate::store::draft_format::utf16_len(&text[new_start..new_end]),
            r#type: r#type.clone(),
        });
    }
    DraftCaption {
        text: trimmed.to_string(),
        entities: shifted,
    }
}

/// 附件自己的描述 + 草稿正文（含实体）→ 最终 caption。
fn join_formatted_caption(own: &str, draft: &DraftCaption) -> DraftCaption {
    let own = own.trim();
    match (own.is_empty(), draft.text.is_empty()) {
        (true, false) => draft.clone(),
        (false, true) => DraftCaption {
            text: own.to_string(),
            entities: Vec::new(),
        },
        (true, true) => DraftCaption::default(),
        (false, false) => {
            let shift = crate::store::draft_format::utf16_len(own).saturating_add(1);
            let entities = draft
                .entities
                .iter()
                .map(|entity| match entity {
                    td::TextEntity::textEntity {
                        offset,
                        length,
                        r#type,
                    } => td::TextEntity::textEntity {
                        offset: offset.saturating_add(shift),
                        length: *length,
                        r#type: r#type.clone(),
                    },
                })
                .collect();
            DraftCaption {
                text: format!("{own}\n{}", draft.text),
                entities,
            }
        }
    }
}

/// 一批附件 → 一个发送动作。
///
/// 描述规则：本批正文挂到**第一条有描述的附件**上；
/// 都没有描述时挂到第一条。其余附件只带自己的描述。
fn build_chunk(
    items: &[AttachmentItem],
    batch: &[usize],
    draft: &DraftCaption,
    order: usize,
) -> SendChunk {
    let caption_index = batch
        .iter()
        .copied()
        .find(|index| !items[*index].caption.trim().is_empty())
        .or_else(|| batch.first().copied());
    let album = batch.len() > 1;
    let mut contents = Vec::with_capacity(batch.len());
    for index in batch {
        let own = items[*index].caption.trim();
        let caption = if Some(*index) == caption_index {
            join_formatted_caption(own, draft)
        } else {
            DraftCaption {
                text: own.to_string(),
                entities: Vec::new(),
            }
        };
        let item = &items[*index];
        // 相册「文件组」里的音乐改按文档发。
        // 单条音乐仍是 inputMessageAudio，保留音乐展示。
        // 判定是**批次级**的：TDLib 相册要求同批同类型，只有本批同时含文档时才改写身份。
        // 用户选 2 首歌收到 2 个文件。
        let send_as_document = album
            && item.kind.needs_document_in_album()
            && crate::store::attachment::album_must_send_as_document(items, batch);
        contents.push(attachment_content(
            item,
            formatted(&caption.text, caption.entities),
            send_as_document,
        ));
    }
    SendChunk {
        key: order.to_string(),
        album,
        contents,
    }
}

/// UI 里存的 scheduling_state 仍是 TDLib JSON，还原成出站声明层类型（不做 typed 反序列化）。
fn scheduling_state(value: &Option<Value>) -> Option<td::MessageSchedulingState> {
    value
        .as_ref()
        .and_then(super::chat_actions_ext::scheduling_state_from_json)
}

pub(super) fn send_options(state: &ComposerState) -> td::MessageSendOptions {
    td::MessageSendOptions::messageSendOptions {
        suggested_post_info: None,
        disable_notification: state.disable_notification,
        from_background: false,
        protect_content: false,
        allow_paid_broadcast: false,
        paid_message_star_count: 0,
        update_order_of_installed_sticker_sets: false,
        scheduling_state: scheduling_state(&state.scheduling_state),
        effect_id: 0,
        sending_id: 0,
        only_preview: false,
    }
}

/// 分享弹窗的发送选项：静默 + 可选的定时状态（TDLib `messageSendOptions`）。
fn share_send_options(
    options: &ForwardOptions,
    schedule: Option<&ScheduleRequest>,
) -> td::MessageSendOptions {
    td::MessageSendOptions::messageSendOptions {
        suggested_post_info: None,
        disable_notification: options.silent,
        from_background: false,
        protect_content: false,
        allow_paid_broadcast: false,
        paid_message_star_count: 0,
        update_order_of_installed_sticker_sets: false,
        scheduling_state: schedule.map(|request| match request {
            ScheduleRequest::SendWhenOnline { .. } => {
                td::MessageSchedulingState::messageSchedulingStateSendWhenOnline
            }
            ScheduleRequest::SendAt { unix_time, .. } => {
                td::MessageSchedulingState::messageSchedulingStateSendAtDate {
                    send_date: i32::try_from(*unix_time).unwrap_or(0),
                    repeat_period: 0,
                }
            }
        }),
        effect_id: 0,
        sending_id: 0,
        only_preview: false,
    }
}

fn reply_to(state: &ComposerState) -> Option<td::InputMessageReplyTo> {
    let poll_option_id = state
        .reply_poll_option
        .as_ref()
        .map(|option| option.id.clone())
        .unwrap_or_default();
    let quote = state
        .reply_quote
        .as_ref()
        .map(|quote| td::InputTextQuote::inputTextQuote {
            text: td::FormattedText::formattedText {
                text: quote.text.clone(),
                entities: Vec::new(),
            },
            rich_texts: Vec::new(),
            position: quote.position,
        });
    state.reply_to.map(
        move |message_id| td::InputMessageReplyTo::inputMessageReplyToMessage {
            message_id,
            quote,
            checklist_task_id: 0,
            poll_option_id,
        },
    )
}

/// 一个回应 emoji 的动态动画状态。
#[derive(Debug, Clone, Default)]
pub(crate) struct ReactionAnimState {
    /// `getEmojiReaction` 已发出（避免重复请求）。
    pub requested: bool,
    /// 动画 TGS 的 TDLib 文件 id（0 = 还没解析出来）。
    pub file_id: i32,
    /// 已请求下载（避免每帧重复 request_download）。
    pub download_requested: bool,
}

/// 批量删除前 `getMessageProperties` 的聚合状态。
pub(crate) struct DeletePropertiesPending {
    pub chat_id: i64,
    pub generation: u64,
    pub ids: Vec<i64>,
    pub results: HashMap<i64, crate::store::permissions::MessageProps>,
}

/// 底栏转发前的 `getMessageProperties` 聚合状态。
///
/// 官方 `CanForwardSelectedMessages` 要求选中消息**全部**可转发；TDLib 的
/// `getMessageProperties` 一次只接一个 id，所以先逐条查、收齐后再决定是否打开
/// 转发弹窗。选中的消息在点击转发时即退出多选，与官方一致。
pub(crate) struct ForwardPropertiesPending {
    pub chat_id: i64,
    pub generation: u64,
    pub ids: Vec<i64>,
    pub results: HashMap<i64, crate::store::permissions::MessageProps>,
}

fn delete_td_sender(sender: DeleteSenderKey) -> td::MessageSender {
    if sender.is_chat {
        td::MessageSender::messageSenderChat { chat_id: sender.id }
    } else {
        td::MessageSender::messageSenderUser { user_id: sender.id }
    }
}

fn delete_sender_key_tag(sender: DeleteSenderKey) -> String {
    format!("{}:{}", if sender.is_chat { "c" } else { "u" }, sender.id)
}

impl App {
    /// 当前主消息区或评论线程里的投票消息；选项菜单与业务防御共用这一处查找。
    pub(super) fn current_poll(&self, message_id: i64) -> Option<&crate::store::message::PollMsg> {
        let message = self
            .messages
            .iter()
            .find(|message| message.id == message_id)
            .or_else(|| {
                self.thread.as_ref().and_then(|thread| {
                    (thread.root.id == message_id)
                        .then_some(&thread.root)
                        .or_else(|| {
                            thread
                                .comments
                                .iter()
                                .find(|message| message.id == message_id)
                        })
                })
            })?;
        match &message.content {
            crate::store::message::MessageContent::Poll(poll) => Some(poll),
            _ => None,
        }
    }

    pub(super) fn current_poll_mut(
        &mut self,
        message_id: i64,
    ) -> Option<&mut crate::store::message::PollMsg> {
        if let Some(message) = self
            .messages
            .iter_mut()
            .find(|message| message.id == message_id)
        {
            if let crate::store::message::MessageContent::Poll(poll) = &mut message.content {
                return Some(poll);
            }
            return None;
        }
        let thread = self.thread.as_mut()?;
        let message = if thread.root.id == message_id {
            &mut thread.root
        } else {
            thread
                .comments
                .iter_mut()
                .find(|message| message.id == message_id)?
        };
        match &mut message.content {
            crate::store::message::MessageContent::Poll(poll) => Some(poll),
            _ => None,
        }
    }

    /// 当前用户能否对消息添加回应（V1 单一判定函数的 App 侧入口）。
    ///
    /// 菜单在右键时用 `menu_rights_for` 组装完整快照；`open_reaction_picker`
    /// 用这个轻量版本做第二层防御（不构造 emoji 列表）。
    pub(crate) fn can_react_in_chat(&self, chat_id: Option<i64>) -> bool {
        use crate::store::permissions::SendRights;
        chat_id
            .and_then(|id| self.chat_by_id(id))
            .is_some_and(|chat| {
                SendRights {
                    chat,
                    membership: &self.membership,
                    self_user_id: self.self_user_id,
                    peer_is_bot: false,
                    premium: false,
                    premium_available: true,
                    editing: false,
                }
                .can_react()
            })
    }

    /// 请求某个回应 emoji 的动态动画（`getEmojiReaction` 的 select_animation）。
    ///
    /// 没有这个 emoji 的记录、且没请求过时才发；回包由 `on_p0_response` 的
    /// `reaction_anim:` 分支接住，再下载 TGS 文件并登记到 UI 线程缓存。
    pub(crate) fn ensure_reaction_anim(&mut self, emoji: &str) {
        if emoji.is_empty() {
            return;
        }
        let entry = self.reaction_anims.entry(emoji.to_string()).or_default();
        if entry.requested {
            return;
        }
        entry.requested = true;
        let extra = format!("reaction_anim:{emoji}");
        // High：胶囊就在用户眼前，动画晚到一帧就白闪一下静态字形。
        let _ = self.queue.push(
            extra.clone(),
            Priority::High,
            crate::tdlib::api::td_api::get_emoji_reaction(emoji.to_string()).with_extra(&extra),
        );
    }

    /// `getEmojiReaction` 回包：取 select / activate 动画的 TGS 文件并请求下载。
    pub(crate) fn on_reaction_anim(&mut self, extra: &str, update: &Value) {
        let emoji = extra.strip_prefix("reaction_anim:").unwrap_or_default();
        if emoji.is_empty() {
            return;
        }
        // 优先 select_animation（悬浮胶囊的动画），退回 activate / appear。
        let file_id = ["select_animation", "activate_animation", "appear_animation"]
            .iter()
            .find_map(|key| {
                update
                    .pointer(&format!("/{key}/sticker/id"))
                    .and_then(Value::as_i64)
            })
            .and_then(|id| i32::try_from(id).ok())
            .unwrap_or(0);
        if file_id == 0 {
            // TDLib 没有给这个 emoji 下发任何动画（旧 emoji / 接口失败）：记成「无动画」，
            // 胶囊回退静态字形，不能在界面上留一块永久骨架。
            crate::ui::components::emoji::note_reaction_anim_unavailable(emoji);
            return;
        }
        let Some(entry) = self.reaction_anims.get_mut(emoji) else {
            return;
        };
        entry.file_id = file_id;
        if !entry.download_requested {
            entry.download_requested = true;
            self.queue
                .request_download(file_id, Priority::Normal, self.clock);
        }
    }

    /// `updateFile` / `file` 里的反应动画文件：下载完成才把落盘路径交给 UI 缓存。
    pub(crate) fn note_reaction_anim_file(&mut self, file: &Value) {
        let Some(file_id) = file.get("id").and_then(Value::as_i64) else {
            return;
        };
        let Ok(file_id) = i32::try_from(file_id) else {
            return;
        };
        // 只关心已请求过的动画文件。
        let Some(emoji) = self
            .reaction_anims
            .iter()
            .find(|(_, state)| state.file_id == file_id)
            .map(|(emoji, _)| emoji.to_string())
        else {
            return;
        };
        let completed = file
            .pointer("/local/is_downloading_completed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !completed {
            return;
        }
        let Some(path) = file.pointer("/local/path").and_then(Value::as_str) else {
            return;
        };
        if path.is_empty() {
            return;
        }
        crate::ui::components::emoji::note_reaction_anim_cached(&emoji, path.into());
    }

    /// 会话允许的回应集（频道限定反应）；`None` = 不限制。
    pub(crate) fn chat_reactions_allowed(&self, chat_id: Option<i64>) -> Option<Vec<String>> {
        chat_id.and_then(|id| self.chat_by_id(id)).and_then(|chat| {
            match &chat.available_reactions {
                crate::store::permissions::ChatReactions::Some(list) => Some(list.clone()),
                _ => None,
            }
        })
    }

    /// 快捷回应栏内容：服务端可用集到达后才显示，按 top 优先，
    /// 不足时用 recent（为空则 popular）补齐；不先用本地默认值占位。
    pub(crate) fn quick_reaction_bar(
        available: Option<&crate::store::permissions::AvailableReactions>,
        fallback_recent: &[crate::data::emoji::EmojiRef],
        allowed: Option<&[String]>,
        mock: bool,
    ) -> (Vec<crate::data::emoji::EmojiRef>, bool) {
        let Some(available) = available else {
            if !mock {
                return (Vec::new(), false);
            }
            let mut values = fallback_recent.to_vec();
            for value in crate::data::emoji::DEFAULT_QUICK_REACTIONS {
                if values.len() >= 7 {
                    break;
                }
                let value = crate::data::emoji::EmojiRef::Unicode(value.to_string());
                if !values.contains(&value) {
                    values.push(value);
                }
            }
            values.truncate(7);
            return (values, true);
        };

        let sum = available.top.len() + available.recent.len() + available.popular.len();
        let expand = available.allow_custom || available.are_tags || sum > 7;
        let count = if expand { 7 } else { sum };
        let mut values: Vec<crate::data::emoji::EmojiRef> = available
            .top
            .iter()
            .take(count)
            .map(|option| option.value.clone())
            .collect();
        let additional = if available.recent.is_empty() {
            &available.popular
        } else {
            &available.recent
        };
        if values.len() < count {
            for option in additional {
                if values.contains(&option.value) {
                    continue;
                }
                values.push(option.value.clone());
                if values.len() == count {
                    break;
                }
            }
        }
        if let Some(allowed) = allowed {
            values.retain(|item| {
                item.as_unicode()
                    .is_some_and(|emoji| allowed.iter().any(|value| value == emoji))
            });
        }
        (values, expand)
    }

    /// 预取会话的可用回应（`getMessageAvailableReactions` 的回包给回应栏用）。
    ///
    /// 每个会话只问一次：回包写进 `message_reactions_available` 后不再重复请求。
    /// TDLib 的该接口需要具体 message_id（可用回应会随消息类型变化），
    /// 这里用当前右键的那条消息；不同消息的可用集合差异由服务端保证。
    pub(crate) fn prefetch_available_reactions(&mut self, chat_id: i64, message_id: i64) {
        if self.mock || self.message_reactions_requested.contains(&chat_id) {
            return;
        }
        self.message_reactions_requested.insert(chat_id);
        let extra = format!("menu_reactions:{chat_id}:{message_id}");
        let _ = self.queue.push(
            extra.clone(),
            Priority::Low,
            crate::tdlib::api::td_api::get_message_available_reactions(chat_id, message_id, 8)
                .with_extra(&extra),
        );
    }

    /// 右键时预取消息属性（TDLib getMessageProperties 是菜单权限的唯一来源）。
    pub(crate) fn prefetch_message_properties(&mut self, chat_id: i64, message_id: i64) {
        if self.mock || self.message_menu_props.contains_key(&(chat_id, message_id)) {
            return;
        }
        let extra = format!("menu_props:{}:{}", chat_id, message_id);
        let _ = self.queue.push(
            extra.clone(),
            Priority::High,
            crate::tdlib::api::td_api::get_message_properties(chat_id, message_id)
                .with_extra(&extra),
        );
    }
    pub(crate) fn p0_reset_for_chat(&mut self, chat_id: i64) {
        self.reset_message_detail();
        self.chat_actions.composer = ComposerState::default();
        self.composer_clear_attachments();
        // 切会话会清空草稿附件，所以 TD_COMPOSER_ATTACH 的调试导入必须放在清理**之后**（只导一次）。
        self.seed_debug_composer_attachments();
        self.chat_actions.selection.clear();
        self.forward_properties_pending = None;
        // 删除弹窗与待收回包绑定原会话：切会话后立即作废，避免在新会话里继续提交。
        self.delete_properties_pending = None;
        if matches!(
            self.p0_ui.dialog.as_ref(),
            Some(crate::ui::overlays::p0::P0Dialog::Delete(_))
        ) {
            self.p0_ui.close_dialog();
        }
        self.pending_poll_option_requests.clear();
        self.pending_poll_option_menu = None;
        self.chat_actions.search = SearchState {
            chat_id: Some(chat_id),
            ..SearchState::default()
        };
    }

    pub(crate) fn composer_start_reply(&mut self, message_id: i64) {
        // 回复与编辑互斥：正在编辑时先退出编辑（草稿恢复成进入编辑前的那一份），
        // 否则输入框里留着被编辑消息的正文，用户一按发送就变成新消息。
        self.composer_cancel_edit();
        self.chat_actions.composer.reply_to = Some(message_id);
        self.chat_actions.composer.reply_quote = None;
        self.chat_actions.composer.reply_poll_option = None;
    }

    /// 回复到单个投票选项：消息 id 与选项 id 都交给 TDLib 的 reply_to。
    pub(crate) fn composer_start_poll_option_reply(
        &mut self,
        message_id: i64,
        option_id: String,
        text: String,
    ) {
        let Some(chat_id) = self.selected_chat else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.no_chats_available_to_reply_to",
            ));
            return;
        };
        let Some(option) = self
            .current_poll(message_id)
            .and_then(|poll| poll.options.iter().find(|option| option.id == option_id))
        else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_poll_option_no_longer_exists",
            ));
            return;
        };
        let props = self
            .poll_option_props
            .get(&(chat_id, message_id, option.id.clone()))
            .copied()
            .unwrap_or_default();
        if !props.can_reply() {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.you_can_t_reply_to_this_poll_option",
            ));
            return;
        }
        let resolved_option_id = option.id.clone();
        let resolved_text = if text.trim().is_empty() {
            option.text.clone()
        } else {
            text
        };
        self.composer_cancel_edit();
        self.chat_actions.composer.reply_to = Some(message_id);
        self.chat_actions.composer.reply_quote = None;
        self.chat_actions.composer.reply_poll_option = Some(ComposerPollOption {
            id: resolved_option_id,
            text: resolved_text,
        });
    }

    /// 引用选中片段并进入回复（鼠标右键「引用」/ 触控工具条）。
    pub(crate) fn composer_start_quote_reply(
        &mut self,
        message_id: i64,
        text: String,
        position: i32,
    ) {
        if text.trim().is_empty() {
            return;
        }
        // 第二层防御（V1）：Saved / Secret 会话不允许引用，直达事件也拒绝。
        let kind = self
            .selected_chat
            .and_then(|chat_id| self.chat_by_id(chat_id))
            .map(|chat| chat.kind)
            .unwrap_or(ChatKind::Private);
        if matches!(kind, ChatKind::Saved | ChatKind::Secret) {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.you_can_t_quote_messages_in_this_chat",
            ));
            return;
        }
        self.composer_cancel_edit();
        self.chat_actions.composer.reply_to = Some(message_id);
        self.chat_actions.composer.reply_quote = Some(ComposerQuote { text, position });
        self.chat_actions.composer.reply_poll_option = None;
    }

    /// 右键「编辑」：预填正文 / 媒体说明并进入编辑态。
    ///
    /// 先把当前输入快照存进 `editing_backup`（取消 / 提交后恢复），再预填被编辑消息的正文或 caption。
    /// 第二层防御（V1）：直达动作前按菜单同一份判定再复核，不合法就 toast 拒绝。
    ///
    /// 进编辑后又把正文当新消息发出去。
    pub(crate) fn composer_start_edit(&mut self, message_id: i64) {
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        let kind = self
            .chat_by_id(chat_id)
            .map(|chat| chat.kind)
            .unwrap_or(crate::store::models::ChatKind::Private);
        let Some(index) = self.messages.iter().position(|m| m.id == message_id) else {
            eprintln!("[compose] 编辑失败：消息 {message_id} 不在当前列表");
            crate::ui::components::toast::error(crate::i18n::tr(
                "EditMessageError",
                "抱歉，这条消息不能编辑。",
            ));
            return;
        };
        // 右键时预取的 messageProperties 是权限唯一来源；属性已明确拒绝时不放行。
        let props = self
            .message_menu_props
            .get(&(chat_id, message_id))
            .copied()
            .unwrap_or_default();
        // 预填数据一次性取出：后面写 draft 要 &mut self，不整条 clone 消息（H11）。
        let (target, text, entities) = {
            let message = &self.messages[index];
            let reject = |reason: &str| {
                eprintln!("[compose] 编辑被拒（消息 {message_id}）：{reason}");
                crate::ui::components::toast::error(crate::i18n::tr(
                    "EditMessageError",
                    "抱歉，这条消息不能编辑。",
                ));
            };
            if !crate::store::permissions::chat_allows_message_edit(kind) {
                reject("收藏夹 / 加密聊天不开放编辑");
                return;
            }
            if !props.can_edit(message.outgoing) {
                reject("messageProperties.can_be_edited 未允许");
                return;
            }
            let Some(target) = message.content.edit_target() else {
                reject("内容类型没有编辑界面");
                return;
            };
            (
                target,
                message.content.edit_text().to_string(),
                message.content.edit_entities().to_vec(),
            )
        };
        // 1) 快照当前输入：取消编辑要恢复它（不能把原消息正文留在输入框里发出去）。
        //    已经在编辑另一条时沿用原快照：此刻草稿里是上一条消息的正文，不能当草稿存。
        if self.chat_actions.composer.editing.is_none() {
            // 编辑借用输入框前先落盘原草稿，取消 / 提交后按快照恢复。
            self.draft_flush_current();
            self.chat_actions.composer.editing_backup = Some(ComposerBackup {
                draft: std::mem::take(&mut self.draft),
                emoji: std::mem::take(&mut self.draft_emoji_entities),
                formats: self.draft_formats.formats().to_vec(),
            });
        }
        self.draft_formats.clear();
        // 2) 预填正文 / 说明，并把基础格式与 custom emoji 种回草稿模型。
        //    custom emoji 必须进入 `draft_emoji_entities` 才能显示、按完整簇选中/删除；
        //    其余无法在草稿表达的实体（链接等）继续留在 editing_seed 里平移。
        self.draft = text.clone();
        seed_draft_formats(&mut self.draft_formats, &self.draft, &entities);
        let draft_for_emoji = self.draft.clone();
        self.seed_draft_emoji_entities(&draft_for_emoji, &entities);
        self.chat_actions.composer.editing = Some(message_id);
        self.chat_actions.composer.editing_target = Some(target);
        self.chat_actions.composer.editing_seed = Some(ComposerEditSeed { text, entities });
        self.chat_actions.composer.reply_to = None;
        self.chat_actions.composer.reply_quote = None;
        self.chat_actions.composer.reply_poll_option = None;
        // 编辑期间不携带旧附件：新选的附件作为新媒体提交。
        self.composer_clear_attachments();
        eprintln!(
            "[compose] 进入编辑：消息 {message_id}（{}）",
            match target {
                crate::store::message::EditTarget::Text => "正文",
                crate::store::message::EditTarget::Caption { .. } => "媒体说明",
            }
        );
    }

    /// 取消编辑（Esc / 关闭横幅）：恢复进入编辑前的输入区快照。
    ///
    /// 绝不能把原消息正文留在输入框里（否则用户按发送会把它当成新消息发出去）。
    pub(crate) fn composer_cancel_edit(&mut self) {
        if self.chat_actions.composer.editing.is_none() {
            return;
        }
        self.chat_actions.composer.editing = None;
        self.chat_actions.composer.editing_target = None;
        self.chat_actions.composer.editing_seed = None;
        self.chat_actions.composer.reply_to = None;
        self.chat_actions.composer.reply_quote = None;
        self.chat_actions.composer.reply_poll_option = None;
        let backup = self.chat_actions.composer.editing_backup.take();
        eprintln!("[compose] 取消编辑，恢复进入编辑前的草稿");
        self.composer_restore_draft(backup);
    }

    /// 恢复进入编辑前的草稿 / 格式 / 自定义 emoji；没有快照时清空输入区。
    fn composer_restore_draft(&mut self, backup: Option<ComposerBackup>) {
        self.draft.clear();
        self.clear_draft_entities();
        let Some(backup) = backup else {
            return;
        };
        self.draft = backup.draft;
        self.draft_emoji_entities = backup.emoji;
        restore_draft_formats(&mut self.draft_formats, &self.draft, &backup.formats);
    }

    /// 编辑提交时的实体：草稿格式 / custom emoji（用户改过的）+ 原消息里草稿表达不了
    /// 的实体（链接等），后者按正文差异平移后原样带回。
    fn edit_entities_json(&self) -> Vec<Value> {
        let mut entities = self.draft_entities_json();
        if let Some(seed) = &self.chat_actions.composer.editing_seed {
            for entity in
                crate::store::message::shift_entities(&seed.entities, &seed.text, &self.draft)
            {
                // 基础格式与 custom emoji 已由草稿模型重建，不重复添加。
                if draft_format_kind(&entity.kind).is_some()
                    || entity.kind == "textEntityTypeCustomEmoji"
                {
                    continue;
                }
                let Some(json) = store_entity_json(&entity) else {
                    continue;
                };
                let duplicate = entities.iter().any(|existing| {
                    existing.get("offset") == json.get("offset")
                        && existing.get("length") == json.get("length")
                        && existing.pointer("/type") == json.pointer("/type")
                });
                if !duplicate {
                    entities.push(json);
                }
            }
            entities
                .sort_by_key(|entity| entity.get("offset").and_then(Value::as_i64).unwrap_or(0));
        }
        entities
    }

    pub(crate) fn composer_set_schedule(&mut self, scheduling_state: Option<Value>) {
        self.chat_actions.composer.scheduling_state = scheduling_state;
    }

    /// 删除弹窗是否显示「为所有成员删除 / 也为对方删除」开关。
    /// 只有私聊和基本群提供这个选择：TDLib 的 `deleteMessages` 在超级群、频道和
    /// 秘密聊天里把 `revoke` 恒当作 true，传 false 也不会变成只删自己；显示可关闭
    /// 的开关只会误导用户。普通 bot 按官方 Android 的规则同样不显示。
    /// 消息本身是否可全员删除，仍以 TDLib `messageProperties` 为准。
    fn delete_revoke_allowed(kind: ChatKind, is_basic_group: bool, all_can_revoke: bool) -> bool {
        all_can_revoke && (kind == ChatKind::Private || (kind == ChatKind::Group && is_basic_group))
    }

    /// 删除前先查 `getMessageProperties`。
    /// 属性决定弹窗里是否显示「也为对方删除」开关、可举报垃圾消息的消息，
    /// 以及哪些消息可以连带执行管理员附加动作。请求失败或超时也照常弹删除框，
    /// 只是不显示对应选项，不会卡住用户操作。
    pub(crate) fn request_delete_properties(&mut self, ids: Vec<i64>) {
        let mut ids = ids;
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        if self.mock {
            let kind = self.chat_by_id(chat_id).map(|chat| chat.kind);
            let can_revoke = matches!(kind, Some(crate::store::models::ChatKind::Private));
            let can_report = matches!(kind, Some(crate::store::models::ChatKind::Group));
            let mut props = HashMap::new();
            for &id in &ids {
                props.insert(
                    id,
                    crate::store::permissions::MessageProps {
                        can_be_deleted_only_for_self: Some(true),
                        can_be_deleted_for_all_users: Some(can_revoke || can_report),
                        can_report_supergroup_spam: Some(can_report),
                        ..Default::default()
                    },
                );
            }
            self.open_delete_dialog(chat_id, ids, &props);
            return;
        }
        let generation = self
            .delete_properties_pending
            .as_ref()
            .map(|pending| pending.generation.wrapping_add(1))
            .unwrap_or(1);
        // 逐条请求（TDLib getMessageProperties 只接受单个 message_id），带同一 generation 前缀。
        let mut results = HashMap::new();
        let mut queued = 0usize;
        for id in &ids {
            let extra = format!("delete_props:{chat_id}:{generation}:{id}");
            if self.queue.push(
                extra.clone(),
                Priority::High,
                td::get_message_properties(chat_id, *id).with_extra(&extra),
            ) {
                queued += 1;
            } else {
                // 入队失败的条目按属性未知处理，不能让整张弹窗永远等它。
                results.insert(*id, crate::store::permissions::MessageProps::default());
            }
        }
        if queued == 0 {
            // 队列满 / 全部入队失败：不能让删除操作卡死，按不可 revoke 直接弹窗。
            self.open_delete_dialog(chat_id, ids, &results);
            return;
        }
        self.delete_properties_pending = Some(DeletePropertiesPending {
            chat_id,
            generation,
            ids,
            results,
        });
    }

    /// 属性收齐后组装删除弹窗：普通删除 +（超级群管理员）按发送者的附加动作。
    fn open_delete_dialog(
        &mut self,
        chat_id: i64,
        ids: Vec<i64>,
        props: &HashMap<i64, crate::store::permissions::MessageProps>,
    ) {
        let Some((kind, is_basic_group, permissions)) = self
            .chat_by_id(chat_id)
            .map(|chat| (chat.kind, chat.basic_group_id.is_some(), chat.permissions))
        else {
            return;
        };
        let all_can_revoke = !ids.is_empty()
            && ids.iter().all(|id| {
                props
                    .get(id)
                    .and_then(|props| props.can_be_deleted_for_all_users)
                    .unwrap_or(false)
            });
        let can_revoke = Self::delete_revoke_allowed(kind, is_basic_group, all_can_revoke);
        let admin = self.delete_admin_options(chat_id, &ids, props);
        let permissions_draft = DeleteDraft::permissions_from_chat(&permissions);
        let draft = DeleteDraft::new(
            chat_id,
            ids,
            can_revoke,
            can_revoke,
            admin,
            permissions_draft,
        );
        let community_request = draft.admin.as_ref().and_then(|admin| {
            if admin.senders.len() == 1 {
                admin
                    .community
                    .as_ref()
                    .filter(|community| community.can_ban)
                    .map(|community| (community.community_id, admin.senders[0].key))
            } else {
                None
            }
        });
        self.p0_ui.open_delete(draft);
        if let Some((community_id, sender)) = community_request {
            self.request_delete_community_chats(community_id, sender);
        }
    }

    /// 超级群管理员删除他人消息时的附加动作快照（权限一律来自 TDLib，见 V1）。
    fn delete_admin_options(
        &mut self,
        chat_id: i64,
        ids: &[i64],
        props: &HashMap<i64, crate::store::permissions::MessageProps>,
    ) -> Option<DeleteAdmin> {
        let (kind, supergroup_id) = self
            .chat_by_id(chat_id)
            .map(|chat| (chat.kind, chat.supergroup_id))?;
        if kind != ChatKind::Group {
            return None;
        }
        let supergroup_id = supergroup_id?;
        if self.mock {
            #[cfg(feature = "demo")]
            {
                return self.demo_delete_admin_options(chat_id, ids, props);
            }
            #[cfg(not(feature = "demo"))]
            {
                return None;
            }
        }
        let info = self.membership.supergroup(supergroup_id)?;
        if info.is_channel || info.is_direct_messages_group {
            return None;
        }
        let status = info.status;
        if !status.is_admin() {
            return None;
        }
        let can_delete_messages = status.can_delete_messages();
        let can_restrict_members = status.can_restrict_members();
        let mut community = self.delete_community_option(chat_id, info.community_id);
        let senders = self.delete_senders_for_chat(chat_id, ids, props);
        if senders.is_empty() {
            return None;
        }
        let can_report_spam = senders
            .iter()
            .any(|sender| !sender.report_message_ids.is_empty());
        if !can_delete_messages && !can_restrict_members && !can_report_spam && community.is_none()
        {
            return None;
        }
        if senders.len() != 1 {
            // 社区封禁仅对单个发送者展示。
            community = None;
        }
        Some(DeleteAdmin {
            can_delete_messages,
            can_restrict_members,
            senders,
            community,
        })
    }

    /// 聚合选中消息里的其他发送者（排除自己与“以当前会话身份发送”的消息）。
    fn delete_senders_for_chat(
        &self,
        chat_id: i64,
        ids: &[i64],
        props: &HashMap<i64, crate::store::permissions::MessageProps>,
    ) -> Vec<DeleteSender> {
        // 按发送者聚合选中消息（排除自己与“以当前会话身份发送”的消息）。
        let mut order: Vec<DeleteSenderKey> = Vec::new();
        let mut by_key: HashMap<DeleteSenderKey, DeleteSender> = HashMap::new();
        for id in ids {
            let Some(message) = self.messages.iter().find(|message| message.id == *id) else {
                continue;
            };
            if message.outgoing || message.sender_id == 0 {
                continue;
            }
            if message.sender_chat && message.sender_id == chat_id {
                continue;
            }
            let key = if message.sender_chat {
                DeleteSenderKey::chat(message.sender_id)
            } else {
                DeleteSenderKey::user(message.sender_id)
            };
            let sender = by_key.entry(key).or_insert_with(|| {
                order.push(key);
                let (name, accent, photo) = self.delete_sender_display(message);
                DeleteSender {
                    key,
                    name,
                    accent,
                    photo,
                    message_ids: Vec::new(),
                    report_message_ids: Vec::new(),
                }
            });
            sender.message_ids.push(*id);
            if props
                .get(id)
                .is_some_and(|props| props.can_report_supergroup_spam())
            {
                sender.report_message_ids.push(*id);
            }
        }
        let senders: Vec<DeleteSender> = order
            .into_iter()
            .filter_map(|key| by_key.remove(&key))
            .collect();
        senders
    }

    /// 示例构建（仅 UI 截图）：给演示超级群提供一位有全套管理权限的管理员视角。
    #[cfg(feature = "demo")]
    fn demo_delete_admin_options(
        &self,
        chat_id: i64,
        ids: &[i64],
        props: &HashMap<i64, crate::store::permissions::MessageProps>,
    ) -> Option<DeleteAdmin> {
        let senders = self.delete_senders_for_chat(chat_id, ids, props);
        if senders.is_empty() {
            return None;
        }
        let community = (senders.len() == 1).then(|| DeleteCommunity {
            community_id: 7001,
            can_ban: true,
            owned_chat_ids: Some(Vec::new()),
            joined_chat_ids: Some(vec![2201, 2202, 2203]),
        });
        Some(DeleteAdmin {
            can_delete_messages: true,
            can_restrict_members: true,
            senders,
            community,
        })
    }

    fn delete_sender_display(
        &self,
        message: &MessageView,
    ) -> (String, u8, Option<crate::store::models::AvatarPhoto>) {
        let (mut name, accent, photo) = if message.sender_chat {
            if let Some(chat) = self.chat_by_id(message.sender_id) {
                (chat.title.clone(), chat.accent, chat.photo.clone())
            } else {
                (
                    message.sender.clone(),
                    message.sender_id.rem_euclid(8) as u8,
                    message.sender_photo.clone(),
                )
            }
        } else if let Some(user) = self.users.get(&message.sender_id) {
            (user.display(), user.accent, user.photo.clone())
        } else {
            (
                message.sender.clone(),
                message.sender_id.rem_euclid(8) as u8,
                message.sender_photo.clone(),
            )
        };
        if name.trim().is_empty() {
            name = crate::i18n::tr_owned("own.common.them");
        }
        (name, accent, photo)
    }

    fn delete_community_option(
        &self,
        chat_id: i64,
        supergroup_community_id: i64,
    ) -> Option<DeleteCommunity> {
        let community_id = if supergroup_community_id != 0 {
            supergroup_community_id
        } else {
            crate::store::community::community_for_chat(chat_id).unwrap_or(0)
        };
        if community_id <= 0 {
            return None;
        }
        let Some(info) = crate::store::community::info(community_id) else {
            crate::store::community::want(community_id);
            return None;
        };
        if !info.status.can_ban_members() || !info.status.can_edit_chat_list() {
            return None;
        }
        Some(DeleteCommunity {
            community_id,
            can_ban: true,
            owned_chat_ids: None,
            joined_chat_ids: None,
        })
    }

    fn request_delete_community_chats(&mut self, community_id: i64, sender: DeleteSenderKey) {
        if self.mock {
            return;
        }
        let extra = format!(
            "delete_comm_chats:{community_id}:{}:{}",
            if sender.is_chat { "c" } else { "u" },
            sender.id
        );
        let queued = self.queue.push(
            extra,
            Priority::Low,
            td::get_community_member_chats(community_id, delete_td_sender(sender)),
        );
        if !queued {
            self.p0_ui.fail_delete_community_chats(sender);
        }
    }

    /// 删除弹窗确认：普通删除 + 管理员附加动作（每个动作独立入队，失败可单独提示）。
    pub(crate) fn submit_delete(&mut self, request: DeleteRequest) {
        if request.message_ids.is_empty() {
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            crate::ui::components::toast::error("没有打开的会话，无法删除消息");
            return;
        };
        if request.chat_id != chat_id {
            crate::ui::components::toast::error("会话已切换，已取消本次删除");
            eprintln!(
                "[delete] 取消删除：弹窗绑定会话 {}，当前会话 {chat_id}",
                request.chat_id
            );
            return;
        }
        if self.mock {
            self.messages
                .retain(|message| !request.message_ids.contains(&message.id));
            return;
        }
        let key = format!(
            "p0_delete:{chat_id}:{}:{}",
            request.revoke,
            request
                .message_ids
                .iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
        if !self.queue.push(
            key.clone(),
            Priority::High,
            td::delete_messages(chat_id, request.message_ids.clone(), request.revoke),
        ) {
            report_queue_rejected(&key);
        }
        let supergroup_id = self.chat_by_id(chat_id).and_then(|chat| chat.supergroup_id);
        // 第二层防御（V1）：弹窗打开后管理员权限可能被别的端改掉，执行前按最新成员状态再判一次。
        let (manageable_group, can_delete_messages, can_restrict_members) = self
            .chat_by_id(chat_id)
            .and_then(|chat| chat.supergroup_id)
            .and_then(|id| self.membership.supergroup(id))
            .map(|info| {
                let manageable =
                    !info.is_channel && !info.is_direct_messages_group && info.status.is_admin();
                (
                    manageable,
                    info.status.can_delete_messages(),
                    info.status.can_restrict_members(),
                )
            })
            .unwrap_or((false, false, false));
        let mut denied = false;
        if !request.report_spam.is_empty() {
            if manageable_group {
                for (sender, ids) in &request.report_spam {
                    let Some(supergroup_id) = supergroup_id else {
                        denied = true;
                        continue;
                    };
                    if ids.is_empty() {
                        continue;
                    }
                    let key = format!(
                        "p0_report_spam:{chat_id}:{}",
                        delete_sender_key_tag(*sender)
                    );
                    if !self.queue.push(
                        key.clone(),
                        Priority::High,
                        td::report_supergroup_spam(supergroup_id, ids.clone()),
                    ) {
                        report_queue_rejected(&key);
                    }
                }
            } else {
                denied = true;
            }
        }
        if !request.delete_all_messages.is_empty() {
            if can_delete_messages {
                for sender in &request.delete_all_messages {
                    let key = format!(
                        "p0_del_all_messages:{chat_id}:{}",
                        delete_sender_key_tag(*sender)
                    );
                    if !self.queue.push(
                        key.clone(),
                        Priority::High,
                        td::delete_chat_messages_by_sender(chat_id, delete_td_sender(*sender)),
                    ) {
                        report_queue_rejected(&key);
                    }
                }
            } else {
                denied = true;
            }
        }
        if !request.delete_all_reactions.is_empty() {
            if can_delete_messages {
                for sender in &request.delete_all_reactions {
                    let key = format!(
                        "p0_del_all_reactions:{chat_id}:{}",
                        delete_sender_key_tag(*sender)
                    );
                    if !self.queue.push(
                        key.clone(),
                        Priority::High,
                        td::delete_all_recent_message_reactions_from_sender(
                            chat_id,
                            delete_td_sender(*sender),
                        ),
                    ) {
                        report_queue_rejected(&key);
                    }
                }
            } else {
                denied = true;
            }
        }
        if !request.ban.is_empty() {
            if can_restrict_members {
                for sender in &request.ban {
                    let key = format!("p0_ban_member:{chat_id}:{}", delete_sender_key_tag(*sender));
                    if !self.queue.push(
                        key.clone(),
                        Priority::High,
                        td::set_chat_member_status(
                            chat_id,
                            delete_td_sender(*sender),
                            td::ChatMemberStatus::chatMemberStatusBanned {
                                banned_until_date: 0,
                            },
                        ),
                    ) {
                        report_queue_rejected(&key);
                    }
                }
            } else {
                denied = true;
            }
        }
        if let Some((senders, permissions)) = &request.restrict {
            if can_restrict_members {
                let permissions = super::group_edit::group_edit_td_permissions(permissions);
                for sender in senders {
                    let key = format!(
                        "p0_restrict_member:{chat_id}:{}",
                        delete_sender_key_tag(*sender)
                    );
                    if !self.queue.push(
                        key.clone(),
                        Priority::High,
                        td::set_chat_member_status(
                            chat_id,
                            delete_td_sender(*sender),
                            td::ChatMemberStatus::chatMemberStatusRestricted {
                                is_member: true,
                                restricted_until_date: 0,
                                permissions: permissions.clone(),
                            },
                        ),
                    ) {
                        report_queue_rejected(&key);
                    }
                }
            } else {
                denied = true;
            }
        }
        if let Some((community_id, senders)) = &request.community_ban {
            let can_ban = crate::store::community::info(*community_id).is_some_and(|info| {
                info.status.can_ban_members() && info.status.can_edit_chat_list()
            });
            if can_ban {
                for sender in senders {
                    let key = format!(
                        "p0_community_ban:{community_id}:{}",
                        delete_sender_key_tag(*sender)
                    );
                    if !self.queue.push(
                        key.clone(),
                        Priority::High,
                        td::toggle_community_member_is_banned(
                            *community_id,
                            delete_td_sender(*sender),
                            true,
                        ),
                    ) {
                        report_queue_rejected(&key);
                    }
                }
            } else {
                denied = true;
            }
        }
        if denied {
            crate::ui::components::toast::error("权限已变化，部分管理操作未执行");
            eprintln!("[delete] 权限复核未通过，已跳过部分管理操作 chat={chat_id}");
        }
    }

    pub(crate) fn edit_message_text(
        &mut self,
        message_id: i64,
        text: String,
        entities: Vec<td::TextEntity>,
    ) -> bool {
        if self.mock {
            if let Some(message) = self
                .messages
                .iter_mut()
                .find(|message| message.id == message_id)
            {
                message.text = text.clone();
                message.content = MessageContent::Text(TextContent {
                    text,
                    preview: None,
                    entities: Vec::new(),
                });
                message.edited = true;
            }
            return true;
        }
        let Some(chat_id) = self.selected_chat else {
            return false;
        };
        self.queue.push(
            format!("p0_edit:{chat_id}:{message_id}"),
            Priority::High,
            td::edit_message_text(
                chat_id,
                message_id,
                td::InputMessageContent::inputMessageText {
                    text: formatted(&text, entities),
                    link_preview_options: None,
                    clear_draft: false,
                },
            ),
        )
    }

    /// 编辑媒体 / 文件的说明文字（TDLib `editMessageCaption`）。
    ///
    /// `caption` 为空 = 移除说明（TDLib 语义：caption 传 null），此时实体必然为空。
    /// `show_caption_above_media` 原样回传被编辑消息的值，避免「说明在上」的图片
    /// 一改说明就被挪到下方（TDLib 只允许图片 / 视频 / 动图把它置真）。
    pub(crate) fn edit_message_caption(
        &mut self,
        message_id: i64,
        caption: String,
        entities: Vec<td::TextEntity>,
        show_caption_above_media: bool,
    ) -> bool {
        if self.mock {
            if let Some(message) = self.messages.iter_mut().find(|m| m.id == message_id) {
                match &mut message.content {
                    MessageContent::Media(media) => media.caption = caption.clone(),
                    MessageContent::File(file) => file.caption = caption.clone(),
                    _ => {}
                }
                message.text = caption;
                message.edited = true;
            }
            return true;
        }
        let Some(chat_id) = self.selected_chat else {
            return false;
        };
        let mut request = td::edit_message_caption(chat_id, message_id, show_caption_above_media);
        // 空说明 = 移除说明：不设 caption 字段（TDLib 默认 null）。
        if !caption.trim().is_empty() {
            request = request.caption(formatted(&caption, entities));
        }
        self.queue.push(
            format!("p0_edit_caption:{chat_id}:{message_id}"),
            Priority::High,
            request,
        )
    }

    pub(crate) fn pin_message(&mut self, message_id: i64, disable_notification: bool) {
        if self.mock {
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        let only_for_self = self
            .chat_by_id(chat_id)
            .map(|chat| matches!(chat.kind, ChatKind::Private | ChatKind::Secret))
            .unwrap_or(false);
        let _ = self.queue.push(
            format!("p0_pin:{chat_id}:{message_id}:{disable_notification}"),
            Priority::High,
            td::pin_chat_message(chat_id, message_id, disable_notification, only_for_self),
        );
    }

    pub(crate) fn unpin_message(&mut self, message_id: i64) {
        if self.mock {
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        let _ = self.queue.push(
            format!("p0_unpin:{chat_id}:{message_id}"),
            Priority::High,
            td::unpin_chat_message(chat_id, message_id),
        );
    }

    /// 多选底栏的转发入口：按下即退出多选（与官方一致），再逐条查权限；
    /// 选中消息全部 can_be_forwarded 才打开目标选择器。
    pub(crate) fn begin_forward_selected(&mut self, ids: Vec<i64>) {
        self.p0_ui.clear_selection();
        // 新一次转发先作废旧一轮的属性回包，避免迟到的 ok 又弹出一个目标选择器。
        let generation = self
            .forward_properties_pending
            .as_ref()
            .map(|pending| pending.generation.wrapping_add(1))
            .unwrap_or(1);
        self.forward_properties_pending = None;
        let mut ids = ids;
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        if self.mock {
            self.p0_ui.open_forward(ids);
            return;
        }
        let mut results = HashMap::new();
        let mut missing = Vec::new();
        for &id in &ids {
            if let Some(props) = self.message_menu_props.get(&(chat_id, id)).copied() {
                results.insert(id, props);
            } else {
                missing.push(id);
            }
        }
        // 已知任意一条不可转发，直接按官方“不可转发”状态结束。
        if results.values().any(|props| !props.can_forward()) {
            self.toast_forward_restricted(chat_id);
            return;
        }
        if missing.is_empty() {
            self.p0_ui.open_forward(ids);
            return;
        }
        let mut queued = 0usize;
        for &id in &missing {
            let extra = format!("forward_props:{chat_id}:{generation}:{id}");
            if self.queue.push(
                extra.clone(),
                Priority::High,
                td::get_message_properties(chat_id, id).with_extra(&extra),
            ) {
                queued += 1;
            } else {
                // 入队失败按属性未知的乐观策略处理，不能把整次转发卡死。
                results.insert(id, crate::store::permissions::MessageProps::default());
            }
        }
        if queued == 0 {
            self.p0_ui.open_forward(ids);
            return;
        }
        self.forward_properties_pending = Some(ForwardPropertiesPending {
            chat_id,
            generation,
            ids,
            results,
        });
    }

    fn toast_forward_restricted(&self, chat_id: i64) {
        let key = match self.chat_by_id(chat_id).map(|chat| chat.kind) {
            Some(ChatKind::Group) => "ForwardsRestrictedInfoGroup",
            Some(ChatKind::Channel) => "ForwardsRestrictedInfoChannel",
            _ => "ForwardsRestrictedInfoUser",
        };
        crate::ui::components::toast::warning(crate::i18n::tr(key, "无法转发所选消息"));
    }

    fn finish_forward_properties(&mut self, pending: ForwardPropertiesPending) {
        if self.selected_chat != Some(pending.chat_id) {
            return;
        }
        if all_can_forward(&pending.ids, &pending.results) {
            self.p0_ui.open_forward(pending.ids);
        } else {
            self.toast_forward_restricted(pending.chat_id);
        }
    }

    /// getMessageProperties 回包：收齐选中消息的权限后决定是否打开转发弹窗。
    pub(crate) fn on_forward_properties_response(&mut self, extra: &str, update: &Value) {
        // extra: forward_props:<chat_id>:<generation>:<message_id>
        let rest = extra.strip_prefix("forward_props:").unwrap_or_default();
        let parts: Vec<&str> = rest.split(':').collect();
        let (Some(chat_id), Some(generation), Some(message_id)) = (
            parts.first().and_then(|v| v.parse::<i64>().ok()),
            parts.get(1).and_then(|v| v.parse::<u64>().ok()),
            parts.get(2).and_then(|v| v.parse::<i64>().ok()),
        ) else {
            return;
        };
        let ready = {
            let Some(pending) = self.forward_properties_pending.as_mut() else {
                return;
            };
            if pending.chat_id != chat_id || pending.generation != generation {
                return;
            }
            pending.results.insert(
                message_id,
                crate::store::permissions::MessageProps::from_json(update),
            );
            pending.results.len() >= pending.ids.len()
        };
        if !ready {
            return;
        }
        let Some(pending) = self.forward_properties_pending.take() else {
            return;
        };
        self.finish_forward_properties(pending);
    }

    /// 带发送选项的转发（分享弹窗的静默 / 复制 / 隐藏图注 / 定时）。
    fn forward_messages_with(
        &mut self,
        to_chat_id: i64,
        topic: Option<crate::store::topics::TopicId>,
        ids: Vec<i64>,
        options: &ForwardOptions,
        schedule: Option<&ScheduleRequest>,
    ) {
        if ids.is_empty() {
            return;
        }
        if self.mock {
            return;
        }
        let Some(from_chat_id) = self.selected_chat else {
            return;
        };
        // TDLib 的 remove_caption 只在 send_copy 为真时生效；官方客户端也按
        // sendCopy || removeCaptions 组参数，否则「隐藏说明」会被静默忽略。
        let (send_copy, remove_caption) = forward_copy_flags(options);
        let mut request =
            td::forward_messages(to_chat_id, from_chat_id, ids, send_copy, remove_caption)
                .options(share_send_options(options, schedule));
        if let Some(topic) = topic {
            request = request.topic_id(forward_topic_input(topic));
        }
        let _ = self.queue.push(
            format!(
                "p0_forward:{from_chat_id}:{to_chat_id}:{}:{}",
                forward_topic_key(topic),
                request
                    .message_ids
                    .iter()
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Priority::High,
            request,
        );
    }

    /// 分享弹窗的评论：先把评论作为一条普通消息发到目标会话，再转发消息
    /// IsCommentEnabled 时
    /// 先 `SendMessage(InputMessageText)`，随后 `ForwardMessages`）。
    pub(crate) fn send_share_comment(
        &mut self,
        chat_id: i64,
        topic: Option<crate::store::topics::TopicId>,
        comment: &str,
        options: &ForwardOptions,
        schedule: Option<&ScheduleRequest>,
    ) {
        let comment = comment.trim();
        if comment.is_empty() || self.mock {
            return;
        }
        let content = td::InputMessageContent::inputMessageText {
            text: formatted(comment, Vec::new()),
            link_preview_options: None,
            clear_draft: true,
        };
        let mut request =
            td::send_message(chat_id, content).options(share_send_options(options, schedule));
        if let Some(topic) = topic {
            request = request.topic_id(forward_topic_input(topic));
        }
        let _ = self.queue.push(
            format!(
                "p0_share_comment:{chat_id}:{}:{}",
                forward_topic_key(topic),
                unix_now()
            ),
            Priority::High,
            request,
        );
    }

    /// 过滤掉当前不能发言的转发 / 分享目标，并把拒绝结果显式反馈给用户。
    ///
    /// 正常候选列表已由 `P0Data.forward_chats` 过滤；这里同时守住 P0Action
    /// 直达（包括定时分享）的第二层，防止权限变化后仍发出必被 TDLib 拒绝的请求。
    pub(super) fn allowed_forward_targets(&self, chat_ids: &[i64]) -> Vec<i64> {
        let allowed: Vec<i64> = chat_ids
            .iter()
            .copied()
            .filter(|id| self.can_forward_to_chat(*id))
            .collect();
        if allowed.len() != chat_ids.len() {
            let is_channel = chat_ids
                .iter()
                .find(|id| !allowed.contains(id))
                .and_then(|id| self.chat_by_id(*id))
                .is_some_and(|chat| chat.kind == ChatKind::Channel);
            let message = if is_channel {
                crate::i18n::tr("ChannelCantSendMessage", "ChannelCantSendMessage")
            } else {
                crate::i18n::tr("GlobalSendMessageRestricted", "GlobalSendMessageRestricted")
            };
            crate::ui::components::toast::warning(message);
        }
        allowed
    }

    /// 分享弹窗「发送」：逐个目标会话发评论 + 转发，最后弹一条转发成功 toast。
    /// `schedule` 有值时（发送按钮右键 → 定时 / 在线时发送）按定时状态发送。
    pub(crate) fn forward_shared_messages(
        &mut self,
        chat_ids: &[i64],
        topics: &[(i64, crate::store::topics::TopicId)],
        message_ids: &[i64],
        comment: &str,
        options: &ForwardOptions,
        schedule: Option<&ScheduleRequest>,
    ) {
        if message_ids.is_empty() {
            return;
        }
        let chat_ids = self.allowed_forward_targets(chat_ids);
        if chat_ids.is_empty() {
            return;
        }
        // 同一目标可以勾多个话题：每个话题发一次；没有明确话题时发默认话题。
        let mut topics_by_chat: HashMap<i64, Vec<crate::store::topics::TopicId>> = HashMap::new();
        for (chat_id, topic) in topics {
            topics_by_chat.entry(*chat_id).or_default().push(*topic);
        }
        for chat_id in &chat_ids {
            let selected = topics_by_chat.get(chat_id);
            match selected {
                Some(topics) if !topics.is_empty() => {
                    for topic in topics {
                        self.send_share_comment(*chat_id, Some(*topic), comment, options, schedule);
                        self.forward_messages_with(
                            *chat_id,
                            Some(*topic),
                            message_ids.to_vec(),
                            options,
                            schedule,
                        );
                    }
                }
                _ => {
                    // 论坛目标只勾选会话时明确落到通用话题；其他目标不带 topic。
                    let default_topic = self
                        .chat_by_id(*chat_id)
                        .filter(|chat| chat.is_forum_group())
                        .map(|_| crate::store::topics::TopicId::Forum(1));
                    self.send_share_comment(*chat_id, default_topic, comment, options, schedule);
                    self.forward_messages_with(
                        *chat_id,
                        default_topic,
                        message_ids.to_vec(),
                        options,
                        schedule,
                    );
                }
            }
        }
        crate::ui::components::toast::success(
            self.forward_toast_text(&chat_ids, message_ids.len()),
        );
    }

    /// 转发成功 toast（文案键）。
    fn forward_toast_text(&self, chat_ids: &[i64], messages: usize) -> String {
        let plural = messages > 1;
        let template = if chat_ids.len() == 1 {
            let chat = self.chat_by_id(chat_ids[0]);
            let (key, own) = match chat.map(|chat| chat.kind) {
                Some(ChatKind::Saved) => (
                    if plural {
                        "FwdMessagesToSavedMessages"
                    } else {
                        "FwdMessageToSavedMessages"
                    },
                    "FwdMessagesToSavedMessages",
                ),
                Some(ChatKind::Private) | Some(ChatKind::Bot) | Some(ChatKind::Secret) => (
                    if plural {
                        "FwdMessagesToUser"
                    } else {
                        "FwdMessageToUser"
                    },
                    "消息已转发到 **{0}**。",
                ),
                Some(ChatKind::Group) => (
                    if plural {
                        "FwdMessagesToGroup"
                    } else {
                        "FwdMessageToGroup"
                    },
                    "消息已转发到 **{0}**。",
                ),
                _ => (
                    if plural {
                        "FwdMessagesToChats"
                    } else {
                        "FwdMessageToChats"
                    },
                    "消息已转发到 **{0}**。",
                ),
            };
            let title = chat
                .map(|chat| chat.title.as_str())
                .unwrap_or("own.appdata.chat");
            crate::i18n::tr(key, own).replace("{0}", title)
        } else {
            crate::i18n::tr_plural(
                "FwdMessagesToManyChats",
                "消息已转发至 **{0} 组聊天**。",
                chat_ids.len() as i64,
            )
        };
        // Toast 是纯文本宿主，语言包文案里的 ** 加粗标记要去掉。
        template.replace("**", "")
    }

    pub(crate) fn report_message(&mut self, message_id: i64, reason: String, comment: String) {
        if self.mock {
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        let comment = comment.trim().to_owned();
        if comment.is_empty() {
            if let Some(supergroup_id) =
                self.chat_by_id(chat_id).and_then(|chat| chat.supergroup_id)
            {
                let _ = self.queue.push(
                    format!("p0_report:{chat_id}:{message_id}"),
                    Priority::High,
                    td::report_supergroup_spam(supergroup_id, vec![message_id]),
                );
                return;
            }
        }
        let _ = self.queue.push(
            format!("p0_report:{chat_id}:{message_id}"),
            Priority::High,
            td::report_chat(chat_id, reason, vec![message_id], comment),
        );
    }

    /// 右键翻译。
    ///
    /// 提供方：默认 Telegram 官方 `translateMessageText`；用户在
    /// 设置 → 翻译 →「翻译提供方」里显式选择 Google / Bing / AI 才走对应接口。
    /// 任何一步失败都必须可见（toast + 日志），禁止静默 return。
    pub(crate) fn translate_message(&mut self, message_id: i64) {
        if self.mock {
            crate::ui::components::toast::warning("示例数据不支持翻译");
            return;
        }
        let text = message_text_for_translation(&self.messages, message_id);
        if text.is_empty() {
            crate::ui::components::toast::info(crate::i18n::tr("NoText", "没有可翻译的文本"));
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            crate::ui::components::toast::error("没有打开的会话，无法翻译");
            return;
        };
        match crate::translate::Provider::from_setting(self.settings.net_extra.provider_message) {
            crate::translate::Provider::Ai => self.ai_translate_message(message_id),
            crate::translate::Provider::Google => {
                self.web_translate_message(message_id, crate::translate::Provider::Google)
            }
            crate::translate::Provider::Bing => {
                self.web_translate_message(message_id, crate::translate::Provider::Bing)
            }
            crate::translate::Provider::Telegram => {
                let target = crate::translate::target_code(
                    self.settings.translate.target,
                    self.settings.language.index,
                );
                crate::ui::pages::message::translation::begin_request(message_id);
                // key 里带目标语言：弹窗里换语言重译不会被去重槽挡住。
                let queued = self.queue.push(
                    format!("p0_translate:{chat_id}:{message_id}:{target}"),
                    Priority::High,
                    td::translate_message_text(
                        chat_id,
                        message_id,
                        target.to_owned(),
                        String::new(),
                    ),
                );
                if !queued {
                    // 同一目标语言已经在飞：重复点击不再发请求，但仍要让用户看到「在翻译」。
                    crate::ui::components::toast::info(crate::i18n::tr("Loading", "正在翻译…"));
                }
            }
        }
    }

    /// 右键翻译失败：清进行中、记错误态、toast + 日志（错误详情只进日志，界面走本地化文案）。
    pub(crate) fn fail_message_translation(&mut self, message_id: i64, detail: String) {
        crate::ui::pages::message::translation::note_failure(message_id);
        eprintln!("[translate] message {message_id} failed: {detail}");
        crate::ui::components::toast::error(crate::i18n::tr(
            "TranslationFailedAlert2",
            "翻译失败，请稍后重试",
        ));
    }

    /// 翻译回包的统一落库点：固定写 `chat_actions.translated`（显示层只读这份快照）。
    ///
    /// 空译文要分两种语义：Telegram 对「原文已经是目标语言」的消息常回空串（不是失败），
    /// 其它情况才算真失败。界面只显示本地化文案，技术细节（目标语言 / 原文长度）只进日志。
    pub(crate) fn finish_message_translation(
        &mut self,
        chat_id: i64,
        message_id: i64,
        text: String,
        provider: crate::translate::Provider,
    ) {
        if !text.trim().is_empty() {
            crate::ui::pages::message::translation::note_success(message_id);
            self.chat_actions
                .set_translation(chat_id, message_id, text, provider);
            return;
        }
        let target = crate::translate::target_code(
            self.settings.translate.target,
            self.settings.language.index,
        );
        let original = message_text_for_translation(&self.messages, message_id);
        match crate::translate::classify_empty_translation(&original, target) {
            crate::translate::EmptyTranslation::AlreadyTargetLanguage => {
                crate::ui::pages::message::translation::note_already_translated(message_id);
                eprintln!(
                    "[translate] message {message_id}: empty result, source already {target}"
                );
                crate::ui::components::toast::info(crate::translate::already_target_text());
            }
            crate::translate::EmptyTranslation::Failed => {
                let source_len = original.chars().count();
                self.fail_message_translation(
                    message_id,
                    crate::i18n::tr_named(
                        "own.appdata.dlib_returned_an_empty_translation_target_target_source_length_s",
                        &[("target", target), ("source_len", &source_len.to_string())],
                    ),
                );
            }
        }
    }

    /// 语音识别请求失败的回包（recognizeSpeech 的 error）：清「识别中」+ toast + 日志。
    pub(crate) fn fail_speech_recognition(&mut self, message_id: i64, update: &Value) {
        crate::ui::pages::message::voice::fail_recognition(message_id);
        let code = update.get("code").and_then(Value::as_i64).unwrap_or(0);
        let message = update
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        eprintln!(
            "[speech] message {message_id} recognizeSpeech failed: TDLib error {code}: {message}"
        );
        // 语音太长是唯一能用本地文案说清楚的失败；其余（额度 / 会员 / 网络）走通用文案。
        if message.contains("MSG_VOICE_TOO_LONG") {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.this_voice_message_is_too_long_to_transcribe",
            ));
        } else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.speech_recognition_failed_please_try_again_later",
            ));
        }
    }

    /// updateMessageContent 带回语音识别结果时的落点。
    ///
    /// recognizeSpeech 只回 Ok：文本 / 识别中 / 失败都在新内容里。完成时要请求展开
    /// 识别文本块（右键点完就该看到结果），失败要收起「识别中」并提示。
    pub(crate) fn note_speech_recognition(&mut self, message_id: i64, content: &Value) {
        use crate::store::message::SpeechRecognition;
        match crate::store::message::speech_recognition(content) {
            SpeechRecognition::Text(text) => {
                if text.trim().is_empty() {
                    crate::ui::pages::message::voice::fail_recognition(message_id);
                    crate::ui::components::toast::info(crate::i18n::tr(
                        "NoWordsRecognized",
                        "没有识别到文字",
                    ));
                } else {
                    crate::ui::pages::message::voice::finish_recognition(message_id);
                }
            }
            SpeechRecognition::Pending => {}
            SpeechRecognition::Error(detail) => {
                crate::ui::pages::message::voice::fail_recognition(message_id);
                eprintln!("[speech] message {message_id} recognition failed: {detail}");
                crate::ui::components::toast::error(crate::i18n::tr_owned(
                    "own.appdata.speech_recognition_failed_please_try_again_later",
                ));
            }
            SpeechRecognition::None => {}
        }
    }

    /// 本次输入是否会按官方安卓的规则走 ephemeral 发送：
    /// 1. 正在回复一条 ephemeral 消息：接收者是该消息的机器人；
    /// 2. 正文 / 首条附件说明是当前会话唯一匹配的 ephemeral 机器人命令。
    fn ephemeral_send_target(
        &self,
        chat_id: i64,
        text: &str,
        items: &[AttachmentItem],
        reply_target: Option<i64>,
    ) -> EphemeralSendTarget {
        if let Some(target_id) = reply_target {
            let target = self
                .messages
                .iter()
                .find(|message| message.id == target_id)
                .or_else(|| {
                    self.pinned
                        .messages
                        .iter()
                        .find(|message| message.id == target_id)
                });
            if let Some(target) = target {
                if target.ephemeral {
                    let receiver = if target.outgoing {
                        if target.ephemeral_receiver_user_id > 0 {
                            target.ephemeral_receiver_user_id
                        } else {
                            target.via_bot_user_id
                        }
                    } else if target.sender_id > 0 {
                        target.sender_id
                    } else {
                        target.via_bot_user_id
                    };
                    return if receiver > 0 {
                        EphemeralSendTarget::Bot(receiver)
                    } else {
                        EphemeralSendTarget::UnknownBot
                    };
                }
            }
        }
        let command_text = if text.trim().is_empty() {
            items
                .first()
                .map(|item| item.caption.as_str())
                .unwrap_or_default()
        } else {
            text
        };
        self.chat_by_id(chat_id)
            .and_then(|chat| {
                self.bot_commands
                    .ephemeral_command_bot(chat, &self.users, command_text)
            })
            .map_or(EphemeralSendTarget::None, EphemeralSendTarget::Bot)
    }

    pub(crate) fn send_composer_message(&mut self) {
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        // 受管理的频道私信群：没有选中话题时不开放发送。
        if self.dm_topic_send_blocked() {
            crate::ui::components::toast::warning(crate::i18n::tr_owned(
                "own.common.select_a_direct_message_chat_to_reply",
            ));
            return;
        }
        let text = self.draft.clone();
        // 编辑提交时把原消息里草稿格式表达不了的实体（链接 / 自定义 emoji）也带上；
        // 普通发送没有 editing_seed，两者等价。
        let entities = text_entities(self.edit_entities_json());
        let items = self.chat_actions.composer_attachments.items.clone();
        if let Some(message_id) = self.chat_actions.composer.editing {
            // 编辑目标决定发送接口：正文 → editMessageText，媒体 / 文件说明 →
            // editMessageCaption，有新媒体附件 → editMessageMedia（三者互斥）。
            let edit_target = self
                .chat_actions
                .composer
                .editing_target
                .unwrap_or(crate::store::message::EditTarget::Text);
            // 编辑一条消息只能带一个媒体：有附件时第一项走 editMessageMedia（正文并进它的
            // caption，一条请求同时换掉正文与媒体），其余附件无法一起提交——必须明确告知
            // 带附件一起清空）。
            let (primary, extra) = match items.split_first() {
                Some((first, rest)) => (Some(first), rest),
                _ => (None, &[][..]),
            };
            if !extra.is_empty() {
                eprintln!(
                    "[composer] 编辑消息只能替换 1 个附件，保留未处理的 {} 个附件",
                    extra.len()
                );
                crate::ui::components::toast::warning(crate::i18n::tr_fmt(
                    "own.appdata.editing_a_message_can_replace_only_1_attachment_the_other_attach",
                    &[extra.len().to_string()],
                ));
            }
            let mut rejected = None;
            if let Some(item) = primary {
                if self.mock {
                    // 示例数据构建没有 TDLib 的 editMessageMedia：只落正文，空正文时不动消息。
                    if !text.trim().is_empty() {
                        if let Some(message) = self.messages.iter_mut().find(|m| m.id == message_id)
                        {
                            message.text = text.clone();
                            message.edited = true;
                        }
                    }
                } else if !self
                    .message_menu_props
                    .get(&(chat_id, message_id))
                    .copied()
                    .unwrap_or_default()
                    .can_edit_media()
                {
                    // 属性明确不允许换媒体（can_edit_media=false）：保留草稿与附件并给
                    // 可见反馈，不静默丢弃（V3）。
                    eprintln!("[compose] 编辑被拒（消息 {message_id}）：can_edit_media=false");
                    crate::ui::components::toast::error(crate::i18n::tr(
                        "EditMessageError",
                        "抱歉，这条消息不能编辑。",
                    ));
                    return;
                } else if self.composer_check_send_allowed(chat_id, std::slice::from_ref(item)) {
                    // 换媒体也是发送动作：第二层防御同样复核（V1）。caption 用这条附件自己的
                    let draft_caption = trim_draft_caption(&text, &entities);
                    let caption = join_formatted_caption(item.caption.trim(), &draft_caption);
                    let key = format!("p0_edit_media:{chat_id}:{message_id}");
                    if !self.queue.push(
                        key.clone(),
                        Priority::High,
                        td::edit_message_media(
                            chat_id,
                            message_id,
                            attachment_content(
                                item,
                                formatted(&caption.text, caption.entities),
                                false,
                            ),
                        ),
                    ) {
                        rejected = Some(key);
                    }
                } else {
                    // 权限拒绝：保留草稿与附件（第二层防御的拒绝路径，与发送路径一致）。
                    return;
                }
            } else if matches!(
                edit_target,
                crate::store::message::EditTarget::Caption { .. }
            ) {
                // 媒体 / 文件：只改说明文字，绝不走 editMessageText（TDLib 会拒绝，
                let show_above = match edit_target {
                    crate::store::message::EditTarget::Caption { show_above } => show_above,
                    crate::store::message::EditTarget::Text => false,
                };
                if !self.edit_message_caption(message_id, text, entities, show_above) {
                    report_queue_rejected(&format!("p0_edit_caption:{chat_id}:{message_id}"));
                    return;
                }
            } else if text.trim().is_empty() {
                // 正文不能为空，这里不替用户删消息。
                crate::ui::components::toast::warning(crate::i18n::tr(
                    "EditMessageEmptyText",
                    "消息正文不能为空",
                ));
                return;
            } else {
                if !self.edit_message_text(message_id, text, entities) {
                    report_queue_rejected(&format!("p0_edit:{chat_id}:{message_id}"));
                    return;
                }
            }
            // 入队失败：消息没改成，保留草稿与附件让用户重试（V3 不许静默）。
            if let Some(key) = rejected {
                report_queue_rejected(&key);
                return;
            }
            // 编辑已提交：输入区回到进入编辑前的草稿，而不是留空或残留被编辑的正文。
            let backup = self.chat_actions.composer.editing_backup.take();
            self.chat_actions.composer = ComposerState::default();
            if extra.is_empty() {
                self.chat_actions.composer_attachments.clear();
            } else {
                // 第一项已经被 editMessageMedia 用掉，其余附件留在托盘里等用户单独发送。
                self.chat_actions.composer_attachments.remove(0);
            }
            self.composer_restore_draft(backup);
            return;
        }
        if items.is_empty() && text.trim().is_empty() {
            return;
        }
        // AGENTS.md V1 第二层防御：发送前按 TDLib 权限再判一次，不合法就 toast 拒绝 + 日志。
        if !self.composer_check_send_allowed(chat_id, &items) {
            return;
        }

        if self.mock {
            let id = self
                .messages
                .iter()
                .map(|message| message.id)
                .max()
                .unwrap_or(0)
                + 1;
            let preview = if items.is_empty() {
                text.clone()
            } else {
                items
                    .iter()
                    .map(|item| {
                        if item.name.is_empty() {
                            "own.appdata.attachment".to_string()
                        } else {
                            item.name.clone()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            self.messages.push(MessageView {
                id,
                outgoing: true,
                sender: "own.common.me".to_owned(),
                text: preview.clone(),
                date: unix_now(),
                content: MessageContent::Text(TextContent {
                    text: preview,
                    preview: None,
                    entities: Vec::new(),
                }),
                read: true,
                accent: id.rem_euclid(8) as u8,
                ..MessageView::default()
            });
            self.messages_loaded = true;
            self.draft.clear();
            self.clear_draft_entities();
            self.chat_actions.composer = ComposerState::default();
            self.chat_actions.composer_attachments.clear();
            self.draft_after_send();
            return;
        }

        let options = send_options(&self.chat_actions.composer);
        let reply = reply_to(&self.chat_actions.composer);
        let ephemeral_target =
            self.ephemeral_send_target(chat_id, &text, &items, self.chat_actions.composer.reply_to);
        if matches!(ephemeral_target, EphemeralSendTarget::UnknownBot) {
            eprintln!("[compose] 仅你可见消息无法确定接收机器人，保留草稿与附件");
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.message.ephemeral_receiver_not_found",
            ));
            return;
        }
        if let EphemeralSendTarget::Bot(receiver_user_id) = ephemeral_target {
            if self.chat_actions.composer.scheduling_state.is_some() {
                crate::ui::components::toast::warning(crate::i18n::tr_owned(
                    "own.message.ephemeral_cannot_schedule",
                ));
                return;
            }
            if items.len() > 1 {
                crate::ui::components::toast::warning(crate::i18n::tr_owned(
                    "own.message.ephemeral_single_attachment_only",
                ));
                return;
            }
            let content = if items.is_empty() {
                td::InputMessageContent::inputMessageText {
                    text: formatted(&text, entities),
                    link_preview_options: None,
                    clear_draft: true,
                }
            } else {
                let Some(item) = items.first() else {
                    return;
                };
                let chat_title = self
                    .chat_by_id(chat_id)
                    .map(|chat| chat.title.clone())
                    .unwrap_or_default();
                self.queue
                    .register_upload(&item.path.to_string_lossy(), &item.name, &chat_title);
                let draft_caption = trim_draft_caption(&text, &entities);
                let caption = join_formatted_caption(item.caption.trim(), &draft_caption);
                attachment_content(item, formatted(&caption.text, caption.entities), false)
            };
            let mut request = td::send_ephemeral_message(
                chat_id,
                receiver_user_id,
                0,
                false,
                false,
                0,
                false,
                content,
            );
            if let Some(topic) = self.outgoing_topic_input() {
                request = request.topic_id(topic);
            }
            if let Some(reply) = reply {
                request = request.reply_to(reply);
            }
            let key = send_queue_key(chat_id);
            if !self.queue.push(key.clone(), Priority::High, request) {
                report_queue_rejected(&key);
                return;
            }
            self.draft.clear();
            self.clear_draft_entities();
            self.chat_actions.composer = ComposerState::default();
            self.chat_actions.composer_attachments.clear();
            self.draft_after_send();
            return;
        }
        if items.is_empty() {
            let content = td::InputMessageContent::inputMessageText {
                text: formatted(&text, entities),
                link_preview_options: None,
                clear_draft: true,
            };
            let mut request = td::send_message(chat_id, content).options(options);
            if let Some(topic) = self.outgoing_topic_input() {
                request = request.topic_id(topic);
            }
            if let Some(reply) = reply {
                request = request.reply_to(reply);
            }
            // key 必须唯一：秒级时间戳在同一秒内发第二条时会被 RequestQueue 去重丢掉。
            let key = send_queue_key(chat_id);
            if !self.queue.push(key.clone(), Priority::High, request) {
                report_queue_rejected(&key);
                // 保留草稿与附件：消息没发出去，用户可以直接重试。
                return;
            }
        } else {
            // 上传跟踪：发送前按本地路径登记，等 TDLib 的 updateFile 按路径认领。
            // 只登记本进程刚发出的附件——全局扫描会把历史文件也当成「正在上传」。
            let chat_title = self
                .chat_by_id(chat_id)
                .map(|chat| chat.title.clone())
                .unwrap_or_default();
            for item in &items {
                self.queue
                    .register_upload(&item.path.to_string_lossy(), &item.name, &chat_title);
            }
            // 分批规则全部在 build_send_plan（store::attachment::batches）：图片 + 视频同组、
            // 音频 / 文档各自成组、动图单独一条、每组最多 10 条。
            let mut rejected = None;
            for (order, chunk) in build_send_plan(&items, &text, &entities)
                .into_iter()
                .enumerate()
            {
                // key 必须唯一：同一秒内连点发送、或一次发送分出多批，秒级时间戳会撞 key
                // 被 RequestQueue 当成重复请求丢掉（消息静默丢失）。
                let extra = send_album_queue_key(chat_id, &chunk.key);
                let SendChunk {
                    album,
                    mut contents,
                    ..
                } = chunk;
                let topic = self.outgoing_topic_input();
                // 回复只挂第一批（相册回复同样只有一条）。
                let reply_now = if order == 0 { reply.clone() } else { None };
                // td 的 SendMessage / SendMessageAlbum 是两个类型：两条分支各自构造 request。
                if album {
                    let mut request =
                        td::send_message_album(chat_id, contents).options(options.clone());
                    if let Some(topic) = topic {
                        request = request.topic_id(topic);
                    }
                    if let Some(reply) = reply_now {
                        request = request.reply_to(reply);
                    }
                    if !self.queue.push(extra.clone(), Priority::High, request) {
                        rejected.get_or_insert(extra);
                    }
                } else {
                    let Some(content) = contents.pop() else {
                        continue;
                    };
                    let mut request = td::send_message(chat_id, content).options(options.clone());
                    if let Some(topic) = topic {
                        request = request.topic_id(topic);
                    }
                    if let Some(reply) = reply_now {
                        request = request.reply_to(reply);
                    }
                    if !self.queue.push(extra.clone(), Priority::High, request) {
                        rejected.get_or_insert(extra);
                    }
                }
            }
            // 入队失败：保留草稿与附件（V3 不许静默丢消息）。已经入队的批次会照常发出，
            // 用户重试可能重发它们——宁可重复也不要静默丢失。
            if let Some(key) = rejected {
                report_queue_rejected(&key);
                return;
            }
        }
        self.draft.clear();
        self.clear_draft_entities();
        self.chat_actions.composer = ComposerState::default();
        self.chat_actions.composer_attachments.clear();
        self.draft_after_send();
    }

    /// getMessageProperties 回包：收齐待删消息的属性后打开删除弹窗。
    pub(crate) fn on_delete_properties_response(&mut self, extra: &str, update: &Value) {
        // extra: delete_props:<chat_id>:<generation>:<message_id>
        let rest = extra.strip_prefix("delete_props:").unwrap_or_default();
        let parts: Vec<&str> = rest.split(':').collect();
        let (Some(chat_id), Some(generation), Some(message_id)) = (
            parts.first().and_then(|v| v.parse::<i64>().ok()),
            parts.get(1).and_then(|v| v.parse::<u64>().ok()),
            parts.get(2).and_then(|v| v.parse::<i64>().ok()),
        ) else {
            return;
        };
        let matches = self
            .delete_properties_pending
            .as_ref()
            .is_some_and(|pending| pending.chat_id == chat_id && pending.generation == generation);
        if !matches {
            return;
        }
        let props = crate::store::permissions::MessageProps::from_json(update);
        let ready = {
            let Some(pending) = self.delete_properties_pending.as_mut() else {
                return;
            };
            pending.results.insert(message_id, props);
            pending.results.len() >= pending.ids.len()
        };
        if !ready {
            return;
        }
        let Some(pending) = self.delete_properties_pending.take() else {
            return;
        };
        self.open_delete_dialog(chat_id, pending.ids, &pending.results);
    }

    /// `getCommunityMemberChats` 回包：更新删除弹窗里的社区封禁提示 / 二次确认。
    fn on_delete_community_chats_response(&mut self, extra: &str, update: &Value) -> bool {
        let Some(rest) = extra.strip_prefix("delete_comm_chats:") else {
            return false;
        };
        let parts: Vec<&str> = rest.split(':').collect();
        let (Some(_community_id), Some(kind), Some(id)) = (
            parts.first().and_then(|v| v.parse::<i64>().ok()),
            parts.get(1).copied(),
            parts.get(2).and_then(|v| v.parse::<i64>().ok()),
        ) else {
            return true;
        };
        let sender = if kind == "c" {
            DeleteSenderKey::chat(id)
        } else {
            DeleteSenderKey::user(id)
        };
        let ids = |field: &str| -> Vec<i64> {
            update
                .get(field)
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(crate::store::models::int_of)
                        .collect()
                })
                .unwrap_or_default()
        };
        self.p0_ui.set_delete_community_chats(
            sender,
            ids("owned_chat_ids"),
            ids("joined_chat_ids"),
        );
        true
    }

    /// `getCommunityMemberChats` 失败 / 超时：只收起辅助提示，不打断删除流程。
    pub(crate) fn on_delete_community_chats_error(&mut self, extra: &str) {
        let Some(rest) = extra.strip_prefix("delete_comm_chats:") else {
            return;
        };
        let parts: Vec<&str> = rest.split(':').collect();
        let (Some(kind), Some(id)) = (
            parts.get(1).copied(),
            parts.get(2).and_then(|v| v.parse::<i64>().ok()),
        ) else {
            return;
        };
        let sender = if kind == "c" {
            DeleteSenderKey::chat(id)
        } else {
            DeleteSenderKey::user(id)
        };
        self.p0_ui.fail_delete_community_chats(sender);
    }

    pub(crate) fn on_p0_response(&mut self, kind: &str, extra: &str, update: &Value) -> bool {
        if self.on_account_suggestion_response(kind, extra, update) {
            return true;
        }
        // Bot 内联按钮回调：Toast / Alert / URL 分发，详情见 app/bot_callback.rs。
        if extra.starts_with("callback_query:") {
            self.on_bot_callback_answer(extra, update);
            return true;
        }
        // 机器人「添加到群组或频道」：成功 toast + 关弹窗，error 同一条路径 toast + 日志。
        // key 语义见 src/app/bot_add.rs。
        if extra.starts_with("profile:act:add_bot:") {
            self.on_bot_add_response(kind, extra, update);
            return true;
        }
        // 陌生人操作栏：添加联系人 / 屏蔽 / 关闭。
        if extra.starts_with("p0_stranger_add_contact:")
            || extra.starts_with("p0_stranger_block:")
            || extra.starts_with("p0_stranger_delete:")
            || extra.starts_with("p0_stranger_dismiss:")
        {
            self.on_stranger_action_response(kind, extra);
            return true;
        }
        // 对话背景：「查看壁纸」里的应用 / 移除确认后的删除。
        // 成功时 TDLib 会推 updateChatBackground，缓存由 updates 处理。
        if extra.starts_with("set_chat_background:") || extra.starts_with("delete_chat_background:")
        {
            self.handle_wallpaper_response(extra, update);
            return true;
        }
        // 对话壁纸页：已安装背景清单 / 应用默认壁纸 / 复制链接 / 删除。
        // 回包处理在 src/app/wallpaper.rs（handle_wallpaper_library_response）。
        if extra.starts_with("wallpaper_lib:")
            || extra.starts_with("wallpaper_apply:")
            || extra.starts_with("wallpaper_share:")
            || extra.starts_with("wallpaper_delete:")
            || extra.starts_with("wallpaper_local:")
        {
            self.handle_wallpaper_library_response(extra, update);
            return true;
        }
        if extra.starts_with("delete_props:") {
            self.on_delete_properties_response(extra, update);
            return true;
        }
        if extra.starts_with("forward_props:") {
            self.on_forward_properties_response(extra, update);
            return true;
        }
        if extra.starts_with("delete_comm_chats:") {
            return self.on_delete_community_chats_response(extra, update);
        }
        if extra.starts_with("msg_link:") && kind == "messageLink" {
            // "复制链接"必须真的写剪贴板（V2：按钮做它名字说的事）。
            // on_p0_response 拿不到 egui Context，入队后由下一帧的 flush 统一复制。
            if let Some(link) = update.get("link").and_then(Value::as_str) {
                self.clipboard_pending.push(link.to_string());
                crate::ui::components::toast::success("LinkCopied");
            } else {
                crate::ui::components::toast::error("这条消息没有可复制的链接");
            }
            return true;
        }
        if extra.starts_with("msg_viewers:") && kind == "messageViewers" {
            let count = update
                .get("viewers")
                .and_then(Value::as_array)
                .map(|v| v.len())
                .unwrap_or(0);
            crate::ui::components::toast::info(format!("查看者：{count} 人"));
            return true;
        }
        if extra.starts_with("msg_author:") && kind == "user" {
            let name = update
                .get("first_name")
                .and_then(Value::as_str)
                .unwrap_or("WalletUnknown");
            crate::ui::components::toast::info(format!("真实作者：{name}"));
            return true;
        }
        if extra.starts_with("reaction_anim:") {
            self.on_reaction_anim(extra, update);
            return true;
        }
        if extra.starts_with("menu_reactions:") {
            // extra: menu_reactions:<chat_id>:<message_id>
            let mut parts = extra
                .strip_prefix("menu_reactions:")
                .unwrap_or_default()
                .split(':');
            let chat_id = parts.next().and_then(|v| v.parse::<i64>().ok());
            let message_id = parts.next().and_then(|v| v.parse::<i64>().ok());
            if let Some(chat_id) = chat_id {
                self.message_reactions_requested.remove(&chat_id);
                // 解析集中在 `AvailableReactions::from_json`（含 allow_custom_emoji）：
                // 回应栏与展开选择器共用同一份服务端可用集。
                let available = crate::store::permissions::AvailableReactions::from_json(update);
                let allowed = self.chat_reactions_allowed(Some(chat_id));
                let (quick_reactions, reaction_expand) = Self::quick_reaction_bar(
                    Some(&available),
                    &self.settings.emoji.recent,
                    allowed.as_deref(),
                    false,
                );
                let custom_ids = available.custom_emoji_ids();
                let allow_custom = available.allow_custom;
                let top = available.top.clone();
                let recent = available.recent.clone();
                let popular = available.popular.clone();
                self.message_reactions_available.insert(chat_id, available);
                if !custom_ids.is_empty() {
                    self.ensure_custom_emojis(custom_ids);
                }
                // 回应选择器可能先于预取回包打开：同会话的 picker 要立即补上真实列表，
                // 不能停留在打开瞬间的空快照。
                if self.selected_chat == Some(chat_id) {
                    if let Some(message_id) = message_id {
                        self.p0_ui.message_menu.update_reaction_items(
                            message_id,
                            quick_reactions,
                            reaction_expand,
                        );
                    }
                    if let Some(picker) = self.emoji_picker.as_mut() {
                        if matches!(
                            picker.host,
                            crate::ui::overlays::emoji_picker::Host::Reaction { .. }
                        ) {
                            picker.allow_custom_emoji = Some(allow_custom);
                            picker.reaction_top = top;
                            picker.reaction_recent = recent;
                            picker.reaction_popular = popular;
                        }
                    }
                }
            }
            return true;
        }
        if kind == "pollOptionProperties" {
            if let Some(request) = self.pending_poll_option_requests.remove(extra) {
                self.poll_option_props.insert(
                    (
                        request.chat_id,
                        request.message_id,
                        request.option_id.clone(),
                    ),
                    crate::store::permissions::PollOptionProps::from_json(update),
                );
                self.pending_poll_option_menu = Some(request);
                return true;
            }
        }
        if extra.starts_with("menu_props:") && kind == "messageProperties" {
            // extra: menu_props:<chat_id>:<message_id>
            let mut parts = extra
                .strip_prefix("menu_props:")
                .unwrap_or_default()
                .split(':');
            let chat_id = parts.next().and_then(|v| v.parse::<i64>().ok());
            let message_id = parts.next().and_then(|v| v.parse::<i64>().ok());
            if let (Some(chat_id), Some(message_id)) = (chat_id, message_id) {
                self.message_menu_props.insert(
                    (chat_id, message_id),
                    crate::store::permissions::MessageProps::from_json(update),
                );
            }
            return true;
        }
        if extra.starts_with("p0_summarize:") && kind == "formattedText" {
            self.on_summary_response(extra, update);
            return true;
        }
        if extra.starts_with("p0_translate_auto:") && kind == "formattedText" {
            let mut rest = extra
                .strip_prefix("p0_translate_auto:")
                .unwrap_or_default()
                .split(':');
            let chat_id = rest.next().and_then(|id| id.parse::<i64>().ok());
            let message_id = rest.next().and_then(|id| id.parse::<i64>().ok());
            if let (Some(chat_id), Some(message_id)) = (chat_id, message_id) {
                let text = crate::store::message::formatted_text_body(update).to_string();
                self.ai_auto_translate_set(
                    chat_id,
                    message_id,
                    text,
                    crate::translate::Provider::Telegram,
                );
            }
            return true;
        }
        if extra.starts_with("p0_translate:") && kind == "formattedText" {
            let mut rest = extra
                .strip_prefix("p0_translate:")
                .unwrap_or_default()
                .split(':');
            let chat_id = rest.next().and_then(|id| id.parse::<i64>().ok());
            let message_id = rest.next().and_then(|id| id.parse::<i64>().ok());
            if let (Some(chat_id), Some(message_id)) = (chat_id, message_id) {
                let text = crate::store::message::formatted_text_body(update).to_string();
                self.finish_message_translation(
                    chat_id,
                    message_id,
                    text,
                    crate::translate::Provider::Telegram,
                );
            }
            return true;
        }
        self.on_p0_ext_response(kind, extra, update)
    }
}

pub(crate) fn forward_topic_input(topic: crate::store::topics::TopicId) -> td::MessageTopic {
    match topic {
        crate::store::topics::TopicId::Forum(id) => {
            td::MessageTopic::messageTopicForum { forum_topic_id: id }
        }
        crate::store::topics::TopicId::DirectMessages(id) => {
            td::MessageTopic::messageTopicDirectMessages {
                direct_messages_chat_topic_id: id,
            }
        }
    }
}

/// 队列 key 里的目标话题标识：同一会话的多个话题不能互相顶掉。
pub(crate) fn forward_topic_key(topic: Option<crate::store::topics::TopicId>) -> String {
    match topic {
        Some(crate::store::topics::TopicId::Forum(id)) => format!("f{id}"),
        Some(crate::store::topics::TopicId::DirectMessages(id)) => format!("d{id}"),
        None => "general".to_string(),
    }
}

fn all_can_forward(
    ids: &[i64],
    results: &HashMap<i64, crate::store::permissions::MessageProps>,
) -> bool {
    ids.iter()
        .all(|id| results.get(id).is_some_and(|props| props.can_forward()))
}

/// `forwardMessages` 的 (send_copy, remove_caption) 参数。
///
/// TDLib 文档明确 remove_caption 在 send_copy=false 时被忽略，所以「隐藏说明」必须
/// 同时走复制发送（`sendCopy || removeCaptions`）。
fn forward_copy_flags(options: &ForwardOptions) -> (bool, bool) {
    (
        options.send_copy || options.remove_captions,
        options.remove_captions,
    )
}
