//! 桌面与 Android 的页面 UI 双向滑动过渡。
//!
//! 背景 / 壁纸始终固定在根层，只有其上的页面 UI 进入快照并横向移动。发起导航当帧
//! 从 `UiShapeMark` 开始抓 `ClippedShape` 并预三角化；下一帧预热新页后固化新页 UI，
//! 播放帧只回放两组 UI mesh。前进时旧 UI 退出、新 UI 从右侧滑入，返回严格反向。
//! `Frost` 等裸 GL callback 不参与回放，转场期间由调用方临时停用（退回同色遮罩绘制）。

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self,
    epaint::{ClippedShape, Mesh, Primitive},
    layers::ShapeIdx,
    LayerId, Rect, Shape, TextureHandle, TextureId,
};

const DESKTOP_DURATION: f32 = 0.24;
const ANDROID_DURATION: f32 = 0.16;
/// 同步抓取理论上下一帧就绪；保留兜底，避免异常帧让导航永久停在 pending。
const PENDING_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// 整张内容卡片一起滑：窄屏页面，以及宽屏会同时替换左右两栏的一级路由。
    Content,
    /// 宽屏右栏内部页：只动右栏 UI，左侧列表保持不动。
    RightPane,
}

#[derive(Clone, Copy, Debug)]
struct Capture {
    rect: Rect,
    ppp: f32,
    viewport: (f32, f32),
}

struct Pending {
    direction: Direction,
    scope: Scope,
    capture: Capture,
    started: Instant,
    generation: u64,
    action: Option<Box<dyn FnOnce(&mut crate::app::App) + Send>>,
}

struct UiSnapshot {
    generation: u64,
    old_meshes: Vec<OldMesh>,
    texture_ids: Vec<TextureId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureMode {
    /// 当前帧继续绘制原始 shapes（点击当帧抓旧页时保留 Frost / 视频等 callback）。
    Keep,
    /// 已做过一次三角化，用 mesh 替换当前帧原始 shapes，避免帧尾重复三角化。
    Replace,
    /// 预热帧把新页 shapes 从当前帧移除，稍后用旧页快照覆盖。
    Remove,
}

struct OldMesh {
    clip: Rect,
    mesh: Arc<Mesh>,
}

struct Active {
    direction: Direction,
    scope: Scope,
    rect: Rect,
    viewport: (f32, f32),
    ppp: f32,
    started: Option<Instant>,
    old_meshes: Vec<OldMesh>,
    new_meshes: Option<Vec<OldMesh>>,
    _pinned_textures: Vec<TextureHandle>,
}

/// 当前帧页面 UI 绘制开始前，在根绘制列表中落下的位置标记。
#[derive(Clone, Copy, Debug)]
pub struct UiShapeMark(ShapeIdx);

pub struct PageTransition {
    pending: Option<Pending>,
    active: Option<Active>,
    snapshot: Option<UiSnapshot>,
    generation: u64,
    last_ctx: Option<egui::Context>,
    content_rect: Rect,
    right_rect: Rect,
    narrow: bool,
    applying_action: bool,
}

impl Default for PageTransition {
    fn default() -> Self {
        Self {
            pending: None,
            active: None,
            snapshot: None,
            generation: 0,
            last_ctx: None,
            content_rect: Rect::NOTHING,
            right_rect: Rect::NOTHING,
            narrow: true,
            applying_action: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Offsets {
    pub old: f32,
    pub new: f32,
}

impl PageTransition {
    /// 当前帧是否处于等待抓 UI / 播放动画中的任一阶段。
    pub fn is_busy(&self) -> bool {
        self.pending.is_some() || self.active.is_some()
    }

    pub fn is_animating(&self) -> bool {
        self.active.is_some()
    }

    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn is_applying_action(&self) -> bool {
        self.applying_action
    }

    pub fn set_applying_action(&mut self, applying: bool) {
        self.applying_action = applying;
    }

    pub fn active_scope(&self) -> Option<Scope> {
        self.active.as_ref().map(|active| active.scope)
    }

    pub fn pending_scope(&self) -> Option<Scope> {
        self.pending.as_ref().map(|pending| pending.scope)
    }

    pub fn warmup_scope(&self) -> Option<Scope> {
        self.active
            .as_ref()
            .filter(|active| active.started.is_none() && active.new_meshes.is_none())
            .map(|active| active.scope)
    }

    pub fn has_new_snapshot(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.new_meshes.is_some())
    }

    pub fn block_rect(&self) -> Option<Rect> {
        self.active
            .as_ref()
            .map(|active| active.rect)
            .or_else(|| self.pending.as_ref().map(|pending| pending.capture.rect))
    }

    /// 标记整张页面在本帧根绘制列表中的起点（要落在页面自己的背景 / 壁纸之前）。
    pub fn mark_ui_start(ctx: &egui::Context) -> UiShapeMark {
        let idx = ctx
            .graphics(|graphics| {
                graphics
                    .get(LayerId::background())
                    .map(|list| list.next_idx())
            })
            .unwrap_or(ShapeIdx(0));
        UiShapeMark(idx)
    }

    /// 把标记之后新增的根层 shapes 存成下一帧的旧页快照（整页：背景 + 内容 + 底栏）。
    pub fn capture_pending_ui(
        &mut self,
        ctx: &egui::Context,
        mark: UiShapeMark,
        replace_in_frame: bool,
    ) {
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        if self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.generation == pending.generation)
        {
            return;
        }
        let mode = if replace_in_frame {
            CaptureMode::Replace
        } else {
            CaptureMode::Keep
        };
        let Some((old_meshes, texture_ids, had_callbacks)) =
            capture_range_as_meshes(ctx, mark, pending.capture.rect, pending.capture.ppp, mode)
        else {
            return;
        };
        // 点击当帧尚未关闭 Frost，回调不能进入 mesh 快照；下一帧 suppress 后再抓，
        // 调用方会绘制可回放的半透明兜底层。没有回调的普通页面仍可当帧完成抓取。
        if !replace_in_frame && had_callbacks {
            ctx.request_repaint();
            return;
        }
        self.snapshot = Some(UiSnapshot {
            generation: pending.generation,
            old_meshes,
            texture_ids,
        });
        ctx.request_repaint();
    }

    /// 预热帧把新页整张（背景 + 内容 + 底栏）固化成 mesh 并从本帧移除；
    /// 后续动画帧只平移两组整页 mesh，不再重排真实 TDLib 页面。
    pub fn capture_new_ui(&mut self, ctx: &egui::Context, mark: UiShapeMark) {
        let Some(active) = self.active.as_ref() else {
            return;
        };
        if active.started.is_some() || active.new_meshes.is_some() {
            return;
        }
        let Some((new_meshes, texture_ids, _)) =
            capture_range_as_meshes(ctx, mark, active.rect, active.ppp, CaptureMode::Remove)
        else {
            return;
        };
        let Some(active) = self.active.as_mut() else {
            return;
        };
        pin_texture_ids(ctx, &texture_ids, &mut active._pinned_textures);
        active.new_meshes = Some(new_meshes);
    }

    /// 推进动画并返回两张页面 UI 快照的水平偏移。
    pub fn offsets(&mut self, ctx: &egui::Context, current_rect: Rect) -> Option<Offsets> {
        let active = self.active.as_mut()?;
        if !capture_matches(ctx, active.viewport, active.ppp)
            || !rects_compatible(active.rect, current_rect)
        {
            self.active = None;
            return None;
        }
        // 窄屏根页与详情页之间有 4pt 底部卡片缝变化，属于正常页面几何切换。
        active.rect = current_rect;
        if active.started.is_some() && active.new_meshes.is_none() {
            // 预热帧没能把新页整张固化成 mesh：不拿实时页面硬凑半透明叠影，
            // 直接结束转场交还实时页面。
            self.active = None;
            return None;
        }
        // 第一帧只负责把新页完整布局 / 纹理上传一次，动画时钟在帧尾才开始；
        // 否则首帧新页初始化（真实 TDLib 消息、媒体、资料）会直接吃掉大半进度，看起来就是
        // “卡一下然后直接跳到终点”。
        let raw = active
            .started
            .map(|started| (started.elapsed().as_secs_f32() / duration()).clamp(0.0, 1.0))
            .unwrap_or(0.0);
        if raw >= 1.0 {
            self.active = None;
            return None;
        }
        Some(motion_offsets(
            active.direction,
            raw,
            active.rect.width().max(1.0),
        ))
    }

    /// 回放两张页面 UI 快照，按遮挡关系决定先后：
    ///
    /// - 前进：旧 UI 原地静止在下，新 UI 从右滑入盖住它；
    /// - 返回：目标 UI 原地静止在下，旧 UI 向右滑出，露出下面的目标 UI。
    pub fn replay_pages(&self, ctx: &egui::Context, clip: Rect, offsets: Offsets) {
        let Some(active) = self.active.as_ref() else {
            return;
        };
        let new_meshes = active.new_meshes.as_deref().unwrap_or(&[]);
        match active.direction {
            Direction::Forward => {
                replay_meshes(ctx, &active.old_meshes, clip, offsets.old);
                replay_meshes(ctx, new_meshes, clip, offsets.new);
            }
            Direction::Back => {
                replay_meshes(ctx, new_meshes, clip, offsets.new);
                replay_meshes(ctx, &active.old_meshes, clip, offsets.old);
            }
        }
    }

    /// 预热帧用旧页整张盖住刚被移除的新页实时绘制。
    pub fn replay_old(&self, ctx: &egui::Context, clip: Rect, offset: f32) {
        let Some(active) = self.active.as_ref() else {
            return;
        };
        replay_meshes(ctx, &active.old_meshes, clip, offset);
    }

    pub fn suppress_frost(&self, ctx: &egui::Context, suppress: bool) {
        let id = frost_suppressed_id();
        if suppress {
            ctx.data_mut(|data| data.insert_temp(id, true));
        } else {
            ctx.data_mut(|data| data.remove::<bool>(id));
        }
    }

    pub fn frost_suppressed(ctx: &egui::Context) -> bool {
        ctx.data(|data| {
            data.get_temp::<bool>(frost_suppressed_id())
                .unwrap_or(false)
        })
    }

    pub fn clear(&mut self) {
        self.pending = None;
        self.active = None;
        self.snapshot = None;
        self.applying_action = false;
        self.generation = self.generation.wrapping_add(1);
    }

    /// 活动帧真正画完后才启动动画时钟；首帧新页初始化耗时不计入位移进度。
    pub fn finish_frame(&mut self, now: Instant) {
        if let Some(active) = self.active.as_mut() {
            active.started.get_or_insert(now);
        }
    }

    /// 记住本帧内容区几何；动作在绘制途中触发时沿用上一帧的稳定矩形。
    pub fn remember_geometry(
        &mut self,
        ctx: &egui::Context,
        content_rect: Rect,
        right_rect: Rect,
        narrow: bool,
    ) {
        self.last_ctx = Some(ctx.clone());
        self.content_rect = content_rect;
        self.right_rect = right_rect;
        self.narrow = narrow;
    }

    /// 用最近一帧的内容几何发起转场；旧 UI 快照在等待帧结束时同步抓取。
    pub fn begin_last(
        &mut self,
        direction: Direction,
        scope: Scope,
        action: impl FnOnce(&mut crate::app::App) + Send + 'static,
    ) -> Result<(), Box<dyn FnOnce(&mut crate::app::App) + Send>> {
        let action: Box<dyn FnOnce(&mut crate::app::App) + Send> = Box::new(action);
        let Some(ctx) = self.last_ctx.clone() else {
            return Err(action);
        };
        let rect = match scope {
            Scope::Content => self.content_rect,
            Scope::RightPane => self.right_rect,
        };
        let size = ctx.viewport_rect().size();
        if rect.width() < 2.0 || rect.height() < 2.0 || self.is_busy() {
            return Err(action);
        }
        self.generation = self.generation.wrapping_add(1);
        let pending = Pending {
            direction,
            scope,
            capture: Capture {
                rect,
                ppp: ctx.pixels_per_point(),
                viewport: (size.x, size.y),
            },
            started: Instant::now(),
            generation: self.generation,
            action: Some(action),
        };
        self.pending = Some(pending);
        ctx.request_repaint();
        Ok(())
    }

    pub fn resolve_scope(&self, requested: Scope) -> Scope {
        if self.narrow {
            Scope::Content
        } else {
            requested
        }
    }

    pub fn is_narrow(&self) -> bool {
        self.narrow
    }

    pub fn context(&self) -> Option<egui::Context> {
        self.last_ctx.clone()
    }

    /// 抓帧就绪 / 超时后取出待提交动作，并建立旧 UI shapes 的活动状态。
    pub fn take_ready_action(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<(
        Direction,
        Scope,
        Box<dyn FnOnce(&mut crate::app::App) + Send>,
    )> {
        let pending = self.pending.as_ref()?;
        let ready = self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.generation == pending.generation);
        if !ready && pending.started.elapsed() < PENDING_TIMEOUT {
            ctx.request_repaint();
            return None;
        }
        let pending = self.pending.take()?;
        let action = pending.action?;
        if ready {
            let snapshot = self.snapshot.take()?;
            let mut pinned_textures = Vec::new();
            pin_texture_ids(ctx, &snapshot.texture_ids, &mut pinned_textures);
            self.active = Some(Active {
                direction: pending.direction,
                scope: pending.scope,
                rect: pending.capture.rect,
                viewport: pending.capture.viewport,
                ppp: pending.capture.ppp,
                started: None,
                old_meshes: snapshot.old_meshes,
                new_meshes: None,
                _pinned_textures: pinned_textures,
            });
        } else {
            self.snapshot = None;
        }
        Some((pending.direction, pending.scope, action))
    }
}

fn frost_suppressed_id() -> egui::Id {
    egui::Id::unique("tdeeeg_page_transition_suppress_frost")
}

fn capture_shape(clipped: &ClippedShape, scope: Rect) -> Option<ClippedShape> {
    if matches!(
        &clipped.shape,
        Shape::Noop | Shape::Callback(_) | Shape::Clear(_)
    ) {
        return None;
    }
    let bounds = clipped
        .shape
        .visual_bounding_rect()
        .intersect(clipped.clip_rect)
        .intersect(scope);
    bounds.is_positive().then(|| clipped.clone())
}

fn collect_texture_ids(shape: &Shape, out: &mut Vec<TextureId>) {
    match shape {
        Shape::Vec(shapes) => {
            for shape in shapes {
                collect_texture_ids(shape, out);
            }
        }
        Shape::Mesh(_) | Shape::Rect(_) => {
            let id = shape.texture_id();
            if id != TextureId::default() && !out.contains(&id) {
                out.push(id);
            }
        }
        _ => {}
    }
}

fn tessellate_old_meshes(
    ctx: &egui::Context,
    shapes: Vec<ClippedShape>,
    pixels_per_point: f32,
) -> Vec<OldMesh> {
    let mut groups: Vec<(Rect, Mesh)> = Vec::new();
    for primitive in ctx.tessellate(shapes, pixels_per_point) {
        let Primitive::Mesh(mut mesh) = primitive.primitive else {
            continue;
        };
        if mesh.vertices.is_empty() || mesh.indices.is_empty() {
            continue;
        }
        if let Some((_, last)) = groups.last_mut().filter(|(clip, last)| {
            *clip == primitive.clip_rect && last.texture_id == mesh.texture_id
        }) {
            let base = last.vertices.len() as u32;
            last.vertices.append(&mut mesh.vertices);
            last.indices
                .extend(mesh.indices.into_iter().map(|index| index + base));
        } else {
            groups.push((primitive.clip_rect, mesh));
        }
    }
    groups
        .into_iter()
        .map(|(clip, mesh)| OldMesh {
            clip,
            mesh: Arc::new(mesh),
        })
        .collect()
}

fn capture_range_as_meshes(
    ctx: &egui::Context,
    mark: UiShapeMark,
    scope: Rect,
    pixels_per_point: f32,
    mode: CaptureMode,
) -> Option<(Vec<OldMesh>, Vec<TextureId>, bool)> {
    let (shapes, texture_ids, start, end, had_callbacks) = ctx.graphics(|graphics| {
        let list = graphics.get(LayerId::background())?;
        let end = list.next_idx().0;
        let start = mark.0 .0.min(end);
        let mut shapes = Vec::new();
        let mut texture_ids = Vec::new();
        let mut had_callbacks = false;
        for clipped in list.all_entries().skip(start) {
            if matches!(&clipped.shape, Shape::Callback(_))
                && clipped
                    .shape
                    .visual_bounding_rect()
                    .intersect(clipped.clip_rect)
                    .intersect(scope)
                    .is_positive()
            {
                had_callbacks = true;
                continue;
            }
            let Some(shape) = capture_shape(clipped, scope) else {
                continue;
            };
            collect_texture_ids(&shape.shape, &mut texture_ids);
            shapes.push(shape);
        }
        Some((shapes, texture_ids, start, end, had_callbacks))
    })?;
    if mode == CaptureMode::Keep && had_callbacks {
        return Some((Vec::new(), texture_ids, true));
    }
    let meshes = tessellate_old_meshes(ctx, shapes, pixels_per_point);
    if mode == CaptureMode::Keep {
        return Some((meshes, texture_ids, had_callbacks));
    }
    ctx.graphics_mut(|graphics| {
        let list = graphics.entry(LayerId::background());
        let original_len = end.saturating_sub(start);
        if mode == CaptureMode::Replace {
            // 本帧已经对这段 UI 做过一次三角化；把根层原始 shapes 替换成这批 mesh，
            // 避免 eframe 帧尾再完整三角化同一页，消除抓帧帧上的一次性顿挫。
            for (index, mesh) in meshes.iter().take(original_len).enumerate() {
                list.mutate_shape(ShapeIdx(start + index), |clipped| {
                    *clipped = ClippedShape::new(mesh.clip, Shape::Mesh(Arc::clone(&mesh.mesh)));
                });
            }
        }
        let reset_start = if mode == CaptureMode::Replace {
            meshes.len().min(original_len)
        } else {
            0
        };
        for index in reset_start..original_len {
            list.reset_shape(ShapeIdx(start + index));
        }
        if mode == CaptureMode::Replace {
            for mesh in meshes.iter().skip(original_len) {
                list.add(mesh.clip, Shape::Mesh(Arc::clone(&mesh.mesh)));
            }
        }
    });
    Some((meshes, texture_ids, had_callbacks))
}

fn pin_texture_ids(
    ctx: &egui::Context,
    texture_ids: &[TextureId],
    pinned: &mut Vec<TextureHandle>,
) {
    let manager = ctx.tex_manager();
    let mut retained = Vec::new();
    {
        let mut textures = manager.write();
        for id in texture_ids {
            if textures.meta(*id).is_some() {
                textures.retain(*id);
                retained.push(*id);
            }
        }
    }
    pinned.extend(
        retained
            .into_iter()
            .map(|id| TextureHandle::new(manager.clone(), id)),
    );
}

fn replay_meshes(ctx: &egui::Context, meshes: &[OldMesh], clip: Rect, offset: f32) {
    let clip = clip.intersect(ctx.content_rect());
    if !clip.is_positive() {
        return;
    }
    let transform = transform_translation(offset);
    let mut replay = Vec::with_capacity(meshes.len());
    for mesh in meshes {
        let world_clip = transform.mul_rect(mesh.clip).intersect(clip);
        if world_clip.is_positive() {
            replay.push((world_clip, Arc::clone(&mesh.mesh)));
        }
    }
    ctx.graphics_mut(|graphics| {
        let list = graphics.entry(LayerId::background());
        for (clip, mesh) in replay {
            let idx = list.add(clip, Shape::Mesh(mesh));
            list.mutate_shape(idx, |clipped| {
                clipped.transform_after_tessellation = transform;
            });
        }
    });
}

fn capture_matches(ctx: &egui::Context, viewport: (f32, f32), ppp: f32) -> bool {
    let size = ctx.viewport_rect().size();
    (size.x - viewport.0).abs() <= 0.5
        && (size.y - viewport.1).abs() <= 0.5
        && (ctx.pixels_per_point() - ppp).abs() <= 0.01
}

fn rects_compatible(a: Rect, b: Rect) -> bool {
    (a.min.x - b.min.x).abs() <= 0.75
        && (a.min.y - b.min.y).abs() <= 0.75
        && (a.width() - b.width()).abs() <= 0.75
        && (a.height() - b.height()).abs() <= 8.0
}

fn duration() -> f32 {
    if cfg!(target_os = "android") {
        ANDROID_DURATION
    } else {
        DESKTOP_DURATION
    }
}

/// 整页滑动曲线：快速起步、长尾减速。官方录屏逐帧估算新页头位移
/// 56 → 20 → 0（1280 宽、约 42ms 一帧），标准缓入缓出明显偏慢，这里取减速曲线。
fn ease_slide(raw_progress: f32) -> f32 {
    crate::ui::components::search_bar::cubic_bezier(
        0.05,
        1.0,
        0.1,
        1.0,
        raw_progress.clamp(0.0, 1.0),
    )
}

/// 两张页面 UI 快照的横向偏移（逻辑点，正方向为右）。
///
/// 前进：旧页原地不动（0），新页从 `+distance` 滑到 0；
/// 返回：目标页原地不动（0），旧页从 0 滑到 `+distance`。两层都不做透明度混合。
fn motion_offsets(direction: Direction, raw_progress: f32, distance: f32) -> Offsets {
    let t = ease_slide(raw_progress);
    let distance = distance.max(1.0);
    match direction {
        Direction::Forward => Offsets {
            old: 0.0,
            new: (1.0 - t) * distance,
        },
        Direction::Back => Offsets {
            old: t * distance,
            new: 0.0,
        },
    }
}

fn transform_translation(x: f32) -> egui::emath::TSTransform {
    egui::emath::TSTransform::from_translation(egui::vec2(x, 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entering_page_slides_in_while_old_page_stays_put() {
        for raw in [0.25, 0.5, 0.75, 0.95] {
            let forward = motion_offsets(Direction::Forward, raw, 100.0);
            assert_eq!(forward.old, 0.0);
            assert!(forward.new > 0.0 && forward.new <= 100.0);

            let back = motion_offsets(Direction::Back, raw, 100.0);
            assert_eq!(back.new, 0.0);
            assert!(back.old > 0.0 && back.old <= 100.0);
        }
    }

    #[test]
    fn slide_moves_monotonically_and_decelerates() {
        let mut previous = f32::INFINITY;
        for step in 0..=20 {
            let forward = motion_offsets(Direction::Forward, step as f32 / 20.0, 320.0);
            assert!(forward.new <= previous + 0.001);
            previous = forward.new;
        }
        // 减速：前半程走完的距离明显多于后半程，不能是匀速或先慢后快。
        let half = motion_offsets(Direction::Forward, 0.5, 320.0).new;
        assert!(half < 160.0 * 0.5, "half={half}");
        let quarter = motion_offsets(Direction::Forward, 0.25, 320.0).new;
        assert!(half < quarter, "half={half} quarter={quarter}");
    }

    #[test]
    fn motion_endpoints_land_exactly_on_screen() {
        let start = motion_offsets(Direction::Forward, 0.0, 320.0);
        assert_eq!(start.old, 0.0);
        assert_eq!(start.new, 320.0);
        let end = motion_offsets(Direction::Forward, 1.0, 320.0);
        assert_eq!(end.old, 0.0);
        assert_eq!(end.new, 0.0);
        let back_start = motion_offsets(Direction::Back, 0.0, 320.0);
        assert_eq!(back_start.old, 0.0);
        assert_eq!(back_start.new, 0.0);
        let back_end = motion_offsets(Direction::Back, 1.0, 320.0);
        assert_eq!(back_end.old, 320.0);
        assert_eq!(back_end.new, 0.0);
    }

    #[test]
    fn click_frame_callback_defers_snapshot_without_tessellating() {
        let ctx = egui::Context::default();
        let scope = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(120.0, 80.0));
        let raw = egui::RawInput {
            screen_rect: Some(scope),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw, |ui| {
            let mark = PageTransition::mark_ui_start(&ctx);
            ui.painter().add(Shape::Callback(egui::PaintCallback {
                rect: scope,
                callback: std::sync::Arc::new(egui_glow::CallbackFn::new(|_, _| {})),
            }));
            let (meshes, _, had_callbacks) =
                capture_range_as_meshes(&ctx, mark, scope, 1.0, CaptureMode::Keep).unwrap();
            assert!(had_callbacks);
            assert!(meshes.is_empty());
        });
        output.textures_delta.clear();
    }

    #[test]
    fn capture_skips_callbacks_and_outside_shapes() {
        let scope = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
        let callback = ClippedShape::new(
            scope,
            Shape::Callback(egui::PaintCallback {
                rect: scope,
                callback: std::sync::Arc::new(egui_glow::CallbackFn::new(|_, _| {})),
            }),
        );
        assert!(capture_shape(&callback, scope).is_none());

        let outside = ClippedShape::new(
            Rect::from_min_size(egui::pos2(200.0, 0.0), egui::vec2(20.0, 20.0)),
            Shape::rect_filled(
                Rect::from_min_size(egui::pos2(200.0, 0.0), egui::vec2(20.0, 20.0)),
                0.0,
                egui::Color32::RED,
            ),
        );
        assert!(capture_shape(&outside, scope).is_none());

        let inside = ClippedShape::new(
            scope,
            Shape::rect_filled(
                Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(20.0, 20.0)),
                0.0,
                egui::Color32::RED,
            ),
        );
        assert!(capture_shape(&inside, scope).is_some());
    }

    #[test]
    fn resize_or_dpi_change_invalidates_capture() {
        let ctx = egui::Context::default();
        let raw_input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw_input, |_| {});
        output.textures_delta.clear();
        let viewport = ctx.viewport_rect().size();
        let ppp = ctx.pixels_per_point();
        assert!(capture_matches(&ctx, (viewport.x, viewport.y), ppp));
        assert!(!capture_matches(&ctx, (viewport.x + 2.0, viewport.y), ppp));
        assert!(!capture_matches(&ctx, (viewport.x, viewport.y), ppp + 0.25));
    }

    fn colored_meshes(ctx: &egui::Context, rect: Rect, color: egui::Color32) -> Vec<OldMesh> {
        tessellate_old_meshes(
            ctx,
            vec![ClippedShape::new(
                rect,
                Shape::rect_filled(rect, 0.0, color),
            )],
            1.0,
        )
    }

    fn mesh_colors(ctx: &egui::Context) -> Vec<egui::Color32> {
        ctx.graphics(|graphics| {
            graphics
                .get(LayerId::background())
                .map(|list| {
                    list.all_entries()
                        .filter_map(|clipped| match &clipped.shape {
                            Shape::Mesh(mesh) => mesh.vertices.first().map(|v| v.color),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default()
        })
    }

    #[test]
    fn snapshot_mark_after_background_excludes_page_background() {
        let ctx = egui::Context::default();
        let scope = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(120.0, 80.0));
        let raw = egui::RawInput {
            screen_rect: Some(scope),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw, |ui| {
            // 背景先画；标记落在其后，转场只抓上层 UI。
            ui.painter().rect_filled(scope, 0.0, egui::Color32::RED);
            let mark = PageTransition::mark_ui_start(&ctx);
            ui.painter().rect_filled(
                Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(40.0, 20.0)),
                0.0,
                egui::Color32::BLUE,
            );
            let (meshes, _, had_callbacks) =
                capture_range_as_meshes(&ctx, mark, scope, 1.0, CaptureMode::Keep).unwrap();
            assert!(!had_callbacks);
            let colors: Vec<_> = meshes
                .iter()
                .flat_map(|mesh| mesh.mesh.vertices.iter().map(|v| v.color))
                .collect();
            assert!(
                !colors.contains(&egui::Color32::RED),
                "background moved: {colors:?}"
            );
            assert!(
                colors.contains(&egui::Color32::BLUE),
                "content missing: {colors:?}"
            );
        });
        output.textures_delta.clear();
    }

    #[test]
    fn whole_pages_replay_in_occlusion_order() {
        let ctx = egui::Context::default();
        let scope = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(120.0, 80.0));
        let raw = egui::RawInput {
            screen_rect: Some(scope),
            ..Default::default()
        };
        let viewport = ctx.viewport_rect().size();
        let mut output = ctx.run_ui(raw, |ui| {
            let old = colored_meshes(&ctx, scope, egui::Color32::RED);
            let new = colored_meshes(&ctx, scope, egui::Color32::BLUE);
            let mut transition = PageTransition::default();
            transition.active = Some(Active {
                direction: Direction::Forward,
                scope: Scope::Content,
                rect: scope,
                viewport: (viewport.x, viewport.y),
                ppp: ctx.pixels_per_point(),
                started: Some(Instant::now()),
                old_meshes: old,
                new_meshes: Some(new),
                _pinned_textures: Vec::new(),
            });
            let offsets = Offsets {
                old: 0.0,
                new: 40.0,
            };
            transition.replay_pages(&ctx, scope, offsets);
            // 前进：旧页在下先画，新页从右滑入盖住它。
            assert_eq!(
                mesh_colors(&ctx),
                vec![egui::Color32::RED, egui::Color32::BLUE]
            );

            let colors_before = mesh_colors(&ctx).len();
            if let Some(active) = transition.active.as_mut() {
                active.direction = Direction::Back;
            }
            let offsets = Offsets {
                old: 40.0,
                new: 0.0,
            };
            transition.replay_pages(&ctx, scope, offsets);
            // 返回：目标页在下先画，旧页整张向右滑出。
            assert_eq!(
                &mesh_colors(&ctx)[colors_before..],
                &[egui::Color32::BLUE, egui::Color32::RED]
            );
            ui.painter()
                .rect_filled(scope, 0.0, egui::Color32::TRANSPARENT);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn missing_warmup_snapshot_ends_instead_of_showing_live_page() {
        let ctx = egui::Context::default();
        let mut transition = PageTransition::default();
        let viewport = ctx.viewport_rect().size();
        let scope = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 200.0));
        transition.active = Some(Active {
            direction: Direction::Forward,
            scope: Scope::Content,
            rect: scope,
            viewport: (viewport.x, viewport.y),
            ppp: ctx.pixels_per_point(),
            started: Some(Instant::now()),
            old_meshes: Vec::new(),
            new_meshes: None,
            _pinned_textures: Vec::new(),
        });
        assert!(transition.offsets(&ctx, scope).is_none());
        assert!(!transition.is_animating());
    }

    #[test]
    fn bottom_card_gap_change_keeps_animation() {
        let ctx = egui::Context::default();
        let mut transition = PageTransition::default();
        let viewport = ctx.viewport_rect().size();
        transition.active = Some(Active {
            direction: Direction::Forward,
            scope: Scope::Content,
            rect: Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 200.0)),
            viewport: (viewport.x, viewport.y),
            ppp: ctx.pixels_per_point(),
            started: Some(Instant::now() - Duration::from_millis(140)),
            old_meshes: Vec::new(),
            new_meshes: Some(Vec::new()),
            _pinned_textures: Vec::new(),
        });
        let detail_rect = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 204.0));
        assert!(transition.offsets(&ctx, detail_rect).is_some());

        let resized_rect = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(160.0, 204.0));
        assert!(transition.offsets(&ctx, resized_rect).is_none());
    }
}
