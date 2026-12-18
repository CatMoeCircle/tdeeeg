//! 登录二维码：直接复用 qr-code-styling（QRCodeStyling 的 Rust 实现，MIT License，见 THIRD_PARTY.md）。
//!
//! 同一套参数：
//! - `DotType::Rounded`：邻居感知圆角——孤立模块是圆点，相邻模块连成一整块
//! - `CornerSquareType::ExtraRounded`：三个定位角 extra-rounded
//! - `CornerDotType::Dot`：定位角中心圆点（默认）
//! - 中心嵌入应用图标，`hide_background_dots` 自动隐藏被图标盖住的模块
//! - `js_compatible(true)`：矩阵/掩码选择与 qr-code-styling 一致
//! - L 级纠错（最低），logo 大小由库按纠错容量自动限制
//!
//! 矢量管线：库先生成 SVG（真正的矢量源，含 logo），再用 resvg 以 2× 分辨率
//! 光栅化成 egui 纹理；显示端不经过 PNG。
//! debug 构建会把当前 SVG 写到 `target/login_qr.svg`，便于直接查看矢量结果。
//! ExtraRounded 用 ZXing（rxing）验证可解码；rqrr 对 extra-rounded 定位角
//! 检测更严格，会报找不到/解码失败，但不影响 ZXing/手机扫码。

use eframe::egui::{self, Color32, Rect, TextureHandle, Ui};
use qr_code_styling::config::{
    BackgroundOptions, Color, CornersDotOptions, CornersSquareOptions, DotsOptions, ImageOptions,
    QROptions,
};
use qr_code_styling::types::{CornerDotType, CornerSquareType, DotType, ErrorCorrectionLevel};
use qr_code_styling::QRCodeStyling;

/// 登录页二维码容器 204pt，150% DPI 下约 306px。
const QR_PIXELS: u32 = 306;
/// 矢量源光栅化倍数：2× 后缩小显示，边缘保持清晰。
const QR_SCALE: f32 = 2.0;
/// 白边（px）：306px 下约 2.5 个模块宽。
const QR_MARGIN: u32 = 20;
/// 深海军蓝，比纯黑柔和。
const DARK: Color = Color::rgb(0x0f, 0x17, 0x2a);
/// 在 rect 内画二维码。
pub fn draw(ui: &Ui, rect: Rect, data: &str) {
    if data.is_empty() || rect.width() < 8.0 {
        return;
    }
    let Some(texture) = qr_texture(ui.ctx(), data) else {
        return;
    };
    ui.painter().rect_filled(rect, 8.0, Color32::WHITE);
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn build(data: &str) -> Option<QRCodeStyling> {
    QRCodeStyling::builder()
        .data(data)
        .size(QR_PIXELS)
        .margin(QR_MARGIN)
        .js_compatible(true)
        // 登录 token 很短；用最低 L 级纠错。
        .qr_options(QROptions::new().with_error_correction_level(ErrorCorrectionLevel::L))
        // 邻居感知的圆角连接：孤立模块圆点，相邻模块连成一整块。
        .dots_options(DotsOptions::new(DotType::Rounded).with_color(DARK))
        // 定位角 extra-rounded。
        .corners_square_options(
            CornersSquareOptions::new(CornerSquareType::ExtraRounded).with_color(DARK),
        )
        .corners_dot_options(CornersDotOptions::new(CornerDotType::Dot).with_color(DARK))
        .background_options(BackgroundOptions::new(Color::WHITE))
        .image(crate::assets::bytes("assets/app/icon-512.png").to_vec())
        .image_options(
            // 0.7 = 在 L 级 + ExtraRounded 下实际能保持图标清晰、又留出足够
            // 纠错余量的比例；库会按 ECC 容量自动限制隐藏模块数。
            ImageOptions::default()
                .with_image_size(0.7)
                .with_margin(6)
                .with_hide_background_dots(true),
        )
        .build()
        .ok()
}

/// 按 token 缓存纹理；只保留最近一张，二维码刷新后旧纹理会释放。
fn qr_texture(ctx: &egui::Context, data: &str) -> Option<TextureHandle> {
    let id = egui::Id::unique("login_qr_texture");
    if let Some((cached_data, texture)) =
        ctx.data_mut(|data| data.get_temp::<(String, TextureHandle)>(id))
    {
        if cached_data == data {
            return Some(texture);
        }
    }

    let svg = build(data)?.render_svg().ok()?;
    #[cfg(debug_assertions)]
    let _ = std::fs::write("target/login_qr.svg", &svg);
    let image = rasterize_svg(&svg)?;
    let texture = ctx.load_texture("login_qr", image, egui::TextureOptions::LINEAR);
    let cache_key = data.to_owned();
    ctx.data_mut(|store| store.insert_temp(id, (cache_key, texture.clone())));
    Some(texture)
}

/// 用 resvg 把 SVG 光栅化成 2× 的 premultiplied RGBA 纹理。
fn rasterize_svg(svg: &str) -> Option<egui::ColorImage> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()?;
    let size = tree.size();
    let side = size.width().max(size.height()).max(1.0);
    let target = (QR_PIXELS as f32 * QR_SCALE).round() as u32;
    let scale = target as f32 / side;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(target, target)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(egui::ColorImage::from_rgba_premultiplied(
        [target as usize, target as usize],
        pixmap.data(),
    ))
}
