//! 转发/分享弹窗与发送按钮右键菜单（含菜单线程局部状态）。

use std::cell::RefCell;

use eframe::egui::{self, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::data::icons::Icon;
use crate::store::message::MessageView;
use crate::store::models::ChatItem;
use crate::ui::pages::message::schedule_dialog::ScheduleRequest;

use crate::theme;
use crate::ui::components::icons;
use crate::ui::components::settings_kit::{self, ModalChoice, ModalOutcome};

use super::common::{chat_row, note, text_field, visible_chats};
use super::state::{ForwardDraft, ForwardOptions, P0Action, P0Data};

pub(super) fn render_forward(
    ctx: &egui::Context,
    draft: &mut ForwardDraft,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    let draft_cell = RefCell::new(std::mem::take(draft));
    let actions_out = RefCell::new(Vec::new());
    let share_link = draft_cell.borrow().share_link.clone();
    let has_caption = share_link.is_none()
        && draft_cell.borrow().message_ids.iter().any(|id| {
            data.messages
                .iter()
                .find(|message| message.id == *id)
                .is_some_and(message_has_caption)
        });
    let chats = data.forward_chats;
    // 权限 / 成员状态变化后，已经勾选但不再允许发言的目标不能还留着触发发送。
    draft_cell
        .borrow_mut()
        .selected
        .retain(|id| chats.iter().any(|chat| chat.id == *id));
    let mut outcome = settings_kit::modal_dialog(
        ctx,
        "p0-forward-message",
        // ChooseChatsPopup 的分享模式标题（Strings.ShareSendTo）。
        &crate::i18n::tr("ShareSendTo", "ShareSendTo"),
        460.0,
        |ui| {
            let mut draft = draft_cell.borrow_mut();
            text_field(
                &mut *ui,
                "forward-search",
                &mut draft.query,
                "Search",
                false,
                128,
                -1.0,
            );
            ui.add_space(6.0);
            if draft.share_link.is_none() {
                note(
                    &mut *ui,
                    &crate::i18n::tr_owned("own.overlays.messages_selected_e7ac3190")
                        .replacen("{}", &draft.message_ids.len().to_string(), 1),
                    theme::text_faint(),
                );
            }
            ui.add_space(2.0);
            let chats = visible_chats(data.forward_chats, &draft.query, data.selected_chat);
            if chats.is_empty() {
                note(&mut *ui, "own.overlays.o_chats_to_forward_to_e516b340", theme::text_muted());
            } else {
                // 列表放在固定高度的内层滚动区：外层 modal body 因此不会长出滚动条，
                // 卡片宽度不会被滚动条撑宽（否则右侧会多出 20+ 的空白，和底栏对不齐）。
                let budget =
                    (ctx.viewport_rect().height() * 0.85 - 56.0 - 64.0 - 100.0).clamp(160.0, 420.0);
                let mut toggled = None;
                let list_w = ui.available_width();
                crate::ui::components::touch_scroll::prepare(ui, "p0-forward-targets");
                crate::ui::components::touch_scroll::vertical("p0-forward-targets")
                    .max_height(budget)
                    .max_width(list_w)
                    .auto_shrink([false, true])
                    .show(&mut *ui, |ui| {
                        for chat in chats {
                            if chat_row(ui, chat, draft.selected.contains(&chat.id)) {
                                toggled = Some(chat.id);
                            }
                        }
                    });
                if let Some(chat_id) = toggled {
                    draft.toggle_target(chat_id);
                }
            }
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            let mut draft = draft_cell.borrow_mut();
            let mut actions = actions_out.borrow_mut();
            forward_footer(ui, &mut draft, &mut actions, chats, has_caption)
        }),
    );
    *draft = draft_cell.into_inner();
    actions.extend(actions_out.into_inner());

    // 链接分享不适用转发选项（隐藏发送者 / 隐藏说明 / 复制发送）：菜单也不弹。
    if draft.share_link.is_some() {
        let _ = take_send_menu_choice(ctx);
        return outcome;
    }

    // 发送按钮右键菜单的后续动作。
    if let Some(choice) = take_send_menu_choice(ctx) {
        if !draft.selected.is_empty() {
            let chat_ids: Vec<i64> = draft.selected.iter().copied().collect();
            match choice {
                SendMenuChoice::Schedule => actions.push(P0Action::OpenForwardSchedule {
                    chat_ids,
                    message_ids: draft.message_ids.clone(),
                    comment: draft.comment.trim().to_owned(),
                    options: ForwardOptions::default(),
                }),
                other => {
                    let mut options = ForwardOptions::default();
                    match other {
                        SendMenuChoice::Silent => options.silent = true,
                        SendMenuChoice::SendCopy => options.send_copy = true,
                        SendMenuChoice::RemoveCaptions => options.remove_captions = true,
                        SendMenuChoice::WhenOnline | SendMenuChoice::Schedule => {}
                    }
                    if other == SendMenuChoice::WhenOnline {
                        actions.push(P0Action::ShareScheduled {
                            chat_ids,
                            message_ids: draft.message_ids.clone(),
                            comment: draft.comment.trim().to_owned(),
                            options,
                            request: ScheduleRequest::SendWhenOnline { silent: false },
                        });
                    } else {
                        actions.push(P0Action::Forward {
                            chat_ids,
                            message_ids: draft.message_ids.clone(),
                            comment: draft.comment.trim().to_owned(),
                            options,
                        });
                    }
                    outcome.closed = true;
                }
            }
        }
    }
    outcome
}

/// 选中的消息里有没有图注（决定右键菜单是否给「隐藏说明」）。
fn message_has_caption(message: &MessageView) -> bool {
    match &message.content {
        crate::store::message::MessageContent::Media(media) => !media.caption.trim().is_empty(),
        crate::store::message::MessageContent::File(file) => !file.caption.trim().is_empty(),
        _ => false,
    }
}

/// 发送按钮右键菜单的选择（ChatSendButton.ContextRequested 的分享模式）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum SendMenuChoice {
    Silent,
    SendCopy,
    RemoveCaptions,
    WhenOnline,
    Schedule,
}

thread_local! {
    static SEND_MENU: RefCell<Option<crate::ui::components::context_menu::ContextMenu>> = const { RefCell::new(None) };
    static SEND_MENU_CHOICE: RefCell<Option<SendMenuChoice>> = const { RefCell::new(None) };
}

fn set_send_menu_choice(choice: SendMenuChoice) {
    SEND_MENU_CHOICE.with(|slot| *slot.borrow_mut() = Some(choice));
}

/// 关掉发送菜单并丢弃待处理选择（打开/关闭分享弹窗时调用，避免菜单状态残留）。
pub(super) fn close_send_menu() {
    SEND_MENU.with(|slot| {
        if let Some(picker) = slot.borrow_mut().as_mut() {
            picker.close();
        }
    });
    SEND_MENU_CHOICE.with(|slot| *slot.borrow_mut() = None);
}

/// 在发送按钮上打开「更多选项」菜单，锚点贴着按钮。
fn open_send_menu(ctx: &egui::Context, anchor: Rect, has_caption: bool, when_online: bool) {
    use crate::ui::components::context_menu::{ContextMenu, Menu, MenuItem};
    let mut menu = Menu::new().item(
        MenuItem::new(
            crate::i18n::tr("HideSendersName", "HideSendersName"),
            || set_send_menu_choice(SendMenuChoice::SendCopy),
        )
        .icon(Icon::UserRound),
    );
    if has_caption {
        menu = menu.item(
            MenuItem::new(crate::i18n::tr("HideCaption", "HideCaption"), || {
                set_send_menu_choice(SendMenuChoice::RemoveCaptions)
            })
            .icon(Icon::FileText),
        );
    }
    menu = menu
        .separator()
        .item(
            MenuItem::new(crate::i18n::tr("SendWithoutSound", "SendWithoutSound"), || {
                set_send_menu_choice(SendMenuChoice::Silent)
            })
            .icon(Icon::BellOff),
        )
        .item(
            MenuItem::new(crate::i18n::tr("ScheduleMessage", "ScheduleMessage"), || {
                set_send_menu_choice(SendMenuChoice::Schedule)
            })
            .icon(Icon::CalendarClock),
        );
    if when_online {
        menu = menu.item(
            MenuItem::new(crate::i18n::tr("SendWhenOnline", "SendWhenOnline"), || {
                set_send_menu_choice(SendMenuChoice::WhenOnline)
            })
            .icon(Icon::Clock),
        );
    }
    SEND_MENU.with(|slot| {
        let mut slot = slot.borrow_mut();
        let picker = slot.get_or_insert_with(ContextMenu::new);
        picker.open_at_element(ctx, menu, anchor);
    });
}

/// 每帧渲染已打开的发送菜单，并取走本次点击产生的选择。
fn take_send_menu_choice(ctx: &egui::Context) -> Option<SendMenuChoice> {
    SEND_MENU.with(|slot| {
        if let Some(picker) = slot.borrow_mut().as_mut() {
            let _ = picker.show(ctx);
        }
    });
    SEND_MENU_CHOICE.with(|slot| slot.borrow_mut().take())
}

/// 分享弹窗底栏：
/// 左边「添加评论…」胶囊输入框，右边圆形发送按钮；未选会话时发送按钮置灰，
/// 右键发送按钮弹出「更多选项」（静默发送 / 复制发送 / 定时消息 / 在线时发送）。
fn forward_footer(
    ui: &mut Ui,
    draft: &mut ForwardDraft,
    actions: &mut Vec<P0Action>,
    chats: &[&ChatItem],
    has_caption: bool,
) -> ModalChoice {
    let rect = ui.max_rect();
    let send_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 18.0, rect.center().y),
        Vec2::splat(36.0),
    );
    let field = Rect::from_min_max(rect.min, Pos2::new(send_rect.left() - 10.0, rect.max.y));
    let enabled = !draft.selected.is_empty();

    ui.painter()
        .rect_filled(field, 18.0, theme::composer_surface());
    ui.painter().rect_stroke(
        field,
        18.0,
        Stroke::new(1.0, theme::divider()),
        egui::StrokeKind::Inside,
    );
    let text_rect = Rect::from_min_max(
        Pos2::new(field.left() + 12.0, field.top() + 2.0),
        Pos2::new(field.right() - 12.0, field.bottom() - 2.0),
    );
    let mut field_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    field_ui.add(
        egui::TextEdit::singleline(&mut draft.comment)
            .id_salt("forward-comment")
            .hint_text(crate::i18n::tr("ShareComment", "ShareComment"))
            .font(FontId::proportional(14.0))
            .text_color(theme::text_primary())
            .frame(egui::Frame::NONE)
            .desired_width(text_rect.width()),
    );

    let response = ui.interact(
        send_rect,
        ui.scope_id().with("forward-send"),
        Sense::click(),
    );
    ui.painter().circle_filled(
        send_rect.center(),
        18.0,
        if enabled {
            theme::brand()
        } else {
            theme::list_hover()
        },
    );
    icons::paint(
        ui,
        Icon::Send,
        send_rect.shrink(9.0),
        if enabled {
            theme::on_brand()
        } else {
            theme::text_faint()
        },
    );
    if draft.share_link.is_none()
        && crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &response).is_some()
        && enabled
    {
        let when_online = draft.selected.len() == 1
            && draft.selected.iter().next().is_some_and(|id| {
                chats
                    .iter()
                    .find(|chat| chat.id == *id)
                    .is_some_and(|chat| chat.kind.allows_online_dot() && !chat.online)
            });
        open_send_menu(ui.ctx(), send_rect, has_caption, when_online);
    }
    if response.clicked() && enabled {
        let chat_ids: Vec<i64> = draft.selected.iter().copied().collect();
        if let Some(link) = draft.share_link.clone() {
            actions.push(P0Action::ShareLink {
                chat_ids,
                link,
                comment: draft.comment.trim().to_owned(),
            });
        } else {
            actions.push(P0Action::Forward {
                chat_ids,
                message_ids: draft.message_ids.clone(),
                comment: draft.comment.trim().to_owned(),
                options: ForwardOptions::default(),
            });
        }
        return ModalChoice::Close;
    }
    ModalChoice::None
}
