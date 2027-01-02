//! 窗口壳层区域：标题栏、侧边导航、左右两栏路由体的动作式接线。
//!
//! 绘制全部在 src/ui/title_bar.rs、src/ui/side_nav.rs、src/ui/shell.rs；本文件只
//! 构造只读数据快照、调用组件、分发动作。

use super::*;

use eframe::egui::{self, Rect, Ui};

use crate::ui::layout::shell::{
    self, ArchivedData, RightPaneContent, RightPaneData, ShellAction, ShellData, ShellRoute,
    ShellUi,
};
use crate::ui::layout::side_nav::{self, NavRoute, SideNavAction, SideNavData, SideNavUi};
use crate::ui::layout::title_bar::{self, TitleBarAction, TitleBarData, TitleBarUi};
use crate::ui::layout::{backdrop, debug_hud};
use crate::ui::pages::profile::ProfileUiAction;

impl App {
    pub(crate) fn title_bar(&mut self, ui: &mut Ui) {
        let me = self.self_user_id.and_then(|id| self.users.get(&id));
        // 连接异常时标题栏把应用名换成状态文案。
        let connection = self.connection.status_text();
        let mobile_chrome =
            self.narrow_layout(ui.ctx()) && self.mobile_root_chrome_visible(ui.ctx());
        let data = TitleBarData {
            height: self.title_bar_h,
            android_portrait: false,
            native_caption: self.native_caption,
            // Android 触屏全屏没有最小化 / 最大化 / 关闭这些系统窗口操作：右上角按钮不画。
            window_controls: !cfg!(target_os = "android"),
            // 手机单栏 / 底部导航布局：右上角是「更多」按钮（菜单含下载 / 夜间模式）。
            // Android 顶部栏固定为默认格式：[自定义状态] TDEEEG [故事]，不显示头像 / 名称；
            // 忽略桌面端同步过来的 avatar_in_titlebar，设置里也不提供该选项。
            avatar_in_titlebar: titlebar_avatar_enabled(
                cfg!(target_os = "android"),
                mobile_chrome,
                self.settings.avatar_in_titlebar,
            ),
            downloads_button: mobile_chrome,
            downloads_open: self.downloads_open,
            profile_name: &self.profile.0,
            profile_accent: self.profile.2,
            profile_photo: self.self_photo.as_ref(),
            premium: me.map(|user| user.is_premium).unwrap_or(false),
            emoji_status: me.and_then(|user| user.emoji_status),
            connection: connection.as_deref(),
            // 调试模式 HUD：标题栏背景层的两行系统读数（CPU / 内存 / 帧率）。
            debug: self.settings.advanced.debug_mode.then(|| {
                let stats = self.perf.stats();
                debug_hud::DebugHudData {
                    cpu_percent: stats.cpu_percent,
                    mem_bytes: stats.mem_bytes,
                    frame_ms: stats.frame_ms,
                    uptime: stats.uptime,
                    pid: stats.pid,
                    cores: stats.cores,
                }
            }),
            drag_id: self.drag_zone_id(),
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
            caption_controls_left: self.native_caption_controls_left(ui.ctx().pixels_per_point()),
        };
        let mut state = TitleBarUi::default();
        let actions = title_bar::show(ui, &mut state, &data);
        for action in actions {
            match action {
                TitleBarAction::StartDrag => crate::window::start_drag(ui.ctx()),
                TitleBarAction::OpenAccountMenu => self.account_menu_open = true,
                TitleBarAction::WindowClose => crate::window::close(ui.ctx()),
                TitleBarAction::WindowMinimize => crate::window::minimize(ui.ctx()),
                TitleBarAction::WindowMaximize => crate::window::toggle_maximize(ui.ctx()),
                TitleBarAction::ToggleMoreMenu => {
                    // 「更多」菜单的开合状态由标题栏里的浮层组件自己维护，业务层无需处理。
                }
                TitleBarAction::ToggleDownloads => {
                    self.toggle_downloads(ui.ctx());
                }
                TitleBarAction::ToggleTheme { origin } => self.toggle_theme(ui.ctx(), origin),
                TitleBarAction::OpenUpdate => self.open_update_page(ui.ctx()),
                TitleBarAction::SetClickZones(zones) => {
                    crate::window::set_titlebar_click_zones(&zones)
                }
            }
        }
    }

    /// 单栏标题栏「更多」菜单的夜间模式开关：与账户菜单 ToggleTheme 同一逻辑。
    pub(crate) fn toggle_theme(&mut self, ctx: &egui::Context, origin: egui::Pos2) {
        // 过渡中再次点击：无论抓帧是否完成，都取消旧过渡并落到它的反方向。
        if let Some(target_dark) = crate::ui::layout::theme_reveal::cancel(ctx) {
            self.set_theme_dark(ctx, !target_dark);
            return;
        }
        if crate::ui::components::settings_kit::reduced_motion(ctx) {
            self.toggle_theme_immediately(ctx);
            return;
        }
        if !crate::ui::layout::theme_reveal::begin(ctx, origin) {
            self.toggle_theme_immediately(ctx);
        }
    }

    fn toggle_theme_immediately(&mut self, ctx: &egui::Context) {
        self.set_theme_dark(ctx, !crate::theme::is_dark());
    }

    pub(crate) fn set_theme_dark(&mut self, ctx: &egui::Context, dark: bool) {
        self.settings.theme = if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        self.apply_settings(ctx);
    }

    pub(crate) fn side_nav(&mut self, ui: &mut Ui) {
        let data = SideNavData {
            sidebar_bg: self.theme.sidebar_bg(),
            // Android 宽屏（平板横屏）回到左侧栏布局时同样忽略桌面头像位置设置，
            // 头像始终留在侧边导航顶部，不会因为设置里存过 titlebar 而消失。
            avatar_in_titlebar: desktop_avatar_in_titlebar(
                cfg!(target_os = "android"),
                self.settings.avatar_in_titlebar,
            ),
            profile_name: &self.profile.0,
            profile_accent: self.profile.2,
            profile_photo: self.self_photo.as_ref(),
            archive_in_sidebar: self.settings.archive_position
                == crate::settings::ArchivePosition::Sidebar,
            route: nav_route(self.route),
            downloads_open: self.downloads_open,
        };
        let mut state = SideNavUi::default();
        let actions = side_nav::show(ui, &mut state, &data);
        for action in actions {
            match action {
                SideNavAction::Navigate(route) => {
                    let route = match route {
                        NavRoute::Chats => Route::Chats,
                        NavRoute::Contacts => Route::Contacts,
                        NavRoute::Archived => Route::Archived,
                        NavRoute::Settings => Route::Settings,
                        NavRoute::Profile => Route::Profile,
                    };
                    // 侧栏导航 / 对话列表 / 联系人列表 / 设置主页都是顶层页面，
                    // 左栏本身不参与滑动，直接切换目标状态。
                    self.mobile_pager.clear();
                    self.close_profile();
                    self.route = route;
                    if route == Route::Settings {
                        self.settings_page = SettingsPage::Home;
                    }
                }
                SideNavAction::ToggleDownloads => {
                    self.toggle_downloads(ui.ctx());
                }
                SideNavAction::OpenAccountMenu => self.account_menu_open = true,
            }
        }
    }

    pub(crate) fn left_panel(&mut self, ui: &mut Ui, full_width: bool) {
        let route = self.route;
        if full_width {
            // 单栏：列表页头毛玻璃的右界就是内容卡右缘（否则会沿用两栏时的 pane_left，
            // 旋转进窄窗后页头只糊左半截）。
            self.pane_left = self.content_card.right();
        }
        // 设置页：左栏也要铺 settings_bg，否则白色内容卡片底会从菜单卡片之间/底部露出一条白边。
        // 非设置路由保持卡片底色（列表自带磨砂行），不铺色以免盖住圆角。
        // 壁纸铺满内容卡片时设置页也不例外（菜单卡片本身是半透明玻璃，压在壁纸上正合适）。
        let wallpaper_on_card = crate::ui::layout::backdrop::fullscreen_active(&self.settings);
        let settings_bg =
            route == Route::Settings && self.profile_page.is_none() && !wallpaper_on_card;
        let data = ShellData {
            route: shell_route(route),
            settings_bg,
        };
        let mut state = ShellUi::default();
        shell::left_panel(
            ui,
            &mut state,
            &data,
            full_width,
            &mut |ui, route| match route {
                ShellRoute::Chats => self.chat_list_body(ui),
                ShellRoute::Contacts => self.contacts_body(ui),
                ShellRoute::Archived => self.archived_body(ui),
                ShellRoute::Settings => self.settings_body(ui),
                ShellRoute::Profile => self.profile_body(ui),
            },
        );
    }

    /// 钱包大卡拖拽冻结：命中时本帧只画「整窗快照 + 钱包浮层」，不进整页布局。
    ///
    /// debug 构建下一次整页 pass 约 10ms（会话列表 + 资料页 + 文字光栅化），
    /// 拖拽时 60fps 需要 16ms 预算，几乎贴着上限；冻结后一帧只剩 1 个四边形 +
    /// 遮罩 + 卡片（约 1–2ms），拖拽才有真正的余量。
    ///
    /// 流程：按下那一刻正常渲染一帧，同时让钱包浮层在画遮罩之前抓快照；
    /// 之后每帧只贴快照 + 画浮层；松手就把快照丢掉、恢复正常渲染。
    pub(crate) fn wallet_freeze(&mut self, ui: &Ui) -> bool {
        // 媒体浮层优先：它整窗盖住主界面时钱包卡根本看不到，而且两条冻结路径共用
        // 同一个 frost 快照槽——这里再抢一次会把查看器整帧画丢（render_ui_bridge
        // 也被这个 return 跳过）。
        if self.overlay_covers_ui() {
            return false;
        }
        let ctx = ui.ctx();
        let dragging = self.profile_ui.wallet_open
            && self.profile_page.is_some()
            && ctx.input(|i| i.pointer.any_down());
        if !dragging {
            // 快照可能是「媒体浮层背景冻结」抓的：它由 overlay_background_frozen
            // 负责生命周期，这里不能替它丢掉。
            if !self.overlay_covers_ui() && self.frost.snapshot_ready() {
                self.frost.drop_snapshot();
            }
            return false;
        }
        if !self.frost.snapshot_ready() {
            // 这一帧照常画整页，并让浮层抓快照。
            self.profile_ui.wallet_capture = true;
            return false;
        }
        let mut out = crate::ui::pages::profile::ProfileOutcome::default();
        if let Some(data) = self.profile_page.as_ref() {
            crate::ui::pages::profile::wallet_overlay(
                ctx,
                ui.painter(),
                data,
                &mut self.profile_ui,
                self.settings.wallet_extra.revenue_usd_rate,
                &mut out,
            );
        }
        if self.frost.draw_snapshot(ui.painter()) {
            for action in out.actions {
                self.handle_profile_action(ctx, action);
            }
            ctx.request_repaint_after(crate::pacing::frame_interval(ctx));
            return true;
        }
        false
    }

    /// 前景浮层（媒体播放器 / 视频 / 图片查看器）是否整窗盖住主界面。
    ///
    /// 三个浮层都是铺满整窗的模态层：打开期间后面的页面用户看不见，
    /// 也就不需要每帧重排（见 [`App::overlay_background_frozen`]）。
    pub(crate) fn overlay_covers_ui(&self) -> bool {
        self.music_player
            .as_ref()
            .is_some_and(|player| player.overlay_open)
            || self.media_viewer_open
            || self.image_viewer_open
            || self.avatar_viewer.is_open()
            // 「查看壁纸」是整窗不透明铺满，背景冻结后不必再重画整页。
            || self.wallpaper_preview.is_some()
            || self.wallpaper_remove_confirm.is_some()
    }

    /// 背景冻结判定：浮层盖住主界面、且整窗快照已就绪时返回 true。
    ///
    /// 快照由 `App::ui` 在浮层打开的第一帧抓取（页面画完之后、浮层提交之前）。
    /// 返回 true 的那一帧只贴快照 + 画前景层：后面的页面不再布局 / 绘制 / 上传贴图，
    /// 主线程余量全留给播放器（封面动画 / 进度条 / 视频帧）。
    pub(crate) fn overlay_background_frozen(&mut self, ui: &Ui) -> bool {
        if !self.overlay_covers_ui() {
            self.overlay_snapshot = None;
            return false;
        }
        let rect = ui.ctx().content_rect();
        let size = (rect.width(), rect.height(), ui.ctx().pixels_per_point());
        if self.overlay_snapshot != Some(size) {
            // 窗口尺寸 / DPI 变了：旧快照尺寸对不上，重抓一帧。
            self.frost.drop_snapshot();
            self.overlay_snapshot = Some(size);
            return false;
        }
        self.frost.snapshot_ready()
    }

    pub(crate) fn right_pane(
        &mut self,
        ui: &mut Ui,
        standalone: bool,
        paint_background: bool,
    ) -> crate::ui::layout::page_transition::UiShapeMark {
        let route = self.route;
        self.profile_ui.root_tab = false;
        let group_edit = self.group_edit_active();
        let profile_page = self.profile_page.is_some();
        let fullscreen_backdrop = crate::ui::layout::backdrop::fullscreen_active(&self.settings);
        let chat_background = self
            .selected_chat
            .and_then(|id| self.chat_by_id(id))
            .and_then(|item| item.background.as_ref());
        let data = RightPaneData {
            route: shell_route(route),
            standalone,
            settings: &self.settings,
            chat_background,
            profile_page,
            group_edit,
            fullscreen_backdrop,
            page_rect: None,
        };
        // 有独立背景的页面（设置 / 资料 / 群组编辑底色、会话自定义壁纸）把背景画进
        // 自己的快照，随页面一起移动；共用全局壁纸的页面只快照上层 UI，壁纸由根层
        // 固定在原位重绘。
        let own_background = data.has_own_background();
        let mark_before_background = own_background
            .then(|| crate::ui::layout::page_transition::PageTransition::mark_ui_start(ui.ctx()));
        self.pane_left = shell::right_pane_backdrop(ui, &data, paint_background);
        let mark = mark_before_background.unwrap_or_else(|| {
            crate::ui::layout::page_transition::PageTransition::mark_ui_start(ui.ctx())
        });

        let content = if group_edit {
            RightPaneContent::GroupEdit
        } else if profile_page {
            RightPaneContent::Profile
        } else {
            match route {
                Route::Chats => RightPaneContent::Chats,
                Route::Archived => {
                    if self.selected_chat.is_some() {
                        RightPaneContent::ArchivedSelected
                    } else {
                        RightPaneContent::ArchivedEmpty
                    }
                }
                Route::Settings => RightPaneContent::Settings,
                Route::Contacts => RightPaneContent::Contacts,
                Route::Profile => RightPaneContent::Profile,
            }
        };
        let mut state = ShellUi::default();
        shell::right_pane_content(ui, &mut state, content, &mut |ui| match content {
            RightPaneContent::GroupEdit => self.group_edit_frame(ui),
            RightPaneContent::Profile => self.profile_body(ui),
            RightPaneContent::Chats | RightPaneContent::ArchivedSelected => {
                self.message_view_body(ui)
            }
            RightPaneContent::Settings => self.settings_detail(ui),
            // 占位页由 shell 组件自己画，不会回调到这里。
            RightPaneContent::ArchivedEmpty | RightPaneContent::Contacts => {}
        });
        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            eprintln!("[profile-debug] root right_pane returned");
        }
        mark
    }

    /// 在当前窗口根层静态铺一块右栏背景；页面 UI 转场时只移动其上的内容。
    pub(crate) fn paint_right_pane_backdrop_static(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        standalone: bool,
        profile_root: bool,
    ) {
        let group_edit = self.group_edit_active();
        let profile_page = profile_root || self.profile_page.is_some();
        let fullscreen_backdrop = backdrop::fullscreen_active(&self.settings);
        let chat_background = (!profile_root)
            .then(|| {
                self.selected_chat
                    .and_then(|id| self.chat_by_id(id))
                    .and_then(|item| item.background.as_ref())
            })
            .flatten();
        let data = RightPaneData {
            route: shell_route(self.route),
            standalone,
            settings: &self.settings,
            chat_background,
            profile_page,
            group_edit: group_edit && !profile_root,
            fullscreen_backdrop,
            page_rect: None,
        };
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        let _ = shell::right_pane_backdrop(&mut child, &data, true);
    }

    /// 右栏转场回放帧：共用全局壁纸的页面快照不含壁纸，壁纸固定在根层重绘，
    /// 避免动画期间壁纸消失、动画结束才重新出现。有独立背景的页面由自己的快照
    /// 覆盖这一层，不受影响。
    pub(crate) fn paint_shared_right_pane_backdrop(&mut self, ui: &mut Ui, rect: Rect) {
        if backdrop::fullscreen_active(&self.settings) {
            // 全屏壁纸已经铺在整张卡片上，每帧都会重绘。
            return;
        }
        let data = RightPaneData {
            route: shell_route(self.route),
            standalone: false,
            settings: &self.settings,
            chat_background: None,
            profile_page: false,
            group_edit: false,
            fullscreen_backdrop: false,
            page_rect: None,
        };
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        shell::paint_shared_wallpaper(&mut child, &data);
        let _ = shell::right_pane_border(&mut child, &data);
    }

    pub(crate) fn contacts_body(&mut self, ui: &mut Ui) {
        // 音乐入口由页面画在「联系人」页头下方，这里只把点击与播放事件接回业务层。
        // 右栏正打开的联系人即联系人列表的选中行；用户 / 机器人 / 秘密聊天资料
        // 的 id 才是联系人 user id，群组 / 频道资料不参与联系人高亮。
        let selected_contact = self
            .profile_page
            .as_ref()
            .filter(|data| {
                matches!(
                    data.kind,
                    ProfileKind::User | ProfileKind::Bot | ProfileKind::Secret
                )
            })
            .map(|data| data.id);
        let outcome = crate::ui::pages::contacts::contacts_list(
            ui,
            &self.contacts,
            selected_contact,
            self.music_player.as_mut(),
        );
        for event in outcome.music_events {
            self.handle_music_player_event(event);
        }
        if let Some(id) = outcome.clicked {
            if let Some(contact) = self.contacts.iter().find(|contact| contact.id == id) {
                let profile = profile_store::for_contact(contact);
                self.open_profile(profile);
            }
        }
    }

    pub(crate) fn profile_body(&mut self, ui: &mut Ui) {
        let Some(page) = self.profile_page.as_ref() else {
            return;
        };
        // 「查看讨论」只在频道真有讨论组时出现（linked_chat_id 来自 supergroupFullInfo）。
        let has_discussion = page
            .supergroup_id
            .and_then(|id| self.membership.supergroup(id))
            .map(|info| info.is_channel && info.has_linked_chat && info.linked_chat_id != 0)
            .unwrap_or(false);
        let tab_key = page.tabs.get(self.profile_tab).map(|t| t.key);
        // 当前标签的内容按需向服务端要（共享媒体 / 文件 / 链接 / 音乐 / 语音 / GIF）
        if let Some(tab_key) = tab_key {
            self.request_profile_media(tab_key);
            if tab_key == ProfileTabKey::Gifts {
                // 礼物 tab 可见时才拉（打开资料页不 eager，与 视口懒加载同一取舍）。
                self.request_profile_gifts();
            }
        }
        // 机器人添加器的候选快照按当前 bot 资料页收敛（动作入口与 TD_PROFILE_DIALOG
        // 截图钩子走同一条数据通路，换机器人时重建）。
        self.ensure_bot_add_for_profile();
        // 渲染期间把 ProfileData 从 self 里「借出」而不是深拷贝：整套资料（动态 / 礼物 /
        // 共享媒体都带 Vec，礼物还带贴纸与配色）每帧 clone 一次，滚动时直接摊在帧时间里。
        // 取出来 → 画 → 放回去，语义不变；下面的动作分发前已归还。
        let Some(mut data) = self.profile_page.take() else {
            return;
        };
        // 静音状态以会话缓存为唯一来源：列表、顶栏与详情页共用
        // `ChatItem.muted`，避免资料页保留打开时的旧快照。
        // 走 `chat_by_id`（含归档缓存），与 `chat_menu_state` / 资料页 ToggleMute 同口径。
        if let Some(item) = data.chat_id.and_then(|chat_id| self.chat_by_id(chat_id)) {
            data.muted = item.muted;
        }
        // 「禁用分享」是 Premium 功能：把当前账户的会员状态投影给页面，菜单据此画锁 / 拦截点击。
        let viewer_premium = self.composer_premium();
        self.profile_ui.viewer_premium = viewer_premium;
        let actions = shell::profile_body(
            ui,
            &data,
            &mut self.profile_tab,
            &self.settings,
            &mut self.profile_ui,
            has_discussion,
            &self.profile_bot_targets,
        );
        self.profile_page = Some(data);
        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            let action_count = actions
                .iter()
                .filter(|action| matches!(action, ShellAction::Profile(_)))
                .count();
            eprintln!("[profile-debug] app outcome actions={action_count}");
        }
        for action in actions {
            // 资料页 hero 环 / 「故事」标签网格 → 打开全屏播放器。
            let stop = matches!(action, ShellAction::ProfileBack);
            self.handle_shell_action(ui.ctx(), action);
            // 返回钮 / Esc：在资料页里点进过的资料先弹回上一页，栈空才回聊天。
            if stop {
                return;
            }
        }
        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            eprintln!("[profile-debug] app actions done");
        }
        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            eprintln!("[profile-debug] app profile_body done");
        }
    }

    pub(crate) fn archived_body(&mut self, ui: &mut Ui) {
        // 归档页同样虚拟化：先按 ChatStore 版本缓存归档 id，渲染时只画视口内的行。
        let mock_ids: Vec<i64>;
        let ids: &[i64] = if self.mock {
            mock_ids = self.archived_chats.iter().map(|item| item.id).collect();
            &mock_ids
        } else {
            let revision = self.chats.revision();
            if !self.archived_cache.valid || self.archived_cache.revision != revision {
                self.archived_cache.valid = true;
                self.archived_cache.revision = revision;
                self.archived_cache.ids = self.chats.archived_ids();
            }
            &self.archived_cache.ids
        };
        // 归档列表同样按需补页（归档是独立 ChatList，进页面后自行分页）。
        let can_load_more = !self.mock
            && !self.archive_exhausted
            && self.chat_list_pages < CHAT_PAGES_WITHOUT_PROGRESS
            && !self.pending_chat_pages.iter().any(|archived| *archived);
        let data = ArchivedData {
            mock: self.mock,
            archived_chats: &self.archived_chats,
            chats: &self.chats,
            ids,
            selected_chat: self.selected_chat,
            settings: &self.settings,
            can_load_more,
        };
        let actions = shell::archived_body(ui, &data);
        for action in actions {
            self.handle_shell_action(ui.ctx(), action);
        }
    }

    fn handle_shell_action(&mut self, ctx: &egui::Context, action: ShellAction) {
        match action {
            ShellAction::OpenProfile(data) => {
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Forward,
                    move |app| {
                        app.profile_root_tab = false;
                        app.open_profile_now(*data);
                    },
                );
            }
            ShellAction::BackToChats => {
                self.route = Route::Chats;
            }
            ShellAction::OpenArchivedChat(chat_id) => self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Forward,
                move |app| {
                    app.close_profile();
                    app.open_chat(chat_id);
                },
            ),
            ShellAction::LoadMoreArchived => self.pending_chat_pages.push(true),
            ShellAction::ProfileBack => self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Back,
                |app| {
                    app.back_profile();
                },
            ),
            ShellAction::ProfileOpenChat(chat_id) => self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Forward,
                move |app| {
                    app.close_profile();
                    app.route = Route::Chats;
                    app.open_chat(chat_id);
                },
            ),
            ShellAction::ProfileNote(note) => crate::ui::components::toast::info(note),
            ShellAction::Profile(action) => match action {
                // 资料页 hero 环 / 「故事」标签网格 → 打开全屏播放器。
                ProfileUiAction::OpenStory { archived, index } => {
                    self.open_stories_from_profile(archived, index)
                }
                other => self.handle_profile_action(ctx, other),
            },
        }
    }

    pub(crate) fn drag_zone_id(&self) -> egui::Id {
        egui::Id::unique("title_drag_zone_v1")
    }

    /// Win11 原生标题栏三按钮区左缘（逻辑 pt）；非原生标题栏返回 None。
    pub(crate) fn native_caption_controls_left(&self, pixels_per_point: f32) -> Option<f32> {
        if !self.native_caption {
            return None;
        }
        let hwnd = self.hwnd?;
        crate::window::caption_controls_left(hwnd, pixels_per_point)
    }

    pub(crate) fn route_title(&self) -> &'static str {
        match self.route {
            Route::Chats => "FilterChats",
            Route::Contacts => "AutodownloadContacts",
            Route::Archived => "Archive",
            Route::Settings => "Settings",
            Route::Profile => "UserColorTabProfile",
        }
    }
}

fn shell_route(route: Route) -> ShellRoute {
    match route {
        Route::Chats => ShellRoute::Chats,
        Route::Contacts => ShellRoute::Contacts,
        Route::Archived => ShellRoute::Archived,
        Route::Settings => ShellRoute::Settings,
        Route::Profile => ShellRoute::Profile,
    }
}

fn nav_route(route: Route) -> NavRoute {
    match route {
        Route::Chats => NavRoute::Chats,
        Route::Contacts => NavRoute::Contacts,
        Route::Archived => NavRoute::Archived,
        Route::Settings => NavRoute::Settings,
        Route::Profile => NavRoute::Profile,
    }
}

/// 桌面端「导航栏 / 标题栏」头像位置设置是否生效。Android 没有这个选项，始终按默认。
fn desktop_avatar_in_titlebar(android: bool, setting: bool) -> bool {
    !android && setting
}

/// 标题栏头像是否显示：Android 固定走默认格式（自定义状态 → TDEEEG → 故事），
/// 不把头像放进标题栏；桌面端保留原设置与窄窗移动端一级页行为。
fn titlebar_avatar_enabled(android: bool, mobile_chrome: bool, setting: bool) -> bool {
    !android && (mobile_chrome || setting)
}
