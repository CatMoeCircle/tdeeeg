//! 顶置消息条（折叠态）。
//!
//! 在对话页始终以 bare 形态并入顶部统一玻璃卡，
//! 自身不再画圆角/底色/边框/外边距，只负责内容分区与交互：
//! - 折叠态：px-4 py-1.5，图钉 28 + 两行文本（12 品牌色标题行 + 12 预览），
//!   右侧动作区常驻显示、不再等悬停才出现（列表 24 / 关闭 24，间隔 4）；
//! - 内联键盘：只在「恰好一个可显示按钮」时出胶囊（12 号字、圆角全、px-3 py-1）；
//! - 右侧列表按钮不再原地展开下拉面板，而是打开独立的置顶消息页
//!   （`ui::pages::pinned_page`；见 `PinnedAction::OpenList`）。
//!
//! 旧 pinned_bar(count, text) API 保留；Root 使用 pinned_bar_with_data 接通常量、
//! 打开列表页、关闭与选择动作，再映射到 App.pinned_* / pinned.jump。

use eframe::egui::{self, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::store::models::InlineKeyboardButton;
use crate::theme;
use crate::ui::components::icons::{self, Icon};

/// 折叠态行高：px-4 py-0.5（2+2）+ 两行 leading-tight 文本 32 = 36。
/// 原 web 的 py-1.5 上下共 12 偏松，按使用反馈一路收紧到 py-0.5。
const BAR_H: f32 = 36.0;
/// px-4：折叠行左右内距。
const BAR_PAD_X: f32 = 16.0;
/// 右侧动作区按钮 24，按钮间隔 4（gap-1）。
const CONTROL_SIDE: f32 = 24.0;

#[derive(Debug, Clone)]
pub struct PinnedBarData<'a> {
    pub count: usize,
    pub loading: bool,
    pub current_index: Option<usize>,
    pub preview: &'a str,
    /// 折叠态内联键盘胶囊：只有一个可显示按钮时才有值。
    pub button: Option<&'a InlineKeyboardButton>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinnedAction {
    None,
    Cycle,
    /// 打开独立置顶消息页：右侧列表按钮（不再就地展开下拉面板）。
    OpenList,
    Dismiss,
    Select(i64),
    /// 顶栏内联键盘胶囊被点击；由调用方按当前置顶消息执行按钮动作。
    InlineButton,
}

/// 与 App.pinned_cycle 相同：第一次点最旧，之后按时间向上循环。
pub fn next_pinned_index(last_jumped: Option<i64>, ids: &[i64]) -> Option<usize> {
    if ids.is_empty() {
        return None;
    }
    let len = ids.len() as i64;
    let current = last_jumped
        .and_then(|id| ids.iter().position(|item| *item == id))
        .map(|index| index as i64)
        .unwrap_or(-1);
    let next = if current < 0 {
        0
    } else {
        (current - 1 + len) % len
    };
    Some(next as usize)
}

/// 置顶栏高度：只有折叠条一行。
pub fn height_for(data: &PinnedBarData<'_>) -> f32 {
    if data.count == 0 {
        return 0.0;
    }
    BAR_H
}

/// 旧接线：整条点击等于 Cycle。
pub fn pinned_bar(ui: &mut Ui, count: usize, text: &str) -> bool {
    pinned_bar_with_data(
        ui,
        &PinnedBarData {
            count,
            loading: false,
            current_index: None,
            preview: text,
            button: None,
        },
    ) == PinnedAction::Cycle
}

pub fn pinned_bar_with_data(ui: &mut Ui, data: &PinnedBarData<'_>) -> PinnedAction {
    if data.count == 0 {
        return PinnedAction::None;
    }
    let loading = data.loading;
    let width = ui.available_width().max(1.0);
    let (bar, _) = ui.allocate_exact_size(egui::vec2(width, BAR_H), Sense::hover());
    // bare：自身不画卡片，圆角/底色/阴影由宿主玻璃卡提供。
    let hovered = ui.rect_contains_pointer(bar);
    if hovered && !loading {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let close_rect = Rect::from_center_size(
        Pos2::new(bar.right() - BAR_PAD_X - CONTROL_SIDE * 0.5, bar.center().y),
        Vec2::splat(CONTROL_SIDE),
    );
    let toggle_rect = Rect::from_center_size(
        Pos2::new(close_rect.left() - 4.0 - CONTROL_SIDE * 0.5, bar.center().y),
        Vec2::splat(CONTROL_SIDE),
    );
    // 右侧动作区（列表 / 关闭）常驻，不再等悬停才展开：触屏没有 hover，按钮必须一直可见。
    let controls_left = if data.count > 1 {
        toggle_rect.left()
    } else {
        close_rect.left()
    };

    // 折叠预览右侧的内联键盘胶囊。
    let button = data.button.filter(|_| !loading);
    let mut pill_rect = Rect::NOTHING;
    let mut action = PinnedAction::None;
    if let Some(button) = button {
        let label = button_label(&button.text);
        let text_w = ui
            .painter()
            .layout_no_wrap(
                label.clone(),
                FontId::proportional(12.0),
                theme::text_primary(),
            )
            .size()
            .x;
        let pill_w = (text_w + 24.0).min(bar.width() * 0.6);
        let pill_right = controls_left - 8.0;
        pill_rect = Rect::from_min_size(
            Pos2::new(
                (pill_right - pill_w).max(bar.left() + BAR_PAD_X + 28.0),
                bar.center().y - 12.0,
            ),
            Vec2::new(pill_w, 24.0),
        );
        let pill = paint_pill(ui, pill_rect, button, &label);
        if pill.clicked() && !button.kind.contains("Disabled") {
            action = PinnedAction::InlineButton;
        }
    }

    // 文本区：从图钉右侧到动作区/胶囊左侧。
    let text_left = bar.left() + BAR_PAD_X + 28.0 + 10.0;
    let text_right = if pill_rect != Rect::NOTHING {
        pill_rect.left() - 8.0
    } else {
        controls_left - 8.0
    };
    let title = crate::i18n::tr("PinnedMessage", "置顶消息");
    let title_color = theme::brand();
    let title_w = ui
        .painter()
        .layout_no_wrap(title.clone(), FontId::proportional(12.0), title_color)
        .size()
        .x;
    let title_y = bar.top() + 2.0;
    crate::ui::components::widgets::text(
        ui,
        Pos2::new(text_left, title_y),
        &title,
        12.0,
        title_color,
    );
    // 多条置顶时序号（text-[10px] text-gray-400，紧贴标题行右侧）。
    if let Some(index) = data.current_index.filter(|_| data.count > 1) {
        let counter = format!("{}/{}", index + 1, data.count);
        crate::ui::components::widgets::text(
            ui,
            Pos2::new(text_left + title_w + 6.0, title_y + 1.0),
            &counter,
            10.0,
            theme::text_faint(),
        );
    }
    let preview_text = if loading {
        crate::i18n::tr("Loading", "加载中…")
    } else {
        data.preview.to_owned()
    };
    // 预览还在拉时在文字左侧补一个小指示器，避免看起来像「置顶是空的」。
    let preview_left = if loading {
        crate::ui::components::widgets::spinner_at(
            ui,
            Rect::from_min_size(Pos2::new(text_left, bar.top() + 21.0), Vec2::splat(12.0)),
        );
        text_left + 18.0
    } else {
        text_left
    };
    truncated_text(
        ui,
        Pos2::new(preview_left, bar.top() + 18.0),
        &preview_text,
        12.0,
        theme::text_muted(),
        (text_right - text_left).max(1.0),
    );

    // 图钉：28 容器内 16 号图标，旋转 45°。
    icons::paint_rotated(
        ui,
        Icon::Pin,
        Rect::from_center_size(
            Pos2::new(bar.left() + BAR_PAD_X + 14.0, bar.center().y),
            Vec2::splat(16.0),
        ),
        theme::brand(),
        std::f32::consts::FRAC_PI_4,
    );

    // 整行点击 = 循环到上一条置顶。
    let cycle_rect = Rect::from_min_max(bar.left_top(), Pos2::new(controls_left, bar.bottom()));
    let cycle_response = ui.interact(
        cycle_rect,
        ui.scope_id().with("chat_pinned_bar"),
        if loading {
            Sense::hover()
        } else {
            Sense::click()
        },
    );
    if cycle_response.clicked() && action == PinnedAction::None {
        action = PinnedAction::Cycle;
    }

    // 右侧动作区常驻绘制（不依赖 hovered / loading 展开宽度）。
    if data.count > 1 && icon_button(ui, toggle_rect, Icon::List, "chat_pinned_toggle") {
        action = PinnedAction::OpenList;
    }
    if icon_button(ui, close_rect, Icon::Close, "chat_pinned_dismiss") {
        action = PinnedAction::Dismiss;
    }

    action
}

/// pillLabel：顶栏胶囊去掉图形类 emoji，只保留纯文字。
fn button_label(text: &str) -> String {
    text.chars()
        .filter(|ch| {
            let code = *ch as u32;
            code != 0xFE0F
                && code != 0x200D
                && code != 0x20E3
                && !(0x1F3FB..=0x1F3FF).contains(&code)
                && !(0x1F000..=0x1FAFF).contains(&code)
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn paint_pill(ui: &Ui, rect: Rect, button: &InlineKeyboardButton, label: &str) -> egui::Response {
    let (fill, border, text_color) = match button.style.as_str() {
        "buttonStylePrimary" => (theme::brand(), Color32::TRANSPARENT, theme::on_brand()),
        "buttonStyleDanger" => (theme::error(), Color32::TRANSPARENT, theme::on_brand()),
        "buttonStyleSuccess" => (theme::ONLINE_GREEN, Color32::TRANSPARENT, theme::on_brand()),
        "buttonStyleLink" => (
            theme::blend(theme::card_bg(), theme::text_muted(), 0.10),
            Color32::TRANSPARENT,
            theme::brand(),
        ),
        _ => (
            Color32::TRANSPARENT,
            theme::divider(),
            theme::text_primary(),
        ),
    };
    let response = ui.interact(
        rect,
        ui.scope_id().with("chat_pinned_button"),
        Sense::click(),
    );
    let fill = if button.kind.contains("Disabled") {
        with_alpha(fill_or(fill, border), 0.5)
    } else if response.hovered() {
        with_alpha(
            if fill == Color32::TRANSPARENT {
                theme::hover_bg()
            } else {
                fill
            },
            0.85,
        )
    } else {
        fill
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(12),
        fill,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let color = if button.kind.contains("Disabled") {
        with_alpha(text_color, 0.5)
    } else {
        text_color
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.0), color);
    let pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(pos, galley, color);
    if response.hovered() && !button.kind.contains("Disabled") {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn fill_or(fill: Color32, border: Color32) -> Color32 {
    if fill == Color32::TRANSPARENT {
        border
    } else {
        fill
    }
}

fn icon_button(ui: &mut Ui, rect: Rect, icon: Icon, id: &str) -> bool {
    let response = ui.interact(rect, ui.scope_id().with(id), Sense::click());
    // 列表按钮打开独立置顶页：补一条 tooltip 说明去向（消费式链式调用，不 clone）。
    let response = if id == "chat_pinned_toggle" {
        response.on_hover_text(crate::i18n::tr("PinnedMessages", "置顶消息"))
    } else {
        response
    };
    if response.hovered() {
        ui.painter()
            .circle_filled(rect.center(), rect.width() * 0.5, theme::hover_bg());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
        if response.hovered() {
            theme::text_primary()
        } else {
            theme::text_faint()
        },
    );
    response.clicked()
}

/// 单行截断文字；返回实际绘制宽度（供同一行后续元素定位）。
fn truncated_text(
    ui: &mut Ui,
    pos: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    max_width: f32,
) -> f32 {
    let measured = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(size), color)
        .size()
        .x;
    let width = measured.min(max_width);
    let rect = Rect::from_min_size(pos, Vec2::new(width.max(1.0), size * 1.5));
    let clip = ui.clip_rect();
    ui.set_clip_rect(rect.intersect(clip));
    crate::ui::components::widgets::text(ui, pos, text, size, color);
    ui.set_clip_rect(clip);
    width
}

fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_cycle_matches_oldest_then_upward_order() {
        let ids = [10, 20, 30];
        assert_eq!(next_pinned_index(None, &ids), Some(0));
        assert_eq!(next_pinned_index(Some(10), &ids), Some(2));
        assert_eq!(next_pinned_index(Some(20), &ids), Some(0));
        assert_eq!(next_pinned_index(Some(999), &ids), Some(0));
        assert_eq!(next_pinned_index(None, &[]), None);
    }

    fn bar(count: usize, loading: bool) -> PinnedBarData<'static> {
        PinnedBarData {
            count,
            loading,
            current_index: None,
            preview: "",
            button: None,
        }
    }

    /// 置顶栏只剩折叠条一行：列表在独立的置顶消息页（`pinned_page`），
    /// 没有任何「展开高度」跟着置顶数量长高。
    #[test]
    fn pinned_bar_height_is_only_the_collapsed_row() {
        assert_eq!(height_for(&bar(0, false)), 0.0);
        assert_eq!(height_for(&bar(1, false)), BAR_H);
        assert_eq!(height_for(&bar(8, false)), BAR_H);
    }

    #[test]
    fn pinned_loading_keeps_collapsed_height() {
        assert_eq!(height_for(&bar(1, true)), BAR_H);
    }

    fn painted_shape_count(count: usize, loading: bool) -> usize {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(390.0, 700.0))),
                ..Default::default()
            },
            |ui| {
                let _ = pinned_bar_with_data(ui, &bar(count, loading));
            },
        );
        out.textures_delta.clear();
        out.shapes.len()
    }

    #[test]
    fn pinned_right_controls_are_painted_without_hover_or_loading() {
        // 没有 PointerMoved、鼠标不在栏上：右侧按钮也必须常驻；
        // 常驻后多条置顶始终比单条多画一个「置顶消息页」列表图标（close 两者都画）。
        assert!(
            painted_shape_count(2, false) > painted_shape_count(1, false),
            "未悬停时多条置顶的列表按钮也必须绘制"
        );
        assert!(
            painted_shape_count(2, true) > painted_shape_count(1, true),
            "加载中也应常驻绘制列表 / 关闭按钮"
        );
    }
}
