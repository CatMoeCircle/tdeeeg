//! 进度条与音量条的几何计算与绘制：胶囊轨道、渐变已播放段、hover 圆点。

use super::{clamp_unit, with_alpha};
use crate::theme;
use eframe::egui;
use eframe::egui::{Color32, Pos2, Rect, Sense, Ui, Vec2};

/// 滑条几何：把比例夹到 [0,1]，算出轨道 / 缓冲段 / 已播放段 / 圆点的落笔位置。
///
/// 抽成纯函数（不碰主题、不碰 painter）是为了单测能覆盖 ratio=0/1、buffered 越界/NaN
/// 这些边界，并保证所有子矩形都收在传入的 rect 里，不会画到相邻内容上。
pub(super) struct SliderGeometry {
    /// 轨道矩形：随 hover 轻微加粗，但始终以 rect 中心线为轴。
    pub(super) track: Rect,
    /// 缓冲段（缓存段不短于播放进度）。
    pub(super) buffered: Rect,
    /// 已播放段。
    pub(super) played: Rect,
    /// 圆点圆心；None = 不画（入场/退场动画归零时由调用方判掉）。
    pub(super) knob_center: Option<Pos2>,
    /// 圆点半径（不含白环）。
    pub(super) knob_radius: f32,
    /// 白环宽度：hover/drag 时略微加宽。
    pub(super) knob_ring: f32,
    /// 轨道圆角半径（= 轨道高度的一半）。
    radius: f32,
}

pub(super) fn slider_geometry(
    rect: Rect,
    ratio: f32,
    buffered: f32,
    track_height: f32,
    hover: f32,
    knob_base: f32,
) -> SliderGeometry {
    let ratio = clamp_unit(ratio);
    let hover = clamp_unit(hover);
    // 缓存段不短于播放进度：播放头越过缓存区时仍画到播放头（一逻辑）。
    let buffered_ratio = clamp_unit(buffered).max(ratio);
    // 轨道 hover 时轻微变粗（取 6→12 的一半幅度），但不超过控件高度。
    let height =
        (track_height + hover * (track_height * 0.5).min(2.5)).clamp(1.0, rect.height().max(1.0));
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width().max(1.0), height));
    let radius = height * 0.5;
    let played = Rect::from_min_size(track.min, Vec2::new(track.width() * ratio, height));
    let buffered_rect =
        Rect::from_min_size(track.min, Vec2::new(track.width() * buffered_ratio, height));
    let knob_ring = 1.0 + 0.6 * hover;
    // 圆点最多画到画布高度的一半，避免细进度条（entry 画布 14pt）上的圆点糊到邻行。
    let max_radius = (rect.height() * 0.5 - knob_ring - 0.5).max(0.0);
    let knob_radius = (knob_base * (1.0 + 0.45 * hover)).min(max_radius);
    let knob_center = (knob_base > 0.5 && knob_radius > 0.5).then(|| {
        let x = track.left() + track.width() * ratio;
        // 轨道窄到放不下圆点时居中，避免 clamp 的 min > max 直接 panic。
        let x = if track.width() > knob_radius * 2.0 {
            x.clamp(track.left() + knob_radius, track.right() - knob_radius)
        } else {
            track.center().x
        };
        Pos2::new(x, track.center().y)
    });
    SliderGeometry {
        track,
        buffered: buffered_rect,
        played,
        knob_center,
        knob_radius,
        knob_ring,
        radius,
    }
}

/// 轨道底色：`bg-black/10 dark:bg-white/15`，这里用主题函数压一档
/// 深浅主题都有一条稳定的中性轨道，不依赖品牌色。
fn slider_track_fill() -> Color32 {
    theme::blend(
        theme::card_bg(),
        theme::text_primary(),
        if theme::is_dark() { 0.15 } else { 0.08 },
    )
}

/// 把颜色往 mix 混，同时保留原颜色的 alpha（`theme::blend` 只做不透明 RGB）。
fn tint_keep_alpha(color: Color32, mix: Color32, t: f32) -> Color32 {
    let [_, _, _, alpha] = color.to_srgba_unmultiplied();
    with_alpha(theme::blend(color, mix, t), alpha as f32 / 255.0)
}

/// 已播放段渐变端点：`from-sky-400 to-blue-600`，由调用方传入的品牌色派生
/// 不写死蓝：浅色下左亮右稍暗，深色下整体提亮。
fn slider_gradient(color: Color32) -> (Color32, Color32) {
    if theme::is_dark() {
        (tint_keep_alpha(color, Color32::WHITE, 0.18), color)
    } else {
        (
            tint_keep_alpha(color, Color32::WHITE, 0.30),
            tint_keep_alpha(color, Color32::BLACK, 0.08),
        )
    }
}

/// 胶囊圆角：轨道很细时夹到一半宽/高，避免 CornerRadius 超过形状尺寸画炸。
fn pill_corner(rect: Rect, radius: f32) -> egui::CornerRadius {
    let radius = radius
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5)
        .max(0.0);
    egui::CornerRadius::same(radius.round() as u8)
}

/// 横向渐变的圆角胶囊（已播放段）。
///
/// 直接铺一个满宽的 mesh 会在两端露出方角；这里按列采样，并按「到胶囊端点的距离」
/// 用圆角半径收缩竖向范围，因此两端仍是半圆，和轨道圆角严丝合缝。
fn paint_gradient_capsule(ui: &Ui, rect: Rect, radius: f32, from: Color32, to: Color32) {
    if rect.width() <= 0.5 || rect.height() <= 0.5 {
        return;
    }
    // 太短/太薄时退化成纯色胶囊（渐变的两个端点在几像素里没有意义）。
    if radius <= 0.5 || rect.width() <= radius * 2.0 {
        ui.painter().rect_filled(
            rect,
            pill_corner(rect, radius),
            tint_keep_alpha(from, to, 0.5),
        );
        return;
    }
    // 竖向半高：距胶囊左/右端点 dx 处 = sqrt(r² - (r - dx)²)。
    let extent = |dx: f32| {
        let d = (radius - dx.clamp(0.0, radius)).max(0.0);
        (radius * radius - d * d).max(0.0).sqrt()
    };
    let mut mesh = egui::epaint::Mesh::default();
    let step = 2.0_f32;
    let mut x = rect.left();
    while x < rect.right() {
        let x1 = (x + step).min(rect.right());
        let t0 = ((x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let t1 = ((x1 - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let y0 = extent(x - rect.left()).min(extent(rect.right() - x));
        let y1 = extent(x1 - rect.left()).min(extent(rect.right() - x1));
        let c0 = tint_keep_alpha(from, to, t0);
        let c1 = tint_keep_alpha(from, to, t1);
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(Pos2::new(x, rect.center().y - y0), c0);
        mesh.colored_vertex(Pos2::new(x, rect.center().y + y0), c0);
        mesh.colored_vertex(Pos2::new(x1, rect.center().y - y1), c1);
        mesh.colored_vertex(Pos2::new(x1, rect.center().y + y1), c1);
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
        x = x1;
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// 进度条 / 音量条的统一绘制（4 个调用点共用，避免两套实现跑偏）。
///
/// `hover` 是 0~1 的缓动值（由调用方用 `animate_bool_with_time` 算），控制轨道加粗 /
/// 透明度 / 圆点放大与白环；`knob_base` 是圆点静止半径，入场动画传 `base * hover`，
/// 一直要显示圆点的场景（overlay 进度、音量条）传常数。
pub(super) fn paint_slider(
    ui: &Ui,
    rect: Rect,
    ratio: f32,
    buffered: f32,
    color: Color32,
    track_height: f32,
    hover: f32,
    knob_base: f32,
) -> Rect {
    let geometry = slider_geometry(rect, ratio, buffered, track_height, hover, knob_base);
    let hover = clamp_unit(hover);
    // 轨道：分层底色（0.7→1.0 的透明度过渡，hover 时更实）。
    ui.painter().rect_filled(
        geometry.track,
        pill_corner(geometry.track, geometry.radius),
        with_alpha(slider_track_fill(), 0.70 + 0.30 * hover),
    );
    // 轻内阴影：只有轨道够厚才画，细轨道上多这 1pt 反而显脏。
    if geometry.track.height() >= 4.0 {
        let inset = (geometry.radius - 0.5).max(0.0);
        if geometry.track.width() > inset * 2.0 + 2.0 {
            let line = Rect::from_min_max(
                Pos2::new(
                    geometry.track.left() + inset,
                    geometry.track.top() + geometry.track.height() * 0.16,
                ),
                Pos2::new(
                    geometry.track.right() - inset,
                    geometry.track.top() + geometry.track.height() * 0.16 + 1.0,
                ),
            );
            ui.painter().rect_filled(
                line,
                0,
                if theme::is_dark() {
                    Color32::from_black_alpha(56)
                } else {
                    with_alpha(theme::text_primary(), 0.14)
                },
            );
        }
    }
    // 缓冲段：`bg-blue-500/30`，压到 30% 品牌色，明显但不抢已播放段。
    if geometry.buffered.width() > 0.5 {
        ui.painter().rect_filled(
            geometry.buffered,
            pill_corner(geometry.buffered, geometry.radius),
            with_alpha(color, if theme::is_dark() { 0.34 } else { 0.30 }),
        );
    }
    // 已播放段：品牌色渐变，两端保持胶囊圆角。
    if geometry.played.width() > 0.5 {
        let (from, to) = slider_gradient(color);
        paint_gradient_capsule(ui, geometry.played, geometry.radius, from, to);
    }
    // 圆点：hover/drag 时平滑放大，白环 + 下方轻投影 + 一圈极淡品牌柔光。
    if let Some(center) = geometry.knob_center {
        paint_slider_knob(
            ui,
            center,
            geometry.knob_radius,
            geometry.knob_ring,
            hover,
            color,
        );
    }
    geometry.track
}

/// 滑条圆点：极淡品牌柔光 + 轻投影 + 白环 + 实心。overlay / 贴底满宽进度条共用。
fn paint_slider_knob(ui: &Ui, center: Pos2, radius: f32, ring: f32, hover: f32, color: Color32) {
    let hover = clamp_unit(hover);
    let painter = ui.painter();
    if hover > 0.01 {
        painter.circle_filled(center, radius + ring + 3.0, with_alpha(color, 0.10 * hover));
    }
    let shadow_alpha = (if theme::is_dark() { 96.0 } else { 34.0 }) + 44.0 * hover;
    painter.circle_filled(
        center + Vec2::new(0.0, radius * 0.18 + 1.0),
        radius + ring + 0.5,
        Color32::from_black_alpha(shadow_alpha.min(140.0) as u8),
    );
    painter.circle_filled(
        center,
        radius + ring,
        with_alpha(
            Color32::WHITE,
            (if theme::is_dark() { 0.82 } else { 0.92 }) + 0.08 * hover,
        ),
    );
    painter.circle_filled(center, radius, color);
}

/// 独立卡底部满宽进度条的几何（纯函数）。
///
/// 轨道左右贴齐传入的定位条 `strip` 的左右（即卡片左右），底边固定贴 `strip.bottom()`
/// （卡片底边）；hover 时只向上加高。圆点含白环与投影都收在底边以内，不会挂到卡片外。
pub(super) struct FlushSliderGeometry {
    pub(super) track: Rect,
    pub(super) played: Rect,
    pub(super) buffered: Rect,
    pub(super) knob_center: Option<Pos2>,
    pub(super) knob_radius: f32,
    pub(super) knob_ring: f32,
}

pub(super) fn flush_slider_geometry(
    strip: Rect,
    ratio: f32,
    buffered: f32,
    track_height: f32,
    hover: f32,
    knob_base: f32,
) -> FlushSliderGeometry {
    let ratio = clamp_unit(ratio);
    let hover = clamp_unit(hover);
    let buffered_ratio = clamp_unit(buffered).max(ratio);
    // 轨道 hover 时从底边向上加高（底边固定），幅度与普通滑条一致。
    let height = (track_height + hover * (track_height * 0.5).min(2.5)).max(1.0);
    let width = strip.width().max(1.0);
    let track = Rect::from_min_max(
        Pos2::new(strip.left(), strip.bottom() - height),
        Pos2::new(strip.left() + width, strip.bottom()),
    );
    let played = Rect::from_min_size(track.min, Vec2::new(width * ratio, height));
    let buffered = Rect::from_min_size(track.min, Vec2::new(width * buffered_ratio, height));
    let knob_ring = 1.0 + 0.6 * hover;
    let knob_radius = knob_base * (1.0 + 0.45 * hover);
    let knob_center = (knob_base > 0.5 && knob_radius > 0.5).then(|| {
        // 整个圆点（含白环与投影）收在卡片底边以内，向上贴着底边。
        let outer = knob_radius + knob_ring + 0.5;
        let min_x = track.left() + outer;
        let max_x = track.right() - outer;
        let raw_x = track.left() + width * ratio;
        let x = if max_x > min_x {
            raw_x.clamp(min_x, max_x)
        } else {
            track.center().x
        };
        let y = track.center().y.min(track.bottom() - outer);
        Pos2::new(x, y)
    });
    FlushSliderGeometry {
        track,
        played,
        buffered,
        knob_center,
        knob_radius,
        knob_ring,
    }
}

/// 贴底圆角裁切色带：把 `[x0, x1]` 的色带限制在「底边贴卡片底边的圆角轮廓」以内。
///
/// 轮廓 = 卡片底部圆角与 `track.top()..track.bottom()` 的交集；每列从顶边铺到底边轮廓，
/// 两端在圆角处自然收边，不会画出卡片外。`clip_left` / `clip_right` 表示该端贴在卡片
/// 左 / 右边缘，需要跟随圆角裁切（没到边缘的一端是竖直切口）。
fn paint_bottom_rounded_bar(
    ui: &Ui,
    track: Rect,
    x0: f32,
    x1: f32,
    radius: f32,
    clip_left: bool,
    clip_right: bool,
    color_at: impl Fn(f32) -> Color32,
) {
    let x0 = x0.max(track.left());
    let x1 = x1.min(track.right());
    if x1 - x0 <= 0.05 || track.height() <= 0.05 {
        return;
    }
    let radius = if radius.is_finite() {
        radius.max(0.0)
    } else {
        0.0
    };
    let bottom_at = |x: f32| -> f32 {
        let mut inset = 0.0_f32;
        if radius > 0.0 {
            let arc_inset = |dx: f32| {
                let dx = dx.clamp(0.0, radius);
                let d = radius - dx;
                radius - (radius * radius - d * d).max(0.0).sqrt()
            };
            if clip_left {
                inset = inset.max(arc_inset(x - track.left()));
            }
            if clip_right {
                inset = inset.max(arc_inset(track.right() - x));
            }
        }
        (track.bottom() - inset).max(track.top())
    };
    let mut mesh = egui::epaint::Mesh::default();
    let mut x = x0;
    while x < x1 - 0.001 {
        // 圆角弧上加密采样（0.5pt），平直段用 2pt 一列；最后一列一定收在 x1。
        let in_corner = radius > 0.0
            && ((clip_left && x - track.left() < radius)
                || (clip_right && track.right() - x < radius));
        let step = if in_corner { 0.5 } else { 2.0 };
        let next = (x + step).min(x1);
        let t0 = ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
        let t1 = ((next - x0) / (x1 - x0)).clamp(0.0, 1.0);
        let c0 = color_at(t0);
        let c1 = color_at(t1);
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(Pos2::new(x, track.top()), c0);
        mesh.colored_vertex(Pos2::new(x, bottom_at(x)), c0);
        mesh.colored_vertex(Pos2::new(next, track.top()), c1);
        mesh.colored_vertex(Pos2::new(next, bottom_at(next)), c1);
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
        x = next;
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// 独立卡底部满宽进度条：左右贴卡片左右、底边贴卡片底边，底部两角跟随卡片圆角裁切。
///
/// 与 [`paint_slider`] 的区别：没有水平内缩，轨道底边固定（hover / 拖动只向上加高），
/// 圆点收在卡片底边以内。`strip` 是静息轨道条（x = 卡片左右，bottom = 卡片底边）。
pub(super) fn paint_flush_slider(
    ui: &Ui,
    strip: Rect,
    ratio: f32,
    buffered: f32,
    color: Color32,
    track_height: f32,
    hover: f32,
    knob_base: f32,
    corner_radius: f32,
) -> Rect {
    let hover = clamp_unit(hover);
    let geometry = flush_slider_geometry(strip, ratio, buffered, track_height, hover, knob_base);
    let track = geometry.track;
    let radius = corner_radius.max(0.0);
    let reaches_right = |rect: Rect| rect.right() >= track.right() - 0.01;
    // 轨道底色。
    let base = with_alpha(slider_track_fill(), 0.70 + 0.30 * hover);
    paint_bottom_rounded_bar(
        ui,
        track,
        track.left(),
        track.right(),
        radius,
        true,
        true,
        |_| base,
    );
    // 缓冲段：`bg-blue-500/30`，压到 30% 品牌色，明显但不抢已播放段。
    if geometry.buffered.width() > 0.5 {
        let fill = with_alpha(color, if theme::is_dark() { 0.34 } else { 0.30 });
        paint_bottom_rounded_bar(
            ui,
            track,
            geometry.buffered.left(),
            geometry.buffered.right(),
            radius,
            true,
            reaches_right(geometry.buffered),
            |_| fill,
        );
    }
    // 已播放段：品牌色横向渐变。
    if geometry.played.width() > 0.5 {
        let (from, to) = slider_gradient(color);
        paint_bottom_rounded_bar(
            ui,
            track,
            geometry.played.left(),
            geometry.played.right(),
            radius,
            true,
            reaches_right(geometry.played),
            |t| tint_keep_alpha(from, to, t),
        );
    }
    // 圆点：hover/drag 时平滑放大，白环 + 轻投影 + 极淡品牌柔光。
    if let Some(center) = geometry.knob_center {
        paint_slider_knob(
            ui,
            center,
            geometry.knob_radius,
            geometry.knob_ring,
            hover,
            color,
        );
    }
    track
}

/// 指针横坐标 → 轨道比例（0..=1）。越界收敛到端点；NaN / 零宽轨道按 0，避免除零得到 inf。
pub(super) fn ratio_at_x(track: Rect, x: f32) -> f32 {
    if !x.is_finite() || track.width() <= 0.0 {
        return 0.0;
    }
    ((x - track.left()) / track.width()).clamp(0.0, 1.0)
}

/// 读取尚未提交的拖动预览。
///
/// egui 的临时数据用「id XOR 类型 id」当 key：`store_scrub_preview` 写的是 `Option<f32>`，
/// 拖动时圆点跟着指针走、松手后却从不 seek（回退报错之外的另一半症状：拖了没反应）。
pub(super) fn load_scrub_preview(ui: &Ui, id: egui::Id) -> Option<f32> {
    ui.data(|data| data.get_temp::<Option<f32>>(id)).flatten()
}

pub(super) fn store_scrub_preview(ui: &Ui, id: egui::Id, preview: Option<f32>) {
    ui.data_mut(|data| data.insert_temp(id, preview));
}

/// 只分配进度条交互区，不绘制：调用方要先处理指针、再按最终比例画，
/// 圆点才会跟手（先画后处理会慢一帧，拖动看起来「黏手」）。
pub(super) fn overlay_slider_hit(ui: &mut Ui, width: f32, height: f32) -> (egui::Response, Rect) {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
    (response, rect)
}

/// 画已分配的进度条（overlay 进度 / 音量条共用）。
pub(super) fn paint_overlay_slider(
    ui: &Ui,
    rect: Rect,
    response: &egui::Response,
    ratio: f32,
    buffered: f32,
    color: Color32,
    track_height: f32,
    always_show_knob: bool,
) -> Rect {
    // 120ms 缓动：圆点放大 / 轨道加粗都用它，避免悬停时一帧跳变。
    let hover = ui.ctx().animate_bool_with_time(
        response.id.with("slider-hover"),
        response.hovered() || response.dragged(),
        0.12,
    );
    let knob_base = if always_show_knob { 5.0 } else { 5.0 * hover };
    paint_slider(
        ui,
        rect,
        ratio,
        buffered,
        color,
        track_height,
        hover,
        knob_base,
    )
}

/// 分配 + 立即绘制（不需要拖动预览的调用点，例如音量条）。
pub(super) fn overlay_slider(
    ui: &mut Ui,
    width: f32,
    height: f32,
    ratio: f32,
    buffered: f32,
    color: Color32,
    track_height: f32,
    always_show_knob: bool,
) -> (egui::Response, Rect) {
    let (response, rect) = overlay_slider_hit(ui, width, height);
    let track = paint_overlay_slider(
        ui,
        rect,
        &response,
        ratio,
        buffered,
        color,
        track_height,
        always_show_knob,
    );
    (response, track)
}
