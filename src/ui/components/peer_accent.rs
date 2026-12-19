//! 对端强调色（peer accent）的回复块 / 名片表面绘制。
//!
//! 口径对齐 Unigram `MessageReply`：
//! - `BackgroundOverlay`：强调色 10% 透明圆角底（[`paint_surface`]）；
//! - `Pill` + `AccentDash`（`DashPath`）：左侧 3pt 竖条，主色打底、两色斜纹交替
//!   （[`paint_striped_bar`]）。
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
/// 竖条两角为直角；容器带圆角时改用 [`paint_striped_bar_rounded`]，避免方角戳出。
pub fn paint_striped_bar(ui: &Ui, rect: Rect, accent: Option<u8>) {
    paint_striped_bar_rounded(ui, rect, CornerRadius::ZERO, accent);
}

/// 同 [`paint_striped_bar`]，但让竖条左侧上下角跟随容器圆角：
/// 底填充取 `radius.nw / radius.sw` 圆角；斜纹裁剪在去掉上下圆角弧高的中段，
/// 不会从圆角外戳出（回复块 radius=4、名片 radius=12 都适用）。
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

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{RawInput, Shape, Vec2};

    fn screen_input() -> RawInput {
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(480.0, 320.0))),
            ..Default::default()
        }
    }

    /// `paint_surface`：圆角矩形，填充 = 对端强调主色 × 约 10% 透明度。
    #[test]
    fn paint_surface_uses_theme_accent_at_about_ten_percent() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::new(12.0, 20.0), Vec2::new(180.0, 44.0));
        let radius = CornerRadius::same(4);
        for accent in [None, Some(0), Some(5), Some(200)] {
            let mut output = ctx.run_ui(screen_input(), |ui| {
                paint_surface(ui, rect, radius, accent);
            });
            let found = output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    Shape::Rect(shape) if shape.rect == rect => {
                        Some((shape.fill, shape.corner_radius))
                    }
                    _ => None,
                });
            let (fill, corners) = found.expect("paint_surface 必须画出一个圆角矩形");
            assert_eq!(corners, radius, "圆角必须透传");
            let expected = theme::with_alpha(theme::peer_accent_color(accent), 0.10);
            assert_eq!(
                fill, expected,
                "accent={accent:?} 填充应来自 theme 强调色 × 10%"
            );
            let alpha = fill.to_srgba_unmultiplied()[3];
            assert!(
                (25..=26).contains(&alpha),
                "accent={accent:?} 覆盖层应约 10% 透明，实际 alpha={alpha}"
            );
            output.textures_delta.clear();
        }
    }

    /// 空 / 非法矩形不得产生任何绘制。
    #[test]
    fn empty_rects_paint_nothing() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(screen_input(), |ui| {
            for rect in [
                Rect::from_min_size(Pos2::new(4.0, 4.0), Vec2::new(0.0, 20.0)),
                Rect::from_min_size(Pos2::new(4.0, 4.0), Vec2::new(20.0, 0.0)),
                Rect::from_min_size(Pos2::new(4.0, 4.0), Vec2::new(-8.0, -8.0)),
            ] {
                paint_surface(ui, rect, CornerRadius::same(4), Some(1));
                paint_striped_bar(ui, rect, Some(1));
            }
        });
        output.textures_delta.clear();
        assert!(output.shapes.is_empty(), "空矩形不应画出任何形状");
    }

    /// 纯几何：twin 斜纹与 Unigram `DashPath` 的顶点、偏移、周期一致。
    #[test]
    fn twin_stripes_match_unigram_dash_path_geometry() {
        let (first, second) = twin_stripe_polygons(44.0);
        // count = ceil(44 / 7) = 7 → i in 0..=3 → 每组 4 个四边形。
        assert_eq!(first.len(), 4, "44pt 高应重复 4 次（i = 0..=3）");
        assert_eq!(second.len(), first.len(), "双色两组形状应等长");
        // StripeWidth = 3.5，h = w = 3.5，偏移分别是 w*4 = 14 与 w*2 = 7。
        let expected_first = [
            Pos2::new(3.5, 14.0),
            Pos2::new(3.5, 21.0),
            Pos2::new(0.0, 24.5),
            Pos2::new(0.0, 17.5),
        ];
        let expected_second = [
            Pos2::new(3.5, 7.0),
            Pos2::new(3.5, 14.0),
            Pos2::new(0.0, 17.5),
            Pos2::new(0.0, 10.5),
        ];
        assert_eq!(first[0], expected_first, "stripe1 首块顶点 / 偏移");
        assert_eq!(second[0], expected_second, "stripe2 首块顶点 / 偏移");

        for (index, pair) in first.iter().zip(second.iter()).enumerate() {
            let shift = index as f32 * 21.0;
            for corner in 0..4 {
                assert!(
                    (pair.0[corner].x - first[0][corner].x).abs() < 1e-4
                        && (pair.0[corner].y - (first[0][corner].y + shift)).abs() < 1e-4,
                    "stripe1[{index}] 应每 21pt 重复一次"
                );
                assert!(
                    (pair.1[corner].x - second[0][corner].x).abs() < 1e-4
                        && (pair.1[corner].y - (second[0][corner].y + shift)).abs() < 1e-4,
                    "stripe2[{index}] 应每 21pt 重复一次"
                );
            }
            // stripe1 竖跨 [14, 24.5] + shift，stripe2 竖跨 [7, 17.5] + shift：
            // 两者在 [14, 17.5] 重叠；stripe2 后画，盖住 stripe1 的顶段。
            let first_min = pair.0.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
            let first_max = pair.0.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
            let second_min = pair.1.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
            let second_max = pair.1.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
            assert!((first_min - (14.0 + shift)).abs() < 1e-4);
            assert!((first_max - (24.5 + shift)).abs() < 1e-4);
            assert!((second_min - (7.0 + shift)).abs() < 1e-4);
            assert!((second_max - (17.5 + shift)).abs() < 1e-4);
            // 下一组 stripe2 的顶缘（28 + shift）比本组 stripe1 底缘（24.5 + shift）低 3.5pt：
            // 周期之间露出 3.5pt 主色间隙。
            if index + 1 < second.len() {
                let next_top = second[index + 1]
                    .iter()
                    .map(|p| p.y)
                    .fold(f32::INFINITY, f32::min);
                assert!(
                    (next_top - first_max - 3.5).abs() < 1e-4,
                    "周期之间应留 3.5pt 主色间隙"
                );
            }
            // 斜纹：上边两顶点在 x = 3.5，下边两顶点在 x = 0（斜率为 1 的平行四边形）。
            assert_eq!(pair.0[0].x, 3.5);
            assert_eq!(pair.0[3].x, 0.0);
        }
        // 极矮的竖条：count = 1 → 仍各 1 块；tail 只画在矩形外，由裁剪隐藏。
        let (short_first, short_second) = twin_stripe_polygons(1.0);
        assert_eq!(short_first.len(), 1);
        assert_eq!(short_second.len(), 1);
        // 零高不生成任何形状。
        let (zero_first, zero_second) = twin_stripe_polygons(0.0);
        assert!(zero_first.is_empty() && zero_second.is_empty());
    }

    /// `paint_striped_bar`：3pt 竖条在 rect 左侧，底 + 两色斜纹，全部裁剪在条内。
    #[test]
    fn paint_striped_bar_draws_three_point_bar_clipped_to_bar() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::new(40.0, 24.0), Vec2::new(160.0, 44.0));
        let bar = Rect::from_min_max(Pos2::new(40.0, 24.0), Pos2::new(43.0, 68.0));
        let mut output = ctx.run_ui(screen_input(), |ui| {
            paint_striped_bar(ui, rect, Some(5));
        });
        let (base, stripe1, stripe2) = bar_colors(Some(5));

        // 竖条底：3pt 宽、贴 rect 左边、贯穿全高。
        let backing = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                Shape::Rect(shape) if shape.rect == bar => Some(shape.fill),
                _ => None,
            });
        assert_eq!(
            backing,
            Some(base),
            "竖条底应铺强调主色，且宽度 3pt / 贴 rect 左侧"
        );

        // 斜纹：44pt 高 → 每组 4 个平行四边形，两色各 4 个。
        let mut color1 = 0usize;
        let mut color2 = 0usize;
        let mut polygon_total = 0usize;
        let mut polygon_fills = Vec::new();
        for clipped in &output.shapes {
            if let Shape::Path(path) = &clipped.shape {
                polygon_total += 1;
                polygon_fills.push(path.fill);
                assert_eq!(clipped.clip_rect, bar, "每个斜纹都必须裁剪在 3pt 竖条内");
                if path.fill == stripe1 {
                    color1 += 1;
                } else if path.fill == stripe2 {
                    color2 += 1;
                }
                for point in &path.points {
                    assert!(
                        point.x >= bar.left() - 1e-4 && point.x <= bar.left() + STRIPE_WIDTH + 1e-4,
                        "斜纹 x 只应落在竖条宽度内（可能超 3.5pt 的几何由 clip 裁掉）"
                    );
                    assert!(point.y >= bar.top() - 1e-4, "斜纹不应画到竖条上方");
                }
            }
        }
        assert_eq!(polygon_total, 8, "44pt 高应有 4 + 4 个斜纹四边形");
        assert_eq!(color1, 4, "stripe1 颜色应来自 theme 派生");
        assert_eq!(color2, 4, "stripe2 颜色应来自 theme 派生");
        assert_eq!(&polygon_fills[..4], &[stripe1; 4], "先画 stripe1（Shape1）");
        assert_eq!(
            &polygon_fills[4..],
            &[stripe2; 4],
            "后画 stripe2（Shape2），重叠处盖在 stripe1 上"
        );
        assert_ne!(stripe1, stripe2, "双色斜纹两种颜色必须可区分");
        assert_ne!(stripe1, base, "斜纹色应与竖条底不同");
        assert_ne!(stripe2, base, "斜纹色应与竖条底不同");
        output.textures_delta.clear();
    }

    /// 无 accent（None）也必须有主题派生的竖条 / 斜纹；不同 accent 的主色不同。
    #[test]
    fn bar_colors_are_distinct_and_follow_theme() {
        let (base_none, _, _) = bar_colors(None);
        assert_eq!(base_none, theme::link(), "None 的主色应回退 link()");
        let (base5, _, _) = bar_colors(Some(5));
        let (base0, _, _) = bar_colors(Some(0));
        assert_ne!(base5, base0, "不同 accent 的主色应不同");
        // 越界 accent 与取模后的色板项同色。
        assert_eq!(bar_colors(Some(5 + 7)), bar_colors(Some(5)));
        let (_, first, second) = bar_colors(Some(5));
        assert_ne!(first, second, "斜纹两色应不同");
    }

    /// 父级裁剪更小时：竖条只能画在父级 clip 与 bars 的交集内。
    #[test]
    fn striped_bar_respects_parent_clip() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::new(40.0, 24.0), Vec2::new(160.0, 44.0));
        let clip = Rect::from_min_max(Pos2::new(40.0, 30.0), Pos2::new(43.0, 50.0));
        let mut output = ctx.run_ui(screen_input(), |ui| {
            ui.set_clip_rect(clip);
            paint_striped_bar(ui, rect, Some(2));
        });
        assert!(!output.shapes.is_empty());
        for clipped in &output.shapes {
            assert_eq!(clipped.clip_rect, clip, "竖条应裁剪到 父级 clip ∩ 竖条矩形");
        }
        output.textures_delta.clear();
    }

    /// 带圆角版本：底填充左侧圆角，斜纹只裁剪在去掉上下圆角弧高的中段。
    #[test]
    fn rounded_striped_bar_keeps_left_corners_round() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::new(40.0, 24.0), Vec2::new(160.0, 100.0));
        let radius = CornerRadius::same(12);
        let bar = Rect::from_min_max(Pos2::new(40.0, 24.0), Pos2::new(43.0, 124.0));
        let straight_clip = Rect::from_min_max(Pos2::new(40.0, 36.0), Pos2::new(43.0, 112.0));
        let mut output = ctx.run_ui(screen_input(), |ui| {
            paint_striped_bar_rounded(ui, rect, radius, Some(2));
        });
        let (base, _, _) = bar_colors(Some(2));
        let backing = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                Shape::Rect(shape) if shape.rect == bar => Some((shape.fill, shape.corner_radius)),
                _ => None,
            });
        assert_eq!(
            backing,
            Some((
                base,
                CornerRadius {
                    nw: 12,
                    sw: 12,
                    ne: 0,
                    se: 0,
                }
            )),
            "竖条底应只圆左侧上下两角，颜色取强调主色"
        );
        let mut polygons = 0usize;
        for clipped in &output.shapes {
            if let Shape::Path(_) = &clipped.shape {
                polygons += 1;
                assert_eq!(
                    clipped.clip_rect, straight_clip,
                    "斜纹应裁剪在去掉圆角弧高的中段"
                );
            }
        }
        assert!(polygons > 0, "直边中段应仍有双色斜纹");
        output.textures_delta.clear();
    }
}
