//! 设置二级页的共用组件（在第 1 轮设置页基础上抽出来的「页壳 + 常用行控件」）。
//!
//! 约定：新设置页只用这里 + `crate::ui::components::widgets` + `theme::*` 组合，不要各自手画卡片/开关；
//! 颜色一律走主题函数，尺寸尽量 Tailwind（px 当 pt）。
//!
//! 典型页面骨架：
//! ```ignore
//! pub fn xxx_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
//!     let mut out = PageOutcome::default();
//!     let mut changed = false;
//!     out.back = kit::page_scaffold(ui, "页面标题", |ui| {
//!         kit::section_header(ui, "分组");
//!         kit::card(ui, |ui| {
//!             changed |= kit::switch_row(ui, "标题", Some("说明"), &mut settings.xxx);
//!             kit::divider(ui);
//!             // ...
//!         });
//!         ui.add_space(10.0);
//!         kit::note(ui, "未接入 TDLib，本条仅为本地演示。");
//!     });
//!     out.changed = changed;
//!     out
//! }
//! ```

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontId, Layout, Mesh, Pos2, Rect, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2,
};

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;
use crate::ui::layout::frost;

pub(crate) use crate::ui::pages::settings_page::{
    card, divider, section_header, segment_control, switch_row,
};
pub use crate::ui::pages::settings_page::{PageOutcome, SettingsCommand};

// ── 页面骨架 ────────────────────────────────────────────────

/// 页头内容高度（p-4 + 36pt 返回圆钮）。
const ACTION_HEADER_H: f32 = 68.0;
/// 二级页统一页头高度：68pt 内容 + 1pt 底部分隔线。
/// 纯标题页与带右侧动作页共用同一个页头，避免顶部高度/分隔线不一致。
const HEADER_H: f32 = ACTION_HEADER_H + 1.0;
/// 向下滚动后页头收缩到的目标高度：标题 / 返回钮整体上移，回到顶部再展开。
const HEADER_COMPACT_H: f32 = 50.0;
/// 滚动多远时页头完全收缩；之后继续滚动保持紧凑。
const HEADER_COLLAPSE_SCROLL: f32 = 80.0;
/// 收缩 / 展开动画时长（秒）。
const HEADER_ANIM_TIME: f32 = 0.16;
/// 页头遮罩的不透明度：内容从页头背后滚过时只透出一点，标题仍然清楚。
const HEADER_ALPHA: u8 = 0xc4;
/// 壁纸背景下的页头遮罩：只压薄薄一层，保留壁纸的连续观感。
const WALLPAPER_HEADER_ALPHA: u8 = 0x3d;

/// 页头矩形存在 ctx 里，供 page_body 取回来做「滚动穿头 + 遮罩」。
fn header_rect_id() -> egui::Id {
    egui::Id::unique("tdeeeg_settings_detail_header")
}

fn reserve_header(ui: &mut Ui, height: f32) -> Rect {
    let width = ui.available_width();
    // Android 竖屏无顶部栏：状态栏高度计入页头（页头背景 / 毛玻璃从屏幕顶边铺起，
    // 返回钮 / 标题在状态栏下沿），滚动内容可以穿到状态栏后面。
    let top_safe = crate::ui::top_safe_inset(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height + top_safe), Sense::hover());
    rect
}

/// 每个二级页记录自己的滚动偏移，页头据此决定收缩程度。
fn header_offset_id(title: &str) -> egui::Id {
    egui::Id::unique(("tdeeeg_settings_header_offset", title))
}

/// 页头收缩动画的插值状态（按页面标题区分，切页时各自独立）。
fn header_collapse_id(title: &str) -> egui::Id {
    egui::Id::unique(("tdeeeg_settings_header_collapse", title))
}

/// page_body 需要知道当前页标题，才能把滚动偏移记到对应页面。
fn header_title_id() -> egui::Id {
    egui::Id::unique("tdeeeg_settings_detail_header_title")
}

/// 页头随滚动收缩：0 = 顶部完整 69pt，1 = 紧凑 50pt。
/// 偏移由上一帧的 page_scaffold / page_body 写入；这里用 egui 的动画值平滑过渡。
fn header_metrics(ui: &Ui, title: &str) -> (f32, f32) {
    let offset: f32 = ui
        .ctx()
        .data(|d| d.get_temp(header_offset_id(title)).unwrap_or(0.0));
    let t = (offset / HEADER_COLLAPSE_SCROLL).clamp(0.0, 1.0);
    let target = t * t * (3.0 - 2.0 * t);
    let collapse =
        ui.ctx()
            .animate_value_with_time(header_collapse_id(title), target, HEADER_ANIM_TIME);
    (
        HEADER_H + (HEADER_COMPACT_H - HEADER_H) * collapse,
        collapse,
    )
}

fn report_header_scroll(ctx: &egui::Context, title: &str, offset: f32) {
    ctx.data_mut(|d| d.insert_temp(header_offset_id(title), offset));
}

fn store_header(ui: &Ui, rect: Rect, title: &str) {
    ui.ctx().data_mut(|d| {
        d.insert_temp(header_rect_id(), rect);
        d.insert_temp(header_title_id(), title.to_owned());
    });
}

/// 设置页背景当前是不是壁纸（由 App 每帧同步）。
///
/// 壁纸页的「全屏 / 遮罩 / 模糊」调的就是内容卡片底层，设置页不铺壁纸的话
/// 三个控件看起来全是死的；铺上以后页头遮罩也要跟着换薄，否则整条页头是灰带。
fn wallpaper_backdrop_id() -> egui::Id {
    egui::Id::unique("settings_wallpaper_backdrop")
}

pub fn set_wallpaper_backdrop(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(wallpaper_backdrop_id(), on));
}

fn wallpaper_backdrop(ui: &Ui) -> bool {
    ui.ctx()
        .data(|d| d.get_temp::<bool>(wallpaper_backdrop_id()))
        .unwrap_or(false)
}

/// 页头遮罩：用设置页底色本身按 alpha 再铺一遍。
///
/// 遮罩色 = 背景色，所以停住时页头和内容区逐像素同色、看不出边界；内容滚到页头
/// 背后时只透出一点点。遮罩严格止于页头底部的分隔线：线以下不再铺任何半透明底色，
/// 否则内容会被洗出一层「白色模糊遮罩」。必须先画内容、后画遮罩，所以不能塞在
/// 页头控件里，而是由 page_scaffold / page_body 在滚动区之后调用。
fn paint_header_cover(ui: &Ui, header: Rect) {
    // 页头矩形来自 CentralPanel 的可用宽度，比内容卡片宽出右侧那 4pt 的 COLUMN_GAP/边距；
    // 不先夹到卡片裁切矩形上，遮罩和磨砂的右上角就会落到卡片圆角外面——
    // 圆弧被裁成一条竖直的直角边，右沿还压出一条亮缝（用户看到的「右上角不对」）。
    let header = header.intersect(ui.clip_rect());
    if header.width() <= 1.0 || header.height() <= 1.0 {
        return;
    }
    let bg = theme::settings_bg();
    let [r, g, b, _] = bg.to_srgba_unmultiplied();
    // 页头贴着设置卡片顶边：宽屏跟着卡片 12pt 圆角；窄屏满宽卡片为直角。
    let card_top_corners = crate::ui::card_top_corners(ui.ctx());
    // 壁纸底上只留很薄一层同色遮罩：HEADER_ALPHA 是给纯色底算的，
    // 压在壁纸上会变成一条把壁纸整段盖掉的灰带。磨砂仍然由 frost 负责。
    let alpha = if wallpaper_backdrop(ui) {
        WALLPAPER_HEADER_ALPHA
    } else {
        HEADER_ALPHA
    };
    let top = Color32::from_rgba_unmultiplied(r, g, b, alpha);
    // 左边让出 1pt：右栏卡片那条竖分隔线画在 pane.left + 0.5，
    // 遮罩从 pane.left 起铺会把它盖掉，页头这一段就成了「没有左边框」。
    // 下边让出 1pt：底部分隔线画在 header.bottom() - 1，遮罩不能铺到线外。
    let band = Rect::from_min_max(
        Pos2::new(header.left() + 1.0, header.top()),
        Pos2::new(header.right(), header.bottom() - 1.0),
    );
    // 真实背景模糊（磨砂玻璃）：抓取页头背后已经画好的滚动内容 → 高斯模糊 → 合成。
    // 回调必须排在这里（内容之后、页头标题之前）；模糊结果上面再叠同色半透明层，
    // 既保留磨砂质感，又保证标题对比度。
    //
    // 同色遮罩**并进磨砂这一层**（BackdropPass.tint），不要再单独 rect_filled 一遍：
    // 两个圆角矩形各画一次 AA，边缘相差半个像素，页头右上角就会叠出「一暗一亮」
    // 两道 1px 描边（用户看到的「右上角像素不对」）。合成器里一次画完，只有一条边。
    let mut pass = frost::BackdropPass::new(band, 12.0, 24.0).with_corners(card_top_corners);
    pass.tint = top;
    let mut frosted = false;
    if let Some(frost) = ui
        .ctx()
        .data(|d| d.get_temp::<frost::Frost>(frost::handle_id()))
    {
        frosted = frost.frost_passes(ui, &[pass]);
    }
    // GL 不支持 / 本帧被禁用时退回半透明同色遮罩（没有磨砂，但遮罩仍在）。
    if !frosted {
        ui.painter().rect_filled(band, card_top_corners, top);
    }
}

/// 页头控件画在独立的 Middle 层：它在内容之后合成，滚动内容不会盖住返回/标题。
/// 纯标题页也走 action_header（右侧留空），保证返回钮/标题/分隔线的几何完全一致。
fn header_overlay(ui: &mut Ui, header: Rect, title: &str, collapse: f32) -> bool {
    header_overlay_actions(ui, header, title, collapse, |_| {})
}

fn header_overlay_actions(
    ui: &mut Ui,
    header: Rect,
    title: &str,
    collapse: f32,
    add_right: impl FnOnce(&mut Ui),
) -> bool {
    let mut back = false;
    egui::Area::new(egui::Id::unique(("settings_detail_header", title)))
        .order(egui::Order::Middle)
        .fixed_pos(header.min)
        .show(ui.ctx(), |ui| {
            let (rect, _) = ui.allocate_exact_size(header.size(), Sense::hover());
            // 页头整条吃掉点击（左边留 4pt 给左右分栏的拖拽热区），
            // 否则滚到页头下面的按钮会被隔着遮罩点到。
            let block = Rect::from_min_max(Pos2::new(rect.left() + 4.0, rect.top()), rect.max);
            ui.interact(
                block,
                ui.scope_id().with("settings_detail_header_block"),
                Sense::click(),
            );
            let mut head = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            back = action_header(&mut head, rect, title, collapse, add_right);
        });
    back
}

/// 标准二级页：**固定页头**（返回圆钮 + 标题，不随内容滚动）+ 独立滚动内容区。
/// h-full flex flex-col + p-4 border-b 页头 + flex-1 overflow-y-auto 内容区。
/// 页头是半透明遮罩：内容滚到它背后会淡淡透出来，但遮罩色 = 页面底色，边界看不出来。
/// 返回是否点了返回。
pub fn page_scaffold(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) -> bool {
    let (header_h, collapse) = header_metrics(ui, title);
    let header = reserve_header(ui, header_h);
    store_header(ui, header, title);
    let scroll_salt = ("settings_page", title);
    crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
    let out = crate::ui::components::touch_scroll::vertical(scroll_salt)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // 裁切上沿放到页头顶部：内容可以滚到页头背后，由遮罩盖住。
            ui.set_clip_rect(ui.clip_rect().union(header));
            // 页头之外内容区左右仍留 p-6 的 24；底部不留白，内容贴到显示区域底边。
            content_column(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin {
                        left: 24,
                        right: 24,
                        top: 8,
                        bottom: 0,
                    })
                    .show(ui, |ui| {
                        ui.add_space(8.0);
                        add(ui);
                    });
            });
            // 内容铺到屏幕底边：末尾给系统手势条留出滚动余量。
            ui.add_space(crate::ui::bottom_scroll_pad(ui));
            // Android：键盘弹起把可视区压低后，聚焦的输入框若落在键盘下面会被 egui 当成
            // 「不可见」而不再输出 IME 位置，egui-winit 随即收起键盘（闪一下就没了）。
            // 在同一个 ScrollArea 里把聚焦输入框滚回键盘上方（桌面 no-op）。
            crate::app_lifecycle::keep_focused_input_above_keyboard(ui);
        });
    report_header_scroll(ui.ctx(), title, out.state.clamped_offset().y);
    paint_header_cover(ui, header);
    header_overlay(ui, header, title, collapse)
}

/// 只有返回 + 标题的固定页头（与 page_header 同一几何），给自带滚动区的页面用；
/// 滚动区改用 page_body，行为与 page_scaffold 一致。返回是否点了返回。
pub fn back_header(ui: &mut Ui, title: &str) -> bool {
    page_header(ui, title, |_| {})
}

/// 固定页头（可带右侧动作）：返回是否点了返回。
/// 供需要「保存 / 刷新 / 更多」等页头按钮的二级页使用；内容区用 page_body 滚动。
pub fn page_header(ui: &mut Ui, title: &str, add_right: impl FnOnce(&mut Ui)) -> bool {
    let (header_h, collapse) = header_metrics(ui, title);
    let header = reserve_header(ui, header_h);
    store_header(ui, header, title);
    header_overlay_actions(ui, header, title, collapse, add_right)
}

fn action_header(
    ui: &mut Ui,
    header: Rect,
    title: &str,
    collapse: f32,
    add_right: impl FnOnce(&mut Ui),
) -> bool {
    // 页头底部 1pt 是分隔线；Android 竖屏无顶部栏时页头顶部还含状态栏留白，
    // 返回钮 / 标题只在实际页头内容区里居中（状态栏下沿开始），不压到状态栏图标。
    let top_safe = crate::ui::top_safe_inset(ui.ctx());
    let content_h = (header.height() - 1.0 - top_safe).max(1.0);
    let content = Rect::from_min_size(
        Pos2::new(header.left(), header.top() + top_safe),
        Vec2::new(header.width(), content_h),
    );
    let cy = content.center().y;
    // 滚动后：返回圆钮 / 图标 / 标题一起略缩，标题也往返回钮靠近一点。
    let back_r = 18.0 - 3.0 * collapse;
    let icon_size = 20.0 - 2.0 * collapse;
    let title_size = 18.0 - 2.0 * collapse;
    let title_gap = 12.0 - 4.0 * collapse;
    // 返回圆钮（p-2 + w-5 h-5 图标）
    let back_center = Pos2::new(content.left() + 16.0 + 12.0, cy);
    let back_hit = Rect::from_center_size(back_center, Vec2::splat(36.0));
    let resp = ui.interact(
        back_hit,
        ui.scope_id().with("page_header_back"),
        Sense::click(),
    );
    if resp.hovered() {
        ui.painter()
            .circle_filled(back_center, back_r, theme::list_hover());
    }
    icons::paint(
        ui,
        Icon::ChevronLeft,
        Rect::from_center_size(back_center, Vec2::splat(icon_size)),
        theme::text_primary(),
    );
    widgets::text(
        ui,
        Pos2::new(back_hit.right() + title_gap, cy - title_size * 0.55),
        title,
        title_size,
        theme::text_primary(),
    );
    let mut right = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                Pos2::new(content.right() - 320.0, content.top()),
                Pos2::new(content.right() - 16.0, content.bottom()),
            ))
            .layout(Layout::right_to_left(Align::Center)),
    );
    add_right(&mut right);
    drop(right);
    ui.painter().rect_filled(
        Rect::from_min_max(
            Pos2::new(content.left(), content.bottom()),
            Pos2::new(content.right(), content.bottom() + 1.0),
        ),
        0.0,
        theme::divider(),
    );
    resp.clicked()
}

/// 自定义滚动内容区：页头画好之后调用，内容滚到页头背后时同样被遮罩压住。
/// id_salt 保持稳定，重建页面时滚动位置不会丢。
pub fn page_body(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    add: impl FnOnce(&mut Ui),
) {
    let header = ui.ctx().data(|d| d.get_temp::<Rect>(header_rect_id()));
    crate::ui::components::touch_scroll::prepare(ui, id_salt);
    let out = crate::ui::components::touch_scroll::vertical(id_salt)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if let Some(h) = header {
                if h.width() > 1.0 && h.height() > 1.0 {
                    ui.set_clip_rect(ui.clip_rect().union(h));
                }
            }
            content_column(ui, add);
            // 内容铺到屏幕底边：末尾给系统手势条留出滚动余量。
            ui.add_space(crate::ui::bottom_scroll_pad(ui));
            // 同 page_scaffold：键盘弹起后把被键盘挡住的聚焦输入框滚回可视区。
            crate::app_lifecycle::keep_focused_input_above_keyboard(ui);
        });
    if let Some(title) = ui.ctx().data(|d| d.get_temp::<String>(header_title_id())) {
        report_header_scroll(ui.ctx(), &title, out.state.clamped_offset().y);
    }
    if let Some(h) = header {
        paint_header_cover(ui, h);
    }
}

/// 二级页正文内容列的最大宽度。
pub const CONTENT_MAX_W: f32 = 672.0;
/// 内容列左右内边距。
const CONTENT_SIDE_PAD: f32 = 24.0;

/// 二级页正文统一内容列：卡片宽度上限 CONTENT_MAX_W，左右各 24pt 内边距
/// （外层上限 720pt）；可用宽度更大时整列水平居中。
///
/// 所有二级页（page_scaffold / page_body）都经过这里，保证无论窗口多宽，
/// 各页正文的左右边缘都落在同一条线上。页面自己的 Frame 内边距仍在列内生效。
pub fn content_column(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let avail = ui.available_width();
    let outer = CONTENT_MAX_W + CONTENT_SIDE_PAD * 2.0;
    if avail <= outer {
        add(ui);
        return;
    }
    let pad = (avail - outer) * 0.5;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(pad);
        ui.vertical(|ui| {
            ui.set_width(outer);
            add(ui);
        });
    });
}

// ── 基础行 ──────────────────────────────────────────────────

/// 组内小说明（12px 次要色，左侧 16 内边距）。
pub fn caption(ui: &mut Ui, text: &str) {
    let width = ui.available_width();
    let galley = widgets::wrap_galley(ui, text, 12.0, theme::text_muted(), (width - 32.0).max(40.0));
    let height = (galley.size().y + 8.0).max(22.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    widgets::paint_wrapped(
        ui,
        Pos2::new(rect.left() + 16.0, rect.center().y - galley.size().y * 0.5),
        &galley,
        theme::text_muted(),
    );
}

// ── 开关行 / 分段行 ────────────────────────────────────────

// ── 文本 / 数值输入行 ──────────────────────────────────────

fn text_row_impl(ui: &mut Ui, label: &str, hint: &str, value: &mut String, secret: bool) -> bool {
    // hint 是输入框占位文案，调用方传中文常量时需要在这里翻译（label 已走 widgets::text）。
    let hint = crate::i18n::tr_own(hint);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 50.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(rect.left() + 16.0, rect.center().y - 8.0),
        label,
        14.0,
        theme::text_primary(),
    );
    let field = Rect::from_min_max(
        Pos2::new(rect.left() + 132.0, rect.top() + 7.0),
        Pos2::new(rect.right() - 16.0, rect.bottom() - 7.0),
    );
    // 输入框给一层浅底 + 发丝描边 + 内边距：光秃秃的文字行看起来像只读，用户不会去点它。
    ui.painter()
        .rect_filled(field, 8.0, theme::segmented_track());
    ui.painter().rect_stroke(
        field,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let inner = field.shrink2(Vec2::new(8.0, 5.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let mut edit = egui::TextEdit::singleline(value)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::same(0))
        .hint_text(hint)
        .font(FontId::proportional(14.0))
        .desired_width(inner.width());
    if secret {
        edit = edit.password(true);
    }
    child.add(edit).changed()
}

/// 「标签 + 单行输入框」行；返回内容是否变化。
pub fn text_row(ui: &mut Ui, label: &str, hint: &str, value: &mut String) -> bool {
    text_row_impl(ui, label, hint, value, false)
}

/// 密码输入的文本行（代理密码 / API Key）。
pub fn secret_row(ui: &mut Ui, label: &str, hint: &str, value: &mut String) -> bool {
    text_row_impl(ui, label, hint, value, true)
}

/// 滑条交互区高度：满足 Android 触控最小 44pt，垂直中心与 22pt 轨道一致。
const SLIDER_HIT_H: f32 = 44.0;
/// 滑条轨道高度（规格 6～8pt）。
const SLIDER_TRACK_H: f32 = 7.0;
/// 白色玻璃滑块静止半径（直径 22pt，规格 20～24pt）。
const SLIDER_THUMB_R: f32 = 11.0;
/// 滑块圆心到轨道两端的让位：比静止半径多 1pt，hover / pressed 放大也不会越出组件。
const SLIDER_TRAVEL_INSET: f32 = SLIDER_THUMB_R + 1.0;
/// 数值气泡高度、水平内边距、与滑块顶部的间隙、底部小尾巴高度。
const SLIDER_BUBBLE_H: f32 = 26.0;
const SLIDER_BUBBLE_PAD_X: f32 = 10.0;
const SLIDER_BUBBLE_GAP: f32 = 8.0;
const SLIDER_BUBBLE_TAIL_H: f32 = 4.0;
/// 气泡消失时向上移动的距离（出现时从同一偏移落回；只影响气泡，不参与布局）。
const SLIDER_BUBBLE_RISE: f32 = 6.0;
/// 气泡在组件内左右至少留出的边距。
const SLIDER_BUBBLE_EDGE: f32 = 8.0;
/// 动画时长（秒），按规范：Hover 150ms / Pressed 120ms / 气泡出现 180ms / 消失 150ms。
const SLIDER_HOVER_SECS: f32 = 0.15;
const SLIDER_PRESS_SECS: f32 = 0.12;
const SLIDER_BUBBLE_IN_SECS: f32 = 0.18;
const SLIDER_BUBBLE_OUT_SECS: f32 = 0.15;

fn slider_row_impl(
    ui: &mut Ui,
    label: &str,
    desc: Option<&str>,
    suffix: &str,
    value_text: &str,
    add_slider: impl FnOnce(&mut Ui, Rect) -> bool,
) -> bool {
    // 结构：左右 16 / 上下 12 内边距：
    // 标题行（左标签 + 右侧数值框）→ 8pt → 整行滑条 → 4pt + 说明（自动换行）。
    let width = ui.available_width();
    let inner = (width - 32.0).max(80.0);
    let desc_galley = desc.map(|d| {
        ui.painter().layout(
            d.to_owned(),
            FontId::proportional(11.5),
            theme::text_faint(),
            inner,
        )
    });
    let desc_h = desc_galley.as_ref().map(|g| g.size().y).unwrap_or(0.0);
    // 没有说明的滑条不再保留说明行与底部空档：72pt 已能容纳标题、数值和滑条。
    let height = if desc_h > 0.0 {
        82.0 + 4.0 + desc_h
    } else {
        72.0
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let left = rect.left() + 16.0;
    let right = rect.right() - 16.0;

    // 标题行：左标签 + 右侧「数值框 + 单位」。
    widgets::text(
        ui,
        Pos2::new(left, rect.top() + 14.0),
        label,
        14.0,
        theme::text_primary(),
    );
    // EditableNumber：右侧「蓝色数值 + 灰色单位」文字按钮（无底色，hover 才出现浅蓝）。
    let unit_g = if suffix.is_empty() {
        None
    } else {
        Some(ui.painter().layout_no_wrap(
            suffix.to_owned(),
            FontId::proportional(12.0),
            theme::text_faint(),
        ))
    };
    let value_g = ui.painter().layout_no_wrap(
        value_text.to_owned(),
        FontId::proportional(13.5),
        theme::brand(),
    );
    let unit_w = unit_g.as_ref().map(|g| g.size().x + 3.0).unwrap_or(0.0);
    let value_y = rect.top() + 16.0 - value_g.size().y * 0.5;
    ui.painter().galley(
        Pos2::new(right - unit_w - value_g.size().x, value_y),
        value_g,
        theme::brand(),
    );
    if let Some(g) = unit_g {
        ui.painter().galley(
            Pos2::new(right - g.size().x, rect.top() + 18.0 - g.size().y * 0.5),
            g,
            theme::text_faint(),
        );
    }

    // 滑条交互区：44pt 高（Android 触控热区 ≥44pt），垂直中心仍在 rect.top()+49，
    // 与 22pt 轨道的中线一致；变高只扩大可点区域，不改变行高 / 布局。
    let band = Rect::from_min_max(
        Pos2::new(left, rect.top() + 27.0),
        Pos2::new(right, rect.top() + 27.0 + SLIDER_HIT_H),
    );
    // 气泡只允许出现在本行内：上不越过行顶（不遮上一项设置），左右各留 8pt。
    let bubble_bounds = Rect::from_min_max(
        Pos2::new(rect.left() + SLIDER_BUBBLE_EDGE, rect.top() + 0.5),
        Pos2::new(rect.right() - SLIDER_BUBBLE_EDGE, rect.bottom() - 2.0),
    );
    // 子 Ui 必须带 id_salt：new_child 不带 salt 时 scope_id 固定是「父 + child」，
    // 同一页两个滑条行就会拿到**同一个** scope_id —— 滑条自己的 auto id、动画状态和
    // 无障碍节点都会撞（egui 直接在界面上打红字「First/Second use of widget ID」，
    // 后一行滑条点不动、拖不动）。
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("kit_slider_row", label))
            .max_rect(band)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let changed = add_slider(&mut child, bubble_bounds);

    if let (Some(_), Some(g)) = (desc, desc_galley) {
        ui.painter()
            .galley(Pos2::new(left, rect.top() + 64.0), g, theme::text_faint());
    }
    changed
}

/// 离散滑块的合法档位定义。
///
/// - `Uniform(step)`：从 `min` 起每隔 `step` 一档，直到 `max`；末档若不在步进网格上会自动补上 `max`。
/// - `Count(n)`：把 `min..=max` 等分为 `n` 档（含两端；`n` 至少按 2 档处理）。
/// - `Values(&[...])`：显式档位值列表（升序、可不等间距，值应落在 `range` 内）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SliderStops<'a> {
    Uniform(f32),
    Count(usize),
    Values(&'a [f32]),
}

impl SliderStops<'_> {
    /// 档位数量（Uniform 末档不在网格上时会把 `max` 补成一档）。
    fn count(self, min: f32, max: f32) -> usize {
        if !min.is_finite() || !max.is_finite() || !(max > min) {
            return 1;
        }
        match self {
            Self::Uniform(step) => {
                if !step.is_finite() || !(step > 0.0) {
                    return 1;
                }
                let base = ((max - min) / step + 1e-4).floor().max(0.0) as usize;
                let last = min + base as f32 * step;
                base + 1 + usize::from(last < max - 1e-4)
            }
            Self::Count(count) => count.max(1),
            Self::Values(values) => values.len(),
        }
    }

    /// 第 `index` 档的实际数值（越界时夹到 `max`，再夹进范围）。
    fn at(self, min: f32, max: f32, index: usize) -> f32 {
        let count = self.count(min, max);
        if count == 0 {
            return max;
        }
        let index = index.min(count - 1);
        match self {
            Self::Uniform(step) => {
                // 补在末尾的 max 档（如果存在）就是最后一个下标；其余按 min + i*step 直接算，
                // 不做累加，避免浮点误差逐步放大。
                if index + 1 == count && (min + index as f32 * step) > max + 1e-4 {
                    return max;
                }
                (min + index as f32 * step).clamp(min, max)
            }
            Self::Count(n) => {
                let n = n.max(1);
                if n <= 1 {
                    max
                } else if index + 1 == n {
                    max
                } else {
                    min + (max - min) * (index as f32 / (n - 1) as f32)
                }
            }
            Self::Values(values) => values
                .get(index)
                .copied()
                .unwrap_or(max)
                .clamp(min, max),
        }
    }
}

/// 最近档位：返回 (档位下标, 档位值)；等值距优先较低档，范围外先夹进 `[min, max]`。
fn slider_nearest_stop(
    stops: SliderStops<'_>,
    min: f32,
    max: f32,
    raw: f32,
) -> (usize, f32) {
    let count = stops.count(min, max);
    let raw = raw.clamp(min, max);
    if count == 0 {
        return (0, raw);
    }
    if count == 1 {
        return (0, stops.at(min, max, 0));
    }
    match stops {
        SliderStops::Values(values) => {
            let mut best_index = 0usize;
            let mut best_dist = f32::INFINITY;
            for (index, &value) in values.iter().enumerate() {
                let dist = (value.clamp(min, max) - raw).abs();
                // 严格小于：等距时保留先出现的较低档。
                if dist < best_dist - 1e-6 {
                    best_dist = dist;
                    best_index = index;
                }
            }
            (best_index, values[best_index].clamp(min, max))
        }
        _ => {
            let approx = match stops {
                SliderStops::Uniform(step) if step.is_finite() && step > 0.0 => {
                    ((raw - min) / step).round()
                }
                SliderStops::Count(n) => {
                    let n = n.max(1);
                    ((raw - min) / (max - min)).clamp(0.0, 1.0) * (n - 1) as f32
                }
                _ => 0.0,
            };
            let center = (approx.round().max(0.0) as usize).min(count - 1);
            let lo = center.saturating_sub(1);
            let hi = (center + 1).min(count - 1);
            let mut best_index = center;
            let mut best_value = stops.at(min, max, center);
            let mut best_dist = f32::INFINITY;
            for index in lo..=hi {
                let value = stops.at(min, max, index);
                let dist = (value - raw).abs();
                if dist < best_dist - 1e-6 {
                    best_dist = dist;
                    best_index = index;
                    best_value = value;
                }
            }
            (best_index, best_value)
        }
    }
}

/// 从 `current` 所在（最近）的档位移动 `delta` 档，返回 (新档位下标, 新档位值)。
fn slider_step_stop(
    stops: SliderStops<'_>,
    min: f32,
    max: f32,
    current: f32,
    delta: i32,
) -> (usize, f32) {
    let count = stops.count(min, max);
    if count == 0 {
        return (0, current.clamp(min, max));
    }
    if count == 1 {
        return (0, stops.at(min, max, 0));
    }
    let (index, _) = slider_nearest_stop(stops, min, max, current);
    let next = (index as i64 + i64::from(delta)).clamp(0, count as i64 - 1) as usize;
    (next, stops.at(min, max, next))
}

/// 滑条行为配置：连续 / 等步进 / 离散吸附。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderConfig<'a> {
    /// 连续模式的量化步进（每帧吸附）；`None` = 自由连续拖动。离散模式下忽略。
    pub step: Option<f32>,
    /// `Some` 表示离散模式，使用其中的档位定义；`None` 表示连续模式。
    pub stops: Option<SliderStops<'a>>,
    /// 离散模式下松手是否自动吸附到最近档位；`false` 表示只显示刻度、数值保持连续。
    pub snap: bool,
    /// 是否在轨道下方显示档位刻度（仅离散模式生效）。
    pub show_ticks: bool,
}

impl<'a> SliderConfig<'a> {
    /// 自由连续拖动（不吸附、不量化、不显示刻度）。
    pub const fn continuous() -> Self {
        Self {
            step: None,
            stops: None,
            snap: false,
            show_ticks: false,
        }
    }

    /// 兼容旧滑条：连续拖动但每帧按 `step` 量化（如 0..=24 步进 1、96..=320 步进 4）。
    pub const fn stepped(step: f32) -> Self {
        Self {
            step: Some(step),
            stops: None,
            snap: true,
            show_ticks: false,
        }
    }

    /// 离散模式：默认开启自动吸附与刻度显示，可用 `.snap(false)` / `.show_ticks(false)` 关闭。
    pub const fn discrete(stops: SliderStops<'a>) -> Self {
        Self {
            step: None,
            stops: Some(stops),
            snap: true,
            show_ticks: true,
        }
    }

    /// 是否启用松手吸附（仅离散模式有意义）。
    pub const fn snap(mut self, snap: bool) -> Self {
        self.snap = snap;
        self
    }

    /// 是否显示档位刻度（仅离散模式有意义）。
    pub const fn show_ticks(mut self, show: bool) -> Self {
        self.show_ticks = show;
        self
    }
}

/// 0..=100 的 u8 滑条行（音量 / 不透明度 / 温度）。旧 API：连续 + 步进 1。
pub fn slider_row_u8(
    ui: &mut Ui,
    label: &str,
    desc: Option<&str>,
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
    suffix: &str,
) -> bool {
    slider_row_u8_configured(
        ui,
        label,
        desc,
        value,
        range,
        suffix,
        SliderConfig::stepped(1.0),
    )
}

/// 带档位配置的 u8 滑条行：可连续（[`SliderConfig::stepped`]）或离散
/// （[`SliderConfig::discrete`] + [`SliderStops`]）。`range` 与原 API 一样可各自独立配置；
/// 离散档位列表在整型行里应为整数值（最终按 `round` 写入 `u8`）。
pub fn slider_row_u8_configured(
    ui: &mut Ui,
    label: &str,
    desc: Option<&str>,
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
    suffix: &str,
    config: SliderConfig<'_>,
) -> bool {
    let value_text = value.to_string();
    let (min, max) = (*range.start() as f32, *range.end() as f32);
    slider_row_impl(ui, label, desc, suffix, &value_text, move |child, bubble_bounds| {
        let old = *value;
        let mut current = old as f32;
        slider_control(
            child,
            &mut current,
            min..=max,
            config,
            suffix,
            label,
            bubble_bounds,
        );
        let new = current.round().clamp(min, max) as u8;
        if new != old {
            *value = new;
            true
        } else {
            false
        }
    })
}

/// u32 滑条行（缓存上限等，大范围配合 step_by）。旧 API：连续 + 每帧按 `step` 量化。
pub fn slider_row_u32(
    ui: &mut Ui,
    label: &str,
    desc: Option<&str>,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
    step: f64,
    suffix: &str,
) -> bool {
    let step = if step > 0.0 { step as f32 } else { 1.0 };
    slider_row_u32_configured(
        ui,
        label,
        desc,
        value,
        range,
        suffix,
        SliderConfig::stepped(step),
    )
}

/// 带档位配置的 u32 滑条行；离散档位列表在整型行里应为整数值（最终按 `round` 写入 `u32`）。
pub fn slider_row_u32_configured(
    ui: &mut Ui,
    label: &str,
    desc: Option<&str>,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
    suffix: &str,
    config: SliderConfig<'_>,
) -> bool {
    let value_text = value.to_string();
    let (min, max) = (*range.start() as f32, *range.end() as f32);
    slider_row_impl(ui, label, desc, suffix, &value_text, move |child, bubble_bounds| {
        let old = *value;
        let mut current = old as f32;
        slider_control(
            child,
            &mut current,
            min..=max,
            config,
            suffix,
            label,
            bubble_bounds,
        );
        let new = current.round().clamp(min, max) as u32;
        if new != old {
            *value = new;
            true
        } else {
            false
        }
    })
}

/// RGB 通道滑条行：72pt 高，标题行左侧是通道字母（R/G/B），右侧保留可点击编辑的
/// `egui::DragValue` 数值框，下方是与其它设置行共用的 [`slider_control`]。
///
/// 主题页「自定义主题色」的滑条：不改变数值框编辑 / 回调语义，
/// 只把滑条本体换成同一套 Liquid Glass + 气泡 + 44pt 触控热区；72pt 行高也给气泡留出
/// 上下空间，不会像 44pt 内联行那样把气泡压到滑块上。
pub fn slider_row_channel_u8(
    ui: &mut Ui,
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
    channel_label: &str,
) -> bool {
    let min = *range.start();
    let max = *range.end();
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 72.0), Sense::hover());
    let left = rect.left() + 16.0;
    let right = rect.right() - 16.0;
    widgets::text(
        ui,
        Pos2::new(left, rect.top() + 14.0),
        channel_label,
        14.0,
        theme::text_primary(),
    );
    // 标题行右侧：保留旧 Slider 内联数值框的 DragValue 编辑（点击 / 拖动数字）。
    let value_rect = Rect::from_min_max(
        Pos2::new(right - 64.0, rect.top() + 2.0),
        Pos2::new(right, rect.top() + 26.0),
    );
    let mut value_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(value_rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    let drag = value_ui.add(egui::DragValue::new(value).range(min..=max));
    let mut changed = drag.changed();
    // 滑条交互区：44pt 高，中心在 rect.top()+49，与 slider_row_impl 完全一致。
    let band = Rect::from_min_max(
        Pos2::new(left, rect.top() + 27.0),
        Pos2::new(right, rect.top() + 27.0 + SLIDER_HIT_H),
    );
    let bubble_bounds = Rect::from_min_max(
        Pos2::new(rect.left() + SLIDER_BUBBLE_EDGE, rect.top() + 0.5),
        Pos2::new(rect.right() - SLIDER_BUBBLE_EDGE, rect.bottom() - 2.0),
    );
    let old = *value;
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("kit_slider_channel", channel_label))
            .max_rect(band)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let mut current = old as f32;
    slider_control(
        &mut child,
        &mut current,
        min as f32..=max as f32,
        SliderConfig::stepped(1.0),
        "",
        channel_label,
        bubble_bounds,
    );
    let new_value = current.round().clamp(min as f32, max as f32) as u8;
    if new_value != old {
        *value = new_value;
        changed = true;
    }
    changed
}

/// 是否应减少动态效果。
///
/// - egui 全局 `animation_time == 0`（宿主 / 无障碍可这样设置）时直接关闭动画。
/// - Windows 读取系统「动画效果」开关（SPI_GETCLIENTAREAANIMATION，缓存一次）。
/// - 其它平台目前只看 egui 的 `animation_time`；系统级 Reduced Motion 未接入（未验证）。
fn reduced_motion(ctx: &egui::Context) -> bool {
    if ctx.global_style().animation_time <= 0.0 {
        return true;
    }
    #[cfg(windows)]
    {
        use std::sync::OnceLock;
        static SYSTEM_ANIMATIONS: OnceLock<bool> = OnceLock::new();
        let system_animations = *SYSTEM_ANIMATIONS.get_or_init(|| {
            use windows::Win32::UI::WindowsAndMessaging::{
                SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
                SystemParametersInfoW,
            };
            // Win32 BOOL 就是 i32：1 = 开启动画，0 = 已关闭。
            let mut enabled: i32 = 1;
            // SAFETY: pvparam 指向本栈帧上可写的 i32（与 Win32 BOOL 同布局），不跨线程保存。
            let ok = unsafe {
                SystemParametersInfoW(
                    SPI_GETCLIENTAREAANIMATION,
                    0,
                    Some(&mut enabled as *mut i32 as *mut std::ffi::c_void),
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                )
            }
            .is_ok();
            !ok || enabled != 0
        });
        if !system_animations {
            return true;
        }
    }
    false
}

fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// 数值 → 0..1 的轨道进度（范围退化时取 0，不产生 NaN）。
fn slider_ratio(value: f32, min: f32, max: f32) -> f32 {
    if max > min {
        ((value - min) / (max - min)).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// 滑块中心 x：两端各内缩 `SLIDER_TRAVEL_INSET`，放大时也不越出组件。
fn slider_thumb_x(rect: Rect, ratio: f32) -> f32 {
    let left = rect.left() + SLIDER_TRAVEL_INSET;
    let right = rect.right() - SLIDER_TRAVEL_INSET;
    left + (right - left).max(0.0) * ratio.clamp(0.0, 1.0)
}

/// 指针 x → 0..1 进度，与 [`slider_thumb_x`] 互逆。
fn slider_ratio_at_x(rect: Rect, x: f32) -> f32 {
    let left = rect.left() + SLIDER_TRAVEL_INSET;
    let right = rect.right() - SLIDER_TRAVEL_INSET;
    if right > left {
        ((x - left) / (right - left)).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// 按步进吸附并夹在 `[min, max]`；吸附网格以 min 为起点（与 egui Slider 的 step_by 一致）。
fn snap_slider_value(raw: f32, min: f32, max: f32, step: f32) -> f32 {
    let step = if step.is_finite() && step > 0.0 {
        step
    } else {
        1.0
    };
    (min + ((raw - min) / step).round() * step).clamp(min, max)
}

/// 气泡里的「数值 + 单位」：`%` 紧贴数字，`px` / `MB` 等留一个空格（如 14 px、100%）。
fn slider_value_label(value: f32, suffix: &str) -> String {
    let rounded = value.round();
    let number = if (value - rounded).abs() < 0.005 {
        format!("{}", rounded as i64)
    } else {
        format!("{value:.1}")
    };
    if suffix.is_empty() {
        number
    } else if suffix == "%" {
        format!("{number}%")
    } else {
        format!("{number} {suffix}")
    }
}

/// 气泡矩形与底部小尾巴的 x：以滑块中心为锚点，整体夹进 `bounds`（本行 / 视口 / 屏幕）。
fn slider_bubble_geometry(
    thumb_x: f32,
    track_center_y: f32,
    bubble_size: Vec2,
    bounds: Rect,
) -> (Rect, f32) {
    // 锚在静止半径的滑块顶部上方。不要用动画中的半径：松手时滑块缩回会让气泡下沉，
    // 与「淡出时轻微上移」相反。
    let anchor_bottom = track_center_y - SLIDER_THUMB_R - SLIDER_BUBBLE_GAP;
    let x_min = bounds.left();
    let x_max = (bounds.right() - bubble_size.x).max(x_min);
    let x = (thumb_x - bubble_size.x * 0.5).clamp(x_min, x_max);
    let y_min = bounds.top();
    let y_max = (bounds.bottom() - bubble_size.y).max(y_min);
    let y = (anchor_bottom - bubble_size.y).clamp(y_min, y_max);
    let rect = Rect::from_min_size(Pos2::new(x, y), bubble_size);
    let tail_lo = (rect.left() + 9.0).min(rect.center().x);
    let tail_hi = (rect.right() - 9.0).max(rect.center().x);
    let tail_x = thumb_x.clamp(tail_lo, tail_hi);
    (rect, tail_x)
}

/// 键盘 / 无障碍要求的横向步数（正数向右）；同时锁住水平方向键，避免焦点被带走。
fn slider_keyboard_steps(ui: &Ui, response: &egui::Response) -> f32 {
    let mut decrement = 0usize;
    let mut increment = 0usize;
    if response.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            );
        });
        ui.input(|input| {
            decrement += input.num_presses(egui::Key::ArrowLeft);
            increment += input.num_presses(egui::Key::ArrowRight);
        });
    }
    let value_steps = ui.input(|input| {
        use egui::accesskit::Action;
        input.num_accesskit_action_requests(response.id, Action::Increment) as f32
            - input.num_accesskit_action_requests(response.id, Action::Decrement) as f32
    });
    increment as f32 - decrement as f32 + value_steps
}

fn slider_accesskit_set_value(ui: &Ui, id: egui::Id) -> Option<f32> {
    ui.input(|input| {
        use egui::accesskit::{Action, ActionData};
        input
            .accesskit_action_requests(id, Action::SetValue)
            .filter_map(|request| match request.data {
                Some(ActionData::NumericValue(value)) => Some(value as f32),
                _ => None,
            })
            .last()
    })
}

/// 白色玻璃圆片：三角扇按 y 插值「顶部高光 → 底部带色白」，得到细腻的纵向内层渐变。
/// 外缘随后被 1.75pt 主题色描边盖住，因此扇形边缘不需要单独的抗锯齿。
fn paint_slider_thumb_body(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    high: Color32,
    low: Color32,
) {
    const SEGMENTS: usize = 28;
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(SEGMENTS + 2);
    mesh.reserve_triangles(SEGMENTS);
    mesh.colored_vertex(center, theme::blend(high, low, 0.5));
    let rim_radius = (radius - 0.2).max(0.0);
    let inv_h = 1.0 / (2.0 * radius).max(1.0);
    for i in 0..=SEGMENTS {
        let angle = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        let pos = center + Vec2::new(angle.cos(), angle.sin()) * rim_radius;
        let t = ((pos.y - (center.y - radius)) * inv_h).clamp(0.0, 1.0);
        mesh.colored_vertex(pos, theme::blend(high, low, t));
    }
    for i in 0..SEGMENTS {
        mesh.add_triangle(0, i as u32 + 1, i as u32 + 2);
    }
    painter.add(Shape::mesh(mesh));
}

/// 滑块内侧顶部的高光弧（从左上到右上，贴着描边内侧）。
fn paint_slider_thumb_highlight(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    color: Color32,
) {
    const POINTS: usize = 9;
    let mut points = Vec::with_capacity(POINTS + 1);
    let start = std::f32::consts::PI * 1.10;
    let span = std::f32::consts::PI * 0.80;
    let r = (radius - 2.4).max(0.0);
    for i in 0..=POINTS {
        let angle = start + span * (i as f32 / POINTS as f32);
        points.push(center + Vec2::new(angle.cos(), angle.sin()) * r);
    }
    painter.add(Shape::line(points, Stroke::new(1.0, color)));
}

/// 轨道下方的档位刻度：小圆点，选中档用主题蓝放大并提亮。
/// 档位较多时自动抽稀（最多约 `SLIDER_TICK_MAX` 个）、圆点缩小、未选中颜色变淡；
/// 首尾档与当前选中档始终显示。按 `step` 直接迭代，不分配中间集合。
fn paint_slider_ticks(
    painter: &egui::Painter,
    rect: Rect,
    min: f32,
    max: f32,
    stops: SliderStops<'_>,
    selected: Option<usize>,
    dim: impl Fn(Color32) -> Color32,
) {
    const SLIDER_TICK_MAX: usize = 14;
    /// 刻度圆心相对轨道中线的下移量：正好落在静止滑块下缘外侧、说明文字上缘之上。
    const SLIDER_TICK_Y: f32 = 12.5;
    let count = stops.count(min, max);
    if count == 0 {
        return;
    }
    let dense = count > SLIDER_TICK_MAX;
    let stride = if dense {
        (count + SLIDER_TICK_MAX - 1) / SLIDER_TICK_MAX
    } else {
        1
    };
    let y = rect.center().y + SLIDER_TICK_Y;
    let paint_one = |index: usize, is_selected: bool| {
        let x = slider_thumb_x(
            rect,
            slider_ratio(stops.at(min, max, index), min, max),
        );
        let radius = if is_selected {
            if dense {
                1.45
            } else {
                1.7
            }
        } else if dense {
            0.95
        } else {
            1.2
        };
        let color = if is_selected {
            dim(theme::brand())
        } else if dense {
            dim(theme::slider_tick_faint())
        } else {
            dim(theme::slider_tick())
        };
        painter.circle_filled(Pos2::new(x, y), radius, color);
    };
    let mut index = 0usize;
    while index < count {
        if Some(index) != selected {
            paint_one(index, false);
        }
        index += stride;
    }
    if dense && (count - 1) % stride != 0 && selected != Some(count - 1) {
        paint_one(count - 1, false);
    }
    if let Some(index) = selected {
        if index < count {
            paint_one(index, true);
        }
    }
}

/// 离散模式跨帧保存的拖动状态：按住时 thumb 跟手（`raw`），目标档位 `target` 在松手时才提交。
#[derive(Clone, Copy, Default)]
struct SliderDragState {
    held: bool,
    raw: f32,
    target: f32,
    target_index: i32,
}

/// 设置页共享滑块：自绘胶囊轨道 + 玻璃滑块 + 拖动数值气泡 + 可选刻度 / 离散吸附。
///
/// 交互语义对齐 egui::Slider：按住拖动即时跟手、点轨道跳转、左右方向键 / AccessKit 步进；
/// 连续模式（`config.stops == None`），`config.step` 存在时每帧量化；
/// 离散模式（`config.stops == Some`）按住时 thumb 跟随指针、气泡 / 刻度显示最近目标档位，
/// 松手才把 `value` 提交为严格等于档位的最终值（`snap == false` 时不吸附，只显示刻度）。
/// 禁用态由 `ui.is_enabled()` 判定（`add_enabled_ui(false, …)` 内自动变淡、不响应、不出气泡）。
fn slider_control(
    ui: &mut Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    config: SliderConfig<'_>,
    suffix: &str,
    a11y_label: &str,
    bubble_bounds: Rect,
) -> bool {
    let min = *range.start();
    let max = *range.end();
    let enabled = ui.is_enabled();
    let width = ui.available_width().max(1.0);
    // click_and_drag：既保持按住即跟手（is_pointer_button_down_on），又能识别只跨一帧的快速点按
    // （Sense::drag 单独用时，一帧内按下的 tap 在松手帧拿不到 interact_pointer_pos）。
    let mut response =
        ui.allocate_response(Vec2::new(width, SLIDER_HIT_H), Sense::click_and_drag());
    let rect = response.rect;
    let old_value = *value;
    let discrete = config.stops;
    let snap = discrete.is_some() && config.snap;
    // 兼容旧连续滑条：有 step 时每帧量化；step 为 None 时才是完全自由的连续拖动。
    let legacy_step = match (discrete, config.step) {
        (None, Some(step)) if step.is_finite() && step > 0.0 => Some(step),
        _ => None,
    };

    let state_id = response.id.with("slider_drag_state");
    let mut state = ui
        .ctx()
        .data(|d| d.get_temp::<SliderDragState>(state_id))
        .unwrap_or_default();
    let pressed = enabled && response.is_pointer_button_down_on();
    let pointer_pos = if enabled {
        response.interact_pointer_pos()
    } else {
        None
    };
    if pressed || pointer_pos.is_some() {
        // 鼠标 / 触控按下时也把键盘焦点收过来：随后按左右方向键可直接逐档调整，
        // 不用先 Tab 到滑块（旧 Slider 只有 Tab 焦点路径）。快速点按在松手帧收焦点。
        response.request_focus();
    }
    let mut pulse_trigger = false;
    let mut pointer_engaged = false;

    if enabled {
        match discrete {
            Some(stops) => {
                // 按住 / 拖动：thumb 跟手（raw），目标档位写进状态；此时不提交 value。
                if pressed && pointer_pos.is_some() {
                    pointer_engaged = true;
                    if let Some(pointer) = pointer_pos {
                        let raw = (min
                            + (max - min) * slider_ratio_at_x(rect, pointer.x))
                            .clamp(min, max);
                        let (index, target) = if snap {
                            slider_nearest_stop(stops, min, max, raw)
                        } else {
                            let (nearest, _) = slider_nearest_stop(stops, min, max, raw);
                            (nearest, raw)
                        };
                        if state.held && state.target_index != index as i32 {
                            // 越过档位时给一点轻微的定位反馈（不影响 thumb 跟手）。
                            pulse_trigger = true;
                        }
                        state.held = true;
                        state.raw = raw;
                        state.target = target;
                        state.target_index = index as i32;
                    }
                } else if let Some(pointer) = pointer_pos {
                    // 松手 / 一帧快速点按：用指针的最终位置直接提交目标档位，避免丢点击。
                    pointer_engaged = true;
                    let raw = (min + (max - min) * slider_ratio_at_x(rect, pointer.x))
                        .clamp(min, max);
                    let (index, target) = if snap {
                        slider_nearest_stop(stops, min, max, raw)
                    } else {
                        let (nearest, _) = slider_nearest_stop(stops, min, max, raw);
                        (nearest, raw)
                    };
                    *value = target;
                    state.held = false;
                    state.raw = raw;
                    state.target = target;
                    state.target_index = index as i32;
                    pulse_trigger = true;
                } else if state.held {
                    // 松手：提交目标档位（或 snap=false 下的最后原始值），thumb / 气泡落到该值。
                    *value = state.target;
                    state.held = false;
                    pulse_trigger = true;
                }

                // 键盘 / 无障碍：逐档移动（即使 snap=false 也落在档位上）；拖动中不让方向键抢状态。
                let rail_steps = slider_keyboard_steps(ui, &response);
                if rail_steps != 0.0 && !pressed && !pointer_engaged && !state.held {
                    let delta = rail_steps.round() as i32;
                    let (index, next) = slider_step_stop(stops, min, max, *value, delta);
                    *value = next;
                    state.target = next;
                    state.target_index = index as i32;
                    pulse_trigger = true;
                }
                if let Some(requested) = slider_accesskit_set_value(ui, response.id) {
                    let (index, next) = if snap {
                        slider_nearest_stop(stops, min, max, requested)
                    } else {
                        let (nearest, _) = slider_nearest_stop(stops, min, max, requested);
                        (nearest, requested.clamp(min, max))
                    };
                    *value = next;
                    state.target = next;
                    state.target_index = index as i32;
                    pulse_trigger = true;
                }

                // 静止时把外部传入的越界 / 非档位值归一（拖动中不写 value）。
                if !pressed && !pointer_engaged && !state.held {
                    *value = if snap {
                        slider_nearest_stop(stops, min, max, *value).1
                    } else {
                        (*value).clamp(min, max)
                    };
                    let (index, _) = slider_nearest_stop(stops, min, max, *value);
                    state.target_index = index as i32;
                    state.target = *value;
                }
            }
            None => {
                // 连续模式：指针 / 键盘改完立即量化，保留 egui::Slider 的即时回调语义。
                if let Some(pointer) = response.interact_pointer_pos() {
                    let raw = min + (max - min) * slider_ratio_at_x(rect, pointer.x);
                    *value = match legacy_step {
                        Some(step) => snap_slider_value(raw, min, max, step),
                        None => raw.clamp(min, max),
                    };
                }
                let rail_steps = slider_keyboard_steps(ui, &response);
                if rail_steps != 0.0 {
                    *value = match legacy_step {
                        Some(step) => {
                            snap_slider_value(*value + rail_steps * step, min, max, step)
                        }
                        None => {
                            (*value + rail_steps * (max - min) / 100.0).clamp(min, max)
                        }
                    };
                }
                if let Some(requested) = slider_accesskit_set_value(ui, response.id) {
                    *value = match legacy_step {
                        Some(step) => snap_slider_value(requested, min, max, step),
                        None => requested.clamp(min, max),
                    };
                }
                // 与 egui::Slider 默认 clamping(Always) 一致：越界旧值也会被收回范围。
                *value = match legacy_step {
                    Some(step) => snap_slider_value(*value, min, max, step),
                    None => (*value).clamp(min, max),
                };
            }
        }
    } else {
        // 禁用态：不响应，只把值保持在合法范围（与旧 Slider 的 clamping 行为一致）。
        if let Some(stops) = discrete {
            *value = if snap {
                slider_nearest_stop(stops, min, max, *value).1
            } else {
                (*value).clamp(min, max)
            };
        } else if let Some(step) = legacy_step {
            *value = snap_slider_value(*value, min, max, step);
        } else {
            *value = (*value).clamp(min, max);
        }
        state.held = false;
    }

    if discrete.is_some() {
        ui.ctx().data_mut(|d| d.insert_temp(state_id, state));
    }

    let changed = (*value - old_value).abs() > 1e-4;
    if changed {
        response.mark_changed();
    }

    let hovered = enabled && response.hovered();
    if enabled && (hovered || pressed) {
        ui.ctx().set_cursor_icon(if pressed {
            CursorIcon::Grabbing
        } else {
            CursorIcon::Grab
        });
    }

    let reduced = reduced_motion(ui.ctx());
    let hover_time = if reduced { 0.0 } else { SLIDER_HOVER_SECS };
    let press_time = if reduced { 0.0 } else { SLIDER_PRESS_SECS };
    let hover_t = ease_out_cubic(ui.ctx().animate_bool_with_time(
        response.id.with("slider_hover"),
        hovered,
        hover_time,
    ));
    let press_t = ease_out_cubic(ui.ctx().animate_bool_with_time(
        response.id.with("slider_pressed"),
        pressed,
        press_time,
    ));
    // 颜色过渡同时吃 hover / pressed 的缓动（Hover 150ms、Pressed 120ms）。
    let emphasis = (hover_t * 0.45 + press_t * 0.55).clamp(0.0, 1.0);
    let bubble_time = if reduced {
        0.0
    } else if pressed {
        SLIDER_BUBBLE_IN_SECS
    } else {
        SLIDER_BUBBLE_OUT_SECS
    };
    let bubble_t = ease_out_cubic(ui.ctx().animate_bool_with_time(
        response.id.with("slider_bubble"),
        pressed,
        bubble_time,
    ));

    // 吸附 / 换档的轻微定位反馈：脉冲从 1 衰减到 0（约 180ms），只缩放 thumb，不延迟跟手。
    let pulse = if reduced || discrete.is_none() {
        0.0
    } else {
        let pulse_id = response.id.with("slider_snap_pulse");
        if pulse_trigger {
            // 先把当前值置 1，再以 0 为目标启动 180ms 衰减（同一帧即可看到脉冲起点）。
            let _ = ui.ctx().animate_value_with_time(pulse_id, 1.0, 0.0);
        }
        ui.ctx().animate_value_with_time(pulse_id, 0.0, 0.18)
    };

    // 拖动时 thumb 跟随指针（raw），显示值 / 气泡文字 / 高亮刻度用最近的目标档位；松手后两者都用最终值。
    let (paint_value, target_value) = if pressed && discrete.is_some() {
        (state.raw, if snap { state.target } else { state.raw })
    } else {
        (*value, *value)
    };
    let selected_tick = discrete.map(|stops| slider_nearest_stop(stops, min, max, target_value).0);

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let center_y = rect.center().y;
        let track_rect = Rect::from_center_size(
            Pos2::new(rect.center().x, center_y),
            Vec2::new(rect.width(), SLIDER_TRACK_H),
        );
        let track_radius = CornerRadius::same(4);
        let dim = |color: Color32| -> Color32 {
            if enabled {
                color
            } else {
                theme::blend(color, theme::card_bg(), 0.62)
            }
        };
        let track_rest = dim(theme::slider_track());
        let track_hover = dim(theme::slider_track_hover());
        painter.rect_filled(track_rect, track_radius, theme::blend(track_rest, track_hover, hover_t));

        let ratio = slider_ratio(paint_value, min, max);
        let thumb_x = slider_thumb_x(rect, ratio);
        let scale = 1.0 + 0.06 * hover_t + 0.06 * press_t + 0.05 * pulse;
        let radius = SLIDER_THUMB_R * scale;
        let center = Pos2::new(thumb_x, center_y);

        // 激活轨道：从轨道左端到滑块右缘（最大值覆盖整条轨道），胶囊圆角。
        let fill_right = (thumb_x + SLIDER_THUMB_R).clamp(track_rect.left(), track_rect.right());
        let fill_rect = Rect::from_min_max(track_rect.min, Pos2::new(fill_right, track_rect.bottom()));
        if fill_rect.width() > 0.5 {
            let fill_color = dim(theme::slider_fill(emphasis));
            painter.rect_filled(fill_rect, track_radius, fill_color);
            // 顶部 1pt 玻璃高光：两端让出圆角半径，避免压出轨道轮廓。
            let inset = track_radius.nw as f32;
            if enabled && fill_rect.width() > inset * 2.0 + 1.0 {
                let gloss = Rect::from_min_max(
                    Pos2::new(fill_rect.left() + inset, fill_rect.top() + 1.0),
                    Pos2::new(fill_rect.right() - inset, fill_rect.top() + 2.2),
                );
                painter.rect_filled(gloss, 1.0, theme::slider_gloss(emphasis));
            }
        }

        // 档位刻度（可选）：画在轨道下方、thumb 之前；选中档用主题色突出。禁用态不画刻度。
        if let Some(stops) = discrete {
            if config.show_ticks && enabled {
                paint_slider_ticks(painter, rect, min, max, stops, selected_tick, dim);
            }
        }

        // 滑块：主题色光晕 → 柔和投影 → 白玻璃圆片 → 主题色描边 → 顶部高光弧。
        if enabled {
            if emphasis > 0.01 || pulse > 0.01 {
                let glow_radius = radius + 2.0 + 3.5 * emphasis + 2.0 * pulse;
                painter.circle_filled(
                    center + Vec2::new(0.0, 1.0),
                    glow_radius,
                    theme::slider_thumb_glow(emphasis.max(pulse * 0.8)),
                );
            }
            let shadow_radius = radius + 1.0;
            let shadow_rect = Rect::from_center_size(center, Vec2::splat(shadow_radius * 2.0));
            painter.add(
                theme::slider_thumb_shadow(emphasis.max(pulse * 0.6)).as_shape(
                    shadow_rect,
                    CornerRadius::same(shadow_radius.ceil() as u8),
                ),
            );
        }
        let thumb_high = dim(theme::slider_thumb_high());
        let thumb_low = dim(theme::slider_thumb_low());
        paint_slider_thumb_body(painter, center, radius, thumb_high, thumb_low);
        painter.circle_stroke(
            center,
            radius,
            Stroke::new(1.75, dim(theme::slider_thumb_border())),
        );
        if enabled {
            paint_slider_thumb_highlight(painter, center, radius, theme::slider_thumb_highlight());
        }

        // 数值气泡：只在按下 / 拖动时出现，水平位置跟随滑块实际中心；
        // 文字用目标档位，松手后（淡出期间）用最终提交值。
        if bubble_t > 0.001 {
            let label = slider_value_label(target_value, suffix);
            let galley =
                painter.layout_no_wrap(label, FontId::proportional(13.0), theme::brand());
            let bubble_size = Vec2::new(
                (galley.size().x + SLIDER_BUBBLE_PAD_X * 2.0).max(36.0),
                SLIDER_BUBBLE_H,
            );
            let mut allowed = bubble_bounds
                .intersect(ui.clip_rect())
                .intersect(ui.ctx().content_rect());
            // 极窄视口下至少给气泡一个完整宽度，避免矩形反转 / clamp panic。
            if allowed.width() < bubble_size.x {
                let cx = allowed.center().x;
                allowed = Rect::from_min_max(
                    Pos2::new(cx - bubble_size.x * 0.5, allowed.top()),
                    Pos2::new(cx + bubble_size.x * 0.5, allowed.bottom()),
                );
            }
            if allowed.height() >= bubble_size.y {
                let (bubble_rect, tail_x) =
                    slider_bubble_geometry(thumb_x, center_y, bubble_size, allowed);
                // 消失时向上轻移，但不越过本行 / 视口的允许边界。
                let rise = ((1.0 - bubble_t) * SLIDER_BUBBLE_RISE)
                    .min((bubble_rect.top() - allowed.top()).max(0.0));
                let bubble_rect = bubble_rect.translate(Vec2::new(0.0, -rise));
                let mut p = painter.clone();
                p.multiply_opacity(bubble_t);
                let radius = CornerRadius::same((SLIDER_BUBBLE_H * 0.5) as u8);
                p.add(theme::slider_bubble_shadow().as_shape(bubble_rect, radius));
                p.rect_filled(bubble_rect, radius, theme::slider_bubble_bg());
                p.rect_stroke(
                    bubble_rect,
                    radius,
                    Stroke::new(1.0, theme::slider_bubble_border()),
                    StrokeKind::Inside,
                );
                // 底部小尾巴：同色填充盖住气泡底边的那一小段描边，两侧再补细线。
                let base_y = bubble_rect.bottom() - 0.5;
                let tip = Pos2::new(tail_x, bubble_rect.bottom() + SLIDER_BUBBLE_TAIL_H);
                let left = Pos2::new(tail_x - 4.5, base_y);
                let right = Pos2::new(tail_x + 4.5, base_y);
                p.add(egui::Shape::convex_polygon(
                    vec![left, tip, right],
                    theme::slider_bubble_bg(),
                    Stroke::NONE,
                ));
                let border = Stroke::new(1.0, theme::slider_bubble_border());
                p.line_segment([left, tip], border);
                p.line_segment([tip, right], border);
                p.galley(
                    Pos2::new(
                        bubble_rect.center().x - galley.size().x * 0.5,
                        bubble_rect.center().y - galley.size().y * 0.5,
                    ),
                    galley,
                    theme::brand(),
                );
            }
        }
    }

    // 无障碍：读出当前提交值；离散模式的方向键 / 增减按“档”移动。
    let (can_decrement, can_increment) = if let Some(stops) = discrete {
        let count = stops.count(min, max);
        let (index, _) = slider_nearest_stop(stops, min, max, *value);
        (index > 0, index + 1 < count)
    } else {
        (*value > min + 1e-5, *value < max - 1e-5)
    };
    let a11y_step = match (discrete, legacy_step) {
        (Some(stops), _) => {
            let count = stops.count(min, max);
            if count > 1 {
                Some((stops.at(min, max, 1) - stops.at(min, max, 0)).abs())
            } else {
                None
            }
        }
        (None, step) => step,
    };
    response.widget_info(|| egui::WidgetInfo::slider(enabled, *value as f64, a11y_label));
    ui.ctx().accesskit_node_builder(response.id, |builder| {
        use egui::accesskit::Action;
        builder.set_min_numeric_value(min as f64);
        builder.set_max_numeric_value(max as f64);
        if let Some(step) = a11y_step {
            builder.set_numeric_value_step(step as f64);
        }
        if enabled {
            builder.add_action(Action::SetValue);
            if can_increment {
                builder.add_action(Action::Increment);
            }
            if can_decrement {
                builder.add_action(Action::Decrement);
            }
        }
    });

    changed
}

pub fn button(ui: &mut Ui, label: &str, primary: bool) -> bool {
    button_enabled(ui, label, primary, true)
}

/// [button] 的禁用态版本：不可用时同样占位（底栏按钮不跳位），半透明且不响应点击。
///
/// 弹窗底栏的主按钮经常要按「有没有选中项 / 有没有改动」收敛（例如机器人添加器的
/// Add：没选对话就不该能点）。看得见却点不动的按钮比灰掉的更糟，所以禁用态必须
/// 从视觉上区分开（V2：按钮做它名字说的事）。
pub fn button_enabled(ui: &mut Ui, label: &str, primary: bool, enabled: bool) -> bool {
    button_impl(ui, label, primary, enabled, false)
}

/// 危险操作按钮（移除贴纸包等）：实心错误色底 + 白字，几何与 [button] 一致。
pub fn button_danger(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    button_impl(ui, label, true, enabled, true)
}

fn button_impl(
    ui: &mut Ui,
    label: &str,
    primary: bool,
    enabled: bool,
    danger: bool,
) -> bool {
    // 按钮文案统一走 tr_own：调用方传中文原文时按 zh-to-key / 语言包自动翻译
    // （见 AGENTS §7.1）。本地化后再量宽，否则英文按钮会被中文宽度撑开。
    let label = crate::i18n::tr_own(label);
    let g =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(13.5), Color32::WHITE);
    let w = (g.size().x + 40.0).max(96.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 38.0), sense);
    let alpha = if enabled { 1.0 } else { 0.45 };
    // 禁用态不参与 hover 高亮：看得见却点不动的按钮不该给出"可点"的反馈。
    let hovered = enabled && resp.hovered();
    let fill = if danger {
        let base = theme::error();
        if hovered {
            theme::blend(base, Color32::WHITE, 0.15)
        } else {
            base
        }
    } else if primary {
        if hovered {
            theme::blend(theme::brand(), Color32::WHITE, 0.15)
        } else {
            theme::brand()
        }
    } else if resp.hovered() {
        theme::list_hover()
    } else {
        theme::segmented_track()
    };
    ui.painter()
        .rect_filled(rect, 10.0, fill.gamma_multiply(alpha));
    if !primary {
        ui.painter().rect_stroke(
            rect,
            10.0,
            Stroke::new(1.0, theme::divider()),
            StrokeKind::Inside,
        );
    }
    let color = if primary {
        theme::on_brand()
    } else {
        theme::text_primary()
    }
    .gamma_multiply(alpha);
    let g = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(13.5), color);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        color,
    );
    enabled && resp.clicked()
}

/// 小圆角标签（当前设备 / 已连接 / 未验证）。返回占用矩形。
pub fn tag(ui: &Ui, pos: Pos2, text: &str, bg: Color32, fg: Color32) -> Rect {
    let text = crate::i18n::tr_own(text);
    let g = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(10.5), fg);
    let w = g.size().x + 12.0;
    let h = 18.0;
    let rect = Rect::from_min_size(pos, Vec2::new(w, h));
    ui.painter().rect_filled(rect, 9.0, bg);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        fg,
    );
    rect
}

/// 空态（行内版本：图标 + 一句说明，不占满整页）。
pub fn empty_hint(ui: &mut Ui, icon: Icon, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(
            Pos2::new(rect.left() + 24.0, rect.center().y),
            Vec2::splat(20.0),
        ),
        theme::text_faint(),
    );
    widgets::text(
        ui,
        Pos2::new(rect.left() + 44.0, rect.center().y - 8.0),
        text,
        13.0,
        theme::text_muted(),
    );
}

// ── 只读键值行 / 多行输入 / 小按钮 ─────────────────────────

/// [small_button] 的实际宽度（含左右内边距与最小宽度下限）。
///
/// 调用方需要在一行里给按钮预留精确空间时用它量，不要写死数字：中文「移除」与英文
/// "Remove" 宽度差一截，写死会让行右侧挤出边界或留出空洞。
pub fn small_button_width(label: &str) -> f32 {
    // 与 small_button 用的是同一字号；这里不需要 painter，按字体度量估算即可。
    let approx = label.chars().count() as f32 * 12.5 * 0.62;
    (approx + 22.0).max(56.0)
}

pub fn small_button(ui: &mut Ui, label: &str, primary: bool) -> bool {
    let label = crate::i18n::tr_own(label);
    let g =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), Color32::WHITE);
    let w = small_button_width(&label).max(g.size().x + 22.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::click());
    let fill = if primary {
        if resp.hovered() {
            theme::blend(theme::brand(), Color32::WHITE, 0.15)
        } else {
            theme::brand()
        }
    } else if resp.hovered() {
        theme::list_hover()
    } else {
        theme::segmented_track()
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    if !primary {
        ui.painter().rect_stroke(
            rect,
            8.0,
            Stroke::new(1.0, theme::divider()),
            StrokeKind::Inside,
        );
    }
    let color = if primary {
        theme::on_brand()
    } else {
        theme::text_primary()
    };
    let g = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), color);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        color,
    );
    resp.clicked()
}
// ── 选项栏 / 分段控件（统一走钱包「交易记录 / 收藏品」的品牌实心胶囊样式）──

/// 分段选项栏（品牌实心胶囊）：外层浅底胶囊 + 1px 描边，选中项品牌实心、白字。
pub fn segment_bar(
    ui: &mut Ui,
    id: &str,
    labels: &[&str],
    selected: &mut usize,
    width: f32,
    height: f32,
) -> bool {
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let bar = Rect::from_center_size(
        row.center(),
        Vec2::new(width.min(row.width()).max(80.0), height),
    );
    ui.painter()
        .rect_filled(bar, height * 0.5, theme::glass_surface());
    ui.painter().rect_stroke(
        bar,
        height * 0.5,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let inner = bar.shrink(4.0);
    let n = labels.len().max(1) as f32;
    let seg_w = inner.width() / n;
    let mut changed = false;
    for (i, label) in labels.iter().enumerate() {
        let cell = Rect::from_min_size(
            Pos2::new(inner.left() + i as f32 * seg_w, inner.top()),
            Vec2::new(seg_w, inner.height()),
        );
        let resp = ui.interact(cell, ui.scope_id().with((id, "seg", i)), Sense::click());
        let on = i == *selected;
        if on {
            ui.painter()
                .rect_filled(cell, inner.height() * 0.5, theme::brand());
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(cell, inner.height() * 0.5, theme::list_hover());
        }
        let color = if on {
            theme::on_brand()
        } else {
            theme::text_muted()
        };
        let label = crate::i18n::tr_own(label);
        let g = ui
            .painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(14.0), color);
        ui.painter().galley(
            Pos2::new(
                cell.center().x - g.size().x * 0.5,
                cell.center().y - g.size().y * 0.5,
            ),
            g,
            color,
        );
        if resp.clicked() && !on {
            *selected = i;
            changed = true;
        }
    }
    changed
}

/// 紧凑分段控件（主题模式等表单内选项）：自动宽度、34pt 高，品牌实心选中。
pub fn segment_compact(ui: &mut Ui, id: &str, labels: &[&str], selected: &mut usize) -> bool {
    let width = ui.available_width().min(360.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, 10.0, theme::segmented_track());
    ui.painter().rect_stroke(
        rect,
        10.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let n = labels.len().max(1) as f32;
    let seg_w = (rect.width() - 4.0) / n;
    let mut changed = false;
    for (i, label) in labels.iter().enumerate() {
        let seg = Rect::from_min_size(
            Pos2::new(rect.left() + 2.0 + seg_w * i as f32, rect.top() + 2.0),
            Vec2::new(seg_w, rect.height() - 4.0),
        );
        let resp = ui.interact(seg, ui.scope_id().with((id, "segc", i)), Sense::click());
        let on = i == *selected;
        if on {
            ui.painter().rect_filled(seg, 8.0, theme::brand());
        } else if resp.hovered() {
            ui.painter().rect_filled(seg, 8.0, theme::list_hover());
        }
        let color = if on {
            theme::on_brand()
        } else {
            theme::text_muted()
        };
        let label = crate::i18n::tr_own(label);
        let g = ui
            .painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), color);
        ui.painter().galley(
            Pos2::new(
                seg.center().x - g.size().x * 0.5,
                seg.center().y - g.size().y * 0.5,
            ),
            g,
            color,
        );
        if resp.clicked() && !on {
            *selected = i;
            changed = true;
        }
    }
    changed
}

// ── 下拉菜单（SelectMenu：白底/描边 + 线性 ChevronDown + 浮层面板）──

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SelectStyle {
    /// 白底 + 1px 描边（翻译页等表单）
    Outline,
    /// 灰底无描边（原生 select，开发者页/Toast 位置）
    Gray,
}

fn clipped_text(ui: &Ui, pos: Pos2, text: &str, size: f32, color: Color32, max_w: f32) {
    let text = crate::i18n::tr_own(text);
    let g = ui
        .painter()
        .layout(text.to_owned(), FontId::proportional(size), color, max_w);
    ui.painter().galley(pos, g, color);
}

fn select_option_row(ui: &mut Ui, label: &str, enabled: bool, selected: bool) -> bool {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(width, 28.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if selected {
        ui.painter().rect_filled(rect, 8.0, theme::brand_soft());
    } else if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, theme::list_hover());
    }
    let color = if !enabled {
        theme::text_faint()
    } else if selected {
        theme::brand()
    } else {
        theme::text_primary()
    };
    widgets::text(
        ui,
        Pos2::new(rect.left() + 10.0, rect.center().y - 9.0),
        label,
        13.0,
        color,
    );
    if selected {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(
                Pos2::new(rect.right() - 14.0, rect.center().y),
                Vec2::splat(13.0),
            ),
            theme::brand(),
        );
    }
    enabled && resp.clicked()
}

/// 下拉选择框。options = (label, enabled)；current = 当前下标。返回用户新选的下标。
pub fn select(
    ui: &mut Ui,
    id: &str,
    width: f32,
    options: &[(&str, bool)],
    current: Option<usize>,
    style: SelectStyle,
) -> Option<usize> {
    let selected = current
        .filter(|i| *i < options.len())
        .map(|i| crate::i18n::tr_own(options[i].0))
        .unwrap_or_else(|| "—".to_string());
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
    let popup_id = egui::Id::unique(("kit_select_popup", id));
    let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    let radius = 8.0;
    let fill = match style {
        SelectStyle::Outline => theme::card_bg(),
        SelectStyle::Gray => theme::segmented_track(),
    };
    ui.painter().rect_filled(rect, radius, fill);
    if style == SelectStyle::Outline {
        let stroke = if open {
            theme::brand()
        } else if resp.hovered() {
            theme::blend(theme::divider(), theme::brand(), 0.35)
        } else {
            theme::divider()
        };
        ui.painter()
            .rect_stroke(rect, radius, Stroke::new(1.0, stroke), StrokeKind::Inside);
    }
    clipped_text(
        ui,
        Pos2::new(rect.left() + 10.0, rect.center().y - 8.0),
        &selected,
        13.0,
        if current.is_some() {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
        (rect.width() - 42.0).max(20.0),
    );
    icons::paint(
        ui,
        Icon::ChevronDown,
        Rect::from_center_size(
            Pos2::new(rect.right() - 15.0, rect.center().y),
            Vec2::splat(14.0),
        ),
        theme::text_faint(),
    );
    let mut picked = None;
    let panel_w = width.max(168.0);
    egui::Popup::menu(&resp)
        .id(popup_id)
        .frame(
            egui::Frame::new()
                .fill(theme::card_bg())
                .stroke(Stroke::new(1.0, theme::divider()))
                .corner_radius(12)
                .shadow(theme::glass_shadow())
                .inner_margin(egui::Margin::same(4)),
        )
        .width(panel_w)
        .gap(4.0)
        .show(|ui| {
            ui.set_width(panel_w - 8.0);
            for (i, (label, enabled)) in options.iter().enumerate() {
                if select_option_row(ui, label, *enabled, current == Some(i)) {
                    picked = Some(i);
                }
            }
        });
    picked
}

/// 白底描边下拉（翻译页等）。返回新选择。
pub fn select_outline(
    ui: &mut Ui,
    id: &str,
    width: f32,
    options: &[(&str, bool)],
    current: Option<usize>,
) -> Option<usize> {
    select(ui, id, width, options, current, SelectStyle::Outline)
}

/// 灰底原生 select 外观下拉（开发者页）。返回新选择。
pub fn select_gray(
    ui: &mut Ui,
    id: &str,
    width: f32,
    options: &[(&str, bool)],
    current: Option<usize>,
) -> Option<usize> {
    select(ui, id, width, options, current, SelectStyle::Gray)
}

/// 卡片内一行「标题 + 说明 + 右侧下拉」。返回新选择。
pub fn select_row(
    ui: &mut Ui,
    id: &str,
    title: &str,
    desc: &str,
    options: &[(&str, bool)],
    current: usize,
    combo_w: f32,
) -> Option<usize> {
    let desc = crate::i18n::tr_own(desc);
    let full = ui.available_width();
    let text_max = (full - combo_w - 16.0).max(120.0);
    let dg = ui.painter().layout(
        desc.to_owned(),
        FontId::proportional(12.0),
        theme::text_faint(),
        text_max,
    );
    let text_h = 20.0 + 2.0 + dg.size().y;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(full, text_h.max(30.0)), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(rect.left(), rect.top()),
        title,
        14.0,
        theme::text_primary(),
    );
    ui.painter().galley(
        Pos2::new(rect.left(), rect.top() + 22.0),
        dg,
        theme::text_faint(),
    );
    if options.is_empty() {
        return None;
    }
    let combo_rect = Rect::from_center_size(
        Pos2::new(rect.right() - combo_w * 0.5, rect.center().y),
        Vec2::new(combo_w, 30.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(combo_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    select_outline(&mut child, id, combo_w, options, Some(current))
}

// ── 数字输入（input[type=number]：灰底圆角，可拖拽/输入）──

pub fn number_field(ui: &mut Ui, value: &mut u32, width: f32, step: f64) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, 8.0, theme::segmented_track());
    let inner = rect.shrink2(Vec2::new(10.0, 8.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child
        .add(
            egui::DragValue::new(value)
                .speed(step)
                .range(0..=120_000_u32),
        )
        .changed()
}

// ── 开关卡片（p-4 rounded-xl：标题 + 说明 + 右侧 iOS 开关）──

fn switch_off_track() -> Color32 {
    theme::blend(theme::text_faint(), theme::card_bg(), 0.78)
}

pub fn paint_switch(ui: &Ui, rect: Rect, on: bool, opacity: f32) {
    let alpha = (255.0 * opacity.clamp(0.0, 1.0)) as u8;
    let track = if on {
        theme::brand()
    } else {
        switch_off_track()
    };
    let track = Color32::from_rgba_unmultiplied(track.r(), track.g(), track.b(), alpha);
    ui.painter().rect_filled(rect, rect.height() * 0.5, track);
    let r = (rect.height() * 0.5 - 2.0).max(4.0);
    let cx = if on {
        rect.right() - rect.height() * 0.5
    } else {
        rect.left() + rect.height() * 0.5
    };
    ui.painter().circle_filled(
        Pos2::new(cx, rect.center().y),
        r,
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, alpha),
    );
}

fn paint_selectable_card_bg(ui: &Ui, rect: Rect, selected: bool, hovered: bool) {
    let fill = if selected {
        theme::brand_soft()
    } else if hovered {
        theme::list_hover()
    } else {
        let c = theme::card_bg();
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 0xb3)
    };
    ui.painter().rect_filled(rect, 12.0, fill);
    let stroke = if selected {
        Stroke::new(1.0, theme::brand())
    } else {
        Stroke::new(1.0, theme::divider())
    };
    ui.painter()
        .rect_stroke(rect, 12.0, stroke, StrokeKind::Inside);
}

/// 开关卡片（p-4 rounded-xl：标题 + 说明在左，开关在右）。返回是否切换。
pub fn switch_card(ui: &mut Ui, title: &str, desc: &str, value: &mut bool, size: Vec2) -> bool {
    let title = crate::i18n::tr_own(title);
    let desc = crate::i18n::tr_own(desc);
    let width = ui.available_width();
    let text_max = (width - 32.0 - size.x - 16.0).max(80.0);
    let tg = widgets::wrap_galley_raw(ui, &title, 14.0, theme::text_primary(), text_max);
    let dg = widgets::wrap_galley_raw(ui, &desc, 12.0, theme::text_faint(), text_max);
    let text_h = tg.size().y + 2.0 + dg.size().y;
    let content_h = text_h.max(size.y);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, content_h + 32.0), Sense::click());
    paint_selectable_card_bg(ui, rect, false, resp.hovered());
    let top = rect.center().y - text_h * 0.5;
    widgets::paint_wrapped(
        ui,
        Pos2::new(rect.left() + 16.0, top),
        &tg,
        theme::text_primary(),
    );
    widgets::paint_wrapped(
        ui,
        Pos2::new(rect.left() + 16.0, top + tg.size().y + 2.0),
        &dg,
        theme::text_faint(),
    );
    let sw = Rect::from_center_size(
        Pos2::new(rect.right() - 16.0 - size.x * 0.5, rect.center().y),
        size,
    );
    paint_switch(ui, sw, *value, 1.0);
    if resp.clicked() {
        *value = !*value;
        true
    } else {
        false
    }
}

/// 只读开关卡片（opacity-50、不可点）。
pub fn switch_card_readonly(ui: &mut Ui, title: &str, desc: &str, value: bool, size: Vec2) {
    let title = crate::i18n::tr_own(title);
    let desc = crate::i18n::tr_own(desc);
    let width = ui.available_width();
    let text_max = (width - 32.0 - size.x - 16.0).max(80.0);
    let tg = widgets::wrap_galley_raw(ui, &title, 14.0, theme::text_primary(), text_max);
    let dg = widgets::wrap_galley_raw(ui, &desc, 12.0, theme::text_faint(), text_max);
    let text_h = tg.size().y + 2.0 + dg.size().y;
    let content_h = text_h.max(size.y);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, content_h + 32.0), Sense::hover());
    paint_selectable_card_bg(ui, rect, false, false);
    let top = rect.center().y - text_h * 0.5;
    widgets::paint_wrapped(
        ui,
        Pos2::new(rect.left() + 16.0, top),
        &tg,
        theme::text_primary(),
    );
    widgets::paint_wrapped(
        ui,
        Pos2::new(rect.left() + 16.0, top + tg.size().y + 2.0),
        &dg,
        theme::text_faint(),
    );
    let sw = Rect::from_center_size(
        Pos2::new(rect.right() - 16.0 - size.x * 0.5, rect.center().y),
        size,
    );
    paint_switch(ui, sw, value, 0.5);
}

// ── 大按钮（h-12 rounded-xl：钱包收款/转账、详情页主次按钮）──

pub fn action_button_at(ui: &Ui, rect: Rect, id: &str, label: &str, primary: bool) -> bool {
    let resp = ui.interact(
        rect,
        ui.scope_id().with(("kit_action_btn", id)),
        Sense::click(),
    );
    let fill = if primary {
        if resp.hovered() {
            theme::blend(theme::brand(), Color32::WHITE, 0.15)
        } else {
            theme::brand()
        }
    } else if resp.hovered() {
        theme::list_hover()
    } else {
        theme::glass_surface()
    };
    ui.painter().rect_filled(rect, 12.0, fill);
    if !primary {
        ui.painter().rect_stroke(
            rect,
            12.0,
            Stroke::new(1.0, theme::divider()),
            StrokeKind::Inside,
        );
    }
    let color = if primary {
        theme::on_brand()
    } else {
        theme::text_primary()
    };
    let g = ui.painter().layout_no_wrap(
        crate::i18n::tr_own(label),
        FontId::proportional(14.0),
        color,
    );
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        color,
    );
    resp.clicked()
}

// ── 胶囊按钮组（添加代理弹窗的代理类型等）──

pub fn pill_group(ui: &mut Ui, id: &str, labels: &[&str], selected: &mut usize) -> bool {
    let mut changed = false;
    let start = ui.cursor().min;
    let mut x = start.x;
    for (i, label) in labels.iter().enumerate() {
        let label = crate::i18n::tr_own(label);
        let g = ui.painter().layout_no_wrap(
            label.to_owned(),
            FontId::proportional(14.0),
            theme::text_primary(),
        );
        let w = g.size().x + 24.0;
        let rect = Rect::from_min_size(Pos2::new(x, start.y), Vec2::new(w, 32.0));
        let resp = ui.interact(rect, ui.scope_id().with((id, i)), Sense::click());
        let on = *selected == i;
        if on {
            ui.painter().rect_filled(rect, 8.0, theme::brand());
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, 8.0, theme::list_hover());
        } else {
            ui.painter()
                .rect_filled(rect, 8.0, theme::segmented_track());
        }
        let color = if on {
            theme::on_brand()
        } else {
            theme::text_muted()
        };
        let g = ui
            .painter()
            .layout_no_wrap((*label).to_owned(), FontId::proportional(14.0), color);
        ui.painter().galley(
            Pos2::new(
                rect.center().x - g.size().x * 0.5,
                rect.center().y - g.size().y * 0.5,
            ),
            g,
            color,
        );
        if resp.clicked() && !on {
            *selected = i;
            changed = true;
        }
        x += w + 8.0;
    }
    let total = (x - start.x - 8.0).max(1.0);
    ui.allocate_exact_size(Vec2::new(total, 32.0), Sense::hover());
    changed
}

/// 页头/卡片内的图标圆钮（32~36pt 热区，hover 圆底）。
pub fn icon_button(ui: &Ui, rect: Rect, id: &str, icon: Icon, color: Color32) -> bool {
    let resp = ui.interact(
        rect,
        ui.scope_id().with(("kit_icon_btn", id)),
        Sense::click(),
    );
    if resp.hovered() {
        ui.painter()
            .circle_filled(rect.center(), rect.width() * 0.5, theme::list_hover());
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
        if resp.hovered() {
            theme::text_primary()
        } else {
            color
        },
    );
    resp.clicked()
}

// ── 模态对话框（遮罩 + 居中卡 + 标题/关闭 + 内容 + 底部按钮）──

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ModalChoice {
    None,
    Close,
    Primary,
}

/// 弹窗结果。`back` 只有带返回钮的弹窗（TwoFactorDialog 的分步流程）才会置位。
#[derive(Default)]
pub struct ModalOutcome {
    pub closed: bool,
    pub primary: bool,
    pub back: bool,
}

/// 弹窗规格（ModalDialog 与各页面 Dialog 的差异项）。
///
/// 尺寸按 Tailwind 换算（px 当 pt）：`max-w-md` = 448、`max-w-lg` = 512。
pub struct ModalSpec<'a> {
    pub id: &'a str,
    pub title: &'a str,
    /// 标题栏左侧返回钮。
    ///
    /// 返回钮与关闭钮是**两个**动作：返回只在分步流程里退一步，不关闭弹窗。
    pub with_back: bool,
    /// 卡片宽度（pt）。
    pub width: f32,
    /// 内容区左右内边距：p-5 = 20、px-4 = 16；传 0 表示内容自己铺满卡片边
    /// （AutoDeleteDialog 的动画横幅贴边、不带 p-5）。
    pub pad: f32,
    /// 内容区最小高度（pt）。0 = 跟随内容自动收缩（默认）。
    ///
    /// 两步验证 / 自动删除这类「内容本来就长」的弹窗给个下限，卡片才不会贴着内容
    /// 显得又扁又挤；内容超过 85vh 时仍然滚动。
    pub min_body: f32,
    /// 标题栏下、底部按钮条上这两条 1px 分隔线。默认 true；
    /// 日历这类「内容本身就是一整块」的弹窗传 false，去掉线条更干净。
    pub divider: bool,
}

impl<'a> ModalSpec<'a> {
    /// 常规弹窗（绝大多数设置页弹窗：无返回钮、p-5 内边距）。
    pub fn new(id: &'a str, title: &'a str, width: f32) -> Self {
        Self {
            id,
            title,
            with_back: false,
            width,
            pad: 20.0,
            min_body: 0.0,
            divider: true,
        }
    }

    /// 标题栏带返回钮（分步弹窗，如两步验证）。
    pub fn back_button(mut self) -> Self {
        self.with_back = true;
        self
    }

    /// 内容区左右内边距（0 = 内容自己铺满卡片边）。
    pub fn content_pad(mut self, pad: f32) -> Self {
        self.pad = pad;
        self
    }

    /// 内容区最小高度（pt）：长内容弹窗给个下限，避免卡片又扁又挤。
    pub fn min_body(mut self, min_body: f32) -> Self {
        self.min_body = min_body;
        self
    }

    /// 是否画标题栏 / 底栏的分隔线。
    pub fn dividers(mut self, divider: bool) -> Self {
        self.divider = divider;
        self
    }
}

/// 弹一个模态对话框（在页面渲染中每帧调用；关闭由调用方根据 outcome 改状态）。
/// 规格：遮罩 black/40、面板宽 512（最高 85vh）、圆角 16、
/// 标题 px-5 py-4 + 底部 1px 线、右上角 32pt 关闭圆钮、内容 p-5 可滚动、footer px-5 py-3 右对齐。
pub fn modal_dialog<F>(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    width: f32,
    content: impl FnOnce(&mut Ui),
    footer: Option<F>,
) -> ModalOutcome
where
    F: FnOnce(&mut Ui) -> ModalChoice,
{
    modal_dialog_spec(ctx, ModalSpec::new(id, title, width), content, footer)
}

/// 带完整规格的模态对话框：[modal_dialog] 加上「标题栏返回钮」与可调内容内边距。
pub fn modal_dialog_spec<F>(
    ctx: &egui::Context,
    spec: ModalSpec<'_>,
    content: impl FnOnce(&mut Ui),
    footer: Option<F>,
) -> ModalOutcome
where
    F: FnOnce(&mut Ui) -> ModalChoice,
{
    modal_dialog_spec_with_header(ctx, spec, None::<fn(&mut Ui)>, content, footer)
}

/// [modal_dialog_spec] 的「标题栏右侧自定义动作」版本。
///
/// 动作区固定 32pt 圆钮，排在关闭钮左侧；回调只负责画按钮与响应点击，
/// 弹窗仍统一由 [modal_dialog_spec] 的标题栏 / 遮罩 / 内容区绘制（V5）。
pub fn modal_dialog_spec_with_header<F, H>(
    ctx: &egui::Context,
    spec: ModalSpec<'_>,
    header: Option<H>,
    content: impl FnOnce(&mut Ui),
    footer: Option<F>,
) -> ModalOutcome
where
    F: FnOnce(&mut Ui) -> ModalChoice,
    H: FnOnce(&mut Ui),
{
    let ModalSpec {
        id,
        title,
        with_back,
        width,
        pad,
        min_body,
        divider,
    } = spec;
    let screen = ctx.viewport_rect();
    let mut closed = false;
    let mut back = false;
    let mut primary = false;
    let mut header = header;
    let has_header = header.is_some();
    let has_footer = footer.is_some();
    let w = width.min((screen.width() - 32.0).max(240.0));
    let max_h = screen.height() * 0.85;

    // 遮罩 + 居中卡片走官方 `egui::Modal`（V5：弹窗只有一种画法）。Modal 把遮罩与
    // 内容放进同一个 Area，并给内容套 `CLICK | DRAG` scope；卡片内点击不会落到底层遮罩。
    // Esc / 点遮罩关窗统一交给 `ModalResponse::should_close()`。
    let modal = egui::Modal::new(egui::Id::unique(("kit_modal", id)))
        .backdrop_color(Color32::from_black_alpha(102))
        // 不加这句，Modal 会用 Frame::popup（窗口底色 + 描边 + 内边距）把内容再包一层，
        // 卡片外面就多出一圈浅色边框（截图里能直接看到）。卡片外观只由下面这个 Frame 决定。
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            // **关键**：居中 Area 交给我们的 max_rect 只有窗口的一半左右（实际 680pt
            // 高的窗口里可用高度只有 392pt）。不抬起来的话 ScrollArea 的上限会被夹到
            // ~336pt，长内容（两步验证菜单 / 权限列表）就只能半屏高 + 出滚动条。
            // 这里把可用高度恢复到整窗，卡片本身仍受 max_h(85vh) 约束。
            ui.set_max_height(screen.height() - 16.0);
            egui::Frame::new()
                .fill(theme::card_bg())
                .stroke(Stroke::new(1.0, theme::divider()))
                .corner_radius(egui::CornerRadius::same(16))
                .shadow(theme::glass_shadow())
                .inner_margin(egui::Margin::same(0))
                .show(ui, |ui| {
                    ui.set_width(w);
                    let (hrect, _) = ui.allocate_exact_size(Vec2::new(w, 56.0), Sense::hover());
                    let mut title_x = hrect.left() + 20.0;
                    if with_back {
                        // TwoFactorDialog 的 px-4 + 32pt 返回圆钮
                        let brect = Rect::from_center_size(
                            Pos2::new(hrect.left() + 36.0, hrect.center().y),
                            Vec2::splat(32.0),
                        );
                        let bresp =
                            ui.interact(brect, ui.scope_id().with("modal_back"), Sense::click());
                        if bresp.hovered() {
                            ui.painter()
                                .circle_filled(brect.center(), 16.0, theme::list_hover());
                        }
                        icons::paint(
                            ui,
                            Icon::ChevronLeft,
                            brect.shrink(8.0),
                            theme::text_primary(),
                        );
                        if bresp.clicked() {
                            back = true;
                        }
                        title_x = brect.right() + 8.0;
                    }
                    // 标题最多两行：右侧要给「更多 / 关闭」留出固定宽度，
                    // 长贴纸包标题不能压到按钮上（ModalDialog 的 h3 会自然换行）。
                    let reserved = if has_header { 92.0 } else { 56.0 };
                    let title_max = (hrect.right() - reserved - title_x).max(24.0);
                    let mut job = egui::text::LayoutJob::single_section(
                        crate::i18n::tr_own(title),
                        egui::TextFormat {
                            font_id: FontId::proportional(16.0),
                            color: theme::text_primary(),
                            ..Default::default()
                        },
                    );
                    job.wrap.max_width = title_max;
                    job.wrap.max_rows = 2;
                    job.wrap.break_anywhere = true;
                    job.wrap.overflow_character = Some('…');
                    let galley = ui.painter().layout_job(job);
                    let title_y = hrect.center().y - galley.size().y * 0.5;
                    ui.painter().galley(
                        Pos2::new(title_x, title_y),
                        galley,
                        theme::text_primary(),
                    );
                    let close_rect = Rect::from_center_size(
                        Pos2::new(hrect.right() - 16.0 - 16.0, hrect.center().y),
                        Vec2::splat(32.0),
                    );
                    let close = ui.interact(
                        close_rect,
                        ui.scope_id().with("modal_close"),
                        Sense::click(),
                    );
                    if close.hovered() {
                        ui.painter()
                            .circle_filled(close_rect.center(), 16.0, theme::list_hover());
                    }
                    icons::paint(
                        ui,
                        Icon::Close,
                        Rect::from_center_size(close_rect.center(), Vec2::splat(18.0)),
                        theme::text_muted(),
                    );
                    if close.clicked() {
                        closed = true;
                    }
                    if let Some(header) = header.take() {
                        let action_rect = Rect::from_center_size(
                            Pos2::new(hrect.right() - 68.0, hrect.center().y),
                            Vec2::splat(32.0),
                        );
                        let mut action_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(action_rect)
                                .layout(egui::Layout::right_to_left(egui::Align::Center)),
                        );
                        header(&mut action_ui);
                    }
                    if divider {
                        ui.painter().rect_filled(
                            Rect::from_min_size(
                                Pos2::new(hrect.left(), hrect.bottom()),
                                Vec2::new(w, 1.0),
                            ),
                            0.0,
                            theme::divider(),
                        );
                    }

                    // 只按「真的有 footer」扣 60pt：两步验证 / 翻译弹窗这类没有底栏的
                    // 对话框不该凭空少 44pt。
                    let body_h = (max_h - 56.0 - if has_footer { 60.0 } else { 16.0 }).max(120.0);
                    crate::ui::components::touch_scroll::prepare(ui, ("kit_modal_body", id));
                    crate::ui::components::touch_scroll::vertical(("kit_modal_body", id))
                        .max_height(body_h)
                        // 横向铺满、纵向跟随内容：短内容的信息弹窗要收缩成紧凑高度，
                        // 长内容（用户名列表/营业时间）超过 max_height 再滚动。
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            egui::Frame::new()
                                .inner_margin(egui::Margin {
                                    left: pad as i8,
                                    right: pad as i8,
                                    top: 16,
                                    bottom: 16,
                                })
                                .show(ui, |ui| {
                                    ui.set_width((w - pad * 2.0).max(120.0));
                                    // 内容区最小高度：ScrollArea 在 auto_shrink 下会贴着内容收缩，
                                    // 光设 min_scrolled_height 不生效，所以把下限压到内容 Ui 上
                                    //（上下内边距各 16 由外层 Frame 提供，这里扣掉）。
                                    if min_body > 0.0 {
                                        ui.set_min_height((min_body - 32.0).max(0.0));
                                    }
                                    content(ui);
                                });
                        });

                    if let Some(add_footer) = footer {
                        // 先给 footer 预留 60pt，Frame 才会把卡片撑高；否则按钮会画到卡片外面。
                        let footer_top = ui.cursor().min.y;
                        let (bar, _) = ui.allocate_exact_size(Vec2::new(w, 60.0), Sense::hover());
                        if divider {
                            ui.painter().rect_filled(
                                Rect::from_min_size(
                                    Pos2::new(bar.left(), footer_top),
                                    Vec2::new(w, 1.0),
                                ),
                                0.0,
                                theme::divider(),
                            );
                        }
                        let inner = Rect::from_min_max(
                            Pos2::new(bar.left() + 20.0, bar.top() + 12.0),
                            Pos2::new(bar.right() - 20.0, bar.bottom() - 12.0),
                        );
                        let mut footer_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(inner)
                                .layout(egui::Layout::right_to_left(egui::Align::Center)),
                        );
                        match add_footer(&mut footer_ui) {
                            ModalChoice::Close => closed = true,
                            ModalChoice::Primary => primary = true,
                            ModalChoice::None => {}
                        }
                    }
                });
        });
    ModalOutcome {
        // 关闭来源有两个：卡片里的显式关闭（标题栏 × / footer 的 Close）+ Modal 判定的
        // 点遮罩 / Esc。前者在闭包里置位，后者由 should_close() 统一给出。
        closed: closed || modal.should_close(),
        primary,
        back,
    }
}
#[cfg(test)]
mod modal_layer_tests {
    //! Modal 的遮罩与卡片保持同一层级；点击卡片内部不能落到遮罩上关窗。

    use super::{modal_dialog, ModalChoice};
    use eframe::egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};

    fn screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))
    }

    /// 画一帧弹窗，返回本帧「是否要求关闭」。
    fn frame(ctx: &Context, events: Vec<Event>) -> bool {
        let input = RawInput {
            screen_rect: Some(screen()),
            focused: true,
            events,
            ..Default::default()
        };
        let mut closed = false;
        let mut output = ctx.run_ui(input, |ui| {
            let out = modal_dialog(
                ui.ctx(),
                "layer_test_modal",
                "标题",
                512.0,
                |ui| {
                    ui.label("内容");
                },
                None::<fn(&mut eframe::egui::Ui) -> ModalChoice>,
            );
            closed |= out.closed;
        });
        // 无头跑没有渲染后端，纹理增量必须清掉（同 sticker.rs 的测试写法）。
        output.textures_delta.clear();
        closed
    }

    /// 在 `pos` 上按下 + 抬起（分三帧：click 在抬起那一帧成立）。
    fn click(ctx: &Context, pos: Pos2) -> bool {
        let mut closed = frame(ctx, vec![]);
        closed |= frame(
            ctx,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        closed |= frame(
            ctx,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
        closed
    }

    /// 点卡片正中间（内容区）不关窗。
    #[test]
    fn click_inside_card_keeps_dialog_open() {
        let ctx = Context::default();
        frame(&ctx, vec![]);
        assert!(!click(&ctx, screen().center()), "点击卡片内容不应关闭弹窗");
    }

    ///
    /// 卡片很矮（标题栏 56 + 内容），所以取样点贴着中心取，保证都落在卡片矩形里。
    #[test]
    fn repeated_clicks_inside_card_keep_dialog_on_top() {
        let ctx = Context::default();
        frame(&ctx, vec![]);
        let center = screen().center();
        for dy in [0.0, -20.0, 20.0, -36.0] {
            let pos = Pos2::new(center.x, center.y + dy);
            assert!(!click(&ctx, pos), "点 {pos:?} 不应关闭弹窗");
        }
    }

    /// 点卡片外的遮罩仍然关窗。
    #[test]
    fn click_outside_card_closes_dialog() {
        let ctx = Context::default();
        frame(&ctx, vec![]);
        assert!(click(&ctx, Pos2::new(20.0, 20.0)), "点遮罩应关闭弹窗");
    }
}

#[cfg(test)]
mod slider_tests {
    //! 纯几何 / 数值规则：滑块位置、指针反算、步进吸附、气泡边界与单位格式。

    use super::{
        SLIDER_THUMB_R, SLIDER_TRAVEL_INSET, SliderConfig, SliderStops, slider_bubble_geometry,
        slider_nearest_stop, slider_ratio, slider_ratio_at_x, slider_step_stop, slider_thumb_x,
        slider_value_label, snap_slider_value,
    };
    use eframe::egui::{pos2, vec2, Rect, Vec2};

    /// 与 `slider_row_impl` 中给滑条的 44pt 交互区一致：宽 300、高 44。
    fn band() -> Rect {
        Rect::from_min_size(pos2(100.0, 200.0), vec2(300.0, 44.0))
    }

    /// 行内允许气泡活动的区域：行 x 100..400 左右各缩 8pt。
    fn bubble_bounds() -> Rect {
        Rect::from_min_max(pos2(108.0, 200.5), pos2(392.0, 242.0))
    }

    #[test]
    fn thumb_travel_is_inset_and_matches_value_ratio() {
        let rect = band();
        assert!((slider_thumb_x(rect, 0.0) - (rect.left() + SLIDER_TRAVEL_INSET)).abs() < 0.001);
        assert!((slider_thumb_x(rect, 1.0) - (rect.right() - SLIDER_TRAVEL_INSET)).abs() < 0.001);
        assert!((slider_thumb_x(rect, 0.5) - rect.center().x).abs() < 0.001);
        // 值映射：0..=24 的中点、端点；越界夹紧；退化范围不产生 NaN。
        assert!((slider_ratio(12.0, 0.0, 24.0) - 0.5).abs() < 0.001);
        assert_eq!(slider_ratio(-5.0, 0.0, 24.0), 0.0);
        assert_eq!(slider_ratio(99.0, 0.0, 24.0), 1.0);
        assert_eq!(slider_ratio(5.0, 5.0, 5.0), 0.0);
    }

    #[test]
    fn pointer_position_round_trips_thumb_position_and_clamps_at_ends() {
        let rect = band();
        for ratio in [0.0, 0.1, 0.37, 0.5, 0.93, 1.0] {
            let x = slider_thumb_x(rect, ratio);
            assert!((slider_ratio_at_x(rect, x) - ratio).abs() < 0.001);
        }
        // 轨道两端之外（含放大后滑块的溢出侧）只能到 0 / 1。
        assert_eq!(slider_ratio_at_x(rect, rect.left() - 40.0), 0.0);
        assert_eq!(slider_ratio_at_x(rect, rect.right() + 40.0), 1.0);
        // 点击轨道最左 / 最右可到端点值。
        assert_eq!(
            snap_slider_value(0.0 + 24.0 * slider_ratio_at_x(rect, rect.left()), 0.0, 24.0, 1.0),
            0.0
        );
        assert_eq!(
            snap_slider_value(0.0 + 24.0 * slider_ratio_at_x(rect, rect.right()), 0.0, 24.0, 1.0),
            24.0
        );
    }

    #[test]
    fn snapping_uses_min_as_grid_origin_and_clamps_into_range() {
        // 贴纸大小 96..=320，步进 4：与旧 egui Slider / 点击换算结果一致。
        assert_eq!(snap_slider_value(96.0, 96.0, 320.0, 4.0), 96.0);
        assert_eq!(snap_slider_value(100.9, 96.0, 320.0, 4.0), 100.0);
        assert_eq!(snap_slider_value(102.1, 96.0, 320.0, 4.0), 104.0);
        assert_eq!(snap_slider_value(319.9, 96.0, 320.0, 4.0), 320.0);
        assert_eq!(snap_slider_value(-10.0, 96.0, 320.0, 4.0), 96.0);
        assert_eq!(snap_slider_value(9999.0, 96.0, 320.0, 4.0), 320.0);
        // 整数步进：0..=24 的 12.6 吸附到 13。
        assert_eq!(snap_slider_value(12.6, 0.0, 24.0, 1.0), 13.0);
        // 非法步进退回 1，不产生 NaN / 无穷。
        assert_eq!(snap_slider_value(12.4, 0.0, 24.0, 0.0), 12.0);
    }

    #[test]
    fn bubble_stays_inside_row_bounds_at_both_ends() {
        let bounds = bubble_bounds();
        let size = vec2(54.0, 26.0);
        let center_y = 249.0; // 行顶 200 + 旧轨道中心 49
        for thumb_x in [112.0, 388.0, 200.0, 250.0, 340.0] {
            let (rect, tail_x) = slider_bubble_geometry(thumb_x, center_y, size, bounds);
            assert!(rect.left() >= bounds.left() - 0.001, "气泡左侧越界: {rect:?}");
            assert!(rect.right() <= bounds.right() + 0.001, "气泡右侧越界: {rect:?}");
            assert!(rect.top() >= bounds.top() - 0.001, "气泡顶部越界: {rect:?}");
            assert!(rect.bottom() <= bounds.bottom() + 0.001, "气泡底部越界: {rect:?}");
            assert!(tail_x >= rect.left() && tail_x <= rect.right());
        }
        let (left, _) = slider_bubble_geometry(112.0, center_y, size, bounds);
        assert!((left.left() - bounds.left()).abs() < 0.001);
        let (right, _) = slider_bubble_geometry(388.0, center_y, size, bounds);
        assert!((right.right() - bounds.right()).abs() < 0.001);
    }

    #[test]
    fn bubble_floats_above_thumb_without_touching_it() {
        let bounds = Rect::from_min_max(pos2(0.0, 0.0), pos2(500.0, 400.0));
        let center_y = 200.0;
        let (rect, _) = slider_bubble_geometry(250.0, center_y, vec2(54.0, 26.0), bounds);
        assert!(rect.bottom() < center_y - SLIDER_THUMB_R);
        // 小尾巴尖端也不能碰到静止态滑块顶缘。
        assert!(rect.bottom() + 4.0 < center_y - SLIDER_THUMB_R);
        // 左右居中于滑块中心。
        assert!((rect.center().x - 250.0).abs() < 0.001);
    }

    #[test]
    fn bubble_with_wide_text_returns_to_bounds() {
        let bounds = Rect::from_min_max(pos2(0.0, 0.0), pos2(200.0, 200.0));
        let (rect, _) = slider_bubble_geometry(10.0, 100.0, Vec2::new(120.0, 26.0), bounds);
        assert!(rect.left() >= bounds.left());
        assert!(rect.right() <= bounds.right());
        let (rect2, _) = slider_bubble_geometry(195.0, 100.0, Vec2::new(120.0, 26.0), bounds);
        assert!(rect2.left() >= bounds.left());
        assert!(rect2.right() <= bounds.right());
    }

    #[test]
    fn value_label_formats_units() {
        assert_eq!(slider_value_label(12.0, "px"), "12 px");
        assert_eq!(slider_value_label(14.0, "px"), "14 px");
        assert_eq!(slider_value_label(100.0, "%"), "100%");
        assert_eq!(slider_value_label(500.0, "MB"), "500 MB");
        assert_eq!(slider_value_label(7.0, ""), "7");
        assert_eq!(slider_value_label(12.6, ""), "12.6");
    }

    #[test]
    fn uniform_stops_cover_both_ends_and_optional_leftover_max() {
        // 字体大小 11..=20 步进 1：10 档，首尾是 11 / 20。
        let font = SliderStops::Uniform(1.0);
        assert_eq!(font.count(11.0, 20.0), 10);
        assert_eq!(font.at(11.0, 20.0, 0), 11.0);
        assert_eq!(font.at(11.0, 20.0, 9), 20.0);

        // 贴纸大小 96..=320 步进 4：57 档。
        let sticker = SliderStops::Uniform(4.0);
        assert_eq!(sticker.count(96.0, 320.0), 57);
        assert_eq!(sticker.at(96.0, 320.0, 1), 100.0);
        assert_eq!(sticker.at(96.0, 320.0, 56), 320.0);

        // max 不在步进网格上：末尾补一个 max 档，确保能到最大值。
        let leftover = SliderStops::Uniform(3.0);
        assert_eq!(leftover.count(0.0, 10.0), 5);
        assert_eq!(leftover.at(0.0, 10.0, 3), 9.0);
        assert_eq!(leftover.at(0.0, 10.0, 4), 10.0);

        // step 比范围还大：保留 min 与 max 两档。
        let coarse = SliderStops::Uniform(20.0);
        assert_eq!(coarse.count(0.0, 10.0), 2);
        assert_eq!(coarse.at(0.0, 10.0, 1), 10.0);
    }

    #[test]
    fn count_and_explicit_values_support_non_uniform_stops() {
        // steps 数量：把 0..=24 等分成 7 档（0,4,8,12,16,20,24）。
        let seven = SliderStops::Count(7);
        assert_eq!(seven.count(0.0, 24.0), 7);
        let as_values: Vec<f32> = (0..7).map(|i| seven.at(0.0, 24.0, i)).collect();
        assert_eq!(as_values, vec![0.0, 4.0, 8.0, 12.0, 16.0, 20.0, 24.0]);

        // 档位值列表：间隔不均（0、4、10、25、100），at 必须原样返回。
        let values = [0.0, 4.0, 10.0, 25.0, 100.0];
        let listed = SliderStops::Values(&values);
        assert_eq!(listed.count(0.0, 100.0), 5);
        for (index, expected) in values.iter().enumerate() {
            assert_eq!(listed.at(0.0, 100.0, index), *expected);
        }
    }

    #[test]
    fn nearest_stop_snaps_to_closest_legal_value_and_handles_ties() {
        // 非均匀列表：按值距离找最近档（不是按数组下标比例）。
        let values = [0.0, 4.0, 10.0, 25.0, 100.0];
        let listed = SliderStops::Values(&values);
        assert_eq!(slider_nearest_stop(listed, 0.0, 100.0, 8.0), (2, 10.0));
        assert_eq!(slider_nearest_stop(listed, 0.0, 100.0, 20.0), (3, 25.0));
        assert_eq!(slider_nearest_stop(listed, 0.0, 100.0, 70.0), (4, 100.0));
        // 等距（7 与 10 到 8.5 一样远）取较低档 7？列表里没有 7，用下面的 Count 测平局。
        assert_eq!(slider_nearest_stop(listed, 0.0, 100.0, -50.0), (0, 0.0));
        assert_eq!(slider_nearest_stop(listed, 0.0, 100.0, 500.0), (4, 100.0));

        // 等距档位 Count(7)：0,4,8,12,16,20,24；14.0 等距取较低档 12。
        let seven = SliderStops::Count(7);
        assert_eq!(slider_nearest_stop(seven, 0.0, 24.0, 13.9), (3, 12.0));
        assert_eq!(slider_nearest_stop(seven, 0.0, 24.0, 14.0), (3, 12.0));
        assert_eq!(slider_nearest_stop(seven, 0.0, 24.0, 14.1), (4, 16.0));
        assert_eq!(slider_nearest_stop(seven, 0.0, 24.0, -1.0), (0, 0.0));
        assert_eq!(slider_nearest_stop(seven, 0.0, 24.0, 99.0), (6, 24.0));

        // 末尾补的 max 档也参与最近比较：0..=10 step 3 → 0,3,6,9,10。
        let leftover = SliderStops::Uniform(3.0);
        assert_eq!(slider_nearest_stop(leftover, 0.0, 10.0, 9.4), (3, 9.0));
        assert_eq!(slider_nearest_stop(leftover, 0.0, 10.0, 9.6), (4, 10.0));
        assert_eq!(slider_nearest_stop(leftover, 0.0, 10.0, 10.0), (4, 10.0));
    }

    #[test]
    fn keyboard_stepping_moves_one_stop_and_clamps_at_ends() {
        // 非均匀列表：逐档移动（不是加固定步进）。
        let values = [0.0, 4.0, 10.0, 25.0, 100.0];
        let listed = SliderStops::Values(&values);
        assert_eq!(slider_step_stop(listed, 0.0, 100.0, 4.0, 1), (2, 10.0));
        assert_eq!(slider_step_stop(listed, 0.0, 100.0, 10.0, 2), (4, 100.0));
        assert_eq!(slider_step_stop(listed, 0.0, 100.0, 100.0, 1), (4, 100.0));
        assert_eq!(slider_step_stop(listed, 0.0, 100.0, 0.0, -1), (0, 0.0));
        assert_eq!(slider_step_stop(listed, 0.0, 100.0, 25.0, -1), (2, 10.0));
        // 从两个档位中间的值开始：先找最近档，再移动。
        assert_eq!(slider_step_stop(listed, 0.0, 100.0, 6.0, 1), (2, 10.0));

        // 等距档位：0,4,8,12,16,20,24，逐档 ±4，到两端夹紧。
        let seven = SliderStops::Count(7);
        assert_eq!(slider_step_stop(seven, 0.0, 24.0, 12.0, 1), (4, 16.0));
        assert_eq!(slider_step_stop(seven, 0.0, 24.0, 24.0, 1), (6, 24.0));
        assert_eq!(slider_step_stop(seven, 0.0, 24.0, 0.0, -3), (0, 0.0));
    }

    #[test]
    fn slider_config_keeps_legacy_and_discrete_modes_distinct() {
        let legacy = SliderConfig::stepped(4.0);
        assert_eq!(legacy.step, Some(4.0));
        assert!(legacy.stops.is_none());
        assert!(!legacy.show_ticks);
        assert!(legacy.snap);

        let continuous = SliderConfig::continuous();
        assert!(continuous.step.is_none());
        assert!(continuous.stops.is_none());
        assert!(!continuous.snap);
        assert!(!continuous.show_ticks);

        let discrete = SliderConfig::discrete(SliderStops::Uniform(1.0));
        assert!(discrete.step.is_none());
        assert_eq!(discrete.stops, Some(SliderStops::Uniform(1.0)));
        assert!(discrete.snap);
        assert!(discrete.show_ticks);
        assert_eq!(discrete.show_ticks(false).show_ticks, false);
        assert_eq!(discrete.snap(false).snap, false);
    }
}

#[cfg(test)]
mod slider_interaction_tests {
    //! 无头交互：验证连续模式、离散模式「拖动跟手 / 松手吸附」、键盘逐档。

    use super::{SLIDER_HIT_H, SliderConfig, SliderStops, slider_control, slider_thumb_x};
    use eframe::egui::{
        Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2,
    };

    fn screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 400.0))
    }

    fn band() -> Rect {
        Rect::from_min_size(Pos2::new(20.0, 40.0), Vec2::new(300.0, SLIDER_HIT_H))
    }

    fn run(
        ctx: &Context,
        value: &mut f32,
        range: std::ops::RangeInclusive<f32>,
        config: SliderConfig<'_>,
        events: Vec<Event>,
    ) -> bool {
        let input = RawInput {
            screen_rect: Some(screen()),
            events,
            ..Default::default()
        };
        let min = *range.start();
        let max = *range.end();
        let mut changed = false;
        let mut output = ctx.run_ui(input, |ui| {
            let mut child = ui.new_child(
                eframe::egui::UiBuilder::new()
                    .max_rect(band())
                    .layout(eframe::egui::Layout::left_to_right(
                        eframe::egui::Align::Center,
                    )),
            );
            changed = slider_control(&mut child, value, min..=max, config, "px", "测试", band());
        });
        output.textures_delta.clear();
        changed
    }

    fn pointer_move(pos: Pos2) -> Vec<Event> {
        vec![Event::PointerMoved(pos)]
    }

    fn press(pos: Pos2) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    fn release(pos: Pos2) -> Vec<Event> {
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]
    }

    fn key(key: Key) -> Vec<Event> {
        vec![
            Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
            Event::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    /// 指针在 x 处按下并拖动到 `x` 后松手；返回松手那一帧后的值。
    fn drag_and_release(
        ctx: &Context,
        value: &mut f32,
        range: std::ops::RangeInclusive<f32>,
        config: SliderConfig<'_>,
        x: f32,
        release_at: Pos2,
    ) {
        let min = *range.start();
        let max = *range.end();
        let pos = Pos2::new(x, band().center().y);
        run(ctx, value, min..=max, config, vec![]);
        run(ctx, value, min..=max, config, press(pos));
        run(ctx, value, min..=max, config, pointer_move(release_at));
        run(ctx, value, min..=max, config, release(release_at));
    }

    #[test]
    fn legacy_stepped_continuous_keeps_updating_during_press() {
        let ctx = Context::default();
        let mut value = 12.0_f32;
        let config = SliderConfig::stepped(1.0);
        run(&ctx, &mut value, 0.0..=24.0, config, vec![]);
        // 指针按在 14.6 的位置：按下即量化提交 15。
        let pos = Pos2::new(slider_thumb_x(band(), 14.6 / 24.0), band().center().y);
        assert!(run(&ctx, &mut value, 0.0..=24.0, config, press(pos)));
        assert_eq!(value, 15.0, "连续步进行按下即应更新并回调");
        run(&ctx, &mut value, 0.0..=24.0, config, release(pos));
        assert_eq!(value, 15.0);
    }

    #[test]
    fn discrete_drag_thumb_follows_but_value_commits_only_on_release() {
        let ctx = Context::default();
        let mut value = 12.0_f32;
        let config = SliderConfig::discrete(SliderStops::Count(7)); // 0,4,8,12,16,20,24
        let x = slider_thumb_x(band(), 14.6 / 24.0);
        let start = Pos2::new(x, band().center().y);
        run(&ctx, &mut value, 0.0..=24.0, config, vec![]);
        let changed_on_press = run(&ctx, &mut value, 0.0..=24.0, config, press(start));
        assert!(!changed_on_press, "离散按下只跟手，不应提前提交");
        assert_eq!(value, 12.0);

        // 继续拖到 14.44 附近：目标仍是 16，但 value 仍保持旧值，直到松手。
        let dragged = Pos2::new(x - 2.0, band().center().y);
        run(&ctx, &mut value, 0.0..=24.0, config, pointer_move(dragged));
        assert_eq!(value, 12.0, "拖动中 value 不应出现中间值");

        assert!(run(&ctx, &mut value, 0.0..=24.0, config, release(dragged)));
        assert_eq!(value, 16.0, "松手吸附到最近档位 16");

        // 松手后的静止帧保持严格档位值，不回弹到中间值。
        run(&ctx, &mut value, 0.0..=24.0, config, vec![]);
        assert_eq!(value, 16.0);
    }

    #[test]
    fn discrete_click_on_track_moves_to_nearest_stop() {
        let ctx = Context::default();
        let mut value = 0.0_f32;
        let config = SliderConfig::discrete(SliderStops::Uniform(4.0)); // 0,4,8,...,24
        let pos = Pos2::new(slider_thumb_x(band(), 9.8 / 24.0), band().center().y);
        run(&ctx, &mut value, 0.0..=24.0, config, vec![]);
        run(&ctx, &mut value, 0.0..=24.0, config, press(pos));
        assert_eq!(value, 0.0);
        run(&ctx, &mut value, 0.0..=24.0, config, release(pos));
        assert_eq!(value, 8.0, "点轨道 9.8 附近应吸附到最近档 8");
    }

    #[test]
    fn discrete_non_uniform_list_snaps_to_exact_listed_value() {
        let ctx = Context::default();
        let values = [0.0_f32, 4.0, 10.0, 25.0, 100.0];
        let config = SliderConfig::discrete(SliderStops::Values(&values));
        let mut value = 10.0_f32;
        let x = slider_thumb_x(band(), 96.0 / 100.0);
        drag_and_release(
            &ctx,
            &mut value,
            0.0..=100.0,
            config,
            x,
            Pos2::new(x, band().center().y),
        );
        assert!(
            values.contains(&value),
            "非均匀列表的最终值必须是档位列表里精确的一项，实际 {value}"
        );
        // 96 离 100 最近（4）而不是 25（71）。
        assert_eq!(value, 100.0);
    }

    #[test]
    fn discrete_without_snap_keeps_continuous_value_on_release() {
        let ctx = Context::default();
        let mut value = 12.0_f32;
        let config = SliderConfig::discrete(SliderStops::Count(7)).snap(false);
        let x = slider_thumb_x(band(), 14.6 / 24.0);
        let pos = Pos2::new(x, band().center().y);
        run(&ctx, &mut value, 0.0..=24.0, config, vec![]);
        run(&ctx, &mut value, 0.0..=24.0, config, press(pos));
        assert_eq!(value, 12.0);
        run(&ctx, &mut value, 0.0..=24.0, config, release(pos));
        assert!((value - 14.6).abs() < 0.05, "snap=false 松手应保持连续值，实际 {value}");
        assert!(![0.0, 4.0, 8.0, 12.0, 16.0, 20.0, 24.0].contains(&value));
    }

    #[test]
    fn discrete_keyboard_arrows_step_through_stops() {
        let ctx = Context::default();
        let mut value = 12.0_f32;
        let config = SliderConfig::discrete(SliderStops::Count(7));
        // 先点一下让滑块获得焦点（不移动：按在 thumb 当前位置上）。
        let pos = Pos2::new(slider_thumb_x(band(), 0.5), band().center().y);
        // 先跑一帧空白：让 egui 的交互系统认识这个控件（真实应用里它已经存在很多帧）。
        run(&ctx, &mut value, 0.0..=24.0, config, vec![]);
        run(&ctx, &mut value, 0.0..=24.0, config, press(pos));
        run(&ctx, &mut value, 0.0..=24.0, config, release(pos));
        assert_eq!(value, 12.0);

        // 方向键逐档：12 → 16 → 20 → 24，再向右夹在 24；向左回 20。
        for expected in [16.0, 20.0, 24.0, 24.0] {
            run(&ctx, &mut value, 0.0..=24.0, config, key(Key::ArrowRight));
            assert_eq!(value, expected, "右方向键应逐档移动到 {expected}");
        }
        run(&ctx, &mut value, 0.0..=24.0, config, key(Key::ArrowLeft));
        assert_eq!(value, 20.0);
    }
}
