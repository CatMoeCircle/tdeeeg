//! Stars / Gram 流水左侧的「平台磁贴」。
//!
//! 无对方的 Star 交易归到 9 个平台：
//! premium / app-store / google-play / fragment / ads / api / search / gift / unsupported，
//! 每个平台是一块「浅色底 + 22px glyph」的圆角磁贴。
//!
//! - assets/tg/platform/*.svg：fragment、paid-broadcast（Telegram Ads 的 API 图标），resvg 光栅化；
//! - assets/tg/platform/*.png：app-store / android-play / ads-channel / search，本仓库只有 png 解码器
//!   （png crate，emoji 已在用），所以按像素无损转成 PNG 保存；
//! - premium / gift 用仓库已有的 Telegram 矢量图标（tg_icons）；
//! - unsupported 用 Lucide 的 circle-question-mark。
//!
//! 用 CSS filter 做反色（invert dark:invert-0 / dark:invert），这里统一按 alpha
//! 重新着色：浅色主题近黑、深色主题纯白，彩色图标（Premium）保持原配色。

use eframe::egui::{self, Color32, Pos2, Rect, TextureHandle, TextureOptions, Ui, Vec2};

use crate::settings::TxPlatform;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::tg_icons::{self, TgIcon};

/// 磁贴圆角。
const RADIUS: f32 = 12.0;
/// 位图 glyph 边长。
const GLYPH: f32 = 22.0;
/// 光栅化贴图边长：显示最大 22pt，1.5x DPI 下 64px 足够。
const TEX: u32 = 64;

/// 降级用：1×1 全透明图像，贴到哪都看不见，但让失败路径也有合法返回值。
fn transparent_image() -> egui::ColorImage {
    egui::ColorImage::from_rgba_premultiplied([1, 1], &[0, 0, 0, 0])
}

/// 平台名（PLATFORM_I18N_KEY 的语言包中文文案；礼物为自定义 key）。
pub fn label(platform: TxPlatform) -> String {
    crate::i18n::tr_own(match platform {
        TxPlatform::Premium => "Premium 机器人",
        TxPlatform::AppStore => "App Store",
        TxPlatform::GooglePlay => "Google Play",
        TxPlatform::Fragment => "Fragment",
        TxPlatform::Ads => "Telegram Ads",
        TxPlatform::Api => "Telegram API",
        TxPlatform::Search => "帖子搜索",
        TxPlatform::Gift => "礼物",
        TxPlatform::Unsupported => "未知来源",
    })
}

/// 在 rect（40x40）里画平台磁贴：底色 + glyph。
pub fn tile(ui: &Ui, platform: TxPlatform, rect: Rect) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let dark = theme::is_dark();
    ui.painter().rect_filled(rect, RADIUS, tone(platform, dark));
    let ink = ink(dark);
    let center = rect.center();
    match platform {
        // 用 TgPremiumIcon（彩色渐变），不参与反色。
        TxPlatform::Premium => tg_icons::paint(
            ui,
            TgIcon::Premium,
            Rect::from_center_size(center, Vec2::splat(GLYPH + 2.0)),
            ink,
        ),
        TxPlatform::Gift => tg_icons::paint(
            ui,
            TgIcon::Gift,
            Rect::from_center_size(center, Vec2::splat(GLYPH)),
            ink,
        ),
        TxPlatform::Unsupported => icons::paint(
            ui,
            Icon::CircleQuestionMark,
            Rect::from_center_size(center, Vec2::splat(20.0)),
            theme::text_muted(),
        ),
        _ => paint_bitmap(
            ui,
            platform,
            Rect::from_center_size(center, Vec2::splat(GLYPH)),
            ink,
        ),
    }
}

/// PLATFORM_ICONS[*].tone 的 Tailwind 色：浅色 bg-*-100
/// 深色 bg-*-500/15（App Store / 未知来源是 bg-gray-700/70）。
fn tone(platform: TxPlatform, dark: bool) -> Color32 {
    let (light, accent, alpha) = match platform {
        TxPlatform::Premium => (0xe0e7ff_u32, 0x6366f1_u32, 0.15_f32),
        TxPlatform::AppStore => (0xf3f4f6, 0x374151, 0.70),
        TxPlatform::GooglePlay => (0xd1fae5, 0x10b981, 0.15),
        TxPlatform::Fragment => (0xede9fe, 0x8b5cf6, 0.15),
        TxPlatform::Ads => (0xffe4e6, 0xf43f5e, 0.15),
        TxPlatform::Api => (0xccfbf1, 0x14b8a6, 0.15),
        TxPlatform::Search => (0xe0f2fe, 0x0ea5e9, 0.15),
        TxPlatform::Gift => (0xfce7f3, 0xec4899, 0.15),
        TxPlatform::Unsupported => (0xf3f4f6, 0x374151, 0.70),
    };
    if dark {
        // blend(a, b, t) = a*(1-t) + b*t；把 accent 按 alpha 压到卡片底上 =
        // 让卡片底占 1-alpha。
        theme::blend(
            Color32::from_rgb(
                (accent >> 16) as u8,
                ((accent >> 8) & 0xff) as u8,
                (accent & 0xff) as u8,
            ),
            theme::card_bg(),
            1.0 - alpha,
        )
    } else {
        Color32::from_rgb(
            (light >> 16) as u8,
            ((light >> 8) & 0xff) as u8,
            (light & 0xff) as u8,
        )
    }
}

/// 单色 glyph 的颜色：用 invert 把白色 glyph 变黑、黑色 glyph 保持黑；
/// 深色主题反过来变白。
fn ink(dark: bool) -> Color32 {
    if dark {
        Color32::WHITE
    } else {
        Color32::BLACK
    }
}

/// 位图 / SVG 平台图标：光栅化成白色 glyph（alpha 即形状），再按 color 重着色。
fn paint_bitmap(ui: &Ui, platform: TxPlatform, rect: Rect, color: Color32) {
    let id = egui::Id::unique(("platform_icon_tex", platform as usize, color.to_array()));
    let cached = ui.ctx().data_mut(|d| d.get_temp::<TextureHandle>(id));
    let tex = match cached {
        Some(tex) => tex,
        None => {
            // 降级：内置资源解不开时缓存一张 1×1 透明贴图 —— 只画磁贴底色，
            // 不 panic、也不再每帧重试刷日志。
            let image = match rasterize(platform, color) {
                Some(image) => image,
                None => transparent_image(),
            };
            let tex = ui.ctx().load_texture(
                format!("platform-icon-{platform:?}"),
                image,
                TextureOptions::LINEAR,
            );
            ui.ctx().data_mut(|d| d.insert_temp(id, tex.clone()));
            tex
        }
    };
    ui.painter().image(
        tex.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// 把内置资源解码成「alpha 形状」，统一染成 color（premultiplied RGBA）。
fn rasterize(platform: TxPlatform, color: Color32) -> Option<egui::ColorImage> {
    let (w, h, shape) = match platform {
        TxPlatform::AppStore => {
            png_shape(crate::assets::bytes("assets/tg/platform/app-store.png"))?
        }
        TxPlatform::GooglePlay => {
            png_shape(crate::assets::bytes("assets/tg/platform/android-play.png"))?
        }
        TxPlatform::Ads => png_shape(crate::assets::bytes("assets/tg/platform/ads-channel.png"))?,
        TxPlatform::Search => png_shape(crate::assets::bytes("assets/tg/platform/search.png"))?,
        TxPlatform::Fragment => svg_shape(crate::assets::text("assets/tg/platform/fragment.svg"))?,
        TxPlatform::Api => svg_shape(crate::assets::text("assets/tg/platform/paid-broadcast.svg"))?,
        // 降级：不是位图平台的图标返回 None，由调用方跳过 glyph（磁贴底色照常画）。
        _ => {
            eprintln!("[platform-icons] {platform:?} 不是位图平台图标，跳过 glyph");
            return None;
        }
    };
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    let mut data = Vec::with_capacity(w * h * 4);
    for a in shape {
        let a = a as u32;
        data.push(((r as u32 * a) / 255) as u8);
        data.push(((g as u32 * a) / 255) as u8);
        data.push(((b as u32 * a) / 255) as u8);
        data.push(a as u8);
    }
    // 降级：能走到这里说明形状已解出，正常返回图像。
    Some(egui::ColorImage::from_rgba_premultiplied([w, h], &data))
}

/// PNG →（宽, 高, alpha）。的 .webp 是白色 glyph + 透明底，转 PNG 后照样只取 alpha。
fn png_shape(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    // 降级：内置 PNG 解不开就返回 None，磁贴只画底色不画 glyph（不 panic）。
    let mut reader = match decoder.read_info() {
        Ok(reader) => reader,
        Err(error) => {
            eprintln!("[platform-icons] 平台图标 PNG 解码失败，跳过：{error}");
            return None;
        }
    };
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = match reader.next_frame(&mut buf) {
        Ok(info) => info,
        Err(error) => {
            eprintln!("[platform-icons] 平台图标 PNG 读取失败，跳过：{error}");
            return None;
        }
    };
    let (w, h) = (info.width as usize, info.height as usize);
    let alpha: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => buf[..info.buffer_size()]
            .chunks_exact(4)
            .map(|px| px[3])
            .collect(),
        png::ColorType::GrayscaleAlpha => buf[..info.buffer_size()]
            .chunks_exact(2)
            .map(|px| px[1])
            .collect(),
        png::ColorType::Rgb => buf[..info.buffer_size()]
            .chunks_exact(3)
            .map(|_| 255)
            .collect(),
        png::ColorType::Grayscale => buf[..info.buffer_size()].iter().map(|_| 255).collect(),
        // 降级：内置资源只会落在上面几种颜色类型；真出现未预期类型就跳过这个 glyph。
        other => {
            eprintln!("[platform-icons] 平台图标 PNG 颜色类型不支持（{other:?}），跳过");
            return None;
        }
    };
    Some((w, h, alpha))
}

/// SVG →（宽, 高, alpha）：resvg 光栅化后只取 alpha（glyph 原色是黑色）。
fn svg_shape(svg: &str) -> Option<(usize, usize, Vec<u8>)> {
    // 降级：内置 SVG 解析失败就返回 None，磁贴只画底色不画 glyph（不 panic）。
    let tree = match resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default())
    {
        Ok(tree) => tree,
        Err(error) => {
            eprintln!("[platform-icons] 内置平台图标 SVG 解析失败，跳过：{error}");
            return None;
        }
    };
    let size = tree.size();
    let side = size.width().max(size.height()).max(1.0);
    let scale = TEX as f32 / side;
    // 降级：贴图分配失败（内存不足）返回 None，磁贴只画底色。
    let mut pixmap = match resvg::tiny_skia::Pixmap::new(TEX, TEX) {
        Some(pixmap) => pixmap,
        None => {
            eprintln!("[platform-icons] 平台图标贴图分配失败，跳过");
            return None;
        }
    };
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let alpha = pixmap.data().chunks_exact(4).map(|px| px[3]).collect();
    Some((TEX as usize, TEX as usize, alpha))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个位图 / SVG 平台图标都能解码出可见形状。
    #[test]
    fn bitmap_platform_icons_have_ink() {
        let platforms = [
            TxPlatform::AppStore,
            TxPlatform::GooglePlay,
            TxPlatform::Fragment,
            TxPlatform::Ads,
            TxPlatform::Api,
            TxPlatform::Search,
        ];
        for platform in platforms {
            // 测试代码允许 expect（H12 例外三）：内置资源解不开就是测试失败。
            let image = rasterize(platform, Color32::BLACK).expect("平台图标应能解码");
            let inked = image.pixels().iter().filter(|p| p.a() > 0).count();
            assert!(inked > 100, "{platform:?}: 渲染结果为空（{inked}）");
        }
    }

    /// 浅色 / 深色主题给出不同的磁贴底色。
    #[test]
    fn tones_differ_by_theme() {
        assert_ne!(
            tone(TxPlatform::Fragment, false),
            tone(TxPlatform::Fragment, true)
        );
    }
}
