//! 接管会话卡片：模式、触发条件、延迟、补充设定与摘要。

use super::types::{
    chip_button, chip_width, clipped_text, field_bg, inset_panel, row_icon_btn, takeover_avatar,
    wrap_job, wrapped,
};
use super::takeover::TakeoverAvatars;
use crate::settings::ai::{AiTakeoverChat, STYLE_LIMITS};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsCommand;
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

fn mode_label(mode: usize) -> String {
    if mode == 0 {
        crate::i18n::tr_owned("own.common.imitate_me")
    } else {
        crate::i18n::tr_owned("own.common.ai_takeover")
    }
}

/// 折叠头一行：接管方式 · 风格画像状态 · 运行状态。
fn takeover_meta(c: &AiTakeoverChat, global_on: bool) -> String {
    let mut parts = vec![mode_label(c.mode)];
    if c.mode == 0 && !c.style.is_empty() {
        parts.push("own.common.style_ready".to_owned());
    }
    if !c.enabled || !global_on {
        parts.push("own.common.paused".to_owned());
    } else if c.status.is_empty() {
        parts.push("own.common.no_reply_yet".to_owned());
    } else {
        parts.push(c.status.clone());
    }
    parts.join(" · ")
}

/// 纵向 chevron（展开箭头；展开时朝上 = rotate-180）。
fn chevron_vertical(ui: &Ui, rect: Rect, color: Color32, up: bool) {
    let c = rect.center();
    let s = rect.width() * 0.26;
    let stroke = Stroke::new(1.7, color);
    if up {
        ui.painter().line_segment(
            [Pos2::new(c.x - s, c.y + s * 0.6), Pos2::new(c.x, c.y - s)],
            stroke,
        );
        ui.painter().line_segment(
            [Pos2::new(c.x, c.y - s), Pos2::new(c.x + s, c.y + s * 0.6)],
            stroke,
        );
    } else {
        ui.painter().line_segment(
            [Pos2::new(c.x - s, c.y - s * 0.6), Pos2::new(c.x, c.y + s)],
            stroke,
        );
        ui.painter().line_segment(
            [Pos2::new(c.x, c.y + s), Pos2::new(c.x + s, c.y - s * 0.6)],
            stroke,
        );
    }
}

/// 一张「已接管」卡片：折叠头 + 展开体。返回是否点了删除。
pub(super) fn takeover_chat_card(
    ui: &mut Ui,
    c: &mut AiTakeoverChat,
    idx: usize,
    global_on: bool,
    avatars: &TakeoverAvatars,
    changed: &mut bool,
    // demo 构建下「总结」会写提示文案，正式构建不写，所以用下划线前缀标明条件使用。
    _note: &mut Option<String>,
    commands: &mut Vec<SettingsCommand>,
) -> bool {
    let mut remove = false;
    kit::card(ui, |ui| {
        let width = ui.available_width();
        // ── 折叠头（p-3：头像 40 + 标题/状态 + 开关/删除/展开箭头）──
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 64.0), Sense::click());
        let avatar = Rect::from_center_size(
            Pos2::new(rect.left() + 12.0 + 20.0, rect.center().y),
            Vec2::splat(40.0),
        );
        takeover_avatar(ui, avatar, &c.title, avatars);
        let del = Rect::from_min_size(
            Pos2::new(rect.right() - 12.0 - 28.0, rect.center().y - 14.0),
            Vec2::splat(28.0),
        );
        let arrow = Rect::from_min_size(
            Pos2::new(del.left() - 4.0 - 28.0, del.top()),
            Vec2::splat(28.0),
        );
        let toggle = Rect::from_center_size(
            Pos2::new(arrow.left() - 4.0 - 19.0, rect.center().y),
            Vec2::new(38.0, 22.0),
        );
        let x = avatar.right() + 12.0;
        let text_max = (toggle.left() - 8.0 - x).max(60.0);
        clipped_text(
            ui,
            Pos2::new(x, rect.top() + 12.0),
            text_max,
            &c.title,
            FontId::proportional(14.0),
            theme::text_primary(),
        );
        clipped_text(
            ui,
            Pos2::new(x, rect.top() + 34.0),
            text_max,
            &takeover_meta(c, global_on),
            FontId::proportional(11.0),
            theme::text_faint(),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(toggle)
                .layout(Layout::right_to_left(Align::Center)),
        );
        let before = c.enabled;
        widgets::switch(&mut child, &mut c.enabled);
        if c.enabled != before {
            *changed = true;
        }
        let arrow_resp = ui.interact(
            arrow,
            ui.scope_id().with(("takeover_arrow", idx)),
            Sense::click(),
        );
        if arrow_resp.hovered() {
            ui.painter().rect_filled(arrow, 8.0, theme::list_hover());
        }
        chevron_vertical(
            ui,
            Rect::from_center_size(arrow.center(), Vec2::splat(14.0)),
            if c.expanded {
                theme::text_muted()
            } else {
                theme::text_faint()
            },
            c.expanded,
        );
        if arrow_resp.clicked() {
            c.expanded = !c.expanded;
        }
        if row_icon_btn(
            ui,
            del,
            Icon::Trash2,
            true,
            ui.scope_id().with(("takeover_del", idx)),
        ) {
            remove = true;
        }
        let pointer = ui.ctx().pointer_interact_pos();
        let in_controls = pointer
            .map(|p| toggle.contains(p) || arrow.contains(p) || del.contains(p))
            .unwrap_or(false);
        if resp.clicked() && !in_controls {
            c.expanded = !c.expanded;
        }

        if !c.expanded {
            return;
        }
        kit::divider(ui);
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 12,
                right: 12,
                top: 12,
                bottom: 12,
            })
            .show(ui, |ui| {
                ui.set_width((width - 24.0).max(80.0));

                // ── 接管方式：模仿我 / AI 接管──
                let gap = 8.0;
                let col_w = ((ui.available_width() - gap) / 2.0).max(80.0);
                let start = ui.cursor().min;
                let imitate_label = crate::i18n::tr_owned("own.common.imitate_me");
                let imitate_desc = crate::i18n::tr_owned("own.common.learn_how_you_talk_in_this_chat_and_reply_as_you");
                let assistant_label = crate::i18n::tr_owned("own.common.ai_takeover");
                let assistant_desc = crate::i18n::tr_owned("own.common.chat_as_an_ai_assistant_without_pretending_to_be_you");
                let modes: [(&str, &str, Icon); 2] = [
                    (imitate_label.as_str(), imitate_desc.as_str(), Icon::UserRound),
                    (assistant_label.as_str(), assistant_desc.as_str(), Icon::Bot),
                ];
                for (i, (title, desc, icon)) in modes.iter().enumerate() {
                    let card = Rect::from_min_size(
                        Pos2::new(start.x + i as f32 * (col_w + gap), start.y),
                        Vec2::new(col_w, 58.0),
                    );
                    let selected = c.mode == i;
                    let mode_resp = ui.interact(
                        card,
                        ui.scope_id().with(("takeover_mode", idx, i)),
                        Sense::click(),
                    );
                    ui.painter().rect_filled(
                        card,
                        12.0,
                        if selected {
                            theme::brand_softer()
                        } else {
                            theme::card_bg()
                        },
                    );
                    ui.painter().rect_stroke(
                        card,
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
                    icons::paint(
                        ui,
                        *icon,
                        Rect::from_center_size(
                            Pos2::new(card.left() + 12.0 + 8.0, card.top() + 18.0),
                            Vec2::splat(16.0),
                        ),
                        if selected {
                            theme::brand()
                        } else {
                            theme::text_muted()
                        },
                    );
                    clipped_text(
                        ui,
                        Pos2::new(card.left() + 36.0, card.top() + 10.0),
                        (col_w - 48.0).max(40.0),
                        title,
                        FontId::proportional(12.0),
                        theme::text_primary(),
                    );
                    let desc_galley = ui.painter().layout_job(wrap_job(
                        desc,
                        11.0,
                        theme::text_muted(),
                        (col_w - 48.0).max(40.0),
                    ));
                    ui.painter().galley(
                        Pos2::new(card.left() + 36.0, card.top() + 28.0),
                        desc_galley,
                        theme::text_muted(),
                    );
                    if mode_resp.clicked() && !selected {
                        c.mode = i;
                        *changed = true;
                    }
                }
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), Sense::hover());

                // ── 模仿我：风格画像（styleTitle / 取材条数 / 总结）──
                if c.mode == 0 {
                    ui.add_space(12.0);
                    inset_panel(ui, field_bg(), |ui| {
                        widgets::text(
                            ui,
                            ui.cursor().min,
                            "own.ai_settings.style_profile_imitate_me",
                            12.0,
                            theme::text_primary(),
                        );
                        ui.add_space(18.0);
                        wrapped(
                            ui,
                            "own.ai_settings.first_choose_how_many_messages_to_analyze_up_to_500_then_click_s",
                            11.0,
                            theme::text_muted(),
                            0.0,
                        );
                        ui.add_space(8.0);
                        let (row, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 30.0),
                            Sense::hover(),
                        );
                        let labels: Vec<String> =
                            STYLE_LIMITS.iter().map(|n| crate::i18n::tr_named("own.ai_settings.last_n", &[("n", &n.to_string())])).collect();
                        let label_refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
                        let limit = c.style_limit.min(STYLE_LIMITS.len() - 1);
                        let sel_rect = Rect::from_min_size(row.min, Vec2::new(144.0, 30.0));
                        let mut child = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(sel_rect)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        let limit_opts: Vec<(&str, bool)> =
                            label_refs.iter().map(|s| (*s, true)).collect();
                        if let Some(i) = kit::select_outline(
                            &mut child,
                            &format!("takeover_style_limit_{idx}"),
                            sel_rect.width(),
                            &limit_opts,
                            Some(limit),
                        ) {
                            c.style_limit = i;
                            *changed = true;
                        }
                        let summ_label = if c.style.is_empty() {
                            crate::i18n::tr_owned("own.common.summarize")
                        } else {
                            crate::i18n::tr_owned("own.common.re_summarize")
                        };
                        let mut bx = sel_rect.right() + 8.0;
                        let sum_w = chip_width(ui, &summ_label);
                        let sum_rect =
                            Rect::from_min_size(Pos2::new(bx, row.top()), Vec2::new(sum_w, 30.0));
                        if chip_button(
                            ui,
                            sum_rect,
                            &summ_label,
                            1,
                            true,
                            ui.scope_id().with(("takeover_summarize", idx)),
                        ) {
                            #[cfg(feature = "demo")]
                            {
                                c.style =
                                    crate::i18n::tr_owned("own.ai_settings.keeps_replies_short_and_often_ends_them_with_haha_usually_asks_a").to_owned();
                                *_note = Some(crate::i18n::tr_fmt("own.ai_settings.summarized_from_the_last_messages_demo", &[STYLE_LIMITS[c.style_limit].to_string()]));
                                *changed = true;
                            }
                                commands.push(SettingsCommand::AiSummarizeStyle(c.title.clone()));
                        }
                        bx += sum_w + 8.0;
                        if !c.style.is_empty() {
                            let clear_w = chip_width(ui, "own.common.clear_profile");
                            let clear_rect = Rect::from_min_size(
                                Pos2::new(bx, row.top()),
                                Vec2::new(clear_w, 30.0),
                            );
                            if chip_button(
                                ui,
                                clear_rect,
                                "own.common.clear_profile",
                                0,
                                true,
                                ui.scope_id().with(("takeover_clear_style", idx)),
                            ) {
                                c.style.clear();
                                *changed = true;
                            }
                        }
                        ui.add_space(8.0);
                        if c.style.is_empty() {
                            wrapped(
                                ui,
                                "own.common.not_summarized_yet_hit_summarize_so_the_model_learns_how_you_tal",
                                11.0,
                                theme::text_faint(),
                                0.0,
                            );
                        } else {
                            let style = c.style.clone();
                            wrapped(ui, &style, 11.5, theme::text_muted(), 20.0);
                            wrapped(
                                ui,
                                &crate::i18n::tr_fmt("own.ai_settings.based_on_the_last_messages", &[STYLE_LIMITS[c.style_limit.min(STYLE_LIMITS.len() - 1)].to_string()]),
                                11.0,
                                theme::text_faint(),
                                0.0,
                            );
                        }
                        // 常用贴纸 / 自定义表情（与画像同一次「总结」统计）
                        ui.add_space(6.0);
                        kit::divider(ui);
                        ui.add_space(6.0);
                        wrapped(
                            ui,
                            "own.common.comes_from_the_same_summarize_run_as_your_style_profile_the_mode",
                            11.0,
                            theme::text_muted(),
                            0.0,
                        );
                        wrapped(ui, "own.common.recorded_together_when_you_hit_summarize", 11.0, theme::text_faint(), 0.0);
                    });
                }

                // ── 回复延迟 / 补充设定──
                ui.add_space(12.0);
                let (row, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::hover());
                widgets::text(
                    ui,
                    Pos2::new(row.left(), row.top() + 11.0),
                    "own.common.reply_delay",
                    12.0,
                    theme::text_muted(),
                );
                let field = Rect::from_min_size(
                    Pos2::new(row.left() + 76.0, row.top() + 1.0),
                    Vec2::new(80.0, 36.0),
                );
                let mut field_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(field)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                if kit::number_field(&mut field_ui, &mut c.delay_sec, 80.0, 0.25) {
                    *changed = true;
                }
                widgets::text(
                    ui,
                    Pos2::new(field.right() + 8.0, row.top() + 11.0),
                    "own.common.seconds_bursts_from_the_other_side_become_one_reply",
                    11.0,
                    theme::text_faint(),
                );
                ui.add_space(8.0);
                let (lr, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
                widgets::text(
                    ui,
                    Pos2::new(lr.left(), lr.top()),
                    "own.common.extra_instructions",
                    12.0,
                    theme::text_muted(),
                );
                ui.add_space(4.0);
                let (tr, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 62.0), Sense::hover());
                ui.painter().rect_filled(tr, 8.0, field_bg());
                ui.painter()
                    .rect_stroke(tr, 8.0, Stroke::new(1.0, theme::divider()), StrokeKind::Inside);
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(tr.shrink2(Vec2::new(10.0, 8.0)))
                        .layout(Layout::left_to_right(Align::TOP)),
                );
                if child
                    .add(
                        egui::TextEdit::multiline(&mut c.instructions)
                            .frame(egui::Frame::NONE)
                            .margin(egui::Margin::same(0))
                            .hint_text(crate::i18n::tr_owned("own.common.e_g_never_agree_to_meet_keep_it_short_no_emoji_call_me_sis"))
                            .font(FontId::proportional(13.5))
                            .desired_width(tr.width() - 20.0)
                            .desired_rows(2),
                    )
                    .changed()
                {
                    *changed = true;
                }

                // ── 上下文压缩（flex justify-between 灰块）──
                ui.add_space(12.0);
                inset_panel(ui, field_bg(), |ui| {
                    let w = ui.available_width();
                    let comp_w = chip_width(ui, "own.common.compress_now");
                    let clear_w = chip_width(ui, "own.common.clear_summary");
                    let btns_w = comp_w + 8.0 + clear_w;
                    let (row, _) = ui.allocate_exact_size(Vec2::new(w, 40.0), Sense::hover());
                    let left_w = (w - btns_w - 12.0).max(60.0);
                    clipped_text(
                        ui,
                        Pos2::new(row.left(), row.top() + 4.0),
                        left_w,
                        "own.settings-misc.takeover_reuses_the_same_conversation_the_last_24_messages_are_k",
                        FontId::proportional(11.0),
                        theme::text_muted(),
                    );
                    let summary = if c.summary.is_empty() {
                        crate::i18n::tr_owned("own.common.no_summary_yet")
                    } else {
                        crate::i18n::tr_fmt("own.ai_settings.summary_characters", &[c.summary.chars().count().to_string()])
                    };
                    clipped_text(
                        ui,
                        Pos2::new(row.left(), row.top() + 21.0),
                        left_w,
                        &crate::i18n::tr_fmt("own.ai_settings.messages_in_session", &[c.session_len.to_string(), summary.clone()]),
                        FontId::proportional(11.0),
                        theme::text_faint(),
                    );
                    let comp_rect = Rect::from_min_size(
                        Pos2::new(row.right() - btns_w, row.center().y - 13.0),
                        Vec2::new(comp_w, 26.0),
                    );
                    if chip_button(
                        ui,
                        comp_rect,
                        "own.common.compress_now",
                        0,
                        true,
                        ui.scope_id().with(("takeover_compress", idx)),
                    ) {
                        #[cfg(feature = "demo")]
                        {
                            c.summary =
                                crate::i18n::tr_owned("own.ai_settings.local_demo_summary_they_re_asking_about_a_weekend_game_they_ve_a").to_owned();
                            *_note = Some(crate::i18n::tr_owned("own.ai_settings.compressed_earlier_messages_into_the_summary_demo").to_owned());
                            *changed = true;
                        }
                            commands.push(SettingsCommand::AiCompressTakeover(c.title.clone()));
                    }
                    let clear_rect = Rect::from_min_size(
                        Pos2::new(comp_rect.right() + 8.0, comp_rect.top()),
                        Vec2::new(clear_w, 26.0),
                    );
                    if chip_button(
                        ui,
                        clear_rect,
                        "own.common.clear_summary",
                        0,
                        !c.summary.is_empty(),
                        ui.scope_id().with(("takeover_clear_summary", idx)),
                    ) {
                        c.summary.clear();
                        *changed = true;
                    }
                });
            });
    });
    remove
}
