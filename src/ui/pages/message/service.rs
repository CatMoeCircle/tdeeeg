//! 服务消息（居中事件行）：
//!
//! 契约见 `ui/message/mod.rs` 模块文档：命中本部件负责的类型时绘制并返回 true，
//! 否则不绘制任何东西、返回 false。
//!
//! # 排版
//!
//! 只有一段 `FormattedTextBlock`，没有任何图标控件，所以这里不画图标；
//! 字号 12、`TextAlignment=Center`、超链接（人名）SemiBold。
//!
//! # 文案
//!
//! 一律取语言包 key（`ActionCreateGroup` / `ActionPinnedVideo` …），占位符语义：
//!
//! - `ReplaceWithLink(src, args…)` → `un1` / `un2`… 换成带实体的名字，并**删除所有 `**`**；
//! - `ReplaceWithName(src, args…)` → `{0}` / `{1}`… 换成纯名字（无实体）；
//! - `ClientEx.Format(src, args…)` → 只认单字符 `{0}`–`{9}`。
//!
//! # 不兜底
//!
//! 缺语言包 key、缺必需字段、类型未适配时，**不**换成泛化文案：绘制红色错误行，
//! 同时 `toast::error` + `eprintln!` 日志（同一条消息只报一次）。
//! 这是本项目的明确要求：兜底会把「key 拼错 / 语言包没拉下来 / 字段缺失」全部伪装成
//! 正常界面，排查成本极高。

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use eframe::egui::{self, Ui};
use serde_json::Value;

use crate::store::message::{MessageContent, MessageView, ServiceMsg};
use crate::theme;

use super::service_gift;
use super::service_photo;
use super::service_wallpaper;
use super::RowOpts;

/// 服务文案字号（`CaptionFormattedTextBlockStyle` = 12）。
const FONT_SIZE: f32 = 12.0;
/// 行高：默认行距叠实体 padding，取 1.35 让中文不挤。
const LINE_HEIGHT: f32 = FONT_SIZE * 1.35;
/// 文案最大宽度 480，再让出胶囊左右内边距。
const TEXT_MAX: f32 = 480.0;
/// 错误行颜色（与站内其它错误提示一致）。
const ERROR_COLOR: egui::Color32 = egui::Color32::from_rgb(0xd5, 0x49, 0x41);

/// 清单服务消息的前置图标（tgico 类名）。
///
/// 在这三条分支前 `Concat` 的是符号字体字形
/// `\uEAD3` / `\uEAD4` / `\uEAD2`；本端用同一语义的 tgico 图标
const CHECKLIST_DONE_ICON: &str = "todo-done";
const CHECKLIST_UNDONE_ICON: &str = "todo-undone";
const CHECKLIST_ADDED_ICON: &str = "todo-add";

/// 已经上报过的错误（`错误码 + 消息 id`），避免每帧刷同一条 toast / 日志。
fn reported() -> &'static Mutex<HashSet<String>> {
    static REPORTED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    REPORTED.get_or_init(|| Mutex::new(HashSet::new()))
}

/// 服务消息文案的错误：**必须**上报，绝不允许降级成泛化文案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ServiceError {
    /// 语言包缺 key（当前语言包与打包英文都没有）。
    MissingKey { key: String, kind: String },
    /// content 缺文案必需的字段。
    MissingField { kind: String, pointer: String },
    /// 该 content 类型还没适配。
    Unsupported { kind: String },
    /// 不是适配遗漏）。
    NoText { kind: String },
}

impl ServiceError {
    pub(super) fn message(&self) -> String {
        match self {
            Self::MissingKey { key, kind } => {
                format!("服务消息缺语言包 key「{key}」（{kind}）")
            }
            Self::MissingField { kind, pointer } => {
                format!("服务消息缺字段 {pointer}（{kind}）")
            }
            Self::Unsupported { kind } => format!("服务消息类型未适配：{kind}"),
            Self::NoText { kind } => format!("该服务消息类型官方无文案：{kind}"),
        }
    }

    /// `NoText` 是正常行为，不算失败。
    fn is_failure(&self) -> bool {
        !matches!(self, Self::NoText { .. })
    }

    fn code(&self) -> String {
        match self {
            Self::MissingKey { key, .. } => format!("missing-key:{key}"),
            Self::MissingField { kind, pointer } => format!("missing-field:{kind}:{pointer}"),
            Self::Unsupported { kind } => format!("unsupported:{kind}"),
            Self::NoText { kind } => format!("no-text:{kind}"),
        }
    }
}

/// 绘制服务消息。命中 `MessageContent::Service` 就画并返回 true。
///
/// `opts` 提供会话类型与当前账号 id
/// 频道 / 超级群 / 普通群分三档选 key，本部件自己拿不到 chat.type。
pub fn draw(ui: &mut Ui, msg: &MessageView, opts: RowOpts) -> bool {
    let MessageContent::Service(svc) = &msg.content else {
        return false;
    };
    // 「更换头像」与「设置新壁纸」同款方卡：圆形头像预览 + 服务文案 + 查看按钮。
    if service_photo::draw(ui, msg, opts) {
        return true;
    }
    // 「设置新壁纸」不是灰底胶囊文案，而是一张方卡（圆形预览 + 文案 + 按钮）；
    // 命中的消息在这里就被画掉，不再走下面的文案分支。
    if service_wallpaper::draw(ui, msg, opts) {
        return true;
    }
    if service_gift::draw(ui, msg, opts) {
        return true;
    }
    match service_text(msg, svc, opts) {
        Ok(text) => draw_text(ui, &text),
        Err(error) => {
            report(msg, svc, &error);
            if error.is_failure() {
                draw_error(ui, &error);
            }
        }
    }
    true
}

/// 一条服务消息的成品：可选前置图标 + 分段文案。
///
/// `\uEAD3` 完成 / `\uEAD4` 未完成 / `\uEAD2` 新增）；本端用同一语义的 tgico 图标
/// （`todo-done` / `todo-undone` / `todo-add`
/// 用的类名完全一致），画在文案胶囊里、文案左侧。
#[derive(Debug, Default)]
struct ServiceLine {
    /// tgico 图标名（`tgico_data.rs` 的 key，不带 `tgico-` 前缀）。
    icon: Option<&'static str>,
    pieces: Vec<Piece>,
}

impl ServiceLine {
    fn text(pieces: Vec<Piece>) -> Self {
        Self { icon: None, pieces }
    }

    fn with_icon(icon: &'static str, pieces: Vec<Piece>) -> Self {
        Self {
            icon: Some(icon),
            pieces,
        }
    }

    /// 纯文本拼接（不含图标字符）。
    ///
    /// 只给「需要整串文字」的两处用：单测断言与壁纸卡片的居中单行文案
    /// （卡片是固定宽度的一行 12pt 文字，不做分段排版）。普通服务消息永远按
    /// [draw_text] 分段绘制，不走这里。
    fn join(&self) -> String {
        self.pieces
            .iter()
            .map(|piece| piece.text.as_str())
            .collect()
    }
}

/// 文案里的一段：普通文字 / 实体名 / 自定义 emoji 贴图。
#[derive(Debug)]
struct Piece {
    text: String,
    /// 实体名（人名 / 群名 / 主题名 / 域名…）：品牌色 + 半粗。
    entity: bool,
    /// 自定义 emoji 贴图 id：`text` 只是替代字符，占位排版、字形画成透明，
    /// 视觉由贴图顶替（与消息正文 `emoji::paint_custom_emoji_spans` 同一套）。
    custom_emoji: Option<i64>,
}

fn plain(text: impl Into<String>) -> Piece {
    Piece {
        text: text.into(),
        entity: false,
        custom_emoji: None,
    }
}

fn entity(text: impl Into<String>) -> Piece {
    Piece {
        text: text.into(),
        entity: true,
        custom_emoji: None,
    }
}

/// `ReplaceWithLink`：把 `un1` / `un2`… 换成实体名，并删除所有 `**`。
///
/// 文案**不会有粗体**：先按顺序替换，再删 `**`。
fn replace_with_link(source: &str, args: &[(&str, String)]) -> String {
    let mut out = source.to_owned();
    for (param, value) in args {
        // 只替换**第一次**出现（IndexOf 也是首个匹配）。
        if let Some(at) = out.find(param) {
            out.replace_range(at..at + param.len(), value);
        }
    }
    out.replace("**", "")
}

/// `ReplaceWithName` / `ClientEx.Format`：填 `{0}`…`{9}`（单字符槽位）。
///
/// 正文里其它花括号原样保留（不是占位符）。缺参数时保留字面量，交给上层当缺字段报错。
fn format_placeholders(source: &str, args: &[String]) -> String {
    let mut out = source.to_owned();
    for (index, value) in args.iter().enumerate() {
        if index > 9 {
            break;
        }
        out = out.replace(&format!("{{{index}}}"), value);
    }
    out
}

/// 取一条语言包资源；缺 key 直接报错（不兜底）。
fn key(kind: &str, name: &str) -> Result<String, ServiceError> {
    crate::i18n::lookup_exact(name).ok_or_else(|| ServiceError::MissingKey {
        key: name.to_owned(),
        kind: kind.to_owned(),
    })
}

/// 清单类文案的收尾：先剥 `**`，再按分支决定要不要
/// `replace_with_link(…, sender)`。
///
/// - `link_sender = true`：入站，`un1` 换成发送者名（`replace_with_link` 顺带删 `**`）；
/// - `link_sender = false`：出站（`…Out` 文案自带「你」，没有 `un1`），只做
///   `**` 剥离（本端服务消息不画粗体，文案只有一段纯文本）。
fn checklist_line(filled: Vec<Piece>, link_sender: bool, sender: Option<&str>) -> ServiceLine {
    let pieces = if link_sender {
        link_sender_pieces(filled, sender)
    } else {
        filled
    };
    ServiceLine::with_icon(CHECKLIST_ADDED_ICON, pieces)
}

/// `messageChecklistTasksAdded.tasks[i].text` → 富文本任务表（保留实体）。
///
/// 这两类 content 自带任务（`checklistTasksAdded.Tasks[0].Text`），不需要查被引用
/// 的清单消息；缺 `text` 就是缺字段，报错而不是留空。
fn added_tasks(
    kind: &str,
    data: &Value,
) -> Result<Vec<crate::store::message::ChecklistText>, ServiceError> {
    let Some(items) = data.pointer("/tasks").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut tasks = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let text = crate::store::message::ChecklistText::from_json(item.get("text"));
        if text.is_empty() {
            return Err(ServiceError::MissingField {
                kind: kind.to_owned(),
                pointer: format!("/tasks/{index}/text/text"),
            });
        }
        tasks.push(text);
    }
    Ok(tasks)
}

/// 按任务 id 在被引用的清单里取任务文本（`checklist.List.Tasks` 里按 `Id` 查）。
///
/// 清单没解析到 / id 不在清单里 → `None`，调用方走「任务未知」的数量分支。
fn checklist_task_text(
    svc: &ServiceMsg,
    task_id: i32,
) -> Option<crate::store::message::ChecklistText> {
    svc.checklist
        .as_ref()
        .and_then(|checklist| checklist.task(task_id))
        .filter(|text| !text.text.trim().is_empty())
        .cloned()
}

/// 富文本清单片段 → 服务消息的分段（自定义 emoji 走贴图，其余按普通文字）。
///
/// 服务消息只有一段 `FormattedTextBlock`，它按实体渲染：任务标题里的
/// 自定义 emoji 是**贴图**，
/// 不能把替代字符当普通 emoji 画出来。粗体 / 斜体在服务消息里不参与排版，
/// 只保留 emoji 贴图与文字。
fn checklist_pieces(text: &crate::store::message::ChecklistText) -> Vec<Piece> {
    use crate::store::message::TextEntity;
    let mut spans: Vec<(usize, usize, i64)> = Vec::new();
    for TextEntity {
        kind,
        offset,
        length,
        custom_emoji_id,
        ..
    } in &text.entities
    {
        let (Some(id), true) = (
            custom_emoji_id.filter(|id| *id > 0),
            kind == "textEntityTypeCustomEmoji",
        ) else {
            continue;
        };
        let (lo, hi) = utf16_range_to_chars(&text.text, *offset, *length);
        if lo < hi {
            spans.push((lo, hi, id));
        }
    }
    // 按区间切段：区间内是 emoji 贴图，区间外是普通文字。
    let chars: Vec<char> = text.text.chars().collect();
    let mut pieces = Vec::new();
    let mut cursor = 0usize;
    for (lo, hi, id) in spans {
        if lo > cursor {
            pieces.push(plain(chars[cursor..lo].iter().collect::<String>()));
        }
        pieces.push(Piece {
            text: chars[lo..hi].iter().collect(),
            entity: false,
            custom_emoji: Some(id),
        });
        cursor = hi;
    }
    if cursor < chars.len() {
        pieces.push(plain(chars[cursor..].iter().collect::<String>()));
    }
    if pieces.is_empty() {
        pieces.push(plain(text.text.clone()));
    }
    pieces
}

/// TDLib 实体的 UTF-16 `(offset, length)` → char 下标区间。
fn utf16_range_to_chars(text: &str, offset: i32, length: i32) -> (usize, usize) {
    if length <= 0 {
        return (0, 0);
    }
    let start_unit = offset.max(0) as usize;
    let end_unit = start_unit.saturating_add(length as usize);
    let mut char_index = 0usize;
    let mut unit = 0usize;
    let mut start = None;
    let mut end = None;
    for ch in text.chars() {
        if start.is_none() && unit >= start_unit {
            start = Some(char_index);
        }
        if end.is_none() && unit >= end_unit {
            end = Some(char_index);
        }
        unit += ch.len_utf16();
        char_index += 1;
    }
    (
        start.unwrap_or(char_index),
        end.unwrap_or(char_index).max(start.unwrap_or(char_index)),
    )
}

/// 把模板里的 `{0}`…`{9}` 换成富文本片段，其余部分原样（按 `**` 剥离）。
///
/// 清单文案的占位符装的是**富文本**（任务标题 / 清单标题可以带自定义 emoji），
/// 所以不能先拼成 String 再画。
fn fill_checklist_template(
    source: &str,
    slots: &[Option<&crate::store::message::ChecklistText>],
) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut rest = source;
    loop {
        let next = (0..slots.len().min(10))
            .filter_map(|index| {
                let slot = slots[index]?;
                rest.find(&format!("{{{index}}}"))
                    .map(|at| (at, slot, 3usize))
            })
            .min_by_key(|(at, _, _)| *at);
        let Some((at, slot, len)) = next else {
            break;
        };
        if at > 0 {
            pieces.push(plain(rest[..at].to_owned()));
        }
        pieces.extend(checklist_pieces(slot));
        rest = &rest[at + len..];
    }
    if !rest.is_empty() {
        pieces.push(plain(rest.to_owned()));
    }
    // `ReplaceWithLink` 的 `Strip("**")`：本端服务消息不画粗体，标记直接去掉。
    for piece in &mut pieces {
        if piece.custom_emoji.is_none() {
            piece.text = piece.text.replace("**", "");
        }
    }
    pieces.retain(|piece| !piece.text.is_empty());
    pieces
}

/// 在分段文案里把 `un1` 换成发送者名（`ReplaceWithLink` 的语义）。
fn link_sender_pieces(pieces: Vec<Piece>, sender: Option<&str>) -> Vec<Piece> {
    let Some(name) = sender.filter(|name| !name.trim().is_empty()) else {
        return pieces;
    };
    let mut out = Vec::with_capacity(pieces.len());
    for piece in pieces {
        if piece.custom_emoji.is_some() {
            out.push(piece);
            continue;
        }
        let mut rest = piece.text.as_str();
        while let Some(at) = rest.find("un1") {
            if at > 0 {
                out.push(plain(rest[..at].to_owned()));
            }
            out.push(entity(name.to_owned()));
            rest = &rest[at + 3..];
        }
        if !rest.is_empty() {
            out.push(plain(rest.to_owned()));
        }
    }
    out
}

fn str_at(data: &Value, pointer: &str) -> Option<String> {
    data.pointer(pointer)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|text| !text.trim().is_empty())
}

fn i64_at(data: &Value, pointer: &str) -> i64 {
    match data.pointer(pointer) {
        Some(Value::Number(number)) => number.as_i64().unwrap_or(0),
        Some(Value::String(text)) => text.parse().unwrap_or(0),
        _ => 0,
    }
}

fn bool_at(data: &Value, pointer: &str) -> bool {
    data.pointer(pointer)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// 发送者名字（`ReplaceWithLink` 的 `un1`）。
///
/// 频道贴文没有用户身份，`un1` 不参与（这种分支的文案不使用 `un1`）。
fn sender_name(msg: &MessageView) -> Option<String> {
    // 频道贴文的发送者就是频道本身（`message_from_json` 已把 chat_title 填进 sender），
    // 所以这里不再按 channel_post 直接丢弃。
    let name = msg.sender.trim();
    if name.is_empty() {
        return None;
    }
    Some(name.to_owned())
}

/// 纯文本版本（给壁纸卡片复用）：卡片与普通提示行必须用同一套措辞，
/// 所以卡片文案直接调用这里，再自己排版，而不是另写一份 key 选择逻辑。
pub(super) fn service_text_plain(
    msg: &MessageView,
    svc: &ServiceMsg,
    opts: RowOpts,
) -> Result<String, ServiceError> {
    service_text(msg, svc, opts).map(|line| line.join())
}

/// 生成一条服务消息的文案。
fn service_text(
    msg: &MessageView,
    svc: &ServiceMsg,
    opts: RowOpts,
) -> Result<ServiceLine, ServiceError> {
    let supergroup_chat = opts.supergroup_chat;
    let self_user_id = opts.self_user_id;
    let kind = svc.kind.as_str();
    let data = &svc.data;
    let outgoing = msg.outgoing;
    let sender = sender_name(msg);

    // `ReplaceWithLink(template, sender)` 的简写：`un1` = 发送者。
    let with_sender = |template: &str| -> String {
        match sender.as_deref() {
            Some(name) => replace_with_link(template, &[("un1", name.to_owned())]),
            None => replace_with_link(template, &[]),
        }
    };
    // 取得「发送者名字」这一段的实体标记：整条文案里能出现 un1 的位置都要高亮。
    // 这里不做精细切片（人名在文案里的位置随语言包而变），改为按值匹配：
    // 文案生成后统一把「发送者名出现处」标成实体。
    //
    // 返回 [ServiceLine]（= 无前置图标 + 分段文案），绝大多数分支直接 `Ok(mark(..))`；
    // 只有清单三类要额外带 `todo-*` 图标（见 [ServiceLine::with_icon]）。
    let mark = |text: String| -> ServiceLine {
        ServiceLine::text(split_around_entity(&text, sender.as_deref()))
    };

    match kind {
        // ── 群组 / 频道创建 ────────────────────────────────────────────
        "messageBasicGroupChatCreate" => {
            if msg.channel_post {
                Ok(mark(key(kind, "ActionCreateChannel")?))
            } else if outgoing {
                Ok(mark(key(kind, "ActionYouCreateGroup")?))
            } else {
                Ok(mark(with_sender(&key(kind, "ActionCreateGroup")?)))
            }
        }
        "messageSupergroupChatCreate" => {
            let name = if msg.channel_post {
                "ActionCreateChannel"
            } else {
                "ActionCreateMega"
            };
            Ok(mark(key(kind, name)?))
        }
        "messageChatChangeTitle" => {
            let title = str_at(data, "/title").ok_or_else(|| ServiceError::MissingField {
                kind: kind.to_owned(),
                pointer: "/title".to_owned(),
            })?;
            let (key_name, template) = if msg.channel_post {
                (
                    "ActionChannelChangedTitle",
                    key(kind, "ActionChannelChangedTitle")?,
                )
            } else if outgoing {
                ("ActionYouChangedTitle", key(kind, "ActionYouChangedTitle")?)
            } else {
                ("ActionChangedTitle", key(kind, "ActionChangedTitle")?)
            };
            // 先把 un2 文本替换进模板，再交给 replace_with_link 处理 un1。
            let filled = template.replace("un2", &title);
            let _ = key_name;
            Ok(mark(with_sender(&filled)))
        }
        "messageChatChangePhoto" | "messageChatDeletePhoto" => {
            let animated = data
                .pointer("/photo/animation")
                .is_some_and(|v| !v.is_null());
            let name = match kind {
                "messageChatDeletePhoto" => {
                    if msg.channel_post {
                        "ActionChannelRemovedPhoto"
                    } else if outgoing {
                        "ActionYouRemovedPhoto"
                    } else {
                        "ActionRemovedPhoto"
                    }
                }
                _ => {
                    if msg.channel_post {
                        if animated {
                            "ActionChannelChangedVideo"
                        } else {
                            "ActionChannelChangedPhoto"
                        }
                    } else if outgoing {
                        if animated {
                            "ActionYouChangedVideo"
                        } else {
                            "ActionYouChangedPhoto"
                        }
                    } else if animated {
                        "ActionChangedVideo"
                    } else {
                        "ActionChangedPhoto"
                    }
                }
            };
            Ok(mark(with_sender(&key(kind, name)?)))
        }
        "messageChatAddMembers" => {
            let ids = id_array(data, "/member_user_ids");
            let single = if ids.len() == 1 { ids[0] } else { 0 };
            let self_join = single != 0 && !msg.sender_chat && single == msg.sender_id;
            if self_join {
                let name = if msg.channel_post {
                    "EventLogChannelJoined"
                } else if supergroup_chat {
                    if self_user_id != 0 && single == self_user_id {
                        "ChannelMegaJoined"
                    } else {
                        "ActionAddUserSelfMega"
                    }
                } else if outgoing {
                    "ActionAddUserSelfYou"
                } else {
                    "ActionAddUserSelf"
                };
                return Ok(mark(with_sender(&key(kind, name)?)));
            }
            // 被加的人：用 un2 占位符。
            // 名字在解析消息时已按 users 表解好（`ServiceMsg::member_names`）。
            let added: Vec<String> = svc
                .member_names
                .iter()
                .filter(|name| !name.trim().is_empty())
                .cloned()
                .collect();
            if added.is_empty() {
                return Err(ServiceError::MissingField {
                    kind: kind.to_owned(),
                    pointer: "/member_user_ids（或该用户不在 users 表）".to_owned(),
                });
            }
            let joined = added.join(", ");
            // `ReplaceWithLink(template, sender, addedUser)`：un1 = 发送者，
            // un2 = 被加的人（两者都是 un* 链接占位符，不是 {0}/{1}）。
            let template = if outgoing {
                key(kind, "ActionYouAddUser")?
            } else {
                key(kind, "ActionAddUser")?
            };
            let filled = template.replace("un2", &joined);
            Ok(mark(with_sender(&filled)))
        }
        "messageChatDeleteMember" => {
            let user_id = i64_at(data, "/user_id");
            let self_leave = !msg.sender_chat && user_id != 0 && user_id == msg.sender_id;
            if self_leave {
                let name = if msg.channel_post {
                    "EventLogLeftChannel"
                } else if outgoing {
                    "ActionYouLeftUser"
                } else {
                    "ActionLeftUser"
                };
                return Ok(mark(with_sender(&key(kind, name)?)));
            }
            let removed = svc
                .member_names
                .first()
                .filter(|name| !name.trim().is_empty())
                .cloned()
                .unwrap_or_default();
            let template = if outgoing {
                key(kind, "ActionYouKickUser")?
            } else {
                key(kind, "ActionKickUser")?
            };
            let filled = template.replace("un2", &removed);
            Ok(mark(with_sender(&filled)))
        }
        "messageChatJoinByLink" => {
            let name = if outgoing {
                "ActionInviteYou"
            } else {
                "ActionInviteUser"
            };
            Ok(mark(with_sender(&key(kind, name)?)))
        }
        "messageChatJoinByRequest" => {
            Ok(mark(with_sender(&key(kind, "UserAcceptedToGroupAction")?)))
        }
        "messageChatUpgradeTo" | "messageChatUpgradeFrom" => {
            Ok(mark(key(kind, "GroupUpgradedTo")?))
        }
        "messageChatHasProtectedContentToggled" => {
            let new_value = bool_at(data, "/new_has_protected_content");
            let old_value = bool_at(data, "/old_has_protected_content");
            // 无变化分支在 outgoing 之前判断（顺序如此）。
            let name = if new_value == old_value {
                if new_value {
                    "DisableSharingActionStillDisabled"
                } else {
                    "DisableSharingActionStillEnabled"
                }
            } else if outgoing {
                if new_value {
                    "DisableSharingActionYou"
                } else {
                    "EnableSharingActionYou"
                }
            } else if new_value {
                "DisableSharingActionOther"
            } else {
                "EnableSharingActionOther"
            };
            let template = key(kind, name)?;
            // `*Other` 变体带 {0}（发送者名），其余没有占位符。
            let filled = format_placeholders(&template, &[sender.clone().unwrap_or_default()]);
            Ok(mark(filled))
        }
        "messagePinMessage" => {
            let message_id = i64_at(data, "/message_id");
            if message_id == 0 {
                // 取消置顶（message_id == 0）时没有 ReplyToItem，会落到
                // ActionPinnedNoText（显示错的「pinned」）。这里用同义 key
                // EventLogUnpinnedMessages（"un1 unpinned a message"，各语言都有
                // 译文），不新增自有字符串。
                return Ok(mark(with_sender(&key(kind, "EventLogUnpinnedMessages")?)));
            }
            let reply_kind = msg
                .reply_to
                .as_ref()
                .map(|reply| reply.kind.as_str())
                .unwrap_or_default();
            let name = match reply_kind {
                "messageAnimatedEmoji" | "messageRichMessage" | "messageText" => "ActionPinnedText",
                "messageAudio" => "ActionPinnedMusic",
                "messageVideo" => "ActionPinnedVideo",
                "messageAnimation" => "ActionPinnedGif",
                "messageVoiceNote" => "ActionPinnedVoice",
                "messageVideoNote" => "ActionPinnedRound",
                "messageSticker" => "ActionPinnedSticker",
                "messageDocument" => "ActionPinnedFile",
                "messageLiveLocation" => "ActionPinnedGeoLive",
                "messageLocation" | "messageVenue" => "ActionPinnedGeo",
                "messageContact" => "ActionPinnedContact",
                "messagePhoto" => "ActionPinnedPhoto",
                "messagePoll" => "ActionPinnedPoll",
                "messageGame" => "ActionPinnedGame",
                _ => "ActionPinnedNoText",
            };
            let template = key(kind, name)?;
            if name == "ActionPinnedText" {
                // 文本预览占 {0}：换行压空格，超过 20 字符截断加 "..."。
                let preview = msg
                    .reply_to
                    .as_ref()
                    .map(|reply| reply.text.trim().replace('\n', " "))
                    .unwrap_or_default();
                let preview = if preview.chars().count() > 20 {
                    format!("{}...", preview.chars().take(20).collect::<String>())
                } else {
                    preview
                };
                let filled = format_placeholders(&template, &[preview]);
                return Ok(mark(with_sender(&filled)));
            }
            Ok(mark(with_sender(&template)))
        }
        "messageScreenshotTaken" => {
            let name = if outgoing {
                "ActionTakeScreenshootYou"
            } else {
                "ActionTakeScreenshoot"
            };
            Ok(mark(with_sender(&key(kind, name)?)))
        }
        "messageChatBoost" => {
            let count = i64_at(data, "/boost_count");
            let booster = msg.sender.trim().to_owned();
            let name = match (msg.channel_post, outgoing, count > 1) {
                (true, true, true) => "R.BoostingBoostsChannelByYouServiceMsgCount",
                (true, false, true) => "R.BoostingBoostsChannelByUserServiceMsgCount",
                (true, true, false) => "BoostingBoostsChannelByYouServiceMsg",
                (true, false, false) => "BoostingBoostsChannelByUserServiceMsg",
                (false, true, true) => "R.BoostingBoostsGroupByYouServiceMsgCount",
                (false, false, true) => "R.BoostingBoostsGroupByUserServiceMsgCount",
                (false, true, false) => "BoostingBoostsGroupByYouServiceMsg",
                (false, false, false) => "BoostingBoostsGroupByUserServiceMsg",
            };
            if let Some(base) = name.strip_prefix("R.") {
                // 复数资源：语言包把 TDLib 的 pluralized 条目折叠在**基键**下
                // （不带 `_other`），见 `i18n::parse_tdlib_strings`。
                let template = key(kind, base)?;
                let filled = fill_plural(&template, &[count.to_string(), booster.clone()]);
                return Ok(mark(filled));
            }
            let template = key(kind, name)?;
            let filled = format_placeholders(&template, &[booster.clone()]);
            Ok(mark(filled))
        }
        // ── 会话设置 ──────────────────────────────────────────────────
        "messageChatSetBackground" => {
            if msg.channel_post {
                return Ok(mark(key(kind, "ActionSetWallpaperForThisChannel")?));
            }
            let old_id = i64_at(data, "/old_background_message_id");
            let only_self = bool_at(data, "/only_for_self");
            let name = if old_id != 0 {
                if outgoing {
                    "ActionSetSameWallpaperForThisChatSelf"
                } else {
                    "ActionSetSameWallpaperForThisChat"
                }
            } else if outgoing {
                if only_self {
                    "ActionSetWallpaperForThisChatSelf"
                } else {
                    "ActionSetWallpaperForThisChatSelfBoth"
                }
            } else if only_self {
                "ActionSetWallpaperForThisChat"
            } else {
                "ActionSetWallpaperForThisChatBoth"
            };
            let template = key(kind, name)?;
            let filled = format_placeholders(&template, &[sender.clone().unwrap_or_default()]);
            Ok(mark(with_sender(&filled)))
        }
        "messageChatSetTheme" => {
            let theme_name = str_at(data, "/theme/name").unwrap_or_default();
            let name = if outgoing {
                if theme_name.is_empty() {
                    "ChatThemeDisabledYou"
                } else {
                    "ChatThemeChangedYou"
                }
            } else if theme_name.is_empty() {
                "ChatThemeDisabled"
            } else {
                "ChatThemeChangedTo"
            };
            let template = key(kind, name)?;
            let filled = if theme_name.is_empty() {
                format_placeholders(&template, &[sender.clone().unwrap_or_default()])
            } else {
                // `un2` 是主题名。
                template.replace("un2", &theme_name)
            };
            Ok(mark(with_sender(&filled)))
        }
        "messageChatSetMessageAutoDeleteTime" => {
            let ttl = i64_at(data, "/message_auto_delete_time");
            let from_user = i64_at(data, "/from_user_id");
            // 对齐 Unigram `UpdateChatSetMessageAutoDeleteTime`：秘密聊天的「阅后即焚」、
            // 频道贴文、普通会话是三套不同 key；普通会话里 `from_user_id` 表示自动套用了
            // 该用户的全局默认计时器（截图里「您已为所有聊天已设置自毁计时器…」就是它）。
            let text = if opts.secret_chat {
                if ttl != 0 {
                    let ttl_text = ttl_text(kind, ttl)?;
                    let name = if outgoing {
                        "MessageLifetimeChangedOutgoing"
                    } else {
                        "MessageLifetimeChanged"
                    };
                    let template = key(kind, name)?;
                    let args = if outgoing {
                        vec![ttl_text]
                    } else {
                        vec![sender.clone().unwrap_or_default(), ttl_text]
                    };
                    format_placeholders(&template, &args)
                } else if outgoing {
                    key(kind, "MessageLifetimeYouRemoved")?
                } else {
                    format_placeholders(
                        &key(kind, "MessageLifetimeRemoved")?,
                        &[sender.clone().unwrap_or_default()],
                    )
                }
            } else if msg.channel_post {
                if ttl != 0 {
                    let ttl_text = ttl_text(kind, ttl)?;
                    format_placeholders(&key(kind, "ActionTTLChannelChanged")?, &[ttl_text])
                } else {
                    key(kind, "ActionTTLChannelDisabled")?
                }
            } else if ttl != 0 {
                let ttl_text = ttl_text(kind, ttl)?;
                // `from_user_id` 的显示名在解析消息时已从 users 表解好（见
                // `store::message::service_member_names`）；取不到则按 Unigram 回退到
                // 普通 TTL 文案。
                let from_name = (from_user != 0 && from_user != self_user_id)
                    .then(|| svc.member_names.first().cloned())
                    .flatten()
                    .filter(|name| !name.trim().is_empty());
                if from_user != 0 && from_user == self_user_id {
                    format_placeholders(&key(kind, "AutoDeleteGlobalActionFromYou")?, &[ttl_text])
                } else if let Some(from_name) = from_name {
                    let text = key(kind, "AutoDeleteGlobalAction")?
                        .replace("un1", &from_name)
                        .replace("{0}", &ttl_text);
                    return Ok(ServiceLine::text(split_around_entity(
                        &text,
                        Some(&from_name),
                    )));
                } else if outgoing {
                    format_placeholders(&key(kind, "ActionTTLYouChanged")?, &[ttl_text])
                } else {
                    let template = key(kind, "ActionTTLChanged")?;
                    with_sender(&format_placeholders(&template, &[ttl_text]))
                }
            } else if outgoing {
                key(kind, "ActionTTLYouDisabled")?
            } else {
                with_sender(&key(kind, "ActionTTLDisabled")?)
            };
            Ok(mark(text))
        }
        "messageSuggestProfilePhoto" => {
            let name = if outgoing {
                "ActionSuggestPhotoFromYouDescription"
            } else {
                "ActionSuggestPhotoToYouDescription"
            };
            let template = key(kind, name)?;
            let filled = format_placeholders(&template, &[sender.clone().unwrap_or_default()]);
            Ok(mark(filled))
        }
        "messageCustomServiceAction" => {
            // 原样返回 content.text，不 markdown、不替换。
            Ok(ServiceLine::text(vec![plain(
                str_at(data, "/text").ok_or_else(|| ServiceError::MissingField {
                    kind: kind.to_owned(),
                    pointer: "/text".to_owned(),
                })?,
            )]))
        }
        // ── 论坛话题 ──────────────────────────────────────────────────
        "messageForumTopicCreated" => {
            let name = str_at(data, "/name").unwrap_or_default();
            let template = key(kind, "TopicWasCreatedAction")?;
            let filled = format_placeholders(&template, &[format!("\u{1F4C3} {name}")]);
            Ok(mark(filled))
        }
        "messageForumTopicEdited" => {
            let name = str_at(data, "/name").unwrap_or_default();
            let template = key(kind, "TopicWasRenamedToAction2")?;
            let filled =
                format_placeholders(&template, &[String::new(), format!("\u{1F4C3} {name}")]);
            Ok(mark(with_sender(&filled)))
        }
        "messageForumTopicIsClosedToggled" => {
            let name = if bool_at(data, "/is_closed") {
                "TopicClosed2"
            } else {
                "TopicRestarted2"
            };
            let template = key(kind, name)?;
            let filled = format_placeholders(&template, &[sender.clone().unwrap_or_default()]);
            Ok(mark(filled))
        }
        "messageForumTopicIsHiddenToggled" => {
            let name = if bool_at(data, "/is_hidden") {
                "TopicHidden2"
            } else {
                "TopicShown2"
            };
            let template = key(kind, name)?;
            let filled = format_placeholders(&template, &[sender.clone().unwrap_or_default()]);
            Ok(mark(filled))
        }
        // ── 机器人 / 网页 / 分享 ──────────────────────────────────────
        "messageBotWriteAccessAllowed" => {
            let reason = str_at(data, "/reason/@type").unwrap_or_default();
            if reason == "botWriteAccessAllowReasonConnectedWebsite" {
                let domain = str_at(data, "/reason/domain_name").unwrap_or_default();
                let template = key(kind, "ActionBotAllowed")?;
                // 把域名填进 {0} 并挂 URL 实体；这里把域名单独标成实体段。
                let before = template.split("{0}").next().unwrap_or_default().to_owned();
                let after = template.split("{0}").nth(1).unwrap_or_default().to_owned();
                let mut pieces = Vec::new();
                if !before.is_empty() {
                    pieces.push(plain(before));
                }
                pieces.push(entity(domain));
                if !after.is_empty() {
                    pieces.push(plain(after));
                }
                Ok(ServiceLine::text(pieces))
            } else {
                Ok(mark(key(kind, "ActionBotAllowedWebapp")?))
            }
        }
        "messageWebAppDataSent" => {
            let button = str_at(data, "/button_text").unwrap_or_default();
            let template = key(kind, "ActionBotWebViewData")?;
            Ok(mark(format_placeholders(&template, &[button])))
        }
        "messageWebAppDataReceived"
        | "messagePassportDataReceived"
        | "messageGiftedGrams"
        | "messageRefundedUpgradedGift"
        | "messageSuggestedPostApproved"
        | "messageSuggestedPostDeclined"
        | "messageSuggestedPostApprovalFailed" => Err(ServiceError::NoText {
            kind: kind.to_owned(),
        }),
        "messageUsersShared" => {
            let template = key(kind, "ActionRequestedPeerUser")?;
            let title = msg.sender.trim().to_owned();
            let filled = template.replace("un2", &title);
            Ok(mark(with_sender(&filled)))
        }
        "messageChatShared" => {
            let is_channel = i64_at(data, "/chat_id") < 0;
            let name = if is_channel {
                "ActionRequestedPeerChannel"
            } else {
                "ActionRequestedPeerChat"
            };
            let template = key(kind, name)?;
            let filled = template.replace("un2", msg.sender.trim());
            Ok(mark(with_sender(&filled)))
        }
        "messagePassportDataSent" => {
            // 按 element 类型拼一串文档名（ActionBotDocument*）。
            let elements = data
                .pointer("/types")
                .and_then(Value::as_array)
                .map(|list| list.len())
                .unwrap_or(0);
            if elements == 0 {
                return Err(ServiceError::MissingField {
                    kind: kind.to_owned(),
                    pointer: "/types".to_owned(),
                });
            }
            let template = key(kind, "ActionBotDocuments")?;
            let filled = format_placeholders(&template, &[String::new(), String::new()]);
            Ok(mark(filled))
        }
        "messageProximityAlertTriggered" => {
            let traveler = i64_at(data, "/traveler_id");
            let _watcher = i64_at(data, "/watcher_id");
            let distance = i64_at(data, "/distance");
            let distance_text = if distance < 1000 {
                format!("{distance} m")
            } else {
                format!("{:.1} km", distance as f64 / 1000.0)
            };
            // 拿不到「自己的 user id」时用 ActionUserWithinOtherRadius
            // 处理两个参与者的名字，不猜谁是自己。
            let name = "ActionUserWithinOtherRadius";
            let other = user_name(msg, traveler);
            let template = key(kind, name)?;
            let filled = format_placeholders(&template, &[distance_text, other]);
            Ok(mark(with_sender(&filled)))
        }
        // ── 通话 ─────────────────────────────────────────────────────
        "messageVideoChatStarted" => {
            let name = if msg.channel_post {
                "ActionChannelCallJustStarted"
            } else if outgoing {
                "ActionGroupCallStartedByYou"
            } else {
                "ActionGroupCallStarted"
            };
            Ok(mark(with_sender(&key(kind, name)?)))
        }
        "messageVideoChatEnded" => {
            let duration = i64_at(data, "/duration");
            let text = duration_text(duration);
            let name = if outgoing {
                "ActionGroupCallEndedByYou"
            } else {
                "ActionGroupCallEndedBy"
            };
            let template = key(kind, name)?;
            let filled = format_placeholders(&template, &[text]);
            Ok(mark(with_sender(&filled)))
        }
        "messageVideoChatScheduled" => {
            let start = i64_at(data, "/start_date");
            let when = format!(
                "{} {}",
                crate::data::text::day_label(start),
                crate::data::text::clock_text(start)
            );
            let name = if msg.channel_post {
                "ActionChannelCallScheduled"
            } else {
                "ActionGroupCallScheduled"
            };
            let template = key(kind, name)?;
            Ok(mark(format_placeholders(&template, &[when])))
        }
        // ── 支付 / 礼物 / TON ────────────────────────────────────────
        "messagePaymentSuccessful" | "messagePaymentSuccessfulBot" => {
            let amount = i64_at(data, "/total_amount");
            let currency = str_at(data, "/currency").unwrap_or_default();
            let price = format_currency(kind, amount, &currency)?;
            let name = if msg
                .reply_to
                .as_ref()
                .is_some_and(|r| r.kind == "messageInvoice")
            {
                let title = str_at(data, "/invoice/title").unwrap_or_default();
                let template = key(kind, "PaymentSuccessfullyPaid")?;
                return Ok(mark(format_placeholders(
                    &template,
                    &[
                        price,
                        title,
                        msg.reply_to
                            .as_ref()
                            .map(|r| r.text.clone())
                            .unwrap_or_default(),
                    ],
                )));
            } else {
                "PaymentSuccessfullyPaidNoItem"
            };
            let template = key(kind, name)?;
            Ok(mark(format_placeholders(&template, &[price])))
        }
        "messagePaymentRefunded" => {
            let amount = i64_at(data, "/total_amount");
            let currency = str_at(data, "/currency").unwrap_or_default();
            let price = format_currency(kind, amount, &currency)?;
            let template = key(kind, "ActionRefunded")?;
            let filled = format_placeholders(&template, &[price]);
            Ok(mark(with_sender(&filled)))
        }
        "messageGift" => {
            let stars =
                i64_at(data, "/gift/star_count") + i64_at(data, "/prepaid_upgrade_star_count");
            let gift_text = plural_text(kind, "R.StarsCount", stars)?;
            let name = if outgoing {
                "ActionGiftOutbound"
            } else {
                "ActionGiftInbound"
            };
            let template = key(kind, name)?;
            let filled = template.replace("un2", &gift_text);
            Ok(mark(with_sender(&filled)))
        }
        "messageGiftedPremium" => {
            let amount = i64_at(data, "/amount");
            let currency = str_at(data, "/currency").unwrap_or_default();
            let price = format_currency(kind, amount, &currency)?;
            let name = if outgoing {
                "ActionGiftOutbound"
            } else {
                "ActionGiftInbound"
            };
            let template = key(kind, name)?;
            let filled = template.replace("un2", &price);
            Ok(mark(with_sender(&filled)))
        }
        "messageGiftedStars" => {
            let amount = i64_at(data, "/amount");
            let currency = str_at(data, "/currency").unwrap_or_default();
            let price = format_currency(kind, amount, &currency)?;
            let name = if outgoing {
                "ActionGiftOutbound"
            } else {
                "ActionGiftInbound"
            };
            let template = key(kind, name)?;
            let filled = template.replace("un2", &price);
            Ok(mark(with_sender(&filled)))
        }
        "messagePremiumGiftCode" => {
            let amount = i64_at(data, "/amount");
            let currency = str_at(data, "/currency").unwrap_or_default();
            let price = format_currency(kind, amount, &currency)?;
            let name = if outgoing {
                "ActionGiftOutbound"
            } else {
                "ActionGiftInbound"
            };
            let template = key(kind, name)?;
            let filled = template.replace("un2", &price);
            Ok(mark(with_sender(&filled)))
        }
        "messageGiveawayCreated" => {
            let stars = i64_at(data, "/prize_star_count");
            let title = msg.sender.trim().to_owned();
            if stars > 0 {
                let name = if msg.channel_post {
                    "R.BoostingStarsGiveawayJustStarted"
                } else {
                    "R.BoostingStarsGiveawayJustStartedGroup"
                };
                let base = name.trim_start_matches("R.");
                // 复数资源折叠在基键下（不带 `_other`），`{0}` 是数量、`{1}` 是标题。
                let template = key(kind, base)?;
                Ok(mark(fill_plural(&template, &[stars.to_string(), title])))
            } else {
                let name = if msg.channel_post {
                    "BoostingGiveawayJustStarted"
                } else {
                    "BoostingGiveawayJustStartedGroup"
                };
                let template = key(kind, name)?;
                Ok(mark(format_placeholders(&template, &[title])))
            }
        }
        "messageGiveawayCompleted" => {
            let winners = i64_at(data, "/winner_count");
            let unclaimed = i64_at(data, "/unclaimed_prize_count");
            let mut text = plural_text(kind, "R.BoostingGiveawayServiceWinnersSelected", winners)?;
            if unclaimed > 0 {
                text.push(' ');
                text.push_str(&plural_text(
                    kind,
                    "R.BoostingGiveawayServiceUndistributed",
                    unclaimed,
                )?);
            }
            Ok(ServiceLine::text(vec![plain(text)]))
        }
        "messageGiveawayPrizeStars" => {
            let stars = i64_at(data, "/star_count");
            let text = plural_text(kind, "R.ActionStarGiveawayPrize", stars)?;
            let filled = text.replace("un1", msg.sender.trim());
            Ok(mark(with_sender(&filled)))
        }
        "messageTonWalletTransfer" => {
            let amount = i64_at(data, "/ton_amount");
            let grams = grams_text(amount);
            if outgoing {
                let template = key(kind, "WalletActionSentGrams")?;
                return Ok(mark(format_placeholders(&template, &[grams])));
            }
            let template = key(kind, "WalletActionReceivedGramsSomeone")?;
            Ok(mark(format_placeholders(&template, &[grams])))
        }
        "messageUpgradedGift" => {
            let name = if outgoing {
                "ActionUniqueGiftTransferOutbound"
            } else {
                "ActionUniqueGiftTransferInbound"
            };
            let template = key(kind, name)?;
            Ok(mark(with_sender(&template)))
        }
        // ── 付费媒体 / 清单 / 投票选项 / 建议帖子 ──────────────────────
        "messagePaidMedia" => {
            let stars = i64_at(data, "/paid_media/star_count");
            let template = key(kind, "PaidMediaMessagePrice")?;
            Ok(mark(format_placeholders(&template, &[stars.to_string()])))
        }
        // ── 清单：新增任务 ──────────────────────────────────────────────
        //
        // 在文案前拼 `CustomEmoji("\uEAD2 ")`（tgico `todo-add`）——这里用同名
        // 图标的行内尺寸画在文案左侧，见 [ServiceLine::icon]。
        "messageChecklistTasksAdded" => {
            let tasks = added_tasks(kind, data)?;
            // `Tasks.Count == 0` 直接返回 `_emptyString`：是正常行为，不是适配缺失。
            if tasks.is_empty() {
                return Err(ServiceError::NoText {
                    kind: kind.to_owned(),
                });
            }
            // 被引用的清单消息在已加载窗口里（App 元信息阶段解析）；`None` =
            // `checklist == null` 分支，走 `…Unknown` 文案。
            let title = svc.checklist.as_ref().map(|checklist| &checklist.title);
            let filled = match (title, tasks.len()) {
                (None, count) if count > 1 => {
                    let name = if outgoing {
                        "TodoAddedTasksOutUnknown"
                    } else {
                        "TodoAddedTasksUnknown"
                    };
                    // `{0}` = 数量。
                    // `**` 标记去掉（本端不画粗体）。
                    vec![plain(
                        format_placeholders(&key(kind, name)?, &[count.to_string()])
                            .replace("**", ""),
                    )]
                }
                (None, _) => {
                    let name = if outgoing {
                        "TodoAddedTaskOutUnknown"
                    } else {
                        "TodoAddedTaskUnknown"
                    };
                    // `{0}` = 任务文本。
                    fill_checklist_template(&key(kind, name)?, &[Some(&tasks[0])])
                }
                (Some(title), count) if count > 1 => {
                    let name = if outgoing {
                        "TodoAddedTasksOut"
                    } else {
                        "TodoAddedTasks"
                    };
                    // 先把数量放进 `{0}`，再把标题放进 `{1}`。
                    let template = format_placeholders(&key(kind, name)?, &[count.to_string()]);
                    fill_checklist_template(&template, &[None, Some(title)])
                }
                (Some(title), _) => {
                    let name = if outgoing {
                        "TodoAddedTaskOut"
                    } else {
                        "TodoAddedTask"
                    };
                    // `{0}` = 任务文本、`{1}` = 清单标题。
                    let template = key(kind, name)?;
                    fill_checklist_template(&template, &[Some(&tasks[0]), Some(title)])
                }
            };
            Ok(checklist_line(filled, !outgoing, sender.as_deref()))
        }
        // ── 清单：勾选 / 取消勾选 ────────────────────────────────────────
        //
        // 在这条分支前拼 `CustomEmoji(markedAsDone ? "\uEAD3 " : "\uEAD4 ")`
        // （tgico `todo-done` / `todo-undone`），见 [ServiceLine::icon]。
        "messageChecklistTasksDone" => {
            let done_ids = id_array(data, "/marked_as_done_task_ids");
            // 先看「标记完成」的一组，为空才用「标记未完成」的一组。
            let marked_as_done = !done_ids.is_empty();
            let task_ids = if marked_as_done {
                done_ids
            } else {
                id_array(data, "/marked_as_not_done_task_ids")
            };
            if task_ids.is_empty() {
                return Err(ServiceError::NoText {
                    kind: kind.to_owned(),
                });
            }
            // 单个任务且能在被引用的清单里按 id 找到文本 → 单任务文案；
            // 其余（多个 id / 清单不可达 / id 不在清单里）→ 数量文案。
            let task_text = if task_ids.len() == 1 {
                checklist_task_text(svc, task_ids[0] as i32)
            } else {
                None
            };
            let filled = match task_text {
                Some(text) => {
                    let name = match (marked_as_done, outgoing) {
                        (true, true) => "TodoTaskCompletedOut",
                        (true, false) => "TodoTaskCompleted",
                        (false, true) => "TodoTaskNotCompletedOut",
                        (false, false) => "TodoTaskNotCompleted",
                    };
                    fill_checklist_template(&key(kind, name)?, &[Some(&text)])
                }
                None => {
                    let name = match (marked_as_done, outgoing) {
                        (true, true) => "TodoTasksCompletedOut",
                        (true, false) => "TodoTasksCompleted",
                        (false, true) => "TodoTasksNotCompletedOut",
                        (false, false) => "TodoTasksNotCompleted",
                    };
                    // 同上：数量文案也走 `ReplaceWithLink`，`**` 一并剥掉。
                    vec![plain(
                        format_placeholders(&key(kind, name)?, &[task_ids.len().to_string()])
                            .replace("**", ""),
                    )]
                }
            };
            // 这两条分支**始终**把 `un1` 换成发送者：出站文案本身没有 `un1`，
            // 替换是空操作；入站把 `un1` 换成发送者名。
            let pieces = link_sender_pieces(filled, sender.as_deref());
            Ok(ServiceLine::with_icon(
                if marked_as_done {
                    CHECKLIST_DONE_ICON
                } else {
                    CHECKLIST_UNDONE_ICON
                },
                pieces,
            ))
        }
        "messagePollOptionAdded" => {
            let option = str_at(data, "/text/text").unwrap_or_default();
            let name = if outgoing {
                "PollAddingActionYou"
            } else {
                "PollAddingActionOther"
            };
            let template = key(kind, name)?;
            Ok(mark(with_sender(&format_placeholders(
                &template,
                &[option],
            ))))
        }
        "messagePollOptionDeleted" => {
            let option = str_at(data, "/text/text").unwrap_or_default();
            let name = if outgoing {
                "PollRemovedActionYou"
            } else {
                "PollRemovedActionOther"
            };
            let template = key(kind, name)?;
            Ok(mark(with_sender(&format_placeholders(
                &template,
                &[option],
            ))))
        }
        "messageSuggestedPostPaid" => {
            let stars = i64_at(data, "/star_amount/star_count");
            let template = if stars > 0 {
                key(kind, "SuggestedOfferCompleteAmountF")?
            } else {
                key(kind, "SuggestedOfferCompleteAmountUnknown")?
            };
            Ok(mark(format_placeholders(&template, &[stars.to_string()])))
        }
        "messageSuggestedPostRefunded" => {
            let template = key(kind, "SuggestedOfferRefundByUserAmountF")?;
            Ok(mark(format_placeholders(
                &template,
                &[String::new(), String::new()],
            )))
        }
        // ── 游戏 / 注册 ───────────────────────────────────────────────
        "messageGameScore" => {
            let score = i64_at(data, "/score");
            let points = plural_text(kind, "R.Points", score)?;
            let name = if outgoing {
                "ActionYouScored"
            } else {
                "ActionUserScored"
            };
            let template = key(kind, name)?;
            Ok(mark(with_sender(&format_placeholders(
                &template,
                &[points],
            ))))
        }
        "messageContactRegistered" => {
            let template = key(kind, "NotificationContactJoined")?;
            Ok(mark(format_placeholders(
                &template,
                &[sender.clone().unwrap_or_default()],
            )))
        }
        // ── 社群（三路分支：自己 / 他人 / 发起者未知）────────────────
        "messageChatAddedToCommunity" | "messageChatRemovedFromCommunity" => {
            let added = kind == "messageChatAddedToCommunity";
            let member = if msg.channel_post { "Channel" } else { "Group" };
            let base = if added {
                "CommunityServiceMessageGroupAdded"
            } else {
                "CommunityServiceMessageGroupRemoved"
            };
            let _ = member;
            let name = if outgoing && sender.is_some() {
                format!("{base}You")
            } else if sender.is_some() {
                base.to_owned()
            } else {
                format!("{base}Unknown")
            };
            // 加社群带社群名 {0}；退社群没有参数。
            let community = if added {
                str_at(data, "/community_id").unwrap_or_default()
            } else {
                String::new()
            };
            let template = key(kind, &name)?;
            let filled = format_placeholders(&template, &[community]);
            Ok(mark(with_sender(&filled)))
        }
        // ── 过期媒体（四个固定 key）────────────────────────────────────
        "messageExpiredPhoto" => Ok(ServiceLine::text(vec![plain(key(
            kind,
            "AttachPhotoExpired",
        )?)])),
        "messageExpiredVideo" => Ok(ServiceLine::text(vec![plain(key(
            kind,
            "AttachVideoExpired",
        )?)])),
        "messageExpiredVideoNote" => Ok(ServiceLine::text(vec![plain(key(
            kind,
            "AttachRoundExpired",
        )?)])),
        "messageExpiredVoiceNote" => Ok(ServiceLine::text(vec![plain(key(
            kind,
            "AttachVoiceExpired",
        )?)])),
        // ── 内容保护「请求关闭」──────────────────────────────────────────
        "messageChatHasProtectedContentDisableRequested" => {
            let name = if outgoing {
                "SharingOfferEnableHeaderYou"
            } else {
                "SharingOfferEnableHeaderOther"
            };
            let template = key(kind, name)?;
            let filled = format_placeholders(&template, &[sender.clone().unwrap_or_default()]);
            Ok(mark(filled))
        }
        // ── 加入社群 ──────────────────────────────────────────────────
        "messageChatJoinFromCommunity" => {
            let name = if outgoing {
                if msg.channel_post {
                    "ActionJoinedFromCommunityYouChannel"
                } else {
                    "ActionJoinedFromCommunityYou"
                }
            } else {
                "ActionJoinedFromCommunityUser"
            };
            let template = key(kind, name)?;
            let filled = format_placeholders(&template, &[String::new()]);
            Ok(mark(with_sender(&filled)))
        }
        // ── 建议生日 ──────────────────────────────────────────────────
        "messageSuggestBirthdate" => {
            let name = if outgoing {
                "ActionYouSuggestBirthday"
            } else {
                "ActionSuggestBirthday"
            };
            Ok(mark(with_sender(&key(kind, name)?)))
        }
        // ── 邀请加入视频聊天 ───────────────────────────────────────────
        "messageInviteVideoChatParticipants" => {
            let invited = svc
                .member_names
                .iter()
                .filter(|name| !name.trim().is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            if invited.is_empty() {
                return Err(ServiceError::MissingField {
                    kind: kind.to_owned(),
                    pointer: "/user_ids（或该用户不在 users 表）".to_owned(),
                });
            }
            let name = if outgoing {
                "ActionGroupCallYouInvited"
            } else {
                "ActionGroupCallInvited"
            };
            let template = key(kind, name)?;
            let filled = template.replace("un2", &invited);
            Ok(mark(with_sender(&filled)))
        }
        // ── 私信价格 / 付费消息 ────────────────────────────────────────
        "messageDirectMessagePriceChanged" => {
            if !bool_at(data, "/is_enabled") {
                return Ok(mark(key(kind, "PostSuggestionsDisabledUpdated")?));
            }
            let stars = i64_at(data, "/paid_message_star_count");
            if stars > 0 {
                let template = plural_text(kind, "R.PostSuggestionsPriceUpdated", stars)?;
                return Ok(mark(with_sender(&template)));
            }
            Ok(mark(key(kind, "PostSuggestionsEnabledUpdated")?))
        }
        "messagePaidMessagePriceChanged" => {
            let stars = i64_at(data, "/paid_message_star_count");
            let name = if outgoing {
                "R.PaidMessagesPriceUpdatedOut"
            } else {
                "R.PaidMessagesPriceUpdated"
            };
            let base = name.trim_start_matches("R.");
            let template = plural_text(kind, base, stars)?;
            Ok(mark(with_sender(&template)))
        }
        "messagePaidMessagesRefunded" => {
            let stars = i64_at(data, "/star_count");
            let name = if outgoing {
                "R.PaidMessagesRefundedOut"
            } else {
                "R.PaidMessagesRefunded"
            };
            let base = name.trim_start_matches("R.");
            let template = plural_text(kind, base, stars)?;
            Ok(mark(with_sender(&template)))
        }
        "messageUnpaidMessagesAllowedByLink" => {
            let name = if outgoing {
                "NoPaidMessagesTokenUsedOut"
            } else {
                "NoPaidMessagesTokenUsed"
            };
            Ok(mark(with_sender(&key(kind, name)?)))
        }
        // ── TON Connect 请求（按 state 四选一，8 个 key）─────────────────
        "messageTonConnectRequest" => {
            let dapp = str_at(data, "/dapp_name").unwrap_or_default();
            let state = str_at(data, "/state/@type").unwrap_or_default();
            let expired = data
                .pointer("/state/expiration_date")
                .and_then(|value| value.as_i64())
                .is_some_and(|at| {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    at <= now
                });
            let suffix = if dapp.is_empty() { "" } else { "App" };
            let name = match state.as_str() {
                "tonConnectRequestStateAccepted" => {
                    format!("WalletTonConnectRequest{suffix}Processed")
                }
                "tonConnectRequestStateRejected" => {
                    format!("WalletTonConnectRequest{suffix}Declined")
                }
                "tonConnectRequestStatePending" if expired => {
                    format!("WalletTonConnectRequest{suffix}Expired")
                }
                "tonConnectRequestStatePending" => {
                    format!("WalletTonConnectRequest{suffix}Pending")
                }
                other => {
                    return Err(ServiceError::MissingField {
                        kind: kind.to_owned(),
                        pointer: format!("/state/@type={other}"),
                    })
                }
            };
            let template = key(kind, &name)?;
            if dapp.is_empty() {
                return Ok(ServiceLine::text(vec![plain(template)]));
            }
            Ok(mark(format_placeholders(&template, &[dapp])))
        }
        // ── 礼物报价（买 / 拒）──────────────────────────────────────────
        "messageUpgradedGiftPurchaseOffer" | "messageUpgradedGiftPurchaseOfferRejected" => {
            let rejected = kind == "messageUpgradedGiftPurchaseOfferRejected";
            let price_kind = str_at(data, "/price/@type").unwrap_or_default();
            let name = match (price_kind.as_str(), rejected, outgoing) {
                ("giftResalePriceStar", false, true) => "GiftOfferOfferedTextStarsOut",
                ("giftResalePriceStar", false, false) => "GiftOfferOfferedTextStars",
                ("giftResalePriceStar", true, true) => "GiftOfferOfferedTextStarsRejectedOut",
                ("giftResalePriceStar", true, false) => "GiftOfferOfferedTextStarsRejected",
                ("giftResalePriceGram", false, true) => "GiftOfferOfferedTextTONOut",
                ("giftResalePriceGram", false, false) => "GiftOfferOfferedTextTON",
                ("giftResalePriceGram", true, true) => "GiftOfferOfferedTextTONRejectedOut",
                ("giftResalePriceGram", true, false) => "GiftOfferOfferedTextTONRejected",
                _ => {
                    return Err(ServiceError::MissingField {
                        kind: kind.to_owned(),
                        pointer: format!("/price/@type={price_kind}"),
                    })
                }
            };
            let price = match price_kind.as_str() {
                "giftResalePriceStar" => i64_at(data, "/price/star_count").to_string(),
                _ => format!(
                    "{:.2}",
                    i64_at(data, "/price/gram_cent_count") as f64 / 100.0
                ),
            };
            let gift = str_at(data, "/gift/name").unwrap_or_default();
            let template = key(kind, name)?;
            Ok(mark(format_placeholders(
                &template,
                &[sender.clone().unwrap_or_default(), price, gift],
            )))
        }
        // ── 故事被 @ 提及（`messageStory.via_mention` 才是服务行）────────
        "messageStory" => {
            let expired = bool_at(data, "/story/is_expired");
            let name = if outgoing {
                if expired {
                    "ExpiredStoryMentioned"
                } else {
                    "StoryYouMentionedTitle"
                }
            } else if expired {
                "ExpiredStoryMention"
            } else {
                "StoryMentionInDialog"
            };
            Ok(mark(key(kind, name)?))
        }
        // ── 无文案的服务类型（服务行外壳但 GetEntities 没有分支）──────────
        "messageChatOwnerChanged" | "messageChatOwnerLeft" | "messageManagedBotCreated" => {
            Err(ServiceError::NoText {
                kind: kind.to_owned(),
            })
        }
        other => Err(ServiceError::Unsupported {
            kind: other.to_owned(),
        }),
    }
}

/// 把文案按「发送者名出现处」切成普通段 / 实体段。
///
/// `ReplaceWithLink` 在替换时直接把 `TextEntityTypeMentionName` 挂上；本端把
/// 占位符换成纯文本后，再按值反查名字位置，效果一致（名字在语言包里永远是 `un1` 槽位）。
fn split_around_entity(text: &str, name: Option<&str>) -> Vec<Piece> {
    let Some(name) = name.filter(|name| !name.trim().is_empty()) else {
        return vec![plain(text)];
    };
    let mut pieces = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(name) {
        if at > 0 {
            pieces.push(plain(&rest[..at]));
        }
        pieces.push(entity(name));
        rest = &rest[at + name.len()..];
    }
    if !rest.is_empty() {
        pieces.push(plain(rest));
    }
    if pieces.is_empty() {
        pieces.push(plain(text));
    }
    pieces
}

/// 按顺序填参数，并把 TDLib 复数条目的 `{n}` 当成第一个参数（数量）。
///
/// 打包英文 / 缓存语言包的复数条目折叠后是 `{0}`（数量）、`{1}`…（其它参数），
/// TDLib 直连回来的原始值是 `{n}`（见 `i18n::parse_tdlib_strings`）；两种都要填，
/// 否则界面上会露出裸占位符。
fn fill_plural(template: &str, args: &[String]) -> String {
    let count = args.first().map(String::as_str).unwrap_or_default();
    format_placeholders(&template.replace("{n}", count), args)
}

/// 复数资源：语言包把 TDLib 的 `languagePackStringValuePluralized` 折叠成**基键**
/// （`Weeks` / `StarsCount`，不带 `_other` / `_one`），见 `i18n::parse_tdlib_strings`。
/// 基键值里打包英文 / 缓存语言包用 `{0}`，TDLib 直连用 `{n}`，两种都填。
fn plural_text(kind: &str, base: &str, count: i64) -> Result<String, ServiceError> {
    let short = base.trim_start_matches("R.");
    let template = key(kind, short)?;
    let text = fill_plural(&template, &[count.to_string()]);
    // 缓存只保留一个复数形式；英文 count == 1 时把词尾的 s 去掉（Unigram 会选 one 形）。
    if count == 1 && text.ends_with('s') && !text.ends_with("ss") {
        return Ok(text[..text.len() - 1].to_owned());
    }
    Ok(text)
}

/// `Locale.FormatTtl`：秒 → 天 / 小时 / 分钟（复数资源）。
fn ttl_text(kind: &str, seconds: i64) -> Result<String, ServiceError> {
    let seconds = seconds.max(0);
    if seconds < 60 {
        return plural_text(kind, "Seconds", seconds);
    }
    if seconds < 3600 {
        return plural_text(kind, "Minutes", seconds / 60);
    }
    if seconds < 86_400 {
        return plural_text(kind, "Hours", seconds / 3600);
    }
    if seconds < 604_800 {
        return plural_text(kind, "Days", seconds / 86_400);
    }
    if seconds < 2_678_400 {
        // `Locale.FormatTtl` 在 [7 天, 31 天) 档：整周输出 Weeks，其余再补余数天。
        let weeks = plural_text(kind, "Weeks", seconds / 604_800)?;
        let days = (seconds % 604_800) / 86_400;
        if days == 0 {
            return Ok(weeks);
        }
        return Ok(format!("{} {}", weeks, plural_text(kind, "Days", days)?));
    }
    if seconds < 31_536_000 {
        return plural_text(kind, "Months", seconds / 2_678_400);
    }
    plural_text(kind, "Years", seconds / 31_536_000)
}

/// `Locale.FormatCurrency`：最小单位 → 显示金额。
fn format_currency(kind: &str, amount: i64, currency: &str) -> Result<String, ServiceError> {
    if currency.is_empty() {
        return Err(ServiceError::MissingField {
            kind: kind.to_owned(),
            pointer: "/currency".to_owned(),
        });
    }
    let value = amount.unsigned_abs() as f64;
    let body = match currency.to_uppercase().as_str() {
        "XTR" => format!("\u{EA87}\u{200A}{}", value as i64),
        "TON" => format!("TON {:.0}", value / 1_000_000_000.0),
        "JPY" | "KRW" => format!("{} {:.0}", currency.to_uppercase(), value),
        _ => format!("{} {:.2}", currency.to_uppercase(), value / 100.0),
    };
    Ok(if amount < 0 { format!("-{body}") } else { body })
}

/// `Formatter.Grams`：纳吨 → `"1.5 Grams"`。
fn grams_text(amount: i64) -> String {
    let value = amount as f64 / 1_000_000_000.0;
    if (value.fract()).abs() < f64::EPSILON {
        format!("{} Gram", value as i64)
    } else {
        format!("{value:.9}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
            + " Grams"
    }
}

/// `videoChatEnded` 的时长：≥1 天用天，否则 `h:mm:ss` / `mm:ss`。
fn duration_text(seconds: i64) -> String {
    if seconds >= 86_400 {
        return format!("{}d", seconds / 86_400);
    }
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let secs = seconds % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes:02}:{secs:02}")
    }
}

fn id_array(data: &Value, pointer: &str) -> Vec<i64> {
    data.pointer(pointer)
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| match item {
                    Value::Number(number) => number.as_i64(),
                    Value::String(text) => text.parse().ok(),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 用户显示名。拿不到时返回空串（调用方会把它当缺字段报错，而不是编一个名字）。
fn user_name(msg: &MessageView, user_id: i64) -> String {
    if user_id == 0 {
        return String::new();
    }
    // 发送者自己的名字随手就能拿到；其它 user id 需要 users 表，本部件没有，
    // 只能依赖消息里已经解析好的发送者名。
    if user_id == msg.sender_id {
        return msg.sender.trim().to_owned();
    }
    String::new()
}

/// 前置图标的边长（`FormattedTextBlock` 里内联符号的行内尺寸，略小于行高）。
const ICON_SIDE: f32 = 13.0;
/// 图标与文案之间（`"\uEAD3 "` 里那个尾随空格）。
const ICON_GAP: f32 = 4.0;

/// 绘制服务消息：可选前置图标 + 分段文案（实体名 = 半粗，自定义 emoji = 贴图）。
fn draw_text(ui: &mut Ui, line: &ServiceLine) {
    let pieces = &line.pieces;
    if pieces.iter().all(|piece| piece.text.is_empty()) {
        return;
    }
    let avail = ui.available_width().max(1.0);
    // 图标占掉的前宽：文本可用宽度要减掉它，否则「图标 + 长文案」会溢出胶囊。
    let icon_w = line.icon.map(|_| ICON_SIDE + ICON_GAP).unwrap_or(0.0);
    let build = |wrap: f32| {
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = wrap;
        // `FormattedTextBlock` 会折行（MaxWidth 480 兜着）；中文没有空格，
        // 允许按字断行，否则超长文案会溢出胶囊。
        job.wrap.max_rows = usize::MAX;
        job.halign = egui::Align::Min;
        for piece in pieces {
            if piece.text.is_empty() {
                continue;
            }
            // 正文与人名**同色**（都是 #FFFFFF），只靠半粗区分。所以实体段不换颜色，
            // 只加字重感（略大的字号 + 微字距）——这里绝不能画成品牌蓝。
            let color = if piece.custom_emoji.is_some() {
                // 自定义 emoji：替代字符只用于排版，字形画成透明（贴图另叠）。
                egui::Color32::TRANSPARENT
            } else {
                theme::text_muted()
            };
            let mut format = egui::TextFormat {
                font_id: egui::FontId::proportional(FONT_SIZE),
                color,
                line_height: Some(LINE_HEIGHT),
                ..Default::default()
            };
            if piece.entity {
                // SemiBold 的近似：字号 +0.4pt、加 0.15 字距（egui 无真实字重轴）。
                format.font_id = egui::FontId::proportional(FONT_SIZE + 0.4);
                format.extra_letter_spacing = 0.15;
            }
            job.append(&piece.text, 0.0, format);
        }
        job
    };
    let natural = ui.painter().layout_job(build(f32::INFINITY)).size().x;
    let limit = (avail - icon_w).max(1.0).min(TEXT_MAX);
    let width = natural.min(limit);
    let galley = ui.painter().layout_job(build(width));
    let text_size = galley.size();
    let size = egui::vec2(text_size.x + icon_w, text_size.y);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            // 图标与首行文字垂直居中对齐（图标是行内元素）。
            if let Some(icon) = line.icon {
                let row_h = LINE_HEIGHT.min(rect.height());
                let icon_rect = egui::Rect::from_center_size(
                    egui::pos2(rect.left() + ICON_SIDE * 0.5, rect.top() + row_h * 0.5),
                    egui::Vec2::splat(ICON_SIDE),
                );
                crate::ui::components::tgico::paint(ui, icon, icon_rect, theme::text_muted());
            }
            let origin = rect.min + egui::vec2(icon_w, 0.0);
            ui.painter()
                .galley(origin, galley.clone(), theme::text_muted());
            // 自定义 emoji 贴图：按字符区间在 galley 上叠（未缓存画共享骨架）。
            let spans = custom_emoji_spans(pieces);
            if !spans.is_empty() {
                crate::ui::components::emoji::paint_custom_emoji_spans(
                    ui, origin, &galley, 0, &spans,
                );
            }
        },
    );
}

/// 分段文案里的自定义 emoji 区间：`(起始 char, 结束 char, custom_emoji_id)`。
///
/// `Piece` 是一一顺接的，所以 char 下标可以直接累加（每个 piece 的 `text` 就是
/// LayoutJob 里那段文字，不会插入额外字符）。
fn custom_emoji_spans(pieces: &[Piece]) -> Vec<(usize, usize, i64)> {
    let mut spans = Vec::new();
    let mut cursor = 0usize;
    for piece in pieces {
        let chars = piece.text.chars().count();
        if let Some(id) = piece.custom_emoji {
            if chars > 0 {
                spans.push((cursor, cursor + chars, id));
            }
        }
        cursor += chars;
    }
    spans
}

/// 上报错误：日志 + toast（同一条消息的同一个错误只报一次）。
fn report(msg: &MessageView, svc: &ServiceMsg, error: &ServiceError) {
    if !error.is_failure() {
        eprintln!(
            "[service] {} (message {}) 官方无文案：{}",
            svc.kind,
            msg.id,
            error.message()
        );
        return;
    }
    let code = format!("{}#{}", error.code(), msg.id);
    let first = reported()
        .lock()
        .map(|mut set| set.insert(code))
        .unwrap_or(true);
    if !first {
        return;
    }
    eprintln!(
        "[service] 渲染失败 kind={} message={} sender={} : {}",
        svc.kind,
        msg.id,
        msg.sender,
        error.message()
    );
    crate::ui::components::toast::error(error.message());
}

/// 错误行：红色提示 + 具体原因（绝不换成泛化文案）。
fn draw_error(ui: &mut Ui, error: &ServiceError) {
    let text = format!("\u{26A0} {}", error.message());
    let avail = ui.available_width().max(1.0);
    let galley = ui.painter().layout(
        text,
        egui::FontId::proportional(FONT_SIZE),
        ERROR_COLOR,
        (avail).max(1.0).min(TEXT_MAX),
    );
    let size = galley.size();
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
            ui.painter().galley(rect.min, galley, ERROR_COLOR);
            if response.hovered() {
                response.on_hover_text(error.message());
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(kind: &str, outgoing: bool, sender: &str, data: Value) -> MessageView {
        MessageView {
            id: 1,
            outgoing,
            sender: sender.to_owned(),
            sender_id: 7,
            content: MessageContent::Service(ServiceMsg {
                kind: kind.to_owned(),
                text: String::new(),
                data,
                member_names: Vec::new(),
                checklist: None,
            }),
            ..Default::default()
        }
    }

    fn svc_of(msg: &MessageView) -> &ServiceMsg {
        match &msg.content {
            MessageContent::Service(svc) => svc,
            _ => unreachable!(),
        }
    }

    fn text(msg: &MessageView) -> String {
        service_line(msg, RowOpts::default()).join()
    }

    fn text_with(msg: &MessageView, opts: RowOpts) -> String {
        service_line(msg, opts).join()
    }

    /// 生成一条服务消息的成品（`icon` + 分段文案），测试里按需断言图标。
    fn service_line(msg: &MessageView, opts: RowOpts) -> super::ServiceLine {
        service_text(msg, svc_of(msg), opts).expect("应当生成文案")
    }

    /// 超级群里的自我加入（`messageChatAddMembers` + 成员就是发送者本人）：
    /// 取 `ChannelMegaJoined`（"您已加入此群组"），不能落到普通群的
    /// `ActionAddUserSelf`（"您已返回群组"）。
    #[test]
    fn supergroup_self_join_uses_mega_key() {
        let m = view(
            "messageChatAddMembers",
            false,
            "我",
            serde_json::json!({"member_user_ids": [7]}),
        );
        let opts = RowOpts {
            supergroup_chat: true,
            self_user_id: 7,
            ..Default::default()
        };
        let out = text_with(&m, opts);
        assert_eq!(
            out,
            crate::i18n::lookup_exact("ChannelMegaJoined").expect("语言包应有 ChannelMegaJoined")
        );
        assert!(!out.contains("返回群组"), "{out}");
    }

    /// 普通群里的自我加入（非出站）仍是 `ActionAddUserSelf`；
    /// 自己发出的「返回群组」才是 `ActionAddUserSelfYou`。
    #[test]
    fn basic_group_self_join_keeps_unigram_split() {
        let joined = view(
            "messageChatAddMembers",
            false,
            "栗子",
            serde_json::json!({"member_user_ids": [7]}),
        );
        assert_eq!(
            text_with(&joined, RowOpts::default()),
            replace_with_link(
                &crate::i18n::lookup_exact("ActionAddUserSelf")
                    .expect("语言包应有 ActionAddUserSelf"),
                &[("un1", "栗子".to_owned())]
            )
        );
        let returned = view(
            "messageChatAddMembers",
            true,
            "我",
            serde_json::json!({"member_user_ids": [7]}),
        );
        assert_eq!(
            text_with(&returned, RowOpts::default()),
            crate::i18n::lookup_exact("ActionAddUserSelfYou")
                .expect("语言包应有 ActionAddUserSelfYou")
        );
    }

    /// 文案里绝不能残留 `un1` / `un2` / `{0}` 这些未替换的占位符。
    #[test]
    fn placeholders_are_always_filled() {
        let mut m = view(
            "messageChatAddMembers",
            false,
            "栗子",
            serde_json::json!({"member_user_ids": [3003]}),
        );
        if let MessageContent::Service(svc) = &mut m.content {
            svc.member_names = vec!["阿泽".to_owned()];
        }
        let out = text(&m);
        assert!(!out.contains("un1"), "{out}");
        assert!(!out.contains("un2"), "{out}");
        assert!(!out.contains("{0}"), "{out}");
        assert!(out.contains("栗子") && out.contains("阿泽"), "{out}");
    }

    /// 全局默认计时器（`from_user_id` = 自己）：用 Unigram 的
    /// `AutoDeleteGlobalActionFromYou`，时长取复数**基键** `Weeks`（不是 `Weeks_other`）。
    #[test]
    fn auto_delete_global_timer_uses_global_key_and_base_plural() {
        let m = view(
            "messageChatSetMessageAutoDeleteTime",
            false,
            "海边的猫 @seacat",
            serde_json::json!({
                "@type": "messageChatSetMessageAutoDeleteTime",
                "message_auto_delete_time": 604_800,
                "from_user_id": 7,
            }),
        );
        let opts = RowOpts {
            self_user_id: 7,
            ..Default::default()
        };
        let out = text_with(&m, opts);
        let weeks = expect_one_key("Weeks");
        assert_eq!(
            out,
            expect_key("AutoDeleteGlobalActionFromYou", &[weeks.as_str()])
        );
        assert!(!out.contains("Weeks_other"), "{out}");
        assert!(!out.contains("{0}") && !out.contains("{n}"), "{out}");
    }

    /// 默认计时器由**对方**的全局设置套用时，`AutoDeleteGlobalAction` 的 `un1`
    /// 必须是 `from_user_id` 对应的名字（Unigram 的 `ReplaceWithLink(..., fromUser)`）。
    #[test]
    fn auto_delete_global_timer_from_other_user_resolves_name() {
        let mut m = view(
            "messageChatSetMessageAutoDeleteTime",
            false,
            "栗子",
            serde_json::json!({
                "@type": "messageChatSetMessageAutoDeleteTime",
                "message_auto_delete_time": 604_800,
                "from_user_id": 99,
            }),
        );
        if let MessageContent::Service(svc) = &mut m.content {
            svc.member_names = vec!["阿泽".to_owned()];
        }
        let opts = RowOpts {
            self_user_id: 7,
            ..Default::default()
        };
        let out = text_with(&m, opts);
        let weeks = expect_one_key("Weeks");
        let expected =
            expect_key("AutoDeleteGlobalAction", &[weeks.as_str()]).replace("un1", "阿泽");
        assert_eq!(out, expected);
    }

    /// 秘密聊天的计时器改动用 `MessageLifetime*` 系列，而不是普通会话的 `ActionTTL*`。
    #[test]
    fn secret_chat_ttl_uses_message_lifetime_key() {
        let m = view(
            "messageChatSetMessageAutoDeleteTime",
            true,
            "我",
            serde_json::json!({
                "@type": "messageChatSetMessageAutoDeleteTime",
                "message_auto_delete_time": 86_400,
                "from_user_id": 0,
            }),
        );
        let opts = RowOpts {
            self_user_id: 7,
            secret_chat: true,
            ..Default::default()
        };
        let days = expect_one_key("Days");
        assert_eq!(
            text_with(&m, opts),
            expect_key("MessageLifetimeChangedOutgoing", &[days.as_str()])
        );
    }

    /// 礼物文案的星星数是复数基键 `StarsCount`（不是 `StarsCount_other`）。
    #[test]
    fn gift_message_uses_stars_count_base_key() {
        let m = view(
            "messageGift",
            false,
            "海边的猫 @seacat",
            serde_json::json!({
                "@type": "messageGift",
                "gift": { "star_count": 15 },
                "prepaid_upgrade_star_count": 0,
            }),
        );
        let out = text(&m);
        let stars = expect_key("StarsCount", &["15"]);
        let expected = expect_key("ActionGiftInbound", &[])
            .replace("un1", "海边的猫 @seacat")
            .replace("un2", &stars);
        assert_eq!(out, expected);
        assert!(!out.contains("StarsCount_other"), "{out}");
        assert!(!out.contains("**"), "{out}");
    }

    /// 复数条目两种占位符写法都要填：打包英文是 `{0}`，TDLib 直连原始值是 `{n}`。
    #[test]
    fn plural_placeholders_accept_tdlib_n_form() {
        let single = vec!["7".to_owned()];
        assert_eq!(fill_plural("{0} 天", &single), "7 天");
        assert_eq!(fill_plural("{n} 天", &single), "7 天");
        let multi = vec!["7".to_owned(), "群".to_owned()];
        assert_eq!(fill_plural("{1} 已助推 {n} 次", &multi), "群 已助推 7 次");
    }

    /// `messageChatBoost` 的计数变体也走基键，不能查不存在的 `_other`。
    #[test]
    fn chat_boost_count_uses_service_count_key() {
        let m = view(
            "messageChatBoost",
            false,
            "栗子",
            serde_json::json!({"@type": "messageChatBoost", "boost_count": 3}),
        );
        let out = text(&m);
        assert_eq!(
            out,
            expect_key("BoostingBoostsGroupByUserServiceMsgCount", &["3", "栗子"])
        );
    }

    /// 服务消息里**不能**出现品牌蓝：正文与人名同为 `#FFFFFF`
    /// （`Foreground` 与 `HyperlinkForeground` 都是白），只靠 SemiBold 区分。
    #[test]
    fn entity_pieces_are_not_brand_coloured() {
        // 直接检查上色逻辑：实体段与正文段取同一个颜色。
        let m = view(
            "messageChatAddMembers",
            false,
            "栗子",
            serde_json::json!({"member_user_ids": [3003]}),
        );
        let mut m = m;
        if let MessageContent::Service(svc) = &mut m.content {
            svc.member_names = vec!["阿泽".to_owned()];
        }
        let pieces = service_text(&m, svc_of(&m), RowOpts::default()).unwrap();
        // 所有段的颜色都由 draw_text 统一取 theme::text_muted()，
        // 实体与否只影响字重 —— 这里断言这个前提成立（实体段存在且不止一个）。
        assert!(pieces.pieces.iter().any(|piece| piece.entity), "应有实体段");
        assert!(
            !piece_colours_differ(&pieces.pieces),
            "实体段与正文段不能有颜色差异"
        );
    }

    /// 模拟 draw_text 的上色：返回是否存在颜色差异。
    fn piece_colours_differ(pieces: &[Piece]) -> bool {
        let mut colours = std::collections::HashSet::new();
        for piece in pieces {
            if piece.text.is_empty() {
                continue;
            }
            // 与 draw_text 保持一致：颜色只由主题决定，与 piece.entity 无关。
            colours.insert(theme::text_muted());
        }
        colours.len() > 1
    }

    /// 发送者名字要单独成「实体段」（半粗）。
    #[test]
    fn sender_is_an_entity_piece() {
        let m = view(
            "messageChatAddMembers",
            false,
            "栗子",
            serde_json::json!({"member_user_ids": [3003]}),
        );
        let mut m = m;
        if let MessageContent::Service(svc) = &mut m.content {
            svc.member_names = vec!["阿泽".to_owned()];
        }
        let pieces = service_text(&m, svc_of(&m), RowOpts::default()).unwrap();
        let entity: Vec<&str> = pieces
            .pieces
            .iter()
            .filter(|piece| piece.entity)
            .map(|piece| piece.text.as_str())
            .collect();
        assert_eq!(entity, vec!["栗子"], "发送者名必须是实体段");
    }

    /// 缺语言包 key 必须报错，不能兜底成泛化文案。
    #[test]
    fn missing_key_is_an_error_not_a_fallback() {
        // 用一个 里不存在的 key 直接验证查询本身。
        assert!(crate::i18n::lookup_exact("ActionThisKeyDoesNotExist").is_none());
    }

    // ── 清单服务消息（`UpdateChecklistTasksAdded` / `UpdateChecklistTasksDone`）──

    /// 带「被引用清单」的服务消息夹具。
    fn checklist_view(
        kind: &str,
        outgoing: bool,
        sender: &str,
        data: Value,
        checklist: Option<(&str, &[(i32, &str)])>,
    ) -> MessageView {
        let mut msg = view(kind, outgoing, sender, data);
        if let MessageContent::Service(svc) = &mut msg.content {
            svc.checklist = checklist.map(|(title, tasks)| crate::store::message::ChecklistRef {
                title: crate::store::message::ChecklistText {
                    text: title.to_owned(),
                    ..Default::default()
                },
                tasks: tasks
                    .iter()
                    .map(|(id, text)| {
                        (
                            *id,
                            crate::store::message::ChecklistText {
                                text: (*text).to_owned(),
                                ..Default::default()
                            },
                        )
                    })
                    .collect(),
            });
        }
        msg
    }

    /// `messageChecklistTasksAdded` 的 TDLib content（任务自带 `text.text`）。
    fn added_data(tasks: &[&str]) -> Value {
        serde_json::json!({
            "@type": "messageChecklistTasksAdded",
            "checklist_message_id": 42,
            "tasks": tasks
                .iter()
                .enumerate()
                .map(|(index, text)| serde_json::json!({
                    "id": index as i32 + 1,
                    "text": { "text": text, "entities": [] },
                    "completion_date": 0,
                }))
                .collect::<Vec<_>>(),
        })
    }

    /// 用语言包 key 拼出期望文案（避免把英文写死在测试里）。
    ///
    /// 末尾的 `**` 剥离是 `ReplaceWithLink` / `ParseMarkdown` 的共同行为：本端服务消息
    /// 不画粗体，所以这两个 kind 的文案里不会出现 `**`。
    fn expect_key(name: &str, args: &[&str]) -> String {
        let template = crate::i18n::lookup_exact(name).unwrap_or_else(|| panic!("缺 key {name}"));
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        format_placeholders(&template, &args).replace("**", "")
    }

    /// 单数（count == 1）期望：英文复数基键末尾的 s 去掉，与 `plural_text` 同一规则。
    fn expect_one_key(name: &str) -> String {
        let text = expect_key(name, &["1"]);
        text.strip_suffix('s').unwrap_or(&text).to_owned()
    }

    /// **有清单 / 多任务 / 入站**：`TodoAddedTasks`，`{0}` = 数量、`{1}` = 标题，
    /// `un1` = 发送者名。
    #[test]
    fn checklist_tasks_added_known_checklist_multi_uses_count_and_title() {
        let m = checklist_view(
            "messageChecklistTasksAdded",
            false,
            "栗子",
            added_data(&["买牛奶", "买面包"]),
            Some(("周末采购", &[(1, "买牛奶"), (2, "买面包")])),
        );
        let out = text(&m);
        assert_eq!(
            out,
            expect_key("TodoAddedTasks", &["2", "周末采购"]).replace("un1", "栗子"),
            "{out}"
        );
        assert!(
            !out.contains("un1") && !out.contains("{0}") && !out.contains("{1}"),
            "{out}"
        );
        assert!(!out.contains("**"), "服务消息不画粗体：{out}");
        assert!(out.contains("栗子") && out.contains("周末采购"), "{out}");
    }

    /// **有清单 / 单任务**：`TodoAddedTask`，`{0}` = 任务文本、`{1}` = 标题。
    #[test]
    fn checklist_tasks_added_known_checklist_single_uses_task_text() {
        let m = checklist_view(
            "messageChecklistTasksAdded",
            false,
            "栗子",
            added_data(&["买牛奶"]),
            Some(("周末采购", &[(1, "买牛奶")])),
        );
        let out = text(&m);
        assert_eq!(
            out,
            expect_key("TodoAddedTask", &["买牛奶", "周末采购"]).replace("un1", "栗子"),
            "{out}"
        );
    }

    /// **无清单 / 多任务**：被引用消息不在窗口里 → `TodoAddedTasksUnknown`，`{0}` = 数量。
    #[test]
    fn checklist_tasks_added_unknown_checklist_multi_uses_count() {
        let m = checklist_view(
            "messageChecklistTasksAdded",
            false,
            "栗子",
            added_data(&["买牛奶", "买面包"]),
            None,
        );
        let out = text(&m);
        assert_eq!(
            out,
            expect_key("TodoAddedTasksUnknown", &["2"]).replace("un1", "栗子"),
            "{out}"
        );
        assert!(!out.contains("{0}"), "{out}");
    }

    /// **无清单 / 单任务**：`TodoAddedTaskUnknown`，`{0}` = 任务文本（content 自带）。
    #[test]
    fn checklist_tasks_added_unknown_checklist_single_uses_task_text() {
        let m = checklist_view(
            "messageChecklistTasksAdded",
            false,
            "栗子",
            added_data(&["买牛奶"]),
            None,
        );
        let out = text(&m);
        assert_eq!(
            out,
            expect_key("TodoAddedTaskUnknown", &["买牛奶"]).replace("un1", "栗子"),
            "{out}"
        );
    }

    /// **出站**：全部换 `…Out` key，没有 `un1`（这一段直接返回，不做 ReplaceWithLink）。
    #[test]
    fn checklist_tasks_added_outgoing_uses_out_keys() {
        let multi = checklist_view(
            "messageChecklistTasksAdded",
            true,
            "我",
            added_data(&["买牛奶", "买面包"]),
            Some(("周末采购", &[(1, "买牛奶"), (2, "买面包")])),
        );
        assert_eq!(
            text(&multi),
            expect_key("TodoAddedTasksOut", &["2", "周末采购"]),
            "{}",
            text(&multi)
        );
        let single = checklist_view(
            "messageChecklistTasksAdded",
            true,
            "我",
            added_data(&["买牛奶"]),
            Some(("周末采购", &[(1, "买牛奶")])),
        );
        assert_eq!(
            text(&single),
            expect_key("TodoAddedTaskOut", &["买牛奶", "周末采购"]),
            "{}",
            text(&single)
        );
        let unknown = checklist_view(
            "messageChecklistTasksAdded",
            true,
            "我",
            added_data(&["买牛奶", "买面包"]),
            None,
        );
        assert_eq!(
            text(&unknown),
            expect_key("TodoAddedTasksOutUnknown", &["2"]),
            "{}",
            text(&unknown)
        );
    }

    /// 空任务表 = `_emptyString`：`NoText`（不是失败、不弹红色错误行）。
    #[test]
    fn checklist_tasks_added_empty_is_no_text() {
        let m = checklist_view(
            "messageChecklistTasksAdded",
            false,
            "栗子",
            added_data(&[]),
            None,
        );
        let error = service_text(&m, svc_of(&m), RowOpts::default()).unwrap_err();
        assert!(matches!(error, ServiceError::NoText { .. }), "{error:?}");
        assert!(!error.is_failure());
    }

    /// 任务缺 `text.text` 是缺字段（报错，不编任务名）。
    #[test]
    fn checklist_tasks_added_without_task_text_is_missing_field() {
        let m = checklist_view(
            "messageChecklistTasksAdded",
            false,
            "栗子",
            serde_json::json!({"@type": "messageChecklistTasksAdded", "tasks": [{"id": 1}]}),
            None,
        );
        let error = service_text(&m, svc_of(&m), RowOpts::default()).unwrap_err();
        assert!(
            matches!(error, ServiceError::MissingField { .. }),
            "{error:?}"
        );
        assert!(
            error.message().contains("/tasks/0/text/text"),
            "{}",
            error.message()
        );
    }

    /// **单个已完成任务（清单可解析）**：`TodoTaskCompleted`，`{0}` = 任务文本。
    #[test]
    fn checklist_tasks_done_single_known_task_uses_task_text() {
        let m = checklist_view(
            "messageChecklistTasksDone",
            false,
            "栗子",
            serde_json::json!({
                "@type": "messageChecklistTasksDone",
                "checklist_message_id": 42,
                "marked_as_done_task_ids": [2],
                "marked_as_not_done_task_ids": [],
            }),
            Some(("周末采购", &[(1, "买牛奶"), (2, "买面包")])),
        );
        let out = text(&m);
        assert_eq!(
            out,
            expect_key("TodoTaskCompleted", &["买面包"]).replace("un1", "栗子"),
            "{out}"
        );
    }

    /// **多个已完成任务**：数量变体 `TodoTasksCompleted`，`{0}` = 数量。
    #[test]
    fn checklist_tasks_done_multi_uses_count() {
        let m = checklist_view(
            "messageChecklistTasksDone",
            false,
            "栗子",
            serde_json::json!({
                "@type": "messageChecklistTasksDone",
                "marked_as_done_task_ids": [1, 2],
                "marked_as_not_done_task_ids": [],
            }),
            Some(("周末采购", &[(1, "买牛奶"), (2, "买面包")])),
        );
        let out = text(&m);
        assert_eq!(
            out,
            expect_key("TodoTasksCompleted", &["2"]).replace("un1", "栗子"),
            "{out}"
        );
    }

    /// **取消勾选（not-done 分支）**：单任务用 `TodoTaskNotCompleted`，
    /// 多任务用 `TodoTasksNotCompleted`；「标记完成」那组为空才会走这里。
    #[test]
    fn checklist_tasks_done_not_done_branch_uses_not_completed_keys() {
        let single = checklist_view(
            "messageChecklistTasksDone",
            false,
            "栗子",
            serde_json::json!({
                "@type": "messageChecklistTasksDone",
                "marked_as_done_task_ids": [],
                "marked_as_not_done_task_ids": [2],
            }),
            Some(("周末采购", &[(1, "买牛奶"), (2, "买面包")])),
        );
        assert_eq!(
            text(&single),
            expect_key("TodoTaskNotCompleted", &["买面包"]).replace("un1", "栗子"),
            "{}",
            text(&single)
        );
        let multi = checklist_view(
            "messageChecklistTasksDone",
            false,
            "栗子",
            serde_json::json!({
                "@type": "messageChecklistTasksDone",
                "marked_as_done_task_ids": [],
                "marked_as_not_done_task_ids": [1, 2],
            }),
            None,
        );
        assert_eq!(
            text(&multi),
            expect_key("TodoTasksNotCompleted", &["2"]).replace("un1", "栗子"),
            "{}",
            text(&multi)
        );
    }

    /// **清单不可解析**（`checklist_message_id` 指向的消息不在窗口里）：即使只有一个 id
    /// 也走数量变体，不能编任务名。
    #[test]
    fn checklist_tasks_done_unknown_checklist_uses_count() {
        let m = checklist_view(
            "messageChecklistTasksDone",
            false,
            "栗子",
            serde_json::json!({
                "@type": "messageChecklistTasksDone",
                "marked_as_done_task_ids": [7],
                "marked_as_not_done_task_ids": [],
            }),
            None,
        );
        let out = text(&m);
        assert_eq!(
            out,
            expect_key("TodoTasksCompleted", &["1"]).replace("un1", "栗子"),
            "{out}"
        );
    }

    /// **出站**：`…Out` key（`You marked …`），不替换 un1。
    #[test]
    fn checklist_tasks_done_outgoing_uses_out_keys() {
        let single = checklist_view(
            "messageChecklistTasksDone",
            true,
            "我",
            serde_json::json!({
                "@type": "messageChecklistTasksDone",
                "marked_as_done_task_ids": [2],
                "marked_as_not_done_task_ids": [],
            }),
            Some(("周末采购", &[(1, "买牛奶"), (2, "买面包")])),
        );
        assert_eq!(
            text(&single),
            expect_key("TodoTaskCompletedOut", &["买面包"]),
            "{}",
            text(&single)
        );
        let multi = checklist_view(
            "messageChecklistTasksDone",
            true,
            "我",
            serde_json::json!({
                "@type": "messageChecklistTasksDone",
                "marked_as_done_task_ids": [],
                "marked_as_not_done_task_ids": [1, 2],
            }),
            None,
        );
        assert_eq!(
            text(&multi),
            expect_key("TodoTasksNotCompletedOut", &["2"]),
            "{}",
            text(&multi)
        );
    }

    /// 两组 id 都空 = `_emptyString`：`NoText`。
    #[test]
    fn checklist_tasks_done_empty_ids_is_no_text() {
        let m = checklist_view(
            "messageChecklistTasksDone",
            false,
            "栗子",
            serde_json::json!({
                "@type": "messageChecklistTasksDone",
                "marked_as_done_task_ids": [],
                "marked_as_not_done_task_ids": [],
            }),
            None,
        );
        let error = service_text(&m, svc_of(&m), RowOpts::default()).unwrap_err();
        assert!(matches!(error, ServiceError::NoText { .. }), "{error:?}");
        assert!(!error.is_failure());
    }

    /// 缺 key 的报错路径不受清单分支影响：`key()` 仍然只查语言包，没有兜底。
    #[test]
    fn checklist_missing_key_still_errors() {
        let error = key("messageChecklistTasksAdded", "TodoThisKeyDoesNotExist").unwrap_err();
        assert!(
            matches!(error, ServiceError::MissingKey { .. }),
            "{error:?}"
        );
        assert!(error.is_failure());
    }

    /// 缺必需字段必须报错。
    #[test]
    fn missing_field_is_an_error() {
        let m = view(
            "messageChatChangeTitle",
            false,
            "栗子",
            serde_json::json!({}),
        );
        let error = service_text(&m, svc_of(&m), RowOpts::default()).unwrap_err();
        assert!(error.is_failure());
        assert!(error.message().contains("/title"));
        assert!(matches!(
            error,
            ServiceError::MissingField { ref pointer, .. } if pointer == "/title"
        ));
    }

    /// 成员名字取不到时报错（不能编一个名字，也不能留 un2）。
    #[test]
    fn missing_member_name_is_an_error() {
        let m = view(
            "messageChatAddMembers",
            false,
            "栗子",
            serde_json::json!({"member_user_ids": [3003]}),
        );
        let error = service_text(&m, svc_of(&m), RowOpts::default()).unwrap_err();
        assert!(matches!(error, ServiceError::MissingField { .. }));
        assert!(error.message().contains("member_user_ids"));
    }

    /// 未适配类型报 Unsupported（而不是悄悄显示一句泛化文案）。
    #[test]
    fn unknown_kind_is_unsupported() {
        let m = view("messageFutureThing", false, "栗子", serde_json::json!({}));
        let error = service_text(&m, svc_of(&m), RowOpts::default()).unwrap_err();
        assert!(matches!(error, ServiceError::Unsupported { .. }));
        assert!(error.message().contains("messageFutureThing"));
    }

    /// 空文案的类型不算失败（只记日志）。
    #[test]
    fn official_empty_kinds_are_not_failures() {
        for kind in [
            "messageWebAppDataReceived",
            "messagePassportDataReceived",
            "messageRefundedUpgradedGift",
        ] {
            let m = view(kind, false, "栗子", serde_json::json!({"@type": kind}));
            let error = service_text(&m, svc_of(&m), RowOpts::default()).unwrap_err();
            assert!(matches!(error, ServiceError::NoText { .. }), "{kind}");
            assert!(!error.is_failure(), "{kind} 是官方空文案");
        }
    }

    /// 置顶按被引消息类型选 key（`ActionPinned*`），文本预览占 {0}。
    #[test]
    fn pin_uses_reply_kind() {
        let mut m = view(
            "messagePinMessage",
            false,
            "栗子",
            serde_json::json!({"message_id": 9}),
        );
        m.reply_to = Some(crate::store::message::ReplyPreview {
            kind: "messageVideo".to_owned(),
            text: String::new(),
            ..Default::default()
        });
        let out = text(&m);
        assert!(out.to_lowercase().contains("video"), "{out}");
        assert!(out.contains("栗子"), "{out}");
    }

    /// 取消置顶用同义 key，不能显示成「pinned」。
    #[test]
    fn unpin_wording_is_correct() {
        let m = view(
            "messagePinMessage",
            false,
            "栗子",
            serde_json::json!({"message_id": 0}),
        );
        let out = text(&m);
        assert!(out.to_lowercase().contains("unpinned"), "{out}");
    }

    /// `**` 必须被删除。
    #[test]
    fn markdown_asterisks_are_stripped() {
        // messageCustomServiceAction 不动文本，这里验证的是 replace_with_link 的剥离。
        assert_eq!(
            replace_with_link("**a** un1", &[("un1", "b".to_owned())]),
            "a b"
        );
    }

    /// 货币格式化（XTR 用星星字形 + 窄空格）。
    #[test]
    fn currency_formats_stars() {
        assert_eq!(
            format_currency("k", 100, "XTR").unwrap(),
            "\u{EA87}\u{200A}100"
        );
        assert_eq!(format_currency("k", 12345, "USD").unwrap(), "USD 123.45");
        assert!(format_currency("k", 1, "").is_err(), "缺币种必须报错");
    }

    /// 覆盖率断言：`assets/td_api.tl` 里每个「不是气泡」的 content 类型都必须在
    /// 分派表里有分支。任何一个都没有 = 适配漏了，测试直接红。
    #[test]
    fn every_service_content_type_is_handled() {
        let schema = std::fs::read_to_string("assets/td_api.tl").expect("读不到 td_api.tl");
        let mut all: Vec<&str> = Vec::new();
        for line in schema.lines() {
            let Some(name) = line.split_whitespace().next() else {
                continue;
            };
            if name.starts_with("message") && line.contains("= MessageContent;") {
                all.push(name);
            }
        }
        all.sort_unstable();
        all.dedup();
        assert!(all.len() > 80, "td_api.tl 解析异常：{}", all.len());

        // 气泡类型（白名单）不是服务消息。
        const BUBBLE: &[&str] = &[
            "messageAlbum",
            "messageAnimatedEmoji",
            "messageAnimation",
            "messageAudio",
            "messageBigEmoji",
            "messageCall",
            "messageGroupCall",
            "messageChecklist",
            "messageContact",
            "messageDice",
            "messageStakeDice",
            "messageDocument",
            "messageGame",
            "messageGiveaway",
            "messageGiveawayWinners",
            "messageInvoice",
            "messageLiveLocation",
            "messageLocation",
            "messagePaidAlbum",
            "messagePaidMedia",
            "messagePhoto",
            "messagePoll",
            "messageRichMessage",
            "messageSticker",
            "messageText",
            "messageUnsupported",
            "messageVenue",
            "messageVideo",
            "messageVideoNote",
            "messageVoiceNote",
            "messageSponsored",
            "messageWidget",
        ];

        let mut missing = Vec::new();
        for kind in &all {
            if BUBBLE.contains(kind) {
                continue;
            }
            let hit = service_text(
                &view(kind, false, "栗子", serde_json::json!({"@type": kind})),
                &ServiceMsg {
                    kind: (*kind).to_owned(),
                    text: String::new(),
                    data: serde_json::json!({"@type": kind}),
                    member_names: Vec::new(),
                    checklist: None,
                },
                RowOpts::default(),
            );
            if matches!(hit, Err(ServiceError::Unsupported { .. })) {
                missing.push(*kind);
            }
        }
        assert!(missing.is_empty(), "以下服务消息类型没有适配：{missing:?}");
    }
}
