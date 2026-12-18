//! 社区设置弹窗：头部保存钮、头像 / 名称 / 添加权限 / 数量 / 聊天列表 / 删除卡与 dirty/高度估算。

use eframe::egui::{
    self, CornerRadius, CursorIcon, FontId, Id, Margin, Pos2, Rect, Sense, Stroke, TextWrapMode,
    Ui, Vec2,
};

use crate::theme;
use crate::ui::components::community_avatar::community_avatar;
use crate::ui::components::icons::{self, Icon};

use super::common::{
    body_max_height, delete_hover_bg, dialog_shell, draw_line, input_border, panel_bg,
    row_hover_bg, save_hover_bg, text_galley, LineStyle, TextAlignX, CARD_COUNTS_HEIGHT,
    CARD_DELETE_HEIGHT, CARD_GAP, CARD_NAME_HEIGHT, CARD_PHOTO_HEIGHT, CARD_RADIUS,
    CARD_WHO_HEIGHT, PANEL_STROKE, ROW_HEIGHT, SETTINGS_AVATAR, SETTINGS_HEADER_HEIGHT,
    SETTINGS_SKELETON_ROW_HEIGHT,
};
use super::confirm::confirm_delete_modal;
use super::types::{CommunitySettingsAction, CommunitySettingsData, CommunitySettingsState};
use super::widgets::{
    card, paint_chat_row, paint_radio_option, paint_settings_skeleton, round_icon_button,
};

/// 社区设置弹窗（每帧调用；state.open == false 时什么都不画）。
///
/// state.edit_name / state.who_add_all_members 由调用方在打开前初始化成
/// 当前名称 / data.can_edit_chat_list；本模块只用它们算 dirty 草稿。
pub fn settings_dialog(
    ui: &mut Ui,
    data: &CommunitySettingsData,
    state: &mut CommunitySettingsState,
) -> Vec<CommunitySettingsAction> {
    let mut actions = Vec::new();
    if !state.open {
        return actions;
    }
    let dirty = settings_dirty(data, state);
    let initial_height = settings_estimate(data);
    let shell = dialog_shell(ui, "community_settings", initial_height, |ui| {
        settings_header(ui, data, dirty, &mut actions);
        let body_max = body_max_height(ui, SETTINGS_HEADER_HEIGHT);
        crate::ui::components::touch_scroll::prepare(ui, "community_settings_body");
        crate::ui::components::touch_scroll::vertical("community_settings_body")
            .max_height(body_max)
            .auto_shrink([false, true])
            .show(ui, |ui| settings_body(ui, data, state, &mut actions));
    });
    let escape = ui.ctx().input(|input| input.key_pressed(egui::Key::Escape));
    if state.confirm_delete {
        // 删除确认弹窗在最上层：Esc 只取消确认，不关设置。
        if escape {
            state.confirm_delete = false;
        }
        confirm_delete_modal(ui, data, state, &mut actions);
    } else if shell.dim_clicked || escape {
        actions.push(CommunitySettingsAction::Close);
    }
    actions
}

fn settings_header(
    ui: &mut Ui,
    data: &CommunitySettingsData,
    dirty: bool,
    actions: &mut Vec<CommunitySettingsAction>,
) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), SETTINGS_HEADER_HEIGHT),
        Sense::hover(),
    );
    // 返回圆钮 32（ArrowLeft 20）。
    let back_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 20.0 + 16.0, rect.top() + 32.0),
        Vec2::splat(32.0),
    );
    if round_icon_button(
        ui,
        back_rect,
        Id::unique(("community_settings", "back")),
        Icon::ArrowLeft,
        20.0,
    ) {
        actions.push(CommunitySettingsAction::Close);
    }

    // 仅 dirty 时出现右侧「保存」文字钮（px-3 py-1.5 text-sm semibold brand）。
    let save_rect = if dirty {
        let label = crate::i18n::web("lng_settings_save", "保存");
        let galley = text_galley(
            ui,
            &label,
            14.0,
            theme::brand(),
            true,
            160.0,
            TextWrapMode::Extend,
        );
        let save_width = galley.size().x + 24.0;
        let save_rect = Rect::from_min_size(
            Pos2::new(rect.right() - 20.0 - save_width, rect.top() + 16.0),
            Vec2::new(save_width, 32.0),
        );
        let response = ui.interact(
            save_rect,
            Id::unique(("community_settings", "save")),
            Sense::click(),
        );
        let enabled = !data.saving;
        let response = if enabled {
            response.on_hover_cursor(CursorIcon::PointingHand)
        } else {
            response
        };
        if enabled && response.hovered() {
            ui.painter()
                .rect_filled(save_rect, CornerRadius::same(8), save_hover_bg());
        }
        let color = if data.saving {
            theme::blend(panel_bg(), theme::brand(), 0.5)
        } else {
            theme::brand()
        };
        draw_line(
            ui,
            save_rect,
            &label,
            14.0,
            color,
            LineStyle {
                strong: true,
                truncate: false,
                align: TextAlignX::Center,
            },
        );
        if enabled && response.clicked() {
            actions.push(CommunitySettingsAction::Save);
        }
        Some(save_rect)
    } else {
        None
    };

    // 标题「管理社群」text-lg（18/28）semibold。
    let title_left = back_rect.right() + 12.0;
    let title_right = save_rect
        .map(|rect| rect.left() - 12.0)
        .unwrap_or(rect.right() - 20.0);
    let title_rect = Rect::from_min_size(
        Pos2::new(title_left, rect.top() + 32.0 - 14.0),
        Vec2::new((title_right - title_left).max(1.0), 28.0),
    );
    draw_line(
        ui,
        title_rect,
        &crate::i18n::web("lng_manage_community_title", "管理社群"),
        18.0,
        theme::text_primary(),
        LineStyle {
            strong: true,
            truncate: true,
            align: TextAlignX::Left,
        },
    );
}

fn settings_body(
    ui: &mut Ui,
    data: &CommunitySettingsData,
    state: &mut CommunitySettingsState,
    actions: &mut Vec<CommunitySettingsAction>,
) {
    // px-4 pb-4。
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: 0,
            bottom: 16,
        })
        .show(ui, |ui| {
            let width = ui.available_width();

            // 保存失败的错误行（调用方可选填充； 侧走 toast，这里给行内兜底）。
            if let Some(error) = state.error.clone() {
                let (error_rect, _) =
                    ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::hover());
                draw_line(
                    ui,
                    error_rect,
                    &error,
                    12.0,
                    theme::error(),
                    LineStyle {
                        strong: false,
                        truncate: true,
                        align: TextAlignX::Left,
                    },
                );
                ui.add_space(6.0);
            }

            // 96 头像（选好本地图后直接预览，保存时才上传）。
            let (avatar_slot, _) =
                ui.allocate_exact_size(Vec2::new(width, SETTINGS_AVATAR), Sense::hover());
            let avatar_rect = Rect::from_center_size(avatar_slot.center(), Vec2::splat(96.0));
            if let Some(texture) = &data.photo_preview {
                // 圆形纹理预览（corner_radius = 边长一半）。
                egui::Image::new((texture.id(), avatar_rect.size()))
                    .corner_radius(CornerRadius::same(48))
                    .paint_at(ui, avatar_rect);
            } else {
                community_avatar(
                    ui,
                    avatar_rect,
                    data.photo.as_ref(),
                    &data.name,
                    data.accent,
                );
            }
            ui.add_space(16.0); // 分段间距

            // 更改头像卡：Camera 24 brand + 「上传」。
            let photo_rect = card(ui, width, CARD_PHOTO_HEIGHT);
            let photo_response = ui
                .interact(
                    photo_rect,
                    Id::unique(("community_settings", "photo")),
                    Sense::click(),
                )
                .on_hover_cursor(CursorIcon::PointingHand);
            if photo_response.hovered() {
                ui.painter().rect_filled(
                    photo_rect,
                    CornerRadius::same(CARD_RADIUS),
                    row_hover_bg(),
                );
            }
            let camera_rect = Rect::from_center_size(
                Pos2::new(photo_rect.left() + 16.0 + 12.0, photo_rect.center().y),
                Vec2::splat(24.0),
            );
            // 缺 Lucide Camera，用 Image（照片）近似。
            icons::paint(ui, Icon::Image, camera_rect, theme::brand());
            draw_line(
                ui,
                Rect::from_min_max(
                    Pos2::new(camera_rect.right() + 12.0, photo_rect.top()),
                    Pos2::new(photo_rect.right() - 16.0, photo_rect.bottom()),
                ),
                &crate::i18n::web("lng_settings_upload", "上传"),
                14.0,
                theme::text_primary(),
                LineStyle {
                    strong: false,
                    truncate: true,
                    align: TextAlignX::Left,
                },
            );
            if photo_response.clicked() {
                actions.push(CommunitySettingsAction::PickPhoto);
            }
            ui.add_space(CARD_GAP); // 卡片间距

            // 社区名称卡。
            let name_rect = card(ui, width, CARD_NAME_HEIGHT);
            draw_line(
                ui,
                Rect::from_min_size(
                    Pos2::new(name_rect.left() + 16.0, name_rect.top() + 12.0),
                    Vec2::new((name_rect.width() - 32.0).max(1.0), 20.0),
                ),
                &crate::i18n::web("lng_community_manage_name", "社群名称"),
                14.0,
                theme::brand(),
                LineStyle {
                    strong: false,
                    truncate: true,
                    align: TextAlignX::Left,
                },
            );
            let input_rect = Rect::from_min_size(
                Pos2::new(name_rect.left() + 16.0, name_rect.top() + 40.0),
                Vec2::new((name_rect.width() - 32.0).max(1.0), 36.0),
            );
            ui.painter().rect_stroke(
                input_rect,
                CornerRadius::same(8),
                Stroke::new(1.0, input_border()),
                egui::StrokeKind::Inside,
            );
            if state.edit_name.is_empty() {
                draw_line(
                    ui,
                    Rect::from_min_size(
                        Pos2::new(input_rect.left() + 12.0, input_rect.top() + 8.0),
                        Vec2::new((input_rect.width() - 24.0).max(1.0), 20.0),
                    ),
                    &data.name,
                    14.0,
                    theme::text_faint(),
                    LineStyle {
                        strong: false,
                        truncate: true,
                        align: TextAlignX::Left,
                    },
                );
            }
            {
                let mut input_ui = ui.new_child(egui::UiBuilder::new().max_rect(input_rect));
                input_ui.add(
                    egui::TextEdit::singleline(&mut state.edit_name)
                        .frame(egui::Frame::NONE)
                        .margin(Margin::symmetric(12, 8))
                        .font(FontId::proportional(14.0))
                        .text_color(theme::text_primary())
                        .desired_width(input_rect.width()),
                );
            }
            ui.add_space(CARD_GAP); // 卡片间距

            // 谁可以添加聊天卡（radio 行绑 state.who_add_all_members）。
            let who_rect = card(ui, width, CARD_WHO_HEIGHT);
            draw_line(
                ui,
                Rect::from_min_size(
                    Pos2::new(who_rect.left() + 16.0, who_rect.top() + 12.0),
                    Vec2::new((who_rect.width() - 32.0).max(1.0), 20.0),
                ),
                &crate::i18n::web("lng_community_manage_who_add", "谁可以添加聊天"),
                14.0,
                theme::brand(),
                LineStyle {
                    strong: false,
                    truncate: true,
                    align: TextAlignX::Left,
                },
            );
            let radio_width = (who_rect.width() - 32.0).max(1.0);
            let row_top = who_rect.top() + 44.0;
            let all_rect = Rect::from_min_size(
                Pos2::new(who_rect.left() + 16.0, row_top),
                Vec2::new(radio_width, 38.0),
            );
            if paint_radio_option(
                ui,
                all_rect,
                Id::unique(("community_settings", "who_all")),
                state.who_add_all_members,
                &crate::i18n::web("lng_community_manage_all_members", "所有成员"),
                &crate::i18n::web(
                    "lng_community_manage_all_members_about",
                    "允许成员将他们的聊天添加到社群中。",
                ),
            ) {
                state.who_add_all_members = true;
            }
            let admins_rect = Rect::from_min_size(
                Pos2::new(who_rect.left() + 16.0, row_top + 38.0 + 12.0),
                Vec2::new(radio_width, 38.0),
            );
            if paint_radio_option(
                ui,
                admins_rect,
                Id::unique(("community_settings", "who_admins")),
                !state.who_add_all_members,
                &crate::i18n::web("lng_community_manage_only_admins", "仅管理员"),
                &crate::i18n::web(
                    "lng_community_manage_only_admins_about",
                    "推荐的聊天需要管理员批准。",
                ),
            ) {
                state.who_add_all_members = false;
            }
            ui.add_space(CARD_GAP); // 卡片间距

            // 数量卡：管理员 / 待处理请求 / 已移除用户。
            let counts_rect = card(ui, width, CARD_COUNTS_HEIGHT);
            let counts: [(Icon, String, String); 3] = [
                // 缺 ShieldCheck，用 Shield 近似。
                (
                    Icon::Shield,
                    crate::i18n::web("lng_manage_peer_administrators", "管理员"),
                    data.administrator_count.to_string(),
                ),
                // 缺 Inbox，用 Archive（收件托盘）近似。
                (
                    Icon::Archive,
                    crate::i18n::web("lng_community_requests_title", "待处理请求"),
                    data.add_chat_request_count.to_string(),
                ),
                // 缺 UserMinus，用 Users 近似。
                (
                    Icon::Users,
                    crate::i18n::web("lng_manage_peer_removed_users", "已移除用户"),
                    data.banned_count.to_string(),
                ),
            ];
            for (index, (icon, label, value)) in counts.iter().enumerate() {
                let top = counts_rect.top() + index as f32 * 48.0;
                if index > 0 {
                    ui.painter().rect_filled(
                        Rect::from_min_size(
                            Pos2::new(counts_rect.left(), top),
                            Vec2::new(counts_rect.width(), 1.0),
                        ),
                        CornerRadius::ZERO,
                        theme::divider(),
                    );
                }
                let icon_rect = Rect::from_center_size(
                    Pos2::new(counts_rect.left() + 16.0 + 12.0, top + 24.0),
                    Vec2::splat(24.0),
                );
                icons::paint(ui, *icon, icon_rect, theme::text_muted());
                let label_left = icon_rect.right() + 12.0;
                draw_line(
                    ui,
                    Rect::from_min_size(
                        Pos2::new(label_left, top + 12.0),
                        Vec2::new(
                            (counts_rect.right() - 16.0 - 60.0 - label_left).max(1.0),
                            24.0,
                        ),
                    ),
                    label,
                    14.0,
                    theme::text_primary(),
                    LineStyle {
                        strong: false,
                        truncate: true,
                        align: TextAlignX::Left,
                    },
                );
                draw_line(
                    ui,
                    Rect::from_min_size(
                        Pos2::new(counts_rect.right() - 16.0 - 60.0, top + 12.0),
                        Vec2::new(60.0, 24.0),
                    ),
                    value,
                    14.0,
                    theme::brand(),
                    LineStyle {
                        strong: false,
                        truncate: false,
                        align: TextAlignX::Right,
                    },
                );
            }
            ui.add_space(CARD_GAP); // 卡片间距

            // 社区对话列表卡：loading 5 行骨架，否则行同详情（无类型徽标）。
            let chats_height = if data.loading_chats {
                16.0 + 5.0 * SETTINGS_SKELETON_ROW_HEIGHT
            } else {
                data.rows.len() as f32 * ROW_HEIGHT
            };
            if chats_height > 0.0 {
                let chats_rect = card(ui, width, chats_height);
                if data.loading_chats {
                    paint_settings_skeleton(ui, chats_rect);
                } else {
                    for (index, row) in data.rows.iter().enumerate() {
                        let row_rect = Rect::from_min_size(
                            Pos2::new(
                                chats_rect.left(),
                                chats_rect.top() + index as f32 * ROW_HEIGHT,
                            ),
                            Vec2::new(chats_rect.width(), ROW_HEIGHT),
                        );
                        if index > 0 {
                            ui.painter().rect_filled(
                                Rect::from_min_size(
                                    row_rect.left_top(),
                                    Vec2::new(row_rect.width(), 1.0),
                                ),
                                CornerRadius::ZERO,
                                theme::divider(),
                            );
                        }
                        let clicked = paint_chat_row(
                            ui,
                            row_rect,
                            row,
                            Id::unique(("community_settings_row", row.chat_id)),
                            false,
                            index == 0,
                            index + 1 == data.rows.len(),
                        );
                        if clicked {
                            actions.push(CommunitySettingsAction::OpenChat(row.chat_id));
                        }
                    }
                }
            }

            // 删除社区（仅创建者）：mt-3 + 红字危险卡。
            if data.is_owner {
                ui.add_space(CARD_GAP); // 卡片间距
                let delete_rect = card(ui, width, CARD_DELETE_HEIGHT);
                let response = ui
                    .interact(
                        delete_rect,
                        Id::unique(("community_settings", "delete")),
                        Sense::click(),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                if response.hovered() {
                    ui.painter().rect_filled(
                        delete_rect,
                        CornerRadius::same(CARD_RADIUS),
                        delete_hover_bg(),
                    );
                }
                let trash_rect = Rect::from_center_size(
                    Pos2::new(delete_rect.left() + 16.0 + 12.0, delete_rect.center().y),
                    Vec2::splat(24.0),
                );
                icons::paint(ui, Icon::Trash2, trash_rect, theme::error());
                draw_line(
                    ui,
                    Rect::from_min_max(
                        Pos2::new(trash_rect.right() + 12.0, delete_rect.top()),
                        Pos2::new(delete_rect.right() - 16.0, delete_rect.bottom()),
                    ),
                    &crate::i18n::web("lng_community_delete", "删除社群"),
                    14.0,
                    theme::error(),
                    LineStyle {
                        strong: false,
                        truncate: true,
                        align: TextAlignX::Left,
                    },
                );
                if response.clicked() {
                    state.confirm_delete = true;
                }
            }
        });
}

/// 设置页 dirty：名称变化 / 选了新头像 / 谁可添加聊天变化。
fn settings_dirty(data: &CommunitySettingsData, state: &CommunitySettingsState) -> bool {
    state.picked_photo.is_some()
        || state.edit_name.trim() != data.name.trim()
        || state.who_add_all_members != data.can_edit_chat_list
}

/// 设置面板首帧高度估算（设置页内容通常已超过 90vh，估算只影响首帧居中）。
fn settings_estimate(data: &CommunitySettingsData) -> f32 {
    let chats_height = if data.loading_chats {
        16.0 + 5.0 * SETTINGS_SKELETON_ROW_HEIGHT
    } else {
        data.rows.len() as f32 * ROW_HEIGHT
    };
    let mut body = SETTINGS_AVATAR
        + 16.0
        + CARD_PHOTO_HEIGHT
        + CARD_GAP
        + CARD_NAME_HEIGHT
        + CARD_GAP
        + CARD_WHO_HEIGHT
        + CARD_GAP
        + CARD_COUNTS_HEIGHT
        + CARD_GAP
        + chats_height;
    if data.is_owner {
        body += CARD_GAP + CARD_DELETE_HEIGHT;
    }
    body += 16.0; // px-4 pb-4 的下边距
    SETTINGS_HEADER_HEIGHT + PANEL_STROKE * 2.0 + body
}
