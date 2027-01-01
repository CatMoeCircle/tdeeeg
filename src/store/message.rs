//! 消息模型：TDLib message 的瘦身视图 + 内容类型（对应MessageContent/* 的部件划分）。
//!
//! 与 models.rs 的分工：models.rs 管会话列表/联系人（ChatItem / ContactItem），
//! 这里管消息区（MessageView / MessageContent / Shape）。两者都从 TDLib JSON 直出。

use serde_json::Value;

use super::models::{content_text, AvatarPhoto, InlineKeyboardButton, UserInfo};
use std::collections::HashMap;
use std::path::PathBuf;

/// 消息行排版形态（决定外壳：气泡 / 无气泡媒体 / 独立无气泡 / 居中服务 / 满宽）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// 常规气泡（文本、文件、名片、投票、带文案的媒体等）
    Bubble,
    /// 无气泡媒体：图片/视频/动图没有 caption 时直接贴在消息流上
    Media,
    /// 独立无气泡：贴纸 / 动图表情 / 骰子 / 圆视频 / 位置
    Standalone,
    /// 居中服务消息：不占头像列，自成一组
    Centered,
    /// 满宽内容：HTML Widget
    FullWidth,
}

/// 媒体种类（单条媒体的 TDLib 类型归并）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaType {
    #[default]
    Photo,
    Video,
    Animation,
    Story,
    Paid,
}

/// 位置类消息的三种形态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocationKind {
    #[default]
    Location,
    LiveLocation,
    Venue,
}

/// 发送状态（状态行右侧的勾 / 加载 / 失败）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SendingState {
    #[default]
    Sent,
    Sending,
    Failed,
}

/// 能静态展示的预览媒体种类（决定是否叠播放标识）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LinkPreviewMediaKind {
    /// 照片 / 文章或 App 封面 / 会话头像。
    #[default]
    Photo,
    /// 视频（静态展示的是封面或 `video.thumbnail`）。
    Video,
    /// 动图（GIF / 无声循环视频，静态展示的是首帧缩略图）。
    Animation,
    /// 贴纸（动态贴纸 / TGS 都退回静态缩略图）。
    Sticker,
}

/// 文本消息的链接预览。
#[derive(Debug, Clone, Default)]
pub struct LinkPreview {
    pub site: String,
    pub title: String,
    /// 署名 / 作者（`linkPreviewOptions.author`）：标题下方画一行 12px 灰字。
    pub author: String,
    pub description: String,
    /// 预览目标地址（点击打开用）
    pub url: String,
    /// `instant_view_version`：> 0 表示这个链接有即时预览（1 / 2），0 = 没有。
    pub instant_view_version: i32,
    /// true = 预览在文本上方
    pub above_text: bool,
    /// WebPageContent 的小图（照片 / 视频封面 / 相册首图 / 贴纸缩略图）。
    ///
    /// `mini`（minithumbnail）在文件下载完成前先铺底，见 `ui::pages::message::media_cache`。
    pub photo: Option<super::models::AvatarPhoto>,
    /// 媒体种类：视频 / 动图 / 贴纸叠播放标识，照片不叠。
    pub media_kind: LinkPreviewMediaKind,
    /// 媒体原始宽（0 = TDLib 没给，界面按 4:3 兜底）。
    pub media_width: i32,
    /// 媒体原始高（0 = 同上）。
    pub media_height: i32,
    /// `show_large_media`：媒体占满卡片内容宽（大图），否则是右侧 64×64 缩略图。
    pub show_large_media: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextEntity {
    /// TDLib 实体类型名，如 textEntityTypeBold
    pub kind: String,
    pub offset: i32,
    pub length: i32,
    /// textEntityTypeTextUrl / textEntityTypeUrl 的目标地址（其它类型为空）
    pub url: String,
    /// textEntityTypeMentionName 里隐藏的用户 id（其它类型为 0）。
    pub user_id: i64,
    /// textEntityTypeCustomEmoji 的稳定 custom emoji id。
    pub custom_emoji_id: Option<i64>,
    /// textEntityTypeDateTime 的时间点（Unix 秒；其它类型为 0）。
    pub unix_time: i32,
    /// textEntityTypeDateTime 的显示格式；None = 保留原文（TDLib 的 null 语义）。
    pub date_formatting: Option<crate::data::text::DateFormatting>,
}

/// 文本消息。
#[derive(Debug, Clone, Default)]
pub struct TextContent {
    pub text: String,
    pub preview: Option<LinkPreview>,
    pub entities: Vec<TextEntity>,
}

/// TDLib `formattedText` 对象的正文。
///
/// `assets/td_api.tl:130`：`formattedText text:string entities:vector<textEntity>`——
/// `text` 本身就是字符串。只有「父对象里挂着一个 formattedText 子字段」时才该写
/// `/text/text`（如 `messageText.text`、`pollOption.text`）；`translateMessageText` /
/// `translateText` / `summarizeMessage` 这类回包**整体就是** formattedText，要直接取 `text`，
/// 再套一层就是空串（会被当成「空译文」判失败）。
pub fn formatted_text_body(value: &Value) -> &str {
    value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// 解析 TDLib `formattedText.entities` 数组（消息正文、资料简介共用）。
pub fn text_entities_from_json(value: Option<&Value>) -> Vec<TextEntity> {
    value
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(text_entity_from_json).collect())
        .unwrap_or_default()
}

fn text_entity_from_json(entity: &Value) -> Option<TextEntity> {
    let kind = entity
        .pointer("/type/@type")
        .and_then(Value::as_str)?
        .to_owned();
    Some(TextEntity {
        kind,
        offset: entity.get("offset").and_then(Value::as_i64)? as i32,
        length: entity.get("length").and_then(Value::as_i64)? as i32,
        // TDLib 的 textEntity 是 { offset, length, type }，url / user_id 都在 type 里；
        // 示例数据把 url 放在实体顶层，这里两种都接受。
        url: entity
            .pointer("/type/url")
            .and_then(Value::as_str)
            .or_else(|| entity.get("url").and_then(Value::as_str))
            .unwrap_or_default()
            .to_owned(),
        user_id: entity
            .pointer("/type/user_id")
            .and_then(crate::store::models::int_of)
            .or_else(|| entity.get("user_id").and_then(crate::store::models::int_of))
            .unwrap_or(0),
        custom_emoji_id: custom_emoji_id(entity),
        unix_time: entity
            .pointer("/type/unix_time")
            .and_then(crate::store::models::int_of)
            .unwrap_or(0) as i32,
        date_formatting: date_formatting_of(entity.pointer("/type/formatting_type")),
    })
}

/// 解析 TDLib `DateTimeFormattingType`（null = 不改原文）。
fn date_formatting_of(value: Option<&Value>) -> Option<crate::data::text::DateFormatting> {
    use crate::data::text::DateFormatting;
    let value = value?;
    match value.get("@type").and_then(Value::as_str)? {
        "dateTimeFormattingTypeRelative" => Some(DateFormatting::Relative),
        "dateTimeFormattingTypeAbsolute" => Some(DateFormatting::Absolute {
            time: date_part(value.get("time_precision")),
            date: date_part(value.get("date_precision")),
            day_of_week: value
                .get("show_day_of_week")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }),
        _ => None,
    }
}

fn date_part(value: Option<&Value>) -> crate::data::text::DatePart {
    use crate::data::text::DatePart;
    match value.and_then(|v| v.get("@type")).and_then(Value::as_str) {
        Some("dateTimePartPrecisionShort") => DatePart::Short,
        Some("dateTimePartPrecisionLong") => DatePart::Long,
        _ => DatePart::None,
    }
}

/// TDLib 的 UTF-16 offset（实体 offset / length 的单位）→ 同文本的 UTF-8 byte 下标。
///
/// 越界 / 落在代理对中间返回 `None`：宁可少一条实体，也不要发出越界下标。
pub fn utf16_offset_to_byte(text: &str, units: i32) -> Option<usize> {
    if units < 0 {
        return None;
    }
    if units == 0 {
        return Some(0);
    }
    let mut acc = 0i32;
    for (byte, ch) in text.char_indices() {
        acc += ch.len_utf16() as i32;
        if acc == units {
            return Some(byte + ch.len_utf8());
        }
        if acc > units {
            return None;
        }
    }
    None
}

/// 把 TDLib 实体按「旧文本 → 新文本」的差异重定位（offset / length 都是 UTF-16 单位）。
///
/// 编辑消息时用户会改动正文，实体下标必须跟着走，否则 TDLib 会收到越界实体（被丢弃）。
/// 无法安全定位（跨过改动区间且两端都无效）的实体直接丢弃。
pub fn shift_entities(entities: &[TextEntity], old: &str, new: &str) -> Vec<TextEntity> {
    if old == new {
        return entities.to_vec();
    }
    let edit = crate::store::draft_format::common_edit(old, new);
    let shift = |byte: usize| (byte as isize + edit.delta()).max(0) as usize;
    entities
        .iter()
        .filter_map(|entity| {
            let start = utf16_offset_to_byte(old, entity.offset)?;
            let end = utf16_offset_to_byte(old, entity.offset.checked_add(entity.length)?)?;
            let (new_start, new_end) = if end <= edit.prefix {
                (start, end)
            } else if start >= edit.old_end {
                (shift(start), shift(end))
            } else {
                // 与改动区间相交：两端保留，中间被替换的文本跟着变长 / 变短。
                let new_start = if start <= edit.prefix {
                    start
                } else {
                    edit.new_end
                };
                let new_end = if end >= edit.old_end {
                    shift(end)
                } else {
                    edit.prefix
                };
                (new_start, new_end)
            };
            if new_start >= new_end || new_end > new.len() {
                return None;
            }
            if !new.is_char_boundary(new_start) || !new.is_char_boundary(new_end) {
                return None;
            }
            Some(TextEntity {
                offset: crate::store::draft_format::utf16_len(&new[..new_start]),
                length: crate::store::draft_format::utf16_len(&new[new_start..new_end]),
                ..entity.clone()
            })
        })
        .collect()
}

#[cfg(test)]
mod unread_prompt_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unread_reactions_parse_types_and_sender() {
        let users = HashMap::new();
        let parsed = unread_reactions_from_tdlib_json(
            Some(&json!([
                {
                    "@type": "unreadReaction",
                    "type": {"@type": "reactionTypeEmoji", "emoji": "👍"},
                    "sender_id": {"@type": "messageSenderUser", "user_id": 42},
                    "is_big": false
                },
                {
                    "@type": "unreadReaction",
                    "type": {"@type": "reactionTypeCustomEmoji", "custom_emoji_id": "9001"},
                    "sender_id": {"@type": "messageSenderChat", "chat_id": 100123},
                    "is_big": true
                },
                {
                    "@type": "unreadReaction",
                    "type": {"@type": "reactionTypePaid"},
                    "sender_id": {"@type": "messageSenderUser", "user_id": 7},
                    "is_big": true
                }
            ])),
            &users,
        );
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].emoji, "👍");
        assert_eq!(parsed[0].count, 1);
        assert_eq!(parsed[0].recent_senders, vec![42]);
        assert_eq!(parsed[1].custom_emoji_id, Some(9001));
        assert_eq!(parsed[1].recent_senders, vec![-100123]);
        assert_eq!(parsed[2].emoji, "⭐");
        assert!(parsed[2].paid);
    }

    #[test]
    fn message_parses_unread_mention_and_reactions() {
        let value = json!({
            "id": 77,
            "chat_id": 9,
            "date": 1,
            "is_outgoing": false,
            "sender_id": {"@type": "messageSenderUser", "user_id": 5},
            "contains_unread_mention": true,
            "unread_reactions": [{
                "@type": "unreadReaction",
                "type": {"@type": "reactionTypeEmoji", "emoji": "🔥"},
                "sender_id": {"@type": "messageSenderUser", "user_id": 8},
                "is_big": false
            }],
            "content": {
                "@type": "messageText",
                "text": {"@type": "formattedText", "text": "hi", "entities": []}
            }
        });
        let message = message_from_json(&value, &HashMap::new());
        assert!(message.contains_unread_mention);
        assert_eq!(message.unread_reactions.len(), 1);
        assert_eq!(message.unread_reactions[0].emoji, "🔥");
    }
}

/// 把日期实体覆盖的正文替换成按 `formatting_type` 算出的显示文本，并同步其它实体的偏移。
///
/// TDLib 的语义：`formatting_type` 非 null 时正文只是占位符，显示文本要按 `unix_time` +
/// 精度重算（相对时间随当前时间变化）；null 时保留原文不动。
pub fn normalize_date_entities(text: &mut String, entities: &mut [TextEntity]) {
    if entities.is_empty() || text.is_empty() {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let chars: Vec<char> = text.chars().collect();
    // char 下标 → UTF-16 offset（TDLib 实体的单位）。
    let mut u16_at: Vec<usize> = Vec::with_capacity(chars.len() + 1);
    let mut acc = 0usize;
    for c in &chars {
        u16_at.push(acc);
        acc += c.len_utf16();
    }
    u16_at.push(acc);
    let char_index = |off: usize| -> usize {
        match u16_at.binary_search(&off) {
            Ok(i) => i,
            Err(i) => i.min(chars.len()),
        }
    };
    // 需要替换的日期实体（按起始 char 排序；TDLib 保证实体互不交叉）。
    let mut reps: Vec<(usize, usize, String)> = Vec::new();
    for entity in entities.iter() {
        if entity.kind != "textEntityTypeDateTime" || entity.unix_time <= 0 {
            continue;
        }
        let Some(formatting) = entity.date_formatting else {
            continue;
        };
        let start_u16 = entity.offset.max(0) as usize;
        let end_u16 = start_u16.saturating_add(entity.length.max(0) as usize);
        let (start, end) = (char_index(start_u16), char_index(end_u16));
        if start >= end {
            continue;
        }
        reps.push((
            start,
            end,
            crate::data::text::date_entity_text(entity.unix_time as i64, formatting, now),
        ));
    }
    if reps.is_empty() {
        return;
    }
    reps.sort_by_key(|(start, _, _)| *start);

    // 重建文本，同时记下「旧 char 边界 → 新 char 下标」。
    let mut map = vec![0usize; chars.len() + 1];
    let mut out = String::new();
    let mut new_chars = 0usize;
    let mut index = 0usize;
    let mut rep = 0usize;
    while index < chars.len() {
        if rep < reps.len() && reps[rep].0 == index {
            let (start, end, replacement) = &reps[rep];
            for slot in map.iter_mut().take(*end + 1).skip(*start) {
                *slot = new_chars;
            }
            out.push_str(replacement);
            new_chars += replacement.chars().count();
            map[*end] = new_chars;
            index = *end;
            rep += 1;
            continue;
        }
        map[index] = new_chars;
        out.push(chars[index]);
        new_chars += 1;
        index += 1;
    }
    map[chars.len()] = new_chars;

    // 新 char 下标 → 新 UTF-16 offset。
    let mut new_u16: Vec<usize> = Vec::with_capacity(new_chars + 1);
    let mut offset = 0usize;
    for c in out.chars() {
        new_u16.push(offset);
        offset += c.len_utf16();
    }
    new_u16.push(offset);

    for entity in entities.iter_mut() {
        let start_u16 = entity.offset.max(0) as usize;
        let end_u16 = start_u16.saturating_add(entity.length.max(0) as usize);
        let start = map.get(char_index(start_u16)).copied().unwrap_or(new_chars);
        let end = map.get(char_index(end_u16)).copied().unwrap_or(new_chars);
        let new_start = new_u16.get(start).copied().unwrap_or(0);
        let new_end = new_u16.get(end).copied().unwrap_or(new_start);
        entity.offset = new_start as i32;
        entity.length = new_end.saturating_sub(new_start) as i32;
    }
    entities.sort_by_key(|entity| entity.offset);
    *text = out;
}

/// 视频消息里的一档重编码画质（TDLib `alternative_videos` / `AlternativeVideo`）。
///
/// 主文件是发送方原档（查看器里显示「原画」），这里只描述服务端额外转码的档位；
/// `file_id` 为 0 的档位（只有 HLS 描述、没有独立文件）无法走 TDLib Range，直接丢弃。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VideoAlternative {
    /// TDLib 的 alternative video id（用于去重；0 = 未提供）
    pub id: i64,
    pub width: i32,
    pub height: i32,
    /// TDLib codec 名（`h264` / `h265` / `av1` / `vp9`），空串表示未知。
    pub codec: String,
    /// 该档位视频文件的 TDLib file_id（0 = 不可播放）。
    pub file_id: i32,
    /// 该档位文件大小（字节）。
    pub file_size: i64,
}

/// 单条媒体（图片/视频/动图/动态/付费媒体）。相册由外壳按 album_id 分组。
#[derive(Debug, Clone)]
pub struct MediaContent {
    pub media: MediaType,
    /// 缩略图 / 原图句柄：`ui::components::avatars` 负责懒下载 + 贴图缓存（先在占位块上铺图，
    /// 图还没到时显示占位块）。
    pub photo: Option<super::models::AvatarPhoto>,
    /// 查看器用的大图句柄（图片才有：`photo.sizes` 里接近 1600 的一档）。
    /// 缩略图只有 640，全屏看会糊，所以单独留一份大图给查看器按需下载。
    pub photo_full: Option<super::models::AvatarPhoto>,
    /// 视频的可选画质（`video.alternative_videos`）；空 = 只有主文件一档。
    pub alternative_videos: Vec<VideoAlternative>,
    pub caption: String,
    /// caption 的 TDLib 实体（`content.caption.entities`）。
    ///
    /// 媒体说明文字和文本消息一样是 `formattedText`，实体里既有粗斜体 / 链接，
    /// 也有引用块和标签；丢掉实体会让引用块不画底色 / 竖条，标签也不是链接蓝。
    pub caption_entities: Vec<TextEntity>,
    /// 说明文字是否显示在媒体上方（TDLib `show_caption_above_media`）。
    ///
    /// 编辑说明时必须原样回传（`editMessageCaption` 的同名字段），否则「说明在上」
    /// 的照片一经编辑就被挪到下方。只有图片 / 视频 / 动图允许为真。
    pub show_caption_above_media: bool,
    pub width: i32,
    pub height: i32,
    pub duration: i32,
    pub file_name: String,
    pub file_size: i64,
    pub spoiler: bool,
    /// 相册分组 id；0 = 不参与相册
    pub album_id: i64,
    /// 本地文件路径（demo 用；真实媒体下载完成后由 TDLib 填）。
    pub local_path: Option<std::path::PathBuf>,
    /// 媒体文件的 TDLib file_id（视频/动图/文档）；0 = 没有可下载文件。
    pub file_id: i32,
    /// TDLib 的 `supports_streaming`（服务端声明可以边下边播）。
    pub supports_streaming: bool,
    /// MIME（`video/mp4` 等）：容器是 mp4/mov 时即使没声明 supports_streaming 也能流式。
    pub mime_type: String,
    /// 秘密聊天：一律整文件下载，不留缓存。
    pub secret: bool,
    /// `messageStory` 的故事引用与拉取结果；其它媒体类型恒为 None。
    pub story: Option<StoryMessage>,
}

/// `messageStory` 的发布者展示信息（App 从 chats / users 表回填）。
#[derive(Debug, Clone, Default)]
pub struct StoryPublisher {
    pub title: String,
    pub accent: u8,
    pub photo: Option<super::models::AvatarPhoto>,
    pub deleted: bool,
}

/// `messageStory` 消息卡片所需的全部数据。
#[derive(Debug, Clone, Default)]
pub struct StoryMessage {
    /// TDLib `messageStory.story_poster_chat_id`
    pub poster_chat_id: i64,
    /// TDLib `messageStory.story_id`
    pub story_id: i32,
    /// TDLib `messageStory.via_mention`：因被 @ 提及而自动转发
    pub via_mention: bool,
    /// getStory 拉取状态（按 story 缓存后回填到消息）。
    pub state: crate::store::stories::StoryCardState,
    /// getStory 回包解析出的完整故事（Ready 时才有）。
    pub item: Option<crate::store::stories::StoryItem>,
    /// 发布者头像 / 名字 / 配色（App 从 chats / users 表补全）。
    pub publisher: StoryPublisher,
}

/// 从消息内容取 `messageStory` 卡片数据；其它内容返回 None。
pub fn story_message_of(content: &MessageContent) -> Option<&StoryMessage> {
    match content {
        MessageContent::Media(media) => media.story.as_ref(),
        _ => None,
    }
}

impl Default for MediaContent {
    fn default() -> Self {
        Self {
            media: MediaType::Photo,
            photo: None,
            photo_full: None,
            alternative_videos: Vec::new(),
            caption: String::new(),
            caption_entities: Vec::new(),
            show_caption_above_media: false,
            width: 0,
            height: 0,
            duration: 0,
            file_name: String::new(),
            file_size: 0,
            spoiler: false,
            album_id: 0,
            local_path: None,
            file_id: 0,
            supports_streaming: false,
            mime_type: String::new(),
            secret: false,
            story: None,
        }
    }
}

impl MediaContent {
    /// 把按 story 缓存的拉取结果应用到消息内容上。
    ///
    /// 只改 `messageStory`：其它媒体类型没有 `story` 字段，调用后原样返回。
    /// 同时把封面 / 时长同步到媒体字段，供沿用同一套媒体数据读取方的路径使用。
    pub fn apply_story_card_entry(&mut self, entry: &crate::store::stories::StoryCardEntry) {
        let Some(story) = self.story.as_mut() else {
            return;
        };
        story.state = entry.state;
        // H11：消息快照要跨帧独立持有故事结果，而缓存还要继续给其它消息用；
        // StoryItem 是小结构（封面 / 时长 / 视频文件 id），按值复制到消息里。
        story.item = entry.item.clone();
        if let Some(item) = story.item.as_ref() {
            self.photo = item.photo.clone();
            self.duration = item.duration.round() as i32;
        } else {
            self.photo = None;
            self.duration = 0;
        }
        // 故事卡片固定 9:16；即使内容还没到也先给一个可解释的比例。
        self.width = 720;
        self.height = 1280;
    }
}

/// 贴纸文件格式（TDLib `sticker.format`）：决定用哪条渲染管线。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StickerFormat {
    /// 认不出的格式：按静态图片试一次，再退回缩略图。
    #[default]
    Unknown,
    /// `.tgs`（gzip 后的 Lottie JSON）：走 `UI 贴纸播放器` 播放。
    Tgs,
    /// 静态 WebP。
    Webp,
    /// WebM 视频贴纸：仓库没有视频解码依赖，只显示 TDLib 缩略图（静态帧）。
    Webm,
}

/// 贴纸 / 动图表情。
///
/// 显示所需的一切都在这里：尺寸、格式、整份贴纸文件（`file_id` + 已落盘路径）
/// 和 TDLib 缩略图。文件没落盘时由 `UI 贴纸媒体层` 按 `file_id`
/// 排队下载，下载完成后同一帧换成动画 / 静态图。
#[derive(Debug, Clone, Default)]
pub struct StickerItem {
    pub emoji: String,
    pub set_name: String,
    /// `sticker.set_id`：点击贴纸打开所属贴纸包详情时用；0 = 没有所属包。
    pub set_id: i64,
    pub width: i32,
    pub height: i32,
    pub animated: bool,
    pub format: StickerFormat,
    /// `sticker.sticker.id`（整份贴纸文件；0 = 没有可下载文件）。
    pub file_id: i32,
    /// 整份贴纸文件已完整落盘的本地路径（TDLib 缓存命中时直接有值）。
    pub local_path: Option<PathBuf>,
    /// `sticker.thumbnail.file`：下载完成前的静态预览（WebP，也可能是 JPEG）。
    pub thumbnail: Option<AvatarPhoto>,
    /// `full_type = stickerFullTypeCustomEmoji`（自定义 emoji 消息）。
    pub custom_emoji: bool,
}

/// 骰子 / 飞镖 / 老虎机等。
#[derive(Debug, Clone, Default)]
pub struct DiceItem {
    pub emoji: String,
    pub value: i32,
    /// `messageDice.initial_state`：掷出中的 TGS（普通骰子 / 老虎机五件套）。
    pub initial_state: Option<DiceState>,
    /// `messageDice.final_state`：服务端落定后的 TGS；结果到达前为 None。
    pub final_state: Option<DiceState>,
    /// 出结果时需要播放特效的帧号（来触发彩带，当前只保留字段）。
    pub success_animation_frame_number: i32,
}

/// 骰子的一种视觉状态。
#[derive(Debug, Clone)]
pub enum DiceState {
    /// 普通骰子 / 飞镖等：单张 TGS。
    Regular(StickerItem),
    /// 老虎机：背景 + 拉杆 + 三卷轴。
    SlotMachine(DiceSlotMachine),
}

#[derive(Debug, Clone, Default)]
pub struct DiceSlotMachine {
    pub background: StickerItem,
    pub lever: StickerItem,
    pub left_reel: StickerItem,
    pub center_reel: StickerItem,
    pub right_reel: StickerItem,
}

/// 语音条 / 圆视频（video note）共用。
#[derive(Debug, Clone, Default)]
pub struct VoiceItem {
    pub video_note: bool,
    pub duration: i32,
    /// 波形采样（0..31），空表示没有波形
    pub waveform: Vec<u8>,
    pub listened: bool,
    /// 识别文本（speechRecognitionResultText；空文本按「没识别到文字」处理）。
    pub transcript: Option<String>,
    /// 识别进行中（speechRecognitionResultPending）：气泡里显示「识别中…」。
    pub transcript_pending: bool,
    /// 圆视频整份文件（video_note.video.id）；普通语音条为 0。
    pub file_id: i32,
    /// 圆视频整份文件大小（字节）；普通语音条为 0。
    pub file_size: i64,
    /// 圆视频已完整落盘的本地路径（video_note.video.local，只在下载完成时有值）。
    pub local_path: Option<PathBuf>,
    /// 圆视频首帧封面（`video_note.thumbnail.file` + `minithumbnail`）。
    ///
    /// 视频还没下载完时消息里先铺这张图（圆形裁切），优先 thumbnail、其次
    /// minithumbnail；普通语音条为 None。
    pub thumb: Option<AvatarPhoto>,
}

/// 语音 / 圆视频的识别结果（TDLib speech_recognition_result）。
///
/// recognizeSpeech 只回 Ok，结果随 updateMessageContent 推回来，所以界面必须区分
/// 「识别中」与「识别完成」；空文本照实保留（= 没听出文字，与「还没识别」不是一回事）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SpeechRecognition {
    /// 没请求过识别，或服务端没给结果。
    #[default]
    None,
    /// 识别进行中（speechRecognitionResultPending）。
    Pending,
    /// 识别完成（speechRecognitionResultText）。
    Text(String),
    /// 识别失败（speechRecognitionResultError），带 TDLib 的错误说明。
    Error(String),
}

/// 解析 TDLib speech_recognition_result（语音条 / 圆视频共用）。
pub fn speech_recognition(content: &Value) -> SpeechRecognition {
    let Some(result) = content
        .pointer("/voice_note/speech_recognition_result")
        .or_else(|| content.pointer("/video_note/speech_recognition_result"))
    else {
        return SpeechRecognition::None;
    };
    match result.get("@type").and_then(Value::as_str) {
        Some("speechRecognitionResultText") => SpeechRecognition::Text(
            result
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        ),
        Some("speechRecognitionResultPending") => SpeechRecognition::Pending,
        Some("speechRecognitionResultError") => SpeechRecognition::Error(
            result
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string(),
        ),
        _ => SpeechRecognition::None,
    }
}

/// 内容里可显示的识别文本（识别中 / 失败 / 空文本 → None）。
pub fn speech_transcript(content: &Value) -> Option<String> {
    match speech_recognition(content) {
        SpeechRecognition::Text(text) if !text.trim().is_empty() => Some(text),
        _ => None,
    }
}

/// 内容里的识别是否进行中。
pub fn speech_pending(content: &Value) -> bool {
    matches!(speech_recognition(content), SpeechRecognition::Pending)
}

/// 一条消息显示用的识别文本（不是语音 / 圆视频、或还没有结果 → None）。
pub fn message_transcript(message: &MessageView) -> Option<&str> {
    match &message.content {
        MessageContent::Voice(item) => item
            .transcript
            .as_deref()
            .filter(|text| !text.trim().is_empty()),
        _ => None,
    }
}

/// 音频封面（TDLib §audio.album_cover_thumbnail§ / §album_cover_minithumbnail§）。
///
/// 消息音频卡、资料页共享音乐行、播放器都用它；没有内嵌封面时返回 None，
/// 由 UI 层走 iTunes Search 外部兜底（§ui::components::music_cover§）。
pub fn audio_cover_from_content(content: &Value) -> Option<AvatarPhoto> {
    thumbnail_cover(
        content,
        "/audio/album_cover_thumbnail",
        "/audio/album_cover_minithumbnail/data",
    )
}

fn thumbnail_cover(content: &Value, thumb_ptr: &str, mini_ptr: &str) -> Option<AvatarPhoto> {
    let thumb_holder = content.pointer(thumb_ptr);
    let mini_b64 = content.pointer(mini_ptr).and_then(Value::as_str);
    thumb_holder
        .and_then(|thumb| thumb.get("file"))
        .and_then(|file| AvatarPhoto::from_file(file, mini_b64))
        .or_else(|| {
            // thumbnail 里没有 file 时，可能直接带 sizes 数组。
            thumb_holder.and_then(|thumb| AvatarPhoto::from_json(thumb, 320))
        })
        .or_else(|| {
            mini_b64
                .and_then(super::models::decode_base64)
                .filter(|bytes| !bytes.is_empty())
                .map(|mini| AvatarPhoto {
                    mini: Some(mini),
                    ..Default::default()
                })
        })
}

/// 文件 / 音频。
#[derive(Debug, Clone, Default)]
pub struct FileItem {
    pub name: String,
    pub size: i64,
    pub audio: bool,
    pub duration: i32,
    pub performer: String,
    pub title: String,
    /// 文件相册（文档/音频成组）分组 id；0 = 单条
    pub album_id: i64,
    /// 随文件一起发送的正文（TDLib 的 `content.caption`）：文件卡下面那行灰字。
    pub caption: String,
    /// caption 实体的同一份数据（见 [`MediaContent::caption_entities`]）。
    pub caption_entities: Vec<TextEntity>,
    /// 封面缩略图：音频取 `album_cover_thumbnail`，文档（图片/视频）取 `thumbnail`。
    pub thumb: Option<AvatarPhoto>,
    /// 本地文件路径（demo 用；真实链路只在下载完成时有值）。
    pub local_path: Option<std::path::PathBuf>,
    /// 整份文件 / 音频的 TDLib file_id（0 = 没有可下载文件）。
    pub file_id: i32,
    /// MIME（音频卡用它选图标；空 = 未知）。
    pub mime_type: String,
}

/// 一条消息里已经下载完成、可以另存到公共下载目录的文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadableFile {
    /// 整份资源的 TDLib file_id；0 只可能出现在已有本地文件的演示 / 兼容数据里。
    pub file_id: i32,
    /// 另存时建议的文件名（优先用 TDLib 给的原始文件名）。
    pub file_name: String,
    /// 已落盘且仍存在的本地路径。
    pub local_path: PathBuf,
}

/// 「保存到下载」的唯一本地完成判定：资源存在本地文件才返回（V1）。
///
/// 覆盖文档 / 音频、视频 / 动图 / 图片、语音 / 圆视频与贴纸。图片取查看器用的
/// `photo_full`，不以 640 预览缩略图冒充原图；视频等文件先看消息快照，再查
/// `media_files` 登记表（`updateFile` 不会回写消息里的 `local_path`）。
pub fn downloadable_file(message: &MessageView) -> Option<DownloadableFile> {
    let (file_id, explicit, preferred, fallback_stem, fallback_ext) = match &message.content {
        MessageContent::Media(media) => match media.media {
            MediaType::Photo => {
                let photo = media.photo_full.as_ref()?;
                (
                    photo.file_id,
                    photo.local_path.as_deref(),
                    media.file_name.as_str(),
                    "photo",
                    "jpg",
                )
            }
            MediaType::Video | MediaType::Animation => (
                media.file_id,
                media.local_path.as_deref(),
                media.file_name.as_str(),
                if media.media == MediaType::Animation {
                    "animation"
                } else {
                    "video"
                },
                "mp4",
            ),
            MediaType::Story | MediaType::Paid => return None,
        },
        MessageContent::File(item) => (
            item.file_id,
            item.local_path.as_deref(),
            item.name.as_str(),
            if item.audio { "audio" } else { "file" },
            "bin",
        ),
        MessageContent::Voice(item) if item.video_note => (
            item.file_id,
            item.local_path.as_deref(),
            "",
            "video_note",
            "mp4",
        ),
        MessageContent::Voice(item) => (
            item.file_id,
            item.local_path.as_deref(),
            "",
            "voice_note",
            "ogg",
        ),
        MessageContent::Sticker(item) => {
            let extension = match item.format {
                StickerFormat::Tgs => "tgs",
                StickerFormat::Webm => "webm",
                StickerFormat::Webp | StickerFormat::Unknown => "webp",
            };
            (
                item.file_id,
                item.local_path.as_deref(),
                "",
                "sticker",
                extension,
            )
        }
        _ => return None,
    };
    let local_path = super::media_files::resolve_local(file_id, explicit)?;
    let preferred = preferred.trim();
    let file_name = if preferred.is_empty() {
        local_path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{fallback_stem}.{fallback_ext}"))
    } else {
        preferred.to_owned()
    };
    Some(DownloadableFile {
        file_id,
        file_name,
        local_path,
    })
}

/// 名片。
#[derive(Debug, Clone, Default)]
pub struct ContactMsg {
    pub name: String,
    pub phone: String,
    pub user_id: i64,
    /// 联系人账号已删除 / 为空账户：头像画幽灵。
    pub deleted: bool,
    /// 联系人用户的头像照片（从 users 表带入；没有照片 / 未缓存时为 None）。
    pub photo: Option<AvatarPhoto>,
    /// 联系人用户的头像底色（TDLib 资料强调色；未缓存时为 None，界面按 id 兜底）。
    pub accent: Option<u8>,
    /// 联系人用户的回复头底纹 emoji（`user.background_custom_emoji_id`；未缓存时 None）。
    pub background_emoji: Option<i64>,
}

/// 位置 / 实时位置 / 地点。
#[derive(Debug, Clone, Default)]
pub struct LocationMsg {
    pub kind: LocationKind,
    pub title: String,
    pub address: String,
    pub latitude: f64,
    pub longitude: f64,
    /// 实时位置共享总时长（秒，TDLib live_period）；0 = 普通位置 / 地点
    pub live_period: i32,
}

/// 给投票选项投过票的最近用户或会话。
#[derive(Debug, Clone, Default)]
pub struct PollVoter {
    pub id: i64,
    pub title: String,
    pub photo: Option<super::models::AvatarPhoto>,
    pub accent: u8,
    pub deleted: bool,
}

/// 投票的一个选项。
#[derive(Debug, Clone, Default)]
pub struct PollOption {
    /// TDLib 的原始 0-based 下标；`option_order` 重排展示顺序后仍按它提交投票。
    pub index: i32,
    /// TDLib `pollOption.id`；回复选项时作为 `inputMessageReplyToMessage.poll_option_id`。
    pub id: String,
    pub text: String,
    pub text_entities: Vec<TextEntity>,
    pub voter_count: i32,
    pub percent: i32,
    pub chosen: bool,
    /// 服务端正在处理该选项的 setPollAnswer。
    pub being_chosen: bool,
    /// 测验里该项是否为正确答案。
    ///
    /// 取值优先 TDLib 的 `pollOption.is_correct`；当前 td_api 版本的 pollOption 还没有
    /// 这个字段，正确答案在 `pollTypeQuiz.correct_option_ids`（0-based 下标）里，
    /// 解析时按下标回填（见 `poll` 的 messagePoll 分支）。两边都没有就是 false —
    /// UI 只在 true 时标对勾，不做任何推断。
    pub correct: bool,
    /// 给该项投过票的最近投票者（TDLib `pollOption.recent_voter_ids`）。
    ///
    /// 只有「非匿名 + 结果可见」时 TDLib 才下发；解析不到就是空。
    pub recent_voters: Vec<PollVoter>,
    /// 选项自带的媒体（TDLib `pollOption.media`）。
    ///
    /// 在选项文字右侧画 48×48 小图 / 贴纸 / 链接方块（`PollMedia.variant="thumb"`）。
    /// `None` = 纯文字选项。
    pub media: Option<PollMediaItem>,
}

/// 投票。
#[derive(Debug, Clone, Default)]
pub struct PollMsg {
    pub question: String,
    pub question_entities: Vec<TextEntity>,
    /// 投票卡顶部的媒体（TDLib `messagePoll.poll.media`）：图片 / 动图 / 视频 /
    /// 音频 / 文件 / 贴纸 / 链接 / 位置。`None` = 纯文字投票。
    ///
    /// 选项自己的媒体（`pollOption.media`）是右侧 48pt 小图，见 [`PollOption::media`]。
    pub media: Option<PollMediaItem>,
    /// 投票描述（`messagePoll.description` 的纯文本）；空 = 没有描述，UI 不占位。
    ///
    /// 只留纯文本：描述里的实体（加粗 / 链接 / 自定义 emoji）在投票卡片这种小字号
    /// 场景下靠字形区分即可，先按纯文本画，需要时再扩成富文本。
    pub description: String,
    pub description_entities: Vec<TextEntity>,
    pub options: Vec<PollOption>,
    pub total_voters: i32,
    pub closed: bool,
    pub anonymous: bool,
    /// regular / quiz
    pub kind: String,
    pub allow_multiple_answers: bool,
    pub allow_revoting: bool,
    /// vote_restriction_reason 的 @type；空 = 可投票。
    pub vote_restriction: String,
    /// TDLib `poll.can_see_results`：隐藏结果投票在结束前不展示票数 / 百分比。
    pub can_see_results: bool,
    /// 测验解释；空 = 没有解释。
    pub explanation: String,
    pub explanation_entities: Vec<TextEntity>,
    pub explanation_media: Option<PollMediaItem>,
}

/// 当前用户此刻能否给投票提交答案（界面与 App 第二层防御共用）。
pub fn poll_can_vote(poll: &PollMsg, message_id: i64) -> bool {
    message_id > 0 && !poll.closed && poll.vote_restriction.trim().is_empty()
}

/// 当前用户此刻能否撤回自己已经提交的投票（界面与 App 第二层防御共用）。
pub fn poll_can_retract(poll: &PollMsg, message_id: i64) -> bool {
    poll_can_vote(poll, message_id)
        && poll.allow_revoting
        && !poll.kind.eq_ignore_ascii_case("pollTypeQuiz")
        && poll.options.iter().any(|option| option.chosen)
}

/// 投票媒体的种类（TDLib `PollMedia` 的构造器子集）。
///
/// 只建模 UI 能画出来的几种；其余构造器（如 `pollMediaVenue`）在解析时归一成
/// 最接近的一种，或直接丢弃，绝不 panic。
#[derive(Debug, Clone, Default)]
pub enum PollMediaKind {
    /// 图片（`pollMediaPhoto`）；`video` 字段非空时是「图片 + 播放角标」。
    #[default]
    Photo,
    /// 静态贴纸 / 动图贴纸（`pollMediaSticker`）。
    Sticker,
    /// 动图（`pollMediaAnimation`）。
    Animation,
    /// 视频（`pollMediaVideo`），`photo` 是封面。
    Video,
    /// 音频（`pollMediaAudio`）。
    Audio,
    /// 文件（`pollMediaDocument`）。
    Document,
    /// 链接（`pollMediaLink`）：没有预览图时按一行链接文字画。
    Link,
    /// 位置 / 地点（`pollMediaLocation` / `pollMediaVenue`）。
    Location,
}

/// 投票卡顶部的媒体项。
#[derive(Debug, Clone, Default)]
pub struct PollMediaItem {
    pub kind: PollMediaKind,
    /// 显示的缩略图（图片取最大尺寸，视频 / 动图取封面）。
    pub photo: Option<super::models::AvatarPhoto>,
    /// 原始宽高（决定显示比例；0 表示未知，按 4:3 兜底）。
    pub width: i32,
    pub height: i32,
    /// 链接 URL（`pollMediaLink`）。
    pub url: String,
    /// 链接预览的标题 / 站点 / 描述（`pollMediaLink`）。
    pub title: String,
    pub site: String,
    pub description: String,
    /// 位置 / 地点的标题或坐标文案。
    pub location_text: String,
    /// 位置 / 地点坐标：投票位置缩略图与顶部位置行点击后跳转地图。
    pub latitude: f64,
    pub longitude: f64,
    /// 文件 / 音频的显示名与时长。
    pub file_name: String,
    /// 音频表演者（TDLib `audio.performer`）；空 = 没有元数据。
    pub performer: String,
    pub duration: i32,
    /// 完整媒体的 TDLib file_id（视频 / 动图 / 音频 / 文件本身，不是封面）。
    /// 0 = 没有可播放 / 可下载的文件。
    pub file_id: i32,
    /// 完整媒体的字节数（TDLib `video.size` / `document.size`）。
    ///
    /// 播放器必须知道长度才能建 RangeServer：`file_stream` 的 source 要按
    /// `(file_id, size)` 注册，`size == 0` 时 `MediaSession::tdlib` 直接返回
    /// 「媒体文件信息不完整」，表现就是「点了没反应 / 播不了」。
    pub file_size: i64,
    /// 完整媒体已经下载到本地的路径（TDLib `local.path`，仅下载完成时有值）。
    /// 有本地文件时播放器直接开本地文件，不必再走流式。
    pub local_path: Option<std::path::PathBuf>,
    /// 贴纸 / 动图是不是可播放动画（决定要不要走 TGS 播放器）。
    pub animated: bool,
    /// 贴纸文件格式；选项右侧缩略图据此选择 TGS / 动画 WebP / WebM 渲染管线。
    pub sticker_format: StickerFormat,
}

/// 通话结束消息。
#[derive(Debug, Clone, Default)]
pub struct CallMsg {
    pub outgoing: bool,
    pub video: bool,
    pub duration: i32,
    pub reason: String,
}

/// 迭代式释放可能深层嵌套的 serde_json::Value。
///
/// `serde_json::Value` 的默认 `Drop` 是递归下降（Array/Object 的子节点逐层展开），
/// 当 TDLib 返回的 content（尤其是带多层转发/引用/相册的服务消息）嵌套很深时，
/// 覆盖写入旧 ChatItem 触发的递归 Drop 会在当前调用栈上叠加，可能导致栈溢出——
/// 典型表现是同一个 chat 第一次解析成功，第二次（覆盖写入同一 id）却栈溢出，
/// 因为第二次的调用栈里多叠了一层旧值的递归 Drop。这里用显式栈把递归 Drop
/// 改写成迭代释放，彻底避免栈深度随 JSON 嵌套层数增长。
pub fn drop_value_iteratively(value: Value) {
    let mut stack = vec![value];
    while let Some(current) = stack.pop() {
        match current {
            Value::Array(items) => stack.extend(items),
            Value::Object(map) => stack.extend(map.into_values()),
            _ => {}
        }
    }
}

/// 服务消息：文案由 ui/message/service.rs 按 kind 生成，这里只做搬运。
#[derive(Debug, Clone, Default)]
pub struct ServiceMsg {
    /// TDLib content 的类型名，如 messageChatAddMembers
    pub kind: String,
    /// 尚未本地化的兜底文案
    pub text: String,
    /// 原始 TDLib content（供服务消息部件按需取参数）
    pub data: Value,
    /// 文案里要显示的**其他**用户名（被加进群的人、被移除的人…），按 id 顺序。
    ///
    /// 服务消息渲染器在 UI 层，拿不到 users 表
    /// 会把这些 id 换成真实名字。所以在解析消息时（这里能拿到 users）先把名字
    /// 解析好带上，渲染器直接用——拿不到就留空，由渲染器按「缺字段」报错，
    /// 不编名字。
    pub member_names: Vec<String>,
    /// 清单类服务消息（`messageChecklistTasksDone` / `messageChecklistTasksAdded`）
    /// 引用到的清单标题与任务文本。
    ///
    /// 这两类 content 只带 `checklist_message_id`，任务文本在**另一条**消息里；
    /// 解析单条消息时拿不到兄弟消息，所以由 App 的消息元信息补全阶段
    /// （`App::resolve_message_meta`）在已加载窗口里查到后填进来。`None` = 还没解析到
    /// （被引用消息不在窗口里 / 已删除），此时渲染器退回不含任务文本的语言包文案。
    pub checklist: Option<ChecklistRef>,
}

impl ServiceMsg {
    /// 与社区相关的服务消息里的 community id；0 = 非社区消息 / 没有该字段。
    ///
    /// `messageChatAddedToCommunity` / `messageChatJoinFromCommunity` 的 content
    /// 都带 `community_id`（`messageChatRemovedFromCommunity` 没有字段，社区已被移除）。
    /// 服务消息卡片要按它去 `store::community` 缓存取名称 / 头像；不额外落一个字段，
    /// 避免所有 `ServiceMsg` 构造点都要跟着改。
    pub fn community_id(&self) -> i64 {
        match self.kind.as_str() {
            "messageChatAddedToCommunity" | "messageChatJoinFromCommunity" => {
                super::models::int_field(&self.data, "community_id").unwrap_or(0)
            }
            _ => 0,
        }
    }
}

/// 自定义 Drop：`data` 是原始 TDLib content，层级可能很深（多层转发/引用/相册等）。
///
/// `serde_json::Value` 的默认 Drop 是递归下降，栈深度随 JSON 嵌套层数线性增长；
/// 无论 `ServiceMsg` 是在 `HashMap::insert` 覆盖旧值时被释放，还是随 `ChatStore`
/// 在作用域结束时被整体释放，只要嵌套够深都会栈溢出。这里用显式栈把 `data` 的释放
/// 改成迭代，彻底消除这个风险，不依赖调用方在每个插入点各自小心处理。
impl Drop for ServiceMsg {
    fn drop(&mut self) {
        let data = std::mem::take(&mut self.data);
        drop_value_iteratively(data);
    }
}

/// 还没细化的长尾内容（富文本 / Widget / 清单 / 礼物 / TON / 游戏 / 发票 …）：
/// 原样保留 TDLib content，由对应内容部件自行解析。
#[derive(Debug, Clone)]
pub struct RawContent {
    pub kind: String,
    pub data: Value,
}

impl Default for RawContent {
    fn default() -> Self {
        Self {
            kind: String::new(),
            data: Value::Null,
        }
    }
}

/// 与 [ServiceMsg] 的自定义 Drop 同理：`data` 原样保留 TDLib 长尾内容（Widget / 清单 /
/// 礼物 / TON / 游戏 / 发票等），层级可能很深，默认递归 Drop 有栈溢出风险，
/// 改成迭代释放。
impl Drop for RawContent {
    fn drop(&mut self) {
        let data = std::mem::take(&mut self.data);
        drop_value_iteratively(data);
    }
}

// ── 清单（`messageChecklist`）──────────────────────────────────────────────

/// 清单里的一段富文本（清单标题 / 任务文本）。
///
/// TDLib 的 `checklist.title` 与 `checklistTask.text` 都是 `formattedText`：可以带
/// Bold / Italic / Underline / Strikethrough / Spoiler / CustomEmoji / DateTime 实体。
/// 只取 `text` 字段会把自定义 emoji 与剧透整段丢掉，所以这里
/// 连实体一起保留，由内容部件决定怎么画。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChecklistText {
    pub text: String,
    pub entities: Vec<TextEntity>,
}

impl ChecklistText {
    /// 是否为空（空白标题 / 空任务文本都算空）。
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// 由 `formattedText` 对象解析（服务消息 / 清单服务文案共用）。
    pub fn from_json(value: Option<&Value>) -> Self {
        let value = value.unwrap_or(&Value::Null);
        Self {
            text: value
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            entities: text_entities_from_json(value.get("entities")),
        }
    }
}

/// 清单里的一条任务。
#[derive(Debug, Clone, PartialEq)]
pub struct ChecklistTaskView {
    /// TDLib `checklistTask.id`：勾选任务时按它上报（`markChecklistTasksAsDone`）。
    pub id: i32,
    pub text: ChecklistText,
    /// 已完成：TDLib 用 `completion_date != 0` 表示（没有 `is_completed` 字段）。
    pub done: bool,
}

/// `messageChecklist` 的清单视图：气泡卡片、服务消息、置顶 / 列表预览共用。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChecklistView {
    pub title: ChecklistText,
    pub tasks: Vec<ChecklistTaskView>,
    /// `checklist.can_mark_tasks_as_done`：当前用户能不能勾选（仍需 Telegram Premium）。
    pub can_mark_tasks_as_done: bool,
    /// `checklist.others_can_mark_tasks_as_done`：群里其他人能不能勾选（群清单）。
    pub others_can_mark_tasks_as_done: bool,
}

impl ChecklistView {
    /// 由 `messageChecklist` 的 content 解析（优先 `list`，兼容 `checklist`）。
    pub fn from_content(content: &Value) -> Option<Self> {
        let list = content
            .get("list")
            .or_else(|| content.get("checklist"))
            .or_else(|| {
                // 兼容直接传 checklist 对象（预览 / 服务消息取参数时用）。
                (content.get("title").is_some() || content.get("tasks").is_some())
                    .then_some(content)
            })?;
        Self::from_list(list)
    }

    /// 由 `checklist` 对象解析。
    pub fn from_list(list: &Value) -> Option<Self> {
        let title = ChecklistText::from_json(list.get("title"));
        let tasks = list
            .get("tasks")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        // 没有 `text` 的任务（异常数据）跳过；有 `text` 但为空的保留
                        // （官方允许空任务文本，界面照实画空行）。
                        item.get("text")?;
                        let done = item
                            .get("completion_date")
                            .and_then(Value::as_i64)
                            .map(|date| date != 0)
                            // 极旧的 TDLib 字段（`is_completed`）：只有新版兼容层才可能有。
                            .or_else(|| item.get("is_completed").and_then(Value::as_bool))
                            .unwrap_or(false);
                        Some(ChecklistTaskView {
                            id: item.get("id").and_then(Value::as_i64).unwrap_or(0) as i32,
                            text: ChecklistText::from_json(item.get("text")),
                            done,
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Some(Self {
            title,
            tasks,
            can_mark_tasks_as_done: list
                .get("can_mark_tasks_as_done")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            others_can_mark_tasks_as_done: list
                .get("others_can_mark_tasks_as_done")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    /// 任务总数。
    pub fn total(&self) -> usize {
        self.tasks.len()
    }

    /// 已完成任务数。
    pub fn done_count(&self) -> usize {
        self.tasks.iter().filter(|task| task.done).count()
    }

    /// 按任务 id 取任务。
    pub fn task(&self, id: i32) -> Option<&ChecklistTaskView> {
        self.tasks.iter().find(|task| task.id == id)
    }

    /// 服务消息文案要用的清单快照（见 [ChecklistRef]）。
    pub fn to_ref(&self) -> ChecklistRef {
        ChecklistRef {
            title: self.title.clone(),
            tasks: self
                .tasks
                .iter()
                .map(|task| (task.id, task.text.clone()))
                .collect(),
        }
    }
}

/// 服务消息引用到的清单（`messageChecklistTasksDone` / `messageChecklistTasksAdded`）。
///
/// 这两类 TDLib content 只带 `checklist_message_id`，任务文本 / 清单标题都在被引用的
/// 那条消息里；App 在已加载的窗口里按 id 查到清单后挂到这里，渲染器直接用。
///
/// 标题与任务文本**连实体一起带**：文案把任务标题整段放进 `{0}`，标题里的
/// 自定义 emoji / 粗体等实体要跟着显示。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChecklistRef {
    /// 清单标题（富文本）。
    pub title: ChecklistText,
    /// 任务 id → 任务文本（富文本）。
    pub tasks: Vec<(i32, ChecklistText)>,
}

impl ChecklistRef {
    /// 按任务 id 取任务文本（富文本）。
    pub fn task(&self, id: i32) -> Option<&ChecklistText> {
        self.tasks
            .iter()
            .find(|(task_id, _)| *task_id == id)
            .map(|(_, text)| text)
    }
}

/// `messageChecklist` 内容的清单视图；其它内容返回 `None`。
pub fn checklist_of(content: &MessageContent) -> Option<ChecklistView> {
    match content {
        MessageContent::Raw(raw) if raw.kind == "messageChecklist" => {
            ChecklistView::from_content(&raw.data)
        }
        _ => None,
    }
}

/// 消息内容：一个变体对应一种内容部件。
#[derive(Debug, Clone)]
pub enum MessageContent {
    Text(TextContent),
    Media(MediaContent),
    /// 富文本消息（`messageRichMessage`）：块 + 内联富文本，见 [super::rich]。
    Rich(super::rich::RichMessage),
    Sticker(StickerItem),
    Dice(DiceItem),
    Voice(VoiceItem),
    File(FileItem),
    Contact(ContactMsg),
    Location(LocationMsg),
    Poll(PollMsg),
    Call(CallMsg),
    Service(ServiceMsg),
    Raw(RawContent),
    Unsupported(String),
}

impl Default for MessageContent {
    fn default() -> Self {
        Self::Unsupported(String::new())
    }
}

/// 编辑目标：正文走 `editMessageText`，媒体 / 文件说明走 `editMessageCaption`。
///
/// 菜单入口（`ui::pages::message::actions`）与发送路径（`app::chat_actions`）共用这一份判定，
/// 不在两边各写一遍「什么内容能编辑」（AGENTS.md V1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditTarget {
    /// 纯文本正文（TDLib `messageText`）。
    Text,
    /// 媒体 / 文件的说明文字；`show_above` 对应 `show_caption_above_media`。
    Caption { show_above: bool },
}

impl MediaContent {
    /// TDLib 只允许图片 / 视频 / 动图把说明放在媒体上方（见 `editMessageCaption`）。
    pub fn caption_above_supported(&self) -> bool {
        matches!(
            self.media,
            MediaType::Photo | MediaType::Video | MediaType::Animation
        )
    }
}

impl MessageContent {
    /// 原始 TDLib content 类型名（气泡标题、上下文菜单、调试用）。
    pub fn kind(&self) -> &str {
        match self {
            Self::Text(_) => "messageText",
            Self::Media(m) => match m.media {
                MediaType::Photo => "messagePhoto",
                MediaType::Video => "messageVideo",
                MediaType::Animation => "messageAnimation",
                MediaType::Story => "messageStory",
                MediaType::Paid => "messagePaidMedia",
            },
            Self::Rich(_) => "messageRichMessage",
            Self::Sticker(_) => "messageSticker",
            Self::Dice(_) => "messageDice",
            Self::Voice(v) if v.video_note => "messageVideoNote",
            Self::Voice(_) => "messageVoiceNote",
            Self::File(f) if f.audio => "messageAudio",
            Self::File(_) => "messageDocument",
            Self::Contact(_) => "messageContact",
            Self::Location(l) => match l.kind {
                LocationKind::Location => "messageLocation",
                LocationKind::LiveLocation => "messageLiveLocation",
                LocationKind::Venue => "messageVenue",
            },
            Self::Poll(_) => "messagePoll",
            Self::Call(_) => "messageCall",
            Self::Service(s) => s.kind.as_str(),
            Self::Raw(r) => r.kind.as_str(),
            Self::Unsupported(k) => k.as_str(),
        }
    }

    /// 这条内容能不能编辑、走哪种编辑接口（菜单入口与发送路径共用，V1）。
    ///
    /// 与 TDLib 的三个编辑方法一一对应：正文 → `editMessageText`；带说明的媒体 / 文件 →
    /// `editMessageCaption`。其余内容（贴纸 / 投票 / 位置 / 服务消息 / 富文本 …）本客户端
    /// 还没有对应编辑界面，返回 `None`——菜单不画「编辑」（V2：不留点了没反应的入口）。
    pub fn edit_target(&self) -> Option<EditTarget> {
        match self {
            Self::Text(_) => Some(EditTarget::Text),
            Self::Media(media) => Some(EditTarget::Caption {
                show_above: media.show_caption_above_media && media.caption_above_supported(),
            }),
            Self::File(_) => Some(EditTarget::Caption { show_above: false }),
            _ => None,
        }
    }

    /// 编辑时预填进输入框的文本：正文消息是正文，媒体 / 文件是说明文字。
    pub fn edit_text(&self) -> &str {
        match self {
            Self::Text(text) => text.text.as_str(),
            Self::Media(media) => media.caption.as_str(),
            Self::File(file) => file.caption.as_str(),
            _ => "",
        }
    }

    /// 编辑时预填的实体（正文与说明各自一份）。
    pub fn edit_entities(&self) -> &[TextEntity] {
        match self {
            Self::Text(text) => text.entities.as_slice(),
            Self::Media(media) => media.caption_entities.as_slice(),
            Self::File(file) => file.caption_entities.as_slice(),
            _ => &[],
        }
    }

    /// 纯文本摘要（文本气泡、媒体 caption）。
    pub fn plain_text(&self) -> &str {
        match self {
            Self::Text(t) => t.text.as_str(),
            Self::Media(m) => m.caption.as_str(),
            Self::File(f) => f.name.as_str(),
            Self::Service(s) => s.text.as_str(),
            Self::Unsupported(k) => k.as_str(),
            _ => "",
        }
    }
}

/// 回复预览（气泡顶部的引用块）。
#[derive(Debug, Clone, Default)]
pub struct ReplyPreview {
    pub sender: String,
    /// 被引用消息的发送者 id：引用块用它取发送者强调色，未知时为 0。
    pub sender_id: i64,
    pub text: String,
    /// 被引用消息的内容类型名，用于换成「图片 / 视频」等占位文案
    pub kind: String,
    /// 被引用媒体的缩略图（图片 / 视频封面）：引用块左侧 36×36 小图。
    /// 在同一位置画同一张小图。
    pub photo: Option<super::models::AvatarPhoto>,
    /// 被引用消息作者的强调色下标（0..7）；目标尚未补全时 None，界面回退主题链接色。
    pub accent: Option<u8>,
    /// 被引用消息作者的回复头底纹自定义 emoji id；没有 / 未补全时 None。
    pub background_emoji: Option<i64>,
    /// 用户**手选一段文字**的引用（TDLib `textQuote.is_manual`）。
    /// 目标消息还没取到：先 的 Loading 模板画引用块，拿到后原位替换。
    pub loading: bool,
    /// 是「引用」（手选文字）还是普通「回复」。
    ///
    /// 这个标志直接决定引用块的正文行数（按内容类型区分：
    /// `Label.MaxLines = quote ? 5 : 1`）与右上角引用图标是否出现——两者
    /// 不能靠「正文有多少字」猜，必须来自 TDLib 的 `textQuote.is_manual`。
    pub quote: bool,
}

impl ReplyPreview {
    /// 是否还要用被引用消息的正文补全引用块。
    ///
    /// 判据是**有没有正文**，不看是不是引用：
    /// - 手选引用的正文就是用户选的那一段，非空时 `false`，绝不被目标消息全文顶掉
    ///   （否则「引用」会变回「回复」，用户选的范围也就丢了）；
    /// - 引文解析为空（老数据 / 极端情况）时仍要补拉目标消息 —— 宁可退化显示整条
    ///   被引用消息，也不能永远停在「加载中…」。
    pub fn needs_target_content(&self) -> bool {
        self.loading || self.text.trim().is_empty()
    }
}

/// 编辑横幅（输入区顶部那一条）的展示数据。
///
/// 与「回复」条同一套几何：左侧是被编辑消息的缩略图，副标题是正文 / 说明的预览，
/// 标签是 `Strings.Edit`。
#[derive(Debug, Clone, Default)]
pub struct EditBanner {
    /// 被编辑内容的 TDLib 类型名（`messagePhoto` …）：说明为空时 UI 用它当占位文案。
    pub kind: String,
    /// 预填进输入框的正文 / 说明文字。
    pub text: String,
    /// true = 编辑媒体说明（发送时走 `editMessageCaption`）。
    pub caption: bool,
    /// 缩略图句柄：图片自身缩略图 / 视频封面 / 文件封面。
    pub photo: Option<super::models::AvatarPhoto>,
    /// 可下载媒体文件 id（0 = 只有缩略图，例如图片）。
    pub file_id: i32,
    /// 已下载的本地文件（编辑器缩略图直接读它）。
    pub local_path: Option<PathBuf>,
}

/// 从消息算编辑横幅数据；不可编辑的内容返回 `None`（菜单也不会给出编辑入口）。
pub fn edit_banner(view: &MessageView) -> Option<EditBanner> {
    let target = view.content.edit_target()?;
    let (photo, file_id, local_path) = match &view.content {
        MessageContent::Media(media) => {
            (media.photo.clone(), media.file_id, media.local_path.clone())
        }
        MessageContent::File(file) => (file.thumb.clone(), file.file_id, file.local_path.clone()),
        _ => (None, 0, None),
    };
    Some(EditBanner {
        kind: view.content.kind().to_string(),
        text: view.content.edit_text().to_string(),
        caption: target != EditTarget::Text,
        photo,
        file_id,
        local_path,
    })
}

/// 转发来源。
#[derive(Debug, Clone, Default)]
pub struct ForwardInfo {
    pub from: String,
    /// 来源频道 / 匿名管理员署名（`messageOrigin*.author_signature`）。
    /// 转发头第二行显示为「名称 (署名)」，不与时间区重复。
    pub original_author: Option<String>,
    /// 来源头像（用户 / 群组 / 频道的照片；隐藏用户为空时画首字母头像）。
    pub photo: Option<super::models::AvatarPhoto>,
    /// 来源首字母头像的配色序号（隐藏用户 / 无头像实体用）。
    pub accent: u8,
    /// 来源账号已注销：转发头画幽灵头像。
    pub deleted: bool,
}

/// 一条消息回应（TDLib `messageReaction`）。
///
/// - `total_count` 决定「显示数字」还是「显示头像行」（见
///   [crate::ui::pages::message::reactions]）；
/// - `recent_sender_ids` 是头像行的来源（最近 3 个回应者）；
/// - `used_sender_id` 标记自己是否已经回应过（选中态）。
#[derive(Debug, Clone, Default)]
pub struct Reaction {
    pub emoji: String,
    /// reactionTypeCustomEmoji 的稳定 id；普通 emoji 为 None。
    pub custom_emoji_id: Option<i64>,
    /// 回应总数（TDLib `total_count`）。
    pub count: i32,
    /// 自己是否选了这个回应（TDLib `is_chosen`）。
    pub chosen: bool,
    /// 最近回应者（TDLib `recent_sender_ids`，最多 3 个；正数 = user id，
    /// 负数 = chat id 取反，与 `messageSenderChat` 一致）。
    pub recent_senders: Vec<i64>,
    /// 与 [Reaction::recent_senders] 一一对应的展示信息（名字 / 配色）。
    ///
    /// 解析消息时从 users 表顺带填进来；取不到就留空——界面只画空心环，
    /// 不伪造名字（回应头像行不能靠猜）。
    pub sender_names: Vec<Option<String>>,
    /// 与 `recent_senders` 对应的头像配色序号（无实体时 None）。
    pub sender_accents: Vec<Option<u8>>,
    /// 与 `recent_senders` 对应的头像照片（无实体 / 无头像时 None）。
    ///
    /// 回应头像行画的是**真实头像**：只有名字与配色时会退化成首字母色块
    /// （实际使用反馈「头像没有显示图像」）。照片从 users 表带进来，和名字同一时机补齐。
    pub sender_photos: Vec<Option<super::models::AvatarPhoto>>,
    /// 这是付费回应（`reactionTypePaid`
    pub paid: bool,
}

impl Reaction {
    /// `TotalCount > RecentSenderIds.Count` 时才显示数字
    /// 否则显示头像行（说明所有回应者都已知）。
    pub fn shows_count(&self) -> bool {
        self.count as usize > self.recent_senders.len()
    }

    /// 头像行最多 3 个。
    pub fn visible_senders(&self) -> &[i64] {
        let max = self.recent_senders.len().min(3);
        &self.recent_senders[..max]
    }

    /// 某个回应者的展示信息（名字 + 配色）；实体没缓存时返回 None。
    pub fn sender_display(&self, sender_id: i64) -> Option<SenderDisplay<'_>> {
        let index = self.recent_senders.iter().position(|id| *id == sender_id)?;
        let name = self.sender_names.get(index)?.as_deref()?;
        if name.trim().is_empty() {
            return None;
        }
        Some(SenderDisplay {
            name,
            accent: self
                .sender_accents
                .get(index)
                .copied()
                .flatten()
                .unwrap_or_else(|| (sender_id.unsigned_abs() % 8) as u8),
            photo: self
                .sender_photos
                .get(index)
                .and_then(|photo| photo.as_ref()),
        })
    }
}

/// 回应头像行里一个回应者的展示信息（借用自 [Reaction]）。
#[derive(Debug, Clone, Copy)]
pub struct SenderDisplay<'a> {
    pub name: &'a str,
    pub accent: u8,
    /// 真实头像；None = 该账号没有头像（界面退化成首字母色块）。
    pub photo: Option<&'a super::models::AvatarPhoto>,
}

/// 消息行视图定义在 store::models（会话列表也要用），这里再导出方便内容部件引用；
/// 下面给它的 impl 仍然写在消息模块里（同一 crate 允许跨模块 impl）。
pub use crate::store::models::MessageView;

impl MessageView {
    /// 把新版 StickerItem 投影成 egui 旧 UI 仍读取的 StickerSource。
    pub fn sync_legacy_sticker(&mut self) {
        self.sticker = match &self.content {
            MessageContent::Sticker(item) => {
                item.local_path
                    .as_ref()
                    .map(|path| super::models::StickerSource {
                        path: path.clone(),
                        emoji: Some(item.emoji.clone()),
                    })
            }
            _ => None,
        };
    }

    /// 排版形态：外壳据此决定气泡 / 无气泡 / 居中。
    pub fn shape(&self) -> Shape {
        match &self.content {
            MessageContent::Service(_) => Shape::Centered,
            MessageContent::Sticker(_) | MessageContent::Dice(_) => Shape::Standalone,
            MessageContent::Voice(v) if v.video_note => Shape::Standalone,
            MessageContent::Location(l) if l.kind != LocationKind::Venue => Shape::Standalone,
            MessageContent::Media(m) if m.caption.is_empty() => Shape::Media,
            MessageContent::Raw(r) if r.kind == "messageWidget" => Shape::Centered,
            _ => Shape::Bubble,
        }
    }
}

/// 服务消息类型集合。
pub const SERVICE_TYPES: &[&str] = &[
    "messageBasicGroupChatCreate",
    "messageSupergroupChatCreate",
    "messageChatChangeTitle",
    "messageChatChangePhoto",
    "messageChatDeletePhoto",
    "messageChatAddMembers",
    "messageChatJoinByLink",
    "messageChatJoinByRequest",
    "messageChatJoinFromCommunity",
    "messageChatDeleteMember",
    "messageChatAddedToCommunity",
    "messageChatRemovedFromCommunity",
    "messageChatUpgradeTo",
    "messageChatUpgradeFrom",
    "messageChatHasProtectedContentToggled",
    "messagePinMessage",
    "messageScreenshotTaken",
    "messageChatSetBackground",
    "messageChatSetTheme",
    "messageChatSetMessageAutoDeleteTime",
    "messageChatBoost",
    "messageForumTopicCreated",
    "messageForumTopicEdited",
    "messageForumTopicIsClosedToggled",
    "messageForumTopicIsHiddenToggled",
    "messageSuggestProfilePhoto",
    "messageCustomServiceAction",
    "messageGameScore",
    "messagePaymentSuccessful",
    "messagePaymentSuccessfulBot",
    "messagePaymentRefunded",
    "messageGiftedPremium",
    "messagePremiumGiftCode",
    "messageGiveawayCreated",
    "messageGiveawayCompleted",
    "messageGiftedStars",
    "messageGiftedGrams",
    "messageTonWalletTransfer",
    "messageGiveawayPrizeStars",
    "messageGift",
    "messageUpgradedGift",
    "messageRefundedUpgradedGift",
    "messageContactRegistered",
    "messageUsersShared",
    "messageChatShared",
    "messageBotWriteAccessAllowed",
    "messageWebAppDataSent",
    "messageWebAppDataReceived",
    "messagePassportDataSent",
    "messagePassportDataReceived",
    "messageProximityAlertTriggered",
    "messageVideoChatStarted",
    "messageVideoChatEnded",
    "messageVideoChatScheduled",
    "messagePaidMedia",
    "messageChecklistTasksDone",
    "messageChecklistTasksAdded",
    "messagePollOptionAdded",
    "messagePollOptionDeleted",
    "messageSuggestedPostApprovalFailed",
    "messageSuggestedPostApproved",
    "messageSuggestedPostDeclined",
    "messageSuggestedPostPaid",
    "messageSuggestedPostRefunded",
];

/// 是否为服务消息（居中显示、不占头像列）。
pub fn is_service_type(kind: &str) -> bool {
    SERVICE_TYPES.contains(&kind)
}

/// 圆视频封面：`video_note.thumbnail.file` 优先，其次 `minithumbnail`。
///
/// `thumbnail` 只有 width / height / file（没有 sizes 数组），所以走 [AvatarPhoto::from_file]；
/// 少数客户端会在 thumbnail 里塞 sizes 数组，这时退回 [AvatarPhoto::from_json]。
/// 整份 `video_note.video` **不能**当封面：那是几百 KB 的 mp4，图片管线解不出来。
fn video_note_thumbnail(content: &Value) -> Option<super::models::AvatarPhoto> {
    let note = content.pointer("/video_note")?;
    let mini = note.pointer("/minithumbnail/data").and_then(Value::as_str);
    let thumbnail = note.get("thumbnail").filter(|thumb| !thumb.is_null());
    if let Some(photo) = thumbnail
        .and_then(|thumb| thumb.get("file"))
        .and_then(|file| super::models::AvatarPhoto::from_file(file, mini))
    {
        return Some(photo);
    }
    if let Some(photo) =
        thumbnail.and_then(|thumb| super::models::AvatarPhoto::from_json(thumb, 240))
    {
        return Some(photo);
    }
    mini.and_then(super::models::decode_base64)
        .filter(|bytes| !bytes.is_empty())
        .map(|mini| super::models::AvatarPhoto {
            mini: Some(mini),
            ..Default::default()
        })
}

/// 媒体缩略图句柄。
///
/// - 图片：`photo.sizes` 里按最长边挑 ≥640px 的最小档（单张大图按最长边 640 显示，
///   太小会糊；相册格子由贴图管线自己再缩）；
/// - 视频 / 动图：`video|animation.thumbnail.file`——`thumbnail` 对象只有
///   width / height / file，没有 `sizes` 数组；
/// - 两者的 `minithumbnail.data` 都当低清底图，文件还没落盘时先铺它。
///
/// `min_side` 是挑档位的最长边下限：消息区传 640，小格子（资料页缩略图）可以传小一点。
fn media_thumbnail_of_legacy(
    content: &Value,
    kind: &str,
    min_side: i32,
) -> Option<super::models::AvatarPhoto> {
    if kind == "messageAudio" {
        return audio_cover_from_content(content);
    }
    // messageVideo 的封面在 content 根上的 `cover`（schema: `messageVideo ... cover:photo`）。
    // 相册视频经常只有 cover、没有 video.thumbnail；只读 thumbnail 会退成纯色占位块。
    if kind == "messageVideo" {
        if let Some(photo) = content
            .get("cover")
            .filter(|cover| !cover.is_null())
            .and_then(|cover| super::models::AvatarPhoto::from_json(cover, min_side))
        {
            return Some(photo);
        }
    }
    let holder = match kind {
        "messageVideo" => Some("/video"),
        "messageAnimation" => Some("/animation"),
        "messageStory" => Some("/story"),
        "messagePaidMedia" => Some("/paid_media"),
        "messageSticker" => Some("/sticker"),
        "messageDocument" => Some("/document"),
        _ => None,
    };
    if let Some(media) = holder.and_then(|holder| content.pointer(holder)) {
        let mini = media.pointer("/minithumbnail/data").and_then(Value::as_str);
        let thumbnail = media.get("thumbnail").filter(|thumb| !thumb.is_null());
        if let Some(photo) = thumbnail
            .and_then(|thumb| thumb.get("file"))
            .and_then(|file| super::models::AvatarPhoto::from_file(file, mini))
        {
            return Some(photo);
        }
        // 少数媒体在 thumbnail 里给的是 sizes 数组而不是单个 file。
        if let Some(photo) =
            thumbnail.and_then(|thumb| super::models::AvatarPhoto::from_json(thumb, min_side))
        {
            return Some(photo);
        }
        // 极少数消息只下发 minithumbnail，缩略图 file 还没准备好；列表小图仍应
        // 显示大致构图，不能退回那个白色图标占位。
        if let Some(mini) = mini
            .and_then(super::models::decode_base64)
            .filter(|bytes| !bytes.is_empty())
        {
            return Some(super::models::AvatarPhoto {
                mini: Some(mini),
                ..Default::default()
            });
        }
    }
    content
        .get("photo")
        .filter(|photo| !photo.is_null())
        .and_then(|photo| super::models::AvatarPhoto::from_json(photo, min_side))
}

/// 解析视频消息的可选画质（`messageVideo.alternative_videos`）。
///
/// 只保留能真正播放的档位：必须有 TDLib 文件 id，宽高有效；按像素数从高到低。
/// 没有 alternative 的主文件由查看器单独作为「原画」一档展示。
fn video_alternatives(content: &Value, media: &MediaType) -> Vec<VideoAlternative> {
    if *media != MediaType::Video {
        return Vec::new();
    }
    // TDLib schema 把 alternative_videos 放在 messageVideo 根上（和 video 平级），
    // 不在 video 对象里；也是读 content.alternative_videos。
    let Some(list) = content
        .pointer("/alternative_videos")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out: Vec<VideoAlternative> = list
        .iter()
        .filter_map(|item| {
            let video = item.get("video").unwrap_or(&Value::Null);
            let file_id = video.get("id").and_then(Value::as_i64).unwrap_or(0) as i32;
            let file_size = video.get("size").and_then(Value::as_i64).unwrap_or(0);
            let width = item.get("width").and_then(Value::as_i64).unwrap_or(0) as i32;
            let height = item.get("height").and_then(Value::as_i64).unwrap_or(0) as i32;
            if file_id <= 0 || width <= 0 || height <= 0 {
                return None;
            }
            Some(VideoAlternative {
                id: item.get("id").and_then(Value::as_i64).unwrap_or(0),
                width,
                height,
                codec: item
                    .get("codec")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                file_id,
                file_size,
            })
        })
        .collect();
    out.sort_by_key(|item| std::cmp::Reverse(item.width.saturating_mul(item.height)));
    out
}

// 媒体缩略图句柄（入站 JSON 实现）。
//
// 直接走 [media_thumbnail_of_legacy]（长尾构造器都由它处理）。
pub fn media_thumbnail_of(
    content: &Value,
    kind: &str,
    min_side: i32,
) -> Option<super::models::AvatarPhoto> {
    media_thumbnail_of_legacy(content, kind, min_side)
}

/// 由 TDLib 的 `sticker` 对象（`messageSticker.sticker` / `animated_emoji.sticker`）
/// 解析贴纸显示模型：尺寸、格式、整份文件与缩略图。
///
/// TDLib 结构（`assets/td_api.tl`）：
/// `sticker id set_id width height emoji format full_type thumbnail sticker`
/// 其中 `sticker` 字段是整份文件 `file`，`thumbnail.file` 是静态预览文件。
/// 礼物贴纸 / 收藏夹图标等复用同一份 sticker JSON 解析。
pub fn sticker_item_from_json(sticker: &Value) -> StickerItem {
    sticker_item(sticker)
}

fn sticker_item(sticker: &Value) -> StickerItem {
    let int_of = |ptr: &str| super::models::int_at(sticker, ptr).unwrap_or(0) as i32;
    let text_of = |ptr: &str| {
        sticker
            .pointer(ptr)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let format = match text_of("/format/@type").as_str() {
        "stickerFormatTgs" => StickerFormat::Tgs,
        "stickerFormatWebp" => StickerFormat::Webp,
        "stickerFormatWebm" => StickerFormat::Webm,
        _ => StickerFormat::Unknown,
    };
    // 整份贴纸文件：`sticker.sticker`；某些动画 emoji 结构里正好也叫 `sticker`。
    let file = sticker.get("sticker").unwrap_or(&Value::Null);
    let file_id = super::models::int_field(file, "id").unwrap_or(0) as i32;
    let local_path = super::models::local_path_from_file(file);
    let thumbnail = sticker
        .pointer("/thumbnail/file")
        .and_then(|file| AvatarPhoto::from_file(file, None));
    let full_type = text_of("/full_type/@type");
    StickerItem {
        emoji: text_of("/emoji"),
        set_name: text_of("/set_name"),
        // set_id 是 int64：不能复用上面的 i32 int_of，否则长 id 会被截断。
        set_id: super::models::int_at(sticker, "/set_id").unwrap_or(0),
        width: int_of("/width"),
        height: int_of("/height"),
        // TDLib 没有 is_animated：动画与否由 format 决定（TGS/WebM 动画、WebP 静态）。
        animated: matches!(format, StickerFormat::Tgs | StickerFormat::Webm),
        format,
        file_id,
        local_path,
        thumbnail,
        custom_emoji: full_type == "stickerFullTypeCustomEmoji",
    }
}

/// 由 TDLib message.content 解析出内容视图。
/// 服务消息只搬运 kind + data，文案由 `store::service_text` 统一生成。
pub fn service_msg_from_json(content: &Value) -> Option<ServiceMsg> {
    let kind = content.get("@type").and_then(Value::as_str)?;
    is_service_type(kind).then(|| ServiceMsg {
        kind: kind.to_owned(),
        text: String::new(),
        data: content.clone(),
        member_names: Vec::new(),
        checklist: None,
    })
}

/// 服务消息文案里要用到的其它用户名（按 id 顺序解析好，渲染器直接用）。
///
/// `user.FullName()`；本端渲染器在 UI 层没有 users 表，所以在解析这条消息时
/// （这里能拿到 users）先把名字解出来。取不到的 id 留空串，渲染器会报「缺字段」。
pub(crate) fn service_member_names(content: &Value, users: &HashMap<i64, UserInfo>) -> Vec<String> {
    let kind = content
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let ids: Vec<i64> = match kind {
        "messageChatAddMembers" => content
            .get("member_user_ids")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(super::models::int_of).collect())
            .unwrap_or_default(),
        "messageChatDeleteMember" | "messageInviteVideoChatParticipants" => content
            .get("user_id")
            .and_then(super::models::int_of)
            .into_iter()
            .collect(),
        // 普通会话里全局默认计时器生效时，`from_user_id` 是「默认设置被套用」的用户；
        // 渲染层需要他的名字。
        "messageChatSetMessageAutoDeleteTime" => content
            .get("from_user_id")
            .and_then(super::models::int_of)
            .filter(|id| *id != 0)
            .into_iter()
            .collect(),
        "messageChatAddedToCommunity"
        | "messageChatRemovedFromCommunity"
        | "messageChatJoinFromCommunity" => Vec::new(),
        _ => Vec::new(),
    };
    ids.into_iter()
        .map(|id| {
            users
                .get(&id)
                .map(|user| user.display())
                .unwrap_or_default()
        })
        .collect()
}

/// 由 TDLib message.content 解析出内容视图（入站 JSON 实现）。
///
/// 服务消息 / 长尾内容统一走 [content_from_json_legacy]。
pub fn content_from_json(content: &Value) -> MessageContent {
    let parsed = content_from_json_legacy(content);
    // 自动下载闸门要按 file_id 判断「这是整份媒体还是缩略图」，
    // 所以在解析出口统一登记一次，不去改十几个分支。
    register_auto_download_kind(&parsed);
    parsed
}

/// 把「整份媒体」的 file_id → 种类 + 体积登记给自动下载闸门。
///
/// 缩略图 / 头像 / 贴纸封面不登记（闸门对未登记的 file_id 一律放行）。
fn register_auto_download_kind(content: &MessageContent) {
    use crate::settings::auto_download::AutoMediaKind;
    let entry = match content {
        MessageContent::Media(media) => Some((
            match media.media {
                MediaType::Photo | MediaType::Story => AutoMediaKind::Photo,
                MediaType::Video | MediaType::Animation | MediaType::Paid => AutoMediaKind::Video,
            },
            media.file_id,
            media.file_size,
        )),
        MessageContent::File(file) => Some((AutoMediaKind::File, file.file_id, file.size)),
        MessageContent::Voice(voice) => Some((AutoMediaKind::File, voice.file_id, voice.file_size)),
        _ => None,
    };
    if let Some((kind, file_id, size)) = entry {
        crate::store::media_files::note_kind(file_id, kind, size);
    }
}

fn content_from_json_legacy(content: &Value) -> MessageContent {
    let kind = content
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let text_at = |ptr: &str| {
        content
            .pointer(ptr)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    // 新版 TDLib 的 int64 字段（media_album_id / effect_id / 文件大小等）可能是数字，
    // 也可能是数字字符串，统一走能接受两种形态的解析，否则相册分组与文件大小会是 0。
    let int_at = |ptr: &str| super::models::int_at(content, ptr).unwrap_or(0);
    let bool_at = |ptr: &str| {
        content
            .pointer(ptr)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };

    if is_service_type(kind) {
        return MessageContent::Service(service_msg_from_json(content).unwrap_or_else(|| {
            ServiceMsg {
                kind: kind.to_owned(),
                text: String::new(),
                data: content.clone(),
                member_names: Vec::new(),
                checklist: None,
            }
        }));
    }

    match kind {
        "messageText" => {
            // 链接预览字段：优先 `link_preview_options`，兼容 `link_preview`。
            let preview = link_preview_of(content);
            let mut entities = text_entities_from_json(content.pointer("/text/entities"));
            let mut text = text_at("/text/text");
            // 日期实体的正文只是占位符：按 formatting_type 重算显示文本并同步偏移。
            normalize_date_entities(&mut text, &mut entities);
            MessageContent::Text(TextContent {
                text,
                preview,
                entities,
            })
        }
        "messagePhoto" | "messageVideo" | "messageAnimation" | "messageStory"
        | "messagePaidMedia" => {
            let media = match kind {
                "messageVideo" => MediaType::Video,
                "messageAnimation" => MediaType::Animation,
                "messageStory" => MediaType::Story,
                "messagePaidMedia" => MediaType::Paid,
                _ => MediaType::Photo,
            };
            // messageStory 的 TDLib schema 只有 story_poster_chat_id / story_id / via_mention；
            // 部分数据源会在 content 里附带嵌套 story 对象，按实际 JSON 结构有就解析。
            let story = if kind == "messageStory" {
                let poster_chat_id = int_at("/story_poster_chat_id");
                let story_id = int_at("/story_id") as i32;
                let via_mention = bool_at("/via_mention");
                let nested = content.get("story").filter(|story| !story.is_null());
                let item = nested.and_then(crate::store::stories::StoryItem::from_json);
                let expired = bool_at("/story/is_expired")
                    || bool_at("/is_expired")
                    || item.as_ref().is_some_and(|item| item.is_expired);
                let state = if expired {
                    crate::store::stories::StoryCardState::Expired
                } else if item.is_some() {
                    crate::store::stories::StoryCardState::Ready
                } else {
                    crate::store::stories::StoryCardState::Idle
                };
                Some(StoryMessage {
                    poster_chat_id,
                    story_id,
                    via_mention,
                    state,
                    item,
                    publisher: StoryPublisher::default(),
                })
            } else {
                None
            };
            // 宽高：图片在 photo.sizes 里，视频/动图在自身 width/height
            let mut width = int_at("/video/width") as i32;
            let mut height = int_at("/video/height") as i32;
            if width == 0 {
                if let Some(sizes) = content.pointer("/photo/sizes").and_then(Value::as_array) {
                    if let Some(last) = sizes.last() {
                        width = last.get("width").and_then(Value::as_i64).unwrap_or(0) as i32;
                        height = last.get("height").and_then(Value::as_i64).unwrap_or(0) as i32;
                    }
                }
            }
            if width == 0 {
                width = int_at("/animation/width") as i32;
                height = int_at("/animation/height") as i32;
            }
            // 缩略图句柄：图片走 `photo.sizes`，视频 / 动图走各自 `thumbnail.file`。
            let photo = media_thumbnail_of(content, kind, 640);
            // 查看器大图：只有图片有更多尺寸可选，视频/动图只能用封面。
            let photo_full = if media == MediaType::Photo {
                content
                    .pointer("/photo/sizes")
                    .and_then(Value::as_array)
                    .filter(|sizes| !sizes.is_empty())
                    .and_then(|_| {
                        content
                            .get("photo")
                            .and_then(|photo| super::models::AvatarPhoto::from_json(photo, 1600))
                    })
            } else {
                None
            };
            // 视频/动图的整份文件在 `video.video` / `animation.animation` 里：只有下载完成时
            // 才有本地路径。这里记下来，查看器打开就能直接播本地文件，不必再走一遍流式；
            // 消息到达之后才下载完的由 `store::media_files` 补齐（updateFile 不回写消息）。
            let media_file = content
                .pointer("/video/video")
                .or_else(|| content.pointer("/animation/animation"))
                .unwrap_or(&Value::Null);
            let mut media_content = MediaContent {
                media,
                photo,
                photo_full,
                alternative_videos: video_alternatives(content, &media),
                caption: text_at("/caption/text"),
                // caption 的实体一并留下：媒体消息的引用块 / 标签 / 粗体都靠它，
                // 只留纯文本会让这些实体整体丢失（见字段注释）。
                caption_entities: text_entities_from_json(content.pointer("/caption/entities")),
                // 图片 / 视频 / 动图的「说明在上」开关：编辑说明要原样回传。
                show_caption_above_media: bool_at("/show_caption_above_media"),
                width,
                height,
                // 动图的时长/文件名/大小在 `animation` 里，不是 `video`；两者都试一遍。
                duration: int_at("/video/duration").max(int_at("/animation/duration")) as i32,
                file_name: {
                    let video = text_at("/video/file_name");
                    if video.is_empty() {
                        text_at("/animation/file_name")
                    } else {
                        video
                    }
                },
                file_size: int_at("/video/video/size").max(int_at("/animation/animation/size")),
                // TDLib 的 `has_spoiler` 在 message 内容根上（见 assets/td_api.tl 的
                // messagePhoto / messageVideo / messageAnimation），不在 photo/video 对象里。
                // 必须优先读内容根上的字段，否则真实 TDLib 数据无法显示媒体剧透。
                spoiler: bool_at("/has_spoiler")
                    || bool_at("/photo/has_spoiler")
                    || bool_at("/video/has_spoiler")
                    || bool_at("/animation/has_spoiler"),
                album_id: int_at("/media_album_id"),
                local_path: super::models::local_path_from_file(media_file),
                // 视频/动图的文件在 `video.video` / `animation.animation` 里。
                file_id: int_at("/video/video/id").max(int_at("/animation/animation/id")) as i32,
                supports_streaming: bool_at("/video/video/supports_streaming")
                    || bool_at("/animation/animation/supports_streaming"),
                mime_type: {
                    let video = text_at("/video/mime_type");
                    if video.is_empty() {
                        text_at("/animation/mime_type")
                    } else {
                        video
                    }
                },
                // 秘密聊天由调用方（store 层）覆盖；默认 false。
                secret: false,
                story: None,
            };
            if let Some(story) = story {
                if let Some(item) = story.item.as_ref() {
                    media_content.photo = item.photo.clone();
                    media_content.duration = item.duration.round() as i32;
                }
                // 故事卡片固定 9:16，不依赖回包里的宽高。
                media_content.width = 720;
                media_content.height = 1280;
                media_content.story = Some(story);
            }
            MessageContent::Media(media_content)
        }
        "messageSticker" => {
            let mut item = sticker_item(content.get("sticker").unwrap_or(&Value::Null));
            item.emoji = if item.emoji.is_empty() {
                text_at("/sticker/emoji")
            } else {
                item.emoji
            };
            MessageContent::Sticker(item)
        }
        "messageAnimatedEmoji" => {
            // 整条消息是一个自定义 emoji（不是正文里的内联 emoji）：
            // 尺寸取 `sticker_width/sticker_height`（没有就退回贴纸自身宽高），
            // 动画源与普通贴纸相同（`animated_emoji.sticker.sticker`）。
            let mut item = sticker_item(
                content
                    .pointer("/animated_emoji/sticker")
                    .unwrap_or(&Value::Null),
            );
            let width = int_at("/animated_emoji/sticker_width") as i32;
            let height = int_at("/animated_emoji/sticker_height") as i32;
            if width > 0 && height > 0 {
                item.width = width;
                item.height = height;
            }
            item.custom_emoji = true;
            item.emoji = if item.emoji.is_empty() {
                text_at("/emoji")
            } else {
                item.emoji
            };
            MessageContent::Sticker(item)
        }
        "messageDice" => MessageContent::Dice(DiceItem {
            emoji: text_at("/emoji"),
            value: int_at("/value") as i32,
            initial_state: dice_state_from_json(content.get("initial_state")),
            final_state: dice_state_from_json(content.get("final_state")),
            success_animation_frame_number: int_at("/success_animation_frame_number") as i32,
        }),
        "messageVoiceNote" => MessageContent::Voice(VoiceItem {
            video_note: false,
            duration: int_at("/voice_note/duration") as i32,
            waveform: waveform_of(content, "/voice_note/waveform"),
            // is_listened 在 messageVoiceNote 上（顶层），不在 voice_note 里。
            listened: bool_at("/is_listened") || bool_at("/voice_note/is_listened"),
            transcript: speech_transcript(content),
            transcript_pending: speech_pending(content),
            // 语音条没有封面：波形自己就是它的「画面」。
            thumb: None,
            // 语音条的整份文件（播放要它；和圆视频同一个字段空间）。
            file_id: super::models::int_field(
                content.pointer("/voice_note/voice").unwrap_or(&Value::Null),
                "id",
            )
            .unwrap_or(0) as i32,
            file_size: super::models::int_field(
                content.pointer("/voice_note/voice").unwrap_or(&Value::Null),
                "size",
            )
            .unwrap_or(0),
            local_path: super::models::local_path_from_file(
                content.pointer("/voice_note/voice").unwrap_or(&Value::Null),
            ),
        }),
        "messageVideoNote" => {
            // 圆视频的整份文件在 `video_note.video`：后续圆视频播放器按 file_id 取本地
            // 路径 / 建流式源。voice.rs 的界面使用这份数据。
            let file = content.pointer("/video_note/video").unwrap_or(&Value::Null);
            MessageContent::Voice(VoiceItem {
                video_note: true,
                duration: int_at("/video_note/duration") as i32,
                waveform: waveform_of(content, "/video_note/waveform"),
                // is_viewed 同样在 content 顶层。
                listened: bool_at("/is_viewed") || bool_at("/video_note/is_viewed"),
                transcript: speech_transcript(content),
                transcript_pending: speech_pending(content),
                file_id: super::models::int_field(file, "id").unwrap_or(0) as i32,
                file_size: super::models::int_field(file, "size").unwrap_or(0),
                local_path: super::models::local_path_from_file(file),
                thumb: video_note_thumbnail(content),
            })
        }
        "messageDocument" | "messageAudio" => {
            let audio = kind == "messageAudio";
            let (name, size) = if audio {
                (text_at("/audio/file_name"), int_at("/audio/audio/size"))
            } else {
                (
                    text_at("/document/file_name"),
                    int_at("/document/document/size"),
                )
            };
            // 封面：音频取 album_cover_thumbnail，文档取 thumbnail；都没有时用 minithumbnail 兜底。
            let thumb = if audio {
                audio_cover_from_content(content)
            } else {
                thumbnail_cover(
                    content,
                    "/document/thumbnail",
                    "/document/minithumbnail/data",
                )
            };
            // 整份文件在 `audio.audio` / `document.document`：下载完成后才能播放，
            // 播放器先查 store::media_files（updateFile 登记），再退回这里的 local_path。
            let file = content
                .pointer(if audio {
                    "/audio/audio"
                } else {
                    "/document/document"
                })
                .unwrap_or(&Value::Null);
            MessageContent::File(FileItem {
                name,
                size,
                audio,
                duration: int_at("/audio/duration") as i32,
                performer: text_at("/audio/performer"),
                title: text_at("/audio/title"),
                album_id: int_at("/media_album_id"),
                // 文件和音频都能带正文（真实样本里音频几乎都有 caption）。
                caption: text_at("/caption/text"),
                caption_entities: text_entities_from_json(content.pointer("/caption/entities")),
                thumb,
                local_path: super::models::local_path_from_file(file),
                file_id: super::models::int_field(file, "id").unwrap_or(0) as i32,
                mime_type: {
                    let mime = text_at(if audio {
                        "/audio/mime_type"
                    } else {
                        "/document/mime_type"
                    });
                    mime
                },
            })
        }
        "messageContact" => {
            let first = text_at("/contact/first_name");
            let last = text_at("/contact/last_name");
            let name = format!("{} {}", first, last).trim().to_owned();
            MessageContent::Contact(ContactMsg {
                name,
                phone: text_at("/contact/phone_number"),
                user_id: int_at("/contact/user_id"),
                deleted: false,
                // 照片 / 底色在 `message_from_json_with_chat_title` 出口按 users 表补。
                photo: None,
                accent: None,
                background_emoji: None,
            })
        }
        "messageLocation" | "messageLiveLocation" | "messageVenue" => {
            let loc_kind = match kind {
                "messageLiveLocation" => LocationKind::LiveLocation,
                "messageVenue" => LocationKind::Venue,
                _ => LocationKind::Location,
            };
            let (title, address, latitude, longitude) = if loc_kind == LocationKind::Venue {
                (
                    text_at("/venue/title"),
                    text_at("/venue/address"),
                    content
                        .pointer("/venue/location/latitude")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                    content
                        .pointer("/venue/location/longitude")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                )
            } else {
                (
                    String::new(),
                    String::new(),
                    content
                        .pointer("/location/latitude")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                    content
                        .pointer("/location/longitude")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                )
            };
            MessageContent::Location(LocationMsg {
                kind: loc_kind,
                title,
                address,
                latitude,
                longitude,
                live_period: int_at("/location/live_period") as i32,
            })
        }
        "messagePoll" => {
            // 测验的正确答案在 `pollTypeQuiz.correct_option_ids`（0-based 下标）里，
            // 先取出来，解析每个选项时按下标回填 `correct`——不能按「票数最高」猜。
            let correct_indices = content
                .pointer("/poll/type/correct_option_ids")
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(|id| id.as_i64())
                        .filter(|id| *id >= 0)
                        .map(|id| id as usize)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let mut options: Vec<PollOption> = content
                .pointer("/poll/options")
                .and_then(Value::as_array)
                .map(|options| {
                    options
                        .iter()
                        .enumerate()
                        .map(|(index, option)| PollOption {
                            index: index as i32,
                            id: option
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            text_entities: text_entities_from_json(
                                option.get("text").and_then(|text| text.get("entities")),
                            ),
                            text: option
                                .pointer("/text/text")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            voter_count: option
                                .get("voter_count")
                                .and_then(Value::as_i64)
                                .unwrap_or(0) as i32,
                            percent: option
                                .get("vote_percentage")
                                .and_then(Value::as_i64)
                                .unwrap_or(0) as i32,
                            chosen: option
                                .get("is_chosen")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            being_chosen: option
                                .get("is_being_chosen")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            // 先读 pollOption.is_correct；字段缺失时回落到
                            // pollTypeQuiz.correct_option_ids 的下标匹配。
                            correct: option
                                .get("is_correct")
                                .and_then(Value::as_bool)
                                .unwrap_or_else(|| correct_indices.contains(&index)),
                            recent_voters: option
                                .get("recent_voter_ids")
                                .and_then(Value::as_array)
                                .map(|voters| {
                                    voters
                                        .iter()
                                        .filter_map(sender_id_of)
                                        .map(|id| PollVoter {
                                            id,
                                            ..Default::default()
                                        })
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default(),
                            // 选项右侧的 48pt 小图 / 贴纸 / 链接方块。
                            media: poll_media_from_json(option.get("media")),
                        })
                        .collect()
                })
                .unwrap_or_default();
            // TDLib `poll.option_order` 是服务端为当前用户确定的展示顺序（乱序投票）。
            // 只接受完整的 0..len 排列；数据不完整时保留 TDLib 原始数组顺序，绝不丢选项。
            let option_order = content
                .pointer("/poll/option_order")
                .and_then(Value::as_array)
                .map(|order| {
                    order
                        .iter()
                        .filter_map(Value::as_i64)
                        .filter(|index| *index >= 0)
                        .map(|index| index as usize)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let valid_order = option_order.len() == options.len()
                && option_order.iter().all(|index| *index < options.len())
                && option_order
                    .iter()
                    .enumerate()
                    .all(|(position, index)| !option_order[..position].contains(index));
            if valid_order {
                let original = options;
                options = option_order
                    .into_iter()
                    .filter_map(|index| original.get(index).cloned())
                    .collect();
            }
            let poll_type = content.pointer("/poll/type");
            MessageContent::Poll(PollMsg {
                question: text_at("/poll/question/text"),
                question_entities: text_entities_from_json(
                    content.pointer("/poll/question/entities"),
                ),
                // media 在 **messagePoll 根**上（与 poll / description 平级），
                // 不是 /poll/media：`messagePoll poll description media can_add_option`
                // （assets/td_api.tl:5829）。读错路径会让带封面的投票退化成纯文字。
                media: poll_media_from_json(content.get("media")),
                // 描述在 messagePoll 根上（与 poll 平级），不是 poll 的子字段。
                description: content
                    .pointer("/description/text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                description_entities: text_entities_from_json(
                    content.pointer("/description/entities"),
                ),
                options,
                total_voters: int_at("/poll/total_voter_count") as i32,
                closed: bool_at("/poll/is_closed"),
                anonymous: content
                    .pointer("/poll/is_anonymous")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                kind: text_at("/poll/type/@type"),
                // 这两个开关在 `Poll` 根上（td_api.tl：poll.allows_multiple_answers /
                // poll.allows_revoting），不在 `pollType` 里；只读 pollType 会把多选投票
                // 画成单选，并隐藏「重新投票」。保留 type 路径作为兼容字段的兜底。
                allow_multiple_answers: bool_at("/poll/allows_multiple_answers")
                    || bool_at("/poll/type/allow_multiple_answers"),
                allow_revoting: bool_at("/poll/allows_revoting")
                    || bool_at("/poll/type/allow_revoting"),
                vote_restriction: text_at("/poll/vote_restriction_reason/@type"),
                can_see_results: content
                    .pointer("/poll/can_see_results")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                explanation: poll_type
                    .and_then(|value| value.pointer("/explanation/text"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                explanation_entities: text_entities_from_json(
                    poll_type.and_then(|value| value.pointer("/explanation/entities")),
                ),
                explanation_media: poll_media_from_json(
                    poll_type.and_then(|value| value.get("explanation_media")),
                ),
            })
        }
        "messageCall" => MessageContent::Call(CallMsg {
            outgoing: bool_at("/is_outgoing"),
            video: bool_at("/is_video"),
            duration: int_at("/duration") as i32,
            reason: text_at("/discard_reason/@type"),
        }),
        "messageRichMessage" => MessageContent::Rich(super::rich::RichMessage::from_json(
            content.get("message").unwrap_or(&Value::Null),
        )),
        other => {
            if std::env::var_os("TD_DEBUG_MSG").is_some() {
                eprintln!("[content] unhandled {other}");
            }
            MessageContent::Raw(RawContent {
                kind: other.to_owned(),
                data: content.clone(),
            })
        }
    }
}

/// `photo.sizes` 里最大那一档的宽高（等价物）。
///
/// 投票媒体 / 消息图片都用它决定显示比例：`sizes[0]` 是最小的缩略图（40×19），
/// 拿它算尺寸会把媒体盒压成一条。没有 sizes 时返回 (0, 0)，由调用方按 4:3 兜底。
fn photo_big_size(photo: Option<&Value>) -> (i32, i32) {
    let Some(sizes) = photo
        .and_then(|photo| photo.get("sizes"))
        .and_then(Value::as_array)
    else {
        return (0, 0);
    };
    let mut best = (0i32, 0i32);
    let mut best_area = 0i64;
    for size in sizes {
        let w = size
            .get("width")
            .and_then(crate::store::models::int_of)
            .unwrap_or(0) as i32;
        let h = size
            .get("height")
            .and_then(crate::store::models::int_of)
            .unwrap_or(0) as i32;
        let area = w as i64 * h as i64;
        if area > best_area {
            best_area = area;
            best = (w, h);
        }
    }
    best
}

/// 解析投票卡顶部 / 选项右侧的媒体（TDLib `PollMedia`）。
///
/// 把八种构造器归一成三种画法：
/// - 图片类（photo / animation / video）→ 缩略图，视频叠播放角标；
/// - 贴纸 → 贴纸渲染；
/// - 其余（audio / document / link / location / venue）→ 一行文字或文件行。
/// 这里保留足够的字段让 UI 决定，解析不到就返回 `None`（不 panic、不画空块）。
fn poll_media_from_json(value: Option<&Value>) -> Option<PollMediaItem> {
    let media = value.filter(|value| !value.is_null())?;
    // 调试钩子：把**真实** TDLib 下发的 PollMedia JSON 原样打出来。
    // 为什么需要：`run-data/.../diagnostics/*.jsonl` 是历史快照，字段形态会随
    // TDLib 版本 / 消息变化（例如 pollMediaPhoto 的 video 字段在某版本前不出现），
    // 拿旧快照判定「这是静态图」会直接判错。用 TD_POLL_DEBUG 守卫，正式构建零影响。
    if std::env::var_os("TD_POLL_DEBUG").is_some() {
        eprintln!(
            "[poll-media] {} {}",
            media
                .get("@type")
                .and_then(Value::as_str)
                .unwrap_or("<no @type>"),
            serde_json::to_string(media).unwrap_or_default()
        );
    }
    let kind_name = media.get("@type").and_then(Value::as_str)?;
    let str_at = |ptr: &str| -> String {
        media
            .pointer(ptr)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let int_at = |ptr: &str| -> i32 {
        media
            .pointer(ptr)
            .and_then(crate::store::models::int_of)
            .unwrap_or(0) as i32
    };
    let mut item = PollMediaItem {
        kind: match kind_name {
            "pollMediaPhoto" => PollMediaKind::Photo,
            "pollMediaSticker" => PollMediaKind::Sticker,
            "pollMediaAnimation" => PollMediaKind::Animation,
            "pollMediaVideo" => PollMediaKind::Video,
            "pollMediaAudio" => PollMediaKind::Audio,
            "pollMediaDocument" => PollMediaKind::Document,
            "pollMediaLink" => PollMediaKind::Link,
            "pollMediaLocation" | "pollMediaVenue" => PollMediaKind::Location,
            _ => return None,
        },
        ..Default::default()
    };
    match item.kind {
        // pollMediaPhoto 的 photo 是一个 photo 对象（带 sizes）。
        //
        // 注意两点（真实数据 + 示例数据都覆盖）：
        // 1. `video` 节点**可能整个不存在**（静态图投票就是这种），也可能显式是
        //    `null`；只有它是**非 null 对象**时才算「视频封面」，否则就是一张图。
        //    点了却打不开播放器（没有视频文件）。
        // 2. 宽高要取 `photo.sizes` 里**最大**那一档（`Photo.GetBig()`）
        //    取 sizes[0] 会拿到 40×19 的 minithumbnail 尺寸，媒体盒被算得极小。
        PollMediaKind::Photo => {
            item.photo = media
                .get("photo")
                .and_then(|photo| AvatarPhoto::from_json(photo, 640));
            let (big_w, big_h) = photo_big_size(media.get("photo"));
            item.width = big_w;
            item.height = big_h;
            // 只有**真的带视频对象**才升级成视频（PollMediaPhoto 的 video 字段）。
            if let Some(video) = media.get("video").filter(|video| video.is_object()) {
                let _ = video;
                item.kind = PollMediaKind::Video;
                item.file_id = int_at("/video/video/id");
                item.file_size = int_at("/video/video/size") as i64;
                item.local_path = media
                    .pointer("/video/video")
                    .and_then(crate::store::models::local_path_from_file);
                item.width = int_at("/video/width").max(item.width);
                item.height = int_at("/video/height").max(item.height);
                item.duration = int_at("/video/duration");
            }
        }
        PollMediaKind::Video => {
            item.photo = media
                .get("video")
                .and_then(|video| thumbnail_cover(video, "/thumbnail", "/minithumbnail/data"))
                .or_else(|| {
                    media
                        .get("cover")
                        .and_then(|cover| AvatarPhoto::from_json(cover, 640))
                });
            // pollMediaVideo 的尺寸有两个来源，优先级不同：
            // 1. `video.width/height` 是**视频画面**的尺寸（真实比例，用来算显示盒子）；
            // 2. `video.thumbnail.width/height` 只是封面缩略图的尺寸（320×301 这种），
            //    用它算盒子会把 1148×1080 的竖视频画成接近正方形。
            // 实际数据示例：width=1148、height=1080，
            // 而 thumbnail 是 320×301 —— 两者比例接近但绝不能互相顶替。
            item.width = int_at("/video/width");
            item.height = int_at("/video/height");
            item.duration = int_at("/video/duration");
            item.file_name = str_at("/video/file_name");
            // video.video 是完整视频文件（缩略图只是封面）：播放器要的是这一个。
            item.file_id = int_at("/video/video/id");
            // 播放器要用的字节数与本地路径。TDLib 的 `video.size` 是完整视频大小，
            // `local.path` 只有下载完成后才非空；两者缺一都播不了（会 toast
            // 「媒体文件信息不完整」）。
            item.file_size = int_at("/video/video/size") as i64;
            item.local_path = media
                .pointer("/video/video")
                .and_then(crate::store::models::local_path_from_file);
        }
        PollMediaKind::Animation => {
            item.photo = media
                .get("animation")
                .and_then(|anim| thumbnail_cover(anim, "/thumbnail", "/minithumbnail/data"));
            item.width = int_at("/animation/width");
            item.height = int_at("/animation/height");
            item.duration = int_at("/animation/duration");
            // 动图同样走播放器：需要完整文件 id / 字节数 / 本地路径（gif 走图片查看器，
            // mp4 形态的动图走 GStreamer）。是否可播由调用方的 kind 决定，这里只备数据。
            item.file_id = int_at("/animation/animation/id");
            item.file_size = int_at("/animation/animation/size") as i64;
            item.local_path = media
                .pointer("/animation/animation")
                .and_then(crate::store::models::local_path_from_file);
            item.animated = true;
        }
        PollMediaKind::Sticker => {
            if let Some(sticker) = media.get("sticker") {
                let parsed = sticker_item_from_json(sticker);
                item.photo = parsed.thumbnail.clone();
                item.width = parsed.width;
                item.height = parsed.height;
                item.file_id = parsed.file_id;
                item.file_size = super::models::int_at(sticker, "/sticker/size").unwrap_or(0);
                item.local_path = parsed.local_path;
                item.sticker_format = parsed.format;
                item.animated = matches!(
                    parsed.format,
                    StickerFormat::Tgs | StickerFormat::Webp | StickerFormat::Webm
                );
            }
        }
        PollMediaKind::Audio => {
            item.photo = audio_cover_from_content(media);
            item.duration = int_at("/audio/duration");
            item.file_name = str_at("/audio/title");
            if item.file_name.is_empty() {
                item.file_name = str_at("/audio/file_name");
            }
            item.performer = str_at("/audio/performer");
            item.file_id = int_at("/audio/audio/id");
            item.file_size = int_at("/audio/audio/size") as i64;
            item.local_path = media
                .pointer("/audio/audio")
                .and_then(crate::store::models::local_path_from_file);
        }
        PollMediaKind::Document => {
            item.photo = media
                .get("document")
                .and_then(|doc| thumbnail_cover(doc, "/thumbnail", "/minithumbnail/data"));
            item.file_name = str_at("/document/file_name");
        }
        PollMediaKind::Link => {
            item.url = str_at("/url");
            item.site = str_at("/link_preview/site_name");
            item.title = str_at("/link_preview/title");
            item.description = str_at("/link_preview/description");
            if let Some(preview) = media.get("link_preview") {
                item.photo =
                    thumbnail_cover(preview, "/photo", "/minithumbnail/data").or_else(|| {
                        preview
                            .get("photo")
                            .and_then(|p| AvatarPhoto::from_json(p, 640))
                    });
            }
        }
        PollMediaKind::Location => {
            let title = str_at("/venue/title");
            let location = media
                .get("venue")
                .and_then(|venue| venue.get("location"))
                .or_else(|| media.get("location"));
            item.latitude = location
                .and_then(|location| location.get("latitude"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            item.longitude = location
                .and_then(|location| location.get("longitude"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            if !title.is_empty() {
                item.location_text = title;
            } else {
                item.location_text = format!("{:.4}, {:.4}", item.latitude, item.longitude);
            }
        }
    }
    Some(item)
}

/// 解析 `diceStickersRegular` / `diceStickersSlotMachine`。
fn dice_state_from_json(value: Option<&Value>) -> Option<DiceState> {
    let value = value.filter(|value| !value.is_null())?;
    match value.get("@type").and_then(Value::as_str)? {
        "diceStickersRegular" => Some(DiceState::Regular(sticker_item(
            value.get("sticker").unwrap_or(&Value::Null),
        ))),
        "diceStickersSlotMachine" => Some(DiceState::SlotMachine(DiceSlotMachine {
            background: sticker_item(value.get("background").unwrap_or(&Value::Null)),
            lever: sticker_item(value.get("lever").unwrap_or(&Value::Null)),
            left_reel: sticker_item(value.get("left_reel").unwrap_or(&Value::Null)),
            center_reel: sticker_item(value.get("center_reel").unwrap_or(&Value::Null)),
            right_reel: sticker_item(value.get("right_reel").unwrap_or(&Value::Null)),
        })),
        _ => None,
    }
}

/// 文本消息的链接预览。
///
/// 预览本体在 `content.link_preview`，`link_preview_options` 只提供生成选项
/// （`is_disabled = true` 表示用户主动关掉了预览，此时即使还有残留的 url 也不展示）。
fn link_preview_of(content: &Value) -> Option<LinkPreview> {
    let options = content
        .get("link_preview_options")
        .filter(|v| v.is_object());
    let source = content.get("link_preview").filter(|v| v.is_object())?;
    if options
        .and_then(|options| options.get("is_disabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }
    // 预览本体在 `link_preview`；`link_preview_options` 只是生成预览时使用的选项
    // （默认选项时为 null）。两者同时存在时只读 options 会丢掉标题 / 站点 /
    // 媒体 / 即时预览版本，所以这里以 `link_preview` 为准、options 只做兜底。
    let field = |key: &str| {
        source
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let option_str = |key: &str| {
        options
            .and_then(|options| options.get(key))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let option_bool = |key: &str| {
        options
            .and_then(|options| options.get(key))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    let site = field("site_name");
    let title = field("title");
    let author = field("author");
    // TDLib 的 `description` 是 `formattedText`（对象），旧版本 / 测试数据可能是字符串。
    let description = match source.get("description") {
        Some(Value::String(text)) => text.trim().to_owned(),
        Some(description) if description.is_object() => description
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned(),
        _ => String::new(),
    };
    let url = {
        let url = field("url");
        if url.is_empty() {
            option_str("url")
        } else {
            url
        }
    };
    let instant_view_version = source
        .get("instant_view_version")
        .and_then(super::models::int_of)
        .unwrap_or(0)
        .clamp(0, i32::MAX as i64) as i32;
    let preview_type = source.get("type").unwrap_or(&Value::Null);
    let force_large_media = option_bool("force_large_media");
    let force_small_media = option_bool("force_small_media");
    let show_large_media = source
        .get("show_large_media")
        .and_then(Value::as_bool)
        .unwrap_or(force_large_media && !force_small_media);
    let show_above_text = source
        .get("show_above_text")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || option_bool("show_above_text");
    // 大图按卡片内容宽（~310pt × 2x）取档；小图 160px 就够，别为 64pt 缩略图拉原图。
    let min_side = if show_large_media {
        PREVIEW_MEDIA_LARGE_SIDE
    } else {
        PREVIEW_MEDIA_THUMB_SIDE
    };
    let media = link_preview_media_of(preview_type, min_side);
    // 只有 url、没有站点 / 标题 / 署名 / 描述、也没有可展示的图时没有内容可画，
    // 交给正文里的实体链接就好。
    if site.is_empty()
        && title.is_empty()
        && author.is_empty()
        && description.is_empty()
        && media.is_none()
        && (instant_view_version == 0 || url.is_empty())
    {
        return None;
    }
    let (photo, media_kind, media_width, media_height) = match media {
        Some(media) => (Some(media.photo), media.kind, media.width, media.height),
        None => (None, LinkPreviewMediaKind::Photo, 0, 0),
    };
    Some(LinkPreview {
        site,
        title,
        author,
        description,
        url,
        instant_view_version,
        above_text: show_above_text,
        photo,
        media_kind,
        media_width,
        media_height,
        show_large_media,
    })
}

// ── 链接预览媒体 ────────────────────────────────────────────────────────────

/// 大图挑档用的最长边下限：卡片内容宽 ~310pt，2x 屏下 640px 才不会糊。
const PREVIEW_MEDIA_LARGE_SIDE: i32 = 640;
/// 小图（64×64 缩略图）够用的最长边。
const PREVIEW_MEDIA_THUMB_SIDE: i32 = 160;

/// 抽出来的预览媒体：文件句柄 + 种类 + 原始宽高（0 = TDLib 没给）。
#[derive(Debug, Clone)]
struct PreviewMedia {
    photo: super::models::AvatarPhoto,
    kind: LinkPreviewMediaKind,
    width: i32,
    height: i32,
}

impl PreviewMedia {
    /// 落定种类；缩略图没带宽高时用容器（video / sticker）自己的宽高补。
    fn with_fallback_size(mut self, width: i32, height: i32, kind: LinkPreviewMediaKind) -> Self {
        if self.width <= 0 || self.height <= 0 {
            self.width = width;
            self.height = height;
        }
        self.kind = kind;
        self
    }
}

/// photo 对象（sizes 数组）→ 预览媒体。
fn preview_photo_of(photo: Option<&Value>, min_side: i32) -> Option<PreviewMedia> {
    let photo = photo.filter(|photo| !photo.is_null())?;
    let handle = super::models::AvatarPhoto::from_json(photo, min_side)?;
    let (width, height) = photo_largest_size(photo);
    Some(PreviewMedia {
        photo: handle,
        kind: LinkPreviewMediaKind::Photo,
        width,
        height,
    })
}

/// photo.sizes 里面积最大一档的宽高（0,0 = 没有可用档位）。
///
/// 大图比例必须按最大档算：挑中的下载档可能是方图缩略档，拿它当比例
/// 会把 16:9 的封面画成正方形。
fn photo_largest_size(photo: &Value) -> (i32, i32) {
    let Some(sizes) = photo.get("sizes").and_then(Value::as_array) else {
        return (0, 0);
    };
    let mut best = (0, 0);
    let mut best_area = 0i64;
    for size in sizes {
        let width = size.get("width").and_then(Value::as_i64).unwrap_or(0) as i32;
        let height = size.get("height").and_then(Value::as_i64).unwrap_or(0) as i32;
        if width <= 0 || height <= 0 {
            continue;
        }
        let area = width as i64 * height as i64;
        if area >= best_area {
            best = (width, height);
            best_area = area;
        }
    }
    best
}

/// thumbnail 的 format 是否为静态图档（WebP / JPEG / PNG）。
///
/// MPEG4 / GIF 是动态缩略图，图片管线解不了，直接跳过。
fn thumbnail_is_static(thumb: &Value) -> bool {
    match thumb.pointer("/format/@type").and_then(Value::as_str) {
        Some("thumbnailFormatMpeg4") | Some("thumbnailFormatGif") => false,
        _ => true,
    }
}

/// thumbnail 对象（只有 file / width / height，没有 sizes 数组）→ 预览媒体。
fn preview_thumbnail_of(thumb: Option<&Value>, mini_b64: Option<&str>) -> Option<PreviewMedia> {
    let thumb = thumb.filter(|thumb| !thumb.is_null())?;
    if !thumbnail_is_static(thumb) {
        return None;
    }
    let width = thumb.get("width").and_then(Value::as_i64).unwrap_or(0) as i32;
    let height = thumb.get("height").and_then(Value::as_i64).unwrap_or(0) as i32;
    let photo = thumb
        .get("file")
        .and_then(|file| super::models::AvatarPhoto::from_file(file, mini_b64))
        // 少数实现把 sizes 数组直接塞进 thumbnail。
        .or_else(|| super::models::AvatarPhoto::from_json(thumb, 320))?;
    Some(PreviewMedia {
        photo,
        kind: LinkPreviewMediaKind::Photo,
        width,
        height,
    })
}

/// 视频：静态缩略图优先，其次 video.cover / 相册式的 cover 照片。
fn preview_video_of(
    video: Option<&Value>,
    cover: Option<&Value>,
    min_side: i32,
) -> Option<PreviewMedia> {
    let Some(video) = video.filter(|video| !video.is_null()) else {
        return preview_photo_of(cover, min_side)
            .map(|media| media.with_fallback_size(0, 0, LinkPreviewMediaKind::Video));
    };
    let mini = video.pointer("/minithumbnail/data").and_then(Value::as_str);
    let width = video.get("width").and_then(Value::as_i64).unwrap_or(0) as i32;
    let height = video.get("height").and_then(Value::as_i64).unwrap_or(0) as i32;
    if let Some(media) = preview_thumbnail_of(video.get("thumbnail"), mini) {
        return Some(media.with_fallback_size(width, height, LinkPreviewMediaKind::Video));
    }
    // 相册视频经常没有 video.thumbnail，封面在 video.cover（与 messageVideo 同款）。
    preview_photo_of(video.get("cover"), min_side)
        .or_else(|| preview_photo_of(cover, min_side))
        .map(|media| media.with_fallback_size(width, height, LinkPreviewMediaKind::Video))
}

/// 动图：静态缩略图优先（GIF / WEBM 本体不能当图片解码）。
fn preview_animation_of(animation: Option<&Value>, min_side: i32) -> Option<PreviewMedia> {
    let animation = animation.filter(|value| !value.is_null())?;
    let mini = animation
        .pointer("/minithumbnail/data")
        .and_then(Value::as_str);
    let width = animation.get("width").and_then(Value::as_i64).unwrap_or(0) as i32;
    let height = animation.get("height").and_then(Value::as_i64).unwrap_or(0) as i32;
    preview_thumbnail_of(animation.get("thumbnail"), mini)
        .or_else(|| preview_photo_of(animation.get("thumbnail"), min_side))
        .map(|media| media.with_fallback_size(width, height, LinkPreviewMediaKind::Animation))
}

/// 相册：取第一张能静态画出来的照片 / 视频封面（画不出来的格子跳过）。
fn preview_album_of(media: Option<&Value>, min_side: i32) -> Option<PreviewMedia> {
    let items = media.and_then(Value::as_array)?;
    for item in items {
        let kind = item
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let found = match kind {
            "linkPreviewAlbumMediaPhoto" => preview_photo_of(item.get("photo"), min_side),
            "linkPreviewAlbumMediaVideo" => preview_video_of(item.get("video"), None, min_side),
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// 贴纸：动态贴纸（WEBM）与 TGS 都不当静态图解码，退回 thumbnail。
fn preview_sticker_of(sticker: Option<&Value>) -> Option<PreviewMedia> {
    let sticker = sticker.filter(|value| !value.is_null())?;
    let mini = sticker
        .pointer("/minithumbnail/data")
        .and_then(Value::as_str);
    let width = sticker.get("width").and_then(Value::as_i64).unwrap_or(0) as i32;
    let height = sticker.get("height").and_then(Value::as_i64).unwrap_or(0) as i32;
    preview_thumbnail_of(sticker.get("thumbnail"), mini)
        .map(|media| media.with_fallback_size(width, height, LinkPreviewMediaKind::Sticker))
}

/// 从 link_preview_options.type 里抽一张能静态展示的图。
///
/// 可静态展示的图按预览类型取：photo / article / app / webapp /
/// chat / user / boost / video chat 取 photo；video 取 thumbnail 或 cover；
/// animation / embedded*Player 取缩略图；album 取首张可用媒体；sticker 取缩略图。
fn link_preview_media_of(preview_type: &Value, min_side: i32) -> Option<PreviewMedia> {
    match preview_type
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "linkPreviewTypePhoto"
        | "linkPreviewTypeArticle"
        | "linkPreviewTypeApp"
        | "linkPreviewTypeWebApp"
        | "linkPreviewTypeChat"
        | "linkPreviewTypeDirectMessagesChat"
        | "linkPreviewTypeUser"
        | "linkPreviewTypeChannelBoost"
        | "linkPreviewTypeSupergroupBoost"
        | "linkPreviewTypeVideoChat" => preview_photo_of(preview_type.get("photo"), min_side),
        "linkPreviewTypeVideo" => preview_video_of(
            preview_type.get("video"),
            preview_type.get("cover"),
            min_side,
        ),
        "linkPreviewTypeAnimation" => preview_animation_of(preview_type.get("animation"), min_side),
        "linkPreviewTypeEmbeddedVideoPlayer" => {
            preview_video_of(preview_type.get("video"), None, min_side)
                .or_else(|| preview_photo_of(preview_type.get("thumbnail"), min_side))
        }
        "linkPreviewTypeEmbeddedAnimationPlayer" => {
            preview_animation_of(preview_type.get("animation"), min_side)
                .or_else(|| preview_photo_of(preview_type.get("thumbnail"), min_side))
        }
        "linkPreviewTypeEmbeddedAudioPlayer" => {
            preview_photo_of(preview_type.get("thumbnail"), min_side)
        }
        "linkPreviewTypeAlbum" => preview_album_of(preview_type.get("media"), min_side),
        "linkPreviewTypeSticker" => preview_sticker_of(preview_type.get("sticker")),
        _ => None,
    }
}

/// 取 `textQuote` 里的引文正文（纯文本）。
///
/// TDLib 结构（`assets/td_api.tl:3575`）：
///
/// ```text
/// textQuote text:formattedText rich_texts:vector<RichText> position:int32 is_manual:Bool
/// ```
///
/// 所以 `quote.text` 是 `formattedText` 对象，正文在 `quote.text.text`。
/// 富消息引用走 `rich_texts`（非空时 TDLib 忽略 `text`），按顺序拼成一段纯文本。
/// 兼容两种历史形态：`quote.text` 直接是字符串（老示例数据）、
/// `quote` 自己就是字符串。
fn reply_quote_text(quote: Option<&Value>) -> String {
    let Some(quote) = quote.filter(|value| !value.is_null()) else {
        return String::new();
    };
    if let Some(text) = quote.as_str() {
        return text.trim().to_owned();
    }
    // 富消息引用：`rich_texts` 非空时以它为准（TDLib 会忽略 `text`）。
    let rich = quote
        .get("rich_texts")
        .and_then(Value::as_array)
        .map(|texts| {
            texts
                .iter()
                .map(|text| super::rich::RichText::from_json(text, 0).plain())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    if !rich.trim().is_empty() {
        return rich.trim().to_owned();
    }
    let text = quote.get("text");
    // 正常形态：formattedText 对象。
    if let Some(text) = text
        .and_then(|text| text.get("text"))
        .and_then(Value::as_str)
    {
        return text.trim().to_owned();
    }
    // 兼容扁平字符串（示例数据 / 旧 TDLib 封装）。
    text.and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// 回复预览：TDLib 的 `messageReplyToMessage` 只带被引用消息的 chat_id / message_id，
/// 正文要么在 `quote`（用户引用的一段文字）里，要么要另查那条消息。
///
/// 拿不到引文与被引用内容时仍返回一个 `loading` 预览
/// 引用目标 id 留在 `MessageView::reply_to_id`，App 补拉后原位替换
/// （见 App::resolve_message_meta）。
fn reply_preview_of(message: &Value) -> Option<ReplyPreview> {
    let reply = message.get("reply_to")?;
    // 回复故事等其它形态暂不展示成引用块。
    if reply.get("@type").and_then(Value::as_str) != Some("messageReplyToMessage") {
        return None;
    }
    let sender_id = reply_origin_id(reply);
    let sender = reply_origin_label(reply);
    // TDLib 的 `quote` 是 `textQuote` 对象，正文在 `quote.text`——而它本身又是
    // `formattedText`（`{"@type":"formattedText","text":"…"}`），**不是字符串**。
    // 富消息引用还有 `rich_texts`（`vector<RichText>`），它非空时 `text` 会被 TDLib
    // 忽略，所以两条都要读。
    let quote = reply_quote_text(reply.get("quote"));
    // 「引用」= 用户手选了一段文字（`textQuote.is_manual`）；普通「回复」不带
    // 手选引文（自动引文 `is_manual = false` 也按回复画）。
    // 这个区分决定引用块正文行数上限与右上角引号图标，见 [ReplyPreview::quote]。
    let manual_quote = reply
        .pointer("/quote/is_manual")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // 部分 TDLib 版本会带被引用消息的 content 预览，有就用它拿正文与内容类型。
    let inner = reply.get("content").filter(|content| !content.is_null());
    let mut text = quote.to_owned();
    let mut kind = String::new();
    let mut photo = None;
    if let Some(inner) = inner {
        kind = inner
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        // 部分 TDLib 版本的 reply 里直接带被引用消息的 content：顺手取缩略图，
        // 省掉一次 getRepliedMessage 才能画出来的 36×36 小图。
        photo = media_thumbnail_of(inner, &kind, 160);
        // 回复到投票选项：预览展示被选中的那一项，而不是整张投票的类型占位。
        let poll_option_id = reply
            .get("poll_option_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !poll_option_id.is_empty() {
            if let Some(option_text) = inner
                .pointer("/poll/options")
                .and_then(Value::as_array)
                .and_then(|options| {
                    options.iter().find(|option| {
                        option.get("id").and_then(Value::as_str) == Some(poll_option_id)
                    })
                })
                .and_then(|option| option.pointer("/text/text"))
                .and_then(Value::as_str)
            {
                text = option_text.trim().to_string();
            }
        }
        // 手选引文就是用户要看的正文，**不能**被被引用消息的全文顶掉；
        // 只有普通回复（没有引文）才回落到目标消息的内容。
        if text.is_empty() && !manual_quote {
            text = reply_content_text(inner);
        }
    }
    let loading = text.trim().is_empty();
    Some(ReplyPreview {
        sender,
        sender_id,
        text,
        kind,
        photo,
        loading,
        quote: manual_quote,
        ..Default::default()
    })
}

/// 回复来源里的发送者 id（用户 / 群组 / 频道）；TDLib 的 id 可能是字符串。
fn reply_origin_id(reply: &Value) -> i64 {
    let Some(origin) = reply.get("origin") else {
        return 0;
    };
    match origin.get("@type").and_then(Value::as_str) {
        Some("messageOriginUser") => origin
            .get("sender_user_id")
            .and_then(super::models::int_of)
            .unwrap_or(0),
        Some("messageOriginChat") => origin
            .get("sender_chat_id")
            .and_then(super::models::int_of)
            .unwrap_or(0),
        Some("messageOriginChannel") => origin
            .get("chat_id")
            .and_then(super::models::int_of)
            .unwrap_or(0),
        _ => 0,
    }
}

/// 回复来源自带的署名 / 隐藏用户名；频道标题由 App 用 `sender_id` 查会话表补齐。
fn reply_origin_label(reply: &Value) -> String {
    let Some(origin) = reply.get("origin") else {
        return String::new();
    };
    origin
        .get("author_signature")
        .and_then(Value::as_str)
        .or_else(|| origin.get("sender_name").and_then(Value::as_str))
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// 引用目标的正文摘要：媒体优先用 caption（引用正文同样取）
/// 没有 caption 才退回内容类型占位文案。
fn reply_content_text(content: &Value) -> String {
    if content.get("@type").and_then(Value::as_str) == Some("messageRichMessage") {
        return crate::store::models::rich_message_preview_text(content);
    }
    content
        .pointer("/caption/text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|caption| !caption.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| content_text(content))
}

/// 已加载 / 补拉到的被引用消息 → 引用块文案。
///
/// 媒体与文件的 caption 就是用户在引用块里期望看到的那一行；没有 caption 时
/// 才使用 `MessageView::text` 的类型占位（例如「[图片]」）。
pub fn reply_preview_text(view: &MessageView) -> String {
    match &view.content {
        MessageContent::Media(media) if !media.caption.trim().is_empty() => media.caption.clone(),
        MessageContent::File(file) if !file.caption.trim().is_empty() => file.caption.clone(),
        // 富文本引用预览：取第一条可读内容（首块 caption / 段落）。
        MessageContent::Rich(rich) => rich
            .plain_text()
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(|line| line.trim().to_owned())
            .unwrap_or_default(),
        MessageContent::Raw(raw) if raw.kind == "messageRichMessage" => {
            crate::store::models::rich_message_preview_text(&raw.data)
        }
        _ => view.text.clone(),
    }
}

/// 引用块使用的完整预览（发送者 + 正文 + 内容类型）。
pub fn reply_preview_from_view(view: &MessageView) -> ReplyPreview {
    ReplyPreview {
        sender: view.sender.clone(),
        sender_id: view.sender_id,
        text: reply_preview_text(view),
        kind: view.content.kind().to_owned(),
        photo: reply_thumbnail_of(view),
        accent: Some(view.accent),
        background_emoji: view.background_emoji,
        loading: false,
        // 从目标消息反推的预览永远是「回复」（整条消息），不是手选引用。
        quote: false,
    }
}

/// 引用块左侧那张 36×36 小图。
///
/// 图片用消息自身的缩略图句柄；视频 / 动图用封面；贴纸用 `sticker.thumbnail`。
/// 其余内容（文本 / 文件 / 投票 …）没有可比对的小图，保持空白。
pub fn reply_thumbnail_of(view: &MessageView) -> Option<super::models::AvatarPhoto> {
    match &view.content {
        MessageContent::Media(media) => media.photo.clone(),
        MessageContent::Sticker(sticker) => sticker.thumbnail.clone(),
        // 富文本：引用块小图取第一个带缩略图的图片块。
        MessageContent::Rich(rich) => rich.blocks.iter().find_map(|block| match block {
            super::rich::RichBlock::Photo(photo) => photo.thumb.clone(),
            super::rich::RichBlock::Collage { blocks, .. }
            | super::rich::RichBlock::Slideshow { blocks, .. } => {
                blocks.iter().find_map(|block| match block {
                    super::rich::RichBlock::Photo(photo) => photo.thumb.clone(),
                    _ => None,
                })
            }
            _ => None,
        }),
        _ => None,
    }
}

/// 转发来源：新版 TDLib 用 `forward_info.origin` 描述来源
/// （用户 / 隐藏用户 / 群聊 / 频道），旧格式直接带 `from_chat_id`。
///
/// 群聊与频道只给 id + 可选署名，来源名要在 App 侧用会话标题补；
/// 这里返回的 `ForwardInfo.from` 已经填好能直接用的部分（用户 / 隐藏用户 / 署名）。
fn forward_info_of(message: &Value, users: &HashMap<i64, UserInfo>) -> Option<ForwardInfo> {
    let info = message.get("forward_info")?;
    let origin = info.get("origin").filter(|origin| !origin.is_null());
    let origin_kind = origin
        .and_then(|origin| origin.get("@type"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let signature = origin
        .and_then(|origin| origin.get("author_signature"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let origin_user = origin
        .filter(|_| origin_kind == "messageOriginUser")
        .and_then(|origin| origin.get("sender_user_id"))
        .and_then(super::models::int_of)
        .and_then(|id| users.get(&id));
    let from = match origin_kind {
        "messageOriginUser" => origin
            .and_then(|origin| origin.get("sender_user_id"))
            .and_then(super::models::int_of)
            .and_then(|id| users.get(&id))
            .map(UserInfo::display)
            .unwrap_or_default(),
        "messageOriginHiddenUser" => origin
            .and_then(|origin| origin.get("sender_name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        // 群聊 / 频道：来源标题由 App 用 chat id 补；署名单独保留，
        // 不能把署名当成来源名（否则会出现「转发自 喵 喵」而不是频道标题）。
        "messageOriginChat" | "messageOriginChannel" => String::new(),
        _ => signature.clone(),
    };
    Some(ForwardInfo {
        from,
        original_author: if signature.is_empty() {
            None
        } else {
            Some(signature)
        },
        photo: origin_user.and_then(|user| user.photo.clone()),
        accent: origin_user.map(|user| user.accent).unwrap_or(0),
        deleted: origin_user.is_some_and(|user| user.deleted),
    })
}

/// 转发来源的会话 id：群聊 / 频道转发用它去会话列表查标题；其它来源返回 0。
fn forward_origin_chat_id(message: &Value) -> i64 {
    let info = match message.get("forward_info") {
        Some(info) => info,
        None => return 0,
    };
    let origin = info.get("origin");
    let kind = origin
        .and_then(|origin| origin.get("@type"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let id = match kind {
        "messageOriginChannel" => origin.and_then(|origin| origin.get("chat_id")),
        "messageOriginChat" => origin.and_then(|origin| origin.get("sender_chat_id")),
        _ => None,
    }
    .and_then(super::models::int_of)
    .unwrap_or(0);
    if id != 0 {
        return id;
    }
    // 旧格式没有 origin：直接带 from_chat_id。
    info.get("from_chat_id")
        .and_then(super::models::int_of)
        .unwrap_or(0)
}

/// 转发来源的用户 id：`messageOriginUser` / 隐藏用户都没有可用头像用户实体，
/// 只有真实用户来源返回 id（收藏夹里要按它取原作者头像，而不是转发者自己的）。
fn forward_origin_user_id(message: &Value) -> i64 {
    let Some(origin) = message
        .get("forward_info")
        .and_then(|info| info.get("origin"))
    else {
        return 0;
    };
    let kind = origin
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if kind != "messageOriginUser" {
        return 0;
    }
    origin
        .get("sender_user_id")
        .and_then(super::models::int_of)
        .unwrap_or(0)
}

/// 回应：优先 TDLib 的 interaction_info 嵌套结构，同时兼容顶层 reactions。
fn reactions_of(message: &Value, users: &HashMap<i64, UserInfo>) -> Vec<Reaction> {
    reactions_from_tdlib_json(
        message
            .pointer("/interaction_info/reactions/reactions")
            .or_else(|| message.get("reactions")),
        users,
    )
}

/// `message.unread_reactions` → 未读回应列表。
///
/// TDLib 的 `unreadReaction` 描述单条尚未读的回应；这里固定 `count = 1`，
/// 只用于消息上的未读高亮与回应者头像，不能与完整 `reactions` 合并成计数。
fn unread_reactions_of(message: &Value, users: &HashMap<i64, UserInfo>) -> Vec<Reaction> {
    unread_reactions_from_tdlib_json(message.get("unread_reactions"), users)
}

/// TDLib `unreadReaction` 数组 → 视图对象。
///
/// 每条未读回应单独保留（`count = 1`），供消息页高亮对应回应药丸并展示回应者头像。
pub(crate) fn unread_reactions_from_tdlib_json(
    value: Option<&Value>,
    users: &HashMap<i64, UserInfo>,
) -> Vec<Reaction> {
    let Some(list) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut reactions = list
        .iter()
        .filter_map(|value| {
            let kind = value.pointer("/type/@type").and_then(Value::as_str)?;
            let (emoji, custom_emoji_id) = match kind {
                "reactionTypeEmoji" => (
                    value
                        .pointer("/type/emoji")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    None,
                ),
                "reactionTypeCustomEmoji" => (String::new(), custom_emoji_id(value)),
                "reactionTypePaid" => ("⭐".to_owned(), None),
                _ => return None,
            };
            if emoji.is_empty() && custom_emoji_id.is_none() {
                return None;
            }
            let recent_senders = value
                .get("sender_id")
                .and_then(sender_id_of)
                .into_iter()
                .collect();
            Some(Reaction {
                emoji,
                custom_emoji_id,
                count: 1,
                recent_senders,
                paid: kind == "reactionTypePaid",
                ..Default::default()
            })
        })
        .collect::<Vec<_>>();
    attach_reaction_senders(&mut reactions, users);
    reactions
}

/// TDLib 的 `messageReaction` 数组 → 视图对象，顺带把回应者名字 / 配色填好。
///
/// 头像行要显示回应者的名字 / 配色：趁手里有 users 表一次填好，渲染时就不用再查
/// 全局表（拿不到就留空，界面只画空心环，不编名字）。历史解析与
/// `updateMessageInteractionInfo` / `updateMessageReactions` 的增量更新共用这一份。
pub(crate) fn reactions_from_tdlib_json(
    value: Option<&Value>,
    users: &HashMap<i64, UserInfo>,
) -> Vec<Reaction> {
    let mut reactions = reactions_from_json(value);
    attach_reaction_senders(&mut reactions, users);
    reactions
}

/// 给回应补上回应者的展示名 / 配色（users 表里没有的留空）。
///
/// `users` 表晚于消息到达（回应者往往第一次见面）时由 App 再跑一遍，
/// 头像行才能从空心环补成头像。
pub(crate) fn attach_reaction_senders(reactions: &mut [Reaction], users: &HashMap<i64, UserInfo>) {
    attach_reaction_senders_with_chats(reactions, users, &HashMap::new());
}

/// 回应者是一频道 / 群组身份时的展示信息快照。
///
/// TDLib `recent_sender_ids` 里正数是 user id、负数是 chat id（见
/// [Reaction::recent_senders]）；后者必须查 chats 表，不能只按 users 表补。
#[derive(Debug, Clone)]
pub(crate) struct ReactionChatInfo {
    pub title: String,
    pub photo: Option<AvatarPhoto>,
    pub accent: u8,
}

/// 同时按 users / chats 表补齐回应者名字、配色与头像。
///
/// 负数 id 查 `chats`（key 保持 TDLib 的负 chat id）；正数 id 查 `users`。
pub(crate) fn attach_reaction_senders_with_chats(
    reactions: &mut [Reaction],
    users: &HashMap<i64, UserInfo>,
    chats: &HashMap<i64, ReactionChatInfo>,
) {
    for reaction in reactions {
        // 这一轮没有新实体可补就跳过：消息列表每帧都可能整表过一遍，
        // 每次重建 `Vec<Option<String>>` 在长会话里是纯浪费。
        let nothing_to_add = reaction.sender_names.len() == reaction.recent_senders.len()
            && reaction
                .recent_senders
                .iter()
                .zip(reaction.sender_names.iter())
                .all(|(id, name)| {
                    name.is_some()
                        || if *id > 0 {
                            !users.contains_key(id)
                        } else {
                            !chats.contains_key(id)
                        }
                });
        if nothing_to_add {
            continue;
        }
        reaction.sender_names = reaction
            .recent_senders
            .iter()
            .map(|id| {
                if *id > 0 {
                    users.get(id).map(|user| user.display())
                } else {
                    chats.get(id).map(|chat| chat.title.clone())
                }
            })
            .collect();
        reaction.sender_accents = reaction
            .recent_senders
            .iter()
            .map(|id| {
                if *id > 0 {
                    users.get(id).map(|user| user.accent)
                } else {
                    chats.get(id).map(|chat| chat.accent)
                }
            })
            .collect();
        reaction.sender_photos = reaction
            .recent_senders
            .iter()
            .map(|id| {
                if *id > 0 {
                    users.get(id).and_then(|user| user.photo.clone())
                } else {
                    chats.get(id).and_then(|chat| chat.photo.clone())
                }
            })
            .collect();
    }
}

/// `updateMessageInteractionInfo` → 就地更新一条消息的交互信息（回应 / 浏览数）。
///
/// `patchMessage(update.message_id, { interaction_info: update.interaction_info })`。
/// TDLib 只在交互信息**真的变了**时下发这条 update：别人回应了这条消息、浏览数增长、
/// 落进消息视图——别的客户端点了回应，本端要切走再切回来（重新 `getChatHistory`）
/// 才看得到。
///
/// 三种形态：
/// - `interaction_info` 字段缺失：不是这条 update 的语义，什么都不改；
/// - `interaction_info: null`（交互被清空，例如回应全部撤回）：回应清空、浏览数归零；
/// - 对象：按它整体替换回应列表与浏览数。
///
/// 评论信息（`reply_info`）**不在**这里动：它有自己的「未知计数不清掉已知计数」
/// 规则，见 [`interaction_reply_info`] 与 [`ReplyInfoView::merged_with`]。
pub(crate) fn apply_interaction_info(
    view: &mut MessageView,
    update: &Value,
    users: &HashMap<i64, UserInfo>,
) {
    let Some(info) = update.get("interaction_info") else {
        return;
    };
    if !info.is_object() {
        view.reactions.clear();
        view.reactions_are_tags = false;
        view.views = 0;
        return;
    }
    view.reactions = reactions_from_tdlib_json(info.pointer("/reactions/reactions"), users);
    view.reactions_are_tags = info
        .pointer("/reactions/are_tags")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    view.views = info
        .get("view_count")
        .and_then(super::models::int_of)
        .unwrap_or(0) as i32;
}

/// base64 波形（TDLib 用 base64 字符串传 waveform）。
fn waveform_of(content: &Value, pointer: &str) -> Vec<u8> {
    let Some(raw) = content.pointer(pointer).and_then(Value::as_str) else {
        return Vec::new();
    };
    decode_base64(raw)
}

/// 极简 base64 解码（波形用，不引入额外依赖）。
fn decode_base64(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        } as u32;
        acc = (acc << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

/// 解析完整 inline keyboard；callback bytes 保留 tdjson 的 base64 字符串。
fn inline_keyboard(markup: Option<&Value>) -> Vec<Vec<InlineKeyboardButton>> {
    let Some(markup) = markup else {
        return Vec::new();
    };
    if markup.get("@type").and_then(Value::as_str) != Some("replyMarkupInlineKeyboard") {
        return Vec::new();
    }
    markup
        .get("rows")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.as_array())
                .map(|buttons| {
                    buttons
                        .iter()
                        .map(|button| {
                            let kind = button
                                .pointer("/type/@type")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                            let callback_data = button
                                .pointer("/type/data")
                                .and_then(Value::as_str)
                                .map(str::to_owned);
                            let text = button
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                            InlineKeyboardButton {
                                // 普通内联键盘的标签是纯字符串，没有富文本分段；
                                // `text` 自带 emoji 字形，分段只是纯文本一项。
                                label: vec![super::models::ButtonLabel::Text(text.clone())],
                                icon_custom_emoji_id: super::models::int_at(
                                    button,
                                    "/icon_custom_emoji_id",
                                )
                                .unwrap_or(0),
                                text,
                                kind,
                                url: button
                                    .pointer("/type/url")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                                callback_data,
                                user_id: super::models::int_at(button, "/type/user_id")
                                    .unwrap_or(0),
                                copy_text: button
                                    .pointer("/type/text")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                                style: button
                                    .pointer("/style/@type")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned(),
                            }
                        })
                        .collect()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 顶栏只展示一个去掉 emoji 后仍有文字的按钮（pinnedButtons 规则）。
fn inline_keyboard_button(markup: Option<&Value>) -> Option<String> {
    let mut buttons = inline_keyboard(markup)
        .into_iter()
        .flatten()
        .filter(|button| button.kind != "inlineKeyboardButtonTypeDisabled")
        .filter_map(|button| {
            let text = strip_emoji(&button.text);
            (!text.is_empty()).then_some(text)
        });
    let first = buttons.next()?;
    buttons.next().is_none().then_some(first)
}

/// 去掉图形类 emoji 与组合符（变体选择符 / ZWJ / 键帽），并压缩空白。
///
/// 不引入正则依赖：按码位区间过滤 `Extended_Pictographic` 的主体范围即可，
/// 顶栏胶囊只关心按钮文字可读，CJK / 数字 / 拉丁都不受影响。
fn strip_emoji(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        let code = ch as u32;
        let graphical = (0x1F000..=0x1FAFF).contains(&code)
            || (0x2600..=0x27BF).contains(&code)
            || matches!(ch, '\u{fe0f}' | '\u{fe0e}' | '\u{200d}' | '\u{20e3}');
        if graphical {
            continue;
        }
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    out.trim().to_owned()
}

/// egui 兼容入口：保留旧的两参数签名，并投影旧 StickerSource 字段。
pub fn message_from_json(message: &Value, users: &HashMap<i64, UserInfo>) -> MessageView {
    let mut view = message_from_json_with_chat_title(message, users, None);
    view.sync_legacy_sticker();
    view
}

/// 从 TDLib message 对象抽出消息行视图（入站 JSON 实现）。
///
/// chat_title 是这条消息所在会话的标题：频道贴文（is_channel_post）的发送者是
/// 频道本身，TDLib 只给 sender_id.chat_id，展示名要用会话标题兜底。
pub fn message_from_json_with_chat_title(
    message: &Value,
    users: &HashMap<i64, UserInfo>,
    chat_title: Option<&str>,
) -> MessageView {
    let mut view = message_from_json_legacy(message, users, chat_title);
    // 名片卡的头像是「联系人所指向的用户」，不是发送者：这里能拿到 users 表，
    // 在解析出口一次性补上照片与颜色，渲染器不用再猜。
    if let MessageContent::Contact(contact) = &mut view.content {
        if contact.user_id > 0 {
            if let Some(user) = users.get(&contact.user_id) {
                contact.deleted = user.deleted;
                contact.photo = user.photo.clone();
                contact.accent = Some(user.accent);
                contact.background_emoji = user.background_emoji;
            }
        }
    }
    if let MessageContent::Poll(poll) = &mut view.content {
        for option in &mut poll.options {
            for voter in &mut option.recent_voters {
                if voter.id > 0 {
                    if let Some(user) = users.get(&voter.id) {
                        voter.title = user.display();
                        voter.photo = user.photo.clone();
                        voter.accent = user.accent;
                        voter.deleted = user.deleted;
                    }
                }
            }
        }
    }
    view
}

/// 应用 TDLib `updateMessageEdited`：同步「已编辑」标记与内联键盘。
///
/// TDLib 语义：编辑后的**正文**走单独的 `updateMessageContent`，这条 update 只带
/// 它只更新 `message.EditDate` 与 `message.ReplyMarkup`）。
///
/// `reply_markup` 的三种形态：`None` = 字段缺失（不动键盘）；`Some(Value::Null)` =
/// TDLib 的「may be null」，表示这次编辑去掉了内联键盘；对象则重新解析。
pub fn apply_message_edited(view: &mut MessageView, edit_date: i64, reply_markup: Option<&Value>) {
    view.edited = edit_date > 0;
    view.edit_date = edit_date;
    let Some(markup) = reply_markup else {
        return;
    };
    // ephemeral 覆盖存在时，底层消息的键盘更新只能落回 base_*，不能盖掉覆盖层键盘。
    if view.base_content.is_some() {
        if markup.is_null() {
            view.base_inline_keyboard = Some(Vec::new());
            view.base_inline_keyboard_button = None;
        } else {
            view.base_inline_keyboard = Some(inline_keyboard(Some(markup)));
            view.base_inline_keyboard_button = inline_keyboard_button(Some(markup));
        }
        return;
    }
    if markup.is_null() {
        view.inline_keyboard.clear();
        view.inline_keyboard_button = None;
        return;
    }
    view.inline_keyboard = inline_keyboard(Some(markup));
    view.inline_keyboard_button = inline_keyboard_button(Some(markup));
}

/// 应用 `updateMessageContent`，返回是否更新了当前可见正文。
///
/// 有 ephemeral 覆盖时，底层消息的正文变化不能透出到覆盖层：只更新 `base_content`，
/// 等 `updateMessageEphemeralContent` 清除覆盖后再显示。
pub fn apply_message_content(view: &mut MessageView, content: &Value) -> bool {
    let parsed = content_from_json(content);
    if view.base_content.is_some() {
        view.base_content = Some(parsed);
        view.base_text = Some(content_text(content));
        return false;
    }
    view.content = parsed;
    view.text = content_text(content);
    true
}

/// 应用 `message.ephemeral_content` / `updateMessageEphemeralContent`。
///
/// 有值时用 ephemeral 的正文与回复键盘替代普通内容，并保留底层快照；
/// 值为空（TDLib 清除了覆盖）时恢复底层内容，同时保留「消息本身是 ephemeral」的标记。
pub fn apply_message_ephemeral_content(view: &mut MessageView, ephemeral_content: Option<&Value>) {
    let Some(payload) = ephemeral_content.filter(|value| value.is_object()) else {
        if let Some(base) = view.base_content.take() {
            view.content = base;
            if let Some(text) = view.base_text.take() {
                view.text = text;
            }
            view.inline_keyboard = view.base_inline_keyboard.take().unwrap_or_default();
            view.inline_keyboard_button = view.base_inline_keyboard_button.take();
        }
        view.ephemeral = view.has_ephemeral_receiver;
        return;
    };
    if view.base_content.is_none() {
        // 覆盖期间必须留着底层正文与键盘，清除覆盖时要原样恢复；只在存在覆盖时保存一份。
        view.base_content = Some(view.content.clone());
        view.base_text = Some(view.text.clone());
        view.base_inline_keyboard = Some(view.inline_keyboard.clone());
        view.base_inline_keyboard_button = view.inline_keyboard_button.clone();
    }
    let content_value = payload.get("content").unwrap_or(&Value::Null);
    view.content = content_from_json(content_value);
    view.text = content_text(content_value);
    view.inline_keyboard = inline_keyboard(payload.get("reply_markup"));
    view.inline_keyboard_button = inline_keyboard_button(payload.get("reply_markup"));
    view.ephemeral = true;
}
/// 从 TDLib message 对象抽出消息行视图。
///
/// `chat_title` 是这条消息所在会话的标题：频道贴文（`is_channel_post`）的发送者是
/// 频道本身，TDLib 只给 `sender_id.chat_id`，展示名要用会话标题兜底。
fn message_from_json_legacy(
    message: &Value,
    users: &HashMap<i64, UserInfo>,
    chat_title: Option<&str>,
) -> MessageView {
    let raw_outgoing = message
        .get("is_outgoing")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let sender_user_id = message
        .pointer("/sender_id/user_id")
        .and_then(super::models::int_of)
        .filter(|id| *id != 0);
    let sender_chat_id = message
        .pointer("/sender_id/chat_id")
        .and_then(super::models::int_of)
        .filter(|id| *id != 0);
    let sender_id = sender_user_id.or(sender_chat_id).unwrap_or(0);
    let sender_chat = sender_chat_id.is_some();
    let channel_post = message
        .get("is_channel_post")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // 频道贴文与群内「以频道身份发送」都属于会话身份，不按自己发的右侧气泡处理。
    let outgoing = raw_outgoing && !channel_post && !sender_chat;
    // 发送者名：自己 → 「我」；频道贴文 → 频道标题（TDLib 不给频道名）；
    // 其它按 users 表，表还没到时先占位，updateUser 到达后会重建。
    let sender = if outgoing {
        crate::i18n::tr_owned("own.common.me").to_owned()
    } else if channel_post {
        chat_title
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                users
                    .get(&sender_id)
                    .filter(|_| sender_id != 0)
                    .map(UserInfo::display)
            })
            .unwrap_or_default()
    } else if sender_chat {
        // 群组内的频道 / 群组身份：App 按 sender_id 从会话表补标题与头像。
        crate::i18n::tr_owned("own.common.them").to_owned()
    } else {
        users
            .get(&sender_id)
            .map(UserInfo::display)
            .unwrap_or_else(|| crate::i18n::tr_owned("own.common.them").to_owned())
    };
    let has_ephemeral_receiver = message
        .get("receiver_id")
        .is_some_and(|value| !value.is_null());
    let ephemeral_receiver_user_id = message
        .pointer("/receiver_id/user_id")
        .and_then(super::models::int_of)
        .unwrap_or(0);
    // 语言包模板 `EphemeralMessageVisibleToOther` 是「仅 @{0} 可见」，`@` 由模板带；
    // 这里只存裸公开用户名，否则会拼出 `仅 @@bot 可见`。没有公开用户名时留空，
    // 渲染端退回「仅你可见」（显示名放进 `@…` 位置会变成 `@张三`，语义不对）。
    let ephemeral_receiver_label = users.get(&ephemeral_receiver_user_id).and_then(|user| {
        user.username
            .as_deref()
            .map(str::trim)
            .map(|username| username.trim_start_matches('@'))
            .filter(|username| !username.is_empty())
            .map(str::to_owned)
    });
    let ephemeral_content = message
        .get("ephemeral_content")
        .filter(|value| value.is_object());
    let content_value = message.get("content").cloned().unwrap_or(Value::Null);
    let mut content = content_from_json(&content_value);
    // 服务消息文案里的名字（被加进群的人等）在 UI 层查不到 users，这里顺手解好。
    if let MessageContent::Service(service) = &mut content {
        service.member_names = service_member_names(&content_value, users);
    }
    // TDLib 把相册 id 放在 message 根上（schema: `message ... media_album_id:int64 ... content`），
    // 不是 messagePhoto/messageVideo 里面。只读 content 会让真实相册永远不聚合。
    let album_id = message
        .get("media_album_id")
        .and_then(super::models::int_of)
        .unwrap_or_else(|| match &content {
            MessageContent::Media(m) => m.album_id,
            MessageContent::File(f) => f.album_id,
            _ => 0,
        });
    // content 内部（messagePhoto / messageDocument…）没有 media_album_id 字段，
    // 上面的兜底永远读不到相册 id；把消息根上的值回填给内容部件（文件卡片的
    // 叠层装饰、媒体网格都读它）。
    if album_id != 0 {
        match &mut content {
            MessageContent::Media(media) => media.album_id = album_id,
            MessageContent::File(file) => file.album_id = album_id,
            _ => {}
        }
    }
    // id / edit_date / date 都按「数字或数字字符串」解析：tdjson 会把超长 int64
    // （例如媒体相册 id）序列化成字符串。
    let id = message
        .get("id")
        .and_then(super::models::int_of)
        .unwrap_or(0);
    let date = message
        .get("date")
        .and_then(super::models::int_of)
        .unwrap_or(0);
    let edit_date = message
        .get("edit_date")
        .and_then(super::models::int_of)
        .unwrap_or(0);
    // 发送状态：本地排队的消息带 sending_state（Pending / Failed），发送成功后被替换。
    let sending = match message
        .pointer("/sending_state/@type")
        .and_then(Value::as_str)
    {
        Some("messageSendingStatePending") => SendingState::Sending,
        Some("messageSendingStateFailed") => SendingState::Failed,
        _ => SendingState::Sent,
    };
    let mut signature = message
        .get("author_signature")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|signature| !signature.is_empty())
        .map(str::to_owned);
    let mut forward = forward_info_of(message, users);
    let forward_chat_id = forward_origin_chat_id(message);
    let forward_user_id = forward_origin_user_id(message);
    let linked_channel =
        sender_chat_id.is_some() && forward_chat_id != 0 && sender_chat_id == Some(forward_chat_id);
    // 关联频道同步到讨论群：forward_info 只用于携带原作者署名，不再显示「转发自」。
    if signature.is_none() {
        signature = forward
            .as_ref()
            .and_then(|forward| forward.original_author.clone());
    }
    if linked_channel {
        forward = None;
    }
    // 频道贴文的观看数 / 群里的回应都在 interaction_info 里。
    let views = message
        .pointer("/interaction_info/view_count")
        .and_then(super::models::int_of)
        .unwrap_or(0) as i32;
    let via_bot_user_id = message
        .get("via_bot_user_id")
        .and_then(super::models::int_of)
        .unwrap_or(0);
    let via_bot_username = users
        .get(&via_bot_user_id)
        .and_then(|user| user.username.as_deref())
        .map(|username| username.trim().trim_start_matches('@').to_owned())
        .filter(|username| !username.is_empty());
    let guest_bot_caller_id = message
        .get("guest_bot_caller_id")
        .and_then(sender_id_of)
        .unwrap_or(0);
    let guest_bot_sender = if guest_bot_caller_id == 0 {
        None
    } else if sender_chat {
        if channel_post {
            chat_title
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .map(str::to_owned)
        } else {
            None
        }
    } else {
        users.get(&sender_id).map(UserInfo::short_display)
    };
    let guest_bot_caller = users.get(&guest_bot_caller_id).map(UserInfo::short_display);

    let mut view = MessageView {
        id,
        outgoing,
        sender,
        sender_id,
        sender_chat,
        sender_tag: message
            .get("sender_tag")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_owned(),
        member_tag: None,
        linked_channel,
        text: content_text(&content_value),
        date,
        inline_keyboard: inline_keyboard(message.get("reply_markup")),
        inline_keyboard_button: inline_keyboard_button(message.get("reply_markup")),
        scheduling_state: message
            .get("scheduling_state")
            .filter(|state| !state.is_null())
            .cloned(),
        content,
        ephemeral: has_ephemeral_receiver || ephemeral_content.is_some(),
        has_ephemeral_receiver,
        ephemeral_receiver_user_id,
        ephemeral_receiver_label,
        base_content: None,
        base_text: None,
        base_inline_keyboard: None,
        base_inline_keyboard_button: None,
        read: message
            .get("is_read")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        sending,
        views,
        signature,
        scheduled: message
            .get("scheduling_state")
            .and_then(Value::as_object)
            .is_some(),
        edited: edit_date > 0,
        edit_date,
        album_id,
        topic_id: super::topics::message_topic_id(message),
        reply_to: reply_preview_of(message),
        forward,
        reactions: reactions_of(message, users),
        contains_unread_mention: message
            .get("contains_unread_mention")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        unread_reactions: unread_reactions_of(message, users),
        reactions_are_tags: message
            .pointer("/interaction_info/reactions/are_tags")
            .or_else(|| message.pointer("/reactions/are_tags"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        accent: id.rem_euclid(8) as u8,
        background_emoji: None,
        channel_post,
        sticker: None,
        // 发送者头像：users 表在 getChatHistory 之后才补全，updateUser 到达时会重建行
        sender_photo: sender_user_id
            .and_then(|id| users.get(&id))
            .and_then(|user| user.photo.clone()),
        sender_deleted: sender_user_id
            .and_then(|id| users.get(&id))
            .map(|user| user.deleted)
            .unwrap_or(false),
        // 引用目标 / 转发来源的 id：App 用已加载的消息与会话标题补全展示文案。
        reply_to_id: if message.pointer("/reply_to/@type").and_then(Value::as_str)
            == Some("messageReplyToMessage")
        {
            message
                .pointer("/reply_to/message_id")
                .and_then(super::models::int_of)
                .unwrap_or(0)
        } else {
            0
        },
        forward_chat_id,
        forward_user_id,
        effect_id: message
            .get("effect_id")
            .and_then(super::models::int_of)
            .unwrap_or(0),
        via_bot_user_id,
        via_bot_username,
        guest_bot_caller_id,
        guest_bot_caller,
        guest_bot_sender,
        // AI 摘要可用性：TDLib 只对足够长的文本消息下发语言标签，空串 = 不提供摘要。
        summary_language_code: message
            .get("summary_language_code")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        generated_content_unread: false,
        reply_info: reply_info_of(message),
    };
    if let Some(ephemeral_content) = ephemeral_content {
        apply_message_ephemeral_content(&mut view, Some(ephemeral_content));
    }
    view
}

/// 频道帖子的 `message.interaction_info.reply_info` → 评论条数据。
fn reply_info_of(message: &Value) -> Option<super::models::ReplyInfoView> {
    message
        .pointer("/interaction_info/reply_info")
        .and_then(reply_info_from_json)
}

/// `updateMessageInteractionInfo` → 评论信息。
///
/// 更新里是 `interaction_info`（`messageInteractionInfo`），评论数在**内层**
/// `reply_info` 子对象上，`interaction_info` 本身没有 `reply_count` 字段。
/// `interaction_info` 为 `null`（不再有任何交互）或没有 `reply_info` 时返回 `None`。
pub(crate) fn interaction_reply_info(update: &Value) -> Option<super::models::ReplyInfoView> {
    update
        .pointer("/interaction_info/reply_info")
        .and_then(reply_info_from_json)
}

/// §message.interaction_info.reply_info§ / §messageThreadInfo.reply_info§ →
/// 评论条 / 评论线程数据。
pub(crate) fn reply_info_from_json(info: &Value) -> Option<super::models::ReplyInfoView> {
    if !info.is_object() {
        return None;
    }
    let recent_repliers = info
        .get("recent_replier_ids")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(sender_id_of).collect())
        .unwrap_or_default();
    Some(super::models::ReplyInfoView {
        reply_count: info
            .get("reply_count")
            .and_then(super::models::int_of)
            .unwrap_or(0) as i32,
        recent_repliers,
        last_message_id: info
            .get("last_message_id")
            .and_then(super::models::int_of)
            .unwrap_or(0),
        last_read_inbox_message_id: info
            .get("last_read_inbox_message_id")
            .and_then(super::models::int_of)
            .unwrap_or(0),
        last_read_outbox_message_id: info
            .get("last_read_outbox_message_id")
            .and_then(super::models::int_of)
            .unwrap_or(0),
    })
}

/// `message.topic_id` 的 `messageTopicThread.message_thread_id`（0 = 不是线程消息）。
///
/// 评论线程里 TDLib 给每条评论都带这个字段，用来判断它属于哪个帖子；
/// 普通超群消息常带 `messageTopicThread(0)`，那个不算线程。
pub fn message_thread_id(message: &Value) -> i64 {
    let Some(topic) = message.get("topic_id") else {
        return 0;
    };
    if topic.get("@type").and_then(Value::as_str) != Some("messageTopicThread") {
        return 0;
    }
    topic
        .get("message_thread_id")
        .and_then(super::models::int_of)
        .unwrap_or(0)
}

/// `messageSenderUser` → 正数 user id，`messageSenderChat` → 负数 chat id。
fn sender_id_of(sender: &Value) -> Option<i64> {
    match sender.get("@type").and_then(Value::as_str)? {
        "messageSenderUser" => sender.get("user_id").and_then(super::models::int_of),
        "messageSenderChat" => sender
            .get("chat_id")
            .and_then(super::models::int_of)
            .map(|id| -id.abs()),
        _ => None,
    }
}

fn custom_emoji_id(value: &Value) -> Option<i64> {
    value
        .get("type")
        .and_then(|type_obj| crate::store::models::int_field(type_obj, "custom_emoji_id"))
        .filter(|id| *id > 0)
}

fn reactions_from_json(value: Option<&Value>) -> Vec<Reaction> {
    let Some(value) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    value
        .iter()
        .filter_map(|reaction| {
            let kind = reaction.pointer("/type/@type").and_then(Value::as_str)?;
            let (emoji, custom_emoji_id) = match kind {
                "reactionTypeEmoji" => (
                    reaction
                        .pointer("/type/emoji")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    None,
                ),
                "reactionTypeCustomEmoji" => (String::new(), custom_emoji_id(reaction)),
                "reactionTypePaid" => ("⭐".to_owned(), None),
                _ => return None,
            };
            if emoji.is_empty() && custom_emoji_id.is_none() {
                return None;
            }
            let count = reaction
                .get("total_count")
                .or_else(|| reaction.get("count"))
                .and_then(super::models::int_of)
                .unwrap_or(0)
                .max(0) as i32;
            if count <= 0 {
                return None;
            }
            Some(Reaction {
                emoji,
                custom_emoji_id,
                count,
                chosen: reaction
                    .get("is_chosen")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                recent_senders: reaction
                    .get("recent_sender_ids")
                    .and_then(Value::as_array)
                    .map(|list| list.iter().filter_map(sender_id_of).collect())
                    .unwrap_or_default(),
                sender_names: Vec::new(),
                sender_accents: Vec::new(),
                sender_photos: Vec::new(),
                paid: kind == "reactionTypePaid",
            })
        })
        .collect()
}

#[cfg(test)]
mod ephemeral_message_tests {
    use super::*;
    use serde_json::json;

    fn text_content(text: &str) -> Value {
        json!({"@type": "messageText", "text": {"text": text, "entities": []}})
    }

    #[test]
    fn ephemeral_content_overrides_base_and_restores_after_clear() {
        let users = HashMap::new();
        let message = json!({
            "id": 42,
            "chat_id": 1,
            "is_outgoing": false,
            "date": 100,
            "sender_id": {"@type": "messageSenderUser", "user_id": 7},
            "receiver_id": {"@type": "messageSenderUser", "user_id": 9},
            "content": text_content("base"),
            "reply_markup": {
                "@type": "replyMarkupInlineKeyboard",
                "rows": [[{
                    "text": "Base",
                    "type": {"@type": "inlineKeyboardButtonTypeCallback", "data": "YmFzZQ=="}
                }]]
            },
            "ephemeral_content": {
                "can_be_saved": true,
                "has_timestamped_media": true,
                "content": text_content("secret"),
                "reply_markup": {
                    "@type": "replyMarkupInlineKeyboard",
                    "rows": [[{
                        "text": "Secret",
                        "type": {"@type": "inlineKeyboardButtonTypeCallback", "data": "c2VjcmV0"}
                    }]]
                }
            }
        });
        let mut view = message_from_json(&message, &users);
        assert!(view.ephemeral);
        assert!(view.has_ephemeral_receiver);
        assert_eq!(view.ephemeral_receiver_user_id, 9);
        assert!(matches!(&view.content, MessageContent::Text(text) if text.text == "secret"));
        assert_eq!(view.text, "secret");
        assert_eq!(view.inline_keyboard[0][0].text, "Secret");

        // 底层内容更新不能穿透覆盖层。
        let base_update = text_content("base-updated");
        assert!(!apply_message_content(&mut view, &base_update));
        assert!(matches!(&view.content, MessageContent::Text(text) if text.text == "secret"));

        apply_message_ephemeral_content(&mut view, None);
        assert!(matches!(&view.content, MessageContent::Text(text) if text.text == "base-updated"));
        assert_eq!(view.text, "base-updated");
        assert_eq!(view.inline_keyboard[0][0].text, "Base");
        // 消息自身仍带 receiver_id，清除覆盖后仍是 ephemeral 消息。
        assert!(view.ephemeral);
        assert!(view.has_ephemeral_receiver);
    }

    #[test]
    fn anchored_ephemeral_without_receiver_returns_to_regular_message() {
        let users = HashMap::new();
        let message = json!({
            "id": 7,
            "chat_id": 1,
            "is_outgoing": false,
            "date": 100,
            "sender_id": {"@type": "messageSenderUser", "user_id": 7},
            "content": text_content("base"),
            "ephemeral_content": {
                "can_be_saved": true,
                "has_timestamped_media": true,
                "content": text_content("only for you"),
                "reply_markup": null
            }
        });
        let mut view = message_from_json(&message, &users);
        assert!(view.ephemeral);
        assert!(!view.has_ephemeral_receiver);
        assert_eq!(view.text, "only for you");

        apply_message_ephemeral_content(&mut view, None);
        assert!(!view.ephemeral);
        assert_eq!(view.text, "base");
    }
}
