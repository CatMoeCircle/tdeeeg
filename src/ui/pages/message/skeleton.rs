//! 进入会话时的消息骨架屏。
//!
//! 8 行占位（每行 mb-4=16、气泡高 48、圆角 lg=8、宽 120+(n*17)%180），
//! 每 3 行一条自己的（右对齐、无头像、蓝底），其余他人（左对齐、32 头像 + mr-2、灰底）；
//! 整体 140ms 淡入，不是脉冲微光。

use eframe::egui::{self, CornerRadius, Rect, Ui, Vec2};

use crate::theme;

/// 首屏定位中、或首屏消息尚未返回时显示骨架；普通翻页不显示。
pub fn should_show(initial_pending: bool, messages_empty: bool, messages_loaded: bool) -> bool {
    initial_pending || (messages_empty && !messages_loaded)
}

fn row_count(height: f32) -> usize {
    if !height.is_finite() {
        return 0;
    }
    // 固定 8 行；视口不够时按 64pt 行距（48 气泡 + 16 间距）收敛。
    (((height - 16.0) / 64.0).ceil() as usize).clamp(1, 8)
}

/// 直接绘制在滚动区 inner_rect 上，不伪造 MessageView，也不污染 RowWindow。
pub fn paint(ui: &mut Ui, rect: Rect, _show_sender_name: bool) {
    if !ui.is_rect_visible(rect) || rect.width() < 80.0 {
        return;
    }
    let rows = row_count(rect.height());
    if rows == 0 {
        return;
    }
    let time = ui.input(|input| input.time) as f64;
    let alpha = fade_alpha(ui, time);
    let painter = ui.painter().clone();
    let row_h = 48.0;
    let gap = 16.0;
    let avatar = 32.0;
    let avatar_gap = 8.0;
    let inset = 14.0;
    let mut cursor = rect.bottom();
    for n in 1..=rows {
        let outgoing = n % 3 == 0;
        let width = 120.0 + (n as f32 * 17.0) % 180.0;
        let y = cursor - row_h;
        if y < rect.top() {
            break;
        }
        let left = if outgoing {
            rect.right() - inset - width
        } else {
            rect.left() + inset + avatar + avatar_gap
        };
        let bubble = Rect::from_min_size(egui::pos2(left, y), Vec2::new(width, row_h));
        let fill = if outgoing {
            let tint = if theme::is_dark() { 0.30 } else { 0.18 };
            theme::blend(theme::card_bg(), theme::brand(), tint)
        } else {
            theme::divider()
        };
        painter.rect_filled(bubble, CornerRadius::same(8), fill.gamma_multiply(alpha));
        if !outgoing {
            let avatar_rect =
                Rect::from_min_size(egui::pos2(rect.left() + inset, y), Vec2::splat(avatar));
            painter.circle_filled(
                avatar_rect.center(),
                avatar * 0.5,
                theme::divider().gamma_multiply(alpha),
            );
        }
        cursor = y - gap;
    }
    if alpha < 1.0 {
        ui.ctx()
            .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
    }
}

/// 140ms 淡入；间隔超过 0.5s 视为新一次进入，重新计时。
fn fade_alpha(ui: &Ui, time: f64) -> f32 {
    let id = egui::Id::unique("tdeeeg-message-skeleton-fade");
    let elapsed = ui.ctx().data_mut(|data| {
        let previous = data.get_temp::<(f64, f64)>(id);
        let start = match previous {
            Some((start, last)) if time - last <= 0.5 => start,
            _ => time,
        };
        data.insert_temp(id, (start, time));
        time - start
    });
    (elapsed / 0.14).clamp(0.0, 1.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_is_only_for_initial_empty_loading() {
        assert!(should_show(true, false, true));
        assert!(should_show(false, true, false));
        assert!(!should_show(false, true, true));
        assert!(!should_show(false, false, false));
    }

    #[test]
    fn row_count_is_bounded_and_finite() {
        assert_eq!(row_count(f32::NAN), 0);
        assert_eq!(row_count(20.0), 1);
        assert_eq!(row_count(120.0), 2);
        assert_eq!(row_count(10_000.0), 8);
    }

    #[test]
    fn skeleton_paints_rectangles_without_fake_message_text() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(760.0, 640.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    paint(ui, ui.available_rect_before_wrap(), true);
                });
            },
        );
        output.textures_delta.clear();
        let rectangles = output
            .shapes
            .iter()
            .filter(|shape| matches!(&shape.shape, egui::Shape::Rect(_)))
            .count();
        assert!(
            rectangles >= 8,
            "expected 8 message bubble placeholders, got {rectangles}"
        );
        assert!(!output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if !text.galley.job.text.is_empty())
        }));
    }
}
