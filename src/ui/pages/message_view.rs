//! 消息区动作式 UI 组件（ChatDetail/ 的整块）：页头、话题栏 / 话题侧边栏、
//! 消息搜索、置顶卡、消息滚动列表、输入条 / 成员底栏、@ 提及与 / 命令选择器全部在这里绘制。
//!
//! 契约见 docs/ui-action-contract.md：本模块只借只读数据快照 + 组件内 UI 状态，绘制完返回
//! 动作；TDLib 请求、话题 / 置顶 / 搜索业务、阅读位置与分页状态都留在
//! src/app/ui_messages.rs。几何 / 颜色 / 圆角 / 动画时长 / i18n key 与搬迁前逐字一致。
//!
//! 音乐入口 / 全部翻译栏 / AI 活动条 / AI 输入框在各自组件模块里以动作式入口
//! （`entry(...)`）在同一帧、同一 Ui 内按原位置绘制；动作随 [`MessageViewOutput`]
//! 交回 App 分发。hooks 只剩消息行右键 / 长按（[`MessageViewHookSlot::RowContext`]）。

use eframe::egui::{self, Pos2, Rect, Sense, Ui, Vec2};

use crate::store::message::MessageView;
use crate::store::models::{AvatarPhoto, ChatKind, ContactItem};
use crate::store::topics::{TopicId, TopicItem};
use crate::theme;
use crate::ui::components::ai_activity_strip::{self, AiStripAction, AiStripData, AiStripState};
use crate::ui::components::ai_input::{self, AiComposerData, AiComposerRequest, AiInputState};
use crate::ui::components::chat_translate_bar::{
    self, ChatTranslateBarData, ChatTranslateEntryAction,
};
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;
use crate::ui::layout::frost;
use crate::ui::pages::message::header::{self, HeaderAction, HeaderInfo};
use crate::ui::pages::message::header_menu::{self, ChatHeaderMenu};
use crate::ui::pages::message::input::{self, InputContext, InputOutcome};
use crate::ui::pages::message::jump::{
    self, JumpState, MessageScrollAnim, ScrollGoal, ScrollMetrics, UnreadMarker,
};
use crate::ui::pages::message::membership_bar::{self, BarAction, BarData};
use crate::ui::pages::message::pinned::{self, PinnedAction, PinnedBarData};
use crate::ui::pages::message::search::{self, SearchAction, SearchUiState};
use crate::ui::pages::message::topic_bar::{self, TopicBarAction, TopicBarData};
use crate::ui::pages::message::{self, RowOpts, RowWindow};
use crate::ui::pages::music_player::{self, MusicEntryData, MusicPlayerEvent, MusicPlayerState};
use crate::ui::soft_divider;

/// 消息页顶部 / 底部浮层带的渐变毛玻璃：与对话列表页头同一套模糊半径与 coverage 渐变。
const BAR_BLUR_RADIUS: f32 = 24.0;
/// 顶部页头带下沿的渐隐长度（模糊从 1 淡到 0）。
const TOP_BLUR_FADE: f32 = 16.0;
/// 底部输入带上方提前开始渐隐的长度（模糊从 0 渐强到 1）。
const BOTTOM_BLUR_FADE: f32 = 24.0;

/// 提交一块渐变毛玻璃（单 pass）：消息先画、浮层控件后画，本函数夹在两者之间。
fn gradient_blur(
    ui: &Ui,
    rect: Rect,
    coverage_top: f32,
    coverage_bottom: f32,
    corners: egui::CornerRadius,
    tint: egui::Color32,
) -> bool {
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return false;
    }
    let mut pass = frost::BackdropPass::new(rect, 0.0, BAR_BLUR_RADIUS).with_corners(corners);
    pass.coverage_top = coverage_top;
    pass.coverage_bottom = coverage_bottom;
    // tint 与 coverage 在同一个模糊 pass 里合成：浅色顶栏是「模糊 + 白雾」，
    // 不再单独叠一层同色矩形，避免圆角处 AA 叠出双线（同设置页页头做法）。
    pass.tint = tint;
    ui.ctx()
        .data(|d| d.get_temp::<frost::Frost>(frost::handle_id()))
        .is_some_and(|frost| frost.frost_passes(ui, &[pass]))
}

/// 话题栏位置（settings.topicTagBar.position；轮换顺序）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TopicPlacement {
    /// 消息区左侧 72pt 图标栏（默认）。
    #[default]
    Left,
    /// 页头下面一条 40pt 悬浮胶囊栏。
    Top,
    /// 输入条上面一条 40pt 悬浮胶囊栏。
    Bottom,
}

/// 右键命中的消息（便于 App 直接拿到消息快照，不用再按 id 查表）。
pub struct RowContext<'a> {
    pub message_id: i64,
    pub message: &'a MessageView,
    pub rect: Rect,
    pub pos: Pos2,
}

/// 一帧的绘制槽位：消息行右键 / 长按（App 打开右键菜单或切换选择），以及
/// 相册底部一次全选（App 整组切换选择）。
pub enum MessageViewHookSlot<'a> {
    /// 消息行右键 / 长按（App 打开右键菜单或切换选择）。
    RowContext(RowContext<'a>),
    /// 相册底部的一次选择框：`ids` 是该相册当前已加载的全部成员。
    SelectAlbum { ids: Vec<i64> },
}

/// 消息区的只读数据快照（全部借用，组件不持有 App）。
pub struct MessageViewData<'a> {
    pub chat_id: i64,
    /// 活动账户 id（滚动区 id_salt 的一部分）。
    pub account_id: &'a str,
    /// 消息区整块矩形。
    pub pane: Rect,
    // 页头
    pub title: &'a str,
    pub subtitle: &'a str,
    /// 连接异常时的页头状态文案（None = 已连接）。
    pub connection: Option<&'a str>,
    pub accent: u8,
    /// 私聊在线态（App 已按 ChatKind::Private 过滤过）。
    pub online: bool,
    /// 私聊对方已注销 / 空账户（`userTypeDeleted` / `userTypeUnknown`）：页头头像画幽灵图标。
    pub deleted: bool,
    pub kind: ChatKind,
    pub avatar_radius: u8,
    pub photo: Option<&'a AvatarPhoto>,
    /// 话题详情：头像画成话题头像。
    pub topic_avatar: Option<&'a TopicItem>,
    /// sidebar 布局：页头是否显示话题侧栏开关。
    pub topic_button: bool,
    // 话题
    pub topics: &'a [TopicItem],
    pub topics_loading: bool,
    pub topics_loaded: bool,
    pub topic_active: Option<TopicId>,
    pub topic_is_direct_messages: bool,
    pub topic_placement: TopicPlacement,
    /// sidebar 布局（右侧话题侧边栏），与 tag 栏的三种位置互斥。
    pub topic_sidebar_layout: bool,
    // 消息
    pub messages: &'a [MessageView],
    /// 多选状态；Some 时消息行画勾选圆，底部输入条替换为多选操作栏。
    pub selection: Option<&'a message::actions::MessageSelection>,
    pub opts: RowOpts,
    pub unread: Option<UnreadMarker>,
    pub highlight: Option<i64>,
    pub measure_focus: Option<i64>,
    /// 待定位消息 id（未读定位 / 显式跳转 / 首屏阅读位置）。
    pub target: Option<i64>,
    /// true = 目标是未读分隔线（顶部对齐并额外让出页头带）。
    pub target_unread: bool,
    pub initial_pending: bool,
    /// 本帧前刚合并过一页历史：补页只是窗口变长，不能当实时新消息播入场 / 删除动效。
    pub history_page_merged: bool,
    /// 首屏阅读位置存在（initial_pending && initial_position.is_some()）。
    pub initial_position_present: bool,
    /// 首屏阅读位置偏移（仅当它就是要定位的那条消息时）。
    pub initial_position_offset: Option<f32>,
    /// 本帧画首屏骨架（只有真正等不到本地缓存、且尚无消息可显示时为真）。
    pub show_skeleton: bool,
    /// 骨架淡入状态 key：按会话 / 本次打开时刻分桶，快速切会话不沿用上一会话的淡入进度。
    pub skeleton_fade_key: u64,
    pub preview_skeleton: bool,
    pub force_bottom: bool,
    pub stick_to_bottom: bool,
    /// 上一帧消息列表的滚动偏移（App 每帧写回 `message_detail.scroll_offset`）。
    ///
    /// 布局前的锚点补偿要在构造 `ScrollArea` **之前**决定本帧偏移，那时还拿不到
    /// egui 的滚动 state，只能用上一帧的值。`None` = 还没有上一帧（不覆盖偏移）。
    pub scroll_offset: Option<f32>,
    /// 摘要刚展开 / 收起时要钉在原屏幕位置的那一行：(消息 id, 期望 top)。
    pub summary_hold: Option<(i64, f32)>,
    /// 上一帧量到的顶部浮层高（页头 + 顶部话题栏 + 置顶卡）。
    pub top_inset: f32,
    pub tag_left: bool,
    pub tag_top: bool,
    pub tag_bottom: bool,
    pub messages_loaded: bool,
    pub has_more: bool,
    pub pending: bool,
    pub has_more_newer: bool,
    /// TDLib 未读数（滚动到底按钮上的角标）。
    pub unread_total: usize,
    // 输入条 / 成员底栏
    pub input_context: &'a InputContext<'a>,
    pub show_ai_switch: bool,
    pub ai_mode: bool,
    /// AI 输入框实际高度（AI 模式输入区预留高度用）。
    pub ai_composer_height: f32,
    /// AI 活动条预留高度。
    pub ai_strip_height: f32,
    /// AI 活动条数据（None = 本帧不画）。
    pub ai_strip: Option<AiStripData<'a>>,
    /// AI 输入框数据（None = 本帧不画）。
    pub ai_input: Option<AiComposerData>,
    /// 成员底栏数据（显示时顶掉输入条）。
    pub membership: Option<&'a BarData>,
    /// 频道私信未选话题：输入条位置显示提示。
    pub dm_blocked: bool,
    /// 秘密聊天加密状态条（Pending / Closed）：有值时输入条位置画这段文案，
    /// 且不画输入条。
    pub secret_notice: Option<&'a str>,
    // 置顶卡
    pub pinned: Option<&'a PinnedBarData<'a>>,
    pub pinned_count: usize,
    /// 顶部音乐入口（None = 不画；消息区固定 Bare 形态）。
    pub music: Option<MusicEntryData>,
    /// 「全部翻译」栏（None = 不画）。
    pub translate: Option<ChatTranslateBarData<'a>>,
    /// 上一帧置顶卡矩形（挡住卡片下面的消息点击）。
    pub previous_top_card: Option<Rect>,
    /// 陌生人会话顶部的账号信息卡与「添加联系人 / 屏蔽用户」操作栏（None = 不画）。
    pub stranger: Option<&'a message::stranger::StrangerViewData>,
    /// 会话顶栏「更多」菜单的判定状态（类型 / 静音 / 权限 / 未读…）。
    ///
    /// App 在 app/ui_messages.rs 里从 ChatItem + MembershipStore + UserInfo 拼好传进来；
    /// 菜单条目与显示条件在 message::header_menu::header_menu_entries。
    pub chat_menu: header_menu::ChatMenuState,
}

/// 消息区的本地 UI 状态（App 把现有 UI 状态字段借进来；不新增 App 字段）。
pub struct MessageViewUi<'a> {
    /// 消息行虚拟化行高缓存。
    pub rows: &'a mut RowWindow,
    /// 跳转 / 未读分隔 / 滚动到底按钮状态。
    pub jump: &'a mut JumpState,
    /// 消息搜索条状态。
    pub search: &'a mut SearchUiState,
    /// 输入条草稿。
    pub draft: &'a mut String,
    /// 右侧话题侧边栏是否展开（header 开关 / Esc / 关闭钮都在组件内翻转）。
    pub sidebar_open: &'a mut bool,
    /// 音乐播放器状态（顶部音乐入口用；None = 本帧没有播放器）。
    pub music: Option<&'a mut MusicPlayerState>,
    /// AI 活动条状态。
    pub ai_strip: &'a mut AiStripState,
    /// AI 输入框状态。
    pub ai_input: &'a mut AiInputState,
    /// 输入区「发送身份」选择器状态（是否展开）。
    pub sender_picker: &'a mut crate::ui::pages::message::sender_picker::SenderPickerState,
}

/// 消息区动作：组件唯一的输出方式（业务由 App 分发）。
#[derive(Clone, Debug, PartialEq)]
pub enum MessageViewAction {
    /// 返回：先退出话题详情，再离开会话（App 决定）。
    Back,
    /// 打开当前会话资料页。
    OpenProfile,
    /// 选中话题（None = 全部话题）。
    SelectTopic(Option<TopicId>),
    /// 话题列表补页。
    LoadMoreTopics,
    /// 切换话题栏位置（左 -> 底 -> 顶）。
    CycleTopicPlacement,
    /// 消息搜索动作（防抖 / 请求 / 跳转 / 关闭）。
    Search(SearchAction),
    /// 置顶栏动作。
    Pinned(PinnedAction),
    /// 陌生人操作栏：添加联系人 / 屏蔽用户 / 关闭。
    Stranger(message::stranger::StrangerAction),
    /// 多选操作栏：退出多选 / 复制 / 转发 / 删除。
    Selection(message::actions::MessageAction),
}

/// 消息滚动的几何输出（业务滚动状态由 App 更新）。
#[derive(Clone, Copy, Debug)]
pub struct MessageScrollOutcome {
    pub offset: f32,
    pub max_scroll: f32,
    pub content_height: f32,
    pub viewport_height: f32,
    pub inner_rect: Rect,
    pub target_rect: Option<Rect>,
    pub request_older: bool,
    pub at_bottom: bool,
    pub visible_anchor: Option<(i64, f32)>,
    /// 本帧真正落在视口（滚动区里、输入条上方那一块）内的消息里最大的 id。
    ///
    /// 已读上报只能用它：`message_rects` 里还有上下各 400pt 的预绘行、跳转定位
    /// 多画的行、`full_frames` 兜底时的整段历史——都被「画」了但用户没看到。
    pub visible_max_id: Option<i64>,
    /// 同一可见区里最小的消息 id；配合 `visible_max_id` 上报全部可见消息，
    /// 让隐藏在最大值之前的未读 @ / 回应也按 TDLib 语义即时清除。
    pub visible_min_id: Option<i64>,
    pub scroll_to_bottom_clicked: bool,
    /// 缓动途中用户用滚轮 / 拖动 / 滚动条接管了位置。
    pub scroll_interrupted: bool,
}

impl Default for MessageScrollOutcome {
    fn default() -> Self {
        Self {
            offset: 0.0,
            max_scroll: 0.0,
            content_height: 0.0,
            viewport_height: 0.0,
            inner_rect: Rect::from_min_size(Pos2::ZERO, Vec2::ZERO),
            target_rect: None,
            request_older: false,
            at_bottom: false,
            visible_anchor: None,
            visible_max_id: None,
            visible_min_id: None,
            scroll_to_bottom_clicked: false,
            scroll_interrupted: false,
        }
    }
}

/// 一帧的绘制结果。
#[derive(Default)]
pub struct MessageViewOutput {
    /// 本帧产生的动作；App 逐个分发。
    pub actions: Vec<MessageViewAction>,
    /// 消息滚动几何。
    pub scroll: MessageScrollOutcome,
    /// 输入条交互结果（App 负责草稿 / 附件 / 发送 / 表情等业务）。
    pub input: InputOutcome,
    /// 成员底栏动作（App 负责加入 / 静音 / 私信）。
    pub membership: Option<BarAction>,
    /// 音乐入口产生的事件（App 调 handle_music_player_event）。
    pub music_events: Vec<MusicPlayerEvent>,
    /// 「全部翻译」栏动作（App 交给已有业务方法）。
    pub translate_actions: Vec<ChatTranslateEntryAction>,
    /// AI 活动条动作（App 交给已有业务方法）。
    pub ai_strip_actions: Vec<AiStripAction>,
    /// AI 输入框请求（App 交给已有业务方法）。
    pub ai_composer_requests: Vec<AiComposerRequest>,
    /// 本帧置顶卡矩形。
    pub top_card_rect: Option<Rect>,
    /// 本帧是否走完了置顶卡分支（决定 App 是否覆盖 top_card_rect / top_inset）。
    pub top_card_measured: bool,
    /// 下一帧消息内容的顶部留白（仅在 top_card_measured 时有效）。
    pub top_inset: f32,
    /// 页头带实际高度（含上下留白）。
    pub header_band_height: f32,
    /// @ 提及选择器的锚点（scroll_rect 右下角减去输入区高度）；App 用它画选择器。
    pub composer_anchor: Option<Pos2>,
    /// 输入选择器可用的横向宽度（= 消息区 pane 宽），决定响应式列数。
    pub pane_width: f32,
    /// 输入区总高（= 输入条 + 底部话题栏）。
    pub bottom_inset: f32,
    /// 本帧是否提前结束（返回 / 话题栏点击）。
    pub early_exit: bool,
}

fn mention_base(pane: Rect, bottom_inset: f32) -> Pos2 {
    egui::pos2(pane.right(), pane.bottom() - bottom_inset)
}

/// 画整块消息区：消息列表 -> 页头 -> 话题栏 -> 搜索 -> 置顶卡 -> 输入条 -> 侧边栏。
///
/// hooks 用来把音乐入口 / 全部翻译栏 / AI 活动条 / AI 输入框这几个别的区域的绘制块
/// 插回原来的位置（同一帧、同一 Ui），以及把消息行右键交回 App。
pub fn show(
    ui: &mut Ui,
    state: &mut MessageViewUi<'_>,
    data: &MessageViewData<'_>,
    hooks: &mut dyn FnMut(&mut Ui, MessageViewHookSlot<'_>),
) -> MessageViewOutput {
    let mut actions: Vec<MessageViewAction> = Vec::new();
    // 会话内搜索生效期间，正文里的命中词也要标同一份高亮（滚到消息处就能定位）。
    // 每帧按当前提交的查询重设；关闭搜索 / 清空查询即撤掉。
    let chat_highlight = (state.search.open && !state.search.submitted_query.is_empty())
        .then_some(state.search.submitted_query.as_str());
    search::set_chat_highlight(ui.ctx(), chat_highlight);
    // 文本选区按会话隔离：切会话时消息 id 会复用，旧选区必须丢弃。
    message::text_selection::set_chat(ui.ctx(), data.chat_id);
    // 引用入口（V1）：Saved / Secret 会话不允许引用，触控工具条也不画这一项。
    message::text_selection::set_quote_allowed(
        ui.ctx(),
        !matches!(data.kind, ChatKind::Saved | ChatKind::Secret),
    );
    // 顶栏「更多」菜单：先登记本帧的判定状态（切会话时自动收起上一份菜单），
    // 面板本身在页头分支之后 show 一次（同帧出面板，动作走 actions）。
    header_menu::set_state(ui.ctx(), data.chat_menu);
    // 四块组件产出的动作：本帧末尾随 MessageViewOutput 交回 App。
    let mut music_events: Vec<MusicPlayerEvent> = Vec::new();
    let mut translate_actions: Vec<ChatTranslateEntryAction> = Vec::new();
    let mut ai_strip_actions: Vec<AiStripAction> = Vec::new();
    let mut ai_composer_requests: Vec<AiComposerRequest> = Vec::new();
    let pane = data.pane;
    // 输入区总高：AI 输入框 / 成员底栏 / 私信提示 / 秘密聊天状态条都顶掉普通输入条。
    // 多选时同样占据这一整块：操作栏替换输入条，消息区按同一高度留白与计算已读视口。
    let selecting = data.selection.is_some();
    let footer_notice = data.secret_notice.is_some();
    let bar_height = if selecting {
        message::actions::SELECTION_BAR_HEIGHT
    } else if data.dm_blocked || footer_notice {
        88.0
    } else if data.membership.is_some() {
        membership_bar::BAR_HEIGHT
    } else if data.ai_mode {
        // 只留「活动条 + 输入卡实际内容 + 底部 8pt」：ai_composer_height 里的
        // 上下 20pt 外边距在 AI 卡这里由本函数自己给，重复算会多出一截空白。
        let composer_content = (data.ai_composer_height - 20.0).max(60.0);
        data.ai_strip_height + composer_content + 8.0
    } else {
        input::height_for_context(ui, state.draft, data.show_ai_switch, data.input_context)
    };
    // 底部话题胶囊栏占 40pt（画在消息列表与输入条之间）。
    let tag_bottom_h = if !selecting && data.tag_bottom {
        40.0
    } else {
        0.0
    };
    // Android 透明手势条 / 导航栏：消息仍铺到屏幕底边，输入条浮在安全区上方；
    // 键盘 / 表情抽屉已经把整个页面抬起时 bottom_safe 为 0（不重复留白）。
    let bottom_safe = crate::ui::bottom_safe_inset(ui.ctx(), pane.bottom());
    let bottom_inset = bar_height + tag_bottom_h + bottom_safe;
    crate::ui::components::toast::set_bottom_chrome(
        ui.ctx(),
        egui::Rect::from_min_max(
            egui::pos2(pane.left(), pane.bottom() - bottom_inset),
            pane.max,
        ),
    );
    // 消息容器铺满整页：页头 / 置顶卡 / 输入条浮在上面，消息从它们背后滚过。
    let scroll_rect = pane;
    let scroll_height = scroll_rect.height().max(80.0);
    let scroll_height = if scroll_height.is_finite() {
        scroll_height
    } else {
        80.0
    };

    // 消息滚动列表
    let rows = &mut *state.rows;
    let mut messages_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(scroll_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let mut target_rect = None;
    let mut request_older = false;
    let mut context_request: Option<(i64, Rect, Pos2)> = None;
    let mut select_album_request: Option<Vec<i64>> = None;
    // 布局前准备：行结构 / 行高 + 「锚点行留在原位要让本帧偏移增加多少」。
    // 必须在构造 ScrollArea **之前**算：`vertical_scroll_offset` 在 `begin()` 里就
    // 写进 state，本帧布局直接按新偏移进行；`scroll_with_delta` 要等内容布局完才
    // 生效，上翻补页会先整段错位一帧、下一帧再跳回来（「整段列表跳动」）。
    // 程序化滚动的缓动状态：目标消息画出后 `data.target` 已经被清掉，后续帧靠
    // `scroll_motion` 继续驱动；目标失效 / 被置底接管 / 用户滚走时立即取消。
    if let Some(motion) = state.jump.scroll_motion {
        let stale = match motion.goal {
            ScrollGoal::Message(id) => {
                data.target.is_some_and(|target| target != id)
                    || (data.force_bottom && data.target.is_none())
            }
            ScrollGoal::Bottom => !data.force_bottom || data.target.is_some(),
        };
        if stale {
            state.jump.scroll_motion = None;
        }
    }
    if !data.force_bottom {
        state.jump.bottom_scroll_settled = false;
    }
    let now = ui.input(|input| input.time);
    let motion_at_start = state.jump.scroll_motion;
    let motion_active = motion_at_start.is_some();
    let motion_focus = motion_at_start.and_then(|motion| match motion.goal {
        ScrollGoal::Message(id) => Some(id),
        ScrollGoal::Bottom => None,
    });
    // 缓动中的目标也要持续给出 focus：行高与绘制窗口要靠它画到目标行附近。
    let focus = data.measure_focus.or(motion_focus);
    // 「置底」在无目标时自己接管成缓动；落地过一次后不再重启（留给 force_bottom 收敛帧）。
    let bottom_anim_frame = match motion_at_start.map(|motion| motion.goal) {
        Some(ScrollGoal::Bottom) => true,
        Some(ScrollGoal::Message(_)) => false,
        None => {
            data.force_bottom
                && data.target.is_none()
                && data.measure_focus.is_none()
                && !data.initial_pending
                && !state.jump.bottom_scroll_settled
        }
    };
    let focused = data.stick_to_bottom
        || data.force_bottom
        || data.initial_pending
        || focus.is_some()
        // 跳转目标已经画出来（在上一帧的绘制结果里）就照常补偿；还没画出来（等补页）
        // 时先不补偿，等它进窗口再恢复正常锚定。
        || data.target.is_some_and(|id| rows.message_rect(id).is_none());
    // 首屏隐藏布局、一键到底、跳转定位期间不做出现 / 删除动效：这些帧列表会整窗
    // 换切片，逐条播放动画只会把「换窗」误当成消息被删 / 新到。
    let animate_messages = !data.history_page_merged
        && !data.initial_pending
        && !data.force_bottom
        && focus.is_none()
        && data.target.is_none();
    // 行前面的「内容前缀」：顶部浮层留白 + 历史 sentinel（34pt，翻到会话开头 /
    // 没有更多时整块消失，见 jump::history_sentinel）。它们和行位一样属于内容坐标：
    // 高度变化同样会让整段消息位移，`prepare` 会把变化量并进本帧偏移补偿。
    // 首屏隐藏布局期间也保留 sentinel 的占位，并让内容真正分配它：否则揭示时
    // 它突然从 0 长到 34pt，会把已经定位好的目标行整体往下推一次。
    let sentinel_inset = if data.has_more || data.pending {
        jump::HISTORY_SENTINEL_HEIGHT
    } else {
        0.0
    };
    // 账号信息卡属于消息区顶部内容（随列表滚走，不再悬浮在页头下方）：
    // 量高必须与滚动区里实际绘制用同一容器宽度，才能把它的高度准确计入前缀，
    // 锚点补偿 / 切片跳转才不会把卡片当成消息行而错位。
    let stranger_outer_w = (messages_ui.available_width()
        - (message::LIST_PAD_X + if data.tag_left { 80.0 } else { 0.0 })
        - message::LIST_PAD_X)
        .max(1.0);
    let stranger_inset = data
        .stranger
        .and_then(|stranger| stranger.account.as_ref())
        .map(|account| message::stranger::account_height(&messages_ui, account, stranger_outer_w))
        .unwrap_or(0.0);
    let prefix_inset = data.top_inset + stranger_inset + sentinel_inset;
    let shift = rows.prepare(
        ui.ctx(),
        data.chat_id,
        data.messages,
        data.opts,
        data.unread,
        focused,
        prefix_inset,
        data.scroll_offset,
        animate_messages,
        data.stick_to_bottom,
    );
    if shift.abs() > 0.5 && std::env::var_os("TD_DEBUG_MSG").is_some() {
        eprintln!(
            "[scroll] shift={shift:.1} prev_offset={:?} focused={focused} force_bottom={} initial_pending={} animate={animate_messages} msgs={}",
            data.scroll_offset,
            data.force_bottom,
            data.initial_pending,
            data.messages.len(),
        );
    }
    // 触控竖向手势由消息滚动区仲裁：起点落在正文 / 媒体 / 横向滚动块上都先归列表，
    // 避免上一帧的子控件拖拽层（尤其是文本选择）抢走按下帧。
    let scroll_salt = ("chat-messages", data.account_id, data.chat_id);
    // 搜索条 / 结果卡片悬浮在消息之上（同层，画在滚动区之后）：指针落在它们上面时，
    // 消息列表这一帧既不吃滚轮也不接管拖拽，否则在结果里滚动会带着背后的消息一起动。
    // 矩形取上一帧画出来的那份（浮层本帧要等消息区画完才轮到）。
    // 结果卡片收起时只有搜索条还在，所以收起时整个浮层都不算（别拿上一帧的卡片矩形
    // 挡住消息区滚轮）。
    let search_overlay = state.search.overlay_rect;
    let overlay_hovered = search_overlay.is_some_and(|rect| {
        // 收起态只有搜索条本身还在；按条高截一下，别拿上一帧的整块矩形。
        let active = if state.search.results_collapsed {
            rect.intersect(egui::Rect::from_min_max(
                pane.min,
                egui::pos2(pane.max.x, pane.top() + 48.0),
            ))
        } else {
            rect
        };
        ui.ctx()
            .input(|input| input.pointer.interact_pos())
            .is_some_and(|pos| active.contains(pos))
    });
    let mut area = crate::ui::components::touch_scroll::vertical(scroll_salt)
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Always,
            mouse_wheel: !overlay_hovered,
            ..Default::default()
        })
        // 跳转 / 置底的缓动由 `scroll_motion` 自己驱动（距离自适应 + ease-in-out），
        // 这里关掉 egui 内置动画；缓动期间同时关掉 stick_to_bottom，免得贴底把视口拽走。
        .animated(!data.initial_pending && !data.force_bottom && focus.is_none())
        .auto_shrink([false, false])
        .max_height(scroll_height)
        .stick_to_bottom(data.stick_to_bottom && !motion_active);
    // 锚点补偿：本帧偏移 = 上一帧偏移 + shift。只在真的需要补、且不是贴底 / 跳转
    // 定位期间覆盖（那两种情况滚动位置由 egui 与 `scroll_to_rect` 决定）。
    if !focused && shift.abs() > 0.5 {
        if let Some(offset) = data.scroll_offset {
            area = area.vertical_scroll_offset((offset + shift).max(0.0));
        }
    }
    // 缓动帧自己决定本帧偏移（布局前生效，和上面的锚点补偿同一个入口）。
    let mut eased_offset = None;
    if let Some(motion) = motion_at_start {
        let (offset, _) = motion.sample(now);
        eased_offset = Some(offset);
        area = area.vertical_scroll_offset(offset);
        ui.ctx().request_repaint();
    }
    // 活动条浮在消息列表上面：在它区域里起手的手势不能再滚到底下的消息列表。
    let strip_area_captures = |pos: egui::Pos2| -> bool {
        if !data.ai_mode || data.ai_strip.is_none() {
            return false;
        }
        let band_bottom = pane.bottom() - bottom_safe;
        let band_top = band_bottom - bar_height - tag_bottom_h;
        let strip_bottom = band_top + data.ai_strip_height;
        let approval = data
            .ai_strip
            .as_ref()
            .map(|strip| strip.approval.is_some())
            .unwrap_or(false);
        let strip_top = (strip_bottom - state.ai_strip.full_height(approval)).max(pane.top());
        pos.y <= strip_bottom && pos.y >= strip_top
    };
    // 选区激活时，从选区正文 / 手柄 / 工具条起手的触摸归选区，不能让纵向滚动仲裁把拖动抢走。
    crate::ui::components::touch_scroll::prepare_excluding(&messages_ui, scroll_salt, |start| {
        search_overlay.is_some_and(|rect| rect.contains(start))
            || message::text_selection::captures_touch(ui.ctx(), start)
            || input::composer_touch::captures_touch(ui.ctx(), start)
            || strip_area_captures(start)
    });
    let scroll = area.show(&mut messages_ui, |ui| {
        if data.initial_pending || data.preview_skeleton {
            ui.set_invisible();
        }
        // 顶部浮层的留白随内容一起滚走：停在最顶上时首条消息在页头/置顶卡下方。
        ui.add_space(data.top_inset);
        // 消息容器本身没有左右内边距，但对话面板是一张 12pt 圆角卡片：内边距为 0 时
        // 左侧头像列和右对齐气泡会压到卡片边框上。这里与页头 / 置顶卡 / 输入条的
        // px-3（12）对齐；上下仍为 0，页头与输入条在正常流已经占位。
        egui::Frame::new()
            .inner_margin(egui::Margin {
                // 左侧话题 island 让位（ForumLeftWidth = 8 + 72 = 80）。
                left: (message::LIST_PAD_X + if data.tag_left { 80.0 } else { 0.0 }) as i8,
                right: message::LIST_PAD_X as i8,
                top: 0,
                // 末尾留白：贴底时最后一条气泡不贴着滚动裁剪区。
                bottom: message::LIST_PAD_BOTTOM as i8,
            })
            .show(ui, |ui| {
                // 账号信息卡是消息区最顶部（最旧端）的一块内容：跟着列表一起滚，
                // 滚到上方时被页头 / 置顶卡遮住，而不是固定在顶部浮层里。
                if let Some(account) = data.stranger.and_then(|stranger| stranger.account.as_ref())
                {
                    let _ = message::stranger::account_card(ui, account, stranger_outer_w);
                }
                let sentinel = jump::history_sentinel(ui, data.pending, data.has_more);
                if sentinel.request {
                    request_older = true;
                }
                // 空会话按会话类型分流：私密聊天不是「暂无消息」，而是「这里默认是加密的」，
                // 其它会话沿用聊天空态（文案 key 见 §7.2）。
                // 判定本身在 `empty_hint` 里（只读数据、可单测）。
                match empty_hint(
                    data.kind,
                    data.messages.is_empty(),
                    data.messages_loaded,
                    data.initial_pending,
                ) {
                    EmptyHint::None => {}
                    EmptyHint::SecretIntro => secret_chat_intro(ui, scroll_height),
                    EmptyHint::NoMessages => {
                        crate::ui::centered_hint(ui, crate::i18n::tr("NoMessages", "NoMessages"))
                    }
                }
                let highlight_painter = ui.painter().clone();
                rows.show(
                    ui,
                    data.chat_id,
                    data.messages,
                    data.opts,
                    data.unread,
                    focus,
                    data.selection,
                    // 首屏定位 / 一键到底 / 跳转等待期间滚动位置由 egui 决定：
                    // 这些帧的「视口顶部行」不是真实滚动位置，锚定校正必须跳过。
                    focused,
                    Some(&mut |id, rect, pos| {
                        if data.highlight == Some(id) {
                            highlight_painter.rect_stroke(
                                rect,
                                egui::CornerRadius::same(8),
                                egui::Stroke::new(2.0, theme::brand()),
                                egui::StrokeKind::Inside,
                            );
                        }
                        context_request = Some((id, rect, pos));
                    }),
                    Some(&mut |ids| select_album_request = Some(ids.to_vec())),
                );
            });
        // 摘要切换：把被点的那一行按原来的屏幕位置钉回去。贴底 / 内容高度夹紧
        // 都会让整段内容整体位移，这里用反向滚动补偿差值（下一帧生效）。
        if let Some((id, want_top)) = data.summary_hold {
            if let Some(rect) = rows.message_rect(id) {
                let delta = want_top - rect.top();
                if delta.abs() > 0.5 {
                    ui.scroll_with_delta(egui::vec2(0.0, delta));
                }
            }
        }
        // 底部浮层的留白随内容滚走：贴底时最后一条消息停在输入条上沿。
        ui.add_space(bottom_inset);
        target_rect = data.target.and_then(|id| rows.message_rect(id));
        if let Some(rect) = target_rect {
            let align = if data.initial_pending || data.target_unread {
                egui::Align::Min
            } else {
                egui::Align::Center
            };
            let shift = if data.target_unread {
                -76.0
            } else if data.initial_pending {
                data.initial_position_offset.unwrap_or(0.0)
            } else {
                0.0
            };
            let rect = if align == egui::Align::Min {
                // 未读定位要额外让到页头下面；阅读位置恢复的 offset 本身就是
                // 「消息相对视口顶部」的距离，已经包含留白语义，不能再减一次。
                let lift = if data.target_unread {
                    data.top_inset
                } else {
                    0.0
                };
                egui::Rect::from_min_size(
                    // egui adds item spacing around aligned scroll targets.
                    egui::pos2(
                        rect.left(),
                        rect.top() + shift + ui.spacing().item_spacing.y - lift,
                    ),
                    egui::vec2(1.0, 1.0),
                )
            } else {
                rect
            };
            ui.scroll_to_rect(rect, Some(align));
        } else if (data.force_bottom && !bottom_anim_frame)
            || (data.initial_pending && !data.initial_position_present)
        {
            ui.scroll_to_rect(ui.min_rect(), Some(egui::Align::BOTTOM));
        }
    });
    // 行右键 / 长按：回调在滚动区闭包里收集，闭包返回后再交给 App（同一个 Ui）。
    if let Some((message_id, rect, pos)) = context_request {
        if let Some(message) = data.messages.iter().find(|m| m.id == message_id) {
            hooks(
                ui,
                MessageViewHookSlot::RowContext(RowContext {
                    message_id,
                    message,
                    rect,
                    pos,
                }),
            );
        }
    }
    if let Some(ids) = select_album_request {
        hooks(ui, MessageViewHookSlot::SelectAlbum { ids });
    }

    let max_scroll = (scroll.content_size.y - scroll.inner_rect.height()).max(0.0);
    let mut offset = scroll.state.clamped_offset().y;
    let mut scroll_interrupted = false;
    // 先处理进入本帧前就在跑的缓动（定位 / 置底）。
    if let Some(motion) = motion_at_start {
        // 内容总高缩小时，偏移被夹到 max_scroll 属于正常；不能误判成用户打断。
        let expected = eased_offset.unwrap_or(offset).clamp(0.0, max_scroll);
        if (offset - expected).abs() > 1.0 {
            // 滚轮 / 触摸拖动 / 滚动条把偏移拿走了：立即停掉缓动，不和用户抢。
            state.jump.scroll_motion = None;
            scroll_interrupted = matches!(motion.goal, ScrollGoal::Bottom);
        } else {
            match motion.goal {
                ScrollGoal::Message(id) => {
                    if let Some(rect) = state.rows.message_rect(id) {
                        // 内容 / 行高可能在滚动途中才量准：按目标行当前屏幕位置修订落点，
                        // 保持它在视口中心，不改起点与进度。
                        let desired = (offset + rect.center().y - scroll.inner_rect.center().y)
                            .clamp(0.0, max_scroll);
                        let (_, finished) = motion.sample(now);
                        if finished {
                            if (desired - offset).abs() > 0.5 {
                                // 收尾帧才量准：再从当前偏移补一小段缓动，不能瞬移。
                                state.jump.scroll_motion =
                                    MessageScrollAnim::new(motion.goal, offset, desired, now);
                            } else {
                                state.jump.scroll_motion = None;
                            }
                        } else {
                            let mut adjusted = motion;
                            adjusted.motion.set_to(desired);
                            state.jump.scroll_motion = Some(adjusted);
                        }
                    } else if data.messages.iter().all(|message| message.id != id) {
                        // 目标已经不在窗口（被删 / 换了切片）：别追一个不存在的锚点。
                        state.jump.scroll_motion = None;
                    }
                }
                ScrollGoal::Bottom => {
                    let (_, finished) = motion.sample(now);
                    if finished {
                        if (max_scroll - offset).abs() > 0.5 {
                            // 内容总高在缓动中又变了：朝新底部再补一段缓动。
                            state.jump.scroll_motion =
                                MessageScrollAnim::new(motion.goal, offset, max_scroll, now);
                        } else {
                            state.jump.scroll_motion = None;
                            state.jump.bottom_scroll_settled = true;
                        }
                    } else {
                        let mut adjusted = motion;
                        adjusted.motion.set_to(max_scroll);
                        state.jump.scroll_motion = Some(adjusted);
                    }
                }
            }
        }
    } else if bottom_anim_frame && data.force_bottom {
        // 置底第一帧：先按当前偏移布局拿到真实 max_scroll，再决定是否起缓动。
        if (max_scroll - offset).abs() > 0.5 {
            state.jump.scroll_motion =
                MessageScrollAnim::new(ScrollGoal::Bottom, offset, max_scroll, now);
        } else {
            state.jump.bottom_scroll_settled = true;
        }
    }
    // 目标已经画出来：清掉待跳转，开始短暂高亮（未读分隔不触发高亮）；
    // 显式跳转（非首屏恢复 / 非未读定位）改为缓动过去，不再一帧瞬移。
    if target_rect.is_some() {
        if data.target_unread {
            // 未读定位要顶部对齐，保持瞬时落位（首屏不播长滚动）。
        } else if let Some(id) = data.target {
            state.jump.target_visible(id);
            if !data.initial_pending && motion_at_start.is_none() {
                let from = data.scroll_offset.unwrap_or(0.0).clamp(0.0, max_scroll);
                if (offset - from).abs() > 0.5 {
                    if let Some(anim) =
                        MessageScrollAnim::new(ScrollGoal::Message(id), from, offset, now)
                    {
                        state.jump.scroll_motion = Some(anim);
                        offset = from;
                    }
                }
            }
        }
    }
    // 跟随末尾时关闭滚动锚定，交给 egui 的 stick_to_bottom（跳转 / 未读定位期间也不锚定）。
    let mut at_bottom = (offset >= max_scroll - 24.0
        && !data.has_more_newer
        && !(data.initial_pending && data.initial_position_present))
        || data.force_bottom;
    if target_rect.is_some() && data.target_unread {
        at_bottom = false;
    }
    // 跳转中（含起步帧）不算贴底：避免贴底锚定把视口又拽回去。
    if state
        .jump
        .scroll_motion
        .is_some_and(|motion| matches!(motion.goal, ScrollGoal::Message(_)))
    {
        at_bottom = false;
    }
    let visible_anchor = state.rows.visible_anchor();
    // 可见区不含底部输入条：输入条是不透明浮层，压住的消息用户看不到，
    // 不能算「已读」（见 message::window::RowWindow::highest_visible_id）。
    let viewport = egui::Rect::from_min_max(
        scroll.inner_rect.min,
        egui::pos2(
            scroll.inner_rect.right(),
            scroll.inner_rect.bottom() - bottom_inset,
        ),
    );
    let visible_bounds = state.rows.visible_bounds(viewport);
    let visible_max_id = visible_bounds.map(|(_, max)| max);
    let visible_min_id = visible_bounds.map(|(min, _)| min);
    let mut scroll_out = MessageScrollOutcome {
        offset,
        max_scroll,
        content_height: scroll.content_size.y,
        viewport_height: scroll.inner_rect.height(),
        inner_rect: scroll.inner_rect,
        target_rect,
        request_older,
        at_bottom,
        visible_anchor,
        visible_max_id,
        visible_min_id,
        scroll_to_bottom_clicked: false,
        scroll_interrupted,
    };
    if data.show_skeleton {
        ui.ctx()
            .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
        message::skeleton::paint(
            ui,
            scroll.inner_rect,
            data.opts.show_sender_name,
            data.skeleton_fade_key,
        );
    }
    let metrics = ScrollMetrics::from_values(
        offset,
        max_scroll,
        scroll.inner_rect.height(),
        scroll.content_size.y,
    );
    // 气泡数量直接用 TDLib 的 unread_count（真实值），贴底且没有更多新消息时为 0。
    let unread_count = if at_bottom && !data.has_more_newer {
        0
    } else {
        data.unread_total
    };
    // 滚动到底按钮贴在输入条上沿（viewport 已经在上面按同一几何算过）。
    if jump::scroll_to_bottom_button(
        ui,
        viewport,
        &mut state.jump.scroll_button,
        metrics,
        unread_count,
    ) {
        scroll_out.scroll_to_bottom_clicked = true;
        scroll_out.at_bottom = true;
        state.jump.clear_unread();
    }
    state.jump.tick();

    // 页头所在 64pt（Android 竖屏另加状态栏留白）是浮层带：带内空白处挡掉消息点击
    // （浮层下能看到气泡，但不该点中）。
    let header_band = egui::Rect::from_min_max(
        pane.min,
        egui::pos2(
            pane.right(),
            pane.top() + header::BAND_H + crate::ui::top_safe_inset(ui.ctx()),
        ),
    );
    // 消息页顶部栏：与对话列表页头同样的整片渐变毛玻璃 —— 从屏幕顶边 / 状态栏
    // （coverage 1，最糊）连续淡到页头带下沿 + 渐隐尾（coverage 0），消息从状态栏和
    // 页头胶囊后面滚过时是「糊着淡出」；页头胶囊自身的 frost 再画在它上面。
    let top_glass = egui::Rect::from_min_max(
        egui::pos2(pane.left(), pane.top()),
        egui::pos2(
            pane.right(),
            (header_band.bottom() + TOP_BLUR_FADE).min(pane.bottom()),
        ),
    );
    let _ = gradient_blur(
        ui,
        top_glass,
        1.0,
        0.0,
        crate::ui::card_top_corners(ui.ctx()),
        theme::message_top_glass_tint(),
    );
    let _ = crate::ui::components::touch::block_rect(
        ui,
        header_band,
        ui.scope_id().with("chat_header_band_block"),
    );
    let info = HeaderInfo {
        title: data.title,
        subtitle: data.subtitle,
        connection: data.connection,
        accent: data.accent,
        online: data.online,
        deleted: data.deleted,
        kind: data.kind,
        avatar_radius: data.avatar_radius,
        photo: data.photo,
        topic_avatar: data.topic_avatar,
        // 左侧话题栏是消息区里的 island，页头不缩进。
        left_inset: 0.0,
        // 三种位置由话题栏内部的 ModeButton 切换；页头只留 sidebar 布局的侧栏开关。
        topic_button: data.topic_button,
        topic_button_active: *state.sidebar_open,
        thread: false,
    };
    // 顶部栈（页头 / 话题栏 / 搜索条 / 置顶卡）之间不留 egui 默认 8pt 行间距：
    // 每一块自己的留白已经表达了间距，再叠一层会让「页头 ↔ 置顶卡」看起来比数值大。
    // 画完顶部栈立刻恢复，别影响后续按流布局的控件。
    let top_stack_spacing = ui.spacing().item_spacing;
    ui.spacing_mut().item_spacing.y = 0.0;
    let header_action = header::header(ui, &info);
    // 页头实际高度（含上下留白）：下一帧消息内容的顶部留白按它算。
    let header_band_h = (ui.available_rect_before_wrap().top() - pane.top()).max(0.0);
    let base_mention = mention_base(pane, bottom_inset);
    match header_action {
        HeaderAction::Back => {
            // 话题详情：第一次返回先回会话的「全部消息」，再返回才离开会话。
            actions.push(MessageViewAction::Back);
            ui.spacing_mut().item_spacing = top_stack_spacing;
            return MessageViewOutput {
                actions,
                scroll: scroll_out,
                header_band_height: header_band_h,
                composer_anchor: Some(base_mention),
                pane_width: pane.width(),
                bottom_inset,
                early_exit: true,
                ..MessageViewOutput::default()
            };
        }
        HeaderAction::Topics => {
            // sidebar 布局：开关右侧话题侧边栏（tag 布局的切换钮在话题栏 island 顶部）。
            *state.sidebar_open = !*state.sidebar_open;
        }
        HeaderAction::More(anchor) => {
            // 「更多」= 弹会话操作菜单
            // 不再跳资料页：菜单条目按会话类型 / 权限 / 状态动态生成（见 header_menu）。
            // 这里不能早退：菜单只是浮在页面上，下面的消息列表 / 输入条还得照常画。
            // 早退会让点击「更多」的那一帧整块消息区缺画，下一帧菜单动画才把它带回来，
            // 看起来就是打开菜单时下方 UI 闪了一下。菜单在下方 ChatHeaderMenu.show 同帧绘制。
            if let Some(chat_menu_state) = header_menu::state(ui.ctx()) {
                ChatHeaderMenu.toggle(ui.ctx(), &chat_menu_state, anchor);
            }
        }
        HeaderAction::Profile => {
            actions.push(MessageViewAction::OpenProfile);
            ui.spacing_mut().item_spacing = top_stack_spacing;
            return MessageViewOutput {
                actions,
                scroll: scroll_out,
                header_band_height: header_band_h,
                composer_anchor: Some(base_mention),
                pane_width: pane.width(),
                bottom_inset,
                early_exit: true,
                ..MessageViewOutput::default()
            };
        }
        HeaderAction::Search => {
            if state.search.open {
                // 结果列表被「点空白」收起后，再点搜索图标是重新展开列表；
                // 列表开着时点它才是关闭搜索。
                if state.search.results_collapsed {
                    state.search.expand_results();
                } else {
                    state.search.close();
                }
            } else {
                state.search.open(Some(data.chat_id));
            }
        }
        HeaderAction::None => {}
    }

    // 顶栏「更多」菜单：本帧渲染面板；被点的条目进 ctx 队列，由 App 统一分发
    // （会话页与线程页共用一条链路，见 src/app/ui_messages.rs）。
    ChatHeaderMenu.show(ui.ctx());

    // 顶部话题栏：页头下面一条 32pt island
    // 左侧 40pt 是切换按钮，其余是标签；消息区不留左内边距。
    if data.tag_top {
        let top = ui.available_rect_before_wrap().top();
        let left = ui.max_rect().left() + 8.0;
        let right = ui.max_rect().right() - 8.0;
        let band = egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, top + 40.0));
        ui.allocate_rect(band, Sense::hover());
        // 话题栏浮在消息列表之上：整条 (含圆角外沿) 必须先挡住点击 / 拖动，
        // 再由话题栏自己的按钮和标签压在屏障之上。
        let _ = crate::ui::components::touch::block_rect(
            ui,
            band,
            ui.scope_id().with("chat_topic_top_block"),
        );
        let island =
            egui::Rect::from_min_max(egui::pos2(left, top + 4.0), egui::pos2(right, top + 36.0));
        match topic_rail(ui, island, false, data) {
            RailOutcome::None => {}
            RailOutcome::Cycle => actions.push(MessageViewAction::CycleTopicPlacement),
            RailOutcome::Bar(action) => {
                actions.push(map_topic_bar(action));
                ui.spacing_mut().item_spacing = top_stack_spacing;
                return MessageViewOutput {
                    actions,
                    scroll: scroll_out,
                    header_band_height: header_band_h,
                    composer_anchor: Some(base_mention),
                    pane_width: pane.width(),
                    bottom_inset,
                    music_events,
                    translate_actions,
                    ai_strip_actions,
                    ai_composer_requests,
                    early_exit: true,
                    ..MessageViewOutput::default()
                };
            }
        }
    }

    // 消息搜索条 + 结果列表（搜索请求 / 防抖由 App 分发动作后处理）。
    let search_action = search::bar(
        ui,
        &mut *state.search,
        search::BarOptions {
            can_filter_member: matches!(data.kind, ChatKind::Group),
            can_jump_date: true,
        },
    );
    if search_action != SearchAction::None {
        actions.push(MessageViewAction::Search(search_action));
    }
    if state.search.open && !state.search.results_collapsed {
        let result_action =
            search::results(ui, &mut *state.search, search::panel_height(pane.height()));
        if result_action != SearchAction::None {
            actions.push(MessageViewAction::Search(result_action));
        }
    }

    // 置顶卡（置顶 / 音乐 / 全部翻译共用一张顶部玻璃卡）
    let messages_row_top = ui.available_rect_before_wrap().top();
    // 上一帧的置顶卡矩形：半透明卡片下能看到气泡，但点击应落在卡片上。
    if let Some(previous_card) = data.previous_top_card {
        if previous_card.width() > 1.0 {
            let _ = crate::ui::components::touch::block_rect(
                ui,
                previous_card,
                ui.scope_id().with("chat_top_card_block"),
            );
        }
    }
    let mut top_card_rect = None;
    let mut top_card_height = 0.0;
    // 走到这里说明本帧没有更早的提前返回：置顶卡矩形/顶部留白要按本帧结果覆盖。
    let top_card_measured = true;
    let stranger_actions = data.stranger.and_then(|stranger| stranger.actions);
    let has_top_content = data.pinned_count > 0 || data.music.is_some() || data.translate.is_some();
    if stranger_actions.is_some() || has_top_content {
        let mut frame = egui::Frame::new()
            // 置顶卡 / 输入条同款近白玻璃面：浅色提白去掉阴影透出的灰，消息仍可从背后滑过。
            .fill(theme::message_glass_surface())
            .corner_radius(egui::CornerRadius::same(12))
            .shadow(theme::glass_shadow())
            .inner_margin(0)
            .outer_margin(egui::Margin {
                left: if data.tag_left { 84 } else { 8 },
                right: 8,
                top: 0,
                bottom: 0,
            });
        // border-gray-200/50（深色按项目玻璃卡规则不描边）。
        if !theme::is_dark() {
            frame = frame.stroke(egui::Stroke::new(1.0, soft_divider()));
        }
        let card = frame.show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let mut action = PinnedAction::None;
            if let Some(stranger_actions) = stranger_actions {
                if let Some(stranger_action) = message::stranger::action_bar(ui, &stranger_actions)
                {
                    actions.push(MessageViewAction::Stranger(stranger_action));
                }
                if has_top_content {
                    let y = ui.cursor().top();
                    let rect = ui.max_rect();
                    ui.painter().line_segment(
                        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                        egui::Stroke::new(1.0, soft_divider()),
                    );
                }
            }
            if data.pinned_count > 0 {
                if let Some(pinned_data) = data.pinned {
                    action = pinned::pinned_bar_with_data(ui, pinned_data);
                }
            }
            if let Some(music_data) = data.music {
                if data.pinned_count > 0 {
                    let y = ui.cursor().top();
                    let rect = ui.max_rect();
                    ui.painter().line_segment(
                        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                        egui::Stroke::new(1.0, soft_divider()),
                    );
                }
                // 音乐入口直接贴在顶部卡里，不再叠一层 px-3；轨道与按钮和置顶行使用
                // 同一组左右内距，避免音乐卡片两侧比置顶栏多缩进 12pt。
                if let Some(player) = state.music.as_deref_mut() {
                    let out = music_player::entry(ui, player, &music_data);
                    music_events.extend(out.events);
                }
            }
            if let Some(translate_data) = data.translate.as_ref() {
                if data.pinned_count > 0 || data.music.is_some() {
                    let y = ui.cursor().top();
                    let rect = ui.max_rect();
                    ui.painter().line_segment(
                        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                        egui::Stroke::new(1.0, soft_divider()),
                    );
                }
                translate_actions.extend(chat_translate_bar::entry(ui, translate_data));
            }
            action
        });
        top_card_rect = Some(card.response.rect);
        top_card_height = card.response.rect.height();
        match card.inner {
            PinnedAction::None => {}
            action => actions.push(MessageViewAction::Pinned(action)),
        }
    }
    ui.spacing_mut().item_spacing = top_stack_spacing;
    // 顶部浮层栈（页头 + 顶部话题栏 + 置顶卡）：下一帧消息内容的顶部留白。
    // 账号信息卡不在这里——它在滚动内容里，见上方 `stranger_inset`。
    let top_inset = header_band_h + if data.tag_top { 40.0 } else { 0.0 } + top_card_height;

    // 左侧话题栏：只占消息行、浮在消息之上
    // 顶部 32pt 是切换按钮，下面滚动话题；输入条保持通栏。
    if data.tag_left {
        let island = egui::Rect::from_min_max(
            egui::pos2(scroll_rect.left() + 8.0, messages_row_top + 4.0),
            egui::pos2(
                scroll_rect.left() + 8.0 + crate::ui::components::topic_row::TAG_PANEL_WIDTH,
                scroll_rect.bottom() - bottom_inset - 8.0,
            ),
        );
        match topic_rail(ui, island, true, data) {
            RailOutcome::None => {}
            RailOutcome::Cycle => actions.push(MessageViewAction::CycleTopicPlacement),
            RailOutcome::Bar(action) => {
                actions.push(map_topic_bar(action));
                return MessageViewOutput {
                    actions,
                    scroll: scroll_out,
                    top_card_rect,
                    top_card_measured,
                    top_inset,
                    header_band_height: header_band_h,
                    composer_anchor: Some(base_mention),
                    pane_width: pane.width(),
                    bottom_inset,
                    music_events,
                    translate_actions,
                    ai_strip_actions,
                    ai_composer_requests,
                    early_exit: true,
                    ..MessageViewOutput::default()
                };
            }
        }
    }

    // 底部浮层带：输入条 / 底部话题栏 / 成员底栏 / AI 输入
    let mut input_outcome = InputOutcome::default();
    let mut membership_action = None;
    let mut band_exit = false;
    {
        let band_h = (bar_height + tag_bottom_h).max(1.0);
        // 输入条停在系统导航栏 / 手势条上方，导航栏后面继续透出消息与壁纸。
        let band_bottom = pane.bottom() - bottom_safe;
        let band = egui::Rect::from_min_max(
            egui::pos2(pane.left(), band_bottom - band_h),
            egui::pos2(pane.right(), band_bottom),
        );
        // 消息页底部栏 / 输入条带：镜像对话列表页头的渐变毛玻璃 —— 从输入带上方
        // BOTTOM_BLUR_FADE 处开始（coverage 0，清晰）向下渐强，到屏幕底部（含手势条 /
        // 导航栏后面）coverage 1 最糊；消息在输入胶囊后面滚过时同样「糊着淡出」。
        let bottom_glass = egui::Rect::from_min_max(
            egui::pos2(pane.left(), (band.top() - BOTTOM_BLUR_FADE).max(pane.top())),
            egui::pos2(pane.right(), pane.bottom()),
        );
        let _ = gradient_blur(
            ui,
            bottom_glass,
            0.0,
            1.0,
            egui::CornerRadius::ZERO,
            egui::Color32::TRANSPARENT,
        );
        let mut band_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(band)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        let _ = crate::ui::components::touch::block_rect(
            &band_ui,
            band,
            band_ui.scope_id().with("chat_bottom_band_block"),
        );
        let ui = &mut band_ui;
        // 底部话题栏：输入条上面一条 32pt island。
        if !selecting && data.tag_bottom {
            let top = ui.available_rect_before_wrap().top();
            let left = ui.max_rect().left() + 8.0;
            let right = ui.max_rect().right() - 8.0;
            ui.allocate_rect(
                egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, top + 40.0)),
                Sense::hover(),
            );
            let island = egui::Rect::from_min_max(
                egui::pos2(left, top + 4.0),
                egui::pos2(right, top + 36.0),
            );
            match topic_rail(ui, island, false, data) {
                RailOutcome::None => {}
                RailOutcome::Cycle => actions.push(MessageViewAction::CycleTopicPlacement),
                RailOutcome::Bar(action) => {
                    actions.push(map_topic_bar(action));
                    band_exit = true;
                }
            }
        }
        if !band_exit {
            if let Some(selection) = data.selection {
                if let Some(action) =
                    message::actions::selection_bar(ui, band, selection, data.messages)
                {
                    actions.push(MessageViewAction::Selection(action));
                }
                input_outcome = InputOutcome::default();
            } else {
                // 频道私信未选话题：输入条位置画提示。
                if data.dm_blocked {
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), 88.0),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            ui.add_space(32.0);
                            ui.label(
                                egui::RichText::new(crate::i18n::tr_owned(
                                    "own.common.select_a_direct_message_chat_to_reply",
                                ))
                                .size(14.0)
                                .color(theme::text_muted()),
                            );
                        },
                    );
                }
                // 秘密聊天 Pending / Closed：输入条位置显示官方状态文案（与 dm_blocked
                // 同一套画法），输入条整块不画 = 发不出去。
                if let Some(notice) = data.secret_notice {
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), 88.0),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            ui.add_space(32.0);
                            ui.label(
                                egui::RichText::new(notice)
                                    .size(14.0)
                                    .color(theme::text_muted()),
                            );
                        },
                    );
                }
                if data.ai_mode && data.membership.is_none() && !data.dm_blocked && !footer_notice {
                    if let Some(strip_data) = data.ai_strip.as_ref() {
                        // 展开的详细内容向上浮在消息区上，不占底部布局：
                        // 底部永远只按「收起头行 + 输入框」预留，消息和输入框不跳位置。
                        let approval = strip_data.approval.is_some();
                        let expanded = state.ai_strip.expanded;
                        // 固定 Id：band_ui 每帧重建，用 scope_id 会每帧变成新动画、永远停在 0。
                        let anim = ui.ctx().animate_bool_responsive(
                            egui::Id::unique("ai_strip_expand_anim"),
                            expanded,
                        );
                        if (0.0..1.0).contains(&anim) {
                            ui.ctx().request_repaint();
                        }
                        state.ai_strip.render_expanded = anim > 0.01;
                        let collapsed = state.ai_strip.collapsed_height(approval);
                        // 顶部边界：展开到顶部时不能爬到页头 / 置顶卡上面去。
                        let top_limit = (scroll_rect.top() + 4.0).max(pane.top() + 4.0);
                        let room = (band.top() - top_limit).max(collapsed);
                        let full = state.ai_strip.full_height(approval).clamp(collapsed, room);
                        let height = collapsed + (full - collapsed) * anim;
                        // 子 UI 给到整个可用高度（不裁剪布局），只把可见区域裁到动画高度：
                        // 否则 ScrollArea 会被容器高度二次限制，量到的自身高度永远只有收起那么高。
                        // 白色内容块和输入卡之间留一道缝：输入卡四角是圆的，
                        // 内容块贴死在圆角上会像「被切掉一块」。物理像素 → pt：
                        // 设备上 6pt 会放大成 ~18px，太宽，这里给 3pt。
                        // 白色内容块贴在这一块底部预留（收起条 32pt）之上，
                        // 输入卡从预留之下开始画，否则输入卡会顶进活动条的位置、
                        // 底下的统计行被顶上去，看起来「底部一大截空白」。
                        let strip_bottom = band.top() + data.ai_strip_height - 3.0;
                        // 折叠头行本身 32pt；上方再留 4pt 呼吸，白色块总高 = 高度 + 4。
                        let strip_top = (strip_bottom - height).max(top_limit);
                        let area = egui::Rect::from_min_max(
                            egui::pos2(band.left(), strip_top),
                            egui::pos2(band.right(), strip_bottom),
                        );
                        let clip = egui::Rect::from_min_max(
                            egui::pos2(band.left(), strip_top),
                            egui::pos2(band.right(), strip_bottom),
                        );
                        // 必须画在消息列表**上面**：消息 ScrollArea 在本块之后才排版，
                        // 用普通子 UI 会被消息盖住（展开后只剩一片空白）。
                        egui::Area::new(egui::Id::unique("ai_strip_overlay"))
                            .order(egui::Order::Foreground)
                            .interactable(true)
                            .fixed_pos(area.min)
                            .show(ui.ctx(), |area_ui| {
                                let mut strip_ui = area_ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(area)
                                        .layout(egui::Layout::bottom_up(egui::Align::Min)),
                                );
                                // 不能再和 area_ui.clip_rect() 相交：Area 的裁剪矩形来自上一帧
                                // 内容大小，收起态只有一条很窄的矩形，会让整条画不出来。
                                strip_ui.set_clip_rect(clip);
                                ai_strip_actions.extend(ai_activity_strip::entry(
                                    &mut strip_ui,
                                    &mut *state.ai_strip,
                                    strip_data,
                                ));
                            });
                    }
                }
                if let Some(bar) = data.membership {
                    membership_action = membership_bar::bar(ui, bar);
                }
                input_outcome = if data.dm_blocked || footer_notice {
                    // 提示条已画；输入条整块不画，草稿状态保持不变。
                    InputOutcome::default()
                } else if data.membership.is_some() {
                    // 底栏可见时输入条不画、也不处理输入（App 的草稿状态保持不变）。
                    InputOutcome::default()
                } else if data.ai_mode {
                    // AI 输入卡的外边距在容器这一层给（`px-3 py-2.5`），
                    // 组件只画卡片内部几何。四个值直接复用普通输入条的常量，两种输入框才对得齐；
                    // 上下 10 正好用掉 height_hint 预留的 COMPOSER_OUTER_V，卡片不会再顶到边上。
                    let band_rect = ui.available_rect_before_wrap();
                    // 输入卡保持自己的圆角与描边，从活动条的预留高度之下开始画；
                    // 若从 band.top 开始，活动条预留的 32pt 会被卡片吃进去，
                    // 底下的统计行被顶上去、下面留一大截空白。
                    let joined_top = false;
                    let strip_reserved = if data.ai_strip.is_some() {
                        data.ai_strip_height
                    } else {
                        0.0
                    };
                    let card_rect = egui::Rect::from_min_max(
                        egui::pos2(
                            band_rect.left() + input::OUTER_PAD_X,
                            band_rect.top() + strip_reserved,
                        ),
                        egui::pos2(
                            band_rect.right() - input::OUTER_PAD_X,
                            band_rect.bottom() - 8.0,
                        ),
                    );
                    let mut card_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(card_rect)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    if let Some(composer_data) = data.ai_input.as_ref() {
                        let mut composer_data = crate::ui::components::ai_input::AiComposerData {
                            config: composer_data.config.clone(),
                            context: composer_data.context,
                        };
                        composer_data.config.joined_top = joined_top;
                        ai_composer_requests =
                            ai_input::entry(&mut card_ui, &mut *state.ai_input, &composer_data);
                    }
                    ui.allocate_rect(card_rect, Sense::hover());
                    InputOutcome::default()
                } else {
                    input::bar_with_context(
                        ui,
                        &mut *state.draft,
                        data.show_ai_switch,
                        data.input_context,
                        state.sender_picker,
                    )
                };
            }
        }
    }
    if band_exit {
        message::text_selection::toolbar(ui, pane);
        return MessageViewOutput {
            actions,
            scroll: scroll_out,
            top_card_rect,
            top_card_measured,
            top_inset,
            header_band_height: header_band_h,
            composer_anchor: Some(base_mention),
            pane_width: pane.width(),
            bottom_inset,
            music_events,
            translate_actions,
            ai_strip_actions,
            ai_composer_requests,
            early_exit: true,
            ..MessageViewOutput::default()
        };
    }

    // 右侧话题侧边栏（sidebar 布局）：浮在消息区之上，点关闭 / Esc 收起。
    if data.topic_sidebar_layout && *state.sidebar_open {
        if let Some(action) = topic_sidebar(ui, data, state.sidebar_open) {
            actions.push(action);
        }
    }

    message::text_selection::toolbar(ui, pane);
    MessageViewOutput {
        actions,
        scroll: scroll_out,
        input: input_outcome,
        membership: membership_action,
        top_card_rect,
        top_card_measured,
        top_inset,
        header_band_height: header_band_h,
        composer_anchor: Some(base_mention),
        pane_width: pane.width(),
        bottom_inset,
        music_events,
        translate_actions,
        ai_strip_actions,
        ai_composer_requests,
        early_exit: false,
    }
}

/// 话题栏 island 的交互结果。
enum RailOutcome {
    None,
    /// 点了位置切换钮（App 持久化新位置）。
    Cycle,
    /// 点了话题标签 / 全部话题 / 需要补页。
    Bar(TopicBarAction),
}

// ── 空会话提示（按会话类型分流）─────────────────────────────────────

/// 空会话这一帧要画哪一种提示。
///
/// 私密聊天与普通聊天的空会话含义不同：前者是「默认加密、还没有内容」，后者才是
/// 「没有消息」。
/// `EmptyChatRoot` 排除了 secret chat），所以这段介绍是自有界面要素，
/// 但文案仍走 §7.1 的 tr / tr_owned，不在绘制里裸写。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EmptyHint {
    /// 不画：消息还在加载，或者已经有消息。
    None,
    /// 普通聊天：「暂无消息…」。
    NoMessages,
    /// 私密聊天：端到端加密介绍块。
    SecretIntro,
}

/// 空态分流判定（纯数据，便于单测）。
///
/// 三个门槛缺一不可：消息为空、历史已经加载过（否则是加载中）、不是首屏 pending
/// （首屏定位 / 阅读位置恢复期间列表本来就是空的，这时画空态会闪一下再被消息顶掉）。
fn empty_hint(
    kind: ChatKind,
    messages_empty: bool,
    loaded: bool,
    initial_pending: bool,
) -> EmptyHint {
    if !messages_empty || !loaded || initial_pending {
        return EmptyHint::None;
    }
    if matches!(kind, ChatKind::Secret) {
        EmptyHint::SecretIntro
    } else {
        EmptyHint::NoMessages
    }
}

// ── 私密聊天空会话介绍 ─────────────────────────────────────────────

/// 介绍块里锁图标的边长（与页头锁同源，见 message/header.rs 的 secret chat 分支）。
const SECRET_INTRO_ICON: f32 = 28.0;
/// 说明正文的宽度上限：再宽单行就过长，居中块也不像一段说明。
const SECRET_INTRO_TEXT_W: f32 = 420.0;
/// 正文行距（说明段落用 leading-relaxed 一档）。
const SECRET_INTRO_LINE_H: f32 = 1.4;

/// 私密聊天的空会话介绍：锁图标 + 标题 + 三行说明，居中排在消息区。
///
/// 只往内容流里排（`add_space` / `allocate_exact_size`），不用绝对定位：这段画在
/// 消息区的 ScrollArea 内容里，绝对定位不会撑出滚动高度，空列表时滚动区会按 0 高算。
///
/// 上留白不能用 `ui.available_height()`：纵向 ScrollArea 给内容 Ui 的高度是无穷大，
/// 乘个系数就成了无穷留白（整块内容被推出视口）。这里用调用方传进来的滚动视口高
/// （`scroll_height`，即对话面板高），取三成当留白 = 「垂直居中偏上」。
fn secret_chat_intro(ui: &mut Ui, viewport_h: f32) {
    let top_pad = if viewport_h.is_finite() {
        (viewport_h * 0.3).clamp(24.0, 240.0)
    } else {
        24.0
    };
    ui.add_space(top_pad);
    ui.vertical_centered(|ui| {
        let (lock, _) = ui.allocate_exact_size(Vec2::splat(SECRET_INTRO_ICON), Sense::hover());
        // 与资料页 / 会话列表的私密聊天锁统一为绿色（V8：同一语义同一颜色）。
        icons::paint(ui, Icon::Lock, lock, theme::ONLINE_GREEN);
        ui.add_space(12.0);
        ui.label(
            egui::RichText::new(crate::i18n::tr("SecretChat", "SecretChat"))
                .size(15.0)
                .color(theme::text_primary()),
        );
        ui.add_space(8.0);
        for (index, text) in [
            "own.secret_chat.e2e",
            "own.secret_chat.local",
            "own.secret_chat.manage",
        ]
        .into_iter()
        .enumerate()
        {
            if index > 0 {
                ui.add_space(4.0);
            }
            secret_intro_paragraph(ui, text);
        }
    });
}

/// 介绍块的一段正文：12.5pt、静音色、行距 1.4、按 420pt 上限居中换行。
///
/// 文本必须先过 `i18n::tr_owned`（自有 key），再交给排版；这里用 LayoutJob 而不是 Label
/// 是为了同时拿到「行距」和「居中换行」——Label 的行高只能走全局文本样式。
fn secret_intro_paragraph(ui: &mut Ui, text: &str) {
    let width = ui.available_width().min(SECRET_INTRO_TEXT_W);
    let size = 12.5;
    let color = theme::text_muted();
    let mut job = egui::text::LayoutJob::single_section(
        crate::i18n::tr_owned(text),
        egui::TextFormat {
            font_id: egui::FontId::proportional(size),
            color,
            line_height: Some(size * SECRET_INTRO_LINE_H),
            ..Default::default()
        },
    );
    job.halign = egui::Align::Center;
    job.wrap.max_width = width.max(1.0);
    let galley = ui.painter().layout_job(job);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, galley.size().y), Sense::hover());
    // halign=Center 的 galley 以 x = 0 为行中线（rect.min.x 可能为负），
    // 绘制原点放在控件水平中心，否则整段会偏出介绍块。
    ui.painter()
        .galley(egui::pos2(rect.center().x, rect.top()), galley, color);
}

fn map_topic_bar(action: TopicBarAction) -> MessageViewAction {
    match action {
        TopicBarAction::Select(Some(id)) => MessageViewAction::SelectTopic(Some(id)),
        TopicBarAction::Select(None) => MessageViewAction::SelectTopic(None),
        TopicBarAction::LoadMore => MessageViewAction::LoadMoreTopics,
        // None 已在 topic_rail 里过滤成 RailOutcome::None，这里只是兜底。
        TopicBarAction::None => MessageViewAction::SelectTopic(None),
    }
}

/// 画一条话题栏 island：圆角卡片 + 顶部/左侧切换按钮 + 标签列表。
fn topic_rail(ui: &mut Ui, rect: Rect, vertical: bool, data: &MessageViewData<'_>) -> RailOutcome {
    widgets::glass_shadow(ui, rect, 16.0);
    ui.painter().rect(
        rect,
        16.0,
        theme::glass_surface(),
        egui::Stroke::new(1.0, theme::divider()),
        egui::StrokeKind::Inside,
    );
    // 整条话题栏先占一块点击 / 拖动屏障：标签之间的空白、圆角边缘也不能
    // 透到下面的消息实体；切换钮 / 标签在屏障之后注册，仍可正常点击。
    let _ = crate::ui::components::touch::block_rect(
        ui,
        rect,
        ui.scope_id().with("chat_topic_rail_block"),
    );
    // 切换按钮：竖排占顶部 72x32，横排占最左 40x32。
    let button = if vertical {
        egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), 32.0))
    } else {
        egui::Rect::from_min_size(rect.min, egui::vec2(40.0, rect.height()))
    };
    let (icon, flip) = match data.topic_placement {
        TopicPlacement::Left => (Icon::PanelTop, true),
        TopicPlacement::Bottom => (Icon::PanelTop, false),
        TopicPlacement::Top => (Icon::PanelLeft, false),
    };
    if topic_bar::mode_button(ui, button, icon, flip).clicked() {
        return RailOutcome::Cycle;
    }
    let list_rect = if vertical {
        egui::Rect::from_min_max(
            egui::pos2(rect.left() + 4.0, rect.top() + 36.0),
            egui::pos2(rect.right() - 4.0, rect.bottom() - 4.0),
        )
    } else {
        egui::Rect::from_min_max(
            egui::pos2(rect.left() + 44.0, rect.top()),
            egui::pos2(rect.right() - 4.0, rect.bottom()),
        )
    };
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list_rect));
    child.set_clip_rect(ui.clip_rect().intersect(list_rect));
    let bar_data = TopicBarData {
        items: data.topics,
        loading: data.topics_loading,
        loaded: data.topics_loaded,
        active: data.topic_active,
        is_direct_messages: data.topic_is_direct_messages,
        show_all_topics: true,
    };
    let action = if vertical {
        topic_bar::left_rail(&mut child, &bar_data)
    } else {
        topic_bar::horizontal(&mut child, &bar_data)
    };
    // 只有真的点了标签才上报动作，否则调用方会误以为要结束这一帧（内容/输入条不画）。
    if matches!(action, TopicBarAction::None) {
        RailOutcome::None
    } else {
        RailOutcome::Bar(action)
    }
}

/// 宽窗格下的侧栏宽度：窗格的 42%，夹在 320–420 之间。
const TOPIC_SIDEBAR_MIN_W: f32 = 320.0;
const TOPIC_SIDEBAR_MAX_W: f32 = 420.0;
/// 窗格窄于这个宽度时话题列表按整页展开（手机竖屏 / 很窄的分栏）。
///
/// 官方话题列表在手机上是整页：挤成半屏宽面板时话题名会被时间压成「Gen…」。
/// 桌面分栏（窗格 600pt 以上）仍留一列，消息区保持可见。
const TOPIC_PAGE_BREAKPOINT: f32 = 560.0;
/// 整页页头：会话头像 + 会话名 / 副标题 + 关闭钮（官方话题页页头就是会话身份）。
const TOPIC_PAGE_HEAD_H: f32 = 64.0;
const TOPIC_PAGE_AVATAR: f32 = 40.0;
/// 页头左右内距与关闭钮边长。
const TOPIC_SIDEBAR_PAD_X: f32 = 12.0;
const TOPIC_SIDEBAR_CLOSE: f32 = 28.0;

/// 右侧话题侧边栏（sidebar 布局）。
///
/// 宽度随窗格走：窄窗格按官方话题列表整页展开，宽窗格保留一列让消息区可见；
/// 列表行复用 [`topic_bar::sidebar_body`]。
fn topic_sidebar(
    ui: &mut Ui,
    data: &MessageViewData<'_>,
    sidebar_open: &mut bool,
) -> Option<MessageViewAction> {
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        *sidebar_open = false;
        return None;
    }
    let pane = ui.max_rect();
    let page = pane.width() < TOPIC_PAGE_BREAKPOINT;
    let width = if page {
        pane.width()
    } else {
        (pane.width() * 0.42).clamp(TOPIC_SIDEBAR_MIN_W, TOPIC_SIDEBAR_MAX_W)
    };
    let rect = egui::Rect::from_min_max(
        egui::pos2(pane.right() - width, pane.top()),
        pane.right_bottom(),
    );
    // 整页贴着消息区边界（直角）；宽屏侧栏是浮层（左侧两角 12）。
    let radius = if page {
        egui::CornerRadius::ZERO
    } else {
        egui::CornerRadius {
            nw: 12,
            ne: 0,
            sw: 12,
            se: 0,
        }
    };
    ui.painter().rect_filled(rect, radius, theme::card_bg());
    if !page {
        ui.painter().rect_stroke(
            rect,
            radius,
            egui::Stroke::new(1.0, theme::divider()),
            egui::StrokeKind::Inside,
        );
    }
    // 先登记整块热区，拦住下层消息区的点击。
    let _ = crate::ui::components::touch::block_rect(
        ui,
        rect,
        ui.scope_id().with("topic_sidebar_block"),
    );
    // 整页模式内容贴边（行自己留内距）；宽屏侧栏再缩 8pt，行胶囊才不贴面板边。
    let inner = if page { rect } else { rect.shrink(8.0) };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(ui.clip_rect().intersect(inner));

    // 页头：整页画会话身份，宽屏侧栏画「话题」小标题；关闭钮都在页头右端。
    let head_h = if page {
        TOPIC_PAGE_HEAD_H
    } else {
        topic_bar::SIDEBAR_HEAD_H
    };
    let head = egui::Rect::from_min_size(inner.min, Vec2::new(inner.width(), head_h));
    if page {
        topic_sidebar_page_header(&mut child, data, head);
    } else {
        topic_bar::sidebar_header(&mut child);
    }
    if topic_sidebar_close(ui, head).clicked() {
        *sidebar_open = false;
        return None;
    }

    let bar_data = TopicBarData {
        items: data.topics,
        loading: data.topics_loading,
        loaded: data.topics_loaded,
        active: data.topic_active,
        is_direct_messages: data.topic_is_direct_messages,
        show_all_topics: true,
    };
    let action = topic_bar::sidebar_body(&mut child, &bar_data);
    if matches!(action, TopicBarAction::None) {
        None
    } else {
        Some(map_topic_bar(action))
    }
}

/// 整页模式页头：会话头像 + 会话名 / 副标题，底下 1pt 分隔线（关闭钮由调用方画）。
fn topic_sidebar_page_header(ui: &mut Ui, data: &MessageViewData<'_>, head: Rect) {
    let (_, _) = ui.allocate_exact_size(Vec2::new(head.width(), head.height()), Sense::hover());
    let content = egui::Rect::from_min_max(
        head.min,
        egui::pos2(head.right(), (head.bottom() - 1.0).max(head.top())),
    );
    let avatar = egui::Rect::from_min_size(
        egui::pos2(
            content.left() + TOPIC_SIDEBAR_PAD_X,
            content.center().y - TOPIC_PAGE_AVATAR * 0.5,
        ),
        Vec2::splat(TOPIC_PAGE_AVATAR),
    );
    if data.deleted {
        crate::ui::components::avatars::paint_deleted(ui, avatar, data.avatar_radius);
    } else {
        crate::ui::components::avatars::paint(
            ui,
            avatar,
            data.title,
            data.accent,
            data.photo,
            data.avatar_radius,
            false,
            crate::tdlib::queue::Priority::Normal,
        );
    }
    // 会话名 16 / 副标题 12：两行整块在页头里垂直居中，右侧让开关闭钮。
    let text_left = avatar.right() + 10.0;
    let text_right = (topic_sidebar_close_rect(head).left() - 8.0).max(text_left + 40.0);
    let block_h = 20.0 + 16.0;
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(text_left, content.center().y - block_h * 0.5),
        egui::pos2(text_right, content.center().y + block_h * 0.5 + 2.0),
    );
    let mut text_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    text_ui.set_clip_rect(ui.clip_rect().intersect(content));
    text_ui.spacing_mut().item_spacing.y = 1.0;
    text_ui.add(
        egui::Label::new(
            egui::RichText::new(data.title)
                .size(16.0)
                .color(theme::text_primary()),
        )
        .truncate(),
    );
    if !data.subtitle.is_empty() {
        text_ui.add(
            egui::Label::new(
                egui::RichText::new(data.subtitle)
                    .size(12.0)
                    .color(theme::text_muted()),
            )
            .truncate(),
        );
    }
    ui.painter().rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(head.left(), head.bottom() - 1.0),
            Vec2::new(head.width(), 1.0),
        ),
        0.0,
        theme::divider(),
    );
}

/// 页头右端的关闭钮矩形。
fn topic_sidebar_close_rect(head: Rect) -> Rect {
    egui::Rect::from_center_size(
        egui::pos2(
            head.right() - TOPIC_SIDEBAR_PAD_X - TOPIC_SIDEBAR_CLOSE * 0.5,
            head.center().y,
        ),
        Vec2::splat(TOPIC_SIDEBAR_CLOSE),
    )
}

/// 页头右端的关闭钮：悬停圆底 + 关闭图标，返回点击响应。
fn topic_sidebar_close(ui: &mut Ui, head: Rect) -> egui::Response {
    let close = topic_sidebar_close_rect(head);
    let response = ui
        .interact(
            close,
            ui.scope_id().with("topic_sidebar_close"),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() {
        ui.painter()
            .circle_filled(close.center(), close.width() * 0.5, theme::list_hover());
    }
    icons::paint(ui, Icon::Close, close.shrink(6.0), theme::text_muted());
    response
}

const PICKER_MAX_W: f32 = 800.0;
const PICKER_SIDE_INSET: f32 = 8.0;
const PICKER_PAD: f32 = 10.0;
const PICKER_RADIUS: u8 = 18;
const PICKER_ITEM_H: f32 = 56.0;
const PICKER_ITEM_RADIUS: u8 = 12;
const PICKER_GAP: f32 = 8.0;
const PICKER_SCROLLBAR_GUTTER: f32 = 14.0;
const PICKER_MAX_ROWS: usize = 3;
/// 页头 + 顶部安全留白：矮横屏据此减少可见行数，避免选择器顶到页头。
const PICKER_TOP_SAFE: f32 = 132.0;
const PICKER_FADE_H: f32 = 14.0;
const PICKER_AVATAR: f32 = 32.0;
const PICKER_ITEM_PAD_X: f32 = 10.0;
const PICKER_AVATAR_GAP: f32 = 8.0;

fn picker_pane_width(pane_width: f32) -> f32 {
    if pane_width.is_finite() && pane_width > 0.0 {
        pane_width
    } else {
        640.0
    }
}

fn picker_panel_width(pane_width: f32) -> f32 {
    (pane_width - PICKER_SIDE_INSET * 2.0)
        .max(120.0)
        .min(PICKER_MAX_W)
}

fn picker_grid_columns(layout_w: f32, min_col_w: f32, max_cols: usize) -> usize {
    (((layout_w + PICKER_GAP) / (min_col_w + PICKER_GAP)).floor() as usize).clamp(1, max_cols)
}

fn picker_command_columns(layout_w: f32) -> usize {
    if layout_w >= 620.0 {
        2
    } else {
        1
    }
}

/// 输入条上方实际能容纳的行数：矮横屏自动降到两行 / 一行，避免顶到页头。
fn picker_view_rows(ctx: &egui::Context, base_y: f32, rows: usize) -> usize {
    let top_limit = ctx.content_rect().top() + PICKER_TOP_SAFE;
    let available = (base_y - top_limit - PICKER_PAD * 2.0).max(PICKER_ITEM_H);
    let fit = ((available + PICKER_GAP) / (PICKER_ITEM_H + PICKER_GAP)).floor() as usize;
    rows.min(PICKER_MAX_ROWS).min(fit.max(1))
}

fn picker_scroll_style(mut style: egui::style::ScrollStyle) -> egui::style::ScrollStyle {
    style.floating = true;
    style.bar_width = 6.0;
    style.floating_width = 4.0;
    style.floating_allocated_width = 0.0;
    style.handle_min_length = 28.0;
    style.foreground_color = true;
    style.dormant_handle_opacity = if theme::is_dark() { 0.24 } else { 0.34 };
    style.active_handle_opacity = if theme::is_dark() { 0.40 } else { 0.54 };
    style.interact_handle_opacity = if theme::is_dark() { 0.64 } else { 0.78 };
    style.dormant_background_opacity = 0.0;
    style.active_background_opacity = 0.0;
    style.interact_background_opacity = 0.0;
    style
}

fn paint_picker_fade(
    painter: &egui::Painter,
    rect: Rect,
    color: egui::Color32,
    top_opaque: bool,
    alpha: f32,
) {
    let opaque = egui::Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
    );
    let clear = egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 0);
    let (top, bottom) = if top_opaque {
        (opaque, clear)
    } else {
        (clear, opaque)
    };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter.add(egui::Shape::mesh(mesh));
}

/// 滚动状态：上下溢出处渐隐，滚动条由局部 floating 样式常显，避免内容被硬切。
fn paint_picker_scroll_fades<R>(ui: &Ui, out: &egui::scroll_area::ScrollAreaOutput<R>) {
    let viewport = out.inner_rect;
    let overflow = (out.content_size.y - viewport.height()).max(0.0);
    if overflow <= 0.5 || viewport.height() <= 1.0 {
        return;
    }
    let offset = out.state.clamped_offset().y.clamp(0.0, overflow);
    let fade_h = PICKER_FADE_H.min(viewport.height() * 0.35).max(6.0);
    let color = theme::card_bg();
    let painter = ui.painter().with_clip_rect(viewport);
    let top_alpha = (offset / fade_h).clamp(0.0, 1.0);
    if top_alpha > 0.0 {
        paint_picker_fade(
            &painter,
            Rect::from_min_max(
                viewport.left_top(),
                egui::pos2(viewport.right(), viewport.top() + fade_h),
            ),
            color,
            true,
            top_alpha,
        );
    }
    let bottom_alpha = ((overflow - offset) / fade_h).clamp(0.0, 1.0);
    if bottom_alpha > 0.0 {
        paint_picker_fade(
            &painter,
            Rect::from_min_max(
                egui::pos2(viewport.left(), viewport.bottom() - fade_h),
                viewport.right_bottom(),
            ),
            color,
            false,
            bottom_alpha,
        );
    }
}

/// @ 提及选择器（输入框的 mention picker）：在输入条上方弹出联系人候选。
///
/// 统一悬浮圆角卡片内排双行信息卡：头像 32pt，名称 14pt，`@username` 12pt 次要色；
/// 宽屏四列、窄屏自动降到三 / 二 / 一列，三行视口内滚动。
/// 返回要插入的 mention 主体——有用户名用用户名（`@` 由调用方补），没有用户名退回展示名。
pub fn mention_picker(
    ui: &mut Ui,
    base: Pos2,
    pane_width: f32,
    query: &str,
    contacts: &[&ContactItem],
) -> Option<String> {
    const MIN_COL_W: f32 = 176.0;
    const MAX_COLS: usize = 4;
    const NAME_SIZE: f32 = 14.0;
    const USERNAME_SIZE: f32 = 12.0;

    if contacts.is_empty() {
        return None;
    }
    let pane_width = picker_pane_width(pane_width);
    let panel_w = picker_panel_width(pane_width);
    let inner_w = (panel_w - PICKER_PAD * 2.0).max(80.0);
    let layout_w = (inner_w - PICKER_SCROLLBAR_GUTTER).max(80.0);
    let cols = picker_grid_columns(layout_w, MIN_COL_W, MAX_COLS);
    let col_w = (layout_w - PICKER_GAP * cols.saturating_sub(1) as f32) / cols as f32;
    let rows = contacts.len().div_ceil(cols);
    let viewport_rows = picker_view_rows(ui.ctx(), base.y, rows);
    let viewport_h =
        viewport_rows as f32 * PICKER_ITEM_H + viewport_rows.saturating_sub(1) as f32 * PICKER_GAP;
    let scroll_id = ("composer-mention-picker-scroll", query);

    let mut selected = None;
    egui::Area::new(egui::Id::unique("composer-mention-picker"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(Pos2::new(base.x - pane_width * 0.5, base.y))
        .constrain(true)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(theme::card_bg())
                .stroke(egui::Stroke::new(1.0, theme::popover_border()))
                .corner_radius(egui::CornerRadius::same(PICKER_RADIUS))
                .shadow(theme::glass_shadow())
                .inner_margin(egui::Margin::same(PICKER_PAD as i8))
                .show(ui, |ui| {
                    ui.set_min_width(inner_w);
                    ui.set_max_width(inner_w);
                    ui.spacing_mut().item_spacing = Vec2::new(0.0, PICKER_GAP);
                    let scroll_style = picker_scroll_style(ui.spacing().scroll);
                    ui.spacing_mut().scroll = scroll_style;
                    let paint_contact = |ui: &mut Ui, index: usize, item: Rect| -> Option<String> {
                        let contact = contacts[index];
                        let response = ui
                            .interact(
                                item,
                                ui.scope_id().with(("mention-contact", index)),
                                Sense::click(),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        ui.painter().rect_filled(
                            item,
                            egui::CornerRadius::same(PICKER_ITEM_RADIUS),
                            if response.hovered() {
                                theme::brand_soft()
                            } else {
                                theme::secondary_button_bg()
                            },
                        );
                        let avatar = Rect::from_min_size(
                            egui::pos2(
                                item.left() + PICKER_ITEM_PAD_X,
                                item.center().y - PICKER_AVATAR * 0.5,
                            ),
                            Vec2::splat(PICKER_AVATAR),
                        );
                        crate::ui::components::avatars::paint_account(
                            ui,
                            avatar,
                            &contact.name,
                            contact.accent,
                            contact.photo.as_ref(),
                            contact.deleted,
                            100,
                            contact.online,
                            crate::tdlib::queue::Priority::Normal,
                        );
                        let text_left = avatar.right() + PICKER_AVATAR_GAP;
                        let text_w = (item.right() - PICKER_ITEM_PAD_X - text_left).max(1.0);
                        let username = contact
                            .username
                            .as_deref()
                            .map(str::trim)
                            .map(|username| username.trim_start_matches('@'))
                            .filter(|username| !username.is_empty());
                        let mut name_job = egui::text::LayoutJob::default();
                        name_job.wrap.max_width = text_w;
                        name_job.wrap.max_rows = 1;
                        name_job.wrap.break_anywhere = true;
                        name_job.wrap.overflow_character = Some('…');
                        name_job.append(
                            &contact.name,
                            0.0,
                            egui::TextFormat {
                                font_id: egui::FontId::proportional(NAME_SIZE),
                                color: theme::text_primary(),
                                valign: egui::Align::Center,
                                ..Default::default()
                            },
                        );
                        let name_galley = ui.painter().layout_job(name_job);
                        let username_galley = username.map(|username| {
                            let mut job = egui::text::LayoutJob::default();
                            job.wrap.max_width = text_w;
                            job.wrap.max_rows = 1;
                            job.wrap.break_anywhere = true;
                            job.wrap.overflow_character = Some('…');
                            job.append(
                                &format!("@{username}"),
                                0.0,
                                egui::TextFormat {
                                    font_id: egui::FontId::proportional(USERNAME_SIZE),
                                    color: theme::text_muted(),
                                    valign: egui::Align::Center,
                                    ..Default::default()
                                },
                            );
                            ui.painter().layout_job(job)
                        });
                        let line_gap = if username_galley.is_some() { 1.0 } else { 0.0 };
                        let block_h = name_galley.size().y
                            + line_gap
                            + username_galley
                                .as_ref()
                                .map_or(0.0, |galley| galley.size().y);
                        let block_top = item.center().y - block_h * 0.5;
                        ui.painter().galley(
                            egui::pos2(text_left, block_top),
                            name_galley.clone(),
                            theme::text_primary(),
                        );
                        if let Some(galley) = username_galley {
                            ui.painter().galley(
                                egui::pos2(text_left, block_top + name_galley.size().y + line_gap),
                                galley,
                                theme::text_muted(),
                            );
                        }
                        response.widget_info(|| {
                            let label = username.map_or_else(
                                || contact.name.clone(),
                                |username| format!("{} @{username}", contact.name),
                            );
                            egui::WidgetInfo::labeled(egui::Role::Button, true, label)
                        });
                        if response.clicked() {
                            let handle = mention_handle(contact);
                            if !handle.is_empty() {
                                return Some(handle);
                            }
                        }
                        None
                    };
                    crate::ui::components::touch_scroll::prepare(ui, scroll_id);
                    let out = crate::ui::components::touch_scroll::vertical(scroll_id)
                        .max_height(viewport_h)
                        .auto_shrink([false, true])
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                        )
                        .show_rows(ui, PICKER_ITEM_H, rows, |ui, row_range| {
                            for row in row_range {
                                let (row_rect, _) = ui.allocate_exact_size(
                                    Vec2::new(layout_w, PICKER_ITEM_H),
                                    Sense::hover(),
                                );
                                for col in 0..cols {
                                    let index = row * cols + col;
                                    if index >= contacts.len() {
                                        break;
                                    }
                                    let item = Rect::from_min_size(
                                        egui::pos2(
                                            row_rect.left() + col as f32 * (col_w + PICKER_GAP),
                                            row_rect.top(),
                                        ),
                                        Vec2::new(col_w, PICKER_ITEM_H),
                                    );
                                    if let Some(handle) = paint_contact(ui, index, item) {
                                        selected = Some(handle);
                                    }
                                }
                            }
                        });
                    paint_picker_scroll_fades(ui, &out);
                });
        });
    selected
}

/// 提及插入主体：优先 @username（TDLib 的 user.username 不带 @），否则退回展示名。
fn mention_handle(contact: &ContactItem) -> String {
    match contact
        .username
        .as_deref()
        .map(str::trim)
        .map(|username| username.trim_start_matches('@'))
        .filter(|username| !username.is_empty())
    {
        Some(username) => username.to_owned(),
        None => contact.name.trim().to_owned(),
    }
}

/// 输入 `/` 时的 Bot 命令候选（由 App 从当前会话的 `bot_commands` 组装）。
#[derive(Debug, Clone)]
pub struct CommandSuggestion {
    pub bot_name: String,
    pub bot_accent: u8,
    pub bot_photo: Option<AvatarPhoto>,
    pub bot_deleted: bool,
    /// 不带前导 `/` 的命令名。
    pub command: String,
    pub description: String,
    /// 隐藏消息命令：执行后只给发送者自己看（命令后画眼睛划掉图标）。
    pub is_ephemeral: bool,
}

/// 输入 `/` 的 Bot 命令选择器：与 @ 提及选择器共用同一套悬浮圆角卡片。
///
/// 宽屏两列、窄屏一列等宽信息卡：Bot 头像 32pt，第一行品牌色 `/command` 与必要的
/// 隐藏消息眼睛图标，第二行 12pt 次要色解释；三行视口内滚动。
/// 返回要插入的命令名（不含前导 `/`）。
pub fn command_picker(
    ui: &mut Ui,
    base: Pos2,
    pane_width: f32,
    query: &str,
    commands: &[CommandSuggestion],
) -> Option<String> {
    const COMMAND_SIZE: f32 = 14.0;
    const DESCRIPTION_SIZE: f32 = 12.0;
    const EYE_ICON: f32 = 16.0;
    const EYE_GAP: f32 = 4.0;

    if commands.is_empty() {
        return None;
    }
    let pane_width = picker_pane_width(pane_width);
    let panel_w = picker_panel_width(pane_width);
    let inner_w = (panel_w - PICKER_PAD * 2.0).max(80.0);
    let layout_w = (inner_w - PICKER_SCROLLBAR_GUTTER).max(80.0);
    let cols = picker_command_columns(layout_w);
    let col_w = (layout_w - PICKER_GAP * cols.saturating_sub(1) as f32) / cols as f32;
    let rows = commands.len().div_ceil(cols);
    let viewport_rows = picker_view_rows(ui.ctx(), base.y, rows);
    let viewport_h =
        viewport_rows as f32 * PICKER_ITEM_H + viewport_rows.saturating_sub(1) as f32 * PICKER_GAP;
    let ephemeral_hint = crate::i18n::tr("EphemeralMessageVisibleToYou", "Only visible to you");
    let scroll_id = ("composer-command-picker-scroll", query);

    let mut selected = None;
    egui::Area::new(egui::Id::unique("composer-command-picker"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(Pos2::new(base.x - pane_width * 0.5, base.y))
        .constrain(true)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(theme::card_bg())
                .stroke(egui::Stroke::new(1.0, theme::popover_border()))
                .corner_radius(egui::CornerRadius::same(PICKER_RADIUS))
                .shadow(theme::glass_shadow())
                .inner_margin(egui::Margin::same(PICKER_PAD as i8))
                .show(ui, |ui| {
                    ui.set_min_width(inner_w);
                    ui.set_max_width(inner_w);
                    ui.spacing_mut().item_spacing = Vec2::new(0.0, PICKER_GAP);
                    let scroll_style = picker_scroll_style(ui.spacing().scroll);
                    ui.spacing_mut().scroll = scroll_style;
                    crate::ui::components::touch_scroll::prepare(ui, scroll_id);
                    let out = crate::ui::components::touch_scroll::vertical(scroll_id)
                        .max_height(viewport_h)
                        .auto_shrink([false, true])
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                        )
                        .show_rows(ui, PICKER_ITEM_H, rows, |ui, row_range| {
                            for row in row_range {
                                let (row_rect, _) = ui.allocate_exact_size(
                                    Vec2::new(layout_w, PICKER_ITEM_H),
                                    Sense::hover(),
                                );
                                for col in 0..cols {
                                    let index = row * cols + col;
                                    let Some(command) = commands.get(index) else {
                                        break;
                                    };
                                    let item = Rect::from_min_size(
                                        egui::pos2(
                                            row_rect.left() + col as f32 * (col_w + PICKER_GAP),
                                            row_rect.top(),
                                        ),
                                        Vec2::new(col_w, PICKER_ITEM_H),
                                    );
                                    let response = ui
                                        .interact(
                                            item,
                                            ui.scope_id().with(("command-contact", index)),
                                            Sense::click(),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    ui.painter().rect_filled(
                                        item,
                                        egui::CornerRadius::same(PICKER_ITEM_RADIUS),
                                        if response.hovered() {
                                            theme::brand_soft()
                                        } else {
                                            theme::secondary_button_bg()
                                        },
                                    );
                                    let avatar = Rect::from_min_size(
                                        egui::pos2(
                                            item.left() + PICKER_ITEM_PAD_X,
                                            item.center().y - PICKER_AVATAR * 0.5,
                                        ),
                                        Vec2::splat(PICKER_AVATAR),
                                    );
                                    crate::ui::components::avatars::paint_account(
                                        ui,
                                        avatar,
                                        &command.bot_name,
                                        command.bot_accent,
                                        command.bot_photo.as_ref(),
                                        command.bot_deleted,
                                        100,
                                        false,
                                        crate::tdlib::queue::Priority::Normal,
                                    );
                                    let text_left = avatar.right() + PICKER_AVATAR_GAP;
                                    let text_w =
                                        (item.right() - PICKER_ITEM_PAD_X - text_left).max(1.0);
                                    let eye_reserve = if command.is_ephemeral {
                                        EYE_GAP + EYE_ICON
                                    } else {
                                        0.0
                                    };
                                    let mut command_job = egui::text::LayoutJob::default();
                                    command_job.wrap.max_width = (text_w - eye_reserve).max(1.0);
                                    command_job.wrap.max_rows = 1;
                                    command_job.wrap.break_anywhere = true;
                                    command_job.wrap.overflow_character = Some('…');
                                    command_job.append(
                                        &format!("/{}", command.command),
                                        0.0,
                                        egui::TextFormat {
                                            font_id: egui::FontId::proportional(COMMAND_SIZE),
                                            color: theme::brand(),
                                            valign: egui::Align::Center,
                                            ..Default::default()
                                        },
                                    );
                                    let command_galley = ui.painter().layout_job(command_job);
                                    let description_galley = (!command.description.is_empty())
                                        .then(|| {
                                            let mut job = egui::text::LayoutJob::default();
                                            job.wrap.max_width = text_w;
                                            job.wrap.max_rows = 1;
                                            job.wrap.break_anywhere = true;
                                            job.wrap.overflow_character = Some('…');
                                            job.append(
                                                &command.description,
                                                0.0,
                                                egui::TextFormat {
                                                    font_id: egui::FontId::proportional(
                                                        DESCRIPTION_SIZE,
                                                    ),
                                                    color: theme::text_muted(),
                                                    valign: egui::Align::Center,
                                                    ..Default::default()
                                                },
                                            );
                                            ui.painter().layout_job(job)
                                        });
                                    let line_gap = if description_galley.is_some() {
                                        1.0
                                    } else {
                                        0.0
                                    };
                                    let block_h = command_galley.size().y
                                        + line_gap
                                        + description_galley
                                            .as_ref()
                                            .map_or(0.0, |galley| galley.size().y);
                                    let block_top = item.center().y - block_h * 0.5;
                                    ui.painter().galley(
                                        egui::pos2(text_left, block_top),
                                        command_galley.clone(),
                                        theme::brand(),
                                    );
                                    if command.is_ephemeral {
                                        let eye = Rect::from_center_size(
                                            egui::pos2(
                                                text_left
                                                    + command_galley.size().x
                                                    + EYE_GAP
                                                    + EYE_ICON * 0.5,
                                                block_top + command_galley.size().y * 0.5,
                                            ),
                                            Vec2::splat(EYE_ICON),
                                        );
                                        icons::paint(ui, Icon::EyeOff, eye, theme::text_faint());
                                    }
                                    if let Some(description) = description_galley {
                                        ui.painter().galley(
                                            egui::pos2(
                                                text_left,
                                                block_top + command_galley.size().y + line_gap,
                                            ),
                                            description,
                                            theme::text_muted(),
                                        );
                                    }
                                    let mut label = format!("/{}", command.command);
                                    if !command.description.is_empty() {
                                        label.push(' ');
                                        label.push_str(&command.description);
                                    }
                                    if !command.bot_name.is_empty() {
                                        label.push_str(" — ");
                                        label.push_str(&command.bot_name);
                                    }
                                    if command.is_ephemeral {
                                        label.push_str(" · ");
                                        label.push_str(&ephemeral_hint);
                                    }
                                    response.widget_info(|| {
                                        egui::WidgetInfo::labeled(egui::Role::Button, true, &label)
                                    });
                                    let response = if command.is_ephemeral {
                                        response.on_hover_text(ephemeral_hint.clone())
                                    } else {
                                        response
                                    };
                                    if response.clicked() {
                                        selected = Some(command.command.clone());
                                    }
                                }
                            }
                        });
                    paint_picker_scroll_fades(ui, &out);
                });
        });
    selected
}
