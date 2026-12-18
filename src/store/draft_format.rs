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
            Self::Italic => "斜体",
            Self::Underline => "下划线",
            Self::Strike => "删除线",
            Self::Spoiler => "剧透",
            Self::Code => "等宽",
            Self::Quote => "引用",
            Self::Date => "插入日期",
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
            Self::Date => "插入日期",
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
    /// 日期实体是否带时间：false 时 `time_precision` 发 none（只显示日期）。
    pub has_time: bool,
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

    pub fn is_empty(&self) -> bool {
        self.formats.is_empty()
    }

    /// 清空（发送 / 取消编辑 / 切会话）。
    pub fn clear(&mut self) {
        self.formats.clear();
    }

    /// 选区当前覆盖的格式位（格式条按钮高亮用；取交集，只要有一段没有就算没有）。
    pub fn covered(&self, text: &str, range: Range<usize>) -> u8 {
        covered_bits(text, &self.formats, range)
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
        self.formats = to_entities(&segs);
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
        has_time: bool,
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
        self.formats = to_entities(&segs);
        // to_entities 不带载荷，补回这一段的 unix_time。
        for format in &mut self.formats {
            if format.kind == FormatKind::Date
                && format.start <= range.start
                && range.end <= format.end
            {
                format.unix_time = unix_time;
                format.has_time = has_time;
            }
        }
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
        self.formats = to_entities(&segs);
        true
    }

    /// 草稿文本变了：平移 / 裁剪 / 丢弃实体，保证下标始终落在新文本上。
    pub fn reconcile(&mut self, old: &str, new: &str) {
        if old == new || self.formats.is_empty() {
            return;
        }
        let edit = common_edit(old, new);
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
fn entity_type(kind: FormatKind, slice: &str, date: (i32, bool)) -> Value {
    match kind {
        FormatKind::Bold => json!({ "@type": "textEntityTypeBold" }),
        FormatKind::Italic => json!({ "@type": "textEntityTypeItalic" }),
        FormatKind::Underline => json!({ "@type": "textEntityTypeUnderline" }),
        FormatKind::Strike => json!({ "@type": "textEntityTypeStrikethrough" }),
        FormatKind::Spoiler => json!({ "@type": "textEntityTypeSpoiler" }),
        FormatKind::Code if slice.contains('\n') => json!({ "@type": "textEntityTypePre" }),
        FormatKind::Code => json!({ "@type": "textEntityTypeCode" }),
        FormatKind::Quote => json!({ "@type": "textEntityTypeBlockQuote" }),
        FormatKind::Date => json!({
            "@type": "textEntityTypeDateTime",
            "unix_time": date.0,
            // 绝对时间：短日期 + 短时间；关掉「包含时间」时 time_precision 发 none。
            "formatting_type": {
                "@type": "dateTimeFormattingTypeAbsolute",
                "time_precision": if date.1 {
                    json!({ "@type": "dateTimePartPrecisionShort" })
                } else {
                    json!({ "@type": "dateTimePartPrecisionNone" })
                },
                "date_precision": { "@type": "dateTimePartPrecisionShort" },
                "show_day_of_week": false,
            },
        }),
    }
}

/// 日期片段的载荷 `(unix_time, has_time)`；非日期返回 `(0, false)`。
///
/// 日期实体可能被别的格式（粗体等）切成多个片段：用「包含」判断，别要求完全相等，
/// 否则片段化之后 unix_time 会退化成 0，日期信息就丢了。
fn date_payload(formats: &[DraftFormat], start: usize, end: usize) -> (i32, bool) {
    formats
        .iter()
        .find(|format| {
            format.kind == FormatKind::Date && format.start <= start && end <= format.end
        })
        .map(|format| (format.unix_time, format.has_time))
        .unwrap_or((0, false))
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
        .copied()
        .filter(|format| {
            format.start < format.end
                && format.end <= len
                && text.is_char_boundary(format.start)
                && text.is_char_boundary(format.end)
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
        if bound <= len && text.is_char_boundary(bound) {
            bounds.push(bound);
        }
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
fn to_entities(segments: &[(usize, usize, u8)]) -> Vec<DraftFormat> {
    let mut out: Vec<DraftFormat> = Vec::new();
    // 每种格式最近一条实体的下标：跨过别的格式继续同一段粗体时也能接上。
    let mut tail: [Option<usize>; 8] = [None; 8];
    for &(start, end, mask) in segments {
        for kind in FormatKind::ALL {
            if mask & kind.bit() == 0 {
                continue;
            }
            let slot = kind as usize;
            if let Some(index) = tail[slot] {
                if out[index].end == start {
                    out[index].end = end;
                    continue;
                }
            }
            out.push(DraftFormat {
                start,
                end,
                kind,
                unix_time: 0,
                has_time: false,
            });
            tail[slot] = Some(out.len() - 1);
        }
    }
    out
}

fn clamp_range(text: &str, range: Range<usize>) -> Range<usize> {
    let mut start = range.start.min(text.len());
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = range.end.max(start).min(text.len());
    while end < text.len() && !text.is_char_boundary(end) {
        end += 1;
    }
    start..end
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

#[cfg(test)]
mod tests {
    use super::*;

    fn state(formats: &[(usize, usize, FormatKind)]) -> DraftFormatState {
        DraftFormatState {
            formats: formats
                .iter()
                .map(|&(start, end, kind)| DraftFormat {
                    start,
                    end,
                    kind,
                    unix_time: 0,
                    has_time: false,
                })
                .collect(),
        }
    }

    fn ranges(state: &DraftFormatState, kind: FormatKind) -> Vec<(usize, usize)> {
        let mut out = state
            .formats()
            .iter()
            .filter(|format| format.kind == kind)
            .map(|format| (format.start, format.end))
            .collect::<Vec<_>>();
        out.sort_unstable();
        out
    }

    #[test]
    fn toggle_adds_then_removes_and_empty_selection_is_rejected() {
        let text = "hello world";
        let mut formats = DraftFormatState::default();
        assert!(formats.toggle(text, 0..5, FormatKind::Bold));
        assert_eq!(ranges(&formats, FormatKind::Bold), vec![(0, 5)]);
        assert!(formats.toggle(text, 0..5, FormatKind::Bold));
        assert!(formats.is_empty());
        assert!(!formats.toggle(text, 3..3, FormatKind::Bold));
    }

    #[test]
    fn toggle_over_partial_bold_splits_and_removes_only_selection() {
        let text = "abcdefghij";
        let mut formats = state(&[(0, 10, FormatKind::Bold)]);
        assert!(formats.toggle(text, 4..8, FormatKind::Bold));
        assert_eq!(ranges(&formats, FormatKind::Bold), vec![(0, 4), (8, 10)]);
        // 再点一次：只把选区补回粗体，不影响两端。
        assert!(formats.toggle(text, 4..8, FormatKind::Bold));
        assert_eq!(ranges(&formats, FormatKind::Bold), vec![(0, 10)]);
    }

    #[test]
    fn nested_formats_survive_and_clear_range_keeps_outside() {
        let text = "abcdefghij";
        let mut formats = state(&[(0, 10, FormatKind::Bold)]);
        assert!(formats.toggle(text, 2..5, FormatKind::Italic));
        assert_eq!(ranges(&formats, FormatKind::Bold), vec![(0, 10)]);
        assert_eq!(ranges(&formats, FormatKind::Italic), vec![(2, 5)]);
        assert_eq!(
            formats.covered(text, 2..5),
            FormatKind::Bold.bit() | FormatKind::Italic.bit()
        );
        assert_eq!(formats.covered(text, 2..6), FormatKind::Bold.bit());

        // 清除格式会连同选区里的粗体一起清掉，两端保留。
        assert!(formats.clear_range(text, 2..5));
        assert_eq!(ranges(&formats, FormatKind::Bold), vec![(0, 2), (5, 10)]);
        assert!(ranges(&formats, FormatKind::Italic).is_empty());
    }

    #[test]
    fn entities_use_utf16_offsets() {
        // "a😀b"：emoji 占 2 个 UTF-16 code unit、4 个 UTF-8 byte。
        let text = "a😀b";
        let formats = state(&[(1, 5, FormatKind::Bold)]);
        let entities = formats.entities_json(text);
        assert_eq!(entities.len(), 1);
        assert_eq!(entities[0]["offset"], 1);
        assert_eq!(entities[0]["length"], 2);
        assert_eq!(entities[0]["type"]["@type"], "textEntityTypeBold");
    }

    #[test]
    fn code_uses_pre_when_selection_has_newline() {
        let text = "a\nb";
        let formats = state(&[(0, 3, FormatKind::Code)]);
        let entities = formats.entities_json(text);
        assert_eq!(entities.len(), 1);
        assert_eq!(entities[0]["type"]["@type"], "textEntityTypePre");
    }

    #[test]
    fn entities_are_disjoint_even_when_formats_are_nested() {
        let text = "abcdefghij";
        let formats = state(&[(0, 10, FormatKind::Bold), (2, 5, FormatKind::Italic)]);
        let entities = formats.entities_json(text);
        // 0..2 bold / 2..5 bold+italic / 5..10 bold，共 4 条且两两不相交。
        let ranges = entities
            .iter()
            .map(|entity| {
                (
                    entity["offset"].as_i64().unwrap() as i32,
                    entity["length"].as_i64().unwrap() as i32,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(entities.len(), 4);
        // 只允许「完全相同的区间」这种嵌套（同段粗体+斜体），不允许部分交叉。
        for (index, first) in ranges.iter().enumerate() {
            for second in &ranges[index + 1..] {
                let overlaps = first.0 < second.0 + second.1 && second.0 < first.0 + first.1;
                assert!(!overlaps || first == second);
            }
        }
    }

    #[test]
    fn date_entity_uses_unix_time_and_absolute_format() {
        let text = "明天 10:00 开会";
        let mut formats = DraftFormatState::default();
        assert!(formats.insert_date(text, 0..10, 1_800_000_000, true));
        let entities = formats.entities_json(text);
        assert_eq!(entities.len(), 1);
        assert_eq!(entities[0]["type"]["@type"], "textEntityTypeDateTime");
        assert_eq!(entities[0]["type"]["unix_time"], 1_800_000_000i64);
        assert_eq!(
            entities[0]["type"]["formatting_type"]["@type"],
            "dateTimeFormattingTypeAbsolute"
        );
    }

    #[test]
    fn date_entity_without_time_uses_none_precision() {
        let text = "明天";
        let mut formats = DraftFormatState::default();
        assert!(formats.insert_date(text, 0..text.len(), 1_800_000_000, false));
        let entities = formats.entities_json(text);
        assert_eq!(entities.len(), 1);
        let formatting = &entities[0]["type"]["formatting_type"];
        assert_eq!(
            formatting["time_precision"]["@type"],
            "dateTimePartPrecisionNone"
        );
        assert_eq!(
            formatting["date_precision"]["@type"],
            "dateTimePartPrecisionShort"
        );
    }

    #[test]
    fn date_entity_is_dropped_when_its_text_changes() {
        let text = "明天 10:00";
        let mut formats = DraftFormatState::default();
        assert!(formats.insert_date(text, 0..text.len(), 1_800_000_000, true));
        formats.reconcile(text, "后天 10:00");
        assert!(formats.formats().is_empty());
    }

    #[test]
    fn reconcile_shifts_entities_after_the_edit() {
        let mut formats = state(&[(6, 11, FormatKind::Bold)]);
        formats.reconcile("hello world", "hello brave world");
        assert_eq!(ranges(&formats, FormatKind::Bold), vec![(12, 17)]);
    }

    #[test]
    fn reconcile_extends_format_when_typing_inside() {
        let mut formats = state(&[(0, 5, FormatKind::Bold)]);
        formats.reconcile("hello", "helXlo");
        // 在实体中间插入：新文字落在格式里，实体跟着变长；从实体末尾继续输入不算（按选中文字生效）。
        assert_eq!(ranges(&formats, FormatKind::Bold), vec![(0, 6)]);
    }

    #[test]
    fn reconcile_drops_entity_removed_with_its_text() {
        let mut formats = state(&[(0, 5, FormatKind::Bold), (6, 11, FormatKind::Italic)]);
        formats.reconcile("hello world", "world");
        assert!(ranges(&formats, FormatKind::Bold).is_empty());
        assert_eq!(ranges(&formats, FormatKind::Italic), vec![(0, 5)]);
    }

    #[test]
    fn reconcile_keeps_utf8_boundaries_after_emoji_edit() {
        // "a😀" 占 5 个 byte，实体从 "b" 开始（4 会落在 emoji 中间）。
        let mut formats = state(&[(5, 9, FormatKind::Bold)]);
        formats.reconcile("a😀bcde", "a😀bcde!");
        assert_eq!(ranges(&formats, FormatKind::Bold), vec![(5, 9)]);
    }
}
