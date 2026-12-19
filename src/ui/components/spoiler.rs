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

/// 是否已经点开（含动画进行中）；本次对话内一直为 true。
pub fn revealed(ctx: &Context, key: egui::Id) -> bool {
    with_session(ctx, |state| state.revealed.contains_key(&key))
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

/// 揭示动画在 `progress`（0..1 线性时间）时的中央洞口（屏幕坐标）。
///
/// 洞口与遮罩同中心，宽高按 ease-out cubic 从 0 扩到整块遮罩；随进度推进从中间
/// 向四周扩散，进度 1 时正好等于整块遮罩。
pub fn reveal_hole(rect: Rect, progress: f32) -> Rect {
    let p = progress.clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - p).powi(3);
    Rect::from_center_size(
        rect.center(),
        Vec2::new(
            rect.width().max(0.0) * eased,
            rect.height().max(0.0) * eased,
        ),
    )
}

/// `rect` 去掉中央 `hole` 后剩下的四块矩形（上 / 下 / 左 / 右，可能有零面积）。
fn outside_strips(rect: Rect, hole: Rect) -> [Rect; 4] {
    let top = Rect::from_min_max(rect.min, Pos2::new(rect.right(), hole.top()));
    let bottom = Rect::from_min_max(Pos2::new(rect.left(), hole.bottom()), rect.max);
    let left = Rect::from_min_max(
        Pos2::new(rect.left(), hole.top()),
        Pos2::new(hole.left(), hole.bottom()),
    );
    let right = Rect::from_min_max(
        Pos2::new(hole.right(), hole.top()),
        Pos2::new(rect.right(), hole.bottom()),
    );
    [top, bottom, left, right]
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
/// 底图只用 minithumbnail 的磨砂版本（[crate::ui::components::avatars::mini_texture_square]），
/// 并按显示矩形的圆角几何裁剪：本地原图已就绪也不能透出来，圆角外也不能漏底色。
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
    paint_media_region(ui, &painter, rect, radii, now, photo, seed);
}

/// 媒体遮罩的揭示动画：在中央洞口之外继续画完整遮罩，洞口随 `progress` 从中心扩散到整块。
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
    for strip in outside_strips(rect, hole) {
        let clip = strip.intersect(rect).intersect(ui.clip_rect());
        if clip.width() <= 0.5 || clip.height() <= 0.5 {
            continue;
        }
        let painter = ui.painter().with_clip_rect(clip);
        paint_media_region(ui, &painter, rect, radii, now, photo, seed);
    }
}

fn paint_media_region(
    ui: &Ui,
    painter: &Painter,
    rect: Rect,
    radii: CornerRadius,
    now: f64,
    photo: Option<&crate::store::models::AvatarPhoto>,
    seed: u64,
) {
    let shaped = crate::ui::components::avatars::mini_texture_square(ui, photo)
        .map(|texture| {
            crate::ui::components::rounded_image::paint_on(
                painter,
                rect,
                texture,
                Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
                radii,
            );
        })
        .is_some();
    if !shaped {
        painter.rect_filled(
            rect,
            radii,
            crate::theme::blend(crate::theme::card_bg(), crate::theme::text_primary(), 0.2),
        );
    }
    // 默认媒体遮罩底色：0x54 黑。
    painter.rect_filled(rect, radii, Color32::from_black_alpha(0x54));
    paint_field_on(painter, rect, radii, seed, now, media_style());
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

/// 只在 `hole`（屏幕坐标）之外画一层遮罩：用于文本 / 富文本的中央向外扩散揭示动画。
///
/// 洞口与遮罩可能属于不同的矩形（一个段落里的多个剧透片段共用一个段落中心），
/// 因此由调用方传入已经算好的洞口矩形。
pub fn paint_seeded_outside(
    ui: &Ui,
    rect: Rect,
    radii: CornerRadius,
    now: f64,
    style: Style,
    seed: u64,
    hole: Rect,
) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
    for strip in outside_strips(rect, hole) {
        let clip = strip.intersect(rect).intersect(ui.clip_rect());
        if clip.width() <= 0.5 || clip.height() <= 0.5 {
            continue;
        }
        let painter = ui.painter().with_clip_rect(clip);
        if style.background.a() > 0 {
            painter.rect_filled(rect, radii, style.background);
        }
        paint_field_on(&painter, rect, radii, seed, now, style);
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
    paint_field_on(&painter, rect, radii, seed, now, style);
}

/// 同 [`paint_field`]，直接画在已裁剪的 `painter` 上（揭示动画分块裁剪时复用）。
fn paint_field_on(
    painter: &Painter,
    rect: Rect,
    radii: CornerRadius,
    seed: u64,
    now: f64,
    style: Style,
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
///
/// 四角各取自己的半径：媒体格可能只有部分角是圆的（宫格内部是方角），
/// 统一用最大半径裁会把方角多切掉一块，统一用 0 又会让圆角处粒子溢出。
fn inside_rounded(rect: Rect, radii: CornerRadius, point: Pos2, inset: f32) -> bool {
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
    if radius <= 0.0 {
        return rect.contains(point);
    }
    let half_w = rect.width() * 0.5;
    let half_h = rect.height() * 0.5;
    let qx = (point.x - rect.center().x).abs() - (half_w - radius);
    let qy = (point.y - rect.center().y).abs() - (half_h - radius);
    let distance = (qx.max(0.0) * qx.max(0.0) + qy.max(0.0) * qy.max(0.0)).sqrt()
        + qx.max(qy).min(0.0)
        - radius;
    distance <= -inset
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particle_count_matches_unigram_density_and_cap() {
        let area = 120.0 * 80.0;
        let media = ((area / 35.0) * media_style().density).clamp(8.0, MAX_PARTICLES);
        let text = ((area / 35.0) * text_style(Color32::WHITE).density).clamp(8.0, MAX_PARTICLES);
        assert!(
            (text - media * 4.0).abs() < 0.01,
            "文本剧透的粒子密度是媒体的 4 倍"
        );
        let huge = ((4000.0 * 4000.0 / 35.0) * media_style().density).clamp(8.0, MAX_PARTICLES);
        assert_eq!(huge, MAX_PARTICLES);
    }

    /// 粒子必须被圆角形状裁掉：顶部圆角外的不许出现，同位置的底部方角里必须有。
    #[test]
    fn particles_are_clipped_by_rounded_corners() {
        let rect = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 120.0));
        let radii = CornerRadius {
            nw: 10,
            ne: 10,
            sw: 0,
            se: 0,
        };
        // 左上角 1×1 的极角点：在方角里，但在 10pt 圆弧之外。
        assert!(!inside_rounded(rect, radii, egui::pos2(0.5, 0.5), 0.0));
        // 同位置的左下角是方角（媒体下缘交给 caption），必须保留。
        assert!(inside_rounded(rect, radii, egui::pos2(0.5, 119.5), 0.0));
        // 边中点与中心都在形状内。
        assert!(inside_rounded(rect, radii, egui::pos2(100.0, 0.5), 0.0));
        assert!(inside_rounded(rect, radii, rect.center(), 0.0));
        // 四角全圆时四个角都裁掉。
        assert!(!inside_rounded(
            rect,
            CornerRadius::same(10),
            egui::pos2(199.5, 0.5),
            0.0
        ));
    }

    #[test]
    fn random_is_deterministic_and_in_range() {
        let a = rand01(7, 3, 1);
        let b = rand01(7, 3, 1);
        assert_eq!(a, b);
        assert!((0.0..1.0).contains(&a));
        assert_ne!(a, rand01(7, 4, 1));
    }

    /// 同一个遮罩滚出 / 滚回视口时，几何只跟着尺寸走，不能把屏幕坐标混进种子。
    #[test]
    fn seed_is_stable_across_scroll() {
        let a = Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(240.0, 120.0));
        let b = Rect::from_min_size(egui::pos2(10.0, -730.0), egui::vec2(240.0, 120.0));
        assert_eq!(seed_of(a), seed_of(b), "滚动（top 变化）不能改变粒子种子");
        let wider = Rect::from_min_size(a.min, egui::vec2(241.0, 120.0));
        assert_ne!(seed_of(a), seed_of(wider), "不同尺寸仍要有不同图案");
    }

    static SESSION_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// 揭示后不随时间恢复遮罩；只有重新进入对话（`begin_chat_session`）才清空。
    #[test]
    fn reveal_persists_until_chat_reentry_not_timeout() {
        let _guard = SESSION_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let ctx = Context::default();
        let key = egui::Id::unique("spoiler-test-reveal-key");
        begin_chat_session();
        assert_eq!(reveal_phase(&ctx, key, 1.0), RevealPhase::Hidden);
        assert!(!revealed(&ctx, key));

        reveal(&ctx, key, 10.0);
        assert!(revealed(&ctx, key), "点开后立刻进入已揭示态");
        match reveal_phase(&ctx, key, 10.1) {
            RevealPhase::Revealing(progress) => {
                assert!(progress > 0.0 && progress < 1.0, "动画中间进度：{progress}")
            }
            other => panic!("点击后应处于揭示动画中，实际 {other:?}"),
        }
        assert_eq!(
            reveal_phase(&ctx, key, 1000.0),
            RevealPhase::Revealed,
            "哪怕过很久也保持完全揭示，不再自动恢复遮罩"
        );
        assert!(revealed(&ctx, key));
        // 重复点击不重启动画。
        reveal(&ctx, key, 1000.0);
        assert_eq!(reveal_phase(&ctx, key, 1000.0), RevealPhase::Revealed);

        begin_chat_session();
        assert!(!revealed(&ctx, key), "重新进入对话后遮罩应恢复");
        assert_eq!(reveal_phase(&ctx, key, 1000.0), RevealPhase::Hidden);
    }

    /// 揭示动画洞口从中心向外扩：中间时刻只露中心一块，最终等于整块遮罩。
    #[test]
    fn reveal_hole_expands_from_center_to_full_rect() {
        let rect = Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 100.0));
        let start = reveal_hole(rect, 0.0);
        assert!(start.width() <= 0.01 && start.height() <= 0.01);
        assert!((start.center() - rect.center()).length() < 0.01);

        let mid = reveal_hole(rect, 0.5);
        assert!(
            (mid.center() - rect.center()).length() < 0.01,
            "洞口保持居中"
        );
        assert!(mid.width() > 0.0 && mid.width() < rect.width());
        assert!(mid.height() > 0.0 && mid.height() < rect.height());

        let later = reveal_hole(rect, 0.8);
        assert!(later.width() > mid.width() && later.height() > mid.height());

        let full = reveal_hole(rect, 1.0);
        assert!((full.width() - rect.width()).abs() < 0.01);
        assert!((full.height() - rect.height()).abs() < 0.01);
        assert!((full.center() - rect.center()).length() < 0.01);

        let hole = reveal_hole(rect, 0.5);
        let strips = outside_strips(rect, hole);
        for strip in strips {
            let area = strip.width().max(0.0) * strip.height().max(0.0);
            if area > 0.0 {
                assert!(
                    !strip.contains(rect.center()),
                    "四块残留遮罩都不能盖住中央洞口：{strip:?}"
                );
            }
        }
        let covered: f32 = strips
            .iter()
            .map(|strip| strip.width().max(0.0) * strip.height().max(0.0))
            .sum();
        let expected = rect.width() * rect.height() - hole.width() * hole.height();
        assert!(
            (covered - expected).abs() < 1.0,
            "上/下/左/右四块应恰好覆盖洞口以外的区域：{covered} vs {expected}"
        );
    }
}
