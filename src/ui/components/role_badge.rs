//! 资料页昵称旁的角色徽标：tdeeeg 应用图标 + 右下角身份角标。
//!
//! 角色身份（开发者 / 贡献者 / 官方群组）**不再使用认证蓝 V**：昵称右侧原认证位
//! 改画应用图标（`assets/app/icon-512.png`），右下角叠一个带描边环的品牌色圆形角标：
//! - 开发者 → Lucide `Code`（代码）
//! - 贡献者 → 官方闪电形资源 `assets/tg/boost.svg`（`TgIcon::Boost`，可 tint）
//! - 官方群组 → Lucide `Users`（群组标志）
//!
//! 交互：悬浮显示角色提示，点击弹出同文案的可见 toast（`toast::info`）。
//! 身份判定只在 `crate::data::profile_badges`，这里只负责「角色 → 角标图形」与绘制。

use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, Sense, TextureHandle, Ui, Vec2};

use crate::data::profile_badges::RoleBadgeKind;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::tg_icons::{self, TgIcon};
use crate::ui::components::toast;

/// 角色徽标在昵称行里占的槽宽（pt，`scale = 1`），与原来认证 / 角色位一致。
pub const SLOT: f32 = 24.0;
/// 成员列表的文字胶囊高度与水平内边距（pt）。
const CHIP_HEIGHT: f32 = 22.0;
const CHIP_PAD_X: f32 = 9.0;
const CHIP_FONT_SIZE: f32 = 11.0;
/// 应用图标边长（pt）：与原来蓝 V 印章同尺寸。
const ICON: f32 = 18.0;
/// 右下角圆形角标直径（pt）。
const OVERLAY: f32 = 12.0;
/// 角标圆心距应用图标右 / 下边缘的内缩量（pt）；圆心落在右下象限。
const OVERLAY_INSET: f32 = 3.0;
/// 角标图标的绘制区间相对角标圆的内缩（pt）。
const GLYPH_INSET: f32 = 2.0;
/// 角标圆外圈描边环的宽度（pt）。
const RING: f32 = 1.5;
/// 应用图标上传纹理前的预缩尺寸（px）：18pt 展示足够清晰，也避免 512px 直缩闪纹。
const ICON_TEX: u32 = 96;

/// 角色角标用哪个图形。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleGlyph {
    /// Lucide 线性图标（按 `theme::on_brand()` 着色）。
    Lucide(Icon),
    /// 现有官方 Telegram 资源（按 `theme::on_brand()` tint）。
    Telegram(TgIcon),
}

/// 角色 → 角标图形（纯映射，单测覆盖三种角色）。
pub const fn glyph(kind: RoleBadgeKind) -> RoleGlyph {
    match kind {
        RoleBadgeKind::Developer => RoleGlyph::Lucide(Icon::Code),
        RoleBadgeKind::Contributor => RoleGlyph::Telegram(TgIcon::Boost),
        RoleBadgeKind::OfficialGroup => RoleGlyph::Lucide(Icon::Users),
    }
}

/// 成员行的角色胶囊：背景、前景按角色区分，深浅主题分别取色。
/// 开发者用主题色、贡献者用成功色、官方群组用警告色。
pub fn chip_colors(kind: RoleBadgeKind, dark: bool) -> (Color32, Color32) {
    let (base, light_foreground, dark_foreground) = match kind {
        RoleBadgeKind::Developer => (
            theme::brand(),
            theme::blend(theme::brand(), Color32::BLACK, 0.38),
            theme::blend(theme::brand(), Color32::WHITE, 0.30),
        ),
        RoleBadgeKind::Contributor => (
            theme::success(),
            Color32::from_rgb(0x17, 0x64, 0x47),
            Color32::from_rgb(0x7b, 0xdd, 0xb1),
        ),
        RoleBadgeKind::OfficialGroup => (
            theme::warning(),
            Color32::from_rgb(0x91, 0x45, 0x0e),
            Color32::from_rgb(0xfd, 0xba, 0x74),
        ),
    };
    let background = if dark {
        theme::blend(Color32::from_rgb(0x24, 0x24, 0x24), base, 0.22)
    } else {
        theme::blend(Color32::from_rgb(0xff, 0xff, 0xff), base, 0.14)
    };
    let foreground = if dark {
        dark_foreground
    } else {
        light_foreground
    };
    (background, foreground)
}

/// 文字胶囊的几何：文字只占自身宽度，不换行、不截断；调用方用 [`chip_width`] 预留空间。
fn chip_text(ui: &Ui, kind: RoleBadgeKind) -> std::sync::Arc<egui::Galley> {
    let dark = theme::is_dark();
    let (_, foreground) = chip_colors(kind, dark);
    ui.painter().layout_no_wrap(
        kind.label_text(),
        theme::font(CHIP_FONT_SIZE, theme::TextWeight::Medium),
        foreground,
    )
}

pub fn chip_width(ui: &Ui, kind: RoleBadgeKind) -> f32 {
    chip_text(ui, kind).size().x + CHIP_PAD_X * 2.0
}

/// 在行右侧绘制文字胶囊，返回整个胶囊的命中矩形。
pub fn paint_chip(ui: &Ui, kind: RoleBadgeKind, right: f32, center_y: f32, scale: f32) -> Rect {
    let scale = scale.max(0.0);
    let galley = chip_text(ui, kind);
    let width = galley.size().x + CHIP_PAD_X * 2.0 * scale;
    let rect = Rect::from_center_size(
        Pos2::new(right - width * 0.5, center_y),
        Vec2::new(width, CHIP_HEIGHT * scale),
    );
    let (background, foreground) = chip_colors(kind, theme::is_dark());
    ui.painter()
        .rect_filled(rect, rect.height() * 0.5, background);
    let text_pos = rect.center() - galley.size() * 0.5;
    ui.painter().galley(text_pos, galley, foreground);
    rect
}

/// 徽标各部分的矩形（全部随 `scale` 等比缩放，供绘制与单测共用）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BadgeLayout {
    /// 槽位（24×24·scale）：昵称行给角色徽标预留的宽度区间。
    pub slot: Rect,
    /// 应用图标（18×18·scale）。
    pub icon: Rect,
    /// 右下角角标圆底（12×12·scale）。
    pub overlay: Rect,
    /// 角标图形（8×8·scale，居中在角标圆内）。
    pub glyph: Rect,
    /// 命中矩形：应用图标 ∪ 角标外圈（环的外沿也点得到）。
    pub hit: Rect,
}

/// 由槽位左边与昵称行竖直中心算出整套几何。
pub fn layout(slot_left: f32, center_y: f32, scale: f32) -> BadgeLayout {
    let scale = scale.max(0.0);
    let slot = Rect::from_min_size(
        Pos2::new(slot_left, center_y - SLOT * 0.5 * scale),
        Vec2::splat(SLOT * scale),
    );
    let icon = Rect::from_min_size(
        Pos2::new(slot_left, center_y - ICON * 0.5 * scale),
        Vec2::splat(ICON * scale),
    );
    let overlay_center = Pos2::new(
        icon.right() - OVERLAY_INSET * scale,
        icon.bottom() - OVERLAY_INSET * scale,
    );
    let overlay = Rect::from_center_size(overlay_center, Vec2::splat(OVERLAY * scale));
    let glyph = overlay.shrink(GLYPH_INSET * scale);
    let hit = icon.union(overlay.expand(RING * scale));
    BadgeLayout {
        slot,
        icon,
        overlay,
        glyph,
        hit,
    }
}

/// 按布局画徽标；`texture` 为空（资源缺失 / 解码失败）时降级为品牌色圆底，不 panic。
fn paint_parts(
    ui: &Ui,
    kind: RoleBadgeKind,
    parts: &BadgeLayout,
    texture: Option<&TextureHandle>,
    scale: f32,
) {
    if scale <= 0.0 {
        return;
    }
    let painter = ui.painter();
    if let Some(texture) = texture {
        painter.image(
            texture.id(),
            parts.icon,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        painter.circle_filled(
            parts.icon.center(),
            parts.icon.width() * 0.5,
            theme::brand(),
        );
    }
    // 描边环用卡片底色，把品牌色圆底与 app 图标 / 照片壁纸隔开（浅色深色都成立）。
    let ring = parts.overlay.expand(RING * scale);
    painter.circle_filled(ring.center(), ring.width() * 0.5, theme::card_bg());
    painter.circle_filled(
        parts.overlay.center(),
        parts.overlay.width() * 0.5,
        theme::brand(),
    );
    let ink = theme::on_brand();
    match glyph(kind) {
        RoleGlyph::Lucide(icon) => icons::paint(ui, icon, parts.glyph, ink),
        RoleGlyph::Telegram(icon) => tg_icons::paint(ui, icon, parts.glyph, ink),
    }
}

/// 绘制角色徽标（不含交互），返回布局供调用方 / 单测复用。
pub fn paint(
    ui: &Ui,
    kind: RoleBadgeKind,
    slot_left: f32,
    center_y: f32,
    scale: f32,
) -> BadgeLayout {
    let parts = layout(slot_left, center_y, scale);
    let texture = app_icon_texture(ui.ctx());
    paint_parts(ui, kind, &parts, texture.as_ref(), scale);
    parts
}

/// 绘制并挂交互：悬浮显示角色提示，点击 `toast::info` 弹出可见反馈。
pub fn show(
    ui: &Ui,
    kind: RoleBadgeKind,
    slot_left: f32,
    center_y: f32,
    scale: f32,
) -> egui::Response {
    let parts = paint(ui, kind, slot_left, center_y, scale);
    let resp = ui.interact(
        parts.hit,
        ui.scope_id().with(("profile_role_badge", kind as usize)),
        Sense::click(),
    );
    let resp = resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(kind.label_text());
    if resp.clicked() {
        toast::info(kind.label_text());
    }
    resp
}

/// 应用图标纹理，按 egui 临时数据缓存一帧只解码一次；失败时缓存 `None`，不重复刷日志。
fn app_icon_texture(ctx: &egui::Context) -> Option<TextureHandle> {
    let id = egui::Id::unique("role_badge_app_icon_texture");
    if let Some(cached) = ctx.data_mut(|data| data.get_temp::<Option<TextureHandle>>(id)) {
        return cached;
    }
    let texture = decode_app_icon()
        .map(|image| ctx.load_texture("role-badge-app-icon", image, egui::TextureOptions::LINEAR));
    if texture.is_none() {
        eprintln!("[role-badge] 应用图标不可用（assets/app/icon-512.png），降级为品牌色圆底");
    }
    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
    texture
}

/// 从运行时资源读 `assets/app/icon-512.png`，解码并预缩到 `ICON_TEX` 见方。
fn decode_app_icon() -> Option<egui::ColorImage> {
    let bytes = crate::assets::bytes("assets/app/icon-512.png");
    if bytes.is_empty() {
        return None;
    }
    let decoded = image::load_from_memory(bytes).ok()?.to_rgba8();
    let resized = if decoded.width() == ICON_TEX && decoded.height() == ICON_TEX {
        decoded
    } else {
        image::imageops::resize(
            &decoded,
            ICON_TEX,
            ICON_TEX,
            image::imageops::FilterType::Lanczos3,
        )
    };
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [ICON_TEX as usize, ICON_TEX as usize],
        resized.as_raw(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(value: u8) -> f32 {
        let value = value as f32 / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let luminance = |color: Color32| {
            0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
        };
        let (light, dark) = (
            luminance(a).max(luminance(b)),
            luminance(a).min(luminance(b)),
        );
        (light + 0.05) / (dark + 0.05)
    }

    #[test]
    fn role_chip_colors_are_distinct_and_readable_in_both_themes() {
        let roles = [
            RoleBadgeKind::Developer,
            RoleBadgeKind::Contributor,
            RoleBadgeKind::OfficialGroup,
        ];
        for dark in [false, true] {
            let colors: Vec<_> = roles.iter().map(|&kind| chip_colors(kind, dark)).collect();
            for (kind, (background, foreground)) in roles.iter().zip(&colors) {
                let ratio = contrast(*background, *foreground);
                assert!(
                    ratio >= 4.5,
                    "{kind:?} dark={dark}: {background:?} on {foreground:?}, contrast={ratio}"
                );
            }
            for (index, (background, _)) in colors.iter().enumerate() {
                assert!(colors[index + 1..]
                    .iter()
                    .all(|(other, _)| other != background));
            }
        }
    }
}
