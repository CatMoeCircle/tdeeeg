//! 社区详情弹窗：头部、已加入 / 可查看 / 隐藏三段聊天列表与首帧高度估算。

use eframe::egui::{self, CornerRadius, Id, Margin, Pos2, Rect, Sense, Ui, Vec2};

use crate::theme;
use crate::ui::components::community_avatar::community_avatar;
use crate::ui::components::icons::Icon;

use super::common::{
    body_max_height, dialog_shell, draw_line, surface_bg, LineStyle, TextAlignX, CARD_RADIUS,
    DETAIL_HEADER_HEIGHT, DETAIL_SKELETON_HEIGHT, EMPTY_STATE_HEIGHT, PANEL_STROKE, ROW_HEIGHT,
    SECTION_TITLE_HEIGHT,
};
use super::types::{
    CommunityChatRowData, CommunityDetailAction, CommunityDetailData, CommunityDetailState,
};
use super::widgets::{paint_chat_row, paint_detail_skeleton, round_icon_button};

/// 社区详情弹窗（每帧调用；state.open == false 时什么都不画）。
pub fn detail_dialog(
    ui: &mut Ui,
    data: &CommunityDetailData,
    state: &mut CommunityDetailState,
) -> Vec<CommunityDetailAction> {
    let mut actions = Vec::new();
    if !state.open {
        return actions;
    }
    let initial_height = detail_estimate(data);
    let shell = dialog_shell(ui, "community_detail", initial_height, |ui| {
        detail_header(ui, data, state, &mut actions);
        let body_max = body_max_height(ui, DETAIL_HEADER_HEIGHT);
        crate::ui::components::touch_scroll::prepare(ui, "community_detail_body");
        crate::ui::components::touch_scroll::vertical("community_detail_body")
            .max_height(body_max)
            .auto_shrink([false, true])
            .show(ui, |ui| detail_body(ui, data, &mut actions));
    });
    let escape = ui.ctx().input(|input| input.key_pressed(egui::Key::Escape));
    if shell.dim_clicked || (escape && !state.settings_open) {
        actions.push(CommunityDetailAction::Close);
    }
    actions
}

fn detail_header(
    ui: &mut Ui,
    data: &CommunityDetailData,
    state: &mut CommunityDetailState,
    actions: &mut Vec<CommunityDetailAction>,
) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), DETAIL_HEADER_HEIGHT),
        Sense::hover(),
    );
    // 40 社区头像（三张折叠卡）。
    let avatar_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 20.0, rect.top() + 16.0),
        Vec2::splat(40.0),
    );
    community_avatar(
        ui,
        avatar_rect,
        data.photo.as_ref(),
        &data.name,
        data.accent,
    );

    // 关闭圆钮 32（X 20）。
    let close_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 20.0 - 16.0, rect.top() + 36.0),
        Vec2::splat(32.0),
    );
    let name_right = if data.is_admin {
        // 管理员多一个设置圆钮（Settings2 18，缺图标用 Settings 近似）。
        let settings_rect = Rect::from_center_size(
            Pos2::new(close_rect.left() - 12.0 - 16.0, close_rect.center().y),
            Vec2::splat(32.0),
        );
        if round_icon_button(
            ui,
            settings_rect,
            Id::unique(("community_detail", "settings")),
            Icon::Settings,
            18.0,
        ) {
            state.settings_open = true;
            actions.push(CommunityDetailAction::OpenSettings);
        }
        settings_rect.left() - 12.0
    } else {
        close_rect.left() - 12.0
    };

    // 名称：text-lg（18/28）semibold + truncate。
    let name_left = avatar_rect.right() + 12.0;
    let name_rect = Rect::from_min_size(
        Pos2::new(name_left, rect.top() + 36.0 - 14.0),
        Vec2::new((name_right - name_left).max(1.0), 28.0),
    );
    draw_line(
        ui,
        name_rect,
        &data.name,
        18.0,
        theme::text_primary(),
        LineStyle {
            strong: true,
            truncate: true,
            align: TextAlignX::Left,
        },
    );

    if round_icon_button(
        ui,
        close_rect,
        Id::unique(("community_detail", "close")),
        Icon::Close,
        20.0,
    ) {
        actions.push(CommunityDetailAction::Close);
    }
}

fn detail_body(ui: &mut Ui, data: &CommunityDetailData, actions: &mut Vec<CommunityDetailAction>) {
    // custom-scrollbar px-4 pb-3。
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: 0,
            bottom: 12,
        })
        .show(ui, |ui| {
            let width = ui.available_width();
            if data.loading {
                let (rect, _) = ui
                    .allocate_exact_size(Vec2::new(width, DETAIL_SKELETON_HEIGHT), Sense::hover());
                paint_detail_skeleton(ui, rect);
                return;
            }
            if data.rows.is_empty() {
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(width, EMPTY_STATE_HEIGHT), Sense::hover());
                let text = crate::i18n::web_fmt(
                    "lng_community_chats",
                    "{count} 个聊天",
                    &[("count", "0")],
                );
                draw_line(
                    ui,
                    rect,
                    &text,
                    14.0,
                    theme::text_faint(),
                    LineStyle {
                        strong: false,
                        truncate: true,
                        align: TextAlignX::Center,
                    },
                );
                return;
            }
            // 三个分段：已加入 / 可查看 / 隐藏。
            let joined: Vec<&CommunityChatRowData> = data
                .rows
                .iter()
                .filter(|row| !row.hidden && row.joined)
                .collect();
            let viewable: Vec<&CommunityChatRowData> = data
                .rows
                .iter()
                .filter(|row| !row.hidden && !row.joined)
                .collect();
            let hidden: Vec<&CommunityChatRowData> =
                data.rows.iter().filter(|row| row.hidden).collect();
            detail_section(
                ui,
                width,
                "lng_community_chats_joined",
                "你已加入的聊天",
                &joined,
                actions,
            );
            detail_section(
                ui,
                width,
                "lng_community_chats_viewable",
                "可查看的聊天",
                &viewable,
                actions,
            );
            detail_section(
                ui,
                width,
                "lng_community_chats_requestable",
                "隐藏的聊天",
                &hidden,
                actions,
            );
        });
}

/// 一个分段：标题（px-1 pt-2 pb-1.5 text-xs）+ 一整块 rounded-xl 卡片 + mb-2。
fn detail_section(
    ui: &mut Ui,
    width: f32,
    label_key: &str,
    label_fallback: &str,
    rows: &[&CommunityChatRowData],
    actions: &mut Vec<CommunityDetailAction>,
) {
    if rows.is_empty() {
        return;
    }
    let (title_rect, _) =
        ui.allocate_exact_size(Vec2::new(width, SECTION_TITLE_HEIGHT), Sense::hover());
    let label = crate::i18n::web(label_key, label_fallback);
    draw_line(
        ui,
        Rect::from_min_size(
            Pos2::new(title_rect.left() + 4.0, title_rect.top() + 8.0),
            Vec2::new((width - 8.0).max(1.0), 16.0),
        ),
        &label,
        12.0,
        theme::text_muted(),
        LineStyle {
            strong: false,
            truncate: true,
            align: TextAlignX::Left,
        },
    );

    let card_height = rows.len() as f32 * ROW_HEIGHT;
    let (card_rect, _) = ui.allocate_exact_size(Vec2::new(width, card_height), Sense::hover());
    ui.painter()
        .rect_filled(card_rect, CornerRadius::same(CARD_RADIUS), surface_bg());
    for (index, row) in rows.iter().enumerate() {
        let row_rect = Rect::from_min_size(
            Pos2::new(
                card_rect.left(),
                card_rect.top() + index as f32 * ROW_HEIGHT,
            ),
            Vec2::new(card_rect.width(), ROW_HEIGHT),
        );
        if index > 0 {
            // border-t border-gray-100 dark:border-gray-700。
            ui.painter().rect_filled(
                Rect::from_min_size(row_rect.left_top(), Vec2::new(row_rect.width(), 1.0)),
                CornerRadius::ZERO,
                theme::divider(),
            );
        }
        let clicked = paint_chat_row(
            ui,
            row_rect,
            row,
            Id::unique(("community_detail_row", row.chat_id)),
            true,
            index == 0,
            index + 1 == rows.len(),
        );
        if clicked {
            actions.push(CommunityDetailAction::OpenChat(row.chat_id));
        }
    }
    ui.add_space(8.0); // 分段卡之间留 8
}

/// 详情面板首帧高度估算：按分段行数 / 骨架 / 空态直接算，避免首帧面板位置明显偏移。
fn detail_estimate(data: &CommunityDetailData) -> f32 {
    let body = if data.loading {
        DETAIL_SKELETON_HEIGHT
    } else if data.rows.is_empty() {
        EMPTY_STATE_HEIGHT
    } else {
        let joined = data
            .rows
            .iter()
            .filter(|row| !row.hidden && row.joined)
            .count();
        let viewable = data
            .rows
            .iter()
            .filter(|row| !row.hidden && !row.joined)
            .count();
        let hidden = data.rows.iter().filter(|row| row.hidden).count();
        let mut height = 0.0;
        for count in [joined, viewable, hidden] {
            if count > 0 {
                height += SECTION_TITLE_HEIGHT + count as f32 * ROW_HEIGHT + 8.0;
            }
        }
        height + 12.0 // scroll 内容 pb-3
    };
    DETAIL_HEADER_HEIGHT + PANEL_STROKE * 2.0 + body
}
