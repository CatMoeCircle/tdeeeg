//! 可复用的通用控件：设置卡片 / 设置行 / 开关 / 分段控件 / 头像 / 加载指示器 / 空态。
//!
//! 约定（见 AGENTS.md 开发注意事项）：
//! - 新页面尽量用这里的组件组合，不要在页面里重复手画同一类控件；
//! - 文字统一走 text()，保持字号/颜色来源一致；
//! - 头像统一走 avatar()，加载统一走 spinner_at()，保证全客户端观感一致。

use eframe::egui::{
    self, Color32, FontId, Pos2, Rect, Response, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Ui, Vec2,
};

use crate::store::models::AvatarPhoto;
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::icons::{self, Icon};

// ── 基础绘制 ────────────────────────────────────────────────

/// 画一行单行文字，返回宽度。
///
/// emoji 走 Apple Color Emoji（assets/apple.ttf 的彩色位图）逐段混排
/// 其余字符仍用系统字体；见 `ui::components::emoji::paint_text`。
/// 不翻译的单行文字（开发者选项等内部调试页专用）。
///
/// `text` 会自动 `tr_own`；开发者选项按 H9 要求文案硬编码、不接翻译键，
/// 所以那边一律用这个版本，连查表都不做。
pub fn raw_text(ui: &Ui, pos: Pos2, content: &str, size: f32, color: Color32) -> f32 {
    crate::ui::components::emoji::paint_text(ui, pos, content, size, color)
}

pub fn text(ui: &Ui, pos: Pos2, content: &str, size: f32, color: Color32) -> f32 {
    // release 构建不需要原文（标记代码整段编不进去），用 cfg 避免 unused 警告。
    #[cfg(debug_assertions)]
    let original = content;
    let content = crate::i18n::tr_own(content);
    let width = crate::ui::components::emoji::paint_text(ui, pos, &content, size, color);
    // debug：没走到任何语言包的文案画一条橙色下划线（悬停显示调用点），
    // 对应egui 调试模式下标记 ID 冲突红框的思路。整段只在 debug 构建编译。
    #[cfg(debug_assertions)]
    if crate::i18n::debug::enabled() {
        // 只画下划线，不挂悬停气泡：文字是 `layout_no_wrap` 画出来的，没有自己的
        // Response，若给每条都叠一个 Sense::hover 隐形矩形，鼠标附近会同时弹出几十个
        // tooltip 把界面糊住。文案原文 + 调用点统一看右下角的汇总面板。
        // 颜色按「有没有非 TDLib 的译文」判定，与当前界面语言无关：
        // 红色 = 源码硬编码，黄色 = 有 /自有表条目但没走语言包 key。
        if let Some(kind) = crate::i18n::debug::kind_of(original) {
            paint_missing_marker(ui, pos, width, size, kind);
        }
    }
    width
}

/// 左对齐单行文字，按实际 galley 高度在 `center_y` 上垂直居中，返回绘制宽度。
///
/// 胶囊 / 按钮里的文字不能写死 `center.y - 7.0`：不同字号的行高不同，固定偏移会让
/// 文字整体偏低（与同行的圆形图标、加号错位）。
pub fn text_left_vcenter(
    ui: &Ui,
    left: f32,
    center_y: f32,
    content: &str,
    size: f32,
    color: Color32,
) -> f32 {
    let translated = crate::i18n::tr_own(content);
    let height = ui
        .painter()
        .layout_no_wrap(translated, FontId::proportional(size), color)
        .size()
        .y;
    text(
        ui,
        Pos2::new(left, center_y - height * 0.5),
        content,
        size,
        color,
    )
}

/// 按最大宽度自动换行的文字 galley（内容先走 `tr_own`，与 `text` 同口径）。
///
/// `break_anywhere` 让长 URL / API Key 这类没有空格的串也能在容器内折行，不会像
/// `layout_no_wrap` 那样直接溢出卡片被裁掉。调用方用 `galley.size().y` 决定行高。
pub fn wrap_galley(
    ui: &Ui,
    content: &str,
    size: f32,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let content = crate::i18n::tr_own(content);
    wrap_galley_raw(ui, &content, size, color, max_width)
}

/// 已翻译文案的换行 galley（动态拼接的字符串走这里，避免二次翻译）。
pub fn wrap_galley_raw(
    ui: &Ui,
    content: &str,
    size: f32,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(
        content.to_owned(),
        FontId::proportional(size),
        color,
        max_width.max(8.0),
    );
    // 默认按词 / CJK 字形边界折行（不会把 "AI"、"API" 这类英文词从中间劈开）；
    // epaint 在没有词边界可用时会回落到任意字符断行，长 URL / Key 仍不会溢出。
    job.wrap.break_anywhere = false;
    ui.painter().layout_job(job)
}

/// 画 `wrap_galley` / `wrap_galley_raw` 排好的换行文字（同时补 emoji 彩色位图），返回高度。
pub fn paint_wrapped(
    ui: &Ui,
    pos: Pos2,
    galley: &std::sync::Arc<egui::Galley>,
    color: Color32,
) -> f32 {
    ui.painter().galley(pos, galley.clone(), color);
    crate::ui::components::emoji::overlay_galley(ui, galley.as_ref(), pos);
    galley.size().y
}

/// 一段自动换行的文字（单次调用）：按 `max_width` 折行画在 `pos`，返回占用高度。
pub fn wrapped_text(
    ui: &Ui,
    pos: Pos2,
    content: &str,
    size: f32,
    color: Color32,
    max_width: f32,
) -> f32 {
    let galley = wrap_galley(ui, content, size, color, max_width);
    paint_wrapped(ui, pos, &galley, color)
}

/// 给一段已绘制的文字补上「文案键」标记线（调试用，见 `i18n::debug`）。
///
/// 页面自带的自绘 helper（资料页 `profile::paint::paint_text`、各页的
/// `paragraph` / `label` 等）不走 `widgets::text`，在它们的绘制出口统一调这个，
/// 这样提示线不会因为换了 helper 就丢。
#[cfg(debug_assertions)]
pub fn paint_i18n_marker(ui: &Ui, pos: Pos2, text: &str, width: f32, size: f32) {
    if !crate::i18n::debug::enabled() {
        return;
    }
    if let Some(kind) = crate::i18n::debug::kind_of(text) {
        paint_missing_marker(ui, pos, width, size, kind);
    }
}

/// release 构建下是空实现，调用点不用到处写 cfg。
#[cfg(not(debug_assertions))]
pub fn paint_i18n_marker(_ui: &Ui, _pos: Pos2, _text: &str, _width: f32, _size: f32) {}

/// 未接翻译键的文案下划线（调试用，见 `i18n::debug`；只在 debug 构建编译）。
///
/// 红色 = 源码里的硬编码（压根没走翻译），黄色 = 走了翻译但没命中 TDLib 语言包 key。
#[cfg(debug_assertions)]
fn paint_missing_marker(ui: &Ui, pos: Pos2, width: f32, size: f32, kind: crate::i18n::debug::Kind) {
    let y = pos.y + size + 1.0;
    ui.painter().line_segment(
        [Pos2::new(pos.x, y), Pos2::new(pos.x + width, y)],
        egui::Stroke::new(1.0, marker_color(kind)),
    );
}

/// 标记色：硬编码用红，未用 TDLib 键用黄。
#[cfg(debug_assertions)]
fn marker_color(kind: crate::i18n::debug::Kind) -> Color32 {
    match kind {
        crate::i18n::debug::Kind::Hardcoded => Color32::from_rgb(0xe5, 0x39, 0x35),
        crate::i18n::debug::Kind::NonTdlib => Color32::from_rgb(0xf5, 0xb5, 0x00),
        // 绿色 = 用了 TDLib 语言包键（正确状态）；画出来是为了对照「哪些已经接好」。
        crate::i18n::debug::Kind::Tdlib => Color32::from_rgb(0x1e, 0xa5, 0x4a),
    }
}

/// 给玻璃面画投影（两层 box-shadow）。
/// 必须在填充之前调用，阴影画在底色底下。
pub fn glass_shadow(ui: &Ui, rect: Rect, radius: impl Into<egui::CornerRadius>) {
    let radius: egui::CornerRadius = radius.into();
    for shadow in theme::glass_shadow_layers() {
        ui.painter().add(shadow.as_shape(rect, radius));
    }
}

/// 悬停态的小投影，画在悬停/选中行底下。
pub fn hover_shadow(ui: &Ui, rect: Rect, radius: impl Into<egui::CornerRadius>) {
    let radius: egui::CornerRadius = radius.into();
    ui.painter()
        .add(theme::hover_shadow().as_shape(rect, radius));
}

/// 二级页面头部：返回圆钮 + 18px 标题 + 底部分隔线（页面框架）。
pub fn back_title(ui: &mut Ui, title: &str) -> bool {
    // Android 竖屏无顶部栏：状态栏高度计入页头顶部，返回钮 / 标题落在状态栏下沿。
    let top_safe = crate::ui::top_safe_inset(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 56.0 + top_safe),
        Sense::hover(),
    );
    let content_top = rect.top() + top_safe;
    let cy = (content_top + rect.bottom() - 1.0) * 0.5;
    let back = Rect::from_center_size(Pos2::new(rect.left() + 16.0 + 16.0, cy), Vec2::splat(32.0));
    let resp = ui.interact(back, ui.scope_id().with("page_back"), Sense::click());
    if resp.hovered() {
        ui.painter()
            .circle_filled(back.center(), 16.0, theme::list_hover());
    }
    paint_chevron_left(ui, back.shrink(9.0), theme::text_muted());
    text(
        ui,
        Pos2::new(rect.left() + 16.0 + 32.0 + 10.0, cy - 11.0),
        title,
        18.0,
        theme::text_primary(),
    );
    let line = Rect::from_min_size(
        Pos2::new(rect.left(), rect.bottom() - 1.0),
        Vec2::new(rect.width(), 1.0),
    );
    ui.painter().rect_filled(line, 0.0, theme::divider());
    resp.clicked()
}

fn paint_chevron_left(ui: &Ui, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.28;
    let stroke = Stroke::new(1.8, color);
    ui.painter().line_segment(
        [Pos2::new(c.x + s, c.y - s), Pos2::new(c.x - s, c.y)],
        stroke,
    );
    ui.painter().line_segment(
        [Pos2::new(c.x - s, c.y), Pos2::new(c.x + s, c.y + s)],
        stroke,
    );
}

// ── 设置行 ──────────────────────────────────────────────────

/// 一行设置项：可选图标（可带彩色方块底）+ 标题 + 副标题 + 右侧控件 + chevron。
pub fn settings_row(
    ui: &mut Ui,
    icon: Option<Icon>,
    tile: Option<Color32>,
    title: &str,
    subtitle: Option<&str>,
    chevron: bool,
    highlight: bool,
    right_w: f32,
    right: impl FnOnce(&mut Ui),
) -> Response {
    // 设置行的标题 / 副标题在这里过翻译表：调用方常直接传中文常量，而下面走的是
    // paint_truncated（它不翻译，也用于会话标题等用户数据，不能在那里加）。
    let title = crate::i18n::tr_own(title);
    let subtitle = subtitle.map(crate::i18n::tr_own);
    let width = ui.available_width();
    // 标题 / 副标题按可用宽度自动换行（不再单行省略）：窄屏和长文案不会被截断。
    let left_pad = 10.0 + if icon.is_some() { 42.0 } else { 0.0 };
    let chevron_w = if chevron { 26.0 } else { 0.0 };
    let right_edge = width - 8.0 - chevron_w;
    let text_max = (right_edge - right_w - left_pad - 8.0).max(40.0);
    let title_galley = wrap_galley_raw(ui, &title, 14.0, theme::text_primary(), text_max);
    let subtitle_galley = subtitle
        .as_deref()
        .map(|text| wrap_galley_raw(ui, text, 11.5, theme::text_faint(), text_max));
    let text_h = title_galley.size().y
        + subtitle_galley
            .as_ref()
            .map_or(0.0, |galley| 2.0 + galley.size().y);
    let height = (text_h + 20.0).max(if subtitle_galley.is_some() { 54.0 } else { 46.0 });
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if highlight {
        ui.painter().rect_filled(rect, 10.0, theme::selected_bg());
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 10.0, theme::list_hover());
    }

    let mut left = rect.left() + 10.0;
    if let Some(icon) = icon {
        let center = Pos2::new(left + 15.0, rect.center().y);
        if let Some(bg) = tile {
            ui.painter()
                .rect_filled(Rect::from_center_size(center, Vec2::splat(30.0)), 8.0, bg);
            icons::paint(
                ui,
                icon,
                Rect::from_center_size(center, Vec2::splat(18.0)),
                Color32::WHITE,
            );
        } else {
            icons::paint(
                ui,
                icon,
                Rect::from_center_size(center, Vec2::splat(20.0)),
                theme::text_muted(),
            );
        }
        left += 42.0;
    }

    let right_x = rect.right() - 8.0 - chevron_w;

    // 右侧控件区（只有需要时才预留宽度，避免把标题挤成省略号）
    let right_rect = Rect::from_min_max(
        Pos2::new((right_x - right_w).max(left), rect.top() + 7.0),
        Pos2::new(right_x, rect.bottom() - 7.0),
    );
    if right_w > 0.0 {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(right_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        right(&mut child);
    } else {
        let _ = right;
    }

    let top = rect.center().y - text_h * 0.5;
    paint_wrapped(
        ui,
        Pos2::new(left, top),
        &title_galley,
        theme::text_primary(),
    );
    if let Some(galley) = &subtitle_galley {
        paint_wrapped(
            ui,
            Pos2::new(left, top + title_galley.size().y + 2.0),
            galley,
            theme::text_faint(),
        );
    }

    if chevron {
        icons::paint(
            ui,
            Icon::ChevronRight,
            Rect::from_center_size(
                Pos2::new(rect.right() - 16.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::text_faint(),
        );
    }
    resp
}

// ── 头像 / 图标 + 标题的列表行 ─────────────────────────────

/// 列表行高度（+ 36px 头像 = 56）。
const AVATAR_ROW_HEIGHT: f32 = 56.0;
/// 行内头像边长。
const AVATAR_ROW_SIDE: f32 = 36.0;

/// 列表行左侧的前缀：真实头像或灰圆底图标。
pub enum RowLeading<'a> {
    /// 头像：照片优先，没有照片按 accent 画渐变 + 首字母（`avatars::paint`）。
    Avatar {
        title: &'a str,
        accent: u8,
        photo: Option<&'a AvatarPhoto>,
    },
    /// 灰圆底 + 图标（放 Ban 之类的图标）。
    Icon(Icon),
}

/// 「头像 / 图标 + 标题」的列表行。
///
/// 选中行：主题色描边 + 浅主题色底 + 右侧 16pt Check。
pub fn avatar_row(
    ui: &mut Ui,
    id: &str,
    leading: RowLeading<'_>,
    title: &str,
    selected: bool,
) -> Response {
    avatar_row_with_subtitle(ui, id, leading, title, None, selected)
}

/// 同上，额外在标题下方画一行副标题（个人频道列表用来显示订阅者数量）。
pub fn avatar_row_with_subtitle(
    ui: &mut Ui,
    id: &str,
    leading: RowLeading<'_>,
    title: &str,
    subtitle: Option<&str>,
    selected: bool,
) -> Response {
    let width = ui.available_width();
    let height = if subtitle.is_some() {
        AVATAR_ROW_HEIGHT + 10.0
    } else {
        AVATAR_ROW_HEIGHT
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    // 稳定 id：列表顺序变化时点击热区不会串行（auto id 会跟着位置漂移）。
    let resp = ui.interact(
        rect,
        ui.make_persistent_id(("avatar_row", id)),
        Sense::click(),
    );
    let radius = 12.0;
    let fill = if selected {
        theme::selected_bg()
    } else if resp.hovered() {
        theme::list_hover()
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, radius, fill);
    }
    let border = if selected {
        theme::brand()
    } else {
        theme::divider()
    };
    ui.painter()
        .rect_stroke(rect, radius, Stroke::new(1.0, border), StrokeKind::Inside);

    let avatar_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 12.0 + AVATAR_ROW_SIDE * 0.5, rect.center().y),
        Vec2::splat(AVATAR_ROW_SIDE),
    );
    match leading {
        RowLeading::Avatar {
            title: name,
            accent,
            photo,
        } => {
            crate::ui::components::avatars::paint_account(
                ui,
                avatar_rect,
                name,
                accent,
                photo,
                false,
                100,
                false,
                Priority::High,
            );
        }
        RowLeading::Icon(icon) => {
            ui.painter().circle_filled(
                avatar_rect.center(),
                AVATAR_ROW_SIDE * 0.5,
                theme::blend(theme::card_bg(), theme::text_primary(), 0.06),
            );
            icons::paint(
                ui,
                icon,
                Rect::from_center_size(avatar_rect.center(), Vec2::splat(18.0)),
                theme::text_muted(),
            );
        }
    }

    let check_w = if selected { 16.0 + 12.0 } else { 0.0 };
    let text_left = avatar_rect.right() + 12.0;
    let text_max = (rect.right() - 12.0 - check_w - text_left).max(40.0);
    let title_y = match subtitle {
        Some(_) => rect.center().y - 15.0,
        None => rect.center().y - 9.0,
    };
    paint_truncated(
        ui,
        Pos2::new(text_left, title_y),
        title,
        14.0,
        theme::text_primary(),
        text_max,
    );
    if let Some(subtitle) = subtitle {
        paint_truncated(
            ui,
            Pos2::new(text_left, title_y + 20.0),
            subtitle,
            12.0,
            theme::text_muted(),
            text_max,
        );
    }
    if selected {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(
                Pos2::new(rect.right() - 12.0 - 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::brand(),
        );
    }
    resp
}

/// 单行省略号绘制（不走 `tr_own`：调用方给的已是最终文案）。
pub fn paint_truncated(ui: &Ui, pos: Pos2, content: &str, size: f32, color: Color32, max_w: f32) {
    let mut job = egui::text::LayoutJob::single_section(
        content.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let g = ui.painter().layout_job(job);
    ui.painter().galley(pos, g, color);
}

/// 带开关的设置行（手动画开关，不依赖嵌套布局，避免在卡片里丢失右侧控件）。
pub fn toggle_row_fixed(
    ui: &mut Ui,
    icon: Option<Icon>,
    title: &str,
    subtitle: Option<&str>,
    value: &mut bool,
) -> bool {
    let before = *value;
    // 同 settings_row：标题 / 副标题在这里过翻译表，paint_truncated 本身不翻译。
    let title = crate::i18n::tr_own(title);
    let subtitle = subtitle.map(crate::i18n::tr_own);
    let width = ui.available_width();
    // 与 settings_row 同口径：标题 / 副标题自动换行，行高随内容增长。
    let left_pad = 12.0 + if icon.is_some() { 34.0 } else { 0.0 };
    let switch_left = width - 12.0 - 38.0;
    let text_max = (switch_left - left_pad - 10.0).max(40.0);
    let title_galley = wrap_galley_raw(ui, &title, 14.0, theme::text_primary(), text_max);
    let subtitle_galley = subtitle
        .as_deref()
        .map(|text| wrap_galley_raw(ui, text, 11.5, theme::text_faint(), text_max));
    let text_h = title_galley.size().y
        + subtitle_galley
            .as_ref()
            .map_or(0.0, |galley| 2.0 + galley.size().y);
    let height = (text_h + 20.0).max(if subtitle_galley.is_some() { 54.0 } else { 46.0 });
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 10.0, theme::list_hover());
    }

    let mut left = rect.left() + 12.0;
    if let Some(icon) = icon {
        icons::paint(
            ui,
            icon,
            Rect::from_center_size(Pos2::new(left + 10.0, rect.center().y), Vec2::splat(20.0)),
            theme::text_muted(),
        );
        left += 34.0;
    }

    let switch_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 12.0 - 19.0, rect.center().y),
        Vec2::new(38.0, 22.0),
    );
    let top = rect.center().y - text_h * 0.5;
    paint_wrapped(
        ui,
        Pos2::new(left, top),
        &title_galley,
        theme::text_primary(),
    );
    if let Some(galley) = &subtitle_galley {
        paint_wrapped(
            ui,
            Pos2::new(left, top + title_galley.size().y + 2.0),
            galley,
            theme::text_faint(),
        );
    }

    // 手动画开关
    let on = *value;
    let bg = if on {
        theme::brand()
    } else {
        off_track_color()
    };
    ui.painter().rect_filled(switch_rect, 11.0, bg);
    let knob_x = if on {
        switch_rect.right() - 11.0
    } else {
        switch_rect.left() + 11.0
    };
    hover_shadow(
        ui,
        Rect::from_center_size(Pos2::new(knob_x, switch_rect.center().y), Vec2::splat(18.0)),
        9.0,
    );
    ui.painter().circle_filled(
        Pos2::new(knob_x, switch_rect.center().y),
        9.0,
        Color32::WHITE,
    );
    // 开关 id 从行自身的分配 id 派生：同一张卡片里出现同名行（如「照片」在私聊/群组/频道各一份）时
    // 不会撞 id（egui 的 ID clash 会在界面上画红框和 "First use of ..." 错误提示）。
    let switch_resp = ui.interact(switch_rect, resp.id.with("toggle_fixed"), Sense::click());
    if switch_resp.clicked() || resp.clicked() {
        *value = !*value;
    }
    before != *value
}

/// 关闭态开关轨道：浅色用 gray-300，深色用 gray-600。
///
/// 必须用不透明 RGB——通道值大于 alpha 的预乘色在浅色底上几乎看不见。
fn off_track_color() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x55, 0x5a, 0x60)
    } else {
        Color32::from_rgb(0xc7, 0xcb, 0xd1)
    }
}

/// iOS 风格开关。
pub fn switch(ui: &mut Ui, value: &mut bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(38.0, 22.0), Sense::click());
    if resp.clicked() {
        *value = !*value;
    }
    let on = *value;
    let bg = if on {
        theme::brand()
    } else {
        off_track_color()
    };
    ui.painter().rect_filled(rect, 11.0, bg);
    let knob_x = if on {
        rect.right() - 11.0
    } else {
        rect.left() + 11.0
    };
    hover_shadow(
        ui,
        Rect::from_center_size(Pos2::new(knob_x, rect.center().y), Vec2::splat(18.0)),
        9.0,
    );
    ui.painter()
        .circle_filled(Pos2::new(knob_x, rect.center().y), 9.0, Color32::WHITE);
    resp
}

/// 分段控件（主题/分组样式等单选）：统一走「品牌实心胶囊」样式（与钱包 Tab 一致）。
/// 返回是否发生切换。
pub fn segmented(ui: &mut Ui, id_salt: &str, selected: &mut usize, labels: &[&str]) -> bool {
    let width = ui.available_width().min(360.0);
    let n = labels.len().max(1) as f32;
    let seg_w = ((width - 4.0) / n).max(40.0);
    // 标签按分段宽度自动换行：供应商协议等长英文标签不再溢出段位互相压字，
    // 控件高度随最高的标签行数增长（单行时 34pt）。
    let label_max = (seg_w - 10.0).max(20.0);
    let mut laid = Vec::with_capacity(labels.len());
    let mut text_h = 0.0_f32;
    for (i, label) in labels.iter().enumerate() {
        let color = if i == *selected {
            theme::on_brand()
        } else {
            theme::text_muted()
        };
        let galley = wrap_galley(ui, label, 12.5, color, label_max);
        text_h = text_h.max(galley.size().y);
        laid.push((galley, color));
    }
    let height = (text_h + 12.0).max(34.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    ui.painter()
        .rect_filled(rect, 10.0, theme::segmented_track());
    ui.painter().rect_stroke(
        rect,
        10.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let mut changed = false;
    for (i, (galley, color)) in laid.into_iter().enumerate() {
        let seg = Rect::from_min_size(
            Pos2::new(rect.left() + 2.0 + seg_w * i as f32, rect.top() + 2.0),
            Vec2::new(seg_w, rect.height() - 4.0),
        );
        let resp = ui.interact(
            seg,
            ui.scope_id().with(("segmented", id_salt, i)),
            Sense::click(),
        );
        let on = i == *selected;
        if on {
            ui.painter().rect_filled(seg, 8.0, theme::brand());
        } else if resp.hovered() {
            ui.painter().rect_filled(seg, 8.0, theme::list_hover());
        }
        let pos = Pos2::new(
            seg.center().x - galley.size().x * 0.5,
            seg.center().y - galley.size().y * 0.5,
        );
        paint_wrapped(ui, pos, &galley, color);
        if resp.clicked() && *selected != i {
            *selected = i;
            changed = true;
        }
    }
    changed
}

// ── 头像 ────────────────────────────────────────────────────

/// 名字首字母：英文多词取前两个词首字母；单词/中文/群组标题取前两个字符。
pub fn initials_of(title: &str) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return "?".to_owned();
    }
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    if words.len() > 1
        && words[0]
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
    {
        let mut out = String::new();
        for word in words.into_iter().take(2) {
            if let Some(c) = word.chars().next() {
                out.extend(c.to_uppercase());
            }
        }
        out
    } else {
        trimmed
            .chars()
            .take(2)
            .flat_map(char::to_uppercase)
            .collect()
    }
}

/// 头像渐变贴图边长：显示最大 96pt，按 1.5x DPI 留裕量。
const AVATAR_TEX: usize = 128;

/// 竖向渐变贴图（垂直渐变 + 圆角 alpha 遮罩），按 (上色, 下色, 圆角档位) 缓存。
///
/// egui 只能按矩形裁剪，画不出「圆角内的渐变」，所以渐变和圆角遮罩一起烘进贴图：
/// 遮罩用圆角矩形 SDF 算覆盖率（1px 抗锯齿），radius_pct 100 = 圆形。
///
/// 内置 7 色头像底与已注销账户的归档灰底共用这一条烘焙路径：颜色只来自参数，
/// 缓存键必须带上两端颜色，否则「同一档圆角、不同底色」会互相串图。
fn gradient_texture(ui: &Ui, top: Color32, bottom: Color32, radius_pct: u8) -> TextureHandle {
    let bucket = (radius_pct.min(100) / 5) * 5;
    let id = egui::Id::unique((
        "avatar_gradient_tex",
        top.to_array(),
        bottom.to_array(),
        bucket,
    ));
    if let Some(tex) = ui.ctx().data_mut(|d| d.get_temp::<TextureHandle>(id)) {
        return tex;
    }
    let n = AVATAR_TEX;
    let half = n as f32 * 0.5;
    // 与 avatar() 的 radius 计算一致：100 → 半径 = 半宽（正圆）。
    let radius = half * (bucket as f32 / 100.0);
    let mut rgba = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        let t = (y as f32 + 0.5) / n as f32;
        let [r, g, b, _] = theme::blend(top, bottom, t).to_srgba_unmultiplied();
        let py = (y as f32 + 0.5) - half;
        for x in 0..n {
            let px = (x as f32 + 0.5) - half;
            // 圆角矩形 SDF（IQ）：直角区域 d = 到矩形边界距离，圆角处退化成圆。
            // 必须包含 min(max(qx,qy),0) 项，否则 radius=0（方形头像）内部覆盖率
            // 只有 0.5，整块渐变化头像会半透明。
            let qx = px.abs() - (half - radius);
            let qy = py.abs() - (half - radius);
            let d = (qx.max(0.0) * qx.max(0.0) + qy.max(0.0) * qy.max(0.0)).sqrt()
                + qx.max(qy).min(0.0)
                - radius;
            let alpha = ((0.5 - d).clamp(0.0, 1.0) * 255.0).round() as u32;
            rgba.push(((r as u32 * alpha) / 255) as u8);
            rgba.push(((g as u32 * alpha) / 255) as u8);
            rgba.push(((b as u32 * alpha) / 255) as u8);
            rgba.push(alpha as u8);
        }
    }
    let image = egui::ColorImage::from_rgba_premultiplied([n, n], &rgba);
    let tex = ui.ctx().load_texture(
        format!(
            "avatar-gradient-{:02x}{:02x}{:02x}-{:02x}{:02x}{:02x}-{bucket}",
            top.r(),
            top.g(),
            top.b(),
            bottom.r(),
            bottom.g(),
            bottom.b()
        ),
        image,
        TextureOptions::LINEAR,
    );
    ui.ctx().data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

/// 内置 7 色头像渐变贴图（按渐变下标 + 圆角档位缓存）。
fn avatar_texture(ui: &Ui, index: usize, radius_pct: u8) -> TextureHandle {
    let (top, bottom) = theme::avatar_gradient(index % theme::AVATAR_GRADIENTS.len());
    gradient_texture(ui, top, bottom, radius_pct)
}

/// 画一块头像渐变（编辑资料页「头像底色」圆点也用它），radius_pct 语义同 avatar。
pub fn avatar_gradient_fill(ui: &Ui, rect: Rect, index: usize, radius_pct: u8) {
    let tex = avatar_texture(ui, index, radius_pct);
    ui.painter().image(
        tex.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// 任意两色竖向渐变的圆角填充（已注销账户头像的归档灰底用，
/// `linear-gradient(#B8C2CC, #9EAAB5)`）；radius_pct 语义同 avatar。
pub fn gradient_fill(ui: &Ui, rect: Rect, top: Color32, bottom: Color32, radius_pct: u8) {
    let tex = gradient_texture(ui, top, bottom, radius_pct);
    ui.painter().image(
        tex.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// 通用头像：radius_pct 是圆角百分比（0 = 方形，100 = 圆形）；online 画右下角在线绿点。
/// 无头像时用内置渐变底（7 色，按 accent 取模），首字母白色。
///
/// `online` 只应传「普通用户账号」的在线态：bot / 群组 / 频道 / 服务身份由调用方
/// 在模型层过滤（见 [crate::store::models::UserInfo::shows_online_dot] /
/// [crate::store::models::ChatItem::shows_online_dot]），组件本身不判断实体类型。
pub fn avatar(ui: &Ui, rect: Rect, title: &str, accent: u8, radius_pct: u8, online: bool) {
    if crate::ui::components::avatars::is_deleted_account_name(title) {
        crate::ui::components::avatars::paint_deleted(ui, rect, radius_pct);
        return;
    }
    avatar_gradient_fill(ui, rect, accent as usize, radius_pct);
    let initials = initials_of(title);
    let size = rect.width() * 0.38;
    let g = ui
        .painter()
        .layout_no_wrap(initials, FontId::proportional(size), Color32::WHITE);
    let pos = Pos2::new(
        rect.center().x - g.size().x * 0.5,
        rect.center().y - g.size().y * 0.5,
    );
    ui.painter().galley(pos, g, Color32::WHITE);
    if online {
        let center = Pos2::new(rect.right() - 3.0, rect.bottom() - 3.0);
        ui.painter().circle_filled(center, 6.0, Color32::WHITE);
        ui.painter().circle_filled(center, 4.0, theme::ONLINE_GREEN);
    }
}

// ── 加载指示器 ──────────────────────────────────────────────

/// 统一加载指示器：三段旋转圆弧（对应Booting / LoadingSkeleton 的加载观感）。
pub fn spinner(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    spinner_at(ui, rect);
}

/// 在指定矩形里画加载指示器（1 ldrs ring2）。
///
/// ring2 参数：40px 外径、stroke 5、track 透明度 0.1、round linecap、
/// 不定态是一个小圆点绕圈（stroke-length 0.01），0.8s 一圈 linear。
pub fn spinner_at(ui: &Ui, rect: Rect) {
    // 1:1 使用 loaders 里的 ring2 实现（`ui::components::loaders`）：40px/5px 基准、track 10%、
    // 不定态 stroke-length 0.01、0.8s linear 一圈；颜色沿用应用的品牌色。
    crate::ui::components::loaders::paint_indeterminate(ui, rect, theme::brand());
}

/// 按用户在 设置 → 外观 → 加载指示器 里选的样式画不定态指示器。
/// 媒体查看器（图片 / 视频）等待下载 / 解码时用，避免一律显示固定 ring2。
pub fn spinner_styled_at(ui: &Ui, rect: Rect, style: crate::settings::LoadingStyle) {
    let size = rect.width().min(rect.height()).max(12.0);
    crate::ui::components::loaders::paint(
        ui,
        crate::ui::components::loaders::from_loading_style(style),
        rect,
        theme::brand(),
        size,
        None,
    );
}

/// 居中的空态：图标 + 标题 + 副标题。
pub fn placeholder(ui: &mut Ui, icon: Icon, title: &str, subtitle: &str) {
    ui.add_space(ui.available_height() * 0.32);
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
        icons::paint(
            ui,
            icon,
            Rect::from_center_size(rect.center(), Vec2::splat(32.0)),
            theme::text_faint(),
        );
        ui.add_space(10.0);
        ui.label(
            egui::RichText::new(crate::i18n::tr_own(title))
                .size(15.0)
                .color(theme::text_muted()),
        );
        if !subtitle.is_empty() {
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(crate::i18n::tr_own(subtitle))
                    .size(12.0)
                    .color(theme::text_faint()),
            );
        }
    });
}

#[cfg(test)]
mod avatar_tests {
    use super::initials_of;

    #[test]
    fn fallback_initials_match_web_rules() {
        assert_eq!(initials_of("Alice"), "AL");
        assert_eq!(initials_of("Alice Smith"), "AS");
        assert_eq!(initials_of("产品设计群"), "产品");
        assert_eq!(initials_of("林小雨"), "林小");
        assert_eq!(initials_of(""), "?");
    }
}

// 这些用例依赖 `i18n::debug`（只在 debug 构建存在），因此 release 下不编译。
#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    /// 调试标记：开启后，未命中的文案会多画一条下划线；关闭时不画。
    ///
    /// Canvas 里有没有橙色线段，而不是看截图。
    #[test]
    fn missing_translation_marker_only_paints_when_enabled() {
        use crate::i18n::debug;

        let paint_once = |enabled: bool| -> usize {
            debug::set_enabled(enabled);
            debug::clear();
            if enabled {
                // 先登记一条肯定不会命中任何语言包的文案。
                debug::record("绝不存在的文案片段", "widgets.rs:1", debug::Kind::Hardcoded);
            }
            let ctx = egui::Context::default();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 60.0))),
                    ..Default::default()
                },
                |ui| {
                    text(
                        ui,
                        Pos2::new(0.0, 0.0),
                        "绝不存在的文案片段",
                        12.0,
                        theme::text_primary(),
                    );
                },
            );
            let mut lines = 0;
            let mut output = output;
            // 字体图集等纹理增量由渲染器消费；单测里显式丢弃，否则 drop 时会 panic。
            output.textures_delta.clear();
            for clipped in output.shapes {
                count_marker_lines(&clipped.shape, &mut lines);
            }
            lines
        };

        let with_marker = paint_once(true);
        let without_marker = paint_once(false);
        debug::set_enabled(false);
        debug::clear();

        assert!(with_marker > 0, "开启调试标记后应画出下划线");
        assert_eq!(without_marker, 0, "关闭后不应画任何标记");
    }

    fn count_marker_lines(shape: &egui::Shape, count: &mut usize) {
        match shape {
            egui::Shape::LineSegment { stroke, .. }
                if stroke.color == marker_color(crate::i18n::debug::Kind::Hardcoded) =>
            {
                *count += 1;
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    count_marker_lines(shape, count);
                }
            }
            _ => {}
        }
    }
}
