//! 弹窗共用部件：社区对话行、骨架占位、radio 行与白卡 / 圆形图标钮。

use eframe::egui::{
    CornerRadius, CursorIcon, Id, Pos2, Rect, Sense, Stroke, TextWrapMode, Ui, Vec2,
};

use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::icons::{self, Icon};

use super::common::{
    draw_line, icon_hover_bg, paint_galley, row_hover_bg, skeleton_block_bg, skeleton_fill,
    surface_bg, text_galley, type_badge_colors, LineStyle, TextAlignX, CARD_RADIUS, ROW_HEIGHT,
    SETTINGS_SKELETON_ROW_HEIGHT,
};
use super::types::CommunityChatRowData;

/// 一行社区对话：40 头像 + 标题 14 semibold + 右上时间 12 + 预览 12 + 类型徽标。
///
/// first / last 用来给 hover 底色切圆角（卡片是 rounded-xl，首尾行要跟着圆）。
/// 返回是否被点击。
pub(super) fn paint_chat_row(
    ui: &Ui,
    rect: Rect,
    row: &CommunityChatRowData,
    id: Id,
    show_badge: bool,
    first: bool,
    last: bool,
) -> bool {
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, row_corner(first, last), row_hover_bg());
    }

    // 40 方头像（Avatar；用户设置默认圆角 100，即圆形）。
    let avatar_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 12.0, rect.top() + 10.0),
        Vec2::splat(40.0),
    );
    crate::ui::components::avatars::paint(
        ui,
        avatar_rect,
        &row.title,
        row.accent,
        row.photo.as_ref(),
        100,
        false,
        Priority::High,
    );

    // 两行文字块（20 + 2 + 16 = 38）在 40 头像区域内垂直居中 → 起点 offset 1。
    let content_left = avatar_rect.right() + 12.0;
    let content_right = rect.right() - 12.0;
    let block_top = rect.top() + 11.0;

    // 时间：12/16 与标题基线对齐。
    let mut time_width = 0.0;
    if !row.time.is_empty() {
        let galley = text_galley(
            ui,
            &row.time,
            12.0,
            theme::text_faint(),
            false,
            80.0,
            TextWrapMode::Extend,
        );
        time_width = galley.size().x;
        paint_galley(
            ui,
            Pos2::new(content_right - time_width, block_top + 3.0),
            &galley,
            theme::text_faint(),
            false,
        );
    }

    // 标题：text-sm(14/20) semibold + truncate。
    let title_width =
        (content_right - content_left - time_width - if time_width > 0.0 { 8.0 } else { 0.0 })
            .max(1.0);
    draw_line(
        ui,
        Rect::from_min_size(
            Pos2::new(content_left, block_top),
            Vec2::new(title_width, 20.0),
        ),
        &row.title,
        14.0,
        theme::text_primary(),
        LineStyle {
            strong: true,
            truncate: true,
            align: TextAlignX::Left,
        },
    );

    // 预览行 + 类型徽标。
    let preview_top = block_top + 20.0 + 2.0;
    let mut preview_right = content_right;
    if show_badge && !row.type_label.is_empty() {
        let (foreground, background) = type_badge_colors();
        let galley = text_galley(
            ui,
            &row.type_label,
            11.0,
            foreground,
            false,
            200.0,
            TextWrapMode::Extend,
        );
        let badge_width = galley.size().x + 12.0;
        let badge_height = 18.0;
        let badge_rect = Rect::from_min_size(
            Pos2::new(
                content_right - badge_width,
                preview_top + (16.0 - badge_height) * 0.5,
            ),
            Vec2::new(badge_width, badge_height),
        );
        ui.painter()
            .rect_filled(badge_rect, CornerRadius::same(4), background);
        paint_galley(
            ui,
            Pos2::new(
                badge_rect.center().x - galley.size().x * 0.5,
                badge_rect.center().y - galley.size().y * 0.5,
            ),
            &galley,
            foreground,
            false,
        );
        preview_right = badge_rect.left() - 8.0;
    }
    if !row.preview.is_empty() {
        draw_line(
            ui,
            Rect::from_min_size(
                Pos2::new(content_left, preview_top),
                Vec2::new((preview_right - content_left).max(1.0), 16.0),
            ),
            &row.preview,
            12.0,
            theme::text_muted(),
            LineStyle {
                strong: false,
                truncate: true,
                align: TextAlignX::Left,
            },
        );
    }
    response.clicked()
}

/// 首/尾行 hover 圆角：卡片 rounded-xl 的四个角只在首尾行出现。
fn row_corner(first: bool, last: bool) -> CornerRadius {
    CornerRadius {
        nw: if first { CARD_RADIUS } else { 0 },
        ne: if first { CARD_RADIUS } else { 0 },
        sw: if last { CARD_RADIUS } else { 0 },
        se: if last { CARD_RADIUS } else { 0 },
    }
}

/// 详情骨架：rounded-xl 底 + 5 行（40 方头像 + 两行条）。
pub(super) fn paint_detail_skeleton(ui: &Ui, rect: Rect) {
    ui.painter()
        .rect_filled(rect, CornerRadius::same(CARD_RADIUS), skeleton_block_bg());
    paint_skeleton_rows(ui, rect, 5, ROW_HEIGHT, 12.0);
}

/// 设置页对话卡骨架：卡本体已是白底，只画 5 行。
pub(super) fn paint_settings_skeleton(ui: &Ui, rect: Rect) {
    paint_skeleton_rows(ui, rect, 5, SETTINGS_SKELETON_ROW_HEIGHT, 8.0);
}

fn paint_skeleton_rows(ui: &Ui, rect: Rect, count: usize, row_height: f32, row_pad_x: f32) {
    let fill = skeleton_fill(ui);
    let pad = 8.0;
    for index in 0..count {
        let row_top = rect.top() + pad + index as f32 * row_height;
        let avatar = Rect::from_min_size(
            Pos2::new(
                rect.left() + pad + row_pad_x,
                row_top + (row_height - 40.0) * 0.5,
            ),
            Vec2::splat(40.0),
        );
        ui.painter()
            .rect_filled(avatar, CornerRadius::same(12), fill);
        let text_left = avatar.right() + 12.0;
        let text_width = (rect.right() - pad - row_pad_x - text_left).max(1.0);
        let bar1_height = 14.0;
        let bar2_height = 12.0;
        let bars_top = row_top + (row_height - (bar1_height + 6.0 + bar2_height)) * 0.5;
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(text_left, bars_top),
                Vec2::new(text_width * 0.6, bar1_height),
            ),
            CornerRadius::same(2),
            fill,
        );
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(text_left, bars_top + bar1_height + 6.0),
                Vec2::new(text_width * 0.4, bar2_height),
            ),
            CornerRadius::same(2),
            fill,
        );
    }
}

/// 设置页 radio 行（20 圆点 mt-1 + 主文 14 + 说明 12）。返回是否被点击。
pub(super) fn paint_radio_option(
    ui: &Ui,
    rect: Rect,
    id: Id,
    selected: bool,
    title: &str,
    description: &str,
) -> bool {
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    // 20 圆点：mt-1 h-5 w-5。
    let center = Pos2::new(rect.left() + 10.0, rect.top() + 14.0);
    if selected {
        ui.painter()
            .circle_stroke(center, 9.0, Stroke::new(2.0, theme::brand()));
        ui.painter().circle_filled(center, 4.5, theme::brand());
    } else {
        ui.painter()
            .circle_stroke(center, 9.0, Stroke::new(1.5, theme::text_faint()));
    }
    let text_left = rect.left() + 32.0; // radio 20 + gap-3 12
    let text_width = (rect.right() - text_left).max(1.0);
    draw_line(
        ui,
        Rect::from_min_size(
            Pos2::new(text_left, rect.top()),
            Vec2::new(text_width, 20.0),
        ),
        title,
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
            Pos2::new(text_left, rect.top() + 22.0),
            Vec2::new(text_width, 16.0),
        ),
        description,
        12.0,
        theme::text_muted(),
        LineStyle {
            strong: false,
            truncate: true,
            align: TextAlignX::Left,
        },
    );
    response.clicked()
}

/// 白卡：rounded-xl bg-white dark:bg-gray-800，返回卡片矩形。
pub(super) fn card(ui: &mut Ui, width: f32, height: f32) -> Rect {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(CARD_RADIUS), surface_bg());
    rect
}

/// 头部 32pt 圆钮（hover 圆底 + Lucide 图标）。
pub(super) fn round_icon_button(ui: &Ui, rect: Rect, id: Id, icon: Icon, icon_size: f32) -> bool {
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if response.hovered() {
        ui.painter()
            .circle_filled(rect.center(), rect.width() * 0.5, icon_hover_bg());
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(icon_size)),
        theme::text_muted(),
    );
    response.clicked()
}
