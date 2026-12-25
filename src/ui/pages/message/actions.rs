//! P0 消息动作：右键菜单、多选状态与底部工具栏。
//!
//! 本模块只返回 MessageAction，不调用 TDLib、store 或 composer。

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Ui, Vec2};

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
    /// 把消息里已下载完成的资源另存到公共下载目录。
    SaveToDownloads {
        id: i64,
        file_id: i32,
    },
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

    /// 相册底部一次全选：整组已全选则整组取消，部分选中则补齐；
    /// 新增会超过 100 条时整组不改动，避免留下半组选择。
    pub fn toggle_group(&mut self, ids: &[i64]) -> bool {
        if ids.is_empty() {
            return true;
        }
        if ids.iter().all(|id| self.ids.contains(id)) {
            for id in ids {
                self.ids.remove(id);
            }
            return true;
        }
        let new_count = ids.iter().filter(|id| !self.ids.contains(id)).count();
        if self.ids.len().saturating_add(new_count) > MAX_SELECTED {
            return false;
        }
        self.ids.extend(ids.iter().copied());
        true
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
    // 只有整份资源已经落盘、且当前消息允许保存内容时才给「保存到下载」；
    // UI 与动作处理端都走 `downloadable_file`，不各写一套完成判定（V1）。
    let downloadable = crate::store::message::downloadable_file(msg).filter(|_| props.can_save());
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
        entries.push(item("Edit", Icon::Pencil, MessageAction::Edit(id), false));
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
    if let Some(file) = downloadable.as_ref() {
        entries.push(item(
            "SaveToDownloads",
            Icon::Download,
            MessageAction::SaveToDownloads {
                id,
                file_id: file.file_id,
            },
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
                                    if crate::ui::components::emoji::reaction_anim_unavailable(
                                        emoji,
                                    ) {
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

#[cfg(test)]
mod download_menu_tests {
    use super::*;
    use crate::store::message::FileItem;

    fn menu_has_save_to_downloads(message: &MessageView, rights: MessageMenuRights) -> bool {
        menu_entries_with_rights(
            message,
            ChatKind::Private,
            false,
            Some(1),
            false,
            false,
            false,
            rights,
        )
        .iter()
        .any(|entry| {
            matches!(
                entry,
                MessageMenuEntry::Item {
                    action: MessageAction::SaveToDownloads { id, .. },
                    ..
                } if *id == message.id
            )
        })
    }

    #[test]
    fn save_to_downloads_is_visible_only_after_local_file_exists() {
        let dir =
            std::env::temp_dir().join(format!("tdeeeg-menu-download-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建测试临时目录");
        let path = dir.join("report.pdf");
        std::fs::write(&path, b"payload").expect("写入测试文件");
        let mut item = FileItem {
            name: "report.pdf".to_owned(),
            local_path: Some(path),
            ..Default::default()
        };
        let mut message = MessageView {
            id: 7,
            content: MessageContent::File(item.clone()),
            ..Default::default()
        };

        assert!(menu_has_save_to_downloads(
            &message,
            MessageMenuRights::default()
        ));

        let mut denied = MessageMenuRights::default();
        denied.props.can_be_saved = Some(false);
        assert!(!menu_has_save_to_downloads(&message, denied));

        item.local_path = None;
        message.content = MessageContent::File(item);
        assert!(!menu_has_save_to_downloads(
            &message,
            MessageMenuRights::default()
        ));

        let _ = std::fs::remove_dir_all(&dir);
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

/// 多选操作栏与输入条等高：直接在消息页布局流里替换输入条（不再用 Foreground Area 悬浮）。
pub const SELECTION_BAR_HEIGHT: f32 = 72.0;
const SELECTION_BAR_PAD_X: f32 = 12.0;
const SELECTION_BAR_PAD_Y: f32 = 10.0;
const SELECTION_PILL_H: f32 = 52.0;
const SELECTION_PILL_RADIUS: f32 = 26.0;
const SELECTION_PILL_INSET: f32 = 6.0;
const SELECTION_BUTTON_H: f32 = 40.0;
const SELECTION_BUTTON_GAP: f32 = 4.0;
const SELECTION_LABEL_PAD_X: f32 = 12.0;
const SELECTION_ICON_SIZE: f32 = 18.0;
const SELECTION_ICON_GAP: f32 = 6.0;
const SELECTION_COMPACT_W: f32 = 40.0;
const SELECTION_CLOSE_W: f32 = 40.0;

/// 一帧的多选底栏几何。所有矩形都在同一坐标系里顺序排开，按钮之间不重叠。
#[derive(Clone, Copy, Debug, PartialEq)]
struct SelectionBarLayout {
    pill: Rect,
    close: Rect,
    count: Rect,
    /// 复制 / 转发 / 删除。
    actions: [Rect; 3],
}

fn selection_bar_layout(band: Rect, action_widths: [f32; 3]) -> Option<SelectionBarLayout> {
    if !band.width().is_finite() || !band.height().is_finite() {
        return None;
    }
    let width = band.width() - SELECTION_BAR_PAD_X * 2.0;
    if width < 1.0 {
        return None;
    }
    let pill = Rect::from_min_size(
        Pos2::new(
            band.left() + SELECTION_BAR_PAD_X,
            band.bottom() - SELECTION_BAR_PAD_Y - SELECTION_PILL_H,
        ),
        Vec2::new(width, SELECTION_PILL_H),
    );
    let center_y = pill.center().y;
    let close = Rect::from_center_size(
        Pos2::new(
            pill.left() + SELECTION_PILL_INSET + SELECTION_CLOSE_W * 0.5,
            center_y,
        ),
        Vec2::new(SELECTION_CLOSE_W, SELECTION_BUTTON_H),
    );

    let mut actions = [Rect::NOTHING; 3];
    let mut right = pill.right() - SELECTION_PILL_INSET;
    for index in (0..actions.len()).rev() {
        let action_width = action_widths[index];
        if !action_width.is_finite() || action_width <= 0.0 {
            return None;
        }
        actions[index] = Rect::from_min_size(
            Pos2::new(right - action_width, center_y - SELECTION_BUTTON_H * 0.5),
            Vec2::new(action_width, SELECTION_BUTTON_H),
        );
        right = actions[index].left() - SELECTION_BUTTON_GAP;
    }
    let count_left = close.right() + 4.0;
    let count_right = actions[0].left() - 6.0;
    if count_right <= count_left {
        return None;
    }
    let count = Rect::from_min_max(
        Pos2::new(count_left, pill.top()),
        Pos2::new(count_right, pill.bottom()),
    );
    Some(SelectionBarLayout {
        pill,
        close,
        count,
        actions,
    })
}

fn selection_text_width(ui: &Ui, text: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_string(),
            FontId::proportional(size),
            theme::text_primary(),
        )
        .size()
        .x
}

fn selection_action_button(
    ui: &Ui,
    rect: Rect,
    id: &str,
    icon: Icon,
    label: Option<&str>,
    tooltip: &str,
    color: Color32,
    enabled: bool,
) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let widget_id = ui.scope_id().with(("message_selection_action", id));
    let response = ui.interact(rect, widget_id, sense);
    if enabled && response.hovered() {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(10), theme::hover_bg());
    }
    let color = if enabled { color } else { theme::text_faint() };
    if let Some(label) = label {
        let galley =
            ui.painter()
                .layout_no_wrap(label.to_string(), FontId::proportional(13.0), color);
        let content_w = SELECTION_ICON_SIZE + SELECTION_ICON_GAP + galley.size().x;
        let left = rect.center().x - content_w * 0.5;
        icons::paint(
            ui,
            icon,
            Rect::from_center_size(
                Pos2::new(left + SELECTION_ICON_SIZE * 0.5, rect.center().y),
                Vec2::splat(SELECTION_ICON_SIZE),
            ),
            color,
        );
        ui.painter().galley(
            Pos2::new(
                left + SELECTION_ICON_SIZE + SELECTION_ICON_GAP,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            color,
        );
    } else {
        icons::paint(
            ui,
            icon,
            Rect::from_center_size(rect.center(), Vec2::splat(SELECTION_ICON_SIZE)),
            color,
        );
    }
    let response = if enabled && label.is_none() {
        response.on_hover_text(tooltip)
    } else {
        response
    };
    enabled && response.clicked()
}

/// 多选操作栏：关闭 + 已选计数 + 复制 / 转发 / 删除。
///
/// 由消息页底部带直接调用：和输入条共用 72pt 高度与同一行位置，替换输入条而不是盖在它上面。
/// 宽度不足时先收起按钮文字，再收起「/ 上限」；绝不把热区压在一起或依赖浮层定位。
pub fn selection_bar(
    ui: &mut Ui,
    band: Rect,
    selection: &MessageSelection,
    messages: &[MessageView],
) -> Option<MessageAction> {
    if selection.is_empty() {
        return None;
    }
    let ids = selection.ids();
    let copy_text = selected_plain_text(messages, &ids);
    let labels = ["Copy", "Forward", "Delete"];
    let label_texts = labels.map(crate::i18n::tr_owned);
    let mut labelled_widths = [0.0; 3];
    for (index, label) in label_texts.iter().enumerate() {
        let label_width = selection_text_width(ui, label, 13.0);
        labelled_widths[index] =
            SELECTION_LABEL_PAD_X * 2.0 + SELECTION_ICON_SIZE + SELECTION_ICON_GAP + label_width;
    }
    let compact_widths = [SELECTION_COMPACT_W; 3];
    let full_count = format!("{} / {}", ids.len(), MAX_SELECTED);
    let short_count = ids.len().to_string();
    let full_count_w = selection_text_width(ui, &full_count, 13.0);
    let short_count_w = selection_text_width(ui, &short_count, 13.0);
    let labelled = selection_bar_layout(band, labelled_widths);
    let compact = selection_bar_layout(band, compact_widths);
    let labelled_has_count = labelled
        .as_ref()
        .is_some_and(|layout| layout.count.width() >= full_count_w);
    let compact_has_full = compact
        .as_ref()
        .is_some_and(|layout| layout.count.width() >= full_count_w);
    let compact_has_short = compact
        .as_ref()
        .is_some_and(|layout| layout.count.width() >= short_count_w);
    let (layout, show_labels, count_text) = if labelled_has_count {
        (labelled, true, Some(full_count))
    } else if compact_has_full {
        (compact, false, Some(full_count))
    } else if compact_has_short {
        (compact, false, Some(short_count))
    } else {
        (compact, false, None)
    };
    let Some(layout) = layout else {
        return None;
    };

    let corner = egui::CornerRadius::same(SELECTION_PILL_RADIUS as u8);
    if let Some(frost) = ui.ctx().data(|data| {
        data.get_temp::<crate::ui::layout::frost::Frost>(crate::ui::layout::frost::handle_id())
    }) {
        frost.frost(
            ui,
            layout.pill,
            SELECTION_PILL_RADIUS,
            18.0,
            Color32::TRANSPARENT,
        );
    }
    widgets::glass_shadow(ui, layout.pill, corner);
    ui.painter().rect(
        layout.pill,
        corner,
        theme::message_glass_surface(),
        egui::Stroke::new(1.0, theme::divider()),
        egui::StrokeKind::Inside,
    );

    let mut action = None;
    let clear_tooltip = crate::i18n::tr_owned("ClearSelection");
    if selection_action_button(
        ui,
        layout.close,
        "close",
        Icon::Close,
        None,
        &clear_tooltip,
        theme::text_primary(),
        true,
    ) {
        action = Some(MessageAction::ClearSelection);
    }
    if let Some(count_text) = count_text.as_deref() {
        widgets::text_left_vcenter(
            ui,
            layout.count.left(),
            layout.count.center().y,
            count_text,
            13.0,
            theme::text_muted(),
        );
    }

    let copy_enabled = !copy_text.is_empty();
    if selection_action_button(
        ui,
        layout.actions[0],
        "copy",
        Icon::Copy,
        show_labels.then_some(label_texts[0].as_str()),
        &label_texts[0],
        theme::text_primary(),
        copy_enabled,
    ) {
        action = Some(MessageAction::Copy(copy_text.clone()));
    }
    if selection_action_button(
        ui,
        layout.actions[1],
        "forward",
        Icon::Share2,
        show_labels.then_some(label_texts[1].as_str()),
        &label_texts[1],
        theme::text_primary(),
        true,
    ) {
        action = Some(MessageAction::Forward(ids.clone()));
    }
    if selection_action_button(
        ui,
        layout.actions[2],
        "delete",
        Icon::Trash2,
        show_labels.then_some(label_texts[2].as_str()),
        &label_texts[2],
        theme::error(),
        true,
    ) {
        action = Some(MessageAction::Delete(ids.clone()));
    }
    action
}

#[cfg(test)]
mod selection_bar_tests {
    use super::*;

    fn layout(width: f32, action_widths: [f32; 3]) -> SelectionBarLayout {
        let band = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, SELECTION_BAR_HEIGHT));
        let Some(layout) = selection_bar_layout(band, action_widths) else {
            panic!("layout should fit in {width}pt");
        };
        layout
    }

    #[test]
    fn selection_bar_buttons_do_not_overlap() {
        for width in [360.0, 480.0, 760.0, 1100.0] {
            for widths in [[40.0; 3], [76.0, 90.0, 82.0]] {
                let layout = layout(width, widths);
                assert!(layout.close.right() + 4.0 <= layout.count.left());
                assert!(layout.count.right() <= layout.actions[0].left());
                for pair in layout.actions.windows(2) {
                    assert!(pair[0].right() + 4.0 <= pair[1].left());
                }
                for rect in [
                    layout.close,
                    layout.count,
                    layout.actions[0],
                    layout.actions[1],
                    layout.actions[2],
                ] {
                    assert!(layout.pill.contains_rect(rect));
                }
            }
        }
        let narrow = layout(320.0, [40.0; 3]);
        assert!(narrow.count.width() >= 64.0);
    }

    #[test]
    fn narrow_bar_switches_to_compact_actions_before_count() {
        let labelled = layout(360.0, [73.0, 73.0, 73.0]);
        let compact = layout(360.0, [40.0; 3]);
        assert!(labelled.count.width() < 64.0);
        assert!(compact.count.width() >= 64.0);
    }

    #[test]
    fn album_members_can_be_selected_individually() {
        let mut selection = MessageSelection::default();
        assert!(selection.toggle(10));
        assert!(selection.contains(10));
        assert!(!selection.contains(11));
        assert!(selection.toggle(12));
        assert_eq!(selection.ids(), vec![10, 12]);
        assert!(selection.toggle(10));
        assert_eq!(selection.ids(), vec![12]);
    }

    #[test]
    fn selection_stops_at_limit_and_releases_existing() {
        let mut selection = MessageSelection::default();
        for id in 0..100 {
            assert!(selection.toggle(id));
        }
        assert!(!selection.toggle(1000));
        assert_eq!(selection.len(), 100);
        assert!(!selection.contains(1000));
        assert!(selection.toggle(50));
        assert!(selection.toggle(1000));
        assert!(selection.contains(1000));
    }

    #[test]
    fn album_select_all_toggles_whole_group() {
        let mut selection = MessageSelection::default();
        assert!(selection.toggle_group(&[10, 11, 12]));
        assert_eq!(selection.ids(), vec![10, 11, 12]);
        assert!(selection.toggle_group(&[10, 11, 12]));
        assert!(selection.is_empty());

        assert!(selection.toggle(10));
        assert!(selection.toggle_group(&[10, 11, 12]));
        assert_eq!(selection.ids(), vec![10, 11, 12]);
    }

    #[test]
    fn album_select_all_never_partially_crosses_limit() {
        let mut selection = MessageSelection::default();
        for id in 0..99 {
            assert!(selection.toggle(id));
        }
        assert!(!selection.toggle_group(&[1000, 1001]));
        assert_eq!(selection.len(), 99);
        assert!(!selection.contains(1000));
    }
}
