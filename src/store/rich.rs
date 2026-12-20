//! 富文本消息（TDLib `messageRichMessage`）的数据模型与 JSON 解析。
//!
//! TDLib 把富消息描述成 `RichMessage { blocks: [pageBlock*], is_rtl, is_full }`，
//! `PageBlock` 与 instant view 页面共用同一个枚举（36 个变体），`RichText` 有 31 个变体。
//!
//! 本模块只做「TDLib JSON → 视图模型」，不做任何绘制；绘制在
//! `crate::ui::pages::message::rich`。两者以 [RichMessage] / [RichBlock] / [RichText] 为契约。
//!
//! # 为什么要在 store 层解析成结构体
//!
//! 1. 原始 JSON 层级很深（`block → list item → block → richTexts → …`），每个块都靠
//!    `pointer()` 现取会让绘制代码到处是魔法字符串；解析一次后 UI 只面对强类型。
//! 2. 深度护栏必须集中：接收侧 schema **不保证**深度上限（`rich_message_depth_max`
//!    只约束发送端），恶意/畸形 JSON 可以让递归解析栈溢出。这里按
//!    [MAX_BLOCK_DEPTH] / [MAX_TEXT_DEPTH] 截断。
//! 3. 聊天列表 / 引用 / 搜索只需要纯文本摘要，[RichMessage::plain_text] 一次算好。
//!
//! # 的差异
//!
//! - 未识别的 `pageBlock*` / `richText*` 不丢整条消息：降级成 [RichBlock::Unsupported]
//!   （不占可见空间）或 [RichText::Unsupported]（渲染为空串），与 TDLib 的
//!   `pageBlockUnsupported` 语义一致。
//! - `richTextIcon` 是 instant view 专用的文内图标，富消息不会下发；按不支持处理。
//! - 媒体只保留「显示所需的句柄」：缩略图走 [AvatarPhoto]，整份文件走 file_id +
//!   已落盘路径，播放/查看器在 UI 层按需解析（`media_cache::resolve_local`）。

use std::path::PathBuf;

use serde_json::Value;

use super::models::{int_at, local_path_from_file, AvatarPhoto, ButtonLabel, InlineKeyboardButton};

/// 块嵌套深度上限（collage / details / blockQuote / embeddedPost / list item 递归）。
pub const MAX_BLOCK_DEPTH: usize = 16;
/// 富文本递归深度上限（样式 / 实体 / 锚点都是 `text: Box<RichText>`）。
pub const MAX_TEXT_DEPTH: usize = 32;

// ───────────────────────────── 消息 ─────────────────────────────

/// 一条富文本消息的全部内容。
#[derive(Debug, Clone, Default)]
pub struct RichMessage {
    pub blocks: Vec<RichBlock>,
    /// 整体右到左（TDLib `is_rtl`）。
    pub is_rtl: bool,
    /// false 表示这是截断版，需要 `getFullRichMessage` 补全（见 ui 层）。
    pub is_full: bool,
}

impl RichMessage {
    /// 解析 TDLib 的 `richMessage` 对象（即 `messageRichMessage.message`）。
    pub fn from_json(value: &Value) -> Self {
        let blocks = value
            .get("blocks")
            .and_then(Value::as_array)
            .map(|blocks| {
                blocks
                    .iter()
                    .map(|block| RichBlock::from_json(block, 0))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            blocks,
            is_rtl: value
                .get("is_rtl")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            // 缺字段时按「完整」处理：少一次补全请求，也不会卡在骨架屏。
            is_full: value
                .get("is_full")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        }
    }

    /// 纯文本摘要：按块顺序拼可见文字（媒体用 caption / 文件名兜底）。
    ///
    /// 聊天列表预览、回复引用、搜索结果、置顶栏都消费它；调用方自己截断长度。
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        push_blocks_text(&self.blocks, &mut out);
        out.trim().to_owned()
    }

    /// 没有可见内容（全空段落 / 只有锚点）：气泡可以整个不画。
    pub fn is_visually_empty(&self) -> bool {
        self.blocks.iter().all(RichBlock::is_visually_empty)
    }
}

// ───────────────────────────── 富文本 ─────────────────────────────

/// 内联样式（9 个 `text: Box<RichText>` 的样式变体里富消息会出现的 9 种）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RichStyle {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Spoiler,
    Subscript,
    Superscript,
    /// `<mark>`：高亮底纹。
    Marked,
    /// 等宽 / 固定宽度（`<code>`）。
    Fixed,
}

/// 链接类实体：视觉上都是「主题色 + 可点」，行为不同。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RichLinkKind {
    Url,
    Mention,
    Hashtag,
    Cashtag,
    BotCommand,
    BankCard,
    TonAddress,
    Email,
    Phone,
}

/// 富文本节点。树的形状与 TDLib `RichText` 一致，渲染层再拍平成 span 序列。
#[derive(Debug, Clone)]
pub enum RichText {
    Plain(String),
    /// `richTexts`：顺序拼接。
    Concat(Vec<RichText>),
    /// 带一个内联样式，递归包住内层。
    Styled(RichStyle, Box<RichText>),
    /// 链接类实体；`payload` 是 url / 用户名 / 号码等原始值。
    Link {
        kind: RichLinkKind,
        text: Box<RichText>,
        payload: String,
    },
    /// `richTextMentionName`：按 user id 的提及。
    MentionName {
        text: Box<RichText>,
        user_id: i64,
    },
    /// 自定义 emoji：只有 id + 替代文本。
    CustomEmoji {
        id: i64,
        alt: String,
    },
    /// LaTeX 公式源码。
    Math(String),
    /// 文内按钮（`richTextButton`）。
    Button(InlineKeyboardButton),
    /// 锚点定义：不可见。
    Anchor(String),
    /// 引用定义（脚注挂点），可见部分是内层文本。
    Reference {
        name: String,
        text: Box<RichText>,
    },
    /// 页内锚点链接。
    AnchorLink {
        text: Box<RichText>,
        anchor: String,
        url: String,
    },
    /// 引用链接（脚注跳转）。
    ReferenceLink {
        text: Box<RichText>,
        reference: String,
        url: String,
    },
    /// 时间戳；`unix_time == 0` 时保持原文。
    DateTime {
        text: Box<RichText>,
        unix_time: i64,
        relative: bool,
        has_formatting: bool,
    },
    /// 差分高亮：`text` 是改后的文本（`old_text` 只用于对比展示）。
    Diff {
        text: Box<RichText>,
        old_text: Box<RichText>,
    },
    /// 不认识的变体：渲染为空串，不 panic。
    Unsupported,
}

impl Default for RichText {
    fn default() -> Self {
        Self::Plain(String::new())
    }
}

impl RichText {
    /// 解析 TDLib `RichText` 对象（`@type` 缺失 / 未知都降级为 [RichText::Unsupported]）。
    pub fn from_json(value: &Value, depth: usize) -> Self {
        if depth > MAX_TEXT_DEPTH {
            return Self::Unsupported;
        }
        let kind = value
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        // 绝大多数变体都是 `text: Box<RichText>`，统一取内层。
        let inner = |value: &Value| {
            Box::new(Self::from_json(
                value.get("text").unwrap_or(&Value::Null),
                depth + 1,
            ))
        };
        let styled = |style: RichStyle, value: &Value| Self::Styled(style, inner(value));
        match kind {
            "richTextPlain" => Self::Plain(str_at(value, "text")),
            "richTexts" => Self::Concat(
                value
                    .get("texts")
                    .and_then(Value::as_array)
                    .map(|texts| {
                        texts
                            .iter()
                            .map(|text| Self::from_json(text, depth + 1))
                            .collect()
                    })
                    .unwrap_or_default(),
            ),
            "richTextBold" => styled(RichStyle::Bold, value),
            "richTextItalic" => styled(RichStyle::Italic, value),
            "richTextUnderline" => styled(RichStyle::Underline, value),
            "richTextStrikethrough" => styled(RichStyle::Strikethrough, value),
            "richTextSpoiler" => styled(RichStyle::Spoiler, value),
            "richTextMarked" => styled(RichStyle::Marked, value),
            "richTextFixed" => styled(RichStyle::Fixed, value),
            "richTextSubscript" => styled(RichStyle::Subscript, value),
            "richTextSuperscript" => styled(RichStyle::Superscript, value),
            "richTextUrl" => Self::Link {
                kind: RichLinkKind::Url,
                text: inner(value),
                payload: str_at(value, "url"),
            },
            "richTextMention" => Self::Link {
                kind: RichLinkKind::Mention,
                text: inner(value),
                payload: str_at(value, "username"),
            },
            "richTextHashtag" => Self::Link {
                kind: RichLinkKind::Hashtag,
                text: inner(value),
                payload: str_at(value, "hashtag"),
            },
            "richTextCashtag" => Self::Link {
                kind: RichLinkKind::Cashtag,
                text: inner(value),
                payload: str_at(value, "cashtag"),
            },
            "richTextBotCommand" => Self::Link {
                kind: RichLinkKind::BotCommand,
                text: inner(value),
                payload: str_at(value, "bot_command"),
            },
            "richTextBankCardNumber" => Self::Link {
                kind: RichLinkKind::BankCard,
                text: inner(value),
                payload: str_at(value, "bank_card_number"),
            },
            "richTextTonAddress" => Self::Link {
                kind: RichLinkKind::TonAddress,
                text: inner(value),
                payload: str_at(value, "address"),
            },
            "richTextEmailAddress" => Self::Link {
                kind: RichLinkKind::Email,
                text: inner(value),
                payload: str_at(value, "email_address"),
            },
            "richTextPhoneNumber" => Self::Link {
                kind: RichLinkKind::Phone,
                text: inner(value),
                payload: str_at(value, "phone_number"),
            },
            "richTextMentionName" => Self::MentionName {
                text: inner(value),
                user_id: int_at(value, "/user_id").unwrap_or(0),
            },
            "richTextCustomEmoji" => Self::CustomEmoji {
                id: int_at(value, "/custom_emoji_id").unwrap_or(0),
                alt: str_at(value, "alternative_text"),
            },
            "richTextMathematicalExpression" => Self::Math(str_at(value, "expression")),
            "richTextButton" => Self::Button(parse_rich_button(value.get("button"))),
            "richTextAnchor" => Self::Anchor(str_at(value, "name")),
            "richTextReference" => Self::Reference {
                name: str_at(value, "name"),
                text: inner(value),
            },
            "richTextAnchorLink" => Self::AnchorLink {
                text: inner(value),
                anchor: str_at(value, "anchor_name"),
                url: str_at(value, "url"),
            },
            "richTextReferenceLink" => Self::ReferenceLink {
                text: inner(value),
                reference: str_at(value, "reference_name"),
                url: str_at(value, "url"),
            },
            "richTextDateTime" => Self::DateTime {
                text: inner(value),
                unix_time: int_at(value, "/unix_time").unwrap_or(0),
                relative: value
                    .pointer("/formatting_type/@type")
                    .and_then(Value::as_str)
                    == Some("dateTimeFormattingTypeRelative"),
                has_formatting: value.get("formatting_type").is_some(),
            },
            "richTextDiff" => Self::Diff {
                text: inner(value),
                old_text: Box::new(Self::from_json(
                    value.get("old_text").unwrap_or(&Value::Null),
                    depth + 1,
                )),
            },
            _ => Self::Unsupported,
        }
    }

    /// 拍平成纯文本：自定义 emoji 用替代文本，公式用源码，按钮用按钮文字。
    pub fn plain(&self) -> String {
        let mut out = String::new();
        self.push_plain(&mut out);
        out
    }

    fn push_plain(&self, out: &mut String) {
        match self {
            Self::Plain(text) => out.push_str(text),
            Self::Concat(texts) => {
                for text in texts {
                    text.push_plain(out);
                }
            }
            Self::Styled(_, text) | Self::MentionName { text, .. } => text.push_plain(out),
            Self::Link { text, .. }
            | Self::AnchorLink { text, .. }
            | Self::ReferenceLink { text, .. } => text.push_plain(out),
            Self::Reference { text, .. } => text.push_plain(out),
            Self::Diff { text, .. } => text.push_plain(out),
            Self::DateTime { text, .. } => text.push_plain(out),
            Self::CustomEmoji { alt, .. } => out.push_str(alt),
            Self::Math(expression) => out.push_str(expression),
            Self::Button(button) => out.push_str(&button.text),
            Self::Anchor(_) | Self::Unsupported => {}
        }
    }

    /// 没有任何可见（或可点击）内容。
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Plain(text) => text.is_empty(),
            Self::Concat(texts) => texts.iter().all(Self::is_empty),
            Self::Styled(_, text) | Self::MentionName { text, .. } => text.is_empty(),
            Self::Link { text, .. }
            | Self::AnchorLink { text, .. }
            | Self::ReferenceLink { text, .. }
            | Self::Reference { text, .. }
            | Self::Diff { text, .. }
            | Self::DateTime { text, .. } => text.is_empty(),
            Self::CustomEmoji { alt, .. } => alt.is_empty(),
            Self::Math(expression) => expression.is_empty(),
            Self::Button(button) => button.text.is_empty(),
            Self::Anchor(_) | Self::Unsupported => true,
        }
    }
}

// ───────────────────────────── 块 ─────────────────────────────

/// 媒体说明（`PageBlockCaption`）：正文 + 来源署名。
#[derive(Debug, Clone, Default)]
pub struct RichCaption {
    pub text: RichText,
    pub credit: RichText,
}

impl RichCaption {
    fn from_json(value: Option<&Value>) -> Self {
        let Some(value) = value else {
            return Self::default();
        };
        Self {
            text: RichText::from_json(value.get("text").unwrap_or(&Value::Null), 0),
            credit: RichText::from_json(value.get("credit").unwrap_or(&Value::Null), 0),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.credit.is_empty()
    }
}

/// 水平对齐（表格单元格 / 按钮行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RichAlign {
    Left,
    Center,
    Right,
    /// 撑满可用宽度（缺省：Grid 星号列）。
    ///
    /// TDLib 的 `pageBlockButtonRow.align` 经常整体缺省，此时默认按撑满处理：
    /// 每个按钮占一个星号列、整行铺满。表格单元格不会出现这个值。
    Stretch,
}

/// 垂直对齐（表格单元格）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RichVAlign {
    Top,
    Middle,
    Bottom,
}

/// 列表项（`pageBlockListItem`）。
#[derive(Debug, Clone)]
pub struct RichListItem {
    /// 后端算好的编号 / 项目符号（有序列表是 `"1."`，无序是 `"•"`，任务列表可能为空）。
    pub label: String,
    /// 编号样式：`a` / `A` / `i` / `I` / `1` / 空（空 = 无序）。
    pub list_type: String,
    /// 序号；无序列表为 0。
    pub value: i32,
    pub has_checkbox: bool,
    pub is_checked: bool,
    pub blocks: Vec<RichBlock>,
}

/// 列表块（`pageBlockList`）。
#[derive(Debug, Clone, Default)]
pub struct RichList {
    pub items: Vec<RichListItem>,
}

/// 表格单元格（`pageBlockTableCell`）。
#[derive(Debug, Clone)]
pub struct RichTableCell {
    /// `None` = 被左侧/上方单元格合并占用，不绘制。
    pub text: Option<RichText>,
    pub is_header: bool,
    pub colspan: i32,
    pub rowspan: i32,
    pub align: RichAlign,
    pub valign: RichVAlign,
}

/// 表格块（`pageBlockTable`）。
#[derive(Debug, Clone, Default)]
pub struct RichTable {
    /// 表格标题（注意：这里是裸 `RichText`，不是 `PageBlockCaption`）。
    pub caption: RichText,
    /// 二维单元格数组；合并靠 `colspan` / `rowspan`，渲染时自行铺格。
    pub cells: Vec<Vec<RichTableCell>>,
    pub is_bordered: bool,
    pub is_striped: bool,
    pub is_compact: bool,
}

/// 图片（`pageBlockPhoto`）。
#[derive(Debug, Clone, Default)]
pub struct RichPhoto {
    /// 显示用缩略图（长边 ≥ 640 的最小档）。
    pub thumb: Option<AvatarPhoto>,
    /// 查看器用大图（长边 ≥ 1600 的最小档）。
    pub full: Option<AvatarPhoto>,
    pub width: i32,
    pub height: i32,
    pub spoiler: bool,
    /// 仅 instant view：点击跳转目标。
    pub url: String,
    pub caption: RichCaption,
}

/// 视频 / 动图（`pageBlockVideo` / `pageBlockAnimation` 共用）。
#[derive(Debug, Clone, Default)]
pub struct RichVideo {
    /// 封面（视频 `thumbnail`，动图同）。
    pub cover: Option<AvatarPhoto>,
    pub width: i32,
    pub height: i32,
    pub duration: i32,
    /// 整份文件 id（播放 / 下载）。
    pub file_id: i32,
    /// 已完整落盘的本地路径（解析时的快照，渲染时再用 `media_cache` 刷新）。
    pub local_path: Option<PathBuf>,
    pub file_name: String,
    pub file_size: i64,
    pub mime_type: String,
    pub supports_streaming: bool,
    pub spoiler: bool,
    pub autoplay: bool,
    pub looped: bool,
    /// true = 动图（GIF / 无声循环），UI 上不显示时长角标。
    pub animation: bool,
    pub caption: RichCaption,
}

/// 音频（`pageBlockAudio`）。
#[derive(Debug, Clone, Default)]
pub struct RichAudio {
    pub title: String,
    pub performer: String,
    pub duration: i32,
    pub file_id: i32,
    pub local_path: Option<PathBuf>,
    /// 音频文件字节数（`audio.audio.size`）：资料页音乐列表边下边播按它算缓冲进度。
    pub file_size: i64,
    /// 专辑封面（`audio.album_cover_thumbnail`）：卡片左侧方块有图就画真图。
    pub cover: Option<AvatarPhoto>,
    pub caption: RichCaption,
}

/// 语音条（`pageBlockVoiceNote`）。
#[derive(Debug, Clone, Default)]
pub struct RichVoice {
    pub duration: i32,
    /// 波形采样（0..31），空表示没有波形。
    pub waveform: Vec<u8>,
    pub file_id: i32,
    pub local_path: Option<PathBuf>,
    /// 语音整份文件字节数（`voiceNote.voice.size` / `expected_size`）。
    /// 流式播放必须有总大小，否则 `MediaSession::tdlib` 会直接报文件信息不完整。
    pub file_size: i64,
    pub caption: RichCaption,
}

/// 普通文件（`pageBlockDocument`）。
#[derive(Debug, Clone, Default)]
pub struct RichDocument {
    pub file_name: String,
    pub mime_type: String,
    pub file_size: i64,
    pub file_id: i32,
    pub local_path: Option<PathBuf>,
    /// 文件缩略图（`document.thumbnail`）：图片类文件的卡片左侧小格画真图。
    pub thumb: Option<AvatarPhoto>,
    pub caption: RichCaption,
}

/// 地图（`pageBlockMap`）。
#[derive(Debug, Clone, Default)]
pub struct RichMap {
    pub latitude: f64,
    pub longitude: f64,
    pub zoom: i32,
    pub width: i32,
    pub height: i32,
    pub caption: RichCaption,
}

/// 相关文章（`pageBlockRelatedArticles.articles[]`）。
#[derive(Debug, Clone, Default)]
pub struct RichRelatedArticle {
    pub url: String,
    pub title: String,
    pub description: String,
    pub photo: Option<AvatarPhoto>,
    pub author: String,
    pub publish_date: i32,
}

/// 一个块。
#[derive(Debug, Clone)]
pub enum RichBlock {
    // ── 文本 / 内联 ──
    Paragraph(RichText),
    /// `pageBlockSectionHeading`：`size` 1..6，1 最大。
    SectionHeading {
        size: i32,
        text: RichText,
    },
    /// `pageBlockHeader`（instant view 一级标题）。
    Header(RichText),
    Subheader(RichText),
    Title(RichText),
    Subtitle(RichText),
    /// 眉题（标题上方的小字）。
    Kicker(RichText),
    Footer(RichText),
    /// 「Thinking…」占位（AI 生成中的 pending 富消息）。
    Thinking(RichText),
    /// LaTeX 公式源码（`pageBlockMathematicalExpression`）。
    Math(String),
    Preformatted {
        text: RichText,
        language: String,
    },
    /// `pageBlockPullQuote`：居中大字引言。
    PullQuote {
        text: RichText,
        credit: RichText,
    },
    /// `pageBlockBlockQuote`：引用内含**块数组**。
    BlockQuote {
        blocks: Vec<RichBlock>,
        credit: RichText,
    },
    /// `pageBlockExpandableBlockQuote`：引用内含**一段富文本** + 署名。
    ExpandableQuote {
        text: RichText,
        credit: RichText,
    },

    // ── 容器 ──
    List(RichList),
    Details {
        header: RichText,
        blocks: Vec<RichBlock>,
        is_open: bool,
    },
    Table(RichTable),
    Divider,
    /// 不可见锚点（URL `#name` 跳转目标）。
    Anchor(String),
    ButtonRow {
        buttons: Vec<InlineKeyboardButton>,
        align: RichAlign,
    },

    // ── 媒体 ──
    Photo(RichPhoto),
    /// 拼贴：内部块通常是 photo/video，按网格排。
    Collage {
        blocks: Vec<RichBlock>,
        caption: RichCaption,
    },
    /// 幻灯片：一次只显示一张，可左右切换。
    Slideshow {
        blocks: Vec<RichBlock>,
        caption: RichCaption,
    },
    Video(RichVideo),
    Animation(RichVideo),
    Audio(RichAudio),
    VoiceNote(RichVoice),
    Document(RichDocument),
    /// 封面：只包一个块（通常是 photo / video）。
    Cover(Box<RichBlock>),
    Map(RichMap),
    Embedded {
        url: String,
        html: String,
        poster: Option<AvatarPhoto>,
        width: i32,
        height: i32,
        is_full_width: bool,
        allow_scrolling: bool,
        caption: RichCaption,
    },
    EmbeddedPost {
        url: String,
        author: String,
        author_photo: Option<AvatarPhoto>,
        date: i32,
        blocks: Vec<RichBlock>,
        caption: RichCaption,
    },
    ChatLink {
        title: String,
        photo: Option<AvatarPhoto>,
        accent_color_id: i32,
        username: String,
    },
    RelatedArticles {
        header: RichText,
        articles: Vec<RichRelatedArticle>,
    },
    AuthorDate {
        author: RichText,
        publish_date: i32,
    },

    /// 不认识的块（`pageBlockUnsupported` 或新版本新增）：不占可见空间。
    Unsupported(String),
}

impl Default for RichBlock {
    fn default() -> Self {
        Self::Unsupported(String::new())
    }
}

impl RichBlock {
    /// 解析一个 `pageBlock*` 对象。
    pub fn from_json(value: &Value, depth: usize) -> Self {
        if depth > MAX_BLOCK_DEPTH {
            return Self::Unsupported("@depth".to_owned());
        }
        let kind = value
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let text = |key: &str| RichText::from_json(value.get(key).unwrap_or(&Value::Null), 0);
        let blocks = |key: &str| -> Vec<RichBlock> {
            value
                .get(key)
                .and_then(Value::as_array)
                .map(|blocks| {
                    blocks
                        .iter()
                        .map(|block| Self::from_json(block, depth + 1))
                        .collect()
                })
                .unwrap_or_default()
        };
        match kind {
            "pageBlockParagraph" => Self::Paragraph(text("text")),
            "pageBlockSectionHeading" => Self::SectionHeading {
                size: int_at(value, "/size").unwrap_or(1) as i32,
                text: text("text"),
            },
            "pageBlockHeader" => Self::Header(text("header")),
            "pageBlockSubheader" => Self::Subheader(text("subheader")),
            "pageBlockTitle" => Self::Title(text("title")),
            "pageBlockSubtitle" => Self::Subtitle(text("subtitle")),
            "pageBlockKicker" => Self::Kicker(text("kicker")),
            "pageBlockFooter" => Self::Footer(text("footer")),
            "pageBlockThinking" => Self::Thinking(text("text")),
            "pageBlockMathematicalExpression" => Self::Math(str_at(value, "expression")),
            "pageBlockPreformatted" => Self::Preformatted {
                text: text("text"),
                language: str_at(value, "language"),
            },
            "pageBlockPullQuote" => Self::PullQuote {
                text: text("text"),
                credit: text("credit"),
            },
            "pageBlockBlockQuote" => Self::BlockQuote {
                blocks: blocks("blocks"),
                credit: text("credit"),
            },
            "pageBlockExpandableBlockQuote" => Self::ExpandableQuote {
                text: text("text"),
                credit: text("credit"),
            },
            "pageBlockList" => Self::List(parse_list(value, depth)),
            "pageBlockDetails" => Self::Details {
                header: text("header"),
                blocks: blocks("blocks"),
                is_open: value
                    .get("is_open")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
            "pageBlockTable" => Self::Table(parse_table(value)),
            "pageBlockDivider" => Self::Divider,
            "pageBlockAnchor" => Self::Anchor(str_at(value, "name")),
            "pageBlockButtonRow" => Self::ButtonRow {
                buttons: value
                    .get("buttons")
                    .and_then(Value::as_array)
                    .map(|buttons| {
                        buttons
                            .iter()
                            .map(|button| parse_rich_button(Some(button)))
                            .collect()
                    })
                    .unwrap_or_default(),
                // 缺省 `align` = 撑满：
                // TDLib 的 button row 一般不带 align 字段。
                align: value
                    .get("align")
                    .map(parse_align)
                    .unwrap_or(RichAlign::Stretch),
            },
            "pageBlockPhoto" => Self::Photo(parse_photo(value)),
            "pageBlockCollage" => Self::Collage {
                blocks: blocks("blocks"),
                caption: RichCaption::from_json(value.get("caption")),
            },
            "pageBlockSlideshow" => Self::Slideshow {
                blocks: blocks("blocks"),
                caption: RichCaption::from_json(value.get("caption")),
            },
            "pageBlockVideo" => Self::Video(parse_video(value, "video", false)),
            "pageBlockAnimation" => Self::Animation(parse_video(value, "animation", true)),
            "pageBlockAudio" => Self::Audio(parse_audio(value)),
            "pageBlockVoiceNote" => Self::VoiceNote(parse_voice(value)),
            "pageBlockDocument" => Self::Document(parse_document(value)),
            "pageBlockCover" => Self::Cover(Box::new(Self::from_json(
                value.get("cover").unwrap_or(&Value::Null),
                depth + 1,
            ))),
            "pageBlockMap" => Self::Map(parse_map(value)),
            "pageBlockEmbedded" => Self::Embedded {
                url: str_at(value, "url"),
                html: str_at(value, "html"),
                poster: value
                    .get("poster_photo")
                    .and_then(|photo| AvatarPhoto::from_json(photo, 640)),
                width: int_at(value, "/width").unwrap_or(0) as i32,
                height: int_at(value, "/height").unwrap_or(0) as i32,
                is_full_width: value
                    .get("is_full_width")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                allow_scrolling: value
                    .get("allow_scrolling")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                caption: RichCaption::from_json(value.get("caption")),
            },
            "pageBlockEmbeddedPost" => Self::EmbeddedPost {
                url: str_at(value, "url"),
                author: str_at(value, "author"),
                author_photo: value
                    .get("author_photo")
                    .and_then(|photo| AvatarPhoto::from_json(photo, 128)),
                date: int_at(value, "/date").unwrap_or(0) as i32,
                blocks: blocks("blocks"),
                caption: RichCaption::from_json(value.get("caption")),
            },
            "pageBlockChatLink" => Self::ChatLink {
                title: str_at(value, "title"),
                photo: value
                    .get("photo")
                    .and_then(|photo| AvatarPhoto::from_json(photo, 128)),
                accent_color_id: int_at(value, "/accent_color_id").unwrap_or(0) as i32,
                username: str_at(value, "username"),
            },
            "pageBlockRelatedArticles" => Self::RelatedArticles {
                header: text("header"),
                articles: value
                    .get("articles")
                    .and_then(Value::as_array)
                    .map(|articles| {
                        articles
                            .iter()
                            .map(|article| RichRelatedArticle {
                                url: str_at(article, "url"),
                                title: str_at(article, "title"),
                                description: str_at(article, "description"),
                                photo: article
                                    .get("photo")
                                    .and_then(|photo| AvatarPhoto::from_json(photo, 320)),
                                author: str_at(article, "author"),
                                publish_date: int_at(article, "/publish_date").unwrap_or(0) as i32,
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            "pageBlockAuthorDate" => Self::AuthorDate {
                author: text("author"),
                publish_date: int_at(value, "/publish_date").unwrap_or(0) as i32,
            },
            "pageBlockUnsupported" => Self::Unsupported(kind.to_owned()),
            other => Self::Unsupported(other.to_owned()),
        }
    }

    /// 不产生任何可见像素（空段落 / 锚点 / 未知块）：排版时跳过，避免空洞。
    pub fn is_visually_empty(&self) -> bool {
        match self {
            Self::Paragraph(text)
            | Self::Header(text)
            | Self::Subheader(text)
            | Self::Title(text)
            | Self::Subtitle(text)
            | Self::Kicker(text)
            | Self::Footer(text)
            | Self::Thinking(text) => text.is_empty(),
            Self::SectionHeading { text, .. } => text.is_empty(),
            Self::Math(expression) => expression.is_empty(),
            Self::Preformatted { text, .. } => text.is_empty(),
            Self::PullQuote { text, credit } => text.is_empty() && credit.is_empty(),
            Self::BlockQuote { blocks, credit } => {
                blocks.iter().all(Self::is_visually_empty) && credit.is_empty()
            }
            Self::ExpandableQuote { text, credit } => text.is_empty() && credit.is_empty(),
            Self::List(list) => list.items.iter().all(|item| {
                item.label.is_empty()
                    && !item.has_checkbox
                    && item.blocks.iter().all(Self::is_visually_empty)
            }),
            Self::Details { header, blocks, .. } => {
                header.is_empty() && blocks.iter().all(Self::is_visually_empty)
            }
            Self::Table(table) => {
                table.caption.is_empty()
                    && table.cells.iter().all(|row| {
                        row.iter()
                            .all(|cell| cell.text.as_ref().map(RichText::is_empty).unwrap_or(true))
                    })
            }
            Self::Divider => false,
            Self::Anchor(_) | Self::Unsupported(_) => true,
            Self::ButtonRow { buttons, .. } => buttons.is_empty(),
            Self::Photo(photo) => photo.thumb.is_none() && photo.caption.is_empty(),
            Self::Collage { blocks, caption } | Self::Slideshow { blocks, caption } => {
                blocks.iter().all(Self::is_visually_empty) && caption.is_empty()
            }
            Self::Video(video) | Self::Animation(video) => {
                video.cover.is_none() && video.caption.is_empty()
            }
            Self::Audio(audio) => audio.caption.is_empty() && audio.title.is_empty(),
            // 语音的常见形态没有 caption：只要还有文件句柄或本地路径就必须占位，
            // 否则整条语音会被版式过滤掉，播放按钮根本没机会出现。
            Self::VoiceNote(voice) => {
                voice.caption.is_empty() && voice.file_id <= 0 && voice.local_path.is_none()
            }
            Self::Document(document) => {
                document.caption.is_empty() && document.file_name.is_empty()
            }
            Self::Cover(block) => block.is_visually_empty(),
            Self::Map(map) => map.caption.is_empty() && map.latitude == 0.0 && map.longitude == 0.0,
            Self::Embedded { .. } | Self::EmbeddedPost { .. } | Self::ChatLink { .. } => false,
            Self::RelatedArticles { header, articles } => header.is_empty() && articles.is_empty(),
            Self::AuthorDate {
                author,
                publish_date,
            } => author.is_empty() && *publish_date == 0,
        }
    }
}

// ───────────────────────────── 子解析 ─────────────────────────────

fn parse_list(value: &Value, depth: usize) -> RichList {
    RichList {
        items: value
            .get("items")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|item| RichListItem {
                        label: str_at(item, "label"),
                        list_type: str_at(item, "type"),
                        value: int_at(item, "/value").unwrap_or(0) as i32,
                        has_checkbox: item
                            .get("has_checkbox")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        is_checked: item
                            .get("is_checked")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        blocks: item
                            .get("blocks")
                            .and_then(Value::as_array)
                            .map(|blocks| {
                                blocks
                                    .iter()
                                    .map(|block| RichBlock::from_json(block, depth + 1))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn parse_table(value: &Value) -> RichTable {
    RichTable {
        caption: RichText::from_json(value.get("caption").unwrap_or(&Value::Null), 0),
        cells: value
            .get("cells")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .map(|row| {
                        row.as_array()
                            .map(|cells| {
                                cells
                                    .iter()
                                    .map(|cell| RichTableCell {
                                        text: cell
                                            .get("text")
                                            .filter(|text| !text.is_null())
                                            .map(|text| RichText::from_json(text, 0)),
                                        is_header: cell
                                            .get("is_header")
                                            .and_then(Value::as_bool)
                                            .unwrap_or(false),
                                        colspan: int_at(cell, "/colspan").unwrap_or(1).max(1)
                                            as i32,
                                        rowspan: int_at(cell, "/rowspan").unwrap_or(1).max(1)
                                            as i32,
                                        align: cell
                                            .get("align")
                                            .map(parse_align)
                                            .unwrap_or(RichAlign::Left),
                                        valign: cell
                                            .get("valign")
                                            .map(parse_valign)
                                            .unwrap_or(RichVAlign::Top),
                                    })
                                    .collect()
                            })
                            .unwrap_or_default()
                    })
                    .collect()
            })
            .unwrap_or_default(),
        is_bordered: value
            .get("is_bordered")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        is_striped: value
            .get("is_striped")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        is_compact: value
            .get("is_compact")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

fn parse_align(value: &Value) -> RichAlign {
    match value.get("@type").and_then(Value::as_str) {
        Some("pageBlockHorizontalAlignmentCenter") => RichAlign::Center,
        Some("pageBlockHorizontalAlignmentRight") => RichAlign::Right,
        _ => RichAlign::Left,
    }
}

fn parse_valign(value: &Value) -> RichVAlign {
    match value.get("@type").and_then(Value::as_str) {
        Some("pageBlockVerticalAlignmentMiddle") => RichVAlign::Middle,
        Some("pageBlockVerticalAlignmentBottom") => RichVAlign::Bottom,
        _ => RichVAlign::Top,
    }
}

fn parse_photo(value: &Value) -> RichPhoto {
    let photo = value.get("photo").filter(|photo| !photo.is_null());
    let (width, height) = photo_size(photo);
    RichPhoto {
        thumb: photo.and_then(|photo| AvatarPhoto::from_json(photo, 640)),
        full: photo.and_then(|photo| AvatarPhoto::from_json(photo, 1600)),
        width,
        height,
        spoiler: value
            .get("has_spoiler")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        url: str_at(value, "url"),
        caption: RichCaption::from_json(value.get("caption")),
    }
}

/// 视频 / 动图：`holder` 是块里承载 TDLib `video` / `animation` 对象的字段名。
fn parse_video(value: &Value, holder: &str, animation: bool) -> RichVideo {
    let media = value.get(holder).filter(|media| !media.is_null());
    let mut out = RichVideo {
        animation,
        ..Default::default()
    };
    if let Some(media) = media {
        out.width = int_at(media, "/width").unwrap_or(0) as i32;
        out.height = int_at(media, "/height").unwrap_or(0) as i32;
        out.duration = int_at(media, "/duration").unwrap_or(0) as i32;
        out.file_name = str_at(media, "file_name");
        out.mime_type = str_at(media, "mime_type");
        out.supports_streaming = media
            .get("supports_streaming")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        out.cover = album_thumbnail(media);
        // 整份文件：video / animation 对象里的同名字段。
        let file = media.get(holder).unwrap_or(&Value::Null);
        out.file_id = int_at(file, "/id").unwrap_or(0) as i32;
        out.file_size = int_at(file, "/size").unwrap_or(0);
        out.local_path = local_path_from_file(file);
    }
    out.spoiler = value
        .get("has_spoiler")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    out.autoplay = value
        .get("need_autoplay")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    out.looped = value
        .get("is_looped")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    out.caption = RichCaption::from_json(value.get("caption"));
    out
}

fn parse_audio(value: &Value) -> RichAudio {
    let audio = value.get("audio").unwrap_or(&Value::Null);
    RichAudio {
        title: str_at(audio, "title"),
        performer: str_at(audio, "performer"),
        duration: int_at(audio, "/duration").unwrap_or(0) as i32,
        file_id: int_at(audio, "/audio/id").unwrap_or(0) as i32,
        // size 未确认时退到 expected_size，否则流式播放拿不到总长会直接回退整文件下载。
        file_size: int_at(audio, "/audio/size")
            .filter(|size| *size > 0)
            .or_else(|| int_at(audio, "/audio/expected_size"))
            .unwrap_or(0)
            .max(0),
        local_path: local_path_from_file(audio.get("audio").unwrap_or(&Value::Null)),
        cover: album_thumbnail_with(audio, "album_cover_thumbnail", "album_cover_minithumbnail"),
        caption: RichCaption::from_json(value.get("caption")),
    }
}

fn parse_voice(value: &Value) -> RichVoice {
    let voice = value.get("voice_note").unwrap_or(&Value::Null);
    RichVoice {
        duration: int_at(voice, "/duration").unwrap_or(0) as i32,
        waveform: voice
            .get("waveform")
            .and_then(Value::as_str)
            .and_then(super::models::decode_base64)
            .unwrap_or_default(),
        file_id: int_at(voice, "/voice/id").unwrap_or(0) as i32,
        local_path: local_path_from_file(voice.get("voice").unwrap_or(&Value::Null)),
        file_size: int_at(voice, "/voice/size")
            .filter(|size| *size > 0)
            .or_else(|| int_at(voice, "/voice/expected_size"))
            .unwrap_or(0)
            .max(0),
        caption: RichCaption::from_json(value.get("caption")),
    }
}

fn parse_document(value: &Value) -> RichDocument {
    let document = value.get("document").unwrap_or(&Value::Null);
    RichDocument {
        file_name: str_at(document, "file_name"),
        mime_type: str_at(document, "mime_type"),
        file_size: int_at(document, "/document/size").unwrap_or(0),
        file_id: int_at(document, "/document/id").unwrap_or(0) as i32,
        local_path: local_path_from_file(document.get("document").unwrap_or(&Value::Null)),
        thumb: album_thumbnail(document),
        caption: RichCaption::from_json(value.get("caption")),
    }
}

fn parse_map(value: &Value) -> RichMap {
    let location = value.get("location").unwrap_or(&Value::Null);
    RichMap {
        latitude: location
            .get("latitude")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        longitude: location
            .get("longitude")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        zoom: int_at(value, "/zoom").unwrap_or(15) as i32,
        width: int_at(value, "/width").unwrap_or(0) as i32,
        height: int_at(value, "/height").unwrap_or(0) as i32,
        caption: RichCaption::from_json(value.get("caption")),
    }
}

/// 富消息里的按钮（`InlineButton`）：文字是 `RichText`，拍平后复用消息内联键盘的结构。
///
/// /// 标签里的自定义 emoji 是
/// **实体**（`FormattedTextBlock` 画真贴图），不是替代文本字形，所以这里除了纯文本
/// 还保留 [ButtonLabel] 分段。
fn parse_rich_button(value: Option<&Value>) -> InlineKeyboardButton {
    let Some(value) = value else {
        return InlineKeyboardButton::default();
    };
    let label_text = RichText::from_json(value.get("text").unwrap_or(&Value::Null), 0);
    let text = label_text.plain();
    let button_type = value.get("type").unwrap_or(&Value::Null);
    InlineKeyboardButton {
        label: button_label(&label_text),
        text,
        // `inlineButton` 没有 `icon_custom_emoji_id`（那是 `inlineKeyboardButton` 的字段），
        // 但头部图标的概念两边共用一个 `InlineKeyboardButton`，这里留 0。
        icon_custom_emoji_id: 0,
        kind: button_type
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        url: button_type
            .get("url")
            .and_then(Value::as_str)
            .map(str::to_owned),
        callback_data: button_type
            .get("data")
            .and_then(Value::as_str)
            .map(str::to_owned),
        user_id: int_at(button_type, "/user_id").unwrap_or(0),
        copy_text: button_type
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_owned),
        style: value
            .pointer("/style/@type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    }
}

/// `RichText` 标签 → [ButtonLabel] 分段（文本合并相邻段，emoji 保 id）。
///
/// TDLib 只允许 `richTexts` / `richTextPlain` / `richTextCustomEmoji` 三种，样式
/// 包装（`richTextBold` 等）不会出现；真出现就按「内层文字」拍平，至少不丢字。
fn button_label(text: &RichText) -> Vec<ButtonLabel> {
    let mut out: Vec<ButtonLabel> = Vec::new();
    fn walk(text: &RichText, out: &mut Vec<ButtonLabel>) {
        match text {
            RichText::Plain(plain) => {
                if plain.is_empty() {
                    return;
                }
                match out.last_mut() {
                    Some(ButtonLabel::Text(tail)) => tail.push_str(plain),
                    _ => out.push(ButtonLabel::Text(plain.clone())),
                }
            }
            RichText::Concat(texts) => {
                for text in texts {
                    walk(text, out);
                }
            }
            RichText::Styled(_, inner) | RichText::Reference { text: inner, .. } => {
                walk(inner, out)
            }
            RichText::CustomEmoji { id, alt } => out.push(ButtonLabel::CustomEmoji {
                id: *id,
                alt: alt.clone(),
            }),
            // 其余变体在按钮标签里不合法：按纯文本拍平，保证信息不丢。
            other => {
                let plain = other.plain();
                if !plain.is_empty() {
                    match out.last_mut() {
                        Some(ButtonLabel::Text(tail)) => tail.push_str(&plain),
                        _ => out.push(ButtonLabel::Text(plain)),
                    }
                }
            }
        }
    }
    walk(text, &mut out);
    out
}

/// 媒体对象的封面缩略图：`thumbnail.file` + `minithumbnail.data`。
fn album_thumbnail(media: &Value) -> Option<AvatarPhoto> {
    album_thumbnail_with(media, "thumbnail", "minithumbnail")
}

/// 指定缩略图字段名的封面解析（音频用 `album_cover_thumbnail`）。
fn album_thumbnail_with(
    media: &Value,
    thumbnail: &str,
    minithumbnail: &str,
) -> Option<AvatarPhoto> {
    let file = media
        .get(thumbnail)
        .and_then(|thumbnail| thumbnail.get("file"))
        .filter(|file| !file.is_null());
    match file {
        Some(file) => AvatarPhoto::from_file(
            file,
            media
                .get(minithumbnail)
                .and_then(|mini| mini.get("data"))
                .and_then(Value::as_str),
        ),
        None => None,
    }
}

/// `photo.sizes` 里最大一档的宽高（竖图按最长边取），拿不到就用 0。
fn photo_size(photo: Option<&Value>) -> (i32, i32) {
    let Some(sizes) = photo
        .and_then(|photo| photo.get("sizes"))
        .and_then(Value::as_array)
    else {
        return (0, 0);
    };
    let mut best = (0, 0);
    let mut best_side = 0;
    for size in sizes {
        let width = int_at(size, "/width").unwrap_or(0) as i32;
        let height = int_at(size, "/height").unwrap_or(0) as i32;
        let side = width.max(height);
        if side >= best_side {
            best_side = side;
            best = (width, height);
        }
    }
    best
}

fn str_at(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// 摘要拼接：块之间用换行分隔，空块跳过；列表项带编号。
fn push_blocks_text(blocks: &[RichBlock], out: &mut String) {
    for block in blocks {
        let mut line = String::new();
        match block {
            RichBlock::Paragraph(text)
            | RichBlock::Header(text)
            | RichBlock::Subheader(text)
            | RichBlock::Title(text)
            | RichBlock::Subtitle(text)
            | RichBlock::Kicker(text)
            | RichBlock::Footer(text)
            | RichBlock::Thinking(text) => line.push_str(&text.plain()),
            RichBlock::SectionHeading { text, .. } => line.push_str(&text.plain()),
            RichBlock::Math(expression) => line.push_str(expression),
            RichBlock::Preformatted { text, .. } => line.push_str(&text.plain()),
            RichBlock::PullQuote { text, credit } => {
                line.push_str(&text.plain());
                push_credit(&mut line, credit);
            }
            RichBlock::ExpandableQuote { text, credit } => {
                line.push_str(&text.plain());
                push_credit(&mut line, credit);
            }
            RichBlock::BlockQuote { blocks, credit } => {
                push_blocks_text(blocks, &mut line);
                push_credit(&mut line, credit);
            }
            RichBlock::List(list) => {
                for (index, item) in list.items.iter().enumerate() {
                    if index > 0 {
                        line.push('\n');
                    }
                    let label = if item.label.is_empty() {
                        String::new()
                    } else {
                        format!("{} ", item.label)
                    };
                    line.push_str(&label);
                    // 项内块先拼成不带前导换行的片段，再接到编号后面。
                    let mut body = String::new();
                    push_blocks_text(&item.blocks, &mut body);
                    line.push_str(&body);
                }
            }
            RichBlock::Details { header, blocks, .. } => {
                line.push_str(&header.plain());
                let mut body = String::new();
                push_blocks_text(blocks, &mut body);
                if !body.trim().is_empty() {
                    line.push(' ');
                    line.push_str(&body);
                }
            }
            RichBlock::Table(table) => {
                if !table.caption.is_empty() {
                    line.push_str(&table.caption.plain());
                    line.push('\n');
                }
                for (row_index, row) in table.cells.iter().enumerate() {
                    if row_index > 0 {
                        line.push('\n');
                    }
                    let cells = row
                        .iter()
                        .filter_map(|cell| cell.text.as_ref())
                        .map(RichText::plain)
                        .collect::<Vec<_>>();
                    line.push_str(&cells.join(" "));
                }
            }
            RichBlock::Divider | RichBlock::Anchor(_) => {}
            RichBlock::ButtonRow { buttons, .. } => {
                line.push_str(
                    &buttons
                        .iter()
                        .map(|button| button.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
            RichBlock::Photo(photo) => push_caption(&mut line, &photo.caption),
            RichBlock::Collage { blocks, caption } | RichBlock::Slideshow { blocks, caption } => {
                // Telegram 的会话列表预览用容器自己的 caption；容器没有 caption 时
                // 才退回子图说明。
                if caption.is_empty() {
                    let mut children = String::new();
                    push_blocks_text(blocks, &mut children);
                    line.push_str(&children.replace('\n', " "));
                } else {
                    push_caption(&mut line, caption);
                }
            }
            RichBlock::Video(video) | RichBlock::Animation(video) => {
                push_caption(&mut line, &video.caption)
            }
            RichBlock::Audio(audio) => {
                if !audio.caption.is_empty() {
                    push_caption(&mut line, &audio.caption);
                } else if !audio.title.is_empty() {
                    line.push_str(&audio.title);
                }
            }
            RichBlock::VoiceNote(voice) => push_caption(&mut line, &voice.caption),
            RichBlock::Document(document) => {
                if !document.caption.is_empty() {
                    push_caption(&mut line, &document.caption);
                } else {
                    line.push_str(&document.file_name);
                }
            }
            RichBlock::Cover(block) => push_blocks_text(std::slice::from_ref(block), &mut line),
            RichBlock::Map(map) => push_caption(&mut line, &map.caption),
            RichBlock::Embedded { url, caption, .. } => {
                push_caption(&mut line, caption);
                if line.is_empty() {
                    line.push_str(url);
                }
            }
            RichBlock::EmbeddedPost {
                author,
                blocks,
                caption,
                ..
            } => {
                line.push_str(author);
                if !blocks.is_empty() {
                    if !line.is_empty() {
                        line.push(' ');
                    }
                    push_blocks_text(blocks, &mut line);
                }
                push_caption(&mut line, caption);
            }
            RichBlock::ChatLink {
                title, username, ..
            } => {
                line.push_str(title);
                if line.is_empty() {
                    line.push_str(username);
                }
            }
            RichBlock::RelatedArticles { header, articles } => {
                line.push_str(&header.plain());
                for article in articles {
                    if !line.is_empty() {
                        line.push('\n');
                    }
                    line.push_str(&article.title);
                }
            }
            RichBlock::AuthorDate {
                author,
                publish_date,
            } => {
                line.push_str(&author.plain());
                if *publish_date > 0 {
                    if !line.is_empty() {
                        line.push(' ');
                    }
                    line.push_str(&civil_date(*publish_date));
                }
            }
            RichBlock::Unsupported(_) => {}
        }
        let line = line.trim();
        // 没有 caption 的媒体给一个占位词：会话列表 / 引用块不能显示空白行。
        let line = if line.is_empty() {
            media_placeholder(block).unwrap_or_default()
        } else {
            line.to_owned()
        };
        if line.trim().is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line.trim());
    }
}

/// 纯媒体的摘要占位词（与 `models::content_text` 里各媒体类型的占位保持一致）。
fn media_placeholder(block: &RichBlock) -> Option<String> {
    let token = match block {
        RichBlock::Photo(_) | RichBlock::Collage { .. } | RichBlock::Slideshow { .. } => {
            crate::i18n::tr_text("[图片]")
        }
        RichBlock::Video(_) => crate::i18n::tr_text("[视频]"),
        RichBlock::Animation(_) => crate::i18n::tr_text("[动图]"),
        RichBlock::Audio(audio) if !audio.title.is_empty() => return Some(audio.title.clone()),
        RichBlock::Audio(_) => crate::i18n::tr_text("[音频]"),
        RichBlock::VoiceNote(_) => crate::i18n::tr_text("[语音]"),
        RichBlock::Document(document) if !document.file_name.is_empty() => {
            return Some(document.file_name.clone());
        }
        RichBlock::Document(_) => crate::i18n::tr_text("[文件]"),
        RichBlock::Map(_) => crate::i18n::tr_text("[位置]"),
        RichBlock::Embedded { .. } | RichBlock::EmbeddedPost { .. } => {
            crate::i18n::tr_text("[网页]")
        }
        _ => return None,
    };
    Some(token.to_owned())
}

fn push_caption(out: &mut String, caption: &RichCaption) {
    out.push_str(&caption.text.plain());
    push_credit(out, &caption.credit);
}

fn push_credit(out: &mut String, credit: &RichText) {
    let credit = credit.plain();
    if credit.trim().is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push_str(" — ");
    }
    out.push_str(credit.trim());
}

/// Unix 秒 → `YYYY-MM-DD`（摘要里的发布日期；不引 chrono，按民用历算）。
pub(crate) fn civil_date(unix: i32) -> String {
    if unix <= 0 {
        return String::new();
    }
    let days = (unix as i64).div_euclid(86_400);
    // Howard Hinnant 的 civil_from_days。
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_plain_and_concat() {
        let text = RichText::from_json(
            &json!({"@type":"richTexts","texts":[
                {"@type":"richTextPlain","text":"a"},
                {"@type":"richTextBold","text":{"@type":"richTextPlain","text":"b"}}
            ]}),
            0,
        );
        assert_eq!(text.plain(), "ab");
        assert!(!text.is_empty());
    }

    #[test]
    fn unknown_block_degrades_without_panic() {
        let block = RichBlock::from_json(&json!({"@type":"pageBlockNope"}), 0);
        assert!(matches!(block, RichBlock::Unsupported(_)));
        assert!(block.is_visually_empty());
    }

    #[test]
    fn depth_guard_stops_recursion() {
        // 深到超过上限的 richTexts 链不会爆栈，只降级成 Unsupported。
        let mut value = json!({"@type":"richTextPlain","text":"x"});
        for _ in 0..(MAX_TEXT_DEPTH + 8) {
            value = json!({"@type":"richTexts","texts":[value]});
        }
        let text = RichText::from_json(&value, 0);
        assert!(text.plain().is_empty());
    }

    #[test]
    fn list_and_table_summary() {
        let message = RichMessage::from_json(&json!({
            "is_full": true,
            "is_rtl": false,
            "blocks": [
                {"@type":"pageBlockList","items":[
                    {"label":"1.","type":"1","value":1,"has_checkbox":false,"is_checked":false,
                     "blocks":[{"@type":"pageBlockParagraph","text":{"@type":"richTextPlain","text":"甲"}}]}
                ]},
                {"@type":"pageBlockTable","cells":[[
                    {"text":{"@type":"richTextPlain","text":"A"},"is_header":true,"colspan":1,"rowspan":1,
                     "align":{"@type":"pageBlockHorizontalAlignmentLeft"},"valign":{"@type":"pageBlockVerticalAlignmentTop"}},
                    {"text":null,"is_header":false,"colspan":1,"rowspan":1,
                     "align":{"@type":"pageBlockHorizontalAlignmentLeft"},"valign":{"@type":"pageBlockVerticalAlignmentTop"}}
                ]]}
            ]
        }));
        assert_eq!(message.plain_text(), "1. 甲\nA");
        assert_eq!(message.blocks.len(), 2);
    }

    #[test]
    fn full_flag_defaults_true() {
        assert!(RichMessage::from_json(&json!({"blocks":[]})).is_full);
        assert!(!RichMessage::from_json(&json!({"blocks":[],"is_full":false})).is_full);
    }

    /// `richTextButton` 的标签可以混排自定义 emoji 实体（`richTexts` +
    /// `richTextCustomEmoji`）：解析后 `label` 必须保留 emoji 的 id，不能只剩替代文本。
    #[test]
    fn rich_button_label_keeps_custom_emoji_entity() {
        use crate::store::models::ButtonLabel;
        let block = RichBlock::from_json(
            &json!({"@type":"pageBlockButtonRow","align":{"@type":"pageBlockHorizontalAlignmentCenter"},
                "buttons":[{"@type":"inlineButton",
                    "style":{"@type":"buttonStyleDefault"},
                    "text":{"@type":"richTexts","texts":[
                        {"@type":"richTextPlain","text":"emoji"},
                        {"@type":"richTextCustomEmoji",
                         "alternative_text":"👀","custom_emoji_id":"6321186876019443897"}]},
                    "type":{"@type":"inlineKeyboardButtonTypeCopyText","text":"emoji👀"}}]}),
            0,
        );
        let RichBlock::ButtonRow { buttons, align } = block else {
            panic!("期望按钮行");
        };
        assert!(matches!(align, RichAlign::Center));
        assert_eq!(buttons.len(), 1);
        // 纯文本投影保留替代文本（会话列表预览 / 剪贴板继续可用）。
        assert_eq!(buttons[0].text, "emoji👀");
        assert_eq!(
            buttons[0].label,
            vec![
                ButtonLabel::Text("emoji".to_owned()),
                ButtonLabel::CustomEmoji {
                    id: 6_321_186_876_019_443_897,
                    alt: "👀".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn table_cells_with_null_text_are_merged_slots() {
        let block = RichBlock::from_json(
            &json!({"@type":"pageBlockTable","caption":{"@type":"richTextPlain","text":"t"},
                "cells":[[
                  {"text":null,"is_header":false,"colspan":2,"rowspan":1,
                   "align":{"@type":"pageBlockHorizontalAlignmentCenter"},"valign":{"@type":"pageBlockVerticalAlignmentTop"}}
                ]],"is_bordered":true,"is_striped":false,"is_compact":false}),
            0,
        );
        let RichBlock::Table(table) = block else {
            panic!("期望表格");
        };
        assert!(table.cells[0][0].text.is_none());
        assert_eq!(table.cells[0][0].colspan, 2);
        assert!(matches!(table.cells[0][0].align, RichAlign::Center));
    }

    /// `pageBlockButtonRow` 的 `align` 经常整体缺省：此时必须按「撑满」处理
    /// 而不是左对齐。
    #[test]
    fn button_row_without_align_stretches() {
        let block = RichBlock::from_json(
            &json!({"@type":"pageBlockButtonRow",
                "buttons":[{"@type":"inlineButton",
                    "style":{"@type":"buttonStyleDefault"},
                    "text":{"@type":"richTextPlain","text":"A"},
                    "type":{"@type":"inlineKeyboardButtonTypeCallback","data":"YQ=="}}]}),
            0,
        );
        let RichBlock::ButtonRow { align, .. } = block else {
            panic!("期望按钮行");
        };
        assert_eq!(align, RichAlign::Stretch);

        // 显式给了 align 就照给的走。
        let block = RichBlock::from_json(
            &json!({"@type":"pageBlockButtonRow",
                "align":{"@type":"pageBlockHorizontalAlignmentRight"},
                "buttons":[]}),
            0,
        );
        let RichBlock::ButtonRow { align, .. } = block else {
            panic!("期望按钮行");
        };
        assert_eq!(align, RichAlign::Right);
    }
}
