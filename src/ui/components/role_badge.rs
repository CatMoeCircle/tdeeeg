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
    use eframe::egui::{Event, FullOutput, Modifiers, PointerButton, RawInput};

    fn screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0))
    }

    #[test]
    fn role_glyphs_match_developer_group_and_contributor() {
        assert_eq!(
            glyph(RoleBadgeKind::Developer),
            RoleGlyph::Lucide(Icon::Code),
            "开发者 → code 相关图标"
        );
        assert_eq!(
            glyph(RoleBadgeKind::OfficialGroup),
            RoleGlyph::Lucide(Icon::Users),
            "官方群组 → 群组标志"
        );
        assert_eq!(
            glyph(RoleBadgeKind::Contributor),
            RoleGlyph::Telegram(TgIcon::Boost),
            "贡献者 → 官方闪电形资源"
        );
    }

    #[test]
    fn layout_keeps_badge_in_slot_and_overlay_at_icon_bottom_right() {
        for scale in [1.0_f32, 16.0 / 24.0, 1.25] {
            let parts = layout(100.0, 60.0, scale);
            let slot_w = SLOT * scale;
            assert!((parts.slot.width() - slot_w).abs() < 0.01);
            assert!((parts.slot.height() - slot_w).abs() < 0.01);
            assert!((parts.icon.width() - ICON * scale).abs() < 0.01);
            assert!(
                parts.slot.contains_rect(parts.icon),
                "应用图标必须落在 24pt 槽位内：{:?} in {:?}",
                parts.icon,
                parts.slot
            );
            // 角标圆心在应用图标的右下象限，且圆心到图标右边 / 下边距离一致。
            let dx = parts.overlay.center().x - parts.icon.center().x;
            let dy = parts.overlay.center().y - parts.icon.center().y;
            assert!(dx > 0.0 && dy > 0.0, "角标应在图标右下角");
            assert!((dx - dy).abs() < 0.01, "角标应贴右下角等距");
            // 角标圆 + 描边环不越出槽位的水平范围（高度略探出 1.5pt，仍在昵称行内）。
            let ring = parts.overlay.expand(RING * scale);
            assert!(ring.left() >= parts.slot.left() - 0.01);
            assert!(ring.right() <= parts.slot.right() + 0.01);
            assert!(parts.glyph.shrink(0.01).is_positive());
            assert!(parts.glyph.center().distance(parts.overlay.center()) < 0.01);
            assert!(parts.hit.contains_rect(parts.icon));
            assert!(parts.hit.contains_rect(ring));
        }
    }

    #[test]
    fn app_icon_decodes_from_runtime_assets_with_alpha() {
        let image = decode_app_icon().expect("assets/app/icon-512.png 应能解码");
        assert_eq!(image.resolution(), [ICON_TEX as usize, ICON_TEX as usize]);
        let pixels = image.pixels();
        let opaque = pixels.iter().filter(|p| p.a() > 0).count();
        assert!(
            opaque > (ICON_TEX * ICON_TEX / 2) as usize,
            "图标主体应有内容"
        );
        // 圆角外应有透明像素，保留 PNG 的圆角外形。
        assert!(opaque < pixels.len(), "应用图标应保留透明圆角");
    }

    #[test]
    fn paint_three_roles_emits_shapes_without_panicking() {
        let ctx = egui::Context::default();
        for kind in [
            RoleBadgeKind::Developer,
            RoleBadgeKind::Contributor,
            RoleBadgeKind::OfficialGroup,
        ] {
            let mut output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(screen()),
                    ..Default::default()
                },
                |ui| {
                    let parts = paint(ui, kind, 100.0, 80.0, 1.0);
                    assert!(parts.hit.is_positive());
                },
            );
            output.textures_delta.clear();
            assert!(
                output.shapes.len() >= 4,
                "{kind:?}: 应用图标 + 描边环 + 圆底 + 角标图形至少 4 个 shape，实际 {}",
                output.shapes.len()
            );
        }
    }

    fn badge_frame(
        ctx: &egui::Context,
        kind: RoleBadgeKind,
        events: Vec<Event>,
    ) -> (bool, FullOutput) {
        let input = RawInput {
            screen_rect: Some(screen()),
            events,
            ..Default::default()
        };
        let mut clicked = false;
        let mut output = ctx.run_ui(input, |ui| {
            ui.push_id("role_badge_click_test", |ui| {
                let resp = show(ui, kind, 100.0, 80.0, 1.0);
                clicked = resp.clicked();
            });
        });
        output.textures_delta.clear();
        (clicked, output)
    }

    fn toast_frame(ctx: &egui::Context) -> FullOutput {
        let input = RawInput {
            screen_rect: Some(screen()),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            toast::render(ui.ctx());
        });
        output.textures_delta.clear();
        output
    }

    #[test]
    fn clicking_badge_triggers_visible_toast_feedback() {
        let ctx = egui::Context::default();
        for kind in [
            RoleBadgeKind::Developer,
            RoleBadgeKind::Contributor,
            RoleBadgeKind::OfficialGroup,
        ] {
            let center = layout(100.0, 80.0, 1.0).overlay.center();
            // toast 队列是进程全局的（其它单测可能同时在入队 / 老化），
            // 所以用入队序号证明「本次点击新增了一条」，再核对队列里有对应 info 文案。
            let (seq_before, _) = toast::test_snapshot();
            // 先移动指针建立 hover / press origin，再按下、松开。
            // （悬浮提示文案由 `on_hover_text(kind.label_text())` 直接挂上；egui 的
            // tooltip 有悬停延迟，单帧里不展开，这里只验证点击链路。）
            let (moved_clicked, _) = badge_frame(&ctx, kind, vec![Event::PointerMoved(center)]);
            assert!(!moved_clicked);
            let (pressed_clicked, _) = badge_frame(
                &ctx,
                kind,
                vec![Event::PointerButton {
                    pos: center,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                }],
            );
            assert!(!pressed_clicked, "按下当帧还不算点击");
            let (clicked, _) = badge_frame(
                &ctx,
                kind,
                vec![Event::PointerButton {
                    pos: center,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                }],
            );
            assert!(clicked, "{kind:?}: 点击角色徽标应被识别");
            let (seq_after, items) = toast::test_snapshot();
            assert!(
                seq_after > seq_before,
                "{kind:?}: 点击应入队一条 toast（seq {seq_before} → {seq_after}）"
            );
            let expected = crate::i18n::tr_own(&kind.label_text());
            let has_expected_info = items.iter().any(|(toast_kind, content)| {
                *toast_kind == toast::Kind::Info && *content == expected
            });
            let pending_texts: Vec<&str> =
                items.iter().map(|(_, content)| content.as_str()).collect();
            assert!(
                has_expected_info,
                "{kind:?}: toast 队列里应有 info「{expected}」，实际文案 {pending_texts:?}"
            );
            // 实际渲染一帧 toast 宿主，确保新入队的提示能走通绘制链路（不只停在队列里）。
            let toast_shapes = toast_frame(&ctx).shapes.len();
            assert!(toast_shapes > 0, "{kind:?}: toast 宿主应画出可见卡片");
        }
    }
}
