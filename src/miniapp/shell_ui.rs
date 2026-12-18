//! Mini App 窗口的 egui 外壳：40pt 标题栏 + 底栏（主 / 次按钮）。
//!
//! 画在 egui 的独立 viewport 里（不是 GDI、不是网页），和主窗口共用同一套主题、
//! 字体与控件，所以深浅色、品牌色、DPI 缩放天然一致。
//!
//!   ┌──────────────────────────────────────────────┐
//!   │ ←  (头像) bot 名称                      ⋯  ✕ │  40pt 标题栏
//!   ├──────────────────────────────────────────────┤
//!   │                                              │
//!   │            WebView2 内容区（子窗口）          │
//!   │                                              │
//!   ├──────────────────────────────────────────────┤
//!   │        [ 次按钮 ]      [ 主按钮 ]             │  底栏（页面声明才占位）
//!   └──────────────────────────────────────────────┘
//!
//! 外壳的几项约定：
//! - 标题栏只有三个可点区域：返回（左）、更多 ⋯ / 关闭 ✕（右）；其余整条是系统
//!   拖动区（HTCAPTION，双击最大化 / Aero Snap 都是系统行为，不走 egui）。
//! - 标题栏右侧常态只有 ⋯ + ✕；「设置」放在 ⋯ 菜单里（见 app 里
//!   更多菜单）。
//! - 底栏是**平铺整宽**的 48pt 行（不是圆角胶囊）：主 / 次按钮颜色取页面下发的 button_color，
//!   没有按钮时高度 0，显隐走 180ms 滑入滑出。
//!
//! 这里只做纯布局 + 绘制，不碰宿主状态：输入是 WindowChrome（标题 / 返回 / 配色 /
//! 按钮），输出是「用户点了哪个按钮」+「内容区矩形（逻辑点）」+「标题栏可点热区」，
//! App 负责执行动作、把内容区换算成物理像素交给 WebView2、把热区交给 Win32 命中测试。

use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Sense, Vec2};

use crate::miniapp::platform::{ButtonChrome, SecondaryButtonPosition, WindowChrome};
use crate::miniapp::theme::ThemePalette;
use crate::ui::components::icons::{self, Icon};

/// 标题栏高度（逻辑点， 40）。
pub const HEADER_HEIGHT: f32 = 40.0;
/// 标题栏按钮热区边长（逻辑点）。
pub const BUTTON_SIZE: f32 = 40.0;
/// 头像直径（逻辑点）。
pub const AVATAR_SIZE: f32 = 24.0;
/// 底栏单行高度（逻辑点， 48）。
pub const BOTTOM_BAR_HEIGHT: f32 = 48.0;
/// 底栏显隐动画时长（秒）。
const BOTTOM_ANIM_SECS: f32 = 0.18;

/// 用户在外壳上点了什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellAction {
    /// 返回（发给页面 back_button_pressed）。
    Back,
    /// 关闭窗口（走状态机的关闭确认）。
    Close,
    /// ⋯ 更多菜单（App 弹菜单：设置 / 刷新 / 浏览器打开 / 复制链接）。
    More,
    /// 设置按钮（发给页面 settings_button_pressed；入口在更多菜单里）。
    Settings,
    /// 主按钮（发给页面 main_button_pressed）。
    MainButton,
    /// 次按钮（发给页面 secondary_button_pressed）。
    SecondaryButton,
}

/// 一帧的绘制结果。
#[derive(Debug, Clone, PartialEq)]
pub struct ShellOutput {
    /// 本帧发生的动作（按顺序处理）。
    pub actions: Vec<ShellAction>,
    /// 内容区（逻辑点，相对窗口客户区；App 换算成物理像素交给 WebView2）。
    pub content_rect: Rect,
    /// 标题栏里可点的控件热区（逻辑点，客户区坐标）。
    ///
    /// App 换算成物理像素后交给 miniapp::native_frame：这些区域 WM_NCHITTEST
    /// 必须回 HTCLIENT，否则会被标题栏的 HTCAPTION 吞成「拖窗口」，按钮就点不动
    pub hit_zones: Vec<Rect>,
    /// ⋯ 按钮矩形（逻辑点）：App 用它算更多菜单弹出的屏幕位置。
    pub more_button_rect: Rect,
}

impl Default for ShellOutput {
    fn default() -> Self {
        Self {
            actions: Vec::new(),
            content_rect: Rect::NOTHING,
            hit_zones: Vec::new(),
            more_button_rect: Rect::NOTHING,
        }
    }
}

fn rgb(color: u32) -> Color32 {
    Color32::from_rgb(
        ((color >> 16) & 0xff) as u8,
        ((color >> 8) & 0xff) as u8,
        (color & 0xff) as u8,
    )
}

/// 底栏行数（主次按钮都在且次按钮 top / bottom 时两行）。
pub fn bottom_rows(bar: &crate::miniapp::platform::BottomBarChrome) -> u32 {
    bar.rows()
}

/// 底栏完全展开时的高度（逻辑点；没有按钮就是 0）。
pub fn bottom_height(bar: &crate::miniapp::platform::BottomBarChrome) -> f32 {
    if bar.is_visible() {
        BOTTOM_BAR_HEIGHT * bottom_rows(bar) as f32
    } else {
        0.0
    }
}

/// 把颜色按 alpha 淡出（用于底栏滑入滑出）。
fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        (255.0 * alpha.clamp(0.0, 1.0)).round() as u8,
    )
}

fn is_light(color: Color32) -> bool {
    let luma = 0.299 * color.r() as f32 + 0.587 * color.g() as f32 + 0.114 * color.b() as f32;
    luma > 140.0
}

/// 画整个外壳并返回动作 + 内容区矩形 + 标题栏热区。
pub fn show(
    ctx: &egui::Context,
    chrome: &WindowChrome,
    palette: ThemePalette,
    avatar: Option<&egui::TextureHandle>,
) -> ShellOutput {
    // 可用区域：优先 content_rect（扣掉安全区），空的就退回 viewport 内部矩形。
    // viewport 的第一帧里 content_rect 可能是零尺寸（还没跑过任何 panel），
    // 直接拿它布局会画出 0x0 的外壳——窗口看着就是全透明、什么都没有。
    let mut full = ctx.content_rect();
    if !(full.width() > 1.0 && full.height() > 1.0) {
        if let Some(inner) = ctx.input(|i| i.viewport().inner_rect) {
            full = inner;
        }
    }
    let header_h = HEADER_HEIGHT.min(full.height());

    // 底栏：目标高度按「有没有按钮」算，视觉高度按动画插值（用 Composition
    // 做同样的滑入滑出；这里用 egui 的 animate_bool，观感接近）。
    let full_bottom = bottom_height(&chrome.bottom_bar);
    let anim = ctx.animate_bool_with_time(
        egui::Id::unique("miniapp_bottom_bar_anim"),
        chrome.bottom_bar.is_visible(),
        BOTTOM_ANIM_SECS,
    );
    let bottom_h = (full_bottom * anim).min((full.height() - header_h).max(0.0));

    let page_bg = rgb(palette.background);
    let header_rect = Rect::from_min_size(full.min, Vec2::new(full.width(), header_h));
    let content_rect = Rect::from_min_max(
        full.min + Vec2::new(0.0, header_h),
        full.max - Vec2::new(0.0, bottom_h),
    );

    let mut output = ShellOutput {
        actions: Vec::new(),
        content_rect,
        hit_zones: Vec::new(),
        more_button_rect: Rect::NOTHING,
    };

    // 稳定的 Area id（每帧同一个 id 才会复用同一层）。`Id::unique` 对 source 做确定性
    // 哈希，跨帧稳定；egui 0.37 的 `Id::new` 只是它的已弃用别名。
    let area_id = egui::Id::unique("miniapp_shell_area");
    egui::Area::new(area_id)
        .fixed_pos(full.min)
        .order(egui::Order::Middle)
        .show(ctx, |ui| {
            ui.set_min_size(full.size());
            let painter = ui.painter().clone();
            painter.rect_filled(full, 0.0, page_bg);
            painter.rect_filled(header_rect, 0.0, rgb(chrome.background));

            let fg = rgb(chrome.foreground);
            let center_y = header_rect.center().y;
            let btn_top = center_y - BUTTON_SIZE / 2.0;
            let mut left = header_rect.left() + 4.0;

            // 返回箭头（48 宽，这里 40 保持和右侧对称）
            if chrome.back_visible {
                let rect = Rect::from_min_size(egui::pos2(left, btn_top), Vec2::splat(BUTTON_SIZE));
                if header_button(ui, rect, "back", Icon::ChevronLeft, fg, 20.0) {
                    output.actions.push(ShellAction::Back);
                }
                output.hit_zones.push(rect);
                left += BUTTON_SIZE;
            }

            // 头像（品牌色圆 + 首字母；App 有本地头像时贴真图）
            let avatar_rect = Rect::from_min_size(
                egui::pos2(left + 4.0, center_y - AVATAR_SIZE / 2.0),
                Vec2::splat(AVATAR_SIZE),
            );
            if let Some(texture) = avatar {
                ui.put(
                    avatar_rect,
                    egui::Image::new((texture.id(), Vec2::splat(AVATAR_SIZE)))
                        .corner_radius(AVATAR_SIZE / 2.0)
                        .fit_to_exact_size(Vec2::splat(AVATAR_SIZE)),
                );
            } else {
                painter.circle_filled(
                    avatar_rect.center(),
                    AVATAR_SIZE / 2.0,
                    rgb(palette.accent_text),
                );
                let initial = chrome
                    .title
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_default();
                painter.text(
                    avatar_rect.center(),
                    Align2::CENTER_CENTER,
                    initial,
                    FontId::proportional(12.0),
                    rgb(palette.button_text),
                );
            }

            // 右侧按钮：关闭在最右，更多在它左边（只有系统的关闭按钮
            // 更多按钮紧挨着它）。
            let mut right = header_rect.right() - 4.0;
            let close_rect = Rect::from_min_size(
                egui::pos2(right - BUTTON_SIZE, btn_top),
                Vec2::splat(BUTTON_SIZE),
            );
            right -= BUTTON_SIZE;
            let more_rect = Rect::from_min_size(
                egui::pos2(right - BUTTON_SIZE, btn_top),
                Vec2::splat(BUTTON_SIZE),
            );
            right -= BUTTON_SIZE;
            output.more_button_rect = more_rect;

            if header_button(ui, close_rect, "close", Icon::Close, fg, 16.0) {
                output.actions.push(ShellAction::Close);
            }
            if header_button(ui, more_rect, "more", Icon::MoreHorizontal, fg, 18.0) {
                output.actions.push(ShellAction::More);
            }
            output.hit_zones.push(close_rect);
            output.hit_zones.push(more_rect);

            // 标题（夹在左右按钮之间，超长省略）
            let title_left = avatar_rect.right() + 8.0;
            let title_rect = Rect::from_min_max(
                egui::pos2(title_left, header_rect.top()),
                egui::pos2((right - 8.0).max(title_left), header_rect.bottom()),
            );
            if title_rect.width() > 4.0 {
                let mut title_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(title_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                title_ui.add(
                    egui::Label::new(RichText::new(&chrome.title).size(14.0).strong().color(fg))
                        .truncate(),
                );
            }

            // 底栏（有按钮才占位；滑入滑出动画期间内容区高度跟着走）
            if bottom_h > 0.5 {
                let bar_rect =
                    Rect::from_min_max(egui::pos2(full.left(), full.bottom() - bottom_h), full.max);
                let bar_bg = rgb(chrome
                    .bottom_bar
                    .background
                    .unwrap_or(palette.bottom_bar_background));
                painter.rect_filled(bar_rect, 0.0, bar_bg);

                // 按钮按「完全展开」的几何布局，再整体向下偏移做滑入；裁剪到底栏区域。
                let target = Rect::from_min_max(
                    egui::pos2(full.left(), full.bottom() - full_bottom),
                    full.max,
                );
                let slide = target.translate(Vec2::new(0.0, full_bottom - bottom_h));
                let (main_rect, secondary_rect) = layout_bar(slide, &chrome.bottom_bar);
                let interactive = anim > 0.999;
                if let Some(button) = chrome.bottom_bar.main.as_ref() {
                    if draw_bar_button(ui, main_rect, button, palette, anim, interactive, bar_rect)
                    {
                        output.actions.push(ShellAction::MainButton);
                    }
                }
                if let Some(button) = chrome.bottom_bar.secondary.as_ref() {
                    if draw_bar_button(
                        ui,
                        secondary_rect,
                        button,
                        palette,
                        anim,
                        interactive,
                        bar_rect,
                    ) {
                        output.actions.push(ShellAction::SecondaryButton);
                    }
                }
            }
        });

    output
}

/// 标题栏按钮：hover / pressed 时画半透明叠加（Win11 标题栏按钮观感），图标走 Lucide。
fn header_button(
    ui: &mut egui::Ui,
    rect: Rect,
    id_salt: &str,
    icon: Icon,
    fg: Color32,
    icon_size: f32,
) -> bool {
    let response = ui.interact(
        rect,
        egui::Id::unique(("miniapp_header_btn", id_salt)),
        Sense::click(),
    );
    if response.hovered() {
        let alpha = if response.is_pointer_button_down_on() {
            38
        } else {
            20
        };
        let overlay = if is_light(fg) {
            Color32::from_white_alpha(alpha)
        } else {
            Color32::from_black_alpha(alpha)
        };
        ui.painter().rect_filled(rect, 4.0, overlay);
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(icon_size)),
        fg,
    );
    response.clicked()
}

/// 底栏主 / 次按钮的矩形。
pub fn layout_bar(bar_rect: Rect, bar: &crate::miniapp::platform::BottomBarChrome) -> (Rect, Rect) {
    let row_h = BOTTOM_BAR_HEIGHT;
    match (bar.main.is_some(), bar.secondary.is_some()) {
        (true, true) => match bar.secondary_position() {
            SecondaryButtonPosition::Top | SecondaryButtonPosition::Bottom => {
                let top_row = Rect::from_min_max(
                    bar_rect.min,
                    egui::pos2(bar_rect.right(), bar_rect.top() + row_h),
                );
                let bottom_row = Rect::from_min_max(
                    egui::pos2(bar_rect.left(), bar_rect.top() + row_h),
                    bar_rect.max,
                );
                if bar.secondary_position() == SecondaryButtonPosition::Top {
                    (bottom_row, top_row)
                } else {
                    (top_row, bottom_row)
                }
            }
            SecondaryButtonPosition::Right => {
                let half = bar_rect.width() / 2.0;
                // 左右并排只占一行：bar_rect 可能按两行给高（底栏保留两行高度）
                // 按钮仍按单行 48pt 布局，不能把整段高度都吃满。
                let bottom = (bar_rect.top() + row_h).min(bar_rect.bottom());
                (
                    Rect::from_min_max(bar_rect.min, egui::pos2(bar_rect.left() + half, bottom)),
                    Rect::from_min_max(
                        egui::pos2(bar_rect.left() + half, bar_rect.top()),
                        egui::pos2(bar_rect.right(), bottom),
                    ),
                )
            }
            SecondaryButtonPosition::Left => {
                let half = bar_rect.width() / 2.0;
                let bottom = (bar_rect.top() + row_h).min(bar_rect.bottom());
                (
                    Rect::from_min_max(
                        egui::pos2(bar_rect.left() + half, bar_rect.top()),
                        egui::pos2(bar_rect.right(), bottom),
                    ),
                    Rect::from_min_max(bar_rect.min, egui::pos2(bar_rect.left() + half, bottom)),
                )
            }
        },
        (true, false) => (bar_rect, Rect::NOTHING),
        (false, true) => (Rect::NOTHING, bar_rect),
        (false, false) => (Rect::NOTHING, Rect::NOTHING),
    }
}

/// 画一个底栏按钮（风格：整宽平铺、无圆角、文字居中、进度时换转圈）。
fn draw_bar_button(
    ui: &mut egui::Ui,
    rect: Rect,
    button: &ButtonChrome,
    palette: ThemePalette,
    alpha: f32,
    interactive: bool,
    clip: Rect,
) -> bool {
    if rect.width() <= 2.0 || rect.height() <= 2.0 {
        return false;
    }
    let clipped = rect.intersect(clip);
    if clipped.width() <= 1.0 || clipped.height() <= 1.0 {
        return false;
    }
    let mut background = rgb(button.background.unwrap_or(palette.button));
    let mut foreground = rgb(button.foreground.unwrap_or(palette.button_text));
    if !button.active && !button.progress {
        // 未激活：跟着底栏底色淡下去（是 disabled 视觉）。
        background = background.gamma_multiply(0.55);
        foreground = with_alpha(foreground, 0.65);
    }
    background = with_alpha(background, alpha);
    foreground = with_alpha(foreground, alpha);

    let response = if interactive {
        Some(ui.interact(
            rect,
            egui::Id::unique((
                "miniapp_bar_btn",
                rect.min.x.round() as i32,
                rect.min.y.round() as i32,
            )),
            Sense::click(),
        ))
    } else {
        None
    };

    let painter = ui.painter().with_clip_rect(clip);
    painter.rect_filled(clipped, 0.0, background);
    // hover / pressed：在按钮底色上叠一层同向的亮/暗（底栏按钮几乎无
    // hover，这里只给一点点反馈，避免看起来像点不动）。
    if let Some(response) = response.as_ref() {
        if response.hovered() && button.active && !button.progress {
            let overlay_alpha = if response.is_pointer_button_down_on() {
                26
            } else {
                14
            };
            let overlay = if is_light(background) {
                Color32::from_black_alpha(overlay_alpha)
            } else {
                Color32::from_white_alpha(overlay_alpha)
            };
            painter.rect_filled(clipped, 0.0, overlay);
        }
    }

    if button.progress {
        let spinner = Rect::from_center_size(clipped.center(), Vec2::splat(18.0));
        crate::ui::components::loaders::paint_indeterminate(ui, spinner, foreground);
        return false;
    }
    painter.text(
        clipped.center(),
        Align2::CENTER_CENTER,
        &button.text,
        FontId::proportional(15.0),
        foreground,
    );
    response
        .map(|response| response.clicked() && button.active && !button.progress)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::miniapp::platform::BottomBarChrome;
    use eframe::egui::Pos2;

    fn button(text: &str, position: SecondaryButtonPosition) -> ButtonChrome {
        ButtonChrome {
            text: text.to_owned(),
            background: None,
            foreground: None,
            active: true,
            progress: false,
            position,
        }
    }

    #[test]
    fn bottom_height_depends_on_buttons_and_rows() {
        let mut bar = BottomBarChrome::default();
        assert_eq!(bottom_height(&bar), 0.0);

        bar.main = Some(button("Go", SecondaryButtonPosition::Left));
        assert_eq!(bottom_height(&bar), BOTTOM_BAR_HEIGHT);

        bar.secondary = Some(button("Alt", SecondaryButtonPosition::Left));
        // left / right 并排，仍是一行。
        assert_eq!(bottom_height(&bar), BOTTOM_BAR_HEIGHT);

        bar.secondary = Some(button("Alt", SecondaryButtonPosition::Top));
        // top / bottom 上下两行。
        assert_eq!(bottom_height(&bar), BOTTOM_BAR_HEIGHT * 2.0);
    }

    #[test]
    fn bar_layout_follows_unigram_positions() {
        let bar_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 96.0));
        let mut bar = BottomBarChrome {
            main: Some(button("Go", SecondaryButtonPosition::Left)),
            secondary: Some(button("Alt", SecondaryButtonPosition::Left)),
            background: None,
        };
        let (main, secondary) = layout_bar(bar_rect, &bar);
        // left：次按钮在左半、主按钮在右半，同一行。
        assert_eq!(
            secondary,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(200.0, 48.0))
        );
        assert_eq!(
            main,
            Rect::from_min_max(Pos2::new(200.0, 0.0), Pos2::new(400.0, 48.0))
        );

        // top：次按钮在上、主按钮在下。
        bar.secondary = Some(button("Alt", SecondaryButtonPosition::Top));
        let (main, secondary) = layout_bar(bar_rect, &bar);
        assert_eq!(
            secondary,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(400.0, 48.0))
        );
        assert_eq!(
            main,
            Rect::from_min_max(Pos2::new(0.0, 48.0), Pos2::new(400.0, 96.0))
        );
    }

    #[test]
    fn only_one_button_fills_whole_row() {
        let bar_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(300.0, 48.0));
        let bar = BottomBarChrome {
            main: Some(button("Go", SecondaryButtonPosition::Left)),
            secondary: None,
            background: None,
        };
        assert_eq!(layout_bar(bar_rect, &bar), (bar_rect, Rect::NOTHING));
    }
}
