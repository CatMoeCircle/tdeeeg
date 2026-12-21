//! 群 / 频道编辑页的权限判定：数据层单一出处（V1）。
//!
//! UI 只渲染 [`member_menu_actions`] 返回的条目；`src/app/group_edit.rs` 在处理动作前
//! 再调用同一份判定做第二层防御。入口可见性与执行权因此只有一个来源，不会出现
//! 「菜单里看得见、点了被 TDLib 拒绝」或「有权限却没有入口」。
//!
//! 判定依据：
//! - 我的权限位来自 `chatMemberStatusAdministrator.rights` / `chatMemberStatusCreator`
//!   （投影到 `GroupEditData::is_creator / can_promote_members / can_restrict_members`）；
//! - 目标行来自 `chatMember.status`（投影到 `GroupMemberRow::is_admin / is_creator /
//!   can_be_edited / is_self`）；
//! - 私聊 / 机器人 / 自己的资料页没有编辑入口：由 `store::profile::can_edit_chat_info`
//!   统一拒绝（`src/app/group_edit.rs::open_group_edit` 再挡一次），本模块按
//!   fail-closed 处理——数据为空时全部返回 false。

use super::types::{GroupEditData, GroupEditPage, GroupMemberRow};

/// 列表行右键菜单可执行的动作（与「是否显示」同源，顺序即菜单顺序）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberMenuAction {
    /// 打开成员资料页。
    OpenProfile,
    /// 复制 @用户名。
    CopyUsername,
    /// 复制 t.me 链接。
    CopyUserLink,
    /// 设为管理员。
    Promote,
    /// 编辑管理员权限。
    EditRights,
    /// 限制成员。
    Restrict,
    /// 修改已有成员限制。
    EditRestriction,
    /// 撤销管理员。
    Demote,
    /// 从群组 / 频道移除。
    Remove,
    /// 黑名单：加回群组 / 频道。
    AddBack,
    /// 黑名单：从列表中移除（解除封禁，status → Left）。
    DeleteFromList,
}

/// 我是否能把别人设为管理员 / 改管理员权限。
///
/// 群主恒有；管理员看自己的 `rights.can_promote_members`；其余（普通成员、
/// 数据未加载的页面）一律拒绝。
pub fn can_promote_members(data: &GroupEditData) -> bool {
    data.is_creator || data.can_promote_members
}

/// 我是否能限制 / 移除成员（移除、封禁、从封禁列表操作）。
pub fn can_restrict_members(data: &GroupEditData) -> bool {
    data.is_creator || data.can_restrict_members
}

/// 目标能不能被提升：群主不行、自己不行。
pub fn can_promote_target(member: &GroupMemberRow) -> bool {
    !member.is_creator && !member.is_self && !member.is_admin
}

/// 目标能不能被限制：创建者、自己、管理员都不行；仅超级群支持受限成员状态。
pub fn can_restrict_target(data: &GroupEditData, member: &GroupMemberRow) -> bool {
    data.kind.is_true_supergroup()
        && !member.is_creator
        && !member.is_self
        && !member.is_admin
        && !member.deleted
}

/// 目标能不能被移除：群主 / 自己不行；不可编辑的管理员不行。
pub fn can_remove_target(member: &GroupMemberRow) -> bool {
    if member.is_creator || member.is_self {
        return false;
    }
    if member.is_admin {
        return member.can_be_edited;
    }
    true
}

/// 目标管理员权限能不能编辑（只看 `can_be_edited`）。
pub fn can_edit_admin(member: &GroupMemberRow) -> bool {
    member.is_admin && member.can_be_edited
}

/// 能不能撤销该管理员：群主 / 自己 / 不可编辑的管理员都不行。
pub fn can_demote_target(member: &GroupMemberRow) -> bool {
    member.is_admin && !member.is_creator && !member.is_self && member.can_be_edited
}

/// 列表行的右键菜单条目（唯一判定函数：UI 不另写条件）。
///
/// - 成员页：设管理员 / 移除；
/// - 管理员页：管理员权限 / 撤销管理员；
/// - 封禁页：加回 / 从列表移除；
/// - 所有页：查看资料 + （有用户名时）复制用户名 / 复制链接。
pub fn member_menu_actions(
    data: &GroupEditData,
    page: GroupEditPage,
    member: &GroupMemberRow,
) -> Vec<MemberMenuAction> {
    let mut actions = Vec::new();
    // chat 类型的成员 id 是负数（messageSenderChat），没有用户资料页。
    if member.id > 0 {
        actions.push(MemberMenuAction::OpenProfile);
    }
    if !member.username.trim().is_empty() {
        actions.push(MemberMenuAction::CopyUsername);
        actions.push(MemberMenuAction::CopyUserLink);
    }
    match page {
        GroupEditPage::Members => {
            if can_promote_members(data) && can_promote_target(member) {
                actions.push(MemberMenuAction::Promote);
            }
            if can_restrict_members(data) && can_restrict_target(data, member) {
                actions.push(if member.is_restricted {
                    MemberMenuAction::EditRestriction
                } else {
                    MemberMenuAction::Restrict
                });
            }
            if can_restrict_members(data) && can_remove_target(member) {
                actions.push(MemberMenuAction::Remove);
            }
        }
        GroupEditPage::Admins => {
            if can_promote_members(data) && can_edit_admin(member) {
                actions.push(MemberMenuAction::EditRights);
            }
            if can_promote_members(data) && can_demote_target(member) {
                actions.push(MemberMenuAction::Demote);
            }
        }
        GroupEditPage::Blacklist => {
            if can_restrict_members(data) {
                actions.push(MemberMenuAction::AddBack);
                actions.push(MemberMenuAction::DeleteFromList);
            }
        }
        _ => {}
    }
    actions
}
