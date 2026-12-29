//! 故事（Stories）圆环 / 标题栏头像叠加 / 列表顶部「更多动态」横条。
//!
//! - 圆环：头像外圈渐变描边，外径恒定、头像向内收 inset（描边 + 空隙）；
//!   未读 = 绿(#34C76F) → 蓝(#3DA1FD) 竖向渐变；已读 = 30% 灰；直播 = 红(#FF2C55)。
//!   描边宽度：size <= 24 时 1.5/1.5（描边/空隙），否则 2/2。
//! - 标题栏头像叠加：最多 3 个 22pt 头像叠加（重叠 4），
//!   超过 3 个时右侧出现 20pt 箭头按钮（ChevronDown，展开时旋转 180 度）。
//! - 「更多动态」展开条（56pt 一列、头像 48、11pt 名字），
//!   展开用 grid-template-rows 0fr→1fr 0.24s、opacity 0.18s、translateY(-4) 过渡。
//!
//! 展开状态是标题栏箭头与列表顶部横条共用的。
//! 本模块只管状态与绘制；点击头像/横条时登记 PENDING_OPEN，App 在帧尾统一打开播放器。
//!
//! 颜色说明：故事圆环的三组颜色是固定品牌色（STORY_UNREAD/READ/LIVE_GRADIENT），
//! theme.rs 里还没有对应 token；
//! 不含 theme.rs，先集中在本文件的四个函数里，后续由主题负责人搬进 theme::。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Instant;

use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::store::models::AvatarPhoto;
use crate::store::stories::StoryChatState;
use crate::theme;
use crate::ui::components::avatars;

// ── 配色（story 常量）──────────────────────────

/// 未读故事圆环渐变顶点：绿
fn unread_top() -> Color32 {
    Color32::from_rgb(0x34, 0xC7, 0x6F)
}

/// 未读故事圆环渐变底点：蓝
fn unread_bottom() -> Color32 {
    Color32::from_rgb(0x3D, 0xA1, 0xFD)
}

/// 已读故事圆环：rgba(128,128,128,0.30)
fn read_ring() -> Color32 {
    Color32::from_rgba_unmultiplied(0x80, 0x80, 0x80, 77)
}

/// 直播故事圆环：红
fn live_ring() -> Color32 {
    Color32::from_rgb(0xFF, 0x2C, 0x55)
}

// ── 圆环状态 ────────────────────────────────────────────────────

/// 圆环状态：配色（未读 / 已读 / 直播）+ 分段数。
///
/// 一个会话有几条活跃故事就切几段
/// 段与段之间留一圈空隙；前 `unread_segments` 段（从 12 点顺时针数）走未读渐变，
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RingState {
    pub unread: bool,
    pub live: bool,
    /// 分段数（= 该会话的活跃故事条数；0 按 1 处理）
    pub segments: u8,
    /// 前几段是未读（从 12 点顺时针）
    pub unread_segments: u8,
}

impl RingState {
    /// 整圈（只知道「有没有动态」时用）。
    pub fn new(unread: bool, live: bool) -> Self {
        Self {
            unread,
            live,
            segments: 1,
            unread_segments: u8::from(unread),
        }
    }

    /// 分段圆环：条数与未读条数由 store 提供。
    pub fn segmented(unread: bool, live: bool, segments: u8, unread_segments: u8) -> Self {
        let segments = segments.max(1);
        Self {
            unread,
            live,
            segments,
            unread_segments: unread_segments.min(segments),
        }
    }
}

impl From<StoryChatState> for RingState {
    fn from(state: StoryChatState) -> Self {
        Self::segmented(state.unread, state.live, state.total, state.unread_count)
    }
}

// ── 几何─────────────

/// 描边粗细与配比。
///
/// 是 `size <= 24 ? 1.5: 2`（固定 px），但那是 CSS 里 4px 级的小环
/// 资料页的环外径是 96、会话列表是 48——固定 2pt 在 96pt 的环上会细成一根线，
/// 和头像的比例完全不对。这里按外径等比缩放：外径 48 时 2pt（与 默认尺寸
/// 一致），小环同样收到 1.5，大环自然变粗（ActiveStoriesSegments
/// 用的是同一套「环粗随半径缩放」的规则）。
pub fn stroke_for(size: f32) -> f32 {
    if size <= 24.0 {
        // 标题栏叠加（22pt）沿用 细线。
        1.5
    } else {
        // 48（会话列表 / 横条）→ 2.0，96（资料页 hero）→ 3.0；
        // 下限 2 保住 默认观感，上限 3.5 防止巨环画成粗饼。
        (size / 32.0).clamp(2.0, 3.5)
    }
}

/// 描边与头像之间的空隙（透明，露出所在表面背景）：与描边同比例，
/// 保持 「描边: 空隙 = 1: 1」的观感。
pub fn gap_for(size: f32) -> f32 {
    stroke_for(size)
}

/// 头像相对环外框的一圈内缩量 = 描边 + 空隙。
pub fn inset_for(size: f32) -> f32 {
    stroke_for(size) + gap_for(size)
}

/// 环外框里头像实际占据的矩形。
pub fn avatar_rect(outer: Rect, size: f32) -> Rect {
    outer.shrink(inset_for(size))
}

/// 外框圆角（px）：由头像圆角按同心反推（radiusCss 的 px 分支）。
fn outer_radius(outer: Rect, radius_pct: u8, size: f32) -> f32 {
    let inset = inset_for(size);
    let avatar = outer.shrink(inset);
    let inner_side = avatar.width().min(avatar.height()).max(0.0);
    let inner_radius = inner_side * 0.5 * (radius_pct.min(100) as f32 / 100.0);
    (inner_radius + inset).min(outer.width().min(outer.height()) * 0.5)
}

// ── 圆环绘制 ────────────────────────────────────────────────────

/// 画故事圆环（不含头像）。返回是否画了环（None = 无活跃故事，不占空隙）。
pub fn paint(ui: &Ui, outer: Rect, state: Option<RingState>, radius_pct: u8) -> bool {
    let Some(state) = state else {
        return false;
    };
    if outer.width() < 4.0 || outer.height() < 4.0 {
        return false;
    }
    let (top, bottom) = if state.live {
        (live_ring(), live_ring())
    } else if state.unread {
        (unread_top(), unread_bottom())
    } else {
        (read_ring(), read_ring())
    };
    let size = outer.width().min(outer.height());
    let stroke = stroke_for(size);
    let radius = outer_radius(outer, radius_pct, size);
    // 直播整圈红（live 时 total = unread = 1，不分段）。
    let segments = if state.live { 1 } else { state.segments.max(1) };
    let unread_segments = if state.live {
        1
    } else {
        state.unread_segments.min(segments)
    };
    paint_ring_band(
        ui,
        outer,
        radius,
        stroke,
        top,
        bottom,
        segments,
        unread_segments,
    );
    true
}

/// 圆环贴图的缓存键：几何（物理像素）+ 配色。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct RingKey {
    /// 贴图边长（物理像素，4px 桶）
    px: u32,
    /// 外框圆角占边长的千分比（避免浮点进 key）
    radius_permille: u32,
    /// 描边占贴图边长的千分比
    stroke_permille: u32,
    top: Color32,
    bottom: Color32,
    /// 分段数（1 = 整圈）
    segments: u8,
    /// 前几段是未读渐变
    unread_segments: u8,
}

thread_local! {
    /// 圆环贴图缓存（每帧复用；与 icons.rs 同一套路，按物理像素 4px 桶）。
    static RING_TEXTURES: RefCell<HashMap<RingKey, egui::TextureHandle>> =
        RefCell::new(HashMap::new());
}

/// 画一个带故事环的头像：先画环，再把头像画进内缩后的矩形。
///
/// 返回头像实际绘制矩形（调用方画未读角标等叠加物时以它为准）。
pub fn paint_avatar_with_state(
    ui: &Ui,
    outer: Rect,
    state: Option<RingState>,
    radius_pct: u8,
    title: &str,
    accent: u8,
    photo: Option<&AvatarPhoto>,
    priority: crate::tdlib::queue::Priority,
) -> Rect {
    let has_ring = paint(ui, outer, state, radius_pct);
    let inner = if has_ring {
        avatar_rect(outer, outer.width().min(outer.height()))
    } else {
        outer
    };
    avatars::paint_account(
        ui, inner, title, accent, photo, false, radius_pct, false, priority,
    );
    inner
}

/// 分段圆环带。
///
/// - 一个会话有几条活跃故事，环就切成几段（第一段从 12 点开始顺时针，
///   间隙落在段与段之间）；
/// - 段间空隙按弧长 `2 × 描边` 留（圆头端帽各吃掉半个描边，视觉空隙 ≈ 描边宽）；
/// - 前 `unread_segments` 段走未读竖向渐变（整环共用一条绝对坐标渐变，不会被
///   单个分段的包围盒压扁），其余段走已读灰；
///
/// 仍然走 SVG + resvg：圆头端帽 / 线宽 / 渐变插值交给 tiny-skia 的覆盖率抗锯齿，
/// 分段只是同一条 SVG 里的多条子路径，不额外引入绘制逻辑。
fn paint_ring_band(
    ui: &Ui,
    outer: Rect,
    outer_radius: f32,
    stroke: f32,
    top: Color32,
    bottom: Color32,
    segments: u8,
    unread_segments: u8,
) {
    let size = outer.width().min(outer.height());
    if size <= 0.0 || stroke <= 0.0 {
        return;
    }
    // 贴图按物理像素取整到 4px 桶：同尺寸同配色同分段只光栅化一次。
    let dpr = ui.ctx().pixels_per_point();
    let px = ((size * dpr).round() as u32)
        .clamp(RING_MIN_TEX, RING_MAX_TEX)
        .div_ceil(4)
        * 4;
    let segments = segments.max(1);
    let key = RingKey {
        px,
        radius_permille: ((outer_radius / size) * 1000.0).round() as u32,
        stroke_permille: ((stroke / size) * 1000.0).round() as u32,
        top,
        bottom,
        segments,
        unread_segments: unread_segments.min(segments),
    };
    let texture = RING_TEXTURES.with(|cache| {
        if let Some(texture) = cache.borrow().get(&key) {
            return texture.clone();
        }
        let image = rasterize_ring(key);
        let texture = ui.ctx().load_texture(
            format!(
                "story-ring-{px}-{segments}-{unread}",
                unread = key.unread_segments
            ),
            image,
            egui::TextureOptions::LINEAR,
        );
        cache.borrow_mut().insert(key, texture.clone());
        texture
    });
    let square = Rect::from_center_size(outer.center(), Vec2::splat(size));
    ui.painter().image(
        texture.id(),
        square,
        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// 圆环贴图边长范围（物理像素）。
const RING_MIN_TEX: u32 = 16;
const RING_MAX_TEX: u32 = 256;

/// 轮廓采样步长（贴图像素）：1.2px 的弦在 96pt 环上的矢高远小于一个像素。
const OUTLINE_STEP_PX: f32 = 1.2;

/// 把分段环带写成 SVG（描边路径 + 圆头端帽）再光栅化成贴图。
fn rasterize_ring(key: RingKey) -> egui::ColorImage {
    let side = key.px as f32;
    let stroke = (side * key.stroke_permille as f32 / 1000.0).max(1.0);
    // 描边以轮廓为中线：轮廓内缩半个描边，圆角同比例收窄。
    // 正圆时 radius = side / 2 - stroke / 2（center.X - thickness / 2 一致）。
    let inset = stroke * 0.5;
    let inner_side = (side - stroke).max(1.0);
    let radius =
        ((side * key.radius_permille as f32 / 1000.0) - inset).clamp(0.0, inner_side * 0.5);
    let perimeter = outline_perimeter(inner_side, radius);

    let mut unread = String::new();
    let mut read = String::new();
    if key.segments <= 1 {
        let path = closed_outline_path(inner_side, radius, inset);
        if key.unread_segments > 0 {
            unread = path;
        } else {
            read = path;
        }
    } else {
        let step = perimeter / key.segments as f32;
        // spacing = 描边 × 2；圆头端帽各伸半个描边，视觉空隙 = 描边宽。
        let spacing = (stroke * 2.0).min(step * 0.8);
        let run = step - spacing;
        for index in 0..key.segments {
            if run <= 0.5 {
                break;
            }
            let start = index as f32 * step + spacing * 0.5;
            let path = open_outline_path(inner_side, radius, inset, start, run);
            // 未读段是「最新的几条」，也就是收在 12 点前的那几段：从 12 点顺时针
            // 画的是旧→新，所以亮的永远在末尾。
            // 从 12 点逆时针递增，未读取前几条，落在同一位置）。
            if index >= key.segments.saturating_sub(key.unread_segments) {
                unread.push_str(&path);
            } else {
                read.push_str(&path);
            }
        }
    }

    let mut paths = String::new();
    if !unread.is_empty() {
        paths.push_str(&format!(
            "<path d=\"{d}\" fill=\"none\" stroke=\"url(#g)\" stroke-width=\"{stroke:.2}\" \
             stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
            d = unread,
        ));
    }
    if !read.is_empty() {
        paths.push_str(&format!(
            "<path d=\"{d}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"{stroke:.2}\" \
             stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
            d = read,
            color = css_color(read_ring()),
        ));
    }
    // 渐变用 userSpaceOnUse：整环共用一条 0→side 的竖向渐变（对应
    // CompositionMappingMode.Absolute），分段不会各取一段自己的包围盒。
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{side}\" height=\"{side}\" \
         viewBox=\"0 0 {side} {side}\">\
         <defs><linearGradient id=\"g\" gradientUnits=\"userSpaceOnUse\" x1=\"0\" y1=\"0\" \
         x2=\"0\" y2=\"{side}\"><stop offset=\"0\" stop-color=\"{top}\"/>\
         <stop offset=\"1\" stop-color=\"{bottom}\"/></linearGradient></defs>{paths}</svg>",
        top = css_color(key.top),
        bottom = css_color(key.bottom),
    );
    let tree = match resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default())
    {
        Ok(tree) => tree,
        // 参数正常时不会失败；失败就当没环，不要把界面画崩。
        Err(_) => return egui::ColorImage::filled([1, 1], Color32::TRANSPARENT),
    };
    let mut pixmap = match resvg::tiny_skia::Pixmap::new(key.px, key.px) {
        Some(pixmap) => pixmap,
        None => return egui::ColorImage::filled([1, 1], Color32::TRANSPARENT),
    };
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::default(),
        &mut pixmap.as_mut(),
    );
    egui::ColorImage::from_rgba_premultiplied([key.px as usize, key.px as usize], pixmap.data())
}

/// 圆角矩形轮廓周长（半径取到边长一半即正圆）。
fn outline_perimeter(side: f32, radius: f32) -> f32 {
    let r = radius.clamp(0.0, side * 0.5);
    let straight = (side - 2.0 * r).max(0.0);
    4.0 * straight + std::f32::consts::TAU * r
}

/// 轮廓上的一段：直边或 90° 圆角。
enum OutlinePiece {
    /// 起点 / 终点（局部坐标）
    Line((f32, f32), (f32, f32)),
    /// 圆心 + 起始角（屏幕坐标，0 = +x，顺时针为正）
    Arc((f32, f32), f32),
}

/// 圆角矩形轮廓上「从 12 点顺时针走 distance」处的点（局部坐标，边长 side）。
///
/// 九段依次是：顶边右半 → 右上圆角 → 右边 → 右下圆角 → 底边 → 左下圆角 →
/// 左边 → 左上圆角 → 顶边左半。半径取到边长一半时退化成正圆。
fn outline_point(side: f32, radius: f32, distance: f32) -> (f32, f32) {
    let r = radius.clamp(0.0, side * 0.5);
    let straight = (side - 2.0 * r).max(0.0);
    let corner = std::f32::consts::FRAC_PI_2 * r;
    let perimeter = (4.0 * straight + 4.0 * corner).max(f32::EPSILON);
    let mut d = distance.rem_euclid(perimeter);
    let top = side * 0.5;
    let pieces = [
        (
            straight * 0.5,
            OutlinePiece::Line((top, 0.0), (side - r, 0.0)),
        ),
        (
            corner,
            OutlinePiece::Arc((side - r, r), -std::f32::consts::FRAC_PI_2),
        ),
        (straight, OutlinePiece::Line((side, r), (side, side - r))),
        (corner, OutlinePiece::Arc((side - r, side - r), 0.0)),
        (straight, OutlinePiece::Line((side - r, side), (r, side))),
        (
            corner,
            OutlinePiece::Arc((r, side - r), std::f32::consts::FRAC_PI_2),
        ),
        (straight, OutlinePiece::Line((0.0, side - r), (0.0, r))),
        (corner, OutlinePiece::Arc((r, r), std::f32::consts::PI)),
        (straight * 0.5, OutlinePiece::Line((r, 0.0), (top, 0.0))),
    ];
    for (length, piece) in pieces {
        if length <= 0.0 {
            continue;
        }
        if d <= length {
            let t = d / length;
            return match piece {
                OutlinePiece::Line(from, to) => {
                    (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t)
                }
                OutlinePiece::Arc(center, start) => {
                    let angle = start + t * std::f32::consts::FRAC_PI_2;
                    (center.0 + r * angle.cos(), center.1 + r * angle.sin())
                }
            };
        }
        d -= length;
    }
    // 浮点误差兜底：回到 12 点。
    (top, 0.0)
}

/// 一段圆弧 / 直边（开放子路径）：圆头端帽由 SVG 的 stroke-linecap 补出来。
fn open_outline_path(side: f32, radius: f32, inset: f32, start: f32, len: f32) -> String {
    let samples = ((len / OUTLINE_STEP_PX).ceil() as usize).max(2);
    let mut data = String::with_capacity(samples * 18);
    for index in 0..=samples {
        let distance = start + len * index as f32 / samples as f32;
        let (x, y) = outline_point(side, radius, distance);
        let command = if index == 0 { 'M' } else { 'L' };
        data.push_str(&format!(
            "{command}{x:.2} {y:.2}",
            x = x + inset,
            y = y + inset
        ));
    }
    data
}

/// 整圈闭合轮廓（单段时用，没有起止端帽）。
fn closed_outline_path(side: f32, radius: f32, inset: f32) -> String {
    let perimeter = outline_perimeter(side, radius);
    let samples = ((perimeter / OUTLINE_STEP_PX).ceil() as usize).max(8);
    let mut data = String::with_capacity(samples * 18);
    for index in 0..samples {
        let (x, y) = outline_point(side, radius, perimeter * index as f32 / samples as f32);
        let command = if index == 0 { 'M' } else { 'L' };
        data.push_str(&format!(
            "{command}{x:.2} {y:.2}",
            x = x + inset,
            y = y + inset
        ));
    }
    data.push('Z');
    data
}

/// egui 颜色 → SVG `#rrggbb` / `#rrggbbaa`。
///
/// 已读环是 rgba(128,128,128,0.30)：alpha 必须一起带上，否则已读环会变成
/// 一块实心灰，比未读还抢眼。
fn css_color(color: Color32) -> String {
    if color.a() == 255 {
        format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b())
    } else {
        format!(
            "#{:02x}{:02x}{:02x}{:02x}",
            color.r(),
            color.g(),
            color.b(),
            color.a()
        )
    }
}

// ── App 发布的快照（线程局部）──────────────────────────────────

/// 一个可以画在标题栏 / 故事横条里的动态会话。
#[derive(Debug, Clone, Default)]
pub struct StoryChip {
    pub chat_id: i64,
    pub title: String,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    pub state: StoryChatState,
}

/// 每帧快照：自己的环 + 有序的全部动态会话（自己排最前）。
#[derive(Debug, Clone, Default)]
pub struct StorySnapshot {
    pub self_chip: Option<StoryChip>,
    /// 动态列表里的会话（标题栏叠加 /「更多动态」横条用，按 order 排序）。
    pub chips: Vec<StoryChip>,
    /// 全部有活跃故事的会话（会话列表行的圆环用；含不在动态列表里的）。
    pub row_chips: Vec<StoryChip>,
    /// 标题栏叠加最多显示几个
    pub max_rings: usize,
}

/// 「更多动态」展开条的动画状态。
#[derive(Clone, Copy)]
struct StripState {
    expanded: bool,
    from: f32,
    changed_at: Option<Instant>,
}

impl Default for StripState {
    fn default() -> Self {
        Self {
            expanded: false,
            from: 0.0,
            changed_at: None,
        }
    }
}

thread_local! {
    static SNAPSHOT: RefCell<StorySnapshot> = RefCell::new(StorySnapshot::default());
    static STRIP: RefCell<StripState> = RefCell::new(StripState::default());
    /// 头像/横条被点击后待打开的 chat id（App 在帧尾统一消费）。
    static PENDING_OPEN: Cell<Option<i64>> = Cell::new(None);
    /// 展开条的横向滚动偏移（用原生 overflow-x-auto，egui 手写）。
    static STRIP_SCROLL: Cell<f32> = Cell::new(0.0);
}

/// 切换账号：丢掉上一个账号发布的故事快照 / 展开条状态与待打开会话。
///
/// 新账号的故事列表要等 TDLib 重新下发后才能发布，旧快照不能留到新账号上。
pub fn reset_account_state() {
    SNAPSHOT.with(|slot| *slot.borrow_mut() = StorySnapshot::default());
    STRIP.with(|slot| *slot.borrow_mut() = StripState::default());
    PENDING_OPEN.with(|slot| slot.set(None));
    STRIP_SCROLL.with(|slot| slot.set(0.0));
}

/// 展开 / 收起过渡时长。
const STRIP_TRANSITION_SECS: f32 = 0.24;

/// App 每帧调用：发布故事快照（版本没变时 App 会跳过）。
pub fn publish(snapshot: StorySnapshot) {
    SNAPSHOT.with(|slot| *slot.borrow_mut() = snapshot);
}

/// 当前快照副本。
pub fn snapshot() -> StorySnapshot {
    SNAPSHOT.with(|slot| slot.borrow().clone())
}

/// 某个会话的圆环状态（会话列表行用）。
pub fn chat_state(chat_id: i64) -> Option<RingState> {
    SNAPSHOT.with(|slot| {
        let snapshot = slot.borrow();
        snapshot
            .chips
            .iter()
            // 不在主动态列表里的对话（只有公开 / 归档故事）在会话列表里同样要画环：
            // getChatStoryState 也不做 inStoryList 过滤。
            .chain(snapshot.row_chips.iter())
            .find(|chip| chip.chat_id == chat_id)
            .map(|chip| RingState::from(chip.state))
    })
}

/// 当前用户自己是否有动态（标题栏头像环）。
pub fn self_state() -> Option<RingState> {
    SNAPSHOT.with(|slot| {
        slot.borrow()
            .self_chip
            .as_ref()
            .map(|chip| RingState::from(chip.state))
    })
}

/// 「更多动态」是否展开（标题栏箭头 ↔ 列表顶部横条共用， storiesExpanded）。
pub fn stories_expanded() -> bool {
    STRIP.with(|slot| slot.borrow().expanded)
}

/// 展开条的动画进度 0..1（展开→1、收起→0）。
fn strip_fraction() -> f32 {
    STRIP.with(|slot| {
        let mut state = slot.borrow_mut();
        let target = if state.expanded { 1.0 } else { 0.0 };
        let Some(changed) = state.changed_at else {
            return target;
        };
        let t = (changed.elapsed().as_secs_f32() / STRIP_TRANSITION_SECS).clamp(0.0, 1.0);
        // CSS ease 近似：smoothstep（进出都顺）。
        let eased = t * t * (3.0 - 2.0 * t);
        let value = state.from + (target - state.from) * eased;
        if t >= 1.0 {
            state.changed_at = None;
            state.from = target;
        }
        value
    })
}

pub fn set_stories_expanded(expanded: bool) {
    if stories_expanded() == expanded {
        return;
    }
    let current = strip_fraction();
    STRIP.with(|slot| {
        let mut state = slot.borrow_mut();
        state.expanded = expanded;
        state.from = current;
        state.changed_at = Some(Instant::now());
    });
}

pub fn toggle_stories_expanded() {
    set_stories_expanded(!stories_expanded());
}

/// 展开条当前占用高度（含过渡中间态）；动画中会请求重绘。
pub fn strip_height(ctx: &egui::Context) -> f32 {
    // 展开 / 收起过渡中保持重绘（首帧 fraction 仍是 0，光看 fraction 会漏掉这次请求）。
    if STRIP.with(|slot| slot.borrow().changed_at.is_some()) {
        ctx.request_repaint();
    }
    let fraction = strip_fraction();
    if fraction <= 0.0 || SNAPSHOT.with(|slot| slot.borrow().chips.is_empty()) {
        return 0.0;
    }
    fraction * STRIP_HEIGHT
}

/// 会话列表头像环点击：登记待打开的 chat id（App 帧尾统一消费）。
pub fn request_open(chat_id: i64) {
    PENDING_OPEN.with(|slot| slot.set(Some(chat_id)));
}

pub fn take_pending_open() -> Option<i64> {
    PENDING_OPEN.with(|slot| slot.take())
}

// ── 标题栏接口（由 lead 在 titlebar 代理完成后接入）─────────────

/// 标题栏自己的 24pt 动态环。
///
/// rect 是头像外框；返回 true 表示
/// 画了环，此时头像应画在 avatar_rect 返回的内框里（24 → 内缩 6 → 18）。
/// 接入方式（titlebar 代理完成后由 lead 加一行）：
///   if story_ring::titlebar_story_ring(ui, avatar) { 画 18pt 头像 } else { 画 22pt 头像 }
pub fn titlebar_story_ring(ui: &Ui, rect: Rect) -> bool {
    paint(ui, rect, self_state(), 100)
}

/// 标题栏动态头像叠加的尺寸规格。
///
/// 桌面标题栏用 [`TITLEBAR_STACK_LAYOUT`]；Android 竖屏下放的放大顶部栏传入自己的规格，
/// 不改动桌面 / 横屏的尺寸。`arrow` 是超出上限时的展开按钮直径，`arrow_gap` 是它与最后一枚
/// 头像之间的间距。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TitlebarStackLayout {
    pub avatar: f32,
    pub overlap: f32,
    pub arrow: f32,
    pub arrow_gap: f32,
}

impl TitlebarStackLayout {
    /// 后一枚圆环完全盖住前一枚头像时允许的最大重叠量。
    ///
    /// 环由外向内依次是 `stroke` 描边、`gap` 透明环隙、头像；前一枚头像要停在后一枚
    /// 透明环隙之前，重叠上限为 `2 * stroke + gap`。再留 0.5pt 给抗锯齿与 DPI 取整。
    pub fn max_safe_overlap(avatar: f32) -> f32 {
        (stroke_for(avatar) * 2.0 + gap_for(avatar) - 0.5).max(0.0)
    }

    pub fn is_safe(&self) -> bool {
        self.overlap <= Self::max_safe_overlap(self.avatar)
    }

    /// 指定数量的头像叠加占用宽度（`n * avatar - (n - 1) * overlap`）。
    pub fn stack_width(&self, count: usize) -> f32 {
        if count == 0 {
            0.0
        } else {
            count as f32 * self.avatar - (count.saturating_sub(1)) as f32 * self.overlap
        }
    }

    /// 整组占用宽度：最多 `MAX_STORY_RINGS` 个头像，超出时再加箭头。
    pub fn total_width(&self, count: usize) -> f32 {
        let shown = count.min(MAX_STORY_RINGS);
        let mut width = self.stack_width(shown);
        if count > shown {
            width += self.arrow_gap + self.arrow;
        }
        width
    }
}

#[cfg(test)]
mod stack_layout_tests {
    use super::{stroke_for, STACK_OVERLAP, TITLEBAR_STACK_LAYOUT};
    use crate::ui::layout::title_bar::android_portrait_story_stack;

    #[test]
    fn stack_overlap_keeps_rings_merged_and_does_not_expose_previous_avatar() {
        let desktop = TITLEBAR_STACK_LAYOUT;
        let android = android_portrait_story_stack();
        assert_eq!(desktop.overlap, STACK_OVERLAP);
        assert_eq!(android.overlap, 5.5);
        for layout in [desktop, android] {
            // 叠放时两枚圆环必须仍相交，同时前一枚头像不能伸进后一枚的透明环隙。
            assert!(layout.overlap > 0.0);
            assert!(layout.overlap < layout.avatar);
            assert!(layout.is_safe());
            assert!(layout.overlap > stroke_for(layout.avatar));
        }
    }
}

/// 默认标题栏的叠加规格（22pt 头像、4pt 重叠、20pt 展开按钮）。
pub const TITLEBAR_STACK_LAYOUT: TitlebarStackLayout = TitlebarStackLayout {
    avatar: STACK_SIZE,
    overlap: STACK_OVERLAP,
    arrow: 20.0,
    arrow_gap: 4.0,
};

/// 标题栏的动态头像叠加。
///
/// rect 是可用区域（左对齐、纵向居中）；内部处理头像点击（打开对应会话的动态）
/// 与箭头点击（展开 / 收起「更多动态」），返回是否画了内容（供标题栏让位）。
/// 超过 MAX_STORY_RINGS 个时显示 `layout.arrow` 的箭头；展开时箭头 200ms 旋转 180 度。
pub fn titlebar_story_stack(ui: &Ui, rect: Rect, layout: TitlebarStackLayout) -> bool {
    debug_assert!(layout.is_safe(), "标题栏头像重叠量超过环隙遮挡上限");
    let snapshot = snapshot();
    if snapshot.chips.is_empty() {
        return false;
    }
    let cap = if snapshot.max_rings == 0 {
        MAX_STORY_RINGS
    } else {
        snapshot.max_rings
    };
    let shown = snapshot.chips.len().min(cap);
    let center_y = rect.center().y;
    let avatar = layout.avatar;
    for index in 0..shown {
        let chip = &snapshot.chips[index];
        let x = rect.left() + index as f32 * (avatar - layout.overlap);
        let chip_rect =
            Rect::from_center_size(Pos2::new(x + avatar * 0.5, center_y), Vec2::splat(avatar));
        paint_avatar_with_state(
            ui,
            chip_rect,
            Some(RingState::from(chip.state)),
            100,
            &chip.title,
            chip.accent,
            chip.photo.as_ref(),
            crate::tdlib::queue::Priority::Low,
        );
        // 后面的头像盖住前面的：命中判定按登记顺序留给最后一张。
        let resp = ui.interact(
            chip_rect,
            ui.scope_id().with(("story_stack", chip.chat_id)),
            Sense::click(),
        );
        if resp.clicked() {
            request_open(chip.chat_id);
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    let width = layout.stack_width(shown);
    // 箭头旋转依赖展开进度：过渡中保持重绘（列表页也会请求，这里兜底标题栏路由）。
    if STRIP.with(|slot| slot.borrow().changed_at.is_some()) {
        ui.ctx().request_repaint();
    }
    if snapshot.chips.len() > shown {
        // 默认规格是 ml-1（4pt）后 20×20 圆形箭头按钮。
        let arrow = Rect::from_center_size(
            Pos2::new(
                rect.left() + width + layout.arrow_gap + layout.arrow * 0.5,
                center_y,
            ),
            Vec2::splat(layout.arrow),
        );
        let resp = ui.interact(
            arrow,
            ui.scope_id().with("story_stack_expand"),
            Sense::click(),
        );
        if resp.hovered() {
            ui.painter()
                .circle_filled(arrow.center(), layout.arrow * 0.5, theme::hover_bg());
        }
        // 展开进度驱动箭头旋转。
        let rotation = strip_fraction() * std::f32::consts::PI;
        paint_chevron(
            ui,
            arrow.center(),
            layout.arrow * 0.7,
            rotation,
            theme::text_muted(),
        );
        if resp.clicked() {
            toggle_stories_expanded();
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    true
}

/// 标题栏叠加头像尺寸。
pub const STACK_SIZE: f32 = 22.0;
/// 相邻头像重叠量。
///
/// 上限为 `2 * stroke + gap`（22pt 时 4.5pt）：超过后前一枚头像会进入后一枚的透明环隙；
/// 收到 4pt 保留 0.5pt 抗锯齿余量，同时两枚圆环仍保持相交。
pub const STACK_OVERLAP: f32 = 4.0;
/// 标题栏叠加最多显示几个。
pub const MAX_STORY_RINGS: usize = 3;

/// 用两条线画 Lucide 的 chevron-down（m6 9 6 6 6-6），支持旋转。
///
/// egui 没有矢量旋转 API，图标模块只提供轴对齐贴图；这里按 Lucide 原始路径画两条
/// 圆头线段（stroke 2 / 24 viewBox），只为了做 200ms 旋转过渡。
fn paint_chevron(ui: &Ui, center: Pos2, size: f32, angle: f32, color: Color32) {
    let scale = size / 24.0;
    let origin = Pos2::new(center.x - size * 0.5, center.y - size * 0.5);
    let point = |x: f32, y: f32| {
        let base = Pos2::new(origin.x + x * scale, origin.y + y * scale);
        let dx = base.x - center.x;
        let dy = base.y - center.y;
        let (sin, cos) = angle.sin_cos();
        Pos2::new(
            center.x + dx * cos - dy * sin,
            center.y + dx * sin + dy * cos,
        )
    };
    let stroke = Stroke::new(2.0 * scale, color);
    let start = point(6.0, 9.0);
    let mid = point(12.0, 15.0);
    let end = point(18.0, 9.0);
    ui.painter().line_segment([start, mid], stroke);
    ui.painter().line_segment([mid, end], stroke);
}

// ── 会话列表顶部的「更多动态」展开条 ────────────────────────────

/// 展开条总高度：pt-1.5(6) + 头像 48 + gap-1(4) + 名字 14 + pb-2(8)。
pub const STRIP_HEIGHT: f32 = 80.0;
/// 每一列宽度。
const STRIP_ITEM_W: f32 = 56.0;
/// 列间距。
const STRIP_GAP: f32 = 4.0;
/// 左右内边距。
const STRIP_PAD: f32 = 10.0;

/// 画「更多动态」展开条。
///
/// 调用方先取 strip_height 决定页头下移量，再在搜索栏上方调用本函数；
/// 返回被点击的 chat id（App 打开对应会话的播放器）。
pub fn story_overflow_strip(ui: &mut Ui) -> Option<i64> {
    let fraction = strip_fraction();
    if fraction <= 0.0 {
        return None;
    }
    let snapshot = snapshot();
    if snapshot.chips.is_empty() {
        return None;
    }
    let width = ui.available_width();
    let height = (STRIP_HEIGHT * fraction).max(0.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());

    // 过渡：opacity 0.18s + translateY(-4px)。整体透明度交给 Ui::set_opacity
    // 头像 / 文字一起淡出（只对文字乘 alpha 的话头像会「突然出现」）。
    let fade = fraction.clamp(0.0, 1.0);
    let offset_y = -4.0 * (1.0 - fraction);
    ui.set_opacity(fade);
    let painter = ui.painter().with_clip_rect(rect);

    let count = snapshot.chips.len();
    let content_w = STRIP_PAD * 2.0 + count as f32 * STRIP_ITEM_W
        - (count.saturating_sub(1)) as f32 * STRIP_GAP;
    let max_scroll = (content_w - width).max(0.0);
    let mut scroll = STRIP_SCROLL.with(Cell::get).clamp(0.0, max_scroll);
    // 鼠标竖轮 → 横向滑动；只有内容超宽时才吃滚轮。
    if max_scroll > 0.0 && ui.rect_contains_pointer(rect) {
        let delta = ui.input(|input| input.smooth_scroll_delta.y);
        if delta.abs() > 0.0 {
            scroll = (scroll + delta).clamp(0.0, max_scroll);
            STRIP_SCROLL.with(|slot| slot.set(scroll));
        }
    }

    let name_color = if theme::is_dark() {
        Color32::from_rgb(0xD1, 0xD5, 0xDB) // gray-300
    } else {
        Color32::from_rgb(0x4B, 0x55, 0x63) // gray-600
    };
    let mut clicked = None;
    for (index, chip) in snapshot.chips.iter().enumerate() {
        let x = rect.left() + STRIP_PAD + index as f32 * (STRIP_ITEM_W + STRIP_GAP) - scroll;
        if x + STRIP_ITEM_W < rect.left() || x > rect.right() {
            continue;
        }
        let avatar = Rect::from_min_size(
            Pos2::new(x + (STRIP_ITEM_W - 48.0) * 0.5, rect.top() + 6.0 + offset_y),
            Vec2::splat(48.0),
        );
        let state = RingState::from(chip.state);
        paint_avatar_with_state(
            ui,
            avatar,
            Some(state),
            100,
            &chip.title,
            chip.accent,
            chip.photo.as_ref(),
            crate::tdlib::queue::Priority::Low,
        );
        let label_rect = Rect::from_min_size(
            Pos2::new(x, avatar.bottom() + 4.0),
            Vec2::new(STRIP_ITEM_W, 14.0),
        );
        paint_truncated_centered(&painter, label_rect, &chip.title, 11.0, name_color);
        // 整列（头像 + 名字）都可点，保持一致。
        let hit = Rect::from_min_max(
            Pos2::new(x, rect.top() + offset_y),
            Pos2::new(x + STRIP_ITEM_W, avatar.bottom() + 18.0),
        );
        let resp = ui.interact(
            hit,
            ui.scope_id().with(("story_strip", chip.chat_id)),
            Sense::click(),
        );
        if resp.clicked() {
            clicked = Some(chip.chat_id);
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    ui.set_opacity(1.0);
    clicked
}

/// 单行省略 + 居中的小字（展开条名字）。
fn paint_truncated_centered(
    painter: &egui::Painter,
    rect: Rect,
    text: &str,
    size: f32,
    color: Color32,
) {
    if text.is_empty() {
        return;
    }
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: egui::FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = rect.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = painter.layout_job(job);
    let pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.top() + (14.0 - galley.size().y) * 0.5,
    );
    painter.galley(pos, galley, color);
}
