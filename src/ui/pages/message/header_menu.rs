//! 会话顶栏「更多」菜单：
//!
//! 菜单按会话类型 / 成员身份 / 静音状态 / 平台能力逐项拼出条目集合与显示条件，
//! 但**只收录本客户端真正接得上的动作**——需要 Premium、
//! 礼物或论坛话题创建等当前还没有入口的条目直接不显示，避免「点了没反应」的假按钮
//! （AGENTS.md 交互与视觉红线第 2 条：工具条按钮不许拿跳转占位、菜单不许放假条目）。
//!
//! 结构分三层，全部是纯数据 / 纯函数，便于单测：
//! - [ChatMenuState]：条目判定所需的会话状态快照，App 在 src/app/ui_messages.rs 的
//!   chat_menu_state() 里从 ChatItem + MembershipStore + UserInfo 拼好，每帧写进 ctx；
//! - [header_menu_entries]：纯函数，顺序产出 [HeaderMenuRow] 列表
//! - [ChatHeaderMenu]：跨帧菜单宿主（ContextMenu 含 FnOnce，不满足 egui 临时数据的
//!   Clone + Send + Sync，所以与 chat_list / profile 的右键菜单一致用 thread_local 持有）；
//! - [set_state] / [state] / [take_pending]：状态与动作的跨模块同帧通道（线程页的
//!   ThreadData 由 src/app/thread.rs 构造，不在本模块写作用域，两个页面共用这一份）。

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;

use crate::store::models::{ChatItem, ChatKind};
use crate::ui::components::context_menu::{ContextMenu, Menu, MenuAnchor, MenuItem};
use crate::ui::components::icons::Icon;
use crate::ui::pages::message::header::MoreAnchor;

/// 会话类型（chat.Type + userType / is_channel 分支，比 ChatKind 细一档）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatMenuKind {
    /// chatTypePrivate + userTypeRegular：普通私聊。
    Private,
    /// chatTypePrivate + userTypeBot。
    Bot,
    /// chatTypePrivate 且对方就是自己：收藏夹（Saved Messages）。
    Saved,
    /// chatTypeSecret：私密聊天。
    Secret,
    /// chatTypeBasicGroup：普通群。
    BasicGroup,
    /// chatTypeSupergroup 且不是频道：超级群 / 论坛群。
    Supergroup,
    /// chatTypeSupergroup + is_channel：频道 / 广播频道。
    Channel,
}

impl ChatMenuKind {
    /// 从会话列表的一行推菜单用的细分类型。
    ///
    /// TDLib 里频道和超级群都是 chatTypeSupergroup，普通群是 chatTypeBasicGroup：
    /// ChatItem 用 supergroup_id / basic_group_id 区分，频道再看 supergroup.is_channel。
    pub fn from_chat(item: &ChatItem, is_channel: bool) -> Self {
        match item.kind {
            ChatKind::Private => Self::Private,
            ChatKind::Bot => Self::Bot,
            ChatKind::Saved => Self::Saved,
            ChatKind::Secret => Self::Secret,
            ChatKind::Group => {
                if item.basic_group_id.is_some() {
                    Self::BasicGroup
                } else {
                    Self::Supergroup
                }
            }
            ChatKind::Channel => {
                if is_channel {
                    Self::Channel
                } else {
                    Self::Supergroup
                }
            }
        }
    }

    /// 群组 / 频道。
    pub fn is_group_or_channel(self) -> bool {
        matches!(self, Self::BasicGroup | Self::Supergroup | Self::Channel)
    }

    /// 私聊类（普通私聊 / bot / 秘密聊天）：账号级操作只在私聊上有意义。
    pub fn is_private_peer(self) -> bool {
        matches!(self, Self::Private | Self::Bot | Self::Secret)
    }
}

/// 条目判定所需的会话状态快照。
///
/// 字段全部来自 ChatItem / MembershipStore / UserInfo（见 app/ui_messages.rs 的
/// chat_menu_state）：这里不查表、不发请求，纯数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatMenuState {
    pub kind: ChatMenuKind,
    /// 当前会话 id（动作分发时回传给 App）。
    pub chat_id: i64,
    /// 已置顶（主列表 chatPosition.is_pinned）。
    pub pinned: bool,
    /// 已静音（chat.notification_settings.mute_for > 0）。
    pub muted: bool,
    /// 有未读或被手动标为未读（决定要不要给「标为已读」）。
    pub has_unread: bool,
    /// 自己是群主 / 频道主（ChatMemberStatus.Creator）。
    pub is_creator: bool,
    /// 私聊对方已在通讯录（user.is_contact）。
    pub is_contact: bool,
    /// 私聊对方账号已注销（userTypeDeleted）。
    pub deleted: bool,
    /// 私聊对方是官方支持账号（user.is_support）：不显示「添加到联系人」。
    pub is_support: bool,
    /// 聊天可翻译，且本会话的「全部翻译」栏被用户收起（ShowTranslate 的对应场景）。
    pub translate_bar_hidden: bool,
    /// 开发者选项「右键菜单显示复制 JSON」（设置 → 开发者选项）。
    pub dev_copy_json: bool,
}

impl ChatMenuState {
    /// 只带类型和 id 的最小状态（单测 / 兜底用）。
    pub fn new(kind: ChatMenuKind, chat_id: i64) -> Self {
        Self {
            kind,
            chat_id,
            pinned: false,
            muted: false,
            has_unread: false,
            is_creator: false,
            is_contact: false,
            deleted: false,
            is_support: false,
            translate_bar_hidden: false,
            dev_copy_json: false,
        }
    }
}

/// 菜单条目（纯数据 id，便于单测条目集合与顺序）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderMenuEntry {
    /// 搜索消息。
    Search,
    /// 恢复「全部翻译」栏。
    ShowTranslateBar,
    /// 置顶 / 取消置顶。
    TogglePin,
    /// 标为已读。
    MarkRead,
    /// 静音 / 取消静音（取「永久静音 / 取消静音」两档）。
    MuteForever,
    Unmute,
    /// 添加到联系人。
    AddToContacts,
    /// 清空历史。
    ClearHistory,
    /// 退出群组 / 频道。
    LeaveChat,
    /// 删除会话。
    DeleteChat,
    /// 开发者：复制会话 JSON。
    CopyJson,
}

/// 一条菜单项（含已本地化的文案 / 图标 / 危险态 / 是否在它前面加分隔条）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderMenuRow {
    pub entry: HeaderMenuEntry,
    pub label: String,
    pub icon: Icon,
    pub danger: bool,
    pub divider_before: bool,
}

impl HeaderMenuRow {
    fn new(entry: HeaderMenuEntry, label: String, icon: Icon) -> Self {
        Self {
            entry,
            label,
            icon,
            danger: false,
            divider_before: false,
        }
    }

    fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    fn divider(mut self) -> Self {
        if !self.divider_before {
            self.divider_before = true;
        }
        self
    }
}

/// 按条目集合与显示条件产出菜单行。
///
/// 顺序：
/// 1. 搜索（无条件）；
/// 2. 恢复翻译栏；
/// 3. 置顶 / 取消置顶（会话列表右键菜单同款，聊天页放在非破坏性组）；
/// 4. 标为已读（同上，仅真有未读时）；
/// 5. 静音 / 取消静音（私聊 / 普通群 / 超级群；频道与收藏夹不给，
/// 6. 添加到联系人（私聊、非已注销、非 bot、非支持账号、还不是联系人）；
/// 7. 清空历史（私聊 / 普通群 / 超级群，频道不给）；
/// 8. 退出 / 删除（danger）；
/// 9. 开发者复制 JSON（copyJsonActions，跟随开发者选项）。
///
/// 未收录的条目（本客户端没有对应能力，宁缺勿假）：
/// SavedViewAsChats（收藏夹「按会话查看」）、Boost（需要 Premium / 助推 API）、
/// Call / VideoCall（顶栏已有通话入口，且本客户端通话未接入）、
/// SetWallpapers（本地壁纸不按会话存）、CreateTopic / ViewAsTopics（论坛话题入口在话题栏）、
/// DeleteTopic（话题删除在话题栏）、ShowPinnedMessage（置顶卡常驻消息区）、
/// ReportChat（举报需要原因选择弹窗，等 p0 举报弹窗接进会话级入口后再加）。
pub fn header_menu_entries(state: &ChatMenuState) -> Vec<HeaderMenuRow> {
    let mut rows: Vec<HeaderMenuRow> = Vec::new();
    let kind = state.kind;

    // 1. 搜索
    rows.push(HeaderMenuRow::new(
        HeaderMenuEntry::Search,
        crate::i18n::tr("Search", "搜索"),
        Icon::Search,
    ));

    // 2. 恢复「全部翻译」栏
    if state.translate_bar_hidden {
        rows.push(HeaderMenuRow::new(
            HeaderMenuEntry::ShowTranslateBar,
            crate::i18n::tr("TranslateMessage", "翻译"),
            Icon::Languages,
        ));
    }

    // 3. 置顶 / 取消置顶：私聊 / 群 / 频道都给，收藏夹没有「会话置顶」。
    if kind != ChatMenuKind::Saved {
        rows.push(HeaderMenuRow::new(
            HeaderMenuEntry::TogglePin,
            if state.pinned {
                crate::i18n::tr("UnpinFromTop", "取消置顶")
            } else {
                crate::i18n::tr("PinToTop", "置顶")
            },
            if state.pinned {
                Icon::PinOff
            } else {
                Icon::Pin
            },
        ));
    }

    // 4. 标为已读
    if state.has_unread {
        rows.push(HeaderMenuRow::new(
            HeaderMenuEntry::MarkRead,
            crate::i18n::tr("MarkAsRead", "标为已读"),
            Icon::MailOpen,
        ));
    }

    // 5. 静音 / 取消静音（私聊、普通群、超级群；频道 / 收藏夹不给）。
    match kind {
        ChatMenuKind::Private
        | ChatMenuKind::Bot
        | ChatMenuKind::Secret
        | ChatMenuKind::BasicGroup
        | ChatMenuKind::Supergroup => {
            if state.muted {
                rows.push(HeaderMenuRow::new(
                    HeaderMenuEntry::Unmute,
                    crate::i18n::tr("UnmuteNotifications", "取消静音"),
                    Icon::BellRing,
                ));
            } else {
                rows.push(HeaderMenuRow::new(
                    HeaderMenuEntry::MuteForever,
                    crate::i18n::tr("MuteNotifications", "静音"),
                    Icon::BellOff,
                ));
            }
        }
        ChatMenuKind::Channel | ChatMenuKind::Saved => {}
    }

    // 6. 添加到联系人（2974-2980）
    if kind == ChatMenuKind::Private && !state.deleted && !state.is_support && !state.is_contact {
        rows.push(HeaderMenuRow::new(
            HeaderMenuEntry::AddToContacts,
            crate::i18n::tr("AddToContacts", "添加到联系人"),
            Icon::UserRound,
        ));
    }

    // 7. 清空历史（私聊 / 普通群 / 非频道超级群）
    let clear_history = match kind {
        ChatMenuKind::Private | ChatMenuKind::Bot | ChatMenuKind::Secret => true,
        ChatMenuKind::BasicGroup | ChatMenuKind::Supergroup => true,
        ChatMenuKind::Channel | ChatMenuKind::Saved => false,
    };
    if clear_history {
        rows.push(
            HeaderMenuRow::new(
                HeaderMenuEntry::ClearHistory,
                crate::i18n::tr("ClearHistory", "清空历史记录"),
                Icon::Trash2,
            )
            .danger()
            .divider(),
        );
    }

    // 8. 退出 / 删除（2987-2999）
    match kind {
        ChatMenuKind::Private | ChatMenuKind::Bot | ChatMenuKind::Secret => rows.push(
            HeaderMenuRow::new(
                HeaderMenuEntry::DeleteChat,
                crate::i18n::tr("DeleteChatUser", "删除聊天"),
                Icon::Trash2,
            )
            .danger(),
        ),
        ChatMenuKind::BasicGroup => rows.push(
            HeaderMenuRow::new(
                HeaderMenuEntry::LeaveChat,
                crate::i18n::tr("DeleteAndExit", "删除并退出群组"),
                Icon::LogOut,
            )
            .danger(),
        ),
        ChatMenuKind::Supergroup => rows.push(
            HeaderMenuRow::new(
                HeaderMenuEntry::LeaveChat,
                crate::i18n::tr("LeaveMegaMenu", "退出群组"),
                Icon::LogOut,
            )
            .danger(),
        ),
        ChatMenuKind::Channel => rows.push(
            HeaderMenuRow::new(
                HeaderMenuEntry::LeaveChat,
                crate::i18n::tr("LeaveChannelMenu", "退出频道"),
                Icon::LogOut,
            )
            .danger(),
        ),
        // 收藏夹是「与自己」的会话：既退不出也删不掉。
        ChatMenuKind::Saved => {}
    }

    // 9. 开发者：复制会话 JSON
    if state.dev_copy_json {
        rows.push(
            HeaderMenuRow::new(
                HeaderMenuEntry::CopyJson,
                crate::i18n::tr_own("复制会话 JSON"),
                Icon::Copy,
            )
            .divider(),
        );
    }

    rows
}
/// 菜单产生的动作：UI 只产出纯数据，TDLib 请求由 App 分发（app/ui_messages.rs）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HeaderMenuAction {
    /// 没有动作（egui 临时数据要求 Default，正常永远不会被当作动作分发）。
    #[default]
    None,
    /// 打开消息搜索（与顶栏搜索按钮同一条链路）。
    Search,
    /// 恢复「全部翻译」栏。
    ShowTranslateBar,
    /// 置顶 / 取消置顶。
    TogglePin,
    /// 标为已读。
    MarkRead,
    /// 永久静音 / 取消静音。
    Mute,
    Unmute,
    /// 添加到联系人。
    AddToContacts,
    /// 清空历史（需二次确认）。
    ClearHistory,
    /// 退出群组 / 频道（需二次确认）。
    LeaveChat,
    /// 删除会话（需二次确认）。
    DeleteChat,
    /// 开发者：复制会话 JSON。
    CopyJson,
}

impl HeaderMenuEntry {
    /// 条目 → 动作。
    pub fn action(self) -> HeaderMenuAction {
        match self {
            HeaderMenuEntry::Search => HeaderMenuAction::Search,
            HeaderMenuEntry::ShowTranslateBar => HeaderMenuAction::ShowTranslateBar,
            HeaderMenuEntry::TogglePin => HeaderMenuAction::TogglePin,
            HeaderMenuEntry::MarkRead => HeaderMenuAction::MarkRead,
            HeaderMenuEntry::MuteForever => HeaderMenuAction::Mute,
            HeaderMenuEntry::Unmute => HeaderMenuAction::Unmute,
            HeaderMenuEntry::AddToContacts => HeaderMenuAction::AddToContacts,
            HeaderMenuEntry::ClearHistory => HeaderMenuAction::ClearHistory,
            HeaderMenuEntry::LeaveChat => HeaderMenuAction::LeaveChat,
            HeaderMenuEntry::DeleteChat => HeaderMenuAction::DeleteChat,
            HeaderMenuEntry::CopyJson => HeaderMenuAction::CopyJson,
        }
    }
}

fn build_menu(rows: &[HeaderMenuRow], slot: &Rc<RefCell<Option<HeaderMenuAction>>>) -> Menu {
    let mut menu = Menu::new().width(220.0);
    for row in rows {
        let action = row.entry.action();
        let slot = Rc::clone(slot);
        let mut item = MenuItem::new(row.label.clone(), move || {
            *slot.borrow_mut() = Some(action);
        })
        .icon(row.icon);
        if row.danger {
            item = item.danger();
        }
        if row.divider_before {
            menu = menu.separator();
        }
        menu = menu.item(item);
    }
    menu
}

/// 当前会话的菜单状态在 ctx 里的存放 id。
///
/// 为什么走 ctx 临时数据而不是给 ThreadData 加字段：线程页的 ThreadData 由
/// src/app/thread.rs 构造（不在本任务写作用域），而两个页面必须拿到同一份状态；
/// ctx 临时数据是本仓库既有的跨模块同帧数据通道（头像圆角、译文缓存同款）。
fn state_id() -> egui::Id {
    egui::Id::unique("tdeeeg-chat-header-menu-state")
}

/// App 每帧绘制前登记当前会话的菜单状态（会话切换时自动收起上一份菜单）。
pub fn set_state(ctx: &egui::Context, next: ChatMenuState) {
    // 菜单属于上一个会话时先收起（换会话会整条 flyout 重建）。
    if is_open() && !ChatHeaderMenu.is_open_for(next.chat_id) {
        close(ctx);
    }
    ctx.data_mut(|data| data.insert_temp(state_id(), next));
}

/// 读取本帧登记的菜单状态（页面绘制「更多」按钮与菜单时用）。
pub fn state(ctx: &egui::Context) -> Option<ChatMenuState> {
    ctx.data(|data| data.get_temp::<ChatMenuState>(state_id()))
}

/// 取走本帧产生的菜单动作（App 分发后调用业务方法）。
pub fn take_pending() -> Vec<HeaderMenuAction> {
    PENDING.with(|pending| std::mem::take(&mut *pending.borrow_mut()))
}

/// 菜单宿主：`ContextMenu` 含 `FnOnce` 闭包，不满足 egui 临时数据要求的
/// `Clone + Send + Sync`，因此和 chat_list / profile 右键菜单一样用 thread_local 持有。
struct HeaderMenuHost {
    menu: ContextMenu,
    /// 菜单为哪个会话打开（切会话要收起）。
    chat_id: i64,
    slot: Rc<RefCell<Option<HeaderMenuAction>>>,
}

thread_local! {
    static HOST: RefCell<Option<HeaderMenuHost>> = const { RefCell::new(None) };
    static PENDING: RefCell<Vec<HeaderMenuAction>> = const { RefCell::new(Vec::new()) };
}

/// 菜单与「更多」按钮之间的间距。
const ANCHOR_GAP: f32 = 6.0;

/// 会话顶栏「更多」菜单的句柄。
///
/// 句柄本身是零大小：面板与跨帧状态在 thread_local 里，页面每帧
/// `let menu = ChatHeaderMenu;` 取用即可（不必新增 App 字段）。
#[derive(Debug, Default, Clone, Copy)]
pub struct ChatHeaderMenu;

impl ChatHeaderMenu {
    /// 菜单是否打开。
    pub fn is_open(self) -> bool {
        HOST.with(|host| host.borrow().is_some())
    }

    /// 菜单是不是为这个会话打开的（切会话时用来收起旧菜单）。
    pub fn is_open_for(self, chat_id: i64) -> bool {
        HOST.with(|host| {
            host.borrow()
                .as_ref()
                .is_some_and(|host| host.chat_id == chat_id)
        })
    }

    /// 打开菜单。`anchor` 是「更多」按钮的位置：面板贴在按钮下方、右缘对齐玻璃胶囊
    ///
    /// 当前会话一条条目都没有时不开菜单，也不会留下空面板。
    pub fn open(self, ctx: &egui::Context, state: &ChatMenuState, anchor: MoreAnchor) {
        let rows = header_menu_entries(state);
        if rows.is_empty() {
            self.close();
            return;
        }
        let slot: Rc<RefCell<Option<HeaderMenuAction>>> = Rc::new(RefCell::new(None));
        let menu = build_menu(&rows, &slot);
        let mut context_menu = ContextMenu::with_id(egui::Id::unique("tdeeeg-chat-header-menu"));
        let point = egui::pos2(anchor.pill.right(), anchor.button.bottom() + ANCHOR_GAP);
        context_menu.open(ctx, menu, MenuAnchor::point(point));
        HOST.with(|host| {
            *host.borrow_mut() = Some(HeaderMenuHost {
                menu: context_menu,
                chat_id: state.chat_id,
                slot,
            });
        });
    }

    /// 「更多」按钮点击：已打开则收起并返回 false，否则打开并返回 true。
    pub fn toggle(self, ctx: &egui::Context, state: &ChatMenuState, anchor: MoreAnchor) -> bool {
        if self.is_open() {
            self.close();
            return false;
        }
        self.open(ctx, state, anchor);
        true
    }

    /// 收起菜单（离开会话 / 切会话时调用）。
    pub fn close(self) {
        HOST.with(|host| *host.borrow_mut() = None);
    }

    /// 每帧调用一次：渲染已打开的面板，并把被点的条目排进待分发动作。
    pub fn show(self, ctx: &egui::Context) {
        let action = HOST.with(|host| {
            let mut slot = host.borrow_mut();
            let host = slot.as_mut()?;
            let _ = host.menu.show(ctx);
            if let Some(run) = host.menu.take_action() {
                run();
            }
            let action = host.slot.borrow_mut().take();
            let still_open = host.menu.is_open();
            if !still_open {
                *slot = None;
            }
            action
        });
        if let Some(action) = action {
            PENDING.with(|pending| pending.borrow_mut().push(action));
        }
    }
}

/// 收起菜单（自由函数：App 切会话时直接调用）。
pub fn close(ctx: &egui::Context) {
    let _ = ctx;
    ChatHeaderMenu.close();
}

/// 菜单是否打开（自由函数版）。
pub fn is_open() -> bool {
    ChatHeaderMenu.is_open()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(kind: ChatMenuKind) -> Vec<HeaderMenuEntry> {
        header_menu_entries(&ChatMenuState::new(kind, 7))
            .into_iter()
            .map(|row| row.entry)
            .collect()
    }

    #[test]
    fn private_chat_has_search_pin_mute_contact_clear_delete() {
        let got = entries(ChatMenuKind::Private);
        assert_eq!(
            got,
            vec![
                HeaderMenuEntry::Search,
                HeaderMenuEntry::TogglePin,
                HeaderMenuEntry::MuteForever,
                HeaderMenuEntry::AddToContacts,
                HeaderMenuEntry::ClearHistory,
                HeaderMenuEntry::DeleteChat,
            ]
        );
    }

    #[test]
    fn saved_messages_has_no_destructive_entry() {
        let got = entries(ChatMenuKind::Saved);
        assert!(!got.contains(&HeaderMenuEntry::TogglePin));
        assert!(!got.contains(&HeaderMenuEntry::MuteForever));
        assert!(!got.contains(&HeaderMenuEntry::ClearHistory));
        assert!(!got.contains(&HeaderMenuEntry::DeleteChat));
        assert!(!got.contains(&HeaderMenuEntry::LeaveChat));
        // 收藏夹仍然可以搜索。
        assert_eq!(got, vec![HeaderMenuEntry::Search]);
    }

    #[test]
    fn channel_leaves_instead_of_delete_and_cannot_clear_history() {
        let got = entries(ChatMenuKind::Channel);
        assert!(got.contains(&HeaderMenuEntry::LeaveChat));
        assert!(!got.contains(&HeaderMenuEntry::DeleteChat));
        assert!(!got.contains(&HeaderMenuEntry::ClearHistory));
        // 频道没有静音菜单项。
        assert!(!got.contains(&HeaderMenuEntry::MuteForever));
    }

    #[test]
    fn supergroup_has_leave_and_clear_history() {
        let got = entries(ChatMenuKind::Supergroup);
        assert!(got.contains(&HeaderMenuEntry::LeaveChat));
        assert!(got.contains(&HeaderMenuEntry::ClearHistory));
        assert!(got.contains(&HeaderMenuEntry::MuteForever));
        assert!(!got.contains(&HeaderMenuEntry::AddToContacts));
    }

    #[test]
    fn basic_group_leaves_with_delete_and_exit_label_entry() {
        let got = entries(ChatMenuKind::BasicGroup);
        assert_eq!(got.last(), Some(&HeaderMenuEntry::LeaveChat));
        assert!(!got.contains(&HeaderMenuEntry::DeleteChat));
    }

    #[test]
    fn muted_and_pinned_and_unread_flip_their_entries() {
        let mut state = ChatMenuState::new(ChatMenuKind::Private, 7);
        state.muted = true;
        state.pinned = true;
        state.has_unread = true;
        let rows = header_menu_entries(&state);
        let got: Vec<HeaderMenuEntry> = rows.iter().map(|row| row.entry).collect();
        assert!(got.contains(&HeaderMenuEntry::Unmute));
        assert!(!got.contains(&HeaderMenuEntry::MuteForever));
        assert!(got.contains(&HeaderMenuEntry::MarkRead));
        // 已置顶时图标是 PinOff，文案走 UnpinChat。
        assert_eq!(rows[1].entry, HeaderMenuEntry::TogglePin);
        assert_eq!(rows[1].icon, Icon::PinOff);
    }

    #[test]
    fn contact_support_and_deleted_hide_add_to_contacts() {
        for mutate in [
            |state: &mut ChatMenuState| state.is_contact = true,
            |state: &mut ChatMenuState| state.is_support = true,
            |state: &mut ChatMenuState| state.deleted = true,
        ] {
            let mut state = ChatMenuState::new(ChatMenuKind::Private, 7);
            mutate(&mut state);
            let got: Vec<HeaderMenuEntry> = header_menu_entries(&state)
                .into_iter()
                .map(|row| row.entry)
                .collect();
            assert!(!got.contains(&HeaderMenuEntry::AddToContacts));
        }
        // bot / 秘密聊天 / 群组都不给「添加到联系人」。
        for kind in [
            ChatMenuKind::Bot,
            ChatMenuKind::Secret,
            ChatMenuKind::BasicGroup,
            ChatMenuKind::Supergroup,
            ChatMenuKind::Channel,
        ] {
            let got = entries(kind);
            assert!(!got.contains(&HeaderMenuEntry::AddToContacts));
        }
    }

    #[test]
    fn translate_entry_only_when_bar_hidden() {
        let mut state = ChatMenuState::new(ChatMenuKind::Channel, 7);
        assert!(!header_menu_entries(&state)
            .iter()
            .any(|row| row.entry == HeaderMenuEntry::ShowTranslateBar));
        state.translate_bar_hidden = true;
        assert!(header_menu_entries(&state)
            .iter()
            .any(|row| row.entry == HeaderMenuEntry::ShowTranslateBar));
    }

    #[test]
    fn dev_copy_json_appends_last() {
        let mut state = ChatMenuState::new(ChatMenuKind::Private, 7);
        state.dev_copy_json = true;
        let rows = header_menu_entries(&state);
        assert_eq!(
            rows.last().map(|row| row.entry),
            Some(HeaderMenuEntry::CopyJson)
        );
        // 开发者项前面一定有分隔条。
        assert!(rows.last().is_some_and(|row| row.divider_before));
    }

    #[test]
    fn dangerous_entries_are_marked() {
        let rows = header_menu_entries(&ChatMenuState::new(ChatMenuKind::Private, 7));
        for entry in [HeaderMenuEntry::ClearHistory, HeaderMenuEntry::DeleteChat] {
            let row = rows.iter().find(|row| row.entry == entry).expect("entry");
            assert!(row.danger, "{entry:?} 应该是危险操作");
        }
        // 非破坏性条目不能染红。
        let row = rows
            .iter()
            .find(|row| row.entry == HeaderMenuEntry::TogglePin)
            .expect("entry");
        assert!(!row.danger);
    }

    #[test]
    fn action_mapping_is_total() {
        let all = [
            HeaderMenuEntry::Search,
            HeaderMenuEntry::ShowTranslateBar,
            HeaderMenuEntry::TogglePin,
            HeaderMenuEntry::MarkRead,
            HeaderMenuEntry::MuteForever,
            HeaderMenuEntry::Unmute,
            HeaderMenuEntry::AddToContacts,
            HeaderMenuEntry::ClearHistory,
            HeaderMenuEntry::LeaveChat,
            HeaderMenuEntry::DeleteChat,
            HeaderMenuEntry::CopyJson,
        ];
        for entry in all {
            // 每个条目都必须能落到一个动作上（防止新增条目忘了接线）。
            let _ = entry.action();
        }
    }

    #[test]
    fn split_kind_from_chat_item() {
        let mut item = ChatItem {
            kind: ChatKind::Group,
            basic_group_id: Some(5),
            ..ChatItem::default()
        };
        assert_eq!(
            ChatMenuKind::from_chat(&item, false),
            ChatMenuKind::BasicGroup
        );
        item.basic_group_id = None;
        assert_eq!(
            ChatMenuKind::from_chat(&item, false),
            ChatMenuKind::Supergroup
        );
        item.kind = ChatKind::Channel;
        assert_eq!(ChatMenuKind::from_chat(&item, true), ChatMenuKind::Channel);
    }

    #[test]
    fn pin_label_and_icon_follow_pinned_state() {
        let mut state = ChatMenuState::new(ChatMenuKind::Supergroup, 9);
        let rows = header_menu_entries(&state);
        let row = rows
            .iter()
            .find(|row| row.entry == HeaderMenuEntry::TogglePin)
            .expect("pin entry");
        assert_eq!(row.label, crate::i18n::tr("PinToTop", "置顶"));
        assert_eq!(row.icon, Icon::Pin);
        state.pinned = true;
        let rows = header_menu_entries(&state);
        let row = rows
            .iter()
            .find(|row| row.entry == HeaderMenuEntry::TogglePin)
            .expect("pin entry");
        assert_eq!(row.label, crate::i18n::tr("UnpinFromTop", "取消置顶"));
        assert_eq!(row.icon, Icon::PinOff);
    }

    #[test]
    fn channel_menu_has_no_mute_and_no_clear_history() {
        let got: Vec<HeaderMenuEntry> =
            header_menu_entries(&ChatMenuState::new(ChatMenuKind::Channel, 11))
                .into_iter()
                .map(|row| row.entry)
                .collect();
        // 静音条件含 !supergroup.IsChannel，清历史同样排除频道。
        assert!(!got.contains(&HeaderMenuEntry::MuteForever));
        assert!(!got.contains(&HeaderMenuEntry::Unmute));
        assert!(!got.contains(&HeaderMenuEntry::ClearHistory));
        // 频道仍可搜索 / 置顶 / 退出。
        assert!(got.contains(&HeaderMenuEntry::Search));
        assert!(got.contains(&HeaderMenuEntry::TogglePin));
        assert!(got.contains(&HeaderMenuEntry::LeaveChat));
    }

    #[test]
    fn secret_chat_mutes_and_deletes_but_cannot_add_contact() {
        let mut state = ChatMenuState::new(ChatMenuKind::Secret, 12);
        state.muted = true;
        let got: Vec<HeaderMenuEntry> = header_menu_entries(&state)
            .into_iter()
            .map(|row| row.entry)
            .collect();
        assert!(got.contains(&HeaderMenuEntry::Unmute));
        assert!(got.contains(&HeaderMenuEntry::DeleteChat));
        assert!(!got.contains(&HeaderMenuEntry::AddToContacts));
        assert!(!got.contains(&HeaderMenuEntry::LeaveChat));
    }

    #[test]
    fn every_entry_has_a_visible_label() {
        // 菜单里不许出现空文案 / 未本地化的占位（宁缺勿假：条目必须真的能读能点）。
        for kind in [
            ChatMenuKind::Private,
            ChatMenuKind::Bot,
            ChatMenuKind::Saved,
            ChatMenuKind::Secret,
            ChatMenuKind::BasicGroup,
            ChatMenuKind::Supergroup,
            ChatMenuKind::Channel,
        ] {
            let mut state = ChatMenuState::new(kind, 3);
            state.has_unread = true;
            state.translate_bar_hidden = true;
            state.dev_copy_json = true;
            for row in header_menu_entries(&state) {
                assert!(!row.label.trim().is_empty(), "{kind:?} 有条目没有文案");
            }
        }
    }

    #[test]
    fn saved_messages_never_shows_destructive_entries() {
        let mut state = ChatMenuState::new(ChatMenuKind::Saved, 1);
        state.has_unread = true;
        state.pinned = true;
        state.dev_copy_json = true;
        let rows = header_menu_entries(&state);
        for row in &rows {
            assert!(!row.danger, "收藏夹不该出现危险操作：{:?}", row.entry);
        }
        let got: Vec<HeaderMenuEntry> = rows.iter().map(|row| row.entry).collect();
        assert_eq!(
            got,
            vec![
                HeaderMenuEntry::Search,
                HeaderMenuEntry::MarkRead,
                HeaderMenuEntry::CopyJson,
            ]
        );
    }

    #[test]
    fn basic_group_uses_delete_and_exit_label() {
        let rows = header_menu_entries(&ChatMenuState::new(ChatMenuKind::BasicGroup, 2));
        let row = rows
            .iter()
            .find(|row| row.entry == HeaderMenuEntry::LeaveChat)
            .expect("leave entry");
        assert_eq!(
            row.label,
            crate::i18n::tr("DeleteAndExit", "删除并退出群组")
        );
        assert!(row.danger);
    }
}
