//! Application construction and demo-data bootstrap.

use super::*;

impl App {
    /// 框架无关的状态初始化：settings / i18n / TDLib / 示例数据 / 调试钩子。
    /// eframe 入口调用它，再接 egui 的主题与窗口材质（见 app/egui_ui.rs）。
    pub fn new_headless() -> Self {
        let data_dir = tdlib::default_data_dir();

        // 本地配置（settings.json）：先读盘，再让下面的调试环境变量覆盖；
        // 配置损坏 / 版本过新时 load() 已经备份并回退默认值，note 打印到控制台。
        let mut loaded = persist::load();
        let accounts = AccountRegistry::load(&data_dir);

        let active_id = accounts.active_id().to_owned();
        let active_dir = crate::accounts::account_dir(&data_dir, &active_id);

        // v2 及更早版本把 AI 供应商 Key / 搜索 Key 按账户放在 <账户目录>/ai/secrets.json：
        // 一次性并入应用级密钥库（活动账户优先，其它账户只补缺失项）；MCP 令牌仍留账户内。
        let mut legacy_secret_dirs = vec![active_dir.clone()];
        for account in accounts.records() {
            let dir = crate::accounts::account_dir(&data_dir, &account.id);
            if dir != active_dir {
                legacy_secret_dirs.push(dir);
            }
        }
        if crate::ai::secrets::SecretsStore::migrate_legacy_global_secrets(
            &data_dir,
            &legacy_secret_dirs,
        ) {
            eprintln!("[ai] 已将旧版按账户存放的供应商 Key / 搜索 Key 迁移到全局 AI 密钥库");
        }

        // v1 / v2 → v3：外观回到全局，账号字段写入各账户 account.json（规则见
        // settings::persist::migrate_settings_scope）。
        persist::migrate_settings_scope(&data_dir, &accounts, &mut loaded);
        // 全局文件不承载账号级字段：手改 / 导入 / v1、v2 文件都先复位，再由活动账户覆盖。
        crate::settings::AccountSettings::reset(&mut loaded.settings);
        if let Some(scoped) = persist::load_account_settings(&active_dir) {
            scoped.apply_to(&mut loaded.settings);
        }
        loaded.settings.emoji.sanitize();
        // 账号级 AI 偏好（工具清单 / 默认提示词等）在载入账户后补齐默认；全局供应商不受影响。
        loaded.settings.ai_extra.ensure_defaults();
        let settings = loaded.settings;
        let autosave =
            persist::Autosave::for_account(&settings, accounts.settings_path(accounts.active_id()));
        if autosave.disabled() {
            eprintln!(
                "[settings] 检测到 TD_THEME / TD_ACCENT / TD_WALLPAPER 调试覆盖，本次会话不写配置"
            );
        }

        // 数据源在编译期决定：默认构建永远走 TDLib（真实数据）；
        // 示例数据版本由 `--features demo`（`cargo demo`）显式构建，只给 UI 测试 / 截图用。
        let mock = cfg!(feature = "demo");
        let view = if mock {
            AuthView::Main
        } else {
            AuthView::Splash
        };

        // 语言包缓存：<data_dir>/langpack/<id>.json 由 fetch 脚本或 App 在线拉取时写入；
        // 启动只读本地，TDLib 连上后再用 getLocalizationTargetInfo 刷新完整列表。
        if let Err(error) = crate::i18n::ensure_bundled_english(&data_dir) {
            eprintln!("[i18n] 预填英文语言包失败: {error}");
        }
        let mut lang_packs = crate::i18n::load_packs(&data_dir);
        if lang_packs.is_empty() {
            lang_packs = crate::i18n::builtin_packs(&data_dir);
        }
        let mut i18n = crate::i18n::I18n::new();
        let startup_pack = settings.language.effective_pack_id();
        if let Some(pack) = crate::i18n::load_pack(&data_dir, &startup_pack) {
            i18n.set_pack(pack);
        }
        i18n.set_pack_locale(&startup_pack);

        // 话题标签栏位置从外观设置恢复（会话内切换后写回 settings，由 autosave 落盘）。
        let topics_state = super::topics::TopicsState {
            tag_position: super::topics::TopicTagPosition::from_u8(
                settings.appearance_extra.topic_tag_position,
            ),
            ..Default::default()
        };
        let mut app = Self {
            tdlib: None,
            updates: None,
            boot_error: None,
            #[cfg(feature = "dual-process")]
            pending_client: None,
            #[cfg(feature = "dual-process")]
            recovery: CoreRecoveryState::new(),
            acrylic: false,
            // 首帧按「在前台」处理：真值每帧由 App::ui 从视口焦点回填。
            window_focused: true,
            pending_confirm: None,
            pending_invite_join: None,
            title_bar_h: 32.0,
            hwnd: None,
            route: Route::Chats,
            profile_root_tab: false,
            backdrop: crate::window::Backdrop::None,
            mock,
            profile: initial_profile(),
            query: String::new(),
            search_mode: false,
            search_focus: false,
            search_bar: crate::ui::components::search_bar::Anim::default(),
            search: search::GlobalSearch::default(),
            search_swap: crate::ui::pages::search_panel::Swap::default(),
            active_tab: 0,
            folder_tabs: if mock {
                chat_list::default_tabs()
            } else {
                // 真实模式先只放「全部」：等 TDLib 的 updateChatFolders 到了再挂文件夹；
                // 没有自建文件夹的用户永远只有这一个标签（分组栏整条隐藏）。
                chat_list::tabs_from_tdlib(&[], -1)
            },
            chat_folders: Vec::new(),
            main_list_position: -1,
            archive_count: 0,
            settings,
            server: crate::settings::server::ServerSettings::default(),
            account_suggestions: Default::default(),
            account_suggestion_seq: 0,
            i18n,
            lang_packs,
            data_dir: data_dir.clone(),
            accounts,
            autosave,
            settings_page: SettingsPage::Home,
            profile_page: None,
            detail_history: navigation::DetailHistory::default(),
            profile_origin: None,
            profile_tab: 0,
            profile_media_chat: None,
            profile_viewer_messages: HashMap::new(),
            profile_viewer_chat: None,
            story_store: crate::store::stories::StoryStore::default(),
            story_cards: HashMap::new(),
            story_save_pending: HashMap::new(),
            story_viewer: crate::ui::overlays::story_viewer::ViewerSession::default(),
            story_media: None,
            story_opened: None,
            story_snapshot_version: 0,
            story_debug_done: false,
            story_lists_requested: false,
            story_self_requested: false,
            requested_chat_supergroups: HashSet::new(),
            requested_chat_users: HashSet::new(),
            chat_meta_revision: 0,
            contacts: Vec::new(),
            archived_chats: Vec::new(),
            chats: ChatStore::new(),
            users: HashMap::new(),
            self_user_id: None,
            contact_ids: Vec::new(),
            requested_contact_users: HashSet::new(),
            requested_message_users: HashSet::new(),
            requested_message_chats: HashSet::new(),
            member_tags: Default::default(),
            sender_card: None,
            sender_card_anchor: None,
            sender_card_just_opened: false,
            requested_replies: HashSet::new(),
            requested_rich_full: HashSet::new(),
            requested_slices: HashSet::new(),
            messages: Vec::new(),
            messages_loaded: false,
            thread: None,
            pinned: PinnedState::default(),
            history: super::HistoryPaging::default(),
            selected_chat: None,
            draft: String::new(),
            draft_emoji_entities: Vec::new(),
            draft_formats: Default::default(),
            date_picker_open: false,
            date_picker_draft: crate::ui::pages::message::date_time_dialog::DateTimeDraft::default(
            ),
            date_picker_range: None,
            chat_actions: Default::default(),
            summaries: Default::default(),
            membership: Default::default(),
            bot_commands: Default::default(),
            sender_picker: Default::default(),
            topics: topics_state,
            pending_clipboard: None,
            link_requests: HashMap::new(),
            link_seq: 0,
            pending_bot_start: None,
            pending_open_url: None,
            bot_callback_seq: 0,
            bot_callback_titles: HashMap::new(),
            bot_callback_alerts: std::collections::VecDeque::new(),
            pending_bot_callback_links: std::collections::VecDeque::new(),
            requested_gift_files: HashSet::new(),
            requested_gift_peers: HashSet::new(),
            // demo 构建没有 TDLib，也不会收到 updateConnectionState：直接按已连接处理，
            // 否则标题栏 / 会话页头会一直挂着「等待连接网络…」。
            // TD_CONNECTION 是截图 / 复现钩子（waiting / connecting / proxy / updating / ready），
            // 正常运行仍由 TDLib 的 updateConnectionState 覆盖。
            connection: match std::env::var("TD_CONNECTION").ok().as_deref() {
                Some("waiting") => ConnectionState::WaitingForNetwork,
                Some("connecting") => ConnectionState::Connecting,
                Some("proxy") => ConnectionState::ConnectingToProxy,
                Some("updating") => ConnectionState::Updating,
                Some("ready") => ConnectionState::Ready,
                Some(_) | None => {
                    if mock {
                        ConnectionState::Ready
                    } else {
                        ConnectionState::WaitingForNetwork
                    }
                }
            },
            view,
            auth: AuthSession::new(),
            login_settings: LoginSettings::default(),
            proxy_applied: false,
            splash_start: std::time::Instant::now(),
            splash_done: false,
            demo_auto_splash: false,
            main_loaded: false,
            queue: crate::tdlib::queue::RequestQueue::new(),
            inactive_tdlib: HashMap::new(),
            projection_cache: HashMap::new(),
            account_switch_started: None,
            account_switch_fade_started: None,
            inactive_pump_cursor: 0,
            background_seen_messages: HashSet::new(),
            clock: 0.0,
            self_photo: None,
            options_loaded: false,
            tdlib_version: String::new(),
            chat_list_exhausted: false,
            chat_list_loading: false,
            archive_exhausted: false,
            chat_list_pages: 0,
            chat_order_attempts: 0,
            chat_order_at: None,
            archive_order_attempts: 0,
            pending_chat_pages: Vec::new(),
            chat_filters: Vec::new(),
            chat_list_ui: Default::default(),
            archived_cache: ChatListFilterCache::default(),
            folder_paging: HashMap::new(),
            pending_folder_pages: Vec::new(),
            messages_meta_dirty: false,
            entity_generation: 0,
            meta_generation: 0,
            resolved_meta_ids: HashSet::new(),
            debug_profile: None,
            debug_open_chat: None,
            profile_synced: false,
            params_sent: false,
            lang_list_requested: false,
            lang_pack_pending: None,
            queued_phone: None,
            #[cfg(target_os = "android")]
            android_qr_recovery_attempts: 0,
            add_account: false,
            add_account_prev_id: None,
            custom_emojis: custom_emoji::CustomEmojiCache::default(),
            profile_dialog: crate::store::profile::ProfileDialog::None,
            profile_bot_targets: Vec::new(),
            profile_hours_expanded: false,
            profile_music_playing: false,
            profile_audios: None,
            profile_audios_request: None,
            profile_audios_generation: 0,
            emoji_status_choices: Vec::new(),
            emoji_status_choices_requested: false,
            emoji_recent_statuses: Vec::new(),
            emoji_status_pending: None,
            emoji_groups: Vec::new(),
            emoji_groups_requested: false,
            emoji_groups_wanted: false,
            emoji_groups_retry_at: 0.0,
            emoji_groups_attempts: 0,
            emoji_groups_requested_at: 0.0,
            emoji_set_requested: HashSet::new(),
            emoji_set_requested_at: HashMap::new(),
            emoji_set_retry_at: HashMap::new(),
            emoji_set_attempts: HashMap::new(),
            emoji_search: Default::default(),
            emoji_search_query: String::new(),
            emoji_search_keywords_done: false,
            emoji_search_stickers_done: false,
            theme: Theme::default(),
            native_caption: false,
            content_card: egui::Rect::ZERO,
            pane_left: 0.0,
            overlay_snapshot: None,
            frost: frost::Frost::new(),
            bottom_nav_glass: crate::ui::layout::bottom_nav_glass::BottomNavGlass::new(),
            perf: perf::PerfMonitor::new(),
            folder_swipe: egui_chat_list::FolderSwipe::default(),
            mobile_pager: crate::ui::layout::bottom_nav::MobilePager::default(),
            page_transition: crate::ui::layout::page_transition::PageTransition::default(),
            scroll_switch: egui_chat_list::ScrollFolderSwitch::default(),
            spinner_until: Some(std::time::Instant::now() + std::time::Duration::from_millis(700)),
            logged_rect: false,
            login_page: ui::pages::login::LoginPage::default(),
            code_page: ui::pages::login_code::CodePage::default(),
            password_page: ui::pages::login_password::PasswordPage::default(),
            egui_login_settings: ui::pages::login_settings::LoginSettings::default(),
            splash_fade_start: None,
            reveal_start: None,
            reveal_key: None,
            account_menu_open: false,
            downloads_open: std::env::var_os("TD_DOWNLOADS").is_some(),
            downloads_page: ui::pages::downloads_page::DownloadsPageState::default(),
            downloads_page_was_mobile: false,
            downloads_menu: ui::overlays::downloads::DownloadMenu::default(),
            emoji_picker: None,
            emoji_picker_closed_this_frame: false,
            ai_input: ui::components::ai_input::AiInputState::default(),
            ai: ai_runtime::AiUi::new(),
            ai_strip: ui::components::ai_activity_strip::AiStripState::new(),
            ai_dialog: ui::overlays::ai_conversation_dialog::AiConversationDialogState::new(),
            ai_takeover: ai_takeover::TakeoverRuntime::new(),
            emoji_media: Default::default(),
            sticker_set: Default::default(),
            group_edit: Default::default(),
            miniapp: Default::default(),
            p0_ui: ui::overlays::p0::P0Ui::default(),
            delete_properties_pending: None,
            forward_properties_pending: None,
            message_menu_props: std::collections::HashMap::new(),
            poll_option_props: std::collections::HashMap::new(),
            pending_poll_option_requests: std::collections::HashMap::new(),
            pending_poll_option_menu: None,
            speech_trial: Default::default(),
            message_reactions_available: std::collections::HashMap::new(),
            reaction_anims: std::collections::HashMap::new(),
            clipboard_pending: Vec::new(),
            message_reactions_requested: std::collections::HashSet::new(),
            profile_ui: ui::pages::profile::ProfileUiState::default(),
            profile_generation_seq: 0,
            music_player: None,
            music_player_init: None,
            music_pending_play: None,
            music_queue_request: None,
            music_queue_generation: 0,
            media: None,
            note_media: None,
            note_message: None,
            note_frame_texture: None,
            note_seek_preview: 0,
            media_viewer_open: false,
            media_frame_texture: None,
            media_ass_texture: None,
            media_playlist: Vec::new(),
            media_playlist_index: 0,
            media_quality: 0,
            media_viewer_ui: Default::default(),
            image_viewer_open: false,
            image_playlist: Vec::new(),
            image_playlist_index: 0,
            rich_image_playlist: Vec::new(),
            rich_image_index: 0,
            image_viewer_ui: Default::default(),
            avatar_viewer: Default::default(),
            image_smoke: None,
            image_smoke_caption: String::new(),
            media_smoke_qualities: Vec::new(),
            message_detail: Default::default(),
            wallpaper_preview: None,
            wallpaper_remove_confirm: None,
            wallpaper_apply_previous: None,
            requested_peer_full: HashSet::new(),
            requested_avatar_full: HashSet::new(),
            #[cfg(feature = "demo")]
            demo_sticker_set_opened: false,
            app_update: app_update::UpdateCheck::default(),
        };

        // 启动直接用 accounts.json 缓存的名称 / 用户名 / 头像，不等 getMe。
        let active_id = app.accounts.active_id().to_owned();
        app.apply_cached_account_identity(&active_id);

        // 自动下载闸门：下载调度器入口只有 file_id，靠这张登记表区分
        // 「整份媒体（要过开关与体积上限）」和「缩略图 / 封面（一律放行）」。
        crate::ui::components::auto_gate::set_file_kind_lookup(Some(
            crate::store::media_files::kind_of,
        ));

        if app.mock {
            // 示例数据构建：不启动 TDLib，直接灌入样例会话（只有 --features demo 会走到这里）
            #[cfg(feature = "demo")]
            {
                let n = app.chats.load_mock();
                app.archive_count = mock::mock_archived_chats().len() as i32;
                app.archived_chats = mock::mock_archived_chats();
                app.contacts = mock::mock_contacts();
                // 示例构建没有 TDLib：把示例用户灌进实体表，服务消息文案里的
                // 其它用户名（被加进群的人等）才解析得出来。
                // 真实链路这一步由 getMe / getContacts / updateUser 完成。
                for user in mock::mock_users() {
                    app.chats.apply_user(&user);
                    app.users.insert(user.id, user);
                }
                // 示例用户表里 id=1 是「我」（mock_user / mock_users），陌生人会话的
                // 「您已为所有聊天已设置自毁计时器」判定要读 self_user_id。
                app.self_user_id = Some(1);
                // 输入 `/` 的 Bot 命令选择器夹具：会话 1007 的天气小助手（一条隐藏消息命令）。
                app.bot_commands
                    .set_user_commands(mock::DEMO_WEATHER_BOT_ID, mock::mock_bot_commands());
                // 话题演示夹具：三种布局（list / tag / sidebar）+ 频道私信话题，只编译进 demo。
                app.seed_demo_topics();
                app.messages_loaded = true;
                // 示例故事：自己 3 段 + 联系人未读 / 已看 / 直播（聊天列表环、标题栏叠加、故事横条）。
                app.seed_demo_stories();
                // Stars 流水夹具：交易列表（对方头像 / 名字 / 金星金额）与详情弹窗截图用。
                app.seed_demo_stars();
                // Emoji picker/status 验收夹具：只编译进 demo，使用仓库内真实 TGS，
                // 经 AnimSource 实际解析验证后才注册；正式构建不存在这些假 id。
                let emoji_fixtures = [
                    (900_001_i64, "AuthorizationStateWaitCode", "🔐"),
                    (900_002_i64, "AuthorizationStateWaitEmailAddress", "✉️"),
                    (900_003_i64, "AuthorizationStateWaitEmailCode", "🔢"),
                    (900_004_i64, "AuthorizationStateWaitPassword", "🗝️"),
                    (900_005_i64, "AuthorizationStateWaitRegistration", "📝"),
                    (900_006_i64, "BusinessBots", "🤖"),
                    (900_007_i64, "BusinessLocation", "📍"),
                    (900_008_i64, "ChangeNumber", "📱"),
                ];
                for (id, asset, emoji) in emoji_fixtures {
                    app.register_demo_custom_emoji(
                        id,
                        std::path::PathBuf::from("assets/animations").join(format!("{asset}.tgs")),
                        emoji,
                        false,
                    );
                }
                // 问题图同款：needs_repainting 的白色蒙版 custom emoji（按钮前置图标）。
                app.register_demo_custom_emoji(
                    900_009,
                    std::path::PathBuf::from("assets/animations/DemoButtonIcon.tgs"),
                    "▶",
                    true,
                );
                app.emoji_status_choices = emoji_fixtures.iter().map(|(id, _, _)| *id).collect();
                app.emoji_recent_statuses =
                    app.emoji_status_choices.iter().take(4).copied().collect();
                app.emoji_groups.push(emoji::EmojiGroupView {
                    id: 900_000,
                    title: "Demo custom emoji".to_owned(),
                    emoji_ids: app.emoji_status_choices.clone(),
                    loaded: true,
                });
                // 示例数据也要有可选的 AI 供应商 / 模型（真实模式等用户在设置里配置）。
                app.settings.ai_extra.ensure_defaults();
                // 示例钱包：钱包卡片的余额 / 地址 / 汇率排版需要数据才能验收
                // （真实模式由 TDLib 的 loadTonWalletState 写入）。
                app.settings.wallet.gram_balance = "1234.56".to_owned();
                app.settings.wallet_extra.ton_address =
                    "UQABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefgh".to_owned();
                app.settings.wallet_extra.revenue_usd_rate = 0.55;
                // 截图验收：TD_WALLET_CARD_GIFT=1 用礼物 backdrop 展示配色拟合与符号点阵层。
                if std::env::var("TD_WALLET_CARD_GIFT").is_ok() {
                    app.settings.wallet.card_backdrop_center = 0xff9a7b;
                    app.settings.wallet.card_backdrop_edge = 0xc2410c;
                    app.settings.wallet.card_symbol = true;
                }
                eprintln!("[demo] 示例数据构建：已载入 {n} 条样例会话（真实数据请直接 cargo run）");
            }
        } else {
            // 首个账户的 spawn + 握手走后台线程（不阻塞首帧）；结果由
            // App::update 每帧 poll_pending_client 收。
            app.start_active_tdlib();
            app.start_inactive_tdlibs();
        }
        // 截图/调试钩子（同 TD_LIST_SCROLL）：无交互直接落到指定设置页/主题
        apply_debug_env(&mut app);
        // 截图钩子：TD_SEARCH_MODE=1 直接进搜索态（可配 TD_SEARCH_QUERY=<词> 预填查询），
        // TD_SEARCH_ANIM=0..1 把搜索栏 / 交叉淡入冻结在指定进度（验收动画中段用）。
        #[cfg(debug_assertions)]
        if std::env::var_os("TD_SEARCH_MODE").is_some() {
            app.search_mode = true;
            app.search_focus = true;
            app.topics.panel = None;
            if let Ok(query) = std::env::var("TD_SEARCH_QUERY") {
                app.query = query.clone();
                app.search.query = query;
            }
            if let Ok(text) = std::env::var("TD_SEARCH_CATEGORY") {
                if let Ok(index) = text.parse::<usize>() {
                    app.search.category =
                        index.min(crate::ui::pages::search_panel::Category::ALL.len() - 1);
                }
            }
            app.start_global_search();
            app.search_swap.set_target(true, 0.0);
            if let Ok(text) = std::env::var("TD_SEARCH_ANIM") {
                if let Ok(progress) = text.parse::<f32>() {
                    let progress = progress.clamp(0.0, 1.0);
                    app.search_bar.freeze = Some(progress);
                    app.search_swap.freeze = Some(progress);
                }
            }
        }
        // 示例数据构建：启动先停几秒开屏（展示开屏动画），随后自动进主界面；
        // TD_VIEW 调试视图保持直达，不插开屏。
        if app.mock {
            if std::env::var_os("TD_VIEW").is_some() {
                if app.view != AuthView::Splash {
                    app.skip_splash();
                }
            } else {
                app.view = AuthView::Splash;
                app.demo_auto_splash = true;
                app.splash_start = std::time::Instant::now();
                app.splash_done = false;
            }
        }
        // 主题色的框架无关部分先应用（系统明暗由 UI 入口决定）。
        app.apply_settings_dark(false);
        app
    }
}
