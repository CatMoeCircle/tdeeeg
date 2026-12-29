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
    BotCallbackAlert,
    InviteJoinPrompt,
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
    pub(crate) fn narrow_detail_visible(&self, narrow: bool) -> bool {
        // 手机单栏的下载管理器是独立详情页，不再复用桌面悬浮卡片；宽屏仍走弹窗。
        if self.downloads_open && narrow {
            return true;
        }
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

    /// 是否有「返回」可消费（Android 返回键是否应该吞掉而不是退到后台）。
    ///
    /// 与 [`Self::handle_android_back`] 共用 [`Self::back_target`]，不各维护一份顺序。
    pub(crate) fn back_available(&self, ctx: &egui::Context) -> bool {
        self.back_target(ctx).is_some()
    }

    /// 当前最上层可返回的层级；`None` = 根页面，返回键把任务移到后台。
    fn back_target(&self, ctx: &egui::Context) -> Option<BackTarget> {
        // ── 全窗覆盖层（前景层 / 模态）──
        if !self.bot_callback_alerts.is_empty() {
            return Some(BackTarget::BotCallbackAlert);
        }
        if self.pending_invite_join.is_some() {
            return Some(BackTarget::InviteJoinPrompt);
        }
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
        if self.media_viewer_open || self.image_viewer_open || self.avatar_viewer.is_open() {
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

        // ── 登录流程：只消费页面内弹层与「添加账户」返回；初始登录根页面交回退到后台 ──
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
            if state.confirm.is_some()
                || state.invite_edit.is_some()
                || state.member_picker.is_some()
                || state.event_filters_open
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

    /// Android 系统返回键：按最上层页面逐级返回；返回 true = 已消费，false = 根页面（退到后台）。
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
            BackTarget::BotCallbackAlert => {
                self.bot_callback_alerts.pop_front();
            }
            BackTarget::InviteJoinPrompt => self.pending_invite_join = None,
            BackTarget::ConfirmGate => self.pending_confirm = None,
            BackTarget::MediaViewerMenu => {
                // 与视频查看器的 Esc 一致：先收起速度 / 画质 / 音轨 / 字幕菜单，不关查看器。
                self.media_viewer_ui.speed_menu = false;
                self.media_viewer_ui.quality_menu = false;
                self.media_viewer_ui.audio_menu = false;
                self.media_viewer_ui.subtitle_menu = false;
            }
            BackTarget::MediaViewer => {
                if self.avatar_viewer.is_open() {
                    self.avatar_viewer.close(ctx);
                } else {
                    self.stop_media();
                }
            }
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
                } else if state.member_picker.is_some() {
                    state.member_picker = None;
                } else if state.event_filters_open {
                    state.event_filters_open = false;
                }
            }
            BackTarget::GroupEditMenu => {
                self.group_edit.state.menu = None;
                crate::ui::pages::profile_edit::close_group_edit_menu();
            }
            BackTarget::GroupEditSubpage => {
                if crate::ui::pages::profile_edit::has_unsaved_changes(
                    &self.group_edit.data,
                    &self.group_edit.state,
                ) {
                    self.group_edit.state.confirm =
                        Some(crate::ui::pages::profile_edit::GroupConfirm::DiscardChanges);
                } else {
                    let parent = self.group_edit.state.page.parent_page();
                    self.request_page_transition(
                        crate::ui::layout::page_transition::Direction::Back,
                        move |app| app.group_edit.state.page = parent,
                    );
                }
                self.group_edit.state.menu = None;
                crate::ui::pages::profile_edit::close_group_edit_menu();
            }
            BackTarget::GroupEditRoot => {
                self.group_edit.state.menu = None;
                crate::ui::pages::profile_edit::close_group_edit_menu();
                if crate::ui::pages::profile_edit::has_unsaved_changes(
                    &self.group_edit.data,
                    &self.group_edit.state,
                ) {
                    self.group_edit.state.confirm =
                        Some(crate::ui::pages::profile_edit::GroupConfirm::DiscardChanges);
                } else {
                    self.request_page_transition(
                        crate::ui::layout::page_transition::Direction::Back,
                        |app| app.close_group_edit(),
                    );
                }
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
                    self.request_page_transition(
                        crate::ui::layout::page_transition::Direction::Back,
                        |app| {
                            app.close_profile();
                            app.route = Route::Chats;
                        },
                    );
                    return;
                }
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Back,
                    |app| {
                        app.back_profile();
                    },
                );
            }
            BackTarget::PinnedPage => self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Back,
                |app| app.pinned_close_page(),
            ),
            BackTarget::TextSelection => {
                crate::ui::pages::message::text_selection::clear(ctx);
            }
            BackTarget::ThreadSearch => {
                if let Some(thread) = self.thread.as_mut() {
                    thread.search.close();
                }
            }
            BackTarget::Thread => self.request_close_comment_thread(),
            BackTarget::TopicsSidebar => self.topics.sidebar_open = false,
            BackTarget::MessageSearch => {
                if self.message_detail.search.step_back() {
                    if let Some(chat_id) = self.selected_chat {
                        self.apply_search_criteria(chat_id);
                    }
                } else {
                    self.close_message_search();
                }
            }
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
                    self.chat_actions.composer.reply_poll_option = None;
                }
            }
            BackTarget::Topic => self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Back,
                |app| app.close_topic(),
            ),
            BackTarget::Chat => {
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Back,
                    |app| {
                        app.save_reading_position();
                        app.draft_leave_chat();
                        app.set_selected_chat(None);
                        app.messages.clear();
                    },
                );
            }
            BackTarget::ChatListContextMenu => {
                crate::ui::pages::chat_list::close_chat_context_menu();
            }
            BackTarget::TopicsPanelSearch => {
                self.topics.panel_search = false;
                self.topics.panel_search_focus = false;
                self.topics.panel_query.clear();
            }
            // 左栏话题面板自带滑出动画，直接改状态即可。
            BackTarget::TopicsPanel => self.close_topic_panel(),
            BackTarget::ListSearchMode => self.exit_search_mode(),
            BackTarget::SettingsPage => {
                let page = self.settings_page.parent();
                if page == SettingsPage::Home {
                    self.settings_page = page;
                } else {
                    self.request_page_transition(
                        crate::ui::layout::page_transition::Direction::Back,
                        move |app| app.settings_page = page,
                    );
                }
            }
            BackTarget::RouteRoot => {
                self.route = Route::Chats;
            }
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
