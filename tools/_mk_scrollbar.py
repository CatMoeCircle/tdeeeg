from pathlib import Path
content = r####"""//! egui 风格 floating 滚动条（gpui 0.2.2 只预留布局、不绘制，这里自己画）。
//!
//! 规格对齐 src/theme.rs 里的 ScrollStyle::floating：
//! - 条宽 4pt（floating_width），最小滑块长 24pt，圆角；
//! - 默认淡显：active alpha 0.38（浅色 slate #64748b）/ 0.20（深色白）；
//!   hover / 拖动 0.55 / 0.32；轨道完全不画（floating_allocated_width=0）；
//! - 内容不溢出时完全不画；滚动条浮在内容右缘，不占布局宽度。

use std::hash::{Hash, Hasher};

use gpui::{
    canvas, div, point, px, App, Bounds, Div, DragMoveEvent, IntoElement, MouseButton,
    PathBuilder, Pixels, Render, ScrollHandle, Stateful, Window,
};

use super::super::theme;

/// 滚动条参数（egui ScrollStyle::floating）。
const BAR_W: f32 = 4.0;
const MIN_THUMB: f32 = 24.0;
const EDGE_PAD: f32 = 2.0;

/// 滑块颜色（egui widgets.inactive.fg_stroke.color x active_handle_opacity）。
fn thumb_color(hovered: bool) -> gpui::Hsla {
    if theme::is_dark() {
        theme::srgba(255, 255, 255, if hovered { 82 } else { 51 })
    } else {
        theme::srgba(0x64, 0x74, 0x8b, if hovered { 140 } else { 97 })
    }
}

/// 拖动滚动条用的载荷（带 handle 标识，避免多个滚动区串扰）。
#[derive(Clone)]
struct ScrollbarDrag {
    id: u64,
}

fn id_hash(id: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

struct DragGhost;
impl Render for DragGhost {
    fn render(&mut self, _w: &mut Window, _c: &mut App) -> impl IntoElement {
        div()
    }
}

/// 滚动条覆盖层：绝对定位在滚动容器右缘，按 handle 的 offset/max_offset 画滑块。
fn overlay(id: &'static str, handle: ScrollHandle) -> impl IntoElement {
    let hid = id_hash(id);
    let drag_key = handle.clone();
    let paint_key = handle.clone();
    div()
        .absolute()
        .top(px(0.0))
        .right(px(0.0))
        .bottom(px(0.0))
        .w(px(BAR_W + EDGE_PAD * 2.0))
        .cursor_pointer()
        .on_drag(ScrollbarDrag { id: hid }, |_d, _o, _w, cx| {
            cx.new(|_| DragGhost)
        })
        .on_drag_move::<ScrollbarDrag>(
            move |event: &DragMoveEvent<ScrollbarDrag>, window: &mut Window, cx: &mut App| {
                if event
                    .dragged_item()
                    .downcast_ref::<ScrollbarDrag>()
                    .map(|d| d.id)
                    != Some(hid)
                {
                    return;
                }
                let bounds = event.bounds;
                let h = f32::from(bounds.size.height).max(1.0);
                let max_off = f32::from(drag_key.max_offset().height);
                if max_off <= 0.0 {
                    return;
                }
                let thumb = ((h / (h + max_off)) * h).max(MIN_THUMB).min(h);
                let travel = (h - thumb).max(1.0);
                let y = f32::from(event.event.position.y) - f32::from(bounds.origin.y) - thumb * 0.5;
                let frac = (y / travel).clamp(0.0, 1.0);
                let mut o = drag_key.offset();
                o.y = px(-frac * max_off);
                drag_key.set_offset(o);
                let _ = (window, cx);
            },
        )
        .child(canvas(
            move |bounds: Bounds<Pixels>, _w: &mut Window, _c: &mut App| bounds,
            move |bounds: Bounds<Pixels>, _pre: Bounds<Pixels>, window: &mut Window, _cx: &mut App| {
                let max_off = f32::from(paint_key.max_offset().height);
                if max_off <= 0.0 {
                    return; // 内容不溢出：完全不画
                }
                let h = f32::from(bounds.size.height);
                let thumb = ((h / (h + max_off)) * h).max(MIN_THUMB).min(h);
                let offset = f32::from(paint_key.offset().y).abs().min(max_off);
                let frac = offset / max_off;
                let y = f32::from(bounds.origin.y) + frac * (h - thumb) + EDGE_PAD;
                let x = f32::from(bounds.origin.x) + EDGE_PAD;
                let mut path = PathBuilder::fill();
                let r = BAR_W * 0.5;
                let top = y;
                let bottom = (y + thumb - EDGE_PAD * 2.0).max(top + 1.0);
                let left = x;
                let right = x + BAR_W;
                path.move_to(point(px(left + r), px(top)));
                path.line_to(point(px(right - r), px(top)));
                path.line_to(point(px(right), px(top + r)));
                path.line_to(point(px(right), px(bottom - r)));
                path.line_to(point(px(right - r), px(bottom)));
                path.line_to(point(px(left + r), px(bottom)));
                path.line_to(point(px(left), px(bottom - r)));
                path.line_to(point(px(left), px(top + r)));
                path.close();
                if let Ok(p) = path.build() {
                    window.paint_path(p, thumb_color(false));
                }
            },
        ))
}

/// 可滚动区域：内容不溢出时不显示滚动条，溢出时显示 egui 风格 floating 滚动条。
///
/// 用法（替代裸 overflow_y_scroll）：
///   kit::scroll_area("settings-scroll", content)
pub fn scroll_area(id: &'static str, content: impl IntoElement) -> Stateful<Div> {
    let handle = ScrollHandle::new();
    div()
        .id(id)
        .relative()
        .size_full()
        .min_h(px(0.0))
        .overflow_y_scroll()
        .track_scroll(&handle)
        .child(content)
        .child(overlay(id, handle))
}
"""####
Path("src/gpui_ui/kit/scrollbar.rs").write_text(content, encoding="utf-8")
print("written", len(content))
