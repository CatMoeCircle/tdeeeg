//! AI 工具二级页：工具类型、启用开关与接入弹窗。

use super::types::{
    ai_modal_actions, ai_modal_frame, ai_modal_title, amber_fill, chip_button, chip_width,
    clipped_text, field_rect, inset_panel, pad_card, text_w, wrap_job, wrapped, AMBER, AMBER_SOFT,
    BLUE, BLUE_SOFT,
};
use crate::settings::Settings;
use crate::theme;
use crate::ui::components::settings_kit::{self as kit, PageOutcome};
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsCommand;
use eframe::egui::{self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Ui, Vec2};

const TOOL_KINDS: [&str; 3] = ["own.web.read_ffc1d065", "own.web.write_9e93bdcc", "own.web.local_e8666c37"];

fn kind_colors(kind: usize) -> (Color32, Color32) {
    match kind {
        1 => (AMBER_SOFT, AMBER),
        2 => (BLUE_SOFT, BLUE),
        _ => (theme::segmented_track(), theme::text_muted()),
    }
}

/// 卡片头：等宽名字 + 可换行长说明 + 右侧开关位；返回（行矩形，控件矩形）。
pub(super) fn card_head(
    ui: &mut Ui,
    title: &str,
    desc: &str,
    mono: bool,
    title_size: f32,
) -> (Rect, Rect) {
    let content_w = ui.available_width();
    let toggle_w = 38.0;
    let text_max = (content_w - toggle_w - 10.0).max(80.0);
    let desc_galley = ui
        .painter()
        .layout_job(wrap_job(desc, 12.0, theme::text_muted(), text_max));
    let title_h = title_size + 4.0;
    let row_h = (title_h + 2.0 + desc_galley.size().y).max(44.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(content_w, row_h), Sense::hover());
    let font = if mono {
        FontId::monospace(title_size)
    } else {
        FontId::proportional(title_size)
    };
    clipped_text(
        ui,
        Pos2::new(rect.left(), rect.top()),
        text_max,
        title,
        font,
        theme::text_primary(),
    );
    ui.painter().galley(
        Pos2::new(rect.left(), rect.top() + title_h),
        desc_galley,
        theme::text_muted(),
    );
    let ctrl = Rect::from_min_size(
        Pos2::new(rect.right() - toggle_w, rect.top() + 4.0),
        Vec2::new(toggle_w, 22.0),
    );
    (rect, ctrl)
}

/// 竖排字段。
fn stacked_field(ui: &mut Ui, label: &str, hint: &str, value: &mut String, secret: bool) -> bool {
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
    field_rect(ui, fr, hint, value, secret, 13.5)
}

// ═══════════════════════════════════════════════════════════
// AI 工具
// ═══════════════════════════════════════════════════════════

pub fn ai_tools_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut note: Option<String> = None;
    let mut commands: Vec<SettingsCommand> = Vec::new();
    settings.ai_extra.ensure_defaults();
    if settings.ai_extra.mcp_draft.is_some() {
        return super::mcp::editor_page(ui, &mut settings.ai_extra);
    }
    let extra = &mut settings.ai_extra;

    out.back = kit::page_scaffold(ui, "PremiumPreviewAIEditor", |ui| {
        ui.add_space(8.0);

        // ── 搜索工具：接口地址 / 模型 / Key 都可以单独配 ──
        kit::section_header(ui, "own.web.search_tool_307c22c9");
        pad_card(ui, 16.0, |ui| {
            let desc = "own.web.search_the_public_web_leave_the_en_e4ee7ad5";
            let (_head, ctrl) = card_head(ui, "web_search", desc, true, 13.5);
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(ctrl)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            let before = extra.search_enabled;
            widgets::switch(&mut child, &mut extra.search_enabled);
            if extra.search_enabled != before {
                changed = true;
            }
            if extra.search_enabled {
                ui.add_space(12.0);
                if stacked_field(
                    ui,
                    "own.web.endpoint_29f5babe",
                    "own.web.empty_current_ai_provider_s_endpoi_8a0bd95e",
                    &mut extra.search_endpoint,
                    false,
                ) {
                    changed = true;
                }
                ui.add_space(8.0);
                if stacked_field(
                    ui,
                    "own.web.search_model_df558627",
                    "own.web.empty_the_model_used_in_this_conve_13ba3f59",
                    &mut extra.search_model,
                    false,
                ) {
                    changed = true;
                }
                ui.add_space(8.0);
                // API Key + 保存
                let (lr, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
                widgets::text(
                    ui,
                    Pos2::new(lr.left(), lr.top()),
                    "API Key",
                    12.0,
                    theme::text_muted(),
                );
                ui.add_space(4.0);
                let (row, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
                let save_w = chip_width(ui, "Save");
                let key_hint = if extra.search_key_saved {
                    crate::i18n::tr_owned("own.web.saved_save_empty_to_clear_3f2ebe61")
                } else {
                    crate::i18n::tr_owned("own.web.empty_current_ai_provider_s_key_338c162e")
                };
                let field =
                    Rect::from_min_size(row.min, Vec2::new(row.width() - save_w - 8.0, 36.0));
                if field_rect(
                    ui,
                    field,
                    &key_hint,
                    &mut extra.search_key_draft,
                    true,
                    13.5,
                ) {
                    changed = true;
                }
                let save_rect = Rect::from_min_size(
                    Pos2::new(row.right() - save_w, row.top()),
                    Vec2::new(save_w, 36.0),
                );
                if chip_button(
                    ui,
                    save_rect,
                    "Save",
                    1,
                    true,
                    ui.scope_id().with("ai_search_key_save"),
                ) {
                    #[cfg(feature = "demo")]
                    {
                        extra.search_key_saved = !extra.search_key_draft.trim().is_empty();
                        extra.search_key_draft.clear();
                        note = Some(if extra.search_key_saved {
                            "已保存搜索 API Key（demo）".to_owned()
                        } else {
                            "已清除搜索 API Key（demo）".to_owned()
                        });
                        changed = true;
                    }
                    #[cfg(not(feature = "demo"))]
                    {
                        let key = extra.search_key_draft.trim().to_string();
                        commands.push(SettingsCommand::AiSaveSearchKey(key));
                        extra.search_key_draft.clear();
                        extra.search_key_saved = true;
                        changed = true;
                    }
                }
                ui.add_space(8.0);
                wrapped(
                    ui,
                    "接入后搜索默认走「接口地址/responses」的 web_search 工具；搜索 Key 保存在数据目录 ai/secrets.json（不进 settings.json、不随导出泄露）。",
                    12.0,
                    theme::text_faint(),
                    0.0,
                );
            }
        });
        ui.add_space(32.0);

        // ── MCP 服务器：自定义服务器列表 + 添加 / 编辑 ──
        super::mcp::servers_section(ui, extra, &mut changed);
        ui.add_space(32.0);

        // ── 技能 Markdown：扫描 <数据目录>/skills；列表里可逐个停用 ──
        super::skills::skills_section(ui, extra, &mut changed, &mut commands);
        ui.add_space(32.0);

        // ── 工具清单：开关；写类工具可以跳过审核（开启前先确认风险）──
        kit::section_header(ui, "own.web.tools_81341e87");
        wrapped(
            ui,
            "own.web.disabled_tools_are_not_sent_to_the_eaa40d30",
            12.0,
            theme::text_faint(),
            0.0,
        );
        ui.add_space(12.0);
        if extra.tools.is_empty() {
            wrapped(
                ui,
                "工具清单未初始化：打开一次 AI 设置页后会从运行时注册表填充。",
                12.0,
                theme::text_faint(),
                0.0,
            );
        }

        for i in 0..extra.tools.len() {
            if extra.tools[i].name == "web_search" {
                continue;
            }
            pad_card(ui, 12.0, |ui| {
                let t = &mut extra.tools[i];
                let (head, ctrl) = card_head(ui, &t.name, &t.desc, true, 13.5);
                let (bg, fg) = kind_colors(t.kind);
                let name_w = text_w(ui, &t.name, FontId::monospace(13.5));
                let tag_label = TOOL_KINDS.get(t.kind).copied().unwrap_or("own.web.read_ffc1d065");
                kit::tag(
                    ui,
                    Pos2::new(head.left() + name_w + 8.0, head.top() + 3.0),
                    tag_label,
                    bg,
                    fg,
                );
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(ctrl)
                        .layout(Layout::right_to_left(Align::Center)),
                );
                let before = t.enabled;
                widgets::switch(&mut child, &mut t.enabled);
                if t.enabled != before {
                    changed = true;
                }
                if t.needs_approval && t.enabled {
                    ui.add_space(8.0);
                    inset_panel(ui, amber_fill(), |ui| {
                        let mut skip = t.skip_approval;
                        if kit::switch_row(
                            ui,
                            "own.web.skip_approval_53b5de93",
                            Some("own.web.no_confirmation_card_the_ai_execut_80465337"),
                            &mut skip,
                        ) {
                            if skip {
                                extra.skip_confirm = Some(i);
                            } else {
                                t.skip_approval = false;
                                changed = true;
                            }
                        }
                    });
                }
            });
            ui.add_space(8.0);
        }
        ui.add_space(24.0);
    });

    // ── 跳过审核风险确认──
    if let Some(i) = extra.skip_confirm {
        if i < extra.tools.len() {
            let name = extra.tools[i].name.clone();
            let mut close = false;
            let mut confirm = false;
            let modal = egui::Modal::new(egui::Id::unique("ai_skip_approval_modal"))
                .frame(ai_modal_frame())
                .show(ui.ctx(), |ui| {
                    ui.set_width(360.0);
                    ai_modal_title(ui, "own.web.skip_approval_for_this_tool_76d390ce");
                    wrapped(
                        ui,
                        &format!("开启后「{name}」被调用时不再弹确认卡片，AI 会在没有你确认的情况下直接执行。只在完全信任当前模型和供应商时开启。"),
                        14.0,
                        theme::text_muted(),
                        0.0,
                    );
                    let (sec, pri) = ai_modal_actions(ui, "own.web.enable_anyway_1016fbf3", "Cancel");
                    if sec {
                        close = true;
                    }
                    if pri {
                        confirm = true;
                    }
                });
            if modal.should_close() {
                close = true;
            }
            if confirm {
                extra.tools[i].skip_approval = true;
                note = Some(format!(
                    "已保存「{name}」的跳过审核偏好：写操作将不再弹审核卡片"
                ));
                changed = true;
                close = true;
            }
            if close {
                extra.skip_confirm = None;
            }
        } else {
            extra.skip_confirm = None;
        }
    }

    super::mcp::confirm_modals(ui.ctx(), extra, &mut changed, &mut commands);

    out.commands = commands;
    out.changed = changed;
    out.note = note;
    out
}
