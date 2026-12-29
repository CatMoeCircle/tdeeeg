//! 网络和代理页：代理模式选择卡片、代理列表行（使用 / ping / 分享 / 删除）、
//! 添加与编辑代理表单、整页渲染。

use crate::settings::net::{NetExtra, ProxyRow};
use crate::settings::Settings;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self as kit, PageOutcome};
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::option_card;
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use super::common::{
    card_frame_pad, checkbox_row, empty_block, ensure_seeded, field_label, fields_two,
    labeled_input, labeled_secret, mode_card, paint_radio, section_sep, soft, soft_circle,
    text_truncated, CYAN, GREEN, PURPLE, RED,
};

// ── 网络和代理 ─────────────────────────────────────────────

/// 代理行的点击结果。
#[derive(PartialEq)]
enum ProxyAction {
    None,
    Use,
    Ping,
    Share,
    Delete,
}

/// 顶部「代理模式」第三项（使用代理列表）带展开的当前代理信息，单独绘制。
fn custom_mode_card(ui: &mut Ui, settings: &Settings, selected: bool) -> bool {
    let width = ui.available_width();
    let height = if selected { 124.0 } else { 70.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let resp = option_card(
        ui,
        rect,
        ui.scope_id()
            .with(("net_custom_mode_card", rect.top() as i32)),
        selected,
    );
    if resp.hovered() && !selected {
        ui.painter()
            .rect_filled(rect.shrink(1.5), 10.5, theme::list_hover());
    }
    let icon_center = Pos2::new(rect.left() + 16.0 + 18.0, rect.top() + 16.0 + 18.0);
    soft_circle(ui, icon_center, 36.0, Icon::Wifi, GREEN);
    let x = icon_center.x + 18.0 + 12.0;
    widgets::text(
        ui,
        Pos2::new(x, rect.top() + 16.0),
        "own.settings-account.use_a_proxy_from_the_list",
        14.0,
        theme::text_primary(),
    );
    widgets::text(
        ui,
        Pos2::new(x, rect.top() + 38.0),
        "own.common.pick_one_from_the_proxy_list_below",
        12.0,
        theme::text_faint(),
    );
    paint_radio(
        ui,
        Pos2::new(rect.right() - 28.0, rect.top() + 16.0 + 19.0),
        selected,
    );
    if selected {
        let line_y = rect.top() + 70.0;
        let line = Rect::from_min_max(
            Pos2::new(rect.left() + 16.0, line_y),
            Pos2::new(rect.right() - 16.0, line_y + 1.0),
        );
        ui.painter().rect_filled(line, 0.0, theme::divider());
        let body_y = line_y + 12.0 + 2.0;
        match settings
            .net_extra
            .selected_proxy
            .and_then(|i| settings.net_extra.proxies.get(i))
        {
            None => {
                widgets::text(
                    ui,
                    Pos2::new(rect.left() + 16.0, body_y),
                    "own.common.no_proxy_selected_choose_one_from_the_list_below",
                    14.0,
                    theme::text_faint(),
                );
            }
            Some(row) => {
                let mut bx = rect.left() + 16.0;
                bx += widgets::text(
                    ui,
                    Pos2::new(bx, body_y),
                    "own.common.currently_using",
                    14.0,
                    theme::text_muted(),
                );
                bx += 4.0;
                let g = ui.painter().layout_no_wrap(
                    row.server.clone(),
                    FontId::proportional(14.0),
                    theme::text_primary(),
                );
                let w = g.size().x;
                ui.painter()
                    .galley(Pos2::new(bx, body_y), g, theme::text_primary());
                bx += w + 6.0;
                let tag = kit::tag(
                    ui,
                    Pos2::new(bx, body_y - 2.0),
                    row.kind_label(),
                    soft(CYAN, if theme::is_dark() { 40 } else { 28 }),
                    CYAN,
                );
                bx = tag.right() + 6.0;
                widgets::text(
                    ui,
                    Pos2::new(bx, body_y),
                    &format!(":{}", row.port),
                    12.0,
                    theme::text_faint(),
                );
            }
        }
    }
    resp.clicked()
}

/// 代理列表行（p-3 rounded-xl border，左侧勾选 + 类型圆标 + 两行文字 + 右侧动作）。
fn proxy_row_ui(ui: &mut Ui, row: &ProxyRow, selected: bool) -> ProxyAction {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 68.0), Sense::hover());
    let resp = if selected {
        // 选中：用绿色表示「正在使用」，保留代理页自己的状态色。
        let fill = if theme::is_dark() {
            soft(GREEN, 44)
        } else {
            soft(GREEN, 36)
        };
        ui.painter().rect_filled(rect, 12.0, fill);
        ui.painter()
            .rect_stroke(rect, 12.0, Stroke::new(1.0, GREEN), StrokeKind::Inside);
        ui.interact(
            rect,
            ui.scope_id().with(("proxy_row_sel", rect.top() as i32)),
            Sense::click(),
        )
    } else {
        let resp = option_card(
            ui,
            rect,
            ui.scope_id().with(("proxy_row", rect.top() as i32)),
            false,
        );
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect.shrink(1.5), 10.5, theme::list_hover());
        }
        resp
    };
    // 勾选圆点（w-6 h-6 border-2；选中绿底白勾）
    let check = Pos2::new(rect.left() + 12.0 + 12.0, rect.center().y);
    if selected {
        ui.painter().circle_filled(check, 12.0, GREEN);
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(check, Vec2::splat(14.0)),
            Color32::WHITE,
        );
    } else {
        ui.painter()
            .circle_stroke(check, 12.0, Stroke::new(2.0, theme::divider()));
    }
    // 服务器圆标
    let icon_center = Pos2::new(check.x + 12.0 + 12.0 + 18.0, rect.center().y);
    soft_circle(
        ui,
        icon_center,
        36.0,
        Icon::Wifi,
        if row.enabled {
            GREEN
        } else {
            theme::text_muted()
        },
    );
    // 右侧动作区（卡内 flex items-center gap-3；自左向右「使用 / ping / 分享 / 删除」
    // 图标 20、间距 12，右端对齐卡片内边距 12 —— 删除键也留在动作组内）。
    let act_icon = 20.0_f32;
    let act_gap = 12.0_f32;
    let action_right = rect.right() - 12.0;
    let delete_c = Pos2::new(action_right - act_icon * 0.5, rect.center().y);
    let share_c = Pos2::new(delete_c.x - act_icon - act_gap, rect.center().y);
    let ping_c = Pos2::new(share_c.x - act_icon - act_gap, rect.center().y);
    let use_text_w = ui
        .painter()
        .layout_no_wrap(
            crate::i18n::tr_owned("own.common.use"),
            FontId::proportional(12.0),
            GREEN,
        )
        .size()
        .x;
    let use_w = use_text_w + 34.0;
    let use_right = ping_c.x - act_icon * 0.5 - act_gap;
    let use_rect = Rect::from_min_size(
        Pos2::new(use_right - use_w, rect.center().y - 13.0),
        Vec2::new(use_w, 26.0),
    );
    let action_left = if row.enabled {
        ping_c.x - act_icon * 0.5
    } else {
        use_rect.left()
    };
    let mut action = ProxyAction::None;
    if !row.enabled {
        let bresp = ui.interact(
            use_rect,
            ui.scope_id().with(("proxy_use", rect.top() as i32)),
            Sense::click(),
        );
        if bresp.hovered() {
            ui.painter().rect_filled(
                use_rect,
                8.0,
                soft(GREEN, if theme::is_dark() { 32 } else { 20 }),
            );
        }
        icons::paint(
            ui,
            Icon::Wifi,
            Rect::from_center_size(
                Pos2::new(use_rect.left() + 9.0 + 7.0, use_rect.center().y),
                Vec2::splat(14.0),
            ),
            GREEN,
        );
        widgets::text(
            ui,
            Pos2::new(
                use_rect.left() + 9.0 + 14.0 + 5.0,
                use_rect.center().y - 8.0,
            ),
            "own.common.use",
            12.0,
            GREEN,
        );
        if bresp.clicked() {
            action = ProxyAction::Use;
        }
    }
    for (center, act_icon_id, idle, hover, act) in [
        (
            ping_c,
            Icon::Wifi,
            theme::text_faint(),
            CYAN,
            ProxyAction::Ping,
        ),
        (
            share_c,
            Icon::Link2,
            theme::text_faint(),
            CYAN,
            ProxyAction::Share,
        ),
        (
            delete_c,
            Icon::Trash2,
            theme::text_faint(),
            RED,
            ProxyAction::Delete,
        ),
    ] {
        let hit = Rect::from_center_size(center, Vec2::new(28.0, 32.0));
        let resp = ui.interact(
            hit,
            ui.scope_id()
                .with(("proxy_act", (center.x * 10.0) as i32, rect.top() as i32)),
            Sense::click(),
        );
        icons::paint(
            ui,
            act_icon_id,
            Rect::from_center_size(center, Vec2::splat(act_icon)),
            if resp.hovered() { hover } else { idle },
        );
        if resp.clicked() {
            action = act;
        }
    }
    // 文本区（在动作区左侧）
    let text_right = action_left - 12.0;
    let x = icon_center.x + 18.0 + 12.0;
    let max_w = (text_right - x).max(80.0);
    let mut bx = x;
    let mut tag_w = 0.0_f32;
    let type_label = row.kind_label();
    if row.enabled {
        tag_w += 40.0;
    }
    if !row.comment.is_empty() {
        tag_w += 10.0;
    }
    let server_max = (max_w - tag_w - 60.0).max(60.0);
    let sg = ui.painter().layout_no_wrap(
        row.server.clone(),
        FontId::proportional(14.0),
        theme::text_primary(),
    );
    let server_w = sg.size().x.min(server_max);
    if sg.size().x <= server_max {
        ui.painter()
            .galley(Pos2::new(bx, rect.top() + 11.0), sg, theme::text_primary());
        bx += server_w + 8.0;
    } else {
        text_truncated(
            ui,
            Pos2::new(bx, rect.top() + 11.0),
            &row.server,
            14.0,
            theme::text_primary(),
            server_max,
        );
        bx += server_max + 8.0;
    }
    let tag = kit::tag(
        ui,
        Pos2::new(bx, rect.top() + 10.0),
        type_label,
        soft(CYAN, if theme::is_dark() { 40 } else { 28 }),
        CYAN,
    );
    bx = tag.right() + 6.0;
    if row.enabled {
        let tag = kit::tag(
            ui,
            Pos2::new(bx, rect.top() + 10.0),
            "已启用",
            soft(GREEN, if theme::is_dark() { 40 } else { 28 }),
            GREEN,
        );
        bx = tag.right() + 6.0;
    }
    if !row.comment.is_empty() && bx < text_right - 20.0 {
        text_truncated(
            ui,
            Pos2::new(bx, rect.top() + 12.0),
            &row.comment,
            12.0,
            theme::text_faint(),
            (text_right - bx).max(20.0),
        );
    }
    widgets::text(
        ui,
        Pos2::new(x, rect.top() + 34.0),
        &format!(
            "{} {}",
            crate::i18n::tr("UseProxyPort", "UseProxyPort"),
            row.port
        ),
        12.0,
        theme::text_faint(),
    );
    if action == ProxyAction::None && resp.clicked() {
        action = ProxyAction::Use;
    }
    action
}

/// 添加代理表单（AddProxyDialog 的行内版本）：校验通过后提交给 App。
fn proxy_form(
    ui: &mut Ui,
    settings: &mut Settings,
    commands: &mut Vec<kit::SettingsCommand>,
) -> Option<String> {
    let width = ui.available_width();
    let mut note: Option<String> = None;
    card_frame_pad(ui, false, 0, |ui| {
        ui.set_width(width);
        ui.add_space(12.0);
        let (hrect, _) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::hover());
        widgets::text(
            ui,
            Pos2::new(hrect.left() + 16.0, hrect.center().y - 9.0),
            &crate::i18n::tr("AddProxy", "AddProxy"),
            14.0,
            theme::text_primary(),
        );
        let close_rect = Rect::from_center_size(
            Pos2::new(hrect.right() - 16.0 - 14.0, hrect.center().y),
            Vec2::splat(28.0),
        );
        if kit::icon_button(
            ui,
            close_rect,
            "proxy_form_close",
            Icon::Close,
            theme::text_muted(),
        ) {
            settings.net_extra.form_open = false;
        }
        ui.add_space(12.0);
        let mut kind = settings.proxy.kind_index.min(3);
        egui::Frame::new()
            .inner_margin(Margin::symmetric(16, 0))
            .show(ui, |ui| {
                ui.set_width((width - 32.0).max(100.0));
                field_label(ui, "own.common.proxy_type");
                if kit::pill_group(ui, "proxy_add_kind", NetExtra::proxy_types(), &mut kind) {
                    settings.proxy.kind_index = kind;
                }
                ui.add_space(12.0);
                let total = ui.available_width();
                let port_w = 110.0_f32;
                fields_two(
                    ui,
                    12.0,
                    Some((total - 12.0 - port_w).max(80.0)),
                    |ui| {
                        let _ = labeled_input(
                            ui,
                            &crate::i18n::tr("UseProxyAddress", "UseProxyAddress"),
                            "own.common.e_g_127_0_0_1_or_proxy_example_com",
                            &mut settings.proxy.host,
                        );
                    },
                    |ui| {
                        let _ = labeled_input(
                            ui,
                            &crate::i18n::tr("UseProxyPort", "UseProxyPort"),
                            "8080",
                            &mut settings.proxy.port,
                        );
                    },
                );
                if kind == 3 {
                    ui.add_space(12.0);
                    let _ = labeled_input(
                        ui,
                        "own.common.path",
                        "own.common.base_path_of_the_relay_may_be_empty",
                        &mut settings.net_extra.form_path,
                    );
                }
                if kind >= 2 {
                    ui.add_space(12.0);
                    let _ = labeled_secret(
                        ui,
                        &crate::i18n::tr("UseProxySecret", "UseProxySecret"),
                        "own.common.hex_secret_of_the_proxy",
                        &mut settings.net_extra.form_secret,
                    );
                }
                if kind <= 1 {
                    ui.add_space(12.0);
                    fields_two(
                        ui,
                        12.0,
                        None,
                        |ui| {
                            let _ = labeled_input(
                                ui,
                                &crate::i18n::tr_owned("own.settings-account.optional").replacen(
                                    "{}",
                                    &crate::i18n::tr("UseProxyUsername", "UseProxyUsername"),
                                    1,
                                ),
                                "",
                                &mut settings.proxy.username,
                            );
                        },
                        |ui| {
                            let _ = labeled_secret(
                                ui,
                                &crate::i18n::tr_owned("own.settings-account.optional").replacen(
                                    "{}",
                                    &crate::i18n::tr("UseProxyPassword", "UseProxyPassword"),
                                    1,
                                ),
                                "",
                                &mut settings.proxy.password,
                            );
                        },
                    );
                }
                ui.add_space(12.0);
                let _ = labeled_input(
                    ui,
                    "own.common.comment_optional",
                    "own.common.used_to_identify_this_proxy",
                    &mut settings.net_extra.form_comment,
                );
                ui.add_space(12.0);
                let _ = checkbox_row(
                    ui,
                    "own.common.enable_immediately_after_adding",
                    &mut settings.net_extra.form_enable,
                );
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    let total = ui.available_width();
                    let btns = 2.0 * 96.0 + 12.0;
                    ui.add_space((total - btns).max(0.0));
                    if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                        settings.net_extra.form_open = false;
                        settings.net_extra.form_path.clear();
                        settings.net_extra.form_secret.clear();
                        settings.net_extra.form_comment.clear();
                    }
                    if kit::button(ui, &crate::i18n::tr("Add", "TodoAddTasksButton"), true) {
                        match save_proxy_form(settings) {
                            Ok(command) => {
                                settings.net_extra.form_open = false;
                                commands.push(command);
                                note = Some(crate::i18n::tr_owned("own.legacy.adding_proxy"));
                            }
                            Err(err) => note = Some(err),
                        }
                    }
                });
                ui.add_space(16.0);
            });
    });
    note
}

fn save_proxy_form(settings: &mut Settings) -> Result<kit::SettingsCommand, String> {
    let server = settings.proxy.host.trim().to_owned();
    if server.is_empty() {
        return Err(crate::i18n::tr_owned("own.common.enter_a_server_address"));
    }
    let port_text = settings.proxy.port.trim().to_owned();
    let port: u32 = port_text
        .parse()
        .map_err(|_| crate::i18n::tr_owned("own.common.enter_a_valid_port"))?;
    if port == 0 || port > 65535 {
        return Err(crate::i18n::tr_owned("own.common.enter_a_valid_port"));
    }
    let kind = settings.proxy.kind_index.min(3);
    let command = kit::SettingsCommand::AddProxy {
        server,
        port: port as i32,
        kind,
        username: settings.proxy.username.clone(),
        password: settings.proxy.password.clone(),
        secret: settings.net_extra.form_secret.trim().to_owned(),
        path: settings.net_extra.form_path.trim().to_owned(),
        comment: settings.net_extra.form_comment.trim().to_owned(),
        enable: settings.net_extra.form_enable,
    };
    settings.net_extra.form_path.clear();
    settings.net_extra.form_secret.clear();
    settings.net_extra.form_comment.clear();
    settings.proxy.host.clear();
    settings.proxy.port.clear();
    settings.proxy.username.clear();
    settings.proxy.password.clear();
    Ok(command)
}

pub fn proxy_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    ensure_seeded(settings);
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut note: Option<String> = None;
    let mut commands = Vec::new();

    out.back = kit::page_scaffold(
        ui,
        &crate::i18n::tr("ProxySettings", "ProxySettings"),
        |ui| {
            // ── 代理模式：保持一致 ──
            kit::section_header(ui, "own.common.proxy_mode");
            let mode = settings.proxy.mode_index();
            if settings.proxy.mode != mode {
                settings.proxy.mode = mode;
                changed = true;
            }
            if settings.net_extra.proxy_mode != mode {
                settings.net_extra.proxy_mode = mode;
                changed = true;
            }
            let system_proxy = crate::system_proxy::current();
            let system_text = system_proxy
                .as_ref()
                .map(|proxy| {
                    crate::i18n::tr_owned("own.settings-account.current_system_proxy").replacen(
                        "{}",
                        &crate::i18n::tr_owned(&proxy.label()),
                        1,
                    )
                })
                .unwrap_or_else(|| crate::i18n::tr_owned("own.legacy.no_system_proxy_detected"));
            let system_warn = (mode == 1 && system_proxy.is_none()).then(|| {
                crate::i18n::tr_owned("own.legacy.no_system_proxy_detected_connecting_directly")
            });
            let mut pick: Option<usize> = None;
            if mode_card(
                ui,
                Icon::Smartphone,
                PURPLE,
                "own.settings-account.follow_system_proxy",
                "own.common.use_system_proxy_when_enabled_direct_when_disabled",
                None,
                mode == 0,
            ) {
                pick = Some(0);
            }
            ui.add_space(12.0);
            if mode_card(
                ui,
                Icon::ShieldAlert,
                theme::text_muted(),
                &crate::i18n::tr("DisableProxy", "DisableProxy"),
                "own.common.connect_to_telegram_servers_directly_without_any_proxy",
                None,
                mode == 2,
            ) {
                pick = Some(2);
            }
            ui.add_space(12.0);
            if mode_card(
                ui,
                Icon::Monitor,
                CYAN,
                &crate::i18n::tr("UseSystemProxySettings", "UseSystemProxySettings"),
                &system_text,
                system_warn.as_deref(),
                mode == 1,
            ) {
                pick = Some(1);
            }
            ui.add_space(12.0);
            if custom_mode_card(ui, settings, mode == 3) {
                pick = Some(3);
            }
            if let Some(i) = pick {
                if i != mode {
                    settings.net_extra.proxy_mode = i;
                    settings.proxy.mode = i;
                    settings.proxy.enabled = i != 2;
                    if i == 3 && settings.net_extra.selected_proxy.is_none() {
                        settings.net_extra.selected_proxy = if settings.net_extra.proxies.is_empty()
                        {
                            None
                        } else {
                            Some(0)
                        };
                    }
                    match i {
                        0 | 1 => commands.push(kit::SettingsCommand::UseSystemProxy),
                        2 => commands.push(kit::SettingsCommand::DisableProxy),
                        3 => {
                            let selected = settings.net_extra.selected_proxy.and_then(|index| {
                                settings
                                    .net_extra
                                    .proxies
                                    .get(index)
                                    .filter(|row| row.id != 0)
                            });
                            if let Some(row) = selected {
                                commands.push(kit::SettingsCommand::EnableProxy(row.id));
                            }
                        }
                        _ => {}
                    }
                    changed = true;
                    note = Some(match i {
                        0 => crate::i18n::tr_owned("own.legacy.following_the_system_proxy"),
                        1 => crate::i18n::tr_owned("own.legacy.applying_system_proxy_settings"),
                        2 => crate::i18n::tr_owned("own.legacy.disabling_the_proxy"),
                        _ => crate::i18n::tr_owned("own.legacy.enabling_the_proxy"),
                    });
                }
            }
            section_sep(ui);

            // ── 代理列表标题行：标题 + 线 + 刷新 + 添加代理 ──
            {
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
                let g = ui.painter().layout_no_wrap(
                    crate::i18n::tr("ProxyConnections", "ProxyConnections"),
                    FontId::proportional(14.0),
                    theme::text_muted(),
                );
                let title_w = g.size().x;
                ui.painter().galley(
                    Pos2::new(rect.left(), rect.center().y - g.size().y * 0.5),
                    g,
                    theme::text_muted(),
                );
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rect)
                        .layout(Layout::right_to_left(Align::Center)),
                );
                let mut add_clicked = false;
                let mut refresh_clicked = false;
                if kit::small_button(&mut child, &crate::i18n::tr("AddProxy", "AddProxy"), true) {
                    add_clicked = true;
                }
                child.add_space(8.0);
                if kit::small_button(&mut child, "own.common.refresh", false) {
                    refresh_clicked = true;
                }
                let small_btn_w = |label: &str| {
                    (ui.painter()
                        .layout_no_wrap(
                            label.to_owned(),
                            FontId::proportional(12.5),
                            theme::text_primary(),
                        )
                        .size()
                        .x
                        + 22.0)
                        .max(56.0)
                };
                let add_w = small_btn_w(&crate::i18n::tr("AddProxy", "AddProxy"));
                let ref_w = small_btn_w(&crate::i18n::tr_owned("own.common.refresh"));
                let line_right = rect.right() - add_w - ref_w - 8.0 - 12.0;
                let line = Rect::from_min_max(
                    Pos2::new(rect.left() + title_w + 12.0, rect.center().y),
                    Pos2::new(
                        line_right.max(rect.left() + title_w + 13.0),
                        rect.center().y + 1.0,
                    ),
                );
                ui.painter().rect_filled(line, 0.0, theme::divider());
                if add_clicked {
                    settings.net_extra.form_open = true;
                    settings.net_extra.form_enable = true;
                }
                if refresh_clicked {
                    commands.push(kit::SettingsCommand::RefreshProxies);
                    note = Some(crate::i18n::tr_owned(
                        "own.legacy.refreshing_the_proxy_list",
                    ));
                }
            }
            ui.add_space(12.0);

            // ── 添加代理表单（AddProxyDialog 的行内版本）──
            if settings.net_extra.form_open {
                if let Some(n) = proxy_form(ui, settings, &mut commands) {
                    note = Some(n);
                }
                ui.add_space(12.0);
            }

            // ── 代理列表 ──
            if settings.net_extra.proxies.is_empty() {
                empty_block(ui, "own.common.no_proxies_added_yet");
                empty_block(
                    ui,
                    "own.common.click_add_proxy_in_the_top_right_or_click_a_proxy_t_me_link_to_a",
                );
            } else {
                let mut action: Option<(usize, ProxyAction)> = None;
                for i in 0..settings.net_extra.proxies.len() {
                    if i > 0 {
                        ui.add_space(8.0);
                    }
                    let selected = settings.net_extra.selected_proxy == Some(i);
                    let act = proxy_row_ui(ui, &settings.net_extra.proxies[i], selected);
                    if !matches!(act, ProxyAction::None) {
                        action = Some((i, act));
                    }
                }
                if let Some((i, act)) = action {
                    match act {
                        ProxyAction::Use => {
                            let id = settings.net_extra.proxies[i].id;
                            if id == 0 {
                                note = Some(crate::i18n::tr_owned(
                                    "own.legacy.proxy_not_synced_yet_cannot_enable",
                                ));
                            } else {
                                commands.push(kit::SettingsCommand::EnableProxy(id));
                                note = Some(crate::i18n::tr_owned("own.legacy.enabling_the_proxy"));
                            }
                        }
                        ProxyAction::Ping => {
                            let row = settings.net_extra.proxies[i].clone();
                            commands.push(kit::SettingsCommand::PingProxy(row));
                            note =
                                Some(crate::i18n::tr_owned("own.legacy.measuring_proxy_latency"));
                        }
                        ProxyAction::Share => {
                            let row = &settings.net_extra.proxies[i];
                            let mut link = format!(
                                "https://t.me/proxy?server={}&port={}&secret={}",
                                row.server, row.port, row.secret
                            );
                            if !row.username.is_empty() {
                                link.push_str(&format!("&user={}", row.username));
                            }
                            if !row.password.is_empty() {
                                link.push_str(&format!("&pass={}", row.password));
                            }
                            if !row.path.is_empty() {
                                link.push_str(&format!("&path={}", row.path));
                            }
                            ui.ctx().copy_text(link);
                            note =
                                Some(crate::i18n::tr_owned("own.common.proxy_share_link_copied"));
                        }
                        ProxyAction::Delete => {
                            let id = settings.net_extra.proxies[i].id;
                            if id == 0 {
                                note = Some(crate::i18n::tr_owned(
                                    "own.legacy.proxy_not_synced_yet_cannot_delete",
                                ));
                            } else {
                                commands.push(kit::SettingsCommand::RemoveProxy(id));
                                note = Some(crate::i18n::tr_owned("own.legacy.deleting_the_proxy"));
                            }
                        }
                        ProxyAction::None => {}
                    }
                }
            }
        },
    );

    out.changed = changed;
    out.note = note;
    out.commands = commands;
    out
}
