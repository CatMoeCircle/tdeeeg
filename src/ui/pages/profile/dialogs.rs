//! 资料页弹窗：私密聊天卡 / 编辑联系人 / 会话密钥 / 自动删除。

use super::bot_add::{bot_add_dialog, BotAddData, BotTargetChat};
use super::paint::{
    card_border, card_glass, galley_w, paint_hex_block, paint_identicon, paint_text,
};
use super::state::{ProfileOutcome, ProfileUiAction, ProfileUiState};
use crate::data::emoji::EmojiRef;
use crate::store::profile::{ProfileData, ProfileDialog, ProfileKind};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit;
use crate::ui::components::sticker;
use crate::ui::overlays::emoji_picker;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

pub(super) fn secret_chat_card(
    ui: &mut Ui,
    data: &ProfileData,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
) {
    ui.add_space(8.0);
    let width = ui.available_width();
    let side = if width >= 220.0 { 16.0 } else { 0.0 };
    let (slot, _) = ui.allocate_exact_size(Vec2::new(width, 132.0), Sense::hover());
    let card = Rect::from_min_size(
        Pos2::new(slot.left() + side, slot.top()),
        Vec2::new(width - side * 2.0, 132.0),
    );
    ui.painter().rect_filled(card, 16.0, card_glass());
    ui.painter().rect_stroke(
        card,
        16.0,
        Stroke::new(1.0, card_border()),
        StrokeKind::Inside,
    );
    secret_row(
        ui,
        Rect::from_min_size(card.min, Vec2::new(card.width(), 66.0)),
        Icon::TimerReset,
        &secret_ttl_title(),
        &auto_delete_label(
            state
                .auto_delete_override
                .unwrap_or(data.auto_delete_seconds),
        ),
        ProfileDialog::AutoDelete,
        0,
        state,
        out,
    );
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(card.left(), card.top() + 66.0),
            Vec2::new(card.width(), 1.0),
        ),
        0.0,
        theme::divider(),
    );
    secret_row(
        ui,
        Rect::from_min_size(
            Pos2::new(card.left(), card.top() + 66.0),
            Vec2::new(card.width(), 66.0),
        ),
        Icon::KeyRound,
        &crate::i18n::tr("EncryptionKey", "EncryptionKey"),
        &crate::i18n::tr_owned("own.common.view_the_visualization_of_the_end_to_end_encryption_key"),
        ProfileDialog::SecretKey,
        1,
        state,
        out,
    );
}

fn secret_row(
    ui: &mut Ui,
    rect: Rect,
    icon: Icon,
    title: &str,
    subtitle: &str,
    dialog: ProfileDialog,
    index: usize,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
) {
    let resp = ui.interact(
        rect,
        ui.scope_id().with(("profile_secret_row", index)),
        Sense::click(),
    );
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect.shrink(1.0), 12.0, theme::list_hover());
    }
    icons::paint(
        ui,
        icon,
        Rect::from_min_size(
            Pos2::new(rect.left() + 14.0, rect.center().y - 10.0),
            Vec2::splat(20.0),
        ),
        theme::text_faint(),
    );
    let text_x = rect.left() + 46.0;
    let max_w = (rect.right() - 48.0 - text_x).max(24.0);
    paint_text(
        ui,
        Pos2::new(text_x, rect.center().y - 17.0),
        title,
        14.0,
        theme::text_primary(),
        max_w,
    );
    paint_text(
        ui,
        Pos2::new(text_x, rect.center().y + 5.0),
        subtitle,
        12.0,
        theme::text_faint(),
        max_w,
    );
    icons::paint(
        ui,
        Icon::ChevronRight,
        Rect::from_center_size(
            Pos2::new(rect.right() - 22.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        theme::text_faint(),
    );
    if resp.clicked() {
        state.dialog = dialog;
        out.push(ProfileUiAction::OpenDialog(dialog));
    }
}

/// 把资料页标题拆成「名 / 姓」预填编辑联系人弹窗（只有一个词时整串当名）。
fn split_contact_name(title: &str) -> (String, String) {
    let title = title.trim();
    match title.rsplit_once(' ') {
        Some((first, last)) if !first.trim().is_empty() && !last.trim().is_empty() => {
            (first.trim().to_owned(), last.trim().to_owned())
        }
        _ => (title.to_owned(), String::new()),
    }
}

/// 编辑联系人弹窗（改通讯录里的名 / 姓，保存走）。
///
/// 输入框内容放 ctx 临时数据（与自动删除弹窗同款：按资料 id 只灌一次，之后保留用户输入）。
fn contact_edit_dialog(
    ctx: &egui::Context,
    data: &ProfileData,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
) {
    let first_id = egui::Id::unique("profile-contact-first");
    let last_id = egui::Id::unique("profile-contact-last");
    let save_id = egui::Id::unique("profile-contact-save");
    let close_id = egui::Id::unique("profile-contact-close");
    let seeded_id = egui::Id::unique("profile-contact-seeded");
    let seeded = ctx.data(|d| d.get_temp::<i64>(seeded_id)).unwrap_or(0);
    if seeded != data.id {
        let (first, last) = split_contact_name(&data.title);
        ctx.data_mut(|d| {
            d.insert_temp(first_id, first);
            d.insert_temp(last_id, last);
            d.insert_temp(seeded_id, data.id);
            d.insert_temp(save_id, false);
            d.insert_temp(close_id, false);
        });
    }
    let labels = (
        crate::i18n::tr_owned("FirstNameSmall"),
        crate::i18n::tr_owned("LastNameSmall"),
        crate::i18n::tr_owned("Save"),
        crate::i18n::tr_owned("Cancel"),
    );
    let result = settings_kit::modal_dialog(
        ctx,
        "profile-edit-contact",
        &crate::i18n::tr_owned("EditContact"),
        420.0,
        |ui: &mut Ui| {
            let mut first = ui
                .data(|d| d.get_temp::<String>(first_id))
                .unwrap_or_default();
            let mut last = ui
                .data(|d| d.get_temp::<String>(last_id))
                .unwrap_or_default();
            paragraph(ui, &labels.0, 12.0, theme::text_faint());
            ui.add(
                egui::TextEdit::singleline(&mut first)
                    .hint_text("First name")
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(8.0);
            paragraph(ui, &labels.1, 12.0, theme::text_faint());
            ui.add(
                egui::TextEdit::singleline(&mut last)
                    .hint_text("Last name")
                    .desired_width(f32::INFINITY),
            );
            ui.data_mut(|d| {
                d.insert_temp(first_id, first);
                d.insert_temp(last_id, last);
            });
        },
        Some(|ui: &mut Ui| -> settings_kit::ModalChoice {
            if settings_kit::small_button(&mut *ui, &labels.2, true) {
                ui.data_mut(|d| d.insert_temp(save_id, true));
            }
            if settings_kit::small_button(&mut *ui, &labels.3, false) {
                ui.data_mut(|d| d.insert_temp(close_id, true));
            }
            settings_kit::ModalChoice::None
        }),
    );
    let save = ctx.data(|d| d.get_temp::<bool>(save_id)).unwrap_or(false);
    let close = ctx.data(|d| d.get_temp::<bool>(close_id)).unwrap_or(false);
    let first = ctx
        .data(|d| d.get_temp::<String>(first_id))
        .unwrap_or_default();
    let last = ctx
        .data(|d| d.get_temp::<String>(last_id))
        .unwrap_or_default();
    ctx.data_mut(|d| {
        d.insert_temp(save_id, false);
        d.insert_temp(close_id, false);
    });
    if save {
        // 下次打开重新按最新标题预填（addContact 回复 / updateUser 会更新 data.title）。
        ctx.data_mut(|d| d.insert_temp(seeded_id, 0i64));
        let first = first.trim();
        let last = last.trim();
        if !first.is_empty() || !last.is_empty() {
            out.push(ProfileUiAction::SaveContact {
                user_id: data.id,
                first_name: first.to_owned(),
                last_name: last.to_owned(),
            });
            out.note = Some(crate::i18n::tr_owned("own.profile.contact_updated"));
            state.close_dialog();
        }
        return;
    }
    if result.closed || close {
        state.close_dialog();
    }
}

pub(super) fn profile_dialog_ui(
    ctx: &egui::Context,
    data: &ProfileData,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
    bot_targets: &[BotTargetChat],
) {
    match state.dialog {
        ProfileDialog::None => {}
        ProfileDialog::BotAddToGroup => {
            // 候选由 App 过滤（app::bot_add 是权限判定的唯一出处）；机器人名字与
            // can_join_groups 取当前打开的这份资料。
            let bot = BotAddData {
                bot_user_id: state.bot_add.bot_user_id,
                bot_name: &data.title,
                bot_accent: data.accent,
                bot_photo: data.photo.as_ref(),
                can_join_groups: data
                    .bot
                    .as_ref()
                    .map(|panel| panel.can_join_groups)
                    .unwrap_or(false),
                targets: bot_targets,
            };
            bot_add_dialog(ctx, &bot, state, out);
        }
        ProfileDialog::ReportChat => {
            super::report_chat::report_chat_dialog(ctx, data, &mut state.report_chat, out)
        }
        ProfileDialog::SecretKey => secret_key_dialog(ctx, data, state, out),
        ProfileDialog::AutoDelete => auto_delete_dialog(ctx, data, state, out),
        ProfileDialog::EditContact => contact_edit_dialog(ctx, data, state, out),
        ProfileDialog::ProtectedContent { enable } => {
            protected_content_dialog(ctx, state, out, enable)
        }
        ProfileDialog::GiftDetail => {
            if let Some(gift) = state.gift_detail.clone() {
                if crate::ui::components::gift::detail_dialog(ctx, &gift) {
                    state.close_dialog();
                }
            } else {
                state.close_dialog();
            }
        }
        ProfileDialog::EmojiStatus => {
            let loading = state.emoji_status_loading;
            let skip_outside_click = state.emoji_picker_just_opened;
            state.emoji_picker_just_opened = false;
            let actions = if skip_outside_click {
                Vec::new()
            } else if let Some(picker) = state.emoji_picker.as_mut() {
                emoji_picker::show_overlay(
                    ctx,
                    picker,
                    &emoji_picker::PickerOptions {
                        loading,
                        ..Default::default()
                    },
                )
            } else {
                Vec::new()
            };
            for action in actions {
                match action {
                    emoji_picker::Action::Select {
                        value: EmojiRef::Custom(id),
                        ..
                    } => {
                        state.close_dialog();
                        out.push(ProfileUiAction::SetEmojiStatus(Some(id)));
                    }
                    emoji_picker::Action::ClearStatus { .. } => {
                        state.close_dialog();
                        out.push(ProfileUiAction::SetEmojiStatus(None));
                    }
                    emoji_picker::Action::Search { query, .. } => {
                        out.push(ProfileUiAction::SearchEmojiStatuses(query))
                    }
                    emoji_picker::Action::LoadMore => {
                        out.push(ProfileUiAction::LoadMoreEmojiStatuses)
                    }
                    emoji_picker::Action::Close => state.close_dialog(),
                    _ => {}
                }
            }
        }
    }
}

fn secret_key_dialog(
    ctx: &egui::Context,
    data: &ProfileData,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
) {
    let name = if data.title.trim().is_empty() {
        crate::i18n::tr_owned("own.common.them")
    } else {
        data.title.clone()
    };
    let key_id = egui::Id::unique("profile-secret-key-bytes");
    let name_id = egui::Id::unique("profile-secret-key-name");
    let external_id = egui::Id::unique("profile-secret-key-external");
    let close_id = egui::Id::unique("profile-secret-key-close");
    ctx.data_mut(|d| {
        d.insert_temp(key_id, data.secret_key.clone());
        d.insert_temp(name_id, name);
        d.insert_temp(external_id, false);
        d.insert_temp(close_id, false);
    });
    // 加密密钥的标题与正文都走语言包 key（EncryptionKey / EncryptionKeyDescription）。
    let title = crate::i18n::tr("EncryptionKey", "EncryptionKey");
    let result = settings_kit::modal_dialog(
        ctx,
        "profile-secret-key",
        &title,
        520.0,
        |ui: &mut Ui| {
            ui.vertical_centered(|ui: &mut Ui| {
                let key = ui
                    .data(|d| {
                        d.get_temp::<Option<Vec<u8>>>(egui::Id::unique("profile-secret-key-bytes"))
                    })
                    .flatten();
                let name = ui
                    .data(|d| d.get_temp::<String>(egui::Id::unique("profile-secret-key-name")))
                    .unwrap_or_default();
                if let Some(bytes) = key.as_deref() {
                    let (identicon_slot, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 140.0),
                        Sense::hover(),
                    );
                    let identicon =
                        Rect::from_center_size(identicon_slot.center(), Vec2::splat(140.0));
                    paint_identicon(ui, identicon, bytes);
                    ui.add_space(16.0);
                    paint_hex_block(ui, bytes);
                    ui.add_space(16.0);
                    // 官方正文（EncryptionKeyDescription）：{0} / {1} 都是对端名字。
                    // 官方正文末尾那句「Learn more at telegram.org」由下面的链接行承担，
                    // 正文里去掉它，否则同一句话会在弹窗里出现两遍。
                    paragraph(
                        ui,
                        &encryption_key_description(&name),
                        14.0,
                        theme::text_muted(),
                    );
                    ui.add_space(14.0);
                    let label =
                        crate::i18n::tr_owned("own.common.learn_more_at_telegram_org");
                    let w = galley_w(ui, &label, 13.0);
                    let (row, resp) =
                        ui.allocate_exact_size(Vec2::new(w + 20.0, 20.0), Sense::click());
                    paint_text(
                        ui,
                        Pos2::new(row.left(), row.top() + 2.0),
                        &label,
                        13.0,
                        theme::brand(),
                        w + 1.0,
                    );
                    icons::paint(
                        ui,
                        Icon::ExternalLink,
                        Rect::from_min_size(
                            Pos2::new(row.left() + w + 4.0, row.top() + 3.0),
                            Vec2::splat(14.0),
                        ),
                        theme::brand(),
                    );
                    if resp.clicked() {
                        ui.data_mut(|d| {
                            d.insert_temp(egui::Id::unique("profile-secret-key-external"), true)
                        });
                    }
                } else {
                    ui.add_space(8.0);
                    let (rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
                    icons::paint(
                        ui,
                        Icon::KeyRound,
                        Rect::from_center_size(rect.center(), Vec2::splat(40.0)),
                        theme::text_faint(),
                    );
                    ui.add_space(12.0);
                    paragraph(
                        ui,
                        &crate::i18n::tr_owned(
                            "own.common.encryption_key_is_not_available_yet",
                        ),
                        14.0,
                        theme::text_muted(),
                    );
                }
            });
        },
        Some(|ui: &mut Ui| -> settings_kit::ModalChoice {
            if settings_kit::small_button(&mut *ui, &crate::i18n::tr("Close", "Close"), false) {
                ui.data_mut(|d| d.insert_temp(egui::Id::unique("profile-secret-key-close"), true));
            }
            settings_kit::ModalChoice::None
        }),
    );
    let external = ctx
        .data(|d| d.get_temp::<bool>(external_id))
        .unwrap_or(false);
    let close = ctx.data(|d| d.get_temp::<bool>(close_id)).unwrap_or(false);
    ctx.data_mut(|d| {
        d.insert_temp(key_id, Option::<Vec<u8>>::None);
        d.insert_temp(name_id, String::new());
        d.insert_temp(external_id, false);
        d.insert_temp(close_id, false);
    });
    if external {
        out.push(ProfileUiAction::OpenExternal(
            "https://telegram.org/".to_owned(),
        ));
    }
    if result.closed || close {
        state.close_dialog();
    }
}

/// 秘密聊天的阅后即焚计时器标题（资料页秘密聊天卡第一行 / 自动删除弹窗共用）。
///
/// key：`MessageLifetime`（en: Self-Destruct Timer）。秘密聊天的档位也落到这个 key。
pub(super) fn secret_ttl_title() -> String {
    crate::i18n::tr("MessageLifetime", "MessageLifetime")
}

/// 自动删除弹窗的标题：秘密聊天用阅后即焚计时器，其它会话仍是「自动删除消息」。
///
/// 秘密聊天的档位用 `MessageLifetime` 这个 key。
pub(super) fn auto_delete_dialog_title(kind: ProfileKind) -> String {
    if kind == ProfileKind::Secret {
        secret_ttl_title()
    } else {
        crate::i18n::tr("AutoDeleteMessages", "AutoDeleteMessages")
    }
}

/// 加密密钥弹窗正文。
///
/// 官方模板里的 `**{0}**` 是加粗标记、`{1}` 与 `{0}` 是同一个对端名字；纯文本段落里
/// 不能带 `**`，所以两个占位符统一替换成名字后再把残留的 `**` 去掉。
///
/// 模板最后一段「Learn more at telegram.org」由弹窗底部那行可点击链接承担，这里删掉，
/// 否则同一句话会出现两次。
pub(super) fn encryption_key_description(name: &str) -> String {
    let template = crate::i18n::tr(
        "EncryptionKeyDescription",
        "这是您与“**{0}**”私密对话加密密钥的可视化图片。\n\n如果这张图片看起来和 **{1}** 设备上的图片完全一致，端到端加密则是安全的。\n\n了解更多请前往 telegram.org",
    );
    let text = template
        .replace("**{0}**", name)
        .replace("**{1}**", name)
        .replace("{0}", name)
        .replace("{1}", name)
        .replace("**", "");
    // 去掉末尾的「了解更多…」段（最后两个换行之后的部分），保留前面两段。
    match text.rfind("\n\n") {
        Some(index) if text[index + 2..].contains("telegram.org") => text[..index].to_string(),
        _ => text,
    }
}

fn auto_delete_dialog(
    ctx: &egui::Context,
    data: &ProfileData,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
) {
    let name = if data.title.trim().is_empty() {
        crate::i18n::tr_owned("own.common.them")
    } else {
        data.title.clone()
    };
    let current = state
        .auto_delete_override
        .unwrap_or(data.auto_delete_seconds);
    let name_id = egui::Id::unique("profile-auto-delete-name");
    let selected_id = egui::Id::unique("profile-auto-delete-selected");
    let events_id = egui::Id::unique("profile-auto-delete-events");
    let close_id = egui::Id::unique("profile-auto-delete-close");
    ctx.data_mut(|d| {
        d.insert_temp(name_id, name);
        d.insert_temp(selected_id, current);
        d.insert_temp(events_id, Vec::<(u32, String)>::new());
        d.insert_temp(close_id, false);
    });
    let kind = data.kind;
    let title = auto_delete_dialog_title(kind);
    let result = settings_kit::modal_dialog(
        ctx,
        "profile-auto-delete",
        &title,
        460.0,
        |ui: &mut Ui| {
            let name = ui
                .data(|d| d.get_temp::<String>(egui::Id::unique("profile-auto-delete-name")))
                .unwrap_or_default();
            // 标题已经说明是「阅后即焚计时器」还是「自动删除」，正文不重复术语。
            paragraph(
                ui,
                &crate::i18n::tr_owned("own.profile.once_set_new_messages_between_you_and_name_will_be_automatically")
                    .replace("{name}", &name),
                12.0,
                theme::text_faint(),
            );
            ui.add_space(10.0);
            // 秘密聊天 21 档、其它会话 17 档
            // 整列必然高于 settings_kit::modal_dialog 的内容区，滚动交给那里的
            // ScrollArea（settings_kit.rs 的 kit_modal_body）。行宽先扣掉滚动条占位：
            // 内容被 ScrollArea 裁剪后 available_width 仍按完整宽度算，不扣的话行尾
            // 的勾会被压在滚动条下面。
            let scrollbar_w = if ui.spacing().scroll.floating {
                ui.spacing().scroll.floating_allocated_width
            } else {
                ui.spacing().scroll.bar_width
            };
            // 当前选中档位（可能是列表末尾的 1 周 / 365 天）要在打开后的第一帧就可见，
            // 否则用户会以为当前是「关闭」。只在本次绘制里滚一次，不跟用户后续滚动打架。
            let mut selected_scrolled = false;
            for seconds in ttl_options(kind) {
                let selected = ui
                    .data(|d| d.get_temp::<u32>(egui::Id::unique("profile-auto-delete-selected")))
                    .unwrap_or(0);
                let is_selected = selected == *seconds;
                let (rect, resp) = ui.allocate_exact_size(
                    Vec2::new((ui.available_width() - scrollbar_w).max(120.0), 44.0),
                    Sense::click(),
                );
                if is_selected && !selected_scrolled {
                    ui.scroll_to_rect(rect, Some(egui::Align::Center));
                    selected_scrolled = true;
                }
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 10.0, theme::list_hover());
                }
                let localized = format_ttl(*seconds);
                paint_text(
                    ui,
                    Pos2::new(rect.left() + 12.0, rect.center().y - 8.0),
                    &localized,
                    14.0,
                    if is_selected {
                        theme::brand()
                    } else {
                        theme::text_primary()
                    },
                    rect.width() - 48.0,
                );
                if is_selected {
                    icons::paint(
                        ui,
                        Icon::Check,
                        Rect::from_center_size(
                            Pos2::new(rect.right() - 22.0, rect.center().y),
                            Vec2::splat(18.0),
                        ),
                        theme::brand(),
                    );
                }
                if resp.clicked() {
                    ui.data_mut(|d| {
                        d.insert_temp(egui::Id::unique("profile-auto-delete-selected"), *seconds);
                        let events_id = egui::Id::unique("profile-auto-delete-events");
                        let mut events = d
                            .get_temp::<Vec<(u32, String)>>(events_id)
                            .unwrap_or_default();
                        events.push((*seconds, localized));
                        d.insert_temp(events_id, events);
                    });
                }
            }
        },
        Some(|ui: &mut Ui| -> settings_kit::ModalChoice {
            if settings_kit::small_button(&mut *ui, &crate::i18n::tr("Close", "Close"), false) {
                ui.data_mut(|d| d.insert_temp(egui::Id::unique("profile-auto-delete-close"), true));
            }
            settings_kit::ModalChoice::None
        }),
    );
    let events = ctx
        .data(|d| d.get_temp::<Vec<(u32, String)>>(events_id))
        .unwrap_or_default();
    let close = ctx.data(|d| d.get_temp::<bool>(close_id)).unwrap_or(false);
    ctx.data_mut(|d| {
        d.insert_temp(name_id, String::new());
        d.insert_temp(selected_id, 0);
        d.insert_temp(events_id, Vec::<(u32, String)>::new());
        d.insert_temp(close_id, false);
    });
    for (seconds, label) in events {
        state.auto_delete_override = Some(seconds);
        out.push(ProfileUiAction::SetAutoDeleteSeconds(seconds));
        // 术语跟着入口走：秘密聊天是「阅后即焚计时器」，其它会话才是「自动删除」。
        out.note = Some(format!("{}：{label}", auto_delete_dialog_title(data.kind)));
    }
    if result.closed || close {
        state.close_dialog();
    }
}

// ── 禁用 / 允许分享确认弹窗────────────

/// 横幅动画（112pt 动画 + 上下 24pt，贴卡片边）。
const TGS_DISABLE_SHARING: &str = "assets/animations/DisableSharing.tgs";

/// 「禁用分享」的三条限制（rows：CameraOff / Ban / Save；文案走
/// DisableSharingInfoHeader1..3 / DisableSharingInfoText1..3）。
const PROTECTED_ROWS: [(Icon, &str, &str, &str, &str); 3] = [
    (
        Icon::CameraOff,
        "DisableSharingInfoHeader1",
        "DisableSharingInfoHeader1",
        "DisableSharingInfoText1",
        "在本会话中禁用截屏与录屏。",
    ),
    (
        Icon::Ban,
        "DisableSharingInfoHeader2",
        "DisableSharingInfoHeader2",
        "DisableSharingInfoText2",
        "禁止将消息转发到其它会话。",
    ),
    (
        Icon::Save,
        "DisableSharingInfoHeader3",
        "DisableSharingInfoHeader3",
        "DisableSharingInfoText3",
        "禁止复制文本、保存照片和视频。",
    ),
];

/// 确认后要提交的 `has_protected_content`：允许分享 = false，禁用分享 = true。
pub(super) fn protected_content_target(enable: bool) -> bool {
    !enable
}

fn protected_content_banner(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 160.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::banner_bg());
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(rect.left(), rect.bottom() - 1.0),
            Vec2::new(rect.width(), 1.0),
        ),
        0.0,
        theme::divider(),
    );
    let center = rect.center();
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_center_size(center, Vec2::splat(112.0)))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    sticker::asset(&mut child, TGS_DISABLE_SHARING, 112.0);
}

/// 横幅下的居中标题。
///
/// 官方 DisableSharingPopup 在动画下方还有一行 `DisableSharingInfoHeader` 标题
/// （Telegram Desktop `boostCenteredTitle` = 17px semibold）。这行是弹窗主标题，
/// 标题栏因此不再重复同一句话。
fn protected_content_heading(ui: &mut Ui, text: &str) {
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 20,
            right: 20,
            top: 16,
            bottom: 0,
        })
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(text)
                        .font(theme::bold_font(17.0))
                        .color(theme::text_primary()),
                );
            });
        });
}

/// 一行限制说明：24pt 图标 + 15pt 标题 + 14pt 副文案。
fn protected_content_row(ui: &mut Ui, icon: Icon, title: &str, about: &str) {
    const ICON: f32 = 24.0;
    const GAP: f32 = 16.0;
    let text_w = (ui.available_width() - ICON - GAP).max(60.0);
    let title_galley = ui.painter().layout(
        title.to_string(),
        FontId::proportional(15.0),
        theme::text_primary(),
        text_w,
    );
    let about_galley = ui.painter().layout(
        about.to_string(),
        FontId::proportional(14.0),
        theme::text_muted(),
        text_w,
    );
    let title_h = title_galley.size().y;
    let (row, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), title_h + 2.0 + about_galley.size().y),
        Sense::hover(),
    );
    icons::paint(
        ui,
        icon,
        Rect::from_min_size(Pos2::new(row.left(), row.top()), Vec2::splat(ICON)),
        theme::text_primary(),
    );
    let text_x = row.left() + ICON + GAP;
    ui.painter().galley(
        Pos2::new(text_x, row.top()),
        title_galley.clone(),
        theme::text_primary(),
    );
    ui.painter().galley(
        Pos2::new(text_x, row.top() + title_h + 2.0),
        about_galley,
        theme::text_muted(),
    );
}

/// 底部整宽胶囊主按钮。
fn protected_content_confirm_button(ui: &mut Ui, label: &str) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::click());
    let fill = if resp.hovered() {
        theme::blend(theme::brand(), Color32::WHITE, 0.12)
    } else {
        theme::brand()
    };
    ui.painter().rect_filled(rect, 18.0, fill);
    let color = theme::on_brand();
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(14.0), color);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
    resp.clicked()
}

/// 禁用 / 允许分享的确认弹窗。
///
/// 结构：顶部 112pt 横幅动画 → 居中标题 → 「禁用分享」时三行限制说明 → 底部整宽品牌按钮。
/// 允许分享（`enable = true`）没有说明行。
fn protected_content_dialog(
    ctx: &egui::Context,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
    enable: bool,
) {
    let heading = if enable {
        crate::i18n::tr("EnableSharing", "允许分享")
    } else {
        crate::i18n::tr("DisableSharingInfoHeader", "DisableSharingInfoButton")
    };
    let button = if enable {
        crate::i18n::tr("EnableSharing", "允许分享")
    } else {
        crate::i18n::tr("DisableSharingInfoButton", "DisableSharingInfoButton")
    };
    let result = settings_kit::modal_dialog_spec(
        ctx,
        settings_kit::ModalSpec {
            id: "profile-protected-content",
            // 主标题画在横幅下方（官方结构）；标题栏仍保留 56pt 与关闭钮，但不再重复标题。
            title: "",
            with_back: false,
            width: 448.0,
            // 横幅贴卡片边（px-6 灰底条），说明块自己带 px-5 py-4。
            pad: 0.0,
            min_body: 0.0,
            divider: true,
        },
        |ui| {
            protected_content_banner(ui);
            protected_content_heading(ui, &heading);
            if enable {
                return;
            }
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 20,
                    right: 20,
                    top: 16,
                    bottom: 16,
                })
                .show(ui, |ui| {
                    for (index, (icon, title_key, title_fallback, about_key, about_fallback)) in
                        PROTECTED_ROWS.iter().enumerate()
                    {
                        if index > 0 {
                            ui.add_space(16.0);
                        }
                        protected_content_row(
                            ui,
                            *icon,
                            &crate::i18n::tr(title_key, title_fallback),
                            &crate::i18n::tr(about_key, about_fallback),
                        );
                    }
                });
        },
        Some(|ui: &mut Ui| -> settings_kit::ModalChoice {
            if protected_content_confirm_button(ui, &button) {
                settings_kit::ModalChoice::Primary
            } else {
                settings_kit::ModalChoice::None
            }
        }),
    );
    if result.primary {
        state.close_dialog();
        out.push(ProfileUiAction::ToggleProtectedContent(
            protected_content_target(enable),
        ));
    } else if result.closed {
        state.close_dialog();
    }
}

fn paragraph(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let mut job = egui::text::LayoutJob::single_section(
        crate::i18n::tr_owned(text),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = ui.available_width().max(40.0);
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    let size = galley.size();
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().galley(rect.min, galley, color);
}

/// 秘密聊天「阅后即焚计时器」档位（秒）。
/// 0–15 秒逐档，再加 30 秒 / 1 分钟 / 1 小时 / 1 天 / 1 周，共 21 档。
const SECRET_TTL_OPTIONS: [u32; 21] = [
    0,
    1,
    2,
    3,
    4,
    5,
    6,
    7,
    8,
    9,
    10,
    11,
    12,
    13,
    14,
    15,
    30,
    60,
    60 * 60,
    60 * 60 * 24,
    60 * 60 * 24 * 7,
];

/// 资料页「自动删除消息」档位（秒）：
/// 0 / 1–7 天 / 14 / 21 / 31 / 62 / 93 / 124 / 155 / 186 / 365 天，共 17 档。
const AUTO_DELETE_OPTIONS: [u32; 17] = [
    0,
    60 * 60 * 24,
    60 * 60 * 24 * 2,
    60 * 60 * 24 * 3,
    60 * 60 * 24 * 4,
    60 * 60 * 24 * 5,
    60 * 60 * 24 * 6,
    60 * 60 * 24 * 7,
    60 * 60 * 24 * 7 * 2,
    60 * 60 * 24 * 7 * 3,
    60 * 60 * 24 * 31,
    60 * 60 * 24 * 31 * 2,
    60 * 60 * 24 * 31 * 3,
    60 * 60 * 24 * 31 * 4,
    60 * 60 * 24 * 31 * 5,
    60 * 60 * 24 * 31 * 6,
    60 * 60 * 24 * 365,
];

/// 按会话类型取档位表。
///
/// - 秘密聊天 → 秘密档位（21 档）；
/// - 其余会话 → 自动删除档位（17 档）。
///
/// 为什么普通会话取自动删除档位而不是普通计时器：普通计时器只有 0 / 1 天 / 7 天三档，
/// 是会话内计时器的口径。本项目的自动删除弹窗挂在资料页，故按资料页入口取自动删除档位，
/// 秘密聊天取秘密档位。
pub(super) fn ttl_options(kind: ProfileKind) -> &'static [u32] {
    match kind {
        ProfileKind::Secret => &SECRET_TTL_OPTIONS,
        _ => &AUTO_DELETE_OPTIONS,
    }
}

/// 单条时长文案：取语言包复数条目，按当前语言的 CLDR 规则选形并替换数量占位符。
/// 打包英文 / 缓存语言包用 `{0}`，TDLib 直连的原始值可能是 `{n}`，解析后的六形态
/// 两种都能填。
pub(super) fn ttl_unit(key: &str, fallback: &str, count: u64) -> String {
    let count = count.min(i64::MAX as u64) as i64;
    crate::i18n::tr_plural(key, fallback, count)
}

/// 时长文案：
///
/// - 0 → `ShortMessageLifetimeForever`（zh「关闭」/ en "Off"）；
/// - 其它 → 语言包复数条目 `Seconds` / `Minutes` / `Hours` / `Days` / `Weeks` /
///   `Months` / `Years`（zh「{0} 天」、en "{0} days"），不再自造「1 天」这类中文。
///
/// < 1 天按小时、< 1 周按天、< 31 天按周（整除）或
/// 「N 周 M 天」、< 365 天按月。31 天因此显示成「1 个月」。
pub(super) fn format_ttl(seconds: u32) -> String {
    if seconds == 0 {
        return crate::i18n::tr("ShortMessageLifetimeForever", "Close");
    }
    let unit = ttl_unit;
    let ttl = seconds as u64;
    if ttl < 60 {
        return unit("Seconds", "{0} 秒", ttl);
    }
    if ttl < 60 * 60 {
        return unit("Minutes", "{0} 分钟", ttl / 60);
    }
    if ttl < 60 * 60 * 24 {
        return unit("Hours", "{0} 小时", ttl / 60 / 60);
    }
    if ttl < 60 * 60 * 24 * 7 {
        return unit("Days", "{0} 天", ttl / 60 / 60 / 24);
    }
    if ttl < 60 * 60 * 24 * 31 {
        let days = ttl / 60 / 60 / 24;
        if ttl % 7 == 0 {
            return unit("Weeks", "{0} 周", days / 7);
        }
        return format!(
            "{} {}",
            unit("Weeks", "{0} 周", days / 7),
            unit("Days", "{0} 天", days % 7)
        );
    }
    if ttl < 60 * 60 * 24 * 365 {
        return unit("Months", "{0} 个月", ttl / 60 / 60 / 24 / 31);
    }
    unit("Years", "{0} 年", ttl / 60 / 60 / 24 / 365)
}

/// 资料页秘密聊天卡行尾的当前时长（= [`format_ttl`]；保留旧名给单测与调用点）。
pub(super) fn auto_delete_label(seconds: u32) -> String {
    format_ttl(seconds)
}
