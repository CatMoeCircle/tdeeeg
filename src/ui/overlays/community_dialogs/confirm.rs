//! 删除社群的二级确认弹窗。

use eframe::egui::{
    Color32, CornerRadius, CursorIcon, Id, Pos2, Rect, Sense, TextWrapMode, Ui, Vec2,
};

use crate::theme;

use super::common::{
    draw_line, icon_hover_bg, paint_galley, panel_shadow, surface_bg, text_galley, LineStyle,
    TextAlignX, PANEL_RADIUS, SCREEN_PADDING,
};
use super::types::{CommunitySettingsAction, CommunitySettingsData, CommunitySettingsState};

/// 二级确认弹窗（z-10000、遮罩 black/50、面板 w-80(320) rounded-2xl p-5）。
pub(super) fn confirm_delete_modal(
    ui: &mut Ui,
    data: &CommunitySettingsData,
    state: &mut CommunitySettingsState,
    actions: &mut Vec<CommunitySettingsAction>,
) {
    let ctx = ui.ctx().clone();
    let screen = ctx.viewport_rect();
    let width = 320.0_f32.min((screen.width() - SCREEN_PADDING * 2.0).max(200.0));
    let title_height = 24.0;
    let desc = crate::i18n::web(
        "lng_community_delete_sure",
        "确定要删除此社群吗？这将解除所有关联聊天。",
    );
    let desc_galley = text_galley(
        ui,
        &desc,
        14.0,
        theme::text_muted(),
        false,
        (width - 40.0).max(1.0),
        TextWrapMode::Wrap,
    );
    let desc_height = desc_galley.size().y;
    let buttons_height = 36.0;
    let panel_height = 20.0 + title_height + 8.0 + desc_height + 20.0 + buttons_height + 20.0;
    let panel_rect = Rect::from_center_size(screen.center(), Vec2::new(width, panel_height));

    // 遮罩 black/50：画在设置面板之上，先于确认面板。
    ui.painter()
        .rect_filled(screen, CornerRadius::ZERO, Color32::from_black_alpha(128));
    let dim = ui.interact(
        screen,
        Id::unique(("community_settings", "confirm_dim")),
        Sense::click(),
    );

    // 面板（bg-white / dark:bg-gray-800 + rounded-2xl + shadow-2xl）。
    ui.painter()
        .add(panel_shadow().as_shape(panel_rect, CornerRadius::same(PANEL_RADIUS)));
    ui.painter()
        .rect_filled(panel_rect, CornerRadius::same(PANEL_RADIUS), surface_bg());
    draw_line(
        ui,
        Rect::from_min_size(
            Pos2::new(panel_rect.left() + 20.0, panel_rect.top() + 20.0),
            Vec2::new((width - 40.0).max(1.0), title_height),
        ),
        &crate::i18n::web("lng_community_delete", "删除社群"),
        16.0,
        theme::text_primary(),
        LineStyle {
            strong: true,
            truncate: true,
            align: TextAlignX::Left,
        },
    );
    paint_galley(
        ui,
        Pos2::new(
            panel_rect.left() + 20.0,
            panel_rect.top() + 20.0 + title_height + 8.0,
        ),
        &desc_galley,
        theme::text_muted(),
        false,
    );

    // 底部按钮：取消（ghost）+ 删除（红底白字），右对齐、间距 8。
    let buttons_top = panel_rect.top() + 20.0 + title_height + 8.0 + desc_height + 20.0;
    let delete_label = crate::i18n::web("lng_community_delete", "删除社群");
    let cancel_label = crate::i18n::web("lng_cancel", "取消");
    let delete_width = text_galley(
        ui,
        &delete_label,
        14.0,
        Color32::WHITE,
        false,
        240.0,
        TextWrapMode::Extend,
    )
    .size()
    .x + 24.0;
    let cancel_width = text_galley(
        ui,
        &cancel_label,
        14.0,
        theme::text_muted(),
        false,
        240.0,
        TextWrapMode::Extend,
    )
    .size()
    .x + 24.0;
    let delete_rect = Rect::from_min_size(
        Pos2::new(panel_rect.right() - 20.0 - delete_width, buttons_top),
        Vec2::new(delete_width, buttons_height),
    );
    let cancel_rect = Rect::from_min_size(
        Pos2::new(delete_rect.left() - 8.0 - cancel_width, buttons_top),
        Vec2::new(cancel_width, buttons_height),
    );

    let cancel_response = ui.interact(
        cancel_rect,
        Id::unique(("community_settings", "confirm_cancel")),
        Sense::click(),
    );
    let cancel_response = if data.saving {
        cancel_response
    } else {
        cancel_response.on_hover_cursor(CursorIcon::PointingHand)
    };
    if !data.saving && cancel_response.hovered() {
        ui.painter()
            .rect_filled(cancel_rect, CornerRadius::same(8), icon_hover_bg());
    }
    let cancel_color = if data.saving {
        theme::blend(surface_bg(), theme::text_muted(), 0.5)
    } else {
        theme::text_muted()
    };
    draw_line(
        ui,
        cancel_rect,
        &cancel_label,
        14.0,
        cancel_color,
        LineStyle {
            strong: false,
            truncate: false,
            align: TextAlignX::Center,
        },
    );

    let delete_response = ui.interact(
        delete_rect,
        Id::unique(("community_settings", "confirm_delete")),
        Sense::click(),
    );
    let delete_response = if data.saving {
        delete_response
    } else {
        delete_response.on_hover_cursor(CursorIcon::PointingHand)
    };
    let delete_fill = if data.saving {
        theme::blend(surface_bg(), theme::error(), 0.5)
    } else if delete_response.hovered() {
        theme::blend(theme::error(), Color32::WHITE, 0.10)
    } else {
        theme::error()
    };
    ui.painter()
        .rect_filled(delete_rect, CornerRadius::same(8), delete_fill);
    draw_line(
        ui,
        delete_rect,
        &delete_label,
        14.0,
        theme::contrast_text(theme::error()),
        LineStyle {
            strong: false,
            truncate: false,
            align: TextAlignX::Center,
        },
    );

    let clicked_outside = dim.clicked()
        && dim
            .interact_pointer_pos()
            .map_or(true, |pos| !panel_rect.contains(pos));
    if clicked_outside || (cancel_response.clicked() && !data.saving) {
        state.confirm_delete = false;
    }
    if delete_response.clicked() && !data.saving {
        state.confirm_delete = false;
        actions.push(CommunitySettingsAction::Delete);
    }
}
