//! 群组 / 频道编辑页与二级页。
//!
//! 主编辑页与二级页覆盖类型、关联、权限、成员、管理员、受限成员、黑名单、
//! 近期操作、外观、私信、话题、邀请链接、助推、统计与回应设置。
//! 本模块把它们的「内容与交互」做成一个自包含的 egui 页面树。
//!
//! - 数据进来：调用方把 TDLib 已解析好的 GroupEditData 传进来（本模块不取数、不发请求）；
//! - 动作出去：用户操作只产出 GroupEditAction，由 App 接线成 TDLib 请求 / 路由跳转；
//! - 页面内草稿（标题 / 简介 / 权限 / 话题开关…）放在 GroupEditState，切换聊天时按
//! chat_id 自动重置（sync），保持一致。
//!
//! 页面使用 1040pt 居中内容列，按窗口宽度切换双栏、单栏与紧凑布局；页头、
//! 卡片、行控件、弹窗和触控动作面板共用 `prims`、`motion` 与 `menu`。
//
//! # 目录模块结构（文件级拆分，模块路径保持不变）
//!
//! - `types`        —— GroupKind / GroupEditPage / GroupEditData 等数据声明；
//! - `state`        —— GroupConfirm / GroupEditAction / GroupEditOutcome / GroupEditState；
//! - `page`         —— group_edit_page / root_page / sub_page / 页头正文骨架 / shows_* 判定；
//! - `overview`     —— 主编辑页 hero / 设置分区 / 管理分区 / 退出删除卡片；
//! - `prims`        —— 分区标题、卡片容器、各类行与输入框、骨架与提示等绘制原语；
//! - `type_link`    —— 类型页 / 关联讨论群页；
//! - `members` / `admin_rights` / `picker` —— 成员列表、权限详情与成员选择；
//! - `permissions`  —— 默认权限页与受限成员入口；
//! - `event_log`    —— 近期操作页；
//! - `appearance`   —— 外观页 / 颜色网格 / 直接消息页 / 话题页；
//! - `invite_boost` —— 邀请链接页 / 群组助力页；
//! - `stats`        —— 统计页 / 反应页 / 折线图；
//! - `dialogs` / `menu` —— 信息弹窗、桌面右键菜单与触控动作面板；
//!
//! 对外路径为 `crate::ui::pages::profile_edit`；绘制辅助函数的 `pub(super)` 可见性限于本模块树内。

mod admin_rights;
mod appearance;
mod dialogs;
mod event_log;
mod invite_boost;
mod members;
mod menu;
mod motion;
mod overview;
mod page;
mod perm;
mod permissions;
mod picker;
mod prims;
mod state;
mod stats;
mod type_link;
mod types;

/// Android 系统返回键：群/频道编辑页右键菜单是否展开。
pub(crate) fn group_edit_menu_open() -> bool {
    menu::is_open()
}

/// 收起群/频道编辑页右键菜单。
pub(crate) fn close_group_edit_menu() {
    menu::close();
}

/// 当前编辑页是否有尚未保存的草稿。
pub(crate) fn has_unsaved_changes(
    data: &types::GroupEditData,
    state: &state::GroupEditState,
) -> bool {
    page::page_dirty(data, state, state.page)
}

pub use page::{
    auto_translate_locked, group_edit_page, leave_or_delete_label, shows_appearance,
    shows_auto_translate, shows_blacklist, shows_boost, shows_direct_messages,
    shows_discussion_row, shows_event_log, shows_history_row, shows_invite_links,
    shows_leave_or_delete, shows_linked_channel_row, shows_permissions, shows_settings_section,
    shows_stats, shows_topics, shows_type_row, type_summary,
};
pub use perm::{
    can_demote_target, can_edit_admin, can_promote_members, can_promote_target, can_remove_target,
    can_restrict_members, can_restrict_target, member_menu_actions, MemberMenuAction,
};
pub(crate) use prims::switch_text_row;
pub use state::{
    AdminEditDraft, EditMenuEntry, EditMenuRequest, GroupConfirm, GroupEditAction,
    GroupEditOutcome, GroupEditState,
};
pub use types::{
    AdminRights, EventLogFilters, GroupBoostRow, GroupChatChoice, GroupEditData, GroupEditPage,
    GroupEventRow, GroupInviteLinkRow, GroupKind, GroupMemberRow, GroupPermissions, GroupStatChart,
    GroupStatPerson, GroupStatSeries, GroupStatTrend, GroupStatsSummary, GroupUsername,
    InviteLinkDraft, ReactionsMode, RestrictedMemberDraft, StatAxis, StatPoint, StatSeriesKind,
    TopicsLayout, ABOUT_DEFAULT_MAX, REACTION_EMOJI_POOL, SLOW_MODE_OPTIONS, TITLE_MAX,
};
