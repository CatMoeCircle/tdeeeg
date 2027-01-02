//! 话题（论坛话题 / 频道私信话题）的业务接线。
//!
//! 数据模型与模式判定在 store::topics（纯函数），绘制在 ui::components::topic_row /
//! ui::pages::topics_panel / ui::pages::message::topic_bar；本模块负责：
//! - 按会话解析并缓存展示形态（list / tag / sidebar，见 store::topics::resolve_mode）；
//! - getForumTopics / loadDirectMessagesChatTopics 分页拉话题列表；
//! - getForumTopic / getDirectMessagesChatTopic 拉单个话题（详情页头部与未读快照）；
//! - 打开话题（open_topic）时切换历史请求口径（getForumTopicHistory /
//!   getDirectMessagesChatTopicHistory），发送时补 messageTopicForum /
//!   messageTopicDirectMessages；
//! - 入站更新：updateForumTopic / updateForumTopicInfo / updateDirectMessagesChatTopic。
//!
//! 三种话题布局：
//! - list：chat.view_as_topics == true，话题在对话列表里展开（左栏话题面板）；
//! - tag：对话页话题栏（左栏图标 / 顶部 / 底部胶囊，位置可切换）；
//! - sidebar：对话页右侧话题侧边栏（supergroup.has_forum_sidebar）。

use super::*;

use crate::store::topics::{self, TopicId, TopicItem, TopicModeInfo, TopicPreview, TopicRef};
use crate::tdlib::api::td_api as td;

/// 话题列表每页条数（getForumTopics 的 50）。
const TOPIC_PAGE_LIMIT: i32 = 50;

/// 话题标签栏的位置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TopicTagPosition {
    /// 对话页左侧 72pt 图标栏（默认）。
    #[default]
    Left,
    /// 顶部悬浮分组栏。
    Top,
    /// 底部悬浮分组栏（输入框上方）。
    Bottom,
}

impl TopicTagPosition {
    pub(crate) fn as_u8(self) -> u8 {
        match self {
            Self::Left => 0,
            Self::Top => 1,
            Self::Bottom => 2,
        }
    }

    pub(crate) fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Top,
            2 => Self::Bottom,
            _ => Self::Left,
        }
    }

    /// 点话题栏切换钮轮换（左侧 → 底部 → 顶部 → 左侧）。
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Left => Self::Bottom,
            Self::Bottom => Self::Top,
            Self::Top => Self::Left,
        }
    }
}

/// 一个会话的话题列表状态。
#[derive(Default)]
pub(crate) struct TopicList {
    pub items: Vec<TopicItem>,
    /// 首屏是否已经回来（区分「加载中」和「没有话题」）。
    pub loaded: bool,
    pub loading: bool,
    /// 已经到底（论坛 next_offset 为 0 / 私信群 404）。
    pub exhausted: bool,
    /// forumTopics.total_count（论坛话题总数，只用于调试/文案）。
    pub total: i32,
    /// 论坛话题分页偏移 (offset_date, offset_message_id, offset_forum_topic_id)。
    pub next: (i32, i64, i32),
    /// 请求代号：切会话/重拉后旧响应按代号丢弃。
    pub generation: u64,
    /// 这个列表是频道私信话题（决定请求接口与行样式）。
    pub is_direct_messages: bool,
}

/// 当前打开话题的头部信息（对话页标题 / 副标题）。
#[derive(Clone, Debug, Default)]
pub(crate) struct TopicHeader {
    pub title: String,
    /// 副标题：所属会话标题。
    pub subtitle: String,
}

/// 话题相关的全部 App 状态。
#[derive(Default)]
pub(crate) struct TopicsState {
    /// 会话 -> 展示形态缓存（supergroup 更新时整体失效）。
    pub modes: HashMap<i64, TopicModeInfo>,
    /// 左栏话题面板正在展示的会话（Some 时对话列表被话题列表覆盖）。
    pub panel: Option<i64>,
    /// 上一次打开的话题面板会话：关闭时面板还要滑出，动画期间继续画它。
    pub panel_last: Option<i64>,
    /// 会话 -> 话题列表（对话列表面板与对话页话题栏共用）。
    pub lists: HashMap<i64, TopicList>,
    /// 当前打开的话题（None = 会话的「全部消息」视图）。
    pub current: Option<TopicRef>,
    /// 右侧话题侧边栏是否展开（sidebar 布局）。
    pub sidebar_open: bool,
    /// 话题标签栏位置。
    pub tag_position: TopicTagPosition,
    /// 左栏话题面板的搜索框是否展开。
    pub panel_search: bool,
    /// 左栏话题面板的搜索关键词。
    pub panel_query: String,
    /// 面板搜索框刚展开：下一帧请求焦点。
    pub panel_search_focus: bool,
    /// 请求代号计数器。
    pub seq: u64,
}

impl TopicsState {
    fn next_generation(&mut self) -> u64 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }
}

/// int64 字段：TDLib 有时用 JSON 数字、有时用字符串（order 这类 int64）。
fn int64_field(value: &Value, key: &str) -> i64 {
    let Some(field) = value.get(key) else {
        return 0;
    };
    field
        .as_i64()
        .or_else(|| field.as_str().and_then(|text| text.parse::<i64>().ok()))
        .unwrap_or(0)
}

/// 话题行最后一条消息的预览：发送者名/头像要查 users / chats 表，所以放在 App 侧解析。
fn preview_from_message(
    message: &Value,
    users: &HashMap<i64, UserInfo>,
    chats: &ChatStore,
) -> Option<TopicPreview> {
    if message.is_null() {
        return None;
    }
    let (user_id, sender_chat_id, outgoing) = topics::last_message_sender(message);
    let (sender_name, sender_photo) = if user_id != 0 {
        users
            .get(&user_id)
            .map(|user| (user.display(), user.photo.clone()))
            .unwrap_or_default()
    } else if sender_chat_id != 0 {
        chats
            .get(sender_chat_id)
            .map(|chat| (chat.title.clone(), chat.photo.clone()))
            .unwrap_or_default()
    } else {
        (String::new(), None)
    };
    let content = message.get("content");
    Some(TopicPreview {
        date: crate::store::models::int_field(message, "date").unwrap_or(0),
        text: content
            .map(crate::store::models::content_text)
            .unwrap_or_default(),
        outgoing,
        sender_name,
        sender_photo,
    })
}

/// 论坛话题 JSON -> 展示行。
fn forum_topic_from_json(
    value: &Value,
    users: &HashMap<i64, UserInfo>,
    chats: &ChatStore,
    muted: bool,
) -> Option<TopicItem> {
    let id = topics::forum_topic_id(value)?;
    let name = value
        .pointer("/info/name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let is_general = value
        .pointer("/info/is_general")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let title = if name.trim().is_empty() && is_general {
        crate::i18n::tr("GeneralTopic", "General")
    } else {
        name
    };
    Some(TopicItem {
        id: TopicId::Forum(id),
        title,
        is_general,
        closed: value
            .pointer("/info/is_closed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        pinned: value
            .get("is_pinned")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        icon_color: topics::forum_topic_color(value),
        custom_emoji_id: topics::forum_topic_custom_emoji(value),
        icon_emoji: None,
        muted,
        sender_id: 0,
        deleted: false,
        accent: crate::store::models::avatar_title_index(
            value
                .pointer("/info/name")
                .and_then(Value::as_str)
                .unwrap_or(""),
        ),
        photo: None,
        unread: value
            .get("unread_count")
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32,
        order: int64_field(value, "order"),
        preview: value
            .get("last_message")
            .and_then(|message| preview_from_message(message, users, chats)),
    })
}

/// 频道私信话题 JSON（directMessagesChatTopic）-> 展示行。
fn direct_messages_topic_from_json(
    value: &Value,
    users: &HashMap<i64, UserInfo>,
    chats: &ChatStore,
    self_user_id: Option<i64>,
    muted: bool,
) -> Option<TopicItem> {
    let id = topics::direct_messages_topic_id(value)?;
    let sender_id = value
        .pointer("/sender_id/user_id")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let user = users.get(&sender_id);
    let deleted = user.map(|user| user.deleted).unwrap_or(true);
    let title = if self_user_id == Some(sender_id) {
        crate::i18n::tr("SavedMessages", "SavedMessages")
    } else if deleted {
        crate::i18n::tr("HiddenUser", "HiddenName")
    } else {
        user.map(UserInfo::display)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| crate::i18n::tr("HiddenUser", "HiddenName"))
    };
    let display = user.map(UserInfo::display).unwrap_or_default();
    Some(TopicItem {
        id: TopicId::DirectMessages(id),
        title,
        is_general: false,
        closed: false,
        pinned: false,
        icon_color: topics::DEFAULT_TOPIC_COLOR,
        custom_emoji_id: 0,
        icon_emoji: None,
        muted,
        sender_id,
        deleted,
        accent: user
            .map(|user| user.accent)
            .unwrap_or_else(|| crate::store::models::avatar_title_index(&display)),
        photo: user.and_then(|user| user.photo.clone()),
        unread: value
            .get("unread_count")
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32,
        order: int64_field(value, "order"),
        preview: value
            .get("last_message")
            .and_then(|message| preview_from_message(message, users, chats)),
    })
}

impl App {
    /// 当前会话的话题展示形态（必要时排队 getSupergroup 并先返回 None）。
    pub(crate) fn topic_mode(&mut self, chat_id: i64) -> TopicModeInfo {
        if let Some(info) = self.topics.modes.get(&chat_id) {
            return *info;
        }
        let Some((supergroup_id, view_as_topics)) = self
            .chats
            .get(chat_id)
            .map(|item| (item.supergroup_id, item.view_as_topics))
        else {
            return TopicModeInfo::none();
        };
        let Some(supergroup_id) = supergroup_id else {
            let info = TopicModeInfo::none();
            self.topics.modes.insert(chat_id, info);
            return info;
        };
        if let Some(info) = self
            .membership
            .supergroup(supergroup_id)
            .map(|supergroup| topics::resolve_mode(view_as_topics, Some(supergroup)))
        {
            self.topics.modes.insert(chat_id, info);
            return info;
        }
        if !self.mock {
            self.queue.push(
                format!("topics_supergroup:{supergroup_id}"),
                Priority::High,
                td::get_supergroup(supergroup_id),
            );
        }
        TopicModeInfo::none()
    }

    /// 当前打开话题对应的列表行（详情页头像 / 标题用）。
    pub(crate) fn topic_current_item(&self, chat_id: i64) -> Option<TopicItem> {
        let topic = self
            .topics
            .current
            .filter(|topic| topic.chat_id == chat_id)?;
        self.topics
            .lists
            .get(&chat_id)
            .and_then(|list| list.items.iter().find(|item| item.id == topic.id).cloned())
    }

    /// 某个会话的话题列表（只读；未加载时返回 None）。
    pub(crate) fn topic_list(&self, chat_id: i64) -> Option<&TopicList> {
        self.topics.lists.get(&chat_id)
    }

    /// 当前打开话题的头部信息。
    pub(crate) fn topic_header(&self) -> Option<TopicHeader> {
        let topic = self.topics.current?;
        let chat_title = self
            .chats
            .get(topic.chat_id)
            .map(|chat| chat.title.clone())
            .unwrap_or_default();
        let item = self
            .topics
            .lists
            .get(&topic.chat_id)
            .and_then(|list| list.items.iter().find(|item| item.id == topic.id))?;
        Some(TopicHeader {
            title: item.title.clone(),
            subtitle: chat_title,
        })
    }

    /// 发送消息时要带的 topic（评论线程优先，见 chat_actions）。
    pub(crate) fn outgoing_topic_input(&self) -> Option<td::MessageTopic> {
        let topic = self
            .topics
            .current
            .filter(|topic| Some(topic.chat_id) == self.selected_chat)?;
        match topic.id {
            TopicId::Forum(id) => Some(td::MessageTopic::messageTopicForum { forum_topic_id: id }),
            TopicId::DirectMessages(id) => Some(td::MessageTopic::messageTopicDirectMessages {
                direct_messages_chat_topic_id: id,
            }),
        }
    }

    /// 当前打开的会话视图是否接纳这条消息。
    ///
    /// 全部消息视图（`topics.current == None`）接纳整个会话；话题详情只接纳
    /// topic_id 与当前话题一致的消息。调用方负责先确认 chat_id 是当前会话。
    pub(crate) fn message_matches_current_topic(
        &self,
        chat_id: i64,
        topic_id: Option<TopicId>,
    ) -> bool {
        topics::message_visible_in_view(self.topics.current, self.selected_chat, chat_id, topic_id)
    }

    /// 频道私信群：受管理且没有选中话题时不允许发送。
    pub(crate) fn dm_topic_send_blocked(&mut self) -> bool {
        let Some(chat_id) = self.selected_chat else {
            return false;
        };
        let info = self.topic_mode(chat_id);
        info.dm_needs_topic() && self.topics.current.is_none()
    }

    /// 打开会话时维护话题状态：解析模式、需要话题栏时确保列表已排队。
    pub(crate) fn maintain_topics(&mut self) {
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        let info = self.topic_mode(chat_id);
        if info.mode.shows_bar() {
            self.ensure_topic_list(chat_id, info.is_direct_messages);
        }
    }

    /// 确保话题列表首屏已请求（已加载 / 加载中 / 到底时不重复发）。
    pub(crate) fn ensure_topic_list(&mut self, chat_id: i64, is_direct_messages: bool) {
        if self.mock {
            return;
        }
        if self
            .topics
            .lists
            .get(&chat_id)
            .is_some_and(|list| list.loaded || list.loading || list.exhausted)
        {
            return;
        }
        let generation = self.topics.next_generation();
        let list = self.topics.lists.entry(chat_id).or_default();
        list.loading = true;
        list.is_direct_messages = is_direct_messages;
        list.generation = generation;
        let request: crate::tdlib::api::request::TdRequest = if is_direct_messages {
            td::load_direct_messages_chat_topics(chat_id, TOPIC_PAGE_LIMIT).into()
        } else {
            td::get_forum_topics(chat_id, String::new(), 0, 0, 0, TOPIC_PAGE_LIMIT).into()
        };
        self.queue.push(
            format!("topics_list:{chat_id}:{generation}"),
            Priority::High,
            request,
        );
    }

    /// 滚到底时再拉一页（论坛话题按 TDLib 的 next_offset；私信话题反复 load 到 404）。
    pub(crate) fn load_more_topics(&mut self, chat_id: i64) {
        if self.mock {
            return;
        }
        let Some((is_direct_messages, next)) = self.topics.lists.get(&chat_id).and_then(|list| {
            (!list.loading && !list.exhausted && list.loaded)
                .then_some((list.is_direct_messages, list.next))
        }) else {
            return;
        };
        let generation = self.topics.next_generation();
        if let Some(list) = self.topics.lists.get_mut(&chat_id) {
            list.loading = true;
            list.generation = generation;
        }
        let request: crate::tdlib::api::request::TdRequest = if is_direct_messages {
            td::load_direct_messages_chat_topics(chat_id, TOPIC_PAGE_LIMIT).into()
        } else {
            td::get_forum_topics(
                chat_id,
                String::new(),
                next.0,
                next.1,
                next.2,
                TOPIC_PAGE_LIMIT,
            )
            .into()
        };
        self.queue.push(
            format!("topics_list:{chat_id}:{generation}"),
            Priority::High,
            request,
        );
    }

    /// 打开左栏话题面板（对话列表 layout=list 的论坛群 / 受管理私信群）。
    pub(crate) fn open_topic_panel(&mut self, chat_id: i64) {
        let info = self.topic_mode(chat_id);
        // 打开左栏话题面板时退出话题详情：右侧内容区不应停在其他会话的话题上。
        self.topics.current = None;
        self.topics.panel = Some(chat_id);
        self.topics.panel_last = Some(chat_id);
        self.ensure_topic_list(chat_id, info.is_direct_messages);
    }

    /// 从对话列表打开话题面板：这是根页替换，不保留上一会话的详情返回历史。
    fn open_topic_panel_from_root(&mut self, chat_id: i64) {
        self.close_profile();
        self.close_group_edit();
        self.clear_detail_history();
        self.profile_origin = None;
        self.route = if self.route == Route::Archived {
            Route::Archived
        } else {
            Route::Chats
        };
        self.open_topic_panel(chat_id);
    }

    /// 关闭左栏话题面板。
    pub(crate) fn close_topic_panel(&mut self) {
        self.topics.panel = None;
    }

    /// 对话列表点击一行：话题在列表里展开的会话先打开话题面板，其余直接进会话。
    pub(crate) fn open_chat_from_list(&mut self, chat_id: i64) {
        if self.chat_needs_contact_confirm(chat_id).is_some() {
            self.open_chat_from_list_now(chat_id);
            return;
        }
        if self.chat_opens_topic_panel(chat_id) {
            // 话题面板本身已有右侧滑入动画；从无到有时直接交给它，避免双重位移。
            if self.topics.panel.is_none()
                && self.profile_page.is_none()
                && !self.group_edit_active()
            {
                self.open_chat_from_list_now(chat_id);
                return;
            }
            if self.topics.panel == Some(chat_id)
                && self.profile_page.is_none()
                && !self.group_edit_active()
            {
                return;
            }
            if self.topics.panel.is_some() {
                // 面板 A → 面板 B 属于顶层列表替换，左栏直接切换，不移动 UI。
                self.open_chat_from_list_now(chat_id);
                return;
            }
        }
        // 从列表进入会话详情才滑动；宽屏只移动右栏，左栏保持固定。
        self.request_page_transition(
            crate::ui::layout::page_transition::Direction::Forward,
            move |app| app.open_chat_from_list_now(chat_id),
        );
    }

    fn chat_opens_topic_panel(&self, chat_id: i64) -> bool {
        let Some(item) = self.chats.get(chat_id) else {
            return false;
        };
        if item.view_as_topics == Some(true) {
            return true;
        }
        item.supergroup_id.is_some_and(|supergroup_id| {
            self.membership
                .supergroup(supergroup_id)
                .is_some_and(|info| info.is_administered_direct_messages_group)
        })
    }

    fn open_chat_from_list_now(&mut self, chat_id: i64) {
        let Some((view_as_topics, supergroup_id)) = self
            .chats
            .get(chat_id)
            .map(|item| (item.view_as_topics, item.supergroup_id))
        else {
            self.topics.panel = None;
            self.open_chat_from_root(chat_id);
            return;
        };
        // 列表话题模式：TDLib 直接给了 view_as_topics，不用等 supergroup。
        if view_as_topics == Some(true) {
            self.open_topic_panel_from_root(chat_id);
            return;
        }
        // 受管理的频道私信群：supergroup 缓存命中时也走话题面板（直通消息群组展示）。
        if let Some(supergroup_id) = supergroup_id {
            if self
                .membership
                .supergroup(supergroup_id)
                .is_some_and(|info| info.is_administered_direct_messages_group)
            {
                self.open_topic_panel_from_root(chat_id);
                return;
            }
        }
        self.close_profile();
        self.topics.panel = None;
        self.open_chat_from_root(chat_id);
    }

    /// 打开一个话题（话题详情页）：切到该话题的历史，并拉话题信息。
    pub(crate) fn open_topic(&mut self, topic: TopicRef) {
        self.open_chat_with_topic(topic.chat_id, Some(topic));
        self.request_topic_info(topic);
        self.ensure_topic_list(topic.chat_id, topic.id.is_direct_messages());
    }

    /// 从对话列表的话题面板打开话题：清掉上一个会话的详情历史，只留下话题这一页。
    pub(crate) fn open_topic_from_root(&mut self, topic: TopicRef) {
        self.clear_detail_history();
        self.profile_origin = None;
        self.close_profile();
        self.close_group_edit();
        self.route = if self.route == Route::Archived {
            Route::Archived
        } else {
            Route::Chats
        };
        self.topics.panel = Some(topic.chat_id);
        self.topics.panel_last = Some(topic.chat_id);
        self.open_chat_with_topic_now(topic.chat_id, Some(topic));
        self.request_topic_info(topic);
        self.ensure_topic_list(topic.chat_id, topic.id.is_direct_messages());
    }

    pub(crate) fn request_open_topic_from_root(&mut self, topic: TopicRef) {
        self.request_page_transition(
            crate::ui::layout::page_transition::Direction::Forward,
            move |app| app.open_topic_from_root(topic),
        );
    }

    /// 对话列表的话题面板点「全部消息」：保留面板，右侧回到该会话的全部消息。
    pub(crate) fn open_all_messages_from_root(&mut self, chat_id: i64) {
        self.clear_detail_history();
        self.profile_origin = None;
        self.close_profile();
        self.close_group_edit();
        self.route = if self.route == Route::Archived {
            Route::Archived
        } else {
            Route::Chats
        };
        self.topics.panel = Some(chat_id);
        self.topics.panel_last = Some(chat_id);
        self.open_chat_with_topic_now(chat_id, None);
    }

    pub(crate) fn request_open_topic(&mut self, topic: TopicRef) {
        self.request_page_transition(
            crate::ui::layout::page_transition::Direction::Forward,
            move |app| app.open_topic(topic),
        );
    }

    /// 退出话题详情，回到会话的「全部消息」视图。
    pub(crate) fn close_topic(&mut self) {
        if let Some(chat_id) = self.selected_chat {
            // 只退出话题详情、保留左侧话题列表（回到「全部消息」视图）。
            if self.back_detail() {
                return;
            }
            self.open_chat_with_topic_now(chat_id, None);
        }
    }

    pub(crate) fn request_close_topic(&mut self) {
        self.request_page_transition(crate::ui::layout::page_transition::Direction::Back, |app| {
            app.close_topic()
        });
    }

    /// 拉单个话题（getForumTopic / getDirectMessagesChatTopic）。
    pub(crate) fn request_topic_info(&mut self, topic: TopicRef) {
        if self.mock {
            return;
        }
        let key = match topic.id {
            TopicId::Forum(id) => format!("topic_info:{}:f{id}", topic.chat_id),
            TopicId::DirectMessages(id) => format!("topic_info:{}:d{id}", topic.chat_id),
        };
        let request: crate::tdlib::api::request::TdRequest = match topic.id {
            TopicId::Forum(id) => td::get_forum_topic(topic.chat_id, id).into(),
            TopicId::DirectMessages(id) => {
                td::get_direct_messages_chat_topic(topic.chat_id, id).into()
            }
        };
        self.queue.push(key, Priority::High, request);
    }

    // ── 请求响应 ────────────────────────────────────────────────

    /// forumTopics 回包（getForumTopics）。
    pub(crate) fn on_forum_topics(&mut self, chat_id: i64, generation: u64, value: &Value) {
        let muted = self
            .chats
            .get(chat_id)
            .map(|chat| chat.muted)
            .unwrap_or(false);
        let raw: Vec<Value> = value
            .get("topics")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut incoming: Vec<TopicItem> = raw
            .iter()
            .filter_map(|topic| forum_topic_from_json(topic, &self.users, &self.chats, muted))
            .collect();
        let total = value
            .get("total_count")
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32;
        let next = (
            int64_field(value, "next_offset_date") as i32,
            int64_field(value, "next_offset_message_id"),
            int64_field(value, "next_offset_forum_topic_id") as i32,
        );
        let Some(list) = self.topics.lists.get_mut(&chat_id) else {
            return;
        };
        if list.generation != generation {
            return;
        }
        list.items.append(&mut incoming);
        list.total = total;
        list.next = next;
        list.loaded = true;
        list.loading = false;
        if next.0 == 0 && next.1 == 0 && next.2 == 0 {
            list.exhausted = true;
        }
        topics::sort_topics(&mut list.items);
        list.items.dedup_by_key(|item| item.id);
    }

    /// loadDirectMessagesChatTopics 的 ok 回包（话题本身由 update 推送）。
    pub(crate) fn on_direct_messages_topics_loaded(&mut self, chat_id: i64, generation: u64) {
        let Some(list) = self.topics.lists.get_mut(&chat_id) else {
            return;
        };
        if list.generation != generation {
            return;
        }
        list.loaded = true;
        list.loading = false;
    }

    /// 话题列表拉取失败：404 / 403 视为到底（私信群非管理员会被 403 拒绝）。
    pub(crate) fn on_topic_list_error(&mut self, chat_id: i64, generation: u64, code: i64) {
        let Some(list) = self.topics.lists.get_mut(&chat_id) else {
            return;
        };
        if list.generation != generation {
            return;
        }
        list.loaded = true;
        list.loading = false;
        if code == 404 || code == 403 {
            list.exhausted = true;
        }
    }

    /// forumTopic / directMessagesChatTopic 回包：并进列表 + 刷新当前话题。
    pub(crate) fn on_topic_info(&mut self, chat_id: i64, value: &Value) {
        self.draft_ingest_topic_value(Some(chat_id), value);
        let kind = value
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let muted = self
            .chats
            .get(chat_id)
            .map(|chat| chat.muted)
            .unwrap_or(false);
        let item = match kind {
            "forumTopic" => forum_topic_from_json(value, &self.users, &self.chats, muted),
            "directMessagesChatTopic" => direct_messages_topic_from_json(
                value,
                &self.users,
                &self.chats,
                self.self_user_id,
                muted,
            ),
            _ => None,
        };
        let Some(item) = item else {
            return;
        };
        let Some(list) = self.topics.lists.get_mut(&chat_id) else {
            return;
        };
        match list
            .items
            .iter_mut()
            .find(|existing| existing.id == item.id)
        {
            Some(existing) => *existing = item,
            None => list.items.push(item),
        }
        topics::sort_topics(&mut list.items);
    }

    // ── 入站更新 ────────────────────────────────────────────────

    pub(crate) fn on_update_forum_topic(&mut self, update: &Value) {
        self.draft_on_forum_topic_update(update);
        let (Some(chat_id), Some(topic_id)) = (
            crate::store::models::int_field(update, "chat_id"),
            crate::store::models::int_field(update, "forum_topic_id"),
        ) else {
            return;
        };
        let topic_id = topic_id as i32;
        if let Some(list) = self.topics.lists.get_mut(&chat_id) {
            if let Some(item) = list
                .items
                .iter_mut()
                .find(|item| item.id == TopicId::Forum(topic_id))
            {
                if let Some(pinned) = update.get("is_pinned").and_then(Value::as_bool) {
                    item.pinned = pinned;
                }
            }
            topics::sort_topics(&mut list.items);
        }
        // TDLib 的 updateForumTopic 不带 unread_count：按 做法重新查一次（只读本地库）。
        let topic = TopicRef {
            chat_id,
            id: TopicId::Forum(topic_id),
        };
        if self.topics.current == Some(topic) {
            self.request_topic_info(topic);
        }
    }

    pub(crate) fn on_update_forum_topic_info(&mut self, update: &Value) {
        let info = update.get("info").unwrap_or(update);
        let chat_id = crate::store::models::int_field(info, "chat_id").unwrap_or(0);
        let Some(topic_id) = topics::forum_topic_id(info) else {
            return;
        };
        let name = info
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let closed = info
            .get("is_closed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let icon_color = topics::forum_topic_color(&serde_json::json!({ "info": info }));
        let custom_emoji_id =
            topics::forum_topic_custom_emoji(&serde_json::json!({ "info": info }));
        if let Some(list) = self.topics.lists.get_mut(&chat_id) {
            if let Some(item) = list
                .items
                .iter_mut()
                .find(|item| item.id == TopicId::Forum(topic_id))
            {
                item.title = name;
                item.closed = closed;
                item.icon_color = icon_color;
                item.custom_emoji_id = custom_emoji_id;
            }
        }
    }

    pub(crate) fn on_update_direct_messages_topic(&mut self, update: &Value) {
        let Some(topic) = update.get("topic") else {
            return;
        };
        self.draft_ingest_topic_value(None, topic);
        let Some(chat_id) = crate::store::models::int_field(topic, "chat_id") else {
            return;
        };
        let muted = self
            .chats
            .get(chat_id)
            .map(|chat| chat.muted)
            .unwrap_or(false);
        let Some(item) = direct_messages_topic_from_json(
            topic,
            &self.users,
            &self.chats,
            self.self_user_id,
            muted,
        ) else {
            return;
        };
        let Some(list) = self.topics.lists.get_mut(&chat_id) else {
            return;
        };
        match list
            .items
            .iter_mut()
            .find(|existing| existing.id == item.id)
        {
            Some(existing) => *existing = item,
            None => list.items.push(item),
        }
        topics::sort_topics(&mut list.items);
    }

    /// supergroup 更新后清空形态缓存（is_forum / has_forum_tabs / has_forum_sidebar 可能变了）。
    pub(crate) fn invalidate_topic_modes(&mut self) {
        self.topics.modes.clear();
    }

    /// 示例数据构建：演示三种话题布局（仅 --features demo）。
    ///
    /// 只灌话题数据，不替用户打开左栏话题面板：demo 启动后应该停在会话列表，
    /// 话题由用户自己点进会话进入（面板 / 话题栏 / 侧边栏三种布局都还在）。
    /// 不在启动时 open_topic_panel：否则 demo 一进去就是话题列表，
    /// 会话本身和它的「删除话题」等会话级功能都被挡在第一屏外面。
    #[cfg(feature = "demo")]
    pub(crate) fn seed_demo_topics(&mut self) {
        use crate::store::topics::TopicMode;
        // 先灌 supergroup 字段：demo 也走真实的 resolve_mode（view_as_topics + has_forum_tabs /
        // has_forum_sidebar / is_direct_messages_group），而不是假装模式。
        // 其他测试会话的成员身份 / 关联群 / 直通消息状态也由 mock 统一灌入。
        mock::seed_demo_memberships(&mut self.membership);
        for (chat_id, mode, is_dm) in mock::DEMO_TOPIC_CHATS {
            let supergroup_id = 9_000 + (*chat_id - 1200);
            let value = serde_json::json!({
                "@type": "supergroup",
                "id": supergroup_id,
                "member_count": 9,
                "is_channel": false,
                "is_forum": !*is_dm,
                "has_forum_tabs": !*is_dm && *mode == TopicMode::Tag,
                "has_forum_sidebar": !*is_dm && *mode == TopicMode::Sidebar,
                "is_direct_messages_group": *is_dm,
                "is_administered_direct_messages_group": *is_dm,
                "status": { "@type": "chatMemberStatusMember" },
            });
            self.membership.apply_supergroup(&value);
        }
        self.invalidate_topic_modes();
        for (chat_id, mode, is_dm) in mock::DEMO_TOPIC_CHATS {
            self.topics.modes.insert(
                *chat_id,
                TopicModeInfo {
                    mode: *mode,
                    is_direct_messages: *is_dm,
                    is_bot_chat: false,
                    bot_allows_create_topics: false,
                },
            );
            let mut list = TopicList::default();
            list.loaded = true;
            list.is_direct_messages = *is_dm;
            list.items = mock::demo_topic_items(*chat_id, *is_dm);
            self.topics.lists.insert(*chat_id, list);
        }
    }
}
