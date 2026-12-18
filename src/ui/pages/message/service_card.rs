//! 服务消息卡片的共用几何与控件。
//!
//! 「设置新壁纸」和「更换头像」共用同一种方卡：
//! 96pt 圆形预览、居中 12pt 文案、底部半透明胶囊按钮。两处必须共用同一套尺寸，
//! 否则同一屏里的两张服务卡会出现圆角 / 间距 / 按钮高度漂移。

use eframe::egui::{self, Color32, CornerRadius, Id, Rect, Response, Sense, Ui, Vec2};

use crate::theme;

/// 卡片边长 208。
pub(super) const CARD: f32 = 208.0;
/// 圆形预览边长 96。
pub(super) const PREVIEW: f32 = 96.0;
/// 卡片圆角 16。
const CARD_RADIUS: u8 = 16;
/// 卡片内距 16。
const CARD_PAD: f32 = 16.0;
/// 元素间距 8。
const GAP: f32 = 8.0;
/// 文案字号 12。
const TEXT_SIZE: f32 = 12.0;
/// 按钮字号 12。
const BUTTON_SIZE: f32 = 12.0;
/// 按钮胶囊高 24。
const BUTTON_H: f32 = 24.0;
/// 按钮左右内距 16。
const BUTTON_PAD: f32 = 16.0;

/// 已经分配好的卡片矩形与缩放系数。
pub(super) struct CardFrame {
    pub rect: Rect,
    scale: f32,
}

impl CardFrame {
    /// 分配方卡并铺 `msg-notice-surface` 卡面。
    pub(super) fn begin(ui: &mut Ui) -> Self {
        let width = CARD.min(ui.available_width().max(1.0));
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(width), Sense::hover());
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(CARD_RADIUS),
            theme::notice_surface(),
        );
        Self {
            rect,
            scale: width / CARD,
        }
    }

    /// 卡片内容区的顶边（含 16pt 内距）。
    pub(super) fn content_top(&self) -> f32 {
        self.rect.top() + CARD_PAD * self.scale
    }

    /// 当前卡片相对 208pt 基准的缩放系数。
    pub(super) fn scale(&self) -> f32 {
        self.scale
    }

    /// 圆形预览矩形；调用方在绘制后自行加 [Self::gap]。
    pub(super) fn preview(&self, y: f32, side: f32) -> Rect {
        Rect::from_center_size(
            egui::pos2(self.rect.center().x, y + side * 0.5),
            Vec2::splat(side),
        )
    }

    /// 元素间距（已按卡片缩放）。
    pub(super) fn gap(&self) -> f32 {
        GAP * self.scale
    }

    /// 画居中文案，返回文案下方的 y（已加间距）。
    pub(super) fn paint_text(&self, ui: &Ui, y: f32, text: &str) -> f32 {
        let painter = ui.painter();
        let galley = painter.layout(
            text.to_owned(),
            egui::FontId::proportional(TEXT_SIZE * self.scale.max(0.85)),
            theme::text_muted(),
            self.rect.width() - CARD_PAD * 2.0 * self.scale,
        );
        painter.galley(
            egui::pos2(self.rect.center().x - galley.size().x * 0.5, y),
            galley.clone(),
            theme::text_muted(),
        );
        y + galley.size().y + self.gap()
    }

    /// 画底部胶囊按钮；点击判定交给调用方。
    pub(super) fn paint_button(&self, ui: &mut Ui, y: f32, label: &str, id: Id) -> Response {
        let galley = ui.painter().layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(BUTTON_SIZE * self.scale.max(0.85)),
            theme::text_primary(),
        );
        let width = galley.size().x + BUTTON_PAD * 2.0 * self.scale;
        let height = BUTTON_H * self.scale;
        let rect = Rect::from_center_size(
            egui::pos2(self.rect.center().x, y + height * 0.5),
            Vec2::new(width, height),
        );
        let response = ui.interact(rect, id, Sense::click());
        // 浅色白 50% / 深色白 15%。
        let base = if theme::is_dark() {
            Color32::from_white_alpha(38)
        } else {
            Color32::from_white_alpha(128)
        };
        let fill = if response.hovered() {
            theme::blend(base, Color32::WHITE, 0.25)
        } else {
            base
        };
        ui.painter().rect_filled(rect, height * 0.5, fill);
        ui.painter().galley(
            egui::pos2(
                rect.center().x - galley.size().x * 0.5,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            theme::text_primary(),
        );
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        response
    }
}
