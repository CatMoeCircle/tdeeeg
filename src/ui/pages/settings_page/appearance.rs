//! 外观页：信息密度 / 加载样式 / 头像位置等区块与预览卡组装。

use crate::data::settings_page::SettingsPage;
use crate::settings::appearance::VideoPlayerStyle;
use crate::settings::{LoadingStyle, Settings};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use super::preview::{draw_loader, draw_window_mock};
use super::{
    card, divider, link_row, option_card, preview_card, section_header, switch_row, PageOutcome,
    PreviewAccount,
};

/// E. 加载指示器样式（区块标题 + PreviewCard 三列网格）。
fn loader_style_section(ui: &mut Ui, settings: &mut Settings, changed: &mut bool) {
    section_header(ui, "own.common.loading_indicator_style");
    ui.add_space(12.0);
    let subtitle = if settings.loading_style == LoadingStyle::Ring2 {
        crate::i18n::tr_owned("own.common.ring_default")
    } else {
        crate::i18n::tr_owned(settings.loading_style.label())
    };
    preview_card(ui, &subtitle, theme::card_bg(), |ui| {
        const GAP: f32 = 12.0;
        let avail = ui.available_width();
        let cell = ((avail - GAP * 2.0) / 3.0).max(80.0);
        let start = ui.cursor().min;
        let mut picked: Option<LoadingStyle> = None;
        let selected_style = settings.loading_style;
        for (i, style) in LoadingStyle::all().iter().enumerate() {
            let col = i % 3;
            let row = i / 3;
            let rect = Rect::from_min_size(
                Pos2::new(
                    start.x + col as f32 * (cell + GAP),
                    start.y + row as f32 * 100.0,
                ),
                Vec2::new(cell, 92.0),
            );
            let resp = ui.interact(rect, ui.scope_id().with(("loader_card", i)), Sense::click());
            let selected = *style == selected_style;
            let fill = if selected {
                theme::brand_softer()
            } else if theme::is_dark() {
                Color32::from_rgba_premultiplied(0x2c, 0x2c, 0x2c, 0xb3)
            } else {
                Color32::from_rgba_premultiplied(0xff, 0xff, 0xff, 0xb3)
            };
            ui.painter().rect_filled(rect, 12.0, fill);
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
            draw_loader(
                ui,
                Rect::from_center_size(
                    Pos2::new(rect.center().x, rect.top() + 40.0),
                    Vec2::splat(34.0),
                ),
                *style,
            );
            let label = if *style == LoadingStyle::Ring2 {
                crate::i18n::tr_owned("own.common.ring_default")
            } else {
                crate::i18n::tr_owned(style.label())
            };
            let color = theme::text_muted();
            let g = ui
                .painter()
                .layout_no_wrap(label, egui::FontId::proportional(12.0), color);
            ui.painter().galley(
                Pos2::new(rect.center().x - g.size().x * 0.5, rect.bottom() - 24.0),
                g,
                color,
            );
            if resp.clicked() && !selected {
                picked = Some(*style);
            }
        }
        ui.allocate_exact_size(Vec2::new(avail, 192.0), Sense::hover());
        if let Some(style) = picked {
            settings.loading_style = style;
            *changed = true;
        }
    });
}

/// F. 导航栏头像位置。
///
/// 结构：区块标题 → 窗口模拟预览卡（PreviewCard body-class="p-4"）→
/// 两列选项卡（grid grid-cols-2 gap-3，按钮 p-3 rounded-xl border）。
fn avatar_position_section(
    ui: &mut Ui,
    settings: &mut Settings,
    changed: &mut bool,
    account: &PreviewAccount,
) {
    section_header(ui, "导航栏头像位置");
    ui.add_space(12.0);
    let subtitle = if settings.avatar_in_titlebar {
        crate::i18n::tr_owned("own.common.title_bar_mode")
    } else {
        crate::i18n::tr_owned("own.common.default_mode")
    };
    // PreviewCard（class="mb-6"，正文 body-class="p-4" 不另铺底色——
    // 窗口本体是白底 + 边框 + shadow-sm，从卡片底上浮起来）。
    preview_card(ui, &subtitle, theme::settings_bg(), |ui| {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 158.0), Sense::hover());
        draw_window_mock(
            ui,
            rect,
            settings.avatar_in_titlebar,
            account,
            settings.avatar_radius,
        );
    });
    // PreviewCard 与下方选项卡之间的间距。
    ui.add_space(16.0);

    // 选项卡：grid grid-cols-2 gap-3；按钮 p-3（12），文案列 gap-3（12）
    const GAP: f32 = 12.0;
    const CARD_H: f32 = 62.0;
    let avail = ui.available_width();
    let cell = ((avail - GAP) / 2.0).max(120.0);
    let start = ui.cursor().min;
    let cards: [(bool, &str, Icon, Color32, Color32); 2] = [
        (
            false,
            "导航栏",
            Icon::List,
            // bg-blue-100 text-blue-600（深色用 bg-blue-900/30，见下方）
            Color32::from_rgb(0xdb, 0xea, 0xfe),
            Color32::from_rgb(0x25, 0x63, 0xeb),
        ),
        (
            true,
            "标题栏",
            Icon::PanelTop,
            // bg-green-100 text-green-600（深色用 bg-green-900/30，见下方）
            Color32::from_rgb(0xdc, 0xfc, 0xe7),
            Color32::from_rgb(0x16, 0xa3, 0x4a),
        ),
    ];
    // 卡片文字区：左 12 边距 + 36 图标 + 12 间距 = 60，右侧留 8；
    // 标题自动换行，两张卡片取同一高度。
    let text_max = (cell - 60.0 - 8.0).max(50.0);
    let mut card_h = CARD_H;
    let mut laid = Vec::with_capacity(cards.len());
    for (_, title, _, _, _) in &cards {
        let tg = widgets::wrap_galley(ui, title, 14.0, theme::text_primary(), text_max);
        card_h = card_h.max(tg.size().y + 20.0);
        laid.push(tg);
    }
    for (i, ((titlebar, _title, icon, bg, fg), tg)) in cards.iter().zip(laid).enumerate() {
        let rect = Rect::from_min_size(
            Pos2::new(start.x + i as f32 * (cell + GAP), start.y),
            Vec2::new(cell, card_h),
        );
        let selected = settings.avatar_in_titlebar == *titlebar;
        let resp = option_card(
            ui,
            rect,
            ui.scope_id().with(("avatar_pos_card", i)),
            selected,
        );
        let circle_bg = if theme::is_dark() {
            // bg-blue-900/30 / bg-green-900/30（半透明压在卡片底上）
            if *titlebar {
                Color32::from_rgba_unmultiplied(0x14, 0x53, 0x2d, 77)
            } else {
                Color32::from_rgba_unmultiplied(0x1e, 0x3a, 0x8a, 77)
            }
        } else {
            *bg
        };
        // 圆形磁贴 w-9 h-9（36）+ p-3（12），左对齐、垂直居中
        let circle = Rect::from_center_size(
            Pos2::new(rect.left() + 12.0 + 18.0, rect.center().y),
            Vec2::splat(36.0),
        );
        ui.painter().circle_filled(circle.center(), 18.0, circle_bg);
        icons::paint(
            ui,
            *icon,
            Rect::from_center_size(circle.center(), Vec2::splat(20.0)),
            *fg,
        );
        let x = circle.right() + 12.0;
        // 标题 text-sm（14）font-medium
        let top = rect.center().y - tg.size().y * 0.5;
        widgets::paint_wrapped(ui, Pos2::new(x, top), &tg, theme::text_primary());
        if resp.clicked() && !selected {
            settings.avatar_in_titlebar = *titlebar;
            *changed = true;
        }
    }
    ui.allocate_exact_size(Vec2::new(avail, card_h), Sense::hover());
}

/// F. 视频播放器样式（本客户端自有选项：没有控制条样式开关）。
///
/// 结构沿用 E 的「区块标题 + PreviewCard 卡片网格」：两列选项卡，
/// 卡内直接画出该样式的控制条几何（经典 = 悬浮圆角卡；沉浸 = 贴底整条）。
fn video_player_style_section(ui: &mut Ui, settings: &mut Settings, changed: &mut bool) {
    section_header(ui, "视频播放器样式");
    ui.add_space(12.0);
    let current = settings.appearance_extra.video_player_style;
    preview_card(ui, current.detail(), theme::card_bg(), |ui| {
        const GAP: f32 = 12.0;
        const CARD_H: f32 = 138.0;
        let avail = ui.available_width();
        let cell = ((avail - GAP) / 2.0).max(150.0);
        let start = ui.cursor().min;
        let mut picked: Option<VideoPlayerStyle> = None;
        // 卡片宽 = cell，内边距 12：标签 / 说明自动换行，卡片高度随说明行数增长
        //（窄屏说明折行也不溢出、不盖住下方内容）。
        let text_max = (cell - 24.0).max(50.0);
        let mut card_h = CARD_H;
        let mut laid = Vec::new();
        for style in VideoPlayerStyle::all() {
            let lg = widgets::wrap_galley(ui, style.label(), 14.0, theme::text_primary(), text_max);
            let dg = (!style.description().is_empty()).then(|| {
                widgets::wrap_galley(ui, style.description(), 11.0, theme::text_faint(), text_max)
            });
            card_h = card_h.max(
                98.0 + lg.size().y + dg.as_ref().map_or(0.0, |galley| 2.0 + galley.size().y) + 12.0,
            );
            laid.push((lg, dg));
        }
        for (i, (style, (lg, dg))) in VideoPlayerStyle::all().iter().zip(laid).enumerate() {
            let rect = Rect::from_min_size(
                Pos2::new(start.x + i as f32 * (cell + GAP), start.y),
                Vec2::new(cell, card_h),
            );
            let selected = current == *style;
            let resp = option_card(
                ui,
                rect,
                ui.scope_id().with(("video_style_card", i)),
                selected,
            );
            draw_player_style_mock(
                ui,
                Rect::from_min_size(
                    rect.min + Vec2::new(10.0, 10.0),
                    Vec2::new(cell - 20.0, 82.0),
                ),
                *style,
            );
            widgets::paint_wrapped(
                ui,
                Pos2::new(rect.left() + 12.0, rect.top() + 98.0),
                &lg,
                theme::text_primary(),
            );
            if let Some(dg) = dg {
                widgets::paint_wrapped(
                    ui,
                    Pos2::new(rect.left() + 12.0, rect.top() + 98.0 + lg.size().y + 2.0),
                    &dg,
                    theme::text_faint(),
                );
            }
            if resp.clicked() && !selected {
                picked = Some(*style);
            }
        }
        ui.allocate_exact_size(Vec2::new(avail, card_h), Sense::hover());
        if let Some(style) = picked {
            settings.appearance_extra.video_player_style = style;
            *changed = true;
        }
    });
}

/// 视频播放器样式缩略图：深色画面 + 该样式的控制条几何。
fn draw_player_style_mock(ui: &mut Ui, rect: Rect, style: VideoPlayerStyle) {
    ui.painter()
        .rect_filled(rect, 6.0, Color32::from_rgb(0x24, 0x29, 0x31));
    // 画面上方的标题条示意。
    ui.painter().rect_filled(
        Rect::from_min_size(
            rect.min + Vec2::new(8.0, 6.0),
            Vec2::new(rect.width() * 0.45, 4.0),
        ),
        2.0,
        Color32::from_white_alpha(55),
    );
    let bar_alpha = if theme::is_dark() { 190 } else { 170 };
    match style {
        VideoPlayerStyle::Classic => {
            // 悬浮小卡：居中、离底 8，只占画面宽度 72%。
            let card = Rect::from_min_size(
                Pos2::new(rect.center().x - rect.width() * 0.36, rect.bottom() - 26.0),
                Vec2::new(rect.width() * 0.72, 18.0),
            );
            ui.painter()
                .rect_filled(card, 5.0, Color32::from_black_alpha(bar_alpha));
            drawer_bar(ui, card, 0.42);
        }
        VideoPlayerStyle::Immersive => {
            // 贴底整条：左右各留 6，高 16，右侧多出三个小圆点（音轨/字幕/画质）。
            let bar = Rect::from_min_size(
                Pos2::new(rect.left() + 6.0, rect.bottom() - 22.0),
                Vec2::new(rect.width() - 12.0, 16.0),
            );
            ui.painter()
                .rect_filled(bar, 4.0, Color32::from_black_alpha(bar_alpha));
            drawer_bar(ui, bar, 0.46);
            for i in 0..3 {
                ui.painter().circle_filled(
                    Pos2::new(bar.right() - 8.0 - i as f32 * 8.0, bar.center().y),
                    1.8,
                    Color32::from_white_alpha(200),
                );
            }
        }
    }
}

/// 控制条缩略图内部：播放三角 + 进度线 + 进度点。
fn drawer_bar(ui: &Ui, bar: Rect, progress: f32) {
    let y = bar.center().y;
    let play = Pos2::new(bar.left() + 10.0, y);
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            play + Vec2::new(-2.5, -3.2),
            play + Vec2::new(-2.5, 3.2),
            play + Vec2::new(3.0, 0.0),
        ],
        Color32::from_white_alpha(220),
        Stroke::NONE,
    ));
    let track = Rect::from_min_max(
        Pos2::new(bar.left() + 20.0, y - 1.0),
        Pos2::new(bar.right() - 8.0, y + 1.0),
    );
    ui.painter()
        .rect_filled(track, 1.0, Color32::from_white_alpha(70));
    let filled = Rect::from_min_size(
        track.min,
        Vec2::new(track.width() * progress.clamp(0.0, 1.0), track.height()),
    );
    ui.painter()
        .rect_filled(filled, 1.0, Color32::from_white_alpha(220));
    ui.painter().circle_filled(
        Pos2::new(filled.right(), y),
        2.0,
        Color32::from_white_alpha(240),
    );
}

/// Android 没有桌面侧栏头像位置的概念，外观页不显示「导航栏头像位置」；
/// 桌面端保留该区块。
fn avatar_position_section_enabled(android: bool) -> bool {
    !android
}

/// 外观页（A 主题与壁纸 → B 聊天页面 → C 分组文件夹样式
/// → D 聊天列表 → E 加载指示器样式 → F/G 视频播放器样式 → 桌面端导航栏头像位置，
/// 区块间 32px、带底部分隔线）。
pub fn appearance_page(
    ui: &mut Ui,
    settings: &mut Settings,
    account: &PreviewAccount,
) -> PageOutcome {
    let mut changed = false;
    let mut open: Option<SettingsPage> = None;

    let back = crate::ui::components::settings_kit::back_header(
        ui,
        &crate::i18n::tr("Appearance", "ChangeChannelNameColor2"),
    );
    crate::ui::components::settings_kit::page_body(ui, "settings_page_appearance", |ui| {
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 24,
                right: 24,
                top: 8,
                bottom: 24,
            })
            .show(ui, |ui| {
                // A. 主题与壁纸：没有区块标题，第一块就是圆角卡（mb-8）
                card(ui, |ui| {
                    if switch_row(
                        ui,
                        "own.common.liquid_glass",
                        None,
                        &mut settings.appearance_extra.liquid_glass,
                    ) {
                        changed = true;
                    }
                    divider(ui);
                    if link_row(
                        ui,
                        Icon::Palette,
                        Color32::from_rgb(0x25, 0x63, 0xeb),
                        &crate::i18n::tr("Theme", "Theme"),
                        "",
                        "",
                    ) {
                        open = Some(SettingsPage::Theme);
                    }
                    divider(ui);
                    if link_row(
                        ui,
                        Icon::Image,
                        Color32::from_rgb(0x25, 0x63, 0xeb),
                        &crate::i18n::tr("ChatWallpaper", "ChatBackground"),
                        "",
                        "",
                    ) {
                        open = Some(SettingsPage::Wallpaper);
                    }
                });
                ui.add_space(24.0);

                // B. 聊天页面（border-b pb-8）
                crate::ui::pages::settings_appearance_extra::message_sections(
                    ui,
                    settings,
                    &mut changed,
                    account,
                );
                ui.add_space(24.0);

                // C. 分组文件夹样式（border-b pb-8）
                crate::ui::pages::settings_appearance_extra::folder_style_extra(
                    ui,
                    settings,
                    &mut changed,
                );
                ui.add_space(24.0);

                // D. 聊天列表（mb-8）
                crate::ui::pages::settings_appearance_extra::chat_list_extra(
                    ui,
                    settings,
                    &mut changed,
                    account,
                );
                ui.add_space(24.0);

                // E. 加载指示器样式（mb-8）
                loader_style_section(ui, settings, &mut changed);
                ui.add_space(24.0);

                // F. 视频播放器样式（mb-8）
                video_player_style_section(ui, settings, &mut changed);
                ui.add_space(24.0);

                // G. 导航栏头像位置（仅桌面端；Android 顶部栏固定为自定义状态 / TDEEEG / 故事）
                if avatar_position_section_enabled(cfg!(target_os = "android")) {
                    avatar_position_section(ui, settings, &mut changed, account);
                    ui.add_space(24.0);
                    divider(ui);
                }
            });
    });

    PageOutcome {
        back,
        changed,
        open,
        ..Default::default()
    }
}
