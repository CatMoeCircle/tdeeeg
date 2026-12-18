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

use crate::store::models::{AvatarPhoto, ChatKind};
use crate::tdlib::api::td_api as td;

/// 邀请链接分页大小 / 翻页上限。
const INVITE_LINKS_PAGE_SIZE: i32 = 100;
const INVITE_LINKS_MAX_PAGES: u32 = 20;
use crate::tdlib::api::TdRequest;
use crate::ui::pages::profile_edit::{
    self as pe, AdminRights, GroupChatChoice, GroupEditAction, GroupEditData, GroupEditPage,
    GroupEditState, GroupEventRow, GroupInviteLinkRow, GroupKind, GroupMemberRow, GroupPermissions,
    GroupStatSeries, GroupStatsSummary, ReactionsMode, StatAxis, TopicsLayout, ABOUT_DEFAULT_MAX,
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
}

impl App {
    /// 打开会话的群 / 频道编辑页（路由 group/:id/edit）。
    ///
    /// **第二层防御**：页面侧已经不渲染编辑入口（ProfileData::can_edit_chat_info），
    /// 这里再按同一份判定挡一次——直达路由 / 别处误发的 EditChat 都必须被拒绝，
    /// 否则「不是管理员也能进编辑群信息」还会从别的路径复现。
    pub(crate) fn open_group_edit(&mut self, chat_id: i64) {
        if !self.can_edit_chat_info_for(chat_id) {
            // 没有「拒绝进入编辑页」的自有文案（它的做法是直接不渲染入口）
            // 所以这里保留自有中文兜底，不去猜 key（见 docs/changes）。
            crate::ui::components::toast::error(crate::i18n::tr_own(
                "只有群组管理员可以编辑群信息",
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
            }
        }
    }

    /// 会话 → 是否有权改群信息（[open_group_edit] 的第二层防御用）。
    ///
    /// 数据来源与资料页完全同源：会话类型来自 ChatItem，成员身份 + 权限位来自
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
                crate::ui::components::toast::success(crate::i18n::web(
                    "boostPage.linkCopied",
                    "助推链接已复制",
                ));
            } else if !self.group_edit.data.boost_link_loading {
                // 请求已结束但没拿到链接：失败已在错误分支提示过，这里只清标记。
                self.group_edit.boost_link_copy_pending = false;
            }
        }
        let outcome = pe::group_edit_page(ui, &self.group_edit.data, &mut self.group_edit.state);
        if outcome.back {
            self.close_group_edit();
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
                if self.group_edit.data.kind.is_true_supergroup()
                    && self.group_edit_once(format!("events:{chat_id}"))
                {
                    self.request_group_edit_event_log(chat_id);
                }
            }
            GroupEditPage::Stats => {
                // 先看 can_get_statistics，无权限显示 noAccess。
                if self.group_edit.loaded_applied && !self.group_edit.data.can_get_statistics {
                    crate::ui::components::toast::info(crate::i18n::web(
                        "statsPage.noAccess",
                        "没有查看统计的权限",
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
                }
            }
            GroupEditPage::Members => {
                // 成员页 = contacts + bots + recent 三路合并去重。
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
                    let _ = self.group_edit_load(
                        format!("group_edit:load:members_recent:{chat_id}"),
                        td::get_supergroup_members(supergroup_id, 0, 100)
                            .filter(td::SupergroupMembersFilter::supergroupMembersFilterRecent),
                    );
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
        // 默认 15 个过滤器全开，from_event_id 0 / limit 50。
        let filters = td::ChatEventLogFilters::chatEventLogFilters {
            message_edits: true,
            message_deletions: true,
            message_pins: true,
            member_joins: true,
            member_leaves: true,
            member_invites: true,
            member_promotions: true,
            member_restrictions: true,
            member_tag_changes: true,
            info_changes: true,
            setting_changes: true,
            invite_link_changes: true,
            video_chat_changes: true,
            forum_changes: true,
            subscription_extensions: true,
        };
        let _ = self.group_edit_load(
            format!("group_edit:load:events:{chat_id}"),
            td::get_chat_event_log(chat_id, String::new(), 0, 50, Vec::new()).filters(filters),
        );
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
            if group_edit_apply_navigation(&mut self.group_edit.state, &action) {
                if let GroupEditAction::Open(page) = &action {
                    let page = *page;
                    self.ensure_group_edit_page(page);
                }
                continue;
            }
            match action {
                GroupEditAction::Back => self.close_group_edit(),
                GroupEditAction::OpenPhotoEditor => self.pick_group_edit_photo(),
                GroupEditAction::SaveType { public, username } => {
                    self.save_group_edit_type(public, username)
                }
                GroupEditAction::CreateDiscussion => self.create_group_edit_discussion(),
                GroupEditAction::Retry => self.retry_group_edit(),
                GroupEditAction::Copy(text) => ctx.copy_text(text),
                // 「编辑邀请链接」由页面内弹窗完成，保存时走 SaveInviteLink。
                GroupEditAction::EditInviteLink(_) => {
                    crate::ui::components::toast::info(crate::i18n::web(
                        "inviteLinkEdit.openHint",
                        "在弹窗里填写链接名称和人数上限",
                    ));
                }
                // 助推页的「分享链接」/「加载更多」/「助推」是多步链路（含前置请求与
                // 非 Premium 分支），不走纯映射表。
                GroupEditAction::CopyBoostLink => self.copy_group_edit_boost_link(&ctx),
                GroupEditAction::LoadMoreBoosters => self.load_more_group_edit_boosters(),
                GroupEditAction::BoostChat => self.boost_group_edit_chat(),
                GroupEditAction::OpenMemberProfile(user_id) => {
                    // 成员行点击 / 右键「查看资料」：走资料页，不留在编辑页。
                    self.open_profile_by_user_id(user_id);
                }
                action => self.send_group_edit_action_requests(action),
            }
        }
    }

    /// 动作 → 请求：纯映射（单测覆盖 key 与请求名），需要 多步链路的动作在这里特判。
    fn send_group_edit_action_requests(&mut self, action: GroupEditAction) {
        // 第二层防御（V1）：权限判定与 UI 菜单同源（pe::member_menu_actions）。
        // 菜单只渲染允许的条目，但直达路由 / 其它入口也可能产出这些动作，执行端再判一次。
        if !self.group_edit_action_allowed(&action) {
            crate::ui::components::toast::error(crate::i18n::web(
                "groupEdit.noRights",
                "没有执行该操作的权限",
            ));
            eprintln!("[group_edit] 拒绝成员动作（权限判定未通过）：{action:?}");
            return;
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
                    self.note_group_edit_root_save_done(&crate::i18n::web(
                        "groupEdit.saved",
                        "已保存",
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

    /// 头像编辑：rfd 选图后 setChatPhoto（与设置页编辑资料头像同一条路径）。
    fn pick_group_edit_photo(&mut self) {
        let chat_id = self.group_edit.data.chat_id;
        if !self.group_edit.data.can_change_info {
            crate::ui::components::toast::warning(crate::i18n::web(
                "groupEdit.noPermission",
                "没有修改权限",
            ));
            return;
        }
        let Some(path) = crate::filedlg::FileDialog::new()
            .add_filter("Image", &["jpg", "jpeg", "png", "webp"])
            .pick_file()
        else {
            return;
        };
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
                crate::ui::components::toast::error(crate::i18n::web(
                    "groupEdit.usernameRequired",
                    "公开链接需要填写用户名",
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
            crate::ui::components::toast::warning(crate::i18n::web(
                "groupEdit.stillLoading",
                "群信息还没加载完，请稍后再试",
            ));
            return;
        }
        if !public {
            // 转为私密：直接 setSupergroupUsername('') + 尾巴请求。
            self.send_group_edit_type_tail(supergroup_id);
            return;
        }
        if username.is_empty() {
            crate::ui::components::toast::error(crate::i18n::web(
                "groupEdit.usernameRequired",
                "公开链接需要填写用户名",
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
            crate::ui::components::toast::warning(crate::i18n::web(
                "groupEdit.discussionNeedsChannel",
                "只有频道可以创建讨论组",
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
            crate::ui::components::toast::success(crate::i18n::web(
                "boostPage.linkCopied",
                "助推链接已复制",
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
            crate::ui::components::toast::error(crate::i18n::web(
                "boostPage.premiumNeeded",
                "只有 Telegram Premium 订阅者可以助推群组 / 频道",
            ));
            eprintln!("[group_edit] 拒绝助推 chat_id={chat_id}（非 Premium）");
            return;
        }
        if self.group_edit.data.boost_applied {
            crate::ui::components::toast::info(crate::i18n::web(
                "boostPage.alreadyBoosted",
                "你已经助推过这个群组 / 频道",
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
        if key.starts_with("group_edit:load:") {
            // 与 handle_group_edit_response_error 同口径：清 pending，必要时显示错误行。
            self.group_edit.pending.remove(key);
            self.group_edit.data.loading = !self.group_edit.pending.is_empty();
            eprintln!("[tdlib] 编辑页请求超时 ({key})");
            return;
        }
        if key.starts_with("group_edit:act:boost_link:") {
            self.group_edit.data.boost_link_loading = false;
            crate::ui::components::toast::error(crate::i18n::web(
                "boostPage.linkFailed",
                "获取助推链接失败",
            ));
            return;
        }
        if key.starts_with("group_edit:boosters_more:")
            || key.starts_with("group_edit:load:boosts:")
        {
            self.group_edit.data.boosters_loading = false;
            crate::ui::components::toast::error(crate::i18n::web(
                "groupEdit.loadFailed",
                "加载失败",
            ));
            return;
        }
        if key.starts_with("group_edit:act:boost_chat:") {
            crate::ui::components::toast::error(crate::i18n::web(
                "boostPage.noFreeSlot",
                "没有可用的助推位：你的 Premium 助推位都已经用在别的群了",
            ));
            return;
        }
        // 其它动作请求超时与错误同口径：toast 原始超时文案。
        crate::ui::components::toast::error(crate::i18n::web("groupEdit.saveFailed", "保存失败"));
        eprintln!("[tdlib] 编辑页动作超时 ({key})");
    }

    /// 成员 / 管理员 / 黑名单 / 助推者 / 管理员弹窗共用的用户资料刷新
    /// （姓名、强调色与头像随时可能随 updateUser 到达）。
    fn refresh_group_edit_member_names(&mut self) {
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
                .chain(data.banned.iter())
            {
                want(row.id);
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
            fix(&mut data.banned);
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
            for row in data.event_log.iter_mut() {
                if row.sender_user_id <= 0 {
                    continue;
                }
                let Some(info) = users.get(&row.sender_user_id) else {
                    continue;
                };
                let actor = if info.deleted {
                    crate::i18n::web("groupEdit.deletedAccount", "已注销账户")
                } else {
                    info.display()
                };
                if !actor.is_empty() && row.actor != actor {
                    row.actor = actor;
                }
                let photo = if info.deleted {
                    None
                } else {
                    info.photo.as_ref()
                };
                if row.photo.as_ref() != photo {
                    // 事件行快照跨帧持有，仅在用户表头像变化时复制（H11：跨帧拥有数据）。
                    row.photo = photo.cloned();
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
            for row in self.group_edit.data.event_log.iter_mut() {
                if row.sender_chat_id == 0 {
                    continue;
                }
                let Some(item) = chats.get(row.sender_chat_id) else {
                    continue;
                };
                if !item.title.is_empty() && row.actor != item.title {
                    row.actor = item.title.clone();
                }
                if row.photo != item.photo {
                    // 事件行快照跨帧持有，仅在会话头像变化时复制（H11：跨帧拥有数据）。
                    row.photo = item.photo.clone();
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
        if extra.starts_with("group_edit:load:") {
            self.group_edit_load_done(extra);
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
            "chatEvents" => self.handle_group_edit_events(update),
            "chatStatisticsChannel" | "chatStatisticsSupergroup" => {
                let chat_id = self.group_edit.data.chat_id;
                let requests = {
                    let data = &mut self.group_edit.data;
                    group_edit_apply_stats(data, update)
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
                        crate::ui::components::toast::error(crate::i18n::web(
                            "boostPage.noFreeSlot",
                            "没有可用的助推位：你的 Premium 助推位都已经用在别的群了",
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
            let data = &mut self.group_edit.data;
            group_edit_apply_dm_supergroup(data, update);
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
        let recent = extra.contains(":load:members_recent:");
        if contacts || bots || recent {
            if contacts {
                self.group_edit.members_contacts = rows;
            } else if bots {
                self.group_edit.members_bots = rows;
            } else {
                self.group_edit.members_recent = rows;
            }
            // 合并顺序 contacts → bots → recent，按 user id 去重。
            let mut merged: Vec<GroupMemberRow> = Vec::new();
            for row in self
                .group_edit
                .members_contacts
                .iter()
                .chain(self.group_edit.members_bots.iter())
                .chain(self.group_edit.members_recent.iter())
            {
                if !merged.iter().any(|existing| existing.id == row.id) {
                    merged.push(row.clone());
                }
            }
            self.group_edit.data.members = merged;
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
        let last = json_array(update, "invite_links").last().map(|item| {
            (
                json_i32(item, "date").unwrap_or(0),
                json_str(item, "invite_link").unwrap_or_default().to_owned(),
            )
        });
        {
            let data = &mut self.group_edit.data;
            for row in rows {
                if data
                    .invite_links
                    .iter()
                    .any(|existing| existing.invite_link == row.invite_link)
                {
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
        let Some(row) = group_edit_invite_row_from_json(update) else {
            return;
        };
        let is_edit = extra.contains(":act:edit_link:");
        let data = &mut self.group_edit.data;
        // 新建链接是普通邀请链接，不能覆盖 full info 里的主邀请链接（列表里单独一行）。
        if is_edit {
            if let Some(existing) = data
                .invite_links
                .iter_mut()
                .find(|existing| existing.invite_link == row.invite_link)
            {
                *existing = row;
            } else {
                data.invite_links.push(row);
            }
        } else {
            data.invite_links.push(row);
        }
        data.invite_links_count = data.invite_links.len() as u32;
        let toast = if is_edit {
            // 编辑成功 toast inviteLinkEdit.toastSaved
            crate::i18n::web("inviteLinkEdit.toastSaved", "已保存")
        } else {
            // 新建成功 toast inviteLinkEdit.toastCreated
            crate::i18n::web("inviteLinkEdit.toastCreated", "链接已创建")
        };
        crate::ui::components::toast::success(toast);
    }

    fn handle_group_edit_events(&mut self, update: &Value) {
        let users = &self.users;
        let chats = &self.chats;
        let rows = group_edit_event_rows(update, users, chats);
        self.group_edit.data.event_log = rows;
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
                crate::i18n::web("groupEdit.usernameInvalid", "用户名格式无效")
            }
            "checkChatUsernameResultUsernameOccupied" => {
                crate::i18n::web("groupEdit.usernameOccupied", "用户名已被占用")
            }
            "checkChatUsernameResultPublicChatsTooMany" => {
                crate::i18n::web("groupEdit.usernameTooMany", "公开用户名数量已达上限")
            }
            "checkChatUsernameResultPublicGroupsUnavailable" => {
                crate::i18n::web("groupEdit.usernameUnavailable", "当前账号不能加入公开群组")
            }
            _ => crate::i18n::web("groupEdit.usernameCheckFailed", "用户名检查失败"),
        };
        crate::ui::components::toast::error(reason);
    }

    pub(super) fn handle_group_edit_response_error(&mut self, extra: &str, message: &str) {
        if extra.starts_with("group_edit:load:") {
            self.group_edit.pending.remove(extra);
            // 关键整包失败才在页面显示错误行；列表类失败只写日志（避免一屏 error）。
            let critical = extra.starts_with("group_edit:load:chat:")
                || extra.starts_with("group_edit:load:sg:")
                || extra.starts_with("group_edit:load:sgfull:")
                || extra.starts_with("group_edit:load:bgfull:");
            if critical {
                self.group_edit_fail_loading(message);
            } else {
                self.group_edit.data.loading = !self.group_edit.pending.is_empty();
            }
            eprintln!("[tdlib] 编辑页请求失败 ({extra}): {message}");
            if critical {
                crate::ui::components::toast::error(format!(
                    "{}：{message}",
                    crate::i18n::web("groupEdit.loadFailed", "加载群信息失败")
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
                crate::i18n::web("boostPage.linkFailed", "获取助推链接失败")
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
        // 各页 catch 分支统一 toast e?.message || t('lng_settings_save')：
        // 有 TDLib 原始错误就直接显示，不要自己加「操作失败：」前缀。
        if message.trim().is_empty() {
            crate::ui::components::toast::error(crate::i18n::web(
                "groupEdit.saveFailed",
                "保存失败",
            ));
        } else {
            crate::ui::components::toast::error(message);
        }
    }

    /// 成功回包（@type = ok）：按动作 key 更新本地只读数据并 toast。
    fn note_group_edit_action_ok(&mut self, extra: &str) {
        let saved = crate::i18n::web("groupEdit.saved", "已保存");
        if extra.starts_with("group_edit:act:title:") {
            self.group_edit.data.title = self.group_edit.state.title.trim().to_owned();
            self.note_group_edit_root_save_done(&saved);
        } else if extra.starts_with("group_edit:act:desc:") {
            self.group_edit.data.description = self.group_edit.state.about.trim().to_owned();
            self.note_group_edit_root_save_done(&saved);
        } else if extra.starts_with("group_edit:act:photo:") {
            crate::ui::components::toast::success(crate::i18n::web(
                "groupEdit.photoUpdated",
                "头像已更新",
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
        } else if extra.starts_with("group_edit:act:type_join_to_send:")
            || extra.starts_with("group_edit:act:type_join_by_request:")
            || extra.starts_with("group_edit:act:type_protected:")
        {
            // 类型页保存的尾巴请求：整页只 toast 一次，这里不重复提示。
        } else if extra.starts_with("group_edit:act:perms:") {
            self.group_edit.data.permissions = self.group_edit.state.permissions.clone();
            crate::ui::components::toast::success(saved);
        } else if extra.starts_with("group_edit:act:slow:")
            || extra.starts_with("group_edit:act:paid:")
            || extra.starts_with("group_edit:act:unrestrict:")
        {
            // 与权限主页同一动作拆成多条请求：只由主请求 toast，避免重复。
            self.group_edit.data.permissions.slow_mode_delay =
                self.group_edit.state.permissions.slow_mode_delay;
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
        } else if extra.starts_with("group_edit:act:profile_accent:") {
            self.group_edit.data.profile_accent_color_id = self.group_edit.state.profile_color;
            crate::ui::components::toast::success(saved);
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
            crate::ui::components::toast::success(crate::i18n::web(
                "groupEdit.discussionCreated",
                "讨论组已创建并关联",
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
            crate::ui::components::toast::success(crate::i18n::web(
                "groupEdit.discussionLinked",
                "已关联讨论组",
            ));
        } else if extra.starts_with("group_edit:act:unlink:") {
            self.group_edit.data.linked_chat_id = 0;
            self.group_edit.data.linked_chat_title.clear();
            self.group_edit.data.linked_chat_photo = None;
            self.group_edit.linked_supergroup_id = 0;
            crate::ui::components::toast::success(crate::i18n::web(
                "groupEdit.discussionUnlinked",
                "已取消关联",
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
            crate::ui::components::toast::success(crate::i18n::web(
                "inviteLinkEdit.revoked",
                "已撤销邀请链接",
            ));
        } else if extra.starts_with("group_edit:act:leave:") {
            let chat_id = self.group_edit.data.chat_id;
            crate::ui::components::toast::success(crate::i18n::web("groupEdit.left", "已退出群组"));
            self.after_group_edit_removed(chat_id);
        } else if extra.starts_with("group_edit:act:delete:") {
            let chat_id = self.group_edit.data.chat_id;
            crate::ui::components::toast::success(crate::i18n::web("groupEdit.deleted", "已删除"));
            self.after_group_edit_removed(chat_id);
        } else if extra.starts_with("group_edit:act:admin:") {
            crate::ui::components::toast::success(crate::i18n::tr("EditAdminRights", "管理员权限"));
            self.reload_group_edit_members();
        } else if extra.starts_with("group_edit:act:boost_slot:") {
            // boostChat 成功：助推位已用掉，重新拉状态让等级 / 进度立刻更新。
            self.group_edit.data.boost_applied = true;
            self.group_edit.requested.remove(&format!(
                "boost:{chat_id}",
                chat_id = self.group_edit.data.chat_id
            ));
            self.request_group_edit_boost(self.group_edit.data.chat_id);
            crate::ui::components::toast::success(crate::i18n::web(
                "boostPage.boosted",
                "已为群组 / 频道助推一次",
            ));
        } else if extra.starts_with("group_edit:act:demote:") {
            crate::ui::components::toast::success(crate::i18n::tr(
                "EditAdminRemoveAdmin",
                "撤销管理员",
            ));
            self.reload_group_edit_members();
        } else if extra.starts_with("group_edit:act:kick:") {
            crate::ui::components::toast::success(crate::i18n::web("groupEdit.removed", "已移除"));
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
            crate::ui::components::toast::success(crate::i18n::web(
                "groupEdit.deleteFromList",
                "从列表中移除",
            ));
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
        data.members
            .iter()
            .find(|row| row.id == user_id)
            .map(|row| (GroupEditPage::Members, row))
    }

    /// 执行端权限判定：与 UI 同源（`pe::member_menu_actions`）。
    fn group_edit_action_allowed(&self, action: &GroupEditAction) -> bool {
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
        let Some(status) = update.get("status") else {
            return;
        };
        let (name, photo) = self
            .group_edit_member_row(user_id)
            .map(|(_, row)| {
                // 弹窗草稿跨帧持有成员快照（H11：跨帧拥有数据）。
                (row.name.clone(), row.photo.clone())
            })
            .unwrap_or_default();
        let rights = group_edit_admin_rights_from_json(status).unwrap_or_default();
        self.group_edit.state.admin_edit = Some(pe::AdminEditDraft {
            user_id,
            name,
            photo,
            custom_title: String::new(),
            rights,
            existing: true,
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

    /// 退出 / 删除成功后：关页面、清会话 / 资料页上仍指向该会话的状态。
    fn after_group_edit_removed(&mut self, chat_id: i64) {
        self.close_group_edit();
        if self.selected_chat == Some(chat_id) {
            self.selected_chat = None;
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
        let member_rows: Vec<GroupMemberRow> = contacts
            .iter()
            .take(8)
            .map(|contact| GroupMemberRow {
                id: contact.id,
                name: contact.name.clone(),
                deleted: contact.deleted,
                accent: contact.accent,
                photo: contact.photo.clone(),
                status: crate::i18n::web("groupEdit.roleMember", "成员"),
                username: String::new(),
                is_admin: false,
                is_creator: false,
                can_be_edited: false,
                is_self: false,
            })
            .collect();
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
        data.description = crate::i18n::web(
            "groupEdit.demoDescription",
            "这是一个用于界面样式截图的示例群组。",
        );
        data.member_count = 128;
        data.admin_count = 3;
        data.banned_count = 2;
        data.invite_links_count = 2;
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
        data.invite_link = format!("https://t.me/+demo{chat_id}");
        data.members = member_rows.clone();
        data.admins = member_rows.iter().take(3).cloned().collect();
        data.banned = member_rows.iter().skip(6).take(2).cloned().collect();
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
                expiration_text: crate::i18n::web("inviteLinkEdit.neverExpires", "永不过期"),
                creates_join_request: false,
                pending_join_request_count: 0,
            },
            GroupInviteLinkRow {
                invite_link: format!("https://t.me/+vip{chat_id}"),
                name: "VIP".to_owned(),
                member_count: 8,
                member_limit: 0,
                is_expired: false,
                expiration_date: 0,
                expiration_text: crate::i18n::web("inviteLinkEdit.neverExpires", "永不过期"),
                creates_join_request: true,
                pending_join_request_count: 2,
            },
        ];
        data.event_log = vec![
            GroupEventRow {
                id: 1,
                time: "14:20".to_owned(),
                actor: "阿泽".to_owned(),
                sender_user_id: 0,
                sender_chat_id: 0,
                photo: None,
                action: crate::i18n::web("groupEdit.eventTitle", "修改了群组名称"),
            },
            GroupEventRow {
                id: 2,
                time: "13:02".to_owned(),
                actor: "林晚".to_owned(),
                sender_user_id: 0,
                sender_chat_id: 0,
                photo: None,
                action: crate::i18n::web("groupEdit.eventInvite", "创建了邀请链接"),
            },
            GroupEventRow {
                id: 3,
                time: "昨天".to_owned(),
                actor: "管理员".to_owned(),
                sender_user_id: 0,
                sender_chat_id: 0,
                photo: None,
                action: crate::i18n::web("groupEdit.eventPin", "置顶了一条消息"),
            },
        ];
        data.can_get_statistics = true;
        data.stats = GroupStatsSummary {
            member_count: 128,
            message_count: 20_480,
            view_count: 56_700,
            growth_7d: 12,
        };
        // 截图用示例图表：成员曲线 + 加入/退出双序列。
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as f64)
            .unwrap_or(1_760_000_000.0);
        let span = 30.0 * 86_400.0;
        let member_points = (0..15)
            .map(|index| {
                let t = index as f64 / 14.0;
                (now - span + t * span, 96.0 + (t * 32.0))
            })
            .collect();
        let join_points = (0..14)
            .map(|index| {
                let t = index as f64 / 13.0;
                (now - span + t * span, 4.0 + (index % 5) as f64 * 2.0)
            })
            .collect();
        let leave_points = (0..14)
            .map(|index| {
                let t = index as f64 / 13.0;
                (now - span + t * span, 1.0 + (index % 3) as f64)
            })
            .collect();
        data.charts = vec![
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "members".to_owned(),
                title: crate::i18n::web("statsPage.membersChart", "成员数"),
                series: vec![crate::ui::pages::profile_edit::GroupStatSeries {
                    name: "成员".to_owned(),
                    points: member_points,
                }],
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "joins".to_owned(),
                title: crate::i18n::web("statsPage.joinsChart", "加入与退出"),
                series: vec![
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "加入".to_owned(),
                        points: join_points,
                    },
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "退出".to_owned(),
                        points: leave_points,
                    },
                ],
                ..Default::default()
            },
            // 下面几张覆盖「柱状 + 分类轴」「小时轴」「星期轴」三种画法：
            // demo 数据只给折线的话，stats.rs 里那几条分支永远走不到，截图看不出对错。
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "sources".to_owned(),
                title: crate::i18n::web("statsPage.graphJoinBySource", "成员来源"),
                series: vec![crate::ui::pages::profile_edit::GroupStatSeries {
                    name: "新成员".to_owned(),
                    points: vec![(0.0, 42.0), (1.0, 28.0), (2.0, 17.0), (3.0, 9.0)],
                }],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::Bar,
                axis: crate::ui::pages::profile_edit::StatAxis::Ordinal,
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "languages".to_owned(),
                title: crate::i18n::web("statsPage.graphLanguage", "成员语言"),
                series: vec![crate::ui::pages::profile_edit::GroupStatSeries {
                    name: "人数".to_owned(),
                    points: vec![(0.0, 64.0), (1.0, 31.0), (2.0, 18.0), (3.0, 11.0)],
                }],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::Bar,
                axis: crate::ui::pages::profile_edit::StatAxis::Ordinal,
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "hours".to_owned(),
                title: crate::i18n::web("statsPage.graphTopHours", "热门时段"),
                series: vec![crate::ui::pages::profile_edit::GroupStatSeries {
                    name: "浏览".to_owned(),
                    points: (0..24)
                        .map(|h| (h as f64, (10.0 + (h % 7) as f64 * 6.0) as f64))
                        .collect(),
                }],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::Bar,
                axis: crate::ui::pages::profile_edit::StatAxis::Hour,
                x_step: Some(1.0),
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "weekdays".to_owned(),
                title: crate::i18n::web("statsPage.graphTopDays", "热门星期"),
                series: vec![crate::ui::pages::profile_edit::GroupStatSeries {
                    name: "消息".to_owned(),
                    points: (0..7)
                        .map(|d| (d as f64, (12.0 + (d % 4) as f64 * 9.0) as f64))
                        .collect(),
                }],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::Bar,
                axis: crate::ui::pages::profile_edit::StatAxis::Weekday,
                x_step: Some(1.0),
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "actions".to_owned(),
                title: crate::i18n::web("statsPage.graphAction", "管理操作"),
                series: vec![
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "删除消息".to_owned(),
                        points: vec![(0.0, 8.0), (1.0, 5.0), (2.0, 3.0)],
                    },
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "封禁成员".to_owned(),
                        points: vec![(0.0, 2.0), (1.0, 4.0), (2.0, 1.0)],
                    },
                ],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::Bar,
                axis: crate::ui::pages::profile_edit::StatAxis::Ordinal,
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "messages".to_owned(),
                title: crate::i18n::web("statsPage.messagesChart", "消息类型"),
                series: vec![
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "文字".to_owned(),
                        points: vec![(0.0, 120.0), (1.0, 96.0), (2.0, 74.0), (3.0, 61.0)],
                    },
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "图片".to_owned(),
                        points: vec![(0.0, 44.0), (1.0, 38.0), (2.0, 52.0), (3.0, 29.0)],
                    },
                    crate::ui::pages::profile_edit::GroupStatSeries {
                        name: "贴纸".to_owned(),
                        points: vec![(0.0, 18.0), (1.0, 26.0), (2.0, 14.0), (3.0, 21.0)],
                    },
                ],
                kind: crate::ui::pages::profile_edit::StatSeriesKind::Bar,
                axis: crate::ui::pages::profile_edit::StatAxis::Ordinal,
                ..Default::default()
            },
        ];
        data.boost_perks_by_level = vec![(
            data.boost_level + 1,
            vec![
                "每天可发布 3 条动态".to_owned(),
                "自定义表情回应 1 个".to_owned(),
                "自动翻译消息".to_owned(),
            ],
        )];
        data.boosters = vec![
            crate::ui::pages::profile_edit::GroupBoostRow {
                id: "demo-boost-1".to_owned(),
                user_id: 1,
                name: "林晚".to_owned(),
                accent: 2,
                photo: None,
                count: 6,
                date: "2026-11-28".to_owned(),
            },
            crate::ui::pages::profile_edit::GroupBoostRow {
                id: "demo-boost-2".to_owned(),
                user_id: 2,
                name: "阿泽".to_owned(),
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
            state.page = GroupEditPage::Root;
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
            user_id, rights, ..
        } => out.push((
            format!("group_edit:act:admin:{chat_id}:{user_id}"),
            td::set_chat_member_status(
                chat_id,
                td::MessageSender::messageSenderUser { user_id: *user_id },
                group_edit_admin_status(rights),
            )
            .into(),
        )),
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
        GroupEditAction::OpenAdminRights(user_id) => out.push((
            format!("group_edit:act:admin_rights:{chat_id}:{user_id}"),
            td::get_chat_member(
                chat_id,
                td::MessageSender::messageSenderUser { user_id: *user_id },
            )
            .into(),
        )),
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
        || rights.can_manage_direct_messages;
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
        can_post_stories: false,
        can_edit_stories: false,
        can_delete_stories: false,
        can_manage_direct_messages: rights.can_manage_direct_messages,
        can_manage_tags: false,
        can_send_welcome_messages: false,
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
    })
}

/// 默认成员权限 → TDLib chatPermissions。
///
/// 注意：UI 的 9 个媒体子项里 sticker / GIF 在 TDLib 合并成 can_send_other_messages，
/// 反向解析无法区分（两个开关会同时亮）；can_edit_tag / can_change_info 等管理员
/// 字段恒为 false（这些不是「默认成员权限」）。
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
        can_edit_tag: false,
        can_change_info: false,
        can_invite_users: permissions.can_invite_users,
        can_pin_messages: permissions.can_pin_messages,
        can_create_topics: false,
    }
}

/// 在页面默认权限之上保留原始 chatPermissions 里的管理位：form 从 c.permissions 起步，
/// 所以 can_edit_tag / can_change_info / can_create_topics 这三项本页没有开关，
/// 保存时必须原样回传，不能一律写 false。
pub(crate) fn group_edit_td_permissions_with(
    base: Option<&Value>,
    permissions: &GroupPermissions,
) -> td::ChatPermissions {
    let mut merged = group_edit_td_permissions(permissions);
    let Some(base) = base else {
        return merged;
    };
    let td::ChatPermissions::chatPermissions {
        can_edit_tag,
        can_change_info,
        can_create_topics,
        ..
    } = &mut merged;
    if let Some(value) = json_bool(base, "can_edit_tag") {
        *can_edit_tag = value;
    }
    if let Some(value) = json_bool(base, "can_change_info") {
        *can_change_info = value;
    }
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
            data.has_username = !active.is_empty();
            let editable = json_str(usernames, "editable_username").unwrap_or_default();
            data.username = active
                .first()
                .cloned()
                .unwrap_or_else(|| editable.to_owned());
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
        }
        Some("chatMemberStatusAdministrator") => {
            let rights = status.and_then(|status| status.get("rights"));
            if let Some(rights) = rights {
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
            Some(GroupMemberRow {
                id: user_id,
                accent: theme::avatar_color_index(&name) as u8,
                name,
                deleted: users.get(&user_id).is_some_and(|user| user.deleted),
                photo,
                status: if is_owner {
                    crate::i18n::web("groupEdit.roleCreator", "创建者")
                } else if !custom_title.is_empty() {
                    custom_title.to_owned()
                } else {
                    crate::i18n::web("ChannelAdministrators", "管理员")
                },
                username: group_edit_user_username(users, user_id),
                is_admin: !is_owner,
                is_creator: is_owner,
                can_be_edited: !is_owner,
                is_self: me_id != 0 && user_id == me_id,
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
                .unwrap_or_else(|| crate::i18n::web("groupEdit.roleMember", "成员"));
            let status_type = status_json.and_then(|value| json_str(value, "@type"));
            let is_creator = status_type == Some("chatMemberStatusCreator");
            let is_admin = status_type == Some("chatMemberStatusAdministrator");
            let can_be_edited = status_json
                .and_then(|value| json_bool(value, "can_be_edited"))
                .unwrap_or(false);
            Some(GroupMemberRow {
                id: user_id,
                accent: theme::avatar_color_index(&name) as u8,
                name,
                deleted: users.get(&user_id).is_some_and(|user| user.deleted),
                photo,
                status,
                username: group_edit_user_username(users, user_id),
                is_admin,
                is_creator,
                can_be_edited: is_admin && can_be_edited,
                is_self: me_id != 0 && user_id == me_id,
            })
        })
        .collect()
}

fn group_edit_member_status_text(status: &Value) -> String {
    match json_str(status, "@type") {
        Some("chatMemberStatusCreator") => crate::i18n::web("groupEdit.roleCreator", "创建者"),
        Some("chatMemberStatusAdministrator") => {
            crate::i18n::web("ChannelAdministrators", "管理员")
        }
        Some("chatMemberStatusBanned") => crate::i18n::web("groupEdit.roleBanned", "已移除"),
        Some("chatMemberStatusRestricted") => crate::i18n::web("groupEdit.roleRestricted", "受限"),
        _ => crate::i18n::web("groupEdit.roleMember", "成员"),
    }
}

/// 用户公开用户名（右键菜单「复制用户名 / 复制链接」的来源）。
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
        Some(_) => crate::i18n::web("groupEdit.deletedAccount", "已注销账户"),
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
    Some(GroupInviteLinkRow {
        invite_link: invite_link.to_owned(),
        name: json_str(update, "name").unwrap_or_default().to_owned(),
        member_count: json_i32(update, "member_count").unwrap_or(0).max(0) as u32,
        member_limit: json_i32(update, "member_limit").unwrap_or(0).max(0) as u32,
        is_expired: json_bool(update, "is_revoked").unwrap_or(false)
            || (expiration_date > 0 && expiration_date <= unix_now() as i32),
        expiration_date,
        expiration_text: invite_expiration_text(expiration_date),
        creates_join_request: json_bool(update, "creates_join_request").unwrap_or(false),
        pending_join_request_count: json_i32(update, "pending_join_request_count")
            .unwrap_or(0)
            .max(0) as u32,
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
        return crate::i18n::web("inviteLinkEdit.neverExpires", "永不过期");
    }
    let now = unix_now() as i64;
    let seconds = expiration_date as i64 - now;
    if seconds <= 0 {
        return crate::i18n::web("inviteLinkEdit.expired", "已过期");
    }
    let days = (seconds + 86_399) / 86_400;
    crate::i18n::tr_fmt("{} 天后过期", &[days.to_string()])
}

/// chatEvents 回包 → 近期操作行（时间 / 操作者 / 动作文案）。
pub(crate) fn group_edit_event_rows(
    update: &Value,
    users: &HashMap<i64, UserInfo>,
    chats: &ChatStore,
) -> Vec<GroupEventRow> {
    let Some(events) = update.get("events").and_then(Value::as_array) else {
        return Vec::new();
    };
    events
        .iter()
        .filter_map(|event| {
            let id = event.get("id").and_then(Value::as_i64).unwrap_or(0);
            let date = event.get("date").and_then(Value::as_i64).unwrap_or(0);
            let member = event.get("member_id");
            let actor = member
                .map(|member| group_edit_sender_name(member, users, chats))
                .unwrap_or_default();
            let photo = member.and_then(|member| group_edit_sender_photo(member, users, chats));
            let (sender_user_id, sender_chat_id) =
                member.map(group_edit_sender_ids).unwrap_or((0, 0));
            let action = event
                .get("action")
                .map(group_edit_event_action_text)
                .unwrap_or_default();
            Some(GroupEventRow {
                id,
                time: crate::data::text::chat_time_text(date),
                actor,
                sender_user_id,
                sender_chat_id,
                photo,
                action,
            })
        })
        .collect()
}

/// 事件 `member_id` → (user_id, chat_id)。
fn group_edit_sender_ids(member: &Value) -> (i64, i64) {
    match member
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "messageSenderUser" => (
            member.get("user_id").and_then(Value::as_i64).unwrap_or(0),
            0,
        ),
        "messageSenderChat" => (
            0,
            member.get("chat_id").and_then(Value::as_i64).unwrap_or(0),
        ),
        _ => (0, 0),
    }
}

fn group_edit_sender_name(
    member: &Value,
    users: &HashMap<i64, UserInfo>,
    chats: &ChatStore,
) -> String {
    let kind = member
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "messageSenderUser" => member
            .get("user_id")
            .and_then(Value::as_i64)
            .map(|user_id| group_edit_user_name(users, user_id))
            .unwrap_or_default(),
        "messageSenderChat" => member
            .get("chat_id")
            .and_then(Value::as_i64)
            .and_then(|chat_id| chats.get(chat_id).map(|item| item.title.clone()))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn group_edit_sender_photo(
    member: &Value,
    users: &HashMap<i64, UserInfo>,
    chats: &ChatStore,
) -> Option<AvatarPhoto> {
    let kind = member
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "messageSenderUser" => member
            .get("user_id")
            .and_then(Value::as_i64)
            .and_then(|user_id| group_edit_user_photo(users, user_id)),
        "messageSenderChat" => member
            .get("chat_id")
            .and_then(Value::as_i64)
            .and_then(|chat_id| chats.get(chat_id))
            .and_then(|item| item.photo.clone()), // 事件行快照跨帧持有（H11：跨帧拥有数据）
        _ => None,
    }
}

/// 常见 chatEventAction → 一行中文（未列出的类型退回 @type 名，不猜语义）。
fn group_edit_event_action_text(action: &Value) -> String {
    let kind = action
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "chatEventTitleChanged" => crate::i18n::web("groupEdit.eventTitle", "修改了群组名称"),
        "chatEventPhotoChanged" => crate::i18n::web("groupEdit.eventPhoto", "修改了群头像"),
        "chatEventDescriptionChanged" => {
            crate::i18n::web("groupEdit.eventDescription", "修改了简介")
        }
        "chatEventUsernameChanged" => crate::i18n::web("groupEdit.eventUsername", "修改了公开链接"),
        "chatEventMessageDeleted" => {
            crate::i18n::web("groupEdit.eventMessageDeleted", "删除了一条消息")
        }
        "chatEventMessageEdited" => {
            crate::i18n::web("groupEdit.eventMessageEdited", "编辑了一条消息")
        }
        "chatEventMessagePinned" => crate::i18n::web("groupEdit.eventPin", "置顶了一条消息"),
        "chatEventMemberJoined" => crate::i18n::web("groupEdit.eventJoined", "加入了群组"),
        "chatEventMemberLeft" => crate::i18n::web("groupEdit.eventLeft", "离开了群组"),
        "chatEventMemberInvited" => crate::i18n::web("groupEdit.eventInvited", "邀请了新成员"),
        "chatEventMemberPromoted" => crate::i18n::web("groupEdit.eventPromoted", "调整了管理员"),
        "chatEventMemberRestricted" => crate::i18n::web("groupEdit.eventRestricted", "限制了成员"),
        "chatEventInviteLinkCreated" => crate::i18n::web("groupEdit.eventInvite", "创建了邀请链接"),
        "chatEventInviteLinkEdited" => {
            crate::i18n::web("groupEdit.eventInviteEdit", "编辑了邀请链接")
        }
        "chatEventInviteLinkRevoked" => {
            crate::i18n::web("groupEdit.eventInviteRevoke", "撤销了邀请链接")
        }
        "chatEventPermissionsChanged" => {
            crate::i18n::web("groupEdit.eventPermissions", "修改了默认权限")
        }
        "chatEventIsForumToggled" => crate::i18n::web("groupEdit.eventForum", "切换了话题模式"),
        "chatEventLinkedChatChanged" => {
            crate::i18n::web("groupEdit.eventLinkedChat", "修改了关联群组")
        }
        "chatEventAccentColorChanged" => {
            crate::i18n::web("groupEdit.eventAppearance", "修改了外观")
        }
        "chatEventSlowModeDelayChanged" => {
            crate::i18n::web("groupEdit.eventSlowMode", "修改了慢速模式")
        }
        "chatEventHistoryHiddenChanged" => {
            crate::i18n::web("groupEdit.eventHistory", "修改了历史可见性")
        }
        other => other.to_owned(),
    }
}

/// chatStatistics* 回包 → 概览卡 + 图表（7 日增长 = 成员数当前值 - 前一天值）。
///
/// 入站直接读 JSON（不再做 typed 反序列化）。返回需要补发的异步图表请求
/// (chart_key, graph_token)，由调用方发 getStatisticalGraph。
pub(crate) fn group_edit_apply_stats(
    data: &mut GroupEditData,
    update: &Value,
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
    // 概览区的补充趋势值：
    // 频道是「平均浏览 / 分享 / 回应（消息与故事）+ 通知开启比例」，超群是「消息 / 浏览 / 发消息人数」。
    data.stats_trends = group_edit_stats_trends(&kind, update);

    // 图表清单：
    // - 频道 12 张（含即时预览互动）
    // - 超级群 8 张
    // 标题走 web 语言包 statsPage.graph*（assets/locales/features/statsPage.*.json）。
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
        let title = crate::i18n::web(spec.title_key, spec.title_fallback);
        let (chart, token) = group_edit_chart_from(value, spec.key, &title, spec.axis);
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

/// chatStatistics* 的 statisticalValue 字段 → 概览趋势行（拿不到就跳过，不画空行）。
fn group_edit_stats_trends(
    kind: &str,
    update: &Value,
) -> Vec<crate::ui::pages::profile_edit::GroupStatTrend> {
    use crate::ui::pages::profile_edit::GroupStatTrend;
    let specs: &[(&str, &str, &str, bool)] = if kind == "chatStatisticsChannel" {
        &[
            (
                "mean_message_view_count",
                "statsPage.meanMessageViews",
                "消息平均浏览",
                false,
            ),
            (
                "mean_message_share_count",
                "statsPage.meanMessageShares",
                "消息平均分享",
                false,
            ),
            (
                "mean_message_reaction_count",
                "statsPage.meanMessageReactions",
                "消息平均回应",
                false,
            ),
            (
                "mean_story_view_count",
                "statsPage.meanStoryViews",
                "故事平均浏览",
                false,
            ),
            (
                "mean_story_share_count",
                "statsPage.meanStoryShares",
                "故事平均分享",
                false,
            ),
            (
                "mean_story_reaction_count",
                "statsPage.meanStoryReactions",
                "故事平均回应",
                false,
            ),
        ]
    } else {
        &[("sender_count", "statsPage.senderCount", "发消息人数", false)]
    };
    let mut out = Vec::new();
    for (field, title_key, fallback, percent) in specs {
        let Some(value) = update.get(*field) else {
            continue;
        };
        let (current, previous) = statistical_pair(value);
        out.push(GroupStatTrend {
            title: crate::i18n::web(title_key, fallback),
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
                title: crate::i18n::web("statsPage.enabledNotifications", "已开启通知"),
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
    title_key: &'static str,
    title_fallback: &'static str,
    field: &'static str,
    axis: StatAxis,
}

/// 频道图表（12 张）。
const CHANNEL_CHART_SPECS: &[ChartSpec] = &[
    ChartSpec {
        key: "members",
        title_key: "statsPage.graphMemberCount",
        title_fallback: "成员数",
        field: "member_count_graph",
        axis: StatAxis::Date,
    },
    ChartSpec {
        key: "joins",
        title_key: "statsPage.graphJoin",
        title_fallback: "加入与退出",
        field: "join_graph",
        axis: StatAxis::Date,
    },
    ChartSpec {
        key: "mute",
        title_key: "statsPage.graphMute",
        title_fallback: "静音与取消静音",
        field: "mute_graph",
        axis: StatAxis::Date,
    },
    ChartSpec {
        key: "view_by_hour",
        title_key: "statsPage.graphViewByHour",
        title_fallback: "按小时浏览",
        field: "view_count_by_hour_graph",
        axis: StatAxis::Hour,
    },
    ChartSpec {
        key: "view_by_source",
        title_key: "statsPage.graphViewBySource",
        title_fallback: "浏览来源",
        field: "view_count_by_source_graph",
        axis: StatAxis::Ordinal,
    },
    ChartSpec {
        key: "join_by_source",
        title_key: "statsPage.graphJoinBySource",
        title_fallback: "加入来源",
        field: "join_by_source_graph",
        axis: StatAxis::Ordinal,
    },
    ChartSpec {
        key: "language",
        title_key: "statsPage.graphLanguage",
        title_fallback: "语言分布",
        field: "language_graph",
        axis: StatAxis::Ordinal,
    },
    ChartSpec {
        key: "interactions",
        title_key: "statsPage.graphMessageInteraction",
        title_fallback: "消息浏览与分享",
        field: "message_interaction_graph",
        axis: StatAxis::Date,
    },
    ChartSpec {
        key: "instant_view",
        title_key: "statsPage.graphInstantView",
        title_fallback: "即时预览浏览",
        field: "instant_view_interaction_graph",
        axis: StatAxis::Date,
    },
    ChartSpec {
        key: "message_reaction",
        title_key: "statsPage.graphMessageReaction",
        title_fallback: "消息回应",
        field: "message_reaction_graph",
        axis: StatAxis::Ordinal,
    },
    ChartSpec {
        key: "story_interaction",
        title_key: "statsPage.graphStoryInteraction",
        title_fallback: "故事浏览与分享",
        field: "story_interaction_graph",
        axis: StatAxis::Date,
    },
    ChartSpec {
        key: "story_reaction",
        title_key: "statsPage.graphStoryReaction",
        title_fallback: "故事回应",
        field: "story_reaction_graph",
        axis: StatAxis::Ordinal,
    },
];

/// 超级群图表（8 张）。
const SUPERGROUP_CHART_SPECS: &[ChartSpec] = &[
    ChartSpec {
        key: "members",
        title_key: "statsPage.graphMemberCount",
        title_fallback: "成员数",
        field: "member_count_graph",
        axis: StatAxis::Date,
    },
    ChartSpec {
        key: "joins",
        title_key: "statsPage.graphJoin",
        title_fallback: "加入与退出",
        field: "join_graph",
        axis: StatAxis::Date,
    },
    ChartSpec {
        key: "join_by_source",
        title_key: "statsPage.graphJoinBySource",
        title_fallback: "加入来源",
        field: "join_by_source_graph",
        axis: StatAxis::Ordinal,
    },
    ChartSpec {
        key: "language",
        title_key: "statsPage.graphLanguage",
        title_fallback: "语言分布",
        field: "language_graph",
        axis: StatAxis::Ordinal,
    },
    ChartSpec {
        key: "messages",
        title_key: "statsPage.graphMessageContent",
        title_fallback: "消息内容类型",
        field: "message_content_graph",
        axis: StatAxis::Ordinal,
    },
    ChartSpec {
        key: "action",
        title_key: "statsPage.graphAction",
        title_fallback: "管理操作",
        field: "action_graph",
        axis: StatAxis::Ordinal,
    },
    ChartSpec {
        key: "day",
        title_key: "statsPage.graphDay",
        title_fallback: "按小时活跃",
        field: "day_graph",
        axis: StatAxis::Hour,
    },
    ChartSpec {
        key: "week",
        title_key: "statsPage.graphWeek",
        title_fallback: "按星期活跃",
        field: "week_graph",
        axis: StatAxis::Weekday,
    },
];

/// statisticalGraph* JSON → 图表槽位；异步图返回 token 供调用方补发请求。
fn group_edit_chart_from(
    value: &Value,
    key: &str,
    title: &str,
    axis: StatAxis,
) -> (
    crate::ui::pages::profile_edit::GroupStatChart,
    Option<String>,
) {
    use crate::ui::pages::profile_edit::{GroupStatChart, StatSeriesKind};
    let mut chart = GroupStatChart {
        key: key.to_owned(),
        title: title.to_owned(),
        // 分类统计（来源 / 语言 / 消息类型 / 小时 / 星期）画柱状；时间序列画折线。
        kind: if axis == StatAxis::Date {
            StatSeriesKind::Line
        } else {
            StatSeriesKind::Bar
        },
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

/// 解析 TDLib 图表 JSON：columns 定义序列，data 每行是 {x, y}（单序列）
/// 或 {x, values:{column_id: y}}（多序列）。
fn group_edit_parse_graph_data(
    chart: &mut crate::ui::pages::profile_edit::GroupStatChart,
    json: &str,
) {
    use crate::ui::pages::profile_edit::GroupStatSeries;
    let Ok(root) = serde_json::from_str::<Value>(json) else {
        return;
    };
    let columns: Vec<(String, String)> = root
        .get("columns")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .enumerate()
                .map(|(index, column)| {
                    let id = json_str(column, "id")
                        .map(str::to_owned)
                        .unwrap_or_else(|| index.to_string());
                    let name = json_str(column, "name")
                        .map(str::to_owned)
                        .unwrap_or_else(|| chart.title.clone());
                    (id, name)
                })
                .collect()
        })
        .unwrap_or_default();
    let mut series: Vec<GroupStatSeries> = if columns.is_empty() {
        vec![GroupStatSeries {
            name: chart.title.clone(),
            points: Vec::new(),
        }]
    } else {
        columns
            .iter()
            .map(|(_, name)| GroupStatSeries {
                name: name.clone(),
                points: Vec::new(),
            })
            .collect()
    };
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
    series.retain(|item| !item.points.is_empty());
    chart.x_step = graph_time_step(&series);
    chart.series = series;
    chart.loading = false;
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
            let mut push = |key: &str, fallback: &str, field: &str| {
                if let Some(count) = json_i32(feature, field) {
                    if count > 0 {
                        perks.push(crate::i18n::web_fmt(
                            key,
                            fallback,
                            &[("count", &count.to_string())],
                        ));
                    }
                }
            };
            push(
                "boostPage.perkStories",
                "每天可发布 {count} 条动态",
                "story_per_day_count",
            );
            push(
                "boostPage.perkReactions",
                "自定义表情回应 {count} 个",
                "custom_emoji_reaction_count",
            );
            push(
                "boostPage.perkTitleColors",
                "名称颜色 {count} 种",
                "title_color_count",
            );
            push(
                "boostPage.perkProfileColors",
                "资料封面色 {count} 种",
                "profile_accent_color_count",
            );
            push(
                "boostPage.perkAccentColors",
                "强调色 {count} 种",
                "accent_color_count",
            );
            push(
                "boostPage.perkThemeBackgrounds",
                "聊天主题背景 {count} 种",
                "chat_theme_background_count",
            );
            let mut flag = |field: &str, key: &str, fallback: &str| {
                if feature.get(field).and_then(Value::as_bool) == Some(true) {
                    perks.push(crate::i18n::web(key, fallback));
                }
            };
            flag(
                "can_set_custom_background",
                "boostPage.perkCustomBackground",
                "自定义聊天背景",
            );
            flag(
                "can_set_custom_emoji_sticker_set",
                "boostPage.perkEmojiStickers",
                "自定义表情贴纸集",
            );
            flag(
                "can_enable_automatic_translation",
                "boostPage.perkAutoTranslate",
                "自动翻译消息",
            );
            flag("can_recognize_speech", "boostPage.perkSpeech", "语音转文字");
            flag(
                "can_disable_sponsored_messages",
                "boostPage.perkNoSponsored",
                "关闭赞助消息",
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
            crate::i18n::web("boostPage.anonymousBoost", "匿名用户")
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

// ── 单测 ────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::pages::profile_edit::StatSeriesKind;
    use serde_json::json;

    fn sample_chat() -> Value {
        json!({
            "@type": "chat",
            "id": -1001234567890i64,
            "type": { "@type": "chatTypeSupergroup", "supergroup_id": 1234567890i64, "is_channel": false },
            "title": "测试群",
            "accent_color_id": 3,
            "profile_accent_color_id": 5,
            "has_protected_content": true,
            "is_marked_as_unread": false,
            "permissions": {
                "@type": "chatPermissions",
                "can_send_basic_messages": true,
                "can_send_audios": false,
                "can_send_documents": true,
                "can_send_photos": true,
                "can_send_videos": true,
                "can_send_video_notes": true,
                "can_send_voice_notes": true,
                "can_send_polls": true,
                "can_send_other_messages": true,
                "can_add_link_previews": true,
                "can_react_to_messages": true,
                "can_edit_tag": false,
                "can_change_info": false,
                "can_invite_users": true,
                "can_pin_messages": true,
                "can_create_topics": false
            },
            "available_reactions": { "@type": "chatAvailableReactionsAll", "max_reaction_count": 1 }
        })
    }

    fn sample_supergroup() -> Value {
        json!({
            "@type": "supergroup",
            "id": 1234567890i64,
            "usernames": { "@type": "usernames", "active_usernames": ["tdeeeg"], "editable_username": "tdeeeg", "disabled_usernames": [], "collectible_usernames": [], "secondary_username": "" },
            "date": 0,
            "status": { "@type": "chatMemberStatusCreator", "is_anonymous": false, "is_member": true },
            "member_count": 42,
            "boost_level": 2,
            "has_automatic_translation": true,
            "has_linked_chat": false,
            "has_location": false,
            "sign_messages": false,
            "show_message_sender": false,
            "join_to_send_messages": true,
            "join_by_request": true,
            "is_slow_mode_enabled": false,
            "is_channel": false,
            "is_broadcast_group": false,
            "is_forum": true,
            "is_direct_messages_group": false,
            "is_administered_direct_messages_group": false,
            "has_direct_messages_group": false,
            "has_forum_tabs": true,
            "has_forum_sidebar": false,
            "paid_message_star_count": 0
        })
    }

    fn sample_full_info() -> Value {
        // 字段很多，json! 递归展开会撞默认 recursion_limit；直接走 serde_json 解析。
        serde_json::from_str(
            r#"{
                "@type": "supergroupFullInfo",
                "community_id": 0,
                "description": "群简介",
                "member_count": 42,
                "administrator_count": 3,
                "restricted_count": 1,
                "banned_count": 2,
                "linked_chat_id": 0,
                "direct_messages_chat_id": 0,
                "slow_mode_delay": 30,
                "slow_mode_delay_expires_in": 0.0,
                "can_enable_paid_messages": false,
                "can_enable_paid_reaction": false,
                "can_get_members": true,
                "has_hidden_members": false,
                "can_hide_members": false,
                "can_set_sticker_set": false,
                "can_set_location": false,
                "can_get_statistics": true,
                "can_get_revenue_statistics": false,
                "can_get_star_revenue_statistics": false,
                "can_send_gift": false,
                "can_toggle_aggressive_anti_spam": false,
                "is_all_history_available": true,
                "can_have_sponsored_messages": false,
                "has_aggressive_anti_spam_enabled": false,
                "has_paid_media_allowed": false,
                "has_pinned_stories": false,
                "gift_count": 0,
                "my_boost_count": 0,
                "sticker_set_id": 0,
                "custom_emoji_sticker_set_id": 0,
                "guard_bot_user_id": 0,
                "bot_commands": [],
                "upgraded_from_basic_group_id": 0,
                "upgraded_from_max_message_id": 0,
                "invite_link": {
                    "@type": "chatInviteLink",
                    "invite_link": "https://t.me/+abc",
                    "name": "主链接",
                    "creator_user_id": 7,
                    "date": 0,
                    "edit_date": 0,
                    "expiration_date": 0,
                    "member_limit": 0,
                    "member_count": 12,
                    "expired_member_count": 0,
                    "pending_join_request_count": 0,
                    "creates_join_request": false,
                    "is_primary": true,
                    "is_revoked": false
                },
                "unrestrict_boost_count": 2,
                "outgoing_paid_message_star_count": 5
            }"#,
        )
        .expect("supergroupFullInfo 样例 JSON")
    }

    fn users() -> HashMap<i64, UserInfo> {
        let mut users = HashMap::new();
        users.insert(
            7,
            UserInfo {
                id: 7,
                first_name: "阿泽".to_owned(),
                ..Default::default()
            },
        );
        users
    }

    #[test]
    fn chat_json_feeds_base_fields() {
        let mut data = GroupEditData::default();
        assert!(group_edit_apply_chat(&mut data, &sample_chat()));
        assert_eq!(data.title, "测试群");
        assert_eq!(data.kind, GroupKind::Supergroup);
        assert_eq!(data.supergroup_id, 1234567890);
        assert_eq!(data.basic_group_id, 0);
        assert_eq!(data.accent_color_id, 3);
        assert_eq!(data.profile_accent_color_id, 5);
        assert!(data.has_protected_content);
        assert!(!data.permissions.can_send_music);
        assert!(data.permissions.can_send_photos);
        assert!(data.permissions.can_send_stickers);
        assert_eq!(data.reactions_mode, ReactionsMode::All);
        assert_eq!(data.max_reaction_count, 1);
    }

    #[test]
    fn supergroup_json_feeds_type_and_roles() {
        let mut data = GroupEditData::default();
        group_edit_apply_supergroup(&mut data, &sample_supergroup());
        assert_eq!(data.kind, GroupKind::Supergroup);
        assert!(data.is_creator);
        assert!(data.can_change_info && data.can_invite_users && data.can_restrict_members);
        assert_eq!(data.username, "tdeeeg");
        assert!(data.has_username);
        assert!(data.is_forum);
        assert!(data.has_forum_tabs);
        assert!(!data.has_forum_sidebar);
        assert!(data.joined_to_send_messages);
        assert!(data.join_by_request);
        assert!(data.has_automatic_translation);
        assert_eq!(data.boost_level, 2);
        assert_eq!(data.member_count, 42);
    }

    #[test]
    fn supergroup_admin_rights_are_respected() {
        let mut data = GroupEditData::default();
        let mut update = sample_supergroup();
        update["status"] = json!({
            "@type": "chatMemberStatusAdministrator",
            "can_be_edited": false,
            "rights": {
                "@type": "chatAdministratorRights",
                "can_manage_chat": true,
                "can_change_info": false,
                "can_invite_users": true,
                "can_restrict_members": true,
                "can_pin_messages": true,
                "can_manage_topics": false,
                "can_promote_members": false,
                "can_manage_video_chats": false,
                "can_post_stories": false,
                "can_edit_stories": false,
                "can_delete_stories": false,
                "can_post_messages": false,
                "can_edit_messages": false,
                "can_delete_messages": false,
                "can_manage_direct_messages": false,
                "can_manage_tags": false,
                "can_send_welcome_messages": false,
                "is_anonymous": false
            }
        });
        group_edit_apply_supergroup(&mut data, &update);
        assert!(!data.is_creator);
        assert!(!data.can_change_info);
        assert!(data.can_invite_users);
        assert!(data.can_restrict_members);
    }

    #[test]
    fn supergroup_full_info_feeds_counts_and_permissions() {
        let mut data = GroupEditData::default();
        group_edit_apply_supergroup_full(&mut data, &sample_full_info());
        assert_eq!(data.description, "群简介");
        assert_eq!(data.member_count, 42);
        assert_eq!(data.admin_count, 3);
        assert_eq!(data.banned_count, 2);
        assert!(data.is_all_history_available);
        assert!(data.can_get_statistics);
        assert_eq!(data.permissions.slow_mode_delay, 30);
        assert_eq!(data.permissions.unrestrict_boost_count, 2);
        assert!(data.permissions.charge_per_message);
        assert_eq!(data.permissions.paid_message_star_count, 5);
        assert_eq!(data.invite_link, "https://t.me/+abc");
    }

    #[test]
    fn basic_group_full_info_feeds_members() {
        let mut data = GroupEditData::default();
        data.kind = GroupKind::BasicGroup;
        let update = json!({
            "@type": "basicGroupFullInfo",
            "description": "普通群简介",
            "creator_user_id": 7,
            "can_hide_members": false,
            "can_toggle_aggressive_anti_spam": false,
            "bot_commands": [],
            "members": [{
                "@type": "chatMember",
                "member_id": { "@type": "messageSenderUser", "user_id": 7 },
                "tag": "",
                "inviter_user_id": 0,
                "joined_chat_date": 0,
                "status": { "@type": "chatMemberStatusCreator", "is_anonymous": false, "is_member": true }
            }, {
                "@type": "chatMember",
                "member_id": { "@type": "messageSenderUser", "user_id": 8 },
                "tag": "",
                "inviter_user_id": 7,
                "joined_chat_date": 0,
                "status": { "@type": "chatMemberStatusMember", "member_until_date": 0 }
            }],
            "invite_link": null
        });
        group_edit_apply_basic_full(&mut data, &update, &users(), Some(7));
        assert_eq!(data.description, "普通群简介");
        assert!(data.is_creator);
        assert_eq!(data.member_count, 2);
        assert_eq!(data.members.len(), 2);
        assert_eq!(data.members[0].name, "阿泽");
        assert_eq!(data.members[1].name, "#8");
    }

    #[test]
    fn permissions_roundtrip_keeps_media_flags() {
        let permissions = GroupPermissions::default();
        let request = serde_json::to_value(group_edit_td_permissions(&permissions))
            .expect("chatPermissions 可序列化");
        let back = group_edit_permissions_from_json(&request);
        assert_eq!(back.media_enabled_count(), 9);
        assert!(back.can_send_basic_messages);
        assert!(back.can_invite_users);
        assert!(back.can_pin_messages);

        let mut some = GroupPermissions::default();
        some.set_all_media(false);
        some.can_send_photos = true;
        let request = serde_json::to_value(group_edit_td_permissions(&some))
            .expect("chatPermissions 可序列化");
        let back = group_edit_permissions_from_json(&request);
        assert!(back.can_send_photos);
        assert!(!back.can_send_videos);
        // sticker / GIF 在 TDLib 合并成 other_messages：反向解析两个都会是 false。
        assert!(!back.can_send_stickers);
        assert!(!back.can_send_gifs);
    }

    #[test]
    fn reactions_none_maps_to_empty_some_list() {
        let none = group_edit_td_reactions(ReactionsMode::None, &[], 3);
        match none {
            td::ChatAvailableReactions::chatAvailableReactionsSome {
                reactions,
                max_reaction_count,
            } => {
                assert!(reactions.is_empty());
                assert_eq!(max_reaction_count, 3);
            }
            _ => panic!("禁止回应应映射成空的 some 列表"),
        }
        let some = group_edit_td_reactions(ReactionsMode::Some, &["👍".to_owned()], 0);
        match some {
            td::ChatAvailableReactions::chatAvailableReactionsSome {
                reactions,
                max_reaction_count,
            } => {
                assert_eq!(reactions.len(), 1);
                assert_eq!(max_reaction_count, 1);
            }
            _ => panic!("部分回应应映射成 some 列表"),
        }
    }

    #[test]
    fn action_requests_map_to_expected_tdlib_calls() {
        let mut data = GroupEditData::default();
        data.chat_id = -100123;
        data.supergroup_id = 456;
        data.kind = GroupKind::Supergroup;
        let cases: Vec<(GroupEditAction, &str)> = vec![
            (
                GroupEditAction::SaveTitle("新标题".to_owned()),
                "setChatTitle",
            ),
            (
                GroupEditAction::SaveDescription("新简介".to_owned()),
                "setChatDescription",
            ),
            (
                GroupEditAction::SetHistoryVisible(false),
                "toggleSupergroupIsAllHistoryAvailable",
            ),
            (
                GroupEditAction::SaveHistoryVisible(false),
                "toggleSupergroupIsAllHistoryAvailable",
            ),
            (
                GroupEditAction::SetProtectedContent(true),
                "toggleChatHasProtectedContent",
            ),
            (
                GroupEditAction::SetAutoTranslate(true),
                "toggleSupergroupHasAutomaticTranslation",
            ),
            (
                GroupEditAction::SaveTopics {
                    enabled: true,
                    layout: TopicsLayout::Sidebar,
                },
                "toggleSupergroupIsForum",
            ),
            (
                GroupEditAction::SaveDirectMessages {
                    enabled: true,
                    star_count: 7,
                },
                "setChatDirectMessagesGroup",
            ),
            (
                GroupEditAction::SaveReactions {
                    mode: ReactionsMode::All,
                    emoji: Vec::new(),
                },
                "setChatAvailableReactions",
            ),
            (GroupEditAction::UnlinkChat, "setChatDiscussionGroup"),
            (GroupEditAction::LinkChat(-100999), "setChatDiscussionGroup"),
            (
                GroupEditAction::SetJoinToSend(true),
                "toggleSupergroupJoinToSendMessages",
            ),
            (
                GroupEditAction::SetJoinByRequest(true),
                "toggleSupergroupJoinByRequest",
            ),
            (GroupEditAction::DeleteChat, "deleteChat"),
            (GroupEditAction::LeaveChat, "leaveChat"),
            (GroupEditAction::CreateInviteLink, "createChatInviteLink"),
            (
                GroupEditAction::SaveInviteLink {
                    link: "https://t.me/+abc".to_owned(),
                    name: "vip".to_owned(),
                    member_limit: 10,
                    expiration_date: 0,
                    creates_join_request: true,
                },
                "editChatInviteLink",
            ),
            (
                GroupEditAction::RevokeInviteLink("https://t.me/+abc".to_owned()),
                "revokeChatInviteLink",
            ),
            (
                GroupEditAction::SaveAppearance {
                    name_color: 2,
                    profile_color: -1,
                    emoji_status_id: None,
                },
                "setChatAccentColor",
            ),
        ];
        for (action, expected) in cases {
            let plans = group_edit_action_requests(&data, &action);
            assert!(
                plans.iter().any(|(_, request)| request.name() == expected),
                "动作 {action:?} 没有生成 {expected}"
            );
            for (key, _) in &plans {
                assert!(
                    key.starts_with("group_edit:act:"),
                    "动作 key 前缀不对: {key}"
                );
            }
        }
    }

    #[test]
    fn save_permissions_maps_to_web_request_order() {
        let mut data = GroupEditData::default();
        data.chat_id = -100123;
        data.supergroup_id = 456;
        data.kind = GroupKind::Supergroup;
        data.can_restrict_members = true;
        let plans = group_edit_action_requests(
            &data,
            &GroupEditAction::SavePermissions(Box::new(GroupPermissions::default())),
        );
        let names: Vec<&str> = plans.iter().map(|(_, request)| request.name()).collect();
        // 请求顺序。
        assert_eq!(
            names,
            vec![
                "setChatPermissions",
                "setChatPaidMessageStarCount",
                "setChatSlowModeDelay",
                "setSupergroupUnrestrictBoostCount"
            ]
        );
        assert!(plans
            .iter()
            .all(|(key, _)| key.starts_with("group_edit:act:")));

        // 基本群没有慢速 / 付费 / 助推免限（showSlowMode / showBoosters 均为 false）。
        let mut basic = GroupEditData::default();
        basic.chat_id = -100123;
        let plans = group_edit_action_requests(
            &basic,
            &GroupEditAction::SavePermissions(Box::new(GroupPermissions::default())),
        );
        let names: Vec<&str> = plans.iter().map(|(_, request)| request.name()).collect();
        assert_eq!(names, vec!["setChatPermissions"]);
    }

    #[test]
    fn save_history_visible_upgrades_basic_group_first() {
        // 超级群 / 频道：直接 toggleSupergroupIsAllHistoryAvailable。
        let mut supergroup = GroupEditData::default();
        supergroup.chat_id = -100123;
        supergroup.supergroup_id = 456;
        supergroup.kind = GroupKind::Supergroup;
        let plans = group_edit_save_history_requests(&supergroup, false);
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].1.name(), "toggleSupergroupIsAllHistoryAvailable");
        assert_eq!(
            plans[0]
                .1
                .value()
                .pointer("/supergroup_id")
                .and_then(Value::as_i64),
            Some(456)
        );
        assert_eq!(
            plans[0]
                .1
                .value()
                .pointer("/is_all_history_available")
                .and_then(Value::as_bool),
            Some(false)
        );

        // 基本群：先 upgradeBasicGroupChatToSupergroupChat；目标值编码在 key 尾段，
        // 升级回包（handle_group_edit_chat 的 :act:upgrade: 分支）再对新的 supergroup 发 toggle。
        let mut basic = GroupEditData::default();
        basic.chat_id = -100123;
        basic.kind = GroupKind::BasicGroup;
        let plans = group_edit_save_history_requests(&basic, true);
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].1.name(), "upgradeBasicGroupChatToSupergroupChat");
        assert_eq!(
            plans[0]
                .1
                .value()
                .pointer("/chat_id")
                .and_then(Value::as_i64),
            Some(-100123)
        );
        assert!(plans[0].0.contains("group_edit:act:upgrade:"));
        assert!(plans[0].0.ends_with(":1"));
        assert_eq!(key_upgrade_history(&plans[0].0), Some(true));
        assert_eq!(key_upgrade_history("group_edit:act:upgrade:-100123"), None);

        // 基本群关闭历史：不升级、不发请求。
        assert!(group_edit_save_history_requests(&basic, false).is_empty());
    }

    #[test]
    fn set_protected_content_maps_to_tdlib_call() {
        // toggleChatHasProtectedContent(chat_id, has_protected_content)。
        let mut data = GroupEditData::default();
        data.chat_id = -100123;
        let plans = group_edit_action_requests(&data, &GroupEditAction::SetProtectedContent(true));
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].0, "group_edit:act:protected:-100123");
        assert_eq!(plans[0].1.name(), "toggleChatHasProtectedContent");
        assert_eq!(
            plans[0]
                .1
                .value()
                .pointer("/chat_id")
                .and_then(Value::as_i64),
            Some(-100123)
        );
        assert_eq!(
            plans[0]
                .1
                .value()
                .pointer("/has_protected_content")
                .and_then(Value::as_bool),
            Some(true)
        );
    }

    #[test]
    fn invite_expiration_text_matches_web_semantics() {
        assert_eq!(invite_expiration_text(0), "永不过期");
        assert!(invite_expiration_text(1).contains("过期"));
        let future = unix_now() as i32 + 3 * 86_400;
        assert!(invite_expiration_text(future).contains("天后过期"));
    }

    #[test]
    fn invite_rows_and_event_rows_parse() {
        let mut data = GroupEditData::default();
        let mut full = sample_full_info();
        full["invite_link"]["expiration_date"] = json!(0);
        group_edit_apply_supergroup_full(&mut data, &full);
        assert_eq!(data.invite_link, "https://t.me/+abc");

        let rows = group_edit_invite_rows_from_reply(&json!({
            "@type": "chatInviteLinks",
            "total_count": 1,
            "invite_links": [full["invite_link"].clone()]
        }));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].member_count, 12);
        assert!(!rows[0].creates_join_request);

        let chats = ChatStore::new();
        let events = group_edit_event_rows(
            &json!({
                "events": [{
                    "@type": "chatEvent",
                    "id": 1i64,
                    "date": 1_700_000_000i64,
                    "member_id": { "@type": "messageSenderUser", "user_id": 7 },
                    "action": { "@type": "chatEventTitleChanged", "old_title": "a", "new_title": "b" }
                }]
            }),
            &users(),
            &chats,
        );
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].actor, "阿泽");
        assert!(events[0].action.contains("名称"));
    }

    #[test]
    fn stats_and_boost_replies_parse() {
        let mut data = GroupEditData::default();
        group_edit_apply_stats(
            &mut data,
            &json!({
                "@type": "chatStatisticsSupergroup",
                "period": { "@type": "dateRange", "start_date": 0, "end_date": 0 },
                "member_count": { "@type": "statisticalValue", "value": 120.0, "previous_value": 100.0, "growth_rate_percentage": 20.0 },
                "message_count": { "@type": "statisticalValue", "value": 2048.0, "previous_value": 1024.0, "growth_rate_percentage": 100.0 },
                "viewer_count": { "@type": "statisticalValue", "value": 512.0, "previous_value": 256.0, "growth_rate_percentage": 100.0 }
            }),
        );
        assert_eq!(data.stats.member_count, 120);
        assert_eq!(data.stats.message_count, 2048);
        assert_eq!(data.stats.view_count, 512);
        assert_eq!(data.stats.growth_7d, 20);

        group_edit_apply_boost(
            &mut data,
            &json!({
                "@type": "chatBoostStatus",
                "boost_url": "",
                "applied_slot_ids": [],
                "level": 3,
                "gift_code_boost_count": 0,
                "boost_count": 21,
                "current_level_boost_count": 7,
                "next_level_boost_count": 14,
                "premium_member_count": 0,
                "premium_member_percentage": 0.0,
                "prepaid_giveaways": []
            }),
        );
        assert_eq!(data.boost_level, 3);
        assert_eq!(data.boost_count, 21);
        assert_eq!(data.next_level_boost_count, 14);

        group_edit_apply_boost_features(
            &mut data,
            &json!({
                "@type": "chatBoostFeatures",
                "features": [],
                "min_profile_background_custom_emoji_boost_level": 0,
                "min_background_custom_emoji_boost_level": 0,
                "min_emoji_status_boost_level": 0,
                "min_chat_theme_background_boost_level": 0,
                "min_custom_background_boost_level": 0,
                "min_custom_emoji_sticker_set_boost_level": 0,
                "min_automatic_translation_boost_level": 4,
                "min_speech_recognition_boost_level": 0,
                "min_sponsored_message_disable_boost_level": 0
            }),
        );
        assert_eq!(data.min_auto_translate_level, 4);
    }

    #[test]
    fn navigation_actions_change_page_only() {
        let mut state = GroupEditState::default();
        assert!(group_edit_apply_navigation(
            &mut state,
            &GroupEditAction::Open(GroupEditPage::Permissions)
        ));
        assert_eq!(state.page, GroupEditPage::Permissions);
        assert!(group_edit_apply_navigation(
            &mut state,
            &GroupEditAction::BackToRoot
        ));
        assert_eq!(state.page, GroupEditPage::Root);
        assert!(!group_edit_apply_navigation(
            &mut state,
            &GroupEditAction::SetHistoryVisible(true)
        ));
    }

    #[test]
    fn group_kind_uses_chat_kind_and_ids() {
        let channel = ChatItem {
            kind: ChatKind::Channel,
            ..Default::default()
        };
        assert_eq!(group_kind_of(&channel), GroupKind::Channel);
        let supergroup = ChatItem {
            kind: ChatKind::Group,
            supergroup_id: Some(1),
            ..Default::default()
        };
        assert_eq!(group_kind_of(&supergroup), GroupKind::Supergroup);
        let basic = ChatItem {
            kind: ChatKind::Group,
            ..Default::default()
        };
        assert_eq!(group_kind_of(&basic), GroupKind::BasicGroup);
    }

    #[test]
    fn statistical_graph_data_parses_multi_series() {
        let update = json!({
            "@type": "statisticalGraphData",
            "json_data": "{\"columns\":[{\"id\":\"joins\",\"name\":\"加入\"},{\"id\":\"leaves\",\"name\":\"退出\"}],\"data\":[{\"x\":100,\"values\":{\"joins\":3,\"leaves\":1}},{\"x\":200,\"values\":{\"joins\":5,\"leaves\":2}}]}",
            "zoom_token": ""
        });
        let (chart, token) = group_edit_chart_from(&update, "joins", "加入与退出", StatAxis::Date);
        assert!(token.is_none());
        assert_eq!(chart.series.len(), 2);
        assert_eq!(chart.series[0].points.len(), 2);
        assert_eq!(chart.series[1].points[1], (200.0, 2.0));
    }

    #[test]
    fn statistics_response_builds_charts_and_async_tokens() {
        let update = json!({
            "@type": "chatStatisticsSupergroup",
            "member_count": {"@type":"statisticalValue","value":128.0,"previous_value":120.0},
            "message_count": {"@type":"statisticalValue","value":64.0,"previous_value":60.0},
            "viewer_count": {"@type":"statisticalValue","value":512.0,"previous_value":500.0},
            "member_count_graph": {"@type":"statisticalGraphAsync","token":"tok-members"},
            "join_graph": {"@type":"statisticalGraphError","error_message":"nope"}
        });
        let mut data = GroupEditData::default();
        let requests = group_edit_apply_stats(&mut data, &update);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].0, "members");
        assert_eq!(requests[0].1, "tok-members");
        // statisticalGraphError 的图表不进列表：
        // 只有 member_count_graph（异步）留下，join_graph 被剔除。
        assert_eq!(data.charts.len(), 1);
        assert_eq!(data.charts[0].key, "members");
        assert!(data.charts[0].loading);
        assert_eq!(data.stats.growth_7d, 8);
    }

    /// 频道统计：12 张图全部按字段名取到，
    /// 标题走 statsPage.graph*（中文来自 assets/locales/features/statsPage.zh-CN.json）。
    #[test]
    fn channel_statistics_builds_all_twelve_charts() {
        let fields = [
            "member_count_graph",
            "join_graph",
            "mute_graph",
            "view_count_by_hour_graph",
            "view_count_by_source_graph",
            "join_by_source_graph",
            "language_graph",
            "message_interaction_graph",
            "instant_view_interaction_graph",
            "message_reaction_graph",
            "story_interaction_graph",
            "story_reaction_graph",
        ];
        let mut object = serde_json::Map::new();
        object.insert("@type".to_owned(), json!("chatStatisticsChannel"));
        object.insert(
            "member_count".to_owned(),
            json!({"@type":"statisticalValue","value":120.0,"previous_value":100.0}),
        );
        object.insert(
            "mean_message_view_count".to_owned(),
            json!({"@type":"statisticalValue","value":12.0,"previous_value":10.0}),
        );
        object.insert("enabled_notifications_percentage".to_owned(), json!(42.5));
        for field in fields {
            object.insert(
                field.to_owned(),
                json!({"@type":"statisticalGraphAsync","token":format!("tok-{field}")}),
            );
        }
        let update = Value::Object(object);
        let mut data = GroupEditData::default();
        let requests = group_edit_apply_stats(&mut data, &update);
        assert_eq!(data.charts.len(), 12, "频道应有 12 张图");
        assert_eq!(
            requests.len(),
            12,
            "12 张异步图都应补发 getStatisticalGraph"
        );
        // 允许侧：全部 figure 都是异步（loading），且标题不是空串。
        assert!(data.charts.iter().all(|chart| chart.loading));
        assert!(data.charts.iter().all(|chart| !chart.title.is_empty()));
        // 顺序：成员 → 加入退出 → 静音 → 按小时浏览 ……
        assert_eq!(data.charts[2].key, "mute");
        assert_eq!(data.charts[3].key, "view_by_hour");
        assert_eq!(data.charts[3].axis, StatAxis::Hour);
        assert_eq!(data.charts[11].key, "story_reaction");
        // 概览趋势：6 个 mean_* 字段里只有给了的那个 + 通知占比。
        assert_eq!(data.stats_trends.len(), 2);
        assert!(data.stats_trends.iter().any(|trend| trend.percent));
    }

    /// 超群统计：8 张图，按小时 / 星期图是柱状 + 序数轴。
    #[test]
    fn supergroup_statistics_builds_eight_charts_with_bar_axes() {
        let update = json!({
            "@type": "chatStatisticsSupergroup",
            "member_count": {"@type":"statisticalValue","value":50.0,"previous_value":40.0},
            "message_count": {"@type":"statisticalValue","value":10.0,"previous_value":9.0},
            "viewer_count": {"@type":"statisticalValue","value":30.0,"previous_value":20.0},
            "sender_count": {"@type":"statisticalValue","value":7.0,"previous_value":6.0},
            "member_count_graph": {"@type":"statisticalGraphAsync","token":"t1"},
            "join_graph": {"@type":"statisticalGraphAsync","token":"t2"},
            "join_by_source_graph": {"@type":"statisticalGraphAsync","token":"t3"},
            "language_graph": {"@type":"statisticalGraphAsync","token":"t4"},
            "message_content_graph": {"@type":"statisticalGraphAsync","token":"t5"},
            "action_graph": {"@type":"statisticalGraphAsync","token":"t6"},
            "day_graph": {"@type":"statisticalGraphAsync","token":"t7"},
            "week_graph": {"@type":"statisticalGraphAsync","token":"t8"}
        });
        let mut data = GroupEditData::default();
        let requests = group_edit_apply_stats(&mut data, &update);
        assert_eq!(data.charts.len(), 8);
        assert_eq!(requests.len(), 8);
        assert_eq!(data.charts[0].axis, StatAxis::Date);
        assert_eq!(data.charts[0].kind, StatSeriesKind::Line);
        // day / week 是分类柱状，X 轴按小时 / 星期显示。
        assert_eq!(data.charts[6].key, "day");
        assert_eq!(data.charts[6].axis, StatAxis::Hour);
        assert_eq!(data.charts[6].kind, StatSeriesKind::Bar);
        assert_eq!(data.charts[7].axis, StatAxis::Weekday);
        // 超群 overview 只多一行「发消息人数」。
        assert_eq!(data.stats_trends.len(), 1);
        assert_eq!(data.stats_trends[0].value, 7.0);
    }

    /// 异步图回包里的 statisticalGraphError：图表从列表移除，不留空图占位。
    #[test]
    fn graph_error_removes_chart_from_list() {
        let mut data = GroupEditData::default();
        data.charts = vec![
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "members".to_owned(),
                title: "成员数".to_owned(),
                loading: true,
                ..Default::default()
            },
            crate::ui::pages::profile_edit::GroupStatChart {
                key: "language".to_owned(),
                title: "语言分布".to_owned(),
                loading: true,
                ..Default::default()
            },
        ];
        // 允许侧：正常回包填数据。
        group_edit_apply_graph(
            &mut data,
            "members",
            &json!({
                "@type": "statisticalGraphData",
                "json_data": "{\"columns\":[{\"id\":\"a\",\"name\":\"成员\"}],\"data\":[{\"x\":100,\"y\":3},{\"x\":200,\"y\":5}]}"
            }),
        );
        assert_eq!(data.charts.len(), 2);
        assert!(!data.charts[0].loading);
        assert_eq!(data.charts[0].series[0].points.len(), 2);
        // 拒绝侧 / 错误：出错的那张直接消失。
        group_edit_apply_graph(
            &mut data,
            "language",
            &json!({"@type": "statisticalGraphError", "error_message": "boom"}),
        );
        assert_eq!(data.charts.len(), 1);
        assert_eq!(data.charts[0].key, "members");
    }

    /// X 轴步长：相邻点间隔识别（小时图 step = 1，日粒度是 86400）。
    #[test]
    fn graph_time_step_reads_point_spacing() {
        let hourly = vec![GroupStatSeries {
            name: "a".to_owned(),
            points: vec![(0.0, 1.0), (1.0, 4.0), (2.0, 2.0)],
        }];
        assert_eq!(graph_time_step(&hourly), Some(1.0));
        let daily = vec![GroupStatSeries {
            name: "a".to_owned(),
            points: vec![(1_700_000_000.0, 1.0), (1_700_086_400.0, 2.0)],
        }];
        assert_eq!(graph_time_step(&daily), Some(86_400.0));
        // 只有一个点 → 识别不出步长。
        let single = vec![GroupStatSeries {
            name: "a".to_owned(),
            points: vec![(5.0, 1.0)],
        }];
        assert_eq!(graph_time_step(&single), None);
    }

    /// chatBoostLink 回包 → 助推链接；空 link 不覆盖已有值。
    #[test]
    fn boost_link_reply_feeds_share_card() {
        let mut data = GroupEditData::default();
        assert!(data.boost_link.is_empty());
        group_edit_apply_boost_link(
            &mut data,
            &json!({"@type": "chatBoostLink", "link": "https://t.me/boost/mychannel", "is_public": true}),
        );
        assert_eq!(data.boost_link, "https://t.me/boost/mychannel");
        // 空 link（服务端没给）：保留原值，不把链接清空。
        group_edit_apply_boost_link(&mut data, &json!({"@type": "chatBoostLink", "link": ""}));
        assert_eq!(data.boost_link, "https://t.me/boost/mychannel");
    }

    /// 助推位：只统计 currently_boosted_chat_id == 0 的槽位。
    #[test]
    fn boost_slots_count_only_free_slots() {
        let update = json!({
            "@type": "chatBoostSlots",
            "slots": [
                {"@type": "chatBoostSlot", "slot_id": 1, "currently_boosted_chat_id": -100123, "start_date": 1, "expiration_date": 2, "cooldown_until_date": 0},
                {"@type": "chatBoostSlot", "slot_id": 2, "currently_boosted_chat_id": 0, "start_date": 0, "expiration_date": 0, "cooldown_until_date": 0},
                {"@type": "chatBoostSlot", "slot_id": 3, "currently_boosted_chat_id": 0, "start_date": 0, "expiration_date": 0, "cooldown_until_date": 0}
            ]
        });
        let mut data = GroupEditData::default();
        group_edit_apply_boost_slots(&mut data, &update);
        assert_eq!(data.boost_free_slots, Some(2));
        // boostChat 只能带一个 slot：取第一个空闲的。
        assert_eq!(group_edit_first_free_slot(&update), Some(2));
        // 全被占用 → 没有可用 slot（拒绝侧：不显示「助推」结果）。
        let busy = json!({
            "@type": "chatBoostSlots",
            "slots": [{"@type": "chatBoostSlot", "slot_id": 9, "currently_boosted_chat_id": -100999, "start_date": 1, "expiration_date": 2, "cooldown_until_date": 0}]
        });
        assert_eq!(group_edit_first_free_slot(&busy), None);
    }

    /// 助推状态：boost_url / 我的 slot / 本级基数都要进数据模型。
    #[test]
    fn boost_status_feeds_link_and_level_base() {
        let mut data = GroupEditData::default();
        group_edit_apply_boost(
            &mut data,
            &json!({
                "@type": "chatBoostStatus",
                "boost_url": "https://t.me/boost/abc",
                "applied_slot_ids": [2],
                "level": 4,
                "gift_code_boost_count": 0,
                "boost_count": 25,
                "current_level_boost_count": 20,
                "next_level_boost_count": 5,
                "premium_member_count": 3,
                "premium_member_percentage": 6.5,
                "prepaid_giveaways": []
            }),
        );
        assert_eq!(data.boost_level, 4);
        assert_eq!(data.boost_count, 25);
        assert_eq!(data.current_level_boost_count, 20);
        assert_eq!(data.boost_url, "https://t.me/boost/abc");
        // boost_url 同时作为 boost_link 的兜底（还没拿到 getChatBoostLink 时）。
        assert_eq!(data.boost_link, "https://t.me/boost/abc");
        assert!(data.boost_applied);
        // 进度条：25 超过上级目标 20（next_level_boost_count < boost_count 的兜底场景）。
        assert_eq!(data.boost_goal_count(), 25);
        assert_eq!(data.boost_progress(), 1.0);
        assert_eq!(data.boost_missing(), 0);
    }

    /// 助推者列表分页：追加页按 id 去重，next_offset 走后清零。
    #[test]
    fn boosters_paging_appends_without_duplicates() {
        let first = json!({
            "@type": "foundChatBoosts",
            "total_count": 3,
            "boosts": [
                {"@type": "chatBoost", "id": "1", "count": 1, "source": {"@type": "chatBoostSourcePremium", "user_id": 5}, "start_date": 1764000000, "expiration_date": 0}
            ],
            "next_offset": "page2"
        });
        let mut data = GroupEditData::default();
        group_edit_apply_boosters(&mut data, &first, false);
        assert_eq!(data.boosters.len(), 1);
        assert_eq!(data.boosters_next_offset, "page2");
        assert_eq!(data.boosters_total_count, 3);

        let second = json!({
            "@type": "foundChatBoosts",
            "total_count": 3,
            "boosts": [
                {"@type": "chatBoost", "id": "1", "count": 1, "source": {"@type": "chatBoostSourcePremium", "user_id": 5}, "start_date": 1764000000, "expiration_date": 0},
                {"@type": "chatBoost", "id": "2", "count": 2, "source": {"@type": "chatBoostSourceGiftCode", "user_id": 6, "gift_code": ""}, "start_date": 1764000100, "expiration_date": 0}
            ],
            "next_offset": ""
        });
        group_edit_apply_boosters(&mut data, &second, true);
        assert_eq!(data.boosters.len(), 2, "重复 id 不应重复追加");
        assert_eq!(data.boosters[1].id, "2");
        assert!(
            data.boosters_next_offset.is_empty(),
            "最后一页后不再有下一页"
        );
    }

    #[test]
    fn boost_features_and_boosters_parse() {
        let features = json!({
            "@type": "chatBoostFeatures",
            "min_automatic_translation_boost_level": 2,
            "features": [{
                "@type": "chatBoostLevelFeatures",
                "level": 2,
                "story_per_day_count": 3,
                "custom_emoji_reaction_count": 1,
                "can_enable_automatic_translation": true
            }]
        });
        let mut data = GroupEditData::default();
        group_edit_apply_boost_features(&mut data, &features);
        assert_eq!(data.min_auto_translate_level, 2);
        assert_eq!(data.boost_perks_by_level.len(), 1);
        assert!(data.boost_perks_by_level[0].1.len() >= 2);

        let boosts = json!({
            "@type": "chatBoosts",
            "boosts": [{
                "@type": "chatBoost",
                "id": "1",
                "count": 2,
                "source": {"@type": "chatBoostSourcePremium", "user_id": 42},
                "start_date": 1764000000,
                "expiration_date": 0
            }]
        });
        group_edit_apply_boosters(&mut data, &boosts, false);
        assert_eq!(data.boosters.len(), 1);
        assert_eq!(data.boosters[0].user_id, 42);
        assert_eq!(data.boosters[0].count, 2);
        assert!(data.boosters[0].date.starts_with("2025-"));
    }

    /// 成员行投影：username / is_admin / is_creator / can_be_edited / is_self 都来自 TDLib JSON。
    #[test]
    fn member_rows_project_admin_flags_and_username() {
        let members = vec![
            json!({"@type": "chatMember", "member_id": {"@type": "messageSenderUser", "user_id": 7i64},
                   "status": {"@type": "chatMemberStatusCreator", "is_anonymous": false, "is_member": true}}),
            json!({"@type": "chatMember", "member_id": {"@type": "messageSenderUser", "user_id": 8i64},
                   "status": {"@type": "chatMemberStatusAdministrator", "can_be_edited": true,
                              "rights": {"@type": "chatAdministratorRights", "can_manage_chat": true}}}),
            json!({"@type": "chatMember", "member_id": {"@type": "messageSenderUser", "user_id": 9i64},
                   "status": {"@type": "chatMemberStatusMember", "member_until_date": 0}}),
        ];
        let mut users: HashMap<i64, UserInfo> = HashMap::new();
        for (id, username) in [(7i64, "owner"), (8, "admin"), (9, "")] {
            users.insert(
                id,
                UserInfo {
                    id,
                    username: (!username.is_empty()).then(|| username.to_owned()),
                    ..Default::default()
                },
            );
        }
        let rows = group_edit_member_rows(&members, &users, 9);
        assert_eq!(rows.len(), 3);
        assert!(rows[0].is_creator && !rows[0].is_admin);
        assert_eq!(rows[0].username, "owner");
        assert!(rows[1].is_admin && rows[1].can_be_edited);
        assert_eq!(rows[1].username, "admin");
        // 自己那一行要标 is_self：菜单不能对自己提升 / 移除。
        assert!(rows[2].is_self);
        assert!(!rows[2].is_admin && !rows[2].can_be_edited);
    }

    #[test]
    fn member_and_admin_rows_keep_deleted_account_flag() {
        let members = vec![json!({
            "@type": "chatMember",
            "member_id": {"@type": "messageSenderUser", "user_id": 7i64},
            "status": {"@type": "chatMemberStatusMember", "member_until_date": 0}
        })];
        let update = json!({
            "@type": "chatAdministrators",
            "administrators": [
                {"@type": "chatAdministrator", "user_id": 7i64, "custom_title": "", "is_owner": false}
            ]
        });
        let mut users: HashMap<i64, UserInfo> = HashMap::new();
        users.insert(
            7,
            UserInfo {
                id: 7,
                deleted: true,
                ..Default::default()
            },
        );
        let rows = group_edit_member_rows(&members, &users, 9);
        assert!(rows[0].deleted, "成员列表里的已删除账户要保留删除标记");
        let admins = group_edit_admin_rows(&update, &users, 9);
        assert!(
            admins[0].deleted,
            "管理员列表里的已删除账户也要保留删除标记"
        );
        let normal = group_edit_member_rows(&members, &HashMap::new(), 9);
        assert!(!normal[0].deleted, "未缓存或普通账户不能误画幽灵头像");
    }

    /// 管理员列表投影：创建者不当作管理员（不能撤销 / 编辑）。
    #[test]
    fn admin_rows_mark_owner_as_creator() {
        let update = json!({
            "@type": "chatAdministrators",
            "administrators": [
                {"@type": "chatAdministrator", "user_id": 7i64, "custom_title": "", "is_owner": true},
                {"@type": "chatAdministrator", "user_id": 8i64, "custom_title": "管理", "is_owner": false}
            ]
        });
        let rows = group_edit_admin_rows(&update, &HashMap::new(), 8);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].is_creator && !rows[0].is_admin);
        // 传入 me_id = 8：只有第二行（user 8）是自己。
        assert!(!rows[0].is_self);
        assert!(rows[1].is_admin && rows[1].can_be_edited);
        assert!(rows[1].is_self);
        assert_eq!(rows[1].status, "管理");
    }

    /// 成员 / 管理员 / 事件日志行都带真实用户照片；已注销账号不展示照片。
    #[test]
    fn member_admin_and_event_rows_keep_user_photos() {
        let photo = AvatarPhoto {
            id: 5,
            file_id: 700,
            ..Default::default()
        };
        let mut users = users();
        if let Some(user) = users.get_mut(&7) {
            user.photo = Some(photo.clone());
        }
        users.insert(
            8,
            UserInfo {
                id: 8,
                deleted: true,
                photo: Some(photo.clone()),
                ..Default::default()
            },
        );

        let members = group_edit_member_rows(
            &[
                json!({
                    "@type": "chatMember",
                    "member_id": {"@type": "messageSenderUser", "user_id": 7},
                    "status": {"@type": "chatMemberStatusMember"}
                }),
                json!({
                    "@type": "chatMember",
                    "member_id": {"@type": "messageSenderUser", "user_id": 8},
                    "status": {"@type": "chatMemberStatusMember"}
                }),
            ],
            &users,
            9,
        );
        assert_eq!(members.len(), 2);
        assert_eq!(members[0].photo.as_ref(), Some(&photo));
        assert_eq!(members[1].photo, None);

        let admins = group_edit_admin_rows(
            &json!({
                "@type": "chatAdministrators",
                "administrators": [
                    {"@type": "chatAdministrator", "user_id": 7, "custom_title": "", "is_owner": false}
                ]
            }),
            &users,
            9,
        );
        assert_eq!(admins.len(), 1);
        assert_eq!(admins[0].photo.as_ref(), Some(&photo));

        let chats = ChatStore::new();
        let events = group_edit_event_rows(
            &json!({
                "events": [{
                    "@type": "chatEvent",
                    "id": 1i64,
                    "date": 1_700_000_000i64,
                    "member_id": {"@type": "messageSenderUser", "user_id": 7},
                    "action": {"@type": "chatEventTitleChanged", "old_title": "a", "new_title": "b"}
                }]
            }),
            &users,
            &chats,
        );
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].sender_user_id, 7);
        assert_eq!(events[0].sender_chat_id, 0);
        assert_eq!(events[0].photo.as_ref(), Some(&photo));

        let mut chats = ChatStore::new();
        let mut chat = crate::store::models::ChatItem::default();
        chat.id = -1009;
        chat.title = "频道".to_owned();
        chat.photo = Some(photo.clone());
        chats.insert(chat);
        let events = group_edit_event_rows(
            &json!({
                "events": [{
                    "@type": "chatEvent",
                    "id": 2i64,
                    "date": 1_700_000_000i64,
                    "member_id": {"@type": "messageSenderChat", "chat_id": -1009},
                    "action": {"@type": "chatEventTitleChanged", "old_title": "a", "new_title": "b"}
                }]
            }),
            &users,
            &chats,
        );
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].sender_user_id, 0);
        assert_eq!(events[0].sender_chat_id, -1009);
        assert_eq!(events[0].photo.as_ref(), Some(&photo));
    }

    /// 成员动作 → setChatMemberStatus（移除 / 撤销 / 加回 / 从列表移除四种状态）。
    #[test]
    fn member_actions_map_to_set_chat_member_status() {
        let mut data = GroupEditData::default();
        data.chat_id = -1001234567890;
        let cases = [
            (GroupEditAction::RemoveMember(7), "group_edit:act:kick:"),
            (GroupEditAction::DemoteMember(7), "group_edit:act:demote:"),
            (GroupEditAction::AddBackMember(7), "group_edit:act:addback:"),
            (
                GroupEditAction::DeleteBannedMember(7),
                "group_edit:act:forget:",
            ),
        ];
        for (action, prefix) in cases {
            let plans = group_edit_action_requests(&data, &action);
            assert_eq!(plans.len(), 1, "{action:?}");
            assert!(plans[0].0.starts_with(prefix), "{action:?}");
            assert!(plans[0].0.ends_with(":7"), "{action:?}");
        }
        let admin = group_edit_action_requests(
            &data,
            &GroupEditAction::SaveAdminRights {
                user_id: 7,
                rights: AdminRights::default(),
                custom_title: String::new(),
            },
        );
        assert!(admin[0].0.starts_with("group_edit:act:admin:"));
        // 打开权限弹窗前先 getChatMember 拿当前 rights。
        let rights = group_edit_action_requests(&data, &GroupEditAction::OpenAdminRights(7));
        assert!(rights[0].0.starts_with("group_edit:act:admin_rights:"));
    }

    /// 管理员权限 JSON → 草稿 → TDLib 结构：不能凭空放大权限。
    #[test]
    fn admin_rights_json_roundtrip_keeps_granted_bits() {
        let status = json!({
            "@type": "chatMemberStatusAdministrator",
            "can_be_edited": true,
            "rights": {
                "@type": "chatAdministratorRights",
                "can_manage_chat": true,
                "can_change_info": true,
                "can_delete_messages": true,
                "can_restrict_members": false,
                "can_invite_users": true,
                "can_pin_messages": false,
                "can_promote_members": false,
                "can_manage_topics": false,
                "can_manage_video_chats": false,
                "is_anonymous": true,
                "can_post_messages": false,
                "can_edit_messages": false,
                "can_manage_direct_messages": false
            }
        });
        let rights = group_edit_admin_rights_from_json(&status).expect("管理员状态要能解析");
        assert!(rights.can_change_info && rights.can_invite_users && rights.is_anonymous);
        assert!(!rights.can_restrict_members && !rights.can_pin_messages);
        match group_edit_td_admin_rights(&rights) {
            td::ChatAdministratorRights::chatAdministratorRights {
                can_manage_chat,
                can_change_info,
                can_restrict_members,
                can_pin_messages,
                can_post_stories,
                is_anonymous,
                ..
            } => {
                assert!(can_manage_chat, "有其它权限时必须隐式带上 can_manage_chat");
                assert!(can_change_info && is_anonymous);
                assert!(!can_restrict_members && !can_pin_messages);
                assert!(!can_post_stories, "弹窗里没有的位必须是 false");
            }
        }
        // 非管理员状态不能当权限解析。
        assert!(group_edit_admin_rights_from_json(
            &json!({"@type": "chatMemberStatusMember", "member_until_date": 0})
        )
        .is_none());
    }
}
