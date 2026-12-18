//! 钱包页的收款 / 转账按钮（48pt 两条）。
//!
//! 卡面本身在 `crate::ui::components::wallet_card`（资料页大卡与钱包页共用一份实现），
//! 这里只剩卡片下方那一排操作按钮和它用到的 QR 图形。

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::theme;
use crate::ui::components::diamond;

/// QR 图形（menu/qr_code 图标：三个定位角 + 中心码点），颜色 #737373。
fn paint_qr_glyph(painter: &egui::Painter, area: Rect, color: Color32) {
    let side = area.width().min(area.height()) * 0.52;
    let rect = Rect::from_center_size(area.center(), Vec2::splat(side));
    let u = rect.width() / 12.0;
    let ink = color;
    for (cx, cy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)] {
        let finder = Rect::from_min_size(
            Pos2::new(rect.left() + cx * 7.0 * u, rect.top() + cy * 7.0 * u),
            Vec2::splat(5.0 * u),
        );
        painter.rect_stroke(
            finder,
            u * 0.6,
            Stroke::new(u * 0.8, ink),
            StrokeKind::Inside,
        );
        painter.rect_filled(finder.shrink(u * 1.7), u * 0.3, ink);
    }
    for (x, y) in [
        (7.0, 0.0),
        (9.0, 0.0),
        (11.0, 0.0),
        (0.0, 7.0),
        (2.0, 7.0),
        (4.0, 7.0),
        (7.0, 7.0),
        (9.0, 7.0),
        (11.0, 9.0),
        (7.0, 9.0),
        (9.0, 11.0),
        (0.0, 9.0),
    ] {
        painter.rect_filled(
            Rect::from_min_size(
                Pos2::new(rect.left() + x * u, rect.top() + y * u),
                Vec2::splat(u * 0.9),
            ),
            u * 0.2,
            ink,
        );
    }
}

/// 钱包页 48pt 操作按钮：收款（品牌实心 + QR 图标）/ 转账（玻璃底 + Gram 钻石）。
pub(super) fn wallet_action(ui: &mut Ui, rect: Rect, label: &str, receive: bool) -> bool {
    let resp = ui.interact(
        rect,
        ui.scope_id().with(("wallet_action", label)),
        Sense::click(),
    );
    let fill = if receive {
        if resp.hovered() {
            theme::blend(theme::brand(), Color32::WHITE, 0.12)
        } else {
            theme::brand()
        }
    } else if resp.hovered() {
        theme::list_hover()
    } else {
        theme::glass_surface()
    };
    ui.painter().rect_filled(rect, 12.0, fill);
    if !receive {
        ui.painter().rect_stroke(
            rect,
            12.0,
            Stroke::new(1.0, theme::divider()),
            StrokeKind::Inside,
        );
    }
    let color = if receive {
        theme::on_brand()
    } else {
        theme::text_primary()
    };
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(14.0), color);
    let icon_w = 26.0;
    let total = g.size().x + icon_w;
    let x = rect.center().x - total * 0.5;
    let icon_center = Pos2::new(x + 10.0, rect.center().y);
    if receive {
        // QrCodeIcon（Lucide qr-code）：本文件已有 QR 图形，直接复用
        paint_qr_glyph(
            ui.painter(),
            Rect::from_center_size(icon_center, Vec2::splat(32.0)),
            color,
        );
    } else {
        // TgGramColoredIcon：用项目已有的 Gram 钻石贴图
        diamond::paint(
            ui.painter(),
            ui.ctx(),
            diamond::DiamondForm::Cool,
            Rect::from_center_size(icon_center, diamond::size_for_width(20.0)),
        );
    }
    ui.painter().galley(
        Pos2::new(x + icon_w, rect.center().y - g.size().y * 0.5),
        g,
        color,
    );
    resp.clicked()
}
