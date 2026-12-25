//! AI 回复的 Markdown 渲染。
//!
//! 把 markdown 转成受控 HTML 交给 v-html；egui 没有 DOM，这里改成
//! 「结构块 + LayoutJob」：先 parse 成 MdBlock，再由 paint 逐块排版。
//! 解析与绘制分开。
//!
//! 支持范围（不做完整 CommonMark）：
//! - 块级：井号标题、- / * / + 无序列表、1. / 1) 有序列表（也认 MarkdownV2 的
//!   `4\.` 转义序号）、三反引号围栏代码块、竖线表格、> 引用块、分隔线、
//!   连续行拼段、空行 6pt 间隔；
//! - 行内：**粗体**、*粗体* / _斜体_（MarkdownV2 语义）、__下划线__、~~删除线~~ /
//!   ~删除线~、行内代码、链接、反斜杠转义；支持简单嵌套；
//! - 样式参考 `ui::pages::message::rich`：链接固定 `theme::link()` 不画下划线，
//!   行内代码用 mono_bold_font、无底色，引用块用 `theme::quote_fill()` / `quote_bar()`。
//! - 不做语法高亮、不执行任何原始 HTML 语义。
//!
//! 降级约定（与 ui::pages::message::text 一致）：egui 内置字体族没有 bold 字重，
//! 粗体 / 标题换到系统真的 Bold 字面（egui 的 FontId 没有字重，见 `theme::TextWeight`）。

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Pos2, Sense, Stroke, Ui, Vec2,
};

use crate::theme;

/// 行内片段样式。Link 带目标地址，绘制时只做视觉区分（不拦截点击）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    pub spoiler: bool,
    pub link: Option<String>,
}

/// 一个行内片段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineSpan {
    pub text: String,
    pub style: InlineStyle,
}

impl InlineSpan {
    fn new(text: impl Into<String>, style: InlineStyle) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }
}

/// 一个块级元素。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Paragraph(Vec<InlineSpan>),
    Heading {
        level: u8,
        spans: Vec<InlineSpan>,
    },
    Bullet(Vec<InlineSpan>),
    Numbered {
        number: usize,
        spans: Vec<InlineSpan>,
    },
    Code {
        lang: String,
        text: String,
    },
    Table {
        head: Vec<Vec<InlineSpan>>,
        rows: Vec<Vec<Vec<InlineSpan>>>,
    },
    Quote(Vec<MdBlock>),
    Divider,
    Spacer,
}

/// 行高倍率（正文 leading-5 / 代码 leading-4）。
const PARAGRAPH_LEADING: f32 = 1.55;
const CODE_SIZE: f32 = 11.0;
const CODE_MAX_H: f32 = 160.0;
const SPACER_H: f32 = 6.0;
const LIST_INDENT: f32 = 16.0;
const MARKER_GAP: f32 = 6.0;
const FENCE: &str = "```";
const QUOTE_PAD_X: f32 = 10.0;
const QUOTE_PAD_Y: f32 = 4.0;
const QUOTE_GAP: f32 = 4.0;
const DIVIDER_H: f32 = 11.0;

// ── 解析 ────────────────────────────────────────────────────────────

/// Markdown 文本 → 块列表。空输入返回空列表（调用方不用判断）。
pub fn parse(text: &str) -> Vec<MdBlock> {
    let lines: Vec<&str> = text.lines().collect();
    let mut blocks: Vec<MdBlock> = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let mut table: Vec<String> = Vec::new();
    let mut fence: Option<(String, Vec<String>)> = None;
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_end();

        // 围栏代码块内部：只有围栏行才收尾，其余原样收
        if fence.is_some() {
            if trimmed.trim_start().starts_with(FENCE) {
                if let Some((lang, body)) = fence.take() {
                    blocks.push(MdBlock::Code {
                        lang,
                        text: body.join("\n"),
                    });
                }
            } else if let Some((_, body)) = fence.as_mut() {
                body.push(line.to_string());
            }
            i += 1;
            continue;
        }

        if trimmed.trim_start().starts_with(FENCE) {
            flush_para(&mut para, &mut blocks);
            flush_table(&mut table, &mut blocks);
            let lang = trimmed
                .trim_start()
                .strip_prefix(FENCE)
                .unwrap_or_default()
                .trim()
                .to_string();
            fence = Some((lang, Vec::new()));
            i += 1;
            continue;
        }

        let t = trimmed.trim_start();
        // 引用块：连续的 > 行合成一个 Quote，内部按普通块递归解析。
        if let Some(first) = quote_of(t) {
            flush_para(&mut para, &mut blocks);
            flush_table(&mut table, &mut blocks);
            let mut quoted: Vec<String> = vec![first.to_string()];
            i += 1;
            while i < lines.len() {
                if let Some(rest) = quote_of(lines[i].trim_end().trim_start()) {
                    quoted.push(rest.to_string());
                    i += 1;
                } else {
                    break;
                }
            }
            let inner = parse(&quoted.join("\n"));
            blocks.push(MdBlock::Quote(inner));
            continue;
        }

        if is_table_row(trimmed) {
            flush_para(&mut para, &mut blocks);
            table.push(trimmed.to_string());
            i += 1;
            continue;
        }
        flush_table(&mut table, &mut blocks);

        if let Some((level, rest)) = heading_of(t) {
            flush_para(&mut para, &mut blocks);
            blocks.push(MdBlock::Heading {
                level,
                spans: parse_inline(rest),
            });
            i += 1;
            continue;
        }
        if let Some(rest) = bullet_of(t) {
            flush_para(&mut para, &mut blocks);
            blocks.push(MdBlock::Bullet(parse_inline(rest)));
            i += 1;
            continue;
        }
        if let Some((number, rest)) = numbered_of(t) {
            flush_para(&mut para, &mut blocks);
            blocks.push(MdBlock::Numbered {
                number,
                spans: parse_inline(rest),
            });
            i += 1;
            continue;
        }
        if is_divider(t) {
            flush_para(&mut para, &mut blocks);
            blocks.push(MdBlock::Divider);
            i += 1;
            continue;
        }
        if trimmed.trim().is_empty() {
            // 列表项之间的空行不结束列表（模型常写「1. 甲 / 空行 / 2. 乙」）
            if !para.is_empty() {
                flush_para(&mut para, &mut blocks);
            }
            blocks.push(MdBlock::Spacer);
            i += 1;
            continue;
        }
        // 普通行：连续几行拼成一段，行间用换行（LayoutJob 的 break_on_newline）
        para.push(trimmed.to_string());
        i += 1;
    }

    // 未闭合的围栏按代码块画到末尾（flushFence 收尾）
    if let Some((lang, body)) = fence.take() {
        blocks.push(MdBlock::Code {
            lang,
            text: body.join("\n"),
        });
    }
    flush_para(&mut para, &mut blocks);
    flush_table(&mut table, &mut blocks);
    blocks
}

fn quote_of(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest).trim_start())
}

fn flush_para(para: &mut Vec<String>, out: &mut Vec<MdBlock>) {
    if para.is_empty() {
        return;
    }
    let mut spans: Vec<InlineSpan> = Vec::new();
    for (i, line) in para.iter().enumerate() {
        if i > 0 {
            spans.push(InlineSpan::new("\n", InlineStyle::default()));
        }
        spans.extend(parse_inline(line));
    }
    out.push(MdBlock::Paragraph(spans));
    para.clear();
}

fn flush_table(table: &mut Vec<String>, out: &mut Vec<MdBlock>) {
    if table.is_empty() {
        return;
    }
    // 没有分隔行（竖线加短横线）就不是表格，按普通段落输出
    if table.len() >= 2 && is_separator_row(&table[1]) {
        let head = split_row(&table[0]);
        let rows = table[2..].iter().map(|row| split_row(row)).collect();
        out.push(MdBlock::Table { head, rows });
    } else {
        let mut spans: Vec<InlineSpan> = Vec::new();
        for (i, line) in table.iter().enumerate() {
            if i > 0 {
                spans.push(InlineSpan::new("\n", InlineStyle::default()));
            }
            spans.extend(parse_inline(line));
        }
        out.push(MdBlock::Paragraph(spans));
    }
    table.clear();
}

fn heading_of(text: &str) -> Option<(u8, &str)> {
    // MarkdownV2 里 # 属于需转义的标点：模型会写 \# 标题。
    let text = text.strip_prefix('\\').unwrap_or(text);
    let hashes = text.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = text[hashes..].strip_prefix(' ')?;
    Some((hashes as u8, rest.trim_start()))
}

fn bullet_of(text: &str) -> Option<&str> {
    for marker in ["- ", "* ", "+ ", "\\- ", "\\* ", "\\+ "] {
        if let Some(rest) = text.strip_prefix(marker) {
            return Some(rest.trim_start());
        }
    }
    None
}

fn numbered_of(text: &str) -> Option<(usize, &str)> {
    let digits = text.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let number: usize = text[..digits].parse().ok()?;
    // MarkdownV2 的 4\. / 4\)；CommonMark 的 4. / 4)。
    let rest = text[digits..].strip_prefix('\\').unwrap_or(&text[digits..]);
    let rest = rest.strip_prefix('.').or_else(|| rest.strip_prefix(')'))?;
    if !rest.chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    Some((number, rest.trim_start()))
}

fn is_divider(text: &str) -> bool {
    let marks: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut chars = marks.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    marks.len() >= 3 && matches!(first, '-' | '*' | '_') && chars.all(|c| c == first)
}

fn is_table_row(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() || !t.contains('|') {
        return false;
    }
    // 含竖线的标题 / 列表行仍是标题 / 列表，不能被表格候选吞掉。
    heading_of(t).is_none() && bullet_of(t).is_none() && numbered_of(t).is_none()
}

fn is_separator_row(line: &str) -> bool {
    let cells = split_cells(line);
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let cell = cell.trim();
            !cell.is_empty()
                && cell.chars().all(|c| c == '-' || c == ':')
                && cell.chars().any(|c| c == '-')
        })
}

/// 拆表格单元：支持省略首尾竖线的 GFM 表格；\| 是单元格里的字面竖线。
fn split_cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = t.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some('|') = chars.clone().next() {
                chars.next();
                cell.push('|');
            } else {
                cell.push(ch);
            }
            continue;
        }
        if ch == '|' {
            cells.push(cell.trim().to_string());
            cell.clear();
        } else {
            cell.push(ch);
        }
    }
    cells.push(cell.trim().to_string());
    cells
}

fn split_row(line: &str) -> Vec<Vec<InlineSpan>> {
    split_cells(line)
        .iter()
        .map(|cell| parse_inline(cell))
        .collect()
}

/// 行内解析：反斜杠转义优先，未闭合的标记按字面保留。
/// 采用 Telegram MarkdownV2 的粗 / 斜语义（*粗体*、_斜体_），同时兼容 **粗体**。
pub fn parse_inline(text: &str) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    scan_inline(text, &InlineStyle::default(), &mut spans);
    spans
}

fn scan_inline(text: &str, base: &InlineStyle, out: &mut Vec<InlineSpan>) {
    let mut plain = String::new();
    let mut i = 0usize;

    while i < text.len() {
        let rest = &text[i..];

        // 反斜杠转义（MarkdownV2 要求正文标点前加 \）：\\. \; 只吃掉一个标点。
        if let Some(next) = rest.strip_prefix('\\') {
            if let Some(ch) = next.chars().next() {
                if ch.is_ascii_punctuation() {
                    plain.push(ch);
                    i += 1 + ch.len_utf8();
                    continue;
                }
            }
        }

        // 行内代码：同数量反引号配对，内部不再解析 marker。
        if rest.starts_with('`') {
            let ticks = rest.chars().take_while(|c| *c == '`').count();
            let marker = &rest[..ticks];
            let tail = &rest[ticks..];
            if let Some(close) = tail.find(marker) {
                let inner = &tail[..close];
                if !inner.is_empty() && !inner.contains('\n') {
                    flush_plain(&mut plain, base, out);
                    let mut style = base.clone();
                    style.code = true;
                    out.push(InlineSpan::new(inner.to_string(), style));
                    i += ticks * 2 + close;
                    continue;
                }
            }
        }

        // 链接 [text](url)：label 里仍可带粗体 / 斜体。
        if rest.starts_with('[') {
            if let Some((label, url, consumed)) = link_at(rest) {
                if !label.is_empty() && !url.is_empty() {
                    flush_plain(&mut plain, base, out);
                    let mut label_spans = Vec::new();
                    scan_inline(label, base, &mut label_spans);
                    for span in &mut label_spans {
                        span.style.link = Some(url.to_string());
                    }
                    out.extend(label_spans);
                    i += consumed;
                    continue;
                }
            }
        }

        let prev = text[..i].chars().next_back();
        if let Some((marker, add)) = emphasis_at(rest, prev) {
            let tail = &rest[marker.len()..];
            if let Some(close) = find_close_marker(tail, marker) {
                let inner = &tail[..close];
                if emphasis_inner_ok(inner) {
                    flush_plain(&mut plain, base, out);
                    let style = merge_style(base, &add);
                    scan_inline(inner, &style, out);
                    i += marker.len() * 2 + close;
                    continue;
                }
            }
        }

        let ch = rest.chars().next().unwrap_or_default();
        plain.push(ch);
        i += ch.len_utf8();
    }

    flush_plain(&mut plain, base, out);
}

fn flush_plain(plain: &mut String, style: &InlineStyle, out: &mut Vec<InlineSpan>) {
    if !plain.is_empty() {
        out.push(InlineSpan::new(std::mem::take(plain), style.clone()));
    }
}

/// 返回 (marker, 叠加的样式)。单星号按 MarkdownV2 是粗体；斜体用单下划线。
fn emphasis_at(rest: &str, prev: Option<char>) -> Option<(&'static str, InlineStyle)> {
    for marker in ["***", "**", "__", "~~", "||", "~", "_", "*"] {
        if !rest.starts_with(marker) {
            continue;
        }
        // 避免 foo_bar_baz 这种标识符被当成斜体（只按 ASCII 词内判断，中文后可正常开）。
        if marker.contains('_') && prev.is_some_and(|c| c.is_ascii_alphanumeric()) {
            continue;
        }
        let style = match marker {
            "***" => InlineStyle {
                bold: true,
                italic: true,
                ..Default::default()
            },
            "**" | "*" => InlineStyle {
                bold: true,
                ..Default::default()
            },
            "__" => InlineStyle {
                underline: true,
                ..Default::default()
            },
            "~~" | "~" => InlineStyle {
                strike: true,
                ..Default::default()
            },
            "||" => InlineStyle {
                spoiler: true,
                ..Default::default()
            },
            "_" => InlineStyle {
                italic: true,
                ..Default::default()
            },
            _ => continue,
        };
        return Some((marker, style));
    }
    None
}

fn find_close_marker(hay: &str, marker: &str) -> Option<usize> {
    let mut i = 0usize;
    while i < hay.len() {
        let ch = hay[i..].chars().next()?;
        if ch == '\\' {
            i += 1;
            if let Some(escaped) = hay[i..].chars().next() {
                i += escaped.len_utf8();
            }
            continue;
        }
        if hay[i..].starts_with(marker) {
            let after = hay[i + marker.len()..].chars().next();
            if marker.contains('_') && after.is_some_and(|c| c.is_ascii_alphanumeric()) {
                i += marker.len();
                continue;
            }
            return Some(i);
        }
        i += ch.len_utf8();
    }
    None
}

fn emphasis_inner_ok(inner: &str) -> bool {
    match (inner.chars().next(), inner.chars().next_back()) {
        (Some(first), Some(last)) => {
            !inner.chars().all(char::is_whitespace)
                && !first.is_whitespace()
                && !last.is_whitespace()
        }
        _ => false,
    }
}

fn merge_style(base: &InlineStyle, add: &InlineStyle) -> InlineStyle {
    let mut style = base.clone();
    style.bold |= add.bold;
    style.italic |= add.italic;
    style.underline |= add.underline;
    style.strike |= add.strike;
    style.code |= add.code;
    style.spoiler |= add.spoiler;
    if style.link.is_none() {
        style.link = add.link.clone();
    }
    style
}

/// [text](url) → (label, url, 消费的字节数)。URL 里允许一层平衡括号。
fn link_at(rest: &str) -> Option<(&str, &str, usize)> {
    let after = rest.strip_prefix('[')?;
    let close = after.find("](")?;
    let label = &after[..close];
    let tail = &after[close + 2..];
    let mut depth = 0usize;
    let mut end = None;
    for (index, ch) in tail.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                if depth == 0 {
                    end = Some(index);
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    let end = end?;
    let url = tail[..end].trim();
    let url = url
        .strip_prefix('<')
        .and_then(|url| url.strip_suffix('>'))
        .unwrap_or(url);
    if url.is_empty() {
        return None;
    }
    Some((label, url, 1 + close + 2 + end + 1))
}

/// 折叠行预览：取第一段有内容的行，去掉所有标记，纯文本。
/// 折叠状态下这是唯一可见的文字，留星号之类的源码等于没渲染。
pub fn plain_preview(text: &str) -> String {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    let body = strip_block_prefix(line.trim_start());
    let mut out = String::new();
    for span in parse_inline(body) {
        out.push_str(&span.text);
    }
    out.trim().to_string()
}

fn strip_block_prefix(line: &str) -> &str {
    if let Some(rest) = quote_of(line) {
        return rest;
    }
    if let Some((_, rest)) = heading_of(line) {
        return rest;
    }
    if let Some(rest) = bullet_of(line) {
        return rest;
    }
    if let Some((_, rest)) = numbered_of(line) {
        return rest;
    }
    line
}

// ── 绘制 ────────────────────────────────────────────────────────────

/// 把块列表画进当前 Ui（垂直排布，宽度跟 ui.available_width()）。
pub fn paint(ui: &mut Ui, blocks: &[MdBlock], base_size: f32) {
    paint_blocks(ui, blocks, base_size, 0);
}

fn child_salt(salt: u64, index: usize) -> u64 {
    salt.wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .wrapping_add(index as u64 + 1)
}

fn paint_blocks(ui: &mut Ui, blocks: &[MdBlock], base_size: f32, salt: u64) {
    for (index, block) in blocks.iter().enumerate() {
        let block_salt = child_salt(salt, index);
        match block {
            MdBlock::Paragraph(spans) => {
                paint_spans(ui, spans, base_size, false, block_salt);
            }
            MdBlock::Heading { level, spans } => {
                let size = if *level <= 2 { 14.0 } else { base_size };
                ui.add_space(2.0);
                paint_spans(ui, spans, size, true, block_salt);
                ui.add_space(1.0);
            }
            MdBlock::Bullet(spans) => marker_row(ui, "•", spans, base_size, block_salt),
            MdBlock::Numbered { number, spans } => {
                marker_row(ui, &format!("{number}."), spans, base_size, block_salt);
            }
            MdBlock::Code { lang: _, text } => paint_code(ui, block_salt, text),
            MdBlock::Table { head, rows } => {
                paint_table(ui, block_salt, head, rows, base_size);
            }
            MdBlock::Quote(inner) => paint_quote(ui, inner, base_size, block_salt),
            MdBlock::Divider => paint_divider(ui),
            MdBlock::Spacer => ui.add_space(SPACER_H),
        }
    }
}

fn format_of(
    style: &InlineStyle,
    size: f32,
    heading: bool,
    reveal_spoilers: bool,
) -> egui::TextFormat {
    let hidden_spoiler = style.spoiler && !reveal_spoilers;
    let color = if hidden_spoiler {
        Color32::TRANSPARENT
    } else if style.link.is_some() {
        theme::link()
    } else {
        theme::text_primary()
    };
    // 标题 / 粗体使用系统 Bold 字体面（egui 的 FontId 没有字重，见 `theme::TextWeight`）。
    let font_id = if style.code {
        // 与富文本消息一致：等宽 + 强调字重、字号跟正文一致、不铺底色。
        theme::mono_bold_font(size)
    } else if heading || style.bold {
        theme::bold_font(size)
    } else {
        theme::font(size, theme::TextWeight::Regular)
    };
    let underline = if style.underline && !hidden_spoiler {
        Stroke::new(1.0, color)
    } else {
        Stroke::NONE
    };
    let strikethrough = if style.strike && !hidden_spoiler {
        Stroke::new(1.0, color)
    } else {
        Stroke::NONE
    };
    egui::TextFormat {
        font_id,
        color,
        background: Color32::TRANSPARENT,
        // 行内代码不与斜体叠加；剧透未揭示时也隐藏斜体 / 下划线 / 删除线（同富文本消息）。
        italics: style.italic && !style.code && !hidden_spoiler,
        underline,
        strikethrough,
        line_height: Some(size * PARAGRAPH_LEADING),
        ..Default::default()
    }
}

fn spans_job_with(
    spans: &[InlineSpan],
    size: f32,
    heading: bool,
    width: f32,
    reveal_spoilers: bool,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width.max(1.0);
    for span in spans {
        job.append(
            &span.text,
            0.0,
            format_of(&span.style, size, heading, reveal_spoilers),
        );
    }
    job
}

fn spans_job(spans: &[InlineSpan], size: f32, heading: bool, width: f32) -> egui::text::LayoutJob {
    spans_job_with(spans, size, heading, width, true)
}

#[derive(Default)]
struct InlineMarks {
    links: Vec<(usize, usize, String)>,
    spoilers: Vec<(usize, usize)>,
}

fn inline_marks(spans: &[InlineSpan], reveal_spoilers: bool) -> InlineMarks {
    let mut marks = InlineMarks::default();
    let mut cursor = 0usize;
    for span in spans {
        let end = cursor + span.text.chars().count();
        if span.style.spoiler && end > cursor {
            match marks.spoilers.last_mut() {
                Some(last) if last.1 == cursor => last.1 = end,
                _ => marks.spoilers.push((cursor, end)),
            }
        }
        if let Some(url) = &span.style.link {
            if !url.is_empty() && end > cursor && (reveal_spoilers || !span.style.spoiler) {
                match marks.links.last_mut() {
                    Some(last) if last.1 == cursor && last.2.as_str() == url.as_str() => {
                        last.1 = end;
                    }
                    _ => marks.links.push((cursor, end, url.clone())),
                }
            }
        }
        cursor = end;
    }
    marks
}

/// 把 char 区间换算成 galley 每行上的矩形。返回 (区间序号, 行号, 矩形)。
fn range_rects(
    galley: &egui::Galley,
    origin: Pos2,
    ranges: &[(usize, usize)],
) -> Vec<(usize, usize, egui::Rect)> {
    let mut out = Vec::new();
    let mut char_cursor = 0usize;
    for (row_index, placed) in galley.rows.iter().enumerate() {
        let row_start = char_cursor;
        let row_chars = placed.row.glyphs.len();
        char_cursor = row_start + row_chars + usize::from(placed.ends_with_newline);
        let row_end = row_start + row_chars;
        for (range_index, &(lo, hi)) in ranges.iter().enumerate() {
            let from = lo.max(row_start);
            let to = hi.min(row_end);
            if from >= to {
                continue;
            }
            let Some(glyphs) = placed.row.glyphs.get(from - row_start..to - row_start) else {
                continue;
            };
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            for glyph in glyphs {
                min_x = min_x.min(glyph.pos.x);
                max_x = max_x.max(glyph.pos.x + glyph.advance_width);
            }
            if !min_x.is_finite() || max_x <= min_x {
                continue;
            }
            out.push((
                range_index,
                row_index,
                egui::Rect::from_min_max(
                    origin + egui::vec2(min_x, placed.pos.y),
                    origin + egui::vec2(max_x, placed.pos.y + placed.row.size.y),
                ),
            ));
        }
    }
    out
}

fn handle_link_clicks(
    ui: &Ui,
    origin: Pos2,
    galley: &egui::Galley,
    links: &[(usize, usize, String)],
) {
    if links.is_empty() {
        return;
    }
    let ranges: Vec<(usize, usize)> = links.iter().map(|link| (link.0, link.1)).collect();
    let mut rects = vec![egui::Rect::NOTHING; links.len()];
    for (index, _, rect) in range_rects(galley, origin, &ranges) {
        rects[index] = rects[index].union(rect);
    }
    for (index, link) in links.iter().enumerate() {
        let rect = rects[index];
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            continue;
        }
        let hit = ui
            .interact(
                rect,
                ui.scope_id().with(("ai_md_link", index, link.0)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if hit.clicked() {
            crate::ui::pages::message::emit_message_event(
                ui.ctx(),
                crate::ui::pages::message::MessageUiEvent::OpenLink(link.2.clone()),
            );
        }
    }
}

fn paint_spoiler_masks(
    ui: &Ui,
    origin: Pos2,
    galley: &egui::Galley,
    spoilers: &[(usize, usize)],
    spoiler_id: egui::Id,
    hole: Option<crate::ui::components::spoiler::RevealHole>,
) {
    if spoilers.is_empty() {
        return;
    }
    let now = ui.input(|input| input.time);
    let style = crate::ui::components::spoiler::text_style(theme::text_primary());
    for (entity_index, row_index, rect) in range_rects(galley, origin, spoilers) {
        let seed = spoiler_id.value() ^ (entity_index as u64 + 1);
        if let Some(hole) = hole {
            crate::ui::components::spoiler::paint_seeded_outside(
                ui,
                rect,
                CornerRadius::same(3),
                now,
                style,
                seed,
                hole,
            );
        } else {
            crate::ui::components::spoiler::paint_seeded(
                ui,
                rect,
                CornerRadius::same(3),
                now,
                style,
                seed,
            );
            let hit = ui
                .interact(
                    rect,
                    ui.scope_id()
                        .with(("ai_md_spoiler_hit", entity_index, row_index)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if hit.clicked() {
                crate::ui::components::spoiler::reveal(ui.ctx(), spoiler_id, now);
            }
        }
    }
}

/// 画完 galley 之后挂上行内链接点击 / 剧透遮罩与揭示动画。
struct InlinePaint<'a> {
    rect: egui::Rect,
    galley: &'a egui::Galley,
    spans: &'a [InlineSpan],
    spoiler_id: egui::Id,
    phase: crate::ui::components::spoiler::RevealPhase,
    size: f32,
    heading: bool,
    width: f32,
}

fn paint_inline_extras(ui: &Ui, paint: InlinePaint<'_>) {
    let InlinePaint {
        rect,
        galley,
        spans,
        spoiler_id,
        phase,
        size,
        heading,
        width,
    } = paint;
    let revealed = matches!(phase, crate::ui::components::spoiler::RevealPhase::Revealed);
    let marks = inline_marks(spans, revealed);
    handle_link_clicks(ui, rect.min, galley, &marks.links);
    if marks.spoilers.is_empty() || revealed {
        return;
    }
    if let crate::ui::components::spoiler::RevealPhase::Revealing(progress) = phase {
        let hole = crate::ui::components::spoiler::reveal_hole(rect, progress);
        let visible_job = spans_job_with(spans, size, heading, width, true);
        let visible = ui.painter().layout_job(visible_job);
        crate::ui::components::spoiler::paint_in_circle(ui, hole, rect, |painter| {
            painter.galley(rect.min, visible.clone(), theme::text_primary());
        });
        paint_spoiler_masks(
            ui,
            rect.min,
            galley,
            &marks.spoilers,
            spoiler_id,
            Some(hole),
        );
    } else {
        paint_spoiler_masks(ui, rect.min, galley, &marks.spoilers, spoiler_id, None);
    }
}

/// 画一段可换行的富文本，返回占用高度。
fn paint_spans(ui: &mut Ui, spans: &[InlineSpan], size: f32, heading: bool, salt: u64) -> f32 {
    if spans.is_empty() {
        return 0.0;
    }
    let width = ui.available_width();
    let spoiler_id = egui::Id::unique(("ai_md_spoiler", salt));
    let now = ui.input(|input| input.time);
    let phase = crate::ui::components::spoiler::reveal_phase(ui.ctx(), spoiler_id, now);
    let revealed = matches!(phase, crate::ui::components::spoiler::RevealPhase::Revealed);
    let job = spans_job_with(spans, size, heading, width, revealed);
    let galley = ui.painter().layout_job(job);
    let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter()
        .galley(rect.min, galley.clone(), theme::text_primary());
    paint_inline_extras(
        ui,
        InlinePaint {
            rect,
            galley: &galley,
            spans,
            spoiler_id,
            phase,
            size,
            heading,
            width,
        },
    );
    rect.height()
}

/// 列表行：缩进 + 标记 + 正文（正文按剩余宽度换行）。
fn marker_row(ui: &mut Ui, marker: &str, spans: &[InlineSpan], size: f32, salt: u64) {
    let font = FontId::new(size, FontFamily::Proportional);
    let marker_w = ui
        .painter()
        .layout_no_wrap(marker.to_string(), font.clone(), theme::text_faint())
        .size()
        .x
        + MARKER_GAP;
    let text_w = (ui.available_width() - LIST_INDENT - marker_w).max(1.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(LIST_INDENT);
        let (marker_rect, _) = ui.allocate_exact_size(
            Vec2::new(marker_w, size * PARAGRAPH_LEADING),
            Sense::hover(),
        );
        ui.painter().text(
            marker_rect.left_top(),
            egui::Align2::LEFT_TOP,
            marker,
            font,
            theme::text_faint(),
        );
        let spoiler_id = egui::Id::unique(("ai_md_spoiler", salt));
        let now = ui.input(|input| input.time);
        let phase = crate::ui::components::spoiler::reveal_phase(ui.ctx(), spoiler_id, now);
        let revealed = matches!(phase, crate::ui::components::spoiler::RevealPhase::Revealed);
        let job = spans_job_with(spans, size, false, text_w, revealed);
        let galley = ui.painter().layout_job(job);
        let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
        ui.painter()
            .galley(rect.min, galley.clone(), theme::text_primary());
        paint_inline_extras(
            ui,
            InlinePaint {
                rect,
                galley: &galley,
                spans,
                spoiler_id,
                phase,
                size,
                heading: false,
                width: text_w,
            },
        );
    });
}

/// 围栏代码块：等宽 11pt、圆角底、最高 160pt 内滚、可选中复制。
fn paint_code(ui: &mut Ui, salt: u64, text: &str) {
    let bg = theme::blend(theme::card_bg(), theme::text_primary(), 0.05);
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(6, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let scroll_salt = ("ai_md_code", salt);
            crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
            crate::ui::components::touch_scroll::vertical(scroll_salt)
                .max_height(CODE_MAX_H)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut job = egui::text::LayoutJob::single_section(
                        text.to_string(),
                        egui::TextFormat {
                            font_id: FontId::new(CODE_SIZE, FontFamily::Monospace),
                            color: theme::text_primary(),
                            line_height: Some(CODE_SIZE * 1.45),
                            ..Default::default()
                        },
                    );
                    job.wrap.max_width = ui.available_width().max(1.0);
                    ui.add(egui::Label::new(job).wrap().selectable(true));
                });
        });
    ui.add_space(4.0);
}

/// 表格：表头强调，整表横向滚动（不做对齐、不处理转义竖线）。
fn paint_table(
    ui: &mut Ui,
    salt: u64,
    head: &[Vec<InlineSpan>],
    rows: &[Vec<Vec<InlineSpan>>],
    base_size: f32,
) {
    let size = (base_size - 1.0).max(9.0);
    ui.add_space(4.0);
    egui::ScrollArea::horizontal()
        .id_salt(("ai_md_table", salt))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new(("ai_md_grid", salt))
                .num_columns(head.len().max(1))
                .spacing(Vec2::new(14.0, 5.0))
                .show(ui, |ui| {
                    for cell in head {
                        cell_label(ui, cell, size, true);
                    }
                    ui.end_row();
                    for row in rows {
                        for column in 0..head.len().max(1) {
                            match row.get(column) {
                                Some(cell) => cell_label(ui, cell, size, false),
                                None => {
                                    ui.label("");
                                }
                            }
                        }
                        ui.end_row();
                    }
                });
        });
    ui.add_space(4.0);
}

fn cell_label(ui: &mut Ui, spans: &[InlineSpan], size: f32, head: bool) {
    let job = spans_job(spans, size, head, 280.0);
    ui.add(egui::Label::new(job).wrap());
}

fn paint_quote(ui: &mut Ui, blocks: &[MdBlock], base_size: f32, salt: u64) {
    ui.add_space(QUOTE_GAP);
    let frame = egui::Frame::new()
        .fill(theme::quote_fill())
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(QUOTE_PAD_X as i8, QUOTE_PAD_Y as i8))
        .show(ui, |ui| {
            paint_blocks(ui, blocks, base_size, salt);
        });
    let rect = frame.response.rect;
    ui.painter().rect_filled(
        egui::Rect::from_min_max(
            rect.left_top(),
            egui::pos2(rect.left() + 3.0, rect.bottom()),
        ),
        CornerRadius {
            nw: 4,
            sw: 4,
            ne: 0,
            se: 0,
        },
        theme::quote_bar(),
    );
    ui.add_space(QUOTE_GAP);
}

fn paint_divider(ui: &mut Ui) {
    ui.add_space(5.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(1.0, theme::divider()),
    );
    ui.add_space(5.0);
}

/// 供外部量高度用：逐块累加排版高度（在同一个 Ui 里调用以复用字体度量）。
pub fn measure(ui: &Ui, blocks: &[MdBlock], base_size: f32) -> f32 {
    measure_width(ui, blocks, base_size, ui.available_width())
}

/// 同上，但显式给排版宽度（活动条里的内容宽度不等于 ui.available_width）。
pub fn measure_width(ui: &Ui, blocks: &[MdBlock], base_size: f32, width: f32) -> f32 {
    let mut total = 0.0f32;
    for block in blocks {
        total += match block {
            MdBlock::Paragraph(spans) => {
                let job = spans_job(spans, base_size, false, width);
                ui.painter().layout_job(job).size().y
            }
            MdBlock::Bullet(spans) => measure_marker_row(ui, "•", spans, base_size, width),
            MdBlock::Numbered { number, spans } => {
                measure_marker_row(ui, &format!("{number}."), spans, base_size, width)
            }
            MdBlock::Heading { level, spans } => {
                let size = if *level <= 2 { 14.0 } else { base_size };
                let job = spans_job(spans, size, true, width);
                ui.painter().layout_job(job).size().y + 3.0
            }
            MdBlock::Code { text, .. } => code_measure_height(ui, text, width),
            MdBlock::Table { head, rows } => table_measure_height(ui, head, rows, base_size),
            MdBlock::Quote(inner) => {
                let inner_w = (width - QUOTE_PAD_X * 2.0).max(1.0);
                measure_width(ui, inner, base_size, inner_w) + QUOTE_PAD_Y * 2.0 + QUOTE_GAP * 2.0
            }
            MdBlock::Divider => DIVIDER_H,
            MdBlock::Spacer => SPACER_H,
        };
    }
    total
}

fn measure_marker_row(ui: &Ui, marker: &str, spans: &[InlineSpan], size: f32, width: f32) -> f32 {
    let font = FontId::new(size, FontFamily::Proportional);
    let marker_w = ui
        .painter()
        .layout_no_wrap(marker.to_string(), font, theme::text_faint())
        .size()
        .x
        + MARKER_GAP;
    let text_w = (width - LIST_INDENT - marker_w).max(1.0);
    let job = spans_job(spans, size, false, text_w);
    ui.painter().layout_job(job).size().y
}

fn code_measure_height(ui: &Ui, text: &str, width: f32) -> f32 {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_string(),
        egui::TextFormat {
            font_id: FontId::new(CODE_SIZE, FontFamily::Monospace),
            color: theme::text_primary(),
            line_height: Some(CODE_SIZE * 1.45),
            ..Default::default()
        },
    );
    // paint_code 的 Frame 内边距左右 6pt；滚动区限高 CODE_MAX_H，外面再加 5+5 的 padding 与上下 4+4 留白。
    job.wrap.max_width = (width - 12.0).max(1.0);
    let h = ui.painter().layout_job(job).size().y;
    h.min(CODE_MAX_H) + 10.0 + 8.0
}

fn table_measure_height(
    ui: &Ui,
    head: &[Vec<InlineSpan>],
    rows: &[Vec<Vec<InlineSpan>>],
    base_size: f32,
) -> f32 {
    let size = (base_size - 1.0).max(9.0);
    let columns = head.len().max(1);
    let mut total = 8.0; // paint_table 上下各 add_space(4.0)
    for (row_index, row) in std::iter::once(head)
        .chain(rows.iter().map(Vec::as_slice))
        .enumerate()
    {
        let mut height = size * PARAGRAPH_LEADING;
        for column in 0..columns {
            if let Some(cell) = row.get(column) {
                let job = spans_job(cell, size, row_index == 0, 280.0);
                height = height.max(ui.painter().layout_job(job).size().y);
            }
        }
        total += height + 5.0;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(spans: &[InlineSpan]) -> String {
        spans.iter().map(|span| span.text.as_str()).collect()
    }

    #[test]
    fn markdown_v2_inline_styles() {
        let bold = parse_inline("这是*粗体*。");
        assert!(bold
            .iter()
            .any(|span| span.text == "粗体" && span.style.bold));
        assert!(!plain(&bold).contains('*'));

        let italic = parse_inline("这是_斜体_。");
        assert!(italic
            .iter()
            .any(|span| span.text == "斜体" && span.style.italic));

        let underline = parse_inline("__下划__");
        assert!(underline.iter().any(|span| span.style.underline));

        let strike = parse_inline("~删除~ 和 ~~删除~~");
        assert_eq!(strike.iter().filter(|span| span.style.strike).count(), 2);

        let nested = parse_inline("**粗 _斜_**");
        assert!(nested
            .iter()
            .any(|span| span.text == "斜" && span.style.bold && span.style.italic));

        let spoiler = parse_inline("||隐藏||");
        assert!(spoiler
            .iter()
            .any(|span| span.text == "隐藏" && span.style.spoiler));
        assert_eq!(
            format_of(&spoiler[0].style, 13.0, false, false).color,
            Color32::TRANSPARENT
        );
        assert_ne!(
            format_of(&spoiler[0].style, 13.0, false, true).color,
            Color32::TRANSPARENT
        );
    }

    #[test]
    fn escaped_ordered_list_keeps_number() {
        let blocks = parse("4\\. 第四项\n5\\) 第五项");
        assert!(matches!(&blocks[0], MdBlock::Numbered { number: 4, .. }));
        assert!(matches!(&blocks[1], MdBlock::Numbered { number: 5, .. }));
        assert_eq!(
            plain(match &blocks[0] {
                MdBlock::Numbered { spans, .. } => spans,
                _ => &[],
            }),
            "第四项"
        );
    }

    #[test]
    fn heading_quote_divider_table() {
        let blocks = parse("\\# 标题\n\n> 引用\n> 第二行\n\n---\n\na | b\n--- | ---\n1 | 2");
        assert!(matches!(&parse("- **A | B**")[0], MdBlock::Bullet(_)));
        assert!(matches!(&parse("# A | B")[0], MdBlock::Heading { .. }));
        assert!(blocks
            .iter()
            .any(|block| matches!(block, MdBlock::Heading { .. })));
        let quote = blocks
            .iter()
            .find_map(|block| match block {
                MdBlock::Quote(inner) => Some(inner),
                _ => None,
            })
            .expect("quote");
        assert!(matches!(quote.first(), Some(MdBlock::Paragraph(_))));
        assert!(blocks.iter().any(|block| matches!(block, MdBlock::Divider)));
        let table = blocks
            .iter()
            .find_map(|block| match block {
                MdBlock::Table { head, rows } => Some((head, rows)),
                _ => None,
            })
            .expect("table");
        assert_eq!(table.0.len(), 2);
        assert_eq!(table.1.len(), 1);
    }

    #[test]
    fn code_and_escapes_are_not_styled() {
        let spans = parse_inline("`*不动*` 和 \\*字面\\*");
        assert!(spans
            .iter()
            .any(|span| span.text == "*不动*" && span.style.code && !span.style.bold));
        assert!(spans
            .iter()
            .any(|span| span.text.contains("*字面*") && !span.style.bold));

        let snake = parse_inline("foo_bar_baz");
        assert_eq!(plain(&snake), "foo_bar_baz");
        assert!(snake.iter().all(|span| !span.style.italic));
    }

    #[test]
    fn escaped_pipe_and_code_link_label() {
        let cells = split_cells("| a \\| b | c |");
        assert_eq!(cells, vec!["a | b".to_string(), "c".to_string()]);
        let spans = parse_inline("[**粗**](https://example.com/a_(b))");
        assert!(spans.iter().any(|span| span.style.bold
            && span.style.link.as_deref() == Some("https://example.com/a_(b)")));
        assert!(plain(&spans).contains("粗"));

        let linked = parse_inline("前[链接](https://example.com)后");
        let marks = inline_marks(&linked, true);
        assert_eq!(marks.links, vec![(1, 3, "https://example.com".to_string())]);
        let hidden = parse_inline("||[x](https://example.com)||");
        assert!(inline_marks(&hidden, false).links.is_empty());
        assert_eq!(inline_marks(&hidden, true).links.len(), 1);
    }

    #[test]
    fn measurement_covers_rendered_height() {
        let cases = [
            "```\nlet x = 1;\n```",
            "a | b\n--- | ---\n1 | 2",
            "h1 | h2 | h3\n--- | --- | ---\n1 | 2 | 3\n4 | 5 | 6\n7 | 8 | 9\n10 | 11 | 12",
            "> 引用\n> 第二行",
            "- 一个很长的列表项，需要折行才会显示完整的文字内容，不能量少了。",
        ];
        for text in cases {
            let blocks = parse(text);
            let ctx = egui::Context::default();
            let mut measured = 0.0;
            let mut actual = 0.0;
            let mut output = ctx.run_ui(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let width = 300.0;
                    ui.spacing_mut().item_spacing.y = 0.0;
                    measured = measure_width(ui, &blocks, 13.0, width);
                    let top = ui.cursor().top();
                    let _ = ui.scope_builder(
                        egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                            ui.cursor().min,
                            egui::vec2(width, 2000.0),
                        )),
                        |ui| {
                            ui.set_width(width);
                            paint(ui, &blocks, 13.0);
                        },
                    );
                    actual = ui.cursor().top() - top;
                });
            });
            output.textures_delta.clear();
            assert!(
                measured + 2.0 >= actual,
                "under-measured {text:?}: measured={measured}, actual={actual}"
            );
            assert!(
                measured <= actual + 8.0,
                "over-measured {text:?}: measured={measured}, actual={actual}"
            );
        }
    }

    #[test]
    fn link_click_emits_open_link_event() {
        let ctx = egui::Context::default();
        let spans = parse_inline("看 [链接](https://example.com)");
        let raw = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let mut link_pos = None;
        let mut output = ctx.run_ui(raw(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let galley = ui
                    .painter()
                    .layout_job(spans_job(&spans, 16.0, false, 300.0));
                let origin = ui.cursor().min;
                let marks = inline_marks(&spans, true);
                let ranges: Vec<(usize, usize)> =
                    marks.links.iter().map(|link| (link.0, link.1)).collect();
                link_pos = range_rects(&galley, origin, &ranges)
                    .first()
                    .map(|(_, _, rect)| rect.center());
                handle_link_clicks(ui, origin, &galley, &marks.links);
            });
        });
        output.textures_delta.clear();
        let pos = link_pos.expect("link rect");
        let mut input = raw();
        input.events.push(egui::Event::PointerMoved(pos));
        input.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        input.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        });
        let mut output = ctx.run_ui(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let galley = ui
                    .painter()
                    .layout_job(spans_job(&spans, 16.0, false, 300.0));
                let origin = ui.cursor().min;
                let marks = inline_marks(&spans, true);
                handle_link_clicks(ui, origin, &galley, &marks.links);
            });
        });
        output.textures_delta.clear();
        let events = crate::ui::pages::message::take_events(&ctx);
        assert!(events.iter().any(|event| matches!(
            event,
            crate::ui::pages::message::MessageUiEvent::OpenLink(url)
                if url == "https://example.com"
        )));
    }
}
