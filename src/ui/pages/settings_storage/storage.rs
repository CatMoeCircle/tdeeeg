//! 存储使用详情页：环形图、分类占比行、会话占用列表。

use super::common::{
    chevron, circle_icon, confirm_strip, fmt_mb, header_scroll_body, paint_check, red_button,
};
use crate::settings::storage::{ChatUsage, STORAGE_PALETTE};
use crate::settings::Settings;
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::Icon;
use crate::ui::components::settings_kit::{self as kit, PageOutcome};
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::{SettingsCommand, SettingsPage};
use eframe::egui::{self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, Ui, Vec2};

pub(super) fn palette(index: usize) -> Color32 {
    STORAGE_PALETTE[index % STORAGE_PALETTE.len()].into()
}

pub(super) fn pct_text(part: u32, total: u32) -> String {
    if part == 0 || total == 0 {
        return "0%".to_owned();
    }
    format!(
        "{}%",
        (part as f32 / total as f32 * 100.0).round().max(1.0) as u32
    )
}

// ══════════════════════════════════════════════════════════
// 4) 存储使用
// ══════════════════════════════════════════════════════════

/// 环形图（w-40 h-40 圆环，中心总占用与文件数）。
fn donut_chart(ui: &mut Ui, slices: &[(f32, Color32)], big: &str, small: &str) {
    const DIAM: f32 = 160.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), DIAM), Sense::hover());
    let center = Pos2::new(rect.center().x, rect.center().y);
    let outer = DIAM * 0.5;
    let inner = DIAM * 0.32;
    let total: f32 = slices.iter().map(|(v, _)| *v).sum();
    if total > 0.0 {
        // 角度用「累计占比」直接换算，让相邻色块共享完全相同的边界角度，避免
        // 逐段累加产生的浮点误差在环上留下经向抗锯齿细缝。
        let mut acc = 0.0_f32;
        for (value, color) in slices {
            let a0 = -std::f32::consts::FRAC_PI_2 + acc / total * std::f32::consts::TAU;
            acc += *value;
            let a1 = -std::f32::consts::FRAC_PI_2 + acc / total * std::f32::consts::TAU;
            let sweep = a1 - a0;
            let steps = (sweep / 0.05).ceil().max(1.0) as usize;
            for k in 0..steps {
                let b0 = a0 + sweep * k as f32 / steps as f32;
                let b1 = a0 + sweep * (k as f32 + 1.0) / steps as f32;
                let p = |a: f32, r: f32| Pos2::new(center.x + a.cos() * r, center.y + a.sin() * r);
                // 同色描边填掉抗锯齿边（否则环上会出现经向细线）
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![p(b0, outer), p(b1, outer), p(b1, inner), p(b0, inner)],
                    *color,
                    Stroke::new(0.8, *color),
                ));
            }
        }
    } else {
        ui.painter()
            .circle_filled(center, outer, theme::segmented_track());
        ui.painter().circle_filled(center, inner, theme::card_bg());
    }
    let g = ui.painter().layout_no_wrap(
        big.to_owned(),
        FontId::proportional(16.0),
        theme::text_primary(),
    );
    ui.painter().galley(
        Pos2::new(center.x - g.size().x * 0.5, center.y - 16.0),
        g,
        theme::text_primary(),
    );
    let g = ui.painter().layout_no_wrap(
        small.to_owned(),
        FontId::proportional(11.0),
        theme::text_faint(),
    );
    ui.painter().galley(
        Pos2::new(center.x - g.size().x * 0.5, center.y + 4.0),
        g,
        theme::text_faint(),
    );
}

/// 存储分类行（复选框 + 色点 + 标签 + 大小 + 占比）。返回勾选是否变化。
fn type_row(
    ui: &mut Ui,
    salt: usize,
    label: &str,
    size_text: &str,
    pct: &str,
    color: Color32,
    checked: bool,
    indent: f32,
) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
    let cb = Rect::from_center_size(
        Pos2::new(rect.left() + indent + 8.0, rect.center().y),
        Vec2::splat(16.0),
    );
    let resp = ui.interact(cb, egui::Id::unique(("st_type_cb", salt)), Sense::click());
    paint_check(ui, cb, checked);
    let dot = Pos2::new(cb.right() + 8.0 + 5.0, rect.center().y);
    let dot_r = if indent > 0.0 { 3.0 } else { 5.0 };
    ui.painter().circle_filled(dot, dot_r, color);
    widgets::text(
        ui,
        Pos2::new(dot.x + 8.0 + dot_r, rect.center().y - 9.0),
        label,
        if indent > 0.0 { 12.0 } else { 14.0 },
        if indent > 0.0 {
            theme::text_muted()
        } else {
            theme::text_primary()
        },
    );
    let g = ui.painter().layout_no_wrap(
        pct.to_owned(),
        FontId::proportional(12.0),
        theme::text_faint(),
    );
    ui.painter().galley(
        Pos2::new(
            rect.right() - g.size().x - 12.0,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::text_faint(),
    );
    let g = ui.painter().layout_no_wrap(
        size_text.to_owned(),
        FontId::proportional(12.0),
        theme::text_muted(),
    );
    ui.painter().galley(
        Pos2::new(
            rect.right() - 36.0 - 12.0 - g.size().x,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::text_muted(),
    );
    resp.clicked()
}

/// 「其他」聚合行（复选框 + 灰点 + 文本 + 大小 + 占比 + chevron；点文本展开）。返回 (勾选, 展开)。
fn other_row(
    ui: &mut Ui,
    size_text: &str,
    pct: &str,
    checked: bool,
    expanded: bool,
) -> (bool, bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
    let cb = Rect::from_center_size(
        Pos2::new(rect.left() + 8.0, rect.center().y),
        Vec2::splat(16.0),
    );
    let cb_resp = ui.interact(cb, egui::Id::unique("st_other_cb"), Sense::click());
    paint_check(ui, cb, checked);
    let dot = Pos2::new(cb.right() + 8.0 + 5.0, rect.center().y);
    ui.painter()
        .circle_filled(dot, 5.0, Color32::from_rgb(0x9c, 0xa3, 0xaf));
    widgets::text(
        ui,
        Pos2::new(dot.x + 13.0, rect.center().y - 9.0),
        "其他",
        14.0,
        theme::text_primary(),
    );
    let g = ui.painter().layout_no_wrap(
        pct.to_owned(),
        FontId::proportional(12.0),
        theme::text_faint(),
    );
    ui.painter().galley(
        Pos2::new(
            rect.right() - g.size().x - 28.0,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::text_faint(),
    );
    let g = ui.painter().layout_no_wrap(
        size_text.to_owned(),
        FontId::proportional(12.0),
        theme::text_muted(),
    );
    ui.painter().galley(
        Pos2::new(
            rect.right() - 48.0 - 12.0 - g.size().x,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::text_muted(),
    );
    chevron(
        ui,
        Pos2::new(rect.right() - 12.0 - 6.0, rect.center().y),
        expanded,
        theme::text_faint(),
    );
    let hit = Rect::from_min_max(
        Pos2::new(cb.right(), rect.top()),
        Pos2::new(rect.right() - 50.0, rect.bottom()),
    );
    let resp = ui.interact(hit, egui::Id::unique("st_other_expand"), Sense::click());
    (cb_resp.clicked(), resp.clicked())
}

/// 按会话行（头像 36 + 标题 + 分类小色点 + 右侧「大小 · 文件数」）。返回是否点击。
fn chat_usage_row(ui: &mut Ui, chat: &ChatUsage, salt: usize) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, theme::list_hover());
    }
    let other = chat.title.contains("其他会话");
    let avatar_center = Pos2::new(rect.left() + 16.0 + 18.0, rect.top() + 26.0);
    if other {
        circle_icon(
            ui,
            avatar_center,
            36.0,
            Icon::MessagesSquare,
            theme::segmented_track(),
            theme::text_faint(),
        );
    } else {
        avatars::paint_account(
            ui,
            Rect::from_center_size(avatar_center, Vec2::splat(36.0)),
            &chat.title,
            chat.accent,
            chat.photo.as_ref(),
            crate::ui::components::avatars::is_deleted_account_name(&chat.title),
            100,
            false,
            Priority::Low,
        );
    }
    let x = rect.left() + 16.0 + 36.0 + 12.0;
    widgets::text(
        ui,
        Pos2::new(x, rect.top() + 10.0),
        &chat.title,
        14.0,
        theme::text_primary(),
    );
    // 分类小色点
    let mut cx = x;
    for part in &chat.parts {
        let chip = format!("{} {}", part.label, fmt_mb(part.size_mb));
        let g = ui
            .painter()
            .layout_no_wrap(chip, FontId::proportional(11.0), theme::text_faint());
        let g_w = g.size().x;
        if cx + 10.0 + g_w > rect.right() - 120.0 {
            break;
        }
        ui.painter().circle_filled(
            Pos2::new(cx + 3.0, rect.top() + 38.0),
            3.0,
            palette(part.color),
        );
        ui.painter().galley(
            Pos2::new(cx + 8.0, rect.top() + 31.0),
            g,
            theme::text_faint(),
        );
        cx += 8.0 + g_w + 8.0;
    }
    let right = format!("{} · {}", fmt_mb(chat.size_mb), chat.count);
    let g = ui
        .painter()
        .layout_no_wrap(right, FontId::proportional(12.0), theme::text_muted());
    ui.painter().galley(
        Pos2::new(rect.right() - 16.0 - g.size().x, rect.top() + 14.0),
        g,
        theme::text_muted(),
    );
    let _ = salt;
    resp.clicked()
}

pub fn storage_detail_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    let mut out = PageOutcome::default();
    let changed = false;

    let mut refresh = false;
    out.back = kit::page_header(
        ui,
        &crate::i18n::tr("StorageUsage", "存储使用情况"),
        |right| {
            let (rect, _) = right.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
            if kit::icon_button(
                right,
                rect,
                "storage_refresh",
                Icon::RotateCcw,
                theme::text_muted(),
            ) {
                refresh = true;
            }
        },
    );
    if refresh {
        out.commands
            .push(SettingsCommand::RefreshPage(SettingsPage::StorageDetail));
    }
    header_scroll_body(
        ui,
        &crate::i18n::tr("StorageUsage", "存储使用情况"),
        |ui| {
            let ex = &mut settings.storage_extra;

            let total = ex.storage_total_mb();
            let total_count = ex.storage_total_count();

            // A. 总占用 + 分类明细
            kit::card(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(20))
                    .show(ui, |ui| {
                        let slices: Vec<(f32, Color32)> = ex
                            .storage_types
                            .iter()
                            .map(|row| (row.size_mb as f32, palette(row.color)))
                            .collect();
                        donut_chart(
                            ui,
                            &slices,
                            &fmt_mb(total),
                            &crate::i18n::tr("Files", "{0} files").replacen(
                                "{0}",
                                &total_count.to_string(),
                                1,
                            ),
                        );
                        ui.add_space(20.0);

                        let top_rows: Vec<(usize, String, u32, usize)> = ex
                            .storage_types
                            .iter()
                            .enumerate()
                            .filter(|(_, row)| !row.other)
                            .map(|(i, row)| (i, row.label.to_owned(), row.size_mb, row.color))
                            .collect();
                        for (i, label, size, color) in top_rows {
                            let checked = ex.storage_selected.contains(&i);
                            if type_row(
                                ui,
                                i,
                                &label,
                                &fmt_mb(size),
                                &pct_text(size, total),
                                palette(color),
                                checked,
                                0.0,
                            ) {
                                if checked {
                                    ex.storage_selected.retain(|x| *x != i);
                                } else {
                                    ex.storage_selected.push(i);
                                }
                            }
                        }

                        let rest_rows: Vec<(usize, String, u32, usize)> = ex
                            .storage_types
                            .iter()
                            .enumerate()
                            .filter(|(_, row)| row.other)
                            .map(|(i, row)| (i, row.label.to_owned(), row.size_mb, row.color))
                            .collect();
                        if !rest_rows.is_empty() {
                            let rest_mb: u32 = rest_rows.iter().map(|(_, _, size, _)| *size).sum();
                            let all_selected = rest_rows
                                .iter()
                                .all(|(i, ..)| ex.storage_selected.contains(i));
                            let (check, expand) = other_row(
                                ui,
                                &fmt_mb(rest_mb),
                                &pct_text(rest_mb, total),
                                all_selected,
                                ex.storage_expanded_other,
                            );
                            if check {
                                if all_selected {
                                    for (i, ..) in &rest_rows {
                                        ex.storage_selected.retain(|x| x != i);
                                    }
                                } else {
                                    for (i, ..) in &rest_rows {
                                        if !ex.storage_selected.contains(i) {
                                            ex.storage_selected.push(*i);
                                        }
                                    }
                                    ex.storage_expanded_other = true;
                                }
                            }
                            if expand {
                                ex.storage_expanded_other = !ex.storage_expanded_other;
                            }
                            if ex.storage_expanded_other {
                                for (i, label, size, color) in &rest_rows {
                                    let checked = ex.storage_selected.contains(i);
                                    if type_row(
                                        ui,
                                        *i,
                                        label,
                                        &fmt_mb(*size),
                                        &pct_text(*size, total),
                                        palette(*color),
                                        checked,
                                        20.0,
                                    ) {
                                        if checked {
                                            ex.storage_selected.retain(|x| x != i);
                                        } else {
                                            ex.storage_selected.push(*i);
                                        }
                                    }
                                }
                            }
                        }

                        // 清理操作条（border-t，左全选 / 右红色清理按钮）
                        ui.add_space(8.0);
                        kit::divider(ui);
                        ui.add_space(6.0);
                        let (actions, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 34.0),
                            Sense::hover(),
                        );
                        let all_selected = !ex.storage_types.is_empty()
                            && (0..ex.storage_types.len())
                                .all(|i| ex.storage_selected.contains(&i));
                        let selected_size: u32 = ex
                            .storage_selected
                            .iter()
                            .filter_map(|i| ex.storage_types.get(*i))
                            .map(|row| row.size_mb)
                            .sum();
                        let mut left = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(Rect::from_min_max(
                                    Pos2::new(actions.left(), actions.top()),
                                    Pos2::new(actions.left() + 120.0, actions.bottom()),
                                ))
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        let toggle_label = if all_selected {
                            crate::i18n::tr_own("清空选择")
                        } else {
                            crate::i18n::tr("SelectAll", "全选")
                        };
                        if kit::small_button(&mut left, &toggle_label, false) {
                            if all_selected {
                                ex.storage_selected.clear();
                            } else {
                                ex.storage_selected = (0..ex.storage_types.len()).collect();
                            }
                        }
                        let mut right = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(Rect::from_min_max(
                                    Pos2::new(actions.right() - 200.0, actions.top()),
                                    Pos2::new(actions.right(), actions.bottom()),
                                ))
                                .layout(Layout::right_to_left(Align::Center)),
                        );
                        let clean_label = if selected_size > 0 {
                            format!("清理选中 · {}", fmt_mb(selected_size))
                        } else {
                            crate::i18n::tr_text("清理选中")
                        };
                        if red_button(&mut right, &clean_label, selected_size > 0) {
                            ex.storage_clear_confirm = Some(usize::MAX);
                        }
                    });
            });

            if ex.storage_clear_confirm == Some(usize::MAX) {
                let selected_size: u32 = ex
                    .storage_selected
                    .iter()
                    .filter_map(|i| ex.storage_types.get(*i))
                    .map(|row| row.size_mb)
                    .sum();
                if let Some(ok) = confirm_strip(
                    ui,
                    &format!("清理选中的本地缓存 {}？", fmt_mb(selected_size)),
                    &crate::i18n::tr("CacheClear", "清理"),
                ) {
                    ex.storage_clear_confirm = None;
                    if ok {
                        let file_types: Vec<String> = ex
                            .storage_selected
                            .iter()
                            .filter_map(|index| ex.storage_types.get(*index))
                            .map(|row| row.file_type.clone())
                            .collect();
                        if !file_types.is_empty() {
                            out.commands.push(SettingsCommand::ClearStorage {
                                file_types,
                                chat_id: None,
                            });
                        }
                        ex.storage_selected.clear();
                    }
                }
            }
            ui.add_space(32.0);

            // B. 按会话
            kit::section_header(ui, "按会话");
            kit::caption(ui, "仅单独列出占用最大的 50 个会话，其余归入「其他会话」。");
            ui.add_space(6.0);
            kit::card(ui, |ui| {
                let chat_count = ex.storage_chats.len();
                for i in 0..chat_count {
                    if i > 0 {
                        kit::divider(ui);
                    }
                    let chat = ex.storage_chats[i].clone();
                    let other = chat.title.contains("其他会话");
                    if chat_usage_row(ui, &chat, i) && !other {
                        if ex.storage_expanded_chat == Some(i) {
                            ex.storage_expanded_chat = None;
                            ex.storage_chat_confirm = false;
                        } else {
                            ex.storage_expanded_chat = Some(i);
                            ex.storage_chat_selected = vec![true; chat.parts.len()];
                            ex.storage_chat_confirm = false;
                        }
                    }
                    if ex.storage_expanded_chat == Some(i) {
                        if ex.storage_chat_selected.len() != chat.parts.len() {
                            ex.storage_chat_selected = vec![true; chat.parts.len()];
                        }
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: 64,
                                right: 16,
                                top: 2,
                                bottom: 8,
                            })
                            .show(ui, |ui| {
                                for (j, part) in chat.parts.iter().enumerate() {
                                    let (row, _) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width(), 28.0),
                                        Sense::hover(),
                                    );
                                    let cb = Rect::from_center_size(
                                        Pos2::new(row.left() + 8.0, row.center().y),
                                        Vec2::splat(16.0),
                                    );
                                    let resp = ui.interact(
                                        cb,
                                        egui::Id::unique(("st_chat_part", i, j)),
                                        Sense::click(),
                                    );
                                    let checked =
                                        *ex.storage_chat_selected.get(j).unwrap_or(&false);
                                    paint_check(ui, cb, checked);
                                    if resp.clicked() {
                                        if let Some(v) = ex.storage_chat_selected.get_mut(j) {
                                            *v = !*v;
                                        }
                                    }
                                    let dot = Pos2::new(cb.right() + 13.0, row.center().y);
                                    ui.painter().circle_filled(dot, 5.0, palette(part.color));
                                    widgets::text(
                                        ui,
                                        Pos2::new(dot.x + 13.0, row.center().y - 9.0),
                                        &part.label,
                                        14.0,
                                        theme::text_primary(),
                                    );
                                    let g = ui.painter().layout_no_wrap(
                                        fmt_mb(part.size_mb),
                                        FontId::proportional(12.0),
                                        theme::text_muted(),
                                    );
                                    ui.painter().galley(
                                        Pos2::new(
                                            row.right() - g.size().x,
                                            row.center().y - g.size().y * 0.5,
                                        ),
                                        g,
                                        theme::text_muted(),
                                    );
                                }
                                let (footer, _) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 34.0),
                                    Sense::hover(),
                                );
                                let mut left = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(Rect::from_min_max(
                                            Pos2::new(footer.left(), footer.top()),
                                            Pos2::new(footer.left() + 100.0, footer.bottom()),
                                        ))
                                        .layout(Layout::left_to_right(Align::Center)),
                                );
                                if kit::small_button(
                                    &mut left,
                                    &crate::i18n::tr("Cancel", "取消"),
                                    false,
                                ) {
                                    ex.storage_expanded_chat = None;
                                    ex.storage_chat_confirm = false;
                                }
                                let mut right = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(Rect::from_min_max(
                                            Pos2::new(footer.right() - 180.0, footer.top()),
                                            Pos2::new(footer.right(), footer.bottom()),
                                        ))
                                        .layout(Layout::right_to_left(Align::Center)),
                                );
                                let selected_mb: u32 = chat
                                    .parts
                                    .iter()
                                    .enumerate()
                                    .filter(|(j, _)| {
                                        *ex.storage_chat_selected.get(*j).unwrap_or(&false)
                                    })
                                    .map(|(_, part)| part.size_mb)
                                    .sum();
                                if red_button(
                                    &mut right,
                                    &format!("清理 · {}", fmt_mb(selected_mb)),
                                    ex.storage_chat_selected.iter().any(|v| *v),
                                ) {
                                    ex.storage_chat_confirm = true;
                                }
                                if ex.storage_chat_confirm {
                                    if let Some(ok) = confirm_strip(
                                        ui,
                                        &format!(
                                            "将清理「{}」的本地缓存 {}，之后需要时会重新下载。",
                                            chat.title,
                                            fmt_mb(selected_mb)
                                        ),
                                        &crate::i18n::tr("CacheClear", "清理"),
                                    ) {
                                        ex.storage_chat_confirm = false;
                                        if ok {
                                            let file_types: Vec<String> = chat
                                                .parts
                                                .iter()
                                                .enumerate()
                                                .filter(|(index, _)| {
                                                    *ex.storage_chat_selected
                                                        .get(*index)
                                                        .unwrap_or(&false)
                                                })
                                                .map(|(_, part)| part.file_type.clone())
                                                .collect();
                                            if !file_types.is_empty() {
                                                out.commands.push(SettingsCommand::ClearStorage {
                                                    file_types,
                                                    chat_id: Some(chat.chat_id),
                                                });
                                            }
                                            ex.storage_expanded_chat = None;
                                        }
                                    }
                                }
                            });
                    }
                }
            });
        },
    );

    out.changed = changed;
    out.open = None;
    out
}
