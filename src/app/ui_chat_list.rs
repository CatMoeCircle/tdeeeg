//! 会话列表区域：只负责构造 ChatListHostData、调用组件、分发 ChatListHostAction。
//!
//! 绘制全部在 crate::ui::pages::chat_list_host；本文件保留业务方法
//! （搜索防抖 / 话题列表请求 / 分页排队 / 动作分发）。
//! 约定见 docs/ui-action-contract.md。

use super::*;

use eframe::egui::Ui;

use crate::store::topics::TopicItem;
use crate::ui::layout::title_bar::TitleBarData;
use crate::ui::pages::chat_list;
use crate::ui::pages::chat_list_host::{
    self, ChatListHostAction, ChatListHostData, SearchView, TopicsView,
};

impl App {
    /// 对话列表整块区域（原 chat_list_body）。
    ///
    /// 由 ui_shell 调用：薄封装，只构造快照 → 调组件 → 分发动作。
    pub(crate) fn chat_list_body(&mut self, ui: &mut Ui) {
        let route_is_chats = self.route == Route::Chats;
        let route_title = self.route_title();
        self.chat_list_body_for(ui, route_is_chats, route_title);
    }

    /// 同 [`Self::chat_list_body`]，但由调用方显式指定路由态：底部导航整页滑动时，
    /// 旧页 / 新页可能不是当前 `self.route`，会话列表仍要按正常列表绘制。
    pub(crate) fn chat_list_body_for(
        &mut self,
        ui: &mut Ui,
        route_is_chats: bool,
        route_title: &'static str,
    ) {
        // 顶部搜索：输入防抖（业务判定留在 App）。
        let now = self.clock;
        let full_width = self.narrow_layout(ui.ctx());
        // Android 竖屏窄布局判定与顶部栏所需快照先取好：下面 topics 的 &mut 借用会持续到
        // topics_view 用完，期间不能再调 &self 方法（H11 缩小借用作用域）。
        let android_portrait = self.android_portrait_chrome_layout(ui.ctx(), full_width);
        let android_top_inset = self.android_portrait_top_inset(ui.ctx(), full_width);
        let title_connection = self.connection.status_text();
        let title_drag_id = self.drag_zone_id();
        self.search_tick(now);
        let search_debouncing = self.search.debounce_at.is_some();

        // 话题面板：先按需判定展示形态并确保首屏话题已请求（原 chat_topics_panel 里做）。
        if let Some(panel_chat) = self.topics.panel {
            let mode = self.topic_mode(panel_chat);
            self.ensure_topic_list(panel_chat, mode.is_direct_messages);
        }

        // 分组过滤缓存借出（纯 UI 缓存），渲染后原样写回。
        let mut filters: Vec<chat_list_host::ChatListFilterCache> =
            std::mem::take(&mut self.chat_filters)
                .into_iter()
                .map(|cache| chat_list_host::ChatListFilterCache {
                    valid: cache.valid,
                    tab: cache.tab,
                    revision: cache.revision,
                    query: cache.query,
                    folder: cache.folder,
                    ids: cache.ids,
                })
                .collect();
        // 组件状态跨帧保留（分组未读汇总的缓存挂在里面）：借出 → 画 → 放回。
        let mut state = std::mem::take(&mut self.chat_list_ui);
        let archive_pos = self
            .settings
            .archive_position
            .effective_for_layout(full_width);
        let (archive_preview, archive_unread) =
            if archive_pos == crate::settings::ArchivePosition::Top && self.archive_count > 0 {
                archive_summary(&self.chats)
            } else {
                (String::new(), 0)
            };
        let use_music = self
            .music_player
            .as_ref()
            .is_some_and(|player| player.current().is_some());
        let birthday_missing = self.server.profile.birthday.is_none();
        let photo_missing = self.self_photo.is_none();
        let suggestion = self
            .account_suggestions
            .current(birthday_missing, photo_missing);
        let topic_chat = self.topics.panel.or(self.topics.panel_last);
        let member_count = topic_chat
            .and_then(|chat_id| self.chats.get(chat_id))
            .and_then(|item| item.supergroup_id)
            .and_then(|id| self.membership.supergroup(id))
            .map(|info| info.member_count);
        let panel_active = self
            .topics
            .current
            .filter(|topic| topic.chat_id == topic_chat.unwrap_or(0))
            .map(|topic| topic.id);
        let account_id = self.accounts.active_id().to_string();
        let (panel, panel_last, panel_search, panel_query, panel_search_focus, topic_lists) = {
            let topics = &mut self.topics;
            (
                topics.panel,
                topics.panel_last,
                topics.panel_search,
                &mut topics.panel_query,
                &mut topics.panel_search_focus,
                &topics.lists,
            )
        };
        let empty_topics: [TopicItem; 0] = [];
        let topic_list = topic_chat.and_then(|chat_id| topic_lists.get(&chat_id));
        let topics_view = TopicsView {
            panel,
            panel_last,
            items: topic_list
                .map(|list| list.items.as_slice())
                .unwrap_or(&empty_topics),
            loading: topic_list.map(|list| list.loading).unwrap_or(true),
            loaded: topic_list.map(|list| list.loaded).unwrap_or(false),
            is_direct_messages: topic_list
                .map(|list| list.is_direct_messages)
                .unwrap_or(false),
            active: panel_active,
            search_open: panel_search,
            query: &mut *panel_query,
            search_focus: &mut *panel_search_focus,
            member_count,
        };

        // Android 竖屏窄布局：原标题栏（状态 emoji / TDEEEG / 故事堆叠 / 更多菜单）下放到
        // 对话列表顶部。桌面窄窗与 Android 横屏（平板 / 手机横屏）不传，标题栏仍由
        // App::title_bar 画在根布局里。
        let android_title_bar = if android_portrait {
            let me = self.self_user_id.and_then(|id| self.users.get(&id));
            Some(TitleBarData {
                // Android 竖屏下放顶部栏：加高并放大内容（桌面标题栏 / Android 横屏不受影响）。
                height: crate::ui::layout::title_bar::ANDROID_PORTRAIT_HEIGHT,
                android_portrait: true,
                // Android 无原生 caption / 窗口按钮，也不显示头像位置组。
                native_caption: false,
                window_controls: false,
                avatar_in_titlebar: false,
                profile_name: &self.profile.0,
                profile_accent: self.profile.2,
                profile_photo: self.self_photo.as_ref(),
                premium: me.map(|user| user.is_premium).unwrap_or(false),
                emoji_status: me.and_then(|user| user.emoji_status),
                connection: title_connection.as_deref(),
                // 窄屏一级页右上角的「更多」按钮（菜单含下载 / 夜间模式）随标题栏整行一起下放。
                downloads_button: true,
                downloads_open: self.downloads_open,
                update_version: self
                    .settings
                    .advanced
                    .update_prompt
                    .then(|| {
                        self.app_update
                            .available
                            .as_ref()
                            .map(|f| f.version.as_str())
                    })
                    .flatten(),
                caption_controls_left: None,
                debug: self.settings.advanced.debug_mode.then(|| {
                    let stats = self.perf.stats();
                    crate::ui::layout::debug_hud::DebugHudData {
                        cpu_percent: stats.cpu_percent,
                        mem_bytes: stats.mem_bytes,
                        frame_ms: stats.frame_ms,
                        uptime: stats.uptime,
                        pid: stats.pid,
                        cores: stats.cores,
                    }
                }),
                drag_id: title_drag_id,
            })
        } else {
            None
        };

        let mut data = ChatListHostData {
            chats: &self.chats,
            folder_tabs: &self.folder_tabs,
            active_tab: &mut self.active_tab,
            settings: &self.settings,
            theme: &self.theme,
            account_id: &account_id,
            route_is_chats,
            route_title,
            query: &mut self.query,
            search_mode: self.search_mode,
            search_focus: &mut self.search_focus,
            search_bar: &mut self.search_bar,
            search_swap: &mut self.search_swap,
            search_debouncing,
            search: SearchView {
                category: self.search.category,
                highlight: self.search.highlight,
                loading: self.search.loading,
                loading_more: self.search.loading_more,
                has_more: self.search.has_more,
                query_empty: self.search.query.trim().is_empty(),
                sections: &self.search.sections,
                messages: &self.search.messages,
                posts: &self.search.posts,
                posts_limits_ready: self.search.posts_limits_ready,
            },
            clock: self.clock,
            selected_chat: self.selected_chat,
            music: if use_music {
                self.music_player.as_mut()
            } else {
                None
            },
            music_shown: use_music,
            suggestion,
            content_card: self.content_card,
            pane_left: self.pane_left,
            full_width,
            folder_swipe: &mut self.folder_swipe,
            folder_swipe_enabled: true,
            scroll_switch: &mut self.scroll_switch,
            filters: &mut filters,
            archive_count: self.archive_count,
            archive_preview: &archive_preview,
            archive_unread,
            loading: self.chat_list_loading && self.chats.len() == 0,
            topics: topics_view,
            title_bar: android_title_bar,
            top_safe: android_top_inset,
        };
        let output = chat_list_host::show(ui, &mut state, &mut data);
        drop(data);
        self.chat_list_ui = state;

        // 分组过滤缓存写回（纯缓存，内容由组件维护）。
        self.chat_filters = filters
            .into_iter()
            .map(|cache| ChatListFilterCache {
                valid: cache.valid,
                tab: cache.tab,
                revision: cache.revision,
                query: cache.query,
                folder: cache.folder,
                ids: cache.ids,
            })
            .collect();
        // 搜索页读的是输入框的实时文本（同帧同步）。
        self.search.query = self.query.clone();

        // 播放器事件（音乐条内部产生）走原有分发。
        for event in output.music_events.clone() {
            self.handle_music_player_event(event);
        }
        // 动作分发。
        for action in output.actions {
            self.handle_chat_list_action(ui.ctx(), action);
        }
        // 列表到底补页：只排队，请求由 pump_queue 发。
        self.chat_list_paging_after(output.at_bottom);
    }

    /// 会话列表页动作 → 原有 App 方法。
    fn handle_chat_list_action(&mut self, ctx: &egui::Context, action: ChatListHostAction) {
        match action {
            ChatListHostAction::OpenChat(id) => self.open_chat_from_list(id),
            ChatListHostAction::ReadChatPrompt { chat_id, prompt } => match prompt {
                chat_list::ChatReadPrompt::Mentions => {
                    self.request_read_chat_prompt(chat_id, true, false);
                }
                chat_list::ChatReadPrompt::Reactions => {
                    self.request_read_chat_prompt(chat_id, false, true);
                }
            },
            ChatListHostAction::OpenMessage(chat_id, message_id) => {
                // 列表搜索结果点消息：先回根页，再打开会话并定位到目标消息。
                self.open_chat_jump_to_message_from_root(chat_id, message_id);
            }
            ChatListHostAction::EnterSearch => self.enter_search_mode(),
            ChatListHostAction::ExitSearch => self.exit_search_mode(),
            // 「新建会话」菜单还没迁移，保留原提示。
            ChatListHostAction::NewChat => crate::ui::components::toast::info("新建会话（待实现）"),
            ChatListHostAction::SelectSearchCategory(index) => self.search_select_category(index),
            ChatListHostAction::PostsSearch => self.search_posts_now(),
            ChatListHostAction::SearchLoadMore => self.search_load_more(),
            ChatListHostAction::PostsPremium => {
                crate::ui::components::toast::info("SearchPostsPremium")
            }
            ChatListHostAction::OpenStories(chat_id) => self.open_stories_for_chat(chat_id),
            // 话题面板自带 0.25s 右侧滑入 / 滑出过渡，不能再叠一层整页抓帧。
            ChatListHostAction::TopicBack => self.close_topic_panel(),
            // 页头放大镜：展开 / 收起话题搜索框。
            ChatListHostAction::ToggleTopicSearch => {
                self.topics.panel_search = !self.topics.panel_search;
                self.topics.panel_search_focus = self.topics.panel_search;
                if !self.topics.panel_search {
                    self.topics.panel_query.clear();
                }
            }
            // 「⋯」菜单里的刷新：丢掉缓存重新拉首屏。
            ChatListHostAction::TopicRefresh(chat_id) => {
                let is_dm = self.topic_mode(chat_id).is_direct_messages;
                self.topics.lists.remove(&chat_id);
                self.ensure_topic_list(chat_id, is_dm);
            }
            // 回到会话「全部消息」视图；话题面板保持打开。
            ChatListHostAction::TopicAllMessages(chat_id) => {
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Forward,
                    move |app| app.open_all_messages_from_root(chat_id),
                );
            }
            ChatListHostAction::TopicSelect(topic) => self.request_open_topic_from_root(topic),
            ChatListHostAction::TopicLoadMore(chat_id) => self.load_more_topics(chat_id),
            ChatListHostAction::OpenArchive => {
                self.navigate_root_now(Route::Archived);
            }
            // 下放的顶部栏「更多」菜单：下载条目，与 App::title_bar 的 ToggleDownloads 同一语义。
            ChatListHostAction::ToggleDownloads => self.toggle_downloads(ctx),
            // 下放的顶部栏「更多」菜单：夜间模式，与账户菜单 ToggleTheme 同一逻辑。
            ChatListHostAction::ToggleTheme { origin } => self.toggle_theme(ctx, origin),
            // 下放的顶部栏：头像 / 名称组（桌面窄窗的 titlebar 模式才有）打开账户菜单。
            ChatListHostAction::OpenAccountMenu => self.account_menu_open = true,
            // 下放的顶部栏：更新提示胶囊点击。
            ChatListHostAction::OpenUpdate => self.open_update_page(ctx),
            ChatListHostAction::SuggestionOpen => self.open_account_suggestion(ctx),
            ChatListHostAction::SuggestionHide => self.hide_account_suggestion(),
        }
    }

    /// 列表/文件夹分页排队（原 chat_list_page 末尾的业务判定）。
    fn chat_list_paging_after(&mut self, at_bottom: bool) {
        // 示例数据构建没有 TDLib：不排队补页，也不给文件夹标签排 chatListFolder 请求。
        if self.mock || !at_bottom {
            return;
        }
        // 到底再拉一批：同一方向已有排队时
        // 不重复 push，避免停在底部时每帧都排一页。
        if !self.chat_list_exhausted
            && self.chat_list_pages < crate::app::CHAT_PAGES_WITHOUT_PROGRESS
            && !self.pending_chat_pages.iter().any(|archived| !archived)
        {
            self.pending_chat_pages.push(false);
        }
        // 文件夹标签页：每个 TDLib ChatList 独立分页。
        if let chat_list::FolderSource::Folder(folder_id) = self.folder_tabs[self.active_tab].source
        {
            let paging = self
                .folder_paging
                .get(&folder_id)
                .copied()
                .unwrap_or_default();
            if !paging.exhausted
                && paging.empty_pages < crate::app::CHAT_PAGES_WITHOUT_PROGRESS
                && !self.pending_folder_pages.contains(&folder_id)
            {
                self.pending_folder_pages.push(folder_id);
            }
        }
    }
}

/// 归档入口行的摘要：最近一条归档会话的预览 + 所有归档会话未读总数。
/// 仅主列表存在归档入口时每帧扫一遍（不克隆整表）。
fn archive_summary(chats: &ChatStore) -> (String, i32) {
    let mut preview = String::new();
    let mut unread = 0_i32;
    let mut first = true;
    chats.for_each_ordered(|item| {
        if !item.archived {
            return;
        }
        unread = unread.saturating_add(item.unread.max(0));
        if first {
            first = false;
            preview = if !item.last_message.trim().is_empty() {
                item.last_message.clone()
            } else {
                item.title.clone()
            };
        }
    });
    (preview, unread)
}
