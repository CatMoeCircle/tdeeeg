//! 群 / 频道编辑页的 App 接线：数据组装、TDLib 请求与页面路由。
//!
//! 页面树本体在 ui::pages::profile_edit（纯 UI：输入 GroupEditData、输出 GroupEditAction）；
//! 本文件是 App 侧胶水：打开 / 关闭、从 TDLib 组装只读数据、把动作翻译成请求。
//!
//! 接线落点：
//! - egui_ui::right_pane：group_edit_active() 时绘制 group_edit_frame；
//! - ui_bridge：ProfileUiAction::EditChat → open_group_edit；
//! - updates：group_edit:... 回包 → handle_group_edit_response。
//!
//! 请求 key 约定（@extra 原样回传，updates 按前缀分流）：
//! - group_edit:load:*：打开编辑页时的只读数据请求，全部在飞时页面显示加载行；
//! - group_edit:act:*：用户动作请求，成功回 ok 时按 key 语义更新本地数据 + toast。
//!
//! 部分二级页能力（统计图表、助推详情 / 槽位、邀请链接创建参数与过期时间编辑、成员管理动作）
//! 本客户端还没有对应弹窗或数据位：能发请求的按参数发，缺数据 / 缺 UI 的入口不显示，
//! 不在动作处理里伪造成功。

use super::*;

use crate::store::message::{
    LinkPreview, MessageContent, MessageView, ServiceMsg, TextContent, TextEntity,
};
use crate::store::models::{AvatarPhoto, ChatKind};
use crate::tdlib::api::td_api as td;

/// 邀请链接分页大小 / 翻页上限。
const INVITE_LINKS_PAGE_SIZE: i32 = 100;
const INVITE_LINKS_MAX_PAGES: u32 = 20;
use crate::tdlib::api::TdRequest;
use crate::ui::pages::profile_edit::{
    self as pe, AdminRights, EventLogFilters, GroupChatChoice, GroupEditAction, GroupEditData,
    GroupEditPage, GroupEditState, GroupEventRow, GroupInviteLinkRow, GroupKind, GroupMemberRow,
    GroupPermissions, GroupStatPerson, GroupStatSeries, GroupStatsSummary, GroupUsername,
    ReactionsMode, RestrictedMemberDraft, StatAxis, StatSeriesKind, TopicsLayout,
    ABOUT_DEFAULT_MAX,
};

/// 打开中的群 / 频道编辑页状态。
#[derive(Default)]
pub(crate) struct GroupEditUi {
    /// 是否有编辑页处于打开状态。
    pub open: bool,
    /// 目标会话；None 表示页面未绑定会话（立即关闭）。
    pub chat_id: Option<i64>,
    /// 页面内草稿状态（标题 / 简介 / 权限…）。
    pub state: GroupEditState,
    /// 从 TDLib 组装好的只读数据。
    pub data: GroupEditData,
    /// 初始只读数据请求的 key（非空 = 页面加载中）。
    pending: HashSet<String>,
    /// 已发出的依赖请求标记（避免每次回包重复发）。
    requested: HashSet<String>,
    /// 首次加载是否已经把数据灌进草稿（后续懒加载回包不再覆盖用户编辑）。
    loaded_applied: bool,
    /// 主编辑页一次「保存」可能拆成 setChatTitle + setChatDescription + 历史可见性：
    /// 全部完成后只 toast 一次，这里用计数保证不重复提示。
    root_save_pending: u32,
    /// 本次保存批次已有请求失败：后续成功回包不再补 success toast（只弹 error）。
    root_save_failed: bool,
    /// 点了「获取链接」还要顺手复制：chatBoostLink 回包那一帧没有 Context，
    /// 置位后由 [App::group_edit_frame] 在拿到 ctx 的下一帧统一 copy_text。
    boost_link_copy_pending: bool,
    /// 当前 chat.permissions 原始 JSON：保存默认权限时保留本页没改的
    /// can_edit_tag / can_change_info / can_create_topics（form 原样回传）。
    base_permissions: Option<Value>,
    /// 关联讨论组（频道侧）的 supergroup id；「谁可以发消息」开关改的是它。
    linked_supergroup_id: i64,
    /// 关联流程里的目标 chat id / 目标 supergroup id（关联进行中的中间态）。
    link_target_chat_id: i64,
    link_target_supergroup_id: i64,
    /// 邀请链接分页游标（按 (date, invite_link) 游标翻页）。
    invite_links_page: u32,
    invite_offset_date: i32,
    invite_offset_link: String,
    /// 成员页三路合并缓存（contacts → bots → recent 去重）。
    members_contacts: Vec<GroupMemberRow>,
    members_bots: Vec<GroupMemberRow>,
    members_recent: Vec<GroupMemberRow>,
    /// 近期操作分页游标与加载态。
    event_cursor: i64,
    /// 近期操作原始事件（跨帧保留：引用的用户资料到达后重新解析文案与卡片）。
    event_raw: Vec<Value>,
    /// 近期操作文案 / 消息里还没缓存的用户 id（资料到达后触发重建）。
    event_pending_users: std::collections::HashSet<i64>,
    events_loading: bool,
    events_has_more: bool,
    permissions_save_pending: u32,
    permissions_save_failed: bool,
    appearance_save_pending: u32,
    appearance_save_failed: bool,
}

impl App {
    /// 打开会话的群 / 频道编辑页（路由 group/:id/edit）。
    ///
    /// **第二层防御**：页面侧已经不渲染编辑入口（ProfileData::can_edit_chat_info），
    /// 这里再按同一份判定挡一次——直达路由 / 别处误发的 EditChat 都必须被拒绝，
    /// 否则「不是管理员也能进编辑群信息」还会从别的路径复现。
    pub(crate) fn open_group_edit(&mut self, chat_id: i64) {
        if !self.can_edit_chat_info_for(chat_id) {
            // 直达路由仍需要可见反馈，使用最短的权限错误提示。
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.only_group_admins_can_edit_group_info",
            ));
            eprintln!("[group_edit] 拒绝打开编辑页 chat_id={chat_id}（无改信息权限）");
            return;
        }
        self.group_edit.open = true;
        self.group_edit.chat_id = Some(chat_id);
        self.group_edit.pending.clear();
        self.group_edit.requested.clear();
        self.group_edit.loaded_applied = false;
        self.group_edit.base_permissions = None;
        self.group_edit.linked_supergroup_id = 0;
        self.group_edit.link_target_chat_id = 0;
        self.group_edit.link_target_supergroup_id = 0;
        self.group_edit.invite_links_page = 0;
        self.group_edit.invite_offset_date = 0;
        self.group_edit.invite_offset_link.clear();
        self.group_edit.members_contacts.clear();
        self.group_edit.members_bots.clear();
        self.group_edit.members_recent.clear();
        self.group_edit.event_cursor = 0;
        self.group_edit.event_raw.clear();
        self.group_edit.event_pending_users.clear();
        self.group_edit.events_loading = false;
        self.group_edit.events_has_more = false;
        self.group_edit.state.events_loading = false;
        self.group_edit.state.events_has_more = false;
        self.group_edit.state.event_anchor_event_id = None;
        self.group_edit.state.event_scroll_to_bottom = false;
        self.group_edit.state.event_search_due = None;
        self.group_edit.permissions_save_pending = 0;
        self.group_edit.permissions_save_failed = false;
        self.group_edit.appearance_save_pending = 0;
        self.group_edit.appearance_save_failed = false;
        self.group_edit.root_save_pending = 0;
        self.group_edit.root_save_failed = false;
        // 会员态决定助推页给不给「助推」按钮（非 Premium 只能分享链接）。
        let is_premium = self.composer_premium();
        self.group_edit.data = GroupEditData {
            chat_id,
            about_max: ABOUT_DEFAULT_MAX,
            accent_color_id: -1,
            profile_accent_color_id: -1,
            is_premium,
            ..Default::default()
        };
        self.seed_group_edit_from_store(chat_id);
        #[cfg(feature = "demo")]
        {
            if self.mock {
                self.seed_group_edit_demo(chat_id);
                self.group_edit.data.loading = false;
                self.group_edit.loaded_applied = true;
            }
        }
        // 草稿初始化：必须在 seed 之后 sync 一次，标题 / 简介才有初始值。
        self.group_edit.state = GroupEditState::default();
        self.group_edit.state.sync(&self.group_edit.data);
        if !self.mock {
            self.group_edit.data.loading = true;
            self.request_group_edit_details(chat_id);
        }
        // 调试钩子 TD_GROUP_EDIT_PAGE=type|permissions|...：截图直接落到二级页。
        if let Ok(key) = std::env::var("TD_GROUP_EDIT_PAGE") {
            if let Some(page) = GroupEditPage::from_key(&key) {
                self.group_edit.state.page = page;
                match page {
                    GroupEditPage::AdminRights => {
                        if let Some(user_id) = self
                            .group_edit
                            .data
                            .admins
                            .first()
                            .or_else(|| self.group_edit.data.members.first())
                            .map(|row| row.id)
                        {
                            self.ensure_group_edit_admin_detail(user_id, true);
                        }
                    }
                    GroupEditPage::RestrictedMember => {
                        if let Some(user_id) = self
                            .group_edit
                            .data
                            .restricted_members
                            .first()
                            .or_else(|| self.group_edit.data.members.first())
                            .map(|row| row.id)
                        {
                            self.ensure_group_edit_restricted_detail(user_id);
                        }
                    }
                    _ => {}
                }
                if page == GroupEditPage::EventLog {
                    self.ensure_group_edit_page(page);
                }
            }
        }
    }

    pub(crate) fn request_open_group_edit(&mut self, chat_id: i64) {
        if !self.can_edit_chat_info_for(chat_id) {
            // 让 open_group_edit 走同一份拒绝路径（toast + 日志），不启动一次没有页面变化的转场。
            self.open_group_edit(chat_id);
            return;
        }
        self.request_page_transition(
            crate::ui::layout::page_transition::Direction::Forward,
            move |app| app.open_group_edit(chat_id),
        );
    }

    /// 会话 → 是否有权改群信息（[open_group_edit] 的第二层防御用）。
    ///
    /// 与资料页共用同一份判定：会话类型来自 ChatItem，成员身份 + 权限位来自
    /// store::membership（getSupergroup / getBasicGroup / updateSupergroup 的投影）。
    /// 判定本身复用 store 里的那一份（can_edit_chat_info），不在这里另写条件。
    pub(crate) fn can_edit_chat_info_for(&self, chat_id: i64) -> bool {
        use crate::store::profile::{
            can_edit_chat_info, ProfileChatRights, ProfileKind, ProfileMemberStatus,
        };
        // 示例数据构建没有真实成员身份缓存：调试钩子 TD_GROUP_EDIT 仍要能开页截图。
        if self.mock {
            return true;
        }
        let Some(item) = self.chats.get(chat_id) else {
            return false;
        };
        // 资料页正开着同一会话：直接用它（同一份判定，含 rights / permissions 位）。
        if let Some(data) = self.profile_page.as_ref() {
            if data.chat_id == Some(chat_id) {
                return data.can_edit_chat_info();
            }
        }
        let kind = match item.kind {
            ChatKind::Channel => ProfileKind::Channel,
            ChatKind::Group => ProfileKind::Group,
            // 私聊 / 机器人 / 收藏夹 / 秘密聊天：没有群信息可改。
            _ => return false,
        };
        let status = item
            .supergroup_id
            .and_then(|id| self.membership.supergroup(id).map(|info| info.status))
            .or_else(|| {
                item.basic_group_id
                    .and_then(|id| self.membership.basic_group(id).map(|info| info.status))
            });
        let Some(status) = status else {
            return false;
        };
        let member_status = ProfileMemberStatus::from_membership(status);
        // 这一层只拦「根本不是管理员 / 创建者」的情况。
        //
        // store::membership 的 MemberStatus::Administrator 只保留 can_post_messages，
        // 没有 rights.can_change_info（该枚举在 store/membership.rs，不在本任务作用域）。
        // 所以这里对管理员按「创建者或管理员即 true」的口径放行，细粒度权限由编辑页
        // 自己的 can_change_info 分支（overview / appearance / permissions 的 lock）负责。
        let rights = ProfileChatRights {
            member_status,
            admin_rights_can_change_info: matches!(
                member_status,
                ProfileMemberStatus::Creator | ProfileMemberStatus::Administrator
            ),
            ..ProfileChatRights::default()
        };
        can_edit_chat_info(kind, status.is_member(), rights)
    }

    /// 编辑页是否正在显示（右栏据此替换资料页 / 会话页）。
    pub(crate) fn group_edit_active(&self) -> bool {
        self.group_edit.open && self.group_edit.chat_id.is_some()
    }

    /// 绘制编辑页并处理页面产出的动作。
    pub(crate) fn group_edit_frame(&mut self, ui: &mut egui::Ui) {
        if self.group_edit.chat_id.is_none() {
            self.group_edit.open = false;
            return;
        }
        self.refresh_group_edit_member_names();
        let ctx = ui.ctx().clone();
        // 「获取链接」的复制落地：回包帧没有 Context，这里补一次（V3：动作要有可见结果）。
        if self.group_edit.boost_link_copy_pending {
            if !self.group_edit.data.boost_link.is_empty() {
                self.group_edit.boost_link_copy_pending = false;
                ctx.copy_text(self.group_edit.data.boost_link.clone());
                crate::ui::components::toast::success(crate::i18n::tr_owned(
                    "own.common.boost_link_copied_to_clipboard",
                ));
            } else if !self.group_edit.data.boost_link_loading {
                // 请求已结束但没拿到链接：失败已在错误分支提示过，这里只清标记。
                self.group_edit.boost_link_copy_pending = false;
            }
        }
        self.refresh_group_edit_event_opts();
        let outcome = pe::group_edit_page(ui, &self.group_edit.data, &mut self.group_edit.state);
        if outcome.back {
            self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Back,
                |app| app.close_group_edit(),
            );
            return;
        }
        self.group_edit_handle(&ctx, outcome.actions);
    }

    /// 关闭编辑页（返回上一级的内容仍由路由 / 资料页状态决定）。
    pub(crate) fn close_group_edit(&mut self) {
        self.group_edit.open = false;
        self.group_edit.chat_id = None;
        self.group_edit.pending.clear();
        self.group_edit.requested.clear();
        self.group_edit.event_raw.clear();
        self.group_edit.event_pending_users.clear();
    }

    // ── 数据种子 / 初始请求 ─────────────────────────────────

    /// 用会话列表里已有的 chat 数据先把页面填起来（标题 / 头像 / 类型 / 默认权限）。
    fn seed_group_edit_from_store(&mut self, chat_id: i64) {
        let Some(item) = self.chats.get(chat_id).cloned() else {
            return;
        };
        let data = &mut self.group_edit.data;
        data.title = item.title.clone();
        data.photo = item.photo.clone();
        data.kind = group_kind_of(&item);
        data.supergroup_id = item.supergroup_id.unwrap_or(0);
        data.basic_group_id = item.basic_group_id.unwrap_or(0);
        data.is_forum = item.is_forum;
        data.has_username = item.is_public.unwrap_or(false);
    }

    /// 打开时并行拉取主编辑页需要的只读数据：
    /// getChat + about_length_max + 邀请链接数量 + 群 full info；成员 / 管理员 / 黑名单
    /// 属于二级页，进入对应页再拉（各子页自己 reload）。
    fn request_group_edit_details(&mut self, chat_id: i64) {
        let _ = self.group_edit_load(
            format!("group_edit:load:chat:{chat_id}"),
            td::get_chat(chat_id),
        );
        // 简介上限：getOption('about_length_max')。
        let _ = self.group_edit_load(
            format!("group_edit:load:about_max:{chat_id}"),
            td::get_option("about_length_max".to_owned()),
        );
        // 邀请链接数量徽标放到 getChat 之后：只有能管理/邀请的成员才请求，
        // 否则 TDLib 会回 "Not enough rights to manage chat invite link" 并在启动日志刷错误。
        if let Some(item) = self.chats.get(chat_id).cloned() {
            if let Some(supergroup_id) = item.supergroup_id {
                self.request_group_edit_supergroup(supergroup_id);
            }
            if let Some(basic_group_id) = item.basic_group_id {
                self.request_group_edit_basic_full(basic_group_id);
            }
        }
    }

    fn request_group_edit_supergroup(&mut self, supergroup_id: i64) {
        if !self.group_edit_once(format!("supergroup:{supergroup_id}")) {
            return;
        }
        let _ = self.group_edit_load(
            format!("group_edit:load:sg:{supergroup_id}"),
            td::get_supergroup(supergroup_id),
        );
        let _ = self.group_edit_load(
            format!("group_edit:load:sgfull:{supergroup_id}"),
            td::get_supergroup_full_info(supergroup_id),
        );
    }

    fn request_group_edit_basic_full(&mut self, basic_group_id: i64) {
        if !self.group_edit_once(format!("basic_full:{basic_group_id}")) {
            return;
        }
        let _ = self.group_edit_load(
            format!("group_edit:load:bgfull:{basic_group_id}"),
            td::get_basic_group_full_info(basic_group_id),
        );
    }

    /// 进入 / 刷新某个二级页时补发该页需要的懒加载请求。
    fn ensure_group_edit_page(&mut self, page: GroupEditPage) {
        let chat_id = self.group_edit.data.chat_id;
        let supergroup_id = self.group_edit.data.supergroup_id;
        match page {
            GroupEditPage::LinkedChat => {
                // 已关联 → 拉关联 chat + 其 supergroup 规则；
                // 未关联 → getSuitableDiscussionChats 候选。
                if self.group_edit.data.linked_chat_id != 0 {
                    self.request_group_edit_linked_chat(self.group_edit.data.linked_chat_id);
                } else if self.group_edit_once(format!("suitable:{chat_id}")) {
                    let _ = self.group_edit_load(
                        format!("group_edit:load:suitable:{chat_id}"),
                        td::get_suitable_discussion_chats(),
                    );
                }
            }
            GroupEditPage::InviteLinks => {
                // 每次进页都重拉第一页。
                if self.group_edit_once(format!("links:{chat_id}")) {
                    self.request_group_edit_invite_links(chat_id);
                }
            }
            GroupEditPage::EventLog => {
                if self.group_edit.data.kind.is_supergroup()
                    && self.group_edit_once(format!("events:{chat_id}"))
                {
                    self.request_group_edit_event_log(chat_id);
                }
                // 按管理员筛选需要管理员列表；进入近期操作页时顺手拉一次。
                if supergroup_id != 0
                    && !self.group_edit.data.kind.is_basic_group()
                    && self.group_edit_once(format!("admins:{chat_id}"))
                {
                    let _ = self.group_edit_load(
                        format!("group_edit:load:admins:{chat_id}"),
                        td::get_supergroup_members(supergroup_id, 0, 100).filter(
                            td::SupergroupMembersFilter::supergroupMembersFilterAdministrators,
                        ),
                    );
                }
            }
            GroupEditPage::Permissions => {
                if supergroup_id != 0
                    && self.group_edit.data.kind.is_true_supergroup()
                    && self.group_edit_once(format!("restricted:{chat_id}"))
                {
                    let _ = self.group_edit_load(
                        format!("group_edit:load:restricted:{chat_id}"),
                        td::get_supergroup_members(supergroup_id, 0, 100).filter(
                            td::SupergroupMembersFilter::supergroupMembersFilterRestricted {
                                query: String::new(),
                            },
                        ),
                    );
                    let _ = self.group_edit_load(
                        format!("group_edit:load:members_contacts:{chat_id}"),
                        td::get_supergroup_members(supergroup_id, 0, 100).filter(
                            td::SupergroupMembersFilter::supergroupMembersFilterContacts {
                                query: String::new(),
                            },
                        ),
                    );
                    let _ = self.group_edit_load(
                        format!("group_edit:load:members_bots:{chat_id}"),
                        td::get_supergroup_members(supergroup_id, 0, 100)
                            .filter(td::SupergroupMembersFilter::supergroupMembersFilterBots),
                    );
                    let _ = self.group_edit_load(
                        format!("group_edit:load:members_recent:{chat_id}"),
                        td::get_supergroup_members(supergroup_id, 0, 100)
                            .filter(td::SupergroupMembersFilter::supergroupMembersFilterRecent),
                    );
                }
            }
            GroupEditPage::Stats => {
                // 先看 can_get_statistics，无权限显示 noAccess。
                if self.group_edit.loaded_applied && !self.group_edit.data.can_get_statistics {
                    crate::ui::components::toast::info(crate::i18n::tr_owned(
                        "own.profile.no_permission_to_view_statistics",
                    ));
                } else {
                    self.request_group_edit_stats(chat_id);
                }
            }
            GroupEditPage::Boost => {
                // 助推状态 / 助推者列表都要管理员权限：非管理员进页不再发请求刷错误日志。
                let can_manage =
                    self.group_edit.data.can_change_info || self.group_edit.data.is_creator;
                if can_manage && self.group_edit_once(format!("boost_refresh:{chat_id}")) {
                    self.request_group_edit_boost(chat_id);
                }
            }
            GroupEditPage::Blacklist => {
                if supergroup_id != 0 && self.group_edit_once(format!("banned:{chat_id}")) {
                    let _ = self.group_edit_load(
                        format!("group_edit:load:banned:{chat_id}"),
                        td::get_supergroup_members(supergroup_id, 0, 100).filter(
                            td::SupergroupMembersFilter::supergroupMembersFilterBanned {
                                query: String::new(),
                            },
                        ),
                    );
                }
            }
            GroupEditPage::Admins => {
                // 管理员列表 = getSupergroupMembers(administrators)。
                if supergroup_id != 0
                    && !self.group_edit.data.kind.is_basic_group()
                    && self.group_edit_once(format!("admins:{chat_id}"))
                {
                    let _ = self.group_edit_load(
                        format!("group_edit:load:admins:{chat_id}"),
                        td::get_supergroup_members(supergroup_id, 0, 100).filter(
                            td::SupergroupMembersFilter::supergroupMembersFilterAdministrators,
                        ),
                    );
                    // 新增管理员需要从现有成员中选择；进入管理员页时顺带拉候选成员。
                    let _ = self.group_edit_load(
                        format!("group_edit:load:members_contacts:{chat_id}"),
                        td::get_supergroup_members(supergroup_id, 0, 100).filter(
                            td::SupergroupMembersFilter::supergroupMembersFilterContacts {
                                query: String::new(),
                            },
                        ),
                    );
                    let _ = self.group_edit_load(
                        format!("group_edit:load:members_bots:{chat_id}"),
                        td::get_supergroup_members(supergroup_id, 0, 100)
                            .filter(td::SupergroupMembersFilter::supergroupMembersFilterBots),
                    );
                    let _ = self.group_edit_load(
                        format!("group_edit:load:members_recent:{chat_id}"),
                        td::get_supergroup_members(supergroup_id, 0, 100)
                            .filter(td::SupergroupMembersFilter::supergroupMembersFilterRecent),
                    );
                }
            }
            GroupEditPage::Members => {
                // 成员页 = contacts + bots + recent 三路合并去重。recent 作为主分页
                // （offset 递增），contacts / bots 只补充首屏，续页由底部按钮触发。
                if supergroup_id != 0
                    && !self.group_edit.data.kind.is_basic_group()
                    && self.group_edit_once(format!("members:{chat_id}"))
                {
                    let _ = self.group_edit_load(
                        format!("group_edit:load:members_contacts:{chat_id}"),
                        td::get_supergroup_members(supergroup_id, 0, 100).filter(
                            td::SupergroupMembersFilter::supergroupMembersFilterContacts {
                                query: String::new(),
                            },
                        ),
                    );
                    let _ = self.group_edit_load(
                        format!("group_edit:load:members_bots:{chat_id}"),
                        td::get_supergroup_members(supergroup_id, 0, 100)
                            .filter(td::SupergroupMembersFilter::supergroupMembersFilterBots),
                    );
                    if !self.group_edit_members_first_page_started(chat_id) {
                        let _ = self.request_group_edit_members_page(supergroup_id, 0);
                    }
                }
            }
            GroupEditPage::DirectMessages => self.request_group_edit_dm_price(),
            _ => {}
        }
    }

    /// 邀请链接请求里的 creator_user_id：getMe 的自己的 id（拿不到时退回 0 = 全部创建者）。
    fn group_edit_creator_user_id(&self) -> i64 {
        self.self_user_id.unwrap_or(0)
    }

    /// 邀请链接列表第一页：清游标后请求。
    fn request_group_edit_invite_links(&mut self, chat_id: i64) {
        self.group_edit.invite_links_page = 0;
        self.group_edit.invite_offset_date = 0;
        self.group_edit.invite_offset_link.clear();
        self.group_edit.data.invite_links.clear();
        self.request_group_edit_invite_links_page(chat_id);
        if self.group_edit_once(format!("revoked_links:{chat_id}")) {
            let _ = self.group_edit_load(
                format!("group_edit:load:revoked_links:{chat_id}"),
                td::get_chat_invite_links(
                    chat_id,
                    self.group_edit_creator_user_id(),
                    true,
                    0,
                    String::new(),
                    100,
                ),
            );
        }
    }

    /// 按 (date, invite_link) 游标继续下一页。
    fn request_group_edit_invite_links_page(&mut self, chat_id: i64) {
        let request = td::get_chat_invite_links(
            chat_id,
            self.group_edit_creator_user_id(),
            false,
            self.group_edit.invite_offset_date,
            self.group_edit.invite_offset_link.clone(),
            INVITE_LINKS_PAGE_SIZE,
        );
        let _ = self.group_edit_load(format!("group_edit:load:links:{chat_id}"), request);
    }

    fn request_group_edit_event_log(&mut self, chat_id: i64) {
        let filters = group_edit_td_event_filters(&self.group_edit.state.event_filters_applied);
        let user_ids = self.group_edit.state.event_filter_users_applied.clone();
        let query = self.group_edit.state.event_search_applied.clone();
        let generation = self.group_edit.state.event_generation.wrapping_add(1);
        self.group_edit.state.event_generation = generation;
        self.group_edit.event_cursor = 0;
        self.group_edit.events_loading = false;
        self.group_edit.events_has_more = false;
        self.group_edit.state.events_loading = false;
        self.group_edit.state.events_has_more = false;
        self.group_edit.state.event_scroll_to_bottom = true;
        self.group_edit.state.event_anchor_event_id = None;
        self.group_edit.data.event_log.clear();
        self.group_edit.event_raw.clear();
        self.group_edit.event_pending_users.clear();
        let _ = self.group_edit_load(
            format!("group_edit:load:events:{chat_id}:{generation}"),
            td::get_chat_event_log(chat_id, query, 0, 50, user_ids).filters(filters),
        );
    }

    fn load_more_group_edit_events(&mut self) {
        if self.group_edit.events_loading || !self.group_edit.events_has_more {
            return;
        }
        let chat_id = self.group_edit.data.chat_id;
        let cursor = self.group_edit.event_cursor;
        let filters = group_edit_td_event_filters(&self.group_edit.state.event_filters_applied);
        let user_ids = self.group_edit.state.event_filter_users_applied.clone();
        let query = self.group_edit.state.event_search_applied.clone();
        let generation = self.group_edit.state.event_generation;
        if self.group_edit_send(
            format!("group_edit:more_events:{chat_id}:{generation}"),
            td::get_chat_event_log(chat_id, query, cursor, 50, user_ids).filters(filters),
        ) {
            self.group_edit.events_loading = true;
            self.group_edit.state.events_loading = true;
        }
    }

    /// 近期操作附带消息卡片的排版选项：跟外观设置走，所有卡片强制显示发送者名。
    fn refresh_group_edit_event_opts(&mut self) {
        let opts = crate::ui::pages::message::RowOpts {
            show_sender_name: true,
            supergroup_chat: true,
            self_user_id: self.self_user_id.unwrap_or(0),
            channel_chat: false,
            show_sender_avatar: true,
            show_avatar_column: true,
            avatar_radius: self.settings.avatar_radius,
            bubble_radius: self.settings.appearance_extra.message_corner_radius(),
            bubble_symmetrical: self.settings.appearance_extra.message_corner_symmetrical,
            metrics: crate::ui::pages::message::BubbleMetrics {
                text: self.settings.appearance_extra.message_font_size() as f32,
                scale: self.settings.appearance_extra.message_scale_pct() as f32 / 100.0,
                media: self.settings.appearance_extra.media_scale_pct() as f32 / 100.0,
            },
            comments_allowed: false,
            chat_background_id: 0,
            private_chat: false,
            secret_chat: false,
            peer_set_chat_background: true,
            always_show_sender_name: true,
        };
        self.group_edit.data.event_row_opts = opts;
    }

    fn request_group_edit_stats(&mut self, chat_id: i64) {
        if !self.group_edit_once(format!("stats:{chat_id}")) {
            return;
        }
        let _ = self.group_edit_load(
            format!("group_edit:load:stats:{chat_id}"),
            td::get_chat_statistics(chat_id, theme::is_dark()),
        );
    }

    /// 助推状态 + 助推特性（loadChatBoostInfo = getChatBoostStatus + getChatBoostFeatures
    /// chatBoost.ts:21-24；自动翻译 / 外观锁定等级都来自 features）。
    fn request_group_edit_boost(&mut self, chat_id: i64) {
        if !self.group_edit_once(format!("boost:{chat_id}")) {
            return;
        }
        let _ = self.group_edit_load(
            format!("group_edit:load:boost:{chat_id}"),
            td::get_chat_boost_status(chat_id),
        );
        let is_channel = self.group_edit.data.kind.is_channel();
        let _ = self.group_edit_load(
            format!("group_edit:load:boost_features:{chat_id}"),
            td::get_chat_boost_features(is_channel),
        );
        // 助推者列表（loadBoosts：getChatBoosts 每页 20）。
        let _ = self.group_edit_load(
            format!("group_edit:load:boosts:{chat_id}"),
            td::get_chat_boosts(chat_id, false, String::new(), 20),
        );
    }

    fn request_group_edit_dm_chat(&mut self, dm_chat_id: i64) {
        if !self.group_edit_once(format!("dm_chat:{dm_chat_id}")) {
            return;
        }
        let _ = self.group_edit_load(
            format!("group_edit:load:dm_chat:{dm_chat_id}"),
            td::get_chat(dm_chat_id),
        );
    }

    /// 私信群价格：需要私信群（supergroup）的 paid_message_star_count。
    fn request_group_edit_dm_price(&mut self) {
        let dm_chat_id = self.group_edit.data.direct_messages_chat_id;
        if dm_chat_id != 0 {
            self.request_group_edit_dm_chat(dm_chat_id);
        }
    }

    fn request_group_edit_linked_chat(&mut self, linked_chat_id: i64) {
        if !self.group_edit_once(format!("linked_chat:{linked_chat_id}")) {
            return;
        }
        let _ = self.group_edit_load(
            format!("group_edit:load:linked_chat:{linked_chat_id}"),
            td::get_chat(linked_chat_id),
        );
    }

    /// 入队一条只读请求，并记进 pending（页面加载行靠它收敛）。
    fn group_edit_load(&mut self, key: String, request: impl Into<TdRequest>) -> bool {
        if self.queue.push(key.clone(), Priority::High, request) {
            self.group_edit.pending.insert(key);
            self.group_edit.data.loading = true;
            true
        } else {
            false
        }
    }

    /// 入队一条动作请求（不参与页面加载态）。
    fn group_edit_send(&mut self, key: String, request: impl Into<TdRequest>) -> bool {
        self.queue.push(key, Priority::High, request)
    }

    fn group_edit_once(&mut self, flag: String) -> bool {
        self.group_edit.requested.insert(flag)
    }

    /// 编辑页成员页：按 offset 拉一页 `getSupergroupMembers(Recent)`。
    fn request_group_edit_members_page(&mut self, supergroup_id: i64, offset: i32) -> bool {
        let chat_id = self.group_edit.data.chat_id;
        let key = format!("group_edit:load:members_page:{chat_id}:{offset}");
        let page_token = key
            .strip_prefix("group_edit:load:")
            .unwrap_or(&key)
            .to_owned();
        let pushed = self.group_edit_load(
            key,
            td::get_supergroup_members(supergroup_id, offset, 100)
                .filter(td::SupergroupMembersFilter::supergroupMembersFilterRecent),
        );
        if pushed {
            self.group_edit.requested.insert(page_token);
            self.group_edit.data.members_loading = true;
            self.group_edit.data.members_error = false;
        }
        pushed
    }

    /// 成员页底部「加载更多」：按已加载 offset 续拉下一页。
    fn load_more_group_edit_members(&mut self) {
        if self.group_edit.data.members_loading || self.group_edit.data.members_exhausted {
            return;
        }
        let supergroup_id = self.group_edit.data.supergroup_id;
        if supergroup_id == 0 {
            return;
        }
        let offset = self
            .group_edit
            .data
            .members_next_offset
            .min(i32::MAX as u32) as i32;
        let _ = self.request_group_edit_members_page(supergroup_id, offset);
    }

    /// 成员页首屏主分页是否已经在飞：已有成员数据或请求标记时不再补发。
    fn group_edit_members_first_page_started(&self, chat_id: i64) -> bool {
        self.group_edit
            .requested
            .contains(&format!("members_page:{chat_id}:0"))
    }

    /// 成员页失败重试：清错误与停止标记，从失败的 offset 重新拉。
    fn retry_group_edit_members(&mut self) {
        self.group_edit.data.members_error = false;
        self.group_edit.data.members_exhausted = false;
        self.group_edit.data.members_loading = false;
        self.load_more_group_edit_members();
    }

    /// 一条只读请求回包：清 pending，全部到齐后把数据灌进草稿。
    fn group_edit_load_done(&mut self, key: &str) {
        if !self.group_edit.pending.remove(key) {
            return;
        }
        self.group_edit.data.loading = !self.group_edit.pending.is_empty();
        if !self.group_edit.data.loading && !self.group_edit.loaded_applied {
            self.group_edit.loaded_applied = true;
            let data = self.group_edit.data.clone();
            self.group_edit.state.apply_loaded(&data);
            self.group_edit.data.load_error = None;
            if self.group_edit.state.page == GroupEditPage::AdminRights
                && self.group_edit.state.admin_edit.is_none()
            {
                if let Some(user_id) = self
                    .group_edit
                    .data
                    .admins
                    .first()
                    .or_else(|| self.group_edit.data.members.first())
                    .map(|row| row.id)
                {
                    self.ensure_group_edit_admin_detail(user_id, true);
                }
            } else if self.group_edit.state.page == GroupEditPage::RestrictedMember
                && self.group_edit.state.restricted_edit.is_none()
            {
                if let Some(user_id) = self
                    .group_edit
                    .data
                    .restricted_members
                    .first()
                    .or_else(|| self.group_edit.data.members.first())
                    .map(|row| row.id)
                {
                    self.ensure_group_edit_restricted_detail(user_id);
                }
            }
        }
    }

    fn group_edit_fail_loading(&mut self, message: &str) {
        self.group_edit.data.load_error = Some(message.to_owned());
        self.group_edit.data.loading = !self.group_edit.pending.is_empty();
        self.group_edit.loaded_applied = true;
    }

    // ── 动作处理 ─────────────────────────────────────────────

    /// 把页面动作翻译成 TDLib 请求 / 页面切换。
    pub(crate) fn group_edit_handle(&mut self, ctx: &egui::Context, actions: Vec<GroupEditAction>) {
        // 一次保存里的请求数（title / desc / 历史可见性）：全部成功后只 toast 一次（save() 语义）。
        let save_requests = actions
            .iter()
            .filter(|action| {
                matches!(
                    action,
                    GroupEditAction::SaveTitle(_)
                        | GroupEditAction::SaveDescription(_)
                        | GroupEditAction::SaveHistoryVisible(_)
                )
            })
            .count() as u32;
        if save_requests > 0 {
            self.group_edit.root_save_pending = save_requests;
            self.group_edit.root_save_failed = false;
        }
        for action in actions {
            if let GroupEditAction::Open(page) = &action {
                let page = *page;
                let current = self.group_edit.state.page;
                if page != current {
                    let direction = if page == current.parent_page() {
                        crate::ui::layout::page_transition::Direction::Back
                    } else {
                        crate::ui::layout::page_transition::Direction::Forward
                    };
                    self.request_page_transition_in_scope(
                        direction,
                        crate::ui::layout::page_transition::Scope::RightPane,
                        move |app| {
                            app.group_edit.state.page = page;
                            app.ensure_group_edit_page(page);
                        },
                    );
                }
                continue;
            }
            if let GroupEditAction::BackToRoot = &action {
                let page = self.group_edit.state.page.parent_page();
                self.request_page_transition_in_scope(
                    crate::ui::layout::page_transition::Direction::Back,
                    crate::ui::layout::page_transition::Scope::RightPane,
                    move |app| {
                        app.group_edit.state.page = page;
                        app.ensure_group_edit_page(page);
                    },
                );
                continue;
            }
            if let GroupEditAction::OpenAdminRights(user_id) = &action {
                let user_id = *user_id;
                if self.group_edit_can_open_admin_detail(user_id) {
                    self.request_page_transition_in_scope(
                        crate::ui::layout::page_transition::Direction::Forward,
                        crate::ui::layout::page_transition::Scope::RightPane,
                        move |app| app.ensure_group_edit_admin_detail(user_id, false),
                    );
                }
                continue;
            }
            if let GroupEditAction::OpenRestrictedMember(user_id) = &action {
                let user_id = *user_id;
                if self.group_edit_can_open_restricted_detail(user_id) {
                    self.request_page_transition_in_scope(
                        crate::ui::layout::page_transition::Direction::Forward,
                        crate::ui::layout::page_transition::Scope::RightPane,
                        move |app| app.ensure_group_edit_restricted_detail(user_id),
                    );
                }
                continue;
            }
            if group_edit_apply_navigation(&mut self.group_edit.state, &action) {
                continue;
            }
            match action {
                GroupEditAction::Back => self.request_page_transition_in_scope(
                    crate::ui::layout::page_transition::Direction::Back,
                    crate::ui::layout::page_transition::Scope::RightPane,
                    |app| app.close_group_edit(),
                ),
                GroupEditAction::OpenPhotoEditor => self.pick_group_edit_photo(),
                GroupEditAction::SaveType { public, username } => {
                    self.save_group_edit_type(public, username)
                }
                GroupEditAction::CreateDiscussion => self.create_group_edit_discussion(),
                GroupEditAction::Retry => self.retry_group_edit(),
                GroupEditAction::Copy(text) => super::helpers::copy_text_feedback(ctx, text),
                // 「编辑邀请链接」由页面内弹窗完成，保存时走 SaveInviteLink。
                GroupEditAction::EditInviteLink(_) => {
                    crate::ui::components::toast::info(crate::i18n::tr_owned(
                        "own.profile.fill_in_the_link_name_and_member_limit_in_the_dialog",
                    ));
                }
                // 助推页的「分享链接」/「加载更多」/「助推」是多步链路（含前置请求与
                // 非 Premium 分支），不走纯映射表。
                GroupEditAction::CopyBoostLink => self.copy_group_edit_boost_link(&ctx),
                GroupEditAction::LoadMoreBoosters => self.load_more_group_edit_boosters(),
                GroupEditAction::LoadMoreMembers => self.load_more_group_edit_members(),
                GroupEditAction::RetryMembers => self.retry_group_edit_members(),
                GroupEditAction::BoostChat => self.boost_group_edit_chat(),
                GroupEditAction::OpenMemberProfile(user_id) => {
                    // 成员行点击 / 右键「查看资料」：先退出编辑页，再从右栏滑入资料页。
                    self.open_group_member_profile(user_id);
                }
                GroupEditAction::ApplyEventFilters { filters, user_ids } => {
                    self.group_edit.state.event_filters_applied = filters;
                    self.group_edit.state.event_filter_users_applied = user_ids;
                    self.request_group_edit_event_log(self.group_edit.data.chat_id);
                }
                GroupEditAction::SetEventQuery(query) => {
                    self.group_edit.state.event_search_applied = query;
                    self.request_group_edit_event_log(self.group_edit.data.chat_id);
                }
                GroupEditAction::OpenLink(target) => self.open_link(&ctx, &target),
                GroupEditAction::LoadMoreEvents => self.load_more_group_edit_events(),
                action => self.send_group_edit_action_requests(action),
            }
        }
    }

    fn group_edit_can_open_admin_detail(&self, user_id: i64) -> bool {
        let Some((_, row)) = self.group_edit_member_row(user_id) else {
            return false;
        };
        pe::can_promote_members(&self.group_edit.data)
            && (pe::can_promote_target(&row) || pe::can_edit_admin(&row))
    }

    fn group_edit_can_open_restricted_detail(&self, user_id: i64) -> bool {
        let Some((_, row)) = self.group_edit_member_row(user_id) else {
            return false;
        };
        pe::can_restrict_members(&self.group_edit.data)
            && pe::can_restrict_target(&self.group_edit.data, &row)
    }

    fn request_group_edit_page_change(
        &mut self,
        target: GroupEditPage,
        direction: crate::ui::layout::page_transition::Direction,
        apply: impl FnOnce(&mut Self) + Send + 'static,
    ) {
        if self.group_edit.state.page == target {
            apply(self);
            return;
        }
        self.request_page_transition_in_scope(
            direction,
            crate::ui::layout::page_transition::Scope::RightPane,
            move |app| {
                app.group_edit.state.page = target;
                apply(app);
                app.ensure_group_edit_page(target);
            },
        );
    }

    fn ensure_group_edit_admin_detail(&mut self, user_id: i64, preserve_pending: bool) {
        if preserve_pending
            && self
                .group_edit
                .state
                .admin_edit
                .as_ref()
                .is_some_and(|draft| draft.user_id == user_id)
        {
            self.group_edit.state.page = GroupEditPage::AdminRights;
            return;
        }
        let Some(row) = self.group_edit_member_row(user_id).map(|(_, row)| {
            // 草稿跨帧持有成员快照。
            row.clone()
        }) else {
            return;
        };
        let allowed = pe::can_promote_members(&self.group_edit.data)
            && (pe::can_promote_target(&row) || pe::can_edit_admin(&row));
        if !allowed {
            return;
        }
        self.group_edit.state.page = GroupEditPage::AdminRights;
        let rights = row.admin_rights.unwrap_or_default();
        let existing = row.is_admin;
        let loaded = !existing || row.admin_rights.is_some();
        self.group_edit.state.admin_edit = Some(pe::AdminEditDraft {
            user_id,
            name: row.name.clone(),
            username: row.username.clone(),
            is_bot: row.is_bot,
            photo: row.photo.clone(),
            custom_title: row.custom_title.clone(),
            original_title: row.custom_title.clone(),
            rights,
            original_rights: rights,
            existing,
            loaded,
        });
    }

    fn ensure_group_edit_restricted_detail(&mut self, user_id: i64) {
        if self
            .group_edit
            .state
            .restricted_edit
            .as_ref()
            .is_some_and(|draft| draft.user_id == user_id)
        {
            self.group_edit.state.page = GroupEditPage::RestrictedMember;
            return;
        }
        let row = self.group_edit_member_row(user_id).map(|(_, row)| {
            // 草稿跨帧持有成员快照。
            row.clone()
        });
        let Some(row) = row else {
            return;
        };
        if !pe::can_restrict_members(&self.group_edit.data)
            || !pe::can_restrict_target(&self.group_edit.data, &row)
        {
            return;
        }
        self.group_edit.state.page = GroupEditPage::RestrictedMember;
        let existing = row.is_restricted;
        let permissions = row
            .restricted_permissions
            .clone()
            .unwrap_or_else(|| self.group_edit.data.permissions.clone());
        // 新限制的默认时长和「添加受限成员」选择器一致：now + 1 天；
        // 基准存在草稿里，page_dirty 只比较基准，不按当前时间重算。
        let until_date = if existing {
            row.restricted_until_date
        } else {
            unix_now() + 86_400
        };
        self.group_edit.state.restricted_edit = Some(RestrictedMemberDraft {
            user_id,
            name: row.name.clone(),
            username: row.username.clone(),
            photo: row.photo.clone(),
            is_member: true,
            original_permissions: permissions.clone(),
            original_until_date: until_date,
            permissions,
            until_date,
            existing,
        });
    }

    /// 动作 → 请求：纯映射（单测覆盖 key 与请求名），需要 多步链路的动作在这里特判。
    fn send_group_edit_action_requests(&mut self, action: GroupEditAction) {
        // 第二层防御（V1）：权限判定与 UI 菜单同源（pe::member_menu_actions）。
        // 菜单只渲染允许的条目，但直达路由 / 其它入口也可能产出这些动作，执行端再判一次。
        if !self.group_edit_action_allowed(&action) {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.common.does_not_have_permission_to_perform_this_action",
            ));
            eprintln!("[group_edit] 拒绝成员动作（权限判定未通过）：{action:?}");
            return;
        }
        if matches!(&action, GroupEditAction::SaveAppearance { .. }) {
            self.group_edit.appearance_save_pending = 2;
            self.group_edit.appearance_save_failed = false;
        }
        match &action {
            GroupEditAction::SavePermissions(permissions) => {
                self.send_group_edit_permissions(permissions);
                return;
            }
            GroupEditAction::SetJoinToSend(value) => {
                self.send_group_edit_join_to_send(*value);
                return;
            }
            GroupEditAction::SetJoinByRequest(value) => {
                self.send_group_edit_join_by_request(*value);
                return;
            }
            GroupEditAction::LinkChat(target) => {
                self.start_group_edit_link(*target);
                return;
            }
            GroupEditAction::UnlinkChat => {
                self.send_group_edit_unlink();
                return;
            }
            GroupEditAction::SaveHistoryVisible(value) => {
                // 保存批次的一部分；请求交给纯映射（基本群先升级，见 group_edit_save_history_requests）。
                self.group_edit.state.history_visible = *value;
                if self.group_edit.data.kind.is_basic_group() && !*value {
                    // 基本群不能关历史：同样不发请求但整次保存算成功，这里补上批次 toast。
                    self.note_group_edit_root_save_done(&crate::i18n::tr_owned(
                        "own.common.groupedit_saved",
                    ));
                }
            }
            GroupEditAction::SetProtectedContent(value) => {
                // 类型页「限制保存内容」开关：立即提交，映射层发 toggleChatHasProtectedContent。
                self.group_edit.state.protected_content = *value;
            }
            GroupEditAction::SaveTopics { enabled, .. }
                if *enabled && self.group_edit.data.kind.is_basic_group() =>
            {
                // 基本群开话题前先升级为超级群。
                let chat_id = self.group_edit.data.chat_id;
                let _ = self.group_edit_send(
                    format!("group_edit:act:upgrade_topics:{chat_id}"),
                    td::upgrade_basic_group_chat_to_supergroup_chat(chat_id),
                );
                return;
            }
            _ => {}
        }
        let plans = group_edit_action_requests(&self.group_edit.data, &action);
        for (key, request) in plans {
            let _ = self.group_edit_send(key, request);
        }
    }

    /// 保存默认成员权限：保留本页没覆盖的 can_edit_tag / can_change_info / can_create_topics
    /// （form 从 c.permissions 起始），然后按顺序发
    /// setChatPermissions → setChatPaidMessageStarCount → setChatSlowModeDelay
    /// → setSupergroupUnrestrictBoostCount。
    fn send_group_edit_permissions(&mut self, permissions: &GroupPermissions) {
        let chat_id = self.group_edit.data.chat_id;
        let supergroup_id = self.group_edit.data.supergroup_id;
        let mut pending = 1_u32;
        if !self.group_edit.data.kind.is_basic_group() {
            pending += 2;
            if self.group_edit.data.can_restrict_members && supergroup_id != 0 {
                pending += 1;
            }
        }
        self.group_edit.permissions_save_pending = pending;
        self.group_edit.permissions_save_failed = false;
        let merged =
            group_edit_td_permissions_with(self.group_edit.base_permissions.as_ref(), permissions);
        let _ = self.group_edit_send(
            format!("group_edit:act:perms:{chat_id}"),
            td::set_chat_permissions(chat_id, merged),
        );
        if self.group_edit.data.kind.is_basic_group() {
            return;
        }
        let stars = if permissions.charge_per_message {
            permissions.paid_message_star_count as i64
        } else {
            0
        };
        let _ = self.group_edit_send(
            format!("group_edit:act:paid:{chat_id}"),
            td::set_chat_paid_message_star_count(chat_id, stars),
        );
        let _ = self.group_edit_send(
            format!("group_edit:act:slow:{chat_id}"),
            td::set_chat_slow_mode_delay(chat_id, permissions.slow_mode_delay as i32),
        );
        if self.group_edit.data.can_restrict_members && supergroup_id != 0 {
            let count = if permissions.unrestrict_boosters {
                permissions.unrestrict_boost_count as i32
            } else {
                0
            };
            let _ = self.group_edit_send(
                format!("group_edit:act:unrestrict:{supergroup_id}"),
                td::set_supergroup_unrestrict_boost_count(supergroup_id, count),
            );
        }
    }

    /// 「谁可以发消息」开关的目标 supergroup：已关联讨论组时改讨论组，否则退回当前群。
    fn group_edit_join_supergroup_id(&self) -> i64 {
        if self.group_edit.linked_supergroup_id != 0 {
            self.group_edit.linked_supergroup_id
        } else {
            self.group_edit.data.supergroup_id
        }
    }

    fn send_group_edit_join_to_send(&mut self, value: bool) {
        let supergroup_id = self.group_edit_join_supergroup_id();
        if supergroup_id == 0 {
            return;
        }
        let chat_id = self.group_edit.data.chat_id;
        let _ = self.group_edit_send(
            format!("group_edit:act:join_to_send:{chat_id}:{}", bool_key(value)),
            td::toggle_supergroup_join_to_send_messages(supergroup_id, value),
        );
        // 关掉「只有成员可以发送」时，顺手把「需要管理员批准」也关掉。
        if !value && self.group_edit.data.join_by_request {
            let _ = self.group_edit_send(
                format!("group_edit:act:join_by_request_cascade:{chat_id}"),
                td::toggle_supergroup_join_by_request(supergroup_id, false, 0, false),
            );
        }
    }

    fn send_group_edit_join_by_request(&mut self, value: bool) {
        let supergroup_id = self.group_edit_join_supergroup_id();
        if supergroup_id == 0 {
            return;
        }
        let chat_id = self.group_edit.data.chat_id;
        let _ = self.group_edit_send(
            format!(
                "group_edit:act:join_by_request:{chat_id}:{}",
                bool_key(value)
            ),
            td::toggle_supergroup_join_by_request(supergroup_id, value, 0, false),
        );
    }

    /// 关联讨论组：先 getChat(target) 看是否基本群（需要先升级），再打开历史、setChatDiscussionGroup。
    fn start_group_edit_link(&mut self, target_chat_id: i64) {
        let chat_id = self.group_edit.data.chat_id;
        self.group_edit.link_target_chat_id = target_chat_id;
        self.group_edit.link_target_supergroup_id = 0;
        let _ = self.group_edit_send(
            format!("group_edit:act:link_target:{chat_id}:{target_chat_id}"),
            td::get_chat(target_chat_id),
        );
    }

    /// setChatDiscussionGroup 前：目标 supergroup 打开「新成员可见历史」，再按 表达式选择 chat_id。
    fn send_group_edit_link_requests(&mut self, discussion_chat_id: i64) {
        let chat_id = self.group_edit.data.chat_id;
        let is_channel = self.group_edit.data.kind.is_channel();
        let target_chat_id = self.group_edit.link_target_chat_id;
        let channel_or_group_supergroup_id = if is_channel {
            self.group_edit.data.supergroup_id
        } else {
            self.group_edit.link_target_supergroup_id
        };
        if channel_or_group_supergroup_id != 0 {
            let _ = self.group_edit_send(
                format!("group_edit:act:link_history:{chat_id}"),
                td::toggle_supergroup_is_all_history_available(
                    channel_or_group_supergroup_id,
                    true,
                ),
            );
        }
        let link_chat_id = if is_channel { chat_id } else { target_chat_id };
        let _ = self.group_edit_send(
            format!("group_edit:act:link:{chat_id}"),
            td::set_chat_discussion_group(link_chat_id, discussion_chat_id),
        );
    }

    /// 取消关联：频道用自身 chat id、群组用关联频道 chat id。
    fn send_group_edit_unlink(&mut self) {
        let data = &self.group_edit.data;
        let target_chat_id = if data.kind.is_channel() || data.linked_chat_id == 0 {
            data.chat_id
        } else {
            data.linked_chat_id
        };
        let key_chat_id = data.chat_id;
        let _ = self.group_edit_send(
            format!("group_edit:act:unlink:{key_chat_id}"),
            td::set_chat_discussion_group(target_chat_id, 0),
        );
    }

    /// 话题开关的保存（升级回包后使用，参数取页面草稿；:126-132）。
    fn send_group_edit_topics_toggle(&mut self) {
        let supergroup_id = self.group_edit.data.supergroup_id;
        if supergroup_id == 0 {
            return;
        }
        let chat_id = self.group_edit.data.chat_id;
        let layout = TopicsLayout::from_index(self.group_edit.state.topics_layout);
        let sidebar = layout == TopicsLayout::Sidebar;
        let tabs = layout == TopicsLayout::Tabs;
        let _ = self.group_edit_send(
            format!("group_edit:act:forum:{chat_id}"),
            td::toggle_supergroup_is_forum(supergroup_id, true, tabs, sidebar),
        );
    }

    /// 群组类型页保存的后半段：
    /// setSupergroupUsername →（非频道）joinToSend/joinByRequest（受保护内容由开关的
    /// SetProtectedContent 动作单独提交，不在保存尾巴里重复发）。
    fn send_group_edit_type_tail(&mut self, supergroup_id: i64) {
        let chat_id = self.group_edit.data.chat_id;
        let public = self.group_edit.state.is_public;
        let username = if public {
            self.group_edit
                .state
                .username
                .trim()
                .trim_start_matches('@')
                .to_owned()
        } else {
            String::new()
        };
        let _ = self.group_edit_send(
            format!("group_edit:act:username:{chat_id}"),
            td::set_supergroup_username(supergroup_id, username),
        );
        if !self.group_edit.data.kind.is_channel() {
            let join_to_send = self.group_edit.data.joined_to_send_messages;
            let join_by_request = self.group_edit.data.join_by_request;
            let _ = self.group_edit_send(
                format!("group_edit:act:type_join_to_send:{chat_id}"),
                td::toggle_supergroup_join_to_send_messages(supergroup_id, join_to_send),
            );
            let _ = self.group_edit_send(
                format!("group_edit:act:type_join_by_request:{chat_id}"),
                td::toggle_supergroup_join_by_request(supergroup_id, join_by_request, 0, false),
            );
        }
    }

    /// 头像编辑：打开文件选择器，选完走 setChatPhoto（与设置页编辑资料头像同一条路径）。
    /// Android 结果由 App 轮询后调 [Self::group_edit_apply_photo] 落地。
    fn pick_group_edit_photo(&mut self) {
        if !self.group_edit.data.can_change_info {
            crate::ui::components::toast::warning(crate::i18n::tr_owned(
                "own.profile.no_permission_to_edit",
            ));
            return;
        }
        let dialog = crate::filedlg::FileDialog::new(crate::filedlg::PickPurpose::GroupEditPhoto)
            .add_filter("Image", &["jpg", "jpeg", "png", "webp"])
            .pick_file();
        if let crate::filedlg::PickFile::Picked(path) = dialog {
            self.group_edit_apply_photo(path);
        }
    }

    /// 群组 / 频道头像选好后的落地：二次校验编辑权限后发 setChatPhoto（AGENTS.md V1）。
    pub(crate) fn group_edit_apply_photo(&mut self, path: std::path::PathBuf) {
        let chat_id = self.group_edit.data.chat_id;
        if !self.group_edit.data.can_change_info {
            crate::ui::components::toast::warning(crate::i18n::tr_owned(
                "own.profile.no_permission_to_edit",
            ));
            return;
        }
        let request = td::set_chat_photo(chat_id).photo(td::InputChatPhoto::inputChatPhotoStatic {
            photo: td::InputFile::inputFileLocal {
                path: path.display().to_string(),
            },
        });
        let _ = self.group_edit_send(format!("group_edit:act:photo:{chat_id}"), request);
    }

    /// 群组类型保存：公开先 checkChatUsername；基本群公开时
    /// 升级为超级群；通过后 setSupergroupUsername →（非频道）join 规则 → toggleChatHasProtectedContent。
    fn save_group_edit_type(&mut self, public: bool, username: String) {
        let chat_id = self.group_edit.data.chat_id;
        let username = username.trim().trim_start_matches('@').to_owned();
        self.group_edit.state.is_public = public;
        self.group_edit.state.username = username.clone();
        if self.group_edit.data.kind.is_basic_group() {
            if !public {
                // 私密基本群：不升级、不设用户名；受保护内容由开关的
                // SetProtectedContent 动作单独提交。
                return;
            }
            if username.is_empty() {
                crate::ui::components::toast::error(crate::i18n::tr_owned(
                    "own.profile.public_link_requires_a_username",
                ));
                return;
            }
            // 基本群也能公开：先 checkChatUsername(chat_id)，通过后再升级。
            let _ = self.group_edit_send(
                format!("group_edit:act:check_username:{chat_id}"),
                td::check_chat_username(chat_id, username),
            );
            return;
        }
        let supergroup_id = self.group_edit.data.supergroup_id;
        if supergroup_id == 0 {
            crate::ui::components::toast::warning(crate::i18n::tr_owned(
                "own.profile.group_info_is_still_loading_please_try_again_later",
            ));
            return;
        }
        if !public {
            // 转为私密：直接 setSupergroupUsername('') + 尾巴请求。
            self.send_group_edit_type_tail(supergroup_id);
            return;
        }
        if username.is_empty() {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.profile.public_link_requires_a_username",
            ));
            return;
        }
        // 保存前总会再 check 一次（checkState!=='ok' 时）；这里统一 check，不再按「同名」短路。
        let _ = self.group_edit_send(
            format!("group_edit:act:check_username:{chat_id}"),
            td::check_chat_username(chat_id, username),
        );
    }

    /// 新建讨论组：createNewSupergroupChat → toggleSupergroupIsAllHistoryAvailable(true)
    /// → setChatDiscussionGroup。
    fn create_group_edit_discussion(&mut self) {
        let chat_id = self.group_edit.data.chat_id;
        if self.group_edit.data.kind.is_basic_group() {
            crate::ui::components::toast::warning(crate::i18n::tr_owned(
                "own.profile.only_channels_can_have_a_discussion_group",
            ));
            return;
        }
        // 用当前群标题做讨论组名。
        let title = self.group_edit.data.title.clone();
        let _ = self.group_edit_send(
            format!("group_edit:act:new_discussion:{chat_id}"),
            td::create_new_supergroup_chat(title, false, false, String::new(), 0, false),
        );
    }

    fn retry_group_edit(&mut self) {
        let chat_id = self.group_edit.data.chat_id;
        self.group_edit.pending.clear();
        self.group_edit.requested.clear();
        self.group_edit.loaded_applied = false;
        self.group_edit.invite_links_page = 0;
        self.group_edit.invite_offset_date = 0;
        self.group_edit.invite_offset_link.clear();
        self.group_edit.members_contacts.clear();
        self.group_edit.members_bots.clear();
        self.group_edit.members_recent.clear();
        self.group_edit.data.load_error = None;
        self.group_edit.data.loading = true;
        self.request_group_edit_details(chat_id);
    }

    /// 助推页「分享 / 复制链接」：链接已在 → 直接写剪贴板；没有 → 先 getChatBoostLink。
    ///
    /// boost_url（chatBoostStatus）对非管理员为空，所以这里以 getChatBoostLink 为准，
    /// 拿不到链接时按 V3 给出可见失败。
    fn copy_group_edit_boost_link(&mut self, ctx: &egui::Context) {
        let chat_id = self.group_edit.data.chat_id;
        if !self.group_edit.data.boost_link.is_empty() {
            ctx.copy_text(self.group_edit.data.boost_link.clone());
            crate::ui::components::toast::success(crate::i18n::tr_owned(
                "own.common.boost_link_copied_to_clipboard",
            ));
            return;
        }
        if self.group_edit.data.boost_link_loading {
            return;
        }
        if self.group_edit_send(
            format!("group_edit:act:boost_link:{chat_id}"),
            td::get_chat_boost_link(chat_id),
        ) {
            self.group_edit.data.boost_link_loading = true;
            // 拿到链接后自动复制：否则用户点「获取链接」只看到字符串变了，还得再点一次。
            self.group_edit.boost_link_copy_pending = true;
        }
    }

    /// 助推者「加载更多」：按上次回包的 next_offset 再要一页（追加，不清空）。
    fn load_more_group_edit_boosters(&mut self) {
        let chat_id = self.group_edit.data.chat_id;
        let offset = self.group_edit.data.boosters_next_offset.clone();
        if offset.is_empty() || self.group_edit.data.boosters_loading {
            return;
        }
        if self.group_edit_send(
            format!("group_edit:boosters_more:{chat_id}"),
            td::get_chat_boosts(chat_id, false, offset, 20),
        ) {
            self.group_edit.data.boosters_loading = true;
        }
    }

    /// 「用我的助推位助推」：先查可用助推位，回包里再发 boostChat。
    ///
    /// 非 Premium 不给这个入口，这里是第二层防御（V1）：直达动作也拒绝并提示。
    fn boost_group_edit_chat(&mut self) {
        let chat_id = self.group_edit.data.chat_id;
        if !self.group_edit.data.is_premium {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.common.only_telegram_premium_subscribers_can_boost_groups_channels",
            ));
            eprintln!("[group_edit] 拒绝助推 chat_id={chat_id}（非 Premium）");
            return;
        }
        if self.group_edit.data.boost_applied {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.common.you_have_already_boosted_this_group_channel",
            ));
            return;
        }
        // 每次点都重新查一次助推位（可能刚在别的群用掉），不做一次性去重。
        let _ = self.group_edit_send(
            format!("group_edit:act:boost_chat:{chat_id}"),
            td::get_available_chat_boost_slots(),
        );
    }

    /// group_edit:* 请求超时：收敛加载态，否则页面永久停在「加载中」
    /// （pump_queue 只在有对应 key 分支时才会走到这里）。
    pub(super) fn group_edit_request_timeout(&mut self, key: &str) {
        if key.contains("group_edit:load:members_page:") {
            self.group_edit.pending.remove(key);
            self.group_edit.data.loading = !self.group_edit.pending.is_empty();
            self.group_edit.data.members_loading = false;
            self.group_edit.data.members_error = true;
            self.group_edit.data.members_exhausted = true;
            crate::ui::components::toast::error(crate::i18n::tr_owned("own.common.failed_to_load"));
            eprintln!("[tdlib] 编辑页成员列表请求超时 ({key})");
            return;
        }
        if key.starts_with("group_edit:load:") {
            // 与 handle_group_edit_response_error 同口径：清 pending，必要时显示错误行。
            self.group_edit.pending.remove(key);
            self.group_edit.data.loading = !self.group_edit.pending.is_empty();
            eprintln!("[tdlib] 编辑页请求超时 ({key})");
            return;
        }
        if key.starts_with("group_edit:act:boost_link:") {
            self.group_edit.data.boost_link_loading = false;
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.common.failed_to_get_boost_link",
            ));
            return;
        }
        if key.starts_with("group_edit:boosters_more:")
            || key.starts_with("group_edit:load:boosts:")
        {
            self.group_edit.data.boosters_loading = false;
            crate::ui::components::toast::error(crate::i18n::tr_owned("own.common.failed_to_load"));
            return;
        }
        if key.starts_with("group_edit:act:boost_chat:") {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.common.no_available_boost_slots_your_premium_boost_slots_have_already_b",
            ));
            return;
        }
        if key.starts_with("group_edit:more_events:") {
            self.group_edit.events_loading = false;
            self.group_edit.state.events_loading = false;
            crate::ui::components::toast::error(crate::i18n::tr_owned("own.common.failed_to_load"));
            return;
        }
        if key.contains(":act:admin_rights:") {
            if self.group_edit.state.page == GroupEditPage::AdminRights {
                self.request_group_edit_page_change(
                    GroupEditPage::Admins,
                    crate::ui::layout::page_transition::Direction::Back,
                    |app| app.group_edit.state.admin_edit = None,
                );
            } else {
                self.group_edit.state.admin_edit = None;
            }
        }
        // 其它动作请求超时与错误同口径：toast 原始超时文案。
        crate::ui::components::toast::error(crate::i18n::tr_owned("own.common.save_failed"));
        eprintln!("[tdlib] 编辑页动作超时 ({key})");
    }

    /// 成员 / 管理员 / 黑名单 / 助推者 / 管理员弹窗共用的用户资料刷新
    /// （姓名、强调色与头像随时可能随 updateUser 到达）。
    fn refresh_group_edit_member_names(&mut self) {
        // 近期操作文案引用到的用户资料到齐后，用原始事件重建整条时间线（名字 / 头像 / 文案一起刷新）。
        if !self.group_edit.event_pending_users.is_empty() {
            let before = self.group_edit.event_pending_users.len();
            let users = &self.users;
            self.group_edit
                .event_pending_users
                .retain(|id| !users.contains_key(id));
            if self.group_edit.event_pending_users.len() != before {
                let raw = std::mem::take(&mut self.group_edit.event_raw);
                let channel = self.group_edit.data.kind.is_channel();
                let title = self.group_edit.data.title.clone();
                let rows =
                    group_edit_event_rows_from_raw(&raw, &self.users, &self.chats, channel, &title);
                self.group_edit.event_raw = raw;
                if !rows.is_empty() {
                    self.group_edit.data.event_log = rows;
                }
            }
        }
        // 列表 / 弹窗里出现但 users 表还没缓存的用户（TDLib 的成员列表只给 user_id，
        // 助推者与事件操作者同样只有 id）：补拉 getUser，回包后由本函数刷新头像与姓名。
        let mut missing_users: Vec<i64> = Vec::new();
        {
            let data = &self.group_edit.data;
            let mut want = |id: i64| {
                if id > 0 && !self.users.contains_key(&id) && !missing_users.contains(&id) {
                    missing_users.push(id);
                }
            };
            for row in data
                .members
                .iter()
                .chain(data.admins.iter())
                .chain(data.restricted_members.iter())
                .chain(data.banned.iter())
            {
                want(row.id);
            }
            for person in data
                .top_senders
                .iter()
                .chain(data.top_administrators.iter())
                .chain(data.top_inviters.iter())
            {
                want(person.user_id);
            }
            for row in &data.boosters {
                want(row.user_id);
            }
            for row in &data.event_log {
                want(row.sender_user_id);
            }
            if let Some(draft) = self.group_edit.state.admin_edit.as_ref() {
                want(draft.user_id);
            }
        }
        for id in missing_users {
            self.request_user(id, "group_edit");
        }
        if !self.users.is_empty() {
            let users = &self.users;
            let data = &mut self.group_edit.data;
            let fix = |rows: &mut [GroupMemberRow]| {
                for row in rows.iter_mut() {
                    let Some(info) = users.get(&row.id) else {
                        continue;
                    };
                    let photo = if info.deleted {
                        None
                    } else {
                        info.photo.as_ref()
                    };
                    if row.photo.as_ref() != photo {
                        // 行快照跨帧持有，仅在用户表头像变化时复制（H11：跨帧拥有数据）。
                        row.photo = photo.cloned();
                    }
                    let name = info.display();
                    if !name.is_empty() && row.name != name {
                        row.name = name;
                        row.accent = theme::avatar_color_index(&row.name) as u8;
                    }
                }
            };
            fix(&mut data.members);
            fix(&mut data.admins);
            fix(&mut data.restricted_members);
            fix(&mut data.banned);
            let fix_people = |rows: &mut [pe::GroupStatPerson]| {
                for row in rows.iter_mut() {
                    let Some(info) = users.get(&row.user_id) else {
                        continue;
                    };
                    let photo = if info.deleted {
                        None
                    } else {
                        info.photo.as_ref()
                    };
                    if row.photo.as_ref() != photo {
                        row.photo = photo.cloned();
                    }
                    let name = info.display();
                    if !name.is_empty() && row.name != name {
                        row.name = name;
                        row.accent = theme::avatar_color_index(&row.name) as u8;
                    }
                }
            };
            fix_people(&mut data.top_senders);
            fix_people(&mut data.top_administrators);
            fix_people(&mut data.top_inviters);
            for row in data.boosters.iter_mut() {
                let Some(info) = users.get(&row.user_id) else {
                    continue;
                };
                let photo = if info.deleted {
                    None
                } else {
                    info.photo.as_ref()
                };
                if row.photo.as_ref() != photo {
                    // 行快照跨帧持有，仅在用户表头像变化时复制（H11：跨帧拥有数据）。
                    row.photo = photo.cloned();
                }
                let name = info.display();
                if !name.is_empty() && row.name != name {
                    row.name = name;
                    row.accent = theme::avatar_color_index(&row.name) as u8;
                }
            }
        }
        // 管理员权限弹窗的头像 / 姓名也跟随 users 表刷新（弹窗打开时 updateUser 仍可能到达）。
        if !self.users.is_empty() {
            if let Some(draft) = self.group_edit.state.admin_edit.as_mut() {
                if let Some(info) = self.users.get(&draft.user_id) {
                    let name = info.display();
                    if !name.is_empty() && draft.name != name {
                        draft.name = name;
                    }
                    if let Some(username) = info.username.as_deref() {
                        draft.username = username.to_string();
                    }
                    draft.is_bot = info.is_bot;
                    let photo = if info.deleted {
                        None
                    } else {
                        info.photo.as_ref()
                    };
                    if draft.photo.as_ref() != photo {
                        // 弹窗草稿跨帧存活，头像变更时同步一份快照（H11：跨帧拥有数据）。
                        draft.photo = photo.cloned();
                    }
                }
            }
            if let Some(draft) = self.group_edit.state.restricted_edit.as_mut() {
                if let Some(info) = self.users.get(&draft.user_id) {
                    let name = info.display();
                    if !name.is_empty() && draft.name != name {
                        draft.name = name;
                    }
                    if let Some(username) = info.username.as_deref() {
                        draft.username = username.to_string();
                    }
                    let photo = if info.deleted {
                        None
                    } else {
                        info.photo.as_ref()
                    };
                    if draft.photo.as_ref() != photo {
                        draft.photo = photo.cloned();
                    }
                }
            }
        }
        // 关联讨论组与候选群头像来自会话表（getChat / updateChat 更新后同步）。
        if !self.chats.is_empty() {
            let chats = &self.chats;
            let linked_id = self.group_edit.data.linked_chat_id;
            if linked_id != 0 {
                if let Some(item) = chats.get(linked_id) {
                    let data = &mut self.group_edit.data;
                    if !item.title.is_empty() && data.linked_chat_title != item.title {
                        // 行快照跨帧持有，仅在标题变化时复制（H11：跨帧拥有数据）。
                        data.linked_chat_title = item.title.clone();
                    }
                    if data.linked_chat_photo != item.photo {
                        // 快照跨帧持有，仅在头像变化时复制（H11：跨帧拥有数据）。
                        data.linked_chat_photo = item.photo.clone();
                    }
                }
            }
            for candidate in self.group_edit.data.linked_candidates.iter_mut() {
                let Some(item) = chats.get(candidate.id) else {
                    continue;
                };
                if candidate.accent != item.accent {
                    candidate.accent = item.accent;
                }
                if candidate.photo != item.photo {
                    // 候选行快照跨帧持有；会话头像变化时复制一份新值（H11：跨帧拥有数据）。
                    candidate.photo = item.photo.clone();
                }
                if !item.title.is_empty() && candidate.title != item.title {
                    candidate.title = item.title.clone();
                }
            }
        }
    }

    // ── TDLib 回包分流 ──────────────────────────────────────

    /// group_edit:* 回包：返回 true 表示已消费（updates 不再走通用分支）。
    pub(super) fn handle_group_edit_response(
        &mut self,
        kind: &str,
        extra: &str,
        update: &Value,
    ) -> bool {
        if !extra.starts_with("group_edit:") {
            return false;
        }
        if !self.group_edit.open {
            return true;
        }
        match kind {
            "chat" => self.handle_group_edit_chat(extra, update),
            "supergroup" => self.handle_group_edit_supergroup(extra, update),
            "supergroupFullInfo" => self.handle_group_edit_supergroup_full(update),
            "basicGroupFullInfo" => self.handle_group_edit_basic_full(update),
            "chatAdministrators" => self.handle_group_edit_admins(update),
            "chatMembers" => self.handle_group_edit_members(extra, update),
            // getChatMember：打开「管理员权限」弹窗前拉当前 rights。
            "chatMember" => self.handle_group_edit_member_single(extra, update),
            "chatInviteLinks" => self.handle_group_edit_invite_links(extra, update),
            "chatInviteLink" => self.handle_group_edit_invite_link(extra, update),
            "chatEvents" => self.handle_group_edit_events(extra, update),
            "chatStatisticsChannel" | "chatStatisticsSupergroup" => {
                let chat_id = self.group_edit.data.chat_id;
                let requests = {
                    let data = &mut self.group_edit.data;
                    let users = &self.users;
                    group_edit_apply_stats(data, update, users)
                };
                // 图表本身是异步的：拿到 token 后补发 getStatisticalGraph（x=0 取整段）。
                for (key, token) in requests {
                    let _ = self.group_edit_send(
                        format!("group_edit:graph:{chat_id}:{key}"),
                        td::get_statistical_graph(chat_id, token, 0),
                    );
                }
            }
            "statisticalGraphData" | "statisticalGraphError" => {
                if let Some(key) = extra.rsplit(':').next() {
                    group_edit_apply_graph(&mut self.group_edit.data, key, update);
                }
            }
            "chatBoostStatus" => {
                let data = &mut self.group_edit.data;
                group_edit_apply_boost(data, update);
            }
            "chatBoostFeatures" => {
                let data = &mut self.group_edit.data;
                group_edit_apply_boost_features(data, update);
            }
            "chatBoosts" | "foundChatBoosts" => {
                // :load:boosts: 是第一页（整体替换）；:boosters_more: 是「加载更多」（追加）。
                let append = extra.contains(":boosters_more:");
                let data = &mut self.group_edit.data;
                group_edit_apply_boosters(data, update, append);
            }
            "chatBoostLink" => {
                let data = &mut self.group_edit.data;
                group_edit_apply_boost_link(data, update);
            }
            "chatBoostSlots" => {
                // getAvailableChatBoostSlots 回包：记下剩余空位；若这次是「助推」动作，
                // 立刻用第一个空位发 boostChat（单 slot）。
                let slot_id = if extra.contains(":act:boost_chat:") {
                    group_edit_first_free_slot(update)
                } else {
                    None
                };
                let chat_id = self.group_edit.data.chat_id;
                {
                    let data = &mut self.group_edit.data;
                    group_edit_apply_boost_slots(data, update);
                }
                match slot_id {
                    Some(slot_id) => {
                        let _ = self.group_edit_send(
                            format!("group_edit:act:boost_slot:{chat_id}"),
                            td::boost_chat(chat_id, vec![slot_id]),
                        );
                    }
                    None => {
                        crate::ui::components::toast::error(crate::i18n::tr_owned(
                            "own.common.no_available_boost_slots_your_premium_boost_slots_have_already_b",
                        ));
                        eprintln!("[group_edit] 无可用助推位 chat_id={chat_id}");
                    }
                }
            }
            "chats" => self.handle_group_edit_suitable_chats(update),
            "checkChatUsernameResult" => self.handle_group_edit_username_result(update),
            "optionValueInteger" => {
                // getOption('about_length_max') 回包。
                if extra.contains("group_edit:load:about_max:") {
                    if let Some(value) = crate::store::models::int_field(update, "value") {
                        self.group_edit.data.about_max = value.max(1) as usize;
                    }
                }
            }
            "ok" => self.note_group_edit_action_ok(extra),
            _ => {}
        }
        // 必须先把回包字段写进 data 再收敛加载态：load_done 在最后一个 pending
        // 归零时会 apply_loaded 把整份 data 快照进草稿。先调用会把最后一个回包
        // 的字段落在快照之外，什么都没改也会被 page_dirty 判成有未保存更改。
        if extra.starts_with("group_edit:load:") {
            self.group_edit_load_done(extra);
        }
        true
    }

    fn handle_group_edit_chat(&mut self, extra: &str, update: &Value) {
        if extra.contains(":act:new_discussion:") {
            // createNewSupergroupChat 回包：先打开新群历史，再关联。
            let Some(item) = crate::store::models::chat_from_json(update) else {
                return;
            };
            let Some(supergroup_id) = item.supergroup_id else {
                return;
            };
            let chat_id = self.group_edit.data.chat_id;
            if self.group_edit.data.kind.is_channel() {
                let _ = self.group_edit_send(
                    format!("group_edit:act:new_discussion_history:{chat_id}"),
                    td::toggle_supergroup_is_all_history_available(supergroup_id, true),
                );
                let _ = self.group_edit_send(
                    format!("group_edit:act:link_new:{chat_id}:{}", item.id),
                    td::set_chat_discussion_group(chat_id, item.id),
                );
            } else {
                let _ = self.group_edit_send(
                    format!("group_edit:act:new_discussion_history:{chat_id}"),
                    td::toggle_supergroup_is_all_history_available(supergroup_id, true),
                );
                let _ = self.group_edit_send(
                    format!("group_edit:act:link_new:{chat_id}:{}", item.id),
                    td::set_chat_discussion_group(item.id, item.id),
                );
            }
            return;
        }
        // 主编辑页保存时基本群升级：升级成功后对新的 supergroup
        // 提交 historyVisible，目标值编码在 key 尾段（见 group_edit_save_history_requests）。
        if extra.contains(":act:upgrade:") {
            let (applied, supergroup_id, chat_id) = {
                let data = &mut self.group_edit.data;
                let applied = group_edit_apply_chat(data, update);
                (applied, data.supergroup_id, data.chat_id)
            };
            if !applied || supergroup_id == 0 {
                return;
            }
            let history_visible =
                key_upgrade_history(extra).unwrap_or(self.group_edit.state.history_visible);
            self.group_edit.state.history_visible = history_visible;
            let _ = self.group_edit_send(
                format!("group_edit:act:history:{chat_id}"),
                td::toggle_supergroup_is_all_history_available(supergroup_id, history_visible),
            );
            self.request_group_edit_supergroup(supergroup_id);
            return;
        }
        // 类型页公开基本群升级：升级后再设用户名 + 尾巴请求。
        if extra.contains(":act:upgrade_type:") {
            let applied = group_edit_apply_chat(&mut self.group_edit.data, update);
            if !applied {
                return;
            }
            let supergroup_id = self.group_edit.data.supergroup_id;
            if supergroup_id == 0 {
                return;
            }
            self.send_group_edit_type_tail(supergroup_id);
            return;
        }
        // 话题页开话题前升级基本群。
        if extra.contains(":act:upgrade_topics:") {
            let applied = group_edit_apply_chat(&mut self.group_edit.data, update);
            if !applied {
                return;
            }
            self.send_group_edit_topics_toggle();
            return;
        }
        // 关联讨论组：先 getChat(目标) 判断类型。
        if extra.contains(":act:link_target:") {
            let Some(item) = crate::store::models::chat_from_json(update) else {
                return;
            };
            self.group_edit.link_target_supergroup_id = item.supergroup_id.unwrap_or(0);
            if item.kind == ChatKind::Group && item.supergroup_id.is_none() {
                let chat_id = self.group_edit.data.chat_id;
                let _ = self.group_edit_send(
                    format!("group_edit:act:link_upgrade:{chat_id}:{}", item.id),
                    td::upgrade_basic_group_chat_to_supergroup_chat(item.id),
                );
                return;
            }
            self.send_group_edit_link_requests(item.id);
            return;
        }
        // 讨论组是基本群：升级后继续关联。
        if extra.contains(":act:link_upgrade:") {
            let Some(item) = crate::store::models::chat_from_json(update) else {
                return;
            };
            self.group_edit.link_target_supergroup_id = item.supergroup_id.unwrap_or(0);
            self.send_group_edit_link_requests(item.id);
            return;
        }
        if extra.contains("group_edit:load:dm_chat:") {
            let Some(item) = crate::store::models::chat_from_json(update) else {
                return;
            };
            if let Some(supergroup_id) = item.supergroup_id {
                if self.group_edit_once(format!("dm_sg:{supergroup_id}")) {
                    let _ = self.group_edit_load(
                        format!("group_edit:load:dm_sg:{supergroup_id}"),
                        td::get_supergroup(supergroup_id),
                    );
                }
            }
            return;
        }
        if extra.contains("group_edit:load:candidate_chat:") {
            if let Some(item) = crate::store::models::chat_from_json(update) {
                let choice = GroupChatChoice {
                    id: item.id,
                    accent: theme::avatar_color_index(&item.title) as u8,
                    photo: item.photo.clone(),
                    title: item.title,
                };
                let data = &mut self.group_edit.data;
                if !data.linked_candidates.iter().any(|row| row.id == choice.id) {
                    data.linked_candidates.push(choice);
                }
            }
            return;
        }
        if extra.contains("group_edit:load:linked_chat:") {
            if let Some(item) = crate::store::models::chat_from_json(update) {
                if !item.title.is_empty() {
                    self.group_edit.data.linked_chat_title = item.title;
                }
                self.group_edit.data.linked_chat_photo = item.photo.clone();
                // 关联 chat 若是超级群，还要读它的 join 规则。
                if let Some(supergroup_id) = item.supergroup_id {
                    self.group_edit.linked_supergroup_id = supergroup_id;
                    if self.group_edit_once(format!("linked_sg:{supergroup_id}")) {
                        let _ = self.group_edit_load(
                            format!("group_edit:load:linked_sg:{supergroup_id}"),
                            td::get_supergroup(supergroup_id),
                        );
                    }
                }
            }
            return;
        }
        // chat.permissions 原始 JSON：保存默认权限时保留本页没改的管理位（见 send_group_edit_permissions）。
        if let Some(permissions) = update.get("permissions") {
            self.group_edit.base_permissions = Some(permissions.clone());
        }
        let (applied, supergroup_id, basic_group_id, chat_id) = {
            let data = &mut self.group_edit.data;
            let applied = group_edit_apply_chat(data, update);
            (
                applied,
                data.supergroup_id,
                data.basic_group_id,
                data.chat_id,
            )
        };
        if !applied {
            return;
        }
        // getChat 回来才知道 supergroup / basicgroup id：补发 full info。
        let can_manage = {
            let data = &self.group_edit.data;
            data.can_change_info || data.is_creator
        };
        let can_invite = self.group_edit.data.can_invite_users;
        if supergroup_id != 0 {
            self.request_group_edit_supergroup(supergroup_id);
            if can_manage {
                self.request_group_edit_boost(chat_id);
            }
        }
        if can_manage || can_invite {
            let creator_user_id = self.group_edit_creator_user_id();
            let _ = self.group_edit_load(
                format!("group_edit:load:links_count:{chat_id}"),
                td::get_chat_invite_links(chat_id, creator_user_id, false, 0, String::new(), 1),
            );
        }
        if basic_group_id != 0 {
            self.request_group_edit_basic_full(basic_group_id);
        }
    }

    fn handle_group_edit_supergroup(&mut self, extra: &str, update: &Value) {
        if extra.contains("group_edit:load:dm_sg:") {
            let before = self.group_edit.data.direct_messages_star_count;
            group_edit_apply_dm_supergroup(&mut self.group_edit.data, update);
            let after = self.group_edit.data.direct_messages_star_count;
            if after != before && self.group_edit.state.dm_stars == before {
                // 草稿还没改过私信价格：跟随回包刷新，别让加载结果被当成用户修改。
                self.group_edit.state.dm_stars = after;
            }
            return;
        }
        if extra.contains("group_edit:load:linked_sg:") {
            // 关联 chat 的 join 规则。
            if let Some(value) = json_bool(update, "join_to_send_messages") {
                self.group_edit.data.joined_to_send_messages = value;
            }
            if let Some(value) = json_bool(update, "join_by_request") {
                self.group_edit.data.join_by_request = value;
            }
            return;
        }
        // 依赖请求（黑名单 / 操作日志 / 邀请链接）都在进入对应二级页时再发（各子页 reload）。
        let data = &mut self.group_edit.data;
        group_edit_apply_supergroup(data, update);
    }

    fn handle_group_edit_supergroup_full(&mut self, update: &Value) {
        // 统计只在进入统计页时请求，打开编辑页不预取。
        let (linked_chat_id, dm_chat_id) = {
            let data = &mut self.group_edit.data;
            group_edit_apply_supergroup_full(data, update);
            (data.linked_chat_id, data.direct_messages_chat_id)
        };
        // 关联 chat / 私信群都是二级页的数据（各子页 reload 时才拉），这里只记下 id。
        let _ = (linked_chat_id, dm_chat_id);
        if !self.group_edit.data.invite_link.is_empty() {
            // full info 自带主邀请链接：邀请链接页没数据时也至少有可复制的链接。
            let already = self
                .group_edit
                .data
                .invite_links
                .iter()
                .any(|row| row.invite_link == self.group_edit.data.invite_link);
            if !already {
                let link = self.group_edit.data.invite_link.clone();
                self.group_edit.data.invite_links.push(GroupInviteLinkRow {
                    invite_link: link,
                    is_primary: true,
                    ..Default::default()
                });
            }
        }
    }

    fn handle_group_edit_basic_full(&mut self, update: &Value) {
        let users = &self.users;
        // 基本群管理员 = full.members 里的 creator / administrator。
        let admin_members: Vec<Value> = json_array(update, "members")
            .iter()
            .filter(|member| {
                let Some(status) = member.get("status") else {
                    return false;
                };
                matches!(
                    json_str(status, "@type"),
                    Some("chatMemberStatusCreator") | Some("chatMemberStatusAdministrator")
                )
            })
            .cloned()
            .collect();
        let self_id = self.self_user_id;
        let admins = group_edit_member_rows(&admin_members, users, self_id.unwrap_or(0));
        let data = &mut self.group_edit.data;
        group_edit_apply_basic_full(data, update, users, self_id);
        if !admins.is_empty() {
            data.admin_count = admins.len() as u32;
            data.admins = admins;
        }
        // 基本群没有 getSupergroupMembers：full.members 是完整成员表，直接作为成员页。
        data.members_exhausted = true;
        data.members_loading = false;
        data.members_error = false;
    }

    fn handle_group_edit_admins(&mut self, update: &Value) {
        let users = &self.users;
        let rows = group_edit_admin_rows(update, users, self.self_user_id.unwrap_or(0));
        let count = rows.len() as u32;
        let data = &mut self.group_edit.data;
        if !rows.is_empty() {
            data.admins = rows;
            data.admin_count = count;
        }
    }

    fn handle_group_edit_members(&mut self, extra: &str, update: &Value) {
        let users = &self.users;
        let rows = group_edit_member_rows_from_reply(update, users, self.self_user_id.unwrap_or(0));
        let total = update
            .get("total_count")
            .and_then(Value::as_i64)
            .unwrap_or(rows.len() as i64)
            .max(0) as u32;
        if extra.contains(":load:restricted:") {
            let data = &mut self.group_edit.data;
            data.restricted_count = total;
            data.restricted_members = rows;
            return;
        }
        if extra.contains(":load:banned:") {
            let data = &mut self.group_edit.data;
            data.banned_count = total;
            data.banned = rows;
            return;
        }
        if extra.contains(":load:admins:") {
            if !rows.is_empty() {
                let data = &mut self.group_edit.data;
                data.admin_count = rows.len() as u32;
                data.admins = rows;
            }
            return;
        }
        let contacts = extra.contains(":load:members_contacts:");
        let bots = extra.contains(":load:members_bots:");
        let page = extra.contains(":load:members_page:");
        let recent = extra.contains(":load:members_recent:");
        if contacts || bots || recent {
            if contacts {
                self.group_edit.members_contacts = rows;
            } else if bots {
                self.group_edit.members_bots = rows;
            } else {
                self.group_edit.members_recent = rows;
            }
            self.merge_group_edit_members();
            return;
        }
        if page {
            let offset = extra
                .rsplit(':')
                .next()
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(0);
            let append = offset > 0;
            let received = rows.len() as u32;
            let data = &mut self.group_edit.data;
            if !append {
                data.members.clear();
                self.group_edit.members_recent.clear();
            }
            for row in rows {
                if !data.members.iter().any(|existing| existing.id == row.id) {
                    data.members.push(row);
                }
            }
            data.member_count = data.member_count.max(total);
            data.members_next_offset = offset.saturating_add(received);
            data.members_exhausted = received == 0 || received < 100;
            data.members_loading = false;
            data.members_error = false;
            self.merge_group_edit_members();
            return;
        }
        // 未识别的成员列表请求：按保守策略只增不减地替换。
        if total > 0 {
            self.group_edit.data.member_count = total;
        }
        let data = &mut self.group_edit.data;
        if data.members.is_empty() || rows.len() > data.members.len() {
            data.members = rows;
        }
    }

    /// 编辑页成员页：把 contacts / bots 与 recent 主分页按 user id 合并去重。
    fn merge_group_edit_members(&mut self) {
        let mut merged: Vec<GroupMemberRow> = Vec::new();
        for row in self
            .group_edit
            .data
            .members
            .iter()
            .chain(self.group_edit.members_contacts.iter())
            .chain(self.group_edit.members_bots.iter())
            .chain(self.group_edit.members_recent.iter())
        {
            if !merged.iter().any(|existing| existing.id == row.id) {
                merged.push(row.clone());
            }
        }
        self.group_edit.data.members = merged;
    }
    fn handle_group_edit_invite_links(&mut self, extra: &str, update: &Value) {
        let total = update
            .get("total_count")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0) as u32;
        if extra.contains("links_count:") {
            // 主编辑页徽标：只读 total_count。
            self.group_edit.data.invite_links_count = total;
            return;
        }
        let raw_len = json_array(update, "invite_links").len();
        let rows = group_edit_invite_rows_from_reply(update);
        if extra.contains("revoked_links:") {
            let mut rows = rows;
            for row in &mut rows {
                row.is_revoked = true;
                row.is_primary = false;
            }
            self.group_edit
                .data
                .invite_links
                .retain(|row| !row.is_revoked);
            self.group_edit.data.invite_links.extend(rows);
            return;
        }
        let last = json_array(update, "invite_links").last().map(|item| {
            (
                json_i32(item, "date").unwrap_or(0),
                json_str(item, "invite_link").unwrap_or_default().to_owned(),
            )
        });
        {
            let data = &mut self.group_edit.data;
            let primary = data.invite_link.clone();
            for row in rows {
                let mut row = row;
                row.is_primary = !primary.is_empty() && row.invite_link == primary;
                if data
                    .invite_links
                    .iter()
                    .any(|existing| existing.invite_link == row.invite_link)
                {
                    if let Some(existing) = data
                        .invite_links
                        .iter_mut()
                        .find(|existing| existing.invite_link == row.invite_link)
                    {
                        existing.is_primary = row.is_primary;
                    }
                    continue;
                }
                data.invite_links.push(row);
            }
            data.invite_links_count = total;
            if data.invite_link.is_empty() {
                if let Some(first) = data.invite_links.first() {
                    data.invite_link = first.invite_link.clone();
                }
            }
        }
        // 不足一页 = 没有更多。
        if raw_len < INVITE_LINKS_PAGE_SIZE as usize
            || self.group_edit.invite_links_page + 1 >= INVITE_LINKS_MAX_PAGES
        {
            return;
        }
        let Some((date, link)) = last else {
            return;
        };
        self.group_edit.invite_links_page += 1;
        self.group_edit.invite_offset_date = date;
        self.group_edit.invite_offset_link = link;
        let chat_id = self.group_edit.data.chat_id;
        self.request_group_edit_invite_links_page(chat_id);
    }

    fn handle_group_edit_invite_link(&mut self, extra: &str, update: &Value) {
        let Some(mut row) = group_edit_invite_row_from_json(update) else {
            return;
        };
        let is_edit = extra.contains(":act:edit_link:");
        let is_revoke = extra.contains(":act:revoke_link:");
        if is_revoke {
            row.is_revoked = true;
            row.is_primary = false;
        }
        let data = &mut self.group_edit.data;
        if let Some(existing) = data
            .invite_links
            .iter_mut()
            .find(|existing| existing.invite_link == row.invite_link)
        {
            *existing = row;
        } else {
            data.invite_links.push(row);
        }
        data.invite_links_count = data.invite_links.len() as u32;
        let toast = if is_revoke {
            crate::i18n::tr_owned("own.profile.invite_link_revoked")
        } else if is_edit {
            crate::i18n::tr_owned("own.common.invite_link_updated")
        } else {
            crate::i18n::tr_owned("own.common.invite_link_created")
        };
        crate::ui::components::toast::success(toast);
    }

    fn handle_group_edit_events(&mut self, extra: &str, update: &Value) {
        // 过期回包（筛选 / 搜索已经重载）直接丢弃：否则旧筛选的第一页会覆盖新结果。
        let generation = extra
            .rsplit(':')
            .next()
            .and_then(|value| value.parse::<u64>().ok());
        if generation != Some(self.group_edit.state.event_generation) {
            return;
        }
        let channel = self.group_edit.data.kind.is_channel();
        let chat_title = self.group_edit.data.title.clone();
        let rows = {
            let users = &self.users;
            let chats = &self.chats;
            group_edit_event_rows(update, users, chats, channel, &chat_title)
        };
        let append = extra.contains(":more_events:");
        let incoming: Vec<Value> = update
            .get("events")
            .and_then(Value::as_array)
            .map(|events| events.iter().cloned().collect())
            .unwrap_or_default();
        if append {
            self.group_edit.event_raw.extend(incoming);
        } else {
            self.group_edit.event_raw = incoming;
        }
        let mut referenced = Vec::new();
        for event in update
            .get("events")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            event_collect_user_ids(event, &mut referenced);
        }
        referenced.sort_unstable();
        referenced.dedup();
        let mut request = Vec::new();
        for id in referenced {
            if id > 0
                && !self.users.contains_key(&id)
                && self.group_edit.event_pending_users.insert(id)
            {
                request.push(id);
            }
        }
        for id in request {
            self.request_user(id, "group_edit");
        }
        let count = rows.len();
        if append && count == 0 {
            self.group_edit.events_loading = false;
            self.group_edit.events_has_more = false;
            self.group_edit.state.events_loading = false;
            self.group_edit.state.events_has_more = false;
            return;
        }
        self.group_edit.events_loading = false;
        self.group_edit.state.events_loading = false;
        let mut has_more = count >= 50;
        // TDLib 按新 → 旧返回；时间线按旧 → 新（最新贴底）排列。
        let mut rows = rows;
        rows.reverse();
        if append {
            let existing: std::collections::HashSet<i64> = self
                .group_edit
                .data
                .event_log
                .iter()
                .map(|row| row.id)
                .collect();
            rows.retain(|row| !existing.contains(&row.id));
            if !rows.is_empty() {
                let anchor = self.group_edit.data.event_log.first().map(|row| row.id);
                self.group_edit.state.event_anchor_event_id = anchor;
                rows.append(&mut self.group_edit.data.event_log);
                self.group_edit.data.event_log = rows;
            } else {
                // 旧一页全是已有事件（重复回包）：停掉翻页，避免游标不动时空转。
                has_more = false;
            }
        } else {
            self.group_edit.data.event_log = rows;
            self.group_edit.data.load_error = None;
        }
        self.group_edit.events_has_more = has_more;
        self.group_edit.state.events_has_more = has_more;
        self.group_edit.event_cursor = self
            .group_edit
            .data
            .event_log
            .first()
            .map(|row| row.id)
            .unwrap_or(0);
    }

    fn handle_group_edit_suitable_chats(&mut self, update: &Value) {
        let Some(ids) = update.get("chat_ids").and_then(Value::as_array) else {
            return;
        };
        let current = self.group_edit.data.chat_id;
        let mut choices = Vec::new();
        for id in ids.iter().filter_map(Value::as_i64) {
            if id == current {
                continue;
            }
            let Some(item) = self.chats.get(id) else {
                // 候选群还没进会话表：补一次 getChat，回包再补进候选。
                if self.group_edit_once(format!("candidate_chat:{id}")) {
                    let _ = self.group_edit_load(
                        format!("group_edit:load:candidate_chat:{id}"),
                        td::get_chat(id),
                    );
                }
                continue;
            };
            choices.push(GroupChatChoice {
                id,
                title: item.title.clone(),
                accent: theme::avatar_color_index(&item.title) as u8,
                photo: item.photo.clone(),
            });
        }
        self.group_edit.data.linked_candidates = choices;
    }

    /// checkChatUsername 回包 → 通过则发 setSupergroupUsername，失败按具体原因 toast。
    ///
    /// 入站直接读 JSON 的 `@type`（不再做 typed 反序列化）。
    fn handle_group_edit_username_result(&mut self, update: &Value) {
        let Some(kind) = update.get("@type").and_then(Value::as_str) else {
            return;
        };
        if kind == "checkChatUsernameResultOk" {
            let chat_id = self.group_edit.data.chat_id;
            if self.group_edit.data.kind.is_basic_group() {
                // 公开基本群：先升级成超级群，回包后再设用户名。
                let _ = self.group_edit_send(
                    format!("group_edit:act:upgrade_type:{chat_id}"),
                    td::upgrade_basic_group_chat_to_supergroup_chat(chat_id),
                );
                return;
            }
            let supergroup_id = self.group_edit.data.supergroup_id;
            if supergroup_id == 0 {
                return;
            }
            self.send_group_edit_type_tail(supergroup_id);
            return;
        }
        let reason = match kind {
            "checkChatUsernameResultUsernameInvalid" => {
                crate::i18n::tr_owned("own.profile.invalid_username_format")
            }
            "checkChatUsernameResultUsernameOccupied" => {
                crate::i18n::tr_owned("own.profile.username_is_already_taken")
            }
            "checkChatUsernameResultPublicChatsTooMany" => crate::i18n::tr_owned(
                "own.profile.you_ve_reached_the_maximum_number_of_public_usernames",
            ),
            "checkChatUsernameResultPublicGroupsUnavailable" => {
                crate::i18n::tr_owned("own.profile.this_account_can_t_join_public_groups")
            }
            _ => crate::i18n::tr_owned("own.profile.failed_to_check_the_username"),
        };
        crate::ui::components::toast::error(reason);
    }

    pub(super) fn handle_group_edit_response_error(&mut self, extra: &str, message: &str) {
        if extra.contains(":act:admin_rights:") {
            if self.group_edit.state.page == GroupEditPage::AdminRights {
                self.request_group_edit_page_change(
                    GroupEditPage::Admins,
                    crate::ui::layout::page_transition::Direction::Back,
                    |app| app.group_edit.state.admin_edit = None,
                );
            } else {
                self.group_edit.state.admin_edit = None;
            }
        }
        if extra.starts_with("group_edit:load:events:") {
            let generation = extra
                .rsplit(':')
                .next()
                .and_then(|value| value.parse::<u64>().ok());
            if generation != Some(self.group_edit.state.event_generation) {
                // 旧筛选 / 旧搜索的失败：只清它自己的 pending，不碰当前加载态。
                self.group_edit_load_done(extra);
                return;
            }
        }
        if extra.contains("group_edit:load:members_page:") {
            self.group_edit.pending.remove(extra);
            self.group_edit.data.members_loading = false;
            self.group_edit.data.members_error = true;
            self.group_edit.data.members_exhausted = true;
            crate::ui::components::toast::error(crate::i18n::tr_owned("own.common.failed_to_load"));
            eprintln!("[tdlib] 编辑页成员列表加载失败 ({extra}): {message}");
            return;
        }
        if extra.starts_with("group_edit:more_events:") {
            let generation = extra
                .rsplit(':')
                .next()
                .and_then(|value| value.parse::<u64>().ok());
            if generation != Some(self.group_edit.state.event_generation) {
                return;
            }
            self.group_edit.events_loading = false;
            self.group_edit.events_has_more = false;
            self.group_edit.state.events_loading = false;
            self.group_edit.state.events_has_more = false;
            crate::ui::components::toast::error(message.to_string());
            eprintln!("[tdlib] 加载更多近期操作失败 ({extra}): {message}");
            return;
        }
        if extra.starts_with("group_edit:act:perms:")
            || extra.starts_with("group_edit:act:slow:")
            || extra.starts_with("group_edit:act:paid:")
            || extra.starts_with("group_edit:act:unrestrict:")
        {
            self.note_group_edit_permissions_failed();
        }
        if extra.starts_with("group_edit:act:accent:")
            || extra.starts_with("group_edit:act:profile_accent:")
        {
            self.note_group_edit_appearance_failed();
        }
        if extra.starts_with("group_edit:load:") {
            self.group_edit.pending.remove(extra);
            // 关键整包失败才在页面显示错误行；列表类失败只写日志（避免一屏 error）。
            let critical = extra.starts_with("group_edit:load:chat:")
                || extra.starts_with("group_edit:load:sg:")
                || extra.starts_with("group_edit:load:sgfull:")
                || extra.starts_with("group_edit:load:bgfull:")
                || extra.starts_with("group_edit:load:restricted:")
                || extra.starts_with("group_edit:load:events:")
                || extra.starts_with("group_edit:load:revoked_links:");
            if extra.starts_with("group_edit:load:events:") {
                self.group_edit.events_loading = false;
                self.group_edit.state.events_loading = false;
            }
            if critical {
                self.group_edit_fail_loading(message);
            } else {
                self.group_edit.data.loading = !self.group_edit.pending.is_empty();
            }
            eprintln!("[tdlib] 编辑页请求失败 ({extra}): {message}");
            if critical {
                crate::ui::components::toast::error(format!(
                    "{}：{message}",
                    crate::i18n::tr_owned("own.common.failed_to_load")
                ));
            }
            return;
        }
        // 主编辑页保存批次（title / desc / 历史 / 基本群升级）任一失败：只弹 error，
        // 后续成功回包不再补 success。
        if extra.starts_with("group_edit:act:title:")
            || extra.starts_with("group_edit:act:desc:")
            || extra.starts_with("group_edit:act:history:")
            || extra.contains(":act:upgrade:")
        {
            self.group_edit.root_save_pending = 0;
            self.group_edit.root_save_failed = true;
        }
        // 助推链接拿不到（非管理员 / 群不可助推）：收起「获取链接中…」并说明原因。
        if extra.starts_with("group_edit:act:boost_link:") {
            self.group_edit.data.boost_link_loading = false;
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_owned("own.common.failed_to_get_boost_link")
            ));
            return;
        }
        // 助推失败（无 Premium / 无空位 / 服务端拒绝）：放开去重标记，允许重试。
        if extra.starts_with("group_edit:act:boost_chat:") {
            crate::ui::components::toast::error(message.to_owned());
            return;
        }
        // 「限制保存内容」是乐观开关：失败回滚界面值（保存失败不改本地状态）。
        if extra.starts_with("group_edit:act:protected:") {
            self.group_edit.state.protected_content = self.group_edit.data.has_protected_content;
        }
        // 自动翻译是乐观开关：失败要回滚。
        if extra.starts_with("group_edit:act:translate:") {
            self.group_edit.state.auto_translate = self.group_edit.data.has_automatic_translation;
        }
        // 关联讨论组时的「打开历史」是尽力而为：失败不打扰用户（try/catch 忽略）。
        if extra.contains(":act:link_history:") {
            eprintln!("[tdlib] 编辑页关联讨论组打开历史失败 ({extra}): {message}");
            return;
        }
        // 各页失败分支统一 toast 服务端错误：
        // 有 TDLib 原始错误就直接显示，不要自己加「操作失败：」前缀。
        if message.trim().is_empty() {
            crate::ui::components::toast::error(crate::i18n::tr_owned("own.common.save_failed"));
        } else {
            crate::ui::components::toast::error(message);
        }
    }

    /// 成功回包（@type = ok）：按动作 key 更新本地只读数据并 toast。
    fn note_group_edit_action_ok(&mut self, extra: &str) {
        let saved = crate::i18n::tr_owned("own.common.groupedit_saved");
        if extra.starts_with("group_edit:act:title:") {
            self.group_edit.data.title = self.group_edit.state.title.trim().to_owned();
            self.note_group_edit_root_save_done(&saved);
        } else if extra.starts_with("group_edit:act:desc:") {
            self.group_edit.data.description = self.group_edit.state.about.trim().to_owned();
            self.note_group_edit_root_save_done(&saved);
        } else if extra.starts_with("group_edit:act:photo:") {
            crate::ui::components::toast::success(crate::i18n::tr_owned(
                "own.common.profile_photo_updated",
            ));
        } else if extra.starts_with("group_edit:act:history:") {
            self.group_edit.data.is_all_history_available = self.group_edit.state.history_visible;
            // 历史可见性是保存批次的一部分：与 title / desc 一起只 toast 一次。
            self.note_group_edit_root_save_done(&saved);
        } else if extra.starts_with("group_edit:act:protected:") {
            // 类型页「限制保存内容」开关：成功写回只读数据 + toast（与类型页其它保存一致）。
            self.group_edit.data.has_protected_content = self.group_edit.state.protected_content;
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:translate:") {
            self.group_edit.data.has_automatic_translation = self.group_edit.state.auto_translate;
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:username:") {
            let username = self.group_edit.state.username.trim().to_owned();
            let data = &mut self.group_edit.data;
            data.username = username;
            data.has_username = !data.username.is_empty();
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:username_active:") {
            let active = key_flag_bool(extra);
            let rest = extra
                .strip_prefix("group_edit:act:username_active:")
                .unwrap_or_default();
            let username = rest
                .split_once(':')
                .and_then(|(_, tail)| tail.rsplit_once(':'))
                .map(|(name, _)| name)
                .unwrap_or_default();
            let data = &mut self.group_edit.data;
            if let Some(row) = data
                .usernames
                .iter_mut()
                .find(|row| row.username == username)
            {
                row.active = active;
            }
            data.has_username = data.usernames.iter().any(|row| row.active);
            data.username = data
                .usernames
                .iter()
                .find(|row| row.active)
                .map(|row| row.username.clone())
                .unwrap_or_default();
            self.group_edit.state.is_public = data.has_username;
            self.group_edit.state.username = data.username.clone();
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:type_join_to_send:")
            || extra.starts_with("group_edit:act:type_join_by_request:")
            || extra.starts_with("group_edit:act:type_protected:")
        {
            // 类型页保存的尾巴请求：整页只 toast 一次，这里不重复提示。
        } else if extra.starts_with("group_edit:act:perms:") {
            self.note_group_edit_permissions_done(&saved);
        } else if extra.starts_with("group_edit:act:slow:")
            || extra.starts_with("group_edit:act:paid:")
            || extra.starts_with("group_edit:act:unrestrict:")
        {
            self.note_group_edit_permissions_done(&saved);
        } else if extra.starts_with("group_edit:act:forum:") {
            let enabled = self.group_edit.state.topics_enabled;
            let layout = TopicsLayout::from_index(self.group_edit.state.topics_layout);
            let data = &mut self.group_edit.data;
            data.is_forum = enabled;
            data.has_forum_sidebar = enabled && layout == TopicsLayout::Sidebar;
            data.has_forum_tabs = enabled && layout == TopicsLayout::Tabs;
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:dm:") {
            let enabled = self.group_edit.state.dm_enabled;
            let stars = if enabled {
                self.group_edit.state.dm_stars
            } else {
                0
            };
            let data = &mut self.group_edit.data;
            data.direct_messages_enabled = enabled;
            data.direct_messages_star_count = stars;
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:reactions:") {
            let data = &mut self.group_edit.data;
            data.reactions_mode = self.group_edit.state.reactions_mode;
            data.selected_reactions = self.group_edit.state.selected_reactions.clone();
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:accent:") {
            self.group_edit.data.accent_color_id = self.group_edit.state.name_color;
            self.note_group_edit_appearance_done(&saved);
        } else if extra.starts_with("group_edit:act:profile_accent:") {
            self.group_edit.data.profile_accent_color_id = self.group_edit.state.profile_color;
            self.note_group_edit_appearance_done(&saved);
        } else if extra.starts_with("group_edit:act:link_new:") {
            let rest = extra
                .strip_prefix("group_edit:act:link_new:")
                .unwrap_or_default();
            let mut parts = rest.splitn(2, ':');
            let _channel_chat_id = parts.next().unwrap_or_default();
            let new_chat_id = parts
                .next()
                .and_then(|id| id.parse::<i64>().ok())
                .unwrap_or_default();
            if new_chat_id != 0 {
                self.group_edit.data.linked_chat_id = new_chat_id;
                if let Some(item) = self.chats.get(new_chat_id) {
                    self.group_edit.data.linked_chat_title = item.title.clone();
                    self.group_edit.data.linked_chat_photo = item.photo.clone();
                }
                self.request_group_edit_linked_chat(new_chat_id);
            }
            crate::ui::components::toast::success(crate::i18n::tr_owned(
                "own.profile.discussion_group_created_and_linked",
            ));
        } else if extra.starts_with("group_edit:act:link:") {
            let target_chat_id = self.group_edit.link_target_chat_id;
            if target_chat_id != 0 {
                self.group_edit.data.linked_chat_id = target_chat_id;
                self.group_edit.linked_supergroup_id = self.group_edit.link_target_supergroup_id;
                if let Some(item) = self.chats.get(target_chat_id) {
                    self.group_edit.data.linked_chat_title = item.title.clone();
                    self.group_edit.data.linked_chat_photo = item.photo.clone();
                }
            }
            crate::ui::components::toast::success(crate::i18n::tr_owned(
                "own.common.discussion_group_linked",
            ));
        } else if extra.starts_with("group_edit:act:unlink:") {
            self.group_edit.data.linked_chat_id = 0;
            self.group_edit.data.linked_chat_title.clear();
            self.group_edit.data.linked_chat_photo = None;
            self.group_edit.linked_supergroup_id = 0;
            crate::ui::components::toast::success(crate::i18n::tr_owned(
                "own.common.discussion_group_unlinked",
            ));
        } else if extra.starts_with("group_edit:act:join_to_send:") {
            // 开关值来自动作，成功后 toast 一次。
            self.group_edit.data.joined_to_send_messages = key_flag_bool(extra);
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:join_by_request_cascade:") {
            // 关「只有成员可以发送」时顺带关掉「需要管理员批准」：不重复 toast。
            self.group_edit.data.join_by_request = false;
        } else if extra.starts_with("group_edit:act:join_by_request:") {
            self.group_edit.data.join_by_request = key_flag_bool(extra);
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:revoke_link:") {
            let link = extra
                .strip_prefix("group_edit:act:revoke_link:")
                .unwrap_or_default()
                .to_owned();
            self.group_edit
                .data
                .invite_links
                .retain(|row| row.invite_link != link);
            self.group_edit.data.invite_links_count =
                self.group_edit.data.invite_links.len() as u32;
            crate::ui::components::toast::success(crate::i18n::tr_owned(
                "own.profile.invite_link_revoked",
            ));
        } else if extra.starts_with("group_edit:act:delete_revoked_link:") {
            let link = extra
                .strip_prefix("group_edit:act:delete_revoked_link:")
                .unwrap_or_default();
            self.group_edit
                .data
                .invite_links
                .retain(|row| row.invite_link != link);
            self.group_edit.data.invite_links_count =
                self.group_edit.data.invite_links.len() as u32;
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:leave:") {
            let chat_id = self.group_edit.data.chat_id;
            crate::ui::components::toast::success(crate::i18n::tr_owned(
                "own.common.left_the_group",
            ));
            self.after_group_edit_removed(chat_id);
        } else if extra.starts_with("group_edit:act:delete:") {
            let chat_id = self.group_edit.data.chat_id;
            crate::ui::components::toast::success(crate::i18n::tr_owned("own.common.deleted"));
            self.after_group_edit_removed(chat_id);
        } else if extra.starts_with("group_edit:act:admin:") {
            crate::ui::components::toast::success(crate::i18n::tr("EditAdminRights", "EditAdmin"));
            if self.group_edit.state.page == GroupEditPage::AdminRights {
                self.request_group_edit_page_change(
                    GroupEditPage::Admins,
                    crate::ui::layout::page_transition::Direction::Back,
                    |app| app.group_edit.state.admin_edit = None,
                );
            } else {
                self.group_edit.state.admin_edit = None;
            }
            self.reload_group_edit_members();
        } else if extra.starts_with("group_edit:act:admin_tag:") {
            // 管理员状态与头衔分别提交；成功提示由 admin 请求统一给出。
        } else if extra.starts_with("group_edit:act:restrict:") {
            crate::ui::components::toast::success(saved);
            self.request_group_edit_page_change(
                GroupEditPage::Permissions,
                crate::ui::layout::page_transition::Direction::Back,
                |app| app.group_edit.state.restricted_edit = None,
            );
            self.reload_group_edit_members();
        } else if extra.starts_with("group_edit:act:unrestrict_member:") {
            crate::ui::components::toast::success(saved);
            let target = if self.group_edit.state.page == GroupEditPage::RestrictedMember {
                GroupEditPage::Permissions
            } else {
                GroupEditPage::Members
            };
            self.request_group_edit_page_change(
                target,
                crate::ui::layout::page_transition::Direction::Back,
                |app| app.group_edit.state.restricted_edit = None,
            );
            self.reload_group_edit_members();
        } else if extra.starts_with("group_edit:act:ban:") {
            crate::ui::components::toast::success(crate::i18n::tr_owned(
                "own.common.member_removed",
            ));
            self.request_group_edit_page_change(
                GroupEditPage::Permissions,
                crate::ui::layout::page_transition::Direction::Back,
                |app| app.group_edit.state.restricted_edit = None,
            );
            self.reload_group_edit_members();
        } else if extra.starts_with("group_edit:act:hidden_members:") {
            self.group_edit.data.has_hidden_members = key_flag_bool(extra);
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:signing:") {
            let mut parts = extra.rsplit(':');
            let show = parts.next().is_some_and(|value| value == "1");
            let sign = parts.next().is_some_and(|value| value == "1");
            self.group_edit.data.sign_messages = sign;
            self.group_edit.data.show_message_sender = show;
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:anti_spam:") {
            self.group_edit.data.has_aggressive_anti_spam_enabled = key_flag_bool(extra);
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:boost_slot:") {
            // boostChat 成功：助推位已用掉，重新拉状态让等级 / 进度立刻更新。
            self.group_edit.data.boost_applied = true;
            self.group_edit.requested.remove(&format!(
                "boost:{chat_id}",
                chat_id = self.group_edit.data.chat_id
            ));
            self.request_group_edit_boost(self.group_edit.data.chat_id);
            crate::ui::components::toast::success(crate::i18n::tr_owned(
                "own.common.group_channel_has_already_been_boosted_once",
            ));
        } else if extra.starts_with("group_edit:act:demote:") {
            crate::ui::components::toast::success(crate::i18n::tr(
                "EditAdminRemoveAdmin",
                "撤销管理员",
            ));
            if self.group_edit.state.page == GroupEditPage::AdminRights {
                self.request_group_edit_page_change(
                    GroupEditPage::Admins,
                    crate::ui::layout::page_transition::Direction::Back,
                    |app| app.group_edit.state.admin_edit = None,
                );
            } else {
                self.group_edit.state.admin_edit = None;
            }
            self.reload_group_edit_members();
        } else if extra.starts_with("group_edit:act:kick:") {
            crate::ui::components::toast::success(crate::i18n::tr_owned(
                "own.common.member_removed",
            ));
            self.reload_group_edit_members();
        } else if extra.starts_with("group_edit:act:addback:") {
            let label = if self.group_edit.data.kind.is_channel() {
                crate::i18n::tr("AddToChannel", "加回频道")
            } else {
                crate::i18n::tr("AddToGroup", "加回群组")
            };
            crate::ui::components::toast::success(label);
            self.reload_group_edit_members();
        } else if extra.starts_with("group_edit:act:forget:") {
            crate::ui::components::toast::success(crate::i18n::tr_owned("ChannelDeleteFromList"));
            self.reload_group_edit_members();
        }
    }

    /// 成员动作 → UI 同一份判定要求（None = 不是成员动作）。
    fn group_edit_action_requirement(
        &self,
        action: &GroupEditAction,
    ) -> Option<(i64, pe::MemberMenuAction)> {
        match action {
            GroupEditAction::OpenAdminRights(user_id)
            | GroupEditAction::SaveAdminRights { user_id, .. } => {
                // 已经是管理员 → 改权限；否则是「设为管理员」。
                let existing = self
                    .group_edit_member_row(*user_id)
                    .map(|(_, row)| row.is_admin)
                    .unwrap_or(false);
                Some((
                    *user_id,
                    if existing {
                        pe::MemberMenuAction::EditRights
                    } else {
                        pe::MemberMenuAction::Promote
                    },
                ))
            }
            GroupEditAction::OpenRestrictedMember(user_id)
            | GroupEditAction::SaveRestrictedMember { user_id, .. } => {
                let existing = self
                    .group_edit_member_row(*user_id)
                    .map(|(_, row)| row.is_restricted)
                    .unwrap_or(false);
                Some((
                    *user_id,
                    if existing {
                        pe::MemberMenuAction::EditRestriction
                    } else {
                        pe::MemberMenuAction::Restrict
                    },
                ))
            }
            GroupEditAction::UnrestrictMember(user_id) | GroupEditAction::BanMember(user_id) => {
                Some((*user_id, pe::MemberMenuAction::Remove))
            }
            GroupEditAction::DemoteMember(user_id) => {
                Some((*user_id, pe::MemberMenuAction::Demote))
            }
            GroupEditAction::RemoveMember(user_id) => {
                Some((*user_id, pe::MemberMenuAction::Remove))
            }
            GroupEditAction::AddBackMember(user_id) => {
                Some((*user_id, pe::MemberMenuAction::AddBack))
            }
            GroupEditAction::DeleteBannedMember(user_id) => {
                Some((*user_id, pe::MemberMenuAction::DeleteFromList))
            }
            _ => None,
        }
    }

    /// 成员 id → （所在列表页, 行）。同一人可能在多个列表里：封禁 > 管理员 > 成员。
    fn group_edit_member_row(&self, user_id: i64) -> Option<(GroupEditPage, &GroupMemberRow)> {
        let data = &self.group_edit.data;
        if let Some(row) = data.banned.iter().find(|row| row.id == user_id) {
            return Some((GroupEditPage::Blacklist, row));
        }
        if let Some(row) = data.admins.iter().find(|row| row.id == user_id) {
            return Some((GroupEditPage::Admins, row));
        }
        if let Some(row) = data.restricted_members.iter().find(|row| row.id == user_id) {
            return Some((GroupEditPage::Members, row));
        }
        data.members
            .iter()
            .find(|row| row.id == user_id)
            .map(|row| (GroupEditPage::Members, row))
    }

    /// 执行端权限判定：与 UI 同源（`pe::member_menu_actions`）。
    fn group_edit_action_allowed(&self, action: &GroupEditAction) -> bool {
        let data = &self.group_edit.data;
        let can_edit_info = data.can_change_info || data.is_creator;
        match action {
            GroupEditAction::SaveTitle(_)
            | GroupEditAction::SaveDescription(_)
            | GroupEditAction::SaveHistoryVisible(_)
            | GroupEditAction::SetHistoryVisible(_)
            | GroupEditAction::OpenPhotoEditor
            | GroupEditAction::SetProtectedContent(_) => return can_edit_info,
            GroupEditAction::SetAutoTranslate(_) => {
                return data.kind.is_channel() && can_edit_info;
            }
            GroupEditAction::SaveType { .. }
            | GroupEditAction::SaveAppearance { .. }
            | GroupEditAction::SaveTopics { .. }
            | GroupEditAction::LinkChat(_)
            | GroupEditAction::UnlinkChat
            | GroupEditAction::CreateDiscussion
            | GroupEditAction::DeleteChat => return data.is_creator,
            GroupEditAction::SaveDirectMessages { .. } => {
                return data.kind.is_channel() && data.is_creator;
            }
            GroupEditAction::SavePermissions(_) | GroupEditAction::SaveReactions { .. } => {
                return can_edit_info
            }
            GroupEditAction::SetJoinToSend(_) | GroupEditAction::SetJoinByRequest(_) => {
                return can_edit_info;
            }
            GroupEditAction::LeaveChat => return !data.is_creator,
            GroupEditAction::SetHiddenMembers(_) => {
                return data.can_hide_members || data.is_creator;
            }
            GroupEditAction::SetChannelSigning { .. } => {
                return can_edit_info;
            }
            GroupEditAction::SetAggressiveAntiSpam(_) => {
                return data.can_toggle_aggressive_anti_spam && data.kind.is_true_supergroup();
            }
            GroupEditAction::EditInviteLink(link) | GroupEditAction::RevokeInviteLink(link) => {
                return (data.can_invite_users || data.is_creator)
                    && data
                        .invite_links
                        .iter()
                        .find(|row| row.invite_link == *link)
                        .is_some_and(|row| !row.is_primary && !row.is_revoked);
            }
            GroupEditAction::DeleteRevokedInviteLink(link) => {
                return (data.can_invite_users || data.is_creator)
                    && data
                        .invite_links
                        .iter()
                        .find(|row| row.invite_link == *link)
                        .is_some_and(|row| !row.is_primary && row.is_revoked);
            }
            GroupEditAction::SaveInviteLink { link, .. } if !link.is_empty() => {
                return (data.can_invite_users || data.is_creator)
                    && data
                        .invite_links
                        .iter()
                        .find(|row| row.invite_link == *link)
                        .is_some_and(|row| !row.is_primary && !row.is_revoked);
            }
            GroupEditAction::SetUsernameActive { .. } => {
                return can_edit_info;
            }
            GroupEditAction::CreateInviteLink | GroupEditAction::SaveInviteLink { .. } => {
                return data.can_invite_users || data.is_creator;
            }
            _ => {}
        }
        let Some((user_id, required)) = self.group_edit_action_requirement(action) else {
            return true;
        };
        match self.group_edit_member_row(user_id) {
            Some((page, row)) => {
                pe::member_menu_actions(&self.group_edit.data, page, row).contains(&required)
            }
            // 行已不在列表里（列表刚刷新 / 被别处移除）：fail-closed。
            None => false,
        }
    }

    /// getChatMember 回包：把当前管理员权限灌进「管理员权限」弹窗草稿。
    fn handle_group_edit_member_single(&mut self, extra: &str, update: &Value) {
        if !extra.contains(":act:admin_rights:") {
            return;
        }
        let Some(user_id) = extra
            .rsplit(':')
            .next()
            .and_then(|value| value.parse::<i64>().ok())
        else {
            return;
        };
        if self.group_edit.state.page != GroupEditPage::AdminRights
            || !self
                .group_edit
                .state
                .admin_edit
                .as_ref()
                .is_some_and(|draft| draft.user_id == user_id)
        {
            return;
        }
        let Some(status) = update.get("status") else {
            return;
        };
        let row = self.group_edit_member_row(user_id).map(|(_, row)| row);
        let (name, username, photo, original_title) = row
            .map(|row| {
                // 草稿跨帧持有成员快照。
                (
                    row.name.clone(),
                    row.username.clone(),
                    row.photo.clone(),
                    row.custom_title.clone(),
                )
            })
            .unwrap_or_default();
        let is_bot = row
            .map(|row| row.is_bot)
            .or_else(|| self.users.get(&user_id).map(|user| user.is_bot))
            .unwrap_or(false);
        let existing = status_type_is_administrator(status);
        let rights = group_edit_admin_rights_from_json(status).unwrap_or_default();
        self.group_edit.state.admin_edit = Some(pe::AdminEditDraft {
            user_id,
            name,
            username,
            is_bot,
            photo,
            custom_title: original_title.clone(),
            original_title,
            rights,
            original_rights: rights,
            existing,
            loaded: true,
        });
    }

    /// 成员动作成功后重拉当前列表页（清掉该页的一次性请求标记，TDLib 回包覆盖数据）。
    fn reload_group_edit_members(&mut self) {
        let page = self.group_edit.state.page;
        let chat_id = self.group_edit.data.chat_id;
        self.group_edit
            .requested
            .remove(&format!("members:{chat_id}"));
        self.group_edit
            .requested
            .remove(&format!("admins:{chat_id}"));
        self.group_edit
            .requested
            .remove(&format!("banned:{chat_id}"));
        self.group_edit
            .requested
            .remove(&format!("restricted:{chat_id}"));
        self.ensure_group_edit_page(page);
    }

    /// 一次保存里的 title / desc / 历史请求全部成功后再 toast（save() 只提示一次）。
    fn note_group_edit_root_save_done(&mut self, text: &str) {
        if self.group_edit.root_save_failed {
            return;
        }
        if self.group_edit.root_save_pending > 1 {
            self.group_edit.root_save_pending -= 1;
            return;
        }
        self.group_edit.root_save_pending = 0;
        crate::ui::components::toast::success(text.to_owned());
    }

    fn note_group_edit_permissions_done(&mut self, saved: &str) {
        self.group_edit.permissions_save_pending =
            self.group_edit.permissions_save_pending.saturating_sub(1);
        if self.group_edit.permissions_save_pending == 0 && !self.group_edit.permissions_save_failed
        {
            self.group_edit.data.permissions = self.group_edit.state.permissions.clone();
            crate::ui::components::toast::success(saved.to_string());
        }
    }

    fn note_group_edit_permissions_failed(&mut self) {
        self.group_edit.permissions_save_pending =
            self.group_edit.permissions_save_pending.saturating_sub(1);
        self.group_edit.permissions_save_failed = true;
    }

    fn note_group_edit_appearance_done(&mut self, saved: &str) {
        self.group_edit.appearance_save_pending =
            self.group_edit.appearance_save_pending.saturating_sub(1);
        if self.group_edit.appearance_save_pending == 0 && !self.group_edit.appearance_save_failed {
            crate::ui::components::toast::success(saved.to_string());
        }
    }

    fn note_group_edit_appearance_failed(&mut self) {
        self.group_edit.appearance_save_pending =
            self.group_edit.appearance_save_pending.saturating_sub(1);
        self.group_edit.appearance_save_failed = true;
    }

    /// 退出 / 删除成功后：关页面、清会话 / 资料页上仍指向该会话的状态。
    fn after_group_edit_removed(&mut self, chat_id: i64) {
        self.request_page_transition_in_scope(
            crate::ui::layout::page_transition::Direction::Back,
            crate::ui::layout::page_transition::Scope::RightPane,
            move |app| app.finish_after_group_edit_removed(chat_id),
        );
    }

    fn finish_after_group_edit_removed(&mut self, chat_id: i64) {
        self.close_group_edit();
        if self.selected_chat == Some(chat_id) {
            self.draft_forget_current();
            self.set_selected_chat(None);
            self.messages.clear();
            self.messages_loaded = false;
        }
        if self
            .profile_page
            .as_ref()
            .map(|data| data.chat_id == Some(chat_id))
            .unwrap_or(false)
        {
            self.close_profile();
        }
        let _ = self.chats.remove(chat_id);
    }

    /// demo 构建的页面填充（仅用于新增 UI 的样式截图，不参与真实数据路径）。
    #[cfg(feature = "demo")]
    fn seed_group_edit_demo(&mut self, chat_id: i64) {
        let kind = self
            .chats
            .get(chat_id)
            .map(group_kind_of)
            .unwrap_or(GroupKind::Supergroup);
        let contacts = crate::store::mock::mock_contacts();
        let mut member_rows: Vec<GroupMemberRow> = contacts
            .iter()
            .take(8)
            .map(|contact| GroupMemberRow {
                id: contact.id,
                name: contact.name.clone(),
                deleted: contact.deleted,
                accent: contact.accent,
                photo: contact.photo.clone(),
                status: crate::i18n::tr_owned("ChannelMembers"),
                username: contact.username.clone().unwrap_or_default(),
                is_admin: false,
                is_creator: false,
                can_be_edited: false,
                is_self: false,
                is_bot: false,
                is_contact: true,
                is_restricted: false,
                restricted_until_date: 0,
                custom_title: String::new(),
                inviter_user_id: 0,
                admin_rights: None,
                restricted_permissions: None,
            })
            .collect();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(1_760_000_000);
        for (index, row) in member_rows.iter_mut().enumerate() {
            row.is_contact = index < 5;
            row.is_bot = index == 5;
            row.is_creator = index == 0;
            row.is_self = index == 0;
            row.is_admin = (1..=2).contains(&index);
            row.can_be_edited = row.is_admin;
            if row.is_creator {
                row.status = crate::i18n::tr_owned("own.profile.creator");
            } else if row.is_admin {
                row.status = crate::i18n::tr_owned("ChannelAdministrators");
                row.custom_title = match index {
                    1 => crate::i18n::tr_owned("ChannelAdministrators"),
                    _ => crate::i18n::tr("Reactions", "Reactions"),
                };
                row.admin_rights = Some(AdminRights {
                    can_change_info: true,
                    can_delete_messages: true,
                    can_invite_users: true,
                    can_pin_messages: true,
                    can_manage_tags: true,
                    can_manage_topics: index == 1,
                    can_post_stories: true,
                    ..AdminRights::default()
                });
            } else if index == 3 || index == 4 {
                row.is_restricted = true;
                row.restricted_until_date = now + if index == 3 { 86_400 } else { 604_800 };
                row.restricted_permissions = Some(GroupPermissions {
                    can_send_basic_messages: index == 3,
                    can_send_photos: false,
                    can_send_videos: false,
                    can_send_files: false,
                    can_send_music: false,
                    can_send_voices: false,
                    can_send_round: false,
                    can_send_stickers: false,
                    can_send_gifs: false,
                    can_send_polls: false,
                    can_embed_links: false,
                    can_invite_users: false,
                    can_pin_messages: false,
                    can_send_reactions: index == 3,
                    can_edit_tag: false,
                    can_change_info: false,
                    ..GroupPermissions::default()
                });
                row.status = crate::i18n::tr_owned("own.profile.restricted");
            } else if row.is_bot {
                row.status = crate::i18n::tr_owned("Bot");
            }
        }
        let data = &mut self.group_edit.data;
        data.kind = kind;
        data.supergroup_id = if kind.is_supergroup() {
            9_000_000 + chat_id
        } else {
            0
        };
        data.basic_group_id = if kind.is_basic_group() {
            8_000_000 + chat_id
        } else {
            0
        };
        data.is_creator = true;
        data.can_change_info = true;
        data.can_invite_users = true;
        data.can_restrict_members = true;
        data.can_promote_members = true;
        data.description = crate::i18n::tr_owned(
            "own.common.this_is_a_sample_group_for_interface_style_screenshots",
        );
        data.member_count = 128;
        data.admin_count = member_rows
            .iter()
            .filter(|row| row.is_admin || row.is_creator)
            .count() as u32;
        data.restricted_count = 2;
        data.banned_count = 2;
        data.invite_links_count = 3;
        data.boost_level = 1;
        // 三个数必须自洽：本级起点 ≤ 累计 < 下一级门槛（真实 TDLib 里 next 永远大于 boost）。
        data.current_level_boost_count = 7;
        data.boost_count = 11;
        data.next_level_boost_count = 14;
        data.min_auto_translate_level = 1;
        data.is_all_history_available = true;
        data.has_automatic_translation = false;
        data.has_protected_content = false;
        data.username = "tdeeeg_demo".to_owned();
        data.has_username = false;
        data.sign_messages = true;
        data.show_message_sender = true;
        data.can_hide_members = true;
        data.has_hidden_members = false;
        data.can_toggle_aggressive_anti_spam = true;
        data.my_admin_rights = Some(AdminRights {
            can_change_info: true,
            can_delete_messages: true,
            can_restrict_members: true,
            can_invite_users: true,
            can_pin_messages: true,
            can_manage_topics: true,
            can_manage_video_chats: true,
            can_promote_members: true,
            can_post_messages: true,
            can_edit_messages: true,
            can_manage_direct_messages: true,
            can_post_stories: true,
            can_edit_stories: true,
            can_delete_stories: true,
            can_manage_tags: true,
            can_send_welcome_messages: true,
            ..AdminRights::default()
        });
        data.usernames = vec![
            GroupUsername {
                username: "tdeeeg_demo".to_string(),
                editable: true,
                active: true,
            },
            GroupUsername {
                username: "tdeeeg_backup".to_string(),
                editable: false,
                active: false,
            },
        ];
        data.restricted_members = member_rows
            .iter()
            .filter(|row| row.is_restricted)
            .cloned()
            .collect();
        data.invite_link = format!("https://t.me/+demo{chat_id}");
        data.members = member_rows.clone();
        data.admins = member_rows
            .iter()
            .filter(|row| row.is_admin || row.is_creator)
            .cloned()
            .collect();
        data.banned = member_rows
            .iter()
            .skip(6)
            .take(2)
            .cloned()
            .map(|mut row| {
                row.is_admin = false;
                row.is_creator = false;
                row.is_restricted = false;
                row.admin_rights = None;
                row.restricted_permissions = None;
                row.status = crate::i18n::tr_owned("own.profile.removed");
                row
            })
            .collect();
        data.linked_candidates = self
            .chats
            .sorted()
            .into_iter()
            .filter(|item| item.id != chat_id && matches!(item.kind, ChatKind::Group))
            .take(3)
            .map(|item| GroupChatChoice {
                id: item.id,
                title: item.title.clone(),
                accent: item.accent,
                photo: item.photo.clone(),
            })
            .collect();
        data.invite_links = vec![
            GroupInviteLinkRow {
                invite_link: format!("https://t.me/+demo{chat_id}"),
                name: "默认链接".to_owned(),
                member_count: 42,
                member_limit: 0,
                is_expired: false,
                expiration_date: 0,
                expiration_text: crate::i18n::tr_owned("own.common.never_expires"),
                creates_join_request: false,
                pending_join_request_count: 0,
                is_primary: true,
                is_revoked: false,
                creator_user_id: self.self_user_id.unwrap_or(3001),
            },
            GroupInviteLinkRow {
                invite_link: format!("https://t.me/+vip{chat_id}"),
                name: "VIP".to_owned(),
                member_count: 8,
                member_limit: 0,
                is_expired: false,
                expiration_date: 0,
                expiration_text: crate::i18n::tr_owned("own.common.never_expires"),
                creates_join_request: true,
                pending_join_request_count: 2,
                is_primary: false,
                is_revoked: false,
                creator_user_id: self.self_user_id.unwrap_or(3001),
            },
            GroupInviteLinkRow {
                invite_link: format!("https://t.me/+old{chat_id}"),
                name: crate::i18n::tr("InviteLinks", "InviteLink"),
                member_count: 15,
                member_limit: 20,
                is_expired: true,
                expiration_date: 1_700_000_000,
                expiration_text: crate::i18n::tr_owned("own.common.expired"),
                creates_join_request: false,
                pending_join_request_count: 0,
                is_primary: false,
                is_revoked: true,
                creator_user_id: self.self_user_id.unwrap_or(3001),
            },
        ];
        let demo_aze = EventActor {
            name: "测试用户C".to_owned(),
            ..Default::default()
        };
        let demo_lin = EventActor {
            name: "测试用户A".to_owned(),
            ..Default::default()
        };
        let demo_title = crate::i18n::tr("ActionChangedTitle", "un1 changed the group name to un2")
            .replace("un1", "测试用户C")
            .replace("un2", "测试讨论组");
        let demo_pinned = crate::i18n::tr("EventLogPinnedMessages", "un1 pinned this message:")
            .replace("un1", "测试用户A");
        let demo_edited = crate::i18n::tr("EventLogEditedMessages", "un1 edited this message:")
            .replace("un1", "测试用户C");
        let demo_long = "下周三下午三点进行版本评审，请各位提前把本周的改动说明、已知问题和验收步骤整理到文档里。\n\n".repeat(6);
        let demo_rights = format!(
            "{}\n\n+ {}\n- {}",
            crate::i18n::tr("EventLogPromoted", "changed privileges of {0}")
                .replace("{0}", "测试用户A"),
            crate::i18n::tr("EventLogPromotedDeleteMessages", "Delete messages"),
            crate::i18n::tr("EventLogPromotedPinMessages", "Pin messages"),
        );
        data.event_log = vec![
            GroupEventRow {
                id: 1,
                date: now - 86_400,
                sender_user_id: 0,
                sender_chat_id: 0,
                action: Some(event_service_view(-1, now - 86_400, demo_title)),
                message: None,
            },
            GroupEventRow {
                id: 2,
                date: now - 7_200,
                sender_user_id: 0,
                sender_chat_id: 0,
                action: Some(event_service_view(-2, now - 7_200, demo_pinned)),
                message: Some(Box::new(event_actor_text_view(
                    -20,
                    now - 7_200,
                    &demo_lin,
                    "版本 12.1 已发布，桌面端更新说明见置顶消息。".to_owned(),
                    None,
                    Vec::new(),
                ))),
            },
            GroupEventRow {
                id: 3,
                date: now - 3_600,
                sender_user_id: 0,
                sender_chat_id: 0,
                action: None,
                message: Some(Box::new(event_actor_text_view(
                    -30,
                    now - 3_600,
                    &demo_aze,
                    demo_rights,
                    None,
                    Vec::new(),
                ))),
            },
            GroupEventRow {
                id: 4,
                date: now - 60,
                sender_user_id: 0,
                sender_chat_id: 0,
                action: Some(event_service_view(-4, now - 60, demo_edited)),
                message: Some(Box::new(event_actor_text_view(
                    -40,
                    now - 60,
                    &demo_aze,
                    demo_long,
                    None,
                    Vec::new(),
                ))),
            },
        ];
        data.can_get_statistics = true;
        data.stats = GroupStatsSummary {
            member_count: 128,
            message_count: 20_480,
            view_count: 56_700,
            growth_7d: 12,
        };
        data.stat_period_start = now - 30 * 86_400;
        data.stat_period_end = now;
        data.stats_trends = vec![pe::GroupStatTrend {
            title: crate::i18n::tr_owned("own.common.senders"),
            value: 342.0,
            previous: 318.0,
            percent: false,
        }];
        data.top_senders = member_rows
            .iter()
            .take(5)
            .enumerate()
            .map(|(index, row)| GroupStatPerson {
                user_id: row.id,
                name: row.name.clone(),
                accent: row.accent,
                photo: row.photo.clone(),
                value: 360 - index as i64 * 47,
                detail: format!("{} · {}", 360 - index as i64 * 47, 84 - index as i64 * 9),
            })
            .collect();
        data.top_administrators = data
            .admins
            .iter()
            .chain(data.restricted_members.iter())
            .take(4)
            .enumerate()
            .map(|(index, row)| GroupStatPerson {
                user_id: row.id,
                name: row.name.clone(),
                accent: row.accent,
                photo: row.photo.clone(),
                value: 42 - index as i64 * 7,
                detail: format!("{} · {} · {}", 28 - index as i64 * 3, 9 + index as i64, 5),
            })
            .collect();
        data.top_inviters = member_rows
            .iter()
            .skip(2)
            .take(4)
            .enumerate()
            .map(|(index, row)| GroupStatPerson {
                user_id: row.id,
                name: row.name.clone(),
                accent: row.accent,
                photo: row.photo.clone(),
                value: 24 - index as i64 * 4,
                detail: String::new(),
            })
            .collect();
        // 截图用示例图表：时间序列形态与真实统计接口一致，曲线保持自然连续。
        let now = now as f64;
        let span = 30.0 * 86_400.0;
        let xs: Vec<f64> = (0..15)
            .map(|index| now - span + index as f64 / 14.0 * span)
            .collect();
        let points = |values: &[f64]| -> Vec<(f64, f64)> {
            xs.iter().copied().zip(values.iter().copied()).collect()
        };
        let member_points = points(&[
            96.0, 97.0, 98.0, 100.0, 101.0, 103.0, 105.0, 106.0, 109.0, 112.0, 115.0, 118.0, 121.0,
            124.0, 128.0,
        ]);
        let join_points = points(&[
            4.0, 5.0, 6.0, 8.0, 7.0, 6.0, 7.0, 9.0, 8.0, 7.0, 9.0, 11.0, 10.0, 9.0, 12.0,
        ]);
        let leave_points = points(&[
            1.0, 2.0, 1.0, 2.0, 3.0, 2.0, 1.0, 2.0, 2.0, 3.0, 2.0, 1.0, 2.0, 2.0, 3.0,
        ]);
        data.charts = vec![
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "members".to_owned(),
                title: crate::i18n::tr_owned("ChannelMembers"),
                series: vec![crate::ui::pages::profile_edit::GroupStatSeries {
                    name: "ChannelMembers".to_owned(),
                    color_key: Some("blue".to_owned()),
                    points: member_points,
                }],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::Line,
                axis: crate::ui::pages::profile_edit::StatAxis::Date,
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "joins".to_owned(),
                title: crate::i18n::tr_owned("own.common.joined_and_left"),
                series: vec![
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "GroupJoin".to_owned(),
                        color_key: Some("blue".to_owned()),
                        points: join_points,
                    },
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "own.appdata.leave".to_owned(),
                        color_key: Some("red".to_owned()),
                        points: leave_points,
                    },
                ],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::Line,
                axis: crate::ui::pages::profile_edit::StatAxis::Date,
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "sources".to_owned(),
                title: crate::i18n::tr_owned("own.common.join_sources"),
                series: vec![
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: crate::i18n::tr_owned("GlobalSearch"),
                        color_key: Some("blue".to_owned()),
                        points: points(&[
                            5.0, 6.0, 7.0, 6.0, 8.0, 7.0, 9.0, 8.0, 10.0, 9.0, 8.0, 10.0, 11.0,
                            9.0, 12.0,
                        ]),
                    },
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: crate::i18n::tr_owned("InviteLinks"),
                        color_key: Some("lightblue".to_owned()),
                        points: points(&[
                            2.0, 2.0, 3.0, 2.0, 3.0, 4.0, 4.0, 5.0, 4.0, 5.0, 4.0, 5.0, 4.0, 6.0,
                            5.0,
                        ]),
                    },
                ],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::StackedBar,
                axis: crate::ui::pages::profile_edit::StatAxis::Date,
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "languages".to_owned(),
                title: crate::i18n::tr_owned("LanguagesChartTitle"),
                series: vec![
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "中文".to_owned(),
                        color_key: Some("blue".to_owned()),
                        points: points(&[
                            72.0, 73.0, 73.0, 74.0, 75.0, 75.0, 76.0, 77.0, 77.0, 78.0, 79.0, 79.0,
                            80.0, 81.0, 82.0,
                        ]),
                    },
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "English".to_owned(),
                        color_key: Some("lightblue".to_owned()),
                        points: points(&[
                            21.0, 21.0, 22.0, 22.0, 21.0, 22.0, 22.0, 21.0, 22.0, 22.0, 21.0, 21.0,
                            20.0, 20.0, 20.0,
                        ]),
                    },
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "Русский".to_owned(),
                        color_key: Some("indigo".to_owned()),
                        points: points(&[
                            5.0, 5.0, 4.0, 4.0, 4.0, 4.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0, 2.0,
                            2.0,
                        ]),
                    },
                ],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::StackedArea,
                axis: crate::ui::pages::profile_edit::StatAxis::Date,
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "hours".to_owned(),
                title: crate::i18n::tr_owned("own.common.popular_time_slots"),
                series: vec![crate::ui::pages::profile_edit::GroupStatSeries {
                    name: "浏览".to_owned(),
                    color_key: Some("blue".to_owned()),
                    points: (0..24)
                        .map(|h| {
                            let hour = h as f64;
                            let peak = ((hour - 13.0) / 5.5).powi(2);
                            (hour, (10.0 + 68.0 * (-peak).exp()).round())
                        })
                        .collect(),
                }],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::Step,
                axis: crate::ui::pages::profile_edit::StatAxis::Hour,
                x_step: Some(1.0),
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "weekdays".to_owned(),
                title: crate::i18n::tr_owned("own.common.popular_week"),
                series: vec![crate::ui::pages::profile_edit::GroupStatSeries {
                    name: "StarsTransactionFloodskipNumberName".to_owned(),
                    color_key: Some("blue".to_owned()),
                    points: [42.0, 56.0, 61.0, 58.0, 68.0, 51.0, 36.0]
                        .into_iter()
                        .enumerate()
                        .map(|(day, value)| (day as f64, value))
                        .collect(),
                }],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::Bar,
                axis: crate::ui::pages::profile_edit::StatAxis::Weekday,
                x_step: Some(1.0),
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "actions".to_owned(),
                title: crate::i18n::tr_owned("own.common.administrator_actions"),
                series: vec![
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "DeleteSingleMessagesTitle".to_owned(),
                        color_key: Some("blue".to_owned()),
                        points: points(&[
                            2.0, 3.0, 2.0, 4.0, 5.0, 4.0, 6.0, 5.0, 7.0, 6.0, 5.0, 6.0, 8.0, 7.0,
                            6.0,
                        ]),
                    },
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "封禁成员".to_owned(),
                        color_key: Some("orange".to_owned()),
                        points: points(&[
                            28.0, 32.0, 30.0, 36.0, 34.0, 38.0, 35.0, 40.0, 42.0, 39.0, 44.0, 41.0,
                            46.0, 43.0, 48.0,
                        ]),
                    },
                ],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::DualLine,
                axis: crate::ui::pages::profile_edit::StatAxis::Date,
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "messages".to_owned(),
                title: crate::i18n::tr_owned("own.common.message_type"),
                series: vec![
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "PhotoEditorText".to_owned(),
                        color_key: Some("blue".to_owned()),
                        points: points(&[
                            86.0, 90.0, 92.0, 96.0, 98.0, 94.0, 100.0, 102.0, 98.0, 105.0, 108.0,
                            104.0, 110.0, 112.0, 116.0,
                        ]),
                    },
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "AttachPhoto".to_owned(),
                        color_key: Some("lightblue".to_owned()),
                        points: points(&[
                            34.0, 32.0, 38.0, 36.0, 40.0, 37.0, 39.0, 44.0, 41.0, 45.0, 43.0, 47.0,
                            44.0, 48.0, 50.0,
                        ]),
                    },
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "AttachSticker".to_owned(),
                        color_key: Some("indigo".to_owned()),
                        points: points(&[
                            14.0, 16.0, 13.0, 18.0, 15.0, 17.0, 14.0, 19.0, 17.0, 16.0, 20.0, 18.0,
                            21.0, 19.0, 22.0,
                        ]),
                    },
                ],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::StackedBar,
                axis: crate::ui::pages::profile_edit::StatAxis::Date,
                ..Default::default()
            },
        ];
        data.boost_perks_by_level = vec![(
            data.boost_level + 1,
            vec![
                "每天可发布 3 条动态".to_owned(),
                "自定义表情回应 1 个".to_owned(),
                "ChannelAutotranslation".to_owned(),
            ],
        )];
        data.boosters = vec![
            crate::ui::pages::profile_edit::GroupBoostRow {
                id: "demo-boost-1".to_owned(),
                user_id: 1,
                name: "测试用户A".to_owned(),
                accent: 2,
                photo: None,
                count: 6,
                date: "2026-11-28".to_owned(),
            },
            crate::ui::pages::profile_edit::GroupBoostRow {
                id: "demo-boost-2".to_owned(),
                user_id: 2,
                name: "测试用户C".to_owned(),
                accent: 4,
                photo: None,
                count: 8,
                date: "2026-11-30".to_owned(),
            },
        ];
        // 助推页截图用：链接卡 + 「加载更多」按钮都要有内容才看得出差异。
        data.boost_link = format!("https://t.me/boost/demo{chat_id}");
        data.boost_url = data.boost_link.clone();
        data.current_level_boost_count = 8;
        data.boosters_next_offset = "demo-page-2".to_owned();
        data.boosters_total_count = 4;
        data.boost_free_slots = Some(2);
        data.reactions_mode = ReactionsMode::All;
        data.max_reaction_count = 1;
        data.permissions = GroupPermissions::default();
        data.loading = false;
        data.load_error = None;
    }
}

// ── 页面动作 → TDLib 请求（纯映射，单测覆盖）─────────────────

/// 页面动作里哪些是导航（由 App 改 state.page，不发请求）。
pub(crate) fn group_edit_apply_navigation(
    state: &mut GroupEditState,
    action: &GroupEditAction,
) -> bool {
    match action {
        GroupEditAction::Open(page) => {
            state.page = *page;
            true
        }
        GroupEditAction::BackToRoot => {
            state.page = state.page.parent_page();
            true
        }
        _ => false,
    }
}

/// 动作 → (请求 key, TDLib 请求) 列表；空列表表示由 App 特殊处理 / 未接入。
pub(crate) fn group_edit_action_requests(
    data: &GroupEditData,
    action: &GroupEditAction,
) -> Vec<(String, TdRequest)> {
    let chat_id = data.chat_id;
    let supergroup_id = data.supergroup_id;
    let mut out: Vec<(String, TdRequest)> = Vec::new();
    match action {
        GroupEditAction::SaveTitle(title) => out.push((
            format!("group_edit:act:title:{chat_id}"),
            td::set_chat_title(chat_id, title.clone()).into(),
        )),
        GroupEditAction::SaveDescription(description) => out.push((
            format!("group_edit:act:desc:{chat_id}"),
            td::set_chat_description(chat_id, description.clone()).into(),
        )),
        GroupEditAction::SetUsernameActive { username, active } => {
            if supergroup_id != 0 {
                out.push((
                    format!(
                        "group_edit:act:username_active:{chat_id}:{username}:{}",
                        bool_key(*active)
                    ),
                    td::toggle_supergroup_username_is_active(
                        supergroup_id,
                        username.clone(),
                        *active,
                    )
                    .into(),
                ));
            }
        }
        GroupEditAction::SetHistoryVisible(value) => {
            if supergroup_id != 0 {
                out.push((
                    format!("group_edit:act:history:{chat_id}"),
                    td::toggle_supergroup_is_all_history_available(supergroup_id, *value).into(),
                ));
            }
        }
        GroupEditAction::SaveHistoryVisible(value) => {
            // 保存时提交；基本群先升级，见下方 helper。
            out.extend(group_edit_save_history_requests(data, *value));
        }
        GroupEditAction::SetProtectedContent(value) => out.push((
            // 类型页「限制保存内容」开关。
            format!("group_edit:act:protected:{chat_id}"),
            td::toggle_chat_has_protected_content(chat_id, *value).into(),
        )),
        GroupEditAction::SetAutoTranslate(value) => {
            if supergroup_id != 0 {
                out.push((
                    format!("group_edit:act:translate:{chat_id}"),
                    td::toggle_supergroup_has_automatic_translation(supergroup_id, *value).into(),
                ));
            }
        }
        GroupEditAction::SavePermissions(permissions) => {
            // 顺序与显隐：
            // setChatPermissions →（非基本群）setChatPaidMessageStarCount → setChatSlowModeDelay
            // →（可限制成员）setSupergroupUnrestrictBoostCount。
            out.push((
                format!("group_edit:act:perms:{chat_id}"),
                td::set_chat_permissions(chat_id, group_edit_td_permissions(permissions)).into(),
            ));
            if !data.kind.is_basic_group() {
                let stars = if permissions.charge_per_message {
                    permissions.paid_message_star_count as i64
                } else {
                    0
                };
                out.push((
                    format!("group_edit:act:paid:{chat_id}"),
                    td::set_chat_paid_message_star_count(chat_id, stars).into(),
                ));
                out.push((
                    format!("group_edit:act:slow:{chat_id}"),
                    td::set_chat_slow_mode_delay(chat_id, permissions.slow_mode_delay as i32)
                        .into(),
                ));
                if data.can_restrict_members && supergroup_id != 0 {
                    let count = if permissions.unrestrict_boosters {
                        permissions.unrestrict_boost_count as i32
                    } else {
                        0
                    };
                    out.push((
                        format!("group_edit:act:unrestrict:{supergroup_id}"),
                        td::set_supergroup_unrestrict_boost_count(supergroup_id, count).into(),
                    ));
                }
            }
        }
        GroupEditAction::SaveTopics { enabled, layout } => {
            if supergroup_id != 0 {
                let sidebar = *enabled && *layout == TopicsLayout::Sidebar;
                let tabs = *enabled && *layout == TopicsLayout::Tabs;
                out.push((
                    format!("group_edit:act:forum:{chat_id}"),
                    td::toggle_supergroup_is_forum(supergroup_id, *enabled, tabs, sidebar).into(),
                ));
            }
        }
        GroupEditAction::SaveDirectMessages {
            enabled,
            star_count,
        } => {
            // 关闭私信时价格归零。
            let stars = if *enabled { *star_count as i64 } else { 0 };
            out.push((
                format!("group_edit:act:dm:{chat_id}"),
                td::set_chat_direct_messages_group(chat_id, *enabled, stars).into(),
            ));
        }
        GroupEditAction::SaveReactions { mode, emoji } => out.push((
            format!("group_edit:act:reactions:{chat_id}"),
            // 保存时 max_reaction_count 固定传 11。
            td::set_chat_available_reactions(chat_id, group_edit_td_reactions(*mode, emoji, 11))
                .into(),
        )),
        GroupEditAction::SaveAppearance {
            name_color,
            profile_color,
            emoji_status_id: _,
        } => {
            // 两个都发，顺序 accent → profile accent。
            out.push((
                format!("group_edit:act:accent:{chat_id}"),
                td::set_chat_accent_color(chat_id, *name_color, 0).into(),
            ));
            out.push((
                format!("group_edit:act:profile_accent:{chat_id}"),
                td::set_chat_profile_accent_color(chat_id, *profile_color, 0).into(),
            ));
        }
        GroupEditAction::LinkChat(linked_chat_id) => out.push((
            format!("group_edit:act:link:{chat_id}"),
            td::set_chat_discussion_group(chat_id, *linked_chat_id).into(),
        )),
        GroupEditAction::UnlinkChat => out.push((
            format!("group_edit:act:unlink:{chat_id}"),
            td::set_chat_discussion_group(chat_id, 0).into(),
        )),
        GroupEditAction::SetJoinToSend(value) => {
            if supergroup_id != 0 {
                out.push((
                    format!("group_edit:act:join_to_send:{supergroup_id}"),
                    td::toggle_supergroup_join_to_send_messages(supergroup_id, *value).into(),
                ));
            }
        }
        GroupEditAction::SetJoinByRequest(value) => {
            if supergroup_id != 0 {
                out.push((
                    format!("group_edit:act:join_by_request:{supergroup_id}"),
                    td::toggle_supergroup_join_by_request(supergroup_id, *value, 0, false).into(),
                ));
            }
        }
        GroupEditAction::CreateInviteLink => out.push((
            format!("group_edit:act:create_link:{chat_id}"),
            td::create_chat_invite_link(chat_id, String::new(), 0, 0, false).into(),
        )),
        GroupEditAction::SaveInviteLink {
            link,
            name,
            member_limit,
            expiration_date,
            creates_join_request,
        } => {
            // link 为空 = 新建（页面弹窗提交参数）；否则编辑现有链接。
            if link.is_empty() {
                out.push((
                    format!("group_edit:act:create_link:{chat_id}"),
                    td::create_chat_invite_link(
                        chat_id,
                        name.clone(),
                        *expiration_date,
                        *member_limit as i32,
                        *creates_join_request,
                    )
                    .into(),
                ));
            } else {
                out.push((
                    format!("group_edit:act:edit_link:{chat_id}"),
                    td::edit_chat_invite_link(
                        chat_id,
                        link.clone(),
                        name.clone(),
                        *expiration_date,
                        *member_limit as i32,
                        *creates_join_request,
                    )
                    .into(),
                ));
            }
        }
        GroupEditAction::RevokeInviteLink(link) => out.push((
            format!("group_edit:act:revoke_link:{link}"),
            td::revoke_chat_invite_link(chat_id, link.clone()).into(),
        )),
        GroupEditAction::DeleteRevokedInviteLink(link) => out.push((
            format!("group_edit:act:delete_revoked_link:{link}"),
            td::delete_revoked_chat_invite_link(chat_id, link.clone()).into(),
        )),
        GroupEditAction::DeleteChat => out.push((
            format!("group_edit:act:delete:{chat_id}"),
            td::delete_chat(chat_id).into(),
        )),
        GroupEditAction::LeaveChat => out.push((
            format!("group_edit:act:leave:{chat_id}"),
            td::leave_chat(chat_id).into(),
        )),
        // 成员 / 管理员右键菜单动作：与 UI 同一份权限判定（见 group_edit_action_allowed）。
        GroupEditAction::SaveAdminRights {
            user_id,
            rights,
            custom_title,
        } => {
            let status = if rights.has_any_management_right() {
                group_edit_admin_status(rights)
            } else {
                td::ChatMemberStatus::chatMemberStatusMember {
                    member_until_date: 0,
                }
            };
            out.push((
                format!("group_edit:act:admin:{chat_id}:{user_id}"),
                td::set_chat_member_status(
                    chat_id,
                    td::MessageSender::messageSenderUser { user_id: *user_id },
                    status,
                )
                .into(),
            ));
            let original_title = data
                .members
                .iter()
                .chain(data.admins.iter())
                .chain(data.restricted_members.iter())
                .find(|row| row.id == *user_id)
                .map(|row| row.custom_title.as_str())
                .unwrap_or_default();
            let trimmed = custom_title.trim();
            if trimmed != original_title {
                out.push((
                    format!("group_edit:act:admin_tag:{chat_id}:{user_id}"),
                    td::set_chat_member_tag(chat_id, *user_id, trimmed.chars().take(16).collect())
                        .into(),
                ));
            }
        }
        GroupEditAction::SaveRestrictedMember {
            user_id,
            permissions,
            until_date,
            is_member,
        } => out.push((
            format!("group_edit:act:restrict:{chat_id}:{user_id}"),
            td::set_chat_member_status(
                chat_id,
                td::MessageSender::messageSenderUser { user_id: *user_id },
                td::ChatMemberStatus::chatMemberStatusRestricted {
                    is_member: *is_member,
                    restricted_until_date: (*until_date).clamp(0, i32::MAX as i64) as i32,
                    permissions: group_edit_td_permissions(permissions),
                },
            )
            .into(),
        )),
        GroupEditAction::UnrestrictMember(user_id) => out.push((
            format!("group_edit:act:unrestrict_member:{chat_id}:{user_id}"),
            td::set_chat_member_status(
                chat_id,
                td::MessageSender::messageSenderUser { user_id: *user_id },
                td::ChatMemberStatus::chatMemberStatusMember {
                    member_until_date: 0,
                },
            )
            .into(),
        )),
        GroupEditAction::BanMember(user_id) => out.push((
            format!("group_edit:act:ban:{chat_id}:{user_id}"),
            td::set_chat_member_status(
                chat_id,
                td::MessageSender::messageSenderUser { user_id: *user_id },
                td::ChatMemberStatus::chatMemberStatusBanned {
                    banned_until_date: 0,
                },
            )
            .into(),
        )),
        GroupEditAction::SetHiddenMembers(value) => {
            if data.supergroup_id != 0 {
                out.push((
                    format!(
                        "group_edit:act:hidden_members:{chat_id}:{}",
                        bool_key(*value)
                    ),
                    td::toggle_supergroup_has_hidden_members(data.supergroup_id, *value).into(),
                ));
            }
        }
        GroupEditAction::SetChannelSigning {
            sign_messages,
            show_message_sender,
        } => {
            if data.supergroup_id != 0 {
                out.push((
                    format!(
                        "group_edit:act:signing:{chat_id}:{}:{}",
                        bool_key(*sign_messages),
                        bool_key(*show_message_sender)
                    ),
                    td::toggle_supergroup_sign_messages(
                        data.supergroup_id,
                        *sign_messages,
                        *show_message_sender,
                    )
                    .into(),
                ));
            }
        }
        GroupEditAction::SetAggressiveAntiSpam(value) => {
            if data.supergroup_id != 0 {
                out.push((
                    format!("group_edit:act:anti_spam:{chat_id}:{}", bool_key(*value)),
                    td::toggle_supergroup_has_aggressive_anti_spam_enabled(
                        data.supergroup_id,
                        *value,
                    )
                    .into(),
                ));
            }
        }
        GroupEditAction::DemoteMember(user_id) => out.push((
            format!("group_edit:act:demote:{chat_id}:{user_id}"),
            td::set_chat_member_status(
                chat_id,
                td::MessageSender::messageSenderUser { user_id: *user_id },
                td::ChatMemberStatus::chatMemberStatusMember {
                    member_until_date: 0,
                },
            )
            .into(),
        )),
        GroupEditAction::RemoveMember(user_id) => out.push((
            format!("group_edit:act:kick:{chat_id}:{user_id}"),
            td::set_chat_member_status(
                chat_id,
                td::MessageSender::messageSenderUser { user_id: *user_id },
                td::ChatMemberStatus::chatMemberStatusBanned {
                    banned_until_date: 0,
                },
            )
            .into(),
        )),
        GroupEditAction::AddBackMember(user_id) => out.push((
            format!("group_edit:act:addback:{chat_id}:{user_id}"),
            td::set_chat_member_status(
                chat_id,
                td::MessageSender::messageSenderUser { user_id: *user_id },
                td::ChatMemberStatus::chatMemberStatusMember {
                    member_until_date: 0,
                },
            )
            .into(),
        )),
        GroupEditAction::DeleteBannedMember(user_id) => out.push((
            format!("group_edit:act:forget:{chat_id}:{user_id}"),
            td::set_chat_member_status(
                chat_id,
                td::MessageSender::messageSenderUser { user_id: *user_id },
                td::ChatMemberStatus::chatMemberStatusLeft,
            )
            .into(),
        )),
        GroupEditAction::OpenAdminRights(user_id) => {
            let needs_fetch = data
                .members
                .iter()
                .chain(data.admins.iter())
                .chain(data.restricted_members.iter())
                .find(|row| row.id == *user_id)
                .is_some_and(|row| row.is_admin && row.admin_rights.is_none());
            if needs_fetch {
                out.push((
                    format!("group_edit:act:admin_rights:{chat_id}:{user_id}"),
                    td::get_chat_member(
                        chat_id,
                        td::MessageSender::messageSenderUser { user_id: *user_id },
                    )
                    .into(),
                ));
            }
        }
        _ => {}
    }
    out
}

/// 「保存历史可见性」→ TDLib 请求：
/// 超级群 / 频道直接 toggleSupergroupIsAllHistoryAvailable；基本群必须先
/// upgradeBasicGroupChatToSupergroupChat，升级回包（handle_group_edit_chat 的 :act:upgrade:
/// 分支）再对新的 supergroup 发 toggle。key 尾段携带目标值，供升级回包读取。
pub(crate) fn group_edit_save_history_requests(
    data: &GroupEditData,
    value: bool,
) -> Vec<(String, TdRequest)> {
    let chat_id = data.chat_id;
    if data.kind.is_basic_group() {
        // 基本群只有在「打开新成员可见历史」时才需要先升级；关闭历史对基本群没有
        // 对应接口，不升级、不发请求。
        if !value {
            return Vec::new();
        }
        return vec![(
            format!("group_edit:act:upgrade:{chat_id}:{}", bool_key(value)),
            td::upgrade_basic_group_chat_to_supergroup_chat(chat_id).into(),
        )];
    }
    if data.supergroup_id == 0 {
        return Vec::new();
    }
    vec![(
        format!("group_edit:act:history:{chat_id}"),
        td::toggle_supergroup_is_all_history_available(data.supergroup_id, value).into(),
    )]
}

/// 页面草稿 → TDLib chatAdministratorRights。
///
/// 弹窗里没出现的位一律 false：宁可少给权限，也不因为「顺手带上」把管理员权限放大。
/// `can_manage_chat` 是隐式位（事件日志 / 举报垃圾消息），由其它位推导。
pub(crate) fn group_edit_td_admin_rights(rights: &AdminRights) -> td::ChatAdministratorRights {
    let can_manage_chat = rights.can_change_info
        || rights.can_delete_messages
        || rights.can_restrict_members
        || rights.can_invite_users
        || rights.can_pin_messages
        || rights.can_manage_topics
        || rights.can_manage_video_chats
        || rights.can_promote_members
        || rights.can_post_messages
        || rights.can_edit_messages
        || rights.can_manage_direct_messages
        || rights.can_post_stories
        || rights.can_edit_stories
        || rights.can_delete_stories
        || rights.can_manage_tags
        || rights.can_send_welcome_messages;
    td::ChatAdministratorRights::chatAdministratorRights {
        can_manage_chat,
        can_change_info: rights.can_change_info,
        can_post_messages: rights.can_post_messages,
        can_edit_messages: rights.can_edit_messages,
        can_delete_messages: rights.can_delete_messages,
        can_invite_users: rights.can_invite_users,
        can_restrict_members: rights.can_restrict_members,
        can_pin_messages: rights.can_pin_messages,
        can_manage_topics: rights.can_manage_topics,
        can_promote_members: rights.can_promote_members,
        can_manage_video_chats: rights.can_manage_video_chats,
        can_post_stories: rights.can_post_stories,
        can_edit_stories: rights.can_edit_stories,
        can_delete_stories: rights.can_delete_stories,
        can_manage_direct_messages: rights.can_manage_direct_messages,
        can_manage_tags: rights.can_manage_tags,
        can_send_welcome_messages: rights.can_send_welcome_messages,
        is_anonymous: rights.is_anonymous,
    }
}

/// 管理员状态（setChatMemberStatus 的 status 参数）。
pub(crate) fn group_edit_admin_status(rights: &AdminRights) -> td::ChatMemberStatus {
    td::ChatMemberStatus::chatMemberStatusAdministrator {
        can_be_edited: true,
        rights: group_edit_td_admin_rights(rights),
    }
}

fn status_type_is_administrator(status: &Value) -> bool {
    json_str(status, "@type") == Some("chatMemberStatusAdministrator")
}

/// chatMemberStatusAdministrator JSON → 页面草稿（打开「管理员权限」弹窗前拉当前 rights）。
pub(crate) fn group_edit_admin_rights_from_json(status: &Value) -> Option<AdminRights> {
    if json_str(status, "@type") != Some("chatMemberStatusAdministrator") {
        return None;
    }
    let rights = status.get("rights")?;
    Some(AdminRights {
        can_change_info: json_bool(rights, "can_change_info").unwrap_or(false),
        can_delete_messages: json_bool(rights, "can_delete_messages").unwrap_or(false),
        can_restrict_members: json_bool(rights, "can_restrict_members").unwrap_or(false),
        can_invite_users: json_bool(rights, "can_invite_users").unwrap_or(false),
        can_pin_messages: json_bool(rights, "can_pin_messages").unwrap_or(false),
        can_manage_topics: json_bool(rights, "can_manage_topics").unwrap_or(false),
        can_manage_video_chats: json_bool(rights, "can_manage_video_chats").unwrap_or(false),
        can_promote_members: json_bool(rights, "can_promote_members").unwrap_or(false),
        is_anonymous: json_bool(rights, "is_anonymous").unwrap_or(false),
        can_post_messages: json_bool(rights, "can_post_messages").unwrap_or(false),
        can_edit_messages: json_bool(rights, "can_edit_messages").unwrap_or(false),
        can_manage_direct_messages: json_bool(rights, "can_manage_direct_messages")
            .unwrap_or(false),
        can_post_stories: json_bool(rights, "can_post_stories").unwrap_or(false),
        can_edit_stories: json_bool(rights, "can_edit_stories").unwrap_or(false),
        can_delete_stories: json_bool(rights, "can_delete_stories").unwrap_or(false),
        can_manage_tags: json_bool(rights, "can_manage_tags").unwrap_or(false),
        can_send_welcome_messages: json_bool(rights, "can_send_welcome_messages").unwrap_or(false),
    })
}

/// 默认成员权限 → TDLib chatPermissions。
///
/// sticker / GIF 在 TDLib 合并成 can_send_other_messages，因此两项任意一项开启时
/// 都会发送 `true`，其余子项保持独立。
pub(crate) fn group_edit_td_permissions(permissions: &GroupPermissions) -> td::ChatPermissions {
    td::ChatPermissions::chatPermissions {
        can_send_basic_messages: permissions.can_send_basic_messages,
        can_send_audios: permissions.can_send_music,
        can_send_documents: permissions.can_send_files,
        can_send_photos: permissions.can_send_photos,
        can_send_videos: permissions.can_send_videos,
        can_send_video_notes: permissions.can_send_round,
        can_send_voice_notes: permissions.can_send_voices,
        can_send_polls: permissions.can_send_polls,
        can_send_other_messages: permissions.can_send_stickers || permissions.can_send_gifs,
        can_add_link_previews: permissions.can_embed_links,
        can_react_to_messages: permissions.can_send_reactions,
        can_edit_tag: permissions.can_edit_tag,
        can_change_info: permissions.can_change_info,
        can_invite_users: permissions.can_invite_users,
        can_pin_messages: permissions.can_pin_messages,
        can_create_topics: false,
    }
}

/// 保留页面没有暴露的 `can_create_topics`。
pub(crate) fn group_edit_td_permissions_with(
    base: Option<&Value>,
    permissions: &GroupPermissions,
) -> td::ChatPermissions {
    let mut merged = group_edit_td_permissions(permissions);
    let Some(base) = base else {
        return merged;
    };
    let td::ChatPermissions::chatPermissions {
        can_create_topics, ..
    } = &mut merged;
    if let Some(value) = json_bool(base, "can_create_topics") {
        *can_create_topics = value;
    }
    merged
}

// ── 入站 JSON 读取小工具（入站使用 JSON 实现，不做 typed 反序列化）─────────

fn json_i64(value: &Value, key: &str) -> Option<i64> {
    crate::store::models::int_field(value, key)
}

fn json_i32(value: &Value, key: &str) -> Option<i32> {
    json_i64(value, key).map(|value| value as i32)
}

fn json_bool(value: &Value, key: &str) -> Option<bool> {
    value.get(key).and_then(Value::as_bool)
}

fn json_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn json_array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| items.as_slice())
        .unwrap_or(&[])
}

/// 「保存历史可见性 → 基本群先升级」key 尾段的目标值：
/// group_edit:act:upgrade:{chat_id}:{0|1}（见 group_edit_save_history_requests）。
fn key_upgrade_history(extra: &str) -> Option<bool> {
    let rest = extra.strip_prefix("group_edit:act:upgrade:")?;
    match rest.split_once(':').map(|(_, value)| value) {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

/// 动作 key 末尾的 0/1 片段（join 规则开关回包用）。
fn key_flag_bool(key: &str) -> bool {
    key.rsplit(':')
        .next()
        .map(|value| value != "0")
        .unwrap_or(false)
}

/// bool → 动作 key 末尾的 0/1。
fn bool_key(value: bool) -> &'static str {
    if value {
        "1"
    } else {
        "0"
    }
}

fn group_edit_td_event_filters(filters: &EventLogFilters) -> td::ChatEventLogFilters {
    td::ChatEventLogFilters::chatEventLogFilters {
        message_edits: filters.message_edits,
        message_deletions: filters.message_deletions,
        message_pins: filters.message_pins,
        member_joins: filters.member_joins,
        member_leaves: filters.member_leaves,
        member_invites: filters.member_invites,
        member_promotions: filters.member_promotions,
        member_restrictions: filters.member_restrictions,
        member_tag_changes: filters.member_tag_changes,
        info_changes: filters.info_changes,
        setting_changes: filters.setting_changes,
        invite_link_changes: filters.invite_link_changes,
        video_chat_changes: filters.video_chat_changes,
        forum_changes: filters.forum_changes,
        subscription_extensions: filters.subscription_extensions,
    }
}

/// chatPermissions JSON → 页面草稿（反向解析，见上方说明）。
///
/// 入站直接读 JSON；字段缺失时保留默认值，与 typed 解析结果一致。
fn group_edit_permissions_from_json(permissions: &Value) -> GroupPermissions {
    let flag = |key: &str| json_bool(permissions, key);
    let mut draft = GroupPermissions::default();
    if let Some(value) = flag("can_send_basic_messages") {
        draft.can_send_basic_messages = value;
    }
    if let Some(value) = flag("can_send_photos") {
        draft.can_send_photos = value;
    }
    if let Some(value) = flag("can_send_videos") {
        draft.can_send_videos = value;
    }
    if let Some(value) = flag("can_send_documents") {
        draft.can_send_files = value;
    }
    if let Some(value) = flag("can_send_audios") {
        draft.can_send_music = value;
    }
    if let Some(value) = flag("can_send_voice_notes") {
        draft.can_send_voices = value;
    }
    if let Some(value) = flag("can_send_video_notes") {
        draft.can_send_round = value;
    }
    if let Some(value) = flag("can_send_other_messages") {
        draft.can_send_stickers = value;
        draft.can_send_gifs = value;
    }
    if let Some(value) = flag("can_send_polls") {
        draft.can_send_polls = value;
    }
    if let Some(value) = flag("can_add_link_previews") {
        draft.can_embed_links = value;
    }
    if let Some(value) = flag("can_invite_users") {
        draft.can_invite_users = value;
    }
    if let Some(value) = flag("can_pin_messages") {
        draft.can_pin_messages = value;
    }
    if let Some(value) = flag("can_react_to_messages") {
        draft.can_send_reactions = value;
    }
    if let Some(value) = flag("can_edit_tag") {
        draft.can_edit_tag = value;
    }
    if let Some(value) = flag("can_change_info") {
        draft.can_change_info = value;
    }
    draft
}

/// 草稿里的回应模式 → TDLib chatAvailableReactions。
pub(crate) fn group_edit_td_reactions(
    mode: ReactionsMode,
    emoji: &[String],
    max_reaction_count: i32,
) -> td::ChatAvailableReactions {
    let max = if max_reaction_count > 0 {
        max_reaction_count.clamp(1, 11)
    } else {
        1
    };
    match mode {
        ReactionsMode::All => td::ChatAvailableReactions::chatAvailableReactionsAll {
            max_reaction_count: max,
        },
        // TDLib 没有「禁止回应」构造器：空 reactions 列表 = 不允许任何表情回应。
        ReactionsMode::Some | ReactionsMode::None => {
            td::ChatAvailableReactions::chatAvailableReactionsSome {
                reactions: emoji
                    .iter()
                    .map(|emoji| td::ReactionType::reactionTypeEmoji {
                        emoji: emoji.clone(),
                    })
                    .collect(),
                max_reaction_count: max,
            }
        }
    }
}

// ── TDLib 数据 → GroupEditData（纯函数，单测覆盖）───────────

/// chat 对象（getChat 回包 / updateChat）→ 页面基础字段。
///
/// 入站直接读 JSON（不再做 typed 反序列化）：基础字段复用会话列表的
/// [crate::store::models::chat_from_json]，强调色 / 权限 / 回应模式逐字段读。
pub(crate) fn group_edit_apply_chat(data: &mut GroupEditData, chat: &Value) -> bool {
    let Some(item) = crate::store::models::chat_from_json(chat) else {
        return false;
    };
    let kind = group_kind_of(&item);
    if data.chat_id == 0 {
        data.chat_id = item.id;
    }
    if !item.title.is_empty() {
        data.title = item.title.clone();
    }
    if item.photo.is_some() {
        data.photo = item.photo.clone();
    }
    data.kind = kind;
    data.supergroup_id = item.supergroup_id.unwrap_or(0);
    data.basic_group_id = item.basic_group_id.unwrap_or(0);
    data.is_forum = item.is_forum;
    data.has_username = item.is_public.unwrap_or(false);
    if let Some(value) = json_i32(chat, "accent_color_id") {
        data.accent_color_id = value;
    }
    if let Some(value) = json_i32(chat, "profile_accent_color_id") {
        data.profile_accent_color_id = value;
    }
    if let Some(value) = json_bool(chat, "has_protected_content") {
        data.has_protected_content = value;
    }
    if let Some(permissions) = chat.get("permissions") {
        if json_str(permissions, "@type") == Some("chatPermissions") {
            data.permissions = group_edit_permissions_from_json(permissions);
        }
    }
    if let Some(reactions) = chat
        .get("available_reactions")
        .filter(|value| !value.is_null())
    {
        group_edit_apply_reactions(data, reactions);
    }
    true
}

/// chatAvailableReactions JSON → 回应模式草稿。
fn group_edit_apply_reactions(data: &mut GroupEditData, reactions: &Value) {
    match json_str(reactions, "@type") {
        Some("chatAvailableReactionsAll") => {
            data.reactions_mode = ReactionsMode::All;
            data.selected_reactions.clear();
            if let Some(value) = json_i32(reactions, "max_reaction_count") {
                data.max_reaction_count = value;
            }
        }
        Some("chatAvailableReactionsSome") => {
            if let Some(value) = json_i32(reactions, "max_reaction_count") {
                data.max_reaction_count = value;
            }
            let emoji: Vec<String> = json_array(reactions, "reactions")
                .iter()
                .filter_map(|reaction| {
                    if json_str(reaction, "@type") != Some("reactionTypeEmoji") {
                        return None;
                    }
                    json_str(reaction, "emoji").map(str::to_owned)
                })
                .collect();
            if emoji.is_empty() {
                data.reactions_mode = ReactionsMode::None;
                data.selected_reactions.clear();
            } else {
                data.reactions_mode = ReactionsMode::Some;
                data.selected_reactions = emoji;
            }
        }
        _ => {}
    }
}

/// supergroup 对象（getSupergroup 回包）→ 类型 / 用户名 / 我的权限 / 话题 / 历史相关。
///
/// 入站直接读 JSON（不再做 typed 反序列化）。
pub(crate) fn group_edit_apply_supergroup(data: &mut GroupEditData, update: &Value) {
    // supergroup 回包只会在超级群 / 频道编辑页出现：不是频道就是超级群。
    if let Some(is_channel) = json_bool(update, "is_channel") {
        data.kind = if is_channel {
            GroupKind::Channel
        } else {
            GroupKind::Supergroup
        };
    }
    if let Some(value) = json_i32(update, "boost_level") {
        data.boost_level = value.max(0) as u32;
    }
    if let Some(value) = json_bool(update, "has_automatic_translation") {
        data.has_automatic_translation = value;
    }
    if let Some(value) = json_bool(update, "sign_messages") {
        data.sign_messages = value;
    }
    if let Some(value) = json_bool(update, "show_message_sender") {
        data.show_message_sender = value;
    }
    if let Some(value) = json_bool(update, "join_to_send_messages") {
        data.joined_to_send_messages = value;
    }
    if let Some(value) = json_bool(update, "join_by_request") {
        data.join_by_request = value;
    }
    if let Some(value) = json_bool(update, "is_forum") {
        data.is_forum = value;
    }
    if let Some(value) = json_bool(update, "has_forum_sidebar") {
        data.has_forum_sidebar = value;
    }
    if let Some(value) = json_bool(update, "has_forum_tabs") {
        data.has_forum_tabs = value;
    }
    if let Some(value) = json_bool(update, "has_direct_messages_group") {
        data.direct_messages_enabled = value || data.direct_messages_chat_id != 0;
    }
    if let Some(value) = json_i32(update, "member_count") {
        if value > 0 {
            data.member_count = value as u32;
        }
    }
    if let Some(value) = json_i64(update, "paid_message_star_count") {
        if value > 0 && data.direct_messages_enabled {
            data.direct_messages_star_count = value as u32;
        }
    }
    if let Some(usernames) = update.get("usernames").filter(|value| !value.is_null()) {
        if json_str(usernames, "@type") == Some("usernames") {
            let active: Vec<String> = json_array(usernames, "active_usernames")
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            let disabled: Vec<String> = json_array(usernames, "disabled_usernames")
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            data.has_username = !active.is_empty();
            let editable = json_str(usernames, "editable_username").unwrap_or_default();
            data.username = active
                .first()
                .cloned()
                .unwrap_or_else(|| editable.to_owned());
            data.usernames = active
                .iter()
                .chain(disabled.iter())
                .map(|username| GroupUsername {
                    username: username.clone(),
                    editable: username == editable,
                    active: active.contains(username),
                })
                .collect();
        }
    }
    let status = update.get("status").filter(|value| !value.is_null());
    match status.and_then(|status| json_str(status, "@type")) {
        Some("chatMemberStatusCreator") => {
            data.is_creator = true;
            data.can_change_info = true;
            data.can_invite_users = true;
            data.can_restrict_members = true;
            data.can_promote_members = true;
            data.my_admin_rights = None;
        }
        Some("chatMemberStatusAdministrator") => {
            let rights = status.and_then(|status| status.get("rights"));
            if let Some(rights) = rights {
                let my_rights = {
                    let mut parsed = AdminRights::default();
                    parsed.can_change_info = json_bool(rights, "can_change_info").unwrap_or(false);
                    parsed.can_delete_messages =
                        json_bool(rights, "can_delete_messages").unwrap_or(false);
                    parsed.can_restrict_members =
                        json_bool(rights, "can_restrict_members").unwrap_or(false);
                    parsed.can_invite_users =
                        json_bool(rights, "can_invite_users").unwrap_or(false);
                    parsed.can_pin_messages =
                        json_bool(rights, "can_pin_messages").unwrap_or(false);
                    parsed.can_manage_topics =
                        json_bool(rights, "can_manage_topics").unwrap_or(false);
                    parsed.can_manage_video_chats =
                        json_bool(rights, "can_manage_video_chats").unwrap_or(false);
                    parsed.can_promote_members =
                        json_bool(rights, "can_promote_members").unwrap_or(false);
                    parsed.is_anonymous = json_bool(rights, "is_anonymous").unwrap_or(false);
                    parsed.can_post_messages =
                        json_bool(rights, "can_post_messages").unwrap_or(false);
                    parsed.can_edit_messages =
                        json_bool(rights, "can_edit_messages").unwrap_or(false);
                    parsed.can_manage_direct_messages =
                        json_bool(rights, "can_manage_direct_messages").unwrap_or(false);
                    parsed.can_post_stories =
                        json_bool(rights, "can_post_stories").unwrap_or(false);
                    parsed.can_edit_stories =
                        json_bool(rights, "can_edit_stories").unwrap_or(false);
                    parsed.can_delete_stories =
                        json_bool(rights, "can_delete_stories").unwrap_or(false);
                    parsed.can_manage_tags = json_bool(rights, "can_manage_tags").unwrap_or(false);
                    parsed.can_send_welcome_messages =
                        json_bool(rights, "can_send_welcome_messages").unwrap_or(false);
                    parsed
                };
                data.my_admin_rights = Some(my_rights);
                if let Some(value) = json_bool(rights, "can_change_info") {
                    data.can_change_info = value;
                }
                if let Some(value) = json_bool(rights, "can_invite_users") {
                    data.can_invite_users = value;
                }
                if let Some(value) = json_bool(rights, "can_restrict_members") {
                    data.can_restrict_members = value;
                }
                if let Some(value) = json_bool(rights, "can_promote_members") {
                    data.can_promote_members = value;
                }
            }
        }
        _ => {}
    }
}

/// supergroupFullInfo 回包 → 简介 / 计数 / 历史 / 统计权限 / 邀请链接 / 私信 / 付费消息。
///
/// 入站直接读 JSON（不再做 typed 反序列化）。
pub(crate) fn group_edit_apply_supergroup_full(data: &mut GroupEditData, update: &Value) {
    if let Some(description) = json_str(update, "description") {
        data.description = description.to_owned();
    }
    if let Some(value) = json_i32(update, "member_count") {
        if value > 0 {
            data.member_count = value as u32;
        }
    }
    if let Some(value) = json_i32(update, "administrator_count") {
        data.admin_count = value.max(0) as u32;
    }
    if let Some(value) = json_i32(update, "banned_count") {
        data.banned_count = value.max(0) as u32;
    }
    if let Some(value) = json_i32(update, "restricted_count") {
        data.restricted_count = value.max(0) as u32;
    }
    if let Some(value) = json_bool(update, "can_get_members") {
        data.can_get_members = value;
    }
    if let Some(value) = json_bool(update, "can_hide_members") {
        data.can_hide_members = value;
    }
    if let Some(value) = json_bool(update, "has_hidden_members") {
        data.has_hidden_members = value;
    }
    if let Some(value) = json_bool(update, "can_toggle_aggressive_anti_spam") {
        data.can_toggle_aggressive_anti_spam = value;
    }
    if let Some(value) = json_bool(update, "has_aggressive_anti_spam_enabled") {
        data.has_aggressive_anti_spam_enabled = value;
    }
    if let Some(value) = json_i64(update, "linked_chat_id") {
        data.linked_chat_id = value;
    }
    if let Some(value) = json_i64(update, "direct_messages_chat_id") {
        data.direct_messages_chat_id = value;
        data.direct_messages_enabled |= value != 0;
    }
    if let Some(value) = json_bool(update, "is_all_history_available") {
        data.is_all_history_available = value;
    }
    if let Some(value) = json_bool(update, "can_get_statistics") {
        data.can_get_statistics = value;
    }
    if let Some(value) = json_i32(update, "slow_mode_delay") {
        data.permissions.slow_mode_delay = value.max(0) as u32;
    }
    if let Some(value) = json_i32(update, "unrestrict_boost_count") {
        data.permissions.unrestrict_boost_count = value.max(0) as u32;
        data.permissions.unrestrict_boosters = value > 0;
    }
    if let Some(value) = json_i64(update, "outgoing_paid_message_star_count") {
        if value > 0 {
            data.permissions.charge_per_message = true;
            data.permissions.paid_message_star_count = value as u32;
        }
    }
    if let Some(link) = update.get("invite_link").filter(|value| !value.is_null()) {
        if let Some(row) = group_edit_invite_row_from_json(link) {
            data.invite_link = row.invite_link;
        }
    }
}

/// basicGroupFullInfo 回包 → 简介 / 成员（普通群没有成员数接口，用成员数组）。
///
/// 入站直接读 JSON（不再做 typed 反序列化）。
pub(crate) fn group_edit_apply_basic_full(
    data: &mut GroupEditData,
    update: &Value,
    users: &HashMap<i64, UserInfo>,
    self_id: Option<i64>,
) {
    if let Some(description) = json_str(update, "description") {
        data.description = description.to_owned();
    }
    let members = json_array(update, "members");
    data.member_count = members.len() as u32;
    data.members = group_edit_member_rows(members, users, self_id.unwrap_or(0));
    if let Some(creator_user_id) = json_i64(update, "creator_user_id") {
        if self_id.map(|id| creator_user_id == id).unwrap_or(false) {
            data.is_creator = true;
            data.can_change_info = true;
            data.can_invite_users = true;
            data.can_restrict_members = true;
            data.can_promote_members = true;
        }
    }
    if let Some(link) = update.get("invite_link").filter(|value| !value.is_null()) {
        if let Some(row) = group_edit_invite_row_from_json(link) {
            data.invite_link = row.invite_link;
        }
    }
}

/// 私信群 supergroup 回包：只要每条消息价格。
pub(crate) fn group_edit_apply_dm_supergroup(data: &mut GroupEditData, update: &Value) {
    if let Some(value) = json_i64(update, "paid_message_star_count") {
        data.direct_messages_star_count = value.max(0) as u32;
    }
}

/// chatMembers 回包 → 成员行。
pub(crate) fn group_edit_member_rows_from_reply(
    update: &Value,
    users: &HashMap<i64, UserInfo>,
    me_id: i64,
) -> Vec<GroupMemberRow> {
    group_edit_member_rows(json_array(update, "members"), users, me_id)
}

/// chatAdministrators 回包 → 管理员行。
pub(crate) fn group_edit_admin_rows(
    update: &Value,
    users: &HashMap<i64, UserInfo>,
    me_id: i64,
) -> Vec<GroupMemberRow> {
    json_array(update, "administrators")
        .iter()
        .filter_map(|administrator| {
            if json_str(administrator, "@type") != Some("chatAdministrator") {
                return None;
            }
            let user_id = json_i64(administrator, "user_id")?;
            let name = group_edit_user_name(users, user_id);
            let photo = group_edit_user_photo(users, user_id);
            let custom_title = json_str(administrator, "custom_title").unwrap_or_default();
            let is_owner = json_bool(administrator, "is_owner").unwrap_or(false);
            let user = users.get(&user_id);
            Some(GroupMemberRow {
                id: user_id,
                accent: theme::avatar_color_index(&name) as u8,
                name,
                deleted: user.is_some_and(|user| user.deleted),
                photo,
                status: if is_owner {
                    crate::i18n::tr_owned("own.profile.creator")
                } else if !custom_title.is_empty() {
                    custom_title.to_owned()
                } else {
                    crate::i18n::tr_owned("ChannelAdministrators")
                },
                username: group_edit_user_username(users, user_id),
                is_admin: !is_owner,
                is_creator: is_owner,
                can_be_edited: !is_owner,
                is_self: me_id != 0 && user_id == me_id,
                is_bot: user.is_some_and(|user| user.is_bot),
                is_contact: user.is_some_and(|user| user.is_contact),
                custom_title: custom_title.to_string(),
                ..Default::default()
            })
        })
        .collect()
}

/// TDLib chatMember JSON 列表 → 页面行。
pub(crate) fn group_edit_member_rows(
    members: &[Value],
    users: &HashMap<i64, UserInfo>,
    me_id: i64,
) -> Vec<GroupMemberRow> {
    members
        .iter()
        .filter_map(|member| {
            if json_str(member, "@type") != Some("chatMember") {
                return None;
            }
            let member_id = member.get("member_id")?;
            let user_id = match json_str(member_id, "@type")? {
                "messageSenderUser" => json_i64(member_id, "user_id")?,
                "messageSenderChat" => json_i64(member_id, "chat_id")?,
                _ => return None,
            };
            let name = group_edit_user_name(users, user_id);
            let photo = group_edit_user_photo(users, user_id);
            let status_json = member.get("status");
            let status = status_json
                .map(group_edit_member_status_text)
                .unwrap_or_else(|| crate::i18n::tr_owned("ChannelMembers"));
            let status_type = status_json.and_then(|value| json_str(value, "@type"));
            let is_creator = status_type == Some("chatMemberStatusCreator");
            let is_admin = status_type == Some("chatMemberStatusAdministrator");
            let is_restricted = status_type == Some("chatMemberStatusRestricted");
            let can_be_edited = status_json
                .and_then(|value| json_bool(value, "can_be_edited"))
                .unwrap_or(false);
            let admin_rights = status_json.and_then(group_edit_admin_rights_from_json);
            let restricted_permissions = status_json
                .filter(|_| is_restricted)
                .and_then(|value| value.get("permissions"))
                .map(group_edit_permissions_from_json);
            let restricted_until_date = status_json
                .and_then(|value| json_i64(value, "restricted_until_date"))
                .unwrap_or(0);
            let user = users.get(&user_id);
            Some(GroupMemberRow {
                id: user_id,
                accent: theme::avatar_color_index(&name) as u8,
                name,
                deleted: user.is_some_and(|user| user.deleted),
                photo,
                status,
                username: group_edit_user_username(users, user_id),
                is_admin,
                is_creator,
                can_be_edited: is_admin && can_be_edited,
                is_self: me_id != 0 && user_id == me_id,
                is_bot: user.is_some_and(|user| user.is_bot),
                is_contact: user.is_some_and(|user| user.is_contact),
                is_restricted,
                restricted_until_date,
                custom_title: json_str(member, "tag").unwrap_or_default().to_string(),
                inviter_user_id: json_i64(member, "inviter_user_id").unwrap_or(0),
                admin_rights,
                restricted_permissions,
            })
        })
        .collect()
}

fn group_edit_member_status_text(status: &Value) -> String {
    match json_str(status, "@type") {
        Some("chatMemberStatusCreator") => crate::i18n::tr_owned("own.profile.creator"),
        Some("chatMemberStatusAdministrator") => crate::i18n::tr_owned("ChannelAdministrators"),
        Some("chatMemberStatusBanned") => crate::i18n::tr_owned("own.profile.removed"),
        Some("chatMemberStatusRestricted") => crate::i18n::tr_owned("own.profile.restricted"),
        _ => crate::i18n::tr_owned("ChannelMembers"),
    }
}

/// 用户公开用户名，供右键菜单复制用户名与个人链接。
fn group_edit_user_username(users: &HashMap<i64, UserInfo>, user_id: i64) -> String {
    users
        .get(&user_id)
        .and_then(|info| info.username.clone())
        .unwrap_or_default()
}

/// 用户头像（已注销账号不展示照片）。行/弹窗快照跨帧持有，复制一份照片句柄。
fn group_edit_user_photo(users: &HashMap<i64, UserInfo>, user_id: i64) -> Option<AvatarPhoto> {
    users
        .get(&user_id)
        .filter(|info| !info.deleted)
        .and_then(|info| info.photo.clone()) // 行快照跨帧持有（H11：跨帧拥有数据）
}

fn group_edit_user_name(users: &HashMap<i64, UserInfo>, user_id: i64) -> String {
    match users.get(&user_id) {
        Some(info) if !info.deleted => info.display(),
        Some(_) => crate::i18n::tr_owned("HiddenName"),
        None => format!("#{user_id}"),
    }
}

/// chatInviteLink JSON → 页面行。
fn group_edit_invite_row_from_json(update: &Value) -> Option<GroupInviteLinkRow> {
    if json_str(update, "@type") != Some("chatInviteLink") {
        return None;
    }
    let invite_link = json_str(update, "invite_link")?;
    let expiration_date = json_i32(update, "expiration_date").unwrap_or(0);
    let is_revoked = json_bool(update, "is_revoked").unwrap_or(false);
    Some(GroupInviteLinkRow {
        invite_link: invite_link.to_owned(),
        name: json_str(update, "name").unwrap_or_default().to_owned(),
        member_count: json_i32(update, "member_count").unwrap_or(0).max(0) as u32,
        member_limit: json_i32(update, "member_limit").unwrap_or(0).max(0) as u32,
        is_expired: is_revoked || (expiration_date > 0 && expiration_date <= unix_now() as i32),
        expiration_date,
        expiration_text: invite_expiration_text(expiration_date),
        creates_join_request: json_bool(update, "creates_join_request").unwrap_or(false),
        pending_join_request_count: json_i32(update, "pending_join_request_count")
            .unwrap_or(0)
            .max(0) as u32,
        is_primary: false,
        is_revoked,
        creator_user_id: json_i64(update, "creator_user_id").unwrap_or(0),
    })
}

/// chatInviteLinks 回包 → 邀请链接行。
pub(crate) fn group_edit_invite_rows_from_reply(update: &Value) -> Vec<GroupInviteLinkRow> {
    json_array(update, "invite_links")
        .iter()
        .filter_map(group_edit_invite_row_from_json)
        .collect()
}

/// 邀请链接过期文案（expirationText 的等价物）。
pub(crate) fn invite_expiration_text(expiration_date: i32) -> String {
    if expiration_date <= 0 {
        return crate::i18n::tr_owned("own.common.never_expires");
    }
    let now = unix_now() as i64;
    let seconds = expiration_date as i64 - now;
    if seconds <= 0 {
        return crate::i18n::tr_owned("own.common.expired");
    }
    let days = (seconds + 86_399) / 86_400;
    crate::i18n::tr_fmt("own.profile.days_left", &[days.to_string()])
}

/// chatEvents 回包 → 近期操作事件行（动作胶囊 + 可选的消息卡片）。
///
/// 每个事件按官方文案格式生成完整句子（语言包键 + 操作者 / 参数），并解析附带的
/// 原始消息（删除 / 编辑 / 置顶 / 停止投票）或权限差异正文。返回顺序与 TDLib 一致
/// （新 → 旧），页面展示时再反转成旧 → 新。
pub(crate) fn group_edit_event_rows(
    update: &Value,
    users: &HashMap<i64, UserInfo>,
    chats: &ChatStore,
    channel: bool,
    chat_title: &str,
) -> Vec<GroupEventRow> {
    let Some(events) = update.get("events").and_then(Value::as_array) else {
        return Vec::new();
    };
    events
        .iter()
        .map(|event| group_edit_event_row(event, users, chats, channel, chat_title))
        .collect()
}

/// 原始事件（已存于事件页）按 id 旧 → 新重建行：资料补齐后与首屏解析走同一份格式。
fn group_edit_event_rows_from_raw(
    raw: &[Value],
    users: &HashMap<i64, UserInfo>,
    chats: &ChatStore,
    channel: bool,
    chat_title: &str,
) -> Vec<GroupEventRow> {
    let mut sorted: Vec<&Value> = raw.iter().collect();
    sorted.sort_by_key(|event| json_i64(event, "id").unwrap_or(0));
    let mut rows = Vec::new();
    let mut last_id = i64::MIN;
    for event in sorted {
        let id = json_i64(event, "id").unwrap_or(0);
        if id == last_id {
            continue;
        }
        last_id = id;
        rows.push(group_edit_event_row(
            event, users, chats, channel, chat_title,
        ));
    }
    rows
}

/// 收集事件 JSON 里引用到的用户 id（操作者 / 目标成员 / 原消息发送者 / 审批人等）。
fn event_collect_user_ids(value: &Value, out: &mut Vec<i64>) {
    let mut stack = vec![value];
    while let Some(current) = stack.pop() {
        match current {
            Value::Object(map) => {
                for (key, child) in map {
                    if key == "user_id" || key.ends_with("_user_id") {
                        if let Some(id) = child
                            .as_i64()
                            .or_else(|| child.as_str().and_then(|text| text.parse::<i64>().ok()))
                        {
                            if id > 0 {
                                out.push(id);
                            }
                        }
                    }
                    stack.push(child);
                }
            }
            Value::Array(items) => stack.extend(items.iter()),
            _ => {}
        }
    }
}

/// 事件操作者（用户 / 群组或频道身份）的展示信息。
#[derive(Clone, Debug, Default)]
struct EventActor {
    user_id: i64,
    chat_id: i64,
    name: String,
    photo: Option<AvatarPhoto>,
    accent: u8,
    deleted: bool,
}

fn event_actor_from_member(
    member: Option<&Value>,
    users: &HashMap<i64, UserInfo>,
    chats: &ChatStore,
) -> EventActor {
    let Some(member) = member else {
        return EventActor {
            name: crate::i18n::tr("ChannelAdministrators", "Admins"),
            ..Default::default()
        };
    };
    match member
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "messageSenderUser" => {
            let id = json_i64(member, "user_id").unwrap_or(0);
            match users.get(&id) {
                Some(info) => EventActor {
                    user_id: id,
                    chat_id: 0,
                    name: if info.deleted {
                        crate::i18n::tr("HiddenName", "HiddenName")
                    } else {
                        info.display()
                    },
                    photo: if info.deleted {
                        None
                    } else {
                        info.photo.clone()
                    },
                    accent: info.accent,
                    deleted: info.deleted,
                },
                None => EventActor {
                    user_id: id,
                    name: format!("#{id}"),
                    ..Default::default()
                },
            }
        }
        "messageSenderChat" => {
            let id = json_i64(member, "chat_id").unwrap_or(0);
            match chats.get(id) {
                Some(item) => EventActor {
                    user_id: 0,
                    chat_id: id,
                    name: item.title.clone(),
                    photo: item.photo.clone(),
                    accent: item.accent,
                    deleted: false,
                },
                None => EventActor {
                    chat_id: id,
                    name: format!("#{id}"),
                    ..Default::default()
                },
            }
        }
        _ => EventActor {
            name: crate::i18n::tr("ChannelAdministrators", "Admins"),
            ..Default::default()
        },
    }
}

fn event_user_name(users: &HashMap<i64, UserInfo>, id: i64) -> String {
    if id == 0 {
        return String::new();
    }
    group_edit_user_name(users, id)
}

fn event_sender_name(
    sender: Option<&Value>,
    users: &HashMap<i64, UserInfo>,
    chats: &ChatStore,
) -> String {
    sender
        .map(|member| event_actor_from_member(Some(member), users, chats).name)
        .unwrap_or_default()
}

/// 取语言包模板并填入 un* 实体槽与 {n} 数字槽；语言包里的 ** 只是粗体标记，这里去掉。
fn event_template(
    key: &str,
    fallback: &str,
    un: &[(&str, &str)],
    slots: &[(&str, &str)],
) -> String {
    let mut text = crate::i18n::tr(key, fallback);
    for (token, value) in un {
        text = text.replace(token, value);
    }
    text = text.replace("**", "");
    for (token, value) in slots {
        text = text.replace(token, value);
    }
    text
}

/// 居中动作胶囊的视图（messageCustomServiceAction 走服务消息渲染）。
fn event_service_view(id: i64, date: i64, text: String) -> MessageView {
    MessageView {
        id,
        date,
        content: MessageContent::Service(ServiceMsg {
            kind: "messageCustomServiceAction".to_owned(),
            text: String::new(),
            data: serde_json::json!({ "@type": "messageCustomServiceAction", "text": text }),
            member_names: Vec::new(),
            checklist: None,
        }),
        ..Default::default()
    }
}

/// 以操作者身份发出的文本气泡（权限差异 / 描述与链接正文）。
fn event_actor_text_view(
    id: i64,
    date: i64,
    actor: &EventActor,
    text: String,
    preview: Option<LinkPreview>,
    entities: Vec<TextEntity>,
) -> MessageView {
    MessageView {
        id,
        outgoing: false,
        sender: actor.name.clone(),
        sender_id: if actor.user_id != 0 {
            actor.user_id
        } else {
            actor.chat_id
        },
        sender_chat: actor.chat_id != 0,
        text: text.clone(),
        date,
        content: MessageContent::Text(TextContent {
            text,
            preview,
            entities,
        }),
        read: true,
        accent: actor.accent,
        sender_photo: actor.photo.clone(),
        sender_deleted: actor.deleted,
        ..Default::default()
    }
}

/// 附带原始消息 → 消息卡片视图：统一按入站气泡展示（即使原消息是自己发的），
/// 发送者从原始 sender_id 解析、不沿用操作者。
fn event_message_view(
    raw: &Value,
    id: i64,
    users: &HashMap<i64, UserInfo>,
    chats: &ChatStore,
    chat_title: &str,
) -> Option<MessageView> {
    if raw.get("content").is_none() {
        return None;
    }
    let mut view =
        crate::store::message::message_from_json_with_chat_title(raw, users, Some(chat_title));
    view.id = id;
    view.outgoing = false;
    view.channel_post = false;
    view.reply_to = None;
    view.reply_to_id = 0;
    view.reactions.clear();
    view.reactions_are_tags = false;
    view.inline_keyboard.clear();
    view.inline_keyboard_button = None;
    if view.sender_chat {
        if let Some(chat) = chats.get(view.sender_id) {
            view.sender = chat.title.clone();
            view.sender_photo = chat.photo.clone();
            view.accent = chat.accent;
            view.sender_deleted = false;
        } else if let Some(user) = users.get(&view.sender_id) {
            view.sender = if user.deleted {
                crate::i18n::tr("HiddenName", "HiddenName")
            } else {
                user.display()
            };
            view.sender_photo = if user.deleted {
                None
            } else {
                user.photo.clone()
            };
            view.accent = user.accent;
            view.sender_deleted = user.deleted;
        }
    } else if view.sender_id > 0 {
        match users.get(&view.sender_id) {
            Some(user) => {
                view.sender = if user.deleted {
                    crate::i18n::tr("HiddenName", "HiddenName")
                } else {
                    user.display()
                };
                view.sender_photo = if user.deleted {
                    None
                } else {
                    user.photo.clone()
                };
                view.accent = user.accent;
                view.sender_deleted = user.deleted;
            }
            None => view.sender = format!("#{}", view.sender_id),
        }
    }
    Some(view)
}

fn member_status_type(status: Option<&Value>) -> &str {
    status
        .and_then(|value| value.get("@type"))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn rights_bool(rights: Option<&Value>, key: &str) -> bool {
    rights
        .and_then(|value| value.get(key))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// 管理员权限差异：old_status / new_status 是 chatMemberStatus*，
/// 管理员状态取 rights 逐项比较，输出 + 名称 / - 名称。
fn event_admin_rights_diff(
    old_status: Option<&Value>,
    new_status: Option<&Value>,
    channel: bool,
) -> Vec<String> {
    let old = old_status
        .filter(|value| member_status_type(Some(value)) == "chatMemberStatusAdministrator")
        .and_then(|value| value.get("rights"));
    let new = new_status
        .filter(|value| member_status_type(Some(value)) == "chatMemberStatusAdministrator")
        .and_then(|value| value.get("rights"));
    let mut lines = Vec::new();
    let mut append = |flag: &str, key: &str, fallback: &str| {
        let before = rights_bool(old, flag);
        let after = rights_bool(new, flag);
        if before != after {
            lines.push(format!(
                "{} {}",
                if after { "+" } else { "-" },
                crate::i18n::tr(key, fallback)
            ));
        }
    };
    append(
        "can_change_info",
        if channel {
            "EventLogPromotedChangeChannelInfo"
        } else {
            "EventLogPromotedChangeGroupInfo"
        },
        if channel {
            "Change channel Info"
        } else {
            "Edit group info"
        },
    );
    if channel {
        append(
            "can_post_messages",
            "EventLogPromotedPostMessages",
            "Post messages",
        );
        append(
            "can_edit_messages",
            "EventLogPromotedEditMessages",
            "Edit messages",
        );
    }
    append(
        "can_delete_messages",
        "EventLogPromotedDeleteMessages",
        "Delete messages",
    );
    if channel {
        append(
            "can_post_stories",
            "EventLogPromotedPostStories",
            "Post stories",
        );
        append(
            "can_edit_stories",
            "EventLogPromotedEditStories",
            "Edit stories of others",
        );
        append(
            "can_delete_stories",
            "EventLogPromotedDeleteStories",
            "Delete stories of others",
        );
    }
    append(
        "can_promote_members",
        "EventLogPromotedAddAdmins",
        "Add admins",
    );
    if !channel {
        append(
            "is_anonymous",
            "EventLogPromotedSendAnonymously",
            "Remain Anonymous",
        );
        append(
            "can_restrict_members",
            "EventLogPromotedBanUsers",
            "Ban users",
        );
    }
    append("can_invite_users", "EventLogPromotedAddUsers", "Add users");
    append(
        "can_send_welcome_messages",
        "EventLogPromotedManageWelcomeMessages",
        "Manage welcome messages",
    );
    if !channel {
        append(
            "can_pin_messages",
            "EventLogPromotedPinMessages",
            "Pin messages",
        );
        append("can_manage_tags", "EventLogPromotedEditRank", "Manage tags");
        append(
            "can_manage_topics",
            "EventLogPromotedManageTopics",
            "Manage topics",
        );
        append(
            "can_manage_video_chats",
            "EventLogPromotedManageCall",
            "Manage video chats",
        );
    }
    lines
}

/// 普通成员权限差异：old_perms / new_perms 为 chatPermissions；
/// 缺失的一侧按 old_default / new_default 补默认值（成员限制：普通成员=全允许，封禁=全禁止）。
fn event_member_rights_diff(
    old_perms: Option<&Value>,
    new_perms: Option<&Value>,
    old_default: bool,
    new_default: bool,
) -> Vec<String> {
    let before = |flag: &str| {
        old_perms
            .and_then(|value| value.get(flag))
            .and_then(Value::as_bool)
            .unwrap_or(old_default)
    };
    let after = |flag: &str| {
        new_perms
            .and_then(|value| value.get(flag))
            .and_then(Value::as_bool)
            .unwrap_or(new_default)
    };
    let mut lines = Vec::new();
    let mut append = |flag: &str, key: &str, fallback: &str| {
        let before = before(flag);
        let after = after(flag);
        if before != after {
            lines.push(format!(
                "{} {}",
                if after { "+" } else { "-" },
                crate::i18n::tr(key, fallback)
            ));
        }
    };
    append(
        "can_send_basic_messages",
        "EventLogRestrictedSendMessages",
        "Send messages",
    );
    append(
        "can_send_other_messages",
        "EventLogRestrictedSendStickers",
        "Send stickers & GIFs",
    );
    append(
        "can_send_photos",
        "UserRestrictionsSendPhotos",
        "Send Photos",
    );
    append(
        "can_send_videos",
        "UserRestrictionsSendVideos",
        "Send Videos",
    );
    append("can_send_audios", "UserRestrictionsSendMusic", "Send Music");
    append(
        "can_send_documents",
        "UserRestrictionsSendFiles",
        "Send Files",
    );
    append(
        "can_send_voice_notes",
        "UserRestrictionsSendVoices",
        "Send Voice Messages",
    );
    append(
        "can_send_video_notes",
        "UserRestrictionsSendRound",
        "Send Video Messages",
    );
    append(
        "can_send_polls",
        "EventLogRestrictedSendPolls",
        "Send polls",
    );
    append(
        "can_add_link_previews",
        "EventLogRestrictedSendEmbed",
        "Embed links",
    );
    append(
        "can_react_to_messages",
        "EventLogRestrictedSendReactions",
        "Send Reactions",
    );
    append(
        "can_change_info",
        "EventLogRestrictedChangeInfo",
        "Change info",
    );
    append("can_invite_users", "EventLogPromotedAddUsers", "Add users");
    append(
        "can_pin_messages",
        "EventLogRestrictedPinMessages",
        "Pin messages",
    );
    append("can_edit_tag", "EventLogRestrictedEditRank", "Edit tags");
    append(
        "can_create_topics",
        "EventLogRestrictedCreateTopics",
        "Create topics",
    );
    lines
}

/// 权限差异里使用的侧默认值：普通成员 / 管理员 = 全允许；封禁或被限制 = 以 permissions 为准。
fn status_permissions(status: Option<&Value>) -> Option<&Value> {
    status
        .filter(|value| member_status_type(Some(value)) == "chatMemberStatusRestricted")
        .and_then(|value| value.get("permissions"))
}

fn status_allows(status: Option<&Value>) -> bool {
    !matches!(
        member_status_type(status),
        "chatMemberStatusBanned" | "chatMemberStatusRestricted"
    )
}

fn event_restricted_duration(until: i64) -> String {
    if until <= 0 {
        return crate::i18n::tr("UserRestrictionsUntilForever", "Forever");
    }
    let now = unix_now() as i64;
    let remaining = (until - now).max(0);
    if remaining >= 86_400 {
        let days = (remaining + 86_399) / 86_400;
        crate::i18n::tr_plural("Days", "天", days)
    } else if remaining >= 3_600 {
        let hours = (remaining + 3_599) / 3_600;
        crate::i18n::tr_plural("Hours", "小时", hours)
    } else {
        let minutes = (remaining + 59) / 60;
        crate::i18n::tr_plural("Minutes", "分钟", minutes)
    }
}

fn event_reactions_summary(value: Option<&Value>) -> String {
    let Some(value) = value else {
        return crate::i18n::tr("AllReactions", "All reactions");
    };
    if value.get("@type").and_then(Value::as_str) != Some("chatAvailableReactionsSome") {
        return crate::i18n::tr("AllReactions", "All reactions");
    }
    let items: Vec<String> = value
        .get("reactions")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    if item.get("@type").and_then(Value::as_str) == Some("reactionTypeEmoji") {
                        item.get("emoji").and_then(Value::as_str).map(str::to_owned)
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    if items.is_empty() {
        crate::i18n::tr("NoReactions", "No reactions")
    } else {
        items.join(" ")
    }
}

fn group_edit_event_row(
    event: &Value,
    users: &HashMap<i64, UserInfo>,
    chats: &ChatStore,
    channel: bool,
    chat_title: &str,
) -> GroupEventRow {
    let id = json_i64(event, "id").unwrap_or(0);
    let date = json_i64(event, "date").unwrap_or(0);
    let action = event.get("action").cloned().unwrap_or(Value::Null);
    let actor = event_actor_from_member(event.get("member_id"), users, chats);
    let kind = action
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let action_id = id.wrapping_mul(4).wrapping_neg().wrapping_sub(1);
    let bubble_id = id.wrapping_mul(4).wrapping_neg().wrapping_sub(2);
    let mut action_text = String::new();
    let mut bubble: Option<MessageView> = None;

    match kind {
        "chatEventTitleChanged" => {
            let new_title = json_str(&action, "new_title").unwrap_or_default();
            action_text = event_template(
                "ActionChangedTitle",
                "un1 changed the group name to un2",
                &[("un1", &actor.name), ("un2", new_title)],
                &[],
            );
        }
        "chatEventPhotoChanged" => {
            let has_new = action
                .get("new_photo")
                .is_some_and(|value| !value.is_null());
            action_text = event_template(
                if has_new {
                    "ActionChangedPhoto"
                } else {
                    "ActionRemovedPhoto"
                },
                if has_new {
                    "un1 changed the group photo"
                } else {
                    "un1 removed the group photo"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventDescriptionChanged" => {
            let new_description = json_str(&action, "new_description").unwrap_or_default();
            let old_description = json_str(&action, "old_description").unwrap_or_default();
            action_text = event_template(
                if channel {
                    "EventLogEditedChannelDescription"
                } else {
                    "EventLogEditedGroupDescription"
                },
                if channel {
                    "un1 edited the channel description:"
                } else {
                    "un1 edited the group description:"
                },
                &[("un1", &actor.name)],
                &[],
            );
            if !new_description.trim().is_empty() || !old_description.trim().is_empty() {
                let preview = (!old_description.trim().is_empty()).then(|| LinkPreview {
                    site: crate::i18n::tr(
                        "EventLogPreviousGroupDescription",
                        "Previous description",
                    ),
                    description: old_description.to_owned(),
                    ..Default::default()
                });
                bubble = Some(event_actor_text_view(
                    bubble_id,
                    date,
                    &actor,
                    new_description.to_owned(),
                    preview,
                    Vec::new(),
                ));
            }
        }
        "chatEventUsernameChanged" => {
            let new_username = json_str(&action, "new_username").unwrap_or_default();
            let old_username = json_str(&action, "old_username").unwrap_or_default();
            if new_username.trim().is_empty() {
                action_text = event_template(
                    "EventLogRemovedGroupLink",
                    "un1 removed the group link",
                    &[("un1", &actor.name)],
                    &[],
                );
            } else {
                action_text = event_template(
                    "EventLogChangedGroupLink",
                    "un1 changed the group link:",
                    &[("un1", &actor.name)],
                    &[],
                );
                let link = format!("https://t.me/{}", new_username.trim());
                let preview = (!old_username.trim().is_empty()).then(|| LinkPreview {
                    site: crate::i18n::tr("EventLogPreviousLink", "Previous link"),
                    description: format!("https://t.me/{}", old_username.trim()),
                    ..Default::default()
                });
                let entity = TextEntity {
                    kind: "textEntityTypeUrl".to_owned(),
                    offset: 0,
                    length: link.encode_utf16().count() as i32,
                    url: link.clone(),
                    ..Default::default()
                };
                bubble = Some(event_actor_text_view(
                    bubble_id,
                    date,
                    &actor,
                    link,
                    preview,
                    vec![entity],
                ));
            }
        }
        "chatEventMessageEdited" => {
            let new_raw = action.get("new_message");
            let old_raw = action.get("old_message");
            let edited_is_text = new_raw
                .or(old_raw)
                .and_then(|message| message.pointer("/content/@type"))
                .and_then(Value::as_str)
                == Some("messageText");
            action_text = event_template(
                if edited_is_text {
                    "EventLogEditedMessages"
                } else {
                    "EventLogEditedCaption"
                },
                if edited_is_text {
                    "un1 edited this message:"
                } else {
                    "un1 edited caption:"
                },
                &[("un1", &actor.name)],
                &[],
            );
            let raw = new_raw.or(old_raw);
            if let Some(raw) = raw {
                if let Some(mut view) = event_message_view(raw, bubble_id, users, chats, chat_title)
                {
                    let old_text = old_raw
                        .and_then(|message| message.pointer("/content/text/text"))
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if !old_text.trim().is_empty() {
                        if let MessageContent::Text(text) = &mut view.content {
                            text.preview = Some(LinkPreview {
                                site: crate::i18n::tr(
                                    "EventLogOriginalMessages",
                                    "Original message",
                                ),
                                description: old_text.to_owned(),
                                ..Default::default()
                            });
                        }
                    }
                    bubble = Some(view);
                }
            }
        }
        "chatEventMessageDeleted" => {
            action_text = event_template(
                "EventLogDeletedMessages",
                "un1 deleted this message:",
                &[("un1", &actor.name)],
                &[],
            );
            if let Some(raw) = action.get("message") {
                bubble = event_message_view(raw, bubble_id, users, chats, chat_title);
            }
        }
        "chatEventMessagePinned" => {
            action_text = event_template(
                "EventLogPinnedMessages",
                "un1 pinned this message:",
                &[("un1", &actor.name)],
                &[],
            );
            if let Some(raw) = action.get("message") {
                bubble = event_message_view(raw, bubble_id, users, chats, chat_title);
            }
        }
        "chatEventMessageUnpinned" => {
            action_text = event_template(
                "EventLogUnpinnedMessages",
                "un1 unpinned a message",
                &[("un1", &actor.name)],
                &[],
            );
            if let Some(raw) = action.get("message") {
                bubble = event_message_view(raw, bubble_id, users, chats, chat_title);
            }
        }
        "chatEventPollStopped" => {
            let raw = action.get("message");
            let is_quiz = raw
                .and_then(|message| message.pointer("/content/poll/type/@type"))
                .and_then(Value::as_str)
                == Some("pollTypeQuiz");
            action_text = event_template(
                if is_quiz {
                    "EventLogStopQuiz"
                } else {
                    "EventLogStopPoll"
                },
                if is_quiz {
                    "un1 stopped the quiz:"
                } else {
                    "un1 stopped this poll:"
                },
                &[("un1", &actor.name)],
                &[],
            );
            if let Some(raw) = raw {
                bubble = event_message_view(raw, bubble_id, users, chats, chat_title);
            }
        }
        "chatEventMemberJoined" => {
            action_text = event_template(
                if channel {
                    "EventLogChannelJoined"
                } else {
                    "ActionAddUserSelfMega"
                },
                if channel {
                    "un1 joined the channel"
                } else {
                    "un1 joined the group"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventMemberJoinedByInviteLink" => {
            let folder = action
                .get("via_chat_folder_invite_link")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            action_text = event_template(
                if folder {
                    "ActionInviteUserFolder"
                } else {
                    "ActionInviteUser"
                },
                if folder {
                    "un1 joined the group via folder invite link"
                } else {
                    "un1 joined the group via invite link"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventMemberJoinedByRequest" => {
            action_text = event_template(
                "UserAcceptedToGroupAction",
                "un1 was accepted into the group",
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventMemberLeft" => {
            action_text = event_template(
                if channel {
                    "EventLogLeftChannel"
                } else {
                    "ActionLeftUser"
                },
                if channel {
                    "un1 left the channel"
                } else {
                    "un1 left the group"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventMemberInvited" => {
            let user_id = json_i64(&action, "user_id").unwrap_or(0);
            let target = event_user_name(users, user_id);
            action_text = event_template(
                "ActionAddUser",
                "un1 added un2",
                &[("un1", &actor.name), ("un2", &target)],
                &[],
            );
        }
        "chatEventMemberPromoted" => {
            let user_id = json_i64(&action, "user_id").unwrap_or(0);
            let target = event_user_name(users, user_id);
            let old_status = action.get("old_status");
            let new_status = action.get("new_status");
            let mut text = if member_status_type(new_status) == "chatMemberStatusCreator" {
                event_template(
                    "EventLogChangedOwnership",
                    "transferred ownership to {0}",
                    &[],
                    &[("{0}", &target)],
                )
            } else {
                let mut text = event_template(
                    "EventLogPromoted",
                    "changed privileges of {0}",
                    &[],
                    &[("{0}", &target)],
                );
                let lines = event_admin_rights_diff(old_status, new_status, channel);
                if !lines.is_empty() {
                    text.push_str("\n\n");
                    text.push_str(&lines.join("\n"));
                }
                text
            };
            if text.is_empty() {
                text = crate::i18n::tr_owned("own.profile.changed_administrators");
            }
            bubble = Some(event_actor_text_view(
                bubble_id,
                date,
                &actor,
                text,
                None,
                Vec::new(),
            ));
        }
        "chatEventMemberRestricted" => {
            let target = event_sender_name(action.get("member_id"), users, chats);
            let target = if target.is_empty() {
                event_user_name(users, json_i64(&action, "user_id").unwrap_or(0))
            } else {
                target
            };
            let old_status = action.get("old_status");
            let new_status = action.get("new_status");
            let new_kind = member_status_type(new_status);
            let old_kind = member_status_type(old_status);
            let text = if new_kind == "chatMemberStatusBanned" {
                event_template(
                    "EventLogChannelRestricted",
                    "banned {0}",
                    &[],
                    &[("{0}", &target)],
                )
            } else if new_kind == "chatMemberStatusMember" && old_kind == "chatMemberStatusBanned" {
                event_template(
                    "EventLogChannelUnrestricted",
                    "unbanned {0}",
                    &[],
                    &[("{0}", &target)],
                )
            } else {
                let until = new_status
                    .and_then(|value| json_i64(value, "restricted_until_date"))
                    .unwrap_or(0);
                let duration = event_restricted_duration(until);
                let mut text = event_template(
                    "EventLogRestrictedUntil",
                    "changed permissions for {0}\n\nDuration: {1}",
                    &[],
                    &[("{0}", &target), ("{1}", &duration)],
                );
                let lines = event_member_rights_diff(
                    status_permissions(old_status),
                    status_permissions(new_status),
                    status_allows(old_status),
                    status_allows(new_status),
                );
                if !lines.is_empty() {
                    text.push_str("\n\n");
                    text.push_str(&lines.join("\n"));
                }
                text
            };
            bubble = Some(event_actor_text_view(
                bubble_id,
                date,
                &actor,
                text,
                None,
                Vec::new(),
            ));
        }
        "chatEventPermissionsChanged" => {
            let mut text = event_template(
                "EventLogDefaultPermissions",
                "changed default permissions",
                &[],
                &[],
            );
            let lines = event_member_rights_diff(
                action.get("old_permissions"),
                action.get("new_permissions"),
                false,
                false,
            );
            if !lines.is_empty() {
                text.push_str("\n\n");
                text.push_str(&lines.join("\n"));
            }
            bubble = Some(event_actor_text_view(
                bubble_id,
                date,
                &actor,
                text,
                None,
                Vec::new(),
            ));
        }
        "chatEventMemberTagChanged" => {
            let user_id = json_i64(&action, "user_id").unwrap_or(0);
            let old_tag = json_str(&action, "old_tag").unwrap_or_default();
            let new_tag = json_str(&action, "new_tag").unwrap_or_default();
            let self_change = actor.user_id != 0 && actor.user_id == user_id;
            let target = event_user_name(users, user_id);
            let has_old = !old_tag.trim().is_empty();
            let has_new = !new_tag.trim().is_empty();
            action_text = match (self_change, has_old, has_new) {
                (true, true, true) => event_template(
                    "EventLogRankSelfEdit",
                    "un1 changed their tag from {0} to {1}",
                    &[("un1", &actor.name)],
                    &[("{0}", old_tag), ("{1}", new_tag)],
                ),
                (true, false, true) => event_template(
                    "EventLogRankSelfAdd",
                    "un1 set their tag to {0}",
                    &[("un1", &actor.name)],
                    &[("{0}", new_tag)],
                ),
                (true, true, false) => event_template(
                    "EventLogRankSelfRemove",
                    "un1 removed their {0} tag",
                    &[("un1", &actor.name)],
                    &[("{0}", old_tag)],
                ),
                (false, true, true) => event_template(
                    "EventLogRankEdit",
                    "un1 changed un2’s tag from {0} to {1}",
                    &[("un1", &actor.name), ("un2", &target)],
                    &[("{0}", old_tag), ("{1}", new_tag)],
                ),
                (false, false, true) => event_template(
                    "EventLogRankAdd",
                    "un1 set un2’s tag to {0}",
                    &[("un1", &actor.name), ("un2", &target)],
                    &[("{0}", new_tag)],
                ),
                (false, true, false) => event_template(
                    "EventLogRankRemove",
                    "un1 removed un2’s {0} tag",
                    &[("un1", &actor.name), ("un2", &target)],
                    &[("{0}", old_tag)],
                ),
                _ => String::new(),
            };
        }
        "chatEventAccentColorChanged" => {
            let old_color = json_i64(&action, "old_accent_color_id").unwrap_or(-1);
            let new_color = json_i64(&action, "new_accent_color_id").unwrap_or(-1);
            action_text = event_template(
                "EventLogChangedColor",
                "un1 changed channel color from {0} to {1}",
                &[("un1", &actor.name)],
                &[
                    ("{0}", &old_color.to_string()),
                    ("{1}", &new_color.to_string()),
                ],
            );
        }
        "chatEventProfileAccentColorChanged" => {
            let old_color = json_i64(&action, "old_profile_accent_color_id").unwrap_or(-1);
            let new_color = json_i64(&action, "new_profile_accent_color_id").unwrap_or(-1);
            action_text = event_template(
                "EventLogChangedProfileColorIcon",
                "un1 changed channel profile color and icon from {0} to {1}",
                &[("un1", &actor.name)],
                &[
                    ("{0}", &old_color.to_string()),
                    ("{1}", &new_color.to_string()),
                ],
            );
        }
        "chatEventEmojiStatusChanged" => {
            action_text = crate::i18n::tr_owned("own.profile.changed_the_appearance");
        }
        "chatEventAutomaticTranslationToggled" => {
            let on = action
                .get("has_automatic_translation")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            action_text = event_template(
                if on {
                    "EventLogToggledAutotranslationOn"
                } else {
                    "EventLogToggledAutotranslationOff"
                },
                if on {
                    "un1 enabled auto-translation"
                } else {
                    "un1 disabled auto-translation"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventAvailableReactionsChanged" => {
            let old_value = action.get("old_available_reactions");
            let new_value = action.get("new_available_reactions");
            let old_all = old_value
                .map(|value| {
                    value.get("@type").and_then(Value::as_str) != Some("chatAvailableReactionsSome")
                })
                .unwrap_or(true)
                || old_value
                    .and_then(|value| value.get("reactions"))
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty);
            let new_all = new_value
                .map(|value| {
                    value.get("@type").and_then(Value::as_str) != Some("chatAvailableReactionsSome")
                })
                .unwrap_or(true)
                || new_value
                    .and_then(|value| value.get("reactions"))
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty);
            let old_summary = event_reactions_summary(old_value);
            let new_summary = event_reactions_summary(new_value);
            if old_all || new_all {
                action_text = event_template(
                    "ActionReactionsChanged",
                    "un1 changed chat reactions\nfrom: {0} \nto: {1}",
                    &[("un1", &actor.name)],
                    &[("{0}", &old_summary), ("{1}", &new_summary)],
                );
            } else {
                action_text = event_template(
                    "ActionReactionsChangedList",
                    "un1 changed chat reactions:\n{0}",
                    &[("un1", &actor.name)],
                    &[("{0}", &new_summary)],
                );
            }
        }
        "chatEventBackgroundChanged" => {
            let has_new = action
                .get("new_background")
                .is_some_and(|value| !value.is_null());
            action_text = event_template(
                if has_new {
                    "EventLogChangedWallpaper"
                } else {
                    "EventLogRemovedWallpaper"
                },
                if has_new {
                    "un1 changed channel wallpaper"
                } else {
                    "un1 removed channel wallpaper"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventHasProtectedContentToggled" => {
            let has = action
                .get("has_protected_content")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            action_text = event_template(
                match (has, channel) {
                    (true, true) => "ActionForwardsRestrictedChannel",
                    (true, false) => "ActionForwardsRestrictedGroup",
                    (false, true) => "ActionForwardsEnabledChannel",
                    (false, false) => "ActionForwardsEnabledGroup",
                },
                match (has, channel) {
                    (true, true) => "un1 restricted forwarding from this channel",
                    (true, false) => "un1 restricted forwarding from this group",
                    (false, true) => "un1 enabled forwarding from this channel",
                    (false, false) => "un1 enabled forwarding from this group",
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventSignMessagesToggled" => {
            let on = action
                .get("sign_messages")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            action_text = event_template(
                if on {
                    "EventLogToggledSignaturesOn"
                } else {
                    "EventLogToggledSignaturesOff"
                },
                if on {
                    "un1 enabled signatures"
                } else {
                    "un1 disabled signatures"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventShowMessageSenderToggled" => {
            let on = action
                .get("show_message_sender")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            action_text = event_template(
                if on {
                    "EventLogToggledSignaturesProfilesOn"
                } else {
                    "EventLogToggledSignaturesProfilesOff"
                },
                if on {
                    "un1 enabled author profiles"
                } else {
                    "un1 disabled author profiles"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventStickerSetChanged" => {
            let next = json_i64(&action, "new_sticker_set_id").unwrap_or(0);
            action_text = event_template(
                if next == 0 {
                    "EventLogRemovedStickersSet"
                } else {
                    "EventLogChangedStickersSet"
                },
                if next == 0 {
                    "un1 removed the group sticker set"
                } else {
                    "un1 changed the group sticker set"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventCustomEmojiStickerSetChanged" => {
            let next = json_i64(&action, "new_sticker_set_id").unwrap_or(0);
            action_text = event_template(
                if next == 0 {
                    "EventLogRemovedEmojiPack"
                } else {
                    "EventLogChangedEmojiPack"
                },
                if next == 0 {
                    "un1 removed the group emoji set"
                } else {
                    "un1 changed the group emoji set"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventInvitesToggled" => {
            let on = action
                .get("can_invite_users")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            action_text = event_template(
                if on {
                    "EventLogToggledInvitesOn"
                } else {
                    "EventLogToggledInvitesOff"
                },
                if on {
                    "un1 enabled group invites"
                } else {
                    "un1 disabled group invites"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventIsAllHistoryAvailableToggled" => {
            let on = action
                .get("is_all_history_available")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            action_text = event_template(
                if on {
                    "EventLogToggledInvitesHistoryOn"
                } else {
                    "EventLogToggledInvitesHistoryOff"
                },
                if on {
                    "un1 made the group history visible for new members"
                } else {
                    "un1 made the group history hidden for new members"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventLinkedChatChanged" => {
            let new_id = json_i64(&action, "new_linked_chat_id").unwrap_or(0);
            let old_id = json_i64(&action, "old_linked_chat_id").unwrap_or(0);
            let (target_id, key, fallback) = if new_id != 0 {
                (
                    new_id,
                    if channel {
                        "EventLogChangedLinkedGroup"
                    } else {
                        "EventLogChangedLinkedChannel"
                    },
                    if channel {
                        "un1 made un2 the discussion group for this channel"
                    } else {
                        "un1 linked this group to un2"
                    },
                )
            } else {
                (
                    old_id,
                    if channel {
                        "EventLogRemovedLinkedGroup"
                    } else {
                        "EventLogRemovedLinkedChannel"
                    },
                    if channel {
                        "un1 removed the discussion group un2"
                    } else {
                        "un1 unlinked this group from un2"
                    },
                )
            };
            let target = chats
                .get(target_id)
                .map(|item| item.title.clone())
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| format!("#{target_id}"));
            action_text = event_template(
                key,
                fallback,
                &[("un1", &actor.name), ("un2", &target)],
                &[],
            );
        }
        "chatEventLocationChanged" => {
            let new_location = action.get("new_location").filter(|value| !value.is_null());
            let address = new_location
                .and_then(|value| json_str(value, "address"))
                .unwrap_or_default();
            if !address.trim().is_empty() {
                action_text = event_template(
                    "EventLogChangedLocation",
                    "un1 changed the group location to \"{0}\"",
                    &[("un1", &actor.name)],
                    &[("{0}", address)],
                );
            } else {
                action_text = event_template(
                    "EventLogRemovedLocation",
                    "un1 removed the group location",
                    &[("un1", &actor.name)],
                    &[],
                );
            }
        }
        "chatEventSlowModeDelayChanged" => {
            let delay = json_i64(&action, "new_slow_mode_delay").unwrap_or(0);
            if delay > 0 {
                let unit = if delay < 60 {
                    event_template(
                        "SlowmodeSeconds",
                        "{0}s",
                        &[],
                        &[("{0}", &delay.to_string())],
                    )
                } else if delay < 3_600 {
                    event_template(
                        "SlowmodeMinutes",
                        "{0}m",
                        &[],
                        &[("{0}", &(delay / 60).to_string())],
                    )
                } else {
                    event_template(
                        "SlowmodeHours",
                        "{0}h",
                        &[],
                        &[("{0}", &(delay / 3_600).to_string())],
                    )
                };
                action_text = event_template(
                    "EventLogToggledSlowmodeOn",
                    "un1 set the slow mode timer to {0}",
                    &[("un1", &actor.name)],
                    &[("{0}", &unit)],
                );
            } else {
                action_text = event_template(
                    "EventLogToggledSlowmodeOff",
                    "un1 disabled the slow mode",
                    &[("un1", &actor.name)],
                    &[],
                );
            }
        }
        "chatEventVideoChatCreated" => {
            action_text = event_template(
                if channel {
                    "EventLogStartedLiveStream"
                } else {
                    "EventLogStartedVoiceChat"
                },
                if channel {
                    "un1 started a live stream"
                } else {
                    "un1 started a video chat"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventVideoChatEnded" => {
            action_text = event_template(
                if channel {
                    "EventLogEndedLiveStream"
                } else {
                    "EventLogEndedVoiceChat"
                },
                if channel {
                    "un1 ended the live stream"
                } else {
                    "un1 ended the video chat"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventVideoChatMuteNewParticipantsToggled" => {
            let mute = action
                .get("mute_new_participants")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            action_text = event_template(
                if mute {
                    "EventLogVoiceChatNotAllowedToSpeak"
                } else {
                    "EventLogVoiceChatAllowedToSpeak"
                },
                if mute {
                    "un1 muted new video chat participants"
                } else {
                    "un1 allowed new video chat participants to speak"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventVideoChatParticipantIsMutedToggled" => {
            let participant = event_sender_name(action.get("participant_id"), users, chats);
            let muted = action
                .get("is_muted")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            action_text = event_template(
                if muted {
                    "EventLogVoiceChatMuted"
                } else {
                    "EventLogVoiceChatUnmuted"
                },
                if muted {
                    "un1 muted un2 in a video chat"
                } else {
                    "un1 unmuted un2 in a video chat"
                },
                &[("un1", &actor.name), ("un2", &participant)],
                &[],
            );
        }
        "chatEventVideoChatParticipantVolumeLevelChanged" => {
            let participant = event_sender_name(action.get("participant_id"), users, chats);
            let level = json_i64(&action, "volume_level").unwrap_or(0);
            let percent = (level as f64 / 100.0).round() as i64;
            action_text = event_template(
                "ActionVolumeChanged",
                "un1 changed un2 volume to {0}%",
                &[("un1", &actor.name), ("un2", &participant)],
                &[("{0}", &percent.to_string())],
            );
        }
        "chatEventIsForumToggled" => {
            let on = action
                .get("is_forum")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            action_text = event_template(
                if on {
                    "EventLogSwitchToForum"
                } else {
                    "EventLogSwitchToGroup"
                },
                if on {
                    "un1 enabled topics"
                } else {
                    "un1 disabled topics"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventForumTopicCreated" => {
            let name = action
                .pointer("/topic_info/name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            action_text = event_template(
                "EventLogCreateTopic",
                "un1 created topic un2",
                &[("un1", &actor.name), ("un2", name)],
                &[],
            );
        }
        "chatEventForumTopicDeleted" => {
            let name = action
                .pointer("/topic_info/name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            action_text = event_template(
                "EventLogDeleteTopic",
                "un1 deleted topic un2",
                &[("un1", &actor.name), ("un2", name)],
                &[],
            );
        }
        "chatEventForumTopicEdited" => {
            let old_name = action
                .pointer("/old_topic_info/name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let new_name = action
                .pointer("/new_topic_info/name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            action_text = event_template(
                "EventLogEditTopic",
                "un1 changed topic name from un2 to un3",
                &[("un1", &actor.name), ("un2", old_name), ("un3", new_name)],
                &[],
            );
        }
        "chatEventForumTopicPinned" => {
            let new_name = action
                .pointer("/new_topic_info/name")
                .and_then(Value::as_str);
            let old_name = action
                .pointer("/old_topic_info/name")
                .and_then(Value::as_str);
            if let Some(name) = new_name {
                action_text = event_template(
                    "EventLogPinTopic",
                    "un1 pinned topic un2",
                    &[("un1", &actor.name), ("un2", name)],
                    &[],
                );
            } else if let Some(name) = old_name {
                action_text = event_template(
                    "EventLogUnpinTopic",
                    "un1 unpinned topic un2",
                    &[("un1", &actor.name), ("un2", name)],
                    &[],
                );
            }
        }
        "chatEventForumTopicToggleIsClosed" => {
            let closed = action
                .pointer("/topic_info/is_closed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            action_text = event_template(
                if closed {
                    "TopicClosed2"
                } else {
                    "TopicRestarted2"
                },
                if closed {
                    "{0} closed the topic"
                } else {
                    "{0} reopened the topic"
                },
                &[],
                &[("{0}", &actor.name)],
            );
        }
        "chatEventForumTopicToggleIsHidden" => {
            let hidden = action
                .pointer("/topic_info/is_hidden")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            action_text = event_template(
                if hidden {
                    "TopicHidden2"
                } else {
                    "TopicShown2"
                },
                if hidden {
                    "un1 hid the general topic"
                } else {
                    "un1 unhid the general topic"
                },
                &[("un1", &actor.name)],
                &[],
            );
        }
        "chatEventInviteLinkDeleted" => {
            let link = action
                .pointer("/invite_link/invite_link")
                .and_then(Value::as_str)
                .unwrap_or_default();
            action_text = event_template(
                "ActionDeletedInviteLink",
                "un1 deleted the invite link {0}",
                &[("un1", &actor.name)],
                &[("{0}", link)],
            );
        }
        "chatEventInviteLinkEdited" => {
            let link = action
                .pointer("/new_invite_link/invite_link")
                .or_else(|| action.pointer("/invite_link/invite_link"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            action_text = event_template(
                "ActionEditedInviteLinkToSame",
                "un1 edited invite link {0}",
                &[("un1", &actor.name)],
                &[("{0}", link)],
            );
        }
        "chatEventInviteLinkRevoked" => {
            let link = action
                .pointer("/invite_link/invite_link")
                .and_then(Value::as_str)
                .unwrap_or_default();
            action_text = event_template(
                "ActionRevokedInviteLink",
                "un1 revoked invite link {0}",
                &[("un1", &actor.name)],
                &[("{0}", link)],
            );
        }
        "chatEventActiveUsernamesChanged" | "chatEventHistoryHiddenChanged" => {
            action_text = crate::i18n::tr_owned("own.profile.changed_the_public_link");
        }
        "chatEventHasAggressiveAntiSpamEnabledToggled" => {
            let on = action
                .get("has_aggressive_anti_spam_enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            action_text = format!(
                "{} {}",
                actor.name,
                if on {
                    crate::i18n::tr("ChannelAntiSpam", "Aggressive Anti-Spam")
                } else {
                    crate::i18n::tr("ChannelAntiSpam", "Aggressive Anti-Spam")
                }
            );
        }
        _ => {
            action_text = kind.to_owned();
        }
    }

    let action_view =
        (!action_text.trim().is_empty()).then(|| event_service_view(action_id, date, action_text));
    GroupEventRow {
        id,
        date,
        sender_user_id: actor.user_id,
        sender_chat_id: actor.chat_id,
        action: action_view,
        message: bubble.map(Box::new),
    }
}

/// chatStatistics* 回包 → 概览卡 + 图表（7 日增长 = 成员数当前值 - 前一天值）。
///
/// 入站直接读 JSON（不再做 typed 反序列化）。返回需要补发的异步图表请求
/// (chart_key, graph_token)，由调用方发 getStatisticalGraph。
pub(crate) fn group_edit_apply_stats(
    data: &mut GroupEditData,
    update: &Value,
    users: &HashMap<i64, UserInfo>,
) -> Vec<(String, String)> {
    let kind = json_str(update, "@type").unwrap_or_default();
    if kind != "chatStatisticsChannel" && kind != "chatStatisticsSupergroup" {
        return Vec::new();
    }
    let Some(member_count) = update.get("member_count") else {
        return Vec::new();
    };
    let (current, previous) = statistical_pair(member_count);
    let mut stats = GroupStatsSummary {
        member_count: current.max(0.0) as u32,
        growth_7d: (current - previous).round() as i64,
        ..Default::default()
    };
    if kind == "chatStatisticsChannel" {
        if let Some(value) = update.get("mean_message_view_count") {
            let (views, _) = statistical_pair(value);
            stats.view_count = views.max(0.0) as u64;
        }
    } else {
        if let Some(value) = update.get("message_count") {
            let (messages, _) = statistical_pair(value);
            stats.message_count = messages.max(0.0) as u64;
        }
        if let Some(value) = update.get("viewer_count") {
            let (views, _) = statistical_pair(value);
            stats.view_count = views.max(0.0) as u64;
        }
    }
    data.stats = stats;
    if let Some(period) = update.get("period") {
        data.stat_period_start = json_i64(period, "start_date").unwrap_or(0);
        data.stat_period_end = json_i64(period, "end_date").unwrap_or(0);
    }
    // 概览区的补充趋势值：
    // 频道是「平均浏览 / 分享 / 回应（消息与故事）+ 通知开启比例」，超群是「消息 / 浏览 / 发消息人数」。
    data.stats_trends = group_edit_stats_trends(&kind, update);
    if kind == "chatStatisticsSupergroup" {
        data.top_senders = json_array(update, "top_senders")
            .iter()
            .filter_map(|item| {
                let user_id = json_i64(item, "user_id")?;
                let sent = json_i64(item, "sent_message_count").unwrap_or(0);
                let average = json_i64(item, "average_character_count").unwrap_or(0);
                Some(group_edit_stat_person(
                    users,
                    user_id,
                    sent,
                    format!("{sent} · {average}"),
                ))
            })
            .collect();
        data.top_administrators = json_array(update, "top_administrators")
            .iter()
            .filter_map(|item| {
                let user_id = json_i64(item, "user_id")?;
                let deleted = json_i64(item, "deleted_message_count").unwrap_or(0);
                let banned = json_i64(item, "banned_user_count").unwrap_or(0);
                let restricted = json_i64(item, "restricted_user_count").unwrap_or(0);
                Some(group_edit_stat_person(
                    users,
                    user_id,
                    deleted + banned + restricted,
                    format!("{deleted} · {banned} · {restricted}"),
                ))
            })
            .collect();
        data.top_inviters = json_array(update, "top_inviters")
            .iter()
            .filter_map(|item| {
                let user_id = json_i64(item, "user_id")?;
                let added = json_i64(item, "added_member_count").unwrap_or(0);
                Some(group_edit_stat_person(users, user_id, added, String::new()))
            })
            .collect();
    } else {
        data.top_senders.clear();
        data.top_administrators.clear();
        data.top_inviters.clear();
    }

    // 图表清单：
    // - 频道 12 张（含即时预览互动）
    // - 超级群 8 张
    // 图表标题使用既有统计文案键。
    let specs: &[ChartSpec] = if kind == "chatStatisticsChannel" {
        CHANNEL_CHART_SPECS
    } else {
        SUPERGROUP_CHART_SPECS
    };
    let mut charts = Vec::new();
    let mut requests = Vec::new();
    for spec in specs {
        let Some(value) = update.get(spec.field) else {
            continue;
        };
        let title = crate::i18n::tr_owned(spec.title);
        let (chart, token) = group_edit_chart_from(value, spec.key, &title, spec.axis, spec.kind);
        if let Some(token) = token {
            requests.push((spec.key.to_owned(), token));
        }
        charts.push(chart);
    }
    // statisticalGraphError 的图表不出现在页面上：这里直接剔除，页面只剩能画的图。
    charts.retain(|chart| chart.error.is_none());
    data.charts = charts;
    requests
}

fn group_edit_stat_person(
    users: &HashMap<i64, UserInfo>,
    user_id: i64,
    value: i64,
    detail: String,
) -> GroupStatPerson {
    let name = group_edit_user_name(users, user_id);
    GroupStatPerson {
        user_id,
        accent: theme::avatar_color_index(&name) as u8,
        name,
        photo: group_edit_user_photo(users, user_id),
        value,
        detail,
    }
}

/// chatStatistics* 的 statisticalValue 字段 → 概览趋势行（拿不到就跳过，不画空行）。
fn group_edit_stats_trends(
    kind: &str,
    update: &Value,
) -> Vec<crate::ui::pages::profile_edit::GroupStatTrend> {
    use crate::ui::pages::profile_edit::GroupStatTrend;
    let specs: &[(&str, &str, bool)] = if kind == "chatStatisticsChannel" {
        &[
            (
                "mean_message_view_count",
                "own.common.avg_message_views",
                false,
            ),
            (
                "mean_message_share_count",
                "own.common.avg_message_shares",
                false,
            ),
            (
                "mean_message_reaction_count",
                "own.common.avg_message_reactions",
                false,
            ),
            ("mean_story_view_count", "own.common.avg_story_views", false),
            (
                "mean_story_share_count",
                "own.common.avg_story_shares",
                false,
            ),
            (
                "mean_story_reaction_count",
                "own.common.avg_story_reactions",
                false,
            ),
        ]
    } else {
        &[("sender_count", "own.common.senders", false)]
    };
    let mut out = Vec::new();
    for (field, title, percent) in specs {
        let Some(value) = update.get(*field) else {
            continue;
        };
        let (current, previous) = statistical_pair(value);
        out.push(GroupStatTrend {
            title: crate::i18n::tr_owned(title),
            value: current,
            previous,
            percent: *percent,
        });
    }
    // 频道独有：开启通知的用户占比（0-100，不是 statisticalValue）。
    if kind == "chatStatisticsChannel" {
        if let Some(value) = update
            .get("enabled_notifications_percentage")
            .and_then(Value::as_f64)
        {
            out.push(GroupStatTrend {
                title: crate::i18n::tr_owned("own.common.notifications_enabled"),
                value,
                previous: 0.0,
                percent: true,
            });
        }
    }
    out
}

/// 一张图表的取数规格：TDLib 字段名 → 图表 key / 标题 / X 轴。
struct ChartSpec {
    key: &'static str,
    title: &'static str,
    field: &'static str,
    axis: StatAxis,
    kind: StatSeriesKind,
}

/// 频道图表（12 张）。
const CHANNEL_CHART_SPECS: &[ChartSpec] = &[
    ChartSpec {
        key: "members",
        title: "ChannelMembers",
        field: "member_count_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::Line,
    },
    ChartSpec {
        key: "joins",
        title: "own.common.statspage_graphjoin",
        field: "join_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::Line,
    },
    ChartSpec {
        key: "mute",
        title: "own.common.muted_and_unmuted",
        field: "mute_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::Line,
    },
    ChartSpec {
        key: "view_by_hour",
        title: "own.common.views_by_hour",
        field: "view_count_by_hour_graph",
        axis: StatAxis::Hour,
        kind: StatSeriesKind::Step,
    },
    ChartSpec {
        key: "view_by_source",
        title: "ViewsBySourceChartTitle",
        field: "view_count_by_source_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::StackedBar,
    },
    ChartSpec {
        key: "join_by_source",
        title: "own.common.join_sources",
        field: "join_by_source_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::StackedBar,
    },
    ChartSpec {
        key: "language",
        title: "LanguagesChartTitle",
        field: "language_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::StackedArea,
    },
    ChartSpec {
        key: "interactions",
        title: "own.common.message_views_and_shares",
        field: "message_interaction_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::DualStep,
    },
    ChartSpec {
        key: "instant_view",
        title: "own.common.instant_view_views",
        field: "instant_view_interaction_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::DualStep,
    },
    ChartSpec {
        key: "message_reaction",
        title: "own.common.message_reactions",
        field: "message_reaction_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::StackedBar,
    },
    ChartSpec {
        key: "story_interaction",
        title: "StoryInteractionsChartTitle",
        field: "story_interaction_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::DualStep,
    },
    ChartSpec {
        key: "story_reaction",
        title: "StoryReactionsByEmotionChartTitle",
        field: "story_reaction_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::StackedBar,
    },
];

/// 超级群图表（8 张）。
const SUPERGROUP_CHART_SPECS: &[ChartSpec] = &[
    ChartSpec {
        key: "members",
        title: "ChannelMembers",
        field: "member_count_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::Line,
    },
    ChartSpec {
        key: "joins",
        title: "own.common.statspage_graphjoin",
        field: "join_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::Line,
    },
    ChartSpec {
        key: "join_by_source",
        title: "own.common.join_sources",
        field: "join_by_source_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::StackedBar,
    },
    ChartSpec {
        key: "language",
        title: "LanguagesChartTitle",
        field: "language_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::StackedArea,
    },
    ChartSpec {
        key: "messages",
        title: "own.common.message_content",
        field: "message_content_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::StackedBar,
    },
    ChartSpec {
        key: "action",
        title: "own.common.administrator_actions",
        field: "action_graph",
        axis: StatAxis::Date,
        kind: StatSeriesKind::DualLine,
    },
    ChartSpec {
        key: "day",
        title: "own.common.activity_by_hour",
        field: "day_graph",
        axis: StatAxis::Hour,
        kind: StatSeriesKind::Step,
    },
    ChartSpec {
        key: "week",
        title: "own.common.activity_by_weekday",
        field: "week_graph",
        axis: StatAxis::Weekday,
        kind: StatSeriesKind::Bar,
    },
];

/// statisticalGraph* JSON → 图表槽位；异步图返回 token 供调用方补发请求。
fn group_edit_chart_from(
    value: &Value,
    key: &str,
    title: &str,
    axis: StatAxis,
    kind: StatSeriesKind,
) -> (
    crate::ui::pages::profile_edit::GroupStatChart,
    Option<String>,
) {
    use crate::ui::pages::profile_edit::GroupStatChart;
    let mut chart = GroupStatChart {
        key: key.to_owned(),
        title: title.to_owned(),
        kind,
        axis,
        ..Default::default()
    };
    match json_str(value, "@type") {
        Some("statisticalGraphAsync") => {
            chart.loading = true;
            let token = json_str(value, "token").unwrap_or_default().to_owned();
            (chart, Some(token))
        }
        Some("statisticalGraphData") => {
            if let Some(json) = json_str(value, "json_data") {
                group_edit_parse_graph_data(&mut chart, json);
            }
            (chart, None)
        }
        Some("statisticalGraphError") => {
            chart.error = Some(
                json_str(value, "error_message")
                    .unwrap_or_default()
                    .to_owned(),
            );
            (chart, None)
        }
        _ => (chart, None),
    }
}

/// 解析 TDLib 图表 JSON，保留服务端声明的图形类型、堆叠方式、颜色键与分类标签。
///
/// TDLib 的统计图使用列式结构：`columns` 的每项是 `[id, v1, v2, ...]`，
/// `names` / `colors` / `types` 给出列元信息；时间序列的 x 可能以毫秒或秒传入。
fn group_edit_parse_graph_data(
    chart: &mut crate::ui::pages::profile_edit::GroupStatChart,
    json: &str,
) {
    let Ok(root) = serde_json::from_str::<Value>(json) else {
        return;
    };
    if parse_graph_columnar(&root, chart) {
        return;
    }
    group_edit_parse_graph_data_legacy(chart, json);
}

fn parse_graph_columnar(
    root: &Value,
    chart: &mut crate::ui::pages::profile_edit::GroupStatChart,
) -> bool {
    use crate::ui::pages::profile_edit::GroupStatSeries;
    let column_items = root
        .get("columns")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if !column_items.iter().any(|column| column.is_array()) {
        return false;
    }

    let names = graph_string_map(root, "names");
    let colors = graph_string_map(root, "colors");
    let types = graph_type_map(root);
    let supplied_labels = graph_x_labels(root);
    let mut xs: Vec<f64> = Vec::new();
    let mut labels: Vec<String> = Vec::new();
    let mut raw: Vec<(String, Vec<(usize, f64)>)> = Vec::new();
    let mut max_len = supplied_labels.len();
    for column in column_items {
        let Some(values) = column.as_array() else {
            continue;
        };
        let Some(id) = values.first().and_then(Value::as_str) else {
            continue;
        };
        if id == "x" {
            for (index, value) in values.iter().skip(1).enumerate() {
                let text = value.as_str().unwrap_or("");
                let number = value
                    .as_f64()
                    .or_else(|| text.trim().parse::<f64>().ok())
                    .filter(|number| number.is_finite());
                xs.push(number.unwrap_or(index as f64));
                let label = if text.trim().is_empty() {
                    supplied_labels.get(index).cloned().unwrap_or_default()
                } else {
                    text.to_owned()
                };
                labels.push(label);
            }
            max_len = max_len.max(xs.len());
            continue;
        }
        let mut points = Vec::new();
        for (index, value) in values.iter().skip(1).enumerate() {
            let text = value.as_str().unwrap_or("");
            let number = value
                .as_f64()
                .or_else(|| text.trim().parse::<f64>().ok())
                .filter(|number| number.is_finite());
            if let Some(y) = number {
                points.push((index, y));
            }
        }
        max_len = max_len.max(points.last().map_or(0, |(index, _)| index + 1));
        raw.push((id.to_owned(), points));
    }
    if raw.is_empty() {
        return false;
    }
    if xs.is_empty() {
        xs = (0..max_len).map(|index| index as f64).collect();
    }
    if labels.len() < max_len {
        labels.resize(max_len, String::new());
    }

    let mut series = Vec::new();
    for (series_index, (id, points)) in raw.into_iter().enumerate() {
        let meta = types.get(&id);
        let name = meta
            .and_then(|item| (!item.name.is_empty()).then(|| item.name.clone()))
            .or_else(|| names.get(&id).cloned())
            .unwrap_or_else(|| {
                if series_index == 0 {
                    chart.title.clone()
                } else {
                    id.clone()
                }
            });
        let color = meta
            .and_then(|item| (!item.color.is_empty()).then(|| item.color.clone()))
            .or_else(|| colors.get(&id).cloned());
        let aligned = points
            .into_iter()
            .map(|(index, y)| (xs.get(index).copied().unwrap_or(index as f64), y))
            .collect();
        series.push(GroupStatSeries {
            name,
            color_key: graph_color_key(color.as_deref()),
            points: aligned,
        });
    }
    normalize_graph_axis_x(chart.axis, &mut series);
    series.retain(|item| !item.points.is_empty());
    if series.is_empty() {
        return false;
    }
    let kind = graph_effective_kind(root, &types, chart.kind);
    chart.kind = kind;
    chart.x_labels = if labels.iter().any(|label| !label.trim().is_empty()) {
        labels
    } else {
        Vec::new()
    };
    chart.x_step = graph_time_step(&series);
    chart.series = series;
    chart.loading = false;
    true
}

#[derive(Clone, Default)]
struct GraphColumnMeta {
    name: String,
    color: String,
    kind: String,
}

fn graph_string_map(root: &Value, key: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(map) = root.get(key).and_then(Value::as_object) else {
        return out;
    };
    for (id, value) in map {
        if let Some(text) = value.as_str().filter(|text| !text.is_empty()) {
            out.insert(id.clone(), text.to_owned());
        }
    }
    out
}

fn graph_type_map(root: &Value) -> HashMap<String, GraphColumnMeta> {
    let mut out = HashMap::new();
    let Some(raw) = root.get("types") else {
        return out;
    };
    let entries: Vec<(String, &Value)> = if let Some(map) = raw.as_object() {
        map.iter().map(|(id, value)| (id.clone(), value)).collect()
    } else if let Some(items) = raw.as_array() {
        items
            .iter()
            .filter_map(|item| {
                let id = item.get("id").and_then(Value::as_str)?;
                Some((id.to_owned(), item))
            })
            .collect()
    } else {
        return out;
    };
    for (id, value) in entries {
        let mut meta = GraphColumnMeta::default();
        if let Some(text) = value.as_str() {
            meta.kind = text.to_ascii_lowercase();
        } else if let Some(object) = value.as_object() {
            meta.kind = object
                .get("type")
                .or_else(|| object.get("kind"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_ascii_lowercase();
            meta.name = object
                .get("name")
                .or_else(|| object.get("title"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            meta.color = object
                .get("color")
                .or_else(|| object.get("borderColor"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
        }
        out.insert(id, meta);
    }
    out
}

fn graph_x_labels(root: &Value) -> Vec<String> {
    let raw = root
        .get("labels")
        .and_then(|value| {
            value
                .as_array()
                .or_else(|| value.get("x").and_then(Value::as_array))
        })
        .map(Vec::as_slice)
        .unwrap_or_default();
    raw.iter()
        .map(|value| match value {
            Value::String(text) => text.clone(),
            Value::Number(number) => number.to_string(),
            _ => String::new(),
        })
        .collect()
}

fn graph_color_key(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    let key = raw.split('#').next().unwrap_or_default().trim();
    if key.is_empty() || key.starts_with('#') {
        return None;
    }
    let key = key.to_ascii_lowercase();
    [
        "blue",
        "green",
        "red",
        "golden",
        "lightblue",
        "lightgreen",
        "orange",
        "indigo",
    ]
    .contains(&key.as_str())
    .then_some(key)
}

fn graph_effective_kind(
    root: &Value,
    types: &HashMap<String, GraphColumnMeta>,
    fallback: crate::ui::pages::profile_edit::StatSeriesKind,
) -> crate::ui::pages::profile_edit::StatSeriesKind {
    use crate::ui::pages::profile_edit::StatSeriesKind;
    let stacked = root
        .get("stacked")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let percentage = root
        .get("percentage")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let y_scaled = root
        .get("y_scaled")
        .or_else(|| root.get("yScaled"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let kinds: Vec<&str> = types
        .values()
        .map(|meta| meta.kind.as_str())
        .filter(|kind| !kind.is_empty())
        .collect();
    let has_area = kinds.iter().any(|kind| *kind == "area");
    let has_bar = kinds.iter().any(|kind| *kind == "bar");
    let has_step = kinds.iter().any(|kind| *kind == "step");
    if y_scaled || fallback.is_dual() {
        return if has_step || fallback.is_step() {
            StatSeriesKind::DualStep
        } else {
            StatSeriesKind::DualLine
        };
    }
    let percentage_line = percentage
        && matches!(
            fallback,
            StatSeriesKind::Line | StatSeriesKind::Step | StatSeriesKind::StackedArea
        );
    if has_area || fallback == StatSeriesKind::StackedArea || percentage_line {
        return StatSeriesKind::StackedArea;
    }
    if has_bar || stacked || matches!(fallback, StatSeriesKind::Bar | StatSeriesKind::StackedBar) {
        return if stacked || fallback.is_stacked() || percentage {
            StatSeriesKind::StackedBar
        } else {
            StatSeriesKind::Bar
        };
    }
    if has_step || fallback == StatSeriesKind::Step {
        return StatSeriesKind::Step;
    }
    StatSeriesKind::Line
}

fn group_edit_parse_graph_data_legacy(
    chart: &mut crate::ui::pages::profile_edit::GroupStatChart,
    json: &str,
) {
    use crate::ui::pages::profile_edit::GroupStatSeries;
    let Ok(root) = serde_json::from_str::<Value>(json) else {
        return;
    };
    let names = root.get("names").and_then(Value::as_object);
    let column_items = root
        .get("columns")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let columnar = column_items
        .iter()
        .any(|column| column.as_array().is_some());
    let mut series: Vec<GroupStatSeries> = Vec::new();
    if columnar {
        let mut xs: Vec<f64> = Vec::new();
        let mut raw: Vec<(String, Vec<f64>)> = Vec::new();
        for column in column_items {
            let Some(values) = column.as_array() else {
                continue;
            };
            let Some(id) = values.first().and_then(Value::as_str) else {
                continue;
            };
            let numbers: Vec<f64> = values.iter().skip(1).filter_map(Value::as_f64).collect();
            if id == "x" {
                xs = numbers;
            } else {
                raw.push((id.to_string(), numbers));
            }
        }
        for (index, (id, values)) in raw.into_iter().enumerate() {
            let name = names
                .and_then(|map| map.get(&id))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| if index == 0 { chart.title.clone() } else { id });
            let points = if xs.is_empty() {
                values
                    .into_iter()
                    .enumerate()
                    .map(|(index, y)| (index as f64, y))
                    .collect()
            } else {
                xs.iter().copied().zip(values).collect::<Vec<(f64, f64)>>()
            };
            series.push(GroupStatSeries {
                name,
                color_key: None,
                points,
            });
        }
    } else {
        let columns: Vec<(String, String)> = column_items
            .iter()
            .enumerate()
            .map(|(index, column)| {
                let id = json_str(column, "id")
                    .map(str::to_owned)
                    .unwrap_or_else(|| index.to_string());
                let name = json_str(column, "name")
                    .map(str::to_owned)
                    .or_else(|| {
                        names
                            .and_then(|map| map.get(&id))
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| chart.title.clone());
                (id, name)
            })
            .collect();
        if columns.is_empty() {
            series.push(GroupStatSeries {
                name: chart.title.clone(),
                color_key: None,
                points: Vec::new(),
            });
        } else {
            series.extend(columns.iter().map(|(_, name)| GroupStatSeries {
                name: name.clone(),
                color_key: None,
                points: Vec::new(),
            }));
        }
        let mut rows = 0.0_f64;
        if let Some(items) = root.get("data").and_then(Value::as_array) {
            for row in items {
                let x = row.get("x").and_then(Value::as_f64).unwrap_or_else(|| {
                    let value = rows;
                    rows += 1.0;
                    value
                });
                if let Some(y) = row.get("y").and_then(Value::as_f64) {
                    series[0].points.push((x, y));
                } else if let Some(values) = row.get("values").and_then(Value::as_object) {
                    for (index, (id, _)) in columns.iter().enumerate() {
                        if let Some(y) = values.get(id).and_then(Value::as_f64) {
                            series[index].points.push((x, y));
                        }
                    }
                }
            }
        }
    }
    normalize_graph_axis_x(chart.axis, &mut series);
    series.retain(|item| !item.points.is_empty());
    chart.x_step = graph_time_step(&series);
    chart.series = series;
    chart.loading = false;
}

fn normalize_graph_axis_x(
    axis: crate::ui::pages::profile_edit::StatAxis,
    series: &mut [crate::ui::pages::profile_edit::GroupStatSeries],
) {
    use crate::ui::pages::profile_edit::StatAxis;
    let max_x = series
        .iter()
        .flat_map(|item| item.points.iter().map(|(x, _)| *x))
        .fold(0.0_f64, f64::max);
    if max_x <= 0.0 {
        return;
    }
    for item in series {
        for (x, _) in &mut item.points {
            *x = match axis {
                StatAxis::Date if max_x > 100_000_000_000.0 => *x / 1000.0,
                StatAxis::Hour if max_x > 23.0 && max_x <= 86_400_000.0 => *x / 3_600_000.0,
                StatAxis::Hour if max_x > 86_400_000.0 => {
                    ((*x / 1000.0 + 8.0 * 3600.0).rem_euclid(86_400.0)) / 3600.0
                }
                StatAxis::Weekday if max_x > 6.0 && max_x <= 604_800_000.0 => *x / 86_400_000.0,
                StatAxis::Weekday if max_x > 604_800_000.0 => {
                    let seconds = if max_x > 100_000_000_000.0 {
                        *x / 1000.0
                    } else {
                        *x
                    };
                    let day = (seconds + 8.0 * 3600.0).div_euclid(86_400.0);
                    (day + 3.0).rem_euclid(7.0)
                }
                _ => *x,
            };
        }
    }
}

/// 图表的时间步长 x[1] - x[0]（取第一条序列的第一个间隔）。
///
/// 统计图的 x 是 Unix 秒，小时粒度步长 3600、按天粒度 86400；
/// 但 views_by_hour / week_graph 这类分类图 x 就是 0..23 / 0..6 的序数。
/// 调用方配合 [StatAxis] 决定怎么显示，这里只记录间隔。
fn graph_time_step(series: &[GroupStatSeries]) -> Option<f64> {
    for item in series {
        let mut sorted: Vec<f64> = item.points.iter().map(|(x, _)| *x).collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        if let (Some(first), Some(second)) = (sorted.first(), sorted.get(1)) {
            let step = second - first;
            if step > 0.0 {
                return Some(step);
            }
        }
    }
    None
}

/// statisticalGraphData 异步回包 → 回填对应图表。
///
/// 出错（statisticalGraphError）的图表直接从列表移除，页面不画空图占位。
pub(crate) fn group_edit_apply_graph(data: &mut GroupEditData, chart_key: &str, update: &Value) {
    let Some(index) = data.charts.iter().position(|chart| chart.key == chart_key) else {
        return;
    };
    match json_str(update, "@type") {
        Some("statisticalGraphData") => {
            let chart = &mut data.charts[index];
            if let Some(json) = json_str(update, "json_data") {
                group_edit_parse_graph_data(chart, json);
            }
            chart.loading = false;
            chart.error = None;
        }
        Some("statisticalGraphError") => {
            eprintln!("[group_edit] 统计图表 {chart_key} 加载失败，已从列表移除");
            data.charts.remove(index);
        }
        _ => {}
    }
}

/// statisticalValue JSON → (当前值, 前一天值)；未知构造器按 0 处理。
fn statistical_pair(value: &Value) -> (f64, f64) {
    if json_str(value, "@type") != Some("statisticalValue") {
        return (0.0, 0.0);
    }
    let number = |key: &str| value.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    (number("value"), number("previous_value"))
}

/// chatBoostStatus 回包 → 助推等级 / 数量 / 链接 / 我的助推位。
pub(crate) fn group_edit_apply_boost(data: &mut GroupEditData, update: &Value) {
    if let Some(value) = json_i32(update, "level") {
        data.boost_level = value.max(0) as u32;
    }
    if let Some(value) = json_i32(update, "boost_count") {
        data.boost_count = value.max(0) as u32;
    }
    if let Some(value) = json_i32(update, "next_level_boost_count") {
        data.next_level_boost_count = value.max(0) as u32;
    }
    if let Some(value) = json_i32(update, "current_level_boost_count") {
        data.current_level_boost_count = value.max(0) as u32;
    }
    if let Some(url) = json_str(update, "boost_url") {
        let url = url.trim().to_owned();
        if !url.is_empty() {
            // boost_url 是管理员可见的兜底链接；getChatBoostLink 的回包优先覆盖它。
            if data.boost_link.is_empty() {
                data.boost_link = url.clone();
            }
            data.boost_url = url;
        }
    }
    if let Some(items) = update.get("applied_slot_ids").and_then(Value::as_array) {
        data.boost_applied = !items.is_empty();
    }
}

/// chatBoostFeatures 回包 → 自动翻译所需等级 + 各等级解锁的功能清单。
pub(crate) fn group_edit_apply_boost_features(data: &mut GroupEditData, update: &Value) {
    if let Some(value) = json_i32(update, "min_automatic_translation_boost_level") {
        data.min_auto_translate_level = value.max(0) as u32;
    }
    let mut by_level: Vec<(u32, Vec<String>)> = Vec::new();
    if let Some(items) = update.get("features").and_then(Value::as_array) {
        for feature in items {
            if json_str(feature, "@type") != Some("chatBoostLevelFeatures") {
                continue;
            }
            let level = json_i32(feature, "level").unwrap_or(0).max(0) as u32;
            let mut perks = Vec::new();
            let mut push = |title: &str, field: &str| {
                if let Some(count) = json_i32(feature, field) {
                    if count > 0 {
                        perks.push(crate::i18n::tr_named(
                            title,
                            &[("count", &count.to_string())],
                        ));
                    }
                }
            };
            push("own.common.count_stories_per_day", "story_per_day_count");
            push(
                "own.common.count_custom_emoji_responses",
                "custom_emoji_reaction_count",
            );
            push("own.common.count_title_colors", "title_color_count");
            push(
                "own.common.count_profile_photo_colors",
                "profile_accent_color_count",
            );
            push("own.common.count_background_colors", "accent_color_count");
            push(
                "own.common.count_chat_theme_backgrounds",
                "chat_theme_background_count",
            );
            let mut flag = |field: &str, title: &str| {
                if feature.get(field).and_then(Value::as_bool) == Some(true) {
                    perks.push(crate::i18n::tr_owned(title));
                }
            };
            flag("can_set_custom_background", "own.common.custom_wallpaper");
            flag(
                "can_set_custom_emoji_sticker_set",
                "own.common.custom_emoji_sticker_set",
            );
            flag("can_enable_automatic_translation", "AutomaticTranslation");
            flag("can_recognize_speech", "PremiumPreviewVoiceToText");
            flag(
                "can_disable_sponsored_messages",
                "own.common.no_sponsored_messages",
            );
            if !perks.is_empty() {
                by_level.push((level, perks));
            }
        }
    }
    by_level.sort_by_key(|(level, _)| *level);
    data.boost_perks_by_level = by_level;
}

/// chatBoosts / foundChatBoosts 回包 → 助推者列表（用户姓名由 users 表每帧刷新）。
///
/// 分页：`next_offset` 非空表示还有下一页（「加载更多」用），
/// `total_count` 是全部助推数（标题里显示）。
pub(crate) fn group_edit_apply_boosters(data: &mut GroupEditData, update: &Value, append: bool) {
    use crate::ui::pages::profile_edit::GroupBoostRow;
    data.boosters_loading = false;
    let Some(items) = update.get("boosts").and_then(Value::as_array) else {
        return;
    };
    data.boosters_next_offset = json_str(update, "next_offset")
        .unwrap_or_default()
        .to_owned();
    if let Some(total) = json_i32(update, "total_count") {
        data.boosters_total_count = total.max(0) as u32;
    }
    let mut rows = Vec::new();
    for item in items {
        if json_str(item, "@type") != Some("chatBoost") {
            continue;
        }
        let count = json_i32(item, "count").unwrap_or(1).max(1);
        let id = json_str(item, "id").unwrap_or_default().to_owned();
        let source = item.get("source");
        let user_id = source
            .and_then(|value| json_i64(value, "user_id"))
            .unwrap_or(0);
        let start_date = json_i32(item, "start_date").unwrap_or(0);
        let name = if user_id > 0 {
            format!("#{user_id}")
        } else {
            crate::i18n::tr_owned("own.common.anonymous_user")
        };
        rows.push(GroupBoostRow {
            id,
            user_id,
            accent: (user_id.rem_euclid(8)) as u8,
            photo: None,
            name,
            count,
            date: boost_date_text(start_date),
        });
    }
    if append {
        // 分页追加：按 chatBoost.id 去重（TDLib 翻页时可能出现重叠页）。
        for row in rows {
            if !data.boosters.iter().any(|item| item.id == row.id) {
                data.boosters.push(row);
            }
        }
    } else {
        data.boosters = rows;
    }
}

/// chatBoostLink 回包 → 「分享链接」卡上的链接（复制 / 分享用）。
///
/// 失败（非管理员 / 群不支持）由 [App::handle_group_edit_response_error] 收口，
/// 这里只负责在拿到 link 后关掉加载态。
pub(crate) fn group_edit_apply_boost_link(data: &mut GroupEditData, update: &Value) {
    data.boost_link_loading = false;
    let Some(link) = json_str(update, "link") else {
        return;
    };
    let link = link.trim();
    if !link.is_empty() {
        data.boost_link = link.to_owned();
    }
}

/// chatBoostSlots 回包 → 可用助推位个数（currently_boosted_chat_id == 0 的数量）。
pub(crate) fn group_edit_apply_boost_slots(data: &mut GroupEditData, update: &Value) {
    let Some(items) = update.get("slots").and_then(Value::as_array) else {
        return;
    };
    let free = items
        .iter()
        .filter(|slot| {
            json_str(slot, "@type") == Some("chatBoostSlot")
                && json_i64(slot, "currently_boosted_chat_id").unwrap_or(0) == 0
        })
        .count() as u32;
    data.boost_free_slots = Some(free);
}

/// 从 chatBoostSlots 回包取第一个可用 slot_id（boostChat 只能一个 slot 一次）。
fn group_edit_first_free_slot(update: &Value) -> Option<i32> {
    update
        .get("slots")
        .and_then(Value::as_array)?
        .iter()
        .find(|slot| {
            json_str(slot, "@type") == Some("chatBoostSlot")
                && json_i64(slot, "currently_boosted_chat_id").unwrap_or(0) == 0
        })
        .and_then(|slot| json_i32(slot, "slot_id"))
}

/// Unix 秒 → YYYY-MM-DD（助推时间；按 UTC+8 近似）。
fn boost_date_text(ts: i32) -> String {
    if ts <= 0 {
        return String::new();
    }
    let days = (ts as i64 + 8 * 3600) / 86_400;
    let (year, month, day) = civil_date(days);
    format!("{year}-{month:02}-{day:02}")
}

/// 1970-01-01 起的天数 → (年, 月, 日)。
fn civil_date(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (year + if month <= 2 { 1 } else { 0 }, month, day)
}

/// ChatItem → 页面群类型。
pub(crate) fn group_kind_of(item: &ChatItem) -> GroupKind {
    match item.kind {
        ChatKind::Channel => GroupKind::Channel,
        ChatKind::Group if item.supergroup_id.is_some() => GroupKind::Supergroup,
        ChatKind::Group => GroupKind::BasicGroup,
        _ => GroupKind::Supergroup,
    }
}
