//! 主题页：明暗模式、强调色、背景色与主题预览。

use crate::settings::{PageBackground, Settings, ThemeMode, ACCENT_PRESETS};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use super::{hint, option_card, preview_card, section_header, PageOutcome};

/// 明暗模式卡里的圆形图标。
fn mode_icon(ui: &Ui, rect: Rect, mode: ThemeMode) {
    let (icon, bg, fg) = match mode {
        ThemeMode::Light => (
            Icon::Sun,
            Color32::from_rgb(0xfe, 0xf3, 0xc7),
            Color32::from_rgb(0xd9, 0x77, 0x06),
        ),
        ThemeMode::Dark => (
            Icon::Moon,
            Color32::from_rgb(0xe0, 0xe7, 0xff),
            Color32::from_rgb(0x4f, 0x46, 0xe5),
        ),
        ThemeMode::System => (
            Icon::Monitor,
            Color32::from_rgb(0xf1, 0xf5, 0xf9),
            Color32::from_rgb(0x47, 0x55, 0x69),
        ),
    };
    let center = Pos2::new(rect.center().x, rect.top() + 36.0);
    ui.painter().circle_filled(center, 20.0, bg);
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(center, Vec2::splat(20.0)),
        fg,
    );
}

// ── 主题二级页──────────────────────

/// 主题色 10 阶（近似 的 --app-brand-1..10：浅色向白、深色向黑渐变）。
fn brand_scale(base: Color32, dark: bool) -> [Color32; 10] {
    let mut out = [base; 10];
    for (i, slot) in out.iter_mut().enumerate() {
        let t = i as f32 / 9.0;
        *slot = if dark {
            theme::blend(base, Color32::BLACK, 0.08 + t * 0.62)
        } else {
            theme::blend(base, Color32::WHITE, (0.82 - t * 0.78).max(0.02))
        };
    }
    out
}

/// 带「浅色 / 深色」标签的区块标题（主题色 / 背景色标题后的 pill）。
fn section_header_badge(ui: &mut Ui, label: &str, dark: bool) {
    ui.add_space(4.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
    let g = ui.painter().layout_no_wrap(
        label.to_uppercase(),
        theme::bold_font(14.0),
        theme::text_muted(),
    );
    let label_w = g.size().x;
    ui.painter().galley(
        Pos2::new(rect.left(), rect.center().y - g.size().y * 0.5),
        g,
        theme::text_muted(),
    );
    // 明暗徽标（浅色 amber-500/15 text-amber-600；深色 indigo-500/15 text-indigo-400）
    let (pill_bg, pill_fg) = if dark {
        (
            Color32::from_rgba_premultiplied(0x63, 0x66, 0xf1, 38),
            Color32::from_rgb(0x81, 0x8c, 0xf8),
        )
    } else {
        (
            Color32::from_rgba_premultiplied(0xf5, 0x9e, 0x0b, 38),
            Color32::from_rgb(0xd9, 0x77, 0x06),
        )
    };
    let badge_text = if dark {
        crate::i18n::tr("ThemeDark", "ThemeDark")
    } else {
        crate::i18n::tr_owned("own.common.light")
    };
    let bg = ui.painter().layout_no_wrap(
        badge_text.to_owned(),
        egui::FontId::proportional(12.0),
        pill_fg,
    );
    let pill = Rect::from_min_size(
        Pos2::new(rect.left() + label_w + 10.0, rect.center().y - 10.0),
        Vec2::new(bg.size().x + 16.0, 20.0),
    );
    ui.painter().rect_filled(pill, 10.0, pill_bg);
    ui.painter().galley(
        Pos2::new(
            pill.center().x - bg.size().x * 0.5,
            pill.center().y - bg.size().y * 0.5,
        ),
        bg,
        pill_fg,
    );
    let line = Rect::from_min_max(
        Pos2::new(pill.right() + 10.0, rect.center().y),
        Pos2::new(rect.right(), rect.center().y + 1.0),
    );
    ui.painter().rect_filled(line, 0.0, theme::divider());
    ui.add_space(4.0);
}

/// 40px 圆形色块预设（选中：深色外圈 + 白色对勾）。
fn color_circle(ui: &mut Ui, center: Pos2, color: Color32, selected: bool) {
    let p = ui.painter();
    p.circle_filled(center, 20.0, color);
    if selected {
        p.circle_stroke(center, 21.5, Stroke::new(2.0, theme::text_primary()));
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(center, Vec2::splat(18.0)),
            Color32::WHITE,
        );
    }
}

/// 虚线圆（自定义取色入口）。
fn dashed_circle(ui: &Ui, center: Pos2, radius: f32, color: Color32) {
    let p = ui.painter();
    let n = 24;
    for i in 0..n {
        if i % 2 == 1 {
            continue;
        }
        let a0 = std::f32::consts::TAU * i as f32 / n as f32;
        let a1 = std::f32::consts::TAU * (i as f32 + 0.55) / n as f32;
        p.line_segment(
            [
                Pos2::new(center.x + radius * a0.cos(), center.y + radius * a0.sin()),
                Pos2::new(center.x + radius * a1.cos(), center.y + radius * a1.sin()),
            ],
            Stroke::new(1.4, color),
        );
    }
}

/// 当前生效的页面底色（背景色预设预览用）。
fn active_bg_color(settings: &Settings) -> Color32 {
    let (light, dark) = settings.page_bg.colors();
    let c = if theme::is_dark() { dark } else { light };
    c.map(Color32::from).unwrap_or_else(theme::window_bg)
}

fn hex_of(color: Color32) -> String {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub fn theme_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    let mut changed = false;
    let mut reset_clicked = false;
    let back = crate::ui::components::settings_kit::page_header(
        ui,
        &crate::i18n::tr("Theme", "Theme"),
        |right| {
            let (btn, resp) = right.allocate_exact_size(Vec2::new(68.0, 28.0), Sense::click());
            right.painter().rect_stroke(
                btn,
                8.0,
                Stroke::new(1.0, theme::brand()),
                StrokeKind::Inside,
            );
            let g = right.painter().layout_no_wrap(
                crate::i18n::tr("Reset", "Reset"),
                egui::FontId::proportional(12.0),
                theme::brand(),
            );
            right.painter().galley(
                Pos2::new(
                    btn.center().x - g.size().x * 0.5,
                    btn.center().y - g.size().y * 0.5,
                ),
                g,
                theme::brand(),
            );
            if resp.clicked() {
                reset_clicked = true;
            }
        },
    );
    if reset_clicked {
        settings.theme = ThemeMode::System;
        settings.accent = theme::DEFAULT_ACCENT_RGB;
        settings.page_bg = PageBackground::Default;
        settings.appearance_extra.success_color = None;
        settings.appearance_extra.warning_color = None;
        settings.appearance_extra.error_color = None;
        changed = true;
    }
    crate::ui::components::settings_kit::page_body(ui, "settings_page_theme", |ui| {
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 24,
                right: 24,
                top: 8,
                bottom: 24,
            })
            .show(ui, |ui| {
                ui.add_space(8.0);

                // A. 明暗模式：三张预览卡
                section_header(ui, "明暗模式");
                ui.add_space(8.0);
                let gap = 12.0;
                let avail = ui.available_width();
                let w = ((avail - gap * 2.0) / 3.0).max(80.0);
                let start = ui.cursor().min;
                for (i, mode) in [ThemeMode::Light, ThemeMode::Dark, ThemeMode::System]
                    .iter()
                    .enumerate()
                {
                    let rect = Rect::from_min_size(
                        Pos2::new(start.x + i as f32 * (w + gap), start.y),
                        Vec2::new(w, 100.0),
                    );
                    let selected = settings.theme == *mode;
                    let r = option_card(ui, rect, ui.scope_id().with(("theme_mode", i)), selected);
                    mode_icon(ui, rect, *mode);
                    let label = crate::i18n::tr_owned(mode.label());
                    let g = ui.painter().layout_no_wrap(
                        label.to_owned(),
                        egui::FontId::proportional(14.0),
                        theme::text_primary(),
                    );
                    ui.painter().galley(
                        Pos2::new(rect.center().x - g.size().x * 0.5, rect.top() + 64.0),
                        g,
                        theme::text_primary(),
                    );
                    if r.clicked() && !selected {
                        settings.theme = *mode;
                        changed = true;
                    }
                }
                ui.allocate_exact_size(Vec2::new(avail, 100.0), Sense::hover());
                ui.add_space(8.0);
                hint(
                    ui,
                    "own.common.light_dark_apply_immediately_system_follows_the_os_appearance",
                );
                ui.add_space(32.0);

                // B. 主题色与语义色预览
                let preview_bg = if theme::is_dark() {
                    Color32::from_rgb(0x1f, 0x29, 0x37)
                } else {
                    Color32::from_rgb(0xf9, 0xfa, 0xfb)
                };
                let accent: Color32 = settings.accent.into();
                let dark = theme::is_dark();
                let success = settings.appearance_extra.success_color();
                let warning = settings.appearance_extra.warning_color();
                let error = settings.appearance_extra.error_color();
                preview_card(
                    ui,
                    "own.common.brand_semantic_color_preview",
                    preview_bg,
                    |ui| {
                        theme_accent_preview(
                            ui,
                            accent,
                            dark,
                            success.into(),
                            warning.into(),
                            error.into(),
                        );
                    },
                );
                ui.add_space(32.0);

                // C. 主题色：12 预设圆 + 自定义虚线圆 + 当前主题色卡
                section_header_badge(ui, "own.common.brand_color", theme::is_dark());
                ui.add_space(12.0);
                let preset_avail = ui.available_width();
                let gap = 10.0;
                let d = 40.0;
                let per_row = (((preset_avail + gap) / (d + gap)).floor() as usize).max(1);
                let rows = (ACCENT_PRESETS.len() + 1 + per_row - 1) / per_row;
                let start = ui.cursor().min;
                let mut custom_open = ui.data(|data| {
                    data.get_temp::<bool>(ui.make_persistent_id("theme_custom_open"))
                        .unwrap_or(false)
                });
                for (i, color) in ACCENT_PRESETS.iter().enumerate() {
                    let col = i % per_row;
                    let row = i / per_row;
                    let center = Pos2::new(
                        start.x + 20.0 + col as f32 * (d + gap),
                        start.y + 20.0 + row as f32 * (d + gap + 10.0),
                    );
                    let hit = Rect::from_center_size(center, Vec2::splat(d + 8.0));
                    let resp = ui.interact(
                        hit,
                        ui.scope_id().with(("accent_swatch", i)),
                        Sense::click(),
                    );
                    let selected = settings.accent == *color;
                    color_circle(ui, center, (*color).into(), selected);
                    if resp.clicked() && !selected {
                        settings.accent = *color;
                        changed = true;
                    }
                }
                // 自定义取色（虚线圆，点开行内 RGB 面板）
                let ci = ACCENT_PRESETS.len();
                let center = Pos2::new(
                    start.x + 20.0 + (ci % per_row) as f32 * (d + gap),
                    start.y + 20.0 + (ci / per_row) as f32 * (d + gap + 10.0),
                );
                let hit = Rect::from_center_size(center, Vec2::splat(d + 8.0));
                let resp = ui.interact(
                    hit,
                    ui.scope_id().with("accent_swatch_custom"),
                    Sense::click(),
                );
                if ACCENT_PRESETS.contains(&settings.accent) {
                    dashed_circle(ui, center, 19.5, theme::text_faint());
                    icons::paint(
                        ui,
                        Icon::Palette,
                        Rect::from_center_size(center, Vec2::splat(16.0)),
                        theme::text_muted(),
                    );
                } else {
                    color_circle(ui, center, settings.accent.into(), true);
                }
                if resp.clicked() {
                    custom_open = !custom_open;
                    ui.data_mut(|data| {
                        data.insert_temp(ui.make_persistent_id("theme_custom_open"), custom_open)
                    });
                }
                ui.allocate_exact_size(
                    Vec2::new(preset_avail, rows as f32 * (d + gap + 10.0)),
                    Sense::hover(),
                );
                ui.add_space(16.0);

                // 当前主题色卡
                let (card_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
                ui.painter().rect_filled(card_rect, 12.0, theme::card_bg());
                ui.painter().rect_stroke(
                    card_rect,
                    12.0,
                    Stroke::new(1.0, theme::divider()),
                    StrokeKind::Inside,
                );
                let swatch = Rect::from_center_size(
                    Pos2::new(card_rect.left() + 16.0 + 16.0, card_rect.center().y),
                    Vec2::splat(32.0),
                );
                ui.painter()
                    .circle_filled(swatch.center(), 16.0, Color32::from(settings.accent));
                ui.painter().circle_stroke(
                    swatch.center(),
                    16.0,
                    Stroke::new(1.0, theme::divider()),
                );
                widgets::text(
                    ui,
                    Pos2::new(swatch.right() + 12.0, card_rect.top() + 12.0),
                    "当前主题色",
                    14.0,
                    theme::text_primary(),
                );
                widgets::text(
                    ui,
                    Pos2::new(swatch.right() + 12.0, card_rect.top() + 34.0),
                    &settings.accent.to_hex(),
                    12.0,
                    theme::text_faint(),
                );
                // 右侧：浅色 / 深色小圆点
                let label_light = crate::i18n::tr_owned("own.common.light");
                let label_dark = crate::i18n::tr("ThemeDark", "ThemeDark");
                let gl = ui.painter().layout_no_wrap(
                    label_dark.to_owned(),
                    egui::FontId::proportional(12.0),
                    theme::text_muted(),
                );
                let mut rx = card_rect.right() - 16.0 - gl.size().x;
                ui.painter().galley(
                    Pos2::new(rx, card_rect.center().y - gl.size().y * 0.5),
                    gl,
                    theme::text_muted(),
                );
                rx -= 18.0;
                ui.painter().circle_filled(
                    Pos2::new(rx, card_rect.center().y),
                    6.0,
                    theme::blend(settings.accent.into(), Color32::WHITE, 0.0),
                );
                let gl = ui.painter().layout_no_wrap(
                    label_light.to_owned(),
                    egui::FontId::proportional(12.0),
                    theme::text_muted(),
                );
                rx -= 8.0 + gl.size().x;
                ui.painter().galley(
                    Pos2::new(rx, card_rect.center().y - gl.size().y * 0.5),
                    gl,
                    theme::text_muted(),
                );
                rx -= 18.0;
                ui.painter().circle_filled(
                    Pos2::new(rx, card_rect.center().y),
                    6.0,
                    Color32::from(settings.accent),
                );
                ui.add_space(8.0);
                hint(
                    ui,
                    "own.common.brand_color_drives_ui_accents_and_the_control_palette_buttons_se",
                );
                hint(
                    ui,
                    "own.common.light_and_dark_each_have_their_own_brand_color_configure_them_af",
                );

                if custom_open {
                    ui.add_space(8.0);
                    let mut channels = {
                        let c = settings.accent;
                        [c.r, c.g, c.b]
                    };
                    let mut dirty = false;
                    egui::Frame::new()
                        .inner_margin(egui::Margin::same(16))
                        .show(ui, |ui| {
                            // 与设置页其它滑条共用 slider_control：胶囊轨道 + 玻璃滑块 + 气泡；
                            // 右侧保留 DragValue 数值框与 R/G/B 通道字母（旧交互不变）。
                            dirty |= crate::ui::components::settings_kit::slider_row_channel_u8(
                                ui,
                                &mut channels[0],
                                0..=255,
                                "R",
                            );
                            dirty |= crate::ui::components::settings_kit::slider_row_channel_u8(
                                ui,
                                &mut channels[1],
                                0..=255,
                                "G",
                            );
                            dirty |= crate::ui::components::settings_kit::slider_row_channel_u8(
                                ui,
                                &mut channels[2],
                                0..=255,
                                "B",
                            );
                            ui.add_space(4.0);
                            if ui.button(crate::i18n::tr("Reset", "Reset")).clicked() {
                                let c = theme::DEFAULT_ACCENT_RGB;
                                channels = [c.r, c.g, c.b];
                                dirty = true;
                            }
                        });
                    if dirty {
                        settings.accent =
                            crate::paint::Rgb::from_rgb(channels[0], channels[1], channels[2]);
                        changed = true;
                    }
                }
                ui.add_space(32.0);

                // D. 背景色：预设圆 + 当前背景色预览卡
                section_header_badge(ui, "own.common.background", theme::is_dark());
                ui.add_space(12.0);
                let dark = theme::is_dark();
                let bg_avail = ui.available_width();
                let gap = 10.0;
                let start = ui.cursor().min;
                let mut col = 0usize;
                for preset in PageBackground::all() {
                    if *preset == PageBackground::Fog {
                        continue; // 没有独立「雾灰」预设（默认即 #f5f5f5）
                    }
                    if dark && *preset == PageBackground::Slate {
                        continue; // 深色下与默认同色，隐藏重复项
                    }
                    let center = Pos2::new(start.x + 20.0 + col as f32 * (d + gap), start.y + 20.0);
                    let hit = Rect::from_center_size(center, Vec2::splat(d + 8.0));
                    let resp =
                        ui.interact(hit, ui.scope_id().with(("bg_swatch", col)), Sense::click());
                    let (light, dark_c) = preset.colors();
                    let color = if dark {
                        dark_c.map(Color32::from).unwrap_or_else(theme::window_bg)
                    } else {
                        light.map(Color32::from).unwrap_or_else(theme::window_bg)
                    };
                    let selected = settings.page_bg == *preset;
                    ui.painter().circle_filled(center, 20.0, color);
                    if selected {
                        ui.painter().circle_stroke(
                            center,
                            21.5,
                            Stroke::new(2.0, theme::text_primary()),
                        );
                        icons::paint(
                            ui,
                            Icon::Check,
                            Rect::from_center_size(center, Vec2::splat(18.0)),
                            if dark {
                                Color32::WHITE
                            } else {
                                theme::DEFAULT_ACCENT
                            },
                        );
                    } else {
                        // 近白色预设（#f5f5f5 等）落在白卡上几乎看不见，比普通分隔线再深一档。
                        let [r, g, b, _] = color.to_srgba_unmultiplied();
                        let luma = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
                        let ring = if luma > 232.0 {
                            theme::blend(theme::divider(), theme::text_faint(), 0.7)
                        } else {
                            theme::divider()
                        };
                        ui.painter()
                            .circle_stroke(center, 20.0, Stroke::new(1.0, ring));
                    }
                    if resp.clicked() && !selected {
                        settings.page_bg = *preset;
                        changed = true;
                    }
                    col += 1;
                }
                ui.allocate_exact_size(Vec2::new(bg_avail, d + 20.0), Sense::hover());
                ui.add_space(16.0);

                // 背景色预览卡（rounded-xl border；上：当前底色 + 迷你容器，下：当前色行）
                let body = active_bg_color(settings);
                let (outer, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 160.0), Sense::hover());
                ui.painter().rect_filled(outer, 12.0, theme::card_bg());
                ui.painter().rect_stroke(
                    outer,
                    12.0,
                    Stroke::new(1.0, theme::divider()),
                    StrokeKind::Inside,
                );
                let top = Rect::from_min_size(outer.min, Vec2::new(outer.width(), 104.0));
                ui.painter().rect_filled(
                    top,
                    CornerRadius {
                        nw: 12,
                        ne: 12,
                        sw: 0,
                        se: 0,
                    },
                    body,
                );
                let mini = Rect::from_min_size(
                    Pos2::new(top.left() + 16.0, top.top() + 16.0),
                    Vec2::new(top.width() - 32.0, top.height() - 32.0),
                );
                ui.painter()
                    .rect_filled(mini, 10.0, theme::glass_surface_active());
                ui.painter().rect_stroke(
                    mini,
                    10.0,
                    Stroke::new(1.0, theme::divider()),
                    StrokeKind::Inside,
                );
                let dot = Pos2::new(mini.left() + 14.0, mini.top() + 18.0);
                ui.painter()
                    .circle_filled(dot, 4.0, Color32::from(settings.accent));
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        Pos2::new(dot.x + 10.0, dot.y - 4.0),
                        Vec2::new((mini.width() - 60.0).max(20.0), 8.0),
                    ),
                    4.0,
                    theme::divider(),
                );
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        Pos2::new(mini.left() + 14.0, mini.top() + 34.0),
                        Vec2::new((mini.width() - 40.0) * 0.66, 8.0),
                    ),
                    4.0,
                    theme::divider(),
                );
                // footer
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
                let sw2 = Rect::from_center_size(
                    Pos2::new(footer.left() + 16.0 + 16.0, footer.center().y),
                    Vec2::splat(32.0),
                );
                ui.painter().circle_filled(sw2.center(), 16.0, body);
                ui.painter()
                    .circle_stroke(sw2.center(), 16.0, Stroke::new(1.0, theme::divider()));
                widgets::text(
                    ui,
                    Pos2::new(sw2.right() + 12.0, footer.top() + 12.0),
                    "当前背景色",
                    14.0,
                    theme::text_primary(),
                );
                let is_default = settings.page_bg == PageBackground::Default;
                let hex = hex_of(body);
                let caption = if is_default {
                    format!("{hex} (默认)")
                } else {
                    hex
                };
                widgets::text(
                    ui,
                    Pos2::new(sw2.right() + 12.0, footer.top() + 34.0),
                    &caption,
                    12.0,
                    theme::text_faint(),
                );
                if !is_default {
                    let g = ui.painter().layout_no_wrap(
                        crate::i18n::tr("Reset", "Reset"),
                        egui::FontId::proportional(12.0),
                        theme::brand(),
                    );
                    let link = Rect::from_min_size(
                        Pos2::new(footer.right() - 16.0 - g.size().x, footer.center().y - 8.0),
                        Vec2::new(g.size().x, 16.0),
                    );
                    let lresp = ui.interact(link, ui.scope_id().with("bg_restore"), Sense::click());
                    ui.painter()
                        .galley(Pos2::new(link.left(), link.top()), g, theme::brand());
                    if lresp.clicked() {
                        settings.page_bg = PageBackground::Default;
                        changed = true;
                    }
                }
                ui.add_space(8.0);
                hint(
                    ui,
                    "own.common.sets_the_app_background_light_and_dark_each_have_their_own_color",
                );
                ui.add_space(32.0);

                // E. 语义色（区块标题 + 卡片 + 说明）
                crate::ui::pages::settings_appearance_extra::theme_extra(
                    ui,
                    settings,
                    &mut changed,
                );
                ui.add_space(32.0);
            });
    });
    PageOutcome {
        back,
        changed,
        ..Default::default()
    }
}

/// 主题色 / 语义色预览卡内容。
fn theme_accent_preview(
    ui: &mut Ui,
    accent: Color32,
    dark: bool,
    success: Color32,
    warning: Color32,
    error: Color32,
) {
    let width = ui.available_width();
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, 40.0), Sense::hover());
    let y = row.center().y;
    let mut x = row.left();
    // 主要按钮（实心品牌色胶囊）
    {
        let g = ui.painter().layout_no_wrap(
            crate::i18n::tr_owned("own.common.primary_button"),
            egui::FontId::proportional(14.0),
            theme::contrast_text(accent),
        );
        let w = g.size().x + 32.0;
        let b = Rect::from_center_size(Pos2::new(x + w * 0.5, y), Vec2::new(w, 36.0));
        ui.painter().rect_filled(b, 18.0, accent);
        let ink = theme::contrast_text(accent);
        ui.painter().galley(
            Pos2::new(
                b.center().x - g.size().x * 0.5,
                b.center().y - g.size().y * 0.5,
            ),
            g,
            ink,
        );
        x += w + 12.0;
    }
    // 次要按钮（品牌色描边）
    {
        let g = ui.painter().layout_no_wrap(
            crate::i18n::tr_owned("own.common.secondary_button"),
            egui::FontId::proportional(14.0),
            accent,
        );
        let w = g.size().x + 32.0;
        let b = Rect::from_center_size(Pos2::new(x + w * 0.5, y), Vec2::new(w, 36.0));
        ui.painter()
            .rect_stroke(b, 18.0, Stroke::new(1.0, accent), StrokeKind::Inside);
        ui.painter().galley(
            Pos2::new(
                b.center().x - g.size().x * 0.5,
                b.center().y - g.size().y * 0.5,
            ),
            g,
            accent,
        );
        x += w + 12.0;
    }
    // 链接文字（对勾图标 + 品牌色文本）
    {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(Pos2::new(x + 8.0, y), Vec2::splat(16.0)),
            accent,
        );
        let g = ui.painter().layout_no_wrap(
            crate::i18n::tr_owned("own.common.link_text"),
            egui::FontId::proportional(14.0),
            accent,
        );
        let gw = g.size().x;
        ui.painter()
            .galley(Pos2::new(x + 20.0, y - g.size().y * 0.5), g, accent);
        x += 20.0 + gw + 16.0;
    }
    // 开关
    let toggle = Rect::from_center_size(Pos2::new(x + 18.0, y), Vec2::new(36.0, 20.0));
    ui.painter().rect_filled(toggle, 10.0, accent);
    ui.painter().circle_filled(
        Pos2::new(toggle.right() - 10.0, toggle.center().y),
        8.0,
        Color32::WHITE,
    );

    ui.add_space(16.0);
    // 主题色阶
    hint(ui, "own.common.brand_color");
    let (scale_rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
    let steps = brand_scale(accent, dark);
    let bar_gap = 2.0;
    let bar_w = (scale_rect.width() - bar_gap * 9.0) / 10.0;
    for (i, color) in steps.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(
                scale_rect.left() + i as f32 * (bar_w + bar_gap),
                scale_rect.top(),
            ),
            Vec2::new(bar_w, 32.0),
        );
        ui.painter().rect_filled(r, 6.0, *color);
    }

    ui.add_space(16.0);
    // 语义色三行（label + 10 阶色条 + Aa 胶囊 + 圆环）
    hint(ui, "own.common.semantic_colors");
    for (label, color) in [
        (crate::i18n::tr_owned("own.common.success"), success),
        (crate::i18n::tr_owned("own.common.warning"), warning),
        (crate::i18n::tr_owned("own.common.danger"), error),
    ] {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
        widgets::text(
            ui,
            Pos2::new(r.left(), r.center().y - 8.0),
            &label,
            12.0,
            theme::text_muted(),
        );
        let scale_left = r.left() + 80.0;
        let aa_w = 40.0;
        let ring_w = 32.0;
        let scale_w = (r.right() - scale_left - aa_w - ring_w - 24.0).max(60.0);
        let steps = brand_scale(color, dark);
        let bar_w = (scale_w - bar_gap * 9.0) / 10.0;
        for (i, c) in steps.iter().enumerate() {
            let b = Rect::from_min_size(
                Pos2::new(scale_left + i as f32 * (bar_w + bar_gap), r.top() + 2.0),
                Vec2::new(bar_w, 24.0),
            );
            ui.painter().rect_filled(b, 4.0, *c);
        }
        // Aa 胶囊
        let aa = Rect::from_center_size(
            Pos2::new(scale_left + scale_w + 14.0, r.center().y),
            Vec2::new(28.0, 18.0),
        );
        ui.painter().rect_filled(aa, 9.0, steps[5]);
        let g = ui.painter().layout_no_wrap(
            "Aa".to_owned(),
            egui::FontId::proportional(10.0),
            theme::contrast_text(steps[5]),
        );
        ui.painter().galley(
            Pos2::new(
                aa.center().x - g.size().x * 0.5,
                aa.center().y - g.size().y * 0.5,
            ),
            g,
            theme::contrast_text(steps[5]),
        );
        // 圆环
        let ring_center = Pos2::new(aa.right() + 18.0, r.center().y);
        let soft = Color32::from_rgba_premultiplied(
            steps[5].r(),
            steps[5].g(),
            steps[5].b(),
            if dark { 56 } else { 40 },
        );
        ui.painter().circle_filled(ring_center, 8.0, soft);
        ui.painter()
            .circle_stroke(ring_center, 8.0, Stroke::new(2.0, steps[5]));
    }
}

// ── 对话壁纸二级页──────────────
