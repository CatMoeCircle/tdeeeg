//! 群组 / 频道编辑页与二级页。
//!
//! 群组 / 频道设置拆成 13 个路由页：主编辑页以及
//! Type / LinkedChat / Permissions / Topics / DirectMessages / Reactions / InviteLinks /
//! Members / Admins / Blacklist / EventLog / Appearance / Boost / Stats。
//! 本模块把它们的「内容与交互」做成一个自包含的 egui 页面树。
//!
//! - 数据进来：调用方把 TDLib 已解析好的 GroupEditData 传进来（本模块不取数、不发请求）；
//! - 动作出去：用户操作只产出 GroupEditAction，由 App 接线成 TDLib 请求 / 路由跳转；
//! - 页面内草稿（标题 / 简介 / 权限 / 话题开关…）放在 GroupEditState，切换聊天时按
//! chat_id 自动重置（sync），保持一致。
//!
//! 规格：
//! - 页头 / 正文几何见 `page` 与 `prims` 的常量与注释；
//! - 文案 key 优先取语言包（GroupType / Discussion / ChatHistory / ChannelMembers …），
//! 自有 key（groupEdit.*）用 i18n 兜底自有中文。
//!
//! 页面骨架保持一致：自绘扁平页头（p-4 + border-b，高 68；返回圆钮 +
//! text-lg 标题 + 右侧保存 / 动作）+ 全宽滚动正文（p-6 四周 24，无内容列上限），
//! 不使用 settings_kit 的设置页壳（页头收缩 / 672pt 内容列 / 毛玻璃遮罩）。
//
//! # 目录模块结构（文件级拆分，模块路径保持不变）
//!
//! - `types`        —— GroupKind / GroupEditPage / GroupEditData 等数据声明；
//! - `state`        —— GroupConfirm / GroupEditAction / GroupEditOutcome / GroupEditState；
//! - `page`         —— group_edit_page / root_page / sub_page / 页头正文骨架 / shows_* 判定；
//! - `overview`     —— 主编辑页 hero / 设置分区 / 管理分区 / 退出删除卡片；
//! - `prims`        —— 分区标题、卡片容器、各类行与输入框、骨架与提示等绘制原语；
//! - `type_link`    —— 类型页 / 关联讨论群页 / 成员页；
//! - `permissions`  —— 权限页 / 事件日志页；
//! - `appearance`   —— 外观页 / 颜色网格 / 直接消息页 / 话题页；
//! - `invite_boost` —— 邀请链接页 / 群组助力页；
//! - `stats`        —— 统计页 / 反应页 / 折线图；
//! - `dialogs`      —— 确认弹窗 / 邀请链接编辑弹窗；
//! - `tests`        —— 单元测试。
//!
//! 对外路径为 `crate::ui::pages::profile_edit`；绘制辅助函数的 `pub(super)` 可见性限于本模块树内。

mod appearance;
mod dialogs;
mod invite_boost;
mod menu;
mod overview;
mod page;
mod perm;
mod permissions;
mod prims;
mod state;
mod stats;
#[cfg(test)]
mod tests;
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

pub use page::{
    auto_translate_locked, group_edit_page, leave_or_delete_label, shows_appearance,
    shows_auto_translate, shows_blacklist, shows_boost, shows_direct_messages,
    shows_discussion_row, shows_event_log, shows_history_row, shows_invite_links,
    shows_leave_or_delete, shows_linked_channel_row, shows_permissions, shows_settings_section,
    shows_stats, shows_topics, shows_type_row, type_summary,
};
pub use perm::{
    can_demote_target, can_edit_admin, can_promote_members, can_promote_target, can_remove_target,
    can_restrict_members, member_menu_actions, MemberMenuAction,
};
pub(crate) use prims::switch_text_row;
pub use state::{
    AdminEditDraft, EditMenuEntry, EditMenuRequest, GroupConfirm, GroupEditAction,
    GroupEditOutcome, GroupEditState,
};
pub use types::{
    AdminRights, GroupBoostRow, GroupChatChoice, GroupEditData, GroupEditPage, GroupEventRow,
    GroupInviteLinkRow, GroupKind, GroupMemberRow, GroupPermissions, GroupStatChart,
    GroupStatSeries, GroupStatTrend, GroupStatsSummary, InviteLinkDraft, ReactionsMode, StatAxis,
    StatPoint, StatSeriesKind, TopicsLayout, ABOUT_DEFAULT_MAX, REACTION_EMOJI_POOL,
    SLOW_MODE_OPTIONS, TITLE_MAX,
};
