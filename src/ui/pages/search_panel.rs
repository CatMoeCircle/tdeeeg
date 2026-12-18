//! 搜索页（分类页签 + 结果区）。
//!
//! 布局：
//! - 分类页签复用对话列表分组栏（folder_bar::chat_bar，同一套胶囊 / 高亮 / 滚动），
//! 顺序：聊天 / 频道 / 应用 / 帖子 / 媒体 / 文件 / 链接 / 音乐 / 语音；
//! - 结果区 pl-1.5 pr-0.5 pt-1 pb-1：行内左 10、右 10，整列左右 6 / 2；
//! - 聊天行 p-2.5 + w-12 头像 + text-sm 标题 + text-xs 副标题，高 68 + mb-0.5；
//! - 消息行 p-2.5 + w-10 头像，标题行右侧时间，第二行预览，高 60 + mb-0.5；
//! - 分段标题 px-2.5 pt-2 pb-1 text-xs font-semibold（高 28）；
//! - 空态 / 加载骨架 / 公开帖子 Premium 状态各自绘制。

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::settings::Settings;
use crate::store::models::{AvatarPhoto, ChatItem, ChatKind};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::folder_bar::{self, Highlight};
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;

/// 聊天结果行高：p-2.5(10) + w-12(48) + p-2.5(10) = 68，加 mb-0.5(2)。
pub const CHAT_ROW_H: f32 = 70.0;
/// 消息结果行高：上下 10 + 内容 38，加 mb-0.5(2)。
pub const MESSAGE_ROW_H: f32 = 62.0;
const CHAT_AVATAR: f32 = 48.0;
const MESSAGE_AVATAR: f32 = 40.0;
const ROW_PAD: f32 = 10.0;
const SECTION_H: f32 = 28.0;
/// 结果区左右留白。
const LIST_PAD_L: f32 = 6.0;
const LIST_PAD_R: f32 = 2.0;

/// 搜索分类（顺序 = categoryTabs，下标与请求筛选一一对应）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Category {
    #[default]
    Chats,
    Channels,
    Apps,
    Posts,
    Media,
    Files,
    Links,
    Audio,
    Voice,
}

impl Category {
    pub const ALL: [Category; 9] = [
        Category::Chats,
        Category::Channels,
        Category::Apps,
        Category::Posts,
        Category::Media,
        Category::Files,
        Category::Links,
        Category::Audio,
        Category::Voice,
    ];

    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|item| *item == self).unwrap_or(0)
    }

    /// 页签文案：key + 中文兜底。
    pub fn label(self) -> (&'static str, &'static str) {
        match self {
            Category::Chats => ("FilterChats", "聊天"),
            Category::Channels => ("FilterChannels", "频道"),
            Category::Apps => ("AppsTab", "应用"),
            Category::Posts => ("SearchPosts", "帖子"),
            Category::Media => ("SharedMediaTab2", "媒体"),
            Category::Files => ("SharedFilesTab2", "文件"),
            Category::Links => ("SharedLinksTab2", "链接"),
            Category::Audio => ("SharedMusicTab2", "音乐"),
            Category::Voice => ("SharedVoiceTab2", "语音"),
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Category::Chats => Icon::Chat,
            Category::Channels => Icon::Megaphone,
            Category::Apps => Icon::Bot,
            Category::Posts => Icon::FileText,
            Category::Media => Icon::Image,
            Category::Files => Icon::File,
            Category::Links => Icon::Link2,
            Category::Audio => Icon::Music,
            Category::Voice => Icon::Mic,
        }
    }

    /// 聊天类分类：结果是对话。
    pub fn is_chat(self) -> bool {
        matches!(self, Category::Chats | Category::Channels | Category::Apps)
    }

    /// 媒体类分类允许空查询浏览最近内容。
    pub fn allows_empty_query(self) -> bool {
        matches!(
            self,
            Category::Media | Category::Files | Category::Audio | Category::Voice
        )
    }
}

/// 一条消息搜索结果（渲染所需的最小字段； messageResults）。
#[derive(Debug, Clone, Default)]
pub struct MessageRow {
    pub chat_id: i64,
    pub message_id: i64,
    pub chat_title: String,
    /// 所属私聊是已删除 / 空账户：头像画幽灵，不画标题首字母。
    pub deleted: bool,
    pub preview: String,
    pub date: i64,
    /// 头像渐变下标（所属对话的 accent）
    pub accent: u8,
    /// 所属会话的头像照片（会话缓存补；None 时只画渐变 + 首字母）
    pub photo: Option<AvatarPhoto>,
}

/// 公开帖子页签状态。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PostsState {
    #[default]
    Idle,
    PremiumRequired,
    LimitInfo,
    Loading,
    Results,
    Empty,
}

/// 公开帖子搜索的限额信息（publicPostSearchLimits 的展示子集）。
#[derive(Debug, Clone, Default)]
pub struct PostsUi {
    pub state: PostsState,
    pub remaining_free: i32,
    pub daily_free: i32,
    pub next_free_in: f64,
    pub star_count: i64,
    pub is_current_query_free: bool,
}

impl PostsUi {
    /// 当前查询还能免费用一次。
    pub fn can_search_free(&self) -> bool {
        self.remaining_free > 0 || self.is_current_query_free
    }
}

/// 面板需要的数据（App 侧的 GlobalSearch 投影）。
pub struct View<'a> {
    pub category: usize,
    pub highlight: Highlight,
    pub loading: bool,
    pub loading_more: bool,
    pub has_more: bool,
    pub query_empty: bool,
    pub sections: &'a [(String, Vec<ChatItem>)],
    pub messages: &'a [MessageRow],
    pub posts: &'a PostsUi,
    /// 帖子搜索限额是否已经拿到（决定按钮显示「搜索」还是「付费搜索」）。
    pub posts_limits_ready: bool,
}

/// 面板交互结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Category(usize),
    OpenChat(i64),
    OpenMessage(i64, i64),
    /// 公开帖子：用户点「搜索」/「付费搜索」。
    PostsSearch,
    /// 结果区滚到底：请求下一页。
    LoadMore,
    /// 公开帖子 Premium 引导页的订阅按钮（goPremium，egui 侧提示去设置）。
    PostsPremium,
}

/// 分类页签：画在页头里，与对话列表分组栏同高同款。
pub fn category_bar(ui: &mut Ui, view: &View, settings: &Settings) -> Option<usize> {
    let names: Vec<String> = Category::ALL
        .iter()
        .map(|category| {
            let (key, own) = category.label();
            crate::i18n::tr(key, own)
        })
        .collect();
    let tabs: Vec<folder_bar::Tab> = Category::ALL
        .iter()
        .zip(names.iter())
        .map(|(category, name)| folder_bar::Tab {
            label: name.as_str(),
            icon: category.icon(),
            badge: None,
        })
        .collect();
    // 分类页签恒显示图标（不受「显示分组图标」设置影响）。
    folder_bar::chat_bar(
        ui,
        &tabs,
        view.category,
        settings.folder_style,
        true,
        view.highlight,
        "chat_search_category",
        folder_bar::Width::Full,
    )
    .0
}

/// 结果滚动区：占满页头以下的内容区。
pub fn results_ui(ui: &mut Ui, view: &View, settings: &Settings) -> Action {
    let mut action = Action::None;
    let area = ui.available_rect_before_wrap();
    if area.height() < 8.0 {
        return action;
    }
    let mut host = ui.new_child(egui::UiBuilder::new().max_rect(area));
    host.set_clip_rect(area.intersect(ui.clip_rect()));
    let scroll_salt = ("chat_search_results", view.category);
    crate::ui::components::touch_scroll::prepare(&host, scroll_salt);
    let out = crate::ui::components::touch_scroll::vertical(scroll_salt)
        .auto_shrink([false, false])
        .show(&mut host, |ui| {
            ui.add_space(4.0);
            let content = results(ui, view, settings, &mut action);
            // ScrollArea 按 content_size 判断可滚范围：子区块自己排完，这里补齐高度。
            if content.height() > 0.0 {
                ui.allocate_space(Vec2::new(ui.available_width(), content.height()));
            }
            // 视口底部 80pt 以内算「滚到底」；内容不足一屏时也算。
            let at_bottom = ui.min_rect().bottom() <= ui.clip_rect().bottom() + 80.0;
            // 透明导航栏下结果铺到屏幕底边：末尾补上手势条高度，不改变补页判定。
            ui.add_space(crate::ui::bottom_scroll_pad(ui));
            at_bottom
        });
    // 滚到底自动补页（onResultsScroll：距底 80px 内）。
    if out.inner && view.has_more && !view.loading && !view.loading_more && action == Action::None {
        action = Action::LoadMore;
    }
    if view.loading || view.loading_more {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(80));
    }
    action
}

/// 结果区正文；返回内容矩形（给 ScrollArea 补高度）。
fn results(ui: &mut Ui, view: &View, settings: &Settings, action: &mut Action) -> Rect {
    let category = Category::from_index(view.category);
    let has_results = !view.sections.is_empty() || !view.messages.is_empty();

    // 帖子分类：Premium / 限额状态页优先于通用空态（postsState 分支）。
    if category == Category::Posts && view.posts.state != PostsState::Results {
        return posts_state(ui, view, action);
    }

    // 空查询提示：仅关键词类分类（链接等）；聊天类空查询显示最近，媒体类可空浏览。
    if view.query_empty
        && !category.is_chat()
        && !category.allows_empty_query()
        && category != Category::Posts
        && !has_results
        && !view.loading
    {
        return empty_state(ui, "输入关键词", "搜索消息、文件和链接");
    }

    // 加载中（还没有任何结果）：5 行骨架屏。
    if view.loading && !has_results {
        return skeleton(ui);
    }

    // 无结果。
    if !view.loading && !has_results {
        return empty_state(ui, "没有找到消息", "");
    }

    let start = ui.cursor().min;
    if category.is_chat() {
        for (title, chats) in view.sections {
            section_header(ui, title);
            for chat in chats {
                if chat_row(ui, chat, settings) {
                    *action = Action::OpenChat(chat.id);
                }
            }
        }
    } else {
        for row in view.messages {
            if message_row(ui, row, settings) {
                *action = Action::OpenMessage(row.chat_id, row.message_id);
            }
        }
    }
    if view.loading_more {
        // 翻页加载：指示器 + 文案（与资料页各标签的加载行同一套画法）。
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
        widgets::spinner_at(
            ui,
            Rect::from_center_size(
                Pos2::new(rect.center().x - 30.0, rect.center().y),
                Vec2::splat(16.0),
            ),
        );
        widgets::text(
            ui,
            Pos2::new(rect.center().x - 14.0, rect.center().y - 8.0),
            &crate::i18n::tr_own("加载中…"),
            12.0,
            theme::text_faint(),
        );
    }
    let bottom = ui.cursor().min.y;
    Rect::from_min_max(
        Pos2::new(start.x, start.y),
        Pos2::new(start.x + 1.0, bottom),
    )
}

/// 结果行的水平内边距：左 6 / 右 2。
fn row_rect(ui: &mut Ui, height: f32, sense: Sense) -> (Rect, egui::Response) {
    let width = (ui.available_width() - LIST_PAD_L - LIST_PAD_R).max(1.0);
    let (mut rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    rect = rect.translate(Vec2::new(LIST_PAD_L, 0.0));
    (rect, resp)
}

/// 分段标题：px-2.5 pt-2 pb-1 text-xs font-semibold（chatSections 标题）。
fn section_header(ui: &mut Ui, title: &str) {
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), SECTION_H), Sense::hover());
    crate::ui::components::emoji::paint_text(
        ui,
        Pos2::new(rect.left() + LIST_PAD_L + ROW_PAD, rect.top() + 8.0),
        title,
        12.0,
        theme::text_faint(),
    );
}

/// 聊天结果行（chatSections 里的 .chat-list-item）。
fn chat_row(ui: &mut Ui, chat: &ChatItem, settings: &Settings) -> bool {
    let (rect, resp) = row_rect(ui, CHAT_ROW_H, Sense::click());
    let body = Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.bottom() - 2.0));
    if resp.hovered() {
        ui.painter().rect_filled(body, 12.0, theme::list_hover());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let avatar = Rect::from_min_size(
        Pos2::new(body.left() + ROW_PAD, body.top() + ROW_PAD),
        Vec2::splat(CHAT_AVATAR),
    );
    if chat.deleted {
        // 已注销 / 空账户：搜索结果里的会话头像同样画幽灵图标。
        crate::ui::components::avatars::paint_deleted(ui, avatar, settings.avatar_radius);
    } else {
        crate::ui::components::avatars::paint(
            ui,
            avatar,
            &chat.title,
            chat.accent,
            chat.photo.as_ref(),
            settings.avatar_radius,
            chat.shows_online_dot(),
            Priority::High,
        );
    }
    let text_left = avatar.right() + ROW_PAD;
    let text_w = (body.right() - ROW_PAD - text_left).max(1.0);
    let title = ellipsize(ui, &chat.title, 14.0, text_w);
    crate::ui::components::emoji::paint_text(
        ui,
        Pos2::new(text_left, body.top() + 15.0),
        &title,
        14.0,
        theme::text_primary(),
    );
    let subtitle = ellipsize(ui, &chat_subtitle(chat), 12.0, text_w);
    crate::ui::components::emoji::paint_text(
        ui,
        Pos2::new(text_left, body.top() + 37.0),
        &subtitle,
        12.0,
        theme::text_muted(),
    );
    resp.clicked()
}

/// 消息结果行（消息类分类 / 公开帖子结果）。
fn message_row(ui: &mut Ui, row: &MessageRow, settings: &Settings) -> bool {
    let (rect, resp) = row_rect(ui, MESSAGE_ROW_H, Sense::click());
    let body = Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.bottom() - 2.0));
    if resp.hovered() {
        ui.painter().rect_filled(body, 12.0, theme::list_hover());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let avatar = Rect::from_min_size(
        Pos2::new(body.left() + ROW_PAD, body.top() + ROW_PAD),
        Vec2::splat(MESSAGE_AVATAR),
    );
    crate::ui::components::avatars::paint_account(
        ui,
        avatar,
        &row.chat_title,
        row.accent,
        row.photo.as_ref(),
        row.deleted,
        settings.avatar_radius,
        false,
        Priority::High,
    );
    let text_left = avatar.right() + ROW_PAD;
    let time = crate::data::text::clock_text(row.date);
    let time_w = crate::ui::components::emoji::measure_text(ui, &time, 12.0);
    let title_w = (body.right() - ROW_PAD - time_w - 8.0 - text_left).max(1.0);
    let title = ellipsize(ui, &row.chat_title, 14.0, title_w);
    crate::ui::components::emoji::paint_text(
        ui,
        Pos2::new(text_left, body.top() + ROW_PAD),
        &title,
        14.0,
        theme::text_primary(),
    );
    crate::ui::components::emoji::paint_text(
        ui,
        Pos2::new(body.right() - ROW_PAD - time_w, body.top() + ROW_PAD + 2.0),
        &time,
        12.0,
        theme::text_faint(),
    );
    let preview = ellipsize(
        ui,
        &row.preview,
        12.0,
        (body.right() - ROW_PAD - text_left).max(1.0),
    );
    crate::ui::components::emoji::paint_text(
        ui,
        Pos2::new(text_left, body.top() + ROW_PAD + 22.0),
        &preview,
        12.0,
        theme::text_muted(),
    );
    resp.clicked()
}

/// 对话类型副标题。
fn chat_subtitle(chat: &ChatItem) -> String {
    if chat.kind == ChatKind::Saved {
        return crate::i18n::tr("SavedMessages", "收藏夹");
    }
    match chat.kind {
        ChatKind::Private => crate::i18n::tr("TypePrivate", "私聊"),
        ChatKind::Secret => crate::i18n::tr("AccDescrSecretChat", "秘密聊天"),
        ChatKind::Bot => crate::i18n::tr("FilterBots", "机器人"),
        ChatKind::Channel => crate::i18n::tr("AccDescrChannel", "频道"),
        ChatKind::Group => crate::i18n::tr("AccDescrGroup", "群组"),
        ChatKind::Saved => crate::i18n::tr("SavedMessages", "收藏夹"),
    }
}

/// 空态：居中图标 + 两行文案（空态 / 无结果）。
fn empty_state(ui: &mut Ui, title: &str, hint: &str) -> Rect {
    let area = ui.max_rect();
    let start = ui.cursor().min;
    let center = Pos2::new(area.center().x, area.top() + area.height() * 0.42);
    let icon_rect = Rect::from_center_size(Pos2::new(center.x, center.y - 26.0), Vec2::splat(40.0));
    icons::paint(ui, Icon::Search, icon_rect, theme::text_faint());
    let title = crate::i18n::tr_own(title);
    let g = ui
        .painter()
        .layout_no_wrap(title, FontId::proportional(14.0), theme::text_muted());
    ui.painter().galley(
        Pos2::new(center.x - g.size().x * 0.5, center.y + 4.0),
        g,
        theme::text_muted(),
    );
    if !hint.is_empty() {
        let hint = crate::i18n::tr_own(hint);
        let g = ui
            .painter()
            .layout_no_wrap(hint, FontId::proportional(12.0), theme::text_faint());
        ui.painter().galley(
            Pos2::new(center.x - g.size().x * 0.5, center.y + 24.0),
            g,
            theme::text_faint(),
        );
    }
    Rect::from_min_max(start, Pos2::new(start.x + 1.0, area.bottom()))
}

/// 加载骨架：5 行圆形 + 两条灰条，透明度按 animate-pulse（2s 一循环）。
fn skeleton(ui: &mut Ui) -> Rect {
    let time = ui.input(|input| input.time) as f32;
    let pulse = 0.75 + 0.25 * (time * std::f32::consts::PI).cos();
    let bar = Color32::from_black_alpha((26.0 * pulse) as u8);
    let bar = if theme::is_dark() {
        Color32::from_white_alpha((28.0 * pulse) as u8)
    } else {
        bar
    };
    let start = ui.cursor().min;
    for _ in 0..5 {
        let (rect, _) = row_rect(ui, CHAT_ROW_H, Sense::hover());
        let body = Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.bottom() - 2.0));
        let avatar = Rect::from_min_size(
            Pos2::new(body.left() + ROW_PAD, body.top() + ROW_PAD),
            Vec2::splat(36.0),
        );
        ui.painter().circle_filled(avatar.center(), 18.0, bar);
        let left = avatar.right() + ROW_PAD;
        let title = Rect::from_min_size(
            Pos2::new(left, body.top() + 18.0),
            Vec2::new((body.width() - 100.0).max(40.0) * 0.75, 12.0),
        );
        ui.painter().rect_filled(title, 6.0, bar);
        let line = Rect::from_min_size(
            Pos2::new(left, body.top() + 38.0),
            Vec2::new((body.width() - 100.0).max(40.0) * 0.5, 10.0),
        );
        ui.painter().rect_filled(line, 5.0, bar);
    }
    let bottom = ui.cursor().min.y;
    Rect::from_min_max(start, Pos2::new(start.x + 1.0, bottom))
}

/// 公开帖子状态页（postsState 分支）。
fn posts_state(ui: &mut Ui, view: &View, action: &mut Action) -> Rect {
    let posts = view.posts;
    let start = ui.cursor().min;
    let area = ui.max_rect();
    match posts.state {
        PostsState::Loading => {
            skeleton(ui);
        }
        PostsState::Empty => {
            empty_state(ui, "没有找到帖子", "换个关键词再试试");
        }
        PostsState::PremiumRequired => {
            let center = Pos2::new(area.center().x, area.top() + area.height() * 0.36);
            let circle = Rect::from_center_size(center, Vec2::splat(56.0));
            ui.painter()
                .circle_filled(center, 28.0, theme::brand_softer());
            icons::paint(ui, Icon::Crown, circle.shrink(14.0), theme::brand());
            centered_text(
                ui,
                center.x,
                center.y + 40.0,
                "公开帖子",
                14.0,
                theme::text_primary(),
            );
            centered_text(
                ui,
                center.x,
                center.y + 62.0,
                "搜索频道和公开群组里的帖子",
                12.0,
                theme::text_muted(),
            );
            let (btn, _) = ui.allocate_exact_size(Vec2::new(0.0, 0.0), Sense::hover());
            let button = Rect::from_center_size(
                Pos2::new(center.x, center.y + 104.0),
                Vec2::new(96.0, 36.0),
            );
            if crate::ui::components::settings_kit::action_button_at(
                ui,
                button,
                "posts_premium",
                &crate::i18n::tr_own("订阅"),
                true,
            ) {
                *action = Action::PostsPremium;
            }
            let _ = btn;
            centered_text(
                ui,
                center.x,
                center.y + 134.0,
                "公开帖子搜索需要 Telegram Premium",
                12.0,
                theme::text_faint(),
            );
        }
        PostsState::Idle | PostsState::LimitInfo => {
            let center = Pos2::new(area.center().x, area.top() + area.height() * 0.34);
            let circle = Rect::from_center_size(center, Vec2::splat(56.0));
            ui.painter()
                .circle_filled(center, 28.0, theme::brand_softer());
            icons::paint(ui, Icon::FileText, circle.shrink(14.0), theme::brand());
            let out_of_quota = posts.remaining_free <= 0 && !posts.is_current_query_free;
            let title = if out_of_quota {
                crate::i18n::tr_own("免费次数已用完")
            } else {
                crate::i18n::tr("SearchPostsHeaderFound", "公开帖子")
            };
            centered_text(
                ui,
                center.x,
                center.y + 40.0,
                &title,
                14.0,
                theme::text_primary(),
            );
            let hint = if out_of_quota {
                crate::i18n::tr("SearchPostsLimitReachedText", "您每天只可以进行 {0} 次搜索")
                    .replacen("{0}", &posts.daily_free.max(0).to_string(), 1)
                    .replacen("{n}", &posts.daily_free.max(0).to_string(), 1)
            } else {
                crate::i18n::tr("SearchPostsText", "搜索频道和公开群组里的帖子").to_owned()
            };
            centered_text(
                ui,
                center.x,
                center.y + 62.0,
                &hint,
                12.0,
                theme::text_muted(),
            );

            // 免费次数 / 冷却提示。
            let note = if posts.can_search_free() {
                Some(
                    crate::i18n::tr("SearchPostsFreeSearches", "今天还剩下 {0} 次免费搜索。")
                        .replacen("{0}", &posts.remaining_free.to_string(), 1)
                        .replacen("{n}", &posts.remaining_free.to_string(), 1),
                )
            } else if posts.next_free_in > 0.0 {
                Some(
                    crate::i18n::tr("SearchPostsFreeSearchUnlocksIn", "{0} 后解锁免费搜索")
                        .replacen(
                            "{0}",
                            &crate::data::text::duration_text(posts.next_free_in as i32),
                            1,
                        )
                        .replacen(
                            "{n}",
                            &crate::data::text::duration_text(posts.next_free_in as i32),
                            1,
                        ),
                )
            } else {
                None
            };
            if let Some(note) = note {
                centered_text(
                    ui,
                    center.x,
                    center.y + 84.0,
                    &note,
                    12.0,
                    theme::text_faint(),
                );
            }

            // 按钮：无关键词时禁用；免费额度内是「搜索 关键词」，否则是付费搜索（三个分支）。
            let button_rect = Rect::from_center_size(
                Pos2::new(center.x, center.y + 122.0),
                Vec2::new(168.0, 36.0),
            );
            let label = if view.query_empty {
                crate::i18n::tr_own("搜索")
            } else if posts.can_search_free() {
                crate::i18n::tr("Search", "搜索").to_owned()
            } else {
                crate::i18n::tr("SearchPostsButtonPay", "花费 ⭐️{0} 搜索")
                    .replacen("{0}", &posts.star_count.max(0).to_string(), 1)
                    .replacen("{n}", &posts.star_count.max(0).to_string(), 1)
            };
            let enabled = !view.query_empty;
            let clicked = ui
                .interact(
                    button_rect,
                    ui.scope_id().with("posts_search_button"),
                    if enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                )
                .clicked();
            let fill = if !enabled {
                theme::segmented_track()
            } else if clicked || ui.rect_contains_pointer(button_rect) {
                theme::blend(theme::brand(), Color32::WHITE, 0.15)
            } else {
                theme::brand()
            };
            ui.painter().rect_filled(button_rect, 18.0, fill);
            let color = if enabled {
                theme::on_brand()
            } else {
                theme::text_faint()
            };
            let g = ui
                .painter()
                .layout_no_wrap(label, FontId::proportional(13.0), color);
            ui.painter().galley(
                Pos2::new(
                    button_rect.center().x - g.size().x * 0.5,
                    button_rect.center().y - g.size().y * 0.5,
                ),
                g,
                color,
            );
            if clicked && enabled {
                *action = Action::PostsSearch;
            }
        }
        PostsState::Results => {}
    }
    let bottom = ui.cursor().min.y.max(area.bottom());
    Rect::from_min_max(start, Pos2::new(start.x + 1.0, bottom))
}

/// 居中一行文字（搜索页空态 / 帖子状态页的小标题）。
fn centered_text(ui: &Ui, center_x: f32, y: f32, text: &str, size: f32, color: Color32) {
    let text = crate::i18n::tr_own(text);
    let g = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(size), color);
    ui.painter()
        .galley(Pos2::new(center_x - g.size().x * 0.5, y), g, color);
}

/// 单行截断（按 emoji 文本的实际宽度量，避免标题压到时间 / 按钮）。
fn ellipsize(ui: &Ui, text: &str, size: f32, max_w: f32) -> String {
    if max_w <= 1.0 {
        return String::new();
    }
    if crate::ui::components::emoji::measure_text(ui, text, size) <= max_w {
        return text.to_owned();
    }
    let ellipsis_w = crate::ui::components::emoji::measure_text(ui, "…", size);
    let mut out = String::new();
    for ch in text.chars() {
        out.push(ch);
        if crate::ui::components::emoji::measure_text(ui, &out, size) + ellipsis_w > max_w {
            out.pop();
            break;
        }
    }
    out.push('…');
    out
}

/// 搜索页 ↔ 常规列表的交叉淡入淡出。
///
/// 离开 0.1s、进入 0.14s，两段串行不重叠，位置完全不动（不做位移）。
/// 这里返回两侧各自的可见度；过渡期间两侧都不接受点击。
#[derive(Debug)]
pub struct Swap {
    target: bool,
    started: f64,
    settled: bool,
    /// 调试冻结进度（TD_SEARCH_ANIM，截图验收过渡中段；None = 正常播放）
    pub freeze: Option<f32>,
}

/// 一帧的过渡结果。
#[derive(Clone, Copy, Debug)]
pub struct SwapFrame {
    /// 常规列表（分组栏 + 会话列表）透明度
    pub normal: f32,
    /// 搜索页（分类栏 + 结果）透明度
    pub search: f32,
    /// 过渡完成后才接受点击（out-in：离开的那一侧已经不可交互）
    pub interactive: bool,
}

impl Default for Swap {
    fn default() -> Self {
        Self {
            target: false,
            started: 0.0,
            settled: true,
            freeze: None,
        }
    }
}

impl Swap {
    /// 目标态变化时重新开一段过渡；已经在该态则什么都不做。
    pub fn set_target(&mut self, target: bool, now: f64) {
        if target == self.target {
            return;
        }
        self.target = target;
        self.started = now;
        self.settled = false;
    }

    /// 是否还在过渡（调用方负责 request_repaint）。
    pub fn animating(&self) -> bool {
        !self.settled
    }

    pub fn tick(&mut self, now: f64) -> SwapFrame {
        const OUT: f64 = 0.10;
        const IN: f64 = 0.14;
        if let Some(progress) = self.freeze {
            // 调试钩子：0.42 之前是离开段（旧内容淡出），之后是进入段（新内容淡入）。
            let (leave, enter) = if progress <= 0.42 {
                (1.0 - progress / 0.42, 0.0)
            } else {
                (0.0, (progress - 0.42) / 0.58)
            };
            let (normal, search) = if self.target {
                (leave, enter)
            } else {
                (enter, leave)
            };
            return SwapFrame {
                normal,
                search,
                interactive: progress >= 0.999,
            };
        }
        if self.settled {
            return if self.target {
                SwapFrame {
                    normal: 0.0,
                    search: 1.0,
                    interactive: true,
                }
            } else {
                SwapFrame {
                    normal: 1.0,
                    search: 0.0,
                    interactive: true,
                }
            };
        }
        let elapsed = (now - self.started).max(0.0);
        if elapsed >= OUT + IN {
            self.settled = true;
            return self.tick(now);
        }
        let leave =
            1.0 - crate::ui::components::search_bar::ease_standard((elapsed / OUT).min(1.0) as f32);
        let enter = crate::ui::components::search_bar::ease_standard(
            ((elapsed - OUT).max(0.0) / IN).min(1.0) as f32,
        );
        let (normal, search) = if self.target {
            (leave, enter)
        } else {
            (enter, leave)
        };
        SwapFrame {
            normal,
            search,
            interactive: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_match_web_order() {
        assert_eq!(Category::ALL.len(), 9);
        assert_eq!(Category::Chats.index(), 0);
        assert_eq!(Category::Voice.index(), 8);
        assert!(Category::Chats.is_chat());
        assert!(!Category::Media.is_chat());
        assert!(Category::Media.allows_empty_query());
        assert!(!Category::Links.allows_empty_query());
    }

    #[test]
    fn posts_free_quota() {
        let mut posts = PostsUi::default();
        assert!(!posts.can_search_free());
        posts.remaining_free = 1;
        assert!(posts.can_search_free());
        posts.remaining_free = 0;
        posts.is_current_query_free = true;
        assert!(posts.can_search_free());
    }
}
