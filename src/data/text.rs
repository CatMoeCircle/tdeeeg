//! 不依赖 egui 的纯文本工具与几何常量。

use crate::store::message::{MessageView, Shape};
use crate::store::models::{ChatItem, ChatKind};

/// 左栏面板的右内边距（`Panel::left` 的 frame margin，分栏线前的留白）。
pub const COLUMN_GAP: f32 = 4.0;

/// 气泡最大宽度（max-w-[460px]）。
pub const BUBBLE_MAX: f32 = 460.0;
/// 头像列宽（34px）。
pub const AVATAR: f32 = 34.0;
/// 头像圆角默认百分比（与设置项默认值一致：100 = 圆形）。
pub const DEFAULT_AVATAR_RADIUS: u8 = 100;

/// 同一发送者连续消息的合并上限（秒）：超过就重新显示头像与名字。
const GROUP_GAP_SECS: i64 = 300;

/// 消息行的排版选项。
#[derive(Debug, Clone, Copy)]
pub struct RowOpts {
    /// 群组 / 频道里在分组首行显示发送者名
    pub show_sender_name: bool,
    /// 头像圆角百分比（设置 → 外观 → 聊天列表 → 头像圆角角度；0 = 方形，100 = 圆形）。
    pub avatar_radius: u8,
}

impl Default for RowOpts {
    fn default() -> Self {
        Self {
            show_sender_name: false,
            avatar_radius: DEFAULT_AVATAR_RADIUS,
        }
    }
}

/// 是否分组首行（决定显示头像和发送者名）。
pub fn is_group_start(msg: &MessageView, prev: Option<&MessageView>) -> bool {
    let Some(prev) = prev else {
        return true;
    };
    // 频道帖每条都独立成组。
    if msg.channel_post || prev.channel_post {
        return true;
    }
    if prev.outgoing != msg.outgoing || prev.sender != msg.sender {
        return true;
    }
    if msg.date - prev.date > GROUP_GAP_SECS {
        return true;
    }
    if prev.shape() != msg.shape() {
        return true;
    }
    msg.shape() == Shape::Centered
}

/// 名字首字母（英文取前两个词首字母，中文取第一个字）。
pub fn initials_of(title: &str) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return "?".to_owned();
    }
    let mut chars = trimmed.chars();
    // 上面已判过 is_empty；仍按兜底处理，不 panic（H12）。
    let Some(first) = chars.next() else {
        return "?".to_string();
    };
    if first.is_ascii_alphanumeric() {
        let mut out = String::new();
        out.extend(first.to_uppercase());
        for word in trimmed.split_whitespace().skip(1) {
            if let Some(c) = word.chars().next() {
                if out.len() < 2 {
                    out.extend(c.to_uppercase());
                }
            }
        }
        out
    } else {
        first.to_string()
    }
}

/// 会话列表右上角时间：今天显示 HH:MM，更早显示 昨天 / 周几 / 日期。
pub fn chat_time_text(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(ts);
    if day_index(ts) == day_index(now) {
        clock_text(ts)
    } else {
        day_label(ts)
    }
}

/// 时间戳 → HH:MM（TDLib date 是 Unix 秒；本地时区暂按东八区处理，未做时区适配）。
pub fn clock_text(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let secs = (ts + 8 * 3600).rem_euclid(86_400);
    format!("{:02}:{:02}", secs / 3600, (secs % 3600) / 60)
}

/// 时间戳 → 日期分组标签（今天 / 昨天 / 周几 / M月D日 / YYYY年M月D日）。
pub fn day_label(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(ts);
    let (today, day) = (day_index(now), day_index(ts));
    match today - day {
        0 => crate::i18n::tr("ShortToday", "今天"),
        1 => crate::i18n::tr("ShortYesterday", "昨天"),
        // 天序号 0 = 1970-01-01 = 周四 → 下标要 +4 才能对齐星期。
        2..=6 => weekday_name((day + 4).rem_euclid(7) as usize),
        _ => {
            let (year, month, date) = civil_from_days(day);
            let (this_year, _, _) = civil_from_days(today);
            if year == this_year {
                crate::i18n::tr_fmt("{}月{}日", &[month.to_string(), date.to_string()])
            } else {
                crate::i18n::tr_fmt(
                    "{}年{}月{}日",
                    &[year.to_string(), month.to_string(), date.to_string()],
                )
            }
        }
    }
}

/// 完整星期名：语言包没有独立星期条目（只有 formatterWeek 这类格式串），
/// 因此按整词登记自有文案，避免「周」+「X」拼接后无法整句翻译。
const WEEKDAYS: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

/// 星期几的显示名：语言包没有独立的星期条目（只有 `formatterWeek` 这类格式串），
/// 所以先按中文原文反查 / 自有文案表，仍落空时保留「周X」。
fn weekday_name(index: usize) -> String {
    crate::i18n::tr_text(WEEKDAYS[index % 7])
}

/// 时间戳 → 天序号（东八区自然日，用于日期分组比较）。
pub fn day_index(ts: i64) -> i64 {
    (ts + 8 * 3600).div_euclid(86_400)
}

/// 天序号 → (年, 月, 日)（Howard Hinnant 的 civil_from_days）。
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// 秒数 → m:ss。
pub fn duration_text(seconds: i32) -> String {
    let seconds = seconds.max(0);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// 字节数 → 人类可读（1.2 MB）。
pub fn file_size_text(bytes: i64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes.max(0) as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", value as i64, UNITS[unit])
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

/// 示例数据（demo）用的静态分类；真实模式没有这些分类，只有 TDLib 聊天文件夹。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FolderKind {
    Private,
    Group,
    Channel,
    Bot,
}

impl FolderKind {
    pub fn matches(self, item: &ChatItem) -> bool {
        match self {
            Self::Private => {
                matches!(item.kind, ChatKind::Private | ChatKind::Secret) && !item.archived
            }
            Self::Group => item.kind == ChatKind::Group && !item.archived,
            Self::Channel => item.kind == ChatKind::Channel && !item.archived,
            Self::Bot => item.kind == ChatKind::Bot && !item.archived,
        }
    }
}

/// 一个分组标签的数据来源（TDLib 主列表 / demo 静态分类 / TDLib 聊天文件夹）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FolderSource {
    /// TDLib `chatListMain`（主对话列表）。
    Main,
    /// 示例数据的静态分类（私聊 / 群组 / 频道 / 机器人）。
    Category(FolderKind),
    /// TDLib 聊天文件夹（`chatListFolder { chat_folder_id }`）。
    Folder(i32),
}

impl FolderSource {
    pub fn matches(self, item: &ChatItem) -> bool {
        match self {
            // 「全部对话」= TDLib 的 chatListMain：没有主列表位置的会话（只归档 /
            // 只在分组 / 已从列表移除）不属于这里。
            Self::Main => !item.archived && item.in_main,
            Self::Category(kind) => kind.matches(item),
            Self::Folder(id) => !item.archived && item.folder_ids.contains(&id),
        }
    }

    /// 这条会话在当前 list 里是否置顶。
    ///
    /// TDLib 的 `is_pinned` 属于「某个 chat list 的位置」：分组内的置顶是独立状态，
    /// 不能拿主列表的 `pinned` 顶替（否则分组里单独置顶的会话不显示图钉，主列表
    /// 置顶的会话在分组里也会被误标）。归档列表沿用 `pinned`：归档也是独立 list，
    /// 会话在归档里时 `item.pinned` 保存的就是归档位置的值。
    pub fn is_pinned(self, item: &ChatItem) -> bool {
        match self {
            Self::Folder(id) => item.is_pinned_in_folder(id),
            Self::Main | Self::Category(_) => item.pinned,
        }
    }
}
// ── 日期实体（TDLib textEntityTypeDateTime）──────────────────────────────

/// 日期实体的格式（TDLib `DateTimeFormattingType` 的本地投影）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateFormatting {
    /// 相对当前时间：`5 分钟后` / `3 天前`。
    Relative,
    /// 绝对时间：日期 / 时间各取一档精度，可带星期。
    Absolute {
        time: DatePart,
        date: DatePart,
        day_of_week: bool,
    },
}

/// 日期 / 时间精度（TDLib `DateTimePartPrecision`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatePart {
    /// 不显示这一段。
    None,
    /// 短格式（日期 2026-12-10 / 时间 10:30）。
    Short,
    /// 长格式（日期 2026年12月10日 / 时间 10:30:05）。
    Long,
}

/// 日期实体在正文里的显示文本。
///
/// 绝对格式按精度拼「日期 时间」（可加星期）
/// 相对格式按与 `now` 的差值给「N 分钟后 / N 天前」。返回空串表示这一段不该显示。
pub fn date_entity_text(unix_time: i64, formatting: DateFormatting, now: i64) -> String {
    match formatting {
        DateFormatting::Relative => relative_date_text(unix_time, now),
        DateFormatting::Absolute {
            time,
            date,
            day_of_week,
        } => {
            let day = (unix_time > 0).then(|| {
                let (year, month, day) = civil_from_days(day_index(unix_time));
                (year, month, day)
            });
            let date_text = match (date, day) {
                (DatePart::Short, Some((year, month, day))) => {
                    format!("{year:04}-{month:02}-{day:02}")
                }
                (DatePart::Long, Some((year, month, day))) => {
                    crate::i18n::tr_text("{year}年{month}月{day}日")
                        .replace("{year}", &year.to_string())
                        .replace("{month}", &month.to_string())
                        .replace("{day}", &day.to_string())
                }
                _ => String::new(),
            };
            let time_text = match time {
                DatePart::Short => clock_text(unix_time),
                DatePart::Long => clock_text_long(unix_time),
                DatePart::None => String::new(),
            };
            let weekday = if day_of_week && unix_time > 0 {
                weekday_name((day_index(unix_time) + 4).rem_euclid(7) as usize)
            } else {
                String::new()
            };
            let mut parts: Vec<String> = Vec::new();
            if !weekday.is_empty() {
                parts.push(weekday);
            }
            if !date_text.is_empty() {
                parts.push(date_text);
            }
            if !time_text.is_empty() {
                parts.push(time_text);
            }
            parts.join(" ")
        }
    }
}

/// 时间戳 → HH:MM:SS（长格式时间）。
pub fn clock_text_long(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let secs = (ts + 8 * 3600).rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// 秒 / 分钟 / 小时 / 天 / 个月 / 年。
pub fn relative_date_text(ts: i64, now: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let secs = (ts - now).abs();
    // 过去时：分钟 / 小时 / 天 / 个月 / 年在 zh-hans 语言包里都有对应key（*Ago），走 tr；
    // 秒级与全部将来时中文语言包没有条目（只有英文 In* / SecondsAgo），走 tr_text ——
    // 模板串交给 / 自有文案表，避免中文界面露英文、英文界面露中文。
    let (value, template, key) = if secs < 60 {
        (secs, "{0} 秒", None)
    } else if secs < 3_600 {
        (
            secs / 60,
            "{0} 分钟",
            if secs > 0 { Some("MinutesAgo") } else { None },
        )
    } else if secs < 86_400 {
        (secs / 3_600, "{0} 小时", Some("HoursAgo"))
    } else if secs < 2_592_000 {
        (secs / 86_400, "{0} 天", Some("DaysAgo"))
    } else if secs < 31_536_000 {
        (secs / 2_592_000, "{0} 个月", Some("MonthsAgo"))
    } else {
        (secs / 31_536_000, "{0} 年", Some("YearsAgo"))
    };
    let future = ts - now > 0;
    let template = if future {
        // 将来时模板：中文原文 → / 自有文案表（"in {0} minutes"）。
        format!("{template}后")
    } else {
        format!("{template}前")
    };
    let text = match (key, future) {
        (Some(key), false) => crate::i18n::tr(key, &template),
        _ => crate::i18n::tr_text(&template),
    };
    text.replacen("{0}", &value.to_string(), 1)
}

#[cfg(test)]
mod date_tests {
    use super::*;

    #[test]
    fn absolute_short_date_and_time() {
        let ts = 1_800_000_000; // 2027-01-15 08:00 UTC → 东八区 16:00
        let text = date_entity_text(
            ts,
            DateFormatting::Absolute {
                time: DatePart::Short,
                date: DatePart::Short,
                day_of_week: false,
            },
            ts,
        );
        assert_eq!(text, "2027-01-15 16:00");
    }

    #[test]
    fn absolute_long_date_with_weekday() {
        let ts = 1_800_000_000;
        let text = date_entity_text(
            ts,
            DateFormatting::Absolute {
                time: DatePart::None,
                date: DatePart::Long,
                day_of_week: true,
            },
            ts,
        );
        // 星期名走 tr_text：测试进程没有加载语言包 → 打包英文（Friday）；
        // 中文语言包下是「周五」。两种都接受，锁定的是「星期在前、日期格式不变」。
        assert!(
            text == "周五 2027年1月15日" || text == "Friday 2027年1月15日",
            "unexpected: {text}"
        );
    }

    #[test]
    fn weekday_offset_matches_known_dates() {
        // 1970-01-01 是周四、2027-01-15 是周五：天序号 +4 才对齐。
        // 天序号 20796 = 2026-12-09 = 周三。
        let weekday = date_entity_text(
            20_796 * 86_400,
            DateFormatting::Absolute {
                time: DatePart::None,
                date: DatePart::None,
                day_of_week: true,
            },
            20_796 * 86_400,
        );
        // 同 absolute_long_date_with_weekday：语言无关地锁「周三」这一天。
        assert!(
            weekday == "周三" || weekday == "Wednesday",
            "unexpected: {weekday}"
        );
    }

    #[test]
    fn relative_text_uses_direction_and_units() {
        let now = 1_800_000_000;
        // 未加载语言包时打包英文优先，中文语言包下是中文：两种都接受，
        // 只锁「方向 + 单位」不被换错。
        assert!(
            matches!(
                relative_date_text(now + 300, now).as_str(),
                "5 分钟后" | "in 5 min"
            ),
            "{}",
            relative_date_text(now + 300, now)
        );
        assert!(
            matches!(
                relative_date_text(now - 7_200, now).as_str(),
                "2 小时前" | "2 hours ago"
            ),
            "{}",
            relative_date_text(now - 7_200, now)
        );
        assert_eq!(relative_date_text(0, now), "");
    }
}
