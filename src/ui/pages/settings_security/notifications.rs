//! 通知和声音页：通知预览卡与页面骨架。

use super::widgets::{
    emerald_text, gradient_rect, more_dots, section_desc, section_end, text_w, EMERALD, PREVIEW_G1,
    PREVIEW_G2, PREVIEW_G3,
};
use crate::settings::Settings;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self as kit, PageOutcome, SettingsCommand};
use crate::ui::components::widgets;
use eframe::egui::{self, Align, Color32, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

// ══════════════════════════════════════════════════════════════
// 1) 通知和声音
// ══════════════════════════════════════════════════════════════

fn toast_fill() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgba_unmultiplied(17, 24, 39, 217)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 217)
    }
}

fn toast_border() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgba_unmultiplied(55, 65, 81, 128)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 128)
    }
}

/// PreviewCard 底栏：bg-gray-50 / dark:bg-gray-800/60。
fn footer_fill() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgba_unmultiplied(31, 41, 55, 153)
    } else {
        Color32::from_rgb(0xf9, 0xfa, 0xfb)
    }
}

/// PreviewCard 顶栏：bg-gray-100 / dark:bg-gray-800。
fn header_fill() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x1f, 0x29, 0x37)
    } else {
        Color32::from_rgb(0xf3, 0xf4, 0xf6)
    }
}

/// emerald chip：选中时绿字 + 浅绿底 + 勾；未选中白底描边 + 空心圆。
fn chip(ui: &mut Ui, label: &str, on: bool, enabled: bool) -> bool {
    let w = text_w(ui, label, 12.0) + 44.0;
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(w, 30.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let dim = |c: Color32| if enabled { c } else { c.gamma_multiply(0.5) };
    let (fill, border, fg) = if on {
        (
            Color32::from_rgba_unmultiplied(EMERALD.r(), EMERALD.g(), EMERALD.b(), 38),
            Color32::from_rgba_unmultiplied(EMERALD.r(), EMERALD.g(), EMERALD.b(), 153),
            emerald_text(),
        )
    } else {
        (theme::card_bg(), theme::divider(), theme::text_muted())
    };
    ui.painter().rect_filled(rect, 15.0, dim(fill));
    ui.painter().rect_stroke(
        rect,
        15.0,
        Stroke::new(1.0, dim(border)),
        StrokeKind::Inside,
    );
    if on {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(
                Pos2::new(rect.left() + 18.0, rect.center().y),
                Vec2::splat(14.0),
            ),
            dim(fg),
        );
    } else {
        ui.painter().circle_stroke(
            Pos2::new(rect.left() + 18.0, rect.center().y),
            7.0,
            Stroke::new(1.0, dim(fg)),
        );
    }
    widgets::text(
        ui,
        Pos2::new(rect.left() + 30.0, rect.center().y - 7.5),
        label,
        12.0,
        dim(fg),
    );
    enabled && resp.clicked()
}

/// 预览模式胶囊（bg-white/90 选中 / bg-white/40 未选）。
fn mode_pill(ui: &mut Ui, label: &str, selected: bool) -> bool {
    let w = text_w(ui, label, 12.0) + 24.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    let (fill, color) = if selected {
        (
            Color32::from_rgba_unmultiplied(255, 255, 255, 235),
            Color32::from_rgb(0x1f, 0x29, 0x37),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(255, 255, 255, 110),
            Color32::from_rgb(0x4b, 0x55, 0x63),
        )
    };
    if selected {
        ui.painter().add(theme::hover_shadow().as_shape(rect, 15.0));
    }
    ui.painter().rect_filled(rect, 15.0, fill);
    widgets::text(
        ui,
        Pos2::new(
            rect.center().x - text_w(ui, label, 12.0) * 0.5,
            rect.center().y - 7.5,
        ),
        label,
        12.0,
        color,
    );
    resp.clicked()
}

/// 通知预览卡（PreviewCard + Toast + 模式切换 + 显示内容 chips）。返回是否变化。
fn preview_card(ui: &mut Ui, settings: &mut Settings, commands: &mut Vec<SettingsCommand>) -> bool {
    let mut changed = false;
    let width = ui.available_width();
    let header_h = 34.0;
    let body_h = 198.0;
    let footer_h = 54.0;
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(width, header_h + body_h + footer_h),
        Sense::hover(),
    );
    ui.painter().rect_filled(rect, 12.0, theme::card_bg());

    // 顶栏：预览 / 当前模式
    let header = Rect::from_min_size(rect.min, Vec2::new(width, header_h));
    ui.painter().rect_filled(
        header,
        egui::CornerRadius {
            nw: 12,
            ne: 12,
            sw: 0,
            se: 0,
        },
        header_fill(),
    );
    widgets::text(
        ui,
        Pos2::new(header.left() + 16.0, header.center().y - 8.0),
        "ProfileBotPreviewTab",
        12.0,
        theme::text_muted(),
    );
    let mode_label = if settings.security_extra.preview_mode == 0 {
        crate::i18n::tr("PrivateChats", "AutodownloadPrivateChats")
    } else {
        crate::i18n::tr("AutoDownloadGroups", "FilterGroups")
    };
    let mw = text_w(ui, &mode_label, 12.0);
    widgets::text(
        ui,
        Pos2::new(header.right() - 16.0 - mw, header.center().y - 8.0),
        &mode_label,
        12.0,
        theme::text_faint(),
    );
    let hline = Rect::from_min_size(
        Pos2::new(rect.left(), header.bottom() - 1.0),
        Vec2::new(width, 1.0),
    );
    ui.painter().rect_filled(hline, 0.0, theme::divider());

    // 渐变内容区 + toast
    let body = Rect::from_min_size(
        Pos2::new(rect.left(), header.bottom()),
        Vec2::new(width, body_h),
    );
    gradient_rect(ui, body, PREVIEW_G1, PREVIEW_G2, PREVIEW_G3);
    let toast_w = (width - 32.0).min(360.0);
    let toast = Rect::from_center_size(
        Pos2::new(body.center().x, body.top() + 24.0 + 52.0),
        Vec2::new(toast_w, 104.0),
    );
    widgets::glass_shadow(ui, toast, 16.0);
    ui.painter().rect_filled(toast, 16.0, toast_fill());
    ui.painter().rect_stroke(
        toast,
        16.0,
        Stroke::new(1.0, toast_border()),
        StrokeKind::Inside,
    );

    let enabled = settings.notifications.desktop;
    let identity = settings.security_extra.show_sender_name;
    let top_y = toast.top() + 20.0;
    // 应用标识（logo 20px；本项目没有 logo 资源，用品牌圆点）
    ui.painter()
        .circle_filled(Pos2::new(toast.left() + 22.0, top_y), 10.0, theme::brand());
    widgets::text(
        ui,
        Pos2::new(toast.left() + 38.0, top_y - 7.0),
        "tdeeeg",
        12.0,
        theme::text_muted(),
    );
    icons::paint(
        ui,
        Icon::Close,
        Rect::from_center_size(Pos2::new(toast.right() - 20.0, top_y), Vec2::splat(16.0)),
        theme::text_faint(),
    );
    more_dots(
        ui,
        Pos2::new(toast.right() - 44.0, top_y),
        theme::text_faint(),
    );

    let fade = |c: Color32| if enabled { c } else { c.gamma_multiply(0.4) };
    let content_top = toast.top() + 38.0;
    let sample_contact = crate::i18n::tr_owned("own.common.sample_contact");
    let sample_user = crate::i18n::tr_owned("own.common.sample_user");
    let sample_group = crate::i18n::tr_owned("own.common.sample_group");
    let mut x = toast.left() + 12.0;
    if identity {
        widgets::avatar(
            ui,
            Rect::from_min_size(Pos2::new(x, content_top), Vec2::splat(40.0)),
            &sample_contact,
            3,
            100,
            false,
        );
        x += 52.0;
    }
    let my_name = settings.profile.first_name.as_str();
    let title = if !enabled {
        crate::i18n::tr_owned("own.common.notifications_off")
    } else if !identity {
        crate::i18n::tr_owned("own.common.new_message")
    } else if settings.security_extra.preview_mode == 0 {
        format!("{sample_contact} → {my_name}")
    } else {
        sample_group.clone()
    };
    let body_text = if !enabled {
        crate::i18n::tr_owned("own.common.system_notifications_will_not_appear_while_disabled")
    } else if !identity {
        crate::i18n::tr_owned("YouHaveNewMessage")
    } else {
        let sample = if settings.security_extra.preview_mode == 0 {
            crate::i18n::tr_owned("own.common.this_is_a_message_preview")
        } else {
            crate::i18n::tr_owned("own.common.hello_everyone_this_is_a_group_message_preview")
        };
        if !settings.notifications.preview {
            crate::i18n::tr_owned("YouHaveNewMessage")
        } else if settings.security_extra.preview_mode == 1 && identity {
            format!("{sample_user}: {sample}")
        } else {
            sample
        }
    };
    widgets::text(
        ui,
        Pos2::new(x, content_top + 2.0),
        &title,
        14.0,
        fade(theme::text_primary()),
    );
    widgets::text(
        ui,
        Pos2::new(x, content_top + 24.0),
        &body_text,
        12.0,
        fade(theme::text_muted()),
    );

    // 预览模式切换（居中）
    let pills_top = body.top() + 24.0 + 104.0 + 16.0;
    let private_label = crate::i18n::tr("PrivateChats", "AutodownloadPrivateChats");
    let group_label = crate::i18n::tr("AutoDownloadGroups", "FilterGroups");
    let w1 = text_w(ui, &private_label, 12.0) + 24.0;
    let w2 = text_w(ui, &group_label, 12.0) + 24.0;
    let total = w1 + 8.0 + w2;
    let pills_rect = Rect::from_min_size(
        Pos2::new(body.left() + (body.width() - total) * 0.5, pills_top),
        Vec2::new(total, 30.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(pills_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 8.0;
    if mode_pill(
        &mut child,
        &private_label,
        settings.security_extra.preview_mode == 0,
    ) {
        settings.security_extra.preview_mode = 0;
        changed = true;
    }
    if mode_pill(
        &mut child,
        &group_label,
        settings.security_extra.preview_mode == 1,
    ) {
        settings.security_extra.preview_mode = 1;
        changed = true;
    }

    // 底栏：显示内容 chips
    let footer = Rect::from_min_size(
        Pos2::new(rect.left(), body.bottom()),
        Vec2::new(width, footer_h),
    );
    ui.painter().rect_filled(
        footer,
        egui::CornerRadius {
            nw: 0,
            ne: 0,
            sw: 12,
            se: 12,
        },
        footer_fill(),
    );
    let fline = Rect::from_min_size(
        Pos2::new(footer.left(), footer.top()),
        Vec2::new(width, 1.0),
    );
    ui.painter().rect_filled(fline, 0.0, theme::pane_divider());
    let inner = footer.shrink2(Vec2::new(16.0, 12.0));
    let mut fui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    fui.spacing_mut().item_spacing.x = 8.0;
    widgets::text(
        &fui,
        Pos2::new(inner.left(), inner.center().y - 7.5),
        "own.common.show_content",
        12.0,
        theme::text_faint(),
    );
    fui.add_space(text_w(&fui, "own.common.show_content", 12.0) + 4.0);
    if chip(
        &mut fui,
        &crate::i18n::tr("ShowSendersName", "ShowSendersName"),
        settings.security_extra.show_sender_name,
        enabled,
    ) {
        settings.security_extra.show_sender_name = !settings.security_extra.show_sender_name;
        changed = true;
    }
    if chip(
        &mut fui,
        &crate::i18n::tr("MessagePreview", "MessagePreview"),
        settings.notifications.preview,
        enabled,
    ) {
        settings.notifications.preview = !settings.notifications.preview;
        commands.push(SettingsCommand::SetScopeNotification {
            index: settings.security_extra.preview_mode.min(1),
            mute_for: None,
            show_preview: settings.notifications.preview,
        });
        changed = true;
    }
    // 外框描边最后画，避免被 header/footer 填充盖住
    ui.painter().rect_stroke(
        rect,
        12.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    changed
}

pub fn notifications_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    let mut out = PageOutcome::default();
    let mut changed = false;

    out.back = kit::page_scaffold(
        ui,
        &crate::i18n::tr("NotificationsAndSounds", "NotificationsAndSounds"),
        |ui| {
            // 行/卡片的垂直节奏全部显式 add_space，对齐 space-y-*。
            ui.spacing_mut().item_spacing.y = 0.0;
            // ── A. 显示效果──
            kit::section_header(ui, "own.common.preview");
            section_desc(
                ui,
                "own.common.live_preview_of_the_system_notification_popup_the_switches_below",
            );
            ui.add_space(10.0);
            changed |= preview_card(ui, settings, &mut out.commands);
            section_end(ui);

            // ── B. 通知──
            kit::section_header(ui, "Notifications");
            section_desc(
                ui,
                "own.common.control_when_system_notifications_appear_without_changing_popup",
            );
            ui.add_space(10.0);
            if kit::switch_card(
                ui,
                "own.common.desktop_notifications",
                "own.common.show_a_system_notification_when_a_new_message_arrives",
                &mut settings.notifications.desktop,
                Vec2::new(36.0, 20.0),
            ) {
                changed = true;
            }
            ui.add_space(12.0);
            let enabled = settings.notifications.desktop;
            if enabled {
                if kit::switch_card(
                    ui,
                    "own.common.notify_when_app_is_focused",
                    "own.common.when_off_notifications_only_appear_if_the_window_is_unfocused_or",
                    &mut settings.security_extra.when_app_focused,
                    Vec2::new(36.0, 20.0),
                ) {
                    changed = true;
                }
            } else {
                kit::switch_card_readonly(
                    ui,
                    "own.common.notify_when_app_is_focused",
                    "own.common.when_off_notifications_only_appear_if_the_window_is_unfocused_or",
                    settings.security_extra.when_app_focused,
                    Vec2::new(36.0, 20.0),
                );
            }
            ui.add_space(24.0);
        },
    );

    out.changed = changed;
    out
}
