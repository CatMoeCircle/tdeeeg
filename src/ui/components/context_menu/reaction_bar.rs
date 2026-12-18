//! 消息右键菜单**上方**的快捷回应胶囊。
//!
//! 它不属于菜单面板：独立浮在菜单上方、圆角胶囊、大号 emoji，右端一个圆形展开按钮；
//! 菜单从胶囊下方展开，两者一起移动 / 一起消失。
//!
//! ```text
//!   ┌──────────────────────────────────────┐
//!   │  ❤️  👎  🔥  ✌️  👍  🥰  👏   ( ⌄ ) │  ← 胶囊（独立 Area）
//!   └──────────────────────────────────────┘
//!            ┌───────────────────────┐
//!            │  回应                  │  ← 菜单面板
//!            │  回复                  │
//!            └───────────────────────┘
//! ```
//!
//! 尺寸：胶囊高 44、emoji 26、圆角取半高、格宽 44、
//! 展开按钮是一个 36 的圆形。整个胶囊与菜单面板同宽（不超过它），
//! 由调用方把面板矩形传进来做对齐。

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Id, Order, Rect, Sense, Stroke, Vec2,
};

use super::ReactionRow;
use crate::theme;

/// 胶囊高度（逻辑点）。
///
/// 与菜单行高（32pt）的比例：胶囊约 1.3 行高。
/// 总高保持 44pt，避免顶部回应区压过菜单主体。
pub const BAR_H: f32 = 44.0;
/// 单个 emoji 格的宽度（emoji 之间的间距）。
///
/// 格宽固定 46pt，emoji 之间保留间距，胶囊宽度由内容决定。
const CELL_W: f32 = 40.0;
/// emoji 字号（比菜单文字明显更大）。
pub const EMOJI_SIZE: f32 = 26.0;
/// 胶囊与菜单面板之间的垂直间隙。
pub const GAP: f32 = 6.0;
/// 展开按钮的圆形直径。
pub const MORE_SIZE: f32 = 30.0;
/// 胶囊左右内边距。
const PAD_X: f32 = 8.0;
/// 胶囊与 emoji 区之间的间距（展开按钮前）。
const MORE_GAP: f32 = 4.0;

/// 一帧胶囊的绘制结果。
#[derive(Debug, Clone, Copy)]
pub struct BarOutput {
    /// 是否有 emoji / 展开按钮被点（调用方据此关闭菜单）。
    pub clicked: bool,
    /// 本帧胶囊占用的矩形（菜单要接在它下面）。
    pub rect: Rect,
}

/// 画胶囊。`menu_rect` 是这一帧菜单面板的矩形（用来对齐与决定向上/向下）。
///
/// 返回 None 表示没有回应栏可画（无权限 / 没有 emoji）。
pub fn show(
    ctx: &egui::Context,
    row: &ReactionRow,
    menu_rect: Rect,
    opacity: f32,
) -> Option<BarOutput> {
    let items = row.items.borrow().len();
    let has_more = row.more.borrow().is_some();
    let cells = items + usize::from(has_more);
    if cells == 0 {
        return None;
    }
    // 胶囊宽度**由内容决定**（而且是独立的浮层，不是菜单面板的一行）：
    // 胶囊明显比菜单宽、且在菜单上方水平居中。
    let more_w = if has_more { MORE_GAP + MORE_SIZE } else { 0.0 };
    let content_w = PAD_X * 2.0 + items as f32 * CELL_W + more_w;
    // 至少与菜单同宽，避免 emoji 少时胶囊比菜单窄一截显得突兀。
    let width = content_w.max(menu_rect.width());
    // 水平居中于菜单，并夹在视口内。
    let viewport = ctx.viewport_rect();
    let mut x = menu_rect.center().x - width * 0.5;
    x = x.clamp(
        viewport.left() + super::placement::SCREEN_MARGIN,
        (viewport.right() - super::placement::SCREEN_MARGIN - width)
            .max(viewport.left() + super::placement::SCREEN_MARGIN),
    );
    let rect = Rect::from_min_size(
        egui::pos2(x, menu_rect.top() - GAP - BAR_H),
        Vec2::new(width, BAR_H),
    );
    // 把胶囊矩形登记到 egui 的临时数据里：展开选择器时要**从胶囊位置长出来**
    // （morph 动画），宿主读它当动画起点。
    ctx.data_mut(|data| {
        data.insert_temp(Id::unique("tdeeeg-reaction-bar-rect"), rect);
    });
    let mut clicked = false;
    egui::Area::new(Id::unique("tdeeeg-reaction-bar"))
        // 必须压在菜单之上：菜单自带全屏点击层，同层时它会先吃掉胶囊上的点击
        // （实际：点「＋」只关掉菜单，选择器不打开）。
        .order(Order::Tooltip)
        .fixed_pos(rect.min)
        .interactable(true)
        .show(ctx, |ui| {
            let (panel, _) = ui.allocate_exact_size(rect.size(), Sense::hover());
            // 胶囊底板 + 描边（与菜单同一套卡片色，保证两个浮层看起来是一组）。
            ui.painter().rect_filled(
                panel,
                CornerRadius::same((BAR_H * 0.5) as u8),
                alpha(theme::glass_surface(), opacity),
            );
            ui.painter().rect_stroke(
                panel,
                CornerRadius::same((BAR_H * 0.5) as u8),
                Stroke::new(1.0, alpha(theme::divider(), opacity)),
                egui::StrokeKind::Inside,
            );
            let labels: Vec<String> = row
                .items
                .borrow()
                .iter()
                .map(|(emoji, _)| emoji.clone())
                .collect();
            // 内容整块水平居中（胶囊可能比内容宽），emoji 固定 46pt 一格。
            let offset = ((panel.width() - content_w) * 0.5).max(0.0);
            for (index, emoji) in labels.into_iter().enumerate() {
                let cell = Rect::from_min_size(
                    egui::pos2(
                        panel.left() + offset + PAD_X + CELL_W * index as f32,
                        panel.top(),
                    ),
                    Vec2::new(CELL_W, BAR_H),
                );
                let resp = ui.interact(
                    cell,
                    Id::unique(("tdeeeg-reaction-bar-emoji", index)),
                    Sense::click(),
                );
                if resp.hovered() {
                    ui.painter().rect_filled(
                        cell.shrink(2.0),
                        CornerRadius::same(16),
                        alpha(theme::hover_bg(), opacity),
                    );
                }
                // 优先画 TGS 动态 emoji；没就绪（尚未下载 / 非 TGS）时回退静态字形。
                let media = Rect::from_center_size(cell.center(), Vec2::splat(EMOJI_SIZE));
                let animated = row
                    .renderer
                    .as_ref()
                    .is_some_and(|render| render(ui, &emoji, media));
                if !animated {
                    ui.painter().text(
                        cell.center(),
                        Align2::CENTER_CENTER,
                        &emoji,
                        FontId::proportional(EMOJI_SIZE),
                        alpha(theme::text_primary(), opacity),
                    );
                }
                if resp.clicked() {
                    let action = row
                        .items
                        .borrow_mut()
                        .get_mut(index)
                        .and_then(|(_, action)| action.take());
                    if let Some(action) = action {
                        clicked = true;
                        action();
                    }
                }
            }
            if has_more {
                // 右端先隔出 emoji 区再加展开按钮，避免二者贴太近。
                let center = egui::pos2(
                    panel.left()
                        + offset
                        + PAD_X
                        + items as f32 * CELL_W
                        + MORE_GAP
                        + MORE_SIZE * 0.5,
                    panel.center().y,
                );
                let circle = Rect::from_center_size(center, Vec2::splat(MORE_SIZE));
                let resp = ui.interact(
                    circle,
                    Id::unique("tdeeeg-reaction-bar-more"),
                    Sense::click(),
                );
                let fill = if resp.hovered() {
                    theme::hover_bg()
                } else {
                    theme::divider()
                };
                ui.painter()
                    .circle_filled(circle.center(), MORE_SIZE * 0.5, alpha(fill, opacity));
                // 向下箭头（两条斜线），比字符「⌄」在任何字体下都稳定。
                let c = circle.center();
                let stroke = Stroke::new(1.8, alpha(theme::text_primary(), opacity));
                ui.painter().line_segment(
                    [egui::pos2(c.x - 5.0, c.y - 2.0), egui::pos2(c.x, c.y + 3.0)],
                    stroke,
                );
                ui.painter().line_segment(
                    [egui::pos2(c.x, c.y + 3.0), egui::pos2(c.x + 5.0, c.y - 2.0)],
                    stroke,
                );
                if resp.clicked() {
                    let more = row.more.borrow_mut().take();
                    if let Some(more) = more {
                        clicked = true;
                        more();
                    }
                }
            }
        });
    Some(BarOutput { clicked, rect })
}

fn alpha(color: Color32, opacity: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        ((color.a() as f32) * opacity.clamp(0.0, 1.0)).round() as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 无头跑一帧：`show` 里要画 emoji 文字，没有 `Context::run` 时 egui 还没有字体表。
    fn headless(ctx: &egui::Context, run: impl FnOnce()) {
        // run_ui 要 FnMut；这里把一次性闭包装进 Option，第一帧取走执行。
        let mut slot = Some(run);
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
            if let Some(run) = slot.take() {
                run();
            }
        });
        // 无头测试没有渲染后端：必须显式消费纹理增量，否则 epaint 在 Drop 里报错。
        output.textures_delta.clear();
    }

    fn row(count: usize) -> ReactionRow {
        ReactionRow::new(
            (0..count)
                .map(|index| (format!("e{index}"), Box::new(|| {}) as Box<dyn FnOnce()>))
                .collect(),
            Some(Box::new(|| {})),
        )
    }

    /// 胶囊必须画在菜单**上方**，且不与菜单重叠（间隙 = GAP）。
    #[test]
    fn bar_sits_above_the_menu_with_a_gap() {
        let ctx = egui::Context::default();
        let menu = Rect::from_min_size(egui::pos2(100.0, 300.0), Vec2::new(220.0, 200.0));
        let mut out = None;
        headless(&ctx, || {
            out = show(&ctx, &row(6), menu, 1.0);
        });
        let out = out.expect("有 emoji 时应画出胶囊");
        assert!((out.rect.bottom() - (menu.top() - GAP)).abs() < 0.01);
        // 胶囊宽度由内容决定，且不小于菜单（它通常比菜单更宽）。
        assert!(
            out.rect.width() + 0.01 >= menu.width(),
            "胶囊不应比菜单窄：{} vs {}",
            out.rect.width(),
            menu.width()
        );
        // 6 个 emoji + 展开按钮：46*6 + 36 + 间距 + 两侧内边距。
        assert!(out.rect.width() > menu.width(), "内容比菜单宽时应撑开胶囊");
        // 水平居中于菜单。
        assert!(
            (out.rect.center().x - menu.center().x).abs() < 1.0,
            "胶囊应水平居中于菜单"
        );
    }

    /// 没有 emoji 也没有展开按钮时不画（无权限场景）。
    #[test]
    fn empty_row_draws_nothing() {
        let ctx = egui::Context::default();
        let empty = ReactionRow::new(Vec::new(), None);
        let menu = Rect::from_min_size(egui::pos2(0.0, 300.0), Vec2::new(220.0, 200.0));
        let mut drawn = true;
        headless(&ctx, || {
            drawn = show(&ctx, &empty, menu, 1.0).is_some();
        });
        assert!(!drawn, "没有 emoji 时不画胶囊");
    }
}
