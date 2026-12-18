//! 礼物卡：普通 / NFT 升级礼物的背景、棋盘图案、丝带、贴纸与置顶角标绘制。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Pos2, Rect, Stroke, StrokeKind, TextureHandle, Ui, Vec2,
};

use crate::store::media_files;
use crate::store::message::StickerItem;
use crate::store::profile::{GiftKind, GiftTile, UpgradedGift};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::sticker::MediaAssetRenderer;

/// 宫格卡片边长。
pub const CELL: f32 = 112.0;

/// 礼物卡圆角。
const CARD_RADIUS: f32 = 10.0;

/// 丝带 clip-path。
const RIBBON_PATH: &str = "M 51.8187 26.4853 L 28.8481 3.51472 C 26.5977 1.26428 23.5454 0 20.3628 0 H 2.1618 C 0.379992 0 -0.51234 2.15429 0.74759 3.41422 L 51.9192 54.5858 C 53.1791 55.8457 55.3334 54.9534 55.3334 53.1716 V 34.9706 C 55.3334 31.788 54.0691 28.7357 51.8187 26.4853 Z";

thread_local! {
    static ASSETS: MediaAssetRenderer = MediaAssetRenderer::new();
    static TEXTURES: RefCell<TextureCache> = RefCell::new(TextureCache::default());
}

#[derive(Default)]
struct TextureCache {
    backdrops: HashMap<(u32, u32, u32, u32, bool), TextureHandle>,
    ribbons: HashMap<(u32, u32, u32), TextureHandle>,
}

fn with_assets<R>(f: impl FnOnce(&MediaAssetRenderer) -> R) -> R {
    ASSETS.with(f)
}

fn sticker_path(sticker: &StickerItem) -> Option<PathBuf> {
    if let Some(path) = &sticker.local_path {
        return Some(path.clone());
    }
    media_files::get(sticker.file_id)
}

fn sticker_thumbnail_path(sticker: &StickerItem) -> Option<PathBuf> {
    let thumbnail = sticker.thumbnail.as_ref()?;
    if let Some(path) = &thumbnail.local_path {
        return Some(path.clone());
    }
    media_files::get(thumbnail.file_id)
}

/// 画一张礼物贴纸（TGS / 静态 WebP；缩略图兜底）。资料页礼物与 Stars 交易详情共用。
pub fn paint_sticker(ui: &mut Ui, rect: Rect, sticker: &StickerItem, tint: Color32) -> bool {
    if let Some(path) = sticker_path(sticker) {
        if with_assets(|assets| assets.paint_path_tinted(ui, &path, rect, tint)) {
            return true;
        }
    }
    if let Some(path) = sticker_thumbnail_path(sticker) {
        if with_assets(|assets| assets.paint_path_tinted(ui, &path, rect, tint)) {
            return true;
        }
    }
    if sticker.file_id > 0 {
        // 贴纸还在下载：稍后重绘，下载完成后同一帧换成 TGS / 静态图。
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }
    false
}

pub(super) fn paint_sticker_thumbnail(
    ui: &mut Ui,
    rect: Rect,
    sticker: &StickerItem,
    tint: Color32,
) -> bool {
    let Some(path) = sticker_thumbnail_path(sticker) else {
        return false;
    };
    with_assets(|assets| assets.paint_path_tinted(ui, &path, rect, tint))
}

fn rgb(value: u32) -> Color32 {
    Color32::from_rgb(
        ((value >> 16) & 0xff) as u8,
        ((value >> 8) & 0xff) as u8,
        (value & 0xff) as u8,
    )
}

fn hex(value: u32) -> String {
    format!(
        "{:02x}{:02x}{:02x}",
        (value >> 16) & 0xff,
        (value >> 8) & 0xff,
        value & 0xff
    )
}

/// 单张礼物卡。
pub fn card(ui: &mut Ui, rect: Rect, gift: &GiftTile) {
    match &gift.kind {
        GiftKind::Regular(regular) => {
            paint_regular_card(ui, rect);
            let side = (rect.width() * 0.55).floor().max(16.0);
            let sticker_rect = Rect::from_center_size(rect.center(), Vec2::splat(side));
            if !paint_sticker(ui, sticker_rect, &regular.sticker, Color32::WHITE) {
                icons::paint(
                    ui,
                    Icon::Gift,
                    Rect::from_center_size(rect.center(), Vec2::splat(side * 0.8)),
                    theme::text_faint(),
                );
            }
            if !gift.is_private {
                if let Some(sender) = &gift.sender {
                    let outer = Rect::from_min_size(rect.min + Vec2::splat(4.0), Vec2::splat(24.0));
                    let avatar = Rect::from_center_size(outer.center(), Vec2::splat(20.0));
                    avatars::paint_account(
                        ui,
                        avatar,
                        &sender.name,
                        sender.accent,
                        sender.photo.as_ref(),
                        sender.deleted,
                        100,
                        false,
                        Priority::Normal,
                    );
                }
            }
        }
        GiftKind::Upgraded(upgraded) => paint_upgraded_card(ui, rect, gift, upgraded),
    }
}

fn paint_regular_card(ui: &Ui, rect: Rect) {
    let (bg, border) = if theme::is_dark() {
        (
            Color32::from_rgba_unmultiplied(255, 255, 255, 15),
            Color32::from_rgba_unmultiplied(255, 255, 255, 20),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(0, 0, 0, 10),
            Color32::from_rgba_unmultiplied(0, 0, 0, 15),
        )
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(CARD_RADIUS as u8), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(CARD_RADIUS as u8),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
}

fn paint_upgraded_card(ui: &mut Ui, rect: Rect, gift: &GiftTile, upgraded: &UpgradedGift) {
    paint_backdrop(ui, rect, upgraded, CARD_RADIUS, false);
    paint_card_pattern(ui, rect, &upgraded.symbol.sticker);
    let side = (rect.width() * 0.55).floor().max(16.0);
    let sticker_rect = Rect::from_center_size(rect.center(), Vec2::splat(side));
    if !paint_sticker(ui, sticker_rect, &upgraded.model.sticker, Color32::WHITE) {
        icons::paint(
            ui,
            Icon::Gift,
            Rect::from_center_size(rect.center(), Vec2::splat(side * 0.8)),
            Color32::from_white_alpha(180),
        );
    }
    paint_ribbon(ui, rect, upgraded);
    if gift.is_pinned {
        paint_pin(ui, rect);
    }
}

pub(super) fn paint_backdrop(
    ui: &Ui,
    rect: Rect,
    upgraded: &UpgradedGift,
    radius: f32,
    top_only: bool,
) {
    let colors = &upgraded.backdrop;
    let Some(texture) = backdrop_texture(
        ui.ctx(),
        colors.center_color,
        colors.edge_color,
        rect.width(),
        rect.height(),
        radius,
        top_only,
    ) else {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(radius as u8),
            rgb(colors.edge_color),
        );
        return;
    };
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn backdrop_texture(
    ctx: &egui::Context,
    center: u32,
    edge: u32,
    width: f32,
    height: f32,
    radius: f32,
    top_only: bool,
) -> Option<TextureHandle> {
    let ppp = ctx.pixels_per_point();
    let px_w = (width * ppp).ceil().max(16.0) as u32;
    let px_h = (height * ppp).ceil().max(16.0) as u32;
    let key = (center, edge, px_w, px_h, top_only);
    if let Some(handle) = TEXTURES.with(|cache| cache.borrow().backdrops.get(&key).cloned()) {
        return Some(handle);
    }
    let handle = svg_texture(
        ctx,
        &format!("gift-backdrop:{center}:{edge}:{px_w}:{px_h}:{top_only}"),
        &backdrop_svg(center, edge, width, height, radius, top_only, px_w, px_h),
        px_w,
        px_h,
    )?;
    TEXTURES.with(|cache| {
        cache.borrow_mut().backdrops.insert(key, handle.clone());
    });
    Some(handle)
}

/// 礼物背景 SVG：圆角裁剪（top_only = 只圆上面两角）+ 边缘底色 + 200×200 居中光晕。
///
/// width / height 是逻辑尺寸（viewBox 坐标系），px_w / px_h 是贴图的设备像素；
/// 两者分开是为了让光栅化按 viewBox 比例缩放（见 rasterize_svg）。
fn backdrop_svg(
    center: u32,
    edge: u32,
    width: f32,
    height: f32,
    radius: f32,
    top_only: bool,
    px_w: u32,
    px_h: u32,
) -> String {
    let (cx, cy) = (width * 0.5, height * 0.5);
    let clip = if top_only {
        format!(
            "<path d=\"M{radius},0 H{} Q{width},0 {width},{radius} V{height} H0 V{radius} Q0,0 {radius},0 Z\"/>",
            width - radius
        )
    } else {
        format!("<rect x=\"0\" y=\"0\" width=\"{width}\" height=\"{height}\" rx=\"{radius}\"/>")
    };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{px_w}\" height=\"{px_h}\" viewBox=\"0 0 {width} {height}\"><defs><radialGradient id=\"g\" gradientUnits=\"userSpaceOnUse\" cx=\"{cx}\" cy=\"{cy}\" r=\"141.42136\"><stop offset=\"0\" stop-color=\"#{center}\"/><stop offset=\"0.5\" stop-color=\"#{edge}\"/><stop offset=\"1\" stop-color=\"#{edge}\"/></radialGradient><clipPath id=\"c\">{clip}</clipPath></defs><g clip-path=\"url(#c)\"><rect x=\"0\" y=\"0\" width=\"{width}\" height=\"{height}\" fill=\"#{edge}\"/><rect x=\"{halo_x}\" y=\"{halo_y}\" width=\"200\" height=\"200\" fill=\"url(#g)\"/></g></svg>",
        center = hex(center),
        edge = hex(edge),
        halo_x = cx - 100.0,
        halo_y = cy - 100.0,
    )
}

fn paint_card_pattern(ui: &mut Ui, rect: Rect, symbol: &StickerItem) {
    let size = rect.width();
    let half = size * 0.5;
    let cell = size * 0.20;
    let symbol_size = (size * 0.16).floor().max(4.0);
    let extent = 3i32;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child.set_clip_rect(rect);
    for row in -extent..=extent {
        for col in -extent..=extent {
            if ((row + col) & 1) != 0 {
                continue;
            }
            let x = col as f32 * cell;
            let y = row as f32 * cell;
            let dist = (x * x + y * y).sqrt();
            if dist < 1.0 {
                continue;
            }
            let opacity = (1.0 - (dist / half) * 0.9).max(0.05);
            let alpha = (opacity * 0.3 * 255.0).round() as u8;
            let cell_rect = Rect::from_min_size(
                Pos2::new(
                    rect.left() + half + x - symbol_size * 0.5,
                    rect.top() + half + y - symbol_size * 0.5,
                ),
                Vec2::splat(symbol_size),
            );
            paint_sticker_thumbnail(
                &mut child,
                cell_rect,
                symbol,
                Color32::from_white_alpha(alpha),
            );
        }
    }
}

fn paint_ribbon(ui: &Ui, card: Rect, upgraded: &UpgradedGift) {
    let scale = (card.width() / CELL).max(0.45);
    let width = 58.0 * scale;
    let rect = Rect::from_min_size(
        Pos2::new(card.right() + 4.0 * scale - width, card.top() - 2.0 * scale),
        Vec2::splat(width),
    );
    if let Some(texture) = ribbon_texture(
        ui.ctx(),
        upgraded.backdrop.center_color,
        upgraded.backdrop.edge_color,
        rect.width(),
    ) {
        ui.painter().image(
            texture.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }
    let label = format!("#{}", upgraded.number);
    let galley = ui.painter().layout_no_wrap(
        label,
        FontId::proportional((10.0 * scale).max(6.0)),
        Color32::WHITE,
    );
    let center = Pos2::new(rect.center().x, rect.top() + rect.height() * 0.305);
    let angle = std::f32::consts::FRAC_PI_4;
    let pivot = center - egui::emath::Rot2::from_angle(angle) * (galley.size() * 0.5);
    let mut shape = egui::epaint::TextShape::new(pivot, galley, Color32::WHITE);
    shape.angle = angle;
    ui.painter().add(shape);
}

fn ribbon_texture(
    ctx: &egui::Context,
    center: u32,
    edge: u32,
    width: f32,
) -> Option<TextureHandle> {
    let ppp = ctx.pixels_per_point();
    let px = ((width * ppp).ceil() as u32).max(24);
    let key = (center, edge, px);
    if let Some(handle) = TEXTURES.with(|cache| cache.borrow().ribbons.get(&key).cloned()) {
        return Some(handle);
    }
    let handle = svg_texture(
        ctx,
        &format!("gift-ribbon:{center}:{edge}:{px}"),
        &ribbon_svg(center, edge, px),
        px,
        px,
    )?;
    TEXTURES.with(|cache| {
        cache.borrow_mut().ribbons.insert(key, handle.clone());
    });
    Some(handle)
}

/// 编号丝带 SVG（58×58 clip-path + 上下渐变）。
fn ribbon_svg(center: u32, edge: u32, px: u32) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{px}\" height=\"{px}\" viewBox=\"0 0 58 58\"><defs><linearGradient id=\"g\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop offset=\"0\" stop-color=\"#{center}\"/><stop offset=\"1\" stop-color=\"#{edge}\"/></linearGradient></defs><path d=\"{RIBBON_PATH}\" fill=\"url(#g)\"/></svg>",
        center = hex(center),
        edge = hex(edge),
    )
}

/// SVG 字符串 → egui 贴图（按名字缓存）。
///
/// svg 的 width/height 已经是设备像素（调用方按 pixels_per_point 算好），viewBox 是逻辑尺寸，
/// 所以缩放只能按 resvg 解析出来的树尺寸换算一次：多乘一遍 DPI 会把内容放大 pixels_per_point
/// 倍、贴图只剩左上角那块——资料页礼物卡「只有左上角圆角」就是这个原因。
fn svg_texture(
    ctx: &egui::Context,
    name: &str,
    svg: &str,
    px_w: u32,
    px_h: u32,
) -> Option<TextureHandle> {
    let image = rasterize_svg(svg, px_w, px_h)?;
    Some(ctx.load_texture(name.to_owned(), image, egui::TextureOptions::LINEAR))
}

/// SVG → 纹理像素（RGBA 直通 egui）。
fn rasterize_svg(svg: &str, px_w: u32, px_h: u32) -> Option<egui::ColorImage> {
    let tree =
        resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default()).ok()?;
    let size = tree.size();
    let scale = px_w as f32 / size.width().max(1.0);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px_w, px_h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(egui::ColorImage::from_rgba_premultiplied(
        [px_w as usize, px_h as usize],
        pixmap.data(),
    ))
}

/// 隐藏礼物标记：只在卡片中央显示白色「隐藏」图标，不压暗整张卡片。
///
/// TDLib 只对收礼者返回 is_saved = false，所以只有自己的资料页会出现。
pub fn hidden_marker(ui: &Ui, rect: Rect) {
    icons::paint(
        ui,
        Icon::EyeOff,
        Rect::from_center_size(rect.center(), Vec2::splat(20.0)),
        Color32::WHITE,
    );
}

fn paint_pin(ui: &Ui, card: Rect) {
    let outer = Rect::from_min_size(card.min + Vec2::splat(4.0), Vec2::splat(24.0));
    let circle = Rect::from_center_size(outer.center(), Vec2::splat(20.0));
    ui.painter()
        .circle_filled(circle.center(), 10.0, Color32::from_black_alpha(51));
    // tgico-pin rotate-45，图钉是斜的（竖直像大头针）。
    icons::paint_rotated(
        ui,
        Icon::Pin,
        Rect::from_center_size(circle.center(), Vec2::splat(12.0)),
        Color32::WHITE,
        std::f32::consts::FRAC_PI_4,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(image: &egui::ColorImage, x: usize, y: usize) -> u8 {
        image.pixels()[y * image.resolution()[0] + x].a()
    }

    /// 背景贴图四个角都要透明（圆角在每个角都生效）。
    ///
    /// 另外三个角变成直角——资料页 NFT 礼物卡「只有左上角是圆角」。
    #[test]
    fn backdrop_raster_rounds_all_corners() {
        let image = rasterize_svg(
            &backdrop_svg(
                0x8a_d3_f9,
                0x51_9d_ea,
                112.0,
                112.0,
                CARD_RADIUS,
                false,
                168,
                168,
            ),
            168,
            168,
        )
        .expect("背景贴图");
        assert_eq!(alpha(&image, 0, 0), 0, "左上角应透明");
        assert_eq!(alpha(&image, 167, 0), 0, "右上角应透明");
        assert_eq!(alpha(&image, 0, 167), 0, "左下角应透明");
        assert_eq!(alpha(&image, 167, 167), 0, "右下角应透明");
        assert_eq!(alpha(&image, 84, 0), 255, "上边中点应不透明");
        assert_eq!(alpha(&image, 84, 167), 255, "下边中点应不透明");
    }

    /// 丝带贴图不能被放大裁掉：路径外的右下角必须透明。
    #[test]
    fn ribbon_raster_keeps_path_inside_texture() {
        let image =
            rasterize_svg(&ribbon_svg(0x8a_d3_f9, 0x51_9d_ea, 87), 87, 87).expect("丝带贴图");
        assert_eq!(alpha(&image, 86, 86), 0, "丝带右下角应在路径外");
        assert_eq!(alpha(&image, 86, 0), 0, "丝带右上角应在路径外");
        assert!(
            image.pixels().iter().any(|pixel| pixel.a() > 0),
            "丝带主体应有像素"
        );
    }
}
