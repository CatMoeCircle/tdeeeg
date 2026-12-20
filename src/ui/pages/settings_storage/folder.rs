//! 文件夹列表页：文件夹行、删除确认、打开编辑页。

use super::common::{confirm_strip, AMBER, RED};
use crate::settings::storage::{ChatPickerTarget, FolderDraft};
use crate::settings::Settings;
use crate::theme;
use crate::ui::components::folder_icons;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self as kit, PageOutcome};
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::{SettingsCommand, SettingsPage};
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

/// 36pt 蓝色圆角磁贴（文件夹行 bg-blue-100 text-blue-600）。
fn folder_tile(ui: &Ui, center: Pos2, icon: usize) {
    let (bg, fg) = if theme::is_dark() {
        (
            Color32::from_rgba_unmultiplied(0x3b, 0x82, 0xf6, 38),
            Color32::from_rgb(0x60, 0xa5, 0xfa),
        )
    } else {
        (
            Color32::from_rgb(0xdb, 0xea, 0xfd),
            Color32::from_rgb(0x25, 0x63, 0xeb),
        )
    };
    ui.painter()
        .rect_filled(Rect::from_center_size(center, Vec2::splat(36.0)), 10.0, bg);
    folder_icons::paint(
        ui,
        icon,
        Rect::from_center_size(center, Vec2::splat(18.0)),
        fg,
    );
}

// ══════════════════════════════════════════════════════════
// 1) 文件夹
// ══════════════════════════════════════════════════════════

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum FolderRowAction {
    #[default]
    None,
    Edit,
    Delete,
}

/// 文件夹列表行：36pt 蓝色磁贴 + 名称（可分享时带副标题）+ 右侧删除圆钮。
fn folder_row(ui: &mut Ui, name: &str, icon: usize, shareable: bool) -> FolderRowAction {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, theme::list_hover());
    }
    folder_tile(
        ui,
        Pos2::new(rect.left() + 12.0 + 18.0, rect.center().y),
        icon,
    );
    let x = rect.left() + 12.0 + 36.0 + 12.0;
    let title_y = if shareable {
        rect.top() + 12.0
    } else {
        rect.center().y - 9.0
    };
    widgets::text(ui, Pos2::new(x, title_y), name, 14.0, theme::text_primary());
    if shareable {
        widgets::text(
            ui,
            Pos2::new(x, rect.top() + 32.0),
            &crate::i18n::tr("FilterShare", "FilterShare"),
            12.0,
            theme::text_faint(),
        );
    }
    // 删除圆钮
    let del = Rect::from_center_size(
        Pos2::new(rect.right() - 12.0 - 13.0, rect.center().y),
        Vec2::splat(26.0),
    );
    let del_resp = ui.interact(
        del,
        egui::Id::unique(("folder_delete", name, rect.top().to_bits())),
        Sense::click(),
    );
    if del_resp.hovered() {
        ui.painter().circle_filled(
            del.center(),
            13.0,
            Color32::from_rgba_unmultiplied(0xef, 0x44, 0x44, 20),
        );
    }
    icons::paint(
        ui,
        Icon::Trash2,
        Rect::from_center_size(del.center(), Vec2::splat(16.0)),
        if del_resp.hovered() {
            RED
        } else {
            theme::text_faint()
        },
    );
    if del_resp.clicked() {
        return FolderRowAction::Delete;
    }
    if resp.clicked() {
        return FolderRowAction::Edit;
    }
    FolderRowAction::None
}

fn load_folder_draft(settings: &mut Settings, index: usize) {
    let folder = settings.folders[index].clone();
    let chats = settings.storage_extra.folder_mock_chats.clone();
    let share_links = settings
        .storage_extra
        .folder_links
        .get(index)
        .cloned()
        .unwrap_or_default();
    let include_ids = folder
        .included_chat_ids
        .iter()
        .filter_map(|id| chats.iter().position(|chat| chat.id == *id))
        .collect();
    let exclude_ids = folder
        .excluded_chat_ids
        .iter()
        .filter_map(|id| chats.iter().position(|chat| chat.id == *id))
        .collect();
    settings.storage_extra.folder_editing = Some(index);
    settings.storage_extra.folder_draft = FolderDraft {
        name: folder.name,
        icon: folder.icon,
        icon_name: folder.icon_name,
        color: folder.color_id,
        included: folder.included,
        include_contacts: folder.include_contacts,
        include_non_contacts: folder.include_non_contacts,
        include_bots: folder.include_bots,
        include_groups: folder.include_groups,
        include_channels: folder.include_channels,
        exclude_muted: folder.exclude_muted,
        exclude_read: folder.exclude_read,
        exclude_archived: folder.exclude_archived,
        include_ids,
        exclude_ids,
        share_links,
        is_shareable: folder.is_shareable,
    };
    settings.storage_extra.folder_picker = ChatPickerTarget::None;
    settings.storage_extra.folder_picker_picked.clear();
}

pub fn folders_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut open: Option<SettingsPage> = None;
    let mut commands = Vec::new();

    out.back = kit::page_scaffold(ui, &crate::i18n::tr("Filters", "Filters"), |ui| {
        // 顶部插图（ChatListFolders.tgs，140pt 居中）
        let (art_row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 140.0), Sense::hover());
        let art_pad = ((art_row.width() - 140.0) * 0.5).max(0.0);
        let mut art = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_size(
                    Pos2::new(art_row.left() + art_pad, art_row.top()),
                    Vec2::splat(140.0),
                ))
                .layout(Layout::left_to_right(Align::Center)),
        );
        crate::ui::components::sticker::asset(
            &mut art,
            "assets/animations/ChatListFolders.tgs",
            140.0,
        );
        ui.add_space(8.0);

        // A. 「我的文件夹」标题行 + 右侧新建按钮
        let head_w = ui.available_width();
        // 语言包文案：Filters = 「聊天文件夹」/ Chat Folders；CreateNewFilterInfo = 文件夹说明。
        let folders_title = crate::i18n::tr("Filters", "Filters");
        let folders_desc = crate::i18n::tr(
            "CreateNewFilterInfo",
            &crate::i18n::tr(
                "CreateNewFilterInfo",
                "CreateNewFilterInfo",
            ),
        );
        // 右侧「添加」按钮占 108；标题 / 说明按剩余宽度自动换行，行高随内容增长。
        let text_max = (head_w - 108.0 - 8.0).max(80.0);
        let title_g =
            widgets::wrap_galley_raw(ui, &folders_title, 12.0, theme::text_muted(), text_max);
        let desc_g =
            widgets::wrap_galley_raw(ui, &folders_desc, 12.0, theme::text_faint(), text_max);
        let text_h = title_g.size().y + 2.0 + desc_g.size().y;
        let head_h = (text_h + 20.0).max(54.0);
        let (head, _) = ui.allocate_exact_size(Vec2::new(head_w, head_h), Sense::hover());
        let top = head.center().y - text_h * 0.5;
        widgets::paint_wrapped(
            ui,
            Pos2::new(head.left(), top),
            &title_g,
            theme::text_muted(),
        );
        widgets::paint_wrapped(
            ui,
            Pos2::new(head.left(), top + title_g.size().y + 2.0),
            &desc_g,
            theme::text_faint(),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    Pos2::new(head.right() - 108.0, head.top() + 8.0),
                    Pos2::new(head.right(), head.bottom() - 8.0),
                ))
                .layout(Layout::right_to_left(Align::Center)),
        );
        if kit::small_button(&mut child, &crate::i18n::tr("Add", "TodoAddTasksButton"), true) {
            settings.storage_extra.folder_editing = None;
            settings.storage_extra.folder_draft = FolderDraft::default();
            settings.storage_extra.folder_picker = ChatPickerTarget::None;
            open = Some(SettingsPage::FolderEdit);
        }
        ui.add_space(14.0);

        let n = settings.folders.len();
        if n == 0 {
            // 空态（border-dashed rounded-xl py-10，FolderIcon 32 + 说明）
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 140.0), Sense::hover());
            ui.painter().rect_filled(rect, 12.0, Color32::TRANSPARENT);
            ui.painter().rect_stroke(
                rect,
                12.0,
                Stroke::new(1.0, theme::divider()),
                StrokeKind::Inside,
            );
            icons::paint(
                ui,
                Icon::Folder,
                Rect::from_center_size(
                    Pos2::new(rect.center().x, rect.top() + 52.0),
                    Vec2::splat(32.0),
                ),
                theme::text_faint(),
            );
            let g = ui.painter().layout_no_wrap(
                crate::i18n::tr_owned("own.legacy.no_folders_yet_9d1e0c6c"),
                FontId::proportional(14.0),
                theme::text_muted(),
            );
            ui.painter().galley(
                Pos2::new(rect.center().x - g.size().x * 0.5, rect.top() + 80.0),
                g,
                theme::text_muted(),
            );
        } else {
            kit::card(ui, |ui| {
                for i in 0..n {
                    if i > 0 {
                        kit::divider(ui);
                    }
                    let name = settings.folders[i].name.clone();
                    let icon = settings.folders[i].icon;
                    let shareable =
                        settings.folders[i].is_shareable || settings.folders[i].has_invite_links;
                    match folder_row(ui, &name, icon, shareable) {
                        FolderRowAction::Edit => {
                            if let Some(folder) = settings.folders.get(i) {
                                if folder.is_shareable || folder.has_invite_links {
                                    commands
                                        .push(SettingsCommand::RefreshFolderInviteLinks(folder.id));
                                }
                            }
                            load_folder_draft(settings, i);
                            open = Some(SettingsPage::FolderEdit);
                        }
                        FolderRowAction::Delete => {
                            settings.storage_extra.folder_confirm_delete = Some(i);
                        }
                        FolderRowAction::None => {}
                    }
                    if settings.storage_extra.folder_confirm_delete == Some(i) {
                        if let Some(ok) = confirm_strip(
                            ui,
                            &format!("确定删除「{name}」吗？对话不会被删除，但分享链接会失效。"),
                            &crate::i18n::tr("Delete", "Delete"),
                        ) {
                            settings.storage_extra.folder_confirm_delete = None;
                            if ok {
                                if let Some(folder) = settings.folders.get(i) {
                                    commands.push(SettingsCommand::DeleteFolder(folder.id));
                                }
                            }
                            break;
                        }
                    }
                }
            });
        }

        // B. 底部：分组标签开关
        ui.add_space(24.0);
        kit::card(ui, |ui| {
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 68.0), Sense::hover());
            widgets::text(
                ui,
                Pos2::new(rect.left() + 16.0, rect.top() + 16.0),
                &crate::i18n::tr("FolderShowTags", "FolderShowTags"),
                14.0,
                theme::text_primary(),
            );
            widgets::text(
                ui,
                Pos2::new(rect.left() + 16.0, rect.top() + 38.0),
                &crate::i18n::tr("FolderShowTagsInfo", "FolderShowTagsInfo"),
                12.0,
                theme::text_muted(),
            );
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(Rect::from_min_max(
                        Pos2::new(rect.right() - 12.0 - 38.0, rect.center().y - 11.0),
                        Pos2::new(rect.right() - 12.0, rect.center().y + 11.0),
                    ))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            if widgets::switch(&mut child, &mut settings.storage_extra.folder_tags_enabled)
                .clicked()
            {
                changed = true;
                commands.push(SettingsCommand::SetFolderTags(
                    settings.storage_extra.folder_tags_enabled,
                ));
            }
        });
        ui.add_space(8.0);
        let hint_text = crate::i18n::tr(
            "FolderShowTagsInfoPremium",
            "订阅 Telegram 高级版 以显示聊天列表中每个聊天文件夹名称。",
        )
        .replace("**", "");
        // 说明文字自动换行（长文案 / 窄屏不被裁掉）。
        let hint_w = ui.available_width();
        let hint_g = widgets::wrap_galley_raw(ui, &hint_text, 12.0, AMBER, hint_w);
        let (hint, _) = ui.allocate_exact_size(
            Vec2::new(hint_w, (hint_g.size().y + 2.0).max(20.0)),
            Sense::hover(),
        );
        widgets::paint_wrapped(
            ui,
            Pos2::new(hint.left(), hint.top() + 2.0),
            &hint_g,
            AMBER,
        );
    });

    out.commands = commands;
    out.changed = changed;
    out.open = open;
    out
}
