//! 富文本实体绘制：资料页简介（TDLib userFullInfo.bio）与频道描述。
//!
//! 数据来源是 [crate::store::message::TextEntity]（与消息正文同一套 TDLib
//! formattedText.entities）。消息正文的渲染还要处理气泡限宽、引用块、custom emoji
//! 贴图等聊天专用逻辑，这里给资料卡提供一个小接口：
//!
//! - [height]：先量高（资料卡要先算整卡高度再分配矩形）；
//! - [paint]：按绝对坐标绘制，并返回被点击的链接目标。
//!
//! 没有实体时退回 [crate::data::links::scan_links] 的手写扫描（频道描述是纯文本，
//! TDLib 不提供实体），这样简介里的 URL / t.me / 邮箱依旧可点。

use eframe::egui::{self, Color32, FontId, Pos2, Sense, Stroke, Ui, Vec2};

use crate::data::links;
use crate::store::message::TextEntity;
use crate::theme;

/// 绘制选项。字号 / 行高资料卡正文（14px / leading-5 = 20px）。
#[derive(Debug, Clone)]
pub struct Options {
    pub size: f32,
    pub line_height: f32,
    pub color: Color32,
    pub brand: Color32,
    pub max_width: f32,
    /// false = 只画不响应点击（测量 / 只读场景）。
    pub interactive: bool,
    /// 整段使用强调色（标题等没有 bold 实体的文本）。
    pub bold: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            size: 14.0,
            line_height: 20.0,
            color: theme::text_primary(),
            brand: theme::brand(),
            max_width: 320.0,
            interactive: true,
            bold: false,
        }
    }
}

/// [paint] 的返回值：实际占用高度 + 本帧点中的链接目标。
#[derive(Debug, Clone, Default)]
pub struct PaintResult {
    pub height: f32,
    pub clicked: Option<String>,
}

/// 单行预览片段：正文或一个自定义 emoji。
#[derive(Debug, Clone, PartialEq, Eq)]
enum PreviewSegment {
    Text(String),
    CustomEmoji(i64),
}

/// 画一段单行富文本预览，超宽时按实际视觉宽度截断并补省略号。
///
/// 置顶栏 / 音乐入口等短条不能换行：普通文字继续走 Apple Color Emoji 混排，
/// `textEntityTypeCustomEmoji` 以 1.4× 字号的独立贴图画在行内，不退化回替代字符。
/// 截断发生在排版前，避免用 clip rect 把半个字或半个 emoji 硬切掉。
pub fn paint_inline_preview(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    entities: &[TextEntity],
    size: f32,
    color: Color32,
    max_width: f32,
) -> f32 {
    let max_width = max_width.max(1.0);
    if text.is_empty() || max_width <= 0.0 {
        return 0.0;
    }
    let size = if size.is_finite() && size >= 6.0 {
        size.min(64.0)
    } else {
        12.0
    };
    let normalized: String = text
        .chars()
        .map(|ch| match ch {
            '\n' | '\r' => ' ',
            _ => ch,
        })
        .collect();
    let map = TextMap::new(&normalized);
    let char_count = map.char_count();
    let mut ranges: Vec<(usize, usize, i64)> = entities
        .iter()
        .filter(|entity| entity.kind == "textEntityTypeCustomEmoji")
        .filter_map(|entity| {
            let id = entity.custom_emoji_id.filter(|id| *id > 0)?;
            let (start, end) = map.char_range(entity.offset, entity.length)?;
            (start < end).then_some((start, end, id))
        })
        .collect();
    ranges.sort_unstable_by_key(|(start, _, _)| *start);
    let mut spans: Vec<(usize, usize, i64)> = Vec::new();
    for range in ranges {
        if spans.last().is_none_or(|last| range.0 >= last.1) {
            spans.push(range);
        }
    }

    let mut segments: Vec<PreviewSegment> = Vec::new();
    let mut text_run = String::new();
    let mut cursor = 0usize;
    let mut span_index = 0usize;
    while cursor < char_count {
        if let Some(&(start, end, id)) = spans.get(span_index) {
            if cursor >= start {
                push_preview_text(&mut segments, std::mem::take(&mut text_run));
                if cursor < end {
                    segments.push(PreviewSegment::CustomEmoji(id));
                    cursor = end;
                }
                span_index += 1;
                continue;
            }
        }
        let byte = map.byte(cursor);
        if let Some(ch) = normalized.get(byte..).and_then(|rest| rest.chars().next()) {
            text_run.push(ch);
            cursor += 1;
        } else {
            break;
        }
    }
    push_preview_text(&mut segments, text_run);

    let emoji_side = size * 1.4;
    let segment_width = |segment: &PreviewSegment| match segment {
        PreviewSegment::Text(text) => crate::ui::components::emoji::measure_text(ui, text, size),
        PreviewSegment::CustomEmoji(_) => emoji_side,
    };
    let total_width: f32 = segments.iter().map(segment_width).sum();
    let ellipsis = "…";
    let ellipsis_width = crate::ui::components::emoji::measure_text(ui, ellipsis, size);

    let painted_segments = if total_width <= max_width {
        segments
    } else {
        let mut kept: Vec<PreviewSegment> = Vec::new();
        let mut budget = (max_width - ellipsis_width).max(0.0);
        let mut stopped = false;
        for segment in segments {
            if stopped {
                break;
            }
            match segment {
                PreviewSegment::CustomEmoji(id) => {
                    if emoji_side <= budget {
                        kept.push(PreviewSegment::CustomEmoji(id));
                        budget -= emoji_side;
                    } else {
                        stopped = true;
                    }
                }
                PreviewSegment::Text(text) => {
                    let mut prefix = String::new();
                    let mut index = 0usize;
                    while index < text.len() {
                        let end = crate::ui::components::emoji::next_cluster_end(&text, index);
                        let Some(cluster) = text.get(index..end) else {
                            stopped = true;
                            break;
                        };
                        let width = crate::ui::components::emoji::measure_text(ui, cluster, size);
                        if width <= budget {
                            prefix.push_str(cluster);
                            budget -= width;
                            index = end;
                        } else {
                            stopped = true;
                            break;
                        }
                    }
                    push_preview_text(&mut kept, prefix);
                }
            }
        }
        if ellipsis_width <= max_width {
            push_preview_text(&mut kept, ellipsis.to_owned());
        }
        kept
    };

    let mut x = pos.x;
    let center_y = pos.y + size * 0.65;
    for segment in painted_segments {
        match segment {
            PreviewSegment::Text(text) => {
                x += crate::ui::components::emoji::paint_text(
                    ui,
                    Pos2::new(x, pos.y),
                    &text,
                    size,
                    color,
                );
            }
            PreviewSegment::CustomEmoji(id) => {
                let rect = egui::Rect::from_center_size(
                    Pos2::new(x + emoji_side * 0.5, center_y),
                    Vec2::splat(emoji_side),
                );
                if !crate::ui::components::emoji::paint_cached(ui, id, rect) {
                    crate::ui::components::sticker::paint_placeholder(ui, rect, None);
                }
                x += emoji_side;
            }
        }
    }
    (x - pos.x).min(max_width)
}

fn push_preview_text(segments: &mut Vec<PreviewSegment>, text: String) {
    if text.is_empty() {
        return;
    }
    if let Some(PreviewSegment::Text(previous)) = segments.last_mut() {
        previous.push_str(&text);
    } else {
        segments.push(PreviewSegment::Text(text));
    }
}

/// 单个字符叠加后的样式（实体可嵌套，取并集）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Style {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    mono: bool,
    /// 行内代码（`textEntityTypeCode`）：等宽 + 强调字重、无底色、点击复制。
    code: bool,
    spoiler: bool,
    brand: bool,
    link: bool,
    /// 自定义 emoji 实体的替代字符：字形画成透明，视觉由贴图顶替
    /// （样只留位置不留字形）。
    custom_emoji: bool,
}

impl Style {
    fn merge(&mut self, other: Self) {
        self.bold |= other.bold;
        self.italic |= other.italic;
        self.underline |= other.underline;
        self.strike |= other.strike;
        self.mono |= other.mono;
        self.code |= other.code;
        self.spoiler |= other.spoiler;
        self.brand |= other.brand;
        self.link |= other.link;
        self.custom_emoji |= other.custom_emoji;
    }
}

/// UTF-16 code unit / char / byte 三种下标的换算表（TDLib 的 offset 以 UTF-16 计）。
struct TextMap {
    unit_to_char: Vec<usize>,
    char_to_byte: Vec<usize>,
}

impl TextMap {
    fn new(text: &str) -> Self {
        let mut unit_to_char = Vec::with_capacity(text.len() + 1);
        let mut char_to_byte = Vec::with_capacity(text.chars().count() + 1);
        for (char_idx, (byte_idx, ch)) in text.char_indices().enumerate() {
            char_to_byte.push(byte_idx);
            for _ in 0..ch.len_utf16() {
                unit_to_char.push(char_idx);
            }
        }
        char_to_byte.push(text.len());
        unit_to_char.push(char_to_byte.len().saturating_sub(1));
        Self {
            unit_to_char,
            char_to_byte,
        }
    }

    fn char_count(&self) -> usize {
        self.char_to_byte.len().saturating_sub(1)
    }

    fn byte(&self, char_idx: usize) -> usize {
        match self.char_to_byte.get(char_idx) {
            Some(byte) => *byte,
            None => self.char_to_byte.last().copied().unwrap_or(0),
        }
    }

    fn char_range(&self, offset: i32, length: i32) -> Option<(usize, usize)> {
        if length <= 0 {
            return None;
        }
        let start_unit = offset.max(0) as usize;
        let end_unit = start_unit.saturating_add(length as usize);
        let cap = self.unit_to_char.last().copied().unwrap_or(0);
        let start = self.unit_to_char.get(start_unit).copied().unwrap_or(cap);
        let end = self.unit_to_char.get(end_unit).copied().unwrap_or(cap);
        (start < end).then_some((start, end))
    }
}

/// 量高：按段落排版后累加高度。与 [paint] 用同一套段落划分。
pub fn height(ui: &Ui, text: &str, entities: &[TextEntity], options: &Options) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let map = TextMap::new(text);
    let (styles, _) = resolve(text, &map, entities);
    let mut total = 0.0;
    for (lo, hi) in paragraph_ranges(text) {
        let job = paragraph_job(text, &map, &styles, lo, hi, options);
        let galley = ui.painter().layout_job(job);
        total += galley.size().y.max(options.line_height);
    }
    total.max(options.line_height)
}

/// 绘制到 origin（左上角），返回实际高度与点击目标。
pub fn paint(
    ui: &Ui,
    origin: Pos2,
    text: &str,
    entities: &[TextEntity],
    options: &Options,
) -> PaintResult {
    let mut result = PaintResult::default();
    if text.is_empty() {
        return result;
    }
    let map = TextMap::new(text);
    let (styles, targets) = resolve(text, &map, entities);
    let mut y = origin.y;
    for (para_idx, (lo, hi)) in paragraph_ranges(text).into_iter().enumerate() {
        let job = paragraph_job(text, &map, &styles, lo, hi, options);
        let galley = ui.painter().layout_job(job);
        let line_h = galley.size().y.max(options.line_height);
        // 空段落（连续换行）：保留一行空白。
        if galley.size().x <= 0.0 && galley.size().y <= 0.0 {
            y += options.line_height;
            result.height += options.line_height;
            continue;
        }
        let rect =
            egui::Rect::from_min_size(Pos2::new(origin.x, y), Vec2::new(galley.size().x, line_h));
        ui.painter().galley(rect.min, galley.clone(), options.color);
        // egui 只排位置；普通彩色 emoji 仍按项目统一的 Apple 位图覆盖，否则会露出
        // 系统字体的单色字形。自定义 emoji 随后画在 alt 字形上方，尺寸为 1.4×。
        crate::ui::components::emoji::overlay_galley(ui, &galley, rect.min);
        // 自定义 emoji：替位字形是透明的，这里叠真实贴图（未缓存画共享骨架并登记下载）。
        let spans = custom_emoji_spans(&map, entities, &styles, lo, hi);
        if !spans.is_empty() {
            crate::ui::components::emoji::paint_custom_emoji_spans(
                ui, rect.min, &galley, lo, &spans,
            );
        }
        if options.interactive {
            link_interact(
                ui,
                rect.min,
                &galley,
                &targets,
                lo,
                para_idx,
                &mut result.clicked,
            );
        }
        y += line_h;
        result.height += line_h;
    }
    result.height = result.height.max(options.line_height);
    result
}

/// 本段（char 区间 `[lo, hi)`）里的自定义 emoji 区间：`(绝对起始 char, 绝对结束 char, id)`。
///
/// 只收 `custom_emoji_id > 0` 的实体；`[paint]` 把绝对下标和本段起点一起交给
/// [crate::ui::components::emoji::paint_custom_emoji_spans] 做行内定位。
///
/// 判据是**每个字符是否被 custom emoji 实体覆盖**（`styles[].custom_emoji`），不是
/// 直接遍历实体区间：`paragraph_job` 会按样式把文本切成不同 piece，同一样式的
/// 相邻字符可能落在同一 piece 里，用实体原始 offset 反推位置会在换行 / 首尾空格时错开。
fn custom_emoji_spans(
    map: &TextMap,
    entities: &[TextEntity],
    styles: &[Style],
    lo: usize,
    hi: usize,
) -> Vec<(usize, usize, i64)> {
    let mut spans = Vec::new();
    for entity in entities
        .iter()
        .filter(|entity| entity.kind == "textEntityTypeCustomEmoji")
    {
        let Some(id) = entity.custom_emoji_id.filter(|id| *id > 0) else {
            continue;
        };
        let Some((start, end)) = map.char_range(entity.offset, entity.length) else {
            continue;
        };
        let from = start.max(lo);
        let to = end.min(hi);
        if from >= to {
            continue;
        }
        // 只保留真的被这条实体覆盖的字符（实体可能被更短的同类实体切碎）。
        if styles
            .get(from..to)
            .is_some_and(|slots| slots.iter().all(|slot| slot.custom_emoji))
        {
            spans.push((from, to, id));
        }
    }
    spans
}

/// 实体样式 + 每字符的点击目标。
fn resolve(
    text: &str,
    map: &TextMap,
    entities: &[TextEntity],
) -> (Vec<Style>, Vec<Option<String>>) {
    let char_count = map.char_count();
    let mut styles = vec![Style::default(); char_count];
    let mut targets: Vec<Option<String>> = vec![None; char_count];
    if entities.is_empty() {
        // 没有实体：手写扫描 URL / 邮箱（频道描述等纯文本）。
        for span in links::scan_links(text) {
            let (lo, hi) = byte_range_to_char(map, span.start, span.end);
            let style = Style {
                brand: true,
                link: true,
                ..Default::default()
            };
            for slot in styles.iter_mut().take(hi).skip(lo) {
                slot.merge(style);
            }
            for slot in targets.iter_mut().take(hi).skip(lo) {
                *slot = Some(span.target.clone());
            }
        }
        return (styles, targets);
    }
    for entity in entities {
        let Some((lo, hi)) = map.char_range(entity.offset, entity.length) else {
            continue;
        };
        let style = entity_style(entity);
        if style == Style::default() {
            continue;
        }
        for slot in styles.iter_mut().take(hi).skip(lo) {
            slot.merge(style);
        }
        if let Some(target) = entity_target(entity, text, map, lo, hi) {
            for slot in targets.iter_mut().take(hi).skip(lo) {
                *slot = Some(target.clone());
            }
        }
    }
    (styles, targets)
}

fn byte_range_to_char(map: &TextMap, start: usize, end: usize) -> (usize, usize) {
    let lo = char_index_for_byte(map, start);
    let hi = char_index_for_byte(map, end);
    (lo, hi)
}

fn char_index_for_byte(map: &TextMap, byte: usize) -> usize {
    // char_to_byte 单调递增；二分找第一个 > byte 的位置。
    match map.char_to_byte.binary_search(&byte) {
        Ok(idx) => idx,
        Err(idx) => idx,
    }
}

/// 实体类型 → 样式（与消息正文同一张映射表，去掉聊天专用类型）。
fn entity_style(entity: &TextEntity) -> Style {
    let mut style = Style::default();
    match entity.kind.as_str() {
        "textEntityTypeBold" => style.bold = true,
        "textEntityTypeItalic" => style.italic = true,
        "textEntityTypeUnderline" => style.underline = true,
        "textEntityTypeStrikethrough" => style.strike = true,
        "textEntityTypeSpoiler" => style.spoiler = true,
        // 自定义 emoji：替代字符只用于排版，字形必须画成透明，视觉由贴图顶替
        // （见 [paint] 的 overlay）。不这么标记的话，替代字符会被当成普通 emoji
        // 字形画出来，还会被删除线 / 下划线一起划穿。
        "textEntityTypeCustomEmoji" => style.custom_emoji = true,
        "textEntityTypeCode" | "textEntityTypePre" | "textEntityTypePreCode" => {
            style.mono = true;
            style.code = true;
        }
        "textEntityTypeMention"
        | "textEntityTypeMentionName"
        | "textEntityTypeHashtag"
        | "textEntityTypeCashtag"
        | "textEntityTypeBotCommand" => style.brand = true,
        "textEntityTypeUrl"
        | "textEntityTypeTextUrl"
        | "textEntityTypeEmailAddress"
        | "textEntityTypePhoneNumber" => {
            style.brand = true;
            style.link = true;
        }
        "textEntityTypeMath" => style.mono = true,
        _ => {}
    }
    style
}

/// 实体 → 点击目标（只有链接类 / 提及类有目标）。
fn entity_target(
    entity: &TextEntity,
    text: &str,
    map: &TextMap,
    lo: usize,
    hi: usize,
) -> Option<String> {
    let slice = || {
        text.get(map.byte(lo)..map.byte(hi))
            .unwrap_or_default()
            .to_owned()
    };
    match entity.kind.as_str() {
        "textEntityTypeTextUrl" => (!entity.url.trim().is_empty()).then(|| entity.url.clone()),
        "textEntityTypeUrl" => Some(slice()),
        "textEntityTypeEmailAddress" => Some(format!("mailto:{}", slice())),
        "textEntityTypePhoneNumber" => Some(slice()),
        "textEntityTypeMention" => Some(slice()),
        "textEntityTypeMentionName" => {
            (entity.user_id > 0).then(|| format!("tg://user?id={}", entity.user_id))
        }
        _ => None,
    }
}

/// 按换行切段落（char 区间，不含换行符）。
fn paragraph_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in text.chars().enumerate() {
        if ch == '\n' {
            ranges.push((start, idx));
            start = idx + 1;
        }
    }
    ranges.push((start, text.chars().count()));
    ranges
}

/// 单段排版：把 char 区间 [lo, hi) 按样式切成 section。
fn paragraph_job(
    text: &str,
    map: &TextMap,
    styles: &[Style],
    lo: usize,
    hi: usize,
    options: &Options,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = options.max_width.max(1.0);
    let mut start = lo;
    while start < hi {
        let style = styles.get(start).copied().unwrap_or_default();
        let mut end = start + 1;
        while end < hi && styles.get(end).copied().unwrap_or_default() == style {
            end += 1;
        }
        let piece = if style.spoiler {
            "█".repeat(end - start)
        } else {
            text.get(map.byte(start)..map.byte(end))
                .unwrap_or_default()
                .to_owned()
        };
        job.append(&piece, 0.0, format(style, options));
        start = end;
    }
    job
}

fn format(style: Style, options: &Options) -> egui::TextFormat {
    let base = if style.brand {
        options.brand
    } else {
        options.color
    };
    let color = if style.spoiler {
        theme::blend(theme::card_bg(), theme::text_primary(), 0.35)
    } else if style.custom_emoji {
        // 自定义 emoji：替代字符不画字形，只保留排版占位（贴图在 [paint] 里叠）。
        Color32::TRANSPARENT
    } else if style.bold || options.bold {
        emphatic(base)
    } else {
        base
    };
    let font_id = if style.mono {
        // 行内代码是「等宽 + 强调字重」（egui 的 FontId 没有字重，只能换 Bold 等宽面）；
        // 其余等宽（公式等）沿用略小字号。
        if style.code {
            theme::mono_bold_font(options.size)
        } else {
            FontId::monospace((options.size - 1.0).max(1.0))
        }
    } else {
        FontId::proportional(options.size)
    };
    // 行内代码不铺底色（只有等宽字体 +）。
    let background = Color32::TRANSPARENT;
    // 装饰线不能划穿自定义 emoji 贴图（emoji 是独立内联元素
    // 前后文字的下划线不会连到它上面）。
    let decorate = !style.spoiler && !style.custom_emoji;
    let underline = if (style.underline || style.link) && decorate {
        Stroke::new(1.0, color)
    } else {
        Stroke::NONE
    };
    let strikethrough = if style.strike && decorate {
        Stroke::new(1.0, color)
    } else {
        Stroke::NONE
    };
    egui::TextFormat {
        font_id,
        color,
        background,
        // 行内代码不叠斜体（只叠 Monospace）。
        italics: style.italic && !style.spoiler && !style.code,
        underline,
        strikethrough,
        line_height: Some(options.line_height),
        ..Default::default()
    }
}

/// 加粗降级：egui 默认字体族没有 bold 字重，用「浅色加深 / 深色提亮」制造强调。
fn emphatic(color: Color32) -> Color32 {
    if theme::is_dark() {
        theme::blend(color, Color32::WHITE, 0.35)
    } else {
        theme::blend(color, Color32::BLACK, 0.55)
    }
}

/// 给已排版的 galley 里可点片段挂手型光标，并在点击时把目标写回。
fn link_interact(
    ui: &Ui,
    origin: Pos2,
    galley: &egui::Galley,
    targets: &[Option<String>],
    char_base: usize,
    para_idx: usize,
    clicked: &mut Option<String>,
) {
    if !targets.iter().any(Option::is_some) {
        return;
    }
    let mut char_cursor = 0usize;
    for (row_idx, placed) in galley.rows.iter().enumerate() {
        let row_start = char_cursor;
        let row_chars = placed.row.glyphs.len();
        char_cursor = row_start + row_chars + usize::from(placed.ends_with_newline);
        let row_end = row_start + row_chars;
        let mut idx = row_start;
        while idx < row_end {
            let abs = char_base + idx;
            let Some(target) = targets.get(abs).and_then(|target| target.as_ref()) else {
                idx += 1;
                continue;
            };
            let mut end = idx + 1;
            while end < row_end
                && targets.get(char_base + end).and_then(|slot| slot.as_ref()) == Some(target)
            {
                end += 1;
            }
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            for glyph in placed.row.glyphs.get(idx..end).unwrap_or_default() {
                min_x = min_x.min(glyph.pos.x);
                max_x = max_x.max(glyph.pos.x + glyph.advance_width);
            }
            if min_x.is_finite() && max_x > min_x {
                let rect = egui::Rect::from_min_max(
                    origin + Vec2::new(min_x, placed.pos.y),
                    origin + Vec2::new(max_x, placed.pos.y + placed.row.size.y),
                );
                let resp = ui.interact(
                    rect,
                    ui.scope_id().with(("rich_link", para_idx, row_idx, idx)),
                    Sense::click(),
                );
                resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    *clicked = Some(target.clone());
                }
            }
            idx = end;
        }
    }
}
