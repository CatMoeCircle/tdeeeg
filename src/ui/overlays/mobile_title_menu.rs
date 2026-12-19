//! 手机单栏标题栏右上角「更多」浮层菜单：下载入口 + 夜间模式开关。
//!
//! 只负责绘制与输出动作；开合状态存在 egui ctx 的临时数据里（不依赖 App 状态），
//! 下载 / 主题的业务分发仍由 App 与对话列表宿主完成。

use eframe::egui::{self, Color32, Pos2, Rect, Ui, Vec2};

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::{settings_kit, widgets};

/// 菜单面板宽度。
const PANEL_W: f32 = 208.0;
/// 面板内边距。
const PAD: f32 = 6.0;
/// 菜单一行的高度。
const ROW_H: f32 = 42.0;
/// 行内圆角（hover / 选中底色同圆角，见 V6）。
const ROW_RADIUS: u8 = 10;
/// 面板与触发按钮之间的间距。
const ANCHOR_GAP: f32 = 4.0;
/// 面板与视口边缘的最小间距。
const SCREEN_EDGE: f32 = 8.0;
/// 菜单条目数：下载、夜间模式。
const ITEM_COUNT: usize = 2;

/// 「下载」条目下标。
pub const ITEM_DOWNLOADS: usize = 0;
/// 「夜间模式」条目下标。
pub const ITEM_NIGHT_MODE: usize = 1;

/// 菜单条目产生的动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MobileTitleMenuAction {
    /// 「下载」：开关下载管理器（与原 ToggleDownloads 同一语义）。
    ToggleDownloads,
    /// 「夜间模式」：切换明暗主题（与账户菜单 ToggleTheme 同一语义）。
    ToggleTheme,
}

/// 菜单开合状态：绑定触发按钮矩形，旋转 / 缩放 / 换布局后旧状态自动失效。
#[derive(Clone, Copy)]
struct OpenMenu {
    anchor: Rect,
}

fn state_id() -> egui::Id {
    egui::Id::unique("mobile_title_more_menu_state_v1")
}

/// 菜单在给定触发按钮下是否打开。
pub fn is_open(ctx: &egui::Context, anchor: Rect) -> bool {
    ctx.data(|data| data.get_temp::<OpenMenu>(state_id()))
        .is_some_and(|open| open.anchor == anchor)
}

/// 切换菜单开合。
pub fn toggle(ctx: &egui::Context, anchor: Rect) {
    let open = !is_open(ctx, anchor);
    ctx.data_mut(|data| {
        if open {
            data.insert_temp(state_id(), OpenMenu { anchor });
        } else {
            data.remove::<OpenMenu>(state_id());
        }
    });
}

/// 关闭菜单（条目选中 / 点击外部 / Esc / 离开单栏布局）。
pub fn close(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<OpenMenu>(state_id()));
}

/// 菜单面板矩形：贴触发按钮右缘下方，并夹在视口内。
pub fn panel_rect(anchor: Rect, screen: Rect) -> Rect {
    let height = PAD * 2.0 + ROW_H * ITEM_COUNT as f32;
    let max_left = (screen.right() - PANEL_W - SCREEN_EDGE).max(screen.left() + SCREEN_EDGE);
    let left = (anchor.right() - PANEL_W).clamp(screen.left() + SCREEN_EDGE, max_left);
    let max_top = (screen.bottom() - height - SCREEN_EDGE).max(screen.top() + SCREEN_EDGE);
    let top = (anchor.bottom() + ANCHOR_GAP)
        .min(max_top)
        .max(screen.top() + SCREEN_EDGE);
    Rect::from_min_size(Pos2::new(left, top), Vec2::new(PANEL_W, height))
}

/// 第 `index` 行在视口坐标里的矩形（与面板内实际 allocate 的位置一致）。
pub fn item_rect(panel: Rect, index: usize) -> Rect {
    let top = panel.top() + PAD + index as f32 * ROW_H;
    Rect::from_min_size(
        Pos2::new(panel.left() + PAD, top),
        Vec2::new(PANEL_W - PAD * 2.0, ROW_H),
    )
}

/// 画「更多」浮层菜单（调用方已确认 [`is_open`]）。
///
/// `downloads_open` 决定「下载」条目的打开态高亮；`dark` 决定「夜间模式」开关的
/// 当前状态（深色主题 = 开）。返回本帧条目产生的动作，选中后菜单自行关闭。
pub fn show(
    ctx: &egui::Context,
    anchor: Rect,
    downloads_open: bool,
    dark: bool,
) -> Vec<MobileTitleMenuAction> {
    let mut actions = Vec::new();
    if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
        close(ctx);
        return actions;
    }
    let screen = ctx.content_rect();
    let panel = panel_rect(anchor, screen);
    egui::Area::new(egui::Id::unique("mobile_title_more_menu_panel"))
        .order(egui::Order::Foreground)
        .fixed_pos(panel.min)
        .show(ctx, |area_ui| {
            // 遮罩与面板底只在浮层里登记交互，不在父 Ui 上 allocate：
            // 否则布局游标被推到屏幕底部，标题栏 / 列表整块下坠（同账户菜单）。
            let scrim = area_ui.interact(
                Rect::from_min_max(screen.min, screen.max),
                area_ui.scope_id().with("mobile-title-more-scrim"),
                egui::Sense::click(),
            );
            if scrim.clicked() {
                close(ctx);
                return;
            }
            // 面板本体吃下空白处点击：浮层不透明，点它不该穿透到底下的按钮。
            let _ = area_ui.interact(
                panel,
                area_ui.scope_id().with("mobile-title-more-bg"),
                egui::Sense::click(),
            );
            egui::Frame::new()
                .fill(theme::card_bg())
                .stroke(egui::Stroke::new(1.0, theme::divider()))
                .corner_radius(egui::CornerRadius::same(12))
                .shadow(theme::glass_shadow())
                .inner_margin(egui::Margin::same(6))
                .show(area_ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    let row_w = PANEL_W - PAD * 2.0;
                    ui.set_width(row_w);
                    paint_downloads_row(ui, row_w, downloads_open, &mut actions, ctx);
                    paint_night_mode_row(ui, row_w, dark, &mut actions, ctx);
                });
        });
    actions
}

/// 「下载」行：下载图标 + 文案；下载管理器已打开时品牌色图标 + 行底高亮 + 右侧对勾。
fn paint_downloads_row(
    ui: &mut Ui,
    row_w: f32,
    downloads_open: bool,
    actions: &mut Vec<MobileTitleMenuAction>,
    ctx: &egui::Context,
) {
    let (row, _) = ui.allocate_exact_size(Vec2::new(row_w, ROW_H), egui::Sense::hover());
    let resp = ui.interact(
        row,
        ui.scope_id().with("mobile-title-more-downloads"),
        egui::Sense::click(),
    );
    let fill = if downloads_open {
        theme::selected_bg()
    } else if resp.hovered() {
        theme::list_hover()
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        ui.painter()
            .with_clip_rect(row)
            .rect_filled(row, ROW_RADIUS, fill);
    }
    let accent = if downloads_open {
        theme::brand()
    } else {
        theme::text_muted()
    };
    icons::paint(
        ui,
        Icon::Download,
        Rect::from_center_size(
            Pos2::new(row.left() + 19.0, row.center().y),
            Vec2::splat(18.0),
        ),
        accent,
    );
    // 文案交给 widgets 统一走 tr_own：语言包已有「下载」（DownloadsTabs），不另造 key。
    widgets::text_left_vcenter(ui, row.left() + 38.0, row.center().y, "下载", 14.0, accent);
    if downloads_open {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(
                Pos2::new(row.right() - 18.0, row.center().y),
                Vec2::splat(16.0),
            ),
            theme::brand(),
        );
    }
    if resp.clicked() {
        actions.push(MobileTitleMenuAction::ToggleDownloads);
        close(ctx);
    }
}

/// 「夜间模式」行：月亮图标 + 文案 + 右侧开关；开关位置 / 轨道色表达当前明暗状态。
fn paint_night_mode_row(
    ui: &mut Ui,
    row_w: f32,
    dark: bool,
    actions: &mut Vec<MobileTitleMenuAction>,
    ctx: &egui::Context,
) {
    let (row, _) = ui.allocate_exact_size(Vec2::new(row_w, ROW_H), egui::Sense::hover());
    let resp = ui.interact(
        row,
        ui.scope_id().with("mobile-title-more-night-mode"),
        egui::Sense::click(),
    );
    if resp.hovered() {
        ui.painter()
            .with_clip_rect(row)
            .rect_filled(row, ROW_RADIUS, theme::list_hover());
    }
    icons::paint(
        ui,
        Icon::Moon,
        Rect::from_center_size(
            Pos2::new(row.left() + 19.0, row.center().y),
            Vec2::splat(18.0),
        ),
        theme::text_muted(),
    );
    // 语言包已有「夜间模式」（SwitchThemeToNight），不另造 key。
    widgets::text_left_vcenter(
        ui,
        row.left() + 38.0,
        row.center().y,
        "夜间模式",
        14.0,
        theme::text_primary(),
    );
    let track = Rect::from_center_size(
        Pos2::new(row.right() - 12.0 - 19.0, row.center().y),
        Vec2::new(38.0, 22.0),
    );
    settings_kit::paint_switch(ui, track, dark, 1.0);
    if resp.clicked() {
        actions.push(MobileTitleMenuAction::ToggleTheme);
        close(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor() -> Rect {
        Rect::from_center_size(Pos2::new(400.0, 60.0), Vec2::splat(36.0))
    }

    fn screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))
    }

    #[test]
    fn open_state_is_bound_to_trigger_rect() {
        let ctx = egui::Context::default();
        let anchor = anchor();
        let moved = anchor.translate(Vec2::new(12.0, 0.0));
        assert!(!is_open(&ctx, anchor));
        toggle(&ctx, anchor);
        assert!(is_open(&ctx, anchor));
        // 旋转 / 缩放 / 换布局后触发按钮位置变了，旧开合状态不能继续生效。
        assert!(!is_open(&ctx, moved));
        toggle(&ctx, anchor);
        assert!(!is_open(&ctx, anchor));
        toggle(&ctx, anchor);
        close(&ctx);
        assert!(!is_open(&ctx, anchor));
    }

    #[test]
    fn panel_hugs_trigger_right_edge_and_stays_inside_screen() {
        let panel = panel_rect(anchor(), screen());
        assert_eq!(panel.right(), anchor().right());
        assert_eq!(panel.top(), anchor().bottom() + ANCHOR_GAP);
        assert_eq!(panel.width(), PANEL_W);
        assert_eq!(panel.height(), PAD * 2.0 + ROW_H * ITEM_COUNT as f32);

        // 贴右缘 / 底缘的小视口里必须完整夹回屏幕内。
        let tiny = Rect::from_min_size(Pos2::ZERO, Vec2::new(260.0, 130.0));
        let near_edge = Rect::from_center_size(Pos2::new(250.0, 110.0), Vec2::splat(36.0));
        let clamped = panel_rect(near_edge, tiny);
        assert!(clamped.left() >= tiny.left() + SCREEN_EDGE);
        assert!(clamped.right() <= tiny.right() - SCREEN_EDGE);
        assert!(clamped.bottom() <= tiny.bottom() - SCREEN_EDGE);

        // 宽屏时两行都落在面板内，行宽等于面板去掉左右内边距。
        for index in [ITEM_DOWNLOADS, ITEM_NIGHT_MODE] {
            let row = item_rect(panel, index);
            assert!(panel.contains_rect(row));
            assert_eq!(row.width(), PANEL_W - PAD * 2.0);
        }
    }

    /// 跑两帧后取出菜单里画出的圆形（Area 首帧是 sizing pass 不落屏，第二帧才真正绘制）。
    fn circles(dark: bool) -> Vec<egui::epaint::CircleShape> {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let anchor = anchor();
        toggle(&ctx, anchor);
        let mut knobs = Vec::new();
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen()),
                    ..Default::default()
                },
                |_ui| {
                    let actions = show(&ctx, anchor, false, dark);
                    assert!(actions.is_empty(), "无输入时菜单不应产生动作：{actions:?}");
                },
            );
            output.textures_delta.clear();
            knobs = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Circle(circle) => Some(*circle),
                    _ => None,
                })
                .collect();
        }
        knobs
    }

    /// 「夜间模式」开关状态必须能看出来：浅色 → 关（旋钮在左），深色 → 开（旋钮在右）。
    #[test]
    fn night_mode_switch_knob_reflects_current_theme() {
        let knob = |dark: bool| {
            let hits: Vec<_> = circles(dark)
                .into_iter()
                // 开关旋钮半径 = 轨道高 22 / 2 - 2 = 9（菜单里没有别的圆形）；
                // 首帧淡入会让颜色乘上 opacity，这里只按几何判定位置。
                .filter(|circle| (circle.radius - 9.0).abs() < 0.01)
                .collect();
            assert_eq!(hits.len(), 1, "夜间模式行应只有一个开关旋钮");
            let circle = hits[0];
            circle
        };
        let light = knob(false);
        let dark = knob(true);
        assert!(
            dark.center.x > light.center.x,
            "深色主题旋钮应滑到右侧（light={:?}, dark={:?}）",
            light.center,
            dark.center
        );
        assert_eq!(light.center.y, dark.center.y);
    }
}
