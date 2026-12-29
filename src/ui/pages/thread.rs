//! thread：频道帖子评论线程的绘制侧。
//!
//! 线程的业务状态（TDLib 请求、历史整理、发送、用户/会话补全）留在
//! `src/app/thread.rs`；这里只接收只读数据快照 + 本地 UI 状态，绘制完返回动作。
//!
//! 线程是「同一张对话页」的二级视图：布局必须和普通消息区同构——
//! 消息铺满整个 pane 并从页头 / 输入条背后滚过，页头是浮起的玻璃胶囊，
//! 输入条是浮起的输入胶囊，左右 12pt 内边距、底部 10pt 留白都复用
//! `message_view` / `message` 的常量。线程与普通会话唯一的外观差异：
//! 页头头像槽换成品牌色「回复」圆钮。

use eframe::egui::{self, Color32, RichText, Sense, Ui};

use crate::store::models::MessageView;
use crate::theme;
use crate::ui::pages::message::header::{self, HeaderAction, HeaderInfo};
use crate::ui::pages::message::header_menu::{self, ChatHeaderMenu};
use crate::ui::pages::message::input::{self, InputContext};
use crate::ui::pages::message::search::{self, SearchAction, SearchHit, SearchUiState};
use crate::ui::pages::message::{self, RowOpts};

/// 线程视图的只读数据快照（全部借用，组件不持有 App）。
pub struct ThreadData<'a> {
    /// 头部标题（`{count} 条评论` / `评论`）。
    pub title: &'a str,
    /// 头部副标题（频道名；空串时不画）。
    pub subtitle: &'a str,
    /// 连接异常时的页头状态文案（None = 已连接）。
    pub connection: Option<&'a str>,
    /// 频道根帖（线程里不再重复画评论条）。
    pub root: &'a MessageView,
    /// 评论区消息（不含根帖副本，按 id 升序）。
    pub comments: &'a [MessageView],
    /// 评论数（决定「讨论开始 / 暂无留言」提示）。
    pub reply_count: i32,
    /// 历史是否仍在加载（只在没有评论时显示 spinner）。
    pub loading: bool,
    /// 加载错误（只在没有评论时显示）。
    pub error: Option<&'a str>,
    /// 头像圆角百分比（设置 → 外观 → 聊天列表）。
    pub avatar_radius: u8,
    /// 气泡圆角（设置 → 外观 → 聊天页面），线程里的评论气泡与主列表同口径。
    pub bubble_radius: u8,
    /// 气泡四角对称。
    pub bubble_symmetrical: bool,
    /// 正文字号 / 缩放 / 媒体比例（与主列表同口径）。
    pub metrics: crate::ui::pages::message::BubbleMetrics,
    /// 根帖是否来自频道（决定贴文署名/头像规则）。
    pub channel_chat: bool,
    /// 频道是否开启署名（`supergroup.show_message_sender`）。
    pub show_sender_avatar: bool,
    /// 能否继续往下拉一页：还有更新的评论、没在拉、也不在失败冷却里。
    pub can_load_more: bool,
    /// 下一页正在路上（列表底部显示加载行）。
    pub loading_more: bool,
    /// 评论区（讨论组）是不是超级群：服务消息的加入 / 返回群组文案按它分档。
    pub supergroup_chat: bool,
    /// 当前账号 id（TDLib `Options.MyId`），服务消息区分「我」与「别人」用。
    pub self_user_id: i64,
}

/// 线程视图的本地 UI 状态，由 App 持有并传 `&mut`。
pub struct ThreadState<'a> {
    /// 输入条草稿。
    pub draft: &'a mut String,
    pub scroll_to_bottom: &'a mut bool,
    /// 线程内搜索条 / 结果（与普通会话同一套 SearchUiState）。
    pub search: &'a mut SearchUiState,
    /// 下一帧要滚动到的那条消息（搜索结果 / 引用跳转），滚到后清零。
    pub scroll_to_message: &'a mut Option<i64>,
    /// 输入区「发送身份」选择器状态（线程页与普通会话共用一份）。
    pub sender_picker: &'a mut crate::ui::pages::message::sender_picker::SenderPickerState,
    /// 本帧绘制后是否贴在评论区末尾（新评论到达时靠它决定要不要跟随滚动）。
    pub at_bottom: &'a mut bool,
    /// 本帧滚到了已加载末尾且还能拉：App 据此发下一页请求（线程往下读）。
    pub load_more: &'a mut bool,
}

/// 线程视图动作：组件唯一的输出方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadAction {
    /// 返回频道消息区（清线程状态由 App 处理）。
    Back,
    /// 发送草稿里的评论（发送请求由 App 处理）。
    Send,
    /// 页头「更多」：打开频道资料页（与普通会话页头的更多一致）。
    OpenProfile,
}

/// 渲染整页：消息列表（根帖 + 提示 + 评论）→ 页头胶囊 → 搜索 → 输入胶囊。
///
/// 与 `message_view::show` 同构：消息列表先画在整块 pane 上，页头 / 输入条
/// 随后作为浮层盖在它上面，因此滚动时消息会从胶囊背后穿过（磨砂玻璃生效）。
pub fn show(ui: &mut Ui, state: &mut ThreadState<'_>, data: &ThreadData<'_>) -> Vec<ThreadAction> {
    let mut actions = Vec::new();
    // 线程内搜索同样把命中词交给正文排版（评论正文里也标高亮，方便定位）。
    let chat_highlight = (state.search.open && !state.search.submitted_query.is_empty())
        .then_some(state.search.submitted_query.as_str());
    search::set_chat_highlight(ui.ctx(), chat_highlight);
    // 顶栏「更多」菜单的判定状态：线程页的频道与普通消息区用同一套菜单（状态由 App 登记）。
    let chat_menu_state = header_menu::state(ui.ctx())
        .unwrap_or_else(|| header_menu::ChatMenuState::new(header_menu::ChatMenuKind::Channel, 0));
    let pane = ui.available_rect_before_wrap();
    // 线程输入条只换占位文案，其余几何与普通输入条一致。
    let input_context = InputContext {
        placeholder: Some(crate::i18n::tr_owned("own.common.write_a_comment")),
        session_key: -data.root.id,
        ..InputContext::default()
    };
    let composer_h = input::height_for_context(ui, state.draft, false, &input_context);
    // 透明导航栏 / 手势条：评论仍画到屏幕底边，输入胶囊停在安全区上方。
    let bottom_safe = crate::ui::bottom_safe_inset(ui.ctx(), pane.bottom());
    let bottom_inset = composer_h + bottom_safe;
    let top_inset = header::BAND_H;
    let opts = RowOpts {
        show_sender_name: true,
        supergroup_chat: false,
        self_user_id: data.self_user_id,
        channel_chat: data.channel_chat,
        show_sender_avatar: data.show_sender_avatar,
        // 评论区（讨论组）可能是超级群：群成员要靠头像区分，始终保留头像列。
        show_avatar_column: true,
        avatar_radius: data.avatar_radius,
        bubble_radius: data.bubble_radius,
        bubble_symmetrical: data.bubble_symmetrical,
        metrics: data.metrics,
        // 线程本身就是评论区：根帖的评论条已在传入前清掉，评论消息不画入口。
        comments_allowed: false,
        // 评论区不是私聊，壁纸卡片不出按钮（群组 / 频道里没有「对方」）。
        chat_background_id: 0,
        private_chat: false,
        secret_chat: false,
        peer_set_chat_background: true,
        always_show_sender_name: false,
    };
    // 评论区来自讨论组（普通超级群）：名字按群成员规则显示，不受频道贴文限制。
    let comment_opts = RowOpts {
        supergroup_chat: data.supergroup_chat,
        channel_chat: false,
        ..opts
    };

    // ---------------------------------------------------------------- 消息列表
    // 和普通消息区一样：滚动区铺满整块 pane，页头 / 输入条都是浮层。
    let mut messages_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(pane)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let stick_to_bottom = *state.scroll_to_bottom;
    let requested_jump = *state.scroll_to_message;
    let mut jumped = false;
    // 本帧画出来的行矩形：搜索结果 / 引用跳转只滚到已经存在的消息。
    let mut row_rects: Vec<(i64, egui::Rect)> = Vec::new();
    let scroll_salt = ("comment-thread-scroll", data.root.id);
    // 线程内搜索面板展开时，评论滚动区不吃落在面板上的滚轮 / 拖拽（同会话页规则）。
    let search_overlay = state.search.overlay_rect;
    let overlay_hovered = state.search.open
        && !state.search.results_collapsed
        && search_overlay.is_some_and(|rect| {
            ui.ctx()
                .input(|input| input.pointer.interact_pos())
                .is_some_and(|pos| rect.contains(pos))
        });
    let scroll_source = if overlay_hovered {
        egui::scroll_area::ScrollSource {
            mouse_wheel: false,
            ..Default::default()
        }
    } else {
        egui::scroll_area::ScrollSource::default()
    };
    crate::ui::components::touch_scroll::prepare_excluding(&messages_ui, scroll_salt, |start| {
        state
            .search
            .open
            .then_some(search_overlay)
            .flatten()
            .is_some_and(|rect| rect.contains(start))
            || input::composer_touch::captures_touch(ui.ctx(), start)
    });
    let scroll_output = crate::ui::components::touch_scroll::vertical(scroll_salt)
        .scroll_source(scroll_source)
        .max_height(pane.height().max(80.0))
        .auto_shrink([false, false])
        .stick_to_bottom(stick_to_bottom)
        .show(&mut messages_ui, |ui| {
            // 顶部浮层（页头胶囊）的留白随内容滚走：停在最顶上时根帖在胶囊下方。
            ui.add_space(top_inset);
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: message::LIST_PAD_X as i8,
                    right: message::LIST_PAD_X as i8,
                    top: 0,
                    // 末尾留白：贴底时最后一条评论不贴着输入条裁剪区。
                    bottom: message::LIST_PAD_BOTTOM as i8,
                })
                .show(ui, |ui| {
                    let mut root = data.root.clone();
                    // 线程里不再重复画评论条（避免点自己又进同一线程）。
                    root.reply_info = None;
                    let before = ui.cursor().min.y;
                    message::row(ui, &root, message::Neighbors::default(), opts);
                    row_rects.push((
                        root.id,
                        egui::Rect::from_min_max(
                            egui::pos2(ui.min_rect().left(), before),
                            egui::pos2(ui.min_rect().right(), ui.cursor().min.y),
                        ),
                    ));
                    // 没有评论 `Strings.NoComments`，有评论 `Strings.DiscussionStarted`）。
                    // 在 语言包里并不存在，换语言后永远显示硬编码中文。
                    let notice_text = if data.reply_count > 0 {
                        crate::i18n::tr("DiscussionStarted", "讨论开始")
                    } else {
                        crate::i18n::tr("NoComments", "暂无留言")
                    };
                    notice(ui, &notice_text);
                    crate::ui::pages::message::rows_reporting_rects(
                        ui,
                        data.comments,
                        comment_opts,
                        &mut |id, rect| row_rects.push((id, rect)),
                    );
                    if data.loading && data.comments.is_empty() {
                        ui.add_space(24.0);
                        crate::ui::components::widgets::spinner(ui, 24.0);
                    }
                    if let Some(error) = data.error.filter(|_| data.comments.is_empty()) {
                        ui.add_space(12.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(error).size(13.0).color(theme::error()));
                        });
                    }
                    if data.loading_more {
                        // 下一页在路上：列表末尾给一行加载指示（线程是往下翻的）。
                        ui.add_space(12.0);
                        ui.vertical_centered(|ui| {
                            crate::ui::components::widgets::spinner(ui, 18.0);
                        });
                    }
                    ui.add_space(6.0);
                    // 需要跳转（搜索结果 / 引用块）：已经在场的行直接滚到视口中间。
                    if let Some(id) = requested_jump {
                        if let Some((_, rect)) = row_rects.iter().find(|(row_id, _)| *row_id == id)
                        {
                            ui.scroll_to_rect(*rect, Some(egui::Align::Center));
                            jumped = true;
                        }
                    }
                });
            ui.add_space(bottom_inset);
        });
    // 评论区是否贴在末尾：新评论到达时只有「本来就在底部」才跟随滚动
    // （与普通会话的 at_bottom 同一判定口径，容差 24pt）。
    let max_scroll = (scroll_output.content_size.y - scroll_output.inner_rect.height()).max(0.0);
    *state.at_bottom = scroll_output.state.clamped_offset().y >= max_scroll - 24.0;
    *state.scroll_to_bottom = false;
    // 滚到已加载末尾就继续拉下一页：线程从第一条评论往下读，加载方向朝下。
    *state.load_more = *state.at_bottom && data.can_load_more;
    if jumped {
        *state.scroll_to_message = None;
    }

    // 页头所在浮层带：带内空白处挡掉消息点击（胶囊下能看到气泡，但不该点中）。
    let header_band =
        egui::Rect::from_min_max(pane.min, egui::pos2(pane.right(), pane.top() + top_inset));
    let _ = crate::ui::components::touch::block_rect(
        ui,
        header_band,
        ui.scope_id().with("thread_header_band_block"),
    );

    // ---------------------------------------------------------------- 页头胶囊
    // 与普通会话页头完全同一套几何与布局（返回钮 + 头像槽 + 标题/副标题 + 搜索/更多），
    // 只把头像换成「回复」圆钮。
    let info = HeaderInfo {
        title: data.title,
        subtitle: data.subtitle,
        connection: data.connection,
        accent: 0,
        online: false,
        deleted: false,
        kind: crate::store::models::ChatKind::Group,
        avatar_radius: data.avatar_radius,
        photo: None,
        topic_avatar: None,
        left_inset: 0.0,
        topic_button: false,
        topic_button_active: false,
        thread: true,
    };
    match header::header(ui, &info) {
        HeaderAction::Back => {
            // 搜索条开着时先收搜索条，再退出线程（与普通会话页的返回一致）。
            if state.search.open {
                state.search.close();
            } else {
                actions.push(ThreadAction::Back);
            }
        }
        HeaderAction::Search => {
            if state.search.open {
                if state.search.results_collapsed {
                    state.search.expand_results();
                } else {
                    state.search.close();
                }
            } else {
                state.search.open(None);
            }
        }
        // 线程里「更多」= 弹会话操作菜单（与普通会话页同一条链路；频道资料页改由点标题进入）。
        HeaderAction::More(anchor) => {
            ChatHeaderMenu.toggle(ui.ctx(), &chat_menu_state, anchor);
        }
        HeaderAction::Profile => actions.push(ThreadAction::OpenProfile),
        HeaderAction::Topics | HeaderAction::None => {}
    }

    // 顶栏「更多」菜单：本帧渲染面板；被点的条目进 ctx 队列，由 App 统一分发
    // （会话页与线程页共用一条链路，见 src/app/ui_messages.rs）。
    ChatHeaderMenu.show(ui.ctx());

    // ---------------------------------------------------------------- 线程内搜索
    // 只搜已经加载的评论（线程按页往下拉，窗口里是第一条评论起的连续一段）：
    // 和普通会话搜索同一个搜索条，命中后用行矩形直接滚过去，不触发 TDLib 请求。
    if state.search.open {
        let action = search::bar(ui, state.search, search::BarOptions::default());
        match action {
            SearchAction::QueryChanged => refresh_search_hits(state.search, data.comments),
            SearchAction::Submit => {
                state.search.submit();
                refresh_search_hits(state.search, data.comments);
            }
            SearchAction::Previous | SearchAction::Next => {
                if let Some(id) = state.search.selected_hit().map(|hit| hit.message_id) {
                    *state.scroll_to_message = Some(id);
                }
            }
            SearchAction::Close
            | SearchAction::None
            | SearchAction::Select(_)
            | SearchAction::CriteriaChanged
            | SearchAction::JumpToDate => {}
        }
        let result_action = search::results(ui, state.search, search::panel_height(pane.height()));
        if let SearchAction::Select(id) = result_action {
            *state.scroll_to_message = Some(id);
        }
    }

    // ---------------------------------------------------------------- 输入胶囊
    // 与普通消息区同构：底部浮层带不铺底色，输入胶囊浮在壁纸上、消息从背后穿过。
    // 输入胶囊停在系统导航栏 / 手势条上方，导航栏后面继续透出评论与壁纸。
    let band_bottom = pane.bottom() - bottom_safe;
    let band = egui::Rect::from_min_max(
        egui::pos2(pane.left(), band_bottom - composer_h),
        egui::pos2(pane.right(), band_bottom),
    );
    crate::ui::components::toast::set_bottom_chrome(ui.ctx(), band);
    let mut band_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(band)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let _ = crate::ui::components::touch::block_rect(
        &band_ui,
        band,
        band_ui.scope_id().with("thread_bottom_band_block"),
    );
    let outcome = input::bar_with_context(
        &mut band_ui,
        state.draft,
        false,
        &input_context,
        state.sender_picker,
    );
    if outcome.send {
        actions.push(ThreadAction::Send);
    }
    actions
}

/// 线程内本地搜索命中：用评论正文（引用块同款预览文案）做大小写不敏感的字面匹配。
fn refresh_search_hits(state: &mut SearchUiState, comments: &[MessageView]) {
    let query = state.query.trim().to_owned();
    state.pending = false;
    state.hits.clear();
    state.selected = None;
    if query.is_empty() {
        return;
    }
    for comment in comments {
        let preview = crate::store::message::reply_preview_text(comment);
        let ranges = search::match_ranges(&preview, &query);
        if ranges.is_empty() {
            continue;
        }
        state.hits.push(SearchHit {
            message_id: comment.id,
            preview,
            ranges,
            sender: comment.sender.clone(),
            date: comment.date,
            accent: comment.accent,
            photo: comment.sender_photo.clone(),
            deleted: comment.sender_deleted,
        });
    }
    state.selected = if state.hits.is_empty() { None } else { Some(0) };
}

/// 根帖与评论区之间的居中胶囊提示（「讨论开始」/「暂无留言」）。
pub fn notice(ui: &mut Ui, text: &str) {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(12.0),
        theme::text_muted(),
    );
    let pad = 10.0;
    let pill = egui::vec2(galley.size().x + pad * 2.0, galley.size().y + 8.0);
    let (row, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), pill.y + 4.0),
        Sense::hover(),
    );
    let center = egui::pos2(row.center().x, row.center().y);
    let rect = egui::Rect::from_center_size(center, pill);
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(255), theme::notice_surface());
    ui.painter().galley(
        egui::pos2(rect.left() + pad, rect.center().y - galley.size().y * 0.5),
        galley,
        Color32::PLACEHOLDER,
    );
    ui.add_space(2.0);
}
