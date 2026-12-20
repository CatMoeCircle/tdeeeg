//! 设备页：当前会话、其他会话、终止所有其他会话、自动离线时间。

use super::common::{chevron, circle_icon, confirm_strip, danger_outline_button, RED, TEAL};
use crate::settings::{DeviceSession, Settings};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self as kit, PageOutcome};
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsCommand;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

// ══════════════════════════════════════════════════════════════
// 5) 设备
// ══════════════════════════════════════════════════════════

/// 12px 灰说明段：按可用宽度自动换行（长句 / 窄屏不被裁掉）。
fn hint_paragraph(ui: &mut Ui, text: &str) {
    let width = ui.available_width();
    let galley = widgets::wrap_galley_raw(ui, text, 12.0, theme::text_faint(), width);
    let height = (galley.size().y + 2.0).max(20.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    widgets::paint_wrapped(
        ui,
        Pos2::new(rect.left(), rect.top() + 2.0),
        &galley,
        theme::text_faint(),
    );
}

fn device_icon(platform: &str) -> Icon {
    let p = platform.to_lowercase();
    if p.contains("chrome")
        || p.contains("firefox")
        || p.contains("safari")
        || p.contains("edge")
        || p.contains("opera")
    {
        Icon::Globe
    } else if p.contains("windows") || p.contains("mac") || p.contains("linux") {
        Icon::Monitor
    } else {
        Icon::Smartphone
    }
}

/// 设备卡里的「标签 + 值」两列。
fn detail_pair(ui: &Ui, x: f32, y: f32, label: &str, value: &str) {
    widgets::text(ui, Pos2::new(x, y), label, 12.0, theme::text_faint());
    widgets::text(
        ui,
        Pos2::new(x + 80.0, y),
        value,
        12.0,
        theme::text_primary(),
    );
}

fn ttl_summary(index: usize) -> String {
    match index.min(3) {
        0 => crate::i18n::tr_owned("不活跃 1 个月后自动终止"),
        1 => crate::i18n::tr_owned("own.settings-misc.erminate_after_3_months_of_inactiv_6bb6ec49"),
        2 => crate::i18n::tr_owned("own.settings-misc.erminate_after_6_months_of_inactiv_42074bfa"),
        _ => crate::i18n::tr_owned("own.settings-misc.erminate_after_12_months_of_inacti_dc751146"),
    }
}

/// 自动终止档位选项（SessionTtlDialog：rounded-xl border px-4 py-2.5，选中蓝色描边 + 勾）。
fn ttl_option(ui: &mut Ui, label: &str, selected: bool, salt: usize) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::hover());
    let resp = ui.interact(rect, egui::Id::unique(("device_ttl", salt)), Sense::click());
    let fill = if selected {
        theme::brand_softer()
    } else if resp.hovered() {
        theme::list_hover()
    } else {
        theme::glass_surface()
    };
    ui.painter().rect_filled(rect, 12.0, fill);
    ui.painter().rect_stroke(
        rect,
        12.0,
        Stroke::new(
            1.0,
            if selected {
                theme::brand()
            } else {
                theme::divider()
            },
        ),
        StrokeKind::Inside,
    );
    widgets::text(
        ui,
        Pos2::new(rect.left() + 16.0, rect.center().y - 9.0),
        label,
        14.0,
        if selected {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
    );
    if selected {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(
                Pos2::new(rect.right() - 16.0 - 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::brand(),
        );
    }
    resp.clicked()
}

pub fn devices_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut commands = Vec::new();

    out.back = kit::page_scaffold(ui, &crate::i18n::tr("SessionsTitle", "Devices"), |ui| {
        let ex = &mut settings.storage_extra;

        // A. 本设备
        kit::section_header(ui, &crate::i18n::tr("CurrentSession", "CurrentSession"));
        ui.add_space(16.0);
        let current = settings.devices.iter().find(|d| d.current).cloned();
        if let Some(device) = current {
            kit::card(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin {
                        left: 16,
                        right: 16,
                        top: 16,
                        bottom: 16,
                    })
                    .show(ui, |ui| {
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 64.0),
                            Sense::hover(),
                        );
                        let teal_bg = if theme::is_dark() {
                            Color32::from_rgba_unmultiplied(0x0d, 0x94, 0x88, 40)
                        } else {
                            Color32::from_rgb(0xcc, 0xfb, 0xf1)
                        };
                        circle_icon(
                            ui,
                            Pos2::new(rect.left() + 20.0, rect.top() + 20.0),
                            40.0,
                            Icon::Smartphone,
                            teal_bg,
                            TEAL,
                        );
                        let x = rect.left() + 40.0 + 12.0;
                        widgets::text(
                            ui,
                            Pos2::new(x, rect.top() + 2.0),
                            &device.name,
                            14.0,
                            theme::text_primary(),
                        );
                        detail_pair(ui, x, rect.top() + 26.0, "Application", &device.platform);
                        detail_pair(ui, x, rect.top() + 46.0, "ChatLocation", &device.location);
                        let badge = crate::i18n::tr_owned("own.web.current_25e74dce");
                        let g =
                            ui.painter()
                                .layout_no_wrap(badge, FontId::proportional(10.0), TEAL);
                        ui.painter().galley(
                            Pos2::new(rect.right() - g.size().x, rect.top() + 2.0),
                            g,
                            TEAL,
                        );
                    });
            });
            ui.add_space(12.0);
            if danger_outline_button(
                ui,
                &crate::i18n::tr("TerminateAllSessions", "TerminateAllSessions"),
            ) {
                ex.device_terminate_all_confirm = true;
            }
            if ex.device_terminate_all_confirm {
                if let Some(ok) = confirm_strip(
                    ui,
                    &crate::i18n::tr("AreYouSureSessions", "AreYouSureSessions"),
                    &crate::i18n::tr("Terminate", "VoipEnd2"),
                ) {
                    ex.device_terminate_all_confirm = false;
                    if ok {
                        ex.device_terminate_confirm = None;
                        commands.push(SettingsCommand::TerminateOtherSessions);
                    }
                }
            }
            ui.add_space(8.0);
            hint_paragraph(
                ui,
                &crate::i18n::tr("ClearOtherSessionsHelp", "ClearOtherSessionsHelp"),
            );
        } else {
            // 会话列表（getActiveSessions）还在路上时给指示器，不要直接报空。
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 72.0), Sense::hover());
            widgets::spinner_at(
                ui,
                Rect::from_center_size(
                    Pos2::new(rect.center().x - 30.0, rect.center().y),
                    Vec2::splat(20.0),
                ),
            );
            widgets::text(
                ui,
                Pos2::new(rect.center().x - 14.0, rect.center().y - 8.0),
                "own.settings-misc.etching_device_information_fcc4fb6b",
                12.0,
                theme::text_faint(),
            );
        }

        // 区块分隔
        ui.add_space(24.0);
        kit::divider(ui);
        ui.add_space(24.0);

        // B. 活动会话
        kit::section_header(ui, &crate::i18n::tr("OtherSessions", "OtherSessions"));
        ui.add_space(16.0);
        let others: Vec<(usize, DeviceSession)> = settings
            .devices
            .iter()
            .enumerate()
            .filter(|(_, d)| !d.current)
            .map(|(i, d)| (i, d.clone()))
            .collect();
        if others.is_empty() {
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
            let g = ui.painter().layout_no_wrap(
                crate::i18n::tr_owned("own.web.no_other_active_sessions_900e2f24"),
                FontId::proportional(14.0),
                theme::text_faint(),
            );
            ui.painter().galley(
                Pos2::new(
                    rect.center().x - g.size().x * 0.5,
                    rect.center().y - g.size().y * 0.5,
                ),
                g,
                theme::text_faint(),
            );
        } else {
            let mut terminate: Option<usize> = None;
            kit::card(ui, |ui| {
                for (pos, (i, device)) in others.iter().enumerate() {
                    if pos > 0 {
                        kit::divider(ui);
                    }
                    let (rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 72.0), Sense::hover());
                    let gray_bg = if theme::is_dark() {
                        Color32::from_rgba_unmultiplied(0x9c, 0xa3, 0xaf, 36)
                    } else {
                        Color32::from_rgb(0xf3, 0xf4, 0xf6)
                    };
                    circle_icon(
                        ui,
                        Pos2::new(rect.left() + 16.0 + 18.0, rect.top() + 24.0),
                        36.0,
                        device_icon(&device.platform),
                        gray_bg,
                        theme::text_faint(),
                    );
                    let x = rect.left() + 16.0 + 36.0 + 12.0;
                    widgets::text(
                        ui,
                        Pos2::new(x, rect.top() + 11.0),
                        &device.name,
                        14.0,
                        theme::text_primary(),
                    );
                    widgets::text(
                        ui,
                        Pos2::new(x, rect.top() + 31.0),
                        &format!("{} · {}", device.platform, device.location),
                        12.0,
                        theme::text_faint(),
                    );
                    widgets::text(
                        ui,
                        Pos2::new(x, rect.top() + 49.0),
                        &device.last_active,
                        12.0,
                        theme::text_faint(),
                    );
                    let label = crate::i18n::tr("Terminate", "VoipEnd2");
                    let g = ui.painter().layout_no_wrap(
                        label.to_owned(),
                        FontId::proportional(12.0),
                        RED,
                    );
                    let hit = Rect::from_min_size(
                        Pos2::new(
                            rect.right() - 16.0 - g.size().x - 6.0,
                            rect.center().y - 12.0,
                        ),
                        Vec2::new(g.size().x + 12.0, 24.0),
                    );
                    let resp = ui.interact(
                        hit,
                        egui::Id::unique(("device_terminate", *i, rect.top().to_bits())),
                        Sense::click(),
                    );
                    ui.painter().galley(
                        Pos2::new(
                            hit.center().x - g.size().x * 0.5,
                            hit.center().y - g.size().y * 0.5,
                        ),
                        g,
                        if resp.hovered() {
                            Color32::from_rgb(0xdc, 0x26, 0x26)
                        } else {
                            RED
                        },
                    );
                    if resp.clicked() {
                        terminate = Some(*i);
                    }
                }
            });
            if let Some(i) = terminate {
                ex.device_terminate_confirm = Some(i);
            }
            if let Some(i) = ex.device_terminate_confirm {
                if let Some(ok) = confirm_strip(
                    ui,
                    &crate::i18n::tr("TerminateSessionQuestion", "TerminateSessionQuestion"),
                    &crate::i18n::tr("Terminate", "VoipEnd2"),
                ) {
                    ex.device_terminate_confirm = None;
                    if ok {
                        if let Some(device) = settings.devices.get(i) {
                            commands.push(SettingsCommand::TerminateSession(device.id));
                        }
                    }
                }
            }
        }
        ui.add_space(8.0);
        hint_paragraph(ui, &crate::i18n::tr("SessionsListInfo", "SessionsListInfo"));

        ui.add_space(24.0);
        kit::divider(ui);
        ui.add_space(24.0);

        // C. 自动终止旧会话
        kit::section_header(
            ui,
            &crate::i18n::tr("TerminateOldSessionHeader", "TerminateOldSessionHeader"),
        );
        ui.add_space(16.0);
        let ttl_id = ui.scope_id().with("device_ttl_open");
        let mut ttl_open = ui.data(|d| d.get_temp::<bool>(ttl_id)).unwrap_or(false);
        kit::card(ui, |ui| {
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 68.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(rect, 0.0, theme::list_hover());
            }
            icons::paint(
                ui,
                Icon::RotateCcw,
                Rect::from_center_size(
                    Pos2::new(rect.left() + 16.0 + 10.0, rect.center().y),
                    Vec2::splat(20.0),
                ),
                theme::text_faint(),
            );
            let x = rect.left() + 16.0 + 20.0 + 12.0;
            widgets::text(
                ui,
                Pos2::new(x, rect.top() + 16.0),
                &crate::i18n::tr("IfInactiveFor", "IfInactiveFor"),
                14.0,
                theme::text_primary(),
            );
            widgets::text(
                ui,
                Pos2::new(x, rect.top() + 36.0),
                &ttl_summary(ex.device_ttl_index),
                12.0,
                theme::text_faint(),
            );
            chevron(
                ui,
                Pos2::new(rect.right() - 24.0, rect.center().y),
                ttl_open,
                theme::text_faint(),
            );
            if resp.clicked() {
                ttl_open = !ttl_open;
            }
        });
        ui.data_mut(|d| d.insert_temp(ttl_id, ttl_open));
        if ttl_open {
            ui.add_space(12.0);
            for (i, label) in [
                "own.web.1_month_1788026c",
                "own.web.3_months_6b6de0b2",
                "own.web.6_months_d96c41e6",
                "own.web.12_months_f5b25c2c",
            ]
            .iter()
            .enumerate()
            {
                if i > 0 {
                    ui.add_space(8.0);
                }
                let selected = ex.device_ttl_index.min(3) == i;
                if ttl_option(ui, label, selected, i) && !selected {
                    ex.device_ttl_index = i;
                    changed = true;
                    let days = match i {
                        0 => 30,
                        1 => 90,
                        2 => 180,
                        _ => 365,
                    };
                    commands.push(SettingsCommand::SetInactiveSessionTtl(days));
                }
            }
        }
    });

    out.commands = commands;
    out.changed = changed;
    out.open = None;
    out
}
