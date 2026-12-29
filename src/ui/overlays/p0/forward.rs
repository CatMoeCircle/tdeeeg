//! 转发/分享弹窗与发送按钮右键菜单（含菜单线程局部状态）。

use std::cell::RefCell;

use eframe::egui::{self, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::data::icons::Icon;
use crate::store::message::MessageView;
use crate::store::models::{ChatItem, ChatKind};
use crate::store::topics::{TopicId, TopicItem};
use crate::ui::pages::message::schedule_dialog::ScheduleRequest;

use crate::theme;
use crate::ui::components::settings_kit::{self, ModalChoice, ModalOutcome};
use crate::ui::components::{icons, topic_row, widgets};
use crate::ui::pages::chat_list::avatar_radius_for;

use super::common::{chat_row, note, text_field, visible_chats, ChatRowHit};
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
            let content_top = ui.cursor().min.y;
            let content_left = ui.max_rect().left();
            let content_width = ui.available_width();
            render_forward_targets(&mut *ui, &mut draft, data, &actions_out);
            let content_rect = Rect::from_min_size(
                Pos2::new(content_left, content_top),
                Vec2::new(
                    content_width,
                    (ui.min_rect().bottom() - content_top).max(1.0),
                ),
            );
            let topic_open = draft.topic_chat.is_some();
            let anim = ctx.animate_bool_with_time(
                egui::Id::unique("p0-forward-topic-panel"),
                topic_open,
                0.22,
            );
            let eased = crate::ui::components::page_swipe::ease_out_quint(anim);
            if let Some(panel_chat) = draft.topic_chat.or(draft.topic_last) {
                if topic_open || anim > 0.001 {
                    // 话题面板从右侧滑入；目标列表保留在下面，面板用卡片底色盖住可见部分。
                    let x = content_rect.left() + (1.0 - eased) * content_rect.width();
                    let visible = Rect::from_min_max(
                        Pos2::new(x.max(content_rect.left()), content_rect.top()),
                        content_rect.max,
                    );
                    if visible.width() > 0.5 {
                        ui.painter().rect_filled(visible, 0.0, theme::card_bg());
                        let panel_rect = Rect::from_min_size(
                            Pos2::new(x, content_rect.top()),
                            content_rect.size(),
                        );
                        let mut panel_ui =
                            ui.new_child(egui::UiBuilder::new().max_rect(panel_rect));
                        panel_ui.set_clip_rect(content_rect);
                        render_topic_panel(
                            &mut panel_ui,
                            &mut draft,
                            data,
                            panel_chat,
                            content_rect.height(),
                        );
                    }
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
            let topics = draft.target_topics();
            match choice {
                SendMenuChoice::Schedule => actions.push(P0Action::OpenForwardSchedule {
                    chat_ids,
                    topics,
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
                            topics,
                            message_ids: draft.message_ids.clone(),
                            comment: draft.comment.trim().to_owned(),
                            options,
                            request: ScheduleRequest::SendWhenOnline { silent: false },
                        });
                    } else {
                        actions.push(P0Action::Forward {
                            chat_ids,
                            topics,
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
            MenuItem::new(
                crate::i18n::tr("SendWithoutSound", "SendWithoutSound"),
                || set_send_menu_choice(SendMenuChoice::Silent),
            )
            .icon(Icon::BellOff),
        )
        .item(
            MenuItem::new(
                crate::i18n::tr("ScheduleMessage", "ScheduleMessage"),
                || set_send_menu_choice(SendMenuChoice::Schedule),
            )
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

fn render_forward_targets(
    ui: &mut Ui,
    draft: &mut ForwardDraft,
    data: &P0Data<'_>,
    actions: &RefCell<Vec<P0Action>>,
) {
    text_field(
        ui,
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
            ui,
            &crate::i18n::tr_owned("own.overlays.messages_selected").replacen(
                "{}",
                &draft.message_ids.len().to_string(),
                1,
            ),
            theme::text_faint(),
        );
    }
    ui.add_space(2.0);
    let chats = visible_chats(data.forward_chats, &draft.query, data.selected_chat);
    if chats.is_empty() {
        note(
            ui,
            "own.overlays.no_chats_to_forward_to",
            theme::text_muted(),
        );
        return;
    }
    let budget =
        (ui.ctx().viewport_rect().height() * 0.85 - 56.0 - 64.0 - 100.0).clamp(160.0, 420.0);
    let list_w = ui.available_width();
    crate::ui::components::touch_scroll::prepare(ui, "p0-forward-targets");
    crate::ui::components::touch_scroll::vertical("p0-forward-targets")
        .max_height(budget)
        .max_width(list_w)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for chat in chats {
                let selected = draft.selected.contains(&chat.id);
                let has_more = data.forward_topic_chats.contains(&chat.id);
                let subtitle = forward_target_subtitle(draft, data, chat);
                // 目标行头像与对话列表同一口径：话题群方形、用户圆形；没有设置快照时按圆形。
                let avatar_radius = data
                    .settings
                    .map_or(100, |settings| avatar_radius_for(chat, settings));
                let hit = chat_row(
                    ui,
                    chat,
                    selected,
                    subtitle.as_deref(),
                    has_more,
                    avatar_radius,
                );
                // 话题面板打开时，底层列表只保留绘制，不抢面板的点击。
                if draft.topic_chat.is_some() {
                    continue;
                }
                match hit {
                    ChatRowHit::More => {
                        draft.open_topic_panel(chat.id);
                        actions
                            .borrow_mut()
                            .push(P0Action::LoadForwardTopics { chat_id: chat.id });
                    }
                    ChatRowHit::Row => draft.toggle_target(chat.id),
                    ChatRowHit::None => {}
                }
            }
        });
}

/// 目标行副标题：话题目标显示已选话题，满足长度上限后改成数量；其余按会话类型显示。
fn forward_target_subtitle(
    draft: &ForwardDraft,
    data: &P0Data<'_>,
    chat: &ChatItem,
) -> Option<String> {
    if data.forward_topic_chats.contains(&chat.id) {
        let topics = draft.topics_for(chat.id);
        if topics.is_empty() {
            return Some(crate::i18n::tr("General", "General"));
        }
        let joined = topics
            .iter()
            .map(|topic| topic.title.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        if joined.chars().count() > 24 {
            return Some(crate::i18n::tr_named(
                "own.overlays.topics_selected",
                &[("count", &topics.len().to_string())],
            ));
        }
        return Some(joined);
    }
    let membership = data.membership?;
    match chat.kind {
        ChatKind::Channel => membership_count(chat, membership)
            .map(|count| crate::i18n::tr_plural("Subscribers", "{n} 位订阅者", count as i64)),
        ChatKind::Group => membership_count(chat, membership)
            .map(|count| crate::i18n::tr_plural("Members", "{n} 位成员", count as i64)),
        ChatKind::Private | ChatKind::Bot | ChatKind::Secret => {
            let is_contact = chat
                .user_id
                .is_some_and(|id| data.contacts.iter().any(|contact| contact.id == id));
            Some(if is_contact {
                crate::i18n::tr("Contacts", "Contacts")
            } else {
                crate::i18n::tr("own.overlays.not_a_contact", "陌生人")
            })
        }
        ChatKind::Saved => None,
    }
}

fn membership_count(
    chat: &ChatItem,
    membership: &crate::store::membership::MembershipStore,
) -> Option<i32> {
    chat.supergroup_id
        .and_then(|id| membership.supergroup(id))
        .map(|info| info.member_count)
        .or_else(|| {
            chat.basic_group_id
                .and_then(|id| membership.basic_group(id))
                .map(|info| info.member_count)
        })
        .filter(|count| *count > 0)
}

fn render_topic_panel(
    ui: &mut Ui,
    draft: &mut ForwardDraft,
    data: &P0Data<'_>,
    chat_id: i64,
    height: f32,
) {
    let mut back = false;
    ui.horizontal(|ui| {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
        if response.hovered() {
            ui.painter().rect_filled(rect, 8.0, theme::list_hover());
        }
        icons::paint(
            ui,
            Icon::ChevronLeft,
            rect.shrink(4.0),
            theme::text_primary(),
        );
        back = response.clicked();
        if !data.forward_topic_title.is_empty() {
            widgets::text_left_vcenter(
                ui,
                rect.right() + 8.0,
                rect.center().y,
                data.forward_topic_title,
                15.0,
                theme::text_primary(),
            );
        }
    });
    if back {
        draft.close_topic_panel();
        return;
    }
    ui.add_space(6.0);
    let budget = (height - 40.0).clamp(120.0, 420.0);
    let list_w = ui.available_width();
    let empty = draft.topics_for(chat_id).is_empty();
    let mut picked: Option<(TopicId, String, bool)> = None;
    crate::ui::components::touch_scroll::prepare(ui, "p0-forward-topics");
    crate::ui::components::touch_scroll::vertical("p0-forward-topics")
        .max_height(budget)
        .max_width(list_w)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let topics = data.forward_topic_items;
            let has_general = topics
                .iter()
                .any(|topic| topic.is_general || topic.id == TopicId::Forum(1));
            if data.forward_topic_is_forum && !has_general {
                let general = TopicItem {
                    id: TopicId::Forum(1),
                    title: crate::i18n::tr("General", "General"),
                    is_general: true,
                    ..Default::default()
                };
                if topic_row_compact(ui, &general, empty) {
                    picked = Some((general.id, general.title, true));
                }
            }
            for topic in topics {
                let is_general = topic.is_general || topic.id == TopicId::Forum(1);
                let selected = if is_general {
                    empty
                } else {
                    draft.has_topic(chat_id, topic.id)
                };
                if topic_row_compact(ui, topic, selected) {
                    picked = Some((topic.id, topic.title.clone(), is_general));
                }
            }
            if data.forward_topic_loading && topics.is_empty() {
                ui.add_space(12.0);
                ui.vertical_centered(|ui| widgets::spinner(ui, 20.0));
            }
        });
    if let Some((id, title, is_general)) = picked {
        draft.toggle_topic(chat_id, id, title, is_general);
    }
}

fn topic_row_compact(ui: &mut Ui, item: &TopicItem, selected: bool) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 44.0), Sense::click());
    let row = rect.shrink2(Vec2::new(4.0, 1.0));
    if selected {
        ui.painter().rect_filled(row, 10.0, theme::brand_soft());
    } else if response.hovered() {
        ui.painter().rect_filled(row, 10.0, theme::list_hover());
    }
    let avatar = Rect::from_min_size(rect.min + Vec2::new(8.0, 8.0), Vec2::splat(28.0));
    topic_row::avatar(ui, avatar, item);
    let check = Pos2::new(rect.right() - 22.0, rect.center().y);
    if selected {
        ui.painter().circle_filled(check, 9.5, theme::brand());
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(check, Vec2::splat(13.0)),
            theme::on_brand(),
        );
    } else {
        ui.painter()
            .circle_stroke(check, 9.0, Stroke::new(1.5, theme::divider()));
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                Pos2::new(avatar.right() + 10.0, rect.top() + 4.0),
                Pos2::new(check.x - 18.0, rect.bottom() - 4.0),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.add(
        egui::Label::new(
            egui::RichText::new(item.title.as_str())
                .size(14.0)
                .color(theme::text_primary()),
        )
        .truncate(),
    );
    response.clicked()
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
            let topics = draft.target_topics();
            actions.push(P0Action::ShareLink {
                chat_ids,
                topics,
                link,
                comment: draft.comment.trim().to_owned(),
            });
        } else {
            let topics = draft.target_topics();
            actions.push(P0Action::Forward {
                chat_ids,
                topics,
                message_ids: draft.message_ids.clone(),
                comment: draft.comment.trim().to_owned(),
                options: ForwardOptions::default(),
            });
        }
        return ModalChoice::Close;
    }
    ModalChoice::None
}
