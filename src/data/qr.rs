//! 登录二维码的纯矢量生成（不依赖 egui，只产出 SVG 字符串）。
//!
//! 参数：Rounded 圆点邻居连接、ExtraRounded 定位角、
//! L 级纠错、中心嵌应用图标；输出 SVG 字符串，由调用方各自光栅化。

use qr_code_styling::config::{
    BackgroundOptions, Color, CornersDotOptions, CornersSquareOptions, DotsOptions, ImageOptions,
    QROptions,
};
use qr_code_styling::types::{CornerDotType, CornerSquareType, DotType, ErrorCorrectionLevel};
use qr_code_styling::QRCodeStyling;

/// 登录页二维码容器 204pt，150% DPI 下约 306px。
const QR_PIXELS: u32 = 306;
/// 白边（px）。
const QR_MARGIN: u32 = 20;
/// 深海军蓝，比纯黑柔和。
const DARK: Color = Color::rgb(0x0f, 0x17, 0x2a);
/// 生成二维码矢量 SVG；失败（数据过长等）返回 None。
pub fn qr_svg(data: &str) -> Option<String> {
    QRCodeStyling::builder()
        .data(data)
        .size(QR_PIXELS)
        .margin(QR_MARGIN)
        .js_compatible(true)
        .qr_options(QROptions::new().with_error_correction_level(ErrorCorrectionLevel::L))
        .dots_options(DotsOptions::new(DotType::Rounded).with_color(DARK))
        .corners_square_options(
            CornersSquareOptions::new(CornerSquareType::ExtraRounded).with_color(DARK),
        )
        .corners_dot_options(CornersDotOptions::new(CornerDotType::Dot).with_color(DARK))
        .background_options(BackgroundOptions::new(Color::WHITE))
        .image(crate::assets::bytes("assets/app/icon-512.png").to_vec())
        .image_options(
            ImageOptions::default()
                .with_image_size(0.7)
                .with_margin(6)
                .with_hide_background_dots(true),
        )
        .build()
        .ok()?
        .render_svg()
        .ok()
}
