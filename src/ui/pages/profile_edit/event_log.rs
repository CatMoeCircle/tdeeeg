//! 近期操作页：聊天式时间线（居中动作胶囊 + 左对齐消息卡片）、搜索、筛选与向上加载。

use std::time::Duration;

use eframe::egui::{
    self, Align, CornerRadius, CursorIcon, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind,
    Ui, Vec2,
};

use crate::store::models::AvatarPhoto;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use crate::ui::components::touch_scroll;
use crate::ui::components::widgets;
use crate::ui::pages::message;

use super::motion;
use super::prims::{
    self, app_card, empty_hint, error_row, loading_skeleton, row_divider, row_hover, section_head,
};
use super::state::{GroupEditAction, GroupEditOutcome, GroupEditState};
use super::types::{EventLogFilters, GroupEditData};

/// 相邻两条事件之间的垂直间距（服务消息 / 消息卡片）。
const EVENT_ITEM_GAP: f32 = 10.0;
/// 搜索输入防抖：停止键入后再发服务端查询。
const SEARCH_DEBOUNCE_SECS: f64 = 0.35;

/// 当前筛选与管理员选择是否等同「全部操作」（页头副标题与筛选按钮高亮共用）。
pub(super) fn filters_all_for_summary(filters: &EventLogFilters, channel: bool) -> bool {
    let visible = filters.message_edits
        && filters.message_deletions
        && filters.message_pins
        && filters.member_promotions
        && filters.member_joins
        && filters.member_leaves
        && filters.info_changes
        && filters.invite_link_changes
        && filters.video_chat_changes
        && (channel || (filters.member_restrictions && filters.member_tag_changes));
    visible
}

/// 近期操作页入口。
pub(super) fn event_log_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let compact = motion::layout_class(ui) == super::motion::LayoutClass::Compact;
    let padding = if compact { 12.0 } else { 24.0 };
    let width = ui.available_width();
    let content_w = (width - padding * 2.0).max(1.0).min(prims::CONTENT_MAX);
    let offset = ((width - content_w) * 0.5).max(0.0);
    let height = ui.available_height().max(120.0);
    let list_h = (height - 44.0 - 12.0).max(60.0);

    ui.spacing_mut().item_spacing.x = 0.0;
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.horizontal_top(|ui| {
        ui.add_space(offset);
        ui.vertical(|ui| {
            ui.set_width(content_w);
            ui.set_max_width(content_w);
            ui.set_min_height(height);
            ui.spacing_mut().item_spacing.y = 0.0;
            event_toolbar(ui, data, state, out, content_w);
            ui.add_space(12.0);
            event_list(ui, data, state, out, content_w, list_h);
        });
    });

    event_filter_dialog(ui.ctx(), data, state, out);

    // 事件卡片里的点击事件只保留资料页 / 外链两种安全动作：其余（反应、投票、
    // 内联键盘等）不能落到当前聊天的同名消息 id 上，这里就地消化。
    for event in message::take_events(ui.ctx()) {
        match event {
            message::MessageUiEvent::SenderProfile { sender_id } if sender_id > 0 => {
                out.push(GroupEditAction::OpenMemberProfile(sender_id));
            }
            message::MessageUiEvent::OpenLink(target) => {
                out.push(GroupEditAction::OpenLink(target));
            }
            _ => {}
        }
    }
}

/// 顶部工具栏：服务端搜索（防抖）+ 筛选按钮。
fn event_toolbar(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
    width: f32,
) {
    let (toolbar, _) = ui.allocate_exact_size(Vec2::new(width, 44.0), Sense::hover());
    let filter_w = 44.0;
    let gap = 10.0;
    let search_w = (width - filter_w - gap).max(120.0);
    let search_rect = Rect::from_min_size(toolbar.min, Vec2::new(search_w, 44.0));
    let mut search_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(search_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let changed = prims::search_field(
        &mut search_ui,
        &mut state.event_search,
        &crate::i18n::tr("Search", "Search"),
        ("event_log_search", data.chat_id),
    );
    drop(search_ui);

    let now = ui.input(|input| input.time);
    if changed {
        state.event_search_due = Some(now + SEARCH_DEBOUNCE_SECS);
    }
    if let Some(due) = state.event_search_due {
        if now >= due {
            state.event_search_due = None;
            let query = state.event_search.trim().to_owned();
            if query != state.event_search_applied {
                out.push(GroupEditAction::SetEventQuery(query));
            }
        } else {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64((due - now).max(0.01)));
        }
    }

    let filter_rect = Rect::from_min_size(
        Pos2::new(search_rect.right() + gap, toolbar.top()),
        Vec2::splat(filter_w),
    );
    let filter_resp = ui.interact(
        filter_rect,
        ui.scope_id().with(("event_filter_open", data.chat_id)),
        Sense::click(),
    );
    let filter_hover = motion::hover_amount(ui.ctx(), &filter_resp, true);
    let all_on = filters_all_for_summary(&state.event_filters_applied, data.kind.is_channel())
        && state.event_filter_users_applied.is_empty();
    ui.painter().rect_filled(
        filter_rect,
        CornerRadius::same(14),
        theme::blend(theme::card_bg(), row_hover(), filter_hover),
    );
    ui.painter().rect_stroke(
        filter_rect,
        CornerRadius::same(14),
        Stroke::new(
            1.0,
            if !all_on {
                theme::brand()
            } else {
                theme::divider()
            },
        ),
        StrokeKind::Inside,
    );
    icons::paint(
        ui,
        Icon::List,
        Rect::from_center_size(filter_rect.center(), Vec2::splat(20.0)),
        if !all_on {
            theme::brand()
        } else {
            theme::text_muted()
        },
    );
    if !all_on {
        ui.painter().circle_filled(
            Pos2::new(filter_rect.right() - 10.0, filter_rect.top() + 10.0),
            3.5,
            theme::brand(),
        );
    }
    if filter_resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if filter_resp.clicked() {
        state.event_filters = state.event_filters_applied.clone();
        state.event_filter_users = if state.event_filter_users_applied.is_empty() {
            data.admins.iter().map(|admin| admin.id).collect()
        } else {
            state.event_filter_users_applied.clone()
        };
        state.event_filters_open = true;
    }
}

/// 消息列表滚动区：最新在底部，向上滚到顶自动补更早一页并锚住原首条。
fn event_list(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
    width: f32,
    list_h: f32,
) {
    let loading_initial = data.loading && data.event_log.is_empty();
    let scroll_salt = ("group_edit_event_log_scroll", data.chat_id);
    let list_rect = Rect::from_min_size(ui.cursor().min, Vec2::new(width, list_h));
    let mut list_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(list_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    touch_scroll::prepare(&list_ui, scroll_salt);

    let mut scroll_bottom_pending = state.event_scroll_to_bottom;
    let mut anchor_pending = state.event_anchor_event_id;
    touch_scroll::vertical(scroll_salt)
        .auto_shrink([false, false])
        .max_height(list_h)
        .stick_to_bottom(true)
        .show(&mut list_ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 0,
                    right: 0,
                    top: 4,
                    bottom: 12,
                })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if loading_initial {
                        loading_skeleton(ui, 6, true);
                        return;
                    }
                    if let Some(error) = data.load_error.as_deref() {
                        if data.event_log.is_empty() {
                            error_row(ui, error);
                            return;
                        }
                    }
                    if data.event_log.is_empty() {
                        empty_hint(ui, &crate::i18n::tr_owned("own.profile.no_recent_actions"));
                        return;
                    }
                    if state.events_loading {
                        top_loading(ui);
                    } else if state.events_has_more && !data.loading && event_show_more_button(ui) {
                        out.push(GroupEditAction::LoadMoreEvents);
                    }
                    let mut last_day = i64::MIN;
                    let mut anchor_rect: Option<Rect> = None;
                    for row in &data.event_log {
                        let row_top = ui.cursor().min.y;
                        if message::day_index(row.date) != last_day {
                            last_day = message::day_index(row.date);
                            message::day_separator(ui, row.date);
                        }
                        if Some(row.id) == anchor_pending {
                            anchor_rect = Some(Rect::from_min_size(
                                Pos2::new(ui.min_rect().left(), row_top),
                                Vec2::new(1.0, 1.0),
                            ));
                        }
                        // message::row 自己只补 2（服务消息）或 8（独立气泡）的上边距；
                        // 近期操作里每条事件都是独立条目，这里把差值补到统一间距。
                        let leading = if row.action.is_some() {
                            2.0
                        } else if row
                            .message
                            .as_deref()
                            .is_some_and(|card| !message::is_centered_message(card))
                        {
                            8.0
                        } else {
                            2.0
                        };
                        ui.add_space((EVENT_ITEM_GAP - leading).max(0.0));
                        if let Some(action) = row.action.as_ref() {
                            message::row(
                                ui,
                                action,
                                message::Neighbors::default(),
                                data.event_row_opts,
                            );
                        }
                        if let Some(card) = row.message.as_deref() {
                            message::row(
                                ui,
                                card,
                                message::Neighbors::default(),
                                data.event_row_opts,
                            );
                        }
                    }
                    if let Some(rect) = anchor_rect {
                        ui.scroll_to_rect(rect, Some(Align::Min));
                    }
                    anchor_pending = None;
                    if scroll_bottom_pending && !data.event_log.is_empty() {
                        ui.scroll_to_rect(ui.min_rect(), Some(Align::BOTTOM));
                        scroll_bottom_pending = false;
                    }
                });
        });
    drop(list_ui);

    if data.event_log.is_empty() && !data.loading {
        scroll_bottom_pending = false;
    }
    state.event_scroll_to_bottom = scroll_bottom_pending;
    state.event_anchor_event_id = anchor_pending;
}

/// 列表顶部的「显示更多」：加载更早一页事件；长消息本身完整显示，不做折叠。
fn event_show_more_button(ui: &mut Ui) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(
            rect.shrink2(Vec2::new(4.0, 4.0)),
            CornerRadius::same(10),
            theme::blend(theme::card_bg(), theme::text_primary(), 0.06),
        );
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let label = crate::i18n::tr("ShowMore", "Show more");
    let color = theme::brand();
    let text_w = ui
        .painter()
        .layout_no_wrap(label.clone(), FontId::proportional(13.0), color)
        .size()
        .x;
    let total = text_w + 22.0;
    let left = rect.center().x - total * 0.5;
    widgets::text(
        ui,
        Pos2::new(left, rect.center().y - 8.5),
        &label,
        13.0,
        color,
    );
    icons::paint(
        ui,
        Icon::ArrowUp,
        Rect::from_center_size(
            Pos2::new(left + text_w + 16.0, rect.center().y),
            Vec2::splat(13.0),
        ),
        color,
    );
    response.clicked()
}

fn top_loading(ui: &mut Ui) {
    ui.add_space(8.0);
    ui.vertical_centered(|ui| {
        widgets::spinner(ui, 18.0);
    });
    ui.add_space(6.0);
}

// ── 筛选弹窗 ──────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CheckState {
    Off,
    Partial,
    On,
}

fn section_counts(flags: &[bool]) -> (usize, CheckState) {
    let selected = flags.iter().filter(|value| **value).count();
    let state = if selected == 0 {
        CheckState::Off
    } else if selected == flags.len() {
        CheckState::On
    } else {
        CheckState::Partial
    };
    (selected, state)
}

fn paint_checkbox(ui: &Ui, center: Pos2, state: CheckState) {
    let rect = Rect::from_center_size(center, Vec2::splat(20.0));
    match state {
        CheckState::On => {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), theme::brand());
            icons::paint(ui, Icon::Check, rect.shrink(3.0), theme::on_brand());
        }
        CheckState::Partial => {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), theme::brand_soft());
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(6),
                Stroke::new(1.5, theme::brand()),
                StrokeKind::Inside,
            );
            ui.painter().line_segment(
                [
                    Pos2::new(rect.left() + 5.0, rect.center().y),
                    Pos2::new(rect.right() - 5.0, rect.center().y),
                ],
                Stroke::new(2.0, theme::brand()),
            );
        }
        CheckState::Off => {
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(6),
                Stroke::new(1.5, theme::divider()),
                StrokeKind::Inside,
            );
        }
    }
}

fn paint_row_label(
    ui: &Ui,
    rect: Rect,
    x: f32,
    text: &str,
    font: FontId,
    color: egui::Color32,
    max_w: f32,
) {
    if max_w <= 0.0 || text.is_empty() {
        return;
    }
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        Pos2::new(x, rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
}

fn paint_row_hover(ui: &Ui, rect: Rect, hovered: bool) {
    if hovered {
        ui.painter().rect_filled(
            rect.shrink2(Vec2::new(2.0, 1.0)),
            CornerRadius::same(10),
            row_hover(),
        );
    }
}

/// 分组标题行：三态复选框 + 选中计数；点击返回新的整组开关（全部选中→清空，否则→全选）。
fn filter_section_header(
    ui: &mut Ui,
    label: &str,
    selected: usize,
    total: usize,
    state: CheckState,
) -> Option<bool> {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
    paint_row_hover(ui, rect, resp.hovered());
    let check_center = Pos2::new(rect.right() - 22.0, rect.center().y);
    let count_text = format!("{selected}/{total}");
    let count_g =
        ui.painter()
            .layout_no_wrap(count_text, FontId::proportional(12.0), theme::text_muted());
    let count_w = count_g.size().x;
    let count_x = check_center.x - 18.0 - count_w;
    ui.painter().galley(
        Pos2::new(count_x, rect.center().y - count_g.size().y * 0.5),
        count_g,
        theme::text_muted(),
    );
    let label_w = (count_x - 8.0 - (rect.left() + 12.0)).max(32.0);
    paint_row_label(
        ui,
        rect,
        rect.left() + 12.0,
        label,
        theme::medium_font(14.0),
        theme::text_primary(),
        label_w,
    );
    paint_checkbox(ui, check_center, state);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked().then_some(state != CheckState::On)
}

fn filter_item_row(ui: &mut Ui, label: &str, checked: bool) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::click());
    paint_row_hover(ui, rect, resp.hovered());
    let check_center = Pos2::new(rect.right() - 22.0, rect.center().y);
    paint_row_label(
        ui,
        rect,
        rect.left() + 12.0,
        label,
        FontId::proportional(14.0),
        theme::text_primary(),
        (check_center.x - 18.0 - (rect.left() + 12.0)).max(32.0),
    );
    paint_checkbox(
        ui,
        check_center,
        if checked {
            CheckState::On
        } else {
            CheckState::Off
        },
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

fn filter_admin_row(
    ui: &mut Ui,
    name: &str,
    photo: Option<&AvatarPhoto>,
    accent: u8,
    deleted: bool,
    checked: bool,
) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::click());
    paint_row_hover(ui, rect, resp.hovered());
    let avatar_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 12.0 + 14.0, rect.center().y),
        Vec2::splat(28.0),
    );
    crate::ui::components::avatars::paint_account(
        ui,
        avatar_rect,
        name,
        accent,
        photo,
        deleted,
        100,
        false,
        crate::tdlib::queue::Priority::Low,
    );
    let check_center = Pos2::new(rect.right() - 22.0, rect.center().y);
    let text_x = avatar_rect.right() + 10.0;
    paint_row_label(
        ui,
        rect,
        text_x,
        name,
        FontId::proportional(14.0),
        theme::text_primary(),
        (check_center.x - 18.0 - text_x).max(32.0),
    );
    paint_checkbox(
        ui,
        check_center,
        if checked {
            CheckState::On
        } else {
            CheckState::Off
        },
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

fn set_members_section(draft: &mut EventLogFilters, channel: bool, on: bool) {
    draft.member_promotions = on;
    draft.member_joins = on;
    draft.member_leaves = on;
    if !channel {
        draft.member_restrictions = on;
        draft.member_tag_changes = on;
    }
}

fn set_settings_section(draft: &mut EventLogFilters, on: bool) {
    draft.info_changes = on;
    draft.invite_link_changes = on;
    draft.video_chat_changes = on;
}

fn set_messages_section(draft: &mut EventLogFilters, on: bool) {
    draft.message_deletions = on;
    draft.message_edits = on;
    draft.message_pins = on;
}

fn event_filter_dialog(
    ctx: &egui::Context,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    if !state.event_filters_open {
        return;
    }
    let channel = data.kind.is_channel();
    let title = crate::i18n::tr("EventLog", "Recent Actions");
    let mut draft = state.event_filters.clone();
    let mut users = state.event_filter_users.clone();
    if state.event_filter_users_applied.is_empty() && users.is_empty() && !data.admins.is_empty() {
        users = data.admins.iter().map(|admin| admin.id).collect();
    }
    let admins: Vec<(i64, String, Option<AvatarPhoto>, u8, bool)> = data
        .admins
        .iter()
        .map(|admin| {
            (
                admin.id,
                admin.name.clone(),
                admin.photo.clone(),
                admin.accent,
                admin.deleted,
            )
        })
        .collect();

    let outcome = kit::modal_dialog(
        ctx,
        "group_edit_event_filters",
        &title,
        480.0,
        |ui| {
            section_head(
                ui,
                &crate::i18n::tr("EventLogFilterByActions", "Filter actions by type"),
            );
            ui.add_space(6.0);

            // 成员与管理员
            let member_flags: Vec<bool> = if channel {
                vec![
                    draft.member_promotions,
                    draft.member_joins,
                    draft.member_leaves,
                ]
            } else {
                vec![
                    draft.member_promotions,
                    draft.member_restrictions,
                    draft.member_joins,
                    draft.member_leaves,
                    draft.member_tag_changes,
                ]
            };
            let (selected, tri) = section_counts(&member_flags);
            let members_title = if channel {
                crate::i18n::tr("EventLogFilterSectionSubscribers", "Subscribers and Admins")
            } else {
                crate::i18n::tr("EventLogFilterSectionMembers", "Members and Admins")
            };
            app_card(ui, |ui| {
                if let Some(on) =
                    filter_section_header(ui, &members_title, selected, member_flags.len(), tri)
                {
                    set_members_section(&mut draft, channel, on);
                }
                row_divider(ui);
                let label = crate::i18n::tr("EventLogFilterSectionAdmin", "New Admin Rights");
                if filter_item_row(ui, &label, draft.member_promotions) {
                    draft.member_promotions = !draft.member_promotions;
                }
                if !channel {
                    row_divider(ui);
                    let label = crate::i18n::tr("EventLogFilterNewRestrictions", "New Exceptions");
                    if filter_item_row(ui, &label, draft.member_restrictions) {
                        draft.member_restrictions = !draft.member_restrictions;
                    }
                }
                row_divider(ui);
                let label = if channel {
                    crate::i18n::tr("EventLogFilterNewSubscribers", "New Subscribers")
                } else {
                    crate::i18n::tr("EventLogFilterNewMembers", "New Members")
                };
                if filter_item_row(ui, &label, draft.member_joins) {
                    draft.member_joins = !draft.member_joins;
                }
                row_divider(ui);
                let label = if channel {
                    crate::i18n::tr(
                        "EventLogFilterLeavingSubscribers2",
                        "Subscribers Left the Channel",
                    )
                } else {
                    crate::i18n::tr("EventLogFilterLeavingMembers2", "Members Left the Group")
                };
                if filter_item_row(ui, &label, draft.member_leaves) {
                    draft.member_leaves = !draft.member_leaves;
                }
                if !channel {
                    row_divider(ui);
                    let label = crate::i18n::tr("EventLogFilterMembersRank", "Member Tag Updates");
                    if filter_item_row(ui, &label, draft.member_tag_changes) {
                        draft.member_tag_changes = !draft.member_tag_changes;
                    }
                }
            });
            ui.add_space(14.0);

            // 会话设置
            let setting_flags = [
                draft.info_changes,
                draft.invite_link_changes,
                draft.video_chat_changes,
            ];
            let (selected, tri) = section_counts(&setting_flags);
            let settings_title = if channel {
                crate::i18n::tr("EventLogFilterSectionChannelSettings", "Channel Settings")
            } else {
                crate::i18n::tr("EventLogFilterSectionGroupSettings", "Group Settings")
            };
            app_card(ui, |ui| {
                if let Some(on) =
                    filter_section_header(ui, &settings_title, selected, setting_flags.len(), tri)
                {
                    set_settings_section(&mut draft, on);
                }
                row_divider(ui);
                let label = if channel {
                    crate::i18n::tr("EventLogFilterChannelInfo", "Channel Info")
                } else {
                    crate::i18n::tr("EventLogFilterGroupInfo", "Group Info")
                };
                if filter_item_row(ui, &label, draft.info_changes) {
                    draft.info_changes = !draft.info_changes;
                }
                row_divider(ui);
                let label = crate::i18n::tr("EventLogFilterInvites", "Invite Links");
                if filter_item_row(ui, &label, draft.invite_link_changes) {
                    draft.invite_link_changes = !draft.invite_link_changes;
                }
                row_divider(ui);
                let label = crate::i18n::tr("EventLogFilterCalls", "Video Chats");
                if filter_item_row(ui, &label, draft.video_chat_changes) {
                    draft.video_chat_changes = !draft.video_chat_changes;
                }
            });
            ui.add_space(14.0);

            // 消息
            let message_flags = [
                draft.message_deletions,
                draft.message_edits,
                draft.message_pins,
            ];
            let (selected, tri) = section_counts(&message_flags);
            let messages_title = crate::i18n::tr("EventLogFilterSectionMessages", "Messages");
            app_card(ui, |ui| {
                if let Some(on) =
                    filter_section_header(ui, &messages_title, selected, message_flags.len(), tri)
                {
                    set_messages_section(&mut draft, on);
                }
                row_divider(ui);
                let label = crate::i18n::tr("EventLogFilterDeletedMessages", "Deleted Messages");
                if filter_item_row(ui, &label, draft.message_deletions) {
                    draft.message_deletions = !draft.message_deletions;
                }
                row_divider(ui);
                let label = crate::i18n::tr("EventLogFilterEditedMessages", "Edited Messages");
                if filter_item_row(ui, &label, draft.message_edits) {
                    draft.message_edits = !draft.message_edits;
                }
                row_divider(ui);
                let label = crate::i18n::tr("EventLogFilterPinnedMessages", "Pinned Messages");
                if filter_item_row(ui, &label, draft.message_pins) {
                    draft.message_pins = !draft.message_pins;
                }
            });
            ui.add_space(14.0);

            // 按管理员筛选
            section_head(
                ui,
                &crate::i18n::tr("EventLogFilterByAdmins", "Filter actions by admins"),
            );
            ui.add_space(6.0);
            app_card(ui, |ui| {
                let admin_selected = admins.iter().filter(|(id, ..)| users.contains(id)).count();
                let admin_total = admins.len();
                let admin_state = if admin_total == 0 || admin_selected == 0 {
                    CheckState::Off
                } else if admin_selected == admin_total {
                    CheckState::On
                } else {
                    CheckState::Partial
                };
                let all_label =
                    crate::i18n::tr("EventLogFilterByAdminsAll", "Show Actions by All Admins");
                if let Some(on) =
                    filter_section_header(ui, &all_label, admin_selected, admin_total, admin_state)
                {
                    if on {
                        users = admins.iter().map(|admin| admin.0).collect();
                    } else {
                        users.clear();
                    }
                }
                for (index, (id, name, photo, accent, deleted)) in admins.iter().enumerate() {
                    row_divider(ui);
                    let checked = users.contains(id);
                    if filter_admin_row(ui, name, photo.as_ref(), *accent, *deleted, checked) {
                        if checked {
                            users.retain(|value| value != id);
                        } else {
                            users.push(*id);
                        }
                    }
                    let _ = index;
                }
            });
        },
        Some(|ui: &mut Ui| {
            let mut choice = kit::ModalChoice::None;
            if kit::button(ui, &crate::i18n::tr("OK", "OK"), true) {
                choice = kit::ModalChoice::Primary;
            }
            if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                choice = kit::ModalChoice::Close;
            }
            choice
        }),
    );

    if outcome.primary {
        let visible_all = filters_all_for_summary(&draft, channel);
        draft.member_invites = draft.member_joins;
        draft.setting_changes = draft.info_changes;
        draft.forum_changes = visible_all;
        draft.subscription_extensions = visible_all;
        let admin_ids: Vec<i64> = admins.iter().map(|admin| admin.0).collect();
        let all_selected = !admin_ids.is_empty() && admin_ids.iter().all(|id| users.contains(id));
        let user_ids: Vec<i64> = if admin_ids.is_empty() || all_selected {
            Vec::new()
        } else {
            admin_ids
                .into_iter()
                .filter(|id| users.contains(id))
                .collect()
        };
        let applied = draft.clone();
        state.event_filters = draft;
        state.event_filters_applied = applied.clone();
        state.event_filter_users = users;
        state.event_filter_users_applied = user_ids.clone();
        state.event_filters_open = false;
        out.push(GroupEditAction::ApplyEventFilters {
            filters: applied,
            user_ids,
        });
    } else if outcome.closed {
        state.event_filters = state.event_filters_applied.clone();
        state.event_filters_open = false;
    } else {
        state.event_filters = draft;
        state.event_filter_users = users;
    }
}
