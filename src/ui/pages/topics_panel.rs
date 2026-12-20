//! 对话列表里的话题面板（list 布局的论坛群 / 受管理的频道私信群）。
//!
//! 外观：顶部返回钮 + 会话标题 + 话题数，
//! 下面是话题行列表（列表行由 ui::components::topic_row::row 绘制）。本文件只负责面板骨架与滚动，
//! 数据与动作由 App 传入 / 接收。

use eframe::egui::{self, Align, FontId, Layout, Rect, RichText, Sense, Ui, UiBuilder, Vec2};

use crate::store::topics::{TopicId, TopicItem};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::topic_row;

/// 面板数据（App 每帧投影一次）。
pub struct TopicsPanelData<'a> {
    /// 会话标题（面板页头）。
    pub title: &'a str,
    /// 页头副标题：「12 个话题」/「私信」。
    pub subtitle: &'a str,
    /// 顶部「所有消息」入口（回到会话的全部消息视图）；None = 不显示。
    pub all_messages: Option<AllMessagesData<'a>>,
    /// 频道私信话题（每行是对方头像）。
    pub is_direct_messages: bool,
    pub items: &'a [TopicItem],
    pub loading: bool,
    /// 首屏是否已经回来（区分加载中 / 空态）。
    pub loaded: bool,
    /// 当前选中话题（从话题详情返回列表时高亮）。
    pub active: Option<TopicId>,
    /// 页面内搜索框是否展开（页头的放大镜）。
    pub search_open: bool,
    /// 搜索关键词（调用方持有，面板只读写这个字符串）。
    pub query: &'a mut String,
    /// 刚展开搜索框时置 true：面板在这一帧把焦点交给输入框后清回 false。
    pub search_focus: &'a mut bool,
}

/// 「所有消息」入口的数据（话题面板第一行）。
pub struct AllMessagesData<'a> {
    pub title: &'a str,
    /// 会话最后一条消息预览。
    pub preview: &'a str,
    pub time: &'a str,
    pub unread: i32,
    /// 会话静音（未读角标画灰色）。
    pub muted: bool,
    /// 当前右侧内容区就是「全部消息」视图。
    pub active: bool,
}

/// 面板交互结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopicsPanelAction {
    None,
    /// 点「所有消息」：回到会话的全部消息视图（面板保持打开）。
    AllMessages,
    /// 点页头放大镜：展开 / 收起搜索框。
    Search,
    /// 页头「⋯」菜单：重新拉一遍话题列表。
    Refresh,
    /// 点返回钮：关闭话题面板，回到对话列表。
    Back,
    /// 选中一个话题：打开话题详情页。
    Select(TopicId),
    /// 滚到接近底部：再拉一页。
    LoadMore,
}

// ── 几何 ────────────────────────────────────────────────────

/// 页头高度：页头 px-3 py-2.5 + 28 圆钮 + 1pt 分隔线 ≈ 52。
const HEADER_H: f32 = 52.0;
/// 页头左右内边距。
const HEADER_PAD_X: f32 = 12.0;
/// 返回圆钮直径（w-7 h-7 = 28，这里放到 32 更好点）。
const BACK_SIZE: f32 = 32.0;
const BACK_ICON: f32 = 18.0;
/// 页头标题 / 副标题字号。
const TITLE_SIZE: f32 = 16.0;
const SUBTITLE_SIZE: f32 = 12.0;

/// 骨架屏行数。
const SKELETON_ROWS: usize = 5;
/// 骨架行高：10 + 40 方块 + 10。
const SKELETON_ROW_H: f32 = 60.0;
/// 骨架方形块边长（w-9 h-9 = 36，这里按面板行比例给 40）。
const SKELETON_AVATAR: f32 = 40.0;
/// 骨架两条灰条高度（标题行 / 预览行）。
const SKELETON_BAR_TITLE: f32 = 12.0;
const SKELETON_BAR_LINE: f32 = 8.0;

/// 空态图标边长。
const EMPTY_ICON: f32 = 40.0;

// ── 面板 ────────────────────────────────────────────────────

/// 绘制话题面板，返回这一帧的交互。
pub fn panel(ui: &mut Ui, data: &mut TopicsPanelData<'_>) -> TopicsPanelAction {
    // Esc 关闭面板：先消费按键，同一帧里别的控件就看不到这次按键了。
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        return TopicsPanelAction::Back;
    }

    let area = ui.available_rect_before_wrap();
    if area.width() < 16.0 || area.height() < HEADER_H + 8.0 {
        return TopicsPanelAction::None;
    }

    let mut action = TopicsPanelAction::None;

    // 页头：返回圆钮 + 会话头像 + 标题/话题数。
    let (header, _) = ui.allocate_exact_size(Vec2::new(area.width(), HEADER_H), Sense::hover());
    paint_header(ui, header, data, &mut action);
    // 页头下沿 1pt 分隔线。
    ui.painter().rect_filled(
        Rect::from_min_max(egui::pos2(header.left(), header.bottom() - 1.0), header.max),
        0.0,
        theme::divider(),
    );

    // 搜索框（页头放大镜展开）：高度 40，绑定调用方持有的关键词。
    let mut body_top = header.bottom();
    if data.search_open {
        const SEARCH_H: f32 = 40.0;
        let search_rect = Rect::from_min_max(
            egui::pos2(area.left() + HEADER_PAD_X, body_top + 2.0),
            egui::pos2(area.right() - HEADER_PAD_X, body_top + SEARCH_H - 2.0),
        );
        let mut field = ui.new_child(UiBuilder::new().max_rect(search_rect));
        let response = field.add(
            egui::TextEdit::singleline(data.query)
                .id_salt("topics_panel_search")
                .hint_text(crate::i18n::tr("Search", "Search"))
                .desired_width(search_rect.width()),
        );
        if *data.search_focus {
            response.request_focus();
            *data.search_focus = false;
        }
        body_top += SEARCH_H;
    }

    // 页头以下整块交给内容（所有消息 / 骨架 / 空态 / 列表）。
    let body_rect = Rect::from_min_max(egui::pos2(area.left(), body_top), area.max);
    let mut body = ui.new_child(UiBuilder::new().max_rect(body_rect));
    body.set_clip_rect(body_rect.intersect(ui.clip_rect()));

    // 顶部「所有消息」入口：与话题行同一套几何，固定在列表上方不随列表滚动。
    if let Some(all) = &data.all_messages {
        body.add_space(4.0);
        if topic_row::all_messages_row(
            &mut body,
            all.title,
            all.preview,
            all.time,
            all.unread,
            all.muted,
            all.active,
        )
        .clicked()
        {
            action = TopicsPanelAction::AllMessages;
        }
    }

    // 搜索框只过滤已经加载的话题（服务端搜索后续可换成 getForumTopics(query)）。
    let query = data.query.trim().to_lowercase();
    let visible: Vec<&TopicItem> = data
        .items
        .iter()
        .filter(|item| {
            query.is_empty()
                || item.title.to_lowercase().contains(&query)
                || item
                    .preview
                    .as_ref()
                    .is_some_and(|preview| preview.text.to_lowercase().contains(&query))
        })
        .collect();
    if visible.is_empty() {
        // 首屏还没回来（loading 中，或调用方还没标记 loaded）画骨架，避免白屏闪一下。
        if data.loading || !data.loaded {
            paint_skeleton(&mut body);
        } else if query.is_empty() {
            paint_empty(&mut body);
        } else {
            crate::ui::centered_hint(
                &mut body,
                crate::i18n::tr_owned("own.message.o_matching_topics_680c4e34"),
            );
        }
        return action;
    }

    // 列表：滚动区右缘跨过左栏内边距，滚动条才贴得到分栏线（与 chat_list 一致）。
    let mut scroll_ui = crate::ui::scroll_ui_to_split(&mut body);
    crate::ui::components::touch_scroll::prepare(&scroll_ui, "topics_panel_scroll");
    let out = crate::ui::components::touch_scroll::vertical("topics_panel_scroll")
        .auto_shrink([false; 2])
        .show(&mut scroll_ui, |ui| {
            crate::ui::keep_content_width(ui);
            // 行高里已经含 2pt 行距，清掉 egui 默认的 6pt 项间距，否则行会被撑稀。
            ui.spacing_mut().item_spacing.y = 0.0;
            // 列表 py-1。
            ui.add_space(4.0);
            // 行高 68 里已经含 2pt 行距（topic_row::row 自己留的底边距），这里不再补。
            for item in &visible {
                let active = data.active == Some(item.id);
                if topic_row::row(ui, item, active).clicked() {
                    action = TopicsPanelAction::Select(item.id);
                }
            }
            ui.add_space(8.0);
            ui.add_space(crate::ui::bottom_scroll_pad(ui));
        });

    // 滚动到底补页：距底两行以内报 LoadMore（调用方用自己的 loading 去重）。
    // 内容没超出视口（max_scroll == 0）时不算「滚到底」，否则短列表会每帧报一次。
    if action == TopicsPanelAction::None {
        let max_scroll = (out.content_size.y - out.inner_rect.height()).max(0.0);
        if max_scroll > 0.0 && out.state.clamped_offset().y >= max_scroll - topic_row::ROW_H * 2.0 {
            action = TopicsPanelAction::LoadMore;
        }
    }

    action
}

// ── 页头 ────────────────────────────────────────────────────

/// 页头：返回圆钮 + 会话名/成员数 + 右侧放大镜与「⋯」菜单。
fn paint_header(
    ui: &mut Ui,
    header: Rect,
    data: &TopicsPanelData<'_>,
    action: &mut TopicsPanelAction,
) {
    // 页头底部 1pt 是分隔线，圆钮 / 头像按剩下的内容高度垂直居中。
    let content = Rect::from_min_max(
        header.min,
        egui::pos2(header.right(), header.bottom() - 1.0),
    );
    let cy = content.center().y;

    // 返回圆钮：w-7 h-7 rounded-full hover:bg-gray-200 + ArrowLeft。
    let back = Rect::from_center_size(
        egui::pos2(content.left() + HEADER_PAD_X + BACK_SIZE * 0.5, cy),
        Vec2::splat(BACK_SIZE),
    );
    let back_resp = ui
        .interact(
            back,
            ui.scope_id().with("topics_panel_back"),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if back_resp.hovered() {
        ui.painter()
            .circle_filled(back.center(), BACK_SIZE * 0.5, theme::list_hover());
    }
    icons::paint(
        ui,
        Icon::ArrowLeft,
        Rect::from_center_size(back.center(), Vec2::splat(BACK_ICON)),
        theme::text_muted(),
    );

    // 右侧按钮：放大镜（话题搜索）+「⋯」（刷新 / 关闭菜单）。
    let more_rect = Rect::from_center_size(
        egui::pos2(content.right() - HEADER_PAD_X - 14.0, cy),
        Vec2::splat(28.0),
    );
    let search_rect = Rect::from_center_size(
        egui::pos2(more_rect.left() - 4.0 - 14.0, cy),
        Vec2::splat(28.0),
    );
    let search_resp = ui
        .interact(
            search_rect,
            ui.scope_id().with("topics_panel_search_btn"),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if search_resp.clicked() {
        *action = TopicsPanelAction::Search;
    }
    icons::paint(
        ui,
        Icon::Search,
        search_rect.shrink(5.0),
        theme::text_muted(),
    );
    let more_resp = ui
        .interact(
            more_rect,
            ui.scope_id().with("topics_panel_more_btn"),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    icons::paint(
        ui,
        Icon::MoreHorizontal,
        more_rect.shrink(5.0),
        theme::text_muted(),
    );
    egui::Popup::menu(&more_resp).show(|ui| {
        if ui
            .button(crate::i18n::tr_owned("own.message.efresh_topics_eb619e13"))
            .clicked()
        {
            *action = TopicsPanelAction::Refresh;
        }
        if ui
            .button(crate::i18n::tr_owned(
                "own.message.lose_topics_list_55c2ca30",
            ))
            .clicked()
        {
            *action = TopicsPanelAction::Back;
        }
    });

    // 标题 + 副标题：两行 Label 截断，整块在页头里垂直居中。
    // 页头只有返回钮 + 会话名/成员数，不放会话头像。
    let text_left = back.right() + 10.0;
    let text_right = (search_rect.left() - 8.0).max(text_left + 8.0);
    let has_subtitle = !data.subtitle.is_empty();
    let title_h = row_height(ui, TITLE_SIZE);
    let subtitle_h = if has_subtitle {
        row_height(ui, SUBTITLE_SIZE)
    } else {
        0.0
    };
    let gap = if has_subtitle { 1.0 } else { 0.0 };
    let block_h = title_h + gap + subtitle_h;
    let text_rect = Rect::from_min_max(
        egui::pos2(text_left, cy - block_h * 0.5),
        egui::pos2(text_right, cy + block_h * 0.5 + 2.0),
    );
    let mut text_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(text_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    text_ui.set_clip_rect(ui.clip_rect().intersect(content));
    text_ui.spacing_mut().item_spacing.y = gap;
    text_ui.add(
        egui::Label::new(
            RichText::new(data.title)
                .size(TITLE_SIZE)
                .color(theme::text_primary()),
        )
        .truncate(),
    );
    if has_subtitle {
        text_ui.add(
            egui::Label::new(
                RichText::new(data.subtitle)
                    .size(SUBTITLE_SIZE)
                    .color(theme::text_muted()),
            )
            .truncate(),
        );
    }

    if back_resp.clicked() {
        *action = TopicsPanelAction::Back;
    }
}

// ── 骨架 / 空态 ─────────────────────────────────────────────

/// 加载骨架：5 行「40pt 圆角方块 + 两条灰条」（animate-pulse 骨架，不转圈）。
fn paint_skeleton(ui: &mut Ui) {
    let fill = theme::divider();
    let width = ui.available_width();
    // 行距由下面自己给，默认 6pt 项间距会把骨架行撑散。
    ui.spacing_mut().item_spacing.y = 0.0;
    // 骨架容器 p-3：顶部留一点。
    ui.add_space(6.0);
    for _ in 0..SKELETON_ROWS {
        let (row, _) = ui.allocate_exact_size(Vec2::new(width, SKELETON_ROW_H), Sense::hover());
        let body = Rect::from_min_max(
            egui::pos2(row.left() + 10.0, row.top()),
            egui::pos2(row.right() - 10.0, row.bottom()),
        );
        let avatar = Rect::from_center_size(
            egui::pos2(body.left() + SKELETON_AVATAR * 0.5, body.center().y),
            Vec2::splat(SKELETON_AVATAR),
        );
        ui.painter().rect_filled(avatar, 12.0, fill);

        let text_left = avatar.right() + 10.0;
        let text_w = (body.right() - text_left).max(24.0);
        let bars_h = SKELETON_BAR_TITLE + 6.0 + SKELETON_BAR_LINE;
        let bar_top = body.center().y - bars_h * 0.5;
        ui.painter().rect_filled(
            Rect::from_min_size(
                egui::pos2(text_left, bar_top),
                Vec2::new(text_w * 0.75, SKELETON_BAR_TITLE),
            ),
            SKELETON_BAR_TITLE * 0.5,
            fill,
        );
        ui.painter().rect_filled(
            Rect::from_min_size(
                egui::pos2(text_left, bar_top + SKELETON_BAR_TITLE + 6.0),
                Vec2::new(text_w * 0.5, SKELETON_BAR_LINE),
            ),
            SKELETON_BAR_LINE * 0.5,
            fill,
        );
        ui.add_space(2.0);
    }
}

/// 空态：垂直居中的 MessagesSquare 图标 +「暂无话题」。
fn paint_empty(ui: &mut Ui) {
    let area = ui.available_rect_before_wrap();
    let text_h = row_height(ui, 14.0);
    let block_h = EMPTY_ICON + 8.0 + text_h;
    // 内容区够高时整体垂直居中；面板很矮时至少贴住顶部留一点边距。
    let top = (area.top() + (area.height() - block_h) * 0.5).max(area.top() + 12.0);
    let block = Rect::from_min_size(
        egui::pos2(area.left(), top),
        Vec2::new(area.width(), block_h),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(block)
            .layout(Layout::top_down(Align::Center)),
    );
    child.set_clip_rect(ui.clip_rect().intersect(block));
    // 图标 / 文案之间的 8pt 自己给，默认项间距会让整块比预算的高度更高。
    child.spacing_mut().item_spacing = Vec2::ZERO;
    let (icon_rect, _) = child.allocate_exact_size(Vec2::splat(EMPTY_ICON), Sense::hover());
    icons::paint(
        &child,
        Icon::MessagesSquare,
        icon_rect.shrink(4.0),
        theme::text_faint(),
    );
    child.add_space(8.0);
    child.add(
        egui::Label::new(
            RichText::new(crate::i18n::tr_owned("own.web.topictag_notopics_e890f0b9"))
                .size(14.0)
                .color(theme::text_muted()),
        )
        .truncate(),
    );
}

/// 某个字号的行高（Label 实际占的高度），页头两行文字靠它算垂直居中。
fn row_height(ui: &Ui, size: f32) -> f32 {
    ui.ctx()
        .fonts_mut(|fonts| fonts.row_height(&FontId::proportional(size)))
}
