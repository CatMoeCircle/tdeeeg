//! 富文本内联排版：把 [RichText] 树排成可换行的流式内容。
//!
//! 负责：内联样式（粗/斜/下划线/删除线/剧透/高亮/上下标/等宽）、链接与可点实体、
//! 自定义 emoji（贴纸位图）、文内按钮、行内公式、换行与自动换行。
//! 由 `blocks`（段落 / 标题 / 列表项）与 `media`（caption）共同调用。
//!
//! # 排版模型
//!
//! 1. **拍平**：[`flatten`] 把 `RichText` 树按「外层样式 + 内层样式叠加」压成一条
//!    [`Item`] 流（词 / 空格 / emoji / 按钮 / 公式 / 硬换行）。纯文本按空白切词，
//! CJK 逐字切（这些文字可以在任意两字之间换行）。
//! 2. **断行**：按 `opts.width` 贪心装行；每个词单独排版量宽（单段 `LayoutJob`、
//!    不限宽），放不下就换行，行高取该行最高 item。
//! 3. **对齐**：文字按基线对齐（行内基线 = 行顶 + 基线偏移，偏移取该行最大文字
//!    ascent 再加居中余量）；emoji / 按钮这类「对象」在行内垂直居中。
//!
//! # 为什么不用 egui 自带的 `LayoutJob` 自动换行
//!
//! 链接、剧透、自定义 emoji、文内按钮都要按字符区间挂交互（hover 手型 / 点击打开 /
//! 点击揭示），而 `Galley` 只能给纯文本的 glyph 位置，也没法在文本流里插「对象」。
//! 自己按词装行才能同时拿到每一段的精确矩形——`ui/message/text.rs` 的
//! `paragraph_job` / `link_hover` 是同一思路，只是它没有对象混排。
//!
//! # 规格依据
//!
//! - 行内样式映射：`docs/spec-unigram-rich-message.md` §5.1（粗体是 SemiBold 不是 Bold，
//!   egui 没有字重，沿用 `text.rs` 的「浅色加深 / 深色提亮」降级；`is_cached` 链接
//!   无下划线，但 TDLib 富文本不带该字段，统一给下划线）
//! - 文内按钮圆角 16：同文档 §4.8；
//! - 字段语义：`docs/spec-tdlib-rich-message.md` §5。

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontFamily, FontId, Rect, Sense, Stroke, Ui, Vec2,
};

use crate::store::models::InlineKeyboardButton;
use crate::store::rich::{RichLinkKind, RichStyle, RichText};
use crate::theme;
use crate::ui::pages::message::button_chip;
use crate::ui::pages::message::MessageUiEvent;

/// 内联排版选项。
#[derive(Clone, Copy)]
pub struct TextOpts {
    /// 基准字号（pt）。
    pub size: f32,
    /// 基准颜色（样式再叠加）。
    pub color: Color32,
    /// 行内水平对齐（段落一般 Left，pull quote / caption 居中）。
    pub align: Align,
    /// 最多显示的行数（超出裁掉并在末行加省略号）。
    pub max_lines: Option<usize>,
    /// 最多可用宽度。
    pub width: f32,
    /// 引用样式：正文整体右移，给引用块的竖条让位（竖条由 `blocks` 画）。
    pub quoted: bool,
    /// 居中排（pull quote / 幻灯片说明）。等价于 `align == Align::Center`。
    pub centered: bool,
    /// 这段文字是「消息最后一行」的候选：画完把末行位置记给状态行
    /// （只有根级段落 / 说明文字会置 true，嵌套容器里的文字不置）。
    pub meta_tail: bool,
}

impl TextOpts {
    /// 正文段落 / 列表项。
    pub fn body(width: f32) -> Self {
        Self {
            size: 14.0,
            color: crate::theme::text_primary(),
            align: Align::Min,
            max_lines: None,
            width,
            quoted: false,
            centered: false,
            meta_tail: false,
        }
    }

    /// 媒体说明文字（字号略小、居中）。
    pub fn caption(width: f32) -> Self {
        Self {
            size: 13.0,
            color: crate::theme::text_muted(),
            // 媒体说明左对齐（与媒体左边缘对齐），
            // 只有拉引 / 引用署名才居中。
            align: Align::Min,
            max_lines: None,
            width,
            quoted: false,
            centered: false,
            meta_tail: false,
        }
    }

    /// 指定字号的一份副本（标题等）。
    pub fn with_size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
}

// ── 尺寸常量────────────────────────

/// 引用块竖条宽度：与 `ui/message/text.rs` 的 `QUOTE_BAR_W` 一致，竖条由 `blocks` 画，
/// 这里只负责让出这段水平空间。
const QUOTE_BAR_W: f32 = 2.5;
/// 引用块正文与竖条的间距（同 `text.rs` 的 `QUOTE_GAP`）。
const QUOTE_GAP: f32 = 6.0;
/// 行高系数：同 `text.rs` 的 `LINE_HEIGHT = TEXT_SIZE * 1.4`，保证富文本与普通文本行距一致。
const LINE_FACTOR: f32 = 1.4;

/// 某个字号下的行高（块级排版要按「第几行」摆引号之类的装饰时用）。
pub fn line_height(size: f32) -> f32 {
    sane_size(size) * LINE_FACTOR
}
/// 文内按钮几何：高度 20 + 字号 14。
/// 配色 / 类型图标 / 自定义 emoji 都在 [`button_chip`] 里，这里只引几何。
const BUTTON_METRICS: button_chip::Metrics = button_chip::Metrics::INLINE;
/// 自定义 emoji 边长系数：14pt 正文配 20px、12pt 配 16px（spec §5.1）。
const EMOJI_SCALE: f32 = 1.4;
/// 上下标字号系数。
const SCRIPT_SCALE: f32 = 0.75;
/// 「当前正在绘制的消息 id」临时数据 key（见 [set_current_message_id]）。
const CURRENT_MESSAGE_ID: &str = "tdeeeg-current-message-id";

/// 给本帧内容记录「当前消息 id」，供文内按钮点出 `MessageUiEvent::InlineKeyboard`。
///
/// `TextOpts` 只有排版字段、拿不到消息 id，而 `richTextButton` 的点击事件必须带
/// `message_id`。约定由消息行绘制时写入（`ui/message/mod.rs` 的 `row()` 里，和
/// `set_avatar_radius` 同一位置）：
///
/// ```ignore
/// crate::ui::pages::message::rich::inline::set_current_message_id(ui, msg.id);
/// ```
///
/// 没写入时按钮仍会画、仍会变手型，但点击不会派发事件（宁可点了没反应，
/// 也不要发出 `message_id == 0` 的错误事件）。
pub fn set_current_message_id(ui: &Ui, message_id: i64) {
    ui.ctx()
        .data_mut(|data| data.insert_temp(egui::Id::unique(CURRENT_MESSAGE_ID), message_id));
}

/// 当前正在绘制的消息 id（见 [set_current_message_id]）。
fn current_message_id(ui: &Ui) -> Option<i64> {
    ui.ctx()
        .data(|data| data.get_temp::<i64>(egui::Id::unique(CURRENT_MESSAGE_ID)))
}

/// 绘制一段富文本。返回整块内容的联合响应（`Sense::hover()`）。
pub fn draw(ui: &mut Ui, text: &RichText, opts: &TextOpts) -> egui::Response {
    let items = flatten(text);
    if items.is_empty() {
        // 空内容 / 只有锚点之类不可见变体：不占空间，避免气泡里出现空行。
        return ui.allocate_response(Vec2::ZERO, Sense::hover());
    }

    // 字号 / 宽度都做防御：调用方可能把 NaN 或极窄宽度算进来。
    let size = sane_size(opts.size);
    let indent = if opts.quoted {
        QUOTE_BAR_W + QUOTE_GAP
    } else {
        0.0
    };
    let available = usable_width(ui, opts.width);
    let content_max = (available - indent).max(8.0);
    let base_h = size * LINE_FACTOR;

    let mut measure = Measure::new(ui, size, opts.color);
    let (mut lines, truncated) = layout(&items, content_max, base_h, opts.max_lines, &mut measure);

    // 行数截断：`max_lines` 给摘要 / 预览用，末行补省略号（Telegram 同）。
    if let Some(limit) = opts.max_lines {
        if limit == 0 {
            return ui.allocate_response(Vec2::ZERO, Sense::hover());
        }
        if truncated || lines.len() > limit {
            lines.truncate(limit);
            if let Some(mut last) = lines.pop() {
                let ellipsis = measure.measured_text("…", Style::default(), false);
                while last
                    .items
                    .last()
                    .is_some_and(|item| matches!(item.item, Item::Space { .. }))
                {
                    last.items.pop();
                }
                loop {
                    last.recompute(base_h);
                    if last.items.is_empty() || last.width + ellipsis.width <= content_max {
                        break;
                    }
                    last.items.pop();
                }
                last.items.push(LineItem::new(&ELLIPSIS_ITEM, ellipsis));
                last.recompute(base_h);
                lines.push(last);
            }
        }
    }
    if lines.is_empty() {
        return ui.allocate_response(Vec2::ZERO, Sense::hover());
    }

    let centered = opts.centered || opts.align == Align::Center;
    let right = opts.align == Align::Max;
    let max_line_w = lines.iter().fold(0.0_f32, |acc, line| acc.max(line.width));
    let total_h = lines
        .iter()
        .fold(0.0_f32, |acc, line| acc + line.height)
        .max(1.0);
    // 居中 / 右对齐必须拿到完整行宽才能算偏移；左对齐时让气泡贴着内容收缩。
    let alloc_w = if centered || right {
        (indent + content_max).max(max_line_w).max(1.0)
    } else {
        (indent + max_line_w).max(1.0)
    };
    let response = ui.allocate_response(egui::vec2(alloc_w, total_h), Sense::hover());

    // 剧透揭示态：整段 RichText 一个内容稳定 key，同一块反复绘制 / 滚动重建状态一致。
    let now = ui.input(|input| input.time);
    let spoiler = items
        .iter()
        .any(|item| matches!(item, Item::Word { style, .. } if style.spoiler))
        .then(|| spoiler_id(text, size))
        .map(|key| {
            let phase = crate::ui::components::spoiler::reveal_phase(ui.ctx(), key, now);
            (key, phase)
        });

    let seed = spoiler
        .map(|(key, _)| key.value())
        .unwrap_or_else(|| spoiler_id(text, size).value());
    let info = LayoutInfo {
        indent,
        content_max,
        centered,
        right,
        seed,
    };
    paint_lines(ui, &response, &lines, opts, &info, spoiler);
    note_meta_tail(ui, &response, &lines, total_h, &info, opts);
    response
}

/// 一段富文本的排版尺寸（不绘制）。
///
/// 表格需要先知道每格文字的「最窄可排布宽度 / 自然宽度 / 在给定宽度下的高度」，
/// 才能解列宽；`plain()` 拍平会丢掉 emoji / 文内按钮
/// 的真实尺寸（象棋棋子就是这样变成替代文字宽度的），所以测量必须走同一套拍平 + 排版。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TextMetrics {
    /// 最窄宽度：最长的不可断片段（词 / emoji / 按钮）。列宽的绝对下限。
    pub min_width: f32,
    /// 自然宽度：不换行时最宽一行的宽度。
    pub natural_width: f32,
    /// 在 [`TextOpts::width`] 下的排版高度。
    pub height: f32,
}

/// 测量一段富文本（见 [TextMetrics]）。
pub fn measure(ui: &Ui, text: &RichText, opts: &TextOpts) -> TextMetrics {
    let items = flatten(text);
    if items.is_empty() {
        return TextMetrics::default();
    }
    let size = sane_size(opts.size);
    let indent = if opts.quoted {
        QUOTE_BAR_W + QUOTE_GAP
    } else {
        0.0
    };
    let available = usable_width(ui, opts.width);
    let content_max = (available - indent).max(8.0);
    let base_h = size * LINE_FACTOR;
    let mut measure = Measure::new(ui, size, opts.color);

    // 自然宽度 = 各硬换行段内所有 item 宽度之和的最大值；最窄宽度 = 最宽 item。
    // 空格不计入「最窄宽度」：断行时行尾空格会被丢掉，不该把列撑宽。
    let mut natural: f32 = 0.0;
    let mut line: f32 = 0.0;
    let mut min_width: f32 = 0.0;
    for item in &items {
        if matches!(item, Item::Break) {
            natural = natural.max(line);
            line = 0.0;
            continue;
        }
        let space = matches!(item, Item::Space { .. });
        for fragment in measure.fragments(item, f32::INFINITY) {
            line += fragment.width;
            if !space {
                min_width = min_width.max(fragment.width);
            }
        }
    }
    natural = natural.max(line);

    let (lines, _) = layout(&items, content_max, base_h, opts.max_lines, &mut measure);
    let height = lines
        .iter()
        .fold(0.0_f32, |acc, line| acc + line.height)
        .max(1.0);
    TextMetrics {
        min_width,
        natural_width: natural.max(1.0),
        height,
    }
}

/// 把这段文字的末行位置交给状态行（`mod.rs::status_after_body` 消费），
/// 让富文本气泡的「观看量 + 时间」也能贴在末行 / 右对齐。
fn note_meta_tail(
    ui: &Ui,
    response: &egui::Response,
    lines: &[Line<'_>],
    total_h: f32,
    info: &LayoutInfo,
    opts: &TextOpts,
) {
    if !opts.meta_tail {
        return;
    }
    let Some(id) = current_message_id(ui) else {
        return;
    };
    let Some(last) = lines.last() else {
        return;
    };
    let offset = if info.centered {
        ((info.content_max - last.width) * 0.5).max(0.0)
    } else if info.right {
        (info.content_max - last.width).max(0.0)
    } else {
        0.0
    };
    let last_top = response.rect.top() + (total_h - last.height).max(0.0);
    crate::ui::pages::message::note_last_line(
        ui.ctx(),
        id,
        crate::ui::pages::message::LastLine {
            end_x: response.rect.left() + info.indent + offset + last.width,
            center_y: last_top + last.height * 0.5,
            right: response.rect.left() + info.indent + info.content_max,
        },
    );
}

// ───────────────────────────── 拍平 ─────────────────────────────

/// 拍平后的一项流式内容。
///
/// 只保留「排版 + 交互」需要的信息：样式已经是叠加后的结果，链接已经是
/// 「点下去做什么」，不再带 `RichText` 的树形结构。
#[derive(Debug, Clone, PartialEq)]
enum Item {
    /// 一个不可再断的词（CJK 的「词」就是单个字）。
    Word {
        text: String,
        style: Style,
        link: Option<LinkTarget>,
    },
    /// 空白（同一位置可能出现多个，换行时丢弃行尾空白）。
    Space { style: Style },
    /// 自定义 emoji（TGS 位图，`id` 是 custom emoji id，不是 file_id）。
    Emoji { id: i64, alt: String },
    /// 文内按钮（`richTextButton`）。
    Button { button: InlineKeyboardButton },
    /// 行内公式（TDLib 给 LaTeX 源码，没有排版引擎时按等宽斜体近似）。
    Math { expression: String },
    /// 原文里的硬换行。
    Break,
    /// 行数截断后的省略号（只由排版阶段插入，不进拍平结果）。
    Ellipsis,
}

/// 省略号 item 的常驻引用：`LineItem` 需要 `&Item` 且活得比所有行都长。
static ELLIPSIS_ITEM: Item = Item::Ellipsis;

/// 叠加后的内联样式（正交标志位，外层内层取并集）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
struct Style {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    /// 等宽 / `<code>`（`richTextFixed`）。
    code: bool,
    /// `<mark>` 高亮底纹。
    marked: bool,
    sub: bool,
    sup: bool,
    /// 剧透：默认画实心块遮住，点击揭示。
    spoiler: bool,
}

impl Style {
    /// 叠加一层样式（`richTextBold` 套在 `richTextItalic` 里 → 两个标志都置位）。
    fn with(self, style: RichStyle) -> Self {
        let mut next = self;
        match style {
            RichStyle::Bold => next.bold = true,
            RichStyle::Italic => next.italic = true,
            RichStyle::Underline => next.underline = true,
            RichStyle::Strikethrough => next.strike = true,
            RichStyle::Spoiler => next.spoiler = true,
            RichStyle::Subscript => next.sub = true,
            RichStyle::Superscript => next.sup = true,
            RichStyle::Marked => next.marked = true,
            RichStyle::Fixed => next.code = true,
        }
        next
    }

    /// 上下标相对基线的偏移（正 = 下移）。
    fn shift(self, size: f32) -> f32 {
        if self.sub {
            size * 0.18
        } else if self.sup {
            -size * 0.30
        } else {
            0.0
        }
    }

    /// 字号 / 行高系数（只有上下标缩小）。
    ///
    /// 行内代码不缩字号：缩成 0.93 会让代码与同一行的正文基线错位。
    fn scale(self) -> f32 {
        if self.sub || self.sup {
            SCRIPT_SCALE
        } else {
            1.0
        }
    }
}

/// 链接点下去做什么：视觉完全一样（主题色 + 下划线），行为按实体类型分派。
#[derive(Debug, Clone, PartialEq, Eq)]
enum LinkTarget {
    /// `richTextUrl` / `richTextAnchorLink` / `richTextReferenceLink` → 浏览器打开。
    Url(String),
    /// `richTextEmailAddress` → `mailto:`。
    Email(String),
    /// mention / hashtag / cashtag / 卡号 / TON 地址 / 电话 → 复制原文。
    Copy(String),
    /// `richTextBotCommand`：交给 App——设置开着插进输入框，关着复制原文。
    BotCommand(String),
}

/// 清零 / NaN 字号兜底。
fn sane_size(size: f32) -> f32 {
    if size.is_finite() && size >= 6.0 {
        size.min(96.0)
    } else {
        14.0
    }
}

/// 可用宽度：请求宽度非法时给一个安全默认值，并保证不超过当前 `Ui` 的可用宽度。
fn usable_width(ui: &Ui, requested: f32) -> f32 {
    let available = ui.available_width();
    let mut width = if requested.is_finite() && requested > 0.0 {
        requested
    } else {
        240.0
    };
    if available.is_finite() && available > 1.0 {
        width = width.min(available);
    }
    width.max(8.0)
}

/// 把 `RichText` 树拍平成 item 序列（纯函数，方便单测）。
fn flatten(text: &RichText) -> Vec<Item> {
    let mut out = Vec::new();
    push_items(text, Style::default(), None, &mut out);
    out
}

fn push_items(text: &RichText, style: Style, link: Option<&LinkTarget>, out: &mut Vec<Item>) {
    match text {
        RichText::Plain(text) => push_plain(text, style, link, out),
        RichText::Concat(texts) => {
            for text in texts {
                push_items(text, style, link, out);
            }
        }
        RichText::Styled(kind, inner) => {
            let style = style.with(*kind);
            // 行内代码（`richTextFixed`）被包成「点击复制」超链接。
            // 内层已有链接时让链接优先，
            // 否则整个代码段挂一个 Copy 目标（各词共用，点哪都复制整段代码）。
            if *kind == RichStyle::Fixed && link.is_none() {
                let target = LinkTarget::Copy(inner.plain());
                push_items(inner, style, Some(&target), out);
            } else {
                push_items(inner, style, link, out);
            }
        }
        RichText::Link {
            kind,
            text,
            payload,
        } => {
            // 内层链接覆盖外层：嵌套链接在 TDLib 里不会出现，真出现就取最内层。
            let target = link_target(*kind, payload);
            push_items(text, style, target.as_ref().or(link), out);
        }
        RichText::MentionName { text, .. } => {
            // 没有「打开用户资料」的事件通道（`MessageUiEvent` 里只有跳会话 / 卡片 /
            // 投票 / 内联键盘），退化成复制显示文本，至少信息不丢。
            let target = LinkTarget::Copy(text.plain());
            push_items(text, style, Some(&target), out);
        }
        RichText::AnchorLink { text, anchor, url } => {
            let target = if url.is_empty() {
                LinkTarget::Copy(anchor.clone())
            } else {
                LinkTarget::Url(url.clone())
            };
            push_items(text, style, Some(&target), out);
        }
        RichText::ReferenceLink { text, url, .. } => {
            let target = (!url.is_empty()).then(|| LinkTarget::Url(url.clone()));
            push_items(text, style, target.as_ref(), out);
        }
        // `richTextReference` 定义不可见、`richTextDiff` 只看新文本。
        RichText::Reference { text, .. }
        | RichText::Diff { text, .. }
        | RichText::DateTime { text, .. } => push_items(text, style, link, out),
        RichText::CustomEmoji { id, alt } => {
            if !alt.is_empty() {
                out.push(Item::Emoji {
                    id: *id,
                    alt: alt.clone(),
                });
            }
        }
        RichText::Math(expression) => {
            if !expression.is_empty() {
                out.push(Item::Math {
                    expression: expression.clone(),
                });
            }
        }
        RichText::Button(button) => {
            // 按钮文字是空串就整颗按钮都不画（TDLib 可能下发空标签）。
            if !button.text.is_empty() {
                out.push(Item::Button {
                    button: button.clone(),
                });
            }
        }
        // 锚点定义不可见；未知变体渲染为空。
        RichText::Anchor(_) | RichText::Unsupported => {}
    }
}

/// 纯文本 → 词 / 空格 / 硬换行。
fn push_plain(text: &str, style: Style, link: Option<&LinkTarget>, out: &mut Vec<Item>) {
    let mut word = String::new();
    for ch in text.chars() {
        match ch {
            '\r' => {} // Windows 换行只认 '\n'
            '\n' => {
                flush_word(&mut word, style, link, out);
                out.push(Item::Break);
            }
            ch if ch.is_whitespace() => {
                flush_word(&mut word, style, link, out);
                out.push(Item::Space { style });
            }
            ch if is_breakable(ch) => {
                // CJK / 全角标点：逐字成词，任意两字之间都能换行。
                flush_word(&mut word, style, link, out);
                out.push(Item::Word {
                    text: ch.to_string(),
                    style,
                    link: link.cloned(),
                });
            }
            ch => word.push(ch),
        }
    }
    flush_word(&mut word, style, link, out);
}

fn flush_word(word: &mut String, style: Style, link: Option<&LinkTarget>, out: &mut Vec<Item>) {
    if word.is_empty() {
        return;
    }
    out.push(Item::Word {
        text: std::mem::take(word),
        style,
        link: link.cloned(),
    });
}

/// 可逐字断行的字符：CJK 表意文字 / 假名 / 谚文 / 全角形式（这些语言的排版规则）。
fn is_breakable(ch: char) -> bool {
    let c = ch as u32;
    (0x2E80..=0xA4CF).contains(&c)      // CJK 部首扩展 / 假名 / 表意文字 / 注音
        || (0xAC00..=0xD7AF).contains(&c) // 谚文音节
        || (0xF900..=0xFAFF).contains(&c) // CJK 兼容表意文字
        || (0xFE30..=0xFE4F).contains(&c) // CJK 兼容形式
        || (0xFF00..=0xFFEF).contains(&c) // 全角字母 / 标点
        || (0x20000..=0x2FA1F).contains(&c) // CJK 扩展 B–F 与兼容补充
}

/// 链接实体 → 点击行为。
fn link_target(kind: RichLinkKind, payload: &str) -> Option<LinkTarget> {
    if payload.is_empty() {
        return None;
    }
    Some(match kind {
        RichLinkKind::Url => LinkTarget::Url(payload.to_owned()),
        RichLinkKind::Email => LinkTarget::Email(payload.to_owned()),
        // mention / hashtag / cashtag / 银行卡号 / TON 地址 / 电话：
        // 都按「复制原文」处理（与需求一致；Telegram 里这些也是复制/插入输入框）。
        RichLinkKind::Mention
        | RichLinkKind::Hashtag
        | RichLinkKind::Cashtag
        | RichLinkKind::BankCard
        | RichLinkKind::TonAddress
        | RichLinkKind::Phone => LinkTarget::Copy(payload.to_owned()),
        // 机器人命令单独一路：点击后由 App 决定「插进输入框」还是「复制原文」
        // （设置 → 外观 → 聊天页面 → 点击机器人命令添加到输入框）。
        RichLinkKind::BotCommand => LinkTarget::BotCommand(payload.to_string()),
    })
}

/// 点击了消息里的 bot 命令（`/start` 之类），交给 App 决定去向。
pub(crate) fn emit_bot_command(ctx: &egui::Context, command: String) {
    ctx.data_mut(|data| {
        let mut commands = data
            .get_temp::<Vec<String>>(egui::Id::unique("tdeeeg-bot-command-events"))
            .unwrap_or_default();
        commands.push(command);
        data.insert_temp(egui::Id::unique("tdeeeg-bot-command-events"), commands);
    });
}

/// 取走本帧点击过的 bot 命令（App 在 `ui_bridge` 里统一处理）。
pub(crate) fn take_bot_commands(ctx: &egui::Context) -> Vec<String> {
    ctx.data_mut(|data| {
        data.remove_temp::<Vec<String>>(egui::Id::unique("tdeeeg-bot-command-events"))
            .unwrap_or_default()
    })
}

/// 执行链接动作。
fn activate(ctx: &egui::Context, target: &LinkTarget) {
    match target {
        LinkTarget::Url(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
        LinkTarget::Email(email) => ctx.open_url(egui::OpenUrl::new_tab(format!("mailto:{email}"))),
        LinkTarget::Copy(text) => ctx.copy_text(text.clone()),
        LinkTarget::BotCommand(command) => emit_bot_command(ctx, command.clone()),
    }
}

/// 剧透揭示状态的 key：只按「内容 + 字号」定位，不混入指针地址。
///
/// `RichText` 由消息模型持有、每帧重建时指针可能变化（虚拟列表滚出再滚回也会重建
/// 块对象）；若把指针地址算进 key，滚动 / 重绘后会换 key，已经点开的遮罩就会「复活」。
/// 改用内容哈希后同一块稳定；两条完全相同的剧透文本会共享揭示态（可接受）。
fn spoiler_id(text: &RichText, size: f32) -> egui::Id {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.plain().hash(&mut hasher);
    size.to_bits().hash(&mut hasher);
    egui::Id::unique(("rich-inline-spoiler", hasher.finish()))
}

// ───────────────────────────── 量宽 ─────────────────────────────

/// 一项内容的排版度量。
struct Measured {
    width: f32,
    height: f32,
    /// 文字类内容的基线偏移（相对内容顶端）；对象类（emoji / 按钮）为 `None`，垂直居中。
    ascent: Option<f32>,
    /// 已排好的 galley（文字 / 公式 / 按钮文字 / 省略号）。
    galley: Option<Arc<egui::Galley>>,
    /// 文内按钮排好版的内容（含前置 emoji / 标签 / 类型图标）。
    chip: Option<Arc<button_chip::LaidOut>>,
    /// 基线附加偏移（下标下移、上标上移）。
    dy: f32,
}

/// 单帧内共享的排版度量：同一个 (文本, 样式) 只排一次版。
///
/// epaint 自己也有 galley 缓存（按 `LayoutJob` 哈希），这里再缓存一层是为了少建
/// `LayoutJob`、少算一次哈希——一条 25 个块的消息每帧会有上千次量宽。
struct Measure {
    painter: egui::Painter,
    size: f32,
    color: Color32,
    text: HashMap<(String, Style, bool), Arc<egui::Galley>>,
    space: HashMap<Style, Arc<egui::Galley>>,
    math: HashMap<String, Arc<egui::Galley>>,
}

impl Measure {
    fn new(ui: &Ui, size: f32, color: Color32) -> Self {
        Self {
            painter: ui.painter().clone(),
            size,
            color,
            text: HashMap::new(),
            space: HashMap::new(),
            math: HashMap::new(),
        }
    }

    /// 基础行高（覆盖了 `line_height`，所以 galley 高度 = 这个值）。
    fn line_height(&self) -> f32 {
        (self.size * LINE_FACTOR).max(1.0)
    }

    fn font_id(&self, style: Style) -> FontId {
        let size = (self.size * style.scale()).max(1.0);
        if style.code {
            // 行内代码是「等宽 + 强调字重」：egui 的 FontId 没有字重，只能换到系统
            // Bold 等宽面（`theme::mono_bold_font` 在没有 Bold 面时退回常规等宽）。
            // 字号跟正文一致（只叠 Monospace，不缩字号）。
            theme::mono_bold_font(self.size)
        } else {
            FontId::proportional(size)
        }
    }

    /// 样式 / 链接 / 主题 → `TextFormat`（所有降级都在这里集中）。
    fn format(&self, style: Style, linked: bool) -> egui::TextFormat {
        let base = self.color;
        // 优先级：行内代码 > 链接 > 粗体 > 正文。
        // 行内代码自带 `CodeForeground`（不给它链接色 / 下划线）
        // 它身上的 Copy 目标只是为了「点击复制」，不改变外观。
        //
        // 强调色统一用 `theme::link()`（固定链接蓝 #168ACD，深色提亮），**不跟
        // `theme::brand()`（用户主题色）走**：
        // - 同一条消息里的 #话题标签、@提及、频道名全是这一条蓝；
        // - 换主题色（绿 / 紫 / 橙）时消息正文里的标签不该跟着染成主题色，
        //   否则同一行里标签、行内代码、引用竖条会各取一个强调色。
        let color = if style.code {
            // 行内代码是「可点击复制的等宽实体」，跟标签同色；用 35% 混进正文色
            // 保留一点「代码」的弱化感（纯链接蓝在整行等宽字里过于抢眼）。
            theme::blend(base, theme::link(), 0.35)
        } else if linked {
            theme::link()
        } else if style.bold {
            // 加粗降级：egui 默认字体族没有 bold 字重（`text.rs::emphatic` 同款私有实现）。
            emphatic(base)
        } else {
            base
        };
        let background = if style.marked {
            marked_bg()
        } else {
            Color32::TRANSPARENT
        };
        // 行内代码的 Copy 目标不画下划线，装饰色跟它自己的文字色；
        // 其余链接（URL / 邮箱 / mention / hashtag / cashtag / 命令 / 电话）用链接蓝，
        // 下划线装饰色与文字色同源，避免「蓝字灰线」。
        let deco = if linked && !style.code {
            theme::link()
        } else {
            color
        };
        egui::TextFormat {
            font_id: self.font_id(style),
            color,
            background,
            // 等宽（`richTextFixed`）没有下划线，链接叠在等宽上也不画。
            italics: style.italic,
            underline: if (linked || style.underline) && !style.code {
                Stroke::new(1.0, deco)
            } else {
                Stroke::NONE
            },
            strikethrough: if style.strike {
                Stroke::new(1.0, deco)
            } else {
                Stroke::NONE
            },
            line_height: Some((self.size * LINE_FACTOR * style.scale()).max(1.0)),
            ..Default::default()
        }
    }

    /// 行内公式：等宽 + 斜体近似（TDLib 只给 LaTeX 源码，项目没有公式排版引擎），
    /// 字号跟基准一致、颜色略深（失败回落也是当文本画）。
    ///
    /// **不用 [`theme::link`]**：公式不是可点击实体（走 `LatexFormula` + KaTeX
    /// 不是 `<a>`），染成链接蓝反而误导读起来像「点得开」。这里仍按「正文色压深
    /// 一档」的纯文本降级处理，也不跟主题色走。
    fn math_format(&self) -> egui::TextFormat {
        egui::TextFormat {
            font_id: FontId::new(self.size, FontFamily::Monospace),
            color: theme::blend(self.color, Color32::BLACK, 0.18),
            italics: true,
            line_height: Some(self.line_height()),
            ..Default::default()
        }
    }

    fn galley(&mut self, text: &str, style: Style, linked: bool) -> Arc<egui::Galley> {
        let key = (text.to_owned(), style, linked);
        if let Some(galley) = self.text.get(&key) {
            return galley.clone();
        }
        let mut job = egui::text::LayoutJob::default();
        // 词是断行的最小单位：这里量的是「整个词的自然宽度」，所以不限宽。
        job.wrap.max_width = f32::INFINITY;
        job.append(text, 0.0, self.format(style, linked));
        let galley = self.painter.layout_job(job);
        self.text.insert(key, galley.clone());
        galley
    }

    fn measured_text(&mut self, text: &str, style: Style, linked: bool) -> Measured {
        let galley = self.galley(text, style, linked);
        let size = galley.size();
        Measured {
            width: size.x.max(0.0),
            height: size.y.max(1.0),
            ascent: Some(galley_ascent(&galley).unwrap_or(size.y * 0.78)),
            galley: Some(galley),
            chip: None,
            dy: style.shift(self.size),
        }
    }

    fn measured_space(&mut self, style: Style) -> Measured {
        let galley = if let Some(galley) = self.space.get(&style) {
            galley.clone()
        } else {
            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = f32::INFINITY;
            job.append(" ", 0.0, self.format(style, false));
            let galley = self.painter.layout_job(job);
            self.space.insert(style, galley.clone());
            galley
        };
        let size = galley.size();
        Measured {
            // 有的字体把空格画成 0 宽：给一个下限，避免词与词粘在一起。
            width: size.x.max(self.size * 0.18),
            height: size.y.max(self.line_height()),
            ascent: Some(galley_ascent(&galley).unwrap_or(size.y * 0.78)),
            // 空格本身画不出字形，但保留 galley 是为了让等宽 / 高亮底色能连过空格。
            galley: Some(galley),
            chip: None,
            dy: 0.0,
        }
    }

    fn measured_emoji(&self) -> Measured {
        let side = (self.size * EMOJI_SCALE).clamp(8.0, 128.0);
        Measured {
            width: side,
            height: side,
            ascent: None,
            galley: None,
            chip: None,
            dy: 0.0,
        }
    }

    fn measured_math(&mut self, expression: &str) -> Measured {
        let galley = if let Some(galley) = self.math.get(expression) {
            galley.clone()
        } else {
            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = f32::INFINITY;
            job.append(expression, 0.0, self.math_format());
            let galley = self.painter.layout_job(job);
            self.math.insert(expression.to_owned(), galley.clone());
            galley
        };
        let size = galley.size();
        Measured {
            width: size.x.max(0.0),
            height: size.y.max(1.0),
            ascent: Some(galley_ascent(&galley).unwrap_or(size.y * 0.78)),
            galley: Some(galley),
            chip: None,
            dy: 0.0,
        }
    }

    /// 文内按钮：整块交给 [`button_chip`]（配色 / 类型图标 / 自定义 emoji 实体）。
    ///
    /// chip 是原子的、不参与断行：标签比整行还宽时由 `button_chip` 加「…」，
    /// 免得一个长标签把气泡顶出可视区（按钮标签也受按钮宽度约束）。
    fn measured_button(&mut self, button: &InlineKeyboardButton, max_w: f32) -> Measured {
        // 模板把按钮字号固定成 14（`FontSize="14"`），不随正文缩小。
        let text_size = self.size.max(9.0);
        let metrics = BUTTON_METRICS;
        let laid = button_chip::LaidOut::new(&self.painter, button, text_size, max_w, metrics);
        Measured {
            width: laid.size.x.min(max_w.max(text_size)),
            height: laid.size.y,
            ascent: None,
            galley: None,
            chip: Some(Arc::new(laid)),
            dy: 0.0,
        }
    }

    /// 一项 → 若干度量结果（只有超长「单词」会被切成多段）。
    fn fragments(&mut self, item: &Item, max_w: f32) -> Vec<Measured> {
        match item {
            Item::Word { text, style, link } => {
                let linked = link.is_some();
                let measured = self.measured_text(text, *style, linked);
                if measured.width <= max_w || text.chars().count() <= 1 {
                    return vec![measured];
                }
                self.chunk_text(text, *style, linked, max_w)
            }
            Item::Space { style } => vec![self.measured_space(*style)],
            Item::Emoji { .. } => {
                let mut measured = self.measured_emoji();
                // 极窄容器里别让表情把气泡顶宽：缩小到可用宽度。
                measured.width = measured.width.min(max_w.max(16.0));
                measured.height = measured.width;
                vec![measured]
            }
            Item::Math { expression } => vec![self.measured_math(expression)],
            Item::Button { button } => vec![self.measured_button(button, max_w)],
            Item::Ellipsis => vec![self.measured_text("…", Style::default(), false)],
            Item::Break => Vec::new(),
        }
    }

    /// 把比整行还宽的「词」（长 URL、无空格长串）按字符切块，避免溢出气泡。
    ///
    /// 逐字符累加宽度而不是逐前缀重排，是为了不让这里变成 O(n²)；
    /// 切块后各段单独排版，代价是丢掉字符间 kerning（长串本来也没有）。
    fn chunk_text(&mut self, text: &str, style: Style, linked: bool, max_w: f32) -> Vec<Measured> {
        let mut out = Vec::new();
        let mut start = 0usize;
        let mut width = 0.0f32;
        for (index, ch) in text.char_indices() {
            let mut buf = [0u8; 4];
            let advance = self
                .measured_text(ch.encode_utf8(&mut buf), style, linked)
                .width;
            if width > 0.0 && width + advance > max_w {
                if index > start {
                    let piece = text[start..index].to_owned();
                    out.push(self.measured_text(&piece, style, linked));
                }
                start = index;
                width = 0.0;
            }
            width += advance;
        }
        if start < text.len() {
            let piece = text[start..].to_owned();
            out.push(self.measured_text(&piece, style, linked));
        }
        out
    }
}

/// 取 galley 第一条行的基线偏移（epaint 的 `Glyph::pos.y` 就是相对行顶的基线）。
fn galley_ascent(galley: &egui::Galley) -> Option<f32> {
    let row = galley.rows.first()?;
    let glyph = row.row.glyphs.first()?;
    Some(row.pos.y + glyph.pos.y)
}

// ───────────────────────────── 断行 ─────────────────────────────

/// 行内一项的最终位置信息。
struct LineItem<'a> {
    item: &'a Item,
    width: f32,
    height: f32,
    ascent: Option<f32>,
    galley: Option<Arc<egui::Galley>>,
    chip: Option<Arc<button_chip::LaidOut>>,
    dy: f32,
}

impl<'a> LineItem<'a> {
    fn new(item: &'a Item, measured: Measured) -> Self {
        Self {
            item,
            width: measured.width,
            height: measured.height,
            ascent: measured.ascent,
            galley: measured.galley,
            chip: measured.chip,
            dy: measured.dy,
        }
    }
}

/// 一行。
struct Line<'a> {
    items: Vec<LineItem<'a>>,
    width: f32,
    height: f32,
    /// 基线相对行顶的偏移。
    baseline: f32,
}

impl Line<'_> {
    /// 内容变化后重算宽度 / 行高 / 基线（截断加省略号时用）。
    fn recompute(&mut self, base_h: f32) {
        let mut width = 0.0f32;
        let mut text_ascent = 0.0f32;
        let mut text_extent = 0.0f32;
        let mut object_height = 0.0f32;
        for item in &self.items {
            width += item.width;
            match item.ascent {
                Some(ascent) => {
                    text_ascent = text_ascent.max(ascent);
                    text_extent = text_extent.max(item.height);
                }
                None => object_height = object_height.max(item.height),
            }
        }
        self.width = width;
        self.height = text_extent.max(object_height).max(base_h).max(1.0);
        self.baseline = if text_extent > 0.0 {
            // 行里有更高的对象（按钮 / emoji）时，文字块整体在行内垂直居中。
            text_ascent + (self.height - text_extent) * 0.5
        } else {
            self.height * 0.5
        };
    }
}

/// 装行过程中的半成品行。
#[derive(Default)]
struct LineBuilder<'a> {
    items: Vec<LineItem<'a>>,
    /// 已装入内容的宽度（增量维护，避免每装一项都重算一遍）。
    width: f32,
}

impl<'a> LineBuilder<'a> {
    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn width(&self) -> f32 {
        self.width
    }

    fn push(&mut self, item: LineItem<'a>) {
        self.width += item.width;
        self.items.push(item);
    }

    /// 换行前丢掉行尾空白（否则宽度统计会把空格算进去）。
    fn trim_trailing_spaces(&mut self) {
        while matches!(
            self.items.last().map(|item| item.item),
            Some(Item::Space { .. })
        ) {
            if let Some(item) = self.items.pop() {
                self.width -= item.width;
            }
        }
    }

    fn finish(mut self, base_h: f32) -> Line<'a> {
        self.trim_trailing_spaces();
        let mut line = Line {
            items: self.items,
            width: 0.0,
            height: 0.0,
            baseline: 0.0,
        };
        line.recompute(base_h);
        line
    }
}

/// 贪心装行：返回 (行列表, 是否因 `max_lines` 截断)。
fn layout<'a>(
    items: &'a [Item],
    max_w: f32,
    base_h: f32,
    max_lines: Option<usize>,
    measure: &mut Measure,
) -> (Vec<Line<'a>>, bool) {
    let max_w = max_w.max(4.0);
    let mut lines: Vec<Line<'a>> = Vec::new();
    let mut builder = LineBuilder::default();
    let mut truncated = false;
    for item in items {
        // 已经排满 `max_lines` 行：后面的内容直接不排（预览 / 摘要省算力）。
        if max_lines.is_some_and(|limit| lines.len() >= limit) {
            truncated = true;
            break;
        }
        match item {
            Item::Break => {
                lines.push(builder.finish(base_h));
                builder = LineBuilder::default();
            }
            Item::Space { style } => {
                // 行首空格不占位（和浏览器的空白折叠等价）。
                if builder.is_empty() {
                    continue;
                }
                let measured = measure.measured_space(*style);
                builder.push(LineItem::new(item, measured));
            }
            other => {
                for measured in measure.fragments(other, max_w) {
                    if !builder.is_empty() && builder.width() + measured.width > max_w {
                        lines.push(builder.finish(base_h));
                        builder = LineBuilder::default();
                    }
                    builder.push(LineItem::new(other, measured));
                }
            }
        }
    }
    if !builder.is_empty() {
        if max_lines.is_some_and(|limit| lines.len() >= limit) {
            truncated = true;
        } else {
            lines.push(builder.finish(base_h));
        }
    }
    (lines, truncated)
}

// ───────────────────────────── 绘制 ─────────────────────────────

/// 绘制所需的版式参数。
struct LayoutInfo {
    indent: f32,
    content_max: f32,
    centered: bool,
    right: bool,
    /// 本段文本的稳定身份（消息 id + 块 key）：剧透粒子种子不能取屏幕坐标。
    seed: u64,
}

fn paint_lines(
    ui: &Ui,
    response: &egui::Response,
    lines: &[Line<'_>],
    opts: &TextOpts,
    info: &LayoutInfo,
    spoiler: Option<(egui::Id, crate::ui::components::spoiler::RevealPhase)>,
) {
    let painter = ui.painter().clone();
    let ctx = ui.ctx();
    let now = ui.input(|input| input.time);
    let phase = spoiler
        .map(|(_, phase)| phase)
        .unwrap_or(crate::ui::components::spoiler::RevealPhase::Revealed);
    let revealed = matches!(phase, crate::ui::components::spoiler::RevealPhase::Revealed);
    // 揭示动画：整段 RichText 的中心向外扩的洞口；正文与遮罩共用同一个洞口。
    let hole = match phase {
        crate::ui::components::spoiler::RevealPhase::Revealing(progress) => Some(
            crate::ui::components::spoiler::reveal_hole(response.rect, progress),
        ),
        _ => None,
    };
    let mut y = response.rect.top();
    for (line_no, line) in lines.iter().enumerate() {
        let offset = if info.centered {
            ((info.content_max - line.width) * 0.5).max(0.0)
        } else if info.right {
            (info.content_max - line.width).max(0.0)
        } else {
            0.0
        };
        let line_top = y;
        let baseline = line_top + line.baseline;
        // 剧透遮挡块的垂直范围：同一个连续剧透段内的空格也要盖住，否则词与词
        // 之间会露出白色缝隙（一整段 spoiler 字体，没有缝隙）。
        let mut spoiler_band: Option<(f32, f32)> = None;
        let mut x = response.rect.left() + info.indent + offset;
        for (item_no, item) in line.items.iter().enumerate() {
            let id = response.id.with(("rich-inline", line_no, item_no));
            match item.item {
                Item::Break => {}
                Item::Space { style } => {
                    if style.spoiler && !revealed {
                        // 沿用前一个剧透词的遮挡范围；行首空格已在装行时丢掉。
                        if let Some((top, height)) = spoiler_band {
                            let rect = Rect::from_min_size(
                                egui::pos2(x, top),
                                egui::vec2(item.width, height),
                            );
                            let seed = info.seed ^ ((line_no as u64) << 20) ^ (item_no as u64);
                            if let Some(hole) = hole {
                                crate::ui::components::spoiler::paint_seeded_outside(
                                    ui,
                                    rect,
                                    CornerRadius::same(3),
                                    now,
                                    crate::ui::components::spoiler::text_style(opts.color),
                                    seed,
                                    hole,
                                );
                            } else {
                                crate::ui::components::spoiler::paint_seeded(
                                    ui,
                                    rect,
                                    CornerRadius::same(3),
                                    now,
                                    crate::ui::components::spoiler::text_style(opts.color),
                                    seed,
                                );
                            }
                        }
                    } else if let Some(galley) = &item.galley {
                        // 空格没有字形，但画 galley 才能让等宽 / 高亮底色连过空格。
                        let ascent = item.ascent.unwrap_or(item.height * 0.78);
                        painter.galley(
                            egui::pos2(x, baseline - ascent + item.dy),
                            galley.clone(),
                            opts.color,
                        );
                    }
                }
                Item::Word { style, link, .. } => {
                    let ascent = item.ascent.unwrap_or(item.height * 0.78);
                    let top = baseline - ascent + item.dy;
                    let rect = Rect::from_min_size(
                        egui::pos2(x, top),
                        egui::vec2(item.width, item.height),
                    );
                    let hidden = style.spoiler && !revealed;
                    if hidden {
                        let seed = info.seed ^ ((line_no as u64) << 20) ^ (item_no as u64);
                        if let Some(hole) = hole {
                            // 中央向外揭示中：洞口内露出原文，洞口外继续画遮罩。
                            if let Some(galley) = &item.galley {
                                let clip = rect.intersect(hole).intersect(painter.clip_rect());
                                if clip.width() > 0.2 && clip.height() > 0.2 {
                                    painter.with_clip_rect(clip).galley(
                                        egui::pos2(x, top),
                                        galley.clone(),
                                        opts.color,
                                    );
                                }
                            }
                            crate::ui::components::spoiler::paint_seeded_outside(
                                ui,
                                rect,
                                CornerRadius::same(3),
                                now,
                                crate::ui::components::spoiler::text_style(opts.color),
                                seed,
                                hole,
                            );
                        } else {
                            // 未揭示：粒子块完整盖住文字，点击后统一点开本段剧透。
                            crate::ui::components::spoiler::paint_seeded(
                                ui,
                                rect,
                                CornerRadius::same(3),
                                now,
                                crate::ui::components::spoiler::text_style(opts.color),
                                seed,
                            );
                        }
                        spoiler_band = Some((top, item.height));
                        if hole.is_none() {
                            if let Some((key, _)) = spoiler {
                                let hit = ui.interact(rect, id, Sense::click());
                                if hit.hovered() {
                                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if hit.clicked() {
                                    crate::ui::components::spoiler::reveal(ctx, key, now);
                                }
                            }
                        }
                    } else if let Some(galley) = &item.galley {
                        painter.galley(egui::pos2(x, top), galley.clone(), opts.color);
                        if let Some(target) = link {
                            let hit = ui
                                .interact(rect, id, Sense::click())
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            // 复制类链接 hover 时提示「复制」（走 tr_own 保持多语言）。
                            let hit = if matches!(target, LinkTarget::Copy(_)) {
                                hit.on_hover_text(crate::i18n::tr_own("复制"))
                            } else {
                                hit
                            };
                            if hit.clicked() {
                                activate(ctx, target);
                            }
                        }
                    }
                }
                Item::Ellipsis | Item::Math { .. } => {
                    let ascent = item.ascent.unwrap_or(item.height * 0.78);
                    let top = baseline - ascent + item.dy;
                    if let Some(galley) = &item.galley {
                        painter.galley(egui::pos2(x, top), galley.clone(), opts.color);
                    }
                }
                Item::Emoji { id, .. } => {
                    let top = line_top + (line.height - item.height) * 0.5;
                    let rect = Rect::from_min_size(
                        egui::pos2(x, top),
                        egui::vec2(item.width, item.height),
                    );
                    if !crate::ui::components::emoji::paint_cached(ui, *id, rect) {
                        // 没缓存：画共享骨架；App 每帧用 `take_missing_custom_emojis`
                        // 汇总后补下载（这里不自己发请求）。
                        crate::ui::components::sticker::paint_placeholder(ui, rect, None);
                    }
                }
                Item::Button { button } => {
                    let top = line_top + (line.height - item.height) * 0.5;
                    let rect = Rect::from_min_size(
                        egui::pos2(x, top),
                        egui::vec2(item.width, item.height),
                    );
                    // 底色 / 类型图标 / 自定义 emoji 实体统一由 `button_chip` 画，
                    // 与按钮行、内联键盘是同一套视觉（共用一个
                    // `ReplyMarkupInlineButton.SetButton`）。
                    if let Some(chip) = &item.chip {
                        chip.paint(ui, rect);
                    }
                    if button_chip::is_disabled(&button.kind) {
                        continue;
                    }
                    let hit = ui
                        .interact(rect, id, Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let hit = match button_chip::tooltip(button) {
                        Some(url) => hit.on_hover_text(url),
                        None => hit,
                    };
                    if hit.clicked() {
                        // 消息 id 由消息行绘制时写入（见 `set_current_message_id`）；
                        // 没写就只画不派发，避免发出 id 错误的事件。
                        if let Some(message_id) = current_message_id(ui) {
                            push_message_event(
                                ctx,
                                MessageUiEvent::InlineKeyboard {
                                    message_id,
                                    button: button.clone(),
                                },
                            );
                        }
                    }
                }
            }
            x += item.width;
        }
        y += line.height;
    }
}

// ───────────────────────── 主题色（`text.rs` 私有实现的本文件版本）─────────────

/// 加粗降级：egui 默认字体族没有 bold 字重，用「浅色加深 / 深色提亮」制造强调。
/// `text.rs::emphatic` 是私有的，这里保持一致（粗体实际用 SemiBold 表现）。
fn emphatic(color: Color32) -> Color32 {
    if theme::is_dark() {
        theme::blend(color, Color32::WHITE, 0.35)
    } else {
        theme::blend(color, Color32::BLACK, 0.55)
    }
}

/// `<mark>` 高亮底：硬编码 PaleGoldenrod（不跟主题），本项目按主题色走
/// 取「主题色淡底再压一档」，浅色 / 深色下都读得清。
///
/// 这里**保留 `theme::brand()`**：高亮底是「块级强调」，不是可点击实体
/// （标签 / 提及 / 链接才归 [`theme::link`]）。底色跟着用户主题色走才符合
/// 「强调色 = 用户选的主题色」的直觉；换成固定链接蓝会让高亮底与标签文字撞色，
/// 标签压在同色淡底上直接糊成一片。
fn marked_bg() -> Color32 {
    let t = if theme::is_dark() { 0.34 } else { 0.22 };
    theme::blend(theme::window_bg(), theme::brand(), t)
}

// ───────────────────────────── 事件 ─────────────────────────────

/// 把消息部件事件放进本帧的事件队列。
///
/// `ui/message/mod.rs::emit_message_event` 是模块私有函数，这里按同一份契约写入
/// （同一个 `egui::Id`），由 `crate::ui::pages::message::take_events` 统一取走。
fn push_message_event(ctx: &egui::Context, event: MessageUiEvent) {
    ctx.data_mut(|data| {
        let mut events = data
            .get_temp::<Vec<MessageUiEvent>>(egui::Id::unique("tdeeeg-message-events"))
            .unwrap_or_default();
        events.push(event);
        data.insert_temp(egui::Id::unique("tdeeeg-message-events"), events);
    });
}

// ───────────────────────────── 单测 ─────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// 拍平断言用：默认样式的词。
    fn word(text: &str) -> Item {
        Item::Word {
            text: text.to_owned(),
            style: Style::default(),
            link: None,
        }
    }

    fn bold(text: &str) -> RichText {
        RichText::Styled(RichStyle::Bold, Box::new(RichText::Plain(text.to_owned())))
    }

    #[test]
    fn flattens_bold_space_and_link() {
        let text = RichText::Concat(vec![
            bold("a"),
            RichText::Plain(" ".to_owned()),
            RichText::Link {
                kind: RichLinkKind::Url,
                text: Box::new(RichText::Plain("b".to_owned())),
                payload: "https://example.com".to_owned(),
            },
        ]);
        let items = flatten(&text);
        assert_eq!(
            items,
            vec![
                Item::Word {
                    text: "a".to_owned(),
                    style: Style {
                        bold: true,
                        ..Style::default()
                    },
                    link: None,
                },
                Item::Space {
                    style: Style::default()
                },
                Item::Word {
                    text: "b".to_owned(),
                    style: Style::default(),
                    link: Some(LinkTarget::Url("https://example.com".to_owned())),
                },
            ]
        );
    }

    #[test]
    fn flattens_plain_text_cjk_and_newlines() {
        let items = flatten(&RichText::Plain("你好\nab cd".to_owned()));
        assert_eq!(
            items,
            vec![
                // CJK 逐字成词，才能任意两字之间换行
                word("你"),
                word("好"),
                Item::Break,
                word("ab"),
                Item::Space {
                    style: Style::default()
                },
                word("cd"),
            ]
        );
    }

    #[test]
    fn nested_styles_accumulate_and_links_keep_payload() {
        // Bold[Italic[Link[Email["x"]]]]
        let text = bold("");
        let _ = text;
        let inner = RichText::Styled(
            RichStyle::Italic,
            Box::new(RichText::Link {
                kind: RichLinkKind::Email,
                text: Box::new(RichText::Plain("x".to_owned())),
                payload: "a@b.c".to_owned(),
            }),
        );
        let items = flatten(&RichText::Styled(RichStyle::Bold, Box::new(inner)));
        assert_eq!(
            items,
            vec![Item::Word {
                text: "x".to_owned(),
                style: Style {
                    bold: true,
                    italic: true,
                    ..Style::default()
                },
                link: Some(LinkTarget::Email("a@b.c".to_owned())),
            }]
        );
    }

    #[test]
    fn flattens_real_tdlib_button_and_custom_emoji_shape() {
        // 与 `docs/fixtures/saved_rich_message.json` 的 blocks[18] 同形（截取前段）：
        // 5 个 richTextButton + 自定义 emoji 混排。
        let value: serde_json::Value = serde_json::from_str(
            r#"{
                "@type": "richTexts",
                "texts": [
                    {"@type": "richTextButton", "button": {
                        "@type": "inlineButton",
                        "style": {"@type": "buttonStylePrimary"},
                        "text": {"@type": "richTextPlain", "text": "按钮"},
                        "type": {"@type": "inlineKeyboardButtonTypeUrl", "url": "http://t.me/"}}},
                    {"@type": "richTextPlain", "text": " "},
                    {"@type": "richTextCustomEmoji",
                     "alternative_text": "👀", "custom_emoji_id": "6321186876019443897"}
                ]
            }"#,
        )
        .expect("测试 JSON 应合法");
        let items = flatten(&RichText::from_json(&value, 0));
        assert_eq!(items.len(), 3);
        match &items[0] {
            Item::Button { button } => {
                assert_eq!(button.text, "按钮");
                assert_eq!(button.style, "buttonStylePrimary");
                assert_eq!(button.url.as_deref(), Some("http://t.me/"));
            }
            other => panic!("第一项应为文内按钮，实际 {other:?}"),
        }
        assert!(matches!(items[1], Item::Space { .. }));
        assert_eq!(
            items[2],
            Item::Emoji {
                id: 6_321_186_876_019_443_897,
                alt: "👀".to_owned()
            }
        );
    }

    #[test]
    fn invisible_variants_flatten_to_nothing() {
        assert!(flatten(&RichText::Unsupported).is_empty());
        assert!(flatten(&RichText::Plain(String::new())).is_empty());
        assert!(flatten(&RichText::Anchor("top".to_owned())).is_empty());
        assert!(flatten(&RichText::Concat(vec![
            RichText::Plain(String::new()),
            RichText::Anchor("x".to_owned()),
        ]))
        .is_empty());
        // 只有空白的文本不产生任何可见 item（排版阶段会整块跳过）。
        assert_eq!(
            flatten(&RichText::Plain("   ".to_owned())),
            vec![
                Item::Space {
                    style: Style::default()
                },
                Item::Space {
                    style: Style::default()
                },
                Item::Space {
                    style: Style::default()
                },
            ]
        );
    }

    #[test]
    fn link_targets_follow_entity_kind() {
        assert_eq!(
            link_target(RichLinkKind::Url, "https://a.b"),
            Some(LinkTarget::Url("https://a.b".to_owned()))
        );
        assert_eq!(
            link_target(RichLinkKind::Email, "a@b.c"),
            Some(LinkTarget::Email("a@b.c".to_owned()))
        );
        for kind in [
            RichLinkKind::Mention,
            RichLinkKind::Hashtag,
            RichLinkKind::Cashtag,
            RichLinkKind::BankCard,
            RichLinkKind::TonAddress,
            RichLinkKind::Phone,
        ] {
            assert_eq!(
                link_target(kind, "p"),
                Some(LinkTarget::Copy("p".to_owned())),
                "{kind:?} 应复制原文"
            );
        }
        // bot 命令单独一路：点击交给 App（设置开着插输入框、关着复制原文），
        // 不再是纯 Copy。
        assert_eq!(
            link_target(RichLinkKind::BotCommand, "p"),
            Some(LinkTarget::BotCommand("p".to_string()))
        );
        // 空 payload 不产生链接（避免点了没反应还带下划线）。
        assert_eq!(link_target(RichLinkKind::Url, ""), None);
    }

    /// 无 GUI 冒烟测试：在离屏 `egui::Context` 里真排一遍版，确认
    /// 「中文 + 英文 + 公式 + 换行 + 超长单词 + 按钮」不会 panic、不会退化成 0 尺寸。
    #[test]
    fn draw_is_panic_free_headless() {
        let ctx = egui::Context::default();
        let text = RichText::Concat(vec![
            bold("粗体"),
            RichText::Plain(" mixed 中英 text ".to_owned()),
            RichText::CustomEmoji {
                id: 6_321_186_876_019_443_897,
                alt: "👀".to_owned(),
            },
            RichText::Math("x^2+y^2".to_owned()),
            RichText::Plain("\n".to_owned()),
            RichText::Plain("https://example.com/very/long/path/without/any/space".to_owned()),
            RichText::Button(InlineKeyboardButton {
                text: "一个非常非常长的按钮标签".to_owned(),
                style: "buttonStylePrimary".to_owned(),
                kind: "inlineKeyboardButtonTypeCallback".to_owned(),
                ..Default::default()
            }),
        ]);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let opts = TextOpts::body(180.0);
            let response = draw(ui, &text, &opts);
            assert!(response.rect.height() > 0.0, "内容应占至少一行高度");
            // 极窄 / 非法宽度也不能 panic。
            for width in [1.0_f32, -5.0, f32::NAN, f32::INFINITY] {
                let mut narrow = TextOpts::body(width);
                narrow.max_lines = Some(1);
                let response = draw(ui, &text, &narrow);
                assert!(response.rect.height() >= 0.0);
            }
        });
        // 没有渲染后端接手纹理增量：显式清掉，否则 `TexturesDelta` 析构会 panic。
        output.textures_delta.clear();
    }

    /// 与 `docs/fixtures/saved_rich_message.json` 的 blocks[18] 同形的整行：
    /// 5 个 `richTextButton`（含一个带自定义 emoji 的标签）+ 空格混排。
    fn fixture_button_row() -> RichText {
        let value: serde_json::Value = serde_json::from_str(
            r#"{
                "@type": "richTexts",
                "texts": [
                    {"@type": "richTextButton", "button": {
                        "@type": "inlineButton", "style": {"@type": "buttonStylePrimary"},
                        "text": {"@type": "richTextPlain", "text": "按钮"},
                        "type": {"@type": "inlineKeyboardButtonTypeUrl", "url": "http://t.me/"}}},
                    {"@type": "richTextButton", "button": {
                        "@type": "inlineButton", "style": {"@type": "buttonStyleDefault"},
                        "text": {"@type": "richTextPlain", "text": "按钮"},
                        "type": {"@type": "inlineKeyboardButtonTypeCopyText", "text": "按钮"}}},
                    {"@type": "richTextButton", "button": {
                        "@type": "inlineButton", "style": {"@type": "buttonStyleDanger"},
                        "text": {"@type": "richTextPlain", "text": "按钮"},
                        "type": {"@type": "inlineKeyboardButtonTypeCopyText", "text": "按钮"}}},
                    {"@type": "richTextPlain", "text": " "},
                    {"@type": "richTextButton", "button": {
                        "@type": "inlineButton", "style": {"@type": "buttonStyleSuccess"},
                        "text": {"@type": "richTextPlain", "text": "按钮"},
                        "type": {"@type": "inlineKeyboardButtonTypeCopyText", "text": "按钮"}}},
                    {"@type": "richTextPlain", "text": " "},
                    {"@type": "richTextButton", "button": {
                        "@type": "inlineButton", "style": {"@type": "buttonStyleDefault"},
                        "text": {"@type": "richTexts", "texts": [
                            {"@type": "richTextPlain", "text": "emoji"},
                            {"@type": "richTextCustomEmoji",
                             "alternative_text": "👀", "custom_emoji_id": "6321186876019443897"}]},
                        "type": {"@type": "inlineKeyboardButtonTypeCopyText", "text": "emoji👀"}}}
                ]
            }"#,
        )
        .expect("测试 JSON 应合法");
        RichText::from_json(&value, 0)
    }

    /// 目标行的排版结果：内容列宽度下应当排成**一行** chip，窄宽度下才换行。
    #[test]
    fn fixture_button_row_is_one_line_of_chips() {
        let ctx = egui::Context::default();
        let text = fixture_button_row();
        let mut wide_h = 0.0_f32;
        let mut narrow_h = 0.0_f32;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            wide_h = draw(ui, &text, &TextOpts::body(540.0)).rect.height();
            narrow_h = draw(ui, &text, &TextOpts::body(120.0)).rect.height();
        });
        output.textures_delta.clear();
        // 单行 chip 的高度 = 12pt 文字行高 + 上下内边距 5×2 + 描边；两行必然 > 45。
        assert!(
            wide_h > 0.0 && wide_h < 45.0,
            "宽 540 应排成一行，实际高 {wide_h}"
        );
        assert!(narrow_h > 45.0, "宽 120 应换行成多行，实际高 {narrow_h}");
    }

    /// 链接类实体（URL / 邮箱 / mention / hashtag / cashtag / 命令 / 电话）用**固定**
    /// 链接蓝，不跟用户主题色走；下划线装饰色与文字色同源。
    ///
    /// 若跟主题色走，频道名会一起变色，还会和引用块竖条 / 右上角引号凑成三种强调色。
    /// 这些实体和发送者名是同一条 `#168ACD`。
    #[test]
    fn link_entities_use_fixed_link_blue() {
        let previous_dark = theme::is_dark();
        // 默认主题色 #2aabee 与链接蓝 #168ACD 是两个色值：实现如果还走
        // `theme::brand()`，下面的断言会直接失败，不需要额外改主题色
        // （改全局 accent 会和其他并行测试抢状态）。
        for dark in [false, true] {
            theme::set_dark(dark);
            egui::__run_test_ui(|ui| {
                let measure = Measure::new(ui, 14.0, theme::text_primary());
                // hashtag / mention / 命令都走 `linked = true`（见 `link_target`）。
                let linked = measure.format(Style::default(), true);
                assert_ne!(
                    linked.color,
                    theme::brand(),
                    "链接色不能跟用户主题色（dark={dark}）"
                );
                assert_eq!(
                    linked.color,
                    theme::link(),
                    "链接 / 标签文字色应为固定链接蓝（dark={dark}）"
                );
                assert_eq!(
                    linked.underline.color,
                    theme::link(),
                    "下划线装饰色应与文字同源（dark={dark}）"
                );

                // 行内代码：同样是「可点击复制的实体」，只换链接蓝那一份强调色，
                // 混 35% 正文色弱化；不画下划线（无下划线）。
                let code = Style {
                    code: true,
                    ..Style::default()
                };
                let code_format = measure.format(code, true);
                assert_eq!(
                    code_format.color,
                    theme::blend(theme::text_primary(), theme::link(), 0.35),
                    "行内代码应混链接蓝而不是主题色（dark={dark}）"
                );
                assert_ne!(
                    code_format.color,
                    theme::blend(theme::text_primary(), theme::brand(), 0.35),
                    "行内代码不能混用户主题色（dark={dark}）"
                );
                assert_eq!(
                    code_format.underline,
                    Stroke::NONE,
                    "行内代码不画下划线（dark={dark}）"
                );
            });
        }
        theme::set_dark(previous_dark);
    }

    /// 富文本剧透 key 不能含指针地址：同一内容在不同栈地址上重建时必须得到同一个 key，
    /// 否则滚动 / 虚拟列表重建会让已点开的遮罩复活。
    #[test]
    fn spoiler_key_is_stable_across_rebuilt_text_instances() {
        let first = RichText::Plain("剧透文字".to_owned());
        let second = first.clone();
        assert_ne!(
            &first as *const RichText as usize,
            &second as *const RichText as usize
        );
        assert_eq!(spoiler_id(&first, 14.0), spoiler_id(&second, 14.0));
        assert_ne!(
            spoiler_id(&first, 14.0),
            spoiler_id(&RichText::Plain("另一段剧透".to_owned()), 14.0)
        );
    }
}
