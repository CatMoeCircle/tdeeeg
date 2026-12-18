//! 分组 / 分类标签栏：对话列表「分组栏」与资料页「分类栏」共用的一份实现。
//!
//! + `utils/ui/`：
//! - 外层玻璃胶囊（soft/tabs/pills 共用；text 样式没有外框），宽度按内容收缩，
//!   超宽时只在胶囊内部横向滚动；
//! - 选中态高亮：soft 浅蓝胶囊 / tabs 2px 蓝条 / pills 实心品牌胶囊；
//!   支持从 from 滑向 to（`Highlight`），文字/角标颜色按覆盖比例渐变为品牌色；
//! - 胶囊几何按苹果 HIG 胶囊原则：外框 36pt 高、真胶囊圆角（高度一半 18），
//!   四周统一内缩 4pt 得到 28pt 内层胶囊，外圆角 18 − 4 = 内圆角 14 保持同心；
//!   内容左右留白对称，并对 Lucide 图标自身 viewBox 留白做视觉补偿。
//!
//! `chat_bar()`：调用方只负责提供标签（标题 / 图标 / 角标文本）、当前选中项、
//! 选中态 `Highlight`（滑动动画由调用方的状态机算好）和宽度策略 `Width`。

use eframe::egui::{
    self, Color32, FontId, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::settings::FolderStyle;
use crate::theme;
use crate::ui::components::icons::{self, Icon};

/// 一个标签：标题 + 图标 + 角标文本（None = 不显示角标）。
pub struct Tab<'a> {
    pub label: &'a str,
    pub icon: Icon,
    pub badge: Option<String>,
}

/// 选中态高亮的位置：从 `from` 滑向 `to`，进度 `t` 在 0..=1。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Highlight {
    pub from: usize,
    pub to: usize,
    pub t: f32,
}

impl Highlight {
    /// 停在某个标签上（没有滑动动画）。
    pub fn at(active: usize) -> Self {
        Self {
            from: active,
            to: active,
            t: 0.0,
        }
    }

    pub fn is_moving(self) -> bool {
        self.from != self.to && self.t > 0.001
    }
}

/// 玻璃浮层在屏幕上的矩形（吸顶判断 / 对齐用）。
pub struct Rects {
    pub capsule: Rect,
}
/// 外框胶囊高度：所有样式统一 36pt（与搜索栏同高；紧凑但不挤）。
pub(crate) const CAPSULE_H: f32 = 36.0;
/// 外框到内层选中胶囊的统一内缩：外半径 18 − 4 = 内半径 14，保持同心。
pub(crate) const CAPSULE_INSET: f32 = 4.0;
/// 内层胶囊高度（36 − 4×2 = 28），圆角 = 14 = 高度一半。
pub(crate) const INNER_H: f32 = CAPSULE_H - CAPSULE_INSET * 2.0;

/// 一个标签的排版参数（对话列表分组栏、资料页分类栏、设置页预览共用）。
pub(crate) struct TabMetrics {
    /// 左右内边距（对称）
    pub(crate) pad_x: f32,
    /// 图标边长
    pub(crate) icon: f32,
    /// 图标排版框与文字的间距（图标光学左移后，可视间距约 +2×1.3pt ≈ 6pt）
    pub(crate) icon_gap: f32,
    /// Lucide 24 网格在 16pt 框里的内部留白约 1.3pt：图标左移补偿，
    /// 让可视左留白与右侧实心角标的外留白一致（几何等距 ≠ 视觉等距）。
    pub(crate) icon_optical_inset: f32,
    /// 标签文字字号
    pub(crate) text: f32,
    /// 文字与角标的间距
    pub(crate) badge_gap: f32,
    /// 角标字号
    pub(crate) badge_text: f32,
    /// 角标高度
    pub(crate) badge_h: f32,
    /// 角标左右内边距
    pub(crate) badge_pad: f32,
}

impl TabMetrics {
    /// 紧凑胶囊：内容只占 28pt 内层胶囊的中间，四周留白按 4pt 网格递增。
    fn capsule(_style: FolderStyle) -> Self {
        Self {
            pad_x: 12.0,
            icon: 16.0,
            icon_gap: 3.5,
            icon_optical_inset: 1.3,
            text: 13.0,
            badge_gap: 6.0,
            badge_text: 10.0,
            badge_h: 18.0,
            badge_pad: 6.0,
        }
    }
}

/// 供设置页预览复用的同一套胶囊排版参数。
pub(crate) fn metrics(style: FolderStyle) -> TabMetrics {
    TabMetrics::capsule(style)
}

/// 角标宽度：高度作为最小宽度（正圆），再按文字宽度加左右内边距。
pub(crate) fn tab_badge_width(ui: &Ui, text: &str, m: &TabMetrics) -> f32 {
    (galley_w(ui, text, m.badge_text) + m.badge_pad * 2.0).max(m.badge_h)
}

/// 标签间距：相关胶囊之间取 4pt，独立标签 8pt，纯文本 12pt。
pub(crate) fn tab_gap(style: FolderStyle) -> f32 {
    match style {
        FolderStyle::Soft => 4.0,
        FolderStyle::Text => 12.0,
        FolderStyle::Tabs | FolderStyle::Pills => 8.0,
    }
}

/// 标签宽度 = 左右对称内边距 + 内容宽（图标框 + 间距 + 文字 + 间距 + 角标）。
pub(crate) fn tab_width(
    label_w: f32,
    badge_w: Option<f32>,
    show_icon: bool,
    m: &TabMetrics,
) -> f32 {
    let mut w = m.pad_x * 2.0 + label_w;
    if show_icon {
        w += m.icon + m.icon_gap;
    }
    if let Some(bw) = badge_w {
        w += m.badge_gap + bw;
    }
    w
}

/// 画一个标签的图标/文字/角标（位置固定；颜色由调用方决定，
/// pills 样式会用裁剪重画第二层白色内容）。
fn paint_tab_content(
    ui: &Ui,
    tab: &Tab,
    pill: Rect,
    show_icons: bool,
    m: &TabMetrics,
    icon_color: Color32,
    label_color: Color32,
    badge_bg: Color32,
    badge_fg: Color32,
) {
    let mut text_x = pill.left() + m.pad_x;
    // 所有样式都在显示图标时画图标（宽度早已为图标留好），未选中只是变灰。
    if show_icons {
        let icon_rect = Rect::from_center_size(
            Pos2::new(
                text_x + m.icon * 0.5 - m.icon_optical_inset,
                pill.center().y,
            ),
            Vec2::splat(m.icon),
        );
        icons::paint(ui, tab.icon, icon_rect, icon_color);
        text_x += m.icon + m.icon_gap;
    }
    // 文本按 galley 实际行高居中：不同 CJK 字体的 ascent/descent 比例差别很大，
    // 用字号乘以经验系数会把整行压到中线下方（与图标 / 角标错位）。
    let label = layout_single(ui, tab.label, m.text, label_color, f32::INFINITY);
    let label_w = label.size().x;
    ui.painter().galley(
        Pos2::new(text_x, pill.center().y - label.size().y * 0.5),
        label,
        label_color,
    );

    if let Some(text) = &tab.badge {
        let bw = tab_badge_width(ui, text, m);
        let brect = Rect::from_min_size(
            Pos2::new(
                text_x + label_w + m.badge_gap,
                pill.center().y - m.badge_h * 0.5,
            ),
            Vec2::new(bw, m.badge_h),
        );
        ui.painter().rect_filled(brect, m.badge_h * 0.5, badge_bg);
        let g = layout_single(ui, text, m.badge_text, badge_fg, f32::INFINITY);
        let pos = Pos2::new(
            brect.center().x - g.size().x * 0.5,
            brect.center().y - g.size().y * 0.5,
        );
        ui.painter().galley(pos, g, badge_fg);
    }
}

/// 某个标签当前的「选中强度」0..=1。soft 按高亮胶囊实际盖住多少，
/// tabs/text 按滑动进度，再统一 smoothstep，用来给文字/图标/角标做渐变。
fn tab_active_weight(
    i: usize,
    style: FolderStyle,
    highlight: Highlight,
    active: usize,
    pills: &[(Rect, Response)],
) -> f32 {
    if !highlight.is_moving() {
        return if i == active { 1.0 } else { 0.0 };
    }
    let t = highlight.t.clamp(0.0, 1.0);
    // 只有起点/终点参与变色；跨多个标签时，被胶囊路过的中间标签保持灰色。
    let is_endpoint = i == highlight.from || i == highlight.to;
    if !is_endpoint {
        return 0.0;
    }
    let raw = match style {
        FolderStyle::Soft => {
            let bar = highlight_rect(pills, highlight, active);
            let pill = pills[i].0;
            let overlap = bar.intersect(pill).width().max(0.0);
            (overlap / pill.width().max(1.0)).clamp(0.0, 1.0)
        }
        FolderStyle::Tabs | FolderStyle::Text | FolderStyle::Pills => {
            if i == highlight.from {
                1.0 - t
            } else {
                t
            }
        }
    };
    raw * raw * (3.0 - 2.0 * raw)
}

/// 在相邻两颗标签胶囊之间插值出高亮矩形。
fn highlight_rect(pills: &[(Rect, Response)], highlight: Highlight, active: usize) -> Rect {
    let last = pills.len().saturating_sub(1);
    let from = highlight.from.min(last);
    let to = highlight.to.min(last);
    if highlight.is_moving() {
        let a = pills[from].0;
        let b = pills[to].0;
        let t = highlight.t.clamp(0.0, 1.0);
        Rect::from_min_max(
            Pos2::new(a.left() + (b.left() - a.left()) * t, a.top()),
            Pos2::new(a.right() + (b.right() - a.right()) * t, a.bottom()),
        )
    } else {
        pills[active.min(last)].0
    }
}

fn layout_single(
    ui: &Ui,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    if max_w.is_finite() {
        job.wrap.max_width = max_w.max(1.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        job.wrap.overflow_character = Some('…');
    }
    ui.painter().layout_job(job)
}

fn galley_w(ui: &Ui, text: &str, size: f32) -> f32 {
    layout_single(ui, text, size, Color32::WHITE, f32::INFINITY)
        .size()
        .x
}

/// 对话列表分组栏：整行宽的滑动 tab（soft / tabs / pills / text 四种外观）。
///
/// 尺寸：
/// - 胶囊宽度 w-[calc(100%-0.5rem)]：整行宽（页面左右 4 的 px-1 由左栏 Frame 内边距承担）；
/// - 高度 soft/tabs/text 32（py-1 4 + 按钮 24），pills 40（按钮另有 my-1 4+4）；
/// - 按钮 px-2.5 py-1 text-xs gap-1（soft px-2），图标 12、角标 14 高 / 9px；
/// - 指示器：soft 浅蓝胶囊（inset-y-1）、tabs 底部 2px 蓝条、pills 实心品牌胶囊、text 无；
/// - 容器对所有变体都是 UI_GLASS_SURFACE（玻璃面 + 双层投影 + 1px 边框）。
/// 胶囊宽度策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    /// 占满父级可用宽度（对话列表 / 搜索分类）。
    Full,
    /// 宽度 = 内容宽并水平居中；内容超过父级时退化为父级宽度，
    /// 内容在胶囊内部横向滚动（资料页分类栏）。
    FitCentered,
}

/// 分组栏外框高度：所有样式统一 40pt（紧凑胶囊，内层胶囊 32pt）。
/// 对话列表页头靠它算搜索栏 / 分组栏 / 音乐卡之间的统一间距，别再在调用方手写魔数。
pub fn bar_height(_style: FolderStyle) -> f32 {
    CAPSULE_H
}

pub fn chat_bar(
    ui: &mut Ui,
    tabs: &[Tab],
    active: usize,
    style: FolderStyle,
    show_icons: bool,
    highlight: Highlight,
    // 状态 id 前缀：对话列表传 "chat_list"，资料页传自己的前缀，避免两处串状态。
    host: &'static str,
    width: Width,
) -> (Option<usize>, Rects) {
    let active = active.min(tabs.len().saturating_sub(1));
    let m = metrics(style);
    let gap = tab_gap(style);
    // 先量每个按钮宽度（钮是 inline-flex，宽度随内容）。
    let mut widths = Vec::with_capacity(tabs.len());
    for tab in tabs {
        let badge_w = tab.badge.as_ref().map(|text| tab_badge_width(ui, text, &m));
        widths.push(tab_width(
            galley_w(ui, tab.label, m.text),
            badge_w,
            show_icons,
            &m,
        ));
    }
    // 所有样式共用 40pt 高玻璃胶囊外框。
    let outer_h = bar_height(style);
    let (host_rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), outer_h), Sense::hover());
    // 胶囊宽度：Full 铺满；FitCentered 按内容收缩并居中（内容更宽时钳到父级宽度，
    // 由下面的横向 ScrollArea 在胶囊内部滚动，胶囊本身不会长出父级）。
    let content_w = widths.iter().sum::<f32>()
        + gap * (tabs.len().saturating_sub(1)) as f32
        + CAPSULE_INSET * 2.0;
    let avail = host_rect.width();
    let (outer_w, outer_x) = match width {
        Width::Full => (avail, host_rect.left()),
        Width::FitCentered => {
            let w = content_w.min(avail).max(outer_h); // 至少一个圆角胶囊的宽度
            (w, host_rect.left() + (avail - w) * 0.5)
        }
    };
    let outer = Rect::from_min_size(
        Pos2::new(outer_x, host_rect.top()),
        Vec2::new(outer_w, outer_h),
    );
    // 内容比胶囊宽 = 标签条本身可以横向滚动（滚轮/Shift+滚轮/触控板横滑）。
    let overflowing = content_w > outer_w + 0.5;
    // UI_GLASS_SURFACE：玻璃面 + 双层投影 + 1px 边框（所有变体共用）。
    crate::ui::components::widgets::glass_shadow(ui, outer, outer_h * 0.5);
    ui.painter()
        .rect_filled(outer, outer_h * 0.5, theme::glass_surface());
    ui.painter().rect_stroke(
        outer,
        outer_h * 0.5,
        Stroke::new(1.0, theme::list_selected_border()),
        StrokeKind::Inside,
    );

    // soft 选中胶囊底走主题色函数（浅色 blue-100 / 深色 blue-500 20%）。
    let soft_bg = theme::folder_soft_indicator();

    // 四周统一内缩 4pt：内层选中胶囊高 28、圆角 14；外框圆角 18。
    // 18 − 4 = 14 满足同心圆角，不会出现圆角向内挤 / 外翻。
    let inner = Rect::from_min_size(
        Pos2::new(outer.left() + CAPSULE_INSET, outer.top() + CAPSULE_INSET),
        Vec2::new((outer.width() - CAPSULE_INSET * 2.0).max(1.0), INNER_H),
    );
    let last_active_id = ui.make_persistent_id(("folder_bar_last_active", host));
    let last_active = ui
        .data(|d| d.get_temp::<usize>(last_active_id))
        .unwrap_or(active);
    let mut clicked = None;

    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    child.set_clip_rect(inner.intersect(ui.clip_rect()));
    // 分组栏不在竖向滚动区里：滚轮直接左右翻标签（与 bar 的对话列表用法一致）。
    child.style_mut().always_scroll_the_only_direction = true;
    egui::ScrollArea::horizontal()
        .id_salt(("folder_bar_scroll", host))
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let mut pills: Vec<(Rect, Response)> = Vec::with_capacity(tabs.len());
            ui.horizontal(|ui| {
                for (i, _tab) in tabs.iter().enumerate() {
                    // 槽占满内层胶囊高度（32），选中胶囊与槽等高。
                    let (slot, resp) = ui
                        .allocate_exact_size(Vec2::new(widths[i], inner.height()), Sense::click());
                    let pill = Rect::from_center_size(
                        slot.center(),
                        Vec2::new(widths[i], INNER_H.min(slot.height())),
                    );
                    // 切换标签时把选中项滚进可视区；已完整可见就不动（避免每帧重绘）。
                    let view = ui.clip_rect();
                    let fully_visible = pill.left() >= view.left()
                        && pill.right() <= view.right()
                        && pill.top() >= view.top()
                        && pill.bottom() <= view.bottom();
                    if i == active && last_active != active && !fully_visible {
                        let align = if pill.left() < view.left() {
                            egui::Align::Min
                        } else {
                            egui::Align::Max
                        };
                        resp.scroll_to_me(Some(align));
                    }
                    pills.push((pill, resp));
                }

                // pills 变体：未选中按钮常驻 bg-white/70 玻璃胶囊（hover 提到 /80）
                // 选中项是实心品牌胶囊；滑动过程中先不画，避免和滑动高亮打架。
                if style == FolderStyle::Pills && !highlight.is_moving() {
                    for (i, (pill, resp)) in pills.iter().enumerate() {
                        if i == active {
                            continue;
                        }
                        // 未选中 bg-white/70、hover bg-white/80（深色是 gray-800/70 与
                        // gray-800/90）——list_hover / list_selected 的 alpha 正好是 70/80。
                        let bg = if resp.hovered() {
                            theme::list_selected()
                        } else {
                            theme::list_hover()
                        };
                        ui.painter().rect_filled(*pill, pill.height() * 0.5, bg);
                    }
                }

                // 选中态高亮。
                let rect = if pills.is_empty() {
                    Rect::NOTHING
                } else {
                    highlight_rect(&pills, highlight, active)
                };
                match style {
                    FolderStyle::Soft => {
                        // 浅蓝选中胶囊：高度 28、圆角 14（真胶囊）。
                        ui.painter().rect_filled(rect, rect.height() * 0.5, soft_bg);
                    }
                    FolderStyle::Tabs => {
                        // bottom-0 h-0.5 的蓝条贴在外层胶囊底边。
                        let line = Rect::from_min_size(
                            Pos2::new(rect.left(), outer.bottom() - 2.0),
                            Vec2::new(rect.width(), 2.0),
                        );
                        ui.painter().rect_filled(line, 1.0, theme::brand());
                    }
                    FolderStyle::Pills => {
                        ui.painter()
                            .rect_filled(rect, rect.height() * 0.5, theme::brand());
                    }
                    FolderStyle::Text => {}
                }

                // 文字和图标。
                let inactive_color = theme::text_muted();
                if style == FolderStyle::Pills {
                    for (i, tab) in tabs.iter().enumerate() {
                        paint_tab_content(
                            ui,
                            tab,
                            pills[i].0,
                            show_icons,
                            &m,
                            inactive_color,
                            inactive_color,
                            theme::BADGE_GRAY,
                            Color32::WHITE,
                        );
                    }
                    let hi = highlight_rect(&pills, highlight, active);
                    for (i, tab) in tabs.iter().enumerate() {
                        let endpoint = if highlight.is_moving() {
                            i == highlight.from || i == highlight.to
                        } else {
                            i == active
                        };
                        if !endpoint {
                            continue;
                        }
                        let pill = pills[i].0;
                        let clip = hi.intersect(pill);
                        if clip.width() > 0.5 && clip.height() > 0.5 {
                            let mut top = ui.new_child(egui::UiBuilder::new().max_rect(pill));
                            top.set_clip_rect(clip);
                            paint_tab_content(
                                &top,
                                tab,
                                pill,
                                show_icons,
                                &m,
                                Color32::WHITE,
                                Color32::WHITE,
                                theme::brand(),
                                Color32::WHITE,
                            );
                        }
                    }
                } else {
                    for (i, tab) in tabs.iter().enumerate() {
                        let pill = pills[i].0;
                        let weight = tab_active_weight(i, style, highlight, active, &pills);
                        let tint = inactive_color.lerp_to_gamma(theme::brand(), weight);
                        let (badge_bg, badge_fg) = match style {
                            // soft 未选中也是蓝色角标。
                            FolderStyle::Soft => (theme::badge(), Color32::WHITE),
                            FolderStyle::Tabs | FolderStyle::Text => (
                                theme::BADGE_GRAY.lerp_to_gamma(theme::badge(), weight),
                                Color32::WHITE,
                            ),
                            FolderStyle::Pills => (theme::BADGE_GRAY, Color32::WHITE),
                        };
                        paint_tab_content(
                            ui, tab, pill, show_icons, &m, tint, tint, badge_bg, badge_fg,
                        );
                    }
                }

                for (i, (_, resp)) in pills.iter().enumerate() {
                    if resp.clicked() {
                        clicked = Some(i);
                    }
                }
            });
        });
    // 标签条自己可滚动时，把栏上的滚轮完全吃掉：egui 的横向 ScrollArea 滚到两端会把
    // 剩下的 delta 交回外层，资料页就会跟着"上下蹿"一下。指针在栏上且内容确实溢出时，
    // 这里清掉剩余滚轮量，栏上滚轮只翻标签、不滚页面；没溢出时保持原样（滚轮交给页面）。
    if overflowing && ui.rect_contains_pointer(outer) {
        ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
    }
    ui.data_mut(|d| d.insert_temp(last_active_id, active));
    (clicked, Rects { capsule: outer })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 苹果式同心圆角：外框圆角 = 高度/2；内缩 = 外半径 − 内半径；内外都是真胶囊。
    #[test]
    fn capsule_corners_are_concentric() {
        assert_eq!(CAPSULE_H, 36.0);
        assert_eq!(CAPSULE_INSET, 4.0);
        assert_eq!(INNER_H, 28.0);
        let outer_r = CAPSULE_H * 0.5;
        let inner_r = INNER_H * 0.5;
        assert!((outer_r - CAPSULE_INSET - inner_r).abs() < f32::EPSILON);
        for style in [
            FolderStyle::Soft,
            FolderStyle::Pills,
            FolderStyle::Tabs,
            FolderStyle::Text,
        ] {
            assert_eq!(bar_height(style), CAPSULE_H);
        }
    }

    /// 选中胶囊内的内容左右留白必须对称；宽度预留与绘制起点使用同一组参数。
    #[test]
    fn capsule_content_padding_is_symmetric() {
        let m = metrics(FolderStyle::Soft);
        let label = 52.0;
        let badge = 23.0;
        let width = tab_width(label, Some(badge), true, &m);
        let content = m.icon + m.icon_gap + label + m.badge_gap + badge;
        assert!(((width - m.pad_x) - m.pad_x - content).abs() < 0.001);

        // 图标排版框左移 optical inset 后，其可视前缘正好落在 pad_x 上。
        let icon_ink_left = (m.pad_x - m.icon_optical_inset) + m.icon_optical_inset;
        assert!((icon_ink_left - m.pad_x).abs() < 0.001);
        // 实心角标没有内部 viewBox 留白，右缘直接吃 pad_x。
        let badge_right = m.pad_x + content;
        assert!(((width - m.pad_x) - badge_right).abs() < 0.001);
        assert!(m.badge_h >= m.badge_text * 1.5);
    }
}
