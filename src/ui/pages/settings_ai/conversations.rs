//! AI 会话二级页：搜索框、分组标题、会话行与行内操作。

use super::types::{
    ai_modal_actions, ai_modal_frame, ai_modal_title, clipped_text, field_bg, field_rect_resp,
    right_text, row_icon_btn, text_w, wrap_job, wrapped,
};
use crate::settings::ai::AiConversationEntry;
use crate::settings::Settings;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self as kit, PageOutcome};
use crate::ui::pages::settings_page::SettingsCommand;
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

// ═══════════════════════════════════════════════════════════
// AI 对话
// ═══════════════════════════════════════════════════════════

pub fn ai_conversations_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut note: Option<String> = None;
    let mut commands: Vec<SettingsCommand> = Vec::new();
    settings.ai_extra.ensure_defaults();
    let extra = &mut settings.ai_extra;

    // 固定页头（与其它二级页一致，不随内容滚动）：返回圆钮 + 标题 + 右侧搜索框。
    let mut search_changed = false;
    let back = kit::page_header(ui, "own.common.all_ai_sessions", |right| {
        // 窄屏页头右侧可分配区只有约 300pt：固定 224 会压住标题。
        let width = right.ctx().viewport_rect().width();
        let search_w = if width < 480.0 { 150.0 } else { 224.0 };
        let (rect, _) = right.allocate_exact_size(Vec2::new(search_w, 30.0), Sense::hover());
        if conv_search_box(right, rect, &mut extra.conv_query) {
            search_changed = true;
        }
    });
    if search_changed {
        changed = true;
    }

    kit::page_body(ui, ("settings_page", "ai-conversations"), |ui| {
        // ── 内容区 p-6 ──
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 24,
                right: 24,
                top: 8,
                bottom: 24,
            })
            .show(ui, |ui| {
                ui.add_space(8.0);

                // 按 chat 分组，组内保持原顺序
                let query = extra.conv_query.trim().to_lowercase();
                let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
                for (i, c) in extra.conversations.iter().enumerate() {
                    if !query.is_empty()
                        && !c.title.to_lowercase().contains(&query)
                        && !c.chat.to_lowercase().contains(&query)
                    {
                        continue;
                    }
                    match groups.iter_mut().find(|(chat, _)| chat == &c.chat) {
                        Some((_, idxs)) => idxs.push(i),
                        None => groups.push((c.chat.clone(), vec![i])),
                    }
                }

                if groups.is_empty() {
                    ui.add_space(24.0);
                    // 空态提示按可用宽度自动换行并居中（窄屏不溢出）。
                    let message = crate::i18n::tr_owned(
                        "own.ai_settings.no_ai_sessions_yet_send_your_first_message_in_the_chat_input_to",
                    );
                    let max_w = (ui.available_width() - 24.0).max(80.0);
                    let galley = ui.painter().layout_job(wrap_job(
                        &message,
                        14.0,
                        theme::text_faint(),
                        max_w,
                    ));
                    let (row, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), galley.size().y.max(20.0)),
                        Sense::hover(),
                    );
                    ui.painter().galley(
                        Pos2::new(row.center().x - galley.size().x * 0.5, row.top()),
                        galley,
                        theme::text_faint(),
                    );
                    ui.add_space(24.0);
                }

                let editing = extra.conv_edit;
                let mut start_edit: Option<usize> = None;
                let mut commit_rename: Option<usize> = None;
                let mut cancel_rename = false;
                let mut open_sel: Option<usize> = None;
                let mut del_sel: Option<usize> = None;

                for (chat, idxs) in &groups {
                    let requests: u32 = idxs.iter().map(|i| extra.conversations[*i].requests).sum();
                    let meta = crate::i18n::tr_fmt("own.ai_settings.chats_requests", &[idxs.len().to_string(), requests.to_string()]);
                    if conv_group_header(ui, chat, &meta) {
                        let chat_id = extra
                            .conversations
                            .get(*idxs.first().unwrap_or(&0))
                            .map(|conversation| conversation.chat_id)
                            .unwrap_or(0);
                        if chat_id != 0 {
                            commands.push(SettingsCommand::AiConversationOpen { chat_id });
                        }
                    }
                    kit::card(ui, |ui| {
                        for (k, &i) in idxs.iter().enumerate() {
                            if k > 0 {
                                kit::divider(ui);
                            }
                            if editing == Some(i) {
                                // 行内重命名（input + blur / Enter 提交）
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 56.0),
                                    Sense::hover(),
                                );
                                let actions_w = 152.0;
                                let field = Rect::from_min_size(
                                    Pos2::new(rect.left() + 12.0, rect.center().y - 17.0),
                                    Vec2::new((rect.width() - 24.0 - actions_w).max(80.0), 34.0),
                                );
                                let resp = field_rect_resp(
                                    ui,
                                    field,
                                    "Rename",
                                    &mut extra.conv_edit_title,
                                    false,
                                    13.5,
                                );
                                if ui.memory(|m| m.focused()).is_none() {
                                    resp.request_focus();
                                }
                                let (o, _r, d) = conv_row_actions(ui, rect, i);
                                if o {
                                    open_sel = Some(i);
                                }
                                if d {
                                    del_sel = Some(i);
                                }
                                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                    cancel_rename = true;
                                } else if ui.input(|i| i.key_pressed(egui::Key::Enter))
                                    || resp.lost_focus()
                                {
                                    commit_rename = Some(i);
                                }
                            } else {
                                let c = &extra.conversations[i];
                                let (open, rename, del) = conversation_row(ui, c, i);
                                if open {
                                    open_sel = Some(i);
                                }
                                if rename {
                                    start_edit = Some(i);
                                    extra.conv_edit_title = c.title.clone();
                                }
                                if del {
                                    del_sel = Some(i);
                                }
                            }
                        }
                    });
                    ui.add_space(24.0);
                }

                // ── 行内动作落地 ──
                if let Some(i) = open_sel {
                    if i < extra.conversations.len() {
                        #[cfg(feature = "demo")]
                        {
                            let chat = extra.conversations[i].chat.clone();
                            let title = extra.conversations[i].title.clone();
                            for c in extra.conversations.iter_mut() {
                                if c.chat == chat {
                                    c.current = false;
                                }
                            }
                            extra.conversations[i].current = true;
                            note = Some(crate::i18n::tr_named("own.ai_settings.set_title_as_the_current_chat_demo", &[("title", &title)]));
                            changed = true;
                        }
                        #[cfg(not(feature = "demo"))]
                        {
                            let chat_id = extra.conversations[i].chat_id;
                            let id = extra.conversations[i].id.clone();
                            commands.push(SettingsCommand::AiConversationSetActive { chat_id, id });
                        }
                    }
                }
                if let Some(i) = commit_rename {
                    if i < extra.conversations.len() {
                        let title = extra.conv_edit_title.trim().to_owned();
                        if !title.is_empty() && title != extra.conversations[i].title {
                            #[cfg(feature = "demo")]
                            {
                                extra.conversations[i].title = title;
                                note = Some(crate::i18n::tr_owned(
                                    "own.legacy.renamed_local_record_only",
                                ));
                                changed = true;
                            }
                            #[cfg(not(feature = "demo"))]
                            {
                                commands.push(SettingsCommand::AiConversationRename {
                                    chat_id: extra.conversations[i].chat_id,
                                    id: extra.conversations[i].id.clone(),
                                    title,
                                });
                            }
                        }
                    }
                    extra.conv_edit = None;
                } else if cancel_rename {
                    extra.conv_edit = None;
                } else if let Some(i) = start_edit {
                    extra.conv_edit = Some(i);
                }
                if let Some(i) = del_sel {
                    extra.conv_delete = Some(i);
                }
            });
    });

    // ── 删除确认（window.confirm，这里用 ModalDialog）──
    if let Some(i) = extra.conv_delete {
        if i < extra.conversations.len() {
            let title = extra.conversations[i].title.clone();
            let mut close = false;
            let mut do_delete = false;
            let modal = egui::Modal::new(egui::Id::unique("ai_conv_delete_modal"))
                .frame(ai_modal_frame())
                .show(ui.ctx(), |ui| {
                    ui.set_width(340.0);
                    ai_modal_title(ui, "own.settings-misc.delete_conversation");
                    wrapped(
                        ui,
                        &crate::i18n::tr_named("own.ai_settings.delete_conversation_title_its_usage_records_will_also_be_deleted", &[("title", &title)]),
                        14.0,
                        theme::text_muted(),
                        0.0,
                    );
                    let (sec, pri) = ai_modal_actions(ui, "Delete", "Cancel");
                    if sec {
                        close = true;
                    }
                    if pri {
                        do_delete = true;
                    }
                });
            if modal.should_close() {
                close = true;
            }
            if do_delete {
                #[cfg(not(feature = "demo"))]
                {
                    commands.push(SettingsCommand::AiConversationDelete {
                        chat_id: extra.conversations[i].chat_id,
                        id: extra.conversations[i].id.clone(),
                    });
                }
                extra.conversations.remove(i);
                note = Some(crate::i18n::tr_named(
                    "own.ai_settings.chat_title_deleted",
                    &[("title", &title)],
                ));
                changed = true;
                close = true;
            }
            if close {
                extra.conv_delete = None;
            }
        } else {
            extra.conv_delete = None;
        }
    }

    out.back = back;
    out.commands = commands;
    out.changed = changed;
    out.note = note;
    out
}

/// 页头搜索框（w-56 rounded-lg border、左搜索图标、右侧清除）。返回内容是否变化。
fn conv_search_box(ui: &mut Ui, rect: Rect, query: &mut String) -> bool {
    ui.painter().rect_filled(rect, 8.0, theme::card_bg());
    ui.painter().rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    icons::paint(
        ui,
        Icon::Search,
        Rect::from_center_size(
            Pos2::new(rect.left() + 16.0, rect.center().y),
            Vec2::splat(14.0),
        ),
        theme::text_faint(),
    );
    let has_text = !query.is_empty();
    let right_pad = if has_text { 26.0 } else { 10.0 };
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 30.0, rect.top() + 5.0),
        Pos2::new(rect.right() - right_pad, rect.bottom() - 5.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let mut changed = child
        .add(
            egui::TextEdit::singleline(query)
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::same(0))
                .hint_text(crate::i18n::tr_owned("own.common.search_sessions"))
                .font(FontId::proportional(12.0))
                .desired_width(inner.width()),
        )
        .changed();
    if has_text {
        let clear = Rect::from_center_size(
            Pos2::new(rect.right() - 14.0, rect.center().y),
            Vec2::splat(16.0),
        );
        let resp = ui.interact(
            clear,
            ui.scope_id().with("conv_search_clear"),
            Sense::click(),
        );
        icons::paint(
            ui,
            Icon::Close,
            Rect::from_center_size(clear.center(), Vec2::splat(12.0)),
            if resp.hovered() {
                theme::text_muted()
            } else {
                theme::text_faint()
            },
        );
        if resp.clicked() {
            query.clear();
            changed = true;
        }
    }
    changed
}

/// 分组头：20px 灰圆底聊天图标 + 聊天名（可点）+ 右侧「N 个会话 · M 次请求」。
fn conv_group_header(ui: &mut Ui, title: &str, meta: &str) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
    let circle = Rect::from_center_size(
        Pos2::new(rect.left() + 10.0, rect.center().y),
        Vec2::splat(20.0),
    );
    ui.painter()
        .circle_filled(circle.center(), 10.0, field_bg());
    icons::paint(
        ui,
        Icon::MessagesSquare,
        Rect::from_center_size(circle.center(), Vec2::splat(12.0)),
        theme::text_muted(),
    );
    let name_font = FontId::proportional(14.0);
    let name_w = text_w(ui, title, name_font.clone());
    let name_pos = Pos2::new(rect.left() + 28.0, rect.center().y - 9.0);
    let name_hit = Rect::from_min_size(name_pos, Vec2::new(name_w.min(rect.width() - 160.0), 20.0));
    let name_resp = ui.interact(
        name_hit,
        ui.scope_id().with(("conv_group_open", title)),
        Sense::click(),
    );
    let name_color = if name_resp.hovered() {
        theme::brand()
    } else {
        theme::text_primary()
    };
    clipped_text(
        ui,
        name_pos,
        (rect.width() - 150.0).max(60.0),
        title,
        name_font,
        name_color,
    );
    right_text(
        ui,
        rect.right(),
        rect.center().y,
        meta,
        11.0,
        theme::text_faint(),
    );
    ui.add_space(8.0);
    name_resp.clicked()
}

/// 会话行右侧动作（打开 / 重命名 / 删除）。返回（打开, 重命名, 删除）。
fn conv_row_actions(ui: &mut Ui, row: Rect, idx: usize) -> (bool, bool, bool) {
    let del = Rect::from_min_size(
        Pos2::new(row.right() - 12.0 - 28.0, row.center().y - 14.0),
        Vec2::splat(28.0),
    );
    let ren = Rect::from_min_size(Pos2::new(del.left() - 30.0, del.top()), Vec2::splat(28.0));
    let open_w = text_w(ui, "BotOpen", FontId::proportional(12.0)) + 20.0;
    let open = Rect::from_min_size(
        Pos2::new(ren.left() - 4.0 - open_w, row.center().y - 13.0),
        Vec2::new(open_w, 26.0),
    );
    let open_resp = ui.interact(open, ui.scope_id().with(("conv_open", idx)), Sense::click());
    if open_resp.hovered() {
        ui.painter().rect_filled(open, 8.0, theme::list_hover());
    }
    let galley = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned("BotOpen"),
        FontId::proportional(12.0),
        theme::text_muted(),
    );
    ui.painter().galley(
        Pos2::new(
            open.center().x - galley.size().x * 0.5,
            open.center().y - galley.size().y * 0.5,
        ),
        galley,
        theme::text_muted(),
    );
    let rename = row_icon_btn(
        ui,
        ren,
        Icon::Pencil,
        false,
        ui.scope_id().with(("conv_rename", idx)),
    );
    let delete = row_icon_btn(
        ui,
        del,
        Icon::Trash2,
        true,
        ui.scope_id().with(("conv_del", idx)),
    );
    (open_resp.clicked(), rename, delete)
}

/// 会话行：当前标记 / 标题 / 用量 + 右侧动作。返回（打开, 重命名, 删除）。
fn conversation_row(ui: &mut Ui, c: &AiConversationEntry, idx: usize) -> (bool, bool, bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::hover());
    if c.current {
        let brand = theme::brand();
        let fill = Color32::from_rgba_unmultiplied(brand.r(), brand.g(), brand.b(), 20);
        // 卡片本身是 rounded-xl：高亮块左右缩 4pt + 圆角 8，避免方角盖住卡片圆角。
        ui.painter()
            .rect_filled(rect.shrink2(Vec2::new(4.0, 0.0)), 8.0, fill);
    }
    let x = rect.left() + 12.0;
    let name_w = clipped_text(
        ui,
        Pos2::new(x, rect.top() + 9.0),
        (rect.width() - 190.0).max(80.0),
        &c.title,
        FontId::proportional(14.0),
        theme::text_primary(),
    );
    if c.current {
        kit::tag(
            ui,
            Pos2::new(x + name_w + 4.0, rect.top() + 10.0),
            "own.common.current",
            theme::brand_softer(),
            theme::brand(),
        );
    }
    clipped_text(
        ui,
        Pos2::new(x, rect.top() + 31.0),
        (rect.width() - 190.0).max(80.0),
        &crate::i18n::tr_fmt(
            "own.ai_settings.requests",
            &[c.requests.to_string(), c.updated.to_string()],
        ),
        FontId::proportional(11.0),
        theme::text_faint(),
    );
    conv_row_actions(ui, rect, idx)
}
