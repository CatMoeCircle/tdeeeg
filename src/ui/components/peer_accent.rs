//! 对端强调色（peer accent）的回复块 / 名片表面绘制。
//!
//! 口径对齐 Unigram `MessageReply`：
//! - `BackgroundOverlay`：强调色 10% 透明圆角底（[`paint_surface`]）；
//! - `Pill` + `AccentDash`（`DashPath`）：左侧 3pt 竖条，主色打底、两色斜纹交替
//!   （[`paint_striped_bar_rounded`]）。
//!
//! 颜色全部从 [`crate::theme`] 的色板派生，本模块不写死任何 RGB。

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Ui};

use crate::theme;

/// 左侧强调竖条宽度（Unigram `Pill` 的 `Width="3"`）。
pub const BAR_WIDTH: f32 = 3.0;

/// 强调色覆盖层透明度（Unigram `BackgroundOverlay` 的 `Opacity="0.1"`）。
pub const SURFACE_OPACITY: f32 = 0.10;

/// Unigram `DashPath.StripeWidth`。
const STRIPE_WIDTH: f32 = 3.5;

/// 双色斜纹的周期（Unigram `DashPath` twin 模式 `height / 7.0`）。
const TWIN_PERIOD: f32 = 7.0;

/// 强调色约 10% 透明的圆角覆盖层（回复块 / 名片底）。
pub fn paint_surface(ui: &Ui, rect: Rect, radius: CornerRadius, accent: Option<u8>) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    ui.painter().rect_filled(rect, radius, surface_fill(accent));
}

/// 覆盖层颜色：强调主色 × 10% 透明度。
fn surface_fill(accent: Option<u8>) -> Color32 {
    theme::with_alpha(theme::peer_accent_color(accent), SURFACE_OPACITY)
}

/// 竖条三色（全部由 theme 派生）：
/// - 底：可读强调主色（[`theme::peer_accent_color`]）；
/// - 斜纹一：内置头像渐变另一端（浅色取亮端、深色取深端）；
/// - 斜纹二：主色向卡片底混合 35% 的柔和档。
fn bar_colors(accent: Option<u8>) -> (Color32, Color32, Color32) {
    let base = theme::peer_accent_color(accent);
    let stripe1 = match accent {
        Some(index) => {
            let (top, bottom) = theme::avatar_gradient(usize::from(index));
            if theme::is_dark() {
                bottom
            } else {
                top
            }
        }
        None => theme::blend(base, theme::card_bg(), 0.35),
    };
    let stripe2 = theme::blend(base, theme::card_bg(), 0.35);
    (base, stripe1, stripe2)
}

/// rect 左侧 3pt 竖条：强调主色打底，并按 Unigram `DashPath` 的 twin 几何
/// 叠两色斜纹（斜平行四边形，周期 21pt；全部裁剪在竖条内）。
///
/// 竖条左侧上下角跟随容器圆角：底填充取 `radius.nw / radius.sw` 圆角；
/// 斜纹裁剪在去掉上下圆角弧高的中段，不会从圆角外戳出（回复块 radius=4、
/// 名片 radius=12 都适用）。
pub fn paint_striped_bar_rounded(ui: &Ui, rect: Rect, radius: CornerRadius, accent: Option<u8>) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let width = BAR_WIDTH.min(rect.width());
    let bar = Rect::from_min_max(rect.min, Pos2::new(rect.left() + width, rect.bottom()));
    let clip = bar.intersect(ui.clip_rect());
    if clip.width() <= 0.0 || clip.height() <= 0.0 {
        return;
    }

    let (base, stripe1, stripe2) = bar_colors(accent);
    let painter = ui.painter().with_clip_rect(clip);
    let corners = CornerRadius {
        nw: radius.nw,
        sw: radius.sw,
        ..CornerRadius::ZERO
    };
    painter.rect_filled(bar, corners, base);

    // 斜纹只铺在左侧直边段（上下各让出圆角弧高），圆角处保留主色圆角收口。
    let straight = Rect::from_min_max(
        Pos2::new(bar.left(), bar.top() + f32::from(radius.nw)),
        Pos2::new(bar.right(), bar.bottom() - f32::from(radius.sw)),
    );
    let stripe_clip = clip.intersect(straight);
    if stripe_clip.width() <= 0.0 || stripe_clip.height() <= 0.0 {
        return;
    }
    let painter = ui.painter().with_clip_rect(stripe_clip);

    let (first, second) = twin_stripe_polygons(bar.height());
    let translate = |p: Pos2| Pos2::new(bar.left() + p.x, bar.top() + p.y);
    // 绘制顺序同 Unigram `DashPath.EnsureVisual`：先加 Shape1（stripe1），后加 Shape2
    // （stripe2）。两组在 [14, 17.5] 竖向重叠，后画的 stripe2 盖在上面。
    for polygon in &first {
        let points = polygon.iter().map(|p| translate(*p)).collect();
        painter.add(egui::Shape::convex_polygon(
            points,
            stripe1,
            egui::Stroke::NONE,
        ));
    }
    for polygon in &second {
        let points = polygon.iter().map(|p| translate(*p)).collect();
        painter.add(egui::Shape::convex_polygon(
            points,
            stripe2,
            egui::Stroke::NONE,
        ));
    }
}

/// Unigram `DashPath.CreateTwinGeometry` 的纯几何移植：
/// 返回 `(stripe1, stripe2)` 两组斜平行四边形，坐标相对竖条左上角。
///
/// 原文：`w = h = StripeWidth(3.5)`，重复次数 `count = ceil(height / 7.0)`，
/// 每次 `y += (w + h) * 3 = 21`；stripe1（Shape1）整体偏移 `w * 4`、stripe2（Shape2）
/// 整体偏移 `w * 2`。两组形状覆盖层相同，所以列表长度一致。
fn twin_stripe_polygons(height: f32) -> (Vec<[Pos2; 4]>, Vec<[Pos2; 4]>) {
    let w = STRIPE_WIDTH;
    let h = STRIPE_WIDTH;
    let mut first = Vec::new();
    let mut second = Vec::new();
    if !(height > 0.0) {
        return (first, second);
    }
    let count = (height / TWIN_PERIOD).ceil() as i32;
    let mut y = 0.0_f32;
    for _ in 0..=(count / 2) {
        let quad = [
            Pos2::new(w, y),
            Pos2::new(w, y + w + h),
            Pos2::new(0.0, y + w + h + w),
            Pos2::new(0.0, y + w),
        ];
        let shifted = |dy: f32| quad.map(|p| Pos2::new(p.x, p.y + dy));
        first.push(shifted(w * 4.0));
        second.push(shifted(w * 2.0));
        y += (w + h) * 3.0;
    }
    (first, second)
}
