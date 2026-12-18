//! Telegram 彩色 / 单色图标：用稳定库 `resvg` 光栅化（和 AI 供应商图标同一套做法），
//! 96px 贴图按 (图标, 着色) 缓存。
//!
//! 单色图标用 CSS mask + currentColor 的做法（跟随主题色/明暗反色），
//! 这里渲染后按 alpha 重新着色实现同样效果；彩色图标（star-colored / gram-colored / premium）
//! 保持原配色。

use eframe::egui::{self, Color32, Pos2, Rect, TextureHandle, TextureOptions, Ui};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TgIcon {
    /// Web: gram-colored（蓝色 TON 菱形，彩色）
    GramColored,
    /// Web: star-colored（金色星星，彩色）
    StarColored,
    /// Web: star（单色）
    Star,
    /// Web: boost（单色）
    Boost,
    /// Web: gift（单色）
    Gift,
    /// Web: premium（彩色渐变）
    Premium,
    /// Web: gram-earnings（未提现收益，彩色）
    GramEarnings,
    /// 蓝 V 认证印章底（Verified.svg；页面只调 [`paint_verified`]，不要单独画）
    Verified,
    /// 白色对勾（叠在印章镂空处；页面只调 [`paint_verified`]）
    VerifiedCheck,
}

impl TgIcon {
    fn svg(self) -> &'static str {
        match self {
            Self::GramColored => crate::assets::text("assets/tg/gram-colored.svg"),
            Self::StarColored => crate::assets::text("assets/tg/star-colored.svg"),
            Self::Star => crate::assets::text("assets/tg/star.svg"),
            Self::Boost => crate::assets::text("assets/tg/boost.svg"),
            Self::Gift => crate::assets::text("assets/tg/gift.svg"),
            Self::Premium => crate::assets::text("assets/tg/premium.svg"),
            Self::GramEarnings => crate::assets::text("assets/tg/gram-earnings.svg"),
            Self::Verified => crate::assets::text("assets/tg/verified.svg"),
            Self::VerifiedCheck => crate::assets::text("assets/tg/verified-check.svg"),
        }
    }

    /// TELEGRAM_MONO_ICONS：单色图标按调用方颜色着色。
    fn mono(self) -> bool {
        matches!(
            self,
            Self::Star | Self::Boost | Self::Gift | Self::Verified | Self::VerifiedCheck
        )
    }
}

const TEX: u32 = 96;

/// 降级用：1×1 全透明图像，贴到哪都看不见，但让失败路径也有合法返回值。
fn transparent_image() -> egui::ColorImage {
    egui::ColorImage::from_rgba_premultiplied([1, 1], &[0, 0, 0, 0])
}

/// 在 rect 里画 Telegram 图标。单色图标传 `tint`（通常 theme::text_primary()）着色；
/// 彩色图标忽略 tint。
pub fn paint(ui: &Ui, icon: TgIcon, rect: Rect, tint: Color32) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let color = if icon.mono() {
        Some([tint.r(), tint.g(), tint.b()])
    } else {
        None
    };
    let id = egui::Id::unique(("tg_icon_tex", icon as usize, color));
    let cached = ui.ctx().data_mut(|d| d.get_temp::<TextureHandle>(id));
    let tex = match cached {
        Some(tex) => tex,
        None => {
            // 降级：内置资源解不开时缓存一张 1×1 透明贴图 —— 这个图标画不出来，
            // 不 panic、也不再每帧重试刷日志。
            let image = match rasterize(icon.svg(), color) {
                Some(image) => image,
                None => transparent_image(),
            };
            let tex =
                ui.ctx()
                    .load_texture(format!("tg-icon-{:?}", icon), image, TextureOptions::LINEAR);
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

/// 蓝 V 认证印章：蓝色印章 + 白色对勾。
///
/// 两层分开画：印章 SVG 里的对勾是镂空，白色对勾单独叠上去 —— 与印章 SVG 的
/// 两层 `<path>` 一致。只画镂空的话，深色主题上勾会被背景色吃掉。
pub fn paint_verified(ui: &Ui, rect: Rect, seal: Color32) {
    paint(ui, TgIcon::Verified, rect, seal);
    paint(ui, TgIcon::VerifiedCheck, rect, Color32::WHITE);
}

fn rasterize(svg: &str, tint: Option<[u8; 3]>) -> Option<egui::ColorImage> {
    // 降级：内置 SVG 解析失败返回 None，调用方跳过这个图标（不 panic）。
    let tree = match resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default())
    {
        Ok(tree) => tree,
        Err(error) => {
            eprintln!("[tg-icons] 内置 Telegram 图标 SVG 解析失败，跳过：{error}");
            return None;
        }
    };
    let size = tree.size();
    let side = size.width().max(size.height()).max(1.0);
    let scale = TEX as f32 / side;
    // 降级：贴图分配失败（内存不足）返回 None，调用方跳过这个图标。
    let mut pixmap = match resvg::tiny_skia::Pixmap::new(TEX, TEX) {
        Some(pixmap) => pixmap,
        None => {
            eprintln!("[tg-icons] Telegram 图标贴图分配失败，跳过");
            return None;
        }
    };
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(match tint {
        None => {
            egui::ColorImage::from_rgba_premultiplied([TEX as usize, TEX as usize], pixmap.data())
        }
        Some([r, g, b]) => {
            let mut data = Vec::with_capacity((TEX * TEX * 4) as usize);
            for px in pixmap.data().chunks_exact(4) {
                let a = px[3] as u32;
                data.push(((r as u32 * a) / 255) as u8);
                data.push(((g as u32 * a) / 255) as u8);
                data.push(((b as u32 * a) / 255) as u8);
                data.push(px[3]);
            }
            egui::ColorImage::from_rgba_premultiplied([TEX as usize, TEX as usize], &data)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 所有内置 SVG 都能解析出内容。
    #[test]
    fn icons_render_with_ink() {
        let icons = [
            TgIcon::GramColored,
            TgIcon::StarColored,
            TgIcon::Star,
            TgIcon::Boost,
            TgIcon::Premium,
            TgIcon::GramEarnings,
            TgIcon::Verified,
            TgIcon::VerifiedCheck,
        ];
        for icon in icons {
            // 测试代码允许 expect（H12 例外三）：内置资源解不开就是测试失败。
            let image = rasterize(icon.svg(), icon.mono().then_some([0u8, 0, 0]))
                .expect("Telegram 图标应能光栅化");
            let inked = image.pixels().iter().filter(|p| p.a() > 0).count();
            assert!(inked > 200, "{icon:?}: 渲染结果为空（{inked}）");
        }
    }
}
