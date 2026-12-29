//! 翻译页：显示方式、基础行为、不翻译的语言、翻译提供方与整页渲染。

use crate::settings::net::NetExtra;
use crate::settings::{Settings, LANGUAGES};
use crate::theme;
use crate::ui::components::icons::Icon;
use crate::ui::components::settings_kit::{self as kit, PageOutcome};
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsPage;
use eframe::egui::{self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Ui, Vec2};

use super::common::{
    block_gap, card_frame, chips_remove, ensure_seeded, field_label, mode_card, paragraph,
    section_label_desc, soft, soft_circle, target_lang_code, AMBER, CYAN, GREEN, PURPLE,
};

// ── 翻译 ───────────────────────────────────────────────────

/// 目标语言（0 = 跟随语言包，1..=12 对应NetExtra::target_langs）。
pub(super) fn effective_target(settings: &Settings) -> (String, &'static str) {
    let t = settings.translate.target.min(12);
    if t == 0 {
        let idx = settings.language.index.min(LANGUAGES.len() - 1);
        let (label, code) = LANGUAGES[idx];
        (label.to_owned(), code)
    } else {
        let i = t - 1;
        (
            NetExtra::target_langs()
                .get(i)
                .copied()
                .unwrap_or("简体中文")
                .to_owned(),
            target_lang_code(i),
        )
    }
}

/// 已配置（有 API Key）的 AI 供应商下标。
fn ready_ai_providers(settings: &Settings) -> Vec<usize> {
    settings
        .ai_extra
        .providers
        .iter()
        .enumerate()
        .filter(|(_, p)| p.has_key())
        .map(|(i, _)| i)
        .collect()
}

/// 文字链接。
fn text_link(ui: &mut Ui, label: &str) -> bool {
    let g = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned(label),
        FontId::proportional(12.0),
        theme::brand(),
    );
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 2.0, 20.0), Sense::click());
    let color = if resp.hovered() {
        theme::blend(theme::brand(), Color32::WHITE, 0.2)
    } else {
        theme::brand()
    };
    ui.painter().galley(
        Pos2::new(rect.left(), rect.center().y - g.size().y * 0.5),
        g,
        color,
    );
    resp.clicked()
}

/// 两列表单（高度可变）：AI 翻译的供应商 / 模型下拉。
fn fields_two_h(
    ui: &mut Ui,
    gap: f32,
    left_w: Option<f32>,
    height: f32,
    left: impl FnOnce(&mut Ui),
    right: impl FnOnce(&mut Ui),
) {
    let width = ui.available_width();
    let l = left_w.unwrap_or((width - gap) * 0.5).min(width - 40.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let lrect = Rect::from_min_size(rect.min, Vec2::new(l, height));
    let rrect = Rect::from_min_size(
        Pos2::new(rect.left() + l + gap, rect.top()),
        Vec2::new((width - l - gap).max(40.0), height),
    );
    {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(lrect)
                .layout(Layout::top_down(Align::Min)),
        );
        left(&mut child);
    }
    {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rrect)
                .layout(Layout::top_down(Align::Min)),
        );
        right(&mut child);
    }
}

/// 提供方卡片头部：36px 圆标 + 标题（可带「未配置」角标）+ 说明 + 右侧「使用中」。
fn provider_header(
    ui: &mut Ui,
    icon: Icon,
    color: Color32,
    title: &str,
    desc: &str,
    badge: Option<&str>,
    in_use: bool,
) {
    let width = ui.available_width();
    // 左 36 图标（18 + 36 + 12 间距 = 66）；「使用中」占 60。说明文字按可用宽度自动换行。
    let text_max = (width - 66.0 - if in_use { 70.0 } else { 12.0 }).max(60.0);
    let desc_g = widgets::wrap_galley(ui, desc, 12.0, theme::text_faint(), text_max);
    let title_h = 20.0_f32;
    let text_h = title_h + 2.0 + desc_g.size().y;
    let height = (text_h + 14.0).max(40.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let icon_center = Pos2::new(rect.left() + 18.0, rect.center().y);
    soft_circle(ui, icon_center, 36.0, icon, color);
    let x = icon_center.x + 18.0 + 12.0;
    let top = rect.center().y - text_h * 0.5;
    let title = crate::i18n::tr_owned(title);
    let tg = ui
        .painter()
        .layout_no_wrap(title, FontId::proportional(14.0), theme::text_primary());
    let title_w = tg.size().x;
    ui.painter()
        .galley(Pos2::new(x, top), tg, theme::text_primary());
    if let Some(badge) = badge {
        kit::tag(
            ui,
            Pos2::new(x + title_w + 6.0, top),
            badge,
            soft(AMBER, if theme::is_dark() { 44 } else { 32 }),
            AMBER,
        );
    }
    widgets::paint_wrapped(
        ui,
        Pos2::new(x, top + title_h + 2.0),
        &desc_g,
        theme::text_faint(),
    );
    if in_use {
        let g = ui.painter().layout_no_wrap(
            crate::i18n::tr_owned("own.common.in_use"),
            FontId::proportional(11.0),
            theme::brand(),
        );
        ui.painter().galley(
            Pos2::new(
                rect.right() - g.size().x,
                rect.center().y - g.size().y * 0.5,
            ),
            g,
            theme::brand(),
        );
    }
}

pub fn translate_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    ensure_seeded(settings);
    // 截图调试：预置一个「已隐藏聊天翻译栏」条目，方便验收设置页恢复入口。
    #[cfg(debug_assertions)]
    if std::env::var_os("TD_TRANSLATE_HIDDEN_DEMO").is_some()
        && settings.translate.chat_bar_hidden.is_empty()
    {
        settings.translate.chat_bar_hidden.insert(1002, true);
    }
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut note: Option<String> = None;
    let mut open: Option<SettingsPage> = None;

    out.back = kit::page_scaffold(ui, "TranslateMessages", |ui| {
        // ── 显示方式 ──
        section_label_desc(
            ui,
            "own.common.display",
            "own.common.how_single_message_translations_are_shown",
        );
        let mode = settings.translate.mode.min(2);
        let mut pick_mode: Option<usize> = None;
        if mode_card(
            ui,
            Icon::Languages,
            theme::brand(),
            "own.common.popup",
            "own.common.right_click_translate_opens_a_popup_translating_the_whole_chat_r",
            None,
            mode == 0,
        ) {
            pick_mode = Some(0);
        }
        ui.add_space(12.0);
        if mode_card(
            ui,
            Icon::MessageSquare,
            GREEN,
            "own.common.inline_in_message",
            "own.common.show_the_translation_inside_the_message_bubble_can_be_removed_an",
            None,
            mode == 1,
        ) {
            pick_mode = Some(1);
        }
        ui.add_space(12.0);
        if mode_card(
            ui,
            Icon::Type,
            PURPLE,
            "own.common.replace_in_place_official",
            "own.common.replace_the_original_text_with_the_translation_a_shimmer_plays_w",
            None,
            mode == 2,
        ) {
            pick_mode = Some(2);
        }
        if let Some(i) = pick_mode {
            settings.translate.mode = i;
            changed = true;
        }
        block_gap(ui);

        // ── 基础行为 ──
        section_label_desc(
            ui,
            "own.common.behavior",
            "own.common.control_the_message_translate_button_and_default_target_language",
        );
        let (eff_label, eff_code) = effective_target(settings);
        let current_target = settings.translate.target.min(12);
        card_frame(ui, false, |ui| {
            let mut opts: Vec<(&str, bool)> = Vec::with_capacity(13);
            opts.push(("own.common.follow_language_pack", true));
            for l in NetExtra::target_langs() {
                opts.push((l, true));
            }
            let desc = crate::i18n::tr_owned("own.settings-account.uses_the_current_language_pack_unless_set_here_currently_in_effe")
                .replacen("{}", &eff_label, 1)
                .replacen("{}", eff_code, 1);
            if let Some(i) = kit::select_row(
                ui,
                "translate_target",
                "TranslateTo",
                &desc,
                &opts,
                current_target,
                220.0,
            ) {
                settings.translate.target = i;
                changed = true;
            }
        });
        ui.add_space(12.0);
        if kit::switch_card(
            ui,
            "ShowTranslateButton",
            "TranslateMessagesInfo1",
            &mut settings.net_extra.show_translate_button,
            Vec2::new(40.0, 24.0),
        ) {
            changed = true;
        }
        ui.add_space(12.0);
        card_frame(ui, false, |ui| {
            paragraph(
                ui,
                "own.settings-account.the_translate_entire_chats_bar_isn_t_a_setting_it_appears_automa",
                12.0,
                theme::text_muted(),
            );
        });
        block_gap(ui);

        // ── 不翻译的语言 ──
        section_label_desc(
            ui,
            "DoNotTranslate",
            "own.common.messages_in_these_languages_are_never_auto_translated",
        );
        let mut add_lang: Option<usize> = None;
        let mut remove_lang: Option<String> = None;
        card_frame(ui, false, |ui| {
            let items: Vec<(String, String)> = crate::translate::excluded_language_codes(
                &settings.net_extra.do_not_translate,
                &settings.translate.do_not_translate_codes,
            )
            .into_iter()
            .map(|code| {
                let label = crate::translate::language_display_label(&code);
                (code, label)
            })
            .collect();
            if items.is_empty() {
                paragraph(
                    ui,
                    "own.common.no_excluded_languages",
                    12.0,
                    theme::text_faint(),
                );
            } else if let Some(removed) = chips_remove(ui, &items) {
                remove_lang = Some(removed);
            }
            ui.add_space(12.0);
            let target_lang: Option<usize> = if current_target > 0 {
                let target_code = target_lang_code(current_target - 1);
                (!crate::translate::language_is_excluded(
                    target_code,
                    &settings.net_extra.do_not_translate,
                    &settings.translate.do_not_translate_codes,
                ))
                .then_some(current_target - 1)
            } else {
                None
            };
            let mut opts: Vec<(&str, bool)> = Vec::with_capacity(14);
            opts.push(("own.common.add_language", true));
            for (i, label) in NetExtra::target_langs().iter().enumerate() {
                let blocked = crate::translate::language_is_excluded(
                    target_lang_code(i),
                    &settings.net_extra.do_not_translate,
                    &settings.translate.do_not_translate_codes,
                ) || target_lang == Some(i);
                opts.push((label, !blocked));
            }
            if let Some(picked) =
                kit::select_outline(ui, "translate_do_not_add", 200.0, &opts, Some(0))
            {
                if picked > 0 {
                    add_lang = Some(picked - 1);
                }
            }
        });
        if let Some(i) = add_lang {
            let code = target_lang_code(i);
            if crate::translate::add_excluded_language(
                &mut settings.net_extra.do_not_translate,
                &mut settings.translate.do_not_translate_codes,
                code,
            ) {
                changed = true;
            }
        }
        if let Some(code) = remove_lang {
            crate::translate::remove_excluded_language(
                &mut settings.net_extra.do_not_translate,
                &mut settings.translate.do_not_translate_codes,
                &code,
            );
            changed = true;
            note = Some("own.common.language_removed_from_do_not_translate".to_string());
        }
        block_gap(ui);

        // ── 翻译提供方 ──
        section_label_desc(
            ui,
            "翻译提供方",
            "own.common.applies_to_the_whole_translation_system_default_is_official_tele",
        );
        let ready = ready_ai_providers(settings);
        let ai_ready = !ready.is_empty();
        let ai_label = if ai_ready {
            crate::i18n::tr_owned("own.common.ai_translation")
        } else {
            crate::i18n::tr_owned("own.legacy.ai_translation_not_configured")
        };
        let provider_card_x = ui.cursor().min.x;
        let provider_card_w = ui.available_width();
        let mut provider_divider_y: Option<f32> = None;
        let google_label = crate::i18n::tr_owned("own.common.google_translate");
        let bing_label = crate::i18n::tr_owned("own.common.bing_translate");
        card_frame(ui, false, |ui| {
            let opts = [
                ("Telegram", true),
                (google_label.as_str(), true),
                (bing_label.as_str(), true),
                (ai_label.as_str(), ai_ready),
            ];
            // 选项顺序 == 设置值：0 Telegram / 1 Google / 2 Bing / 3 AI。
            let cur_msg =
                crate::translate::Provider::from_setting(settings.net_extra.provider_message)
                    .setting_value();
            if let Some(i) = kit::select_row(
                ui,
                "translate_provider_message",
                "own.common.message_translate_provider",
                "own.common.provider_for_right_click_translate",
                &opts,
                cur_msg,
                200.0,
            ) {
                settings.net_extra.provider_message = i;
                changed = true;
            }
            ui.add_space(12.0);
            // 分割线位置记录下来，卡内通栏绘制（见 card_frame 之后）。
            provider_divider_y = Some(ui.cursor().min.y);
            ui.add_space(12.0);
            let cur_chat =
                crate::translate::Provider::from_setting(settings.net_extra.provider_chat)
                    .setting_value();
            if let Some(i) = kit::select_row(
                ui,
                "translate_provider_chat",
                "own.common.chat_translate_provider",
                "own.common.provider_for_the_chat_translate_bar",
                &opts,
                cur_chat,
                200.0,
            ) {
                settings.net_extra.provider_chat = i;
                changed = true;
            }
        });
        // 「翻译提供方」卡内分割线通栏：卡内 h-px 线横贯整张卡片，不受 16 内边距限制。
        if let Some(y) = provider_divider_y {
            let line = Rect::from_min_max(
                Pos2::new(provider_card_x, y),
                Pos2::new(provider_card_x + provider_card_w, y + 1.0),
            );
            ui.painter().rect_filled(line, 0.0, theme::divider());
        }
        ui.add_space(12.0);

        // Telegram 提供方卡：只有真的在用官方接口时才标「使用中」。
        let provider_message =
            crate::translate::Provider::from_setting(settings.net_extra.provider_message);
        let provider_chat =
            crate::translate::Provider::from_setting(settings.net_extra.provider_chat);
        let telegram_in_use = provider_message == crate::translate::Provider::Telegram
            || provider_chat == crate::translate::Provider::Telegram;
        card_frame(ui, telegram_in_use, |ui| {
            provider_header(
                ui,
                Icon::MessageSquare,
                theme::brand(),
                "Telegram",
                "通过 TDLib translateText / translateMessageText 翻译（默认提供方）",
                None,
                telegram_in_use,
            );
        });
        ui.add_space(12.0);

        // Google 翻译网页接口卡（免 Key）。
        let google_in_use = provider_message == crate::translate::Provider::Google
            || provider_chat == crate::translate::Provider::Google;
        card_frame(ui, google_in_use, |ui| {
            provider_header(
                ui,
                Icon::Globe,
                GREEN,
                "own.common.google_translate",
                "own.common.google_translate_web_desc",
                None,
                google_in_use,
            );
        });
        ui.add_space(12.0);

        // 微软 Bing 翻译网页接口卡（免 Key）。
        let bing_in_use = provider_message == crate::translate::Provider::Bing
            || provider_chat == crate::translate::Provider::Bing;
        card_frame(ui, bing_in_use, |ui| {
            provider_header(
                ui,
                Icon::Languages,
                CYAN,
                "own.common.bing_translate",
                "own.common.bing_translate_web_desc",
                None,
                bing_in_use,
            );
        });
        ui.add_space(12.0);

        // AI 提供方卡（未配置时标「未配置」，卡片内是供应商 + 模型）
        let ai_active = provider_message == crate::translate::Provider::Ai
            || provider_chat == crate::translate::Provider::Ai;
        let mut new_provider: Option<usize> = None;
        let mut new_model: Option<usize> = None;
        card_frame(ui, ai_active, |ui| {
            provider_header(
                ui,
                Icon::Sparkles,
                PURPLE,
                "own.common.ai_translation",
                "own.common.use_an_llm_for_translation",
                if ai_ready {
                    None
                } else {
                    Some("own.common.not_configured")
                },
                ai_active,
            );
            ui.add_space(12.0);
            kit::divider(ui);
            ui.add_space(12.0);
            if !ai_ready {
                paragraph(
                    ui,
                    "own.settings-account.no_ai_provider_is_configured_yet_add_a_provider_and_api_key_in_a",
                    12.0,
                    theme::text_faint(),
                );
                ui.add_space(8.0);
                if text_link(ui, "own.settings-account.go_to_ai_settings") {
                    open = Some(SettingsPage::Ai);
                }
            } else {
                let cur_pos = ready
                    .iter()
                    .position(|p| *p == settings.net_extra.ai_provider)
                    .unwrap_or(0)
                    .min(ready.len() - 1);
                let prov_idx = ready[cur_pos];
                let prov = &settings.ai_extra.providers[prov_idx];
                let prov_opts: Vec<(&str, bool)> = ready
                    .iter()
                    .map(|i| {
                        let name = settings.ai_extra.providers[*i].name.as_str();
                        (name, true)
                    })
                    .collect();
                let cur_model = settings
                    .net_extra
                    .ai_model
                    .min(prov.models.len().saturating_sub(1));
                let model_opts: Vec<(&str, bool)> = prov
                    .models
                    .iter()
                    .map(|m| {
                        let label = if m.name.is_empty() {
                            m.id.as_str()
                        } else {
                            m.name.as_str()
                        };
                        (label, true)
                    })
                    .collect();
                fields_two_h(
                    ui,
                    12.0,
                    None,
                    48.0,
                    |ui| {
                        field_label(ui, "own.common.provider");
                        if let Some(i) = kit::select_outline(
                            ui,
                            "translate_ai_provider",
                            ui.available_width(),
                            &prov_opts,
                            Some(cur_pos),
                        ) {
                            new_provider = Some(ready[i]);
                        }
                    },
                    |ui| {
                        if !model_opts.is_empty() {
                            field_label(ui, "GiftPreviewModels");
                            if let Some(i) = kit::select_outline(
                                ui,
                                "translate_ai_model",
                                ui.available_width(),
                                &model_opts,
                                Some(cur_model),
                            ) {
                                new_model = Some(i);
                            }
                        }
                    },
                );
                ui.add_space(12.0);
                paragraph(
                    ui,
                    "own.settings-account.providers_and_models_are_configured_in_ai_settings_and_take_effe",
                    11.0,
                    theme::text_faint(),
                );
                if text_link(ui, "own.settings-account.go_to_ai_settings") {
                    open = Some(SettingsPage::Ai);
                }
            }
        });
        if let Some(p) = new_provider {
            settings.net_extra.ai_provider = p;
            settings.net_extra.ai_model = 0;
            changed = true;
        }
        if let Some(m) = new_model {
            settings.net_extra.ai_model = m;
            changed = true;
        }
        block_gap(ui);

        // 聊天翻译栏被「隐藏」后的恢复入口（由 ChatDetailHeader 的翻译入口恢复
        // 原生版放到设置页，避免用户找不到入口）。
        if !settings.translate.chat_bar_hidden.is_empty() {
            field_label(ui, "own.settings-account.chat_translation_bar");
            paragraph(
                ui,
                "own.settings-account.some_chats_hid_the_translate_entire_chats_bar_in_the_message_vie",
                11.0,
                theme::text_muted(),
            );
            ui.add_space(8.0);
            if kit::small_button(
                ui,
                "own.settings-account.restore_all_chat_translation_bars",
                false,
            ) {
                settings.translate.chat_bar_hidden.clear();
                changed = true;
            }
            block_gap(ui);
        }

        // 底部说明
        paragraph(
            ui,
            "own.common.when_translate_chat_is_on_only_messages_currently_in_the_viewpor",
            12.0,
            theme::text_faint(),
        );
    });

    out.changed = changed;
    out.open = open;
    out.note = note;
    out
}
