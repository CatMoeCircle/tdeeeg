//! 开发者选项页：发送 TDLib 方法、日志、Toast 预览、恢复 AI 预设、本地配置文件
//! 导入导出、翻译门控测试、Option 状态。

use crate::settings::net::DevLangResult;
use crate::settings::{persist, Settings};
use crate::theme;
use crate::ui::components::settings_kit::{self as kit, PageOutcome};
use crate::ui::components::toast;
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsPage;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Sense, Stroke, StrokeKind,
    Ui, Vec2,
};

use super::common::{
    card_soft_fill, ensure_seeded, inline_label, paragraph, section_sep, soft, RED,
};
use super::dev_kit::{
    dev_heading, dev_option_row, dev_update_row, input_with_button, lang_result_card, pill_inline,
    text_area, SUCCESS, WARNING,
};
use super::translate::effective_target;

pub fn developer_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    ensure_seeded(settings);
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut note: Option<String> = None;
    let mut commands = Vec::new();

    // H9：整页不查翻译表——这里所有 kit 控件传的都是硬编码中文，原样显示即可。
    out.back = kit::page_scaffold(ui, "own.common.developer_options", |ui| {
        #[cfg(debug_assertions)]
        crate::i18n::without_translation(|| {
            // ── 发送 TDLib 方法 ──
            dev_heading(ui, "own.common.send_tdlib_method");
            paragraph(
            ui,
            "粘贴 JSON 请求（如 {\"_\":\"getMe\"}），或直接输入方法名（如 getMe），结果会打印到控制台。调试时请谨慎操作。",
            12.0,
            theme::text_muted(),
        );
            ui.add_space(8.0);
            if input_with_button(
                ui,
                "{\"_\":\"getMe\"}",
                &mut settings.net_extra.dev_tdlib_input,
                "WalletSend",
                true,
            ) {
                let req = settings.net_extra.dev_tdlib_input.trim().to_owned();
                if req.is_empty() {
                    note = Some("请输入要发送的 TDLib 方法".to_owned());
                } else {
                    let request = if req.starts_with('{') {
                        serde_json::from_str::<serde_json::Value>(&req)
                            .map_err(|error| format!("TDLib 请求 JSON 无效：{error}"))
                    } else {
                        Ok(serde_json::json!({ "@type": req }))
                    };
                    match request {
                        Ok(mut value) => {
                            let object = value
                                .as_object_mut()
                                .ok_or_else(|| "TDLib 请求必须是 JSON 对象".to_owned());
                            match object {
                                Ok(object) => {
                                    if !object.contains_key("@type") {
                                        if let Some(name) = object.remove("_") {
                                            object.insert("@type".to_owned(), name);
                                        }
                                    }
                                    if value
                                        .get("@type")
                                        .and_then(serde_json::Value::as_str)
                                        .unwrap_or_default()
                                        .is_empty()
                                    {
                                        note = Some("TDLib 请求缺少 @type 方法名".to_owned());
                                    } else {
                                        commands.push(kit::SettingsCommand::SendRaw(value));
                                        settings.net_extra.dev_tdlib_result =
                                            Some("请求已提交，等待 TDLib 响应…".to_owned());
                                        note = Some("正在发送 TDLib 方法…".to_owned());
                                    }
                                }
                                Err(error) => note = Some(error),
                            }
                        }
                        Err(error) => note = Some(error),
                    }
                }
            }
            if let Some(result) = settings.net_extra.dev_tdlib_result.clone() {
                ui.add_space(12.0);
                let width = ui.available_width();
                egui::Frame::new()
                    .fill(theme::segmented_track())
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(width - 20.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&result)
                                    .monospace()
                                    .size(11.0)
                                    .color(SUCCESS),
                            )
                            .wrap(),
                        );
                    });
            }
            section_sep(ui);

            // ── 文案（文案直接硬编码：开发者选项不接翻译键，见 H9）──
            dev_heading(ui, "文案");
            if kit::switch_card(
            ui,
            "标记未接翻译键的文案",
            "红 = 源码硬编码（完全没走翻译）；黄 = 走了翻译但不是 TDLib 官方 key。右下角有汇总面板",
            &mut settings.net_extra.dev_i18n_marker,
            Vec2::new(36.0, 20.0),
        ) {
            changed = true;
        }
            if settings.net_extra.dev_i18n_marker {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if kit::small_button(ui, "清空标记", false) {
                        crate::i18n::debug::clear();
                    }
                });
            }
            section_sep(ui);

            // ── 右键菜单 ──
            dev_heading(ui, "own.common.context_menu");
            if kit::switch_card(
            ui,
            "显示「复制 JSON」调试项",
            "在会话列表 / 消息 / 资料页右键菜单里加入复制 TDLib 原始对象的条目（getChat / getUser / getSupergroup / getMessage…）",
            &mut settings.net_extra.dev_copy_json,
            Vec2::new(36.0, 20.0),
        ) {
            changed = true;
        }
            section_sep(ui);

            // ── 日志 ──
            dev_heading(ui, "own.common.logs");
            if kit::switch_card(
                ui,
                "own.common.print_updates_to_console",
                "own.common.log_updates_to_the_console_and_show_recent_tdlib_update_entries",
                &mut settings.net_extra.dev_log_updates,
                Vec2::new(36.0, 20.0),
            ) {
                changed = true;
            }
            if settings.net_extra.dev_log_updates {
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    widgets::text(
                        ui,
                        Pos2::new(ui.cursor().min.x, ui.cursor().min.y + 4.0),
                        &format!(
                            "最近 {} 条（最多保留 200 条，最新在上）",
                            settings.net_extra.dev_updates.len()
                        ),
                        12.0,
                        theme::text_muted(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if kit::small_button(ui, "Clear", false) {
                            settings.net_extra.dev_updates.clear();
                        }
                    });
                });
                ui.add_space(8.0);
                if settings.net_extra.dev_updates.is_empty() {
                    let (rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 60.0), Sense::hover());
                    ui.painter().rect_stroke(
                        rect,
                        8.0,
                        Stroke::new(1.0, theme::divider()),
                        StrokeKind::Inside,
                    );
                    let g = ui.painter().layout_no_wrap(
                        "own.common.waiting_for_update_events_they_appear_after_interacting_with_tel".to_owned(),
                        FontId::proportional(12.0),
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
                    let width = ui.available_width();
                    egui::Frame::new()
                        .fill(card_soft_fill())
                        .corner_radius(CornerRadius::same(8))
                        .stroke(Stroke::new(1.0, theme::divider()))
                        .show(ui, |ui| {
                            ui.set_width(width);
                            let scroll_salt = "developer_updates_scroll";
                            crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
                            crate::ui::components::touch_scroll::vertical(scroll_salt)
                                .max_height(384.0)
                                .show(ui, |ui| {
                                    for i in 0..settings.net_extra.dev_updates.len() {
                                        if i > 0 {
                                            kit::divider(ui);
                                        }
                                        let u = settings.net_extra.dev_updates[i].clone();
                                        if dev_update_row(ui, &u) {
                                            ui.ctx().copy_text(u.raw.clone());
                                            note = Some(format!("已复制 {} 原始 JSON", u.kind));
                                        }
                                    }
                                });
                        });
                }
            }
            section_sep(ui);

            // ── Toast（预览）──
            dev_heading(ui, "own.common.toast_preview");
            paragraph(
                ui,
                "own.common.all_toast_success_error_warning_info_go_through_the_swipetoast_c",
                12.0,
                theme::text_muted(),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                inline_label(ui, "own.common.position", 12.0, theme::text_muted());
                ui.add_space(6.0);
                let opts: Vec<(&str, bool)> =
                    toast::PLACEMENTS.iter().map(|p| (*p, true)).collect();
                let cur = toast::placement_index().min(toast::PLACEMENTS.len() - 1);
                if let Some(i) = kit::select_gray(ui, "dev_toast_pos", 150.0, &opts, Some(cur)) {
                    toast::set_placement(i);
                }
                ui.add_space(16.0);
                inline_label(ui, "own.common.auto_close", 12.0, theme::text_muted());
                ui.add_space(6.0);
                let mut ms = toast::duration_ms().min(u32::MAX as u64) as u32;
                if kit::number_field(ui, &mut ms, 112.0, 500.0) {
                    toast::set_duration_ms(ms as u64);
                }
                ui.add_space(6.0);
                inline_label(ui, "ms（0 = 不自动关闭）", 12.0, theme::text_faint());
            });
            ui.add_space(12.0);
            paragraph(
                ui,
                "own.common.fire_a_real_toast",
                12.0,
                theme::text_muted(),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for (label, color) in [
                    ("success", SUCCESS),
                    ("error", RED),
                    ("warning", WARNING),
                    ("info", theme::brand()),
                ] {
                    let g = ui.painter().layout_no_wrap(
                        label.to_owned(),
                        FontId::proportional(12.0),
                        Color32::WHITE,
                    );
                    let w = g.size().x + 24.0;
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::click());
                    let fill = if resp.hovered() {
                        theme::blend(color, Color32::WHITE, 0.12)
                    } else {
                        color
                    };
                    ui.painter().rect_filled(rect, 8.0, fill);
                    ui.painter().galley(
                        Pos2::new(
                            rect.center().x - g.size().x * 0.5,
                            rect.center().y - g.size().y * 0.5,
                        ),
                        g,
                        Color32::WHITE,
                    );
                    if resp.clicked() {
                        let sample =
                            "own.common.toast_preview_hover_to_pause_swipe_down_to_dismiss";
                        match label {
                            "success" => toast::success(sample),
                            "error" => toast::error(sample),
                            "warning" => toast::warning(sample),
                            _ => toast::info(sample),
                        }
                    }
                    ui.add_space(4.0);
                }
            });
            section_sep(ui);

            // ── 恢复 AI 预设 ──
            dev_heading(ui, "恢复 AI 预设");
            paragraph(
            ui,
            "清空「被删除的预设」名单，让 AI 设置中被删除的预设（DeepSeek / OpenAI / Claude 等）重新显示。",
            12.0,
            theme::text_muted(),
        );
            ui.add_space(12.0);
            if cfg!(feature = "demo") {
                if kit::button(ui, "own.common.restore_all", false) {
                    settings.ai_extra.initialized = false;
                    note = Some("已恢复 AI 演示预设".to_owned());
                }
            } else {
                paragraph(
                    ui,
                    "生产构建不内置 AI 预设；已配置的本地供应商会保留。",
                    12.0,
                    theme::text_muted(),
                );
            }
            section_sep(ui);

            // ── 本地配置文件（持久化 / 备份）──
            dev_heading(ui, "本地配置文件");
            paragraph(
            ui,
            "设置保存在本机 JSON 文件里：修改后约 1 秒自动保存，重启自动恢复。导出可做备份 / 换机迁移；导入会整体覆盖当前设置。API Key、验证密码等敏感项不写入文件。",
            12.0,
            theme::text_muted(),
        );
            ui.add_space(12.0);

            let config = persist::status();
            let width = ui.available_width();
            egui::Frame::new()
                .fill(card_soft_fill())
                .corner_radius(CornerRadius::same(8))
                .stroke(Stroke::new(1.0, theme::divider()))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width(width - 20.0);
                    ui.horizontal(|ui| {
                        inline_label(ui, "配置文件", 12.0, theme::text_muted());
                        ui.add_space(8.0);
                        if kit::small_button(ui, "复制路径", false) {
                            ui.ctx().copy_text(config.path.display().to_string());
                            note = Some("已复制配置文件路径".to_owned());
                        }
                        if kit::small_button(ui, "打开所在文件夹", false) {
                            match persist::reveal(&config.path) {
                                Ok(()) => note = Some("已在文件管理器中打开配置目录".to_owned()),
                                Err(e) => note = Some(e),
                            }
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let text = if config.readonly {
                                "调试覆盖中，本次不写盘".to_owned()
                            } else if config.last_saved.is_none() && config.exists {
                                "已载入磁盘配置".to_owned()
                            } else {
                                persist::last_saved_label(config.last_saved)
                            };
                            inline_label(ui, &text, 11.0, theme::text_faint());
                        });
                    });
                    ui.add_space(6.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(config.path.display().to_string())
                                .monospace()
                                .size(11.0)
                                .color(theme::text_primary()),
                        )
                        .wrap(),
                    );
                    ui.add_space(4.0);
                    let meta = if config.exists {
                        format!(
                            "{} KB · schema v{} · 自动保存",
                            (config.size + 1023) / 1024,
                            persist::SCHEMA_VERSION
                        )
                    } else {
                        format!(
                            "文件尚未创建 · schema v{} · 首次改动后自动创建",
                            persist::SCHEMA_VERSION
                        )
                    };
                    inline_label(ui, &meta, 11.0, theme::text_faint());
                });
            if let Some(load_note) = &config.load_note {
                ui.add_space(8.0);
                paragraph(ui, load_note, 11.0, WARNING);
            }
            if let Some(err) = &config.last_error {
                ui.add_space(8.0);
                paragraph(ui, &format!("上次保存失败：{err}"), 11.0, RED);
            }
            ui.add_space(12.0);
            // 配置导入 / 导出走桌面文件对话框（Android 没有保存对话框与 JSON 选择回传）。
            #[cfg(not(target_os = "android"))]
            ui.horizontal(|ui| {
                if kit::button(ui, "导出配置文件…", false) {
                    if let Some(path) = crate::filedlg::FileDialog::new(
                        crate::filedlg::PickPurpose::SettingsImportConfig,
                    )
                    .set_title("导出配置")
                    .set_file_name("tdeeeg-settings.json")
                    .add_filter("JSON", &["json"])
                    .save_file()
                    {
                        match persist::export_to(settings, &path) {
                            Ok(()) => {
                                note = Some(format!("已导出配置到 {}", path.display()));
                                toast::success("配置已导出");
                            }
                            Err(e) => {
                                note = Some(format!("导出失败：{e}"));
                                toast::error(&format!("导出失败：{e}"));
                            }
                        }
                    }
                }
                ui.add_space(8.0);
                if kit::button(ui, "导入配置文件…", false) {
                    if let crate::filedlg::PickFile::Picked(path) = crate::filedlg::FileDialog::new(
                        crate::filedlg::PickPurpose::SettingsImportConfig,
                    )
                    .set_title("导入配置")
                    .add_filter("JSON", &["json"])
                    .pick_file()
                    {
                        match persist::import_from(&path) {
                            Ok(imported) => {
                                *settings = imported;
                                changed = true;
                                note = Some(format!("已导入配置：{}", path.display()));
                                toast::success("配置已导入并应用");
                            }
                            Err(e) => {
                                note = Some(format!("导入失败：{e}"));
                                toast::error(&format!("导入失败：{e}"));
                            }
                        }
                    }
                }
            });
            section_sep(ui);

            // ── 翻译门控测试 ──
            dev_heading(ui, "own.common.translate_gate_test");
            paragraph(
                ui,
                "输入文本，返回语言识别与「是否应翻译」检查结果（本地模型，不发起网络请求）。",
                12.0,
                theme::text_muted(),
            );
            ui.add_space(12.0);
            if text_area(
                ui,
                "own.common.paste_or_type_text_to_check",
                &mut settings.net_extra.dev_lang_test,
                3,
            ) {
                changed = true;
            }
            let (eff_label, eff_code) = effective_target(settings);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                pill_inline(ui, &format!("目标语言：{} ({})", eff_label, eff_code));
                ui.add_space(4.0);
                let excluded = crate::translate::excluded_language_codes(
                    &settings.net_extra.do_not_translate,
                    &settings.translate.do_not_translate_codes,
                );
                let do_not = if excluded.is_empty() {
                    "—".to_owned()
                } else {
                    excluded.iter().cloned().collect::<Vec<_>>().join("、")
                };
                pill_inline(ui, &format!("排除语言：{}", do_not));
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if kit::button(ui, "own.common.check", true) {
                    let text = settings.net_extra.dev_lang_test.trim().to_owned();
                    if text.is_empty() {
                        note = Some("请输入待检测文本".to_owned());
                    } else {
                        let do_not = crate::translate::excluded_language_codes(
                            &settings.net_extra.do_not_translate,
                            &settings.translate.do_not_translate_codes,
                        );
                        let (_, target_code) = effective_target(settings);
                        let result = match crate::translate::lang_detect::decide_should_translate(
                            &text,
                            target_code,
                            &do_not,
                            None,
                        ) {
                            Ok(dec) => {
                                let candidates =
                                    crate::translate::lang_detect::detect_languages(&text, 4)
                                        .unwrap_or_default()
                                        .into_iter()
                                        .map(|d| (d.language, d.confidence))
                                        .collect();
                                DevLangResult {
                                    should_translate: dec.should_translate,
                                    reason: dec.reason,
                                    detected_language: dec.detected_language,
                                    confidence: dec.confidence,
                                    candidates,
                                    error: String::new(),
                                }
                            }
                            Err(e) => DevLangResult {
                                error: e,
                                ..Default::default()
                            },
                        };
                        settings.net_extra.dev_lang_result = Some(result);
                    }
                }
                if kit::button(ui, "Clear", false) {
                    settings.net_extra.dev_lang_test.clear();
                    settings.net_extra.dev_lang_result = None;
                }
            });
            if let Some(result) = settings.net_extra.dev_lang_result.clone() {
                ui.add_space(16.0);
                lang_result_card(ui, &result);
            }
            section_sep(ui);

            // ── Option 状态（下面接多进程 IPC 区块，两段之间用分隔线隔开）──
            ui.horizontal(|ui| {
                inline_label(ui, "own.common.option_status", 14.0, theme::text_primary());
                ui.add_space(8.0);
                let g = ui.painter().layout_no_wrap(
                    "own.common.live".to_owned(),
                    FontId::proportional(10.0),
                    SUCCESS,
                );
                let w = g.size().x + 12.0;
                let (brect, _) = ui.allocate_exact_size(Vec2::new(w, 18.0), Sense::hover());
                ui.painter().rect_filled(
                    brect,
                    9.0,
                    soft(SUCCESS, if theme::is_dark() { 40 } else { 28 }),
                );
                ui.painter().galley(
                    Pos2::new(brect.left() + 6.0, brect.center().y - g.size().y * 0.5),
                    g,
                    SUCCESS,
                );
                ui.add_space(4.0);
                inline_label(
                    ui,
                    &settings.net_extra.dev_options.len().to_string(),
                    10.5,
                    theme::text_faint(),
                );
            });
            ui.add_space(4.0);
            paragraph(
                ui,
                "own.common.options_from_the_tdlib_cache_updateoption_pushes_merge_into_this",
                12.0,
                theme::text_muted(),
            );
            paragraph(
                ui,
                "选项说明来自官方 TDLib options 文档，仅展示、不提供修改。",
                11.0,
                theme::text_faint(),
            );
            ui.add_space(12.0);
            if kit::button(ui, "own.common.reload_from_cache", false) {
                commands.push(kit::SettingsCommand::RefreshPage(SettingsPage::Developer));
                note = Some("正在刷新 TDLib Options…".to_owned());
            }
            ui.add_space(12.0);
            if settings.net_extra.dev_options.is_empty() {
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 60.0), Sense::hover());
                ui.painter().rect_stroke(
                    rect,
                    8.0,
                    Stroke::new(1.0, theme::divider()),
                    StrokeKind::Inside,
                );
                let g = ui.painter().layout_no_wrap(
                    "own.common.no_cached_options_yet_they_appear_as_you_interact_with_telegram"
                        .to_owned(),
                    FontId::proportional(12.0),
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
                let width = ui.available_width();
                egui::Frame::new()
                    .fill(card_soft_fill())
                    .corner_radius(CornerRadius::same(8))
                    .stroke(Stroke::new(1.0, theme::divider()))
                    .show(ui, |ui| {
                        ui.set_width(width);
                        for i in 0..settings.net_extra.dev_options.len() {
                            if i > 0 {
                                kit::divider(ui);
                            }
                            let (name, value) = settings.net_extra.dev_options[i].clone();
                            dev_option_row(ui, &name, &value);
                        }
                    });
            }
            section_sep(ui);

            // ── 多进程 IPC（只读状态；每帧重算字符串，不加轮询线程）──
            kit::section_header(ui, "多进程 IPC");
            paragraph(
                ui,
                "UI 进程与 core 进程之间的 IPC 连接状态，只读展示；每帧重算，不做轮询。",
                12.0,
                theme::text_muted(),
            );
            ui.add_space(12.0);
            #[cfg(feature = "dual-process")]
            {
                match crate::ipc::shared_status_line() {
                    Some(status) => {
                        kit::card(ui, |ui| {
                            egui::Frame::new()
                                .inner_margin(Margin::same(16))
                                .show(ui, |ui| {
                                    for line in
                                        status.lines().filter(|line| !line.trim().is_empty())
                                    {
                                        paragraph(ui, line, 12.0, theme::text_primary());
                                    }
                                });
                        });
                    }
                    None => {
                        kit::card(ui, |ui| {
                            egui::Frame::new()
                                .inner_margin(Margin::same(16))
                                .show(ui, |ui| {
                                    paragraph(
                                        ui,
                                        "core 未启动（惰性启动）",
                                        12.0,
                                        theme::text_muted(),
                                    );
                                });
                        });
                    }
                }
                ui.add_space(12.0);
                paragraph(
                    ui,
                    "默认回退：启动参数 --in-process，或缺失 core 二进制时，自动回退到同进程模式。",
                    11.0,
                    theme::text_faint(),
                );
            }
            #[cfg(not(feature = "dual-process"))]
            {
                paragraph(
                    ui,
                    "同进程模式（未启用 dual-process 构建）",
                    12.0,
                    theme::text_muted(),
                );
            }
        });
    });

    out.changed = changed;
    out.note = note;
    out.commands = commands;
    out
}
