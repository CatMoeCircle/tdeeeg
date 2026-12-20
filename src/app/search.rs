//! 对话列表顶部全局搜索的数据层。
//!
//! 请求 / 结果组织：
//! - 聊天类分类：空查询走 searchRecentlyFoundChats + getTopChats / getRecommendedChats，
//!   有关键词并发 searchChats(local) / searchContacts / searchChatsOnServer，
//!   按「最近 / 聊天和联系人 / 全局搜索」分段；
//! - 消息类分类（媒体 / 文件 / 链接 / 音乐 / 语音）：searchMessages + filter，
//!   30 条一页，滚到底继续翻页；
//! - 帖子分类：先 getPublicPostSearchLimits，用户点按钮才 searchPublicPosts
//!   （免费额度内 star_count=0，超限按限额付费）。
//!
//! 结果里的会话不一定在本地列表里（服务器搜索 / 消息搜索结果），缺的用 getChat 补拉，
//! 到达后把标题 / 头像填回结果（ensureChat 的对应实现）。

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use super::*;
use crate::store::models::{chat_from_json, int_field, ChatItem};
use crate::tdlib::api::td_api as td;
use crate::tdlib::queue::Priority;
use crate::ui::components::folder_bar::Highlight;
use crate::ui::pages::search_panel::{Category, MessageRow, PostsState, PostsUi};

/// 输入防抖：watch(query) 后 300ms 才发请求。
const DEBOUNCE_SECS: f64 = 0.3;
/// 消息结果一页。
const MESSAGE_PAGE: i32 = 30;
/// 会话搜索结果上限。
const CHAT_LIMIT: i32 = 50;
/// 分类高亮滑动时长。
const HIGHLIGHT_SECS: f64 = 0.22;

/// 全局搜索状态（只保存展示数据，请求都走 App 的队列）。
#[derive(Debug, Default)]
pub struct GlobalSearch {
    /// 输入框内容（= App::query）
    pub query: String,
    /// 当前分类下标（search_panel::Category::index）
    pub category: usize,
    /// 上次真正发起搜索的词（输入与它不同 = 还在防抖）
    pub committed: String,
    /// 防抖起点（帧时钟秒）；None = 已消化
    pub debounce_at: Option<f64>,
    /// 请求代号：切分类 / 改查询就递增，旧回包按代号丢弃
    pub generation: u64,
    /// 当前代号还没回来的请求数
    pub pending: usize,
    pub loading: bool,
    pub loading_more: bool,
    pub has_more: bool,
    pub next_offset: String,
    /// 分段槽位：rank -> (标题, 会话 id)；rank 决定展示顺序（push 顺序）
    slots: BTreeMap<u8, (String, Vec<i64>)>,
    /// getChat 补拉回来的会话（服务器搜索 / 消息结果里的陌生会话）
    pub extra_chats: HashMap<i64, ChatItem>,
    /// 已发过 getChat 的会话（避免每帧重发）
    requested_chats: HashSet<i64>,
    /// 展开后的分段（给 UI 直接读，不在每帧重建）
    pub sections: Vec<(String, Vec<ChatItem>)>,
    /// searchMessages 原始行（标题 / 头像在 rebuild 时按会话缓存补齐）
    pub raw_messages: Vec<MessageRow>,
    pub messages: Vec<MessageRow>,
    pub posts: PostsUi,
    pub posts_limits_ready: bool,
    /// 已提交的帖子搜索词（翻页必须复用，避免用新文本续查旧 offset）
    pub posts_query: String,
    pub highlight: Highlight,
    pub highlight_started: f64,
}

impl GlobalSearch {
    fn reset_results(&mut self) {
        self.slots.clear();
        self.sections.clear();
        self.raw_messages.clear();
        self.messages.clear();
        self.has_more = false;
        self.next_offset.clear();
        self.loading_more = false;
        self.requested_chats.clear();
        self.posts = PostsUi::default();
        self.posts_limits_ready = false;
        self.posts_query.clear();
    }

    /// 写一个分段槽位；append = 同一段有第二路请求（本地 + 联系人）。
    fn upsert_slot(&mut self, rank: u8, title: &str, ids: Vec<i64>, append: bool) {
        let entry = self
            .slots
            .entry(rank)
            .or_insert_with(|| (title.to_owned(), Vec::new()));
        entry.0 = title.to_owned();
        if append {
            entry.1.extend(ids);
        } else {
            entry.1 = ids;
        }
        let mut seen = HashSet::new();
        entry.1.retain(|id| seen.insert(*id));
    }
}

/// 解析 gsearch 请求 key：gsearch_<kind>:<...> -> (kind, 尾部片段)。
fn gsearch_key(extra: &str) -> Option<(&str, Vec<&str>)> {
    let rest = extra.strip_prefix("gsearch_")?;
    let mut parts = rest.split(':');
    let kind = parts.next()?;
    Some((kind, parts.collect()))
}

/// 消息搜索分类 -> TDLib filter。
fn message_filter(category: Category) -> Option<td::SearchMessagesFilter> {
    match category {
        Category::Media => Some(td::SearchMessagesFilter::searchMessagesFilterPhotoAndVideo),
        Category::Files => Some(td::SearchMessagesFilter::searchMessagesFilterDocument),
        Category::Links => Some(td::SearchMessagesFilter::searchMessagesFilterUrl),
        Category::Audio => Some(td::SearchMessagesFilter::searchMessagesFilterAudio),
        Category::Voice => Some(td::SearchMessagesFilter::searchMessagesFilterVoiceAndVideoNote),
        _ => None,
    }
}

/// 聊天类分类 -> TDLib type filter。
fn chat_type_filter(category: Category) -> Option<td::SearchChatTypeFilter> {
    match category {
        Category::Channels => Some(td::SearchChatTypeFilter::searchChatTypeFilterChannel),
        Category::Apps => Some(td::SearchChatTypeFilter::searchChatTypeFilterBot),
        _ => None,
    }
}

impl App {
    /// 账户切换 / 重置：搜索态与结果全部清空（搜索栏动画自己会收起）。
    pub(super) fn reset_global_search(&mut self) {
        self.search_mode = false;
        self.search_focus = false;
        self.query.clear();
        self.search = GlobalSearch::default();
        self.search_swap = crate::ui::pages::search_panel::Swap::default();
    }

    /// 进入搜索态：清空旧结果、聚焦输入框、先跑一次空查询。
    pub(super) fn enter_search_mode(&mut self) {
        if self.search_mode {
            return;
        }
        self.search_mode = true;
        self.search_focus = true;
        // 搜索页占满左栏：话题面板（论坛群话题列表）先收起，两者不叠加。
        self.topics.panel = None;
        self.query.clear();
        self.search.query.clear();
        self.search.committed.clear();
        self.search.debounce_at = None;
        self.search.generation = self.search.generation.wrapping_add(1);
        self.search.pending = 0;
        self.search.loading = false;
        self.search.reset_results();
        self.search.highlight = Highlight::at(self.search.category);
        self.start_global_search();
    }

    /// 退出搜索态：清空查询、丢弃在飞结果。
    pub(super) fn exit_search_mode(&mut self) {
        if !self.search_mode {
            return;
        }
        self.search_mode = false;
        self.search_focus = false;
        self.query.clear();
        self.search.query.clear();
        self.search.committed.clear();
        self.search.debounce_at = None;
        self.search.generation = self.search.generation.wrapping_add(1);
        self.search.pending = 0;
        self.search.loading = false;
        self.search.reset_results();
    }

    /// 切分类：高亮滑动 + 立刻重搜（不走防抖）。
    pub(super) fn search_select_category(&mut self, index: usize) {
        if index >= Category::ALL.len() {
            return;
        }
        let previous = self.search.category;
        if previous == index {
            return;
        }
        self.search.highlight = Highlight {
            from: previous,
            to: index,
            t: 0.0,
        };
        self.search.highlight_started = self.clock;
        self.search.category = index;
        self.search.committed = self.search.query.trim().to_owned();
        self.start_global_search();
    }

    /// 分类高亮滑动（SlidingTabBar 指示器 0.22s）。
    pub(super) fn search_advance(&mut self, now: f64) {
        let highlight = &mut self.search.highlight;
        if highlight.from == highlight.to {
            highlight.t = 0.0;
            return;
        }
        let t = ((now - self.search.highlight_started) / HIGHLIGHT_SECS).clamp(0.0, 1.0);
        highlight.t = t as f32;
        if t >= 1.0 {
            highlight.from = highlight.to;
            highlight.t = 0.0;
        }
    }

    /// 输入防抖：查询变了就等 300ms 再发（watch(query) + setTimeout）。
    pub(super) fn search_tick(&mut self, now: f64) {
        if !self.search_mode {
            return;
        }
        self.search_advance(now);
        let query = self.search.query.trim().to_owned();
        if query == self.search.committed {
            self.search.debounce_at = None;
            return;
        }
        match self.search.debounce_at {
            None => self.search.debounce_at = Some(now),
            Some(at) if now - at >= DEBOUNCE_SECS => {
                self.search.debounce_at = None;
                self.start_global_search();
            }
            Some(_) => {}
        }
    }

    /// 发起一次搜索（runSearch(false)）。
    pub(super) fn start_global_search(&mut self) {
        let query = self.search.query.trim().to_owned();
        self.search.committed = query.clone();
        self.search.generation = self.search.generation.wrapping_add(1);
        let generation = self.search.generation;
        self.search.pending = 0;
        self.search.loading = true;
        self.search.loading_more = false;
        self.search.has_more = false;
        self.search.next_offset.clear();
        self.search.slots.clear();
        self.search.raw_messages.clear();
        self.search.messages.clear();
        self.search.sections.clear();
        self.search.requested_chats.clear();

        let category = Category::from_index(self.search.category);
        if self.mock {
            self.demo_global_search(&query, category);
            return;
        }
        match category {
            Category::Posts => {
                // 帖子页只刷新限额；真正搜索由用户点按钮触发（避免误耗免费次数）。
                self.search.loading = false;
                self.search.posts = PostsUi::default();
                // 非 Premium 账号直接展示订阅引导
                // 不去问 getPublicPostSearchLimits，避免无谓的错误回包。
                let premium = self
                    .self_user_id
                    .and_then(|id| self.users.get(&id))
                    .map(|user| user.is_premium)
                    .unwrap_or(false);
                if premium {
                    self.request_posts_limits();
                } else {
                    self.search.posts.state = PostsState::PremiumRequired;
                }
            }
            _ if category.is_chat() => {
                if query.is_empty() {
                    self.push_search_request(
                        generation,
                        format!("gsearch_recent:{generation}"),
                        td::search_recently_found_chats(String::new(), CHAT_LIMIT),
                    );
                    let top_key = format!("gsearch_top:{generation}");
                    match category {
                        Category::Channels => self.push_search_request(
                            generation,
                            top_key,
                            td::get_recommended_chats(),
                        ),
                        Category::Apps => self.push_search_request(
                            generation,
                            top_key,
                            td::get_top_chats(td::TopChatCategory::topChatCategoryBots, 30),
                        ),
                        _ => self.push_search_request(
                            generation,
                            top_key,
                            td::get_top_chats(td::TopChatCategory::topChatCategoryUsers, 30),
                        ),
                    }
                } else {
                    self.search_local_chats(&query, category);
                    let mut local = td::search_chats(query.clone(), CHAT_LIMIT);
                    if let Some(filter) = chat_type_filter(category) {
                        local = local.type_filter(filter);
                    }
                    self.push_search_request(
                        generation,
                        format!("gsearch_local:{generation}"),
                        local,
                    );
                    let mut server = td::search_chats_on_server(query.clone(), CHAT_LIMIT);
                    if let Some(filter) = chat_type_filter(category) {
                        server = server.type_filter(filter);
                    }
                    self.push_search_request(
                        generation,
                        format!("gsearch_server:{generation}"),
                        server,
                    );
                    if category == Category::Chats {
                        self.push_search_request(
                            generation,
                            format!("gsearch_contacts:{generation}"),
                            td::search_contacts(query.clone(), CHAT_LIMIT),
                        );
                    }
                }
            }
            _ => {
                if query.is_empty() && !category.allows_empty_query() {
                    self.search.loading = false;
                    return;
                }
                let mut request = td::search_messages(query, String::new(), MESSAGE_PAGE, 0, 0);
                if let Some(filter) = message_filter(category) {
                    request = request.filter(filter);
                }
                self.push_search_request(generation, format!("gsearch_msgs:{generation}"), request);
            }
        }
        if self.search.pending == 0 {
            self.search.loading = false;
        }
    }

    /// 入队一条搜索请求；只有真正入队（不是去重命中）才计入在飞数。
    fn push_search_request(
        &mut self,
        generation: u64,
        key: String,
        request: impl Into<crate::tdlib::api::TdRequest>,
    ) {
        if self.queue.push(key, Priority::High, request) {
            if generation == self.search.generation {
                self.search.pending += 1;
            }
        }
    }

    /// 本地会话过滤（searchChats 的本地部分；TDLib 也可能把本地命中再回一次，靠去重合并）。
    fn search_local_chats(&mut self, query: &str, category: Category) {
        let needle = query.to_lowercase();
        let mut ids = Vec::new();
        {
            let limit = CHAT_LIMIT as usize;
            self.chats.for_each_ordered(|item| {
                if ids.len() >= limit || item.archived {
                    return;
                }
                if !chat_matches_category(item, category) {
                    return;
                }
                if item.title.to_lowercase().contains(&needle)
                    || item.last_message.to_lowercase().contains(&needle)
                {
                    ids.push(item.id);
                }
            });
        }
        let title = crate::i18n::tr("ChatsAndContacts", "ChatsAndContacts");
        self.search.upsert_slot(1, &title, ids, true);
        self.rebuild_search_sections();
    }

    /// 把槽位里的会话 id 解析成 ChatItem（缺的补 getChat），按 rank 顺序展开成分段。
    fn rebuild_search_sections(&mut self) {
        let category = Category::from_index(self.search.category);
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut missing = Vec::new();
        for (_, (title, ids)) in self.search.slots.iter() {
            let mut rows = Vec::new();
            for id in ids {
                if !seen.insert(*id) {
                    continue;
                }
                let item = self
                    .chats
                    .get(*id)
                    .or_else(|| self.search.extra_chats.get(id))
                    .cloned();
                let Some(item) = item else {
                    missing.push(*id);
                    continue;
                };
                if !chat_matches_category(&item, category) {
                    continue;
                }
                rows.push(item);
            }
            if !rows.is_empty() {
                out.push((title.clone(), rows));
            }
        }
        self.search.sections = out;
        self.request_search_chats(&missing);
    }

    /// 消息结果：把会话标题 / 头像补进行里（服务器搜索的陌生会话靠 getChat）。
    fn rebuild_search_messages(&mut self) {
        let mut missing = Vec::new();
        // 就地改完写回，不整表复制（H11）。
        let mut rows = std::mem::take(&mut self.search.raw_messages);
        for row in rows.iter_mut() {
            let chat = self
                .chats
                .get(row.chat_id)
                .or_else(|| self.search.extra_chats.get(&row.chat_id));
            match chat {
                Some(chat) => {
                    row.chat_title = chat.title.clone();
                    row.accent = chat.accent;
                    row.photo = chat.photo.clone();
                }
                None => missing.push(row.chat_id),
            }
        }
        rows.retain(|row| !row.chat_title.is_empty() || !missing.contains(&row.chat_id));
        self.search.messages = rows;
        self.request_search_chats(&missing);
    }

    /// 结果里缺的会话走 getChat 补拉。
    fn request_search_chats(&mut self, ids: &[i64]) {
        if self.mock {
            return;
        }
        let generation = self.search.generation;
        for id in ids {
            if !self.search.requested_chats.insert(*id) {
                continue;
            }
            let key = format!("gsearch_chat:{id}:{generation}");
            self.queue.push(key, Priority::Normal, td::get_chat(*id));
        }
    }

    /// 公开帖子限额。
    fn request_posts_limits(&mut self) {
        if self.mock {
            return;
        }
        let query = self.search.query.trim().to_owned();
        let generation = self.search.generation;
        let key = format!("gsearch_limits:{generation}");
        if self.queue.push(
            key,
            Priority::High,
            td::get_public_post_search_limits(query),
        ) {
            self.search.pending += 1;
        } else {
            self.search.loading = false;
        }
    }

    /// 用户点「搜索」按钮：免费额度内 star_count=0，否则按限额付费。
    pub(super) fn search_posts_now(&mut self) {
        if Category::from_index(self.search.category) != Category::Posts {
            return;
        }
        let query = self.search.query.trim().to_owned();
        if query.is_empty() {
            return;
        }
        let free = self.search.posts.can_search_free();
        let stars = if free {
            0
        } else {
            self.search.posts.star_count.max(0)
        };
        self.search.posts_query = query.clone();
        self.search.next_offset.clear();
        self.search.has_more = false;
        self.search.slots.clear();
        self.search.raw_messages.clear();
        self.search.messages.clear();
        self.search.posts.state = PostsState::Loading;
        let generation = self.search.generation;
        if self.mock {
            self.search.posts.state = PostsState::Empty;
            return;
        }
        if self.queue.push(
            format!("gsearch_posts:{generation}"),
            Priority::High,
            td::search_public_posts(query, String::new(), MESSAGE_PAGE, stars),
        ) {
            self.search.pending += 1;
        }
    }

    /// 结果区滚到底：消息 / 帖子继续翻页（runSearch(true)）。
    pub(super) fn search_load_more(&mut self) {
        if !self.search.has_more || self.search.loading || self.search.loading_more {
            return;
        }
        let category = Category::from_index(self.search.category);
        let generation = self.search.generation;
        let offset = self.search.next_offset.clone();
        if offset.is_empty() {
            return;
        }
        if category == Category::Posts {
            if self.search.posts.state != PostsState::Results || self.search.posts_query.is_empty()
            {
                return;
            }
            self.search.loading_more = true;
            if !self.queue.push(
                format!("gsearch_posts_more:{generation}"),
                Priority::High,
                td::search_public_posts(self.search.posts_query.clone(), offset, MESSAGE_PAGE, 0),
            ) {
                self.search.loading_more = false;
            }
            return;
        }
        if category.is_chat() {
            return;
        }
        let query = self.search.committed.clone();
        self.search.loading_more = true;
        let mut request = td::search_messages(query, offset, MESSAGE_PAGE, 0, 0);
        if let Some(filter) = message_filter(category) {
            request = request.filter(filter);
        }
        if !self.queue.push(
            format!("gsearch_msgs_more:{generation}"),
            Priority::High,
            request,
        ) {
            self.search.loading_more = false;
        }
    }

    /// 搜索回包统一入口（updates.rs 里按 @extra 前缀转发）。
    pub(super) fn handle_global_search(&mut self, extra: &str, value: &Value) {
        let Some((kind, rest)) = gsearch_key(extra) else {
            return;
        };
        let generation = rest
            .last()
            .and_then(|text| text.parse::<u64>().ok())
            .unwrap_or_default();
        let kind = kind.to_owned();
        if kind != "chat" && generation != self.search.generation {
            // 旧代号的回包：结果与在飞计数都属于新搜索，直接丢弃。
            return;
        }
        match kind.as_str() {
            "recent" | "top" | "local" | "server" | "contacts" => {
                let ids = chat_ids(value);
                let category = Category::from_index(self.search.category);
                match kind.as_str() {
                    "recent" => {
                        let title = crate::i18n::tr("Recent", "最近");
                        self.search.upsert_slot(0, &title, ids, false);
                    }
                    "top" => {
                        let (rank, title) = if category == Category::Channels {
                            (
                                3,
                                crate::i18n::tr("SimilarChannelsTab", "SimilarChannelsTab"),
                            )
                        } else {
                            (1, crate::i18n::tr("Recent", "常用"))
                        };
                        self.search.upsert_slot(rank, &title, ids, false);
                    }
                    "server" => {
                        let title = crate::i18n::tr("GlobalSearch", "SearchPostsTitle");
                        self.search.upsert_slot(2, &title, ids, false);
                    }
                    _ => {
                        // 本地 / 联系人：并入「聊天和联系人」一段。
                        let title = crate::i18n::tr(
                            "ChatsAndContacts",
                            "ChatsAndContacts",
                        );
                        self.search.upsert_slot(1, &title, ids, true);
                    }
                }
                self.rebuild_search_sections();
                self.search_done(generation);
            }
            "msgs" | "msgs_more" => {
                let append = kind == "msgs_more";
                self.collect_search_messages(value, append);
                self.search_done(generation);
            }
            "posts" | "posts_more" => {
                let append = kind == "posts_more";
                self.collect_public_posts(value, append);
                self.search_done(generation);
            }
            "limits" => {
                self.apply_posts_limits(value);
                self.search_done(generation);
            }
            "chat" => {
                let id = rest
                    .first()
                    .and_then(|text| text.parse::<i64>().ok())
                    .unwrap_or_default();
                if let Some(item) = chat_from_json(value) {
                    let id = if item.id != 0 { item.id } else { id };
                    self.search.extra_chats.insert(id, item);
                    self.rebuild_search_sections();
                    self.rebuild_search_messages();
                }
            }
            _ => {}
        }
    }

    /// 请求失败（错误回包 / 队列超时）：收敛加载态，不打扰用户。
    pub(super) fn fail_global_search(&mut self, extra: &str) {
        let Some((kind, rest)) = gsearch_key(extra) else {
            return;
        };
        let generation = rest
            .last()
            .and_then(|text| text.parse::<u64>().ok())
            .unwrap_or_default();
        if kind == "chat" || generation != self.search.generation {
            return;
        }
        if kind == "posts_more" || kind == "msgs_more" {
            self.search.loading_more = false;
        }
        if kind == "limits" || kind == "posts" {
            // 帖子接口不可用（老 TDLib / 未订阅）：退回状态页，界面不转圈。
            self.search.posts.state = if self.search.posts.state == PostsState::Loading {
                PostsState::Idle
            } else {
                self.search.posts.state
            };
        }
        self.search_done(generation);
    }

    /// 一条请求完成：在飞数减一，归零时收敛加载态。
    fn search_done(&mut self, generation: u64) {
        if generation != self.search.generation {
            return;
        }
        self.search.pending = self.search.pending.saturating_sub(1);
        if self.search.pending == 0 {
            self.search.loading = false;
            self.search.loading_more = false;
        }
    }

    /// searchMessages 回包（@type = foundMessages）。
    fn collect_search_messages(&mut self, value: &Value, append: bool) {
        let list: Vec<Value> = value
            .get("messages")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let next = value
            .get("next_offset")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut rows: Vec<MessageRow> = list
            .iter()
            .filter_map(|message| self.message_row_from_json(message))
            .collect();
        if append {
            self.search.raw_messages.append(&mut rows);
        } else {
            self.search.raw_messages = rows;
        }
        self.search.next_offset = next.clone();
        self.search.has_more = !next.is_empty();
        self.rebuild_search_messages();
    }

    /// 公开帖子回包（@type = foundPublicPosts；帖子也是 message）。
    fn collect_public_posts(&mut self, value: &Value, append: bool) {
        if value
            .get("are_limits_exceeded")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            self.search.raw_messages.clear();
            self.search.messages.clear();
            self.search.posts.state = PostsState::LimitInfo;
            if let Some(limits) = value.get("search_limits") {
                let limits = limits.clone();
                self.apply_posts_limits(&limits);
            }
            self.search.has_more = false;
            return;
        }
        if let Some(limits) = value.get("search_limits") {
            let limits = limits.clone();
            self.apply_posts_limits(&limits);
        }
        let list: Vec<Value> = value
            .get("messages")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let next = value
            .get("next_offset")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut rows: Vec<MessageRow> = list
            .iter()
            .filter_map(|message| self.message_row_from_json(message))
            .collect();
        if append {
            self.search.raw_messages.append(&mut rows);
        } else {
            self.search.raw_messages = rows;
        }
        self.search.next_offset = next.clone();
        self.search.has_more = !next.is_empty();
        self.rebuild_search_messages();
        self.search.posts.state = if self.search.messages.is_empty() {
            PostsState::Empty
        } else {
            PostsState::Results
        };
    }

    /// publicPostSearchLimits 回包。
    fn apply_posts_limits(&mut self, value: &Value) {
        let remaining = value
            .get("remaining_free_query_count")
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32;
        let daily = value
            .get("daily_free_query_count")
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32;
        let next_free = value
            .get("next_free_query_in")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let stars = value.get("star_count").and_then(Value::as_i64).unwrap_or(0);
        let current_free = value
            .get("is_current_query_free")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.search.posts = PostsUi {
            state: PostsState::LimitInfo,
            remaining_free: remaining,
            daily_free: daily,
            next_free_in: next_free,
            star_count: stars,
            is_current_query_free: current_free,
        };
        self.search.posts_limits_ready = true;
        self.search.loading = false;
    }

    /// 一条 message JSON -> 结果行（标题 / 头像稍后由会话缓存补）。
    fn message_row_from_json(&self, message: &Value) -> Option<MessageRow> {
        let chat_id = int_field(message, "chat_id").unwrap_or_default();
        let message_id = int_field(message, "id").unwrap_or_default();
        if message_id == 0 {
            return None;
        }
        let date = int_field(message, "date").unwrap_or_default();
        let view =
            crate::store::message::message_from_json_with_chat_title(message, &self.users, None);
        let preview = if view.text.trim().is_empty() {
            preview_fallback(&view)
        } else {
            view.text.trim().chars().take(200).collect()
        };
        let (title, accent, photo, deleted) = self
            .chats
            .get(chat_id)
            .or_else(|| self.search.extra_chats.get(&chat_id))
            .map(|chat| {
                (
                    chat.title.clone(),
                    chat.accent,
                    chat.photo.clone(),
                    chat.deleted,
                )
            })
            .unwrap_or_default();
        Some(MessageRow {
            chat_id,
            message_id,
            chat_title: title,
            deleted,
            preview,
            date,
            accent,
            photo,
        })
    }

    /// 示例数据构建（cargo demo）下的搜索：只做本地过滤，便于界面截图。
    #[cfg(feature = "demo")]
    fn demo_global_search(&mut self, query: &str, category: Category) {
        if category == Category::Posts {
            self.search.loading = false;
            self.search.posts = PostsUi {
                state: PostsState::PremiumRequired,
                ..PostsUi::default()
            };
            return;
        }
        self.search.loading = false;
        if category.is_chat() {
            self.search_local_chats(query, category);
            self.search_done(self.search.generation);
            return;
        }
        let mut rows = Vec::new();
        let needle = query.to_lowercase();
        self.chats.for_each_ordered(|item| {
            if rows.len() >= MESSAGE_PAGE as usize {
                return;
            }
            if !item.last_message.is_empty()
                && (needle.is_empty() || item.last_message.to_lowercase().contains(&needle))
            {
                rows.push(MessageRow {
                    chat_id: item.id,
                    message_id: item.last_message_id,
                    chat_title: item.title.clone(),
                    deleted: item.deleted,
                    preview: item.last_message.clone(),
                    date: item.last_message_date,
                    accent: item.accent,
                    photo: item.photo.clone(),
                });
            }
        });
        self.search.raw_messages = rows;
        self.rebuild_search_messages();
    }

    /// 非 demo 构建没有示例搜索数据。
    #[cfg(not(feature = "demo"))]
    fn demo_global_search(&mut self, _query: &str, _category: Category) {}
}

/// 会话 id 列表（@type = chats）。
fn chat_ids(value: &Value) -> Vec<i64> {
    value
        .get("chat_ids")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(crate::store::models::int_of)
                .collect()
        })
        .unwrap_or_default()
}

/// 搜索结果按分类过滤。
fn chat_matches_category(chat: &ChatItem, category: Category) -> bool {
    match category {
        Category::Chats => true,
        Category::Channels => chat.kind == crate::store::models::ChatKind::Channel,
        Category::Apps => chat.kind == crate::store::models::ChatKind::Bot,
        _ => true,
    }
}

/// 没有文本的消息：按内容类型给一行占位。
fn preview_fallback(view: &crate::store::models::MessageView) -> String {
    use crate::store::message::MessageContent;
    let label = match &view.content {
        MessageContent::Media(media) => match media.media {
            crate::store::message::MediaType::Photo => "AttachPhoto",
            crate::store::message::MediaType::Video => "AttachVideo",
            crate::store::message::MediaType::Animation => "own.web.animations_de9dcfdf",
            crate::store::message::MediaType::Story => "PremiumPreviewStories",
            crate::store::message::MediaType::Paid => "own.legacy.paid_media_a7ef4ad9",
        },
        MessageContent::Rich(_) => "own.legacy.rich_text_8368f027",
        MessageContent::File(file) => {
            if file.audio {
                "AccDescrIVAudio"
            } else {
                "ChatDocument"
            }
        }
        MessageContent::Voice(voice) => {
            if voice.video_note {
                "AttachRound"
            } else {
                "AttachAudio"
            }
        }
        MessageContent::Sticker(_) => "AttachSticker",
        MessageContent::Dice(_) => "own.legacy.dice_2e38ca4d",
        MessageContent::Location(_) => "ChatLocation",
        MessageContent::Contact(_) => "AutodownloadContacts",
        MessageContent::Poll(_) => "PublicPoll",
        MessageContent::Call(_) => "CallsDataUsage",
        MessageContent::Service(_) => "own.legacy.service_message_ab6135fe",
        MessageContent::Text(_) => "",
        MessageContent::Raw(_) | MessageContent::Unsupported(_) => {
            "StarsTransactionFloodskipNumberName"
        }
    };
    // 占位类型名按当前语言取译文（tr("") 查不到 key，会退回中文原文）。
    crate::i18n::tr_owned(label)
}
