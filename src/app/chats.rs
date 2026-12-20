//! Chat, message and contact operations.

use super::*;

use crate::tdlib::api::td_api as td;

/// 解析清单类服务消息引用到的清单（`ServiceMsg.checklist`）。
///
/// `messageChecklistTasksDone` / `messageChecklistTasksAdded` 的 content 只带
/// `checklist_message_id`，任务文本与清单标题在**另一条** `messageChecklist` 消息里
/// （同样按 `checklist_message_id` 在 `messageList`
/// 里查任务标题）。这里一次性给整张列表做：
///
/// 1. 先把列表里的清单消息建 `id → ChecklistRef` 快照；
/// 2. 再给两类服务消息按 `checklist_message_id` 挂上快照，查不到就置 `None`
///    （被引用消息不在窗口里 / 已删除，渲染器退回不含任务文本的语言包文案）。
///
/// 清单内容会随勾选实时变化（`markChecklistTasksAsDone` 的乐观更新与回包都改
/// `messageChecklist` 的 data），所以这两类消息**每次元信息扫描都重算**，
/// 不能像发送者名那样被 `resolved_meta_ids` 跳过。这类消息数量极少，成本可忽略。
pub(super) fn resolve_checklist_refs(messages: &mut [MessageView]) {
    let mut lists: HashMap<i64, crate::store::message::ChecklistRef> = HashMap::new();
    for message in messages.iter() {
        let crate::store::message::MessageContent::Raw(raw) = &message.content else {
            continue;
        };
        if raw.kind != "messageChecklist" {
            continue;
        }
        if let Some(list) = crate::store::message::ChecklistView::from_content(&raw.data) {
            lists.insert(message.id, list.to_ref());
        }
    }
    for message in messages.iter_mut() {
        let crate::store::message::MessageContent::Service(service) = &mut message.content else {
            continue;
        };
        if !matches!(
            service.kind.as_str(),
            "messageChecklistTasksDone" | "messageChecklistTasksAdded"
        ) {
            continue;
        }
        let target =
            crate::store::models::int_field(&service.data, "checklist_message_id").unwrap_or(0);
        service.checklist = lists.get(&target).cloned();
    }
}

impl App {
    /// 回复引用里的作者名。
    ///
    /// 被引用消息自己的 `MessageView.sender` 对出站消息固定是「我」，对尚未补全
    /// 资料的入站消息则可能是「对方」；引用块要显示的是 `reply_to.origin` 指到的
    /// 那个人 / 群 / 频道的真实名字，所以优先按 sender id 查实体表。
    fn reply_author_label(&self, sender_id: i64, fallback: &str) -> String {
        if sender_id != 0 {
            if let Some(user) = self.users.get(&sender_id) {
                let name = user.display();
                if !name.trim().is_empty() {
                    return name;
                }
            }
            if let Some(chat) = self.chat_by_id(sender_id) {
                if !chat.title.trim().is_empty() {
                    return chat.title.clone();
                }
            }
        }
        fallback.to_owned()
    }

    /// 从被引用消息视图解析引用块作者名。
    pub(super) fn reply_author_label_for(&self, view: &MessageView) -> String {
        self.reply_author_label(view.sender_id, &view.sender)
    }

    /// 按发送者身份取对端强调色与回复头底纹 emoji（`MessageView.background_emoji` 的来源）。
    ///
    /// 用户发送者查 users；以群组 / 频道身份发送（含匿名管理员）查 chats。
    /// 实体尚未缓存时返回 None，调用方保留原有的占位值，等实体到位整表重解析再补。
    pub(super) fn accent_meta_for_sender(
        &self,
        sender_id: i64,
        sender_chat: bool,
    ) -> Option<(u8, Option<i64>)> {
        if sender_id == 0 {
            return None;
        }
        if sender_chat {
            self.chat_by_id(sender_id)
                .map(|chat| (chat.accent, chat.background_emoji))
        } else {
            self.users
                .get(&sender_id)
                .map(|user| (user.accent, user.background_emoji))
        }
    }

    /// 回复来源的作者强调色 / 底纹：先按用户，再按会话（与 `reply_author_label` 一致）。
    fn reply_peer_accent_meta(&self, sender_id: i64) -> Option<(u8, Option<i64>)> {
        if sender_id == 0 {
            return None;
        }
        self.users
            .get(&sender_id)
            .map(|user| (user.accent, user.background_emoji))
            .or_else(|| {
                self.chat_by_id(sender_id)
                    .map(|chat| (chat.accent, chat.background_emoji))
            })
    }

    /// 历史补页 / 编辑更新会用新解析的 MessageView 覆盖同一条消息；TDLib 的 reply_to
    /// 只带目标 id 时新视图会退回「加载中」占位，不能把已经补好的引用预览冲掉。
    pub(super) fn keep_resolved_reply(existing: &MessageView, incoming: &mut MessageView) {
        // 手选引用自带正文，绝不能被旧的「回复」预览顶掉（用户选的那一段会丢）；
        // 但引文自己为空时仍要允许补全，否则会永远停在「加载中…」。
        if incoming
            .reply_to
            .as_ref()
            .is_some_and(|reply| reply.quote && !reply.text.trim().is_empty())
        {
            return;
        }
        let incoming_unresolved = incoming
            .reply_to
            .as_ref()
            .is_none_or(|reply| reply.needs_target_content());
        if !incoming_unresolved {
            return;
        }
        let Some(resolved) = existing
            .reply_to
            .as_ref()
            .filter(|reply| !reply.loading && !reply.text.trim().is_empty())
        else {
            return;
        };
        if incoming.reply_to_id == 0 {
            incoming.reply_to_id = existing.reply_to_id;
        }
        incoming.reply_to = Some(resolved.clone());
    }

    /// 追加 / 覆盖一条消息（按 id 去重），并保持时间顺序。
    ///
    /// 单条消息用二分插入（O(log n) + memmove），不再全表 `find` 再全表排序；
    /// 发送者名 / 引用预览等元信息只标脏，统一由下一帧 [App::refresh_message_meta] 增量补。
    pub(super) fn push_message(&mut self, view: MessageView) {
        let sender_id = view.sender_id;
        match self
            .messages
            .binary_search_by_key(&view.id, |message| message.id)
        {
            Ok(index) => {
                let mut incoming = view;
                Self::keep_resolved_reply(&self.messages[index], &mut incoming);
                let id = incoming.id;
                self.messages[index] = incoming;
                self.resolved_meta_ids.remove(&id);
            }
            Err(index) => {
                self.messages.insert(index, view);
            }
        }
        self.messages_loaded = true;
        self.mark_message_meta_dirty();
        if sender_id > 0 && !self.users.contains_key(&sender_id) {
            self.request_user(sender_id, "message_user");
        }
    }

    /// getChatHistory 返回的一页消息：合并进当前列表（打开会话时已清空）。
    ///
    /// 窗口上千条时是 O(n·m) + O(n log n)。这里改成「页内排序 + 双指针线性归并」O(n + m)；
    /// 元信息（发送者名 / 引用预览 / 转发来源）只标脏，下一帧统一增量补。
    pub(super) fn merge_messages(&mut self, views: Vec<MessageView>) {
        if std::env::var_os("TD_DEBUG_MSG").is_some() {
            eprintln!(
                "[msg] merge {} views ids={:?} anchor={} tries={} total={}",
                views.len(),
                views.iter().take(8).map(|view| view.id).collect::<Vec<_>>(),
                self.history.anchor,
                self.history.attempts,
                self.messages.len()
            );
        }
        if views.is_empty() {
            return;
        }
        // 新消息发送者资料还没到：合并后一次性排队（队列按 key 去重）。
        let mut missing_users: Vec<i64> = Vec::new();
        for view in &views {
            let sender_id = view.sender_id;
            if sender_id > 0
                && !view.sender_chat
                && !self.users.contains_key(&sender_id)
                && !missing_users.contains(&sender_id)
            {
                missing_users.push(sender_id);
            }
        }
        let mut incoming = views;
        incoming.sort_by_key(|view| view.id);
        incoming.dedup_by_key(|view| view.id);
        // 两边都是 id 升序，双指针合并且就地覆盖同 id 的旧视图。
        let old = std::mem::take(&mut self.messages);
        let mut merged: Vec<MessageView> = Vec::with_capacity(old.len() + incoming.len());
        let mut replaced: Vec<i64> = Vec::new();
        let mut old_iter = old.into_iter().peekable();
        let mut incoming_iter = incoming.into_iter().peekable();
        loop {
            let order = match (old_iter.peek(), incoming_iter.peek()) {
                (Some(a), Some(b)) => a.id.cmp(&b.id),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => break,
            };
            match order {
                // 顺序由上面的 peek 决定，next 必定是 Some；仍按 else 分支跳过，不 panic（H12）。
                std::cmp::Ordering::Less => {
                    if let Some(item) = old_iter.next() {
                        merged.push(item);
                    }
                }
                std::cmp::Ordering::Greater => {
                    if let Some(item) = incoming_iter.next() {
                        merged.push(item);
                    }
                }
                std::cmp::Ordering::Equal => {
                    let (Some(existing), Some(mut view)) = (old_iter.next(), incoming_iter.next())
                    else {
                        break;
                    };
                    Self::keep_resolved_reply(&existing, &mut view);
                    replaced.push(view.id);
                    merged.push(view);
                }
            }
        }
        self.messages = merged;
        self.messages_loaded = true;
        let replaced_count = replaced.len();
        for id in replaced {
            self.resolved_meta_ids.remove(&id);
        }
        self.mark_message_meta_dirty();
        if std::env::var_os("TD_HISTORY_TRACE").is_some() {
            eprintln!(
                "[history] merge len={} replaced={}",
                self.messages.len(),
                replaced_count
            );
        }
        for id in missing_users {
            self.request_user(id, "message_user");
        }
    }

    /// 一页历史回来后的分页推进。
    ///
    /// 首屏只发一次 `getChatHistory`，短页立即合并并展示，**不再**按退避重发同一
    /// anchor；后续由本函数尾部的 auto-fill 在后台从新的最旧一条继续向旧消息补页。
    /// 只有首屏「空回包」保留有界退避（见 `HISTORY_FIRST_RETRY_BACKOFF`）。向新方向
    /// 翻页则单独维护 newest 游标。
    pub(super) fn on_history_page(&mut self, direction: HistoryDirection, returned: usize) {
        let anchor = match direction {
            HistoryDirection::Older => self.history.anchor,
            HistoryDirection::Newer => self.history.newest,
        };
        let oldest = self
            .messages
            .iter()
            .map(|message| message.id)
            .min()
            .unwrap_or(0);
        let newest = self
            .messages
            .iter()
            .map(|message| message.id)
            .max()
            .unwrap_or(0);
        let first_screen = direction == HistoryDirection::Older && anchor == 0;
        let advance = advance_history(
            anchor,
            oldest,
            returned,
            HISTORY_PAGE_LIMIT,
            self.history.stalls,
        );
        if std::env::var_os("TD_DEBUG_MSG").is_some() {
            eprintln!(
                "[msg] page {:?} anchor={anchor} returned={returned} oldest={oldest} \
                 newest={newest} -> anchor={} has_more={} stalls={} tries={} total={}",
                direction,
                advance.anchor,
                advance.has_more,
                advance.stalls,
                self.history.attempts,
                self.messages.len()
            );
        }
        if !self.messages.is_empty() {
            // 已经有消息了：空态的「加载中」必须让位给真实内容。
            self.messages_loaded = true;
        }

        if returned == 0 {
            if first_screen {
                if self.history.attempts <= HISTORY_FIRST_RETRY_BACKOFF.len() as u32 {
                    self.history.has_more = true;
                    self.history.pending = true;
                    return;
                }
                self.history.pending = false;
                self.history.attempts = 0;
                self.history.sent_at = None;
                if self.messages.is_empty() {
                    self.messages_loaded = true;
                } else {
                    self.history.has_more = true;
                }
                return;
            }
            if direction == HistoryDirection::Newer && self.history.attempts < HISTORY_RETRY_ROUNDS
            {
                self.history.pending = true;
                return;
            }
            match direction {
                HistoryDirection::Older => self.history.has_more = false,
                HistoryDirection::Newer => self.history.has_more_newer = false,
            }
            self.history.pending = false;
            self.history.attempts = 0;
            self.history.sent_at = None;
            self.messages_loaded = true;
            return;
        }

        let progressed = match direction {
            HistoryDirection::Older => oldest > 0 && (anchor == 0 || oldest < anchor),
            HistoryDirection::Newer => newest > anchor,
        };
        if !progressed {
            if first_screen {
                self.history.stalls = advance.stalls;
                if self.history.attempts <= HISTORY_FIRST_RETRY_BACKOFF.len() as u32 {
                    self.history.has_more = true;
                    self.history.pending = true;
                    return;
                }
                self.history.pending = false;
                self.history.attempts = 0;
                self.history.sent_at = None;
                if self.messages.is_empty() {
                    self.messages_loaded = true;
                } else {
                    self.history.has_more = true;
                }
                return;
            }
            match direction {
                HistoryDirection::Older => {
                    self.history.stalls = advance.stalls;
                    self.history.has_more = advance.has_more;
                }
                HistoryDirection::Newer => {
                    self.history.stalls = self.history.stalls.saturating_add(1);
                    if self.history.attempts < HISTORY_RETRY_ROUNDS {
                        self.history.pending = true;
                        return;
                    }
                    self.history.has_more_newer = false;
                }
            }
            self.history.pending = false;
            self.history.attempts = 0;
            self.history.sent_at = None;
            return;
        }

        let mut auto_fill = false;
        match direction {
            HistoryDirection::Older => {
                self.history.anchor = advance.anchor;
                self.history.stalls = 0;
                // 首屏短页（本地缓存常常只回 1 条）也要继续向旧消息补页，但不再重发
                // 同一 anchor：本页已并入并立即显示，补页只负责把一屏填满。
                auto_fill = (returned <= 5 || first_screen)
                    && self.messages.len() < HISTORY_PAGE_LIMIT as usize
                    && self.history.fill_pages < HISTORY_AUTO_FILL_PAGES;
                self.history.has_more = if first_screen {
                    true
                } else {
                    advance.has_more || auto_fill
                };
                if auto_fill {
                    self.history.fill_pages = self.history.fill_pages.saturating_add(1);
                } else {
                    self.history.fill_pages = 0;
                }
            }
            HistoryDirection::Newer => {
                self.history.newest = newest;
                let last_message_id = self
                    .selected_chat
                    .and_then(|chat_id| self.chats.get(chat_id))
                    .map(|chat| chat.last_message_id)
                    .unwrap_or(0);
                self.history.has_more_newer = last_message_id <= 0 || newest < last_message_id;
                self.history.stalls = 0;
                self.history.fill_pages = 0;
            }
        }
        self.history.pending = false;
        self.history.attempts = 0;
        self.history.sent_at = None;
        self.messages_loaded = true;

        if direction == HistoryDirection::Older && auto_fill {
            self.send_history_page(HistoryDirection::Older);
        }
        // 消息窗口裁剪：上翻很多页后窗口
        // 仍只保留 ~240 条，合并 / 解析 / 内存不会随翻页无限增长；裁掉的一侧之后还能补回来。
        self.trim_message_window(direction);
    }

    /// 消息窗口裁剪：向旧翻页裁最新一侧，向新翻页裁最旧一侧；停在底部时不裁。
    ///
    /// 每次 `LoadNextSlice` 前先 `TrimHistory`
    /// 不裁的话上翻几百页后窗口会无限增长，每页的合并 / 排序 / 元信息补全都跟着变慢。
    fn trim_message_window(&mut self, direction: HistoryDirection) {
        /// 这里取 240（一页 40 的整数倍）。
        const WINDOW_MAX: usize = 240;
        // 分支（默认不设 = 240）。仅调试用。
        let window_max = std::env::var("TD_HISTORY_WINDOW_MAX")
            .ok()
            .and_then(|raw| raw.parse::<usize>().ok())
            .filter(|value| *value >= 20)
            .unwrap_or(WINDOW_MAX);
        // 只在「离底足够远」时才裁：裁剪会一次性砍掉最新一侧约 40 条（1200~4800pt）的
        // 内容总高，用户若还在底部附近，滚动偏移会被 clamp 到新的最大值——看起来就是
        // 整段被拽到底，然后又开始向「更新」方向补页。留 2 屏余量再裁。
        // 注意 `at_bottom` 是上一帧写进来的，单独用它判不够（补页那一帧可能才刚离开底部）。
        let from_bottom = self.message_detail.max_scroll - self.message_detail.scroll_offset;
        let near_bottom = from_bottom < (self.message_detail.viewport_height * 2.0).max(480.0);
        if self.mock
            || self.message_detail.at_bottom
            || near_bottom
            || self.messages.len() <= window_max
        {
            return;
        }
        let excess = self.messages.len() - window_max;
        if std::env::var_os("TD_HISTORY_TRACE").is_some() {
            eprintln!(
                "[history] trim dir={:?} before={} after={} at_bottom={}",
                direction,
                self.messages.len(),
                window_max,
                self.message_detail.at_bottom
            );
        }
        match direction {
            HistoryDirection::Older => {
                // 加载了更旧的一页：裁掉最新一侧，之后再往下翻可以按 newest 游标补回来。
                self.messages.truncate(window_max);
                self.history.has_more_newer = true;
            }
            HistoryDirection::Newer => {
                self.messages.drain(..excess);
                self.history.has_more = true;
                self.history.anchor = self.messages.first().map(|message| message.id).unwrap_or(0);
            }
        }
        // 窗口变了：只丢掉被裁掉的消息 id。
        //
        // 消息的署名 / 引用预览 / 转发来源整表重解析一遍（每页都吃一次这笔开销，
        // 表现为「加载新一页时卡一下」）。补进来的新消息本来就不在解析记录里，
        // 下一帧只会补它们。
        self.retain_resolved_meta_ids();
        self.messages_meta_dirty = true;
    }

    /// 丢掉解析记录里已经不在消息窗口中的 id（裁剪窗口后调用）。
    ///
    /// 只 `retain`、不整表清空：留在窗口里的消息不需要重新解析元信息。
    fn retain_resolved_meta_ids(&mut self) {
        if self.resolved_meta_ids.is_empty() {
            return;
        }
        let live: HashSet<i64> = self.messages.iter().map(|message| message.id).collect();
        self.resolved_meta_ids.retain(|id| live.contains(id));
    }

    /// 入队一条历史请求：话题详情只取该话题，其它走普通会话历史。
    fn push_history_request(
        &mut self,
        key: String,
        chat_id: i64,
        from_message_id: i64,
        offset: i32,
        limit: i32,
    ) {
        match self.topics.current.filter(|topic| topic.chat_id == chat_id) {
            Some(topic) => match topic.id {
                crate::store::topics::TopicId::Forum(topic_id) => self.queue.push(
                    key,
                    Priority::High,
                    td::get_forum_topic_history(chat_id, topic_id, from_message_id, offset, limit),
                ),
                crate::store::topics::TopicId::DirectMessages(topic_id) => self.queue.push(
                    key,
                    Priority::High,
                    td::get_direct_messages_chat_topic_history(
                        chat_id,
                        topic_id,
                        from_message_id,
                        offset,
                        limit,
                    ),
                ),
            },
            None => self.queue.push(
                key,
                Priority::High,
                td::get_chat_history(chat_id, from_message_id, offset, limit, false),
            ),
        };
    }

    /// 发一次历史请求（`direction` 决定起点：向旧 / 向新）。
    ///
    /// 请求口径（TDLib 1.8.x）：`from_message_id = anchor, offset = 0` 返回**包含 anchor
    /// 本身**的一页并向更早取（上翻同样是 offset = 0）
    /// `offset` 为负只会「额外带上 -offset 条更新（newer）的消息」，向上翻历史必须保持 0。
    /// 首屏用 `from_message_id = 0` 表示「最新一页」。
    ///
    /// 每次请求带 `chat_history:{chat_id}:{generation}:{o|n}:{attempt}` 作为
    /// 队列 key / @extra：
    /// - 队列按 key 去重，但**不阻止**首屏用递增的 attempt 退避补发
    ///   （TDLib 慢的时候不能等上一轮响应，见 [App::pump_message_history]）；
    /// - 响应回来时只有 generation 与当前会话相同的才允许合并；同一 generation
    ///   里只有 attempt 最新的响应推进分页，更早的迟到响应只合并。
    pub(super) fn send_history_page(&mut self, direction: HistoryDirection) {
        if self.mock {
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        self.history.attempt_id = self.history.attempt_id.wrapping_add(1);
        let attempt = self.history.attempt_id;
        let anchor = match direction {
            HistoryDirection::Older => self.history.anchor,
            HistoryDirection::Newer => self.history.newest,
        };
        let initial_anchor = (self.message_detail.initial_pending && anchor == 0)
            .then_some(self.message_detail.initial_position)
            .flatten();
        let anchor = initial_anchor
            .map(|position| position.message_id)
            .unwrap_or(anchor);
        let (flag, offset) = match direction {
            HistoryDirection::Older => (
                "o",
                if initial_anchor.is_some() {
                    -(HISTORY_PAGE_LIMIT / 2)
                } else {
                    0
                },
            ),
            HistoryDirection::Newer => ("n", -HISTORY_PAGE_LIMIT),
        };
        self.history.direction = direction;
        self.history.attempts = self.history.attempts.saturating_add(1);
        self.history.sent_at = Some(std::time::Instant::now());
        self.history.pending = true;
        let key = format!(
            "chat_history:{chat_id}:{}:{flag}:{attempt}",
            self.history.generation
        );
        self.push_history_request(key, chat_id, anchor, offset, HISTORY_PAGE_LIMIT);
        if std::env::var_os("TD_DEBUG_MSG").is_some() {
            eprintln!(
                "[msg] request chat={chat_id} dir={direction:?} from={anchor} \
                 offset={offset} limit={HISTORY_PAGE_LIMIT} attempt={} tries={}",
                self.history.attempt_id, self.history.attempts
            );
        }
    }

    /// 每帧驱动补页：首屏**空回包**按 300/600ms 有界重发（总预算 ≈ 1 秒），
    /// 向新方向按 300ms 有界重试。
    ///
    /// 用户触发的上翻页只发一次（弱网下按帧重发就是请求风暴）；首屏短页改为
    /// `on_history_page` 的 auto-fill 在后台补旧消息，不再按帧重发同一 anchor。
    /// 引用跳转后的 newer 补页仍需要自动推进，避免列表永远停在短窗口。
    pub(super) fn pump_message_history(&mut self, _now: f64) {
        if self.mock || self.selected_chat.is_none() {
            return;
        }
        // 整窗跳转（置底 / 未读边界）超时兜底：不把界面永远挂在等待中。
        if let Some(jump) = self.history.slice_jump {
            if jump.sent_at.elapsed().as_secs_f64() > HISTORY_JUMP_TIMEOUT_SECS {
                self.history.slice_jump = None;
                if jump.kind == SliceJumpKind::Unread {
                    self.message_detail.pending_unread = false;
                    self.message_detail.jump_target_since = None;
                }
                eprintln!(
                    "[jump] slice jump timeout kind={:?} anchor={}",
                    jump.kind, jump.anchor_id
                );
                crate::ui::components::toast::warning(crate::i18n::tr_own("未能定位到消息"));
            }
        }
        if !self.history.pending {
            return;
        }
        // 整窗跳转 / 指定消息补页在飞时，窗口由 `slice_jump` / `reply_slice` 负责；
        // 这里再补普通历史页会抢窗口（两条回包先后不定，合并后中间缺一段）。
        // 跳转超时后 target 会被清掉，这里随之恢复自动补页。
        if self.message_detail.jump_state.target.is_some() || self.history.slice_jump.is_some() {
            return;
        }
        let waited = self
            .history
            .sent_at
            .map(|sent| sent.elapsed().as_secs_f64())
            .unwrap_or(f64::MAX);
        if self.history.direction == HistoryDirection::Older && self.history.anchor == 0 {
            match first_page_backoff(self.history.attempts) {
                Some(gap) if waited >= gap => self.send_history_page(HistoryDirection::Older),
                Some(_) => {}
                None => {
                    // 退避次数用完：别永远卡在「加载中」。
                    if waited <= HISTORY_FIRST_SETTLE_SECS {
                        return;
                    }
                    self.history.pending = false;
                    self.history.attempts = 0;
                    self.history.sent_at = None;
                    if self.messages.is_empty() {
                        self.messages_loaded = true;
                    } else {
                        self.history.has_more = true;
                    }
                }
            }
            return;
        }
        if self.history.direction == HistoryDirection::Newer
            && waited >= HISTORY_RETRY_GAP
            && self.history.attempts < HISTORY_RETRY_ROUNDS
        {
            self.send_history_page(HistoryDirection::Newer);
            return;
        }
        // 用户触发的上翻页只发一次；响应丢失时释放 pending，让下一次滚动能重发。
        if waited > HISTORY_STALL_SECS {
            self.history.pending = false;
            self.history.sent_at = None;
        }
    }

    /// 消息流滚到顶部时调用：从当前最老一条向前翻一页历史。返回是否真的发了请求。
    ///
    /// - 防重入：当前页还在路上（`pending`）时直接返回 —— 调用方每帧都会问一次；
    /// - 已经翻到会话开头（`has_more == false`）时不再请求；
    /// - 冷却 [`HISTORY_OLDER_COOLDOWN`]：滚动事件 / 每帧检测都会反复触发，
    ///   没有冷却的话同一页会被连续重发（弱网请求风暴）；
    /// - 切会话时 [App::open_chat] 会重置分页状态，旧会话迟到的响应按 chat id 丢弃。
    ///
    /// 调用方：egui 消息列表（每帧检测 + 滚动补充）。
    /// 只有首屏会由 [App::pump_message_history] 退避重发，这里发出的页只发一次。
    pub(crate) fn request_older_messages(&mut self) -> bool {
        if self.mock || self.selected_chat.is_none() {
            return false;
        }
        if self.history.pending || !self.history.has_more {
            return false;
        }
        let oldest = self
            .messages
            .iter()
            .map(|message| message.id)
            .min()
            .unwrap_or(0);
        if oldest <= 0 {
            // 首屏那页都还没回来：等它自己补，别在这里并发再发一条。
            return false;
        }
        if let Some(at) = self.history.user_request_at {
            if at.elapsed().as_secs_f64() < HISTORY_OLDER_COOLDOWN {
                return false;
            }
        }
        self.history.user_request_at = Some(std::time::Instant::now());
        self.history.anchor = oldest;
        self.history.attempts = 0;
        self.send_history_page(HistoryDirection::Older);
        true
    }

    /// 消息流滚到底部时调用：当前窗口不是最新一页时，向更新的消息补一页。
    ///
    /// 引用跳转会把窗口换成目标附近
    /// 的一页，之后必须能继续往新消息方向翻回末尾，否则底部的消息会“消失”。
    pub(crate) fn request_newer_messages(&mut self) {
        if self.mock || self.selected_chat.is_none() {
            return;
        }
        if self.history.pending || !self.history.has_more_newer {
            return;
        }
        let newest = self
            .messages
            .iter()
            .map(|message| message.id)
            .max()
            .unwrap_or(0);
        if newest <= 0 {
            return;
        }
        self.history.newest = newest;
        self.history.attempts = 0;
        self.send_history_page(HistoryDirection::Newer);
    }

    /// 「显示更多」：拉取完整富消息。
    ///
    /// 当前客户端没有独立 Instant View 页面，响应回来后原位替换气泡里的
    /// `message.blocks`，让完整段落继续在消息流里滚动。
    pub(crate) fn request_full_rich_message(&mut self, message_id: i64) {
        if self.mock || message_id <= 0 {
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        // 每条截断富消息只补一次：同一帧多次绘制 / 反复滚动都不会重复请求。
        if !self.requested_rich_full.insert((chat_id, message_id)) {
            return;
        }
        self.send(
            td::get_full_rich_message(chat_id, message_id)
                .with_extra(&format!("rich_full:{chat_id}:{message_id}")),
        );
    }

    /// `getFullRichMessage` 的返回值：只替换对应气泡的 RichMessage，不动消息列表窗口。
    pub(super) fn on_full_rich_message(&mut self, chat_id: i64, message_id: i64, rich: &Value) {
        if self.selected_chat != Some(chat_id) {
            return;
        }
        let Some(message) = self
            .messages
            .iter_mut()
            .find(|message| message.id == message_id)
        else {
            return;
        };
        let crate::store::message::MessageContent::Rich(current) = &mut message.content else {
            return;
        };
        let full = crate::store::rich::RichMessage::from_json(rich);
        // 空响应（或版本不认识）不动原内容，避免把已经能看的部分清空。
        if full.blocks.is_empty() {
            return;
        }
        message.text = full.plain_text();
        *current = full;
    }

    /// `getRepliedMessage` 的返回值：把被引用消息补到所有引用它的气泡上。
    pub(super) fn on_reply_preview(&mut self, chat_id: i64, target_id: i64, message: &Value) {
        if self.selected_chat != Some(chat_id) {
            return;
        }
        let title = self
            .chat_by_id(chat_id)
            .map(|chat| chat.title.clone())
            .unwrap_or_default();
        let view = message_from_json_with_chat_title(message, &self.users, Some(title.as_str()));
        let mut preview = crate::store::message::reply_preview_from_view(&view);
        // getRepliedMessage 返回的是目标消息本身；出站目标会把它自己的 sender
        // 标成「我」。引用头应显示 origin 的真实作者，这里按 sender id 重新解析。
        preview.sender = self.reply_author_label_for(&view);
        // 回包是不经过 refresh_message_meta 的原始视图：作者强调色 / 底纹按实体表补全，
        // 不能用消息 id 哈希出来的占位色。
        if let Some((accent, background_emoji)) =
            self.accent_meta_for_sender(view.sender_id, view.sender_chat)
        {
            preview.accent = Some(accent);
            preview.background_emoji = background_emoji;
        }
        for item in &mut self.messages {
            if item.reply_to_id != target_id {
                continue;
            }
            // 引用（手选文字）不能被目标消息全文替换，只补发送者 / 缩略图。
            let replace = item
                .reply_to
                .as_ref()
                .is_none_or(|reply| reply.needs_target_content());
            if replace {
                item.reply_to = Some(preview.clone());
            } else if let Some(reply) = item.reply_to.as_mut() {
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
        // TDLib 响应可能落在静态页的最后一帧之后：主动要一帧，引用块立即替换加载态。
        // TODO(egui): background emoji work requests repaint through eframe.
    }

    /// 引用块点击：目标不在已加载消息里时，按消息 id 补一段历史回来。
    ///
    /// 以被引用消息为锚点只取一页（含锚点本身与其后若干条，`offset` 为负表示额外要
    /// 更新的消息），回包整段替换当前窗口，消息流下一帧就能滚到它并高亮。
    /// 路径中间没有加载的消息不会顺手加载；后续真的滚过去时再由上下翻页按页补。
    /// 同一个目标在当前窗口请求在飞期间只请求一次；窗口替换后清空。
    pub(crate) fn load_message_slice(&mut self, message_id: i64) {
        if self.mock || message_id == 0 {
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        if self.messages.iter().any(|message| message.id == message_id) {
            // 已经加载：消息流会直接滚过去，不必再拉。
            return;
        }
        if !self.requested_slices.insert((chat_id, message_id)) {
            return;
        }
        let (from_message_id, offset, limit) = jump_slice_params(message_id);
        // 跳转之前发出的首页（anchor = 0 的最新一页）必须作废：它的回包按 generation
        // 丢弃，否则会和目标窗口合并成「中间缺一段」的列表——跳转后看到的是一堆
        // 不相邻的消息，定位也跟着偏掉。补页自己用新 generation 发。
        self.history.generation = self.history.generation.wrapping_add(1);
        let generation = self.history.generation;
        // 整窗跳转接管：旧的置底 / 未读切片请求与普通分页一起失配。
        self.history.slice_jump = None;
        // 只保留当前目标的去重：之前取消 / 失败的目标不能永久挡路。
        self.requested_slices.clear();
        self.requested_slices.insert((chat_id, message_id));
        self.push_history_request(
            format!("reply_slice:{chat_id}:{generation}:{message_id}"),
            chat_id,
            from_message_id,
            offset,
            limit,
        );
        if std::env::var_os("TD_DEBUG_MSG").is_some() {
            eprintln!(
                "[msg] jump slice chat={chat_id} from={from_message_id} offset={offset} \
                 limit={limit} generation={generation}"
            );
        }
    }

    /// 置底 / 未读边界跳转：整窗替换成目标附近的一页。
    ///
    /// 不在当前窗口里逐页向新加载到末尾（那会把路径上所有页都请求一遍并堆进窗口）；
    /// 只发一条历史请求，拿到目标切片后整段替换当前窗口，中间未加载的部分留空，
    /// 等用户真正滚过去时再由 `request_older_messages` / `request_newer_messages`
    /// 一页一页补回来。
    pub(crate) fn jump_to_bottom(&mut self, visible_max_id: Option<i64>) {
        if self.mock {
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        // 新的置底请求接管：上一段消息跳转 / 置底缓动立即作废，
        // 这一轮重新从当前偏移按缓动滑到底部。
        self.message_detail.jump_state.scroll_motion = None;
        self.message_detail.jump_state.bottom_scroll_settled = false;
        // 已经在会话末尾：只负责把视口贴到底，不发历史请求。
        if !self.history.has_more_newer {
            if self.message_detail.jump_state.target.take().is_some()
                || self.history.slice_jump.take().is_some()
            {
                self.history.generation = self.history.generation.wrapping_add(1);
                self.history.pending = false;
                self.history.attempts = 0;
                self.history.sent_at = None;
                self.requested_slices.clear();
            }
            self.message_detail.initial_pending = false;
            self.message_detail.initial_position = None;
            self.message_detail.pending_unread = false;
            self.message_detail.jump_target_since = None;
            self.message_detail.force_bottom = true;
            self.message_detail.force_bottom_at = None;
            self.message_detail.force_bottom_settle = 0;
            self.message_detail.bottom_content_height = 0.0;
            return;
        }
        let unread = self.chats.get(chat_id).map(|item| item.unread).unwrap_or(0);
        let last_read = self.chats.last_read_inbox_message_id(chat_id).unwrap_or(0);
        let last_message = self
            .chats
            .get(chat_id)
            .map(|item| item.last_message_id)
            .unwrap_or(0);
        let ids: Vec<i64> = self.messages.iter().map(|message| message.id).collect();
        let kind = bottom_jump_kind(&ids, visible_max_id, unread, last_read, last_message);
        let anchor_id = match kind {
            SliceJumpKind::Unread => last_read,
            SliceJumpKind::Latest => 0,
        };
        self.start_slice_jump(kind, chat_id, anchor_id);
    }

    /// 发起一次整窗替换切片请求；旧 generation / 旧 attempt 的回包全部丢弃。
    fn start_slice_jump(&mut self, kind: SliceJumpKind, chat_id: i64, anchor_id: i64) {
        self.message_detail.jump_state.target = None;
        self.message_detail.jump_state.clear_unread();
        self.message_detail.jump_state.scroll_motion = None;
        self.message_detail.jump_state.bottom_scroll_settled = false;
        self.message_detail.initial_pending = false;
        self.message_detail.initial_position = None;
        self.message_detail.pending_unread = kind == SliceJumpKind::Unread;
        self.message_detail.jump_target_since = if kind == SliceJumpKind::Unread {
            Some(self.clock)
        } else {
            None
        };
        // 置底先把旧窗口滚到底给即时反馈；未读边界切过去后由目标定位接管。
        self.message_detail.force_bottom = kind == SliceJumpKind::Latest;
        self.message_detail.force_bottom_at = None;
        self.message_detail.force_bottom_settle = 0;
        self.message_detail.bottom_content_height = 0.0;
        self.message_detail.at_bottom = false;
        self.history.generation = self.history.generation.wrapping_add(1);
        self.history.pending = false;
        self.history.attempts = 0;
        self.history.stalls = 0;
        self.history.sent_at = None;
        self.requested_slices.clear();
        self.history.attempt_id = self.history.attempt_id.wrapping_add(1);
        let attempt = self.history.attempt_id;
        let generation = self.history.generation;
        self.history.slice_jump = Some(SliceJump {
            kind,
            attempt_id: attempt,
            anchor_id,
            sent_at: std::time::Instant::now(),
        });
        let flag = match kind {
            SliceJumpKind::Latest => "l",
            SliceJumpKind::Unread => "u",
        };
        let key = format!("slice_jump:{chat_id}:{generation}:{flag}:{attempt}");
        let (from, offset) = match kind {
            // from=0 是 TDLib 的「从最新一条开始」；offset 0 取最新一页。
            SliceJumpKind::Latest => (0, 0),
            // 未读边界以 last_read 为锚点取一页（含其后的新消息），再定位第一条未读。
            SliceJumpKind::Unread => (anchor_id, -(HISTORY_PAGE_LIMIT / 2)),
        };
        self.push_history_request(key, chat_id, from, offset, HISTORY_PAGE_LIMIT);
        if std::env::var_os("TD_DEBUG_MSG").is_some() {
            eprintln!(
                "[jump] slice request chat={chat_id} kind={kind:?} anchor={anchor_id} \
                 from={from} offset={offset} generation={generation} attempt={attempt}"
            );
        }
    }

    /// 引用跳转补页的响应：整段替换当前消息窗口。
    ///
    /// 不能 merge 进旧列表：跳转目标可能在当前窗口之外很远，直接合并会留下
    /// 「旧窗口 + 目标窗口」两段不相邻的消息，中间那段看起来就像消息消失了。
    /// 替换后把分页游标指向新窗口两端，滚动时会继续向旧 / 新方向补齐。
    pub(super) fn replace_with_message_slice(&mut self, mut views: Vec<MessageView>) {
        views.sort_by_key(|message| message.id);
        views.dedup_by_key(|message| message.id);
        // 还在等跳转目标：补回来的页里必须含目标。不含（消息被删除 / 无权限看 /
        // TDLib 给了别的窗口）时不能假装跳转成功，要按 V3 给出可见错误。
        let pending_target = self.message_detail.jump_state.target;
        let target_missing =
            pending_target.is_some_and(|id| !views.iter().any(|message| message.id == id));
        if target_missing {
            if let Some(target) = pending_target {
                self.message_detail.jump_state.cancel();
                self.message_detail.jump_target_since = None;
                if let Some(chat_id) = self.selected_chat {
                    self.requested_slices.remove(&(chat_id, target));
                }
                eprintln!(
                    "[jump] 补页没带回目标消息 {target}（已删除 / 无权限），回包 {} 条",
                    views.len()
                );
                crate::ui::components::toast::error(crate::i18n::tr_own(
                    "无法定位该消息，可能已被删除",
                ));
            }
        }
        if views.is_empty() {
            if pending_target.is_some() {
                // 整页为空：回落到最新一页。跳转失败也要能看消息，不能把会话留在空白。
                self.history.anchor = 0;
                self.history.pending = false;
                self.send_history_page(HistoryDirection::Older);
            } else {
                eprintln!("[msg] 补页为空且没有待跳转目标，保持当前窗口");
            }
            return;
        }
        let oldest = views.first().map(|message| message.id).unwrap_or(0);
        let newest = views.last().map(|message| message.id).unwrap_or(0);
        let last_message_id = self
            .selected_chat
            .and_then(|chat_id| self.chats.get(chat_id))
            .map(|chat| chat.last_message_id)
            .unwrap_or(0);
        // 切片最后一条已经是会话最后一条时，新方向就已到末尾；否则保留
        // `has_more_newer`，等用户真正滚到底再按页补。
        // 会话快照未知（last_message_id = 0）时保守地当作还有更新消息。
        let reaches_end = last_message_id > 0 && newest >= last_message_id;
        self.messages = views;
        self.messages_loaded = true;
        self.history = HistoryPaging {
            anchor: oldest,
            has_more: true,
            newest,
            has_more_newer: !reaches_end,
            direction: HistoryDirection::Older,
            pending: false,
            attempts: 0,
            stalls: 0,
            user_request_at: None,
            sent_at: None,
            attempt_id: self.history.attempt_id,
            generation: self.history.generation,
            fill_pages: 0,
            slice_jump: None,
        };
        // 新窗口已经落地：上一轮的目标请求（包括已取消 / 已失败的目标）不再挡路。
        self.requested_slices.clear();
        // 窗口整体换过：消息 id 集合变了，元信息缓存清掉，下一帧重算一轮。
        self.resolved_meta_ids.clear();
        self.mark_message_meta_dirty();
    }

    /// 整窗切片跳转（置底 / 未读边界）的回包处理。
    ///
    /// - `Latest`：整窗替换成最新一页，贴到底；中间页一条都不请求。
    /// - `Unread`：整窗替换成未读边界附近一页，交给 `pending_unread` →
    ///   `unread_marker` 在下一帧定位第一条未读。
    pub(super) fn on_slice_jump_response(
        &mut self,
        kind: SliceJumpKind,
        anchor_id: i64,
        mut views: Vec<MessageView>,
    ) {
        // 整窗换过：旧窗口的缓动偏移已无意义，交给新窗口重新起一段。
        self.message_detail.jump_state.scroll_motion = None;
        self.message_detail.jump_state.bottom_scroll_settled = false;
        views.sort_by_key(|message| message.id);
        views.dedup_by_key(|message| message.id);
        if views.is_empty() {
            self.message_detail.pending_unread = false;
            self.message_detail.jump_target_since = None;
            self.message_detail.force_bottom = false;
            if kind == SliceJumpKind::Latest {
                // 会话确实没有消息：清掉旧窗口并落定为空会话。
                self.messages.clear();
                self.messages_loaded = true;
                self.history = HistoryPaging {
                    generation: self.history.generation,
                    attempt_id: self.history.attempt_id,
                    ..HistoryPaging::default()
                };
                self.message_detail.at_bottom = true;
                self.resolved_meta_ids.clear();
                self.mark_message_meta_dirty();
                self.requested_slices.clear();
            } else {
                eprintln!("[jump] unread slice empty (last_read={anchor_id})");
                crate::ui::components::toast::warning(crate::i18n::tr_own("未能定位到消息"));
            }
            return;
        }
        // 未读边界切片里没有比 last_read 更新的消息（边界已失效 / 消息被删）：
        // 退回最新一页，仍然只发一条请求，不能卡在“等未读定位”。
        if kind == SliceJumpKind::Unread
            && anchor_id > 0
            && !views.iter().any(|message| message.id > anchor_id)
        {
            eprintln!("[jump] unread boundary {anchor_id} not in slice; fallback to latest");
            if let Some(chat_id) = self.selected_chat {
                self.start_slice_jump(SliceJumpKind::Latest, chat_id, 0);
            }
            return;
        }
        self.replace_with_message_slice(views);
        self.message_detail.initial_pending = false;
        self.message_detail.initial_position = None;
        self.message_detail.jump_state.target = None;
        self.message_detail.jump_state.scroll_motion = None;
        self.message_detail.jump_state.bottom_scroll_settled = false;
        match kind {
            SliceJumpKind::Latest => {
                // from=0 拿到的就是最新一页；会话快照缺 last_message_id 时也不能
                // 误留 has_more_newer=true（否则贴底后会多打一页空的新方向请求）。
                if self
                    .selected_chat
                    .and_then(|chat_id| self.chats.get(chat_id))
                    .map(|chat| chat.last_message_id)
                    .unwrap_or(0)
                    <= 0
                {
                    self.history.has_more_newer = false;
                }
                self.message_detail.force_bottom = true;
                self.message_detail.force_bottom_at = None;
                self.message_detail.force_bottom_settle = 0;
                self.message_detail.bottom_content_height = 0.0;
                self.message_detail.pending_unread = false;
                self.message_detail.jump_state.clear_unread();
                self.message_detail.jump_target_since = None;
                // 贴到底后由下一次布局按末尾对齐，不改历史游标方向。
                self.history.direction = HistoryDirection::Older;
            }
            SliceJumpKind::Unread => {
                // 借 force_bottom 关掉滚动的逐帧动画：切片已经换窗，旧的滚动偏移
                // 可能还停在上一窗口的底部；这里要立刻把目标行按顶部对齐（target
                // 存在时 message_view 走目标分支，不会真滚到底），避免动画期间
                // stick_to_bottom 把视口又拽到底。目标画到后 ui_messages 会清掉它。
                self.message_detail.force_bottom = true;
                self.message_detail.force_bottom_at = None;
                self.message_detail.force_bottom_settle = 0;
                self.message_detail.bottom_content_height = 0.0;
                self.message_detail.pending_unread = true;
                self.message_detail.jump_state.clear_unread();
                self.message_detail.jump_target_since = Some(self.clock);
                self.message_detail.at_bottom = false;
                self.history.direction = HistoryDirection::Older;
            }
        }
        if std::env::var_os("TD_DEBUG_MSG").is_some() {
            eprintln!(
                "[jump] slice landed kind={kind:?} len={} anchor={}",
                self.messages.len(),
                self.messages.first().map(|message| message.id).unwrap_or(0)
            );
        }
    }

    pub(super) fn request_user(&mut self, id: i64, _extra: &str) {
        if self.users.contains_key(&id) || !self.requested_message_users.insert(id) {
            return;
        }
        // 消息发送者资料走队列（Normal）：一屏消息可能牵出几十个 getUser，
        // 由调度器按优先级 + 每帧预算发送，key 相同不会重复发。
        self.queue
            .push(format!("getUser:{id}"), Priority::Normal, td::get_user(id));
    }

    /// 会话列表元信息补全：每帧一次，列表版本没变就整轮跳过。
    ///
    /// TDLib 的 chat 对象不带认证 / 会员 / emoji 状态 / 论坛 / 频道私信这些字段：
    /// - 私聊：getUser 才有蓝 V、机构认证 emoji、Premium 星标、自定义 emoji 状态；
    /// - 超级群 / 频道：getSupergroup 才有认证、is_forum、is_direct_messages_group。
    ///
    /// 在渲染列表时对每个会话 ensureUser / ensureSupergroup（带缓存去重）
    /// 这里按同一口径在列表变化后排队一次；回包由 chats.apply_user /
    /// sync_chat_supergroup 落到会话行。
    pub(super) fn chat_meta_bootstrap(&mut self) {
        if self.mock {
            return;
        }
        let revision = self.chats.revision();
        if revision == self.chat_meta_revision {
            return;
        }
        self.chat_meta_revision = revision;
        let mut supergroup_ids: Vec<i64> = Vec::new();
        let mut user_ids: Vec<i64> = Vec::new();
        {
            let users = &self.users;
            self.chats.for_each_ordered(|item| {
                if let Some(supergroup_id) = item.supergroup_id {
                    // 已回填过的行不再处理；会话重新插入时标记会跟着重置。
                    if !item.supergroup_meta_applied && !supergroup_ids.contains(&supergroup_id) {
                        supergroup_ids.push(supergroup_id);
                    }
                }
                if let Some(user_id) = item.user_id {
                    if user_id != 0 && !users.contains_key(&user_id) && !user_ids.contains(&user_id)
                    {
                        user_ids.push(user_id);
                    }
                }
            });
        }
        for supergroup_id in supergroup_ids {
            if self.membership.supergroup(supergroup_id).is_some() {
                // 缓存已有（之前打开过资料页 / 话题面板）：立即回填，回填会打上行标记。
                self.sync_chat_supergroup(supergroup_id);
            } else if self.requested_chat_supergroups.insert(supergroup_id) {
                self.queue.push(
                    format!("chat_meta_supergroup:{supergroup_id}"),
                    Priority::Low,
                    td::get_supergroup(supergroup_id),
                );
            }
        }
        for user_id in user_ids {
            if self.requested_chat_users.insert(user_id) {
                self.queue.push(
                    format!("getUser:{user_id}"),
                    Priority::Normal,
                    td::get_user(user_id),
                );
            }
        }
    }

    /// 把 membership 缓存里的超级群信息回填到会话行（认证 / 论坛 / 频道私信标）。
    pub(super) fn sync_chat_supergroup(&mut self, supergroup_id: i64) {
        let Some(info) = self.membership.supergroup(supergroup_id).cloned() else {
            return;
        };
        self.chats.apply_supergroup(supergroup_id, &info);
    }

    /// 发送者是频道 / 群组身份时，按会话 id 拉一次标题与头像。
    pub(super) fn request_sender_chat(&mut self, id: i64) {
        if id == 0 || self.chats.get(id).is_some() || !self.requested_message_chats.insert(id) {
            return;
        }
        self.queue
            .push(format!("getChat:{id}"), Priority::Normal, td::get_chat(id));
    }

    /// 用 users / chats 表补全群组消息的发送者名、头像与频道身份。
    ///
    /// updateUser / updateNewChat 通常晚于 getChatHistory 到达；群内以频道身份
    /// 标脏：消息窗口新增 / 替换过，等下一帧统一补发送者名与引用预览。
    ///
    /// 给整张 users 表建一份名字/头像快照再逐条 clone，`resolve_message_meta` 又给整表
    /// 每条消息 clone 一份 ReplyPreview。现在只标脏，帧内最多补一次。
    pub(super) fn mark_message_meta_dirty(&mut self) {
        self.messages_meta_dirty = true;
    }

    /// users / chats 实体表变了（资料、会话标题/头像更新）：整表重新解析元信息。
    ///
    /// 为 updateUser / getChat / updateNewChat 等调用点保留这个入口；语义是
    /// 「标脏 + 提升实体版本，下一帧最多重算一次」。
    pub(super) fn rebuild_message_senders(&mut self) {
        self.entity_generation = self.entity_generation.wrapping_add(1);
        self.messages_meta_dirty = true;
        if let Some(thread) = self.thread.as_mut() {
            thread.meta_dirty = true;
        }
    }

    /// 回应的头像行：把 users 表里的名字 / 配色补进当前消息与评论线程。
    ///
    /// `updateMessageInteractionInfo` 是别人点了回应之后才到的：那时回应者往往还
    /// 没在实体表里，`reactions_from_json` 只能留空（界面画空心环）。等 getUser
    /// 回来、或焦点回到消息区时在这里补一次——成本是「有回应的消息数 × 最近 3 个
    /// 回应者」，且只改有变化的字段，不触发整表重排。
    pub(super) fn refresh_reaction_senders(&mut self) {
        // 频道 / 群组身份的回应者用负 chat id；先把要查的实体收齐，再一次建快照。
        let mut chat_ids: HashSet<i64> = HashSet::new();
        collect_reaction_chat_ids(
            self.messages
                .iter()
                .flat_map(|message| message.reactions.iter()),
            &mut chat_ids,
        );
        collect_reaction_chat_ids(
            self.pinned
                .messages
                .iter()
                .flat_map(|message| message.reactions.iter()),
            &mut chat_ids,
        );
        if let Some(latest) = self.pinned.latest.as_ref() {
            collect_reaction_chat_ids(latest.reactions.iter(), &mut chat_ids);
        }
        if let Some(thread) = self.thread.as_ref() {
            collect_reaction_chat_ids(thread.root.reactions.iter(), &mut chat_ids);
            collect_reaction_chat_ids(
                thread
                    .comments
                    .iter()
                    .flat_map(|message| message.reactions.iter()),
                &mut chat_ids,
            );
        }
        // 回应者频道 / 群组不在会话表时补拉一次；getChat 回来会标脏并再补。
        let missing_chats: Vec<i64> = chat_ids
            .iter()
            .copied()
            .filter(|id| {
                self.chats.get(*id).is_none()
                    && !self.archived_chats.iter().any(|chat| chat.id == *id)
            })
            .collect();
        for id in missing_chats {
            self.request_sender_chat(id);
        }
        let chat_meta: HashMap<i64, crate::store::message::ReactionChatInfo> = chat_ids
            .iter()
            .filter_map(|id| {
                self.chats
                    .get(*id)
                    .or_else(|| self.archived_chats.iter().find(|chat| chat.id == *id))
                    .map(|chat| {
                        (
                            *id,
                            crate::store::message::ReactionChatInfo {
                                title: chat.title.clone(),
                                photo: chat.photo.clone(),
                                accent: chat.accent,
                            },
                        )
                    })
            })
            .collect();
        // 借用区分：只读 users / chat_meta，只写消息列表，互不重叠。
        let users = &self.users;
        let chats = &chat_meta;
        for message in &mut self.messages {
            crate::store::message::attach_reaction_senders_with_chats(
                &mut message.reactions,
                users,
                chats,
            );
        }
        for message in &mut self.pinned.messages {
            crate::store::message::attach_reaction_senders_with_chats(
                &mut message.reactions,
                users,
                chats,
            );
        }
        if let Some(latest) = self.pinned.latest.as_mut() {
            crate::store::message::attach_reaction_senders_with_chats(
                &mut latest.reactions,
                users,
                chats,
            );
        }
        if let Some(thread) = self.thread.as_mut() {
            crate::store::message::attach_reaction_senders_with_chats(
                &mut thread.root.reactions,
                users,
                chats,
            );
            for comment in &mut thread.comments {
                crate::store::message::attach_reaction_senders_with_chats(
                    &mut comment.reactions,
                    users,
                    chats,
                );
            }
        }
    }

    /// 自己发的消息的「已读」双勾：按 TDLib 的 `last_read_outbox_message_id` 刷新。
    ///
    /// `msg.is_outgoing && !msg.sending_state && msg.id <= chat.last_read_outbox_message_id`。
    /// TDLib 的 message 构造器没有 `is_read` 字段（`assets/td_api.tl` 里 grep 不到），
    pub(super) fn refresh_outbox_read_state(&mut self) {
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        let Some(boundary) = self.chats.last_read_outbox_message_id(chat_id) else {
            return;
        };
        for message in &mut self.messages {
            if message.outgoing && message.sending == crate::store::message::SendingState::Sent {
                message.read = message.id > 0 && message.id <= boundary;
            }
        }
        // 置顶栏是同一批消息的另一份快照。
        for message in self
            .pinned
            .messages
            .iter_mut()
            .chain(self.pinned.latest.iter_mut())
        {
            if message.outgoing && message.sending == crate::store::message::SendingState::Sent {
                message.read = message.id > 0 && message.id <= boundary;
            }
        }
    }

    /// 每帧最多一次的增量补全：发送者名/头像 + 引用预览 + 转发来源。
    ///
    /// 消息本身不存解析结果，需要时按 id 查 ClientService 的缓存。
    /// 这里用 `resolved_meta_ids` 记录已解析过的消息：正常只处理新消息，users/chats 变了
    /// 才整表重解析；整表重解析也只给「消息里真正出现的 sender / chat」建小快照，
    pub(super) fn refresh_message_meta(&mut self) {
        if !self.messages_meta_dirty {
            return;
        }
        self.messages_meta_dirty = false;
        let selected_kind = self
            .selected_chat
            .and_then(|id| self.chats.get(id))
            .map(|chat| chat.kind);
        let selected_chat_id = self.selected_chat.unwrap_or(0);
        if self.messages.is_empty() {
            self.resolved_meta_ids.clear();
            return;
        }
        let full = self.entity_generation != self.meta_generation;
        if std::env::var_os("TD_HISTORY_TRACE").is_some() {
            eprintln!(
                "[meta] full={} msgs={} resolved={}",
                full,
                self.messages.len(),
                self.resolved_meta_ids.len()
            );
        }
        if full {
            self.meta_generation = self.entity_generation;
            self.resolved_meta_ids.clear();
        }
        // 这一轮要处理的消息：正常只处理新消息；实体表变了才整表重来。
        let pending = |resolved: &HashSet<i64>, message: &MessageView| {
            full || !resolved.contains(&message.id)
        };
        // 只为「这一轮消息里真正出现的」引用目标 / 发送者建快照。
        let mut reply_targets: HashSet<i64> = HashSet::new();
        let mut sender_users: HashSet<i64> = HashSet::new();
        let mut sender_chats: HashSet<i64> = HashSet::new();
        // 回应里的自定义 emoji：药丸图标是本端画的，没缓存就先排队下载。
        let mut reaction_custom_emojis: Vec<i64> = Vec::new();
        // 「为此聊天设置了新壁纸」卡片的按钮要读对方 `userFullInfo.set_chat_background`，
        // 而这个位只随 full info 一起下发。打开私聊时补一次（同一用户只请求一次），
        // 否则缓存里永远是新用户默认的 `true`，按钮会一直显示「移除」。
        self.request_wallpaper_peer_full();
        // 收藏夹（ChatKind::Saved）里转发的消息：头像 / 署名走转发来源，而不是
        // 消息自己的 sender_id（TDLib 把转发者记成发送者，也就是「我」）。
        // IsSaved 时按 origin 取头像。
        let saved_forward = self
            .selected_chat
            .and_then(|id| self.chats.get(id))
            .is_some_and(|chat| chat.kind == ChatKind::Saved);
        for message in &self.messages {
            if !pending(&self.resolved_meta_ids, message) {
                continue;
            }
            // 回应头像行要显示回应者的名字 / 配色：回应者往往第一次见面，
            // users 表晚于消息到达，这里和发送者一起补拉。
            for reaction in &message.reactions {
                reaction_custom_emojis.extend(reaction.custom_emoji_id);
                for id in reaction.recent_senders.iter().copied().filter(|id| *id > 0) {
                    if !self.users.contains_key(&id) {
                        sender_users.insert(id);
                    }
                }
            }
            if message.reply_to_id != 0 {
                reply_targets.insert(message.reply_to_id);
            }
            // 名片卡的头像 / 强调色 / 底纹来自卡片指向的用户，不是发送者；
            // 目标用户还没缓存时和发送者一起请求，实体到位后整表重解析再补。
            if let crate::store::message::MessageContent::Contact(contact) = &message.content {
                if contact.user_id > 0 {
                    sender_users.insert(contact.user_id);
                }
            }
            // 名称行附加后缀 / 转发来源头像所需实体，无论消息是否出站 / 在收藏夹里。
            if message.via_bot_user_id > 0 {
                sender_users.insert(message.via_bot_user_id);
            }
            if message.guest_bot_caller_id > 0 {
                sender_users.insert(message.guest_bot_caller_id);
            } else if message.guest_bot_caller_id < 0 {
                sender_chats.insert(message.guest_bot_caller_id);
            }
            if message.forward.is_some() {
                if message.forward_user_id > 0 {
                    sender_users.insert(message.forward_user_id);
                } else if message.forward_chat_id != 0 {
                    sender_chats.insert(message.forward_chat_id);
                }
            }
            if saved_forward && message.forward.is_some() {
                if message.forward_user_id > 0 {
                    sender_users.insert(message.forward_user_id);
                } else if message.forward_chat_id != 0 {
                    sender_chats.insert(message.forward_chat_id);
                }
                continue;
            }
            if !message.outgoing {
                if message.sender_chat {
                    sender_chats.insert(message.sender_id);
                } else {
                    sender_users.insert(message.sender_id);
                }
            }
        }
        let mut previews: HashMap<i64, crate::store::message::ReplyPreview> =
            HashMap::with_capacity(reply_targets.len());
        for message in &self.messages {
            if reply_targets.contains(&message.id) {
                let mut preview = crate::store::message::reply_preview_from_view(message);
                // 本地消息视图的出站 sender 固定为「我」，不能直接写进引用头；
                // 按 origin 对应的 sender id 查 users / chats，拿真实作者名。
                preview.sender = self.reply_author_label_for(message);
                // 解析时 `accent` 只是占位值、`background_emoji` 也尚未回填；
                // 目标作者在实体表里时以对端元信息为准（收藏夹转发取原作者）。
                let (sender_id, sender_chat) = if saved_forward && message.forward.is_some() {
                    if message.forward_user_id > 0 {
                        (message.forward_user_id, false)
                    } else {
                        (message.forward_chat_id, true)
                    }
                } else {
                    (message.sender_id, message.sender_chat)
                };
                if let Some((accent, background_emoji)) =
                    self.accent_meta_for_sender(sender_id, sender_chat)
                {
                    preview.accent = Some(accent);
                    preview.background_emoji = background_emoji;
                }
                previews.insert(message.id, preview);
            }
        }
        // 原始回复预览只带 origin 的 sender id，没有强调色 / 底纹；先按实体表准备好，
        // 任何分支（普通回复、手选引用、自动引文）都能补缺。
        let reply_peer_meta: HashMap<i64, (u8, Option<i64>)> = self
            .messages
            .iter()
            .filter_map(|message| message.reply_to.as_ref())
            .map(|reply| reply.sender_id)
            .filter(|sender_id| *sender_id != 0)
            .filter_map(|sender_id| {
                self.reply_peer_accent_meta(sender_id)
                    .map(|meta| (sender_id, meta))
            })
            .collect();
        let user_meta: HashMap<i64, (String, Option<AvatarPhoto>, bool, u8, Option<i64>)> =
            sender_users
                .iter()
                .filter_map(|id| {
                    self.users.get(id).map(|user| {
                        (
                            *id,
                            (
                                user.display(),
                                user.photo.clone(),
                                user.deleted,
                                user.accent,
                                user.background_emoji,
                            ),
                        )
                    })
                })
                .collect();
        let mut chat_meta: HashMap<i64, (String, Option<AvatarPhoto>, u8, Option<i64>)> =
            HashMap::new();
        for id in &sender_chats {
            let chat = self
                .chats
                .get(*id)
                .or_else(|| self.archived_chats.iter().find(|chat| chat.id == *id));
            if let Some(chat) = chat {
                chat_meta.insert(
                    *id,
                    (
                        chat.title.clone(),
                        chat.photo.clone(),
                        chat.accent,
                        chat.background_emoji,
                    ),
                );
            }
        }
        let mut missing_users: Vec<i64> = Vec::new();
        let mut missing_chats: Vec<i64> = Vec::new();
        let mut missing_replies: Vec<(i64, i64)> = Vec::new();
        let member_tags = self.selected_chat.and_then(|id| self.member_tags.get(id));
        for message in &mut self.messages {
            if !pending(&self.resolved_meta_ids, message) {
                continue;
            }
            self.resolved_meta_ids.insert(message.id);
            if saved_forward && message.forward.is_some() {
                // 收藏夹里的转发：头像 / 名字用来源实体。用户来源走 users 表，
                // 频道 / 群组来源走 chats 表；缺实体就标脏等下一次请求回来。
                let mut resolved = false;
                if message.forward_user_id > 0 {
                    if let Some((name, photo, deleted, accent, background_emoji)) =
                        user_meta.get(&message.forward_user_id)
                    {
                        message.sender = name.clone();
                        message.sender_photo = photo.clone();
                        message.sender_deleted = *deleted;
                        message.sender_id = message.forward_user_id;
                        message.accent = *accent;
                        message.background_emoji = *background_emoji;
                        resolved = true;
                    } else if !missing_users.contains(&message.forward_user_id) {
                        missing_users.push(message.forward_user_id);
                    }
                } else if message.forward_chat_id != 0 {
                    if let Some((name, photo, accent, background_emoji)) =
                        chat_meta.get(&message.forward_chat_id)
                    {
                        message.sender = name.clone();
                        message.sender_photo = photo.clone();
                        message.sender_deleted = false;
                        message.sender_id = message.forward_chat_id;
                        message.accent = *accent;
                        message.background_emoji = *background_emoji;
                        resolved = true;
                    } else if !missing_chats.contains(&message.forward_chat_id) {
                        missing_chats.push(message.forward_chat_id);
                    }
                }
                if !resolved && message.outgoing {
                    // 什么都拿不到时保留原始发送者，不显示空白头像。
                    message.sender = "我".to_owned();
                    message.sender_photo = None;
                }
            } else if message.outgoing {
                message.sender = "我".to_owned();
                message.sender_photo = None;
                message.sender_deleted = false;
            } else if message.sender_chat {
                message.sender_deleted = false;
                if let Some((name, photo, accent, background_emoji)) =
                    chat_meta.get(&message.sender_id)
                {
                    message.sender = name.clone();
                    message.sender_photo = photo.clone();
                    message.accent = *accent;
                    message.background_emoji = *background_emoji;
                } else if !message.channel_post && !missing_chats.contains(&message.sender_id) {
                    missing_chats.push(message.sender_id);
                }
            } else if let Some((name, photo, deleted, accent, background_emoji)) =
                user_meta.get(&message.sender_id)
            {
                message.sender = name.clone();
                message.sender_photo = photo.clone();
                message.sender_deleted = *deleted;
                message.accent = *accent;
                message.background_emoji = *background_emoji;
            } else if message.sender_id > 0 && !missing_users.contains(&message.sender_id) {
                missing_users.push(message.sender_id);
            }
            // 名片卡指向的联系人：头像 / 强调色 / 底纹取目标用户，不取发送者。
            if let crate::store::message::MessageContent::Contact(contact) = &mut message.content {
                if contact.user_id > 0 {
                    if let Some((_name, photo, deleted, accent, background_emoji)) =
                        user_meta.get(&contact.user_id)
                    {
                        contact.deleted = *deleted;
                        contact.photo = photo.clone();
                        contact.accent = Some(*accent);
                        contact.background_emoji = *background_emoji;
                    } else if !missing_users.contains(&contact.user_id) {
                        missing_users.push(contact.user_id);
                    }
                }
            }
            // 名称行后缀：via bot 显示「通过 @bot」，guest bot 调用者显示「给 调用者」。
            message.via_bot_username = if message.via_bot_user_id > 0 {
                if let Some(user) = self.users.get(&message.via_bot_user_id) {
                    user.username
                        .as_deref()
                        .map(|name| name.trim().trim_start_matches('@').to_owned())
                        .filter(|name| !name.is_empty())
                } else {
                    if !missing_users.contains(&message.via_bot_user_id) {
                        missing_users.push(message.via_bot_user_id);
                    }
                    None
                }
            } else {
                None
            };
            message.guest_bot_caller = match message.guest_bot_caller_id {
                id if id > 0 => match self.users.get(&id) {
                    Some(user) => Some(user.display()),
                    None => {
                        if !missing_users.contains(&id) {
                            missing_users.push(id);
                        }
                        None
                    }
                },
                id if id < 0 => match self
                    .chats
                    .get(id)
                    .or_else(|| self.archived_chats.iter().find(|chat| chat.id == id))
                {
                    Some(chat) => Some(chat.title.clone()),
                    None => {
                        if !missing_chats.contains(&id) {
                            missing_chats.push(id);
                        }
                        None
                    }
                },
                _ => None,
            };
            if let Some(kind) = selected_kind {
                super::member_tags::apply_member_tag(message, selected_chat_id, kind, member_tags);
            } else {
                message.member_tag = None;
            }
            // 引用预览：目标在已加载消息里就换成完整预览，否则保留加载态并补拉一次。
            let reply_target = message.reply_to_id;
            let quoted = previews.get(&reply_target);
            // 手选引用自带正文，不需要补拉目标消息（也不会被全文顶掉）。
            let unresolved = message
                .reply_to
                .as_ref()
                .is_none_or(|reply| reply.needs_target_content());
            if unresolved {
                if let Some(preview) = quoted {
                    message.reply_to = Some(preview.clone());
                } else if reply_target != 0 {
                    if message.reply_to.is_none() {
                        message.reply_to = Some(crate::store::message::ReplyPreview {
                            loading: true,
                            ..Default::default()
                        });
                    }
                    missing_replies.push((reply_target, message.id));
                }
            } else if let Some(reply) = message.reply_to.as_mut() {
                if reply.sender.is_empty() {
                    if let Some(preview) = quoted {
                        reply.sender = preview.sender.clone();
                        reply.sender_id = preview.sender_id;
                    } else if reply.sender_id != 0 {
                        if let Some(chat) = self.chats.get(reply.sender_id) {
                            reply.sender = chat.title.clone();
                        } else if let Some(user) = self.users.get(&reply.sender_id) {
                            reply.sender = user.display();
                        }
                    }
                }
                if reply.photo.is_none() {
                    if let Some(preview) = quoted {
                        reply.photo = preview.photo.clone();
                    }
                }
                // 已有正文的预览（手选引用 / 自动摘录）不会被目标整条替换，但颜色和
                // 底纹仍要补齐：目标在窗口里就取目标预览，否则看 origin 的 sender id。
                if reply.accent.is_none() {
                    reply.accent = quoted.and_then(|preview| preview.accent);
                }
                if reply.background_emoji.is_none() {
                    reply.background_emoji = quoted.and_then(|preview| preview.background_emoji);
                }
            }
            if let Some(reply) = message.reply_to.as_mut() {
                if let Some((accent, background_emoji)) = reply_peer_meta.get(&reply.sender_id) {
                    if reply.accent.is_none() {
                        reply.accent = Some(*accent);
                    }
                    if reply.background_emoji.is_none() {
                        reply.background_emoji = *background_emoji;
                    }
                }
            }
            // 转发来源：频道/群组来源按会话标题补，补不到就等下一轮（实体变了会整表重来）。
            if let Some(forward) = message.forward.as_mut() {
                let mut resolved = false;
                if message.forward_user_id > 0 {
                    if let Some((name, photo, deleted, accent, _background_emoji)) =
                        user_meta.get(&message.forward_user_id)
                    {
                        if forward.from.trim().is_empty() {
                            forward.from = name.clone();
                        }
                        forward.photo = photo.clone();
                        forward.deleted = *deleted;
                        forward.accent = *accent;
                        resolved = true;
                    } else if !missing_users.contains(&message.forward_user_id) {
                        missing_users.push(message.forward_user_id);
                    }
                } else if message.forward_chat_id != 0 {
                    if let Some((name, photo, accent, _background_emoji)) =
                        chat_meta.get(&message.forward_chat_id)
                    {
                        if forward.from.trim().is_empty() {
                            forward.from = name.clone();
                        }
                        forward.photo = photo.clone();
                        forward.deleted = false;
                        forward.accent = *accent;
                        resolved = true;
                    } else if !missing_chats.contains(&message.forward_chat_id) {
                        missing_chats.push(message.forward_chat_id);
                    }
                }
                if !resolved && forward.from.trim().is_empty() {
                    forward.from = "未知来源".to_owned();
                }
            }
        }
        for id in missing_users {
            self.request_user(id, "message_user");
        }
        for id in missing_chats {
            self.request_sender_chat(id);
        }
        if !reaction_custom_emojis.is_empty() {
            self.ensure_custom_emojis(reaction_custom_emojis);
        }
        // 回应者的名字 / 配色可能刚随这一轮的 getUser 到位：补进回应头像行。
        self.refresh_reaction_senders();
        if let Some(chat_id) = self.selected_chat {
            for (target_id, requester_id) in missing_replies {
                if !self.requested_replies.insert((chat_id, target_id)) {
                    continue;
                }
                self.queue.push(
                    format!("reply_preview:{chat_id}:{target_id}"),
                    Priority::Normal,
                    td::get_replied_message(chat_id, requester_id),
                );
            }
        }
        // 截断的富消息（`is_full == false`）：进消息流就补拉一次全文，用户滚动时
        // 完整内容已经在原位替换好，不需要像 那样先显示「显示更多」。
        let truncated: Vec<i64> = self
            .messages
            .iter()
            .filter(|message| {
                matches!(
                    &message.content,
                    crate::store::message::MessageContent::Rich(rich) if !rich.is_full
                )
            })
            .map(|message| message.id)
            .collect();
        for message_id in truncated {
            self.request_full_rich_message(message_id);
        }
        // 清单类服务消息的兄弟消息解析：清单内容随勾选变化，每次扫描都重算
        // （不走 `resolved_meta_ids`），见 [resolve_checklist_refs]。
        resolve_checklist_refs(&mut self.messages);
    }

    /// 拉一批会话列表（主 / 归档）。limit 的首批切片（100 条）
    /// 到底时 TDLib 固定返回 404，错误分支里忽略并置 exhausted，不再补页。
    pub(super) fn request_chat_list(&mut self, archived: bool) {
        // 首屏加载态：列表空着的时候要画指示器（见 ui_chat_list 的 rows == 0 分支）。
        if !archived && self.chats.len() == 0 {
            self.chat_list_loading = true;
        }
        let exhausted = if archived {
            self.archive_exhausted
        } else {
            self.chat_list_exhausted
        };
        if exhausted {
            return;
        }
        let (key, list) = if archived {
            ("load_archived", td::ChatList::chatListArchive)
        } else {
            ("load_chats", td::ChatList::chatListMain)
        };
        self.queue.push(
            key.to_owned(),
            crate::tdlib::queue::Priority::Normal,
            td::load_chats(100).chat_list(list),
        );
    }

    /// 拉一批聊天文件夹的会话（每个 ChatList 独立分页）。
    ///
    /// 文件夹成员关系来自 `chatListFolder` 位置；冷启动 TDLib 只灌主列表 / 归档，
    /// 不主动请求文件夹，标签页里就只有「主列表已加载且属于该文件夹」的那部分会话。
    pub(super) fn request_chat_folder(&mut self, folder_id: i32) {
        {
            let paging = self.folder_paging.entry(folder_id).or_default();
            if paging.exhausted {
                return;
            }
            paging.base_len = self.chats.len();
        }
        self.queue.push(
            format!("load_folder:{folder_id}"),
            crate::tdlib::queue::Priority::Normal,
            td::load_chats(100).chat_list(td::ChatList::chatListFolder {
                chat_folder_id: folder_id,
            }),
        );
    }

    /// 用 `getChats` 校准列表顺序：`loadChats` 只负责把会话灌进本地库，
    /// 位置更新（`updateChatPosition`）在数据已完整时可能一条都不推，
    /// 所以列表顺序必须再要一次有序 id 列表。
    ///
    /// TDLib 冷启动是分批把会话推进来的，一次 `getChats` 可能只覆盖前一批，
    /// 因此按 [CHAT_ORDER_RETRY] 的策略隔一段时间重试几轮，直到会话数稳定。
    pub(super) fn request_chat_order(&mut self, archived: bool) {
        let attempts = if archived {
            self.archive_order_attempts
        } else {
            self.chat_order_attempts
        };
        if attempts >= CHAT_ORDER_RETRY {
            return;
        }
        if !archived {
            let now = std::time::Instant::now();
            if let Some(last) = self.chat_order_at {
                if now.duration_since(last) < CHAT_ORDER_INTERVAL {
                    return;
                }
            }
            self.chat_order_at = Some(now);
            self.chat_order_attempts += 1;
        } else {
            self.archive_order_attempts += 1;
        }
        // 顺序校准要覆盖当前列表，而不是只覆盖第一页：TDLib 的 getChats
        // 没有 offset，100 条以外的会话会继续带着陈旧 order。
        let (key, list) = if archived {
            ("chat_order:1", td::ChatList::chatListArchive)
        } else {
            ("chat_order:0", td::ChatList::chatListMain)
        };
        self.queue.push(
            format!("{key}:{attempts}"),
            crate::tdlib::queue::Priority::High,
            td::get_chats(500).chat_list(list),
        );
    }

    /// 用 getContacts 的 id + users 表重建联系人列表。
    pub(super) fn rebuild_contacts(&mut self) {
        let now = unix_now();
        let me = self.self_user_id;
        let mut contacts: Vec<ContactItem> = self
            .contact_ids
            .iter()
            .filter(|id| Some(**id) != me)
            .filter_map(|id| self.users.get(id))
            .map(|user| ContactItem {
                id: user.id,
                deleted: user.deleted,
                name: user.display(),
                username: user.username.clone(),
                accent: user.id.rem_euclid(8) as u8,
                online: user.online,
                is_mutual_contact: user.is_mutual_contact,
                status: user.status_text(now),
                photo: user.photo.clone(),
            })
            .collect();
        contacts.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        self.contacts = contacts;
    }

    /// 切换语言后重算数据层缓存的文案。
    ///
    /// 在线状态 / 联系人列表 / 分组栏 / 资料页状态行都是 TDLib 更新到达时算好的字符串，
    /// 不重算会停在上一门语言（语言包 key 改了而缓存没改）。
    pub(super) fn relocalize_cached_texts(&mut self) {
        let users: Vec<UserInfo> = self.users.values().cloned().collect();
        for user in &users {
            self.chats.apply_user(user);
        }
        self.rebuild_contacts();
        self.rebuild_folder_tabs();
        let now = unix_now();
        if let Some(data) = self.profile_page.as_mut() {
            // Own/User/Bot/Secret 的 hero 副标题都是在线状态；群/频道是成员数（不在这里重算）。
            let is_user = matches!(
                data.kind,
                crate::store::profile::ProfileKind::Own
                    | crate::store::profile::ProfileKind::User
                    | crate::store::profile::ProfileKind::Secret
                    | crate::store::profile::ProfileKind::Bot
            );
            if is_user {
                if let Some(user) = self.users.get(&data.id) {
                    data.status = user.status_text(now);
                    data.online = user.online;
                }
            }
        }
    }

    /// 选中会话：示例构建用 mock 消息，默认构建拉最近一页消息（getChatHistory）。
    ///
    /// 打开会话时重置分页状态：TDLib 的首个响应通常只有本地缓存里的 1 条消息，
    /// 由 [App::on_history_page] 排补页、[App::request_older_messages] 向上翻。
    pub(super) fn open_chat(&mut self, chat_id: i64) {
        // 安全模式：陌生私聊先确认（设置 → 隐私和安全 → 安全模式 → 确认非联系人会话）。
        // 确认后由 security_gate 直接调 open_chat_with_topic，不会再回到这里。
        if let Some(name) = self.chat_needs_contact_confirm(chat_id) {
            self.pending_confirm =
                Some(crate::app::security_gate::PendingConfirm::OpenChat { chat_id, name });
            return;
        }
        // 普通打开会话 = 离开话题列表（话题详情走 open_chat_with_topic，不清面板）。
        self.topics.panel = None;
        self.open_chat_with_topic(chat_id, None);
    }

    /// 打开会话并进入某个话题（话题详情页）；topic = None 等价于 [App::open_chat]。
    pub(super) fn open_chat_with_topic(
        &mut self,
        chat_id: i64,
        topic: Option<crate::store::topics::TopicRef>,
    ) {
        // 换会话 = 离开资料页：资料页是右栏里的一页，不是盖在聊天上的浮层。
        // 收口在这里，各调用点不必再自己清（漏一处的表现就是右栏挂着上一个会话的资料页）。
        self.close_profile();
        self.thread = None;
        self.save_reading_position();
        self.selected_chat = Some(chat_id);
        // 进入对话即开启新的剧透会话：上次停留在这个对话里点开的遮罩不再继承。
        crate::ui::components::spoiler::begin_chat_session();
        // 目标会话可能还不在 ChatStore（公开频道 / 消息链接 / 资料页共享内容）：
        // 没有会话快照时消息区只有一个转圈占位就早退（ui_messages 的 chat_by_id），
        // 用户看到的就是「跳过去是空的」。先 getChat 把会话铺进来。
        if !self.mock && self.chat_by_id(chat_id).is_none() {
            self.queue.push(
                format!("getChat:{chat_id}"),
                Priority::High,
                td::get_chat(chat_id),
            );
        }
        self.topics.current = topic;
        self.topics.sidebar_open = false;
        self.p0_reset_for_chat(chat_id);
        self.clear_draft_entities();
        self.messages.clear();
        crate::ui::pages::message::reset_dice_runtime();
        self.requested_replies.clear();
        self.requested_rich_full.clear();
        self.requested_slices.clear();
        // 新会话的窗口是全新的：元信息缓存一起清掉，下一帧重算一轮。
        self.resolved_meta_ids.clear();
        self.messages_meta_dirty = true;
        self.messages_loaded = self.mock;
        // 打开会话先按「最后已读」定位：有未读就滚到第一条未读
        // 没未读时由首屏短内容触发的 at_bottom 自然贴底。
        let unread = self.chats.get(chat_id).map(|item| item.unread).unwrap_or(0);
        let saved = self
            .accounts
            .account_dir(self.accounts.active_id())
            .and_then(|dir| reading_position::load(&reading_position::path(&dir, chat_id)));
        let last_read = self.chats.last_read_inbox_message_id(chat_id).unwrap_or(0);
        let saved = saved.filter(|position| position.read_inbox_max_id == last_read);
        let position = saved.filter(|position| !position.bottom).or_else(|| {
            (unread > 0 && last_read > 0).then_some(reading_position::SavedReadingPosition {
                message_id: last_read,
                offset: 0.0,
                bottom: false,
                read_inbox_max_id: last_read,
            })
        });
        self.message_detail.initial_pending = true;
        self.message_detail.initial_started = self.clock;
        self.message_detail.initial_position = position;
        self.message_detail.pending_unread =
            saved.filter(|position| !position.bottom).is_none() && unread > 0;
        self.message_detail.jump_state.target = None;
        self.message_detail.jump_state.scroll_motion = None;
        self.message_detail.jump_state.bottom_scroll_settled = false;
        self.message_detail.jump_state.clear_unread();
        self.message_detail.jump_target_since = None;
        // 没有未读时打开即跟随末尾：首屏一次回来一整页时
        // 也能贴在最新消息上，而不是停在这一页最旧的一条。
        self.message_detail.force_bottom = position.is_none();
        self.message_detail.force_bottom_at = None;
        self.message_detail.force_bottom_settle = 0;
        self.message_detail.bottom_content_height = 0.0;
        self.message_detail.at_bottom = position.is_none();
        self.message_detail.scroll_offset = 0.0;
        self.message_detail.max_scroll = 0.0;
        // 顶部浮层高度还按上一个会话量，先清零，等本会话第一帧重新量。
        self.message_detail.top_inset = 0.0;
        self.message_detail.top_card_rect = None;
        // 切会话先清空置顶栏；generation 同时写进请求 key，旧会话/旧请求不会复活。
        let pinned_generation = self.history.generation.wrapping_add(1);
        self.pinned = PinnedState {
            chat: Some(chat_id),
            generation: pinned_generation,
            ..PinnedState::default()
        };
        // 分页状态整体重置：anchor=0 表示先要最新一页，has_more 先按「可能有更早的」处理。
        self.history = HistoryPaging {
            has_more: true,
            newest: 0,
            has_more_newer: false,
            direction: HistoryDirection::Older,
            pending: true,
            attempt_id: self.history.attempt_id,
            generation: pinned_generation,
            fill_pages: 0,
            ..HistoryPaging::default()
        };
        if self.mock {
            #[cfg(feature = "demo")]
            {
                self.messages = match topic {
                    Some(topic) => mock::mock_topic_messages(chat_id, topic.id),
                    None => mock::mock_messages(chat_id),
                };
                // 演示数据：顶栏两条置顶消息（较新一条带内联键盘胶囊），可直接截图验收。
                self.pinned.messages = mock::mock_pinned_messages(chat_id);
                self.pinned.latest = self.pinned.messages.last().cloned();
                self.pinned.current = self.pinned.latest.as_ref().map(|msg| msg.id);
                self.pinned.total_count = self.pinned.messages.len();
                // 示例数据不翻页：别让顶部加载行在 demo 里一直转圈。
                self.history.pending = false;
                self.history.has_more = false;
                return;
            }
        }
        // 成员身份 / 讨论组 / 频道私聊：底部条按它决定显示「加入」「静音」还是输入框。
        self.request_membership(chat_id);
        self.request_pinned(chat_id);
        // 打开会话时维护话题状态：解析展示形态并确保话题列表已排队（tag / sidebar 布局）。
        self.maintain_topics();
        // 历史请求也走调度器：每页请求带上递增的 attempt，后面补页由 pump 定时重发。
        self.send_history_page(HistoryDirection::Older);
    }

    /// 打开会话时确认是否存在置顶：count 只用来提前亮出数量，内容一律拉。
    ///
    /// `getChatMessageCount` 配 `return_local = true` 时，本窗口之外的数量会给 -1，
    /// 本地没收录到置顶消息时也可能给 0（见 `on_pinned_count`）：这两种值都不能
    /// 当成「没有置顶」。最新一条用 `getChatPinnedMessage` 取，完整列表用
    /// `searchChatMessages(filter = pinned)`（该 filter 只在 `searchMessages` 里不支持）。
    pub(super) fn request_pinned(&mut self, chat_id: i64) {
        let generation = self.pinned.generation;
        self.queue.push(
            format!("pinned_count:{chat_id}:{generation}"),
            Priority::High,
            td::get_chat_message_count(
                chat_id,
                td::SearchMessagesFilter::searchMessagesFilterPinned,
                true,
            ),
        );
        // 内容无条件跟着发：count 只是「提前亮出数量」的优化，不能当门控。
        // 它自己失败 / 超时也不能挡住置顶栏，所以三条请求各自独立收敛。
        self.pinned.loading = true;
        self.request_pinned_messages(chat_id);
    }

    /// count 已确认有置顶后再取内容；两个请求共用 generation，切换会话后按代号丢弃。
    fn request_pinned_messages(&mut self, chat_id: i64) {
        let generation = self.pinned.generation;
        self.queue.push(
            format!("pinned_latest:{chat_id}:{generation}"),
            Priority::High,
            td::get_chat_pinned_message(chat_id),
        );
        self.queue.push(
            format!("pinned_all:{chat_id}:{generation}"),
            Priority::High,
            td::search_chat_messages(chat_id, String::new(), 0, 0, 50)
                .filter(td::SearchMessagesFilter::searchMessagesFilterPinned),
        );
    }

    /// `getChatMessageCount(filter=pinned)` 的返回值。
    ///
    /// 这个 count 是**本地**近似值：`return_local = true` 时 TDLib 不联网，
    /// 本地未知直接给 -1（见 td_api.tl 该方法的 `@return_local`），置顶消息
    /// 不在本地窗口里时也可能给 0（大群常见）。所以 `count <= 0` 不能当成
    /// 按钮一起消失（多置顶群聊里的现象）。现在 count 只用来「提前亮出数量」，
    /// 内容一律拉：确实没有置顶时 `getChatPinnedMessage` 回 404，由
    /// `fail_pinned_request` 收掉 Loading，栏自然不出现。
    pub(super) fn on_pinned_count(&mut self, chat_id: i64, generation: u64, count: i32) {
        if !self.pinned_matches(chat_id, generation) {
            return;
        }
        // 只在拿到正数时覆盖：-1 / 0 是「本地未知」，不能把已知数量洗成 0。
        // 这里也不碰 loading：内容请求由 request_pinned 发出，
        // 晚到的 count 若把 loading 再置 true，会把右侧「展开」按钮锁在加载态。
        if count > 0 {
            self.pinned.total_count = self.pinned.total_count.max(count as usize);
        }
    }

    /// 错误与队列超时共用：没有真实内容时收敛 Loading，避免假条永远挂着。
    pub(super) fn fail_pinned_request(&mut self, extra: &str) {
        // 第一个字段是请求种类（count / latest / all），收敛口径与种类无关：
        // 只看有没有拿到内容，count 失败不能把正在路上的内容一起清掉。
        let mut parts = extra.split(':').skip(1);
        let Some(chat_id) = parts.next().and_then(|id| id.parse::<i64>().ok()) else {
            return;
        };
        let Some(generation) = parts.next().and_then(|id| id.parse::<u64>().ok()) else {
            return;
        };
        if !self.pinned_matches(chat_id, generation) {
            return;
        }
        if self.pinned.messages.is_empty() && self.pinned.latest.is_none() {
            self.clear_pinned_content();
        }
    }

    fn clear_pinned_content(&mut self) {
        self.pinned.loading = false;
        self.pinned.total_count = 0;
        self.pinned.messages.clear();
        self.pinned.latest = None;
        self.pinned.current = None;
        self.pinned.last_jumped = None;
        self.pinned.page_open = false;
    }

    /// 当前会话与请求代号都接受这份置顶结果时才处理。
    fn pinned_matches(&self, chat_id: i64, generation: u64) -> bool {
        self.selected_chat == Some(chat_id)
            && self.pinned.chat == Some(chat_id)
            && self.pinned.generation == generation
    }

    /// `getChatPinnedMessage` 的返回值（@type = message）。
    pub(super) fn on_pinned_latest(&mut self, chat_id: i64, generation: u64, message: &Value) {
        if !self.pinned_matches(chat_id, generation) {
            return;
        }
        let chat_title = self.chats.get(chat_id).map(|chat| chat.title.clone());
        let view = message_from_json_with_chat_title(message, &self.users, chat_title.as_deref());
        if view.id == 0 {
            return;
        }
        let id = view.id;
        let pinned = &mut self.pinned;
        pinned.current = Some(id);
        pinned.latest = Some(view.clone());
        pinned.loading = false;
        pinned.total_count = pinned.total_count.max(1);
        if !pinned.messages.iter().any(|item| item.id == id) {
            pinned.messages.push(view);
            pinned.messages.sort_by_key(|item| item.id);
        }
    }

    /// `searchChatMessages`（filter=pinned）的返回值（@type = messages）。
    pub(super) fn on_pinned_list(&mut self, chat_id: i64, generation: u64, messages: &[Value]) {
        if !self.pinned_matches(chat_id, generation) {
            return;
        }
        let chat_title = self.chats.get(chat_id).map(|chat| chat.title.clone());
        // searchChatMessages 返回逆序（最新在前），反转成正序。
        let mut list: Vec<MessageView> = messages
            .iter()
            .rev()
            .map(|message| {
                message_from_json_with_chat_title(message, &self.users, chat_title.as_deref())
            })
            .filter(|message| message.id != 0)
            .collect();
        list.sort_by_key(|message| message.id);
        let pinned = &mut self.pinned;
        // 搜索可能还没收录最新一条（或会话不可搜索）：把 latest 补进列表。
        if let Some(latest) = pinned.latest.as_ref() {
            if !list.iter().any(|item| item.id == latest.id) {
                list.push(latest.clone());
                list.sort_by_key(|item| item.id);
            }
        }
        pinned.loading = false;
        if list.is_empty() {
            // 搜索没给结果（会话不可搜索 / 置顶消息不在本地窗口）：不能据此断言没有置顶，
            // `getChatPinnedMessage` 的 latest 才是权威兜底，留着它当唯一一条。
            // latest 还要继续当折叠预览，所以这里要一份拥有所有权的副本进列表。
            match pinned.latest.clone() {
                Some(latest) => {
                    pinned.total_count = pinned.total_count.max(1);
                    pinned.messages = vec![latest];
                    pinned.current = pinned.messages.first().map(|message| message.id);
                }
                None => {
                    pinned.total_count = 0;
                    pinned.current = None;
                    pinned.last_jumped = None;
                    pinned.page_open = false;
                }
            }
            return;
        }
        pinned.total_count = pinned.total_count.max(list.len());
        pinned.messages = list;
        if pinned.messages.len() <= 1 {
            pinned.page_open = false;
        }
        // 预览仍按最新一条；列表里没有它时退到最后一条。
        pinned.current = pinned
            .latest
            .as_ref()
            .map(|message| message.id)
            .filter(|id| pinned.messages.iter().any(|item| item.id == *id))
            .or_else(|| pinned.messages.last().map(|message| message.id));
        // 上次点击的置顶已被取消置顶时重置位置。
        if let Some(id) = pinned.last_jumped {
            if !pinned.messages.iter().any(|item| item.id == id) {
                pinned.last_jumped = None;
            }
        }
    }

    /// 折叠行点击：按时间顺序向上循环一条置顶并跳转。
    pub(super) fn pinned_cycle(&mut self) {
        let len = self.pinned.messages.len();
        if len == 0 {
            return;
        }
        let index = self
            .pinned
            .last_jumped
            .and_then(|id| self.pinned.messages.iter().position(|item| item.id == id))
            .map(|index| index as i64)
            .unwrap_or(-1);
        // -1（还没点过）→ 最旧一条；0（已在最顶上）→ 最下面一条；其余继续往上。
        let next = if index < 0 {
            0
        } else {
            (index - 1 + len as i64) % len as i64
        } as usize;
        let id = self.pinned.messages[next].id;
        self.pinned_select(id);
    }

    /// 置顶消息页点选 / 循环选中某条置顶：关闭置顶页、设为折叠态预览并请求消息流跳转。
    pub(super) fn pinned_select(&mut self, message_id: i64) {
        self.pinned.page_open = false;
        self.pinned.current = Some(message_id);
        self.pinned.last_jumped = Some(message_id);
        self.jump_to_message(message_id);
    }

    /// 打开置顶消息页（置顶栏右侧列表按钮）。
    ///
    /// 只有一条置顶时不打开：置顶栏本来就不画这个按钮，这里再判一次（V1 第二层防御）。
    pub(super) fn pinned_open_page(&mut self) {
        if self.pinned.messages.len().max(self.pinned.total_count) <= 1 {
            return;
        }
        // 每次打开换一个滚动桶：上次停在哪儿都不影响这次从最新一条看起。
        self.pinned.page_generation = self.pinned.page_generation.wrapping_add(1);
        self.pinned.page_open = true;
        // 页面要的是完整列表：进页时按当前代号补拉一次（置顶栏可能只拿到数量 /
        // 最新一条）。只在这里补，不在每帧补 —— 列表拿不到时不会反复请求。
        if let Some(chat_id) = self.pinned.chat {
            self.request_pinned(chat_id);
        }
    }

    /// 关闭置顶消息页（返回 / Esc）：只关页面，不动置顶数据。
    pub(super) fn pinned_close_page(&mut self) {
        self.pinned.page_open = false;
    }

    /// `updateMessageIsPinned`：会话里有消息被置顶 / 取消置顶（多置顶群聊里常见）。
    ///
    /// 不重跑时置顶栏会停留上一次计数，「展开」按钮（count > 1 才出现）也不会更新。
    /// 这里换一个请求代号重跑一遍（在飞响应按代号作废），已有内容先留着，
    /// 等回包覆盖，不会闪成空条。
    pub(super) fn on_message_is_pinned(&mut self, chat_id: i64) {
        if self.selected_chat != Some(chat_id) || self.pinned.chat != Some(chat_id) {
            return;
        }
        self.pinned.generation = self.pinned.generation.wrapping_add(1);
        self.request_pinned(chat_id);
    }

    /// 关闭置顶栏：清空当前会话的置顶数据，并让在飞响应失效。
    pub(super) fn pinned_dismiss(&mut self) {
        let chat = self.pinned.chat;
        let generation = self.pinned.generation.wrapping_add(1);
        self.pinned = PinnedState {
            chat,
            generation,
            ..PinnedState::default()
        };
    }

    pub(super) fn rebuild_folder_tabs(&mut self) {
        let tabs = if self.mock {
            chat_list::default_tabs()
        } else {
            chat_list::tabs_from_tdlib(&self.chat_folders, self.main_list_position)
        };
        if tabs == self.folder_tabs {
            return;
        }
        // 按「数据来源」而不是下标保留当前选中的分组：文件夹重排 / 改名后不会跳错组。
        let previous = self.folder_tabs.get(self.active_tab).map(|tab| tab.source);
        self.folder_tabs = tabs;
        self.active_tab = previous
            .and_then(|source| self.folder_tabs.iter().position(|tab| tab.source == source))
            .unwrap_or(0);
    }

    pub(super) fn send_draft(&mut self) {
        self.send_composer_message();
    }

    pub(super) fn chat_by_id(&self, id: i64) -> Option<&ChatItem> {
        self.chats
            .get(id)
            .or_else(|| self.archived_chats.iter().find(|c| c.id == id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::message::{MessageContent, RawContent, ReplyPreview, ServiceMsg};
    use serde_json::{json, Value};

    /// 测试夹具：一条 `messageChecklist` 清单消息（标题「发布前检查项」，任务由 `tasks` 给）。
    ///
    /// `RawContent` / `ServiceMsg` 都有自己的 `Drop`（见 store::message），
    /// 因此不能用 `..Default::default()`（FRU 对 Drop 类型不合法），这里逐字段构造。
    fn checklist_message(id: i64, tasks: Value) -> MessageView {
        MessageView {
            id,
            content: MessageContent::Raw(RawContent {
                kind: "messageChecklist".to_owned(),
                data: json!({
                    "@type": "messageChecklist",
                    "list": {
                        "@type": "checklist",
                        "title": { "text": "发布前检查项", "entities": [] },
                        "tasks": tasks,
                        "can_mark_tasks_as_done": true,
                        "others_can_mark_tasks_as_done": true
                    }
                }),
            }),
            ..MessageView::default()
        }
    }

    /// 测试夹具：一条清单类服务消息（`ServiceMsg` 同样不能走 `..Default::default()`）。
    fn checklist_event_message(id: i64, kind: &str, data: Value) -> MessageView {
        MessageView {
            id,
            content: MessageContent::Service(ServiceMsg {
                kind: kind.to_owned(),
                text: String::new(),
                data,
                member_names: Vec::new(),
                checklist: None,
            }),
            ..MessageView::default()
        }
    }

    /// 第二页历史重新解析同一条消息时，不能把 getRepliedMessage 已补好的引用冲回加载态。
    #[test]
    fn resolved_reply_survives_history_overwrite() {
        let existing = MessageView {
            reply_to_id: 42,
            reply_to: Some(ReplyPreview {
                sender: "12".to_owned(),
                sender_id: -100777,
                text: "🖼 说明 🖼 说明".to_owned(),
                kind: "messageRichMessage".to_owned(),
                loading: false,
                ..ReplyPreview::default()
            }),
            ..MessageView::default()
        };
        let mut incoming = MessageView {
            reply_to_id: 42,
            reply_to: Some(ReplyPreview {
                loading: true,
                ..ReplyPreview::default()
            }),
            ..MessageView::default()
        };

        App::keep_resolved_reply(&existing, &mut incoming);

        let reply = incoming.reply_to.expect("保留已解析引用");
        assert!(!reply.loading);
        assert_eq!(reply.sender_id, -100777);
        assert_eq!(reply.text, "🖼 说明 🖼 说明");
    }

    /// 裁剪历史窗口时，留在窗口里的消息不能被当成「没解析过」：
    /// 那会让每翻一页都整表重解析 240 条消息的署名 / 引用预览（加载新消息卡顿）。
    #[test]
    fn trimming_history_window_keeps_resolved_meta_for_survivors() {
        let mut app = App::new_headless();
        app.mock = false;
        // 不在底部、且离底足够远才允许裁剪（见 trim_message_window）。
        app.message_detail.at_bottom = false;
        app.message_detail.scroll_offset = 0.0;
        app.message_detail.max_scroll = 6000.0;
        app.message_detail.viewport_height = 700.0;
        app.messages = (1..=300)
            .map(|id| MessageView {
                id,
                ..MessageView::default()
            })
            .collect();
        app.resolved_meta_ids = (1..=300).collect();

        app.trim_message_window(HistoryDirection::Older);

        assert_eq!(app.messages.len(), 240, "窗口上限 240");
        assert_eq!(
            app.resolved_meta_ids.len(),
            240,
            "只丢被裁掉的那 60 条，其余不能重新解析"
        );
        assert!(app.resolved_meta_ids.contains(&1));
        assert!(!app.resolved_meta_ids.contains(&300));
        assert!(app.messages_meta_dirty, "新补进来的消息仍要补元信息");
    }

    /// 向新翻页裁的是最旧一侧，锚点要跟着走到新的最旧一条（另一侧最容易写错）。
    #[test]
    fn trimming_newer_keeps_newest_and_moves_anchor() {
        let mut app = App::new_headless();
        app.mock = false;
        app.message_detail.at_bottom = false;
        app.message_detail.scroll_offset = 0.0;
        app.message_detail.max_scroll = 6000.0;
        app.message_detail.viewport_height = 700.0;
        app.messages = (1..=300)
            .map(|id| MessageView {
                id,
                ..MessageView::default()
            })
            .collect();
        app.resolved_meta_ids = (1..=300).collect();

        app.trim_message_window(HistoryDirection::Newer);

        assert_eq!(app.messages.len(), 240, "窗口上限 240");
        assert_eq!(app.messages.first().map(|message| message.id), Some(61));
        assert_eq!(app.history.anchor, 61, "锚点要跟到新的最旧一条");
        assert_eq!(app.resolved_meta_ids.len(), 240);
        assert!(!app.resolved_meta_ids.contains(&1));
        assert!(app.resolved_meta_ids.contains(&300));
    }

    #[test]
    fn pinned_request_always_loads_content_and_count_only_sets_total() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        app.pinned.chat = Some(7);
        app.pinned.generation = 3;

        // 内容无条件拉：count 只是「提前亮出数量」的优化，它可能 -1 / 0 / 直接失败，
        // 不能当门控。
        app.request_pinned(7);
        assert!(app.pinned.loading, "内容请求在飞时要亮加载态");
        assert!(app.queue.contains("pinned_count:7:3"));
        assert!(app.queue.contains("pinned_latest:7:3"));
        assert!(app.queue.contains("pinned_all:7:3"));

        // 正数只往上抬；本地未知（-1 / 0）不能把已知数量洗成 0。
        app.on_pinned_count(7, 3, 2);
        assert_eq!(app.pinned.total_count, 2);
        app.on_pinned_count(7, 3, -1);
        assert_eq!(app.pinned.total_count, 2, "本地未知不能洗掉已知数量");

        // 内容回包才收敛加载态；晚到的 count 不许把它重新挂起来（否则「展开」按钮锁死）。
        app.on_pinned_latest(
            7,
            3,
            &json!({
                "@type": "message", "id": 10, "chat_id": 7, "date": 1,
                "sender_id": {"@type": "messageSenderUser", "user_id": 1},
                "content": {"@type": "messageText", "text": {
                    "@type": "formattedText", "text": "pinned", "entities": []
                }}
            }),
        );
        assert!(!app.pinned.loading);
        assert_eq!(app.pinned.total_count, 2, "latest 不把 count 压回 1");
    }

    #[test]
    fn pinned_dismiss_and_failure_invalidate_loading_responses() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        app.pinned.chat = Some(7);
        app.pinned.generation = 3;
        app.request_pinned(7);
        assert!(app.pinned.loading);

        app.fail_pinned_request("pinned_count:7:3");
        assert!(!app.pinned.loading);
        assert_eq!(app.pinned.total_count, 0);

        app.request_pinned(7);
        app.pinned_dismiss();
        assert_eq!(app.pinned.generation, 4);
        app.on_pinned_latest(
            7,
            3,
            &json!({
                "@type": "message", "id": 10, "chat_id": 7, "date": 1,
                "sender_id": {"@type": "messageSenderUser", "user_id": 1},
                "content": {"@type": "messageText", "text": {
                    "@type": "formattedText", "text": "pinned", "entities": []
                }}
            }),
        );
        assert!(
            app.pinned.latest.is_none(),
            "dismiss 后旧响应不能复活置顶栏"
        );
        assert!(!app.pinned.loading);
    }

    /// 置顶消息页开关：只有多条置顶才开（V1 第二层防御）；关页不动数据，点选关页并跳转。
    #[test]
    fn pinned_page_opens_only_with_multiple_pins_and_closes_on_select() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        app.pinned.chat = Some(7);
        app.pinned.total_count = 1;
        app.pinned_open_page();
        assert!(!app.pinned.page_open, "只有一条置顶时不开页");

        app.pinned.total_count = 3;
        app.pinned_open_page();
        assert!(app.pinned.page_open);
        assert_eq!(app.pinned.page_generation, 1);
        // 每次打开换一个滚动桶：页面不会沿用上次的滚动位置。
        app.pinned_open_page();
        assert_eq!(app.pinned.page_generation, 2);

        app.pinned_close_page();
        assert!(!app.pinned.page_open);
        assert_eq!(app.pinned.total_count, 3, "关页不动置顶数据");

        app.pinned_open_page();
        app.pinned_select(99);
        assert!(!app.pinned.page_open, "点选一条后关闭置顶页");
        assert_eq!(app.pinned.current, Some(99));
        assert_eq!(app.pinned.last_jumped, Some(99));
    }

    /// 切会话 / 关闭置顶栏都要收掉置顶页：页面只属于当前会话。
    #[test]
    fn pinned_page_closes_when_bar_dismissed_or_chat_changes() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        app.pinned.chat = Some(7);
        app.pinned.total_count = 2;
        app.pinned_open_page();
        assert!(app.pinned.page_open);
        app.pinned_dismiss();
        assert!(!app.pinned.page_open, "关闭置顶栏要收掉置顶页");

        app.pinned.chat = Some(7);
        app.pinned.total_count = 2;
        app.pinned_open_page();
        // 旧请求代号必须作废：切会话后按新会话重建置顶状态。
        app.pinned.generation = 99;
        app.open_chat(8);
        assert!(!app.pinned.page_open, "切会话要按新会话重建置顶状态");
        assert_eq!(app.pinned.chat, Some(8));
        assert_ne!(app.pinned.generation, 99, "切会话要让旧置顶响应失效");
    }

    /// 本地 count 未知（-1）或算成 0 都不能断言「没有置顶」：置顶消息常在本地窗口
    #[test]
    fn unknown_local_pinned_count_still_loads_pinned_content() {
        for count in [-1, 0] {
            let mut app = App::new_headless();
            app.mock = false;
            app.selected_chat = Some(7);
            app.pinned.chat = Some(7);
            app.pinned.generation = 3;

            app.request_pinned(7);
            app.on_pinned_count(7, 3, count);
            assert!(app.pinned.loading, "count={count} 时仍要等最新一条兜底");
            assert!(app.queue.contains("pinned_latest:7:3"), "count={count}");
            assert!(app.queue.contains("pinned_all:7:3"), "count={count}");

            // 兜底拿到最新一条：置顶栏必须出现（数量至少 1），不能被 count 按成 0。
            app.on_pinned_latest(
                7,
                3,
                &json!({
                    "@type": "message", "id": 10, "chat_id": 7, "date": 1,
                    "sender_id": {"@type": "messageSenderUser", "user_id": 1},
                    "content": {"@type": "messageText", "text": {
                        "@type": "formattedText", "text": "pinned", "entities": []
                    }}
                }),
            );
            assert!(
                app.pinned.latest.is_some(),
                "count={count} 时最新一条要落库"
            );
            assert_eq!(app.pinned.total_count, 1, "count={count} 时至少一条置顶");
            assert!(!app.pinned.loading);
        }
    }

    /// 搜索列表拿不到结果（会话不可搜索 / 置顶不在本地窗口）时保留最新一条，
    /// 不能把置顶栏清空。
    #[test]
    fn empty_pinned_search_keeps_latest_message() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        app.pinned.chat = Some(7);
        app.pinned.generation = 3;
        app.on_pinned_latest(
            7,
            3,
            &json!({
                "@type": "message", "id": 10, "chat_id": 7, "date": 1,
                "sender_id": {"@type": "messageSenderUser", "user_id": 1},
                "content": {"@type": "messageText", "text": {
                    "@type": "formattedText", "text": "pinned", "entities": []
                }}
            }),
        );

        app.on_pinned_list(7, 3, &[]);
        assert_eq!(app.pinned.messages.len(), 1, "空搜索结果要退回最新一条兜底");
        assert_eq!(app.pinned.messages[0].id, 10);
        assert_eq!(app.pinned.current, Some(10));
        assert_eq!(app.pinned.total_count, 1);
        assert!(!app.pinned.loading);
    }

    /// 有人置顶 / 取消置顶（updateMessageIsPinned）：当前会话重拉置顶栏，
    /// 别的会话不打扰。没有这个分支时，别人新置顶的那条永远进不了置顶栏。
    #[test]
    fn message_pinned_update_refreshes_pinned_bar() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        app.pinned.chat = Some(7);
        app.pinned.generation = 3;

        app.handle_update(json!({
            "@type": "updateMessageIsPinned", "chat_id": 7, "message_id": 33, "is_pinned": true
        }));
        assert_eq!(app.pinned.generation, 4, "重拉要换代号让旧响应作废");
        assert!(
            app.queue.contains("pinned_count:7:4"),
            "当前会话要重新拉置顶"
        );

        let before = app.pinned.generation;
        app.handle_update(json!({
            "@type": "updateMessageIsPinned", "chat_id": 8, "message_id": 34, "is_pinned": true
        }));
        assert_eq!(app.pinned.generation, before, "别的会话不重拉当前置顶栏");
    }

    fn text_message(id: i64, date: i64) -> MessageView {
        MessageView {
            id,
            date,
            ..MessageView::default()
        }
    }

    /// 收藏夹里转发的消息：头像 / 名字 / 配色来自转发来源（原作者），
    /// 不能显示转发者自己（消息 sender_id）的头像。
    #[test]
    fn saved_forward_uses_origin_avatar() {
        use crate::store::message::{ForwardInfo, MessageContent, TextContent};
        use crate::store::models::{AvatarPhoto, ChatItem, ChatKind};

        let mut app = App::new_headless();
        app.mock = false;
        // 收藏夹会话：和自己的私聊（user_id == 自己的 id）。
        app.chats.insert(ChatItem {
            id: 42,
            user_id: Some(1),
            kind: ChatKind::Private,
            ..Default::default()
        });
        app.chats.set_self_user(1);
        app.selected_chat = Some(42);
        assert_eq!(
            app.chats.get(42).map(|chat| chat.kind),
            Some(ChatKind::Saved)
        );

        // 自己（转发者）：有一个头像。
        app.users.insert(
            1,
            crate::store::models::UserInfo {
                id: 1,
                first_name: "Me".to_owned(),
                photo: Some(AvatarPhoto {
                    file_id: 111,
                    ..AvatarPhoto::default()
                }),
                ..Default::default()
            },
        );
        // 原作者：另一个头像 + 配色。
        app.users.insert(
            777,
            crate::store::models::UserInfo {
                id: 777,
                first_name: "Author".to_owned(),
                photo: Some(AvatarPhoto {
                    file_id: 222,
                    ..AvatarPhoto::default()
                }),
                accent: 5,
                ..Default::default()
            },
        );

        app.messages.push(MessageView {
            id: 10,
            outgoing: true,
            sender: "我".to_owned(),
            sender_id: 1,
            sender_photo: app.users.get(&1).and_then(|u| u.photo.clone()),
            text: "forwarded".to_owned(),
            content: MessageContent::Text(TextContent {
                text: "forwarded".to_owned(),
                ..Default::default()
            }),
            date: 1,
            forward: Some(ForwardInfo {
                from: "Author".to_owned(),
                ..ForwardInfo::default()
            }),
            forward_user_id: 777,
            accent: 1,
            ..Default::default()
        });

        app.mark_message_meta_dirty();
        app.refresh_message_meta();

        let message = &app.messages[0];
        assert_eq!(message.sender, "Author");
        assert_eq!(message.sender_id, 777);
        assert_eq!(message.sender_photo.as_ref().map(|p| p.file_id), Some(222));
        assert_eq!(message.accent, 5);
    }

    /// 转发来源头像 / 名称 / 署名与名称后缀（via bot / guest bot 调用者）由元信息补全。
    #[test]
    fn refresh_resolves_forward_source_and_bot_suffix_meta() {
        use crate::store::message::{ForwardInfo, MessageContent, TextContent};
        use crate::store::models::{AvatarPhoto, UserInfo};

        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        app.users.insert(
            777,
            UserInfo {
                id: 777,
                first_name: "Author".to_owned(),
                photo: Some(AvatarPhoto {
                    file_id: 222,
                    ..AvatarPhoto::default()
                }),
                accent: 5,
                ..Default::default()
            },
        );
        app.users.insert(
            3999,
            UserInfo {
                id: 3999,
                first_name: "Helper".to_owned(),
                username: Some("helper_bot".to_owned()),
                is_bot: true,
                ..Default::default()
            },
        );
        app.users.insert(
            3004,
            UserInfo {
                id: 3004,
                first_name: "栗子".to_owned(),
                ..Default::default()
            },
        );
        app.messages.push(MessageView {
            id: 11,
            text: "妈呀".to_owned(),
            content: MessageContent::Text(TextContent {
                text: "妈呀".to_owned(),
                ..Default::default()
            }),
            date: 1,
            forward: Some(ForwardInfo {
                from: String::new(),
                original_author: Some("喵 喵".to_owned()),
                ..Default::default()
            }),
            forward_user_id: 777,
            via_bot_user_id: 3999,
            guest_bot_caller_id: 3004,
            ..Default::default()
        });

        app.mark_message_meta_dirty();
        app.refresh_message_meta();

        let message = &app.messages[0];
        let forward = message.forward.as_ref().expect("forward");
        assert_eq!(forward.from, "Author");
        assert_eq!(forward.photo.as_ref().map(|p| p.file_id), Some(222));
        assert_eq!(forward.accent, 5);
        assert_eq!(forward.original_author.as_deref(), Some("喵 喵"));
        assert_eq!(message.via_bot_username.as_deref(), Some("helper_bot"));
        assert_eq!(message.guest_bot_caller.as_deref(), Some("栗子"));
    }

    /// 频道身份回应用负 chat id：要按原值请求 getChat，实体到位后头像行
    #[test]
    fn channel_reaction_sender_requests_and_resolves_chat() {
        use crate::store::message::Reaction;
        use crate::store::models::{AvatarPhoto, ChatItem, ChatKind};

        let mut app = App::new_headless();
        app.mock = false;
        app.messages.push(MessageView {
            id: 10,
            reactions: vec![Reaction {
                emoji: "👍".to_owned(),
                count: 1,
                recent_senders: vec![-1009],
                sender_names: vec![None],
                sender_accents: vec![None],
                sender_photos: vec![None],
                ..Default::default()
            }],
            ..Default::default()
        });

        app.refresh_reaction_senders();
        let snapshot = app.queue.snapshot();
        let keys: Vec<&str> = snapshot["pending"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["key"].as_str())
            .collect();
        assert!(
            keys.contains(&"getChat:-1009"),
            "负 chat id 不能取反后再请求，实际请求：{keys:?}"
        );

        let photo = AvatarPhoto {
            file_id: 77,
            ..AvatarPhoto::default()
        };
        app.chats.insert(ChatItem {
            id: -1009,
            title: "镜像频道".to_owned(),
            kind: ChatKind::Channel,
            accent: 5,
            photo: Some(photo.clone()),
            ..Default::default()
        });
        app.refresh_reaction_senders();

        let reaction = &app.messages[0].reactions[0];
        assert_eq!(reaction.sender_names, vec![Some("镜像频道".to_owned())]);
        assert_eq!(reaction.sender_accents, vec![Some(5)]);
        assert_eq!(reaction.sender_photos, vec![Some(photo)]);
        assert_eq!(
            reaction
                .sender_display(-1009)
                .map(|display| display.name.to_owned()),
            Some("镜像频道".to_owned())
        );
    }

    /// 回复自己的消息时，引用头不能把出站视图里的「我」当成作者名；
    /// 要按 origin 的 sender id 查 users / chats，显示真实作者名。
    #[test]
    fn reply_preview_resolves_origin_author_name() {
        use crate::store::models::UserInfo;

        let mut app = App::new_headless();
        app.mock = false;
        app.users.insert(
            1,
            UserInfo {
                id: 1,
                first_name: "FY".to_owned(),
                ..Default::default()
            },
        );
        app.messages.push(MessageView {
            id: 10,
            outgoing: true,
            sender: "我".to_owned(),
            sender_id: 1,
            text: "/agent md".to_owned(),
            ..Default::default()
        });
        app.messages.push(MessageView {
            id: 11,
            reply_to_id: 10,
            reply_to: Some(ReplyPreview {
                sender_id: 1,
                text: "/agent md".to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        });

        app.mark_message_meta_dirty();
        app.refresh_message_meta();

        let reply = app.messages[1].reply_to.as_ref().expect("引用预览应已补全");
        assert_eq!(reply.sender, "FY");
        assert_eq!(reply.sender_id, 1);
    }

    /// 发送者与名片卡的对端强调色 / 底纹由 refresh_message_meta 回填：
    /// 普通用户取 users、群组 / 频道身份取 chats，名片取卡片指向的用户而不是发送者。
    #[test]
    fn refresh_message_meta_fills_sender_and_contact_background_emoji() {
        use crate::store::message::{ContactMsg, MessageContent};
        use crate::store::models::{AvatarPhoto, ChatItem, ChatKind, UserInfo};

        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(1);
        app.users.insert(
            777,
            UserInfo {
                id: 777,
                first_name: "Alice".to_owned(),
                accent: 5,
                background_emoji: Some(900_008),
                ..Default::default()
            },
        );
        app.users.insert(
            888,
            UserInfo {
                id: 888,
                first_name: "Bob".to_owned(),
                accent: 2,
                background_emoji: Some(900_010),
                photo: Some(AvatarPhoto {
                    file_id: 88,
                    ..AvatarPhoto::default()
                }),
                ..Default::default()
            },
        );
        app.chats.insert(ChatItem {
            id: -1009,
            title: "镜像频道".to_owned(),
            kind: ChatKind::Channel,
            accent: 3,
            background_emoji: Some(900_009),
            ..Default::default()
        });
        // 解析后的初始值是占位 accent + 无底纹，全部靠元信息回填。
        app.messages.push(MessageView {
            id: 10,
            sender_id: 777,
            accent: 0,
            ..Default::default()
        });
        app.messages.push(MessageView {
            id: 11,
            sender_id: -1009,
            sender_chat: true,
            ..Default::default()
        });
        app.messages.push(MessageView {
            id: 12,
            sender_id: 777,
            content: MessageContent::Contact(ContactMsg {
                name: "Bob".to_owned(),
                user_id: 888,
                deleted: true,
                ..Default::default()
            }),
            ..Default::default()
        });

        app.mark_message_meta_dirty();
        app.refresh_message_meta();

        assert_eq!(app.messages[0].sender, "Alice");
        assert_eq!(app.messages[0].accent, 5);
        assert_eq!(app.messages[0].background_emoji, Some(900_008));

        assert_eq!(app.messages[1].sender, "镜像频道");
        assert_eq!(app.messages[1].accent, 3);
        assert_eq!(app.messages[1].background_emoji, Some(900_009));

        let MessageContent::Contact(contact) = &app.messages[2].content else {
            panic!("第三条是名片消息");
        };
        assert_eq!(contact.accent, Some(2));
        assert_eq!(contact.background_emoji, Some(900_010));
        assert_eq!(contact.photo.as_ref().map(|photo| photo.file_id), Some(88));
        assert!(!contact.deleted, "目标用户的删除状态以 users 表为准");
    }

    /// 引用预览（普通回复 / 手选引用 / 未加载目标的自动摘录）都补作者强调色与底纹；
    /// 真正还在加载的占位预览保持 None，不伪造颜色。
    #[test]
    fn refresh_message_meta_fills_reply_peer_accent_and_background() {
        use crate::store::models::UserInfo;

        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(1);
        app.users.insert(
            777,
            UserInfo {
                id: 777,
                first_name: "老王".to_owned(),
                accent: 7,
                background_emoji: Some(900_008),
                ..Default::default()
            },
        );
        app.users.insert(
            888,
            UserInfo {
                id: 888,
                first_name: "Bob".to_owned(),
                accent: 2,
                background_emoji: Some(900_010),
                ..Default::default()
            },
        );
        // 目标消息本身还没刷新（accent 是占位 0 / 底纹 None）。
        app.messages.push(MessageView {
            id: 10,
            sender_id: 777,
            accent: 0,
            text: "原文".to_owned(),
            ..Default::default()
        });
        // TDLib 原始预览：只有 origin sender_id 与正文，两字段都是 None。
        app.messages.push(MessageView {
            id: 11,
            reply_to_id: 10,
            reply_to: Some(ReplyPreview {
                sender_id: 777,
                text: "原文".to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        });
        // 手选引用有正文、不会被目标替换，而且 sender_id 未知：从已加载目标预览补。
        app.messages.push(MessageView {
            id: 12,
            reply_to_id: 10,
            reply_to: Some(ReplyPreview {
                text: "原文".to_owned(),
                quote: true,
                ..Default::default()
            }),
            ..Default::default()
        });
        // 自动摘录引用目标不在窗口里：按 origin sender_id 查实体表补。
        app.messages.push(MessageView {
            id: 13,
            reply_to_id: 99,
            reply_to: Some(ReplyPreview {
                sender_id: 888,
                text: "别的消息".to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        });
        // 加载中的占位预览没有正文，也没有 origin。
        app.messages.push(MessageView {
            id: 14,
            reply_to_id: 99,
            reply_to: Some(ReplyPreview {
                loading: true,
                ..Default::default()
            }),
            ..Default::default()
        });

        app.mark_message_meta_dirty();
        app.refresh_message_meta();

        assert_eq!(app.messages[0].accent, 7);
        assert_eq!(app.messages[0].background_emoji, Some(900_008));
        for index in [1, 2] {
            let reply = app.messages[index].reply_to.as_ref().expect("引用预览");
            assert_eq!(reply.accent, Some(7), "message index {index}");
            assert_eq!(
                reply.background_emoji,
                Some(900_008),
                "message index {index}"
            );
        }
        let reply = app.messages[3].reply_to.as_ref().expect("引用预览");
        assert_eq!(reply.accent, Some(2));
        assert_eq!(reply.background_emoji, Some(900_010));
        let loading = app.messages[4].reply_to.as_ref().expect("加载态预览");
        assert_eq!(loading.accent, None);
        assert_eq!(loading.background_emoji, None);
    }

    /// getRepliedMessage 回包是原始视图：用户作者取 users，频道身份取 chats 的强调色 / 底纹；
    /// 已有正文的手选引用只补缺，不覆盖正文。
    #[test]
    fn on_reply_preview_fills_accent_and_background_from_peer_metadata() {
        use crate::store::models::{ChatItem, ChatKind, UserInfo};

        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(1);
        app.users.insert(
            3006,
            UserInfo {
                id: 3006,
                first_name: "老王".to_owned(),
                accent: 7,
                background_emoji: Some(900_008),
                ..Default::default()
            },
        );
        app.chats.insert(ChatItem {
            id: -1009,
            title: "镜像频道".to_owned(),
            kind: ChatKind::Channel,
            accent: 4,
            background_emoji: Some(900_009),
            ..Default::default()
        });
        app.messages.push(MessageView {
            id: 20,
            reply_to_id: 42,
            reply_to: Some(ReplyPreview {
                loading: true,
                ..Default::default()
            }),
            ..Default::default()
        });
        app.messages.push(MessageView {
            id: 21,
            reply_to_id: 42,
            reply_to: Some(ReplyPreview {
                sender: "老王".to_owned(),
                text: "手选的原文".to_owned(),
                quote: true,
                ..Default::default()
            }),
            ..Default::default()
        });
        app.messages.push(MessageView {
            id: 22,
            reply_to_id: 43,
            reply_to: Some(ReplyPreview {
                loading: true,
                ..Default::default()
            }),
            ..Default::default()
        });

        app.on_reply_preview(
            1,
            42,
            &json!({
                "@type": "message",
                "id": 42,
                "chat_id": 1,
                "date": 1,
                "sender_id": { "@type": "messageSenderUser", "user_id": 3006 },
                "content": {
                    "@type": "messageText",
                    "text": { "@type": "formattedText", "text": "今晚开黑？", "entities": [] }
                }
            }),
        );
        let replaced = app.messages[0].reply_to.as_ref().expect("引用预览");
        assert_eq!(replaced.sender, "老王");
        assert_eq!(replaced.accent, Some(7));
        assert_eq!(replaced.background_emoji, Some(900_008));
        let manual = app.messages[1].reply_to.as_ref().expect("手选引用");
        assert_eq!(manual.text, "手选的原文");
        assert_eq!(manual.accent, Some(7));
        assert_eq!(manual.background_emoji, Some(900_008));

        app.on_reply_preview(
            1,
            43,
            &json!({
                "@type": "message",
                "id": 43,
                "chat_id": -100,
                "date": 1,
                "sender_id": { "@type": "messageSenderChat", "chat_id": -1009 },
                "content": {
                    "@type": "messageText",
                    "text": { "@type": "formattedText", "text": "频道贴文", "entities": [] }
                }
            }),
        );
        let channel = app.messages[2].reply_to.as_ref().expect("引用预览");
        assert_eq!(channel.sender, "镜像频道");
        assert_eq!(channel.accent, Some(4));
        assert_eq!(channel.background_emoji, Some(900_009));
    }

    /// 清单服务消息按 `checklist_message_id` 从兄弟消息补上任务文本。
    #[test]
    fn checklist_service_message_resolves_sibling_list() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(1);
        app.messages.push(checklist_message(
            258,
            json!([
                { "id": 1, "text": { "text": "回归", "entities": [] }, "completion_date": 0 },
                { "id": 2, "text": { "text": "打标签", "entities": [] }, "completion_date": 5 }
            ]),
        ));
        app.messages.push(checklist_event_message(
            270,
            "messageChecklistTasksDone",
            json!({
                "@type": "messageChecklistTasksDone",
                "checklist_message_id": 258,
                "marked_as_done_task_ids": [2]
            }),
        ));

        app.mark_message_meta_dirty();
        app.refresh_message_meta();

        let MessageContent::Service(service) = &app.messages[1].content else {
            panic!("第二条是服务消息");
        };
        let checklist = service.checklist.as_ref().expect("应补上兄弟清单");
        assert_eq!(checklist.title.text, "发布前检查项");
        assert_eq!(checklist.task_text(1), Some("回归"));
        assert_eq!(checklist.task_text(2), Some("打标签"));
        assert_eq!(checklist.task_text(9), None);
    }

    /// 被引用的清单不在已加载窗口里（已删除 / 没翻到）：置 `None`，由渲染器退回
    /// 不含任务文本的语言包文案，不能留着上一轮的旧任务表。
    #[test]
    fn checklist_service_message_without_sibling_clears_ref() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(1);
        let mut event = checklist_event_message(
            270,
            "messageChecklistTasksAdded",
            json!({
                "@type": "messageChecklistTasksAdded",
                "checklist_message_id": 258,
                "tasks": []
            }),
        );
        // 上一轮已解析到的旧引用：兄弟消息被裁掉后必须清空。
        if let MessageContent::Service(service) = &mut event.content {
            service.checklist = Some(crate::store::message::ChecklistRef {
                title: crate::store::message::ChecklistText {
                    text: "旧清单".to_owned(),
                    ..Default::default()
                },
                tasks: vec![(
                    1,
                    crate::store::message::ChecklistText {
                        text: "旧任务".to_owned(),
                        ..Default::default()
                    },
                )],
            });
        }
        app.messages.push(event);

        app.mark_message_meta_dirty();
        app.refresh_message_meta();

        let MessageContent::Service(service) = &app.messages[0].content else {
            panic!("服务消息");
        };
        assert!(service.checklist.is_none(), "找不到兄弟消息要置 None");
    }

    /// 清单内容随勾选变化：即使消息已在 `resolved_meta_ids` 里（只标脏不重解析发送者），
    /// 这两类服务消息也必须每轮重算任务文本。
    #[test]
    fn checklist_resolution_reruns_for_already_resolved_messages() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(1);
        app.messages.push(checklist_message(
            258,
            json!([{ "id": 1, "text": { "text": "回归", "entities": [] }, "completion_date": 0 }]),
        ));
        app.messages.push(checklist_event_message(
            270,
            "messageChecklistTasksDone",
            json!({
                "@type": "messageChecklistTasksDone",
                "checklist_message_id": 258,
                "marked_as_done_task_ids": [1]
            }),
        ));
        app.mark_message_meta_dirty();
        app.refresh_message_meta();
        // 模拟上一轮解析出的引用过期（任务文本被改）。
        if let MessageContent::Service(service) = &mut app.messages[1].content {
            service.checklist.as_mut().expect("首轮已解析").tasks = vec![(
                1,
                crate::store::message::ChecklistText {
                    text: "过期".to_owned(),
                    ..Default::default()
                },
            )];
        }
        // 两条消息都已在 resolved_meta_ids 里：只标脏，不整表重解析。
        app.resolved_meta_ids.insert(258);
        app.resolved_meta_ids.insert(270);

        app.mark_message_meta_dirty();
        app.refresh_message_meta();

        let MessageContent::Service(service) = &app.messages[1].content else {
            panic!("服务消息");
        };
        let checklist = service.checklist.as_ref().expect("不能为空");
        assert_eq!(
            checklist.task_text(1),
            Some("回归"),
            "已解析过的消息也要重算清单引用"
        );
    }

    /// 「显示更多」回来的是完整 RichMessage：只替换气泡里的 blocks，并刷新摘要。
    #[test]
    fn full_rich_message_replaces_inline_blocks() {
        use crate::store::message::MessageContent;

        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(1);
        app.messages.push(MessageView {
            id: 2,
            text: "旧摘要".to_owned(),
            content: MessageContent::Rich(crate::store::rich::RichMessage::from_json(&json!({
                "@type": "richMessage",
                "blocks": [{
                    "@type": "pageBlockParagraph",
                    "text": { "@type": "richTextPlain", "text": "旧" }
                }],
                "is_rtl": false,
                "is_full": false
            }))),
            ..MessageView::default()
        });

        app.on_full_rich_message(
            1,
            2,
            &json!({
                "@type": "richMessage",
                "blocks": [{
                    "@type": "pageBlockParagraph",
                    "text": { "@type": "richTextPlain", "text": "完整内容" }
                }],
                "is_rtl": false,
                "is_full": true
            }),
        );

        let message = &app.messages[0];
        assert_eq!(message.text, "完整内容");
        let MessageContent::Rich(rich) = &message.content else {
            panic!("富消息");
        };
        assert!(rich.is_full);
        assert_eq!(rich.blocks.len(), 1);
        assert_eq!(rich.plain_text(), "完整内容");
    }

    /// 首屏只回来一条时，游标要推进到这条并从它继续向旧消息补页，
    /// 不能一直重问 `from_message_id=0`（那会停在只有最后一条的状态）。
    #[test]
    fn short_history_page_advances_cursor_and_refills() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(1);
        app.message_detail.initial_pending = true;
        app.messages = vec![text_message(100, 10), text_message(101, 20)];
        app.history = HistoryPaging {
            anchor: 0,
            has_more: true,
            pending: true,
            attempts: 1,
            attempt_id: 7,
            generation: 3,
            ..HistoryPaging::default()
        };

        app.on_history_page(HistoryDirection::Older, 1);

        assert_eq!(app.history.anchor, 100);
        assert_eq!(app.history.fill_pages, 1);
        assert!(app.history.pending, "短页后应继续补下一页");
        assert!(app.history.has_more);
    }

    /// 首屏只回 1 条（本地缓存短页）：立即并入并推进游标，不对同一 `anchor=0` 退避
        /// 重发；后台从新的最旧一条继续向旧消息补页。
    #[test]
    fn first_screen_single_message_page_advances_without_backoff() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(1);
        app.message_detail.initial_pending = true;
        app.messages = vec![text_message(500, 10)];
        app.messages_loaded = true;
        app.history = HistoryPaging {
            anchor: 0,
            has_more: true,
            pending: true,
            attempts: 1,
            attempt_id: 7,
            generation: 3,
            ..HistoryPaging::default()
        };

        app.on_history_page(HistoryDirection::Older, 1);

        assert_eq!(app.history.anchor, 500, "短页要立即推进到本页最旧一条");
        assert_eq!(app.history.fill_pages, 1);
        assert!(app.history.pending, "后台 auto-fill 应继续补旧消息");
        assert_eq!(app.history.attempts, 1, "不能对 anchor=0 退避重发");
        assert!(app.messages_loaded);
        assert_eq!(app.messages.len(), 1, "本页消息立即留在窗口里");
        let keys = pending_keys(&app);
        assert!(
            keys.iter().any(|key| key == "chat_history:1:3:o:8"),
            "补页请求要从新的最旧一条继续：{keys:?}"
        );
        assert!(
            !keys.iter().any(|key| key == "chat_history:1:3:o:7"),
            "同一 anchor 不能重发：{keys:?}"
        );
    }

    /// TDLib 先回本地缓存的短页时，不能把「有进展但不满 40 条」当成会话开头；
    /// 否则 sentinel 消失后再向上滚也不会再请求，用户会卡在某一页。
    #[test]
    fn short_older_page_keeps_history_open() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(1);
        app.messages = (1000..=1039).map(|id| text_message(id, id)).collect();
        app.history = HistoryPaging {
            anchor: 1000,
            has_more: true,
            pending: true,
            attempts: 1,
            attempt_id: 7,
            generation: 3,
            ..HistoryPaging::default()
        };
        // 模拟这一页只带回 5 条更旧消息（本地缓存片段）。
        app.messages
            .splice(0..0, (995..=999).map(|id| text_message(id, id)));

        app.on_history_page(HistoryDirection::Older, 5);

        assert_eq!(app.history.anchor, 995);
        assert!(app.history.has_more, "短页不能直接判定到顶");
        assert_eq!(app.history.stalls, 0);
        assert!(!app.history.pending);
    }

    /// 引用跳转补页替换整个窗口，并同时开放向前 / 向后两个方向。
    #[test]
    fn reply_slice_replaces_window_and_resets_paging() {
        let mut app = App::new_headless();
        app.messages = vec![text_message(1, 1), text_message(2, 2)];
        app.history = HistoryPaging {
            anchor: 2,
            newest: 1,
            pending: true,
            generation: 9,
            attempt_id: 11,
            ..HistoryPaging::default()
        };

        app.replace_with_message_slice(vec![
            text_message(300, 30),
            text_message(200, 20),
            text_message(100, 10),
        ]);

        let ids: Vec<i64> = app.messages.iter().map(|message| message.id).collect();
        assert_eq!(ids, vec![100, 200, 300]);
        assert_eq!(app.history.anchor, 100);
        assert_eq!(app.history.newest, 300);
        assert!(app.history.has_more);
        assert!(app.history.has_more_newer);
        assert_eq!(app.history.generation, 9);
        assert_eq!(app.history.attempt_id, 11);
        assert!(!app.history.pending);
    }

    #[test]
    fn history_extra_has_generation_and_direction() {
        assert_eq!(
            parse_history_extra("chat_history:-100:4:n:9"),
            Some((-100, 4, HistoryDirection::Newer, 9))
        );
        assert_eq!(
            parse_history_extra("chat_history:-100:4:o:9"),
            Some((-100, 4, HistoryDirection::Older, 9))
        );
        assert_eq!(
            parse_reply_slice_extra("reply_slice:-100:4:55"),
            Some((-100, 4, 55))
        );
    }

    /// 跳转补页必须按**目标消息**取历史：from 是目标、offset 为负、limit ≥ -offset。
    #[test]
    fn jump_slice_anchors_history_on_target_message() {
        let (from, offset, limit) = jump_slice_params(4242);
        assert_eq!(
            from, 4242,
            "from_message_id 必须是目标消息，不能是 0（最新一页）"
        );
        assert!(offset < 0, "负 offset 才会额外带上更新的消息");
        assert!(limit >= -offset, "TDLib 要求 limit ≥ -offset");
    }

    /// 目标不在窗口时：发一条以目标为中心的补页，并作废旧 generation 的在飞首页。
    #[test]
    fn jump_requests_slice_and_invalidates_previous_window() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        app.history = HistoryPaging {
            anchor: 0,
            pending: true,
            generation: 4,
            ..HistoryPaging::default()
        };

        app.jump_to_message(900);

        assert_eq!(app.message_detail.jump_state.target, Some(900));
        assert!(
            !app.message_detail.initial_pending,
            "显式跳转要接管首屏定位，否则目标贴在页头下面"
        );
        let snapshot = app.queue.snapshot();
        let keys: Vec<&str> = snapshot["pending"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["key"].as_str())
            .collect();
        assert!(
            keys.contains(&"reply_slice:7:5:900"),
            "补页 key 要带新 generation（作废旧首页），实际请求：{keys:?}"
        );
    }

    /// 补页回空（目标已删除 / 无权限）：报错并回落最新一页，不留空白。
    #[test]
    fn empty_jump_slice_falls_back_to_latest_page() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        app.history.generation = 5;
        app.message_detail.jump_state.request_message(900);
        app.message_detail.jump_target_since = Some(1.0);

        app.replace_with_message_slice(Vec::new());

        assert_eq!(
            app.message_detail.jump_state.target, None,
            "失败后要清掉待跳转"
        );
        assert_eq!(app.message_detail.jump_target_since, None);
        assert!(app.messages.is_empty());
        let snapshot = app.queue.snapshot();
        let keys: Vec<&str> = snapshot["pending"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["key"].as_str())
            .collect();
        assert!(
            keys.iter().any(|key| key.starts_with("chat_history:7:")),
            "要回落成最新一页，实际请求：{keys:?}"
        );
    }

    /// 打开一个还不在 ChatStore 的会话（链接 / 资料页媒体指向的公开频道）：先 getChat
    /// 把会话铺进来，否则消息区只有一个转圈占位就早退——用户看到的就是「跳过去是空的」。
    #[test]
    fn open_chat_requests_snapshot_when_missing() {
        let mut app = App::new_headless();
        app.mock = false;

        app.open_chat(-1001234);

        let snapshot = app.queue.snapshot();
        let keys: Vec<&str> = snapshot["pending"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["key"].as_str())
            .collect();
        assert!(
            keys.contains(&"getChat:-1001234"),
            "缺少会话快照时要先 getChat，实际请求：{keys:?}"
        );

        // 快照已经在了：不再重复拉。
        let mut app = App::new_headless();
        app.mock = false;
        app.chats.insert(crate::store::models::ChatItem {
            id: -1001234,
            ..Default::default()
        });
        app.open_chat(-1001234);
        let snapshot = app.queue.snapshot();
        let keys: Vec<&str> = snapshot["pending"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["key"].as_str())
            .collect();
        assert!(
            !keys.contains(&"getChat:-1001234"),
            "会话快照已在时不该重复 getChat，实际请求：{keys:?}"
        );
    }

    /// 补页带回别的窗口（不含目标）：窗口照常替换，但不能当成跳转成功。
    #[test]
    fn slice_without_target_reports_failure() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        app.message_detail.jump_state.request_message(900);

        app.replace_with_message_slice(vec![text_message(10, 1), text_message(11, 2)]);

        assert_eq!(app.message_detail.jump_state.target, None);
        assert_eq!(app.messages.len(), 2);
    }

    fn pending_keys(app: &App) -> Vec<String> {
        let snapshot = app.queue.snapshot();
        snapshot["pending"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["key"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 模拟运行时已把队列里的请求发完并收到回包：测试里直接 handle_update，
    /// 需要把旧 key 从 pending / inflight 里收掉，避免下一轮断言看到旧请求。
    fn clear_sent_queue(app: &mut App) {
        let drained = app.queue.drain(0.0, 1024);
        for request in &drained {
            if let Some(key) = request.value().get("@extra").and_then(Value::as_str) {
                app.queue.done(key);
            }
        }
    }

    fn seed_chat_state(
        app: &mut App,
        chat_id: i64,
        unread: i32,
        last_read: i64,
        last_message_id: i64,
    ) {
        let users = std::collections::HashMap::new();
        assert!(app.chats.insert_from_json(
            &json!({
                "@type": "chat",
                "id": chat_id,
                "title": format!("chat{chat_id}"),
                "type": { "@type": "chatTypePrivate", "user_id": 1 },
                "last_read_inbox_message_id": last_read,
                "unread_count": unread,
                "last_message": {
                    "id": last_message_id,
                    "date": 1_700_000_000,
                    "is_outgoing": false,
                    "sender_id": { "@type": "messageSenderUser", "user_id": 1 },
                    "content": {
                        "@type": "messageText",
                        "text": { "@type": "formattedText", "text": "hi", "entities": [] }
                    }
                },
                "positions": []
            }),
            &users
        ));
    }

    fn slice_reply(chat_id: i64, key: &str, ids: impl IntoIterator<Item = i64>) -> Value {
        let messages: Vec<Value> = ids
            .into_iter()
            .map(|id| {
                json!({
                    "@type": "message",
                    "id": id,
                    "chat_id": chat_id,
                    "date": 1_700_000_000 + id,
                    "is_outgoing": false,
                    "sender_id": { "@type": "messageSenderUser", "user_id": 1 },
                    "content": {
                        "@type": "messageText",
                        "text": { "@type": "formattedText", "text": format!("m{id}"), "entities": [] }
                    }
                })
            })
            .collect();
        json!({
            "@type": "messages",
            "@extra": key,
            "messages": messages,
            "total_count": messages.len()
        })
    }

    /// 置底跳转的选择口径：
    /// 还在已读历史里先去未读边界；已经看到未读或没有未读时去最新一页。
    #[test]
    fn bottom_jump_kind_matches_unigram() {
        let old_window = [100, 110, 120, 130];
        assert_eq!(
            bottom_jump_kind(&old_window, Some(120), 500, 500, 1000),
            SliceJumpKind::Unread
        );
        assert_eq!(
            bottom_jump_kind(&old_window, Some(130), 0, 1000, 1000),
            SliceJumpKind::Latest,
            "没有未读时直接回最新一页"
        );
        // 当前窗口已经含未读（窗口最新 520 > last_read 500）：直接回最新一页。
        let unread_window = [481, 490, 500, 501, 520];
        assert_eq!(
            bottom_jump_kind(&unread_window, Some(515), 500, 500, 1000),
            SliceJumpKind::Latest
        );
        // 在含未读的窗口里向上滚到已读区（视口最后一条 490，下一条 500 刚好是
        // last_read）：按 `< last_read` 口径走最新一页。
        assert_eq!(
            bottom_jump_kind(&unread_window, Some(490), 500, 500, 1000),
            SliceJumpKind::Latest
        );
        assert_eq!(
            bottom_jump_kind(&unread_window, Some(480), 500, 500, 1000),
            SliceJumpKind::Unread,
            "下一条不可见消息早于未读边界时先去未读边界"
        );
        assert_eq!(
            bottom_jump_kind(&old_window, Some(120), 500, 500, 500),
            SliceJumpKind::Latest,
            "last_read 已是最后一条时不存在未读边界"
        );
    }

    /// 解析 `slice_jump` 回包 key：必须带会话 / generation / 种类 / attempt。
    #[test]
    fn slice_jump_extra_has_generation_kind_and_attempt() {
        assert_eq!(
            parse_slice_jump_extra("slice_jump:-100:4:l:9"),
            Some((-100, 4, SliceJumpKind::Latest, 9))
        );
        assert_eq!(
            parse_slice_jump_extra("slice_jump:7:5:u:12"),
            Some((7, 5, SliceJumpKind::Unread, 12))
        );
        assert_eq!(parse_slice_jump_extra("slice_jump:7:5:x:1"), None);
        assert_eq!(parse_slice_jump_extra("chat_history:7:5:o:1"), None);
    }

    /// 置底只发一条最新页请求，回包整窗替换并贴底；中间未加载的消息一条都不请求。
    #[test]
    fn bottom_jump_fetches_latest_slice_once_without_loading_path() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        seed_chat_state(&mut app, 7, 0, 1000, 1000);
        app.messages = (100..=140).map(|id| text_message(id, id)).collect();
        app.history = HistoryPaging {
            anchor: 100,
            has_more: true,
            newest: 140,
            has_more_newer: true,
            generation: 2,
            ..HistoryPaging::default()
        };
        app.requested_slices.insert((7, 900));

        app.jump_to_bottom(Some(130));

        let keys = pending_keys(&app);
        let jump_keys: Vec<&String> = keys
            .iter()
            .filter(|key| key.starts_with("slice_jump:7:"))
            .collect();
        assert_eq!(jump_keys.len(), 1, "只应发一条整窗切片请求：{keys:?}");
        assert!(
            jump_keys[0].starts_with("slice_jump:7:3:l:"),
            "最新页请求要换代并标明 Latest：{jump_keys:?}"
        );
        assert!(
            !keys.iter().any(|key| key.starts_with("chat_history:")),
            "置底不能沿路径逐页发普通翻页请求：{keys:?}"
        );
        assert_eq!(app.history.generation, 3);
        assert!(app.history.slice_jump.is_some());
        assert!(app.requested_slices.is_empty(), "旧的待跳转去重表要清掉");
        assert_eq!(app.messages.len(), 41, "回包到达前保留旧窗口");

        let key = jump_keys[0].clone();
        app.handle_update(slice_reply(7, &key, 961..=1000));

        let ids: Vec<i64> = app.messages.iter().map(|message| message.id).collect();
        assert_eq!(ids, (961..=1000).collect::<Vec<_>>());
        assert!(
            !app.history.has_more_newer,
            "回包已经含最后一条，不再有更新页"
        );
        assert!(app.message_detail.force_bottom, "回包落地后贴到底");
        assert!(app.history.slice_jump.is_none());
        assert!(
            !pending_keys(&app)
                .iter()
                .any(|key| key.starts_with("chat_history:")),
            "整窗替换后不会自动沿路径继续补页"
        );
    }

    /// 底部有大量未读时：先整窗跳到未读边界切片，再点一次才整窗跳最新页；
    /// 两次都只发一条请求，中间页保持未加载（不是逐页拼过去）。
    #[test]
    fn bottom_jump_with_many_unread_replaces_slices_instead_of_paging_path() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        seed_chat_state(&mut app, 7, 500, 500, 1000);
        app.messages = (100..=140).map(|id| text_message(id, id)).collect();
        app.history = HistoryPaging {
            anchor: 100,
            has_more: true,
            newest: 140,
            has_more_newer: true,
            generation: 4,
            ..HistoryPaging::default()
        };

        app.jump_to_bottom(Some(130));

        let keys = pending_keys(&app);
        let unread_key = keys
            .iter()
            .find(|key| key.starts_with("slice_jump:7:5:u:"))
            .cloned()
            .unwrap_or_else(|| panic!("应先请求未读边界切片：{keys:?}"));
        assert_eq!(
            keys.iter()
                .filter(|key| key.starts_with("slice_jump:") || key.starts_with("chat_history:"))
                .count(),
            1,
            "一次置底只发一条历史请求：{keys:?}"
        );
        assert!(app.message_detail.pending_unread);
        assert!(!app.message_detail.force_bottom, "未读边界用目标定位接管");

        // 回包：未读边界附近 40 条（含 500 之后的新消息），不是 500 页全部内容。
        app.handle_update(slice_reply(7, &unread_key, 481..=520));
        clear_sent_queue(&mut app);

        let ids: Vec<i64> = app.messages.iter().map(|message| message.id).collect();
        assert_eq!(ids, (481..=520).collect::<Vec<_>>());
        assert!(app.message_detail.pending_unread);
        assert!(
            app.history.has_more_newer,
            "未读边界之后还有未加载的更新消息"
        );
        assert!(app.history.slice_jump.is_none());
        assert_eq!(
            crate::ui::pages::message::jump::unread_marker(&ids, 500, 500)
                .map(|marker| marker.before_message_id),
            Some(501),
            "未读分隔应落在第一条未读（501）"
        );

        // 再点一次：窗口已含未读（520 > 500），直接整窗跳最新页。
        app.jump_to_bottom(Some(515));
        let keys = pending_keys(&app);
        let latest_key = keys
            .iter()
            .find(|key| key.starts_with("slice_jump:7:6:l:"))
            .cloned()
            .unwrap_or_else(|| panic!("应直接请求最新页切片：{keys:?}"));
        assert_eq!(
            keys.iter()
                .filter(|key| key.starts_with("slice_jump:") || key.starts_with("chat_history:"))
                .count(),
            1,
            "第二次置底仍只发一条请求：{keys:?}"
        );

        app.handle_update(slice_reply(7, &latest_key, 961..=1000));
        let ids: Vec<i64> = app.messages.iter().map(|message| message.id).collect();
        assert_eq!(ids, (961..=1000).collect::<Vec<_>>());
        assert!(!app.history.has_more_newer);
        assert!(!app.message_detail.pending_unread);
        assert!(app.message_detail.force_bottom);
        assert!(
            !pending_keys(&app)
                .iter()
                .any(|key| key.starts_with("chat_history:")),
            "跳到最新页后不能把中间 521..960 顺手全加载：{keys:?}"
        );
    }

    /// 迟到的旧 attempt 回包不能覆盖已经发起的新的整窗跳转。
    #[test]
    fn stale_slice_jump_response_is_ignored() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        seed_chat_state(&mut app, 7, 0, 1000, 1000);
        app.messages = (100..=140).map(|id| text_message(id, id)).collect();
        app.history = HistoryPaging {
            newest: 140,
            has_more_newer: true,
            generation: 2,
            ..HistoryPaging::default()
        };

        app.jump_to_bottom(Some(130));
        let first_key = pending_keys(&app)
            .into_iter()
            .find(|key| key.starts_with("slice_jump:"))
            .expect("first slice key");
        // 用户又点了消息跳转（或切走），旧回包已经换代。
        app.load_message_slice(900);
        app.handle_update(slice_reply(7, &first_key, 961..=1000));

        assert_eq!(
            app.messages.first().map(|message| message.id),
            Some(100),
            "旧 generation 的整窗切片回包不能覆盖当前窗口"
        );
        assert!(app.history.slice_jump.is_none());
    }

    /// 目标消息跳转后窗口被替换，再次跳到同一个目标不能被 requested_slices 永久挡住。
    #[test]
    fn message_jump_can_repeat_after_slice_replacement() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        app.history = HistoryPaging {
            generation: 2,
            ..HistoryPaging::default()
        };

        app.load_message_slice(900);
        let first = pending_keys(&app)
            .into_iter()
            .find(|key| key.starts_with("reply_slice:"))
            .expect("first reply_slice key");
        assert_eq!(first, "reply_slice:7:3:900");
        app.replace_with_message_slice(vec![text_message(880, 880)]);
        assert!(app.requested_slices.is_empty());

        app.load_message_slice(900);
        let keys = pending_keys(&app);
        assert!(
            keys.iter().any(|key| key == "reply_slice:7:4:900"),
            "窗口替换后同一目标应能再次请求：{keys:?}"
        );
    }

    /// 窗口替换时用会话最后一条判断是否已到末尾。
    #[test]
    fn slice_replacement_uses_chat_last_message_for_newer_flag() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        seed_chat_state(&mut app, 7, 0, 1000, 300);

        app.replace_with_message_slice(vec![text_message(100, 1), text_message(300, 2)]);
        assert!(!app.history.has_more_newer);

        app.replace_with_message_slice(vec![text_message(100, 1), text_message(299, 2)]);
        assert!(app.history.has_more_newer);
    }

    /// 向下补页在收到末尾那条后把 has_more_newer 落定为 false，不再多打一页空请求。
    #[test]
    fn newer_page_reaching_chat_last_message_closes_newer_paging() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(7);
        seed_chat_state(&mut app, 7, 0, 500, 500);
        app.messages = (460..=499).map(|id| text_message(id, id)).collect();
        app.history = HistoryPaging {
            anchor: 460,
            newest: 499,
            has_more_newer: true,
            pending: true,
            ..HistoryPaging::default()
        };

        app.merge_messages((500..=500).map(|id| text_message(id, id)).collect());
        app.on_history_page(HistoryDirection::Newer, 1);

        assert_eq!(app.history.newest, 500);
        assert!(!app.history.has_more_newer);
        assert!(!app.history.pending);
    }
}

/// 跳转补页的 `getChatHistory` 参数：(from_message_id, offset, limit)。
///
/// `from_message_id` 必须是**目标消息**：0 表示「最新一页」，跳不到目标；转发来源
/// （forward origin）的源消息 id 也不是目标——是这条链接 / 资源所在会话里的那条消息。
/// offset 取负表示额外带上更新的消息，limit 必须 ≥ -offset（页大小 40 → -20），
/// 窗口因此以目标为中心，目标一定在回包里，消息流才能按实际行高把它居中。
fn jump_slice_params(message_id: i64) -> (i64, i32, i32) {
    (message_id, -(HISTORY_PAGE_LIMIT / 2), HISTORY_PAGE_LIMIT)
}

/// 置底按钮该跳哪段切片（纯逻辑）。
///
/// 当前视口还停在已读区域（下一条不可见消息比 `last_read` 更早）时先跳到未读
/// 边界（`Unread`，回包按第一条未读顶部对齐）；否则直接跳最新一页（`Latest`）。
/// 只有确实存在未读、且未读边界早于最后一条消息时才选 `Unread`。
fn bottom_jump_kind(
    window_ids: &[i64],
    visible_max_id: Option<i64>,
    unread: i32,
    last_read: i64,
    last_message_id: i64,
) -> SliceJumpKind {
    if unread <= 0 || last_read <= 0 || (last_message_id > 0 && last_read >= last_message_id) {
        return SliceJumpKind::Latest;
    }
    let next_after_visible = visible_max_id.and_then(|visible| {
        window_ids
            .iter()
            .copied()
            .find(|id| *id > visible)
            .or(Some(visible))
    });
    let next_after_visible = next_after_visible.or_else(|| window_ids.last().copied());
    match next_after_visible {
        Some(id) if id < last_read => SliceJumpKind::Unread,
        _ => SliceJumpKind::Latest,
    }
}

// ───────────────────────── 分页推进纯逻辑（可单测） ─────────────────────────

/// 一页 `getChatHistory` 回到本地后的分页推进结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HistoryAdvance {
    /// 下一页的锚点 = 合并这一页之后本地最老的消息 id（没推进时保持原锚点）。
    anchor: i64,
    /// 是否还有更早的历史可翻。
    has_more: bool,
    /// 连续「只回锚点、没有带回旧消息」的页数。
    stalls: u32,
}

/// 一页历史的分页推进（纯函数，便于单测）。
///
/// `anchor` 是本页请求的 `from_message_id`（0 = 首屏最新一页），`oldest` 是合并本页之后
/// 本地最老的消息 id，`returned` 是本页返回条数。TDLib 的返回值**包含 anchor 本身**，
/// 所以「合并后最老一条没有比锚点更靠前」= 这一页没带回任何旧消息
/// （常见于只从本地缓存切片，或锚点被删除的边缘情况）。
fn advance_history(
    anchor: i64,
    oldest: i64,
    returned: usize,
    limit: i32,
    stalls: u32,
) -> HistoryAdvance {
    if returned == 0 {
        // 空页：再往前确实没有消息了（锚点被删时 TDLib 也会照样返回更早的消息）。
        return HistoryAdvance {
            anchor,
            has_more: false,
            stalls,
        };
    }
    let full = returned >= limit.max(1) as usize;
    // 合并后最老一条比锚点更靠前：这一页真的带回了旧消息。
    let progressed = oldest > 0 && (anchor == 0 || oldest < anchor);
    let next_anchor = if progressed { oldest } else { anchor };
    if full && progressed {
        return HistoryAdvance {
            anchor: next_anchor,
            has_more: true,
            stalls: 0,
        };
    }
    if progressed {
        // 不满一页但确实带回了旧消息：TDLib 可能只是先回了本地缓存的一片。
        // 不能据此直接判定到顶；继续从新的最旧一条往回问，直到连续几页都没有
        // 新增，才由 `stalls` 落定会话开头。
        return HistoryAdvance {
            anchor: next_anchor,
            has_more: true,
            stalls: 0,
        };
    }
    // 不满一页、也没带回旧消息（常见的「只回了锚点」），或者满页却没有新增：
    // 不能据此判定到底，但也不能无限重试——连续空转几次后才认为到顶。
    let stalls = stalls.saturating_add(1);
    HistoryAdvance {
        anchor: next_anchor,
        has_more: stalls < HISTORY_STALL_ROUNDS,
        stalls,
    }
}

/// 首屏第 `attempts` 次发送之后，下一次退避补发还要等多久（秒）；`None` = 不再补发。
fn first_page_backoff(attempts: u32) -> Option<f64> {
    let index = attempts.saturating_sub(1) as usize;
    HISTORY_FIRST_RETRY_BACKOFF.get(index).copied()
}

#[cfg(test)]
mod paging_tests {
    use super::*;

    #[test]
    fn full_page_advances_anchor_and_keeps_more() {
        // 从 1000 往前要一页：合并后最老 961、满页 → 还有更早的，锚点推进到 961。
        let advance = advance_history(
            1000,
            961,
            HISTORY_PAGE_LIMIT as usize,
            HISTORY_PAGE_LIMIT,
            2,
        );
        assert_eq!(
            advance,
            HistoryAdvance {
                anchor: 961,
                has_more: true,
                stalls: 0
            }
        );
    }

    #[test]
    fn short_page_with_progress_keeps_looking_for_more() {
        // 不满一页但带回了旧消息（960 < 1000）：可能只是 TDLib 的本地缓存片段，
        // 不能直接判定到顶，要继续从新的最旧一条往回问。
        let advance = advance_history(1000, 960, 5, HISTORY_PAGE_LIMIT, 2);
        assert_eq!(
            advance,
            HistoryAdvance {
                anchor: 960,
                has_more: true,
                stalls: 0
            }
        );
    }

    #[test]
    fn anchor_only_page_is_inconclusive_then_bounded() {
        // 只回了锚点自己（returned = 1、oldest == anchor）：不能据此判定到底。
        let first = advance_history(1000, 1000, 1, HISTORY_PAGE_LIMIT, 0);
        assert!(first.has_more, "只回锚点不应判定到顶");
        assert_eq!(first.anchor, 1000);
        assert_eq!(first.stalls, 1);
        // 连续空转达到上限才落定为到顶，并且上限一定生效（不会无限重试同一页）。
        let mut stalls = first.stalls;
        let mut steps = 1;
        loop {
            let advance = advance_history(1000, 1000, 1, HISTORY_PAGE_LIMIT, stalls);
            stalls = advance.stalls;
            steps += 1;
            assert_eq!(advance.anchor, 1000, "没新增时锚点不应移动");
            if !advance.has_more {
                break;
            }
            assert!(steps < 10, "空转上限没有生效");
        }
        assert_eq!(stalls, HISTORY_STALL_ROUNDS);
        assert_eq!(steps, HISTORY_STALL_ROUNDS);
    }

    #[test]
    fn empty_page_ends_history_without_moving_anchor() {
        let advance = advance_history(500, 400, 0, HISTORY_PAGE_LIMIT, 1);
        assert_eq!(
            advance,
            HistoryAdvance {
                anchor: 500,
                has_more: false,
                stalls: 1
            }
        );
    }

    #[test]
    fn first_screen_advances_anchor_from_zero() {
        // 首屏（anchor = 0）满页：下一屏从合并后的最老一条继续。
        let full = advance_history(0, 900, HISTORY_PAGE_LIMIT as usize, HISTORY_PAGE_LIMIT, 0);
        assert_eq!(
            full,
            HistoryAdvance {
                anchor: 900,
                has_more: true,
                stalls: 0
            }
        );
        // 首屏不满页：继续补页，不能直接当成到底。
        let short = advance_history(0, 900, 3, HISTORY_PAGE_LIMIT, 0);
        assert!(short.has_more);
        assert_eq!(short.anchor, 900);
    }

    #[test]
    fn first_page_backoff_is_300_600_then_stop() {
        assert_eq!(first_page_backoff(1), Some(0.3));
        assert_eq!(first_page_backoff(2), Some(0.6));
        assert_eq!(first_page_backoff(3), None);
    }

    /// 首屏空回包的有界重试总预算（退避之和 + 最后的落定等待）不超过约 1 秒。
    #[test]
    fn empty_first_page_retry_budget_stays_under_one_second() {
        let budget: f64 =
            HISTORY_FIRST_RETRY_BACKOFF.iter().sum::<f64>() + HISTORY_FIRST_SETTLE_SECS;
        assert!(budget <= 1.0, "空首屏重试总预算 {budget}s 超过 1 秒");
    }
}

/// 收集回应里以频道 / 群组身份出现的负 chat id。
pub(super) fn collect_reaction_chat_ids<'a>(
    reactions: impl IntoIterator<Item = &'a crate::store::message::Reaction>,
    out: &mut HashSet<i64>,
) {
    for reaction in reactions {
        for id in &reaction.recent_senders {
            if *id < 0 {
                out.insert(*id);
            }
        }
    }
}
