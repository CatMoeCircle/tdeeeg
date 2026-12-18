//! AI 回复的 Markdown 渲染。
//!
//! 把 markdown 转成受控 HTML 交给 v-html；egui 没有 DOM，这里改成
//! 「结构块 + LayoutJob」：先 parse 成 MdBlock，再由 paint 逐块排版。
//! 解析与绘制分开，是为了让解析能在没有 Ui 的单元测试里跑（见文末 tests）。
//!
//! 支持范围（不做完整 CommonMark）：
//! - 块级：井号标题（1~2 级 14pt 强调）、- / * / + 无序列表、1. / 1) 有序列表、
//!   三反引号围栏代码块（等宽 11pt、最高 160pt 内滚、可选中复制）、竖线表格
//!   （必须第二行是分隔行才当表格，否则退回普通段落）、连续行拼段、空行 6pt 间隔；
//! - 行内：粗体、斜体、下划线、删除线、行内代码、链接、反斜杠转义；
//! - 不做语法高亮、不执行任何原始 HTML 语义。
//!
//! 降级约定（与 ui::pages::message::text 一致）：egui 内置字体族没有 bold 字重，
//! 粗体用「浅色压暗 / 深色提亮」强调色近似（见 emphatic）。

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Sense, Stroke, Ui, Vec2,
};

use crate::theme;

/// 行内片段样式。Link 带目标地址，绘制时只做视觉区分（不拦截点击）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineStyle {
    Plain,
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    Link(String),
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
    Numbered(Vec<InlineSpan>),
    Code {
        lang: String,
        text: String,
    },
    Table {
        head: Vec<Vec<InlineSpan>>,
        rows: Vec<Vec<Vec<InlineSpan>>>,
    },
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

// ── 解析 ────────────────────────────────────────────────────────────

/// Markdown 文本 → 块列表。空输入返回空列表（调用方不用判断）。
pub fn parse(text: &str) -> Vec<MdBlock> {
    let mut blocks: Vec<MdBlock> = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let mut table: Vec<String> = Vec::new();
    let mut fence: Option<(String, Vec<String>)> = None;

    for line in text.split('\n') {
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
            continue;
        }

        if is_table_row(trimmed) {
            flush_para(&mut para, &mut blocks);
            table.push(trimmed.to_string());
            continue;
        }
        flush_table(&mut table, &mut blocks);

        let t = trimmed.trim_start();

        if let Some((level, rest)) = heading_of(t) {
            flush_para(&mut para, &mut blocks);
            blocks.push(MdBlock::Heading {
                level,
                spans: parse_inline(rest),
            });
            continue;
        }
        if let Some(rest) = bullet_of(t) {
            flush_para(&mut para, &mut blocks);
            blocks.push(MdBlock::Bullet(parse_inline(rest)));
            continue;
        }
        if let Some(rest) = numbered_of(t) {
            flush_para(&mut para, &mut blocks);
            blocks.push(MdBlock::Numbered(parse_inline(rest)));
            continue;
        }
        if trimmed.trim().is_empty() {
            // 列表项之间的空行不结束列表（模型常写「1. 甲 / 空行 / 2. 乙」）
            if !para.is_empty() {
                flush_para(&mut para, &mut blocks);
            }
            blocks.push(MdBlock::Spacer);
            continue;
        }
        // 普通行：连续几行拼成一段，行间用换行（LayoutJob 的 break_on_newline）
        para.push(trimmed.to_string());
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

fn flush_para(para: &mut Vec<String>, out: &mut Vec<MdBlock>) {
    if para.is_empty() {
        return;
    }
    let mut spans: Vec<InlineSpan> = Vec::new();
    for (i, line) in para.iter().enumerate() {
        if i > 0 {
            spans.push(InlineSpan::new("\n", InlineStyle::Plain));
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
                spans.push(InlineSpan::new("\n", InlineStyle::Plain));
            }
            spans.extend(parse_inline(line));
        }
        out.push(MdBlock::Paragraph(spans));
    }
    table.clear();
}

fn heading_of(text: &str) -> Option<(u8, &str)> {
    let hashes = text.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = text[hashes..].strip_prefix(' ')?;
    Some((hashes as u8, rest.trim_start()))
}

fn bullet_of(text: &str) -> Option<&str> {
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = text.strip_prefix(marker) {
            return Some(rest.trim_start());
        }
    }
    None
}

fn numbered_of(text: &str) -> Option<&str> {
    let digits = text.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let rest = &text[digits..];
    let rest = rest
        .strip_prefix(". ")
        .or_else(|| rest.strip_prefix(") "))?;
    Some(rest.trim_start())
}

fn is_table_row(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 2 && t.starts_with('|') && t.ends_with('|')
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

fn split_cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    t.split('|').map(|cell| cell.trim().to_string()).collect()
}

fn split_row(line: &str) -> Vec<Vec<InlineSpan>> {
    split_cells(line)
        .iter()
        .map(|cell| parse_inline(cell))
        .collect()
}

/// 行内解析：反斜杠转义优先，未闭合的标记按字面保留。
pub fn parse_inline(text: &str) -> Vec<InlineSpan> {
    let mut spans: Vec<InlineSpan> = Vec::new();
    let mut plain = String::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let rest = &text[i..];

        // 反斜杠转义
        if let Some(next) = rest.strip_prefix('\\') {
            if let Some(ch) = next.chars().next() {
                plain.push(ch);
                i += 1 + ch.len_utf8();
                continue;
            }
        }

        // 链接 [text](url)
        if let Some(after) = rest.strip_prefix('[') {
            if let Some(close) = after.find("](") {
                let label = &after[..close];
                let tail = &after[close + 2..];
                if let Some(end) = tail.find(')') {
                    let url = tail[..end].trim().to_string();
                    push_span(
                        &mut spans,
                        &mut plain,
                        InlineStyle::Link(url),
                        label.to_string(),
                    );
                    i += 1 + close + 2 + end + 1;
                    continue;
                }
            }
        }

        // 双字符标记：双星粗体 / 双下划线 / 双波浪删除线
        let pairs: [(&str, InlineStyle); 3] = [
            ("**", InlineStyle::Bold),
            ("__", InlineStyle::Underline),
            ("~~", InlineStyle::Strike),
        ];
        let mut matched = false;
        for (marker, style) in pairs {
            if rest.starts_with(marker) {
                let tail = &rest[marker.len()..];
                if let Some(close) = tail.find(marker) {
                    let inner = &tail[..close];
                    if !inner.is_empty() {
                        push_span(&mut spans, &mut plain, style, inner.to_string());
                        i += marker.len() * 2 + close;
                        matched = true;
                        break;
                    }
                }
            }
        }
        if matched {
            continue;
        }

        // 行内代码（单个反引号）
        if let Some(after) = rest.strip_prefix('`') {
            if let Some(close) = after.find('`') {
                let inner = &after[..close];
                if !inner.is_empty() {
                    push_span(&mut spans, &mut plain, InlineStyle::Code, inner.to_string());
                    i += 1 + close + 1;
                    continue;
                }
            }
        }

        // 单字符斜体：星号 / 单下划线
        let mut italic = false;
        for marker in ['*', '_'] {
            if rest.starts_with(marker) {
                let tail = &rest[marker.len_utf8()..];
                if let Some(pos) = tail.find(marker) {
                    let inner = &tail[..pos];
                    if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                        push_span(
                            &mut spans,
                            &mut plain,
                            InlineStyle::Italic,
                            inner.to_string(),
                        );
                        i += marker.len_utf8() * 2 + pos;
                        italic = true;
                        break;
                    }
                }
            }
        }
        if italic {
            continue;
        }

        // 普通字符
        let ch = text[i..].chars().next().unwrap_or_default();
        plain.push(ch);
        i += ch.len_utf8();
    }

    if !plain.is_empty() {
        spans.push(InlineSpan::new(plain, InlineStyle::Plain));
    }
    spans
}

fn push_span(spans: &mut Vec<InlineSpan>, plain: &mut String, style: InlineStyle, text: String) {
    if text.is_empty() {
        return;
    }
    if !plain.is_empty() {
        spans.push(InlineSpan::new(std::mem::take(plain), InlineStyle::Plain));
    }
    spans.push(InlineSpan::new(text, style));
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
    if let Some((_, rest)) = heading_of(line) {
        return rest;
    }
    if let Some(rest) = bullet_of(line) {
        return rest;
    }
    if let Some(rest) = numbered_of(line) {
        return rest;
    }
    line
}

// ── 绘制 ────────────────────────────────────────────────────────────

/// 把块列表画进当前 Ui（垂直排布，宽度跟 ui.available_width()）。
pub fn paint(ui: &mut Ui, blocks: &[MdBlock], base_size: f32) {
    let mut numbered = 0usize;
    for (index, block) in blocks.iter().enumerate() {
        if let MdBlock::Numbered(spans) = block {
            numbered += 1;
            marker_row(ui, &format!("{numbered}."), spans, base_size);
            continue;
        }
        numbered = 0;
        match block {
            MdBlock::Paragraph(spans) => {
                paint_spans(ui, spans, base_size, false);
            }
            MdBlock::Heading { level, spans } => {
                let size = if *level <= 2 { 14.0 } else { base_size };
                ui.add_space(2.0);
                paint_spans(ui, spans, size, true);
                ui.add_space(1.0);
            }
            MdBlock::Bullet(spans) => marker_row(ui, "•", spans, base_size),
            MdBlock::Numbered(_) => {}
            MdBlock::Code { lang: _, text } => paint_code(ui, index, text),
            MdBlock::Table { head, rows } => paint_table(ui, index, head, rows, base_size),
            MdBlock::Spacer => ui.add_space(SPACER_H),
        }
    }
}

fn emphatic(color: Color32) -> Color32 {
    if theme::is_dark() {
        theme::blend(color, Color32::WHITE, 0.35)
    } else {
        theme::blend(color, Color32::BLACK, 0.55)
    }
}

fn format_of(style: &InlineStyle, size: f32, heading: bool) -> egui::TextFormat {
    let base = theme::text_primary();
    let mut color = match style {
        InlineStyle::Link(_) => theme::brand(),
        _ => base,
    };
    let mut font_id = FontId::new(size, FontFamily::Proportional);
    let mut background = Color32::TRANSPARENT;
    let mut italics = false;
    let mut underline = Stroke::NONE;
    let mut strikethrough = Stroke::NONE;

    if heading {
        color = emphatic(base);
    }
    match style {
        InlineStyle::Plain => {}
        InlineStyle::Bold => color = emphatic(color),
        InlineStyle::Italic => italics = true,
        InlineStyle::Underline => underline = Stroke::new(1.0, color),
        InlineStyle::Strike => strikethrough = Stroke::new(1.0, color),
        InlineStyle::Code => {
            font_id = FontId::new((size - 1.0).max(9.0), FontFamily::Monospace);
            background = theme::blend(theme::card_bg(), theme::text_primary(), 0.07);
        }
        InlineStyle::Link(_) => {
            underline = Stroke::new(1.0, theme::brand());
        }
    }

    egui::TextFormat {
        font_id,
        color,
        background,
        italics,
        underline,
        strikethrough,
        line_height: Some(size * PARAGRAPH_LEADING),
        ..Default::default()
    }
}

fn spans_job(spans: &[InlineSpan], size: f32, heading: bool, width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width.max(1.0);
    for span in spans {
        job.append(&span.text, 0.0, format_of(&span.style, size, heading));
    }
    job
}

/// 画一段可换行的富文本，返回占用高度。
fn paint_spans(ui: &mut Ui, spans: &[InlineSpan], size: f32, heading: bool) -> f32 {
    if spans.is_empty() {
        return 0.0;
    }
    let width = ui.available_width();
    let job = spans_job(spans, size, heading, width);
    let galley = ui.painter().layout_job(job);
    let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter()
        .galley(rect.min, galley.clone(), theme::text_primary());
    if heading {
        // 没有 bold 字重：把同一段再偏移 0.6pt 画一遍，视觉上加粗（只用于标题）
        ui.painter().galley(
            rect.min + Vec2::new(0.6, 0.0),
            galley,
            emphatic(theme::text_primary()),
        );
    }
    rect.height()
}

/// 列表行：缩进 + 标记 + 正文（正文按剩余宽度换行）。
fn marker_row(ui: &mut Ui, marker: &str, spans: &[InlineSpan], size: f32) {
    let font = FontId::new(size, FontFamily::Proportional);
    let marker_w = ui
        .painter()
        .layout_no_wrap(marker.to_string(), font.clone(), theme::text_faint())
        .size()
        .x
        + MARKER_GAP;
    let text_w = (ui.available_width() - LIST_INDENT - marker_w).max(1.0);
    ui.horizontal_top(|ui| {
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
        let job = spans_job(spans, size, false, text_w);
        let galley = ui.painter().layout_job(job);
        let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
        ui.painter().galley(rect.min, galley, theme::text_primary());
    });
}

/// 围栏代码块：等宽 11pt、圆角底、最高 160pt 内滚、可选中复制。
fn paint_code(ui: &mut Ui, index: usize, text: &str) {
    let bg = theme::blend(theme::card_bg(), theme::text_primary(), 0.05);
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(6, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let scroll_salt = ("ai_md_code", index);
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
    index: usize,
    head: &[Vec<InlineSpan>],
    rows: &[Vec<Vec<InlineSpan>>],
    base_size: f32,
) {
    let size = (base_size - 1.0).max(9.0);
    ui.add_space(4.0);
    egui::ScrollArea::horizontal()
        .id_salt(("ai_md_table", index))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new(("ai_md_grid", index))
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

/// 供外部量高度用：逐块累加排版高度（在同一个 Ui 里调用以复用字体度量）。
pub fn measure(ui: &Ui, blocks: &[MdBlock], base_size: f32) -> f32 {
    measure_width(ui, blocks, base_size, ui.available_width())
}

/// 同上，但显式给排版宽度（活动条里的内容宽度不等于 ui.available_width）。
pub fn measure_width(ui: &Ui, blocks: &[MdBlock], base_size: f32, width: f32) -> f32 {
    let mut total = 0.0f32;
    for block in blocks {
        total += match block {
            MdBlock::Paragraph(spans) | MdBlock::Bullet(spans) | MdBlock::Numbered(spans) => {
                let job = spans_job(spans, base_size, false, width);
                ui.painter().layout_job(job).size().y
            }
            MdBlock::Heading { level, spans } => {
                let size = if *level <= 2 { 14.0 } else { base_size };
                let job = spans_job(spans, size, true, width);
                ui.painter().layout_job(job).size().y + 3.0
            }
            MdBlock::Code { .. } => CODE_MAX_H + 8.0,
            MdBlock::Table { head, .. } => (head.len().max(1) as f32) * (base_size + 4.0),
            MdBlock::Spacer => SPACER_H,
        };
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans_text(spans: &[InlineSpan]) -> String {
        spans.iter().map(|span| span.text.as_str()).collect()
    }

    fn code_text(blocks: &[MdBlock]) -> String {
        blocks
            .iter()
            .find_map(|block| match block {
                MdBlock::Code { text, .. } => Some(text.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    #[test]
    fn parses_headings_with_level() {
        let blocks = parse("# 一级\n### 三级");
        assert!(
            matches!(&blocks[0], MdBlock::Heading { level: 1, spans } if spans_text(spans) == "一级")
        );
        assert!(matches!(&blocks[1], MdBlock::Heading { level: 3, .. }));
    }

    #[test]
    fn parses_bullet_and_numbered_lists() {
        let blocks = parse("- 甲\n* 乙\n+ 丙\n1. 一\n2) 二");
        let bullets: Vec<String> = blocks
            .iter()
            .filter_map(|block| match block {
                MdBlock::Bullet(spans) => Some(spans_text(spans)),
                _ => None,
            })
            .collect();
        let numbered: Vec<String> = blocks
            .iter()
            .filter_map(|block| match block {
                MdBlock::Numbered(spans) => Some(spans_text(spans)),
                _ => None,
            })
            .collect();
        assert_eq!(bullets, vec!["甲", "乙", "丙"]);
        assert_eq!(numbered, vec!["一", "二"]);
    }

    #[test]
    fn parses_fenced_code_and_keeps_unclosed_fence() {
        let blocks = parse("```rust\nlet a = 1;\n```");
        assert_eq!(code_text(&blocks), "let a = 1;");
        assert!(matches!(&blocks[0], MdBlock::Code { lang, .. } if lang == "rust"));

        // 未闭合：按代码块画到末尾
        let blocks = parse("说明\n```\n第一行\n第二行");
        assert_eq!(code_text(&blocks), "第一行\n第二行");
    }

    #[test]
    fn parses_table_only_with_separator_row() {
        let blocks = parse("| a | b |\n| --- | --- |\n| 1 | 2 |");
        match &blocks[0] {
            MdBlock::Table { head, rows } => {
                assert_eq!(head.len(), 2);
                assert_eq!(spans_text(&head[0]), "a");
                assert_eq!(rows.len(), 1);
                assert_eq!(spans_text(&rows[0][1]), "2");
            }
            other => panic!("期望表格，实际 {:?}", other),
        }

        // 没有分隔行 → 普通段落
        let blocks = parse("| a | b |\n| c | d |");
        assert!(matches!(&blocks[0], MdBlock::Paragraph(_)));
    }

    #[test]
    fn parses_inline_styles_and_escapes() {
        let spans = parse_inline("**粗** _斜_ __下__ ~~删~~ `码` [链](https://e.x) \\*星\\*");
        let styles: Vec<&InlineStyle> = spans
            .iter()
            .map(|span| &span.style)
            .filter(|style| !matches!(style, InlineStyle::Plain))
            .collect();
        assert_eq!(styles[0], &InlineStyle::Bold);
        assert_eq!(styles[1], &InlineStyle::Italic);
        assert_eq!(styles[2], &InlineStyle::Underline);
        assert_eq!(styles[3], &InlineStyle::Strike);
        assert_eq!(styles[4], &InlineStyle::Code);
        assert_eq!(styles[5], &InlineStyle::Link("https://e.x".into()));
        assert_eq!(spans.last().unwrap().text.trim(), "*星*");
    }

    #[test]
    fn joins_consecutive_lines_into_one_paragraph() {
        let blocks = parse("第一行\n第二行");
        assert_eq!(blocks.len(), 1);
        match &blocks[0] {
            MdBlock::Paragraph(spans) => assert_eq!(spans_text(spans), "第一行\n第二行"),
            other => panic!("期望段落，实际 {:?}", other),
        }
    }

    #[test]
    fn plain_preview_strips_markers() {
        assert_eq!(plain_preview("## **标题** 内容"), "标题 内容");
        assert_eq!(plain_preview("- `code` 项"), "code 项");
        assert_eq!(plain_preview("1. [链接](https://x) 说明"), "链接 说明");
        assert_eq!(plain_preview("\n\n正文第一行\n第二行"), "正文第一行");
        assert_eq!(plain_preview(""), "");
    }
}
