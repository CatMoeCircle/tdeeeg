//! 聊天底部「加入频道 / 静音」胶囊条。
//!
//! 两个浮层（居中胶囊 + 右侧小圆按钮），几何（pt）：
//!
//! - 底栏：上下左右 20pt 内边距，总高 20 + 48 + 20 = 88pt；
//! - 胶囊：高 48 / 最小宽 128 / 左右内距 20 / 圆角 24 / 字号 14 半粗；
//!   底色白 70%（深色深灰 70%）、1pt 边框、阴影；
//!   文字走主题品牌色，禁用时整块 alpha 0.6；
//! - 小圆按钮：48×48、圆角 24、图标 20×20、与胶囊间距 12。
//!
//! 只读栏的小圆按钮：这里放「频道私聊 / 讨论组」，更有信息量（礼物流程
//! 本客户端未接入，先不露空按钮）。
//!
//! 本模块只画、只返回动作；业务状态（成员身份、静音、加入中）由 App 持有。

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;

/// 底栏总高（pt）：上下内距 20 + 胶囊高 48 + 上下内距 20。
pub const BAR_HEIGHT: f32 = 88.0;
const PAD: f32 = 20.0;
const PILL_H: f32 = 48.0;
const PILL_MIN_W: f32 = 128.0;
const PILL_PAD_X: f32 = 20.0;
const PILL_RADIUS: f32 = 24.0;
const FONT: f32 = 14.0;
const SIDE: f32 = 48.0;
const GAP: f32 = 12.0;
const ICON: f32 = 20.0;

/// 底栏中间胶囊的内容与可点性。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BarCenter {
    /// 可点的动作胶囊（加入 / 静音）。
    Action { label: String, action: PillAction },
    /// 请求进行中：胶囊里画 20pt 转圈 + 文案，不可点。
    Progress { label: String },
    /// 只读说明（已提交申请 / 被封禁 / 被限制发言），不可点。
    Info { text: String },
}

impl BarCenter {
    fn clickable(&self) -> bool {
        matches!(self, BarCenter::Action { .. })
    }
}

/// 胶囊被点时对应的业务动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillAction {
    Join,
    ToggleMute,
    /// 被封禁 / 无法加入
    DeleteChat,
    /// 解除对私聊 / 机器人的屏蔽
    Unblock,
}

/// 底栏两侧的快捷按钮。
///
/// 只保留「发送私信」：本客户端没接入礼物。
/// 「查看讨论」先移出底栏（入口待定），所以这里只剩一个圆钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SideAction {
    /// 频道私聊（气泡 + 省略号）。
    DirectMessages,
}

impl SideAction {
    fn icon(self) -> Icon {
        match self {
            SideAction::DirectMessages => Icon::MessageCircleMore,
        }
    }

    fn tooltip(self) -> String {
        match self {
            SideAction::DirectMessages => crate::i18n::tr("SendDirectMessage", "发送私信"),
        }
    }
}

/// 一帧的底栏数据（App 每帧按成员状态投影）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarData {
    pub center: BarCenter,
    pub sides: Vec<SideAction>,
}

/// 底栏上的点击结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarAction {
    Pill(PillAction),
    Side(SideAction),
}

/// 底栏高度：有底栏 88pt，没有 0（App 用它给消息区留白）。
pub fn height(data: &Option<BarData>) -> f32 {
    if data.is_some() {
        BAR_HEIGHT
    } else {
        0.0
    }
}

/// 画底栏，返回被点的动作。
pub fn bar(ui: &mut Ui, data: &BarData) -> Option<BarAction> {
    let avail = ui.available_rect_before_wrap();
    // 消息区右侧留 4pt 缝（CONTENT_GAP）：底栏也跟着收进来，胶囊不会顶到窗口边。
    let right = avail
        .right()
        .min(ui.clip_rect().right())
        .min(ui.max_rect().right());
    let band = Rect::from_min_size(
        Pos2::new(avail.left(), avail.bottom() - BAR_HEIGHT),
        Vec2::new((right - avail.left()).max(1.0), BAR_HEIGHT),
    );
    ui.allocate_rect(band, Sense::hover());

    // 胶囊按文字实际宽度，夹在 [128, 可用宽度 - 侧键] 之间。
    let side_w = if data.sides.is_empty() {
        0.0
    } else {
        data.sides.len() as f32 * SIDE + data.sides.len() as f32 * GAP
    };
    let text = center_text(&data.center);
    let text_w = measure(ui, &text, FONT);
    let max_pill_w = (band.width() - PAD * 2.0 - side_w).max(PILL_MIN_W);
    // 说明型文案（被封禁 / 被限制）最多 560pt（这里单行截断），
    // 否则一条长句会把胶囊拉满整行。
    let info_cap = if matches!(data.center, BarCenter::Info { .. }) {
        560.0
    } else {
        f32::INFINITY
    };
    let pill_w = (text_w + PILL_PAD_X * 2.0).clamp(PILL_MIN_W, max_pill_w.min(info_cap));
    let total_w = pill_w + side_w;
    let mut x = band.center().x - total_w / 2.0;
    let y = band.center().y - PILL_H / 2.0;

    let pill = Rect::from_min_size(Pos2::new(x, y), Vec2::new(pill_w, PILL_H));
    let mut action = None;
    let clickable = data.center.clickable();
    let response = ui.interact(pill, ui.scope_id().with("membership_pill"), Sense::click());
    let hovered = clickable && response.hovered();
    paint_pill(ui, pill, hovered);
    match &data.center {
        BarCenter::Action {
            label,
            action: pill_action,
        } => {
            let color = if response.is_pointer_button_down_on() {
                theme::accent()
            } else {
                brand_text()
            };
            paint_center_text(ui, pill, label, color, FONT, PILL_PAD_X);
            if clickable && response.clicked() {
                action = Some(BarAction::Pill(*pill_action));
            }
        }
        BarCenter::Progress { label } => {
            let spinner = Rect::from_center_size(
                Pos2::new(pill.left() + PILL_PAD_X + 10.0, pill.center().y),
                Vec2::splat(20.0),
            );
            widgets::spinner_at(ui, spinner);
            let text_rect = Rect::from_min_max(
                Pos2::new(pill.left() + PILL_PAD_X + 28.0, pill.top()),
                Pos2::new(pill.right() - PILL_PAD_X, pill.bottom()),
            );
            paint_text_centered(ui, text_rect, label, theme::text_muted(), FONT);
        }
        BarCenter::Info { text } => {
            paint_center_text(ui, pill, text, theme::text_muted(), FONT, PILL_PAD_X);
        }
    }
    x = pill.right() + GAP;
    for side in &data.sides {
        let rect = Rect::from_min_size(Pos2::new(x, y), Vec2::splat(SIDE));
        let response = ui.interact(
            rect,
            ui.scope_id().with(("membership_side", *side)),
            Sense::click(),
        );
        let hovered = response.hovered() || response.is_pointer_button_down_on();
        paint_pill(ui, rect, hovered);
        icons::paint(
            ui,
            side.icon(),
            Rect::from_center_size(rect.center(), Vec2::splat(ICON)),
            brand_text(),
        );
        if response.clicked() && action.is_none() {
            action = Some(BarAction::Side(*side));
        }
        response.on_hover_text(side.tooltip());
        x += SIDE + GAP;
    }
    action
}

fn center_text(center: &BarCenter) -> String {
    match center {
        BarCenter::Action { label, .. }
        | BarCenter::Progress { label }
        | BarCenter::Info { text: label } => label.clone(),
    }
}

/// 品牌色文字：浅色主题用品牌色本身，深色主题提亮一档（对应关系由
/// `theme::brand()` 内部按亮度处理）。
fn brand_text() -> Color32 {
    theme::brand()
}

/// 半透明胶囊底：直接复用输入条同款「卡片玻璃」。
fn paint_pill(ui: &Ui, rect: Rect, hovered: bool) {
    let radius = CornerRadius::same(PILL_RADIUS as u8);
    widgets::glass_shadow(ui, rect, radius);
    let fill = if hovered {
        theme::glass_surface_active()
    } else {
        theme::composer_surface()
    };
    ui.painter().rect(
        rect,
        radius,
        fill,
        Stroke::new(1.0, border()),
        egui::StrokeKind::Inside,
    );
}

fn border() -> Color32 {
    // 取主题分隔线再压一半透明度。
    let divider = theme::divider();
    Color32::from_rgba_unmultiplied(divider.r(), divider.g(), divider.b(), 128)
}

fn measure(ui: &Ui, text: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            egui::FontId::proportional(size),
            theme::text_primary(),
        )
        .size()
        .x
}

fn paint_center_text(ui: &Ui, pill: Rect, text: &str, color: Color32, size: f32, pad: f32) {
    let text = crate::i18n::tr_own(text);
    let max_w = (pill.width() - pad * 2.0).max(1.0);
    let text = elide(ui, &text, size, max_w);
    let (width, height) = measure_box(ui, &text, size);
    widgets::text(
        ui,
        Pos2::new(
            pill.center().x - width / 2.0,
            pill.center().y - height / 2.0,
        ),
        &text,
        size,
        color,
    );
}

fn paint_text_centered(ui: &Ui, rect: Rect, text: &str, color: Color32, size: f32) {
    let text = crate::i18n::tr_own(text);
    let (width, height) = measure_box(ui, &text, size);
    widgets::text(
        ui,
        Pos2::new(
            rect.center().x - width / 2.0,
            rect.center().y - height / 2.0,
        ),
        &text,
        size,
        color,
    );
}

fn measure_box(ui: &Ui, text: &str, size: f32) -> (f32, f32) {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(size),
        theme::text_primary(),
    );
    (galley.size().x, galley.size().y)
}

/// 单行超宽时按字符截断加省略号（这里居中换行；
/// 底栏固定 88pt 高，换行会顶到消息区，所以这里选择截断）。
fn elide(ui: &Ui, text: &str, size: f32, max_w: f32) -> String {
    if measure(ui, text, size) <= max_w {
        return text.to_owned();
    }
    let mut out = String::new();
    for ch in text.chars() {
        let mut next = out.clone();
        next.push(ch);
        next.push('…');
        if measure(ui, &next, size) > max_w {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_follows_data() {
        let data = BarData {
            center: BarCenter::Action {
                label: "JOIN".to_owned(),
                action: PillAction::Join,
            },
            sides: vec![SideAction::DirectMessages],
        };
        assert_eq!(height(&Some(data)), 88.0);
        assert_eq!(height(&None), 0.0);
    }

    #[test]
    fn only_action_centers_are_clickable() {
        assert!(BarCenter::Action {
            label: "JOIN".to_owned(),
            action: PillAction::Join,
        }
        .clickable());
        assert!(!BarCenter::Progress {
            label: "Loading…".to_owned()
        }
        .clickable());
        assert!(!BarCenter::Info {
            text: "JOIN REQUEST SENT".to_owned()
        }
        .clickable());
    }
}
