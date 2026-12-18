//! 对话壁纸页：壁纸预览卡、已保存壁纸行与纯色壁纸网格。

use std::sync::Arc;

use crate::settings::{Settings, Wallpaper};
use crate::theme;
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use crate::ui::layout::backdrop;
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use super::{
    hint, section_end, section_header, switch_row, PageOutcome, SettingsCommand, WallpaperCommand,
};

/// 沿线段画虚线（圆角虚线框用）。
fn dashed_line(p: &egui::Painter, a: Pos2, b: Pos2, color: Color32, dash: f32, gap: f32) {
    let len = (b - a).length();
    if len <= 0.5 {
        return;
    }
    let dir = (b - a) / len;
    let mut t = 0.0;
    while t < len {
        let t2 = (t + dash).min(len);
        p.line_segment([a + dir * t, a + dir * t2], Stroke::new(2.0, color));
        t += dash + gap;
    }
}

/// 文件名（取不到就整个路径）。
fn file_label(path: &std::path::Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// 已选择的自定义图片：缩略图 + 文件名 + 「使用 / 移除」。
///
/// 缩略图和壁纸走同一套 cover/圆角绘制（`backdrop::paint_image_path`），
/// 所以这里看到的就是实际生效的裁切。
fn chosen_wallpaper_row(
    ui: &mut Ui,
    settings: &mut Settings,
    path: &std::path::Path,
    is_video: bool,
    changed: &mut bool,
) {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 84.0), Sense::click());
    let kind = if is_video {
        Wallpaper::Video
    } else {
        Wallpaper::Image
    };
    let selected = settings.wallpaper == kind;
    ui.painter().rect_filled(rect, 12.0, theme::card_bg());
    ui.painter().rect_stroke(
        rect,
        12.0,
        Stroke::new(
            if selected { 2.0 } else { 1.0 },
            if selected {
                theme::brand()
            } else {
                theme::divider()
            },
        ),
        StrokeKind::Inside,
    );
    let thumb = Rect::from_min_size(
        Pos2::new(rect.left() + 8.0, rect.top() + 8.0),
        Vec2::new(84.0, 68.0),
    );
    backdrop::paint_image_path(ui, thumb, CornerRadius::same(8), path);
    widgets::text(
        ui,
        Pos2::new(thumb.right() + 12.0, rect.top() + 16.0),
        if is_video {
            "自定义视频"
        } else {
            "自定义图片"
        },
        13.0,
        theme::text_primary(),
    );
    let name = file_label(path);
    widgets::text(
        ui,
        Pos2::new(thumb.right() + 12.0, rect.top() + 38.0),
        &name,
        11.5,
        theme::text_muted(),
    );
    if !selected {
        widgets::text(
            ui,
            Pos2::new(thumb.right() + 12.0, rect.top() + 58.0),
            "点击使用",
            11.5,
            theme::brand(),
        );
    }

    // 移除（红字）
    let rg = ui.painter().layout_no_wrap(
        crate::i18n::tr("Remove", "移除"),
        egui::FontId::proportional(12.0),
        theme::error(),
    );
    let btn = Rect::from_center_size(
        Pos2::new(rect.right() - 20.0 - rg.size().x * 0.5, rect.center().y),
        Vec2::new(rg.size().x + 16.0, 28.0),
    );
    let remove = ui.interact(
        btn,
        ui.scope_id().with("wallpaper_image_remove"),
        Sense::click(),
    );
    if remove.hovered() {
        ui.painter().rect_filled(
            btn,
            8.0,
            Color32::from_rgba_premultiplied(
                theme::error().r(),
                theme::error().g(),
                theme::error().b(),
                20,
            ),
        );
    }
    ui.painter().galley(
        Pos2::new(
            btn.center().x - rg.size().x * 0.5,
            btn.center().y - rg.size().y * 0.5,
        ),
        rg,
        theme::error(),
    );
    if remove.clicked() {
        if is_video {
            settings.wallpaper_video = None;
        } else {
            settings.wallpaper_image = None;
        }
        if settings.wallpaper == kind {
            settings.wallpaper = Wallpaper::Default;
        }
        *changed = true;
        return;
    }
    if resp.clicked() {
        settings.wallpaper = kind;
        *changed = true;
    }
}

/// 「添加壁纸」虚线按钮。
fn dashed_button(ui: &mut Ui, label: &str, height: f32) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    let color = if resp.hovered() {
        theme::brand()
    } else {
        Color32::from_rgba_premultiplied(0x9a, 0xa4, 0xb1, 0xb3)
    };
    let p = ui.painter();
    let r = 12.0_f32;
    let inset = 1.0;
    let left = rect.left() + inset;
    let right = rect.right() - inset;
    let top = rect.top() + inset;
    let bottom = rect.bottom() - inset;
    dashed_line(
        p,
        Pos2::new(left + r, top),
        Pos2::new(right - r, top),
        color,
        7.0,
        5.0,
    );
    dashed_line(
        p,
        Pos2::new(left + r, bottom),
        Pos2::new(right - r, bottom),
        color,
        7.0,
        5.0,
    );
    dashed_line(
        p,
        Pos2::new(left, top + r),
        Pos2::new(left, bottom - r),
        color,
        7.0,
        5.0,
    );
    dashed_line(
        p,
        Pos2::new(right, top + r),
        Pos2::new(right, bottom - r),
        color,
        7.0,
        5.0,
    );
    let n = 8;
    for i in 0..n {
        let a0 = std::f32::consts::FRAC_PI_2 * i as f32 / n as f32;
        let a1 = std::f32::consts::FRAC_PI_2 * (i as f32 + 0.6) / n as f32;
        // 四个圆角
        let corners = [
            (
                Pos2::new(left + r, top + r),
                std::f32::consts::PI,
                std::f32::consts::PI * 1.5,
            ),
            (
                Pos2::new(right - r, top + r),
                std::f32::consts::PI * 1.5,
                std::f32::consts::TAU,
            ),
            (
                Pos2::new(right - r, bottom - r),
                0.0,
                std::f32::consts::FRAC_PI_2,
            ),
            (
                Pos2::new(left + r, bottom - r),
                std::f32::consts::FRAC_PI_2,
                std::f32::consts::PI,
            ),
        ];
        for (c, base, _end) in corners {
            p.line_segment(
                [
                    Pos2::new(c.x + r * (base + a0).cos(), c.y + r * (base + a0).sin()),
                    Pos2::new(c.x + r * (base + a1).cos(), c.y + r * (base + a1).sin()),
                ],
                Stroke::new(2.0, color),
            );
        }
    }
    let text_color = if resp.hovered() {
        theme::brand()
    } else {
        theme::text_muted()
    };
    let g = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(14.0),
        text_color,
    );
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        text_color,
    );
    resp.clicked()
}

/// 默认壁纸的预览底：主题内容底色 + 轻微纵向渐变 + 细点阵（Telegram 默认壁纸的观感），
/// 避免「跟随 Telegram 默认壁纸」时预览卡是一整块纯灰空白。
fn paint_default_wallpaper(ui: &Ui, rect: Rect, corners: CornerRadius) {
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    let dark = theme::is_dark();
    let top = theme::blend(
        theme::detail_bg(),
        theme::window_bg(),
        if dark { 0.45 } else { 0.55 },
    );
    let bottom = if dark {
        theme::blend(theme::detail_bg(), Color32::BLACK, 0.12)
    } else {
        theme::blend(theme::detail_bg(), Color32::WHITE, 0.0)
    };
    // 壁纸页顶部那一屏就是它拖住的。现在两个带圆角的贴图矩形：纵向 ramp + 点阵图块。
    paint_default_ramp(ui, rect, corners, top, bottom);
    paint_default_dots(ui, rect, corners, dark);
}

/// 默认壁纸渐变贴图的采样行数（双线性插值对线性函数是精确的，64 行足够）。
const DEFAULT_RAMP_STEPS: usize = 64;
const DOT_TILE_POINTS: f32 = 22.0;
const DOT_OFFSET_POINTS: f32 = 14.0;
/// 点的半径（pt）。
const DOT_RADIUS_POINTS: f32 = 1.4;

/// 默认壁纸的纵向 ramp（1×N 贴图，按两端颜色缓存在 ctx 里）。
fn default_ramp(ui: &Ui, top: Color32, bottom: Color32) -> egui::TextureHandle {
    let ctx = ui.ctx();
    let id = egui::Id::unique(("wallpaper_default_ramp", top.to_array(), bottom.to_array()));
    if let Some(tex) = ctx.data(|data| data.get_temp::<egui::TextureHandle>(id)) {
        return tex;
    }
    let mut rgba = Vec::with_capacity(DEFAULT_RAMP_STEPS * 4);
    for index in 0..DEFAULT_RAMP_STEPS {
        let t = index as f32 / (DEFAULT_RAMP_STEPS - 1) as f32;
        let [r, g, b, a] = theme::blend(top, bottom, t).to_srgba_unmultiplied();
        rgba.extend_from_slice(&[r, g, b, a]);
    }
    let tex = ctx.load_texture(
        "wallpaper-default-ramp",
        egui::ColorImage::from_rgba_unmultiplied([1, DEFAULT_RAMP_STEPS], &rgba),
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|data| data.insert_temp(id, tex.clone()));
    tex
}

/// 铺一层带圆角的纵向 ramp（圆角由 RectShape 负责，不用逐行内缩）。
fn paint_default_ramp(ui: &Ui, rect: Rect, corners: CornerRadius, top: Color32, bottom: Color32) {
    let tex = default_ramp(ui, top, bottom);
    let mut shape = egui::epaint::RectShape::new(
        rect,
        corners,
        Color32::WHITE,
        Stroke::NONE,
        StrokeKind::Inside,
    );
    shape.brush = Some(Arc::new(egui::epaint::Brush {
        fill_texture_id: tex.id(),
        uv: Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
    }));
    ui.painter().add(shape);
}

/// 点阵图块（按设备像素比画好：点的大小不随 DPI 变，平铺边长恒为 [DOT_TILE_POINTS] pt）。
fn dot_tile(ui: &Ui, dark: bool) -> egui::TextureHandle {
    let ctx = ui.ctx();
    let ppp = ctx.pixels_per_point().clamp(0.5, 4.0);
    let side = ((DOT_TILE_POINTS * ppp).round() as usize).max(4);
    let id = egui::Id::unique(("wallpaper_default_dots", dark, side));
    if let Some(tex) = ctx.data(|data| data.get_temp::<egui::TextureHandle>(id)) {
        return tex;
    }
    let color = if dark {
        [255u8, 255, 255, 12]
    } else {
        [0x6b, 0x77, 0x84, 18]
    };
    let center = DOT_OFFSET_POINTS * ppp;
    let radius = DOT_RADIUS_POINTS * ppp;
    let mut rgba = vec![0u8; side * side * 4];
    for y in 0..side {
        for x in 0..side {
            let dx = x as f32 + 0.5 - center;
            let dy = y as f32 + 0.5 - center;
            let coverage = (radius + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let index = (y * side + x) * 4;
            rgba[index] = color[0];
            rgba[index + 1] = color[1];
            rgba[index + 2] = color[2];
            rgba[index + 3] = (color[3] as f32 * coverage).round().clamp(0.0, 255.0) as u8;
        }
    }
    let tex = ctx.load_texture(
        "wallpaper-default-dots",
        egui::ColorImage::from_rgba_unmultiplied([side, side], &rgba),
        egui::TextureOptions::LINEAR_REPEAT,
    );
    ctx.data_mut(|data| data.insert_temp(id, tex.clone()));
    tex
}

/// 点阵层：一个平铺贴图矩形盖满整个预览底（圆角同样交给 RectShape）。
fn paint_default_dots(ui: &Ui, rect: Rect, corners: CornerRadius, dark: bool) {
    let tex = dot_tile(ui, dark);
    let uv = Rect::from_min_max(
        Pos2::ZERO,
        Pos2::new(
            rect.width() / DOT_TILE_POINTS,
            rect.height() / DOT_TILE_POINTS,
        ),
    );
    let mut shape = egui::epaint::RectShape::new(
        rect,
        corners,
        Color32::WHITE,
        Stroke::NONE,
        StrokeKind::Inside,
    );
    shape.brush = Some(Arc::new(egui::epaint::Brush {
        fill_texture_id: tex.id(),
        uv,
    }));
    ui.painter().add(shape);
}

/// 默认壁纸预览卡（PreviewCard show-header=false：h-32 壁纸 + 两气泡 + footer 当前壁纸/恢复默认）。
fn wallpaper_preview_card(
    ui: &mut Ui,
    settings: &mut Settings,
    changed: &mut bool,
    commands: &mut Vec<SettingsCommand>,
) {
    let (outer, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 128.0 + 56.0),
        Sense::hover(),
    );
    ui.painter().rect_filled(outer, 12.0, theme::card_bg());
    ui.painter().rect_stroke(
        outer,
        12.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let top = Rect::from_min_size(outer.min, Vec2::new(outer.width(), 128.0));
    let top_radius = CornerRadius {
        nw: 12,
        ne: 12,
        sw: 0,
        se: 0,
    };
    // 云端默认背景（图案 / 填充 / 图片，setDefaultBackground 后）必须画真实背景；
    let has_cloud =
        crate::store::chat_background::with_default_background(theme::is_dark(), |view| {
            view.is_some()
        });
    if settings.wallpaper == Wallpaper::Default && !has_cloud {
        // 默认壁纸不是「一块纯灰」：用主题内容底色 + 轻微纵向渐变 + 点阵铺出观感。
        paint_default_wallpaper(ui, top, top_radius);
    } else {
        backdrop::paint(ui, top, top_radius, settings);
    }
    // 在壁纸上再叠一层 bg-black/5
    ui.painter()
        .rect_filled(top, top_radius, Color32::from_black_alpha(16));

    // 两个气泡贴底：左下（白 90%）+ 右下（品牌色 90%）
    let in_g = ui.painter().layout_no_wrap(
        crate::i18n::tr_text("对话壁纸预览"),
        egui::FontId::proportional(12.0),
        theme::text_primary(),
    );
    let in_w = in_g.size().x + 24.0;
    let incoming = Rect::from_min_size(
        Pos2::new(top.left() + 16.0, top.bottom() - 16.0 - 32.0),
        Vec2::new(in_w, 32.0),
    );
    ui.painter().rect_filled(
        incoming,
        CornerRadius {
            nw: 16,
            ne: 16,
            sw: 6,
            se: 16,
        },
        if theme::is_dark() {
            Color32::from_rgba_unmultiplied(0x1f, 0x29, 0x37, 0xe6)
        } else {
            Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0xe6)
        },
    );
    ui.painter().galley(
        Pos2::new(
            incoming.left() + 12.0,
            incoming.center().y - in_g.size().y * 0.5,
        ),
        in_g,
        theme::text_primary(),
    );
    let out_g = ui.painter().layout_no_wrap(
        "看起来不错".to_owned(),
        egui::FontId::proportional(12.0),
        Color32::WHITE,
    );
    let out_w = out_g.size().x + 24.0;
    let outgoing = Rect::from_min_size(
        Pos2::new(top.right() - 16.0 - out_w, top.bottom() - 16.0 - 32.0),
        Vec2::new(out_w, 32.0),
    );
    ui.painter().rect_filled(
        outgoing,
        CornerRadius {
            nw: 16,
            ne: 16,
            sw: 16,
            se: 6,
        },
        Color32::from_rgba_unmultiplied(
            theme::brand().r(),
            theme::brand().g(),
            theme::brand().b(),
            0xe6,
        ),
    );
    ui.painter().galley(
        Pos2::new(
            outgoing.left() + 12.0,
            outgoing.center().y - out_g.size().y * 0.5,
        ),
        out_g,
        Color32::WHITE,
    );

    // footer：当前壁纸名 + 恢复默认（红字）
    let footer = Rect::from_min_max(Pos2::new(outer.left(), top.bottom()), outer.max);
    ui.painter().rect_filled(
        footer,
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: 12,
            se: 12,
        },
        theme::hover_bg(),
    );
    // 云端默认背景（Telegram 壁纸）生效时，footer 显示它的名字；名称要跨闭包带出来，
    // 只能 clone 这一小段字符串（Cache 里的视图模型要留着给绘制层用）。
    let for_dark = crate::theme::is_dark();
    let cloud_name = crate::store::chat_background::with_default_background(for_dark, |view| {
        view.map(|view| view.name.clone())
            .filter(|name| !name.trim().is_empty())
    });
    let cloud_default = crate::store::chat_background::has_default_background(for_dark);
    let label = match settings.wallpaper {
        Wallpaper::Default => {
            cloud_name.unwrap_or_else(|| crate::i18n::tr_text("跟随 Telegram 默认壁纸"))
        }
        Wallpaper::Image => crate::i18n::tr_text("自定义图片"),
        Wallpaper::Video => crate::i18n::tr_text("自定义视频"),
        w if w.is_gradient() => crate::i18n::tr_text("渐变壁纸"),
        _ => crate::i18n::tr_text("纯色壁纸"),
    };
    widgets::text(
        ui,
        Pos2::new(footer.left() + 16.0, footer.center().y - 8.0),
        &label,
        12.0,
        theme::text_muted(),
    );
    let rg = ui.painter().layout_no_wrap(
        crate::i18n::tr("Reset", "重置"),
        egui::FontId::proportional(12.0),
        theme::error(),
    );
    let btn = Rect::from_center_size(
        Pos2::new(footer.right() - 16.0 - rg.size().x * 0.5, footer.center().y),
        Vec2::new(rg.size().x + 16.0, 28.0),
    );
    let resp = ui.interact(btn, ui.scope_id().with("wallpaper_reset"), Sense::click());
    // 本地壁纸或云端默认背景任一还在，都允许「恢复默认」。
    let can_reset = settings.wallpaper != Wallpaper::Default || cloud_default;
    if resp.hovered() && can_reset {
        ui.painter().rect_filled(
            btn,
            8.0,
            Color32::from_rgba_premultiplied(
                theme::error().r(),
                theme::error().g(),
                theme::error().b(),
                20,
            ),
        );
    }
    ui.painter().galley(
        Pos2::new(
            btn.center().x - rg.size().x * 0.5,
            btn.center().y - rg.size().y * 0.5,
        ),
        rg,
        theme::error(),
    );
    if resp.clicked() && can_reset {
        settings.wallpaper = Wallpaper::Default;
        *changed = true;
        if cloud_default {
            // 云端默认背景还在：一起恢复默认（deleteDefaultBackground），
            // 否则重置后聊天区仍按那张 Telegram 壁纸画，看起来像按钮没生效。
            commands.push(SettingsCommand::Wallpaper(WallpaperCommand::ResetDefault {
                for_dark,
            }));
        }
    }
}

/// 纯色壁纸网格（grid-cols-6 gap-3，aspect-square，无文字标签）。
fn wallpaper_solid_grid(ui: &mut Ui, settings: &mut Settings, changed: &mut bool) {
    let items = [
        Wallpaper::White,
        Wallpaper::Fog,
        Wallpaper::Silver,
        Wallpaper::Sky,
        Wallpaper::Cream,
        Wallpaper::Mint,
    ];
    let gap = 12.0;
    let avail = ui.available_width();
    let cols = items.len();
    let cell = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).max(40.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(avail, cell), Sense::hover());
    for (i, w) in items.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(rect.left() + i as f32 * (cell + gap), rect.top()),
            Vec2::new(cell, cell),
        );
        let resp = ui.interact(
            r,
            ui.scope_id().with(("wallpaper_solid", i)),
            Sense::click(),
        );
        let (color, _) = w.colors();
        ui.painter().rect_filled(r, 12.0, Color32::from(color));
        let selected = settings.wallpaper == *w;
        if selected {
            // border-blue-500 + ring-2 ring-blue-200
            ui.painter().rect_stroke(
                r.expand(2.0),
                14.0,
                Stroke::new(2.0, theme::brand_soft()),
                StrokeKind::Inside,
            );
            ui.painter().rect_stroke(
                r,
                12.0,
                Stroke::new(2.0, theme::brand()),
                StrokeKind::Inside,
            );
        } else {
            ui.painter().rect_stroke(
                r,
                12.0,
                Stroke::new(1.0, theme::divider()),
                StrokeKind::Inside,
            );
        }
        if resp.clicked() && !selected {
            settings.wallpaper = *w;
            *changed = true;
        }
    }
}

// ── D. 已保存的 Telegram 壁纸（TDLib getInstalledBackgrounds）：全部背景类型 ──

/// 已保存壁纸网格：每格按 TDLib 背景的真实类型绘制。
///
/// 背景类型与绘制链路（`ui::components::chat_background::paint`）：
/// - `backgroundTypeFill`：纯色 / 线性渐变 / freeform 渐变（2-4 色）；
/// - `backgroundTypePattern`：底层填充 + 图案文档平铺（图案没下载时先画填充）；
/// - `backgroundTypeWallpaper`：图片壁纸 cover（原图没落盘时用缩略图占位 + 排下载）；
/// - `backgroundTypeChatTheme`：按主题名查 emoji 主题缓存，查不到退回底色。
///
/// 交互：单击 = 设为默认壁纸（`setDefaultBackground`）；
/// 右键 = share（复制 t.me/bg 链接）/ delete（从已安装列表移除）。
/// 数据不是 `Settings` 字段：清单来自 TDLib，UI 只读 store 的缓存，
/// 请求由 App 代发（`PageOutcome.commands` → `SettingsCommand::Wallpaper`）。
fn installed_wallpaper_grid(
    ui: &mut Ui,
    settings: &mut Settings,
    commands: &mut Vec<SettingsCommand>,
) {
    let dark = theme::is_dark();
    let for_dark = settings.appearance_extra.wallpaper_dark_mode;
    // 右键锚点先收集、出闭包再写回：闭包里只借不可变清单，避免 RefCell 双重借用。
    let mut menu_request: Option<(i64, Pos2)> = None;
    // 菜单开着时先算出它的面板：格子画在菜单之前，必须自己挡掉落在菜单上的点击。
    let viewport = ui.ctx().viewport_rect();
    let open_menu = crate::store::chat_background::with_installed(|library| library.menu)
        .map(|menu| installed_menu_rect(viewport, menu.pos, installed_menu_size()));
    let rendered = crate::store::chat_background::with_installed(|library| {
        // 第一次进页面 / 明暗主题那套壁纸被切过：让 App 取一份新清单。
        if !library.loading && (!library.loaded || library.for_dark != for_dark) {
            commands.push(SettingsCommand::Wallpaper(WallpaperCommand::Refresh {
                for_dark,
            }));
        }
        if !library.loaded {
            // 首帧先把网格骨架铺出来：getInstalledBackgrounds 的回包（以及缩略图 / 图案文档
            // 落盘）还没到之前，页面不能是「一行提示 + 一片空白」。列表到达后用同一套
            // 格子几何原地替换，不跳布局。请求在下面同一帧就发出去了，不做全量等待。
            paint_installed_skeleton(ui);
            ui.add_space(16.0);
            return false;
        }
        if let Some(error) = library.error.as_deref() {
            hint(ui, error);
        }
        if library.items.is_empty() {
            hint(ui, "还没有保存的壁纸。");
            ui.add_space(16.0);
            return false;
        }
        // grid-cols-2 sm:grid-cols-3 gap-3：设置页列宽固定 ≥ 640，按 3 列排。
        let gap = 12.0;
        let cols = 3_usize;
        let width = ui.available_width();
        let (cell_w, cell_h) = installed_grid_metrics(width);
        let rows = library.items.len().div_ceil(cols);
        for row in 0..rows {
            let (row_rect, _) = ui.allocate_exact_size(Vec2::new(width, cell_h), Sense::hover());
            // 视口裁剪：整行在可见区之外时只占位，不绘制、不 interact、不触发合成/缩略图/图案下载。
            if !ui.is_rect_visible(row_rect) {
                continue;
            }
            for col in 0..cols {
                let Some(view) = library.items.get(row * cols + col) else {
                    break;
                };
                let rect = Rect::from_min_size(
                    Pos2::new(
                        row_rect.left() + col as f32 * (cell_w + gap),
                        row_rect.top(),
                    ),
                    Vec2::new(cell_w, cell_h),
                );
                let resp = ui.interact(
                    rect,
                    ui.scope_id().with(("wallpaper_installed", view.id)),
                    Sense::click(),
                );
                paint_installed_tile(ui, rect, view, dark);
                let selected = view.is_default || view.id == library.applied_id;
                let border = if selected {
                    theme::brand()
                } else if resp.hovered() {
                    theme::brand_soft()
                } else {
                    theme::divider()
                };
                ui.painter().rect_stroke(
                    rect,
                    12.0,
                    Stroke::new(if selected { 2.0 } else { 1.0 }, border),
                    StrokeKind::Inside,
                );
                let over_menu = open_menu.is_some_and(|panel| {
                    resp.hover_pos()
                        .map(|point| panel.contains(point))
                        .unwrap_or(false)
                });
                if resp.clicked() && !over_menu {
                    commands.push(SettingsCommand::Wallpaper(WallpaperCommand::ApplyDefault {
                        background_id: view.id,
                    }));
                }
                if !over_menu {
                    if let Some(pos) =
                        crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &resp)
                    {
                        menu_request = Some((view.id, pos));
                    }
                }
            }
        }
        true
    });
    if let Some((background_id, pos)) = menu_request {
        crate::store::chat_background::with_installed_mut(|library| {
            library.menu = Some(crate::store::chat_background::InstalledMenu {
                background_id,
                pos: (pos.x, pos.y),
            });
        });
    }
    if rendered {
        ui.add_space(16.0);
    }
    installed_wallpaper_menu(ui, commands);
}

/// 已保存壁纸网格的列宽 / 行高（骨架与真实格子共用，列表到达后不跳布局）。
fn installed_grid_metrics(width: f32) -> (f32, f32) {
    let gap = 12.0;
    let cols = 3_usize;
    let cell_w = ((width - gap * (cols as f32 - 1.0)) / cols as f32).max(64.0);
    let cell_h = (cell_w * 0.75).round().max(48.0);
    (cell_w, cell_h)
}

/// 已保存壁纸清单还没到时的骨架：两行空格子（底色 + 1pt 分隔描边）。
///
/// 只画底色，不解码、不下载、不请求 TDLib；配合同帧发出的 getInstalledBackgrounds，
/// 用户点进壁纸页的第一帧就能看到「网格在这里」，不用盯着空白等回包。
fn paint_installed_skeleton(ui: &mut Ui) {
    let width = ui.available_width();
    let (cell_w, cell_h) = installed_grid_metrics(width);
    let gap = 12.0_f32;
    for _row in 0..2 {
        let (row_rect, _) = ui.allocate_exact_size(Vec2::new(width, cell_h), Sense::hover());
        for col in 0..3 {
            let rect = Rect::from_min_size(
                Pos2::new(
                    row_rect.left() + col as f32 * (cell_w + gap),
                    row_rect.top(),
                ),
                Vec2::new(cell_w, cell_h),
            );
            ui.painter().rect_filled(rect, 12.0, theme::detail_bg());
            ui.painter().rect_stroke(
                rect,
                12.0,
                Stroke::new(1.0, theme::divider()),
                StrokeKind::Inside,
            );
        }
    }
}

/// 把一张背景按真实类型画进格子（含底部压暗）。
fn paint_installed_tile(
    ui: &Ui,
    rect: Rect,
    view: &crate::store::chat_background::ChatBackgroundView,
    dark: bool,
) {
    use crate::ui::components::chat_background as paint;
    let corners = CornerRadius::same(12);
    // 格子只解缩略图：原图（2560 长边 ≈ 14 MB 显存 + 几百毫秒解码）一屏十几格
    // 就是几百 MB，这正是「壁纸页卡、首次进入内存高」的主因。缩略图走
    // files: 'thumbnail'，原图只在预览卡 / 全屏里解。
    // 合成图（填充 + 图案 + intensity + 底部渐隐）命中时，一格只要一个贴图矩形。
    if !paint::paint_preview_faded(ui, rect, corners, view, dark) {
        paint::paint_preview(ui, rect, corners, view, dark);
        // 底部往上渐隐（bg-linear-to-t from-black/25），浅色壁纸上的描边与选中环才看得清。
        paint_tile_bottom_fade(ui, rect, corners.nw as f32);
    }
}

/// 渐隐 ramp 的行数（双线性插值对线性 alpha 是精确的，64 行足够）。
const FADE_RAMP_STEPS: usize = 64;
/// 底边黑色不透明度（from-black/25 = 64/255）。
const FADE_RAMP_ALPHA: f32 = 64.0;

/// 格子底部渐隐贴图的像素：黑，alpha 从 0 递增到底边的 25%（from-black/25）。
///
/// 25% 黑、到底边反而全透明：格子上出现一条突兀的黑色横带（用户报的「奇怪的黑色
/// 条纹」），一屏二十多格 × 每格近百条矩形还把壁纸页拖到几帧每秒。
fn fade_ramp_bytes() -> Vec<u8> {
    let mut rgba = Vec::with_capacity(FADE_RAMP_STEPS * 4);
    for index in 0..FADE_RAMP_STEPS {
        let t = index as f32 / (FADE_RAMP_STEPS - 1) as f32;
        let alpha = (t * FADE_RAMP_ALPHA).round().clamp(0.0, 255.0) as u8;
        rgba.extend_from_slice(&[0, 0, 0, alpha]);
    }
    rgba
}

/// 渐隐带贴图（1×N 的黑色 ramp）：同一张图只上传一次，之后每格一条矩形铺完。
fn fade_ramp(ctx: &egui::Context) -> egui::TextureHandle {
    let id = egui::Id::unique("wallpaper_tile_bottom_fade");
    if let Some(tex) = ctx.data(|data| data.get_temp::<egui::TextureHandle>(id)) {
        return tex;
    }
    let tex = ctx.load_texture(
        "wallpaper-tile-fade",
        egui::ColorImage::from_rgba_unmultiplied([1, FADE_RAMP_STEPS], &fade_ramp_bytes()),
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|data| data.insert_temp(id, tex.clone()));
    tex
}

/// 格子底部的黑色渐隐（覆盖下 60% 高度，底边 25% 黑）：一条圆角矩形 + ramp 贴图。
///
/// 不是逐行矩形：逐行会在每两条之间留下抗锯齿缝，而且一条 1pt 高的矩形要单独
/// tessellate / 提交，一屏二十多格就是两千多个 shape。圆角只圆下面两角，
/// 渐隐带不会从格子四角溢出去。
fn paint_tile_bottom_fade(ui: &Ui, rect: Rect, radius: f32) {
    let fade = (rect.height() * 0.6).max(1.0);
    let top = (rect.bottom() - fade).max(rect.top());
    if rect.bottom() - top <= 0.0 {
        return;
    }
    let corner = radius.round().clamp(0.0, 255.0) as u8;
    let mut shape = egui::epaint::RectShape::new(
        Rect::from_min_max(Pos2::new(rect.left(), top), rect.max),
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: corner,
            se: corner,
        },
        Color32::WHITE,
        Stroke::NONE,
        StrokeKind::Inside,
    );
    shape.brush = Some(Arc::new(egui::epaint::Brush {
        fill_texture_id: fade_ramp(ui.ctx()).id(),
        uv: Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
    }));
    ui.painter().add(shape);
}

/// 已保存壁纸右键菜单宽度（与全局右键菜单 180-220 同档）。
const MENU_WIDTH: f32 = 200.0;
/// 菜单行高（与 context_menu 的 ROW_H 一致）。
const MENU_ROW_H: f32 = 34.0;
/// 菜单内边距（与 context_menu 的 PAD 一致）。
const MENU_PAD: f32 = 5.0;

/// 右键菜单的面板尺寸（两行：复制链接 / 删除壁纸）。
fn installed_menu_size() -> Vec2 {
    Vec2::new(MENU_WIDTH, MENU_PAD * 2.0 + MENU_ROW_H * 2.0)
}

/// 右键菜单面板矩形：锚点右下展开、放不下就翻转、最后夹进视口
/// （与 ui::components::context_menu 的 resolve_placement 同算法）。
fn installed_menu_rect(viewport: Rect, anchor: (f32, f32), size: Vec2) -> Rect {
    let margin = 8.0;
    let min = viewport.min + Vec2::splat(margin);
    let max = Pos2::new(
        (viewport.right() - margin - size.x).max(min.x),
        (viewport.bottom() - margin - size.y).max(min.y),
    );
    let x = if anchor.0 + size.x + margin > viewport.right() {
        anchor.0 - size.x
    } else {
        anchor.0
    };
    let y = if anchor.1 + size.y + margin > viewport.bottom() {
        anchor.1 - size.y
    } else {
        anchor.1
    };
    Rect::from_min_size(
        Pos2::new(x.clamp(min.x, max.x), y.clamp(min.y, max.y)),
        size,
    )
}

/// 已保存壁纸格子的右键菜单（复制链接 / 删除壁纸）。
///
/// 条目集合（share + delete[danger]）；
/// 样式沿用页面卡片：圆角 10、1pt 分隔色描边、行高 34、hover 用 `theme::list_hover`。
/// 跨帧状态（打开与否、锚点）放在 store 的 `InstalledBackgrounds::menu`。
fn installed_wallpaper_menu(ui: &mut Ui, commands: &mut Vec<SettingsCommand>) {
    use crate::ui::components::icons::{self, Icon};
    let Some(menu) = crate::store::chat_background::with_installed(|library| library.menu) else {
        return;
    };
    let rows = [
        (
            Icon::Copy,
            crate::i18n::tr("WallpaperCopyLink", "复制链接"),
            false,
        ),
        (
            Icon::Trash2,
            crate::i18n::tr("WallpaperDelete", "删除壁纸"),
            true,
        ),
    ];
    let size = installed_menu_size();
    let viewport = ui.ctx().viewport_rect();
    let panel = installed_menu_rect(viewport, menu.pos, size);
    let painter = ui.painter().with_clip_rect(viewport);
    painter.rect_filled(panel, 10.0, theme::card_bg());
    painter.rect_stroke(
        panel,
        10.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let mut chosen: Option<usize> = None;
    for (index, (icon, label, danger)) in rows.iter().enumerate() {
        let row = Rect::from_min_size(
            Pos2::new(
                panel.left() + MENU_PAD,
                panel.top() + MENU_PAD + index as f32 * MENU_ROW_H,
            ),
            Vec2::new(MENU_WIDTH - MENU_PAD * 2.0, MENU_ROW_H),
        );
        let resp = ui.interact(
            row,
            ui.scope_id().with(("wallpaper_menu_row", index)),
            Sense::click(),
        );
        if resp.hovered() {
            painter.rect_filled(row, 6.0, theme::list_hover());
        }
        let color = if *danger {
            theme::error()
        } else {
            theme::text_primary()
        };
        icons::paint(
            ui,
            *icon,
            Rect::from_center_size(
                Pos2::new(row.left() + 16.0, row.center().y),
                Vec2::splat(16.0),
            ),
            color,
        );
        widgets::text(
            ui,
            Pos2::new(row.left() + 34.0, row.center().y - 8.0),
            label,
            13.0,
            color,
        );
        if resp.clicked() {
            chosen = Some(index);
        }
    }
    // 点面板外面 / Esc：关掉菜单（与全局右键菜单一致）。
    let clicked_outside = ui.ctx().input(|input| {
        input.pointer.any_click()
            && input
                .pointer
                .interact_pos()
                .map(|point| !panel.contains(point))
                .unwrap_or(false)
    });
    let escaped = ui.ctx().input(|input| input.key_pressed(egui::Key::Escape));
    match chosen {
        Some(0) => commands.push(SettingsCommand::Wallpaper(WallpaperCommand::Share {
            background_id: menu.background_id,
        })),
        Some(1) => commands.push(SettingsCommand::Wallpaper(WallpaperCommand::Delete {
            background_id: menu.background_id,
        })),
        _ => {}
    }
    if chosen.is_some() || clicked_outside || escaped {
        crate::store::chat_background::with_installed_mut(|library| library.menu = None);
    }
}

/// 对话壁纸页（默认壁纸 → 添加壁纸 → 纯色壁纸 → 已保存壁纸 + 深色开关）。
pub fn wallpaper_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    let mut changed = false;
    let mut note: Option<String> = None;
    let mut commands: Vec<SettingsCommand> = Vec::new();
    let back = crate::ui::components::settings_kit::back_header(
        ui,
        &crate::i18n::tr("ChatWallpaper", "聊天壁纸"),
    );
    crate::ui::components::settings_kit::page_body(ui, "settings_page_wallpaper", |ui| {
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 24,
                right: 24,
                top: 8,
                bottom: 24,
            })
            .show(ui, |ui| {
                ui.add_space(8.0);

                // A. 默认壁纸：说明 + 预览卡 + 选项卡
                section_header(ui, "默认壁纸");
                hint(ui, "没有单独设置聊天背景时，新对话会使用这里的壁纸。");
                ui.add_space(20.0);
                wallpaper_preview_card(ui, settings, &mut changed, &mut commands);
                ui.add_space(16.0);
                // 高级设置（全屏显示 / 遮罩 / 图片模糊度）：一张 rounded-xl 卡片（p-4），
                // 行间 24pt —— 不要拆成三块裸行，是一个 p-4 space-y-6 的容器。
                let mut advanced = egui::Frame::new()
                    .fill(theme::card_bg())
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(egui::Margin::same(16));
                if !theme::is_dark() {
                    advanced = advanced.stroke(Stroke::new(1.0, theme::divider()));
                }
                advanced.show(ui, |ui| {
                    let width = ui.available_width();
                    ui.set_width(width);
                    if switch_row(
                        ui,
                        "全屏显示壁纸",
                        Some("壁纸铺满对话列表与聊天区；关闭后仅铺聊天区"),
                        &mut settings.wallpaper_fullscreen,
                    ) {
                        changed = true;
                    }
                    ui.add_space(24.0);
                    if kit::slider_row_u8(
                        ui,
                        "遮罩",
                        Some("降低壁纸对消息和界面的干扰"),
                        &mut settings.wallpaper_overlay,
                        0..=100,
                        "%",
                    ) {
                        changed = true;
                    }
                    // 「图片模糊度」只对图片壁纸有意义：视频壁纸走 video_texture（没做模糊），
                    // 纯色/渐变壁纸没有像素可糊，露出来就是个拖了没反应的死控件。
                    if settings.wallpaper == Wallpaper::Image {
                        // 遮罩说明与下一行间距 24
                        ui.add_space(24.0);
                        if kit::slider_row_u8(
                            ui,
                            "图片模糊度",
                            None,
                            &mut settings.appearance_extra.wallpaper_blur,
                            0..=24,
                            "px",
                        ) {
                            changed = true;
                        }
                    }
                });
                section_end(ui);

                // B. 添加壁纸：虚线按钮 + 已选图片
                section_header(ui, "添加壁纸");
                hint(
                    ui,
                    "从本地选择图片（png/jpg/webp/bmp）或视频（mp4/mov/mkv/webm）作为壁纸",
                );
                ui.add_space(16.0);
                if dashed_button(
                    ui,
                    &crate::i18n::tr("ChoosePhotoOrVideo", "选择图片或视频"),
                    44.0,
                ) {
                    if let Some(path) = crate::filedlg::FileDialog::new()
                        .set_title(crate::i18n::tr_text("选择壁纸"))
                        .add_filter(
                            crate::i18n::tr("AttachPhoto", "图片").as_str(),
                            &["png", "jpg", "jpeg", "webp", "bmp"],
                        )
                        .add_filter(
                            crate::i18n::tr("AttachVideo", "视频").as_str(),
                            &["mp4", "m4v", "mov", "webm", "mkv"],
                        )
                        .pick_file()
                    {
                        // 只认白名单格式：gif 不做（解码器没开），其它未知后缀直接拒绝，
                        // 免得选完是一张空白壁纸
                        let ext = path
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        let is_video = crate::ui::layout::backdrop::is_video_path(&path);
                        let is_image =
                            matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp");
                        if !is_video && !is_image {
                            note = Some(crate::i18n::tr_text(
                                "不支持的壁纸格式（png/jpg/webp/bmp/mp4/mov/mkv/webm）",
                            ));
                        } else {
                            if is_video {
                                settings.wallpaper_video = Some(path);
                                settings.wallpaper = Wallpaper::Video;
                            } else {
                                settings.wallpaper_image = Some(path);
                                settings.wallpaper = Wallpaper::Image;
                            }
                            changed = true;
                            note = Some(crate::i18n::tr_text("壁纸已更新"));
                        }
                    }
                }
                if let Some(path) = settings.wallpaper_image.clone() {
                    ui.add_space(12.0);
                    chosen_wallpaper_row(ui, settings, &path, false, &mut changed);
                }
                if let Some(path) = settings.wallpaper_video.clone() {
                    ui.add_space(12.0);
                    chosen_wallpaper_row(ui, settings, &path, true, &mut changed);
                }
                section_end(ui);

                // C. 纯色壁纸：6 色方块（无文字标签）
                section_header(ui, "纯色壁纸");
                ui.add_space(20.0);
                wallpaper_solid_grid(ui, settings, &mut changed);
                section_end(ui);

                // D. 已保存的 Telegram 壁纸（全类型背景）+ 右键菜单
                section_header(ui, "已保存壁纸（Telegram）");
                hint(ui, "点击应用为默认壁纸；右键可复制链接或删除。");
                ui.add_space(20.0);
                installed_wallpaper_grid(ui, settings, &mut commands);
                section_end(ui);

                // D2. 已保存壁纸 + 深色模式下使用深色壁纸
                crate::ui::pages::settings_appearance_extra::wallpaper_extra(
                    ui,
                    settings,
                    &mut changed,
                );
                ui.add_space(32.0);
            });
    });
    PageOutcome {
        commands,
        back,
        changed,
        note,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 底部渐隐必须**向下变黑**（`bg-linear-to-t from-black/25`）。
    ///
    /// 到底边反而全透明，格子上就出现一条突兀的黑色横带。
    #[test]
    fn bottom_fade_darkens_towards_the_bottom_edge() {
        let rgba = fade_ramp_bytes();
        assert_eq!(rgba.len(), FADE_RAMP_STEPS * 4);
        let alpha = |index: usize| rgba[index * 4 + 3];
        assert_eq!(alpha(0), 0, "渐隐起点必须全透明");
        assert_eq!(alpha(FADE_RAMP_STEPS - 1), 64, "底边是 25% 黑");
        assert!(
            (0..FADE_RAMP_STEPS - 1).all(|index| alpha(index) <= alpha(index + 1)),
            "alpha 必须单调递增（向下变黑）"
        );
        assert!(
            (0..FADE_RAMP_STEPS).all(|index| rgba[index * 4] == 0
                && rgba[index * 4 + 1] == 0
                && rgba[index * 4 + 2] == 0),
            "渐隐是纯黑，不能带颜色"
        );
    }
}
