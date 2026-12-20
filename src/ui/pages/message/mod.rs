//! 消息区：单条消息行骨架 + 内容部件分派。
//!
//! # 内容部件契约（并行开发约定）
//!
//! 每个内容部件模块导出同一个签名：
//!
//! pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool
//!
//! - 命中本模块负责的 MessageContent 变体：绘制内容、返回 true；
//! - 不负责：不绘制任何东西、不占空间，返回 false。
//!
//! draw_all() 按固定顺序串联各部件；新增部件只需在 draw_all 里登记一行，
//! 各部件之间互不引用、互不修改，因此可以并行开发。

pub mod actions;
pub mod attachments;
pub mod button_chip;
pub mod call;
pub mod contact;
pub mod date_time_dialog;
mod dice;
pub mod file;
pub mod format_bar;
pub mod format_menu;
pub mod header;
pub mod header_menu;
pub mod inline_keyboard;
pub mod input;
pub mod jump;
pub mod location;
pub mod map_view;
pub mod media;
pub mod media_cache;
pub mod membership_bar;
mod motion;
pub mod pinned;
pub mod playback;
pub mod poll;
pub mod poll_dialog;
pub mod poll_media_thumb;
pub mod raw;
pub mod reactions;
pub mod rich;
pub mod schedule_dialog;
pub mod search;
pub mod sender_picker;
pub mod service;
pub mod service_card;
pub mod service_gift;
pub mod service_photo;
pub mod service_wallpaper;
pub mod skeleton;
pub mod sticker;
pub mod stranger;
pub mod summary;
pub mod text;
pub mod text_selection;
pub mod ton_transfer;
pub mod topic_bar;
pub mod translation;
pub mod video_note;
pub mod voice;
mod window;

pub use window::RowWindow;

use eframe::egui::{self, Align, Layout, RichText, Ui};

use crate::store::message::{MessageContent, MessageView, SendingState, Shape, TextContent};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;
use crate::ui::components::{emoji, peer_accent};

/// 气泡最大宽度（max-w-[460px]）。
pub const BUBBLE_MAX: f32 = 460.0;
/// 普通气泡圆角默认值（设置 → 外观 → 聊天页面 → 消息气泡圆角，0..=24）。
pub(crate) const BUBBLE_RADIUS: u8 = 12;
/// 非对称圆角时「跟着头像」那一角用的小圆角（入站左下，头像贴分组末行气泡底）。
pub(crate) const BUBBLE_TAIL_RADIUS: u8 = 4;
/// 本行头像列右缘在 egui 临时数据里的 key：
/// 气泡圆角要跟着头像走（见 [`bubble_corner`]），而头像由外层行按分组判定画不画
/// （私聊不画、频道未署名不画、分组只在末行画），内层气泡拿不到这些条件，
/// 也不能整份复制 `RowOpts`（H11）。行入口先清空、真占列时写回，气泡帧再读一次比对。
const ROW_AVATAR_RIGHT_ID: &str = "message_row_avatar_right";
/// 本帧气泡圆角 / 对称开关在 egui 临时数据里的 key（与头像圆角同一套办法）。
const BUBBLE_RADIUS_ID: &str = "message_bubble_radius";
const BUBBLE_SYMMETRICAL_ID: &str = "message_bubble_symmetrical";
/// 气泡内媒体与左右边缘的留白（用户指定约 2pt）。
pub(crate) const BUBBLE_MEDIA_INSET_X: f32 = 2.0;
/// 气泡里文字 / 状态行相对气泡外缘的左右内缩；媒体左右各让 2pt。
pub(crate) const BUBBLE_TEXT_PAD_X: f32 = 8.0;
/// 消息排版度量（设置 → 外观 → 聊天页面：字体大小 / 消息整体比例缩放 / 媒体尺寸比例）。
///
/// 与头像圆角、气泡圆角一样走 egui 临时数据下发：`rows()` / `row()` 按 RowOpts 写一次，
/// 文本排版（text.rs）与媒体尺寸（media.rs）在绘制时读，不各页传参。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BubbleMetrics {
    /// 正文字号（px，默认 14）
    pub text: f32,
    /// 整体缩放系数（0.8..=1.2，默认 1.0）：乘在字号与内边距上
    pub scale: f32,
    /// 媒体尺寸系数（0.6..=1.2，默认 0.85）
    pub media: f32,
}

impl Default for BubbleMetrics {
    fn default() -> Self {
        Self {
            text: crate::settings::appearance::DEFAULT_MESSAGE_FONT_SIZE as f32,
            scale: 1.0,
            media: crate::settings::appearance::DEFAULT_MEDIA_SCALE_PCT as f32 / 100.0,
        }
    }
}

/// 本帧排版度量在 egui 临时数据里的 key。
const METRICS_ID: &str = "message_bubble_metrics";

/// 记录本帧排版度量。
fn set_metrics(ui: &Ui, metrics: BubbleMetrics) {
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::unique(METRICS_ID), metrics));
}

/// 本帧排版度量（没写过时用默认值）。
pub(crate) fn metrics(ui: &Ui) -> BubbleMetrics {
    ui.ctx()
        .data(|d| d.get_temp::<BubbleMetrics>(egui::Id::unique(METRICS_ID)))
        .unwrap_or_default()
}

/// 正的文字字号：字号 × 整体缩放（text.rs 的所有正文排版都用它）。
pub(crate) fn text_body_size(ui: &Ui) -> f32 {
    let m = metrics(ui);
    (m.text * m.scale).clamp(9.0, 28.0)
}

/// 气泡内边距的整体缩放系数（设置 → 外观 → 聊天页面 → 消息整体比例缩放）。
pub(crate) fn layout_scale(ui: &Ui) -> f32 {
    metrics(ui).scale.clamp(0.8, 1.2)
}

/// 媒体尺寸系数：相对常量（默认 85% = 1.0）。
pub(crate) fn media_factor(ui: &Ui) -> f32 {
    let m = metrics(ui);
    (m.media / 0.85).clamp(0.55, 1.7)
}

/// 头像列宽（w-9 = 36px）。
pub const AVATAR: f32 = 36.0;
/// 头像列与入站气泡之间的间距（显式 8pt，布局时 `item_spacing.x` 归零）。
const AVATAR_GAP: f32 = 8.0;
/// 消息列表左右内边距：与页头 / 置顶卡 / 输入条同一条视觉边线。
///
/// 对话面板本身是 12pt 圆角卡片，消息区如果按 0 内边距铺满，左侧头像列和右对齐
/// 气泡就会直接压在卡片边框上（正文区贴边）；顶栏、置顶卡、输入条都是 12，这里
/// 必须跟着同一根竖线，否则三块玻璃卡的左缘也对不齐。
pub const LIST_PAD_X: f32 = 12.0;
/// 消息列表底部留白：贴底时最后一条气泡与输入框之间留一段呼吸空间，
/// 避免气泡底部圆角 / 阴影压在滚动裁剪区边缘被切掉（深色模式下尤其明显，
/// 看起来像被输入框截断了一部分）。
pub const LIST_PAD_BOTTOM: f32 = 10.0;
/// 头像圆角默认百分比（与设置项默认值一致：100 = 圆形）。
pub const DEFAULT_AVATAR_RADIUS: u8 = 100;
/// 本帧头像圆角在 egui 临时数据里的 key：内容部件（名片卡）靠它读设置。
const AVATAR_RADIUS_ID: &str = "message_avatar_radius";
/// 同一发送者连续消息的合并上限（秒）：超过就重新显示头像与名字。
const GROUP_GAP_SECS: i64 = 300;

/// 消息行的排版选项。
#[derive(Debug, Clone, Copy)]
pub struct RowOpts {
    /// 群组 / 频道里在分组首行显示发送者名
    pub show_sender_name: bool,
    /// 当前会话是不是超级群（`ChatItem.supergroup_id` 有值且不是频道）。
    ///
    /// 服务消息的自我加入文案 分三档：
    /// 频道 / 超级群 / 普通群，key 与措辞各不相同（见 `service::draw`）。
    pub supergroup_chat: bool,
    /// 当前账号的 user id（TDLib `Options.MyId`）。0 = 还不知道。
    ///
    /// 用 `MyId` 区分「您已加入群组」与「un1 已加入群组」；本端构造点没有
    /// users 表外的身份，只能由 App 经 RowOpts 传入。
    pub self_user_id: i64,
    /// 当前会话是不是频道（`ChatKind::Channel`）。
    ///
    /// 频道里只有频道贴文（`is_channel_post`）在气泡上方显示发送者名，
    /// 群组仍按成员名显示。
    pub channel_chat: bool,
    /// 频道贴文是否绘制发送者头像（只在 `supergroup.show_message_sender`
    /// 开启时画；未开启署名的频道不占头像列）。
    pub show_sender_avatar: bool,
    /// 消息左侧是否保留头像列。
    ///
    /// 一对一私聊 / 机器人私聊 / 收藏夹只有两个「人」（自己 + 对方），
    /// 头像列与发送者名都是冗余的，两种情形都不画。
    pub show_avatar_column: bool,
    /// 头像圆角百分比（设置 → 外观 → 聊天列表 → 头像圆角角度；0 = 方形，100 = 圆形）。
    pub avatar_radius: u8,
    /// 气泡圆角（设置 → 外观 → 聊天页面；0..=24，默认 12）。
    ///
    /// 与 `avatar_radius` 一样经 RowOpts 下发，绘制层用 egui 临时数据读，
    /// 相册 / 文本 / 媒体三种气泡共用同一份取值。
    pub bubble_radius: u8,
    /// 气泡四角对称（默认 false：朝向头像的一侧用小圆角）。
    pub bubble_symmetrical: bool,
    /// 正文字号 / 整体缩放 / 媒体尺寸比例（外观 → 聊天页面）。
    pub metrics: BubbleMetrics,
    /// 当前会话是否可能有评论区（关联讨论组）。
    ///
    /// TDLib 的 `message.interaction_info.reply_info` 同时覆盖评论区和频道私信
    /// （`messageReplies.comments` 标记没有出现在 `messageReplyInfo` 里），所以
    /// 只凭 reply_info 会在「只开了私信、没有讨论组」的频道里也画出「查看 N 条评论」。
    /// App 按 `supergroup.has_linked_chat` 传入；`true` = 保持消息自身的判断。
    pub comments_allowed: bool,
    /// 当前会话正在用的背景 id（`chat.background.background.id`；没有背景 = 0）。
    ///
    /// 「为此聊天设置了新壁纸」服务消息卡片的按钮要靠它判定「查看壁纸 / 移除」
    /// （见 `store::chat_background::WallpaperButton::resolve`）。
    pub chat_background_id: i64,
    /// 当前会话是**私聊**（`chatTypePrivate` / `chatTypeSecret`）。
    ///
    /// 壁纸卡片只在私聊里出按钮：群组 / 频道里没有「对方」这个概念。
    /// 与 `show_avatar_column` 不是同一件事（后者把收藏夹 / 机器人一起算进去）。
    pub private_chat: bool,
    /// 当前会话是秘密聊天（`ChatKind::Secret`）。
    ///
    /// 服务消息「阅后即焚计时器已更改」在秘密聊天里用 `MessageLifetime*`，
    /// 普通私聊 / 群组用 `ActionTTL*`（与 Unigram 一致）。
    pub secret_chat: bool,
    /// `userFullInfo.set_chat_background`：对方是否允许别人给他设聊天背景。
    ///
    /// 拿不到 full info 时按 `true`。
    pub peer_set_chat_background: bool,
}

impl Default for RowOpts {
    fn default() -> Self {
        Self {
            show_sender_name: false,
            supergroup_chat: false,
            self_user_id: 0,
            channel_chat: false,
            show_sender_avatar: true,
            show_avatar_column: true,
            avatar_radius: DEFAULT_AVATAR_RADIUS,
            bubble_radius: BUBBLE_RADIUS,
            bubble_symmetrical: false,
            metrics: BubbleMetrics::default(),
            comments_allowed: true,
            chat_background_id: 0,
            private_chat: false,
            secret_chat: false,
            // 拿不到 full info 时按「允许」处理。
            peer_set_chat_background: true,
        }
    }
}

/// 记录本帧消息头像圆角，供内容部件（名片卡）读取。
fn set_avatar_radius(ui: &Ui, radius: u8) {
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::unique(AVATAR_RADIUS_ID), radius.min(100)));
}

/// 当前消息列表头像圆角百分比（0..=100）。
///
/// 由 `rows()` / `row()` 按 `RowOpts::avatar_radius` 写入，内容部件（名片卡）直接读，
/// 保证「设置 → 外观 → 聊天列表 → 头像圆角角度」对消息里的所有头像都生效。
pub fn avatar_radius(ui: &Ui) -> u8 {
    ui.ctx()
        .data(|d| d.get_temp::<u8>(egui::Id::unique(AVATAR_RADIUS_ID)))
        .unwrap_or(DEFAULT_AVATAR_RADIUS)
}

/// 记录本帧气泡圆角与对称开关（由 `rows()` / `row()` 按 RowOpts 写入）。
fn set_bubble_style(ui: &Ui, radius: u8, symmetrical: bool) {
    ui.ctx().data_mut(|d| {
        d.insert_temp(egui::Id::unique(BUBBLE_RADIUS_ID), radius.min(24));
        d.insert_temp(egui::Id::unique(BUBBLE_SYMMETRICAL_ID), symmetrical);
    });
}

/// 本帧气泡圆角（0..=24）。
fn bubble_radius(ui: &Ui) -> u8 {
    ui.ctx()
        .data(|d| d.get_temp::<u8>(egui::Id::unique(BUBBLE_RADIUS_ID)))
        .unwrap_or(BUBBLE_RADIUS)
        .min(24)
}

/// 本帧气泡是否四角对称。
fn bubble_symmetrical(ui: &Ui) -> bool {
    ui.ctx()
        .data(|d| d.get_temp::<bool>(egui::Id::unique(BUBBLE_SYMMETRICAL_ID)))
        .unwrap_or(false)
}

/// 开始画一条消息行：先清掉上一行留下的头像列位置。
fn clear_row_avatar(ui: &Ui) {
    ui.ctx().data_mut(|d| {
        d.remove_temp::<f32>(egui::Id::unique(ROW_AVATAR_RIGHT_ID));
    });
}

/// 记下本行真正占出来的头像列（由 `row` / `album_row` 在 `allocate_exact_size` 之后写）。
fn note_row_avatar_slot(ui: &Ui, slot: egui::Rect) {
    ui.ctx().data_mut(|d| {
        d.insert_temp(egui::Id::unique(ROW_AVATAR_RIGHT_ID), slot.right());
    });
}

/// 本帧气泡左边是否紧贴着本行头像（入站消息、头像列真的占了出来）。
///
/// 头像挂在分组末行气泡的左下角，所以只有「气泡左缘 = 头像列右缘」才算有头像：
/// 出站（气泡贴右）、居中（整行卡片）、私聊 / 频道未署名（根本没有头像列）都不成立。
fn row_has_avatar(ui: &Ui) -> bool {
    let ctx = ui.ctx();
    let Some(right) = ctx.data(|d| d.get_temp::<f32>(egui::Id::unique(ROW_AVATAR_RIGHT_ID))) else {
        return false;
    };
    // 头像列右缘 + 列间距 = 入站气泡左缘。
    (ui.max_rect().left() - right - AVATAR_GAP).abs() < 0.5
}

/// 气泡圆角：对称 = 四角同值；非对称时「跟随头像」的那一角收成小圆角。
///
/// 三种气泡（相册 / 文本 / 媒体）都走这一个函数，保证「外观 → 聊天页面 → 消息气泡圆角」
/// 与「四角对称」两个开关在任何气泡上都立刻生效。
///
/// 头像挂在分组**末行**气泡的左下角（见 [`row`] 的几何），所以非对称的那一角：
/// - 入站且本行左缘真有头像 → `sw`（左下）；
/// - 入站但没有头像（私聊不设头像列、频道未署名贴文）→ 不削角，四角同值；
/// - 出站（自己发的，没有头像）→ 不削角。竖排相册的卡片气泡同理。
pub(crate) fn bubble_corner(ui: &Ui, outgoing: bool) -> egui::CornerRadius {
    let r = bubble_radius(ui);
    if bubble_symmetrical(ui) || outgoing || !row_has_avatar(ui) {
        return egui::CornerRadius::same(r);
    }
    let tail = BUBBLE_TAIL_RADIUS.min(r);
    egui::CornerRadius {
        nw: r,
        ne: r,
        sw: tail,
        se: r,
    }
}

/// 消息部件产生的交互事件，由 App 统一映射到 TDLib / 导航动作。
#[derive(Debug, Clone, PartialEq)]
pub enum MessageUiEvent {
    JumpTo(i64),
    OpenChat(i64),
    SenderCard {
        sender_id: i64,
        anchor: egui::Rect,
    },
    /// 点击发送者头像 / 名称：直接进入发送者资料页。
    SenderProfile {
        sender_id: i64,
    },
    Reaction {
        message_id: i64,
        reaction: crate::data::emoji::EmojiRef,
    },
    AddReaction {
        message_id: i64,
        anchor: egui::Rect,
    },
    InlineKeyboard {
        message_id: i64,
        button: crate::store::models::InlineKeyboardButton,
    },
    /// 点击消息正文 / 链接预览里的链接：目标是 URL、@用户名或 tg://user?id=…。
    /// App 负责把 Telegram 内部链接解析成会话跳转、外链交给系统浏览器。
    OpenLink(String),
    /// 点击频道帖子底部评论条：进入该帖子的评论线程。
    OpenComments(i64),
    /// 移除该消息的译文（右键「显示原文」/ 译文块右上角关闭）
    RemoveTranslation(i64),
    /// 点击摘要按钮 / 摘要头：首次请求、失败重试或在摘要与原文之间切换。
    Summary(i64),
    Retry(i64),
    PollVote {
        message_id: i64,
        option_ids: Vec<i32>,
    },
    /// 勾选 / 取消勾选清单任务（`messageChecklist` 的 18pt 勾选框）。
    ///
    /// 权限（`checklist.can_mark_tasks_as_done`）、Premium、转发限制都由 App 判定并上报
    /// TDLib（`markChecklistTasksAsDone`）；UI 只负责把「想变成什么状态」说清楚。
    ChecklistTask {
        /// 清单消息 id（`markChecklistTasksAsDone.message_id`）。
        message_id: i64,
        /// `checklistTask.id`。
        task_id: i32,
        /// 目标状态：true = 标记完成。
        done: bool,
    },
    /// TON 转账详情弹窗打开：按 transaction_id 补拉链上交易（手续费 / 日期 / gasless）。
    TonTransferTransaction {
        transaction_id: String,
    },
    /// 点击投票卡顶部媒体 / 选项缩略图：App 打开图片查看器或视频播放器。
    ///
    /// 投票媒体不是消息本身（`messagePoll.poll.media` / `pollOption.media`），
    /// 没有独立的 message id 可走 `MediaUiEvent::Open`，所以单独带 file_id。
    PollMedia {
        /// 所属投票消息 id（查看器里「同一组」的定位基准）。
        message_id: i64,
        /// 要打开的文件 id（0 = 没有可下载文件）。
        file_id: i32,
        /// 是不是视频 / 动图（走 GStreamer 播放器而不是图片查看器）。
        playable: bool,
    },
    /// 点击「为此聊天设置了新壁纸」服务消息卡片里的按钮。
    ///
    /// 行为按「这张壁纸是不是当前会话正在用的那张」与发送方分两路：
    /// - 对方设置、且已是当前壁纸 → 「移除」：确认后 `deleteChatBackground`；
    /// - 其余情况 → 「查看壁纸」：打开全屏预览（`overlays::wallpaper_preview`）。
    ///
    /// 判定放在 App：UI 层拿不到 `chat.background` 与 `userFullInfo.set_chat_background`。
    WallpaperAction {
        /// 服务消息本身 id（`setChatBackground` / 预览的 `inputBackgroundPrevious` 要用）。
        message_id: i64,
        /// 会话 id。
        chat_id: i64,
        /// 卡片上按钮此刻的语义（由 [WallpaperButton] 判定，UI 与 App 同一套）。
        button: crate::store::chat_background::WallpaperButton,
    },
    /// 点击「更换头像」服务消息卡片里的「查看头像 / 查看视频」。
    ///
    /// 照片与动态头像的文件句柄都内嵌在该消息的 `chatPhoto` 里；App 按
    /// `message_id` 回查消息后，静态头像进图片查看器、动态头像进视频播放器。
    ServicePhoto {
        message_id: i64,
    },
    /// 点击礼物消息的头行 / 卡片 / 「查看 / 开箱」按钮：打开礼物详情。
    GiftOpen {
        message_id: i64,
    },
    /// 触控文本选择工具条 / 鼠标右键「引用」：把选中片段带进回复。
    QuoteText {
        message_id: i64,
        /// 选中的原文片段（已去掉首尾空白）。
        text: String,
        /// 片段在原文里的 UTF-16 起始位置（TDLib `inputTextQuote.position`）。
        position: i32,
    },
}

pub(crate) fn emit_message_event(ctx: &egui::Context, event: MessageUiEvent) {
    ctx.data_mut(|data| {
        let mut events = data
            .get_temp::<Vec<MessageUiEvent>>(egui::Id::unique("tdeeeg-message-events"))
            .unwrap_or_default();
        events.push(event);
        data.insert_temp(egui::Id::unique("tdeeeg-message-events"), events);
    });
}

/// 清单勾选事件：任务行点击后调用（见 [MessageUiEvent::ChecklistTask]）。
pub(crate) fn emit_checklist_task(ctx: &egui::Context, message_id: i64, task_id: i32, done: bool) {
    emit_message_event(
        ctx,
        MessageUiEvent::ChecklistTask {
            message_id,
            task_id,
            done,
        },
    );
}

pub fn take_events(ctx: &egui::Context) -> Vec<MessageUiEvent> {
    ctx.data_mut(|data| {
        data.remove_temp::<Vec<MessageUiEvent>>(egui::Id::unique("tdeeeg-message-events"))
            .unwrap_or_default()
    })
}

/// 切换会话 / 账号时清空骰子动画运行时：TDLib 的 message id 只在会话内唯一，
/// 不清会让另一个会话的同 id 骰子继承上一段的播放进度和终态。
pub(crate) fn reset_dice_runtime() {
    dice::reset();
}

/// 记下本帧头像矩形：整行右键菜单靠它避让——右击头像只弹资料小卡片，
/// 不能再连带弹出消息右键菜单（头像的 contextmenu 会 stopPropagation）。
fn note_avatar_rect(ctx: &egui::Context, msg_id: i64, rect: egui::Rect) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(("message-avatar-rect", msg_id)), rect));
}

/// 这次右键是否落在头像上（是的话消息右键菜单让给资料小卡片）。
fn avatar_swallows_context(ctx: &egui::Context, msg_id: i64, pos: egui::Pos2) -> bool {
    ctx.data(|data| {
        data.get_temp::<egui::Rect>(egui::Id::unique(("message-avatar-rect", msg_id)))
            .is_some_and(|rect| rect.expand(2.0).contains(pos))
    })
}

/// 分组相邻信息：前后消息 + 两侧是否被分隔条（新消息线 / 相册）打断。
///
/// 会话页、虚拟化窗口、置顶页各自的可见序列不同，分组边界只能由调用方给；
/// 「新消息」分隔条是最外层按消息 id 插进去的，`row` 自己看不到。
#[derive(Clone, Copy, Default)]
pub struct Neighbors<'a> {
    pub prev: Option<&'a MessageView>,
    pub next: Option<&'a MessageView>,
    /// 本条之前画了分隔条：它就是新分组的首行。
    pub break_before: bool,
    /// 下一条之前画了分隔条：本条就是分组末行（头像落在这里）。
    pub break_after: bool,
}

/// 一条消息行（含头像列、发送者名、气泡、状态行）。
///
/// 分组两端不对称：发送者名挂在**分组首行**，头像挂在**分组末行**且贴那一条的气泡底。
pub fn row(ui: &mut Ui, msg: &MessageView, nbrs: Neighbors<'_>, opts: RowOpts) {
    set_avatar_radius(ui, opts.avatar_radius);
    set_metrics(ui, opts.metrics);
    // 清掉上一行的头像列位置；本行真占了头像列时由 `note_row_avatar_slot` 再写回。
    // 气泡圆角据此决定有没有「跟随头像」的那一角（见 `bubble_corner`）。
    clear_row_avatar(ui);
    set_bubble_style(ui, opts.bubble_radius, opts.bubble_symmetrical);
    // 富文本里的文内按钮点击要带当前消息 id：富文本排版是自绘的，拿不到控件上下文。
    rich::inline::set_current_message_id(ui, msg.id);
    // 防御性 NaN 防护：异常的滚动/布局状态可能让父 Ui 的可用尺寸变成 NaN 或 ∞
    // （egui 的 `horizontal_top` 会对 NaN desired size 直接 debug_assert panic）。
    // 这种情况跳过本帧，下一帧布局恢复后消息会重新出现，而不是整窗崩溃。
    let available = ui.available_size_before_wrap();
    if !available.x.is_finite() || !available.y.is_finite() {
        return;
    }
    let group_start = is_group_start(msg, nbrs.prev, nbrs.break_before);
    let group_end = is_group_end(msg, nbrs.next, nbrs.break_after);
    // 日期分隔：跨天时插一条居中的日期标签（天分组；首条消息前没有分隔条）
    if nbrs
        .prev
        .is_some_and(|p| day_index(p.date) != day_index(msg.date))
    {
        day_separator(ui, msg.date);
    }
    // 非组末 mb-0.5 = 2、组末 mb-2 = 8（由下一行开头补）。
    ui.add_space(if msg.shape() == Shape::Centered {
        2.0
    } else if group_start {
        8.0
    } else {
        2.0
    });
    // 气泡列最大宽度：max-w-[70%]（再套 BUBBLE_MAX 兜底）。
    // 可做 AI 摘要的消息还要在气泡顶部**外侧**放一个 30pt 圆钮（用 absolute
    // 贴气泡外、用 Grid 列 0/2 占位）；这里先把按钮槽位从气泡宽度里让出来
    // 窄窗口下按钮才不会压到行边缘或被裁掉。
    let summarizable = summary::can_summarize(msg);
    let mut bubble_max = (ui.available_width() * 0.7).min(BUBBLE_MAX).max(120.0);
    if summarizable {
        bubble_max = (bubble_max - summary::SLOT).max(120.0);
    }
    if msg.shape() == Shape::Centered {
        centered_row(ui, msg, opts);
    } else if msg.outgoing {
        // 自己发的消息靠右：先量宽再右对齐（egui 的 Align::Max 会把气泡拉满整行）
        // 摘要 / 评论条切换会改正文排版，宽度探测缓存必须按这些状态重新分桶。
        let cache_key = bubble_cache_key(ui, msg, opts, group_start);
        // 有内联键盘时键盘排在气泡下方、铺满列宽；列比气泡宽时气泡仍贴右
        // （列容器）。
        let content = if msg.inline_keyboard.is_empty() {
            Align::Min
        } else {
            Align::Max
        };
        let bubble = measured_bubble(ui, bubble_max, cache_key, true, content, |ui, width| {
            bubble_block(ui, msg, width, None, opts.comments_allowed, opts);
        });
        motion::note_bubble_rect(ui.ctx(), msg.id, bubble);
        if summarizable {
            summary::outside_button(ui, msg, bubble);
        }
    } else {
        ui.horizontal_top(|ui| {
            // 头像列与气泡之间的间距只用显式的 8pt：egui 默认还会在
            // 两个子控件之间插 8pt 的 item_spacing.x，不归零就变成 16pt，气泡整列右移。
            ui.spacing_mut().item_spacing.x = 0.0;
            // `shouldReserveAvatarColumn`：私聊没有头像列（`show_avatar_column`）
            // 频道贴文只在开启署名时画头像。
            let show_avatar =
                opts.show_avatar_column && (!msg.channel_post || opts.show_sender_avatar);
            // 先占位，画完气泡再贴到气泡底对齐。
            let slot = show_avatar.then(|| {
                let (slot, _) =
                    ui.allocate_exact_size(egui::vec2(AVATAR, AVATAR), egui::Sense::hover());
                ui.add_space(AVATAR_GAP);
                // 头像列实际排在这一行：气泡左缘会紧贴它，气泡左下角跟着收小圆角。
                note_row_avatar_slot(ui, slot);
                slot
            });
            let cache_key = bubble_cache_key(ui, msg, opts, group_start);
            let bubble =
                measured_bubble(ui, bubble_max, cache_key, false, Align::Min, |ui, width| {
                    // 发送者名在气泡内（.msg-sender-name）；媒体/贴纸默认不显示名字。
                    let show_name = shows_sender_name(msg, opts, group_start);
                    bubble_block(
                        ui,
                        msg,
                        width,
                        show_name.then_some(msg.sender.as_str()),
                        opts.comments_allowed,
                        opts,
                    );
                });
            motion::note_bubble_rect(ui.ctx(), msg.id, bubble);
            if summarizable {
                summary::outside_button(ui, msg, bubble);
            }
            if let Some(slot) = slot {
                // 头像贴气泡底。
                // 列宽每行都占住，气泡左缘才不会随分组位置跳动。
                // 贴整行内容的底：内联键盘排在气泡下方、也属于这一行，web 的头像列
                // 是 flex 兄弟节点 + `self-end`，对齐的是整列底（含键盘）而不是气泡底。
                let bottom = ui.min_rect().bottom().max(bubble.bottom());
                let avatar_rect = egui::Rect::from_min_size(
                    egui::pos2(slot.left(), (bottom - AVATAR).max(slot.top())),
                    egui::Vec2::splat(AVATAR),
                );
                let avatar_response = ui.interact(
                    avatar_rect,
                    ui.scope_id().with(("message-avatar", msg.id)),
                    egui::Sense::click(),
                );
                // 只有分组末行画头像：
                // 连续同一个人发多条时，头像出现在气泡列最下面那一条，和发送者名一头一尾。
                if group_end {
                    note_avatar_rect(ui.ctx(), msg.id, avatar_rect);
                    if msg.sender_deleted {
                        // 发送者已注销 / 空账户：消息行头像画幽灵图标
                        crate::ui::components::avatars::paint_deleted(
                            ui,
                            avatar_rect,
                            opts.avatar_radius,
                        );
                    } else {
                        crate::ui::components::avatars::paint(
                            ui,
                            avatar_rect,
                            &msg.sender,
                            msg.accent,
                            msg.sender_photo.as_ref(),
                            opts.avatar_radius,
                            false,
                            crate::tdlib::queue::Priority::Normal,
                        );
                    }
                    // 左键直接进资料页；右击才弹资料小卡片（click → openSenderProfile
                    // contextmenu → openSenderCard）。
                    if avatar_response.clicked() && msg.sender_id != 0 {
                        emit_message_event(
                            ui.ctx(),
                            MessageUiEvent::SenderProfile {
                                sender_id: msg.sender_id,
                            },
                        );
                    } else if ui.input(|input| {
                        input.pointer.secondary_clicked()
                            && input
                                .pointer
                                .interact_pos()
                                .is_some_and(|pos| avatar_rect.expand(2.0).contains(pos))
                    }) && msg.sender_id != 0
                    {
                        emit_message_event(
                            ui.ctx(),
                            MessageUiEvent::SenderCard {
                                sender_id: msg.sender_id,
                                anchor: avatar_rect,
                            },
                        );
                    }
                }
            }
        });
    }
}

/// 向上取整到 egui 的 GUI 网格（1/32 pt）。
fn gui_grid_ceil(value: f32) -> f32 {
    use egui::emath::GUI_ROUNDING;
    (value / GUI_ROUNDING).ceil() * GUI_ROUNDING
}

/// 向下取整到 egui 的 GUI 网格（1/32 pt）。
fn gui_grid_floor(value: f32) -> f32 {
    use egui::emath::GUI_ROUNDING;
    (value / GUI_ROUNDING).floor() * GUI_ROUNDING
}

/// 把当前 Ui 的最小矩形向外对齐到 GUI 网格（四边各最多 1/32）。
///
/// 文字排版 / 行高带小数，子 Ui 的最小矩形直接注册给 egui 时，debug 构建会画
/// 橙色「Unaligned」标注，1x 缩放下边框与阴影也更糊。
/// 不能用 `set_min_size`：它按「布局原点起算」的总尺寸扩张，会把 min_rect 上方
/// 已有的偏移再算一遍，气泡会凭空长高一截；这里只把矩形向外扩到网格。
fn align_ui_size(ui: &mut Ui) {
    let rect = ui.min_rect();
    let aligned = egui::Rect::from_min_max(
        egui::pos2(gui_grid_floor(rect.left()), gui_grid_floor(rect.top())),
        egui::pos2(gui_grid_ceil(rect.right()), gui_grid_ceil(rect.bottom())),
    );
    ui.expand_to_include_rect(aligned);
}
/// 把矩形四条边对齐到 egui 的 GUI 网格（`emath::GUI_ROUNDING` = 1/32）。
///
/// 文字排版 / 行高会算出小数坐标，直接注册成控件矩形时 egui 的 debug 构建会画
/// 橙色「Unaligned」标注，1x 缩放下边框与文字也更糊。注册前对齐到网格即可。
fn align_gui_rect(rect: egui::Rect) -> egui::Rect {
    use egui::emath::GUI_ROUNDING;
    let align = |value: f32| (value / GUI_ROUNDING).round() * GUI_ROUNDING;
    egui::Rect::from_min_max(
        egui::pos2(align(rect.left()), align(rect.top())),
        egui::pos2(align(rect.right()), align(rect.bottom())),
    )
}

/// 先量出气泡的自然宽度，再按这个宽度重画一次（`align_right` = 贴整行右缘）。
///
/// egui 是单遍布局：`Ui::min_rect()` 只反映「已经画出来的内容」，气泡里靠后的行
/// （回复引用、评论条）量不到最终气泡宽度。评论条 / 回复块要铺满气泡、整行可点，
/// 必须先在不可见探测 Ui 里量一次，再把正式 Ui 按量到的宽度重画：
/// - 探测阶段（`ui.is_sizing_pass()`）评论条只占自身最小宽度，气泡仍按内容收缩，
///   不会被 `w-full` 式的行撑到 `BUBBLE_MAX`；
/// - 正式绘制时 `max_width` 已经是最终气泡外宽，内部行用 `ui.available_width()`
///   拿到的就是气泡内容宽度。
fn measured_bubble(
    ui: &mut Ui,
    max_width: f32,
    cache_key: u64,
    align_right: bool,
    // 气泡内容在列内的水平对齐：出站带内联键盘的消息用 `Align::Max`，
    // 让「气泡窄、键盘宽」时气泡仍然贴右（列容器）。
    content_align: Align,
    mut add: impl FnMut(&mut Ui, f32),
) -> egui::Rect {
    let avail = ui.available_rect_before_wrap();

    // 1) 探测：不可见 Ui 只跑一次布局。
    //    结果按「消息内容签名 + 可用宽度」缓存，内容没变就只用第一帧那次探测，
    //    既省掉每帧一次多余布局，也避免这条路径每帧都新建 Ui。
    let probe_key = egui::Id::unique((
        "msg-bubble-width",
        cache_key,
        max_width.to_bits(),
        avail.width().to_bits(),
    ));
    let measured = match ui.ctx().data(|data| data.get_temp::<f32>(probe_key)) {
        Some(cached) => cached,
        None => {
            let probe_rect = egui::Rect::from_min_size(avail.min, egui::vec2(max_width, 0.0));
            let width = {
                let mut probe = ui.new_child(
                    egui::UiBuilder::new()
                        // 探测 Ui 与正式 Ui 都用 new_child 默认 salt "child" 时 scope_id 相同，
                        // 内部按 scope_id 派生 id 的控件同一帧注册两次，debug 构建会画红色
                        // "First/Second use of widget ID"（进会话、探测缓存未命中时闪一下）。
                        .id_salt(("msg-bubble-probe", cache_key))
                        .max_rect(probe_rect)
                        .layout(Layout::top_down(content_align))
                        .sizing_pass()
                        .invisible(),
                );
                add(&mut probe, max_width);
                probe.min_rect().width()
            };
            ui.ctx().data_mut(|data| data.insert_temp(probe_key, width));
            width
        }
    };

    // 2) 正式绘制：按量到的外宽摆放（右对齐时右边贴住整行右缘）
    let width = measured.clamp(0.0, max_width.min(avail.width()));
    let rect = egui::Rect::from_min_size(
        egui::pos2(
            if align_right {
                avail.right() - width
            } else {
                avail.left()
            },
            avail.top(),
        ),
        egui::vec2(width, 0.0),
    );
    let used = {
        let mut real = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("msg-bubble", cache_key))
                .max_rect(rect)
                .layout(Layout::top_down(content_align)),
        );
        add(&mut real, width);
        real.min_rect()
    };

    // 推进父 Ui 光标，占掉这一行的高度。
    let advance = egui::Rect::from_min_size(
        egui::pos2(avail.left(), used.top()),
        egui::vec2(
            if align_right {
                avail.width()
            } else {
                used.width()
            },
            used.height(),
        ),
    );
    ui.advance_cursor_after_rect(advance);
    used
}

/// 气泡宽度探测的缓存签名：内容变化（编辑 / 加回应 / 换相册）时换 key，避免用到旧宽度。
fn align_cache_key(msg: &MessageView) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    msg.id.hash(&mut hasher);
    // `msg.text` 只是会话列表预览，测试 / 部分内容部件里可能是空的；
    // 气泡宽度实际按 content 里的正文量，两者都进签名（等长编辑也要换 key）。
    msg.text.hash(&mut hasher);
    msg.content.kind().hash(&mut hasher);
    msg.content.plain_text().hash(&mut hasher);
    msg.date.hash(&mut hasher);
    msg.album_id.hash(&mut hasher);
    msg.reactions.len().hash(&mut hasher);
    msg.reactions_are_tags.hash(&mut hasher);
    // 计数 / 选中态会改药丸宽度（数字位数、选中底色），形态没变也要换 key：
    // 别的客户端点回应后 `updateMessageInteractionInfo` 只改计数，不重算就会沿用旧宽度。
    for reaction in &msg.reactions {
        reaction.count.hash(&mut hasher);
        reaction.chosen.hash(&mut hasher);
        reaction.paid.hash(&mut hasher);
        reaction.custom_emoji_id.hash(&mut hasher);
        reaction.emoji.hash(&mut hasher);
        reaction.recent_senders.len().hash(&mut hasher);
        reaction.shows_count().hash(&mut hasher);
    }
    // 观看数 / 已编辑 / 署名 / 已读对勾都会改状态行宽度（内联时直接撑宽气泡）。
    msg.views.hash(&mut hasher);
    msg.edited.hash(&mut hasher);
    msg.signature.hash(&mut hasher);
    // 引用块 / 评论条会出现得比正文晚（TDLib 的 reply_info 是后续 update）：
    // 不参与签名的话，探针会一直用旧宽度，评论条一出现就被气泡右缘裁掉。
    msg.reply_to.is_some().hash(&mut hasher);
    if let Some(reply) = &msg.reply_to {
        reply.sender.hash(&mut hasher);
        reply.text.hash(&mut hasher);
        reply.kind.hash(&mut hasher);
        reply.photo.is_some().hash(&mut hasher);
        reply.loading.hash(&mut hasher);
        // 回复 / 引用的正文行数上限不同（1 vs 5），会改气泡高度与宽度探测结果。
        reply.quote.hash(&mut hasher);
    }
    msg.reply_info.is_some().hash(&mut hasher);
    if let Some(info) = &msg.reply_info {
        info.reply_count.hash(&mut hasher);
    }
    msg.forward.is_some().hash(&mut hasher);
    if let Some(forward) = &msg.forward {
        forward.from.hash(&mut hasher);
        forward.original_author.hash(&mut hasher);
    }
    // 发送者名后缀（via bot / guest bot 调用者）会改名称行宽度。
    msg.sender.hash(&mut hasher);
    msg.via_bot_username.hash(&mut hasher);
    msg.guest_bot_caller.hash(&mut hasher);
    // 成员标签会改发送者名行的宽度（尤其是气泡原本由短名字撑宽时）。
    if let Some(tag) = &msg.member_tag {
        tag.text.hash(&mut hasher);
        (tag.rank as u8).hash(&mut hasher);
    }
    msg.inline_keyboard.len().hash(&mut hasher);
    for row in &msg.inline_keyboard {
        for button in row {
            button.text.hash(&mut hasher);
            // 键盘的自然宽度还会受前置自定义 emoji / Buy 角标影响，样式决定配色；
            // 这些都参与「气泡列宽」的缓存签名，避免换键盘后沿用旧宽度。
            button.kind.hash(&mut hasher);
            button.style.hash(&mut hasher);
            button.icon_custom_emoji_id.hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// 气泡宽度探测的缓存签名：消息内容 + 评论入口开关 + 署名规则 + 分组首行 + 摘要状态。
///
/// 发送者名 / 评论条是否显示都会改气泡宽度，这些是 `RowOpts` 与行分组状态，
/// 不在 `MessageView` 里，必须单独进签名，否则换上下文（线程页 / 频道页）会复用错宽度。
fn bubble_cache_key(ui: &egui::Ui, msg: &MessageView, opts: RowOpts, group_start: bool) -> u64 {
    align_cache_key(msg)
        .wrapping_mul(31)
        .wrapping_add(opts.comments_allowed as u64)
        .wrapping_mul(31)
        .wrapping_add(opts.channel_chat as u64)
        .wrapping_mul(31)
        .wrapping_add(opts.show_sender_avatar as u64)
        .wrapping_mul(31)
        .wrapping_add(opts.show_sender_name as u64)
        .wrapping_mul(31)
        .wrapping_add(group_start as u64)
        ^ summary::content_signature(ui.ctx(), msg.id)
}

/// 绘制整段消息列表：自动把连续的相册消息聚成一组交给 media::draw_album。
///
/// app 侧只需要调这一个函数（内部按 prev 做分组、日期分隔与相册合并）。
pub fn rows(ui: &mut Ui, messages: &[MessageView], opts: RowOpts) {
    rows_with_context(ui, messages, opts, None);
}

/// 本帧右键点击的位置，作为右键菜单的锚点。
///
/// 用指针的 `interact_pos`（右键按下/松开的那一点）而不是行矩形中心：一行是整条
/// 消息区的全宽，用 `rect.center()` 会让菜单固定在行的正中，鼠标在行内任何别的位置
/// 右键都会看到菜单「偏出去」——行越宽、越靠边越明显。`interact_pos` 会忽略
/// `PointerGone`，右键期间指针短暂移出视口也拿得到真实点击点；真取不到时退回行中心，
/// 至少保证菜单出现在这一行上。
fn secondary_click_pos(ui: &Ui, rect: egui::Rect) -> Option<egui::Pos2> {
    ui.input(|input| {
        if !input.pointer.secondary_clicked() {
            return None;
        }
        Some(
            input
                .pointer
                .interact_pos()
                .unwrap_or_else(|| rect.center()),
        )
    })
}

fn context_pos(ui: &Ui, rect: egui::Rect, response: &egui::Response) -> Option<egui::Pos2> {
    let ctx = ui.ctx();
    // 这次点击已经由正文里的可跳转实体消费（右击 @用户名 / 链接 / 日期 = 打开资料、
    // 浏览器或复制）：不能再弹消息右键菜单。
    if text::entity_consumed_click(ctx) {
        return None;
    }
    let pointer_pos = ctx.input(|input| {
        input
            .pointer
            .interact_pos()
            .or_else(|| input.pointer.latest_pos())
    });
    // 触控长按期间 egui 把 hovered 只留给拖拽控件（本层是 hover-only），不能只看
    // `response.hovered()`；改为「指针在本行矩形内且本行所在层在最上面」。
    let over_row = response.hovered()
        || pointer_pos.is_some_and(|pos| {
            rect.contains(pos)
                && ctx
                    .layer_id_at(pos)
                    .is_none_or(|layer| layer == response.layer_id)
        });
    if !over_row {
        return None;
    }
    if crate::ui::components::touch::touch_in_frame(ctx) {
        // 触控只认轻点：长按不再弹消息菜单（正文长按仍归 text_selection 选词）。
        // 长按选词后的那一下抬手不算轻点。
        if text_selection::suppress_tap_menu(ctx) {
            return None;
        }
        return crate::ui::components::touch::tap_in_rect(ctx, rect, response.layer_id);
    }
    secondary_click_pos(ui, rect)?;
    Some(pointer_pos.unwrap_or_else(|| rect.center()))
}

pub fn rows_with_context(
    ui: &mut Ui,
    messages: &[MessageView],
    opts: RowOpts,
    on_context: Option<&mut dyn FnMut(i64, egui::Rect, egui::Pos2)>,
) {
    rows_with_context_unread(ui, messages, opts, None, on_context);
}

pub fn rows_with_context_unread(
    ui: &mut Ui,
    messages: &[MessageView],
    opts: RowOpts,
    unread: Option<crate::ui::pages::message::jump::UnreadMarker>,
    on_context: Option<&mut dyn FnMut(i64, egui::Rect, egui::Pos2)>,
) {
    rows_impl(ui, messages, opts, unread, on_context, None);
}

/// 与 [`rows_with_context_unread`] 相同的排版，只额外上报每一行（含相册组）的矩形。
///
/// 评论线程的「点搜索结果跳转」需要知道目标消息画在哪：线程没有虚拟化行窗口，
/// 逐帧重绘后 Rect 就是当前布局的真实位置，滚动到它即可。
pub fn rows_reporting_rects(
    ui: &mut Ui,
    messages: &[MessageView],
    opts: RowOpts,
    on_rect: &mut dyn FnMut(i64, egui::Rect),
) {
    rows_impl(ui, messages, opts, None, None, Some(on_rect));
}

fn rows_impl(
    ui: &mut Ui,
    messages: &[MessageView],
    opts: RowOpts,
    unread: Option<crate::ui::pages::message::jump::UnreadMarker>,
    mut on_context: Option<&mut dyn FnMut(i64, egui::Rect, egui::Pos2)>,
    mut on_rect: Option<&mut dyn FnMut(i64, egui::Rect)>,
) {
    set_avatar_radius(ui, opts.avatar_radius);
    set_bubble_style(ui, opts.bubble_radius, opts.bubble_symmetrical);
    set_metrics(ui, opts.metrics);
    let mut index = 0;
    let mut prev: Option<&MessageView> = None;
    while index < messages.len() {
        let msg = &messages[index];
        let album_id = album_group_id(msg);
        if album_id == 0 {
            if unread.map(|marker| marker.before_message_id) == Some(msg.id) {
                crate::ui::pages::message::jump::unread_separator(
                    ui,
                    unread.map(|marker| marker.count).unwrap_or(0),
                );
            }
            let before = ui.cursor().min.y;
            let next = messages.get(index + 1);
            let nbrs = Neighbors {
                prev,
                next,
                // 未读分隔条 / 上面那条是相册：本条都重新起一组。
                break_before: unread.map(|m| m.before_message_id) == Some(msg.id)
                    || prev.is_some_and(|p| album_group_id(p) != 0),
                break_after: next.is_some_and(|n| {
                    unread.map(|m| m.before_message_id) == Some(n.id) || album_group_id(n) != 0
                }),
            };
            row(ui, msg, nbrs, opts);
            let rect = egui::Rect::from_min_max(
                egui::pos2(ui.min_rect().left(), before),
                egui::pos2(ui.min_rect().right(), ui.cursor().min.y),
            );
            if let Some(callback) = on_rect.as_deref_mut() {
                callback(msg.id, rect);
            }
            if let Some(callback) = on_context.as_deref_mut() {
                // 只监视悬停、不用 `Sense::click()`：整行覆盖层注册在内容之后，
                // 带 click sense 会变成最上层、把图片/视频/回应/内联按钮的点击全部吞掉
                // （媒体查看器打不开就是这条）。右键用全局指针状态 + hover 判定。
                let hit = ui.interact(
                    rect,
                    ui.scope_id().with(("message-context", msg.id)),
                    egui::Sense::hover(),
                );
                if let Some(pos) = context_pos(ui, rect, &hit) {
                    // 右击头像：资料小卡片独占这次右键，不再弹消息菜单。
                    let on_avatar = avatar_swallows_context(ui.ctx(), msg.id, pos);
                    // 触控长按落在正文上：这次长按属于文本选择，不弹消息菜单。
                    let on_text = text_selection::swallows_touch_context(ui.ctx(), msg.id, pos);
                    if !on_avatar && !on_text {
                        callback(msg.id, rect, pos);
                    }
                }
            }
            prev = Some(msg);
            index += 1;
            continue;
        }
        let start = index;
        let mut end = start;
        while end < messages.len() {
            if album_group_id(&messages[end]) == album_id {
                end += 1;
            } else {
                break;
            }
        }
        if unread.map(|marker| marker.before_message_id) == Some(msg.id) {
            crate::ui::pages::message::jump::unread_separator(
                ui,
                unread.map(|marker| marker.count).unwrap_or(0),
            );
        }
        let album: Vec<&MessageView> = messages[start..end].iter().collect();
        let before = ui.cursor().min.y;
        album_row(ui, &album, prev, opts);
        let rect = egui::Rect::from_min_max(
            egui::pos2(ui.min_rect().left(), before),
            egui::pos2(ui.min_rect().right(), ui.cursor().min.y),
        );
        if let Some(callback) = on_rect.as_deref_mut() {
            // 相册组内每条消息都映射到整组矩形（搜索命中任何一张都能滚到）。
            for member in &album {
                callback(member.id, rect);
            }
        }
        if let Some(callback) = on_context.as_deref_mut() {
            // 同单条消息：整行覆盖层只用 hover sense，避免抢走相册格子的点击。
            let hit = ui.interact(
                rect,
                ui.scope_id().with(("album-context", album_id)),
                egui::Sense::hover(),
            );
            if let Some(pos) = context_pos(ui, rect, &hit) {
                // 同单条消息：右击头像让给资料小卡片。
                let on_avatar = avatar_swallows_context(ui.ctx(), msg.id, pos);
                let on_text = text_selection::swallows_touch_context(ui.ctx(), msg.id, pos);
                if !on_avatar && !on_text {
                    callback(msg.id, rect, pos);
                }
            }
        }
        prev = messages.get(end - 1);
        index = end;
    }
    // 转账详情是独立的全局弹窗：消息滚出视口后仍然保留。
    ton_transfer::draw_dialog(ui.ctx());
}

/// 相册行：头像列 + 宫格 + 状态行 + 回应条（组内成员不再逐个 row）。
fn album_row(ui: &mut Ui, album: &[&MessageView], prev: Option<&MessageView>, opts: RowOpts) {
    let Some(first) = album.first().copied() else {
        return;
    };
    let available = ui.available_size_before_wrap();
    if !available.x.is_finite() || !available.y.is_finite() {
        return;
    }
    // 相册在 web 里两侧都算分隔（`isDisplayBreak` 对 album 消息直接返回 true），
    // 所以相册行永远自成一组：名字 / 头像都挂在这一行上，既不继承上一条的分组，
    // 也不让下一条并进来。
    let group_start = true;
    // 同 `row`：先清掉上一行的头像列位置，本条真占列时在下面写回。
    clear_row_avatar(ui);
    set_bubble_style(ui, opts.bubble_radius, opts.bubble_symmetrical);
    if prev.map(|p| day_index(p.date)) != Some(day_index(first.date)) {
        day_separator(ui, first.date);
    }
    // 相册行固定 mb-2 = 8。
    ui.add_space(8.0);
    let album_key = align_cache_key(first)
        .wrapping_mul(31)
        .wrapping_add(opts.comments_allowed as u64)
        .wrapping_mul(31)
        .wrapping_add(opts.channel_chat as u64)
        .wrapping_mul(31)
        .wrapping_add(opts.show_sender_avatar as u64)
        .wrapping_mul(31)
        .wrapping_add(opts.show_sender_name as u64)
        .wrapping_mul(31)
        .wrapping_add(group_start as u64)
        .wrapping_mul(31)
        .wrapping_add(album.len() as u64);
    if first.outgoing {
        let content = if first.inline_keyboard.is_empty() {
            Align::Min
        } else {
            Align::Max
        };
        let bubble = measured_bubble(ui, BUBBLE_MAX, album_key, true, content, |ui, width| {
            album_bubble_block(ui, album, width, None, opts);
        });
        motion::note_bubble_rect(ui.ctx(), first.id, bubble);
    } else {
        ui.horizontal_top(|ui| {
            // 同 `row`：头像列与气泡之间只留显式 8pt。
            ui.spacing_mut().item_spacing.x = 0.0;
            let show_avatar =
                opts.show_avatar_column && (!first.channel_post || opts.show_sender_avatar);
            // 与 `row` 同一条几何：先占住 36pt 头像列，画完气泡再把头像贴到气泡底
            // 头像贴气泡底。相册组的头像挂在组内最下面那条上。
            let slot = show_avatar.then(|| {
                let (slot, _) =
                    ui.allocate_exact_size(egui::vec2(AVATAR, AVATAR), egui::Sense::hover());
                ui.add_space(AVATAR_GAP);
                // 同 `row`：相册气泡左缘紧贴头像列，左下角跟着收小圆角。
                note_row_avatar_slot(ui, slot);
                slot
            });
            // 相册 / 频道媒体和普通气泡共用同一套名称资格（频道身份、媒体、转发都要显示）。
            let album_name = shows_sender_name(first, opts, group_start);
            let name =
                (album_name && !first.sender.trim().is_empty()).then_some(first.sender.as_str());
            let bubble =
                measured_bubble(ui, BUBBLE_MAX, album_key, false, Align::Min, |ui, width| {
                    album_bubble_block(ui, album, width, name, opts);
                });
            motion::note_bubble_rect(ui.ctx(), first.id, bubble);
            if let Some(slot) = slot {
                // 同 `row`：贴整行内容底（含相册下方的内联键盘）。
                let bottom = ui.min_rect().bottom().max(bubble.bottom());
                let avatar_rect = egui::Rect::from_min_size(
                    egui::pos2(slot.left(), (bottom - AVATAR).max(slot.top())),
                    egui::Vec2::splat(AVATAR),
                );
                let avatar_response = ui.interact(
                    avatar_rect,
                    ui.scope_id().with(("message-avatar", first.id)),
                    egui::Sense::click(),
                );
                note_avatar_rect(ui.ctx(), first.id, avatar_rect);
                if first.sender_deleted {
                    // 发送者已注销 / 空账户：消息行头像画幽灵图标
                    crate::ui::components::avatars::paint_deleted(
                        ui,
                        avatar_rect,
                        opts.avatar_radius,
                    );
                } else {
                    crate::ui::components::avatars::paint(
                        ui,
                        avatar_rect,
                        &first.sender,
                        first.accent,
                        first.sender_photo.as_ref(),
                        opts.avatar_radius,
                        false,
                        crate::tdlib::queue::Priority::Normal,
                    );
                }
                if avatar_response.clicked() && first.sender_id != 0 {
                    emit_message_event(
                        ui.ctx(),
                        MessageUiEvent::SenderProfile {
                            sender_id: first.sender_id,
                        },
                    );
                } else if ui.input(|input| {
                    input.pointer.secondary_clicked()
                        && input
                            .pointer
                            .interact_pos()
                            .is_some_and(|pos| avatar_rect.expand(2.0).contains(pos))
                }) && first.sender_id != 0
                {
                    emit_message_event(
                        ui.ctx(),
                        MessageUiEvent::SenderCard {
                            sender_id: first.sender_id,
                            anchor: avatar_rect,
                        },
                    );
                }
            }
        });
    }
}

/// 相册气泡：宫格、发送者 / 引用 / 转发、说明、状态行、回应和评论条都装在
/// 同一个气泡里。相册同样放在气泡容器内，让宫格、头部信息、说明和状态行共享底色与布局。
fn album_bubble_block(
    ui: &mut Ui,
    album: &[&MessageView],
    max: f32,
    sender_name: Option<&str>,
    opts: RowOpts,
) -> egui::Rect {
    let Some(first) = album.first().copied() else {
        return egui::Rect::NOTHING;
    };
    let fill = bubble_fill(first);
    // 文件 / 音频相册不是出血媒体：卡片和单文件气泡一样四周留 8pt，顶部也留 8，
    // 否则下载按钮会贴到气泡右缘、卡片会贴顶。照片相册仍贴 2pt 内缘让宫格出血。
    let inset = if media::album_is_stacked(album) {
        BUBBLE_TEXT_PAD_X
    } else {
        BUBBLE_MEDIA_INSET_X
    };
    // 照片相册没有说明文字、下方也没有内容时，状态行压在宫格右下角，气泡底部只留内缘。
    let tight_bottom = album_status_over_image(ui, album, opts.comments_allowed);
    let draw = |ui: &mut egui::Ui| -> egui::Rect {
        egui::Frame::new()
            .fill(fill)
            .shadow(theme::glass_shadow())
            .inner_margin(egui::Margin {
                left: inset as i8,
                right: inset as i8,
                top: inset as i8,
                bottom: if tight_bottom { inset as i8 } else { 6 },
            })
            .corner_radius(bubble_corner(ui, first.outgoing))
            .show(ui, |ui| {
                album_bubble_content(ui, max - inset * 2.0, album, sender_name, opts);
            })
            .response
            .rect
    };
    let rect = if first.outgoing {
        theme::with_self_bubble_text(|| draw(ui))
    } else {
        draw(ui)
    };
    // 相册的内联键盘同样排在相册气泡**外面**的下方（一处）。
    inline_keyboard(ui, first);
    rect
}

fn album_bubble_content(
    ui: &mut Ui,
    max_width: f32,
    album: &[&MessageView],
    sender_name: Option<&str>,
    opts: RowOpts,
) {
    let Some(first) = album.first().copied() else {
        return;
    };
    let width = max_width.max(120.0).min(ui.available_width());
    // 文件相册的外框已经按 8pt 文字内缩；照片相册外框只留 2pt，文字行再缩到 8pt。
    let stacked = media::album_is_stacked(album);
    let overlay_status = album_status_over_image(ui, album, opts.comments_allowed);
    let text_pad = if stacked {
        0.0
    } else {
        (BUBBLE_TEXT_PAD_X - BUBBLE_MEDIA_INSET_X).max(0.0)
    };
    ui.allocate_ui_with_layout(egui::vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let has_header =
            sender_name.is_some() || first.reply_to.is_some() || first.forward.is_some();
        if has_header && !stacked {
            ui.add_space(4.0);
        }
        if let Some(name) = sender_name {
            indented(ui, text_pad, |ui| draw_sender_name(ui, first, name));
        }
        if first.reply_to.is_some() {
            indented(ui, text_pad, |ui| reply_block(ui, first));
        }
        if first.forward.is_some() {
            indented(ui, text_pad, |ui| forward_block(ui, first));
        }
        media::draw_album_in_bubble(ui, album);
        // 媒体内容的顺序：说明文字 → 回应 → 时间。
        // 回应在时间上方，时间按「末行放得下就贴末行、放不下才另起一行」落位。
        let mut reactions_row = None;
        if !first.reactions.is_empty() {
            indented(ui, text_pad, |ui| {
                reactions_row = reactions_bar(ui, first);
            });
        }
        // 没有说明文字的照片相册：时间胶囊压在宫格右下角。
        let chip_rect = overlay_status
            .then(|| {
                ui.ctx()
                    .data(|data| data.get_temp::<egui::Rect>(album_rect_id(first.id)))
            })
            .flatten();
        let chip_drawn = chip_rect.is_some_and(|rect| paint_status_chip(ui, rect, first, opts));
        if chip_drawn {
            // 胶囊已画在相册上
        } else if let Some(row) = reactions_row {
            status_after_row(ui, first, row, text_pad, None, opts);
        } else {
            status_after_body(
                ui,
                first,
                text_pad,
                first.inline_keyboard.is_empty(),
                None,
                opts,
            );
        }
        if show_comments_bar(first, opts.comments_allowed) {
            indented(ui, text_pad, |ui| {
                comments_bar(ui, first, opts.comments_allowed)
            });
        }
    });
}

/// 内容部件分派：按固定顺序询问各部件，第一个命中的绘制。
pub(crate) fn draw_all(ui: &mut Ui, msg: &MessageView, opts: RowOpts) {
    draw_all_with(ui, msg, opts, None);
}

/// [`draw_all`] 的可选正文覆盖版本。
///
/// `text_override`：译文原位替换（`settings.translate.mode = 2`）。只换正文，
/// 引用 / 转发 / 回应 / 内联键盘 / 附件仍用原消息；不再复制整条消息（H11）。
fn draw_all_with(ui: &mut Ui, msg: &MessageView, opts: RowOpts, text_override: Option<&str>) {
    if ton_transfer::draw(ui, msg) {
        return;
    }
    if service::draw(ui, msg, opts) {
        return;
    }
    if rich::draw(ui, msg) {
        return;
    }
    // 正文覆盖只对文本消息生效（调用点已按 `MessageContent::Text` 过滤）。
    if let Some(text) = text_override.filter(|_| matches!(msg.content, MessageContent::Text(_))) {
        if text::draw_translated(ui, &text_only_copy(msg, text)) {
            return;
        }
    }
    if text::draw(ui, msg) {
        return;
    }
    if media::draw(ui, msg) {
        return;
    }
    if sticker::draw(ui, msg) {
        return;
    }
    if voice::draw(ui, msg) {
        return;
    }
    if file::draw(ui, msg) {
        return;
    }
    if contact::draw(ui, msg) {
        return;
    }
    if location::draw(ui, msg) {
        return;
    }
    if poll::draw(ui, msg) {
        return;
    }
    if call::draw(ui, msg) {
        return;
    }
    if raw::draw(ui, msg) {
        return;
    }
    // 兜底：未知内容
    ui.label(
        RichText::new(format!("[{}]", msg.content.kind()))
            .size(12.0)
            .color(theme::text_muted()),
    );
}

/// 译文原位替换用的最小消息副本。
///
/// `text::draw` 只读 `id` 与 `content`，所以这里只构造这两项（正文换成译文、
/// 清掉原始实体与链接预览），其余字段保持默认值。
///
/// H11：不再 `clone()` 整条 `MessageView`——它带内联键盘 / 回应 / 贴纸 / 附件等
/// 大字段，而文本部件一个都不读；复制成拥有所有权的消息，只是因为
/// `text::draw` 按 `&MessageView` 取正文。
fn text_only_copy(msg: &MessageView, text: &str) -> MessageView {
    MessageView {
        id: msg.id,
        // `text::draw` 当前不读 `msg.text`，但旧副本里它同样是译文：
        // 保留一份，避免以后文本部件改读该字段时行为漂移。
        text: text.to_string(),
        content: MessageContent::Text(TextContent {
            text: text.to_string(),
            // 译文没有对应的 textEntity，也不该再挂原文的预览卡（同旧 clone）。
            preview: None,
            entities: Vec::new(),
        }),
        ..Default::default()
    }
}

/// 内联键盘：排在气泡**外面**的下方
/// 铺满整条消息列宽。配色 / 几何 / 换行 / Buy 角标见 [`inline_keyboard`] 模块。
///
/// 气泡宽度的「自然宽」里已经含了键盘宽度（见 `bubble_block` 与
/// `inline_keyboard::natural_width_of`），所以窄键盘不会把气泡撑宽，宽键盘也不会被裁。
fn inline_keyboard(ui: &mut Ui, msg: &MessageView) {
    inline_keyboard::draw(ui, msg);
}

fn bubble_block(
    ui: &mut Ui,
    msg: &MessageView,
    max: f32,
    sender_name: Option<&str>,
    comments_allowed: bool,
    opts: RowOpts,
) -> egui::Rect {
    match msg.shape() {
        // 单条媒体（无说明文字）也套气泡：和相册 / 带说明文字的媒体一致，
        // 发送者名 / 引用块 / 转发条才有气泡底可依附。
        // 媒体贴着气泡内缘（左右上下各 2pt），时间等状态行压在图上。
        Shape::Media => {
            media_bubble_block(ui, msg, max, sender_name, comments_allowed, opts);
            ui.min_rect()
        }
        Shape::FullWidth | Shape::Standalone => {
            content_column(ui, max, msg, comments_allowed, None, false, opts);
            draw_inline_translation(ui, msg.id);
            inline_keyboard(ui, msg);
            ui.min_rect()
        }
        // 带说明文字的媒体：媒体本体贴到气泡左右边缘（圆角只切顶部），
        // 说明 / 时间 / 发送者名等文字各自保留 8pt 内缩。这样媒体上缘与气泡
        // 同宽、同圆角圆心，不会再出现「媒体缩在气泡里、内外两层圆角错位」。
        _ if matches!(msg.content, MessageContent::Media(_)) => {
            media_bubble_block(ui, msg, max, sender_name, comments_allowed, opts)
        }
        _ => {
            // 气泡 px-2 py-1.5（8/6）、圆角默认 12、shadow-sm、无描边。
            // 富文本消息里的媒体块要出血到气泡边缘（媒体 padding 0，块内水平
            // padding 只作用于文本块），所以水平内边距交给 `rich::draw` 按块类型给，
            // 气泡这里不再重复缩进。
            let rich = matches!(msg.content, MessageContent::Rich(_));
            // 「消息整体比例缩放」同时作用于内边距（字号在 text.rs 里按同一系数放大）。
            let scale = layout_scale(ui);
            let pad_y = (6.0 * scale).round() as i8;
            let pad_x = (BUBBLE_TEXT_PAD_X * scale).round() as i8;
            let margin = if rich {
                egui::Margin::symmetric(0, pad_y)
            } else if matches!(msg.content, MessageContent::File(_)) {
                // 单文件 / 音频卡：顶部与左右同留 8pt（默认 6 会让卡片贴着气泡上缘）。
                egui::Margin {
                    left: pad_x,
                    right: pad_x,
                    top: pad_x,
                    bottom: pad_y,
                }
            } else {
                egui::Margin::symmetric((8.0 * scale).round() as i8, pad_y)
            };
            let inner_max = if rich { max } else { max - 16.0 };
            let fill = bubble_fill(msg);
            // 原位替换（settings.translate.mode = 2）：只对文本消息替换正文，媒体等保持原样并走附加块。
            let replace_text = crate::ui::pages::message::translation::text_for(ui.ctx(), msg.id)
                .filter(|_| {
                    crate::ui::pages::message::translation::mode(ui.ctx()) == 2
                        && matches!(msg.content, MessageContent::Text(_))
                });
            // H11：原位替换不再每帧整份 clone 一份 `MessageView`——译文作为正文覆盖
            // 参数传进绘制链（`content_column` → `draw_all_with` → `text::draw`），
            // 引用 / 转发 / 回应 / 内联键盘等仍取原消息的字段。
            let text_override = replace_text.as_deref();
            let draw = |ui: &mut egui::Ui| -> egui::Rect {
                egui::Frame::new()
                    .fill(fill)
                    .shadow(theme::glass_shadow())
                    .inner_margin(margin)
                    .corner_radius(bubble_corner(ui, msg.outgoing))
                    .show(ui, |ui| {
                        if let Some(name) = sender_name {
                            if rich {
                                indented(ui, rich::PAD_X, |ui| draw_sender_name(ui, msg, name));
                            } else {
                                draw_sender_name(ui, msg, name);
                            }
                        }
                        content_column(
                            ui,
                            inner_max,
                            msg,
                            comments_allowed,
                            text_override,
                            true,
                            opts,
                        );
                        draw_inline_translation(ui, msg.id);
                    })
                    .response
                    .rect
            };
            // 自己消息：绿底 + gray-900 深色文字。
            let rect = if msg.outgoing {
                theme::with_self_bubble_text(|| draw(ui))
            } else {
                draw(ui)
            };
            // 内联键盘在气泡**外面**。
            inline_keyboard(ui, msg);
            rect
        }
    }
}

/// 附加译文块（settings.translate.mode = 1）：气泡内正文下方一行分隔线 + 语言标签 + 译文。
fn draw_inline_translation(ui: &mut egui::Ui, message_id: i64) {
    if crate::ui::pages::message::translation::mode(ui.ctx()) != 1 {
        return;
    }
    let Some(text) = crate::ui::pages::message::translation::text_for(ui.ctx(), message_id) else {
        return;
    };
    let label = crate::ui::pages::message::translation::target_label(ui.ctx());
    if crate::ui::pages::message::translation::draw_inline(ui, message_id, &text, &label) {
        emit_message_event(ui.ctx(), MessageUiEvent::RemoveTranslation(message_id));
    }
}

/// 带说明文字的媒体气泡。
///
/// 和普通气泡的区别只在水平内边距：普通气泡四边都留 8/6，媒体气泡让图片/视频
/// 横向铺满气泡，由媒体自己的顶部圆角和气泡外圆角重合。文字行（发送者名、
/// 回复 / 转发、说明、状态、回应）再单独缩进 [BUBBLE_TEXT_PAD_X]。
fn media_bubble_block(
    ui: &mut Ui,
    msg: &MessageView,
    max: f32,
    sender_name: Option<&str>,
    comments_allowed: bool,
    opts: RowOpts,
) -> egui::Rect {
    let fill = bubble_fill(msg);
    // 没有说明文字、也没有下方内容（回应 / 内联键盘 / 评论条 / 译文）的媒体：
    // 状态行压在图片上，气泡底部只留 2pt 内缘，图片贴着气泡下缘。
    let tight_bottom = media_status_over_image(ui, msg, comments_allowed);
    let draw = |ui: &mut Ui| -> egui::Rect {
        egui::Frame::new()
            .fill(fill)
            .shadow(theme::glass_shadow())
            // 顶部与左右都直接留 2pt；内媒体半径再按 12 - 2 = 10 缩进，
            // 两圈圆角的圆心重合。
            .inner_margin(egui::Margin {
                left: BUBBLE_MEDIA_INSET_X as i8,
                right: BUBBLE_MEDIA_INSET_X as i8,
                top: BUBBLE_MEDIA_INSET_X as i8,
                bottom: if tight_bottom {
                    BUBBLE_MEDIA_INSET_X as i8
                } else {
                    6
                },
            })
            .corner_radius(bubble_corner(ui, msg.outgoing))
            .show(ui, |ui| {
                // 内层可用宽度先扣掉左右 2pt，避免 Frame 的 margin 再把气泡
                // 撑出 probe / incoming 两条路径的 4pt 宽度差。
                media_bubble_content(
                    ui,
                    max - BUBBLE_MEDIA_INSET_X * 2.0,
                    msg,
                    sender_name,
                    comments_allowed,
                    opts,
                );
                draw_inline_translation(ui, msg.id);
            })
            .response
            .rect
    };
    let rect = if msg.outgoing {
        theme::with_self_bubble_text(|| draw(ui))
    } else {
        draw(ui)
    };
    // 媒体气泡的内联键盘也在气泡外面（一处）。
    inline_keyboard(ui, msg);
    rect
}

/// 单条媒体本帧矩形的 ctx 键：`media::draw` 写入，外壳读出后把状态行压到图上。
fn media_rect_id(message_id: i64) -> egui::Id {
    egui::Id::unique(("msg-media-rect", message_id))
}

/// 相册本帧整块矩形的 ctx 键：`media::draw_album_in_bubble` 写入（按组内首条 id）。
fn album_rect_id(message_id: i64) -> egui::Id {
    egui::Id::unique(("msg-album-rect", message_id))
}

/// 无说明文字的媒体：状态行是否要压在图片上。
///
/// 只有「图片下面什么都没有」时才这样；有说明文字 / 回应 /
/// 内联键盘 / 评论条 / 译文时仍按原逻辑把状态行排在图片下方。
fn media_status_over_image(ui: &Ui, msg: &MessageView, comments_allowed: bool) -> bool {
    let _ = (ui, comments_allowed);
    matches!(
        &msg.content,
        MessageContent::Media(media) if media.caption.trim().is_empty()
    )
}

/// 把状态行（时间 / 观看数 / 署名 / 发送状态）压在媒体右下角，垫一层半透明黑底。
fn paint_media_status_on_image(ui: &mut Ui, msg: &MessageView, opts: RowOpts) -> bool {
    let Some(rect) = ui
        .ctx()
        .data(|data| data.get_temp::<egui::Rect>(media_rect_id(msg.id)))
    else {
        return false;
    };
    paint_status_chip(ui, rect, msg, opts)
}

/// 在给定矩形（图片 / 视频 / 贴纸 / 相册）右下角画状态行胶囊。
///
/// 返回是否真的画出：媒体窄到放不下胶囊时由调用方回退到下方状态行，
/// 避免小贴纸 / 小图完全丢失时间。
fn paint_status_chip(ui: &mut Ui, rect: egui::Rect, msg: &MessageView, opts: RowOpts) -> bool {
    let meta = StatusMeta::measure_over_media(ui, msg, opts);
    let pad_x = 6.0;
    let pad_y = 3.0;
    let chip_w = meta.width + pad_x * 2.0;
    let chip_h = STATUS_H + pad_y * 2.0;
    // 图片比状态行还窄时画不下：这时宁可保留状态行在下方（调用方会走另一条路径）。
    if chip_w > rect.width() - 8.0 {
        return false;
    }
    let chip = egui::Rect::from_min_size(
        egui::pos2(rect.right() - 8.0 - chip_w, rect.bottom() - 8.0 - chip_h),
        egui::vec2(chip_w, chip_h),
    );
    ui.painter().rect_filled(
        chip,
        // 胶囊：圆角随高度取满，和 Unigram MessageServiceCornerRadius 的圆头一致。
        egui::CornerRadius::same(255),
        egui::Color32::from_black_alpha(64),
    );
    meta.paint(ui, msg, chip.left() + pad_x, chip.center().y);
    true
}

/// 相册：状态行是否要压在宫格上（没有说明文字、下方也没有任何内容时）。
fn album_status_over_image(ui: &Ui, album: &[&MessageView], comments_allowed: bool) -> bool {
    let _ = (ui, comments_allowed);
    if album.is_empty() {
        return false;
    }
    // 文件 / 音频相册是竖排卡片，内容在卡片里，状态行仍排在下方。
    if crate::ui::pages::message::media::album_is_stacked(album) {
        return false;
    }
    !album.iter().any(|msg| {
        matches!(&msg.content, MessageContent::Media(media) if !media.caption.trim().is_empty())
    })
}

/// 媒体气泡内部：媒体左右各让 2pt，其余文字行相对气泡外缘缩 8pt。
fn media_bubble_content(
    ui: &mut Ui,
    max_width: f32,
    msg: &MessageView,
    sender_name: Option<&str>,
    comments_allowed: bool,
    opts: RowOpts,
) {
    let overlay_status = media_status_over_image(ui, msg, comments_allowed);
    let has_header = sender_name.is_some() || msg.reply_to.is_some() || msg.forward.is_some();
    // 媒体气泡按媒体自身显示宽度收缩：小图 / 竖图不该被撑到 70% 上限、
    // 右边留一大片空白。头部（发送者名 / 引用块）和评论条各自给一个最小宽度。
    let natural = crate::ui::pages::message::media::natural_width(msg, max_width, media_factor(ui))
        .unwrap_or(max_width);
    let min_width = if show_comments_bar(msg, comments_allowed) {
        220.0
    } else if has_header {
        180.0
    } else {
        120.0
    };
    // 带内联键盘的媒体气泡在 是 `width: 100%`（键盘把列撑宽，气泡跟着铺满）：
    // 否则「小图 + 长键盘」时键盘悬在气泡右侧外面。没有键盘时仍按媒体自然宽收缩。
    let width = if msg.inline_keyboard.is_empty() {
        natural.max(min_width)
    } else {
        max_width
    }
    .min(max_width)
    .min(ui.available_width());
    // 外框已经让出 2pt；文字总缩进仍保持 8pt。
    let text_pad = (BUBBLE_TEXT_PAD_X - BUBBLE_MEDIA_INSET_X).max(0.0);
    ui.allocate_ui_with_layout(egui::vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        // 全局 item_spacing.y 是 6；这里用显式间距控制顶缘，否则 `add_space(2)`
        // 后面还会再吃一次 6pt，顶部实际会空出 8pt。
        ui.spacing_mut().item_spacing.y = 0.0;
        let has_header = sender_name.is_some() || msg.reply_to.is_some() || msg.forward.is_some();
        if has_header {
            // 外框已经留 2pt；头信息再补 4pt，合计保持普通气泡的 6pt。
            ui.add_space(4.0);
        }
        if let Some(name) = sender_name {
            indented(ui, text_pad, |ui| draw_sender_name(ui, msg, name));
        }
        if msg.reply_to.is_some() {
            indented(ui, text_pad, |ui| reply_block(ui, msg));
        }
        if msg.forward.is_some() {
            indented(ui, text_pad, |ui| forward_block(ui, msg));
        }
        // 摘要块在媒体**上方**（把 MessageSummary 插在 Panel.Children[0]）：
        // 回复引用样式（左侧品牌竖条 + 标题 + 摘要正文），点它切回原文。
        if summary::has_header(ui.ctx(), msg.id) {
            indented(ui, text_pad, |ui| {
                summary::header(ui, msg.id);
            });
            ui.add_space(6.0);
        }
        // 单条媒体由 media::draw 自己处理 caption 的 8pt 左右缩进与顶部圆角。
        draw_all(ui, msg, opts);
        // 媒体内容的顺序：说明文字 → 回应 → 时间。
        // 回应在时间上方，时间按「末行放得下就贴末行、放不下才另起一行」落位。
        let mut reactions_row = None;
        if !msg.reactions.is_empty() {
            indented(ui, text_pad, |ui| {
                reactions_row = reactions_bar(ui, msg);
            });
        }
        // 纯图片 / 视频（无说明文字）：状态胶囊压在媒体右下角；窄到放不下胶囊时
        // 回退到底部状态行，不能让时间直接消失。
        let chip_drawn = overlay_status && paint_media_status_on_image(ui, msg, opts);
        if chip_drawn {
            // 胶囊已画在媒体上
        } else if let Some(row) = reactions_row {
            // 末行是回应条：时间能放在这一行右侧就同行，放不下才换行。
            status_after_row(ui, msg, row, text_pad, None, opts);
        } else {
            // 媒体气泡没有外层 8pt 内边距，状态行要自己让开右边，避免贴边。
            status_after_body(
                ui,
                msg,
                text_pad,
                msg.inline_keyboard.is_empty(),
                None,
                opts,
            );
        }
        if show_comments_bar(msg, comments_allowed) {
            indented(ui, text_pad, |ui| comments_bar(ui, msg, comments_allowed));
        }
    });
}

/// 在媒体气泡里给一行文字左右各留 `pad`，同时保持原 Ui 的可用宽度上限。
fn indented(ui: &mut Ui, pad: f32, add: impl FnOnce(&mut Ui)) -> egui::Rect {
    let available = ui.available_width();
    ui.horizontal(|ui| {
        ui.add_space(pad);
        ui.vertical(|ui| {
            ui.set_max_width((available - pad * 2.0).max(1.0));
            add(ui);
            // 返回内容自身的矩形（不是布局占位）：回应条 / 文字行的真实右缘。
            ui.min_rect()
        })
        .inner
    })
    .inner
}

/// 气泡内发送者名（.msg-sender-name：text-xs font-semibold，点名字开资料）。
///
/// 取色走 [`theme::peer_accent_color`]（发送者 accent；无 accent 才回退链接蓝）。
/// 群组消息的成员标签挂在同一行右端（16 高、
/// 圆角 8、11 号字、左右 4pt 内边距，与名字隔 8pt）。
fn draw_sender_name(ui: &mut Ui, msg: &MessageView, name: &str) {
    let name_color = theme::peer_accent_color(Some(msg.accent));
    let rich = RichText::new(sender_display_label(msg, name))
        .size(12.0)
        .strong()
        .color(name_color);
    let Some(tag) = msg
        .member_tag
        .as_ref()
        .filter(|tag| !tag.text.trim().is_empty())
    else {
        let response = ui.add(egui::Label::new(rich).sense(egui::Sense::click()));
        ui.add_space(1.0);
        if response.clicked() && msg.sender_id != 0 {
            emit_message_event(
                ui.ctx(),
                MessageUiEvent::SenderProfile {
                    sender_id: msg.sender_id,
                },
            );
        }
        return;
    };

    const TAG_HEIGHT: f32 = 16.0;
    const TAG_GAP: f32 = 8.0;
    const TAG_PAD_X: f32 = 4.0;
    const ROW_HEIGHT: f32 = 18.0;
    /// 标签过长时给发送者名保留的最小宽度，超出部分由标签自身省略。
    const NAME_MIN_W: f32 = 24.0;

    let (tag_bg, tag_fg) = member_tag_colors(tag.rank);
    let available = ui.available_width();
    let max_tag_w = (available - TAG_GAP - NAME_MIN_W).max(TAG_HEIGHT);
    let mut tag_job = egui::text::LayoutJob::single_section(
        tag.text.clone(),
        egui::TextFormat {
            font_id: egui::FontId::proportional(11.0),
            color: tag_fg,
            ..Default::default()
        },
    );
    tag_job.wrap.max_width = (max_tag_w - TAG_PAD_X * 2.0).max(0.0);
    tag_job.wrap.max_rows = 1;
    tag_job.wrap.break_anywhere = true;
    tag_job.wrap.overflow_character = Some('…');
    let tag_galley = ui.painter().layout_job(tag_job);
    let tag_w = (tag_galley.size().x + TAG_PAD_X * 2.0)
        .min(max_tag_w)
        .max(TAG_HEIGHT);
    let natural_name = egui::WidgetText::from(rich.clone())
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::FontId::proportional(12.0),
        )
        .size()
        .x;
    let natural = natural_name + TAG_GAP + tag_w;
    let row_w = if ui.is_sizing_pass() {
        natural
    } else if available.is_finite() {
        available.max(natural.min(available))
    } else {
        natural
    };
    let (row, _) = ui.allocate_exact_size(egui::vec2(row_w, ROW_HEIGHT), egui::Sense::hover());
    let name_w = (row.width() - tag_w - TAG_GAP).max(0.0);
    let name_rect = egui::Rect::from_min_size(row.min, egui::vec2(name_w, row.height()));
    let mut name_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("msg-sender-name", msg.id))
            .max_rect(name_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let response = name_ui.add(
        egui::Label::new(rich)
            .truncate()
            .sense(egui::Sense::click()),
    );
    let badge = egui::Rect::from_min_size(
        egui::pos2(row.right() - tag_w, row.center().y - TAG_HEIGHT * 0.5),
        egui::vec2(tag_w, TAG_HEIGHT),
    );
    if tag.rank != crate::store::member_tags::MemberTagRank::Member {
        ui.painter()
            .rect_filled(badge, egui::CornerRadius::same(8), tag_bg);
    }
    let tag_pos = badge.center() - tag_galley.size() * 0.5;
    ui.painter().galley(tag_pos, tag_galley, tag_fg);
    ui.add_space(1.0);
    if response.clicked() && msg.sender_id != 0 {
        emit_message_event(
            ui.ctx(),
            MessageUiEvent::SenderProfile {
                sender_id: msg.sender_id,
            },
        );
    }
}

/// 发送者名附加 Unigram 的 via bot / guest bot 调用者后缀：
/// 「名称 给 调用者 通过 @bot」（没有对应字段时保持原名）。
fn sender_display_label(msg: &MessageView, name: &str) -> String {
    let mut label = name.to_owned();
    if let Some(caller) = msg
        .guest_bot_caller
        .as_deref()
        .map(str::trim)
        .filter(|caller| !caller.is_empty())
    {
        let connector = crate::i18n::tr("GuestBotFor", "给");
        let connector = connector.trim();
        if !connector.is_empty() {
            label.push_str(&format!(" {connector} {caller}"));
        }
    }
    if let Some(bot) = msg
        .via_bot_username
        .as_deref()
        .map(str::trim)
        .map(|bot| bot.trim_start_matches('@'))
        .filter(|bot| !bot.is_empty())
    {
        let connector = crate::i18n::tr("ViaBot", "通过");
        let connector = connector.trim();
        if !connector.is_empty() {
            label.push_str(&format!(" {connector} @{bot}"));
        }
    }
    label
}

/// 成员标签的胶囊底色 / 文字色（普通成员无底色）。
fn member_tag_colors(
    rank: crate::store::member_tags::MemberTagRank,
) -> (egui::Color32, egui::Color32) {
    use crate::store::member_tags::MemberTagRank;
    match rank {
        MemberTagRank::Owner => (theme::member_tag_owner_bg(), theme::member_tag_owner_text()),
        MemberTagRank::Admin => (theme::member_tag_admin_bg(), theme::member_tag_admin_text()),
        MemberTagRank::Member => (egui::Color32::TRANSPARENT, theme::member_tag_member()),
    }
}

/// 评论条是否出现：消息要是频道帖子且带 reply_info，会话还要有评论区（关联讨论组）。
///
/// 会话一级的判断不能省：TDLib 的 `reply_info` 同时覆盖评论区和频道私信
/// （`messageReplyInfo` 没带 `messageReplies.comments` 标记），只按消息判断会在
/// 「只开了私信、没有讨论组」的频道里给出点进去就报「没有评论区」的假入口。
fn show_comments_bar(msg: &MessageView, comments_allowed: bool) -> bool {
    comments_allowed && msg.channel_post && msg.reply_info.is_some()
}

/// 评论条文案：
/// `ReplyCount > 0 ? Declension(Strings.R.Comments, ReplyCount) : Strings.LeaveAComment`。
///
/// 有评论 → （中文「{0} 条评论」），没有 → `LeaveAComment`（「留言」）。
/// 语言包把 TDLib 的 pluralized 条目折叠在**基键**下（`Comments`，不带 `_other`），
/// 与 service 消息的复数策略一致；语言包里没有 `lng_comments_open_*`
/// （「查看 N 条评论 / 发表评论」那种说法），不要用。
fn comments_bar_label(count: i32) -> String {
    // 负数 = TDLib 的「评论数未知」（实际 `24 comments` → `-1 replies`）：不能当成
    // 0 条，否则已知有评论的帖子会在交互更新后显示「留言」。未知时
    // 单数 `Comment`（「评论」）显示，等真正的计数回来再换成「N 条评论」。
    if count > 0 {
        crate::i18n::tr("Comments", "{0} Comments").replace("{0}", &count.to_string())
    } else if count < 0 {
        crate::i18n::tr("Comment", "评论")
    } else {
        crate::i18n::tr("LeaveAComment", "Leave a comment")
    }
}

/// 频道帖子底部评论条：评论数 / 「留言」+ 右箭头。
/// 点击进入该帖子的评论线程。文案见 [comments_bar_label]。
///
/// 宽度：评论条是气泡里的块级行，要铺满气泡内容宽度，但**不能反过来
/// 把气泡撑到 `max-w-[70%]`**——直接用 `ui.available_width()` 会让每条带评论条的频道
/// 箭头」这一最小宽度参与撑宽气泡，与 `w-full` 子元素只贡献
/// min-content 的收缩规则一致。
fn comments_bar(ui: &mut Ui, msg: &MessageView, comments_allowed: bool) {
    if !show_comments_bar(msg, comments_allowed) {
        return;
    }
    let Some(info) = msg.reply_info.as_ref() else {
        return;
    };
    if matches!(msg.shape(), Shape::Centered | Shape::Standalone) {
        return;
    }
    // 不要在这里 `.max(0)`：负数在 TDLib 里表示「评论数未知」，抹成 0 会把
    // 已知有评论的帖子显示成「留言」（见 [comments_bar_label]）。
    let label = comments_bar_label(info.reply_count);
    let height = 26.0;
    // 先量文案（不换行）：评论条最小宽度必须放得下图标 + 文案 + 箭头。
    let galley = ui.painter().layout_no_wrap(
        label,
        egui::FontId::proportional(13.0),
        egui::Color32::PLACEHOLDER,
    );
    // 左图标：中心 left+9、16pt 见方，文字从图标右缘再让 6。
    const TEXT_LEFT: f32 = 23.0;
    // 右侧预留：箭头 16 + 右边距 9 + 与文字的间距 6。
    const RESERVED_RIGHT: f32 = 23.0;
    let min_width = TEXT_LEFT + galley.size().x + RESERVED_RIGHT;
    // 探针（sizing pass）里只占自身最小宽度：评论条是块级行，铺满气泡要等
    // `measured_bubble` 量出最终宽度后由正式绘制来做；这里若也铺满，带评论条的
    // 正式绘制时 Ui 的可用宽度就是气泡内容宽度，整行（含右侧空白）都可点。
    let width = if ui.is_sizing_pass() {
        min_width
    } else {
        ui.available_width().max(min_width)
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(8),
            if theme::is_dark() {
                egui::Color32::from_white_alpha(13)
            } else {
                egui::Color32::from_black_alpha(10)
            },
        );
    }
    let icon_color = if response.hovered() {
        theme::brand()
    } else {
        theme::text_muted()
    };
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 9.0, rect.center().y),
        egui::Vec2::splat(16.0),
    );
    crate::ui::components::tgico::paint(ui, "comments", icon_rect, icon_color);
    let chevron_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 9.0, rect.center().y),
        egui::Vec2::splat(16.0),
    );
    crate::ui::components::icons::paint(
        ui,
        crate::ui::components::icons::Icon::ChevronRight,
        chevron_rect,
        icon_color,
    );
    // 宽度已按文案量过，文案不再换行；hover 时文字转品牌色。
    ui.painter().galley(
        egui::pos2(
            rect.left() + TEXT_LEFT,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        if response.hovered() {
            theme::brand()
        } else {
            theme::text_primary()
        },
    );
    if response.clicked() {
        emit_message_event(ui.ctx(), MessageUiEvent::OpenComments(msg.id));
    }
    ui.add_space(2.0);
}

fn content_column(
    ui: &mut Ui,
    max_width: f32,
    msg: &MessageView,
    comments_allowed: bool,
    // 译文原位替换的正文覆盖（translate.mode = 2）：只传给正文部件；引用 / 转发 /
    // 回应 / 状态行仍按原消息画（H11：不再为替换整份 clone `MessageView`）。
    text_override: Option<&str>,
    // 气泡里的内容列（`bubble_block` 的 Frame 分支）：状态行右对齐到列右缘
    // = 气泡内容宽度。贴在气泡外、按自身内容收缩的满宽消息（贴纸 / widget）传 false。
    status_to_column: bool,
    opts: RowOpts,
) {
    let width = max_width.max(120.0).min(ui.available_width());
    ui.allocate_ui_with_layout(egui::vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        // 状态行右缘：气泡内宽度（不是「正文实际占用到的宽度」）。气泡宽度由
        // 发送者名 / 引用块 / 回复块里最长的一行决定，正文末行往往只到气泡中间；
        // 用 `min_rect` 会把时间排在末字后面，带长昵称的评论线程会偏出上百点。
        let status_edge = if status_to_column {
            column_status_edge(ui)
        } else {
            None
        };
        // 富消息的水平内边距为 0 是为了让媒体块出血；引用 / 转发 / 发送者名
        // 不是出血块，必须和普通消息一样从气泡边缘内缩，否则蓝色引用条会
        // 直接压在气泡圆角上。
        let rich = matches!(msg.content, MessageContent::Rich(_));
        if rich {
            if msg.reply_to.is_some() {
                indented(ui, rich::PAD_X, |ui| reply_block(ui, msg));
            }
            if msg.forward.is_some() {
                indented(ui, rich::PAD_X, |ui| forward_block(ui, msg));
            }
        } else {
            reply_block(ui, msg);
            forward_block(ui, msg);
        }
        // AI 摘要块（回复引用样式）在正文之上；摘要生效时下面的原文由各内容部件隐藏。
        if summary::header(ui, msg.id) {
            ui.add_space(6.0);
        }
        draw_all_with(ui, msg, opts, text_override);
        // 贴纸（含动画贴纸）按 Unigram LightState 用胶囊把状态叠在贴纸内部右下角。
        let sticker = matches!(msg.content, MessageContent::Sticker(_));
        let sticker_chip_drawn = sticker && paint_media_status_on_image(ui, msg, opts);
        // 富文本气泡的水平内边距为 0（媒体块要出血到边缘），状态行是普通文字，
        // 不能贴着气泡边：给它一个右内缩（同块级文本 PAD_X）。
        let right_pad = if matches!(msg.content, MessageContent::Rich(_)) {
            rich::PAD_X
        } else {
            0.0
        };
        // 回应条先画：有回应时时间落在「回应那一行」的右下角（放不下才另起一行），
        // 回应条先画，时间随回应行落到右下角，避免贴在正文或链接末字后面。
        let mut reactions_row = None;
        if !msg.reactions.is_empty() {
            reactions_row = reactions_bar(ui, msg);
        }
        // 内联键盘占掉了正文下面的行，状态行不能再回贴到正文末行。
        if sticker_chip_drawn {
            // 贴纸内部已画胶囊，不再另起底部状态行
        } else if let Some(row) = reactions_row {
            status_after_row(ui, msg, row, right_pad, status_edge, opts);
        } else {
            status_after_body(
                ui,
                msg,
                right_pad,
                msg.inline_keyboard.is_empty(),
                status_edge,
                opts,
            );
        }
        comments_bar(ui, msg, comments_allowed);
        // 带内联键盘的消息气泡宽 `width: 100%`——键盘把消息列撑宽后，气泡
        // 跟着铺满同一宽度（否则气泡短、键盘长，键盘会悬在气泡外面显得错位）。
        // 探测阶段不能这么做：探针的 max_rect 就是列宽上限，撑满会让所有带键盘的
        // 消息都按上限量宽，短键盘的气泡被无谓撑到 `bubble_max`。
        if !msg.inline_keyboard.is_empty() && !ui.is_sizing_pass() {
            let column = ui.max_rect();
            ui.expand_to_include_rect(egui::Rect::from_min_size(
                column.min,
                egui::vec2(column.width(), 0.0),
            ));
        }
        // 内容列的最小矩形注册给 egui（debug 构建检查对齐）：取整到 GUI 网格。
        align_ui_size(ui);
    });
}

/// 气泡内容列的右缘（状态行右对齐用）。
///
/// 正式绘制时内容列的 `max_rect` 就是气泡内宽；探测阶段探针按**最大可用宽度**
/// 布局，这个右缘并不代表气泡宽度，必须返回 `None` 让状态行按内容收缩，否则
fn column_status_edge(ui: &Ui) -> Option<f32> {
    (!ui.is_sizing_pass()).then(|| ui.max_rect().right())
}

/// 服务消息：居中、无头像列、自成一组。
fn centered_row(ui: &mut Ui, msg: &MessageView, opts: RowOpts) {
    // 「聊天被加入社区」是一整张卡片，卡面就是 msg-notice-surface 本身
    // （div.msg-notice-surface），不能再套一层胶囊，
    // 否则卡片会被撑成整行宽的胶囊底。
    let community_card = matches!(
        &msg.content,
        MessageContent::Service(svc)
            if svc.kind == "messageChatAddedToCommunity" && svc.community_id() > 0
    );
    // TON 转账：动作胶囊 + 232×160 卡面自带 notice 底色，不能再套服务消息胶囊。
    let ton_card = ton_transfer::is_ton_transfer(msg);
    // 「设置新壁纸」：整张方卡自带 notice 面，
    // 同样不能再套一层胶囊，否则卡片会被撑成整行宽的圆角胶囊。
    let wallpaper_card = service_wallpaper::is_wallpaper_card(msg);
    // 「更换头像」与壁纸卡同款，也是自带 notice 卡面的方卡。
    let photo_card = service_photo::is_photo_card(msg);
    // 礼物消息：头行 + 216pt 礼物卡片，自带 notice 卡面，不再套服务胶囊。
    let gift_card = service_gift::is_gift_card(msg);
    ui.vertical_centered(|ui| {
        if community_card || ton_card || wallpaper_card || photo_card || gift_card {
            draw_all(ui, msg, opts);
        } else {
            // 普通服务消息是 rounded-full 的 msg-notice-surface 胶囊（px-3 py-1）。
            egui::Frame::new()
                .fill(theme::notice_surface())
                .corner_radius(egui::CornerRadius::same(255))
                .inner_margin(egui::Margin::symmetric(12, 4))
                .show(ui, |ui| {
                    draw_all(ui, msg, opts);
                });
        }
        // 服务消息的回应：模板第 1 行的 `ReactionsPanel`
        // （居中、宽度上限 432、与胶囊间隔 4）。回应画在胶囊**外面**，所以背后的底色
        // 是内容区底色；壁纸背景下标签孔洞会有色差，这个限制记录在 docs/changes。
        reactions::bar_centered(ui, msg, theme::detail_bg());
    });
}

/// 气泡底色：自己消息固定 #E3FEE0 绿底（明暗一致）
/// 对方消息浅色 bg-white / 深色 bg-gray-800。
pub(crate) fn bubble_fill(msg: &MessageView) -> egui::Color32 {
    if msg.outgoing {
        egui::Color32::from_rgb(0xe3, 0xfe, 0xe0)
    } else if theme::is_dark() {
        egui::Color32::from_rgb(0x1f, 0x29, 0x37)
    } else {
        egui::Color32::WHITE
    }
}

/// 引用块文字字号
/// `ReplyBodyFormattedTextBlockStyle` 都基于 Caption（12pt）。
const REPLY_TEXT_SIZE: f32 = 11.5;
/// 左侧竖条宽度，高度随整块走。
const REPLY_BAR_W: f32 = 3.0;
/// 整块圆角。
const REPLY_RADIUS: u8 = 4;
/// 竖条到文字的间距（模板 `TitleLabel` / `Label` 的 `Margin="8,…"`）。
const REPLY_PAD_X: f32 = 8.0;
/// 上下内边距：标题 `Margin="8,4,8,0"`、正文 `Margin="8,0,8,6"`。
const REPLY_PAD_TOP: f32 = 4.0;
const REPLY_PAD_BOTTOM: f32 = 6.0;
/// 整块最小高度（模板 `MinHeight = 44`，两行各 22）。
const REPLY_MIN_H: f32 = 44.0;
/// 探针里报告的最小内容宽度：
/// 引用块是块级行，**不参与**把气泡撑宽，宽度等 `measured_bubble` 量完再铺满。
const REPLY_MIN_W: f32 = 144.0;

/// 引用块正文最多几行：**普通回复 1 行**、**手选引用 5 行**。
///
/// 这正是「回复」与「引用」在视觉上的核心区别（行数上限不同：
/// 长引文会把气泡顶高十几行，短回复又和引用长得一模一样。
fn reply_body_rows(quote: bool) -> usize {
    if quote {
        5
    } else {
        1
    }
}

/// 单段多行文本布局：`rows` 行上限 + 省略号截断。
fn reply_job(
    text: &str,
    color: egui::Color32,
    width: f32,
    rows: usize,
    bold: bool,
) -> egui::text::LayoutJob {
    let font_id = if bold {
        theme::bold_font(REPLY_TEXT_SIZE)
    } else {
        egui::FontId::proportional(REPLY_TEXT_SIZE)
    };
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id,
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = width.max(8.0);
    job.wrap.max_rows = rows.max(1);
    job.wrap.overflow_character = Some('…');
    job
}

/// 回复 / 引用预览（气泡顶部引用块）。
///
/// 两种形态 + `MessageReferenceBase.SetText`：
///
/// - **回复**（`reply_to.quote == false`）：发送者名 + 正文 **1 行**（超出省略号）；
/// - **引用**（`reply_to.quote == true`，TDLib `textQuote.is_manual`）：发送者名 +
///   正文最多 **5 行**，并且右上角多一个引号图标（模板里的 `Quote` 文本块，
///   `Icons.QuoteBlockFilled16` = 0xEA01，只在 quote 时点亮）。
///
/// 几何按模板：整块 10% accent 底色、左侧 3pt 斜纹竖条贯穿整块高度、圆角 4、
/// 最小高 44、整行可点跳回被引用消息；发送者标题与引号图标取对端 accent 色，
/// 背景铺对端自定义 emoji 回复图案。探针阶段只报 144 最小宽度，不让引用块把气泡
/// 顶到 `BUBBLE_MAX`。
fn reply_block(ui: &mut Ui, msg: &MessageView) {
    let Some(reply) = &msg.reply_to else { return };
    let quote = reply.quote;
    let accent = reply.accent;
    let accent_color = theme::peer_accent_color(accent);
    let sizing = ui.is_sizing_pass();
    let available = ui.available_width().max(1.0);
    let width = if sizing {
        available.min(REPLY_MIN_W)
    } else {
        available
    };
    // 引号图标占右上角（模板 `Quote` 16pt + `Margin="…,4"`）。
    let icon_side = 16.0;
    let icon_space = if quote { icon_side + 4.0 } else { 0.0 };
    let text_left = REPLY_BAR_W + REPLY_PAD_X;
    let text_width = (width - text_left - REPLY_PAD_X - icon_space).max(1.0);

    let title_text = reply.sender.clone();
    let body_text = if reply.loading {
        // 加载态用 （随语言包翻译），不再写死中文。
        crate::i18n::tr("Loading", "加载中…")
    } else {
        reply.text.clone()
    };
    let rows = reply_body_rows(quote);
    let title = ui
        .painter()
        .layout_job(reply_job(&title_text, accent_color, text_width, 1, true));
    let body = ui.painter().layout_job(reply_job(
        &body_text,
        theme::text_muted(),
        text_width,
        rows,
        false,
    ));
    let height =
        (REPLY_PAD_TOP + title.size().y + 2.0 + body.size().y + REPLY_PAD_BOTTOM).max(REPLY_MIN_H);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());

    // 整块 10% 对端 accent 底色；左下 / 右上角纹理由共用组件绘制。
    let radius = egui::CornerRadius::same(REPLY_RADIUS);
    peer_accent::paint_surface(ui, rect, radius, accent);
    // 对端自定义 emoji 回复底纹：铺在底色之上、文字之下（未缓存时组件自行登记并跳过）。
    let _ = emoji::paint_reply_pattern(ui, reply.background_emoji, rect, accent_color);
    // 左侧 3pt 斜纹竖条贯穿整块（模板 `Pill` 的 `Grid.RowSpan="2"`），替代纯色条。
    peer_accent::paint_striped_bar_rounded(ui, rect, radius, accent);
    let title_h = title.size().y;
    let mut y = rect.top() + REPLY_PAD_TOP;
    ui.painter()
        .galley(egui::pos2(rect.left() + text_left, y), title, accent_color);
    y += title_h + 2.0;
    ui.painter().galley(
        egui::pos2(rect.left() + text_left, y),
        body,
        theme::text_muted(),
    );
    // 引号图标只在「引用」时出现（模板 `Quote` 默认 `x:Load="False"`，由 SetText 点亮）。
    if quote {
        crate::ui::components::tgico::paint_symbol(
            ui,
            crate::ui::components::tgico::Symbol::QuoteClose,
            egui::Rect::from_min_size(
                egui::pos2(rect.right() - icon_space, rect.top() + REPLY_PAD_TOP),
                egui::vec2(icon_side, icon_side),
            ),
            accent_color,
        );
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() && msg.reply_to_id != 0 {
        emit_message_event(ui.ctx(), MessageUiEvent::JumpTo(msg.reply_to_id));
    }
    ui.add_space(3.0);
}

fn forward_block(ui: &mut Ui, msg: &MessageView) {
    let Some(forward) = &msg.forward else { return };
    let color = theme::peer_accent_color(Some(forward.accent));
    let before = ui.cursor().min.y;
    // 对齐 Unigram MessageForwardHeader：第一行只写「转发自」，第二行
    // 小头像 + 来源名；来源频道 / 匿名管理员署名跟在名称后的括号里。
    ui.label(
        RichText::new(crate::i18n::tr("ForwardedFrom", "转发自"))
            .size(11.5)
            .color(color),
    );
    ui.add_space(1.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (avatar_rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
        if forward.deleted {
            crate::ui::components::avatars::paint_deleted(ui, avatar_rect, 100);
        } else {
            crate::ui::components::avatars::paint(
                ui,
                avatar_rect,
                &forward.from,
                forward.accent,
                forward.photo.as_ref(),
                100,
                false,
                crate::tdlib::queue::Priority::Normal,
            );
        }
        let mut label = forward.from.clone();
        if let Some(signature) = forward
            .original_author
            .as_deref()
            .map(str::trim)
            .filter(|signature| !signature.is_empty())
        {
            label.push_str(&format!(" ({signature})"));
        }
        ui.add(egui::Label::new(RichText::new(label).size(12.0).strong().color(color)).truncate());
    });
    let rect = egui::Rect::from_min_max(
        egui::pos2(ui.min_rect().left(), before),
        egui::pos2(ui.min_rect().right(), ui.cursor().min.y),
    );
    let response = ui.interact(
        rect,
        ui.scope_id().with(("message-forward", msg.id)),
        egui::Sense::click(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        if msg.forward_chat_id != 0 {
            emit_message_event(ui.ctx(), MessageUiEvent::OpenChat(msg.forward_chat_id));
        } else if msg.forward_user_id > 0 {
            emit_message_event(
                ui.ctx(),
                MessageUiEvent::SenderProfile {
                    sender_id: msg.forward_user_id,
                },
            );
        }
    }
    ui.add_space(2.0);
}

/// 状态行（观看量 + 时间 + 已编辑 / 署名）的量宽结果。
///
/// text-[11px] leading-none，他人 text-gray-400、自己 text-gray-700/70
/// 观看数 = 数字 + Eye(w-3)，已读 = CheckCheck、未读 = Check、发送中 = 转圈、失败 = Info。
/// 这里只负责「量宽 + 落笔」，落在行尾还是另起一行由 [status_after_body] 决定。
struct StatusMeta {
    color: egui::Color32,
    time: std::sync::Arc<egui::Galley>,
    views: Option<std::sync::Arc<egui::Galley>>,
    /// 原位替换模式（mode = 2）下时间前的小语言图标。
    translated: bool,
    /// 整段状态行的宽度（含内部间距与图标，不含与正文之间的间距）。
    width: f32,
}

/// 状态行内部间距（gap-0.5 = 2）。
const STATUS_GAP: f32 = 2.0;
/// 状态行高度（11pt leading-none 的实际行高）。
const STATUS_H: f32 = 14.0;
/// Eye 图标宽（w-3 = 12）。
const STATUS_EYE_W: f32 = 12.0;
/// 发送状态图标宽（w-3.5 = 14）。
const STATUS_TICK_W: f32 = 14.0;
/// 已翻译小图标宽。
const STATUS_TRANSLATED_W: f32 = 12.0;
/// 状态行贴在正文末字后面时的最小间距（比内部 gap 略大，避免和正文粘在一起）。
const STATUS_INLINE_GAP: f32 = 4.0;
/// 内联状态行相对正文行中心的下沉量。
///
/// 时间贴在行的下半部（基线），不跟正文垂直居中；因此下沉 2pt。
const STATUS_INLINE_DY: f32 = 2.0;

impl StatusMeta {
    fn measure(ui: &egui::Ui, msg: &MessageView, opts: RowOpts) -> Self {
        let color = if msg.outgoing {
            // 绿气泡里的时间 / 观看数 / 对勾是绿系，不是灰。
            theme::bubble_meta_self()
        } else {
            theme::text_faint()
        };
        Self::measure_with_color(ui, msg, opts, color)
    }

    /// 压在媒体图片上的状态行：白字（底下垫半透明黑底，见 `paint_media_status_on_image`）。
    fn measure_over_media(ui: &egui::Ui, msg: &MessageView, opts: RowOpts) -> Self {
        Self::measure_with_color(ui, msg, opts, egui::Color32::WHITE)
    }

    fn measure_with_color(
        ui: &egui::Ui,
        msg: &MessageView,
        opts: RowOpts,
        color: egui::Color32,
    ) -> Self {
        let mut meta = clock_text(msg.date);
        if msg.edited {
            meta.push_str(&format!(" {}", crate::i18n::tr("EditedMessage", "已编辑")));
        }
        if let Some(signature) = footer_signature(msg, opts) {
            meta.push_str(" · ");
            meta.push_str(signature);
        }
        let font = egui::FontId::proportional(11.0);
        let time = ui.painter().layout_no_wrap(meta, font.clone(), color);
        let views = (msg.views > 0).then(|| {
            ui.painter()
                .layout_no_wrap(msg.views.to_string(), font, color)
        });
        let mut width = time.size().x;
        if let Some(galley) = &views {
            width += STATUS_GAP + galley.size().x + STATUS_GAP + STATUS_EYE_W;
        }
        if msg.outgoing {
            width += STATUS_GAP + STATUS_TICK_W;
        }
        let translated = crate::ui::pages::message::translation::mode(ui.ctx()) == 2
            && crate::ui::pages::message::translation::text_for(ui.ctx(), msg.id).is_some();
        if translated {
            width += STATUS_TRANSLATED_W + STATUS_GAP;
        }
        Self {
            color,
            time,
            views,
            translated,
            width,
        }
    }

    /// 从 `x` 起、以 `center_y` 为中线把状态行画出来（观看数在时间之前）。
    fn paint(&self, ui: &mut Ui, msg: &MessageView, mut x: f32, center_y: f32) {
        if self.translated {
            icons::paint(
                ui,
                Icon::Languages,
                egui::Rect::from_center_size(
                    egui::pos2(x + STATUS_TRANSLATED_W * 0.5, center_y),
                    egui::Vec2::splat(STATUS_TRANSLATED_W),
                ),
                self.color,
            );
            x += STATUS_TRANSLATED_W + STATUS_GAP;
        }
        if let Some(galley) = &self.views {
            ui.painter().galley(
                egui::pos2(x, center_y - galley.size().y * 0.5),
                galley.clone(),
                self.color,
            );
            x += galley.size().x + STATUS_GAP;
            icons::paint(
                ui,
                Icon::Eye,
                egui::Rect::from_center_size(
                    egui::pos2(x + STATUS_EYE_W * 0.5, center_y),
                    egui::Vec2::splat(STATUS_EYE_W),
                ),
                self.color,
            );
            x += STATUS_EYE_W + STATUS_GAP;
        }
        ui.painter().galley(
            egui::pos2(x, center_y - self.time.size().y * 0.5),
            self.time.clone(),
            self.color,
        );
        x += self.time.size().x;
        if msg.outgoing {
            x += STATUS_GAP;
            self.paint_tick(ui, msg, egui::pos2(x + 7.0, center_y));
        }
    }

    /// 发送状态图标（定时 / 转圈 / 失败可重试 / 已发送对勾）。
    fn paint_tick(&self, ui: &mut Ui, msg: &MessageView, center: egui::Pos2) {
        let rect = egui::Rect::from_center_size(center, egui::Vec2::splat(STATUS_TICK_W));
        if msg.scheduled {
            // 定时消息：不显示已发送/已读对勾。
            icons::paint(ui, Icon::Clock, rect, self.color);
            return;
        }
        match msg.sending {
            SendingState::Sending => widgets::spinner_at(ui, rect),
            SendingState::Failed => {
                icons::paint(ui, Icon::Info, rect, theme::error());
                let response = ui.interact(
                    rect,
                    ui.scope_id().with(("message-retry", msg.id)),
                    egui::Sense::click(),
                );
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if response.clicked() {
                    emit_message_event(ui.ctx(), MessageUiEvent::Retry(msg.id));
                }
            }
            SendingState::Sent => {
                let icon = if msg.read {
                    Icon::CheckCheck
                } else {
                    Icon::Check
                };
                icons::paint(ui, icon, rect, self.color);
            }
        }
    }
}

/// 右下角时间区是否附带署名（对齐 Unigram MessageFooter 的去重口径）。
///
/// - 转发来源的署名已经显示在转发头第二行 `名称 (署名)`，时间区不再重复；
/// - 频道贴文开启身份显示（`supergroup.show_message_sender`）时，发送者身份
///   已在名称行 / 转发头显示，右下角时间区不再重复名称或署名。
/// - 群组匿名管理员的署名已经作为右上角成员标签显示，时间区不再重复。
fn footer_signature<'a>(msg: &'a MessageView, opts: RowOpts) -> Option<&'a str> {
    let signature = msg.signature.as_deref()?.trim();
    if signature.is_empty() {
        return None;
    }
    if msg.forward.as_ref().is_some_and(|forward| {
        forward
            .original_author
            .as_deref()
            .is_some_and(|author| author.trim() == signature)
    }) {
        return None;
    }
    if msg.channel_post && opts.channel_chat && opts.show_sender_avatar {
        return None;
    }
    if msg.sender_chat
        && !msg.channel_post
        && msg
            .member_tag
            .as_ref()
            .is_some_and(|tag| tag.text == signature)
    {
        return None;
    }
    Some(signature)
}

/// 正文最后一行的收尾位置，供「观看量 + 时间」决定内联还是另起一行。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct LastLine {
    /// 行尾（最后一个字的右边缘）在屏幕坐标的 x。
    pub end_x: f32,
    /// 该行的垂直中线 y。
    pub center_y: f32,
    /// 该行可以排到的右边界 x（超出就换行）。
    pub right: f32,
}

/// 记录本帧某条消息正文最后一行的位置（文本 / 说明文字部件绘制完正文时调用）。
pub(crate) fn note_last_line(ctx: &egui::Context, msg_id: i64, line: LastLine) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(("message-last-line", msg_id)), line));
}

/// 取出并清掉正文最后一行的记录（每帧每条消息只消费一次）。
fn take_last_line(ctx: &egui::Context, msg_id: i64) -> Option<LastLine> {
    ctx.data_mut(|data| {
        data.remove_temp::<LastLine>(egui::Id::unique(("message-last-line", msg_id)))
    })
}

/// 清掉末行记录。
///
/// 富文本消息按块绘制：每画一个新的根级块就先清一次，保证「只有当前块自己的
/// 最后一行」能参与状态行落位（上一段的记录不能留到图片下面）。
pub(crate) fn clear_last_line(ctx: &egui::Context, msg_id: i64) {
    ctx.data_mut(|data| {
        data.remove_temp::<LastLine>(egui::Id::unique(("message-last-line", msg_id)))
    });
}

/// 状态行可用的右缘（内容右边缘）。
///
/// `edge` = 气泡内容列右缘（气泡内宽），气泡内的消息用它把时间 / 观看量落到
/// 右下角；`None` = 当前内容实际占用到的右缘（无气泡的满宽消息 / 探测阶段）。
fn status_right(ui: &Ui, edge: Option<f32>) -> f32 {
    edge.unwrap_or_else(|| ui.min_rect().right())
}

/// 右对齐另起一行的状态行（底部 / 媒体出血气泡的兜底形态）。
fn status_line(ui: &mut Ui, msg: &MessageView, right_pad: f32, edge: Option<f32>, opts: RowOpts) {
    let meta = StatusMeta::measure(ui, msg, opts);
    // 时间行 mt-0.5 = 2。
    ui.add_space(2.0);
    // 行的右缘跟着内容右缘走（气泡内宽），不再用「已占用宽度」——否则气泡被
    // 更长的行（发送者名 / 引用块）撑宽时会短一截。
    let left = ui.min_rect().left();
    let right = status_right(ui, edge) - right_pad;
    let row_w = (right - left).max(meta.width);
    // 状态行的纵向起点来自正文排版（带小数）：注册前对齐到 GUI 网格，避免
    // egui debug 构建的「Unaligned」标注，同时让时间行贴到整点像素上。
    let cursor = ui.cursor().min;
    let row_rect = align_gui_rect(egui::Rect::from_min_size(
        cursor,
        egui::vec2(row_w, STATUS_H),
    ));
    let row = ui.allocate_rect(row_rect, egui::Sense::hover()).rect;
    // 富文本气泡水平内边距为 0（媒体出血），状态行要按块级文本同款 PAD_X 往左让开，
    // 否则观看量 / 时间会紧贴气泡右边缘。普通气泡 right_pad = 0。
    let x = row.right() - meta.width;
    meta.paint(ui, msg, x, row.center().y);
}

/// 状态行能否贴在同一行：末行剩余宽度够「间距 + 整段状态行」。
fn status_fits_inline(line: LastLine, meta_width: f32) -> bool {
    line.right - line.end_x >= STATUS_INLINE_GAP + meta_width
}

/// 贴同行时的纵向偏移：自消息再往下挪 1/3 状态行高（自己消息的时间更靠基线）。
fn inline_status_dy(msg: &MessageView) -> f32 {
    STATUS_INLINE_DY + if msg.outgoing { STATUS_H / 3.0 } else { 0.0 }
}

/// 状态行贴到「末行内容」（回应条等没有 LastLine 的块）右侧：
/// 末行右侧放得下就同行右对齐，放不下才另起一行。
fn status_after_row(
    ui: &mut Ui,
    msg: &MessageView,
    row: egui::Rect,
    right_pad: f32,
    edge: Option<f32>,
    opts: RowOpts,
) {
    let meta = StatusMeta::measure(ui, msg, opts);
    // 内容右缘（不是布局上限）：放不下才换行，也保证不把气泡撑到可用宽度上限。
    let content_right = status_right(ui, edge) - right_pad;
    if row.right() + STATUS_INLINE_GAP + meta.width <= content_right {
        let x = content_right - meta.width;
        let center_y = row.center().y + inline_status_dy(msg);
        let left = ui.min_rect().left();
        let rect = egui::Rect::from_min_size(
            egui::pos2(left, center_y - STATUS_H * 0.5),
            egui::vec2(x + meta.width - left, STATUS_H),
        );
        meta.paint(ui, msg, x, center_y);
        ui.expand_to_include_rect(rect);
    } else {
        status_line(ui, msg, right_pad, edge, opts);
    }
}

/// 状态行落位：正文最后一行放得下「观看量 + 时间」就贴在这一行，否则另起一行右对齐。
///
/// 贴同行时**右对齐到气泡内容右边缘**（末行短、气泡被更长的行
/// 撑宽时，时间落在右边而不是跟在最后一个字后面）；气泡只被更短的消息撑宽。
pub(crate) fn status_after_body(
    ui: &mut Ui,
    msg: &MessageView,
    right_pad: f32,
    allow_inline: bool,
    edge: Option<f32>,
    opts: RowOpts,
) {
    let meta = StatusMeta::measure(ui, msg, opts);
    let tail = take_last_line(ui.ctx(), msg.id);
    if let (true, Some(line)) = (allow_inline, tail) {
        if status_fits_inline(line, meta.width) {
            // 内容右边缘（富文本气泡有块内边距，要减掉；普通气泡 right_pad = 0）。
            let content_right = status_right(ui, edge) - right_pad;
            // 右对齐：贴右边，但绝不压到正文最后一个字上。
            let x = (content_right - meta.width).max(line.end_x + STATUS_INLINE_GAP);
            let center_y = line.center_y + inline_status_dy(msg);
            // 贴同行不占新行：只在状态行伸出内容宽度时把气泡撑宽（短消息气泡跟着变宽）。
            let left = ui.min_rect().left();
            let rect = egui::Rect::from_min_size(
                egui::pos2(left, center_y - STATUS_H * 0.5),
                egui::vec2(x + meta.width - left, STATUS_H),
            );
            meta.paint(ui, msg, x, center_y);
            ui.expand_to_include_rect(rect);
            return;
        }
    }
    status_line(ui, msg, right_pad, edge, opts);
}

/// 是否分组首行（这里挂发送者名）。
///
/// `break_before` 是「本条之前画了分隔条」（新消息线 / 相册 / 服务消息），
/// 分隔条本身就会把连续消息切开，此时必须重新出名字。
pub fn is_group_start(msg: &MessageView, prev: Option<&MessageView>, break_before: bool) -> bool {
    let Some(prev) = prev else {
        return true;
    };
    if break_before {
        return true;
    }
    // 频道帖每条都独立成组（强制 `IsFirst`）。合并会让相邻频道帖
    // 只在上一条显示发送者名。
    if msg.channel_post || prev.channel_post {
        return true;
    }
    if prev.outgoing != msg.outgoing || prev.sender != msg.sender {
        return true;
    }
    if msg.date - prev.date > GROUP_GAP_SECS {
        return true;
    }
    if prev.shape() != msg.shape() {
        return true;
    }
    msg.shape() == Shape::Centered
}

/// 是否分组末行（决定把头像画在哪一条上）。
///
/// 与 [`is_group_start`] 完全镜像：头像只在分组最后一条、贴着那一条的气泡底画出来
/// （`showAvatar: isLast`）。连续同一个人
/// 发多条时，名字在分组顶部、头像在分组底部，中间的条目只占头像列不画像素。
pub fn is_group_end(msg: &MessageView, next: Option<&MessageView>, break_after: bool) -> bool {
    let Some(next) = next else {
        return true;
    };
    if break_after {
        return true;
    }
    // 与 `is_group_start` 同一条规则：频道帖各自成组。
    if msg.channel_post || next.channel_post {
        return true;
    }
    if next.outgoing != msg.outgoing || next.sender != msg.sender {
        return true;
    }
    if next.date - msg.date > GROUP_GAP_SECS {
        return true;
    }
    if next.shape() != msg.shape() {
        return true;
    }
    msg.shape() == Shape::Centered
}

/// Unigram `light` 内容：贴纸 / 骰子 / 圆形视频消息不画发送者名字行。
///
/// 图片、视频、文件、语音、相册和转发都不属于 light，必须保留名称行。
fn sender_name_is_light(msg: &MessageView) -> bool {
    matches!(
        &msg.content,
        MessageContent::Sticker(_) | MessageContent::Dice(_)
    ) || matches!(&msg.content, MessageContent::Voice(voice) if voice.video_note)
}

/// 气泡上方是否显示发送者名（对齐 Unigram `MessageBubble.UpdateMessageHeader`）。
///
/// - 入站分组首行显示（自己的消息不重复自己的名字）；
/// - 频道贴文（频道身份）无论图片、视频、转发还是频道本身的转发，都显示名称；
///   群组里以频道身份发送同样显示；
/// - 贴纸 / 骰子 / 圆形视频这些 light 内容不显示名字行；
/// - 普通群组媒体消息也按 Unigram 保留名称行；私聊 / 收藏夹由 `show_sender_name` 关掉。
fn shows_sender_name(msg: &MessageView, opts: RowOpts, group_start: bool) -> bool {
    group_start
        && !msg.outgoing
        && sender_name_allowed(msg, opts)
        && !sender_name_is_light(msg)
        && !matches!(msg.shape(), Shape::Standalone)
}

/// 发送者名本身是否有资格显示（不含分组 / 出站 / light 规则）。
///
/// 相册行也走这里；广播频道只要求是频道贴文，不再按内容形态或转发排除。
fn sender_name_allowed(msg: &MessageView, opts: RowOpts) -> bool {
    opts.show_sender_name && (!opts.channel_chat || msg.channel_post)
}

/// 相册分组 id（0 = 不是相册成员）。
///
/// TDLib 的 `media_album_id` 在 message 根上，由 `store::message` 解析进
/// [`MessageView::album_id`]；`MessageContent::Media.album_id` 读的是 content 内部
/// 不存在的字段，所以只有文件相册能用，图片 / 视频相册永远分不开。
pub fn album_group_id(msg: &MessageView) -> i64 {
    if msg.album_id != 0 {
        return msg.album_id;
    }
    match &msg.content {
        MessageContent::Media(media) => media.album_id,
        MessageContent::File(file) => file.album_id,
        _ => 0,
    }
}

/// 居中的日期分隔标签（今天 / 昨天 / 10月28日）。
///
/// 胶囊宽度按文字实际宽度决定：直接用 label 会被 ui 的可用宽度撑满整行。
fn day_separator(ui: &mut Ui, date: i64) {
    // 日期条：容器 my-2（上下 8）+ 胶囊 px-2.5 py-1 rounded-full text-xs。
    // 上一行的 mb-2 在这里补，日期条自己的 mb-2 由下一行开头补。
    ui.add_space(16.0);
    let text = day_label(date);
    if text.is_empty() {
        return;
    }
    let font = egui::FontId::proportional(12.0);
    let color = theme::text_muted();
    let galley = ui.painter().layout_no_wrap(text, font, color);
    let size = galley.size() + egui::vec2(20.0, 8.0);
    let (row, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), size.y),
        egui::Sense::hover(),
    );
    let pill = egui::Rect::from_center_size(row.center(), size);
    // 日期分隔与服务消息共用同一层 notice 底色
    let fill = theme::notice_surface();
    ui.painter()
        .rect_filled(pill, egui::CornerRadius::same(255), fill);
    ui.painter()
        .galley(pill.center() - galley.size() / 2.0, galley, color);
}

/// 回应条
///
/// 回应条只保留这一个实现，几何、描边与文字都从同一份绘制路径产出。
fn reactions_bar(ui: &mut Ui, msg: &MessageView) -> Option<egui::Rect> {
    reactions::bar(ui, msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 排版度量：默认值对齐设置项默认（14px / 100% / 85%），并按 9..28 与 0.55..1.7 夹住。
    #[test]
    fn metrics_default_and_clamp() {
        egui::__run_test_ui(|ui| {
            let default = metrics(ui);
            assert_eq!(default.text, 14.0);
            assert_eq!(default.scale, 1.0);
            assert!((default.media - 0.85).abs() < f32::EPSILON);
            assert_eq!(super::media_factor(ui), 1.0);

            set_metrics(
                ui,
                BubbleMetrics {
                    text: 20.0,
                    scale: 1.2,
                    media: 1.2,
                },
            );
            assert_eq!(super::text_body_size(ui), 24.0);
            assert!((super::media_factor(ui) - 1.2 / 0.85).abs() < 1e-6);
            assert_eq!(super::layout_scale(ui), 1.2);

            set_metrics(
                ui,
                BubbleMetrics {
                    text: 99.0,
                    scale: 9.0,
                    media: 0.0,
                },
            );
            assert_eq!(super::text_body_size(ui), 28.0, "字号上限 28");
            assert!(
                (super::media_factor(ui) - 0.55).abs() < 1e-6,
                "媒体下限 0.55"
            );
            assert_eq!(super::layout_scale(ui), 1.2, "缩放上限 1.2");
        });
    }

    /// 气泡圆角：默认非对称，只有「气泡紧贴本行头像」的入站气泡把左下角收成小圆角；
    /// 开了「四角对称」后四角同值；圆角设成 0 时小圆角不会把它抬回 4
    /// （外观 → 聊天页面 → 消息气泡圆角 / 四角对称）。
    #[test]
    fn bubble_corner_follows_settings() {
        egui::__run_test_ui(|ui| {
            // 头像列从行左缘起 36pt、列后留 8pt：入站气泡的左缘就在 44pt 处。
            note_row_avatar_slot(
                ui,
                egui::Rect::from_min_size(ui.max_rect().min, egui::Vec2::splat(AVATAR)),
            );
            let incoming = |ui: &mut egui::Ui| {
                let child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(ui.max_rect().shrink2(egui::vec2(AVATAR + AVATAR_GAP, 0.0))),
                );
                bubble_corner(&child, false)
            };

            set_bubble_style(ui, 20, false);
            assert_eq!(
                incoming(ui),
                egui::CornerRadius {
                    nw: 20,
                    ne: 20,
                    sw: BUBBLE_TAIL_RADIUS,
                    se: 20,
                },
                "入站气泡左下角跟头像"
            );
            // 出站没有头像列：气泡就在行原点，四角同值。
            assert_eq!(bubble_corner(ui, true), egui::CornerRadius::same(20));

            set_bubble_style(ui, 16, true);
            assert_eq!(incoming(ui), egui::CornerRadius::same(16));
            assert_eq!(bubble_corner(ui, true), egui::CornerRadius::same(16));

            set_bubble_style(ui, 0, false);
            assert_eq!(incoming(ui), egui::CornerRadius::same(0));

            // 没写过（全新一帧）时回到默认圆角 + 非对称。
            ui.ctx().data_mut(|d| {
                d.remove_temp::<u8>(egui::Id::unique(BUBBLE_RADIUS_ID));
                d.remove_temp::<bool>(egui::Id::unique(BUBBLE_SYMMETRICAL_ID));
            });
            assert_eq!(bubble_corner(ui, true).ne, BUBBLE_RADIUS);
        });
    }

    /// 私聊 / 频道（无头像列）不削角：四角都是常规圆角，不再出现「跟着头像的小角
    /// 却根本没有头像」。气泡没紧贴头像（例如缩进的卡片）同理。
    #[test]
    fn bubble_corner_keeps_full_corners_without_avatar() {
        egui::__run_test_ui(|ui| {
            set_bubble_style(ui, 20, false);
            clear_row_avatar(ui);
            assert!(
                !row_has_avatar(ui),
                "没有头像列时本行不算有头像（气泡在行原点）"
            );
            assert_eq!(
                bubble_corner(ui, false),
                egui::CornerRadius::same(20),
                "没有头像时四角同值"
            );
            // 有头像列，但气泡没贴着它（缩进 56pt 的卡片）：也不算。
            note_row_avatar_slot(
                ui,
                egui::Rect::from_min_size(ui.max_rect().min, egui::Vec2::splat(AVATAR)),
            );
            let indented = |ui: &mut egui::Ui| {
                let child = ui.new_child(
                    egui::UiBuilder::new().max_rect(ui.max_rect().shrink2(egui::vec2(56.0, 0.0))),
                );
                bubble_corner(&child, false)
            };
            assert_eq!(indented(ui), egui::CornerRadius::same(20));
        });
    }

    /// 自己发的路径（top_down + Align::Max）。
    fn width_outgoing(msg: &MessageView) -> f32 {
        let mut width = 0.0;
        egui::__run_test_ui(|ui| {
            ui.set_width(700.0);
            width =
                super::measured_bubble(ui, BUBBLE_MAX, msg.id as u64, true, Align::Min, |ui, w| {
                    super::bubble_block(ui, msg, w, None, true, RowOpts::default());
                })
                .width();
        });
        width
    }

    /// 对方发的路径（头像列 + vertical）。
    fn width_incoming(msg: &MessageView) -> f32 {
        let mut width = 0.0;
        egui::__run_test_ui(|ui| {
            ui.set_width(700.0);
            ui.horizontal_top(|ui| {
                let _ = ui.allocate_exact_size(egui::vec2(AVATAR, AVATAR), egui::Sense::hover());
                ui.add_space(AVATAR_GAP);
                width = super::measured_bubble(
                    ui,
                    BUBBLE_MAX,
                    msg.id as u64,
                    false,
                    Align::Min,
                    |ui, w| {
                        super::bubble_block(ui, msg, w, None, true, RowOpts::default());
                    },
                )
                .width();
            });
        });
        width
    }

    fn text_message(id: i64, outgoing: bool, date: i64, text: String) -> MessageView {
        let mut msg = MessageView {
            id,
            outgoing,
            sender: if outgoing {
                "我".to_owned()
            } else {
                "阿泽".to_owned()
            },
            sender_id: if outgoing { 1 } else { 42 },
            text: text.clone(),
            date,
            read: true,
            ..MessageView::default()
        };
        msg.content = MessageContent::Text(crate::store::message::TextContent {
            text,
            preview: None,
            entities: Vec::new(),
        });
        msg
    }

    /// 评论条文案：有评论 → （「{0} 条评论」），没有 → `LeaveAComment`。
    ///
    /// 兜底「发表评论」；有评论时走 `lng_comments_open_count`（「查看 N 条评论」），
    /// 两处都 不一致。
    ///
    /// 断言不写死译文：语言包是全局状态（其它用例会装载），只校验「两个语言包 key 都存在」
    /// 与「计数确实填进模板 / 无评论时不带数字」。
    #[test]
    fn comments_bar_label_follows_unigram_keys() {
        // key 必须在英文兜底包里真实存在，否则会静默退化成调用方自有文案。
        assert!(crate::i18n::lookup_exact("Comments").is_some());
        assert!(crate::i18n::lookup_exact("LeaveAComment").is_some());

        let none = super::comments_bar_label(0);
        assert!(!none.contains('{'), "无评论文案残留占位符：{none}");
        assert!(!none.chars().any(|c| c.is_ascii_digit()));

        let three = super::comments_bar_label(3);
        assert!(three.contains('3'), "评论数没有填进模板：{three}");
        assert!(!three.contains("{0}"), "占位符没有被替换：{three}");
        assert_ne!(three, none, "有 / 无评论必须用不同文案");
    }

    /// 评论条：频道帖子 + reply_info + 会话有关联讨论组，三者缺一不可。
    #[test]
    fn comments_bar_needs_chat_discussion_group() {
        let mut post = text_message(1, false, 1_700_000_000, "频道帖子".to_owned());
        post.channel_post = true;
        post.reply_info = Some(crate::store::models::ReplyInfoView {
            reply_count: 3,
            last_message_id: 2,
            ..Default::default()
        });
        assert!(super::show_comments_bar(&post, true));

        // 频道私信：消息上有 reply_info，但会话没有讨论组 → 不画评论条。
        assert!(!super::show_comments_bar(&post, false));

        // 普通频道帖子没有 reply_info（没开评论区 / 私信）→ 不画。
        let mut plain = post.clone();
        plain.reply_info = None;
        assert!(!super::show_comments_bar(&plain, true));

        // 群里的普通消息即使带了 reply_info 也不是评论区入口。
        let mut reply = post.clone();
        reply.channel_post = false;
        assert!(!super::show_comments_bar(&reply, true));
    }

    fn media_message(id: i64, outgoing: bool, caption: &str) -> MessageView {
        let mut msg = MessageView {
            id,
            outgoing,
            sender: if outgoing {
                "我".to_owned()
            } else {
                "阿泽".to_owned()
            },
            sender_id: if outgoing { 1 } else { 42 },
            date: 1_700_000_000,
            read: true,
            ..MessageView::default()
        };
        msg.content = MessageContent::Media(crate::store::message::MediaContent {
            media: crate::store::message::MediaType::Photo,
            caption: caption.to_owned(),
            width: 1200,
            height: 800,
            ..Default::default()
        });
        msg
    }

    /// 合成一段接近真实聊天的消息列表：短句为主，每 7 条混一条长段落。
    fn sample_messages(n: usize) -> Vec<MessageView> {
        let mut out = Vec::with_capacity(n);
        let mut date = 1_700_000_000i64;
        for index in 0..n {
            date += 40;
            let len = match index % 7 {
                3 => 320,
                6 => 900,
                _ => 24 + index % 60,
            };
            let sentence = "今天下午三点开会，记得把需求文档带上，顺便同步一下上周的进度。";
            let mut text = String::new();
            while text.chars().count() < len {
                text.push_str(sentence);
            }
            out.push(text_message(
                10_000 + index as i64,
                index % 3 == 0,
                date,
                text,
            ));
        }
        out
    }

    /// 性能基准（手动跑，默认跳过；设 TD_PERF=1 才执行）：
    /// TD_PERF=1 cargo test --release --lib bench_rows_frame_cost -- --nocapture
    ///
    /// 量两件事：整段消息列表的每帧布局耗时（egui 立即模式：每帧全量重排），
    /// 以及 App 每帧 self.messages.clone() 的拷贝开销。
    #[test]
    fn bench_rows_frame_cost() {
        if std::env::var_os("TD_PERF").is_none() {
            return;
        }
        use std::time::Instant;

        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1100.0, 800.0),
        ));
        let opts = RowOpts {
            show_sender_name: true,
            show_sender_avatar: true,
            show_avatar_column: true,
            avatar_radius: 100,
            comments_allowed: true,
            ..RowOpts::default()
        };
        for n in [40usize, 200, 600, 1200] {
            let messages = sample_messages(n);

            let clone_start = Instant::now();
            for _ in 0..20 {
                std::hint::black_box(messages.clone());
            }
            let clone_ms = clone_start.elapsed().as_secs_f64() * 1000.0 / 20.0;

            let frames = 25u32;
            let mut total = 0.0;
            for frame in 0..frames {
                let start = Instant::now();
                let mut output = ctx.run_ui(input.clone(), |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            super::rows(ui, &messages, opts);
                        });
                });
                // 无窗口的测试上下文没人消费贴图增量，显式清掉（epaint 的 drop 断言）。
                output.textures_delta.clear();
                if frame >= 5 {
                    total += start.elapsed().as_secs_f64() * 1000.0;
                }
            }
            // 虚拟化路径：同一列表只画视口附近的行（RowWindow）
            let mut window = super::RowWindow::default();
            let mut total_window = 0.0;
            for frame in 0..frames {
                let start = Instant::now();
                let mut output = ctx.run_ui(input.clone(), |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            window.show(ui, 7, &messages, opts, None, None, false, None);
                        });
                });
                // 无窗口的测试上下文没人消费贴图增量，显式清掉（epaint 的 drop 断言）。
                output.textures_delta.clear();
                if frame >= 5 {
                    total_window += start.elapsed().as_secs_f64() * 1000.0;
                }
            }
            eprintln!(
                "[bench] n={n:4} full={:.2} ms  virtual={:.2} ms  clone={clone_ms:.2} ms",
                total / (frames - 5) as f64,
                total_window / (frames - 5) as f64
            );
        }
    }

    ///
    /// 不做耗时断言（机器差异太大），只钉住「跳过的行不参与布局」：
    /// 没有虚拟化时这里每帧会布局全部 320 行。
    #[test]
    fn window_draws_only_visible_rows() {
        let messages = sample_messages(320);
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 600.0),
        ));
        let opts = RowOpts {
            show_sender_name: true,
            show_sender_avatar: true,
            show_avatar_column: true,
            avatar_radius: 100,
            comments_allowed: true,
            ..RowOpts::default()
        };
        let mut window = super::RowWindow::default();
        // 先跑几帧让视口 / 行高缓存稳定（第一帧还在量高）
        for _ in 0..3 {
            let mut output = ctx.run_ui(input.clone(), |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        window.show(ui, 7, &messages, opts, None, None, false, None);
                    });
            });
            output.textures_delta.clear();
        }
        assert!(window.last_total_height() > 0.0, "内容总高应覆盖全部消息");
        assert!(window.last_drawn() >= 1, "视口内至少应画出一行");
        assert!(
            window.last_drawn() < 80,
            "虚拟化没有生效：画了 {} 行",
            window.last_drawn()
        );
    }

    #[test]
    fn bubble_widths_are_content_driven() {
        let messages = crate::store::mock::mock_messages(1005);
        for message in &messages {
            // 服务消息不走进气泡布局（居中行，外壳在 `centered_row` 里按
            // `MessageService` 的固定 Padding + MaxWidth 画），两边量宽本来就不该相等。
            if message.shape() == Shape::Centered {
                continue;
            }
            let incoming = width_incoming(message);
            let outgoing = width_outgoing(message);
            // 两条路径（对方 / 自己）必须量出同样的宽度：气泡按内容收缩而不是撑满整行
            assert!(
                (incoming - outgoing).abs() <= 2.0,
                "id={} kind={} in={incoming:.1} out={outgoing:.1}",
                message.id,
                message.content.kind()
            );
            // 上限：气泡宽度不超过 BUBBLE_MAX（媒体按最大宽度铺开是允许的）
            assert!(
                outgoing <= BUBBLE_MAX + 4.0,
                "id={} kind={} out={outgoing:.1}",
                message.id,
                message.content.kind()
            );
        }
        // 短文本必须明显窄于上限
        let short = messages
            .iter()
            .find(|message| message.id == 202)
            .expect("mock 里应有 id=202");
        assert!(width_outgoing(short) < 260.0, "短文本气泡仍被撑宽");
    }

    /// 回复 1 行、引用 5 行。这是两者在视觉上的核心区别。
    #[test]
    fn quote_expands_reply_block_but_plain_reply_stays_one_line() {
        assert_eq!(super::reply_body_rows(false), 1);
        assert_eq!(super::reply_body_rows(true), 5);
    }

    /// 引用块的实际高度：普通回复夹到 1 行，手选引用最多 5 行。
    ///
    /// 用同一段 30 行的长文本分别按两种形态量高，验证：
    /// - 回复高度明显小于引用（不再两种形态长得一模一样）；
    /// - 两者都有上限（不会把气泡顶到几十行）。
    fn reply_block_height(quote: bool) -> f32 {
        let mut height = 0.0;
        egui::__run_test_ui(|ui| {
            ui.set_width(300.0);
            let mut msg = text_message(700, false, 1_700_000_000, "正文".to_owned());
            msg.reply_to_id = 699;
            msg.reply_to = Some(crate::store::message::ReplyPreview {
                sender: "喵喵".to_owned(),
                text: (0..30)
                    .map(|index| format!("第 {index} 行引用内容，用来把引用块撑到多行"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                kind: "messageText".to_owned(),
                quote,
                accent: Some(3),
                background_emoji: Some(900_008),
                ..Default::default()
            });
            super::reply_block(ui, &msg);
            height = ui.min_rect().height();
        });
        height
    }

    #[test]
    fn reply_block_height_follows_quote_flag() {
        let reply = reply_block_height(false);
        let quote = reply_block_height(true);
        // 回复只有 1 行正文：高度接近模板最小高 44。
        //
        // 容差 8：egui 0.38 下单行回复高度约 51pt，与模板最小高 44pt 接近；
        // 该阈值仍能与引用块（100pt 量级）明确区分。
        assert!(
            reply <= super::REPLY_MIN_H + 8.0,
            "回复高度 {reply:.1} 应接近 44"
        );
        // 引用放 5 行：明显更高，但仍有上限（不会画 30 行）。
        assert!(
            quote > reply + 20.0,
            "引用 {quote:.1} 应明显高于回复 {reply:.1}"
        );
        assert!(quote < 44.0 * 4.0, "引用高度 {quote:.1} 应有 5 行上限");
    }

    /// 回复 / 引用块标题取对端 accent 可读主色；只有 accent 缺失（`None`）才回退链接蓝。
    #[test]
    fn reply_block_title_uses_peer_accent() {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(640.0, 480.0),
        ));
        for (quote, accent) in [(false, Some(3u8)), (true, Some(5u8)), (true, None)] {
            let mut msg = text_message(9702, false, 1_700_000_000, String::new());
            msg.reply_to_id = 700;
            msg.reply_to = Some(crate::store::message::ReplyPreview {
                sender: "喵喵".to_string(),
                text: "引用".to_string(),
                quote,
                accent,
                ..Default::default()
            });
            let expected = crate::theme::peer_accent_color(accent);
            let mut output = ctx.run_ui(input.clone(), |ui| {
                ui.set_width(300.0);
                super::reply_block(ui, &msg);
            });
            output.textures_delta.clear();
            assert!(
                output.shapes.iter().any(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => {
                        text.galley.job.text.contains("喵喵")
                            && (text.fallback_color == expected
                                || text
                                    .galley
                                    .job
                                    .sections
                                    .iter()
                                    .any(|section| section.format.color == expected))
                    }
                    _ => false,
                }),
                "引用块标题应取对端 accent 色（quote={quote}, accent={accent:?}）"
            );
        }
    }

    /// 探针阶段引用块只报 144 最小宽度，不把气泡撑到 `BUBBLE_MAX`。
    #[test]
    fn reply_block_does_not_stretch_bubble_in_probe() {
        let mut msg = text_message(701, false, 1_700_000_000, "嗯".to_owned());
        msg.reply_to_id = 699;
        msg.reply_to = Some(crate::store::message::ReplyPreview {
            sender: "喵喵".to_owned(),
            text: "引用".to_owned(),
            quote: true,
            accent: Some(5),
            background_emoji: Some(900_008),
            ..Default::default()
        });
        let width = width_incoming(&msg);
        assert!(
            width <= super::BUBBLE_MAX + 4.0,
            "引用块把气泡撑宽了：{width:.1}"
        );
    }

    /// 状态行落位规则：内联 = 末行剩余宽度 ≥ 间距 + 整段状态行宽。
    #[test]
    fn status_inline_needs_room_for_gap_and_meta() {
        let roomy = LastLine {
            end_x: 100.0,
            center_y: 12.0,
            right: 400.0,
        };
        assert!(status_fits_inline(roomy, 120.0));
        assert!(!status_fits_inline(roomy, 300.0));

        // 剩余正好 60：4pt 间距 + 56pt 状态行放得下，57pt 就放不下。
        let tight = LastLine {
            end_x: 340.0,
            center_y: 12.0,
            right: 400.0,
        };
        assert!(status_fits_inline(tight, 56.0));
        assert!(!status_fits_inline(tight, 57.0));
    }

    /// 那样再叠加普通气泡的 8pt 内边距。
    #[test]
    fn media_with_caption_keeps_two_point_side_inset() {
        let msg = media_message(9401, false, "说明文字");
        assert_eq!(msg.shape(), Shape::Bubble);
        let width = width_incoming(&msg);
        assert!(
            (width - BUBBLE_MAX).abs() <= 2.0,
            "媒体气泡总宽应保持 {BUBBLE_MAX:.1}，实际 {width:.1}"
        );
    }

    /// 文件相册气泡的左右让位：外框直接留 8pt，竖排卡片不再二次内缩，
    /// 所以气泡宽度 = 卡片宽度 + 左右各 8（右侧下载按钮不会贴到气泡边缘）。
    #[test]
    fn file_album_bubble_keeps_eight_point_symmetric_inset() {
        use crate::store::message::FileItem;

        let mut first = text_message(9501, false, 1_700_000_000, "文件".to_owned());
        first.album_id = 9500;
        first.content = MessageContent::File(FileItem {
            name: "プリンセスナジー.zip.001".to_owned(),
            size: 1_900_000_000,
            album_id: 9500,
            ..FileItem::default()
        });
        let mut second = first.clone();
        second.id = 9502;
        second.content = MessageContent::File(FileItem {
            name: "プリンセスナジー.zip.002".to_owned(),
            size: 227_700_000,
            album_id: 9500,
            ..FileItem::default()
        });
        let album = [&first, &second];

        let mut card_w = 0.0;
        let mut bubble_w = 0.0;
        egui::__run_test_ui(|ui| {
            ui.set_width(700.0);
            card_w = super::file::stacked_width(ui);
            bubble_w = super::album_bubble_block(
                ui,
                &album,
                BUBBLE_MAX,
                None,
                super::RowOpts {
                    comments_allowed: false,
                    ..Default::default()
                },
            )
            .width();
        });
        assert!(
            (bubble_w - (card_w + BUBBLE_TEXT_PAD_X * 2.0)).abs() <= 1.0,
            "文件相册气泡宽度 {bubble_w}，应为卡片 {card_w} + 左右各 {BUBBLE_TEXT_PAD_X}"
        );
    }

    /// 编辑时间三档：今天 / 昨天 / 更早。
    #[test]
    fn edit_date_text_follows_unigram_three_tiers() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        // 未编辑 / 无效时间戳：空串，菜单不显示这一行。
        assert_eq!(edit_date_text(0), "");
        assert_eq!(edit_date_text(-5), "");

        // 今天：带 HH:MM。
        let today = edit_date_text(now);
        assert!(
            today.contains(&clock_text(now)),
            "今天应带具体时间：{today}"
        );

        // 昨天：文案里有「昨天」。
        let yesterday = edit_date_text(now - 86_400);
        assert!(
            yesterday.contains("昨天") || yesterday.to_lowercase().contains("yesterday"),
            "昨天的编辑时间应写成「昨天」：{yesterday}"
        );

        // 更早：带日期（月日）。
        let older = edit_date_text(now - 86_400 * 10);
        assert!(
            older.contains('月') || older.chars().any(|c| c.is_ascii_digit()),
            "更早的编辑时间应带日期：{older}"
        );
    }

    /// 短消息带观看量：状态行内联在正文末行，气泡跟着变宽包住它。
    #[test]
    fn views_widen_short_bubble_instead_of_wrapping() {
        let mut plain = text_message(9101, false, 1_700_000_000, "收到".to_owned());
        plain.views = 0;
        let mut viewed = plain.clone();
        viewed.views = 1234;
        let plain_width = width_incoming(&plain);
        let viewed_width = width_incoming(&viewed);
        assert!(
            viewed_width - plain_width > 20.0,
            "观看数没有内联进末行：无观看 {} / 有观看 {}",
            plain_width,
            viewed_width
        );
    }

    /// 频道帖子的评论条铺满气泡内容宽度，但不能把气泡撑到 `max-w-[70%]`。
    ///
    /// 气泡都会涨到 BUBBLE_MAX（460），和正文长短无关——看上去所有气泡被统一成
    /// 同一个宽度（真实数据截图里的「小报表」短帖就是这样）。
    #[test]
    fn comments_bar_fills_bubble_without_stretching_it() {
        // 只有短正文：气泡最多被评论条自身「图标 + 文案 + 箭头」最小宽度撑开。
        let bare = text_message(9201, false, 1_700_000_000, "小报表".to_owned());
        let bare_width = width_incoming(&bare);

        let mut post = bare.clone();
        post.channel_post = true;
        post.reply_info = Some(crate::store::models::ReplyInfoView {
            reply_count: 3,
            ..Default::default()
        });
        let post_width = width_incoming(&post);
        assert!(
            post_width < 320.0,
            "评论条把短帖气泡撑到 {post_width:.1}（BUBBLE_MAX = {BUBBLE_MAX}）"
        );
        assert!(post_width >= bare_width, "评论条不应缩窄气泡");
        // 右对齐探针路径（自己发的消息用）也要量出同样的宽度。
        let post_outgoing = width_outgoing(&post);
        assert!(
            (post_outgoing - post_width).abs() <= 2.0,
            "探针与正式绘制宽度不一致：{post_outgoing:.1} / {post_width:.1}"
        );

        assert!(
            post_width - bare_width <= 140.0,
            "评论条撑宽超过自身最小宽度：有评论条 {post_width:.1} / 无 {bare_width:.1}"
        );

        // 正文比评论条宽时，气泡仍按正文宽度，评论条只是铺满它。
        let long = text_message(
            9202,
            false,
            1_700_000_060,
            "桌面端 12.1 讨论帖：你最期待哪个功能？".to_owned(),
        );
        let long_width = width_incoming(&long);
        let mut long_post = long.clone();
        long_post.channel_post = true;
        long_post.reply_info = Some(crate::store::models::ReplyInfoView {
            reply_count: 3,
            ..Default::default()
        });
        let long_post_width = width_incoming(&long_post);
        assert!(
            (long_post_width - long_width).abs() <= 2.0,
            "正文已比评论条宽，气泡宽度不该变：{long_post_width:.1} / {long_width:.1}"
        );

        // 四位数评论数 + 观看量 + 署名：最小宽度变大，但仍远小于上限（不是被统一撑满）。
        let mut many = post.clone();
        many.views = 47;
        many.signature = Some("xiaoqvan".to_owned());
        many.reply_info = Some(crate::store::models::ReplyInfoView {
            reply_count: 1234,
            last_message_id: 9,
            last_read_inbox_message_id: 1,
            ..Default::default()
        });
        let many_width = width_incoming(&many);
        assert!(
            many_width < BUBBLE_MAX - 40.0,
            "大评论数把气泡撑到 {many_width:.1}，接近上限"
        );
        assert!(many_width >= post_width, "评论数不应缩窄气泡");
    }

    /// 相册分组必须读消息根上的 `media_album_id`（`MessageView.album_id`）。
    ///
    /// 图片 / 视频相册永远分不开——两张图会画成两条各带时间戳的独立消息。
    #[test]
    fn album_group_id_uses_message_level_album_id() {
        let mut first = text_message(9401, false, 1_700_000_000, "相册 1".to_owned());
        first.content = MessageContent::Media(crate::store::message::MediaContent {
            caption: String::new(),
            ..Default::default()
        });
        first.album_id = 77;
        let mut second = first.clone();
        second.id = 9402;
        second.album_id = 77;

        assert_eq!(album_group_id(&first), 77);
        assert_eq!(album_group_id(&second), 77);

        // 非相册消息：0 = 不参与分组。
        let plain = text_message(9403, false, 1_700_000_060, "普通".to_owned());
        assert_eq!(album_group_id(&plain), 0);

        // content 内部的 id 仍然兜底（文件相册等旧路径）。
        let mut file_album = first.clone();
        file_album.album_id = 0;
        if let MessageContent::Media(media) = &mut file_album.content {
            media.album_id = 88;
        }
        assert_eq!(album_group_id(&file_album), 88);
    }

    /// 发送者名跟随对端 accent（`peer_accent_color`），不再固定链接蓝；
    /// 只有 accent 缺失（`None`）时才回退 `theme::link()`。实际绘制取 `msg.accent`。
    #[test]
    fn sender_name_uses_peer_accent() {
        let previous_dark = crate::theme::is_dark();
        for dark in [false, true] {
            crate::theme::set_dark(dark);
            let accent = crate::theme::peer_accent_color(Some(3));
            assert_ne!(
                accent,
                crate::theme::link(),
                "有 accent 时发送者名不能退回固定链接蓝（dark={dark}）"
            );
            assert_eq!(
                crate::theme::peer_accent_color(None),
                crate::theme::link(),
                "无 accent 才回退链接蓝（dark={dark}）"
            );
        }
        crate::theme::set_dark(previous_dark);

        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let mut msg = text_message(9701, false, 1_700_000_000, String::new());
        msg.accent = 3;
        let expected = crate::theme::peer_accent_color(Some(msg.accent));
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(640.0, 480.0),
        ));
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_width(400.0);
            super::draw_sender_name(ui, &msg, "阿泽");
        });
        output.textures_delta.clear();
        assert!(output.shapes.iter().any(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => {
                text.galley.job.text.contains("阿泽")
                    && text
                        .galley
                        .job
                        .sections
                        .iter()
                        .any(|section| section.format.color == expected)
            }
            _ => false,
        }));
    }

    /// 成员标签配色：群主 / 管理员 15% 胶囊 + 暗一档文字，
    /// 普通成员只用灰字（明暗各一档）。
    #[test]
    fn member_tag_colors_match_unigram() {
        let previous_dark = crate::theme::is_dark();
        assert_eq!(
            theme::member_tag_owner(),
            egui::Color32::from_rgb(0x65, 0x60, 0xf6)
        );
        assert_eq!(
            theme::member_tag_admin(),
            egui::Color32::from_rgb(0x75, 0xc8, 0x73)
        );
        assert_eq!(
            theme::member_tag_owner_text(),
            egui::Color32::from_rgb(0x50, 0x4b, 0xdd)
        );
        assert_eq!(
            theme::member_tag_admin_text(),
            egui::Color32::from_rgb(0x5e, 0xaf, 0x5c)
        );
        let [_, _, _, owner_alpha] = theme::member_tag_owner_bg().to_srgba_unmultiplied();
        let [_, _, _, admin_alpha] = theme::member_tag_admin_bg().to_srgba_unmultiplied();
        assert_eq!(owner_alpha, 38, "Unigram 胶囊底色透明度 0.15");
        assert_eq!(admin_alpha, 38, "Unigram 胶囊底色透明度 0.15");

        crate::theme::set_dark(false);
        assert_eq!(
            theme::member_tag_member(),
            egui::Color32::from_rgb(0xa1, 0xad, 0xb6)
        );
        crate::theme::set_dark(true);
        assert_eq!(
            theme::member_tag_member(),
            egui::Color32::from_rgb(0x6d, 0x7f, 0x8f)
        );
        crate::theme::set_dark(previous_dark);
    }

    /// 消息头实际画出标签：群主胶囊与文字都进入绘制列表；普通成员标签不画胶囊底色。
    #[test]
    fn sender_header_draws_unigram_member_tag() {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let mut msg = text_message(9601, false, 1_700_000_010, "群主消息".to_owned());
        msg.member_tag = Some(crate::store::member_tags::MemberTag {
            text: "群主".to_owned(),
            rank: crate::store::member_tags::MemberTagRank::Owner,
        });
        let opts = RowOpts {
            show_sender_name: true,
            show_avatar_column: true,
            ..RowOpts::default()
        };
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(640.0, 480.0),
        ));
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_width(640.0);
            row(ui, &msg, Neighbors::default(), opts);
        });
        output.textures_delta.clear();
        assert!(output.shapes.iter().any(|clipped| {
            matches!(
                &clipped.shape,
                egui::Shape::Rect(rect) if rect.fill == theme::member_tag_owner_bg()
            )
        }));
        assert!(output.shapes.iter().any(|clipped| {
            matches!(
                &clipped.shape,
                egui::Shape::Text(text) if text.galley.job.text.contains("群主")
            )
        }));
    }

    #[test]
    fn group_media_sender_header_draws_member_tag() {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let mut msg = text_message(9602, false, 1_700_000_020, "图片消息".to_owned());
        msg.content = MessageContent::Media(crate::store::message::MediaContent::default());
        msg.member_tag = Some(crate::store::member_tags::MemberTag {
            text: "值班".to_owned(),
            rank: crate::store::member_tags::MemberTagRank::Admin,
        });
        let opts = RowOpts {
            show_sender_name: true,
            show_avatar_column: true,
            ..RowOpts::default()
        };
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(640.0, 480.0),
        ));
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_width(640.0);
            row(ui, &msg, Neighbors::default(), opts);
        });
        output.textures_delta.clear();
        assert!(output.shapes.iter().any(|clipped| {
            matches!(
                &clipped.shape,
                egui::Shape::Rect(rect) if rect.fill == theme::member_tag_admin_bg()
            )
        }));
        assert!(output.shapes.iter().any(|clipped| {
            matches!(
                &clipped.shape,
                egui::Shape::Text(text) if text.galley.job.text.contains("值班")
            )
        }));
    }

    #[test]
    fn long_member_tag_shrinks_inside_narrow_group_message() {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let mut msg = text_message(9603, false, 1_700_000_030, "hi".to_owned());
        msg.sender = "阿泽".to_owned();
        msg.member_tag = Some(crate::store::member_tags::MemberTag {
            text: "这是一个非常非常长的值班管理员头衔".to_owned(),
            rank: crate::store::member_tags::MemberTagRank::Admin,
        });
        let opts = RowOpts {
            show_sender_name: true,
            ..RowOpts::default()
        };
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(180.0, 300.0),
        ));
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_width(180.0);
            row(ui, &msg, Neighbors::default(), opts);
        });
        output.textures_delta.clear();
        let badge = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) if rect.fill == theme::member_tag_admin_bg() => {
                    Some(rect.rect)
                }
                _ => None,
            });
        let badge = badge.expect("窄气泡里仍应画出管理员标签");
        assert!(
            badge.width() < 100.0,
            "长标签应省略而不是撑出窄气泡：{badge:?}"
        );
        assert!(badge.left() >= 0.0, "标签不能溢出气泡左侧：{badge:?}");
        assert!(
            output.shapes.iter().any(|clipped| {
                matches!(
                    &clipped.shape,
                    egui::Shape::Text(text) if text.galley.job.text.contains("阿泽")
                )
            }),
            "标签压缩时发送者名仍应保留"
        );
    }

    #[test]
    fn anonymous_group_admin_signature_moves_to_member_tag_without_duplicate_status() {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let mut msg = text_message(9604, false, 1_700_000_040, "匿名管理员消息".to_owned());
        msg.sender = "设计组".to_owned();
        msg.sender_id = 100;
        msg.sender_chat = true;
        msg.signature = Some("值班管理".to_owned());
        msg.member_tag = Some(crate::store::member_tags::MemberTag {
            text: "值班管理".to_owned(),
            rank: crate::store::member_tags::MemberTagRank::Member,
        });
        let opts = RowOpts {
            show_sender_name: true,
            show_avatar_column: true,
            ..RowOpts::default()
        };
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(640.0, 480.0),
        ));
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_width(640.0);
            row(ui, &msg, Neighbors::default(), opts);
        });
        output.textures_delta.clear();
        assert!(output.shapes.iter().any(|clipped| {
            matches!(
                &clipped.shape,
                egui::Shape::Text(text) if text.galley.job.text == "值班管理"
            )
        }));
        assert!(
            !output.shapes.iter().any(|clipped| {
                matches!(
                    &clipped.shape,
                    egui::Shape::Text(text) if text.galley.job.text.contains("· 值班管理")
                )
            }),
            "匿名管理员署名已在右上角显示，状态行不能重复"
        );
    }

    /// 发送者名称显示资格对齐 Unigram：频道身份（图片 / 视频 / 转发）必定显示名称。
    #[test]
    fn sender_name_follows_unigram_rules() {
        let group_opts = RowOpts {
            show_sender_name: true,
            show_sender_avatar: true,
            show_avatar_column: true,
            avatar_radius: 100,
            comments_allowed: true,
            ..RowOpts::default()
        };
        let channel_opts = RowOpts {
            channel_chat: true,
            ..group_opts
        };

        let mut post = text_message(9301, false, 1_700_000_000, "频道帖".to_owned());
        post.channel_post = true;
        assert!(shows_sender_name(&post, channel_opts, true));

        // 频道贴文的图片 / 视频（无说明走 Media，带说明走 Bubble）也要显示名称。
        let mut video_post = post.clone();
        video_post.id = 9306;
        video_post.content = MessageContent::Media(crate::store::message::MediaContent {
            caption: String::new(),
            ..crate::store::message::MediaContent::default()
        });
        assert!(shows_sender_name(&video_post, channel_opts, true));
        assert!(
            sender_name_allowed(&video_post, channel_opts),
            "频道身份不能按媒体形态排除"
        );
        let mut captioned_video = video_post.clone();
        captioned_video.id = 9307;
        captioned_video.content = MessageContent::Media(crate::store::message::MediaContent {
            caption: "带说明的视频".to_owned(),
            ..crate::store::message::MediaContent::default()
        });
        assert!(shows_sender_name(&captioned_video, channel_opts, true));

        // 频道里的 bot / 普通消息（非频道贴文）不显示名字。
        let bot = text_message(9303, false, 1_700_000_030, "bot".to_owned());
        assert!(!shows_sender_name(&bot, channel_opts, true));

        // 频道贴文带转发：频道身份名称行 + 下面的转发头都要保留。
        let mut forwarded = post.clone();
        forwarded.id = 9305;
        forwarded.forward = Some(crate::store::message::ForwardInfo {
            from: "来源频道".to_owned(),
            original_author: None,
            ..Default::default()
        });
        assert!(shows_sender_name(&forwarded, channel_opts, true));

        // 群组：入站普通成员 / 频道身份 / 媒体都显示名称；自己的消息不显示。
        let group = text_message(9302, false, 1_700_000_060, "群消息".to_owned());
        assert!(shows_sender_name(&group, group_opts, true));
        assert!(!shows_sender_name(&group, group_opts, false));
        assert!(!shows_sender_name(&group, RowOpts::default(), true));
        let mut outgoing = group.clone();
        outgoing.outgoing = true;
        outgoing.sender = "我".to_owned();
        assert!(!shows_sender_name(&outgoing, group_opts, true));
        let mut group_photo = group.clone();
        group_photo.id = 9308;
        group_photo.content = video_post.content.clone();
        assert!(shows_sender_name(&group_photo, group_opts, true));
        let mut channel_identity = group.clone();
        channel_identity.id = 9309;
        channel_identity.sender_chat = true;
        channel_identity.sender = "群内频道身份".to_owned();
        channel_identity.content = video_post.content.clone();
        assert!(shows_sender_name(&channel_identity, group_opts, true));

        // light 内容（贴纸 / 骰子 / 圆形视频）不画名称行。
        let mut sticker = post.clone();
        sticker.id = 9310;
        sticker.content = MessageContent::Sticker(Default::default());
        assert!(!shows_sender_name(&sticker, channel_opts, true));
        let mut dice = post.clone();
        dice.id = 9311;
        dice.content = MessageContent::Dice(Default::default());
        assert!(!shows_sender_name(&dice, channel_opts, true));

        // 相邻频道帖不能合并成一组（否则只有第一条显示名字/头像）。
        let mut second_post = post.clone();
        second_post.id = 9304;
        second_post.date += 30;
        assert!(
            is_group_start(&second_post, Some(&post), false),
            "相邻频道帖应各自成组"
        );
        let mut adjacent_bot = bot.clone();
        adjacent_bot.date += 30;
        assert!(is_group_start(&adjacent_bot, Some(&post), false));
    }

    /// 时间区署名：转发头已带署名、频道开启身份显示时不重复。
    #[test]
    fn footer_signature_hides_duplicate_forward_and_channel_identity() {
        let identity_on = RowOpts {
            channel_chat: true,
            show_sender_avatar: true,
            ..RowOpts::default()
        };
        let identity_off = RowOpts {
            show_sender_avatar: false,
            ..identity_on
        };
        let mut post = text_message(9501, false, 1_700_000_000, "频道帖".to_owned());
        post.channel_post = true;
        post.signature = Some("喵 喵".to_owned());
        assert_eq!(
            footer_signature(&post, identity_on),
            None,
            "开启身份显示时右下角时间区不应再显示名称 / 署名"
        );
        assert_eq!(
            footer_signature(&post, identity_off),
            Some("喵 喵"),
            "未开启身份显示时保留时间区署名"
        );

        let mut forwarded = text_message(9502, false, 1_700_000_060, "转发".to_owned());
        forwarded.forward = Some(crate::store::message::ForwardInfo {
            from: "XiaoQvan的杂货铺".to_owned(),
            original_author: Some("喵 喵".to_owned()),
            ..Default::default()
        });
        forwarded.signature = Some("喵 喵".to_owned());
        assert_eq!(
            footer_signature(&forwarded, RowOpts::default()),
            None,
            "署名已在转发头名称后的括号里显示，时间区不重复"
        );
    }

    /// 转发头两行：第一行「转发自」，第二行头像 + 名称 + (署名)。
    #[test]
    fn forward_header_draws_source_name_and_signature_below_label() {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let mut msg = text_message(9602, false, 1_700_000_000, "妈呀".to_owned());
        msg.forward = Some(crate::store::message::ForwardInfo {
            from: "XiaoQvan的杂货铺".to_owned(),
            original_author: Some("喵 喵".to_owned()),
            accent: 3,
            ..Default::default()
        });
        msg.forward_chat_id = -1001;
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(640.0, 480.0),
        ));
        let mut height = 0.0;
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_width(400.0);
            let before = ui.cursor().min.y;
            super::forward_block(ui, &msg);
            height = ui.cursor().min.y - before;
        });
        output.textures_delta.clear();
        let texts: Vec<String> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                _ => None,
            })
            .collect();
        assert!(
            texts
                .iter()
                .any(|text| text.contains(&crate::i18n::tr("ForwardedFrom", "转发自"))),
            "第一行必须是转发自：{texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|text| text.contains("XiaoQvan的杂货铺 (喵 喵)")),
            "第二行必须是名称 + (署名)：{texts:?}"
        );
        assert!(height >= 30.0, "两行布局高度应至少 30pt，实际 {height}");
        // 「转发自」与来源名都取来源对端 accent 可读主色。
        let expected = crate::theme::peer_accent_color(Some(3));
        let accent_texts = output
            .shapes
            .iter()
            .filter(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => {
                    let label = &text.galley.job.text;
                    (label.contains(&crate::i18n::tr("ForwardedFrom", "转发自"))
                        || label.contains("XiaoQvan的杂货铺 (喵 喵)"))
                        && (text.fallback_color == expected
                            || text
                                .galley
                                .job
                                .sections
                                .iter()
                                .any(|section| section.format.color == expected))
                }
                _ => false,
            })
            .count();
        assert!(
            accent_texts >= 2,
            "「转发自」与来源名都应取对端 accent 色，实际匹配 {accent_texts} 段"
        );
    }

    /// 名称行带「名称 给 调用者 通过 @bot」幽灵消息后缀。
    #[test]
    fn sender_name_includes_guest_and_via_bot_suffix() {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let mut msg = text_message(9603, false, 1_700_000_000, "正文".to_owned());
        msg.guest_bot_caller = Some("召唤者".to_owned());
        msg.via_bot_username = Some("HelperBot".to_owned());
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(640.0, 480.0),
        ));
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_width(400.0);
            super::draw_sender_name(ui, &msg, "Alice");
        });
        output.textures_delta.clear();
        let expected = format!(
            "Alice {} 召唤者 {} @HelperBot",
            crate::i18n::tr("GuestBotFor", "给").trim(),
            crate::i18n::tr("ViaBot", "通过").trim()
        );
        assert!(
            output.shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::Shape::Text(text) if text.galley.job.text.contains(&expected))
            }),
            "名称行应显示 via bot / guest bot 后缀：{expected}"
        );
    }

    fn media_render_status(msg: &MessageView, opts: RowOpts) -> (egui::Context, egui::FullOutput) {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(640.0, 480.0),
        ));
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_width(640.0);
            super::row(ui, msg, Neighbors::default(), opts);
        });
        output.textures_delta.clear();
        (ctx, output)
    }

    /// 贴纸的时间 / 观看数用胶囊叠在贴纸内部右下角，不再另起底部状态行。
    #[test]
    fn sticker_status_is_capsule_inside_sticker() {
        let mut msg = text_message(9701, false, 1_700_000_000, String::new());
        msg.content = MessageContent::Sticker(crate::store::message::StickerItem {
            width: 512,
            height: 512,
            ..Default::default()
        });
        msg.views = 5;
        let opts = RowOpts {
            show_avatar_column: false,
            comments_allowed: false,
            ..RowOpts::default()
        };
        let (ctx, output) = media_render_status(&msg, opts);
        let sticker_rect = ctx
            .data(|data| data.get_temp::<egui::Rect>(super::media_rect_id(msg.id)))
            .expect("贴纸应记录自身矩形");
        let time = super::clock_text(msg.date);
        let mut time_hits = 0;
        let mut pill = None;
        for clipped in &output.shapes {
            match &clipped.shape {
                egui::Shape::Text(text) if text.galley.job.text.contains(&time) => {
                    time_hits += 1;
                    assert!(
                        sticker_rect.contains(text.pos),
                        "时间必须在贴纸内部：text={:?} sticker={sticker_rect:?}",
                        text.pos
                    );
                }
                egui::Shape::Rect(rect)
                    if rect.fill == egui::Color32::from_black_alpha(64)
                        && rect.corner_radius == egui::CornerRadius::same(255) =>
                {
                    pill = Some(rect.rect);
                }
                _ => {}
            }
        }
        assert_eq!(time_hits, 1, "贴纸只画一次时间胶囊，不应再有底部状态行");
        let pill = pill.expect("贴纸内部应画胶囊");
        assert!(
            sticker_rect.contains_rect(pill),
            "胶囊必须完全落在贴纸矩形内：pill={pill:?} sticker={sticker_rect:?}"
        );
        assert!(
            pill.bottom() <= sticker_rect.bottom() - 4.0
                && pill.right() <= sticker_rect.right() - 4.0,
            "胶囊应贴贴纸右下角并保留内边距"
        );
    }

    /// 纯图片 / 视频（无说明文字）同样把时间胶囊压在媒体内部；有回应也保持该规则。
    #[test]
    fn pure_photo_and_video_status_is_capsule_inside_media() {
        for (index, media_type) in [
            crate::store::message::MediaType::Photo,
            crate::store::message::MediaType::Video,
        ]
        .into_iter()
        .enumerate()
        {
            let mut msg = text_message(9710 + index as i64, false, 1_700_000_060, String::new());
            msg.content = MessageContent::Media(crate::store::message::MediaContent {
                media: media_type,
                caption: String::new(),
                width: 640,
                height: 420,
                ..Default::default()
            });
            msg.views = 7;
            let opts = RowOpts {
                show_avatar_column: false,
                comments_allowed: false,
                ..RowOpts::default()
            };
            let (ctx, output) = media_render_status(&msg, opts);
            let media_rect = ctx
                .data(|data| data.get_temp::<egui::Rect>(super::media_rect_id(msg.id)))
                .expect("媒体应记录自身矩形");
            let time = super::clock_text(msg.date);
            let mut time_hits = 0;
            let mut pill = None;
            for clipped in &output.shapes {
                match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.job.text.contains(&time) => {
                        time_hits += 1;
                        assert!(
                            media_rect.contains(text.pos),
                            "{media_type:?} 的时间应在媒体内部：text={:?} media={media_rect:?}",
                            text.pos
                        );
                    }
                    egui::Shape::Rect(rect)
                        if rect.fill == egui::Color32::from_black_alpha(64)
                            && rect.corner_radius == egui::CornerRadius::same(255) =>
                    {
                        pill = Some(rect.rect);
                    }
                    _ => {}
                }
            }
            assert_eq!(time_hits, 1, "{media_type:?} 只应画一次时间胶囊");
            let pill = pill.expect("纯媒体内部应画胶囊");
            assert!(
                media_rect.contains_rect(pill),
                "{media_type:?} 的胶囊必须完全落在媒体矩形内"
            );
        }

        // 纯媒体即使带回应，也仍走媒体内胶囊（不再退回底部状态行）。
        let mut with_reaction = text_message(9720, false, 1_700_000_120, String::new());
        with_reaction.content = MessageContent::Media(crate::store::message::MediaContent {
            media: crate::store::message::MediaType::Photo,
            caption: String::new(),
            width: 640,
            height: 420,
            ..Default::default()
        });
        with_reaction
            .reactions
            .push(crate::store::message::Reaction {
                emoji: "👍".to_owned(),
                count: 1,
                ..Default::default()
            });
        egui::__run_test_ui(|ui| {
            assert!(
                super::media_status_over_image(ui, &with_reaction, true),
                "纯图片带回应时仍应把时间放进图片胶囊"
            );
        });
    }

    /// 本进程里所有 ctx 共用一份临时数据（`Id::unique` 不按 ctx 分），
    /// 并行测试会把气泡圆角 / 头像列写成别人的值：读之前先清掉。
    fn reset_row_style(ctx: &egui::Context) {
        ctx.data_mut(|d| {
            d.remove_temp::<u8>(egui::Id::unique(BUBBLE_RADIUS_ID));
            d.remove_temp::<bool>(egui::Id::unique(BUBBLE_SYMMETRICAL_ID));
            d.remove_temp::<f32>(egui::Id::unique(ROW_AVATAR_RIGHT_ID));
        });
    }

    /// 气泡实际画出来的圆角跟着头像走：群聊入站消息左下角是小圆角；
    /// 私聊 / 频道（无头像列）与出站消息四角同值。
    #[test]
    fn bubble_painted_corner_follows_avatar() {
        let incoming = text_message(9601, false, 1_700_000_300, "群聊消息".to_owned());
        let outgoing = text_message(9602, true, 1_700_000_301, "自己的消息".to_owned());
        const RADIUS: u8 = 20;
        // `row` 画出的气泡底面（`Frame::fill` 那一层，装在 `Shape::Vec` 里）用的圆角。
        let painted = |msg: &MessageView, opts: RowOpts| {
            let ctx = egui::Context::default();
            let _ = crate::theme::setup(&ctx);
            reset_row_style(&ctx);
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(700.0, 600.0),
            ));
            let mut out = ctx.run_ui(input, |ui| {
                ui.set_width(700.0);
                row(ui, msg, Neighbors::default(), opts);
            });
            out.textures_delta.clear();
            let fill = bubble_fill(msg);
            out.shapes
                .iter()
                .find_map(|clipped| bubble_under(&clipped.shape, fill))
                .expect("消息行应画出气泡底面")
        };
        let with_avatar = RowOpts {
            show_sender_name: true,
            show_avatar_column: true,
            bubble_radius: RADIUS,
            ..RowOpts::default()
        };
        let no_avatar = RowOpts {
            show_sender_name: false,
            show_avatar_column: false,
            bubble_radius: RADIUS,
            ..RowOpts::default()
        };
        assert_eq!(
            painted(&incoming, with_avatar),
            egui::CornerRadius {
                nw: RADIUS,
                ne: RADIUS,
                sw: BUBBLE_TAIL_RADIUS,
                se: RADIUS,
            },
            "群聊入站气泡只在左下角跟头像"
        );
        assert_eq!(
            painted(&incoming, no_avatar),
            egui::CornerRadius::same(RADIUS),
            "私聊 / 频道没有头像就不削角"
        );
        assert_eq!(
            painted(&outgoing, with_avatar),
            egui::CornerRadius::same(RADIUS),
            "自己发的消息没有头像，四角同值"
        );
    }

    /// 在形状树里找 `Frame::fill` 的气泡底面：`Frame::paint` 把「投影 + 底面」包进
    /// `Shape::Vec`，前面那个元素 `blur_width > 0` 是投影，底面就是同色的无模糊矩形。
    fn bubble_under(shape: &egui::Shape, fill: egui::Color32) -> Option<egui::CornerRadius> {
        match shape {
            egui::Shape::Rect(rect) if rect.fill == fill && rect.blur_width <= 0.0 => {
                Some(rect.corner_radius)
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| bubble_under(shape, fill)),
            _ => None,
        }
    }

    /// 文件相册（卡片气泡）同一条规则：群聊入站左下角跟头像，没有头像列时四角同值。
    #[test]
    fn album_bubble_corner_follows_avatar() {
        use crate::store::message::FileItem;
        let mut first = text_message(9651, false, 1_700_000_500, "文件".to_owned());
        first.album_id = 9650;
        first.content = MessageContent::File(FileItem {
            name: "相册文件.zip.001".to_owned(),
            size: 1_900_000_000,
            album_id: 9650,
            ..FileItem::default()
        });
        let mut second = first.clone();
        second.id = 9652;
        second.content = MessageContent::File(FileItem {
            name: "相册文件.zip.002".to_owned(),
            size: 227_700_000,
            album_id: 9650,
            ..FileItem::default()
        });
        let album = [&first, &second];
        const RADIUS: u8 = 20;
        let painted = |opts: RowOpts| {
            let ctx = egui::Context::default();
            let _ = crate::theme::setup(&ctx);
            reset_row_style(&ctx);
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(700.0, 600.0),
            ));
            let mut out = ctx.run_ui(input, |ui| {
                ui.set_width(700.0);
                album_row(ui, &album, None, opts);
            });
            out.textures_delta.clear();
            let fill = bubble_fill(&first);
            out.shapes
                .iter()
                .find_map(|clipped| bubble_under(&clipped.shape, fill))
                .expect("相册行应画出卡片底面")
        };
        let with_avatar = RowOpts {
            show_sender_name: true,
            show_avatar_column: true,
            bubble_radius: RADIUS,
            ..RowOpts::default()
        };
        let no_avatar = RowOpts {
            show_sender_name: false,
            show_avatar_column: false,
            bubble_radius: RADIUS,
            ..RowOpts::default()
        };
        assert_eq!(
            painted(with_avatar),
            egui::CornerRadius {
                nw: RADIUS,
                ne: RADIUS,
                sw: BUBBLE_TAIL_RADIUS,
                se: RADIUS,
            }
        );
        assert_eq!(painted(no_avatar), egui::CornerRadius::same(RADIUS));
    }

    /// 一对一私聊 / 机器人私聊不占头像列、也不出发送者名行。
    ///
    /// 私聊里只有自己与对方两个人，头像和名字都是冗余信息。
    /// 群组 / 频道仍按原规则显示。
    #[test]
    fn private_chat_reserves_no_avatar_column() {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let msg = text_message(9401, false, 1_700_000_100, "私聊消息".to_owned());
        let private = RowOpts {
            show_sender_name: false,
            show_avatar_column: false,
            ..RowOpts::default()
        };
        let group = RowOpts {
            show_sender_name: true,
            show_avatar_column: true,
            ..RowOpts::default()
        };

        // 头像是否真的占了列：`row` 在分组首行会把头像矩形写进 ctx，
        // 私聊不写（`note_avatar_rect` 只在 `show_avatar` 为真时调用）。
        let painted = |opts: RowOpts| {
            let ctx = egui::Context::default();
            let _ = crate::theme::setup(&ctx);
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(700.0, 600.0),
            ));
            let mut out = ctx.run_ui(input, |ui| {
                ui.set_width(700.0);
                row(ui, &msg, Neighbors::default(), opts);
            });
            out.textures_delta.clear();
            ctx.data(|data| {
                data.get_temp::<egui::Rect>(egui::Id::unique(("message-avatar-rect", msg.id)))
            })
            .is_some()
        };
        assert!(!painted(private), "私聊不应占头像列");
        assert!(painted(group), "群组应保留头像列");

        // 名字行开关按 App 传入的 `show_sender_name` 走，两条开关互不串味。
        assert!(!shows_sender_name(&msg, private, true));
        assert!(shows_sender_name(&msg, group, true));
    }
    /// 头像挂在**分组末行**、贴那一条的气泡底。
    ///
    /// 连续三条同一个人发的消息：只有最后一条留下头像矩形，前两条只占列宽不画像素；
    /// 中间插入未读分隔条（`break_after`）时，前一条也得收成组末并画头像。
    #[test]
    fn avatar_sits_on_last_row_of_group() {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let first = text_message(9501, false, 1_700_000_200, "第一条".to_owned());
        let second = text_message(9502, false, 1_700_000_201, "第二条".to_owned());
        let third = text_message(9503, false, 1_700_000_202, "第三条".to_owned());
        let opts = RowOpts {
            show_sender_name: true,
            show_avatar_column: true,
            ..RowOpts::default()
        };

        let avatar_of = |break_after_second: bool| -> Vec<i64> {
            let ctx = egui::Context::default();
            let _ = crate::theme::setup(&ctx);
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(700.0, 600.0),
            ));
            let mut out = ctx.run_ui(input, |ui| {
                ui.set_width(700.0);
                row(
                    ui,
                    &first,
                    Neighbors {
                        next: Some(&second),
                        ..Neighbors::default()
                    },
                    opts,
                );
                row(
                    ui,
                    &second,
                    Neighbors {
                        prev: Some(&first),
                        next: Some(&third),
                        // 未读分隔条插在第二条与第三条之间：第二条收成组末。
                        break_after: break_after_second,
                        ..Neighbors::default()
                    },
                    opts,
                );
                row(
                    ui,
                    &third,
                    Neighbors {
                        prev: Some(&second),
                        ..Neighbors::default()
                    },
                    opts,
                );
            });
            out.textures_delta.clear();
            ctx.data(|data| {
                [first.id, second.id, third.id]
                    .into_iter()
                    .filter(|id| {
                        data.get_temp::<egui::Rect>(egui::Id::unique(("message-avatar-rect", *id)))
                            .is_some()
                    })
                    .collect()
            })
        };

        assert_eq!(avatar_of(false), vec![third.id], "整组只在最后一条画头像");
        assert_eq!(
            avatar_of(true),
            vec![second.id, third.id],
            "分组被未读分隔条打断时，第二条收成组末并补头像"
        );

        // 分组末行与分组首行是镜像关系。
        assert!(!is_group_end(&first, Some(&second), false));
        assert!(is_group_end(&second, Some(&third), true));
        assert!(is_group_end(&third, None, false));
    }

    /// 右键菜单锚点必须跟着鼠标：按下的一帧不弹，松开的一帧给出指针位置，
    /// 范围内固定偏移，鼠标点哪儿都「不在当前位置」）。
    #[test]
    fn context_click_anchor_follows_pointer() {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        // 一整行（全宽）与行内某个偏左的点：两者中心明显不同，用中心会被这条断言抓住。
        let row = egui::Rect::from_min_size(egui::pos2(40.0, 30.0), egui::vec2(900.0, 80.0));
        let click = egui::pos2(311.0, 57.0);
        let screen = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1100.0, 700.0),
        ));

        let mut press = egui::RawInput::default();
        press.screen_rect = screen;
        press.events = vec![
            egui::Event::PointerMoved(click),
            egui::Event::PointerButton {
                pos: click,
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        let mut seen = Vec::new();
        let mut output = ctx.run_ui(press, |ui| {
            if let Some(pos) = secondary_click_pos(ui, row) {
                seen.push(pos);
            }
        });
        output.textures_delta.clear();
        assert!(seen.is_empty(), "右键按下的一帧不应该弹菜单");

        let mut release = egui::RawInput::default();
        release.screen_rect = screen;
        release.events = vec![egui::Event::PointerButton {
            pos: click,
            button: egui::PointerButton::Secondary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }];
        let mut output = ctx.run_ui(release, |ui| {
            if let Some(pos) = secondary_click_pos(ui, row) {
                seen.push(pos);
            }
        });
        output.textures_delta.clear();
        assert_eq!(seen, vec![click], "菜单锚点必须是鼠标松开的位置");
        assert_ne!(seen[0], row.center(), "菜单锚点退回了行中心");
    }

    /// 右击正文里的可跳转实体：这次右击归实体（打开链接），不再弹消息菜单；
    /// 右击普通正文仍然弹菜单。
    #[test]
    fn context_click_on_entity_opens_entity_instead_of_menu() {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        // 整段正文就是一个 URL：正文矩形中心必然落在链接片段上。
        // 回退扫描路径只上色不挂交互，这里显式给 TDLib 实体（真实数据长这样）。
        let mut link = text_message(
            99_201,
            false,
            1_700_000_000,
            "https://example.com".to_string(),
        );
        if let MessageContent::Text(text) = &mut link.content {
            text.entities = vec![crate::store::message::TextEntity {
                kind: "textEntityTypeUrl".to_string(),
                offset: 0,
                length: "https://example.com".encode_utf16().count() as i32,
                ..Default::default()
            }];
        }
        let plain = text_message(99_202, false, 1_700_000_001, "plain text".to_string());
        let messages = vec![link.clone(), plain.clone()];
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 800.0));
        let secondary = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let run = |events: Vec<egui::Event>, t: f64, fired: &mut Vec<(i64, egui::Pos2)>| {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(screen);
            raw.time = Some(t);
            raw.events = events;
            let mut output = ctx.run_ui(raw, |ui| {
                super::text_selection::after_frame(ui.ctx());
                egui::ScrollArea::vertical().show(ui, |ui| {
                    super::rows_with_context(
                        ui,
                        &messages,
                        super::RowOpts::default(),
                        Some(&mut |id, _rect, pos| fired.push((id, pos))),
                    );
                });
            });
            output.textures_delta.clear();
        };
        let mut fired = Vec::new();
        run(Vec::new(), 0.0, &mut fired);
        run(Vec::new(), 0.01, &mut fired);

        // 右击链接：只发 OpenLink，不弹菜单。
        let body = super::text_selection::body_rect_for(&ctx, link.id).expect("正文矩形");
        let at = body.center();
        let _ = super::take_events(&ctx);
        run(
            vec![egui::Event::PointerMoved(at), secondary(at, true)],
            0.2,
            &mut fired,
        );
        assert!(fired.is_empty(), "右键按下的一帧不应该弹菜单");
        run(vec![secondary(at, false)], 0.3, &mut fired);
        assert!(
            fired.is_empty(),
            "右击可跳转实体不应该弹消息菜单：{fired:?}"
        );
        let events = super::take_events(&ctx);
        assert!(
            events.iter().any(
                |event| matches!(event, MessageUiEvent::OpenLink(url) if url == "https://example.com")
            ),
            "右击链接应该直接打开链接：{events:?}"
        );

        // 右击普通正文：菜单照旧。
        fired.clear();
        let body = super::text_selection::body_rect_for(&ctx, plain.id).expect("正文矩形");
        let at = body.center();
        run(
            vec![egui::Event::PointerMoved(at), secondary(at, true)],
            0.4,
            &mut fired,
        );
        run(vec![secondary(at, false)], 0.5, &mut fired);
        assert_eq!(fired.len(), 1, "右击普通正文仍应弹一次消息菜单");
        assert_eq!(fired[0].0, plain.id);

        // 左键点链接照旧打开（不能被右键处理影响）。
        fired.clear();
        let body = super::text_selection::body_rect_for(&ctx, link.id).expect("正文矩形");
        let at = body.center();
        let primary = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = super::take_events(&ctx);
        run(
            vec![egui::Event::PointerMoved(at), primary(at, true)],
            0.6,
            &mut fired,
        );
        run(vec![primary(at, false)], 0.7, &mut fired);
        let events = super::take_events(&ctx);
        assert!(
            events.iter().any(
                |event| matches!(event, MessageUiEvent::OpenLink(url) if url == "https://example.com")
            ),
            "左键链接仍应打开链接：{events:?}"
        );
    }

    /// 触控语义（用户要求）：轻点消息 = 弹右键菜单；长按正文 = 选词，不再弹菜单。
    #[test]
    fn touch_tap_opens_row_context_menu_and_long_press_selects_text() {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let msg = text_message(99_101, false, 1_700_000_000, "hello world".to_string());
        let other = text_message(99_102, false, 1_700_000_001, "second message".to_string());
        let messages = vec![msg.clone(), other.clone()];
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 800.0));
        let touch = |phase, pos| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(0),
            phase,
            pos,
            force: None,
        };
        let press = |pos| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        let release = |pos| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        };
        let run = |events: Vec<egui::Event>, t: f64, fired: &mut Vec<(i64, egui::Pos2)>| {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(screen);
            raw.time = Some(t);
            raw.events = events;
            let mut output = ctx.run_ui(raw, |ui| {
                // 与 App::ui 一致：after_frame 在消息绘制之前执行。
                super::text_selection::after_frame(ui.ctx());
                egui::ScrollArea::vertical().show(ui, |ui| {
                    super::rows_with_context(
                        ui,
                        &messages,
                        super::RowOpts::default(),
                        Some(&mut |id, _rect, pos| fired.push((id, pos))),
                    );
                });
            });
            output.textures_delta.clear();
        };
        let mut fired = Vec::new();
        run(Vec::new(), 0.0, &mut fired);
        run(Vec::new(), 0.01, &mut fired);
        let body = super::text_selection::body_rect_for(&ctx, msg.id).expect("正文矩形");
        let at = body.left_center() + egui::vec2(2.0, 0.0);

        // 轻点：按下帧不弹，松手帧弹一次，锚点在轻点位置。
        run(
            vec![
                touch(egui::TouchPhase::Start, at),
                egui::Event::PointerMoved(at),
                press(at),
            ],
            0.1,
            &mut fired,
        );
        assert!(fired.is_empty(), "按下帧不应弹菜单");
        run(
            vec![
                touch(egui::TouchPhase::End, at),
                release(at),
                egui::Event::PointerGone,
            ],
            0.2,
            &mut fired,
        );
        assert_eq!(fired.len(), 1, "触控轻点应弹一次消息菜单");
        assert_eq!(fired[0].0, msg.id);
        assert!(
            fired[0].1.distance(at) < 12.0,
            "菜单锚点应在轻点位置附近：{:?} vs {at:?}",
            fired[0].1
        );
        super::text_selection::clear(&ctx);
        fired.clear();

        // 长按：正文选词；0.8s 的长按窗口 / 松手帧都不能再弹消息菜单。
        run(
            vec![
                touch(egui::TouchPhase::Start, at),
                egui::Event::PointerMoved(at),
                press(at),
            ],
            0.3,
            &mut fired,
        );
        for t in [0.4_f64, 0.65, 0.7, 0.85, 0.9] {
            run(
                vec![
                    touch(egui::TouchPhase::Move, at),
                    egui::Event::PointerMoved(at),
                ],
                t,
                &mut fired,
            );
        }
        let (selected, _) =
            super::text_selection::selected_text_for(&ctx, msg.id).expect("长按应选中 hello");
        assert_eq!(selected, "hello");
        assert!(fired.is_empty(), "长按正文选词时不应弹消息菜单：{fired:?}");
        run(
            vec![
                touch(egui::TouchPhase::End, at),
                release(at),
                egui::Event::PointerGone,
            ],
            1.0,
            &mut fired,
        );
        assert!(
            fired.is_empty(),
            "长按选词后的抬手不应弹消息菜单：{fired:?}"
        );
        assert!(
            super::text_selection::has_selection(&ctx, msg.id),
            "松手后选区仍应保留给工具条"
        );

        // 按住选区手柄超过行级长按窗口（0.8s）并松手：不能在手柄下方 / 消息行上误弹菜单。
        let hits = super::text_selection::handle_hits_for_test(&ctx).expect("应有手柄命中区");
        let handle = hits.1.center();
        run(
            vec![
                touch(egui::TouchPhase::Start, handle),
                egui::Event::PointerMoved(handle),
                press(handle),
            ],
            1.1,
            &mut fired,
        );
        for t in [1.2_f64, 1.5, 1.8, 2.0, 2.1] {
            run(
                vec![
                    touch(egui::TouchPhase::Move, handle),
                    egui::Event::PointerMoved(handle),
                ],
                t,
                &mut fired,
            );
        }
        run(
            vec![
                touch(egui::TouchPhase::End, handle),
                release(handle),
                egui::Event::PointerGone,
            ],
            2.2,
            &mut fired,
        );
        assert!(
            fired.is_empty(),
            "按住选区手柄超过长按窗口 / 松手都不应弹消息菜单：{fired:?}"
        );
        assert!(
            super::text_selection::has_selection(&ctx, msg.id),
            "按住手柄松手后选区仍在"
        );

        // 点选区外的空白：取消选区，且这一下不能激活任何消息菜单。
        let blank = egui::pos2(screen.width() - 8.0, at.y);
        assert!(
            !body.expand(12.0).contains(blank),
            "空白点应在正文气泡之外：body={body:?} blank={blank:?}"
        );
        run(Vec::new(), 2.3, &mut fired);
        run(
            vec![
                touch(egui::TouchPhase::Start, blank),
                egui::Event::PointerMoved(blank),
                press(blank),
            ],
            2.4,
            &mut fired,
        );
        assert!(
            !super::text_selection::has_selection(&ctx, msg.id),
            "按下空白处应立即取消选区"
        );
        run(
            vec![
                touch(egui::TouchPhase::End, blank),
                release(blank),
                egui::Event::PointerGone,
            ],
            2.5,
            &mut fired,
        );
        assert!(
            fired.is_empty(),
            "点空白取消选区时不应顺手激活消息菜单：{fired:?}"
        );
        // 下一帧清掉抑制标记；之后再轻点消息仍应正常弹菜单。
        run(Vec::new(), 2.6, &mut fired);
        let other_body =
            super::text_selection::body_rect_for(&ctx, other.id).expect("第二条正文矩形");
        let other_at = other_body.left_center() + egui::vec2(2.0, 0.0);
        run(
            vec![
                touch(egui::TouchPhase::Start, other_at),
                egui::Event::PointerMoved(other_at),
                press(other_at),
            ],
            2.7,
            &mut fired,
        );
        run(
            vec![
                touch(egui::TouchPhase::End, other_at),
                release(other_at),
                egui::Event::PointerGone,
            ],
            2.8,
            &mut fired,
        );
        assert_eq!(
            fired.len(),
            1,
            "取消选区后的下一次轻点应正常弹菜单：{fired:?}"
        );
        assert_eq!(fired[0].0, other.id);

        // 消息行非正文区域：长按也不再弹菜单（旧行为是整行任意处长按都弹）。
        fired.clear();
        run(Vec::new(), 2.9, &mut fired);
        let bubble = super::motion::take_bubble_rect(&ctx, other.id).expect("应登记气泡矩形");
        // 气泡右侧的时间戳区域：在行命中区内、正文触控命中区（body 外扩 8×6）之外。
        let blank = egui::pos2(bubble.right() - 6.0, bubble.center().y);
        assert!(bubble.contains(blank), "点应在气泡内：bubble={bubble:?}");
        assert!(
            blank.x < screen.right() - 16.0,
            "空白点应在消息行命中区内：blank={blank:?}"
        );
        assert!(
            !other_body.expand(8.0).contains(blank),
            "空白点应在正文气泡之外：body={other_body:?} blank={blank:?}"
        );
        run(
            vec![
                touch(egui::TouchPhase::Start, blank),
                egui::Event::PointerMoved(blank),
                press(blank),
            ],
            3.0,
            &mut fired,
        );
        for t in [3.1_f64, 3.4, 3.8, 4.0, 4.1] {
            run(
                vec![
                    touch(egui::TouchPhase::Move, blank),
                    egui::Event::PointerMoved(blank),
                ],
                t,
                &mut fired,
            );
        }
        assert!(
            fired.is_empty(),
            "长按消息非正文区域不应再弹消息菜单：{fired:?}"
        );
        run(
            vec![
                touch(egui::TouchPhase::End, blank),
                release(blank),
                egui::Event::PointerGone,
            ],
            4.2,
            &mut fired,
        );
        assert!(
            fired.is_empty(),
            "长按消息非正文区域松手后也不应弹菜单：{fired:?}"
        );
        // 轻点同一空白区域仍应弹出一次菜单。
        run(Vec::new(), 4.3, &mut fired);
        run(
            vec![
                touch(egui::TouchPhase::Start, blank),
                egui::Event::PointerMoved(blank),
                press(blank),
            ],
            4.4,
            &mut fired,
        );
        run(
            vec![
                touch(egui::TouchPhase::End, blank),
                release(blank),
                egui::Event::PointerGone,
            ],
            4.5,
            &mut fired,
        );
        assert_eq!(fired.len(), 1, "轻点消息非正文区域应弹一次菜单：{fired:?}");
        assert_eq!(fired[0].0, other.id);
    }
}

/// 会话列表右上角时间：今天显示 HH:MM，更早显示 昨天 / 周几 / 日期。
pub fn chat_time_text(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(ts);
    if day_index(ts) == day_index(now) {
        clock_text(ts)
    } else {
        day_label(ts)
    }
}
/// 消息编辑时间文案。
///
/// 三档：今天 → 「已编辑于 HH:MM」；昨天 → 「已编辑于 昨天 HH:MM」；
/// 更早 → 「已编辑于 M月D日 HH:MM」。三档分别用
/// `PmEditedTodayAt` / `PmEditedYesterdayAt` / `PmEditedDateTimeAt`。
///
/// 返回空字符串表示没有编辑时间可显示（未编辑 / 时间戳无效）。
pub fn edit_date_text(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(ts);
    let time = clock_text(ts);
    match day_index(now) - day_index(ts) {
        0 => crate::i18n::tr("PmEditedTodayAt", "已编辑于 {0}").replace("{0}", &time),
        1 => crate::i18n::tr("PmEditedYesterdayAt", "已编辑于 昨天 {0}").replace("{0}", &time),
        _ => {
            let day = day_index(ts);
            let (year, month, date) = civil_from_days(day);
            let (this_year, _, _) = civil_from_days(day_index(now));
            let date_text = if year == this_year {
                format!("{month}月{date}日")
            } else {
                format!("{year}年{month}月{date}日")
            };
            crate::i18n::tr("PmEditedDateTimeAt", "已编辑于 {0} {1}")
                .replace("{0}", &date_text)
                .replace("{1}", &time)
        }
    }
}
pub fn clock_text(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let secs = (ts + 8 * 3600).rem_euclid(86_400);
    format!("{:02}:{:02}", secs / 3600, (secs % 3600) / 60)
}

/// 时间戳 → 日期分组标签（今天 / 昨天 / 周几 / M月D日 / YYYY年M月D日）。
pub fn day_label(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(ts);
    let (today, day) = (day_index(now), day_index(ts));
    match today - day {
        0 => crate::i18n::tr("ShortToday", "今天"),
        1 => crate::i18n::tr("ShortYesterday", "昨天"),
        2..=6 => format!("周{}", WEEKDAYS[(day + 3).rem_euclid(7) as usize]),
        _ => {
            let (year, month, date) = civil_from_days(day);
            let (this_year, _, _) = civil_from_days(today);
            if year == this_year {
                format!("{}月{}日", month, date)
            } else {
                format!("{}年{}月{}日", year, month, date)
            }
        }
    }
}

const WEEKDAYS: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];

/// 时间戳 → 天序号（东八区自然日，用于日期分组比较）。
pub fn day_index(ts: i64) -> i64 {
    (ts + 8 * 3600).div_euclid(86_400)
}

/// 天序号 → (年, 月, 日)（Howard Hinnant 的 civil_from_days）。
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// 秒数 → m:ss。
pub fn duration_text(seconds: i32) -> String {
    let seconds = seconds.max(0);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// 字节数 → 人类可读（1.2 MB）。
pub fn file_size_text(bytes: i64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes.max(0) as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", value as i64, UNITS[unit])
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

/// 媒体占位块：还没接真实图片解码前统一用它画（圆角底 + 居中标签）。
/// 接入图片管线后各部件换掉调用即可，不影响布局。
pub fn placeholder_box(
    ui: &mut Ui,
    size: egui::Vec2,
    label: &str,
    accent: u8,
    clickable: bool,
) -> egui::Response {
    let sense = if clickable {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let tint = 0.08 + 0.03 * (accent % 5) as f32;
    let base = theme::blend(theme::card_bg(), theme::brand(), tint);
    let painter = ui.painter();
    painter.rect_filled(rect, egui::CornerRadius::same(10), base);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(12.0),
        theme::text_muted(),
    );
    response
}
