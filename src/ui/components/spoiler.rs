//! 剧透（spoiler）遮罩：媒体 / 文本共用的一份实现。
//!
//! 一层随机分布的 1–2px 粒子在 1.2s 生命周期里缓慢漂移、前 1/3 淡入、后 1/3 淡出，
//! 不透明度上限 0.95；媒体类型额外铺一层 0x54 黑底，文本类型背景透明（文字本身画成透明，
//! 由粒子顶替），密度是媒体的 4 倍。
//!
//! 这里只负责「画遮罩」与「揭示状态」；排版、点击命中仍由调用方决定：
//! - 消息正文：`pages/message/text.rs`
//! - 富文本块：`pages/message/rich/inline.rs`
//! - 图片 / 视频 / 贴纸：`pages/message/media.rs`、`pages/message/rich/media.rs`
//! - 输入框：文字照常绘制（保持可读、可编辑），上面叠同一套粒子：[editor_style]
//!
//! 粒子位置由 (种子, 序号) 的整数散列决定，不保存状态；每帧按当前时间重算。
//! 种子只能来自稳定身份（消息 id / 区块 key），不能把屏幕坐标算进去：否则滚动时
//! 每一帧都会换一批粒子，看起来就是「滚动时动画突然加速」。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui::{self, Color32, Context, CornerRadius, Painter, Pos2, Rect, Shape, Ui, Vec2};

/// 单颗粒子的生命周期。
const LIFETIME: f64 = 1.2;
/// 粒子数量上限（桌面端上限 2200）。
const MAX_PARTICLES: f32 = 2200.0;
/// 剧透揭示动画时长（秒）：遮罩中央洞口从零扩散到盖满整个遮罩，露出下面的清晰内容。
pub const REVEAL_ANIM_SECS: f64 = 0.45;

/// 一段剧透遮罩当前的揭示阶段。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RevealPhase {
    /// 还没点开：完整遮罩。
    Hidden,
    /// 正在做中央向外扩散的揭示动画（0..1 的线性时间进度）。
    Revealing(f32),
    /// 已完全揭示；本次对话会话内不再画遮罩，直到重新进入这个对话。
    Revealed,
}

/// 本进程对话会话代数：每次进入对话（`App::open_chat_with_topic`）自增。
///
/// 揭示状态按这个代数分区：代数变化时旧揭示记录整体作废，于是「重新进入同一对话」
/// 也一定回到遮罩态；停留在同一对话内无论滚出视口、虚拟列表重建还是时间流逝，
/// 状态都保留。
static SESSION_GENERATION: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Default)]
struct SessionState {
    generation: u64,
    /// 遮罩稳定 key → 点击揭示的时刻（秒）。
    revealed: HashMap<egui::Id, f64>,
}

/// 进入对话时调用：让之前记下的所有剧透揭示状态失效。
pub fn begin_chat_session() {
    SESSION_GENERATION.fetch_add(1, Ordering::SeqCst);
}

fn session_state_id() -> egui::Id {
    egui::Id::unique("tdeeeg-spoiler-session-state")
}

fn with_session<R>(ctx: &Context, f: impl FnOnce(&mut SessionState) -> R) -> R {
    let generation = SESSION_GENERATION.load(Ordering::SeqCst);
    ctx.data_mut(|data| {
        let state = data.get_temp_mut_or_default::<SessionState>(session_state_id());
        if state.generation != generation {
            state.generation = generation;
            state.revealed.clear();
        }
        f(state)
    })
}

/// 查询某段剧透遮罩的揭示阶段（不会过期；仅 `begin_chat_session` 清空）。
pub fn reveal_phase(ctx: &Context, key: egui::Id, now: f64) -> RevealPhase {
    with_session(ctx, |state| match state.revealed.get(&key) {
        None => RevealPhase::Hidden,
        Some(&started) => {
            let elapsed = (now - started).max(0.0);
            if elapsed >= REVEAL_ANIM_SECS {
                RevealPhase::Revealed
            } else {
                RevealPhase::Revealing((elapsed / REVEAL_ANIM_SECS) as f32)
            }
        }
    })
}

/// 点开一处剧透：记录揭示时刻 `now` 并开始中央向外扩散动画。
///
/// 已经点开的遮罩再次调用不会重置动画或遮挡；保持本次对话内的揭示状态。
pub fn reveal(ctx: &Context, key: egui::Id, now: f64) {
    let fresh = with_session(ctx, |state| {
        if state.revealed.contains_key(&key) {
            return false;
        }
        state.revealed.insert(key, now);
        true
    });
    if fresh {
        ctx.request_repaint();
    }
}

/// 揭示动画的圆形洞口（屏幕坐标）：圆心 + 半径。
///
/// 洞口从遮罩中心向外扩散：`progress` 0→1 时半径按 ease-out cubic 从 0 扩到
/// 矩形半对角线，进度 1 时圆正好盖住整块遮罩。洞口是圆，不是方块。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RevealHole {
    pub center: Pos2,
    pub radius: f32,
}

impl RevealHole {
    /// 点是否落在圆内（含边界）。
    pub fn contains(&self, point: Pos2) -> bool {
        point.distance(self.center) <= self.radius
    }
}

/// 揭示动画在 `progress`（0..1 线性时间）时的圆形洞口（屏幕坐标）。
pub fn reveal_hole(rect: Rect, progress: f32) -> RevealHole {
    let p = progress.clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - p).powi(3);
    RevealHole {
        center: rect.center(),
        radius: rect.size().length() * 0.5 * eased,
    }
}

/// 一层遮罩的配色与密度。
#[derive(Debug, Clone, Copy)]
pub struct Style {
    pub foreground: Color32,
    pub background: Color32,
    /// 文本 ×4，媒体 ×1。
    pub density: f32,
}

/// 媒体遮罩的粒子样式：白色粒子，底色由
/// [paint_media] 单独铺（模糊缩略图 + 0x54 黑底），不在这里画。
pub fn media_style() -> Style {
    Style {
        foreground: Color32::from_white_alpha(242),
        background: Color32::TRANSPARENT,
        density: 1.0,
    }
}

/// 媒体剧透：模糊缩略图 + 0x54 黑底 + 白色粒子（媒体 spoiler 画法）。
///
/// 底图只用 minithumbnail 的磨砂版本（[crate::ui::components::avatars::mini_texture_cover]），
/// 按显示矩形 cover 裁切并按其圆角几何裁剪：本地原图已就绪也不能透出来，圆角外也不能漏底色。
/// 没有缩略图时铺一层中性深灰，保证不露底图。
pub fn paint_media(
    ui: &Ui,
    rect: Rect,
    radii: CornerRadius,
    now: f64,
    photo: Option<&crate::store::models::AvatarPhoto>,
    seed: u64,
) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    paint_media_on(ui, &painter, rect, radii, now, photo, seed, None);
}

/// 媒体遮罩的揭示动画：在圆形洞口之外继续画完整遮罩，圆洞随 `progress` 从中心扩散到整块。
///
/// `progress <= 0` 等同完整遮罩；`>= 1` 什么都不画（完全揭示）。
pub fn paint_media_reveal(
    ui: &Ui,
    rect: Rect,
    radii: CornerRadius,
    now: f64,
    photo: Option<&crate::store::models::AvatarPhoto>,
    seed: u64,
    progress: f32,
) {
    if progress <= 0.0 {
        paint_media(ui, rect, radii, now, photo, seed);
        return;
    }
    if progress >= 1.0 || rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
    let hole = reveal_hole(rect, progress);
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    paint_media_on(ui, &painter, rect, radii, now, photo, seed, Some(hole));
}

/// 媒体遮罩本体：磨砂缩略图 + 0x54 黑底 + 白色粒子；`hole` 为 `Some` 时只画圆洞之外。
fn paint_media_on(
    ui: &Ui,
    painter: &Painter,
    rect: Rect,
    radii: CornerRadius,
    now: f64,
    photo: Option<&crate::store::models::AvatarPhoto>,
    seed: u64,
    hole: Option<RevealHole>,
) {
    let texture = crate::ui::components::avatars::mini_texture_cover(ui, photo);
    let quads = hole.map(|hole| ring_quads(rect, radii, hole.radius));
    match texture {
        Some((texture, size)) => {
            let uv = crate::ui::components::rounded_image::cover_uv(size, rect.size(), false);
            match &quads {
                Some(quads) => paint_ring_textured(painter, rect, quads, texture, uv),
                None => {
                    crate::ui::components::rounded_image::paint_on(
                        painter, rect, texture, uv, radii,
                    );
                }
            }
        }
        None => {
            let fill =
                crate::theme::blend(crate::theme::card_bg(), crate::theme::text_primary(), 0.2);
            match &quads {
                Some(quads) => paint_ring_solid(painter, quads, fill),
                None => {
                    painter.rect_filled(rect, radii, fill);
                }
            }
        }
    }
    // 默认媒体遮罩底色：0x54 黑。
    let shade = Color32::from_black_alpha(0x54);
    match &quads {
        Some(quads) => paint_ring_solid(painter, quads, shade),
        None => {
            painter.rect_filled(rect, radii, shade);
        }
    }
    paint_field_on(painter, rect, radii, seed, now, media_style(), hole);
}

/// 圆角矩形的有符号距离（内部为负）。
///
/// 四角各取自己的半径：媒体格可能只有部分角是圆的（宫格内部是方角），
/// 统一用最大半径会多切掉方角，统一用 0 又会让圆角处漏边。
fn rounded_rect_sdf(rect: Rect, radii: CornerRadius, point: Pos2) -> f32 {
    let limit = rect.width().min(rect.height()) * 0.5;
    let radius = |value: u8| (value as f32).min(limit);
    let left = point.x < rect.center().x;
    let top = point.y < rect.center().y;
    let radius = radius(match (left, top) {
        (true, true) => radii.nw,
        (false, true) => radii.ne,
        (true, false) => radii.sw,
        (false, false) => radii.se,
    });
    let qx = (point.x - rect.center().x).abs() - (rect.width() * 0.5 - radius);
    let qy = (point.y - rect.center().y).abs() - (rect.height() * 0.5 - radius);
    (qx.max(0.0) * qx.max(0.0) + qy.max(0.0) * qy.max(0.0)).sqrt() + qx.max(qy).min(0.0) - radius
}

/// 从 `origin` 沿单位方向 `direction` 射出，碰到圆角矩形边界时的距离（二分 SDF）。
///
/// 洞口圆心固定在遮罩中心，所以每条射线上剩下的遮罩就是「内半径 → 外半径」一段。
fn ray_exit(rect: Rect, radii: CornerRadius, origin: Pos2, direction: Vec2) -> f32 {
    let mut near = 0.0f32;
    let mut far = rect.size().length() * 0.5;
    for _ in 0..14 {
        let mid = (near + far) * 0.5;
        if rounded_rect_sdf(rect, radii, origin + direction * mid) <= 0.0 {
            near = mid;
        } else {
            far = mid;
        }
    }
    near
}

/// 圆角矩形去掉同中心圆形洞口后剩下的环带，按角度切成四边形。
///
/// 每个四边形是 `[内0, 内1, 外1, 外0]`：内点是圆洞采样点（超出矩形边界时夹到外点），
/// 外点是圆角矩形边界上的点。一次 `Mesh` 提交，边缘是圆滑的弧而不是方形台阶。
fn ring_quads(rect: Rect, radii: CornerRadius, hole_radius: f32) -> Vec<[Pos2; 4]> {
    let center = rect.center();
    let half_diag = rect.size().length() * 0.5;
    if hole_radius <= 0.0 || hole_radius >= half_diag {
        return Vec::new();
    }
    let segments = (hole_radius * 0.75).ceil().clamp(24.0, 128.0) as usize;
    let mut quads = Vec::with_capacity(segments);
    let mut previous: Option<(Vec2, f32, f32)> = None;
    for step in 0..=segments {
        let angle = step as f32 / segments as f32 * std::f32::consts::TAU;
        let direction = Vec2::new(angle.cos(), angle.sin());
        let outer = ray_exit(rect, radii, center, direction);
        let inner = hole_radius.min(outer);
        if let Some((prev_dir, prev_outer, prev_inner)) = previous {
            if outer - inner > 0.0 || prev_outer - prev_inner > 0.0 {
                quads.push([
                    center + prev_dir * prev_inner,
                    center + direction * inner,
                    center + direction * outer,
                    center + prev_dir * prev_outer,
                ]);
            }
        }
        previous = Some((direction, outer, inner));
    }
    quads
}

/// 把环带四边形画成纯色网格（一次提交）。
fn paint_ring_solid(painter: &Painter, quads: &[[Pos2; 4]], color: Color32) {
    if quads.is_empty() || color.a() == 0 {
        return;
    }
    let mut mesh = egui::Mesh::default();
    for quad in quads {
        let base = mesh.vertices.len() as u32;
        for point in quad {
            mesh.colored_vertex(*point, color);
        }
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }
    painter.add(Shape::mesh(mesh));
}

/// 把环带四边形画成带 uv 的贴图网格（一次提交）；uv 按 displayed rect 仿射映射。
fn paint_ring_textured(
    painter: &Painter,
    rect: Rect,
    quads: &[[Pos2; 4]],
    texture: egui::TextureId,
    uv: Rect,
) {
    if quads.is_empty() || rect.width() < 0.5 || rect.height() < 0.5 {
        return;
    }
    let uv_at = |point: Pos2| {
        Pos2::new(
            uv.left() + (point.x - rect.left()) / rect.width() * uv.width(),
            uv.top() + (point.y - rect.top()) / rect.height() * uv.height(),
        )
    };
    let mut mesh = egui::Mesh::with_texture(texture);
    for quad in quads {
        let base = mesh.vertices.len() as u32;
        for point in quad {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: *point,
                uv: uv_at(*point),
                color: Color32::WHITE,
            });
        }
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }
    painter.add(Shape::mesh(mesh));
}

/// 文本遮罩：文字色粒子 + 透明底（把原文画成透明色）。
pub fn text_style(color: Color32) -> Style {
    Style {
        foreground: color,
        background: Color32::TRANSPARENT,
        density: 4.0,
    }
}

/// 输入框 / 富文本编辑器里的剧透粒子：文字仍按正常颜色绘制（保持可读、可编辑），
/// 粒子铺在文字上方，和正文遮罩同一套画法。
///
/// 底色取很轻的一档：粒子间隙里要能看见原文，不能退化成普通灰块。
pub fn editor_style(color: Color32) -> Style {
    Style {
        foreground: color,
        background: crate::theme::blend(
            crate::theme::card_bg(),
            crate::theme::text_primary(),
            0.12,
        ),
        density: 2.0,
    }
}

/// 在矩形里画一层遮罩（媒体 / 贴纸 / 视频预览）。
pub fn paint(ui: &Ui, rect: Rect, radii: CornerRadius, now: f64, style: Style) {
    paint_seeded(ui, rect, radii, now, style, seed_of(rect));
}

/// 带稳定种子的遮罩：调用方用消息 id / 区块 key 做种子，滚动时图案不会重排。
pub fn paint_seeded(ui: &Ui, rect: Rect, radii: CornerRadius, now: f64, style: Style, seed: u64) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
    if style.background.a() > 0 {
        ui.painter().rect_filled(rect, radii, style.background);
    }
    paint_field(ui, rect, radii, ui.clip_rect(), seed, now, style);
}

/// 只在圆形洞口 `hole`（屏幕坐标）之外画一层遮罩：用于文本 / 富文本的中央向外扩散揭示动画。
///
/// 洞口与遮罩可能属于不同的矩形（一个段落里的多个剧透片段共用一个段落中心），
/// 洞口圆心不一定在 `rect` 中心；粒子按「离圆心的距离」过滤，遮罩底色按条带切到圆外。
pub fn paint_seeded_outside(
    ui: &Ui,
    rect: Rect,
    radii: CornerRadius,
    now: f64,
    style: Style,
    seed: u64,
    hole: RevealHole,
) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
    let clip = rect.intersect(ui.clip_rect());
    if clip.width() <= 0.5 || clip.height() <= 0.5 {
        return;
    }
    let painter = ui.painter().with_clip_rect(clip);
    if style.background.a() > 0 {
        paint_outside_circle_bands(&painter, rect, radii, hole, style.background);
    }
    paint_field_on(&painter, rect, radii, seed, now, style, Some(hole));
}

/// 圆角矩形里「圆形洞口之外」的纯色填充（洞口圆心可以不在矩形中心）。
///
/// egui 的裁剪只有轴对齐矩形：把洞口竖直范围按 2pt 条带切开，每条带里圆洞最多
/// 占 `chord` 宽，左右两侧就是矩形裁剪能表达的遮罩区域。
fn paint_outside_circle_bands(
    painter: &Painter,
    rect: Rect,
    radii: CornerRadius,
    hole: RevealHole,
    color: Color32,
) {
    if hole.radius <= 0.0 {
        painter.rect_filled(rect, radii, color);
        return;
    }
    let clip = painter.clip_rect();
    let hole_top = (hole.center.y - hole.radius).max(rect.top());
    let hole_bottom = (hole.center.y + hole.radius).min(rect.bottom());
    if hole_top >= hole_bottom {
        painter.rect_filled(rect, radii, color);
        return;
    }
    let fill_band = |band: Rect| {
        let band = band.intersect(clip);
        if band.width() > 0.5 && band.height() > 0.5 {
            painter.with_clip_rect(band).rect_filled(rect, radii, color);
        }
    };
    // 洞口竖直范围之外是完整的矩形。
    fill_band(Rect::from_min_max(
        rect.min,
        Pos2::new(rect.right(), hole_top),
    ));
    fill_band(Rect::from_min_max(
        Pos2::new(rect.left(), hole_bottom),
        rect.max,
    ));
    let height = hole_bottom - hole_top;
    let bands = (height / 2.0).ceil().clamp(1.0, 160.0) as usize;
    let step = height / bands as f32;
    for index in 0..bands {
        let y0 = hole_top + step * index as f32;
        let y1 = (y0 + step).min(hole_bottom);
        let dy = if hole.center.y >= y0 && hole.center.y <= y1 {
            0.0
        } else {
            (y0 - hole.center.y).abs().min((y1 - hole.center.y).abs())
        };
        let chord = if dy < hole.radius {
            (hole.radius * hole.radius - dy * dy).sqrt()
        } else {
            0.0
        };
        fill_band(Rect::from_min_max(
            Pos2::new(rect.left(), y0),
            Pos2::new(hole.center.x - chord, y1),
        ));
        fill_band(Rect::from_min_max(
            Pos2::new(hole.center.x + chord, y0),
            Pos2::new(rect.right(), y1),
        ));
    }
}

/// 在圆形揭示洞口内绘制被揭示内容（原文 / 单词 galley）。
///
/// egui 的裁剪只有轴对齐矩形：把圆洞的竖直范围切成约 2pt 的条带，每条带取
/// 带内最窄的半弦宽，逐条设置 clip 后交给 `draw`。圆边因此是弧线而不是方块。
pub fn paint_in_circle(ui: &Ui, hole: RevealHole, region: Rect, draw: impl Fn(&Painter)) {
    if hole.radius <= 0.0 {
        return;
    }
    let area = region.intersect(ui.clip_rect());
    if area.width() <= 0.2 || area.height() <= 0.2 {
        return;
    }
    let top = (hole.center.y - hole.radius).max(area.top());
    let bottom = (hole.center.y + hole.radius).min(area.bottom());
    if bottom <= top {
        return;
    }
    let height = bottom - top;
    let bands = (height / 2.0).ceil().clamp(1.0, 256.0) as usize;
    let step = height / bands as f32;
    for index in 0..bands {
        let y0 = top + step * index as f32;
        let y1 = (y0 + step).min(bottom);
        let dy = (y0 - hole.center.y).abs().max((y1 - hole.center.y).abs());
        let inside = hole.radius * hole.radius - dy * dy;
        if inside <= 0.0 {
            continue;
        }
        let chord = inside.sqrt();
        let band = Rect::from_min_max(
            Pos2::new((hole.center.x - chord).max(area.left()), y0),
            Pos2::new((hole.center.x + chord).min(area.right()), y1),
        );
        if band.width() <= 0.2 || band.height() <= 0.2 {
            continue;
        }
        draw(&ui.painter().with_clip_rect(band));
    }
}

/// 在已排版的 galley 上按 byte 区间画剧透粒子（输入框 / 需要复用 TextEdit galley 的地方）。
///
/// 区间沿用草稿实体的口径（UTF-8 byte，左闭右开）；内部换算成 galley 的 char 下标，
/// 再按行切成矩形交给 [paint_field]。`seed` 必须来自稳定身份（输入框 id 等）。
pub fn paint_galley_runs(
    ui: &Ui,
    origin: Pos2,
    galley: &egui::Galley,
    clip: Rect,
    text: &str,
    spans: &[(usize, usize)],
    now: f64,
    style: Style,
    seed: u64,
) {
    if spans.is_empty() || text.is_empty() {
        return;
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
    let char_spans: Vec<(usize, usize)> = spans
        .iter()
        .filter_map(|&(start, end)| {
            if start >= end
                || end > text.len()
                || !text.is_char_boundary(start)
                || !text.is_char_boundary(end)
            {
                return None;
            }
            Some((text[..start].chars().count(), text[..end].chars().count()))
        })
        .collect();
    if char_spans.is_empty() {
        return;
    }
    let mut char_cursor = 0usize;
    for (row_idx, placed) in galley.rows.iter().enumerate() {
        let row_start = char_cursor;
        let row_chars = placed.row.glyphs.len();
        char_cursor = row_start + row_chars + usize::from(placed.ends_with_newline);
        let row_end = row_start + row_chars;
        for (span_idx, &(lo, hi)) in char_spans.iter().enumerate() {
            let from = lo.max(row_start);
            let to = hi.min(row_end);
            if from >= to {
                continue;
            }
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            for glyph in placed
                .row
                .glyphs
                .get((from - row_start)..(to - row_start))
                .unwrap_or_default()
            {
                min_x = min_x.min(glyph.pos.x);
                max_x = max_x.max(glyph.pos.x + glyph.advance_width);
            }
            if !min_x.is_finite() || max_x <= min_x {
                continue;
            }
            let rect = egui::Rect::from_min_max(
                origin + egui::vec2(min_x, placed.pos.y),
                origin + egui::vec2(max_x, placed.pos.y + placed.row.size.y),
            );
            let salt = (span_idx as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
                ^ (row_idx as u64).rotate_left(29);
            if style.background.a() > 0 {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(3), style.background);
            }
            paint_field(
                ui,
                rect,
                CornerRadius::same(3),
                clip,
                seed ^ salt,
                now,
                style,
            );
        }
    }
}

/// 把粒子场画进一个圆角矩形（内部裁剪）。
///
/// 粒子按圆角形状裁剪，不能只靠外层矩形 clip：媒体格的四角是圆的，落在角外的
/// 粒子会浮在气泡白边甚至壁纸上，看起来就是「遮罩没有跟随圆角」。
fn paint_field(
    ui: &Ui,
    rect: Rect,
    radii: CornerRadius,
    clip: Rect,
    seed: u64,
    now: f64,
    style: Style,
) {
    let painter = ui.painter().with_clip_rect(rect.intersect(clip));
    paint_field_on(&painter, rect, radii, seed, now, style, None);
}

/// 同 [`paint_field`]，直接画在已裁剪的 `painter` 上；`hole` 为 `Some` 时跳过圆洞内的粒子。
fn paint_field_on(
    painter: &Painter,
    rect: Rect,
    radii: CornerRadius,
    seed: u64,
    now: f64,
    style: Style,
    hole: Option<RevealHole>,
) {
    // count = 面积 / 35，文本 ×4，上限 2200。
    let count =
        ((rect.width() * rect.height() / 35.0) * style.density).clamp(8.0, MAX_PARTICLES) as usize;
    let mut mesh = egui::Mesh::default();
    for index in 0..count {
        let particle = index as u64;
        let life =
            ((now / LIFETIME + rand01(seed, particle, 1) as f64) % 1.0) as f32 * LIFETIME as f32;
        // 淡入 0.4s → 保持 0.4s → 淡出 0.4s，峰值 0.95。
        let fade = if life < 0.4 {
            life / 0.4
        } else if life < 0.8 {
            1.0
        } else {
            (LIFETIME as f32 - life) / 0.4
        };
        let opacity = fade * 0.95;
        if opacity <= 0.02 {
            continue;
        }
        let angle = rand01(seed, particle, 2) * std::f32::consts::TAU;
        let travel = (life / LIFETIME as f32) * (2.5 + rand01(seed, particle, 3) * 2.5);
        let base = egui::pos2(
            rect.left() + rand01(seed, particle, 4) * rect.width(),
            rect.top() + rand01(seed, particle, 5) * rect.height(),
        );
        let pos = base + Vec2::new(angle.cos(), angle.sin()) * travel;
        let radius = if rand01(seed, particle, 6) >= 0.8 {
            1.0
        } else {
            0.5
        };
        if let Some(hole) = hole {
            if pos.distance(hole.center) + radius <= hole.radius {
                continue;
            }
        }
        if !inside_rounded(rect, radii, pos, radius) {
            continue;
        }
        let alpha = (opacity * style.foreground.a() as f32) as u8;
        let color = Color32::from_rgba_unmultiplied(
            style.foreground.r(),
            style.foreground.g(),
            style.foreground.b(),
            alpha,
        );
        mesh.add_colored_rect(
            Rect::from_center_size(pos, Vec2::splat(radius * 2.0)),
            color,
        );
    }
    painter.add(Shape::mesh(mesh));
}

/// 点（含自身半径 `inset`）是否落在圆角矩形内。
fn inside_rounded(rect: Rect, radii: CornerRadius, point: Pos2, inset: f32) -> bool {
    rounded_rect_sdf(rect, radii, point) <= -inset
}

/// 矩形 → 粒子场的稳定种子：只取尺寸，不取屏幕坐标。
///
/// 粒子动画被加速。需要区分不同消息时由调用方传入身份种子（[paint_seeded]）。
fn seed_of(rect: Rect) -> u64 {
    (rect.width().round() as u64).rotate_left(42) ^ (rect.height().round() as u64).rotate_left(11)
}

/// 由 (种子, 粒子序号, 用途) 生成 0..1 的稳定随机数。
fn rand01(seed: u64, particle: u64, salt: u64) -> f32 {
    let mut value = seed
        ^ particle.wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ salt.wrapping_mul(0xd1b5_4a32_d192_ed03);
    value ^= value >> 33;
    value = value.wrapping_mul(0xff51_afd7_ed55_8ccd);
    value ^= value >> 33;
    value = value.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    value ^= value >> 33;
    (value >> 40) as f32 / (1u32 << 24) as f32
}
