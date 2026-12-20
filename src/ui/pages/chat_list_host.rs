//! 会话列表宿主组件：对话列表整块区域的动作式 UI。
//!
//! 契约见 docs/ui-action-contract.md：本模块只做 egui 绘制，业务一律通过
//! ChatListHostAction 回报给 App；数据快照 ChatListHostData 全部是借用。
//!
//! 对应原 App 侧方法：
//! - chat_list_body          -> show
//! - chat_avatar_rail        -> avatar_rail
//! - chat_topics_transition  -> topics_transition
//! - chat_topics_panel       -> topics_panel_body
//! - refresh_chat_filter     -> refresh_filter
//! - chat_list_page          -> page

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Duration;

use eframe::egui::{self, Pos2, Rect, Sense, Ui, Vec2};

use crate::data::text::FolderSource;
use crate::settings::appearance::UnreadCountMode;
use crate::store::chats::ChatStore;
use crate::store::models::ChatItem;
use crate::store::topics::{TopicId, TopicItem, TopicRef};
use crate::theme::{self, Theme};
use crate::ui::components::page_swipe::Axis;
use crate::ui::components::widgets;
use crate::ui::layout::backdrop;
use crate::ui::layout::frost;
use crate::ui::layout::title_bar::TitleBarData;
use crate::ui::pages::chat_list;
use crate::ui::pages::music_player::{MusicEntryStyle, MusicPlayerEvent, MusicPlayerState};
use crate::ui::pages::search_panel;
use crate::ui::pages::topics_panel;
use crate::ui::soft_divider;

// ── 页头渐变毛玻璃 ──────────────────────────────────────────

/// 页头毛玻璃的模糊半径（逻辑点）。
const HEADER_BLUR: f32 = 24.0;

/// 顶部搜索栏 / 分组栏 / 音乐卡之间的统一间距。
///
/// 搜索区 `px-1 pt-1 pb-1`、分组栏 `mx-1`、顶部卡片 `mx-1 mt-1`，整列统一 4pt 节奏。
const TOP_GAP: f32 = 4.0;

// ── 列表顶部卡片（音乐条）───────────────────────────────────

// 顶部卡片不留 mx-1 / mt-1 外边距：卡片必须**铺满整个槽位**。
// 留 4pt 外边距时，槽位背后那块「盖住滚动行」的底色会在卡片圆角外露出白条，
// 而底色又不可能是背景的逐像素拷贝（亚克力下半透明底再叠一层必然亮一档）。
// 让卡片自己盖满槽位，就不需要这条底色带。

/// 顶部音乐卡：rounded-xl + UI_GLASS_SURFACE（不带外边距，铺满槽位）。
///
/// 只负责画卡片本身，位置由调用方按 `top_card_height` 预留：卡片必须在页头毛玻璃
/// 抓帧之后才画（抓帧顺序见 `show` 里页头那段注释），所以不能在这里自己推进光标占位。
fn show_top_card(ui: &mut Ui, player: &mut MusicPlayerState) -> Vec<MusicPlayerEvent> {
    let mut frame = egui::Frame::new()
        .fill(theme::glass_surface())
        .corner_radius(12)
        .shadow(theme::glass_shadow());
    // UI_GLASS_SURFACE 的 border-gray-200/50（深色按项目规则不描边）。
    if !theme::is_dark() {
        frame = frame.stroke(egui::Stroke::new(1.0, soft_divider()));
    }
    frame
        .show(ui, |ui| {
            crate::ui::pages::music_player::show_entry(ui, player, MusicEntryStyle::Merged)
        })
        .inner
}

/// 顶部音乐卡占用的高度（页头下沿 → 列表视口上沿）。
///
/// `egui::Frame` 的外框 = 内容 + 内边距 + 2×描边宽度：合并态入口行高固定，浅色主题多一圈
/// 1pt 描边；卡片铺满槽位（无外边距）。它必须和 `show_top_card` 画出来的外框一致，
/// 否则列表会顶到卡片上 / 卡片下面多一条缝（单测 music_card_paints_after_header_frost 守着）。
fn top_card_height() -> f32 {
    let border = if theme::is_dark() { 0.0 } else { 2.0 };
    crate::ui::pages::music_player::entry_height(MusicEntryStyle::Merged) + border
}

// ── 组件状态 ────────────────────────────────────────────────

/// 组件内部纯 UI 状态。
///
/// 会话列表的跨帧状态全部仍在 App 既有字段里：列表滚动位置由 egui 的
/// ScrollArea 按 id_salt（"chat_list_scroll", tab）自己记忆；分组滑动
/// folder_swipe / 滚到边缘切分组 scroll_switch / 搜索交叉过渡 search_swap
/// 必须和业务判定同帧生效，也继续由 App 持有并传引用。这里不复制第二份。
#[derive(Default)]
pub struct ChatListHostState {
    /// 分组栏「每个标签的未读总数」缓存（见 [`ChatListHostState::unread_totals`]）。
    unread: Vec<i32>,
    /// 上面那份缓存的失效键（数据版本 / 未读口径 / 分组集合）。
    unread_key: Option<UnreadKey>,
    /// 手机单栏主列表的下拉归档入口状态。
    archive_reveal: chat_list::ArchiveReveal,
    /// 上一帧列表滚动位置（判断下拉起手时是否在顶部）。
    last_scroll_y: f32,
    /// `last_scroll_y` 属于哪个分组：刚切分组的第一帧偏移不可信，不能拿来判归档收起。
    last_scroll_tab: Option<usize>,
    /// 分组切换动画期间滚动过：动画落定后继续吞掉滚轮平滑的余量，直到滚动动作结束。
    wheel_freeze: bool,
}

/// 分组未读汇总缓存的失效键。
#[derive(Clone, Copy, PartialEq, Eq)]
struct UnreadKey {
    revision: u64,
    mode: UnreadCountMode,
    tabs: u64,
}

impl ChatListHostState {
    /// 分组栏每个标签的未读汇总（带缓存）。
    ///
    /// 真实账号里会话上千、分组标签多个：每帧对「整表 × 每个标签」重算一遍是
    /// O(会话数 × 标签数) 的纯浪费——结果只在数据 / 未读口径 / 分组集合变化时才会变，
    /// 滚动时这笔开销直接从 16ms 帧预算里扣。这里按 `ChatStore::revision()` 缓存一份。
    fn unread_totals(
        &mut self,
        chats: &ChatStore,
        tabs: &[chat_list::FolderTab],
        mode: UnreadCountMode,
    ) -> &[i32] {
        let key = UnreadKey {
            revision: chats.revision(),
            mode,
            tabs: tabs_fingerprint(tabs),
        };
        if self.unread_key != Some(key) {
            self.unread = compute_unread_totals(chats, tabs, mode);
            self.unread_key = Some(key);
        }
        &self.unread
    }
}

/// 算一遍分组未读汇总（只在缓存失效时调用）。
fn compute_unread_totals(
    chats: &ChatStore,
    tabs: &[chat_list::FolderTab],
    mode: UnreadCountMode,
) -> Vec<i32> {
    let mut unread: Vec<i32> = vec![0; tabs.len()];
    if unread.is_empty() {
        return unread;
    }
    chats.for_each_ordered(|item| {
        if item.archived || item.order <= 0 {
            return;
        }
        let count = match mode {
            UnreadCountMode::Chats => (item.unread > 0) as i32,
            UnreadCountMode::Messages => item.unread,
        };
        if count == 0 {
            return;
        }
        for (index, tab) in tabs.iter().enumerate() {
            if tab.matches(item) {
                unread[index] += count;
            }
        }
    });
    unread
}

/// 分组集合指纹：标签数量 / 名字 / 来源。
///
/// TDLib 的文件夹列表可以在运行中重建（名字或 folder id 变了就是另一套分组），
/// 只按会话数据版本缓存会把旧标签的未读挂到新标签上。
fn tabs_fingerprint(tabs: &[chat_list::FolderTab]) -> u64 {
    let mut hasher = DefaultHasher::new();
    tabs.len().hash(&mut hasher);
    for tab in tabs {
        tab.name.hash(&mut hasher);
        // 来源用「类型 tag + 值」两段编码：三类来源共享同一片值域会撞键
        // （`Folder(-1)` 撞 `Category(0)`），靠「两种来源不同时出现」兜着太脆。
        let (tag, value): (u8, i64) = match tab.source {
            FolderSource::Main => (0, 0),
            FolderSource::Category(kind) => (1, kind as i64),
            FolderSource::Folder(id) => (2, id as i64),
        };
        tag.hash(&mut hasher);
        value.hash(&mut hasher);
    }
    hasher.finish()
}

// ── 数据快照 ────────────────────────────────────────────────

/// 全局搜索的只读投影（搜索页结果 + 分类栏）。
pub struct SearchView<'a> {
    pub category: usize,
    pub highlight: crate::ui::components::folder_bar::Highlight,
    pub loading: bool,
    pub loading_more: bool,
    pub has_more: bool,
    pub query_empty: bool,
    pub sections: &'a [(String, Vec<ChatItem>)],
    pub messages: &'a [search_panel::MessageRow],
    pub posts: &'a search_panel::PostsUi,
    pub posts_limits_ready: bool,
}

/// 话题面板的只读投影。
pub struct TopicsView<'a> {
    /// 面板正在展示的会话（topics.panel）。
    pub panel: Option<i64>,
    /// 上一次打开的会话（关闭动画期间继续画它）。
    pub panel_last: Option<i64>,
    /// 该会话的话题列表。
    pub items: &'a [TopicItem],
    pub loading: bool,
    /// 首屏是否已经回来（区分「加载中」和「没有话题」）。
    pub loaded: bool,
    /// 频道私信话题（决定请求口径与行样式）。
    pub is_direct_messages: bool,
    /// 当前打开的话题（None = 「所有消息」视图）。
    pub active: Option<TopicId>,
    pub search_open: bool,
    /// 话题搜索关键词（面板输入框直接写这个字符串）。
    pub query: &'a mut String,
    /// 刚展开搜索框：本帧把焦点交过去后清回 false。
    pub search_focus: &'a mut bool,
    /// 群成员数（页头副标题优先用它）。
    pub member_count: Option<i32>,
}

/// 对话列表整块区域的只读快照。
pub struct ChatListHostData<'a> {
    pub chats: &'a ChatStore,
    pub folder_tabs: &'a [chat_list::FolderTab],
    /// 当前分组下标（切换后由组件直接写回，和原实现同帧生效）。
    pub active_tab: &'a mut usize,
    pub settings: &'a crate::settings::Settings,
    pub theme: &'a Theme,
    /// 账号 id：话题面板动画 id 按账号区分。
    pub account_id: &'a str,
    /// 当前路由是否就是对话列表（否则列表页画「页面尚未迁移」占位）。
    pub route_is_chats: bool,
    pub route_title: &'a str,
    /// 顶部搜索框文本（App::query）。
    pub query: &'a mut String,
    pub search_mode: bool,
    pub search_focus: &'a mut bool,
    pub search_bar: &'a mut crate::ui::components::search_bar::Anim,
    pub search_swap: &'a mut search_panel::Swap,
    /// 搜索防抖是否还在等（决定 request_repaint_after）。
    pub search_debouncing: bool,
    pub search: SearchView<'a>,
    /// 单调时钟（秒），和 App::clock 同源。
    pub clock: f64,
    pub selected_chat: Option<i64>,
    /// 音乐条播放器（Some 且 music_shown 时画玻璃卡）。
    pub music: Option<&'a mut MusicPlayerState>,
    /// 音乐条是否真的有当前曲目。
    pub music_shown: bool,
    pub content_card: egui::Rect,
    pub pane_left: f32,
    /// 窄屏单栏满宽布局：顶部毛玻璃 / 收起带也跟满宽卡片一样用直角，不留侧边圆角。
    pub full_width: bool,
    pub folder_swipe: &'a mut chat_list::FolderSwipe,
    /// 是否允许对话列表自己处理触屏横向翻分组。手机端整页导航正在拖动 / 动画时
    /// 由整页手势接管，此处为 false；其余时候（含手机单栏）对话列表分组优先。
    pub folder_swipe_enabled: bool,
    pub scroll_switch: &'a mut chat_list::ScrollFolderSwitch,
    /// 分组过滤缓存（按标签下标各一份；滑动切分组时同帧渲染两页）。
    pub filters: &'a mut Vec<ChatListFilterCache>,
    pub archive_count: i32,
    /// 最近一条归档会话的预览文本（手机下拉归档行副标题）。
    pub archive_preview: &'a str,
    /// 归档会话未读总数（手机下拉归档行右侧角标）。
    pub archive_unread: i32,
    /// 首屏会话还没回来：列表为空时画加载指示器，而不是一片白。
    pub loading: bool,
    pub topics: TopicsView<'a>,
    /// Android 竖屏窄布局：原应用顶部栏（状态 emoji / 名称 / 故事堆叠 / 下载入口）
    /// 下放到对话列表页头最上方；桌面窄窗与横屏平板为 None。
    pub title_bar: Option<TitleBarData<'a>>,
    /// Android 竖屏无顶部栏：状态栏高度（逻辑点）留进页头，列表行仍可滚到状态栏后面；
    /// 其余形态为 0。
    pub top_safe: f32,
}

/// 一个标签的「分组 + 搜索」过滤结果缓存。
#[derive(Debug)]
pub struct ChatListFilterCache {
    /// 是否已经建过（空列表也算建过，用 valid 区分「没建」）。
    pub valid: bool,
    pub tab: usize,
    pub revision: u64,
    /// 小写搜索词（空串 = 不搜索）。
    pub query: String,
    /// 分组来源：TDLib 文件夹列表可能在运行中重建，标签下标不变但来源会变。
    pub folder: FolderSource,
    pub ids: Vec<i64>,
}

impl Default for ChatListFilterCache {
    fn default() -> Self {
        Self {
            valid: false,
            tab: 0,
            revision: 0,
            query: String::new(),
            folder: FolderSource::Main,
            ids: Vec::new(),
        }
    }
}

/// 一页列表的渲染结果（滚动位置 / 打开的会话 / 是否到底）。
#[derive(Clone, Copy, Debug, Default)]
pub struct ChatListPageOutput {
    pub open: Option<i64>,
    pub scroll_y: f32,
    pub max_scroll: f32,
    /// 几何上已经在底部且这一页带滚动条（是否真的再排一页由 App 判定）。
    pub wants_more: bool,
}

/// 一帧整块区域的输出。
pub struct ChatListHostOutput {
    pub actions: Vec<ChatListHostAction>,
    /// 当前活动的列表页滚动位置 / 最大可滚距离（原 ChatPageOutput 语义）。
    pub scroll_y: f32,
    pub max_scroll: f32,
    /// 当前活动列表页在底部（补页判定的几何部分）。
    pub at_bottom: bool,
    /// 本帧音乐条产生的播放器事件（App 分发）。
    pub music_events: Vec<MusicPlayerEvent>,
}

// ── 动作 ────────────────────────────────────────────────────

/// 组件唯一的输出方式：业务动作由 App 分发。
#[derive(Clone, Debug, PartialEq)]
pub enum ChatListHostAction {
    /// 打开会话（列表行 / 头像栏）。
    OpenChat(i64),
    /// 搜索结果里跳到消息。
    OpenMessage(i64, i64),
    /// 搜索栏：进入搜索态。
    EnterSearch,
    /// 搜索栏：退出搜索态。
    ExitSearch,
    /// 搜索栏右侧 +：新建会话。
    NewChat,
    /// 搜索分类栏点击。
    SelectSearchCategory(usize),
    /// 公开帖子：立即搜索。
    PostsSearch,
    /// 搜索结果滚到底补页。
    SearchLoadMore,
    /// 公开帖子 Premium 引导。
    PostsPremium,
    /// 「更多动态」横条点击。
    OpenStories(i64),
    /// 话题面板：返回（关闭面板）。
    TopicBack,
    /// 话题面板：展开 / 收起搜索框。
    ToggleTopicSearch,
    /// 话题面板：刷新（丢掉缓存重拉首屏）。
    TopicRefresh(i64),
    /// 话题面板：回到「所有消息」。
    TopicAllMessages(i64),
    /// 话题面板：选中话题。
    TopicSelect(TopicRef),
    /// 话题面板：滚到底补页。
    TopicLoadMore(i64),
    /// 归档行点击。
    OpenArchive,
    /// 下放的顶部栏：「更多」菜单的「下载」条目（开关下载面板）。
    ToggleDownloads,
    /// 下放的顶部栏：「更多」菜单的「夜间模式」条目（切换明暗主题）。
    ToggleTheme,
    /// 下放的顶部栏：头像 / 名称组点击（打开账户菜单）。
    OpenAccountMenu,
}

// ── 小工具 ──────────────────────────────────────────────────

/// 列表页渲染需要的数据（不含业务判定结果）。
struct PageCtx<'a> {
    chats: &'a ChatStore,
    filters: &'a mut Vec<ChatListFilterCache>,
    tabs: &'a [chat_list::FolderTab],
    settings: &'a crate::settings::Settings,
    selected_chat: Option<i64>,
    /// 是否冻结列表滚动：横向手势未定/已判横向，或正处于分组切换动画。
    /// 冻结期间禁用一切滚动输入并把偏移钉住，避免切换时列表被滚动 / 惯性残留。
    freeze_scroll: bool,
    /// 当前触摸手势已由分组滑动判定为纵向：滚动区直接接手拖拽，不再看自己的预判。
    folder_vertical: bool,
    route_is_chats: bool,
    route_title: &'a str,
    archive_count: i32,
    /// 手机单栏：归档入口由主列表下拉露出，而不是常驻行。
    archive_pull: bool,
    archive_reveal_h: f32,
    /// 归档行刚被滚出顶部收起时，本帧要写回主列表的滚动偏移（扣掉归档行高度）。
    archive_scroll_offset: Option<f32>,
    archive_preview: &'a str,
    archive_unread: i32,
    /// 首屏会话还没回来（列表为空时画加载指示器）。
    loading: bool,
}

// ── 渲染入口 ────────────────────────────────────────────────

/// 下放标题行产生的动作 → 对话列表宿主动作。
///
/// Android 竖屏无窗口按钮、不做原生 caption 命中同步，标题行的窗口 / 拖动 / 命中类
/// 动作在这里忽略；「更多」按钮本身只开合 egui 浮层（状态由菜单组件维护）。
fn title_row_action(
    action: crate::ui::layout::title_bar::TitleBarAction,
) -> Option<ChatListHostAction> {
    use crate::ui::layout::title_bar::TitleBarAction;
    match action {
        TitleBarAction::ToggleDownloads => Some(ChatListHostAction::ToggleDownloads),
        TitleBarAction::ToggleTheme => Some(ChatListHostAction::ToggleTheme),
        TitleBarAction::OpenAccountMenu => Some(ChatListHostAction::OpenAccountMenu),
        TitleBarAction::StartDrag
        | TitleBarAction::WindowClose
        | TitleBarAction::WindowMinimize
        | TitleBarAction::WindowMaximize
        | TitleBarAction::ToggleMoreMenu
        | TitleBarAction::SetClickZones(_) => None,
    }
}

/// 对话列表整块区域（原 App::chat_list_body）。
pub fn show(
    ui: &mut Ui,
    state: &mut ChatListHostState,
    data: &mut ChatListHostData<'_>,
) -> ChatListHostOutput {
    let mut actions: Vec<ChatListHostAction> = Vec::new();
    let mut music_events: Vec<MusicPlayerEvent> = Vec::new();

    let mut current_scroll = 0.0;
    let mut rendered_scroll: Option<f32> = None;
    let mut current_max_scroll = 0.0;
    let mut at_bottom = false;
    let settings = data.settings;
    let theme_ref = data.theme;
    let chats = data.chats;
    let tabs = data.folder_tabs;

    // 顶部铬条（「更多动态」横条 + 搜索行 + 分组栏 / 搜索分类栏）的高度。
    //
    // 搜索行 `px-1 pt-1 pb-1`（输入条 36 + 下沿 4 = 40），分组栏 / 分类栏紧接其后；
    // 分组栏高度由 folder_bar::bar_height 统一给出（soft/tabs/text 32，pills 40）。
    // 话题面板打开时整块铬条要向上收起（forum 模式里顶部 chrome 整个消失），
    // 所以这段得在话题面板早退之前算好，交给过渡一起收。
    let show_folder_bar = tabs.len() > 1;
    let search_mode = data.search_mode;
    let folder_h = if show_folder_bar || search_mode {
        crate::ui::components::folder_bar::bar_height(settings.folder_style)
    } else {
        0.0
    };
    // Android 竖屏：原应用顶部栏（状态 emoji / TDEEEG / 故事堆叠 / 下载）下放为
    // 对话列表页头最上面的一行，高度沿用原标题栏高度（桌面窄窗 / 横屏平板为 None → 0）。
    let title_h = data.title_bar.as_ref().map_or(0.0, |bar| bar.height);
    // Android 竖屏无顶部栏：状态栏高度留进页头（标题行放在安全区下沿），列表行仍可从
    // 面板顶边（屏幕顶边）开始画，滚动时穿到状态栏后面透出来；桌面 / 横屏平板为 0。
    let top_safe = data.top_safe.max(0.0);
    let header_h = crate::ui::components::search_bar::ROW_H + folder_h;
    let story_h = if !search_mode {
        crate::ui::components::story_ring::strip_height(ui.ctx())
    } else {
        0.0
    };

    // 话题面板（对话列表 layout=list 的论坛群 / 受管理私信群）：
    // 话题列表从右侧滑入，左边的会话列表被它压过之后收成头像栏，顶部铬条同时收起。
    let panel_target = if data.topics.panel.is_some() {
        1.0
    } else {
        0.0
    };
    // 时长 0.25s；曲线在过渡里按 cubic-bezier(.4,0,.2,1)
    // 施加，因为 `animate_value_with_time` 本身是线性的。
    let panel_anim = ui.ctx().animate_value_with_time(
        egui::Id::unique(("chat_topics_panel", data.account_id)),
        panel_target,
        0.25,
    );
    // 截图钩子（同 TD_SEARCH_ANIM）：TD_TOPIC_ANIM=0..1 把话题面板过渡冻结在指定进度，
    // 用来验收动画中段（列表被面板压住 / 头像栏淡入）。release 构建里没有。
    #[cfg(debug_assertions)]
    let panel_anim = std::env::var("TD_TOPIC_ANIM")
        .ok()
        .and_then(|text| text.parse::<f32>().ok())
        .map_or(panel_anim, |value| value.clamp(0.0, 1.0));
    if let Some(panel_chat) = data.topics.panel.or(data.topics.panel_last) {
        if data.topics.panel.is_some() || panel_anim > 0.002 {
            topics_transition(
                ui,
                data,
                panel_chat,
                panel_anim,
                top_safe + title_h + story_h + header_h,
                top_safe + title_h + story_h,
                &mut actions,
            );
            return ChatListHostOutput {
                actions,
                scroll_y: 0.0,
                max_scroll: 0.0,
                at_bottom: false,
                music_events,
            };
        }
    }

    let mut open: Option<i64> = None;
    // 顶部搜索：分类高亮滑动 / 搜索页交叉过渡。
    let now = data.clock;
    data.search_swap.set_target(data.search_mode, now);
    let swap = data.search_swap.tick(now);
    if data.search_swap.animating() {
        ui.ctx().request_repaint();
    }
    if data.search_debouncing {
        ui.ctx().request_repaint_after(Duration::from_millis(60));
    }
    // 页头高度 / 分组栏高度在上面的铬条那一段一起算过（话题过渡要用）。
    // 页头下沿渐隐带：最大高度 / 「长出来」的距离 / 静止时的短尾。
    // 静止也要留一条短尾，玻璃下沿才不会在壁纸上切出一条硬边。
    const FADE_H: f32 = 16.0;
    const FADE_MIN: f32 = 8.0;
    const FADE_GROW: f32 = 24.0;

    // 顶部三段（搜索栏 / 分组栏 / 音乐卡）的落位全部按显式 4pt 间距推进。
    // 全局 item_spacing.y 是 6：直接 allocate 会把额外 6pt 插进搜索栏与分组栏之间，
    // 而 header_h 又只按「搜索行 40 + 分组栏高」算，最终变成搜索↔分组 10pt、
    // 分组↔音乐卡 0pt。这里只在占位期间把竖向 item_spacing 归零，算完立即恢复，
    // 不污染列表 / 搜索结果的排版。
    let saved_item_spacing = ui.spacing().item_spacing;
    ui.spacing_mut().item_spacing.y = 0.0;

    let panel = ui.max_rect();
    // 状态栏安全区留白 + 下放的原顶部栏行：页头顶部占位（真正绘制在毛玻璃之后，保证文字 / 图标清晰）。
    // 留白先占位，列表内容 / 裁剪上沿仍可回到 panel.top，状态栏后面能看到滚动内容。
    let title_rect = Rect::from_min_size(
        egui::pos2(panel.left(), panel.top() + top_safe),
        egui::vec2(panel.width(), title_h),
    );
    if top_safe > 0.0 {
        ui.allocate_exact_size(egui::vec2(panel.width(), top_safe), egui::Sense::hover());
    }
    if title_h > 0.0 {
        ui.allocate_exact_size(egui::vec2(panel.width(), title_h), egui::Sense::hover());
    }
    // 「更多动态」展开条：原标题栏行下方、搜索栏上方，搜索态隐藏（高度在话题面板判断之前已经取过）。
    if story_h > 0.0 {
        if let Some(chat_id) = crate::ui::components::story_ring::story_overflow_strip(ui) {
            actions.push(ChatListHostAction::OpenStories(chat_id));
        }
    }
    // 页头在「更多动态」展开条之下。
    let header_top = panel.top() + top_safe + title_h + story_h;
    let header_rect = Rect::from_min_max(
        egui::pos2(panel.left(), header_top),
        egui::pos2(panel.right(), header_top + header_h),
    );

    // 触屏左右滑动切分组：只读原始 Touch 事件，鼠标拖拽不受影响。
    // 手机单栏：列表内有多个分组时先切分组；到了最后一个分组页继续左滑，
    // 整页导航才接管（见 MobilePager::update_with_nested）。整页手势正在拖动 /
    // 动画时由整页接管，这里只推进已有分组动画，不消费触屏。
    if !search_mode {
        if !data.folder_swipe_enabled {
            data.folder_swipe.tick(ui.ctx());
        } else if let Some(i) = data.folder_swipe.update(
            ui.ctx(),
            panel,
            header_rect.bottom(),
            *data.active_tab,
            tabs.len(),
        ) {
            *data.active_tab = i;
        }
    }

    // 页头先占位：列表页只落在内容区里，不伸到页头下面。
    ui.allocate_exact_size(egui::vec2(panel.width(), header_h), egui::Sense::hover());

    // 本帧是否有列表顶部卡片（音乐条）。这里只占位、不画：毛玻璃的 grab-pass 抓的是
    // 它之前提交的 framebuffer，卡片画在抓帧之前会被一起糊掉，页头下沿的渐隐带也会把
    // 卡片顶部压成一块实色。卡片内容等页头画完再补。
    let mut top_card: Option<Rect> = None;
    if !search_mode && data.selected_chat.is_none() && data.music_shown {
        // 没有分组栏时，搜索行自带的 4pt 下沿（ROW_H - BAR_H）已经提供了间距；
        // 有分组栏时页头下沿刚好是分组栏底边，音乐卡再按同一 4pt 节奏下移。
        if folder_h > 0.0 {
            ui.add_space(TOP_GAP);
        }
        top_card = Some(
            ui.allocate_exact_size(
                egui::vec2(panel.width(), top_card_height()),
                egui::Sense::hover(),
            )
            .0,
        );
    }

    // 1) 常规列表 ↔ 搜索页：离开 0.1s、进入 0.14s，纯淡入淡出、位置不动。
    let list_rect = ui.available_rect_before_wrap();
    // 手机单栏：主对话列表 + 「对话列表」归档位置 + 有归档会话时，向下拉才露出归档行。
    let archive_pull = data.full_width
        && data.route_is_chats
        && !search_mode
        && swap.normal > 0.001
        && data.selected_chat.is_none()
        && data.archive_count > 0
        && data.settings.archive_position.effective_for_layout(true)
            == crate::settings::ArchivePosition::Top
        && tabs
            .get(*data.active_tab)
            .is_some_and(|tab| tab.source == FolderSource::Main);
    let last_scroll =
        (state.last_scroll_tab == Some(*data.active_tab)).then_some(state.last_scroll_y);
    let archive_collapsed = state.archive_reveal.update(
        ui.ctx(),
        list_rect,
        list_rect.top(),
        last_scroll,
        archive_pull,
    );
    let archive_scroll_offset = if archive_collapsed && archive_pull {
        Some((last_scroll.unwrap_or(0.0) - chat_list::ARCHIVE_ROW_H).max(0.0))
    } else {
        None
    };
    let archive_reveal_h = if archive_pull {
        state.archive_reveal.reveal() * chat_list::ARCHIVE_ROW_H
    } else {
        0.0
    };
    let archive_preview = data.archive_preview;
    let archive_unread = data.archive_unread;
    ui.spacing_mut().item_spacing = saved_item_spacing;
    // 列表内容裁剪上沿 = 页头顶边：行必须能画到页头背后，页头毛玻璃的抓帧才有真实内容可糊
    // （收到列表视口上沿的话，页头里只剩一块同色底，模糊层没有可糊的东西，看着就是实底）。
    // 顶部音乐卡也挡在页头下面，但它和它的背景遮罩都画在这批行之后，滚上来的行不会露出来。
    // 没有展开条时允许列表行滚到原标题栏行背后（页头毛玻璃要糊到真实内容）；
    // 展开条显示时仍在整块页头之下裁剪（展开条先画，不能被后面的行盖住）。
    let content_clip_top = if story_h <= 0.5 {
        panel.top()
    } else {
        header_rect.top()
    };
    // 搜索态不再做列表内联过滤（关键词只作用于搜索页）。
    let query = String::new();
    // 必须在 ScrollArea 消费前抓走滚轮量，否则这里只剩 0。
    let wheel_delta = ui.input(|i| i.smooth_scroll_delta.y);
    let touch_vertical = data.folder_swipe.vertical_input();
    let touch_input = touch_vertical.abs() > 0.05;
    let touch_released = data.folder_swipe.touch_released();
    let pointer_over_list = ui.rect_contains_pointer(list_rect);
    let slide = data.folder_swipe.page_slide();
    let gesture_axis = data.folder_swipe.gesture_axis();
    let folder_vertical = matches!(gesture_axis, Some(Axis::Vertical));
    // 横向手势方向还没定 / 已定横向，以及分组滑动（跟手或收尾动画）期间，列表都不滚动。
    // 滑动分支里每帧都冻结，切页动画（含点击标签）同样不再响应滚轮和触控惯性。
    let gesture_freeze =
        slide.is_some() || matches!(gesture_axis, Some(Axis::Undecided | Axis::Horizontal));
    // 切页时滚动输入的平滑余量不能在动画落定后再把列表滚起来：冻结期间出现过
    // 滚动输入就把余量吞到滚动动作结束；一有新的滚轮 / 触摸手势立刻恢复正常滚动。
    let wheel_scrolling = ui.input(|i| i.is_scrolling());
    let new_wheel_event = ui.input(|i| {
        i.events
            .iter()
            .any(|event| matches!(event, egui::Event::MouseWheel { .. }))
    });
    if gesture_freeze {
        state.wheel_freeze |= wheel_scrolling;
    } else if state.wheel_freeze && (gesture_axis.is_some() || new_wheel_event || !wheel_scrolling)
    {
        state.wheel_freeze = false;
    }
    let freeze_scroll = gesture_freeze || state.wheel_freeze;
    let settings = data.settings;
    let mut search_action = search_panel::Action::None;
    if swap.normal > 0.001 {
        ui.scope(|ui| {
            ui.set_opacity(swap.normal);
            // 列表页：支持横向跟手滑动。滑动/切换期间同时渲染 from/to 两页，
            // 按 progress 平移；页内纵向滚动状态按 tab 分开保存。
            if let Some(slide) = slide {
                let dir = if slide.to > slide.from { 1.0 } else { -1.0 };
                let w = list_rect.width();
                let from_x = list_rect.left() - dir * slide.progress * w;
                let to_x = list_rect.left() + dir * (1.0 - slide.progress) * w;
                // 视觉上左边那页先画、右边后画，交界处不会被反序覆盖。
                let mut pages = [(slide.from, from_x), (slide.to, to_x)];
                if from_x > to_x {
                    pages.swap(0, 1);
                }
                for (tab, x) in pages {
                    let active_page = tab == *data.active_tab;
                    let out = page(PageArgs {
                        ui,
                        tab,
                        x,
                        list_rect,
                        content_clip_top,
                        query: &query,
                        show_scrollbar: false,
                        ctx: PageCtx {
                            chats,
                            filters: data.filters,
                            tabs,
                            settings,
                            selected_chat: data.selected_chat,
                            freeze_scroll,
                            folder_vertical,
                            route_is_chats: data.route_is_chats,
                            route_title: data.route_title,
                            archive_count: data.archive_count,
                            archive_pull,
                            archive_reveal_h,
                            archive_scroll_offset,
                            archive_preview,
                            archive_unread,
                            loading: data.loading,
                        },
                        actions: &mut actions,
                    });
                    if active_page {
                        current_scroll = out.scroll_y;
                        rendered_scroll = Some(out.scroll_y);
                        current_max_scroll = out.max_scroll;
                        at_bottom = out.wants_more;
                    }
                    if let Some(id) = out.open {
                        open = Some(id);
                    }
                }
            } else {
                let out = page(PageArgs {
                    ui,
                    tab: *data.active_tab,
                    x: list_rect.left(),
                    list_rect,
                    content_clip_top,
                    query: &query,
                    show_scrollbar: true,
                    ctx: PageCtx {
                        chats,
                        filters: data.filters,
                        tabs,
                        settings,
                        selected_chat: data.selected_chat,
                        freeze_scroll,
                        folder_vertical,
                        route_is_chats: data.route_is_chats,
                        route_title: data.route_title,
                        archive_count: data.archive_count,
                        archive_pull,
                        archive_reveal_h,
                        archive_scroll_offset,
                        archive_preview,
                        archive_unread,
                        loading: data.loading,
                    },
                    actions: &mut actions,
                });
                current_scroll = out.scroll_y;
                rendered_scroll = Some(out.scroll_y);
                current_max_scroll = out.max_scroll;
                at_bottom = out.wants_more;
                open = out.open;
            }
        });
    } else if swap.search > 0.001 {
        let view = search_panel::View {
            category: data.search.category,
            highlight: data.search.highlight,
            loading: data.search.loading,
            loading_more: data.search.loading_more,
            has_more: data.search.has_more,
            query_empty: data.search.query_empty,
            sections: data.search.sections,
            messages: data.search.messages,
            posts: data.search.posts,
            posts_limits_ready: data.search.posts_limits_ready,
        };
        ui.scope(|ui| {
            ui.set_opacity(swap.search);
            search_action = search_panel::results_ui(ui, &view, settings);
        });
    }

    // 滚到顶/底继续滚动：累计过冲，过阈值并短暂停留后切到相邻分组。
    let mut switch_visual = None;
    if swap.normal > 0.001 {
        let switch_busy = freeze_scroll;
        let switch_out = data.scroll_switch.update(
            ui.ctx(),
            settings.appearance_extra.scroll_switch_folder,
            pointer_over_list,
            wheel_delta + touch_vertical,
            touch_input,
            touch_released,
            current_scroll,
            current_max_scroll,
            *data.active_tab,
            tabs.len(),
            switch_busy,
        );
        if let Some(target) = switch_out.switch_to {
            let now = ui.ctx().input(|i| i.time);
            data.folder_swipe.animate_to(*data.active_tab, target, now);
            *data.active_tab = target;
        }
        switch_visual = switch_out.visual;
    }

    // 2) 页头：渐变毛玻璃。抓页头背后已经画好的列表内容 → 高斯模糊 → 带纵向 coverage 合成：
    //    越靠页头顶部磨砂越强，往下线性淡出，到页头下沿的渐隐带里收到 0——内容是「糊着淡出」。
    //
    //    页头与渐隐带必须**一次**抓取、一次模糊：拆成两块提交的话，每块的高斯核只能取到
    //    自己矩形那一侧的内容，交界处两条模糊结果对不上，会留一条接缝（见 frost_passes 注释）。
    {
        let card = data.content_card;
        if card.width() > 1.0 && card.height() > 1.0 {
            let right = if data.pane_left > card.left() + 40.0 {
                data.pane_left
            } else {
                header_rect.right()
            };
            let content_bg = theme_ref.content_bg();
            // 「更多动态」展开时页头下移，玻璃从页头上沿开始（横条区域要露出来）。
            let at_card_top = story_h <= 0.5;
            let cover_top = if at_card_top {
                card.top()
            } else {
                header_rect.top().max(card.top())
            };
            let top_left_round = if at_card_top && !data.full_width {
                egui::CornerRadius {
                    nw: 12,
                    ne: 0,
                    sw: 0,
                    se: 0,
                }
            } else {
                egui::CornerRadius::ZERO
            };
            // 下沿渐隐带随滚动「长出来」：停在顶部时页头下面还没有行，留一条短尾就够；
            // 滚过 FADE_GROW 长到 FADE_H，钻到页头底下的行在这条带子里淡出。
            let scrolled = current_scroll.max(0.0);
            let grow = backdrop::smoothstep((scrolled / FADE_GROW).min(1.0));
            let fade_h = FADE_MIN + (FADE_H - FADE_MIN) * grow;
            let glass = Rect::from_min_max(
                egui::pos2(card.left(), cover_top),
                egui::pos2(right, header_rect.bottom() + fade_h),
            );
            // 纯磨砂，**不叠同色膜**：tint 透明，模糊本身就是全部观感（叠一层白膜就成「白色玻璃」）。
            // coverage 从页头顶部 1 线性降到下沿 0——越靠上越糊、越靠下越清，整条页头是渐变的。
            // Android 竖屏无顶部栏时 cover_top = 卡片顶边（屏幕顶边），状态栏留白带与标题行 / 搜索栏
            // 共用这同一次毛玻璃：不能把状态栏那条单独拆成一个过渡 pass，否则两块 coverage 不同的
            // 模糊区域之间会出现一条可见的横向分界线。
            let mut pass =
                frost::BackdropPass::new(glass, 0.0, HEADER_BLUR).with_corners(top_left_round);
            pass.coverage_top = 1.0;
            pass.coverage_bottom = 0.0;
            let mut frosted = false;
            if let Some(frost) = ui
                .ctx()
                .data(|d| d.get_temp::<frost::Frost>(frost::handle_id()))
            {
                frosted = frost.frost_passes(ui, &[pass]);
            }
            // 老显卡 / 无 GL3.3：退回「背景色本身按 smoothstep alpha 再铺一遍」——
            // 遮罩色 = 背景色，边界肉眼不可见，只是少了模糊。
            if !frosted {
                let cover = Rect::from_min_max(
                    egui::pos2(card.left(), cover_top),
                    egui::pos2(right, header_rect.bottom() + 1.0),
                );
                backdrop::paint_cover(backdrop::CoverArgs {
                    ui,
                    full: card,
                    target: cover,
                    corners: top_left_round,
                    settings,
                    content_bg,
                    alpha_top: 0xff,
                    alpha_bottom: 0xff,
                });
                let fade = Rect::from_min_max(
                    egui::pos2(card.left(), header_rect.bottom()),
                    egui::pos2(right, header_rect.bottom() + fade_h),
                );
                backdrop::paint_cover(backdrop::CoverArgs {
                    ui,
                    full: card,
                    target: fade,
                    corners: egui::CornerRadius::ZERO,
                    settings,
                    content_bg,
                    alpha_top: 0xff,
                    alpha_bottom: 0,
                });
            }
        }
    }
    // 页头区域不接收列表的点击（否则会误点到底下被盖住的行）。
    // 没有展开条时列表行可以滚到标题行背后，所以拦截区要连同标题行一起盖住；
    // 展开条显示时保留原 header_rect（展开条头像的点击先于拦截区注册，不能被抢走）。
    let header_block = if title_h > 0.0 && story_h <= 0.5 {
        // 状态栏留白 + 标题行 + 搜索 / 分组页头整块拦截，避免点空白时误触滚到后面的会话行。
        Rect::from_min_max(panel.min, header_rect.max)
    } else {
        header_rect
    };
    ui.interact(
        header_block,
        ui.scope_id().with("chat_list_header_block"),
        egui::Sense::click(),
    );

    // 3a) 下放的原顶部栏行（状态 emoji / TDEEEG / 故事堆叠 / 更多菜单）：
    // 画在毛玻璃之后，文字和可点击区保持清晰；点击动作并入列表宿主动作。
    if let Some(bar) = data.title_bar.as_ref() {
        let mut title_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("chat_list_title_row")
                .max_rect(title_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        let mut title_state = crate::ui::layout::title_bar::TitleBarUi;
        let title_actions =
            crate::ui::layout::title_bar::show_row(&mut title_ui, &mut title_state, bar, false);
        for action in title_actions {
            if let Some(action) = title_row_action(action) {
                actions.push(action);
            }
        }
    }

    // 3) 页头本身画在遮挡层之上：搜索栏 +（分组栏 / 搜索分类栏）。
    let mut head = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(header_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    // 搜索栏的 ROW_H 已自带下沿 4pt；分组栏 / 分类栏必须紧接在它后面，
    // 不能再被全局 item_spacing 插进第二段间距（见 show 开头的占位说明）。
    head.spacing_mut().item_spacing.y = 0.0;
    let style = settings.folder_style;
    let bar_action = crate::ui::components::search_bar::bar(
        &mut head,
        data.query,
        search_mode,
        data.search_bar,
        style,
        data.search_focus,
    );
    match bar_action {
        crate::ui::components::search_bar::Action::Enter => {
            actions.push(ChatListHostAction::EnterSearch)
        }
        crate::ui::components::search_bar::Action::Exit => {
            actions.push(ChatListHostAction::ExitSearch)
        }
        crate::ui::components::search_bar::Action::NewChat => {
            actions.push(ChatListHostAction::NewChat)
        }
        crate::ui::components::search_bar::Action::None => {}
    }
    // 分组标签栏 + 每个分组的未读总数；只有一个「全部」标签时整条不渲染。
    if show_folder_bar && swap.normal > 0.001 {
        // 未读汇总走缓存：数据 / 口径 / 分组都没变时一帧只读一份 Vec，
        // 不再「整表会话 × 每个标签」重算（见 ChatListHostState::unread_totals）。
        let unread = state.unread_totals(chats, tabs, settings.appearance_extra.unread_count_mode);
        let highlight = data.folder_swipe.highlight(*data.active_tab);
        // 实际上 data.folder_tabs 本身就是 &'a [FolderTab]，没有冲突。
        if let Some(i) = chat_list::folder_tabs(
            &mut head,
            tabs,
            *data.active_tab,
            unread,
            settings,
            highlight,
        ) {
            if i != *data.active_tab {
                // 点击切换也走同一段高亮 + 列表页滑动，和触屏滑动观感一致。
                let now = head.ctx().input(|i| i.time);
                data.folder_swipe.animate_to(*data.active_tab, i, now);
                *data.active_tab = i;
            }
        }
    }
    // 搜索分类栏（顶部 SlidingTabBar，与分组栏同款）。
    if swap.search > 0.001 {
        let view = search_panel::View {
            category: data.search.category,
            highlight: data.search.highlight,
            loading: data.search.loading,
            loading_more: data.search.loading_more,
            has_more: data.search.has_more,
            query_empty: data.search.query_empty,
            sections: data.search.sections,
            messages: data.search.messages,
            posts: data.search.posts,
            posts_limits_ready: data.search.posts_limits_ready,
        };
        if let Some(index) = search_panel::category_bar(&mut head, &view, settings) {
            actions.push(ChatListHostAction::SelectSearchCategory(index));
        }
    }

    // 顶部音乐卡画在页头之后：卡片不能参与毛玻璃抓帧（会被一起糊掉），
    // 也不能被页头下沿的渐隐带当实色盖住；行钻到卡片底下由它和上面那层背景遮罩挡住。
    if let Some(slot) = top_card {
        if let Some(player) = data.music.take() {
            let mut card_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(slot)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            music_events.extend(show_top_card(&mut card_ui, player));
        }
    }

    // 阈值浮窗画在页头之后、列表之上，并裁在列表视口内，不会盖住页头。
    if let Some(visual) = switch_visual {
        if let Some(tab) = tabs.get(visual.target) {
            chat_list::scroll_switch_popup(ui, list_rect, visual, &tab.name);
        }
    }

    // 搜索结果点击：打开会话 / 跳到消息。
    match search_action {
        search_panel::Action::OpenChat(id) => open = Some(id),
        search_panel::Action::OpenMessage(chat_id, message_id) => {
            actions.push(ChatListHostAction::OpenMessage(chat_id, message_id));
        }
        search_panel::Action::Category(index) => {
            actions.push(ChatListHostAction::SelectSearchCategory(index));
        }
        search_panel::Action::PostsSearch => actions.push(ChatListHostAction::PostsSearch),
        search_panel::Action::LoadMore => actions.push(ChatListHostAction::SearchLoadMore),
        search_panel::Action::PostsPremium => actions.push(ChatListHostAction::PostsPremium),
        search_panel::Action::None => {}
    }

    if let Some(scroll_y) = rendered_scroll {
        state.last_scroll_y = scroll_y;
        state.last_scroll_tab = Some(*data.active_tab);
    }
    if let Some(id) = open {
        actions.push(ChatListHostAction::OpenChat(id));
    }
    ChatListHostOutput {
        actions,
        scroll_y: current_scroll,
        max_scroll: current_max_scroll,
        at_bottom,
        music_events,
    }
}

// ── 列表页（原 App::chat_list_page）─────────────────────────

/// `page` 的参数（参数较多，收进结构体）。
struct PageArgs<'a, 'b> {
    ui: &'a mut Ui,
    tab: usize,
    x: f32,
    list_rect: Rect,
    content_clip_top: f32,
    query: &'a str,
    show_scrollbar: bool,
    ctx: PageCtx<'b>,
    actions: &'a mut Vec<ChatListHostAction>,
}

/// 一个分组页：虚拟列表（行片 / 裁剪 / 滚动条）。
fn page(args: PageArgs<'_, '_>) -> ChatListPageOutput {
    let PageArgs {
        ui,
        tab,
        x,
        list_rect,
        content_clip_top,
        query,
        show_scrollbar,
        ctx,
        actions,
    } = args;
    let page_rect = Rect::from_min_size(egui::pos2(x, list_rect.top()), list_rect.size());
    let mut page_ui = ui.new_child(egui::UiBuilder::new().max_rect(page_rect));
    // 横向只露对话列表视口；纵向上沿由 content_clip_top 决定。
    let clip = Rect::from_min_max(
        egui::pos2(list_rect.left(), content_clip_top),
        list_rect.max,
    );
    page_ui.set_clip_rect(clip.intersect(ui.clip_rect()));
    // 滚动条贴到分栏线：滚动区右缘跨过面板 4pt 内边距，行宽保持不变。
    let mut page_scroll_ui = crate::ui::scroll_ui_to_split(&mut page_ui);

    // 触控竖向滚动统一由列表接管（起点落在会话行 / 头像等子控件上也能滚）。
    let scroll_salt = ("chat_list_scroll", tab);
    let scroll_id = page_scroll_ui.make_persistent_id(egui::IdSalt::new(scroll_salt));
    let mut scroll =
        crate::ui::components::touch_scroll::vertical(scroll_salt).auto_shrink([false, false]);
    if !show_scrollbar {
        // 跟手滑动时两侧都挂滚动条会打架，而且会停在视口中间。
        scroll = scroll.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    }
    // 临时调试：TD_LIST_SCROLL=160 可以把列表预置到某个滚动位置，方便截图验收。
    let mut offset_override = None;
    if let Ok(v) = std::env::var("TD_LIST_SCROLL") {
        if let Ok(f) = v.parse::<f32>() {
            offset_override = Some(f);
        }
    }
    // 归档行滚出顶部被收起：本帧把主列表偏移扣掉归档行高度，保持可见行不跳。
    if let Some(offset) = ctx.archive_scroll_offset {
        if ctx
            .tabs
            .get(tab)
            .is_some_and(|tab| tab.source == FolderSource::Main)
        {
            offset_override = Some(offset);
        }
    }
    // 冻结：禁掉所有滚动来源并把位置钉住。若此刻 ScrollArea 还带着惯性速度，
    // 丢掉它的持久化状态再以当前偏移重建（速度归零），切页后不会继续滑。
    if ctx.freeze_scroll {
        let state = egui::scroll_area::State::load(page_scroll_ui.ctx(), scroll_id);
        let frozen = offset_override
            .or_else(|| state.as_ref().map(|s| s.clamped_offset().y))
            .unwrap_or(0.0);
        if state.is_some_and(|s| s.velocity().length_sq() > 0.0001) {
            page_scroll_ui
                .ctx()
                .data_mut(|d| d.remove::<egui::scroll_area::State>(scroll_id));
        }
        offset_override = Some(frozen);
        scroll = scroll.scroll_source(egui::scroll_area::ScrollSource::NONE);
    }
    if let Some(offset) = offset_override {
        scroll = scroll.vertical_scroll_offset(offset);
    }

    let mut open = None;
    refresh_filter(&mut *ctx.filters, tab, query, ctx.chats, ctx.tabs);
    // 当前列表页的 TDLib 列表：行上的图钉 / 置顶菜单都按它判断。
    let list_source = ctx.tabs[tab].source;
    let show_archive = !ctx.archive_pull
        && list_source == FolderSource::Main
        && query.is_empty()
        && ctx.settings.archive_position == crate::settings::ArchivePosition::Top;
    let archive_count = ctx.archive_count;
    let archive_preview = ctx.archive_preview;
    let archive_unread = ctx.archive_unread;
    let plus99 = ctx.settings.unread_99_plus;
    // 列表页 px-1 py-1：顶部 4。
    const LIST_TOP_PAD: f32 = 4.0;
    // 行高固定：可见行区间直接按视口算，只对区间内调用 chat_row，其余 add_space 占位。
    if ctx.freeze_scroll {
        // 冻结期间不接受拖拽：不再把拖拽权交给本次手势里的任何滚动区。
    } else if ctx.folder_vertical {
        // 方向已由分组滑动判定为纵向：手势中途从横向交还列表时也要能直接接手。
        crate::ui::components::touch_scroll::claim_vertical_drag(&page_scroll_ui, scroll_salt);
    } else {
        crate::ui::components::touch_scroll::prepare(&page_scroll_ui, scroll_salt);
    }
    let out = scroll.show(&mut page_scroll_ui, |ui| {
        crate::ui::keep_content_width(ui);
        // Rect::union 求的是外接矩形：把裁剪上沿从视口上沿拉到 content_clip_top，
        // 等于把「视口上沿 → content_clip_top」整段一起放开。
        let mut content_clip = ui.clip_rect();
        content_clip.min.y = content_clip.min.y.min(content_clip_top);
        ui.set_clip_rect(content_clip);
        // 内容坐标 → 视口范围：clip 是屏幕坐标，减掉内容起点就是「滚了多远」。
        let content_top = ui.cursor().min.y;
        let clip = ui.clip_rect();
        let visible_top = clip.min.y - content_top;
        let visible_bottom = clip.max.y - content_top;
        const OVERSCAN: f32 = chat_list::ROW_H * 2.0;
        ui.add_space(LIST_TOP_PAD);
        if !ctx.route_is_chats {
            crate::ui::centered_hint(
                ui,
                crate::i18n::tr_text("{} 页面尚未迁移").replacen("{}", ctx.route_title, 1),
            );
            return;
        }
        if std::env::var_os("TD_TRACE").is_some() {
            let sample: Vec<String> = ctx
                .chats
                .sorted()
                .iter()
                .take(3)
                .map(|c| {
                    format!(
                        "{}:order={},arch={},title={}",
                        c.id, c.order, c.archived, c.title
                    )
                })
                .collect();
            eprintln!(
                "[list] tab={tab} folder={:?} all={} items={} archived={} sample={:?}",
                ctx.tabs[tab].source,
                ctx.chats.len(),
                ctx.filters[tab].ids.len(),
                ctx.chats.archived_count(),
                sample
            );
        }
        let ids = &ctx.filters[tab].ids;
        let rows = ids.len();
        let mut y = LIST_TOP_PAD;
        if show_archive {
            let archive_h = chat_list::ARCHIVE_ROW_H;
            if y + archive_h >= visible_top - OVERSCAN {
                if chat_list::archive_row_ex(
                    ui,
                    archive_count,
                    archive_preview,
                    archive_unread,
                    plus99,
                    true,
                ) {
                    actions.push(ChatListHostAction::OpenArchive);
                }
            } else {
                ui.add_space(archive_h);
            }
            y += archive_h;
        }
        if ctx.archive_pull && ctx.archive_reveal_h > 0.01 {
            let reveal_h = ctx.archive_reveal_h.min(chat_list::ARCHIVE_ROW_H);
            let width = ui.available_width();
            let (slot, _) = ui.allocate_exact_size(Vec2::new(width, reveal_h), Sense::hover());
            let row_rect = Rect::from_min_size(
                Pos2::new(slot.left(), slot.bottom() - chat_list::ARCHIVE_ROW_H),
                Vec2::new(slot.width(), chat_list::ARCHIVE_ROW_H),
            );
            let mut row_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("chat_list_archive_pull_row")
                    .max_rect(row_rect),
            );
            row_ui.set_clip_rect(slot.intersect(ui.clip_rect()));
            let fully_open = reveal_h >= chat_list::ARCHIVE_ROW_H - 0.5;
            if chat_list::archive_row_ex(
                &mut row_ui,
                archive_count,
                archive_preview,
                archive_unread,
                plus99,
                fully_open,
            ) {
                actions.push(ChatListHostAction::OpenArchive);
            }
            y += reveal_h;
        }
        if rows == 0 {
            // 首屏：会话还在路上时画加载指示器（ChatList 无数据不画东西
            // 但客户端冷启动首屏一片空白容易被当成卡死）。
            // 搜索无结果仍只显示空文案，不要在那里转圈。
            if ctx.loading && query.is_empty() {
                let center = Pos2::new(ui.max_rect().center().x, ui.max_rect().center().y - 24.0);
                widgets::spinner_at(
                    ui,
                    egui::Rect::from_center_size(center, egui::vec2(32.0, 32.0)),
                );
            } else {
                chat_list::empty_hint(
                    ui,
                    if query.is_empty() {
                        "这个分组还没有会话"
                    } else {
                        "没有匹配的会话"
                    },
                );
            }
        } else {
            let first = if visible_top + OVERSCAN > y {
                (((visible_top - OVERSCAN - y) / chat_list::ROW_H)
                    .floor()
                    .max(0.0) as usize)
                    .min(rows)
            } else {
                0
            };
            if first > 0 {
                ui.add_space(first as f32 * chat_list::ROW_H);
            }
            let visible_rows = (((visible_bottom - visible_top + OVERSCAN * 2.0) / chat_list::ROW_H)
                .ceil()
                .max(0.0) as usize)
                + 1;
            let last = (first + visible_rows).min(rows);
            for index in first..last {
                let Some(item) = ctx.chats.get(ids[index]) else {
                    continue;
                };
                let selected = ctx.selected_chat == Some(item.id);
                let pinned = list_source.is_pinned(item);
                if chat_list::chat_row(ui, item, selected, pinned, ctx.settings).clicked() {
                    open = Some(item.id);
                }
            }
            let rest = rows.saturating_sub(last);
            if rest > 0 {
                ui.add_space(rest as f32 * chat_list::ROW_H);
            }
        }
        // 列表视口已铺到屏幕底边（透明导航栏）：末尾补上仍压在视口里的手势条高度，
        // 滚到底时最后一个会话能停在手势条上方；首屏 / 滚动中的行本身仍画到屏幕底边。
        ui.add_space(crate::ui::bottom_scroll_pad(ui));
    });
    let scroll_y = out.state.clamped_offset().y;
    let max_scroll = (out.content_size.y - out.inner_rect.height()).max(0.0);
    // 到底再拉一批：是否真的再排一页由 App
    // 按「已到底 / 已补页次数 / 是否已排队」判定，这里只回报几何位置。
    let wants_more =
        show_scrollbar && (max_scroll <= 0.0 || scroll_y >= max_scroll - chat_list::ROW_H * 3.0);

    ChatListPageOutput {
        open,
        scroll_y,
        max_scroll,
        wants_more,
    }
}

/// 刷新「分组 + 搜索」的会话 id 缓存。
///
/// ChatStore 版本 / 分组来源 / 搜索词都没变时不重建。
pub fn refresh_filter(
    filters: &mut Vec<ChatListFilterCache>,
    tab: usize,
    query: &str,
    chats: &ChatStore,
    tabs: &[chat_list::FolderTab],
) {
    if filters.len() <= tab {
        filters.resize_with(tab + 1, ChatListFilterCache::default);
    }
    let revision = chats.revision();
    let folder = tabs[tab].source;
    {
        let cache = &filters[tab];
        if cache.valid
            && cache.tab == tab
            && cache.folder == folder
            && cache.revision == revision
            && cache.query == query
        {
            return;
        }
    }
    let matches_query = |item: &ChatItem| {
        query.is_empty()
            || item.title.to_lowercase().contains(query)
            || item.last_message.to_lowercase().contains(query)
    };
    let mut ids = Vec::with_capacity(chats.len());
    match folder {
        // 聊天文件夹：TDLib 每个 chat list 的 order 独立编号，分组必须按该分组
        // 自己的位置排序（置顶也只看分组位置），不能复用主列表顺序。
        FolderSource::Folder(folder_id) => {
            for id in chats.folder_ordered_ids(folder_id) {
                let Some(item) = chats.get(id) else {
                    continue;
                };
                if matches_query(item) {
                    ids.push(id);
                }
            }
        }
        // 主列表 / demo 分类：按主列表 order 索引过滤。
        _ => chats.for_each_ordered(|item| {
            if item.archived || item.order <= 0 || !folder.matches(item) {
                return;
            }
            if matches_query(item) {
                ids.push(item.id);
            }
        }),
    }
    let cache = &mut filters[tab];
    cache.valid = true;
    cache.tab = tab;
    cache.folder = folder;
    cache.revision = revision;
    cache.query.clear();
    cache.query.push_str(query);
    cache.ids = ids;
}

// ── 话题面板（原 App::chat_avatar_rail / chat_topics_transition / chat_topics_panel）

/// 折叠成「只有头像」的会话栏（话题面板打开时用）。
///
/// 论坛话题在对话列表里
/// 展开时，左侧会话列表只收窄到头像列，点别的会话直接切过去（仍是话题群的继续开
/// 话题面板，普通会话则回普通对话页）。
///
/// 行几何与列表行完全一致（行高 68 + 行距 2 + 顶部 4 = 列表的 70 / py-1，头像左缘
/// 同为 10），所以从列表淡入到头像栏时头像原地不动，只有行内容消失。
pub fn avatar_rail(
    ui: &mut Ui,
    chats: &ChatStore,
    settings: &crate::settings::Settings,
    panel_chat: i64,
    ids: &[i64],
    scroll_y: Option<f32>,
) -> Option<i64> {
    // 头像列行高（py-2.5 + 48 头像 = 68）。
    const ROW_H: f32 = 68.0;
    // 行间距（gap-0.5）：68 + 2 = 列表行高 70。
    const ROW_GAP: f32 = 2.0;
    // 列表的 py-1：头像栏顶部同样留 4。
    const TOP_PAD: f32 = 4.0;
    // 选中标记：左侧 2×20 主题色圆条（w-0.5 h-5 bg-blue-500 rounded-full）。
    const MARK_W: f32 = 2.0;
    const MARK_H: f32 = 20.0;

    let mut clicked = None;
    let mut scroll = crate::ui::components::touch_scroll::vertical("chat_collapsed_rail_scroll")
        .auto_shrink([false; 2])
        // 头像列只有 68 宽：系统滚动条会压住头像右下角的未读角标（这里是 hover
        // 才露出的 2px 细条），直接隐藏；滚轮 / 触控板滚动照常。
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    // 过渡期间钉在会话列表的滚动位置上：不钉的话列表滚过之后头像栏仍从第 0 行画，
    // 交叉淡化时同一个位置会出现两个不同会话的头像。
    if let Some(offset) = scroll_y {
        scroll = scroll.vertical_scroll_offset(offset);
    }
    crate::ui::components::touch_scroll::prepare(ui, "chat_collapsed_rail_scroll");
    scroll.show(ui, |ui| {
        // 行距自己补：列表是 68 行 + 2 间距，egui 默认的 6 会把行撑稀。
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(TOP_PAD);
        for id in ids.iter().copied() {
            let Some(item) = chats.get(id) else {
                continue;
            };
            let (rect, response) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), ROW_H),
                egui::Sense::click(),
            );
            let body = rect.shrink2(egui::vec2(2.0, 0.0));
            // 选中底用列表行同款（bg-white/70 rounded-lg）。浅色壁纸上白底
            // 几乎看不出来，所以必须再补一条主题色竖条，才认得出选的是哪个会话。
            if id == panel_chat {
                ui.painter().rect_filled(body, 12.0, theme::list_selected());
                ui.painter().rect_stroke(
                    body,
                    12.0,
                    egui::Stroke::new(1.0, theme::list_selected_border()),
                    egui::StrokeKind::Inside,
                );
                let mark = Rect::from_center_size(
                    egui::pos2(body.left() + MARK_W * 0.5, rect.center().y),
                    egui::vec2(MARK_W, MARK_H),
                );
                ui.painter()
                    .rect_filled(mark, MARK_W * 0.5, theme::accent());
            } else if response.hovered() {
                ui.painter().rect_filled(body, 12.0, theme::list_hover());
            }
            // 头像位置与列表行一致（见 chat_list::row_avatar_rect）。
            let avatar = chat_list::row_avatar_rect(rect);
            chat_list::paint_avatar(
                ui,
                avatar,
                item,
                chat_list::avatar_radius_for(item, settings),
            );
            // 未读角标：在头像右下角（-bottom-0.5 / -right-0.5，外扩 2）。
            chat_list::paint_avatar_unread(
                ui,
                avatar,
                item.unread,
                item.muted,
                settings.unread_99_plus,
                2.0,
            );
            if response.clicked() {
                clicked = Some(id);
            }
            ui.add_space(ROW_GAP);
        }
        ui.add_space(6.0);
        ui.add_space(crate::ui::bottom_scroll_pad(ui));
    });
    clicked
}

/// 会话列表 → 话题面板的过渡。
///
/// 同一帧按进度 `e` 插值（时长 0.25s
/// cubic-bezier(.4,0,.2,1)，透明度 0.5 → 1）：
/// 1. 话题面板从右侧滑入，面板左缘带 1pt 分界线；
/// 2. 左边的会话列表不瞬间消失：行几何完全不动（只改裁剪右缘，行不会重排），
/// 3. 左缘 68pt 收成头像栏并淡入（头像与列表行同位置，见 [`avatar_rail`]）；
/// 4. 顶部铬条（横条 + 搜索行 + 分组栏）整体收起，内容跟着上移：t = 0 时正好是
///    列表原来的位置，收完贴到栏顶。
fn topics_transition(
    ui: &mut Ui,
    data: &mut ChatListHostData<'_>,
    panel_chat: i64,
    t: f32,
    chrome_h: f32,
    story_h: f32,
    actions: &mut Vec<ChatListHostAction>,
) {
    // 头像列宽 68。
    const RAIL_W: f32 = 68.0;
    let e = crate::ui::components::search_bar::ease_standard(t);
    let area = ui.available_rect_before_wrap();
    // 占满整栏宽度：面板宽度由内容撑开时不能因为话题布局变窄而缩水。
    ui.set_min_width(area.width());
    // 内容上沿：铬条收掉多少就上移多少，收完贴到栏顶。
    let content_top = area.top() + (1.0 - e) * chrome_h;
    let content = Rect::from_min_max(egui::pos2(area.left(), content_top), area.max);
    let rail_right = (area.left() + RAIL_W).min(area.right());
    let rail_rect = Rect::from_min_max(content.min, egui::pos2(rail_right, content.bottom()));

    // 退场列表的滚动位置：头像栏要钉在同一个位置（见 avatar_rail），否则打开面板的
    // 瞬间两层的行号对不上，同一处会出现两个不同会话的头像。
    let mut list_scroll: Option<f32> = None;

    // 1) 退场的会话列表：行几何与位置都不动，只把右缘裁到面板左缘（行不会重排，
    //    不会出现「整页横移」），于是面板是「压着列表」滑进来的；同时随进度淡出，
    //    和头像栏形成交叉淡化（两层都满不透明会把头像叠亮一圈）。
    if t < 1.0 && area.width() > RAIL_W + 1.0 && *data.active_tab < data.folder_tabs.len() {
        let panel_left = (rail_right + (1.0 - e) * (area.right() - rail_right)
            - crate::ui::COLUMN_GAP)
            .max(rail_right);
        let mut leaving = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(content)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        leaving.set_clip_rect(
            Rect::from_min_max(
                egui::pos2(content.left(), content_top),
                egui::pos2(panel_left, content.bottom()),
            )
            .intersect(ui.clip_rect()),
        );
        leaving.multiply_opacity(1.0 - e);
        let query = String::new();
        let leaving_out = page(PageArgs {
            ui: &mut leaving,
            tab: *data.active_tab,
            x: content.left(),
            list_rect: content,
            content_clip_top: content_top,
            query: &query,
            show_scrollbar: false,
            ctx: PageCtx {
                chats: data.chats,
                filters: data.filters,
                tabs: data.folder_tabs,
                settings: data.settings,
                selected_chat: data.selected_chat,
                freeze_scroll: false,
                folder_vertical: false,
                route_is_chats: data.route_is_chats,
                route_title: data.route_title,
                archive_count: data.archive_count,
                archive_pull: false,
                archive_reveal_h: 0.0,
                archive_scroll_offset: None,
                archive_preview: "",
                archive_unread: 0,
                loading: data.loading,
            },
            actions,
        });
        list_scroll = Some(leaving_out.scroll_y);
        if let Some(id) = leaving_out.open {
            actions.push(ChatListHostAction::OpenChat(id));
        }
    }

    // 头像栏与退场列表必须是同一批会话（当前分组的过滤结果），否则行号对不上。
    let mut ordered_ids: Vec<i64> = Vec::new();
    let rail_ids: &[i64] = match data.filters.get(*data.active_tab) {
        Some(cache) if cache.valid => cache.ids.as_slice(),
        _ => {
            data.chats
                .for_each_ordered(|item| ordered_ids.push(item.id));
            ordered_ids.as_slice()
        }
    };

    // 2) 头像栏：从透明淡到实心（0.3s ease）。
    //    太透明时既不方便点、也没必要画，点击继续落到还看得见的列表行上。
    if e > 0.15 {
        let mut rail_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rail_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        rail_ui.set_clip_rect(rail_rect.intersect(ui.clip_rect()));
        rail_ui.multiply_opacity(e);
        if let Some(id) = avatar_rail(
            &mut rail_ui,
            data.chats,
            data.settings,
            panel_chat,
            rail_ids,
            list_scroll,
        ) {
            if id != panel_chat {
                actions.push(ChatListHostAction::OpenChat(id));
            }
            return;
        }
    }

    // 3) 话题面板：右滑入 + 透明度 0.5 → 1。
    let panel_slot = Rect::from_min_max(egui::pos2(rail_right, content_top), area.max);
    if panel_slot.width() > 1.0 {
        let offset = (1.0 - e) * panel_slot.width();
        topics_panel_body(
            ui,
            data,
            panel_slot,
            panel_chat,
            offset,
            0.5 + 0.5 * e,
            actions,
        );
        // 面板左缘的分界线：跟着面板走，滑动时就是「压过来」的那条边。
        let edge = panel_slot.left() + offset;
        if edge < panel_slot.right() {
            ui.painter().vline(
                edge,
                content_top..=area.bottom(),
                egui::Stroke::new(1.0, theme::divider()),
            );
        }
    }

    // 4) 顶部铬条收起：底色 + 搜索行整体上移，被这条带子裁掉上半部分。
    if content_top > area.top() + 0.5 {
        let band = Rect::from_min_max(area.min, egui::pos2(area.right(), content_top));
        // 宽屏只圆上沿两角（栏顶是 12 圆角）；窄屏满宽卡片的上沿为直角。
        // 下沿始终是直角，否则收起时圆角缺口会露出底下正在被压住的列表行。
        ui.painter().rect_filled(
            band,
            crate::ui::card_top_corners(ui.ctx()),
            theme::card_bg(),
        );
        let shifted_top = area.top() + story_h - chrome_h * e;
        let mut band_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    egui::pos2(area.left(), shifted_top),
                    egui::pos2(area.right(), shifted_top + chrome_h),
                ))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        band_ui.set_clip_rect(band.intersect(ui.clip_rect()));
        let mut query = String::new();
        crate::ui::pages::chat_list::search_bar(&mut band_ui, &mut query);
    }
}

/// 左栏话题面板（list 布局 / 直通消息群组）。
///
/// 交互只回报动作，真正的 openTopic / 分页由 App 状态机完成。
fn topics_panel_body(
    ui: &mut Ui,
    data: &mut ChatListHostData<'_>,
    slot: Rect,
    chat_id: i64,
    offset_x: f32,
    alpha: f32,
    actions: &mut Vec<ChatListHostAction>,
) {
    // Esc 关闭话题面板，回到对话列表。
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        actions.push(ChatListHostAction::TopicBack);
        return;
    }
    let Some(item) = data.chats.get(chat_id).cloned() else {
        actions.push(ChatListHostAction::TopicBack);
        return;
    };
    let is_dm = data.topics.is_direct_messages;
    // 页头副标题：真实群显示成员数，私聊显示状态，兜底话题数。
    let item_count = data.topics.items.len();
    let subtitle = if let Some(count) = data.topics.member_count.filter(|count| *count > 0) {
        format!("{count} {}", crate::i18n::tr("ChatStatusMembers", "位成员"))
    } else if !item.status_text.is_empty() {
        item.status_text.clone()
    } else if is_dm {
        crate::i18n::tr("ChatMessageSuggestions", "私信")
    } else {
        format!("{} {}", item_count, crate::i18n::tr("Topics", "话题"))
    };
    // 顶部「所有消息」入口：会话语义（最后一条消息 + 时间 + 未读）。
    let all_title = crate::i18n::web("topicTag.allMessages", "所有消息");
    let all_preview = item.last_message.clone();
    let all_time = if item.time_text.is_empty() {
        crate::ui::pages::message::chat_time_text(item.last_message_date)
    } else {
        item.time_text.clone()
    };
    let all_active = data.selected_chat == Some(chat_id) && data.topics.active.is_none();
    let all_messages = topics_panel::AllMessagesData {
        title: &all_title,
        preview: &all_preview,
        time: &all_time,
        unread: item.unread,
        muted: item.muted,
        active: all_active,
    };
    // 从右侧滑入：面板内容整体右移 offset_x，滑动期间裁在原区域内；
    // 同时透明度 0.5 → 1（滑动 + 淡入一起做）。
    let mut shifted =
        ui.new_child(egui::UiBuilder::new().max_rect(slot.translate(egui::vec2(offset_x, 0.0))));
    shifted.set_clip_rect(ui.clip_rect().intersect(slot));
    shifted.multiply_opacity(alpha);
    let ui = &mut shifted;
    let topics = &mut data.topics;
    let mut panel_data = topics_panel::TopicsPanelData {
        title: &item.title,
        subtitle: &subtitle,
        all_messages: Some(all_messages),
        is_direct_messages: is_dm,
        items: topics.items,
        loading: topics.loading,
        loaded: topics.loaded,
        active: topics.active,
        search_open: topics.search_open,
        query: &mut *topics.query,
        search_focus: &mut *topics.search_focus,
    };
    match topics_panel::panel(ui, &mut panel_data) {
        topics_panel::TopicsPanelAction::Back => actions.push(ChatListHostAction::TopicBack),
        // 页头放大镜：展开 / 收起话题搜索框。
        topics_panel::TopicsPanelAction::Search => {
            actions.push(ChatListHostAction::ToggleTopicSearch)
        }
        // 「⋯」菜单里的刷新：丢掉缓存重新拉首屏。
        topics_panel::TopicsPanelAction::Refresh => {
            actions.push(ChatListHostAction::TopicRefresh(chat_id))
        }
        // 回到会话「全部消息」视图；话题面板保持打开。
        topics_panel::TopicsPanelAction::AllMessages => {
            actions.push(ChatListHostAction::TopicAllMessages(chat_id))
        }
        topics_panel::TopicsPanelAction::Select(id) => {
            actions.push(ChatListHostAction::TopicSelect(TopicRef { chat_id, id }))
        }
        // 滚到接近底部：再拉一页。
        topics_panel::TopicsPanelAction::LoadMore => {
            actions.push(ChatListHostAction::TopicLoadMore(chat_id))
        }
        topics_panel::TopicsPanelAction::None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::text::FolderKind;
    use crate::store::models::UserInfo;
    use crate::ui::pages::music_player::{AudioBackend, AudioError, MusicTrack};
    use eframe::egui::Color32;
    use std::collections::HashMap;

    /// 一条最小可用的 TDLib 会话快照（主列表位置 + 未读数 + 类型）。
    fn chat_json(id: i64, order: i64, unread: i32, kind: &str) -> serde_json::Value {
        let chat_type = match kind {
            "channel" => serde_json::json!({
                "@type": "chatTypeSupergroup",
                "supergroup_id": 500,
                "is_channel": true
            }),
            _ => serde_json::json!({ "@type": "chatTypePrivate", "user_id": 42 }),
        };
        serde_json::json!({
            "@type": "chat",
            "id": id,
            "title": format!("Chat {id}"),
            "unread_count": unread,
            "last_read_inbox_message_id": 0,
            "positions": [{
                "list": { "@type": "chatListMain" },
                "order": order,
                "is_pinned": false
            }],
            "type": chat_type,
        })
    }

    fn tabs() -> Vec<chat_list::FolderTab> {
        vec![
            chat_list::FolderTab {
                name: "所有聊天".to_string(),
                icon: crate::data::icons::Icon::Chat,
                source: FolderSource::Main,
            },
            chat_list::FolderTab {
                name: "频道".to_string(),
                icon: crate::data::icons::Icon::Megaphone,
                source: FolderSource::Category(FolderKind::Channel),
            },
        ]
    }

    fn store(rows: &[(i64, i64, i32, &str)]) -> ChatStore {
        let users: HashMap<i64, UserInfo> = HashMap::new();
        let mut chats = ChatStore::new();
        for (id, order, unread, kind) in rows {
            assert!(chats.insert_from_json(&chat_json(*id, *order, *unread, kind), &users));
        }
        chats
    }

    /// 未读汇总按「口径 × 标签」算：会话数口径数「有未读的会话」，消息口径累加条数。
    #[test]
    fn unread_totals_follow_mode_and_tab() {
        let tabs = tabs();
        let chats = store(&[
            (1, 3000, 3, "private"),
            (2, 2000, 5, "channel"),
            (3, 1000, 0, "channel"),
        ]);

        let by_chats = compute_unread_totals(&chats, &tabs, UnreadCountMode::Chats);
        assert_eq!(by_chats, vec![2, 1], "所有聊天 2 条有未读、频道 1 条");

        let by_messages = compute_unread_totals(&chats, &tabs, UnreadCountMode::Messages);
        assert_eq!(by_messages, vec![8, 5]);
    }

    /// 缓存只在数据版本 / 口径 / 分组集合变化时失效（否则每帧白算 O(会话数 × 标签数)）。
    #[test]
    fn unread_cache_invalidates_on_data_mode_and_tabs() {
        let tabs = tabs();
        let mut chats = store(&[(1, 3000, 3, "private")]);
        let mut state = ChatListHostState::default();
        let users: HashMap<i64, UserInfo> = HashMap::new();

        assert_eq!(
            state.unread_totals(&chats, &tabs, UnreadCountMode::Chats),
            &[1, 0]
        );

        // 数据变化（revision 前进）→ 缓存失效
        assert!(chats.insert_from_json(&chat_json(2, 2000, 4, "channel"), &users));
        assert_eq!(
            state.unread_totals(&chats, &tabs, UnreadCountMode::Chats),
            &[2, 1]
        );

        // 口径变化 → 缓存失效
        assert_eq!(
            state.unread_totals(&chats, &tabs, UnreadCountMode::Messages),
            &[7, 4]
        );

        // 分组集合变化（新增一个标签）→ 缓存失效
        let mut more_tabs = tabs.clone();
        more_tabs.push(chat_list::FolderTab {
            name: "私聊".to_string(),
            icon: crate::data::icons::Icon::Contacts,
            source: FolderSource::Category(FolderKind::Private),
        });
        assert_eq!(
            state.unread_totals(&chats, &more_tabs, UnreadCountMode::Messages),
            &[7, 4, 3]
        );
    }

    /// 静音音频后端：只为拿到「有当前曲目」的播放器状态，无头渲染不解码。
    struct NullAudio;

    impl AudioBackend for NullAudio {
        fn load(
            &mut self,
            _path: &std::path::Path,
            _start: Duration,
            _volume: f32,
        ) -> Result<Duration, AudioError> {
            Err(AudioError::new("load", "无头测试不解码"))
        }

        fn resume(&mut self) -> Result<(), AudioError> {
            Ok(())
        }

        fn pause(&mut self) {}

        fn stop(&mut self) {}

        fn seek(&mut self, _position: Duration) -> Result<(), AudioError> {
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

    /// 一帧无头渲染的结果。
    struct HostFrame {
        output: egui::FullOutput,
        panel: Rect,
        /// 卡片占位高度（和绘制时同一套主题口径）。
        card_height: f32,
    }

    /// 玻璃面色（明 / 暗两套）。`cargo test` 默认并行跑，别的用例会临时切全局主题，
    /// 只比对单次读到的那个颜色会偶发匹配不到；按「玻璃面色集合」判定与主题切换解耦。
    fn is_glass_fill(color: Color32) -> bool {
        color == Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0xee)
            || color == Color32::from_rgba_unmultiplied(0x24, 0x28, 0x2e, 0xee)
    }

    /// 摊平一帧的形状，保持绘制顺序，带上各自裁剪矩形。
    fn flat_shapes<'a>(output: &'a egui::FullOutput) -> Vec<(&'a egui::Shape, Rect)> {
        fn push<'a>(shape: &'a egui::Shape, clip: Rect, out: &mut Vec<(&'a egui::Shape, Rect)>) {
            match shape {
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        push(shape, clip, out);
                    }
                }
                _ => out.push((shape, clip)),
            }
        }
        let mut out = Vec::new();
        for clipped in &output.shapes {
            push(&clipped.shape, clipped.clip_rect, &mut out);
        }
        out
    }

    /// 无头渲染一帧对话列表（`music` 为 true 时带顶部音乐卡）。
    fn render_host(music: bool) -> HostFrame {
        render_host_with(music, crate::settings::FolderStyle::Soft, tabs(), None)
    }

    /// 无头测试用的 Android 竖屏下放标题行（状态 / 名称 / 故事 / 下载）。
    fn android_title_bar() -> TitleBarData<'static> {
        TitleBarData {
            height: 32.0,
            native_caption: false,
            window_controls: false,
            avatar_in_titlebar: false,
            profile_name: "测试",
            profile_accent: 0,
            profile_photo: None,
            premium: false,
            emoji_status: None,
            connection: None,
            debug: None,
            downloads_button: true,
            downloads_open: false,
            drag_id: egui::Id::unique("chat-list-test-title-row"),
        }
    }

    /// 按指定分组栏样式 / 标签集合渲染一帧（测试顶部三段的间距）。
    fn render_host_with(
        music: bool,
        folder_style: crate::settings::FolderStyle,
        tabs: Vec<chat_list::FolderTab>,
        chrome: Option<(TitleBarData<'static>, f32)>,
    ) -> HostFrame {
        let ctx = egui::Context::default();
        // 毛玻璃句柄：有它才走 frost_passes 抓帧路径，否则退回 paint_cover 的实色兜底。
        ctx.data_mut(|data| {
            data.insert_temp(frost::handle_id(), frost::Frost::new());
        });
        let mut state = ChatListHostState::default();
        let chats = store(&[
            (1, 3000, 0, "private"),
            (2, 2000, 0, "private"),
            (3, 1000, 0, "private"),
        ]);
        let mut settings = crate::settings::Settings::default();
        settings.folder_style = folder_style;
        let theme = Theme::default();
        let posts = search_panel::PostsUi::default();
        let mut active_tab = 0usize;
        let mut query = String::new();
        let mut search_focus = false;
        let mut search_bar = crate::ui::components::search_bar::Anim::default();
        let mut search_swap = search_panel::Swap::default();
        let mut folder_swipe = chat_list::FolderSwipe::default();
        let mut scroll_switch = chat_list::ScrollFolderSwitch::default();
        let mut filters: Vec<ChatListFilterCache> = Vec::new();
        let mut topics_query = String::new();
        let mut topics_focus = false;
        let (title_bar, top_safe) = match chrome {
            Some((bar, safe)) => (Some(bar), safe),
            None => (None, 0.0),
        };
        let mut player = MusicPlayerState::new(Box::new(NullAudio));
        player.playlist = vec![MusicTrack::new(
            1,
            1,
            "Never ending",
            "HFHW",
            Duration::from_secs(180),
            0,
        )];
        player.index = Some(0);

        let mut panel = Rect::NOTHING;
        let mut card_height = 0.0;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(320.0, 640.0))),
                ..Default::default()
            },
            |ui| {
                // 生产环境 theme::apply 把全局行距设成 6；测试同样铺上，才能守住
                // 「顶部三段必须按显式 4pt 排版，不受 item_spacing 影响」。
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                panel = ui.max_rect();
                card_height = top_card_height();
                let mut data = ChatListHostData {
                    chats: &chats,
                    folder_tabs: &tabs,
                    active_tab: &mut active_tab,
                    settings: &settings,
                    theme: &theme,
                    account_id: "acc",
                    route_is_chats: true,
                    route_title: "",
                    query: &mut query,
                    search_mode: false,
                    search_focus: &mut search_focus,
                    search_bar: &mut search_bar,
                    search_swap: &mut search_swap,
                    search_debouncing: false,
                    search: SearchView {
                        category: 0,
                        highlight: Default::default(),
                        loading: false,
                        loading_more: false,
                        has_more: false,
                        query_empty: true,
                        sections: &[],
                        messages: &[],
                        posts: &posts,
                        posts_limits_ready: false,
                    },
                    clock: 0.0,
                    selected_chat: None,
                    music: if music { Some(&mut player) } else { None },
                    music_shown: music,
                    content_card: panel,
                    pane_left: 0.0,
                    full_width: false,
                    folder_swipe: &mut folder_swipe,
                    folder_swipe_enabled: true,
                    scroll_switch: &mut scroll_switch,
                    filters: &mut filters,
                    archive_count: 0,
                    archive_preview: "",
                    archive_unread: 0,
                    loading: false,
                    topics: TopicsView {
                        panel: None,
                        panel_last: None,
                        items: &[],
                        loading: false,
                        loaded: false,
                        is_direct_messages: false,
                        active: None,
                        search_open: false,
                        query: &mut topics_query,
                        search_focus: &mut topics_focus,
                        member_count: None,
                    },
                    title_bar: title_bar.clone(),
                    top_safe,
                };
                let out = show(ui, &mut state, &mut data);
                assert!(out.actions.is_empty(), "无头渲染不该产生动作");
            },
        );
        // 无头渲染没有 painter 消费贴图上传，不清掉会在 FullOutput 析构时直接 panic。
        output.textures_delta.clear();
        HostFrame {
            output,
            panel,
            card_height,
        }
    }

    /// 抓帧之前最后一条列表行的裁剪矩形（行能画到哪儿）。
    fn last_row_clip(shapes: &[(&egui::Shape, Rect)], before: usize) -> Option<Rect> {
        shapes
            .iter()
            .take(before)
            .filter_map(|(shape, clip)| match shape {
                egui::Shape::Text(text) if text.galley.job.text.trim().starts_with("Chat ") => {
                    Some(*clip)
                }
                _ => None,
            })
            .last()
    }

    /// 顶部三段（搜索栏 / 分组栏 / 音乐卡）的垂直间距必须统一为 4pt 节奏，
    /// 水平也与同一内容列对齐。
    #[test]
    fn top_components_use_uniform_spacing() {
        use crate::settings::FolderStyle;
        for style in [
            FolderStyle::Soft,
            FolderStyle::Pills,
            FolderStyle::Tabs,
            FolderStyle::Text,
        ] {
            let frame = render_host_with(true, style, tabs(), None);
            let shapes = flat_shapes(&frame.output);
            let rects: Vec<(Rect, u8)> = shapes
                .iter()
                .filter_map(|(shape, _)| match shape {
                    egui::Shape::Rect(rect) if is_glass_fill(rect.fill) => {
                        Some((rect.rect, rect.corner_radius.nw))
                    }
                    _ => None,
                })
                .collect();
            let search = rects
                .iter()
                .copied()
                .find(|(r, radius)| {
                    r.width() > 100.0
                        && (r.height() - crate::ui::components::search_bar::BAR_H).abs() < 0.5
                        && *radius == 18
                })
                .map(|(r, _)| r)
                .unwrap_or_else(|| panic!("{style:?}: no search capsule"));
            let folder_h = crate::ui::components::folder_bar::bar_height(style);
            let folder = rects
                .iter()
                .copied()
                .find(|(r, radius)| {
                    r.width() > 100.0
                        && (r.height() - folder_h).abs() < 0.5
                        && *radius == (folder_h * 0.5) as u8
                        // 分组胶囊与搜索胶囊同为 36pt 高 / 18 圆角，按纵向位置区分。
                        && r.top() > search.top() + 1.0
                })
                .map(|(r, _)| r)
                .unwrap_or_else(|| panic!("{style:?}: no folder capsule"));
            let card = rects
                .iter()
                .copied()
                .find(|(r, radius)| {
                    r.width() > 100.0
                        && (r.height() - frame.card_height).abs() < 0.5
                        && *radius == 12
                })
                .map(|(r, _)| r)
                .unwrap_or_else(|| panic!("{style:?}: no music card"));

            let search_to_folder = folder.top() - search.bottom();
            let folder_to_card = card.top() - folder.bottom();
            assert!(
                (search_to_folder - TOP_GAP).abs() < 0.5,
                "{style:?}: 搜索↔分组 {search_to_folder} != {TOP_GAP}"
            );
            assert!(
                (folder_to_card - TOP_GAP).abs() < 0.5,
                "{style:?}: 分组↔音乐 {folder_to_card} != {TOP_GAP}"
            );
            // 横向对齐：三段都必须铺满同一内容列（左右边界一致）。
            for (name, rect) in [("搜索", search), ("分组", folder), ("音乐卡", card)] {
                assert!(
                    (rect.left() - frame.panel.left()).abs() < 0.5
                        && (rect.right() - frame.panel.right()).abs() < 0.5,
                    "{style:?}: {name}横向未对齐内容列 {rect:?} vs {:?}",
                    frame.panel
                );
            }
        }
    }

    /// 页头毛玻璃抓帧必须排在顶部音乐卡之前，页头区域也不能被同色实底整体盖住
    #[test]
    fn music_card_paints_after_header_frost() {
        let frame = render_host(true);
        let shapes = flat_shapes(&frame.output);
        let frost_index = shapes
            .iter()
            .position(|(shape, _)| matches!(shape, egui::Shape::Callback(_)))
            .expect("页头没有提交毛玻璃抓帧回调");
        let (card_index, card) = shapes
            .iter()
            .enumerate()
            .find_map(|(index, (shape, _))| match shape {
                egui::Shape::Rect(rect)
                    if is_glass_fill(rect.fill)
                        && rect.corner_radius.nw == 12
                        && rect.rect.top() > frame.panel.top() + 40.0 =>
                {
                    Some((index, rect.rect))
                }
                _ => None,
            })
            .expect("顶部音乐卡没有画出来");
        assert!(
            card_index > frost_index,
            "音乐卡必须画在页头抓帧之后：卡片 {card_index}，抓帧 {frost_index}"
        );
        // 这里量到的是 Frame 的填充矩形（内容 41 + 描边 1pt×2），mt-1 上外边距在填充外面。
        let painted = frame.card_height;
        assert!(
            (card.height() - painted).abs() <= 0.5,
            "音乐卡绘制高 {} 与占位高度推算的 {} 不一致（列表会顶到卡片上 / 卡片下面漏缝）",
            card.height(),
            painted
        );
        // 页头区域（页头顶边 → 卡片上沿）不能被 alpha 255 的实底矩形整体盖住：
        // paint_cover 的实色兜底只在毛玻璃不可用时才允许出现，出现就是用户看到的「变实底」。
        let header = Rect::from_min_max(
            frame.panel.min,
            egui::pos2(frame.panel.right(), card.top() - 2.0),
        );
        for (shape, clip) in &shapes {
            let egui::Shape::Rect(rect) = shape else {
                continue;
            };
            if rect.fill.a() != 255 {
                continue;
            }
            let covered = rect.rect.intersect(*clip);
            assert!(
                !covered.contains_rect(header),
                "页头被同色实底整体盖住：{:?}",
                rect.rect
            );
        }
        // 抓帧之前最后一条列表行仍可画到页头顶边：页头玻璃背后有真实行内容可糊。
        let row_clip = last_row_clip(&shapes, frost_index).expect("列表行没有画出来");
        assert!(
            row_clip.min.y <= frame.panel.top() + 0.5,
            "列表行被裁到页头下沿之下（裁剪上沿 {}），页头玻璃没有内容可糊",
            row_clip.min.y
        );
    }

    /// 没有音乐卡时口径不变：列表行同样能画到页头顶边，也不会多出卡片。
    #[test]
    fn list_rows_still_reach_header_top_without_music_card() {
        let frame = render_host(false);
        let shapes = flat_shapes(&frame.output);
        let frost_index = shapes
            .iter()
            .position(|(shape, _)| matches!(shape, egui::Shape::Callback(_)))
            .expect("页头没有提交毛玻璃抓帧回调");
        let row_clip = last_row_clip(&shapes, frost_index).expect("列表行没有画出来");
        assert!(
            row_clip.min.y <= frame.panel.top() + 0.5,
            "没有音乐卡时列表行也应画到页头顶边（裁剪上沿 {}）",
            row_clip.min.y
        );
        let has_card = shapes.iter().any(|(shape, _)| {
            matches!(
                shape,
                egui::Shape::Rect(rect)
                    if is_glass_fill(rect.fill)
                        && rect.corner_radius.nw == 12
                        && rect.rect.top() > frame.panel.top() + 40.0
            )
        });
        assert!(!has_card, "没有音乐卡时不该画顶部卡片");
    }

    /// Android 竖屏：状态栏高度留白 + 下放标题行只把页头 / 首屏内容往下推，不能把列表
    /// 裁剪到安全区下沿 —— 滚动中的会话行必须仍能画到 panel 顶边（状态栏后面透出来）。
    #[test]
    fn android_title_row_pads_header_but_rows_still_reach_panel_top() {
        let frame = render_host_with(
            false,
            crate::settings::FolderStyle::Soft,
            tabs(),
            Some((android_title_bar(), 24.0)),
        );
        let shapes = flat_shapes(&frame.output);
        let frost_index = shapes
            .iter()
            .position(|(shape, _)| matches!(shape, egui::Shape::Callback(_)))
            .expect("页头没有提交毛玻璃抓帧回调");
        let row_clip = last_row_clip(&shapes, frost_index).expect("列表行没有画出来");
        assert!(
            row_clip.min.y <= frame.panel.top() + 0.5,
            "Android 竖屏状态栏后面应能透出列表行（裁剪上沿 {}，panel 顶 {})",
            row_clip.min.y,
            frame.panel.top()
        );
    }

    /// 下放标题行的动作映射：菜单「下载」/「夜间模式」/ 账户菜单分别转成宿主动作，
    /// 窗口 / 拖动 / 命中区域等桌面动作在 Android 行里被忽略（不产生假动作）。
    #[test]
    fn title_row_forwards_downloads_theme_and_account_actions_only() {
        use crate::ui::layout::title_bar::TitleBarAction;
        assert_eq!(
            title_row_action(TitleBarAction::ToggleDownloads),
            Some(ChatListHostAction::ToggleDownloads)
        );
        assert_eq!(
            title_row_action(TitleBarAction::ToggleTheme),
            Some(ChatListHostAction::ToggleTheme)
        );
        assert_eq!(
            title_row_action(TitleBarAction::OpenAccountMenu),
            Some(ChatListHostAction::OpenAccountMenu)
        );
        // 「更多」按钮本身只开合 egui 浮层，不需要 App 侧动作。
        assert_eq!(title_row_action(TitleBarAction::ToggleMoreMenu), None);
        for ignored in [
            TitleBarAction::StartDrag,
            TitleBarAction::WindowClose,
            TitleBarAction::WindowMinimize,
            TitleBarAction::WindowMaximize,
            TitleBarAction::SetClickZones(vec![(0.0, 10.0)]),
        ] {
            assert_eq!(title_row_action(ignored), None);
        }
    }

    /// 跨帧无头渲染器：模拟真实触控事件（Touch + winit 同款指针模拟）下的对话列表。
    struct SwipeHarness {
        ctx: egui::Context,
        state: ChatListHostState,
        settings: crate::settings::Settings,
        theme: Theme,
        folder_tabs: Vec<chat_list::FolderTab>,
        chats: ChatStore,
        active_tab: usize,
        query: String,
        search_focus: bool,
        search_bar: crate::ui::components::search_bar::Anim,
        search_swap: search_panel::Swap,
        folder_swipe: chat_list::FolderSwipe,
        scroll_switch: chat_list::ScrollFolderSwitch,
        filters: Vec<ChatListFilterCache>,
        topics_query: String,
        topics_focus: bool,
        posts: search_panel::PostsUi,
    }

    impl SwipeHarness {
        fn new() -> Self {
            let mut rows: Vec<(i64, i64, i32, &str)> = Vec::new();
            for i in 0..40 {
                rows.push((1000 + i, 200_000 - 2 * i, 0, "channel"));
                rows.push((2000 + i, 199_999 - 2 * i, 0, "private"));
            }
            Self {
                ctx: egui::Context::default(),
                state: ChatListHostState::default(),
                settings: crate::settings::Settings::default(),
                theme: Theme::default(),
                folder_tabs: tabs(),
                chats: store(&rows),
                active_tab: 0,
                query: String::new(),
                search_focus: false,
                search_bar: Default::default(),
                search_swap: Default::default(),
                folder_swipe: chat_list::FolderSwipe::default(),
                scroll_switch: chat_list::ScrollFolderSwitch::default(),
                filters: Vec::new(),
                topics_query: String::new(),
                topics_focus: false,
                posts: search_panel::PostsUi::default(),
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>, time: f64) -> (f32, usize) {
            let ctx = self.ctx.clone();
            let mut result = (0.0f32, self.active_tab);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(320.0, 640.0))),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                    let panel = ui.max_rect();
                    let mut data = ChatListHostData {
                        chats: &self.chats,
                        folder_tabs: &self.folder_tabs,
                        active_tab: &mut self.active_tab,
                        settings: &self.settings,
                        theme: &self.theme,
                        account_id: "acc",
                        route_is_chats: true,
                        route_title: "",
                        query: &mut self.query,
                        search_mode: false,
                        search_focus: &mut self.search_focus,
                        search_bar: &mut self.search_bar,
                        search_swap: &mut self.search_swap,
                        search_debouncing: false,
                        search: SearchView {
                            category: 0,
                            highlight: Default::default(),
                            loading: false,
                            loading_more: false,
                            has_more: false,
                            query_empty: true,
                            sections: &[],
                            messages: &[],
                            posts: &self.posts,
                            posts_limits_ready: false,
                        },
                        clock: time,
                        selected_chat: None,
                        music: None,
                        music_shown: false,
                        content_card: panel,
                        pane_left: 0.0,
                        full_width: false,
                        folder_swipe: &mut self.folder_swipe,
                        folder_swipe_enabled: true,
                        scroll_switch: &mut self.scroll_switch,
                        filters: &mut self.filters,
                        archive_count: 0,
                        archive_preview: "",
                        archive_unread: 0,
                        loading: false,
                        topics: TopicsView {
                            panel: None,
                            panel_last: None,
                            items: &[],
                            loading: false,
                            loaded: false,
                            is_direct_messages: false,
                            active: None,
                            search_open: false,
                            query: &mut self.topics_query,
                            search_focus: &mut self.topics_focus,
                            member_count: None,
                        },
                        title_bar: None,
                        top_safe: 0.0,
                    };
                    let out = show(ui, &mut self.state, &mut data);
                    result = (out.scroll_y, self.active_tab);
                },
            );
            output.textures_delta.clear();
            result
        }
    }

    fn touch_event(phase: egui::TouchPhase, pos: Pos2) -> egui::Event {
        egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(0),
            phase,
            pos,
            force: None,
        }
    }

    fn touch_press_events(pos: Pos2) -> Vec<egui::Event> {
        vec![
            touch_event(egui::TouchPhase::Start, pos),
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    fn touch_move_events(pos: Pos2) -> Vec<egui::Event> {
        vec![
            touch_event(egui::TouchPhase::Move, pos),
            egui::Event::PointerMoved(pos),
        ]
    }

    fn touch_end_events(pos: Pos2) -> Vec<egui::Event> {
        vec![
            touch_event(egui::TouchPhase::End, pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerGone,
        ]
    }

    fn step_harness(h: &mut SwipeHarness, now: &mut f64, events: Vec<egui::Event>) -> (f32, usize) {
        let out = h.frame(events, *now);
        *now += 0.016;
        out
    }

    /// 真实触屏的横向翻分组不能顺带滚动列表，更不能把偏移留在原分组上
    /// （下一次滑回来看到「滚动残留」）。
    #[test]
    fn horizontal_folder_swipe_never_scrolls_the_list() {
        let mut h = SwipeHarness::new();
        let mut now = 0.0_f64;
        for _ in 0..5 {
            step_harness(&mut h, &mut now, Vec::new());
        }

        // 先向下滚一段，让列表离开顶部、有可滚空间。
        let start = Pos2::new(160.0, 450.0);
        step_harness(&mut h, &mut now, touch_press_events(start));
        for i in 1..=6 {
            step_harness(
                &mut h,
                &mut now,
                touch_move_events(Pos2::new(160.0, 450.0 - 24.0 * i as f32)),
            );
        }
        step_harness(&mut h, &mut now, touch_end_events(Pos2::new(160.0, 306.0)));
        for _ in 0..80 {
            step_harness(&mut h, &mut now, Vec::new());
        }
        let before = step_harness(&mut h, &mut now, Vec::new()).0;
        assert!(before > 40.0, "纵向滚动没有生效，offset={before}");

        // 慢速左滑切到下一组，横向移动时带一点纵向漂移（真实手指常见）。
        let start = Pos2::new(260.0, 420.0);
        step_harness(&mut h, &mut now, touch_press_events(start));
        let mut drift = 0.0_f32;
        for i in 1..=15 {
            let pos = Pos2::new(260.0 - 9.0 * i as f32, 420.0 - 2.0 * i as f32);
            let (scroll_y, tab) = step_harness(&mut h, &mut now, touch_move_events(pos));
            if tab == 0 {
                drift = drift.max((scroll_y - before).abs());
            }
        }
        let (_, _) = step_harness(&mut h, &mut now, touch_end_events(Pos2::new(127.0, 390.0)));
        for _ in 0..60 {
            step_harness(&mut h, &mut now, Vec::new());
        }
        assert_eq!(h.active_tab, 1, "左滑应切到频道分组");
        assert!(
            drift < 0.01,
            "横向滑动期间列表被滚动了 {drift}pt（原偏移 {before}）"
        );

        // 左滑回原分组：原分组的滚动位置必须还是 before，不能留下刚才的滚动。
        let start = Pos2::new(80.0, 420.0);
        step_harness(&mut h, &mut now, touch_press_events(start));
        for i in 1..=20 {
            step_harness(
                &mut h,
                &mut now,
                touch_move_events(Pos2::new(80.0 + 9.0 * i as f32, 420.0)),
            );
        }
        step_harness(&mut h, &mut now, touch_end_events(Pos2::new(260.0, 420.0)));
        for _ in 0..60 {
            step_harness(&mut h, &mut now, Vec::new());
        }
        assert_eq!(h.active_tab, 0, "右滑应切回原分组");
        let after = step_harness(&mut h, &mut now, Vec::new()).0;
        assert!(
            (after - before).abs() < 0.01,
            "切回原分组后出现滚动残留：{before} -> {after}"
        );
    }

    /// 横向手势中途明显改走纵向（分组手柄交还滚动）后，列表必须能接着滚，
    /// 不能因为方向已经锁过横向就再也滚不动。
    #[test]
    fn horizontal_swipe_then_vertical_handback_keeps_scrolling() {
        let mut h = SwipeHarness::new();
        let mut now = 0.0_f64;
        for _ in 0..5 {
            step_harness(&mut h, &mut now, Vec::new());
        }
        // 先向下滚一段。
        let start = Pos2::new(160.0, 450.0);
        step_harness(&mut h, &mut now, touch_press_events(start));
        for i in 1..=6 {
            step_harness(
                &mut h,
                &mut now,
                touch_move_events(Pos2::new(160.0, 450.0 - 24.0 * i as f32)),
            );
        }
        step_harness(&mut h, &mut now, touch_end_events(Pos2::new(160.0, 306.0)));
        for _ in 0..30 {
            step_harness(&mut h, &mut now, Vec::new());
        }
        let before = step_harness(&mut h, &mut now, Vec::new()).0;
        assert!(before > 40.0, "纵向滚动没有生效，offset={before}");

        // 起手先横滑 30pt：判成横向、页面跟手。
        let start = Pos2::new(250.0, 450.0);
        step_harness(&mut h, &mut now, touch_press_events(start));
        step_harness(&mut h, &mut now, touch_move_events(Pos2::new(220.0, 450.0)));
        assert!(h.folder_swipe.is_dragging(), "起手横向应锁成跟手翻页");
        // 再明显向上走（70pt 纵向，远大于横向）：交还列表纵向滚动。
        let (first, tab) =
            step_harness(&mut h, &mut now, touch_move_events(Pos2::new(220.0, 380.0)));
        assert_eq!(tab, 0, "交还纵向滚动后不应切换分组");
        assert!(
            !h.folder_swipe.is_dragging(),
            "纵向位移压过横向后应解除跟手翻页"
        );
        assert!(
            first > before + 20.0,
            "交还纵向滚动后列表应跟手滚动：{before} -> {first}"
        );
        let (second, _) =
            step_harness(&mut h, &mut now, touch_move_events(Pos2::new(220.0, 340.0)));
        assert!(second > first, "继续向上拖应继续滚动：{first} -> {second}");
        step_harness(&mut h, &mut now, touch_end_events(Pos2::new(220.0, 340.0)));
        for _ in 0..30 {
            step_harness(&mut h, &mut now, Vec::new());
        }
        assert_eq!(h.active_tab, 0);
    }

    fn wheel_over_list(delta_y: f32) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(Pos2::new(160.0, 400.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: Vec2::new(0.0, delta_y),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    /// 点击分组触发的切换动画里，滚轮输入不能滚动列表；动画落定后滚轮平滑的
    /// 余量也不能继续推它，新的滚轮事件则要立刻恢复滚动。
    #[test]
    fn folder_switch_animation_freezes_wheel_scrolling() {
        let mut h = SwipeHarness::new();
        let mut now = 0.0_f64;
        for _ in 0..5 {
            step_harness(&mut h, &mut now, Vec::new());
        }
        // 模拟真实时序：点击发生在刚渲染完的那一帧，下一帧开始推进动画。
        h.folder_swipe.animate_to(0, 1, now - 0.016);
        h.active_tab = 1;
        for _ in 0..10 {
            let (y, tab) = step_harness(&mut h, &mut now, wheel_over_list(-40.0));
            assert_eq!(tab, 1);
            assert!(y < 0.01, "切换动画中列表被滚轮滚动了: {y}");
        }
        for _ in 0..60 {
            let (y, tab) = step_harness(&mut h, &mut now, Vec::new());
            assert_eq!(tab, 1);
            assert!(y < 0.01, "切换结束后滚轮余量把列表滚动了: {y}");
        }
        // 动画结束后新的滚轮事件应立即恢复滚动。
        let mut scrolled = 0.0_f32;
        for _ in 0..4 {
            let (y, _) = step_harness(&mut h, &mut now, wheel_over_list(-40.0));
            scrolled = scrolled.max(y);
        }
        assert!(scrolled > 0.0, "动画结束后新的滚轮事件应恢复列表滚动");
    }
}
