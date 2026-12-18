//! 消息下方的内联键盘（TDLib `replyMarkupInlineKeyboard`）。
//!
//! 规则（px 当 pt 换算）：
//!
//! - 键盘排在**气泡外面**（下方 1pt），宽度 = 消息列宽，不塞进气泡内边距；
//! - 同一行的按钮**等宽铺满**，行内 / 行间间距都是 4pt；
//! - 按钮是 8pt 圆角 + 1pt 描边 + 8×6 内边距 + 14pt Medium 字，标签居中并可换行；
//! - 配色是 Telegram 原生按钮配色（见 `theme::inline_button`）：默认灰底描边、
//!   Primary / Danger / Success 实心白字、Link 只有蓝字；
//! - 前置 `icon_custom_emoji_id` 是 18pt 自定义 emoji；Buy 按钮右上角 12pt 信用卡角标；
//! - Disabled 与回调等待中的按钮整块 50% 透明、不可点。
//!
//! 富文本消息里的按钮（`pageBlockButtonRow` / `richTextButton`）是另一套视觉
//! （那边的主题色胶囊），仍走 `button_chip`，不要混用。

use std::sync::Arc;

use eframe::egui::{
    self, text::LayoutJob, Align, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind,
    TextFormat, Ui, Vec2,
};

use crate::store::models::InlineKeyboardButton;
use crate::theme;
use crate::ui::components::{emoji, sticker, tgico};

/// 键盘与上方气泡的间距。
pub const TOP_GAP: f32 = 1.0;
/// 按钮之间 / 行与行之间的间距。
pub const GAP: f32 = 4.0;
/// 键盘整体左右内缩：按钮比气泡左右各窄 2pt。
pub const PAD_X: f32 = 2.0;
/// 键盘底部内缩。
pub const PAD_BOTTOM: f32 = 2.0;
/// 按钮圆角。
pub const RADIUS: u8 = 8;
/// 按钮左右内边距。
pub const BUTTON_PAD_X: f32 = 8.0;
/// 按钮上下内边距。
pub const BUTTON_PAD_Y: f32 = 6.0;
/// 按钮描边宽度。
pub const BORDER: f32 = 1.0;
/// 标签字号。
pub const FONT_SIZE: f32 = 14.0;
/// 标签行高（自带的 = 20）。
pub const LINE_HEIGHT: f32 = 20.0;
/// 前置自定义 emoji 的边长。
pub const ICON: f32 = 18.0;
/// 前置 emoji 与标签的间距。
pub const ICON_GAP: f32 = 4.0;
/// Buy 按钮额外的右内边距（= 20，覆盖 的右边 8）。
pub const BUY_PAD_RIGHT: f32 = 20.0;
/// Buy 角标边长。
pub const BUY_ICON: f32 = 12.0;
/// 单行按钮的最小高度：20 行高 + 上下内边距 + 描边。
pub const MIN_HEIGHT: f32 = LINE_HEIGHT + BUTTON_PAD_Y * 2.0 + BORDER * 2.0;
/// 按钮最小宽度（极窄容器里不再继续压，宁可让文字换行）。
const MIN_BUTTON: f32 = 24.0;

/// 一个按钮排好版的内容（颜色在排版时就定下来：hover 只换底色，文字色不动）。
#[derive(Debug, Clone)]
struct Cell {
    /// 已经按最终颜色排好版的标签（居中换行）。
    label: Arc<egui::Galley>,
    /// 前置自定义 emoji（`icon_custom_emoji_id`）。
    icon: Option<i64>,
    /// Buy 按钮：右上角信用卡角标 + 额外右边距。
    buy: bool,
    fill: Color32,
    hover: Color32,
    border: Color32,
    text: Color32,
    /// Disabled / 等待回调：整块 50% 透明且不可点。
    dimmed: bool,
    /// 这一行里的第几个（widget id / 事件派发用）。
    index: usize,
}

/// 一行按钮的排版结果。
#[derive(Debug, Clone)]
struct PlannedRow {
    cells: Vec<Cell>,
    /// 行高 = 本行最高按钮（flex 行默认 stretch）。
    height: f32,
    /// 每个按钮的宽度（等宽铺满）。
    width: f32,
}

/// 整块键盘的排版结果。
#[derive(Debug, Clone)]
struct Plan {
    rows: Vec<PlannedRow>,
    /// 整块高度（含行间距与底部内缩）。
    height: f32,
}

/// 键盘的自然宽度（含左右内缩），也就是「让气泡至少这么宽」的宽度。
///
/// 等于 键盘自身的 max-content 宽度：每一行按钮的标签不换行、
/// 图标 / 内边距都算进去，取最宽的一行。探测阶段用它占位，正式绘制时铺满列宽。
pub fn natural_width_of(ui: &Ui, rows: &[Vec<InlineKeyboardButton>]) -> f32 {
    let mut widest = 0.0f32;
    for row in rows {
        if row.is_empty() {
            continue;
        }
        let mut total = 0.0f32;
        for button in row {
            total += natural_button_width(ui, button);
        }
        total += GAP * row.len().saturating_sub(1) as f32;
        widest = widest.max(total);
    }
    if widest <= 0.0 {
        0.0
    } else {
        widest + PAD_X * 2.0
    }
}

/// 单个按钮不换行时的宽度（标签自然宽 + 前置图标 + 左右内边距 + 描边）。
fn natural_button_width(ui: &Ui, button: &InlineKeyboardButton) -> f32 {
    let icon = (button.icon_custom_emoji_id > 0).then_some(button.icon_custom_emoji_id);
    let icon_w = if icon.is_some() { ICON + ICON_GAP } else { 0.0 };
    let right = if is_buy(button) {
        BUY_PAD_RIGHT
    } else {
        BUTTON_PAD_X
    };
    let label = layout_label(ui, &button.text, f32::INFINITY, Color32::PLACEHOLDER);
    label.size().x + icon_w + BUTTON_PAD_X + right + BORDER * 2.0
}

/// 排一段按钮标签：居中、可换行、保留 emoji（彩色字形由全局 rasterizer 画）。
fn layout_label(ui: &Ui, text: &str, wrap: f32, color: Color32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap.max(1.0);
    job.halign = Align::Center;
    let mut format = TextFormat::simple(theme::medium_font(FONT_SIZE), color);
    format.line_height = Some(LINE_HEIGHT);
    job.append(text, 0.0, format);
    ui.painter().layout_job(job)
}

fn is_buy(button: &InlineKeyboardButton) -> bool {
    button.kind == "inlineKeyboardButtonTypeBuy"
}

/// 按目标宽度排版整块键盘（不含光标处理）。
fn plan(ui: &Ui, buttons: &[Vec<InlineKeyboardButton>], inner: f32) -> Plan {
    let mut rows = Vec::new();
    let mut total = PAD_BOTTOM;
    for row in buttons {
        if row.is_empty() {
            continue;
        }
        let count = row.len();
        let width = ((inner - GAP * count.saturating_sub(1) as f32) / count as f32).max(MIN_BUTTON);
        let mut cells = Vec::with_capacity(count);
        let mut height = MIN_HEIGHT;
        for (index, button) in row.iter().enumerate() {
            let dimmed = crate::ui::pages::message::button_chip::is_disabled(&button.kind);
            let palette = theme::inline_button(&button.style);
            let (fill, hover, border, text) = if dimmed {
                let half = |color: Color32| color.gamma_multiply(0.5);
                (
                    half(palette.fill),
                    half(palette.hover),
                    half(palette.border),
                    half(palette.text),
                )
            } else {
                (palette.fill, palette.hover, palette.border, palette.text)
            };
            let icon = (button.icon_custom_emoji_id > 0).then_some(button.icon_custom_emoji_id);
            let icon_w = if icon.is_some() { ICON + ICON_GAP } else { 0.0 };
            let buy = is_buy(button);
            let right = if buy { BUY_PAD_RIGHT } else { BUTTON_PAD_X };
            let label_w = (width - BUTTON_PAD_X - right - icon_w - BORDER * 2.0).max(FONT_SIZE);
            let label = layout_label(ui, &button.text, label_w, text);
            height = height.max(label.size().y + BUTTON_PAD_Y * 2.0 + BORDER * 2.0);
            cells.push(Cell {
                label,
                icon,
                buy,
                fill,
                hover,
                border,
                text,
                dimmed,
                index,
            });
        }
        total += height;
        if !rows.is_empty() {
            total += GAP;
        }
        rows.push(PlannedRow {
            cells,
            height,
            width,
        });
    }
    if rows.is_empty() {
        total = 0.0;
    }
    Plan {
        rows,
        height: total,
    }
}

/// 画整块键盘并派发点击事件，返回占用矩形（`None` = 没有按钮）。
///
/// 位置规则保持一致：
/// - 顶边 = 上一次绘制内容的底边 + 1pt；
/// - 宽度 = 当前可用宽度（消息列宽），左右各留 2pt；
/// - 探测（sizing pass）时只占 `natural_width`，让外层探针量出「气泡 / 键盘谁更宽」。
pub fn draw(ui: &mut Ui, msg: &crate::store::message::MessageView) -> Option<Rect> {
    if msg.inline_keyboard.is_empty() {
        return None;
    }
    let available = ui.available_rect_before_wrap();
    let width = available.width();
    if !width.is_finite() || width <= 1.0 {
        return None;
    }
    let sizing = ui.is_sizing_pass();
    // 探测阶段按自然宽度占位（否则所有带键盘的消息都会被撑满列宽）；
    // 正式绘制时铺满列宽。
    let target = if sizing {
        natural_width_of(ui, &msg.inline_keyboard).min(width)
    } else {
        width
    };
    let inner = (target - PAD_X * 2.0).max(MIN_BUTTON);
    let plan = plan(ui, &msg.inline_keyboard, inner);
    if plan.rows.is_empty() {
        return None;
    }
    let top = ui.min_rect().bottom().max(available.top()) + TOP_GAP;
    // 水平位置按父布局对齐：出站消息的列是 Align::Max（键盘贴右）。
    let left = match ui.layout().horizontal_align() {
        Align::Max => (available.right() - target).max(available.left()),
        _ => available.left(),
    };
    let rect = Rect::from_min_size(Pos2::new(left, top), Vec2::new(target, plan.height));

    let clicked = paint(ui, &plan, rect, msg.id);
    ui.advance_cursor_after_rect(Rect::from_min_size(
        Pos2::new(available.left(), top),
        Vec2::new(target, plan.height),
    ));
    if let Some((row, index)) = clicked {
        if let Some(button) = msg
            .inline_keyboard
            .iter()
            .filter(|row| !row.is_empty())
            .nth(row)
            .and_then(|row| row.get(index))
        {
            crate::ui::pages::message::emit_message_event(
                ui.ctx(),
                crate::ui::pages::message::MessageUiEvent::InlineKeyboard {
                    message_id: msg.id,
                    button: button.clone(),
                },
            );
        }
    }
    Some(rect)
}

/// 画按钮本体（底色 / 描边 / 图标 / 标签 / Buy 角标），返回被点击的 (行, 列)。
fn paint(ui: &Ui, plan: &Plan, rect: Rect, message_id: i64) -> Option<(usize, usize)> {
    let painter = ui.painter();
    let mut clicked = None;
    let mut y = rect.top();
    for (row_index, row) in plan.rows.iter().enumerate() {
        let mut x = rect.left() + PAD_X;
        for cell in &row.cells {
            let button = Rect::from_min_size(Pos2::new(x, y), Vec2::new(row.width, row.height));
            let sense = if cell.dimmed {
                Sense::hover()
            } else {
                Sense::click()
            };
            let response = ui.interact(
                button,
                ui.scope_id()
                    .with(("inline-keyboard", message_id, row_index, cell.index)),
                sense,
            );
            let hovered = response.hovered() && !cell.dimmed;
            let fill = if hovered { cell.hover } else { cell.fill };
            painter.rect(
                button,
                CornerRadius::same(RADIUS),
                fill,
                Stroke::new(BORDER, cell.border),
                StrokeKind::Inside,
            );

            let content_left = button.left() + BUTTON_PAD_X;
            let content_right = button.right()
                - if cell.buy {
                    BUY_PAD_RIGHT
                } else {
                    BUTTON_PAD_X
                };
            let content_w = (content_right - content_left).max(1.0);
            let icon_w = if cell.icon.is_some() {
                ICON + ICON_GAP
            } else {
                0.0
            };
            let label_w = cell.label.size().x.min((content_w - icon_w).max(1.0));
            let group_w = icon_w + label_w;
            let group_left = content_left + ((content_w - group_w) * 0.5).max(0.0);
            let center_y = button.center().y;
            if let Some(id) = cell.icon {
                let icon_rect = Rect::from_center_size(
                    Pos2::new(group_left + ICON * 0.5, center_y),
                    Vec2::splat(ICON),
                );
                if !emoji::paint_cached(ui, id, icon_rect) {
                    sticker::paint_placeholder(ui, icon_rect, None);
                }
            }
            let label_center = group_left + icon_w + label_w * 0.5;
            painter.galley(
                Pos2::new(label_center, center_y - cell.label.size().y * 0.5),
                cell.label.clone(),
                cell.text,
            );
            if cell.buy {
                let badge = Rect::from_min_size(
                    Pos2::new(button.right() - 6.0 - BUY_ICON, button.top() + 4.0),
                    Vec2::splat(BUY_ICON),
                );
                tgico::paint(ui, "card", badge, cell.text.gamma_multiply(0.8));
            }

            if hovered {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.clicked() && !cell.dimmed {
                clicked = Some((row_index, cell.index));
            }
            x += row.width + GAP;
        }
        y += row.height + GAP;
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::models::ButtonLabel;

    fn button(style: &str, kind: &str, text: &str) -> InlineKeyboardButton {
        InlineKeyboardButton {
            text: text.to_owned(),
            label: vec![ButtonLabel::Text(text.to_owned())],
            style: style.to_owned(),
            kind: kind.to_owned(),
            ..Default::default()
        }
    }

    fn with_ui(f: impl FnOnce(&mut Ui)) {
        let ctx = egui::Context::default();
        let mut f = Some(f);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            if let Some(f) = f.take() {
                f(ui);
            }
        });
        out.textures_delta.clear();
    }

    /// 键盘几何：等宽铺满、行内 / 行间 4pt、8pt 圆角、8×6 内边距。
    #[test]
    fn rows_are_equal_width_and_use_web_metrics() {
        assert_eq!(RADIUS, 8);
        assert_eq!(BUTTON_PAD_X, 8.0);
        assert_eq!(BUTTON_PAD_Y, 6.0);
        assert_eq!(GAP, 4.0);
        assert_eq!(FONT_SIZE, 14.0);
        with_ui(|ui| {
            let rows = vec![
                vec![button("", "inlineKeyboardButtonTypeCallback", "广告中心")],
                vec![
                    button("", "inlineKeyboardButtonTypeUrl", "我的钱包"),
                    button("", "inlineKeyboardButtonTypeCallback", "邀请赚钱"),
                ],
            ];
            let plan = plan(ui, &rows, 200.0);
            assert_eq!(plan.rows.len(), 2);
            // 单按钮行：铺满整行。
            assert!((plan.rows[0].width - 200.0).abs() < 0.01);
            // 两个按钮：等宽，中间留 4pt。
            let two = plan.rows[1].width;
            assert!((two - (200.0 - GAP) / 2.0).abs() < 0.01, "{two}");
            // 底部内缩 2 + 两行 + 行间距 4。
            let expected = PAD_BOTTOM + plan.rows[0].height + GAP + plan.rows[1].height;
            assert!((plan.height - expected).abs() < 0.01, "{}", plan.height);
        });
    }

    /// 默认按钮是 Telegram 原生灰（不是主题色淡底），Primary 是实心白字。
    #[test]
    fn palette_matches_web_native_colors() {
        let default = theme::inline_button("");
        assert_ne!(default.fill, theme::brand(), "默认键盘按钮不应跟主题色");
        assert!(default.fill.a() > 0, "默认按钮必须有底色");
        assert!(default.border.a() > 0, "默认按钮必须有描边");
        assert_eq!(
            default.text,
            theme::inline_button("buttonStyleDefault").text
        );

        let primary = theme::inline_button("buttonStylePrimary");
        assert_eq!(primary.text, Color32::WHITE);
        assert_eq!(primary.fill.a(), 255, "Primary 是实心");
        assert_eq!(primary.border, Color32::TRANSPARENT);

        for style in ["buttonStyleDanger", "buttonStyleSuccess"] {
            let palette = theme::inline_button(style);
            assert_eq!(palette.text, Color32::WHITE, "{style} 应是白字");
            assert_eq!(palette.fill.a(), 255, "{style} 应是实心");
        }
    }

    /// 自然宽度：同一行按钮的标签总宽 + 间距 + 左右内缩。
    #[test]
    fn natural_width_grows_with_labels() {
        with_ui(|ui| {
            let short = vec![vec![button("", "inlineKeyboardButtonTypeCallback", "好")]];
            let long = vec![vec![button(
                "",
                "inlineKeyboardButtonTypeCallback",
                "群组频道机器人",
            )]];
            let a = natural_width_of(ui, &short);
            let b = natural_width_of(ui, &long);
            assert!(b > a, "{b} 应大于 {a}");
            // 两个按钮的自然宽 = 各自 + 4pt 间距。
            let two = vec![vec![
                button("", "inlineKeyboardButtonTypeCallback", "好"),
                button("", "inlineKeyboardButtonTypeCallback", "好"),
            ]];
            let single = natural_width_of(ui, &short);
            let paired = natural_width_of(ui, &two);
            let one_button = single - PAD_X * 2.0;
            assert!((paired - (one_button * 2.0 + GAP + PAD_X * 2.0)).abs() < 0.5);
        });
    }

    /// 标签在按钮里居中换行（`whitespace-pre-wrap wrap-break-word text-center`）：
    /// 窄按钮下高度会涨，不会把整块键盘顶宽。
    #[test]
    fn long_label_wraps_inside_button() {
        with_ui(|ui| {
            let rows = vec![vec![button(
                "",
                "inlineKeyboardButtonTypeCallback",
                "一个非常非常非常长的按钮标签",
            )]];
            let narrow = plan(ui, &rows, 80.0);
            assert!(narrow.rows[0].height > MIN_HEIGHT, "应当换行变高");
            assert!(
                narrow.rows[0].cells[0].label.size().x <= 80.0,
                "标签不应超出按钮宽度"
            );
            let wide = plan(ui, &rows, 600.0);
            assert!(
                (wide.rows[0].height - MIN_HEIGHT).abs() < 0.01,
                "宽按钮单行"
            );
        });
    }

    /// Disabled 按钮整块 50% 透明。
    #[test]
    fn disabled_buttons_are_half_transparent() {
        with_ui(|ui| {
            let rows = vec![vec![button(
                "",
                "inlineKeyboardButtonTypeDisabled",
                "已禁用",
            )]];
            let plan = plan(ui, &rows, 200.0);
            let cell = &plan.rows[0].cells[0];
            assert!(cell.dimmed);
            let normal = theme::inline_button("");
            assert!(cell.fill.a() < normal.fill.a());
            assert!(cell.text.a() < normal.text.a());
        });
    }

    /// Buy 按钮：额外右内边距+ 右上角信用卡角标。
    #[test]
    fn buy_button_reserves_corner_badge() {
        with_ui(|ui| {
            let plain = button("", "inlineKeyboardButtonTypeCallback", "购买");
            let buy = button("", "inlineKeyboardButtonTypeBuy", "购买");
            assert!(natural_button_width(ui, &buy) > natural_button_width(ui, &plain));
            let plan = plan(ui, &[vec![buy]], 200.0);
            assert!(plan.rows[0].cells[0].buy);
        });
    }

    /// 没有按钮时不占空间。
    #[test]
    fn empty_keyboard_draws_nothing() {
        with_ui(|ui| {
            let plan = plan(ui, &[], 200.0);
            assert!(plan.rows.is_empty());
            assert_eq!(plan.height, 0.0);
        });
    }
}
