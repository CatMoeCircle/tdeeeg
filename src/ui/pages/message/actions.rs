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
/// 其余沿用 tr_own 的中文反查表。
fn menu_label(label: &'static str) -> String {
    match label {
        "翻译" => crate::i18n::tr("TranslateMessage", "翻译"),
        "显示原文" => crate::i18n::tr("ShowOriginalButton", "显示原文"),
        "引用" => crate::i18n::tr("QuoteSelectedPart", "引用"),
        _ => crate::i18n::tr_own(label),
    }
}

/// 「撤回投票」的可见性：撤回的是**自己投的那一票**，所以只有真正投过票、
/// 投票允许改票、尚未关闭、且当前没有投票限制时才该出现。
///
pub(crate) fn poll_retract_entry(poll: &PollMsg, message_id: i64) -> bool {
    message_id > 0
        && !poll.closed
        && poll.allow_revoting
        && poll.vote_restriction.trim().is_empty()
        && poll.options.iter().any(|option| option.chosen)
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
    /// TDLib getMessageProperties 的结果；None = 未请求（按 web 的乐观规则处理）。
    pub props: crate::store::permissions::MessageProps,
    /// 当前用户能否添加回应（由 store::permissions::SendRights::can_react 判定）。
    pub can_react: bool,
    /// 最近使用的 emoji（用于菜单顶部快捷回应栏）。
    pub recent_emoji: Vec<String>,
    /// 右键那一刻正文里的选中片段与 UTF-16 起点（None = 没有选中）。
    pub selected_text: Option<(String, usize)>,
}

/// 测试兼容入口：用默认权限（乐观）规划菜单，等价于真实权限全开。
#[cfg(test)]
fn menu_entries(
    msg: &MessageView,
    kind: ChatKind,
    pinned: bool,
    chat_id: Option<i64>,
    copy_json: bool,
    translated: bool,
    show_translate: bool,
) -> Vec<MessageMenuEntry> {
    menu_entries_with_rights(
        msg,
        kind,
        pinned,
        chat_id,
        copy_json,
        translated,
        show_translate,
        MessageMenuRights::default(),
    )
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
    // 菜单里不再重复「回应」项——Telegram 也没有这一项，对吧。

    if !saved_or_secret && props.can_reply() {
        entries.push(item("回复", Icon::Reply, MessageAction::Reply(id), false));
        // 只有真的选了正文片段才出现；没有选区时菜单里不该多出一条「引用」。
        if let Some((text, position)) = selected_text.as_ref() {
            if !text.trim().is_empty() {
                entries.push(item(
                    "引用",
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
    entries.push(item("选择", Icon::Check, MessageAction::Select(id), false));

    // 编辑入口：TDLib `can_be_edited`（明确拒绝一律不给，未知只对自己的消息乐观）+
    // 内容本身可编辑（正文 / 媒体说明，见 `MessageContent::edit_target`）。
    // 不再只认纯文本：带 caption 的媒体 / 文件同样可编辑（发送时走 editMessageCaption）。
    if crate::store::permissions::chat_allows_message_edit(kind)
        && props.can_edit(msg.outgoing)
        && msg.content.edit_target().is_some()
    {
        entries.push(item("编辑", Icon::Pencil, MessageAction::Edit(id), false));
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
            "转发",
            Icon::Share2,
            MessageAction::Forward(vec![id]),
            false,
        ));
    }
    if !saved_or_secret && props.can_save() {
        entries.push(item(
            "保存到收藏",
            Icon::Bookmark,
            MessageAction::Save(id),
            false,
        ));
    }

    if show_translate && !copy_text.is_empty() {
        if translated {
            entries.push(item(
                "显示原文",
                Icon::Languages,
                MessageAction::ShowOriginal(id),
                false,
            ));
        }
        entries.push(item(
            "翻译",
            Icon::Languages,
            MessageAction::Translate(id),
            false,
        ));
    }
    if props.can_get_link() && !saved_or_secret {
        entries.push(item(
            "复制链接",
            Icon::Link2,
            MessageAction::CopyLink(id),
            false,
        ));
    }
    if props.can_get_viewers() {
        entries.push(item(
            "查看回应者",
            Icon::Eye,
            MessageAction::Viewers(id),
            false,
        ));
    }
    if props.can_get_author() {
        entries.push(item(
            "查看真实作者",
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
            "语音转文字",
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
                    "撤回投票",
                    Icon::RefreshCw,
                    MessageAction::PollRetract(id),
                    false,
                ));
            }
            if stop {
                entries.push(item(
                    "停止投票",
                    Icon::Ban,
                    MessageAction::PollStop(id),
                    true,
                ));
            }
        }
    }
    if !msg.outgoing && !saved_or_secret && props.can_report() {
        entries.push(item("举报", Icon::Flag, MessageAction::Report(id), true));
    }
    if !saved_or_secret {
        entries.push(MessageMenuEntry::Separator);
        if props.can_pin() {
            entries.push(item(
                if pinned { "取消置顶" } else { "置顶" },
                if pinned { Icon::PinOff } else { Icon::Pin },
                MessageAction::Pin { id, unpin: pinned },
                false,
            ));
        }
    }
    if props.can_delete() {
        entries.push(item(
            "删除",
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
}

impl MessageMenuController {
    pub fn is_open(&self) -> bool {
        self.menu.is_open()
    }

    pub fn close(&mut self) {
        self.menu.close();
        *self.pending.borrow_mut() = None;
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
            for emoji in rights.recent_emoji.iter().take(6).cloned() {
                let pending = pending.clone();
                let value = crate::data::emoji::EmojiRef::Unicode(emoji.clone());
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
            // 注入动态 emoji 渲染器：胶囊优先画 TGS（Telegram 就是这样）。
            // 加载中由这里画同尺寸骨架并返回 true（不白闪静态字形、不空白）；
            // 只有 TDLib 明确没有该 emoji 的动画时才返回 false，让 reaction_bar
            // 回退静态字形。
            menu = menu.reaction_row(ReactionRow::new(items, Some(more)).with_renderer(
                std::rc::Rc::new(|ui: &egui::Ui, emoji: &str, rect: egui::Rect| {
                    let paint = crate::ui::components::emoji::paint_reaction_anim(ui, emoji, rect);
                    if paint {
                        return true;
                    }
                    if crate::ui::components::emoji::reaction_anim_unavailable(emoji) {
                        return false;
                    }
                    crate::ui::components::sticker::paint_placeholder(ui, rect, None);
                    true
                }),
            ));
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

/// 绘制 Web SelectionToolbar：关闭 → 计数 → 转发 → 复制 → 删除。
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::message::{MessageContent, TextContent};

    fn message(id: i64, text: &str, outgoing: bool) -> MessageView {
        MessageView {
            id,
            outgoing,
            content: MessageContent::Text(TextContent {
                text: text.to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn selection_is_stable_and_capped() {
        let mut selection = MessageSelection::default();
        selection.toggle(9);
        selection.toggle(3);
        selection.toggle(9);
        assert_eq!(selection.ids(), vec![3]);
        selection.clear();
        for id in 0..MAX_SELECTED as i64 {
            assert!(selection.toggle(id));
        }
        assert_eq!(selection.len(), MAX_SELECTED);
        assert!(!selection.toggle(10_000));
        assert!(selection.toggle(0));
        assert_eq!(selection.len(), MAX_SELECTED - 1);
    }

    #[test]
    fn selection_retain_drops_messages_from_previous_chats() {
        let mut selection = MessageSelection::default();
        selection.toggle(1);
        selection.toggle(2);
        selection.toggle(3);
        selection.retain(&[1, 3].into_iter().collect());
        assert_eq!(selection.ids(), vec![1, 3]);
    }

    #[test]
    fn selected_text_uses_store_order_and_skips_empty() {
        let messages = vec![
            message(1, " first ", false),
            message(2, "", false),
            message(3, "third", false),
        ];
        let selection = MessageSelection {
            ids: [3, 1, 2].into_iter().collect(),
        };
        assert_eq!(
            selected_plain_text(&messages, &selection.ids()),
            "first
third"
        );
    }

    #[test]
    fn toolbar_geometry_stays_inside_message_container() {
        let container = Rect::from_min_size(Pos2::new(40.0, 20.0), Vec2::new(800.0, 600.0));
        let rect = toolbar_rect(container);
        assert_eq!(rect.width(), TOOLBAR_MAX_W);
        assert_eq!(rect.height(), TOOLBAR_H);
        assert_eq!(rect.center().x, container.center().x);
        assert_eq!(rect.bottom(), container.bottom() - TOOLBAR_BOTTOM);
        assert!(container.contains_rect(rect));
    }

    #[test]
    fn centered_messages_have_no_context_menu() {
        let mut msg = message(7, "service", false);
        msg.content = MessageContent::Service(Default::default());
        assert!(menu_entries(&msg, ChatKind::Group, false, Some(1), true, false, true).is_empty());
    }

    /// 权限快照：只放开 TDLib 明确允许的举报能力（信息型能力的允许侧）。
    fn rights_allowing_report() -> MessageMenuRights {
        MessageMenuRights {
            props: crate::store::permissions::MessageProps {
                can_report_chat: Some(true),
                ..Default::default()
            },
            can_react: false,
            recent_emoji: Vec::new(),
            selected_text: None,
        }
    }

    fn rights_with_selection(text: &str, position: usize) -> MessageMenuRights {
        MessageMenuRights {
            selected_text: Some((text.to_string(), position)),
            ..Default::default()
        }
    }

    fn has_quote(entries: &[MessageMenuEntry]) -> bool {
        entries.iter().any(|entry| {
            matches!(
                entry,
                MessageMenuEntry::Item {
                    action: MessageAction::Quote { .. },
                    ..
                }
            )
        })
    }

    #[test]
    fn quote_entry_only_exists_with_selected_text() {
        let msg = message(7, "hello world", false);
        let without = menu_entries_with_rights(
            &msg,
            ChatKind::Private,
            false,
            Some(1),
            false,
            false,
            true,
            MessageMenuRights::default(),
        );
        assert!(!has_quote(&without), "没有选区时不能多出「引用」");

        let with = menu_entries_with_rights(
            &msg,
            ChatKind::Private,
            false,
            Some(1),
            false,
            false,
            true,
            rights_with_selection("world", 6),
        );
        assert!(has_quote(&with), "选中片段后应出现「引用」");
    }

    #[test]
    fn copy_entry_uses_selected_fragment() {
        let msg = message(7, "hello world", false);
        let entries = menu_entries_with_rights(
            &msg,
            ChatKind::Private,
            false,
            Some(1),
            false,
            false,
            true,
            rights_with_selection("world", 6),
        );
        let copied = entries.iter().find_map(|entry| match entry {
            MessageMenuEntry::Item {
                action: MessageAction::Copy(text),
                ..
            } => Some(text.as_str()),
            _ => None,
        });
        assert_eq!(copied, Some("world"), "「复制文本」应复制选中片段");
    }

    #[test]
    fn quote_entry_does_not_appear_in_secret_chats() {
        let msg = message(7, "hello world", false);
        let entries = menu_entries_with_rights(
            &msg,
            ChatKind::Secret,
            false,
            Some(1),
            false,
            false,
            true,
            rights_with_selection("world", 6),
        );
        assert!(!has_quote(&entries));
    }

    /// 举报是信息型能力：没有 messageProperties 时不显示（V1 拒绝侧），
    /// 明确允许后才出现（允许侧）。
    #[test]
    fn report_entry_requires_tdlib_permission() {
        let incoming = message(7, "hello", false);
        let denied = menu_entries(
            &incoming,
            ChatKind::Private,
            false,
            Some(1),
            true,
            false,
            true,
        );
        assert!(!denied.iter().any(|entry| matches!(
            entry,
            MessageMenuEntry::Item {
                action: MessageAction::Report(_),
                ..
            }
        )));
        let allowed = menu_entries_with_rights(
            &incoming,
            ChatKind::Private,
            false,
            Some(1),
            true,
            false,
            true,
            rights_allowing_report(),
        );
        assert!(allowed.iter().any(|entry| matches!(
            entry,
            MessageMenuEntry::Item {
                action: MessageAction::Report(7),
                ..
            }
        )));
    }

    #[test]
    fn menu_gates_edit_report_pin_and_copy() {
        let incoming = message(7, "hello", false);
        let entries = menu_entries_with_rights(
            &incoming,
            ChatKind::Private,
            false,
            Some(1),
            true,
            false,
            true,
            rights_allowing_report(),
        );
        assert!(entries.iter().any(|entry| matches!(
            entry,
            MessageMenuEntry::Item {
                action: MessageAction::Report(7),
                ..
            }
        )));
        assert!(!entries.iter().any(|entry| matches!(
            entry,
            MessageMenuEntry::Item {
                action: MessageAction::Edit(_),
                ..
            }
        )));
        assert!(entries.iter().any(|entry| matches!(entry, MessageMenuEntry::Item { action: MessageAction::Copy(text), .. } if text == "hello")));
        assert!(entries.iter().any(|entry| matches!(
            entry,
            MessageMenuEntry::Item {
                action: MessageAction::CopyJson { .. },
                ..
            }
        )));

        let outgoing = message(8, "mine", true);
        let secret = menu_entries(
            &outgoing,
            ChatKind::Secret,
            false,
            Some(1),
            false,
            false,
            true,
        );
        assert!(!secret.iter().any(|entry| matches!(
            entry,
            MessageMenuEntry::Item {
                action: MessageAction::Edit(_) | MessageAction::Pin { .. },
                ..
            }
        )));
        assert!(!secret.iter().any(|entry| matches!(
            entry,
            MessageMenuEntry::Item {
                action: MessageAction::Report(_),
                ..
            }
        )));
    }

    /// 菜单里有没有「编辑」项。
    fn has_edit(entries: &[MessageMenuEntry]) -> bool {
        entries.iter().any(|entry| {
            matches!(
                entry,
                MessageMenuEntry::Item {
                    action: MessageAction::Edit(_),
                    ..
                }
            )
        })
    }

    /// 编辑入口（允许 / 拒绝两侧）：TDLib `can_be_edited` + 内容可编辑（正文 / 媒体说明），
    /// 不再只认纯文本——带 caption 的媒体 / 文件同样出现「编辑」。
    #[test]
    fn edit_is_offered_for_text_and_captioned_media() {
        let text = message(8, "mine", true);
        assert!(
            has_edit(&menu_entries(
                &text,
                ChatKind::Private,
                false,
                Some(1),
                false,
                false,
                true
            )),
            "自己的文本消息要能编辑"
        );

        // 带说明的媒体：编辑的是 caption，发送时走 editMessageCaption。
        let mut media = message(9, "media", true);
        media.content = MessageContent::Media(Default::default());
        assert!(
            has_edit(&menu_entries(
                &media,
                ChatKind::Private,
                false,
                Some(1),
                false,
                false,
                true
            )),
            "媒体说明同样可编辑"
        );

        // 文件（文档 / 音频）的说明同理。
        let mut file = message(10, "doc", true);
        file.content = MessageContent::File(Default::default());
        assert!(has_edit(&menu_entries(
            &file,
            ChatKind::Private,
            false,
            Some(1),
            false,
            false,
            true
        )));

        // 投票本客户端没有编辑器：不画点了没反应的入口（V2）。
        let mut poll = message(11, "poll", true);
        poll.content = MessageContent::Poll(Default::default());
        assert!(!has_edit(&menu_entries(
            &poll,
            ChatKind::Group,
            false,
            Some(1),
            false,
            false,
            true
        )));

        // 属性还没到：别人的消息不画入口（拒绝侧），自己的消息乐观放行。
        let incoming = message(12, "theirs", false);
        assert!(!has_edit(&menu_entries(
            &incoming,
            ChatKind::Group,
            false,
            Some(1),
            false,
            false,
            true
        )));
        // 属性明确允许（管理员编辑群里别人的消息）：允许侧。
        let allowed = menu_entries_with_rights(
            &incoming,
            ChatKind::Group,
            false,
            Some(1),
            false,
            false,
            true,
            MessageMenuRights {
                props: crate::store::permissions::MessageProps {
                    can_be_edited: Some(true),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        assert!(has_edit(&allowed), "管理员可以编辑别人的消息");
        // 属性明确拒绝（超时 / 已删除）：自己的消息也不给入口（拒绝侧）。
        let denied = menu_entries_with_rights(
            &text,
            ChatKind::Private,
            false,
            Some(1),
            false,
            false,
            true,
            MessageMenuRights {
                props: crate::store::permissions::MessageProps {
                    can_be_edited: Some(false),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        assert!(!has_edit(&denied), "TDLib 拒绝时不画编辑");
    }

    #[test]
    fn incoming_secret_messages_cannot_be_reported() {
        let incoming = message(9, "private", false);
        let entries = menu_entries(
            &incoming,
            ChatKind::Secret,
            false,
            Some(1),
            false,
            false,
            true,
        );
        assert!(!entries.iter().any(|entry| matches!(
            entry,
            MessageMenuEntry::Item {
                action: MessageAction::Report(_),
                ..
            }
        )));
    }

    fn has_translate(entries: &[MessageMenuEntry]) -> bool {
        entries.iter().any(|entry| {
            matches!(
                entry,
                MessageMenuEntry::Item {
                    action: MessageAction::Translate(_),
                    ..
                }
            )
        })
    }

    fn has_show_original(entries: &[MessageMenuEntry]) -> bool {
        entries.iter().any(|entry| {
            matches!(
                entry,
                MessageMenuEntry::Item {
                    action: MessageAction::ShowOriginal(_),
                    ..
                }
            )
        })
    }

    #[test]
    fn translate_entry_follows_show_button_setting() {
        let msg = message(11, "hello", false);
        // 开关打开 + 含文本 → 出现「翻译」，未翻译时没有「显示原文」。
        let entries = menu_entries(&msg, ChatKind::Private, false, Some(1), false, false, true);
        assert!(has_translate(&entries));
        assert!(!has_show_original(&entries));
        // 开关关闭 → 整个翻译入口消失。
        let entries = menu_entries(&msg, ChatKind::Private, false, Some(1), false, false, false);
        assert!(!has_translate(&entries));
        assert!(!has_show_original(&entries));
    }

    #[test]
    fn translated_message_offers_show_original_next_to_translate() {
        let msg = message(12, "hello", false);
        let entries = menu_entries(&msg, ChatKind::Private, false, Some(1), false, true, true);
        assert!(has_show_original(&entries));
        assert!(has_translate(&entries));
        // 顺序：显示原文 在 翻译 之前，紧挨着。
        let show = entries
            .iter()
            .position(|entry| {
                matches!(
                    entry,
                    MessageMenuEntry::Item {
                        action: MessageAction::ShowOriginal(12),
                        ..
                    }
                )
            })
            .expect("显示原文");
        let translate = entries
            .iter()
            .position(|entry| {
                matches!(
                    entry,
                    MessageMenuEntry::Item {
                        action: MessageAction::Translate(12),
                        ..
                    }
                )
            })
            .expect("翻译");
        assert_eq!(show + 1, translate);
    }

    #[test]
    fn translate_menu_labels_use_unigram_keys() {
        // 菜单文案必须走 key（英文语言包下是 Translate / Show Original）
        // 不能落到 tr_own 的「翻译」→ TranslateMessages（那是设置页标题）。
        assert_eq!(
            menu_label("翻译"),
            crate::i18n::tr("TranslateMessage", "翻译")
        );
        assert_eq!(
            menu_label("显示原文"),
            crate::i18n::tr("ShowOriginalButton", "显示原文")
        );
        assert_eq!(menu_label("回复"), crate::i18n::tr_own("回复"));
    }

    /// 投票消息：只填菜单判定真正看得到的字段（选项是否选中 / 是否允许改票 / 是否关闭）。
    fn poll_message(
        id: i64,
        outgoing: bool,
        voted: bool,
        allow_revoting: bool,
        closed: bool,
    ) -> MessageView {
        let mut msg = message(id, "", outgoing);
        msg.content = MessageContent::Poll(PollMsg {
            options: vec![crate::store::message::PollOption {
                chosen: voted,
                ..Default::default()
            }],
            allow_revoting,
            closed,
            ..Default::default()
        });
        msg
    }

    fn poll_entries(poll: &MessageView) -> Vec<MessageMenuEntry> {
        menu_entries(poll, ChatKind::Group, false, Some(1), false, false, true)
    }

    fn has_poll_action(entries: &[MessageMenuEntry], want_retract: bool) -> bool {
        entries.iter().any(|entry| match entry {
            MessageMenuEntry::Item {
                action: MessageAction::PollRetract(_),
                ..
            } => want_retract,
            MessageMenuEntry::Item {
                action: MessageAction::PollStop(_),
                ..
            } => !want_retract,
            _ => false,
        })
    }

    /// 「撤回投票」的对象是自己那一票：没投过时隐藏（拒绝侧），投过票且允许改票时显示（允许侧）。
    #[test]
    fn poll_retract_requires_a_vote_to_retract() {
        let not_voted = poll_message(20, false, false, true, false);
        assert!(
            !has_poll_action(&poll_entries(&not_voted), true),
            "没投票不应出现「撤回投票」"
        );

        let voted = poll_message(21, false, true, true, false);
        assert!(
            has_poll_action(&poll_entries(&voted), true),
            "投过票且允许改票必须能撤回"
        );

        // 不允许改票 / 已关闭：撤回同样不该出现。
        let no_revote = poll_message(22, false, true, false, false);
        assert!(!has_poll_action(&poll_entries(&no_revote), true));
        let closed = poll_message(23, false, true, true, true);
        assert!(!has_poll_action(&poll_entries(&closed), true));
    }

    /// 「停止投票」只给投票发起人；别人的投票画这一项点了只会被服务端拒绝。
    #[test]
    fn poll_stop_is_only_offered_to_the_poll_owner() {
        let mine = poll_message(30, true, false, true, false);
        assert!(has_poll_action(&poll_entries(&mine), false));

        let others = poll_message(31, false, false, true, false);
        assert!(!has_poll_action(&poll_entries(&others), false));

        let closed = poll_message(32, true, false, true, true);
        assert!(!has_poll_action(&poll_entries(&closed), false));
    }

    #[test]
    fn empty_content_does_not_offer_copy_or_translate() {
        let mut poll = message(10, "", true);
        poll.content = MessageContent::Poll(Default::default());
        let entries = menu_entries(&poll, ChatKind::Group, false, Some(1), false, false, true);
        assert!(!entries.iter().any(|entry| matches!(
            entry,
            MessageMenuEntry::Item {
                action: MessageAction::Copy(_),
                ..
            }
        )));
        assert!(!entries.iter().any(|entry| matches!(
            entry,
            MessageMenuEntry::Item {
                action: MessageAction::Translate(_),
                ..
            }
        )));
    }

    /// 消息右键菜单打开后，面板外滚动应让菜单消失。
    #[test]
    fn message_menu_closes_when_scrolling_outside() {
        let ctx = egui::Context::default();
        let msg = message(7, "hello", false);
        let mut menu = MessageMenuController::default();
        menu.open(
            &ctx,
            &msg,
            ChatKind::Private,
            false,
            Some(1),
            false,
            MessageMenuRights::default(),
            Pos2::new(100.0, 100.0),
        );
        assert!(menu.is_open(), "右键菜单应已打开");

        let raw = |events: Vec<egui::Event>| egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(
            raw(vec![egui::Event::PointerMoved(Pos2::new(600.0, 500.0))]),
            |ui| {
                assert!(menu.show(ui.ctx()).is_none());
                assert!(menu.is_open());
            },
        );
        output.textures_delta.clear();

        let mut output = ctx.run_ui(
            raw(vec![
                egui::Event::PointerMoved(Pos2::new(600.0, 500.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(0.0, -40.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::NONE,
                },
            ]),
            |ui| {
                assert!(menu.show(ui.ctx()).is_none());
            },
        );
        output.textures_delta.clear();
        assert!(!menu.is_open(), "消息右键菜单在面板外滚动时应关闭");
    }
}
