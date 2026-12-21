//! P0 消息动作：右键菜单、多选状态与底部工具栏。
//!
//! 本模块只返回 MessageAction，不调用 TDLib、store 或 composer。

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

use eframe::egui::{self, Color32, Pos2, Rect, Sense, Ui, Vec2};

use crate::data::icons::Icon;
use crate::store::message::{MessageContent, MessageView, PollMsg, Shape};
use crate::store::models::ChatKind;

// reactions.rs 与本模块同目录；放在 actions 下可避免改动 message/mod.rs 的模块清单。
#[path = "reactions.rs"]
pub mod reactions;
use crate::theme;
use crate::ui::components::context_menu::{ContextMenu, Menu, MenuItem};
use crate::ui::components::{icons, widgets};

/// 单条消息或选择工具栏产生的动作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageAction {
    Reply(i64),
    Edit(i64),
    Select(i64),
    ClearSelection,
    Copy(String),
    Forward(Vec<i64>),
    Translate(i64),
    /// 显示原文：移除该消息的译文
    ShowOriginal(i64),
    /// 打开消息回应选择器（右键顶部入口 / 回应条）。
    Reaction {
        id: i64,
        anchor: egui::Rect,
    },
    /// 快捷回应（菜单顶部 emoji 直接点选）。
    ReactQuick {
        id: i64,
        emoji: crate::data::emoji::EmojiRef,
    },
    /// 复制消息链接（TDLib getMessageLink）。
    CopyLink(i64),
    /// 引用选中片段并进入回复（TDLib `inputTextQuote`）。
    Quote {
        id: i64,
        text: String,
        /// 片段在原文里的 UTF-16 起始位置。
        position: i32,
    },
    /// 保存到收藏（TDLib forwardMessages → Saved Messages）。
    Save(i64),
    /// 查看回应者（TDLib getMessageViewers）。
    Viewers(i64),
    /// 查看频道帖子的真实作者（TDLib getMessageAuthor）。
    Author(i64),
    /// 查看消息线程（TDLib getMessageThread）。
    Thread(i64),
    /// 语音转文字（TDLib recognizeSpeech）。
    RecognizeSpeech(i64),
    /// 撤回自己的投票（TDLib editMessagePoll with option_ids=[]）。
    PollRetract(i64),
    /// 停止投票（TDLib stopPoll）。
    PollStop(i64),
    /// 单选项菜单直接投票（TDLib setPollAnswer）。
    PollOptionVote {
        id: i64,
        option_index: i32,
    },
    /// 回复到某个投票选项（TDLib inputMessageReplyToMessage.poll_option_id）。
    PollOptionReply {
        id: i64,
        option_id: String,
        text: String,
    },
    Report(i64),
    Pin {
        id: i64,
        unpin: bool,
    },
    Delete(Vec<i64>),
    CopyJson {
        chat_id: i64,
        id: i64,
    },
}

/// 单选项菜单已经由 TDLib 权限与投票状态算好的可见性。
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct PollOptionMenuRights {
    pub can_vote: bool,
    pub can_retract: bool,
    pub can_reply: bool,
    pub can_copy: bool,
}

/// 多选状态；最多保留 100 条，顺序稳定为消息 id 升序。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageSelection {
    ids: BTreeSet<i64>,
}

pub const MAX_SELECTED: usize = 100;

impl MessageSelection {
    pub fn contains(&self, id: i64) -> bool {
        self.ids.contains(&id)
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn ids(&self) -> Vec<i64> {
        self.ids.iter().copied().collect()
    }

    /// 切换一条消息。达到上限时拒绝新选择，但仍允许取消已有选择。
    pub fn toggle(&mut self, id: i64) -> bool {
        if self.ids.contains(&id) {
            self.ids.remove(&id);
            true
        } else if self.ids.len() < MAX_SELECTED {
            self.ids.insert(id);
            true
        } else {
            false
        }
    }

    pub fn clear(&mut self) {
        self.ids.clear();
    }

    /// 会话切换后丢弃已不存在的消息。
    pub fn retain(&mut self, existing: &HashSet<i64>) {
        self.ids.retain(|id| existing.contains(id));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MessageMenuEntry {
    Separator,
    Item {
        label: &'static str,
        icon: Icon,
        action: MessageAction,
        danger: bool,
    },
}

fn item(label: &'static str, icon: Icon, action: MessageAction, danger: bool) -> MessageMenuEntry {
    MessageMenuEntry::Item {
        label,
        icon,
        action,
        danger,
    }
}

/// 菜单文案：翻译相关两项走 key（TranslateMessage / ShowOriginalButton）
/// 其余 label 已是显式 key，直接走 tr_owned。
fn menu_label(label: &'static str) -> String {
    match label {
        "TranslateMessages" => crate::i18n::tr("TranslateMessage", "TranslateMessages"),
        "ShowOriginalButton" => crate::i18n::tr("ShowOriginalButton", "ShowOriginalButton"),
        "ArticleQuote" => crate::i18n::tr("QuoteSelectedPart", "ArticleQuote"),
        _ => crate::i18n::tr_owned(label),
    }
}

/// 「撤回投票」的可见性：撤回的是**自己投的那一票**，所以只有真正投过票、
/// 投票允许改票、尚未关闭、且当前没有投票限制时才该出现。
///
pub(crate) fn poll_retract_entry(poll: &PollMsg, message_id: i64) -> bool {
    crate::store::message::poll_can_retract(poll, message_id)
}

/// 「停止投票」的可见性：只有投票**发起人**（`outgoing`）且投票还没结束。
///
/// TDLib 没有「能否停止投票」的权限位，群里是否允许管理员停投票由服务端决定；
/// 这里只对发起人显示，宁缺勿滥——对别人的投票画这一项，点下去只会收到服务端拒绝
/// （违反 V2：按钮必须做它说的事）。
pub(crate) fn poll_stop_entry(poll: &PollMsg, outgoing: bool) -> bool {
    outgoing && !poll.closed
}

/// 右键菜单规划所需的只读权限快照（UI 不自己判权限，见 AGENTS.md V1）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MessageMenuRights {
    /// TDLib getMessageProperties 的结果；None = 尚未回包，先放行可逆操作。
    pub props: crate::store::permissions::MessageProps,
    /// 当前用户能否添加回应（由 store::permissions::SendRights::can_react 判定）。
    pub can_react: bool,
    /// 最近使用的回应（用于菜单顶部快捷回应栏）。
    pub recent_emoji: Vec<crate::data::emoji::EmojiRef>,
    /// 快捷回应栏是否显示展开按钮。
    pub reaction_expand: bool,
    /// 右键那一刻正文里的选中片段与 UTF-16 起点（None = 没有选中）。
    pub selected_text: Option<(String, usize)>,
}

/// 纯菜单规划，便于状态测试和无 UI 接线验证。
///
/// 菜单顺序：回应栏（在菜单顶部单独绘制）→ 回复 / 引用 →
/// 编辑 → 多选 → 复制 / 转发 / 保存 / 媒体 → 翻译 → 链接 / 查看类 → 举报 →
/// 投票 → 置顶 / 删除 → 调试。
fn menu_entries_with_rights(
    msg: &MessageView,
    kind: ChatKind,
    pinned: bool,
    chat_id: Option<i64>,
    copy_json: bool,
    translated: bool,
    show_translate: bool,
    rights: MessageMenuRights,
) -> Vec<MessageMenuEntry> {
    // 真实菜单规划（单一出处，见 menu_entries_with_rights）

    if msg.shape() == Shape::Centered {
        return Vec::new();
    }

    let id = msg.id;
    let MessageMenuRights {
        props,
        selected_text,
        ..
    } = rights;
    let copy_text = msg.content.plain_text().trim().to_owned();
    let saved_or_secret = matches!(kind, ChatKind::Saved | ChatKind::Secret);
    let mut entries = Vec::new();

    // 回应入口只有上方那条悬浮胶囊（见 context_menu::reaction_bar），
    // 菜单里不再重复「回应」项。

    if !saved_or_secret && props.can_reply() {
        entries.push(item("Reply", Icon::Reply, MessageAction::Reply(id), false));
        // 只有真的选了正文片段才出现；没有选区时菜单里不该多出一条「引用」。
        if let Some((text, position)) = selected_text.as_ref() {
            if !text.trim().is_empty() {
                entries.push(item(
                    "ArticleQuote",
                    Icon::Quote,
                    MessageAction::Quote {
                        id,
                        text: text.clone(),
                        position: i32::try_from(*position).unwrap_or(i32::MAX),
                    },
                    false,
                ));
            }
        }
    }
    entries.push(item(
        "SearchCountriesSelect",
        Icon::Check,
        MessageAction::Select(id),
        false,
    ));

    // 编辑入口：TDLib `can_be_edited`（明确拒绝一律不给，未知只对自己的消息乐观）+
    // 内容本身可编辑（正文 / 媒体说明，见 `MessageContent::edit_target`）。
    // 不再只认纯文本：带 caption 的媒体 / 文件同样可编辑（发送时走 editMessageCaption）。
    if crate::store::permissions::chat_allows_message_edit(kind)
        && props.can_edit(msg.outgoing)
        && msg.content.edit_target().is_some()
    {
        entries.push(item(
            "Edit",
            Icon::Pencil,
            MessageAction::Edit(id),
            false,
        ));
    }
    let copy_target = selected_text
        .as_ref()
        .map(|(text, _)| text.trim())
        .filter(|text| !text.is_empty())
        .unwrap_or(copy_text.as_str());
    if !copy_target.is_empty() && props.can_copy() {
        entries.push(item(
            "复制文本",
            Icon::Copy,
            MessageAction::Copy(copy_target.to_string()),
            false,
        ));
    }
    if props.can_forward() {
        entries.push(item(
            "Forward",
            Icon::Share2,
            MessageAction::Forward(vec![id]),
            false,
        ));
    }
    if !saved_or_secret && props.can_save() {
        entries.push(item(
            "own.common.save_to_saved_messages",
            Icon::Bookmark,
            MessageAction::Save(id),
            false,
        ));
    }

    if show_translate && !copy_text.is_empty() {
        if translated {
            entries.push(item(
                "ShowOriginalButton",
                Icon::Languages,
                MessageAction::ShowOriginal(id),
                false,
            ));
        }
        entries.push(item(
            "TranslateMessages",
            Icon::Languages,
            MessageAction::Translate(id),
            false,
        ));
    }
    if props.can_get_link() && !saved_or_secret {
        entries.push(item(
            "FragmentUsernameCopy",
            Icon::Link2,
            MessageAction::CopyLink(id),
            false,
        ));
    }
    if props.can_get_viewers() {
        entries.push(item(
            "own.common.view_reactors",
            Icon::Eye,
            MessageAction::Viewers(id),
            false,
        ));
    }
    if props.can_get_author() {
        entries.push(item(
            "own.common.view_real_author",
            Icon::BadgeCheck,
            MessageAction::Author(id),
            false,
        ));
    }
    if props.can_get_thread() {
        entries.push(item(
            "查看消息线程",
            Icon::MessageSquare,
            MessageAction::Thread(id),
            false,
        ));
    }
    if props.can_recognize_speech() {
        entries.push(item(
            "PremiumPreviewVoiceToText",
            Icon::Mic,
            MessageAction::RecognizeSpeech(id),
            false,
        ));
    }
    if let MessageContent::Poll(poll) = &msg.content {
        let retract = poll_retract_entry(poll, id);
        let stop = poll_stop_entry(poll, msg.outgoing);
        if retract || stop {
            entries.push(MessageMenuEntry::Separator);
            if retract {
                entries.push(item(
                    "Unvote",
                    Icon::RefreshCw,
                    MessageAction::PollRetract(id),
                    false,
                ));
            }
            if stop {
                entries.push(item(
                    "StopPoll",
                    Icon::Ban,
                    MessageAction::PollStop(id),
                    true,
                ));
            }
        }
    }
    if !msg.outgoing && !saved_or_secret && props.can_report() {
        entries.push(item("Report2", Icon::Flag, MessageAction::Report(id), true));
    }
    if !saved_or_secret {
        entries.push(MessageMenuEntry::Separator);
        if props.can_pin() {
            entries.push(item(
                if pinned { "Gift2Unpin" } else { "PinToTop" },
                if pinned { Icon::PinOff } else { Icon::Pin },
                MessageAction::Pin { id, unpin: pinned },
                false,
            ));
        }
    }
    if props.can_delete() {
        entries.push(item(
            "Delete",
            Icon::Trash2,
            MessageAction::Delete(vec![id]),
            true,
        ));
    }
    if copy_json {
        if let Some(chat_id) = chat_id {
            entries.push(MessageMenuEntry::Separator);
            entries.push(item(
                "复制消息 JSON",
                Icon::Code,
                MessageAction::CopyJson { chat_id, id },
                false,
            ));
        }
    }
    entries
}

/// 复用项目通用 ContextMenu，只把最终动作转成枚举。
#[derive(Default)]
pub struct MessageMenuController {
    menu: ContextMenu,
    pending: Rc<RefCell<Option<MessageAction>>>,
    reaction_message_id: Option<i64>,
}

impl MessageMenuController {
    pub fn is_open(&self) -> bool {
        self.menu.is_open()
    }

    pub fn close(&mut self) {
        self.menu.close();
        *self.pending.borrow_mut() = None;
        self.reaction_message_id = None;
    }

    /// 可用回应异步回包后刷新当前消息右键菜单的快捷回应栏。
    pub fn update_reaction_items(
        &mut self,
        message_id: i64,
        recent_emoji: Vec<crate::data::emoji::EmojiRef>,
        show_more: bool,
    ) {
        if self.reaction_message_id != Some(message_id) {
            return;
        }
        let pending = self.pending.clone();
        let items = recent_emoji
            .into_iter()
            .map(|value| {
                let pending = pending.clone();
                let action_value = value.clone();
                (
                    value,
                    Box::new(move || {
                        *pending.borrow_mut() = Some(MessageAction::ReactQuick {
                            id: message_id,
                            emoji: action_value,
                        });
                    }) as Box<dyn FnOnce()>,
                )
            })
            .collect();
        self.menu.update_reaction_items(items, show_more);
    }

    pub fn open(
        &mut self,
        ctx: &egui::Context,
        msg: &MessageView,
        kind: ChatKind,
        pinned: bool,
        chat_id: Option<i64>,
        copy_json: bool,
        rights: MessageMenuRights,
        position: Pos2,
    ) {
        // 译文状态与「显示翻译按钮」开关走本帧快照（ui_messages 每帧写入）。
        let translated = crate::ui::pages::message::translation::text_for(ctx, msg.id).is_some();
        let show_translate = crate::ui::pages::message::translation::show_translate_button(ctx);
        let entries = menu_entries_with_rights(
            msg,
            kind,
            pinned,
            chat_id,
            copy_json,
            translated,
            show_translate,
            rights.clone(),
        );
        let pending = Rc::new(RefCell::new(None));
        let mut menu = Menu::new().width(208.0);
        // 菜单顶部信息行：编辑时间。
        // 只读、不可点，压在第一条可点项上方。
        let edit_text = crate::ui::pages::message::edit_date_text(msg.edit_date);
        if !edit_text.is_empty() {
            menu = menu.header(edit_text);
        }
        // 顶部快捷回应栏：有回应权限时显示最近 emoji + 更多按钮。
        if rights.can_react {
            use crate::ui::components::context_menu::ReactionRow;
            let mut items = Vec::new();
            for emoji in rights.recent_emoji.iter().take(7).cloned() {
                let pending = pending.clone();
                let value = emoji.clone();
                let id = msg.id;
                items.push((
                    emoji,
                    Box::new(move || {
                        *pending.borrow_mut() = Some(MessageAction::ReactQuick {
                            id,
                            emoji: value.clone(),
                        });
                    }) as Box<dyn FnOnce()>,
                ));
            }
            let pending_more = pending.clone();
            let id = msg.id;
            // 展开动画起点：读胶囊这一帧登记到 ctx 的矩形。选择器会从这个矩形
            // 长到最终面板。拿不到就退回右键点。
            let ctx_for_more = ctx.clone();
            let more = Box::new(move || {
                let from = ctx_for_more
                    .data(|data| {
                        data.get_temp::<egui::Rect>(egui::Id::unique("tdeeeg-reaction-bar-rect"))
                    })
                    .filter(|rect| rect.is_positive())
                    .unwrap_or_else(|| egui::Rect::from_center_size(position, egui::Vec2::ZERO));
                *pending_more.borrow_mut() = Some(MessageAction::Reaction { id, anchor: from });
            });
            // 注入动态 emoji 渲染器：胶囊优先画 TGS。
            // 加载中由这里画同尺寸骨架并返回 true（不白闪静态字形、不空白）；
            // 只有 TDLib 明确没有该 emoji 的动画时才返回 false，让 reaction_bar
            // 回退静态字形。
            menu = menu.reaction_row(
                ReactionRow::new(items, Some(more))
                    .with_more_visible(rights.reaction_expand)
                    .with_renderer(std::rc::Rc::new(
                        |ui: &egui::Ui,
                         reaction: &crate::data::emoji::EmojiRef,
                         rect: egui::Rect| {
                            match reaction {
                                crate::data::emoji::EmojiRef::Unicode(emoji) => {
                                    if crate::ui::components::emoji::paint_reaction_anim(
                                        ui, emoji, rect,
                                    ) {
                                        return true;
                                    }
                                    if crate::ui::components::emoji::reaction_anim_unavailable(emoji)
                                    {
                                        return false;
                                    }
                                    crate::ui::components::sticker::paint_placeholder(
                                        ui, rect, None,
                                    );
                                    true
                                }
                                crate::data::emoji::EmojiRef::Custom(id) => {
                                    if crate::ui::components::emoji::paint_cached(ui, *id, rect) {
                                        return true;
                                    }
                                    crate::ui::components::sticker::paint_placeholder(
                                        ui, rect, None,
                                    );
                                    true
                                }
                            }
                        },
                    )),
            );
        }
        for entry in entries {
            match entry {
                MessageMenuEntry::Separator => menu = menu.separator(),
                MessageMenuEntry::Item {
                    label,
                    icon,
                    action,
                    danger,
                } => {
                    let pending = pending.clone();
                    // 回应选择器用右键点作为锚点（菜单项里的 NOTHING 占位在这里替换）。
                    let action = match action {
                        MessageAction::Reaction { id, .. } => MessageAction::Reaction {
                            id,
                            anchor: egui::Rect::from_center_size(position, egui::Vec2::ZERO),
                        },
                        other => other,
                    };
                    let mut row = MenuItem::new(menu_label(label), move || {
                        *pending.borrow_mut() = Some(action);
                    })
                    .icon(icon);
                    if danger {
                        row = row.danger();
                    }
                    menu = menu.item(row);
                }
            }
        }
        self.pending = pending;
        self.reaction_message_id = Some(msg.id);
        self.menu.open_at(ctx, menu, position);
    }

    /// 单选项菜单：投票 / 撤回、回复选项、复制。
    ///
    /// 这里不再推断 TDLib 权限，所有布尔值由 App 从 `pollOptionProperties` 与当前投票态算出。
    pub fn open_poll_option(
        &mut self,
        ctx: &egui::Context,
        message_id: i64,
        option_index: i32,
        option_id: String,
        option_text: String,
        rights: PollOptionMenuRights,
        position: Pos2,
    ) {
        let pending = Rc::new(RefCell::new(None));
        let mut menu = Menu::new().width(208.0);
        if rights.can_vote || rights.can_retract {
            if rights.can_vote {
                let pending = pending.clone();
                let label = crate::i18n::tr_owned("PollSubmitVotesNoCaps");
                menu = menu.item(
                    MenuItem::new(label, move || {
                        *pending.borrow_mut() = Some(MessageAction::PollOptionVote {
                            id: message_id,
                            option_index,
                        });
                    })
                    .icon(Icon::Check),
                );
            }
            if rights.can_retract {
                let pending = pending.clone();
                let label = crate::i18n::tr_owned("Unvote");
                menu = menu.item(
                    MenuItem::new(label, move || {
                        *pending.borrow_mut() = Some(MessageAction::PollRetract(message_id));
                    })
                    .icon(Icon::RotateCcw),
                );
            }
        }
        if rights.can_reply {
            let pending = pending.clone();
            let label = crate::i18n::tr_owned("PollItemQuote");
            let reply_id = option_id.clone();
            let reply_text = option_text.clone();
            menu = menu.item(
                MenuItem::new(label, move || {
                    *pending.borrow_mut() = Some(MessageAction::PollOptionReply {
                        id: message_id,
                        option_id: reply_id,
                        text: reply_text,
                    });
                })
                .icon(Icon::Reply),
            );
        }
        if rights.can_copy && !option_text.is_empty() {
            let pending = pending.clone();
            let label = crate::i18n::tr_owned("Copy");
            menu = menu.item(
                MenuItem::new(label, move || {
                    *pending.borrow_mut() = Some(MessageAction::Copy(option_text));
                })
                .icon(Icon::Copy),
            );
        }
        self.pending = pending;
        self.reaction_message_id = None;
        self.menu.open_at(ctx, menu, position);
    }

    /// 右键释放时打开；多选期间不弹出单条菜单。
    pub fn open_from_response(
        &mut self,
        ctx: &egui::Context,
        response: &egui::Response,
        selection_empty: bool,
        msg: &MessageView,
        kind: ChatKind,
        pinned: bool,
        chat_id: Option<i64>,
        copy_json: bool,
        rights: MessageMenuRights,
    ) -> bool {
        if !selection_empty {
            return false;
        }
        // 触控只认轻点 = 右键菜单（长按选词后的抬手不算轻点）；长按不再弹消息菜单。
        // 消息覆盖层只有 hover sense，egui 的 secondary_clicked 到不了这里，
        // 需要自己的轻点判定；鼠标右键仍走原来的 secondary_clicked 分支。
        let touch = crate::ui::components::touch::touch_in_frame(ctx);
        let touch_tap = if touch && !super::text_selection::suppress_tap_menu(ctx) {
            crate::ui::components::touch::tap_in_rect(ctx, response.rect, response.layer_id)
        } else {
            None
        };
        let mouse_secondary = !touch && response.secondary_clicked();
        if touch_tap.is_none() && !mouse_secondary {
            return false;
        }
        // 点击位置优先用响应自己的指针位置；`interact_pointer_pos` 在指针移出控件
        // 时为 None，此时退到指针的 `interact_pos`，最后才是行中心——
        // 不能退回 (0,0)：没有有效位置时改用行中心，否则菜单会跑到窗口左上角。
        let position = touch_tap
            .or_else(|| response.interact_pointer_pos())
            .or_else(|| ctx.input(|input| input.pointer.interact_pos()))
            .unwrap_or_else(|| response.rect.center());
        if crate::ui::components::touch::touch_in_frame(ctx)
            && super::text_selection::swallows_touch_context(ctx, msg.id, position)
        {
            return false;
        }
        self.open(ctx, msg, kind, pinned, chat_id, copy_json, rights, position);
        true
    }

    /// 每帧由 P0 宿主调用；返回本帧被选择的消息动作。
    pub fn show(&mut self, ctx: &egui::Context) -> Option<MessageAction> {
        let _ = self.menu.show(ctx);
        if let Some(action) = self.menu.take_action() {
            action();
        }
        self.pending.borrow_mut().take()
    }
}

/// 选中消息的纯文本，按消息 id 对应的 store 顺序拼接。
pub fn selected_plain_text(messages: &[MessageView], ids: &[i64]) -> String {
    let selected: HashSet<i64> = ids.iter().copied().collect();
    messages
        .iter()
        .filter(|message| selected.contains(&message.id))
        .map(|message| message.content.plain_text().trim())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(
            "
",
        )
}

pub const TOOLBAR_H: f32 = 52.0;
pub const TOOLBAR_BOTTOM: f32 = 12.0;
pub const TOOLBAR_SIDE: f32 = 12.0;
pub const TOOLBAR_MAX_W: f32 = 420.0;
pub const TOOLBAR_BUTTON: f32 = 36.0;

/// 底部悬浮工具栏几何；始终位于消息容器内。
pub fn toolbar_rect(container: Rect) -> Rect {
    let width = (container.width() - TOOLBAR_SIDE * 2.0).clamp(0.0, TOOLBAR_MAX_W);
    Rect::from_center_size(
        Pos2::new(
            container.center().x,
            container.bottom() - TOOLBAR_BOTTOM - TOOLBAR_H * 0.5,
        ),
        Vec2::new(width, TOOLBAR_H),
    )
}

fn toolbar_button(
    ui: &Ui,
    rect: Rect,
    id: &str,
    icon: Icon,
    enabled: bool,
    color: Color32,
) -> bool {
    if !enabled {
        // 禁用项只保留 hover 热区，不能继续注册 click，否则视觉上仍像可点按钮。
        let _ = ui.interact(
            rect,
            ui.scope_id().with(("message_toolbar_disabled", id)),
            Sense::hover(),
        );
        icons::paint(ui, icon, rect, color);
        return false;
    }
    crate::ui::components::settings_kit::icon_button(ui, rect, id, icon, color)
}

/// 绘制文本选区工具条：关闭 → 计数 → 转发 → 复制 → 删除。
pub fn selection_toolbar(
    ui: &mut Ui,
    selection: &MessageSelection,
    messages: &[MessageView],
    container: Rect,
) -> Option<MessageAction> {
    if selection.is_empty() {
        return None;
    }
    let rect = toolbar_rect(container);
    let ids = selection.ids();
    let copy_text = selected_plain_text(messages, &ids);
    let mut action = None;
    let area_id = ui.scope_id().with("message_selection_toolbar");
    egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .interactable(true)
        .show(ui.ctx(), |ui| {
            ui.set_width(rect.width());
            let local = Rect::from_min_size(Pos2::ZERO, rect.size());
            let (_, _) = ui.allocate_exact_size(rect.size(), Sense::hover());
            ui.painter().rect_filled(
                local,
                egui::CornerRadius::same((TOOLBAR_H * 0.5) as u8),
                theme::glass_surface(),
            );
            ui.painter().rect_stroke(
                local,
                egui::CornerRadius::same((TOOLBAR_H * 0.5) as u8),
                egui::Stroke::new(1.0, theme::divider()),
                egui::StrokeKind::Inside,
            );

            let center_y = local.center().y;
            let close = Rect::from_center_size(
                Pos2::new(local.left() + 18.0, center_y),
                Vec2::splat(TOOLBAR_BUTTON),
            );
            if toolbar_button(ui, close, "close", Icon::Close, true, theme::text_primary()) {
                action = Some(MessageAction::ClearSelection);
            }

            let delete = Rect::from_center_size(
                Pos2::new(local.right() - 18.0, center_y),
                Vec2::splat(TOOLBAR_BUTTON),
            );
            let copy = Rect::from_center_size(
                Pos2::new(delete.left() - 8.0, center_y),
                Vec2::splat(TOOLBAR_BUTTON),
            );
            let forward = Rect::from_center_size(
                Pos2::new(copy.left() - 8.0, center_y),
                Vec2::splat(TOOLBAR_BUTTON),
            );
            if toolbar_button(
                ui,
                forward,
                "forward",
                Icon::Share2,
                true,
                theme::text_primary(),
            ) {
                action = Some(MessageAction::Forward(ids.clone()));
            }
            if toolbar_button(
                ui,
                copy,
                "copy",
                Icon::Copy,
                !copy_text.is_empty(),
                if copy_text.is_empty() {
                    theme::text_faint()
                } else {
                    theme::text_primary()
                },
            ) {
                action = Some(MessageAction::Copy(copy_text.clone()));
            }
            if toolbar_button(ui, delete, "delete", Icon::Trash2, true, theme::error()) {
                action = Some(MessageAction::Delete(ids.clone()));
            }

            if rect.width() >= 330.0 {
                widgets::text(
                    ui,
                    Pos2::new(close.right() + 8.0, center_y - 9.0),
                    &format!("{} / {}", ids.len(), MAX_SELECTED),
                    13.0,
                    theme::text_primary(),
                );
            }
        });
    action
}
