//! 日历纯逻辑：公历换算、月网格、本地时间戳互转。
//!
//! 不依赖 egui / 平台 UI：日期选择器（`ui::components::date_picker`）与定时发送弹窗共用这一份。
//! 本地时区换算在 Windows 上走 `SystemTimeToFileTime` / `FileTimeToLocalFileTime`（跟随系统时区），
//! 其它平台退回固定东八区偏移（与 `data::text` 的既有口径一致）。

/// 可选日期的下限年份（Unix 0 = 1970-01-01）。
pub const MIN_YEAR: i32 = 1970;
/// 可选日期的上限年份（2035-12-31 23:59）。
pub const MAX_YEAR: i32 = 2035;

/// 某年是否闰年。
pub fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// 某年某月的天数（1..=12）。
pub fn days_in_month(year: i32, month: i32) -> u32 {
    const DAYS: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let index = (month.clamp(1, 12) - 1) as usize;
    if month == 2 && is_leap_year(year) {
        29
    } else {
        DAYS[index]
    }
}

/// 公历 → 距 1970-01-01 的天数（Howard Hinnant 的 days_from_civil）。
pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 距 1970-01-01 的天数 → (年, 月, 日)。
pub fn civil_from_days(days: i64) -> (i32, i32, i32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 }.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    (year as i32, month as i32, day as i32)
}

/// 星期几，**周一 = 0**（日历表头「一 二 三 四 五 六 日」）。
pub fn weekday_monday_first(year: i32, month: i32, day: i32) -> usize {
    let days = days_from_civil(year as i64, month as i64, day as i64);
    // 1970-01-01 是周四 → 周一为 0 时下标 3。
    ((days + 3).rem_euclid(7)) as usize
}

/// 网格里的一格：日号 + 是否属于当前展示的月份。
///
/// 相邻月份的日期也填进网格（淡显、可点），这样 6 行都排满、不会出现大片空白。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayCell {
    pub day: u32,
    pub in_month: bool,
}

/// 一个月的日历网格：6 行 × 7 列，每格都有值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthGrid {
    pub year: i32,
    pub month: i32,
    /// 本月 1 号落在第几列（0 = 周一）。
    pub first_column: usize,
    pub cells: [[DayCell; 7]; 6],
}

/// 生成某月的网格（含相邻月份补位）。
pub fn month_grid(year: i32, month: i32) -> MonthGrid {
    let first = weekday_monday_first(year, month, 1) as i64;
    let total = days_in_month(year, month) as i64;
    let (prev_year, prev_month) = shift_month(year, month, -1);
    let prev_total = days_in_month(prev_year, prev_month) as i64;
    let mut cells = [[DayCell {
        day: 1,
        in_month: false,
    }; 7]; 6];
    for slot in 0..42i64 {
        let day_index = slot - first + 1;
        let cell = if day_index < 1 {
            // 上月补位：从月末往前数。
            DayCell {
                day: (prev_total + day_index) as u32,
                in_month: false,
            }
        } else if day_index > total {
            DayCell {
                day: (day_index - total) as u32,
                in_month: false,
            }
        } else {
            DayCell {
                day: day_index as u32,
                in_month: true,
            }
        };
        cells[(slot / 7) as usize][(slot % 7) as usize] = cell;
    }
    MonthGrid {
        year,
        month,
        first_column: first as usize,
        cells,
    }
}

/// 月份加减（跨年）。
pub fn shift_month(year: i32, month: i32, delta: i32) -> (i32, i32) {
    let total = year * 12 + (month - 1) + delta;
    (total.div_euclid(12), total.rem_euclid(12) + 1)
}

/// 时间戳 → 本地 (年, 月, 日, 时, 分)。
pub fn local_parts(unix: i64) -> (i32, i32, i32, i32, i32) {
    #[cfg(windows)]
    unsafe {
        if let Some(parts) = windows_local_parts(unix) {
            return parts;
        }
    }
    let days = unix.div_euclid(86_400);
    let seconds = unix.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    (
        year,
        month,
        day,
        (seconds / 3600) as i32,
        ((seconds % 3600) / 60) as i32,
    )
}

#[cfg(windows)]
#[repr(C)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn FileTimeToLocalFileTime(file_time: *const i64, local: *mut i64) -> i32;
    fn LocalFileTimeToFileTime(local: *const i64, file_time: *mut i64) -> i32;
    fn FileTimeToSystemTime(file_time: *const i64, time: *mut SystemTime) -> i32;
    fn SystemTimeToFileTime(time: *const SystemTime, file_time: *mut i64) -> i32;
}

/// Windows：UTC 时间戳 → 本地日历字段（跟随系统时区与夏令时）。
#[cfg(windows)]
unsafe fn windows_local_parts(unix: i64) -> Option<(i32, i32, i32, i32, i32)> {
    let file = unix
        .saturating_add(11_644_473_600)
        .saturating_mul(10_000_000);
    let mut local = 0i64;
    let mut time = SystemTime {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    if FileTimeToLocalFileTime(&file, &mut local) == 0
        || FileTimeToSystemTime(&local, &mut time) == 0
    {
        return None;
    }
    Some((
        time.year as i32,
        time.month as i32,
        time.day as i32,
        time.hour as i32,
        time.minute as i32,
    ))
}

/// 本地日历字段 → 时间戳；字段非法返回 None。
pub fn make_local(year: i32, month: i32, day: i32, hour: i32, minute: i32) -> Option<i64> {
    if !(MIN_YEAR..=MAX_YEAR).contains(&year)
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month) as i32
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
    {
        return None;
    }

    #[cfg(windows)]
    unsafe {
        let time = SystemTime {
            year: year as u16,
            month: month as u16,
            day_of_week: 0,
            day: day as u16,
            hour: hour as u16,
            minute: minute as u16,
            second: 0,
            milliseconds: 0,
        };
        let mut local = 0i64;
        let mut file = 0i64;
        if SystemTimeToFileTime(&time, &mut local) == 0
            || LocalFileTimeToFileTime(&local, &mut file) == 0
        {
            return None;
        }
        return Some(file / 10_000_000 - 11_644_473_600);
    }

    #[cfg(not(windows))]
    {
        let days = days_from_civil(year as i64, month as i64, day as i64);
        Some(days * 86_400 + hour as i64 * 3600 + minute as i64 * 60)
    }
}

/// `YYYY-MM-DD`（本地时区）。
pub fn date_value(unix: i64) -> String {
    let (year, month, day, _, _) = local_parts(unix);
    format!("{year:04}-{month:02}-{day:02}")
}

/// `HH:MM`（本地时区）。
pub fn time_value(unix: i64) -> String {
    let (_, _, _, hour, minute) = local_parts(unix);
    format!("{hour:02}:{minute:02}")
}

/// `YYYY-MM-DD` + `HH:MM` → 时间戳（定时发送弹窗的文本输入用）。
pub fn parse_local(date: &str, time: &str) -> Option<i64> {
    let date_parts: Vec<i32> = date
        .split('-')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    let time_parts: Vec<i32> = time
        .split(':')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    if date_parts.len() != 3 || time_parts.len() != 2 {
        return None;
    }
    make_local(
        date_parts[0],
        date_parts[1],
        date_parts[2],
        time_parts[0],
        time_parts[1],
    )
}

/// 时间戳是否落在可选范围内（`unix 0` .. 2035-12-31 23:59 本地时间）。
pub fn in_range(unix: i64) -> bool {
    let Some(max) = make_local(MAX_YEAR, 12, 31, 23, 59) else {
        return false;
    };
    (0..=max).contains(&unix)
}
