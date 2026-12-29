//! 「查看壁纸」全屏预览。
//!
//! 打开条件：消息里是 `MessageChatSetBackground` 的「查看壁纸」。
//!
//! # 契约（数据进、动作出）
//!
//! - 只画界面，不发 TDLib 请求、不读 store 缓存；打开 / 关闭由 App 维护；
//! - 调用方用 `egui::Area(Order::Foreground, fixed_pos(0,0))` 之外的方式调用时，
//!   本模块自己开 Area：它直接 `Context::viewport_rect()` 铺满整窗；
//! - 返回 [Outcome]：`close` 表示要关掉，`action` 是要执行的 TDLib 动作。
//!
//! # 几何（1px = 1pt，按 Tailwind 默认值换算）
//!
//! - 整屏 `fixed inset-0` 铺壁纸，上下各一段压暗渐变（标题 / 按钮可读）；
//! - 标题栏 `px-12 pb-2 pt-4`，标题 `text-base`(16) semibold 白色；
//! - 关闭钮固定在**左上角**（右上角是应用自己的窗口按钮，放那里点不到还会误关窗口）：
//!   `left-2 top-2` 32×32 圆钮 `bg-black/40`，图标 20；
//! - 预览区：一条居中提示胶囊 `text-xs` + 左右两个聊天气泡
//!   （`max-w-[70%] rounded-2xl`，自己那侧 `rounded-br-md`、绿底 #E3FEE0）；
//! - 底部：模糊勾选（20×20 圆框 + 对勾）与两个胶囊按钮
//!   `ApplyWallpaperForMe` / `ApplyWallpaperForMeAndPeer`。
//!
//! # 降级
//!
//! - 壁纸图层的模糊（CSS `backdrop-filter`）由调用方决定
//!   （TDLib `backgroundTypeWallpaper.is_blurred`），这里不做后处理；
//! - 会员锁：非会员的「为自己和对方应用」置灰 + 锁标，点击只 toast（规则 V1）。

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Vec2};

use crate::i18n;
use crate::store::chat_background::ChatBackgroundView;
use crate::theme;
use crate::ui::components::telegram_symbols::{self, Symbol};
use crate::ui::components::{chat_background as paint_bg, icons};

/// 标题栏高度（≈40）。
const HEADER_H: f32 = 56.0;
/// 关闭钮边长（32）。
const CLOSE_SIDE: f32 = 32.0;
/// 关闭钮距左 / 上边（各 8）。
const CLOSE_INSET: f32 = 8.0;
/// 底部按钮条内边距（左右 24 / 下 24）。
const FOOTER_PAD: f32 = 24.0;
/// 胶囊按钮高（≈34）。
const PILL_H: f32 = 34.0;
/// 提示胶囊字号（12）。
const HINT_SIZE: f32 = 12.0;
/// 气泡字号（14）。
const BUBBLE_SIZE: f32 = 14.0;
/// 自己气泡的绿底（#E3FEE0，与 `message::bubble_fill` 同值）。
const SELF_BUBBLE: Color32 = Color32::from_rgb(0xe3, 0xfe, 0xe0);

/// 预览所需的只读快照。
pub struct WallpaperPreviewState<'a> {
    /// 正在预览的背景。
    pub view: &'a ChatBackgroundView,
    /// 对话对方名称（提示与「为自己和对方应用」按钮里的 `{user}`）。
    pub peer_name: &'a str,
    /// 当前用户是不是 Premium（「为自己和对方应用」的权限）。
    pub premium: bool,
}

/// 用户触发的动作。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WallpaperPreviewAction {
    /// 「为自己应用」：`blurred` 是勾选框状态，`dark_theme_dimming` 沿用背景自带的压暗值。
    ApplyForMe {
        blurred: bool,
        dark_theme_dimming: i32,
    },
    /// 「为自己和对方应用」（仅会员）。
    ApplyForBoth {
        blurred: bool,
        dark_theme_dimming: i32,
    },
}

/// 一帧的绘制结果。
#[derive(Default)]
pub struct Outcome {
    /// 关掉预览（标题栏关闭钮 / Esc / 点击遮罩 / 应用成功后）。
    pub close: bool,
    /// 要执行的 TDLib 动作。
    pub action: Option<WallpaperPreviewAction>,
}

/// 勾选框状态存在 egui 临时数据里：预览是「每帧重建」的无状态绘制，
/// 勾选状态必须跨帧保留（按预览的 `Id` 存）。
fn blurred_id() -> egui::Id {
    egui::Id::unique("wallpaper-preview-blurred")
}

/// 画一帧全屏预览。
pub fn show(ctx: &egui::Context, state: &WallpaperPreviewState<'_>, dark: bool) -> Outcome {
    let mut out = Outcome::default();
    let screen = ctx.viewport_rect();
    if screen.width() <= 1.0 || screen.height() <= 1.0 {
        return out;
    }

    // Esc 关闭。
    if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
        out.close = true;
    }
    let blurred = ctx.data(|d| d.get_temp::<bool>(blurred_id()).unwrap_or(false));

    egui::Area::new(egui::Id::unique("wallpaper_preview"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::ZERO)
        .interactable(true)
        .show(ctx, |ui| {
            let rect = Rect::from_min_size(Pos2::ZERO, screen.size());
            // 整块区域可点（点空白处不关闭：这层不是遮罩，只有关闭钮 / Esc 关）。
            let _ = ui.allocate_rect(rect, Sense::hover());

            // ① 壁纸背景：整屏铺满，不带主题遮罩。
            let document = match &state.view.kind {
                crate::store::chat_background::BackgroundKind::Pattern { .. } => None,
                _ => paint_bg::document_texture(ui, state.view),
            };
            paint_bg::paint(
                ui,
                rect,
                CornerRadius::ZERO,
                state.view,
                dark,
                document.as_ref(),
            );

            // ② 上下压暗：花哨壁纸上标题 / 按钮仍可读。
            paint_vertical_scrim(ui, rect);

            // ③ 标题 + 关闭钮。
            let header = Rect::from_min_size(rect.min, Vec2::new(rect.width(), HEADER_H));
            let title = i18n::tr_owned("BackgroundPreview");
            widgets_text_centered(ui, header, &title, 16.0, Color32::WHITE);
            if close_button(ui, rect) {
                out.close = true;
            }

            // ④ 预览区：居中提示 + 左右气泡。
            let body = Rect::from_min_max(
                Pos2::new(rect.left() + 32.0, header.bottom()),
                Pos2::new(rect.right() - 32.0, rect.bottom() - footer_height()),
            );
            preview_bubbles(ui, body, state);

            // ⑤ 底部：模糊勾选 + 两个胶囊按钮。
            footer(ui, rect, state, blurred, &mut out);
        });

    // 勾选状态：本帧内可能被切换（`footer` 里写临时数据），下一帧生效。
    let _ = blurred;
    out
}

/// 上下两段压暗渐变（上 0.35 / 下 0.45）。
///
/// 用 1×N 的 alpha ramp 贴图整段铺，而不是逐条 `rect_filled`：按条填充时
/// 每条之间的 alpha 是硬跳变，192pt 高的区域上能清楚看到十几条横向色阶
/// （截图里就是一圈圈横纹）。
fn paint_vertical_scrim(ui: &egui::Ui, rect: Rect) {
    let top_h = 96.0f32.min(rect.height() * 0.25);
    let bottom_h = 176.0f32.min(rect.height() * 0.4);
    // 上沿最黑（0.35）→ 下沿透明。
    paint_alpha_ramp(
        ui,
        Rect::from_min_size(rect.min, Vec2::new(rect.width(), top_h)),
        0.35,
        0.0,
    );
    // 下沿最黑（0.45）→ 上沿透明。
    paint_alpha_ramp(
        ui,
        Rect::from_min_size(
            Pos2::new(rect.left(), rect.bottom() - bottom_h),
            Vec2::new(rect.width(), bottom_h),
        ),
        0.0,
        0.45,
    );
}

/// 纵向黑色 alpha 渐变：`from` → `to`（0.0-1.0）。
///
/// 贴图缓存在 egui 临时数据里（64 档足够平滑，肉眼无台阶）。
fn paint_alpha_ramp(ui: &egui::Ui, rect: Rect, from: f32, to: f32) {
    if rect.height() <= 0.0 || rect.width() <= 0.0 {
        return;
    }
    let id = egui::Id::unique(("wallpaper-scrim", (from * 255.0) as u8, (to * 255.0) as u8));
    let tex = match ui
        .ctx()
        .data(|data| data.get_temp::<egui::TextureHandle>(id))
    {
        Some(tex) => tex,
        None => {
            const N: usize = 64;
            let mut rgba = Vec::with_capacity(N * 4);
            for index in 0..N {
                let t = index as f32 / (N - 1) as f32;
                let alpha = (from + (to - from) * t).clamp(0.0, 1.0);
                rgba.extend_from_slice(&[0, 0, 0, (alpha * 255.0).round() as u8]);
            }
            let tex = ui.ctx().load_texture(
                "wallpaper-scrim",
                egui::ColorImage::from_rgba_unmultiplied([1, N], &rgba),
                egui::TextureOptions::LINEAR,
            );
            ui.ctx().data_mut(|data| data.insert_temp(id, tex.clone()));
            tex
        }
    };
    ui.painter().image(
        tex.id(),
        rect,
        Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// 左上角关闭钮（放右上角会被窗口按钮吃掉点击）。
fn close_button(ui: &egui::Ui, rect: Rect) -> bool {
    let close_rect = Rect::from_min_size(
        Pos2::new(rect.left() + CLOSE_INSET, rect.top() + CLOSE_INSET),
        Vec2::splat(CLOSE_SIDE),
    );
    let response = ui.interact(
        close_rect,
        ui.scope_id().with("wallpaper-close"),
        Sense::click(),
    );
    let fill = if response.hovered() {
        Color32::from_black_alpha(160)
    } else {
        Color32::from_black_alpha(102)
    };
    ui.painter()
        .circle_filled(close_rect.center(), CLOSE_SIDE * 0.5, fill);
    icons::paint(
        ui,
        icons::Icon::Close,
        Rect::from_center_size(close_rect.center(), Vec2::splat(20.0)),
        Color32::from_white_alpha(230),
    );
    response.clicked()
}

/// 预览区：一条居中提示胶囊 + 一左一右两个气泡（三段式）。
///
/// 三段是**挨着排**的一组：整组垂直居中，段与段之间只有 12pt；不要按三等高撒满
/// 整个预览区，否则气泡会被推到屏幕上下两端。
fn preview_bubbles(ui: &egui::Ui, body: Rect, state: &WallpaperPreviewState<'_>) {
    if body.height() <= 0.0 {
        return;
    }
    let gap = 12.0;
    let hint = i18n::tr_key_fmt("ChatBackgroundHint", &[("0", state.peer_name)]);
    let incoming = i18n::tr_owned("BackgroundPreviewLine1");
    let outgoing = i18n::tr_owned("BackgroundPreviewLine2");

    // 先量三段各自的高度，才能把整组垂直居中。
    let bubble_max = (body.width() * 0.7).max(40.0);
    let hint_h = hint_pill_height(ui, &hint);
    let incoming_h = bubble_height(ui, &incoming, bubble_max);
    let outgoing_h = bubble_height(ui, &outgoing, bubble_max);
    let total = hint_h + incoming_h + outgoing_h + gap * 2.0;
    let mut y = body.center().y - total * 0.5;

    paint_hint_pill(ui, Pos2::new(body.center().x, y + hint_h * 0.5), &hint);
    y += hint_h + gap;
    paint_bubble(
        ui,
        body,
        Pos2::new(body.center().x, y + incoming_h * 0.5),
        &incoming,
        false,
        incoming_h,
    );
    y += incoming_h + gap;
    paint_bubble(
        ui,
        body,
        Pos2::new(body.center().x, y + outgoing_h * 0.5),
        &outgoing,
        true,
        outgoing_h,
    );
}

/// 提示胶囊高度（文字高 + 上下各 4）。
fn hint_pill_height(ui: &egui::Ui, text: &str) -> f32 {
    if text.trim().is_empty() {
        return 0.0;
    }
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            egui::FontId::proportional(HINT_SIZE),
            Color32::WHITE,
        )
        .size()
        .y
        + 8.0
}

/// 气泡高度（按最大宽度折行后的文字高 + 上下各 6）。
fn bubble_height(ui: &egui::Ui, text: &str, max_width: f32) -> f32 {
    if text.trim().is_empty() {
        return 0.0;
    }
    ui.painter()
        .layout(
            text.to_owned(),
            egui::FontId::proportional(BUBBLE_SIZE),
            Color32::WHITE,
            max_width - 20.0,
        )
        .size()
        .y
        + 12.0
}

/// 居中提示胶囊。
fn paint_hint_pill(ui: &egui::Ui, center: Pos2, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(HINT_SIZE),
        Color32::WHITE,
    );
    let width = galley.size().x + 24.0;
    let height = galley.size().y + 8.0;
    let rect = Rect::from_center_size(center, Vec2::new(width, height));
    ui.painter()
        .rect_filled(rect, height * 0.5, Color32::from_black_alpha(89));
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        Color32::from_white_alpha(230),
    );
}

/// 一个聊天气泡（最大宽度 70%、圆角 16、贴边角 6、内边距 10 / 6）。
fn paint_bubble(ui: &egui::Ui, body: Rect, center: Pos2, text: &str, outgoing: bool, row_h: f32) {
    if text.trim().is_empty() {
        return;
    }
    let max_width = (body.width() * 0.7).max(40.0);
    let galley = ui.painter().layout(
        text.to_owned(),
        egui::FontId::proportional(BUBBLE_SIZE),
        if outgoing {
            Color32::from_rgb(0x1f, 0x29, 0x37)
        } else {
            // 对方气泡：白底深字（深色主题下用 gray-800 底 + gray-200 字）。
            if theme::is_dark() {
                Color32::from_rgb(0xe5, 0xe7, 0xeb)
            } else {
                Color32::from_rgb(0x1f, 0x29, 0x37)
            }
        },
        max_width - 20.0,
    );
    let size = Vec2::new(galley.size().x + 20.0, galley.size().y + 12.0)
        .min(Vec2::new(max_width, row_h.max(28.0)));
    // 左右贴边排：对方靠左、自己靠右，气泡直接靠预览区的左右缘，不额外再缩进
    // （缩进会让两个气泡挤在中间、离边很远）。
    let x = if outgoing {
        body.right() - size.x * 0.5
    } else {
        body.left() + size.x * 0.5
    };
    let rect = Rect::from_center_size(Pos2::new(x, center.y), size);
    let corners = if outgoing {
        CornerRadius {
            nw: 16,
            ne: 16,
            sw: 16,
            se: 6,
        }
    } else {
        CornerRadius {
            nw: 16,
            ne: 16,
            sw: 6,
            se: 16,
        }
    };
    let fill = if outgoing {
        SELF_BUBBLE
    } else if theme::is_dark() {
        Color32::from_rgb(0x1f, 0x29, 0x37)
    } else {
        Color32::WHITE
    };
    ui.painter().rect_filled(rect, corners, fill);
    ui.painter().galley(
        Pos2::new(rect.left() + 10.0, rect.center().y - galley.size().y * 0.5),
        galley,
        if outgoing {
            Color32::from_rgb(0x1f, 0x29, 0x37)
        } else if theme::is_dark() {
            Color32::from_rgb(0xe5, 0xe7, 0xeb)
        } else {
            Color32::from_rgb(0x1f, 0x29, 0x37)
        },
    );
}

/// 底部按钮条总高：勾选行 + 按钮行 + 上下内边距。
fn footer_height() -> f32 {
    FOOTER_PAD * 2.0 + 28.0 + 16.0 + PILL_H
}

/// 底部：模糊勾选 + 两个胶囊按钮。
fn footer(
    ui: &egui::Ui,
    rect: Rect,
    state: &WallpaperPreviewState<'_>,
    blurred: bool,
    out: &mut Outcome,
) {
    let footer_top = rect.bottom() - footer_height();
    let mut y = footer_top + FOOTER_PAD;

    // 「模糊」勾选。
    let label = i18n::tr_owned("BackgroundBlurred");
    let galley = ui.painter().layout_no_wrap(
        label.clone(),
        egui::FontId::proportional(14.0),
        Color32::WHITE,
    );
    let row_w = 20.0 + 8.0 + galley.size().x;
    let row = Rect::from_min_size(
        Pos2::new(rect.center().x - row_w * 0.5, y),
        Vec2::new(row_w, 28.0),
    );
    let check = Rect::from_center_size(
        Pos2::new(row.left() + 10.0, row.center().y),
        Vec2::splat(20.0),
    );
    let response = ui.interact(
        row.expand2(Vec2::new(4.0, 4.0)),
        ui.scope_id().with("wallpaper-blur"),
        Sense::click(),
    );
    let stroke_color = Color32::from_white_alpha(217);
    if blurred {
        ui.painter()
            .circle_filled(check.center(), 10.0, Color32::from_white_alpha(240));
        icons::paint(
            ui,
            icons::Icon::Check,
            Rect::from_center_size(check.center(), Vec2::splat(14.0)),
            theme::brand(),
        );
    } else {
        ui.painter()
            .circle_stroke(check.center(), 10.0, Stroke::new(2.0, stroke_color));
    }
    ui.painter().galley(
        Pos2::new(check.right() + 8.0, row.center().y - galley.size().y * 0.5),
        galley,
        Color32::WHITE,
    );
    if response.clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(blurred_id(), !blurred));
    }
    y += 28.0 + 16.0;

    // 两个胶囊按钮：并排居中，挤不下就换行。
    let apply_me = i18n::tr_owned("ApplyWallpaperForMe");
    let apply_both = i18n::tr_key_fmt("ApplyWallpaperForMeAndPeer", &[("0", state.peer_name)]);
    let me_galley = ui.painter().layout_no_wrap(
        apply_me.clone(),
        egui::FontId::proportional(14.0),
        Color32::WHITE,
    );
    let both_galley = ui.painter().layout_no_wrap(
        apply_both.clone(),
        egui::FontId::proportional(14.0),
        Color32::WHITE,
    );
    let me_w = me_galley.size().x + 40.0;
    // 非会员的第二个按钮前面加锁标。
    let both_w = both_galley.size().x + 40.0 + if state.premium { 0.0 } else { 20.0 };
    let total = me_w + 8.0 + both_w;
    let mut x = rect.center().x - total * 0.5;
    if pill_button(
        ui,
        Rect::from_min_size(Pos2::new(x, y), Vec2::new(me_w, PILL_H)),
        &apply_me,
        true,
    ) {
        out.action = Some(WallpaperPreviewAction::ApplyForMe {
            blurred,
            dark_theme_dimming: state.view.dark_theme_dimming,
        });
    }
    x += me_w + 8.0;
    let both_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(both_w, PILL_H));
    if !state.premium {
        // 锁标画在文字左侧。
        telegram_symbols::paint_symbol(
            ui,
            Symbol::Lock,
            Rect::from_center_size(
                Pos2::new(both_rect.left() + 20.0, both_rect.center().y),
                Vec2::splat(14.0),
            ),
            Color32::from_white_alpha(200),
        );
    }
    if pill_button(ui, both_rect, &apply_both, state.premium) {
        out.action = Some(WallpaperPreviewAction::ApplyForBoth {
            blurred,
            dark_theme_dimming: state.view.dark_theme_dimming,
        });
    }
}

/// 胶囊按钮（白 16% 底、胶囊圆角、左右 20 / 上下 8 内边距、14 号字）。
///
/// `enabled = false` 时置灰且**不返回 true**：点击由调用方（App）决定是否 toast，
/// 这里只负责「看着是禁用的、点不动」。
fn pill_button(ui: &egui::Ui, rect: Rect, label: &str, enabled: bool) -> bool {
    let response = ui.interact(rect, ui.scope_id().with(label), Sense::click());
    let base = if enabled { 41u8 } else { 26u8 };
    let fill = if !enabled {
        Color32::from_white_alpha(20)
    } else if response.hovered() {
        Color32::from_white_alpha(66)
    } else {
        Color32::from_white_alpha(base)
    };
    ui.painter().rect_filled(rect, PILL_H * 0.5, fill);
    let color = if enabled {
        Color32::WHITE
    } else {
        Color32::from_white_alpha(140)
    };
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), egui::FontId::proportional(14.0), color);
    let offset = if enabled { 0.0 } else { 10.0 };
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5 + offset,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
    enabled && response.clicked()
}

/// 居中单行文字。
fn widgets_text_centered(ui: &egui::Ui, rect: Rect, text: &str, size: f32, color: Color32) {
    if text.trim().is_empty() {
        return;
    }
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), egui::FontId::proportional(size), color);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
}
