//! 数据类型：群组/频道编辑的数据模型与页面枚举。
//!
//! 包含标题长度上限、GroupKind / GroupEditPage、成员 / 邀请链接 / 事件行、
//! 权限、反应与话题枚举、统计序列，以及页面输入 GroupEditData。

use crate::store::message::MessageView;
use crate::store::models::AvatarPhoto;

/// 群组名上限。
pub const TITLE_MAX: usize = 128;

/// 简介上限兜底值（TDLib option about_length_max， 默认 255）。
pub const ABOUT_DEFAULT_MAX: usize = 255;

/// 群 / 频道类型：基本群、超级群、频道。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum GroupKind {
    /// chatTypeBasicGroup
    #[default]
    BasicGroup,
    /// chatTypeSupergroup（is_channel = false）
    Supergroup,
    /// chatTypeSupergroup（is_channel = true）
    Channel,
}

impl GroupKind {
    pub fn is_channel(self) -> bool {
        matches!(self, Self::Channel)
    }

    pub fn is_basic_group(self) -> bool {
        matches!(self, Self::BasicGroup)
    }

    /// 超级群 / 频道都有 supergroup full info（统计、黑名单、近期操作等）。
    pub fn is_supergroup(self) -> bool {
        matches!(self, Self::Supergroup | Self::Channel)
    }

    /// 严格超级群（不含频道）：黑名单 / 操作日志仅此类群组可见。
    pub fn is_true_supergroup(self) -> bool {
        matches!(self, Self::Supergroup)
    }

    /// 「成员 / 订阅者」文案：频道叫订阅者。
    pub(super) fn members_label(self) -> String {
        if self.is_channel() {
            crate::i18n::tr_owned("ChannelSubscribers")
        } else {
            crate::i18n::tr("ChannelMembers", "ChannelMembers")
        }
    }

    /// 主编辑页标题。
    pub(super) fn edit_title(self) -> String {
        if self.is_channel() {
            crate::i18n::tr_owned("own.profile.edit_channel")
        } else {
            crate::i18n::tr_owned("own.profile.edit_group")
        }
    }
}

/// 编辑页内的二级页（各路由名一一对应）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum GroupEditPage {
    /// 主编辑页
    #[default]
    Root,
    /// 群组类型
    Type,
    /// 讨论 / 关联群
    LinkedChat,
    /// 权限
    Permissions,
    /// 管理员（路由重定向到成员列表，筛「管理员」）
    Admins,
    /// 成员（默认「成员」）
    Members,
    /// 管理员权限详情
    AdminRights,
    /// 受限成员权限详情
    RestrictedMember,
    /// 黑名单 / 被移除用户
    Blacklist,
    /// 近期操作
    EventLog,
    /// 外观 / 名称色
    Appearance,
    /// 私信
    DirectMessages,
    /// 话题
    Topics,
    /// 邀请链接
    InviteLinks,
    /// 助推
    Boost,
    /// 统计
    Stats,
    /// 表情回应
    Reactions,
}

impl GroupEditPage {
    /// 二级页页头标题。
    pub fn title(self, kind: GroupKind) -> String {
        match self {
            Self::Root => kind.edit_title(),
            Self::Type => {
                if kind.is_channel() {
                    crate::i18n::tr("ChannelTypeHeader", "ChannelType")
                } else {
                    crate::i18n::tr("GroupType", "GroupType")
                }
            }
            Self::LinkedChat => crate::i18n::tr("Discussion", "Discussion"),
            Self::Permissions => crate::i18n::tr("ChannelPermissions", "ChannelPermissions"),
            Self::Admins => crate::i18n::tr("ChannelAdministrators", "ChannelAdministrators"),
            Self::Members => kind.members_label(),
            Self::AdminRights => crate::i18n::tr("EditAdminRights", "EditAdmin"),
            Self::RestrictedMember => crate::i18n::tr_owned("own.profile.restricted_members"),
            Self::Blacklist => crate::i18n::tr("ChannelBlacklist", "被移除用户"),
            Self::EventLog => crate::i18n::tr("EventLog", "EventLog"),
            Self::Appearance => crate::i18n::tr("ChangeChannelNameColor2", "Appearance"),
            Self::DirectMessages => crate::i18n::tr("PostSuggestions", "MonoforumMessages"),
            Self::Topics => crate::i18n::tr("Topics", "Topics"),
            Self::InviteLinks => crate::i18n::tr("InviteLinks", "InviteLink"),
            Self::Boost => crate::i18n::tr("Boosts", "BoostLinkButton"),
            Self::Stats => crate::i18n::tr("Statistics", "Statistics"),
            Self::Reactions => crate::i18n::tr("Reactions", "ReactionsByEmotionChartTitle"),
        }
    }

    /// 调试钩子 / 路由 key → 页面（TD_GROUP_EDIT_PAGE 用）。
    pub fn from_key(key: &str) -> Option<Self> {
        Some(match key.trim().to_ascii_lowercase().as_str() {
            "root" | "edit" => Self::Root,
            "type" => Self::Type,
            "linked" | "linked-chat" | "linkedchat" => Self::LinkedChat,
            "permissions" => Self::Permissions,
            "admins" => Self::Admins,
            "admin-rights" | "admin-permissions" => Self::AdminRights,
            "members" => Self::Members,
            "restricted" | "restricted-member" => Self::RestrictedMember,
            "blacklist" | "banned" => Self::Blacklist,
            "event-log" | "eventlog" | "events" => Self::EventLog,
            "appearance" => Self::Appearance,
            "direct-messages" | "directmessages" | "dm" => Self::DirectMessages,
            "topics" => Self::Topics,
            "invite-links" | "invitelinks" | "invites" => Self::InviteLinks,
            "boost" => Self::Boost,
            "stats" => Self::Stats,
            "reactions" => Self::Reactions,
            _ => return None,
        })
    }

    /// 该页页头是否带「保存」（各编辑页有保存；只读列表页没有）。
    pub fn has_save(self) -> bool {
        matches!(
            self,
            Self::Root
                | Self::Type
                | Self::Permissions
                | Self::Topics
                | Self::DirectMessages
                | Self::Reactions
                | Self::Appearance
                | Self::AdminRights
                | Self::RestrictedMember
        )
    }

    /// 详情页返回时回到的父页面。
    pub fn parent_page(self) -> Self {
        match self {
            Self::AdminRights => Self::Admins,
            Self::RestrictedMember => Self::Permissions,
            _ => Self::Root,
        }
    }
}

/// 群组 / 频道的公开用户名。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GroupUsername {
    pub username: String,
    pub editable: bool,
    pub active: bool,
}

/// 成员列表行（管理员 / 成员 / 黑名单共用）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupMemberRow {
    pub id: i64,
    pub name: String,
    /// 已删除 / 空账户（`userTypeDeleted` / `userTypeUnknown`）：头像画幽灵。
    pub deleted: bool,
    /// 头像渐变色下标。
    pub accent: u8,
    /// 用户头像照片（`profile_photo`）；无照片时回退渐变 + 首字母。
    pub photo: Option<AvatarPhoto>,
    pub status: String,
    /// 公开用户名（无则空）。
    pub username: String,
    pub is_admin: bool,
    pub is_creator: bool,
    pub can_be_edited: bool,
    pub is_self: bool,
    pub is_bot: bool,
    pub is_contact: bool,
    pub is_restricted: bool,
    pub restricted_until_date: i64,
    pub custom_title: String,
    pub inviter_user_id: i64,
    pub admin_rights: Option<AdminRights>,
    pub restricted_permissions: Option<GroupPermissions>,
}

/// 邀请链接行（直接用 TDLib chatInviteLink 字段）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupInviteLinkRow {
    pub invite_link: String,
    pub name: String,
    pub member_count: u32,
    /// 人数上限（0 = 不限制）；编辑弹窗原样回传。
    pub member_limit: u32,
    pub is_expired: bool,
    /// `chatInviteLink.expiration_date`（Unix 秒，0 = 永不过期）：编辑时原样回传，避免改名字时把过期时间清掉。
    pub expiration_date: i32,
    /// 「3 天后过期 / 永不过期」等已格式化文案（expirationText 一致）。
    pub expiration_text: String,
    pub creates_join_request: bool,
    pub pending_join_request_count: u32,
    /// supergroupFullInfo.invite_link：主链接不可编辑，也不能撤销。
    pub is_primary: bool,
    /// TDLib `is_revoked`；过期链接与主动撤销链接在页面上分开显示。
    pub is_revoked: bool,
    pub creator_user_id: i64,
}

/// 邀请链接编辑弹窗的草稿（inviteLinkEdit 弹窗：名称 / 人数上限）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InviteLinkDraft {
    pub link: String,
    pub name: String,
    pub member_limit: u32,
    /// 保留原过期时间；弹窗不提供修改（编辑弹窗一致）。
    pub expiration_date: i32,
    /// 保留「需管理员批准」；弹窗不提供修改，避免编辑名字时把审批要求关掉。
    pub creates_join_request: bool,
}

/// 关联讨论组候选行。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupChatChoice {
    pub id: i64,
    pub title: String,
    pub accent: u8,
    /// 会话头像照片（`chat.photo`）。
    pub photo: Option<AvatarPhoto>,
}

/// 近期操作事件行：聊天式时间线的一项（动作胶囊 + 可选的附带消息卡片）。
#[derive(Clone, Debug, Default)]
pub struct GroupEventRow {
    pub id: i64,
    /// 事件时间（Unix 秒）：日期分隔、消息卡片时间行共用。
    pub date: i64,
    /// 操作者用户 id（`messageSenderUser`；0 = 不是用户）。
    pub sender_user_id: i64,
    /// 操作者会话 id（`messageSenderChat`；0 = 不是会话）。
    pub sender_chat_id: i64,
    /// 居中动作行（`messageCustomServiceAction` 视图）；None = 不画动作行。
    pub action: Option<MessageView>,
    /// 附带的消息气泡（原消息 / 编辑后的消息 / 权限变更正文）；None = 只有动作行。
    pub message: Option<Box<MessageView>>,
}

/// 管理员权限（管理员权限弹窗的草稿）。
///
/// 只收录编辑页能操作到的项：群组 / 频道共有的管理位 + 频道专属的发帖 / 编辑 +
/// 论坛话题 + 私信管理。`can_manage_chat`（事件日志 / 助推）由 TDLib 按其它位推导，
/// 不单独开关。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdminRights {
    pub can_change_info: bool,
    pub can_delete_messages: bool,
    pub can_restrict_members: bool,
    pub can_invite_users: bool,
    pub can_pin_messages: bool,
    pub can_manage_topics: bool,
    pub can_manage_video_chats: bool,
    pub can_promote_members: bool,
    pub is_anonymous: bool,
    pub can_post_messages: bool,
    pub can_edit_messages: bool,
    pub can_manage_direct_messages: bool,
    pub can_post_stories: bool,
    pub can_edit_stories: bool,
    pub can_delete_stories: bool,
    pub can_manage_tags: bool,
    pub can_send_welcome_messages: bool,
}

impl Default for AdminRights {
    /// 新建管理员时的默认位：删消息 / 封禁 / 邀请 / 置顶。
    fn default() -> Self {
        Self {
            can_change_info: false,
            can_delete_messages: true,
            can_restrict_members: true,
            can_invite_users: true,
            can_pin_messages: true,
            can_manage_topics: false,
            can_manage_video_chats: false,
            can_promote_members: false,
            is_anonymous: false,
            can_post_messages: false,
            can_edit_messages: false,
            can_manage_direct_messages: false,
            can_post_stories: false,
            can_edit_stories: false,
            can_delete_stories: false,
            can_manage_tags: false,
            can_send_welcome_messages: false,
        }
    }
}

impl AdminRights {
    /// 当前开启的管理权限数量（不含匿名身份）。
    pub fn enabled_count(&self) -> usize {
        [
            self.can_change_info,
            self.can_delete_messages,
            self.can_restrict_members,
            self.can_invite_users,
            self.can_pin_messages,
            self.can_manage_topics,
            self.can_manage_video_chats,
            self.can_promote_members,
            self.can_post_messages,
            self.can_edit_messages,
            self.can_manage_direct_messages,
            self.can_post_stories,
            self.can_edit_stories,
            self.can_delete_stories,
            self.can_manage_tags,
            self.can_send_welcome_messages,
        ]
        .into_iter()
        .filter(|value| *value)
        .count()
    }

    /// 没有管理位时不发送管理员身份，而是降为普通成员。
    pub fn has_any_management_right(&self) -> bool {
        self.enabled_count() > 0
    }
}

/// 「默认成员权限」。
#[derive(Clone, Debug, PartialEq)]
pub struct GroupPermissions {
    pub can_send_basic_messages: bool,
    pub can_send_photos: bool,
    pub can_send_videos: bool,
    pub can_send_files: bool,
    pub can_send_music: bool,
    pub can_send_voices: bool,
    pub can_send_round: bool,
    pub can_send_stickers: bool,
    pub can_send_gifs: bool,
    pub can_send_polls: bool,
    pub can_embed_links: bool,
    pub can_invite_users: bool,
    pub can_pin_messages: bool,
    pub can_send_reactions: bool,
    pub can_edit_tag: bool,
    pub can_change_info: bool,
    /// 慢速模式秒数（0 = 关闭）。
    pub slow_mode_delay: u32,
    /// 付费消息。
    pub charge_per_message: bool,
    pub paid_message_star_count: u32,
    /// 助推者不受限。
    pub unrestrict_boosters: bool,
    pub unrestrict_boost_count: u32,
}

impl Default for GroupPermissions {
    fn default() -> Self {
        Self {
            can_send_basic_messages: true,
            can_send_photos: true,
            can_send_videos: true,
            can_send_files: true,
            can_send_music: true,
            can_send_voices: true,
            can_send_round: true,
            can_send_stickers: true,
            can_send_gifs: true,
            can_send_polls: true,
            can_embed_links: true,
            can_invite_users: true,
            can_pin_messages: true,
            can_send_reactions: true,
            can_edit_tag: false,
            can_change_info: false,
            slow_mode_delay: 0,
            charge_per_message: false,
            paid_message_star_count: 0,
            unrestrict_boosters: false,
            unrestrict_boost_count: 0,
        }
    }
}

impl GroupPermissions {
    /// 9 个发送媒体子项。
    pub(super) fn media_flags_mut(&mut self) -> [&mut bool; 9] {
        [
            &mut self.can_send_photos,
            &mut self.can_send_videos,
            &mut self.can_send_files,
            &mut self.can_send_music,
            &mut self.can_send_voices,
            &mut self.can_send_round,
            &mut self.can_send_stickers,
            &mut self.can_send_gifs,
            &mut self.can_send_polls,
        ]
    }

    pub fn media_enabled_count(&self) -> usize {
        [
            self.can_send_photos,
            self.can_send_videos,
            self.can_send_files,
            self.can_send_music,
            self.can_send_voices,
            self.can_send_round,
            self.can_send_stickers,
            self.can_send_gifs,
            self.can_send_polls,
        ]
        .iter()
        .filter(|on| **on)
        .count()
    }

    /// 媒体总开关：全开 = true；否则关。
    pub fn media_all_on(&self) -> bool {
        self.media_enabled_count() == 9
    }

    /// onMediaAll：总开关一次写 9 个子项。
    pub fn set_all_media(&mut self, on: bool) {
        for flag in self.media_flags_mut() {
            *flag = on;
        }
    }
}

/// 受限成员详情草稿。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RestrictedMemberDraft {
    pub user_id: i64,
    pub name: String,
    pub username: String,
    pub photo: Option<AvatarPhoto>,
    pub is_member: bool,
    pub permissions: GroupPermissions,
    /// Unix 秒；0 = 永久。
    pub until_date: i64,
    pub existing: bool,
    /// 未修改判定的基准：打开详情时灌入，不随后台数据刷新或时间推移变化。
    pub original_permissions: GroupPermissions,
    pub original_until_date: i64,
}

/// 表情回应模式。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ReactionsMode {
    #[default]
    All,
    Some,
    None,
}

/// 话题布局：标签页 / 侧边栏 / 对话列表。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TopicsLayout {
    #[default]
    Tabs,
    Sidebar,
    List,
}

impl TopicsLayout {
    pub fn from_flags(is_forum: bool, has_sidebar: bool, has_tabs: bool) -> Self {
        if !is_forum {
            Self::Tabs
        } else if has_sidebar {
            Self::Sidebar
        } else if has_tabs {
            Self::Tabs
        } else {
            Self::List
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Tabs => 0,
            Self::Sidebar => 1,
            Self::List => 2,
        }
    }

    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Sidebar,
            2 => Self::List,
            _ => Self::Tabs,
        }
    }
}

/// 统计图表数据点：x = Unix 秒（时间序列）或分类序数，y = 数值。
pub type StatPoint = (f64, f64);

/// 统计图表的一条数据序列（TDLib statisticalGraphData 的 columns）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupStatSeries {
    pub name: String,
    /// TDLib `colors` 字段里的语义色名（如 `blue`），空时按序列序号取统一图表色阶。
    pub color_key: Option<String>,
    pub points: Vec<StatPoint>,
}

/// 图表 X 轴含义（决定刻度文案；来自 statistics 图表的语义，不靠数值猜）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatAxis {
    /// Unix 秒 → MM-DD。
    #[default]
    Date,
    /// 0~23 小时（views_by_hour / day graph）。
    Hour,
    /// 0~6 星期（week graph，0 = 周一）。
    Weekday,
    /// 分类序数（来源 / 语言等，按列名的序号显示）。
    Ordinal,
}

/// 图表画法：折线（时间序列）或柱状（分类统计：来源 / 语言 / 小时 / 星期）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatSeriesKind {
    #[default]
    Line,
    /// 阶梯折线：小时分布、按日累计等离散时间桶。
    Step,
    /// 单序列柱状：分类占比或星期分布。
    Bar,
    /// 堆叠柱状：来源、表情回应、消息类型组成。
    StackedBar,
    /// 百分比堆叠面积：语言等组成随时间的变化。
    StackedArea,
    /// 双轴折线：两条量纲不同的序列各自按峰值归一化，共享百分比纵向空间。
    DualLine,
    /// 双轴阶梯折线：浏览 / 分享等交互趋势。
    DualStep,
}

impl StatSeriesKind {
    pub fn is_stacked(self) -> bool {
        matches!(self, Self::StackedBar | Self::StackedArea)
    }

    pub fn is_dual(self) -> bool {
        matches!(self, Self::DualLine | Self::DualStep)
    }

    pub fn is_step(self) -> bool {
        matches!(self, Self::Step | Self::DualStep)
    }

    pub fn uses_slots(self) -> bool {
        matches!(self, Self::Bar | Self::StackedBar)
    }
}

/// 统计页的一张图表（成员曲线 / 加入退出 / 消息类型…）。
///
/// 只有「能画出东西」的图表才会进 `GroupEditData::charts`：异步图带 token 等回包，
/// `statisticalGraphError` 的图表由 `group_edit_apply_graph` 直接移除
/// （`Items.Remove`），不画空图占位。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupStatChart {
    /// 稳定的图表标识（按 chart key 回填异步数据）。
    pub key: String,
    pub title: String,
    pub series: Vec<GroupStatSeries>,
    /// 折线 / 柱状（分类统计用柱状）。
    pub kind: StatSeriesKind,
    /// X 轴含义。
    pub axis: StatAxis,
    /// 可选的分类标签（列式数据里的字符串 x，或本地化展示名）；空时按 [Self::axis] 格式化。
    pub x_labels: Vec<String>,
    /// X 轴步长（= 相邻两点 x 之差；1 = 按小时，7 = 按星期，大数是 Unix 秒的日跨度）。
    /// 识别不出来时为 None，X 轴退回日期 / 序号。
    pub x_step: Option<f64>,
    /// 正在等待 getStatisticalGraph 的异步数据。
    pub loading: bool,
    pub error: Option<String>,
}

/// 统计页概览卡的一张趋势值（chatStatistics*.xxx = statisticalValue）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupStatTrend {
    pub title: String,
    pub value: f64,
    /// statisticalValue.previous_value（没有则为 0）。
    pub previous: f64,
    /// 按百分比显示（enabled_notifications_percentage 这类）。
    pub percent: bool,
}

/// 统计榜单中的用户（热门成员 / 活跃管理员 / 邀请者）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupStatPerson {
    pub user_id: i64,
    pub name: String,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    pub value: i64,
    /// 已格式化的指标摘要；空 = 仅显示主数值。
    pub detail: String,
}

/// 请求详情筛选，映射到 TDLib chatEventLogFilters。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventLogFilters {
    pub message_edits: bool,
    pub message_deletions: bool,
    pub message_pins: bool,
    pub member_joins: bool,
    pub member_leaves: bool,
    pub member_invites: bool,
    pub member_promotions: bool,
    pub member_restrictions: bool,
    pub member_tag_changes: bool,
    pub info_changes: bool,
    pub setting_changes: bool,
    pub invite_link_changes: bool,
    pub video_chat_changes: bool,
    pub forum_changes: bool,
    pub subscription_extensions: bool,
}

impl Default for EventLogFilters {
    fn default() -> Self {
        Self {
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
        }
    }
}

/// 助推者行（getChatBoosts → chatBoosts.boosts）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupBoostRow {
    /// chatBoost.id（字符串，分页去重用）。
    pub id: String,
    pub user_id: i64,
    pub name: String,
    pub accent: u8,
    /// 助推者头像照片（`user.profile_photo`）。
    pub photo: Option<AvatarPhoto>,
    pub count: i32,
    /// 已格式化的助推时间（或来源文案）。
    pub date: String,
}

/// 统计页摘要；图表数据由调用方另行提供。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupStatsSummary {
    pub member_count: u32,
    pub message_count: u64,
    pub view_count: u64,
    pub growth_7d: i64,
}

/// 编辑页全部只读数据（调用方从 TDLib 组装，本模块不改）。
#[derive(Clone, Debug, Default)]
pub struct GroupEditData {
    pub chat_id: i64,
    pub title: String,
    pub description: String,
    /// TDLib option about_length_max（读它，缺省 255）。
    pub about_max: usize,
    pub kind: GroupKind,
    pub photo: Option<crate::store::models::AvatarPhoto>,
    /// 超级群 / 频道 id（普通群为 0）：修改类接口大多要它而不是 chat id。
    pub supergroup_id: i64,
    /// 成员列表当前已拿到的 offset（`getSupergroupMembers` 分页游标）。
    pub members_next_offset: u32,
    /// 成员列表请求在飞：底部显示加载中，禁止重复发起。
    pub members_loading: bool,
    /// 成员列表已经到底（或失败后停止自动续页，重试时清掉）。
    pub members_exhausted: bool,
    /// 成员列表加载失败：页面底部显示重试入口。
    pub members_error: bool,
    /// 普通群 id（超级群 / 频道为 0）。
    pub basic_group_id: i64,
    /// `chat.accent_color_id`（名称色 / 消息强调色，-1 = 默认）。
    pub accent_color_id: i32,
    /// `chat.profile_accent_color_id`（资料页封面色，-1 = 默认）。
    pub profile_accent_color_id: i32,

    // ── 我的成员权限 / 状态 ──
    pub is_creator: bool,
    pub can_change_info: bool,
    pub can_invite_users: bool,
    pub can_restrict_members: bool,
    /// 管理员权限位里的 can_promote_members：能否提升 / 撤销管理员（V1 判定用）。
    pub can_promote_members: bool,

    // ── 类型 / 链接 ──
    pub has_username: bool,
    pub username: String,
    pub invite_link: String,
    pub has_protected_content: bool,
    pub is_forum: bool,
    pub has_forum_sidebar: bool,
    pub has_forum_tabs: bool,
    pub linked_chat_id: i64,
    pub linked_chat_title: String,
    /// 关联讨论组的会话头像（`chat.photo`）。
    pub linked_chat_photo: Option<AvatarPhoto>,
    /// 频道私信群的 chat id（0 = 未开启；来源 supergroupFullInfo.direct_messages_chat_id）。
    pub direct_messages_chat_id: i64,
    pub direct_messages_enabled: bool,
    /// 私信群每条消息的 Stars 价格（来源私信群 supergroup.paid_message_star_count）。
    pub direct_messages_star_count: u32,
    pub joined_to_send_messages: bool,
    pub join_by_request: bool,

    // ── 历史 / 翻译 ──
    pub is_all_history_available: bool,
    pub has_automatic_translation: bool,
    pub boost_level: u32,
    pub min_auto_translate_level: u32,
    pub sign_messages: bool,
    pub show_message_sender: bool,
    pub has_aggressive_anti_spam_enabled: bool,
    pub can_toggle_aggressive_anti_spam: bool,
    pub can_hide_members: bool,
    pub has_hidden_members: bool,
    pub can_get_members: bool,
    pub my_admin_rights: Option<AdminRights>,
    pub usernames: Vec<GroupUsername>,

    // ── 计数 ──
    pub member_count: u32,
    pub admin_count: u32,
    pub banned_count: u32,
    pub restricted_count: u32,
    pub invite_links_count: u32,
    pub boost_count: u32,
    pub next_level_boost_count: u32,
    /// supergroupFullInfo.can_get_statistics：统计接口是否可用。
    pub can_get_statistics: bool,

    // ── 列表数据 ──
    pub members: Vec<GroupMemberRow>,
    pub admins: Vec<GroupMemberRow>,
    pub restricted_members: Vec<GroupMemberRow>,
    pub banned: Vec<GroupMemberRow>,
    pub invite_links: Vec<GroupInviteLinkRow>,
    pub linked_candidates: Vec<GroupChatChoice>,
    pub event_log: Vec<GroupEventRow>,
    /// 近期操作里附带消息卡片共用的消息行排版选项（外观设置 / 头像圆角 / 字号）。
    pub event_row_opts: crate::ui::pages::message::RowOpts,
    pub stats: GroupStatsSummary,
    /// 统计页概览的补充趋势值（频道 / 超群各自的 statisticalValue 字段）。
    pub stats_trends: Vec<GroupStatTrend>,
    pub stat_period_start: i64,
    pub stat_period_end: i64,
    pub top_senders: Vec<GroupStatPerson>,
    pub top_administrators: Vec<GroupStatPerson>,
    pub top_inviters: Vec<GroupStatPerson>,
    /// 统计页图表（按需在 getChatStatistics 回包里补齐）。
    pub charts: Vec<GroupStatChart>,
    /// 助推者列表（getChatBoosts）。
    pub boosters: Vec<GroupBoostRow>,
    /// chatBoosts.next_offset：非空表示还有下一页（「加载更多」用）。
    pub boosters_next_offset: String,
    /// chatBoosts.total_count：助推者分页标题用。
    pub boosters_total_count: u32,
    /// getChatBoostLink → chatBoostLink.link（分享 / 复制用；空 = 还没拿到）。
    pub boost_link: String,
    /// chatBoostStatus.boost_url（管理员可见；boost_link 失败时兜底展示）。
    pub boost_url: String,
    /// chatBoostStatus.current_level_boost_count（进度条起点）。
    pub current_level_boost_count: u32,
    /// chatBoostStatus.applied_slot_ids：非空 =「我」已经在助推这个群。
    pub boost_applied: bool,
    /// getChatBoostLink 是否在飞（按钮显示「获取链接中…」）。
    pub boost_link_loading: bool,
    /// 一页助推者请求是否在飞（「加载更多」按钮显示加载态，避免重复点）。
    pub boosters_loading: bool,
    /// 可用的助推位个数（getAvailableChatBoostSlots 里 currently_boosted_chat_id == 0 的数量）。
    /// None = 还没查过；0 = 没有空位。
    pub boost_free_slots: Option<u32>,
    /// 当前账户是否 Telegram Premium：非会员只能分享链接，不给「助推」按钮。
    pub is_premium: bool,
    /// 各 Boost 等级解锁的功能（getChatBoostFeatures → chatBoostLevelFeatures）。
    pub boost_perks_by_level: Vec<(u32, Vec<String>)>,
    pub permissions: GroupPermissions,
    pub reactions_mode: ReactionsMode,
    pub selected_reactions: Vec<String>,
    /// 当前可用回应的单条消息上限（ChatAvailableReactions.max_reaction_count）。
    pub max_reaction_count: i32,

    // ── 页面状态 ──
    pub loading: bool,
    pub load_error: Option<String>,
}

impl GroupEditData {
    /// 进度条的上级助推数：TDLib 的 next_level_boost_count 是「还差几个」，
    /// 可能小于 boost_count（已超标）。取两者较大值兜底，否则进度条会画出负进度。
    pub fn boost_goal_count(&self) -> u32 {
        self.next_level_boost_count.max(self.boost_count)
    }

    /// 本级已积累的助推数（进度条起点；TDLib 没给时退回 0）。
    pub fn boost_base_count(&self) -> u32 {
        self.current_level_boost_count.min(self.boost_count)
    }

    /// 进度条比例 0..=1：满级（next = 0）时按 1 画满。
    pub fn boost_progress(&self) -> f32 {
        let goal = self.boost_goal_count();
        if goal == 0 {
            return if self.boost_count > 0 { 1.0 } else { 0.0 };
        }
        let base = self.boost_base_count();
        let span = goal.saturating_sub(base);
        if span == 0 {
            return 1.0;
        }
        ((self.boost_count.saturating_sub(base)) as f32 / span as f32).clamp(0.0, 1.0)
    }

    /// 距离下一级还差几个助推（已达标时为 0）。
    pub fn boost_missing(&self) -> u32 {
        self.next_level_boost_count.saturating_sub(self.boost_count)
    }
}

/// 表情回应页的常用 emoji 池。
pub const REACTION_EMOJI_POOL: [&str; 16] = [
    "👍", "❤️", "🔥", "👏", "😁", "🎉", "🤔", "😱", "🙏", "💯", "⚡", "😍", "😢", "😡", "👌", "✨",
];

/// 慢速模式可选秒数。
pub const SLOW_MODE_OPTIONS: [(u32, &str); 8] = [
    (0, "Close"),
    (5, "5 秒"),
    (10, "10 秒"),
    (30, "30 秒"),
    (60, "1 分钟"),
    (300, "5 分钟"),
    (900, "own.common.15_minutes"),
    (3600, "own.common.1_hour"),
];

/// 慢速模式选项文案：按秒、分钟、小时选择复数形式。
pub fn slow_mode_label(seconds: u32, fallback: &str) -> String {
    let (key, count) = match seconds {
        0 => return crate::i18n::tr("ShortMessageLifetimeForever", fallback),
        5 | 10 | 30 => ("Seconds", seconds),
        60 | 300 | 900 => ("Minutes", seconds / 60),
        _ => ("Hours", seconds / 3600),
    };
    crate::i18n::tr_plural(key, fallback, i64::from(count))
}
