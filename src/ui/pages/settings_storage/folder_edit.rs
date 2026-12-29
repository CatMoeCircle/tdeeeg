//! 编辑文件夹页：名称 / 图标 / 包含 / 排除 / 标签颜色 / 分享链接。
//!
//! 页内结构：顶部文件夹插图、名称行内嵌图标按钮
//! 与 emoji 按钮、锚定在按钮上方的图标浮层（不是把网格塞进正文，点空白 / Esc 关闭）、
//! 包含 / 排除卡片、标签颜色（会员）与分享链接。图标字形来自 `data::folder_icons`，
//! emoji 复用 `overlays::emoji_picker` 的 `Host::Folder`（带搜索框与分类栏）。

use super::common::{flat_input, header_scroll_body};
use crate::settings::storage::{ChatPickerTarget, FolderDraft, MockChat, FOLDER_TAG_COLORS};
use crate::settings::Settings;
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::folder_icons;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self as kit, PageOutcome};
use crate::ui::components::sticker;
use crate::ui::components::widgets;
use crate::ui::overlays::emoji_picker::{self, Host, PickerOptions, PickerState};
use crate::ui::pages::settings_page::{SettingsCommand, SettingsPage};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Id, Layout, Order, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

/// 名称长度上限 12。
const NAME_MAX: usize = 12;
/// 图标浮层单格边长 43。
const ICON_TILE: f32 = 43.0;
/// 图标浮层列数 6。
const ICON_COLUMNS: usize = 6;
/// 图标浮层内边距。
const ICON_PAD: f32 = 8.0;
/// 名称行高度 44。
const FIELD_H: f32 = 44.0;

/// 编辑页的 UI 本地状态（图标浮层 / emoji 选择器），寄存到 egui ctx 的临时数据。
#[derive(Clone, Default)]
struct FolderEditUi {
    /// 当前编辑的文件夹下标：换了文件夹就丢掉旧浮层状态。
    folder: Option<usize>,
    icon_open: bool,
    /// 刚点开图标浮层：同一帧的按下不能当成「点空白关闭」。
    icon_just_opened: bool,
    icon_anchor: Option<Rect>,
    emoji: Option<PickerState>,
    emoji_anchor: Option<Rect>,
}

fn ui_state_id() -> Id {
    Id::unique("app_folder_edit_ui")
}

fn folder_ids_from_picker(chats: &[MockChat], picked: &[usize], existing: &[i64]) -> Vec<i64> {
    let known: std::collections::HashSet<i64> = chats.iter().map(|chat| chat.id).collect();
    let mut ids: Vec<i64> = picked
        .iter()
        .filter_map(|index| chats.get(*index).map(|chat| chat.id))
        .collect();
    // 选择面板只载入前 200 个会话；未显示在面板里的已有成员不能在保存时丢失。
    ids.extend(existing.iter().copied().filter(|id| !known.contains(id)));
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// 名称行：左侧图标按钮（打开图标浮层）+ 输入框 + 右侧 emoji 按钮（打开 emoji 选择器）。
fn name_field(ui: &mut Ui, state: &mut FolderEditUi, value: &mut String, icon: usize) -> bool {
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), FIELD_H), Sense::hover());
    ui.painter().rect_filled(rect, 10.0, theme::card_bg());
    ui.painter().rect_stroke(
        rect,
        10.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );

    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 22.0, rect.center().y),
        Vec2::splat(32.0),
    );
    let icon_resp = ui.interact(
        icon_rect,
        ui.scope_id().with("folder_name_icon_btn"),
        Sense::click(),
    );
    if state.icon_open || icon_resp.hovered() {
        ui.painter().rect_filled(
            icon_rect,
            8.0,
            if state.icon_open {
                theme::brand_softer()
            } else {
                theme::list_hover()
            },
        );
    }
    folder_icons::paint(
        ui,
        icon,
        Rect::from_center_size(icon_rect.center(), Vec2::splat(18.0)),
        if state.icon_open {
            theme::brand()
        } else {
            theme::text_muted()
        },
    );
    state.icon_anchor = Some(icon_rect);
    if icon_resp.clicked() {
        state.icon_open = !state.icon_open;
        state.icon_just_opened = state.icon_open;
        if state.icon_open {
            state.emoji = None;
        }
    }

    let emoji_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 22.0, rect.center().y),
        Vec2::splat(32.0),
    );
    let emoji_resp = ui.interact(
        emoji_rect,
        ui.scope_id().with("folder_name_emoji_btn"),
        Sense::click(),
    );
    if state.emoji.is_some() || emoji_resp.hovered() {
        ui.painter().rect_filled(
            emoji_rect,
            8.0,
            if state.emoji.is_some() {
                theme::brand_softer()
            } else {
                theme::list_hover()
            },
        );
    }
    icons::paint(
        ui,
        Icon::Smile,
        Rect::from_center_size(emoji_rect.center(), Vec2::splat(17.0)),
        if state.emoji.is_some() {
            theme::brand()
        } else {
            theme::text_faint()
        },
    );
    if emoji_resp.clicked() {
        state.emoji = if state.emoji.is_some() {
            None
        } else {
            Some(PickerState::new(Host::Folder).with_anchor(emoji_rect))
        };
        if state.emoji.is_some() {
            state.icon_open = false;
        }
    }
    if let Some(picker) = state.emoji.as_mut() {
        picker.set_anchor(Some(emoji_rect));
    }
    state.emoji_anchor = Some(emoji_rect);

    let field = Rect::from_min_max(
        Pos2::new(icon_rect.right() + 6.0, rect.top()),
        Pos2::new(emoji_rect.left() - 6.0, rect.bottom()),
    );
    let mut changed = flat_input(
        ui,
        field,
        value,
        &crate::i18n::tr("FilterNameHint", "FilterNameHint"),
    );
    if value.chars().count() > NAME_MAX {
        *value = value.chars().take(NAME_MAX).collect();
        changed = true;
    }
    changed
}

/// 图标浮层：锚定在名称行图标按钮下方（放不下就翻到上方），6 列字形。
fn icon_flyout(ctx: &egui::Context, state: &mut FolderEditUi, draft: &mut FolderDraft) -> bool {
    let Some(anchor) = state.icon_anchor else {
        state.icon_open = false;
        return false;
    };
    let count = crate::data::folder_icons::FOLDER_ICONS.len();
    let rows = count.div_ceil(ICON_COLUMNS);
    let w = ICON_COLUMNS as f32 * ICON_TILE + ICON_PAD * 2.0;
    let h = rows as f32 * ICON_TILE + ICON_PAD * 2.0;
    let viewport = ctx.viewport_rect();
    let mut pos = Pos2::new(anchor.left() - ICON_PAD, anchor.bottom() + 6.0);
    if pos.y + h > viewport.bottom() - 8.0 {
        pos.y = (anchor.top() - h - 6.0).max(viewport.top() + 8.0);
    }
    pos.x = pos
        .x
        .min(viewport.right() - w - 8.0)
        .max(viewport.left() + 8.0);

    let mut picked: Option<usize> = None;
    let area = egui::Area::new(Id::unique("folder_icon_flyout"))
        .order(Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(theme::card_bg())
                .stroke(Stroke::new(1.0, theme::divider()))
                .corner_radius(CornerRadius::same(12))
                .shadow(theme::glass_shadow())
                .inner_margin(egui::Margin::same(ICON_PAD as i8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    for row in 0..rows {
                        ui.horizontal(|ui| {
                            for col in 0..ICON_COLUMNS {
                                let index = row * ICON_COLUMNS + col;
                                let (tile, resp) =
                                    ui.allocate_exact_size(Vec2::splat(ICON_TILE), Sense::click());
                                if index >= count {
                                    continue;
                                }
                                let selected = draft.icon == index;
                                if selected || resp.hovered() {
                                    ui.painter().rect_filled(
                                        tile.shrink(2.0),
                                        8.0,
                                        if selected {
                                            theme::brand_softer()
                                        } else {
                                            theme::list_hover()
                                        },
                                    );
                                }
                                folder_icons::paint(
                                    ui,
                                    index,
                                    Rect::from_center_size(tile.center(), Vec2::splat(20.0)),
                                    if selected {
                                        theme::brand()
                                    } else {
                                        theme::text_muted()
                                    },
                                );
                                if resp.clicked() {
                                    picked = Some(index);
                                }
                            }
                        });
                    }
                });
        });

    let panel = area.response.rect;
    let pressed_outside = ctx.input(|input| input.pointer.any_pressed())
        && ctx
            .pointer_latest_pos()
            .is_some_and(|pointer| !panel.contains(pointer));
    let escape = ctx.input(|input| input.key_pressed(egui::Key::Escape));

    let mut changed = false;
    if let Some(index) = picked {
        draft.icon = index;
        draft.icon_name = crate::data::folder_icons::name(index).to_string();
        state.icon_open = false;
        changed = true;
    } else if !state.icon_just_opened && (pressed_outside || escape) {
        state.icon_open = false;
    }
    state.icon_just_opened = false;
    changed
}

/// emoji 选择器浮层（`Host::Folder`）：选中即插入名称，链接带搜索与分类栏。
fn emoji_overlay(ctx: &egui::Context, state: &mut FolderEditUi, name: &mut String) -> bool {
    let Some(mut picker) = state.emoji.take() else {
        return false;
    };
    if let Some(anchor) = state.emoji_anchor {
        picker.set_anchor(Some(anchor));
    }
    let mut changed = false;
    let mut keep_open = true;
    for action in emoji_picker::show_overlay(ctx, &mut picker, &PickerOptions::default()) {
        match action {
            emoji_picker::Action::Select { value, .. } => {
                if let Some(text) = value.as_unicode() {
                    if name.chars().count() + text.chars().count() <= NAME_MAX {
                        name.push_str(text);
                        changed = true;
                    }
                }
                keep_open = false;
            }
            emoji_picker::Action::Close => keep_open = false,
            // 搜索 / 分类 / 肤色 / 最近使用都由 picker 自己维护（表情目录是本地静态表）。
            _ => {}
        }
    }
    if keep_open {
        state.emoji = Some(picker);
    }
    changed
}

/// 包含 / 排除里的会话行：头像 + 标题 + 右侧移除圆钮。返回是否有改动。
///
/// 移除按钮的 id 必须带 scope + chat id：同一页里包含与排除各有一份行表，
/// 用固定字符串会撞 id（egui 会在界面上画红色 ID clash 警告）。
fn chat_rows(ui: &mut Ui, ids: &mut Vec<usize>, chats: &[MockChat], scope: &str) -> bool {
    if ids.is_empty() {
        let (row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
        widgets::text(
            ui,
            Pos2::new(row.left() + 12.0, row.top() + 6.0),
            &crate::i18n::tr_owned("own.settings.no_chats_added_yet"),
            12.0,
            theme::text_faint(),
        );
        return false;
    }
    let mut remove: Option<usize> = None;
    for (pos, id) in ids.iter().enumerate() {
        let Some(chat) = chats.get(*id) else {
            continue;
        };
        let (row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
        avatars::paint_account(
            ui,
            Rect::from_center_size(
                Pos2::new(row.left() + 12.0 + 16.0, row.center().y),
                Vec2::splat(32.0),
            ),
            &chat.title,
            chat.accent,
            chat.photo.as_ref(),
            crate::ui::components::avatars::is_deleted_account_name(&chat.title),
            100,
            false,
            Priority::Low,
        );
        widgets::text(
            ui,
            Pos2::new(row.left() + 64.0, row.center().y - 9.0),
            &chat.title,
            14.0,
            theme::text_primary(),
        );
        let close_rect = Rect::from_center_size(
            Pos2::new(row.right() - 12.0 - 13.0, row.center().y),
            Vec2::splat(26.0),
        );
        if kit::icon_button(
            ui,
            close_rect,
            &format!("{scope}_remove_{}", chat.id),
            Icon::Close,
            theme::text_faint(),
        ) {
            remove = Some(pos);
        }
    }
    if let Some(pos) = remove {
        ids.remove(pos);
        return true;
    }
    false
}

/// 页内会话选择面板：搜索 + 多选 + 完成 / 取消。
/// 返回 Some(true)=完成 / Some(false)=取消。
fn chat_picker_panel(
    ui: &mut Ui,
    chats: &[MockChat],
    query: &mut String,
    picked: &mut Vec<usize>,
    exclude: &[usize],
) -> Option<bool> {
    let mut result: Option<bool> = None;
    let (head, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(head.left(), head.top() + 8.0),
        &crate::i18n::tr("FilterAddChats", "FilterAddChats"),
        14.0,
        theme::text_primary(),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                Pos2::new(head.right() - 220.0, head.top() + 5.0),
                Pos2::new(head.right(), head.bottom() - 5.0),
            ))
            .layout(Layout::right_to_left(Align::Center)),
    );
    let done_label = if picked.is_empty() {
        crate::i18n::tr("Done", "AIEditorStyleDone")
    } else {
        format!(
            "{} ({})",
            crate::i18n::tr("Done", "AIEditorStyleDone"),
            picked.len()
        )
    };
    if kit::small_button(&mut child, &done_label, !picked.is_empty()) {
        result = Some(true);
    }
    if kit::small_button(&mut child, &crate::i18n::tr("Cancel", "Cancel"), false) {
        result = Some(false);
    }
    ui.add_space(8.0);

    let (srect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::hover());
    ui.painter().rect_filled(srect, 8.0, theme::card_bg());
    ui.painter().rect_stroke(
        srect,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    flat_input(ui, srect, query, "Search");
    ui.add_space(10.0);

    let needle = query.trim().to_lowercase();
    let filtered: Vec<usize> = chats
        .iter()
        .enumerate()
        .filter(|(index, chat)| {
            !exclude.contains(index)
                && (needle.is_empty() || chat.title.to_lowercase().contains(&needle))
        })
        .map(|(index, _)| index)
        .collect();
    kit::card(ui, |ui| {
        if filtered.is_empty() {
            ui.add_space(24.0);
            let (row, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
            let g = ui.painter().layout_no_wrap(
                crate::i18n::tr_owned("own.legacy.no_chats_available_to_add"),
                FontId::proportional(14.0),
                theme::text_faint(),
            );
            ui.painter().galley(
                Pos2::new(row.center().x - g.size().x * 0.5, row.top()),
                g,
                theme::text_faint(),
            );
            ui.add_space(24.0);
            return;
        }
        for (pos, id) in filtered.iter().enumerate() {
            if pos > 0 {
                kit::divider(ui);
            }
            let chat = &chats[*id];
            let (row, resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
            let is_picked = picked.contains(id);
            if resp.hovered() || is_picked {
                ui.painter().rect_filled(
                    row,
                    0.0,
                    if is_picked {
                        theme::list_selected()
                    } else {
                        theme::list_hover()
                    },
                );
            }
            avatars::paint_account(
                ui,
                Rect::from_center_size(
                    Pos2::new(row.left() + 34.0, row.center().y),
                    Vec2::splat(36.0),
                ),
                &chat.title,
                chat.accent,
                chat.photo.as_ref(),
                crate::ui::components::avatars::is_deleted_account_name(&chat.title),
                100,
                false,
                Priority::Low,
            );
            widgets::text(
                ui,
                Pos2::new(row.left() + 64.0, row.center().y - 9.0),
                &chat.title,
                14.0,
                theme::text_primary(),
            );
            if is_picked {
                let check = Rect::from_center_size(
                    Pos2::new(row.right() - 24.0, row.center().y),
                    Vec2::splat(16.0),
                );
                ui.painter()
                    .circle_filled(check.center(), 8.0, theme::brand());
                icons::paint(
                    ui,
                    Icon::Check,
                    Rect::from_center_size(check.center(), Vec2::splat(10.0)),
                    theme::on_brand(),
                );
            }
            if resp.clicked() && result.is_none() {
                if is_picked {
                    picked.retain(|item| item != id);
                } else {
                    picked.push(*id);
                }
            }
        }
    });
    result
}

/// 标签颜色小胶囊（预览）：文件夹名 + 当前颜色；无色时显示「无标签」文案。
fn tag_preview(ui: &mut Ui, name: &str, color: i32, premium: bool) {
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
    let (bg, fg, text) = if let Some(rgb) = tag_rgb(color) {
        let fg = Color32::from_rgb(rgb.r, rgb.g, rgb.b);
        (
            Color32::from_rgba_unmultiplied(rgb.r, rgb.g, rgb.b, 46),
            fg,
            name.to_string(),
        )
    } else {
        let text = if premium {
            crate::i18n::tr("FolderTagNoColor", "FolderTagNoColor")
        } else {
            crate::i18n::tr("FolderTagNoColorPremium", "会员已过期")
        };
        (theme::segmented_track(), theme::text_muted(), text)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(11.0), fg);
    let width = galley.size().x + 12.0;
    let chip = Rect::from_min_size(
        Pos2::new(row.left() + 12.0, row.top() + 4.0),
        Vec2::new(width.min(row.width() - 24.0).max(24.0), 16.0),
    );
    ui.painter().rect_filled(chip, 4.0, bg);
    ui.painter().galley(
        Pos2::new(
            chip.center().x - galley.size().x * 0.5,
            chip.center().y - galley.size().y * 0.5,
        ),
        galley,
        fg,
    );
}

fn tag_rgb(color: i32) -> Option<crate::paint::Rgb> {
    usize::try_from(color)
        .ok()
        .and_then(|index| FOLDER_TAG_COLORS.get(index).copied())
}

/// 颜色圆点 + 标签预览（会员功能：非会员只能看不能选）。
fn tag_color_section(
    ui: &mut Ui,
    draft: &mut FolderDraft,
    premium: bool,
    note: &mut Option<String>,
) -> bool {
    let mut changed = false;
    kit::section_header(ui, &crate::i18n::tr("FolderTagColor", "FolderTagColor"));
    kit::caption(
        ui,
        &crate::i18n::tr("FolderTagColorInfo", "FolderTagColorInfo"),
    );
    ui.add_space(6.0);
    kit::card(ui, |ui| {
        ui.add_space(4.0);
        tag_preview(ui, &draft.name, draft.color, premium);
        ui.add_space(2.0);
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
        for k in 0..(FOLDER_TAG_COLORS.len() + 1) {
            let center = Pos2::new(rect.left() + 12.0 + 15.0 + k as f32 * 38.0, rect.center().y);
            let resp = ui.interact(
                Rect::from_center_size(center, Vec2::splat(34.0)),
                ui.scope_id().with(("folder_color", k)),
                Sense::click(),
            );
            let selected = draft.color == k as i32 - 1;
            if k == 0 {
                ui.painter()
                    .circle_filled(center, 14.0, theme::segmented_track());
                icons::paint(
                    ui,
                    Icon::Close,
                    Rect::from_center_size(center, Vec2::splat(14.0)),
                    theme::text_faint(),
                );
            } else if let Some(rgb) = tag_rgb(k as i32 - 1) {
                ui.painter().circle_filled(
                    center,
                    14.0,
                    Color32::from_rgba_unmultiplied(
                        rgb.r,
                        rgb.g,
                        rgb.b,
                        if premium { 255 } else { 110 },
                    ),
                );
            }
            if selected {
                ui.painter()
                    .circle_stroke(center, 16.5, Stroke::new(2.0, theme::brand()));
            }
            if resp.clicked() && !selected {
                if premium {
                    draft.color = k as i32 - 1;
                    changed = true;
                } else {
                    // 会员功能：不给静默失败（V3），明确说清为什么点不动。
                    *note = Some(crate::i18n::tr_owned(
                        "own.settings.tag_colors_are_a_telegram_premium_feature",
                    ));
                }
            }
        }
        ui.add_space(8.0);
    });
    ui.add_space(20.0);
    changed
}

/// Android 系统返回键：编辑文件夹页的图标浮层 / emoji 选择器是否打开。
pub fn folder_edit_overlay_open(ctx: &egui::Context) -> bool {
    ctx.data(|data| {
        data.get_temp::<FolderEditUi>(ui_state_id())
            .is_some_and(|state| state.icon_open || state.emoji.is_some())
    })
}

/// 收起编辑文件夹页的图标浮层 / emoji 选择器；返回是否消费了一次返回。
pub fn dismiss_folder_edit_overlay(ctx: &egui::Context) -> bool {
    let mut state = ctx
        .data(|data| data.get_temp::<FolderEditUi>(ui_state_id()))
        .unwrap_or_default();
    if !state.icon_open && state.emoji.is_none() {
        return false;
    }
    state.icon_open = false;
    state.icon_just_opened = false;
    state.emoji = None;
    state.emoji_anchor = None;
    ctx.data_mut(|data| data.insert_temp(ui_state_id(), state));
    true
}

pub fn folder_edit_page(ui: &mut Ui, settings: &mut Settings, premium: bool) -> PageOutcome {
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut note: Option<String> = None;
    let mut open: Option<SettingsPage> = None;
    let mut save = false;

    let editing = settings.storage_extra.folder_editing;
    let existing_folder = editing.and_then(|index| settings.folders.get(index).cloned());
    let title = if editing.is_some() {
        crate::i18n::tr("FilterEdit", "FilterEdit")
    } else {
        crate::i18n::tr("FilterNew", "新建文件夹")
    };

    let mut state = ui
        .ctx()
        .data(|data| data.get_temp::<FolderEditUi>(ui_state_id()))
        .unwrap_or_default();
    if state.folder != editing {
        state = FolderEditUi {
            folder: editing,
            ..Default::default()
        };
    }

    out.back = kit::page_header(ui, &title, |right| {
        if kit::button(right, &crate::i18n::tr("Save", "Save"), true) {
            save = true;
        }
    });

    header_scroll_body(ui, &title, |ui| {
        // 顶部插图（ChatListNewFolder.tgs，140pt 居中）。
        let (row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 140.0), Sense::hover());
        let pad = ((row.width() - 140.0) * 0.5).max(0.0);
        let mut art = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_size(
                    Pos2::new(row.left() + pad, row.top()),
                    Vec2::splat(140.0),
                ))
                .layout(Layout::left_to_right(Align::Center)),
        );
        sticker::asset(&mut art, "assets/animations/ChatListNewFolder.tgs", 140.0);
        ui.add_space(8.0);

        let ex = &mut settings.storage_extra;

        // 选对话：整页替换为页内选择面板（与设置页正文同层，避免模态被面板压住）。
        if ex.folder_picker != ChatPickerTarget::None {
            let target = ex.folder_picker;
            let exclude = if target == ChatPickerTarget::Include {
                ex.folder_draft.include_ids.clone()
            } else {
                ex.folder_draft.exclude_ids.clone()
            };
            let picked = chat_picker_panel(
                ui,
                &ex.folder_mock_chats,
                &mut ex.folder_picker_query,
                &mut ex.folder_picker_picked,
                &exclude,
            );
            if let Some(done) = picked {
                if done {
                    let picked = std::mem::take(&mut ex.folder_picker_picked);
                    if target == ChatPickerTarget::Include {
                        ex.folder_draft
                            .exclude_ids
                            .retain(|id| !picked.contains(id));
                        for id in picked {
                            if !ex.folder_draft.include_ids.contains(&id) {
                                ex.folder_draft.include_ids.push(id);
                            }
                        }
                    } else {
                        ex.folder_draft
                            .include_ids
                            .retain(|id| !picked.contains(id));
                        for id in picked {
                            if !ex.folder_draft.exclude_ids.contains(&id) {
                                ex.folder_draft.exclude_ids.push(id);
                            }
                        }
                    }
                    changed = true;
                }
                ex.folder_picker = ChatPickerTarget::None;
                ex.folder_picker_query.clear();
            }
            return;
        }

        // A. 名称（图标按钮 + 输入框 + emoji 按钮，下方 x/12）
        if name_field(
            ui,
            &mut state,
            &mut ex.folder_draft.name,
            ex.folder_draft.icon,
        ) {
            changed = true;
        }
        ui.add_space(4.0);
        let (count_row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
        widgets::text(
            ui,
            Pos2::new(count_row.left() + 4.0, count_row.top()),
            &format!("{}/{NAME_MAX}", ex.folder_draft.name.chars().count()),
            12.0,
            theme::text_faint(),
        );
        ui.add_space(18.0);

        // B. 包含的聊天
        kit::section_header(ui, &crate::i18n::tr("FilterInclude", "FilterInclude"));
        ui.add_space(6.0);
        kit::card(ui, |ui| {
            ui.add_space(4.0);
            let labels = [
                crate::i18n::tr("FilterContacts", "AutodownloadContacts"),
                crate::i18n::tr("FilterNonContacts", "FilterNonContacts"),
                crate::i18n::tr("FilterBots", "ChannelBots"),
                crate::i18n::tr("FilterGroups", "FilterGroups"),
                crate::i18n::tr("FilterChannels", "FilterChannels"),
            ];
            let flags = [
                &mut ex.folder_draft.include_contacts,
                &mut ex.folder_draft.include_non_contacts,
                &mut ex.folder_draft.include_bots,
                &mut ex.folder_draft.include_groups,
                &mut ex.folder_draft.include_channels,
            ];
            for (label, flag) in labels.iter().zip(flags) {
                if kit::switch_row(ui, label, None, flag) {
                    changed = true;
                }
            }
            ui.add_space(2.0);
            kit::divider(ui);
            ui.add_space(2.0);
            if chat_rows(
                ui,
                &mut ex.folder_draft.include_ids,
                &ex.folder_mock_chats,
                "include",
            ) {
                changed = true;
            }
            // 会话选择走页内会话选择面板。
            if kit::button(
                ui,
                &crate::i18n::tr("FilterAddChats", "FilterAddChats"),
                false,
            ) {
                ex.folder_picker = ChatPickerTarget::Include;
                ex.folder_picker_picked.clear();
                ex.folder_picker_query.clear();
            }
            ui.add_space(6.0);
        });
        ui.add_space(8.0);
        kit::caption(
            ui,
            &crate::i18n::tr("FilterIncludeInfo", "FilterIncludeInfo"),
        );
        ui.add_space(20.0);

        // C. 排除的聊天（文件夹被分享时整段收起）
        let share_links = &ex.folder_draft.share_links;
        if share_links.is_empty() {
            kit::section_header(ui, &crate::i18n::tr("FilterExclude", "FilterExclude"));
            ui.add_space(6.0);
            kit::card(ui, |ui| {
                ui.add_space(4.0);
                let labels = [
                    crate::i18n::tr("FilterMuted", "AccDescrNotificationsMuted"),
                    crate::i18n::tr("FilterRead", "FilterRead"),
                    crate::i18n::tr("FilterArchived", "FilterArchived"),
                ];
                let flags = [
                    &mut ex.folder_draft.exclude_muted,
                    &mut ex.folder_draft.exclude_read,
                    &mut ex.folder_draft.exclude_archived,
                ];
                for (label, flag) in labels.iter().zip(flags) {
                    if kit::switch_row(ui, label, None, flag) {
                        changed = true;
                    }
                }
                ui.add_space(2.0);
                kit::divider(ui);
                ui.add_space(2.0);
                if chat_rows(
                    ui,
                    &mut ex.folder_draft.exclude_ids,
                    &ex.folder_mock_chats,
                    "exclude",
                ) {
                    changed = true;
                }
                if kit::button(
                    ui,
                    &crate::i18n::tr("FilterAddChats", "FilterAddChats"),
                    false,
                ) {
                    ex.folder_picker = ChatPickerTarget::Exclude;
                    ex.folder_picker_picked.clear();
                    ex.folder_picker_query.clear();
                }
                ui.add_space(6.0);
            });
            ui.add_space(8.0);
            kit::caption(
                ui,
                &crate::i18n::tr("FilterExcludeInfo", "FilterExcludeInfo"),
            );
            ui.add_space(20.0);
        }

        // D. 标签颜色（会员功能）
        if tag_color_section(ui, &mut ex.folder_draft, premium, &mut note) {
            changed = true;
        }

        // E. 分享链接（仅已有文件夹），走 TDLib get/create/deleteChatFolderInviteLink
        if let Some(folder) = existing_folder.as_ref() {
            kit::section_header(ui, &crate::i18n::tr("FilterShare", "FilterShare"));
            kit::caption(
                ui,
                &crate::i18n::tr(
                    "FilterInviteLinksHintNew",
                    "与其他人分享此文件夹内的部分群组和频道。",
                ),
            );
            ui.add_space(6.0);
            kit::card(ui, |ui| {
                if kit::switch_row(
                    ui,
                    &crate::i18n::tr_owned("own.settings-misc.allow_sharing_the_folder"),
                    None,
                    &mut ex.folder_draft.is_shareable,
                ) {
                    changed = true;
                }
                if !ex.folder_draft.is_shareable {
                    return;
                }
                let links = ex.folder_draft.share_links.clone();
                for link in &links {
                    kit::divider(ui);
                    let (row, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
                    widgets::text(
                        ui,
                        Pos2::new(row.left() + 8.0, row.center().y - 8.0),
                        link,
                        12.0,
                        theme::text_muted(),
                    );
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(Rect::from_min_max(
                                Pos2::new(row.right() - 150.0, row.top() + 4.0),
                                Pos2::new(row.right() - 8.0, row.bottom() - 4.0),
                            ))
                            .layout(Layout::right_to_left(Align::Center)),
                    );
                    if kit::small_button(&mut child, &crate::i18n::tr("Delete", "Delete"), false) {
                        out.commands.push(SettingsCommand::DeleteFolderInviteLink {
                            folder_id: folder.id,
                            invite_link: link.clone(),
                        });
                    }
                    if kit::small_button(&mut child, &crate::i18n::tr("Copy", "Copy"), false) {
                        ui.ctx().copy_text(link.clone());
                        note = Some(crate::i18n::tr_owned("own.legacy.invite_link_copied"));
                    }
                }
                kit::divider(ui);
                ui.add_space(4.0);
                if kit::button(ui, &crate::i18n::tr("CreateLink", "StoryLinkCreate"), false) {
                    out.commands.push(SettingsCommand::CreateFolderInviteLink {
                        folder_id: folder.id,
                        name: ex.folder_draft.name.trim().to_string(),
                        chat_ids: folder.included_chat_ids.clone(),
                    });
                }
                ui.add_space(6.0);
            });
            ui.add_space(20.0);
        }

        // F. 保存（页头按钮触发；选择器打开时按钮照常可点）
        if save {
            let draft = ex.folder_draft.clone();
            let name = draft.name.trim().to_string();
            let name_len = name.chars().count();
            let has_include = !draft.include_ids.is_empty()
                || draft.include_contacts
                || draft.include_non_contacts
                || draft.include_bots
                || draft.include_groups
                || draft.include_channels;
            if name_len == 0 || name_len > NAME_MAX {
                note = Some(crate::i18n::tr_owned(
                    "own.legacy.save_failed_the_folder_name_must_be_1_12_characters",
                ));
            } else if !has_include {
                note = Some(crate::i18n::tr_owned(
                    "own.legacy.save_failed_select_at_least_one_chat_or_chat_type",
                ));
            } else {
                let index = editing.filter(|index| *index < settings.folders.len());
                let included_chat_ids = folder_ids_from_picker(
                    &ex.folder_mock_chats,
                    &draft.include_ids,
                    existing_folder
                        .as_ref()
                        .map(|folder| folder.included_chat_ids.as_slice())
                        .unwrap_or(&[]),
                );
                let excluded_chat_ids = folder_ids_from_picker(
                    &ex.folder_mock_chats,
                    &draft.exclude_ids,
                    existing_folder
                        .as_ref()
                        .map(|folder| folder.excluded_chat_ids.as_slice())
                        .unwrap_or(&[]),
                );
                out.commands.push(SettingsCommand::SaveFolder {
                    index,
                    name,
                    included_chat_ids,
                    excluded_chat_ids,
                });
                open = Some(SettingsPage::Folders);
            }
        }
    });

    // 图标浮层 / emoji 选择器画在正文之后：两者都是 Order::Foreground 的 Area，
    // 不会被页头毛玻璃或滚动区裁掉。
    if state.icon_open
        && icon_flyout(
            ui.ctx(),
            &mut state,
            &mut settings.storage_extra.folder_draft,
        )
    {
        changed = true;
    }
    if state.emoji.is_some()
        && emoji_overlay(
            ui.ctx(),
            &mut state,
            &mut settings.storage_extra.folder_draft.name,
        )
    {
        changed = true;
    }
    // 离开页面（返回 / 保存）就丢掉浮层状态，下次进页面不残留。
    if out.back || open.is_some() {
        ui.ctx()
            .data_mut(|data| data.remove_temp::<FolderEditUi>(ui_state_id()));
    } else {
        ui.ctx()
            .data_mut(|data| data.insert_temp(ui_state_id(), state));
    }

    out.changed = changed;
    out.note = note;
    out.open = open;
    out
}
