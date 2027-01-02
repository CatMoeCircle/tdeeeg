//! Multi-account projections, switching and lifecycle.

use super::*;
use std::cell::RefCell;

/// 非活动账户两次「补 getUser」之间的最小间隔（秒）。
///
/// 账户切换页只在头像缺失时才补请求；没有这道间隔，菜单打开 / 每帧都会重新排队。
const AVATAR_PROBE_INTERVAL: f64 = 30.0;

thread_local! {
    /// 已落盘的账户头像版本：账户 id → `profile_photo.file_id`。
    ///
    /// getMe / updateUser 会反复下发同一张头像，没有这张表就每次都要复制 + 写盘。
    /// 只放内存：进程重启后表是空的，第一次收到 photo 会重写一份（几 KB），
    /// 换来「版本判定」不需要往 accounts.json 里加字段。
    static AVATAR_SYNCED: RefCell<HashMap<String, i32>> = RefCell::new(HashMap::new());
    /// 等落盘的头像文件：`file_id → 账户 id`（updateFile / file 回包只带 file，不带账户）。
    static AVATAR_PENDING: RefCell<HashMap<i32, String>> = RefCell::new(HashMap::new());
    /// 已经为哪个非活动账户要过 getUser（按 egui 时间计时，避免每帧重复排队）。
    static AVATAR_PROBED_AT: RefCell<HashMap<String, f64>> = RefCell::new(HashMap::new());
}

/// 「从本机删除账户」的唯一判定：非当前账户，且还没有登录成功（`logged_in == false`）。
///
/// 已登录账户要走「退出登录」：那条路径会先向 TDLib 发 logOut、关闭 client，再删本地数据；
/// 直接删目录会让 TDLib 在运行时把数据库重建出来，注册表却已经没了。
/// 当前账户的 runtime 正被界面使用，删目录会破坏活动 client，所以一律拒绝。
/// 高级设置页按这个布尔值决定是否画删除入口（V1），App 侧删除动作再判一次。
pub(crate) fn can_remove_local_account(
    entry: &crate::accounts::AccountEntry,
    active_id: &str,
) -> bool {
    entry.id != active_id && !entry.logged_in
}

impl App {
    pub(super) fn capture_projection(&mut self) -> AccountProjection {
        // 资料音乐缓存属于当前账户：切换账户后同一 user id 的列表也不能复用。
        self.invalidate_profile_audios();
        AccountProjection {
            route: self.route,
            profile_root_tab: self.profile_root_tab,
            profile: std::mem::take(&mut self.profile),
            server_settings: std::mem::take(&mut self.server),
            account_suggestions: std::mem::take(&mut self.account_suggestions),
            query: std::mem::take(&mut self.query),
            active_tab: std::mem::take(&mut self.active_tab),
            folder_tabs: std::mem::take(&mut self.folder_tabs),
            chat_folders: std::mem::take(&mut self.chat_folders),
            main_list_position: std::mem::replace(&mut self.main_list_position, -1),
            archive_count: std::mem::take(&mut self.archive_count),
            settings_page: std::mem::replace(&mut self.settings_page, SettingsPage::Home),
            profile_page: self.profile_page.take(),
            detail_history: std::mem::take(&mut self.detail_history),
            profile_origin: self.profile_origin.take(),
            profile_tab: std::mem::take(&mut self.profile_tab),
            contacts: std::mem::take(&mut self.contacts),
            archived_chats: std::mem::take(&mut self.archived_chats),
            chats: std::mem::take(&mut self.chats),
            users: std::mem::take(&mut self.users),
            self_user_id: self.self_user_id.take(),
            contact_ids: std::mem::take(&mut self.contact_ids),
            requested_contact_users: std::mem::take(&mut self.requested_contact_users),
            requested_message_users: std::mem::take(&mut self.requested_message_users),
            requested_message_chats: std::mem::take(&mut self.requested_message_chats),
            member_tags: std::mem::take(&mut self.member_tags),
            messages: std::mem::take(&mut self.messages),
            messages_loaded: std::mem::take(&mut self.messages_loaded),
            chat_list_loading: std::mem::take(&mut self.chat_list_loading),
            history: self.history,
            message_detail: std::mem::take(&mut self.message_detail),
            pinned: std::mem::take(&mut self.pinned),
            selected_chat: self.selected_chat.take(),
            draft: std::mem::take(&mut self.draft),
            draft_emoji_entities: std::mem::take(&mut self.draft_emoji_entities),
            draft_formats: std::mem::take(&mut self.draft_formats),
            chat_actions: std::mem::take(&mut self.chat_actions),
            summaries: std::mem::take(&mut self.summaries),
            membership: std::mem::take(&mut self.membership),
            bot_commands: std::mem::take(&mut self.bot_commands),
            topics: std::mem::take(&mut self.topics),
            self_photo: self.self_photo.take(),
            tdlib_version: std::mem::take(&mut self.tdlib_version),
            chat_list_exhausted: std::mem::take(&mut self.chat_list_exhausted),
            archive_exhausted: std::mem::take(&mut self.archive_exhausted),
            chat_list_pages: std::mem::take(&mut self.chat_list_pages),
            pending_chat_pages: std::mem::take(&mut self.pending_chat_pages),
            debug_profile: self.debug_profile.take(),
            debug_open_chat: self.debug_open_chat.take(),
            profile_synced: std::mem::take(&mut self.profile_synced),
            story_store: std::mem::take(&mut self.story_store),
            story_cards: std::mem::take(&mut self.story_cards),
            story_lists_requested: std::mem::take(&mut self.story_lists_requested),
            story_self_requested: std::mem::take(&mut self.story_self_requested),
        }
    }

    pub(super) fn restore_projection(&mut self, projection: AccountProjection) {
        self.route = projection.route;
        self.profile_root_tab = projection.profile_root_tab;
        self.profile = projection.profile;
        self.server = projection.server_settings;
        self.account_suggestions = projection.account_suggestions;
        self.query = projection.query;
        self.active_tab = projection.active_tab;
        self.folder_tabs = projection.folder_tabs;
        self.chat_folders = projection.chat_folders;
        self.main_list_position = projection.main_list_position;
        self.archive_count = projection.archive_count;
        self.settings_page = projection.settings_page;
        self.profile_page = projection.profile_page;
        self.detail_history = projection.detail_history;
        self.profile_origin = projection.profile_origin;
        self.profile_tab = projection.profile_tab;
        self.contacts = projection.contacts;
        self.archived_chats = projection.archived_chats;
        self.chats = projection.chats;
        self.users = projection.users;
        self.self_user_id = projection.self_user_id;
        self.contact_ids = projection.contact_ids;
        self.requested_contact_users = projection.requested_contact_users;
        self.requested_message_users = projection.requested_message_users;
        self.requested_message_chats = projection.requested_message_chats;
        self.member_tags = projection.member_tags;
        self.messages = projection.messages;
        self.messages_loaded = projection.messages_loaded;
        self.chat_list_loading = projection.chat_list_loading;
        self.history = projection.history;
        self.message_detail = projection.message_detail;
        self.pinned = projection.pinned;
        self.selected_chat = projection.selected_chat;
        self.draft = projection.draft;
        self.draft_emoji_entities = projection.draft_emoji_entities;
        self.draft_formats = projection.draft_formats;
        self.chat_actions = projection.chat_actions;
        self.summaries = projection.summaries;
        self.membership = projection.membership;
        self.bot_commands = projection.bot_commands;
        self.topics = projection.topics;
        self.self_photo = projection.self_photo;
        self.options_loaded = false;
        self.tdlib_version = projection.tdlib_version;
        self.chat_list_exhausted = projection.chat_list_exhausted;
        self.archive_exhausted = projection.archive_exhausted;
        self.chat_list_pages = projection.chat_list_pages;
        self.pending_chat_pages = projection.pending_chat_pages;
        self.debug_profile = projection.debug_profile;
        self.debug_open_chat = projection.debug_open_chat;
        self.profile_synced = projection.profile_synced;
        self.story_store = projection.story_store;
        self.story_cards = projection.story_cards;
        self.story_lists_requested = projection.story_lists_requested;
        self.story_self_requested = projection.story_self_requested;
        // 快照版本必须跟着 store 版本走：否则沿用上一个账户的版本号，本帧不会重建快照。
        self.story_snapshot_version = self.story_store.version().wrapping_sub(1);
        if self.story_store.is_empty() {
            self.story_lists_requested = false;
            self.story_self_requested = false;
        }
        // 会话行元信息（认证 / emoji / 频道私信标）按新账户重新补：旧账户的
        // 「已请求」标记不能带过来，否则新账户的超级群永远不会去 getSupergroup。
        self.requested_chat_supergroups.clear();
        self.requested_chat_users.clear();
        self.chat_meta_revision = 0;
        self.project_profile();
        self.project_privacy();
        self.project_sessions();
        self.project_notifications();
        self.project_folders();
        self.project_proxies();
        self.project_storage();
        self.project_wallet();
        self.project_stars();
        self.project_revenue();
        // 恢复缓存后仍刷新首屏，避免后台错过的 update 让列表/未读数停留旧值。
        self.main_loaded = false;
        // 另一个账户的搜索态 / 结果不能带过来。
        self.reset_global_search();
    }

    /// 清空活动账户的 UI/业务视图状态；TDLib runtime 由调用方保留或交换。
    pub(super) fn reset_account_runtime(&mut self) {
        self.lang_list_requested = false;
        self.lang_pack_pending = None;
        self.proxy_applied = false;
        self.main_loaded = false;
        self.profile = initial_profile();
        // 只复位账号级设置；外观 / 代理 / 语言 / AI 供应商等应用级偏好保持不动。
        crate::settings::AccountSettings::reset(&mut self.settings);
        self.server = crate::settings::server::ServerSettings::default();
        self.account_suggestions.clear();
        self.account_suggestion_seq = 0;
        self.query.clear();
        self.reset_global_search();
        self.draft.clear();
        self.clear_draft_entities();
        self.chat_actions = Default::default();
        // 删除弹窗 / 右键权限 / 待收回包都绑定当前账户：切账户立即丢弃，
        // 否则新账户的队列可能收到旧账户的 chat_id，或在另一个账户执行删除与封禁。
        self.p0_ui = Default::default();
        self.delete_properties_pending = None;
        self.forward_properties_pending = None;
        self.message_menu_props.clear();
        self.message_reactions_available.clear();
        self.profile_bot_targets.clear();
        self.sender_picker = Default::default();
        self.summaries = Default::default();
        // 新账户的同号 chat_id 与旧账户无关：全部翻译的源语言探测缓存整体丢弃。
        self.ai.chat_language.clear();
        self.reset_custom_emoji_runtime();
        self.emoji_status_choices.clear();
        self.emoji_status_choices_requested = false;
        self.requested_chat_supergroups.clear();
        self.requested_chat_users.clear();
        self.chat_meta_revision = 0;
        self.emoji_recent_statuses.clear();
        self.emoji_status_pending = None;
        self.emoji_groups.clear();
        self.emoji_groups_requested = false;
        self.emoji_groups_wanted = false;
        self.emoji_groups_retry_at = 0.0;
        self.emoji_groups_attempts = 0;
        self.emoji_groups_requested_at = 0.0;
        self.emoji_set_requested.clear();
        self.emoji_set_requested_at.clear();
        self.emoji_set_retry_at.clear();
        self.emoji_set_attempts.clear();
        self.emoji_search = Default::default();
        self.emoji_search_query.clear();
        self.emoji_search_keywords_done = false;
        self.emoji_search_stickers_done = false;
        self.route = Route::Chats;
        self.profile_root_tab = false;
        self.mobile_pager.clear();
        self.settings_page = SettingsPage::Home;
        self.close_profile();
        self.wallpaper_apply_previous = None;
        self.detail_history.clear();
        self.profile_origin = None;
        self.profile_tab = 0;
        self.profile_synced = false;
        self.profile_generation_seq = self.profile_generation_seq.wrapping_add(1).max(1);
        self.archived_chats.clear();
        self.chats.clear();
        self.users.clear();
        self.contacts.clear();
        self.messages.clear();
        self.pinned = PinnedState::default();
        self.selected_chat = None;
        self.pending_bot_start = None;
        self.reset_message_detail();
        self.self_user_id = None;
        self.contact_ids.clear();
        self.requested_contact_users.clear();
        self.requested_message_users.clear();
        self.requested_message_chats.clear();
        // full info（壁纸权限位 / Bot 命令）按账户重取：同一 bot user id 可能跨账户复用。
        self.requested_peer_full.clear();
        self.requested_avatar_full.clear();
        self.requested_replies.clear();
        self.requested_rich_full.clear();
        self.requested_slices.clear();
        self.messages_loaded = false;
        self.history = super::HistoryPaging::default();
        self.archive_count = 0;
        crate::ui::components::avatars::reset();
        self.avatar_viewer.reset();
        // 切换账户后 file_id 会指向另一个账户的文件：媒体落盘表必须一起清空，
        // 否则视频 / 音乐会拿旧账户的路径去播放。
        crate::store::media_files::clear();
        // 消息媒体贴图 / 在飞解码 / 下载退避：file_id 只在当前客户端内唯一，必须整体重置。
        crate::ui::pages::message::media_cache::reset();
        // 贴纸 / 动画 WebP / WebM 图集 / 轮廓 / 反应动画渲染器。
        crate::ui::components::sticker::clear_message_media_caches();
        crate::ui::components::emoji::clear_reaction_anim_cache();
        // 资料页动态封面按 story_id 缓存；故事圆环快照 / 展开条同属上一个账号。
        crate::ui::pages::profile_content::reset_story_covers();
        crate::ui::components::story_ring::reset_account_state();
        // 对话背景：已安装清单 / 默认背景来自 TDLib，文档与合成贴图缓存按旧路径清空。
        crate::store::chat_background::reset_account_state();
        crate::ui::components::chat_background::reset_account_caches();
        crate::ui::layout::backdrop::reset_account_caches();
        // 社区对象与弹窗状态都绑定当前账户；community id 可能跨账户复用，
        // 不清理会把上一个账户的社区名称显示到新账户的服务消息里。
        crate::app::community::reset_account_state();
        // 音乐封面缓存键含 file_id / 本地路径。
        crate::ui::pages::music_player::clear_cover_textures();
        // 地图缩略图的 file id 同样是按账号的：切账号必须清掉。
        crate::ui::pages::message::map_view::reset();
        // AI 托管的待回复 / 最近对话 / 限速表绑定上一个账号的 chat_id 与配置：整体丢弃。
        self.ai_takeover = ai_takeover::TakeoverRuntime::new();
        // 故事（Stories）同样是按账号的：旧账户的圆环 / 播放器 / 已看记录
        // 不能留在新账户上，重新连接后再走 loadActiveStories 播种。
        self.story_store.reset();
        self.story_cards.clear();
        self.story_save_pending.clear();
        self.story_viewer.close();
        self.story_media = None;
        self.story_opened = None;
        self.story_lists_requested = false;
        self.story_self_requested = false;
        // 以上完成全部账号级媒体缓存重置：消息媒体 / 贴纸 / 表情 / 头像 / 地图 / 故事 / 背景 / 音乐封面。
        self.chat_folders.clear();
        self.main_list_position = -1;
        self.folder_tabs = chat_list::tabs_from_tdlib(&[], -1);
        self.active_tab = 0;
        self.chat_list_exhausted = false;
        self.archive_exhausted = false;
        self.chat_list_pages = 0;
        self.pending_chat_pages.clear();
        // 列表过滤缓存绑定的是上一个账户的 ChatStore：切账户必须整体丢掉。
        self.chat_filters.clear();
        // 未读汇总缓存绑的是上一个账户的 ChatStore，背景冻结快照绑的是上一个窗口
        // 尺寸 / 内容：两台账户的 revision 计数会从 0 起撞上，必须一起丢。
        self.chat_list_ui = Default::default();
        self.overlay_snapshot = None;
        self.page_transition.clear();
        self.archived_cache = ChatListFilterCache::default();
        self.folder_paging.clear();
        self.pending_folder_pages.clear();
        self.member_tags.clear();
        self.resolved_meta_ids.clear();
        self.messages_meta_dirty = true;
        self.meta_generation = self.entity_generation.wrapping_add(1);
        self.entity_generation = self.meta_generation;
        self.options_loaded = false;
        self.tdlib_version.clear();
        self.self_photo = None;
        self.debug_profile = None;
        self.debug_open_chat = None;
        self.queued_phone = None;
        self.login_settings = LoginSettings::default();
        self.connection = ConnectionState::WaitingForNetwork;
        self.view = AuthView::Splash;
        self.splash_start = std::time::Instant::now();
        self.splash_done = false;
        self.boot_error = None;
    }

    pub(crate) fn accounts(&self) -> &[AccountEntry] {
        self.accounts.records()
    }

    pub(crate) fn active_account_id(&self) -> &str {
        self.accounts.active_id()
    }

    pub(super) fn transition_to_account(&mut self, id: &str, previous: &str, cache_current: bool) {
        // 先把上一个账户的 profile / 壁纸写进它自己的 account.json，再切投影。
        self.save_account_settings_for(previous);
        if cache_current {
            let projection = self.capture_projection();
            self.projection_cache
                .insert(previous.to_owned(), projection);
        }
        self.park_or_close_active_runtime(previous);
        self.add_account = false;
        self.add_account_prev_id = None;
        self.reset_account_runtime();
        // 先加载目标账户自己的资料 / 壁纸，再恢复投影：投影里的服务端快照
        // （project_profile）可以覆盖 account.json 里较旧的字段。
        self.load_account_settings_for(id);
        let projection = self
            .projection_cache
            .remove(id)
            .unwrap_or_else(AccountProjection::empty);
        self.restore_projection(projection);
        self.apply_cached_account_identity(id);
        self.autosave
            .retarget(&self.settings, self.accounts.settings_path(id));
        self.activate_account_runtime(id);
        // AI 会话库 / API Key 都按账户目录存放：切账户后立即重载，不能沿用上一个账户。
        self.ai_ensure_store();
        self.apply_auth_state();
        self.start_inactive_tdlibs();
        self.splash_start = std::time::Instant::now();
        self.splash_done = false;
    }

    fn save_account_settings_for(&mut self, id: &str) {
        let Some(dir) = self.accounts.account_dir(id) else {
            return;
        };
        let scoped = crate::settings::AccountSettings::from_settings(&self.settings);
        if let Err(error) = persist::save_account_settings(&dir, &scoped) {
            eprintln!("[settings] 保存账户设置 {id} 失败: {error}");
        }
    }

    fn load_account_settings_for(&mut self, id: &str) {
        crate::settings::AccountSettings::reset(&mut self.settings);
        let Some(dir) = self.accounts.account_dir(id) else {
            return;
        };
        if let Some(scoped) = persist::load_account_settings(&dir) {
            scoped.apply_to(&mut self.settings);
        }
        self.settings.ai_extra.ensure_defaults();
    }

    /// 启动 / 切换时用 accounts.json 的缓存恢复身份，避免每次都等 getMe。
    pub(super) fn apply_cached_account_identity(&mut self, id: &str) {
        let Some(record) = self.accounts.record(id).cloned() else {
            return;
        };
        if self.self_user_id.is_none() {
            if let Some(tg_id) = record.tg_id {
                self.self_user_id = Some(tg_id);
            }
        }
        // 注册表是账户身份的唯一缓存：后台账户收到的 updateUser 也会写这里，
        // 所以切换回来时以它为准，而不是切走时的旧投影。
        if record.logged_in && (!record.first_name.is_empty() || !record.username.is_empty()) {
            let accent = if self.settings.account_extra.avatar_accent_customized {
                self.settings.account_extra.avatar_accent as u8
            } else {
                record.accent
            };
            self.profile = (record.display_name(), record.username.clone(), accent);
        }
        if self.settings.profile.first_name.is_empty() && record.logged_in {
            self.settings.profile.first_name = record.first_name.clone();
            self.settings.profile.last_name = record.last_name.clone();
            self.settings.profile.username = record.username.clone();
            if !record.phone.is_empty() {
                self.settings.profile.phone = record.phone.clone();
            }
            self.profile_synced = true;
        }
        if self.self_photo.is_none() {
            if let Some(path) = self.accounts.avatar_path(id) {
                if path.exists() {
                    self.self_photo = Some(AvatarPhoto {
                        id: record.tg_id.unwrap_or(0),
                        file_id: 0,
                        file_unique_id: String::new(),
                        mini: None,
                        local_path: Some(path),
                        has_animation: false,
                        animation: None,
                    });
                }
            }
        }
        if record.tg_id.is_some() {
            self.profile_synced = true;
        }
    }

    /// 账户已缓存的本地头像（切换账号前的 gets 侧栏/菜单也显示真实照片）。
    ///
    /// 只返回文件确实存在的条目；TDLib 的下载/解码仍由 avatars 管线负责。
    pub(crate) fn account_photo(&self, id: &str) -> Option<crate::store::models::AvatarPhoto> {
        let path = self.accounts.avatar_path(id)?;
        if !path.exists() {
            return None;
        }
        let tg_id = self
            .accounts
            .record(id)
            .and_then(|record| record.tg_id)
            .unwrap_or(0);
        Some(crate::store::models::AvatarPhoto {
            id: tg_id,
            file_id: 0,
            file_unique_id: String::new(),
            mini: None,
            local_path: Some(path),
            has_animation: false,
            animation: None,
        })
    }

    /// 切换活动账户：按运行策略 park/close 旧 runtime，恢复目标账户内存投影。
    pub(crate) fn switch_account(&mut self, id: &str) -> Result<(), String> {
        if id == self.accounts.active_id() {
            return Ok(());
        }
        self.save_reading_position();
        let previous = self.accounts.active_id().to_owned();
        self.accounts.set_active(id)?;
        self.transition_to_account(id, &previous, true);
        eprintln!("[accounts] 活动账户 {previous} -> {id}（投影缓存 + 加载过渡）");
        Ok(())
    }

    /// 退出登录并移除账户。
    ///
    /// 活动账户不能直接从注册表删除：先切到其它账户（没有就新建一个待登录账户），
    /// 让旧 runtime 进入 inactive map，再由 remove_inactive_account 发送 logOut /
    /// 关闭 client 并删除目录。
    pub(crate) fn logout_account(&mut self, id: &str) -> Result<(), String> {
        if self.accounts.record(id).is_none() {
            return Err(format!("账户不存在: {id}"));
        }
        if self.accounts.active_id() == id {
            let fallback = self
                .accounts
                .records()
                .iter()
                .map(|account| account.id.clone())
                .find(|candidate| candidate != id);
            match fallback {
                Some(next) => self.switch_account(&next)?,
                None => {
                    let new_id = self.accounts.add_pending()?;
                    self.transition_to_account(&new_id, id, true);
                }
            }
        }
        self.remove_inactive_account(id)
    }

    /// 移除非活动账户：先关闭其常驻 client，再删注册表和本地目录。
    pub(crate) fn remove_inactive_account(&mut self, id: &str) -> Result<(), String> {
        let dir = self
            .accounts
            .account_dir(id)
            .ok_or_else(|| "own.appdata.account_not_found".to_owned())?;
        let logged_in = self
            .accounts
            .record(id)
            .map(|r| r.logged_in)
            .unwrap_or(false);
        // true = 目录删除已经交给 core（op=5 带绝对路径，core 先销毁 client 再删目录）。
        let core_handles_removal = match self.inactive_tdlib.remove(id) {
            Some(runtime) => Self::shutdown_runtime(runtime, logged_in, &dir),
            None => false,
        };
        self.accounts.remove(id)?;
        self.projection_cache.remove(id);
        if !core_handles_removal && dir.exists() {
            // 双进程：目录必须由 core 删（TDLib 的文件句柄在 core 进程里，UI 侧直删必然
            // 失败）。op=5 带绝对路径，core 先销毁 client 再删目录，对未知账户幂等成功。
            // 已经有常驻 client 时 shutdown_runtime 已经发过 op=5（core 异步删），这里不再
            // 重复发；账户已 close、UI 侧没有句柄时用进程级连接直接发；没有连接
            // （core 没起来 / 已 dead）才退回 Local 分支。
            #[cfg(feature = "dual-process")]
            match crate::ipc::remove_account_shared(id, &dir) {
                Ok(()) => eprintln!("[accounts] 账户 {id} 的目录已交给 core 删除"),
                Err(error) => {
                    eprintln!(
                        "[accounts] core 删除账户 {id} 目录失败（{error}），按 Local 路径兜底"
                    );
                    remove_account_dir_for_fallback(&dir)?;
                }
            }
            #[cfg(not(feature = "dual-process"))]
            std::fs::remove_dir_all(&dir)
                .map_err(|error| format!("账户已移除，但数据目录删除失败: {error}"))?;
        }
        Ok(())
    }

    /// 删除未登录账户：移除注册表条目与该账户的本地数据目录。
    ///
    /// 只允许未登录、非当前账户（判定统一走 [can_remove_local_account]，见 V1）：
    /// 已登录账户要先「退出登录」，当前账户的 runtime 正被界面使用。
    pub(crate) fn remove_pending_account(&mut self, id: &str) -> Result<(), String> {
        let Some(record) = self.accounts.record(id) else {
            return Err(format!("账户不存在: {id}"));
        };
        if !can_remove_local_account(record, self.accounts.active_id()) {
            return Err(if record.id == self.accounts.active_id() {
                "当前正在使用的账户不能删除".to_string()
            } else {
                "已登录账户需先退出登录再删除".to_string()
            });
        }
        self.remove_inactive_account(id)?;
        eprintln!("[accounts] 已删除未登录账户 {id} 及其本地数据");
        Ok(())
    }

    /// 账户头像落盘：账户切换页每个已登录账户都要能画出自己的照片。
    ///
    /// TDLib 的 `file_id` 属于各自的 client，所以头像只在账户**处于活动状态**时能复制：
    /// - 当前账户：getMe / updateUser 已经带来 profile_photo，这里负责「有 photo 但还没下载」
    ///   时把 file_id 交给既有下载调度（不自己发网络请求）；
    /// - 非活动常驻账户：`on_inactive_account_update` 收到它自己的 user 回包后走同一条路径。
    /// 已落盘且版本没变时直接返回（[crate::accounts::avatar_save_needed]）。
    pub(super) fn track_account_avatar(&mut self, account_id: &str, photo: &AvatarPhoto) {
        if self.mock {
            return;
        }
        let Some(record) = self.accounts.record(account_id) else {
            return;
        };
        let logged_in = record.logged_in;
        let synced = AVATAR_SYNCED.with(|map| map.borrow().get(account_id).copied());
        let local_ready = self.accounts.has_avatar(account_id);
        if !crate::accounts::avatar_save_needed(logged_in, local_ready, synced, photo.file_id) {
            return;
        }
        if let Some(path) = photo.local_path.as_deref().filter(|path| path.is_file()) {
            // TDLib 已经下好了：直接复制，不必再排队下载。
            self.store_account_avatar(account_id, path, photo.file_id);
            return;
        }
        // 文件还没下到本地：登记 file_id → 账户，交给既有下载调度；
        // 完成后 `note_account_avatar_file` 再把文件复制进账户目录。
        AVATAR_PENDING.with(|map| {
            map.borrow_mut()
                .insert(photo.file_id, account_id.to_string());
        });
        if self.accounts.active_id() == account_id {
            crate::ui::components::avatars::request_download(photo.file_id, Priority::Low);
        } else if let Some(runtime) = self.inactive_tdlib.get_mut(account_id) {
            runtime
                .queue
                .request_download(photo.file_id, Priority::Low, self.clock);
        }
    }

    /// 复制一份头像进账户目录并把文件名写进 accounts.json。
    fn store_account_avatar(&mut self, account_id: &str, source: &std::path::Path, file_id: i32) {
        match self.accounts.store_avatar(account_id, source) {
            Ok(dest) => {
                AVATAR_SYNCED.with(|map| {
                    map.borrow_mut().insert(account_id.to_string(), file_id);
                });
                // 当前账户：账户目录里的副本就是侧栏 / 标题栏头像的来源。
                if self.accounts.active_id() == account_id {
                    if let Some(photo) = self.self_photo.as_mut() {
                        photo.local_path = Some(dest);
                    }
                }
            }
            Err(error) => eprintln!("[accounts] 保存账户 {account_id} 头像失败: {error}"),
        }
    }

    /// 头像文件下载完成（`updateFile` / `file`）：登记过的账户头像复制进账户目录。
    ///
    /// 活动账户的副本由 `note_self_avatar_file` 处理；这里补非活动常驻账户。
    /// `AVATAR_PENDING` 里没有这个 file_id 时立即返回，不影响其它文件的处理。
    pub(super) fn note_account_avatar_file(&mut self, file: &Value) {
        if self.mock {
            return;
        }
        let file_id = file.get("id").and_then(Value::as_i64).unwrap_or(0) as i32;
        if file_id == 0 {
            return;
        }
        let Some(account_id) = AVATAR_PENDING.with(|map| map.borrow().get(&file_id).cloned())
        else {
            return;
        };
        // 没下完 / 没有本地路径：留着登记，等下一次 updateFile。
        if !crate::store::models::file_downloaded(file) {
            return;
        }
        let Some(path) = file.pointer("/local/path").and_then(Value::as_str) else {
            return;
        };
        if path.is_empty() {
            return;
        }
        AVATAR_PENDING.with(|map| {
            map.borrow_mut().remove(&file_id);
        });
        self.store_account_avatar(&account_id, std::path::Path::new(path), file_id);
    }

    /// 非活动常驻账户的 update：只挑账户头像相关的几类，其余交给活动账户的分发。
    ///
    /// 由 `runtime::pump_inactive_updates` 在排空 batch 之后调用。
    pub(super) fn on_inactive_account_update(&mut self, account_id: &str, update: &Value) {
        if self.mock {
            return;
        }
        match update
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "updateUser" => {
                if let Some(user) = update.get("user") {
                    self.on_inactive_account_user(account_id, user);
                }
            }
            "user" => {
                self.on_inactive_account_user(account_id, update.get("user").unwrap_or(update));
            }
            "updateFile" => {
                if let Some(file) = update.get("file") {
                    self.note_account_avatar_file(file);
                }
            }
            "file" => self.note_account_avatar_file(update),
            _ => {}
        }
    }

    /// 非活动账户自己的 user 快照：只认本账户（tg_id 一致），把头像登记 / 落盘。
    fn on_inactive_account_user(&mut self, account_id: &str, payload: &Value) {
        let Some(info) = UserInfo::from_json(payload) else {
            return;
        };
        // 还没写回 tg_id（首次登录）时按「就是这个账户」处理，写回后自然收窄。
        if let Some(tg_id) = self
            .accounts
            .record(account_id)
            .and_then(|record| record.tg_id)
        {
            if tg_id != info.id {
                return;
            }
        }
        if let Some(photo) = info.photo.as_ref() {
            self.track_account_avatar(account_id, photo);
        }
    }

    /// 多账户头像补齐：让账户切换页每个已登录账户都有一份本地头像。
    ///
    /// 每帧调用一次；只有「已登录但还没有本地头像」的账户才会做事：
    /// - 当前账户：用 self_photo 的 file_id 走既有下载调度；
    /// - 非活动常驻账户：让它自己的 client 补一个 getUser（30 秒内不重复），
    ///   回包由 [Self::on_inactive_account_update] 处理。
    /// 没有常驻 client 的账户（AllAccounts 之外的模式）要等切过去才落盘——见 docs/changes。
    pub(super) fn ensure_account_avatars(&mut self, now: f64) {
        if self.mock || self.view != AuthView::Main {
            return;
        }
        let active = self.accounts.active_id().to_string();
        let missing: Vec<(String, Option<i64>)> = self
            .accounts
            .records()
            .iter()
            .filter(|record| record.logged_in && !self.accounts.has_avatar(&record.id))
            .map(|record| (record.id.clone(), record.tg_id))
            .collect();
        for (account_id, tg_id) in missing {
            if account_id == active {
                if let Some(photo) = self.self_photo.clone() {
                    self.track_account_avatar(&account_id, &photo);
                }
                continue;
            }
            let probed = AVATAR_PROBED_AT.with(|map| {
                map.borrow()
                    .get(&account_id)
                    .copied()
                    .unwrap_or(f64::NEG_INFINITY)
            });
            if now - probed < AVATAR_PROBE_INTERVAL {
                continue;
            }
            let Some(tg_id) = tg_id else {
                continue;
            };
            if let Some(runtime) = self.inactive_tdlib.get_mut(&account_id) {
                runtime.queue.push(
                    format!("account_avatar:{account_id}"),
                    Priority::Low,
                    crate::tdlib::api::td_api::get_user(tg_id),
                );
                AVATAR_PROBED_AT.with(|map| {
                    map.borrow_mut().insert(account_id.clone(), now);
                });
            }
        }
    }
}
/// 双进程下 core 不可用时的兜底删除：只用于「core 不在 / 连接已死」的退化路径。
///
/// core 还活着时目录必然被它的 TDLib 占着，这里会失败并如实报错，不做 25×200ms
/// 的同步重试——那会把 UI 线程卡 5 秒（同步阻塞风险）。
#[cfg(feature = "dual-process")]
fn remove_account_dir_for_fallback(dir: &std::path::Path) -> Result<(), String> {
    std::fs::remove_dir_all(dir).map_err(|error| format!("账户已移除，但数据目录删除失败: {error}"))
}
