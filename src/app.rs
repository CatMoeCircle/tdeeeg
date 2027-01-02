//! 应用状态与业务逻辑：TDLib、授权、设置、会话、消息与资料。
//! egui 绘制层位于 `app/egui_ui`，本模块不依赖具体 UI 框架。

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use serde_json::{json, Value};

use crate::accounts::{AccountEntry, AccountRegistry};
use crate::auth::{AuthAction, AuthPending, AuthSession, AuthState, AuthView};
use crate::data::chat_list;
use crate::data::language::LanguageAction;
use crate::data::login::LoginSettings;
use crate::data::settings_page::SettingsPage;
use crate::settings::{persist, AccountMode, LangPackInfo, Settings, ThemeMode};
use crate::store::chats::ChatStore;
#[cfg(feature = "demo")]
use crate::store::mock;
use crate::store::models::{
    message_from_json_with_chat_title, AvatarPhoto, ChatItem, ChatKind, ContactItem, MessageView,
    TdFolder, UserInfo,
};
use crate::store::profile::{
    self as profile_store, FileRow, GiftKind, GiftParty, GiftPeer, LinkRow,
    MediaKind as ProfileMediaKind, MediaTile, MusicRow, ProfileData, ProfileKind, ProfileTabKey,
    VoiceRow,
};
use crate::tdlib;
use crate::tdlib::queue::Priority;
#[cfg(not(feature = "dual-process"))]
use crate::tdlib::TdLib;
use crate::theme::{self, Theme};
use crate::ui;
use crate::ui::layout::frost;
use crate::ui::pages::chat_list as egui_chat_list;
use eframe::egui;

pub(crate) mod account_suggestions;
mod accounts;
mod ai_composer;
// 截图调试钩子只属于开发者选项（H8）：release 构建不编译这个模块。
#[cfg(debug_assertions)]
mod ai_debug;
mod ai_runtime;
mod ai_takeover;
mod ai_translate_chat;
mod app_update;
mod auth;
mod avatar_history;
mod avatars;
mod bot_add;
mod bot_callback;
mod chat_actions;
mod chat_actions_ext;
mod chat_attachments;
mod chat_list_actions;
mod chat_senders;
mod chats;
mod community;
mod custom_emoji;
mod debug_json;
mod draft_sync;
mod egui_ui;
mod emoji;
mod emoji_media;
#[cfg(target_os = "android")]
mod file_picks;
mod file_save;
mod group_edit;
mod helpers;
mod init;
mod language;
mod links;
mod media;
mod member_tags;
mod membership;
mod message_detail;
mod message_summary;
mod miniapp_app;
mod music_play;
pub(crate) mod narrow;
mod navigation;
mod perf;
mod perf_probe;
mod profile;
mod reading_position;
mod report;
mod runtime;
mod search;
mod security_gate;
mod settings;
mod settings_tdlib;
mod speech;
mod sticker_set;
mod stories;
mod system_integration;
mod thread;
mod topics;
mod ui_bridge;
mod ui_chat_list;
mod ui_messages;
mod ui_mobile;
mod ui_settings;
mod ui_shell;
mod ui_splash_login;
mod ui_state;
mod updates;
mod wallpaper;

/// 账户 TDLib 句柄的类型。
///
/// 默认构建 = `tdlib::TdLib`（进程内 tdjson），行为与今天完全一致；开启 `dual-process`
/// 后统一换成 `ipc::TdClient`——它内部再分 Local（`--in-process` 或 core 起不来时回退）
/// 与 Remote（core 进程），对外方法形状（start / send / id / trace_snapshot）与 TdLib
/// 一致，所以 app 里的调用点不需要分叉。
#[cfg(not(feature = "dual-process"))]
pub(crate) type Client = TdLib;
#[cfg(feature = "dual-process")]
pub(crate) type Client = crate::ipc::TdClient;

/// 双进程：后台启动客户端的任务种类（首账户启动 / core 恢复共用同一个待收槽）。
#[cfg(feature = "dual-process")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClientStartKind {
    /// App 启动时的首个活动账户。
    Boot,
    /// core 进程死亡后的自动恢复。
    Recover,
}

/// 一次后台客户端启动的在飞任务：结果只接收一次，接收端 drop 后线程自行结束。
#[cfg(feature = "dual-process")]
pub(crate) struct PendingClientStart {
    /// 归属账户：结果回来时与当前活动账户不一致就丢弃（避免旧账户覆盖新账户）。
    pub(crate) account: String,
    pub(crate) kind: ClientStartKind,
    pub(crate) receiver: Receiver<Result<(Client, Receiver<Value>), String>>,
}

/// core 恢复状态机（04 §5：退避 + 5 分钟滑动窗口 + degraded）。
#[cfg(feature = "dual-process")]
pub(crate) struct CoreRecoveryState {
    /// 窗口内的恢复尝试时刻；成功恢复也不立刻清零，按时间滑出（防止重启风暴）。
    pub(crate) attempts: Vec<std::time::Instant>,
    /// 退避后的下一次允许发起时刻；None = 没有排队的重试。
    pub(crate) next_retry_at: Option<std::time::Instant>,
    /// 连续失败次数（决定退避档位；成功恢复后清零）。
    pub(crate) fails: usize,
    /// 已进入 degraded：不再自动恢复（只提示一次）。
    pub(crate) degraded: bool,
    /// 本轮恢复的发起时刻（结果回来时算耗时，日志用）。
    pub(crate) started: Option<std::time::Instant>,
}

#[cfg(feature = "dual-process")]
impl CoreRecoveryState {
    pub(crate) fn new() -> Self {
        Self {
            attempts: Vec::new(),
            next_retry_at: None,
            fails: 0,
            degraded: false,
            started: None,
        }
    }
}

pub(crate) use helpers::{note_avatar_file, unix_now};

pub(crate) use profile::{initial_profile, media_tiles_from_messages};

pub(crate) use ui_state::{apply_debug_env, fade_override, reveal_ms};

/// 内容区圆角卡片右侧/底部留白（4pt）。
/// 右栏内容（含滚动条）一律不能画到这条缝里，缝外就是无边框窗口的边缘。
pub(crate) const CONTENT_GAP: f32 = 4.0;

/// 调试：TD_GROUP_EDIT 里待打开的群/频道编辑页参数（启动早期会话列表还是空的，
/// 先记下来，等首屏数据到了再解析 chat id；与 TD_PROFILE 的处理方式一致）。
static DEBUG_GROUP_EDIT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub(crate) fn set_debug_group_edit(value: String) {
    if let Ok(mut slot) = DEBUG_GROUP_EDIT.lock() {
        *slot = Some(value);
    }
}

pub(crate) fn take_debug_group_edit() -> Option<String> {
    DEBUG_GROUP_EDIT
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
}

/// 示例数据构建（`--features demo`）故意停留开屏的时长：先播几秒开屏再进主界面，
/// 方便直观看到开屏动画；默认 TDLib 模式由授权态决定，不受此值影响。
const DEMO_SPLASH: Duration = Duration::from_millis(2800);
/// 会话列表「连续多少页没有进展」就暂时停止补页（防止 TDLib 一直返回 ok 时无限翻页）。
///
/// 不置「到底」
/// 有新会话（updateNewChat）进来时计数归零，补页自动恢复。
pub(crate) const CHAT_PAGES_WITHOUT_PROGRESS: u32 = 8;

/// 消息历史每页条数：一屏多一点的量。TDLib 的 `getChatHistory` 先只回本地缓存里的
/// 消息（常常只有 1 条），其余要等它后台从服务器补齐，所以首屏要按退避重试。
const HISTORY_PAGE_LIMIT: i32 = 40;
/// 同一页最多自动补发几次（每次间隔 [`HISTORY_RETRY_GAP`]）。实际 1 → 40 条通常 2~3 次；
/// 留到 6 次覆盖大文件/慢网，避免本地缓存一直不增长时无限空转。
const HISTORY_RETRY_ROUNDS: u32 = 6;
/// 首屏返回短页时自动向旧消息继续补页的次数（不是无限翻，够把一屏填满即可）。
const HISTORY_AUTO_FILL_PAGES: u32 = 6;
/// 向新方向补页的重试间隔（秒）。
const HISTORY_RETRY_GAP: f64 = 0.3;
/// 首屏（anchor == 0）**空回包**自动补发的退避间隔（秒）：300 / 600，最多补发 2 次。
///
/// 首屏真实数据只发一次 `getChatHistory`，短页立即合并显示并由 auto-fill 在后台
/// 补旧消息；这里只给「空回包」保留有界重试窗口。
/// 只对首屏生效：用户上翻的页由用户再滚一次触发（见 `App::request_older_messages`），
/// 弱网下才不会变成「每 300ms 重发同一次请求」的请求风暴。
const HISTORY_FIRST_RETRY_BACKOFF: [f64; 2] = [0.3, 0.6];
/// 首屏最后一次补发之后等多久还没回包就落定（秒）：再等也等不出新消息了。
///
/// 与上面的退避合计 ≈ 1 秒；超过就显示空态 / 已到的消息，不再把界面挂在骨架屏。
const HISTORY_FIRST_SETTLE_SECS: f64 = 0.1;
/// 首屏定位目标画出后，再等几帧让 `scroll_to_rect` 生效就揭示消息流。
///
/// 3 = 目标行画出、偏移生效、再留一帧给锚点采样；总耗时约 50ms。
/// 不再等待内容高度稳定，也不等待后台 auto-fill 结束。
const INITIAL_REVEAL_FRAMES: u8 = 3;
/// 首屏骨架延迟显示：TDLib 本地缓存常在一两帧内就回包，立刻画骨架会闪一下。
/// 超过这个时间仍没有任何消息才显示骨架。
const INITIAL_SKELETON_DELAY_SECS: f64 = 0.18;
/// 连续多少页「只回了锚点、没有带回任何旧消息」才认定翻到会话开头。
///
/// 单页只回锚点是正常现象（TDLib 可能只从本地缓存切片），不能据此直接判定到底；
/// 但没有上限就会一直重发同一页，所以给一个很小的上限。
const HISTORY_STALL_ROUNDS: u32 = 3;
/// 用户触发的上翻最短间隔（秒）：滚动事件每帧都会问一次，用冷却压成一次请求。
///
/// 0.5s 让「只回锚点」的页面保留约 1.5s 的自动重试窗口。
const HISTORY_OLDER_COOLDOWN: f64 = 0.5;
/// 列表顺序校准的重试间隔：TDLib 分批推进会话来，隔一会儿再要一次有序 id。
const CHAT_ORDER_INTERVAL: std::time::Duration = std::time::Duration::from_millis(800);
/// 列表顺序校准最多请求几次（够覆盖冷启动的分批推进）。
const CHAT_ORDER_RETRY: u32 = 6;
/// 一页请求多久没回就算丢了（秒）：TDLib 偶尔会合并/丢掉重复请求，
/// 不解除防重入的话用户就再也翻不动历史。
const HISTORY_STALL_SECS: f64 = 5.0;
/// 整窗切片跳转（置底 / 未读边界）多久没回就放弃等待（秒）。
const HISTORY_JUMP_TIMEOUT_SECS: f64 = 5.0;

/// 当前会话的历史分页状态（打开会话时整体重置）。
///
/// 只服务一个会话：`open_chat` 重置，迟到的旧会话响应按 chat id 丢弃，
/// 所以翻页游标不需要按会话分开存。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum HistoryDirection {
    /// 向更早的消息翻。
    #[default]
    Older,
    /// 向更新的消息翻。
    Newer,
}

/// 「整窗替换」历史跳转的种类。
///
/// 置底 / 未读边界跳转只发一条 `getChatHistory` 取目标附近的一页，回包整段
/// 替换当前消息窗口；路径中间没加载的消息留到用户真正滚过去时再按页补。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum SliceJumpKind {
    /// 最新一页（置底按钮 / 空回退）。
    #[default]
    Latest,
    /// 未读边界（最后已读消息）附近的一页，回包后定位到第一条未读。
    Unread,
}

/// 一次在飞的「整窗替换」切片跳转（置底 / 未读边界）。
#[derive(Debug, Clone, Copy)]
struct SliceJump {
    kind: SliceJumpKind,
    /// 写进请求 key 的 attempt：只接受与当前待跳转一致的回包。
    attempt_id: u64,
    /// 未读跳转的锚点（`LastReadInboxMessageId`）；最新一页恒为 0。
    anchor_id: i64,
    /// 请求发出时刻，用于超时兜底。
    sent_at: std::time::Instant,
}

#[derive(Debug, Clone, Copy, Default)]
struct HistoryPaging {
    /// 向更早翻页的 `from_message_id` 锚点：0 = 最新一页，否则从这条消息开始向前取。
    /// 重试时锚点不变（要的是「同一条请求再问一次」），拿到满页后才往前推进。
    anchor: i64,
    /// 是否还有更早的消息可翻（false = 已经到会话开头）。
    has_more: bool,
    /// 向更新翻页的锚点（当前窗口最新一条）。窗口被引用跳转替换后，滚到底部
    /// 需要按它继续向最新消息补页。
    newest: i64,
    /// 是否还有更新的消息可翻（false = 当前窗口已经到会话末尾）。
    has_more_newer: bool,
    /// 当前这页是向哪个方向翻。
    direction: HistoryDirection,
    /// 这一页还在路上：期间显示顶部加载行；首屏退避与 newer 补页允许有界重发。
    pending: bool,
    /// 本页已经发了几次（含第一次）；首屏按它的下标取退避间隔
    /// （见 `HISTORY_FIRST_RETRY_BACKOFF`）。
    attempts: u32,
    /// 连续「只回锚点、没有带回旧消息」的页数：连续 [`HISTORY_STALL_ROUNDS`] 页才认定到顶。
    stalls: u32,
    /// 最近一次用户触发的上翻请求时刻：滚动事件每帧都会问一次，靠它做冷却，避免请求风暴。
    user_request_at: Option<std::time::Instant>,
    /// 本页最近一次请求发出的单调时刻。
    ///
    /// 不用界面帧时钟：帧时钟来自窗口 epoch，重绘间隔不稳定（甚至可能长时间不刷新），
    /// 用它算补页间隔会让「退避重发」永远不成立、界面卡在「加载中」。
    sent_at: Option<std::time::Instant>,
    /// 本页请求的序号（写进 @extra）：比它旧的响应只合并不推进分页，避免乱序响应互相打架。
    attempt_id: u64,
    /// 一次打开会话的代号（写进 @extra）：重新进入同一会话后，上一轮的历史 / 引用
    /// 补页响应必须丢弃，不能把两个不相邻的窗口拼成一个中间缺消息的列表。
    generation: u64,
    /// 首屏短页自动向旧消息补页的次数（
    /// 时立即 `LoadNextSliceAsync(Backward)`）。
    fill_pages: u32,
    /// 在飞的整窗替换跳转（置底 / 未读边界）。None = 没有。
    slice_jump: Option<SliceJump>,
}

/// 解析 `chat_history:{chat_id}:{generation}:{o|n}:{attempt}`。
fn parse_history_extra(extra: &str) -> Option<(i64, u64, HistoryDirection, u64)> {
    let rest = extra.strip_prefix("chat_history:")?;
    let mut parts = rest.split(':');
    let chat_id = parts.next()?.parse::<i64>().ok()?;
    let generation = parts.next()?.parse::<u64>().ok()?;
    let direction = match parts.next()? {
        "o" => HistoryDirection::Older,
        "n" => HistoryDirection::Newer,
        _ => return None,
    };
    let attempt = parts.next()?.parse::<u64>().ok()?;
    Some((chat_id, generation, direction, attempt))
}

/// 解析 `reply_slice:{chat_id}:{generation}:{message_id}`（引用跳转补页）。
fn parse_reply_slice_extra(extra: &str) -> Option<(i64, u64, i64)> {
    let rest = extra.strip_prefix("reply_slice:")?;
    let mut parts = rest.split(':');
    let chat_id = parts.next()?.parse::<i64>().ok()?;
    let generation = parts.next()?.parse::<u64>().ok()?;
    let message_id = parts.next()?.parse::<i64>().ok()?;
    Some((chat_id, generation, message_id))
}

/// 解析 `slice_jump:{chat_id}:{generation}:{l|u}:{attempt}`（置底 / 未读边界整窗跳转）。
fn parse_slice_jump_extra(extra: &str) -> Option<(i64, u64, SliceJumpKind, u64)> {
    let rest = extra.strip_prefix("slice_jump:")?;
    let mut parts = rest.split(':');
    let chat_id = parts.next()?.parse::<i64>().ok()?;
    let generation = parts.next()?.parse::<u64>().ok()?;
    let kind = match parts.next()? {
        "l" => SliceJumpKind::Latest,
        "u" => SliceJumpKind::Unread,
        _ => return None,
    };
    let attempt = parts.next()?.parse::<u64>().ok()?;
    Some((chat_id, generation, kind, attempt))
}

/// 当前导航页（对应vue-router 的 route.name）。
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Route {
    #[default]
    Chats,
    Contacts,
    Archived,
    Settings,
    /// 底部导航的「个人资料」一级页：自己的资料页作为根页面，而不是详情覆盖层。
    Profile,
}

/// TDLib 连接态（展示态）。
///
/// 开屏副标题、断网 / 恢复 toast、标题栏与会话页头的状态文案都用它
/// （分支）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ConnectionState {
    /// `connectionStateWaitingForNetwork`
    WaitingForNetwork,
    /// `connectionStateConnecting`
    Connecting,
    /// `connectionStateConnectingToProxy`
    ConnectingToProxy,
    /// `connectionStateUpdating`
    Updating,
    /// `connectionStateReady`
    Ready,
}

impl ConnectionState {
    /// 语言包 key：/ `Connecting` / `ConnectingToProxy` /
    /// `Updating` / `Connected`。
    fn label(self) -> String {
        match self {
            ConnectionState::WaitingForNetwork => {
                crate::i18n::tr("WaitingForNetwork", "WaitingForNetwork")
            }
            ConnectionState::Connecting => crate::i18n::tr("Connecting", "Connecting"),
            ConnectionState::ConnectingToProxy => {
                crate::i18n::tr("ConnectingToProxy", "正在连接代理…")
            }
            ConnectionState::Updating => crate::i18n::tr("Updating", "Updating"),
            ConnectionState::Ready => crate::i18n::tr("Connected", "Connected"),
        }
    }

    /// 标题栏 / 会话页头用的状态文案：`None` = 已连接（显示原名 / 原副标题）。
    ///
    /// 末尾省略号在这里去掉：三点动画由 `ui::components::connection_status` 追加，
    /// 否则文案自带的「…」会和动画点号叠成两组。
    fn status_text(self) -> Option<String> {
        (self != ConnectionState::Ready).then(|| {
            let label = self.label();
            label
                .trim_end_matches(|c: char| c == '.' || c == '…' || c == ' ')
                .to_owned()
        })
    }
}

/// 非活动账户常驻的 TDLib runtime。切换账户时只与活动字段交换，不销毁 client。
struct InactiveTdlibRuntime {
    client: Client,
    updates: Receiver<Value>,
    queue: crate::tdlib::queue::RequestQueue,
    auth: AuthSession,
    config: tdlib::TdlibConfig,
    params_sent: bool,
    metadata_requested: bool,
    notification_seen: bool,
}

/// 对话页置顶栏 / 置顶消息页状态。
///
/// 随账户投影一起保存/恢复；切会话后旧会话的响应按 `chat` 丢弃。
/// 只放数据，交互动作在 `App::pinned_*`（app/chats.rs）里实现。
#[derive(Default)]
struct PinnedState {
    /// 当前置顶数据对应的会话 id（`None` = 没有打开的会话）。
    chat: Option<i64>,
    /// 全部置顶消息，按消息 id 正序。
    messages: Vec<MessageView>,
    /// `getChatPinnedMessage` 返回的最新一条；折叠预览与列表补齐都用它。
    latest: Option<MessageView>,
    /// 折叠态预览的消息 id。
    current: Option<i64>,
    /// 上一次跳转的置顶消息 id（= 本次会话还没点过）。
    last_jumped: Option<i64>,
    /// 置顶消息页是否打开（右侧列表按钮打开，返回 / Esc / 点选后关闭）。
    page_open: bool,
    /// 置顶消息页本次打开的代号：页面滚动位置按它分桶，每次打开都重置。
    page_generation: u64,
    /// 本次打开会话的请求代号；切会话或关闭置顶栏后让旧响应失效。
    generation: u64,
    /// count > 0 但内容尚未回来时显示 Pinned message / Loading。
    loading: bool,
    /// count-first 门控的置顶总数；搜索列表返回后至少保留这个量级。
    total_count: usize,
}

/// 对话详情页的导航 / 搜索 / 滚动状态。消息部件只发事件，这里集中处理。
#[derive(Default)]
struct MessageDetailState {
    search: crate::ui::pages::message::search::SearchUiState,
    jump_state: crate::ui::pages::message::jump::JumpState,
    search_due_at: Option<f64>,
    at_bottom: bool,
    force_bottom: bool,
    /// 上一帧内容总高：判断「一键到底」是否已经稳定（虚拟化行高量完后内容还会长高）。
    bottom_content_height: f32,
    /// 「一键到底」请求开始的时间（`clock` 秒）；卡住不收敛时兜底放弃。
    force_bottom_at: Option<f64>,
    /// 「一键到底」连续命中末尾且内容高度稳定的帧数（确认行高已量完再放手）。
    force_bottom_settle: u8,
    scroll_offset: f32,
    max_scroll: f32,
    viewport_height: f32,
    /// 顶部浮层（页头 + 顶部话题栏 + 置顶卡）的总高：消息内容的顶部留白，
    /// 每帧画完顶部栈后更新，下一帧滚动内容按它留白。
    top_inset: f32,
    /// 上一帧置顶卡整块的矩形：挡住卡片下面消息的点击（卡片半透明，能看到但不该点中）。
    top_card_rect: Option<egui::Rect>,
    /// 消息列表虚拟化的行高缓存（按会话分桶，切会话自动作废）。
    rows: crate::ui::pages::message::RowWindow,
    /// 打开会话后是否还要定位到第一条未读。
    pending_unread: bool,
    /// Initial navigation is laid out invisibly, with animation disabled.
    initial_pending: bool,
    initial_position: Option<reading_position::SavedReadingPosition>,
    /// 首屏揭示条件（目标已画出 / 本来就跟底 / 空会话）连续命中的帧数。
    ///
    /// 达到 `INITIAL_REVEAL_FRAMES` 就清 `initial_pending`；后台 auto-fill 继续补页，
    /// 不再等整条补页链结束或内容高度稳定。
    initial_layouts: u8,
    /// 打开会话的单调时钟秒数：定位目标迟迟画不出来时兜底揭示，避免骨架屏常驻。
    initial_started: f64,
    reading_position: Option<reading_position::SavedReadingPosition>,
    /// 本帧前刚合并过一页历史（含旧页 auto-fill / 新页补页）。
    /// 这一帧关闭消息入场 / 删除动效，页面补页不能当实时新消息播动画。
    history_page_merged: bool,
    /// 跳转目标开始等待的单调时钟秒数：超时还没定位到就放弃，避免一直全量绘制。
    jump_target_since: Option<f64>,
    /// 本轮防抖周期内收集到的「待上报已读」消息 id（视口可见消息）。
    view_pending: Vec<i64>,
    /// 最近一次更新 view_pending 的时间（单调时钟秒数）；200 ms 无变化后发送。
    view_pending_at: Option<f64>,
    /// 摘要展开 / 收起后要「钉住屏幕位置」的行：(消息 id, 期望的视口内 top)。
    ///
    /// 摘要切换会改这一行的高度；贴底模式会把整段内容往上拽，看起来消息在跳。
    /// 点摘要时记下当前行位置，接下来几帧暂停贴底并按差值补偿滚动，行就留在原地。
    summary_anchor: Option<(i64, f32)>,
    /// 锚点还剩几帧生效（补偿一次后自动失效）。
    summary_anchor_frames: u8,
}

/// 会话列表「分组过滤 + 搜索」结果的缓存。
///
/// `ChatStore::revision()` 没变、分组标签和搜索词没变时，列表一帧只读这份有序 id：
/// 不再每帧 `sorted()` + 过滤 + 克隆整表 `ChatItem`；切分组 / 改搜索 / 数据更新才重建一次。
/// 左右滑动切分组时同一帧会渲染两页，所以每个标签各留一份。
#[derive(Debug)]
struct ChatListFilterCache {
    /// 是否已经建过（空列表也算建过，用 `valid` 区分「没建」）。
    valid: bool,
    tab: usize,
    revision: u64,
    /// 小写搜索词（空串 = 不搜索）。
    query: String,
    /// 分组来源：TDLib 文件夹列表可能在运行中重建，标签下标不变但来源会变。
    folder: crate::data::text::FolderSource,
    ids: Vec<i64>,
}

impl Default for ChatListFilterCache {
    fn default() -> Self {
        Self {
            valid: false,
            tab: 0,
            revision: 0,
            query: String::new(),
            folder: crate::data::text::FolderSource::Main,
            ids: Vec::new(),
        }
    }
}

/// 单个 TDLib 聊天文件夹的分页进度（每个 ChatList 独立分页）。
#[derive(Debug, Clone, Copy, Default)]
struct ChatFolderPaging {
    /// 上次请求时的会话总数：用来判断这一页有没有带来新会话（EmptyLoadLimit 语义）。
    base_len: usize,
    /// 连续没有进展的页数。
    empty_pages: u32,
    /// 已经加载到底（TDLib 返回 404）。
    exhausted: bool,
}

/// 账户级 UI/业务投影：切换时整体移出缓存，不克隆大列表。
struct AccountProjection {
    route: Route,
    /// 当前资料页是否是底部导航「个人资料」根页面（随账户保存/恢复）。
    profile_root_tab: bool,
    profile: (String, String, u8),
    server_settings: crate::settings::server::ServerSettings,
    account_suggestions: account_suggestions::AccountSuggestions,
    query: String,
    active_tab: usize,
    folder_tabs: Vec<chat_list::FolderTab>,
    chat_folders: Vec<TdFolder>,
    main_list_position: i32,
    archive_count: i32,
    settings_page: SettingsPage,
    profile_page: Option<ProfileData>,
    detail_history: navigation::DetailHistory,
    profile_origin: Option<(Route, SettingsPage)>,
    profile_tab: usize,
    contacts: Vec<ContactItem>,
    archived_chats: Vec<ChatItem>,
    chats: ChatStore,
    users: HashMap<i64, UserInfo>,
    self_user_id: Option<i64>,
    contact_ids: Vec<i64>,
    requested_contact_users: HashSet<i64>,
    requested_message_users: HashSet<i64>,
    requested_message_chats: HashSet<i64>,
    member_tags: crate::store::member_tags::MemberTagCache,
    messages: Vec<MessageView>,
    messages_loaded: bool,
    history: HistoryPaging,
    message_detail: MessageDetailState,
    /// 对话顶部置顶栏状态。
    pinned: PinnedState,
    selected_chat: Option<i64>,
    draft: String,
    draft_emoji_entities: Vec<emoji::DraftEmojiEntity>,
    /// 草稿富文本格式（粗体 / 斜体 / …）：与 `draft` 同步重算，发送时并入 entities。
    draft_formats: crate::store::draft_format::DraftFormatState,
    chat_actions: chat_actions::ChatActions,
    /// 消息 AI 摘要（随账户投影保存 / 恢复）。
    summaries: crate::store::summary::SummaryStore,
    /// 群 / 频道的成员身份缓存（底栏「加入 / 静音」的判断依据）。
    membership: crate::store::membership::MembershipStore,
    /// 输入 `/` 时的 Bot 命令候选（三种 full info 来源，随账户保存 / 恢复）。
    bot_commands: crate::store::bot_commands::BotCommandsStore,
    /// 话题状态（随账户投影保存 / 恢复）。
    topics: topics::TopicsState,
    self_photo: Option<AvatarPhoto>,
    tdlib_version: String,
    chat_list_exhausted: bool,
    /// 会话列表首屏还没回来（loadChats 已发、会话一条都还没到）。
    /// 只服务首屏加载指示器：列表空着时画转圈，避免用户对着白屏以为卡死。
    chat_list_loading: bool,
    archive_exhausted: bool,
    chat_list_pages: u32,
    pending_chat_pages: Vec<bool>,
    debug_profile: Option<String>,
    /// TD_OPEN_CHAT 延后到首屏会话数据就绪后再打开，避免初始化竞态。
    debug_open_chat: Option<i64>,
    profile_synced: bool,
    /// 故事（Stories）状态随账户走：切回来时不丢圆环，也不串到别的账户。
    story_store: crate::store::stories::StoryStore,
    /// 消息卡片（messageStory）按 (poster_chat_id, story_id) 缓存的 getStory 结果。
    story_cards: HashMap<(i64, i32), crate::store::stories::StoryCardEntry>,
    story_lists_requested: bool,
    story_self_requested: bool,
}

impl AccountProjection {
    fn empty() -> Self {
        Self {
            route: Route::Chats,
            profile_root_tab: false,
            profile: initial_profile(),
            server_settings: crate::settings::server::ServerSettings::default(),
            account_suggestions: Default::default(),
            query: String::new(),
            active_tab: 0,
            folder_tabs: if cfg!(feature = "demo") {
                chat_list::default_tabs()
            } else {
                chat_list::tabs_from_tdlib(&[], -1)
            },
            chat_folders: Vec::new(),
            main_list_position: -1,
            archive_count: 0,
            chat_list_loading: false,
            settings_page: SettingsPage::Home,
            profile_page: None,
            detail_history: navigation::DetailHistory::default(),
            profile_origin: None,
            profile_tab: 0,
            contacts: Vec::new(),
            archived_chats: Vec::new(),
            chats: ChatStore::default(),
            users: HashMap::new(),
            self_user_id: None,
            contact_ids: Vec::new(),
            requested_contact_users: HashSet::new(),
            requested_message_users: HashSet::new(),
            requested_message_chats: HashSet::new(),
            member_tags: Default::default(),
            messages: Vec::new(),
            messages_loaded: false,
            history: HistoryPaging::default(),
            message_detail: MessageDetailState::default(),
            pinned: PinnedState::default(),
            selected_chat: None,
            draft: String::new(),
            draft_emoji_entities: Vec::new(),
            draft_formats: Default::default(),
            chat_actions: chat_actions::ChatActions::default(),
            summaries: crate::store::summary::SummaryStore::default(),
            membership: Default::default(),
            bot_commands: Default::default(),
            topics: topics::TopicsState::default(),
            self_photo: None,
            tdlib_version: String::new(),
            chat_list_exhausted: false,
            archive_exhausted: false,
            chat_list_pages: 0,
            pending_chat_pages: Vec::new(),
            debug_profile: None,
            debug_open_chat: None,
            profile_synced: false,
            story_store: crate::store::stories::StoryStore::default(),
            story_cards: HashMap::new(),
            story_lists_requested: false,
            story_self_requested: false,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PollOptionMenuRequest {
    pub chat_id: i64,
    pub message_id: i64,
    pub option_id: String,
    pub option_index: i32,
    pub position: egui::Pos2,
}

pub struct App {
    tdlib: Option<Client>,
    updates: Option<Receiver<Value>>,
    boot_error: Option<String>,
    /// 双进程：后台线程启动客户端（首账户 / core 恢复）的在飞任务；结果只收一次。
    #[cfg(feature = "dual-process")]
    pending_client: Option<PendingClientStart>,
    /// 双进程：core 自动恢复状态机（退避 + 5 分钟窗口 + degraded）。
    #[cfg(feature = "dual-process")]
    recovery: CoreRecoveryState,

    /// 窗口是否支持系统亚克力材质
    acrylic: bool,
    /// 待确认的安全模式动作（陌生私聊 / 风险文件；见 `app::security_gate`）。
    pending_confirm: Option<security_gate::PendingConfirm>,
    /// 待确认的私密群 / 频道邀请链接（见 `app::links`）。
    pending_invite_join: Option<links::PendingInviteJoin>,
    /// 窗口当前是否在前台（每帧从 egui 视口焦点回填）。
    ///
    /// 用途：通知页「窗口在前台时也通知」（关掉后前台不弹）与高级页「效率模式」
    /// （后台降帧）。没有这两个消费点之前它没有存在意义，加字段时一并接上。
    window_focused: bool,
    /// 标题栏高度（逻辑像素），Win11 跟系统标题栏一致
    title_bar_h: f32,
    /// 调试模式 HUD 的进程指标采样（CPU / 内存 / 帧率，500ms 节流）。
    perf: perf::PerfMonitor,
    /// 原生窗口句柄（深色模式切换亚克力材质用）
    hwnd: Option<isize>,
    route: Route,
    /// 资料页是否是底部导航的「个人资料」根页面（不是从会话/联系人/设置打开的详情）。
    profile_root_tab: bool,
    /// 当前系统背景材质：登录流程 Mica、主界面 Acrylic（Win10 无 Mica 时为 Acrylic）
    backdrop: crate::window::Backdrop,

    /// 是否示例数据构建（只有 `--features demo`；默认构建恒为 false，永远走 TDLib）
    mock: bool,
    /// 当前用户：(昵称, 用户名, 头像配色)；示例构建来自 mock，真实模式来自 getMe
    profile: (String, String, u8),
    /// 主列表搜索框内容
    query: String,
    /// 主列表顶部搜索栏是否处于搜索态
    search_mode: bool,
    /// 进入搜索态那一帧请求输入框聚焦
    search_focus: bool,
    /// 搜索栏返回按钮槽位动画（槽位 0.28s / 透明度 0.22s / 按钮 pop 0.32s）
    search_bar: crate::ui::components::search_bar::Anim,
    /// 顶部全局搜索数据（分类 / 结果 / 请求代号）
    search: search::GlobalSearch,
    /// 搜索页 ↔ 常规列表的交叉淡入淡出
    search_swap: crate::ui::pages::search_panel::Swap,
    /// 当前选中的分组标签下标
    active_tab: usize,
    folder_tabs: Vec<chat_list::FolderTab>,
    /// TDLib 聊天文件夹缓存（`updateChatFolders`；真实模式分组栏的唯一数据源）。
    /// 用户没建文件夹时为空 → 分组栏只剩「全部」并整条隐藏。
    chat_folders: Vec<TdFolder>,
    /// 主列表在分组栏里的位置（`main_chat_list_position`，0 起；-1 = 最后）。
    main_list_position: i32,
    /// 归档会话数（归档入口的副标题）
    archive_count: i32,

    /// 客户端设置
    settings: Settings,
    /// TDLib 服务端设置快照（隐私 / 通知 / 会话 / 文件夹 / 钱包等）。
    server: crate::settings::server::ServerSettings,
    /// TDLib suggested actions shown above the main chat list.
    account_suggestions: account_suggestions::AccountSuggestions,
    account_suggestion_seq: u64,
    /// 语言包 key-value：当前本地语言包 → 本地英文兜底 → 自有文案
    i18n: crate::i18n::I18n,
    /// scripts/fetch-langpack.py 落盘的语言包列表（App 不向 TDLib 请求语言）
    lang_packs: Vec<LangPackInfo>,
    /// 本地语言包/设置/日志的数据根目录（语言包在 <data_dir>/langpack）
    data_dir: std::path::PathBuf,
    /// 多账户注册表：活动账户决定当前 TDLib 数据目录。
    accounts: AccountRegistry,
    /// 本地配置自动保存（settings.json，防抖落盘；退出时兜底）
    autosave: persist::Autosave,
    /// 设置详情页
    settings_page: SettingsPage,
    /// 资料页（Some = 右侧内容区显示资料页；左栏保持进入前的栏目）
    profile_page: Option<ProfileData>,
    /// 会话 / 资料页 / 话题共用的详情返回历史（后进先出）。
    detail_history: navigation::DetailHistory,
    /// 资料页打开时所在的根页面与设置页，返回时恢复。
    profile_origin: Option<(Route, SettingsPage)>,
    /// 资料页当前标签下标
    profile_tab: usize,
    /// 资料页对应的 chat id：群的直接用 data.chat_id，私聊要等 createPrivateChat
    /// 回来才有（共享媒体标签靠它查 searchChatMessages）。
    profile_media_chat: Option<i64>,
    /// 资料页 `searchChatMessages` 回包解析出的消息快照：按 `(chat_id, message_id)`
    /// 缓存，供媒体查看器在资料页内直接打开图片 / 视频而不切会话。切换资料页时可按
    /// 会话键安全保留；关闭资料页或切换账户时清空。
    profile_viewer_messages: HashMap<(i64, i64), MessageView>,
    /// 当前打开的资料页媒体查看器所属 chat_id；`None` = 当前会话 / 评论线程作用域。
    /// 设置后 `viewer_message` 只查该资料页的缓存，避免与当前聊天里的同名消息 id 串台。
    profile_viewer_chat: Option<i64>,
    /// 故事（Stories）全局状态：活跃故事 / 未读 / 排序（列表环、标题栏叠加、横条都读它）。
    story_store: crate::store::stories::StoryStore,
    /// 故事播放器状态（全屏覆盖层）。
    story_viewer: crate::ui::overlays::story_viewer::ViewerSession,
    /// 视频故事的流式播放会话（TDLib Range 流 + GStreamer；照片 / 直播为 None）。
    story_media: Option<crate::app::stories::StoryPlayback>,
    /// 已对 TDLib 发出 openStory 的那一条（切条时先 closeStory 再 openStory）。
    story_opened: Option<(i64, i32)>,
    /// 故事 UI 快照版本：store 版本没变时不再重建。
    story_snapshot_version: u64,
    /// 调试钩子（TD_STORY_*）已消费。
    story_debug_done: bool,
    /// 已为本账户发过 loadActiveStories（主 / 归档各一次，随账户重置）。
    story_lists_requested: bool,
    /// 已为自己的私聊发过 createPrivateChat（标题栏自己的圆环）。
    story_self_requested: bool,
    /// 消息里的故事卡片：按 (poster_chat_id, story_id) 缓存拉取状态 / 结果，
    /// 同一 story 只请求一次，并供新加载的历史消息直接回填。
    story_cards: HashMap<(i64, i32), crate::store::stories::StoryCardEntry>,
    /// 故事「保存到下载」等待中的文件：file_id → 目标文件名（下载完成后落盘并提示）。
    story_save_pending: HashMap<i32, String>,
    /// 会话列表元信息补全：已排过 getSupergroup（或已回填过）的超级群 id。
    /// TDLib 的 chat 对象不带认证 / 论坛 / 频道私信字段，列表徽标靠它补齐。
    requested_chat_supergroups: HashSet<i64>,
    /// 会话列表元信息补全：已排过 getUser 的私聊用户 id（蓝 V / 会员 / emoji 状态）。
    requested_chat_users: HashSet<i64>,
    /// chat_meta_bootstrap 上次处理过的会话列表版本（不变就跳过整轮扫描）。
    chat_meta_revision: u64,
    /// 联系人；示例构建来自 mock，真实模式来自 getContacts + getUser
    contacts: Vec<ContactItem>,
    /// 归档会话；示例构建来自 mock，真实模式从 ChatStore 按 archived 位置派生
    archived_chats: Vec<ChatItem>,

    chats: ChatStore,
    users: HashMap<i64, UserInfo>,
    /// 自己的 user id（getMe）；联系人列表要排除自己
    self_user_id: Option<i64>,
    /// 通讯录 user id（getContacts）；用户详情随 updateUser / getUser 到达后重建列表
    contact_ids: Vec<i64>,
    requested_contact_users: HashSet<i64>,
    requested_message_users: HashSet<i64>,
    /// 已经排过资料请求的消息发送者频道（群内「以频道身份发送」的 sender_chat）。
    requested_message_chats: HashSet<i64>,
    /// 消息右上角成员标签：群管理员 / 普通群成员标签缓存（按账户切换整体迁移）。
    member_tags: crate::store::member_tags::MemberTagCache,
    /// 当前消息发送者悬浮卡（瞬态，不跨账户持久化）。
    sender_card: Option<crate::ui::overlays::account_menu::SenderCardData>,
    sender_card_anchor: Option<egui::Rect>,
    /// 打开当帧不处理外部点击，避免触发打开的同一点击立即关闭卡片。
    sender_card_just_opened: bool,
    /// 已经排过 `getRepliedMessage` 的 (chat_id, 被回复消息 id)：引用目标不在当前页时补拉一次。
    requested_replies: HashSet<(i64, i64)>,
    /// 已经排过 `getFullRichMessage` 的 (chat_id, 消息 id)：截断版富消息只补拉一次。
    requested_rich_full: HashSet<(i64, i64)>,
    /// 已经排过「按消息 id 补一页历史」的 (chat_id, 目标 id)：引用块点击跳转用。
    requested_slices: HashSet<(i64, i64)>,
    messages: Vec<MessageView>,
    /// 当前会话历史是否已经返回（区分“加载中”和“没有消息”）
    messages_loaded: bool,
    /// 对话顶部置顶栏状态（随账户投影保存/恢复）。
    pinned: PinnedState,
    /// 当前会话的历史分页与补页状态（见 HistoryPaging）
    history: HistoryPaging,
    selected_chat: Option<i64>,
    /// 频道帖子评论线程（Some = 消息区显示评论线程）。
    thread: Option<thread::CommentThread>,
    /// 输入框草稿（多行输入会撑高发送区）
    draft: String,
    /// 草稿中 custom emoji 的 UTF-8 byte range；编辑文本时同步平移。
    draft_emoji_entities: Vec<emoji::DraftEmojiEntity>,
    /// 草稿富文本格式（粗体 / 斜体 / …）：与 `draft` 同步重算，发送时并入 entities。
    draft_formats: crate::store::draft_format::DraftFormatState,
    /// 输入框「插入日期」弹窗是否打开（选完时间点才落实体）。
    date_picker_open: bool,
    date_picker_draft: crate::ui::pages::message::date_time_dialog::DateTimeDraft,
    /// 日历按钮点下时格式条里的选区（UTF-8 byte），弹窗确认后落日期实体。
    date_picker_range: Option<std::ops::Range<usize>>,
    /// P0 聊天动作统一状态：附件、回复/编辑/定时、消息选择、搜索与新建会话。
    chat_actions: chat_actions::ChatActions,
    /// 消息 AI 摘要状态（`summarizeMessage` 的结果与请求态，按 (chat, message) 缓存）。
    summaries: crate::store::summary::SummaryStore,
    /// 群 / 频道的成员身份缓存（`supergroup` / `basicGroup` / full info 的投影）。
    membership: crate::store::membership::MembershipStore,
    /// 当前账户的 Bot 命令缓存（输入 `/` 的命令候选）。
    bot_commands: crate::store::bot_commands::BotCommandsStore,
    /// 输入区「发送身份」选择器的本地 UI 状态（是否展开；选中的身份在 ChatItem / ChatActions 里）。
    sender_picker: crate::ui::pages::message::sender_picker::SenderPickerState,
    /// 话题（论坛 / 频道私信）展示形态、话题列表与当前话题详情。
    topics: topics::TopicsState,
    /// 开发者「复制原始 JSON」：TDLib 回复的 (标签, 文本)，由 Root 下一帧写进剪贴板。
    /// 剪贴板写入放在 UI 帧里做，所以这里先暂存。
    pending_clipboard: Option<(String, String)>,
    /// 内部链接跳转等待 TDLib 回包时保留的意图（key = 请求 @extra，见 app/links.rs）。
    link_requests: HashMap<String, links::LinkRequest>,
    /// 内部链接请求序号（@extra 唯一后缀）。
    link_seq: u64,
    /// 机器人 start 链接已打开会话、但 TDLib 要求先显示 START 按钮：
    /// 记录参数，聊天底部按钮被按下后才发 sendBotStartMessage。
    pending_bot_start: Option<links::PendingBotStart>,
    /// 异步回包里拿到的外链：下一帧由 UI 桥接交给系统浏览器。
    pending_open_url: Option<String>,
    /// Bot 回调请求序号：同一条消息连续点多个按钮时各自保留，不被队列去重吞掉。
    bot_callback_seq: u64,
    /// Bot 回调请求 key → 点击时的会话标题：请求转入后台账户后仍能正确显示 Alert 标题。
    bot_callback_titles: HashMap<String, String>,
    /// `show_alert = true` 的机器人回调回包队列：队首用 V5 弹窗展示，关闭后继续。
    bot_callback_alerts: VecDeque<ui::overlays::bot_callback::Alert>,
    /// 回调回包里的 `url`：异步回包没有 egui Context，下一帧走统一 `open_link`。
    pending_bot_callback_links: VecDeque<String>,
    /// 已排队过下载的资料页礼物贴纸 file id（避免每帧重复发 downloadFile）。
    requested_gift_files: HashSet<i32>,
    /// 已排队补拉的礼物发送者 / 所有者（users / chats 不在缓存时）。
    requested_gift_peers: HashSet<GiftPeer>,

    connection: ConnectionState,

    /// 顶层视图：开屏 / 登录 / 验证码 / 两步验证 / 主界面
    view: AuthView,
    /// TDLib 授权态 + 登录表单状态（开屏、登录页、验证码页、两步验证页共用一份）
    auth: AuthSession,
    login_settings: LoginSettings,
    /// 本轮 TDLib 是否已应用过持久化代理（重启后重置）
    proxy_applied: bool,
    /// 开屏起点：授权态很快决定时也至少播完 auth::SPLASH_MIN
    splash_start: std::time::Instant,
    /// 开屏已经彻底播完（淡出到 0）：不再重播，避免每帧重新淡入
    splash_done: bool,
    /// 示例数据构建：开屏是故意停留的，到 DEMO_SPLASH 后自动进主界面
    demo_auto_splash: bool,
    /// 主界面首屏请求（getChats/getMe）是否已发
    main_loaded: bool,
    /// TDLib 请求调度器（去重 / 优先级 / 每帧预算 / 超时回收）
    queue: crate::tdlib::queue::RequestQueue,
    /// 非活动账户的常驻客户端；键为 accounts.json 中的账户 id。
    inactive_tdlib: HashMap<String, InactiveTdlibRuntime>,
    /// 每个账户最近一次的对话/消息/资料投影；只保存在内存，不写盘。
    projection_cache: HashMap<String, AccountProjection>,
    account_switch_started: Option<std::time::Instant>,
    account_switch_fade_started: Option<std::time::Instant>,
    inactive_pump_cursor: usize,
    background_seen_messages: HashSet<(String, i64)>,
    /// 单调时钟（秒）：请求超时回收、头像解码节流用
    clock: f64,
    /// 自己的头像照片（getMe / updateUser 的 profile_photo）
    self_photo: Option<AvatarPhoto>,
    /// 设置主页需要的服务端数据是否已请求（版本号 / 钱包余额等只发一次）
    options_loaded: bool,
    /// TDLib 版本号（getOption("version")），设置主页版本行显示
    tdlib_version: String,
    /// 联系人已拉取上限（滚动继续 loadChats 时用）
    chat_list_exhausted: bool,
    /// 会话列表首屏还没回来（loadChats 已发、会话一条都还没到）。
    /// 只服务首屏加载指示器：列表空着时画转圈，避免用户对着白屏以为卡死。
    chat_list_loading: bool,
    archive_exhausted: bool,
    /// setTdlibParameters 是否已发（重建客户端后要重置）
    params_sent: bool,
    /// 是否已向 TDLib 要过语言包列表（getLocalizationTargetInfo，每个客户端一次）
    lang_list_requested: bool,
    /// 正在从 TDLib 下载的语言包 id（语言页行内显示「下载中」，完成后清空）
    lang_pack_pending: Option<String>,
    /// 会话列表已经连续补页的次数（防止 TDLib 一直返回 ok 时无限翻页）
    chat_list_pages: u32,
    /// 主列表顺序校准的已请求次数（getChats 分批到达，需要重试几次）
    chat_order_attempts: u32,
    /// 上次请求主列表顺序的单调时刻，控制重试间隔
    /// （不能用帧时间戳：界面时钟来自窗口 epoch，重绘间隔不稳定）
    chat_order_at: Option<std::time::Instant>,
    /// 归档列表顺序校准的已请求次数
    archive_order_attempts: u32,
    /// 等待下一帧继续补页的列表（false = 主列表，true = 归档）
    pending_chat_pages: Vec<bool>,
    /// 会话列表分组过滤缓存：按分组标签下标各一份（滑动切分组时同帧渲染两页）。
    chat_filters: Vec<ChatListFilterCache>,
    /// 对话列表组件状态：分组未读汇总等跨帧缓存挂在这里。
    /// 每帧新建一个空壳会让缓存永远命中不了（等于没缓存）。
    chat_list_ui: crate::ui::pages::chat_list_host::ChatListHostState,
    /// 归档页列表缓存：归档会话 id（按归档位置排序）+ 数据版本。
    archived_cache: ChatListFilterCache,
    /// TDLib 聊天文件夹分页进度：folder_id → 进度（每个列表独立分页）。
    folder_paging: HashMap<i32, ChatFolderPaging>,
    /// 等待下一帧继续补页的文件夹 id。
    pending_folder_pages: Vec<i32>,
    /// 消息元信息（发送者名 / 头像、引用预览、转发来源）是否需要下一帧补全。
    messages_meta_dirty: bool,
    /// users / chats 实体表版本：变了才整表重新解析消息元信息。
    entity_generation: u64,
    /// 上次整表解析时的实体版本。
    meta_generation: u64,
    /// 已经解析过元信息的消息 id（增量补全用；切会话 / 窗口替换时清空）。
    resolved_meta_ids: HashSet<i64>,
    /// TD_PROFILE 调试钩子：会话列表还没到时先记下，数据到了再打开资料页
    debug_profile: Option<String>,
    /// TD_OPEN_CHAT 延后到首屏会话数据就绪后再打开，避免初始化竞态。
    debug_open_chat: Option<i64>,
    /// 设置里的个人资料是否已经从 getMe 同步过一次（用户改过之后不再覆盖）
    profile_synced: bool,
    /// 扫码授权态下用户改走手机号：重建客户端后在 WaitPhoneNumber 补发的号码
    /// （preparePhoneLoginAfterQr 的排队机制）
    queued_phone: Option<String>,
    /// Android：旧版二维码授权态自动恢复的次数（防止清库失败时无限重建客户端）。
    #[cfg(target_os = "android")]
    android_qr_recovery_attempts: u8,
    /// 「高级 → 账户 → 添加账户」打开的登录页（左上角可返回设置页）
    add_account: bool,
    /// 进入添加账户页前的登录会话：返回设置时原样恢复，真机授权态不能丢
    add_account_prev_id: Option<String>,
    /// custom emoji（会员 emoji 状态 / 机构认证图标）的按需下载缓存
    custom_emojis: custom_emoji::CustomEmojiCache,
    /// 资料页弹层（加密密钥 / 自动删除 / emoji 状态）
    profile_dialog: crate::store::profile::ProfileDialog,
    /// 机器人「添加到群组或频道」弹窗的候选对话（app::bot_add 在当前账户的
    /// chats + membership 上过滤；按账户清理）。
    profile_bot_targets: Vec<ui::pages::profile::BotTargetChat>,
    /// 资料页营业时间是否展开（纯 UI 状态）
    profile_hours_expanded: bool,
    /// 资料页音乐卡是否在播放（纯 UI 状态）
    profile_music_playing: bool,
    /// 资料页音乐列表缓存：user id + `getUserProfileAudios`
    /// 的整份曲目；同一用户再次从卡片播放时不再退回单曲队列。
    profile_audios: Option<(i64, Vec<crate::store::profile::MusicRow>)>,
    /// 在飞的 `getUserProfileAudios` 请求（key / 目标用户 / 要起播的曲目）。
    profile_audios_request: Option<music_play::ProfileAudiosRequest>,
    /// 资料页音乐请求代次：换用户 / 换账户后的迟到响应按 key 丢弃。
    profile_audios_generation: u64,
    /// 会员 emoji 状态选择器可选状态（getDefaultEmojiStatuses / getThemedEmojiStatuses）
    emoji_status_choices: Vec<i64>,
    /// 上面两个接口是否已经请求过
    emoji_status_choices_requested: bool,
    /// 最近使用的 custom emoji 状态（getRecentEmojiStatuses）。
    emoji_recent_statuses: Vec<i64>,
    /// (request key, previous status, target status)，仅服务端确认后显示成功。
    emoji_status_pending: Option<(String, Option<i64>, Option<i64>)>,
    /// Picker 的已安装/热门 custom emoji 集合。
    emoji_groups: Vec<emoji::EmojiGroupView>,
    emoji_groups_requested: bool,
    emoji_groups_wanted: bool,
    emoji_groups_retry_at: f64,
    emoji_groups_attempts: u32,
    emoji_groups_requested_at: f64,
    emoji_set_requested: HashSet<i64>,
    emoji_set_requested_at: HashMap<i64, f64>,
    emoji_set_retry_at: HashMap<i64, f64>,
    emoji_set_attempts: HashMap<i64, u32>,
    /// 当前一次云端搜索快照；generation 不匹配的迟到响应不会写入。
    emoji_search: emoji::EmojiSearchSnapshot,
    emoji_search_query: String,
    emoji_search_keywords_done: bool,
    emoji_search_stickers_done: bool,
    /// egui 专属视觉与交互状态。
    theme: Theme,
    native_caption: bool,
    content_card: egui::Rect,
    pane_left: f32,
    /// 「背景冻结」那张整窗快照对应的窗口尺寸 / DPI（媒体浮层打开时页面不再重排）。
    /// 尺寸一变就丢快照重抓：GL 侧尺寸对不上会整帧丢弃快照，窗口看起来是空白的。
    overlay_snapshot: Option<(f32, f32, f32)>,
    frost: frost::Frost,
    /// 安卓 / 窄屏底栏的液态玻璃 GL 渲染器（与 Frost 同样只在回调里碰 GL）。
    bottom_nav_glass: crate::ui::layout::bottom_nav_glass::BottomNavGlass,
    folder_swipe: egui_chat_list::FolderSwipe,
    /// 手机单栏的底部导航整页左右滑动状态。
    mobile_pager: crate::ui::layout::bottom_nav::MobilePager,
    /// 窄屏详情 / 宽屏内容页的前进、返回滑动过渡。
    page_transition: crate::ui::layout::page_transition::PageTransition,
    scroll_switch: egui_chat_list::ScrollFolderSwitch,
    spinner_until: Option<std::time::Instant>,
    logged_rect: bool,
    login_page: ui::pages::login::LoginPage,
    code_page: ui::pages::login_code::CodePage,
    password_page: ui::pages::login_password::PasswordPage,
    /// egui 登录设置表单；业务配置仍以共享 LoginSettings 为唯一来源。
    egui_login_settings: ui::pages::login_settings::LoginSettings,
    splash_fade_start: Option<std::time::Instant>,
    reveal_start: Option<std::time::Instant>,
    /// 上次做淡入判定时的视图。路由不参与：切路由是硬切，不做整页淡入。
    reveal_key: Option<AuthView>,
    /// 新迁移组件的 UI 状态与动作桥接。
    account_menu_open: bool,
    /// 下载管理器悬浮面板（DownloadsModule，左下角）。
    downloads_open: bool,
    /// 手机单栏下载详情页的本地 UI 状态（搜索 / 分组 / 选中动画）。
    downloads_page: ui::pages::downloads_page::DownloadsPageState,
    /// 上一次渲染下载页的布局形态；窄屏重新打开时重置页面筛选。
    downloads_page_was_mobile: bool,
    /// 下载行右键菜单（复用全局 context_menu）。
    downloads_menu: ui::overlays::downloads::DownloadMenu,
    emoji_picker: Option<ui::overlays::emoji_picker::PickerState>,
    /// 本帧选择器是否被「点空白 / 关闭钮」关掉：同帧输入条还会收到表情钮的点击，
    /// 用来把这次点击识别成 toggle-off，避免刚关掉又立刻重新打开。
    emoji_picker_closed_this_frame: bool,
    ai_input: ui::components::ai_input::AiInputState,
    /// AI 运行时（引擎通道 / 会话库 / 活动条状态）
    ai: ai_runtime::AiUi,
    /// AI 活动条的界面状态（展开 / 逐条展开 / 思考行动画）
    ai_strip: ui::components::ai_activity_strip::AiStripState,
    /// AI 会话管理弹窗（输入框「会话管理」钮）
    ai_dialog: ui::overlays::ai_conversation_dialog::AiConversationDialogState,
    /// 私聊 AI 接管运行时
    ai_takeover: ai_takeover::TakeoverRuntime,
    p0_ui: ui::overlays::p0::P0Ui,
    /// 删除前的 `getMessageProperties` 聚合状态：
    /// `(chat_id, generation, 待删消息 id, 每条消息的 MessageProps)`。
    ///
    /// TDLib 的 `getMessageProperties` 一次只接受一个 message_id，所以多选删除要先
    /// 逐条问、收齐后再弹窗（`All()` 判定：
    /// 只有全部消息都允许为对方删除时才显示那个开关）。`generation` 保证新一轮
    /// 删除不会收到上一轮的迟到回包。
    delete_properties_pending: Option<chat_actions::DeletePropertiesPending>,
    /// 底栏多选转发前的 `getMessageProperties` 聚合状态。
    ///
    /// 官方 `CanForwardSelectedMessages` 要求选中消息全部可转发；TDLib 一次只接受
    /// 一个 message_id，因此点击转发后先逐条取权限，收齐才打开目标选择器。
    forward_properties_pending: Option<chat_actions::ForwardPropertiesPending>,
    /// 右键菜单权限快照：`(chat_id, message_id) → getMessageProperties` 结果。
    /// 点右键时预取，回包后写入；菜单在回包到达后重开以反映真实权限（V1）。
    message_menu_props:
        std::collections::HashMap<(i64, i64), crate::store::permissions::MessageProps>,
    /// 单选项菜单权限：`(chat_id, message_id, option_id) → getPollOptionProperties`。
    poll_option_props:
        std::collections::HashMap<(i64, i64, String), crate::store::permissions::PollOptionProps>,
    /// 等待 `getPollOptionProperties` 回包的菜单请求：队列 key → 请求上下文。
    pending_poll_option_requests: std::collections::HashMap<String, PollOptionMenuRequest>,
    /// 权限回包已到、下一帧 UI 桥接时打开的单选项菜单。
    pending_poll_option_menu: Option<PollOptionMenuRequest>,
    /// 语音转文字的免费额度（TDLib `updateSpeechRecognitionTrial`）：入口按它判定
    /// 还能不能转，不用每次都等服务端回「额度用完」。
    speech_trial: speech::SpeechTrial,
    /// 每个会话的可用回应（TDLib `getMessageAvailableReactions` 的 top + recent + popular），
    /// 右键菜单顶部回应栏用它代替「最近使用」——账号没点过 emoji 时列表为空，
    /// 回应栏会整条消失（实际使用）。按 chat_id 缓存，`updateActiveEmojiReactions` 失效即可。
    message_reactions_available:
        std::collections::HashMap<i64, crate::store::permissions::AvailableReactions>,
    /// 回应胶囊的动态 emoji（TGS）：emoji 文本 → 动画文件状态。
    ///
    /// 回应胶囊画的是动态 emoji（`getEmojiReaction` 的 select 动画），
    /// 不是静态字形。这里跟踪「请求过没有 / 文件 id / 是否已落盘」。
    reaction_anims: std::collections::HashMap<String, chat_actions::ReactionAnimState>,
    /// 待写入系统剪贴板的文本（TDLib 回包拿到的消息链接等）。
    /// `on_p0_response` 没有 `egui::Context`，先入队，下一帧在 UI 层统一 `copy_text`。
    clipboard_pending: Vec<String>,
    /// 正在请求可用回应的会话（避免每帧重复发请求）。
    message_reactions_requested: std::collections::HashSet<i64>,
    profile_ui: ui::pages::profile::ProfileUiState,
    /// 资料页打开代号：成员等异步回包按它丢弃切页 / 切账号后的旧响应。
    profile_generation_seq: u64,
    /// 贴纸 / GIF 面板的数据与本地文件缓存（emoji_media 胶水）。
    emoji_media: emoji_media::EmojiMediaState,
    /// 点击消息贴纸后打开的贴纸包详情（添加 / 分享 / 复制链接）。
    sticker_set: ui::overlays::sticker_set::StickerSetUi,
    /// 群 / 频道编辑页（profile_edit 页面树 + App 侧数据 / 请求状态）。
    group_edit: group_edit::GroupEditUi,
    /// Mini App 宿主状态（WebView2 子窗口 + 生命周期）。
    miniapp: miniapp_app::MiniAppUi,
    music_player: Option<ui::pages::music_player::MusicPlayerState>,
    /// 音频输出在后台线程初始化（Android AAudio 建流可能阻塞数秒，不能在 UI 线程做）。
    music_player_init: Option<
        std::sync::mpsc::Receiver<Result<ui::pages::music_player::MusicPlayerState, String>>,
    >,
    /// 播放器初始化期间用户点的播放请求；设备就绪后立即执行。
    music_pending_play: Option<music_play::MusicStartRequest>,
    /// 聊天音频搜索队列的在飞请求；旧账户/旧会话响应按 key 丢弃。
    music_queue_request: Option<music_play::MusicQueueRequest>,
    music_queue_generation: u64,
    /// 当前 GStreamer 播放会话（本地缓存或 TDLib Range 流）。
    media: Option<crate::tdlib::media::playback::MediaSession>,

    /// 消息内联播放的圆视频：独立于查看器会话（同一时刻只有一条），静音 + 循环。
    ///
    /// 与 `media` 分开存：查看器独占 `media`，圆视频在消息里就地播放，两者互不打断
    /// 对方的会话结构；谁在播由 `audio_busy` 与帧率分档统一考虑。
    note_media: Option<crate::tdlib::media::playback::MediaSession>,
    /// 当前圆视频消息 id（`note_media` 为空时无意义）。
    note_message: Option<u64>,
    /// 圆视频最新一帧的贴图（`set_partial` 按帧更新）。
    note_frame_texture: Option<egui::TextureHandle>,
    /// 暂停状态下拖动后还要「播几帧再停」：GStreamer 在 PAUSED 不向 appsink 推新帧，
    /// 不播一下画面就停在 seek 之前（设 会立刻换帧）。
    note_seek_preview: u8,
    media_viewer_open: bool,
    media_frame_texture: Option<egui::TextureHandle>,
    /// ASS/SSA 原样渲染的叠加层纹理（FFmpegPlayer 渲染线程产出，随字幕事件更新）。
    media_ass_texture: Option<egui::TextureHandle>,
    media_playlist: Vec<media::MediaPlaylistEntry>,
    media_playlist_index: usize,
    media_viewer_ui: ui::overlays::media_viewer::ViewerState,
    /// 当前视频会话选中的画质 id（0 = 原画）。
    media_quality: i64,
    /// 图片查看器（照片 / 相册）：不经过 GStreamer，只解码大图。
    image_viewer_open: bool,
    image_playlist: Vec<i64>,
    image_playlist_index: usize,
    /// 富文本块图片的查看器：按「消息 + 块内图片」现场收集，非空时优先于 `image_playlist`。
    rich_image_playlist: Vec<media::RichPhotoEntry>,
    rich_image_index: usize,
    image_viewer_ui: ui::overlays::media_viewer::ImageViewerState,
    /// 资料页头像查看器（点击头像打开，可滚动查看历史头像）。
    avatar_viewer: avatar_history::AvatarViewer,
    /// 调试钩子 TD_PHOTO_SMOKE：直接用本地图片打开查看器（截图验收用）。
    image_smoke: Option<std::path::PathBuf>,
    /// 调试钩子 TD_PHOTO_SMOKE_CAPTION：给 smoke 图片挂一条说明（截图验收用）。
    image_smoke_caption: String,
    /// 调试钩子 TD_MEDIA_SMOKE_ALTS：给媒体 smoke 会话塞假画质档位（菜单截图用）。
    media_smoke_qualities: Vec<ui::overlays::media_viewer::Quality>,
    message_detail: MessageDetailState,
    /// 「查看壁纸」全屏预览正在看的背景（`None` = 没打开）。
    wallpaper_preview: Option<wallpaper::WallpaperPreviewTarget>,
    /// 等待确认的移除壁纸（`None` = 没有弹窗）。
    wallpaper_remove_confirm: Option<(i64, wallpaper::WallpaperPendingRemove)>,
    /// 已安装壁纸乐观应用的回滚快照（background_id、旧默认背景、旧壁纸类型）。
    wallpaper_apply_previous: Option<(
        i64,
        Option<crate::store::chat_background::ChatBackgroundView>,
        crate::settings::Wallpaper,
        bool,
    )>,
    /// 已经为哪些用户排过 `getUserFullInfo`（`set_chat_background` 的补拉去重）。
    requested_peer_full: HashSet<i64>,
    /// 动态头像补拉 full info 的去重键：(0 用户 / 1 超级群 / 2 普通群, id)。
    requested_avatar_full: HashSet<(u8, i64)>,
    /// demo 截图钩子：`TD_STICKER_SET_DEMO=1` 只自动打开一次示例贴纸包。
    #[cfg(feature = "demo")]
    demo_sticker_set_opened: bool,
    /// 应用更新检查状态（顶部栏更新提示的数据源）。
    app_update: app_update::UpdateCheck,
}
