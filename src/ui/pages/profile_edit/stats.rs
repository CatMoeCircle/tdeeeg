//! 统计仪表盘、交互式图表与表情回应设置。

use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::touch;
use crate::ui::components::widgets;
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontId, Margin, Pos2, Rect, Sense, Stroke, StrokeKind,
    Ui, Vec2,
};

use super::prims::{
    app_card, card_fill, card_pad, fade, loading_skeleton, plain_pad, row_divider, row_hover_on,
    section_title, truncate_text,
};
use super::state::{GroupEditAction, GroupEditOutcome, GroupEditState};
use super::types::{
    GroupEditData, GroupStatChart, GroupStatPerson, GroupStatSeries, GroupStatTrend, ReactionsMode,
    StatAxis, StatSeriesKind, REACTION_EMOJI_POOL,
};

const GRID_GAP: f32 = 12.0;
const OVERVIEW_H: f32 = 104.0;
const CHART_ANIM_SECS: f32 = 0.42;
const CHART_PLOT_HEIGHT: f32 = 168.0;
const CHART_CARD_PAD_X: f32 = 16.0;
const CHART_CARD_PAD_Y: f32 = 14.0;
const LEADERBOARD_LIMIT: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrendTone {
    Positive,
    Negative,
    Neutral,
}

#[derive(Clone, Debug)]
struct MetricDelta {
    text: String,
    tone: TrendTone,
}

#[derive(Clone, Debug)]
struct MetricCard {
    icon: Icon,
    title: String,
    value: String,
    delta: Option<MetricDelta>,
    previous: Option<String>,
}

#[derive(Clone, Copy)]
struct ChartViewport {
    plot: Rect,
    y_min: f64,
    y_max: f64,
    progress: f32,
    kind: StatSeriesKind,
}

struct ChartDraw<'a> {
    rect: Rect,
    response: &'a egui::Response,
    chart: &'a GroupStatChart,
    chart_id: &'a str,
    seed: u64,
    visible: &'a [bool],
    progress: f32,
    touch_mode: bool,
}

/// 统计页：概览、区间、交互式图表与成员榜单。
pub(super) fn stats_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    if data.loading {
        loading_skeleton(ui, 4, false);
        ui.add_space(12.0);
        loading_skeleton(ui, 5, false);
        return;
    }
    if !data.can_get_statistics {
        permission_card(ui);
        return;
    }

    if data.stat_period_start > 0 && data.stat_period_end > 0 {
        period_row(ui, data.stat_period_start, data.stat_period_end);
        ui.add_space(14.0);
    }

    let metrics = overview_metrics(data);
    draw_metric_grid(ui, &metrics);

    if data.charts.is_empty() {
        ui.add_space(20.0);
        empty_statistics_card(ui);
    } else {
        ui.add_space(14.0);
        let seed = (data.chat_id as u64).rotate_left(17) ^ data.stat_period_end as u64;
        draw_chart_grid(ui, &data.charts, seed, state);
    }

    draw_leaderboards(ui, data, state, out);
}

fn permission_card(ui: &mut Ui) {
    card_pad(
        ui,
        Margin {
            left: 16,
            right: 16,
            top: 48,
            bottom: 48,
        },
        |ui| {
            let width = ui.available_width();
            let (icon_rect, _) = ui.allocate_exact_size(Vec2::new(width, 56.0), Sense::hover());
            let center = Pos2::new(icon_rect.center().x, icon_rect.center().y);
            ui.painter().circle_filled(center, 28.0, theme::divider());
            icons::paint(
                ui,
                Icon::Lock,
                Rect::from_center_size(center, Vec2::splat(24.0)),
                theme::text_muted(),
            );

            let title = crate::i18n::tr_owned("own.profile.no_permission_to_view_statistics");
            let title_w = raw_text_width(ui, &title, 15.0);
            widgets::text(
                ui,
                Pos2::new(
                    icon_rect.center().x - title_w * 0.5,
                    icon_rect.bottom() + 14.0,
                ),
                &title,
                15.0,
                theme::text_primary(),
            );
            ui.add_space(36.0);
            centered_wrapped(
                ui,
                &crate::i18n::tr_owned(
                    "own.profile.only_administrators_can_view_statistics_for_this_group_channel",
                ),
                12.0,
                theme::text_faint(),
            );
        },
    );
}

fn empty_statistics_card(ui: &mut Ui) {
    card_pad(ui, Margin::same(20), |ui| {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 72.0), Sense::hover());
        icons::paint(
            ui,
            Icon::BarChart2,
            Rect::from_center_size(
                Pos2::new(rect.center().x, rect.top() + 18.0),
                Vec2::splat(24.0),
            ),
            theme::text_faint(),
        );
        let text = crate::i18n::tr_owned("own.common.no_data");
        let width = raw_text_width(ui, &text, 13.0);
        widgets::text(
            ui,
            Pos2::new(rect.center().x - width * 0.5, rect.top() + 42.0),
            &text,
            13.0,
            theme::text_faint(),
        );
    });
}

fn period_row(ui: &mut Ui, start: i64, end: i64) {
    let start_text = full_date_label(start as f64);
    let end_text = full_date_label(end as f64);
    let range = if start == end {
        start_text
    } else {
        format!("{start_text} – {end_text}")
    };
    let width = raw_text_width(ui, &range, 12.0) + 42.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
    let pill = Rect::from_min_size(rect.min, Vec2::new(width.min(rect.width()), 30.0));
    ui.painter()
        .rect_filled(pill, CornerRadius::same(15), fade(theme::brand(), 0.08));
    icons::paint(
        ui,
        Icon::Calendar,
        Rect::from_center_size(
            Pos2::new(pill.left() + 17.0, pill.center().y),
            Vec2::splat(14.0),
        ),
        theme::brand(),
    );
    truncate_raw(
        ui,
        Pos2::new(pill.left() + 30.0, pill.center().y - 8.0),
        &range,
        12.0,
        theme::text_muted(),
        (pill.width() - 38.0).max(20.0),
    );
}

fn overview_metrics(data: &GroupEditData) -> Vec<MetricCard> {
    let mut cards = Vec::new();
    let member_count = data.stats.member_count as f64;
    let previous_members = member_count - data.stats.growth_7d as f64;
    cards.push(MetricCard {
        icon: Icon::Users,
        title: crate::i18n::tr_owned(if data.kind.is_channel() {
            "FollowersChartTitle"
        } else {
            "MembersOverviewTitle"
        }),
        value: stat_number(data.stats.member_count as u64),
        delta: Some(count_delta(data.stats.growth_7d as f64)),
        previous: Some(format_metric_number(previous_members, false)),
    });

    if data.kind.is_channel() {
        let mut has_view_trend = false;
        for trend in &data.stats_trends {
            if cards.iter().any(|card| card.title == trend.title) {
                continue;
            }
            if trend.title == crate::i18n::tr_owned("own.common.avg_message_views") {
                has_view_trend = true;
            }
            cards.push(metric_from_trend(trend));
        }
        if !has_view_trend && data.stats.view_count > 0 {
            cards.push(MetricCard {
                icon: Icon::Eye,
                title: crate::i18n::tr_owned("ViewsPerPost"),
                value: stat_number(data.stats.view_count),
                delta: None,
                previous: None,
            });
        }
        return cards;
    }

    let mut has_message = false;
    let mut has_view = false;
    for trend in &data.stats_trends {
        let sender_title = crate::i18n::tr_owned("own.common.senders");
        if trend.title == sender_title {
            if !has_message {
                cards.push(MetricCard {
                    icon: Icon::MessageSquare,
                    title: crate::i18n::tr_owned("MessagesOverview"),
                    value: stat_number(data.stats.message_count),
                    delta: None,
                    previous: None,
                });
                has_message = true;
            }
            cards.push(MetricCard {
                icon: Icon::UserRound,
                title: crate::i18n::tr_owned("PostingMembers"),
                value: format_metric_number(trend.value, trend.percent),
                delta: metric_delta(trend),
                previous: trend_previous(trend),
            });
            continue;
        }
        if trend.title == crate::i18n::tr_owned("MessagesOverview") {
            has_message = true;
        }
        if trend.title == crate::i18n::tr_owned("ViewingMembers") {
            has_view = true;
        }
        if cards.iter().any(|card| card.title == trend.title) {
            continue;
        }
        cards.push(metric_from_trend(trend));
    }
    if !has_message {
        cards.push(MetricCard {
            icon: Icon::MessageSquare,
            title: crate::i18n::tr_owned("MessagesOverview"),
            value: stat_number(data.stats.message_count),
            delta: None,
            previous: None,
        });
    }
    if !has_view {
        cards.push(MetricCard {
            icon: Icon::Eye,
            title: crate::i18n::tr_owned("ViewingMembers"),
            value: stat_number(data.stats.view_count),
            delta: None,
            previous: None,
        });
    }
    if cards.len() == 3 {
        cards.push(MetricCard {
            icon: Icon::ArrowUp,
            title: crate::i18n::tr_owned("own.profile.day_growth"),
            value: format_metric_number(data.stats.growth_7d as f64, false),
            delta: Some(count_delta(data.stats.growth_7d as f64)),
            previous: None,
        });
    }
    cards
}

fn metric_from_trend(trend: &GroupStatTrend) -> MetricCard {
    let icon = if trend.percent {
        Icon::Bell
    } else if trend.title.contains("View") || trend.title.contains("浏览") {
        Icon::Eye
    } else if trend.title.contains("Share") || trend.title.contains("分享") {
        Icon::Share2
    } else if trend.title.contains("Reaction") || trend.title.contains("回应") {
        Icon::Smile
    } else {
        Icon::BarChart2
    };
    MetricCard {
        icon,
        title: trend.title.clone(),
        value: format_metric_number(trend.value, trend.percent),
        delta: metric_delta(trend),
        previous: trend_previous(trend),
    }
}

fn trend_previous(trend: &GroupStatTrend) -> Option<String> {
    if trend.previous.abs() > 0.0001 {
        Some(format_metric_number(trend.previous, trend.percent))
    } else {
        None
    }
}

fn metric_delta(trend: &GroupStatTrend) -> Option<MetricDelta> {
    let delta = trend.value - trend.previous;
    if delta.abs() < 0.05 && trend.previous.abs() < 0.05 {
        return None;
    }
    if trend.percent {
        return Some(MetricDelta {
            text: format!("{:+.1}%", delta),
            tone: trend_tone(delta),
        });
    }
    if trend.previous.abs() > 0.0001 {
        Some(MetricDelta {
            text: format!("{:+.1}%", delta / trend.previous * 100.0),
            tone: trend_tone(delta),
        })
    } else {
        Some(count_delta(delta))
    }
}

fn count_delta(delta: f64) -> MetricDelta {
    let rounded = delta.round() as i64;
    let text = if rounded > 0 {
        format!("+{}", stat_number(rounded as u64))
    } else if rounded < 0 {
        format!("-{}", stat_number(rounded.unsigned_abs()))
    } else {
        "0".to_owned()
    };
    MetricDelta {
        text,
        tone: trend_tone(delta),
    }
}

fn trend_tone(delta: f64) -> TrendTone {
    if delta > 0.05 {
        TrendTone::Positive
    } else if delta < -0.05 {
        TrendTone::Negative
    } else {
        TrendTone::Neutral
    }
}

fn format_metric_number(value: f64, percent: bool) -> String {
    if percent {
        format!("{:.1}%", value.max(0.0))
    } else if value.is_finite() {
        stat_number(value.max(0.0).round() as u64)
    } else {
        "0".to_owned()
    }
}

fn draw_metric_grid(ui: &mut Ui, metrics: &[MetricCard]) {
    if metrics.is_empty() {
        return;
    }
    let width = ui.available_width();
    let cols = if width >= 760.0 {
        metrics.len().min(4)
    } else if width >= 300.0 {
        2
    } else {
        1
    };
    let card_w = ((width - GRID_GAP * (cols - 1) as f32) / cols as f32).max(120.0);
    let rows = metrics.len().div_ceil(cols);
    let total_h = OVERVIEW_H * rows as f32 + GRID_GAP * rows.saturating_sub(1) as f32;
    let (outer, _) = ui.allocate_exact_size(Vec2::new(width, total_h), Sense::hover());
    for (index, metric) in metrics.iter().enumerate() {
        let col = index % cols;
        let row = index / cols;
        let rect = Rect::from_min_size(
            Pos2::new(
                outer.left() + col as f32 * (card_w + GRID_GAP),
                outer.top() + row as f32 * (OVERVIEW_H + GRID_GAP),
            ),
            Vec2::new(card_w, OVERVIEW_H),
        );
        draw_metric_card(ui, rect, metric, index);
    }
}

fn draw_metric_card(ui: &Ui, rect: Rect, metric: &MetricCard, index: usize) {
    let radius = CornerRadius::same(14);
    ui.painter().rect_filled(rect, radius, card_fill());
    ui.painter().rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );

    let accent = theme::chart_color(None, index);
    let icon_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 14.0, rect.top() + 14.0),
        Vec2::splat(32.0),
    );
    ui.painter()
        .rect_filled(icon_rect, CornerRadius::same(10), fade(accent, 0.11));
    icons::paint(
        ui,
        metric.icon,
        Rect::from_center_size(icon_rect.center(), Vec2::splat(17.0)),
        accent,
    );
    let title_x = icon_rect.right() + 9.0;
    truncate_raw(
        ui,
        Pos2::new(title_x, rect.top() + 21.0),
        &metric.title,
        12.0,
        theme::text_muted(),
        (rect.right() - 14.0 - title_x).max(36.0),
    );
    let value_size = if rect.width() < 174.0 { 21.0 } else { 24.0 };
    truncate_raw(
        ui,
        Pos2::new(rect.left() + 14.0, rect.top() + 48.0),
        &metric.value,
        value_size,
        theme::text_primary(),
        (rect.width() - 28.0).max(48.0),
    );

    let bottom_y = rect.bottom() - 26.0;
    if let Some(delta) = &metric.delta {
        let tone = trend_color(delta.tone);
        let icon = match delta.tone {
            TrendTone::Positive => Icon::ArrowUp,
            TrendTone::Negative => Icon::ArrowDown,
            TrendTone::Neutral => Icon::ArrowUp,
        };
        let text_w = raw_text_width(ui, &delta.text, 11.5);
        let chip_w = (text_w + 29.0).min((rect.width() - 28.0).max(44.0));
        let chip = Rect::from_min_size(
            Pos2::new(rect.left() + 14.0, bottom_y),
            Vec2::new(chip_w, 20.0),
        );
        ui.painter()
            .rect_filled(chip, CornerRadius::same(11), fade(tone, 0.11));
        icons::paint(
            ui,
            icon,
            Rect::from_center_size(
                Pos2::new(chip.left() + 11.0, chip.center().y),
                Vec2::splat(11.0),
            ),
            tone,
        );
        truncate_raw(
            ui,
            Pos2::new(chip.left() + 21.0, chip.center().y - 7.0),
            &delta.text,
            11.5,
            tone,
            (chip.width() - 26.0).max(16.0),
        );
    }
    if let Some(previous) = &metric.previous {
        let text = format!("← {previous}");
        let w = raw_text_width(ui, &text, 10.5);
        let left = (rect.right() - 14.0 - w).max(rect.left() + 14.0);
        truncate_raw(
            ui,
            Pos2::new(left, bottom_y + 3.0),
            &text,
            10.5,
            theme::text_faint(),
            (rect.right() - 14.0 - left).max(24.0),
        );
    }
}

fn trend_color(tone: TrendTone) -> Color32 {
    match tone {
        TrendTone::Positive => theme::success(),
        TrendTone::Negative => theme::error(),
        TrendTone::Neutral => theme::text_faint(),
    }
}

fn draw_chart_grid(ui: &mut Ui, charts: &[GroupStatChart], seed: u64, state: &mut GroupEditState) {
    let width = ui.available_width();
    let preferred_cols = if width >= 860.0 { 2 } else { 1 };
    let mut row_start = 0usize;
    while row_start < charts.len() {
        let remaining = charts.len() - row_start;
        let cols = if preferred_cols == 2 && remaining == 1 {
            1
        } else {
            preferred_cols
        };
        let card_w = ((width - GRID_GAP * (cols - 1) as f32) / cols as f32).max(240.0);
        let row_end = (row_start + cols).min(charts.len());
        let row = &charts[row_start..row_end];
        let row_h = row
            .iter()
            .map(|chart| chart_card_height(ui, chart, card_w))
            .fold(0.0_f32, f32::max);
        let (outer, _) = ui.allocate_exact_size(Vec2::new(width, row_h), Sense::hover());
        for (slot, chart) in row.iter().enumerate() {
            let index = row_start + slot;
            let chart_id = if chart.key.trim().is_empty() {
                format!("chart-{index}")
            } else {
                chart.key.clone()
            };
            let rect = Rect::from_min_size(
                Pos2::new(
                    outer.left() + slot as f32 * (card_w + GRID_GAP),
                    outer.top(),
                ),
                Vec2::new(card_w, row_h),
            );
            draw_chart_card_at(ui, rect, chart, &chart_id, seed, state);
        }
        if row_end < charts.len() {
            ui.add_space(GRID_GAP);
        }
        row_start = row_end;
    }
}

fn chart_card_height(ui: &Ui, chart: &GroupStatChart, width: f32) -> f32 {
    let inner_w = (width - CHART_CARD_PAD_X * 2.0).max(80.0);
    let rows = if chart.series.len() > 1 {
        chart_legend_rows(ui, chart, inner_w)
    } else {
        0
    };
    let legend_h = if rows == 0 {
        0.0
    } else {
        8.0 + rows as f32 * 28.0 + rows.saturating_sub(1) as f32 * 6.0
    };
    CHART_CARD_PAD_Y * 2.0 + 26.0 + legend_h + 8.0 + CHART_PLOT_HEIGHT
}

fn chart_legend_rows(ui: &Ui, chart: &GroupStatChart, inner_w: f32) -> usize {
    let mut rows = 1usize;
    let mut used = 0.0_f32;
    for series in &chart.series {
        let label = crate::i18n::tr_owned(&series.name);
        let chip_w =
            (raw_text_width(ui, &label, 12.0) + 38.0).clamp(76.0, (inner_w - 8.0 * 2.0).max(76.0));
        if used > 0.0 && used + 8.0 + chip_w > inner_w {
            rows += 1;
            used = 0.0;
        }
        used += if used > 0.0 { 8.0 + chip_w } else { chip_w };
    }
    rows
}

fn draw_chart_card_at(
    ui: &Ui,
    rect: Rect,
    chart: &GroupStatChart,
    chart_id: &str,
    seed: u64,
    state: &mut GroupEditState,
) {
    let radius = CornerRadius::same(14);
    ui.painter().rect_filled(rect, radius, card_fill());
    ui.painter().rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let inner = Rect::from_min_max(
        Pos2::new(
            rect.left() + CHART_CARD_PAD_X,
            rect.top() + CHART_CARD_PAD_Y,
        ),
        Pos2::new(
            rect.right() - CHART_CARD_PAD_X,
            rect.bottom() - CHART_CARD_PAD_Y,
        ),
    );
    let header = Rect::from_min_size(inner.min, Vec2::new(inner.width(), 26.0));
    truncate_raw(
        ui,
        Pos2::new(header.left(), header.top() + 3.0),
        &chart.title,
        15.0,
        theme::text_primary(),
        header.width(),
    );

    let mut plot_top = header.bottom() + 8.0;
    let mut visible: Vec<bool> = chart
        .series
        .iter()
        .enumerate()
        .map(|(index, series)| {
            !series.points.is_empty()
                && !state
                    .stats_hidden_series
                    .iter()
                    .any(|key| key == &chart_series_key(chart_id, index))
        })
        .collect();
    if chart.series.len() > 1 {
        let rows = chart_legend_rows(ui, chart, inner.width());
        let legend_h = rows as f32 * 28.0 + rows.saturating_sub(1) as f32 * 6.0;
        let legend_rect = Rect::from_min_size(
            Pos2::new(inner.left(), plot_top),
            Vec2::new(inner.width(), legend_h),
        );
        draw_chart_legend_at(
            ui,
            legend_rect,
            chart,
            chart_id,
            &mut visible,
            &mut state.stats_hidden_series,
        );
        plot_top += legend_h + 8.0;
    }
    let plot_rect = Rect::from_min_size(
        Pos2::new(inner.left(), plot_top),
        Vec2::new(inner.width(), CHART_PLOT_HEIGHT),
    );
    if chart.loading {
        ui.painter().rect_filled(
            plot_rect.shrink(4.0),
            CornerRadius::same(10),
            theme::divider(),
        );
        return;
    }
    if let Some(error) = &chart.error {
        draw_chart_message_at(ui, plot_rect, Icon::AlertTriangle, error, theme::error());
        return;
    }
    if chart.series.is_empty() {
        draw_chart_message_at(
            ui,
            plot_rect,
            Icon::BarChart2,
            &crate::i18n::tr_owned("own.common.no_data"),
            theme::text_faint(),
        );
        return;
    }
    let response = ui.interact(
        plot_rect,
        ui.make_persistent_id((
            "stats_chart_plot",
            chart_id,
            plot_rect.left().round() as i32,
            plot_rect.top().round() as i32,
        )),
        Sense::click_and_drag(),
    );
    let progress = chart_reveal(ui.ctx(), seed, chart_id);
    let touch_mode = state.touch_mode || touch::touch_in_frame(ui.ctx());
    draw_chart(
        ui,
        ChartDraw {
            rect: plot_rect,
            response: &response,
            chart,
            chart_id,
            seed,
            visible: &visible,
            progress,
            touch_mode,
        },
    );
}

fn draw_chart_message_at(ui: &Ui, rect: Rect, icon: Icon, text: &str, color: Color32) {
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(
            Pos2::new(rect.center().x, rect.center().y - 18.0),
            Vec2::splat(24.0),
        ),
        color,
    );
    let width = text_width(ui, text, 13.0).min((rect.width() - 32.0).max(40.0));
    truncate_text(
        ui,
        Pos2::new(rect.center().x - width * 0.5, rect.center().y + 12.0),
        text,
        13.0,
        color,
        width,
    );
}

fn chart_series_key(chart_id: &str, series_index: usize) -> String {
    format!("{chart_id}:{series_index}")
}

fn draw_chart_legend_at(
    ui: &Ui,
    rect: Rect,
    chart: &GroupStatChart,
    chart_id: &str,
    visible: &mut [bool],
    hidden_series: &mut Vec<String>,
) {
    let max_chip = (rect.width() - 16.0).max(76.0);
    let mut x = rect.left();
    let mut y = rect.top();
    for (index, series) in chart.series.iter().enumerate() {
        let label = crate::i18n::tr_owned(&series.name);
        let label_w = raw_text_width(ui, &label, 12.0);
        let chip_w = (label_w + 38.0).clamp(76.0, max_chip);
        if x > rect.left() && x + chip_w > rect.right() + 0.5 {
            x = rect.left();
            y += 34.0;
        }
        if y + 28.0 > rect.bottom() + 1.0 {
            break;
        }
        let chip = Rect::from_min_size(Pos2::new(x, y), Vec2::new(chip_w, 28.0));
        let clickable = !series.points.is_empty();
        let response = ui.interact(
            chip,
            ui.make_persistent_id(("stats_legend", chart_id, index)),
            if clickable {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let enabled = visible.get(index).copied().unwrap_or(false);
        let hover = ui.ctx().animate_bool_with_time(
            response.id.with("hover"),
            response.hovered() && clickable,
            if reduced_motion(ui.ctx()) { 0.0 } else { 0.12 },
        );
        let color = theme::chart_color(series.color_key.as_deref(), index);
        let fill = if enabled {
            theme::blend(card_fill(), fade(color, 0.14), hover * 0.55)
        } else {
            fade(theme::text_faint(), hover * 0.06)
        };
        if hover > 0.005 || !enabled {
            ui.painter().rect_filled(chip, CornerRadius::same(9), fill);
        }
        let dot = Pos2::new(chip.left() + 14.0, chip.center().y);
        if enabled {
            ui.painter().circle_filled(dot, 4.0, color);
        } else {
            ui.painter()
                .circle_stroke(dot, 3.4, Stroke::new(1.5, fade(color, 0.55)));
        }
        truncate_raw(
            ui,
            Pos2::new(chip.left() + 25.0, chip.center().y - 8.0),
            &label,
            12.0,
            if enabled {
                theme::text_primary()
            } else {
                theme::text_faint()
            },
            (chip.width() - 34.0).max(16.0),
        );
        if response.clicked() && clickable {
            let visible_count = visible.iter().filter(|value| **value).count();
            let key = chart_series_key(chart_id, index);
            if enabled {
                if visible_count > 1 {
                    visible[index] = false;
                    if !hidden_series.iter().any(|existing| existing == &key) {
                        hidden_series.push(key);
                    }
                }
            } else {
                visible[index] = true;
                hidden_series.retain(|existing| existing != &key);
            }
        }
        if clickable && response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        x += chip_w + 8.0;
    }
}

fn chart_reveal(ctx: &egui::Context, seed: u64, chart_id: &str) -> f32 {
    if reduced_motion(ctx) {
        return 1.0;
    }
    let id = egui::Id::unique(("stats_chart_reveal", seed, chart_id));
    let started = id.with("started");
    if !ctx.data(|data| data.get_temp::<bool>(started).unwrap_or(false)) {
        ctx.data_mut(|data| data.insert_temp(started, true));
        let _ = ctx.animate_value_with_time(id, 0.0, 0.0);
    }
    let progress = ctx.animate_value_with_time(id, 1.0, CHART_ANIM_SECS);
    ease_out_cubic(progress.clamp(0.0, 1.0))
}

fn draw_chart(ui: &Ui, draw: ChartDraw<'_>) {
    let ChartDraw {
        rect,
        response,
        chart,
        chart_id,
        seed,
        visible,
        progress,
        touch_mode,
    } = draw;
    let visible_series: Vec<(usize, &GroupStatSeries, Color32)> = chart
        .series
        .iter()
        .enumerate()
        .filter(|(index, series)| {
            visible.get(*index).copied().unwrap_or(false) && !series.points.is_empty()
        })
        .map(|(index, series)| {
            (
                index,
                series,
                theme::chart_color(series.color_key.as_deref(), index),
            )
        })
        .collect();
    if visible_series.is_empty() {
        draw_chart_message_at(
            ui,
            rect,
            Icon::BarChart2,
            "own.common.no_data",
            theme::text_faint(),
        );
        return;
    }

    let mut xs: Vec<f64> = visible_series
        .iter()
        .flat_map(|(_, series, _)| series.points.iter().map(|(x, _)| *x))
        .filter(|x| x.is_finite())
        .collect();
    xs.sort_by(|a, b| a.total_cmp(b));
    xs.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
    if xs.is_empty() {
        return;
    }
    let min_x = xs[0];
    let max_x = xs.last().copied().unwrap_or(min_x);
    let slot_layout = chart.kind.uses_slots();
    let dual = chart.kind.is_dual();
    let percentage = chart.kind == StatSeriesKind::StackedArea;
    let (raw_min, raw_max) = chart_value_bounds(&visible_series, &xs, chart.kind);
    let (y_min, y_max, y_step) = if percentage {
        (0.0, 100.0, 25.0)
    } else if dual {
        (0.0, 100.0, 25.0)
    } else {
        nice_axis_bounds(
            raw_min,
            raw_max,
            matches!(chart.kind, StatSeriesKind::Bar | StatSeriesKind::StackedBar),
        )
    };
    let tick_count = ((y_max - y_min) / y_step.max(1e-9)).round().max(1.0) as usize;
    let tick_labels: Vec<String> = (0..=tick_count)
        .map(|tick| {
            let value = y_min + y_step * tick as f64;
            format_y_tick(value, percentage || dual)
        })
        .collect();
    let gutter = tick_labels
        .iter()
        .map(|label| raw_text_width(ui, label, 10.5))
        .fold(0.0_f32, f32::max)
        .clamp(28.0, 54.0)
        + 10.0;
    let plot = Rect::from_min_max(
        Pos2::new(rect.left() + gutter, rect.top() + 8.0),
        Pos2::new(rect.right() - 6.0, rect.bottom() - 26.0),
    );
    if plot.width() < 32.0 || plot.height() < 32.0 {
        return;
    }
    let data_left = if slot_layout {
        plot.left()
    } else {
        plot.left() + 4.0
    };
    let data_right = if slot_layout {
        plot.right()
    } else {
        plot.right() - 4.0
    };
    let slot_width = data_right - data_left;
    let x_position = |x: f64| -> f32 {
        if xs.len() <= 1 {
            return data_left + slot_width * 0.5;
        }
        if slot_layout {
            let index = nearest_x_index(&xs, x);
            data_left + slot_width * (index as f32 + 0.5) / xs.len() as f32
        } else {
            let t = if max_x > min_x {
                ((x - min_x) / (max_x - min_x)).clamp(0.0, 1.0) as f32
            } else {
                0.5
            };
            data_left + slot_width * t
        }
    };

    for (index, label) in tick_labels.iter().enumerate() {
        let value = y_min + y_step * index as f64;
        let t = ((value - y_min) / (y_max - y_min).max(1e-9)).clamp(0.0, 1.0);
        let y = plot.bottom() - plot.height() * t as f32;
        let line_color = if index == 0 {
            theme::divider()
        } else {
            fade(theme::divider(), 0.72)
        };
        ui.painter().line_segment(
            [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
            Stroke::new(1.0, line_color),
        );
        let label_w = raw_text_width(ui, label, 10.5);
        widgets::text(
            ui,
            Pos2::new(plot.left() - 8.0 - label_w, y - 7.5),
            label,
            10.5,
            theme::text_faint(),
        );
    }

    let viewport = ChartViewport {
        plot,
        y_min,
        y_max,
        progress,
        kind: chart.kind,
    };
    match chart.kind {
        StatSeriesKind::StackedArea => {
            draw_stacked_area(ui, viewport, &visible_series, &xs, &x_position)
        }
        StatSeriesKind::StackedBar => {
            draw_stacked_bars(ui, viewport, &visible_series, &xs, &x_position)
        }
        StatSeriesKind::Bar => draw_bars(ui, viewport, &visible_series, &xs, &x_position),
        StatSeriesKind::Step | StatSeriesKind::DualStep => {
            draw_lines(ui, viewport, &visible_series, &x_position, true)
        }
        StatSeriesKind::Line | StatSeriesKind::DualLine => {
            draw_lines(ui, viewport, &visible_series, &x_position, false)
        }
    }

    draw_x_labels(ui, rect, plot, chart, &xs, slot_layout, &x_position);

    let selection_id = egui::Id::unique(("stats_selected_x", seed, chart_id));
    let pointer = if touch_mode {
        response
            .is_pointer_button_down_on()
            .then(|| response.interact_pointer_pos())
            .flatten()
    } else {
        response.hover_pos()
    };
    let mut selected_x = pointer_x(
        pointer,
        plot,
        &xs,
        slot_layout,
        min_x,
        max_x,
        data_left,
        data_right,
    );
    if response.clicked() || response.dragged() {
        let active = response
            .interact_pointer_pos()
            .or_else(|| response.hover_pos());
        if let Some(x) = pointer_x(
            active,
            plot,
            &xs,
            slot_layout,
            min_x,
            max_x,
            data_left,
            data_right,
        ) {
            let now = ui.input(|input| input.time);
            ui.ctx()
                .data_mut(|data| data.insert_temp(selection_id, (x, now)));
            selected_x = Some(x);
        }
    }
    if selected_x.is_none() {
        let now = ui.input(|input| input.time);
        let linger = if touch_mode { 8.0 } else { 3.0 };
        selected_x = ui
            .ctx()
            .data(|data| data.get_temp::<(f64, f64)>(selection_id))
            .filter(|(_, at)| now - *at <= linger)
            .map(|(x, _)| x);
    }
    if !touch_mode && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
    if let Some(selected_x) = selected_x {
        draw_chart_selection(
            ui,
            viewport,
            &visible_series,
            &xs,
            selected_x,
            chart.axis,
            chart.x_labels.as_slice(),
            &x_position,
        );
    }
}

fn chart_value_bounds(
    visible_series: &[(usize, &GroupStatSeries, Color32)],
    xs: &[f64],
    kind: StatSeriesKind,
) -> (f64, f64) {
    let mut min_value = f64::INFINITY;
    let mut max_value = f64::NEG_INFINITY;
    if kind == StatSeriesKind::StackedBar {
        for (index, x) in xs.iter().enumerate() {
            let tolerance = xs_tolerance_at(xs, index);
            let mut positive = 0.0_f64;
            let mut negative = 0.0_f64;
            for (_, series, _) in visible_series {
                if let Some(value) = series_value_at(series, *x, tolerance) {
                    if value >= 0.0 {
                        positive += value;
                    } else {
                        negative += value;
                    }
                }
            }
            min_value = min_value.min(negative);
            max_value = max_value.max(positive);
        }
    } else {
        for (_, series, _) in visible_series {
            for (x, y) in &series.points {
                if x.is_finite() && y.is_finite() {
                    min_value = min_value.min(*y);
                    max_value = max_value.max(*y);
                }
            }
        }
    }
    if !min_value.is_finite() || !max_value.is_finite() {
        return (0.0, 1.0);
    }
    if !kind.is_dual()
        && !kind.is_stacked()
        && !matches!(kind, StatSeriesKind::Bar)
        && min_value > 0.0
        && max_value > min_value
    {
        let pad = (max_value - min_value) * 0.12;
        min_value = (min_value - pad).max(0.0);
    }
    (min_value, max_value)
}

fn nice_axis_bounds(raw_min: f64, raw_max: f64, anchor_zero: bool) -> (f64, f64, f64) {
    let mut low = if raw_min.is_finite() { raw_min } else { 0.0 };
    let mut high = if raw_max.is_finite() { raw_max } else { 1.0 };
    if anchor_zero {
        low = low.min(0.0);
        high = high.max(0.0);
    }
    if (high - low).abs() < 1e-9 {
        let pad = high.abs().max(1.0) * 0.12;
        low = (low - pad).max(if anchor_zero { 0.0 } else { f64::NEG_INFINITY });
        high += pad;
    }
    let raw_step = (high - low) / 4.0;
    let magnitude = 10.0_f64.powf(raw_step.abs().log10().floor());
    let normalized = raw_step / magnitude;
    let factor = if normalized <= 1.0 {
        1.0
    } else if normalized <= 2.0 {
        2.0
    } else if normalized <= 5.0 {
        5.0
    } else {
        10.0
    };
    let step = factor * magnitude;
    let mut nice_low = (low / step).floor() * step;
    let mut nice_high = (high / step).ceil() * step;
    if anchor_zero && low >= 0.0 {
        nice_low = 0.0;
    }
    if nice_high <= nice_low {
        nice_high = nice_low + step;
    }
    (nice_low, nice_high, step)
}

fn format_y_tick(value: f64, percent: bool) -> String {
    if percent {
        format!("{:.0}%", value)
    } else {
        compact_count(value)
    }
}

fn draw_lines(
    ui: &Ui,
    viewport: ChartViewport,
    visible_series: &[(usize, &GroupStatSeries, Color32)],
    x_position: &impl Fn(f64) -> f32,
    step: bool,
) {
    let plot = viewport.plot;
    let painter = ui.painter().with_clip_rect(plot.expand(4.0));
    let max_points = ((plot.width() / 2.2).floor() as usize).max(40);
    for (_, series, color) in visible_series {
        let max_y = if viewport.kind.is_dual() {
            series
                .points
                .iter()
                .map(|(_, y)| *y)
                .filter(|y| y.is_finite())
                .fold(0.0_f64, f64::max)
                .max(1e-9)
        } else {
            1.0
        };
        let mut points: Vec<(f64, f64)> = series
            .points
            .iter()
            .copied()
            .filter(|(x, y)| x.is_finite() && y.is_finite())
            .collect();
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        let points = simplify_series_points(&points, max_points);
        if points.is_empty() {
            continue;
        }
        let screen: Vec<Pos2> = points
            .iter()
            .map(|(x, y)| {
                let plotted = if viewport.kind.is_dual() {
                    y / max_y * 100.0
                } else {
                    *y
                };
                let final_y = chart_y(viewport, plotted);
                let animated_y = plot.bottom() - (plot.bottom() - final_y) * viewport.progress;
                Pos2::new(x_position(*x), animated_y)
            })
            .collect();
        if screen.len() == 1 {
            painter.circle_filled(screen[0], 4.0, *color);
            continue;
        }
        let path: Vec<Pos2> = if step {
            let mut out = Vec::with_capacity(screen.len() * 2);
            out.push(screen[0]);
            for pair in screen.windows(2) {
                out.push(Pos2::new(pair[1].x, pair[0].y));
                out.push(pair[1]);
            }
            out
        } else {
            screen.clone()
        };
        painter.add(egui::Shape::line(path, Stroke::new(2.0, *color)));
        if let Some(last) = screen.last() {
            painter.circle_filled(*last, 3.2, card_fill());
            painter.circle_stroke(*last, 3.0, Stroke::new(1.8, *color));
        }
    }
}

fn simplify_series_points(points: &[(f64, f64)], max_points: usize) -> Vec<(f64, f64)> {
    if points.len() <= max_points || max_points < 4 {
        return points.to_vec();
    }
    let buckets = (max_points / 2).max(2);
    let mut out = Vec::with_capacity(max_points + 2);
    for bucket in 0..buckets {
        let start = bucket * points.len() / buckets;
        let end = ((bucket + 1) * points.len() / buckets).max(start + 1);
        let slice = &points[start..end.min(points.len())];
        let mut min_index = 0usize;
        let mut max_index = 0usize;
        for (index, (_, value)) in slice.iter().enumerate() {
            if *value < slice[min_index].1 {
                min_index = index;
            }
            if *value > slice[max_index].1 {
                max_index = index;
            }
        }
        let first = min_index.min(max_index);
        let second = min_index.max(max_index);
        out.push(slice[first]);
        if second != first {
            out.push(slice[second]);
        }
    }
    if let Some(first) = points.first() {
        if out.first() != Some(first) {
            out.insert(0, *first);
        }
    }
    if let Some(last) = points.last() {
        if out.last() != Some(last) {
            out.push(*last);
        }
    }
    out
}

fn chart_y(viewport: ChartViewport, value: f64) -> f32 {
    let t = ((value - viewport.y_min) / (viewport.y_max - viewport.y_min).max(1e-9)).clamp(0.0, 1.0)
        as f32;
    viewport.plot.bottom() - viewport.plot.height() * t
}

fn animated_chart_y(viewport: ChartViewport, value: f64, base_y: f32) -> f32 {
    let target = chart_y(viewport, value);
    base_y + (target - base_y) * viewport.progress
}

fn draw_stacked_area(
    ui: &Ui,
    viewport: ChartViewport,
    visible_series: &[(usize, &GroupStatSeries, Color32)],
    xs: &[f64],
    x_position: &impl Fn(f64) -> f32,
) {
    if visible_series.is_empty() || xs.is_empty() {
        return;
    }
    let shares: Vec<Vec<f64>> = xs
        .iter()
        .enumerate()
        .map(|(index, x)| {
            let tolerance = xs_tolerance_at(xs, index);
            let values: Vec<f64> = visible_series
                .iter()
                .map(|(_, series, _)| {
                    series_value_at(series, *x, tolerance)
                        .unwrap_or(0.0)
                        .max(0.0)
                })
                .collect();
            let total: f64 = values.iter().sum();
            if total > 0.0 {
                values.into_iter().map(|value| value / total).collect()
            } else {
                vec![0.0; values.len()]
            }
        })
        .collect();
    let painter = ui.painter().with_clip_rect(viewport.plot.expand(2.0));
    let base_y = viewport.plot.bottom();
    for (series_index, (_, _, color)) in visible_series.iter().enumerate() {
        let mut top = Vec::with_capacity(xs.len());
        let mut bottom = Vec::with_capacity(xs.len());
        for (point_index, x) in xs.iter().enumerate() {
            let lower: f64 = shares
                .get(point_index)
                .map(|row| row.iter().take(series_index).sum())
                .unwrap_or(0.0);
            let share = shares
                .get(point_index)
                .and_then(|row| row.get(series_index))
                .copied()
                .unwrap_or(0.0);
            let next = lower + share;
            let x_pos = x_position(*x);
            bottom.push(Pos2::new(
                x_pos,
                animated_chart_y(viewport, lower * 100.0, base_y),
            ));
            top.push(Pos2::new(
                x_pos,
                animated_chart_y(viewport, next * 100.0, base_y),
            ));
        }
        let mut polygon = top.clone();
        polygon.extend(bottom.into_iter().rev());
        painter.add(egui::Shape::Path(egui::epaint::PathShape {
            points: polygon,
            closed: true,
            fill: theme::blend(
                card_fill(),
                *color,
                if theme::is_dark() { 0.76 } else { 0.80 },
            ),
            stroke: Stroke::NONE.into(),
        }));
        painter.add(egui::Shape::line(top, Stroke::new(1.2, *color)));
    }
}

fn draw_stacked_bars(
    ui: &Ui,
    viewport: ChartViewport,
    visible_series: &[(usize, &GroupStatSeries, Color32)],
    xs: &[f64],
    x_position: &impl Fn(f64) -> f32,
) {
    if xs.is_empty() {
        return;
    }
    let plot = viewport.plot;
    let slot_w = plot.width() / xs.len() as f32;
    let bar_w = (slot_w * 0.58).clamp(2.0, 24.0);
    let base_y = chart_y(viewport, 0.0);
    let painter = ui.painter().with_clip_rect(plot.expand(2.0));
    for (index, x) in xs.iter().enumerate() {
        let tolerance = xs_tolerance_at(xs, index);
        let values: Vec<Option<f64>> = visible_series
            .iter()
            .map(|(_, series, _)| series_value_at(series, *x, tolerance))
            .collect();
        let last_positive = values
            .iter()
            .rposition(|value| value.is_some_and(|value| value > 0.0));
        let last_negative = values
            .iter()
            .rposition(|value| value.is_some_and(|value| value < 0.0));
        let first_positive = values
            .iter()
            .position(|value| value.is_some_and(|value| value > 0.0));
        let first_negative = values
            .iter()
            .position(|value| value.is_some_and(|value| value < 0.0));
        let center = x_position(*x);
        let mut positive = 0.0_f64;
        let mut negative = 0.0_f64;
        for (series_index, value) in values.into_iter().enumerate() {
            let Some(value) = value else {
                continue;
            };
            if value == 0.0 {
                continue;
            }
            let color = visible_series[series_index].2;
            let (from, to) = if value > 0.0 {
                let from = positive;
                positive += value;
                (from, positive)
            } else {
                let from = negative;
                negative += value;
                (negative, from)
            };
            let y0 = animated_chart_y(viewport, from, base_y);
            let y1 = animated_chart_y(viewport, to, base_y);
            let top = y0.min(y1);
            let bottom = y0.max(y1);
            if bottom - top <= 0.01 {
                continue;
            }
            let top_radius = if value > 0.0 && Some(series_index) == last_positive {
                4
            } else if value < 0.0 && Some(series_index) == first_negative {
                2
            } else {
                0
            };
            let bottom_radius = if value < 0.0 && Some(series_index) == last_negative {
                4
            } else if value > 0.0 && Some(series_index) == first_positive {
                2
            } else {
                0
            };
            painter.rect_filled(
                Rect::from_min_max(
                    Pos2::new(center - bar_w * 0.5, top),
                    Pos2::new(center + bar_w * 0.5, bottom),
                ),
                CornerRadius {
                    nw: top_radius,
                    ne: top_radius,
                    sw: bottom_radius,
                    se: bottom_radius,
                },
                color,
            );
        }
    }
}

fn draw_bars(
    ui: &Ui,
    viewport: ChartViewport,
    visible_series: &[(usize, &GroupStatSeries, Color32)],
    xs: &[f64],
    x_position: &impl Fn(f64) -> f32,
) {
    if xs.is_empty() {
        return;
    }
    let plot = viewport.plot;
    let slot_w = plot.width() / xs.len() as f32;
    let base_y = chart_y(viewport, 0.0);
    let painter = ui.painter().with_clip_rect(plot.expand(2.0));
    for (index, x) in xs.iter().enumerate() {
        let tolerance = xs_tolerance_at(xs, index);
        let present: Vec<(f64, Color32)> = visible_series
            .iter()
            .filter_map(|(_, series, color)| {
                series_value_at(series, *x, tolerance).map(|value| (value, *color))
            })
            .filter(|(value, _)| value.abs() > 1e-9)
            .collect();
        if present.is_empty() {
            continue;
        }
        let count = present.len();
        let group_w = (slot_w * 0.72).clamp(8.0, 52.0);
        let gap = if count > 1 { 3.0 } else { 0.0 };
        let bar_w = ((group_w - gap * (count - 1) as f32) / count as f32).max(2.0);
        let total = bar_w * count as f32 + gap * (count - 1) as f32;
        let start = x_position(*x) - total * 0.5;
        for (slot, (value, color)) in present.into_iter().enumerate() {
            let left = start + slot as f32 * (bar_w + gap);
            let target = chart_y(viewport, value);
            let end = base_y + (target - base_y) * viewport.progress;
            let top = end.min(base_y);
            let bottom = end.max(base_y);
            if bottom - top <= 0.05 {
                continue;
            }
            let (top_r, bottom_r) = if value >= 0.0 {
                ((bar_w * 0.22).clamp(2.0, 5.0) as u8, 2)
            } else {
                (2, (bar_w * 0.22).clamp(2.0, 5.0) as u8)
            };
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(left, top), Pos2::new(left + bar_w, bottom)),
                CornerRadius {
                    nw: top_r,
                    ne: top_r,
                    sw: bottom_r,
                    se: bottom_r,
                },
                color,
            );
        }
    }
}

fn draw_x_labels(
    ui: &Ui,
    _rect: Rect,
    plot: Rect,
    chart: &GroupStatChart,
    xs: &[f64],
    slot_layout: bool,
    x_position: &impl Fn(f64) -> f32,
) {
    let label_y = plot.bottom() + 8.0;
    let Some(first_x) = xs.first().copied() else {
        return;
    };
    let Some(last_x) = xs.last().copied() else {
        return;
    };
    let max_labels = match chart.axis {
        StatAxis::Weekday => 7,
        StatAxis::Hour => ((plot.width() / 72.0).floor() as usize).clamp(3, 7),
        _ => ((plot.width() / 78.0).floor() as usize).clamp(2, 6),
    }
    .min(xs.len())
    .max(1);
    let mut indices = Vec::new();
    if slot_layout || matches!(chart.axis, StatAxis::Hour | StatAxis::Ordinal) {
        if xs.len() <= max_labels {
            indices.extend(0..xs.len());
        } else {
            for slot in 0..max_labels {
                let index = if slot + 1 == max_labels {
                    xs.len() - 1
                } else {
                    ((slot as f64 / max_labels.saturating_sub(1).max(1) as f64)
                        * (xs.len() - 1) as f64)
                        .round() as usize
                };
                if indices.last().copied() != Some(index) {
                    indices.push(index);
                }
            }
        }
    } else {
        for slot in 0..max_labels {
            let t = slot as f64 / (max_labels - 1) as f64;
            let target = first_x + (last_x - first_x) * t;
            let index = nearest_x_index(xs, target);
            if indices.last().copied() != Some(index) {
                indices.push(index);
            }
        }
    }
    if indices.len() > 1 {
        indices[0] = 0;
        if let Some(last) = indices.last_mut() {
            *last = xs.len() - 1;
        }
    }
    let mut last_right = f32::NEG_INFINITY;
    for (slot, index) in indices.iter().copied().enumerate() {
        let Some(x) = xs.get(index) else {
            continue;
        };
        let label = chart_x_label(chart, *x, index);
        let width = raw_text_width(ui, &label, 10.5).min(plot.width());
        let anchor = x_position(*x);
        let left = if slot_layout {
            anchor - width * 0.5
        } else if slot == 0 {
            anchor
        } else if slot + 1 == indices.len() {
            anchor - width
        } else {
            anchor - width * 0.5
        };
        let left = left.clamp(plot.left(), (plot.right() - width).max(plot.left()));
        if slot > 0 && slot + 1 < indices.len() && left < last_right + 10.0 {
            continue;
        }
        truncate_raw(
            ui,
            Pos2::new(left, label_y),
            &label,
            10.5,
            theme::text_faint(),
            width.max(1.0),
        );
        last_right = left + width;
    }
}

fn chart_x_label(chart: &GroupStatChart, x: f64, index: usize) -> String {
    if let Some(label) = chart
        .x_labels
        .get(index)
        .map(|label| label.trim())
        .filter(|label| !label.is_empty())
    {
        return crate::i18n::tr_owned(label);
    }
    stat_axis_label(chart.axis, x)
}

fn draw_chart_selection(
    ui: &Ui,
    viewport: ChartViewport,
    visible_series: &[(usize, &GroupStatSeries, Color32)],
    xs: &[f64],
    selected_x: f64,
    axis: StatAxis,
    x_labels: &[String],
    x_position: &impl Fn(f64) -> f32,
) {
    let plot = viewport.plot;
    let x_pos = x_position(selected_x);
    ui.painter().line_segment(
        [
            Pos2::new(x_pos, plot.top()),
            Pos2::new(x_pos, plot.bottom()),
        ],
        Stroke::new(1.0, fade(theme::text_primary(), 0.24)),
    );
    let selected_index = nearest_x_index(xs, selected_x);
    let tolerance = xs_tolerance_at(xs, selected_index);
    let selected_x = xs.get(selected_index).copied().unwrap_or(selected_x);
    let mut rows = Vec::new();
    let mut anchor_y = f32::INFINITY;
    if viewport.kind.is_stacked() {
        let total: f64 = visible_series
            .iter()
            .filter_map(|(_, series, _)| series_value_at(series, selected_x, tolerance))
            .map(|value| value.max(0.0))
            .sum();
        let mut cumulative = 0.0_f64;
        for (_, series, color) in visible_series {
            let Some(value) = series_value_at(series, selected_x, tolerance) else {
                continue;
            };
            let share = if viewport.kind == StatSeriesKind::StackedArea {
                if total > 0.0 {
                    value.max(0.0) / total
                } else {
                    0.0
                }
            } else {
                value.max(0.0)
            };
            let mid = cumulative + share * 0.5;
            cumulative += share;
            let plotted = if viewport.kind == StatSeriesKind::StackedArea {
                mid * 100.0
            } else {
                mid
            };
            let y = animated_chart_y(viewport, plotted, chart_y(viewport, 0.0));
            let point = Pos2::new(x_pos, y);
            anchor_y = anchor_y.min(y);
            ui.painter().circle_filled(point, 4.6, card_fill());
            ui.painter()
                .circle_stroke(point, 4.0, Stroke::new(2.0, *color));
            rows.push((crate::i18n::tr_owned(&series.name), value, *color));
        }
    } else {
        for (_, series, color) in visible_series {
            let Some(value) = series_value_at(series, selected_x, tolerance) else {
                continue;
            };
            let plotted = if viewport.kind.is_dual() {
                let max_y = series
                    .points
                    .iter()
                    .map(|(_, value)| *value)
                    .filter(|value| value.is_finite())
                    .fold(0.0_f64, f64::max)
                    .max(1e-9);
                value / max_y * 100.0
            } else {
                value
            };
            let y = animated_chart_y(viewport, plotted, plot.bottom());
            let point = Pos2::new(x_pos, y);
            anchor_y = anchor_y.min(y);
            ui.painter().circle_filled(point, 4.8, card_fill());
            ui.painter()
                .circle_stroke(point, 4.0, Stroke::new(2.0, *color));
            rows.push((crate::i18n::tr_owned(&series.name), value, *color));
        }
    }
    if rows.is_empty() {
        return;
    }
    let axis_label = if let Some(label) = x_labels
        .get(selected_index)
        .map(|label| label.trim())
        .filter(|label| !label.is_empty())
    {
        crate::i18n::tr_owned(label)
    } else {
        match axis {
            StatAxis::Date => full_date_label(selected_x),
            other => stat_axis_label(other, selected_x),
        }
    };
    rows.sort_by(|a, b| b.1.total_cmp(&a.1));
    rows.truncate(7);
    let anchor_y = if anchor_y.is_finite() {
        anchor_y
    } else {
        plot.center().y
    };
    draw_tooltip(ui, plot, Pos2::new(x_pos, anchor_y), &axis_label, &rows);
}

fn draw_tooltip(
    ui: &Ui,
    plot: Rect,
    anchor: Pos2,
    axis_label: &str,
    rows: &[(String, f64, Color32)],
) {
    let mut row_width = 0.0_f32;
    for (name, value, _) in rows {
        row_width = row_width.max(
            raw_text_width(ui, name, 12.0)
                + raw_text_width(ui, &compact_count(*value), 12.0)
                + 42.0,
        );
    }
    let max_w = (plot.width() - 8.0).max(132.0);
    let width = (raw_text_width(ui, axis_label, 10.5) + 22.0)
        .max(row_width)
        .clamp(140.0_f32.min(max_w), 220.0_f32.min(max_w));
    let height = 27.0 + rows.len() as f32 * 19.0 + 8.0;
    let x = if anchor.x + 12.0 + width <= plot.right() - 4.0 {
        anchor.x + 12.0
    } else {
        anchor.x - 12.0 - width
    };
    let max_x = (plot.right() - width - 4.0).max(plot.left() + 4.0);
    let x = x.clamp(plot.left() + 4.0, max_x);
    let desired_y = anchor.y - height * 0.5;
    let y = desired_y.clamp(
        plot.top() + 4.0,
        (plot.bottom() - height - 4.0).max(plot.top() + 4.0),
    );
    let tip = Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, height));
    let radius = CornerRadius::same(10);
    ui.painter().rect_filled(
        tip.translate(Vec2::new(0.0, 2.0)),
        radius,
        fade(theme::text_primary(), 0.10),
    );
    ui.painter().rect_filled(tip, radius, card_fill());
    ui.painter().rect_stroke(
        tip,
        radius,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    truncate_raw(
        ui,
        Pos2::new(tip.left() + 10.0, tip.top() + 7.0),
        axis_label,
        10.5,
        theme::text_faint(),
        (width - 20.0).max(40.0),
    );
    for (index, (name, value, color)) in rows.iter().enumerate() {
        let cy = tip.top() + 30.0 + index as f32 * 19.0;
        ui.painter()
            .circle_filled(Pos2::new(tip.left() + 13.0, cy), 3.5, *color);
        let value_text = compact_count(*value);
        let value_w = raw_text_width(ui, &value_text, 12.0);
        truncate_raw(
            ui,
            Pos2::new(tip.left() + 22.0, cy - 8.0),
            name,
            12.0,
            theme::text_muted(),
            (width - 44.0 - value_w).max(24.0),
        );
        truncate_raw(
            ui,
            Pos2::new(tip.right() - 9.0 - value_w, cy - 8.0),
            &value_text,
            12.0,
            theme::text_primary(),
            value_w.max(16.0),
        );
    }
}

fn xs_tolerance_at(xs: &[f64], index: usize) -> f64 {
    if xs.len() <= 1 {
        return 1e-6;
    }
    let Some(&x) = xs.get(index) else {
        return 1e-6;
    };
    let left = index
        .checked_sub(1)
        .and_then(|previous| xs.get(previous))
        .map(|other| (x - *other).abs())
        .unwrap_or(f64::INFINITY);
    let right = xs
        .get(index + 1)
        .map(|other| (*other - x).abs())
        .unwrap_or(f64::INFINITY);
    left.min(right).min(1e30).max(1e-6) * 0.51
}

fn series_value_at(series: &GroupStatSeries, x: f64, tolerance: f64) -> Option<f64> {
    series
        .points
        .iter()
        .filter(|(px, py)| px.is_finite() && py.is_finite())
        .min_by(|a, b| (a.0 - x).abs().total_cmp(&(b.0 - x).abs()))
        .filter(|(px, _)| (px - x).abs() <= tolerance.max(1e-6))
        .map(|(_, y)| *y)
}

fn nearest_x_index(xs: &[f64], x: f64) -> usize {
    xs.iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (*a - x).abs().total_cmp(&(*b - x).abs()))
        .map(|(index, _)| index)
        .unwrap_or(0)
}

fn pointer_x(
    pointer: Option<Pos2>,
    plot: Rect,
    xs: &[f64],
    slot_layout: bool,
    min_x: f64,
    max_x: f64,
    data_left: f32,
    data_right: f32,
) -> Option<f64> {
    let pointer = pointer?;
    if !plot.contains(pointer) || xs.is_empty() {
        return None;
    }
    let width = (data_right - data_left).max(1.0);
    if slot_layout {
        let t = ((pointer.x - data_left) / width).clamp(0.0, 0.9999);
        let index = (t * xs.len() as f32).floor() as usize;
        return xs.get(index.min(xs.len() - 1)).copied();
    }
    let t = ((pointer.x - data_left) / width).clamp(0.0, 1.0) as f64;
    let value = min_x + (max_x - min_x) * t;
    Some(xs[nearest_x_index(xs, value)])
}

fn draw_leaderboards(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let groups: [(Icon, &str, &[GroupStatPerson]); 3] = [
        (Icon::Users, "TopMembers", &data.top_senders),
        (Icon::Shield, "TopAdmins", &data.top_administrators),
        (Icon::UserRound, "TopInviters", &data.top_inviters),
    ];
    if groups.iter().all(|(_, _, people)| people.is_empty()) {
        return;
    }
    ui.add_space(24.0);
    for (icon, title, people) in groups {
        if !people.is_empty() {
            draw_people_card(
                ui,
                icon,
                title,
                people,
                &mut state.stats_expanded_people,
                out,
            );
        }
    }
}

fn draw_people_card(
    ui: &mut Ui,
    icon: Icon,
    title_key: &str,
    people: &[GroupStatPerson],
    expanded: &mut bool,
    out: &mut GroupEditOutcome,
) {
    ui.add_space(14.0);
    app_card(ui, |ui| {
        plain_pad(ui, Margin::symmetric(16, 14), |ui| {
            let width = ui.available_width();
            let (head, _) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::hover());
            let icon_rect = Rect::from_min_size(head.min, Vec2::splat(34.0));
            ui.painter()
                .rect_filled(icon_rect, CornerRadius::same(10), theme::brand_softer());
            icons::paint(
                ui,
                icon,
                Rect::from_center_size(icon_rect.center(), Vec2::splat(18.0)),
                theme::brand(),
            );
            let title = crate::i18n::tr_owned(title_key);
            truncate_raw(
                ui,
                Pos2::new(icon_rect.right() + 10.0, head.center().y - 9.5),
                &title,
                15.0,
                theme::text_primary(),
                (width - 54.0).max(40.0),
            );

            let limit = if *expanded {
                people.len()
            } else {
                people.len().min(LEADERBOARD_LIMIT)
            };
            if limit > 0 {
                row_divider(ui);
            }
            for (index, person) in people.iter().take(limit).enumerate() {
                if index > 0 {
                    row_divider(ui);
                }
                draw_person_row(ui, index + 1, person, out);
            }
            if people.len() > LEADERBOARD_LIMIT {
                row_divider(ui);
                let label = if *expanded {
                    crate::i18n::tr("Hide", "Hide")
                } else {
                    crate::i18n::tr("ShowMore", "Show more")
                };
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::click());
                let hover = ui.ctx().animate_bool_with_time(
                    response.id.with("hover"),
                    response.hovered(),
                    if reduced_motion(ui.ctx()) { 0.0 } else { 0.12 },
                );
                if hover > 0.001 {
                    ui.painter().rect_filled(
                        rect.shrink2(Vec2::new(4.0, 4.0)),
                        CornerRadius::same(10),
                        row_hover_on(card_fill(), hover),
                    );
                }
                let text_w = text_width(ui, &label, 13.0);
                let total = text_w + 22.0;
                let left = rect.center().x - total * 0.5;
                widgets::text(
                    ui,
                    Pos2::new(left, rect.center().y - 8.5),
                    &label,
                    13.0,
                    theme::brand(),
                );
                icons::paint(
                    ui,
                    if *expanded {
                        Icon::ArrowUp
                    } else {
                        Icon::ArrowDown
                    },
                    Rect::from_center_size(
                        Pos2::new(left + text_w + 16.0, rect.center().y),
                        Vec2::splat(13.0),
                    ),
                    theme::brand(),
                );
                if response.clicked() {
                    *expanded = !*expanded;
                }
            }
        });
    });
}

fn draw_person_row(ui: &mut Ui, rank: usize, person: &GroupStatPerson, out: &mut GroupEditOutcome) {
    let clickable = person.user_id > 0;
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 62.0),
        if clickable {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        response.hovered() && clickable,
        if reduced_motion(ui.ctx()) { 0.0 } else { 0.12 },
    );
    if hover > 0.001 {
        ui.painter().rect_filled(
            rect.shrink2(Vec2::new(2.0, 3.0)),
            CornerRadius::same(12),
            row_hover_on(card_fill(), hover),
        );
    }
    if clickable && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let rank_center = Pos2::new(rect.left() + 18.0, rect.center().y);
    let top_rank = rank <= 3;
    ui.painter().circle_filled(
        rank_center,
        12.0,
        if top_rank {
            theme::brand_softer()
        } else {
            fade(theme::divider(), 0.35)
        },
    );
    let rank_text = rank.to_string();
    let rank_w = raw_text_width(ui, &rank_text, 11.0);
    widgets::text(
        ui,
        Pos2::new(rank_center.x - rank_w * 0.5, rank_center.y - 7.5),
        &rank_text,
        11.0,
        if top_rank {
            theme::brand()
        } else {
            theme::text_faint()
        },
    );

    let avatar = Rect::from_center_size(
        Pos2::new(rect.left() + 58.0, rect.center().y),
        Vec2::splat(40.0),
    );
    avatars::paint(
        ui,
        avatar,
        &person.name,
        person.accent,
        person.photo.as_ref(),
        100,
        false,
        Priority::Low,
    );

    let value_text = stat_number(person.value.max(0) as u64);
    let value_w = raw_text_width(ui, &value_text, 13.0);
    let value_left = (rect.right() - 12.0 - value_w).max(rect.left() + 100.0);
    let text_left = avatar.right() + 12.0;
    let text_right = (value_left - 10.0).max(text_left + 30.0);
    truncate_raw(
        ui,
        Pos2::new(text_left, rect.center().y - 19.0),
        &person.name,
        14.0,
        theme::text_primary(),
        text_right - text_left,
    );
    if !person.detail.is_empty() {
        truncate_raw(
            ui,
            Pos2::new(text_left, rect.center().y + 3.0),
            &person.detail,
            12.0,
            theme::text_faint(),
            text_right - text_left,
        );
    }
    widgets::text(
        ui,
        Pos2::new(value_left, rect.center().y - 8.5),
        &value_text,
        13.0,
        theme::text_primary(),
    );
    if clickable && response.clicked() {
        out.push(GroupEditAction::OpenMemberProfile(person.user_id));
    }
}

/// 表情回应页：三种模式 + 部分回应时的表情网格。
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
            (ReactionsMode::All, "ReactionsAll", "全部回应"),
            (ReactionsMode::Some, "ReactionsSome", "部分回应"),
            (ReactionsMode::None, "ReactionsNone", "禁止回应"),
        ];
        for (index, (mode, key, fallback)) in modes.iter().enumerate() {
            if index > 0 {
                row_divider(ui);
            }
            if reaction_mode_row(
                ui,
                index,
                &crate::i18n::tr(key, fallback),
                state.reactions_mode == *mode,
                lock,
            ) && !lock
            {
                state.reactions_mode = *mode;
            }
        }
    });

    if state.reactions_mode == ReactionsMode::Some {
        ui.add_space(16.0);
        app_card(ui, |ui| {
            plain_pad(ui, Margin::same(12), |ui| {
                let width = ui.available_width();
                let cell = 48.0;
                let gap = 8.0;
                let cols = (((width + gap) / (cell + gap)).floor() as usize)
                    .clamp(1, 10)
                    .min(REACTION_EMOJI_POOL.len());
                let rows = REACTION_EMOJI_POOL.len().div_ceil(cols);
                let grid_h = rows as f32 * cell + rows.saturating_sub(1) as f32 * gap;
                let (outer, _) = ui.allocate_exact_size(Vec2::new(width, grid_h), Sense::hover());
                for (index, emoji) in REACTION_EMOJI_POOL.iter().enumerate() {
                    let col = index % cols;
                    let row = index / cols;
                    let hit = Rect::from_min_size(
                        Pos2::new(
                            outer.left() + col as f32 * (cell + gap),
                            outer.top() + row as f32 * (cell + gap),
                        ),
                        Vec2::splat(cell),
                    );
                    let selected = state.selected_reactions.iter().any(|item| item == emoji);
                    let response = ui.interact(
                        hit,
                        ui.make_persistent_id(("group_reaction_emoji", index)),
                        if lock { Sense::hover() } else { Sense::click() },
                    );
                    let hover = ui.ctx().animate_bool_with_time(
                        response.id.with("hover"),
                        response.hovered() && !lock,
                        if reduced_motion(ui.ctx()) { 0.0 } else { 0.14 },
                    );
                    let select_t = ui.ctx().animate_bool_with_time(
                        response.id.with("selected"),
                        selected,
                        if reduced_motion(ui.ctx()) { 0.0 } else { 0.16 },
                    );
                    let fill = theme::blend(
                        row_hover_on(card_fill(), hover * 0.55),
                        theme::brand(),
                        select_t * 0.12,
                    );
                    ui.painter().rect_filled(hit, CornerRadius::same(12), fill);
                    ui.painter().rect_stroke(
                        hit,
                        CornerRadius::same(12),
                        Stroke::new(
                            1.0 + select_t,
                            theme::blend(theme::divider(), theme::brand(), select_t),
                        ),
                        StrokeKind::Inside,
                    );
                    if select_t > 0.01 {
                        let center = Pos2::new(hit.right() - 10.0, hit.top() + 10.0);
                        ui.painter()
                            .circle_filled(center, 7.0 * select_t, theme::brand());
                        if select_t > 0.55 {
                            icons::paint(
                                ui,
                                Icon::Check,
                                Rect::from_center_size(center, Vec2::splat(10.0)),
                                theme::on_brand(),
                            );
                        }
                    }
                    let emoji_w = raw_text_width(ui, emoji, 25.0);
                    widgets::text(
                        ui,
                        Pos2::new(hit.center().x - emoji_w * 0.5, hit.center().y - 15.0),
                        emoji,
                        25.0,
                        if lock {
                            fade(theme::text_primary(), 0.6)
                        } else {
                            theme::text_primary()
                        },
                    );
                    if response.clicked() && !lock {
                        if let Some(position) = state
                            .selected_reactions
                            .iter()
                            .position(|item| item == emoji)
                        {
                            state.selected_reactions.remove(position);
                        } else {
                            state.selected_reactions.push((*emoji).to_owned());
                        }
                    }
                }
            });
        });
    }
    if data.loading {
        ui.add_space(24.0);
        loading_skeleton(ui, 3, false);
    }
}

fn reaction_mode_row(
    ui: &mut Ui,
    index: usize,
    label: &str,
    selected: bool,
    disabled: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 58.0),
        if disabled {
            Sense::hover()
        } else {
            Sense::click()
        },
    );
    let id = ui.make_persistent_id(("reaction_mode_row", index));
    let hover = ui.ctx().animate_bool_with_time(
        id.with("hover"),
        response.hovered() && !disabled,
        if reduced_motion(ui.ctx()) { 0.0 } else { 0.12 },
    );
    let select_t = ui.ctx().animate_bool_with_time(
        id.with("selected"),
        selected,
        if reduced_motion(ui.ctx()) { 0.0 } else { 0.18 },
    );
    let fill_rect = rect.shrink2(Vec2::new(6.0, 4.0));
    let fill = theme::blend(
        theme::card_bg(),
        theme::brand(),
        0.04 * hover + 0.10 * select_t,
    );
    if hover > 0.001 || select_t > 0.001 {
        ui.painter()
            .rect_filled(fill_rect, CornerRadius::same(12), fill);
    }
    let center = Pos2::new(rect.left() + 28.0, rect.center().y);
    let ring_color = theme::blend(theme::text_faint(), theme::brand(), select_t);
    ui.painter()
        .circle_stroke(center, 9.0, Stroke::new(1.8, ring_color));
    if select_t > 0.01 {
        ui.painter()
            .circle_filled(center, 5.0 * select_t, theme::brand());
    }
    let opacity = if disabled { 0.55 } else { 1.0 };
    truncate_text(
        ui,
        Pos2::new(rect.left() + 50.0, rect.center().y - 9.0),
        label,
        14.5,
        fade(theme::text_primary(), opacity),
        (rect.width() - 72.0).max(40.0),
    );
    if !disabled && response.clicked() {
        return true;
    }
    false
}

fn reduced_motion(ctx: &egui::Context) -> bool {
    ctx.global_style().animation_time <= 0.0
}

fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn text_width(ui: &Ui, content: &str, size: f32) -> f32 {
    let translated = crate::i18n::tr_owned(content);
    raw_text_width(ui, &translated, size)
}

fn raw_text_width(ui: &Ui, content: &str, size: f32) -> f32 {
    if content.is_empty() {
        return 0.0;
    }
    ui.painter()
        .layout_no_wrap(
            content.to_owned(),
            FontId::proportional(size),
            theme::text_primary(),
        )
        .size()
        .x
}

fn truncate_raw(ui: &Ui, pos: Pos2, content: &str, size: f32, color: Color32, max_w: f32) {
    if content.is_empty() || max_w <= 0.0 {
        return;
    }
    let mut job = egui::text::LayoutJob::single_section(
        content.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(pos, galley, color);
}

fn centered_wrapped(ui: &mut Ui, content: &str, size: f32, color: Color32) {
    let width = ui.available_width().max(40.0);
    let mut job = egui::text::LayoutJob::single_section(
        content.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.halign = egui::Align::Center;
    job.wrap.max_width = width;
    let galley = ui.painter().layout_job(job);
    let height = galley.size().y;
    ui.painter().galley(
        Pos2::new(ui.cursor().min.x, ui.cursor().min.y),
        galley,
        color,
    );
    ui.add_space(height);
}

/// 千分位分隔（128 → 128、20480 → 20 480）。
fn stat_number(value: u64) -> String {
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
fn compact_count(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_owned();
    }
    if value >= 1_000_000_000.0 {
        format!("{:.1}B", value / 1_000_000_000.0)
    } else if value >= 1_000_000.0 {
        format!("{:.1}M", value / 1_000_000.0)
    } else if value >= 10_000.0 {
        format!("{:.0}K", value / 1_000.0)
    } else if value >= 1_000.0 {
        format!("{:.1}K", value / 1_000.0)
    } else {
        format!("{value:.0}")
    }
}

fn stat_axis_label(axis: StatAxis, x: f64) -> String {
    match axis {
        StatAxis::Hour => format!("{:.0}:00", x.clamp(0.0, 23.0)),
        StatAxis::Weekday => {
            const DAYS: [&str; 7] = [
                "own.legacy.monday",
                "own.legacy.tuesday",
                "own.legacy.wednesday",
                "own.legacy.thursday",
                "own.legacy.friday",
                "own.legacy.saturday",
                "own.legacy.sunday",
            ];
            let index = (x.round() as isize).clamp(0, 6) as usize;
            crate::i18n::tr_owned(DAYS[index])
        }
        StatAxis::Ordinal => format!("{x:.0}"),
        StatAxis::Date => stat_date_label(x),
    }
}

fn stat_date_label(x: f64) -> String {
    if x < 1_000_000_000.0 {
        return format!("{x:.0}");
    }
    let days = (x as i64 + 8 * 3600) / 86_400;
    let (_, month, day) = civil_from_days(days);
    format!("{month:02}-{day:02}")
}

fn full_date_label(x: f64) -> String {
    if x < 1_000_000_000.0 {
        return format!("{x:.0}");
    }
    let days = (x as i64 + 8 * 3600) / 86_400;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    ((y + i64::from(m <= 2)) as i32, m as u32, d as u32)
}
