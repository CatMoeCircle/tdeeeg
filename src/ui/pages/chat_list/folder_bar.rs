//! 顶部搜索栏与分组标签栏（横向滚动、四种外观、未读角标、切标签滚入视区）。

use super::metrics::unread_text;
use super::*;
use crate::settings::Settings;
use crate::theme;
use crate::ui::components::folder_bar;
use crate::ui::components::icons::{self, Icon};
use eframe::egui::{self, FontId, Pos2, Rect, Sense, Ui, Vec2};

// ── 搜索栏 ──────────────────────────────────────────────────

/// 顶部搜索框（圆形玻璃胶囊 + 搜索图标 + 右侧按钮）。返回是否点击了新建按钮。
pub fn search_bar(ui: &mut Ui, query: &mut String) -> bool {
    let width = ui.available_width();
    // 外层 px-1 pt-1 pb-1：左右/顶部 4 由左栏 Frame 承担，
    // 这里只申请「输入条 36 + 底部 4」= 40，胶囊画在顶部 0..36。
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 40.0), Sense::hover());
    let bar = Rect::from_min_size(rect.min, Vec2::new(width, 36.0));
    crate::ui::components::widgets::top_bar_shadow(ui, bar, 18.0);
    ui.painter().rect_filled(bar, 18.0, theme::glass_surface());

    // 搜索图标：w-3.5 h-3.5（14）+ left-2.5（10）。
    let icon_rect = Rect::from_center_size(
        Pos2::new(bar.left() + 10.0 + 7.0, bar.center().y),
        Vec2::splat(14.0),
    );
    icons::paint(ui, Icon::Search, icon_rect, theme::text_faint());

    let searching = !query.is_empty();
    // 右侧新建按钮：w-6 h-6（24）+ right-1（4），悬停 bg-black/10。
    let action_size = 24.0;
    let action_rect = Rect::from_center_size(
        Pos2::new(bar.right() - 4.0 - action_size * 0.5, bar.center().y),
        Vec2::splat(action_size),
    );
    let action_resp = ui.interact(
        action_rect,
        ui.scope_id().with("chat_search_action"),
        Sense::click(),
    );
    if action_resp.hovered() {
        ui.painter()
            .circle_filled(action_rect.center(), action_size * 0.5, theme::hover_bg());
    }
    icons::paint(
        ui,
        if searching { Icon::Close } else { Icon::Plus },
        action_rect.shrink(4.0),
        theme::text_muted(),
    );

    // 输入区：soft 是 pl-8 pr-8 py-2（32/32），其它 pl-7 pr-8；文字 text-xs（12）。
    let edit_rect = Rect::from_min_max(
        Pos2::new(bar.left() + 32.0, bar.top() + 2.0),
        Pos2::new(bar.right() - 32.0, bar.bottom() - 2.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(edit_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let edit_resp = child.add(
        egui::TextEdit::singleline(query)
            .id_salt("chat_search_input")
            .frame(egui::Frame::NONE)
            .hint_text(egui::RichText::new("Search").color(theme::text_faint()))
            .font(FontId::proportional(12.0))
            .desired_width(edit_rect.width()),
    );
    let action_clicked = action_resp.clicked();
    if action_clicked && searching {
        query.clear();
        edit_resp.request_focus();
    }
    if searching && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
        query.clear();
    }
    if ui.input(|input| input.modifiers.command && input.key_pressed(egui::Key::K)) {
        edit_resp.request_focus();
    }
    action_clicked && !searching
}

// ── 分组栏 ──────────────────────────────────────────────────

/// 分组标签栏（可横向滚动、四种外观样式）。返回被点击的分组下标。
///
/// 绘制在 [`crate::ui::components::folder_bar`]：资料页的「分类栏」用的是同一份实现，
/// 样式 / 图标 / 角标 / 选中态滑动 / 切标签自动滚入视区都只维护一处。
pub fn folder_tabs(
    ui: &mut Ui,
    tabs: &[FolderTab],
    active: usize,
    unread: &[i32],
    settings: &Settings,
    highlight: FolderHighlight,
) -> Option<usize> {
    let items: Vec<folder_bar::Tab> = tabs
        .iter()
        .enumerate()
        .map(|(i, tab)| {
            let badge = unread.get(i).copied().unwrap_or(0);
            folder_bar::Tab {
                label: &tab.name,
                icon: tab.icon,
                badge: (settings.show_folder_unread && badge > 0)
                    .then(|| unread_text(badge, settings.unread_99_plus)),
            }
        })
        .collect();
    // full-width：胶囊占满整行（见 folder_bar::chat_bar）。
    folder_bar::chat_bar(
        ui,
        &items,
        active,
        settings.folder_style,
        settings.show_folder_icons,
        highlight,
        "chat_list",
        folder_bar::Width::Full,
    )
    .0
}
