//! 资料页状态与动作类型：ProfileUiState / ProfileOutcome / 动作枚举 / 菜单请求。

use super::bot_add::BotAddState;
use super::menu::close_shared_menu;
use crate::data::emoji::EmojiRef;
use crate::store::profile::{GiftTile, ProfileData, ProfileDialog, ProfileTabKey};
use crate::ui::overlays::emoji_picker;
use eframe::egui::{Pos2, Rect};
use std::collections::HashMap;

/// 资料页产生的 UI 动作。页面只输出动作，不直接调用 TDLib；App 负责接线。
#[derive(Debug, Clone, PartialEq)]
pub enum ProfileUiAction {
    Back,
    /// 已有会话：打开聊天。
    OpenChat(i64),
    /// 还没有会话：由 App 创建/定位私聊。
    StartChat(i64),
    Call(Option<i64>),
    ToggleMute(Option<i64>),
    Search(Option<i64>),
    More(Option<i64>),
    Join(i64),
    Discuss(Option<i64>),
    EditChat(i64),
    Report(i64),
    /// 举报弹窗的提交 / 关闭（弹窗状态见 `ProfileUiState::report_chat`）。
    SubmitReportChat,
    CloseReportChat,
    CopyText(String),
    OpenLocation {
        latitude: f64,
        longitude: f64,
    },
    ToggleBusinessHours,
    /// 点封面播放按钮：播放并打开播放器，或对当前资料页歌曲暂停 / 继续。
    PlayProfileMusic,
    /// 点卡片其它区域：只打开播放器，不改变播放 / 暂停状态。
    OpenProfileMusicPlayer,
    /// 大卡浮层里的「钱包」按钮：收起浮层并进入设置里的 Gram 钱包页。
    OpenWalletSettings,
    OpenPersonalChannel(Option<i64>),
    OpenBotMiniApp,
    AddBotToGroup(i64),
    /// 机器人以普通成员身份加入（选择器里的「Add」直达路径：群组 + 没有添加管理员的权限）。
    AddBotAsMember {
        chat_id: i64,
        chat_title: String,
    },
    /// 机器人以管理员身份加入（权限弹窗保存；as_admin = false 时仍走普通成员加入）。
    SaveBotAdminRights {
        chat_id: i64,
        chat_title: String,
        rights: crate::ui::pages::profile_edit::AdminRights,
        as_admin: bool,
    },
    OpenStory {
        archived: bool,
        index: usize,
    },
    /// 点头像打开头像查看器（当前头像 + 历史头像；有活跃动态时也优先看头像，
    /// 动态仍从「动态」标签进入）。
    OpenAvatar,
    OpenSharedItem {
        tab: ProfileTabKey,
        index: usize,
    },
    /// 简介 / 描述里的富文本链接（http、t.me、@用户名、tg://user?id= 等）。
    OpenLink(String),
    /// 礼物 tab 顶部收藏夹胶囊：切换到指定 collection（0 = 全部礼物）。
    SelectGiftCollection(i32),
    /// 共享内容右键「在聊天中查看」：打开会话并跳到该消息。
    JumpToMessage {
        chat_id: i64,
        message_id: i64,
    },
    /// 成员行点击：打开该成员的资料页。
    OpenUserProfile(i64),
    /// 共同群组行点击（打开该群的资料页）：参数是群 chat id。
    OpenChatProfile(i64),
    LoadMore(ProfileTabKey),
    RetryTab(ProfileTabKey),
    OpenDialog(ProfileDialog),
    SetAutoDeleteSeconds(u32),
    LoadEmojiStatuses,
    SearchEmojiStatuses(String),
    LoadMoreEmojiStatuses,
    SetEmojiStatus(Option<i64>),
    OpenExternal(String),
    /// 发起秘密聊天（openMoreMenu 首项）。
    StartSecretChat(i64),
    /// 切换私聊「保护内容」：参数是目标状态。
    ToggleProtectedContent(bool),
    /// 屏蔽 / 解除屏蔽用户。
    ToggleBlock {
        user_id: i64,
        blocked: bool,
    },
    /// 保存联系人改名结果（`addContact` 覆盖 first_name / last_name）。
    SaveContact {
        user_id: i64,
        first_name: String,
        last_name: String,
    },
    /// 删除联系人。
    DeleteContact(i64),
    /// 开发者「更多」菜单：复制某个 TDLib 对象的原始 JSON。
    CopyJson(ProfileCopyJsonKind),
}

/// 「更多」菜单里开发者「复制原始 JSON」子项对应的 TDLib 对象。
///
/// UI 层不依赖 `app::debug_json`；App 侧把这三个值映射成 `CopyJsonTarget`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileCopyJsonKind {
    Chat,
    User,
    UserFull,
}

/// 资料页交互结果。旧字段保持兼容，`actions` 是供 App 接线的完整事件流。
#[derive(Debug, Default)]
pub struct ProfileOutcome {
    /// 点了左上返回（旧 App 接线字段）。
    pub back: bool,

    /// 点了「消息 / 进入频道」（旧 App 接线字段）。
    pub open_chat: Option<i64>,
    /// 旧 App 的临时提示；新接线应消费 `actions`。
    pub note: Option<String>,
    pub actions: Vec<ProfileUiAction>,
}

impl ProfileOutcome {
    pub fn push(&mut self, action: ProfileUiAction) {
        match &action {
            ProfileUiAction::Back => self.back = true,

            ProfileUiAction::OpenChat(chat_id) => self.open_chat = Some(*chat_id),
            _ => {}
        }
        self.actions.push(action);
    }
}

/// 共享内容右键菜单的一项（数据化保存：真正的 `ContextMenu` 里是 FnOnce，不能塞进 Clone 状态）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileMenuItem {
    /// `lng_downloads_view_in_chat`（ViewInChat）：打开会话并跳到该消息。
    ViewInChat { chat_id: i64, message_id: i64 },
    /// `lng_view_button_external_link`（OpenUrlTitle）：打开外部链接。
    OpenExternal(String),
}

/// 资料区信息行的右键菜单一项：复制类条目（label = 菜单文案，value = 要复制的文本）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoMenuEntry {
    pub label: String,
    pub value: String,
}

/// 资料区信息行的右键菜单请求：弹出位置 + 条目（空条目不弹）。
#[derive(Debug, Clone)]
pub struct InfoMenuRequest {
    pub position: Pos2,
    pub items: Vec<InfoMenuEntry>,
}

/// 一帧内的右键菜单请求：弹出位置 + 菜单项（无项时不弹， 同规则）。
#[derive(Debug, Clone)]
pub struct ProfileMenuRequest {
    pub position: Pos2,
    pub items: Vec<ProfileMenuItem>,
}

/// 单个标签的 UI 加载状态。store 只保存游标，不保存请求生命周期。
#[derive(Debug, Clone, Default)]
pub struct ProfileTabUiState {
    pub loading_more: bool,
    pub error: Option<String>,
}

/// 资料页局部状态。App 可持有它并通过动作回包更新加载/错误状态。
#[derive(Debug, Clone, Default)]
pub struct ProfileUiState {
    profile_id: Option<i64>,
    pub dialog: ProfileDialog,
    /// 举报会话弹窗的推进状态（reportChat 选项流，见 `super::report_chat`）。
    pub report_chat: super::report_chat::ReportChatState,
    /// 机器人「添加到群组或频道」弹窗状态（选择对话 / 管理员权限两阶段）。
    pub bot_add: BotAddState,
    pub hours_expanded: bool,
    pub music_playing: bool,
    /// 音乐正在后台建流 / 解码：卡片封面显示加载指示器，而不是暂停 / 播放图标。
    pub music_preparing: bool,
    /// 用户/机器人资料的「更多」菜单是否展开（聊天资料走 App 的会话菜单）。
    pub more_open: bool,
    /// 菜单锚点：点「更多」磁贴时的鼠标位置。
    pub more_anchor: Option<Pos2>,
    /// 刚打开的那一帧不响应「点外面关闭」，避免同一次点击把菜单立刻关掉。
    pub more_just_opened: bool,
    pub joined_override: Option<bool>,
    /// 频道是否有对应讨论组（App 每帧按 `supergroupFullInfo.linked_chat_id` 投影）：
    /// 没有就不画「查看讨论」，避免点了只弹提示。
    pub has_discussion: bool,
    /// 当前账户是否 Telegram Premium（App 每帧投影）：
    /// 「禁用分享」的菜单锁与点击判定都读它，不在页面里另查用户缓存。
    pub viewer_premium: bool,
    pub auto_delete_override: Option<u32>,
    pub tabs: HashMap<ProfileTabKey, ProfileTabUiState>,
    pub emoji_picker: Option<emoji_picker::PickerState>,
    pub emoji_picker_just_opened: bool,
    pub emoji_status_loading: bool,
    pub emoji_status_error: Option<String>,
    /// 共享内容（媒体 / 文件 / 链接 / 音乐 / 语音 / GIF）右键菜单请求；None = 本帧没请求。
    pub menu_request: Option<ProfileMenuRequest>,
    /// 资料区信息行（用户名 / 简介 / 链接 / 生日 / 位置 / 群组信息…）的复制右键菜单。
    pub info_menu: Option<InfoMenuRequest>,
    /// 菜单刚打开的那一帧不判「点外面」，避免右键同一下落点把菜单立刻关掉。
    pub info_menu_just_opened: bool,
    /// 礼物详情弹窗当前展示的礼物（ProfileDialog::GiftDetail 打开时）。
    pub gift_detail: Option<GiftTile>,
    /// Gram 钱包大卡浮层是否展开：缩略卡点击只翻这个开关，不跳设置页。
    pub wallet_open: bool,
    /// 大卡的 3D 倾斜角度（指针在卡面拖动改角度，松手回零）。
    pub wallet_tilt: crate::ui::components::wallet_card::TiltState,
    /// 收款二维码弹窗：由大卡上的 QR 芯片打开，盖在大卡之上。
    pub wallet_receive_open: bool,
    /// 请求钱包大卡在画遮罩之前抓一帧整窗快照（拖拽冻结，见 app/egui_ui.rs）。
    pub wallet_capture: bool,
    /// 刚展开的那一帧不响应「点遮罩关闭」：缩略卡是**点击**打开浮层，
    /// 同一次点击的 release 会在同一帧被当成「点了遮罩」，浮层刚开就被关掉。
    pub wallet_just_opened: bool,

    /// 本帧滚动进度 0..1：0 = 页面顶部（只有返回钮），1 = 顶部栏完全出现。
    /// hero 的昵称会按它淡出；顶部栏标题从昵称位置移动/缩放到栏中。
    pub scroll_progress: f32,
    /// 本帧滚动偏移（pt），顶部栏按它算身份列的停靠位置。
    pub scroll_offset: f32,
    /// 当前是否是底部导航「个人资料」一级页（根页面不画返回钮）。
    pub root_tab: bool,
}

impl ProfileUiState {
    pub fn sync_profile(&mut self, data: &ProfileData) {
        if self.profile_id != Some(data.id) {
            *self = Self {
                profile_id: Some(data.id),
                has_discussion: self.has_discussion,
                viewer_premium: self.viewer_premium,
                root_tab: self.root_tab,
                ..Self::default()
            };
        }
    }

    /// 打开举报弹窗（状态与 dialog 一起写，避免两处各存一份）。
    pub fn open_report(&mut self, chat_id: i64) {
        self.report_chat = super::report_chat::ReportChatState::new(chat_id);
        self.dialog = ProfileDialog::ReportChat;
    }

    /// 关闭举报弹窗并清空状态。
    pub fn close_report(&mut self) {
        self.report_chat = super::report_chat::ReportChatState::default();
        if self.dialog == ProfileDialog::ReportChat {
            self.dialog = ProfileDialog::None;
        }
    }

    pub fn effective_joined(&self, data: &ProfileData) -> bool {
        self.joined_override.unwrap_or(data.joined)
    }

    pub fn tab_state(&mut self, tab: ProfileTabKey) -> &mut ProfileTabUiState {
        self.tabs.entry(tab).or_default()
    }

    pub fn set_tab_loading_more(&mut self, tab: ProfileTabKey, loading: bool) {
        self.tab_state(tab).loading_more = loading;
    }

    pub fn set_tab_error(&mut self, tab: ProfileTabKey, error: Option<String>) {
        self.tab_state(tab).error = error;
    }

    pub fn close_dialog(&mut self) {
        self.dialog = ProfileDialog::None;
        // 关窗即丢弃本次 bot 添加流程的草稿（阶段 / 搜索词 / 选中项），下次打开重来。
        self.bot_add = BotAddState::default();
        self.gift_detail = None;
        self.emoji_picker = None;
        self.emoji_picker_just_opened = false;
        self.emoji_status_loading = false;
        self.emoji_status_error = None;
    }

    pub fn open_emoji_status(&mut self, data: &ProfileData, anchor: Rect) {
        let mut picker = emoji_picker::PickerState::new(emoji_picker::Host::Status);
        picker.set_anchor(Some(anchor));
        picker.set_selected(
            data.emoji_status
                .map(EmojiRef::Custom)
                .into_iter()
                .collect::<Vec<_>>(),
        );
        self.emoji_picker = Some(picker);
        self.emoji_picker_just_opened = true;
        self.dialog = ProfileDialog::EmojiStatus;
        self.emoji_status_loading = false;
        self.emoji_status_error = None;
    }

    pub fn reset_transient(&mut self) {
        self.close_dialog();
        self.hours_expanded = false;
        self.music_playing = false;
        self.music_preparing = false;
        self.more_open = false;
        self.more_just_opened = false;
        self.joined_override = None;
        self.auto_delete_override = None;
        self.tabs.clear();
        self.menu_request = None;
        self.info_menu = None;
        self.info_menu_just_opened = false;
        // 钱包大卡浮层 / 收款弹窗属于页面级临时状态：返回时一并收起，不留到下一次进资料页。
        self.wallet_open = false;
        self.wallet_receive_open = false;
        self.wallet_tilt = crate::ui::components::wallet_card::TiltState::default();
        close_shared_menu();
    }

    /// 关闭资料页：清掉当前页的临时状态与身份，下一次打开重新同步。
    pub fn reset_for_close(&mut self) {
        self.reset_transient();
        self.profile_id = None;
    }
}
