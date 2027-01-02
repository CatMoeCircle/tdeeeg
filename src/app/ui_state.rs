//! UI timing helpers and debug environment overrides.

use super::*;

/// 调试钩子：TD_SPLASH_FADE_AT=0..1 冻结开屏退场进度（只读一次环境变量）。
pub(crate) fn fade_override() -> Option<f32> {
    static VALUE: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *VALUE.get_or_init(|| {
        std::env::var("TD_SPLASH_FADE_AT")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| *v >= 0.0 && *v <= 1.0)
    })
}

/// 切页入场淡入时长（可用 TD_REVEAL_MS 覆盖，调试截图用）。
pub(crate) fn reveal_ms() -> f32 {
    static MS: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        std::env::var("TD_REVEAL_MS")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| *v > 0.0)
            .unwrap_or(240.0)
    })
}

/// 截图/调试用的环境变量覆盖（不参与正常启动逻辑，与 TD_LIST_SCROLL 同类）：
///
/// - TD_OPEN_CHAT = 1005：启动即打开指定会话（贴纸动画截图用）
/// - TD_STICKER_DIR = 目录：演示贴纸素材目录（默认 assets/stickers、../）
/// - TD_SETTINGS_PAGE = home | appearance | theme | wallpaper：启动即打开设置页
/// - TD_THEME = light | dark | system：覆盖明暗模式
/// - TD_ACCENT = #2aabee：覆盖主题色
/// - TD_WALLPAPER = white | fog | silver | sky | cream | mint | gradient-blue |
///   gradient-night | gradient-sand | gradient-forest | default：覆盖对话壁纸
/// - TD_ADD_ACCOUNT = 1：启动即打开「高级 → 添加账户」的登录页
/// - TD_SMOOTH_TRACE = <文件路径>：把全局平滑滚动的滚轮/逐帧缓动写进该文件（调手感用）
/// - TD_SMOOTH_OFF = 1：关闭平滑滚轮，退回原生滚动（对比手感用）
/// - TD_ADD_ACCOUNT = 1：启动即打开「高级 → 添加账户」的登录页
pub(crate) fn apply_debug_env(app: &mut App) {
    use crate::settings::Wallpaper;

    // 调试：TD_COMPOSER_ATTACH 的附件在**会话打开后**才导入，见 [seed_debug_composer_attachments]。
    // 这里只是提前校验一下路径，方便日志定位（真正导入发生在 p0_reset_for_chat 之后）。

    // 调试：TD_MEDIA_SMOKE=<本地媒体路径> 启动即打开真实 GStreamer 查看器（截图用）。
    if let Some(path) = std::env::var_os("TD_MEDIA_SMOKE") {
        let path = std::path::PathBuf::from(path);
        {
            let runtime = crate::paths::media_runtime_dir();
            // 与正式 start_media(viewer=true) 同一入口：Android 全屏 HDR 查看器通过 wgpu
            // SurfaceView 呈现，需要先登记“本次是查看器会话”（不占用旧 OES 直出）。
            #[cfg(target_os = "android")]
            crate::tdlib::media::android_surface::request_next_session_surface();
            match crate::tdlib::media::playback::MediaSession::local(
                crate::tdlib::media::playback::SessionKind::Video,
                0,
                "媒体播放验收".to_owned(),
                &path,
                &runtime,
            ) {
                Ok(mut session) => {
                    session.video_size = Some((640, 360));
                    app.media = Some(session);
                    app.media_viewer_open = true;
                    app.media_viewer_ui.open();
                }
                Err(error) => eprintln!("[media-smoke] {error}"),
            }
        }
    }
    // 调试：TD_MEDIA_SMOKE_ALTS=1 给 TD_MEDIA_SMOKE 的会话塞两档假画质，用于画质菜单截图。
    if std::env::var_os("TD_MEDIA_SMOKE_ALTS").is_some() && app.media.is_some() {
        app.media_smoke_qualities = vec![
            crate::ui::overlays::media_viewer::Quality {
                id: 0,
                label: "QualityOriginal".to_owned(),
                codec: String::new(),
                size: 24_700_000,
            },
            crate::ui::overlays::media_viewer::Quality {
                id: 900_001,
                label: "720p".to_owned(),
                codec: "H.264".to_owned(),
                size: 8_200_000,
            },
            crate::ui::overlays::media_viewer::Quality {
                id: 900_002,
                label: "480p".to_owned(),
                codec: "H.264".to_owned(),
                size: 3_100_000,
            },
        ];
    }
    // 调试：TD_PHOTO_SMOKE=<本地图片> 启动即打开图片查看器（截图用）。
    if let Some(path) = std::env::var_os("TD_PHOTO_SMOKE") {
        let path = std::path::PathBuf::from(path);
        if path.is_file() {
            app.image_smoke = Some(path);
            // 可选的说明文字：验证查看器 caption 卡片（TD_PHOTO_SMOKE_CAPTION=<文本>）。
            app.image_smoke_caption = std::env::var("TD_PHOTO_SMOKE_CAPTION").unwrap_or_default();
            app.image_viewer_open = true;
            app.image_viewer_ui.open();
        }
    }
    // 调试：TD_SWITCH_LOADING=1 启动即展示账户切换加载页（截图用）。
    if std::env::var_os("TD_SWITCH_LOADING").is_some() {
        app.account_switch_started = Some(std::time::Instant::now());
        app.account_switch_fade_started = None;
        app.splash_start = std::time::Instant::now();
        app.splash_done = false;
    }
    // 调试：TD_ROUTE=chats|contacts|archived|settings 启动即落到指定路由（截图用）。
    // 与 TD_SETTINGS_PAGE 互不冲突：先按 TD_ROUTE 定路由，再让 TD_SETTINGS_PAGE 覆盖成设置页。
    if let Ok(route) = std::env::var("TD_ROUTE") {
        app.route = match route.trim().to_ascii_lowercase().as_str() {
            "contacts" | "contact" => Route::Contacts,
            "archived" | "archive" => Route::Archived,
            "settings" => Route::Settings,
            _ => Route::Chats,
        };
    }
    // 调试：TD_SETTINGS_FIXED=1 用固定的一套设置快照（默认外观），用于双 UI 截图对比。
    // run-data/settings.json 会被两个进程同时写（autosave），也会被前一次验收实验改动，
    // 两次截图就可能跑在不同主题/底色上；对比时统一钉死成默认值。
    if std::env::var("TD_SETTINGS_FIXED")
        .map(|v| v == "1")
        .unwrap_or(false)
    {
        app.settings = crate::settings::Settings::default();
    }
    // 调试：TD_WALLET_RECEIVE=1 启动即打开钱包「收款」弹窗（与 TD_SETTINGS_PAGE=wallet 配合）。
    if std::env::var_os("TD_WALLET_RECEIVE").is_some() {
        app.settings.wallet_extra.ensure_seeded();
        app.settings.wallet_extra.receive_open = true;
    }
    if let Ok(page) = std::env::var("TD_SETTINGS_PAGE") {
        app.route = Route::Settings;
        app.settings_page = SettingsPage::from_key(&page).unwrap_or(SettingsPage::Home);
    }
    // 调试：TD_PRIVACY_DIALOG=blocked|two-step|auto-delete|account-ttl|item-N
    // 启动即打开隐私页对应弹窗（截图验收用；与 TD_SETTINGS_PAGE=privacy 配合）。
    if let Ok(dialog) = std::env::var("TD_PRIVACY_DIALOG") {
        let extra = &mut app.settings.security_extra;
        match dialog.trim().to_ascii_lowercase().as_str() {
            "blocked" => extra.blocked_open = true,
            "two-step" | "two-step-verification" => extra.two_step_open = true,
            "auto-delete" => extra.auto_delete_open = true,
            "account-ttl" | "delete-time" => extra.account_ttl_open = true,
            other => {
                if let Some(n) = other
                    .strip_prefix("item-")
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    extra.expanded_privacy = Some(n);
                }
            }
        }
    }
    if let Ok(mode) = std::env::var("TD_THEME") {
        app.settings.theme = match mode.trim().to_ascii_lowercase().as_str() {
            "light" => ThemeMode::Light,
            "dark" => ThemeMode::Dark,
            _ => ThemeMode::System,
        };
    }
    // 调试：TD_AVATAR_POS=titlebar|default 覆盖「导航栏头像位置」两种模式（截图用）。
    if let Ok(pos) = std::env::var("TD_AVATAR_POS") {
        app.settings.avatar_in_titlebar = pos.trim().eq_ignore_ascii_case("titlebar");
    }
    if let Ok(hex) = std::env::var("TD_ACCENT") {
        let hex = hex.trim().trim_start_matches('#');
        if hex.len() == 6 {
            if let Ok(v) = u32::from_str_radix(hex, 16) {
                app.settings.accent =
                    crate::paint::Rgb::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
            }
        }
    }
    // 调试：TD_TOAST_DEMO=success|error|warning|info 启动即弹一条 Toast（截图用）
    if let Ok(kind) = std::env::var("TD_TOAST_DEMO") {
        if let Ok(pos) = std::env::var("TD_TOAST_POS") {
            if let Ok(i) = pos.trim().parse::<usize>() {
                crate::ui::components::toast::set_placement(i);
            }
        }
        if let Ok(ms) = std::env::var("TD_TOAST_MS") {
            if let Ok(v) = ms.trim().parse::<u64>() {
                crate::ui::components::toast::set_duration_ms(v);
            }
        }
        let content = "own.common.toast_preview_hover_to_pause_swipe_down_to_dismiss";
        let count = std::env::var("TD_TOAST_COUNT")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(1)
            .clamp(1, 8);
        for i in 0..count {
            match kind.trim() {
                "error" => crate::ui::components::toast::error(content),
                "warning" => crate::ui::components::toast::warning(content),
                "info" => crate::ui::components::toast::info(content),
                _ => {
                    if i % 2 == 0 {
                        crate::ui::components::toast::success(content)
                    } else {
                        crate::ui::components::toast::info(content)
                    }
                }
            }
        }
    }
    // 调试：TD_DEV_LANG=<文本> 预填「翻译门控测试」并立即跑一次真实语言识别（截图用）。
    // 该面板只在 debug 构建存在（H8），release 里这段也不编译。
    #[cfg(debug_assertions)]
    if let Ok(text) = std::env::var("TD_DEV_LANG") {
        app.settings.net_extra.dev_lang_test = text.clone();
        let result =
            match crate::translate::lang_detect::decide_should_translate(&text, "zh", &[], None) {
                Ok(dec) => {
                    let candidates = crate::translate::lang_detect::detect_languages(&text, 4)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|d| (d.language, d.confidence))
                        .collect();
                    crate::settings::net::DevLangResult {
                        should_translate: dec.should_translate,
                        reason: dec.reason,
                        detected_language: dec.detected_language,
                        confidence: dec.confidence,
                        candidates,
                        error: String::new(),
                    }
                }
                Err(e) => crate::settings::net::DevLangResult {
                    error: e,
                    ..Default::default()
                },
            };
        app.settings.net_extra.dev_lang_result = Some(result);
    }

    // 调试：TD_EDIT_DIALOG=avatar|phone|username|channel|hours|location|chatbot
    // 启动即打开编辑资料页对应弹窗（截图用）。
    if let Ok(dialog) = std::env::var("TD_EDIT_DIALOG") {
        let extra = &mut app.settings.account_extra;
        match dialog.trim() {
            "avatar" => extra.avatar_editor_open = true,
            "phone" => extra.phone_open = true,
            "username" => extra.username_panel_open = true,
            "channel" => extra.channel_panel_open = true,
            "hours" => extra.hours_panel_open = true,
            "location" => extra.location_panel_open = true,
            "chatbot" => extra.chatbot_panel_open = true,
            _ => {}
        }
    }
    if let Ok(id) = std::env::var("TD_OPEN_CHAT") {
        if let Ok(id) = id.trim().parse::<i64>() {
            app.debug_open_chat = Some(id);
        }
    }
    // 调试：TD_MESSAGE_SEARCH=1 启动即打开当前会话消息搜索（可复现截图用）。
    if std::env::var("TD_MESSAGE_SEARCH")
        .map(|value| value == "1")
        .unwrap_or(false)
    {
        if let Some(chat_id) = app.selected_chat {
            app.message_detail.search.open(Some(chat_id));
        }
    }
    // 调试：TD_PROFILE=self|<id> 启动即打开资料页（截图用）；id 先按会话找，再按联系人找。
    // 真实链路启动时会话列表还是空的，先记下来，等首屏数据到了再打开（见 pump_updates）。
    if let Ok(value) = std::env::var("TD_PROFILE") {
        // 统一交给运行时打开（pump_updates）：启动早期的 reset_session 会清空
        // profile_page，在这里提前 open 会被清掉。
        // 运行时那一次更晚：getMe / 会话列表已就绪，标题 / 头像 / id 都是真实值。
        app.debug_profile = Some(value.trim().to_owned());
    }
    // 调试：TD_COMMUNITY=detail|settings 启动即打开示例社区（demo 的 7001「EGUI 社区」）的
    // 详情 / 设置弹窗（截图用）。与 TD_PROFILE / TD_GROUP_EDIT 一样等首屏就绪后再打开，
    // 模式先记在 app::community 的待办槽里，由 egui_ui 消费。
    if let Ok(mode) = std::env::var("TD_COMMUNITY") {
        crate::app::community::set_debug_open(mode);
    }
    // 调试：TD_GROUP_EDIT=first|first-group|first-channel|<chat_id> 启动即打开群/频道编辑页（截图用）。
    // 与 TD_PROFILE 一样等首屏会话就绪后再解析目标 chat；TD_GROUP_EDIT_PAGE 再决定落到哪个二级页。
    if let Ok(value) = std::env::var("TD_GROUP_EDIT") {
        set_debug_group_edit(value.trim().to_owned());
    }
    // 调试：TD_PROFILE_DIALOG=secret_key|auto_delete|emoji_status|protected_content 启动即打开资料页弹层
    //（截图用；解析统一在 ProfileDialog::from_debug_env，资料页页面钩子读同一个值）。
    if let Ok(value) = std::env::var("TD_PROFILE_DIALOG") {
        app.profile_dialog = crate::store::profile::ProfileDialog::from_debug_env(&value);
        if app.profile_dialog == crate::store::profile::ProfileDialog::EmojiStatus {
            app.request_profile_emoji_statuses();
        }
    }
    // 调试：TD_PROFILE_HOURS=1 启动即展开营业时间（截图用）。
    if let Ok(value) = std::env::var("TD_PROFILE_HOURS") {
        app.profile_hours_expanded = matches!(value.trim(), "1" | "true" | "yes");
    }
    // 调试：TD_PROFILE_TAB=stories|gifts|media|files|links|music|voice|gifs|members|groups|archived
    // 启动即选中资料页指定标签（截图用，与 TD_SETTINGS_PAGE 同类）。
    if let Ok(key) = std::env::var("TD_PROFILE_TAB") {
        if let (Some(data), Some(tab)) = (
            app.profile_page.as_ref(),
            profile_store::ProfileTabKey::from_key(key.trim()),
        ) {
            if let Some(i) = data.tabs.iter().position(|t| t.key == tab) {
                app.profile_tab = i;
            }
        }
    }
    // 调试：TD_VIEW=splash|login|code|password 直接把应用启动到登录流程页面（截图用）
    if let Ok(view) = std::env::var("TD_VIEW") {
        let key = view.trim().to_ascii_lowercase();
        app.auth = AuthSession::mock_preview(&key);
        // 调试：TD_LOGIN_PHONE=<号码> 覆盖登录页手机号（空值 = 空输入框 + 未选国家），
        // 配合 TD_VIEW=login 截取空态 / 格式化后的输入框。
        if let Ok(phone) = std::env::var("TD_LOGIN_PHONE") {
            app.auth.phone.clear();
            app.auth.country_code.clear();
            app.auth.set_phone_input(&phone);
        }
        app.view = match key.as_str() {
            "login" => AuthView::Login,
            "code" => AuthView::Code,
            "password" => AuthView::Password,
            "recovery" => AuthView::PasswordRecovery,
            "register" => AuthView::Register,
            "email" => AuthView::EmailAddress,
            "email-code" => AuthView::EmailCode,
            "splash" => AuthView::Splash,
            _ => AuthView::Main,
        };
        if app.view == AuthView::Splash {
            app.splash_start = std::time::Instant::now();
        } else {
            app.skip_splash();
        }
        // 调试：TD_LOGIN_SETTINGS=1|language|api|proxy|data 启动即打开登录设置弹窗（截图用）
        if let Ok(value) = std::env::var("TD_LOGIN_SETTINGS") {
            app.login_settings.open = true;
            app.login_settings.sync(&app.settings);
            app.login_settings.tab = match value.trim().to_ascii_lowercase().as_str() {
                "api" => 1,
                "proxy" => 2,
                "data" => 3,
                _ => 0,
            };
            app.egui_login_settings.open = true;
            app.egui_login_settings.sync(&app.settings);
            app.egui_login_settings.tab = app.login_settings.tab;
        }
    }
    // 调试：TD_ADD_ACCOUNT=1 启动即打开「高级 → 添加账户」的登录页（截图用）
    if std::env::var_os("TD_ADD_ACCOUNT").is_some() {
        app.open_add_account();
    }
    if let Ok(name) = std::env::var("TD_WALLPAPER") {
        let kind = match name.trim().to_ascii_lowercase().as_str() {
            "white" => Wallpaper::White,
            "fog" => Wallpaper::Fog,
            "silver" => Wallpaper::Silver,
            "sky" => Wallpaper::Sky,
            "cream" => Wallpaper::Cream,
            "mint" => Wallpaper::Mint,
            "gradient-blue" => Wallpaper::GradientBlue,
            "gradient-night" => Wallpaper::GradientNight,
            "gradient-sand" => Wallpaper::GradientSand,
            "gradient-forest" => Wallpaper::GradientForest,
            _ => Wallpaper::Default,
        };
        app.settings
            .set_wallpaper_kind(crate::theme::is_dark(), kind);
    }
    // 调试：TD_UPDATE_DEMO=<版本> 启动即注入一个「发现新版本」状态（截图用；
    // 不发网络请求，真实检查仍由后台线程完成）。
    #[cfg(debug_assertions)]
    if let Ok(version) = std::env::var("TD_UPDATE_DEMO") {
        let version = version.trim().trim_start_matches('v').to_owned();
        if !version.is_empty() {
            app.app_update.inject_demo(version);
        }
    }
}
