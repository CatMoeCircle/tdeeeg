//! 编辑页共用的轻量动效与响应式判定。

use eframe::egui::{Context, Event, Id, Response, Ui};

/// 动画时间倍率；egui 全局动画关闭时返回 0。
pub(super) fn duration(ctx: &Context, seconds: f32) -> f32 {
    if ctx.global_style().animation_time <= 0.0 {
        0.0
    } else {
        seconds.max(0.0)
    }
}

pub(super) fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

pub(super) fn hover_amount(ctx: &Context, response: &Response, enabled: bool) -> f32 {
    let seconds = duration(ctx, 0.12);
    if seconds <= 0.0 {
        return if enabled && response.hovered() {
            1.0
        } else {
            0.0
        };
    }
    ease_out_cubic(ctx.animate_bool_with_time(
        response.id.with("profile_edit_hover"),
        enabled && response.hovered(),
        seconds,
    ))
}

pub(super) fn press_amount(ctx: &Context, response: &Response, enabled: bool) -> f32 {
    let seconds = duration(ctx, 0.08);
    if seconds <= 0.0 {
        return if enabled && response.is_pointer_button_down_on() {
            1.0
        } else {
            0.0
        };
    }
    ease_out_cubic(ctx.animate_bool_with_time(
        response.id.with("profile_edit_press"),
        enabled && response.is_pointer_button_down_on(),
        seconds,
    ))
}

pub(super) fn toggle_amount(ctx: &Context, id: Id, value: bool) -> f32 {
    let seconds = duration(ctx, 0.16);
    if seconds <= 0.0 {
        return if value { 1.0 } else { 0.0 };
    }
    ease_out_cubic(ctx.animate_bool_with_time(id, value, seconds))
}

/// 内容宽度档位。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LayoutClass {
    Compact,
    Regular,
    Wide,
}

pub(super) fn layout_class(ui: &Ui) -> LayoutClass {
    let width = ui.available_width();
    if width < 560.0 || crate::ui::narrow_full_bleed(ui.ctx()) {
        LayoutClass::Compact
    } else if width >= 940.0 {
        LayoutClass::Wide
    } else {
        LayoutClass::Regular
    }
}

/// 最近一次有效输入是触摸还是鼠标；窄窗始终按触控尺寸处理。
pub(super) fn touch_target(context: &Context, ui: &Ui) -> bool {
    let detected = context.input(|input| {
        if input.any_touches()
            || input
                .events
                .iter()
                .any(|event| matches!(event, Event::Touch { .. }))
        {
            Some(true)
        } else if input.events.iter().any(|event| {
            matches!(
                event,
                Event::MouseMoved(_) | Event::PointerMoved(_) | Event::PointerButton { .. }
            )
        }) {
            Some(false)
        } else {
            None
        }
    });
    let id = Id::unique("profile_edit_pointer_is_touch");
    if let Some(value) = detected {
        context.data_mut(|data| data.insert_temp(id, value));
    }
    context.data(|data| data.get_temp::<bool>(id).unwrap_or(false))
        || layout_class(ui) == LayoutClass::Compact
}
