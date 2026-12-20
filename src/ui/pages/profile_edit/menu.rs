//! 编辑页列表行的右键 / 「…」菜单：条目文案、动作映射与菜单宿主。
//!
//! 与资料页 `profile::menu` 同一做法：`ContextMenu` 里是 FnOnce，不能放进需要 Clone
//! 的页面状态，所以菜单宿主放 thread_local；页面状态里只存数据化的
//! [`EditMenuRequest`]（位置 + 条目）。
//!
//! 菜单条目全部来自 [`super::perm::member_menu_actions`]（V1 单一判定），这里只负责
//! 文案 key、图标与动作映射。

use crate::ui::components::context_menu::{ContextMenu, Menu, MenuItem};
use crate::ui::components::icons::Icon;
use eframe::egui::{Pos2, Ui};

use super::perm::{self, MemberMenuAction};
use super::state::{
    AdminEditDraft, EditMenuEntry, GroupConfirm, GroupEditAction, GroupEditOutcome, GroupEditState,
};
use super::types::{AdminRights, GroupEditData, GroupEditPage, GroupInviteLinkRow, GroupMemberRow};

thread_local! {
    /// 编辑页右键菜单宿主（ContextMenu 含 FnOnce，不能进 Clone 状态）。
    static MENU_HOST: std::cell::RefCell<Option<MenuHost>> = const { std::cell::RefCell::new(None) };
}

struct MenuHost {
    menu: ContextMenu,
    /// 菜单项闭包把选中的动作写这里，菜单这一帧结束后由页面取走。
    action: std::rc::Rc<std::cell::RefCell<Option<GroupEditAction>>>,
}

/// 编辑页右键菜单是否展开。
pub(super) fn is_open() -> bool {
    MENU_HOST.with(|host| {
        host.borrow()
            .as_ref()
            .is_some_and(|host| host.menu.is_open())
    })
}

/// 关掉编辑页右键菜单（切换二级页 / 关闭编辑页时调用）。
pub(super) fn close() {
    MENU_HOST.with(|host| {
        let mut slot = host.borrow_mut();
        if let Some(host) = slot.as_mut() {
            host.menu.close();
        }
        *slot = None;
    });
}

/// 记录一次右键请求（同一帧内由 [`group_edit_menu`] 消费）。
pub(super) fn request(state: &mut GroupEditState, position: Pos2, items: Vec<EditMenuEntry>) {
    state.menu = if items.is_empty() {
        None
    } else {
        Some(super::state::EditMenuRequest { position, items })
    };
}

fn entry(label: String, icon: Icon, action: GroupEditAction) -> EditMenuEntry {
    EditMenuEntry {
        label,
        icon,
        action,
        danger: false,
    }
}

/// 成员 / 管理员 / 封禁行的菜单条目：顺序与文案。
pub(super) fn member_entries(
    data: &GroupEditData,
    page: GroupEditPage,
    member: &GroupMemberRow,
) -> Vec<EditMenuEntry> {
    let channel = data.kind.is_channel();
    perm::member_menu_actions(data, page, member)
        .into_iter()
        .map(|action| match action {
            MemberMenuAction::OpenProfile => entry(
                crate::i18n::tr("ViewProfile", "查看资料"),
                Icon::UserRound,
                GroupEditAction::OpenMemberProfile(member.id),
            ),
            MemberMenuAction::CopyUsername => entry(
                crate::i18n::tr("CopyUsername", "复制用户名"),
                Icon::AtSign,
                GroupEditAction::Copy(format!("@{}", member.username.trim())),
            ),
            MemberMenuAction::CopyUserLink => entry(
                crate::i18n::tr("CopyLink", "FragmentUsernameCopy"),
                Icon::Link2,
                GroupEditAction::Copy(format!("https://t.me/{}", member.username.trim())),
            ),
            MemberMenuAction::Promote => entry(
                crate::i18n::tr("SetAsAdmin", "SetAsAdmin"),
                Icon::Shield,
                GroupEditAction::OpenAdminRights(member.id),
            ),
            MemberMenuAction::EditRights => entry(
                crate::i18n::tr("EditAdminRights", "EditAdmin"),
                Icon::KeyRound,
                GroupEditAction::OpenAdminRights(member.id),
            ),
            MemberMenuAction::Demote => EditMenuEntry {
                label: crate::i18n::tr("EditAdminRemoveAdmin", "撤销管理员"),
                icon: Icon::ShieldAlert,
                action: GroupEditAction::DemoteMember(member.id),
                danger: true,
            },
            MemberMenuAction::Remove => EditMenuEntry {
                label: crate::i18n::tr("ChannelRemoveUser", "移除成员"),
                icon: Icon::Trash2,
                action: GroupEditAction::RemoveMember(member.id),
                danger: true,
            },
            MemberMenuAction::AddBack => entry(
                if channel {
                    crate::i18n::tr("AddToChannel", "加回频道")
                } else {
                    crate::i18n::tr("AddToGroup", "加回群组")
                },
                Icon::Plus,
                GroupEditAction::AddBackMember(member.id),
            ),
            MemberMenuAction::DeleteFromList => EditMenuEntry {
                // 语言包没有「从封禁列表移除」的独立 key（它走 Unban），自有 key。
                label: crate::i18n::tr_owned("ChannelDeleteFromList"),
                icon: Icon::Ban,
                action: GroupEditAction::DeleteBannedMember(member.id),
                danger: true,
            },
        })
        .collect()
}

/// 邀请链接行的菜单条目（与行内「复制 / 编辑 / 撤销」三个按钮同一套条件）。
pub(super) fn invite_entries(link: &GroupInviteLinkRow) -> Vec<EditMenuEntry> {
    let mut entries = vec![entry(
        crate::i18n::tr("CopyLink", "FragmentUsernameCopy"),
        Icon::Link2,
        GroupEditAction::Copy(link.invite_link.clone()),
    )];
    // 已过期链接不给编辑 / 撤销入口。
    if !link.is_expired {
        entries.push(entry(
            crate::i18n::tr_owned("Edit"),
            Icon::Pencil,
            GroupEditAction::EditInviteLink(link.invite_link.clone()),
        ));
        entries.push(EditMenuEntry {
            label: crate::i18n::tr("InviteLinksRevoke", "own.profile.evoke_9fcefd8d"),
            icon: Icon::Ban,
            action: GroupEditAction::RevokeInviteLink(link.invite_link.clone()),
            danger: true,
        });
    }
    entries
}

/// 每帧处理右键菜单：本帧有请求 → 打开；已打开 → 渲染并取走被点击的动作。
pub(super) fn group_edit_menu(ui: &Ui, state: &mut GroupEditState, out: &mut GroupEditOutcome) {
    let ctx = ui.ctx();
    if let Some(request) = state.menu.take() {
        let action_slot: std::rc::Rc<std::cell::RefCell<Option<GroupEditAction>>> =
            std::rc::Rc::new(std::cell::RefCell::new(None));
        let mut menu = Menu::new();
        for item in request.items {
            let slot = action_slot.clone();
            let action = item.action;
            let mut entry = MenuItem::new(item.label, move || {
                *slot.borrow_mut() = Some(action);
            });
            entry = entry.icon(item.icon);
            if item.danger {
                entry = entry.danger();
            }
            menu = menu.item(entry);
        }
        if !menu.is_empty() {
            let action_slot = action_slot.clone();
            MENU_HOST.with(move |host| {
                let mut guard = host.borrow_mut();
                let host = guard.get_or_insert_with(|| MenuHost {
                    menu: ContextMenu::new(),
                    action: std::rc::Rc::new(std::cell::RefCell::new(None)),
                });
                host.menu.open_at(ctx, menu, request.position);
                host.action = action_slot;
            });
        }
    }
    let mut picked: Option<GroupEditAction> = None;
    MENU_HOST.with(|host| {
        let mut slot = host.borrow_mut();
        let Some(open) = slot.as_mut() else {
            return;
        };
        let _ = open.menu.show(ctx);
        if let Some(run) = open.menu.take_action() {
            run();
        }
        picked = open.action.borrow_mut().take();
        if !open.menu.is_open() {
            *slot = None;
        }
    });
    if let Some(action) = picked {
        out.push(action);
    }
}

fn find_member<'a>(data: &'a GroupEditData, user_id: i64) -> Option<&'a GroupMemberRow> {
    data.members
        .iter()
        .chain(data.admins.iter())
        .chain(data.banned.iter())
        .find(|row| row.id == user_id)
}

/// 菜单里属于「页面内弹窗」的动作在本模块消费掉，不交给 App：
/// 编辑邀请链接 → 页面弹窗草稿；撤销链接 → 确认弹窗；设管理员 / 权限 → 权限弹窗。
pub(super) fn consume_page_local_actions(
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let mut keep = Vec::with_capacity(out.actions.len());
    for action in std::mem::take(&mut out.actions) {
        match action {
            GroupEditAction::EditInviteLink(link) => {
                if let Some(row) = data.invite_links.iter().find(|row| row.invite_link == link) {
                    state.invite_edit = Some(super::types::InviteLinkDraft {
                        link: row.invite_link.clone(),
                        name: row.name.clone(),
                        member_limit: row.member_limit,
                        expiration_date: row.expiration_date,
                        creates_join_request: row.creates_join_request,
                    });
                }
            }
            GroupEditAction::RevokeInviteLink(link) => {
                state.confirm = Some(GroupConfirm::RevokeInviteLink);
                state.revoke_link = Some(link);
            }
            GroupEditAction::OpenAdminRights(user_id) => {
                match find_member(data, user_id) {
                    // 已是管理员：当前 rights 只能问 TDLib（getChatMember），动作留给 App 发请求，
                    // 回包里再打开弹窗——不能用默认值覆盖别人的管理员权限。
                    Some(member) if member.is_admin => {
                        keep.push(GroupEditAction::OpenAdminRights(user_id));
                    }
                    // 新管理员：直接用默认权限位打开弹窗。
                    Some(member) => {
                        state.admin_edit = Some(AdminEditDraft {
                            user_id,
                            name: member.name.clone(),
                            // 草稿跨帧持有，保存成员行当前照片快照（H11：跨帧拥有数据）。
                            photo: member.photo.clone(),
                            custom_title: String::new(),
                            rights: AdminRights::default(),
                            existing: false,
                        });
                    }
                    None => {}
                }
            }
            other => keep.push(other),
        }
    }
    out.actions = keep;
}
