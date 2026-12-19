//! 全局 Toast：
//!
//! 规格（Tailwind px 当 pt）：
//! - 容器：宽 356，左右 32 / 上 16 / 下 32；同一时刻最多 4 条，超出丢最旧；
//! - 卡片：p-4（16）、rounded-xl（12）、flex items-center gap-2（8）、shadow-3（0 4px 16 rgba(0,0,0,.14)）、
//!   背景 --app-bg-container（浅 #fff / 深 #242424）、文字 13px；
//! - 图标 18px（success ✓ / error ✕ / warning ⚠ / info i），跟随文字色；
//! - 关闭按钮 24x24、圆角 5、hover 文字色 10% 底、X 12px；
//! - 底部燃烧线 2px（h-0.5）：语义色横向渐变、两端透明、origin-left scaleX 1→0；
//! - 进场：translateY(100%) → 0，400ms cubic-bezier(.23,1,.32,1)，透明度 240ms；
//! - 关闭：下滑 + 淡出 280ms，再折叠高度 200ms；悬停/拖动暂停倒计时；下滑超过 40 关闭。

use std::sync::Mutex;

use eframe::egui::{self, Color32, CornerRadius, FontId, Id, Pos2, Rect, Sense, Vec2};
use egui::epaint::Shadow;

use crate::theme;
use crate::ui::components::icons::{self, Icon};

/// 7 种显示位置（顺序 = TOAST_PLACEMENTS）。
pub const PLACEMENTS: [&str; 7] = [
    "左上",
    "顶部居中",
    "右上",
    "屏幕正中",
    "左下（默认）",
    "底部居中",
    "右下",
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Success,
    Error,
    Warning,
    Info,
}

impl Kind {
    fn icon(self) -> Icon {
        match self {
            Self::Success => Icon::Check,
            Self::Error => Icon::Close,
            Self::Warning => Icon::AlertTriangle,
            Self::Info => Icon::Info,
        }
    }

    /// 燃烧线颜色。
    fn fuse(self) -> Color32 {
        match self {
            Self::Success => Color32::from_rgb(0x2b, 0xa4, 0x71),
            Self::Error => Color32::from_rgb(0xd5, 0x49, 0x41),
            Self::Warning => Color32::from_rgb(0xe3, 0x73, 0x18),
            Self::Info => theme::brand(),
        }
    }
}

struct Toast {
    id: u64,
    kind: Kind,
    content: String,
    /// 自动关闭时长（秒）；0 = 不自动关闭
    duration: f64,
    remaining: f64,
    born: f64,
    close_start: Option<f64>,
    /// 下滑拖动累计距离（pt）
    drag: f32,
    hovered: bool,
    last_rect: Option<Rect>,
}

struct State {
    items: Vec<Toast>,
    placement: usize,
    duration_ms: u64,
    seq: u64,
    last_frame: f64,
}

static STATE: Mutex<State> = Mutex::new(State {
    items: Vec::new(),
    placement: 4, // 默认左下（bottom-left）
    duration_ms: 3000,
    seq: 0,
    last_frame: 0.0,
});

const WIDTH: f32 = 356.0;
const MARGIN_SIDE: f32 = 32.0;
const MARGIN_TOP: f32 = 16.0;
const MARGIN_BOTTOM: f32 = 32.0;
const GAP: f32 = 10.0;
const PAD: f32 = 16.0;
const RADIUS: f32 = 12.0;
const SLIDE: f64 = 0.40;
const EXIT: f64 = 0.28;
const COLLAPSE: f64 = 0.20;
const MAX_VISIBLE: usize = 4;
const SWIPE_DISTANCE: f32 = 40.0;

pub fn placement_index() -> usize {
    STATE.lock().map(|s| s.placement).unwrap_or(4)
}

pub fn set_placement(index: usize) {
    if let Ok(mut s) = STATE.lock() {
        s.placement = index.min(PLACEMENTS.len() - 1);
    }
}

pub fn duration_ms() -> u64 {
    STATE.lock().map(|s| s.duration_ms).unwrap_or(3000)
}

pub fn set_duration_ms(ms: u64) {
    if let Ok(mut s) = STATE.lock() {
        s.duration_ms = ms;
    }
}

pub fn show(kind: Kind, content: impl Into<String>) {
    // 所有 toast 文案都会经过这里：入队时按当前语言取一次译文，渲染时直接用，
    // 切语言时已存在的卡片保持原语言（避免同一张卡中途换字重排）。
    let content = crate::i18n::tr_own(&content.into());
    let now = 0.0; // 真实时间在 render 里用输入时间补齐；这里先记 born=0，下次 render 重设
    let _ = now;
    let Ok(mut s) = STATE.lock() else { return };
    s.seq += 1;
    let id = s.seq;
    let duration = s.duration_ms as f64 / 1000.0;
    s.items.push(Toast {
        id,
        kind,
        content: content.into(),
        duration,
        remaining: duration,
        born: -1.0,
        close_start: None,
        drag: 0.0,
        hovered: false,
        last_rect: None,
    });
    if s.items.len() > MAX_VISIBLE {
        let overflow = s.items.len() - MAX_VISIBLE;
        s.items.drain(0..overflow);
    }
}

pub fn success(content: impl Into<String>) {
    show(Kind::Success, content);
}
pub fn error(content: impl Into<String>) {
    show(Kind::Error, content);
}
pub fn warning(content: impl Into<String>) {
    show(Kind::Warning, content);
}
pub fn info(content: impl Into<String>) {
    show(Kind::Info, content);
}

/// 当前 toast 队列快照（入队序号 + 各条类型与文案），仅单测用来断言点击确实产生了可见反馈。
#[cfg(test)]
pub(crate) fn test_snapshot() -> (u64, Vec<(Kind, String)>) {
    match STATE.lock() {
        Ok(s) => (
            s.seq,
            s.items
                .iter()
                .map(|t| (t.kind, t.content.clone()))
                .collect(),
        ),
        Err(_) => (0, Vec::new()),
    }
}

fn ease_out_quint(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(5)
}

fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// 不透明度缩放（保持预乘 alpha 正确）。
fn fade(color: Color32, factor: f32) -> Color32 {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (a as f32 * factor.clamp(0.0, 1.0)).round() as u8)
}

fn toast_bg() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x24, 0x24, 0x24)
    } else {
        Color32::WHITE
    }
}

fn toast_ink() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0xe6, 0xe6, 0xe6)
    } else {
        Color32::from_rgb(0x1a, 0x1a, 0x1a)
    }
}

fn shadow3() -> Shadow {
    Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(36),
    }
}

/// 燃烧线：语义色横向渐变（两端透明、中间实色），随进度从左侧缩短。
fn paint_fuse(ui: &egui::Ui, card: Rect, color: Color32, progress: f32, alpha: f32) {
    let progress = progress.clamp(0.0, 1.0);
    if progress <= 0.0 {
        return;
    }
    // 整条渐变按 scaleX 压缩，origin-left 从 1 收到 0；两端透明、中间实色。
    let profile: [(f32, f32); 10] = [
        (0.00, 0.00),
        (0.09, 0.18),
        (0.18, 0.50),
        (0.28, 0.84),
        (0.38, 1.00),
        (0.62, 1.00),
        (0.72, 0.84),
        (0.82, 0.50),
        (0.91, 0.18),
        (1.00, 0.00),
    ];
    let total_w = card.width() * progress;
    let corner_inset = 6.0;
    let x_min = card.left() + corner_inset;
    let x_max = card.right() - corner_inset;
    let y0 = card.bottom() - 2.0;
    let y1 = card.bottom();
    let mut mesh = egui::Mesh::default();
    for (t, a) in profile {
        let x = (card.left() + t * total_w).clamp(x_min, x_max);
        let alpha = (a * alpha).clamp(0.0, 1.0) * 255.0;
        let c =
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha.round() as u8);
        mesh.colored_vertex(Pos2::new(x, y0), c);
        mesh.colored_vertex(Pos2::new(x, y1), c);
    }
    for i in 0..9 {
        let a = i * 2;
        mesh.add_triangle(a, a + 1, a + 2);
        mesh.add_triangle(a + 1, a + 3, a + 2);
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// 每帧调用（App::ui 末尾）：布局 + 绘制 + 动效 + 交互。
pub fn render(ctx: &egui::Context) {
    let now = ctx.input(|i| i.time);
    let pointer = ctx.pointer_hover_pos();
    let mut st = match STATE.lock() {
        Ok(s) => s,
        Err(_) => return,
    };
    if st.items.is_empty() {
        return;
    }
    let dt = if st.last_frame <= 0.0 {
        0.0
    } else {
        (now - st.last_frame).clamp(0.0, 0.1)
    };
    st.last_frame = now;
    let dt = dt as f32;
    let nowf = now;

    // 首次（born < 0）补出生时间
    for item in &mut st.items {
        if item.born < 0.0 {
            item.born = nowf;
        }
    }

    let measure_painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        Id::unique("toast_measure"),
    ));
    let ink = toast_ink();
    let content_wrap = WIDTH - PAD * 2.0 - 18.0 - 8.0 - 24.0 - 8.0;

    // 悬停判断（上一帧的矩形），悬停暂停倒计时
    for item in &mut st.items {
        item.hovered = pointer
            .zip(item.last_rect)
            .map(|(p, r)| r.contains(p))
            .unwrap_or(false);
    }

    // 阶段推进 + 高度计算
    struct DrawItem {
        id: u64,
        kind: Kind,
        height: f32,
        card_h: f32,
        draw_offset: f32,
        alpha: f32,
        galley: std::sync::Arc<egui::Galley>,
        close_start: Option<f64>,
        remaining: f64,
        duration: f64,
        drag: f32,
    }
    let mut draws: Vec<DrawItem> = Vec::new();
    let mut remove: Vec<u64> = Vec::new();
    for item in st.items.iter_mut() {
        // 用 PLACEHOLDER 排版，绘制时再按 alpha 给颜色；直接排成 ink 会让
        // `Painter::galley` 的 fallback 颜色失效，关闭动画里文字永远不淡出、
        // 跟着卡片滑到屏幕底部「卡住」。
        // 卡片文案在入队时已按当前语言取过译文（见 success / error / warning / info），
        // 这里直接用，避免每帧重复查语言包。
        let galley = measure_painter.layout(
            item.content.clone(),
            FontId::proportional(13.0),
            Color32::PLACEHOLDER,
            content_wrap,
        );
        let card_h = galley.size().y.max(18.0) + PAD * 2.0;

        // 倒计时（悬停/拖动暂停；duration=0 不自动关闭）
        if item.close_start.is_none() && item.duration > 0.0 && !item.hovered && item.drag == 0.0 {
            item.remaining = (item.remaining - dt as f64).max(0.0);
            if item.remaining <= 0.0 {
                item.close_start = Some(nowf);
            }
        }

        let age = (nowf - item.born) as f32;
        let (height, draw_offset, alpha) = if let Some(start) = item.close_start {
            let t = ((nowf - start) as f32 / EXIT as f32).clamp(0.0, 1.0);
            let e = ease_out_cubic(t);
            if t >= 1.0 {
                let t2 = ((nowf - start) as f32 - EXIT as f32) / COLLAPSE as f32;
                if t2 >= 1.0 {
                    remove.push(item.id);
                    continue;
                }
                let c = ease_out_cubic(t2.clamp(0.0, 1.0));
                (card_h * (1.0 - c), e * card_h, 0.0)
            } else {
                (card_h, e * card_h, 1.0 - e)
            }
        } else {
            let t = (age / SLIDE as f32).clamp(0.0, 1.0);
            let e = ease_out_quint(t);
            (
                (card_h),
                (1.0 - e) * (card_h + GAP),
                (age / 0.24).clamp(0.0, 1.0),
            )
        };
        draws.push(DrawItem {
            id: item.id,
            kind: item.kind,
            height,
            card_h,
            draw_offset,
            alpha,
            galley,
            close_start: item.close_start,
            remaining: item.remaining,
            duration: item.duration,
            drag: item.drag,
        });
    }
    // 已折叠完的 toast 只从渲染列表里排除；等本帧画完再按 id 从队列删除，
    // 否则删除会让 draws 里保存的下标失效（曾在这里 panic：index out of bounds）。
    if !remove.is_empty() {
        st.items.retain(|t| !remove.contains(&t.id));
    }
    if draws.is_empty() {
        return;
    }

    let screen = ctx.viewport_rect();
    let total: f32 =
        draws.iter().map(|d| d.height).sum::<f32>() + GAP * (draws.len().saturating_sub(1)) as f32;
    let placement = st.placement.min(PLACEMENTS.len() - 1);
    let x = match placement {
        0 | 4 => screen.left() + MARGIN_SIDE,
        2 | 6 => screen.right() - MARGIN_SIDE - WIDTH,
        _ => screen.center().x - WIDTH * 0.5,
    };
    let mut y = match placement {
        0..=2 => screen.top() + MARGIN_TOP,
        3 => screen.center().y - total * 0.5,
        _ => screen.bottom() - MARGIN_BOTTOM - total,
    };

    let mut closed_ids: Vec<u64> = Vec::new();
    let mut hover_rects: Vec<(u64, Rect)> = Vec::new();
    let mut drag_updates: Vec<(u64, f32)> = Vec::new();
    for d in &draws {
        // 下滑拖动位移（0.55 阻尼近似 的橡皮筋），从上一帧状态起画
        let card_top = y + d.draw_offset + d.drag.max(0.0) * 0.55;
        let alpha = d.alpha;
        let id = d.id;
        let kind = d.kind;
        let close_start = d.close_start;
        let remaining = d.remaining;
        let duration = d.duration;
        let galley = d.galley.clone();
        let drag0 = d.drag;

        egui::Area::new(Id::unique(("toast", id)))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(x, card_top))
            .interactable(true)
            .show(ctx, |ui| {
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(WIDTH, d.card_h), Sense::click_and_drag());
                hover_rects.push((id, rect));
                let p = ui.painter();
                // shadow + 卡片底：阴影也必须跟着 alpha 淡出。折叠阶段 alpha=0 时
                // 卡片已经看不见，但满不透明的阴影会留在屏幕底部（用户看到的「卡在底部」）。
                if alpha > 0.001 {
                    let sh = shadow3();
                    p.add(
                        egui::epaint::Shadow {
                            color: fade(sh.color, alpha),
                            ..sh
                        }
                        .as_shape(rect, CornerRadius::same(RADIUS as u8)),
                    );
                    p.rect_filled(
                        rect,
                        CornerRadius::same(RADIUS as u8),
                        fade(toast_bg(), alpha),
                    );
                }
                // 图标（18px，垂直居中）
                let icon_rect = Rect::from_center_size(
                    Pos2::new(rect.left() + PAD + 9.0, rect.center().y),
                    Vec2::splat(18.0),
                );
                icons::paint(ui, kind.icon(), icon_rect, fade(ink, alpha));
                // 标题（单行/多行由 wrap 决定，垂直居中）
                let text_x = rect.left() + PAD + 18.0 + 8.0;
                let gy = rect.center().y - galley.size().y * 0.5;
                p.galley(Pos2::new(text_x, gy), galley.clone(), fade(ink, alpha));
                crate::ui::components::emoji::overlay_galley_tinted(
                    ui,
                    &galley,
                    Pos2::new(text_x, gy),
                    fade(Color32::WHITE, alpha),
                );
                // 关闭按钮
                let close_rect = Rect::from_center_size(
                    Pos2::new(rect.right() - PAD - 12.0, rect.center().y),
                    Vec2::splat(24.0),
                );
                let close = ui.interact(
                    close_rect,
                    ui.scope_id().with("toast_close"),
                    Sense::click(),
                );
                if close.hovered() {
                    p.rect_filled(close_rect, 5.0, fade(ink, 0.10 * alpha));
                }
                icons::paint(
                    ui,
                    Icon::Close,
                    Rect::from_center_size(close_rect.center(), Vec2::splat(12.0)),
                    fade(ink, alpha),
                );
                // 燃烧线
                if duration > 0.0 {
                    let progress = if close_start.is_some() {
                        (remaining / duration) as f32
                    } else {
                        (remaining / duration) as f32
                    };
                    paint_fuse(ui, rect, kind.fuse(), progress, alpha);
                }
                // 交互：拖动下滑关闭（阈值 40pt）
                if resp.drag_started() {
                    // 拖动时清掉 hover 暂停，恢复倒计时
                }
                let mut drag = drag0;
                if resp.dragged() {
                    drag += resp.drag_delta().y;
                }
                if resp.drag_stopped() {
                    if drag > SWIPE_DISTANCE {
                        closed_ids.push(id);
                    } else {
                        drag = 0.0;
                    }
                }
                drag_updates.push((id, drag));
                if close.clicked() {
                    closed_ids.push(id);
                }
            });

        y += d.height + GAP;
    }

    // 记录本帧的卡片矩形（下一帧判断悬停暂停）与拖动距离
    for (id, rect) in hover_rects {
        if let Some(item) = st.items.iter_mut().find(|t| t.id == id) {
            item.last_rect = Some(rect);
        }
    }
    for (id, drag) in drag_updates {
        if let Some(item) = st.items.iter_mut().find(|t| t.id == id) {
            item.drag = drag;
        }
    }

    for id in closed_ids {
        if let Some(item) = st.items.iter_mut().find(|t| t.id == id) {
            if item.close_start.is_none() {
                item.close_start = Some(nowf);
            }
        }
    }
    ctx.request_repaint_after(crate::pacing::frame_interval(ctx));
}
