//! 输入框富文本格式（草稿期的粗体 / 斜体 / 下划线 / 删除线 / 剧透 / 等宽 / 引用 / 日期）。
//!
//! 和 custom emoji 一样，草稿里的实体用 **UTF-8 byte range** 保存：\`String\` 上的所有编辑
//! 下标都是 byte；发送时再换成 TDLib \`formattedText.entities\` 要求的 **UTF-16 offset/length**。
//!
//! 这里只有数据与算法，不碰 egui：绘制在 \`ui::pages::message::format_bar\`，状态由
//! \`App::draft_formats\` 持有，输入框里的实时样式由 \`input.rs\` 的自定义 layouter 用
//! [segments] 生成。
//!
//! # 为什么按「格式位片段」处理
//!
//! TDLib 的实体数组要按偏移排序、可嵌套但不能乱序交叉。把文本按所有实体的边界切成片段，
//! 每个片段带一个格式位掩码，再按掩码生成实体，天然满足这个约束；切换格式也只是对
//! 片段掩码做按位与 / 或，不需要处理「部分重叠怎么拆」。

use std::ops::Range;

use serde_json::{json, Value};

/// 草稿支持的格式；顺序就是格式条按钮的顺序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FormatKind {
    Bold,
    Italic,
    Underline,
    Strike,
    Spoiler,
    Code,
    Quote,
    /// TDLib `textEntityTypeDateTime`。日期需要先选好时间点再插入 / 套用。
    Date,
}

impl FormatKind {
    pub const ALL: [Self; 8] = [
        Self::Bold,
        Self::Italic,
        Self::Underline,
        Self::Strike,
        Self::Spoiler,
        Self::Code,
        Self::Quote,
        Self::Date,
    ];

    /// 格式位掩码里的那一位（[segments] 的第三个返回值）。
    pub fn bit(self) -> u8 {
        1 << self as u8
    }

    /// 对应\`Strings.*` key。
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Bold => "Bold",
            Self::Italic => "Italic",
            Self::Underline => "Underline",
            Self::Strike => "Strike",
            Self::Spoiler => "Spoiler",
            Self::Code => "Mono",
            Self::Quote => "Quote",
            Self::Date => "AccDescrIVInsertDate",
        }
    }

    /// 语言包缺 key 时的中文兜底（\`i18n::tr\` 的 own 参数）。
    pub fn own_label(self) -> &'static str {
        match self {
            Self::Bold => "粗体",
            Self::Italic => "PhotoEditorTypefaceItalic",
            Self::Underline => "Underline",
            Self::Strike => "Strike",
            Self::Spoiler => "Spoiler",
            Self::Code => "Mono",
            Self::Quote => "ArticleQuote",
            Self::Date => "AccDescrIVInsertDate",
        }
    }

    /// 快捷键提示（\ 的 Formatting 子菜单）。
    pub fn shortcut(self) -> &'static str {
        match self {
            Self::Bold => "Ctrl+B",
            Self::Italic => "Ctrl+I",
            Self::Underline => "Ctrl+U",
            Self::Strike => "Ctrl+Shift+X",
            Self::Spoiler => "Ctrl+Shift+P",
            Self::Code => "Ctrl+Shift+M",
            Self::Quote => "Ctrl+Shift+.",
            Self::Date => "AccDescrIVInsertDate",
        }
    }
}

/// 草稿里的一个格式实体（UTF-8 byte 区间，左闭右开）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraftFormat {
    pub start: usize,
    pub end: usize,
    pub kind: FormatKind,
    /// `FormatKind::Date` 对应的 Unix 秒；其它格式为 0。
    ///
    /// 日期实体不能只靠正文文本表达：TDLib 要 `textEntityTypeDateTime.unix_time` 才能把
    /// 「今天」「10 分钟后」这类相对文本在查看时算成正确时间。默认用绝对短日期/短时间。
    pub unix_time: i32,
    /// 日期实体原有的 `DateTimeFormattingType`；`None` 表示保留原文不改写。
    pub formatting: Option<crate::data::text::DateFormatting>,
}

/// 输入框缓冲区内发生的一次精确编辑（UTF-8 byte 区间）。
///
/// 随编辑事件按顺序记录；实体同步据此重放，不能用公共前后缀去猜
/// 两个相同 fallback 的自定义 emoji 到底删了哪一个。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftEdit {
    pub range: Range<usize>,
    pub replacement: String,
}

impl DraftEdit {
    pub fn as_text_edit(&self) -> TextEdit {
        TextEdit::replace(self.range.clone(), self.replacement.len())
    }
}

/// 草稿格式状态：\`App::draft_formats\` 的唯一形态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DraftFormatState {
    formats: Vec<DraftFormat>,
}

impl DraftFormatState {
    pub fn formats(&self) -> &[DraftFormat] {
        &self.formats
    }

    /// 清空（发送 / 取消编辑 / 切会话）。
    pub fn clear(&mut self) {
        self.formats.clear();
    }

    /// 从输入框撤销 / 重做快照恢复完整格式；调用方保证快照文本与当前草稿一致。
    pub fn replace_formats(&mut self, formats: Vec<DraftFormat>) {
        self.formats = formats;
    }

    /// 对 [range.start, range.end) 切换 \`kind\`。空选区返回 false（调用方提示用户先选中文字）。
    pub fn toggle(&mut self, text: &str, range: Range<usize>, kind: FormatKind) -> bool {
        let range = clamp_range(text, range);
        if range.is_empty() {
            return false;
        }
        let segs = segments(text, &self.formats, &[range.start, range.end]);
        let covered = segs
            .iter()
            .filter(|(start, end, _)| range.start <= *start && *end <= range.end)
            .all(|(_, _, mask)| mask & kind.bit() != 0);
        let segs = segs
            .into_iter()
            .map(|(start, end, mut mask)| {
                if range.start <= start && end <= range.end {
                    if covered {
                        mask &= !kind.bit();
                    } else {
                        mask |= kind.bit();
                    }
                }
                (start, end, mask)
            })
            .collect::<Vec<_>>();
        let previous = self.formats.clone();
        self.formats = to_entities(&segs, |start, end| date_payload(&previous, start, end));
        true
    }

    /// 把 [range.start, range.end) 标为日期实体。
    ///
    /// 空选区时由调用方先插入一段日期文字再调用；这里只负责实体与时间点。
    /// `has_time = false` 表示只发日期（`time_precision: none`）。
    pub fn insert_date(
        &mut self,
        text: &str,
        range: Range<usize>,
        unix_time: i32,
        formatting: Option<crate::data::text::DateFormatting>,
    ) -> bool {
        let range = clamp_range(text, range);
        if range.is_empty() {
            return false;
        }
        let segs = segments(text, &self.formats, &[range.start, range.end]);
        let segs = segs
            .into_iter()
            .map(|(start, end, mut mask)| {
                if range.start <= start && end <= range.end {
                    mask |= FormatKind::Date.bit();
                }
                (start, end, mask)
            })
            .collect::<Vec<_>>();
        let previous = self.formats.clone();
        self.formats = to_entities(&segs, |start, end| {
            if range.start <= start && end <= range.end {
                Some((unix_time, formatting))
            } else {
                date_payload(&previous, start, end)
            }
        });
        true
    }

    /// 去掉选区内的全部格式；空选区返回 false。
    pub fn clear_range(&mut self, text: &str, range: Range<usize>) -> bool {
        let range = clamp_range(text, range);
        if range.is_empty() {
            return false;
        }
        let segs = segments(text, &self.formats, &[range.start, range.end]);
        let segs = segs
            .into_iter()
            .map(|(start, end, mask)| {
                if range.start <= start && end <= range.end {
                    (start, end, 0)
                } else {
                    (start, end, mask)
                }
            })
            .collect::<Vec<_>>();
        let previous = self.formats.clone();
        self.formats = to_entities(&segs, |start, end| date_payload(&previous, start, end));
        true
    }

    /// 草稿文本变了：平移 / 裁剪 / 丢弃实体，保证下标始终落在新文本上。
    pub fn reconcile(&mut self, old: &str, new: &str) {
        if old == new || self.formats.is_empty() {
            return;
        }
        let edit = common_edit(old, new);
        self.reconcile_edit(old.len(), edit, new);
    }

    /// 按显式编辑区间同步草稿格式（输入框的 TextBuffer 会记录精确删除 / 替换，
    /// 不依赖 `common_edit` 猜测相同 fallback 文本里删的是哪一段）。
    pub fn reconcile_edit(&mut self, _old_len: usize, edit: TextEdit, new: &str) {
        if edit.prefix == edit.old_end && edit.old_end == edit.new_end {
            return;
        }
        let shift = |value: usize| -> usize { (value as isize + edit.delta()).max(0) as usize };
        self.formats.retain_mut(|format| {
            if format.end <= edit.prefix {
                return true;
            }
            if format.start >= edit.old_end {
                format.start = shift(format.start);
                format.end = shift(format.end);
                return format.end <= new.len();
            }
            // 日期实体跟它覆盖的文字绑定：只有「被改动区间穿过」才丢弃（时间点不再对应原文）；
            // 整体在改动之后的上一步已经平移过了。
            if format.kind == FormatKind::Date {
                return false;
            }
            // 与改动区间相交：两头都保留，中间的被替换文本跟着变长 / 变短。
            let start = if format.start <= edit.prefix {
                format.start
            } else {
                edit.new_end
            };
            let end = if format.end >= edit.old_end {
                shift(format.end)
            } else {
                edit.prefix
            };
            if start >= end {
                return false;
            }
            format.start = start;
            format.end = end;
            true
        });
        self.formats.retain(|format| {
            format.start < format.end
                && format.end <= new.len()
                && new.is_char_boundary(format.start)
                && new.is_char_boundary(format.end)
        });
    }

    /// TDLib \`formattedText.entities\` 数组（UTF-16 offset/length）。
    pub fn entities_json(&self, text: &str) -> Vec<Value> {
        let mut out = Vec::new();
        // 片段两两不相交：宁可多几条实体，也不要发出「交叉」实体让 TDLib 拒绝。
        for (start, end, mask) in segments(text, &self.formats, &[]) {
            let slice = &text[start..end];
            let offset = utf16_len(&text[..start]);
            let length = utf16_len(slice);
            for kind in FormatKind::ALL {
                if mask & kind.bit() == 0 {
                    continue;
                }
                out.push(json!({
                    "@type": "textEntity",
                    "offset": offset,
                    "length": length,
                    "type": entity_type(kind, slice, date_payload(&self.formats, start, end)),
                }));
            }
        }
        out
    }
}

/// \`Code\` 单行走 \`textEntityTypeCode\`；含换行时退化成 \`textEntityTypePre\`
/// （mono 对多行同样落到整块等宽）。
fn entity_type(
    kind: FormatKind,
    slice: &str,
    date: Option<(i32, Option<crate::data::text::DateFormatting>)>,
) -> Value {
    match kind {
        FormatKind::Bold => json!({ "@type": "textEntityTypeBold" }),
        FormatKind::Italic => json!({ "@type": "textEntityTypeItalic" }),
        FormatKind::Underline => json!({ "@type": "textEntityTypeUnderline" }),
        FormatKind::Strike => json!({ "@type": "textEntityTypeStrikethrough" }),
        FormatKind::Spoiler => json!({ "@type": "textEntityTypeSpoiler" }),
        FormatKind::Code if slice.contains('\n') => json!({ "@type": "textEntityTypePre" }),
        FormatKind::Code => json!({ "@type": "textEntityTypeCode" }),
        FormatKind::Quote => json!({ "@type": "textEntityTypeBlockQuote" }),
        FormatKind::Date => {
            let (unix_time, formatting) = date.unwrap_or((0, None));
            json!({
                "@type": "textEntityTypeDateTime",
                "unix_time": unix_time,
                "formatting_type": date_formatting_json(formatting),
            })
        }
    }
}

fn date_part_json(part: crate::data::text::DatePart) -> Value {
    use crate::data::text::DatePart;
    json!({
        "@type": match part {
            DatePart::None => "dateTimePartPrecisionNone",
            DatePart::Short => "dateTimePartPrecisionShort",
            DatePart::Long => "dateTimePartPrecisionLong",
        }
    })
}

fn date_formatting_json(formatting: Option<crate::data::text::DateFormatting>) -> Value {
    use crate::data::text::DateFormatting;
    match formatting {
        None => Value::Null,
        Some(DateFormatting::Relative) => {
            json!({ "@type": "dateTimeFormattingTypeRelative" })
        }
        Some(DateFormatting::Absolute {
            time,
            date,
            day_of_week,
        }) => json!({
            "@type": "dateTimeFormattingTypeAbsolute",
            "time_precision": date_part_json(time),
            "date_precision": date_part_json(date),
            "show_day_of_week": day_of_week,
        }),
    }
}

/// 日期片段的载荷；非日期返回 `None`。
///
/// 日期实体可能被别的格式（粗体等）切成多个片段：用「包含」判断，别要求完全相等，
/// 否则片段化之后 unix_time 与格式精度会退化成默认值。
fn date_payload(
    formats: &[DraftFormat],
    start: usize,
    end: usize,
) -> Option<(i32, Option<crate::data::text::DateFormatting>)> {
    formats
        .iter()
        .find(|format| {
            format.kind == FormatKind::Date && format.start <= start && end <= format.end
        })
        .map(|format| (format.unix_time, format.formatting))
}

/// 把文本切成「格式位相同」的连续片段，覆盖 \`0..text.len()\` 且无缝。
///
/// \`extra_bounds\` 是额外要切开的点（选区两端），保证选区边界一定落在片段边界上。
pub fn segments(
    text: &str,
    formats: &[DraftFormat],
    extra_bounds: &[usize],
) -> Vec<(usize, usize, u8)> {
    let len = text.len();
    // 只接受落在当前文本、且落在字符边界上的实体：上一帧的格式可能比新文本长
    // （用户刚删掉一段），这里不能让它们参与切分或上色。
    let valid = formats
        .iter()
        .filter_map(|format| {
            let range = crate::data::text::snap_grapheme_range(
                text,
                format.start.min(len)..format.end.min(len),
            );
            (range.start < range.end).then(|| {
                let mut normalized = *format;
                normalized.start = range.start;
                normalized.end = range.end;
                normalized
            })
        })
        .collect::<Vec<_>>();
    let mut bounds = Vec::with_capacity(valid.len() * 2 + extra_bounds.len() + 2);
    bounds.push(0);
    bounds.push(len);
    for format in &valid {
        bounds.push(format.start);
        bounds.push(format.end);
    }
    for &bound in extra_bounds {
        let bound = crate::data::text::snap_grapheme_range(text, bound.min(len)..bound.min(len));
        bounds.push(bound.start);
        bounds.push(bound.end);
    }
    bounds.sort_unstable();
    bounds.dedup();
    let mut out = Vec::with_capacity(bounds.len().saturating_sub(1));
    for pair in bounds.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start == end {
            continue;
        }
        let mut mask = 0u8;
        for format in &valid {
            if format.start <= start && end <= format.end {
                mask |= format.kind.bit();
            }
        }
        out.push((start, end, mask));
    }
    out
}

/// 选区覆盖的格式位交集。
pub fn covered_bits(text: &str, formats: &[DraftFormat], range: Range<usize>) -> u8 {
    let range = clamp_range(text, range);
    if range.is_empty() {
        return 0;
    }
    let mut bits = u8::MAX;
    let mut any = false;
    for (start, end, mask) in segments(text, formats, &[range.start, range.end]) {
        if range.start <= start && end <= range.end {
            bits &= mask;
            any = true;
        }
    }
    if any {
        bits
    } else {
        0
    }
}

/// 片段 → 实体：同类且首尾相接就并成一条（中间插进来的别的格式不影响合并）。
fn to_entities(
    segments: &[(usize, usize, u8)],
    payload: impl Fn(usize, usize) -> Option<(i32, Option<crate::data::text::DateFormatting>)>,
) -> Vec<DraftFormat> {
    let mut out: Vec<DraftFormat> = Vec::new();
    // 每种格式最近一条实体的下标：跨过别的格式继续同一段粗体时也能接上。
    let mut tail: [Option<usize>; 8] = [None; 8];
    for &(start, end, mask) in segments {
        for kind in FormatKind::ALL {
            if mask & kind.bit() == 0 {
                continue;
            }
            let slot = kind as usize;
            let (unix_time, formatting) = if kind == FormatKind::Date {
                payload(start, end).unwrap_or((0, None))
            } else {
                (0, None)
            };
            if let Some(index) = tail[slot] {
                if out[index].end == start
                    && (kind != FormatKind::Date
                        || (out[index].unix_time, out[index].formatting) == (unix_time, formatting))
                {
                    out[index].end = end;
                    continue;
                }
            }
            out.push(DraftFormat {
                start,
                end,
                kind,
                unix_time,
                formatting,
            });
            tail[slot] = Some(out.len() - 1);
        }
    }
    out
}

fn clamp_range(text: &str, range: Range<usize>) -> Range<usize> {
    let start = range.start.min(text.len());
    let end = range.end.max(range.start).min(text.len());
    crate::data::text::snap_grapheme_range(text, start..end)
}

/// 两段文本的最小编辑：公共前缀 / 旧文本被替换区间终点 / 新文本替换区间终点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextEdit {
    pub prefix: usize,
    pub old_end: usize,
    pub new_end: usize,
}

impl TextEdit {
    pub fn delta(&self) -> isize {
        self.new_end as isize - self.old_end as isize
    }

    /// 显式替换 `range` 为 `replacement_len` bytes 的编辑描述。
    pub fn replace(range: Range<usize>, replacement_len: usize) -> Self {
        Self {
            prefix: range.start,
            old_end: range.end,
            new_end: range.start.saturating_add(replacement_len),
        }
    }
}

/// 计算 [TextEdit]（与 custom emoji 实体平移共用同一套定义）。
pub fn common_edit(old: &str, new: &str) -> TextEdit {
    let mut prefix = 0;
    while prefix < old.len()
        && prefix < new.len()
        && old.as_bytes()[prefix] == new.as_bytes()[prefix]
    {
        prefix += 1;
    }
    while prefix > 0 && (!old.is_char_boundary(prefix) || !new.is_char_boundary(prefix)) {
        prefix -= 1;
    }
    let mut suffix = 0;
    while suffix < old.len().saturating_sub(prefix)
        && suffix < new.len().saturating_sub(prefix)
        && old.as_bytes()[old.len() - 1 - suffix] == new.as_bytes()[new.len() - 1 - suffix]
    {
        suffix += 1;
    }
    while suffix > 0 && !old.is_char_boundary(old.len() - suffix) {
        suffix -= 1;
    }
    TextEdit {
        prefix,
        old_end: old.len() - suffix,
        new_end: new.len() - suffix,
    }
}

/// UTF-16 长度（TDLib 的 offset/length 单位）。
pub fn utf16_len(value: &str) -> i32 {
    value.encode_utf16().count() as i32
}
