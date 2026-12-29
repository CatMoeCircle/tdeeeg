//! 聊天「全部翻译」栏。
//!
//! 与置顶/音乐共处同一张顶部玻璃卡（PinnedMessageBar 在上，翻译栏贴在下、
//! 中间 border-t 分区）。本组件只画 36pt 内容行与下拉菜单，不画卡片底色/圆角。

use eframe::egui::{self, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::theme;
use crate::ui::components::icons::{self, Icon};

pub const BAR_HEIGHT: f32 = 36.0;
const BTN: f32 = 36.0;
const PAD_X: f32 = 8.0;
const GAP: f32 = 4.0;
const MENU_ROW_H: f32 = 34.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatTranslateAction {
    /// 开启 / 关闭「全部翻译」
    Toggle,
    /// 打开 / 收起目标语言菜单
    More,
    /// 隐藏这个聊天的翻译栏
    Hide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatTranslateMenuAction {
    /// 显式选择目标语言下标（TranslateSettings::targets）
    SelectLanguage(usize),
    /// 不再翻译检测到的源语言
    DoNotTranslate,
    Hide,
}

fn hover_fill(ui: &Ui, rect: Rect, hovered: bool, tint: egui::Color32, weight: f32) {
    if hovered {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(4),
            theme::blend(theme::window_bg(), tint, weight),
        );
    }
}

/// 绘制 36pt attached 翻译栏；返回本帧动作。
pub fn chat_translate_bar(
    ui: &mut Ui,
    translating: bool,
    target_label: &str,
    menu_open: bool,
) -> Option<ChatTranslateAction> {
    let mut action = None;
    let (row, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), BAR_HEIGHT), Sense::hover());
    let close_rect = Rect::from_center_size(
        Pos2::new(row.right() - PAD_X - BTN * 0.5, row.center().y),
        Vec2::splat(BTN),
    );
    let more_rect = Rect::from_center_size(
        Pos2::new(close_rect.left() - GAP - BTN * 0.5, row.center().y),
        Vec2::splat(BTN),
    );
    let main_rect = Rect::from_min_max(
        Pos2::new(row.left() + PAD_X, row.top()),
        Pos2::new(more_rect.left() - GAP, row.bottom()),
    );
    let pointer = ui.input(|input| input.pointer.hover_pos());
    let main_hovered = pointer.is_some_and(|pos| main_rect.contains(pos));
    let more_hovered = pointer.is_some_and(|pos| more_rect.contains(pos));
    let close_hovered = pointer.is_some_and(|pos| close_rect.contains(pos));
    hover_fill(ui, main_rect, main_hovered, theme::brand(), 0.10);
    hover_fill(ui, more_rect, more_hovered, theme::text_muted(), 0.12);
    hover_fill(ui, close_rect, close_hovered, theme::error(), 0.10);

    let label = if translating {
        crate::i18n::tr_owned("ShowOriginalButton").to_string()
    } else {
        format!("{} {target_label}", crate::i18n::tr_owned("TranslateTo"))
    };
    let label_color = if translating {
        theme::text_primary()
    } else {
        theme::brand()
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label, FontId::proportional(12.5), label_color);
    let icon_size = 16.0;
    let content_w = icon_size + 8.0 + galley.size().x;
    let content_left = main_rect.center().x - content_w * 0.5;
    let icon_rect = Rect::from_center_size(
        Pos2::new(content_left + icon_size * 0.5, main_rect.center().y),
        Vec2::splat(icon_size),
    );
    icons::paint(ui, Icon::Languages, icon_rect, label_color);
    ui.painter().galley(
        Pos2::new(
            icon_rect.right() + 8.0,
            main_rect.center().y - galley.size().y * 0.5,
        ),
        galley.clone(),
        label_color,
    );

    let main = ui.interact(
        main_rect,
        ui.scope_id().with("chat_translate_toggle"),
        Sense::click(),
    );
    if main.clicked() {
        action = Some(ChatTranslateAction::Toggle);
    }
    let more = ui.interact(
        more_rect,
        ui.scope_id().with("chat_translate_more"),
        Sense::click(),
    );
    icons::paint(
        ui,
        Icon::MoreHorizontal,
        Rect::from_center_size(more_rect.center(), Vec2::splat(16.0)),
        if more_hovered || menu_open {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
    );
    if more.clicked() {
        action = Some(ChatTranslateAction::More);
    }
    let close = ui.interact(
        close_rect,
        ui.scope_id().with("chat_translate_hide"),
        Sense::click(),
    );
    icons::paint(
        ui,
        Icon::Close,
        Rect::from_center_size(close_rect.center(), Vec2::splat(16.0)),
        if close_hovered {
            theme::error()
        } else {
            theme::text_faint()
        },
    );
    if close.clicked() {
        action = Some(ChatTranslateAction::Hide);
    }
    action
}

/// 目标语言下拉 + 不再翻译检测到的源语言 + 隐藏翻译栏。
///
/// 会话级自动翻译目标语言和单条翻译共用同一个目标语言设置，列表都是全量语言目录
/// 不是单独的 5 项。原生版同样只维护一份目录：`crate::translate::option_labels()`
/// （0 = 跟随语言包，1..=12 = 语言），菜单下标直接等于 `settings.translate.target`。
///
/// 菜单自带顶部分隔线：在光标处横贯 ui.max_rect()，不占布局高度。
pub fn chat_translate_menu(
    ui: &mut Ui,
    target: usize,
    detected_language: Option<&str>,
) -> Option<ChatTranslateMenuAction> {
    let mut action = None;
    let y = ui.cursor().top();
    let rect = ui.max_rect();
    ui.painter().line_segment(
        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
        egui::Stroke::new(1.0, theme::divider()),
    );
    ui.add_space(4.0);
    let labels = crate::translate::option_labels();
    let safe_bottom = crate::ui::components::toast::bottom_chrome_top(ui.ctx())
        .unwrap_or_else(|| ui.ctx().content_rect().bottom() - 8.0)
        - 8.0;
    let max_height = (safe_bottom - ui.cursor().top()).max(MENU_ROW_H * 3.0);
    egui::ScrollArea::vertical()
        .id_salt("chat_translate_menu_scroll")
        .max_height(max_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if let Some(language) = detected_language {
                let (rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), MENU_ROW_H),
                    Sense::hover(),
                );
                let hovered = ui
                    .input(|input| input.pointer.hover_pos())
                    .is_some_and(|pos| rect.contains(pos));
                if hovered {
                    ui.painter()
                        .rect_filled(rect, egui::CornerRadius::same(4), theme::hover_bg());
                }
                let label = crate::i18n::tr_key_fmt(
                    "DoNotTranslateLanguage",
                    &[("0", &crate::translate::language_display_label(language))],
                );
                ui.painter().text(
                    Pos2::new(rect.left() + 12.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(13.0),
                    theme::text_primary(),
                );
                let response = ui.interact(
                    rect,
                    ui.scope_id().with("chat_translate_menu_do_not_translate"),
                    Sense::click(),
                );
                if response.clicked() {
                    action = Some(ChatTranslateMenuAction::DoNotTranslate);
                }
            }
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), MENU_ROW_H), Sense::hover());
            let hovered = ui
                .input(|input| input.pointer.hover_pos())
                .is_some_and(|pos| rect.contains(pos));
            if hovered {
                ui.painter()
                    .rect_filled(rect, egui::CornerRadius::same(4), theme::hover_bg());
            }
            ui.painter().text(
                Pos2::new(rect.left() + 12.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                crate::i18n::tr_owned("own.common.hide_translation_bar"),
                FontId::proportional(13.0),
                theme::text_primary(),
            );
            let response = ui.interact(
                rect,
                ui.scope_id().with("chat_translate_menu_hide"),
                Sense::click(),
            );
            if response.clicked() {
                action = Some(ChatTranslateMenuAction::Hide);
            }
            let y = ui.cursor().top();
            let rect = ui.max_rect();
            ui.painter().line_segment(
                [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                egui::Stroke::new(1.0, theme::divider()),
            );
            ui.add_space(4.0);
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
            ui.painter().text(
                Pos2::new(rect.left() + 12.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                crate::i18n::tr_owned("TranslateTo"),
                FontId::proportional(11.5),
                theme::text_faint(),
            );
            for (index, label) in labels.iter().enumerate() {
                let (rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), MENU_ROW_H),
                    Sense::hover(),
                );
                let hovered = ui
                    .input(|input| input.pointer.hover_pos())
                    .is_some_and(|pos| rect.contains(pos));
                if hovered {
                    ui.painter()
                        .rect_filled(rect, egui::CornerRadius::same(4), theme::hover_bg());
                }
                let selected = index == target;
                let color = if selected {
                    theme::brand()
                } else {
                    theme::text_primary()
                };
                ui.painter().text(
                    Pos2::new(rect.left() + 12.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    label.as_str(),
                    FontId::proportional(13.0),
                    color,
                );
                if selected {
                    icons::paint(
                        ui,
                        Icon::Check,
                        Rect::from_center_size(
                            Pos2::new(rect.right() - 16.0, rect.center().y),
                            Vec2::splat(16.0),
                        ),
                        theme::brand(),
                    );
                }
                let response = ui.interact(
                    rect,
                    ui.scope_id().with(("chat_translate_lang", index)),
                    Sense::click(),
                );
                if response.clicked() {
                    action = Some(ChatTranslateMenuAction::SelectLanguage(index));
                }
            }
        });
    ui.add_space(4.0);
    action
}

/// 消息区「全部翻译」栏的每帧只读数据（attached 形态，画在置顶卡里）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatTranslateBarData<'a> {
    /// 当前会话是否已开启全部翻译（决定主按钮文案 / 颜色）。
    pub translating: bool,
    /// 目标语言显示名（TranslateSettings::target_label）。
    pub target_label: &'a str,
    /// 目标语言下拉是否展开。
    pub menu_open: bool,
    /// 当前选中的目标语言下标（TranslateSettings::target）。
    pub target: usize,
    /// 当前会话识别出的源语言码（None = 尚未识别，不显示「不再翻译」入口）。
    pub detected_language: Option<&'a str>,
}

/// 组件一帧产出的动作；由业务层（App）分发。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatTranslateEntryAction {
    /// 36pt 栏本身（开启 / 收起 / 隐藏）。
    Bar(ChatTranslateAction),
    /// 目标语言下拉（选语言 / 不翻译 / 隐藏）。
    Menu(ChatTranslateMenuAction),
}

/// 动作式入口：只读 data，画 36pt 栏 + 按需画下拉，返回本帧动作（最多一条业务动作）。
///
/// 先画栏，再画菜单；菜单是否画只看本帧传入的 `menu_open`。
pub fn entry(ui: &mut Ui, data: &ChatTranslateBarData<'_>) -> Vec<ChatTranslateEntryAction> {
    let mut actions = Vec::new();
    if let Some(action) =
        chat_translate_bar(ui, data.translating, data.target_label, data.menu_open)
    {
        actions.push(ChatTranslateEntryAction::Bar(action));
    }
    if data.menu_open {
        if let Some(action) = chat_translate_menu(ui, data.target, data.detected_language) {
            actions.push(ChatTranslateEntryAction::Menu(action));
        }
    }
    actions
}
