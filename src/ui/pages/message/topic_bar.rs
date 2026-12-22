//! 对话页话题栏（tag 布局）与话题侧边栏（sidebar 布局）。
//!
//! 三种位置：左侧 72pt 图标栏 / 顶部悬浮胶囊栏 / 底部悬浮胶囊栏；
//! 右侧侧边栏（TDLib 1.8.70 has_forum_sidebar）复用列表行。数据由 App 投影，
//! 本文件只负责绘制与回报交互：
//!
//! - [`left_rail`]：左侧 72pt 图标栏（方块图标 + 下方 9pt 名字）；
//! - [`horizontal`]：顶部 / 底部 40pt 悬浮胶囊栏；
//! - [`sidebar_header`] / [`sidebar_body`]：右侧侧边栏的标题行与列表内容（对话列表同款话题行，
//!   滚到接近底部回报 [`TopicBarAction::LoadMore`]）；页头 / 面板宽度由调用方决定。
//!
//! 话题行 / 话题头像 / 胶囊控件都在 [`crate::ui::components::topic_row`] 里，这里只组合、不重画；
//! 颜色一律走 [`crate::theme`]，图标走 [`crate::ui::components::icons`]。Esc 关闭话题栏、拉取 TDLib
//! 数据都由 App 负责（本文件不发任何请求）。

use eframe::egui::{
    self, Align, FontId, Label, Layout, Pos2, Rect, RichText, ScrollArea, Sense, Ui, UiBuilder,
    Vec2,
};

use crate::store::topics::{TopicId, TopicItem};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::topic_row;
use crate::ui::components::widgets;

/// 顶部 / 底部悬浮胶囊栏高度。
pub const BAR_H: f32 = 32.0;

/// 侧边栏标题行高度（14pt 标题上下留白，底下贴 1pt 分隔线）。
pub const SIDEBAR_HEAD_H: f32 = 38.0;
/// 侧边栏 / 悬浮栏的左右内边距。
const SIDE_PAD: f32 = 8.0;
/// 侧边栏滚到距内容底部这么近时回报 LoadMore。
const LOAD_MORE_GAP: f32 = 120.0;

/// 话题栏数据（App 每帧投影一次）。
pub struct TopicBarData<'a> {
    pub items: &'a [TopicItem],
    pub loading: bool,
    pub loaded: bool,
    /// 当前打开的话题（None = 「全部话题」视图）。
    pub active: Option<TopicId>,
    pub is_direct_messages: bool,
    /// 是否显示第一项「全部」/「所有消息」（tag 栏与 sidebar 为 true）。
    pub show_all_topics: bool,
}

/// 话题栏交互结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopicBarAction {
    None,
    /// 选中话题；None = 「全部话题」。
    Select(Option<TopicId>),
    /// 滚到接近底部：再拉一页。
    LoadMore,
}

// ── 三种位置 ────────────────────────────────────────────────

/// 左侧 72pt 图标栏。
///
/// 顶部是可选「全部」入口（`data.show_all_topics`，点击回「全部话题」视图），下面是每个
/// 话题的 [`topic_row::rail_item`]。空列表：加载中不画（骨架/占位由调用方画），
/// 加载完画居中「暂无话题」。
pub fn left_rail(ui: &mut Ui, data: &TopicBarData<'_>) -> TopicBarAction {
    let mut action = TopicBarAction::None;
    if data.items.is_empty() {
        if data.loaded {
            empty_hint(ui);
        }
        return action;
    }
    crate::ui::components::touch_scroll::prepare(ui, "topic_bar_left_rail");
    crate::ui::components::touch_scroll::vertical("topic_bar_left_rail")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            // 宽度跟随 island 给的内容区（竖排 cell 固定 72，island 内再留边距）。
            let cell_w = ui.available_width();
            ui.add_space(6.0);
            if data.show_all_topics && all_topics_entry(ui, data.active.is_none()).clicked() {
                action = TopicBarAction::Select(None);
            }
            for item in data.items {
                let active = data.active == Some(item.id);
                if topic_row::rail_item(ui, item, active, cell_w).clicked() {
                    action = TopicBarAction::Select(Some(item.id));
                }
            }
            // 底部余量 8pt
            ui.add_space(8.0);
        });
    action
}

/// 顶部 / 底部 40pt 悬浮胶囊栏。
///
/// 栏本身背景透明（浮在消息区 / 输入条上方，底色由调用方决定），只排一排
/// [`topic_row::chip`]；`data.show_all_topics` 时第一项是 [`topic_row::all_topics_chip`]。
/// 顶部 / 底部话题栏里的一排标签（island 卡片与切换按钮由调用方画，这里只排标签）。
pub fn horizontal(ui: &mut Ui, data: &TopicBarData<'_>) -> TopicBarAction {
    let mut action = TopicBarAction::None;
    if data.items.is_empty() {
        if data.loaded {
            center_text(
                ui,
                ui.max_rect(),
                &crate::i18n::tr_owned("own.common.no_topics_yet"),
            );
        }
        return action;
    }
    let mut bar = ui.new_child(UiBuilder::new().max_rect(ui.max_rect()));
    bar.set_clip_rect(ui.clip_rect());
    ScrollArea::horizontal()
        .id_salt("topic_bar_horizontal")
        .auto_shrink([false; 2])
        .show(&mut bar, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if data.show_all_topics
                    && topic_row::all_topics_chip(ui, data.active.is_none()).clicked()
                {
                    action = TopicBarAction::Select(None);
                }
                for item in data.items {
                    let active = data.active == Some(item.id);
                    if topic_row::chip(ui, item, active).clicked() {
                        action = TopicBarAction::Select(Some(item.id));
                    }
                }
            });
        });
    action
}

/// 右侧话题侧边栏的列表内容（不画页头；面板底色 / 圆角 / 宽度都由调用方决定）。
///
/// 可选的「全部」入口（`show_all_topics`）与话题行列表（[`topic_row::row`]，当前话题
/// 高亮）。滚到接近底部时回报 [`TopicBarAction::LoadMore`]，要不要真的再拉一页由 App
/// 决定（本文件不发请求）。
pub fn sidebar_body(ui: &mut Ui, data: &TopicBarData<'_>) -> TopicBarAction {
    let mut action = TopicBarAction::None;
    crate::ui::components::touch_scroll::prepare(ui, "topic_bar_sidebar");
    let out = crate::ui::components::touch_scroll::vertical("topic_bar_sidebar")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            // 侧栏容器上下左右内距 8pt：行是高亮胶囊，左右留 8pt 才不会贴面板边
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(SIDE_PAD as i8, 4))
                .show(ui, |ui| {
                    if data.show_all_topics
                        && topic_row::all_topics_row(ui, data.active.is_none()).clicked()
                    {
                        action = TopicBarAction::Select(None);
                    }
                    if data.items.is_empty() {
                        if data.loaded {
                            empty_hint(ui);
                        }
                        return;
                    }
                    for item in data.items {
                        let active = data.active == Some(item.id);
                        if topic_row::row(ui, item, active).clicked() {
                            action = TopicBarAction::Select(Some(item.id));
                        }
                    }
                    // 底部余量 8pt：最后一行不贴面板底边
                    ui.add_space(8.0);
                });
        });

    // 接近底部就请 App 再拉一页：只在有话题、且这一帧没点选时回报。
    // 内容不满一屏时 max_scroll = 0，同样回报（首屏没填满视图需要继续补）。
    if !data.items.is_empty() && action == TopicBarAction::None {
        let offset = out.state.clamped_offset().y;
        let max_scroll = (out.content_size.y - out.inner_rect.height()).max(0.0);
        if offset + LOAD_MORE_GAP >= max_scroll {
            action = TopicBarAction::LoadMore;
        }
    }
    action
}

// ── 部件 ────────────────────────────────────────────────────

/// 侧边栏顶部小标题：14pt「话题」+ 1pt 分隔线（两侧留 [`SIDE_PAD`]）。
///
/// 窄屏整页面板不用它（改画会话头像 + 会话名 / 副标题），宽屏侧栏用它。
pub fn sidebar_header(ui: &mut Ui) {
    let (head, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), SIDEBAR_HEAD_H),
        Sense::hover(),
    );
    // 文案走 widgets::text：内部 tr_owned 把「话题」映射到语言包的 TopicsTitle
    widgets::text(
        ui,
        Pos2::new(head.left() + SIDE_PAD, head.center().y - 8.0),
        "Topics",
        14.0,
        theme::text_primary(),
    );
    let line = Rect::from_min_size(
        Pos2::new(head.left() + SIDE_PAD, head.bottom() - 1.0),
        Vec2::new((head.width() - SIDE_PAD * 2.0).max(0.0), 1.0),
    );
    ui.painter().rect_filled(line, 0.0, theme::divider());
}

/// 左侧图标栏第一项「全部」：36pt 双气泡 + 下方 12pt 文字
/// 选中把图标/文字染成强调色；没有对应TopicItem，所以在这里单独画。
fn all_topics_entry(ui: &mut Ui, active: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), topic_row::RAIL_CELL_H),
        Sense::click(),
    );
    if response.hovered() {
        ui.painter()
            .rect_filled(rect.shrink2(Vec2::new(4.0, 2.0)), 8.0, theme::list_hover());
    }
    let icon_rect = Rect::from_min_size(
        Pos2::new(rect.center().x - 18.0, rect.top() + 4.0),
        Vec2::splat(36.0),
    );
    let fg = if active {
        theme::brand()
    } else {
        theme::text_muted()
    };
    icons::paint(ui, Icon::MessagesSquare, icon_rect.shrink(6.0), fg);
    let name_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 2.0, icon_rect.bottom() + 2.0),
        Pos2::new(rect.right() - 2.0, rect.bottom()),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(name_rect)
            .layout(Layout::top_down(Align::Center)),
    );
    child.set_clip_rect(ui.clip_rect().intersect(rect));
    child.add(
        Label::new(
            RichText::new(crate::i18n::tr_owned("AllTopicsShort"))
                .size(12.0)
                .color(if active {
                    theme::brand()
                } else {
                    theme::text_primary()
                }),
        )
        .truncate(),
    );
    response
}

/// 话题栏切换按钮：竖排 72x32、横排 40x32。
/// 图标表示「点一下会挪到哪条边」：左 → 下（PanelTop 转 180°）、下 → 上、上 → 左。
pub fn mode_button(ui: &mut Ui, rect: Rect, icon: Icon, flip: bool) -> egui::Response {
    let response = ui
        .interact(rect, ui.scope_id().with("topic_bar_mode"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect.shrink(3.0), 8.0, theme::list_hover());
    }
    icons::paint_rotated(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
        theme::text_muted(),
        if flip { std::f32::consts::PI } else { 0.0 },
    );
    response
}

/// 空态：把一句话居中画在还没用掉的区域里，并占住这块空间（不塌缩）。
fn empty_hint(ui: &mut Ui) {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    center_text(
        ui,
        rect,
        &crate::i18n::tr_owned("own.common.no_topics_yet"),
    );
}

/// 在一片矩形里居中画 12pt text_faint 文字（空态提示）。
fn center_text(ui: &Ui, rect: Rect, text: &str) {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        FontId::proportional(12.0),
        theme::text_faint(),
    );
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        theme::text_faint(),
    );
}
