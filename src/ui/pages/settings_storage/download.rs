//! 数据和存储页：存储占用概览、自动下载矩阵、大小上限与折叠分组。

use super::common::{chevron, fmt_mb, AMBER};
use crate::settings::Settings;
use crate::theme;
use crate::ui::components::settings_kit::{self as kit, PageOutcome};
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::{SettingsCommand, SettingsPage};
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

// ══════════════════════════════════════════════════════════

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutoKind {
    Photo,
    Video,
    File,
}

/// 自动下载开关矩阵（ChatTypeToggle x4：联系人 / 私聊 / 频道 / 群组）。
fn auto_matrix(ui: &mut Ui, settings: &mut Settings, kind: AutoKind) -> bool {
    let mut changed = false;
    let (contacts, private, channels, groups) = match kind {
        AutoKind::Photo => (
            &mut settings.storage_extra.auto_contacts_photo,
            &mut settings.storage.auto_photo_private,
            &mut settings.storage.auto_photo_channels,
            &mut settings.storage.auto_photo_groups,
        ),
        AutoKind::Video => (
            &mut settings.storage_extra.auto_contacts_video,
            &mut settings.storage.auto_video_private,
            &mut settings.storage.auto_video_channels,
            &mut settings.storage.auto_video_groups,
        ),
        AutoKind::File => (
            &mut settings.storage_extra.auto_contacts_file,
            &mut settings.storage.auto_file_private,
            &mut settings.storage.auto_file_channels,
            &mut settings.storage.auto_file_groups,
        ),
    };
    for (label, value) in [
        ("AutodownloadContacts", contacts),
        ("AutodownloadPrivateChats", private),
        ("FilterChannels", channels),
        ("FilterGroups", groups),
    ] {
        if kit::switch_row(ui, label, None, value) {
            changed = true;
        }
    }
    changed
}

/// 折叠区块（CollapsibleSection：border rounded-xl，标题 + 说明 + 右侧 chevron）。
fn collapsible(ui: &mut Ui, title: &str, desc: &str, open: &mut bool, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::same(0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let width = ui.available_width();
            // 折叠头：左侧 16 边距，右侧给 24 处的 chevron 留 44；标题 / 说明自动换行。
            let text_max = (width - 16.0 - 44.0).max(60.0);
            let title_g = widgets::wrap_galley(ui, title, 14.0, theme::text_primary(), text_max);
            let desc_g = widgets::wrap_galley(ui, desc, 12.0, theme::text_faint(), text_max);
            let text_h = title_g.size().y + 2.0 + desc_g.size().y;
            let head_h = (text_h + 22.0).max(58.0);
            let (head, resp) =
                ui.allocate_exact_size(Vec2::new(width, head_h), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(
                    Rect::from_min_max(
                        Pos2::new(head.left(), head.top() + 1.0),
                        Pos2::new(head.right(), head.bottom() - 1.0),
                    ),
                    11.0,
                    theme::list_hover(),
                );
            }
            let top = head.center().y - text_h * 0.5;
            widgets::paint_wrapped(
                ui,
                Pos2::new(head.left() + 16.0, top),
                &title_g,
                theme::text_primary(),
            );
            widgets::paint_wrapped(
                ui,
                Pos2::new(head.left() + 16.0, top + title_g.size().y + 2.0),
                &desc_g,
                theme::text_faint(),
            );
            chevron(
                ui,
                Pos2::new(head.right() - 24.0, head.center().y),
                *open,
                theme::text_faint(),
            );
            if resp.clicked() {
                *open = !*open;
            }
            if *open {
                egui::Frame::new()
                    .inner_margin(egui::Margin {
                        left: 16,
                        right: 16,
                        top: 0,
                        bottom: 12,
                    })
                    .show(ui, add);
            }
        });
}

/// 磁盘占用总览卡（整块可点，行间分隔，总计行带浅底与 chevron）。返回是否点击。
fn overview_card(ui: &mut Ui, rows: &[(&str, &str)], hint: &str, total_value: &str) -> bool {
    let height = rows.len() as f32 * 44.0 + 54.0;
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 12.0, theme::list_hover());
    }
    for (i, (label, value)) in rows.iter().enumerate() {
        let top = rect.top() + i as f32 * 44.0;
        widgets::text(
            ui,
            Pos2::new(rect.left() + 16.0, top + 13.0),
            label,
            14.0,
            theme::text_muted(),
        );
        let g = ui.painter().layout_no_wrap(
            value.to_string(),
            FontId::proportional(12.0),
            theme::text_muted(),
        );
        ui.painter().galley(
            Pos2::new(rect.right() - 16.0 - g.size().x, top + 15.0),
            g,
            theme::text_muted(),
        );
        let line = Rect::from_min_max(
            Pos2::new(rect.left(), top + 44.0),
            Pos2::new(rect.right(), top + 45.0),
        );
        ui.painter().rect_filled(line, 0.0, theme::divider());
    }
    let total_top = rect.top() + rows.len() as f32 * 44.0;
    let total_rect = Rect::from_min_max(
        Pos2::new(rect.left(), total_top),
        Pos2::new(rect.right(), rect.bottom()),
    );
    ui.painter()
        .rect_filled(total_rect, 0.0, theme::segmented_track());
    widgets::text(
        ui,
        Pos2::new(rect.left() + 16.0, total_top + 10.0),
        "PaymentTransactionTotal",
        14.0,
        theme::text_primary(),
    );
    widgets::text(
        ui,
        Pos2::new(rect.left() + 16.0, total_top + 29.0),
        hint,
        11.0,
        theme::text_faint(),
    );
    let g = ui.painter().layout_no_wrap(
        total_value.to_string(),
        FontId::proportional(14.0),
        theme::text_primary(),
    );
    ui.painter().galley(
        Pos2::new(rect.right() - 16.0 - g.size().x, total_top + 17.0),
        g,
        theme::text_primary(),
    );
    resp.clicked()
}

/// 统计卡行。
fn stat_row(ui: &mut Ui, label: &str, value: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(rect.left() + 16.0, rect.center().y - 9.0),
        label,
        14.0,
        theme::text_muted(),
    );
    let g = ui.painter().layout_no_wrap(
        value.to_owned(),
        FontId::proportional(12.0),
        theme::text_muted(),
    );
    ui.painter().galley(
        Pos2::new(
            rect.right() - 16.0 - g.size().x,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::text_muted(),
    );
}

/// 琥珀色说明文字。
fn storage_note(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(crate::i18n::tr_owned(text))
                .size(size)
                .color(color),
        )
        .wrap(),
    );
    ui.add_space(2.0);
}

fn amber_hint(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(rect.left(), rect.top() + 2.0),
        text,
        12.0,
        AMBER,
    );
}

pub fn download_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut note: Option<String> = None;
    let mut open: Option<SettingsPage> = None;
    let mut refresh_storage = false;
    let mut auto_download_changed = false;

    out.back = kit::page_scaffold(
        ui,
        &crate::i18n::tr("DataSettings", "DataSettings"),
        |ui| {
            // A. 自动下载
            kit::section_header(
                ui,
                &crate::i18n::tr("AutomaticMediaDownload", "AutoDownloadMedia"),
            );
            ui.add_space(8.0);
            kit::card(ui, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 72.0), Sense::hover());
                widgets::text(
                    ui,
                    Pos2::new(rect.left() + 16.0, rect.top() + 16.0),
                    &crate::i18n::tr("AutoDownloadMedia", "AutoDownloadMedia"),
                    14.0,
                    theme::text_primary(),
                );
                widgets::text(
                    ui,
                    Pos2::new(rect.left() + 16.0, rect.top() + 38.0),
                    "own.common.when_off_media_files_are_never_downloaded_automatically",
                    12.0,
                    theme::text_faint(),
                );
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(Rect::from_min_max(
                            Pos2::new(rect.right() - 16.0 - 38.0, rect.center().y - 11.0),
                            Pos2::new(rect.right() - 16.0, rect.center().y + 11.0),
                        ))
                        .layout(Layout::left_to_right(Align::Center)),
                );
                if widgets::switch(&mut child, &mut settings.storage_extra.auto_enabled).clicked() {
                    changed = true;
                    auto_download_changed = true;
                }
            });
            ui.add_space(20.0);

            if settings.storage_extra.auto_enabled {
                let pid = ui.scope_id().with("dl_photos_open");
                let vid = ui.scope_id().with("dl_videos_open");
                let fid = ui.scope_id().with("dl_files_open");
                let mut photos = ui.data(|d| d.get_temp::<bool>(pid)).unwrap_or(false);
                let mut videos = ui.data(|d| d.get_temp::<bool>(vid)).unwrap_or(false);
                let mut files = ui.data(|d| d.get_temp::<bool>(fid)).unwrap_or(false);

                collapsible(
                    ui,
                    &crate::i18n::tr("AutoDownloadPhotos", "AttachPhoto"),
                    "own.common.video_covers_images_stickers_audio_covers_etc",
                    &mut photos,
                    |ui| {
                        if auto_matrix(ui, settings, AutoKind::Photo) {
                            changed = true;
                            auto_download_changed = true;
                        }
                        // 图片同样有体积上限：超过上限的原图不自动拉，只留缩略图。
                        if kit::slider_row_u32(
                            ui,
                            &crate::i18n::tr("AutoDownloadMaxFileSize", "AutoDownloadMaxFileSize"),
                            None,
                            &mut settings.storage_extra.auto_photo_max_mb,
                            1..=500,
                            1.0,
                            "MB",
                        ) {
                            changed = true;
                            auto_download_changed = true;
                        }
                    },
                );
                ui.add_space(16.0);
                collapsible(
                    ui,
                    &crate::i18n::tr("AutoDownloadVideos", "AttachVideo"),
                    "own.common.auto_download_videos_smaller_than_the_size_limit",
                    &mut videos,
                    |ui| {
                        if auto_matrix(ui, settings, AutoKind::Video) {
                            changed = true;
                            auto_download_changed = true;
                        }
                        if kit::slider_row_u32(
                            ui,
                            &crate::i18n::tr("AutoDownloadMaxFileSize", "AutoDownloadMaxFileSize"),
                            None,
                            &mut settings.storage_extra.auto_video_max_mb,
                            1..=500,
                            1.0,
                            "MB",
                        ) {
                            changed = true;
                            auto_download_changed = true;
                        }
                    },
                );
                ui.add_space(16.0);
                collapsible(
                    ui,
                    &crate::i18n::tr("AutoDownloadFiles", "FilesDataUsage"),
                    "own.common.auto_download_documents_smaller_than_the_size_limit",
                    &mut files,
                    |ui| {
                        if auto_matrix(ui, settings, AutoKind::File) {
                            changed = true;
                            auto_download_changed = true;
                        }
                        if kit::slider_row_u32(
                            ui,
                            &crate::i18n::tr("AutoDownloadMaxFileSize", "AutoDownloadMaxFileSize"),
                            None,
                            &mut settings.storage_extra.auto_file_max_mb,
                            1..=500,
                            1.0,
                            "MB",
                        ) {
                            changed = true;
                            auto_download_changed = true;
                        }
                    },
                );
                ui.data_mut(|d| {
                    d.insert_temp(pid, photos);
                    d.insert_temp(vid, videos);
                    d.insert_temp(fid, files);
                });
            } else {
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
                let g = ui.painter().layout_no_wrap(
                    crate::i18n::tr_owned("own.common.auto_download_is_off_tap_the_download_button_to_fetch_media_manu"),
                    FontId::proportional(12.0),
                    theme::text_faint(),
                );
                ui.painter().galley(
                    Pos2::new(
                        rect.center().x - g.size().x * 0.5,
                        rect.center().y - g.size().y * 0.5,
                    ),
                    g,
                    theme::text_faint(),
                );
            }

            // B. 存储管理区域
            ui.add_space(28.0);
            kit::divider(ui);
            ui.add_space(16.0);
            kit::section_header(ui, "own.common.manage_local_storage");

            kit::section_header(ui, "own.common.data_location");
            let current_dir = crate::tdlib::default_data_dir();
            let portable_dir = crate::paths::portable_data_dir();
            // 安卓上没有目录选择器（SAF 未接）：用编译期常量决定是否画「自定义目录」控件。
            let can_choose_dir = cfg!(not(target_os = "android"));
            if settings.storage_extra.data_custom_path.trim().is_empty() {
                settings.storage_extra.data_custom_path = current_dir.display().to_string();
            }
            storage_note(
                ui,
                &format!("当前数据目录：{}", current_dir.display()),
                12.0,
                theme::text_muted(),
            );
            if can_choose_dir {
                storage_note(
                    ui,
                    &format!("默认便携目录：{}", portable_dir.display()),
                    11.0,
                    theme::text_faint(),
                );
                storage_note(
                    ui,
                    &format!(
                        "系统兜底目录：{}（exe 目录不可写时自动使用）",
                        crate::paths::system_data_dir().display()
                    ),
                    11.0,
                    theme::text_faint(),
                );
            } else {
                // Android：数据库在内部私有目录，TDLib 的 files 缓存放应用专属外部目录
                // （见 src/paths.rs 的 Android 段）。
                storage_note(
                    ui,
                    &format!(
                        "文件缓存目录：{}",
                        crate::paths::files_dir(&current_dir).display()
                    ),
                    11.0,
                    theme::text_faint(),
                );
                storage_note(
                    ui,
                    "Android 上数据目录固定在应用私有区，不能改到其它位置。",
                    11.0,
                    theme::text_faint(),
                );
            }
            // 不可改目录时 actions 恒为 false：下面两段点击处理保留，自然成 no-op。
            let mut actions = (false, false);
            if can_choose_dir {
                ui.add_space(10.0);
                let (input_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
                let mut input = settings.storage_extra.data_custom_path.clone();
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(input_rect.shrink2(Vec2::new(10.0, 4.0)))
                        .layout(Layout::left_to_right(Align::Center)),
                );
                child.spacing_mut().item_spacing.x = 0.0;
                child.add(
                    egui::TextEdit::singleline(&mut input)
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::same(0))
                        .text_color(theme::text_primary())
                        .hint_text(
                            egui::RichText::new("D:\\tdeeeg-data").color(theme::text_faint()),
                        )
                        .font(FontId::proportional(13.0))
                        .desired_width(input_rect.width() - 20.0),
                );
                settings.storage_extra.data_custom_path = input;
                ui.painter().rect_stroke(
                    input_rect,
                    8.0,
                    Stroke::new(1.0, theme::divider()),
                    StrokeKind::Inside,
                );
                ui.add_space(8.0);
                if let Some(error) = settings
                    .storage_extra
                    .data_custom_error
                    .clone()
                    .filter(|e| !e.is_empty())
                {
                    storage_note(ui, &error, 12.0, theme::error());
                    ui.add_space(4.0);
                }
                actions = ui
                    .with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let apply = kit::button(ui, "own.settings-misc.apply_custom_folder", true);
                        let reset = kit::small_button(ui, "own.settings-misc.restore_default_portable_folder", false);
                        (apply, reset)
                    })
                    .inner;
            }
            if actions.1 {
                match crate::paths::set_custom_data_dir(None) {
                    Ok(dir) => {
                        settings.storage_extra.data_custom_path = dir.display().to_string();
                        settings.storage_extra.data_custom_error = None;
                        note = Some(crate::i18n::tr_owned("own.legacy.restored_the_default_portable_folder_takes_effect_after_restart"));
                    }
                    Err(e) => settings.storage_extra.data_custom_error = Some(e),
                }
            }
            if actions.0 {
                let path = settings.storage_extra.data_custom_path.trim().to_owned();
                if path.is_empty() {
                    settings.storage_extra.data_custom_error =
                        Some(crate::i18n::tr_owned("own.legacy.enter_a_data_directory"));
                } else {
                    match crate::paths::set_custom_data_dir(Some(std::path::Path::new(&path))) {
                        Ok(dir) => {
                            settings.storage_extra.data_custom_path = dir.display().to_string();
                            settings.storage_extra.data_custom_error = None;
                            note = Some(format!(
                                "数据目录已设置为 {}，重启应用后生效",
                                dir.display()
                            ));
                        }
                        Err(e) => settings.storage_extra.data_custom_error = Some(e),
                    }
                }
            }
            if can_choose_dir {
                ui.add_space(12.0);
                amber_hint(ui, "own.settings-misc.changing_the_data_folder_requires_restarting_the_app_old_data_is");
            }

            ui.add_space(24.0);
            kit::section_header(ui, "own.common.disk_usage_overview");
            if kit::small_button(ui, &crate::i18n::tr("Refresh", "own.common.refresh"), false) {
                refresh_storage = true;
            }
            let cache_mb = settings.storage_extra.storage_total_mb();
            let cache_text = if settings.storage_extra.storage_types.is_empty() {
                "—".to_owned()
            } else {
                fmt_mb(cache_mb)
            };
            let open_detail = kit::card(ui, |ui| {
                overview_card(
                    ui,
                    &[("own.common.file_cache", cache_text.as_str())],
                    "own.common.click_to_see_the_details",
                    cache_text.as_str(),
                )
            });
            if open_detail {
                open = Some(SettingsPage::StorageDetail);
            }

            ui.add_space(24.0);
            kit::section_header(ui, "StorageUsage");
            kit::card(ui, |ui| {
                stat_row(
                    ui,
                    "own.common.current_data_directory",
                    &crate::tdlib::default_data_dir().display().to_string(),
                );
                kit::divider(ui);
                stat_row(ui, "own.common.file_cache", cache_text.as_str());
            });
            ui.add_space(16.0);
            if can_choose_dir {
                storage_note(
                    ui,
                    "own.settings-misc.changing_the_data_folder_only_writes_a_bootstrap_file_next_to_th",
                    11.0,
                    theme::text_faint(),
                );
            }
        },
    );

    if auto_download_changed {
        out.commands.push(SettingsCommand::SetAutoDownload {
            enabled: settings.storage_extra.auto_enabled,
            photo_mb: settings.storage_extra.auto_photo_max_mb,
            video_mb: settings.storage_extra.auto_video_max_mb,
            file_mb: settings.storage_extra.auto_file_max_mb,
        });
    }
    if refresh_storage {
        out.commands
            .push(SettingsCommand::RefreshPage(SettingsPage::Storage));
    }
    out.changed = changed;
    out.note = note;
    out.open = open;
    out
}
