//! 消息区页头。
//!
//! h-16 容器里放一条 rounded-full 玻璃胶囊（px-3 + bg-white/70 +
//! border-gray-200/50 + shadow-lg）：左侧 40px 头像 + 标题/副标题两行，右侧按
//! 通话、搜索、更多排几个 w-9 圆形按钮，最底部一条 border-b 通栏分隔线。
//!
//! 这里按同一套尺寸手绘（Tailwind px 当 pt），颜色全部取自 `crate::theme`。
//! 本模块只负责「画 + 报告点了哪个动作」，不跳转、不改状态：
//! 接线方（app.rs 的 `message_view_body`）按返回的 `HeaderAction` 分支。

use eframe::egui::{self, Align, Color32, Layout, Rect, RichText, Sense, Stroke, Ui, Vec2};

use crate::store::models::ChatKind;
use crate::theme;
use crate::ui::components::connection_status;
use crate::ui::components::icons::{self, Icon};

/// 页头信息（接线方从 `ChatItem` 拼好传进来）。
pub struct HeaderInfo<'a> {
    pub title: &'a str,
    /// 副标题：在线 / 3 位成员 / 上次在线 2 小时前
    pub subtitle: &'a str,
    /// 连接异常时的状态文案（None = 已连接）：替代副标题并补三点动画
    /// （ChatDetail/ 的 showConnectionStatus 分支）。
    pub connection: Option<&'a str>,
    pub accent: u8,
    pub online: bool,
    /// 私聊对方已注销 / 空账户（TDLib `userTypeDeleted` / `userTypeUnknown`）：
    /// 头像槽画归档灰幽灵图标（给 Avatar 传 deletedAccount）。
    pub deleted: bool,
    pub kind: crate::store::models::ChatKind,
    /// 头像圆角百分比（设置 → 外观 → 聊天列表 → 头像圆角角度）
    pub avatar_radius: u8,
    /// 头像照片（私聊取对方 profile_photo、群组/频道取 chat.photo）；
    /// 存在时由 `ui::components::avatars` 懒下载并覆盖渐变占位。
    pub photo: Option<&'a crate::store::models::AvatarPhoto>,
    /// 话题详情：头像画成话题头像（论坛话题 = 话题色块，私信话题 = 对方头像）。
    pub topic_avatar: Option<&'a crate::store::topics::TopicItem>,
    /// 左侧话题栏（tag-left 布局）占位宽度：页头整体右移，不被图标栏压住。
    pub left_inset: f32,
    /// 是否显示话题侧边栏开关（sidebar 布局）。
    pub topic_button: bool,
    /// 侧边栏当前是否展开（按钮高亮）。
    pub topic_button_active: bool,
    /// 评论线程视图：头像槽画成品牌色「回复」圆钮，
    /// 头像 / 标题整块也不再进入资料页。
    pub thread: bool,
}

/// 「更多」按钮的位置（菜单锚点）：面板贴在按钮下方、右缘对齐玻璃胶囊右缘
///
/// 只带矩形不直接开菜单：页头组件「只画 + 报告动作」，菜单状态归页面/App（见本模块头注释）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoreAnchor {
    /// 按钮自身矩形（`w-9 h-9` 圆形热区）。
    pub button: Rect,
    /// 玻璃胶囊矩形：菜单右缘对齐它，而不是对齐鼠标点。
    pub pill: Rect,
}

/// 页头按钮动作；`None` = 这一帧没点任何按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderAction {
    None,
    /// 返回：退出当前会话（Header 的 事件）
    Back,
    Search,
    /// 点「更多」：弹出会话操作菜单（[crate::ui::pages::message::header_menu]）。
    More(MoreAnchor),
    /// 点头像或标题：打开该会话的资料页（Header 的 chat-profile 入口）
    Profile,
    /// 点话题开关：展开 / 收起右侧话题侧边栏（sidebar 布局）。
    Topics,
}

/// 胶囊高度：h-16 的 64 里扣掉上下 6 留白（64 - 12）。
const PILL_H: f32 = 52.0;
/// 头像边长：
const AVATAR_SIDE: f32 = 40.0;
/// 返回钮与头像之间的间距（胶囊内 = 8）。
const BACK_GAP: f32 = 8.0;
/// 右侧圆形按钮边长：收一档，给标题多留一点宽度。
const BUTTON_SIDE: f32 = 36.0;
/// 胶囊左右内缩：Header 容器的 `px-3`。
const INSET_X: f32 = 12.0;
/// 页头浮层带顶部留白：页头与上方内容（会话卡顶）的间距 8pt。
const BAND_PAD_TOP: f32 = 8.0;
/// 页头浮层带底部留白：页头与置顶卡的真实间距 5pt。
const BAND_PAD_BOTTOM: f32 = 5.0;
/// 页头浮层带总高（上留白 + 胶囊 52 + 下留白）：消息区顶部留白、
/// 浮层挡点击热区都用它，避免两个视图各写一份。
pub const BAND_H: f32 = BAND_PAD_TOP + PILL_H + BAND_PAD_BOTTOM;

/// 画消息区页头，返回这一帧被点的动作。
pub fn header(ui: &mut Ui, info: &HeaderInfo<'_>) -> HeaderAction {
    let mut action = HeaderAction::None;
    // Ctrl/Cmd+F 在会话详情页打开消息搜索；COMMAND 在 Windows/Linux 等同 Ctrl。
    let search_shortcut =
        ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::F));
    // Android 竖屏无顶部栏：页头从屏幕顶边起排，状态栏高度加在页头顶部留白里，
    // 胶囊 / 按钮整体落在状态栏下沿；消息滚动区仍铺到屏幕顶边，可从状态栏后面滚过。
    let top_safe = crate::ui::top_safe_inset(ui.ctx());
    // 上留白 8 + 胶囊 52 + 下留白 5（无通栏分隔线）+ 状态栏留白（仅 Android 竖屏）
    let full = ui.available_rect_before_wrap();
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(full.width().max(1.0), BAND_H + top_safe),
        Sense::hover(),
    );
    // tag-left 布局：左侧 72pt 话题图标栏占位，页头胶囊整体右移，避免压在图标上。
    let inset = info.left_inset.max(0.0);
    let pill = Rect::from_min_size(
        egui::pos2(
            rect.left() + INSET_X + inset,
            rect.top() + top_safe + BAND_PAD_TOP,
        ),
        egui::vec2((rect.width() - INSET_X * 2.0 - inset).max(160.0), PILL_H),
    );

    // 真实背景模糊：消息层先画好，胶囊抓取它背后的像素做高斯再叠白雾 tint。
    // 浅色用白雾 + 近白底做出可见的磨砂玻璃；深色 tint 透明，保持原深色玻璃观感。
    // 毛玻璃不可用（老显卡 / 无 GL3.3）时退回下面的近白半透明底。
    if let Some(frost) = ui.ctx().data(|data| {
        data.get_temp::<crate::ui::layout::frost::Frost>(crate::ui::layout::frost::handle_id())
    }) {
        frost.frost(ui, pill, 26.0, 24.0, theme::message_top_glass_tint());
    }

    // 胶囊底：浅色近白玻璃面（避免阴影透出后发灰），深色保持原来的 70% 深灰；
    // 描边沿用 `border-gray-200/50` + `shadow-lg`。
    let surface = if theme::is_dark() {
        with_alpha(theme::card_bg(), 178)
    } else {
        theme::message_glass_surface()
    };
    crate::ui::components::widgets::glass_shadow(ui, pill, egui::CornerRadius::same(26));
    ui.painter().rect(
        pill,
        egui::CornerRadius::same(26),
        surface,
        Stroke::new(1.0, with_alpha(theme::divider(), 140)),
        egui::StrokeKind::Inside,
    );

    // 返回钮：与胶囊左端做「同心圆」——
    // 胶囊圆角半径 = PILL_H / 2，所以返回钮圆心也落在胶囊左端圆心（pill.left() + PILL_H / 2）。
    // 头像必须整体右移让出返回钮：avatar 左沿 = 返回钮右沿 + BACK_GAP。
    let back_rect = Rect::from_center_size(
        egui::pos2(pill.left() + PILL_H * 0.5, pill.center().y),
        Vec2::splat(BUTTON_SIDE),
    );
    if back_button(ui, back_rect) {
        action = HeaderAction::Back;
    }
    // 头像：收藏夹是品牌色圆底 + 书签（分支），其余首字母头像
    let avatar_center_x = back_rect.right() + BACK_GAP + AVATAR_SIDE * 0.5;
    let avatar_rect = Rect::from_center_size(
        egui::pos2(avatar_center_x, pill.center().y),
        Vec2::splat(AVATAR_SIDE),
    );
    // 头像圆角跟着设置走（0 = 方形 / 100 = 圆形）；收藏夹的书签底块用同一档圆角。
    let avatar_radius = info.avatar_radius.min(100);
    let avatar_corner = (AVATAR_SIDE * 0.5 * avatar_radius as f32 / 100.0).round() as u8;
    if info.thread {
        // 评论线程：头像槽是「回复」圆钮（蓝底白箭头），
        // 保持与普通页头完全相同的几何，只是内容不同。
        ui.painter()
            .circle_filled(avatar_rect.center(), AVATAR_SIDE * 0.5, theme::brand());
        icons::paint(
            ui,
            Icon::Reply,
            Rect::from_center_size(avatar_rect.center(), Vec2::splat(AVATAR_SIDE * 0.55)),
            theme::on_brand(),
        );
    } else if let Some(topic) = info.topic_avatar {
        crate::ui::components::topic_row::avatar(ui, avatar_rect, topic);
    } else {
        match info.kind {
            ChatKind::Saved => {
                ui.painter().rect_filled(
                    avatar_rect,
                    egui::CornerRadius::same(avatar_corner),
                    theme::badge(),
                );
                icons::paint(
                    ui,
                    Icon::Bookmark,
                    Rect::from_center_size(avatar_rect.center(), Vec2::splat(AVATAR_SIDE * 0.5)),
                    theme::on_brand(),
                );
            }
            // 已注销 / 空账户：头像槽画幽灵图标。
            _ if info.deleted => {
                crate::ui::components::avatars::paint_deleted(ui, avatar_rect, avatar_radius);
            }
            // 在线绿点由 avatars::paint / widgets::avatar 画在右下角
            _ => {
                crate::ui::components::avatars::paint(
                    ui,
                    avatar_rect,
                    info.title,
                    info.accent,
                    info.photo,
                    avatar_radius,
                    info.online,
                    crate::tdlib::queue::Priority::High,
                );
            }
        }
    }

    // 右侧按钮从右往左排：最右是「更多」，左边是「搜索」
    let mut edge = pill.right() - INSET_X;
    let more_rect = Rect::from_center_size(
        egui::pos2(edge - BUTTON_SIDE * 0.5, pill.center().y),
        Vec2::splat(BUTTON_SIDE),
    );
    edge -= BUTTON_SIDE;
    if icon_button(ui, more_rect, Icon::MoreHorizontal, "chat_header_more") {
        action = HeaderAction::More(MoreAnchor {
            button: more_rect,
            pill,
        });
    }
    // 右侧按钮组 `gap-1` = 4。
    edge -= 4.0;
    let search_rect = Rect::from_center_size(
        egui::pos2(edge - BUTTON_SIDE * 0.5, pill.center().y),
        Vec2::splat(BUTTON_SIDE),
    );
    if icon_button(ui, search_rect, Icon::Search, "chat_header_search") {
        action = HeaderAction::Search;
    }
    // sidebar 布局：搜索左边再放一个话题侧边栏开关（PanelRight 按钮）。
    let mut text_right_limit = search_rect.left() - 8.0;
    if info.topic_button {
        edge -= BUTTON_SIDE + 4.0;
        let topics_rect = Rect::from_center_size(
            egui::pos2(edge - BUTTON_SIDE * 0.5, pill.center().y),
            Vec2::splat(BUTTON_SIDE),
        );
        if info.topic_button_active {
            ui.painter().circle_filled(
                topics_rect.center(),
                topics_rect.width() * 0.5,
                with_alpha(theme::brand(), 28),
            );
        }
        if icon_button(ui, topics_rect, Icon::MessagesSquare, "chat_header_topics") {
            action = HeaderAction::Topics;
        }
        text_right_limit = topics_rect.left() - 8.0;
    }

    // 标题 + 副标题：夹在头像和按钮之间，宽度不够时截断
    let text_left = avatar_rect.right() + 12.0;
    let text_right = text_right_limit.max(text_left + 48.0);
    let text_top = pill.center().y - 18.5;
    let mut title_left = text_left;
    // 秘密聊天：标题左侧锁图标，因此标题整体右移。
    // 颜色与会话列表 row.rs 的锁同色（theme::ONLINE_GREEN），三处秘密锁统一成绿色。
    if matches!(info.kind, ChatKind::Secret) {
        let lock = Rect::from_center_size(
            egui::pos2(text_left + 6.5, text_top + 11.0),
            Vec2::splat(13.0),
        );
        icons::paint(ui, Icon::Lock, lock, theme::ONLINE_GREEN);
        title_left += 17.0;
    }
    let text_rect = Rect::from_min_max(
        egui::pos2(title_left, text_top),
        egui::pos2(text_right, text_top + 37.0),
    );
    let mut text_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    // 两行之间几乎不留缝，整块高约 37 正好居中于 40 的头像
    text_ui.spacing_mut().item_spacing.y = 1.0;
    text_ui.add(
        egui::Label::new(
            RichText::new(info.title)
                .size(18.0)
                .strong()
                .color(theme::text_primary()),
        )
        .truncate(),
    );
    // 副标题：连接异常时换成连接状态文案 + 三点动画（连接状态
    // 优先于会话原有状态文本，颜色仍按正在输入 / 灰色两档）。
    match info.connection.filter(|label| !label.is_empty()) {
        Some(label) => {
            let size = connection_status::measure(&text_ui, label, 12.0);
            let width = text_ui.available_width();
            let (rect, _) = text_ui.allocate_exact_size(egui::vec2(width, size.y), Sense::hover());
            connection_status::paint(
                &text_ui,
                rect.left_top(),
                label,
                12.0,
                subtitle_color(info),
                rect,
            );
        }
        None => {
            text_ui.add(
                egui::Label::new(
                    RichText::new(info.subtitle)
                        .size(12.0)
                        .color(subtitle_color(info)),
                )
                .truncate(),
            );
        }
    }

    // 头像/标题整块可点 → 会话资料页（点头像/标题进 chat-profile）。
    // 热区右缘停在按钮区左侧，不会抢搜索/更多按钮的点击。
    // 评论线程没有「会话资料」入口（头像只是回复图标），整块保持不可点。
    if !info.thread {
        let profile_hit = Rect::from_min_max(
            avatar_rect.left_top(),
            egui::pos2(text_right, text_rect.bottom()),
        );
        let profile_resp = ui.interact(
            profile_hit,
            ui.scope_id().with("chat_header_profile"),
            Sense::click(),
        );
        if profile_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if profile_resp.clicked() {
            action = HeaderAction::Profile;
        }
    }

    if search_shortcut {
        action = HeaderAction::Search;
    }
    action
}

/// 副标题颜色：正在输入时用品牌色（→ `text-(--app-brand)`），其余灰字。
fn subtitle_color(info: &HeaderInfo<'_>) -> Color32 {
    // 副标题由 app.rs 用 `Typing` key 拼（正在输入…）；不能按中文字面判断，
    // 否则切到英文/俄文后输入状态的品牌色会失效。
    if info
        .subtitle
        .starts_with(&crate::i18n::tr("Typing", "AreTyping"))
    {
        theme::brand()
    } else {
        // 副标题 text-gray-400。
        theme::text_faint()
    }
}

/// 圆形图标按钮，返回是否被点。
fn icon_button(ui: &mut Ui, rect: Rect, icon: Icon, id: &str) -> bool {
    let response = ui.interact(rect, ui.scope_id().with(id), Sense::click());
    let hovered = response.hovered();
    if hovered {
        ui.painter()
            .circle_filled(rect.center(), rect.width() * 0.5, theme::hover_bg());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let color = if hovered {
        theme::brand()
    } else {
        theme::text_muted()
    };
    let tooltip = match id {
        "chat_header_search" => crate::i18n::tr("Search", "Search"),
        "chat_header_topics" => crate::i18n::tr("Topics", "Topics"),
        _ => crate::i18n::tr("More", "PremiumMore"),
    };
    response.clone().on_hover_text(tooltip);
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(20.0)),
        color,
    );
    response.clicked()
}

/// 返回钮。
///
/// 与右侧图标钮的差别只在「常态就有一层浅底」，否则在玻璃胶囊上看不出这是个按钮；
/// 箭头用 Lucide `ArrowLeft`。
fn back_button(ui: &mut Ui, rect: Rect) -> bool {
    let response = ui.interact(rect, ui.scope_id().with("chat_header_back"), Sense::click());
    let hovered = response.hovered();
    let radius = rect.width() * 0.5;
    let fill = if hovered {
        theme::hover_bg()
    } else {
        with_alpha(theme::text_muted(), 22)
    };
    ui.painter().circle_filled(rect.center(), radius, fill);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let color = if hovered {
        theme::brand()
    } else {
        theme::text_muted()
    };
    response
        .clone()
        .on_hover_text(crate::i18n::tr("Back", "Back"));
    icons::paint(
        ui,
        Icon::ArrowLeft,
        Rect::from_center_size(rect.center(), Vec2::splat(20.0)),
        color,
    );
    response.clicked()
}

/// `/50` 这类透明度写法）。
fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}
