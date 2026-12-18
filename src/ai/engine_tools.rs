//! AI 工具实现（23 个：22 个通用工具 + 自有 load_skill）。
//!
//! 引擎（后台线程）负责模型循环与审核，这里只做「审核过了就照确切参数执行」：
//! - 所有 TDLib 调用走 host.call(HostRequest::Tdlib { request, timeout_ms })，
//!   request 是裸 TDLib JSON（@type + 字段，不带 @extra，宿主会补）；回包是原始 JSON，
//!   错误是 Err(String)（形如 "message（code N）"）。
//! - 内存数据（自己 / 会话 / 用户 / 已加载消息 / 视口 / 会话标题）走 HostRequest::Snapshot。
//! - 返回信封：{tool, limit, returned, truncated, next_cursor?, warnings?, data}。
//! - 写类工具本身不做审核（审核在 engine 的 dispatch 层、执行体之前）。
//!
//!   只读工具 → get_recent_messages / get_visible_messages / get_link_previews /
//!              get_chat_by_username / get_message / get_reply_chain / search_messages /
//!              get_chat_info / get_group_info / get_user_info / get_me / get_members /
//!              get_member_rights
//!   图片     → read_image      搜索 → web_search      本地 → set_conversation_title
//!   技能     → load_skill（读取 <数据目录>/skills 下已启用技能的 Markdown 全文）
//!   写入     → send_message / send_media / edit_message / delete_message / ban_member /
//!              call_tdlib_method
//!   格式     → MarkdownV2 解析与 quote 定位（precheck 的语义层校验）
//!   策略     → call_tdlib_method 的方法 / 前缀 / 参数黑名单

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{json, Map, Value};

use super::engine::{ToolCtx, TurnConfig};
use super::host::{AiHost, HostRequest, SnapshotKind};
use super::protocol::{ChatClient, ChatMessage, Format};
use super::tools::{self, ToolReply};

use crate::tdlib::api::td_api as td;

/* ===================== 常量 ===================== */

/// TDLib 请求超时（宿主侧 0 = 30s，这里显式给，便于读）
const TD_TIMEOUT_MS: u64 = 30_000;
/// read_image 长边上限
const MAX_EDGE: u32 = 720;
/// read_image 的 JPEG 质量
const JPEG_QUALITY: u8 = 80;
/// 相册单组最大媒体数
const ALBUM_MAX: usize = 10;
/// 联网搜索 HTTP 超时（秒）
const SEARCH_TIMEOUT_SECS: u64 = 60;
/// 搜索结果最多拼几条
const SEARCH_MAX_RESULTS: usize = 8;
/// 联网搜索「搜索助手」的 system 文案
const SEARCH_SYSTEM: &str =
    "你是搜索助手：先用 web_search 检索，再用简洁的中文要点回答，并带上来源链接；不要反问、不要编造没搜到的内容。";
/// 2GB（超过要 Premium；:BYTES_2GB）
const BYTES_2GB: u64 = 2 * 1024 * 1024 * 1024;
/// 4GB 硬上限
const BYTES_4GB: u64 = 4 * 1024 * 1024 * 1024;
/// 图片解码探测的安全上限
const IMAGE_MAX_BYTES: u64 = 256 * 1024 * 1024;
/// 宽高比 / 尺寸和阈值
const RATIO_LIMIT: f64 = 20.0;
const DIMENSION_SUM_LIMIT: u32 = 10_000;

const IMAGE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "heif", "tif", "tiff", "ico",
];
const VIDEO_EXTS: &[&str] = &[
    "mp4", "mov", "mkv", "avi", "webm", "m4v", "mpeg", "mpg", "wmv", "flv", "3gp", "ts", "mts",
    "ogv",
];
const AUDIO_EXTS: &[&str] = &[
    "mp3", "m4a", "aac", "ogg", "opus", "flac", "wav", "wma", "amr",
];
/// read_image 支持的静态图片扩展名
const READ_IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp"];
/// read_image 的视频容器（用 video 元素取首帧；原生版没有解码器 → 明确报错）
const READ_VIDEO_EXTS: &[&str] = &["webm", "mp4", "m4v", "mov"];

/* ===================== 小工具 ===================== */

fn err(code: &'static str, message: impl Into<String>) -> ToolReply {
    ToolReply::Error {
        code,
        message: message.into(),
        issues: Vec::new(),
    }
}

/// TDLib 的 int64 在 JSON 里可能是字符串，统一转 i64
fn as_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        Value::Bool(b) => Some(if *b { 1 } else { 0 }),
        _ => None,
    }
}

fn int_field(v: &Value, key: &str) -> Option<i64> {
    v.get(key).and_then(as_i64)
}

fn opt_int_field(v: &Value, key: &str) -> Option<i64> {
    v.get(key).filter(|x| !x.is_null()).and_then(as_i64)
}

fn str_field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn bool_field(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn type_of(v: &Value) -> &str {
    str_field(v, "@type")
}

fn arg_i64(args: &Map<String, Value>, key: &str) -> Option<i64> {
    args.get(key).and_then(as_i64)
}

fn arg_usize(args: &Map<String, Value>, key: &str) -> Option<usize> {
    arg_i64(args, key).map(|n| n.max(0) as usize)
}

fn arg_str<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn arg_bool(args: &Map<String, Value>, key: &str, default: bool) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(default)
}

/// 必填整数参数；缺失/非法时给出与 同风格的错误
fn need_i64(args: &Map<String, Value>, key: &str) -> Result<i64, ToolReply> {
    arg_i64(args, key).ok_or_else(|| err("invalid_args", format!("参数 {key} 必须是数字")))
}

/* ===================== 宿主调用封装 ===================== */

fn call_td(host: &mut dyn AiHost, request: Value) -> Result<Value, ToolReply> {
    host.call(HostRequest::Tdlib {
        request,
        timeout_ms: TD_TIMEOUT_MS,
    })
    .map_err(|message| err("internal", message))
}

fn snapshot(host: &mut dyn AiHost, kind: SnapshotKind, arg: i64) -> Result<Value, ToolReply> {
    host.call(HostRequest::Snapshot { kind, arg })
        .map_err(|message| err("internal", message))
}

fn opt_snapshot(host: &mut dyn AiHost, kind: SnapshotKind, arg: i64) -> Option<Value> {
    snapshot(host, kind, arg).ok().filter(|v| !v.is_null())
}

/// 会话元信息快照（空对象 = 未加载）
fn chat_meta(host: &mut dyn AiHost, chat_id: i64) -> Option<Value> {
    let value = opt_snapshot(host, SnapshotKind::ChatMeta, chat_id)?;
    if value.as_object().map(|m| m.is_empty()).unwrap_or(true) {
        return None;
    }
    Some(value)
}

/* ===================== 结果信封 ===================== */

#[derive(Default)]
struct EnvOpts {
    /// true = returned 已达 limit，可能还有更多
    truncated: bool,
    next_cursor: Option<i64>,
    warnings: Vec<String>,
}

fn envelope(tool: &str, limit: usize, returned: usize, data: Value, opts: EnvOpts) -> Value {
    let mut value = json!({
        "tool": tool,
        "limit": limit,
        "returned": returned,
        "truncated": opts.truncated,
        "data": data,
    });
    if let Some(cursor) = opts.next_cursor {
        value["next_cursor"] = Value::from(cursor);
    }
    if !opts.warnings.is_empty() {
        value["warnings"] = json!(opts.warnings);
    }
    value
}

/// 单条信封：limit = 1
fn single_result(tool: &str, data: Value, opts: EnvOpts) -> Value {
    envelope(tool, 1, 1, data, opts)
}

/// 列表信封：clamp → 截断 → returned / truncated
fn list_result(
    tool: &str,
    raw_limit: Option<usize>,
    items: Vec<Value>,
    mut opts: EnvOpts,
) -> Value {
    let (limit, mut warn) = tools::clamp_limit(tool, raw_limit);
    let more = items.len() > limit;
    let mut data = items;
    data.truncate(limit);
    let returned = data.len();
    if !opts.truncated {
        opts.truncated = more;
    }
    opts.warnings.append(&mut warn);
    envelope(tool, limit, returned, Value::Array(data), opts)
}

/* ===================== 线程解析 ===================== */

struct ResolvedThread {
    id: i64,
    kind: String,
}

/// 线程页之外一律不携带 thread（键不出现，而不是传空值）。
fn resolve_thread(
    host: &mut dyn AiHost,
    ctx: &ToolCtx,
    chat_id: i64,
    explicit: Option<i64>,
) -> Option<ResolvedThread> {
    let turn = ctx.thread.as_ref().filter(|t| t.id > 0)?;
    let explicit = explicit.filter(|id| *id > 0);
    if turn.chat_id == chat_id && (explicit.is_none() || explicit == Some(turn.id)) {
        return Some(ResolvedThread {
            id: turn.id,
            kind: turn.kind.clone(),
        });
    }
    let explicit = explicit?;
    let meta = chat_meta(host, chat_id)?;
    let kind = str_field(&meta, "kind");
    if kind == "private" {
        return Some(ResolvedThread {
            id: explicit,
            kind: "dm".into(),
        });
    }
    if bool_field(&meta, "is_forum")
        || meta.get("view_as_topics").and_then(Value::as_bool) == Some(true)
    {
        return Some(ResolvedThread {
            id: explicit,
            kind: "forum".into(),
        });
    }
    None
}

/// 该会话的 thread_id 是否允许出现在 brief 里（普通页面恒 false）
fn turn_allows_thread_id(ctx: &ToolCtx, chat_id: i64) -> bool {
    ctx.thread
        .as_ref()
        .map(|t| t.id > 0 && t.chat_id == chat_id)
        .unwrap_or(false)
}

/// 线程 → 历史接口的请求体
fn history_request(
    chat_id: i64,
    thread: Option<&ResolvedThread>,
    from: i64,
    limit: usize,
) -> Value {
    let limit = limit as i64;
    match thread.map(|t| t.kind.as_str()) {
        Some("dm") => json!({
            "@type": "getDirectMessagesChatTopicHistory",
            "chat_id": chat_id,
            "topic_id": thread.map(|t| t.id).unwrap_or(0),
            "from_message_id": from,
            "offset": 0,
            "limit": limit,
        }),
        Some("forum") => json!({
            "@type": "getForumTopicHistory",
            "chat_id": chat_id,
            "forum_topic_id": thread.map(|t| t.id).unwrap_or(0),
            "from_message_id": from,
            "offset": 0,
            "limit": limit,
        }),
        Some("comment") => json!({
            "@type": "getMessageThreadHistory",
            "chat_id": chat_id,
            "message_id": thread.map(|t| t.id).unwrap_or(0),
            "from_message_id": from,
            "offset": 0,
            "limit": limit,
        }),
        _ => json!({
            "@type": "getChatHistory",
            "chat_id": chat_id,
            "from_message_id": from,
            "offset": 0,
            "limit": limit,
        }),
    }
}

/// 线程 → sendMessage 的 topic_id 形态
fn topic_input(thread: &ResolvedThread) -> Value {
    match thread.kind.as_str() {
        "comment" => json!({ "@type": "messageTopicThread", "message_thread_id": thread.id }),
        "dm" => json!({
            "@type": "messageTopicDirectMessages",
            "direct_messages_chat_topic_id": thread.id,
        }),
        _ => json!({ "@type": "messageTopicForum", "forum_topic_id": thread.id as i32 }),
    }
}

/* ===================== 消息 brief ===================== */

/// 发送者标识：user:<id> / chat:<id>
fn sender_key(sender: &Value) -> String {
    match type_of(sender) {
        "messageSenderUser" => format!("user:{}", int_field(sender, "user_id").unwrap_or(0)),
        "messageSenderChat" => format!("chat:{}", int_field(sender, "chat_id").unwrap_or(0)),
        _ => String::new(),
    }
}

fn reply_to_id(message: &Value) -> Option<i64> {
    let reply = message.get("reply_to")?;
    if type_of(reply) == "messageReplyToMessage" {
        int_field(reply, "message_id")
    } else {
        None
    }
}

/// 消息正文（纯文本）：文本消息取 text.text，媒体消息取 caption.text
fn message_text(message: &Value) -> String {
    let content = message.get("content").unwrap_or(&Value::Null);
    match type_of(content) {
        "messageText" => str_field(content.get("text").unwrap_or(&Value::Null), "text").to_string(),
        _ => str_field(content.get("caption").unwrap_or(&Value::Null), "text").to_string(),
    }
}

/// 附件种类
fn attachments_of(message: &Value) -> Vec<String> {
    let content = message.get("content").unwrap_or(&Value::Null);
    match type_of(content) {
        "messagePhoto" => vec!["photo".into()],
        "messageVideo" => vec!["video".into()],
        "messageAnimation" => vec!["animation".into()],
        "messageVoiceNote" => vec!["voice".into()],
        "messageVideoNote" => vec!["video_note".into()],
        "messageAudio" => {
            let audio = content.get("audio").unwrap_or(&Value::Null);
            let title = str_field(audio, "title");
            let name = str_field(audio, "file_name");
            let label = if title.trim().is_empty() {
                name.trim()
            } else {
                title.trim()
            };
            vec![format!("audio:{label}")]
        }
        "messageDocument" => {
            let doc = content.get("document").unwrap_or(&Value::Null);
            vec![format!("document:{}", str_field(doc, "file_name"))]
        }
        "messageSticker" => {
            let sticker = content.get("sticker").unwrap_or(&Value::Null);
            vec![format!("sticker:{}", str_field(sticker, "emoji"))]
        }
        "messagePoll" => {
            let poll = content.get("poll").unwrap_or(&Value::Null);
            vec![format!("poll:{}", str_field(poll, "question"))]
        }
        "messageLocation" => vec!["location".into()],
        "messageContact" => vec!["contact".into()],
        _ => Vec::new(),
    }
}

/// 已下载到本地的文件路径（没下载完 / 路径为空 = 拿不到）
fn downloaded_path(file: &Value) -> String {
    let local = file.get("local").unwrap_or(&Value::Null);
    if bool_field(local, "is_downloading_completed") {
        str_field(local, "path").to_string()
    } else {
        String::new()
    }
}

fn push_unique(out: &mut Vec<String>, path: String) {
    if !path.is_empty() && !out.contains(&path) {
        out.push(path);
    }
}

/// 照片里已下载的最大尺寸路径（原图优先）
fn photo_path(photo: &Value) -> String {
    let mut sizes: Vec<&Value> = photo
        .get("sizes")
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    sizes.sort_by_key(|s| {
        let w = int_field(s, "width").unwrap_or(0);
        let h = int_field(s, "height").unwrap_or(0);
        std::cmp::Reverse(w.saturating_mul(h))
    });
    for size in sizes {
        let path = downloaded_path(size.get("photo").unwrap_or(&Value::Null));
        if !path.is_empty() {
            return path;
        }
    }
    String::new()
}

/// 消息里能直接交给 read_image 的本地图像路径
fn image_paths_of(message: &Value) -> Vec<String> {
    let content = message.get("content").unwrap_or(&Value::Null);
    let mut out: Vec<String> = Vec::new();
    match type_of(content) {
        "messagePhoto" => push_unique(
            &mut out,
            photo_path(content.get("photo").unwrap_or(&Value::Null)),
        ),
        "messageSticker" => {
            let sticker = content.get("sticker").unwrap_or(&Value::Null);
            if type_of(sticker.get("format").unwrap_or(&Value::Null)) != "stickerFormatTgs" {
                push_unique(
                    &mut out,
                    downloaded_path(sticker.get("sticker").unwrap_or(&Value::Null)),
                );
            }
            if out.is_empty() {
                let thumb = sticker
                    .get("thumbnail")
                    .and_then(|t| t.get("file"))
                    .unwrap_or(&Value::Null);
                push_unique(&mut out, downloaded_path(thumb));
            }
        }
        "messageAnimation" => {
            let animation = content.get("animation").unwrap_or(&Value::Null);
            push_unique(
                &mut out,
                downloaded_path(animation.get("animation").unwrap_or(&Value::Null)),
            );
            if out.is_empty() {
                let thumb = animation
                    .get("thumbnail")
                    .and_then(|t| t.get("file"))
                    .unwrap_or(&Value::Null);
                push_unique(&mut out, downloaded_path(thumb));
            }
        }
        "messageDocument" => {
            let doc = content.get("document").unwrap_or(&Value::Null);
            if str_field(doc, "mime_type").starts_with("image/") {
                push_unique(
                    &mut out,
                    downloaded_path(doc.get("document").unwrap_or(&Value::Null)),
                );
                if out.is_empty() {
                    let thumb = doc
                        .get("thumbnail")
                        .and_then(|t| t.get("file"))
                        .unwrap_or(&Value::Null);
                    push_unique(&mut out, downloaded_path(thumb));
                }
            }
        }
        _ => {}
    }
    out
}

/// 发送者显示名快照缓存：一屏消息不重复问宿主
#[derive(Default)]
struct NameCache {
    users: HashMap<i64, String>,
    chats: HashMap<i64, String>,
}

fn sender_name(host: &mut dyn AiHost, cache: &mut NameCache, sender: &Value) -> String {
    match type_of(sender) {
        "messageSenderUser" => {
            let id = int_field(sender, "user_id").unwrap_or(0);
            if let Some(name) = cache.users.get(&id) {
                return name.clone();
            }
            let name = opt_snapshot(host, SnapshotKind::UserName, id)
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            cache.users.insert(id, name.clone());
            name
        }
        "messageSenderChat" => {
            let id = int_field(sender, "chat_id").unwrap_or(0);
            if let Some(name) = cache.chats.get(&id) {
                return name.clone();
            }
            let name = opt_snapshot(host, SnapshotKind::ChatTitle, id)
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            cache.chats.insert(id, name.clone());
            name
        }
        _ => String::new(),
    }
}

/// 精简消息。整条 TDLib 消息太肥，不塞上下文。
fn to_brief(
    host: &mut dyn AiHost,
    cache: &mut NameCache,
    ctx: &ToolCtx,
    chat_id: i64,
    message: &Value,
    with_images: bool,
) -> Value {
    let sender = message.get("sender_id").unwrap_or(&Value::Null);
    let key = sender_key(sender);
    let name = sender_name(host, cache, sender);
    let sender_text = if name.is_empty() { key.clone() } else { name };
    if sender_text.is_empty() {
        return json!({
            "message_id": int_field(message, "id").unwrap_or(0),
            "date": int_field(message, "date").unwrap_or(0),
            "sender": "unknown",
            "sender_id": "",
            "text": message_text(message),
        });
    }
    let mut brief = json!({
        "message_id": int_field(message, "id").unwrap_or(0),
        "date": int_field(message, "date").unwrap_or(0),
        "sender": sender_text,
        "sender_id": key,
        "text": message_text(message),
    });
    // is_outgoing 含马甲身份：只有自己是 true 才输出（省 token）
    if bool_field(message, "is_outgoing") {
        brief["outgoing"] = Value::Bool(true);
    }
    if let Some(reply) = reply_to_id(message) {
        brief["reply_to_message_id"] = Value::from(reply);
    }
    // 非线程页不输出 thread_id（普通超群消息也常带 messageTopicThread）
    let topic = message.get("topic_id").unwrap_or(&Value::Null);
    let thread = match type_of(topic) {
        "messageTopicThread" => opt_int_field(topic, "message_thread_id"),
        "messageTopicForum" => opt_int_field(topic, "forum_topic_id"),
        "messageTopicDirectMessages" => opt_int_field(topic, "direct_messages_chat_topic_id"),
        _ => None,
    };
    if let Some(thread) = thread.filter(|t| *t > 0) {
        if turn_allows_thread_id(ctx, chat_id) {
            brief["thread_id"] = Value::from(thread);
        }
    }
    let attachments = attachments_of(message);
    if !attachments.is_empty() {
        brief["attachments"] = json!(attachments);
    }
    if with_images {
        let images = image_paths_of(message);
        if !images.is_empty() {
            brief["image_paths"] = json!(images);
        }
    }
    brief
}

/// 从接口回包里取消息数组（TDLib 的 messages），过滤 null
fn messages_of(value: &Value) -> Vec<Value> {
    value
        .get("messages")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter(|m| !m.is_null()).cloned().collect())
        .unwrap_or_default()
}

/* ===================== 分页（collectPaged / page_sizes） ===================== */

/// 分页取历史：逐页按 TD_PAGE_MAX 请求，直到取满 limit 或某页不满。
fn fetch_history(
    host: &mut dyn AiHost,
    chat_id: i64,
    thread: Option<&ResolvedThread>,
    limit: usize,
    from_message_id: Option<i64>,
) -> Result<(Vec<Value>, bool, i64), ToolReply> {
    let mut from = from_message_id.unwrap_or(0);
    let mut out: Vec<Value> = Vec::new();
    let mut truncated = false;
    for size in tools::page_sizes(limit) {
        let response = call_td(host, history_request(chat_id, thread, from, size))?;
        let page = messages_of(&response);
        if let Some(oldest) = page.last().and_then(|m| int_field(m, "id")) {
            from = oldest;
        }
        let got = page.len();
        out.extend(page);
        if got < size {
            truncated = false;
            break;
        }
        truncated = true;
    }
    Ok((out, truncated, from))
}

/* ===================== MarkdownV2 / quote ===================== */

/// 解析正文：统一走 TDLib parseTextEntities + MarkdownV2（严格模式）；解析不过就不发。
fn formatted_text(host: &mut dyn AiHost, text: &str) -> Result<Value, String> {
    if text.is_empty() {
        return Ok(json!({ "@type": "formattedText", "text": "", "entities": [] }));
    }
    let request = serde_json::to_value(td::parse_text_entities(
        text.to_string(),
        td::TextParseMode::textParseModeMarkdown { version: 2 },
    ))
    .map_err(|e| format!("请求序列化失败: {e}"))?;
    let parsed = host
        .call(HostRequest::Tdlib {
            request,
            timeout_ms: TD_TIMEOUT_MS,
        })
        .map_err(|message| message)?;
    // 严格模式解析失败时 TDLib 可能返回空文本而不是 error：非空输入被啃成空 = 解析失败
    if str_field(&parsed, "text").is_empty() {
        return Err("解析结果为空（正文只有未展开的标记）".to_string());
    }
    Ok(parsed)
}

/// MarkdownV2 解析失败的统一错误（不发送，回给模型改）
fn markdown_error(reason: &str) -> ToolReply {
    err(
        "invalid_args",
        format!(
            "MarkdownV2 解析失败，消息没有发送：{reason}。请按 Telegram MarkdownV2 修正后重试（标记要成对；正文里的 _ * [ ] ( ) ~ > # + - = | {{ }} . ! 都要转义）。"
        ),
    )
}

/// 引用片段在原消息纯文本里的位置（UTF-16 码元，TDLib inputTextQuote.position 的单位）
fn quote_position(plain: &str, quote: &str) -> Option<i32> {
    if quote.is_empty() {
        return None;
    }
    let byte = plain.find(quote)?;
    Some(plain[..byte].encode_utf16().count() as i32)
}

/// 构造回复目标；quote 找不到就不带 quote（按整条回复），并回一条警告 —— 绝不瞎猜位置
fn reply_to_of(
    host: &mut dyn AiHost,
    chat_id: i64,
    message_id: Option<i64>,
    quote: &str,
) -> Result<(Option<Value>, Option<String>), ToolReply> {
    let Some(message_id) = message_id.filter(|id| *id > 0) else {
        return Ok((None, None));
    };
    let mut reply = json!({
        "@type": "inputMessageReplyToMessage",
        "message_id": message_id,
        "checklist_task_id": 0,
        "poll_option_id": "",
    });
    if quote.is_empty() {
        return Ok((Some(reply), None));
    }
    let response = call_td(
        host,
        json!({ "@type": "getMessage", "chat_id": chat_id, "message_id": message_id }),
    )?;
    match quote_position(&message_text(&response), quote) {
        Some(position) => {
            reply["quote"] = json!({
                "@type": "inputTextQuote",
                "text": { "@type": "formattedText", "text": quote, "entities": [] },
                "rich_texts": [],
                "position": position,
            });
            Ok((Some(reply), None))
        }
        None => Ok((
            Some(reply),
            Some("quote_not_found:引用的片段不在原消息里，已按整条回复发送".into()),
        )),
    }
}

/* ===================== 只读工具：历史 / 消息 ===================== */

fn tool_get_recent_messages(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let thread = resolve_thread(host, ctx, chat_id, arg_i64(args, "thread_id"));
    let limit = tools::clamp_limit("get_recent_messages", arg_usize(args, "limit")).0;
    let (messages, truncated, next) = match fetch_history(
        host,
        chat_id,
        thread.as_ref(),
        limit,
        arg_i64(args, "before_message_id"),
    ) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let mut cache = NameCache::default();
    let briefs: Vec<Value> = messages
        .iter()
        .map(|m| to_brief(host, &mut cache, ctx, chat_id, m, false))
        .collect();
    ToolReply::Result(list_result(
        "get_recent_messages",
        arg_usize(args, "limit"),
        briefs,
        EnvOpts {
            truncated,
            next_cursor: Some(next),
            warnings: Vec::new(),
        },
    ))
}

fn tool_get_visible_messages(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let value = match snapshot(host, SnapshotKind::VisibleMessages, 0) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ids: Vec<Value> = value
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|v| as_i64(v).unwrap_or(0) > 0)
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    ToolReply::Result(list_result(
        "get_visible_messages",
        arg_usize(args, "limit"),
        ids,
        EnvOpts::default(),
    ))
}

/// 链接预览 → 模型读得懂的字段
fn link_preview_info(message_id: i64, preview: &Value) -> Value {
    let link_type = preview.get("type").unwrap_or(&Value::Null);
    let mut info = json!({
        "message_id": message_id,
        "url": str_field(preview, "url"),
        "display_url": str_field(preview, "display_url"),
        "site_name": str_field(preview, "site_name"),
        "title": str_field(preview, "title"),
        "description": str_field(preview.get("description").unwrap_or(&Value::Null), "text"),
        "author": str_field(preview, "author"),
        "type": type_of(link_type),
    });
    if let Some(media) = link_media_info(link_type) {
        info["media"] = media;
    }
    info
}

fn file_info(file: &Value) -> Value {
    json!({
        "file_name": str_field(file, "file_name"),
        "mime_type": str_field(file, "mime_type"),
        "duration": int_field(file, "duration").unwrap_or(0),
        "width": int_field(file, "width").unwrap_or(0),
        "height": int_field(file, "height").unwrap_or(0),
    })
}

fn link_media_info(link_type: &Value) -> Option<Value> {
    let kind = type_of(link_type);
    let media = match kind {
        "linkPreviewTypeAnimation" => {
            let mut v = file_info(link_type.get("animation")?);
            v["kind"] = json!("animation");
            v
        }
        "linkPreviewTypeVideo" => {
            let mut v = file_info(link_type.get("video")?);
            v["kind"] = json!("video");
            v
        }
        "linkPreviewTypeAudio" => {
            let mut v = file_info(link_type.get("audio")?);
            v["kind"] = json!("audio");
            v
        }
        "linkPreviewTypeVoiceNote" => {
            let voice = link_type.get("voice_note")?;
            json!({
                "kind": "voice_note",
                "mime_type": str_field(voice, "mime_type"),
                "duration": int_field(voice, "duration").unwrap_or(0),
            })
        }
        "linkPreviewTypeVideoNote" => {
            let note = link_type.get("video_note")?;
            let length = int_field(note, "length").unwrap_or(0);
            json!({
                "kind": "video_note",
                "duration": int_field(note, "duration").unwrap_or(0),
                "width": length,
                "height": length,
            })
        }
        "linkPreviewTypeDocument" => {
            let doc = link_type.get("document")?;
            json!({
                "kind": "document",
                "file_name": str_field(doc, "file_name"),
                "mime_type": str_field(doc, "mime_type"),
            })
        }
        "linkPreviewTypeSticker" => {
            let sticker = link_type.get("sticker")?;
            json!({
                "kind": "sticker",
                "emoji": str_field(sticker, "emoji"),
                "sticker_format": type_of(sticker.get("format").unwrap_or(&Value::Null)),
                "width": int_field(sticker, "width").unwrap_or(0),
                "height": int_field(sticker, "height").unwrap_or(0),
            })
        }
        "linkPreviewTypeEmbeddedAnimationPlayer" | "linkPreviewTypeEmbeddedVideoPlayer" => {
            json!({
                "kind": if kind == "linkPreviewTypeEmbeddedAnimationPlayer" {
                    "embedded_animation"
                } else {
                    "embedded_video"
                },
                "duration": int_field(link_type, "duration").unwrap_or(0),
                "width": int_field(link_type, "width").unwrap_or(0),
                "height": int_field(link_type, "height").unwrap_or(0),
            })
        }
        _ => return None,
    };
    Some(media)
}

fn tool_get_link_previews(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ids: Vec<i64> = args
        .get("message_ids")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(as_i64).collect())
        .unwrap_or_default();
    if ids.is_empty() {
        return err("invalid_args", "参数 message_ids 不能为空");
    }
    let mut previews: Vec<Value> = Vec::new();
    let mut no_preview: Vec<Value> = Vec::new();
    for id in ids {
        let message = match call_td(
            host,
            json!({ "@type": "getMessage", "chat_id": chat_id, "message_id": id }),
        ) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let content = message.get("content").unwrap_or(&Value::Null);
        // 链接预览只挂在文本消息上（TDLib messageText.link_preview）
        if type_of(content) == "messageText" && content.get("link_preview").is_some() {
            let preview = content.get("link_preview").cloned().unwrap_or(Value::Null);
            previews.push(link_preview_info(
                int_field(&message, "id").unwrap_or(id),
                &preview,
            ));
        } else {
            no_preview.push(Value::from(int_field(&message, "id").unwrap_or(id)));
        }
    }
    let mut data = json!({ "chat_id": chat_id, "previews": previews });
    if !no_preview.is_empty() {
        data["no_preview"] = json!(no_preview);
    }
    ToolReply::Result(single_result("get_link_previews", data, EnvOpts::default()))
}

fn tool_get_message(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let message_id = match need_i64(args, "message_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let message = match call_td(
        host,
        json!({ "@type": "getMessage", "chat_id": chat_id, "message_id": message_id }),
    ) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let mut cache = NameCache::default();
    let brief = to_brief(host, &mut cache, ctx, chat_id, &message, true);
    ToolReply::Result(single_result("get_message", brief, EnvOpts::default()))
}

fn tool_get_reply_chain(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let message_id = match need_i64(args, "message_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let raw_limit = arg_usize(args, "limit");
    let limit = tools::clamp_limit("get_reply_chain", raw_limit).0;
    let mut cache = NameCache::default();

    // 1) 是线程（超群回复线程 / 频道评论）→ getMessageThreadHistory 一次拿全
    let thread = ResolvedThread {
        id: message_id,
        kind: "comment".into(),
    };
    if let Ok((messages, truncated, next)) =
        fetch_history(host, chat_id, Some(&thread), limit, None)
    {
        if !messages.is_empty() {
            let briefs: Vec<Value> = messages
                .iter()
                .map(|m| to_brief(host, &mut cache, ctx, chat_id, m, false))
                .collect();
            return ToolReply::Result(list_result(
                "get_reply_chain",
                raw_limit,
                briefs,
                EnvOpts {
                    truncated,
                    next_cursor: Some(next),
                    warnings: Vec::new(),
                },
            ));
        }
    }

    // 2) 退化：沿 reply_to 逐级向上（每条一次 getMessage，链长上限 = limit）
    let mut chain: Vec<Value> = Vec::new();
    let mut cursor = Some(message_id);
    let mut truncated = false;
    while let Some(id) = cursor {
        if chain.len() >= limit {
            truncated = true;
            break;
        }
        let message = match call_td(
            host,
            json!({ "@type": "getMessage", "chat_id": chat_id, "message_id": id }),
        ) {
            Ok(v) => v,
            Err(e) => return e,
        };
        chain.push(to_brief(host, &mut cache, ctx, chat_id, &message, false));
        cursor = reply_to_id(&message);
    }
    ToolReply::Result(list_result(
        "get_reply_chain",
        raw_limit,
        chain,
        EnvOpts {
            truncated,
            next_cursor: None,
            warnings: Vec::new(),
        },
    ))
}

fn tool_search_messages(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let raw_limit = arg_usize(args, "limit");
    let limit = tools::clamp_limit("search_messages", raw_limit).0;
    let query = arg_str(args, "query").unwrap_or("").to_string();
    let mut warnings: Vec<String> = Vec::new();

    // 发送者只支持数字 id（@username 要额外查用户， 也不做）
    let mut sender_value = Value::Null;
    if let Some(raw) = args.get("sender") {
        let parsed = match raw {
            Value::String(s) => s.trim().parse::<i64>().ok(),
            other => as_i64(other),
        };
        match parsed {
            Some(id) if id > 0 => {
                sender_value = json!({ "@type": "messageSenderUser", "user_id": id });
            }
            _ => warnings.push("sender_ignored:只支持数字用户 id".into()),
        }
    }

    let mut from = 0i64;
    let mut out: Vec<Value> = Vec::new();
    let mut truncated = false;
    for size in tools::page_sizes(limit) {
        let mut request = json!({
            "@type": "searchChatMessages",
            "chat_id": chat_id,
            "query": query,
            "from_message_id": from,
            "offset": 0,
            "limit": size as i64,
        });
        if !sender_value.is_null() {
            request["sender_id"] = sender_value.clone();
        }
        let response = match call_td(host, request) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let page = messages_of(&response);
        if let Some(oldest) = page.last().and_then(|m| int_field(m, "id")) {
            from = oldest;
        }
        let got = page.len();
        out.extend(page);
        if got < size {
            truncated = false;
            break;
        }
        truncated = true;
    }
    let mut cache = NameCache::default();
    let briefs: Vec<Value> = out
        .iter()
        .map(|m| to_brief(host, &mut cache, ctx, chat_id, m, false))
        .collect();
    ToolReply::Result(list_result(
        "search_messages",
        raw_limit,
        briefs,
        EnvOpts {
            truncated,
            next_cursor: Some(from),
            warnings,
        },
    ))
}

/* ===================== 用户 / 会话摘要 ===================== */

/// 用户精简字段（get_user_info / get_me 共用）
fn user_summary(user: &Value) -> Value {
    let active = user
        .get("usernames")
        .and_then(|u| u.get("active_usernames"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut summary = json!({
        "user_id": int_field(user, "id").unwrap_or(0),
        "name": format!("{} {}", str_field(user, "first_name").trim(), str_field(user, "last_name").trim())
            .trim()
            .to_string(),
        "username": active,
        "type": type_of(user.get("type").unwrap_or(&Value::Null)),
        "is_contact": bool_field(user, "is_contact"),
        "is_mutual_contact": bool_field(user, "is_mutual_contact"),
        "is_close_friend": bool_field(user, "is_close_friend"),
        "is_premium": bool_field(user, "is_premium"),
        "is_support": bool_field(user, "is_support"),
        "status": type_of(user.get("status").unwrap_or(&Value::Null)),
    });
    let language = str_field(user, "language_code");
    if !language.is_empty() {
        summary["language_code"] = json!(language);
    }
    summary
}

/// full=true：TDLib 原始 user + getUserFullInfo（拿不到 FullInfo 不影响 user）
fn user_full(host: &mut dyn AiHost, user: &Value) -> Value {
    let id = int_field(user, "id").unwrap_or(0);
    let full = call_td(host, json!({ "@type": "getUserFullInfo", "user_id": id })).ok();
    json!({ "user": user, "full_info": full })
}

/// 群的全量信息（loadGroupFullInfo：群对象 + FullInfo，任一失败都不断）
fn group_full_info(host: &mut dyn AiHost, chat: &Value) -> Value {
    let chat_type = chat.get("type").unwrap_or(&Value::Null);
    if type_of(chat_type) == "chatTypeSupergroup" {
        let sg = int_field(chat_type, "supergroup_id").unwrap_or(0);
        let group = call_td(
            host,
            json!({ "@type": "getSupergroup", "supergroup_id": sg }),
        )
        .ok();
        let full = call_td(
            host,
            json!({ "@type": "getSupergroupFullInfo", "supergroup_id": sg }),
        )
        .ok();
        json!({ "group": group, "full_info": full })
    } else {
        let bg = int_field(chat_type, "basic_group_id").unwrap_or(0);
        let group = call_td(
            host,
            json!({ "@type": "getBasicGroup", "basic_group_id": bg }),
        )
        .ok();
        let full = call_td(
            host,
            json!({ "@type": "getBasicGroupFullInfo", "basic_group_id": bg }),
        )
        .ok();
        json!({ "group": group, "full_info": full })
    }
}

/// 群简介 / 成员数等摘要字段
fn group_summary(chat_id: i64, chat: &Value, full_info: &Value) -> Value {
    json!({
        "chat_id": chat_id,
        "title": str_field(chat, "title"),
        "description": str_field(full_info, "description"),
        "member_count": int_field(full_info, "member_count").unwrap_or(0),
        "administrator_count": int_field(full_info, "administrator_count").unwrap_or(0),
        "banned_count": int_field(full_info, "banned_count").unwrap_or(0),
        "is_all_history_available": bool_field(full_info, "is_all_history_available"),
        "linked_chat_id": opt_int_field(full_info, "linked_chat_id").unwrap_or(0),
        "invite_link": str_field(full_info, "invite_link"),
    })
}

fn tool_get_chat_by_username(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let raw = arg_str(args, "username")
        .unwrap_or("")
        .trim()
        .trim_start_matches('@')
        .to_string();
    if raw.is_empty() {
        return err("invalid_args", "参数 username 不能为空");
    }
    let found = match call_td(
        host,
        json!({ "@type": "searchPublicChat", "username": raw }),
    ) {
        Ok(v) => v,
        Err(e) => {
            let why = match &e {
                ToolReply::Error { message, .. } => message.clone(),
                _ => String::new(),
            };
            return err("invalid_args", format!("@{raw} 没有对应的公开对话：{why}"));
        }
    };
    let chat_type = found.get("type").unwrap_or(&Value::Null);
    let mut base = json!({
        "username": raw,
        "chat_id": int_field(&found, "id").unwrap_or(0),
        "title": str_field(&found, "title"),
        "type": type_of(chat_type),
        "supergroup_id": opt_int_field(chat_type, "supergroup_id").unwrap_or(0),
        "is_channel": chat_type.get("is_channel").and_then(Value::as_bool).unwrap_or(false),
        "animated_photo": found.get("photo").map(|p| bool_field(p, "has_animation")).unwrap_or(false),
        "has_protected_content": bool_field(&found, "has_protected_content"),
    });

    match type_of(chat_type) {
        "chatTypeSupergroup" | "chatTypeBasicGroup" => {
            let group = group_full_info(host, &found);
            let full_info = group.get("full_info").cloned().unwrap_or(Value::Null);
            let source = full_info.as_object().cloned().unwrap_or_default();
            if let Some(target) = base.as_object_mut() {
                for key in [
                    "description",
                    "member_count",
                    "administrator_count",
                    "banned_count",
                    "is_all_history_available",
                    "linked_chat_id",
                    "invite_link",
                ] {
                    if let Some(value) = source.get(key) {
                        target.insert(key.to_string(), value.clone());
                    }
                }
            }
            ToolReply::Result(single_result(
                "get_chat_by_username",
                base,
                EnvOpts::default(),
            ))
        }
        "chatTypePrivate" | "chatTypeSecret" => {
            let user_id = int_field(chat_type, "user_id").unwrap_or(0);
            let user = call_td(host, json!({ "@type": "getUser", "user_id": user_id })).ok();
            let full = call_td(
                host,
                json!({ "@type": "getUserFullInfo", "user_id": user_id }),
            )
            .ok();
            if let Some(user) = user {
                let profile_photo = user.get("profile_photo").cloned().unwrap_or(Value::Null);
                let bio = full
                    .as_ref()
                    .and_then(|f| f.get("bio"))
                    .map(|b| str_field(b, "text").to_string())
                    .unwrap_or_default();
                base["user"] = json!({
                    "user_id": int_field(&user, "id").unwrap_or(user_id),
                    "name": format!("{} {}", str_field(&user, "first_name").trim(), str_field(&user, "last_name").trim())
                        .trim()
                        .to_string(),
                    "username": user
                        .get("usernames")
                        .and_then(|u| u.get("active_usernames"))
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                    "type": type_of(user.get("type").unwrap_or(&Value::Null)),
                    "is_contact": bool_field(&user, "is_contact"),
                    "is_premium": bool_field(&user, "is_premium"),
                    "animated_avatar": bool_field(&profile_photo, "has_animation"),
                    "bio": bio,
                });
            }
            ToolReply::Result(single_result(
                "get_chat_by_username",
                base,
                EnvOpts::default(),
            ))
        }
        _ => ToolReply::Result(single_result(
            "get_chat_by_username",
            base,
            EnvOpts::default(),
        )),
    }
}

fn tool_get_chat_info(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let full = arg_bool(args, "full", false);
    let chat = match call_td(host, json!({ "@type": "getChat", "chat_id": chat_id })) {
        Ok(v) => v,
        Err(e) => {
            if let Some(meta) = chat_meta(host, chat_id) {
                let mut opts = EnvOpts::default();
                opts.warnings.push("chat_not_loaded".into());
                return ToolReply::Result(single_result("get_chat_info", meta, opts));
            }
            return e;
        }
    };
    if full {
        return ToolReply::Result(single_result("get_chat_info", chat, EnvOpts::default()));
    }
    let chat_type = chat.get("type").unwrap_or(&Value::Null);
    let permissions = chat.get("permissions").cloned().unwrap_or(Value::Null);
    let mut data = json!({
        "chat_id": int_field(&chat, "id").unwrap_or(chat_id),
        "title": str_field(&chat, "title"),
        "type": type_of(chat_type),
        "supergroup_id": opt_int_field(chat_type, "supergroup_id"),
        "basic_group_id": opt_int_field(chat_type, "basic_group_id"),
        "is_channel": chat_type.get("is_channel").and_then(Value::as_bool),
        "unread_count": int_field(&chat, "unread_count").unwrap_or(0),
        "unread_mention_count": int_field(&chat, "unread_mention_count").unwrap_or(0),
        "has_protected_content": bool_field(&chat, "has_protected_content"),
        "is_marked_as_unread": bool_field(&chat, "is_marked_as_unread"),
        "view_as_topics": chat.get("view_as_topics").and_then(Value::as_bool),
    });
    if permissions.is_object() {
        data["my_permissions"] = json!({
            "can_send_basic_messages": bool_field(&permissions, "can_send_basic_messages"),
            "can_send_media": bool_field(&permissions, "can_send_photos") || bool_field(&permissions, "can_send_videos"),
            "can_send_polls": bool_field(&permissions, "can_send_polls"),
            "can_change_info": bool_field(&permissions, "can_change_info"),
            "can_invite_users": bool_field(&permissions, "can_invite_users"),
            "can_pin_messages": bool_field(&permissions, "can_pin_messages"),
        });
    }
    ToolReply::Result(single_result("get_chat_info", data, EnvOpts::default()))
}

fn tool_get_group_info(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let full = arg_bool(args, "full", false);
    let chat = match call_td(host, json!({ "@type": "getChat", "chat_id": chat_id })) {
        Ok(v) => v,
        Err(e) => {
            if let Some(meta) = chat_meta(host, chat_id) {
                let mut opts = EnvOpts::default();
                opts.warnings.push("chat_not_loaded".into());
                return ToolReply::Result(single_result("get_group_info", meta, opts));
            }
            return e;
        }
    };
    let chat_type = chat.get("type").unwrap_or(&Value::Null);
    let kind = type_of(chat_type);
    if kind != "chatTypeBasicGroup" && kind != "chatTypeSupergroup" {
        let mut opts = EnvOpts::default();
        opts.warnings.push("not_a_group".into());
        return ToolReply::Result(single_result("get_group_info", json!({}), opts));
    }

    let group = group_full_info(host, &chat);
    if full {
        return ToolReply::Result(single_result("get_group_info", group, EnvOpts::default()));
    }
    let full_info = group.get("full_info").cloned().unwrap_or(Value::Null);
    let mut data = group_summary(chat_id, &chat, &full_info);

    // 管理员列表（权限不足时不影响其余信息）
    let mut administrators: Vec<Value> = Vec::new();
    if let Ok(response) = call_td(
        host,
        json!({ "@type": "getChatAdministrators", "chat_id": chat_id }),
    ) {
        let mut cache = NameCache::default();
        for admin in response
            .get("administrators")
            .and_then(Value::as_array)
            .map(|a| a.iter())
            .into_iter()
            .flatten()
        {
            let member_id = admin.get("member_id").unwrap_or(&Value::Null);
            let user_id = int_field(member_id, "user_id").unwrap_or(0);
            let name = sender_name(host, &mut cache, member_id);
            let status = admin.get("status").unwrap_or(&Value::Null);
            administrators.push(json!({
                "user_id": user_id,
                "name": if name.is_empty() { user_id.to_string() } else { name },
                "custom_title": str_field(admin, "tag"),
                "is_owner": type_of(status) == "chatMemberStatusCreator",
            }));
        }
    }
    data["administrators"] = Value::Array(administrators);
    ToolReply::Result(single_result("get_group_info", data, EnvOpts::default()))
}

fn tool_get_user_info(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let user_id = match need_i64(args, "user_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match call_td(host, json!({ "@type": "getUser", "user_id": user_id })) {
        Ok(v) => v,
        Err(e) => {
            if let Some(meta) = opt_snapshot(host, SnapshotKind::UserMeta, user_id) {
                let mut opts = EnvOpts::default();
                opts.warnings.push("user_not_loaded".into());
                return ToolReply::Result(single_result("get_user_info", meta, opts));
            }
            return e;
        }
    };
    if arg_bool(args, "full", false) {
        return ToolReply::Result(single_result(
            "get_user_info",
            user_full(host, &user),
            EnvOpts::default(),
        ));
    }
    ToolReply::Result(single_result(
        "get_user_info",
        user_summary(&user),
        EnvOpts::default(),
    ))
}

fn tool_get_me(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let me = match call_td(host, json!({ "@type": "getMe" })) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if arg_bool(args, "full", false) {
        return ToolReply::Result(single_result(
            "get_me",
            user_full(host, &me),
            EnvOpts::default(),
        ));
    }
    let mut data = user_summary(&me);
    // my_sender_id 与消息 brief 的 sender_id 同一套写法，模型可直接比对是不是我发的
    data["my_sender_id"] = json!(format!("user:{}", int_field(&me, "id").unwrap_or(0)));
    ToolReply::Result(single_result("get_me", data, EnvOpts::default()))
}

/// 成员条目
fn member_entry(host: &mut dyn AiHost, cache: &mut NameCache, member: &Value) -> Value {
    let member_id = member.get("member_id").unwrap_or(&Value::Null);
    let user_id = int_field(member_id, "user_id");
    let name = sender_name(host, cache, member_id);
    let username = user_id
        .and_then(|id| opt_snapshot(host, SnapshotKind::UserMeta, id))
        .and_then(|meta| {
            meta.get("username")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    let mut entry = json!({
        "member_id": user_id.unwrap_or_else(|| int_field(member_id, "chat_id").unwrap_or(0)),
        "member_type": if user_id.is_some() { "user" } else { "chat" },
        "name": if name.is_empty() { user_id.map(|id| id.to_string()).unwrap_or_default() } else { name },
        "username": username,
        "status": type_of(member.get("status").unwrap_or(&Value::Null)),
    });
    let tag = str_field(member, "tag");
    if !tag.is_empty() {
        entry["tag"] = json!(tag);
    }
    entry
}

fn tool_get_members(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let raw_limit = arg_usize(args, "limit");
    let limit = tools::clamp_limit("get_members", raw_limit).0;
    let offset = arg_i64(args, "offset").unwrap_or(0).max(0);
    let meta = match chat_meta(host, chat_id) {
        Some(v) => v,
        None => {
            let mut opts = EnvOpts::default();
            opts.warnings.push("chat_not_loaded".into());
            return ToolReply::Result(list_result("get_members", raw_limit, Vec::new(), opts));
        }
    };
    let kind = str_field(&meta, "kind").to_string();
    let mut cache = NameCache::default();

    if kind == "private" || kind == "secret" {
        let user_id = int_field(&meta, "user_id").unwrap_or(0);
        let member = match call_td(
            host,
            json!({
                "@type": "getChatMember",
                "chat_id": chat_id,
                "member_id": { "@type": "messageSenderUser", "user_id": user_id },
            }),
        ) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let entry = member_entry(host, &mut cache, &member);
        return ToolReply::Result(list_result(
            "get_members",
            raw_limit,
            vec![entry],
            EnvOpts::default(),
        ));
    }

    if kind == "group" {
        // 超群走 getSupergroupMembers（offset 分页）；基本群取 FullInfo 里的成员再本地切片
        if let Some(supergroup_id) = meta.get("supergroup_id").and_then(as_i64) {
            let mut members: Vec<Value> = Vec::new();
            let mut cursor = offset;
            let mut truncated = false;
            for size in tools::page_sizes(limit.saturating_add(offset as usize)) {
                let response = match call_td(
                    host,
                    json!({
                        "@type": "getSupergroupMembers",
                        "supergroup_id": supergroup_id,
                        "offset": cursor,
                        "limit": size as i64,
                    }),
                ) {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                let page: Vec<Value> = response
                    .get("members")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter(|m| !m.is_null()).cloned().collect())
                    .unwrap_or_default();
                let got = page.len();
                members.extend(page);
                if got < size {
                    truncated = false;
                    break;
                }
                cursor += size as i64;
                truncated = true;
                if members.len() > offset as usize + limit {
                    break;
                }
            }
            let entries: Vec<Value> = members
                .into_iter()
                .skip(offset as usize)
                .take(limit)
                .map(|m| member_entry(host, &mut cache, &m))
                .collect();
            let next = offset + entries.len() as i64;
            return ToolReply::Result(list_result(
                "get_members",
                raw_limit,
                entries,
                EnvOpts {
                    truncated,
                    next_cursor: Some(next),
                    warnings: Vec::new(),
                },
            ));
        }
        if let Some(basic_group_id) = meta.get("basic_group_id").and_then(as_i64) {
            let response = match call_td(
                host,
                json!({ "@type": "getBasicGroupFullInfo", "basic_group_id": basic_group_id }),
            ) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let all: Vec<Value> = response
                .get("members")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter(|m| !m.is_null()).cloned().collect())
                .unwrap_or_default();
            let total = all.len();
            let entries: Vec<Value> = all
                .into_iter()
                .skip(offset as usize)
                .take(limit)
                .map(|m| member_entry(host, &mut cache, &m))
                .collect();
            let next = offset + entries.len() as i64;
            return ToolReply::Result(list_result(
                "get_members",
                raw_limit,
                entries,
                EnvOpts {
                    truncated: next as usize >= total,
                    next_cursor: Some(next),
                    warnings: Vec::new(),
                },
            ));
        }
    }
    ToolReply::Result(list_result(
        "get_members",
        raw_limit,
        Vec::new(),
        EnvOpts::default(),
    ))
}

fn tool_get_member_rights(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let member_id = match arg_i64(args, "member_id") {
        Some(id) if id > 0 => id,
        _ => match call_td(host, json!({ "@type": "getMe" })) {
            Ok(me) => int_field(&me, "id").unwrap_or(0),
            Err(e) => return e,
        },
    };
    let member = match call_td(
        host,
        json!({
            "@type": "getChatMember",
            "chat_id": chat_id,
            "member_id": { "@type": "messageSenderUser", "user_id": member_id },
        }),
    ) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let status = member.get("status").cloned().unwrap_or(Value::Null);
    let status_kind = type_of(&status);
    // 管理员看 rights，被限制的看 permissions；创建者 / 普通成员没有额外权限位
    let rights = match status_kind {
        "chatMemberStatusAdministrator" => status.get("rights").cloned().unwrap_or(Value::Null),
        "chatMemberStatusRestricted" => status.get("permissions").cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let mut data = json!({
        "chat_id": chat_id,
        "member_id": member_id,
        "status": status_kind,
        "is_owner": status_kind == "chatMemberStatusCreator",
        "rights": rights,
    });
    if status_kind == "chatMemberStatusCreator" {
        data["is_anonymous"] = json!(bool_field(&status, "is_anonymous"));
    }
    if status_kind == "chatMemberStatusRestricted" {
        data["restricted_until_date"] =
            json!(int_field(&status, "restricted_until_date").unwrap_or(0));
    }
    if status_kind == "chatMemberStatusBanned" {
        data["banned_until_date"] = json!(int_field(&status, "banned_until_date").unwrap_or(0));
    }
    let tag = str_field(&member, "tag");
    if !tag.is_empty() {
        data["tag"] = json!(tag);
    }
    ToolReply::Result(single_result("get_member_rights", data, EnvOpts::default()))
}

/* ===================== 联网搜索 ===================== */

/// 供应商侧托管 web_search 是否确定可用
fn hosted_web_search_supported(endpoint: &str, format: usize) -> bool {
    match format {
        2 => true,                                // anthropic
        1 => endpoint.contains("api.openai.com"), // openai-responses
        _ => false,
    }
}

/// DeepSeek 的联网搜索是独立的 Tools API：POST {base}/tools/search（不在 Responses 里）
fn uses_tools_search(base: &str) -> bool {
    base.contains("deepseek.com")
}

/// DeepSeek 搜索结果 → 给模型看的文本（标题 / 站点 / 日期 / 摘要 / 链接）
fn search_results_text(value: &Value) -> Result<String, String> {
    let results = value
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(|| "搜索接口没有返回 results".to_string())?;
    if results.is_empty() {
        return Err("搜索没有结果".to_string());
    }
    let mut out = String::new();
    for (index, item) in results.iter().take(SEARCH_MAX_RESULTS).enumerate() {
        let title = str_field(item, "title");
        let url = str_field(item, "url");
        let summary = str_field(item, "summary");
        let date = str_field(item, "date");
        let site = str_field(item, "site_name");
        out.push_str(&format!("{}. {title}", index + 1));
        if !site.is_empty() {
            out.push_str(&format!("（{site}）"));
        }
        if !date.is_empty() {
            out.push_str(&format!(" {date}"));
        }
        out.push('\n');
        if !summary.is_empty() {
            out.push_str(summary.trim());
            out.push('\n');
        }
        if !url.is_empty() {
            out.push_str(url);
            out.push('\n');
        }
        out.push('\n');
    }
    Ok(out.trim_end().to_string())
}

/// 调 DeepSeek 的 Tools API 搜索（同步 ureq，60s 超时）
fn deepseek_search(base: &str, key: &str, query: &str) -> Result<String, String> {
    let url = format!("{}/tools/search", base.trim_end_matches('/'));
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(SEARCH_TIMEOUT_SECS))
        .build();
    let payload = serde_json::to_string(&json!({ "query": query }))
        .map_err(|e| format!("搜索请求序列化失败: {e}"))?;
    let request = agent
        .post(&url)
        .set("Content-Type", "application/json")
        .set("Authorization", &format!("Bearer {key}"))
        .set("User-Agent", &super::user_agent());
    match request.send_string(&payload) {
        Ok(response) => {
            let body = response
                .into_string()
                .map_err(|e| format!("搜索接口读取失败: {e}"))?;
            let value: Value =
                serde_json::from_str(&body).map_err(|e| format!("搜索接口返回不合法 JSON: {e}"))?;
            search_results_text(&value)
        }
        Err(ureq::Error::Status(status, response)) => {
            let body = response.into_string().unwrap_or_default();
            let snippet: String = body.chars().take(200).collect();
            Err(format!("搜索接口请求失败 (HTTP {status}): {snippet}"))
        }
        Err(error) => Err(format!("联网搜索失败: {error}")),
    }
}

fn tool_web_search(
    cfg: &TurnConfig,
    _host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let query = arg_str(args, "query").unwrap_or("").trim().to_string();
    if query.is_empty() {
        return err("invalid_args", "query 不能为空");
    }
    let custom = cfg.search_endpoint.trim().trim_end_matches('/').to_string();
    let base = if custom.is_empty() {
        cfg.endpoint.trim().trim_end_matches('/').to_string()
    } else {
        custom.clone()
    };
    if base.is_empty() {
        return err(
            "invalid_args",
            "当前没有可用的搜索接口地址：请在设置「AI 工具」里配置搜索接口",
        );
    }
    let key = if custom.is_empty() {
        cfg.api_key.clone()
    } else {
        cfg.search_key
            .clone()
            .filter(|k| !k.trim().is_empty())
            .unwrap_or_else(|| cfg.api_key.clone())
    };
    if key.trim().is_empty() {
        return err("invalid_args", "未保存 API Key：联网搜索需要可用的密钥");
    }

    // DeepSeek 只认自己的 Tools API：直接搜，不需要搜索模型、也不多花一次模型调用
    if uses_tools_search(&base) {
        return match deepseek_search(&base, &key, &query) {
            Ok(text) => ToolReply::Result(single_result(
                "web_search",
                json!({ "query": query, "text": text }),
                EnvOpts::default(),
            )),
            Err(message) => err("internal", message),
        };
    }

    let model = if cfg.search_model.trim().is_empty() {
        cfg.model.trim().to_string()
    } else {
        cfg.search_model.trim().to_string()
    };
    if model.is_empty() {
        return err(
            "invalid_args",
            "搜索模型为空：请在设置「AI 工具」里填写搜索模型",
        );
    }
    let format = if custom.is_empty() { cfg.format } else { 1 }; // 自定义搜索接口按 OpenAI Responses 协议
    if custom.is_empty() && !hosted_web_search_supported(&base, format) {
        return err(
            "invalid_args",
            "当前供应商协议不支持联网搜索：请在设置「AI 工具」里给搜索配置接口地址",
        );
    }

    let messages = vec![
        ChatMessage {
            role: "system".into(),
            text: SEARCH_SYSTEM.to_string(),
            ..Default::default()
        },
        ChatMessage {
            role: "user".into(),
            text: query.clone(),
            ..Default::default()
        },
    ];
    // 联网搜索走供应商自定义请求头（和正式对话同一份设置）。
    let custom_headers = match crate::ai::protocol::parse_custom_headers(&cfg.headers) {
        Ok(headers) => headers,
        Err(message) => return err("invalid_args", format!("自定义请求头格式错误：{message}")),
    };
    let client = ChatClient {
        format: Format::of_index(format),
        endpoint: &base,
        api_key: &key,
        model: &model,
        tools: &[] as &[Value],
        effort: None,
        max_output_tokens: Some(2048),
        hosted_web_search: true,
        headers: &custom_headers,
    };
    match client.generate(&messages) {
        Ok(reply) if reply.text.trim().is_empty() => {
            err("internal", "搜索接口没有返回内容：请检查搜索模型与接口地址")
        }
        Ok(reply) => ToolReply::Result(single_result(
            "web_search",
            json!({ "query": query, "text": reply.text }),
            EnvOpts::default(),
        )),
        Err(message) => err("internal", format!("联网搜索失败: {message}")),
    }
}

/* ===================== 读图 ===================== */

fn ext_of(path: &str) -> String {
    std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// 等比缩放到长边 ≤ MAX_EDGE，铺白底后编码成质量 80 的 JPEG
fn encode_jpeg(frame: image::DynamicImage) -> Result<(Vec<u8>, u32, u32), String> {
    let (src_w, src_h) = (frame.width(), frame.height());
    if src_w == 0 || src_h == 0 {
        return Err("图片尺寸为空，文件可能已损坏".to_string());
    }
    let max_edge = src_w.max(src_h);
    let frame = if max_edge > MAX_EDGE {
        let scale = MAX_EDGE as f64 / max_edge as f64;
        let w = ((src_w as f64 * scale).round() as u32).max(1);
        let h = ((src_h as f64 * scale).round() as u32).max(1);
        frame.resize_exact(w, h, image::imageops::FilterType::Lanczos3)
    } else {
        frame
    };
    let (width, height) = (frame.width(), frame.height());
    let rgba = frame.to_rgba8();
    // JPEG 没有透明通道：先铺白底，透明 PNG / 带 alpha 的动图不会变成黑底
    let mut rgb = image::RgbImage::from_pixel(width, height, image::Rgb([255, 255, 255]));
    for (x, y, pixel) in rgba.enumerate_pixels() {
        let alpha = pixel[3] as f32 / 255.0;
        let target = rgb.get_pixel_mut(x, y);
        for channel in 0..3 {
            target.0[channel] = (pixel[channel] as f32 * alpha + 255.0 * (1.0 - alpha)) as u8;
        }
    }
    let mut bytes = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY);
    image::ImageEncoder::write_image(
        encoder,
        rgb.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgb8,
    )
    .map_err(|e| format!("图片编码失败: {e}"))?;
    Ok((bytes, width, height))
}

fn tool_read_image(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let path = arg_str(args, "path").unwrap_or("").trim().to_string();
    if path.is_empty() {
        return err("invalid_args", "参数 path 不能为空");
    }
    let ext = ext_of(&path);
    if ext == "tgs" {
        return err(
            "invalid_args",
            "tgs 动画贴纸不支持：只支持静态图片（gif / webp 动图也只取首帧）",
        );
    }
    if READ_VIDEO_EXTS.contains(&ext.as_str()) {
        return err(
            "invalid_args",
            format!(
                "视频容器（.{ext}）暂不支持：原生版没有视频解码器，无法取首帧。请让用户自己看，或用 get_message 取图片类附件"
            ),
        );
    }
    if !READ_IMAGE_EXTS.contains(&ext.as_str()) {
        return err(
            "invalid_args",
            format!(
                "不支持的图片格式：{}（支持 jpg / jpeg / png / webp / gif / bmp）",
                if ext.is_empty() {
                    "未知扩展名"
                } else {
                    ext.as_str()
                }
            ),
        );
    }
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => return err("invalid_args", format!("读不到图片文件：{error}")),
    };
    let frame = match image::load_from_memory(&bytes) {
        Ok(frame) => frame,
        Err(error) => {
            return err(
                "invalid_args",
                format!("图片解码失败：文件可能损坏，或该图片格式不受支持（{error}）"),
            )
        }
    };
    let (width, height) = (frame.width(), frame.height());
    let (jpeg, out_w, out_h) = match encode_jpeg(frame) {
        Ok(v) => v,
        Err(message) => return err("internal", message),
    };
    let saved = match host.call(HostRequest::SaveImage { bytes: jpeg }) {
        Ok(value) => value.as_str().map(str::to_owned).unwrap_or_default(),
        Err(message) => return err("internal", format!("图片落盘失败：{message}")),
    };
    if saved.is_empty() {
        return err("internal", "图片落盘失败：宿主没有返回路径");
    }
    // 挂到这一轮的收集器上：引擎在下一轮请求前把它作为独立图片消息附上
    ctx.pending_images.push(saved.clone());
    // 原图尺寸一并给模型：它只看得到 720 长边内的画面
    ToolReply::Result(single_result(
        "read_image",
        json!({
            "source": path,
            "image": saved,
            "mime": "image/jpeg",
            "width": out_w,
            "height": out_h,
            "source_width": width,
            "source_height": height,
        }),
        EnvOpts::default(),
    ))
}

/* ===================== 会话标题 ===================== */

fn tool_set_conversation_title(
    cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let title = arg_str(args, "title").unwrap_or("").trim().to_string();
    if title.is_empty() {
        return err("invalid_args", "标题不能为空");
    }
    // 改的是这一轮所在的会话（ctx.conversation_id），不是界面选中项
    match host.call(HostRequest::SetConversationTitle {
        chat_id,
        conversation_id: cfg.conversation_id.clone(),
        title,
    }) {
        Ok(_) => ToolReply::Ok,
        Err(message) => err("internal", format!("设置会话标题失败：{message}")),
    }
}

/* ===================== 附件分类 ===================== */

fn local_file(path: &str) -> td::InputFile {
    td::InputFile::inputFileLocal {
        path: path.to_string(),
    }
}

fn plain_formatted(text: &str) -> td::FormattedText {
    td::FormattedText::formattedText {
        text: text.to_string(),
        entities: Vec::new(),
    }
}

struct MediaItem {
    path: String,
    name: String,
    /// photo | video | animation | audio | document
    kind: String,
    width: i32,
    height: i32,
    duration: i32,
    /// 探测失败降级成文档（回给模型一条 warning）
    probe_failed: bool,
}

fn file_name_of(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// 单个文件的分类与校验；返回 Err(原因) 表示拒绝（不整批失败）
fn classify_media(path: &str, is_premium: bool) -> Result<MediaItem, String> {
    let name = file_name_of(path);
    let size = match std::fs::metadata(path) {
        Ok(meta) => meta.len(),
        Err(_) => return Err(format!("{name}（读不到文件）")),
    };
    if size > BYTES_4GB {
        return Err(format!("{name}（超过 4GB）"));
    }
    if size > BYTES_2GB && !is_premium {
        return Err(format!("{name}（超过 2GB，需要 Premium）"));
    }
    let ext = ext_of(path);
    let mut item = MediaItem {
        path: path.to_string(),
        name: name.clone(),
        kind: "document".into(),
        width: 0,
        height: 0,
        duration: 0,
        probe_failed: false,
    };

    if AUDIO_EXTS.contains(&ext.as_str()) {
        item.kind = "audio".into();
        return Ok(item);
    }
    if !IMAGE_EXTS.contains(&ext.as_str()) && !VIDEO_EXTS.contains(&ext.as_str()) {
        return Ok(item); // 未知类型一律文档
    }
    if VIDEO_EXTS.contains(&ext.as_str()) {
        // 没有视频探测（无 ffmpeg 依赖）：降级为文档，并明确告知模型
        item.kind = "document".into();
        item.probe_failed = true;
        return Ok(item);
    }
    // 图片：解码头拿尺寸；过大不整图读入
    if size > IMAGE_MAX_BYTES {
        item.probe_failed = true;
        return Ok(item);
    }
    let dims = match image::image_dimensions(path) {
        Ok((w, h)) if w > 0 && h > 0 => (w, h),
        _ => {
            item.probe_failed = true;
            return Ok(item);
        }
    };
    item.width = dims.0 as i32;
    item.height = dims.1 as i32;
    if ext == "gif" {
        // GIF 不能进相册：单独发 animation
        item.kind = "animation".into();
        return Ok(item);
    }
    let ratio = dims.0.max(dims.1) as f64 / dims.0.min(dims.1).max(1) as f64;
    if ratio > RATIO_LIMIT || dims.0 + dims.1 > DIMENSION_SUM_LIMIT {
        item.kind = "document".into();
        return Ok(item);
    }
    item.kind = "photo".into();
    Ok(item)
}

/// 附件 → InputMessageContent（caption 由调用方按「相册最后一张」决定）
fn media_content(item: &MediaItem, caption: Option<&Value>) -> Value {
    let file = local_file(&item.path);
    let mut content = match item.kind.as_str() {
        "photo" => serde_json::to_value(td::InputMessageContent::inputMessagePhoto {
            photo: td::InputPhoto::inputPhoto {
                photo: file,
                thumbnail: None,
                video: None,
                added_sticker_file_ids: Vec::new(),
                width: item.width,
                height: item.height,
            },
            caption: None,
            show_caption_above_media: false,
            self_destruct_type: None,
            has_spoiler: false,
        }),
        "video" => serde_json::to_value(td::InputMessageContent::inputMessageVideo {
            video: td::InputVideo::inputVideo {
                video: file,
                thumbnail: None,
                cover: None,
                start_timestamp: 0,
                added_sticker_file_ids: Vec::new(),
                duration: item.duration,
                width: item.width,
                height: item.height,
                supports_streaming: true,
            },
            caption: None,
            show_caption_above_media: false,
            self_destruct_type: None,
            has_spoiler: false,
        }),
        "animation" => serde_json::to_value(td::InputMessageContent::inputMessageAnimation {
            animation: td::InputAnimation::inputAnimation {
                animation: file,
                thumbnail: None,
                added_sticker_file_ids: Vec::new(),
                duration: item.duration,
                width: item.width,
                height: item.height,
            },
            caption: None,
            show_caption_above_media: false,
            has_spoiler: false,
        }),
        "audio" => serde_json::to_value(td::InputMessageContent::inputMessageAudio {
            audio: td::InputAudio::inputAudio {
                audio: file,
                album_cover_thumbnail: None,
                duration: 0,
                title: String::new(),
                performer: String::new(),
            },
            caption: None,
        }),
        _ => serde_json::to_value(td::InputMessageContent::inputMessageDocument {
            document: td::InputDocument::inputDocument {
                document: file,
                thumbnail: None,
                disable_content_type_detection: false,
            },
            caption: None,
        }),
    }
    .unwrap_or_else(|_| json!({ "@type": "inputMessageText", "text": plain_formatted("") }));
    if let Some(caption) = caption {
        if let Some(map) = content.as_object_mut() {
            map.insert("caption".to_string(), caption.clone());
        }
    }
    content
}

fn input_message_text(formatted: Value) -> Value {
    json!({ "@type": "inputMessageText", "text": formatted })
}

/// 发送请求的公共部分：chat_id / topic_id（可选）/ reply_to（可选）
fn send_base(
    chat_id: i64,
    thread: Option<&ResolvedThread>,
    reply: Option<&Value>,
) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("@type".into(), Value::String("sendMessage".into()));
    map.insert("chat_id".into(), Value::from(chat_id));
    if let Some(thread) = thread {
        map.insert("topic_id".into(), topic_input(thread));
    }
    if let Some(reply) = reply {
        map.insert("reply_to".into(), reply.clone());
    }
    map
}

/* ===================== 发送文本 ===================== */

fn tool_send_message(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let text = arg_str(args, "text").unwrap_or("").to_string();
    let thread = resolve_thread(host, ctx, chat_id, arg_i64(args, "thread_id"));
    let (reply, reply_warning) = match reply_to_of(
        host,
        chat_id,
        arg_i64(args, "reply_to_message_id"),
        arg_str(args, "quote").unwrap_or(""),
    ) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let formatted = match formatted_text(host, &text) {
        Ok(v) => v,
        Err(reason) => return markdown_error(&reason),
    };
    let mut request = send_base(chat_id, thread.as_ref(), reply.as_ref());
    request.insert(
        "input_message_content".into(),
        input_message_text(formatted),
    );
    let sent = match call_td(host, Value::Object(request)) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let mut opts = EnvOpts::default();
    if let Some(warning) = reply_warning {
        opts.warnings.push(warning);
    }
    ToolReply::Result(single_result(
        "send_message",
        json!({
            "chat_id": int_field(&sent, "chat_id").unwrap_or(chat_id),
            "message_id": int_field(&sent, "id").unwrap_or(0),
            "date": int_field(&sent, "date").unwrap_or(0),
            "text": message_text(&sent),
        }),
        opts,
    ))
}

/* ===================== 发送媒体 ===================== */

fn tool_send_media(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let paths: Vec<String> = args
        .get("files")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    if paths.is_empty() {
        return err("invalid_args", "参数 files 不能为空");
    }
    let thread = resolve_thread(host, ctx, chat_id, arg_i64(args, "thread_id"));
    let (reply, reply_warning) = match reply_to_of(
        host,
        chat_id,
        arg_i64(args, "reply_to_message_id"),
        arg_str(args, "quote").unwrap_or(""),
    ) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let caption_text = arg_str(args, "caption").unwrap_or("");
    let caption = if caption_text.is_empty() {
        None
    } else {
        match formatted_text(host, caption_text) {
            Ok(v) => Some(v),
            Err(reason) => return markdown_error(&reason),
        }
    };

    // 2GB 以上的文件要 Premium；拿不到登录信息时按非 Premium 保守处理
    let is_premium = call_td(host, json!({ "@type": "getMe" }))
        .ok()
        .map(|me| bool_field(&me, "is_premium"))
        .unwrap_or(false);

    let mut items: Vec<MediaItem> = Vec::new();
    let mut rejected: Vec<String> = Vec::new();
    for path in &paths {
        match classify_media(path, is_premium) {
            Ok(item) => items.push(item),
            Err(reason) => rejected.push(reason),
        }
    }
    if items.is_empty() {
        return err(
            "invalid_args",
            format!("没有可发送的媒体：{}", rejected.join("；")),
        );
    }

    let mut warnings: Vec<String> = Vec::new();
    if let Some(warning) = reply_warning {
        warnings.push(warning);
    }
    if !rejected.is_empty() {
        warnings.push(format!("部分文件未发送：{}", rejected.join("；")));
    }
    if items.iter().any(|i| i.probe_failed) {
        warnings.push(
            "video_or_image_probe_failed:无法探测的图片 / 视频已按普通文件发送（未验证播放尺寸）"
                .to_string(),
        );
    }

    // 相册分组：图片/视频 → media、文档 → document、音频 → audio、动图单独发
    let mut order: Vec<(String, Vec<MediaItem>)> = Vec::new();
    let mut media: Vec<MediaItem> = Vec::new();
    let mut documents: Vec<MediaItem> = Vec::new();
    let mut audio: Vec<MediaItem> = Vec::new();
    let mut animations: Vec<MediaItem> = Vec::new();
    for item in items {
        match item.kind.as_str() {
            "photo" | "video" => media.push(item),
            "document" => documents.push(item),
            "audio" => audio.push(item),
            _ => animations.push(item),
        }
    }
    if !media.is_empty() {
        order.push(("media".into(), media));
    }
    if !documents.is_empty() {
        order.push(("document".into(), documents));
    }
    if !audio.is_empty() {
        order.push(("audio".into(), audio));
    }

    let mut sent_summary: Vec<Value> = Vec::new();
    let mut ok = true;
    for (_, group) in order {
        for chunk in group.chunks(ALBUM_MAX) {
            let contents: Vec<Value> = chunk
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let cap = if index + 1 == chunk.len() {
                        caption.as_ref()
                    } else {
                        None
                    };
                    media_content(item, cap)
                })
                .collect();
            if contents.len() == 1 {
                let mut request = send_base(chat_id, thread.as_ref(), reply.as_ref());
                request.insert("input_message_content".into(), contents[0].clone());
                if call_td(host, Value::Object(request)).is_err() {
                    ok = false;
                }
            } else {
                let mut request = send_base(chat_id, thread.as_ref(), reply.as_ref());
                request.insert("@type".into(), Value::String("sendMessageAlbum".into()));
                request.insert("input_message_contents".into(), Value::Array(contents));
                if call_td(host, Value::Object(request)).is_err() {
                    ok = false;
                }
            }
            for item in chunk {
                sent_summary.push(json!({ "name": item.name, "kind": item.kind }));
            }
        }
    }
    // GIF 动画单独发送（不能进相册）
    for item in animations {
        let mut request = send_base(chat_id, thread.as_ref(), reply.as_ref());
        request.insert(
            "input_message_content".into(),
            media_content(&item, caption.as_ref()),
        );
        if call_td(host, Value::Object(request)).is_err() {
            ok = false;
        }
        sent_summary.push(json!({ "name": item.name, "kind": item.kind }));
    }

    if !ok {
        return err("internal", "媒体发送失败（部分或全部），详见应用日志");
    }
    ToolReply::Result(single_result(
        "send_media",
        json!({ "chat_id": chat_id, "sent": sent_summary }),
        EnvOpts {
            warnings,
            ..Default::default()
        },
    ))
}

/* ===================== 编辑 / 删除 / 封禁 / 裸调 ===================== */

fn tool_edit_message(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let text = arg_str(args, "text").unwrap_or("").to_string();
    let formatted = match formatted_text(host, &text) {
        Ok(v) => v,
        Err(reason) => return markdown_error(&reason),
    };
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let message_id = match need_i64(args, "message_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let edited = match call_td(
        host,
        json!({
            "@type": "editMessageText",
            "chat_id": chat_id,
            "message_id": message_id,
            "input_message_content": input_message_text(formatted),
        }),
    ) {
        Ok(v) => v,
        Err(e) => return e,
    };
    ToolReply::Result(single_result(
        "edit_message",
        json!({
            "chat_id": int_field(&edited, "chat_id").unwrap_or(chat_id),
            "message_id": int_field(&edited, "id").unwrap_or(message_id),
            "edit_date": int_field(&edited, "edit_date").unwrap_or(0),
            "text": message_text(&edited),
        }),
        EnvOpts::default(),
    ))
}

fn tool_delete_message(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let message_id = match need_i64(args, "message_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let revoke = arg_bool(args, "revoke", true); // 默认对所有人撤回
    if let Err(e) = call_td(
        host,
        json!({
            "@type": "deleteMessages",
            "chat_id": chat_id,
            "message_ids": [message_id],
            "revoke": revoke,
        }),
    ) {
        return e;
    }
    ToolReply::Result(single_result(
        "delete_message",
        json!({ "chat_id": chat_id, "message_id": message_id, "revoke": revoke, "deleted": true }),
        EnvOpts::default(),
    ))
}

fn tool_ban_member(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let chat_id = match need_i64(args, "chat_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let member_id = match need_i64(args, "member_id") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let until = arg_i64(args, "until_date").unwrap_or(0);
    // 只封禁、不碰历史消息：banChatMember 的 revoke_messages 在超级群 / 频道会被
    // TDLib 强制为 true（等于顺手删光该成员的消息），所以直接改成员状态。
    if let Err(e) = call_td(
        host,
        json!({
            "@type": "setChatMemberStatus",
            "chat_id": chat_id,
            "member_id": { "@type": "messageSenderUser", "user_id": member_id },
            "status": { "@type": "chatMemberStatusBanned", "banned_until_date": until as i32 },
        }),
    ) {
        return e;
    }
    ToolReply::Result(single_result(
        "ban_member",
        json!({
            "chat_id": chat_id,
            "member_id": member_id,
            "banned_until_date": until,
            "banned": true,
            "messages_deleted": false,
        }),
        EnvOpts::default(),
    ))
}

/* ===================== TDLib 方法黑名单 ===================== */

/// 方法级黑名单：方法名 → 禁用原因（会原样回给模型）
fn forbidden_method_reason(method: &str) -> Option<&'static str> {
    let reason = match method {
        "logOut" => "退出登录要用户自己在设置里操作",
        "deleteAccount" => "注销账号不可逆，要用户自己去 Telegram 设置里操作",
        "terminateSession" => "结束其它会话要用户自己在设置里操作",
        "terminateAllOtherSessions" => "结束其它会话要用户自己在设置里操作",
        "setAccountTtl" => "账号自动销毁时间属账号安全，要用户自己来",
        "deleteSavedOrderInfo" => "删已保存的支付信息要用户自己操作",
        "close" => "关闭 TDLib 是应用生命周期的事，AI 不能碰",
        "destroy" => "销毁 TDLib 客户端是应用生命周期的事，AI 不能碰",
        "setTdlibParameters" => "TDLib 参数（API / 设备信息）属应用配置，AI 不能碰",
        "setDatabaseEncryptionKey" => "本地数据库加密密钥属应用配置，AI 不能碰",
        "leaveChat" => "退出群组 / 取消订阅要用户自己操作",
        "transferChatOwnership" => "转让群主 / 频道要用户自己操作",
        "deleteChat" => "删除聊天 / 解散频道要用户自己操作",
        "deleteCommunity" => "解散社群要用户自己操作",
        "deleteChatHistory" => "清空聊天记录要用户自己操作",
        "deleteDirectMessagesChatTopicHistory" => "清空话题历史要用户自己操作",
        "deleteChatMessagesByDate" => "按日期批量删消息要用户自己操作",
        "deleteChatMessagesBySender" => "按发送者批量删消息要用户自己操作",
        _ => return None,
    };
    Some(reason)
}

/// 前缀黑名单：登录 / 验证 / 账号找回整族禁掉，TDLib 新增同类方法也自动被拦
const FORBIDDEN_PREFIXES: &[(&str, &str)] = &[
    ("checkAuthentication", "登录 / 二次验证要用户自己来"),
    ("setAuthentication", "登录 / 二次验证要用户自己来"),
    ("sendAuthentication", "登录 / 二次验证要用户自己来"),
    ("resendAuthentication", "登录 / 二次验证要用户自己来"),
    ("reportAuthentication", "登录 / 二次验证要用户自己来"),
    ("requestAuthentication", "账号找回要用户自己来"),
    ("recoverAuthentication", "账号找回要用户自己来"),
    ("checkPhoneNumber", "手机号验证要用户自己来"),
    ("sendPhoneNumber", "手机号验证要用户自己来"),
    ("resendPhoneNumber", "手机号验证要用户自己来"),
    ("reportPhoneNumber", "手机号验证要用户自己来"),
    ("checkLoginEmailAddress", "登录邮箱验证要用户自己来"),
    ("setLoginEmailAddress", "登录邮箱验证要用户自己来"),
    ("resendLoginEmailAddress", "登录邮箱验证要用户自己来"),
    ("requestQrCodeAuthentication", "扫码登录要用户自己来"),
    ("confirmQrCodeAuthentication", "扫码登录要用户自己来"),
    ("registerUser", "注册账号要用户自己来"),
    ("deleteSavedCredentials", "删已保存的登录凭据要用户自己操作"),
];

/// 返回禁用原因（None = 允许）
fn denied_tdlib_method(method: &str, params: &Map<String, Value>) -> Option<String> {
    if let Some(reason) = forbidden_method_reason(method) {
        return Some(reason.to_string());
    }
    for (prefix, reason) in FORBIDDEN_PREFIXES {
        if method.starts_with(prefix) {
            return Some(reason.to_string());
        }
    }
    if method == "setChatMemberStatus" {
        let status = params.get("status").unwrap_or(&Value::Null);
        if type_of(status) == "chatMemberStatusLeft" {
            return Some("把成员设为已离开（退出群组 / 取消订阅）要用户自己操作".to_string());
        }
    }
    if method == "banChatMember"
        && params.get("revoke_messages").and_then(Value::as_bool) == Some(true)
    {
        return Some(
            "封禁时连带删除该成员的全部消息要用户自己操作；请改用 ban_member（只封禁、不删消息）"
                .to_string(),
        );
    }
    None
}

fn tool_call_tdlib_method(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    _ctx: &mut ToolCtx,
    args: &Map<String, Value>,
) -> ToolReply {
    let method = arg_str(args, "method").unwrap_or("").trim().to_string();
    if method.is_empty() {
        return err("invalid_args", "参数 method 不能为空");
    }
    let params = args
        .get("params")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(reason) = denied_tdlib_method(&method, &params) {
        return err(
            "invalid_args",
            format!("不允许调用 {method}：{reason}；这类操作需要用户自己在应用里完成"),
        );
    }
    let mut request = params;
    request.insert("@type".into(), Value::String(method.clone()));
    let result = match call_td(host, Value::Object(request)) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let mut opts = EnvOpts::default();
    opts.warnings
        .push("raw_result:未做裁剪，注意上下文体积".to_string());
    ToolReply::Result(single_result(
        "call_tdlib_method",
        json!({ "method": method, "result": result }),
        opts,
    ))
}

/* ===================== 审核前的语义校验 ===================== */

/// 读取技能 Markdown 全文；技能列表与启停状态由 App 在发起本轮时筛好传进来。
fn tool_load_skill(cfg: &TurnConfig, args: &Map<String, Value>) -> ToolReply {
    let name = arg_str(args, "name").unwrap_or("").trim();
    if name.is_empty() {
        return err("invalid_args", "参数 name 不能为空");
    }
    let Some(skill) = cfg
        .skills
        .iter()
        .find(|skill| skill.name.eq_ignore_ascii_case(name))
    else {
        return err(
            "not_found",
            format!("没有名为「{name}」的已启用技能（可用技能见系统提示）"),
        );
    };
    match crate::ai::skills::load_skill_body(std::path::Path::new(&skill.path)) {
        Ok(content) => ToolReply::Result(json!({
            "name": skill.name,
            "content": content,
        })),
        Err(message) => err("internal", message),
    }
}

/// 语义层校验：返回逐条可读问题（空 = 通过）。engine 在审核之前调用。
/// 目前覆盖三件：thread_id 是否合法、MarkdownV2 文本能否被 TDLib 解析、quote 片段是否存在。
pub fn precheck(
    _cfg: &TurnConfig,
    host: &mut dyn AiHost,
    ctx: &ToolCtx,
    name: &str,
    args: &Map<String, Value>,
) -> Vec<String> {
    let mut issues: Vec<String> = Vec::new();
    match name {
        "send_message" | "send_media" => {
            issues.extend(thread_precheck(host, ctx, args));
            let text = if name == "send_message" {
                arg_str(args, "text").unwrap_or("").to_string()
            } else {
                arg_str(args, "caption").unwrap_or("").to_string()
            };
            let label = if name == "send_message" {
                "text"
            } else {
                "caption"
            };
            if !text.is_empty() {
                if let Err(reason) = formatted_text(host, &text) {
                    issues.push(format!("{label}：{reason}"));
                }
            }
            issues.extend(quote_precheck(host, args));
        }
        "edit_message" => {
            let text = arg_str(args, "text").unwrap_or("").to_string();
            if !text.is_empty() {
                if let Err(reason) = formatted_text(host, &text) {
                    issues.push(format!("text：{reason}"));
                }
            }
        }
        _ => {}
    }
    issues
}

/// thread_id 预校验：普通会话上模型硬传 thread_id → 让它去掉参数重试
fn thread_precheck(host: &mut dyn AiHost, ctx: &ToolCtx, args: &Map<String, Value>) -> Vec<String> {
    let Some(explicit) = arg_i64(args, "thread_id") else {
        return Vec::new();
    };
    let Some(chat_id) = arg_i64(args, "chat_id") else {
        return Vec::new(); // chat_id 本身不合法由实现体报
    };
    if resolve_thread(host, ctx, chat_id, Some(explicit)).is_some() {
        return Vec::new();
    }
    vec![
        "thread_id 不适用于本次调用：只有处于论坛话题、频道私信、评论线程时才需要 thread_id，当前上下文不满足 —— 去掉 thread_id 后重试（不要改其他参数）。"
            .to_string(),
    ]
}

/// quote 预校验：片段必须真的在原消息里（否则实现体会退化成整条回复，白批一次审核）
fn quote_precheck(host: &mut dyn AiHost, args: &Map<String, Value>) -> Vec<String> {
    let quote = arg_str(args, "quote").unwrap_or("");
    if quote.is_empty() {
        return Vec::new();
    }
    let Some(message_id) = arg_i64(args, "reply_to_message_id").filter(|id| *id > 0) else {
        return Vec::new();
    };
    let Some(chat_id) = arg_i64(args, "chat_id") else {
        return Vec::new();
    };
    let Ok(target) = call_td(
        host,
        json!({ "@type": "getMessage", "chat_id": chat_id, "message_id": message_id }),
    ) else {
        return Vec::new(); // 取不到原消息不算语义错误，交给实现体按整条回复
    };
    if quote_position(&message_text(&target), quote).is_some() {
        return Vec::new();
    }
    vec![format!(
        "quote：引用的片段不在消息 {message_id} 的正文里 —— 去掉 quote 后重试，或改成原消息里连续的一段原文"
    )]
}

/* ===================== 统一入口 ===================== */

pub fn execute(
    cfg: &TurnConfig,
    host: &mut dyn AiHost,
    ctx: &mut ToolCtx,
    name: &str,
    args: &serde_json::Map<String, Value>,
) -> ToolReply {
    match name {
        "get_recent_messages" => tool_get_recent_messages(cfg, host, ctx, args),
        "get_visible_messages" => tool_get_visible_messages(cfg, host, ctx, args),
        "get_link_previews" => tool_get_link_previews(cfg, host, ctx, args),
        "get_chat_by_username" => tool_get_chat_by_username(cfg, host, ctx, args),
        "get_message" => tool_get_message(cfg, host, ctx, args),
        "get_reply_chain" => tool_get_reply_chain(cfg, host, ctx, args),
        "search_messages" => tool_search_messages(cfg, host, ctx, args),
        "get_chat_info" => tool_get_chat_info(cfg, host, ctx, args),
        "get_group_info" => tool_get_group_info(cfg, host, ctx, args),
        "get_user_info" => tool_get_user_info(cfg, host, ctx, args),
        "get_me" => tool_get_me(cfg, host, ctx, args),
        "get_members" => tool_get_members(cfg, host, ctx, args),
        "get_member_rights" => tool_get_member_rights(cfg, host, ctx, args),
        "web_search" => tool_web_search(cfg, host, ctx, args),
        "read_image" => tool_read_image(cfg, host, ctx, args),
        "load_skill" => tool_load_skill(cfg, args),
        "set_conversation_title" => tool_set_conversation_title(cfg, host, ctx, args),
        "send_message" => tool_send_message(cfg, host, ctx, args),
        "send_media" => tool_send_media(cfg, host, ctx, args),
        "edit_message" => tool_edit_message(cfg, host, ctx, args),
        "delete_message" => tool_delete_message(cfg, host, ctx, args),
        "ban_member" => tool_ban_member(cfg, host, ctx, args),
        "call_tdlib_method" => tool_call_tdlib_method(cfg, host, ctx, args),
        other => err("unknown_tool", format!("未知工具：{other}")),
    }
}

/* ===================== 测试 ===================== */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::engine::ThreadRef;

    /// 按 @type 返回固定回包的宿主（不需要真实 TDLib）
    struct MockHost {
        responses: HashMap<String, Value>,
        failing: Vec<String>,
        calls: Vec<Value>,
        images: Vec<Vec<u8>>,
        saved_path: String,
    }

    impl MockHost {
        fn new() -> Self {
            Self {
                responses: HashMap::new(),
                failing: Vec::new(),
                calls: Vec::new(),
                images: Vec::new(),
                saved_path: "/mock/ai_images/img.jpg".to_string(),
            }
        }

        fn with(mut self, kind: &str, value: Value) -> Self {
            self.responses.insert(kind.to_string(), value);
            self
        }

        fn fail(mut self, kind: &str) -> Self {
            self.failing.push(kind.to_string());
            self
        }

        fn called(&self, kind: &str) -> bool {
            self.calls.iter().any(|c| type_of(c) == kind)
        }

        fn last_call(&self, kind: &str) -> Option<&Value> {
            self.calls.iter().rev().find(|c| type_of(c) == kind)
        }
    }

    impl AiHost for MockHost {
        fn call(&mut self, request: HostRequest) -> Result<Value, String> {
            match request {
                HostRequest::Tdlib { request, .. } => {
                    let kind = type_of(&request).to_string();
                    self.calls.push(request);
                    if self.failing.iter().any(|f| f == &kind) {
                        return Err("mock 失败（code 400）".to_string());
                    }
                    self.responses
                        .get(&kind)
                        .cloned()
                        .ok_or_else(|| format!("mock: 未配置 {kind} 的回包"))
                }
                HostRequest::Snapshot { kind, arg } => Ok(match kind {
                    SnapshotKind::UserName => json!(format!("用户{arg}")),
                    SnapshotKind::ChatTitle => json!("测试群"),
                    SnapshotKind::ChatMeta => json!({
                        "chat_id": arg,
                        "title": "测试群",
                        "kind": "group",
                        "is_forum": false,
                        "supergroup_id": 900i64,
                        "basic_group_id": Value::Null,
                        "user_id": Value::Null,
                        "unread_count": 0,
                        "has_protected_content": false,
                    }),
                    SnapshotKind::UserMeta => json!({
                        "user_id": arg,
                        "name": "用户",
                        "username": "u",
                        "is_bot": false,
                        "is_deleted": false,
                        "is_support": false,
                        "is_premium": false,
                    }),
                    SnapshotKind::VisibleMessages => json!([11, 12, 13]),
                    SnapshotKind::LoadedMessages => json!([]),
                    SnapshotKind::LoadedMessage => Value::Null,
                    SnapshotKind::SelfUser => {
                        json!({ "user_id": 42, "name": "我", "username": "me" })
                    }
                    SnapshotKind::AllChats => json!([]),
                    SnapshotKind::IsMock => json!(true),
                }),
                HostRequest::SaveImage { bytes } => {
                    self.images.push(bytes);
                    Ok(json!(self.saved_path))
                }
                HostRequest::SetConversationTitle { .. } => Ok(json!({ "id": "conv-1" })),
                HostRequest::DataDir => Ok(json!("/mock/data")),
                _ => Ok(Value::Null),
            }
        }

        fn approval(&mut self, _title: &str, _reason: &str, _risk: &str) -> Result<bool, String> {
            Ok(true)
        }
    }

    fn args(json: Value) -> Map<String, Value> {
        json.as_object().cloned().unwrap_or_default()
    }

    fn ctx() -> ToolCtx {
        ToolCtx {
            chat_id: 5,
            conversation_id: "conv-1".into(),
            thread: None,
            pending_images: Vec::new(),
        }
    }

    fn text_message(id: i64, text: &str) -> Value {
        json!({
            "@type": "message",
            "id": id,
            "chat_id": 5,
            "date": 1_700_000_000,
            "sender_id": { "@type": "messageSenderUser", "user_id": 42 },
            "is_outgoing": true,
            "content": { "@type": "messageText", "text": { "@type": "formattedText", "text": text, "entities": [] } },
        })
    }

    #[test]
    fn list_result_clamps_and_reports_truncated() {
        let (limit, warn) = tools::clamp_limit("get_recent_messages", Some(999));
        assert_eq!(limit, 200);
        assert_eq!(warn, vec!["limit_clamped".to_string()]);
        let items: Vec<Value> = (0..3).map(Value::from).collect();
        let value = list_result("get_recent_messages", Some(2), items, EnvOpts::default());
        assert_eq!(value["limit"], 2);
        assert_eq!(value["returned"], 2);
        assert_eq!(value["truncated"], true);
        assert_eq!(value["data"].as_array().unwrap().len(), 2);
        assert!(value.get("next_cursor").is_none());

        let value = list_result(
            "get_visible_messages",
            None,
            vec![Value::from(7)],
            EnvOpts::default(),
        );
        assert_eq!(value["limit"], 30);
        assert_eq!(value["truncated"], false);
        assert_eq!(value["data"][0], 7);
    }

    #[test]
    fn brief_marks_outgoing_and_gates_thread_id() {
        let mut host = MockHost::new();
        let plain = {
            let mut cache = NameCache::default();
            let c = ctx();
            to_brief(
                &mut host,
                &mut cache,
                &c,
                5,
                &text_message(9, "你好"),
                false,
            )
        };
        assert_eq!(plain["sender"], "用户42");
        assert_eq!(plain["sender_id"], "user:42");
        assert_eq!(plain["outgoing"], true);
        assert!(plain.get("thread_id").is_none());

        // 线程页 + 属于该会话 → 输出 thread_id
        let mut threaded = ctx();
        threaded.thread = Some(ThreadRef {
            id: 77,
            chat_id: 5,
            kind: "comment".into(),
        });
        let mut message = text_message(10, "在话题里");
        message["topic_id"] = json!({ "@type": "messageTopicThread", "message_thread_id": 77 });
        let mut cache = NameCache::default();
        let brief = to_brief(&mut host, &mut cache, &threaded, 5, &message, false);
        assert_eq!(brief["thread_id"], 77);

        // 线程页但操作的是别的会话 → 不输出
        let mut other = message.clone();
        other["chat_id"] = json!(5);
        let mut cache = NameCache::default();
        let brief = to_brief(&mut host, &mut cache, &threaded, 6, &other, false);
        assert!(brief.get("thread_id").is_none());
    }

    #[test]
    fn send_message_parses_markdown_and_sends() {
        let mut host = MockHost::new()
            .with(
                "parseTextEntities",
                json!({ "@type": "formattedText", "text": "你好", "entities": [] }),
            )
            .with("sendMessage", text_message(1001, "你好"));
        let c = ctx();
        let mut c = c;
        let a = args(json!({ "chat_id": 5, "text": "*你好*", "reason": "测试" }));
        let reply = execute(
            &TurnConfig::default(),
            &mut host,
            &mut c,
            "send_message",
            &a,
        );
        match reply {
            ToolReply::Result(value) => {
                assert_eq!(value["tool"], "send_message");
                assert_eq!(value["data"]["message_id"], 1001);
            }
            other => panic!("期望 Result，实际 {other:?}"),
        }
        assert_eq!(host.last_call("sendMessage").unwrap()["chat_id"], 5);
    }

    #[test]
    fn send_message_rejects_bad_markdown_without_sending() {
        let mut host = MockHost::new().with(
            "parseTextEntities",
            json!({ "@type": "formattedText", "text": "", "entities": [] }),
        );
        let mut c = ctx();
        let a = args(json!({ "chat_id": 5, "text": "**坏标记", "reason": "测试" }));
        match execute(
            &TurnConfig::default(),
            &mut host,
            &mut c,
            "send_message",
            &a,
        ) {
            ToolReply::Error { code, message, .. } => {
                assert_eq!(code, "invalid_args");
                assert!(message.contains("MarkdownV2"), "{message}");
            }
            other => panic!("期望 Error，实际 {other:?}"),
        }
        assert!(!host.called("sendMessage"), "解析失败时不该发消息");
    }

    #[test]
    fn quote_not_found_degrades_to_full_reply_with_warning() {
        let mut host = MockHost::new()
            .with(
                "parseTextEntities",
                json!({ "@type": "formattedText", "text": "收到", "entities": [] }),
            )
            .with("getMessage", text_message(88, "原文是别的句子"))
            .with("sendMessage", text_message(1002, "收到"));
        let mut c = ctx();
        let a = args(
            json!({ "chat_id": 5, "text": "收到", "reply_to_message_id": 88, "quote": "找不到的片段", "reason": "r" }),
        );
        let reply = execute(
            &TurnConfig::default(),
            &mut host,
            &mut c,
            "send_message",
            &a,
        );
        let ToolReply::Result(value) = reply else {
            panic!("期望 Result")
        };
        let warnings = value["warnings"].as_array().expect("应有 warning");
        assert_eq!(
            warnings[0],
            "quote_not_found:引用的片段不在原消息里，已按整条回复发送"
        );
        let sent = host.last_call("sendMessage").unwrap();
        assert!(sent["reply_to"]["quote"].is_null() || sent["reply_to"].get("quote").is_none());
    }

    #[test]
    fn ban_member_sets_member_status_instead_of_ban_chat_member() {
        let mut host = MockHost::new().with("setChatMemberStatus", json!({ "@type": "ok" }));
        let mut c = ctx();
        let a = args(
            json!({ "chat_id": 5, "member_id": 42, "until_date": 1_767_225_600i64, "reason": "r" }),
        );
        let reply = execute(&TurnConfig::default(), &mut host, &mut c, "ban_member", &a);
        assert!(matches!(reply, ToolReply::Result(_)));
        let request = host.last_call("setChatMemberStatus").unwrap();
        assert_eq!(request["status"]["@type"], "chatMemberStatusBanned");
        assert_eq!(request["status"]["banned_until_date"], 1_767_225_600i64);
        assert_eq!(request["member_id"]["user_id"], 42);
        assert!(!host.called("banChatMember"));
    }

    #[test]
    fn call_tdlib_method_blocks_forbidden_family() {
        let mut host = MockHost::new();
        let mut c = ctx();
        let a = args(
            json!({ "method": "deleteChatHistory", "params": { "chat_id": 5 }, "reason": "r" }),
        );
        match execute(
            &TurnConfig::default(),
            &mut host,
            &mut c,
            "call_tdlib_method",
            &a,
        ) {
            ToolReply::Error { code, message, .. } => {
                assert_eq!(code, "invalid_args");
                assert!(message.contains("清空聊天记录要用户自己操作"), "{message}");
            }
            other => panic!("期望 Error，实际 {other:?}"),
        }
        assert!(host.calls.is_empty(), "被拦下的方法不该发出请求");
    }

    #[test]
    fn read_image_rejects_unsupported_containers() {
        let mut host = MockHost::new();
        let mut c = ctx();
        let a = args(json!({ "path": "/tmp/clip.mp4" }));
        match execute(&TurnConfig::default(), &mut host, &mut c, "read_image", &a) {
            ToolReply::Error { code, message, .. } => {
                assert_eq!(code, "invalid_args");
                assert!(message.contains("视频容器"), "{message}");
            }
            other => panic!("期望 Error，实际 {other:?}"),
        }
        let a = args(json!({ "path": "/tmp/sticker.tgs" }));
        match execute(&TurnConfig::default(), &mut host, &mut c, "read_image", &a) {
            ToolReply::Error { code, .. } => assert_eq!(code, "invalid_args"),
            other => panic!("期望 Error，实际 {other:?}"),
        }
    }

    #[test]
    fn read_image_downscales_and_pushes_pending_image() {
        let path = std::env::temp_dir().join(format!("ai_tools_test_{}.png", std::process::id()));
        let image = image::RgbaImage::from_pixel(1000, 500, image::Rgba([200, 40, 40, 255]));
        image.save(&path).expect("写测试图片");
        let mut host = MockHost::new();
        let mut c = ctx();
        let a = args(json!({ "path": path.to_string_lossy() }));
        let reply = execute(&TurnConfig::default(), &mut host, &mut c, "read_image", &a);
        let ToolReply::Result(value) = reply else {
            panic!("期望 Result，实际 {reply:?}")
        };
        assert_eq!(value["data"]["width"], 720);
        assert_eq!(value["data"]["height"], 360);
        assert_eq!(value["data"]["source_width"], 1000);
        assert_eq!(value["data"]["mime"], "image/jpeg");
        assert_eq!(value["data"]["image"], "/mock/ai_images/img.jpg");
        assert_eq!(c.pending_images.len(), 1);
        assert!(!host.images.is_empty(), "应把 JPEG 交给宿主落盘");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn get_visible_messages_and_recent_history_use_host() {
        let mut host = MockHost::new().with(
            "getChatHistory",
            json!({
                "@type": "messages",
                "messages": [
                    text_message(31, "三"),
                    text_message(30, "二"),
                    text_message(29, "一"),
                ]
            }),
        );
        let mut c = ctx();
        let a = args(json!({ "chat_id": 5 }));
        let reply = execute(
            &TurnConfig::default(),
            &mut host,
            &mut c,
            "get_recent_messages",
            &a,
        );
        let ToolReply::Result(value) = reply else {
            panic!("期望 Result")
        };
        assert_eq!(value["tool"], "get_recent_messages");
        assert_eq!(value["returned"], 3);
        assert_eq!(value["next_cursor"], 29);
        assert_eq!(value["data"][0]["message_id"], 31);

        let reply = execute(
            &TurnConfig::default(),
            &mut host,
            &mut c,
            "get_visible_messages",
            &args(json!({})),
        );
        let ToolReply::Result(value) = reply else {
            panic!("期望 Result")
        };
        assert_eq!(value["returned"], 3);
        assert_eq!(value["data"][2], 13);
    }

    #[test]
    fn precheck_flags_illegal_thread_markdown_and_quote() {
        let mut host = MockHost::new()
            .with(
                "parseTextEntities",
                json!({ "@type": "formattedText", "text": "", "entities": [] }),
            )
            .with("getMessage", text_message(88, "原文"));
        let c = ctx();
        let a = args(
            json!({ "chat_id": 5, "text": "**x", "thread_id": 5, "reply_to_message_id": 88, "quote": "不存在" }),
        );
        let issues = precheck(&TurnConfig::default(), &mut host, &c, "send_message", &a);
        assert_eq!(issues.len(), 3, "{issues:?}");
        assert!(
            issues[0].contains("thread_id 不适用于本次调用"),
            "{:?}",
            issues
        );
        assert!(issues[1].starts_with("text："), "{:?}", issues);
        assert!(issues[2].starts_with("quote："), "{:?}", issues);

        // 合法参数：无 issue
        let mut host = MockHost::new()
            .with(
                "parseTextEntities",
                json!({ "@type": "formattedText", "text": "ok", "entities": [] }),
            )
            .with("getMessage", text_message(88, "前文 引用的片段 后文"));
        let a = args(
            json!({ "chat_id": 5, "text": "ok", "reply_to_message_id": 88, "quote": "引用的片段" }),
        );
        assert!(precheck(&TurnConfig::default(), &mut host, &c, "send_message", &a).is_empty());
    }

    #[test]
    fn get_message_propagates_tdlib_error() {
        let mut host = MockHost::new().fail("getMessage");
        let mut c = ctx();
        let a = args(json!({ "chat_id": 5, "message_id": 88 }));
        match execute(&TurnConfig::default(), &mut host, &mut c, "get_message", &a) {
            ToolReply::Error { code, message, .. } => {
                assert_eq!(code, "internal");
                assert!(message.contains("mock 失败"), "{message}");
            }
            other => panic!("期望 Error，实际 {other:?}"),
        }
    }

    #[test]
    fn set_conversation_title_returns_bare_ok() {
        let mut host = MockHost::new();
        let mut c = ctx();
        let a = args(json!({ "chat_id": 5, "title": "新标题" }));
        assert!(matches!(
            execute(
                &TurnConfig::default(),
                &mut host,
                &mut c,
                "set_conversation_title",
                &a
            ),
            ToolReply::Ok
        ));
    }

    #[test]
    fn load_skill_reads_enabled_skill_markdown() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-tmp")
            .join(format!(
                "tdeeeg_load_skill_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("mkdir");
        let path = root.join("SKILL.md");
        std::fs::write(
            &path,
            "---\nname: ship\ndescription: Release checklist\n---\n# Steps\nRun tests.\n",
        )
        .expect("write");
        let mut cfg = TurnConfig::default();
        cfg.skills.push(crate::ai::skills::SkillConfig {
            name: "ship".to_string(),
            description: "Release checklist".to_string(),
            path: path.to_string_lossy().into_owned(),
        });
        let mut host = MockHost::new();
        let mut c = ctx();
        let reply = execute(
            &cfg,
            &mut host,
            &mut c,
            "load_skill",
            &args(json!({ "name": "ship" })),
        );
        match reply {
            ToolReply::Result(value) => {
                assert_eq!(value["name"], "ship");
                let content = value["content"].as_str().unwrap_or("");
                assert!(content.contains("# Steps"), "{content}");
                assert!(content.contains("Run tests."), "{content}");
                assert!(!content.contains("description:"), "{content}");
            }
            other => panic!("期望 Result，实际 {other:?}"),
        }
        let missing = execute(
            &cfg,
            &mut host,
            &mut c,
            "load_skill",
            &args(json!({ "name": "nope" })),
        );
        match missing {
            ToolReply::Error { code, .. } => assert_eq!(code, "not_found"),
            other => panic!("期望 Error，实际 {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
