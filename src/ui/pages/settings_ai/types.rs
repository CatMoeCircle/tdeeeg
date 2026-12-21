//! 常量、标签与共享绘制小工具（各子模块共用的底座）。

use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
    Vec2,
};

// ── 少量固定色（和现有设置页一致：图标磁贴 / 状态点 / 类型标签）──────
pub(super) const RED: Color32 = Color32::from_rgb(0xd5, 0x49, 0x41);

pub(super) const AMBER: Color32 = Color32::from_rgb(0xd9, 0x77, 0x06);

pub(super) const BLUE: Color32 = Color32::from_rgb(0x25, 0x63, 0xeb);

pub(super) const PURPLE: Color32 = Color32::from_rgb(0x7c, 0x3a, 0xed);

pub(super) const EMERALD: Color32 = Color32::from_rgb(0x0d, 0x94, 0x88);

pub(super) const ROSE: Color32 = Color32::from_rgb(0xe1, 0x1d, 0x48);

pub(super) const AMBER_SOFT: Color32 = Color32::from_rgb(0xfe, 0xf3, 0xc7);

pub(super) const BLUE_SOFT: Color32 = Color32::from_rgb(0xdb, 0xea, 0xfd);

// ── 通用小部件 ───────────────────────────────────────────────

/// 接管名单头像：有真实照片画照片，否则按用户强调色画渐变首字母。
pub(super) fn takeover_avatar(
    ui: &Ui,
    rect: Rect,
    title: &str,
    avatars: &super::takeover::TakeoverAvatars,
) {
    let av = avatars.get(title);
    avatars::paint(
        ui,
        rect,
        title,
        av.map(|a| a.accent)
            .unwrap_or_else(|| crate::store::models::avatar_title_index(title)),
        av.and_then(|a| a.photo.as_ref()),
        100,
        false,
        crate::tdlib::queue::Priority::Normal,
    );
}

/// 字符数截断（避免长说明挤掉右侧控件）。
pub(super) fn truncate(s: &str, max: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// 右对齐的一段小字。
pub(super) fn right_text(
    ui: &Ui,
    right: f32,
    center_y: f32,
    text: &str,
    size: f32,
    color: Color32,
) {
    let g = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    ui.painter().galley(
        Pos2::new(right - g.size().x, center_y - g.size().y * 0.5),
        g,
        color,
    );
}

// ── 供应商编辑（当前选中项就地编辑）────────────────────────────

/// 标签在上（12 灰）、输入框在下（h36、圆角 8）的竖排字段。
pub(super) fn label_field(
    ui: &mut Ui,
    label: &str,
    hint: &str,
    value: &mut String,
    secret: bool,
) -> bool {
    let (lr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(lr.left(), lr.top()),
        label,
        12.0,
        theme::text_muted(),
    );
    let (fr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
    field_rect(ui, fr, hint, value, secret, 14.0)
}

/// 单行输入框（segmented_track 底 + divider 描边 + 圆角 8），返回内容是否变化。
pub(super) fn field_rect(
    ui: &mut Ui,
    rect: Rect,
    hint: &str,
    value: &mut String,
    secret: bool,
    font: f32,
) -> bool {
    field_rect_resp(ui, rect, hint, value, secret, font).changed()
}

pub(super) fn field_rect_resp(
    ui: &mut Ui,
    rect: Rect,
    hint: &str,
    value: &mut String,
    secret: bool,
    font: f32,
) -> egui::Response {
    ui.painter()
        .rect_filled(rect, 8.0, theme::segmented_track());
    ui.painter().rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let inner = rect.shrink2(Vec2::new(9.0, 0.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let hint = crate::i18n::tr_owned(hint);
    let mut edit = egui::TextEdit::singleline(value)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::same(0))
        .hint_text(hint.as_str())
        .font(FontId::proportional(font))
        .desired_width(inner.width());
    if secret {
        edit = edit.password(true);
    }
    child.add(edit)
}

// ═══════════════════════════════════════════════════════════
// 二级页共用小部件（Tailwind px 当 pt，仅本文件使用）
// ═══════════════════════════════════════════════════════════

/// 卡片 + 内边距，卡片仍铺满内容宽度。
pub(super) fn pad_card<R>(ui: &mut Ui, pad: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    kit::card(ui, |ui| {
        // 宽度必须在 kit::card 的描边内取：card 的 1pt stroke 会从可用宽度里扣掉 2pt。
        // 若沿用外层宽度，每张卡都会把可用宽度再撑大 2pt，工具清单这类多卡页面累加后
        // 最后几张卡会溢出屏幕右边（真机日志实测每卡 +2pt）。
        let w = ui.available_width();
        egui::Frame::new()
            .inner_margin(egui::Margin::same(pad as i8))
            .show(ui, |ui| {
                ui.set_width((w - pad * 2.0).max(60.0));
                add(ui)
            })
            .inner
    })
}

/// 输入框 / 只读值框底色（沿用仓库字段底：浅色浅灰、深色比卡片更暗的槽）。
pub(super) fn field_bg() -> Color32 {
    theme::segmented_track()
}

/// 深色 amber-500/10、浅色 amber-50/70。
pub(super) fn amber_fill() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgba_unmultiplied(AMBER.r(), AMBER.g(), AMBER.b(), 26)
    } else {
        AMBER_SOFT
    }
}

/// 圆角浅底块。
pub(super) fn inset_panel<R>(ui: &mut Ui, fill: Color32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let w = ui.available_width();
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin {
            left: 12,
            right: 12,
            top: 8,
            bottom: 8,
        })
        .show(ui, |ui| {
            ui.set_width((w - 24.0).max(40.0));
            add(ui)
        })
        .inner
}

/// 按宽度换行的一段文字 job（CJK 也逐字换行）。
pub(super) fn wrap_job(text: &str, size: f32, color: Color32, width: f32) -> egui::text::LayoutJob {
    let mut job =
        egui::text::LayoutJob::simple(text.to_owned(), FontId::proportional(size), color, width);
    // 按词 / CJK 字形边界折行，不把英文词从中间劈开；无词边界可用时 epaint 仍会字符级断行。
    job.wrap.break_anywhere = false;
    job
}

/// 按可用宽度换行的一段说明文字；返回占用高度。
pub(super) fn wrapped(ui: &mut Ui, text: &str, size: f32, color: Color32, line_h: f32) -> f32 {
    let width = ui.available_width();
    let text = crate::i18n::tr_owned(text);
    let mut job = wrap_job(&text, size, color, width);
    if line_h > 0.0 {
        for section in &mut job.sections {
            section.format.line_height = Some(line_h);
        }
    }
    let galley = ui.painter().layout_job(job);
    let h = galley.size().y.max(size + 2.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, h), Sense::hover());
    ui.painter()
        .galley(Pos2::new(rect.left(), rect.top()), galley, color);
    h
}

/// 单行文字（超出可用宽度裁掉， truncate）；返回文字实际宽度。
pub(super) fn clipped_text(
    ui: &Ui,
    pos: Pos2,
    max_w: f32,
    text: &str,
    font: FontId,
    color: Color32,
) -> f32 {
    let text = crate::i18n::tr_owned(text);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let w = galley.size().x;
    if max_w > 0.0 {
        let clip = Rect::from_min_size(pos, Vec2::new(max_w, galley.size().y + 2.0));
        ui.painter().with_clip_rect(clip).galley(pos, galley, color);
    } else {
        ui.painter().galley(pos, galley, color);
    }
    w
}

/// 文本宽度（给标签 / 按钮定位）。
pub(super) fn text_w(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(crate::i18n::tr_owned(text), font, Color32::WHITE)
        .size()
        .x
}

/// 小描边按钮：kind 1 = 蓝、0 = 灰。
pub(super) fn chip_button(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    kind: u8,
    enabled: bool,
    id: egui::Id,
) -> bool {
    let label = crate::i18n::tr_owned(label);
    let resp = ui.interact(rect, id, Sense::click());
    let hover = resp.hovered() && enabled;
    if hover {
        let fill = if kind == 1 {
            theme::brand_softer()
        } else {
            theme::list_hover()
        };
        ui.painter().rect_filled(rect, 8.0, fill);
    }
    let (fg, border) = if kind == 1 {
        (theme::brand(), theme::brand_soft())
    } else {
        (theme::text_muted(), theme::divider())
    };
    let fg = if enabled { fg } else { theme::text_faint() };
    ui.painter()
        .rect_stroke(rect, 8.0, Stroke::new(1.0, border), StrokeKind::Inside);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.0), fg);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        fg,
    );
    enabled && resp.clicked()
}

/// 小描边按钮宽度（文字 + 左右 10）。
pub(super) fn chip_width(ui: &Ui, label: &str) -> f32 {
    text_w(ui, label, FontId::proportional(12.0)) + 20.0
}

/// 行内图标按钮；danger = 删除的红 hover。
pub(super) fn row_icon_btn(
    ui: &mut Ui,
    rect: Rect,
    icon: Icon,
    danger: bool,
    id: egui::Id,
) -> bool {
    let resp = ui.interact(rect, id, Sense::click());
    let hover = resp.hovered();
    if hover {
        let fill = if danger {
            Color32::from_rgba_unmultiplied(RED.r(), RED.g(), RED.b(), 26)
        } else {
            theme::list_hover()
        };
        ui.painter().rect_filled(rect, 8.0, fill);
    }
    let color = if danger && hover {
        RED
    } else if hover {
        theme::text_muted()
    } else {
        theme::text_faint()
    };
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(14.0)),
        color,
    );
    resp.clicked()
}

/// 弹窗外框（ModalDialog：玻璃底、圆角 16、1px 描边、阴影）。
pub(super) fn ai_modal_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::card_bg())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(egui::Margin::same(20))
        .shadow(theme::glass_shadow())
}

/// 弹窗标题。
pub(super) fn ai_modal_title(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(rect.left(), rect.top() + 3.0),
        text,
        16.0,
        theme::text_primary(),
    );
    ui.add_space(6.0);
}

/// 弹窗底部按钮（右对齐）：返回（次要按钮，主按钮）。
pub(super) fn ai_modal_actions(ui: &mut Ui, primary: &str, secondary: &str) -> (bool, bool) {
    let mut pri = false;
    let mut sec = false;
    ui.add_space(14.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        pri = kit::button(ui, primary, true);
        sec = kit::button(ui, secondary, false);
    });
    (sec, pri)
}
