//! 钱包卡单测：设计稿几何、余额 / 地址换算、透视投影与材质配色。

use eframe::egui::{self, Color32, Pos2, RawInput, Rect, Vec2};

use crate::store::profile::AreaPosition;

use super::cards::{address_columns_big, format_gram_address_lines, format_gram_balance};
use super::paint::{
    clamp_inside_rounded, layout_tracked_galley, paint_galley_projected, rounded_rect_sdf,
    CardWeight, Projection,
};
use super::pattern;
use super::state::{default_material, material_from_palette, rgb, rgba};
use super::stickers::{sticker_drop_pose, sticker_rect};
use super::{Palette, TiltState, DESIGN_HEIGHT, DESIGN_WIDTH};

#[test]
fn design_height_matches_web_round() {
    assert_eq!((84.0 * DESIGN_HEIGHT / DESIGN_WIDTH).round() as i32, 51);
    assert_eq!((400.0 * DESIGN_HEIGHT / DESIGN_WIDTH).round() as i32, 243);
}

/// TDLib areaPosition → 卡片矩形（walletCardStickerRect 同口径）。
///
/// 数据形状照 `assets/td_api.tl` 的 areaPosition：X / Y 是贴纸中心相对卡片宽 / 高的
/// 百分比，宽 / 高同样是百分比，圆角按卡片**宽度**取百分比。
#[test]
fn area_position_maps_to_card_rect() {
    let position = AreaPosition {
        x: 50.0,
        y: 50.0,
        width: 20.0,
        height: 30.0,
        rotation: 12.0,
        corner_radius: 5.0,
    };
    let rect = sticker_rect(position, DESIGN_WIDTH, DESIGN_HEIGHT);
    assert!((rect.width - 80.0).abs() < 0.001);
    assert!((rect.height - 72.9).abs() < 0.001);
    // 中心落在卡片正中：left = 200 - 40，top = 121.5 - 36.45。
    assert!((rect.left - 160.0).abs() < 0.001);
    assert!((rect.top - 85.05).abs() < 0.001);
    assert!((rect.rotation - 12.0).abs() < 0.001);
    // 圆角按宽度取百分比：5% × 400 = 20。
    assert!((rect.radius - 20.0).abs() < 0.001);
}

/// 缩略卡（84×51）用同一套百分比等比缩放：贴纸不会因为卡小就跑到卡外。
#[test]
fn area_position_scales_to_mini_card() {
    let position = AreaPosition {
        x: 25.0,
        y: 80.0,
        width: 30.0,
        height: 30.0,
        rotation: 0.0,
        corner_radius: 0.0,
    };
    let rect = sticker_rect(position, 84.0, 51.0);
    assert!((rect.width - 84.0 * 0.30).abs() < 0.001);
    assert!((rect.height - 51.0 * 0.30).abs() < 0.001);
    assert!((rect.left - (84.0 * 0.25 - rect.width * 0.5)).abs() < 0.001);
    assert!((rect.top - (51.0 * 0.80 - rect.height * 0.5)).abs() < 0.001);
    // 大卡与缩略卡按宽度等比的圆角也按同一比例缩放。
    assert!(rect.radius.abs() < 1e-6);
}

/// 默认蓝卡不铺符号点阵；礼物卡必须铺（颜色来自礼物 backdrop 推导的材质）。
#[test]
fn pattern_layer_only_draws_for_gift_cards() {
    let blue = default_material();
    assert_eq!(blue.pattern_opacity, 0.0, "蓝卡不画点阵");
    let palette = Palette {
        center: 0xff9a7b,
        edge: 0xc2410c,
        accent: 0xffffff,
        text: 0xffffff,
    };
    let gift = material_from_palette(palette);
    assert!(gift.pattern_opacity > 0.0, "礼物卡必须有点阵");
    assert!(
        pattern::slots(DESIGN_WIDTH, DESIGN_HEIGHT).len() > 8,
        "设计稿尺寸下点阵格数必须足够铺满卡面"
    );
}

#[test]
fn balance_splits_whole_and_two_decimals() {
    assert_eq!(format_gram_balance(12.5), ("12".into(), ".50".into()));
    assert_eq!(format_gram_balance(0.01), ("0".into(), ".01".into()));
    assert_eq!(format_gram_balance(1234.567), ("1234".into(), ".57".into()));
    assert_eq!(format_gram_balance(-12.5), ("12".into(), ".50".into()));
    assert_eq!(format_gram_balance(0.005), ("0".into(), ".01".into()));
    assert_eq!(format_gram_balance(1.999), ("2".into(), ".00".into()));
}

#[test]
fn address_splits_into_two_columns_of_six_groups() {
    let address = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijkl";
    assert_eq!(address.len(), 48);
    let columns = address_columns_big(address);
    assert_eq!(columns[0].split(' ').count(), 6);
    assert_eq!(columns[1].split(' ').count(), 6);
    assert_eq!(columns[0].len(), 29); // 24 字符 + 5 个空格
    assert_eq!(columns[1].len(), 29);

    let lines = format_gram_address_lines(address);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], columns[0]);
    assert_eq!(lines[1], columns[1]);
}

#[test]
fn address_shorter_than_one_group_is_single_line() {
    let lines = format_gram_address_lines("abc");
    assert_eq!(lines, vec!["ABC".to_string()]);
    let columns = address_columns_big("abc");
    assert_eq!(columns[0], "ABC");
    assert!(columns[1].is_empty());
}

#[test]
fn projection_is_identity_at_zero_tilt() {
    let rect = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(400.0, 243.0));
    let projection = Projection::new(rect, TiltState::default());
    for point in [rect.center(), rect.left_top(), rect.right_bottom()] {
        let projected = projection.project(point);
        assert!((projected - point).length() < 0.01);
        assert!((projection.scale_at(point) - 1.0).abs() < 0.0001);
    }
}

#[test]
fn clamp_moves_outside_points_inside_rounded_rect() {
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 243.0));
    let outside = Pos2::new(410.0, -10.0);
    let clamped = clamp_inside_rounded(rect, 15.0, outside);
    assert!(rounded_rect_sdf(rect, 15.0, clamped) <= 0.01);
    assert!(rect.contains(clamped));
}

#[test]
fn default_material_matches_web_blue_card() {
    let material = default_material();
    assert_eq!(material.background, rgb(0x0479e6));
    assert_eq!(material.accent, rgb(0x6ddcff));
    assert_eq!(material.layers.address, rgba(0x0045d0, 0.85));
}

#[test]
fn gift_material_keeps_gift_hue() {
    let palette = Palette {
        center: 0xff6f61,
        edge: 0x7a2f6a,
        accent: 0xffffff,
        text: 0xffffff,
    };
    let material = material_from_palette(palette);
    assert_ne!(material.background, default_material().background);
    assert_eq!(material.text, Color32::WHITE);
}

/// 整行字形网格必须按字体图集归一化 UV；漏掉归一化时文本会整层消失。
#[test]
fn projected_galley_keeps_text_uvs_normalized() {
    let ctx = egui::Context::default();
    let mut input = RawInput::default();
    input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0)));
    let mut output = ctx.run_ui(input, |ui| {
        let painter = ui.painter();
        let galley = layout_tracked_galley(
            painter,
            "GRAM 0.20",
            16.0,
            CardWeight::Medium,
            1.0,
            Color32::WHITE,
        );
        assert!(
            !galley.rows[0].row.visuals.mesh.vertices.is_empty(),
            "整行排版必须生成字形网格"
        );
        let rect = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(470.0, 286.0));
        let projection = Projection::new(
            rect,
            TiltState {
                tilt_x: 10.0,
                tilt_y: 24.0,
            },
        );
        paint_galley_projected(painter, &projection, rect.min, &galley, false, 1.0, None);
    });
    let mesh = output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Mesh(mesh) if !mesh.vertices.is_empty() => Some(mesh),
            _ => None,
        })
        .expect("投影文本必须提交一个非空 Mesh");
    assert!(
        mesh.vertices
            .iter()
            .all(|vertex| (0.0..=1.0).contains(&vertex.uv.x) && (0.0..=1.0).contains(&vertex.uv.y)),
        "字形 UV 必须归一化到字体图集 0..1"
    );
    output.textures_delta.clear();
}
/// 卡面法币估值：汇率未知（<= 0）或金额非法时不画这一行，否则按 1 Gram 的美元汇率换算。
#[test]
fn fiat_label_formats_usd_or_skips() {
    assert_eq!(super::cards::fiat_label(100.0, 0.0), None);
    assert_eq!(super::cards::fiat_label(100.0, -0.5), None);
    assert_eq!(super::cards::fiat_label(f64::NAN, 0.5), None);
    assert_eq!(
        super::cards::fiat_label(100.0, 0.0123).as_deref(),
        Some("≈ US$1.23")
    );
    // 不足 1 美分时保留 4 位小数，不显示成 US$0.00。
    assert_eq!(
        super::cards::fiat_label(0.0001, 1.0).as_deref(),
        Some("≈ US$0.0001")
    );
}

/// 贴纸入场动画关键帧（1.5× 透明 → 45% 不透明 →
/// 72% 压到 0.96× → 100% 回到 1×）。
#[test]
fn sticker_drop_follows_web_keyframes() {
    let (scale, opacity) = sticker_drop_pose(0.0);
    assert!((scale - 1.5).abs() < 1e-4, "起始必须是 1.5 倍大小");
    assert!(opacity.abs() < 1e-4, "起始必须完全透明");

    let (_, opacity) = sticker_drop_pose(0.7 * 0.45);
    assert!((opacity - 1.0).abs() < 1e-4, "45% 时必须已经淡入完成");

    let (scale, opacity) = sticker_drop_pose(0.7 * 0.72);
    assert!((scale - 0.96).abs() < 1e-4, "72% 时压到 0.96 倍");
    assert!((opacity - 1.0).abs() < 1e-4);

    let (scale, opacity) = sticker_drop_pose(0.7);
    assert!((scale - 1.0).abs() < 1e-4, "结束时回到原尺寸");
    assert!((opacity - 1.0).abs() < 1e-4);

    // 负时长 / 超出时长都钳制在两端，透明度始终在 0..=1 之内。
    for elapsed in [-1.0, 0.0, 0.1, 0.35, 0.7, 5.0] {
        let (scale, opacity) = sticker_drop_pose(elapsed);
        assert!(scale > 0.0);
        assert!((0.0..=1.0).contains(&opacity));
    }
}
