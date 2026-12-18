//! 窄窗（手机竖屏）单栏布局 + Android 返回键层级。
//!
//! 阈值：左栏最小 260 + 内容区最小 380 = 640。
//! 窗口逻辑宽度小于 640 时不再并排「侧栏 / 列表 / 消息区」，而是单栏推进：
//! - 列表态（会话 / 联系人 / 设置主页 / 个人资料）：底部悬浮导航 + 整页左右滑动；
//! - 详情态（打开会话 / 资料页 / 群编辑 / 设置二级页）：详情页用满内容卡，
//!   各自页头已有返回钮（会话页头 / 设置页头 / 资料页返回）。
//!
//! 横屏平板等宽度 ≥ 640 的窗口完全保持原来的左右两栏，不进入这里。
//!
//! Android 系统返回键不经过 egui 的 Esc 事件，因此这里维护一份**从最上层到根页面**
//! 的返回层级：每帧 [`App::back_available`] 与 [`App::handle_android_back`] 共用
//! [`App::back_target`]，保证 Java 侧「是否吞掉返回键」与 Rust 侧真正消费的层级一致。

use eframe::egui;

use super::*;
use crate::store::profile::ProfileDialog;
use crate::ui::pages::profile::BotAddStage;

pub(crate) const NARROW_WIDTH: f32 = 640.0;

/// 逻辑宽度是否进入窄窗单栏模式。0 宽（首帧 / 无视口）不判定为窄，避免闪一帧单栏。
pub(crate) fn is_narrow_width(width: f32) -> bool {
    width > 0.0 && width < NARROW_WIDTH
}

/// Android 竖屏窄布局是否采用「无应用顶部栏」形态：仅 Android + 窄屏单栏 + 竖屏。
///
/// 桌面窄窗保持原顶部栏；Android 横屏（平板横屏 / 手机横屏）也保持原来的布局。
/// 开启后根布局不画 `title_bar`，内容卡片铺到屏幕顶边（状态栏图标后面），
/// 实际页面内容再用系统状态栏高度留出顶部边距；原标题栏的状态、名称、故事、
/// 下载入口由对话列表页头复画。显式入参让桌面无头单测也能覆盖 Android 分支。
pub(crate) fn android_portrait_chrome(
    android: bool,
    narrow: bool,
    viewport_width: f32,
    viewport_height: f32,
) -> bool {
    android && narrow && viewport_height > viewport_width
}

/// 设置页内的弹层（按页面 z 序排列）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsOverlay {
    FolderEditFlyout,
    FolderPicker,
    WallpaperMenu,
    AdvancedDialog,
    Account(AccountOverlay),
    SecurityPrivacy,
    SecurityTwoStep,
    SecurityAutoDelete,
    SecurityBlocked,
    SecurityAccountTtl,
    StorageFolderConfirm,
    StorageClearConfirm,
    StorageChatConfirm,
    StorageExpandedChat,
    StorageDeviceConfirm,
    StorageDeviceAllConfirm,
    StorageMigrateConfirm,
    WalletMoreMenu,
    WalletPhraseCopyConfirm,
    WalletPhrase,
    WalletReceive,
    WalletSend,
    WalletTxDetail,
    WalletStarsTopup,
    WalletStarsWithdraw,
    WalletStarsDetail,
    WalletRevenueWithdraw,
    AiConvDelete,
    AiSkipConfirm,
    AiConvEdit,
    ProxyForm,
}

/// 编辑资料页的弹层 / 行内面板。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AccountOverlay {
    Avatar,
    Phone,
    Username,
    Channel,
    Hours,
    Location,
    Chatbot,
    Birthday,
}

/// Android 返回键这一下要消费的最上层动作。
///
/// 顺序即返回优先级：自上而下与绘制层级一致；同一时刻只会命中第一个。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackTarget {
    // ── 全窗浮层（前景层 / 全局弹窗）──
    ConfirmGate,
    MediaViewerMenu,
    MediaViewer,
    StoryViewers,
    StoryShare,
    StoryMenu,
    StoryViewer,
    MusicTrackMenu,
    MusicOverlay,
    WallpaperRemoveConfirm,
    WallpaperPreview,
    DatePicker,
    LoginSettings,
    // ── 登录流程（非主界面）──
    AuthDuplicateLogin,
    AuthCountryPicker,
    AuthAccountMenu,
    AuthAddAccount,
    // ── 主界面全局弹层 ──
    Downloads,
    CommunityOverlay,
    AccountMenu,
    StickerSet,
    P0Dialog,
    P0MessageMenu,
    P0Selection,
    SenderCard,
    AiDialogCancelRename,
    AiDialogCancelDelete,
    AiDialog,
    TranslateDialog,
    GlobalEmojiPicker,
    TonTransferDetail,
    // ── 设置 / 群编辑 / 资料页 ──
    Settings(SettingsOverlay),
    GroupEditModal,
    GroupEditMenu,
    GroupEditSubpage,
    GroupEditRoot,
    ProfileBotAddRights,
    ProfileDialog,
    ProfileWalletReceive,
    ProfileWallet,
    ProfileMoreMenu,
    ProfileInfoMenu,
    ProfileSharedMenu,
    ProfilePage,
    // ── 会话详情页 ──
    PinnedPage,
    TextSelection,
    ThreadSearch,
    Thread,
    TopicsSidebar,
    MessageSearch,
    SenderPicker,
    AttachMenu,
    ChatHeaderMenu,
    ChatMenuConfirm,
    ComposerContextMenu,
    ChatTranslateMenu,
    ComposerCancelMode,
    Topic,
    Chat,
    // ── 列表 / 路由层 ──
    ChatListContextMenu,
    TopicsPanelSearch,
    TopicsPanel,
    ListSearchMode,
    SettingsPage,
    RouteRoot,
}

impl App {
    /// 当前窗口是否走窄窗单栏布局。
    pub(crate) fn narrow_layout(&self, ctx: &egui::Context) -> bool {
        // 顶部 / 底部系统栏占位由 App::ui 的 inset 面板负责；横向刘海 / 侧边导航栏会占宽，
        // 判定窄窗时扣掉横向 inset，避免 640 边界上把两栏挤进被系统栏吃掉的宽度里。
        let (left, _, right, _) =
            crate::app_lifecycle::system_insets_points(ctx.pixels_per_point());
        is_narrow_width(ctx.content_rect().width() - left - right)
    }

    /// 当前是否走 Android 竖屏无顶部栏布局（见 [`android_portrait_chrome`]）。
    /// `narrow` 传入本帧已算好的窄屏单栏判定，避免重复计算 / 两处口径漂移。
    pub(crate) fn android_portrait_chrome_layout(&self, ctx: &egui::Context, narrow: bool) -> bool {
        let rect = ctx.content_rect();
        android_portrait_chrome(
            cfg!(target_os = "android"),
            narrow,
            rect.width(),
            rect.height(),
        )
    }

    /// Android 竖屏无顶部栏形态下，页面内容要留出的状态栏高度（逻辑点）；其余形态为 0。
    ///
    /// 内容卡片 / 可滚动列表铺到屏幕顶边（状态栏后面），各页面的页头与首屏内容再用
    /// 这个高度往下留白；对话列表把留白做进页头，列表行滚动时可以穿到状态栏后面。
    pub(crate) fn android_portrait_top_inset(&self, ctx: &egui::Context, narrow: bool) -> f32 {
        if self.android_portrait_chrome_layout(ctx, narrow) {
            crate::app_lifecycle::system_insets_points(ctx.pixels_per_point())
                .1
                .max(0.0)
        } else {
            0.0
        }
    }

    /// 窄窗下当前是否应显示详情页（否则显示列表 / 导航主页）。
    pub(crate) fn narrow_detail_visible(&self) -> bool {
        if self.group_edit_active() {
            return true;
        }
        let own_profile_root = self.route == Route::Profile
            && self.profile_root_tab
            && self
                .profile_page
                .as_ref()
                .is_some_and(|p| p.kind == ProfileKind::Own)
            && self.profile_backstack.is_empty();
        if self.profile_page.is_some() && !own_profile_root {
            return true;
        }
        match self.route {
            Route::Chats => self.selected_chat.is_some(),
            // 归档是会话列表的下拉二级页，不占底部导航。
            Route::Archived => true,
            Route::Settings => self.settings_page != SettingsPage::Home,
            Route::Contacts => false,
            Route::Profile => !own_profile_root,
        }
    }

    /// 是否有「返回」可消费（Android 返回键是否应该吞掉而不是退出 Activity）。
    ///
    /// 与 [`Self::handle_android_back`] 共用 [`Self::back_target`]，不各维护一份顺序。
    pub(crate) fn back_available(&self, ctx: &egui::Context) -> bool {
        self.back_target(ctx).is_some()
    }

    /// 当前最上层可返回的层级；`None` = 根页面，返回键交给 Activity 退出。
    fn back_target(&self, ctx: &egui::Context) -> Option<BackTarget> {
        // ── 全窗覆盖层（前景层 / 模态）──
        if self.pending_confirm.is_some() {
            return Some(BackTarget::ConfirmGate);
        }
        if self.media_viewer_open
            && (self.media_viewer_ui.speed_menu
                || self.media_viewer_ui.quality_menu
                || self.media_viewer_ui.audio_menu
                || self.media_viewer_ui.subtitle_menu)
        {
            return Some(BackTarget::MediaViewerMenu);
        }
        if self.media_viewer_open || self.image_viewer_open {
            return Some(BackTarget::MediaViewer);
        }
        if self.story_viewer.open {
            if self.story_viewer.viewers.is_some() {
                return Some(BackTarget::StoryViewers);
            }
            if self.story_viewer.share.is_some() {
                return Some(BackTarget::StoryShare);
            }
            if self.story_viewer.menu_open {
                return Some(BackTarget::StoryMenu);
            }
            return Some(BackTarget::StoryViewer);
        }
        if let Some(player) = self.music_player.as_ref() {
            if player.overlay_open {
                if player.track_menu_open() {
                    return Some(BackTarget::MusicTrackMenu);
                }
                return Some(BackTarget::MusicOverlay);
            }
        }
        if self.wallpaper_remove_confirm.is_some() {
            return Some(BackTarget::WallpaperRemoveConfirm);
        }
        if self.wallpaper_preview.is_some() {
            return Some(BackTarget::WallpaperPreview);
        }
        if self.date_picker_open {
            return Some(BackTarget::DatePicker);
        }
        if self.egui_login_settings.open {
            return Some(BackTarget::LoginSettings);
        }

        // ── 登录流程：只消费页面内弹层与「添加账户」返回；初始登录根页面交回系统退出 ──
        if self.view != AuthView::Main {
            if self.view == AuthView::Login {
                if self.auth.duplicate_login.is_some() {
                    return Some(BackTarget::AuthDuplicateLogin);
                }
                if self.auth.country_open {
                    return Some(BackTarget::AuthCountryPicker);
                }
                if self.login_page.account_menu_open {
                    return Some(BackTarget::AuthAccountMenu);
                }
            }
            if self.add_account {
                return Some(BackTarget::AuthAddAccount);
            }
            return None;
        }

        // ── 主界面全局弹层 ──
        if self.downloads_open {
            return Some(BackTarget::Downloads);
        }
        if crate::app::community::is_open() {
            return Some(BackTarget::CommunityOverlay);
        }
        if self.account_menu_open {
            return Some(BackTarget::AccountMenu);
        }
        if self.sticker_set.is_open() {
            return Some(BackTarget::StickerSet);
        }
        if self.p0_ui.dialog.is_some() {
            return Some(BackTarget::P0Dialog);
        }
        if self.p0_ui.message_menu.is_open() {
            return Some(BackTarget::P0MessageMenu);
        }
        if !self.p0_ui.selection.is_empty() {
            return Some(BackTarget::P0Selection);
        }
        if self.sender_card.is_some() {
            return Some(BackTarget::SenderCard);
        }
        if self.ai_dialog.open {
            if self.ai_dialog.is_editing() {
                return Some(BackTarget::AiDialogCancelRename);
            }
            if self.ai_dialog.has_confirm() {
                return Some(BackTarget::AiDialogCancelDelete);
            }
            return Some(BackTarget::AiDialog);
        }
        if crate::ui::pages::message::translation::dialog(ctx).is_some() {
            return Some(BackTarget::TranslateDialog);
        }
        if self.emoji_picker.is_some() {
            return Some(BackTarget::GlobalEmojiPicker);
        }
        if crate::ui::pages::message::ton_transfer::detail_dialog_open() {
            return Some(BackTarget::TonTransferDetail);
        }

        // 设置页弹层：必须在设置二级页 → 主页之前消费，否则按返回会直接跳页。
        if self.route == Route::Settings {
            if let Some(overlay) = self.settings_overlay(ctx) {
                return Some(BackTarget::Settings(overlay));
            }
        }

        // ── 群 / 频道编辑页（盖在资料页与聊天之上）：先收弹窗 / 菜单 / 二级页 ──
        if self.group_edit_active() {
            let state = &self.group_edit.state;
            if state.confirm.is_some() || state.invite_edit.is_some() || state.admin_edit.is_some()
            {
                return Some(BackTarget::GroupEditModal);
            }
            if state.menu.is_some() || crate::ui::pages::profile_edit::group_edit_menu_open() {
                return Some(BackTarget::GroupEditMenu);
            }
            if state.page != crate::ui::pages::profile_edit::GroupEditPage::Root {
                return Some(BackTarget::GroupEditSubpage);
            }
            return Some(BackTarget::GroupEditRoot);
        }

        // ── 资料页内层 ──
        if self.profile_page.is_some() {
            if self.profile_ui.dialog == ProfileDialog::BotAddToGroup
                && self.profile_ui.bot_add.stage == BotAddStage::Rights
            {
                return Some(BackTarget::ProfileBotAddRights);
            }
            if self.profile_ui.dialog != ProfileDialog::None {
                return Some(BackTarget::ProfileDialog);
            }
            if self.profile_ui.wallet_receive_open {
                return Some(BackTarget::ProfileWalletReceive);
            }
            if self.profile_ui.wallet_open {
                return Some(BackTarget::ProfileWallet);
            }
            if self.profile_ui.more_open {
                return Some(BackTarget::ProfileMoreMenu);
            }
            if self.profile_ui.info_menu.is_some() {
                return Some(BackTarget::ProfileInfoMenu);
            }
            if crate::ui::pages::profile::shared_menu_open() {
                return Some(BackTarget::ProfileSharedMenu);
            }
            return Some(BackTarget::ProfilePage);
        }

        // ── 会话详情页 ──
        // 顶栏「更多」菜单的清空 / 退出 / 删除二次确认是模态，盖在会话 / 置顶页之上。
        if self.selected_chat.is_some() && crate::app::ui_messages::chat_menu_confirm_open(ctx) {
            return Some(BackTarget::ChatMenuConfirm);
        }
        if self.pinned.page_open {
            return Some(BackTarget::PinnedPage);
        }
        if (self.selected_chat.is_some() || self.thread_active())
            && crate::ui::pages::message::text_selection::has_active_selection(ctx)
        {
            return Some(BackTarget::TextSelection);
        }
        if let Some(thread) = self.thread.as_ref() {
            if thread.search.open {
                return Some(BackTarget::ThreadSearch);
            }
            return Some(BackTarget::Thread);
        }
        if self.selected_chat.is_some() {
            if self.topics.sidebar_open {
                return Some(BackTarget::TopicsSidebar);
            }
            if self.message_detail.search.open {
                return Some(BackTarget::MessageSearch);
            }
            if self.sender_picker.open || crate::ui::pages::message::sender_picker::is_open() {
                return Some(BackTarget::SenderPicker);
            }
            if self.chat_actions.composer.attach_menu_open {
                return Some(BackTarget::AttachMenu);
            }
            if crate::ui::pages::message::header_menu::is_open() {
                return Some(BackTarget::ChatHeaderMenu);
            }
            if crate::ui::pages::message::format_menu::is_open() {
                return Some(BackTarget::ComposerContextMenu);
            }
            if self.ai.chat_translate_menu_open.is_some() {
                return Some(BackTarget::ChatTranslateMenu);
            }
            if self.chat_actions.composer.editing.is_some()
                || self.chat_actions.composer.reply_to.is_some()
            {
                return Some(BackTarget::ComposerCancelMode);
            }
        }
        // 话题详情是会话内的一层：先退出话题回到「全部消息」，再退出会话。
        if self.topics.current.is_some() {
            return Some(BackTarget::Topic);
        }
        if self.selected_chat.is_some() {
            return Some(BackTarget::Chat);
        }

        // ── 列表 / 路由层 ──
        if crate::ui::pages::chat_list::chat_context_menu_open() {
            return Some(BackTarget::ChatListContextMenu);
        }
        if self.topics.panel.is_some() {
            if self.topics.panel_search {
                return Some(BackTarget::TopicsPanelSearch);
            }
            return Some(BackTarget::TopicsPanel);
        }
        if self.search_mode && matches!(self.route, Route::Chats | Route::Archived) {
            return Some(BackTarget::ListSearchMode);
        }
        if self.route == Route::Settings && self.settings_page != SettingsPage::Home {
            return Some(BackTarget::SettingsPage);
        }
        if self.route != Route::Chats {
            return Some(BackTarget::RouteRoot);
        }
        None
    }

    /// 资料页账号设置里当前打开的行内面板 / 模态（按页面绘制顺序）。
    fn account_overlay(&self) -> Option<AccountOverlay> {
        let ex = &self.settings.account_extra;
        if ex.avatar_editor_open {
            return Some(AccountOverlay::Avatar);
        }
        if ex.phone_open {
            return Some(AccountOverlay::Phone);
        }
        if ex.username_panel_open {
            return Some(AccountOverlay::Username);
        }
        if ex.channel_panel_open {
            return Some(AccountOverlay::Channel);
        }
        if ex.hours_panel_open {
            return Some(AccountOverlay::Hours);
        }
        if ex.location_panel_open {
            return Some(AccountOverlay::Location);
        }
        if ex.chatbot_panel_open {
            return Some(AccountOverlay::Chatbot);
        }
        if ex.birthday_panel_open {
            return Some(AccountOverlay::Birthday);
        }
        None
    }

    /// 设置页内当前打开的最上层弹层（返回键优先关闭它，再走二级页 → 主页）。
    fn settings_overlay(&self, ctx: &egui::Context) -> Option<SettingsOverlay> {
        if self.settings_page == SettingsPage::FolderEdit
            && crate::ui::pages::settings_storage::folder_edit_overlay_open(ctx)
        {
            return Some(SettingsOverlay::FolderEditFlyout);
        }
        if self.settings_page == SettingsPage::Wallpaper
            && crate::store::chat_background::with_installed(|library| library.menu.is_some())
        {
            return Some(SettingsOverlay::WallpaperMenu);
        }
        let storage = &self.settings.storage_extra;
        if storage.folder_picker != crate::settings::storage::ChatPickerTarget::None {
            return Some(SettingsOverlay::FolderPicker);
        }
        if self.settings_page == SettingsPage::Advanced
            && crate::ui::pages::settings_net::advanced_dialog_open(ctx)
        {
            return Some(SettingsOverlay::AdvancedDialog);
        }
        if let Some(kind) = self.account_overlay() {
            return Some(SettingsOverlay::Account(kind));
        }

        let sec = &self.settings.security_extra;
        if sec.expanded_privacy.is_some() {
            return Some(SettingsOverlay::SecurityPrivacy);
        }
        if sec.two_step_open {
            return Some(SettingsOverlay::SecurityTwoStep);
        }
        if sec.auto_delete_open {
            return Some(SettingsOverlay::SecurityAutoDelete);
        }
        if sec.blocked_open {
            return Some(SettingsOverlay::SecurityBlocked);
        }
        if sec.account_ttl_open {
            return Some(SettingsOverlay::SecurityAccountTtl);
        }

        if storage.folder_confirm_delete.is_some() {
            return Some(SettingsOverlay::StorageFolderConfirm);
        }
        if storage.storage_clear_confirm.is_some() {
            return Some(SettingsOverlay::StorageClearConfirm);
        }
        if storage.storage_chat_confirm {
            return Some(SettingsOverlay::StorageChatConfirm);
        }
        if storage.storage_expanded_chat.is_some() {
            return Some(SettingsOverlay::StorageExpandedChat);
        }
        if storage.device_terminate_confirm.is_some() {
            return Some(SettingsOverlay::StorageDeviceConfirm);
        }
        if storage.device_terminate_all_confirm {
            return Some(SettingsOverlay::StorageDeviceAllConfirm);
        }
        if storage.migrate_confirm {
            return Some(SettingsOverlay::StorageMigrateConfirm);
        }

        let wallet = &self.settings.wallet_extra;
        if wallet.more_open {
            return Some(SettingsOverlay::WalletMoreMenu);
        }
        if wallet.phrase_step > 0 && wallet.phrase_copy_confirm {
            return Some(SettingsOverlay::WalletPhraseCopyConfirm);
        }
        if wallet.phrase_step > 0 {
            return Some(SettingsOverlay::WalletPhrase);
        }
        if wallet.receive_open {
            return Some(SettingsOverlay::WalletReceive);
        }
        if wallet.send_open {
            return Some(SettingsOverlay::WalletSend);
        }
        if wallet.tx_detail.is_some() {
            return Some(SettingsOverlay::WalletTxDetail);
        }
        if wallet.stars_topup_open {
            return Some(SettingsOverlay::WalletStarsTopup);
        }
        if wallet.stars_withdraw_open {
            return Some(SettingsOverlay::WalletStarsWithdraw);
        }
        if !wallet.stars_detail_id.is_empty() {
            return Some(SettingsOverlay::WalletStarsDetail);
        }
        if wallet.revenue_withdraw_open {
            return Some(SettingsOverlay::WalletRevenueWithdraw);
        }

        let ai = &self.settings.ai_extra;
        if ai.conv_delete.is_some() {
            return Some(SettingsOverlay::AiConvDelete);
        }
        if ai.skip_confirm.is_some() {
            return Some(SettingsOverlay::AiSkipConfirm);
        }
        if ai.conv_edit.is_some() {
            return Some(SettingsOverlay::AiConvEdit);
        }
        if self.settings.net_extra.form_open {
            return Some(SettingsOverlay::ProxyForm);
        }
        None
    }

    /// Android 系统返回键：按最上层页面逐级返回；返回 true = 已消费，false = 让 Activity 退出。
    ///
    /// 与各页面的返回钮走同一批 App 方法，不另写一套业务状态清理。
    pub(crate) fn handle_android_back(&mut self, ctx: &egui::Context) -> bool {
        let Some(target) = self.back_target(ctx) else {
            return false;
        };
        self.apply_back_target(ctx, target);
        true
    }

    fn apply_back_target(&mut self, ctx: &egui::Context, target: BackTarget) {
        match target {
            BackTarget::ConfirmGate => self.pending_confirm = None,
            BackTarget::MediaViewerMenu => {
                // 与视频查看器的 Esc 一致：先收起速度 / 画质 / 音轨 / 字幕菜单，不关查看器。
                self.media_viewer_ui.speed_menu = false;
                self.media_viewer_ui.quality_menu = false;
                self.media_viewer_ui.audio_menu = false;
                self.media_viewer_ui.subtitle_menu = false;
            }
            BackTarget::MediaViewer => self.stop_media(),
            BackTarget::StoryViewers => {
                self.story_viewer.viewers = None;
                self.story_viewer.suspended = false;
            }
            BackTarget::StoryShare => {
                self.story_viewer.share = None;
                self.story_viewer.suspended = false;
            }
            BackTarget::StoryMenu => self.story_viewer.menu_open = false,
            BackTarget::StoryViewer => {
                self.story_viewer.close();
                self.stop_story_media();
            }
            BackTarget::MusicTrackMenu => {
                if let Some(player) = self.music_player.as_mut() {
                    player.close_track_menu();
                }
            }
            BackTarget::MusicOverlay => {
                if let Some(player) = self.music_player.as_mut() {
                    player.close_overlay();
                }
            }
            BackTarget::WallpaperRemoveConfirm => self.wallpaper_remove_confirm = None,
            BackTarget::WallpaperPreview => self.wallpaper_preview = None,
            BackTarget::DatePicker => self.date_picker_open = false,
            BackTarget::LoginSettings => {
                self.egui_login_settings.open = false;
                self.login_settings.open = false;
                ctx.data_mut(|data| {
                    data.insert_temp(egui::Id::unique("login_settings_open"), false);
                });
            }
            BackTarget::AuthDuplicateLogin => {
                self.auth.duplicate_login = None;
                self.auth.clear_pending();
            }
            BackTarget::AuthCountryPicker => {
                self.auth.country_open = false;
                self.auth.country_query.clear();
            }
            BackTarget::AuthAccountMenu => self.login_page.account_menu_open = false,
            BackTarget::AuthAddAccount => self.close_add_account(),
            BackTarget::Downloads => {
                self.downloads_open = false;
                self.downloads_menu.close();
            }
            BackTarget::CommunityOverlay => {
                let _ = crate::app::community::close_back_layer();
            }
            BackTarget::AccountMenu => self.account_menu_open = false,
            BackTarget::StickerSet => self.sticker_set.close(),
            BackTarget::P0Dialog | BackTarget::P0MessageMenu => self.p0_ui.close_dialog(),
            BackTarget::P0Selection => self.p0_ui.clear_selection(),
            BackTarget::SenderCard => {
                self.sender_card = None;
                self.sender_card_just_opened = false;
            }
            BackTarget::AiDialogCancelRename => self.ai_dialog.cancel_rename(),
            BackTarget::AiDialogCancelDelete => self.ai_dialog.cancel_delete(),
            BackTarget::AiDialog => {
                self.ai_dialog =
                    crate::ui::overlays::ai_conversation_dialog::AiConversationDialogState::new();
            }
            BackTarget::TranslateDialog => {
                crate::ui::pages::message::translation::close_dialog(ctx);
            }
            BackTarget::GlobalEmojiPicker => {
                if let Some(picker) = self.emoji_picker.take() {
                    self.emoji_picker_closed_this_frame =
                        picker.host == crate::ui::overlays::emoji_picker::Host::Composer;
                }
            }
            BackTarget::TonTransferDetail => {
                let _ = crate::ui::pages::message::ton_transfer::close_detail_dialog();
            }
            BackTarget::Settings(overlay) => self.close_settings_overlay(ctx, overlay),
            BackTarget::GroupEditModal => {
                let state = &mut self.group_edit.state;
                if state.confirm.is_some() {
                    state.confirm = None;
                    state.revoke_link = None;
                } else if state.invite_edit.is_some() {
                    state.invite_edit = None;
                } else if state.admin_edit.is_some() {
                    state.admin_edit = None;
                }
            }
            BackTarget::GroupEditMenu => {
                self.group_edit.state.menu = None;
                crate::ui::pages::profile_edit::close_group_edit_menu();
            }
            BackTarget::GroupEditSubpage => {
                self.group_edit.state.page = crate::ui::pages::profile_edit::GroupEditPage::Root;
                self.group_edit.state.menu = None;
                crate::ui::pages::profile_edit::close_group_edit_menu();
            }
            BackTarget::GroupEditRoot => {
                self.group_edit.state.menu = None;
                crate::ui::pages::profile_edit::close_group_edit_menu();
                self.close_group_edit();
            }
            BackTarget::ProfileBotAddRights => {
                // 从管理员权限退回选择对话：清掉上一目标的权限草稿，换目标重新按默认位开始。
                self.profile_ui.bot_add.stage = BotAddStage::Choose;
                self.profile_ui.bot_add.as_admin = true;
                self.profile_ui.bot_add.rights =
                    crate::ui::pages::profile_edit::AdminRights::default();
            }
            BackTarget::ProfileDialog => {
                if self.profile_ui.dialog == ProfileDialog::ReportChat {
                    self.close_report_chat();
                } else {
                    self.profile_ui.close_dialog();
                }
                self.profile_dialog = ProfileDialog::None;
            }
            BackTarget::ProfileWalletReceive => {
                self.profile_ui.wallet_receive_open = false;
            }
            BackTarget::ProfileWallet => {
                self.profile_ui.wallet_open = false;
                self.profile_ui.wallet_receive_open = false;
                self.profile_ui.wallet_tilt =
                    crate::ui::components::wallet_card::TiltState::default();
            }
            BackTarget::ProfileMoreMenu => {
                self.profile_ui.more_open = false;
                self.profile_ui.more_just_opened = false;
            }
            BackTarget::ProfileInfoMenu => {
                self.profile_ui.info_menu = None;
                self.profile_ui.info_menu_just_opened = false;
            }
            BackTarget::ProfileSharedMenu => {
                self.profile_ui.menu_request = None;
                crate::ui::pages::profile::close_shared_menu();
            }
            BackTarget::ProfilePage => {
                if self.profile_root_tab && self.profile_backstack.is_empty() {
                    self.close_profile();
                    self.route = Route::Chats;
                    return;
                }
                self.back_profile();
            }
            BackTarget::PinnedPage => self.pinned_close_page(),
            BackTarget::TextSelection => {
                crate::ui::pages::message::text_selection::clear(ctx);
            }
            BackTarget::ThreadSearch => {
                if let Some(thread) = self.thread.as_mut() {
                    thread.search.close();
                }
            }
            BackTarget::Thread => self.thread = None,
            BackTarget::TopicsSidebar => self.topics.sidebar_open = false,
            BackTarget::MessageSearch => self.message_detail.search.close(),
            BackTarget::SenderPicker => {
                self.sender_picker.open = false;
                crate::ui::pages::message::sender_picker::close();
            }
            BackTarget::AttachMenu => self.chat_actions.composer.attach_menu_open = false,
            BackTarget::ChatHeaderMenu => {
                crate::ui::pages::message::header_menu::close(ctx);
            }
            BackTarget::ChatMenuConfirm => {
                crate::app::ui_messages::dismiss_chat_menu_confirm(ctx);
            }
            BackTarget::ComposerContextMenu => {
                crate::ui::pages::message::format_menu::close();
            }
            BackTarget::ChatTranslateMenu => self.ai.chat_translate_menu_open = None,
            BackTarget::ComposerCancelMode => {
                if self.chat_actions.composer.editing.is_some() {
                    self.composer_cancel_edit();
                } else {
                    self.chat_actions.composer.reply_to = None;
                    self.chat_actions.composer.reply_quote = None;
                }
            }
            BackTarget::Topic => self.close_topic(),
            BackTarget::Chat => {
                self.save_reading_position();
                self.selected_chat = None;
                self.messages.clear();
            }
            BackTarget::ChatListContextMenu => {
                crate::ui::pages::chat_list::close_chat_context_menu();
            }
            BackTarget::TopicsPanelSearch => {
                self.topics.panel_search = false;
                self.topics.panel_search_focus = false;
                self.topics.panel_query.clear();
            }
            BackTarget::TopicsPanel => self.close_topic_panel(),
            BackTarget::ListSearchMode => self.exit_search_mode(),
            BackTarget::SettingsPage => {
                self.settings_page = self.settings_page.parent();
            }
            BackTarget::RouteRoot => self.route = Route::Chats,
        }
    }

    /// 收起设置页最上层弹层（与 [`Self::settings_overlay`] 的顺序一一对应）。
    fn close_settings_overlay(&mut self, ctx: &egui::Context, overlay: SettingsOverlay) {
        match overlay {
            SettingsOverlay::FolderEditFlyout => {
                let _ = crate::ui::pages::settings_storage::dismiss_folder_edit_overlay(ctx);
            }
            SettingsOverlay::FolderPicker => {
                let ex = &mut self.settings.storage_extra;
                ex.folder_picker = crate::settings::storage::ChatPickerTarget::None;
                ex.folder_picker_query.clear();
                ex.folder_picker_picked.clear();
            }
            SettingsOverlay::WallpaperMenu => {
                crate::store::chat_background::with_installed_mut(|library| library.menu = None);
            }
            SettingsOverlay::AdvancedDialog => {
                let _ = crate::ui::pages::settings_net::dismiss_advanced_dialog(ctx);
            }
            SettingsOverlay::Account(kind) => {
                let ex = &mut self.settings.account_extra;
                match kind {
                    AccountOverlay::Avatar => ex.avatar_editor_open = false,
                    AccountOverlay::Phone => ex.phone_open = false,
                    AccountOverlay::Username => ex.username_panel_open = false,
                    AccountOverlay::Channel => ex.channel_panel_open = false,
                    AccountOverlay::Hours => ex.hours_panel_open = false,
                    AccountOverlay::Location => ex.location_panel_open = false,
                    AccountOverlay::Chatbot => ex.chatbot_panel_open = false,
                    AccountOverlay::Birthday => ex.birthday_panel_open = false,
                }
            }
            SettingsOverlay::SecurityPrivacy => {
                let ex = &mut self.settings.security_extra;
                ex.expanded_privacy = None;
                ex.privacy_draft = None;
            }
            SettingsOverlay::SecurityTwoStep => {
                let ex = &mut self.settings.security_extra;
                ex.two_step_open = false;
                // 关窗即清敏感态：密码 / 已验证密码 / 明文显示开关都不留在内存里。
                ex.two_step_current.clear();
                ex.two_step_verified.clear();
                ex.two_step_password.clear();
                ex.two_step_confirm.clear();
                ex.two_step_code.clear();
                ex.two_step_show = false;
                ex.two_step_error.clear();
            }
            SettingsOverlay::SecurityAutoDelete => {
                self.settings.security_extra.auto_delete_open = false;
            }
            SettingsOverlay::SecurityBlocked => {
                self.settings.security_extra.blocked_open = false;
            }
            SettingsOverlay::SecurityAccountTtl => {
                self.settings.security_extra.account_ttl_open = false;
            }
            SettingsOverlay::StorageFolderConfirm => {
                self.settings.storage_extra.folder_confirm_delete = None;
            }
            SettingsOverlay::StorageClearConfirm => {
                self.settings.storage_extra.storage_clear_confirm = None;
            }
            SettingsOverlay::StorageChatConfirm => {
                self.settings.storage_extra.storage_chat_confirm = false;
            }
            SettingsOverlay::StorageExpandedChat => {
                let ex = &mut self.settings.storage_extra;
                ex.storage_expanded_chat = None;
                ex.storage_chat_confirm = false;
                ex.storage_chat_selected.clear();
            }
            SettingsOverlay::StorageDeviceConfirm => {
                self.settings.storage_extra.device_terminate_confirm = None;
            }
            SettingsOverlay::StorageDeviceAllConfirm => {
                self.settings.storage_extra.device_terminate_all_confirm = false;
            }
            SettingsOverlay::StorageMigrateConfirm => {
                self.settings.storage_extra.migrate_confirm = false;
            }
            SettingsOverlay::WalletMoreMenu => {
                self.settings.wallet_extra.more_open = false;
            }
            SettingsOverlay::WalletPhraseCopyConfirm => {
                self.settings.wallet_extra.phrase_copy_confirm = false;
            }
            SettingsOverlay::WalletPhrase => {
                let ex = &mut self.settings.wallet_extra;
                if ex.phrase_step == 2 {
                    // 第二步「输入密码」的返回钮回第一步提示页（与弹窗底部「返回」一致）。
                    ex.phrase_step = 1;
                    ex.phrase_password.clear();
                    ex.phrase_copy_confirm = false;
                    ex.phrase_copy_deadline = None;
                } else {
                    if ex.phrase_copied || ex.phrase_copy_deadline.is_some() {
                        ctx.copy_text(String::new());
                    }
                    ex.phrase_step = 0;
                    ex.phrase_words.clear();
                    ex.phrase_password.clear();
                    ex.phrase_copied = false;
                    ex.phrase_copy_confirm = false;
                    ex.phrase_copy_deadline = None;
                }
            }
            SettingsOverlay::WalletReceive => {
                self.settings.wallet_extra.receive_open = false;
            }
            SettingsOverlay::WalletSend => {
                let ex = &mut self.settings.wallet_extra;
                ex.send_open = false;
                ex.send_resolved_user_id = 0;
                ex.send_resolved_address.clear();
                ex.send_resolving = false;
                ex.send_note = None;
            }
            SettingsOverlay::WalletTxDetail => {
                self.settings.wallet_extra.tx_detail = None;
            }
            SettingsOverlay::WalletStarsTopup => {
                self.settings.wallet_extra.stars_topup_open = false;
            }
            SettingsOverlay::WalletStarsWithdraw => {
                self.settings.wallet_extra.stars_withdraw_open = false;
            }
            SettingsOverlay::WalletStarsDetail => {
                self.settings.wallet_extra.stars_detail_id.clear();
            }
            SettingsOverlay::WalletRevenueWithdraw => {
                self.settings.wallet_extra.revenue_withdraw_open = false;
            }
            SettingsOverlay::AiConvDelete => self.settings.ai_extra.conv_delete = None,
            SettingsOverlay::AiSkipConfirm => self.settings.ai_extra.skip_confirm = None,
            SettingsOverlay::AiConvEdit => self.settings.ai_extra.conv_edit = None,
            SettingsOverlay::ProxyForm => self.settings.net_extra.form_open = false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::security_gate::PendingConfirm;
    use crate::auth::{AuthView, DuplicateLoginPrompt};
    use crate::settings::storage::ChatPickerTarget;
    use crate::store::profile::{self as profile_store, ProfileDialog};
    use crate::ui::overlays::emoji_picker::{Host, PickerState};
    use crate::ui::pages::profile::BotAddStage;
    use crate::ui::pages::profile_edit::{
        AdminEditDraft, AdminRights, GroupConfirm, GroupEditPage, InviteLinkDraft,
    };
    use std::time::Duration;

    struct NullAudio;

    impl crate::ui::pages::music_player::AudioBackend for NullAudio {
        fn load(
            &mut self,
            _path: &std::path::Path,
            _start: Duration,
            _volume: f32,
        ) -> Result<Duration, crate::ui::pages::music_player::AudioError> {
            Err(crate::ui::pages::music_player::AudioError::new(
                "load",
                "测试后端",
            ))
        }
        fn resume(&mut self) -> Result<(), crate::ui::pages::music_player::AudioError> {
            Ok(())
        }
        fn pause(&mut self) {}
        fn stop(&mut self) {}
        fn seek(
            &mut self,
            _position: Duration,
        ) -> Result<(), crate::ui::pages::music_player::AudioError> {
            Ok(())
        }
        fn set_volume(&mut self, _volume: f32) {}
        fn position(&self) -> Duration {
            Duration::ZERO
        }
        fn is_finished(&self) -> bool {
            false
        }
    }

    fn main_app() -> App {
        let mut app = App::new_headless();
        app.view = AuthView::Main;
        app.route = Route::Chats;
        app.settings_page = SettingsPage::Home;
        app.selected_chat = None;
        app.thread = None;
        app.messages.clear();
        app.profile_page = None;
        app.profile_backstack.clear();
        app.profile_ui.reset_transient();
        app.profile_dialog = ProfileDialog::None;
        app.group_edit.open = false;
        app.group_edit.chat_id = None;
        app.group_edit.state.page = GroupEditPage::Root;
        app.group_edit.state.confirm = None;
        app.group_edit.state.invite_edit = None;
        app.group_edit.state.admin_edit = None;
        app.group_edit.state.menu = None;
        app.pending_confirm = None;
        app.downloads_open = false;
        app.downloads_menu.close();
        app.account_menu_open = false;
        app.date_picker_open = false;
        app.wallpaper_preview = None;
        app.wallpaper_remove_confirm = None;
        app.media_viewer_open = false;
        app.image_viewer_open = false;
        app.media_viewer_ui = Default::default();
        app.image_viewer_ui = Default::default();
        app.story_viewer.close();
        app.music_player = None;
        app.emoji_picker = None;
        app.ai_dialog = Default::default();
        app.sender_card = None;
        app.p0_ui.close_dialog();
        app.p0_ui.clear_selection();
        app.sticker_set.close();
        app.sender_picker.open = false;
        app.ai.chat_translate_menu_open = None;
        app.chat_actions.composer.attach_menu_open = false;
        app.chat_actions.composer.reply_to = None;
        app.chat_actions.composer.reply_quote = None;
        app.chat_actions.composer.editing = None;
        app.message_detail.search.close();
        app.pinned.page_open = false;
        app.topics.current = None;
        app.topics.panel = None;
        app.topics.panel_search = false;
        app.topics.panel_query.clear();
        app.topics.sidebar_open = false;
        app.search_mode = false;
        app.egui_login_settings.open = false;
        app.login_settings.open = false;
        app.add_account = false;
        app.add_account_prev_id = None;
        app.auth.country_open = false;
        app.auth.duplicate_login = None;
        app.login_page.account_menu_open = false;
        crate::ui::pages::chat_list::close_chat_context_menu();
        crate::ui::pages::profile::close_shared_menu();
        crate::ui::pages::profile_edit::close_group_edit_menu();
        crate::ui::pages::message::sender_picker::close();
        let dummy = egui::Context::default();
        crate::ui::pages::message::header_menu::close(&dummy);
        app
    }

    fn press_back(app: &mut App, ctx: &egui::Context) -> bool {
        let available = app.back_available(ctx);
        let consumed = app.handle_android_back(ctx);
        assert_eq!(
            available, consumed,
            "back_available 与 handle_android_back 必须一致"
        );
        consumed
    }

    #[test]
    fn narrow_threshold_matches_unigram_master_detail() {
        assert!(is_narrow_width(360.0), "手机竖屏");
        assert!(is_narrow_width(639.0));
        assert!(!is_narrow_width(640.0), "640 = 260 + 380，进入两栏");
        assert!(!is_narrow_width(800.0), "平板横屏");
        assert!(!is_narrow_width(0.0), "首帧无尺寸不闪单栏");
    }

    #[test]
    fn android_portrait_chrome_only_applies_to_android_narrow_portrait() {
        // 安卓手机竖屏窄布局：去掉应用顶部栏，状态 / 名称 / 故事下放对话列表顶部。
        assert!(android_portrait_chrome(true, true, 390.0, 844.0));
        assert!(android_portrait_chrome(true, true, 360.0, 780.0));
        // 安卓窄窗口但横屏（折叠屏外屏横放 / 小屏横屏）：保持原样。
        assert!(!android_portrait_chrome(true, true, 600.0, 360.0));
        // 安卓横屏平板：宽屏两栏，保持原样。
        assert!(!android_portrait_chrome(true, false, 800.0, 600.0));
        assert!(!android_portrait_chrome(true, false, 1280.0, 800.0));
        // 桌面窄窗（竖长或横向）一律保持原顶部栏。
        assert!(!android_portrait_chrome(false, true, 390.0, 844.0));
        assert!(!android_portrait_chrome(false, false, 800.0, 600.0));
        // 正方形视口不算竖屏。
        assert!(!android_portrait_chrome(true, true, 500.0, 500.0));
    }

    #[test]
    fn narrow_detail_follows_master_detail_state() {
        let mut app = main_app();
        assert!(!app.narrow_detail_visible(), "会话列表");
        app.selected_chat = Some(1);
        assert!(app.narrow_detail_visible(), "打开会话 → 消息区");

        app.selected_chat = None;
        app.route = Route::Settings;
        app.settings_page = SettingsPage::Home;
        assert!(!app.narrow_detail_visible(), "设置主页");
        app.settings_page = SettingsPage::Appearance;
        assert!(app.narrow_detail_visible(), "设置二级页");

        app.settings_page = SettingsPage::Home;
        app.route = Route::Contacts;
        assert!(!app.narrow_detail_visible(), "联系人只有列表");
    }

    #[test]
    fn android_back_steps_back_through_detail_then_route() {
        let ctx = egui::Context::default();
        let mut app = main_app();
        app.selected_chat = Some(7);
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.selected_chat, None, "会话返回先回列表");
        assert!(!press_back(&mut app, &ctx), "会话列表根页面不消费返回");

        app.route = Route::Settings;
        app.settings_page = SettingsPage::Theme;
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.settings_page, SettingsPage::Appearance, "主题返回外观");
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.settings_page, SettingsPage::Home, "外观返回设置主页");
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.route, Route::Chats, "设置主页返回会话");
        assert!(!press_back(&mut app, &ctx));

        // 离开设置路由后残留的 settings_page 不能让根页面「有返回」。
        app.settings_page = SettingsPage::Theme;
        assert!(!app.back_available(&ctx));
        assert!(!app.handle_android_back(&ctx));

        app.route = Route::Archived;
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.route, Route::Chats, "归档返回会话");
        app.route = Route::Contacts;
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.route, Route::Chats, "联系人返回会话");
    }

    #[test]
    fn auth_back_closes_login_popups_and_cancels_add_account() {
        let ctx = egui::Context::default();
        let mut app = main_app();
        app.view = AuthView::Login;
        app.egui_login_settings.open = true;
        app.login_settings.open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.egui_login_settings.open);
        assert!(!app.login_settings.open);

        app.auth.duplicate_login = Some(DuplicateLoginPrompt {
            account_id: "a".to_owned(),
            account_name: "A".to_owned(),
            account_subtitle: String::new(),
            phone: "+8613800000000".to_owned(),
        });
        app.auth.country_open = true;
        app.auth.country_query = "中国".to_owned();
        app.login_page.account_menu_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(app.auth.duplicate_login.is_none(), "重复登录确认最先收起");
        assert!(app.auth.country_open, "一次返回只收一层");
        assert!(press_back(&mut app, &ctx));
        assert!(!app.auth.country_open);
        assert!(app.auth.country_query.is_empty());
        assert!(app.login_page.account_menu_open);
        assert!(press_back(&mut app, &ctx));
        assert!(!app.login_page.account_menu_open);
        assert!(!press_back(&mut app, &ctx), "初始登录根页面交回系统退出");

        // 「添加账户」的登录页（含验证码等后续授权页）返回为取消添加、回到设置。
        app.add_account = true;
        app.add_account_prev_id = None;
        app.auth.state = crate::auth::AuthState::WaitCode(crate::auth::CodeInfo::default());
        app.view = AuthView::Code;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.add_account);
        assert_eq!(app.view, AuthView::Main);
        assert_eq!(app.settings_page, SettingsPage::Advanced);
        assert!(!app.back_available(&ctx));
    }

    #[test]
    fn global_overlays_back_through_innermost_layer_first() {
        let ctx = egui::Context::default();
        let mut app = main_app();

        // 安全模式确认在最顶层，先于其它浮层。
        app.pending_confirm = Some(PendingConfirm::OpenFile {
            path: std::path::PathBuf::from("danger.exe"),
            name: "danger.exe".to_owned(),
            reveal_only: true,
        });
        app.date_picker_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(app.pending_confirm.is_none());
        assert!(app.date_picker_open, "确认面板先于日期弹窗");
        assert!(press_back(&mut app, &ctx));
        assert!(!app.date_picker_open);

        // 视频查看器：菜单 → 查看器（与 Esc 一致）。
        app.media_viewer_open = true;
        app.media_viewer_ui.speed_menu = true;
        app.media_viewer_ui.subtitle_menu = true;
        assert!(press_back(&mut app, &ctx));
        assert!(app.media_viewer_open);
        assert!(!app.media_viewer_ui.speed_menu);
        assert!(!app.media_viewer_ui.subtitle_menu);
        assert!(press_back(&mut app, &ctx));
        assert!(!app.media_viewer_open);
        app.image_viewer_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.image_viewer_open);

        // 故事：观看者 / 分享 / 菜单 → 播放器。
        app.story_viewer.open = true;
        app.story_viewer.viewers = Some(Default::default());
        app.story_viewer.share = Some(Default::default());
        app.story_viewer.menu_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(app.story_viewer.viewers.is_none());
        assert!(app.story_viewer.share.is_some());
        assert!(app.story_viewer.open);
        assert!(press_back(&mut app, &ctx));
        assert!(app.story_viewer.share.is_none());
        assert!(app.story_viewer.menu_open);
        assert!(press_back(&mut app, &ctx));
        assert!(!app.story_viewer.menu_open);
        assert!(app.story_viewer.open);
        assert!(press_back(&mut app, &ctx));
        assert!(!app.story_viewer.open);

        // 音乐覆盖层：收起覆盖层但不清播放队列（与 overlay 的 Esc 一致）。
        let mut player = crate::ui::pages::music_player::MusicPlayerState::new(Box::new(NullAudio));
        player.open_overlay();
        app.music_player = Some(player);
        assert!(press_back(&mut app, &ctx));
        let player = app.music_player.as_ref().expect("播放器仍在");
        assert!(!player.overlay_open);
        assert!(player.playlist.is_empty(), "收起覆盖层不能清空队列");
    }

    #[test]
    fn main_global_dialogs_are_wired() {
        let ctx = egui::Context::default();
        let mut app = main_app();

        app.downloads_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.downloads_open);

        app.account_menu_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.account_menu_open);

        app.sticker_set.begin_load(77);
        assert!(app.sticker_set.is_open());
        assert!(press_back(&mut app, &ctx));
        assert!(!app.sticker_set.is_open());

        // P0：弹窗 → 会话内多选工具条 → 消息文字选区的顺序在其余层之前消费。
        app.selected_chat = Some(5);
        app.p0_ui.open_new_chat();
        app.p0_ui.selection.toggle(10);
        assert!(press_back(&mut app, &ctx));
        assert!(app.p0_ui.dialog.is_none());
        assert!(!app.p0_ui.selection.is_empty(), "关弹窗不顺手清多选");
        assert!(press_back(&mut app, &ctx));
        assert!(app.p0_ui.selection.is_empty());
        assert_eq!(app.selected_chat, Some(5));

        // AI 会话管理：取消重命名 → 取消删除确认 → 关弹窗。
        app.ai_dialog.open = true;
        app.ai_dialog.begin_rename("c1", "会话");
        assert!(press_back(&mut app, &ctx));
        assert!(app.ai_dialog.open);
        assert!(!app.ai_dialog.is_editing());
        app.ai_dialog.request_delete("c1");
        assert!(press_back(&mut app, &ctx));
        assert!(app.ai_dialog.open);
        assert!(!app.ai_dialog.has_confirm());
        assert!(press_back(&mut app, &ctx));
        assert!(!app.ai_dialog.open);

        // 全局表情选择器（输入框 / 回应）。
        app.emoji_picker = Some(PickerState::new(Host::Composer));
        assert!(press_back(&mut app, &ctx));
        assert!(app.emoji_picker.is_none());
        assert!(app.emoji_picker_closed_this_frame);

        // 翻译弹窗（egui 临时数据）。
        crate::ui::pages::message::translation::open_dialog(&ctx, 5, 9, "hello".into());
        assert!(press_back(&mut app, &ctx));
        assert!(crate::ui::pages::message::translation::dialog(&ctx).is_none());

        // 社区详情弹窗。
        crate::app::community::open_community(123);
        assert!(crate::app::community::is_open());
        assert!(press_back(&mut app, &ctx));
        assert!(!crate::app::community::is_open());
    }

    #[test]
    fn profile_overlays_are_wired_before_leaving_profile() {
        let ctx = egui::Context::default();
        let mut app = main_app();
        let profile = profile_store::for_self(&app.profile, None, None);
        app.profile_page = Some(profile);
        app.profile_ui
            .sync_profile(app.profile_page.as_ref().expect("资料页"));

        // 机器人添加：管理员权限步骤 → 选择步骤 → 关弹窗。
        app.profile_ui.dialog = ProfileDialog::BotAddToGroup;
        app.profile_ui.bot_add.stage = BotAddStage::Rights;
        app.profile_ui.bot_add.rights.can_change_info = true;
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.profile_ui.bot_add.stage, BotAddStage::Choose);
        assert!(app.profile_ui.dialog == ProfileDialog::BotAddToGroup);
        assert!(
            !app.profile_ui.bot_add.rights.can_change_info,
            "退回选择步骤重置权限草稿"
        );
        assert!(press_back(&mut app, &ctx));
        assert!(app.profile_ui.dialog == ProfileDialog::None);
        assert!(app.profile_page.is_some(), "关弹窗不能退资料页");

        // 举报弹窗走 close_report_chat：同时清 report_chat 状态。
        app.profile_ui.open_report(9);
        assert!(app.profile_ui.report_chat.is_open());
        assert!(press_back(&mut app, &ctx));
        assert!(!app.profile_ui.report_chat.is_open());
        assert!(app.profile_ui.dialog == ProfileDialog::None);
        assert!(app.profile_page.is_some());

        // 钱包大卡：收款弹窗盖在大卡上，返回先收弹窗。
        app.profile_ui.wallet_open = true;
        app.profile_ui.wallet_receive_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.profile_ui.wallet_receive_open);
        assert!(app.profile_ui.wallet_open);
        assert!(press_back(&mut app, &ctx));
        assert!(!app.profile_ui.wallet_open);
        assert!(app.profile_page.is_some());

        // 「更多」菜单：先收菜单再退资料页。
        app.profile_ui.more_open = true;
        app.profile_ui.more_just_opened = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.profile_ui.more_open);
        assert!(app.profile_page.is_some());

        assert!(press_back(&mut app, &ctx));
        assert!(app.profile_page.is_none(), "资料页根返回关闭资料页");
    }

    #[test]
    fn group_edit_wins_over_profile_and_unwinds_its_own_layers() {
        let ctx = egui::Context::default();
        let mut app = main_app();
        let profile = profile_store::for_self(&app.profile, None, None);
        app.profile_page = Some(profile);
        app.group_edit.open = true;
        app.group_edit.chat_id = Some(42);
        app.group_edit.state.page = GroupEditPage::Permissions;
        app.group_edit.state.confirm = Some(GroupConfirm::Delete);
        app.group_edit.state.revoke_link = Some("https://t.me/+x".to_owned());

        // 编辑页盖在资料页上：返回必须先收编辑页，不能先动背后的资料页。
        assert!(press_back(&mut app, &ctx));
        assert!(app.group_edit.state.confirm.is_none());
        assert!(app.group_edit.state.revoke_link.is_none());
        assert_eq!(app.group_edit.state.page, GroupEditPage::Permissions);
        assert!(app.group_edit.open);
        assert!(app.profile_page.is_some());

        app.group_edit.state.admin_edit = Some(AdminEditDraft {
            user_id: 7,
            name: "Admin".to_owned(),
            photo: None,
            custom_title: String::new(),
            rights: AdminRights::default(),
            existing: false,
        });
        assert!(press_back(&mut app, &ctx));
        assert!(app.group_edit.state.admin_edit.is_none());
        app.group_edit.state.invite_edit = Some(InviteLinkDraft::default());
        assert!(press_back(&mut app, &ctx));
        assert!(app.group_edit.state.invite_edit.is_none());
        assert!(app.profile_page.is_some());

        // 二级页 → 编辑主页 → 关闭编辑页 → 回到背后的资料页。
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.group_edit.state.page, GroupEditPage::Root);
        assert!(app.group_edit.open);
        assert!(press_back(&mut app, &ctx));
        assert!(!app.group_edit.open);
        assert!(app.group_edit.chat_id.is_none());
        assert!(app.profile_page.is_some(), "关闭编辑页后回到资料页");
        assert!(press_back(&mut app, &ctx));
        assert!(app.profile_page.is_none());
    }

    #[test]
    fn chat_inner_overlays_and_topic_layer_consume_back_before_leaving_chat() {
        let ctx = egui::Context::default();
        let mut app = main_app();
        app.selected_chat = Some(5);

        app.chat_actions.composer.attach_menu_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.chat_actions.composer.attach_menu_open);
        assert_eq!(app.selected_chat, Some(5));

        app.sender_picker.open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.sender_picker.open);

        app.message_detail.search.open(Some(5));
        assert!(press_back(&mut app, &ctx));
        assert!(!app.message_detail.search.open);

        app.ai.chat_translate_menu_open = Some(5);
        assert!(press_back(&mut app, &ctx));
        assert!(app.ai.chat_translate_menu_open.is_none());

        app.pinned.page_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.pinned.page_open);
        assert_eq!(app.selected_chat, Some(5));

        app.topics.sidebar_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.topics.sidebar_open);

        // 回复态：返回取消回复，不直接退出会话。
        app.chat_actions.composer.reply_to = Some(99);
        assert!(press_back(&mut app, &ctx));
        assert!(app.chat_actions.composer.reply_to.is_none());
        assert_eq!(app.selected_chat, Some(5));

        // 话题详情：先退出话题回到「全部消息」，仍在会话内；再返回退出会话。
        app.mock = true;
        app.topics.current = Some(crate::store::topics::TopicRef {
            chat_id: 5,
            id: crate::store::topics::TopicId::Forum(3),
        });
        assert!(press_back(&mut app, &ctx));
        assert!(app.topics.current.is_none());
        assert_eq!(app.selected_chat, Some(5), "退出话题不应离开会话");
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.selected_chat, None);
    }

    #[test]
    fn chat_list_search_and_topics_panel_are_wired() {
        let ctx = egui::Context::default();
        let mut app = main_app();

        app.search_mode = true;
        app.search_focus = true;
        app.search.query = "abc".to_owned();
        assert!(press_back(&mut app, &ctx));
        assert!(!app.search_mode, "列表搜索态先退出搜索");
        assert!(!app.search_focus);
        assert!(!press_back(&mut app, &ctx), "搜索退出后回到会话列表根页面");

        // 话题面板：先退面板内搜索，再关面板回会话列表。
        app.topics.panel = Some(8);
        app.topics.panel_search = true;
        app.topics.panel_search_focus = true;
        app.topics.panel_query = "topic".to_owned();
        assert!(press_back(&mut app, &ctx));
        assert!(!app.topics.panel_search);
        assert!(app.topics.panel_query.is_empty());
        assert_eq!(app.topics.panel, Some(8), "只收搜索框，不关话题面板");
        assert!(press_back(&mut app, &ctx));
        assert!(app.topics.panel.is_none());
        assert!(!press_back(&mut app, &ctx));
    }

    #[test]
    fn settings_dialogs_close_before_page_navigation() {
        let ctx = egui::Context::default();
        let mut app = main_app();
        app.route = Route::Settings;

        // 编辑资料页的头像编辑 / 生日面板。
        app.settings_page = SettingsPage::Appearance;
        app.settings.account_extra.avatar_editor_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.settings.account_extra.avatar_editor_open);
        assert_eq!(app.settings_page, SettingsPage::Appearance);
        app.settings.account_extra.birthday_panel_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.settings.account_extra.birthday_panel_open);
        assert_eq!(app.settings_page, SettingsPage::Appearance);
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.settings_page, SettingsPage::Home);

        // 隐私与安全：两步验证弹窗关闭时清敏感态；隐私项弹窗清草稿。
        app.settings_page = SettingsPage::Privacy;
        app.settings.security_extra.two_step_open = true;
        app.settings.security_extra.two_step_current = "pw".to_owned();
        app.settings.security_extra.two_step_password = "new".to_owned();
        app.settings.security_extra.two_step_code = "12345".to_owned();
        assert!(press_back(&mut app, &ctx));
        assert!(!app.settings.security_extra.two_step_open);
        assert!(app.settings.security_extra.two_step_current.is_empty());
        assert!(app.settings.security_extra.two_step_password.is_empty());
        assert!(app.settings.security_extra.two_step_code.is_empty());
        assert_eq!(app.settings_page, SettingsPage::Privacy);
        app.settings.security_extra.blocked_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.settings.security_extra.blocked_open);
        app.settings.security_extra.expanded_privacy = Some(3);
        app.settings.security_extra.privacy_draft = Some(3);
        assert!(press_back(&mut app, &ctx));
        assert!(app.settings.security_extra.expanded_privacy.is_none());
        assert!(app.settings.security_extra.privacy_draft.is_none());
        assert_eq!(app.settings_page, SettingsPage::Privacy);

        // 存储详情：会话清理确认 → 展开的会话 → 页面。
        app.settings_page = SettingsPage::StorageDetail;
        app.settings.storage_extra.storage_chat_confirm = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.settings.storage_extra.storage_chat_confirm);
        assert_eq!(app.settings_page, SettingsPage::StorageDetail);
        app.settings.storage_extra.storage_expanded_chat = Some(1);
        app.settings.storage_extra.storage_chat_selected = vec![true, false];
        assert!(press_back(&mut app, &ctx));
        assert!(app.settings.storage_extra.storage_expanded_chat.is_none());
        assert!(app.settings.storage_extra.storage_chat_selected.is_empty());
        assert_eq!(app.settings_page, SettingsPage::StorageDetail);
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.settings_page, SettingsPage::Storage);

        // 文件夹编辑页内的「选择对话」整页子视图：先退出子视图，再退编辑页。
        app.settings_page = SettingsPage::FolderEdit;
        app.settings.storage_extra.folder_picker = ChatPickerTarget::Include;
        app.settings.storage_extra.folder_picker_query = "chat".to_owned();
        app.settings.storage_extra.folder_picker_picked = vec![1, 2];
        assert!(press_back(&mut app, &ctx));
        assert_eq!(
            app.settings.storage_extra.folder_picker,
            ChatPickerTarget::None
        );
        assert!(app.settings.storage_extra.folder_picker_query.is_empty());
        assert!(app.settings.storage_extra.folder_picker_picked.is_empty());
        assert_eq!(app.settings_page, SettingsPage::FolderEdit);
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.settings_page, SettingsPage::Folders);

        // 对话壁纸页的壁纸右键菜单（store 里的跨帧菜单状态）。
        app.settings_page = SettingsPage::Wallpaper;
        crate::store::chat_background::with_installed_mut(|library| {
            library.menu = Some(crate::store::chat_background::InstalledMenu {
                background_id: 7,
                pos: (12.0, 24.0),
            });
        });
        assert!(press_back(&mut app, &ctx));
        assert!(crate::store::chat_background::with_installed(|library| {
            library.menu.is_none()
        }));
        assert_eq!(app.settings_page, SettingsPage::Wallpaper);

        // 高级页的退出登录 / 删除账户确认弹窗。
        app.settings_page = SettingsPage::Advanced;
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::unique("settings_net_advanced_logout_confirm"),
                true,
            );
        });
        assert!(crate::ui::pages::settings_net::advanced_dialog_open(&ctx));
        assert!(press_back(&mut app, &ctx));
        assert!(!crate::ui::pages::settings_net::advanced_dialog_open(&ctx));
        assert_eq!(app.settings_page, SettingsPage::Advanced);
    }

    #[test]
    fn settings_wallet_ai_and_proxy_overlays_back_out() {
        let ctx = egui::Context::default();
        let mut app = main_app();
        app.route = Route::Settings;

        // 钱包：更多菜单 → 助记词二次确认 → 助记词弹窗步骤 → 各类 Modal。
        app.settings_page = SettingsPage::Wallet;
        app.settings.wallet_extra.more_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.settings.wallet_extra.more_open);
        app.settings.wallet_extra.phrase_step = 3;
        app.settings.wallet_extra.phrase_words = vec!["word".to_string()];
        app.settings.wallet_extra.phrase_copy_confirm = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.settings.wallet_extra.phrase_copy_confirm);
        assert_eq!(app.settings.wallet_extra.phrase_step, 3, "只收二次确认");
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.settings.wallet_extra.phrase_step, 0);
        assert!(app.settings.wallet_extra.phrase_words.is_empty());
        app.settings.wallet_extra.phrase_step = 2;
        app.settings.wallet_extra.phrase_password = "pw".to_owned();
        assert!(press_back(&mut app, &ctx));
        assert_eq!(
            app.settings.wallet_extra.phrase_step, 1,
            "输入密码返回提示页"
        );
        assert!(app.settings.wallet_extra.phrase_password.is_empty());
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.settings.wallet_extra.phrase_step, 0);

        app.settings.wallet_extra.receive_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.settings.wallet_extra.receive_open);
        app.settings.wallet_extra.send_open = true;
        app.settings.wallet_extra.send_resolved_user_id = 7;
        app.settings.wallet_extra.send_resolved_address = "UQx".to_owned();
        app.settings.wallet_extra.send_note = Some("note".to_owned());
        assert!(press_back(&mut app, &ctx));
        assert!(!app.settings.wallet_extra.send_open);
        assert_eq!(app.settings.wallet_extra.send_resolved_user_id, 0);
        assert!(app.settings.wallet_extra.send_resolved_address.is_empty());
        assert!(app.settings.wallet_extra.send_note.is_none());
        app.settings.wallet_extra.tx_detail = Some(0);
        assert!(press_back(&mut app, &ctx));
        assert!(app.settings.wallet_extra.tx_detail.is_none());
        app.settings.wallet_extra.stars_topup_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.settings.wallet_extra.stars_topup_open);
        app.settings.wallet_extra.stars_withdraw_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.settings.wallet_extra.stars_withdraw_open);
        app.settings.wallet_extra.stars_detail_id = "tx1".to_owned();
        assert!(press_back(&mut app, &ctx));
        assert!(app.settings.wallet_extra.stars_detail_id.is_empty());
        app.settings.wallet_extra.revenue_withdraw_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.settings.wallet_extra.revenue_withdraw_open);
        assert_eq!(app.settings_page, SettingsPage::Wallet);

        // AI 对话：删除确认 / 重命名先于离开页面。
        app.settings_page = SettingsPage::AiConversations;
        app.settings.ai_extra.conv_delete = Some(0);
        assert!(press_back(&mut app, &ctx));
        assert!(app.settings.ai_extra.conv_delete.is_none());
        assert_eq!(app.settings_page, SettingsPage::AiConversations);
        app.settings.ai_extra.conv_edit = Some(0);
        assert!(press_back(&mut app, &ctx));
        assert!(app.settings.ai_extra.conv_edit.is_none());
        assert_eq!(app.settings_page, SettingsPage::AiConversations);
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.settings_page, SettingsPage::Ai);

        app.settings_page = SettingsPage::AiTools;
        app.settings.ai_extra.skip_confirm = Some(0);
        assert!(press_back(&mut app, &ctx));
        assert!(app.settings.ai_extra.skip_confirm.is_none());
        assert_eq!(app.settings_page, SettingsPage::AiTools);

        app.settings_page = SettingsPage::Proxy;
        app.settings.net_extra.form_open = true;
        assert!(press_back(&mut app, &ctx));
        assert!(!app.settings.net_extra.form_open);
        assert_eq!(app.settings_page, SettingsPage::Proxy);
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.settings_page, SettingsPage::Home);
        assert!(press_back(&mut app, &ctx));
        assert_eq!(app.route, Route::Chats);
        assert!(!press_back(&mut app, &ctx));
    }
}
