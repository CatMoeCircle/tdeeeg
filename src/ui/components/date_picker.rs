//! 日期选择器组件：日网格 + 年 / 月网格面板 + 上弹的时间滚轮。
//!
//! - 顶部：左「今天」、中间「2026 年」「12 月」两个可点按钮、右侧 ‹ › 翻月（都直接排在同一个
//!   `ui.horizontal` 里，不放嵌套 ui：嵌套 ui 里的控件会被模态遮罩层的全屏点击区抢走点击）；
//! - 点年份 → 年份网格面板（3 列、可滚，当前年用品牌色胶囊标出）；
//! - 点月份 → 月份网格面板（3 列 × 4 行）；
//! - 中部：6 行排满的日号网格（相邻月份淡显、可点）；
//! - 底部：时间行；点胶囊在**上方弹出浮层**，里面是时 / 分两列滚轮，另可选 `--:--`（不带时间）。
//!
//! 取值范围：1970-01-01 00:00（Unix 0）~ 2035-12-31 23:59（`calendar::MIN_YEAR/MAX_YEAR` + `in_range`）。
//!
//! 滚轮在 `ui::components::wheel`，日期换算在 `data::calendar`，本文件只做组合与状态。

use eframe::egui::{self, CornerRadius, Sense, Stroke, Ui, Vec2};

use crate::data::calendar;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::wheel::{self, WheelState};

/// 单元格之间的间距（pt）。
const GAP: f32 = 3.0;
/// 日号单元格边长的上下限（pt）。
const CELL_MIN: f32 = 24.0;
const CELL_MAX: f32 = 40.0;
const CELL_RADIUS: u8 = 8;
/// 周表头行高。
const WEEKDAY_H: f32 = 16.0;
/// 行间距（pt）。
const ROW_GAP: f32 = 2.0;
/// 时间胶囊高度。
const PILL_H: f32 = 26.0;
/// 年 / 月面板的格子高度。
const PANEL_ROW_H: f32 = 32.0;
/// 年份面板的可视高度（约 6 行，超出滚动）。
const YEARS_VIEW_H: f32 = 192.0;

/// 当前展开的是哪一块面板。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    None,
    Years,
    Months,
}

/// 选择器状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatePickerState {
    pub year: i32,
    pub month: i32,
    pub day: u32,
    pub hour: i32,
    pub minute: i32,
    /// 是否带时间：关掉时实体只有日期（`time_precision: none`）。
    pub has_time: bool,
    /// 年 / 月网格面板。
    pub panel: Panel,
    /// 时间滚轮浮层是否展开。
    pub time_open: bool,
    /// 面板刚打开：下一帧把年份面板滚到当前年（只做一次，避免和手动滚动打架）。
    pub panel_fresh: bool,
}

impl DatePickerState {
    /// 从时间戳取本地日历字段（展示月份跟着值走）。
    pub fn from_timestamp(unix: i64) -> Self {
        let (year, month, day, hour, minute) = calendar::local_parts(unix);
        Self {
            year: year.clamp(calendar::MIN_YEAR, calendar::MAX_YEAR),
            month,
            day: day.max(1) as u32,
            hour,
            minute,
            has_time: true,
            panel: Panel::None,
            time_open: false,
            panel_fresh: false,
        }
    }

    /// 当前选择的时间戳；越界或字段非法（例如 2 月 30 日）返回 None。
    pub fn to_timestamp(&self) -> Option<i64> {
        calendar::make_local(
            self.year,
            self.month,
            self.day as i32,
            self.hour,
            self.minute,
        )
        .filter(|at| calendar::in_range(*at))
    }

    /// 换月：保持选中的日号，超出该月天数就夹到月末。
    fn set_month(&mut self, year: i32, month: i32) {
        self.year = year.clamp(calendar::MIN_YEAR, calendar::MAX_YEAR);
        self.month = month.clamp(1, 12);
        self.day = self.day.min(calendar::days_in_month(self.year, self.month));
    }

    fn set_day(&mut self, day: u32) {
        self.day = day.clamp(1, calendar::days_in_month(self.year, self.month));
    }

    /// 跳到「今天」（保留当前时分）。
    fn jump_to_today(&mut self, now: i64) {
        let (year, month, day, _, _) = calendar::local_parts(now);
        self.year = year.clamp(calendar::MIN_YEAR, calendar::MAX_YEAR);
        self.month = month;
        self.day = day.max(1) as u32;
    }

    fn toggle_panel(&mut self, panel: Panel) {
        self.panel = if self.panel == panel {
            Panel::None
        } else {
            panel
        };
        self.panel_fresh = self.panel != Panel::None;
        if self.panel != Panel::None {
            self.time_open = false;
        }
    }
}

/// 画日历（带时间行）；用户改了选择时返回新的时间戳。
pub fn show(ui: &mut Ui, state: &mut DatePickerState) -> Option<i64> {
    show_with_time(ui, state, true)
}

/// 画日历；`with_time = false` 时**整行时间都不显示**（不需要输入时间的宿主用它）。
pub fn show_with_time(ui: &mut Ui, state: &mut DatePickerState, with_time: bool) -> Option<i64> {
    let cell = ((ui.available_width() - GAP * 6.0) / 7.0).clamp(CELL_MIN, CELL_MAX);
    let mut changed = false;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(0.0, ROW_GAP);
        if month_header(ui, state, cell) {
            changed = true;
        }
        match state.panel {
            Panel::Years => {
                if years_panel(ui, state) {
                    changed = true;
                }
            }
            Panel::Months => {
                if months_panel(ui, state) {
                    changed = true;
                }
            }
            Panel::None => {
                weekday_header(ui, cell);
                if day_grid(ui, state, cell) {
                    changed = true;
                }
            }
        }
        if with_time {
            ui.add_space(ROW_GAP);
            if time_row(ui, state) {
                changed = true;
            }
        } else {
            state.time_open = false;
        }
    });
    if changed {
        state.to_timestamp()
    } else {
        None
    }
}

/// 顶部：[今天]  2026 年  12 月  ‹ ›
fn month_header(ui: &mut Ui, state: &mut DatePickerState, cell: f32) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        if text_button(ui, &crate::i18n::tr("ShortToday", "今天"), 40.0, cell) {
            state.jump_to_today(now_unix());
            changed = true;
        }
        let chevrons_w = cell * 2.0 + GAP;
        let title_area = (ui.available_width() - chevrons_w).max(96.0);
        let year_w = 58.0;
        let month_w = 46.0;
        let left_pad = ((title_area - year_w - month_w - GAP) * 0.5).max(0.0);
        ui.add_space(left_pad);
        if text_button(
            ui,
            &format!("{} {}", state.year, crate::i18n::tr("Year", "年")),
            year_w,
            cell,
        ) {
            state.toggle_panel(Panel::Years);
        }
        if text_button(
            ui,
            &format!("{} {}", state.month, crate::i18n::tr("Month", "月")),
            month_w,
            cell,
        ) {
            state.toggle_panel(Panel::Months);
        }
        let used = left_pad + year_w + month_w + GAP * 3.0;
        ui.add_space((title_area - used).max(0.0));
        if icon_button(ui, Icon::ChevronLeft, cell) {
            let (year, month) = calendar::shift_month(state.year, state.month, -1);
            let year = year.clamp(calendar::MIN_YEAR, calendar::MAX_YEAR);
            if year != state.year || month != state.month {
                state.set_month(year, month);
                changed = true;
            }
        }
        if icon_button(ui, Icon::ChevronRight, cell) {
            let (year, month) = calendar::shift_month(state.year, state.month, 1);
            let year = year.clamp(calendar::MIN_YEAR, calendar::MAX_YEAR);
            if year != state.year || month != state.month {
                state.set_month(year, month);
                changed = true;
            }
        }
    });
    changed
}

/// 年份网格面板：3 列、可滚，当前年用品牌色胶囊标出。
fn years_panel(ui: &mut Ui, state: &mut DatePickerState) -> bool {
    let mut changed = false;
    let total = ui.available_width();
    let col_w = (total - GAP * 2.0) / 3.0;
    let first = calendar::MIN_YEAR;
    let count = (calendar::MAX_YEAR - calendar::MIN_YEAR + 1) as usize;
    let rows = count.div_ceil(3);
    let selected_row = ((state.year - first) as usize) / 3;
    let scroll_salt = ui.make_persistent_id("composer-years-scroll");
    crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
    let mut area = crate::ui::components::touch_scroll::vertical(scroll_salt)
        .max_height(YEARS_VIEW_H)
        .auto_shrink([false, false]);
    if state.panel_fresh {
        let offset = (selected_row as f32 * PANEL_ROW_H - PANEL_ROW_H * 2.0).max(0.0);
        area = area.vertical_scroll_offset(offset);
        state.panel_fresh = false;
    }
    area.show(ui, |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.set_width(total);
            for row in 0..rows {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for column in 0..3 {
                        let index = row * 3 + column;
                        if index >= count {
                            ui.allocate_exact_size(Vec2::new(col_w, PANEL_ROW_H), Sense::hover());
                            continue;
                        }
                        let year = first + index as i32;
                        if panel_cell(ui, col_w, &format!("{year}"), year == state.year) {
                            state.set_month(year, state.month);
                            state.panel = Panel::None;
                            changed = true;
                        }
                    }
                });
            }
        });
    });
    changed
}

/// 月份网格面板：3 列 × 4 行。
fn months_panel(ui: &mut Ui, state: &mut DatePickerState) -> bool {
    let mut changed = false;
    let total = ui.available_width();
    let col_w = (total - GAP * 2.0) / 3.0;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.set_width(total);
        for row in 0..4 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for column in 0..3 {
                    let month = (row * 3 + column + 1) as i32;
                    let label = format!("{month} {}", crate::i18n::tr("Month", "月"));
                    if panel_cell(ui, col_w, &label, month == state.month) {
                        state.set_month(state.year, month);
                        state.panel = Panel::None;
                        changed = true;
                    }
                }
            });
        }
    });
    changed
}

/// 年 / 月面板里的一格：选中 = 品牌色胶囊，hover = 同圆角底（V6）。
fn panel_cell(ui: &mut Ui, width: f32, label: &str, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, PANEL_ROW_H), Sense::click());
    let hovered = response.hovered();
    let inner = rect.shrink2(Vec2::new(0.0, 3.0));
    if selected {
        ui.painter().rect_filled(
            inner,
            CornerRadius::same((PANEL_ROW_H * 0.5) as u8),
            theme::brand(),
        );
    } else if hovered {
        ui.painter()
            .rect_filled(inner, CornerRadius::same(CELL_RADIUS), theme::hover_bg());
    }
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(13.0),
        if selected {
            theme::on_brand()
        } else {
            theme::text_primary()
        },
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

/// 表头：一 二 三 四 五 六 日（周一开头，与 `calendar::weekday_monday_first` 一致）。
/// 表头只放得下短星期名：英文取前三个字母（Mon / Tue …），其它语言原样。
fn weekday_short(label: &str) -> String {
    let name = crate::i18n::tr_text(label);
    if name.chars().all(|ch| ch.is_ascii_alphabetic()) {
        name.chars().take(3).collect()
    } else {
        name
    }
}

fn weekday_header(ui: &mut Ui, cell: f32) {
    const LABELS: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        for label in LABELS {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(cell, WEEKDAY_H), Sense::hover());
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                weekday_short(label),
                egui::FontId::proportional(10.0),
                theme::text_muted(),
            );
        }
    });
}

/// 6 行 × 7 列的日号网格；相邻月份淡显，点了先翻月再选中。
fn day_grid(ui: &mut Ui, state: &mut DatePickerState, cell: f32) -> bool {
    let grid = calendar::month_grid(state.year, state.month);
    let (today_year, today_month, today_day, _, _) = calendar::local_parts(now_unix());
    let mut changed = false;
    for row in grid.cells {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for day_cell_value in row {
                let selected = day_cell_value.in_month && day_cell_value.day == state.day;
                let is_today = day_cell_value.in_month
                    && today_year == state.year
                    && today_month == state.month
                    && today_day as u32 == day_cell_value.day;
                if day_cell(
                    ui,
                    cell,
                    day_cell_value.day,
                    day_cell_value.in_month,
                    selected,
                    is_today,
                ) {
                    if !day_cell_value.in_month {
                        let delta = if day_cell_value.day > 20 { -1 } else { 1 };
                        let (year, month) = calendar::shift_month(state.year, state.month, delta);
                        state.set_month(year, month);
                    }
                    state.set_day(day_cell_value.day);
                    changed = true;
                }
            }
        });
    }
    changed
}

fn day_cell(
    ui: &mut Ui,
    cell: f32,
    day: u32,
    in_month: bool,
    selected: bool,
    is_today: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(cell), Sense::click());
    let hovered = response.hovered();
    let center = rect.center();
    let radius = cell * 0.5 - 1.0;
    if selected {
        ui.painter().circle_filled(center, radius, theme::brand());
    } else if hovered {
        ui.painter()
            .circle_filled(center, radius, theme::hover_bg());
    } else if is_today {
        ui.painter()
            .circle_stroke(center, radius, Stroke::new(1.0, theme::brand()));
    }
    let color = if selected {
        theme::on_brand()
    } else if !in_month {
        theme::text_faint()
    } else {
        theme::text_primary()
    };
    ui.painter().text(
        center,
        egui::Align2::CENTER_CENTER,
        day.to_string(),
        egui::FontId::proportional(12.5),
        color,
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

/// 底部：时间 + 胶囊（点开在**上方**弹出滚轮浮层）。
fn time_row(ui: &mut Ui, state: &mut DatePickerState) -> bool {
    let mut changed = false;
    let mut pill_rect = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (label_rect, _) = ui.allocate_exact_size(Vec2::new(34.0, PILL_H), Sense::hover());
        ui.painter().text(
            label_rect.left_center(),
            egui::Align2::LEFT_CENTER,
            crate::i18n::tr("Time", "时间"),
            egui::FontId::proportional(12.0),
            theme::text_primary(),
        );
        ui.add_space((ui.available_width() - 76.0).max(0.0));
        let (rect, response) = ui.allocate_exact_size(Vec2::new(76.0, PILL_H), Sense::click());
        let hovered = response.hovered();
        ui.painter().rect(
            rect,
            CornerRadius::same((PILL_H * 0.5) as u8),
            egui::Color32::TRANSPARENT,
            Stroke::new(
                1.0,
                if hovered {
                    theme::text_muted()
                } else {
                    theme::divider()
                },
            ),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            egui::pos2(rect.left() + 10.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            if state.has_time {
                format!("{:02}:{:02}", state.hour, state.minute)
            } else {
                "--:--".to_owned()
            },
            egui::FontId::monospace(12.5),
            theme::text_primary(),
        );
        icons::paint(
            ui,
            Icon::ChevronDown,
            egui::Rect::from_center_size(
                egui::pos2(rect.right() - 11.0, rect.center().y),
                Vec2::splat(12.0),
            ),
            theme::text_muted(),
        );
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.clicked() {
            state.time_open = !state.time_open;
            if state.time_open {
                state.panel = Panel::None;
            }
        }
        pill_rect = Some(rect);
    });
    if state.time_open {
        if let Some(rect) = pill_rect {
            let id = ui.make_persistent_id("composer-date-time");
            let mut hour = state.hour;
            let mut minute = state.minute;
            if let Some(edit) = time_popup(ui, id, &mut hour, &mut minute, rect, true) {
                state.hour = hour;
                state.minute = minute;
                match edit {
                    TimeEdit::Value => state.has_time = true,
                    TimeEdit::Cleared => {
                        state.has_time = false;
                        state.time_open = false;
                    }
                }
                changed = true;
            }
        }
    }
    changed
}

/// 时间滚轮浮层的编辑结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeEdit {
    /// 改了时 / 分。
    Value,
    /// 选了「--:-- 不含时间」。
    Cleared,
}

/// 时间滚轮浮层（可复用）：在 `anchor` 上方弹出时 / 分两列滚轮。
///
/// `allow_clear` 为真时多一个「--:-- 不含时间」选项（消息日期实体用）；
/// 营业时间这类只需要一个时间点的场景传 false。
pub fn time_popup(
    ui: &mut Ui,
    id: egui::Id,
    hour: &mut i32,
    minute: &mut i32,
    anchor: egui::Rect,
    allow_clear: bool,
) -> Option<TimeEdit> {
    let mut edit = None;
    let popup_w = 196.0;
    let popup_h = wheel::HEIGHT + if allow_clear { 34.0 } else { 16.0 };
    let pos = egui::pos2(
        anchor.center().x - popup_w * 0.5,
        anchor.top() - popup_h - 6.0,
    );
    let column_w = (popup_w - 20.0 - 6.0) * 0.5;
    egui::Area::new(id.with("area"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ui.ctx(), |popup_ui| {
            egui::Frame::new()
                // 必须不透明：popover_bg 只有 82% 不透明，压在下面内容上会透出来。
                .fill(theme::card_bg())
                .stroke(Stroke::new(1.0, theme::divider()))
                .corner_radius(CornerRadius::same(12))
                .shadow(theme::glass_shadow())
                .inner_margin(egui::Margin::same(8))
                .show(popup_ui, |ui| {
                    ui.set_width(popup_w - 16.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let mut h = WheelState::new((*hour).max(0) as usize, 24);
                        if wheel::wheel(
                            ui,
                            id.with("hour"),
                            &mut h,
                            column_w,
                            wheel::HEIGHT,
                            |index| format!("{index:02}"),
                        ) {
                            *hour = h.selected as i32;
                            edit = Some(TimeEdit::Value);
                        }
                        let mut m = WheelState::new((*minute).max(0) as usize, 60);
                        if wheel::wheel(
                            ui,
                            id.with("minute"),
                            &mut m,
                            column_w,
                            wheel::HEIGHT,
                            |index| format!("{index:02}"),
                        ) {
                            *minute = m.selected as i32;
                            edit = Some(TimeEdit::Value);
                        }
                    });
                    if allow_clear {
                        ui.add_space(2.0);
                        if text_button(
                            ui,
                            &format!("--:--  {}", crate::i18n::tr("NoTime", "不含时间")),
                            popup_w - 16.0,
                            20.0,
                        ) {
                            edit = Some(TimeEdit::Cleared);
                        }
                    }
                });
        });
    edit
}

/// 日期浮层（可复用）：在 `anchor` 下方弹出日历（不带时间行），底部一个「确定」。
///
/// 生日这类只需要日期的场景用它；调用方负责把返回值写成自己的字符串格式。
pub fn date_popup(
    ui: &mut Ui,
    id: egui::Id,
    state: &mut DatePickerState,
    anchor: egui::Rect,
) -> Option<i64> {
    let mut picked = None;
    let popup_w = 304.0;
    // 弹层高度按内容估：表头 + 周表头 + 6 行 + 底部按钮。
    let popup_h = 24.0 + 16.0 + (27.0 + 3.0) * 6.0 + 40.0 + 24.0;
    let screen = ui.ctx().viewport_rect();
    let y = if anchor.bottom() + popup_h + 8.0 < screen.bottom() {
        anchor.bottom() + 6.0
    } else {
        (anchor.top() - popup_h - 6.0).max(screen.top() + 8.0)
    };
    let x = anchor.left().clamp(
        screen.left() + 8.0,
        (screen.right() - popup_w - 8.0).max(screen.left() + 8.0),
    );
    egui::Area::new(id.with("area"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(x, y))
        .show(ui.ctx(), |popup_ui| {
            egui::Frame::new()
                .fill(theme::card_bg())
                .stroke(Stroke::new(1.0, theme::divider()))
                .corner_radius(CornerRadius::same(12))
                .shadow(theme::glass_shadow())
                .inner_margin(egui::Margin::same(12))
                .show(popup_ui, |ui| {
                    ui.set_width(popup_w - 24.0);
                    show_with_time(ui, state, false);
                    ui.add_space(6.0);
                    ui.vertical_centered(|ui| {
                        if text_button(ui, &crate::i18n::tr("OK", "确定"), 96.0, 26.0) {
                            picked = state.to_timestamp();
                        }
                    });
                });
        });
    picked
}
fn icon_button(ui: &mut Ui, icon: Icon, size: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let hovered = response.hovered();
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(CELL_RADIUS), theme::hover_bg());
    }
    icons::paint(
        ui,
        icon,
        rect.shrink(size * 0.3),
        if hovered {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

fn text_button(ui: &mut Ui, text: &str, width: f32, height: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let hovered = response.hovered();
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(CELL_RADIUS), theme::hover_bg());
    }
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(12.0),
        if hovered {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_at(year: i32, month: i32, day: u32, hour: i32, minute: i32) -> DatePickerState {
        DatePickerState {
            year,
            month,
            day,
            hour,
            minute,
            has_time: true,
            panel: Panel::None,
            time_open: false,
            panel_fresh: false,
        }
    }

    #[test]
    fn state_roundtrips_timestamp() {
        let at = calendar::make_local(2026, 12, 9, 14, 30).expect("合法时间");
        let state = DatePickerState::from_timestamp(at);
        assert_eq!(
            (state.year, state.month, state.day, state.hour, state.minute),
            (2026, 12, 9, 14, 30)
        );
        assert_eq!(state.to_timestamp(), Some(at));
        assert_eq!(state.panel, Panel::None);
        assert!(state.has_time);
    }

    #[test]
    fn changing_month_clamps_day_to_month_end() {
        let mut state = state_at(2026, 1, 31, 9, 0);
        state.set_month(2026, 2);
        assert_eq!(state.day, 28);
        state.set_month(2024, 2);
        assert_eq!(state.day, 28, "从 2 月换到闰年 2 月不该凭空变成 29");
    }

    #[test]
    fn year_is_limited_to_supported_range() {
        let mut state = state_at(2026, 12, 31, 9, 0);
        state.set_month(calendar::MIN_YEAR - 5, 1);
        assert_eq!((state.year, state.month), (calendar::MIN_YEAR, 1));
        state.set_month(calendar::MAX_YEAR + 5, 12);
        assert_eq!((state.year, state.month), (calendar::MAX_YEAR, 12));
    }

    #[test]
    fn timestamp_beyond_2035_is_rejected() {
        let last = state_at(2035, 12, 31, 23, 59);
        assert!(last.to_timestamp().is_some(), "上限本身允许");
        assert!(calendar::make_local(2036, 1, 1, 0, 0).is_none());
    }

    #[test]
    fn jump_to_today_keeps_time_of_day() {
        let now = calendar::make_local(2026, 12, 9, 14, 30).expect("合法时间");
        let mut state = state_at(2025, 3, 2, 8, 15);
        state.jump_to_today(now);
        assert_eq!((state.year, state.month, state.day), (2026, 12, 9));
        assert_eq!((state.hour, state.minute), (8, 15), "只跳日期，不动时分");
    }

    #[test]
    fn opening_a_panel_closes_the_other() {
        let mut state = state_at(2026, 12, 9, 10, 0);
        state.toggle_panel(Panel::Years);
        assert_eq!(state.panel, Panel::Years);
        state.toggle_panel(Panel::Months);
        assert_eq!(state.panel, Panel::Months);
        state.toggle_panel(Panel::Months);
        assert_eq!(state.panel, Panel::None);
    }

    #[test]
    fn invalid_day_is_rejected_by_timestamp() {
        let state = state_at(2026, 2, 30, 10, 0);
        assert!(state.to_timestamp().is_none());
    }
}
