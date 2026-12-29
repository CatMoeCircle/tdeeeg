//! 「未接翻译键」调试面板：屏幕右下角的汇总，配合 `i18n::debug` 的登记表。
//!
//! 只在 `TD_I18N_DEBUG=1` 或开发者选项打开时显示；默认构建不画任何东西。
//! - 红色行 = 源码里的硬编码（压根没走翻译）；
//! - 黄色行 = 走了翻译但没命中 TDLib 语言包 key；
//! - 点标题栏右侧的「收起」变一条窄条，再点展开；「清空」只清登记表。

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Vec2};

use crate::i18n::debug::{self, Kind};
use crate::theme;

/// 面板宽度 / 最多显示条数。
const PANEL_W: f32 = 440.0;
const MAX_ROWS: usize = 12;

/// 面板收起状态（存在 ctx 里，跨帧保留；不落盘，重启即展开）。
fn collapsed_id() -> egui::Id {
    egui::Id::unique("i18n_debug_panel_collapsed")
}

/// 画汇总面板（在 App::ui 末尾调用；未开启时立即返回）。
pub fn show(ctx: &egui::Context) {
    if !debug::enabled() {
        return;
    }
    let rows = debug::snapshot();
    let hard = rows
        .iter()
        .filter(|row| row.kind == Kind::Hardcoded)
        .count();
    let soft = rows.iter().filter(|row| row.kind == Kind::NonTdlib).count();
    let ok = rows.iter().filter(|row| row.kind == Kind::Tdlib).count();
    let collapsed = ctx
        .data(|data| data.get_temp::<bool>(collapsed_id()))
        .unwrap_or(false);

    let screen = ctx.content_rect();
    let h = if collapsed {
        26.0
    } else {
        58.0 + MAX_ROWS.min(rows.len().max(1)) as f32 * 16.0 + 22.0
    };
    let rect = Rect::from_min_size(
        Pos2::new(screen.right() - PANEL_W - 16.0, screen.bottom() - h - 16.0),
        Vec2::new(PANEL_W, h),
    );
    egui::Area::new(egui::Id::unique("i18n_debug_panel"))
        .order(egui::Order::Tooltip)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            let painter = ui.painter();
            painter.rect_filled(rect, 10.0, theme::card_bg());
            painter.rect_stroke(
                rect,
                10.0,
                egui::Stroke::new(1.0, MARKER),
                egui::StrokeKind::Inside,
            );

            // 收起箭头（最左）+ 标题；收起时只留这一行。
            let toggle = Rect::from_min_size(
                Pos2::new(rect.right() - 96.0, rect.top() + 6.0),
                Vec2::new(42.0, 18.0),
            );
            let toggle_resp = ui.interact(
                toggle,
                ui.scope_id().with("i18n_dbg_toggle"),
                Sense::click(),
            );
            painter.text(
                toggle.center(),
                Align2::CENTER_CENTER,
                if collapsed {
                    "展开"
                } else {
                    "own.common.collapse"
                },
                FontId::proportional(11.5),
                theme::text_muted(),
            );
            if toggle_resp.clicked() {
                ctx.data_mut(|data| data.insert_temp(collapsed_id(), !collapsed));
            }

            painter.text(
                Pos2::new(rect.left() + 12.0, rect.top() + 7.0),
                Align2::LEFT_TOP,
                if collapsed {
                    format!("文案键  {hard} 红 / {soft} 黄 / {ok} 绿")
                } else {
                    format!("文案键对照  {hard} 红 / {soft} 黄 / {ok} 绿")
                },
                FontId::proportional(12.5),
                MARKER,
            );
            if collapsed {
                return;
            }

            let clear_hit = Rect::from_min_size(
                Pos2::new(rect.right() - 52.0, rect.top() + 6.0),
                Vec2::new(44.0, 18.0),
            );
            let clear_resp = ui.interact(
                clear_hit,
                ui.scope_id().with("i18n_dbg_clear"),
                Sense::click(),
            );
            painter.text(
                clear_hit.center(),
                Align2::CENTER_CENTER,
                "Clear",
                FontId::proportional(11.5),
                theme::text_muted(),
            );
            if clear_resp.clicked() {
                debug::clear();
            }

            // 图例单独一行，避免和标题挤在一起（标题宽度有限，不塞长句）。
            painter.circle_filled(Pos2::new(rect.left() + 14.0, rect.top() + 30.0), 3.5, HARD);
            painter.text(
                Pos2::new(rect.left() + 24.0, rect.top() + 23.0),
                Align2::LEFT_TOP,
                "硬编码（没走翻译）",
                FontId::proportional(10.5),
                theme::text_muted(),
            );
            painter.circle_filled(Pos2::new(rect.left() + 150.0, rect.top() + 30.0), 3.5, SOFT);
            painter.text(
                Pos2::new(rect.left() + 160.0, rect.top() + 23.0),
                Align2::LEFT_TOP,
                "未用 TDLib 键",
                FontId::proportional(10.5),
                theme::text_muted(),
            );
            painter.circle_filled(Pos2::new(rect.left() + 256.0, rect.top() + 30.0), 3.5, OK);
            painter.text(
                Pos2::new(rect.left() + 266.0, rect.top() + 23.0),
                Align2::LEFT_TOP,
                "已用 TDLib 键",
                FontId::proportional(10.5),
                theme::text_muted(),
            );

            let mut y = rect.top() + 46.0;
            if rows.is_empty() {
                painter.text(
                    Pos2::new(rect.left() + 12.0, y),
                    Align2::LEFT_TOP,
                    "当前页面没有未命中的文案",
                    FontId::proportional(11.5),
                    theme::text_muted(),
                );
            }
            // 两段式：红（该补翻译键）与黄（该换语言包 key）各占一半行数，
            // 否则按「硬编码优先」排序时黄色那条永远被挤到面板外。
            for (kind, color) in [(Kind::Hardcoded, HARD), (Kind::NonTdlib, SOFT)] {
                // 绿色（Tdlib）不列条目：数量已经写在标题里，避免把真正要修的两类挤掉。
                let group: Vec<_> = rows.iter().filter(|row| row.kind == kind).collect();
                if group.is_empty() {
                    continue;
                }
                for row in group.iter().take(MAX_ROWS / 2) {
                    painter.circle_filled(Pos2::new(rect.left() + 14.0, y + 6.0), 3.5, color);
                    painter.text(
                        Pos2::new(rect.left() + 24.0, y),
                        Align2::LEFT_TOP,
                        format!("×{}  {}", row.hits, truncate(&row.text, 28)),
                        FontId::proportional(11.5),
                        color,
                    );
                    painter.text(
                        Pos2::new(rect.left() + 252.0, y),
                        Align2::LEFT_TOP,
                        tail(&row.location, 28),
                        FontId::monospace(10.0),
                        theme::text_muted(),
                    );
                    y += 16.0;
                }
            }
        });
}

/// 单行截断（面板宽度有限）。
fn truncate(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// 保留尾部（路径前缀没信息量，文件名和行号才有）。
fn tail(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let skip = count - max_chars + 1;
    let mut out = String::from("…");
    out.extend(text.chars().skip(skip));
    out
}

/// 面板主色（标题）。
const MARKER: Color32 = Color32::from_rgb(0xff, 0x8c, 0x00);
/// 硬编码 = 红。
const HARD: Color32 = Color32::from_rgb(0xe5, 0x39, 0x35);
/// 未用 TDLib 键 = 黄。
const SOFT: Color32 = Color32::from_rgb(0xf5, 0xb5, 0x00);
/// 已用 TDLib 键 = 绿（正确状态，仅对照）。
const OK: Color32 = Color32::from_rgb(0x1e, 0xa5, 0x4a);
