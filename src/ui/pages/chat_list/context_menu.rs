//! 会话列表右键菜单：纯数据菜单条目、菜单动作映射与跨帧菜单宿主。

use super::*;
use crate::store::models::{ChatItem, ChatKind, TdFolder};
use crate::ui::components::context_menu::{ContextMenu, Menu, MenuItem};
use crate::ui::components::icons::Icon;
use eframe::egui::{Pos2, Ui};
use std::cell::RefCell;
use std::rc::Rc;

// ── 会话列表右键菜单 ────────────────────────────────────────
//
// 归档/取消归档 → 置顶/取消置顶 → 标为已读 / 标为未读 → 加入分组子菜单 →
// 静音/取消静音（归档会话不显示）→ 清空历史 → 退出群组/频道或删除会话（危险）→
// 开发者复制 JSON。
// 收藏夹（Saved）只给「选择」，本客户端还没有会话多选，先不弹菜单。
//
// UI 只产出 `ChatListMenuAction` 纯数据；TDLib 调用集中在
// `App::dispatch_chat_list_menu_action`（src/app/chat_list_actions.rs）。

/// 菜单动作（UI → 业务层的纯数据契约）。
#[derive(Debug, Clone)]
pub enum ChatListMenuAction {
    Archive(i64),
    Unarchive(i64),
    Pin {
        chat_id: i64,
        source: FolderSource,
        archived: bool,
        pinned: bool,
    },
    ToggleRead {
        chat: ChatItem,
        read: bool,
    },
    /// 清空聊天历史（仅删本端消息，不移除会话）。
    ClearHistory(ChatItem),
    Mute {
        chat_id: i64,
        mute: bool,
    },
    ToggleFolder {
        chat_id: i64,
        folder_id: i32,
        add: bool,
    },
    OpenFolderSettings,
    LeaveChat(ChatItem),
    DeleteChat(ChatItem),
    /// 开发者：复制 TDLib 原始 JSON（按会话类型逐项给出）。
    CopyJsonChat(i64),
    CopyJsonUser(i64),
    CopyJsonUserFull(i64),
    CopyJsonSecretChat(i32),
    CopyJsonSupergroup(i64),
    CopyJsonSupergroupFull(i64),
    CopyJsonBasicGroup(i64),
    CopyJsonBasicGroupFull(i64),
}

/// 构建菜单所需的宿主上下文（当前分组来源 / 聊天文件夹 / 开发者复制 JSON 开关）。
#[derive(Debug, Clone, Copy)]
pub struct ChatListMenuInput<'a> {
    /// 当前列表页对应的 TDLib 列表（决定置顶作用域）。
    pub source: FolderSource,
    /// 已加载的聊天文件夹（`updateChatFolders`）。
    pub folders: &'a [TdFolder],
    /// 开发者选项「右键菜单显示复制 JSON」。
    pub copy_json: bool,
}

/// 菜单条目 id（纯数据，便于单测菜单内容与顺序）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatMenuEntry {
    Archive,
    Unarchive,
    Pin,
    Unpin,
    MarkRead,
    MarkUnread,
    ClearHistory,
    Mute,
    Unmute,
    LeaveGroup,
    LeaveChannel,
    DeleteChat,
    FolderAdd(i32),
    FolderRemove(i32),
    ManageFolders,
    CreateFolder,
    CopyJson,
    CopyJsonUser,
    CopyJsonUserFull,
    CopyJsonSecretChat,
    CopyJsonSupergroup,
    CopyJsonSupergroupFull,
    CopyJsonBasicGroup,
    CopyJsonBasicGroupFull,
}

/// 菜单条目（含显示文案/图标/危险态）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatMenuItemSpec {
    Item {
        entry: ChatMenuEntry,
        label: String,
        icon: Icon,
        danger: bool,
    },
    Submenu {
        label: String,
        icon: Icon,
        children: Vec<ChatMenuItemSpec>,
    },
    Separator,
}

fn menu_item(
    entry: ChatMenuEntry,
    label: impl Into<String>,
    icon: Icon,
    danger: bool,
) -> ChatMenuItemSpec {
    ChatMenuItemSpec::Item {
        entry,
        label: label.into(),
        icon,
        danger,
    }
}

/// 纯函数：规则生成会话右键菜单内容（顺序 / 门控都在这里，方便单测）。
pub fn chat_menu_items(chat: &ChatItem, input: &ChatListMenuInput<'_>) -> Vec<ChatMenuItemSpec> {
    let mut items = Vec::new();
    // 收藏夹：只保留「选择」，会话多选还没迁移 → 不弹菜单。
    if chat.kind == ChatKind::Saved {
        return items;
    }

    let archived = chat.archived;

    // 归档 / 取消归档
    if archived {
        items.push(menu_item(
            ChatMenuEntry::Unarchive,
            "Unarchive",
            Icon::ArchiveRestore,
            false,
        ));
    } else {
        items.push(menu_item(
            ChatMenuEntry::Archive,
            "Archive",
            Icon::Archive,
            false,
        ));
    }

    // 置顶 / 取消置顶：置顶状态按 list 独立（分组内单独置顶 != 主列表置顶）
    if input.source.is_pinned(chat) {
        items.push(menu_item(
            ChatMenuEntry::Unpin,
            "Gift2Unpin",
            Icon::PinOff,
            false,
        ));
    } else {
        items.push(menu_item(ChatMenuEntry::Pin, "PinToTop", Icon::Pin, false));
    }

    // 标为已读 / 标为未读：始终给出这一项，
    // 文案与图标按当前是否已读切换。快捷方式 / 公共服务通知 / MTProto 代理
    // 这类特殊列表位置不提供标记入口（V1：入口可见性 = 权限判定）。
    if !chat.has_position_source {
        let unread = chat.unread > 0
            || chat.marked_as_unread
            || chat.unread_mention_count > 0
            || chat.unread_reaction_count > 0;
        items.push(menu_item(
            if unread {
                ChatMenuEntry::MarkRead
            } else {
                ChatMenuEntry::MarkUnread
            },
            crate::i18n::tr(
                if unread { "MarkAsRead" } else { "MarkAsUnread" },
                if unread {
                    "标为已读"
                } else {
                    "标为未读"
                },
            ),
            if unread { Icon::MailOpen } else { Icon::Mail },
            false,
        ));
    }

    // 加入分组 / 移出分组子菜单。
    if input.folders.is_empty() {
        items.push(menu_item(
            ChatMenuEntry::CreateFolder,
            "FilterNew",
            Icon::FolderPlus,
            false,
        ));
    } else {
        let mut children = Vec::new();
        for folder in input.folders {
            // 加入分组子菜单跳过当前文件夹，
            // 避免把「加入当前所在分组」这种无意义动作摆出来。
            if matches!(input.source, FolderSource::Folder(id) if id == folder.id) {
                continue;
            }
            if chat.folder_ids.contains(&folder.id) {
                children.push(menu_item(
                    ChatMenuEntry::FolderRemove(folder.id),
                    crate::i18n::tr_owned("own.shell.remove_from").replacen("{}", &folder.name, 1),
                    Icon::FolderMinus,
                    true,
                ));
            } else {
                children.push(menu_item(
                    ChatMenuEntry::FolderAdd(folder.id),
                    folder.name.clone(),
                    Icon::FolderPlus,
                    false,
                ));
            }
        }
        children.push(ChatMenuItemSpec::Separator);
        children.push(menu_item(
            ChatMenuEntry::ManageFolders,
            "FilterEditAll",
            Icon::Folder,
            false,
        ));
        items.push(ChatMenuItemSpec::Submenu {
            label: "FilterAddTo".to_owned(),
            icon: Icon::FolderPlus,
            children,
        });
    }

    // 静音 / 取消静音：归档会话没有通知可关。
    if !archived {
        if chat.muted {
            items.push(menu_item(
                ChatMenuEntry::Unmute,
                "PlayerAudioUnmute",
                Icon::BellRing,
                false,
            ));
        } else {
            items.push(menu_item(ChatMenuEntry::Mute, "Mute", Icon::BellOff, false));
        }
    }

    // 清空历史：
    // 特殊列表位置与频道不给。本客户端还没有 supergroup 详情里的公开用户名
    // 缓存，频道由 kind 排除，超级群保守放行（与顶栏菜单同一判定口径）。
    let can_clear_history =
        !chat.has_position_source && chat.kind != ChatKind::Channel && chat.kind != ChatKind::Saved;
    if can_clear_history {
        items.push(ChatMenuItemSpec::Separator);
        items.push(menu_item(
            ChatMenuEntry::ClearHistory,
            crate::i18n::tr("ClearHistory", "ClearHistory"),
            Icon::Trash2,
            true,
        ));
    }

    // 退出群组/频道 或 删除会话（危险 + 上方分隔条）。
    items.push(ChatMenuItemSpec::Separator);
    match chat.kind {
        ChatKind::Group => items.push(menu_item(
            ChatMenuEntry::LeaveGroup,
            "LeaveMegaMenu",
            Icon::LogOut,
            true,
        )),
        ChatKind::Channel => items.push(menu_item(
            ChatMenuEntry::LeaveChannel,
            "LeaveChannelMenu",
            Icon::LogOut,
            true,
        )),
        _ => items.push(menu_item(
            ChatMenuEntry::DeleteChat,
            "own.settings-misc.delete_conversation",
            Icon::Trash2,
            true,
        )),
    }

    // 开发者：复制原始 JSON。按 chat.type 追加子项：
    // chat 恒有；private → user / userFullInfo；secret → secretChat + user 两项；
    // supergroup → supergroup / supergroupFullInfo；basicGroup → basicGroup / basicGroupFullInfo。
    if input.copy_json {
        items.push(ChatMenuItemSpec::Separator);
        items.push(menu_item(
            ChatMenuEntry::CopyJson,
            "own.common.copy_chat_json",
            Icon::Copy,
            false,
        ));
        if chat.user_id.is_some() {
            items.push(menu_item(
                ChatMenuEntry::CopyJsonUser,
                "own.common.copy_user_json",
                Icon::Copy,
                false,
            ));
            items.push(menu_item(
                ChatMenuEntry::CopyJsonUserFull,
                "own.common.copy_userfullinfo_json",
                Icon::Copy,
                false,
            ));
        }
        if chat.secret_chat_id.is_some() {
            items.push(menu_item(
                ChatMenuEntry::CopyJsonSecretChat,
                "复制 secretChat JSON",
                Icon::Copy,
                false,
            ));
        }
        if chat.supergroup_id.is_some() {
            items.push(menu_item(
                ChatMenuEntry::CopyJsonSupergroup,
                "复制 supergroup JSON",
                Icon::Copy,
                false,
            ));
            items.push(menu_item(
                ChatMenuEntry::CopyJsonSupergroupFull,
                "复制 supergroupFullInfo JSON",
                Icon::Copy,
                false,
            ));
        }
        if chat.basic_group_id.is_some() {
            items.push(menu_item(
                ChatMenuEntry::CopyJsonBasicGroup,
                "复制 basicGroup JSON",
                Icon::Copy,
                false,
            ));
            items.push(menu_item(
                ChatMenuEntry::CopyJsonBasicGroupFull,
                "复制 basicGroupFullInfo JSON",
                Icon::Copy,
                false,
            ));
        }
    }

    items
}

pub(super) fn menu_entry_action(
    entry: ChatMenuEntry,
    chat: &ChatItem,
    source: FolderSource,
) -> ChatListMenuAction {
    match entry {
        ChatMenuEntry::Archive => ChatListMenuAction::Archive(chat.id),
        ChatMenuEntry::Unarchive => ChatListMenuAction::Unarchive(chat.id),
        ChatMenuEntry::Pin => ChatListMenuAction::Pin {
            chat_id: chat.id,
            source,
            archived: chat.archived,
            pinned: true,
        },
        ChatMenuEntry::Unpin => ChatListMenuAction::Pin {
            chat_id: chat.id,
            source,
            archived: chat.archived,
            pinned: false,
        },
        ChatMenuEntry::MarkRead => ChatListMenuAction::ToggleRead {
            chat: chat.clone(),
            read: true,
        },
        ChatMenuEntry::MarkUnread => ChatListMenuAction::ToggleRead {
            chat: chat.clone(),
            read: false,
        },
        ChatMenuEntry::ClearHistory => ChatListMenuAction::ClearHistory(chat.clone()),
        ChatMenuEntry::Mute => ChatListMenuAction::Mute {
            chat_id: chat.id,
            mute: true,
        },
        ChatMenuEntry::Unmute => ChatListMenuAction::Mute {
            chat_id: chat.id,
            mute: false,
        },
        ChatMenuEntry::LeaveGroup | ChatMenuEntry::LeaveChannel => {
            ChatListMenuAction::LeaveChat(chat.clone())
        }
        ChatMenuEntry::DeleteChat => ChatListMenuAction::DeleteChat(chat.clone()),
        ChatMenuEntry::FolderAdd(folder_id) => ChatListMenuAction::ToggleFolder {
            chat_id: chat.id,
            folder_id,
            add: true,
        },
        ChatMenuEntry::FolderRemove(folder_id) => ChatListMenuAction::ToggleFolder {
            chat_id: chat.id,
            folder_id,
            add: false,
        },
        ChatMenuEntry::ManageFolders | ChatMenuEntry::CreateFolder => {
            ChatListMenuAction::OpenFolderSettings
        }
        ChatMenuEntry::CopyJson => ChatListMenuAction::CopyJsonChat(chat.id),
        ChatMenuEntry::CopyJsonUser => {
            ChatListMenuAction::CopyJsonUser(chat.user_id.unwrap_or_default())
        }
        ChatMenuEntry::CopyJsonUserFull => {
            ChatListMenuAction::CopyJsonUserFull(chat.user_id.unwrap_or_default())
        }
        ChatMenuEntry::CopyJsonSecretChat => {
            ChatListMenuAction::CopyJsonSecretChat(chat.secret_chat_id.unwrap_or_default())
        }
        ChatMenuEntry::CopyJsonSupergroup => {
            ChatListMenuAction::CopyJsonSupergroup(chat.supergroup_id.unwrap_or_default())
        }
        ChatMenuEntry::CopyJsonSupergroupFull => {
            ChatListMenuAction::CopyJsonSupergroupFull(chat.supergroup_id.unwrap_or_default())
        }
        ChatMenuEntry::CopyJsonBasicGroup => {
            ChatListMenuAction::CopyJsonBasicGroup(chat.basic_group_id.unwrap_or_default())
        }
        ChatMenuEntry::CopyJsonBasicGroupFull => {
            ChatListMenuAction::CopyJsonBasicGroupFull(chat.basic_group_id.unwrap_or_default())
        }
    }
}

fn build_menu(
    items: &[ChatMenuItemSpec],
    chat: &ChatItem,
    source: FolderSource,
    slot: &Rc<RefCell<Option<ChatListMenuAction>>>,
) -> Menu {
    let mut menu = Menu::new().width(208.0);
    for item in items {
        match item {
            ChatMenuItemSpec::Separator => menu = menu.separator(),
            ChatMenuItemSpec::Item {
                entry,
                label,
                icon,
                danger,
            } => {
                let action = menu_entry_action(*entry, chat, source);
                let slot = Rc::clone(slot);
                let mut row = MenuItem::new(crate::i18n::tr_owned(label), move || {
                    *slot.borrow_mut() = Some(action);
                })
                .icon(*icon);
                if *danger {
                    row = row.danger();
                }
                menu = menu.item(row);
            }
            ChatMenuItemSpec::Submenu {
                label,
                icon,
                children,
            } => {
                let submenu = build_menu(children, chat, source, slot);
                menu =
                    menu.item(MenuItem::submenu(crate::i18n::tr_owned(label), submenu).icon(*icon));
            }
        }
    }
    menu
}

pub(super) struct ChatMenuRequest {
    pub(super) chat: ChatItem,
    pub(super) position: Pos2,
}

#[derive(Default)]
pub(super) struct ChatMenuHost {
    pub(super) menu: ContextMenu,
    action: Option<Rc<RefCell<Option<ChatListMenuAction>>>>,
}

thread_local! {
    pub(super) static CHAT_MENU_REQUEST: RefCell<Option<ChatMenuRequest>> = const { RefCell::new(None) };
    pub(super) static CHAT_MENU_HOST: RefCell<Option<ChatMenuHost>> = const { RefCell::new(None) };
}

/// 宿主每帧调用一次：处理本帧右键请求、渲染已打开的菜单，并取走被点击的动作。
///
/// 接线位置：对话列表渲染完之后（`egui_ui::chat_list_body` 或 ui_bridge），
/// 同帧把返回的动作交给 `App::dispatch_chat_list_menu_action`：
///
/// ```text
/// let input = chat_list::ChatListMenuInput {
///     source: self.folder_tabs[self.active_tab].source,
///     folders: &self.chat_folders,
///     copy_json: self.settings.net_extra.dev_copy_json,
/// };
/// if let Some(action) = chat_list::show_chat_context_menu(ui, &input) {
///     self.dispatch_chat_list_menu_action(action);
/// }
/// ```
pub fn show_chat_context_menu(
    ui: &Ui,
    input: &ChatListMenuInput<'_>,
) -> Option<ChatListMenuAction> {
    let ctx = ui.ctx();

    if let Some(request) = CHAT_MENU_REQUEST.with(|pending| pending.borrow_mut().take()) {
        let items = chat_menu_items(&request.chat, input);
        if items.is_empty() {
            CHAT_MENU_HOST.with(|host| *host.borrow_mut() = None);
        } else {
            let slot: Rc<RefCell<Option<ChatListMenuAction>>> = Rc::new(RefCell::new(None));
            let menu = build_menu(&items, &request.chat, input.source, &slot);
            CHAT_MENU_HOST.with(|host| {
                let mut host = host.borrow_mut();
                let host = host.get_or_insert_with(ChatMenuHost::default);
                host.menu.open_at(ctx, menu, request.position);
                host.action = Some(slot);
            });
        }
    }

    let mut result = None;
    CHAT_MENU_HOST.with(|host| {
        let mut host = host.borrow_mut();
        let Some(open) = host.as_mut() else {
            return;
        };
        let _ = open.menu.show(ctx);
        if let Some(action) = open.menu.take_action() {
            action();
        }
        if let Some(slot) = open.action.as_ref() {
            result = slot.borrow_mut().take();
        }
        if !open.menu.is_open() {
            *host = None;
        }
    });
    result
}

/// Android 系统返回键：会话列表右键菜单是否展开。
pub fn chat_context_menu_open() -> bool {
    CHAT_MENU_HOST.with(|host| {
        host.borrow()
            .as_ref()
            .is_some_and(|host| host.menu.is_open())
    })
}

/// 收起会话列表右键菜单，并丢掉尚未消费的菜单请求。
pub fn close_chat_context_menu() {
    CHAT_MENU_REQUEST.with(|pending| {
        *pending.borrow_mut() = None;
    });
    CHAT_MENU_HOST.with(|host| {
        let mut slot = host.borrow_mut();
        if let Some(host) = slot.as_mut() {
            host.menu.close();
        }
        *slot = None;
    });
}
