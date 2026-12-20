//! 统计页与反应页：折线图卡片、坐标轴、数值/日期格式化。
//!
//! 统计页与反应页共享折线图卡片、坐标轴和数值 / 日期格式化。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use super::prims::{
    app_card, fade, loading_skeleton, page_hint, plain_pad, radio_row, row_divider, section_title,
    skeleton_block, truncate_text,
};
use super::state::{GroupEditOutcome, GroupEditState};
use super::types::{
    GroupEditData, GroupStatChart, GroupStatSeries, ReactionsMode, StatAxis, StatSeriesKind,
    REACTION_EMOJI_POOL,
};

/// 统计页：无权限 / 加载失败卡 → 概览 4 卡片网格。
/// 区间选择、折线图 / 柱状图、热门成员榜需要 statistics 接口数据，GroupEditData
/// 只提供 4 个概览数。
pub(super) fn stats_page(ui: &mut Ui, data: &GroupEditData, _out: &mut GroupEditOutcome) {
    if data.loading {
        loading_skeleton(ui, 4, false);
        return;
    }
    if !data.can_get_statistics {
        app_card(ui, |ui| {
            plain_pad(
                ui,
                Margin {
                    left: 0,
                    right: 0,
                    top: 48,
                    bottom: 48,
                },
                |ui| {
                    let (rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::hover());
                    let circle = Rect::from_center_size(
                        Pos2::new(rect.center().x, rect.top() + 24.0),
                        Vec2::splat(48.0),
                    );
                    ui.painter()
                        .circle_filled(circle.center(), 24.0, theme::divider());
                    icons::paint(
                        ui,
                        Icon::Lock,
                        Rect::from_center_size(circle.center(), Vec2::splat(24.0)),
                        theme::text_faint(),
                    );
                    let title = crate::i18n::tr_owned(
                        "own.profile.o_permission_to_view_statistics_dfb45758",
                    );
                    let g = ui.painter().layout_no_wrap(
                        title.clone(),
                        FontId::proportional(14.0),
                        theme::text_primary(),
                    );
                    ui.painter().galley(
                        Pos2::new(rect.center().x - g.size().x * 0.5, rect.bottom() + 12.0),
                        g,
                        theme::text_primary(),
                    );
                    ui.add_space(32.0);
                    page_hint(
                        ui,
                        &crate::i18n::tr_owned(
                            "own.profile.nly_administrators_can_view_statis_245c0999",
                        ),
                    );
                },
            );
        });
        return;
    }
    section_title(
        ui,
        &crate::i18n::tr("Statistics", "Statistics"),
    );
    let cards: [(Icon, &str, String); 4] = [
        (
            Icon::Users,
            "ChannelMembers",
            stat_number(data.stats.member_count as u64),
        ),
        (
            Icon::MessageSquare,
            "MessagesChartTitle",
            stat_number(data.stats.message_count),
        ),
        (
            Icon::Eye,
            "StatisticViews",
            stat_number(data.stats.view_count),
        ),
        (
            Icon::ArrowUp,
            "own.profile.day_growth_03007e53",
            if data.stats.growth_7d >= 0 {
                format!("+{}", stat_number(data.stats.growth_7d as u64))
            } else {
                format!("-{}", stat_number((-data.stats.growth_7d) as u64))
            },
        ),
    ];
    let gap = 12.0;
    let width = ui.available_width();
    // `grid grid-cols-2 lg:grid-cols-4 gap-3`（lg = 1024）。
    let cols = if width >= 1024.0 { 4usize } else { 2usize };
    let card_w = ((width - (cols - 1) as f32 * gap) / cols as f32).max(120.0);
    let h = 92.0;
    let rows = 4usize.div_ceil(cols);
    let (outer, _) = ui.allocate_exact_size(
        Vec2::new(width, h * rows as f32 + gap * (rows - 1) as f32),
        Sense::hover(),
    );
    for (index, (icon, label, value)) in cards.iter().enumerate() {
        let col = index % cols;
        let row = index / cols;
        let rect = Rect::from_min_size(
            Pos2::new(
                outer.left() + col as f32 * (card_w + gap),
                outer.top() + row as f32 * (h + gap),
            ),
            Vec2::new(card_w, h),
        );
        ui.painter()
            .rect_filled(rect, CornerRadius::same(12), theme::card_bg());
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(12),
            Stroke::new(1.0, theme::divider()),
            StrokeKind::Inside,
        );
        icons::paint(
            ui,
            *icon,
            Rect::from_center_size(
                Pos2::new(rect.left() + 16.0 + 8.0, rect.top() + 16.0 + 8.0),
                Vec2::splat(16.0),
            ),
            theme::text_faint(),
        );
        widgets::text(
            ui,
            Pos2::new(rect.left() + 16.0 + 20.0 + 8.0, rect.top() + 16.0 + 2.0),
            label,
            12.0,
            theme::text_faint(),
        );
        let g = ui.painter().layout_no_wrap(
            value.clone(),
            FontId::proportional(20.0),
            theme::text_primary(),
        );
        ui.painter().galley(
            Pos2::new(rect.left() + 16.0, rect.top() + 48.0),
            g,
            theme::text_primary(),
        );
    }

    // 补充趋势行（其余统计值：平均浏览 / 分享 / 回应…）。
    if !data.stats_trends.is_empty() {
        ui.add_space(16.0);
        let gap = 12.0;
        let width = ui.available_width();
        let cols = if width >= 1024.0 { 4usize } else { 2usize };
        let cell_w = ((width - (cols - 1) as f32 * gap) / cols as f32).max(120.0);
        let rows = data.stats_trends.len().div_ceil(cols);
        let (outer, _) = ui.allocate_exact_size(
            Vec2::new(
                width,
                68.0 * rows as f32 + gap * (rows.saturating_sub(1)) as f32,
            ),
            Sense::hover(),
        );
        for (index, trend) in data.stats_trends.iter().enumerate() {
            let rect = Rect::from_min_size(
                Pos2::new(
                    outer.left() + (index % cols) as f32 * (cell_w + gap),
                    outer.top() + (index / cols) as f32 * (68.0 + gap),
                ),
                Vec2::new(cell_w, 68.0),
            );
            ui.painter()
                .rect_filled(rect, CornerRadius::same(12), theme::card_bg());
            truncate_text(
                ui,
                Pos2::new(rect.left() + 14.0, rect.top() + 12.0),
                &trend.title,
                12.0,
                theme::text_faint(),
                (rect.width() - 28.0).max(40.0),
            );
            let value = if trend.percent {
                format!("{:.1}%", trend.value)
            } else {
                compact_count(trend.value)
            };
            truncate_text(
                ui,
                Pos2::new(rect.left() + 14.0, rect.top() + 34.0),
                &value,
                18.0,
                theme::text_primary(),
                (rect.width() - 28.0).max(40.0),
            );
        }
    }

    // App 风格图表区：TDLib statisticalGraph*（成员曲线 / 加入退出 / 消息类型…）。
    // statisticalGraphError 的图表已在数据层移除，这里不会再画空图占位。
    for chart in &data.charts {
        stat_chart_card(ui, chart);
    }
    if data.charts.is_empty() && !data.loading {
        ui.add_space(20.0);
        page_hint(
            ui,
            &crate::i18n::tr_owned("own.web.statspage_chartempty_30a0f383"),
        );
    }
}

/// 统计图表卡片：标题行 + 16 圆角卡面 + 折线（多序列自动配色）。
pub(super) fn stat_chart_card(ui: &mut Ui, chart: &GroupStatChart) {
    ui.add_space(20.0);
    let (head, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(head.left() + 4.0, head.top() + 3.0),
        &chart.title,
        14.0,
        theme::text_primary(),
    );
    ui.add_space(8.0);
    app_card(ui, |ui| {
        plain_pad(ui, Margin::symmetric(16, 14), |ui| {
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 150.0), Sense::hover());
            if chart.loading {
                skeleton_block(ui, rect.shrink2(Vec2::new(0.0, 6.0)), 12.0);
                return;
            }
            if let Some(error) = &chart.error {
                let (line, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 120.0), Sense::hover());
                truncate_text(
                    ui,
                    Pos2::new(line.center().x - 80.0, line.center().y - 8.0),
                    error,
                    12.0,
                    theme::text_faint(),
                    160.0,
                );
                return;
            }
            draw_stat_chart(ui, rect, chart);
        });
    });
}

/// 纯 egui 折线图：0 基线 + 3 条网格线 + 面积填充 + 折线 + 起止日期 + 峰值。
pub(super) fn draw_stat_chart(ui: &Ui, rect: Rect, chart: &GroupStatChart) {
    let series: Vec<&GroupStatSeries> = chart
        .series
        .iter()
        .filter(|item| item.points.len() > 1)
        .collect();
    if series.is_empty() {
        truncate_text(
            ui,
            Pos2::new(rect.center().x - 24.0, rect.center().y - 8.0),
            &crate::i18n::tr_owned("own.web.statspage_chartempty_30a0f383"),
            12.0,
            theme::text_faint(),
            120.0,
        );
        return;
    }
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y: f64 = 0.0;
    for item in &series {
        for (x, y) in &item.points {
            min_x = min_x.min(*x);
            max_x = max_x.max(*x);
            max_y = max_y.max(*y);
        }
    }
    if !min_x.is_finite() || !max_x.is_finite() || max_x <= min_x {
        return;
    }
    let max_y = if max_y <= 0.0 { 1.0 } else { max_y };
    let plot = Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.bottom() - 18.0));
    // 网格：0 基线 + 1/3、2/3 两条。
    for index in 0..3 {
        let t = index as f32 / 2.0;
        let y = plot.bottom() - plot.height() * t;
        ui.painter().line_segment(
            [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
            Stroke::new(1.0, fade(theme::divider(), 0.7)),
        );
    }
    let colors = [
        theme::brand(),
        Color32::from_rgb(0xf5, 0x9e, 0x0b),
        Color32::from_rgb(0x34, 0xd3, 0x99),
    ];
    // 分类统计（来源 / 语言 / 小时 / 星期）画柱状：每根柱子一个点。
    if chart.kind == StatSeriesKind::Bar {
        let groups = series
            .iter()
            .map(|item| item.points.len())
            .max()
            .unwrap_or(0);
        if groups > 0 {
            let slot_w = plot.width() / groups as f32;
            let bar_w = (slot_w / series.len() as f32 * 0.7).max(1.5);
            for (index, item) in series.iter().enumerate() {
                let color = colors[index % colors.len()];
                let mut ordered: Vec<&(f64, f64)> = item.points.iter().collect();
                ordered.sort_by(|a, b| a.0.total_cmp(&b.0));
                for (group, (_, y)) in ordered.iter().enumerate() {
                    let cx = plot.left() + slot_w * (group as f32 + 0.5);
                    let height =
                        (y.max(0.0) / max_y).clamp(0.0, 1.0) as f32 * plot.height().max(1.0);
                    let bar = Rect::from_min_max(
                        Pos2::new(cx - bar_w * 0.5, plot.bottom() - height),
                        Pos2::new(cx + bar_w * 0.5, plot.bottom()),
                    );
                    ui.painter().rect_filled(bar, CornerRadius::same(2), color);
                }
            }
        }
    }
    for (index, item) in series.iter().enumerate() {
        let color = colors[index % colors.len()];
        let mut points: Vec<Pos2> = item
            .points
            .iter()
            .map(|(x, y)| {
                let px = plot.left()
                    + ((x - min_x) / (max_x - min_x)).clamp(0.0, 1.0) as f32 * plot.width();
                let py =
                    plot.bottom() - (y.max(0.0) / max_y).clamp(0.0, 1.0) as f32 * plot.height();
                Pos2::new(px, py)
            })
            .collect();
        points.sort_by(|a, b| a.x.total_cmp(&b.x));
        if chart.kind == StatSeriesKind::Bar {
            continue;
        }
        // 面积填充：折线到基线的多边形。
        if points.len() > 1 {
            let mut fill = points.clone();
            fill.push(Pos2::new(points[points.len() - 1].x, plot.bottom()));
            fill.push(Pos2::new(points[0].x, plot.bottom()));
            ui.painter().add(egui::Shape::Path(egui::epaint::PathShape {
                points: fill,
                closed: true,
                fill: fade(color, 0.14),
                stroke: Stroke::NONE.into(),
            }));
            ui.painter()
                .add(egui::Shape::line(points.clone(), Stroke::new(2.0, color)));
        }
    }
    // 起止刻度 + 峰值（刻度按 X 轴语义显示：日期 / 小时 / 星期 / 分类序号）。
    let start = stat_axis_label(chart.axis, min_x);
    let end = stat_axis_label(chart.axis, max_x);
    let mid = stat_axis_label(chart.axis, (min_x + max_x) * 0.5);
    widgets::text(
        ui,
        Pos2::new(rect.left(), rect.bottom() - 14.0),
        &start,
        11.0,
        theme::text_faint(),
    );
    let mid_w = ui
        .painter()
        .layout_no_wrap(mid.clone(), FontId::proportional(11.0), theme::text_faint())
        .size()
        .x;
    widgets::text(
        ui,
        Pos2::new(rect.center().x - mid_w * 0.5, rect.bottom() - 14.0),
        &mid,
        11.0,
        theme::text_faint(),
    );
    let end_w = ui
        .painter()
        .layout_no_wrap(end.clone(), FontId::proportional(11.0), theme::text_faint())
        .size()
        .x;
    widgets::text(
        ui,
        Pos2::new(rect.right() - end_w, rect.bottom() - 14.0),
        &end,
        11.0,
        theme::text_faint(),
    );
    let peak = format!(
        "{} {}",
        crate::i18n::tr_owned("own.web.statspage_maxvalue_7d8fa679"),
        compact_count(max_y)
    );
    let peak_w = ui
        .painter()
        .layout_no_wrap(
            peak.clone(),
            FontId::proportional(11.0),
            theme::text_faint(),
        )
        .size()
        .x;
    widgets::text(
        ui,
        Pos2::new(rect.right() - peak_w, rect.top()),
        &peak,
        11.0,
        theme::text_faint(),
    );
}

/// 千分位分隔（128 → 128、20480 → 20 480），概览卡用。
pub(super) fn stat_number(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

/// 大数字压缩（12345 → 12.3K），图表标签用。
pub(super) fn compact_count(value: f64) -> String {
    if value >= 1_000_000.0 {
        format!("{:.1}M", value / 1_000_000.0)
    } else if value >= 10_000.0 {
        format!("{:.0}K", value / 1_000.0)
    } else if value >= 1_000.0 {
        format!("{:.1}K", value / 1_000.0)
    } else {
        format!("{value:.0}")
    }
}

/// 图表 x 轴刻度：按图表语义（日期 / 小时 / 星期 / 分类序数）显示。
///
/// 小时与星期图是 0..23 / 0..6 的序数（不是 Unix 秒），直接套日期格式化会画出
/// 1970 年的假日期，所以按 GraphAxis 分开处理。
pub(super) fn stat_axis_label(axis: StatAxis, x: f64) -> String {
    match axis {
        StatAxis::Hour => format!("{:.0}:00", x.clamp(0.0, 23.0)),
        StatAxis::Weekday => {
            // week 图 0 = 周一。
            const DAYS: [&str; 7] = [
                "own.legacy.monday_792c34e7",
                "own.legacy.tuesday_8f03441d",
                "own.legacy.wednesday_25455673",
                "own.legacy.thursday_18f1fd9e",
                "own.legacy.friday_4344fc13",
                "own.legacy.saturday_f0c6199a",
                "own.legacy.sunday_c3405710",
            ];
            let index = (x.round() as isize).clamp(0, 6) as usize;
            DAYS[index].to_owned()
        }
        StatAxis::Ordinal => format!("{x:.0}"),
        StatAxis::Date => stat_date_label(x),
    }
}

/// 图表 x 轴标签：Unix 秒按本地时区近似成 MM-DD（分类序数原样显示）。
pub(super) fn stat_date_label(x: f64) -> String {
    if x < 1_000_000_000.0 {
        return format!("{x:.0}");
    }
    let days = (x as i64 + 8 * 3600) / 86_400;
    let (year, month, day) = civil_from_days(days);
    let _ = year;
    format!("{month:02}-{day:02}")
}

/// Howard Hinnant 的 civil_from_days（1970-01-01 起的天数 → 年月日）。
pub(super) fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    ((y + if m <= 2 { 1 } else { 0 }) as i32, m as u32, d as u32)
}

/// 表情回应页：一个 section 内三选一（带说明的
/// radio 行）+ 部分回应时的 emoji 网格（mt-4 说明 + `p-3` 换行卡片，40x40
/// 圆角 8 按钮、选中蓝边 + 蓝底 10%）。
pub(super) fn reactions_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    _out: &mut GroupEditOutcome,
) {
    let lock = !data.can_change_info;
    section_title(
        ui,
        &crate::i18n::tr("Reactions", "ReactionsByEmotionChartTitle"),
    );
    app_card(ui, |ui| {
        let modes = [
            (
                ReactionsMode::All,
                crate::i18n::tr("ReactionsAll", "全部回应"),
                crate::i18n::tr_owned("own.profile.llow_all_reactions_c24a37ee"),
            ),
            (
                ReactionsMode::Some,
                crate::i18n::tr("ReactionsSome", "部分回应"),
                crate::i18n::tr_owned("own.profile.llow_only_selected_reactions_eaa55534"),
            ),
            (
                ReactionsMode::None,
                crate::i18n::tr("ReactionsNone", "禁止回应"),
                crate::i18n::tr_owned("own.profile.isable_reactions_643f4546"),
            ),
        ];
        for (index, (mode, title, hint)) in modes.iter().enumerate() {
            if index > 0 {
                row_divider(ui);
            }
            if radio_row(ui, title, Some(hint), state.reactions_mode == *mode) && !lock {
                state.reactions_mode = *mode;
            }
        }
    });
    if state.reactions_mode == ReactionsMode::Some {
        ui.add_space(16.0);
        page_hint(
            ui,
            &crate::i18n::tr("ReactionsSomeAbout", "选择允许成员使用的表情回应。"),
        );
        ui.add_space(8.0);
        let width = ui.available_width();
        let cell = 40.0;
        let gap = 8.0;
        let inner = width - 24.0;
        let cols = (((inner + gap) / (cell + gap)).floor() as usize).max(1);
        let rows = REACTION_EMOJI_POOL.len().div_ceil(cols);
        let grid_h = rows as f32 * cell + (rows.saturating_sub(1)) as f32 * gap;
        let (outer, _) = ui.allocate_exact_size(Vec2::new(width, grid_h + 24.0), Sense::hover());
        ui.painter()
            .rect_filled(outer, CornerRadius::same(12), theme::card_bg());
        ui.painter().rect_stroke(
            outer,
            CornerRadius::same(12),
            Stroke::new(1.0, theme::divider()),
            StrokeKind::Inside,
        );
        for (index, emoji) in REACTION_EMOJI_POOL.iter().enumerate() {
            let col = index % cols;
            let row = index / cols;
            let hit = Rect::from_min_size(
                Pos2::new(
                    outer.left() + 12.0 + col as f32 * (cell + gap),
                    outer.top() + 12.0 + row as f32 * (cell + gap),
                ),
                Vec2::splat(cell),
            );
            let selected = state.selected_reactions.iter().any(|e| e == emoji);
            if selected {
                ui.painter().rect_filled(
                    hit,
                    CornerRadius::same(8),
                    Color32::from_rgba_unmultiplied(
                        theme::brand().r(),
                        theme::brand().g(),
                        theme::brand().b(),
                        26,
                    ),
                );
                ui.painter().rect_stroke(
                    hit,
                    CornerRadius::same(8),
                    Stroke::new(2.0, theme::brand()),
                    StrokeKind::Inside,
                );
            }
            let g = ui.painter().layout_no_wrap(
                emoji.to_string(),
                FontId::proportional(24.0),
                theme::text_primary(),
            );
            ui.painter().galley(
                Pos2::new(
                    hit.center().x - g.size().x * 0.5,
                    hit.center().y - g.size().y * 0.5,
                ),
                g,
                theme::text_primary(),
            );
            let resp = ui.interact(
                hit,
                ui.scope_id().with(("group_reaction_emoji", index)),
                if lock { Sense::hover() } else { Sense::click() },
            );
            if resp.clicked() && !lock {
                if let Some(pos) = state.selected_reactions.iter().position(|e| e == emoji) {
                    state.selected_reactions.remove(pos);
                } else {
                    state.selected_reactions.push((*emoji).to_owned());
                }
            }
        }
    }
    if data.loading {
        ui.add_space(24.0);
        loading_skeleton(ui, 3, false);
    }
}
