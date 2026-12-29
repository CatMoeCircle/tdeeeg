//! AI 接管二级页：总开关、会话列表与接管卡片入口。

use super::takeover_card::takeover_chat_card;
use super::types::{
    amber_fill, chip_button, chip_width, clipped_text, field_bg, field_rect, inset_panel, pad_card,
    takeover_avatar, wrapped, AMBER,
};
use crate::settings::ai::{AiExtra, AiTakeoverChat, IDLE_MINUTES};
use crate::settings::Settings;
use crate::store::models::AvatarPhoto;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self as kit, PageOutcome};
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsCommand;
use crate::ui::pages::settings_page::SettingsPage;
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

/// 一个接管私聊的头像数据。
#[derive(Debug, Clone)]
pub struct TakeoverAvatar {
    /// 真实头像：用户资料图优先，会话图兜底；都没有时画渐变首字母。
    pub photo: Option<AvatarPhoto>,
    /// 用户强调色映射出的渐变下标（0..7）；取不到时按标题哈希。
    pub accent: u8,
}

/// 接管名单与候选私聊的头像表：设置里只存标题，头像 / 颜色每帧从会话缓存取。
pub type TakeoverAvatars = std::collections::HashMap<String, TakeoverAvatar>;

/// 只读值框（SelectMenu 外观；暂无状态字段可绑时展示当前值）。
fn value_box(ui: &mut Ui, label: &str, value: &str) {
    let (lr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(lr.left(), lr.top()),
        label,
        11.0,
        theme::text_faint(),
    );
    ui.add_space(4.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
    ui.painter().rect_filled(rect, 8.0, field_bg());
    ui.painter().rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    clipped_text(
        ui,
        Pos2::new(rect.left() + 10.0, rect.center().y - 7.0),
        (rect.width() - 36.0).max(20.0),
        value,
        FontId::proportional(13.0),
        theme::text_primary(),
    );
    // 下拉外观：右侧 ChevronDown。
    icons::paint(
        ui,
        Icon::ChevronDown,
        Rect::from_center_size(
            Pos2::new(rect.right() - 12.0, rect.center().y),
            Vec2::splat(12.0),
        ),
        theme::text_faint(),
    );
}

// ═══════════════════════════════════════════════════════════
// AI 接管
// ═══════════════════════════════════════════════════════════

pub fn ai_takeover_page(
    ui: &mut Ui,
    settings: &mut Settings,
    avatars: &TakeoverAvatars,
) -> PageOutcome {
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut note: Option<String> = None;
    let mut commands: Vec<SettingsCommand> = Vec::new();
    let mut open: Option<SettingsPage> = None;
    settings.ai_extra.ensure_defaults();
    let extra = &mut settings.ai_extra;

    out.back = kit::page_scaffold(ui, "own.common.private_chat_ai_takeover", |ui| {
        // ── A. 总开关 / 接管时机 / 接管模型（单张卡片 p-4）──
        pad_card(ui, 16.0, |ui| {
            if kit::switch_row(
                ui,
                "own.common.enable_private_chat_takeover",
                Some("own.common.master_switch_turning_it_off_pauses_every_chat_settings_are_kept"),
                &mut extra.takeover_enabled,
            ) {
                changed = true;
            }

            ui.add_space(12.0);
            // 接管时机：什么情况下才真的自动回复
            inset_panel(ui, field_bg(), |ui| {
                widgets::text(
                    ui,
                    ui.cursor().min,
                    "own.common.when_to_take_over",
                    12.0,
                    theme::text_primary(),
                );
                ui.add_space(20.0);
                let mut activation = extra.takeover_activation.min(2);
                let activation_refs = [
                    "own.common.always",
                    "own.common.only_while_the_app_is_in_the_background",
                    "own.common.after_being_idle_for_a_while",
                ];
                let idle_labels: Vec<String> = IDLE_MINUTES
                    .iter()
                    .map(|n| {
                        crate::i18n::tr_named(
                            "own.ai_settings.after_n_min_idle",
                            &[("n", &n.to_string())],
                        )
                    })
                    .collect();
                let idle_refs: Vec<&str> = idle_labels.iter().map(|s| s.as_str()).collect();
                let mut idle_idx = IDLE_MINUTES
                    .iter()
                    .position(|n| *n == extra.takeover_idle_minutes)
                    .unwrap_or(2);
                let mut idle_changed = false;
                let activation_opts: Vec<(&str, bool)> =
                    activation_refs.iter().map(|s| (*s, true)).collect();
                let idle_opts: Vec<(&str, bool)> = idle_refs.iter().map(|s| (*s, true)).collect();
                ui.columns(2, |cols| {
                    let w0 = cols[0].available_width();
                    if let Some(i) = kit::select_outline(
                        &mut cols[0],
                        "takeover_activation",
                        w0,
                        &activation_opts,
                        Some(activation),
                    ) {
                        activation = i;
                        changed = true;
                    }
                    if activation == 2 {
                        let w1 = cols[1].available_width();
                        if let Some(i) = kit::select_outline(
                            &mut cols[1],
                            "takeover_idle",
                            w1,
                            &idle_opts,
                            Some(idle_idx),
                        ) {
                            idle_idx = i;
                            idle_changed = true;
                        }
                    }
                });
                extra.takeover_activation = activation;
                if idle_changed {
                    extra.takeover_idle_minutes =
                        IDLE_MINUTES[idle_idx.min(IDLE_MINUTES.len() - 1)];
                    changed = true;
                }
                ui.add_space(4.0);
                wrapped(
                    ui,
                    &takeover_activation_hint(extra),
                    11.0,
                    theme::text_muted(),
                    0.0,
                );
            });

            ui.add_space(12.0);
            wrapped(
                ui,
                "own.settings-misc.takeover_reuses_the_same_conversation_the_last_24_messages_are_k",
                11.0,
                theme::text_faint(),
                0.0,
            );

            // 上下文压缩提示词：发给模型的那段 system prompt，用户可以直接改（留空 = 内置默认）
            ui.add_space(8.0);
            let (label_row, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
            widgets::text(
                ui,
                Pos2::new(label_row.left(), label_row.top() + 6.0),
                "own.ai_settings.context_compression_prompt",
                12.0,
                theme::text_muted(),
            );
            let reset_w = chip_width(ui, "Reset");
            let reset_rect = Rect::from_center_size(
                Pos2::new(label_row.right() - reset_w * 0.5, label_row.center().y),
                Vec2::new(reset_w, 26.0),
            );
            let is_builtin = extra.takeover_compress_prompt.trim()
                == crate::ai::takeover::DEFAULT_COMPRESS_PROMPT;
            if chip_button(
                ui,
                reset_rect,
                "Reset",
                0,
                !is_builtin,
                ui.scope_id().with("takeover_compress_prompt_reset"),
            ) {
                extra.takeover_compress_prompt =
                    crate::ai::takeover::DEFAULT_COMPRESS_PROMPT.to_string();
                changed = true;
            }
            ui.add_space(4.0);
            let (prompt_rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 104.0), Sense::hover());
            ui.painter().rect_filled(prompt_rect, 8.0, field_bg());
            ui.painter().rect_stroke(
                prompt_rect,
                8.0,
                Stroke::new(1.0, theme::divider()),
                StrokeKind::Inside,
            );
            let mut prompt_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(prompt_rect.shrink2(Vec2::new(10.0, 8.0)))
                    .layout(Layout::left_to_right(Align::TOP)),
            );
            if prompt_ui
                .add(
                    egui::TextEdit::multiline(&mut extra.takeover_compress_prompt)
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::same(0))
                        .hint_text(crate::i18n::tr_owned(
                            "own.ai_settings.leave_blank_use_the_built_in_prompt",
                        ))
                        .font(FontId::proportional(13.0))
                        .desired_width(prompt_rect.width() - 20.0)
                        .desired_rows(4),
                )
                .changed()
            {
                changed = true;
            }
            ui.add_space(4.0);
            wrapped(
                ui,
                "own.ai_settings.when_compressing_the_model_sees_only_this_prompt_and_the_chat_hi",
                11.0,
                theme::text_faint(),
                0.0,
            );

            // 接管模型：有模型走灰底，没有走琥珀提示
            let has_any_model = !extra.providers.is_empty();
            let provider = extra
                .providers
                .iter()
                .find(|p| p.is_default)
                .or_else(|| extra.providers.first());
            let provider_name = provider.map(|p| p.name.clone()).unwrap_or_default();
            let model_name = provider
                .and_then(|p| p.models.first().map(|m| m.id.clone()))
                .unwrap_or_default();
            ui.add_space(12.0);
            inset_panel(
                ui,
                if has_any_model {
                    field_bg()
                } else {
                    amber_fill()
                },
                |ui| {
                    let (row, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
                    widgets::text(
                        ui,
                        Pos2::new(row.left(), row.center().y - 8.0),
                        "own.common.takeover_model",
                        12.0,
                        theme::text_primary(),
                    );
                    if !has_any_model {
                        let bw = chip_width(ui, "own.common.open_settings");
                        let btn = Rect::from_min_size(
                            Pos2::new(row.right() - bw, row.center().y - 13.0),
                            Vec2::new(bw, 26.0),
                        );
                        if chip_button(
                            ui,
                            btn,
                            "own.common.open_settings",
                            1,
                            true,
                            ui.scope_id().with("takeover_go_config"),
                        ) {
                            open = Some(SettingsPage::Ai);
                        }
                    }
                    if has_any_model {
                        ui.add_space(8.0);
                        ui.columns(2, |cols| {
                            value_box(&mut cols[0], "own.common.provider", &provider_name);
                            let model_placeholder =
                                crate::i18n::tr_owned("own.legacy.no_model_selected");
                            let model_text = if model_name.is_empty() {
                                model_placeholder.as_str()
                            } else {
                                model_name.as_str()
                            };
                            value_box(&mut cols[1], "GiftPreviewModels", model_text);
                        });
                    } else {
                        ui.add_space(2.0);
                        wrapped(
                            ui,
                            "own.common.no_ai_provider_model_configured_add_one_in_ai_settings",
                            11.0,
                            AMBER,
                            0.0,
                        );
                    }
                },
            );

            ui.add_space(8.0);
            wrapped(
                ui,
                "own.ai_settings.only_private_chats_you_ve_started_are_covered_groups_channels_bo",
                12.0,
                theme::text_faint(),
                0.0,
            );
        });
        // 卡片 p-4（下 16）→「已接管」标题：是区块 mb-8（32），但 egui 每次
        // 分配之间还会叠 item_spacing，累计到 ~102px。这里局部清零自动间距，只留
        // 显式 8px，使标题距范围说明约 44px。
        let old_item_spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(8.0);

        // ── B. 已接管（默认折叠，点开才展开）──
        let count = extra.takeover_chats.len();
        kit::section_header(
            ui,
            &crate::i18n::tr_named(
                "own.ai_settings.taken_over_count",
                &[("count", &count.to_string())],
            ),
        );
        ui.spacing_mut().item_spacing.y = old_item_spacing;
        if count == 0 {
            wrapped(
                ui,
                "own.common.no_chats_yet_pick_one_under_add_chat_below",
                12.0,
                theme::text_faint(),
                0.0,
            );
        }
        let global_on = extra.takeover_enabled;
        let mut remove: Option<usize> = None;
        for i in 0..extra.takeover_chats.len() {
            let removed = takeover_chat_card(
                ui,
                &mut extra.takeover_chats[i],
                i,
                global_on,
                avatars,
                &mut changed,
                &mut note,
                &mut commands,
            );
            if removed {
                remove = Some(i);
            }
            ui.add_space(12.0);
        }
        if let Some(i) = remove {
            if i < extra.takeover_chats.len() {
                let title = extra.takeover_chats[i].title.clone();
                extra.takeover_chats.remove(i);
                note = Some(
                    crate::i18n::tr_named(
                        "own.ai_settings.stopped_taking_over_title",
                        &[("title", &title)],
                    )
                    .replacen(
                        "{}",
                        if cfg!(feature = "demo") {
                            "（demo）"
                        } else {
                            ""
                        },
                        1,
                    ),
                );
                changed = true;
            }
        }
        ui.add_space(20.0);

        // ── C. 添加聊天：只列私聊，点一下加入接管 ──
        kit::section_header(ui, "FilterAddChats");
        let (search_row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
        if field_rect(
            ui,
            search_row,
            "own.common.search_private_chats_by_name_or_username",
            &mut extra.takeover_query,
            false,
            13.5,
        ) {
            changed = true;
        }
        ui.add_space(12.0);
        let q = extra.takeover_query.trim().to_lowercase();
        let candidates: Vec<(usize, String)> = extra
            .takeover_candidates
            .iter()
            .enumerate()
            .filter(|(_, n)| q.is_empty() || n.to_lowercase().contains(&q))
            .map(|(i, n)| (i, n.clone()))
            .collect();
        if candidates.is_empty() {
            let msg = if q.is_empty() {
                crate::i18n::tr_owned(
                    "own.common.no_private_chats_available_yet_let_the_chat_list_load_first_or_t",
                )
            } else {
                crate::i18n::tr_owned("own.common.no_matching_private_chat")
            };
            wrapped(ui, &msg, 12.0, theme::text_faint(), 0.0);
        }
        let mut add: Option<usize> = None;
        for (ci, name) in &candidates {
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::click());
            let fill = if resp.hovered() {
                theme::card_bg()
            } else {
                Color32::TRANSPARENT
            };
            ui.painter().rect_filled(rect, 12.0, fill);
            ui.painter().rect_stroke(
                rect,
                12.0,
                Stroke::new(1.0, theme::divider()),
                StrokeKind::Inside,
            );
            let avatar = Rect::from_center_size(
                Pos2::new(rect.left() + 12.0 + 18.0, rect.center().y),
                Vec2::splat(36.0),
            );
            takeover_avatar(ui, avatar, name, avatars);
            widgets::text(
                ui,
                Pos2::new(avatar.right() + 12.0, rect.center().y - 8.0),
                name,
                14.0,
                theme::text_primary(),
            );
            icons::paint(
                ui,
                Icon::Plus,
                Rect::from_center_size(
                    Pos2::new(rect.right() - 20.0, rect.center().y),
                    Vec2::splat(16.0),
                ),
                theme::text_faint(),
            );
            if resp.clicked() {
                add = Some(*ci);
            }
            ui.add_space(8.0);
        }
        if let Some(ci) = add {
            if ci < extra.takeover_candidates.len() {
                let name = extra.takeover_candidates.remove(ci);
                let chat_id = if ci < extra.takeover_candidate_chats.len() {
                    extra.takeover_candidate_chats.remove(ci)
                } else {
                    0
                };
                extra.takeover_chats.push(AiTakeoverChat {
                    chat_id,
                    title: name.clone(),
                    enabled: cfg!(feature = "demo"),
                    delay_sec: 6,
                    status: "own.common.no_reply_yet".to_owned(),
                    ..Default::default()
                });
                note = Some(
                    crate::i18n::tr_named(
                        "own.ai_settings.added_name_to_takeover_settings",
                        &[("name", &name)],
                    )
                    .replacen(
                        "{}",
                        if cfg!(feature = "demo") {
                            "（demo）"
                        } else {
                            ""
                        },
                        1,
                    ),
                );
                changed = true;
            }
        }
        ui.add_space(24.0);
    });

    out.open = open;
    out.commands = commands;
    out.changed = changed;
    out.note = note;
    out
}

/// 接管时机提示。
fn takeover_activation_hint(extra: &AiExtra) -> String {
    match extra.takeover_activation {
        1 => crate::i18n::tr_owned(
            "own.ai_settings.replies_only_when_the_window_is_in_the_background_another_app_is",
        ),
        2 => crate::i18n::tr_owned(
            "own.ai_settings.auto_replies_are_sent_only_after_minutes_without_mouse_or_keyboa",
        )
        .replacen("{}", &extra.takeover_idle_minutes.to_string(), 1),
        _ => crate::i18n::tr_owned(
            "own.common.reply_whenever_the_other_side_writes_including_while_you_re_usin",
        ),
    }
}
