//! 置顶消息页：消息区内的二级视图（进入后整块替换会话页，没有输入条）。
//!
//! 页头直接复用消息页页头（`message::header::header`）：同一套 64pt 玻璃胶囊
//! （返回钮 + 头像槽 + 标题 / 副标题 + 搜索 / 更多）。
//! 页头每个按钮都接真实行为（V2）：
//! - 返回 / Esc → 回会话页；
//! - 搜索 → 置顶页没有自己的搜索条，交给会话页的消息搜索（App 关页后打开）；
//! - 更多 → 会话操作菜单（与消息页同一份 `header_menu` 状态与分发链路）；
//! - 点头像 / 标题 → 会话资料页。
//!
//! 本模块只画 + 返回动作；开关、选中与跳转在 `App::pinned_*`（src/app/chats.rs）。

use eframe::egui::{self, Align, Layout, Pos2, Rect, Ui};

use crate::store::message::MessageView;
use crate::theme;
use crate::ui::pages::message::header::{self, HeaderAction, HeaderInfo};
use crate::ui::pages::message::header_menu::{self, ChatHeaderMenu};
use crate::ui::pages::message::{self, RowOpts};

/// 页面只读数据快照（App 每帧投影一次，全部借用）。
pub struct PinnedPageData<'a> {
    /// 当前会话 id：滚动位置按它分桶，切会话不会沿用上一页的偏移。
    pub chat_id: i64,
    /// 本次打开的代号：每次打开页面自增，滚动位置随打开重置。
    pub generation: u64,
    /// 复用的消息页页头数据：标题 = 会话名，副标题 = 置顶数量。
    pub header: HeaderInfo<'a>,
    /// 全部置顶消息，按消息 id 正序（旧 → 新）；页面打开时停在最新一条。
    pub messages: &'a [MessageView],
    /// 内容仍在加载（只在没有消息时显示加载指示）。
    pub loading: bool,
    /// 消息行排版选项（与会话页同一套：头像列 / 发送者名 / 壁纸卡片）。
    pub opts: RowOpts,
    /// 顶栏「更多」菜单状态（与消息页同一份，条目按会话类型 / 权限生成）。
    pub menu: header_menu::ChatMenuState,
}

/// 页面动作：组件唯一的输出方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinnedPageOutcome {
    /// 本帧没有动作。
    None,
    /// 返回会话页（页头返回钮 / Esc）。
    Back,
    /// 点选一条置顶消息：App 关闭页面并定位到该消息。
    Select(i64),
    /// 页头「搜索」：交给会话页的消息搜索（置顶页不另做一套搜索条）。
    Search,
    /// 点头像 / 标题：打开会话资料页。
    OpenProfile,
}

/// 绘制整页：复用的消息页页头 + 整页置顶消息列表；返回本帧动作。
pub fn show(ui: &mut Ui, data: &PinnedPageData<'_>) -> PinnedPageOutcome {
    // Esc 退回会话页：与返回钮同一个动作（置顶页没有搜索条，不抢别的 Esc）。
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        return PinnedPageOutcome::Back;
    }
    // 顶栏「更多」菜单：先登记本帧判定状态，面板同帧画出来（与消息页同一套）。
    header_menu::set_state(ui.ctx(), data.menu);
    let mut outcome = PinnedPageOutcome::None;
    match header::header(ui, &data.header) {
        HeaderAction::Back => outcome = PinnedPageOutcome::Back,
        HeaderAction::Search => outcome = PinnedPageOutcome::Search,
        HeaderAction::Profile => outcome = PinnedPageOutcome::OpenProfile,
        HeaderAction::More(anchor) => {
            // 面板在这里画，被点的条目由 App 的 `take_pending` 统一分发。
            ChatHeaderMenu.toggle(ui.ctx(), &data.menu, anchor);
        }
        HeaderAction::Topics | HeaderAction::None => {}
    }
    ChatHeaderMenu.show(ui.ctx());

    // 页头浮层带下沿才是列表：消息只在自己的滚动区里滚。
    let list_rect = Rect::from_min_max(
        Pos2::new(ui.max_rect().left(), ui.cursor().top()),
        ui.available_rect_before_wrap().max,
    );

    let mut row_rects: Vec<(i64, Rect)> = Vec::new();
    let mut list_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(list_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    let scroll_salt = ("pinned-page", data.chat_id, data.generation);
    crate::ui::components::touch_scroll::prepare(&list_ui, scroll_salt);
    crate::ui::components::touch_scroll::vertical(scroll_salt)
        .max_height(list_rect.height().max(80.0))
        .auto_shrink([false, false])
        // 置顶列表按聊天顺序（旧 → 新）排：打开时贴住底部 = 最新一条置顶。
        .stick_to_bottom(true)
        .show(&mut list_ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: message::LIST_PAD_X as i8,
                    right: message::LIST_PAD_X as i8,
                    top: 8,
                    bottom: message::LIST_PAD_BOTTOM as i8,
                })
                .show(ui, |ui| {
                    if data.messages.is_empty() {
                        empty_state(ui, data.loading);
                        return;
                    }
                    let mut prev: Option<&MessageView> = None;
                    for (index, message) in data.messages.iter().enumerate() {
                        let before = ui.cursor().min.y;
                        // 置顶页没有未读分隔：分组边界只看相邻消息本身。
                        let nbrs = message::Neighbors {
                            prev,
                            next: data.messages.get(index + 1),
                            ..message::Neighbors::default()
                        };
                        message::row(ui, message, nbrs, data.opts);
                        row_rects.push((
                            message.id,
                            Rect::from_min_max(
                                Pos2::new(ui.min_rect().left(), before),
                                Pos2::new(ui.min_rect().right(), ui.cursor().min.y),
                            ),
                        ));
                        prev = Some(message);
                    }
                });
            ui.add_space(crate::ui::bottom_scroll_pad(ui));
        });
    drop(list_ui);

    // 页头动作优先：点了返回 / 搜索 / 资料页就不再消费行点击。
    if outcome != PinnedPageOutcome::None {
        return outcome;
    }
    match clicked_row(ui, &row_rects) {
        Some(id) => PinnedPageOutcome::Select(id),
        None => PinnedPageOutcome::None,
    }
}

/// 空 / 加载态：置顶数量已经回来、内容还没到时显示加载指示。
fn empty_state(ui: &mut Ui, loading: bool) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        if loading {
            crate::ui::components::widgets::spinner(ui, 24.0);
        } else {
            ui.label(
                egui::RichText::new(crate::i18n::tr("PinnedMessages", "置顶消息"))
                    .size(14.0)
                    .color(theme::text_muted()),
            );
        }
    });
}

/// 本帧点在哪一条上：返回要跳转的消息 id。
///
/// 消息行内部的控件（图片 / 视频 / 链接 / 内联按钮 / 头像）注册在整行之前，整行只能
/// 用 hover sense 的覆盖层（带 click 会把这些点击全部吞掉，见 `message::rows_impl`
/// 同一处注释）；因此这里用「本帧有没有别的控件吃掉这次主键点击」来判定：
/// 没有控件吃到，才把这次点击当作「点条目 → 跳到该消息」。
fn clicked_row(ui: &Ui, rows: &[(i64, Rect)]) -> Option<i64> {
    if !ui.input(|input| input.pointer.primary_clicked()) {
        return None;
    }
    let pos = ui.input(|input| input.pointer.interact_pos())?;
    let consumed = ui
        .ctx()
        .interaction_snapshot(|snapshot| snapshot.clicked.is_some());
    picked_row(rows, pos, consumed)
}

/// 纯判定：点击落点 `pos` 命中哪一行（`consumed` = 已有控件吃掉这次点击）。
fn picked_row(rows: &[(i64, Rect)], pos: Pos2, consumed: bool) -> Option<i64> {
    if consumed {
        return None;
    }
    rows.iter()
        .rev()
        .find(|(_, rect)| rect.contains(pos))
        .map(|(id, _)| *id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i64, top: f32, bottom: f32) -> (i64, Rect) {
        (
            id,
            Rect::from_min_max(Pos2::new(0.0, top), Pos2::new(320.0, bottom)),
        )
    }

    #[test]
    fn row_click_picks_the_row_under_the_pointer() {
        let rows = vec![row(10, 0.0, 60.0), row(20, 60.0, 120.0)];
        assert_eq!(picked_row(&rows, Pos2::new(40.0, 30.0), false), Some(10));
        assert_eq!(picked_row(&rows, Pos2::new(40.0, 90.0), false), Some(20));
        // 行与行之间没有缝：边界点归上一行（上边界含、下边界不含）。
        assert_eq!(picked_row(&rows, Pos2::new(40.0, 60.0), false), Some(20));
        // 列表外的空白不跳。
        assert_eq!(picked_row(&rows, Pos2::new(40.0, 200.0), false), None);
        assert_eq!(picked_row(&rows, Pos2::new(400.0, 30.0), false), None);
        assert_eq!(picked_row(&[], Pos2::new(40.0, 30.0), false), None);
    }

    #[test]
    fn inner_widget_click_does_not_jump() {
        let rows = vec![row(10, 0.0, 60.0)];
        // 图片 / 链接 / 内联按钮吃掉了这次点击：整行不跳，交给控件自己处理。
        assert_eq!(picked_row(&rows, Pos2::new(40.0, 30.0), true), None);
    }

    fn render(messages: &[MessageView], loading: bool) -> PinnedPageOutcome {
        // 页头复用消息页组件：这里给一份最小的 HeaderInfo（群聊 + 置顶数量副标题）。
        let header = HeaderInfo {
            title: "置顶测试群",
            subtitle: "2 条置顶消息",
            connection: None,
            accent: 0,
            online: false,
            deleted: false,
            kind: crate::store::models::ChatKind::Group,
            avatar_radius: 50,
            photo: None,
            topic_avatar: None,
            left_inset: 0.0,
            topic_button: false,
            topic_button_active: false,
            thread: false,
        };
        let data = PinnedPageData {
            chat_id: 7,
            generation: 1,
            header,
            messages,
            loading,
            opts: RowOpts::default(),
            menu: header_menu::ChatMenuState::new(header_menu::ChatMenuKind::Supergroup, 7),
        };
        let ctx = egui::Context::default();
        let mut outcome = PinnedPageOutcome::None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 720.0))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    outcome = show(ui, &data);
                });
            },
        );
        output.textures_delta.clear();
        outcome
    }

    /// 整页在无窗口环境能画出来：复用的页头 + 完整消息行 + 空 / 加载态，不 panic。
    #[test]
    fn pinned_page_renders_headlessly() {
        let messages = vec![
            MessageView {
                id: 10,
                date: 1_700_000_000,
                ..Default::default()
            },
            MessageView {
                id: 11,
                date: 1_700_000_100,
                ..Default::default()
            },
        ];
        assert_eq!(render(&messages, false), PinnedPageOutcome::None);
        // 数量已经回来、消息还在路上：只画加载指示。
        assert_eq!(render(&[], true), PinnedPageOutcome::None);
        // 一条都没有（理论上页面不会打开）：空态也不能 panic。
        assert_eq!(render(&[], false), PinnedPageOutcome::None);
    }
}
