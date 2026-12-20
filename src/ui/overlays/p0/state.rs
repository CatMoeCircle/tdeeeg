//! 草稿类型与对外枚举：各弹窗的表单状态、只读渲染数据、P0Dialog / P0Action。

use std::collections::BTreeSet;

use eframe::egui::{Rect, Vec2};

use crate::data::poll_media::PollMediaTarget;
use crate::store::message::MessageView;
use crate::store::models::{ChatItem, ContactItem};
use crate::ui::pages::message::actions::MessageAction;
use crate::ui::pages::message::poll_dialog::PollDraft;
use crate::ui::pages::message::schedule_dialog::{
    ScheduleDraft, ScheduleRequest, ScheduledMessageView,
};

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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForwardDraft {
    pub message_ids: Vec<i64>,
    /// 分享链接模式：Some 时页面复用转发选择器，但发送的是这条链接而不是消息。
    pub share_link: Option<String>,
    pub query: String,
    /// 已勾选的目标会话（多选：点行体只切换勾选，发送走底部按钮）。
    pub selected: BTreeSet<i64>,
    /// 随转发一起发出的评论（ChooseChatsPopup 的 ShareComment 输入框）。
    pub comment: String,
}

impl ForwardDraft {
    /// 切换一个目标会话的勾选状态。
    pub fn toggle_target(&mut self, chat_id: i64) {
        if !self.selected.remove(&chat_id) {
            self.selected.insert(chat_id);
        }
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
            return Some("请填写清单标题");
        }
        if self.normalized_tasks().is_empty() {
            return Some("请至少添加一个任务");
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
        Some("发送清单需要 Telegram Premium")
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
            Self::Violence => crate::i18n::tr("ReportChatViolence", "暴力"),
            Self::Porn => crate::i18n::tr("ReportChatPornography", "色情内容"),
            Self::ChildAbuse => crate::i18n::tr("ReportChatChild", "儿童虐待"),
            Self::Copyright => crate::i18n::tr_own("侵犯版权"),
            Self::Other => crate::i18n::tr("LocalOther", "其他"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReportDraft {
    pub message_id: i64,
    pub reason: Option<ReportReason>,
    pub comment: String,
}

/// 渲染所需的只读数据。root 可从现有 store 映射，不需要在本模块发请求。
#[derive(Clone, Default)]
pub struct P0Data<'a> {
    pub contacts: &'a [ContactItem],
    /// 完整会话列表的借用（删除弹窗查当前会话类型等）；转发候选见 `forward_chats`。
    pub chats: &'a [&'a ChatItem],
    /// 转发 / 分享弹窗的候选：App 已按 `can_forward_to` 去掉当前账户不能发言的会话；
    /// `chats` 仍保留完整列表，删除弹窗要靠它查当前会话类型。
    pub forward_chats: &'a [&'a ChatItem],
    pub messages: &'a [MessageView],
    pub scheduled: &'a [ScheduledMessageView],
    pub selected_chat: Option<i64>,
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
        message_ids: Vec<i64>,
        comment: String,
        options: ForwardOptions,
    },
    Delete {
        ids: Vec<i64>,
        revoke: bool,
        /// 是否允许「也为对方删除」：由业务层查 `getMessageProperties` 后决定，
        /// （仅私聊 / 普通群且消息可 revoke 时为真）。
        can_revoke: bool,
    },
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
        message_ids: Vec<i64>,
        comment: String,
        options: ForwardOptions,
    },
    /// 分享链接模式（复用转发选择器）：向选中的会话发送同一条链接。
    ShareLink {
        chat_ids: Vec<i64>,
        link: String,
        comment: String,
    },
    /// 分享弹窗里选了「定时消息」：按时间发出同一批转发。
    ShareScheduled {
        chat_ids: Vec<i64>,
        message_ids: Vec<i64>,
        comment: String,
        options: ForwardOptions,
        request: ScheduleRequest,
    },
    /// 分享弹窗「发送」右键 →「定时消息」：打开定时表单（对话框由宿主替换）。
    OpenForwardSchedule {
        chat_ids: Vec<i64>,
        message_ids: Vec<i64>,
        comment: String,
        options: ForwardOptions,
    },
    Delete {
        message_ids: Vec<i64>,
        revoke: bool,
    },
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::overlays::p0::P0Ui;

    /// 打开弹窗时就绑定目标会话；提交只使用该绑定值。
    #[test]
    fn compose_dialogs_bind_chat_id_when_opened() {
        let mut ui = P0Ui::default();
        ui.open_poll(11);
        assert!(matches!(
            ui.dialog,
            Some(P0Dialog::Poll { chat_id: 11, .. })
        ));
        ui.open_contact(22);
        assert!(matches!(
            ui.dialog,
            Some(P0Dialog::ContactPicker { chat_id: 22, .. })
        ));
        ui.open_location(33);
        assert!(matches!(
            ui.dialog,
            Some(P0Dialog::LocationPicker { chat_id: 33, .. })
        ));
        ui.open_checklist(44);
        assert!(matches!(
            ui.dialog,
            Some(P0Dialog::Checklist { chat_id: 44, .. })
        ));
    }

    /// 提交动作只认绑定值：切会话（换一个 `P0Ui` 的 selected_chat 语义）不会漂移，
    /// 因为 `send_action` 的入参就是绑定的 chat_id，不读任何实时状态。
    #[test]
    fn submit_actions_use_bound_chat_id_and_never_drift() {
        let mut ui = P0Ui::default();
        ui.open_location(5);
        let Some(P0Dialog::LocationPicker { chat_id, draft }) = ui.dialog.clone() else {
            panic!("位置弹窗应该带着绑定会话");
        };
        assert_eq!(chat_id, 5);
        match draft.send_action(chat_id) {
            Some(P0Action::SendLocation {
                chat_id,
                latitude,
                longitude,
                caption,
                live_period,
            }) => {
                assert_eq!(chat_id, 5);
                assert!((latitude - 39.9042).abs() < 1e-9);
                assert!((longitude - 116.4074).abs() < 1e-9);
                assert!(caption.is_empty());
                // 默认是普通位置：不共享实时位置。
                assert_eq!(live_period, LIVE_PERIOD_OFF);
            }
            other => panic!("期望发送位置动作，实际 {other:?}"),
        }
        // 没绑定会话（0）不产生动作：调用方拿不到可以误发的目标。
        assert_eq!(draft.send_action(0), None);
    }

    /// 实时位置时长必须随发送动作带出去（TDLib 真实位置的唯一来源）。
    ///
    /// 三条断言：默认不带（0）、选了 15 分钟就带 900、越界的值被收敛到
    /// `60..=86400`（TDLib `LiveLocation.live_period` 的合法区间）。
    #[test]
    fn live_period_is_carried_into_the_send_action() {
        let mut draft = LocationDraft::default();
        assert_eq!(
            draft.send_action(7),
            Some(P0Action::SendLocation {
                chat_id: 7,
                latitude: 39.9042,
                longitude: 116.4074,
                caption: String::new(),
                live_period: 0,
            })
        );

        // 15 分钟 / 1 小时 / 8 小时原样带出。
        for period in LIVE_LOCATION_PERIODS {
            draft.live_period = period;
            match draft.send_action(7) {
                Some(P0Action::SendLocation { live_period, .. }) => assert_eq!(live_period, period),
                other => panic!("期望发送位置动作，实际 {other:?}"),
            }
        }

        // 越界值收敛：太小抬到 60，太大压到一天。
        draft.live_period = 5;
        assert_eq!(normalize_live_period(draft.live_period), 60);
        draft.live_period = 999_999;
        assert_eq!(normalize_live_period(draft.live_period), 86_400);
        // 0 / 负数 = 普通位置，不能变成「实时位置 60 秒」。
        assert_eq!(normalize_live_period(0), LIVE_PERIOD_OFF);
        assert_eq!(normalize_live_period(-1), LIVE_PERIOD_OFF);
    }

    /// 地图下方的坐标文本：6 位小数 + `°`，与 `formatCoordinate` 同口径。
    #[test]
    fn coordinates_are_formatted_like_the_web_reference() {
        assert_eq!(
            format_coordinates(39.9042, 116.4074).as_deref(),
            Some("39.904200°, 116.407400°")
        );
        // 负坐标（西经 / 南纬）也要带符号。
        assert_eq!(
            format_coordinates(-33.8688, -70.6693).as_deref(),
            Some("-33.868800°, -70.669300°")
        );
        // 非有限值 / 越界坐标不产生文本（UI 侧改画提示）。
        assert_eq!(format_coordinates(f64::NAN, 0.0), None);
        assert_eq!(format_coordinates(0.0, f64::INFINITY), None);
        assert_eq!(format_coordinates(91.0, 0.0), None);
        assert_eq!(format_coordinates(0.0, 181.0), None);
    }

    /// 「我的位置」写入草稿后必须仍能通过坐标校验（否则点了按钮反而让发送键失效）。
    ///
    /// 同时覆盖反例：`Unknown` / `Unavailable` 不写草稿、不产生动作（V2：不画假按钮）。
    #[test]
    fn my_location_writes_valid_coordinates_into_the_draft() {
        let mut draft = LocationDraft::default();
        // 还没查到：按钮不渲染，写入失败，草稿保持默认。
        assert_eq!(draft.my_location, MyLocation::Unknown);
        assert_eq!(draft.my_location.coordinates(), None);
        assert!(!draft.use_my_location());
        assert_eq!(
            (draft.latitude.as_str(), draft.longitude.as_str()),
            ("39.9042", "116.4074")
        );

        // 确认拿不到也不写。
        draft.my_location = MyLocation::Unavailable;
        assert!(!draft.use_my_location());
        assert_eq!(draft.latitude, "39.9042");

        // 拿到账号自报位置：写进草稿，且仍是合法坐标（发送键可用）。
        draft.my_location = MyLocation::Known(31.2304, 121.4737);
        assert!(draft.use_my_location());
        assert_eq!(
            (draft.latitude.as_str(), draft.longitude.as_str()),
            ("31.230400", "121.473700")
        );
        assert_eq!(draft.coordinates(), Some((31.2304, 121.4737)));
        match draft.send_action(9) {
            Some(P0Action::SendLocation {
                latitude,
                longitude,
                ..
            }) => {
                assert!((latitude - 31.2304).abs() < 1e-9);
                assert!((longitude - 121.4737).abs() < 1e-9);
            }
            other => panic!("我的位置写入后应能直接发送，实际 {other:?}"),
        }
    }

    #[test]
    fn contact_and_checklist_actions_carry_bound_chat_and_switches() {
        let picker = ContactPickerDraft::default();
        assert_eq!(
            picker.send_action(7, 42),
            Some(P0Action::SendContact {
                chat_id: 7,
                user_id: 42
            })
        );
        assert_eq!(picker.send_action(0, 42), None);
        assert_eq!(picker.send_action(7, 0), None);

        let mut draft = ChecklistDraft::new();
        draft.title = " 采购 ".into();
        draft.tasks = vec![" 牛奶 ".into(), "  ".into()];
        draft.others_can_add_tasks = true;
        assert_eq!(
            draft.send_action(7),
            Some(P0Action::SendChecklist {
                chat_id: 7,
                title: "采购".into(),
                tasks: vec!["牛奶".into()],
                others_can_add_tasks: true,
                others_can_mark_tasks_as_done: false,
            })
        );
        assert_eq!(draft.send_action(0), None);
        draft.title = "   ".into();
        assert_eq!(draft.send_action(7), None);
        assert_eq!(draft.validation_error(), Some("请填写清单标题"));
    }

    /// 上移 / 下移只交换相邻两行；第一行上移、最后一行下移必须返回 `false` 且不动内容
    /// （V2：按钮说的就是它做的事，边界处不做事就要如实报告）。
    #[test]
    fn checklist_move_up_down_swaps_neighbours_and_stops_at_edges() {
        let mut draft = ChecklistDraft::new();
        draft.tasks = vec!["甲".into(), "乙".into(), "丙".into()];

        assert!(draft.move_task_down(0));
        assert_eq!(draft.tasks, vec!["乙", "甲", "丙"]);
        assert!(draft.move_task_up(1));
        assert_eq!(draft.tasks, vec!["甲", "乙", "丙"]);

        // 边界：第一行不能再上移，最后一行不能再下移，内容保持原样。
        assert!(!draft.move_task_up(0));
        assert!(!draft.move_task_down(2));
        assert_eq!(draft.tasks, vec!["甲", "乙", "丙"]);
        // 越界下标同样是「没做任何事」。
        assert!(!draft.move_task_up(9));
        assert!(!draft.move_task_down(9));
        assert_eq!(draft.tasks, vec!["甲", "乙", "丙"]);

        // 两行互换是上移 / 下移共用的最小单元。
        let mut pair = ChecklistDraft::new();
        pair.tasks = vec!["一".into(), "二".into()];
        assert!(pair.move_task_down(0));
        assert_eq!(pair.tasks, vec!["二", "一"]);
    }

    /// emoji 插入位置按**字符**下标算（中文 / emoji 都是多字节，按字节会切坏），
    /// 越界与「拿不到光标」都落到末尾。
    #[test]
    fn checklist_insert_emoji_at_char_cursor() {
        let mut draft = ChecklistDraft::new();
        draft.tasks = vec!["买牛奶".into()];

        // 插在最前面：返回插入内容之后的光标（字符下标，单码点 emoji 前进 1）。
        assert_eq!(draft.insert_task_emoji(0, "🥛", Some(0)), Some(1));
        assert_eq!(draft.tasks[0], "🥛买牛奶");
        // 插在中间（字符 2 = 「买」之后）。
        assert_eq!(draft.insert_task_emoji(0, "👍", Some(2)), Some(3));
        assert_eq!(draft.tasks[0], "🥛买👍牛奶");
        // 光标越界 → 末尾。
        assert_eq!(draft.insert_task_emoji(0, "!", Some(999)), Some(6));
        assert_eq!(draft.tasks[0], "🥛买👍牛奶!");
        // 拿不到光标 → 末尾。
        assert_eq!(draft.insert_task_emoji(0, "?", None), Some(7));
        assert_eq!(draft.tasks[0], "🥛买👍牛奶!?");
        // 行号越界 → 什么都不做。
        assert_eq!(draft.insert_task_emoji(3, "x", None), None);
        assert_eq!(draft.tasks.len(), 1);
    }

    /// 插入后仍守住 255 字符上限。
    #[test]
    fn checklist_insert_emoji_keeps_char_limit() {
        let mut draft = ChecklistDraft::new();
        draft.tasks = vec!["a".repeat(ChecklistDraft::TASK_CHAR_LIMIT)];
        draft.insert_task_emoji(0, "🙂", None);
        assert_eq!(
            draft.tasks[0].chars().count(),
            ChecklistDraft::TASK_CHAR_LIMIT
        );
    }

    /// Premium 提示条只在非会员（含未知）时出现。
    #[test]
    fn checklist_premium_banner_only_for_non_premium() {
        assert_eq!(checklist_premium_banner(true), None);
        assert!(checklist_premium_banner(false).is_some());
    }
}
