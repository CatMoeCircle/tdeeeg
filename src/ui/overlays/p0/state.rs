//! 草稿类型与对外枚举：各弹窗的表单状态、只读渲染数据、P0Dialog / P0Action。

use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::{Rect, Vec2};

use crate::data::poll_media::PollMediaTarget;
use crate::store::message::MessageView;
use crate::store::models::{AvatarPhoto, ChatItem, ContactItem};
use crate::store::topics::{TopicId, TopicItem};
use crate::ui::pages::message::actions::MessageAction;
use crate::ui::pages::message::poll_dialog::PollDraft;
use crate::ui::pages::message::schedule_dialog::{
    ScheduleDraft, ScheduleRequest, ScheduledMessageView,
};
use crate::ui::pages::profile_edit::GroupPermissions;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewChatDraft {
    pub query: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContactPickerDraft {
    pub query: String,
}

impl ContactPickerDraft {
    /// 提交动作（纯函数，单测断言目标会话来自弹窗打开时的绑定值）。
    ///
    /// `chat_id` 由 `P0Ui::open_contact` 在打开弹窗时绑定，**不读** `P0Data.selected_chat`：
    pub fn send_action(&self, chat_id: i64, user_id: i64) -> Option<P0Action> {
        if chat_id == 0 || user_id == 0 {
            return None;
        }
        Some(P0Action::SendContact { chat_id, user_id })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CreateDraft {
    pub title: String,
    pub description: String,
    pub query: String,
    pub members: BTreeSet<i64>,
}

/// 转发目标里用户明确勾选的一个话题。
///
/// 标题随目标一起保存：话题面板关闭后，目标行副标题还要显示已选话题名。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardTopicChoice {
    pub id: TopicId,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForwardDraft {
    pub message_ids: Vec<i64>,
    /// 分享链接模式：Some 时页面复用转发选择器，但发送的是这条链接而不是消息。
    pub share_link: Option<String>,
    pub query: String,
    /// 已勾选的目标会话（多选：点行体只切换勾选，发送走底部按钮）。
    pub selected: BTreeSet<i64>,
    /// 需要话题的目标会话 -> 已明确勾选的话题；空 / 缺失表示通用话题。
    pub topics: BTreeMap<i64, Vec<ForwardTopicChoice>>,
    /// 当前展开话题面板的目标会话；None = 会话列表。
    pub topic_chat: Option<i64>,
    /// 上一个展开过话题面板的会话：关闭动画期间仍要绘制这个面板。
    pub topic_last: Option<i64>,
    /// 随转发一起发出的评论（ChooseChatsPopup 的 ShareComment 输入框）。
    pub comment: String,
}

impl ForwardDraft {
    /// 切换一个目标会话的勾选状态；只勾选时该目标使用通用话题。
    pub fn toggle_target(&mut self, chat_id: i64) {
        if !self.selected.remove(&chat_id) {
            self.selected.insert(chat_id);
        } else {
            self.topics.remove(&chat_id);
            if self.topic_chat == Some(chat_id) {
                self.topic_chat = None;
            }
        }
    }

    /// 打开话题面板；进入对话本身也把目标勾上，未选话题时默认通用话题。
    pub fn open_topic_panel(&mut self, chat_id: i64) {
        self.selected.insert(chat_id);
        self.topic_chat = Some(chat_id);
        self.topic_last = Some(chat_id);
    }

    /// 关闭话题面板（保留 topic_last 供滑出动画使用）。
    pub fn close_topic_panel(&mut self) {
        self.topic_chat = None;
    }

    pub fn topics_for(&self, chat_id: i64) -> &[ForwardTopicChoice] {
        self.topics.get(&chat_id).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn has_topic(&self, chat_id: i64, topic: TopicId) -> bool {
        self.topics_for(chat_id).iter().any(|item| item.id == topic)
    }

    /// 勾选 / 取消一个话题；通用话题按「清空明确话题」处理。
    pub fn toggle_topic(&mut self, chat_id: i64, topic: TopicId, title: String, is_general: bool) {
        self.selected.insert(chat_id);
        if is_general {
            self.topics.remove(&chat_id);
            return;
        }
        let list = self.topics.entry(chat_id).or_default();
        if let Some(index) = list.iter().position(|item| item.id == topic) {
            list.remove(index);
        } else {
            list.push(ForwardTopicChoice { id: topic, title });
        }
        if list.is_empty() {
            self.topics.remove(&chat_id);
        }
    }

    /// 本次发送需要附带目标话题的会话列表；同一会话可重复出现（多话题）。
    pub fn target_topics(&self) -> Vec<(i64, TopicId)> {
        self.selected
            .iter()
            .flat_map(|id| {
                self.topics_for(*id)
                    .iter()
                    .map(move |topic| (*id, topic.id))
            })
            .collect()
    }
}

/// 分享/转发的发送选项（发送按钮右键菜单里的开关）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForwardOptions {
    /// 静默发送：不发出通知。
    pub silent: bool,
    /// 复制发送：以副本发送，隐藏原作者名称（TDLib `send_copy`）。
    pub send_copy: bool,
    /// 隐藏说明：丢掉原消息的图注（TDLib `remove_caption`）。
    pub remove_captions: bool,
}

/// 实时位置可选的共享时长（秒），与 `LIVE_LOCATION_PERIODS` 一致。
///
/// TDLib `LiveLocation.live_period` 允许 `60..=86400`（`assets/td_api.tl:682` 与
/// 生成代码 `td_api.d.rs:13720` 的注释），三个档位都在区间内。
pub const LIVE_LOCATION_PERIODS: [i32; 3] = [900, 3600, 28800];

/// 普通位置的 live_period（= 不走实时位置）。
pub const LIVE_PERIOD_OFF: i32 = 0;

/// 「我的位置」查询状态。
///
/// TDLib 没有 `getLocation` 这类「取账号自报位置」的函数（`assets/td_api.tl` 里
/// 只有 `location` 类型和一堆带 location 参数的方法，没有无参取位置的函数），
/// 所以数据源只能是账号资料里登记的位置。三态里只有 `Known` 会渲染按钮：
/// **拿不到就隐藏**，不放一个点了没反应的假按钮（V2）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MyLocation {
    /// 还没拿到账号自报位置：不渲染按钮。
    Unknown,
    /// 已知坐标（账号资料里登记的位置）。
    Known(f64, f64),
    /// 确认拿不到（账号没登记位置）：不渲染按钮。
    Unavailable,
}

impl MyLocation {
    /// 可用的坐标（只有 `Known` 有）；UI 据此决定是否画按钮。
    pub fn coordinates(self) -> Option<(f64, f64)> {
        match self {
            Self::Known(latitude, longitude) => Some((latitude, longitude)),
            Self::Unknown | Self::Unavailable => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocationDraft {
    pub latitude: String,
    pub longitude: String,
    pub caption: String,
    pub zoom: i32,
    /// 实时位置共享时长（秒）；0 = 普通位置（`inputMessageLocation`）。
    ///
    /// 普通位置**不能**带 live_period：生成的 `inputMessageLocation` 只有
    /// `location` 一个字段。共享时长走另一个构造器 `inputMessageLiveLocation`，
    /// 由 `App::send_location` 分支处理。
    pub live_period: i32,
    /// 账号自报位置（「我的位置」按钮的数据源）。
    pub my_location: MyLocation,
}

impl Default for LocationDraft {
    fn default() -> Self {
        Self {
            latitude: "39.9042".to_owned(),
            longitude: "116.4074".to_owned(),
            caption: String::new(),
            zoom: 16,
            live_period: LIVE_PERIOD_OFF,
            my_location: MyLocation::Unknown,
        }
    }
}

/// 把 live_period 收敛到 TDLib 允许的区间。
///
/// `0` 表示普通位置（不传 live_period）；其余值夹到 `60..=86400`。
/// 与 `normalizeLivePeriod` 同口径。
pub fn normalize_live_period(seconds: i32) -> i32 {
    if seconds <= 0 {
        return LIVE_PERIOD_OFF;
    }
    seconds.clamp(60, 86_400)
}

/// 地图下方的坐标显示：`纬度°, 经度°`，固定 6 位小数（约 0.1 米）。
///
/// 坐标不合法时返回 `None`
/// 由调用方决定画什么提示。
pub fn format_coordinates(latitude: f64, longitude: f64) -> Option<String> {
    if !latitude.is_finite() || !longitude.is_finite() {
        return None;
    }
    if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
        return None;
    }
    Some(format!("{latitude:.6}°, {longitude:.6}°"))
}

impl LocationDraft {
    pub fn coordinates(&self) -> Option<(f64, f64)> {
        let latitude = self.latitude.trim().parse::<f64>().ok()?;
        let longitude = self.longitude.trim().parse::<f64>().ok()?;
        if !latitude.is_finite()
            || !longitude.is_finite()
            || !(-90.0..=90.0).contains(&latitude)
            || !(-180.0..=180.0).contains(&longitude)
        {
            return None;
        }
        Some((latitude, longitude))
    }

    pub fn pan(&mut self, delta: Vec2) {
        let latitude = self.latitude.trim().parse::<f64>().unwrap_or(39.9042);
        let longitude = self.longitude.trim().parse::<f64>().unwrap_or(116.4074);
        let zoom = self.zoom.clamp(13, 20);
        let scale = 360.0 / (256.0 * 2f64.powi(zoom));
        let next_latitude = (latitude - delta.y as f64 * scale).clamp(-85.0, 85.0);
        let cos = next_latitude.to_radians().cos().max(0.01);
        let next_longitude = longitude + delta.x as f64 * scale / cos;
        let wrapped = next_longitude.rem_euclid(360.0);
        let next_longitude = if wrapped > 180.0 {
            wrapped - 360.0
        } else {
            wrapped
        };
        self.latitude = format!("{next_latitude:.6}");
        self.longitude = format!("{next_longitude:.6}");
    }

    /// 提交动作（纯函数）：目标会话是打开弹窗时绑定的 `chat_id`。
    ///
    /// 经纬度非法或没有绑定会话时返回 `None`（UI 侧不产生动作，避免发一个注定失败的消息）。
    /// `live_period` 会先收敛到 TDLib 允许区间：0 = 普通位置，60..=86400 = 实时位置。
    pub fn send_action(&self, chat_id: i64) -> Option<P0Action> {
        if chat_id == 0 {
            return None;
        }
        let (latitude, longitude) = self.coordinates()?;
        Some(P0Action::SendLocation {
            chat_id,
            latitude,
            longitude,
            caption: self.caption.trim().to_string(),
            live_period: normalize_live_period(self.live_period),
        })
    }

    /// 把「我的位置」写进草稿（拖地图 / 手输之外的另一条入口）。
    ///
    /// 只有 `Known` 才写：未知 / 不可用时不改动草稿，调用方也就不会产生一个
    /// 「看起来点了但什么都没发生」的动作（V2 / V3）。
    /// 返回是否真的写入了坐标（UI 侧据此决定要不要给反馈）。
    pub fn use_my_location(&mut self) -> bool {
        let Some((latitude, longitude)) = self.my_location.coordinates() else {
            return false;
        };
        if !latitude.is_finite() || !longitude.is_finite() {
            return false;
        }
        self.latitude = format!("{latitude:.6}");
        self.longitude = format!("{longitude:.6}");
        true
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChecklistDraft {
    pub title: String,
    pub tasks: Vec<String>,
    /// 允许其他参与者添加任务（TDLib；默认关闭）。
    pub others_can_add_tasks: bool,
    /// 允许其他参与者勾选任务完成（TDLib `others_can_mark_tasks_as_done`；默认关闭）。
    pub others_can_mark_tasks_as_done: bool,
}

impl ChecklistDraft {
    pub fn new() -> Self {
        Self {
            tasks: vec![String::new()],
            ..Default::default()
        }
    }

    pub fn normalized_tasks(&self) -> Vec<String> {
        self.tasks
            .iter()
            .map(|task| task.trim().to_owned())
            .filter(|task| !task.is_empty())
            .collect()
    }

    pub fn is_valid(&self) -> bool {
        self.validation_error().is_none()
    }

    /// 提交前校验的中文原因（`None` = 合法）。
    ///
    /// 与 App 层的 `chat_actions_ext::p0_checklist_error` 判同一件事：
    /// 这里是 UI 侧门禁（V1 第一层），那边是提交端第二层防御，文案保持一致。
    pub fn validation_error(&self) -> Option<&'static str> {
        if self.title.trim().is_empty() {
            return Some("own.overlays.enter_a_checklist_title");
        }
        if self.normalized_tasks().is_empty() {
            return Some("own.overlays.add_at_least_one_task");
        }
        None
    }

    /// 提交动作（纯函数）：目标会话是打开弹窗时绑定的 `chat_id`，
    /// 两个「其他人可以……」开关原样透传给 TDLib。
    pub fn send_action(&self, chat_id: i64) -> Option<P0Action> {
        if chat_id == 0 || self.validation_error().is_some() {
            return None;
        }
        Some(P0Action::SendChecklist {
            chat_id,
            title: self.title.trim().to_string(),
            tasks: self.normalized_tasks(),
            others_can_add_tasks: self.others_can_add_tasks,
            others_can_mark_tasks_as_done: self.others_can_mark_tasks_as_done,
        })
    }

    /// 单条任务的字符上限（TDLib 的默认值）。
    ///
    /// 本端还没接 `getOption`，先按默认值卡住；标题也是 255（`checklist_title_length_max`）。
    pub const TASK_CHAR_LIMIT: usize = 255;

    /// 上移一行；已经在第一行时返回 `false` 且不改内容。
    ///
    /// 仓库没有拖拽基元（`attachments/tray.rs` 顶部注释写明未实现拖动），清单用
    /// 「上移 / 下移」两个小按钮替代拖动排序。返回值让 UI 断言「点了一定动了」（V2）。
    pub fn move_task_up(&mut self, index: usize) -> bool {
        self.move_task(index, -1)
    }

    /// 下移一行；已经在最后一行时返回 `false`。
    pub fn move_task_down(&mut self, index: usize) -> bool {
        self.move_task(index, 1)
    }

    /// [Self::move_task_up] / [Self::move_task_down] 的共用实现：交换相邻两行。
    fn move_task(&mut self, index: usize, delta: isize) -> bool {
        if index >= self.tasks.len() {
            return false;
        }
        let target = index as isize + delta;
        if target < 0 || target as usize >= self.tasks.len() {
            return false;
        }
        self.tasks.swap(index, target as usize);
        true
    }

    /// 把 emoji 插到第 `index` 条任务的光标处，返回插入后的光标（字符下标）。
    ///
    /// `cursor` 是 **字符**下标（egui `CharIndex` 的语义，不是字节下标）：调用方从
    /// `TextEditState` 取不到光标时传 `None`，按「追加到末尾」处理；越界也夹到末尾。
    /// 行号越界返回 `None`（什么都不做）。
    pub fn insert_task_emoji(
        &mut self,
        index: usize,
        emoji: &str,
        cursor: Option<usize>,
    ) -> Option<usize> {
        let task = self.tasks.get_mut(index)?;
        let chars: Vec<char> = task.chars().collect();
        let at = cursor.unwrap_or(chars.len()).min(chars.len());
        let mut next: String = chars[..at].iter().collect();
        next.push_str(emoji);
        next.extend(chars[at..].iter());
        // 插入后仍要守住字符上限：超了就把末尾裁掉（emoji 可能是 ZWJ 多字符序列，
        // 按字符裁不会切坏 UTF-8；截断位置落在序列中间时由字体兜底成可见字符）。
        if next.chars().count() > Self::TASK_CHAR_LIMIT {
            next = next.chars().take(Self::TASK_CHAR_LIMIT).collect();
        }
        *task = next;
        Some((at + emoji.chars().count()).min(Self::TASK_CHAR_LIMIT))
    }
}

/// 非 Premium 时清单弹窗顶部的提示条文案（`None` = 不画）。
///
/// 入口（附件菜单「清单」）本来就会对非会员拦住并 toast，但弹窗也可能被其它路径打开，
/// 所以正文顶部再提示一次。`is_premium == false` 同时表示「未知」：清单是会员功能，
/// 未知时宁可提示也不要静默放行。
///
/// 文案在渲染处走仓库既有的 key `attachment.todoNeedsPremium`
/// （`app/chat_attachments.rs` 的 toast 用的同一句）。
/// `TodoPremiumRequired`（「只有会员能把任务标记为已完成」）与 `TodoPremiumItem` 之类，
/// 语义是「标记完成」而不是「创建清单」，按 §7.2 不拿它顶替、也不编 key。
pub fn checklist_premium_banner(is_premium: bool) -> Option<&'static str> {
    if is_premium {
        None
    } else {
        Some("own.common.sending_checklists_requires_telegram_premium")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportReason {
    Spam,
    Violence,
    Porn,
    ChildAbuse,
    Copyright,
    Other,
}

impl ReportReason {
    pub const ALL: [Self; 6] = [
        Self::Spam,
        Self::Violence,
        Self::Porn,
        Self::ChildAbuse,
        Self::Copyright,
        Self::Other,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Spam => "spam",
            Self::Violence => "violence",
            Self::Porn => "porn",
            Self::ChildAbuse => "child_abuse",
            Self::Copyright => "copyright",
            Self::Other => "other",
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Spam => crate::i18n::tr("ReportChatSpam", "垃圾信息或诈骗"),
            Self::Violence => crate::i18n::tr("ReportChatViolence", "ReportChatViolence"),
            Self::Porn => crate::i18n::tr("ReportChatPornography", "色情内容"),
            Self::ChildAbuse => crate::i18n::tr("ReportChatChild", "儿童虐待"),
            Self::Copyright => crate::i18n::tr_owned("own.overlays.copyright"),
            Self::Other => crate::i18n::tr("LocalOther", "LocalOther"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReportDraft {
    pub message_id: i64,
    pub reason: Option<ReportReason>,
    pub comment: String,
}

/// 删除弹窗里“可按发送者执行”的动作分组。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteActionGroup {
    ReportSpam,
    DeleteAllMessages,
    DeleteAllReactions,
    BanOrRestrict,
}

/// 删除弹窗里的发送者标识（用户 id 为正；以群 / 频道身份发言时 `is_chat = true`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeleteSenderKey {
    pub id: i64,
    pub is_chat: bool,
}

impl DeleteSenderKey {
    pub fn user(id: i64) -> Self {
        Self { id, is_chat: false }
    }

    pub fn chat(id: i64) -> Self {
        Self { id, is_chat: true }
    }
}

/// 删除弹窗里的一位发送者（在打开弹窗时从选中消息快照，避免列表滚动后漂移）。
#[derive(Clone, Debug, PartialEq)]
pub struct DeleteSender {
    pub key: DeleteSenderKey,
    pub name: String,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    /// 本次选中的、由该发送者发出的消息 id。
    pub message_ids: Vec<i64>,
    /// 其中允许走 `reportSupergroupSpam` 的消息 id（按消息属性过滤）。
    pub report_message_ids: Vec<i64>,
}

/// 删除弹窗里的“在社区中封禁”选项（只在会话属于社区且当前用户有权限时出现）。
#[derive(Clone, Debug, PartialEq)]
pub struct DeleteCommunity {
    pub community_id: i64,
    pub can_ban: bool,
    /// `getCommunityMemberChats` 回包；`None` = 尚未返回 / 请求失败。
    pub owned_chat_ids: Option<Vec<i64>>,
    pub joined_chat_ids: Option<Vec<i64>>,
}

/// 超级群管理员删除消息时可用的附加动作快照。
#[derive(Clone, Debug, PartialEq)]
pub struct DeleteAdmin {
    pub can_delete_messages: bool,
    pub can_restrict_members: bool,
    pub senders: Vec<DeleteSender>,
    pub community: Option<DeleteCommunity>,
}

impl DeleteAdmin {
    pub fn can_report_spam(&self) -> bool {
        self.senders
            .iter()
            .any(|sender| !sender.report_message_ids.is_empty())
    }

    /// 某个动作分组可选的发送者 key（举报只列有可举报消息的发送者）。
    pub fn eligible_keys(&self, group: DeleteActionGroup) -> Vec<DeleteSenderKey> {
        self.senders
            .iter()
            .filter(|sender| {
                group != DeleteActionGroup::ReportSpam
                    || !sender.report_message_ids.is_empty()
            })
            .map(|sender| sender.key)
            .collect()
    }
}

/// 删除弹窗的完整草稿（在打开时绑定会话与选中消息，切账户 / 换会话即废弃）。
#[derive(Clone, Debug, PartialEq)]
pub struct DeleteDraft {
    /// 弹窗绑定的会话 id：提交时 App 会再次核对当前会话，避免切会话后误删。
    pub chat_id: i64,
    pub ids: Vec<i64>,
    pub revoke: bool,
    /// 所有选中消息都可为所有人删除（决定“也为对方删除”开关是否显示）。
    pub can_revoke: bool,
    pub admin: Option<DeleteAdmin>,
    /// “只限制权限”模式下的允许权限（默认取群默认成员权限）。
    pub permissions: GroupPermissions,
    /// 群默认允许的权限上限：限制成员时不能给出超过群默认值的权限。
    pub max_permissions: GroupPermissions,
    pub restrict_mode: bool,
    pub community_ban: bool,
    pub selected_report: BTreeSet<DeleteSenderKey>,
    pub selected_delete_all_messages: BTreeSet<DeleteSenderKey>,
    pub selected_delete_all_reactions: BTreeSet<DeleteSenderKey>,
    pub selected_ban: BTreeSet<DeleteSenderKey>,
    pub expanded_report: bool,
    pub expanded_messages: bool,
    pub expanded_reactions: bool,
    pub expanded_ban: bool,
    /// 社区封禁会移除该用户拥有的社区聊天时的二次确认态。
    pub community_confirm: bool,
}

impl DeleteDraft {
    pub fn new(
        chat_id: i64,
        ids: Vec<i64>,
        revoke: bool,
        can_revoke: bool,
        admin: Option<DeleteAdmin>,
        permissions: GroupPermissions,
    ) -> Self {
        Self {
            chat_id,
            ids,
            revoke,
            can_revoke,
            admin,
            max_permissions: permissions.clone(),
            permissions,
            restrict_mode: false,
            community_ban: false,
            selected_report: BTreeSet::new(),
            selected_delete_all_messages: BTreeSet::new(),
            selected_delete_all_reactions: BTreeSet::new(),
            selected_ban: BTreeSet::new(),
            expanded_report: false,
            expanded_messages: false,
            expanded_reactions: false,
            expanded_ban: false,
            community_confirm: false,
        }
    }

    /// 群默认成员权限 → 限制成员面板的初始勾选（勾选 = 允许）。
    pub fn permissions_from_chat(
        permissions: &crate::store::permissions::ChatPermissions,
    ) -> GroupPermissions {
        use crate::store::permissions::ChatPermissions as P;
        let allowed = P::allowed;
        GroupPermissions {
            can_send_basic_messages: allowed(permissions.can_send_basic_messages),
            can_send_photos: allowed(permissions.can_send_photos),
            can_send_videos: allowed(permissions.can_send_videos),
            can_send_files: allowed(permissions.can_send_documents),
            can_send_music: allowed(permissions.can_send_audios),
            can_send_voices: allowed(permissions.can_send_voice_notes),
            can_send_round: allowed(permissions.can_send_video_notes),
            can_send_stickers: allowed(permissions.can_send_other_messages),
            can_send_gifs: allowed(permissions.can_send_other_messages),
            can_send_polls: allowed(permissions.can_send_polls),
            can_embed_links: allowed(permissions.can_add_link_previews),
            can_invite_users: allowed(permissions.can_invite_users),
            can_pin_messages: allowed(permissions.can_pin_messages),
            can_send_reactions: allowed(permissions.can_react_to_messages),
            can_edit_tag: allowed(permissions.can_edit_tag),
            can_change_info: allowed(permissions.can_change_info),
            ..GroupPermissions::default()
        }
    }

    pub fn selected_set(&self, group: DeleteActionGroup) -> &BTreeSet<DeleteSenderKey> {
        match group {
            DeleteActionGroup::ReportSpam => &self.selected_report,
            DeleteActionGroup::DeleteAllMessages => &self.selected_delete_all_messages,
            DeleteActionGroup::DeleteAllReactions => &self.selected_delete_all_reactions,
            DeleteActionGroup::BanOrRestrict => &self.selected_ban,
        }
    }

    pub fn selected_set_mut(&mut self, group: DeleteActionGroup) -> &mut BTreeSet<DeleteSenderKey> {
        match group {
            DeleteActionGroup::ReportSpam => &mut self.selected_report,
            DeleteActionGroup::DeleteAllMessages => &mut self.selected_delete_all_messages,
            DeleteActionGroup::DeleteAllReactions => &mut self.selected_delete_all_reactions,
            DeleteActionGroup::BanOrRestrict => &mut self.selected_ban,
        }
    }

    /// 分组的选中态：0 个 / 部分 / 全部。
    pub fn group_state(&self, group: DeleteActionGroup) -> (usize, usize) {
        let Some(admin) = self.admin.as_ref() else {
            return (0, 0);
        };
        let eligible = admin.eligible_keys(group);
        let selected = self.selected_set(group);
        let count = eligible
            .iter()
            .filter(|key| selected.contains(key))
            .count();
        (count, eligible.len())
    }

    pub fn group_all_selected(&self, group: DeleteActionGroup) -> bool {
        let (selected, total) = self.group_state(group);
        total > 0 && selected == total
    }

    pub fn group_partial(&self, group: DeleteActionGroup) -> bool {
        let (selected, total) = self.group_state(group);
        selected > 0 && selected < total
    }

    /// 组级复选框：未全选 → 全选；已全选 → 全不选。
    pub fn toggle_group_all(&mut self, group: DeleteActionGroup) {
        let Some(admin) = self.admin.as_ref() else {
            return;
        };
        let eligible = admin.eligible_keys(group);
        if eligible.is_empty() {
            return;
        }
        let all = self.group_all_selected(group);
        let selected = self.selected_set_mut(group);
        for key in eligible {
            if all {
                selected.remove(&key);
            } else {
                selected.insert(key);
            }
        }
    }

    pub fn toggle_group_sender(&mut self, group: DeleteActionGroup, key: DeleteSenderKey) {
        let selected = self.selected_set_mut(group);
        if !selected.remove(&key) {
            selected.insert(key);
        }
    }

    pub fn is_group_expanded(&self, group: DeleteActionGroup) -> bool {
        match group {
            DeleteActionGroup::ReportSpam => self.expanded_report,
            DeleteActionGroup::DeleteAllMessages => self.expanded_messages,
            DeleteActionGroup::DeleteAllReactions => self.expanded_reactions,
            DeleteActionGroup::BanOrRestrict => self.expanded_ban,
        }
    }

    pub fn set_group_expanded(&mut self, group: DeleteActionGroup, expanded: bool) {
        match group {
            DeleteActionGroup::ReportSpam => self.expanded_report = expanded,
            DeleteActionGroup::DeleteAllMessages => self.expanded_messages = expanded,
            DeleteActionGroup::DeleteAllReactions => self.expanded_reactions = expanded,
            DeleteActionGroup::BanOrRestrict => self.expanded_ban = expanded,
        }
    }

    /// 组装提交给 App 的删除请求；管理员附加动作只带上真正选中且仍有权限的项。
    pub fn request(&self) -> DeleteRequest {
        let mut request = DeleteRequest {
            chat_id: self.chat_id,
            message_ids: self.ids.clone(),
            revoke: self.revoke,
            report_spam: Vec::new(),
            delete_all_messages: Vec::new(),
            delete_all_reactions: Vec::new(),
            ban: Vec::new(),
            restrict: None,
            community_ban: None,
        };
        let Some(admin) = self.admin.as_ref() else {
            return request;
        };
        if admin.can_report_spam() {
            for sender in &admin.senders {
                if self.selected_report.contains(&sender.key)
                    && !sender.report_message_ids.is_empty()
                {
                    request
                        .report_spam
                        .push((sender.key, sender.report_message_ids.clone()));
                }
            }
        }
        if admin.can_delete_messages {
            request.delete_all_messages = admin
                .eligible_keys(DeleteActionGroup::DeleteAllMessages)
                .into_iter()
                .filter(|key| self.selected_delete_all_messages.contains(key))
                .collect();
            request.delete_all_reactions = admin
                .eligible_keys(DeleteActionGroup::DeleteAllReactions)
                .into_iter()
                .filter(|key| self.selected_delete_all_reactions.contains(key))
                .collect();
        }
        if admin.can_restrict_members {
            let selected: Vec<DeleteSenderKey> = admin
                .eligible_keys(DeleteActionGroup::BanOrRestrict)
                .into_iter()
                .filter(|key| self.selected_ban.contains(key))
                .collect();
            if self.restrict_mode {
                if !selected.is_empty() {
                    let mut permissions = self.permissions.clone();
                    clamp_permissions(&mut permissions, &self.max_permissions);
                    request.restrict = Some((selected, permissions));
                }
            } else {
                request.ban = selected;
            }
        }
        if self.community_ban {
            if let Some(community) = admin.community.as_ref().filter(|community| community.can_ban)
            {
                let keys = admin
                    .senders
                    .iter()
                    .map(|sender| sender.key)
                    .collect::<Vec<_>>();
                if !keys.is_empty() {
                    request.community_ban = Some((community.community_id, keys));
                }
            }
        }
        request
    }
}

/// 逐位取交集：限制成员时最多给出群默认允许的权限。
pub fn clamp_permissions(permissions: &mut GroupPermissions, max: &GroupPermissions) {
    permissions.can_send_basic_messages &= max.can_send_basic_messages;
    permissions.can_send_photos &= max.can_send_photos;
    permissions.can_send_videos &= max.can_send_videos;
    permissions.can_send_files &= max.can_send_files;
    permissions.can_send_music &= max.can_send_music;
    permissions.can_send_voices &= max.can_send_voices;
    permissions.can_send_round &= max.can_send_round;
    permissions.can_send_stickers &= max.can_send_stickers;
    permissions.can_send_gifs &= max.can_send_gifs;
    permissions.can_send_polls &= max.can_send_polls;
    permissions.can_embed_links &= max.can_embed_links;
    permissions.can_invite_users &= max.can_invite_users;
    permissions.can_pin_messages &= max.can_pin_messages;
    permissions.can_send_reactions &= max.can_send_reactions;
    permissions.can_edit_tag &= max.can_edit_tag;
    permissions.can_change_info &= max.can_change_info;
}

/// 删除弹窗确认后提交给 App 的一次性请求（普通删除 + 管理员附加动作）。
#[derive(Clone, Debug, PartialEq)]
pub struct DeleteRequest {
    pub chat_id: i64,
    pub message_ids: Vec<i64>,
    pub revoke: bool,
    pub report_spam: Vec<(DeleteSenderKey, Vec<i64>)>,
    pub delete_all_messages: Vec<DeleteSenderKey>,
    pub delete_all_reactions: Vec<DeleteSenderKey>,
    pub ban: Vec<DeleteSenderKey>,
    pub restrict: Option<(Vec<DeleteSenderKey>, GroupPermissions)>,
    pub community_ban: Option<(i64, Vec<DeleteSenderKey>)>,
}

/// 渲染所需的只读数据。root 可从现有 store 映射，不需要在本模块发请求。
#[derive(Clone, Default)]
pub struct P0Data<'a> {
    pub contacts: &'a [ContactItem],
    /// 成员数 / 订阅数查询：转发目标副标题用；未加载时按未知处理。
    pub membership: Option<&'a crate::store::membership::MembershipStore>,
    /// 完整会话列表的借用（删除弹窗查当前会话类型等）；转发候选见 `forward_chats`。
    pub chats: &'a [&'a ChatItem],
    /// 转发 / 分享弹窗的候选：App 已按 `can_forward_to` 去掉当前账户不能发言的会话；
    /// `chats` 仍保留完整列表，删除弹窗要靠它查当前会话类型。
    pub forward_chats: &'a [&'a ChatItem],
    /// 转发弹窗当前展开话题选择的目标会话标题（未展开时为空）。
    pub forward_topic_title: &'a str,
    /// 需要先选话题的目标会话：论坛群 / 频道私信等。
    pub forward_topic_chats: &'a [i64],
    /// 当前目标是否为论坛群：没有现成话题时仍可提供 General 话题。
    pub forward_topic_is_forum: bool,
    /// 当前目标已加载的话题；`topic_chat` 为空时忽略。
    pub forward_topic_items: &'a [TopicItem],
    pub forward_topic_loading: bool,
    pub messages: &'a [MessageView],
    pub scheduled: &'a [ScheduledMessageView],
    pub selected_chat: Option<i64>,
    /// 外观设置快照：转发目标行的头像圆角与对话列表同一口径（chat_list::avatar_radius_for）。
    /// 未提供时按圆形绘制，不允许退回方角。
    pub settings: Option<&'a crate::settings::Settings>,
    /// 当前私聊对方的显示名（群 / 频道 / 收藏为 None）；
    /// 删除弹窗的「同时为 XXX 删除」要用它，也是取对方 first_name。
    pub peer_name: Option<String>,
    pub scheduled_loading: bool,
    pub message_area: Option<Rect>,
    pub now: i64,
    /// 当前账户是否 Telegram Premium（`getMe().is_premium`，由 App 侧传入）。
    ///
    /// `false` 同时表示「未知」：清单弹窗据此在正文顶部画会员提示条
    /// （见 [checklist_premium_banner]）。入口虽然已经拦了非会员，弹窗仍要能自证。
    pub is_premium: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum P0Dialog {
    NewChat(NewChatDraft),
    NewGroup(CreateDraft),
    NewChannel(CreateDraft),
    /// 创建投票：`chat_id` 在打开弹窗时绑定，切会话不会让草稿漂到别的会话。
    Poll {
        chat_id: i64,
        draft: PollDraft,
    },
    ContactPicker {
        chat_id: i64,
        draft: ContactPickerDraft,
    },
    LocationPicker {
        chat_id: i64,
        draft: LocationDraft,
    },
    Checklist {
        chat_id: i64,
        draft: ChecklistDraft,
    },
    Schedule(ScheduleDraft),
    ScheduledManager {
        chat_id: i64,
    },
    Reschedule {
        chat_id: i64,
        message_id: i64,
        draft: ScheduleDraft,
    },
    Forward(ForwardDraft),
    /// 分享弹窗点「定时消息」后的定时对话框（发同一批转发）。
    ShareSchedule {
        draft: ScheduleDraft,
        chat_ids: Vec<i64>,
        topics: Vec<(i64, TopicId)>,
        message_ids: Vec<i64>,
        comment: String,
        options: ForwardOptions,
    },
    /// 删除弹窗：绑定会话、选中消息、管理员附加动作与限制权限草稿。
    Delete(DeleteDraft),
    Pin {
        id: i64,
        disable_notification: bool,
    },
    Report(ReportDraft),
}

/// 投票媒体缩略图点开时走哪条预览通道。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollPreviewKind {
    /// 本地图片：图片查看器（缩放 / 平移）。
    Photo,
    /// 本地视频：视频查看器（GStreamer 会话）。
    Video,
    /// 本地音乐：rodio 播放器（不弹覆盖层）。
    Audio,
}

/// 投票媒体里需要 App 打开系统对话框的那几种（其余媒体在弹窗里就地输入）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollMediaPick {
    /// 本地图片 / 视频（选项与简介都支持）。
    Gallery,
    /// 本地音乐（只有简介支持）。
    Audio,
}

/// UI 唯一对外输出。业务层负责匹配并调用已有动作方法。
#[derive(Clone, Debug, PartialEq)]
pub enum P0Action {
    Close,
    OpenNewGroup,
    OpenNewChannel,
    OpenChat(i64),
    CreateGroup {
        title: String,
        description: String,
        member_ids: Vec<i64>,
    },
    CreateChannel {
        title: String,
        description: String,
    },
    /// 名片：`chat_id` 是弹窗打开的会话，`user_id` 是被选中的联系人。
    SendContact {
        chat_id: i64,
        user_id: i64,
    },
    SendLocation {
        chat_id: i64,
        latitude: f64,
        longitude: f64,
        caption: String,
        /// 实时位置共享时长（秒）；0 = 普通位置。
        live_period: i32,
    },
    SendChecklist {
        chat_id: i64,
        title: String,
        tasks: Vec<String>,
        others_can_add_tasks: bool,
        others_can_mark_tasks_as_done: bool,
    },
    CreatePoll {
        chat_id: i64,
        draft: PollDraft,
    },
    /// 投票弹窗点了媒体按钮：请 App 打开文件对话框 / 贴纸面板，选完把结果塞回
    /// [`P0Ui::pending_poll_media`]，下一帧由弹窗自己写进草稿。
    PollPickMedia {
        chat_id: i64,
        target: PollMediaTarget,
        kind: PollMediaPick,
    },
    /// 投票弹窗里点了方形缩略图：打开图片 / 视频查看器，或播放本地音乐。
    ///
    /// 只带本地路径：媒体来自文件对话框，文件还在原地，不经过 TDLib。
    PollPreviewMedia {
        path: std::path::PathBuf,
        /// 视频（true）走视频查看器，图片走图片查看器，音乐走 rodio 播放器。
        kind: PollPreviewKind,
        title: String,
    },
    SetSchedule {
        chat_id: i64,
        request: ScheduleRequest,
    },
    LoadScheduled {
        chat_id: i64,
    },
    ScheduledSendNow {
        chat_id: i64,
        message_id: i64,
    },
    ScheduledReschedule {
        chat_id: i64,
        message_id: i64,
        request: ScheduleRequest,
    },
    ScheduledDelete {
        chat_id: i64,
        message_id: i64,
    },
    Forward {
        chat_ids: Vec<i64>,
        /// 需要指定目标话题的会话 -> 话题；其余会话发到默认话题。
        topics: Vec<(i64, TopicId)>,
        message_ids: Vec<i64>,
        comment: String,
        options: ForwardOptions,
    },
    /// 展开转发弹窗里的目标话题列表；App 负责按需拉取。
    LoadForwardTopics {
        chat_id: i64,
    },
    /// 分享链接模式（复用转发选择器）：向选中的会话发送同一条链接。
    ShareLink {
        chat_ids: Vec<i64>,
        topics: Vec<(i64, TopicId)>,
        link: String,
        comment: String,
    },
    /// 分享弹窗里选了「定时消息」：按时间发出同一批转发。
    ShareScheduled {
        chat_ids: Vec<i64>,
        topics: Vec<(i64, TopicId)>,
        message_ids: Vec<i64>,
        comment: String,
        options: ForwardOptions,
        request: ScheduleRequest,
    },
    /// 分享弹窗「发送」右键 →「定时消息」：打开定时表单（对话框由宿主替换）。
    OpenForwardSchedule {
        chat_ids: Vec<i64>,
        topics: Vec<(i64, TopicId)>,
        message_ids: Vec<i64>,
        comment: String,
        options: ForwardOptions,
    },
    Delete(DeleteRequest),
    Pin {
        id: i64,
        disable_notification: bool,
    },
    Unpin {
        id: i64,
    },
    Report {
        id: i64,
        reason: ReportReason,
        comment: String,
    },
    Translate {
        id: i64,
    },
    Message(MessageAction),
}
