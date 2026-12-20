//! 频道帖子评论线程。
//!
//! 入口是频道帖子底部的评论条：`getMessageThread` 拿到讨论组 / 线程 id，
//! 消息体来自讨论组的 `getMessageThreadHistory`；发送时 chat_id 用讨论组 +
//! `messageTopicThread`。
//!
//! 线程是当前聊天页内的二级视图：根帖复用频道里的消息副本，消息列表与
//! 页头 / 输入条布局和普通会话页同构（见 `ui::pages::thread`），返回时只清
//! 线程状态，不重载频道消息。

use super::*;

use crate::store::message::{
    interaction_reply_info, message_from_json_with_chat_title, reply_info_from_json,
};
use crate::store::models::{int_field, unix_now, MessageView, ReplyInfoView};
use crate::store::profile as profile_store;
use crate::tdlib::api::td_api as td;
use crate::ui::pages::message::search::SearchUiState;

use eframe::egui::Ui;

/// 评论线程每页条数（TDLib `getMessageThreadHistory` 的 limit 上限就是 100）。
const THREAD_PAGE_LIMIT: i32 = 100;

/// 线程分页方向：首屏从线程开头往下读，滚到已加载末尾再拉更新的一页；发送后跳回末尾。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThreadPageMode {
    /// 线程开头（`from_message_id = 1` + 负 offset 取该点之后的一页）。
    Start,
    /// 已加载窗口之后的一页（`from_message_id` = 最后一条已加载评论）。
    Next,
    /// 线程最新一页（`from_message_id = 0`）：发送后跳回末尾用。
    End,
}

impl ThreadPageMode {
    /// 写进 `@extra` 的模式名（见 `parse_thread_page_extra`）。
    fn key(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Next => "next",
            Self::End => "end",
        }
    }
}

/// 单条频道帖子的评论线程状态。
pub(crate) struct CommentThread {
    /// 频道（入口消息所在会话）。
    pub channel_id: i64,
    /// 频道帖子 id。
    pub root_id: i64,
    pub channel_title: String,
    /// 讨论组会话 id（`messageThreadInfo.chat_id`）。
    pub discussion_chat_id: i64,
    /// 线程 id（`messageThreadInfo.message_thread_id`，讨论组里的根消息 id）。
    pub thread_id: i64,
    pub reply_info: ReplyInfoView,
    /// 根帖在频道会话里的副本（评论条不会再画一遍）。
    pub root: MessageView,
    /// 评论区消息（不含根帖副本），按 id 升序。
    pub comments: Vec<MessageView>,
    pub loading: bool,
    pub loaded: bool,
    pub error: Option<String>,
    pub draft: String,
    pub scroll_to_bottom: bool,
    pub meta_dirty: bool,
    /// 线程内搜索条 / 结果（只搜已加载评论，本地过滤）。
    pub search: SearchUiState,
    /// 下一帧要滚动到的消息 id（搜索结果 / 引用块跳转）。
    pub scroll_to_message: Option<i64>,
    /// 上一帧是否贴在评论区末尾：新评论到达时只有「本来就在底部」才跟随滚动。
    pub at_bottom: bool,
    /// 还有更新的评论没拉回来（滚到已加载末尾时继续拉）。
    has_more: bool,
    /// 下一页评论正在路上（列表底部显示加载行）。
    loading_more: bool,
    /// 本帧滚到了已加载末尾：绘制后由 App 清零并发下一页请求。
    load_more: bool,
    /// 连续没有带回新评论的页数：连着两页才认定线程到头。
    stalls: u32,
    /// 下一页失败后的冷却时刻：滚到底不会每帧重发。
    load_retry_at: Option<std::time::Instant>,
    /// 首屏「从头」取页失败过一次（退化成最新一页，别反复失败）。
    start_fallback: bool,
    /// 发送后要跳回线程末尾：等最新一页回来再替换窗口。
    jump_to_end: bool,
    /// 跳末尾期间暂存的刚发出的评论（窗口替换后再并入）。
    pending_sent: Option<MessageView>,
    /// 已经为哪些引用目标发过 `getRepliedMessage`（避免每帧重发）。
    pub reply_requests: std::collections::HashSet<i64>,
}

impl CommentThread {
    fn title(&self) -> String {
        // 频道帖线程标题 =
        // `Locale.Declension(Strings.R.Comments, ReplyCount)`。
        // 0 条 / 未知（TDLib 的 `-1 replies`，见 `ReplyInfoView::count_unknown`）
        // 退化到单数 `Comment`（「评论」），不显示「0 条评论」。
        // 硬编码中文兜底，换语言后标题仍是中文），且把未知计数当成 0。
        let count = self.reply_info.reply_count;
        if count > 0 {
            crate::i18n::tr("Comments", "{0} Comments").replace("{0}", &count.to_string())
        } else {
            crate::i18n::tr("Comment", "评论")
        }
    }
}

/// `thread_info:{channel_id}:{root_id}` / `thread_page:{mode}:...` / `thread_send:...`。
fn parse_thread_extra(extra: &str, prefix: &str) -> Option<(i64, i64)> {
    let rest = extra.strip_prefix(prefix)?;
    let mut parts = rest.split(':');
    let channel_id = parts.next()?.parse::<i64>().ok()?;
    let root_id = parts.next()?.parse::<i64>().ok()?;
    Some((channel_id, root_id))
}

/// 解析 `thread_page:{start|next|end}:{channel_id}:{root_id}`。
fn parse_thread_page_extra(extra: &str) -> Option<(ThreadPageMode, i64, i64)> {
    let rest = extra.strip_prefix("thread_page:")?;
    let mut parts = rest.split(':');
    let mode = match parts.next()? {
        "start" => ThreadPageMode::Start,
        "next" => ThreadPageMode::Next,
        "end" => ThreadPageMode::End,
        _ => return None,
    };
    let channel_id = parts.next()?.parse::<i64>().ok()?;
    let root_id = parts.next()?.parse::<i64>().ok()?;
    Some((mode, channel_id, root_id))
}

impl App {
    pub(super) fn thread_active(&self) -> bool {
        self.thread.is_some()
    }

    /// 点击评论条：进入该频道帖子的评论线程。
    pub(super) fn open_comment_thread(&mut self, message_id: i64) {
        let Some(channel_id) = self.selected_chat else {
            return;
        };
        let Some(root) = self
            .messages
            .iter()
            .find(|msg| msg.id == message_id)
            .cloned()
        else {
            return;
        };
        let Some(reply_info) = root.reply_info.clone() else {
            return;
        };
        let channel_title = self
            .chat_by_id(channel_id)
            .map(|chat| chat.title.clone())
            .unwrap_or_default();
        self.thread = Some(CommentThread {
            channel_id,
            root_id: message_id,
            channel_title,
            discussion_chat_id: 0,
            thread_id: 0,
            reply_info,
            root,
            comments: Vec::new(),
            loading: true,
            loaded: false,
            error: None,
            draft: String::new(),
            // 线程从第一条消息开始往下读：首屏停在顶部（`scrollToThreadStart`、
            // 线程首屏同样从头取一页），不再贴底打开。
            scroll_to_bottom: false,
            meta_dirty: true,
            search: SearchUiState::default(),
            scroll_to_message: None,
            at_bottom: false,
            // 首屏那一页还没回来：先当作「没有更多」，等分页回包按计数判定。
            has_more: false,
            loading_more: false,
            load_more: false,
            stalls: 0,
            load_retry_at: None,
            start_fallback: false,
            jump_to_end: false,
            pending_sent: None,
            reply_requests: std::collections::HashSet::new(),
        });
        if self.mock {
            self.fill_mock_thread();
            return;
        }
        self.queue.push(
            format!("thread_info:{channel_id}:{message_id}"),
            Priority::High,
            td::get_message_thread(channel_id, message_id),
        );
    }

    pub(super) fn close_comment_thread(&mut self) {
        self.thread = None;
    }

    /// 评论线程相关的回包 / 错误统一入口；返回 true 表示已消费。
    pub(super) fn handle_thread_update(&mut self, kind: &str, extra: &str, update: &Value) -> bool {
        if !extra.starts_with("thread_") {
            return false;
        }
        if kind == "error" {
            // 引用预览补拉失败：引用块保持加载态即可（和普通消息区一样静默），不弹 toast。
            if extra.starts_with("thread_reply_preview:") {
                return true;
            }
            // 线程分页失败：首屏「从头」失败退化成最新一页，其余页只提示并留冷却。
            if extra.starts_with("thread_page:") {
                self.on_thread_page_error(extra, update);
                return true;
            }
            let message = update
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("加载评论失败")
                .to_owned();
            if let Some(thread) = self.thread.as_mut() {
                thread.loading = false;
                thread.loaded = true;
                thread.error = Some(message.clone());
            }
            crate::ui::components::toast::error(message);
            return true;
        }
        if extra.starts_with("thread_info:") {
            self.on_thread_info(extra, update);
            return true;
        }
        if extra.starts_with("thread_page:") {
            self.on_thread_page(extra, update);
            return true;
        }
        if extra.starts_with("thread_send:") {
            self.on_thread_sent(update);
            return true;
        }
        if extra.starts_with("thread_reply_preview:") {
            self.on_thread_reply_preview(update);
            return true;
        }
        false
    }

    /// `updateMessageInteractionInfo`：刷新评论条 / 线程头部的评论数、
    /// 回应（别人在别的客户端点回应）与浏览数。
    ///
    /// 线程页先按「频道根帖 / 讨论组里的线程根副本」刷新头部计数，再对当前消息
    /// 评论数，回应与浏览数没落进消息视图，别人点回应后本端要重开会话才看得到。
    pub(super) fn handle_message_interaction_info(&mut self, update: &Value) {
        let (Some(chat_id), Some(message_id)) = (
            int_field(update, "chat_id"),
            int_field(update, "message_id"),
        ) else {
            return;
        };
        // 注意层级：`updateMessageInteractionInfo.interaction_info` 是
        // `messageInteractionInfo`，评论数在它的 `reply_info` 子对象里
        // （见 `store::message::interaction_reply_info`）。不能把整个
        // `interaction_info` 当成 `reply_info` 解析，否则 `reply_count` 会读成 0：
        // 带评论的频道帖先按 `getChatHistory` 显示「N 条评论」，随后一条只改浏览数
        // 的交互更新就把评论条打回「留言」（实际 1 秒内闪变）。
        let reply_info = interaction_reply_info(update);
        if let Some(thread) = self.thread.as_mut() {
            if thread.channel_id == chat_id && thread.root_id == message_id {
                if let Some(reply_info) = reply_info.clone() {
                    thread.reply_info = thread.reply_info.merged_with(&reply_info);
                }
                crate::store::message::apply_interaction_info(
                    &mut thread.root,
                    update,
                    &self.users,
                );
            }
            // 讨论组里的线程根副本：评论线程里的根帖也会被回应 / 加评论。
            if thread.discussion_chat_id != 0 && thread.discussion_chat_id == chat_id {
                if let Some(root_copy) = thread.comments.iter_mut().find(|msg| msg.id == message_id)
                {
                    crate::store::message::apply_interaction_info(root_copy, update, &self.users);
                }
            }
        }
        if self.selected_chat == Some(chat_id) {
            if let Some(message) = self.messages.iter_mut().find(|msg| msg.id == message_id) {
                message.reply_info = match (message.reply_info.take(), reply_info) {
                    (Some(current), Some(newer)) => Some(current.merged_with(&newer)),
                    (Some(current), None) => Some(current),
                    (None, newer) => newer,
                };
                crate::store::message::apply_interaction_info(message, update, &self.users);
            }
            // 置顶栏是同一批消息的另一份快照（PinnedMessageBar 也吃同一条 update）。
            if let Some(pinned) = self
                .pinned
                .messages
                .iter_mut()
                .find(|msg| msg.id == message_id)
            {
                crate::store::message::apply_interaction_info(pinned, update, &self.users);
            }
            // 置顶栏的折叠预览与「最新一条」是独立快照，不跟着 messages 走。
            if let Some(latest) = self
                .pinned
                .latest
                .as_mut()
                .filter(|msg| msg.id == message_id)
            {
                crate::store::message::apply_interaction_info(latest, update, &self.users);
            }
        }
        // 新的回应者（往往第一次见面）要补头像行：先排队 getUser / getChat，
        // 实体回来之后由 `refresh_reaction_senders` 填名字。
        let Some(update_info) = update
            .get("interaction_info")
            .filter(|info| info.is_object())
        else {
            return;
        };
        let reactions = crate::store::message::reactions_from_tdlib_json(
            update_info.pointer("/reactions/reactions"),
            &self.users,
        );
        for reaction in &reactions {
            for id in reaction.recent_senders.iter().copied() {
                if id > 0 {
                    if !self.users.contains_key(&id) {
                        self.request_user(id, "message_user");
                    }
                } else if id < 0 {
                    self.request_sender_chat(id);
                }
            }
            if let Some(emoji_id) = reaction.custom_emoji_id {
                self.ensure_custom_emojis([emoji_id]);
            }
        }
        // chats 表已有该频道 / 群组时立即补名字与头像；没有则等 getChat 回来。
        self.refresh_reaction_senders();
    }

    fn on_thread_info(&mut self, extra: &str, update: &Value) {
        let Some((channel_id, root_id)) = parse_thread_extra(extra, "thread_info:") else {
            return;
        };
        let Some(thread) = self.thread.as_mut() else {
            return;
        };
        if thread.channel_id != channel_id || thread.root_id != root_id {
            return;
        }
        let discussion_chat_id = int_field(update, "chat_id").unwrap_or(0);
        let thread_id = int_field(update, "message_thread_id").unwrap_or(0);
        if discussion_chat_id == 0 || thread_id == 0 {
            thread.loading = false;
            thread.error = Some("帖子没有可用的评论区".to_owned());
            return;
        }
        thread.discussion_chat_id = discussion_chat_id;
        thread.thread_id = thread_id;
        if let Some(reply_info) = update.get("reply_info").and_then(reply_info_from_json) {
            thread.reply_info = reply_info;
        }
        // 首屏从线程开头取一页：停在顶部时看到的就是频道帖 + 最早的一批评论。
        self.request_thread_page(ThreadPageMode::Start, channel_id, root_id);
    }

    /// 发一页评论线程历史。
    ///
    /// 线程按 id 升序展示、从第一条评论往下读：首屏（`Start`）从线程开头取一页，
    /// 滚到已加载末尾再取 `Next`（`from_message_id` = 最后一条已加载评论，负 offset
    /// 让 TDLib 把窗口挪到它之后），发送后取 `End`（最新一页）把窗口整个换过去。
    fn request_thread_page(&mut self, mode: ThreadPageMode, channel_id: i64, root_id: i64) {
        let Some(thread) = self.thread.as_mut() else {
            return;
        };
        if thread.discussion_chat_id == 0 || thread.thread_id == 0 {
            return;
        }
        let (chat_id, thread_id) = (thread.discussion_chat_id, thread.thread_id);
        // TDLib 的历史从新往旧返回；负 offset 表示「这条消息之后的一页」
        // （向更新方向补页的 offset 同义， 线程首屏也用 from=1）。
        let (from, offset) = match mode {
            ThreadPageMode::Start => (1, -(THREAD_PAGE_LIMIT - 1)),
            ThreadPageMode::Next => (
                thread
                    .comments
                    .last()
                    .map(|comment| comment.id)
                    .unwrap_or(1),
                -(THREAD_PAGE_LIMIT - 1),
            ),
            ThreadPageMode::End => (0, 0),
        };
        let priority = match mode {
            ThreadPageMode::Start | ThreadPageMode::End => Priority::High,
            ThreadPageMode::Next => Priority::Normal,
        };
        if mode == ThreadPageMode::Next {
            thread.loading_more = true;
        }
        self.queue.push(
            format!("thread_page:{}:{channel_id}:{root_id}", mode.key()),
            priority,
            td::get_message_thread_history(chat_id, thread_id, from, offset, THREAD_PAGE_LIMIT),
        );
    }

    /// 线程分页回包：`Start` / `Next` 合并进窗口（按 id 去重升序），`End` 整窗替换。
    fn on_thread_page(&mut self, extra: &str, update: &Value) {
        let Some((mode, channel_id, root_id)) = parse_thread_page_extra(extra) else {
            return;
        };
        let Some(thread) = self.thread.as_mut() else {
            return;
        };
        if thread.channel_id != channel_id || thread.root_id != root_id || thread.thread_id == 0 {
            return;
        }
        let title = thread.channel_title.clone();
        let mut views: Vec<MessageView> = update
            .get("messages")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .map(|msg| message_from_json_with_chat_title(msg, &self.users, Some(&title)))
                    .collect()
            })
            .unwrap_or_default();
        views.sort_by_key(|msg| msg.id);
        // 讨论组里的根帖副本单独显示频道原帖，评论区里不重复。
        views.retain(|msg| msg.id != thread.thread_id);
        // 讨论组里每条评论的 reply_to 都指向线程根消息：这个「回复根帖」不是用户
        // 主动回复，评论区里不画引用块，这里直接清掉。
        for view in &mut views {
            if view.reply_to_id == thread.thread_id || view.reply_to_id == thread.root_id {
                view.reply_to = None;
                view.reply_to_id = 0;
            }
        }
        let page_len = views.len();
        // 首屏「从头」这一页一条也没带回来：这个 TDLib 不认 id 1 这种锚点，
        if mode == ThreadPageMode::Start
            && views.is_empty()
            && thread.reply_info.reply_count > 0
            && !thread.start_fallback
        {
            thread.start_fallback = true;
            thread.error = None;
            self.request_thread_page(ThreadPageMode::End, channel_id, root_id);
            return;
        }
        thread.loading = false;
        thread.loaded = true;
        thread.error = None;
        thread.loading_more = false;
        thread.load_retry_at = None;
        if mode == ThreadPageMode::End {
            // 最新一页：窗口整个换过去（它和旧窗口不相邻，合并就成了中间空洞）。
            let jump_to_end = thread.jump_to_end;
            thread.comments = views;
            thread.stalls = 0;
            thread.has_more = false;
            thread.jump_to_end = false;
            if let Some(sent) = thread.pending_sent.take() {
                // 发送回包可能早于这一页到达：页里没有就补进来。
                if sent.id != 0 && !thread.comments.iter().any(|comment| comment.id == sent.id) {
                    thread.comments.push(sent);
                    thread.comments.sort_by_key(|comment| comment.id);
                }
            }
            thread.reply_info.last_message_id = thread
                .comments
                .last()
                .map(|comment| comment.id)
                .unwrap_or(0);
            // 发送后跳末尾才贴底；首屏「从头」失败退化到最新一页时仍停在顶部。
            thread.scroll_to_bottom = jump_to_end;
            thread.scroll_to_message = None;
        } else {
            let before = thread.comments.len();
            for view in views {
                if !thread.comments.iter().any(|comment| comment.id == view.id) {
                    thread.comments.push(view);
                }
            }
            thread.comments.sort_by_key(|comment| comment.id);
            if thread.comments.len() == before {
                thread.stalls = thread.stalls.saturating_add(1);
            } else {
                thread.stalls = 0;
            }
            let total = thread.reply_info.reply_count;
            thread.has_more = if thread.stalls >= 2 {
                // 连着两页都没有新评论：计数可能比真实评论多，别原地打转。
                false
            } else if total > 0 {
                thread.comments.len() < total as usize
            } else {
                // 计数未知（TDLib 的 `-1 replies`）：满页才认为后面还有。
                page_len >= THREAD_PAGE_LIMIT as usize
            };
            if mode == ThreadPageMode::Start {
                thread.scroll_to_message = None;
            }
        }
        if !thread.has_more {
            // 到头了才能确认「最新一条评论」：窗口停在中间时它不能当已读边界。
            thread.reply_info.last_message_id = thread
                .comments
                .last()
                .map(|comment| comment.id)
                .unwrap_or(0);
            if thread.reply_info.reply_count <= 0 {
                thread.reply_info.reply_count = thread.comments.len() as i32;
            }
        }
        thread.meta_dirty = true;
        // 评论换了：本地搜索结果和高亮目标都失效。
        thread.search.invalidate_results();
    }

    /// 线程分页失败：首屏「从头」失败退化成最新一页，其余页只提示并留冷却。
    fn on_thread_page_error(&mut self, extra: &str, update: &Value) {
        let Some((mode, channel_id, root_id)) = parse_thread_page_extra(extra) else {
            return;
        };
        let message = update
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("加载评论失败")
            .to_string();
        let Some(thread) = self.thread.as_mut() else {
            return;
        };
        if thread.channel_id != channel_id || thread.root_id != root_id {
            return;
        }
        thread.loading_more = false;
        if mode == ThreadPageMode::Start && !thread.start_fallback && thread.thread_id != 0 {
            thread.start_fallback = true;
            self.request_thread_page(ThreadPageMode::End, channel_id, root_id);
            return;
        }
        thread.loading = false;
        thread.loaded = true;
        thread.load_retry_at = Some(std::time::Instant::now());
        if mode == ThreadPageMode::End {
            // 发送后跳末尾失败：把刚发出的评论补进旧窗口（宁可中间有空档，也不能看不见自己发的）。
            thread.jump_to_end = false;
            if let Some(sent) = thread.pending_sent.take() {
                if sent.id != 0 && !thread.comments.iter().any(|comment| comment.id == sent.id) {
                    thread.comments.push(sent);
                    thread.comments.sort_by_key(|comment| comment.id);
                }
            }
            thread.scroll_to_bottom = true;
        }
        if thread.comments.is_empty() {
            thread.error = Some(message.clone());
        }
        crate::ui::components::toast::error(message);
    }

    fn on_thread_sent(&mut self, update: &Value) {
        let Some(thread) = self.thread.as_mut() else {
            return;
        };
        if int_field(update, "chat_id") != Some(thread.discussion_chat_id) {
            return;
        }
        let title = thread.channel_title.clone();
        let mut view = message_from_json_with_chat_title(update, &self.users, Some(&title));
        view.outgoing = true;
        // 同历史：引用线程根消息的引用块不展示。
        if view.reply_to_id == thread.thread_id || view.reply_to_id == thread.root_id {
            view.reply_to = None;
            view.reply_to_id = 0;
        }
        // `updateNewMessage` 可能先于这条回包到达（同一条评论已被
        // `thread_on_new_message` 追加）：按 id 去重，不能出现两条一样的评论。
        if view.id != 0 && !thread.comments.iter().any(|comment| comment.id == view.id) {
            thread.reply_info.reply_count = thread.reply_info.reply_count.saturating_add(1);
            thread.reply_info.last_message_id = view.id;
            if thread.jump_to_end {
                // 窗口还停在评论开头：等最新一页回来再并入，避免列表中间出现空洞。
                thread.pending_sent = Some(view);
                return;
            }
            thread.comments.push(view);
        }
        thread.scroll_to_bottom = true;
        thread.meta_dirty = true;
        thread.search.invalidate_results();
        thread.scroll_to_message = None;
    }

    /// `updateDeleteMessages` 的线程侧入口：讨论组里删掉的评论要从线程列表移除。
    ///
    /// `isActiveChat(update.chat_id)` 在线程模式下对讨论组
    /// 也为真，删完还主动 `refreshThreadInfo()`（TDLib 不一定补发
    /// 讨论组里的删除被整个忽略：评论删了线程页还挂着，必须退出重进才消失。
    ///
    /// 返回 true 表示这条删除已被线程消费。
    pub(super) fn thread_on_delete_messages(&mut self, update: &Value) -> bool {
        let Some(thread) = self.thread.as_mut() else {
            return false;
        };
        let chat_id = crate::store::models::int_field(update, "chat_id").unwrap_or(0);
        if thread.discussion_chat_id == 0 || chat_id != thread.discussion_chat_id {
            return false;
        }
        // 与普通消息区同一条规则：`from_cache` 是本地缓存淘汰，不是真删除。
        if update
            .get("from_cache")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return true;
        }
        let Some(ids) = update.get("message_ids").and_then(Value::as_array) else {
            return true;
        };
        let removed: std::collections::HashSet<i64> = ids
            .iter()
            .filter_map(crate::store::models::int_of)
            .collect();
        if removed.is_empty() {
            return true;
        }
        let before = thread.comments.len();
        thread
            .comments
            .retain(|comment| !removed.contains(&comment.id));
        let removed_count = before - thread.comments.len();
        if removed_count == 0 {
            return true;
        }
        // 计数以「已加载评论」兜底：TDLib 的 reply_info 未必跟着更新。
        if thread.reply_info.reply_count > 0 {
            thread.reply_info.reply_count =
                (thread.reply_info.reply_count - removed_count as i32).max(0);
        }
        thread.reply_info.last_message_id = thread
            .comments
            .last()
            .map(|comment| comment.id)
            .unwrap_or(0);
        thread.search.invalidate_results();
        thread.scroll_to_message = None;
        true
    }

    /// `updateMessageContent` 的线程侧入口：讨论组里的评论正文被编辑。
    ///
    /// 普通消息区已经有同样的处理；线程页的评论住在讨论组里，chat_id 对不上
    /// `selected_chat`，更新需要从这里进来。
    pub(super) fn apply_content_to_thread(
        &mut self,
        chat_id: i64,
        message_id: i64,
        content: &Value,
    ) {
        let Some(thread) = self.thread.as_mut() else {
            return;
        };
        if thread.discussion_chat_id != chat_id && thread.channel_id != chat_id {
            return;
        }
        let parsed = crate::store::message::content_from_json(content);
        let text = crate::store::models::content_text(content);
        let mut touched = false;
        for comment in &mut thread.comments {
            if comment.id == message_id {
                comment.content = parsed.clone();
                comment.text = text.clone();
                touched = true;
            }
        }
        if thread.root.id == message_id && thread.channel_id == chat_id {
            thread.root.content = parsed;
            thread.root.text = text;
            touched = true;
        }
        if touched {
            thread.meta_dirty = true;
            thread.search.invalidate_results();
        }
    }

    /// `updateMessageEdited` 的线程侧入口：讨论组里的评论被编辑（标记 + 内联键盘）。
    pub(super) fn apply_edited_to_thread(
        &mut self,
        chat_id: i64,
        message_id: i64,
        edit_date: i64,
        update: &Value,
    ) {
        let Some(thread) = self.thread.as_mut() else {
            return;
        };
        if thread.discussion_chat_id != chat_id && thread.channel_id != chat_id {
            return;
        }
        let reply_markup = update.get("reply_markup");
        for comment in &mut thread.comments {
            if comment.id == message_id {
                crate::store::message::apply_message_edited(comment, edit_date, reply_markup);
            }
        }
        if thread.root.id == message_id && thread.channel_id == chat_id {
            crate::store::message::apply_message_edited(&mut thread.root, edit_date, reply_markup);
        }
    }

    /// `getRepliedMessage` 的返回值：补全线程评论里「引用目标不在已加载评论里」的引用块。
    ///
    /// 和普通消息区的 `on_reply_preview` 同一套规则：回包是被引用消息本身，
    /// 作者按 origin 重新解析（出站消息的 sender 被 TDLib 标成「我」，不能直接显示）。
    fn on_thread_reply_preview(&mut self, update: &Value) {
        let Some(thread) = self.thread.as_ref() else {
            return;
        };
        // 防止其它会话的引用回包串进线程：跨会话引用（评论引用了频道里的旧帖）允许，
        // 但必须至少有一条评论确实在引用这条消息。
        let discussion_chat_id = thread.discussion_chat_id;
        let response_chat = int_field(update, "chat_id").unwrap_or(0);
        let target_id = int_field(update, "id").unwrap_or(0);
        if target_id == 0 {
            return;
        }
        let referenced = thread
            .comments
            .iter()
            .any(|comment| comment.reply_to_id == target_id);
        if !referenced && response_chat != discussion_chat_id {
            return;
        }
        let title = thread.channel_title.clone();
        let view = message_from_json_with_chat_title(update, &self.users, Some(&title));
        let mut preview = crate::store::message::reply_preview_from_view(&view);
        preview.sender = self.reply_author_label_for(&view);
        if let Some((accent, background_emoji)) =
            self.accent_meta_for_sender(view.sender_id, view.sender_chat)
        {
            preview.accent = Some(accent);
            preview.background_emoji = background_emoji;
        }
        let Some(thread) = self.thread.as_mut() else {
            return;
        };
        for comment in &mut thread.comments {
            if comment.reply_to_id != target_id {
                continue;
            }
            // 手选引用（`quote`）自带正文，不能被目标消息全文替换。
            let replace = comment
                .reply_to
                .as_ref()
                .is_none_or(|reply| reply.needs_target_content());
            if replace {
                comment.reply_to = Some(preview.clone());
            } else if let Some(reply) = comment.reply_to.as_mut() {
                if reply.sender.is_empty() {
                    reply.sender = preview.sender.clone();
                    reply.sender_id = preview.sender_id;
                }
                if reply.photo.is_none() {
                    reply.photo = preview.photo.clone();
                }
                if reply.accent.is_none() {
                    reply.accent = preview.accent;
                }
                if reply.background_emoji.is_none() {
                    reply.background_emoji = preview.background_emoji;
                }
            }
        }
    }

    /// 线程消息的发送者名 / 头像（users / chats 晚于历史到达时按需补）+ 引用预览补全。
    ///
    /// 评论里的引用块和普通消息走同一套规则：目标就在已加载评论里 → 用行数据直接补；
    /// 否则对讨论组发一次 `getRepliedMessage(讨论组, 引用方消息)`
    /// 回包见 [`App::on_thread_reply_preview`]。
    fn refresh_thread_meta(&mut self) {
        let (meta_dirty, discussion_chat_id) = match self.thread.as_ref() {
            Some(thread) => (thread.meta_dirty, thread.discussion_chat_id),
            None => return,
        };
        if !meta_dirty {
            return;
        }
        if discussion_chat_id != 0 {
            self.request_member_tags(discussion_chat_id);
        }
        let member_tags = (discussion_chat_id != 0)
            .then(|| self.member_tags.get(discussion_chat_id))
            .flatten();
        let Some(thread) = self.thread.as_ref() else {
            return;
        };
        // 已加载评论的引用预览快照：作者名按 origin 重新解析，出站消息不能显示「我」。
        let previews: HashMap<i64, crate::store::message::ReplyPreview> = thread
            .comments
            .iter()
            .map(|message| {
                let mut preview = crate::store::message::reply_preview_from_view(message);
                preview.sender = self.reply_author_label_for(message);
                if let Some((accent, background_emoji)) =
                    self.accent_meta_for_sender(message.sender_id, message.sender_chat)
                {
                    preview.accent = Some(accent);
                    preview.background_emoji = background_emoji;
                }
                (message.id, preview)
            })
            .collect();
        let users = &self.users;
        let chats = &self.chats;
        let mut missing_users = Vec::new();
        let mut missing_replies = Vec::new();
        if let Some(thread) = self.thread.as_mut() {
            thread.meta_dirty = false;
            for message in &mut thread.comments {
                if !message.outgoing && message.sender_id != 0 {
                    if message.sender_chat {
                        if let Some(chat) = chats.get(message.sender_id) {
                            message.sender = chat.title.clone();
                            message.sender_photo = chat.photo.clone();
                            message.accent = chat.accent;
                            message.background_emoji = chat.background_emoji;
                        }
                    } else if let Some(user) = users.get(&message.sender_id) {
                        message.sender = user.display();
                        message.sender_photo = user.photo.clone();
                        message.sender_deleted = user.deleted;
                        message.accent = user.accent;
                        message.background_emoji = user.background_emoji;
                    } else if !missing_users.contains(&message.sender_id) {
                        missing_users.push(message.sender_id);
                    }
                }
                super::member_tags::apply_member_tag(
                    message,
                    discussion_chat_id,
                    crate::store::models::ChatKind::Group,
                    member_tags,
                );
                // 引用预览：目标在已加载评论里就换成完整预览，否则补拉一次。
                // 手选引用自带正文，不需要补拉目标消息。
                let unresolved = message
                    .reply_to
                    .as_ref()
                    .is_none_or(|reply| reply.needs_target_content());
                if unresolved {
                    if let Some(preview) = previews.get(&message.reply_to_id) {
                        message.reply_to = Some(preview.clone());
                    } else if message.reply_to_id != 0
                        && !missing_replies
                            .iter()
                            .any(|(target, _)| *target == message.reply_to_id)
                    {
                        missing_replies.push((message.reply_to_id, message.id));
                    }
                } else if let Some(reply) = message.reply_to.as_mut() {
                    if reply.sender.is_empty() {
                        if let Some(preview) = previews.get(&message.reply_to_id) {
                            reply.sender = preview.sender.clone();
                            reply.sender_id = preview.sender_id;
                        }
                    }
                    if reply.photo.is_none() {
                        if let Some(preview) = previews.get(&message.reply_to_id) {
                            reply.photo = preview.photo.clone();
                        }
                    }
                    if reply.accent.is_none() {
                        reply.accent = previews
                            .get(&message.reply_to_id)
                            .and_then(|preview| preview.accent);
                    }
                    if reply.background_emoji.is_none() {
                        reply.background_emoji = previews
                            .get(&message.reply_to_id)
                            .and_then(|preview| preview.background_emoji);
                    }
                }
            }
        }
        for id in missing_users {
            self.request_user(id, "thread_user");
        }
        // 回应者名字 / 头像统一由这里补（含频道身份的负 chat id 与缺失实体请求）。
        self.refresh_reaction_senders();
        // 清单类服务消息（`messageChecklistTasksDone/TasksAdded`）的兄弟消息解析：
        // 讨论组里这两类消息按 `checklist_message_id` 指到同一条清单消息，语义与主会话
        // 列表完全一致（评论线程本身就是讨论组的一个 topic 切片），只作用于 `comments`。
        // 清单会随勾选变化，每次线程元信息扫描都重算。
        if let Some(thread) = self.thread.as_mut() {
            super::chats::resolve_checklist_refs(&mut thread.comments);
        }
        let discussion_chat_id = self
            .thread
            .as_ref()
            .map(|thread| thread.discussion_chat_id)
            .unwrap_or(0);
        if discussion_chat_id == 0 {
            return;
        }
        for (target_id, requester_id) in missing_replies {
            let inserted = self
                .thread
                .as_mut()
                .is_some_and(|thread| thread.reply_requests.insert(target_id));
            if !inserted {
                continue;
            }
            self.queue.push(
                format!("thread_reply_preview:{discussion_chat_id}:{target_id}"),
                Priority::Normal,
                td::get_replied_message(discussion_chat_id, requester_id),
            );
        }
    }

    /// `updateNewMessage` 的线程侧入口：讨论组里属于本线程的新评论要当场追加。
    ///
    /// 对照 `ChatDetail` `case 'updateNewMessage'` 的 `threadMode` 分支：
    /// `msg.chat_id === threadInfo.chat_id && topic._ === 'messageTopicThread' &&
    /// topic.message_thread_id === threadInfo.message_thread_id` 才能进列表。
    /// 评论、甚至本端自己发的评论（走 updateNewMessage 回报）都要退出重进才看得到。
    ///
    /// 返回 true 表示这条消息属于当前线程（调用方不要再按普通会话处理它）。
    pub(super) fn thread_on_new_message(&mut self, message: &Value) -> bool {
        let Some(thread) = self.thread.as_ref() else {
            return false;
        };
        if thread.thread_id == 0 {
            return false;
        }
        let chat_id = crate::store::models::int_field(message, "chat_id").unwrap_or(0);
        if chat_id != thread.discussion_chat_id {
            return false;
        }
        if crate::store::message::message_thread_id(message) != thread.thread_id {
            return false;
        }
        let id = crate::store::models::int_field(message, "id").unwrap_or(0);
        if id == 0 {
            return false;
        }
        // 自己刚发的评论已经在本端追加过：按 id 去重。
        if thread.comments.iter().any(|comment| comment.id == id) {
            return true;
        }
        let title = thread.channel_title.clone();
        let mut view = message_from_json_with_chat_title(message, &self.users, Some(&title));
        // 线程内不画「回复根帖」的引用块（讨论组里每条评论的 reply_to 都指向根帖）。
        if view.reply_to_id == thread.thread_id || view.reply_to_id == thread.root_id {
            view.reply_to = None;
            view.reply_to_id = 0;
        }
        if let Some(thread) = self.thread.as_mut() {
            thread.reply_info.reply_count = thread.reply_info.reply_count.max(0) + 1;
            thread.reply_info.last_message_id = id;
            thread.meta_dirty = true;
            // 窗口还停在评论开头时不能直接追加：新评论和已加载窗口之间还隔着一段，
            // 插进列表就是中间空洞。等分页把它带回来（计数先动）。
            if !thread.has_more {
                thread.comments.push(view);
                // 只有本来就在底部（跟随末尾）才滚：用户正在翻上面的评论时不能把
                // 视口拽到最下面（与普通会话 `updateNewMessage` 的 at_bottom 判定同义）。
                if thread.at_bottom {
                    thread.scroll_to_bottom = true;
                }
                thread.search.invalidate_results();
                thread.scroll_to_message = None;
            }
        }
        true
    }

    fn send_thread_comment(&mut self) {
        let Some(thread) = self.thread.as_mut() else {
            return;
        };
        let text = thread.draft.trim().to_owned();
        if text.is_empty() {
            return;
        }
        if thread.discussion_chat_id == 0 || thread.thread_id == 0 {
            return;
        }
        if self.mock {
            let id = thread
                .comments
                .last()
                .map(|message| message.id + 1)
                .unwrap_or(1);
            thread.comments.push(MessageView {
                id,
                outgoing: true,
                sender: "我".to_owned(),
                text: text.clone(),
                content: crate::store::message::MessageContent::Text(
                    crate::store::message::TextContent {
                        text: text.clone(),
                        ..Default::default()
                    },
                ),
                date: unix_now(),
                ..Default::default()
            });
            thread.reply_info.reply_count = thread.reply_info.reply_count.saturating_add(1);
            thread.reply_info.last_message_id = id;
            thread.draft.clear();
            thread.scroll_to_bottom = true;
            thread.meta_dirty = true;
            return;
        }
        let (channel_id, root_id, discussion_chat_id, thread_id) = (
            thread.channel_id,
            thread.root_id,
            thread.discussion_chat_id,
            thread.thread_id,
        );
        thread.draft.clear();
        // 窗口还停在评论开头：发送后要跳回线程末尾（先拉最新一页，回包到达再替换窗口）。
        let jump_to_end = thread.has_more;
        thread.jump_to_end = jump_to_end;
        let content = td::InputMessageContent::inputMessageText {
            text: super::chat_actions::formatted(&text, Vec::new()),
            link_preview_options: None,
            clear_draft: true,
        };
        let request = td::send_message(discussion_chat_id, content)
            .options(super::chat_actions::send_options(
                &super::chat_actions::ComposerState::default(),
            ))
            .topic_id(td::MessageTopic::messageTopicThread {
                message_thread_id: thread_id,
            });
        self.queue.push(
            format!("thread_send:{channel_id}:{root_id}:{}", unix_now()),
            Priority::High,
            request,
        );
        if jump_to_end {
            self.request_thread_page(ThreadPageMode::End, channel_id, root_id);
        }
    }

    #[cfg(feature = "demo")]
    fn fill_mock_thread(&mut self) {
        let Some(thread) = self.thread.as_mut() else {
            return;
        };
        let root_id = thread.root_id;
        let comments = crate::store::mock::mock_comment_thread(root_id);
        thread.discussion_chat_id = -1_000_000 - root_id;
        thread.thread_id = root_id;
        thread.reply_info.reply_count = comments.len() as i32;
        thread.comments = comments;
        thread.loading = false;
        thread.loaded = true;
        // 示例线程同样从顶部开始读（和真实线程的首屏一致）。
        thread.scroll_to_bottom = false;
        thread.has_more = false;
        thread.meta_dirty = true;
    }

    #[cfg(not(feature = "demo"))]
    fn fill_mock_thread(&mut self) {}

    /// 评论线程页面：返回 → 消息区（根帖 + 讨论分隔 + 评论），底部复用消息输入条。
    pub(super) fn thread_view_body(&mut self, ui: &mut Ui) {
        if self.thread.as_ref().map(|thread| thread.channel_id) != self.selected_chat {
            self.close_comment_thread();
            return;
        }
        self.refresh_thread_meta();
        let Some(mut thread) = self.thread.take() else {
            return;
        };
        let avatar_radius = self.settings.avatar_radius;
        let bubble_radius = self.settings.appearance_extra.message_corner_radius();
        let bubble_symmetrical = self.settings.appearance_extra.message_corner_symmetrical;
        let channel_chat = self
            .chat_by_id(thread.channel_id)
            .map(|chat| chat.kind == crate::store::models::ChatKind::Channel)
            .unwrap_or(false);
        let show_sender_avatar = self
            .chat_by_id(thread.channel_id)
            .map(|chat| self.membership.shows_sender_avatar(chat))
            .unwrap_or(true);
        let supergroup_chat = self
            .chat_by_id(thread.channel_id)
            .and_then(|chat| chat.supergroup_id)
            .is_some();
        let title = thread.title();
        // 线程页顶栏「更多」菜单：与普通会话页共用同一份状态（频道类型 + 权限 + 静音）。
        let channel_id = thread.channel_id;
        self.sync_chat_header_menu(ui, channel_id);
        // 连接异常时页头副标题换成状态文案 + 三点动画。
        let connection_status = self.connection.status_text();
        // 下一页能不能拉：还有更新的评论、已经加载过、没在拉、也不在失败冷却里
        // （分页失败后滚到底不会每帧重发，隔 2 秒再试）。
        let can_load_more = thread.has_more
            && thread.loaded
            && !thread.loading_more
            && thread
                .load_retry_at
                .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(2));
        let data = crate::ui::pages::thread::ThreadData {
            title: &title,
            subtitle: &thread.channel_title,
            connection: connection_status.as_deref(),
            root: &thread.root,
            comments: &thread.comments,
            reply_count: thread.reply_info.reply_count,
            loading: thread.loading,
            error: thread.error.as_deref(),
            avatar_radius,
            bubble_radius,
            bubble_symmetrical,
            metrics: crate::ui::pages::message::BubbleMetrics {
                text: self.settings.appearance_extra.message_font_size() as f32,
                scale: self.settings.appearance_extra.message_scale_pct() as f32 / 100.0,
                media: self.settings.appearance_extra.media_scale_pct() as f32 / 100.0,
            },
            channel_chat,
            show_sender_avatar,
            can_load_more,
            loading_more: thread.loading_more,
            supergroup_chat,
            self_user_id: self.self_user_id.unwrap_or(0),
        };
        let mut state = crate::ui::pages::thread::ThreadState {
            draft: &mut thread.draft,
            scroll_to_bottom: &mut thread.scroll_to_bottom,
            search: &mut thread.search,
            scroll_to_message: &mut thread.scroll_to_message,
            sender_picker: &mut self.sender_picker,
            at_bottom: &mut thread.at_bottom,
            load_more: &mut thread.load_more,
        };
        let actions = crate::ui::pages::thread::show(ui, &mut state, &data);
        // 滚动区滚到已加载末尾：接着拉下一页（方向朝下，窗口往后接）。
        let load_more = thread.load_more;
        thread.load_more = false;
        let root_id = thread.root_id;
        self.thread = Some(thread);
        if load_more {
            self.request_thread_page(ThreadPageMode::Next, channel_id, root_id);
        }
        for action in crate::ui::pages::message::header_menu::take_pending() {
            self.dispatch_chat_header_menu(ui, action);
        }
        for action in actions {
            match action {
                crate::ui::pages::thread::ThreadAction::Back => self.thread = None,
                crate::ui::pages::thread::ThreadAction::Send => self.send_thread_comment(),
                crate::ui::pages::thread::ThreadAction::OpenProfile => {
                    // 与普通会话页头「更多」一致：打开当前频道资料页（线程状态保留）。
                    if let Some(item) = self.chat_by_id(channel_id).cloned() {
                        self.open_profile(profile_store::for_chat(&item));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 一条最小的评论线程：频道 10 / 频道帖 100 / 讨论组 20 / 线程根 100。
    fn app_with_thread() -> App {
        let mut app = App::new_headless();
        app.selected_chat = Some(10);
        app.messages = vec![MessageView {
            id: 100,
            reply_info: Some(ReplyInfoView {
                reply_count: 1,
                last_message_id: 200,
                ..Default::default()
            }),
            ..MessageView::default()
        }];
        app.thread = Some(CommentThread {
            channel_id: 10,
            root_id: 100,
            channel_title: "频道".to_owned(),
            discussion_chat_id: 20,
            thread_id: 100,
            reply_info: ReplyInfoView {
                reply_count: 1,
                last_message_id: 200,
                ..Default::default()
            },
            root: MessageView {
                id: 100,
                ..MessageView::default()
            },
            comments: vec![MessageView {
                id: 200,
                ..MessageView::default()
            }],
            loading: false,
            loaded: true,
            at_bottom: true,
            ..Default::default()
        });
        app
    }

    fn comment(id: i64, thread_id: i64) -> Value {
        json!({
            "@type": "message",
            "id": id,
            "chat_id": 20,
            "date": 1_700_000_000 + id,
            "is_outgoing": false,
            "sender_id": { "@type": "messageSenderUser", "user_id": 7 },
            "topic_id": { "@type": "messageTopicThread", "message_thread_id": thread_id },
            "content": {
                "@type": "messageText",
                "text": { "@type": "formattedText", "text": format!("c{id}"), "entities": [] }
            }
        })
    }

    impl Default for CommentThread {
        fn default() -> Self {
            Self {
                channel_id: 0,
                root_id: 0,
                channel_title: String::new(),
                discussion_chat_id: 0,
                thread_id: 0,
                reply_info: ReplyInfoView::default(),
                root: MessageView::default(),
                comments: Vec::new(),
                loading: false,
                loaded: false,
                error: None,
                draft: String::new(),
                scroll_to_bottom: false,
                meta_dirty: false,
                search: SearchUiState::default(),
                scroll_to_message: None,
                at_bottom: false,
                has_more: false,
                loading_more: false,
                load_more: false,
                stalls: 0,
                load_retry_at: None,
                start_fallback: false,
                jump_to_end: false,
                pending_sent: None,
                reply_requests: std::collections::HashSet::new(),
            }
        }
    }

    /// 别人在别的客户端发评论：线程页要当场追加，不能等退出重进。
    #[test]
    fn new_thread_comment_appends_live() {
        let mut app = app_with_thread();
        // 讨论组里属于本线程的评论 → 追加。
        app.handle_update(json!({
            "@type": "updateNewMessage",
            "message": comment(201, 100)
        }));
        let thread = app.thread.as_ref().expect("线程还在");
        assert_eq!(
            thread.comments.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![200, 201]
        );
        assert_eq!(thread.reply_info.reply_count, 2);
        assert_eq!(thread.reply_info.last_message_id, 201);

        // 同一条消息重复到达（回包 + updateNewMessage）：不能出现两条。
        app.handle_update(json!({
            "@type": "updateNewMessage",
            "message": comment(201, 100)
        }));
        assert_eq!(app.thread.as_ref().expect("线程").comments.len(), 2);

        // 其它线程 / 其它会话的评论：不进本线程。
        app.handle_update(json!({
            "@type": "updateNewMessage",
            "message": comment(202, 999)
        }));
        assert_eq!(app.thread.as_ref().expect("线程").comments.len(), 2);

        // 频道会话里的普通消息也不该进线程列表。
        let mut channel_message = comment(203, 100);
        channel_message["chat_id"] = json!(10);
        app.handle_update(json!({
            "@type": "updateNewMessage",
            "message": channel_message
        }));
        assert_eq!(app.thread.as_ref().expect("线程").comments.len(), 2);
    }

    #[test]
    fn thread_comment_delete_removes_live() {
        let mut app = app_with_thread();
        app.handle_update(json!({
            "@type": "updateDeleteMessages",
            "chat_id": 20,
            "message_ids": [200],
            "is_permanent": true,
            "from_cache": false
        }));
        let thread = app.thread.as_ref().expect("线程还在");
        assert!(thread.comments.is_empty());
        assert_eq!(thread.reply_info.reply_count, 0);
        assert_eq!(thread.reply_info.last_message_id, 0);

        // from_cache 是本地缓存淘汰，不是真删除。
        let mut app = app_with_thread();
        app.handle_update(json!({
            "@type": "updateDeleteMessages",
            "chat_id": 20,
            "message_ids": [200],
            "is_permanent": false,
            "from_cache": true
        }));
        assert_eq!(app.thread.as_ref().expect("线程").comments.len(), 1);
    }

    /// 讨论组里的评论被编辑：正文 / 已编辑标记要当场刷进线程页。
    #[test]
    fn thread_comment_edit_updates_live() {
        let mut app = app_with_thread();
        app.handle_update(json!({
            "@type": "updateMessageContent",
            "chat_id": 20,
            "message_id": 200,
            "new_content": {
                "@type": "messageText",
                "text": { "@type": "formattedText", "text": "改过了", "entities": [] }
            }
        }));
        app.handle_update(json!({
            "@type": "updateMessageEdited",
            "chat_id": 20,
            "message_id": 200,
            "edit_date": 1_700_000_500,
            "reply_markup": null
        }));
        let thread = app.thread.as_ref().expect("线程还在");
        assert_eq!(thread.comments[0].text, "改过了");
        assert!(thread.comments[0].edited);
    }

    /// 评论区里的回应 / 浏览数更新（`updateMessageInteractionInfo` 落到讨论组）。
    #[test]
    fn thread_comment_interaction_updates_live() {
        let mut app = app_with_thread();
        app.handle_update(json!({
            "@type": "updateMessageInteractionInfo",
            "chat_id": 20,
            "message_id": 200,
            "interaction_info": {
                "view_count": 3,
                "reactions": {
                    "reactions": [
                        {
                            "type": { "@type": "reactionTypeEmoji", "emoji": "❤️" },
                            "total_count": 2,
                            "is_chosen": false,
                            "recent_sender_ids": []
                        }
                    ],
                    "are_tags": false
                }
            }
        }));
        let thread = app.thread.as_ref().expect("线程还在");
        assert_eq!(thread.comments[0].reactions.len(), 1);
        assert_eq!(thread.comments[0].reactions[0].emoji, "❤️");
        assert_eq!(thread.comments[0].views, 3);
    }

    /// 首屏从线程开头取一页：停在顶部、按 id 升序；计数没到就还能继续往下拉。
    #[test]
    fn thread_first_page_starts_at_top_and_keeps_loading() {
        let mut app = app_with_thread();
        if let Some(thread) = app.thread.as_mut() {
            thread.comments.clear();
            thread.reply_info.reply_count = 5;
            thread.reply_info.last_message_id = 210;
        }
        app.on_thread_page(
            "thread_page:start:10:100",
            &json!({ "messages": [comment(202, 100), comment(201, 100)] }),
        );
        let thread = app.thread.as_ref().expect("线程");
        assert_eq!(
            thread.comments.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![201, 202]
        );
        assert!(!thread.scroll_to_bottom, "首屏停在顶部，不贴底");
        assert!(thread.has_more, "5 条评论只拉到 2 条");
        assert_eq!(
            thread.reply_info.last_message_id, 210,
            "窗口还在中间，不能把最后一条已加载评论当成最新一条"
        );

        // 下一页：只并进还没见过的评论，重复 id 不重复出现。
        app.on_thread_page(
            "thread_page:next:10:100",
            &json!({ "messages": [comment(202, 100), comment(203, 100)] }),
        );
        let thread = app.thread.as_ref().expect("线程");
        assert_eq!(
            thread.comments.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![201, 202, 203]
        );
        assert!(thread.has_more);

        // 拉满计数之后不再继续请求，并把「最新一条评论」补上。
        app.on_thread_page(
            "thread_page:next:10:100",
            &json!({ "messages": [comment(204, 100), comment(205, 100)] }),
        );
        let thread = app.thread.as_ref().expect("线程");
        assert_eq!(thread.comments.len(), 5);
        assert!(!thread.has_more);
        assert_eq!(thread.reply_info.last_message_id, 205);
    }

    /// 窗口还没到线程末尾时，新评论只动计数，不能直接插进列表（中间会空一段）。
    #[test]
    fn live_comment_waits_until_window_reaches_end() {
        let mut app = app_with_thread();
        if let Some(thread) = app.thread.as_mut() {
            thread.has_more = true;
        }
        app.handle_update(json!({
            "@type": "updateNewMessage",
            "message": comment(201, 100)
        }));
        let thread = app.thread.as_ref().expect("线程");
        assert_eq!(
            thread.comments.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![200],
            "窗口在中间时新评论只能由分页带回来"
        );
        assert_eq!(thread.reply_info.reply_count, 2);

        // 窗口到头之后新评论才能当场追加。
        if let Some(thread) = app.thread.as_mut() {
            thread.has_more = false;
            thread.at_bottom = true;
        }
        app.handle_update(json!({
            "@type": "updateNewMessage",
            "message": comment(202, 100)
        }));
        let thread = app.thread.as_ref().expect("线程");
        assert_eq!(
            thread.comments.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![200, 202]
        );
        assert!(thread.scroll_to_bottom);
    }

    /// 发送后跳回线程末尾：最新一页整个换掉旧窗口，刚发出的评论不会丢。
    #[test]
    fn send_jumps_to_thread_end() {
        let mut app = app_with_thread();
        if let Some(thread) = app.thread.as_mut() {
            thread.has_more = true;
            thread.jump_to_end = true;
        }
        // 发送回包先到：跳末尾期间只暂存，不能插进旧窗口。
        app.on_thread_sent(&comment(300, 100));
        {
            let thread = app.thread.as_ref().expect("线程");
            assert!(thread.pending_sent.is_some(), "跳末尾期间先暂存");
            assert_eq!(thread.comments.len(), 1);
        }
        app.on_thread_page(
            "thread_page:end:10:100",
            &json!({ "messages": [comment(299, 100)] }),
        );
        let thread = app.thread.as_ref().expect("线程");
        assert_eq!(
            thread.comments.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![299, 300]
        );
        assert!(thread.scroll_to_bottom);
        assert!(!thread.has_more);
        assert!(thread.pending_sent.is_none());
    }

    /// 评论线程里的清单服务消息：按 `checklist_message_id` 在同批评论里找清单，
    /// 语义与主会话消息列表一致（讨论组里的兄弟消息就在 `comments` 里）。
    #[test]
    fn thread_checklist_service_message_resolves_sibling_list() {
        use crate::store::message::MessageContent;

        let mut app = app_with_thread();
        // `RawContent` / `ServiceMsg` 都有自定义 Drop，不能用 `..Default::default()`。
        let list = MessageContent::Raw(crate::store::message::RawContent {
            kind: "messageChecklist".to_owned(),
            data: json!({
                "@type": "messageChecklist",
                "list": {
                    "@type": "checklist",
                    "title": { "text": "讨论清单", "entities": [] },
                    "tasks": [
                        { "id": 1, "text": { "text": "确认结论", "entities": [] }, "completion_date": 0 }
                    ]
                }
            }),
        });
        let done = crate::store::message::ServiceMsg {
            kind: "messageChecklistTasksDone".to_owned(),
            text: String::new(),
            data: json!({
                "@type": "messageChecklistTasksDone",
                "checklist_message_id": 251,
                "marked_as_done_task_ids": [1]
            }),
            member_names: Vec::new(),
            checklist: None,
        };
        let thread = app.thread.as_mut().expect("线程");
        thread.comments.push(MessageView {
            id: 251,
            content: list,
            ..MessageView::default()
        });
        thread.comments.push(MessageView {
            id: 252,
            content: MessageContent::Service(done),
            ..MessageView::default()
        });
        thread.meta_dirty = true;

        app.refresh_thread_meta();

        let thread = app.thread.as_ref().expect("线程");
        let MessageContent::Service(service) = &thread.comments[2].content else {
            panic!("第三条是服务消息");
        };
        let checklist = service.checklist.as_ref().expect("应补上兄弟清单");
        assert_eq!(checklist.title.text, "讨论清单");
        assert_eq!(checklist.task_text(1), Some("确认结论"));
    }

    /// 评论线程的发送者与引用预览同样回填对端强调色 / 底纹，不再显示消息 id 的占位色。
    #[test]
    fn thread_meta_fills_sender_and_reply_background() {
        use crate::store::message::ReplyPreview;
        use crate::store::models::UserInfo;

        let mut app = app_with_thread();
        app.mock = false;
        app.users.insert(
            7,
            UserInfo {
                id: 7,
                first_name: "阿泽".to_owned(),
                accent: 5,
                background_emoji: Some(900_008),
                ..Default::default()
            },
        );
        let thread = app.thread.as_mut().expect("线程");
        thread.comments[0].sender_id = 7;
        thread.comments[0].text = "原文".to_owned();
        thread.comments.push(MessageView {
            id: 201,
            reply_to_id: 200,
            reply_to: Some(ReplyPreview {
                sender_id: 7,
                text: "原文".to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        });
        thread.meta_dirty = true;

        app.refresh_thread_meta();

        let thread = app.thread.as_ref().expect("线程");
        assert_eq!(thread.comments[0].accent, 5);
        assert_eq!(thread.comments[0].background_emoji, Some(900_008));
        let reply = thread.comments[1].reply_to.as_ref().expect("引用预览");
        assert_eq!(reply.accent, Some(5));
        assert_eq!(reply.background_emoji, Some(900_008));
    }

    /// 线程侧 getRepliedMessage 回包：加载态预览被替换、手选引用保留正文但补齐对端字段。
    #[test]
    fn thread_reply_preview_fills_accent_and_background() {
        use crate::store::message::ReplyPreview;
        use crate::store::models::UserInfo;

        let mut app = app_with_thread();
        app.mock = false;
        app.users.insert(
            7,
            UserInfo {
                id: 7,
                first_name: "阿泽".to_owned(),
                accent: 5,
                background_emoji: Some(900_008),
                ..Default::default()
            },
        );
        let thread = app.thread.as_mut().expect("线程");
        thread.comments[0].reply_to_id = 42;
        thread.comments[0].reply_to = Some(ReplyPreview {
            loading: true,
            ..Default::default()
        });
        thread.comments.push(MessageView {
            id: 201,
            reply_to_id: 42,
            reply_to: Some(ReplyPreview {
                sender: "阿泽".to_owned(),
                text: "手选的原文".to_owned(),
                quote: true,
                ..Default::default()
            }),
            ..Default::default()
        });

        app.on_thread_reply_preview(&json!({
            "@type": "message",
            "id": 42,
            "chat_id": 20,
            "date": 1,
            "sender_id": { "@type": "messageSenderUser", "user_id": 7 },
            "content": {
                "@type": "messageText",
                "text": { "@type": "formattedText", "text": "原文", "entities": [] }
            }
        }));

        let thread = app.thread.as_ref().expect("线程");
        let replaced = thread.comments[0].reply_to.as_ref().expect("引用预览");
        assert_eq!(replaced.sender, "阿泽");
        assert_eq!(replaced.text, "原文");
        assert_eq!(replaced.accent, Some(5));
        assert_eq!(replaced.background_emoji, Some(900_008));
        let manual = thread.comments[1].reply_to.as_ref().expect("手选引用");
        assert_eq!(manual.text, "手选的原文");
        assert_eq!(manual.accent, Some(5));
        assert_eq!(manual.background_emoji, Some(900_008));
    }
}
