//! P0 核心聊天动作：输入组合、消息选择、删除/编辑/置顶/转发/举报/翻译。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use super::*;
use crate::store::attachment::{AttachmentItem, AttachmentKind};
use crate::store::message::{MessageContent, TextContent};
use crate::store::models::{ChatKind, MessageView};
use crate::tdlib::api::td_api as td;
use crate::ui::overlays::p0::ForwardOptions;
use crate::ui::pages::message::schedule_dialog::ScheduleRequest;

#[derive(Default)]
pub(crate) struct ChatActions {
    pub composer: ComposerState,
    /// 草稿附件（选择器 / 托盘 / 发送批次共用，见 `app/chat_attachments.rs`）。
    ///
    /// 挂在这里而不是 App 顶层：账户投影按字段 `mem::take` 整个 ChatActions，
    /// 切账户时自动保存 / 恢复 / 重置。
    pub composer_attachments: super::chat_attachments::ComposerAttachments,
    pub selection: HashSet<i64>,
    pub search: SearchState,
    pub new_chat: NewChatState,
    pub translated: HashMap<(i64, i64), String>,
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

/// 一个可选的发送身份（TDLib chatMessageSender 的投影）。
///
/// needs_premium = 该身份要 Telegram Premium 才能用：选择器里画锁、点击只 toast
/// 提示订阅，不调用 setChatMessageSender（否则服务端会拒绝，界面还会显示成已选中）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SenderOption {
    pub sender: crate::store::models::MessageSenderId,
    pub needs_premium: bool,
}

/// 右键翻译的提供方（设置 → 翻译 →「右键翻译提供方」）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TranslateProvider {
    /// TDLib `translateMessageText`（默认，也是 Telegram 官方接口）。
    Telegram,
    /// 用户显式选择的 AI 供应商（需要已配置 API Key）。
    Ai,
}

/// 设置值 → 提供方。默认 0 = 官方接口；只有 3 是 AI，其它脏值一律回落官方。
pub(crate) fn translate_provider_for(provider_message: usize) -> TranslateProvider {
    if provider_message == 3 {
        TranslateProvider::Ai
    } else {
        TranslateProvider::Telegram
    }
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
            formats.toggle(text, start..end, kind);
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
                format.has_time,
            );
        } else {
            formats.toggle(text, format.start..format.end, format.kind);
        }
    }
}

/// store 层实体 → TDLib `formattedText.entities` 的 JSON 形状（交给 `text_entities` 消费）。
///
/// 只保留 `text_entities` 认识的类型：草稿格式表达不了、本客户端也发不出去的实体
/// （例如 dateTime）直接丢掉，不发越界 / 未知实体让 TDLib 拒绝整次编辑。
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

pub(super) fn local_file(path: &Path) -> td::InputFile {
    td::InputFile::inputFileLocal {
        path: path.to_string_lossy().into_owned(),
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
    caption: &str,
    force_document: bool,
) -> td::InputMessageContent {
    let file = local_file(&item.path);
    let caption = formatted(caption, Vec::new());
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
                // 只有视频能这样传：inputDocument / inputAudio 只有缩略图字段，需要本地生成
                // 缩略图（未实现，未验证）——文档 / 音频的 cover 目前只保存在草稿里。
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
                album_cover_thumbnail: None,
                duration: item.duration,
                title: String::new(),
                performer: String::new(),
            },
            caption: Some(caption),
        },
        AttachmentKind::Document => td::InputMessageContent::inputMessageDocument {
            document: td::InputDocument::inputDocument {
                document: file,
                thumbnail: None,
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

/// 附件列表 + 草稿正文 → 发送批次（纯函数，单测直接断言分批规则）。
///
/// 分批由 `store::attachment::batches` 给出（图片 + 视频同组、音频 / 文档各自成组、
/// 动图单独、每组最多 10 条）；这里只负责把描述 / 正文挂到正确的条目上。
///
/// 覆盖兜底（防御性冗余）：发送路径绝不能丢文件，所以对 `batches` 没覆盖到的下标补一条
/// 单条批次（顺序排在后面）。`store::attachment::batches` 的「动图夹在两张图片之间被跳过」
fn build_send_plan(items: &[AttachmentItem], text: &str) -> Vec<SendChunk> {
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
    indexes
        .iter()
        .enumerate()
        .map(|(order, batch)| build_chunk(items, batch, if order == 0 { text } else { "" }, order))
        .collect()
}

/// 一批附件 → 一个发送动作。
///
/// 描述规则：本批正文挂到**第一条有描述的附件**上；
/// 都没有描述时挂到第一条。其余附件只带自己的描述。
fn build_chunk(items: &[AttachmentItem], batch: &[usize], text: &str, order: usize) -> SendChunk {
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
            join_caption(own, text.trim())
        } else {
            own.to_string()
        };
        let item = &items[*index];
        // 相册「文件组」里的音乐改按文档发。
        // 单条音乐仍是 inputMessageAudio，保留音乐展示。
        // 判定是**批次级**的：TDLib 相册要求同批同类型，只有本批同时含文档时才改写身份。
        // 用户选 2 首歌收到 2 个文件。
        let send_as_document = album
            && item.kind.needs_document_in_album()
            && crate::store::attachment::album_must_send_as_document(items, batch);
        contents.push(attachment_content(item, &caption, send_as_document));
    }
    SendChunk {
        key: order.to_string(),
        album,
        contents,
    }
}

/// 附件自己的描述 + 草稿正文 → 最终 caption（空的不留空行）。
fn join_caption(own: &str, text: &str) -> String {
    match (own.is_empty(), text.is_empty()) {
        (true, false) => text.to_string(),
        (false, true) => own.to_string(),
        (false, false) => format!("{own}\n{text}"),
        (true, true) => String::new(),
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
            poll_option_id: String::new(),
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

impl App {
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
            crate::tdlib::api::td_api::get_message_available_reactions(chat_id, message_id, 16)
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
            crate::ui::components::toast::error(crate::i18n::tr_own("此会话不能引用消息"));
            return;
        }
        self.composer_cancel_edit();
        self.chat_actions.composer.reply_to = Some(message_id);
        self.chat_actions.composer.reply_quote = Some(ComposerQuote { text, position });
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
            self.chat_actions.composer.editing_backup = Some(ComposerBackup {
                draft: std::mem::take(&mut self.draft),
                emoji: std::mem::take(&mut self.draft_emoji_entities),
                formats: self.draft_formats.formats().to_vec(),
            });
        }
        self.draft_formats.clear();
        // 2) 预填正文 / 说明，并把基础格式（粗体 / 链接样式等）种回草稿格式状态。
        //    正文要同时留在草稿与 seed 里：提交时按两者差异平移实体，各持有一份。
        self.draft = text.clone();
        seed_draft_formats(&mut self.draft_formats, &self.draft, &entities);
        self.chat_actions.composer.editing = Some(message_id);
        self.chat_actions.composer.editing_target = Some(target);
        self.chat_actions.composer.editing_seed = Some(ComposerEditSeed { text, entities });
        self.chat_actions.composer.reply_to = None;
        self.chat_actions.composer.reply_quote = None;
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

    /// 编辑提交时的实体：草稿格式（用户改过的）+ 原消息里草稿表达不了的实体
    /// （链接 / 自定义 emoji），后者按正文差异平移后原样带回。
    fn edit_entities_json(&self) -> Vec<Value> {
        let mut entities = self.draft_entities_json();
        if let Some(seed) = &self.chat_actions.composer.editing_seed {
            for entity in
                crate::store::message::shift_entities(&seed.entities, &seed.text, &self.draft)
            {
                // 基础格式已由草稿格式重建，不重复添加。
                if draft_format_kind(&entity.kind).is_some() {
                    continue;
                }
                let Some(json) = store_entity_json(&entity) else {
                    continue;
                };
                let duplicate = entities.iter().any(|existing| {
                    existing.get("offset") == json.get("offset")
                        && existing.get("length") == json.get("length")
                        && existing.pointer("/type/@type") == json.pointer("/type/@type")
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

    /// 删除弹窗是否显示「也为对方删除」：
    /// 只有私聊 / 普通群（含超级群）且所有消息都可 revoke 时才为真；
    /// 「我的收藏」（Saved）与频道永不显示。
    fn delete_revoke_allowed(kind: crate::store::models::ChatKind, all_can_revoke: bool) -> bool {
        all_can_revoke
            && matches!(
                kind,
                crate::store::models::ChatKind::Private
                    | crate::store::models::ChatKind::Bot
                    | crate::store::models::ChatKind::Secret
                    | crate::store::models::ChatKind::Group
            )
    }

    /// 删除前先查 `getMessageProperties`。
    /// 属性决定弹窗里是否显示「也为对方删除」开关；请求失败或超时也照常弹删除框，
    /// 只是不显示该开关，不会卡住用户操作。
    pub(crate) fn request_delete_properties(&mut self, ids: Vec<i64>) {
        let mut ids = ids;
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return;
        }
        if self.mock {
            // demo / 测试构建没有 TDLib：私聊默认允许 revoke，方便界面验收。
            let can_revoke = self
                .chat_by_id(self.selected_chat.unwrap_or(0))
                .is_some_and(|chat| matches!(chat.kind, crate::store::models::ChatKind::Private));
            self.p0_ui.open_delete(ids, can_revoke);
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        let generation = self
            .delete_properties_pending
            .as_ref()
            .map(|(_, generation, _, _)| generation.wrapping_add(1))
            .unwrap_or(1);
        self.delete_properties_pending = Some((
            chat_id,
            generation,
            ids.clone(),
            std::collections::HashMap::new(),
        ));
        // 逐条请求（TDLib getMessageProperties 只接受单个 message_id），带同一 generation 前缀。
        let mut queued = 0;
        for id in &ids {
            let extra = format!("delete_props:{chat_id}:{generation}:{id}");
            if self.queue.push(
                extra.clone(),
                Priority::High,
                td::get_message_properties(chat_id, *id).with_extra(&extra),
            ) {
                queued += 1;
            }
        }
        if queued == 0 {
            // 队列满 / 全部入队失败：不能让删除操作卡死，按不可 revoke 直接弹窗。
            self.delete_properties_pending = None;
            self.p0_ui.open_delete(ids, false);
        }
    }

    pub(crate) fn delete_message(&mut self, message_id: i64, revoke: bool) {
        self.delete_message_ids(vec![message_id], revoke);
    }

    fn delete_message_ids(&mut self, ids: Vec<i64>, revoke: bool) {
        if ids.is_empty() {
            return;
        }
        if self.mock {
            self.messages.retain(|message| !ids.contains(&message.id));
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        let _ = self.queue.push(
            format!(
                "p0_delete:{chat_id}:{revoke}:{}",
                ids.iter()
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Priority::High,
            td::delete_messages(chat_id, ids, revoke),
        );
    }

    pub(crate) fn edit_message_text(
        &mut self,
        message_id: i64,
        text: String,
        entities: Vec<td::TextEntity>,
    ) {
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
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        let _ = self.queue.push(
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
        );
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
    ) {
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
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        let mut request = td::edit_message_caption(chat_id, message_id, show_caption_above_media);
        // 空说明 = 移除说明：不设 caption 字段（TDLib 默认 null）。
        if !caption.trim().is_empty() {
            request = request.caption(formatted(&caption, entities));
        }
        let _ = self.queue.push(
            format!("p0_edit_caption:{chat_id}:{message_id}"),
            Priority::High,
            request,
        );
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

    /// 带发送选项的转发（分享弹窗的静默 / 复制 / 隐藏图注 / 定时）。
    fn forward_messages_with(
        &mut self,
        to_chat_id: i64,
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
        let _ = self.queue.push(
            format!(
                "p0_forward:{from_chat_id}:{to_chat_id}:{}",
                ids.iter()
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Priority::High,
            td::forward_messages(
                to_chat_id,
                from_chat_id,
                ids,
                options.send_copy,
                options.remove_captions,
            )
            .options(share_send_options(options, schedule)),
        );
    }

    /// 分享弹窗的评论：先把评论作为一条普通消息发到目标会话，再转发消息
    /// IsCommentEnabled 时
    /// 先 `SendMessage(InputMessageText)`，随后 `ForwardMessages`）。
    pub(crate) fn send_share_comment(
        &mut self,
        chat_id: i64,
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
        let _ = self.queue.push(
            format!("p0_share_comment:{chat_id}:{}", unix_now()),
            Priority::High,
            td::send_message(chat_id, content).options(share_send_options(options, schedule)),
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
                crate::i18n::tr("ChannelCantSendMessage", "抱歉，您无法发送消息到此频道。")
            } else {
                crate::i18n::tr("GlobalSendMessageRestricted", "此群组不允许发送消息。")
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
        for chat_id in &chat_ids {
            self.send_share_comment(*chat_id, comment, options, schedule);
            self.forward_messages_with(*chat_id, message_ids.to_vec(), options, schedule);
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
                    "消息已转发到 **我的收藏**。",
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
            let title = chat.map(|chat| chat.title.as_str()).unwrap_or("对话");
            crate::i18n::tr(key, own).replace("{0}", title)
        } else {
            crate::i18n::tr("FwdMessagesToManyChats", "消息已转发至 **{0} 组聊天**。")
                .replace("{0}", &chat_ids.len().to_string())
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
    /// 提供方：默认 Telegram 官方 `translateMessageText`；只有用户在
    /// 设置 → 翻译 →「右键翻译提供方」里显式选了 AI 才走 AI 供应商。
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
        match translate_provider_for(self.settings.net_extra.provider_message) {
            TranslateProvider::Ai => self.ai_translate_message(message_id),
            TranslateProvider::Telegram => {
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
    ) {
        if !text.trim().is_empty() {
            crate::ui::pages::message::translation::note_success(message_id);
            self.chat_actions
                .translated
                .insert((chat_id, message_id), text);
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
                        "TDLib 返回空译文（target={target}，原文 {source_len} 字）",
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
            crate::ui::components::toast::info(crate::i18n::tr_own("这条语音太长了，无法转成文字"));
        } else {
            crate::ui::components::toast::error(crate::i18n::tr_own("语音识别失败，请稍后重试"));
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
                crate::ui::components::toast::error(crate::i18n::tr_own(
                    "语音识别失败，请稍后重试",
                ));
            }
            SpeechRecognition::None => {}
        }
    }

    pub(crate) fn send_composer_message(&mut self) {
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        // 受管理的频道私信群：没有选中话题时不开放发送。
        if self.dm_topic_send_blocked() {
            crate::ui::components::toast::warning(crate::i18n::web(
                "chat.selectDmTopic",
                "请选择一个话题",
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
                    "编辑消息只能替换 1 个附件，其余 {} 个附件仍保留在输入区",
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
                    let caption = join_caption(item.caption.trim(), text.trim());
                    let key = format!("p0_edit_media:{chat_id}:{message_id}");
                    if !self.queue.push(
                        key.clone(),
                        Priority::High,
                        td::edit_message_media(
                            chat_id,
                            message_id,
                            attachment_content(item, &caption, false),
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
                self.edit_message_caption(message_id, text, entities, show_above);
            } else if text.trim().is_empty() {
                // 正文不能为空，这里不替用户删消息。
                crate::ui::components::toast::warning(crate::i18n::tr(
                    "EditMessageEmptyText",
                    "消息正文不能为空",
                ));
                return;
            } else {
                self.edit_message_text(message_id, text, entities);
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
                            "附件".to_string()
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
                sender: "我".to_owned(),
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
            return;
        }

        let options = send_options(&self.chat_actions.composer);
        let reply = reply_to(&self.chat_actions.composer);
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
            for (order, chunk) in build_send_plan(&items, &text).into_iter().enumerate() {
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
            .is_some_and(|(c, g, _, _)| *c == chat_id && *g == generation);
        if !matches {
            return;
        }
        let can_delete_for_all = update
            .get("can_be_deleted_for_all_users")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some((_, _, _, results)) = self.delete_properties_pending.as_mut() {
            results.insert(message_id, can_delete_for_all);
        }
        // 上面用 as_mut() 判过 pending 存在：拿不到就直接返回（H12）。
        let Some((_, _, ids, results)) = self.delete_properties_pending.take() else {
            return;
        };
        // 只有全部消息都能 revoke 时才显示开关（`All()` 判定）。
        let all_can_revoke = !ids.is_empty()
            && ids
                .iter()
                .all(|id| results.get(id).copied().unwrap_or(false));
        let chat_kind = self
            .chat_by_id(chat_id)
            .map(|chat| chat.kind)
            .unwrap_or(crate::store::models::ChatKind::Private);
        // 只有私聊 / 普通群（含超级群）显示 revoke
        // 频道与「我的收藏」（Saved）永不显示。
        let can_revoke = Self::delete_revoke_allowed(chat_kind, all_can_revoke);
        self.p0_ui.open_delete(ids, can_revoke);
    }

    pub(crate) fn on_p0_response(&mut self, kind: &str, extra: &str, update: &Value) -> bool {
        // 机器人「添加到群组或频道」：成功 toast + 关弹窗，error 同一条路径 toast + 日志。
        // key 语义见 src/app/bot_add.rs。
        if extra.starts_with("profile:act:add_bot:") {
            self.on_bot_add_response(kind, extra, update);
            return true;
        }
        // 陌生人操作栏：添加联系人 / 屏蔽 / 关闭。
        if extra.starts_with("p0_stranger_add_contact:")
            || extra.starts_with("p0_stranger_block:")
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
        {
            self.handle_wallpaper_library_response(extra, update);
            return true;
        }
        if extra.starts_with("delete_props:") {
            self.on_delete_properties_response(extra, update);
            return true;
        }
        if extra.starts_with("msg_link:") && kind == "messageLink" {
            // "复制链接"必须真的写剪贴板（V2：按钮做它名字说的事）。
            // on_p0_response 拿不到 egui Context，入队后由下一帧的 flush 统一复制。
            if let Some(link) = update.get("link").and_then(Value::as_str) {
                self.clipboard_pending.push(link.to_string());
                crate::ui::components::toast::success("已复制消息链接");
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
                .unwrap_or("未知");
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
            if let Some(chat_id) = chat_id {
                self.message_reactions_requested.remove(&chat_id);
                // 解析集中在 `AvailableReactions::from_json`（含 allow_custom_emoji）：
                // 回应栏取前 6 个，选择器用完整集合与自定义权限。
                self.message_reactions_available.insert(
                    chat_id,
                    crate::store::permissions::AvailableReactions::from_json(update),
                );
            }
            return true;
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
                self.ai_auto_translate_set(chat_id, message_id, text);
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
                self.finish_message_translation(chat_id, message_id, text);
            }
            return true;
        }
        self.on_p0_ext_response(kind, extra, update)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn quote_reply_carries_input_text_quote() {
        let state = ComposerState {
            reply_to: Some(42),
            reply_quote: Some(ComposerQuote {
                text: "world".to_string(),
                position: 6,
            }),
            ..ComposerState::default()
        };
        let reply = reply_to(&state).expect("回复目标");
        match reply {
            td::InputMessageReplyTo::inputMessageReplyToMessage {
                message_id,
                quote:
                    Some(td::InputTextQuote::inputTextQuote {
                        text: td::FormattedText::formattedText { text, .. },
                        position,
                        ..
                    }),
                ..
            } => {
                assert_eq!(message_id, 42);
                assert_eq!(text, "world");
                assert_eq!(position, 6);
            }
            other => panic!("应携带手选引用，实际 {other:?}"),
        }
    }

    #[test]
    fn plain_reply_has_no_quote() {
        let state = ComposerState {
            reply_to: Some(42),
            ..ComposerState::default()
        };
        match reply_to(&state).expect("回复目标") {
            td::InputMessageReplyTo::inputMessageReplyToMessage { quote, .. } => {
                assert!(quote.is_none());
            }
            other => panic!("应是同会话回复，实际 {other:?}"),
        }
    }

    #[test]
    fn translate_provider_defaults_to_telegram() {
        // 默认（0）与所有非 3 的值都走 Telegram 官方接口；只有用户显式选 AI（3）才走 AI。
        for value in [0usize, 1, 2, 4, 99] {
            assert_eq!(translate_provider_for(value), TranslateProvider::Telegram);
        }
        assert_eq!(translate_provider_for(3), TranslateProvider::Ai);
    }

    #[test]
    fn translate_extra_parses_chat_and_message() {
        assert_eq!(parse_translate_extra("p0_translate:12:34"), Some((12, 34)));
        // 新格式带目标语言：解析只看前两段，目标语言变更不影响回包匹配。
        assert_eq!(
            parse_translate_extra("p0_translate:12:34:zh-CN"),
            Some((12, 34))
        );
        assert_eq!(parse_translate_extra("p0_translate:12"), None);
        assert_eq!(parse_translate_extra("p0_translate:x:34"), None);
        // 全部翻译（p0_translate_auto:）不能被当成右键翻译的回包。
        assert_eq!(parse_translate_extra("p0_translate_auto:12:34"), None);
    }

    /// 右键翻译回包是 TDLib `formattedText`（`text` 字段本身就是字符串），
    /// 必须从根字段取正文，并让请求状态退出 pending。
    #[test]
    fn translate_response_reads_formatted_text_body() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        app.handle_update(json!({
            "@type": "formattedText",
            "text": "你好，世界",
            "entities": [],
            "@extra": "p0_translate:7:42:zh-CN"
        }));
        assert_eq!(
            app.chat_actions
                .translated
                .get(&(7, 42))
                .map(String::as_str),
            Some("你好，世界"),
            "translateMessageText 回包的正文在 text 字段本身"
        );
        assert!(!crate::ui::pages::message::translation::is_pending(42));
    }

    /// 识别结果随 updateMessageContent 推回来：文本要落进消息模型，并收起「识别中」。
    #[test]
    fn speech_recognition_update_lands_on_the_message() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        app.messages = vec![crate::store::models::MessageView {
            id: 42,
            content: MessageContent::Voice(crate::store::message::VoiceItem {
                duration: 3,
                ..Default::default()
            }),
            ..Default::default()
        }];
        crate::ui::pages::message::voice::begin_recognition(42);
        app.handle_update(json!({
            "@type": "updateMessageContent",
            "chat_id": 7,
            "message_id": 42,
            "new_content": {
                "@type": "messageVoiceNote",
                "is_listened": false,
                "voice_note": {
                    "@type": "voiceNote",
                    "duration": 3,
                    "waveform": "",
                    "mime_type": "audio/ogg",
                    "speech_recognition_result": {
                        "@type": "speechRecognitionResultText",
                        "text": "你好，世界"
                    },
                    "voice": {"@type": "file", "id": 9, "size": 1, "expected_size": 1}
                }
            }
        }));
        assert!(
            !crate::ui::pages::message::voice::recognition_pending(42),
            "拿到文本要收起识别中"
        );
        let transcript = app
            .messages
            .iter()
            .find(|message| message.id == 42)
            .and_then(crate::store::message::message_transcript);
        assert_eq!(transcript, Some("你好，世界"));
    }

    /// recognizeSpeech 的错误回包：不能一直转圈，必须清掉识别中（toast + 日志见实现）。
    #[test]
    fn speech_error_response_clears_pending() {
        let mut app = App::new_headless();
        app.mock = false;
        crate::ui::pages::message::voice::begin_recognition(43);
        app.handle_update(json!({
            "@type": "error",
            "code": 400,
            "message": "PREMIUM_ACCOUNT_REQUIRED",
            "@extra": "msg_speech:7:43"
        }));
        assert!(
            !crate::ui::pages::message::voice::recognition_pending(43),
            "错误回包要收起识别中"
        );
    }

    /// 会话翻译栏（全部翻译）走同一个回包形状：正文与完成状态必须一起落到消息。
    #[test]
    fn auto_translate_response_reads_formatted_text_body() {
        let mut app = App::new_headless();
        app.mock = false;
        app.handle_update(json!({
            "@type": "formattedText",
            "text": "Hello",
            "entities": [],
            "@extra": "p0_translate_auto:7:43"
        }));
        assert_eq!(
            app.chat_actions
                .translated
                .get(&(7, 43))
                .map(String::as_str),
            Some("Hello")
        );
        assert!(app.chat_actions.translated_auto.contains(&(7, 43)));
        assert!(!app.ai.auto_tr_pending.contains(&(7, 43)));
    }

    fn text_bubble(id: i64, text: &str) -> crate::store::models::MessageView {
        crate::store::models::MessageView {
            id,
            content: MessageContent::Text(TextContent {
                text: text.to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn media_bubble(id: i64, caption: &str, album_id: i64) -> crate::store::models::MessageView {
        crate::store::models::MessageView {
            id,
            album_id,
            content: MessageContent::Media(crate::store::message::MediaContent {
                caption: caption.to_string(),
                album_id,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn translate_text_extraction_covers_text_media_album_and_stickers() {
        // 纯文本：取正文（去首尾空白）。
        let text = text_bubble(1, " hello ");
        assert_eq!(
            message_text_for_translation(std::slice::from_ref(&text), 1),
            "hello"
        );
        // 带 caption 的图片：取 caption，不取文件名 / 预览。
        let photo = media_bubble(2, "photo caption", 0);
        assert_eq!(
            message_text_for_translation(std::slice::from_ref(&photo), 2),
            "photo caption"
        );
        // 相册：caption 只挂在其中一条，右键组内任意一张都拿到整组 caption。
        let album = vec![
            media_bubble(3, "", 77),
            media_bubble(4, "album caption", 77),
        ];
        assert_eq!(message_text_for_translation(&album, 3), "album caption");
        assert_eq!(message_text_for_translation(&album, 4), "album caption");
        // 文档 / 音频：取 caption，不是 plain_text() 给的文件名。
        let mut file = crate::store::models::MessageView {
            id: 5,
            content: MessageContent::File(crate::store::message::FileItem {
                name: "report.pdf".to_string(),
                caption: "doc caption".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            message_text_for_translation(std::slice::from_ref(&file), 5),
            "doc caption"
        );
        // 没有 caption 的文件只返回空（不能把文件名当正文去翻）。
        if let MessageContent::File(item) = &mut file.content {
            item.caption.clear();
        }
        assert!(message_text_for_translation(std::slice::from_ref(&file), 5).is_empty());
        // 无文本贴纸：空。
        let sticker = crate::store::models::MessageView {
            id: 6,
            content: MessageContent::Sticker(Default::default()),
            ..Default::default()
        };
        assert!(message_text_for_translation(std::slice::from_ref(&sticker), 6).is_empty());
        // 不存在的消息 id：空，不能 panic。
        assert!(message_text_for_translation(&album, 999).is_empty());
    }

    #[test]
    fn delete_revoke_hidden_for_saved_and_channel() {
        use crate::store::models::ChatKind;
        // 截图里的场景：我的收藏即使消息可 revoke，也不显示「也为对方删除」。
        assert!(!App::delete_revoke_allowed(ChatKind::Saved, true));
        assert!(!App::delete_revoke_allowed(ChatKind::Channel, true));
        // 私聊 / 普通群在全部消息可 revoke 时显示。
        assert!(App::delete_revoke_allowed(ChatKind::Private, true));
        assert!(App::delete_revoke_allowed(ChatKind::Group, true));
        // 任一消息不可 revoke 就不显示。
        assert!(!App::delete_revoke_allowed(ChatKind::Private, false));
    }

    fn attachment(kind: AttachmentKind, name: &str) -> AttachmentItem {
        AttachmentItem {
            path: PathBuf::from(name),
            name: name.to_string(),
            kind,
            ..AttachmentItem::default()
        }
    }

    fn content_types(chunk: &SendChunk) -> Vec<String> {
        chunk
            .contents
            .iter()
            .filter_map(|content| {
                serde_json::to_value(content)
                    .ok()
                    .and_then(|value| value["@type"].as_str().map(str::to_string))
            })
            .collect()
    }

    /// 允许侧：图片 + 视频同属一个相册（attachmentSend 的分组）。
    #[test]
    fn send_plan_keeps_photo_and_video_in_one_album() {
        let items = vec![
            attachment(AttachmentKind::Photo, "a.png"),
            attachment(AttachmentKind::Video, "b.mp4"),
        ];
        let plan = build_send_plan(&items, "");
        assert_eq!(plan.len(), 1);
        assert!(plan[0].album, "两条媒体应走 sendMessageAlbum");
        assert_eq!(
            content_types(&plan[0]),
            vec!["inputMessagePhoto", "inputMessageVideo"]
        );
    }

    /// 文件组：文档 + 音乐进同一个相册，且组里的音乐按文档身份发送
    /// （TDLib 相册要求同类型，成组音频同样按文档身份发送）。
    #[test]
    fn send_plan_groups_documents_with_audio_as_documents() {
        let items = vec![
            attachment(AttachmentKind::Document, "a.pdf"),
            attachment(AttachmentKind::Audio, "b.mp3"),
            attachment(AttachmentKind::Document, "c.zip"),
        ];
        let plan = build_send_plan(&items, "");
        assert_eq!(plan.len(), 1, "文档与音乐应同属一个相册");
        assert!(plan[0].album);
        assert_eq!(content_types(&plan[0]), vec!["inputMessageDocument"; 3],);
    }

    /// 单条音乐不进相册：仍按 inputMessageAudio 发送，保留音乐展示。
    #[test]
    fn send_plan_keeps_single_audio_as_audio() {
        let plan = build_send_plan(&[attachment(AttachmentKind::Audio, "a.mp3")], "");
        assert_eq!(plan.len(), 1);
        assert!(!plan[0].album, "单条不该走群组发送");
        assert_eq!(content_types(&plan[0]), vec!["inputMessageAudio"]);
    }

    /// 纯音乐批次保留 inputMessageAudio：用户选 2 首歌应该收到 2 条可播放的音乐，
    #[test]
    fn send_plan_keeps_pure_audio_batch_as_audio() {
        let items = vec![
            attachment(AttachmentKind::Audio, "a.mp3"),
            attachment(AttachmentKind::Audio, "b.mp3"),
        ];
        let plan = build_send_plan(&items, "");
        assert_eq!(plan.len(), 1);
        assert!(plan[0].album, "两条音乐仍是一批（一条 sendMessageAlbum）");
        assert_eq!(
            content_types(&plan[0]),
            vec!["inputMessageAudio", "inputMessageAudio"],
            "纯音乐批次不能被改写成文档"
        );
    }

    /// 发送 key 必须唯一：同一秒内连点两次发送不能被 RequestQueue 去重丢掉。
    #[test]
    fn send_queue_keys_are_unique() {
        let first = send_queue_key(42);
        let second = send_queue_key(42);
        assert_ne!(first, second, "同一会话同一秒的两条发送 key 不能相同");
        assert!(first.starts_with("p0_send:42:"));
        assert!(second.starts_with("p0_send:42:"));

        let album_first = send_album_queue_key(42, "0");
        let album_second = send_album_queue_key(42, "0");
        assert_ne!(album_first, album_second, "相册批次 key 同样必须唯一");
        assert!(album_first.starts_with("p0_send_album:42:"));
    }

    /// 媒体组与文件组不能混在一个相册里（图片 + 视频一组，文档 + 音乐一组）。
    #[test]
    fn send_plan_never_mixes_media_with_files() {
        let items = vec![
            attachment(AttachmentKind::Photo, "a.png"),
            attachment(AttachmentKind::Video, "b.mp4"),
            attachment(AttachmentKind::Document, "c.pdf"),
            attachment(AttachmentKind::Audio, "d.mp3"),
        ];
        let plan = build_send_plan(&items, "");
        assert_eq!(plan.len(), 2, "媒体组与文件组必须分开");
        assert_eq!(
            content_types(&plan[0]),
            vec!["inputMessagePhoto", "inputMessageVideo"],
        );
        assert_eq!(
            content_types(&plan[1]),
            vec!["inputMessageDocument", "inputMessageDocument"],
            "文件组里的音乐按文档身份发送",
        );
    }

    /// 动图（Animation）单独一次 sendMessage、不进相册，也不能被分批逻辑漏掉。
    #[test]
    fn send_plan_sends_animation_separately() {
        let items = vec![
            attachment(AttachmentKind::Photo, "a.png"),
            attachment(AttachmentKind::Animation, "b.gif"),
            attachment(AttachmentKind::Photo, "c.png"),
        ];
        let plan = build_send_plan(&items, "");
        let total: usize = plan.iter().map(|chunk| chunk.contents.len()).sum();
        assert_eq!(total, 3, "相册分批不能漏掉夹在中间的动图");
        let animation = plan
            .iter()
            .find(|chunk| content_types(chunk) == vec!["inputMessageAnimation"])
            .expect("动图必须有自己的一次发送");
        assert!(!animation.album, "动图不能进相册");
    }

    /// 10 条上限：14 张图片 = 10 + 4 两批，任何一批都不超上限。
    #[test]
    fn send_plan_respects_album_limit() {
        let items: Vec<AttachmentItem> = (0..14)
            .map(|index| attachment(AttachmentKind::Photo, &format!("p{index}.png")))
            .collect();
        let plan = build_send_plan(&items, "");
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].contents.len(), 10);
        assert_eq!(plan[1].contents.len(), 4);
        assert!(plan
            .iter()
            .all(|chunk| chunk.contents.len() <= crate::store::attachment::ALBUM_MAX));
        assert!(plan.iter().all(|chunk| chunk.album), "两批都是相册");
    }

    /// 正文只挂一次：挂到第一条有描述的附件上，其他附件只带自己的描述。
    #[test]
    fn send_plan_attaches_caption_once() {
        let mut first = attachment(AttachmentKind::Photo, "a.png");
        let mut second = attachment(AttachmentKind::Photo, "b.png");
        first.caption = "  ".to_string();
        second.caption = "第二张的描述".to_string();
        let plan = build_send_plan(&[first, second], " 正文 ");
        let values: Vec<Value> = plan[0]
            .contents
            .iter()
            .map(|content| serde_json::to_value(content).unwrap())
            .collect();
        assert_eq!(values[0]["caption"]["text"], "");
        assert_eq!(values[1]["caption"]["text"], "第二张的描述\n正文");
        // 单条附件：自己的描述 + 正文合成一条 caption。
        let mut single = attachment(AttachmentKind::Document, "c.pdf");
        single.caption = "说明".to_string();
        let plan = build_send_plan(&[single], "正文");
        let value = serde_json::to_value(&plan[0].contents[0]).unwrap();
        assert_eq!(value["caption"]["text"], "说明\n正文");
    }

    #[test]
    fn attachment_uses_input_file_local() {
        let item = attachment(AttachmentKind::Photo, "a.png");
        let content = serde_json::to_value(attachment_content(&item, "caption", false)).unwrap();
        assert_eq!(content["@type"], "inputMessagePhoto");
        assert_eq!(content["photo"]["@type"], "inputPhoto");
        assert_eq!(content["photo"]["photo"]["@type"], "inputFileLocal");
        assert_eq!(content["caption"]["text"], "caption");
        assert_eq!(content["has_spoiler"], false);
    }

    /// 剧透只对图片 / 视频生效（文档即使标了 spoiler 也不带 has_spoiler 字段）。
    #[test]
    fn spoiler_only_applies_to_photo_and_video() {
        let mut photo = attachment(AttachmentKind::Photo, "a.png");
        photo.spoiler = true;
        let value = serde_json::to_value(attachment_content(&photo, "", false)).unwrap();
        assert_eq!(value["has_spoiler"], true);
        let mut video = attachment(AttachmentKind::Video, "a.mp4");
        video.spoiler = true;
        let value = serde_json::to_value(attachment_content(&video, "", false)).unwrap();
        assert_eq!(value["has_spoiler"], true);
        let mut document = attachment(AttachmentKind::Document, "a.pdf");
        document.spoiler = true;
        let value = serde_json::to_value(attachment_content(&document, "", false)).unwrap();
        assert_eq!(value["@type"], "inputMessageDocument");
        assert!(value.get("has_spoiler").is_none());
    }

    #[test]
    fn send_options_include_schedule_and_silent() {
        let state = ComposerState {
            disable_notification: true,
            scheduling_state: Some(json!({"@type":"messageSchedulingStateSendWhenOnline"})),
            ..Default::default()
        };
        let options = serde_json::to_value(send_options(&state)).unwrap();
        assert_eq!(options["disable_notification"], true);
        assert_eq!(
            options["scheduling_state"]["@type"],
            "messageSchedulingStateSendWhenOnline"
        );
    }
}
