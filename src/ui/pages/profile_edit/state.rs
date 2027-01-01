//! 页面状态：确认弹窗、对外动作、输出与草稿状态机。
//!
//! 包含 GroupConfirm（确认弹窗种类）、GroupEditAction（用户操作 → App 接线）、
//! GroupEditOutcome（一帧的输出）、GroupEditState（页面内草稿 + sync）。

use super::types::{
    AdminRights, EventLogFilters, GroupEditData, GroupEditPage, GroupKind, GroupPermissions,
    InviteLinkDraft, ReactionsMode, RestrictedMemberDraft, TopicsLayout,
};
use crate::store::models::AvatarPhoto;

/// 删除 / 退出 / 撤销链接确认弹窗。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GroupConfirm {
    Delete,
    Leave,
    RevokeInviteLink,
    DiscardChanges,
}

impl GroupConfirm {
    pub(super) fn title(self, kind: GroupKind) -> String {
        match self {
            Self::Delete => {
                if kind.is_channel() {
                    crate::i18n::tr_owned("ChannelDelete")
                } else {
                    crate::i18n::tr_owned("DeleteThisGroup")
                }
            }
            Self::Leave => {
                if kind.is_channel() {
                    crate::i18n::tr_owned("LeaveChannelMenu")
                } else {
                    crate::i18n::tr_owned("LeaveMegaMenu")
                }
            }
            Self::RevokeInviteLink => crate::i18n::tr("RevokeLink", "Revoke Link"),
            Self::DiscardChanges => crate::i18n::tr("UnsavedChanges", "Unsaved Changes"),
        }
    }

    pub(super) fn about(self, kind: GroupKind) -> String {
        match self {
            Self::Delete => {
                if kind.is_channel() {
                    crate::i18n::tr_owned("own.profile.deleting_the_channel_will_also_delete_all_its_messages_continue")
                } else {
                    crate::i18n::tr_owned(
                        "own.profile.deleting_the_group_will_also_delete_all_its_messages_continue",
                    )
                }
            }
            Self::Leave => {
                if kind.is_channel() {
                    crate::i18n::tr_owned(
                        "own.profile.the_channel_will_be_removed_from_your_chat_list",
                    )
                } else {
                    crate::i18n::tr_owned(
                        "own.profile.the_group_will_be_removed_from_your_chat_list",
                    )
                }
            }
            Self::RevokeInviteLink => {
                crate::i18n::tr_owned("own.profile.the_link_will_stop_working_immediately_continue")
            }
            Self::DiscardChanges => crate::i18n::tr(
                "PhotoEditorDiscardAlert",
                "Are you sure you want to discard all changes?",
            ),
        }
    }

    pub(super) fn primary_label(self, kind: GroupKind) -> String {
        match self {
            Self::Delete => {
                if kind.is_channel() {
                    crate::i18n::tr_owned("ChannelDelete")
                } else {
                    crate::i18n::tr_owned("DeleteThisGroup")
                }
            }
            Self::Leave => {
                if kind.is_channel() {
                    crate::i18n::tr_owned("LeaveChannelMenu")
                } else {
                    crate::i18n::tr_owned("LeaveMegaMenu")
                }
            }
            Self::RevokeInviteLink => crate::i18n::tr("RevokeButton", "Revoke"),
            Self::DiscardChanges => crate::i18n::tr("Discard", "Discard"),
        }
    }
}

/// 编辑页 UI 动作：本模块只产出动作，App 接线成 TDLib 请求。
#[derive(Clone, Debug, PartialEq)]
pub enum GroupEditAction {
    /// 返回上一级（Root 时由 App 关闭编辑页）。
    Back,
    /// 进入二级页。
    Open(GroupEditPage),
    /// 返回主编辑页。
    BackToRoot,
    /// 保存标题（已 trim、非空）。
    SaveTitle(String),
    /// 保存简介（已 trim）。
    SaveDescription(String),
    /// 打开头像编辑器。
    OpenPhotoEditor,
    /// 切换「新成员可见历史」（保存时 toggleSupergroupIsAllHistoryAvailable）。
    /// 当前 UI 不逐帧产出这个动作（保留变体兼容 App）。
    SetHistoryVisible(bool),
    /// 保存时提交「新成员可见历史」：只改历史开关再点保存也要发请求
    /// （与 SaveTitle / SaveDescription 同帧产出）。
    /// App 侧接线：超级群 toggleSupergroupIsAllHistoryAvailable；基本群需先升级。
    SaveHistoryVisible(bool),
    /// 切换「限制保存内容」（hasProtectedContent → TDLib setChatPermissions /
    /// toggleSupergroupHasProtectedContent；App 侧接线待补）。
    SetProtectedContent(bool),
    /// 切换自动翻译。
    SetAutoTranslate(bool),
    /// 保存群组类型（公开 + t.me 用户名）。
    SaveType { public: bool, username: String },
    /// 启用或停用一个已有用户名。
    SetUsernameActive { username: String, active: bool },
    /// 保存默认成员权限（含慢速模式 / 付费消息 / 助推免限）。
    SavePermissions(Box<GroupPermissions>),
    /// 保存话题开关与布局。
    SaveTopics { enabled: bool, layout: TopicsLayout },
    /// 保存私信设置。
    SaveDirectMessages { enabled: bool, star_count: u32 },
    /// 保存表情回应设置。
    SaveReactions {
        mode: ReactionsMode,
        emoji: Vec<String>,
    },
    /// 保存外观（名称色 / 封面色 id；-1 = 默认）。
    SaveAppearance {
        name_color: i32,
        profile_color: i32,
        emoji_status_id: Option<i64>,
    },
    /// 关联讨论组 / 关联群。
    LinkChat(i64),
    /// 取消关联讨论组。
    UnlinkChat,
    /// 新建讨论组。
    CreateDiscussion,
    /// 「谁可以发消息」：只允许成员。
    SetJoinToSend(bool),
    /// 「谁可以发消息」：需管理员批准。
    SetJoinByRequest(bool),
    /// 复制文本（链接等）。
    Copy(String),
    /// 助推页「分享链接」卡上的按钮：还没有 chatBoostLink 时先要 getChatBoostLink。
    CopyBoostLink,
    /// 助推页「加载更多」：按 next_offset 再要一页 chatBoosts。
    LoadMoreBoosters,
    /// 成员页「加载更多」：按 offset 再要一页 getSupergroupMembers。
    LoadMoreMembers,
    /// 成员页失败重试。
    RetryMembers,
    /// 「用我的助推位助推」：getAvailableChatBoostSlots → 取一个空位 → boostChat。
    BoostChat,
    /// 新建邀请链接。
    CreateInviteLink,
    /// 编辑邀请链接（打开页面内编辑弹窗；保留给 App 兜底提示）。
    EditInviteLink(String),
    /// 保存邀请链接编辑（名称 / 人数上限 / 原过期时间）。
    SaveInviteLink {
        link: String,
        name: String,
        member_limit: u32,
        expiration_date: i32,
        creates_join_request: bool,
    },
    /// 撤销邀请链接（确认后）。
    RevokeInviteLink(String),
    /// 从已撤销链接列表中删除记录。
    DeleteRevokedInviteLink(String),
    /// 删除群组 / 频道（确认后）。
    DeleteChat,
    /// 退出群组 / 频道（确认后）。
    LeaveChat,
    /// 重新加载（错误态重试）。
    Retry,
    /// 列表行右键菜单：打开该成员的资料页。
    OpenMemberProfile(i64),
    /// 进入限制成员详情页。
    OpenRestrictedMember(i64),
    /// 列表行右键菜单「设为管理员 / 管理员权限」：由页面打开权限弹窗（App 不处理）。
    OpenAdminRights(i64),
    /// 管理员权限弹窗保存：setChatMemberStatus(Administrator, rights)。
    SaveAdminRights {
        user_id: i64,
        rights: AdminRights,
        custom_title: String,
    },
    /// 撤销管理员（降为普通成员）。
    DemoteMember(i64),
    /// 从群组 / 频道移除成员（status → Banned）。
    RemoveMember(i64),
    /// 黑名单「加回群组 / 频道」（status → Member）。
    AddBackMember(i64),
    /// 黑名单「从列表中移除」（status → Left，解除封禁但不加回）。
    DeleteBannedMember(i64),
    /// 保存受限成员权限与到期时间。
    SaveRestrictedMember {
        user_id: i64,
        permissions: Box<GroupPermissions>,
        until_date: i64,
        is_member: bool,
    },
    /// 从受限成员中移除限制。
    UnrestrictMember(i64),
    /// 阻止 / 封禁成员。
    BanMember(i64),
    /// 切换隐藏成员。
    SetHiddenMembers(bool),
    /// 切换频道签名与发送者资料。
    SetChannelSigning {
        sign_messages: bool,
        show_message_sender: bool,
    },
    /// 切换反垃圾保护。
    SetAggressiveAntiSpam(bool),
    /// 应用近期操作筛选（动作类型 + 指定管理员）。
    ApplyEventFilters {
        filters: EventLogFilters,
        user_ids: Vec<i64>,
    },
    /// 近期操作搜索词变化（服务端查询，重新加载第一页）。
    SetEventQuery(String),
    /// 打开消息卡片里的链接。
    OpenLink(String),
    /// 加载更多近期操作。
    LoadMoreEvents,
}

/// 页面交互结果。
#[derive(Debug, Default)]
pub struct GroupEditOutcome {
    /// 点了返回（Root 时表示退出编辑页）。
    pub back: bool,
    pub actions: Vec<GroupEditAction>,
}

impl GroupEditOutcome {
    pub fn push(&mut self, action: GroupEditAction) {
        if matches!(action, GroupEditAction::Back) {
            self.back = true;
        }
        self.actions.push(action);
    }
}

/// 编辑页列表行右键 / 「…」菜单的一项（数据化保存：`ContextMenu` 里是 FnOnce，
/// 不能塞进需要 Clone 的页面状态）。
#[derive(Clone, Debug)]
pub struct EditMenuEntry {
    pub label: String,
    pub subtitle: Option<String>,
    pub icon: crate::ui::components::icons::Icon,
    pub action: GroupEditAction,
    /// 红色危险项（移除 / 撤销 / 从列表移除）。
    pub danger: bool,
    /// 仍在普通项区，但在它之前插入分隔条。
    pub separator_before: bool,
}

/// 一帧内的右键菜单请求：弹出位置 + 菜单项。
#[derive(Clone, Debug)]
pub struct EditMenuRequest {
    pub position: eframe::egui::Pos2,
    /// `Some` 时优先锚定到按钮矩形；触摸设备使用底部动作面板。
    pub anchor: Option<eframe::egui::Rect>,
    pub touch: bool,
    pub items: Vec<EditMenuEntry>,
}

/// 管理员权限详情草稿。
#[derive(Clone, Debug)]
pub struct AdminEditDraft {
    pub user_id: i64,
    pub name: String,
    pub username: String,
    pub is_bot: bool,
    /// 目标成员头像照片（`user.profile_photo`）。
    pub photo: Option<AvatarPhoto>,
    pub custom_title: String,
    pub original_title: String,
    pub rights: AdminRights,
    pub original_rights: AdminRights,
    /// 目标已经是管理员（true = 修改权限，false = 新设为管理员）。
    pub existing: bool,
    /// getChatMember 已返回权威权限位。
    pub loaded: bool,
}

/// 成员选择弹窗的用途。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MemberPickerMode {
    #[default]
    AddAdmin,
    AddRestriction,
}

/// 成员选择弹窗状态。
#[derive(Clone, Debug, Default)]
pub struct MemberPickerState {
    pub mode: MemberPickerMode,
    pub query: String,
}

/// 页面内草稿状态（每个聊天一份；切换 chat_id 时由 sync 重置）。
#[derive(Clone, Debug)]
pub struct GroupEditState {
    chat_id: Option<i64>,
    pub page: GroupEditPage,
    pub title: String,
    pub about: String,
    /// 标题为空时在输入框下方提示（toast 的本地等价）。
    pub title_error: bool,
    /// 「限制保存内容」草稿。
    pub protected_content: bool,
    pub history_visible: bool,
    pub auto_translate: bool,
    pub is_public: bool,
    pub username: String,
    pub topics_enabled: bool,
    pub topics_layout: usize,
    pub dm_enabled: bool,
    pub dm_stars: u32,
    pub permissions: GroupPermissions,
    pub reactions_mode: ReactionsMode,
    pub selected_reactions: Vec<String>,
    /// 外观页选中项（-1 = 默认）。
    pub name_color: i32,
    pub profile_color: i32,
    pub confirm: Option<GroupConfirm>,
    pub revoke_link: Option<String>,
    /// 邀请链接编辑弹窗草稿；None = 弹窗未打开。
    pub invite_edit: Option<InviteLinkDraft>,
    pub media_expanded: bool,
    pub admin_media_expanded: bool,
    pub admin_stories_expanded: bool,
    pub restricted_media_expanded: bool,
    /// 列表行右键菜单请求（本帧由行发起，同一帧由 menu::group_edit_menu 消费）。
    pub menu: Option<EditMenuRequest>,
    /// 管理员权限弹窗草稿。
    pub admin_edit: Option<AdminEditDraft>,
    /// 受限成员详情页草稿。
    pub restricted_edit: Option<RestrictedMemberDraft>,
    /// 从成员中选择新管理员 / 新限制对象的弹窗。
    pub member_picker: Option<MemberPickerState>,
    /// 近期操作筛选草稿与弹窗展开态。
    pub event_filters: EventLogFilters,
    pub event_filters_applied: EventLogFilters,
    /// 筛选弹窗里勾选的管理员（草稿）；空 = 尚未初始化（按 applied 还原）。
    pub event_filter_users: Vec<i64>,
    /// 已应用到请求的 user_ids（空 = 全部管理员）。
    pub event_filter_users_applied: Vec<i64>,
    pub event_filters_open: bool,
    pub event_search: String,
    /// 已下发到 TDLib 的搜索词。
    pub event_search_applied: String,
    /// 搜索输入防抖到期时刻（`ui.input().time` 口径）。
    pub event_search_due: Option<f64>,
    /// 近期操作请求代号：筛选 / 搜索重载时递增，过期回包按它丢弃。
    pub event_generation: u64,
    /// 新一页事件到达后滚到底部（最新一条贴底）。
    pub event_scroll_to_bottom: bool,
    /// 旧一页插入顶部后要锚住的事件 id（保持视口不跳）。
    pub event_anchor_event_id: Option<i64>,
    pub events_loading: bool,
    pub events_has_more: bool,
    /// 统计页当前隐藏的序列（`chart_key:series_index`）。
    pub stats_hidden_series: Vec<String>,
    pub stats_expanded_people: bool,
    /// 最近一帧是否使用触摸 / 手写笔输入。
    pub touch_mode: bool,
    /// 当前页面进入时刻，供页面过渡使用。
    pub page_entered_at: f64,
}

impl Default for GroupEditState {
    fn default() -> Self {
        Self {
            chat_id: None,
            page: GroupEditPage::Root,
            title: String::new(),
            about: String::new(),
            title_error: false,
            protected_content: false,
            history_visible: true,
            auto_translate: false,
            is_public: false,
            username: String::new(),
            topics_enabled: false,
            topics_layout: 0,
            dm_enabled: false,
            dm_stars: 0,
            permissions: GroupPermissions::default(),
            reactions_mode: ReactionsMode::All,
            selected_reactions: Vec::new(),
            name_color: -1,
            profile_color: -1,
            confirm: None,
            revoke_link: None,
            invite_edit: None,
            media_expanded: false,
            admin_media_expanded: true,
            admin_stories_expanded: false,
            restricted_media_expanded: false,
            menu: None,
            admin_edit: None,
            restricted_edit: None,
            member_picker: None,
            event_filters: EventLogFilters::default(),
            event_filters_applied: EventLogFilters::default(),
            event_filter_users: Vec::new(),
            event_filter_users_applied: Vec::new(),
            event_filters_open: false,
            event_search: String::new(),
            event_search_applied: String::new(),
            event_search_due: None,
            event_generation: 0,
            event_scroll_to_bottom: false,
            event_anchor_event_id: None,
            events_loading: false,
            events_has_more: false,
            stats_hidden_series: Vec::new(),
            stats_expanded_people: false,
            touch_mode: false,
            page_entered_at: 0.0,
        }
    }
}

impl GroupEditState {
    /// 进入新聊天时把只读数据同步成草稿；同一聊天不覆盖用户正在编辑的内容。
    pub fn sync(&mut self, data: &GroupEditData) {
        if self.chat_id == Some(data.chat_id) {
            return;
        }
        self.chat_id = Some(data.chat_id);
        self.page = GroupEditPage::Root;
        self.title = data.title.clone();
        self.about = data.description.clone();
        self.title_error = false;
        self.protected_content = data.has_protected_content;
        self.history_visible = data.is_all_history_available;
        self.auto_translate = data.has_automatic_translation;
        self.is_public = data.has_username;
        self.username = data.username.clone();
        self.topics_enabled = data.is_forum;
        self.topics_layout =
            TopicsLayout::from_flags(data.is_forum, data.has_forum_sidebar, data.has_forum_tabs)
                .index();
        self.dm_enabled = data.direct_messages_enabled;
        self.dm_stars = data.direct_messages_star_count;
        self.permissions = data.permissions.clone();
        self.reactions_mode = data.reactions_mode;
        self.selected_reactions = data.selected_reactions.clone();
        self.name_color = data.accent_color_id;
        self.profile_color = data.profile_accent_color_id;
        self.confirm = None;
        self.revoke_link = None;
        self.invite_edit = None;
        self.media_expanded = false;
        self.admin_media_expanded = true;
        self.admin_stories_expanded = false;
        self.restricted_media_expanded = false;
        self.menu = None;
        self.admin_edit = None;
        self.restricted_edit = None;
        self.member_picker = None;
        self.event_filters = EventLogFilters::default();
        self.event_filters_applied = EventLogFilters::default();
        self.event_filter_users.clear();
        self.event_filter_users_applied.clear();
        self.event_filters_open = false;
        self.event_search.clear();
        self.event_search_applied.clear();
        self.event_search_due = None;
        self.event_generation = 0;
        self.event_scroll_to_bottom = false;
        self.event_anchor_event_id = None;
        self.events_loading = false;
        self.events_has_more = false;
        self.stats_hidden_series.clear();
        self.stats_expanded_people = false;
        self.page_entered_at = 0.0;
    }

    /// 首次只读数据全部到齐后灌进草稿（保留当前二级页与弹窗；加载期间的编辑会被覆盖）。
    pub fn apply_loaded(&mut self, data: &GroupEditData) {
        let page = self.page;
        let confirm = self.confirm;
        let revoke_link = self.revoke_link.clone();
        let invite_edit = self.invite_edit.clone();
        let admin_edit = self.admin_edit.clone();
        let restricted_edit = self.restricted_edit.clone();
        let member_picker = self.member_picker.clone();
        let event_filters = self.event_filters.clone();
        let event_filters_applied = self.event_filters_applied.clone();
        let event_filter_users = self.event_filter_users.clone();
        let event_filter_users_applied = self.event_filter_users_applied.clone();
        let event_filters_open = self.event_filters_open;
        let event_search = self.event_search.clone();
        let event_search_applied = self.event_search_applied.clone();
        let event_search_due = self.event_search_due;
        let event_generation = self.event_generation;
        let event_scroll_to_bottom = self.event_scroll_to_bottom;
        let event_anchor_event_id = self.event_anchor_event_id;
        let stats_hidden_series = self.stats_hidden_series.clone();
        let stats_expanded_people = self.stats_expanded_people;
        let events_loading = self.events_loading;
        let events_has_more = self.events_has_more;
        self.chat_id = None;
        self.sync(data);
        self.page = page;
        self.confirm = confirm;
        self.revoke_link = revoke_link;
        self.invite_edit = invite_edit;
        self.admin_edit = admin_edit;
        self.restricted_edit = restricted_edit;
        self.member_picker = member_picker;
        self.event_filters = event_filters;
        self.event_filters_applied = event_filters_applied;
        self.event_filter_users = event_filter_users;
        self.event_filter_users_applied = event_filter_users_applied;
        self.event_filters_open = event_filters_open;
        self.event_search = event_search;
        self.event_search_applied = event_search_applied;
        self.event_search_due = event_search_due;
        self.event_generation = event_generation;
        self.event_scroll_to_bottom = event_scroll_to_bottom;
        self.event_anchor_event_id = event_anchor_event_id;
        self.stats_hidden_series = stats_hidden_series;
        self.stats_expanded_people = stats_expanded_people;
        self.events_loading = events_loading;
        self.events_has_more = events_has_more;
    }

    pub fn title_dirty(&self, data: &GroupEditData) -> bool {
        self.title.trim() != data.title.trim()
    }

    pub fn about_dirty(&self, data: &GroupEditData) -> bool {
        self.about.trim() != data.description.trim()
    }

    pub fn title_valid(&self) -> bool {
        !self.title.trim().is_empty()
    }
}

// ── 主编辑页显隐规则 ──
