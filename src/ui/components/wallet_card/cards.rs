//! 大卡与缩略卡的合成：余额 / 卡名 / 竖排地址排版，以及小卡与大卡的绘制入口。

use eframe::egui::{self, Color32, Pos2, Rect, Ui, Vec2};

use crate::ui::components::{diamond, diamond_view};

use super::animation::tilt_factors;
use super::chip::paint_chip;
use super::decor::{paint_aurora, paint_glow, paint_rim_light, paint_sparkles, paint_vinyl};
use super::paint::{
    intersect_rect, layout_tracked_galley, layout_tracked_galley_with_font, measure_tracked,
    paint_box_shadow, paint_face_highlight, paint_galley_projected, paint_shadows, paint_surface,
    paint_text_at, paint_thickness, paint_tracked_text, paint_tracked_text_x, CardWeight,
    Projection, TrackedStyle,
};
use super::pattern::paint_pattern;
use super::state::{material_for, CardData, CardMaterial, Palette, StickerPlacement, TiltState};
use super::stickers::paint_stickers;
use super::{DESIGN_RADIUS, DESIGN_WIDTH};

/// 余额：整数大字号 + 两位小数小字号 + 单位 GRAM。
pub(super) fn format_gram_balance(gram: f64) -> (String, String) {
    let cents = if gram.is_finite() {
        (gram.abs() * 100.0).round().min(i64::MAX as f64) as i64
    } else {
        0
    };
    (format!("{}", cents / 100), format!(".{:02}", cents % 100))
}

/// 卡面法币估值文本：Gram ×（1 Gram 的美元汇率）。
///
/// 汇率只有 TDLib 选项 `million_gram_to_usd_rate` 这一个来源，App 侧已换算成
/// 「美元 / Gram」存进 `settings.wallet_extra.revenue_usd_rate`；资料页大卡与钱包页卡
/// 共用本函数，不各写一份格式化。汇率未知（<= 0）时返回 None——卡面只省略这一行，
/// 不画 `≈ US$0.00` 这种假数据（V3）。
pub fn fiat_label(gram: f64, usd_per_gram: f32) -> Option<String> {
    if !(usd_per_gram > 0.0) || !gram.is_finite() {
        return None;
    }
    let usd = gram * usd_per_gram as f64;
    let digits = if usd.abs() > 0.0 && usd.abs() < 0.01 {
        4
    } else {
        2
    };
    Some(format!("≈ US${usd:.digits$}"))
}

fn paint_balance_big(
    painter: &egui::Painter,
    projection: &Projection,
    rect: Rect,
    material: &CardMaterial,
    gram: f64,
    scale: f32,
) {
    let (whole_text, fraction_text) = format_gram_balance(gram);
    // .twc-balance 29px/line-height 1，.twc-amount 500 + ls .035em + tabular-nums
    // .twc-amount-frac .72em + ls .02em，.twc-unit 1.02em + ls .01em + margin-left .22em + scaleX(.9)。
    let whole_size = 29.0 * scale;
    let fraction_size = whole_size * 0.72;
    let unit_size = whole_size * 1.02;
    let color = material.text;
    let shadow = Some((material.layers.unit_shadow, Vec2::new(0.0, scale)));
    // .twc-balance top 是行盒顶；egui 的 galley 顶含 ascent 上方的空白
    // 实际要 +3pt 才能和 93 行对齐（19/20 行的墨迹 y 一致）。
    let left = rect.left() + 66.0 * scale;
    let top = rect.top() + 89.0 * scale;
    let whole_tracking = 0.035 * whole_size;
    let fraction_tracking = 0.02 * fraction_size;
    let whole = layout_tracked_galley(
        painter,
        &whole_text,
        whole_size,
        CardWeight::Medium,
        whole_tracking,
        color,
    );
    let fraction = layout_tracked_galley(
        painter,
        &fraction_text,
        fraction_size,
        CardWeight::Medium,
        fraction_tracking,
        color,
    );
    let whole_width = whole.size().x;
    let fraction_width = fraction.size().x;

    paint_galley_projected(
        painter,
        projection,
        Pos2::new(left, top),
        &whole,
        false,
        1.0,
        shadow,
    );
    paint_galley_projected(
        painter,
        projection,
        Pos2::new(left + whole_width, top),
        &fraction,
        false,
        1.0,
        shadow,
    );
    // .twc-unit 的 margin-left 是 0.22em（相对自身字号）。
    let unit_local = Pos2::new(left + whole_width + fraction_width + 0.22 * unit_size, top);
    let unit = layout_tracked_galley(
        painter,
        "GRAM",
        unit_size,
        CardWeight::Medium,
        0.01 * unit_size,
        material.accent,
    );
    paint_galley_projected(
        painter,
        projection,
        unit_local,
        &unit,
        false,
        0.9,
        Some((material.layers.unit_shadow, Vec2::new(0.0, scale))),
    );
}

/// 法币估值行（left 41 / top 119 / 18px / 500 / letter-spacing .01em）。
fn paint_fiat(
    painter: &egui::Painter,
    projection: &Projection,
    rect: Rect,
    material: &CardMaterial,
    fiat: Option<&str>,
    scale: f32,
) {
    let Some(text) = fiat.map(str::trim).filter(|text| !text.is_empty()) else {
        return;
    };
    let size = 18.0 * scale;
    let galley = layout_tracked_galley(
        painter,
        text,
        size,
        CardWeight::Medium,
        0.01 * size,
        material.layers.fiat,
    );
    // 行盒修正与余额同源：CSS top 是行盒顶，galley 顶还要再垫一点（29px 时 +3，18px 折 +2）。
    let local = Pos2::new(rect.left() + 41.0 * scale, rect.top() + 121.0 * scale);
    paint_galley_projected(
        painter,
        projection,
        local,
        &galley,
        false,
        1.0,
        Some((material.layers.unit_shadow, Vec2::new(0.0, 1.0 * scale))),
    );
}

fn paint_name(
    painter: &egui::Painter,
    projection: &Projection,
    rect: Rect,
    material: &CardMaterial,
    name: &str,
    scale: f32,
) {
    let display = name.trim().to_uppercase();
    if display.is_empty() {
        return;
    }
    // .twc-name：13.5px / 700 / letter-spacing -0.03em / uppercase / bottom 20 / left 30。
    let size = 13.5 * scale;
    let tracking = -0.03 * size;
    let galley = layout_tracked_galley(
        painter,
        &display,
        size,
        CardWeight::Bold,
        tracking,
        material.text,
    );
    let local = Pos2::new(
        rect.left() + 30.0 * scale,
        rect.bottom() - 17.0 * scale - galley.size().y,
    );
    paint_galley_projected(
        painter,
        projection,
        local,
        &galley,
        false,
        1.0,
        Some((material.layers.stone_shadow, Vec2::new(0.0, 2.0 * scale))),
    );
}

// ── 地址 ────────────────────────────────────────────────────

fn address_groups(address: &str) -> Vec<String> {
    let upper = address.trim().to_uppercase();
    upper
        .chars()
        .collect::<Vec<char>>()
        .chunks(4)
        .map(|chunk| chunk.iter().collect::<String>())
        .collect()
}

/// formatGramAddress：每 4 字符一组，从中间折成两行。
pub(super) fn format_gram_address_lines(address: &str) -> Vec<String> {
    let groups = address_groups(address);
    if groups.is_empty() {
        return Vec::new();
    }
    if groups.len() < 2 {
        return vec![groups.join(" ")];
    }
    let line_break = groups.len() / 2;
    vec![
        groups[..line_break].join(" "),
        groups[line_break..].join(" "),
    ]
}

/// 大卡地址列：前 6 组是右列，其余是左列。
pub(super) fn address_columns_big(address: &str) -> [String; 2] {
    let groups = address_groups(address);
    let first = groups.iter().take(6).cloned().collect::<Vec<_>>().join(" ");
    let second = groups.iter().skip(6).cloned().collect::<Vec<_>>().join(" ");
    [first, second]
}

/// 竖排地址：逐字排版（letterSpacing 1.5px / 1.2px，egui 没有字距，只能自己累加）。
fn paint_address_column(
    painter: &egui::Painter,
    projection: &Projection,
    start: Pos2,
    text: &str,
    font_size: f32,
    tracking: f32,
    color: Color32,
    shadow: Option<Color32>,
    scale: f32,
) {
    if text.is_empty() {
        return;
    }
    // `font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace`。
    // 整列一次排版，再按 90° 旋转把字形网格投到卡面上；不再逐字排版（逐字会让
    // epaint 的 galley 缓存因每个字符字号不同而全部 miss）。
    let galley = layout_tracked_galley_with_font(
        painter,
        text,
        crate::theme::mono_font(font_size),
        tracking,
        color,
    );
    paint_galley_projected(
        painter,
        projection,
        start,
        &galley,
        true,
        1.0,
        shadow.map(|shadow_color| (shadow_color, Vec2::new(0.0, 1.0 * scale))),
    );
}

fn paint_address_big(
    painter: &egui::Painter,
    projection: &Projection,
    rect: Rect,
    material: &CardMaterial,
    address: &str,
    scale: f32,
) {
    let columns = address_columns_big(address);
    let font_size = 11.0 * scale;
    let tracking = 1.5 * scale;
    for (index, text) in columns.iter().enumerate() {
        if text.is_empty() {
            continue;
        }
        let x = rect.left() + if index == 0 { 383.0 } else { 370.0 } * scale;
        let y = rect.top() + 12.0 * scale;
        paint_address_column(
            painter,
            projection,
            Pos2::new(x, y),
            text,
            font_size,
            tracking,
            material.layers.address,
            Some(Color32::from_white_alpha(41)),
            scale,
        );
    }
}

// ── 大卡 / 缩略卡 ───────────────────────────────────────────

/// 缩略卡，rect 由调用方给定（资料页是 84×51）。
///
/// 配色与贴纸和大卡同源：palette = None 是默认蓝卡，Some 是背景礼物的 backdrop 推导色；
/// 贴纸按 areaPosition 百分比等比缩到 84×51（缩略卡本身不画贴纸
/// 但同一份数据在两种尺寸下必须一致，否则大卡 / 缩略卡看起来是两张不同的卡）。
pub fn paint_mini(
    ui: &Ui,
    rect: Rect,
    address: &str,
    gram: f64,
    name: &str,
    palette: Option<Palette>,
    _stickers: &[StickerPlacement],
    symbol: Option<&crate::store::message::StickerItem>,
) {
    if rect.width() < 1.0 || rect.height() < 1.0 || !ui.is_rect_visible(rect) {
        return;
    }
    let scale = rect.width() / DESIGN_WIDTH;
    let radius = DESIGN_RADIUS * scale;
    let material = material_for(palette);
    let projection = Projection::new(rect, TiltState::default());
    let painter = ui.painter().clone();

    // .wcm: box-shadow 0 2px 6px rgb(0 30 60 / .35) + inset 0 1px 0 白 20%
    //
    // 颜色是**中性深蓝灰** rgb(0 30 60)，不是卡片自己的 edgeColor：蓝卡 edge 是
    // rgb(0x0a4d90)（饱和蓝），乘 0.35 后在卡片下缘压出一道发蓝的硬边，
    // 在浅色资料页上就是用户看到的「阴影发脏」。礼物粉 / 橙卡同理，一律中性色。
    paint_box_shadow(
        &painter,
        rect,
        radius,
        Vec2::new(0.0, 2.0 * scale),
        6.0 * scale,
        Color32::from_rgba_unmultiplied(0, 30, 60, 89),
    );

    // 缩略卡没有 is-sheen 的 1.22 放大：底图 1:1 铺满。
    // 缩略卡是静止的，恒等投影下 2×2 网格就够（UV 线性插值对大三角形也是精确的）。
    paint_surface(
        &painter,
        ui.ctx(),
        &projection,
        rect,
        radius,
        palette,
        1.0,
        false,
    );
    paint_face_highlight(&painter, &projection, rect, radius);

    let clipped = painter.with_clip_rect(intersect_rect(painter.clip_rect(), rect));

    // 点阵：在卡面纹理之上、文字之下。
    //
    // 缩略卡**不画贴纸、不画 3D 钻石**：84×51 的尺寸下贴纸会盖掉大半张卡面
    //（礼物贴纸本身接近整张礼物图），钻石的 256×208 贴图缩到 ~10pt 只会糊成一团白点。
    // 两者是详情页大卡才有的内容。
    paint_pattern(ui, &clipped, &projection, rect, &material, symbol, scale);

    // 余额：.wcm-balance（整数 + 小数同字号，GRAM 0.9em 强调色）。
    // .wcm-balance：700 字重、整数与小数同字号、gap .18em；
    // .wcm-unit 是 .9em / 500 / accent 色 + scaleX(.88)。
    let (whole, fraction) = format_gram_balance(gram);
    let amount_text = format!("{whole}{fraction}");
    let amount_size = 30.0 * scale;
    let unit_size = amount_size * 0.9;
    let gap = 0.18 * amount_size;
    let color = material.text;
    let shadow = Some((material.layers.unit_shadow, Vec2::new(0.0, scale)));
    let amount_width = measure_tracked(&painter, &amount_text, amount_size, CardWeight::Bold, 0.0);
    let left = rect.left() + 69.0 * scale;
    let top = rect.top() + 91.0 * scale;
    paint_tracked_text(
        &clipped,
        &projection,
        Pos2::new(left, top),
        &amount_text,
        TrackedStyle {
            size: amount_size,
            color,
            weight: CardWeight::Bold,
            tracking: 0.0,
        },
        shadow,
    );
    let unit_local = Pos2::new(left + amount_width + gap, top);
    paint_tracked_text_x(
        &clipped,
        &projection,
        unit_local,
        "GRAM",
        TrackedStyle {
            size: unit_size,
            color: material.accent,
            weight: CardWeight::Medium,
            tracking: 0.0,
        },
        0.88,
        shadow,
    );

    // 芯片（缩略卡是 160° 银色渐变 + 细边框，没有大卡的内阴影 / 移动高光）。
    paint_chip(
        &clipped,
        ui,
        &projection,
        rect,
        &material,
        scale,
        true,
        0.0,
        0.0,
        false,
    );

    // 卡名：.wcm-name（left 30 / bottom 18 / 13.5*scale / 700 / -0.02em / 保持原大小写）。
    let display = name.trim();
    if !display.is_empty() {
        let name_size = 14.0 * scale;
        let galley = painter.layout_no_wrap(
            display.to_string(),
            crate::theme::bold_font(name_size),
            material.text,
        );
        paint_text_at(
            &clipped,
            &projection,
            Pos2::new(
                rect.left() + 30.0 * scale,
                rect.bottom() - 18.0 * scale - galley.size().y,
            ),
            display,
            name_size,
            material.text,
            None,
            true,
        );
    }

    // 地址：白色 55%，两列竖排。
    //
    // 每列旋转 90°、原点在左上角，即文字从锚点**向下**排——锚点在卡片右缘内侧、
    // 列与列之间向**左**错开 10px（第一列贴右缘，第二列在它左边）。方向反了会把
    // 第二列推出卡片外，露出卡面之外的一串竖排字符。
    let lines = format_gram_address_lines(address);
    for (index, text) in lines.iter().enumerate() {
        if text.is_empty() {
            continue;
        }
        let x = rect.right() - 6.0 * scale - index as f32 * 10.0 * scale;
        let y = rect.top() + 10.0 * scale;
        paint_address_column(
            &clipped,
            &projection,
            Pos2::new(x, y),
            text,
            10.0 * scale,
            1.2 * scale,
            Color32::from_rgba_unmultiplied(255, 255, 255, 140),
            None,
            scale,
        );
    }
}

/// 大卡。返回 true = 本帧点了 QR 芯片（调用方弹收款弹窗）。
///
/// tilt 由 tilt_interaction 更新；paint 只按传入的姿态绘制。芯片一律按可交互处理
/// （actionable；CardData 里没有这个参数位，资料页 / 大卡弹层的芯片都是收款入口）
/// 是否弹窗由调用方决定。
pub fn paint(ui: &mut Ui, rect: Rect, data: &CardData, tilt: TiltState) -> bool {
    if rect.width() < 1.0 || rect.height() < 1.0 || !ui.is_rect_visible(rect) {
        return false;
    }
    let _ = data.width; // 卡面几何以调用方给的 rect 为准（data.width 用于外部布局换算）
    let scale = rect.width() / DESIGN_WIDTH;
    let radius = DESIGN_RADIUS * scale;
    let material = material_for(data.palette);
    let projection = Projection::new(rect, tilt);
    let (dx, dy) = tilt_factors(tilt);
    let painter = ui.painter().clone();

    let bounds = projection.bbox(rect);
    paint_shadows(&painter, bounds, radius, &material, scale, tilt);
    paint_thickness(&painter, &projection, rect, radius, &material, scale, tilt);

    let clipped = painter.with_clip_rect(intersect_rect(painter.clip_rect(), bounds.expand(2.0)));

    // 蓝色卡：底图 1.22 倍，礼物卡：径向渐变 1:1。
    let crop = if data.palette.is_some() { 1.0 } else { 1.22 };
    paint_surface(
        &clipped,
        ui.ctx(),
        &projection,
        rect,
        radius,
        data.palette,
        crop,
        dx.abs() > 0.002 || dy.abs() > 0.002,
    );
    paint_face_highlight(&clipped, &projection, rect, radius);

    // 点阵层：背景礼物的 symbol 铺在材质之上、极光之前。
    paint_pattern(
        ui,
        &clipped,
        &projection,
        rect,
        &material,
        data.symbol,
        scale,
    );

    // 装饰层：极光 → 黑胶 → 锥形反光 → 镜面高光 → 星点。
    paint_aurora(
        &clipped,
        ui.ctx(),
        &projection,
        rect,
        radius,
        &material,
        dx,
        dy,
    );
    paint_vinyl(
        &clipped,
        &projection,
        rect,
        radius,
        scale,
        dx.abs() > 0.002 || dy.abs() > 0.002,
    );
    paint_glow(
        &clipped,
        ui.ctx(),
        &projection,
        rect,
        radius,
        &material,
        dx,
        dy,
    );
    paint_sparkles(&clipped, &projection, rect, scale);

    // 贴纸层：收藏礼物压在纹理 / 点阵 / 装饰光之上，文字与芯片之下
    // .twc-stickers z-index 1
    // .twc-content z-index 2）。
    paint_stickers(ui, &clipped, &projection, rect, data.stickers);

    // 钻石在内容层、文字之下（DOM 顺序：stone 先于 balance）。
    // 独立交互：可按住拖动旋转，自转由 diamond_view 自己推进。
    let stone_size = diamond::size_for_width(56.0 * scale * 0.66);
    let stone_local = Rect::from_center_size(
        Pos2::new(
            rect.left() + 19.0 * scale + 28.0 * scale,
            rect.top() + 75.0 * scale + 28.0 * scale,
        ),
        stone_size,
    );
    let k = projection.scale_at(stone_local.center());
    let stone_rect =
        Rect::from_center_size(projection.project(stone_local.center()), stone_size * k);
    diamond_view::show_opts(
        ui,
        stone_rect,
        rect,
        diamond_view::Options {
            palette: 1,
            press_zoom: false,
            press_scale: 1.0,
            spin: true,
            id: ui.scope_id().with("wallet_card_diamond"),
            debug: false,
        },
    );

    // 信息层：余额 / 法币估值 / 卡名 / 竖排地址。
    paint_balance_big(&clipped, &projection, rect, &material, data.gram, scale);
    paint_fiat(&clipped, &projection, rect, &material, data.fiat, scale);
    paint_name(&clipped, &projection, rect, &material, data.name, scale);
    paint_address_big(&clipped, &projection, rect, &material, data.address, scale);

    // 边缘光（在内容之后、芯片之前）。
    paint_rim_light(&clipped, &projection, rect, radius, &material, tilt, scale);

    // QR 银牌芯片（在 face 之后，压在内容）。
    let chip_hit = paint_chip(
        &clipped,
        ui,
        &projection,
        rect,
        &material,
        scale,
        false,
        dx,
        dy,
        true,
    );
    chip_hit
}
