//! 共享绘制工具与控件：固定稿色板、行控件、弹窗壳、选项与格式辅助。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

// ── 固定稿颜色（非主题色）───────────────────────────────
pub(super) const PREVIEW_G1: Color32 = Color32::from_rgb(0xc8, 0xe6, 0xc9);
pub(super) const PREVIEW_G2: Color32 = Color32::from_rgb(0xdc, 0xed, 0xc8);
pub(super) const PREVIEW_G3: Color32 = Color32::from_rgb(0xf0, 0xf4, 0xc3);
pub(super) const EMERALD: Color32 = Color32::from_rgb(0x10, 0xb9, 0x81);
pub(super) const RED: Color32 = Color32::from_rgb(0xdc, 0x26, 0x26);
const AMBER: Color32 = Color32::from_rgb(0xd9, 0x77, 0x06);
const AMBER_DARK: Color32 = Color32::from_rgb(0xfb, 0xbf, 0x24);

/// 可见性选项。
/// 文案跟当前语言包走，所以是函数而不是 const。
pub(super) fn preset_labels(n: usize) -> Vec<String> {
    let all = [
        crate::i18n::tr("LastSeenEverybody", "LastSeenEverybody"),
        crate::i18n::tr("LastSeenContacts", "StoryPrivacyOptionContacts"),
        crate::i18n::tr("LastSeenNobody", "没人"),
    ];
    all.into_iter().take(n).collect()
}

/// `pill_group` 要 `&[&str]`：把本地化后的 String 列表借出来。
pub(super) fn label_refs(labels: &[String]) -> Vec<&str> {
    labels.iter().map(String::as_str).collect()
}

/// emerald-600（浅）/ emerald-400（深）。
pub(super) fn emerald_text() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x34, 0xd3, 0x99)
    } else {
        Color32::from_rgb(0x05, 0x96, 0x69)
    }
}

fn amber_text() -> Color32 {
    if theme::is_dark() {
        AMBER_DARK
    } else {
        AMBER
    }
}

// ── 绘制小工具 ──────────────────────────────────────────────

pub(super) fn text_w(ui: &Ui, text: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            FontId::proportional(size),
            theme::text_primary(),
        )
        .size()
        .x
}

/// MoreHorizontal：三个点（图标集里没有 horizontal dots，手画 3 个圆点）。
pub(super) fn more_dots(ui: &Ui, center: Pos2, color: Color32) {
    for k in -1..=1 {
        ui.painter()
            .circle_filled(Pos2::new(center.x + k as f32 * 5.0, center.y), 1.4, color);
    }
}

/// 四顶点渐变。
pub(super) fn gradient_rect(ui: &Ui, rect: Rect, c1: Color32, c2: Color32, c3: Color32) {
    let uv = egui::epaint::WHITE_UV;
    let mut mesh = egui::Mesh::default();
    mesh.vertices.push(egui::epaint::Vertex {
        pos: rect.left_top(),
        uv,
        color: c1,
    });
    mesh.vertices.push(egui::epaint::Vertex {
        pos: rect.right_top(),
        uv,
        color: c2,
    });
    mesh.vertices.push(egui::epaint::Vertex {
        pos: rect.right_bottom(),
        uv,
        color: c3,
    });
    mesh.vertices.push(egui::epaint::Vertex {
        pos: rect.left_bottom(),
        uv,
        color: theme::blend(c1, c3, 0.5),
    });
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// 区块结尾留白。
///
/// 不画整宽分隔线：区块分隔由下一个 `section_header` 的「标题 + 发丝线」承担。
pub(super) fn section_end(ui: &mut Ui) {
    ui.add_space(32.0);
}

/// 单行说明文字。
pub(super) fn section_desc(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(rect.left(), rect.top() + 2.0),
        text,
        12.0,
        theme::text_faint(),
    );
}

/// 自动换行的说明段。
pub(super) fn paragraph(ui: &mut Ui, text: &str) {
    let text = crate::i18n::tr_owned(text);
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .size(12.0)
                .color(theme::text_faint()),
        )
        .wrap(),
    );
}

/// 头标签 + 行尾当前值 + chevron 的行（安全区分组卡里的行）。返回是否点击。
pub(super) fn list_row(
    ui: &mut Ui,
    icon: Option<Icon>,
    title: &str,
    subtitle: &str,
    chevron: bool,
    clickable: bool,
    height: f32,
) -> bool {
    let sense = if clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let width = ui.available_width();
    // 图标 16 边距 + 20 图标 + 12 间距 = 48；chevron 一侧留 40。
    let left_pad = if icon.is_some() { 48.0 } else { 16.0 };
    let right_pad = if chevron { 40.0 } else { 16.0 };
    let text_max = (width - left_pad - right_pad).max(60.0);
    // 标题 / 副标题都按可用宽度自动换行，行高取传入高度与内容高度的较大值。
    let title_g = widgets::wrap_galley(ui, title, 14.0, theme::text_primary(), text_max);
    let sub_g = (!subtitle.is_empty()).then(|| {
        widgets::wrap_galley(ui, subtitle, 12.0, theme::text_faint(), text_max)
    });
    let text_h = title_g.size().y
        + sub_g
            .as_ref()
            .map_or(0.0, |galley| 3.0 + galley.size().y);
    let height = height.max(text_h + 20.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    if clickable && resp.hovered() {
        ui.painter().rect_filled(rect, 10.0, theme::list_hover());
    }
    let mut x = rect.left() + 16.0;
    if let Some(icon) = icon {
        icons::paint(
            ui,
            icon,
            Rect::from_center_size(Pos2::new(x + 10.0, rect.center().y), Vec2::splat(20.0)),
            theme::text_faint(),
        );
        x += 32.0;
    }
    let top = rect.center().y - text_h * 0.5;
    widgets::paint_wrapped(
        ui,
        Pos2::new(x, top),
        &title_g,
        theme::text_primary(),
    );
    if let Some(g) = &sub_g {
        widgets::paint_wrapped(
            ui,
            Pos2::new(x, top + title_g.size().y + 3.0),
            g,
            theme::text_faint(),
        );
    }
    if chevron {
        icons::paint(
            ui,
            Icon::ChevronRight,
            Rect::from_center_size(
                Pos2::new(rect.right() - 24.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::text_faint(),
        );
    }
    resp.clicked()
}

/// 隐私项行（标题 + 可选 Premium 锁 + 当前值 + chevron）。
pub(super) fn privacy_row(ui: &mut Ui, label: &str, summary: &str, premium: bool) -> bool {
    let width = ui.available_width();
    // 标题 / 摘要按可用宽度自动换行（右侧 chevron 留 40）。
    let text_max = (width - 16.0 - 40.0).max(60.0);
    let label_g = widgets::wrap_galley(ui, label, 14.0, theme::text_primary(), text_max);
    let summary_g = widgets::wrap_galley(ui, summary, 12.0, theme::text_faint(), text_max);
    let text_h = label_g.size().y + 2.0 + summary_g.size().y;
    let height = (text_h + 24.0).max(62.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 10.0, theme::list_hover());
    }
    let x = rect.left() + 16.0;
    let top = rect.center().y - text_h * 0.5;
    let w = widgets::paint_wrapped(
        ui,
        Pos2::new(x, top),
        &label_g,
        theme::text_primary(),
    );
    if premium {
        // Premium 专属设置用 tgico 锁形图标（.tgico-lock），这里用 Telegram 图标字体。
        crate::ui::components::tgico::paint(
            ui,
            "premium-lock",
            Rect::from_center_size(Pos2::new(x + w + 10.0, top + 9.0), Vec2::splat(14.0)),
            theme::brand(),
        );
    }
    widgets::paint_wrapped(
        ui,
        Pos2::new(x, top + label_g.size().y + 2.0),
        &summary_g,
        theme::text_faint(),
    );
    icons::paint(
        ui,
        Icon::ChevronRight,
        Rect::from_center_size(
            Pos2::new(rect.right() - 24.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        theme::text_faint(),
    );
    resp.clicked()
}

/// 行尾文字动作（解除 / 移除）。返回是否点击。
pub(super) fn text_action(
    ui: &Ui,
    right_x: f32,
    center_y: f32,
    label: &str,
    color: Color32,
    salt: impl std::hash::Hash + std::fmt::Debug,
) -> bool {
    let g = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.0), color);
    let center = Pos2::new(right_x - g.size().x * 0.5, center_y);
    let hit = Rect::from_center_size(center, Vec2::new(g.size().x + 16.0, 24.0));
    let resp = ui.interact(
        hit,
        ui.scope_id().with(("text_action", label, salt)),
        Sense::click(),
    );
    if resp.hovered() {
        ui.painter().rect_filled(hit, 6.0, theme::list_hover());
    }
    ui.painter().galley(
        Pos2::new(center.x - g.size().x * 0.5, center.y - g.size().y * 0.5),
        g,
        color,
    );
    resp.clicked()
}

/// 输入框 + 右侧按钮的一行（屏蔽用户 / 添加例外）。返回是否点击按钮。
pub(super) fn input_row(ui: &mut Ui, input: &mut String, hint: &str, button: &str) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
    let btn_w = 88.0;
    let field = Rect::from_min_max(
        rect.min,
        Pos2::new(rect.right() - btn_w - 8.0, rect.bottom()),
    );
    ui.painter()
        .rect_filled(field, 8.0, theme::glass_surface_active());
    ui.painter().rect_stroke(
        field,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    // 占位提示是自绘 hint_text，不会自动 tr_owned（AGENTS §7.1），这里显式翻译一次。
    let hint = crate::i18n::tr_owned(hint);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(field.shrink2(Vec2::new(10.0, 8.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.add(
        egui::TextEdit::singleline(input)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::same(0))
            .hint_text(hint)
            .font(FontId::proportional(13.0))
            .desired_width(field.width() - 20.0),
    );
    let btn = Rect::from_min_max(Pos2::new(field.right() + 8.0, rect.top()), rect.max);
    let mut bchild = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(btn)
            .layout(Layout::left_to_right(Align::Center)),
    );
    kit::small_button(&mut bchild, button, true)
}

// ── 弹窗：统一委托 settings_kit（AGENTS.md：设置页弹窗只有一种画法）──

pub(super) use kit::{ModalOutcome, ModalSpec};

/// 通用弹窗：薄委托 [kit::modal_dialog_spec]。
///
/// 全站弹窗（遮罩 black/40、圆角 16、56pt 标题栏 +
/// 32pt 关闭钮、可调内容内边距、60pt 底部按钮条）只有 `settings_kit` 一处。
pub(super) fn modal_dialog(
    ui: &Ui,
    spec: ModalSpec<'_>,
    body: impl FnOnce(&mut Ui) -> bool,
) -> ModalOutcome {
    modal_dialog_buttons(ui, spec, None, None, body)
}

/// 带底部按钮条的弹窗：次按钮在左、主按钮在右（`flex justify-end gap-2`）。
pub(super) fn modal_dialog_buttons(
    ui: &Ui,
    spec: ModalSpec<'_>,
    primary: Option<&str>,
    secondary: Option<&str>,
    body: impl FnOnce(&mut Ui) -> bool,
) -> ModalOutcome {
    let mut body_primary = false;
    let mut secondary_clicked = false;
    let has_buttons = primary.is_some() || secondary.is_some();
    let outcome = kit::modal_dialog_spec(
        ui.ctx(),
        spec,
        |ui| {
            body_primary = body(ui);
        },
        if has_buttons {
            Some(|ui: &mut Ui| -> kit::ModalChoice {
                // kit 的 footer 是 right_to_left：先画主按钮，再画次按钮。
                let mut choice = kit::ModalChoice::None;
                if let Some(label) = primary {
                    if kit::button(ui, label, true) {
                        choice = kit::ModalChoice::Primary;
                    }
                }
                if let Some(label) = secondary {
                    if kit::button(ui, label, false) {
                        secondary_clicked = true;
                    }
                }
                choice
            })
        } else {
            None
        },
    );
    ModalOutcome {
        closed: outcome.closed || secondary_clicked,
        primary: outcome.primary || body_primary,
        back: outcome.back,
    }
}

/// 弹窗内的小节标题。
pub(super) fn modal_section(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(rect.left(), rect.top() + 2.0),
        text,
        14.0,
        theme::text_primary(),
    );
}

/// 琥珀色 Premium 提示条。
pub(super) fn warning_banner(ui: &mut Ui, text: &str) {
    let width = ui.available_width();
    let max_w = (width - 64.0).max(80.0);
    let job = egui::text::LayoutJob::simple(
        text.to_owned(),
        FontId::proportional(12.0),
        amber_text(),
        max_w,
    );
    let g = ui.painter().layout_job(job);
    let h = (g.size().y + 24.0).max(46.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, h), Sense::hover());
    ui.painter().rect_filled(
        rect,
        12.0,
        Color32::from_rgba_unmultiplied(amber_text().r(), amber_text().g(), amber_text().b(), 22),
    );
    icons::paint(
        ui,
        Icon::Lock,
        Rect::from_center_size(
            Pos2::new(rect.left() + 20.0, rect.center().y),
            Vec2::splat(18.0),
        ),
        amber_text(),
    );
    ui.painter().galley(
        Pos2::new(rect.left() + 38.0, rect.top() + 12.0),
        g,
        amber_text(),
    );
}

/// 单选行（AutoDeleteDialog 的圆点单选）。返回是否点击。
pub(super) fn radio_choice(ui: &mut Ui, label: &str, selected: bool) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, theme::list_hover());
    }
    widgets::text(
        ui,
        Pos2::new(rect.left() + 4.0, rect.center().y - 8.0),
        label,
        14.0,
        theme::text_primary(),
    );
    let dot = Pos2::new(rect.right() - 14.0, rect.center().y);
    if selected {
        ui.painter()
            .circle_stroke(dot, 8.0, Stroke::new(2.0, theme::brand()));
        ui.painter().circle_filled(dot, 4.0, theme::brand());
    } else {
        ui.painter()
            .circle_stroke(dot, 8.0, Stroke::new(1.5, theme::text_faint()));
    }
    resp.clicked()
}

/// 选项卡行（border + rounded-xl + 选中蓝底 + 右侧 check）。返回是否点击。
pub(super) fn choice_row(ui: &mut Ui, label: &str, selected: bool) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
    let fill = if selected {
        theme::brand_softer()
    } else if resp.hovered() {
        theme::blend(theme::card_bg(), theme::list_hover(), 0.6)
    } else {
        theme::card_bg()
    };
    ui.painter().rect_filled(rect, 10.0, fill);
    let border = if selected {
        theme::brand()
    } else {
        theme::divider()
    };
    ui.painter()
        .rect_stroke(rect, 10.0, Stroke::new(1.0, border), StrokeKind::Inside);
    widgets::text(
        ui,
        Pos2::new(rect.left() + 14.0, rect.center().y - 8.0),
        label,
        14.0,
        theme::text_primary(),
    );
    if selected {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(
                Pos2::new(rect.right() - 18.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::brand(),
        );
    }
    resp.clicked()
}

pub(super) fn ttl_duration(days: u32) -> String {
    match days {
        30 => crate::i18n::tr_owned("own.web.1_month_1788026c"),
        90 => crate::i18n::tr_owned("own.web.3_months_6b6de0b2"),
        180 => crate::i18n::tr_owned("own.web.6_months_d96c41e6"),
        365 => crate::i18n::tr_owned("own.legacy.1_year_e99c87f9"),
        730 => crate::i18n::tr_owned("own.legacy.2_years_2db434d7"),
        other => crate::i18n::tr_owned("own.legacy.other_days_b5c463e6").replacen("{other}", &other.to_string(), 1),
    }
}
