//! 开屏动画（授权态未稳定时）。
//!
//! 不闪业务页面）
//! 这里做成开屏：应用图标淡入 + 品牌色柔光，状态写在下方文本里（不再画旋转环）。
//!
//! 时间线（毫秒，刻意克制）：
//!   0-420  图标轻微放大淡入（0.94 → 1）+ 一层柔光
//!   0-     品牌色底面柔光淡入，之后极缓慢呼吸
//!   140-   「tdeeeg」上浮 8pt 淡入
//!   320-   状态文案淡入（呼吸 + 三点）
//!   480-   底部版本号淡入
//!
//! 退场（授权态决定后）：图标与文字先快速淡出，随后一块圆形遮罩从中心向外展开，
//! 把下面已经画好的页面「揭开」——egui 只能矩形裁剪，所以这里反过来做：
//! 用一圈不透明的环形 mesh 盖住圆外区域（圆心留洞），洞半径随时间增大到盖满整窗。
//! 非退场阶段（alpha == 1）则先在正文区铺满不透明 curtain 底再画内容：已登录时
//! 主界面会先画在下面，没有这层底会话列表会从开屏图标/文字背后直接透出来。
//! 绘制区域由调用方经 `overlay_rect` 选定：桌面是标题栏以下的正文区，安卓是整窗
//! （含顶部状态栏安全区与应用标题栏），因此安卓的遮罩会把应用自己的标题栏也盖住。
//!
//! 失败态（TDLib 起不来 / 缺 API 凭据）直接在开屏上显示错误 +
//! 「重试」「登录设置」两个入口，不把用户卡在一个永远转圈的白屏上。

use std::f32::consts::TAU;

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Stroke, Vec2};

use crate::auth::{AuthAction, AuthSession};
use crate::theme;
use crate::ui::components::icons::Icon;
use crate::ui::components::{icons, settings_kit};

const ICON_SIZE: f32 = 104.0;
/// 图标入场时长
const ENTRY_MS: f32 = 420.0;

/// 开屏遮罩的绘制区域：安卓整窗（包含顶部状态栏安全区与应用自己的标题栏），
/// 桌面保持调用方传入的正文区（标题栏以下，不盖标题栏）。
///
/// `android` 由调用方传 `cfg!(target_os = "android")`；显式入参让桌面无头单测也能
/// 覆盖安卓分支，不必依赖编译目标。
pub fn overlay_rect(android: bool, body_rect: Rect, viewport_rect: Rect) -> Rect {
    if android {
        viewport_rect
    } else {
        body_rect
    }
}

/// 画开屏。alpha 用于授权态决定后的淡出；elapsed 用于入场动画。
/// curtain 是开屏遮罩的底色：非退场阶段整块铺底，退场阶段作为环形遮罩底色
/// （云母模式下由 App 传入近似云母的中性色）。
/// 绘制区域 = 传入 Ui 的 `available_rect_before_wrap()`（`show_splash` 用 `max_rect`
/// 固定成 `overlay_rect` 选出的 rect），所有形状与裁剪都收在这个区域内。
pub fn draw(
    ui: &mut egui::Ui,
    auth: &AuthSession,
    boot_error: Option<&str>,
    connection: &str,
    note: Option<&str>,
    elapsed: std::time::Duration,
    alpha: f32,
    curtain: Color32,
) -> Option<AuthAction> {
    // 只画在传入区域里：退场遮罩的环形网格会伸出 rect，不夹裁剪会糊到区域外
    let prev_clip = ui.clip_rect();
    ui.set_clip_rect(ui.available_rect_before_wrap().intersect(prev_clip));
    let action = draw_inner(
        ui,
        SplashFrame {
            auth,
            boot_error,
            connection,
            note,
            elapsed,
            alpha,
            curtain,
        },
    );
    ui.set_clip_rect(prev_clip);
    action
}

/// 开屏一帧的输入（参数较多，收进结构体）。
struct SplashFrame<'a> {
    auth: &'a AuthSession,
    boot_error: Option<&'a str>,
    connection: &'a str,
    note: Option<&'a str>,
    elapsed: std::time::Duration,
    alpha: f32,
    curtain: Color32,
}

/// 真正的绘制逻辑（外层只负责夹裁剪）。
fn draw_inner(ui: &mut egui::Ui, frame: SplashFrame<'_>) -> Option<AuthAction> {
    let SplashFrame {
        auth,
        boot_error,
        connection,
        note,
        elapsed,
        alpha,
        curtain,
    } = frame;
    let alpha = alpha.clamp(0.0, 1.0);
    let rect = ui.available_rect_before_wrap();
    // 调试：TD_SPLASH_AT=<毫秒> 把入场动画冻结在指定时刻（截图用）
    let elapsed = frozen_elapsed().unwrap_or(elapsed);
    let elapsed_ms = elapsed.as_secs_f32() * 1000.0;
    let t = elapsed.as_secs_f32();
    let exit = 1.0 - alpha;

    let center = rect.center() + Vec2::new(0.0, -34.0 - 8.0 * exit);
    // 小窗口按比例收缩，别把图标顶出画面
    let icon = ICON_SIZE.min(rect.width() * 0.26).min(rect.height() * 0.30) * (1.0 - 0.03 * exit);
    let brand = theme::brand();
    let dark = theme::is_dark();

    let pop = ease_out((elapsed_ms / ENTRY_MS).clamp(0.0, 1.0));
    let intro = ease_out((elapsed_ms / 620.0).clamp(0.0, 1.0));
    let pulse = 0.5 + 0.5 * (t * 0.9).sin();

    // 状态文案：开屏期间在名字下方；出错时不画
    let status = if boot_error.is_none() {
        let label = note.unwrap_or_else(|| auth.state.label());
        Some(if connection.is_empty() || connection == "离线" {
            label.to_owned()
        } else {
            format!("{label} · {connection}")
        })
    } else {
        None
    };

    if exit > 0.0 {
        // ── 退场：圆形遮罩从中心向外展开 ───────────────────────────
        // 0..18% 先让图标/文字淡出，之后洞口才开始扩散，
        // 避免页面直接从图标身上「穿过去」
        let hole = ((exit - 0.18) / 0.82).clamp(0.0, 1.0);
        let max_r = farthest_corner(rect, center) + 2.0;
        let hole_r = ease_in_out(hole) * max_r;
        paint_curtain(
            ui,
            rect,
            center,
            hole_r,
            curtain,
            brand,
            dark,
            (1.0 - hole).powi(2),
        );

        let content = (1.0 - exit / 0.28).clamp(0.0, 1.0);
        if content > 0.0 {
            paint_content(
                ui,
                PaintArgs {
                    rect,
                    center,
                    icon,
                    brand,
                    dark,
                    pop,
                    intro,
                    pulse,
                    elapsed_ms,
                    t,
                    alpha: content,
                    status: status.as_deref(),
                },
            );
        }
        ui.ctx()
            .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
        return None;
    }

    // ── 非退场阶段：先用不透明遮罩铺满绘制区域，再画开屏内容 ──────────────
    // 已登录用户启动时 view 很快就是 Main，主界面已经画在下面，这里只是把
    // alpha=1 的开屏叠上去；没有这层底，会话列表会从图标/文字背后完整透出。
    // rect 由调用方 `overlay_rect` 选定：桌面是标题栏以下的正文区（外层裁剪不碰标题栏），
    // 安卓是整屏，且在标题栏之后绘制，会把应用标题栏和状态栏安全区一并盖住。
    // 退场阶段（exit > 0）不能铺这层底：底 fill 会挡住环形 mesh 中心正在「揭开」的洞。
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::ZERO, curtain);

    paint_content(
        ui,
        PaintArgs {
            rect,
            center,
            icon,
            brand,
            dark,
            pop,
            intro,
            pulse,
            elapsed_ms,
            t,
            alpha,
            status: status.as_deref(),
        },
    );

    // 失败态：错误卡片 + 重试 / 登录设置
    if let Some(error) = boot_error {
        return error_card(ui, rect, error, alpha, elapsed_ms);
    }
    None
}

/// `paint_content` 的绘制状态（参数较多，收进结构体）。
struct PaintArgs<'a> {
    rect: Rect,
    center: Pos2,
    icon: f32,
    brand: Color32,
    dark: bool,
    pop: f32,
    intro: f32,
    pulse: f32,
    elapsed_ms: f32,
    t: f32,
    alpha: f32,
    status: Option<&'a str>,
}

/// 开屏主体：柔光 + 图标 + 品牌名 + 状态文案 + 版本号，整体乘 alpha。
fn paint_content(ui: &egui::Ui, args: PaintArgs<'_>) {
    let PaintArgs {
        rect,
        center,
        icon,
        brand,
        dark,
        pop,
        intro,
        pulse,
        elapsed_ms,
        t,
        alpha,
        status,
    } = args;
    if alpha <= 0.0 {
        return;
    }
    let icon_alpha = ease_out((elapsed_ms / 300.0).clamp(0.0, 1.0)) * alpha;

    // 底面柔光：一层径向渐变贴图（避免多层同心圆叠出色带）
    if let Some(glow) = radial_texture(ui.ctx()) {
        let radius = rect.width().min(rect.height()) * 0.46;
        let strength = (if dark { 0.15 } else { 0.10 }) * (0.92 + 0.08 * pulse) * intro * alpha;
        ui.painter().image(
            glow.id(),
            Rect::from_center_size(center, Vec2::splat(radius * 2.0)),
            UV_FULL,
            with_alpha(brand, strength),
        );
    }
    // 图标背后的品牌色柔光
    if let Some(glow) = radial_texture(ui.ctx()) {
        let halo = icon * (0.95 + 0.03 * pulse);
        ui.painter().image(
            glow.id(),
            Rect::from_center_size(center, Vec2::splat(halo * 2.0)),
            UV_FULL,
            with_alpha(
                brand,
                (if dark { 0.38 } else { 0.22 }) * alpha * (0.85 + 0.15 * pulse),
            ),
        );
    }
    // 很淡的投影：浅色云母上图标本身发白，需要一点分离
    if let Some(glow) = radial_texture(ui.ctx()) {
        ui.painter().image(
            glow.id(),
            Rect::from_center_size(
                center + Vec2::new(0.0, icon * 0.09),
                Vec2::splat(icon * 1.16),
            ),
            UV_FULL,
            with_alpha(
                Color32::from_rgb(10, 14, 26),
                (if dark { 0.28 } else { 0.12 }) * icon_alpha,
            ),
        );
    }

    // 应用图标：轻微放大淡入（0.94 → 1），不做回弹
    let size = icon * (0.94 + 0.06 * pop);
    if let Some(texture) = icon_texture(ui.ctx()) {
        ui.painter().image(
            texture.id(),
            Rect::from_center_size(center, Vec2::splat(size)),
            UV_FULL,
            Color32::WHITE.gamma_multiply(icon_alpha),
        );
    } else {
        // 图标解码失败：画一条品牌色圆环兜底，保证开屏不是空白
        ui.painter().circle_stroke(
            center,
            size * 0.45,
            Stroke::new(3.0, brand.gamma_multiply(icon_alpha)),
        );
    }

    // 应用名（整体上浮淡入）
    let name_y = center.y + size * 0.5 + 40.0;
    let name_a = ease_out(((elapsed_ms - 140.0) / 460.0).clamp(0.0, 1.0)) * alpha;
    paint_tracked(
        ui,
        Pos2::new(center.x, name_y + (1.0 - name_a / alpha.max(0.001)) * 8.0),
        "tdeeeg",
        24.0,
        1.2,
        theme::text_primary().gamma_multiply(name_a),
    );

    // 状态文案 + 呼吸三点（开屏唯一的「还在加载」指示）
    if let Some(label) = status {
        paint_status(
            ui,
            Pos2::new(center.x, name_y + 26.0),
            label,
            t,
            elapsed_ms,
            alpha,
        );
    }

    // 底部版本号
    let version = format!("tdeeeg egui · v{}", env!("CARGO_PKG_VERSION"));
    let ver_alpha = ease_out(((elapsed_ms - 480.0) / 520.0).clamp(0.0, 1.0)) * alpha * 0.9;
    paint_centered(
        ui,
        Pos2::new(rect.center().x, rect.bottom() - 22.0 + 8.0 * (1.0 - alpha)),
        &version,
        11.0,
        theme::text_faint().gamma_multiply(ver_alpha),
    );
}

/// 退场遮罩：圆心留洞、圆外用环形 mesh 盖住（洞边缘 30pt 羽化）。
/// egui 只支持矩形裁剪，所以用「盖住圆外」来实现圆形遮罩。
fn paint_curtain(
    ui: &egui::Ui,
    rect: Rect,
    center: Pos2,
    hole_r: f32,
    curtain: Color32,
    brand: Color32,
    dark: bool,
    glow: f32,
) {
    let max_r = farthest_corner(rect, center) + 2.0;
    if hole_r < max_r {
        const FEATHER: f32 = 30.0;
        const SEGMENTS: usize = 120;
        let radii = [hole_r, hole_r + FEATHER, max_r];
        let alphas = [0.0, 1.0, 1.0];
        let mut mesh = egui::Mesh::default();
        for (r, a) in radii.iter().zip(alphas.iter()) {
            let color = with_alpha(curtain, *a);
            for j in 0..=SEGMENTS {
                let ang = j as f32 / SEGMENTS as f32 * TAU;
                let pos = center + Vec2::new(ang.cos(), ang.sin()) * *r;
                mesh.colored_vertex(pos, color);
            }
        }
        let stride = (SEGMENTS + 1) as u32;
        for i in 0..2u32 {
            for j in 0..SEGMENTS as u32 {
                let a = i * stride + j;
                let b = a + 1;
                let c = a + stride;
                let d = c + 1;
                mesh.add_triangle(a, c, b);
                mesh.add_triangle(b, c, d);
            }
        }
        ui.painter().add(egui::Shape::mesh(mesh));
    }

    // 遮罩上的柔光：保持开屏观感，并随洞口扩散一起淡出
    if glow > 0.0 {
        if let Some(tex) = radial_texture(ui.ctx()) {
            let radius = rect.width().min(rect.height()) * 0.46;
            let strength = (if dark { 0.15 } else { 0.10 }) * glow;
            ui.painter().image(
                tex.id(),
                Rect::from_center_size(center, Vec2::splat(radius * 2.0)),
                UV_FULL,
                with_alpha(brand, strength),
            );
        }
    }
}

fn farthest_corner(rect: Rect, center: Pos2) -> f32 {
    [
        rect.left_top(),
        rect.right_top(),
        rect.left_bottom(),
        rect.right_bottom(),
    ]
    .iter()
    .map(|p| p.distance(center))
    .fold(0.0_f32, f32::max)
}

/// 带字距的居中文本（品牌名用）。
fn paint_tracked(
    ui: &egui::Ui,
    center: Pos2,
    text: &str,
    size: f32,
    tracking: f32,
    color: Color32,
) {
    if color.a() == 0 || text.is_empty() {
        return;
    }
    let font = FontId::proportional(size);
    let painter = ui.painter();
    // 逐字前进宽度 = 前缀宽度差（字符数很少，每帧最多 7 次排版）
    let mut advances: Vec<(char, f32)> = Vec::new();
    let mut prefix = String::new();
    let mut prev = 0.0_f32;
    for ch in text.chars() {
        prefix.push(ch);
        let w = painter
            .layout_no_wrap(prefix.clone(), font.clone(), color)
            .size()
            .x;
        advances.push((ch, (w - prev).max(0.0)));
        prev = w;
    }
    let count = advances.len() as f32;
    let total: f32 = advances.iter().map(|(_, w)| *w).sum::<f32>() + tracking * (count - 1.0);
    let mut x = center.x - total * 0.5;
    for (ch, adv) in &advances {
        let galley = painter.layout_no_wrap(ch.to_string(), font.clone(), color);
        painter.galley(
            Pos2::new(x, center.y - galley.size().y * 0.5),
            galley,
            color,
        );
        x += adv + tracking;
    }
}

/// 状态文案（呼吸）+ 依次点亮的三点。
fn paint_status(ui: &egui::Ui, center: Pos2, label: &str, t: f32, elapsed_ms: f32, alpha: f32) {
    let p = ((elapsed_ms - 320.0) / 520.0).clamp(0.0, 1.0);
    if p <= 0.0 || label.is_empty() {
        return;
    }
    let e = ease_out(p);
    let a = e * alpha;
    let breath = 0.82 + 0.18 * (t * 1.9).sin();
    let color = with_alpha(theme::text_muted(), a * breath);
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(label.to_owned(), FontId::proportional(13.5), color);
    let text_w = galley.size().x;
    // 文字自身水平居中；三点作为后缀，不把文字挤偏 8pt（呼吸明灭时看着歪）。
    let text_x = center.x - text_w * 0.5;
    let y = center.y + (1.0 - e) * 8.0;
    painter.galley(Pos2::new(text_x, y - galley.size().y * 0.5), galley, color);
    for i in 0..3 {
        let ph = (t * 1.7 - i as f32 * 0.24).rem_euclid(1.4) / 1.4;
        let da = (ph * std::f32::consts::PI).sin().max(0.0) * a * 0.8;
        painter.circle_filled(
            Pos2::new(text_x + text_w + 7.0 + i as f32 * 4.5, y),
            1.5,
            with_alpha(theme::text_muted(), da),
        );
    }
}

/// 启动失败：在开屏中央显示错误与两个出口。
fn error_card(
    ui: &mut egui::Ui,
    area: Rect,
    error: &str,
    alpha: f32,
    elapsed_ms: f32,
) -> Option<AuthAction> {
    let card_w = 460.0f32.min(area.width() - 48.0);
    let wrap_w = card_w - 48.0;
    let body = ui.painter().layout(
        error.to_owned(),
        FontId::proportional(12.5),
        theme::text_muted().gamma_multiply(alpha),
        wrap_w,
    );
    let hint_text = if error.contains("API") || error.contains("凭据") {
        crate::i18n::tr_text(
            "可在登录设置里填写自定义 API ID / Hash，或设置环境变量 TG_API_ID / TG_API_HASH。",
        )
    } else {
        crate::i18n::tr_text("可在登录设置里检查 API 参数，或点「重试」重新加载 TDLib。")
    };
    let hint = ui.painter().layout(
        hint_text.to_owned(),
        FontId::proportional(12.0),
        theme::text_faint().gamma_multiply(alpha),
        wrap_w,
    );
    let card_h = 58.0 + body.size().y + 10.0 + hint.size().y + 56.0;
    // 错误卡片也做一次轻微上浮入场
    let rise = (1.0 - ease_out((elapsed_ms / 360.0).clamp(0.0, 1.0))) * 10.0;
    let card = Rect::from_center_size(
        area.center() + Vec2::new(0.0, rise),
        Vec2::new(card_w, card_h.max(220.0)),
    );

    ui.painter()
        .rect_filled(card, 16.0, theme::card_bg().gamma_multiply(alpha));
    ui.painter().rect_stroke(
        card,
        16.0,
        Stroke::new(1.0, theme::divider().gamma_multiply(alpha)),
        egui::StrokeKind::Inside,
    );
    let inner = card.shrink(24.0);
    let mut y = inner.top();
    // 标题行（错误图标 + 标题）
    icons::paint(
        ui,
        Icon::AlertTriangle,
        Rect::from_min_size(Pos2::new(inner.left(), y + 1.0), Vec2::splat(18.0)),
        theme::error().gamma_multiply(alpha),
    );
    let title = ui.painter().layout_no_wrap(
        crate::i18n::tr_text("TDLib 启动失败").to_owned(),
        FontId::proportional(16.0),
        theme::text_primary().gamma_multiply(alpha),
    );
    ui.painter().galley(
        Pos2::new(inner.left() + 26.0, y + 10.0 - title.size().y * 0.5),
        title,
        theme::text_primary(),
    );
    y += 34.0;
    ui.painter().galley(
        Pos2::new(inner.left(), y),
        body.clone(),
        theme::text_muted(),
    );
    y += body.size().y + 10.0;
    ui.painter().galley(
        Pos2::new(inner.left(), y),
        hint.clone(),
        theme::text_faint(),
    );

    // 按钮行：重试（主）+ 登录设置（次）
    let buttons_rect = Rect::from_min_max(
        Pos2::new(inner.left(), card.bottom() - 48.0),
        Pos2::new(inner.right(), card.bottom() - 16.0),
    );
    let mut action = None;
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(buttons_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.set_opacity(alpha);
            if settings_kit::button(ui, "重试", true) {
                action = Some(AuthAction::RetryStartup);
            }
            ui.add_space(8.0);
            if settings_kit::button(ui, "登录设置", false) {
                action = Some(AuthAction::ToggleLoginSettings);
            }
        },
    );
    // 错误态也持续重绘（hover 态需要即时反馈）
    ui.ctx()
        .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
    action
}

fn paint_centered(ui: &egui::Ui, center: Pos2, text: &str, size: f32, color: Color32) {
    if text.is_empty() || color.a() == 0 {
        return;
    }
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    ui.painter().galley(
        Pos2::new(
            center.x - galley.size().x * 0.5,
            center.y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
}

// ── 缓动 / 颜色小工具 ───────────────────────────────────────────

fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    color.gamma_multiply(alpha.clamp(0.0, 1.0))
}

/// 整张贴图（贴图 UV 恒等映射）
const UV_FULL: Rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));

/// 径向渐变贴图（中心白 → 边缘透明，smoothstep 衰减），按 Context 缓存。
fn radial_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique("splash_radial_tex");
    if let Some(texture) = ctx.data_mut(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(texture);
    }
    const N: usize = 128;
    let mut pixels = Vec::with_capacity(N * N);
    for y in 0..N {
        for x in 0..N {
            let dx = (x as f32 + 0.5) / N as f32 * 2.0 - 1.0;
            let dy = (y as f32 + 0.5) / N as f32 * 2.0 - 1.0;
            let d = (dx * dx + dy * dy).sqrt().clamp(0.0, 1.0);
            let a = 1.0 - d;
            let a = a * a * (3.0 - 2.0 * a); // smoothstep
            pixels.push(Color32::from_rgba_unmultiplied(
                255,
                255,
                255,
                (a * 255.0).round() as u8,
            ));
        }
    }
    let image = egui::ColorImage::new([N, N], pixels);
    let texture = ctx.load_texture("splash-radial", image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    Some(texture)
}

/// 调试钩子：TD_SPLASH_AT=<毫秒> 冻结开屏动画时刻（只读一次环境变量）。
fn frozen_elapsed() -> Option<std::time::Duration> {
    static FROZEN: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    FROZEN
        .get_or_init(|| {
            std::env::var("TD_SPLASH_AT")
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
        })
        .map(std::time::Duration::from_millis)
}

/// 应用图标纹理（assets/app/icon-512.png），按 Context 缓存。
fn icon_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique("splash_app_icon_tex");
    if let Some(texture) = ctx.data_mut(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(texture);
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(crate::assets::bytes(
        "assets/app/icon-512.png",
    )));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    buf.truncate(info.buffer_size());
    let image =
        egui::ColorImage::from_rgba_unmultiplied([info.width as usize, info.height as usize], &buf);
    let texture = ctx.load_texture("splash-app-icon", image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    Some(texture)
}

#[cfg(test)]
mod tests {
    //! 开屏遮罩：非退场阶段必须先铺不透明 curtain，退场阶段只能走环形 mesh。

    use super::*;
    use crate::auth::AuthSession;
    use eframe::egui::{CornerRadius, RawInput, Shape};

    fn screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))
    }

    /// 按真实调用方式跑一帧：开屏画在 `body`（标题栏以下），返回输出与正文区域。
    fn frame(
        ctx: &egui::Context,
        alpha: f32,
        boot_error: Option<&str>,
        curtain: Color32,
    ) -> (egui::FullOutput, Rect) {
        let body = Rect::from_min_max(Pos2::new(0.0, 32.0), screen().max);
        let auth = AuthSession::new();
        let output = ctx.run_ui(
            RawInput {
                screen_rect: Some(screen()),
                ..Default::default()
            },
            |ui| {
                // 与 show_splash 一致：用 scope_builder 把开屏限制在正文区域
                ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                    let _ = draw(
                        ui,
                        &auth,
                        boot_error,
                        "在线",
                        None,
                        std::time::Duration::from_millis(700),
                        alpha,
                        curtain,
                    );
                });
            },
        );
        (output, body)
    }

    /// 查找「覆盖整个正文区域、直角、不透明 curtain」的填充矩形；返回绘制顺序下标。
    fn opaque_curtain_index(
        output: &egui::FullOutput,
        curtain: Color32,
        body: Rect,
    ) -> Option<usize> {
        output.shapes.iter().position(|clipped| {
            matches!(
                &clipped.shape,
                Shape::Rect(shape)
                    if shape.fill == curtain
                        && shape.fill.a() == 255
                        && shape.corner_radius == CornerRadius::ZERO
                        && shape.rect == body
                        && clipped.clip_rect == body
            )
        })
    }

    #[test]
    fn curtain_bg_is_always_opaque() {
        // Android 等非云母走 window_bg()，桌面云母走近似中性色，两条都必须 alpha 255
        for mica in [true, false] {
            assert_eq!(
                theme::curtain_bg(mica).a(),
                255,
                "开屏遮罩底色必须不透明（mica={mica}）"
            );
        }
    }

    #[test]
    fn non_exit_phase_paints_opaque_curtain_under_content() {
        let ctx = egui::Context::default();
        let curtain = Color32::from_rgb(0xee, 0xf3, 0xf8);
        let (mut output, body) = frame(&ctx, 1.0, None, curtain);
        let index = opaque_curtain_index(&output, curtain, body)
            .expect("非退场阶段必须先铺一层覆盖正文区域的不透明 curtain");
        assert_eq!(index, 0, "遮罩必须是开屏的第一层，内容都画在它之后");
        assert!(
            output.shapes.len() > 1,
            "遮罩之后还必须画开屏内容（图标 / 文案 / 版本号）"
        );
        // 裁剪被收在正文区域内：遮罩不能糊到标题栏
        let clip = output.shapes[index].clip_rect;
        assert_eq!(clip, body, "遮罩只能画在标题栏以下的正文区域");
        output.textures_delta.clear();
    }

    #[test]
    fn boot_error_card_stays_above_curtain() {
        let ctx = egui::Context::default();
        let curtain = Color32::from_rgb(0x1a, 0x22, 0x27);
        let (mut output, body) = frame(&ctx, 1.0, Some("TDLib 初始化失败"), curtain);
        let index =
            opaque_curtain_index(&output, curtain, body).expect("错误态同样要先铺不透明 curtain");
        assert_eq!(index, 0, "错误态下遮罩也必须是最底层");
        let card_after = output.shapes.iter().skip(index + 1).any(|clipped| {
            matches!(
                &clipped.shape,
                Shape::Rect(rect)
                    if rect.corner_radius != CornerRadius::ZERO && rect.rect != body
            )
        });
        assert!(card_after, "错误卡片必须画在遮罩之上，不能被盖住");
        output.textures_delta.clear();
    }

    #[test]
    fn exit_phase_keeps_ring_mesh_without_solid_fill() {
        let ctx = egui::Context::default();
        let curtain = Color32::from_rgb(0x1a, 0x22, 0x27);
        let (mut output, body) = frame(&ctx, 0.5, None, curtain);
        // 退场阶段整屏实心底会堵死环形 mesh 中心的透明洞，必须不存在
        assert!(
            opaque_curtain_index(&output, curtain, body).is_none(),
            "退场阶段不能再铺整块实心遮罩，否则圆形揭示动画被挡死"
        );
        // 环形遮罩是无贴图 mesh（有贴图的 Mesh 是柔光贴图），顶点数远超一个矩形贴图
        let ring = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                Shape::Mesh(mesh)
                    if mesh.texture_id == egui::TextureId::default()
                        && mesh.vertices.len() > 100 =>
                {
                    Some((mesh, clipped.clip_rect))
                }
                _ => None,
            });
        let (ring, clip) = ring.expect("退场阶段必须画环形遮罩 mesh");
        assert_eq!(clip, body, "环形遮罩也要裁剪在正文区域内，不能盖标题栏");
        assert!(
            ring.vertices.iter().any(|v| v.color.a() == 255),
            "圆外必须是 alpha 255 的不透明 curtain，才能盖住页面"
        );
        assert!(
            ring.vertices.iter().any(|v| v.color.a() == 0),
            "圆心必须保留透明洞，让下面的页面透出来"
        );
        output.textures_delta.clear();
    }

    /// 模拟 `ui_frame` 的整窗布局：先状态栏安全区占位（安卓 24pt），再画应用标题栏（32pt，
    /// 用醒目的 `title_fill` 标记底色），之后才由开屏按 `overlay_rect` 选区域并绘制。
    /// 返回 (输出, 正文区域, 整窗区域, 标题栏底色)。
    fn window_frame(
        ctx: &egui::Context,
        android: bool,
        alpha: f32,
        curtain: Color32,
    ) -> (egui::FullOutput, Rect, Rect, Color32) {
        let screen = if android {
            Rect::from_min_size(Pos2::ZERO, Vec2::new(390.0, 800.0))
        } else {
            screen()
        };
        let safe_top = if android { 24.0 } else { 0.0 };
        let title_fill = Color32::from_rgb(0xff, 0x00, 0x2e);
        let auth = AuthSession::new();
        let mut body = Rect::NOTHING;
        let output = ctx.run_ui(
            RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                // 与 ui_frame 相同顺序：状态栏安全区占位 → 应用标题栏 → 记录 body_rect
                egui::Panel::top("test_status_safe")
                    .resizable(false)
                    .exact_size(safe_top)
                    .show_separator_line(false)
                    .frame(egui::Frame::new())
                    .show(ui, |_| {});
                egui::Panel::top("test_title_bar")
                    .resizable(false)
                    .exact_size(32.0)
                    .show_separator_line(false)
                    .frame(egui::Frame::new())
                    .show(ui, |ui| {
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 32.0),
                            egui::Sense::hover(),
                        );
                        ui.painter().rect_filled(rect, 0.0, title_fill);
                    });
                body = ui.available_rect_before_wrap();
                // 与 App::draw_splash_alpha 相同：桌面=正文区 / 安卓=整窗
                let rect = overlay_rect(android, body, ui.ctx().viewport_rect());
                let data = crate::ui::layout::splash_login::SplashData {
                    auth: &auth,
                    boot_error: None,
                    connection: "在线",
                    note: None,
                    elapsed: std::time::Duration::from_millis(700),
                    alpha,
                    curtain,
                };
                let _ = crate::ui::layout::splash_login::show_splash(ui, rect, &data);
            },
        );
        (output, body, screen, title_fill)
    }

    /// 测试前提：找先画出来的标题栏底色矩形（绘制下标、矩形）。
    fn title_bar_shape(output: &egui::FullOutput, title_fill: Color32) -> (usize, Rect) {
        output
            .shapes
            .iter()
            .enumerate()
            .find_map(|(index, clipped)| match &clipped.shape {
                Shape::Rect(rect) if rect.fill == title_fill => Some((index, rect.rect)),
                _ => None,
            })
            .expect("测试前提：标题栏必须在开屏之前先画出来")
    }

    #[test]
    fn overlay_rect_is_full_window_on_android_and_body_on_desktop() {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(390.0, 800.0));
        let body = Rect::from_min_max(Pos2::new(0.0, 56.0), screen.max);
        assert_eq!(overlay_rect(true, body, screen), screen, "安卓整窗");
        assert_eq!(overlay_rect(false, body, screen), body, "桌面只盖正文区");
    }

    #[test]
    fn android_full_screen_curtain_covers_status_bar_and_title_bar() {
        let ctx = egui::Context::default();
        let curtain = Color32::from_rgb(0x1a, 0x22, 0x27);
        let (mut output, body, screen, title_fill) = window_frame(&ctx, true, 1.0, curtain);
        // 前提：状态栏安全区 + 标题栏已先占掉顶部 56pt，正文区不是整窗
        assert!(
            body.top() >= 56.0 - 0.01 && body != screen,
            "正文区必须在标题栏以下：{body:?}"
        );
        let (title_index, title_rect) = title_bar_shape(&output, title_fill);
        assert!(
            title_rect.top() < 56.0 && title_rect.bottom() <= 56.01,
            "标题栏必须位于屏幕顶部：{title_rect:?}"
        );
        // 安卓：第一层就是覆盖整窗（含状态栏安全区 + 标题栏）的不透明 curtain，
        // 裁剪也是整窗，且画在标题栏之后才能把它盖住。
        let index = opaque_curtain_index(&output, curtain, screen)
            .expect("安卓非退场阶段必须铺覆盖整屏的不透明 curtain");
        assert!(
            index > title_index,
            "整屏遮罩必须画在标题栏之后：curtain={index}, title={title_index}"
        );
        assert!(
            output.shapes[index].clip_rect.contains_rect(title_rect),
            "整屏遮罩的裁剪必须包含状态栏安全区与标题栏"
        );
        output.textures_delta.clear();
    }

    #[test]
    fn desktop_curtain_still_stops_below_title_bar() {
        let ctx = egui::Context::default();
        let curtain = Color32::from_rgb(0xee, 0xf3, 0xf8);
        let (mut output, body, _screen, title_fill) = window_frame(&ctx, false, 1.0, curtain);
        let (title_index, title_rect) = title_bar_shape(&output, title_fill);
        let index = opaque_curtain_index(&output, curtain, body)
            .expect("桌面仍只在标题栏以下铺不透明 curtain");
        assert!(index > title_index, "桌面遮罩同样画在标题栏之后");
        assert_eq!(
            output.shapes[index].clip_rect, body,
            "桌面裁剪必须收在正文区"
        );
        assert!(
            title_rect.bottom() <= body.top() + 0.01
                && !output.shapes[index].clip_rect.contains(title_rect.center()),
            "桌面标题栏不能被开屏遮罩覆盖：title={title_rect:?}, body={body:?}"
        );
        output.textures_delta.clear();
    }

    #[test]
    fn android_exit_phase_ring_mesh_covers_whole_window() {
        let ctx = egui::Context::default();
        let curtain = Color32::from_rgb(0x1a, 0x22, 0x27);
        let (mut output, _body, screen, title_fill) = window_frame(&ctx, true, 0.5, curtain);
        let (title_index, title_rect) = title_bar_shape(&output, title_fill);
        assert!(
            opaque_curtain_index(&output, curtain, screen).is_none(),
            "安卓退场阶段同样不能铺整块实心底（会堵死中心的透明洞）"
        );
        let ring = output
            .shapes
            .iter()
            .enumerate()
            .find_map(|(index, clipped)| match &clipped.shape {
                Shape::Mesh(mesh)
                    if mesh.texture_id == egui::TextureId::default()
                        && mesh.vertices.len() > 100 =>
                {
                    Some((index, mesh, clipped.clip_rect))
                }
                _ => None,
            });
        let (ring_index, ring, clip) = ring.expect("退场阶段必须画环形遮罩 mesh");
        assert!(ring_index > title_index, "整屏环形遮罩要画在标题栏之后");
        assert_eq!(
            clip, screen,
            "安卓退场环形遮罩裁剪整屏（含状态栏安全区与标题栏）"
        );
        assert!(
            ring.vertices.iter().any(|v| v.color.a() == 255),
            "圆外必须是 alpha 255 的不透明 curtain，才能盖住页面与标题栏"
        );
        assert!(
            ring.vertices.iter().any(|v| v.color.a() == 0),
            "圆心必须保留透明洞，让下面的页面透出来"
        );
        // 标题栏四角必须落在环形 mesh 的不透明区（洞半径 + 30pt 羽化之外），不能从洞里露出来
        let exit = 0.5_f32;
        let center = screen.center() + Vec2::new(0.0, -34.0 - 8.0 * exit);
        let max_r = farthest_corner(screen, center) + 2.0;
        let hole = ((exit - 0.18) / 0.82_f32).clamp(0.0, 1.0);
        let hole_r = ease_in_out(hole) * max_r;
        for p in [
            title_rect.left_top(),
            title_rect.right_top(),
            title_rect.left_bottom(),
            title_rect.right_bottom(),
        ] {
            assert!(
                p.distance(center) > hole_r + 30.0,
                "标题栏区域必须在不透明遮罩区（洞外）：{p:?} 距圆心 {}，洞半径 {hole_r}",
                p.distance(center)
            );
        }
        output.textures_delta.clear();
    }
}
