//! 登录补全页（注册 / 邮箱 / 邮箱验证码）的共用版式。
//!
//! 360pt 内容列、顶部 160pt 动画、20pt 标题、
//! 14pt 说明、40pt 输入框（圆角 10、1px 描边）+ 40pt 主按钮。

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Key, Layout, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, TextEdit, Ui, UiBuilder, Vec2,
};

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::{loaders, sticker};

/// 内容列宽（与验证码 / 两步验证页一致）。
pub const COL_W: f32 = 360.0;
/// 顶部贴纸边长。
pub const ART: f32 = 160.0;
/// 输入框 / 按钮高度。
const CONTROL_H: f32 = 40.0;

/// 单行文字在给定宽度下换行后的高度（用于内容列垂直居中）。
pub fn text_height(ui: &Ui, text: &str, size: f32, wrap: f32) -> f32 {
    ui.painter()
        .layout(
            text.to_owned(),
            FontId::proportional(size),
            theme::text_primary(),
            wrap,
        )
        .size()
        .y
}

/// 计算垂直居中的内容列 rect。`fields_h` 是输入区总高（不含按钮）。
pub fn column_rect(ui: &Ui, fields_h: f32, title: &str, desc: &str) -> Rect {
    let title_h = text_height(ui, title, 20.0, COL_W);
    let desc_h = text_height(ui, desc, 14.0, COL_W);
    let total_h = ART + 8.0 + title_h + 8.0 + desc_h + 24.0 + fields_h + 8.0 + CONTROL_H;
    let avail = ui.available_rect_before_wrap();
    let top = avail.top() + ((avail.height() - total_h) * 0.5).max(10.0);
    Rect::from_min_size(
        Pos2::new(avail.center().x - COL_W * 0.5, top),
        Vec2::new(COL_W, total_h),
    )
}

/// 顶部 160pt 动画；素材缺失时图标 + 灰字兜底。
pub fn art(ui: &mut Ui, path: &str, fallback: Icon) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(ART), Sense::hover());
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
    if sticker::asset_once(&mut child, path, ART) {
        return;
    }
    icons::paint(
        ui,
        fallback,
        Rect::from_center_size(
            Pos2::new(rect.center().x, rect.center().y - 10.0),
            Vec2::splat(72.0),
        ),
        theme::text_faint(),
    );
    ui.painter().text(
        Pos2::new(rect.center().x, rect.center().y + 50.0),
        Align2::CENTER_CENTER,
        "动画素材缺失",
        FontId::proportional(12.0),
        theme::text_faint(),
    );
}

/// 40pt 圆角输入框（左侧 12pt 内边距）；`password` 时隐藏明文。
pub fn input(
    ui: &mut Ui,
    text: &mut String,
    placeholder: &str,
    password: bool,
    pending: bool,
    focus_key: &str,
) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(COL_W, CONTROL_H), Sense::hover());
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 12.0, rect.top()),
        Pos2::new(rect.right() - 12.0, rect.bottom()),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let mut edit = TextEdit::singleline(text)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::same(0))
        .desired_width(inner.width())
        .font(FontId::proportional(14.0))
        .text_color(theme::text_primary())
        .hint_text(RichText::new(placeholder).color(theme::text_faint()));
    if password {
        edit = edit.password(true);
    }
    let response = child.add_enabled(!pending, edit);
    autofocus_once(ui, &response, focus_key);
    let border = if response.has_focus() || !text.is_empty() {
        theme::brand()
    } else {
        theme::divider()
    };
    ui.painter()
        .rect_stroke(rect, 10.0, Stroke::new(1.0, border), StrokeKind::Inside);
    response
}

/// 提交按钮：40pt、圆角 10、全宽；pending 时加载指示 +「提交中…」。
pub fn button(ui: &mut Ui, pending: bool, enabled: bool, label: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(COL_W, CONTROL_H), Sense::click());
    let fill = if !enabled {
        theme::hover_bg()
    } else if response.hovered() {
        theme::blend(theme::brand(), Color32::BLACK, 0.12)
    } else {
        theme::brand()
    };
    ui.painter().rect_filled(rect, 10.0, fill);
    let text_color = if enabled {
        theme::on_brand()
    } else {
        theme::text_faint()
    };
    if pending {
        let font = FontId::proportional(14.0);
        let message = ui.painter().layout_no_wrap(
            crate::i18n::tr_owned("own.common.submitting"),
            font,
            text_color,
        );
        let spinner = 14.0;
        let gap = 6.0;
        let total = spinner + gap + message.size().x;
        let left = rect.center().x - total * 0.5;
        let spinner_rect = Rect::from_center_size(
            Pos2::new(left + spinner * 0.5, rect.center().y),
            Vec2::splat(spinner),
        );
        let spinner_color = if theme::is_dark() {
            Color32::WHITE
        } else {
            theme::brand()
        };
        loaders::paint_indeterminate(ui, spinner_rect, spinner_color);
        ui.painter().galley(
            Pos2::new(
                left + spinner + gap,
                rect.center().y - message.size().y * 0.5,
            ),
            message,
            text_color,
        );
    } else {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(14.0),
            text_color,
        );
    }
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    enabled && response.clicked()
}

/// 这一帧是否在输入框里按了 Enter（单行 TextEdit 会因此失焦）。
pub fn submitted_with_enter(ui: &Ui, response: &egui::Response) -> bool {
    (response.has_focus() || response.lost_focus())
        && ui.input(|input| input.key_pressed(Key::Enter))
}

/// 首次进入页面时把焦点放到第一个输入框。
fn autofocus_once(ui: &Ui, response: &egui::Response, key: &str) {
    let id = ui.scope_id().with(key);
    let done = ui
        .ctx()
        .data_mut(|data| data.get_temp::<bool>(id))
        .unwrap_or(false);
    if !done {
        response.request_focus();
        ui.ctx().data_mut(|data| data.insert_temp(id, true));
    }
}
