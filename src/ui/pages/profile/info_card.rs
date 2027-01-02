//! 个人信息卡与机器人区块：信息行模型、取值配色、行高与机器人按钮块。

use super::paint::{
    action_tile_bg, action_tile_hover_bg, card_border, card_glass, card_row_hover, copy_button_bg,
    copy_button_fg, galley_w, paint_text, paint_text_weighted, paint_wrapped, wrapped_height,
};
use super::state::{ProfileOutcome, ProfileUiAction, ProfileUiState};
use crate::store::message::TextEntity;
use crate::store::profile::{BotPanel, ProfileData};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::rich_text;
use crate::ui::components::widgets;
use eframe::egui::{Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

// ── 个人信息卡 ──────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InfoRowTrailing {
    None,
    CopyButton,
    ExternalLink,
    Chevron,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InfoRowKind {
    Plain,
    Hours,
}

pub(super) struct InfoRow {
    pub(super) icon: Icon,
    pub(super) value: String,
    pub(super) label: String,
    pub(super) bold: bool,
    pub(super) extra_usernames: Vec<String>,
    /// 简介的 TDLib 富文本实体（只有简介行非空；其它行为空）。
    pub(super) entities: Vec<TextEntity>,
    /// true = 按富文本绘制（简介行），false = 单色文本。
    pub(super) rich: bool,
    pub(super) sub_value: Option<String>,
    pub(super) copy_value: Option<String>,
    pub(super) trailing: InfoRowTrailing,
    pub(super) kind: InfoRowKind,
}

pub(super) fn info_rows(data: &ProfileData) -> Vec<InfoRow> {
    let mut rows = Vec::new();
    let plain = |icon, value: String, label: String, bold| InfoRow {
        icon,
        value,
        label,
        bold,
        extra_usernames: Vec::new(),
        entities: Vec::new(),
        rich: false,
        sub_value: None,
        copy_value: None,
        trailing: InfoRowTrailing::None,
        kind: InfoRowKind::Plain,
    };
    if let Some(bio) = &data.bio {
        let mut row = plain(
            Icon::Info,
            bio.clone(),
            crate::i18n::tr("UserBio", "BioLimitTitle"),
            false,
        );
        row.entities = data.bio_entities.clone();
        row.rich = true;
        rows.push(row);
    }
    if let Some(note) = &data.note {
        rows.push(plain(
            Icon::FileText,
            note.clone(),
            crate::i18n::tr_owned("ProfileNotes"),
            false,
        ));
    }
    if let Some(phone) = &data.phone {
        // 显示走和「编辑资料 → 手机号」同一份格式化（+86 199 3852 1535）。
        // TDLib 的 user.phone_number 既没有加号也没有分组，直接上屏就是 8619938521535；
        // 复制沿用格式化后的文本（CopyableText 复制的也是 phoneDisplay）。
        let display = crate::phone::format_display(phone);
        let display = if display.is_empty() {
            phone.clone()
        } else {
            display
        };
        let mut row = plain(
            Icon::Phone,
            display.clone(),
            crate::i18n::tr("Phone", "ActionBotDocumentPhone"),
            false,
        );
        row.copy_value = Some(display);
        rows.push(row);
    }
    if let Some(username) = &data.username {
        // 行首已经有 @ 图标：正文只画用户名，复制值仍保留完整的「@用户名」。
        let username = username.trim().trim_start_matches('@');
        let value = username.to_owned();
        rows.push(InfoRow {
            icon: Icon::AtSign,
            copy_value: Some(format!("@{username}")),
            value,
            label: crate::i18n::tr("Username", "UseProxyUsername"),
            bold: true,
            extra_usernames: data
                .extra_usernames
                .iter()
                .map(|u| format!("@{}", u.trim_start_matches('@')))
                .collect(),
            entities: Vec::new(),
            rich: false,
            sub_value: None,
            trailing: InfoRowTrailing::None,
            kind: InfoRowKind::Plain,
        });
    }
    if let Some(birthday) = &data.birthday {
        rows.push(plain(
            Icon::Cake,
            birthday.clone(),
            crate::i18n::tr("ProfileBirthday", "ProfileBirthday"),
            false,
        ));
    }
    match &data.business {
        Some(business) if !business.address.is_empty() => rows.push(InfoRow {
            icon: Icon::MapPin,
            value: business.address.clone(),
            label: crate::i18n::tr("AttachLocation", "ChatLocation"),
            bold: false,
            extra_usernames: Vec::new(),
            entities: Vec::new(),
            rich: false,
            sub_value: Some(format!(
                "{:.4}, {:.4}",
                business.latitude, business.longitude
            )),
            copy_value: None,
            trailing: InfoRowTrailing::ExternalLink,
            kind: InfoRowKind::Plain,
        }),
        _ => {
            if let Some(location) = &data.location {
                rows.push(plain(
                    Icon::MapPin,
                    location.clone(),
                    crate::i18n::tr("AttachLocation", "ChatLocation"),
                    false,
                ));
            }
        }
    }
    if let Some(business) = &data.business {
        if !business.hours.is_empty() {
            rows.push(InfoRow {
                icon: Icon::Clock,
                value: business.open_text.clone(),
                label: crate::i18n::tr("PremiumBusinessOpeningHours", "BusinessHoursDayOpenHour"),
                bold: false,
                extra_usernames: Vec::new(),
                entities: Vec::new(),
                rich: false,
                sub_value: None,
                copy_value: None,
                trailing: InfoRowTrailing::Chevron,
                kind: InfoRowKind::Hours,
            });
        }
    }
    // ID 行恒有（web 频道 / 群组与用户模式都是无条件渲染）。频道 / 超级群的 chat id
    // 是负数（-100…），不能按 > 0 过滤；只跳过自己资料页在 getMe 之前的占位 0。
    if data.id != 0 {
        rows.push(InfoRow {
            icon: Icon::IdCard,
            value: data.id.to_string(),
            label: "ID".to_owned(),
            bold: false,
            extra_usernames: Vec::new(),
            entities: Vec::new(),
            rich: false,
            sub_value: None,
            copy_value: Some(data.id.to_string()),
            trailing: if data.is_self() {
                InfoRowTrailing::None
            } else {
                InfoRowTrailing::CopyButton
            },
            kind: InfoRowKind::Plain,
        });
    }
    rows
}

pub(super) fn info_card(
    ui: &mut Ui,
    data: &ProfileData,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
) {
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!(
            "[profile-debug] info_card enter rows={}",
            info_rows(data).len()
        );
    }
    let rows = info_rows(data);
    if rows.is_empty() && data.bot.is_none() {
        if data.is_self() && data.id <= 0 {
            ui.add_space(16.0);
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::hover());
            widgets::spinner_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(20.0)));
        }
        return;
    }
    ui.add_space(16.0);
    let full_w = ui.available_width();
    let side = if full_w >= 220.0 { 16.0 } else { 0.0 };
    let card_w = (full_w - side * 2.0).max(1.0);
    let pad = 14.0;
    let icon_w = 20.0;
    let gap = 12.0;
    let mut heights = Vec::with_capacity(rows.len());
    let mut total_h = 0.0;
    for row in &rows {
        let h = info_row_height(ui, row, card_w, data, state);
        heights.push(h);
        total_h += h;
    }
    if let Some(bot) = &data.bot {
        total_h += bot_block_height(ui, data, bot, card_w, !rows.is_empty());
    }
    let (slot, _) = ui.allocate_exact_size(Vec2::new(full_w, total_h), Sense::hover());
    let card = Rect::from_min_size(
        Pos2::new(slot.left() + side, slot.top()),
        Vec2::new(card_w, total_h),
    );
    ui.painter().rect_filled(card, 16.0, card_glass());
    ui.painter().rect_stroke(
        card,
        16.0,
        Stroke::new(1.0, card_border()),
        StrokeKind::Inside,
    );

    let text_x = card.left() + pad + icon_w + gap;
    let mut y = card.top();
    for (i, row) in rows.iter().enumerate() {
        let h = heights[i];
        if i > 0 {
            ui.painter().rect_filled(
                Rect::from_min_size(Pos2::new(card.left(), y), Vec2::new(card.width(), 1.0)),
                0.0,
                theme::divider(),
            );
        }
        let row_rect = Rect::from_min_size(Pos2::new(card.left(), y), Vec2::new(card.width(), h));
        let interactive = row.copy_value.is_some() || row.trailing != InfoRowTrailing::None;
        // 所有行都取 click 语义：右键菜单要对每行可用（左键复制仍由 trailing /
        // copy_value 分支自己判，非可点行的左键没有副作用）。
        let resp = ui.interact(
            row_rect,
            ui.scope_id().with(("profile_info_row", i)),
            Sense::click(),
        );
        if interactive && resp.hovered() {
            // 可点行整行 `hover:bg-gray-50 dark:hover:bg-gray-800`，卡片
            // `rounded-2xl overflow-hidden` 负责裁圆角。这里等价：首末行跟卡片圆角走
            // （末行是 bot 区块时的行不取圆角，由 bot 区块收底），并裁剪到卡片内。
            let last = i + 1 == rows.len() && data.bot.is_none();
            card_row_hover(ui, card, row_rect, 16.0, i == 0, last);
        }
        icons::paint(
            ui,
            row.icon,
            Rect::from_min_size(
                Pos2::new(row_rect.left() + pad, row_rect.top() + pad + 1.0),
                Vec2::splat(icon_w),
            ),
            theme::text_faint(),
        );
        let right_reserved = match row.trailing {
            InfoRowTrailing::CopyButton => 80.0,
            InfoRowTrailing::ExternalLink | InfoRowTrailing::Chevron => 32.0,
            InfoRowTrailing::None => 0.0,
        };
        let max_w = (row_rect.right() - pad - right_reserved - text_x).max(32.0);
        let value_h = if row.rich {
            let options = rich_text::Options {
                color: info_value_color(data, row),
                max_width: max_w,
                ..Default::default()
            };
            let painted = rich_text::paint(
                ui,
                Pos2::new(text_x, row_rect.top() + pad),
                &row.value,
                &row.entities,
                &options,
            );
            if let Some(target) = painted.clicked {
                out.push(ProfileUiAction::OpenLink(target));
            }
            painted.height
        } else if row.value.contains('\n') {
            paint_wrapped(
                ui,
                Pos2::new(text_x, row_rect.top() + pad),
                &row.value,
                14.0,
                info_value_color(data, row),
                max_w,
            )
        } else {
            // 主用户名使用 Bold 字体面。
            let weight = if row.bold {
                theme::TextWeight::Bold
            } else {
                theme::TextWeight::Regular
            };
            paint_text_weighted(
                ui,
                Pos2::new(text_x, row_rect.top() + pad),
                &row.value,
                14.0,
                info_value_color(data, row),
                max_w,
                weight,
            );
            20.0
        };
        // 手机号 / 用户名整行可点复制；ID 行有右侧「复制」按钮，点文本仍可复制
        // （`CopyableText`），按 trailing 分流避免一次点击复制两次。
        let whole_row_copy = row.trailing == InfoRowTrailing::None;
        if !whole_row_copy {
            if let Some(copy) = row.copy_value.as_ref() {
                let value_rect = Rect::from_min_size(
                    Pos2::new(text_x, row_rect.top() + pad),
                    Vec2::new(max_w, value_h),
                );
                if ui
                    .interact(
                        value_rect,
                        ui.scope_id().with(("profile_copy_value", i)),
                        Sense::click(),
                    )
                    .clicked()
                {
                    copy_text(ui, copy, out);
                }
            }
        }
        let mut label_y = row_rect.top() + pad + value_h + 2.0;
        if let Some(sub) = &row.sub_value {
            paint_text(
                ui,
                Pos2::new(text_x, label_y),
                sub,
                12.0,
                theme::brand(),
                max_w,
            );
            label_y += 18.0;
        }
        let mut extra_rects: Vec<Rect> = Vec::new();
        if !row.extra_usernames.is_empty() {
            let layout = layout_extra_usernames(ui, &row.extra_usernames, max_w);
            for (line_index, line) in layout.lines.iter().enumerate() {
                let line_y = label_y + line_index as f32 * 18.0;
                for &(extra_index, offset_x, w, comma_after) in line {
                    let username = &row.extra_usernames[extra_index];
                    // 附加用户名统一带 `@` 前缀（info_rows 已加好）；主用户名行首有 @ 图标，
                    // 正文才不画前缀。
                    let display = username.as_str();
                    let x = text_x + offset_x;
                    let r = Rect::from_min_size(Pos2::new(x, line_y), Vec2::new(w, 16.0));
                    extra_rects.push(r);
                    paint_text(
                        ui,
                        Pos2::new(x, line_y),
                        display,
                        12.0,
                        theme::brand(),
                        w + 1.0,
                    );
                    if comma_after {
                        paint_text(
                            ui,
                            Pos2::new(x + w + 6.0, line_y),
                            ",",
                            12.0,
                            theme::brand(),
                            4.0,
                        );
                    }
                    if ui
                        .interact(
                            r,
                            ui.scope_id()
                                .with(("profile_extra_username", i * 100 + extra_index)),
                            Sense::click(),
                        )
                        .clicked()
                    {
                        copy_text(ui, username, out);
                    }
                }
            }
            label_y += layout.lines.len().max(1) as f32 * 18.0;
        }
        // 整行复制：点在附加用户名上时由各自的点击区处理，不重复复制主用户名。
        if whole_row_copy {
            if let Some(copy) = row.copy_value.as_ref() {
                let over_extra = ui
                    .input(|input| input.pointer.hover_pos())
                    .map(|pos| extra_rects.iter().any(|rect| rect.contains(pos)))
                    .unwrap_or(false);
                if resp.clicked() && !over_extra {
                    copy_text(ui, copy, out);
                }
            }
        }
        paint_text(
            ui,
            Pos2::new(text_x, label_y),
            &row.label,
            12.0,
            theme::text_faint(),
            max_w,
        );
        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            eprintln!("[profile-debug] label done");
        }
        match row.trailing {
            InfoRowTrailing::CopyButton => {
                // `px-3 py-1.5 rounded-lg bg-gray-100 text-xs` + Copy 14 + 文字（12）。
                let btn = Rect::from_min_size(
                    Pos2::new(row_rect.right() - pad - 66.0, row_rect.center().y - 14.0),
                    Vec2::new(66.0, 28.0),
                );
                if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
                    eprintln!("[profile-debug] copy btn interact");
                }
                let btn_resp =
                    ui.interact(btn, ui.scope_id().with(("profile_copy", i)), Sense::click());
                if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
                    eprintln!("[profile-debug] copy btn interact done");
                }
                ui.painter()
                    .rect_filled(btn, 8.0, copy_button_bg(btn_resp.hovered()));
                if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
                    eprintln!("[profile-debug] copy icon");
                }
                icons::paint(
                    ui,
                    Icon::Copy,
                    Rect::from_center_size(
                        Pos2::new(btn.left() + 19.0, btn.center().y),
                        Vec2::splat(14.0),
                    ),
                    theme::text_muted(),
                );
                if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
                    eprintln!("[profile-debug] copy icon done");
                }
                paint_text(
                    ui,
                    Pos2::new(btn.left() + 30.0, btn.center().y - 7.0),
                    &crate::i18n::tr("Copy", "Copy"),
                    12.0,
                    copy_button_fg(),
                    28.0,
                );
                if btn_resp.clicked() {
                    copy_text(ui, &row.value, out);
                }
            }
            InfoRowTrailing::ExternalLink => {
                icons::paint(
                    ui,
                    Icon::ExternalLink,
                    Rect::from_center_size(
                        Pos2::new(row_rect.right() - pad - 8.0, row_rect.center().y),
                        Vec2::splat(16.0),
                    ),
                    theme::text_faint(),
                );
                if resp.clicked() {
                    if let Some(business) = &data.business {
                        out.push(ProfileUiAction::OpenLocation {
                            latitude: business.latitude,
                            longitude: business.longitude,
                        });
                    }
                }
            }
            InfoRowTrailing::Chevron => {
                icons::paint(
                    ui,
                    if state.hours_expanded {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    Rect::from_center_size(
                        Pos2::new(row_rect.right() - pad - 8.0, row_rect.center().y),
                        Vec2::splat(16.0),
                    ),
                    theme::text_faint(),
                );
                if resp.clicked() {
                    state.hours_expanded = !state.hours_expanded;
                    out.push(ProfileUiAction::ToggleBusinessHours);
                }
            }
            InfoRowTrailing::None => {}
        }
        // 行右键：资料区各行的复制菜单（用户问题 13；条目按内容可用性，空行不弹）。
        if resp.secondary_clicked() {
            if let Some(position) = ui.input(|input| input.pointer.interact_pos()) {
                let items = info_row_menu_entries(row);
                if !items.is_empty() {
                    state.info_menu = Some(super::state::InfoMenuRequest { position, items });
                    state.info_menu_just_opened = true;
                }
            }
        }
        if row.kind == InfoRowKind::Hours && state.hours_expanded {
            if let Some(business) = &data.business {
                let main_h = pad + value_h + 2.0 + 16.0 + pad;
                let mut detail_y = row_rect.top() + main_h + 4.0;
                for (day, time) in &business.hours {
                    paint_text(
                        ui,
                        Pos2::new(text_x, detail_y),
                        day,
                        12.0,
                        theme::text_muted(),
                        max_w * 0.45,
                    );
                    let time_w = galley_w(ui, time, 12.0).min(max_w * 0.5);
                    paint_text(
                        ui,
                        Pos2::new(row_rect.right() - pad - time_w, detail_y),
                        time,
                        12.0,
                        theme::text_faint(),
                        time_w + 1.0,
                    );
                    detail_y += 18.0;
                }
            }
        }
        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            eprintln!("[profile-debug] row done");
        }
        y += h;
    }
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!("[profile-debug] info_card rows done");
    }
    if let Some(bot) = &data.bot {
        draw_bot_block(
            ui,
            Rect::from_min_size(
                Pos2::new(card.left(), y),
                Vec2::new(card.width(), total_h - (y - card.top())),
            ),
            data,
            bot,
            !rows.is_empty(),
            out,
        );
    }
}

/// 资料区信息行的右键菜单条目：只放「复制」类，按内容可用性给出。
///
/// - 用户名行：复制（@name）+ 复制链接（t.me/name）；
/// - 有 copy_value 的行（手机号 / 链接等）：复制格式化后的可复制文本；
/// - 其它有文本的行（简介 / 生日 / 位置 / 群组信息）：复制原文；
/// - 空行不给条目（菜单不弹）。
pub(super) fn info_row_menu_entries(row: &InfoRow) -> Vec<super::state::InfoMenuEntry> {
    let mut items = Vec::new();
    let trimmed = row.value.trim();
    if let Some(username) = row
        .copy_value
        .as_deref()
        .and_then(|value| value.trim().strip_prefix('@'))
    {
        let is_username = !username.is_empty()
            && username
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
        if is_username {
            items.push(super::state::InfoMenuEntry {
                label: crate::i18n::tr("CopyUsername", "复制用户名"),
                value: format!("@{username}"),
            });
            items.push(super::state::InfoMenuEntry {
                label: crate::i18n::tr("CopyLink", "FragmentUsernameCopy"),
                value: format!("https://t.me/{username}"),
            });
            return items;
        }
    }
    let copy = row
        .copy_value
        .as_ref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .unwrap_or(trimmed);
    if !copy.is_empty() {
        items.push(super::state::InfoMenuEntry {
            label: crate::i18n::tr("Copy", "Copy"),
            value: copy.to_string(),
        });
    }
    items
}

fn info_value_color(data: &ProfileData, row: &InfoRow) -> Color32 {
    if row.kind == InfoRowKind::Hours {
        if data.business.as_ref().map(|b| b.is_open).unwrap_or(false) {
            theme::success()
        } else {
            theme::error()
        }
    } else {
        theme::text_primary()
    }
}

fn info_row_height(
    ui: &Ui,
    row: &InfoRow,
    card_w: f32,
    data: &ProfileData,
    state: &ProfileUiState,
) -> f32 {
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!(
            "[profile-debug] row_height label={} value_len={} newlines={} bold={} bytes={:?}",
            row.label,
            row.value.len(),
            row.value.bytes().filter(|b| *b == b'\n').count(),
            row.bold,
            row.value.bytes().collect::<Vec<_>>()
        );
    }
    let pad = 14.0;
    let right_reserved = match row.trailing {
        InfoRowTrailing::CopyButton => 72.0,
        InfoRowTrailing::ExternalLink | InfoRowTrailing::Chevron => 32.0,
        InfoRowTrailing::None => 0.0,
    };
    let max_w = (card_w - pad * 2.0 - 20.0 - 12.0 - right_reserved).max(32.0);
    let value_h = if row.rich {
        let options = rich_text::Options {
            max_width: max_w,
            ..Default::default()
        };
        rich_text::height(ui, &row.value, &row.entities, &options)
    } else if row.value.contains('\n') {
        wrapped_height(ui, &row.value, 14.0, max_w)
    } else {
        20.0
    };
    let extras = if row.extra_usernames.is_empty() {
        0.0
    } else {
        let pad = 14.0;
        let right_reserved = match row.trailing {
            InfoRowTrailing::CopyButton => 72.0,
            InfoRowTrailing::ExternalLink | InfoRowTrailing::Chevron => 32.0,
            InfoRowTrailing::None => 0.0,
        };
        let max_w = (card_w - pad * 2.0 - 20.0 - 12.0 - right_reserved).max(32.0);
        let lines = layout_extra_usernames(ui, &row.extra_usernames, max_w)
            .lines
            .len()
            .max(1);
        lines as f32 * 18.0
    };
    let sub = if row.sub_value.is_some() { 18.0 } else { 0.0 };
    let mut h = pad + value_h + 2.0 + extras + sub + 16.0 + pad;
    if row.kind == InfoRowKind::Hours && state.hours_expanded {
        h += 4.0
            + data
                .business
                .as_ref()
                .map(|b| b.hours.len() as f32 * 18.0)
                .unwrap_or(0.0);
    }
    h
}

/// 附加用户名的换行布局：每项 `(index, 行内 x 偏移, 文字宽, 后面是否跟逗号)`。
/// 宽度不足以放下当前用户名时换到下一行，不再直接丢弃后续用户名。
struct ExtraUsernameLayout {
    lines: Vec<Vec<(usize, f32, f32, bool)>>,
}

fn layout_extra_usernames(ui: &Ui, extras: &[String], max_w: f32) -> ExtraUsernameLayout {
    let comma_w = galley_w(ui, ",", 12.0);
    let mut lines: Vec<Vec<(usize, f32, f32, bool)>> = Vec::new();
    let mut line: Vec<(usize, f32, f32, bool)> = Vec::new();
    let mut x = 0.0_f32;
    for (index, username) in extras.iter().enumerate() {
        let display = username.as_str();
        let w = galley_w(ui, display, 12.0);
        let has_comma = index + 1 < extras.len();
        let need = w + if has_comma { 6.0 + comma_w } else { 0.0 };
        if !line.is_empty() && x + need > max_w {
            lines.push(std::mem::take(&mut line));
            x = 0.0;
        }
        line.push((index, x, w, has_comma));
        x += need + if has_comma { 4.0 } else { 0.0 };
    }
    if !line.is_empty() {
        lines.push(line);
    }
    ExtraUsernameLayout { lines }
}

pub(super) fn copy_text(ui: &Ui, text: &str, out: &mut ProfileOutcome) {
    ui.ctx().copy_text(text.to_owned());
    // 成功 toast 统一由 App 侧处理 `ProfileUiAction::CopyText` 时弹出，
    // 否则这枚按钮和右键信息行菜单会各弹一次 / 弹得不一样。
    out.push(ProfileUiAction::CopyText(text.to_owned()));
}

fn bot_block_height(
    ui: &Ui,
    data: &ProfileData,
    panel: &BotPanel,
    card_w: f32,
    with_divider: bool,
) -> f32 {
    let inner = (card_w - 28.0).max(32.0);
    let mut h = 28.0 + 20.0 + if with_divider { 1.0 } else { 0.0 };
    let actions = usize::from(panel.has_main_web_app)
        + usize::from(panel.can_join_groups && !data.is_support);
    if actions > 0 {
        h += 12.0 + actions as f32 * 40.0 + (actions.saturating_sub(1)) as f32 * 8.0;
    }
    let description = if panel.short_description.is_empty() {
        &panel.description
    } else {
        &panel.short_description
    };
    if !description.is_empty() {
        h += 12.0 + wrapped_height(ui, description, 14.0, inner);
    }
    if !panel.commands.is_empty() {
        h += 8.0 + panel.commands.iter().take(8).count() as f32 * 20.0;
    }
    h
}

fn draw_bot_block(
    ui: &mut Ui,
    rect: Rect,
    data: &ProfileData,
    panel: &BotPanel,
    with_divider: bool,
    out: &mut ProfileOutcome,
) {
    if with_divider {
        ui.painter().rect_filled(
            Rect::from_min_size(rect.min, Vec2::new(rect.width(), 1.0)),
            0.0,
            theme::divider(),
        );
    }
    let pad = 14.0;
    let mut y = rect.top() + pad + if with_divider { 1.0 } else { 0.0 };
    icons::paint(
        ui,
        Icon::Bot,
        Rect::from_min_size(Pos2::new(rect.left() + pad, y), Vec2::splat(20.0)),
        theme::text_faint(),
    );
    paint_text(
        ui,
        Pos2::new(rect.left() + pad + 28.0, y + 2.0),
        &crate::i18n::tr("FilterBots", "ChannelBots"),
        14.0,
        theme::text_primary(),
        rect.width() - pad * 2.0 - 28.0,
    );
    y += 32.0;
    if panel.has_main_web_app || panel.can_join_groups {
        if panel.has_main_web_app {
            let button = Rect::from_min_size(
                Pos2::new(rect.left() + pad, y),
                Vec2::new(rect.width() - pad * 2.0, 40.0),
            );
            let resp = ui.interact(
                button,
                ui.scope_id().with("profile_bot_miniapp"),
                Sense::click(),
            );
            ui.painter().rect_filled(
                button,
                12.0,
                if resp.hovered() {
                    theme::blend(theme::brand(), Color32::WHITE, 0.12)
                } else {
                    theme::brand()
                },
            );
            icons::paint(
                ui,
                Icon::Globe,
                Rect::from_center_size(
                    Pos2::new(button.center().x - 40.0, button.center().y),
                    Vec2::splat(16.0),
                ),
                theme::on_brand(),
            );
            let label = panel
                .menu_button_text
                .clone()
                .unwrap_or_else(|| crate::i18n::tr_owned("own.common.open_mini_app_2"));
            paint_text(
                ui,
                Pos2::new(button.center().x - 26.0, button.center().y - 8.0),
                &label,
                14.0,
                theme::on_brand(),
                button.width() - 60.0,
            );
            if resp.clicked() {
                out.push(ProfileUiAction::OpenBotMiniApp);
            }
            y += 48.0;
        }
        if panel.can_join_groups && !data.is_support {
            let button = Rect::from_min_size(
                Pos2::new(rect.left() + pad, y),
                Vec2::new(rect.width() - pad * 2.0, 40.0),
            );
            let resp = ui.interact(
                button,
                ui.scope_id().with("profile_bot_add_group"),
                Sense::click(),
            );
            ui.painter().rect_filled(
                button,
                12.0,
                if resp.hovered() {
                    action_tile_hover_bg()
                } else {
                    action_tile_bg(38)
                },
            );
            icons::paint(
                ui,
                Icon::Users,
                Rect::from_center_size(
                    Pos2::new(button.center().x - 52.0, button.center().y),
                    Vec2::splat(16.0),
                ),
                theme::text_primary(),
            );
            paint_text(
                ui,
                Pos2::new(button.center().x - 38.0, button.center().y - 8.0),
                &crate::i18n::tr("AddToGroupOrChannel", "添加到群组或频道"),
                14.0,
                theme::text_primary(),
                button.width() - 70.0,
            );
            if resp.clicked() {
                out.push(ProfileUiAction::AddBotToGroup(data.id));
            }
            y += 48.0;
        }
    }
    let description = if panel.short_description.is_empty() {
        &panel.description
    } else {
        &panel.short_description
    };
    if !description.is_empty() {
        y += 12.0;
        y += paint_wrapped(
            ui,
            Pos2::new(rect.left() + pad, y),
            description,
            14.0,
            theme::text_muted(),
            rect.width() - pad * 2.0,
        );
    }
    if !panel.commands.is_empty() {
        y += 8.0;
        for command in panel.commands.iter().take(8) {
            let command_label = format!("/{}", command.command);
            let w = paint_text(
                ui,
                Pos2::new(rect.left() + pad, y),
                &command_label,
                14.0,
                theme::brand(),
                rect.width() * 0.35,
            );
            if !command.description.is_empty() {
                paint_text(
                    ui,
                    Pos2::new(rect.left() + pad + w + 8.0, y),
                    &command.description,
                    14.0,
                    theme::text_muted(),
                    rect.width() - pad * 2.0 - w - 8.0,
                );
            }
            y += 20.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::models::{ChatItem, ChatKind, ContactItem};

    fn chat_profile(kind: ChatKind, id: i64) -> ProfileData {
        crate::store::profile::for_chat(&ChatItem {
            id,
            kind,
            title: "T".to_owned(),
            ..ChatItem::default()
        })
    }

    fn id_row(data: &ProfileData) -> Option<InfoRow> {
        info_rows(data)
            .into_iter()
            .find(|row| row.icon == Icon::IdCard)
    }

    /// 频道 / 超级群的 chat id 是负数（-100…）：ID 行必须照样显示，且值就是 chat id。
    #[test]
    fn channel_and_group_show_negative_chat_id() {
        for kind in [ChatKind::Channel, ChatKind::Group] {
            let data = chat_profile(kind, -1_002_345_678_901);
            let row = id_row(&data).expect("频道 / 群组资料页应有 ID 行");
            assert_eq!(row.value, "-1002345678901");
            assert_eq!(row.copy_value.as_deref(), Some("-1002345678901"));
            assert_eq!(row.trailing, InfoRowTrailing::CopyButton);
        }
    }

    /// 普通群（basicGroup）的 chat id 同样是负数，同样要有 ID 行。
    #[test]
    fn basic_group_shows_id() {
        let data = chat_profile(ChatKind::Group, -42);
        assert_eq!(id_row(&data).expect("普通群应有 ID 行").value, "-42");
    }

    /// 用户资料页显示 user id，且保留复制按钮。
    #[test]
    fn user_profile_shows_id_with_copy_button() {
        let data = crate::store::profile::for_contact(&ContactItem {
            id: 8292213927,
            name: "U".to_owned(),
            ..ContactItem::default()
        });
        let row = id_row(&data).expect("用户资料页应有 ID 行");
        assert_eq!(row.value, "8292213927");
        assert_eq!(row.trailing, InfoRowTrailing::CopyButton);
    }

    /// 自己资料页：getMe 回来前 id 是占位 0，不画 ID 行；回来后显示但不给复制按钮。
    #[test]
    fn own_profile_skips_placeholder_id_and_hides_copy() {
        let mut data =
            crate::store::profile::for_self(&(String::new(), String::new(), 0), None, None);
        // 示例构建会给固定示例 id，这里显式回到真实链路的占位 0。
        data.id = 0;
        assert!(id_row(&data).is_none(), "占位 0 不应出现 ID 行");

        data.id = 8292213927;
        let row = id_row(&data).expect("自己资料页 getMe 后应有 ID 行");
        assert_eq!(row.value, "8292213927");
        assert_eq!(row.trailing, InfoRowTrailing::None);
    }
}
