//! AI 工具页的 MCP 服务器管理：列表、新增 / 编辑表单、连接测试、风险与删除确认。
//!
//! 交互参照 DSH 连接器插件的「自定义 MCP 服务器」：列表行 + 新增按钮；表单单页
//! （名称 / 连接方式 / 参数 / 环境变量 / 工作目录 / URL / 认证 / 请求头）；
//! 本地命令在保存（且会运行）或启用前弹风险确认；连接测试结果显示在表单底部。

use super::types::{field_rect, label_field, pad_card, row_icon_btn, wrapped};
use crate::settings::ai::{AiExtra, AiMcpRow, AiMcpServer, McpRiskAction};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self as kit, ModalChoice, PageOutcome};
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsCommand;
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

/// 小号操作按钮（28pt 高，几何与 `settings_kit::small_button` 一致，但支持禁用态）。
fn action_button(ui: &mut Ui, label: &str, primary: bool, enabled: bool) -> bool {
    let label = crate::i18n::tr_owned(label);
    let g = ui
        .painter()
        .layout_no_wrap(label.clone(), FontId::proportional(12.5), Color32::WHITE);
    let w = (g.size().x + 22.0).max(56.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), sense);
    let hovered = enabled && resp.hovered();
    let fill = if primary {
        if hovered {
            theme::blend(theme::brand(), Color32::WHITE, 0.15)
        } else {
            theme::brand()
        }
    } else if hovered {
        theme::list_hover()
    } else {
        theme::segmented_track()
    };
    let alpha = if enabled { 1.0 } else { 0.45 };
    ui.painter()
        .rect_filled(rect, 8.0, fill.gamma_multiply(alpha));
    if !primary {
        ui.painter().rect_stroke(
            rect,
            8.0,
            Stroke::new(1.0, theme::divider()),
            StrokeKind::Inside,
        );
    }
    let color = if primary {
        theme::on_brand()
    } else {
        theme::text_primary()
    }
    .gamma_multiply(alpha);
    let g = ui
        .painter()
        .layout_no_wrap(label, FontId::proportional(12.5), color);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        color,
    );
    enabled && resp.clicked()
}

/// 表单内的小复选框。
fn checkbox_line(ui: &mut Ui, label: &str, value: &mut bool) -> bool {
    let label = crate::i18n::tr_owned(label);
    let g = ui
        .painter()
        .layout_no_wrap(label, FontId::proportional(13.0), theme::text_muted());
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 26.0, 22.0), Sense::click());
    let box_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 8.0, rect.center().y),
        Vec2::splat(16.0),
    );
    let on = *value;
    if on {
        ui.painter().rect_filled(box_rect, 4.0, theme::brand());
    }
    ui.painter().rect_stroke(
        box_rect,
        4.0,
        Stroke::new(
            1.0,
            if on {
                theme::brand()
            } else {
                theme::text_faint()
            },
        ),
        StrokeKind::Inside,
    );
    if on {
        icons::paint(ui, Icon::Check, box_rect.shrink(3.0), theme::on_brand());
    }
    ui.painter().galley(
        Pos2::new(box_rect.right() + 8.0, rect.center().y - g.size().y * 0.5),
        g,
        theme::text_muted(),
    );
    if resp.clicked() {
        *value = !*value;
        true
    } else {
        false
    }
}

/// 键值行里的紧凑复选框（密钥标记）。
fn row_checkbox(ui: &mut Ui, rect: Rect, index: usize, value: &mut bool) -> bool {
    let resp = ui.interact(
        rect,
        ui.scope_id().with(("mcp_row_secret", index)),
        Sense::click(),
    );
    let box_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 9.0, rect.center().y),
        Vec2::splat(15.0),
    );
    let on = *value;
    if on {
        ui.painter().rect_filled(box_rect, 4.0, theme::brand());
    }
    ui.painter().rect_stroke(
        box_rect,
        4.0,
        Stroke::new(
            1.0,
            if on {
                theme::brand()
            } else {
                theme::text_faint()
            },
        ),
        StrokeKind::Inside,
    );
    if on {
        icons::paint(ui, Icon::Check, box_rect.shrink(3.0), theme::on_brand());
    }
    widgets::text(
        ui,
        Pos2::new(box_rect.right() + 5.0, rect.center().y - 8.0),
        "UseProxySecret",
        12.0,
        theme::text_muted(),
    );
    if resp.clicked() {
        *value = !*value;
        true
    } else {
        false
    }
}

fn readonly_field(ui: &mut Ui, label: &str, value: &str) {
    let (lr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(lr.left(), lr.top()),
        label,
        12.0,
        theme::text_muted(),
    );
    ui.add_space(4.0);
    let (fr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
    ui.painter().rect_filled(fr, 8.0, theme::segmented_track());
    ui.painter().rect_stroke(
        fr,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    widgets::text(
        ui,
        Pos2::new(fr.left() + 9.0, fr.center().y - 8.0),
        value,
        13.5,
        theme::text_muted(),
    );
}

/// 编辑键值列表（环境变量 / 请求头）。返回本帧是否有改动。
fn rows_editor(
    ui: &mut Ui,
    label: &str,
    add_label: &str,
    rows: &mut Vec<AiMcpRow>,
    key_hint: &str,
    value_hint: &str,
) -> bool {
    let mut changed = false;
    let (lr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(lr.left(), lr.top()),
        label,
        12.0,
        theme::text_muted(),
    );
    ui.add_space(4.0);
    let mut remove: Option<usize> = None;
    for (index, row) in rows.iter_mut().enumerate() {
        let width = ui.available_width();
        let gap = 6.0;
        let secret_w = 54.0;
        let remove_w = 28.0;
        let input_total = (width - secret_w - remove_w - gap * 3.0).max(80.0);
        let key_w = (input_total * 0.4).max(50.0);
        let value_w = (input_total - key_w).max(50.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::hover());
        let key_rect = Rect::from_min_size(rect.min, Vec2::new(key_w, 36.0));
        let value_rect = Rect::from_min_size(
            Pos2::new(key_rect.right() + gap, rect.top()),
            Vec2::new(value_w, 36.0),
        );
        if field_rect(ui, key_rect, key_hint, &mut row.key, false, 12.5) {
            changed = true;
        }
        if field_rect(ui, value_rect, value_hint, &mut row.value, row.secret, 12.5) {
            changed = true;
        }
        let secret_rect = Rect::from_min_size(
            Pos2::new(value_rect.right() + gap, rect.top()),
            Vec2::new(secret_w, 36.0),
        );
        if row_checkbox(ui, secret_rect, index, &mut row.secret) {
            changed = true;
        }
        let remove_rect = Rect::from_center_size(
            Pos2::new(rect.right() - remove_w * 0.5, rect.center().y),
            Vec2::splat(28.0),
        );
        if row_icon_btn(
            ui,
            remove_rect,
            Icon::Close,
            false,
            ui.scope_id().with(("mcp_row_remove", index)),
        ) {
            remove = Some(index);
        }
        ui.add_space(6.0);
    }
    if let Some(index) = remove {
        if index < rows.len() {
            rows.remove(index);
            changed = true;
        }
    }
    if kit::small_button(ui, add_label, false) {
        rows.push(AiMcpRow::default());
        changed = true;
    }
    changed
}

fn args_editor(ui: &mut Ui, args: &mut Vec<String>) -> bool {
    let mut changed = false;
    let (lr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(lr.left(), lr.top()),
        "own.settings-misc.arguments",
        12.0,
        theme::text_muted(),
    );
    ui.add_space(4.0);
    let mut remove: Option<usize> = None;
    for (index, arg) in args.iter_mut().enumerate() {
        let width = ui.available_width();
        let remove_w = 28.0;
        let gap = 6.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::hover());
        let field = Rect::from_min_size(
            rect.min,
            Vec2::new((width - remove_w - gap).max(60.0), 36.0),
        );
        if field_rect(
            ui,
            field,
            "own.settings-misc.argument_value",
            arg,
            false,
            12.5,
        ) {
            changed = true;
        }
        let remove_rect = Rect::from_center_size(
            Pos2::new(rect.right() - remove_w * 0.5, rect.center().y),
            Vec2::splat(28.0),
        );
        if row_icon_btn(
            ui,
            remove_rect,
            Icon::Close,
            false,
            ui.scope_id().with(("mcp_arg_remove", index)),
        ) {
            remove = Some(index);
        }
        ui.add_space(6.0);
    }
    if let Some(index) = remove {
        if index < args.len() {
            args.remove(index);
            changed = true;
        }
    }
    if kit::small_button(ui, "own.settings-misc.add_argument", false) {
        args.push(String::new());
        changed = true;
    }
    changed
}

fn normalize_server(draft: &mut AiMcpServer) {
    draft.name = draft.name.trim().to_string();
    draft.command = draft.command.trim().to_string();
    draft.url = draft.url.trim().to_string();
    draft.cwd = draft.cwd.trim().to_string();
    draft.token = draft.token.trim().to_string();
    draft.args = draft
        .args
        .iter()
        .map(|arg| arg.trim().to_string())
        .filter(|arg| !arg.is_empty())
        .collect();
    for row in &mut draft.env {
        row.key = row.key.trim().to_string();
    }
    for row in &mut draft.headers {
        row.key = row.key.trim().to_string();
    }
}

fn clear_probe(draft: &mut AiMcpServer) {
    draft.probe_state = 0;
    draft.probe_text.clear();
}

fn mark_dirty(draft: &mut AiMcpServer, dirty: &mut bool, edited: bool) {
    if edited {
        *dirty = true;
        clear_probe(draft);
    }
}

/// MCP 服务器列表（AI 工具页内小节）。
pub(super) fn servers_section(ui: &mut Ui, extra: &mut AiExtra, changed: &mut bool) {
    kit::section_header(ui, "own.settings-misc.cp_servers");
    if action_button(ui, "own.settings-misc.add_mcp_server", true, true) {
        extra.mcp_draft = Some(AiMcpServer::new_draft());
        extra.mcp_editing = false;
        extra.mcp_submitted = false;
        extra.mcp_dirty = false;
        extra.mcp_risk = None;
        extra.mcp_risk_ack = false;
    }
    ui.add_space(12.0);
    if extra.mcp_servers.is_empty() {
        kit::empty_hint(ui, Icon::Server, "own.settings-misc.no_mcp_servers");
        return;
    }

    let mut open_edit: Option<String> = None;
    let mut request_risk: Option<String> = None;
    {
        let servers = &mut extra.mcp_servers;
        for (index, server) in servers.iter_mut().enumerate() {
            pad_card(ui, 12.0, |ui| {
                let width = ui.available_width();
                let show_error = server.probe_state == 3 && !server.probe_text.is_empty();
                let row_h = if show_error { 64.0 } else { 48.0 };
                let (rect, _) = ui.allocate_exact_size(Vec2::new(width, row_h), Sense::hover());
                // 左侧 40pt 图标块
                let tile = Rect::from_center_size(
                    Pos2::new(rect.left() + 20.0, rect.center().y),
                    Vec2::splat(40.0),
                );
                ui.painter()
                    .rect_filled(tile, 10.0, theme::segmented_track());
                ui.painter().rect_stroke(
                    tile,
                    10.0,
                    Stroke::new(1.0, theme::divider()),
                    StrokeKind::Inside,
                );
                icons::paint(
                    ui,
                    Icon::Server,
                    Rect::from_center_size(tile.center(), Vec2::splat(18.0)),
                    theme::text_muted(),
                );

                // 右侧操作：开关 38 + 齿轮 32
                let switch_rect = Rect::from_center_size(
                    Pos2::new(rect.right() - 19.0, rect.top() + 24.0),
                    Vec2::new(38.0, 22.0),
                );
                let gear_rect = Rect::from_center_size(
                    Pos2::new(switch_rect.left() - 6.0 - 16.0, rect.top() + 24.0),
                    Vec2::splat(32.0),
                );
                let text_left = tile.right() + 10.0;
                let text_right = gear_rect.left() - 8.0;
                let text_w = (text_right - text_left).max(60.0);
                let name = crate::i18n::tr_owned(server.name.trim());
                widgets::paint_truncated(
                    ui,
                    Pos2::new(text_left, rect.top() + 4.0),
                    &name,
                    14.0,
                    theme::text_primary(),
                    text_w,
                );
                let summary = crate::i18n::tr_owned(server.target());
                let summary_color = if show_error {
                    theme::error()
                } else {
                    theme::text_faint()
                };
                widgets::paint_truncated(
                    ui,
                    Pos2::new(text_left, rect.top() + 25.0),
                    &summary,
                    12.0,
                    summary_color,
                    text_w,
                );
                if show_error {
                    widgets::paint_truncated(
                        ui,
                        Pos2::new(text_left, rect.top() + 43.0),
                        &server.probe_text,
                        12.0,
                        theme::error(),
                        text_w,
                    );
                }

                if kit::icon_button(
                    ui,
                    gear_rect,
                    &format!("mcp_server_settings_{index}"),
                    Icon::Settings,
                    theme::text_muted(),
                ) {
                    open_edit = Some(server.name.clone());
                }

                // Android 上本地命令不可启用：不渲染开关（仍可进设置改 URL 或删除）。
                if crate::ai::mcp::stdio_supported() || !server.is_stdio() {
                    let mut on = server.enabled;
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(switch_rect)
                            .layout(Layout::right_to_left(Align::Center)),
                    );
                    let before = on;
                    widgets::switch(&mut child, &mut on);
                    if on != before {
                        if on {
                            if server.is_stdio() {
                                request_risk = Some(server.name.clone());
                            } else {
                                server.enabled = true;
                                *changed = true;
                            }
                        } else {
                            server.enabled = false;
                            *changed = true;
                        }
                    }
                }
            });
            ui.add_space(8.0);
        }
    }
    if let Some(name) = open_edit {
        if let Some(server) = extra.mcp_servers.iter().find(|server| server.name == name) {
            extra.mcp_draft = Some(server.clone());
            extra.mcp_editing = true;
            extra.mcp_submitted = false;
            extra.mcp_dirty = false;
        }
    }
    if let Some(name) = request_risk {
        extra.mcp_risk = Some(McpRiskAction::Enable(name));
        extra.mcp_risk_ack = false;
    }
}

/// 提交当前表单草稿（保存 / 风险确认后调用），并同步密钥文件。
fn commit_draft(
    extra: &mut AiExtra,
    mut draft: AiMcpServer,
    is_editing: bool,
    changed: &mut bool,
    commands: &mut Vec<SettingsCommand>,
) {
    normalize_server(&mut draft);
    let enabled = if is_editing {
        extra
            .mcp_servers
            .iter()
            .find(|server| server.name == draft.name)
            .map(|server| server.enabled)
            .unwrap_or(false)
    } else {
        true
    };
    draft.enabled = enabled;
    if is_editing {
        if let Some(slot) = extra
            .mcp_servers
            .iter_mut()
            .find(|server| server.name == draft.name)
        {
            *slot = draft;
        } else {
            extra.mcp_servers.push(draft);
        }
    } else {
        extra.mcp_servers.push(draft);
    }
    extra.mcp_draft = None;
    extra.mcp_editing = false;
    extra.mcp_submitted = false;
    extra.mcp_dirty = false;
    extra.mcp_risk = None;
    extra.mcp_risk_ack = false;
    *changed = true;
    commands.push(SettingsCommand::AiMcpSyncSecrets);
}

/// MCP 新增 / 编辑表单页（接管 AI 工具页内容；返回时回到工具列表）。
pub(super) fn editor_page(ui: &mut Ui, extra: &mut AiExtra) -> PageOutcome {
    let Some(mut draft) = extra.mcp_draft.take() else {
        return PageOutcome::default();
    };
    let is_editing = extra.mcp_editing;
    let existing_enabled = if is_editing {
        extra
            .mcp_servers
            .iter()
            .find(|server| server.name == draft.name)
            .map(|server| server.enabled)
            .unwrap_or(false)
    } else {
        false
    };
    let taken: Vec<String> = extra
        .mcp_servers
        .iter()
        .filter(|server| !(is_editing && server.name == draft.name))
        .map(|server| server.name.clone())
        .collect();
    let title = if is_editing {
        crate::i18n::tr_fmt("own.ai_settings.edit", &[draft.name.clone()])
    } else {
        crate::i18n::tr_owned("own.settings-misc.add_mcp_server")
    };
    let mut submitted = extra.mcp_submitted;
    let mut dirty = extra.mcp_dirty;
    // Android 只能 URL：从桌面同步过来的本地命令配置，在安卓编辑时自动转成 URL 表单。
    if !crate::ai::mcp::stdio_supported() && draft.is_stdio() {
        draft.transport = "http".to_string();
        dirty = true;
        clear_probe(&mut draft);
    }
    let mut changed = false;
    let mut commands: Vec<SettingsCommand> = Vec::new();
    let mut close_editor = false;
    let mut request_save = false;
    let mut request_risk_save = false;
    let mut request_test = false;
    let mut request_delete = false;

    let back = kit::page_scaffold(ui, &title, |ui| {
        ui.add_space(8.0);
        if is_editing {
            readonly_field(ui, "own.common.name", &draft.name);
        } else {
            let edited = label_field(
                ui,
                "own.common.name",
                "own.settings-misc.for_example_github",
                &mut draft.name,
                false,
            );
            mark_dirty(&mut draft, &mut dirty, edited);
        }
        ui.add_space(8.0);

        if crate::ai::mcp::stdio_supported() {
            let mut transport_index = if draft.is_stdio() { 0 } else { 1 };
            let (lr, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
            widgets::text(
                ui,
                Pos2::new(lr.left(), lr.top()),
                "own.settings-misc.connection",
                12.0,
                theme::text_muted(),
            );
            ui.add_space(4.0);
            if kit::segment_compact(
                ui,
                "mcp_transport",
                &["own.settings-misc.local_command", "URL"],
                &mut transport_index,
            ) {
                draft.transport = if transport_index == 0 {
                    "stdio".to_string()
                } else {
                    "http".to_string()
                };
                dirty = true;
                clear_probe(&mut draft);
            }
            ui.add_space(8.0);
        }

        if draft.is_stdio() {
            let edited = label_field(
                ui,
                "own.settings-misc.launch_command",
                "own.settings-misc.command_or_executable_path",
                &mut draft.command,
                false,
            );
            mark_dirty(&mut draft, &mut dirty, edited);
            ui.add_space(8.0);
            let edited = args_editor(ui, &mut draft.args);
            mark_dirty(&mut draft, &mut dirty, edited);
            ui.add_space(8.0);
            let edited = rows_editor(
                ui,
                "own.settings-misc.environment_variables",
                "own.settings-misc.add_environment_variable",
                &mut draft.env,
                "own.common.name",
                "own.ai_settings.value",
            );
            mark_dirty(&mut draft, &mut dirty, edited);
            ui.add_space(8.0);
            let edited = label_field(
                ui,
                "own.settings-misc.working_directory_optional",
                "own.settings-misc.leave_empty_for_the_current_directory",
                &mut draft.cwd,
                false,
            );
            mark_dirty(&mut draft, &mut dirty, edited);
        } else {
            let edited = label_field(ui, "URL", "https://", &mut draft.url, false);
            mark_dirty(&mut draft, &mut dirty, edited);
            ui.add_space(8.0);

            let mut auth_index = if draft.auth == "token" { 1 } else { 0 };
            let (lr, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
            widgets::text(
                ui,
                Pos2::new(lr.left(), lr.top()),
                "own.settings-misc.authentication",
                12.0,
                theme::text_muted(),
            );
            ui.add_space(4.0);
            if kit::segment_compact(
                ui,
                "mcp_auth",
                &["ArticleNone", "own.settings-misc.bearer_token"],
                &mut auth_index,
            ) {
                draft.auth = if auth_index == 1 {
                    "token".to_string()
                } else {
                    "none".to_string()
                };
                dirty = true;
                clear_probe(&mut draft);
            }
            ui.add_space(8.0);
            if draft.auth == "token" {
                let edited = label_field(
                    ui,
                    "own.settings-misc.token",
                    "Bearer Token",
                    &mut draft.token,
                    true,
                );
                mark_dirty(&mut draft, &mut dirty, edited);
                ui.add_space(8.0);
            }
            let edited = rows_editor(
                ui,
                "own.settings-misc.headers",
                "own.settings-misc.add_header",
                &mut draft.headers,
                "own.common.name",
                "own.ai_settings.value",
            );
            mark_dirty(&mut draft, &mut dirty, edited);
        }
        ui.add_space(12.0);
        if kit::switch_row(
            ui,
            "own.settings-misc.auto_approve",
            Some("own.settings-misc.tool_calls_run_without_confirmation"),
            &mut draft.auto_approve,
        ) {
            dirty = true;
        }

        let problems = crate::ai::mcp::validate_server(&draft, &taken);
        if submitted && !problems.is_empty() {
            ui.add_space(8.0);
            for problem in &problems {
                let text = crate::i18n::tr_owned(problem);
                wrapped(ui, &format!("• {text}"), 13.0, theme::error(), 0.0);
            }
        }

        ui.add_space(16.0);
        if is_editing && !draft.probe_text.is_empty() {
            let color = if draft.probe_state == 3 {
                theme::error()
            } else {
                theme::text_faint()
            };
            let text = draft.probe_text.clone();
            wrapped(ui, &text, 12.0, color, 0.0);
            ui.add_space(8.0);
        }

        let (divider, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(divider, 0.0, theme::divider());
        ui.add_space(12.0);

        ui.horizontal(|ui| {
            if is_editing && action_button(ui, "Delete", false, true) {
                request_delete = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if action_button(ui, "Save", true, true) {
                    let mut candidate = draft.clone();
                    normalize_server(&mut candidate);
                    let problems = crate::ai::mcp::validate_server(&candidate, &taken);
                    if !problems.is_empty() {
                        submitted = true;
                    } else {
                        draft = candidate;
                        submitted = false;
                        if draft.is_stdio() && (!is_editing || existing_enabled) {
                            request_risk_save = true;
                        } else {
                            request_save = true;
                        }
                    }
                }
                if is_editing {
                    let can_test = !dirty && draft.probe_state != 1;
                    let label = if draft.probe_state == 1 {
                        "own.common.testing"
                    } else {
                        "own.common.test"
                    };
                    if action_button(ui, label, false, can_test) {
                        request_test = true;
                    }
                }
            });
        });
        ui.add_space(24.0);
    });

    if back {
        close_editor = true;
    }
    if close_editor {
        extra.mcp_draft = None;
        extra.mcp_editing = false;
        extra.mcp_submitted = false;
        extra.mcp_dirty = false;
        extra.mcp_risk = None;
        extra.mcp_risk_ack = false;
    } else if request_delete {
        extra.mcp_delete = Some(draft.name.clone());
        extra.mcp_draft = Some(draft);
        extra.mcp_editing = is_editing;
        extra.mcp_submitted = submitted;
        extra.mcp_dirty = dirty;
    } else if request_save {
        commit_draft(extra, draft, is_editing, &mut changed, &mut commands);
    } else if request_risk_save {
        extra.mcp_draft = Some(draft);
        extra.mcp_editing = is_editing;
        extra.mcp_submitted = submitted;
        extra.mcp_dirty = dirty;
        extra.mcp_risk = Some(McpRiskAction::Save);
        extra.mcp_risk_ack = false;
    } else {
        if request_test && is_editing {
            commands.push(SettingsCommand::AiTestMcp(draft.name.clone()));
        }
        extra.mcp_draft = Some(draft);
        extra.mcp_editing = is_editing;
        extra.mcp_submitted = submitted;
        extra.mcp_dirty = dirty;
    }

    confirm_modals(ui.ctx(), extra, &mut changed, &mut commands);
    PageOutcome {
        back: false,
        changed,
        commands,
        ..Default::default()
    }
}

/// 本地命令风险确认 + 删除确认（V5：统一走 `settings_kit::modal_dialog`）。
pub(super) fn confirm_modals(
    ctx: &egui::Context,
    extra: &mut AiExtra,
    changed: &mut bool,
    commands: &mut Vec<SettingsCommand>,
) {
    if let Some(action) = extra.mcp_risk.clone() {
        let is_save = matches!(action, McpRiskAction::Save);
        let command = match &action {
            McpRiskAction::Save => extra
                .mcp_draft
                .as_ref()
                .map(|draft| draft.command.trim().to_string())
                .unwrap_or_default(),
            McpRiskAction::Enable(name) => extra
                .mcp_servers
                .iter()
                .find(|server| &server.name == name)
                .map(|server| server.command.trim().to_string())
                .unwrap_or_default(),
        };
        let body = if is_save {
            crate::i18n::tr_named(
                "own.ai_settings.after_saving_command_will_run_locally_with_your_user_permissions",
                &[("command", &command)],
            )
        } else {
            crate::i18n::tr_named(
                "own.ai_settings.when_enabled_command_will_run_on_this_computer_with_your_user_pe",
                &[("command", &command)],
            )
        };
        let confirm_label = if is_save {
            "own.settings-misc.save_and_run"
        } else {
            "own.settings-misc.enable_and_run"
        };
        let acknowledged = std::cell::Cell::new(extra.mcp_risk_ack);
        let outcome = kit::modal_dialog(
            ctx,
            "mcp_local_command_risk",
            "own.settings-misc.run_a_local_command",
            448.0,
            |ui| {
                let body = crate::i18n::tr_owned(&body);
                wrapped(ui, &body, 14.0, theme::text_muted(), 0.0);
                ui.add_space(12.0);
                let mut ack = acknowledged.get();
                if checkbox_line(
                    ui,
                    "own.settings-misc.understand_this_command_runs_with_my_permissions",
                    &mut ack,
                ) {
                    acknowledged.set(ack);
                }
            },
            Some(|ui: &mut Ui| {
                if kit::button_enabled(ui, confirm_label, true, acknowledged.get()) {
                    return ModalChoice::Primary;
                }
                if kit::button(ui, "Cancel", false) {
                    return ModalChoice::Close;
                }
                ModalChoice::None
            }),
        );
        if outcome.primary {
            match action {
                McpRiskAction::Save => {
                    if let Some(draft) = extra.mcp_draft.take() {
                        let is_editing = extra.mcp_editing;
                        commit_draft(extra, draft, is_editing, changed, commands);
                    } else {
                        extra.mcp_risk = None;
                        extra.mcp_risk_ack = false;
                    }
                }
                McpRiskAction::Enable(name) => {
                    if let Some(server) = extra
                        .mcp_servers
                        .iter_mut()
                        .find(|server| server.name == name)
                    {
                        server.enabled = true;
                    }
                    extra.mcp_risk = None;
                    extra.mcp_risk_ack = false;
                    *changed = true;
                }
            }
        } else if outcome.closed {
            extra.mcp_risk = None;
            extra.mcp_risk_ack = false;
        } else {
            extra.mcp_risk_ack = acknowledged.get();
        }
    }

    if let Some(name) = extra.mcp_delete.clone() {
        let title = crate::i18n::tr_named("own.ai_settings.delete_name", &[("name", &name)]);
        let outcome = kit::modal_dialog(
            ctx,
            "mcp_delete_confirm",
            &title,
            448.0,
            |ui| {
                let body = crate::i18n::tr_owned("own.ai_settings.this_will_remove_the_server_and_its_saved_key_from_the_configura");
                wrapped(ui, &body, 14.0, theme::text_muted(), 0.0);
            },
            Some(|ui: &mut Ui| {
                if kit::button_danger(ui, "Delete", true) {
                    return ModalChoice::Primary;
                }
                if kit::button(ui, "Cancel", false) {
                    return ModalChoice::Close;
                }
                ModalChoice::None
            }),
        );
        if outcome.primary {
            extra.mcp_servers.retain(|server| server.name != name);
            if extra
                .mcp_draft
                .as_ref()
                .map(|draft| draft.name == name)
                .unwrap_or(false)
            {
                extra.mcp_draft = None;
                extra.mcp_editing = false;
                extra.mcp_submitted = false;
                extra.mcp_dirty = false;
            }
            extra.mcp_delete = None;
            *changed = true;
            commands.push(SettingsCommand::AiMcpSyncSecrets);
        } else if outcome.closed {
            extra.mcp_delete = None;
        }
    }
}
