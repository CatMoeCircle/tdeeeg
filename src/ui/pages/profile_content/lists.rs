//! 资料页「文件 / 链接 / 音乐 / 语音」行列表：行高与图标、两行文字、日期分组标题与右键菜单。

use eframe::egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::store::profile::{FileRow, LinkRow, MusicRow, ProfileTabKey, VoiceRow};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::pages::profile::{
    request_shared_menu, ProfileOutcome, ProfileUiAction, ProfileUiState,
};

use super::common::{
    file_thumb_bg, first_letter, fmt_duration, fmt_file_size, link_tile_blue, link_url_blue,
    row_hover_rect, text_secondary, truncated, truncated_bold,
};

/// 共享文件：行 60 / 圆角 12；40×40 圆角 8 淡底 + FileText 20 灰；文件名 14 / 大小 12。
pub(super) fn file_list(
    ui: &mut Ui,
    state: &mut ProfileUiState,
    items: &[FileRow],
    tab: ProfileTabKey,
    out: &mut ProfileOutcome,
) {
    if items.is_empty() {
        return;
    }
    ui.add_space(16.0); // py-4

    let width = ui.available_width();
    const PAD: f32 = 12.0;
    for (index, file) in items.iter().enumerate() {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 60.0), Sense::click());
        if resp.hovered() {
            row_hover_rect(ui, rect, 12.0);
        }
        // 文件行右键「在聊天中查看」。
        if let Some(pos) = crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &resp) {
            request_shared_menu(state, pos, file.chat_id, file.message_id, None);
        }
        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.left() + PAD + 20.0, rect.center().y),
            Vec2::splat(40.0),
        );
        // `w-10 h-10 rounded-lg bg-gray-100 dark:bg-gray-700`。
        ui.painter()
            .rect_filled(icon_rect, CornerRadius::same(8), file_thumb_bg());
        icons::paint(
            ui,
            Icon::FileText,
            Rect::from_center_size(icon_rect.center(), Vec2::splat(20.0)),
            theme::text_faint(),
        );

        let text_x = icon_rect.right() + 12.0;
        let text_max = (rect.right() - PAD - text_x).max(24.0);
        truncated(
            ui,
            Pos2::new(text_x, rect.top() + 11.0),
            &file.name,
            14.0,
            theme::text_primary(),
            text_max,
        );
        truncated(
            ui,
            Pos2::new(text_x, rect.top() + 33.0),
            &fmt_file_size(file.size_bytes),
            12.0,
            theme::text_faint(),
            text_max,
        );
        if resp.clicked() {
            out.push(ProfileUiAction::OpenSharedItem { tab, index });
        }
        if index + 1 < items.len() {
            ui.add_space(4.0); // space-y-1
        }
    }
    ui.add_space(16.0); // 区块 py-4 的下 16
}

/// 共享链接：日期分组标题（13 半粗，左 4 / 下 8）+ 每条：
/// 48×48 品牌蓝圆角 12 底 + 首字母 20 白字，右侧 15 标题 / 13 站点 / 13 品牌蓝 URL。
pub(super) fn link_list(
    ui: &mut Ui,
    state: &mut ProfileUiState,
    items: &[LinkRow],
    tab: ProfileTabKey,
    out: &mut ProfileOutcome,
) {
    if items.is_empty() {
        return;
    }
    ui.add_space(8.0); // py-2

    let width = ui.available_width();
    // 按消息日期分组（linkGroups）；演示数据没有时间戳，统一归到「今天」。
    let (heading, _) = ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::hover());
    // 日期标题 `px-1 mb-2 text-[13px] font-semibold`（13 / 600）。
    let date_label = crate::i18n::tr("ShortToday", "今天");
    ui.painter().text(
        Pos2::new(heading.left() + 4.0, heading.center().y),
        Align2::LEFT_CENTER,
        date_label.clone(),
        FontId::proportional(13.0),
        theme::text_primary(),
    );
    ui.painter().text(
        Pos2::new(heading.left() + 4.4, heading.center().y),
        Align2::LEFT_CENTER,
        date_label,
        FontId::proportional(13.0),
        theme::text_primary(),
    );
    ui.add_space(8.0); // mb-2

    const PAD_X: f32 = 4.0; // px-1
    const PAD_Y: f32 = 8.0; // py-2
    const TITLE_H: f32 = 21.0;
    const SUB_H: f32 = 18.0;
    for (index, link) in items.iter().enumerate() {
        let has_site = !link.site.is_empty();
        let text_h = 2.0 + TITLE_H + if has_site { 2.0 + SUB_H } else { 0.0 } + 4.0 + SUB_H;
        let row_h = PAD_Y * 2.0 + text_h.max(48.0);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, row_h), Sense::click());
        if resp.hovered() {
            row_hover_rect(ui, rect, 12.0);
        }
        // 链接行右键「在聊天中查看」+「打开链接」。
        if let Some(pos) = crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &resp) {
            request_shared_menu(
                state,
                pos,
                link.chat_id,
                link.message_id,
                Some(link.url.as_str()),
            );
        }

        // 左：无预览图时的蓝底首字母（48×48 rounded-xl bg-blue-500 text-xl 白字）。
        let icon_rect = Rect::from_min_size(
            Pos2::new(rect.left() + PAD_X, rect.top() + PAD_Y),
            Vec2::splat(48.0),
        );
        // `bg-blue-500`（固定蓝，不跟主题色）。
        ui.painter()
            .rect_filled(icon_rect, CornerRadius::same(12), link_tile_blue());
        ui.painter().text(
            icon_rect.center(),
            Align2::CENTER_CENTER,
            first_letter(&link.title, &link.url),
            FontId::proportional(20.0),
            Color32::WHITE,
        );

        // 右：标题 15 / 站点 13 / URL 13（品牌蓝）。
        let text_x = icon_rect.right() + 12.0; // gap-3
        let text_max = (rect.right() - PAD_X - text_x).max(24.0);
        let mut y = rect.top() + PAD_Y + 2.0; // pt-0.5
                                              // 标题 `text-[15px] font-semibold`。
        truncated_bold(
            ui,
            Pos2::new(text_x, y),
            &link.title,
            15.0,
            theme::text_primary(),
            text_max,
        );
        y += TITLE_H;
        if has_site {
            y += 2.0; // mt-0.5
            truncated(
                ui,
                Pos2::new(text_x, y),
                &link.site,
                13.0,
                text_secondary(),
                text_max,
            );
            y += SUB_H;
        }
        y += 4.0; // mt-1
        let url = if link.url.is_empty() {
            "链接"
        } else {
            link.url.as_str()
        };
        truncated(
            ui,
            Pos2::new(text_x, y),
            url,
            13.0,
            link_url_blue(),
            text_max,
        );
        if resp.clicked() {
            out.push(ProfileUiAction::OpenSharedItem { tab, index });
        }

        if index + 1 < items.len() {
            ui.add_space(2.0); // space-y-0.5
        }
    }
    ui.add_space(8.0); // 区块 py-2 的下 8
}

pub(super) fn music_list(
    ui: &mut Ui,
    state: &mut ProfileUiState,
    items: &[MusicRow],
    tab: ProfileTabKey,
    out: &mut ProfileOutcome,
) {
    if items.is_empty() {
        return;
    }
    ui.add_space(16.0); // py-4

    let width = ui.available_width();
    const PAD: f32 = 12.0;
    for (index, music) in items.iter().enumerate() {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 60.0), Sense::click());
        if resp.hovered() {
            row_hover_rect(ui, rect, 12.0);
        }
        // 音乐行右键「在聊天中查看」。
        if let Some(pos) = crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &resp) {
            request_shared_menu(state, pos, music.chat_id, music.message_id, None);
        }
        let cover = Rect::from_center_size(
            Pos2::new(rect.left() + PAD + 20.0, rect.center().y),
            Vec2::splat(40.0),
        );
        // Shared music rows use the same photo/thumbnail decoder and cache as every
        // other music entry; the fallback remains the muted music glyph.
        crate::ui::pages::music_player::paint_music_cover(
            ui,
            cover,
            music.cover.as_ref(),
            &music.performer,
            &music.title,
            25,
            file_thumb_bg(),
            theme::text_faint(),
            20.0,
        );

        let text_x = cover.right() + 12.0;
        let text_max = (rect.right() - PAD - text_x).max(24.0);
        truncated(
            ui,
            Pos2::new(text_x, rect.top() + 11.0),
            &music.title,
            14.0,
            theme::text_primary(),
            text_max,
        );
        let sub = if music.performer.is_empty() {
            fmt_duration(music.duration)
        } else {
            format!("{} · {}", music.performer, fmt_duration(music.duration))
        };
        truncated(
            ui,
            Pos2::new(text_x, rect.top() + 33.0),
            &sub,
            12.0,
            theme::text_faint(),
            text_max,
        );
        if resp.clicked() {
            out.push(ProfileUiAction::OpenSharedItem { tab, index });
        }
        if index + 1 < items.len() {
            ui.add_space(4.0); // space-y-1
        }
    }
    ui.add_space(16.0); // 区块 py-4 的下 16
}

/// 共享语音：行 60 / 圆角 12；40 圆形淡底 + Mic 20 灰；标题 14 / 时长 12。
pub(super) fn voice_list(
    ui: &mut Ui,
    state: &mut ProfileUiState,
    items: &[VoiceRow],
    tab: ProfileTabKey,
    out: &mut ProfileOutcome,
) {
    if items.is_empty() {
        return;
    }
    ui.add_space(16.0); // py-4

    let width = ui.available_width();
    const PAD: f32 = 12.0;
    for (index, voice) in items.iter().enumerate() {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 60.0), Sense::click());
        if resp.hovered() {
            row_hover_rect(ui, rect, 12.0);
        }
        // 语音行右键「在聊天中查看」。
        if let Some(pos) = crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &resp) {
            request_shared_menu(state, pos, voice.chat_id, voice.message_id, None);
        }
        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.left() + PAD + 20.0, rect.center().y),
            Vec2::splat(40.0),
        );
        // `w-10 h-10 rounded-full bg-gray-100 dark:bg-gray-700`。
        ui.painter()
            .circle_filled(icon_rect.center(), 20.0, file_thumb_bg());
        icons::paint(
            ui,
            Icon::Mic,
            Rect::from_center_size(icon_rect.center(), Vec2::splat(20.0)),
            theme::text_faint(),
        );

        let text_x = icon_rect.right() + 12.0;
        let text_max = (rect.right() - PAD - text_x).max(24.0);
        truncated(
            ui,
            Pos2::new(text_x, rect.top() + 11.0),
            &voice.title,
            14.0,
            theme::text_primary(),
            text_max,
        );
        truncated(
            ui,
            Pos2::new(text_x, rect.top() + 33.0),
            &fmt_duration(voice.duration),
            12.0,
            theme::text_faint(),
            text_max,
        );
        if resp.clicked() {
            out.push(ProfileUiAction::OpenSharedItem { tab, index });
        }
        if index + 1 < items.len() {
            ui.add_space(4.0); // space-y-1
        }
    }
    ui.add_space(16.0); // 区块 py-4 的下 16
}
