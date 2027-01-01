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
pub mod story;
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
use crate::ui::layout::frost;

/// 气泡最大宽度（max-w-[460px]）。
pub const BUBBLE_MAX: f32 = 460.0;
/// 普通气泡圆角默认值（设置 → 外观 → 聊天页面 → 消息气泡圆角，0..=24）。
pub(crate) const BUBBLE_RADIUS: u8 = 12;
/// 非对称圆角时分组末行 / 单条消息的尾部小圆角（入站左下、出站右下）。
pub(crate) const BUBBLE_TAIL_RADIUS: u8 = 4;
/// 官方 Android 非媒体气泡的尾巴参数（dp 当 pt）：椭圆半径 6.5 × 10，
/// 弧心在气泡侧缘外 6.5、底边上 11；弧从侧缘起扫 83°，底边起点距侧缘 5.4。
const BUBBLE_TAIL_RX: f32 = 6.5;
const BUBBLE_TAIL_RY: f32 = 10.0;
const BUBBLE_TAIL_ROOT_H: f32 = 11.0;
const BUBBLE_TAIL_BOTTOM_INSET: f32 = 5.4;
const BUBBLE_TAIL_SWEEP: f32 = 83.0;
/// 非对称圆角时连续消息之间的小圆角（分组首行底角 / 分组末行顶角 / 中间行上下角）。
pub(crate) const BUBBLE_JOIN_RADIUS: u8 = 6;
/// 本帧气泡圆角 / 对称开关在 egui 临时数据里的 key（与头像圆角同一套办法）。
const BUBBLE_RADIUS_ID: &str = "message_bubble_radius";
const BUBBLE_SYMMETRICAL_ID: &str = "message_bubble_symmetrical";
/// 本帧气泡在连续消息分组里的首 / 末状态（供 [`bubble_corner`] 选择四角）。
const BUBBLE_GROUP_START_ID: &str = "message_bubble_group_start";
const BUBBLE_GROUP_END_ID: &str = "message_bubble_group_end";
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
    /// 普通私聊 / 群组用 `ActionTTL*`。
    pub secret_chat: bool,
    /// `userFullInfo.set_chat_background`：对方是否允许别人给他设聊天背景。
    ///
    /// 拿不到 full info 时按 `true`。
    pub peer_set_chat_background: bool,
    /// 无论消息种类都画发送者名（近期操作页的原始消息卡片每张都显示发送者）。
    pub always_show_sender_name: bool,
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
            always_show_sender_name: false,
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

/// 记录本帧气泡在连续消息分组里的首 / 末状态。
fn set_bubble_group(ui: &Ui, group_start: bool, group_end: bool) {
    ui.ctx().data_mut(|d| {
        d.insert_temp(egui::Id::unique(BUBBLE_GROUP_START_ID), group_start);
        d.insert_temp(egui::Id::unique(BUBBLE_GROUP_END_ID), group_end);
    });
}

/// 本帧气泡是否位于分组首 / 末行（没有写入时按单条消息处理）。
fn bubble_group(ui: &Ui) -> (bool, bool) {
    let ctx = ui.ctx();
    let start = ctx
        .data(|d| d.get_temp::<bool>(egui::Id::unique(BUBBLE_GROUP_START_ID)))
        .unwrap_or(true);
    let end = ctx
        .data(|d| d.get_temp::<bool>(egui::Id::unique(BUBBLE_GROUP_END_ID)))
        .unwrap_or(true);
    (start, end)
}

/// 按发送方向、分组首尾与尾部位置计算气泡四角。
///
/// - 对称开关打开：四角同值；
/// - 非对称：入站消息只在左侧、出站消息只在右侧变化——分组首行不削上角，
///   分组末行收成尾部小圆角，中间行上下都收小；相邻消息之间小圆角为 6。
/// - 单条消息（首尾同一行）：朝向气泡外侧的底角为尾部小圆角（4），其余三角保持大圆角。
///
/// 与头像是否绘制无关：私聊 / 频道未署名也应有同样的气泡轮廓。
pub(crate) fn bubble_corners(
    radius: u8,
    symmetrical: bool,
    outgoing: bool,
    group_start: bool,
    group_end: bool,
) -> egui::CornerRadius {
    let r = radius.min(24);
    if symmetrical || r == 0 {
        return egui::CornerRadius::same(r);
    }
    let join = BUBBLE_JOIN_RADIUS.min(r);
    let tail = BUBBLE_TAIL_RADIUS.min(r);
    if outgoing {
        egui::CornerRadius {
            nw: r,
            ne: if group_start { r } else { join },
            sw: r,
            se: if group_end { tail } else { join },
        }
    } else {
        egui::CornerRadius {
            nw: if group_start { r } else { join },
            ne: r,
            sw: if group_end { tail } else { join },
            se: r,
        }
    }
}

/// 本帧气泡圆角：文本 / 媒体 / 相册三种气泡共用 [`bubble_corners`]。
pub(crate) fn bubble_corner(ui: &Ui, outgoing: bool) -> egui::CornerRadius {
    let (group_start, group_end) = bubble_group(ui);
    bubble_corners(
        bubble_radius(ui),
        bubble_symmetrical(ui),
        outgoing,
        group_start,
        group_end,
    )
}

/// 服务消息 / 未适配消息 / 待更新消息共用的居中提示行：无头像列、无气泡、
/// 由 [`centered_row`] 画服务消息同款 notice 底。
pub(crate) fn is_centered_message(msg: &MessageView) -> bool {
    msg.shape() == Shape::Centered || raw::is_unsupported_message(msg)
}

/// 入站消息气泡左下角向头像方向外凸的 Telegram 尾巴。
///
/// 入站贴左下（头像侧），出站镜像贴右下；`show` 为真且在非对称圆角模式下才画。
/// 形状照官方 Android 非媒体气泡的尾巴路径：从气泡侧缘画**一段**椭圆弧向外下
/// 弯出，弧在底边上方收住后斜接到底边起点，再沿平直底边接回气泡圆角。
/// 关键是单段弧；两段圆角在左侧拼接会形成朝左的尖点。
/// `stroke` 只描外轮廓（设置预览的气泡带 1pt 描边，聊天区传 `Stroke::NONE`）。
pub(crate) fn paint_bubble_tail(
    ui: &Ui,
    rect: egui::Rect,
    fill: egui::Color32,
    radius: u8,
    symmetrical: bool,
    outgoing: bool,
    show: bool,
    stroke: egui::Stroke,
) {
    if !show || symmetrical {
        return;
    }
    let corner = BUBBLE_TAIL_RADIUS.min(radius.min(24)) as f32;
    if corner <= 0.0 || rect.width() <= corner || rect.height() <= BUBBLE_TAIL_ROOT_H {
        return;
    }
    let side = if outgoing { 1.0 } else { -1.0 };
    let ppp = ui.ctx().pixels_per_point().max(0.1);
    // 左右气泡的亚像素相位不同会让镜像后的尾巴看起来一高一低、一边更尖；
    // 侧缘和底边对齐到物理像素网格后再做镜像，左右尾巴的光栅轮廓才一致。
    let snap = |value: f32| (value * ppp).round() / ppp;
    let edge = snap(if outgoing { rect.right() } else { rect.left() });
    // 路径填充的羽化边比 Frame 圆角矩形多探出半个物理像素；尾巴底边上收
    // 半像素，视觉上才真正与气泡底边齐平，不会在下方多出一行浅色像素。
    let bottom = snap(rect.bottom()) - 0.5 / ppp;
    let root_y = bottom - BUBBLE_TAIL_ROOT_H;
    // 底边接到气泡底部圆角的**内侧**端点（左侧 +corner、右侧 -corner）。
    let join = egui::pos2(edge - side * corner, bottom);

    // 单个椭圆弧：圆心在气泡侧缘之外，θ=0 是气泡侧缘上的起点，扫到 83° 时接近底边。
    let cx = edge + side * BUBBLE_TAIL_RX;
    let sweep = BUBBLE_TAIL_SWEEP.to_radians();
    let mut outline = vec![egui::pos2(edge, root_y)];
    outline.extend((1..=16).map(|i| {
        let theta = sweep * i as f32 / 16.0;
        egui::pos2(
            cx - side * BUBBLE_TAIL_RX * theta.cos(),
            root_y + BUBBLE_TAIL_RY * theta.sin(),
        )
    }));
    // 弧尾斜接到底边起点（官方路径的 close 段），再沿底边接到气泡圆角起点。
    outline.push(egui::pos2(edge + side * BUBBLE_TAIL_BOTTOM_INSET, bottom));
    outline.push(join);
    // epaint 对闭合 PathShape 会先统一绕向，再从首顶点做扇形三角化。尾巴沿弧线
    // 是凹多边形，只有气泡内侧的 join 能作为有效扇心；若从 root 起扇，出站路径
    // 会跨过凹弧多填 1–2px，而入站路径反转后恰好从 join 起扇，左右尾巴就不一致。
    // 因此填充路径固定以 join 为首点并保持顺时针，避免 epaint 再反转首点；描边仍
    // 按 root → 弧 → join 的外轮廓绘制。
    let mut fill_outline = Vec::with_capacity(outline.len());
    fill_outline.push(join);
    if outgoing {
        fill_outline.extend_from_slice(&outline[..outline.len() - 1]);
    } else {
        fill_outline.extend(outline[..outline.len() - 1].iter().rev().copied());
    }
    ui.painter().add(egui::Shape::Path(egui::epaint::PathShape {
        points: fill_outline,
        closed: true,
        fill,
        stroke: egui::Stroke::NONE.into(),
    }));
    if stroke != egui::Stroke::NONE {
        ui.painter().add(egui::Shape::line(outline, stroke));
    }
}

/// 按本帧分组状态给消息气泡补尾巴（普通 / 媒体 / 相册三种外壳共用）。
/// 分组末行画；频道消息每一条都画（没有头像列时也保留气泡方向）。
fn paint_message_tail(
    ui: &Ui,
    rect: egui::Rect,
    fill: egui::Color32,
    outgoing: bool,
    is_channel: bool,
) {
    let (_, group_end) = bubble_group(ui);
    paint_bubble_tail(
        ui,
        rect,
        fill,
        bubble_radius(ui),
        bubble_symmetrical(ui),
        outgoing,
        group_end || is_channel,
        egui::Stroke::NONE,
    );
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
    /// 点击未读 @ / 回应提示：把这条消息标为已读（TDLib `viewMessages(force_read=true)`）。
    MarkRead {
        message_id: i64,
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
    /// 点击已知支持即时预览的链接（预览卡 / 与预览同 URL 的正文链接）。
    OpenInstantView {
        url: String,
        title: String,
    },
    /// 右击或触控长按消息正文里的 URL / TextUrl 实体：App 在锚点旁打开
    /// 「打开 / 复制链接」菜单；菜单动作仍由 App 统一执行。
    LinkEntityMenu {
        url: String,
        anchor: egui::Rect,
    },
    /// 点击频道帖子底部评论条：进入该帖子的评论线程。
    OpenComments(i64),
    /// 移除该消息的译文（右键「显示原文」/ 译文块右上角关闭）
    RemoveTranslation(i64),
    /// 用 AI 校准该消息的机翻 / Telegram 译文（译文块 / 弹窗 / 右键菜单入口）
    CalibrateTranslation(i64),
    /// 点击摘要按钮 / 摘要头：首次请求、失败重试或在摘要与原文之间切换。
    Summary(i64),
    Retry(i64),
    PollVote {
        message_id: i64,
        option_ids: Vec<i32>,
    },
    /// 右键 / 长按单个投票选项：App 补齐 TDLib 权限后打开选项菜单。
    PollOptionMenu {
        message_id: i64,
        option_id: String,
        option_index: i32,
        position: egui::Pos2,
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
    row_with_gutter(ui, msg, nbrs, opts, 0.0);
}

/// 同一行，只在多选时为气泡让出勾选槽；日期 / 未读分隔仍按整行居中。
pub(super) fn row_with_gutter(
    ui: &mut Ui,
    msg: &MessageView,
    nbrs: Neighbors<'_>,
    opts: RowOpts,
    selection_gutter: f32,
) {
    set_avatar_radius(ui, opts.avatar_radius);
    set_metrics(ui, opts.metrics);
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
    let centered = is_centered_message(msg);
    set_bubble_group(ui, group_start, group_end);
    // 日期分隔：跨天时插一条居中的日期标签（天分组；首条消息前没有分隔条）
    if nbrs
        .prev
        .is_some_and(|p| day_index(p.date) != day_index(msg.date))
    {
        day_separator(ui, msg.date);
    }
    // 非组末 mb-0.5 = 2、组末 mb-2 = 8（由下一行开头补）。
    ui.add_space(if centered {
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
    let selection_gutter = if centered {
        0.0
    } else {
        selection_gutter.max(0.0)
    };
    let bubble_area_width = (ui.available_width() - selection_gutter).max(1.0);
    let mut bubble_max = (bubble_area_width * 0.7).min(BUBBLE_MAX).max(120.0);
    if summarizable {
        bubble_max = (bubble_max - summary::SLOT).max(120.0);
    }
    if centered {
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
        let draw_bubble = |ui: &mut Ui| {
            let layout = measured_bubble(ui, bubble_max, cache_key, true, content, |ui, width| {
                bubble_block(ui, msg, width, None, opts.comments_allowed, opts)
            });
            motion::note_bubble_rect(ui.ctx(), msg.id, layout.row);
            if summarizable {
                summary::outside_button(ui, msg, layout.row);
            }
        };
        if selection_gutter > 0.0 {
            let width = (ui.available_width() - selection_gutter).max(1.0);
            ui.allocate_ui_with_layout(
                egui::vec2(width, 0.0),
                Layout::top_down(Align::Min),
                |ui| draw_bubble(ui),
            );
        } else {
            draw_bubble(ui);
        }
    } else {
        ui.horizontal_top(|ui| {
            // 头像列与气泡之间的间距只用显式的 8pt：egui 默认还会在
            // 两个子控件之间插 8pt 的 item_spacing.x，不归零就变成 16pt，气泡整列右移。
            ui.spacing_mut().item_spacing.x = 0.0;
            if selection_gutter > 0.0 {
                ui.add_space(selection_gutter);
            }
            // `shouldReserveAvatarColumn`：私聊没有头像列（`show_avatar_column`）
            // 频道贴文只在开启署名时画头像。
            let show_avatar =
                opts.show_avatar_column && (!msg.channel_post || opts.show_sender_avatar);
            // 先占位，画完气泡再贴到气泡底对齐。
            let slot = show_avatar.then(|| {
                let (slot, _) =
                    ui.allocate_exact_size(egui::vec2(AVATAR, AVATAR), egui::Sense::hover());
                ui.add_space(AVATAR_GAP);
                slot
            });
            let cache_key = bubble_cache_key(ui, msg, opts, group_start);
            let layout =
                measured_bubble(ui, bubble_max, cache_key, false, Align::Min, |ui, width| {
                    let sender_name = sender_header(msg, opts, group_start);
                    bubble_block(ui, msg, width, sender_name, opts.comments_allowed, opts)
                });
            motion::note_bubble_rect(ui.ctx(), msg.id, layout.row);
            if summarizable {
                summary::outside_button(ui, msg, layout.row);
            }
            if let Some(slot) = slot {
                // 头像贴气泡底：内联键盘排在气泡下方，行高仍包含它，但头像只
                // 对齐气泡本体（消息气泡底边，不含键盘）。
                let bottom = layout.body.bottom();
                let avatar_rect = egui::Rect::from_min_size(
                    egui::pos2(slot.left(), (bottom - AVATAR).max(slot.top())),
                    egui::Vec2::splat(AVATAR),
                );
                let avatar_response = ui.interact(
                    avatar_rect,
                    ui.scope_id().with(("message-avatar", msg.id)),
                    egui::Sense::click(),
                );
                crate::ui::components::touch::note_hit_target(
                    ui.ctx(),
                    avatar_response.id,
                    avatar_response.interact_rect,
                    ui.layer_id(),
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
                    } else if ui
                        .input(|input| {
                            input
                                .pointer
                                .secondary_clicked()
                                .then(|| input.pointer.interact_pos())
                                .flatten()
                        })
                        .is_some_and(|pos| {
                            avatar_rect.expand(2.0).contains(pos)
                                && crate::ui::components::touch::raw_pointer_available(
                                    ui.ctx(),
                                    pos,
                                    avatar_response.id,
                                    avatar_response.id,
                                    ui.layer_id(),
                                )
                        })
                        && msg.sender_id != 0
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
struct MeasuredBubble {
    /// 整行内容矩形（含气泡下方的内联键盘），用于推进布局和既有动效 / 按钮锚点。
    row: egui::Rect,
    /// 气泡本体矩形（不含气泡外的键盘），供头像贴底对齐。
    body: egui::Rect,
}

fn measured_bubble(
    ui: &mut Ui,
    max_width: f32,
    cache_key: u64,
    align_right: bool,
    // 气泡内容在列内的水平对齐：出站带内联键盘的消息用 `Align::Max`，
    // 让「气泡窄、键盘宽」时气泡仍然贴右（列容器）。
    content_align: Align,
    mut add: impl FnMut(&mut Ui, f32) -> egui::Rect,
) -> MeasuredBubble {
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
                let _ = add(&mut probe, max_width);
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
    let (used, bubble) = {
        let mut real = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("msg-bubble", cache_key))
                .max_rect(rect)
                .layout(Layout::top_down(content_align)),
        );
        let bubble = add(&mut real, width);
        (real.min_rect(), bubble)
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
    MeasuredBubble {
        row: used,
        body: bubble,
    }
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
    // 文件说明不在 `plain_text()`（它取文件名）；媒体 / 文件 caption 都会影响
    // 相册气泡宽度与高度，统一按编辑正文口径进签名。
    msg.content.edit_text().hash(&mut hasher);
    msg.date.hash(&mut hasher);
    msg.outgoing.hash(&mut hasher);
    msg.ephemeral.hash(&mut hasher);
    msg.ephemeral_receiver_label.hash(&mut hasher);
    msg.sender_chat.hash(&mut hasher);
    msg.channel_post.hash(&mut hasher);
    msg.album_id.hash(&mut hasher);
    msg.reactions.len().hash(&mut hasher);
    msg.reactions_are_tags.hash(&mut hasher);
    msg.contains_unread_mention.hash(&mut hasher);
    msg.unread_reactions.len().hash(&mut hasher);
    for reaction in &msg.unread_reactions {
        reaction.emoji.hash(&mut hasher);
        reaction.custom_emoji_id.hash(&mut hasher);
        reaction.paid.hash(&mut hasher);
        reaction.count.hash(&mut hasher);
    }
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
    // 发送者名及其 via / guest bot 后缀会改名称行宽度。
    msg.sender.hash(&mut hasher);
    msg.via_bot_username.hash(&mut hasher);
    msg.guest_bot_caller_id.hash(&mut hasher);
    msg.guest_bot_caller.hash(&mut hasher);
    msg.guest_bot_sender.hash(&mut hasher);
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

/// 绘制整段消息列表：自动把连续的相册消息聚成一组交给 media::draw_album_in_bubble。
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
    crate::ui::components::touch::note_hit_target(
        ctx,
        response.id,
        response.interact_rect,
        response.layer_id,
    );
    // 这次点击已经由正文里的可跳转实体消费（右击 / 长按链接弹实体菜单，
    // 右击 @用户名 / 日期执行原动作）：不能再弹消息右键菜单。
    if text::entity_consumed_click(ctx) || poll::consumed_option_menu(ctx) {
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
                && crate::ui::components::touch::layer_owns_point(ctx, pos, response.layer_id)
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
    let pos = secondary_click_pos(ui, rect)?;
    if !crate::ui::components::touch::surface_owns_pointer(ctx, pos, response.id, response.layer_id)
    {
        return None;
    }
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
        album_row(ui, &album, prev, opts, 0.0);
        let album_item_rects: Vec<(i64, egui::Rect)> = album
            .iter()
            .filter_map(|member| {
                media::take_album_item_rect(ui.ctx(), member.id).map(|rect| (member.id, rect))
            })
            .collect();
        let album_caption_rects: Vec<(i64, egui::Rect)> = album
            .iter()
            .filter_map(|member| {
                media::take_album_caption_rect(ui.ctx(), member.id).map(|rect| (member.id, rect))
            })
            .collect();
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
                let context_id = media::resolve_album_context_target(
                    msg.id,
                    &album_caption_rects,
                    &album_item_rects,
                    pos,
                );
                // 同单条消息：右击头像让给资料小卡片。
                let on_avatar = avatar_swallows_context(ui.ctx(), msg.id, pos);
                let on_text = text_selection::swallows_touch_context(ui.ctx(), context_id, pos);
                if !on_avatar && !on_text {
                    callback(context_id, rect, pos);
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
fn album_row(
    ui: &mut Ui,
    album: &[&MessageView],
    prev: Option<&MessageView>,
    opts: RowOpts,
    selection_gutter: f32,
) {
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
    set_bubble_style(ui, opts.bubble_radius, opts.bubble_symmetrical);
    // 相册永远独立成组：单条相册气泡使用单条消息的尾部圆角。
    set_bubble_group(ui, true, true);
    if prev.map(|p| day_index(p.date)) != Some(day_index(first.date)) {
        day_separator(ui, first.date);
    }
    // 相册行固定 mb-2 = 8。
    ui.add_space(8.0);
    let selection_gutter = selection_gutter.max(0.0);
    // 相册说明可能由组内任意成员承载（不是首条）：整组每个成员的内容 / caption
    // 都参与气泡宽度缓存签名，编辑非首条说明时宽度探针才会重新量。
    let mut album_key = 0u64;
    for member in album {
        album_key = album_key
            .wrapping_mul(31)
            .wrapping_add(align_cache_key(member));
    }
    let album_key = album_key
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
        let draw_bubble = |ui: &mut Ui| {
            let layout = measured_bubble(ui, BUBBLE_MAX, album_key, true, content, |ui, width| {
                album_bubble_block(ui, album, width, None, opts)
            });
            motion::note_bubble_rect(ui.ctx(), first.id, layout.row);
        };
        if selection_gutter > 0.0 {
            let width = (ui.available_width() - selection_gutter).max(1.0);
            ui.allocate_ui_with_layout(
                egui::vec2(width, 0.0),
                Layout::top_down(Align::Min),
                |ui| draw_bubble(ui),
            );
        } else {
            draw_bubble(ui);
        }
    } else {
        ui.horizontal_top(|ui| {
            // 同 `row`：头像列与气泡之间只留显式 8pt。
            ui.spacing_mut().item_spacing.x = 0.0;
            if selection_gutter > 0.0 {
                ui.add_space(selection_gutter);
            }
            let show_avatar =
                opts.show_avatar_column && (!first.channel_post || opts.show_sender_avatar);
            // 与 `row` 同一条几何：先占住 36pt 头像列，画完气泡再把头像贴到气泡底
            // 头像贴气泡底。相册组的头像挂在组内最下面那条上。
            let slot = show_avatar.then(|| {
                let (slot, _) =
                    ui.allocate_exact_size(egui::vec2(AVATAR, AVATAR), egui::Sense::hover());
                ui.add_space(AVATAR_GAP);
                slot
            });
            let name = sender_header(first, opts, group_start);
            let layout =
                measured_bubble(ui, BUBBLE_MAX, album_key, false, Align::Min, |ui, width| {
                    album_bubble_block(ui, album, width, name, opts)
                });
            motion::note_bubble_rect(ui.ctx(), first.id, layout.row);
            if let Some(slot) = slot {
                // 同 `row`：头像贴相册气泡底，键盘向下排开不参与头像对齐。
                let bottom = layout.body.bottom();
                let avatar_rect = egui::Rect::from_min_size(
                    egui::pos2(slot.left(), (bottom - AVATAR).max(slot.top())),
                    egui::Vec2::splat(AVATAR),
                );
                let avatar_response = ui.interact(
                    avatar_rect,
                    ui.scope_id().with(("message-avatar", first.id)),
                    egui::Sense::click(),
                );
                crate::ui::components::touch::note_hit_target(
                    ui.ctx(),
                    avatar_response.id,
                    avatar_response.interact_rect,
                    ui.layer_id(),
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
                } else if ui
                    .input(|input| {
                        input
                            .pointer
                            .secondary_clicked()
                            .then(|| input.pointer.interact_pos())
                            .flatten()
                    })
                    .is_some_and(|pos| {
                        avatar_rect.expand(2.0).contains(pos)
                            && crate::ui::components::touch::raw_pointer_available(
                                ui.ctx(),
                                pos,
                                avatar_response.id,
                                avatar_response.id,
                                ui.layer_id(),
                            )
                    })
                    && first.sender_id != 0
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
    paint_message_tail(
        ui,
        rect,
        fill,
        first.outgoing,
        opts.channel_chat || first.channel_post,
    );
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
        if reactions::has_activity(first) {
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
        Shape::Media => media_bubble_block(ui, msg, max, sender_name, comments_allowed, opts),
        Shape::FullWidth | Shape::Standalone => {
            if msg.ephemeral {
                ephemeral_hint(ui, msg);
                ui.add_space(4.0);
            }
            content_column(ui, max, msg, comments_allowed, None, false, opts);
            draw_inline_translation(ui, msg.id);
            let bubble = ui.min_rect();
            inline_keyboard(ui, msg);
            bubble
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
                        if msg.ephemeral {
                            if rich {
                                indented(ui, rich::PAD_X, |ui| ephemeral_hint(ui, msg));
                            } else {
                                ephemeral_hint(ui, msg);
                            }
                            ui.add_space(4.0);
                        }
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
            paint_message_tail(
                ui,
                rect,
                fill,
                msg.outgoing,
                opts.channel_chat || msg.channel_post,
            );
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
    match crate::ui::pages::message::translation::draw_inline(ui, message_id, &text, &label) {
        crate::ui::pages::message::translation::InlineTranslationAction::None => {}
        crate::ui::pages::message::translation::InlineTranslationAction::Close => {
            emit_message_event(ui.ctx(), MessageUiEvent::RemoveTranslation(message_id));
        }
        crate::ui::pages::message::translation::InlineTranslationAction::Calibrate => {
            emit_message_event(ui.ctx(), MessageUiEvent::CalibrateTranslation(message_id));
        }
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
    paint_message_tail(
        ui,
        rect,
        fill,
        msg.outgoing,
        opts.channel_chat || msg.channel_post,
    );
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
        // 胶囊：圆角随高度取满。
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
    let has_header =
        sender_name.is_some() || msg.reply_to.is_some() || msg.forward.is_some() || msg.ephemeral;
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
        let has_header = sender_name.is_some()
            || msg.reply_to.is_some()
            || msg.forward.is_some()
            || msg.ephemeral;
        if has_header {
            // 外框已经留 2pt；头信息再补 4pt，合计保持普通气泡的 6pt。
            ui.add_space(4.0);
        }
        if msg.ephemeral {
            indented(ui, text_pad, |ui| ephemeral_hint(ui, msg));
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
        if !msg.ephemeral && reactions::has_activity(msg) {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SenderLabelAction {
    Sender,
    ViaBot,
}

/// 发送者名称行的分段排版与点击区间。
struct SenderLabelSpec {
    job: egui::text::LayoutJob,
    sender_chars: usize,
    via_start_chars: Option<usize>,
    via_username: Option<String>,
}

impl SenderLabelSpec {
    fn for_message(msg: &MessageView, name: &str) -> Self {
        let accent = theme::peer_accent_color(Some(msg.accent));
        let link = theme::link();
        let bold = theme::bold_font(12.0);
        let regular = egui::FontId::proportional(12.0);
        let mut job = egui::text::LayoutJob::default();

        if guest_bot_active(msg) {
            let sender = if name.trim().is_empty() {
                msg.guest_bot_sender
                    .as_deref()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| msg.sender.trim())
            } else {
                name.trim()
            };
            if !sender.is_empty() {
                job.append(
                    sender,
                    0.0,
                    egui::TextFormat {
                        font_id: bold,
                        color: link,
                        ..Default::default()
                    },
                );
            }
            let sender_chars = sender.chars().count();
            let caller = msg
                .guest_bot_caller
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty());
            if let Some(caller) = caller {
                let connector = crate::i18n::tr("GuestBotFor", "for");
                let connector = connector.trim();
                let gap = if sender.is_empty() { "" } else { " " };
                let suffix = if connector.is_empty() {
                    format!("{gap}{caller}")
                } else {
                    format!("{gap}{connector} {caller}")
                };
                job.append(
                    &suffix,
                    0.0,
                    egui::TextFormat {
                        font_id: regular,
                        color: link,
                        ..Default::default()
                    },
                );
            }
            return Self {
                job,
                sender_chars,
                via_start_chars: None,
                via_username: None,
            };
        }

        let sender = name.trim();
        let mut sender_chars = 0;
        if !sender.is_empty() {
            job.append(
                sender,
                0.0,
                egui::TextFormat {
                    font_id: bold.clone(),
                    color: accent,
                    ..Default::default()
                },
            );
            sender_chars = sender.chars().count();
        }

        let Some(username) = via_bot_handle(msg) else {
            return Self {
                job,
                sender_chars,
                via_start_chars: None,
                via_username: None,
            };
        };
        let via_start_chars = if sender_chars == 0 {
            Some(0)
        } else {
            Some(sender_chars)
        };
        let connector = crate::i18n::tr("ViaBot", "via");
        let connector = connector.trim();
        if sender_chars > 0 {
            if connector.is_empty() {
                job.append(
                    " ",
                    0.0,
                    egui::TextFormat {
                        font_id: regular.clone(),
                        color: link,
                        ..Default::default()
                    },
                );
            } else {
                job.append(
                    &format!(" {connector} "),
                    0.0,
                    egui::TextFormat {
                        font_id: regular,
                        color: link,
                        ..Default::default()
                    },
                );
            }
        } else if !connector.is_empty() {
            job.append(
                &format!("{connector} "),
                0.0,
                egui::TextFormat {
                    font_id: regular,
                    color: link,
                    ..Default::default()
                },
            );
        }
        job.append(
            &format!("@{username}"),
            0.0,
            egui::TextFormat {
                font_id: bold,
                color: link,
                ..Default::default()
            },
        );
        Self {
            job,
            sender_chars,
            via_start_chars,
            via_username: Some(username.to_owned()),
        }
    }

    fn layout(&self, ui: &Ui, max_width: f32) -> std::sync::Arc<egui::Galley> {
        let mut job = self.job.clone();
        job.wrap.max_width = max_width.max(1.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        job.wrap.overflow_character = Some('…');
        ui.painter().layout_job(job)
    }

    fn action_at(&self, galley: &egui::Galley, pos: egui::Vec2) -> SenderLabelAction {
        let cursor = galley.cursor_from_pos(pos).index.0;
        if self
            .via_start_chars
            .is_some_and(|via_start| cursor >= via_start)
        {
            SenderLabelAction::ViaBot
        } else {
            SenderLabelAction::Sender
        }
    }

    fn default_action(&self) -> SenderLabelAction {
        if self.sender_chars == 0 && self.via_start_chars.is_some() {
            SenderLabelAction::ViaBot
        } else {
            SenderLabelAction::Sender
        }
    }

    fn clickable(&self, msg: &MessageView) -> bool {
        self.via_username.is_some() || msg.sender_id != 0
    }
}

fn activate_sender_label(
    ui: &Ui,
    msg: &MessageView,
    spec: &SenderLabelSpec,
    galley: &egui::Galley,
    response: &egui::Response,
    origin: egui::Pos2,
) {
    if !response.clicked() {
        return;
    }
    let action = ui
        .input(|input| input.pointer.interact_pos())
        .map(|pos| spec.action_at(galley, pos - origin))
        .unwrap_or_else(|| spec.default_action());
    match action {
        SenderLabelAction::Sender => {
            if msg.sender_id != 0 {
                emit_message_event(
                    ui.ctx(),
                    MessageUiEvent::SenderProfile {
                        sender_id: msg.sender_id,
                    },
                );
            }
        }
        SenderLabelAction::ViaBot => {
            if msg.via_bot_user_id > 0 {
                emit_message_event(
                    ui.ctx(),
                    MessageUiEvent::SenderProfile {
                        sender_id: msg.via_bot_user_id,
                    },
                );
            } else if let Some(username) = spec.via_username.as_deref() {
                emit_message_event(ui.ctx(), MessageUiEvent::OpenLink(format!("@{username}")));
            }
        }
    }
}

/// 气泡内发送者名：普通名称用发送者色，via 后缀用链接色，成员标签挂在同行右端。
fn draw_sender_name(ui: &mut Ui, msg: &MessageView, name: &str) {
    let spec = SenderLabelSpec::for_message(msg, name);
    if spec.job.text.is_empty() {
        return;
    }
    let sense = if spec.clickable(msg) {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };

    let Some(tag) = msg
        .member_tag
        .as_ref()
        .filter(|tag| !tag.text.trim().is_empty())
    else {
        let available = ui.available_width();
        let max_width = if available.is_finite() {
            available.max(1.0)
        } else {
            f32::INFINITY
        };
        let galley = spec.layout(ui, max_width);
        let (rect, response) = ui.allocate_exact_size(galley.size(), sense);
        ui.painter()
            .galley(rect.min, galley.clone(), theme::text_primary());
        activate_sender_label(ui, msg, &spec, &galley, &response, rect.min);
        ui.add_space(1.0);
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
    let natural_name = spec.layout(ui, f32::INFINITY).size().x;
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
    let galley = spec.layout(ui, name_w);
    let label_w = galley.size().x.min(name_w);
    let label_origin = egui::pos2(row.left(), row.center().y - galley.size().y * 0.5);
    let label_rect = egui::Rect::from_min_size(
        egui::pos2(row.left(), label_origin.y),
        egui::vec2(label_w, galley.size().y),
    );
    let response = ui.interact(
        label_rect,
        ui.make_persistent_id(("msg-sender-name", msg.id)),
        sense,
    );
    ui.painter()
        .galley(label_origin, galley.clone(), theme::text_primary());
    activate_sender_label(ui, msg, &spec, &galley, &response, label_origin);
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
        crate::i18n::tr_plural("Comments", "{0} Comments", i64::from(count))
    } else if count < 0 {
        crate::i18n::tr("Comment", "Comment")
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
    if is_centered_message(msg) || msg.shape() == Shape::Standalone {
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
    crate::ui::components::telegram_symbols::paint_symbol(
        ui,
        crate::ui::components::telegram_symbols::Symbol::Comments,
        icon_rect,
        icon_color,
    );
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

/// 仅你可见消息的顶部提示胶囊（对齐官方安卓：眼睛划掉图标 + 可见范围文案）。
fn ephemeral_hint(ui: &mut Ui, msg: &MessageView) {
    if !msg.ephemeral {
        return;
    }
    let text = if msg.outgoing {
        msg.ephemeral_receiver_label
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(|label| crate::i18n::tr_key_fmt("EphemeralMessageVisibleToOther", &[("0", label)]))
            .unwrap_or_else(|| {
                crate::i18n::tr("EphemeralMessageVisibleToYou", "Only visible to you")
            })
    } else {
        crate::i18n::tr("EphemeralMessageVisibleToYou", "Only visible to you")
    };
    let color = theme::brand();
    let icon = 14.0;
    let gap = 4.0;
    let pad_x = 6.0;
    let height = 20.0;
    let max_text_w = (ui.available_width() - icon - gap - pad_x * 2.0).max(36.0);
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = max_text_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    job.append(
        &text,
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::proportional(11.0),
            color,
            valign: egui::Align::Center,
            ..Default::default()
        },
    );
    let galley = ui.painter().layout_job(job);
    let width = (galley.size().x + icon + gap + pad_x * 2.0)
        .min(ui.available_width())
        .max(icon + gap + pad_x * 2.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    // 官方安卓是在气泡底色上叠品牌色 12% 透明（chat_ephemeralPaint alpha * 0.12），
    // 不是混页面底的不透明浅底：自己绿气泡上也只轻微染色。
    let [r, g, b, _] = theme::brand().to_srgba_unmultiplied();
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(8),
        egui::Color32::from_rgba_unmultiplied(r, g, b, 31),
    );
    let icon_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + pad_x, rect.center().y - icon * 0.5),
        egui::Vec2::splat(icon),
    );
    icons::paint(ui, Icon::EyeOff, icon_rect, color);
    ui.painter().galley(
        egui::pos2(
            rect.left() + pad_x + icon + gap,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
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
        // 贴纸（含动画贴纸）用胶囊把状态叠在贴纸内部右下角。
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
        if !msg.ephemeral && reactions::has_activity(msg) {
            if rich {
                // 富文本气泡本身没有水平内边距（媒体块出血），回应条是普通内容行，
                // 和块级文本一样内缩 [rich::PAD_X]，否则药丸会压在气泡圆角上。
                indented(ui, rich::PAD_X, |ui| {
                    reactions_row = reactions_bar(ui, msg);
                });
            } else {
                reactions_row = reactions_bar(ui, msg);
            }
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
        if rich {
            // 评论条也是气泡里的普通内容行：富文本气泡没有水平内边距，同样内缩。
            indented(ui, rich::PAD_X, |ui| {
                comments_bar(ui, msg, comments_allowed)
            });
        } else {
            comments_bar(ui, msg, comments_allowed);
        }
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
            // 普通服务消息（含未适配 / 待更新提示）是圆角磨砂胶囊（px-3 py-1）。
            service_notice_pill(ui, |ui| draw_all(ui, msg, opts));
        }
        // 服务消息的回应：模板第 1 行的 `ReactionsPanel`
        // （居中、宽度上限 432、与胶囊间隔 4）。回应画在胶囊**外面**，所以背后的底色
        // 是内容区底色；壁纸背景下标签孔洞会有色差，这个限制记录在 docs/changes。
        reactions::bar_centered(ui, msg, theme::detail_bg());
    });
}

/// 普通服务消息的居中磨砂胶囊：白色文案压在真实背景模糊 + 黑色底膜上。
///
/// 背景先占一个 `Shape::Noop` 槽位，等内容量完胶囊矩形后替换成 Frost 回调；
/// 回调若在内容之后提交，会把本胶囊的文字也抓进模糊里。
fn service_notice_pill(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    let backdrop = ui.painter().add(egui::Shape::Noop);
    let response = egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(12, 4))
        .show(ui, add_contents);
    let rect = response.response.rect;
    let tint = theme::service_notice_tint();
    let radius = rect.height() * 0.5;
    let frosted = ui
        .ctx()
        .data(|data| data.get_temp::<frost::Frost>(frost::handle_id()))
        .filter(|frost| frost.available())
        .and_then(|frost| {
            let mut pass = frost::BackdropPass::new(rect, radius, 16.0);
            pass.tint = tint;
            frost.frost_passes_shape(ui, &[pass])
        });
    let shape = frosted.unwrap_or_else(|| {
        egui::Shape::Rect(egui::epaint::RectShape::new(
            rect,
            egui::CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8),
            tint,
            egui::Stroke::NONE,
            egui::StrokeKind::Inside,
        ))
    });
    ui.painter().set(backdrop, shape);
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
        crate::i18n::tr("Loading", "Loading")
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
        crate::ui::components::telegram_symbols::paint_symbol(
            ui,
            crate::ui::components::telegram_symbols::Symbol::QuoteClose,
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
    // 转发头两行：第一行只写「转发自」，第二行小头像 + 来源名；
    // 来源频道 / 匿名管理员署名跟在名称后的括号里。
    ui.label(
        RichText::new(crate::i18n::tr("ForwardedFrom", "ForwardedFrom"))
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
        ui.add(
            egui::Label::new(
                RichText::new(label)
                    .font(theme::bold_font(12.0))
                    .color(color),
            )
            .truncate(),
        );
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
            meta.push_str(&format!(
                " {}",
                crate::i18n::tr("EditedMessage", "EditedMessage")
            ));
        }
        if let Some(signature) = footer_signature(msg, opts) {
            meta.push_str(" · ");
            meta.push_str(signature);
        }
        let font = egui::FontId::proportional(11.0);
        let time = ui.painter().layout_no_wrap(meta, font.clone(), color);
        let views = (!msg.ephemeral && msg.views > 0).then(|| {
            ui.painter()
                .layout_no_wrap(msg.views.to_string(), font, color)
        });
        let mut width = time.size().x;
        if let Some(galley) = &views {
            width += STATUS_GAP + galley.size().x + STATUS_GAP + STATUS_EYE_W;
        }
        if shows_status_tick(msg) {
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
        if shows_status_tick(msg) {
            x += STATUS_GAP;
            self.paint_tick(ui, msg, egui::pos2(x + 7.0, center_y));
        }
    }

    /// 发送状态图标（定时 / 转圈 / 失败可重试 / 已发送对勾）。
    fn paint_tick(&self, ui: &mut Ui, msg: &MessageView, center: egui::Pos2) {
        if msg.ephemeral && matches!(msg.sending, SendingState::Sent) {
            return;
        }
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

/// ephemeral 消息不显示已发送 / 已读对勾；仅发送中 / 失败仍要保留状态反馈。
fn shows_status_tick(msg: &MessageView) -> bool {
    msg.outgoing && (!msg.ephemeral || !matches!(msg.sending, SendingState::Sent))
}

/// 右下角时间区是否附带署名（与名称行的去重口径）。
///
/// - 转发来源的署名已经显示在转发头第二行 `名称 (署名)`，时间区不再重复；
/// - 频道贴文开启身份显示（`supergroup.show_message_sender`）时，发送者身份
///   已在名称行 / 转发头显示，右下角时间区不再重复名称或署名。
///
/// 群组里以频道身份发送（关联频道同步到讨论群、匿名管理员）的署名只在这里
/// 显示一次：右上角成员标签槽只留角色标签，不再放署名。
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
    // 未适配 / 待更新消息像服务消息一样自成一组、不占头像列。
    if is_centered_message(msg) {
        return true;
    }
    let Some(prev) = prev else {
        return true;
    };
    if is_centered_message(prev) {
        return true;
    }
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
    // 同一发送者的不同内容类型独立成组，避免带说明图片与文本互相吞掉名称行。
    if prev.content.kind() != msg.content.kind() {
        return true;
    }
    if msg.date - prev.date > GROUP_GAP_SECS {
        return true;
    }
    if prev.shape() != msg.shape() {
        return true;
    }
    false
}

/// 是否分组末行（决定把头像画在哪一条上）。
///
/// 与 [`is_group_start`] 完全镜像：头像只在分组最后一条、贴着那一条的气泡底画出来
/// （`showAvatar: isLast`）。连续同一个人
/// 发多条时，名字在分组顶部、头像在分组底部，中间的条目只占头像列不画像素。
pub fn is_group_end(msg: &MessageView, next: Option<&MessageView>, break_after: bool) -> bool {
    // 与 `is_group_start` 同一条规则：提示卡片不并入相邻消息组。
    if is_centered_message(msg) {
        return true;
    }
    let Some(next) = next else {
        return true;
    };
    if is_centered_message(next) {
        return true;
    }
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
    if next.content.kind() != msg.content.kind() {
        return true;
    }
    if next.date - msg.date > GROUP_GAP_SECS {
        return true;
    }
    if next.shape() != msg.shape() {
        return true;
    }
    false
}

fn guest_bot_active(msg: &MessageView) -> bool {
    msg.guest_bot_caller_id != 0 || msg.guest_bot_caller.is_some()
}

fn is_music_message(msg: &MessageView) -> bool {
    matches!(&msg.content, MessageContent::File(file) if file.audio)
}

fn via_bot_handle(msg: &MessageView) -> Option<&str> {
    if msg.forward.is_some() && !is_music_message(msg) {
        return None;
    }
    let username = msg.via_bot_username.as_deref()?.trim();
    let username = username.trim_start_matches('@');
    (!username.is_empty()).then_some(username)
}

/// 普通发送者名是否显示：文本类消息按会话规则显示；媒体消息在超级群里只有
/// 以频道 / 群组身份发送时才显示，广播频道只显示文本贴文的作者或频道名。
fn shows_author_name(msg: &MessageView, opts: RowOpts) -> bool {
    if msg.outgoing {
        return false;
    }
    if !opts.show_sender_name {
        return false;
    }
    if opts.always_show_sender_name {
        return true;
    }
    let text_like = matches!(
        &msg.content,
        MessageContent::Text(_) | MessageContent::Rich(_)
    );
    if opts.channel_chat {
        return opts.show_sender_name && msg.channel_post && text_like;
    }
    text_like || (msg.sender_chat && opts.supergroup_chat)
}

/// 当前行名称区域的作者名参数。
///
/// `None` = 不显示名称行；`Some("")` = 只显示 via bot 后缀；`Some(name)` = 显示作者名，
/// 若同时有 via bot 则在名称后追加链接色后缀。guest bot 优先于 via bot。
///
/// 作者名只在分组首行显示；via bot / guest bot 本身强制保留名称行，所以同一分组的
/// 后续消息仍会显示仅 via 或 guest 的身份行。
fn sender_header<'a>(msg: &'a MessageView, opts: RowOpts, group_start: bool) -> Option<&'a str> {
    if matches!(msg.shape(), Shape::Standalone | Shape::FullWidth) {
        return None;
    }
    if guest_bot_active(msg) {
        let short = msg
            .guest_bot_sender
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| msg.sender.trim());
        return Some(short);
    }
    if group_start && shows_author_name(msg, opts) && !msg.sender.trim().is_empty() {
        return Some(msg.sender.as_str());
    }
    via_bot_handle(msg).is_some().then_some("")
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
pub(crate) fn day_separator(ui: &mut Ui, date: i64) {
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
        0 => crate::i18n::tr("ShortToday", "SearchTipToday"),
        1 => crate::i18n::tr("ShortYesterday", "ShortYesterday"),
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

const WEEKDAYS: [&str; 7] = ["DateDay", "一", "二", "三", "四", "五", "六"];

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
