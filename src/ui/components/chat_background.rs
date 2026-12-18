//! 对话背景（`store::chat_background::ChatBackgroundView`）的绘制。
//!
//! 服务消息卡片里的圆形缩略图与「查看壁纸」全屏预览**必须**走同一套绘制：
//! 两处各写一遍的话，「卡片里看到的」和「打开预览后看到的」会慢慢漂移
//! （同 `layout::backdrop` 对设置页预览与应用内壁纸的要求）。
//!
//! # 分层
//!
//! - `store::chat_background` 负责 TDLib JSON → 颜色 / 类型 / freeform 位图字节；
//! - 本模块负责贴图上传、缓存与绘制顺序：
//!   底层填充 → 图案（正片叠底或反色遮罩）→ 深色压暗 → 主题遮罩；
//! - 文件下载（壁纸原图 / 图案文档）复用消息媒体既有的
//!   `ui::pages::message::media_cache` 队列，这里只按 `file_id` 请求与取贴图。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use eframe::egui::{self, Color32, CornerRadius, Rect, TextureHandle, TextureOptions, Ui};

use crate::paint::Rgb;
use crate::store::chat_background::{
    freeform_rgba, BackgroundFill, BackgroundKind, ChatBackgroundView, FREEFORM_SIZE,
};
use crate::theme;

/// freeform 位图贴图：按颜色序列缓存（同一背景在多处出现时只上传一次）。
///
/// 键用 `0xRRGGBB` 整数序列：`paint::Rgb` 没有派生 `Hash`（它是状态层类型，
/// 不该为了一个贴图缓存去改它的派生），`to_u32` 是它自带的稳定映射。
fn freeform_textures() -> &'static Mutex<HashMap<Vec<u32>, TextureHandle>> {
    static TEXTURES: OnceLock<Mutex<HashMap<Vec<u32>, TextureHandle>>> = OnceLock::new();
    TEXTURES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn freeform_key(colors: &[Rgb]) -> Vec<u32> {
    colors.iter().map(Rgb::to_u32).collect()
}

fn freeform_texture(ui: &Ui, colors: &[Rgb]) -> Option<TextureHandle> {
    let key = freeform_key(colors);
    if let Ok(cache) = freeform_textures().lock() {
        if let Some(tex) = cache.get(&key) {
            return Some(tex.clone());
        }
    }
    let rgba = freeform_rgba(colors);
    if rgba.is_empty() {
        return None;
    }
    let side = FREEFORM_SIZE;
    let image = egui::ColorImage::from_rgba_unmultiplied([side, side], &rgba);
    let tex = ui
        .ctx()
        .load_texture("chat-background-freeform", image, TextureOptions::LINEAR);
    if let Ok(mut cache) = freeform_textures().lock() {
        cache.insert(key, tex.clone());
    }
    Some(tex)
}

fn color_of(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb.r, rgb.g, rgb.b)
}

/// 圆角半径是否等于「半个短边」＝正圆。
fn is_full_circle(corners: CornerRadius, rect: Rect) -> bool {
    let side = rect.width().min(rect.height());
    side > 0.0
        && corners.nw.max(corners.ne).max(corners.sw).max(corners.se) as f32 >= side * 0.5 - 0.5
}

/// 画一层背景填充（纯色 / 渐变 / freeform），铺满 `rect`（含圆角）。
///
/// 渐变的 `rotation` 按 TDLib 语义换算：0 = 自上而下、顺时针递增；
/// 这里只支持 0 / 180 两个「纵向」方向与 90 / 270 两个「横向」方向——
/// TDLib 规定该角度必须能被 45 整除，其余角度按最接近的轴处理，
/// 与「渐变只沿一个方向」的观感一致（不做 45° 斜向 mesh，避免色带接缝）。
pub fn paint_fill(ui: &Ui, rect: Rect, corners: CornerRadius, fill: &BackgroundFill) {
    let painter = ui.painter();
    match fill {
        BackgroundFill::Solid(color) => {
            painter.rect_filled(rect, corners, color_of(*color));
        }
        BackgroundFill::Gradient {
            top,
            bottom,
            rotation,
        } => {
            let axis = ((*rotation % 360) + 360) % 360;
            let vertical = !(45..315).contains(&axis) || (135..225).contains(&axis);
            if vertical {
                let (start, end) = if (135..225).contains(&axis) {
                    // 180 附近：自下而上，把两端对调。
                    (*bottom, *top)
                } else {
                    (*top, *bottom)
                };
                paint_linear_gradient(ui, rect, corners, start, end, true);
            } else {
                let (start, end) = if (225..315).contains(&axis) {
                    // 270：自右向左。
                    (*bottom, *top)
                } else {
                    (*top, *bottom)
                };
                paint_linear_gradient(ui, rect, corners, start, end, false);
            }
        }
        BackgroundFill::Freeform(colors) => {
            if let Some(tex) = freeform_texture(ui, colors) {
                // 50×50 的位图按 cover 铺满。
                // 位图是方的，圆角容器里只有正圆才裁得圆：正圆走三角扇，
                // 其余圆角先铺圆角底色、再叠方图（卡片的 96pt 圆走前一条）。
                if is_full_circle(corners, rect) {
                    paint_circle_image(ui, rect, &tex, 0);
                } else {
                    // 50×50 位图是方的：必须走 RectShape 的圆角路径；painter.image 的
                    // 裁剪区只有矩形，铺进圆角容器四个角会露出贴图直角。
                    paint_texture_rounded(
                        ui,
                        rect,
                        corners,
                        &tex,
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
            } else {
                painter.rect_filled(rect, corners, theme::detail_bg());
            }
        }
        BackgroundFill::Unknown => {
            painter.rect_filled(rect, corners, theme::detail_bg());
        }
    }
}

/// 双色线性渐变（`vertical` = 上下方向，否则左右方向）。
///
/// 用「1×N（或 N×1）ramp 贴图 + 圆角 `RectShape.brush`」而不是顶点色 mesh：
/// mesh 的三角形没有圆角，铺进圆角容器（壁纸卡片的 96pt 正圆、会话卡片）会
/// 在四个角画出直角方块。`RectShape` 自己处理圆角，贴图只负责颜色。
/// 这一套和 `layout::backdrop::paint_rounded_gradient` 是同一机制。
fn paint_linear_gradient(
    ui: &Ui,
    rect: Rect,
    corners: CornerRadius,
    from: Rgb,
    to: Rgb,
    vertical: bool,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let tex = ramp_texture(ui.ctx(), from, to, vertical);
    let mut shape = egui::epaint::RectShape::new(
        rect,
        corners,
        Color32::WHITE,
        egui::Stroke::NONE,
        egui::StrokeKind::Inside,
    );
    shape.brush = Some(Arc::new(egui::epaint::Brush {
        fill_texture_id: tex.id(),
        uv: Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
    }));
    ui.painter().add(shape);
}

/// 双色 ramp 贴图：垂直渐变是 1×N，水平渐变是 N×1。按 (颜色, 方向) 缓存。
fn ramp_texture(ctx: &egui::Context, from: Rgb, to: Rgb, vertical: bool) -> TextureHandle {
    let id = egui::Id::unique(("chat-bg-ramp", from.to_u32(), to.to_u32(), vertical));
    if let Some(tex) = ctx.data(|data| data.get_temp::<TextureHandle>(id)) {
        return tex;
    }
    const N: usize = 64;
    let mut rgba = Vec::with_capacity(N * 4);
    for index in 0..N {
        let t = index as f32 / (N - 1) as f32;
        let color = theme::blend(color_of(from), color_of(to), t);
        let [r, g, b, a] = color.to_srgba_unmultiplied();
        rgba.extend_from_slice(&[r, g, b, a]);
    }
    let size = if vertical { [1, N] } else { [N, 1] };
    let tex = ctx.load_texture(
        "chat-bg-ramp",
        egui::ColorImage::from_rgba_unmultiplied(size, &rgba),
        TextureOptions::LINEAR,
    );
    ctx.data_mut(|data| data.insert_temp(id, tex.clone()));
    tex
}

/// /// 整块背景（填充 + 图案 + 压暗），铺满 `rect`。
///
/// `document_texture` 由调用方提供：壁纸 / 图案需要先下载文档再解码成贴图，
/// 拉取与解码是调用方（卡片 / 预览）各自掌握的生命周期。
/// `None` 时按「还没就绪」处理：画底层填充 + 深色压暗，不画图案。
pub fn paint(
    ui: &Ui,
    rect: Rect,
    corners: CornerRadius,
    view: &ChatBackgroundView,
    dark: bool,
    document_texture: Option<&TextureHandle>,
) {
    paint_inner(ui, rect, corners, view, dark, document_texture, true);
}

/// 小尺寸预览（壁纸页格子）：壁纸只用缩略图，图案仍按完整图块平铺。
///
/// 壁纸页一屏二十多格，每格都解一张 2560 长边的原图就是几百 MB 显存 + 几秒解码
/// （实际使用「首次进入内存 1 GB、页面卡顿」）。网格同样只用
/// `files: thumbnail`，原图只在预览卡 / 全屏里解。
pub fn paint_preview(
    ui: &Ui,
    rect: Rect,
    corners: CornerRadius,
    view: &ChatBackgroundView,
    dark: bool,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let texture = preview_texture(ui, view);
    paint_inner(ui, rect, corners, view, dark, texture.as_ref(), false);
}

/// 壁纸页格子：合成图里已经烘好底部渐隐时，一个贴图矩形画完并返回 true；
/// 合成还没就绪返回 false（调用方按 [paint_preview] 画 + 自己叠渐隐）。
pub fn paint_preview_faded(
    ui: &Ui,
    rect: Rect,
    corners: CornerRadius,
    view: &ChatBackgroundView,
    dark: bool,
) -> bool {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return false;
    }
    let Some(tex) = composed::texture_faded(ui, view, dark, rect) else {
        return false;
    };
    paint_texture_rounded(
        ui,
        rect,
        corners,
        &tex,
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    true
}

/// 背景绘制主体；`full` = 全尺寸（缺原图时排原图下载 + 缩略图占位），
/// `!full` = 格子预览（缺缩略图只画底色，绝不为了一格去下原图）。
fn paint_inner(
    ui: &Ui,
    rect: Rect,
    corners: CornerRadius,
    view: &ChatBackgroundView,
    dark: bool,
    document_texture: Option<&TextureHandle>,
    full: bool,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    match &view.kind {
        BackgroundKind::Wallpaper { .. } => {
            match document_texture {
                Some(tex) => {
                    // cover 居中铺满（等价 CSS object-fit: cover）。
                    paint_image_cover(ui, rect, corners, tex);
                }
                None => {
                    // 原图还没落盘：铺底色；全尺寸视图再排下载 + 缩略图占位。
                    // 缩略图是 128×128 的方形贴图，铺进 4:3 卡片走 `cover_uv` 裁掉上下
                    // （宽高比不变，不是把方图拉成宽屏）；壁纸页格子走 paint_preview，
                    // 连原图都不排。
                    ui.painter()
                        .rect_filled(rect, corners, color_of(view.base_color()));
                    if full {
                        request_document_download(view);
                        paint_thumb_placeholder(ui, rect, corners, view);
                    }
                }
            }
            paint_dimming(ui, rect, corners, view.dimming_opacity(dark));
        }
        BackgroundKind::Pattern { fill, .. } => {
            // 静态预渲染：填充 + 图案 + intensity 第一次出现时离屏合成成一张贴图并缓存。
            //
            // 缓存、算一次平铺 UV；壁纸页一屏二十多格就是几十层重叠，帧率被拖到二十几。
            // 现在缓存命中时每帧只剩一个带圆角的贴图矩形（见 [composed]）。
            if let Some(tex) = composed::texture(ui, view, dark, rect) {
                paint_texture_rounded(
                    ui,
                    rect,
                    corners,
                    &tex,
                    Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else if composed::supports(rect, ui.ctx().pixels_per_point()) {
                // 合成还没就绪（图案文档还在解码 / 合成线程刚排上）：只画底层填充。
                paint_fill(ui, rect, corners, fill);
            } else {
                // 目标尺寸超过合成上限（超级宽屏 × 高 DPI）：退回逐层绘制。
                paint_fill(ui, rect, corners, fill);
                if let BackgroundKind::Pattern {
                    intensity,
                    inverted,
                    ..
                } = &view.kind
                {
                    let strength = ((*intensity).clamp(0, 100) as f32) / 100.0;
                    if let Some(tex) = document_texture {
                        if *inverted {
                            paint_pattern_tiled(ui, rect, corners, tex, 1.0);
                            paint_dimming(ui, rect, corners, 1.0 - strength);
                        } else {
                            // soft-light 叠黑图案：等效 alpha = intensity × (1 - 底色亮度)。
                            paint_pattern_tiled(
                                ui,
                                rect,
                                corners,
                                tex,
                                pattern_soft_light_alpha(fill, strength),
                            );
                        }
                    }
                }
            }
        }
        BackgroundKind::Fill(fill) => {
            paint_fill(ui, rect, corners, fill);
            paint_dimming(ui, rect, corners, view.dimming_opacity(dark));
        }
        // 主题背景要按主题名查 emoji 主题缓存；没有缓存时退回填充 / 底色。
        BackgroundKind::ChatTheme { .. } | BackgroundKind::Unknown => match view.kind.fill() {
            Some(fill) => paint_fill(ui, rect, corners, fill),
            None => {
                ui.painter()
                    .rect_filled(rect, corners, color_of(view.base_color()));
            }
        },
    }
}

/// 深色主题压暗（`chatBackground.dark_theme_dimming`）。
fn paint_dimming(ui: &Ui, rect: Rect, corners: CornerRadius, opacity: f32) {
    if opacity <= 0.0 {
        return;
    }
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    ui.painter()
        .rect_filled(rect, corners, Color32::from_black_alpha(alpha));
}

/// 把贴图铺进圆角矩形。
///
/// 不能用 painter.with_clip_rect(...).image(...)：egui 的裁剪区只有矩形，铺进圆角
/// 容器时四个角会露出贴图直角（「壁纸从卡片圆角里溢出来」）。也不能用裸 mesh：
/// 三角形边界是硬边、没有抗锯齿。RectShape 自带圆角路径（feather AA），贴图走
/// Brush，与 layout::backdrop::paint_image 是同一机制。
fn paint_texture_rounded(
    ui: &Ui,
    rect: Rect,
    corners: CornerRadius,
    tex: &TextureHandle,
    uv: Rect,
    tint: Color32,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 || uv.width() <= 0.0 || uv.height() <= 0.0 {
        return;
    }
    let mut shape = egui::epaint::RectShape::new(
        rect,
        corners,
        tint,
        egui::Stroke::NONE,
        egui::StrokeKind::Inside,
    );
    shape.brush = Some(Arc::new(egui::epaint::Brush {
        fill_texture_id: tex.id(),
        uv,
    }));
    ui.painter().add(shape);
}

/// 底色（0-1）的 sRGB 亮度：soft-light 的混合在 sRGB 值上定义。
fn fill_luma(rgb: Rgb) -> f32 {
    (0.2126 * rgb.r as f32 + 0.7152 * rgb.g as f32 + 0.0722 * rgb.b as f32) / 255.0
}

/// 黑图案在 soft-light 下的等效 src-over 不透明度。
///
/// 两种实现都是 soft-light（`mix-blend-mode: soft-light` /
/// `BlendEffectMode.SoftLight`），不是普通叠加：黑图案把底色压成 `base²`，
/// 再按 intensity 与底色混合 → 等效 alpha = `intensity × (1 - base)`。
/// egui 没有混合模式，按填充的平均颜色换算成同一个等效 alpha，观感才一致
/// （直接把 intensity 当 alpha 会明显偏黑——实际使用「图案颜色太深」）。
fn pattern_soft_light_alpha(fill: &BackgroundFill, strength: f32) -> f32 {
    let base = fill.base_color().map(fill_luma).unwrap_or(0.5);
    (strength * (1.0 - base)).clamp(0.0, 1.0)
}

/// 图案平铺：按「贴图尺寸 / 设备像素比」= 文档尺寸 × 1/4 的边长重复铺设。
///
/// `strength` 是 TDLib 的 0-100 强度换算出的 tint alpha（0-1）；反色蒙版传 1.0。
fn paint_pattern_tiled(
    ui: &Ui,
    rect: Rect,
    corners: CornerRadius,
    tex: &TextureHandle,
    strength: f32,
) {
    if strength <= 0.0 {
        return;
    }
    // 图案贴图按 LINEAR_REPEAT 加载（见 document::texture）：一个 Brush 平铺整块，
    // 四个圆角会漏出图案。
    let tile = document::pattern_tile_points(tex.resolution_vec2(), ui.ctx().pixels_per_point());
    // 图案只保留 alpha，tint 只负责乘强度：正常模式是黑色 doodle × intensity，
    // 反色模式是黑色蒙版（挖洞）全不透明。
    let tint = Color32::from_white_alpha((strength.clamp(0.0, 1.0) * 255.0).round() as u8);
    let uv = pattern_repeat_uv(rect.size(), tile);
    paint_texture_rounded(ui, rect, corners, tex, uv, tint);
}

/// 图案平铺的 UV：上界 = 矩形尺寸 / 图块尺寸（贴图按 Repeat 采样，>1 表示重复几次）。
fn pattern_repeat_uv(rect_size: egui::Vec2, tile: egui::Vec2) -> Rect {
    let repeat = |target: f32, tile: f32| {
        if tile > 0.0 {
            (target / tile).max(1e-3)
        } else {
            1.0
        }
    };
    Rect::from_min_max(
        egui::pos2(0.0, 0.0),
        egui::pos2(repeat(rect_size.x, tile.x), repeat(rect_size.y, tile.y)),
    )
}

/// 图片 cover 铺满 + 圆角裁切。
fn paint_image_cover(ui: &Ui, rect: Rect, corners: CornerRadius, tex: &TextureHandle) {
    let size = tex.resolution_vec2();
    let uv = if size.x <= 0.0 || size.y <= 0.0 {
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
    } else {
        cover_uv(rect.size(), size)
    };
    paint_texture_rounded(ui, rect, corners, tex, uv, Color32::WHITE);
}

/// cover 裁切对应的 uv 区间（居中）。
pub fn cover_uv(target: egui::Vec2, image: egui::Vec2) -> Rect {
    if target.x <= 0.0 || target.y <= 0.0 || image.x <= 0.0 || image.y <= 0.0 {
        return Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    }
    let scale = (target.x / image.x).max(target.y / image.y);
    let visible = egui::vec2(
        (target.x / (image.x * scale)).clamp(0.0, 1.0),
        (target.y / (image.y * scale)).clamp(0.0, 1.0),
    );
    let half = visible * 0.5;
    Rect::from_min_max(
        egui::pos2(0.5 - half.x, 0.5 - half.y),
        egui::pos2(0.5 + half.x, 0.5 + half.y),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_uv_crops_the_long_side_of_a_wide_image() {
        // 图片比目标宽：左右被裁，uv 的 x 区间收窄、y 撑满。
        let uv = cover_uv(egui::vec2(100.0, 100.0), egui::vec2(200.0, 100.0));
        assert!((uv.min.y - 0.0).abs() < 1e-4);
        assert!((uv.max.y - 1.0).abs() < 1e-4);
        assert!((uv.width() - 0.5).abs() < 1e-4);
        assert!((uv.center().x - 0.5).abs() < 1e-4);
    }

    #[test]
    fn cover_uv_is_full_frame_for_matching_aspect() {
        let uv = cover_uv(egui::vec2(200.0, 100.0), egui::vec2(200.0, 100.0));
        assert!((uv.width() - 1.0).abs() < 1e-4);
        assert!((uv.height() - 1.0).abs() < 1e-4);
    }

    /// 图案平铺的 UV：200×100 的格子铺 50×50 的图块要重复 4×2 次。
    #[test]
    fn pattern_repeat_uv_counts_tiles_across_the_rect() {
        let uv = pattern_repeat_uv(egui::vec2(200.0, 100.0), egui::vec2(50.0, 50.0));
        assert!((uv.max.x - 4.0).abs() < 1e-4);
        assert!((uv.max.y - 2.0).abs() < 1e-4);
        assert_eq!(uv.min, egui::pos2(0.0, 0.0));
        // 图块尺寸为 0 时不能除出 NaN / 无穷。
        let fallback = pattern_repeat_uv(egui::vec2(10.0, 10.0), egui::vec2(0.0, 0.0));
        assert!(fallback.max.x.is_finite() && fallback.max.y.is_finite());
    }

    #[test]
    fn cover_uv_degrades_for_empty_inputs() {
        let uv = cover_uv(egui::vec2(0.0, 0.0), egui::vec2(10.0, 10.0));
        assert_eq!(
            uv,
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
        );
    }

    ///
    /// 竖图（手机壁纸 1080×1920）铺进宽屏：宽度方向完整铺满、上下被裁 —— 缩略图
    /// 那种「方图拉成宽屏」就是因为没走这条 uv 计算（方图 128×128 直接铺满整屏，
    /// 宽高比被强行改成窗口比例）。
    #[test]
    fn cover_uv_keeps_a_portrait_wallpaper_from_stretching() {
        let uv = cover_uv(egui::vec2(1600.0, 900.0), egui::vec2(1080.0, 1920.0));
        // 横向完整可见（cover 先满足较紧的那一边）。
        assert!((uv.width() - 1.0).abs() < 1e-4, "竖图应横向铺满");
        // 纵向被裁：可见高度 < 1，且居中。
        assert!(
            uv.height() < 1.0,
            "竖图铺宽屏必须裁掉上下，实际 {}",
            uv.height()
        );
        assert!((uv.center().y - 0.5).abs() < 1e-4);
        // 关键：裁切区间必须与原图宽高比一致（不是把方图拉满）。
        let visible_aspect = (uv.width() * 1080.0) / (uv.height() * 1920.0);
        let target_aspect = 1600.0 / 900.0;
        assert!(
            (visible_aspect - target_aspect).abs() < 1e-3,
            "可见区域宽高比 {visible_aspect} 应等于目标 {target_aspect}"
        );
    }

    /// 图案缩放：文档尺寸 × 1/4（× 像素比）只折算一次。
    ///
    /// PATTERN_SCALE，图块只剩文档的 1/16（360×740 → 90×185），用户看到的就是
    /// 「图案太小太密」。
    #[test]
    fn pattern_tile_is_the_document_quarter_size() {
        let ppp = 1.0;
        let scale = super::document::pattern_scale(ppp);
        let tile =
            super::document::pattern_tile_points(egui::vec2(1440.0 * scale, 2960.0 * scale), ppp);
        assert!(
            (tile.x - 360.0).abs() < 0.5,
            "图块宽应为 360，实际 {tile:?}"
        );
        assert!(
            (tile.y - 740.0).abs() < 0.5,
            "图块高应为 740，实际 {tile:?}"
        );
        // 图块必须覆盖当前点阵设计面积（明显大于 90×185）。
        assert!(tile.x > 300.0 && tile.y > 600.0);
    }

    /// 高 DPI 只提高贴图分辨率，不改变图块的显示边长。
    #[test]
    fn pattern_tile_size_is_stable_across_dpi() {
        let tile_at = |ppp: f32| {
            let scale = super::document::pattern_scale(ppp);
            super::document::pattern_tile_points(egui::vec2(1440.0 * scale, 2960.0 * scale), ppp)
        };
        let normal = tile_at(1.0);
        let hidpi = tile_at(1.5);
        assert!(
            (normal.x - hidpi.x).abs() < 0.01 && (normal.y - hidpi.y).abs() < 0.01,
            "100% {normal:?} 与 150% {hidpi:?} 的图块边长必须一致"
        );
        assert!(super::document::pattern_scale(1.5) > super::document::pattern_scale(1.0));
    }

    /// 反色图案：图案处挖空（透出填充），空白处全黑。
    #[test]
    fn inverted_pattern_complements_alpha() {
        let image = egui::ColorImage::from_rgba_unmultiplied([2, 1], &[0, 0, 0, 255, 0, 0, 0, 128]);
        let inverted = invert_pattern(image);
        let pixels = inverted.pixels();
        let first = pixels[0].to_srgba_unmultiplied();
        assert_eq!((first[0], first[1], first[2]), (0, 0, 0));
        assert_eq!(first[3], 0, "图案内部要透明，才能透出底层填充");
        let second = pixels[1].to_srgba_unmultiplied();
        assert!(
            (second[3] as i32 - 127).abs() <= 1,
            "半透明图案的补值应为 127"
        );
    }

    /// 图案贴图只保留 alpha（黑色笔刷）。
    #[test]
    fn pattern_bitmap_drops_its_colors() {
        let image = egui::ColorImage::from_rgba_unmultiplied([1, 1], &[255, 0, 0, 128]);
        let blackened = blacken_pattern(image);
        let pixel = blackened.pixels()[0].to_srgba_unmultiplied();
        assert_eq!((pixel[0], pixel[1], pixel[2]), (0, 0, 0));
        assert!((pixel[3] as i32 - 128).abs() <= 1);
    }

    /// 平铺 UV 用显示图块尺寸算重复次数：360pt 的图块铺 720pt = 2 次
    #[test]
    fn pattern_repeat_uv_counts_display_tiles() {
        let uv = pattern_repeat_uv(egui::vec2(720.0, 740.0), egui::vec2(360.0, 740.0));
        assert!((uv.max.x - 2.0).abs() < 1e-4);
        assert!((uv.max.y - 1.0).abs() < 1e-4);
    }
    /// 图案叠加强度必须按 soft-light 折算：白底完全不压暗、中灰底约一半、纯黑底不变。
    ///
    /// 若直接把 intensity 当 alpha，会比正确值深一大截。
    #[test]
    fn pattern_strength_follows_soft_light() {
        let white = BackgroundFill::Solid(Rgb::from_rgb(255, 255, 255));
        assert!(
            pattern_soft_light_alpha(&white, 0.55) < 1e-4,
            "白底不该被黑图案压暗"
        );
        let mid = BackgroundFill::Solid(Rgb::from_rgb(128, 128, 128));
        let alpha = pattern_soft_light_alpha(&mid, 0.55);
        assert!(
            (alpha - 0.274).abs() < 0.02,
            "中灰底的等效 alpha 应约为 0.274，实际 {alpha}"
        );
        let dark = BackgroundFill::Solid(Rgb::from_rgb(0, 0, 0));
        assert!((pattern_soft_light_alpha(&dark, 0.55) - 0.55).abs() < 1e-4);
        // 亮度越高图案越淡；0 强度永远不画。
        assert!(pattern_soft_light_alpha(&white, 1.0) < pattern_soft_light_alpha(&mid, 1.0));
        assert_eq!(pattern_soft_light_alpha(&mid, 0.0), 0.0);
    }
}
/// 背景文档（壁纸 JPEG / 图案 PNG-TGV）的贴图缓存与后台解码。
///
/// 壁纸原图动辄几千像素，绝不能在 UI 线程同步解码（同 `layout::backdrop` 的
/// 壁纸管线）。这里按「本地路径 + 用途」缓存：解码在线程里做，完成后
/// `request_repaint`，下一帧就能取到贴图。
///
/// - 图案（TGV / PNG）按「文档尺寸 × 1/4 × 设备像素比」光栅化，绘制端按
///   平铺又缩一次，图案变成文档的 1/16，就是用户看到的「图案太小太密」。
/// - 图案只保留 alpha、RGB 压成黑：图案用黑色笔刷画所有
///   形状，颜色交给叠加时的 tint / intensity。
/// - 缓存按帧号淘汰（[evict_stale]）：离开壁纸页后不再被点亮的贴图两帧后释放，
///   不会把一屏二十多张壁纸的显存一直攥着。
mod document {
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{self, Receiver, TryRecvError};
    use std::sync::{Mutex, OnceLock};

    use eframe::egui::{self, TextureHandle};

    use crate::store::chat_background::PATTERN_SCALE;

    /// 文档贴图的用途：决定解码尺寸、采样方式、要不要做反色蒙版。
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub(super) enum DocKind {
        /// 壁纸原图：cover 铺满，长边压到 [super::MAX_TEXTURE_SIDE]。
        Wallpaper,
        /// 壁纸缩略图：壁纸页格子只解 thumbnail 文件，不碰原图。
        Thumbnail,
        /// 图案图块：REPEAT 采样，按「文档 × 1/4 × 像素比」光栅化。
        Pattern,
        /// 反色图案图块：alpha 取反的黑色蒙版，用来把底层填充「挖」出来。
        PatternInverted,
    }

    impl DocKind {
        /// 图案要按图块重复采样：wrap_mode 必须烘进贴图本身。
        fn tiled(self) -> bool {
            matches!(self, Self::Pattern | Self::PatternInverted)
        }
    }

    /// 图案光栅化缩放：文档按 4 倍尺寸绘制，显示按 1/4；再乘设备像素比保持清晰
    /// （DIP 尺寸 × 物理像素比）。
    pub(super) fn pattern_scale(pixels_per_point: f32) -> f32 {
        (PATTERN_SCALE * pixels_per_point.clamp(0.5, 4.0)).clamp(0.125, 1.0)
    }

    /// 图案贴图的平铺边长（点）：贴图是「文档 × 0.25 × 像素比」的像素，
    pub(super) fn pattern_tile_points(texels: egui::Vec2, pixels_per_point: f32) -> egui::Vec2 {
        let ppp = pixels_per_point.clamp(0.5, 4.0);
        egui::vec2((texels.x / ppp).max(1.0), (texels.y / ppp).max(1.0))
    }

    /// 缓存键：图案按设备像素比分档（同一张图在 100% / 150% 屏上光栅化尺寸不同）。
    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    struct DocKey {
        path: PathBuf,
        kind: DocKind,
        /// 像素比 ×100（只对图案有意义）；壁纸 / 缩略图恒为 0。
        dpi: u16,
    }

    impl DocKey {
        fn new(path: &Path, kind: DocKind, pixels_per_point: f32) -> Self {
            let dpi = if kind.tiled() {
                (pixels_per_point.clamp(0.5, 4.0) * 100.0).round() as u16
            } else {
                0
            };
            Self {
                path: path.to_path_buf(),
                kind,
                dpi,
            }
        }
    }

    struct Cached {
        tex: TextureHandle,
        bytes: usize,
        used_pass: u64,
    }

    struct Pending {
        key: DocKey,
        rx: Receiver<Decoded>,
    }

    /// 解码结果（UI 线程只做上传）。
    pub(super) enum Decoded {
        Image(egui::ColorImage),
        Failed,
    }

    /// 同时在飞的解码上限：壁纸页一屏二十多格，一起解就是几百 MB 的峰值内存。
    const MAX_PENDING_DECODES: usize = 3;
    /// 贴图缓存预算（显存里的一份 RGBA）。
    const MAX_CACHED_BYTES: usize = 96 * 1024 * 1024;
    /// 多少帧没人请求就释放（2 帧 = 已经离开那一页）。
    const STALE_PASSES: u64 = 2;

    fn cache() -> &'static Mutex<HashMap<DocKey, Cached>> {
        static CACHE: OnceLock<Mutex<HashMap<DocKey, Cached>>> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn pending() -> &'static Mutex<Vec<Pending>> {
        static PENDING: OnceLock<Mutex<Vec<Pending>>> = OnceLock::new();
        PENDING.get_or_init(|| Mutex::new(Vec::new()))
    }

    /// 解不开的文档：同一路径反复失败没有意义，更不能每帧重试。
    fn failed() -> &'static Mutex<HashSet<DocKey>> {
        static FAILED: OnceLock<Mutex<HashSet<DocKey>>> = OnceLock::new();
        FAILED.get_or_init(|| Mutex::new(HashSet::new()))
    }

    fn touch(key: &DocKey, pass: u64) -> Option<TextureHandle> {
        let mut guard = cache().lock().ok()?;
        let entry = guard.get_mut(key)?;
        entry.used_pass = pass;
        Some(entry.tex.clone())
    }

    fn mark_failed(key: DocKey) {
        if let Ok(mut failed) = failed().lock() {
            failed.insert(key);
        }
    }

    fn is_failed(key: &DocKey) -> bool {
        failed()
            .lock()
            .map(|failed| failed.contains(key))
            .unwrap_or(false)
    }

    fn upload(ctx: &egui::Context, key: DocKey, image: egui::ColorImage, pass: u64) {
        let options = if key.kind.tiled() {
            egui::TextureOptions::LINEAR_REPEAT
        } else {
            egui::TextureOptions::LINEAR
        };
        let bytes = image.width() * image.height() * 4;
        let tex = ctx.load_texture("chat-background-document", image, options);
        if let Ok(mut cache) = cache().lock() {
            cache.insert(
                key,
                Cached {
                    tex,
                    bytes,
                    used_pass: pass,
                },
            );
        }
    }

    /// 收掉已经解完的槽（顺手把结果上传成贴图）。
    fn drain(ctx: &egui::Context, pass: u64) {
        let Ok(mut guard) = pending().lock() else {
            return;
        };
        let mut index = 0;
        while index < guard.len() {
            match guard[index].rx.try_recv() {
                Ok(Decoded::Image(image)) => {
                    let pending = guard.remove(index);
                    upload(ctx, pending.key, image, pass);
                }
                Ok(Decoded::Failed) => {
                    let pending = guard.remove(index);
                    eprintln!(
                        "[chat-background] 无法解码背景文档 {:?}（{:?}）",
                        pending.key.path, pending.key.kind
                    );
                    mark_failed(pending.key);
                }
                Err(TryRecvError::Empty) => index += 1,
                Err(TryRecvError::Disconnected) => {
                    let pending = guard.remove(index);
                    mark_failed(pending.key);
                }
            }
        }
    }

    /// 取文档贴图；还没有就排一次后台解码并返回 None。
    ///
    /// mime 决定图案的解码路径：application/x-tgwallpattern 是 gzip 的 SVG，
    /// 其余图案按图片；壁纸 / 缩略图不看 mime，按图片字节嗅探。
    /// 缓存命中时**不先 stat 文件**：壁纸页一屏二十多格，否则每格每帧都发一次
    /// `is_file()` 系统调用，白白占掉 UI 线程。
    pub(super) fn texture(
        ctx: &egui::Context,
        path: &Path,
        mime: &str,
        kind: DocKind,
        pixels_per_point: f32,
    ) -> Option<TextureHandle> {
        let key = DocKey::new(path, kind, pixels_per_point);
        let pass = ctx.cumulative_pass_nr();
        if let Some(tex) = touch(&key, pass) {
            return Some(tex);
        }
        if !path.is_file() {
            return None;
        }
        if is_failed(&key) {
            return None;
        }
        drain(ctx, pass);
        if let Some(tex) = touch(&key, pass) {
            return Some(tex);
        }
        let Ok(mut guard) = pending().lock() else {
            return None;
        };
        if guard.iter().any(|pending| pending.key == key) {
            return None;
        }
        // 壁纸原图已经落盘：直接同步解码上传，当帧就用高清图。
        // 壁纸同屏只有一张，阻塞一次解码可接受；图案/缩略图仍走后台队列。
        if kind == DocKind::Wallpaper {
            drop(guard);
            match decode(&key, mime) {
                Decoded::Image(image) => {
                    upload(ctx, key.clone(), image, pass);
                    return touch(&key, pass);
                }
                Decoded::Failed => {
                    mark_failed(key);
                    return None;
                }
            }
        }
        // 队列满了先不排：解码完成的槽会 request_repaint，下一帧再排这张。
        if guard.len() >= MAX_PENDING_DECODES {
            return None;
        }
        let (tx, rx) = mpsc::channel();
        let owner = key.clone();
        let mime = mime.to_string();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("chat-background-decode".to_string())
            .spawn(move || {
                let decoded = decode(&owner, &mime);
                let _ = tx.send(decoded);
                ctx.request_repaint();
            });
        guard.push(Pending { key, rx });
        None
    }

    fn decode(key: &DocKey, mime: &str) -> Decoded {
        let Ok(bytes) = std::fs::read(&key.path) else {
            return Decoded::Failed;
        };
        match key.kind {
            DocKind::Wallpaper | DocKind::Thumbnail => {
                let max_side = if key.kind == DocKind::Thumbnail {
                    super::THUMBNAIL_MAX_SIDE
                } else {
                    super::MAX_TEXTURE_SIDE
                };
                super::decode_image(&bytes, max_side).map_or(Decoded::Failed, Decoded::Image)
            }
            DocKind::Pattern | DocKind::PatternInverted => {
                let some_scale = pattern_scale(key.dpi as f32 / 100.0);
                let Some(image) = decode_pattern(&bytes, mime, some_scale) else {
                    return Decoded::Failed;
                };
                Decoded::Image(if key.kind == DocKind::PatternInverted {
                    super::invert_pattern(image)
                } else {
                    image
                })
            }
        }
    }

    /// 图案字节 → 显示尺寸的黑色图块（alpha = 图案覆盖度）。
    ///
    /// 静态预渲染的合成线程也直接调它：图案只在合成时解一次，**不把 CPU 像素常驻在
    /// 文档缓存里**——一屏二十多张图案每张 2-3 MB，常驻就是几十 MB 的额外内存。
    pub(super) fn decode_pattern(bytes: &[u8], mime: &str, scale: f32) -> Option<egui::ColorImage> {
        let image = if mime == crate::store::chat_background::TGWALL_PATTERN_MIME {
            decode_tgv(bytes, scale)
        } else {
            super::decode_raster_scaled(bytes, scale)
        }?;
        Some(super::blacken_pattern(image))
    }

    /// TGV → 贴图：gzip 解压出 SVG，再用 resvg 光栅化到**显示尺寸**
    /// （文档尺寸 × scale，scale 已含 1/4 与设备像素比）。
    fn decode_tgv(bytes: &[u8], scale: f32) -> Option<egui::ColorImage> {
        use std::io::Read;

        let mut svg = Vec::new();
        let mut decoder = flate2::read::GzDecoder::new(bytes);
        if decoder.read_to_end(&mut svg).is_err() || svg.is_empty() {
            return None;
        }
        let text = String::from_utf8(svg).ok()?;
        let tree = resvg::usvg::Tree::from_str(&text, &resvg::usvg::Options::default()).ok()?;
        let size = tree.size();
        if size.width() <= 0.0 || size.height() <= 0.0 {
            return None;
        }
        let width = (size.width() * scale).round().max(1.0) as u32;
        let height = (size.height() * scale).round().max(1.0) as u32;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)?;
        let transform = resvg::tiny_skia::Transform::from_scale(
            width as f32 / size.width(),
            height as f32 / size.height(),
        );
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        for pixel in pixmap.pixels() {
            let color = pixel.demultiply();
            rgba.extend_from_slice(&[color.red(), color.green(), color.blue(), color.alpha()]);
        }
        Some(egui::ColorImage::from_rgba_unmultiplied(
            [width as usize, height as usize],
            &rgba,
        ))
    }

    /// 释放最近没人请求的文档贴图（每帧在聊天区调一次；同一 pass 内只做一次）。
    pub(super) fn evict_stale(ctx: &egui::Context) {
        static LAST_EVICT: AtomicU64 = AtomicU64::new(u64::MAX);
        let pass = ctx.cumulative_pass_nr();
        if LAST_EVICT.swap(pass, Ordering::Relaxed) == pass {
            return;
        }
        let Ok(mut cache) = cache().lock() else {
            return;
        };
        cache.retain(|_, entry| pass.saturating_sub(entry.used_pass) <= STALE_PASSES);
        let mut bytes: usize = cache.values().map(|entry| entry.bytes).sum();
        if bytes <= MAX_CACHED_BYTES {
            return;
        }
        let mut entries: Vec<(u64, usize, DocKey)> = cache
            .iter()
            .map(|(key, entry)| (entry.used_pass, entry.bytes, key.clone()))
            .collect();
        entries.sort_by_key(|(used_pass, _, _)| *used_pass);
        for (_, size, key) in entries {
            if bytes <= MAX_CACHED_BYTES {
                break;
            }
            cache.remove(&key);
            bytes = bytes.saturating_sub(size);
        }
    }
}

/// 图案类背景的静态预渲染：填充 + 平铺图案 + intensity 合成成一张贴图后缓存。
///
/// 为什么不能每帧画：
/// - 「渐变 / 纯色 fill + 半透明 doodle pattern」是两层混合，反色模式还要第三层压暗；
/// - 每层都要查一次贴图缓存（全局 Mutex + PathBuf 键）、算一次平铺 UV；
/// - 壁纸页一屏二十多格，加上默认壁纸预览卡就是几十层重叠，debug 构建下
///   FRAME 直接干到 33-50ms（实际使用 FPS 26-39）。
///
/// 这里在**第一次**绘制某个「背景 × 明暗 × 目标像素尺寸 × 设备像素比」时，在线程里把
/// 三层压成一张 RGBA 图片：图案按图块整数重复采样（图案的显示图块边长换算成物理像素后
/// 正好等于贴图像素数，所以是 1:1 取样、不需要任何 UV），强度按 soft-light 折算成等效
/// alpha 一并烘进去。之后每帧只剩一个带圆角的贴图矩形。
///
/// 失效与释放：
/// - 键里带背景 id + 结构签名（填充 / 强度 / 反色 / 文档）+ 明暗 + 像素尺寸 + 像素比，
///   窗口 resize、切主题、换壁纸都会得到新键，**不会复用错误的缓存**；
/// - 每张记录最近一次被请求的 pass，离开壁纸页两帧后按预算 LRU 淘汰（同文档贴图规则）。
mod composed {
    use std::collections::{HashMap, HashSet};
    use std::sync::mpsc::{self, Receiver, TryRecvError};
    use std::sync::{Mutex, OnceLock};

    use eframe::egui::{self, Color32, Rect, TextureHandle, Ui};

    use super::document;
    use crate::paint::Rgb;
    use crate::store::chat_background::{
        freeform_rgba, BackgroundFill, BackgroundKind, ChatBackgroundView, FREEFORM_SIZE,
    };

    /// 合成结果的长边上限：超过它的矩形（超宽屏 × 高 DPI）不合成，调用方退回逐层绘制。
    /// 4096² × 4 B ≈ 64 MB 一张，再大不如不进缓存。
    const MAX_SIDE: u32 = 4096;
    /// 合成贴图总预算（每张都是 RGBA）。
    const MAX_BYTES: usize = 64 * 1024 * 1024;
    /// 多少个 pass 没人请求就释放（2 = 已经离开那一页）。
    const STALE_PASSES: u64 = 2;
    /// 同时在飞的合成任务上限：一屏二十多格一起合成本身也抢 CPU，分几帧铺完更稳。
    const MAX_PENDING: usize = 3;
    /// 格子底部渐隐的底边黑色不透明度（25% 黑 = 64/255）。
    const FADE_BOTTOM_ALPHA: f32 = 64.0;

    /// 填充的**拥有所有权**版本（跨线程交给合成线程；配色最多 4 个，clone 一次很小）。
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum FillSpec {
        Solid(Rgb),
        Gradient {
            top: Rgb,
            bottom: Rgb,
            rotation: i32,
        },
        Freeform(Vec<Rgb>),
    }

    /// 一次合成任务里不变的参数。
    struct ComposeArgs {
        /// 正常模式：黑图案的等效 alpha = intensity × (1 - 底色亮度)。
        soft_light: f32,
        inverted: bool,
        strength: f32,
        /// 把壁纸页格子底部的黑色渐隐也烘进这张图（见 [super::paint_tile_bottom_fade] 的规格）：
        /// 否则每格还要多一层全格大小的贴图混合，一屏二十多格就多画了一整窗。
        faded: bool,
        width: u32,
        height: u32,
    }

    /// 合成结果的缓存键。
    #[derive(Clone, PartialEq, Eq, Hash, Debug)]
    struct Key {
        signature: u64,
        dark: bool,
        /// 像素比 ×100。
        dpi: u16,
        /// 是否烘进了底部渐隐。
        faded: bool,
        width: u32,
        height: u32,
    }

    struct Entry {
        tex: TextureHandle,
        bytes: usize,
        used_pass: u64,
    }

    struct Pending {
        key: Key,
        rx: Receiver<egui::ColorImage>,
    }

    #[derive(Default)]
    struct State {
        cache: HashMap<Key, Entry>,
        pending: Vec<Pending>,
        failed: HashSet<Key>,
        last_drain: u64,
    }

    fn state() -> &'static Mutex<State> {
        static STATE: OnceLock<Mutex<State>> = OnceLock::new();
        STATE.get_or_init(|| Mutex::new(State::default()))
    }

    /// 这个矩形能不能走静态预渲染（超过上限的超级宽屏退回逐层绘制）。
    pub(super) fn supports(rect: Rect, pixels_per_point: f32) -> bool {
        pixel_size(rect, pixels_per_point).is_some()
    }

    /// 目标物理像素尺寸；超过 [MAX_SIDE] 或尺寸不可用时返回 None。
    fn pixel_size(rect: Rect, pixels_per_point: f32) -> Option<(u32, u32)> {
        let ppp = pixels_per_point.clamp(0.5, 4.0);
        let width = (rect.width() * ppp).round().max(1.0) as u32;
        let height = (rect.height() * ppp).round().max(1.0) as u32;
        (width <= MAX_SIDE && height <= MAX_SIDE).then_some((width, height))
    }

    /// 取图案背景的静态贴图；没有（还没合成完 / 图案文档没就绪）返回 None。
    pub(super) fn texture(
        ui: &Ui,
        view: &ChatBackgroundView,
        dark: bool,
        rect: Rect,
    ) -> Option<TextureHandle> {
        texture_with(ui, view, dark, rect, false)
    }

    /// 同 [texture]，额外把壁纸页格子的底部渐隐烘进图里（每格省掉一层全格贴图混合）。
    pub(super) fn texture_faded(
        ui: &Ui,
        view: &ChatBackgroundView,
        dark: bool,
        rect: Rect,
    ) -> Option<TextureHandle> {
        texture_with(ui, view, dark, rect, true)
    }

    fn texture_with(
        ui: &Ui,
        view: &ChatBackgroundView,
        dark: bool,
        rect: Rect,
        faded: bool,
    ) -> Option<TextureHandle> {
        let BackgroundKind::Pattern {
            fill, intensity, ..
        } = &view.kind
        else {
            return None;
        };
        let ctx = ui.ctx();
        let ppp = ctx.pixels_per_point();
        let (width, height) = pixel_size(rect, ppp)?;
        let key = Key {
            signature: signature(view),
            dark,
            dpi: (ppp.clamp(0.5, 4.0) * 100.0).round() as u16,
            faded,
            width,
            height,
        };
        let pass = ctx.cumulative_pass_nr();
        drain(ctx, pass);
        if let Some(tex) = touch(&key, pass) {
            return Some(tex);
        }
        if is_failed(&key) {
            return None;
        }
        // 缓存未命中（窗口尺寸变了 / 模糊值变了）时先用同一背景最近的一张整图垫着，
        // 新图后台合成完再替换，不闪回底色。
        let fallback = (!faded)
            .then(|| {
                state().lock().ok().and_then(|guard| {
                    guard
                        .cache
                        .iter()
                        .filter(|(k, _)| !k.faded && k.dark == dark && k.signature == key.signature)
                        .max_by_key(|(_, entry)| entry.used_pass)
                        .map(|(_, entry)| entry.tex.clone())
                })
            })
            .flatten();
        let spec = fill_spec(fill)?;
        let inverted = matches!(&view.kind, BackgroundKind::Pattern { inverted: true, .. });
        let strength = ((*intensity).clamp(0, 100) as f32) / 100.0;
        let soft_light = super::pattern_soft_light_alpha(fill, strength);
        // 图案文档还没落盘：这一帧只画填充，并排一次下载（按 file_id 去重）。
        let Some(path) = super::full_document_path(view) else {
            super::request_document_download(view);
            return None;
        };
        // 图案在合成线程里按「正片」尺寸解一次（黑色 + alpha = 图案覆盖度）：反色模式只是
        // 合成时把填充留在图案内部，不需要另一张 alpha 取反的贴图，也不占常驻 CPU 像素。
        request(
            key,
            path,
            view.mime.clone(),
            document::pattern_scale(ppp),
            spec,
            ComposeArgs {
                soft_light,
                inverted,
                strength,
                faded,
                width,
                height,
            },
            ctx.clone(),
        );
        fallback
    }

    fn touch(key: &Key, pass: u64) -> Option<TextureHandle> {
        let mut guard = state().lock().ok()?;
        let entry = guard.cache.get_mut(key)?;
        entry.used_pass = pass;
        Some(entry.tex.clone())
    }

    fn is_failed(key: &Key) -> bool {
        state()
            .lock()
            .map(|state| state.failed.contains(key))
            .unwrap_or(false)
    }

    /// 排一次后台合成（同一帧同一键只排一次，超过 [MAX_PENDING] 就等下一帧）。
    fn request(
        key: Key,
        path: std::path::PathBuf,
        mime: String,
        scale: f32,
        fill: FillSpec,
        args: ComposeArgs,
        ctx: egui::Context,
    ) {
        let Ok(mut state) = state().lock() else {
            return;
        };
        if state.pending.len() >= MAX_PENDING
            || state.pending.iter().any(|pending| pending.key == key)
        {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("chat-background-compose".to_string())
            .spawn(move || {
                // 图案文件在合成线程里读 + 解码：UI 线程只负责上传合成结果。
                if let Ok(bytes) = std::fs::read(&path) {
                    if let Some(pattern) = document::decode_pattern(&bytes, &mime, scale) {
                        let image = compose(&fill, &pattern, &args);
                        let _ = tx.send(image);
                    }
                }
                ctx.request_repaint();
            });
        if spawned.is_ok() {
            state.pending.push(Pending { key, rx });
        }
    }

    /// 收掉已经合成完的槽，并把结果上传成贴图（每帧最多做一次）。
    fn drain(ctx: &egui::Context, pass: u64) {
        let Ok(mut guard) = state().lock() else {
            return;
        };
        if guard.last_drain == pass {
            return;
        }
        guard.last_drain = pass;
        let mut index = 0;
        while index < guard.pending.len() {
            match guard.pending[index].rx.try_recv() {
                Ok(image) => {
                    let pending = guard.pending.remove(index);
                    let bytes = image.width() * image.height() * 4;
                    let tex = ctx.load_texture(
                        "chat-background-composed",
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    guard.cache.insert(
                        pending.key,
                        Entry {
                            tex,
                            bytes,
                            used_pass: pass,
                        },
                    );
                }
                Err(TryRecvError::Empty) => index += 1,
                Err(TryRecvError::Disconnected) => {
                    let pending = guard.pending.remove(index);
                    guard.failed.insert(pending.key);
                }
            }
        }
    }

    /// 释放离开页面后没人再请求的合成贴图，并按预算做 LRU。
    pub(super) fn evict_stale(ctx: &egui::Context) {
        let pass = ctx.cumulative_pass_nr();
        // 顺手把已完成的结果收掉：离开壁纸页后才解完的那几张不该一直挂在 pending 里。
        drain(ctx, pass);
        let Ok(mut guard) = state().lock() else {
            return;
        };
        guard
            .cache
            // 只淘汰壁纸页格子（faded）的过期图；整块背景（聊天区 / 预览卡 / 全屏）常驻，
            // 被播放器等覆盖层挡住几帧后不再被丢掉重合成（否则会表现为「背景又糊又重渲染」）。
            // 整块背景仍受下面的 MAX_BYTES LRU 预算约束。
            .retain(|key, entry| {
                !key.faded || pass.saturating_sub(entry.used_pass) <= STALE_PASSES
            });
        let mut bytes: usize = guard.cache.values().map(|entry| entry.bytes).sum();
        if bytes <= MAX_BYTES {
            return;
        }
        let mut entries: Vec<(u64, usize, Key)> = guard
            .cache
            .iter()
            .map(|(key, entry)| (entry.used_pass, entry.bytes, key.clone()))
            .collect();
        entries.sort_by_key(|(used_pass, _, _)| *used_pass);
        for (_, size, key) in entries {
            if bytes <= MAX_BYTES {
                break;
            }
            guard.cache.remove(&key);
            bytes = bytes.saturating_sub(size);
        }
    }

    /// 把「填充 + 平铺图案 + intensity」压成一张不透明图片。
    ///
    /// 两种模式的等价关系（与逐层绘制出来的像素一致）：
    /// - 正常：黑图案以 alpha × soft_light 压在填充上 → out = fill × (1 - a·soft_light)；
    /// - 反色：图案处挖空（保留填充）、再整体压 1 - intensity 的黑
    ///   → out = fill × a × intensity。
    fn compose(
        fill: &FillSpec,
        pattern: &egui::ColorImage,
        args: &ComposeArgs,
    ) -> egui::ColorImage {
        let pattern_width = pattern.width().max(1);
        let pattern_height = pattern.height().max(1);
        let source = pattern.pixels();
        // freeform 的 50×50 底图一次任务只生成一次（不是每像素）。
        let freeform = match fill {
            FillSpec::Freeform(colors) => Some(freeform_rgba(colors)),
            _ => None,
        };
        // 底部渐隐（壁纸页格子）：覆盖下 60% 高度、底边 25% 黑，与页面上的 ramp 贴图规格一致。
        let fade_start = args.height as f32 * 0.4;
        let fade_height = (args.height as f32 * 0.6).max(1.0);
        let mut pixels = Vec::with_capacity(args.width as usize * args.height as usize);
        for y in 0..args.height {
            let fade_keep = if args.faded && y as f32 >= fade_start {
                1.0 - ((y as f32 + 0.5 - fade_start) / fade_height).clamp(0.0, 1.0)
                    * (FADE_BOTTOM_ALPHA / 255.0)
            } else {
                1.0
            };
            for x in 0..args.width {
                let base = fill_at(fill, freeform.as_deref(), x, y, args.width, args.height);
                let index = (y % pattern_height as u32) as usize * pattern_width
                    + (x % pattern_width as u32) as usize;
                let alpha = source
                    .get(index)
                    .map_or(0.0, |texel| texel.to_srgba_unmultiplied()[3] as f32 / 255.0);
                let keep = if args.inverted {
                    alpha * args.strength
                } else {
                    1.0 - alpha * args.soft_light
                };
                let keep = keep * fade_keep;
                pixels.push(Color32::from_rgb(
                    scale(base.0, keep),
                    scale(base.1, keep),
                    scale(base.2, keep),
                ));
            }
        }
        egui::ColorImage::new([args.width as usize, args.height as usize], pixels)
    }

    /// 某个像素的底色（渐变按 [super::paint_fill] 同一套轴语义）。
    fn fill_at(
        fill: &FillSpec,
        freeform: Option<&[u8]>,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> (u8, u8, u8) {
        match fill {
            FillSpec::Solid(color) => (color.r, color.g, color.b),
            FillSpec::Gradient {
                top,
                bottom,
                rotation,
            } => {
                let axis = ((*rotation % 360) + 360) % 360;
                let vertical = !(45..315).contains(&axis) || (135..225).contains(&axis);
                let (start, end, t) = if vertical {
                    let (start, end) = if (135..225).contains(&axis) {
                        (*bottom, *top)
                    } else {
                        (*top, *bottom)
                    };
                    (start, end, (y as f32 + 0.5) / height.max(1) as f32)
                } else {
                    let (start, end) = if (225..315).contains(&axis) {
                        (*bottom, *top)
                    } else {
                        (*top, *bottom)
                    };
                    (start, end, (x as f32 + 0.5) / width.max(1) as f32)
                };
                lerp_rgb(start, end, t)
            }
            FillSpec::Freeform(_) => freeform
                .filter(|map| map.len() >= FREEFORM_SIZE * FREEFORM_SIZE * 4)
                .map_or((0, 0, 0), |map| sample_square(map, x, y, width, height)),
        }
    }

    /// 50×50 的 freeform 底图双线性放大到目标尺寸（与 GPU LINEAR 采样一致）。
    fn sample_square(map: &[u8], x: u32, y: u32, width: u32, height: u32) -> (u8, u8, u8) {
        let side = FREEFORM_SIZE;
        let u = ((x as f32 + 0.5) / width.max(1) as f32).clamp(0.0, 1.0) * (side - 1) as f32;
        let v = ((y as f32 + 0.5) / height.max(1) as f32).clamp(0.0, 1.0) * (side - 1) as f32;
        let x0 = (u.floor() as usize).min(side - 1);
        let y0 = (v.floor() as usize).min(side - 1);
        let x1 = (x0 + 1).min(side - 1);
        let y1 = (y0 + 1).min(side - 1);
        let fx = u - x0 as f32;
        let fy = v - y0 as f32;
        let at = |sx: usize, sy: usize| -> (f32, f32, f32) {
            let index = (sy * side + sx) * 4;
            (
                map[index] as f32,
                map[index + 1] as f32,
                map[index + 2] as f32,
            )
        };
        let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
        let mix = |p: f32, q: f32, r: f32, s: f32| {
            let top = p * (1.0 - fx) + q * fx;
            let bottom = r * (1.0 - fx) + s * fx;
            top * (1.0 - fy) + bottom * fy
        };
        (
            clamp255(mix(a.0, b.0, c.0, d.0)),
            clamp255(mix(a.1, b.1, c.1, d.1)),
            clamp255(mix(a.2, b.2, c.2, d.2)),
        )
    }

    fn lerp_rgb(from: Rgb, to: Rgb, t: f32) -> (u8, u8, u8) {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| {
            (a as f32 * (1.0 - t) + b as f32 * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        (mix(from.r, to.r), mix(from.g, to.g), mix(from.b, to.b))
    }

    fn clamp255(value: f32) -> u8 {
        value.round().clamp(0.0, 255.0) as u8
    }

    /// 单通道乘保持系数（黑图案只压暗、不染色）。
    fn scale(channel: u8, keep: f32) -> u8 {
        clamp255(channel as f32 * keep.clamp(0.0, 1.0))
    }

    /// 背景的填充 → 合成线程用的拥有所有权描述。
    fn fill_spec(fill: &BackgroundFill) -> Option<FillSpec> {
        match fill {
            BackgroundFill::Solid(color) => Some(FillSpec::Solid(*color)),
            BackgroundFill::Gradient {
                top,
                bottom,
                rotation,
            } => Some(FillSpec::Gradient {
                top: *top,
                bottom: *bottom,
                rotation: *rotation,
            }),
            // 配色最多 4 个：合成线程需要拥有所有权，这里 clone 一次很小（H11 允许）。
            BackgroundFill::Freeform(colors) => {
                (!colors.is_empty()).then(|| FillSpec::Freeform(colors.clone()))
            }
            BackgroundFill::Unknown => None,
        }
    }

    /// 背景结构签名：填充颜色 / 强度 / 反色 / 文档变了就是另一张缓存。
    ///
    /// 用 FNV-1a 把结构压成一个 u64，键里再叠明暗 / 尺寸 / 像素比——
    /// 切壁纸、切主题、改强度、拖窗口大小都不会命中旧缓存。
    fn signature(view: &ChatBackgroundView) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        {
            let mut push = |value: u64| {
                hash ^= value;
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            };
            push(view.id as u64);
            push(view.file_id as u64);
            match &view.kind {
                BackgroundKind::Pattern {
                    fill,
                    intensity,
                    inverted,
                    is_moving,
                } => {
                    push(1);
                    push_fill(&mut push, fill);
                    push(*intensity as u64);
                    push(u64::from(*inverted));
                    push(u64::from(*is_moving));
                }
                _ => push(0),
            }
            for byte in view.mime.as_bytes() {
                push(u64::from(*byte));
            }
        }
        hash
    }

    fn push_fill(push: &mut impl FnMut(u64), fill: &BackgroundFill) {
        match fill {
            BackgroundFill::Solid(color) => {
                push(1);
                push(u64::from(color.to_u32()));
            }
            BackgroundFill::Gradient {
                top,
                bottom,
                rotation,
            } => {
                push(2);
                push(u64::from(top.to_u32()));
                push(u64::from(bottom.to_u32()));
                push(*rotation as u64);
            }
            BackgroundFill::Freeform(colors) => {
                push(3);
                push(colors.len() as u64);
                for color in colors {
                    push(u64::from(color.to_u32()));
                }
            }
            BackgroundFill::Unknown => push(0),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// alpha 序列 → 黑色图案贴图（与解出来的图案同一种像素格式）。
        fn pattern(width: usize, height: usize, alpha: &[u8]) -> egui::ColorImage {
            let pixels = alpha
                .iter()
                .map(|value| Color32::from_rgba_premultiplied(0, 0, 0, *value))
                .collect();
            egui::ColorImage::new([width, height], pixels)
        }

        fn args(width: u32, height: u32) -> ComposeArgs {
            ComposeArgs {
                soft_light: 0.5,
                inverted: false,
                strength: 0.8,
                faded: false,
                width,
                height,
            }
        }

        fn rgb(image: &egui::ColorImage, x: usize) -> [u8; 3] {
            let [r, g, b, _] = image.pixels()[x].to_srgba_unmultiplied();
            [r, g, b]
        }

        /// 正常模式：黑图案按 alpha × soft_light 压暗填充，透明处保持填充原色。
        #[test]
        fn composition_bakes_the_pattern_into_the_fill() {
            let fill = FillSpec::Solid(Rgb::from_rgb(255, 255, 255));
            let image = compose(&fill, &pattern(2, 1, &[255, 0]), &args(2, 1));
            assert_eq!(rgb(&image, 0), [128, 128, 128], "不透明处应压到一半");
            assert_eq!(rgb(&image, 1), [255, 255, 255], "透明处的填充不能变");
        }

        /// 反色模式：填充只在图案内部出现，其余全黑（等价于 mask + 黑底）。
        #[test]
        fn inverted_pattern_keeps_fill_only_inside_the_doodle() {
            let fill = FillSpec::Solid(Rgb::from_rgb(255, 255, 255));
            let compose_args = ComposeArgs {
                inverted: true,
                ..args(2, 1)
            };
            let image = compose(&fill, &pattern(2, 1, &[255, 0]), &compose_args);
            assert_eq!(
                rgb(&image, 0),
                [204, 204, 204],
                "图案内部保留填充 × intensity"
            );
            assert_eq!(rgb(&image, 1), [0, 0, 0], "图案外必须是黑的");
        }

        /// 图案按图块整数重复：4×2 的目标上，2×1 的图块要重复两遍。
        #[test]
        fn pattern_tile_repeats_across_the_rect() {
            let fill = FillSpec::Solid(Rgb::from_rgb(40, 60, 80));
            let image = compose(&fill, &pattern(2, 1, &[255, 0]), &args(4, 2));
            assert_eq!(image.width(), 4);
            assert_eq!(image.height(), 2);
            for y in 0..2 {
                for x in 0..4 {
                    let expected = if x % 2 == 0 {
                        [20, 30, 40]
                    } else {
                        [40, 60, 80]
                    };
                    assert_eq!(rgb(&image, y * 4 + x), expected, "({x},{y}) 出现平铺错位");
                }
            }
        }

        /// 渐变填充逐像素插值：顶端是第一色、底端明显更接近第二色。
        #[test]
        fn gradient_fill_interpolates_down_the_rect() {
            let fill = FillSpec::Gradient {
                top: Rgb::from_rgb(0, 0, 0),
                bottom: Rgb::from_rgb(255, 255, 255),
                rotation: 0,
            };
            let image = compose(&fill, &pattern(1, 1, &[0]), &args(1, 4));
            // 按像素中心取样：第一行是 t = 0.125 → 32（与 GPU 对 1×N ramp 的线性采样一致）。
            assert!(rgb(&image, 0)[0] <= 34, "顶端应接近第一色");
            assert!(rgb(&image, 3)[0] > 150, "底端应明显更亮");
        }

        /// 键必须带全「背景 + 明暗 + 尺寸 + 像素比」：任何一项变了都不能命中旧缓存。
        #[test]
        fn cache_key_separates_background_theme_and_size() {
            let view = ChatBackgroundView::from_background(
                &serde_json::json!({
                    "id": 7,
                    "type": {
                        "@type": "backgroundTypePattern",
                        "fill": { "@type": "backgroundFillSolid", "color": 0x112233 },
                        "intensity": 55,
                        "is_inverted": false,
                        "is_moving": false
                    }
                }),
                0,
            )
            .expect("解析图案背景");
            let base = Key {
                signature: signature(&view),
                dark: false,
                dpi: 100,
                faded: false,
                width: 200,
                height: 150,
            };
            let mut themed = base.clone();
            themed.dark = true;
            assert_ne!(base, themed, "明暗切换必须换缓存");
            let mut resized = base.clone();
            resized.width = 201;
            assert_ne!(base, resized, "resize 必须换缓存");
            let mut hidpi = base.clone();
            hidpi.dpi = 150;
            assert_ne!(base, hidpi, "像素比切换必须换缓存");
            let stronger = ChatBackgroundView::from_background(
                &serde_json::json!({
                    "id": 7,
                    "type": {
                        "@type": "backgroundTypePattern",
                        "fill": { "@type": "backgroundFillSolid", "color": 0x112233 },
                        "intensity": 80,
                        "is_inverted": false,
                        "is_moving": false
                    }
                }),
                0,
            )
            .expect("解析图案背景");
            assert_ne!(
                signature(&view),
                signature(&stronger),
                "改了 intensity 不能复用旧合成图"
            );
        }

        /// 超过长边上限的目标尺寸不合成（调用方退回逐层绘制），避免一张几十 MB 的贴图。
        #[test]
        fn oversize_targets_are_not_composed() {
            let huge = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(4000.0, 3000.0));
            assert!(!supports(huge, 1.5));
            assert!(supports(huge, 1.0));
            assert_eq!(pixel_size(huge, 1.0), Some((4000, 3000)));
        }
    }
}

/// 释放最近没人请求的文档贴图与合成贴图（离开壁纸页后显存要降下来）。
///
/// 由聊天区每帧调一次（`layout::backdrop` 的绘制入口），同一帧只真正执行一次。
pub fn evict_stale_textures(ctx: &egui::Context) {
    document::evict_stale(ctx);
    composed::evict_stale(ctx);
}

/// 图片字节 → `ColorImage`（PNG / JPEG）；长边超过 `max_side` 时先等比缩小。
///
/// 壁纸原图动辄 2560×1440 以上，整张上传是十几 MB 显存；缩略图与壁纸页格子
/// 走 [document::DocKind::Thumbnail] + 更小的 `max_side`，原图只在大尺寸视图里解。
fn decode_image(bytes: &[u8], max_side: u32) -> Option<egui::ColorImage> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let longest = width.max(height);
    let image = if longest > max_side {
        let scale = max_side as f32 / longest as f32;
        let target_w = ((width as f32 * scale).round() as u32).max(1);
        let target_h = ((height as f32 * scale).round() as u32).max(1);
        image::imageops::resize(
            &image,
            target_w,
            target_h,
            image::imageops::FilterType::Triangle,
        )
    } else {
        image
    };
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}

/// 图案位图（PNG）→ 显示尺寸：和 TGV 一样按「文档 × 1/4 × 像素比」缩放
/// （`pattern_01.png` 也是 1440×2960，不缩就比 TGV 图案大 4 倍）。
fn decode_raster_scaled(bytes: &[u8], scale: f32) -> Option<egui::ColorImage> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let target_w = ((width as f32 * scale).round() as u32).max(1);
    let target_h = ((height as f32 * scale).round() as u32).max(1);
    let image = if (target_w, target_h) == (width, height) {
        image
    } else {
        image::imageops::resize(
            &image,
            target_w,
            target_h,
            image::imageops::FilterType::Triangle,
        )
    };
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}

/// 图案只保留 alpha：用黑色笔刷画所有形状，颜色由叠加时的 tint 决定。
fn blacken_pattern(image: egui::ColorImage) -> egui::ColorImage {
    let resolution = image.resolution();
    let pixels = image
        .pixels()
        .iter()
        .map(|pixel| {
            let alpha = pixel.to_srgba_unmultiplied()[3];
            egui::Color32::from_rgba_premultiplied(0, 0, 0, alpha)
        })
        .collect();
    egui::ColorImage::new(resolution, pixels)
}

/// 反色图案：alpha 取反的黑色蒙版。
///
/// 让底层填充只出现在图案内部；egui 没有 mask，用「alpha 互补的黑色图块」盖在填充上就是
/// 等价结果：图案处（alpha 0）透出填充，空白处（alpha 255）全黑。
fn invert_pattern(image: egui::ColorImage) -> egui::ColorImage {
    let resolution = image.resolution();
    let pixels = image
        .pixels()
        .iter()
        .map(|pixel| {
            let alpha = pixel.to_srgba_unmultiplied()[3];
            egui::Color32::from_rgba_premultiplied(0, 0, 0, 255 - alpha)
        })
        .collect();
    egui::ColorImage::new(resolution, pixels)
}

/// 背景贴图长边上限（4K 屏全屏预览也够用；再大只是白占显存）。
const MAX_TEXTURE_SIDE: u32 = 2560;
/// 壁纸缩略图贴图长边上限：thumbnail 文件只有 128/320，这里只兜底异常大图。
const THUMBNAIL_MAX_SIDE: u32 = 512;

/// 背景文档（壁纸原图 / 图案图块）的贴图：没有就排后台解码。
///
/// 只用原图（`files: full`）：缩略图是方形裁切图，
/// 铺满全屏会拉花，只在小尺寸格子与占位里用（见 [paint_preview]）。
///
/// 图案按「文档 × 1/4」的显示边长平铺（[document::pattern_tile_points]）；
/// 反色图案取 alpha 互补的黑色蒙版。
pub fn document_texture(ui: &Ui, view: &ChatBackgroundView) -> Option<TextureHandle> {
    let kind = match &view.kind {
        BackgroundKind::Wallpaper { .. } => document::DocKind::Wallpaper,
        BackgroundKind::Pattern { inverted, .. } => {
            if *inverted {
                document::DocKind::PatternInverted
            } else {
                document::DocKind::Pattern
            }
        }
        _ => return None,
    };
    let path = full_document_path(view)?;
    document::texture(
        ui.ctx(),
        &path,
        &view.mime,
        kind,
        ui.ctx().pixels_per_point(),
    )
}

/// 图案背景整块静态合成图（全屏页头渐隐带重放同一张图用）；没合成完返回 None。
pub fn pattern_texture(
    ui: &Ui,
    view: &ChatBackgroundView,
    dark: bool,
    rect: Rect,
) -> Option<TextureHandle> {
    composed::texture(ui, view, dark, rect)
}

/// 小尺寸预览的文档贴图：壁纸取缩略图（不碰原图），图案取图块。
fn preview_texture(ui: &Ui, view: &ChatBackgroundView) -> Option<TextureHandle> {
    match &view.kind {
        BackgroundKind::Wallpaper { .. } => thumbnail_texture(ui, view),
        BackgroundKind::Pattern { .. } => document_texture(ui, view),
        _ => None,
    }
}

/// 壁纸缩略图贴图（`document.thumbnail.file`）；没下载就走头像下载队列。
///
/// 缩略图文件只有 128/320 像素，解码与显存都可以忽略；原图（几 MB 的 JPEG +
/// 2560 长边 ≈ 14 MB 显存）留给预览卡和全屏。
fn thumbnail_texture(ui: &Ui, view: &ChatBackgroundView) -> Option<TextureHandle> {
    let thumb = view.thumb.as_ref()?;
    let path = crate::ui::pages::message::media_cache::resolve_local(
        thumb.file_id,
        thumb.local_path.as_deref(),
    );
    let tex = path.as_deref().and_then(|path| {
        document::texture(
            ui.ctx(),
            path,
            "",
            document::DocKind::Thumbnail,
            ui.ctx().pixels_per_point(),
        )
    });
    if tex.is_none() && thumb.file_id > 0 {
        crate::ui::components::avatars::request_download(
            thumb.file_id,
            crate::tdlib::queue::Priority::Normal,
        );
    }
    tex
}

/// 原图本地路径：先看会话快照，再问全局 `media_files`（`updateFile` 落盘后写这里）。
fn full_document_path(view: &ChatBackgroundView) -> Option<PathBuf> {
    if let Some(path) = view.local_path.as_deref().filter(|path| path.is_file()) {
        return Some(path.to_path_buf());
    }
    crate::ui::pages::message::media_cache::resolve_local(view.file_id, None)
}

/// 原图未就绪时的缩略图占位：按 cover **铺满整块**，并受容器圆角裁剪。
///
/// 缩略图是 128×128 的方形 cover 贴图，铺进 4:3 卡片时走 cover_uv 裁掉上下：
/// 宽高比不变（不是把方图拉成宽屏），而是按 `object-fit: cover` 铺满。
/// 列表格子 / 全屏预览在「原图还在下载」时看到的就是这张铺满的缩略图，
/// 而不是居中一小块方图。
fn paint_thumb_placeholder(ui: &Ui, rect: Rect, corners: CornerRadius, view: &ChatBackgroundView) {
    let Some(thumb) = view.thumb.as_ref() else {
        return;
    };
    let path = crate::ui::pages::message::media_cache::resolve_local(
        thumb.file_id,
        thumb.local_path.as_deref(),
    );
    let texture = path.as_deref().and_then(|path| {
        document::texture(
            ui.ctx(),
            path,
            "",
            document::DocKind::Thumbnail,
            ui.ctx().pixels_per_point(),
        )
    });
    if let Some(tex) = texture {
        let uv = cover_uv(rect.size(), tex.resolution_vec2());
        paint_texture_rounded(ui, rect, corners, &tex, uv, Color32::WHITE);
        return;
    }
    // 缩略图还没落盘：和头像共用同一条下载队列，先把文件取下来。
    if thumb.file_id > 0 {
        crate::ui::components::avatars::request_download(
            thumb.file_id,
            crate::tdlib::queue::Priority::High,
        );
    }
    // 连缩略图文件都没有：画一个小 spinner，明确告诉用户「还在取」。
    let side = (rect.width().min(rect.height()) * 0.18).min(96.0).max(32.0);
    let target = Rect::from_center_size(rect.center(), egui::Vec2::splat(side));
    crate::ui::components::widgets::spinner_at(ui, target);
}

/// 背景原图还没落盘时，把它排进 TDLib 下载队列。
///
/// 走的是消息媒体同一条 `avatars` 调度器（按 file_id 单飞、优先级可升级、
/// 30 秒重试），所以卡片与全屏预览同时打开也只会下一份。
pub fn request_document_download(view: &ChatBackgroundView) {
    if view.document_ready() || view.file_id <= 0 {
        return;
    }
    crate::ui::components::avatars::request_download(
        view.file_id,
        crate::tdlib::queue::Priority::High,
    );
}

/// 圆形缩略预览（服务消息卡片里的 96pt 圆）。
///
/// 为什么不用 [paint] 加一个矩形 clip：egui 只支持**矩形**裁剪区，圆角矩形填充
/// 能画成圆，但贴图（壁纸原图 / 平铺图案）会从圆的四个角溢出。所以这里按背景类型
/// 分别处理，圆形始终是真的圆：
///
/// - 纯色 / 渐变 / freeform：走 [paint_fill]，`corner_radius = 边长/2` 就是正圆；
/// - 壁纸：贴图用三角扇按圆环采样（uv 取 cover 裁切区间），角上不会露方边；
/// - 图案：只画底层填充（圆形），**不铺图案**——96pt 的小圆里平铺图案看不出内容，
///   却要多解码一张 TGV，收益为负；
/// - 主题 / 未知：底色圆。
///
/// 这是有意的降级，记录在 `docs/changes/`。
pub fn paint_circle(ui: &Ui, rect: Rect, view: &ChatBackgroundView, dark: bool) {
    let side = rect.width().min(rect.height());
    if side <= 0.0 {
        return;
    }
    let rect = Rect::from_center_size(rect.center(), egui::Vec2::splat(side));
    let corners = CornerRadius::same((side * 0.5).round().clamp(0.0, 255.0) as u8);
    match &view.kind {
        BackgroundKind::Wallpaper { .. } => match document_texture(ui, view) {
            Some(tex) => paint_circle_image(ui, rect, &tex, 0),
            None => {
                // 原图没落盘：先铺底色，再按圆画缩略图（有的话）。
                // 缩略图和圆卡都是方形 cover，这里用它是**正确**的；拉伸问题只出现在
                // 全屏预览（见 `paint`），那条路径不拿缩略图铺满整屏。
                request_document_download(view);
                ui.painter()
                    .rect_filled(rect, corners, color_of(view.base_color()));
                if let Some(thumb) = view.thumb.as_ref() {
                    if let Some(path) = thumb.local_path.as_deref().filter(|path| path.is_file()) {
                        if let Some(tex) = document::texture(
                            ui.ctx(),
                            path,
                            "",
                            document::DocKind::Thumbnail,
                            ui.ctx().pixels_per_point(),
                        ) {
                            paint_circle_image(ui, rect, &tex, 0);
                        }
                    } else {
                        crate::ui::components::avatars::paint(
                            ui,
                            rect,
                            "",
                            0,
                            Some(thumb),
                            100,
                            false,
                            crate::tdlib::queue::Priority::High,
                        );
                    }
                }
            }
        },
        BackgroundKind::Pattern { fill, .. } => paint_fill(ui, rect, corners, fill),
        BackgroundKind::Fill(fill) => {
            paint_fill(ui, rect, corners, fill);
            if view.dimming_opacity(dark) > 0.0 {
                paint_dimming(ui, rect, corners, view.dimming_opacity(dark));
            }
        }
        BackgroundKind::ChatTheme { .. } | BackgroundKind::Unknown => {
            ui.painter()
                .rect_filled(rect, corners, color_of(view.base_color()));
        }
    }
}

/// 用三角扇把贴图画进一个圆（egui 没有圆形裁剪，只能自己拼几何）。
fn paint_circle_image(ui: &Ui, rect: Rect, tex: &TextureHandle, segments: usize) {
    let segments = if segments == 0 { 48 } else { segments };
    let center = rect.center();
    let radius = rect.width() * 0.5;
    let uv = cover_uv(rect.size(), tex.resolution_vec2());
    let mut mesh = egui::epaint::Mesh::default();
    // 圆心顶点 + 圆周顶点；uv 从 cover 区间按同一参数插值，贴图随圆一起裁。
    mesh.colored_vertex(center, Color32::WHITE);
    mesh.vertices[0].uv = uv.center();
    for index in 0..=segments {
        let angle = index as f32 / segments as f32 * std::f32::consts::TAU;
        let (sin, cos) = angle.sin_cos();
        let pos = egui::pos2(center.x + cos * radius, center.y + sin * radius);
        let uv_pos = egui::pos2(
            uv.center().x + cos * uv.width() * 0.5,
            uv.center().y + sin * uv.height() * 0.5,
        );
        mesh.colored_vertex(pos, Color32::WHITE);
        let last = mesh.vertices.len() - 1;
        mesh.vertices[last].uv = uv_pos;
    }
    for index in 0..segments {
        mesh.add_triangle(0, index as u32 + 1, index as u32 + 2);
    }
    // 三角扇的顶点色是白色，贴图乘白色不变色；整体再乘 `WHITE` 交给 painter。
    let mut painter_mesh = mesh;
    painter_mesh.texture_id = tex.id();
    ui.painter()
        .with_clip_rect(rect.intersect(ui.clip_rect()))
        .add(egui::Shape::mesh(painter_mesh));
}
