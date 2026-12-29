//! 对话壁纸页（外观 → 对话壁纸）。
//!
//! 页面结构对齐 web `WallpaperSettings.vue`：明暗两套独立编辑；默认壁纸预览与
//! 全屏 / 遮罩 / 模糊、添加本地图片、纯色、已保存壁纸依次排列。云端清单来自
//! TDLib，本页只读 store 缓存并发出 `WallpaperCommand`。

use crate::settings::{Settings, Wallpaper};
use crate::theme;
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use crate::ui::layout::backdrop;
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use super::{
    hint, section_end, section_header, switch_row, PageOutcome, SettingsCommand, WallpaperCommand,
};

/// 编辑哪一套主题的壁纸。默认跟当前明暗一致；可在页头明确切换。
fn edited_theme(ui: &Ui) -> bool {
    let id = egui::Id::unique("settings_wallpaper_edit_dark");
    ui.ctx()
        .data(|data| data.get_temp::<bool>(id))
        .unwrap_or_else(theme::is_dark)
}

fn set_edited_theme(ui: &Ui, for_dark: bool) {
    ui.ctx().data_mut(|data| {
        data.insert_temp(egui::Id::unique("settings_wallpaper_edit_dark"), for_dark)
    });
}

fn solid_colors() -> [(Wallpaper, Color32); 6] {
    [
        (Wallpaper::White, Color32::from_rgb(0xff, 0xff, 0xff)),
        (Wallpaper::Fog, Color32::from_rgb(0xf5, 0xf5, 0xf5)),
        (Wallpaper::Silver, Color32::from_rgb(0xf0, 0xf0, 0xf0)),
        (Wallpaper::Sky, Color32::from_rgb(0xe6, 0xf0, 0xff)),
        (Wallpaper::Cream, Color32::from_rgb(0xff, 0xf5, 0xcd)),
        (Wallpaper::Mint, Color32::from_rgb(0xed, 0xff, 0x81)),
    ]
}

/// 本地图片 / 视频的实际预览：和聊天区共用 `backdrop::paint`（覆盖当前明暗）。
fn paint_current_preview(ui: &Ui, rect: Rect, settings: &Settings, for_dark: bool) {
    let corners = CornerRadius {
        nw: 12,
        ne: 12,
        sw: 0,
        se: 0,
    };
    let kind = settings.wallpaper_kind(for_dark);
    match kind {
        Wallpaper::Image => {
            if let Some(path) = settings.wallpaper_image_for(for_dark) {
                paint_local_image_preview(ui, rect, corners, path, settings);
            } else {
                ui.painter().rect_filled(rect, corners, theme::detail_bg());
            }
        }
        Wallpaper::Video => {
            if let Some(path) = settings.wallpaper_video_for(for_dark) {
                backdrop::paint_image_path(ui, rect, corners, path);
            } else {
                ui.painter().rect_filled(rect, corners, theme::detail_bg());
            }
        }
        Wallpaper::Default => {
            crate::store::chat_background::with_default_background(for_dark, |cloud| {
                let view = cloud
                    .unwrap_or_else(|| crate::store::chat_background::bundled_default(for_dark));
                crate::ui::components::chat_background::paint(
                    ui, rect, corners, view, for_dark, None,
                );
            });
        }
        other => {
            let (top, bottom) = other.colors();
            let top = Color32::from(top);
            let bottom = Color32::from(bottom);
            if top == bottom {
                ui.painter().rect_filled(rect, corners, top);
            } else {
                let p = ui.painter();
                let mut mesh = egui::Mesh::default();
                mesh.colored_vertex(Pos2::new(rect.left(), rect.top()), top);
                mesh.colored_vertex(Pos2::new(rect.right(), rect.top()), top);
                mesh.colored_vertex(Pos2::new(rect.right(), rect.bottom()), bottom);
                mesh.colored_vertex(Pos2::new(rect.left(), rect.bottom()), bottom);
                mesh.add_triangle(0, 1, 2);
                mesh.add_triangle(0, 2, 3);
                p.add(egui::Shape::mesh(mesh));
            }
        }
    }
    let opacity = if settings.wallpaper_fullscreen {
        settings.wallpaper_overlay.min(100)
    } else {
        0
    };
    if opacity > 0 {
        let color = if theme::is_dark() {
            Color32::from_rgb(0x0b, 0x12, 0x20)
        } else {
            Color32::WHITE
        };
        ui.painter().rect_filled(
            rect,
            corners,
            backdrop::with_alpha(color, ((opacity as f32 / 100.0) * 255.0).round() as u8),
        );
    }
    ui.painter()
        .rect_filled(rect, corners, Color32::from_black_alpha(16));
}

fn paint_local_image_preview(
    ui: &Ui,
    rect: Rect,
    corners: CornerRadius,
    path: &std::path::Path,
    settings: &Settings,
) {
    let blur = if settings.wallpaper_fullscreen {
        settings.appearance_extra.wallpaper_blur
    } else {
        0
    };
    if blur == 0 {
        backdrop::paint_image_path(ui, rect, corners, path);
        return;
    }
    let Some(image) = std::fs::read(path)
        .ok()
        .and_then(|bytes| image::load_from_memory(&bytes).ok())
    else {
        backdrop::paint_image_path(ui, rect, corners, path);
        return;
    };
    let image = image::DynamicImage::ImageRgba8(image.to_rgba8()).resize_to_fill(
        rect.width().max(1.0) as u32,
        rect.height().max(1.0) as u32,
        image::imageops::FilterType::Triangle,
    );
    let rgba = image.to_rgba8();
    let blurred = image::imageops::fast_blur(&rgba, blur as f32);
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [blurred.width() as usize, blurred.height() as usize],
        blurred.as_raw(),
    );
    let tex = ui.ctx().load_texture(
        "wallpaper-settings-preview-blur",
        image,
        egui::TextureOptions::LINEAR,
    );
    let mut shape = egui::epaint::RectShape::new(
        rect,
        corners,
        Color32::WHITE,
        Stroke::NONE,
        StrokeKind::Inside,
    );
    shape.brush = Some(std::sync::Arc::new(egui::epaint::Brush {
        fill_texture_id: tex.id(),
        uv: Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
    }));
    ui.painter().add(shape);
}

/// 顶部预览卡：128pt 壁纸 + 两气泡 + 56pt footer（名称 / 恢复默认）。
fn wallpaper_preview_card(
    ui: &mut Ui,
    settings: &mut Settings,
    for_dark: bool,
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
    paint_current_preview(ui, top, settings, for_dark);

    let incoming_text = crate::i18n::tr_owned("own.settings.chat_wallpaper_preview");
    let incoming_g = ui.painter().layout_no_wrap(
        incoming_text,
        egui::FontId::proportional(12.0),
        theme::text_primary(),
    );
    let incoming = Rect::from_min_size(
        Pos2::new(top.left() + 16.0, top.bottom() - 16.0 - 32.0),
        Vec2::new(incoming_g.size().x + 24.0, 32.0),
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
            incoming.center().y - incoming_g.size().y * 0.5,
        ),
        incoming_g,
        theme::text_primary(),
    );

    let outgoing_text = crate::i18n::tr("BackgroundColorSinglePreviewLine2", "Looks good");
    let outgoing_g = ui.painter().layout_no_wrap(
        outgoing_text,
        egui::FontId::proportional(12.0),
        Color32::WHITE,
    );
    let outgoing = Rect::from_min_size(
        Pos2::new(
            top.right() - 16.0 - outgoing_g.size().x - 24.0,
            top.bottom() - 16.0 - 32.0,
        ),
        Vec2::new(outgoing_g.size().x + 24.0, 32.0),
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
            outgoing.center().y - outgoing_g.size().y * 0.5,
        ),
        outgoing_g,
        Color32::WHITE,
    );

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
    let cloud_name = crate::store::chat_background::with_default_background(for_dark, |view| {
        view.map(|view| view.name.clone())
            .filter(|name| !name.trim().is_empty())
    });
    let cloud_default = crate::store::chat_background::has_default_background(for_dark);
    let kind = settings.wallpaper_kind(for_dark);
    let label = match kind {
        Wallpaper::Default => cloud_name.unwrap_or_else(|| {
            crate::i18n::tr_owned("own.common.follow_telegram_default_wallpaper")
        }),
        Wallpaper::Image => crate::i18n::tr_owned("own.legacy.custom_image"),
        Wallpaper::Video => crate::i18n::tr_owned("own.legacy.custom_video"),
        w if w.is_gradient() => crate::i18n::tr_owned("own.legacy.gradient_wallpaper"),
        _ => crate::i18n::tr_owned("own.common.solid_color"),
    };
    widgets::text(
        ui,
        Pos2::new(footer.left() + 16.0, footer.center().y - 8.0),
        &label,
        12.0,
        theme::text_muted(),
    );

    let reset = crate::i18n::tr("Reset", "Reset");
    let reset_g = ui.painter().layout_no_wrap(
        reset.clone(),
        egui::FontId::proportional(12.0),
        theme::error(),
    );
    let btn = Rect::from_center_size(
        Pos2::new(
            footer.right() - 16.0 - reset_g.size().x * 0.5,
            footer.center().y,
        ),
        Vec2::new(reset_g.size().x + 16.0, 28.0),
    );
    let resp = ui.interact(btn, ui.scope_id().with("wallpaper_reset"), Sense::click());
    let can_reset = kind != Wallpaper::Default || cloud_default;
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
            btn.center().x - reset_g.size().x * 0.5,
            btn.center().y - reset_g.size().y * 0.5,
        ),
        reset_g,
        theme::error(),
    );
    if resp.clicked() && can_reset {
        settings.set_wallpaper_kind(for_dark, Wallpaper::Default);
        settings.set_wallpaper_image(for_dark, None);
        settings.set_wallpaper_video(for_dark, None);
        *changed = true;
        commands.push(SettingsCommand::Wallpaper(WallpaperCommand::ResetDefault {
            for_dark,
        }));
    }
}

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
    let (left, right, top, bottom) = (
        rect.left() + 1.0,
        rect.right() - 1.0,
        rect.top() + 1.0,
        rect.bottom() - 1.0,
    );
    for (a, b) in [
        (Pos2::new(left + r, top), Pos2::new(right - r, top)),
        (Pos2::new(left + r, bottom), Pos2::new(right - r, bottom)),
        (Pos2::new(left, top + r), Pos2::new(left, bottom - r)),
        (Pos2::new(right, top + r), Pos2::new(right, bottom - r)),
    ] {
        dashed_line(p, a, b, color, 7.0, 5.0);
    }
    let text_color = if resp.hovered() {
        theme::brand()
    } else {
        theme::text_muted()
    };
    let g = p.layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(14.0),
        text_color,
    );
    p.galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        text_color,
    );
    resp.clicked()
}

fn wallpaper_solid_grid(ui: &mut Ui, settings: &mut Settings, for_dark: bool, changed: &mut bool) {
    let items = solid_colors();
    let gap = 12.0;
    let avail = ui.available_width();
    let cols = 6.0;
    let cell = ((avail - gap * (cols - 1.0)) / cols).max(40.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(avail, cell), Sense::hover());
    for (i, (wallpaper, color)) in items.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(rect.left() + i as f32 * (cell + gap), rect.top()),
            Vec2::new(cell, cell),
        );
        let resp = ui.interact(
            r,
            ui.scope_id().with(("wallpaper_solid", for_dark, i)),
            Sense::click(),
        );
        ui.painter().rect_filled(r, 12.0, *color);
        let selected = settings.wallpaper_kind(for_dark) == *wallpaper;
        if selected {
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
            settings.set_wallpaper_kind(for_dark, *wallpaper);
            settings.set_wallpaper_image(for_dark, None);
            settings.set_wallpaper_video(for_dark, None);
            *changed = true;
        }
    }
}

fn installed_grid_metrics(width: f32) -> (f32, f32) {
    let gap = 12.0;
    let cols = 3.0;
    let cell_w = ((width - gap * (cols - 1.0)) / cols).max(64.0);
    (cell_w, (cell_w * 0.75).round().max(48.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_choices_are_independent_per_theme() {
        let mut settings = Settings::default();
        settings.set_wallpaper_kind(false, Wallpaper::Cream);
        settings.set_wallpaper_kind(true, Wallpaper::GradientNight);
        assert_eq!(settings.wallpaper_kind(false), Wallpaper::Cream);
        assert_eq!(settings.wallpaper_kind(true), Wallpaper::GradientNight);
    }

    #[test]
    fn copying_wallpaper_only_changes_target_theme() {
        let mut settings = Settings::default();
        settings.set_wallpaper_kind(false, Wallpaper::Sky);
        settings.set_wallpaper_image(false, Some(std::path::PathBuf::from("light.jpg")));
        settings.set_wallpaper_kind(true, Wallpaper::GradientNight);
        settings.copy_wallpaper_choice(false, true);
        assert_eq!(settings.wallpaper_kind(false), Wallpaper::Sky);
        assert_eq!(settings.wallpaper_kind(true), Wallpaper::Sky);
        assert_eq!(
            settings.wallpaper_image_for(true),
            Some(std::path::Path::new("light.jpg"))
        );
    }

    #[test]
    fn legacy_settings_without_dark_fields_migrates_to_default_dark_wallpaper() {
        let raw = r#"{
            "schema_version": 3,
            "app": "tdeeeg",
            "settings": {
                "wallpaper": "Sky",
                "wallpaper_image": "light.jpg"
            }
        }"#;
        let settings =
            crate::settings::persist::parse_document(raw).expect("parse legacy settings");
        assert_eq!(settings.wallpaper, Wallpaper::Sky);
        assert_eq!(settings.wallpaper_dark, Wallpaper::Default);
        assert!(settings.wallpaper_dark_image.is_none());
    }

    #[test]
    fn dark_wallpaper_fields_survive_roundtrip() {
        let mut settings = Settings::default();
        settings.set_wallpaper_kind(true, Wallpaper::Mint);
        let json = crate::settings::persist::document_json(&settings).expect("serialize");
        let parsed = crate::settings::persist::parse_document(&json).expect("parse");
        assert_eq!(parsed.wallpaper_kind(true), Wallpaper::Mint);
        assert_eq!(parsed.wallpaper_kind(false), Wallpaper::Default);
    }
}

fn menu_rect(menu: crate::store::chat_background::InstalledMenu, viewport: Rect) -> Rect {
    let size = Vec2::new(200.0, 78.0);
    let margin = 8.0;
    let min = viewport.min + Vec2::splat(margin);
    let max = Pos2::new(
        (viewport.right() - margin - size.x).max(min.x),
        (viewport.bottom() - margin - size.y).max(min.y),
    );
    let x = if menu.pos.0 + size.x + margin > viewport.right() {
        menu.pos.0 - size.x
    } else {
        menu.pos.0
    };
    let y = if menu.pos.1 + size.y + margin > viewport.bottom() {
        menu.pos.1 - size.y
    } else {
        menu.pos.1
    };
    Rect::from_min_size(
        Pos2::new(x.clamp(min.x, max.x), y.clamp(min.y, max.y)),
        size,
    )
}

fn paint_installed_skeleton(ui: &mut Ui) {
    let width = ui.available_width();
    let (cell_w, cell_h) = installed_grid_metrics(width);
    for _row in 0..2 {
        let (row_rect, _) = ui.allocate_exact_size(Vec2::new(width, cell_h), Sense::hover());
        for col in 0..3 {
            let rect = Rect::from_min_size(
                Pos2::new(
                    row_rect.left() + col as f32 * (cell_w + 12.0),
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

fn paint_installed_tile(
    ui: &Ui,
    rect: Rect,
    view: &crate::store::chat_background::ChatBackgroundView,
    for_dark: bool,
) {
    use crate::ui::components::chat_background as paint;
    let corners = CornerRadius::same(12);
    paint::paint_preview(ui, rect, corners, view, for_dark);
}

fn installed_wallpaper_grid(ui: &mut Ui, for_dark: bool, commands: &mut Vec<SettingsCommand>) {
    use crate::store::chat_background as store;
    let mut menu_request: Option<(i64, Pos2)> = None;
    let viewport = ui.ctx().viewport_rect();
    let state = store::with_installed(|library| {
        let set = &library.sets[usize::from(for_dark)];
        if !set.loading && (!set.loaded) {
            commands.push(SettingsCommand::Wallpaper(WallpaperCommand::Refresh {
                for_dark,
            }));
        }
        (
            set.loaded,
            set.error.clone(),
            set.items.clone(),
            set.applied_id,
            library.menu,
        )
    });
    let (loaded, error, items, applied_id, menu) = state;
    if !loaded {
        paint_installed_skeleton(ui);
        ui.add_space(16.0);
        return;
    }
    if let Some(error) = error.as_deref() {
        hint(ui, error);
    }
    if items.is_empty() {
        hint(ui, "own.settings.no_saved_wallpapers_yet");
        ui.add_space(16.0);
        return;
    }
    let (cell_w, cell_h) = installed_grid_metrics(ui.available_width());
    let rows = items.len().div_ceil(3);
    for row in 0..rows {
        let (row_rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), cell_h), Sense::hover());
        if !ui.is_rect_visible(row_rect) {
            continue;
        }
        for col in 0..3 {
            let Some(view) = items.get(row * 3 + col) else {
                break;
            };
            let rect = Rect::from_min_size(
                Pos2::new(
                    row_rect.left() + col as f32 * (cell_w + 12.0),
                    row_rect.top(),
                ),
                Vec2::new(cell_w, cell_h),
            );
            let resp = ui.interact(
                rect,
                ui.scope_id()
                    .with(("wallpaper_installed", for_dark, view.id)),
                Sense::click(),
            );
            paint_installed_tile(ui, rect, view, for_dark);
            let selected = view.is_default || view.id == applied_id;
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
            let over_menu = menu
                .filter(|menu| menu.for_dark == for_dark)
                .and_then(|menu| {
                    menu_rect(menu, viewport)
                        .contains(resp.hover_pos()?)
                        .then_some(())
                })
                .is_some();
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
    if let Some((background_id, pos)) = menu_request {
        store::with_installed_mut(|library| {
            library.menu = Some(store::InstalledMenu {
                background_id,
                for_dark,
                pos: (pos.x, pos.y),
            });
        });
    }
    ui.add_space(16.0);
    installed_wallpaper_menu(ui, commands);
}

fn installed_wallpaper_menu(ui: &mut Ui, commands: &mut Vec<SettingsCommand>) {
    use crate::ui::components::icons::{self, Icon};
    let Some(menu) = crate::store::chat_background::with_installed(|library| library.menu) else {
        return;
    };
    let rows = [
        (
            Icon::Copy,
            crate::i18n::tr("WallpaperCopyLink", "FragmentUsernameCopy"),
            false,
        ),
        (
            Icon::Trash2,
            crate::i18n::tr("WallpaperDelete", "删除壁纸"),
            true,
        ),
    ];
    let viewport = ui.ctx().viewport_rect();
    let panel = menu_rect(menu, viewport);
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
            Pos2::new(panel.left() + 5.0, panel.top() + 5.0 + index as f32 * 34.0),
            Vec2::new(panel.width() - 10.0, 34.0),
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

/// 对话壁纸页入口。
pub fn wallpaper_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    let mut changed = false;
    let note: Option<String> = None;
    let mut commands: Vec<SettingsCommand> = Vec::new();
    let mut for_dark = edited_theme(ui);
    crate::store::chat_background::select_installed(for_dark);
    let back = crate::ui::components::settings_kit::back_header(
        ui,
        &crate::i18n::tr("ChatWallpaper", "ChatBackground"),
    );
    crate::ui::components::settings_kit::page_body(ui, "settings_page_wallpaper", |ui| {
        egui::Frame::new()
            .inner_margin(egui::Margin { left: 24, right: 24, top: 8, bottom: 24 })
            .show(ui, |ui| {
                ui.add_space(8.0);
                let mut theme_index = usize::from(for_dark);
                let labels = [
                    crate::i18n::tr_owned("own.settings.wallpaper_theme_light"),
                    crate::i18n::tr_owned("own.settings.wallpaper_theme_dark"),
                ];
                let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                if widgets::segmented(ui, "wallpaper_theme", &mut theme_index, &label_refs) {
                    for_dark = theme_index == 1;
                    set_edited_theme(ui, for_dark);
                    crate::store::chat_background::select_installed(for_dark);
                }
                ui.add_space(16.0);
                section_header(ui, "own.settings.wallpaper_default_section");
                ui.add_space(20.0);
                wallpaper_preview_card(ui, settings, for_dark, &mut changed, &mut commands);
                ui.add_space(16.0);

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
                        "own.common.full_screen_wallpaper",
                        Some("own.common.cover_the_chat_list_and_chat_area_with_the_wallpaper_when_off_on"),
                        &mut settings.wallpaper_fullscreen,
                    ) {
                        changed = true;
                    }
                    ui.add_space(24.0);
                    if kit::slider_row_u8(
                        ui,
                        "own.settings.wallpaper_overlay",
                        Some("own.common.reduces_wallpaper_interference_with_messages_and_ui"),
                        &mut settings.wallpaper_overlay,
                        0..=100,
                        "%",
                    ) {
                        changed = true;
                    }
                    if settings.wallpaper_kind(for_dark) == Wallpaper::Image {
                        ui.add_space(24.0);
                        if kit::slider_row_u8(
                            ui,
                            "own.settings.wallpaper_blur",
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

                section_header(ui, "own.settings.wallpaper_add_section");
                ui.add_space(16.0);
                if dashed_button(
                    ui,
                    &crate::i18n::tr("ChoosePhotoOrVideo", "ChoosePhotoOrVideo"),
                    44.0,
                ) {
                    commands.push(SettingsCommand::Wallpaper(WallpaperCommand::PickLocal { for_dark }));
                }
                section_end(ui);

                section_header(ui, "own.common.solid_color");
                ui.add_space(20.0);
                wallpaper_solid_grid(ui, settings, for_dark, &mut changed);
                section_end(ui);

                section_header(ui, "own.settings.wallpaper_saved_section");
                ui.add_space(20.0);
                installed_wallpaper_grid(ui, for_dark, &mut commands);
                ui.add_space(24.0);

                // 同一套壁纸用于两套主题（web 旧开关的等价操作，改为显式复制）。
                if kit::small_button(ui, "own.settings.wallpaper_copy_other_theme", false) {
                    settings.copy_wallpaper_choice(for_dark, !for_dark);
                    changed = true;
                }
                ui.add_space(24.0);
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
