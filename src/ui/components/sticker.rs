//! TGS / Lottie 贴纸渲染：lottie-player（tlottie 纯 Rust 光栅化）→ egui 纹理。
//!
//! 按 egui 主线程单线程使用：`AnimCache` / `Player` 都不跨线程；这里在显示帧变化时
//! 才重新渲染并上传纹理，缓存命中时零渲染。分辨率按控件逻辑尺寸 × DPI 自动吸附，
//! 并受 512px 上限约束（`GlobalLimits`）。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions, Ui};

use lottie_player::{AnimCache, GlobalLimits, Player, Tick};

use crate::theme;

/// 帧缓存预算：512x512 × 4B ≈ 1MiB/帧，64MiB 够兜住十几张贴纸的热帧。
const FRAME_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// 每帧最多解析的动画源数量。解析 = gunzip + Lottie JSON + tlottie Composition，
/// 单张就要几毫秒到几十毫秒；打开贴纸面板时十几个格子同时首次出现，不设上限
/// 就是一帧一个长卡顿。超出的格子先画骨架，下一帧接着解析。
const MAX_PARSES_PER_FRAME: usize = 2;
/// 每帧最多光栅化 + 上传的贴纸帧数量。可见格子多时按帧轮流渲染，只降刷新率，
/// 不阻塞 UI 线程。
const MAX_RENDERS_PER_FRAME: usize = 10;
/// 静态图片每帧最多解码数量（WebP 首帧要整图解码，不能一帧解十几张）。
const MAX_IMAGE_DECODES_PER_FRAME: usize = 2;
/// 动画 WebP 每帧最多解 + 上传的帧数。一帧 = 一次整帧解码（512² 几毫秒）
/// + 一次 1MiB 纹理上传，比 TGS 单帧光栅贵；4 张能让消息单张贴纸和小面板连贯，
/// 又不会一帧解十几张把滚动挤掉（滚动途中走 paint_cached，本来就不推进动画）。
const MAX_ANIM_FRAMES_PER_FRAME: usize = 4;
/// 动画 WebP 缓存上限（张）。每张常驻一块解码画布 + 一张纹理（512²×4B 各约 1MiB），
/// 24 张约 48MiB；比 MAX_VIEWS（64）小是因为单张占用大，而一屏可见格也就二十几个。
const MAX_WEBP_ANIMS: usize = 24;
/// 动画 WebP 缓存字节预算：按「解码画布 + 帧纹理」估算，和条数上限一起兜住内存，
/// 防止滚完一整个贴纸目录把内存吃满。
const WEBP_ANIM_CACHE_BYTES: usize = 48 * 1024 * 1024;
/// 动画 WebP 帧延迟下限（毫秒）。文件里写 0 或极小时，按时钟推进会让每一帧都去抢
/// 帧预算（4 张/帧），播放速度直接翻倍；按 10ms 兜底（Telegram 贴纸多为 40~70ms/帧）。
const WEBP_MIN_FRAME_MS: u64 = 10;
/// 贴纸视图上限（Player + 纹理）：整目录滚过一遍后按「最久没进入视口」淘汰。
const MAX_VIEWS: usize = 64;
/// 贴纸视图空闲卸载时长（秒）：离开视口超过这么久就丢掉 Player + 纹理
/// （离屏本来就不推进、不光栅化，留着只占内存；再次可见按需重建）。
const VIEW_IDLE_SECS: f64 = 8.0;
/// 空闲清扫间隔（帧）：视图表只有几十项，但不必每帧全表扫。
const VIEW_SWEEP_FRAMES: u64 = 120;

/// 本帧资源预算的种类。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Budget {
    Parse,
    Render,
    Image,
    /// 动画 WebP 的「解一帧 + 上传一张纹理」，单独一档：静态首帧是整图解码，
    /// 和按时间戳推进的动画帧共用一档会互相饿死。
    Anim,
}

#[derive(Default)]
struct FrameBudget {
    frame: u64,
    parsed: usize,
    rendered: usize,
    images: usize,
    /// 本帧已解 + 上传的动画 WebP 帧数。
    anims: usize,
    /// 本帧可见且正在播放的贴纸数（App 据此决定是否保持高帧率）。
    playing: usize,
    /// 上一帧的 `playing`：同屏十几张 CPU 光栅时按 20/30fps 也就够了。
    last_playing: usize,
    /// 本帧可见贴纸请求的下一帧间隔（None = 本帧没有贴纸在播）。
    interval_ms: Option<u64>,
    /// `TD_STICKER_STATS=1` 时的累计统计（只用于性能验收，不参与逻辑）。
    stats_seconds: f64,
    stats_frames: u64,
    stats_rendered: u64,
    stats_parsed: u64,
}

thread_local! {
    /// 本帧已经用掉的预算 + 正在播放的贴纸数。所有 StickerRuntime 共享同一份：
    /// 它们都在同一个 UI 线程、同一帧里绘制，预算要合起来算。
    static FRAME_BUDGET: std::cell::RefCell<FrameBudget> = std::cell::RefCell::new(FrameBudget {
        frame: 0,
        parsed: 0,
        rendered: 0,
        images: 0,
        anims: 0,
        playing: 0,
        last_playing: 0,
        interval_ms: None,
        stats_seconds: 0.0,
        stats_frames: 0,
        stats_rendered: 0,
        stats_parsed: 0,
    });
}

fn with_budget<R>(ctx: &egui::Context, f: impl FnOnce(&mut FrameBudget) -> R) -> R {
    FRAME_BUDGET.with(|cell| {
        let mut budget = cell.borrow_mut();
        let frame = ctx.cumulative_frame_nr();
        if budget.frame != frame {
            if std::env::var_os("TD_STICKER_STATS").is_some() {
                budget.stats_frames += 1;
                budget.stats_rendered += budget.rendered as u64;
                budget.stats_parsed += budget.parsed as u64;
                let now = ctx.input(|input| input.time);
                if now - budget.stats_seconds >= 1.0 {
                    budget.stats_seconds = now;
                    eprintln!(
                        "[sticker-stats] fps={} rendered/s={} parsed/s={} playing={}",
                        budget.stats_frames,
                        budget.stats_rendered,
                        budget.stats_parsed,
                        budget.playing
                    );
                    budget.stats_frames = 0;
                    budget.stats_rendered = 0;
                    budget.stats_parsed = 0;
                }
            }
            budget.frame = frame;
            budget.parsed = 0;
            budget.rendered = 0;
            budget.images = 0;
            budget.anims = 0;
            budget.last_playing = budget.playing;
            budget.playing = 0;
            budget.interval_ms = None;
        }
        f(&mut budget)
    })
}

/// 申请一帧内的预算；超预算返回 false（调用方保留旧纹理 / 画骨架）。
fn reserve(ctx: &egui::Context, kind: Budget) -> bool {
    with_budget(ctx, |budget| {
        let (used, max) = match kind {
            Budget::Parse => (&mut budget.parsed, MAX_PARSES_PER_FRAME),
            Budget::Render => (&mut budget.rendered, MAX_RENDERS_PER_FRAME),
            Budget::Image => (&mut budget.images, MAX_IMAGE_DECODES_PER_FRAME),
            Budget::Anim => (&mut budget.anims, MAX_ANIM_FRAMES_PER_FRAME),
        };
        if *used >= max {
            return false;
        }
        *used += 1;
        true
    })
}

/// 贴纸格 / 表情面板的帧率上限（毫秒）：一屏几十张 TGS 时每张都要 CPU 光栅
/// + 上传纹理，统一按 30fps 跑既看不出停顿，也把光栅次数砍掉一半。
const PANEL_INTERVAL_MS: u64 = 33;
/// 单张贴纸的帧率上限：贴纸最高按 60fps 播放，再高没有意义（TGS 源多为 30/60）。
const STICKER_INTERVAL_MS: u64 = 16;

/// 本帧是否在画一批贴纸格（表情面板 / 贴纸抽屉 / 胶囊封面）：一屏几十张，
/// 统一按 30fps；消息里的单张贴纸按 60fps 上限播放。
///
/// 判定用「上一帧可见贴纸数」而不是本帧累加值：同一帧前面几张还算不出总数，
/// 用累加值会让先画的那几张要 60fps、后面的要 30fps，取最小值后又回到 60，
/// 面板整体就压不下来。
fn panel_paced() -> bool {
    FRAME_BUDGET.with(|cell| cell.borrow().last_playing >= 3)
}

fn note_playing(ctx: &egui::Context, interval_ms: u64) {
    with_budget(ctx, |budget| {
        budget.playing = budget.playing.saturating_add(1);
        budget.interval_ms = Some(match budget.interval_ms {
            Some(current) => current.min(interval_ms),
            None => interval_ms,
        });
    });
}

/// 本帧是否真有可见且正在播放的贴纸：主循环据此决定要不要留在动画帧档。
///
/// 没有这一位，主循环只能靠「有没有请求在飞」判断：面板开着、可见贴纸在播时
/// 反而可能落到 100 / 200ms 档，动画一格一格跳。
pub fn wants_animation_frames(ctx: &egui::Context) -> bool {
    animation_frame_interval(ctx).is_some()
}

/// 本帧可见贴纸要求的下一帧间隔（None = 没有可见贴纸在播）。
pub fn animation_frame_interval(ctx: &egui::Context) -> Option<Duration> {
    FRAME_BUDGET.with(|cell| {
        let budget = cell.borrow();
        if budget.frame != ctx.cumulative_frame_nr() {
            return None;
        }
        budget.interval_ms.map(Duration::from_millis)
    })
}

/// 贴纸渲染器池：按文件路径复用 Player + 纹理，切会话回来不重新解析。
pub struct StickerRuntime {
    cache: Arc<Mutex<AnimCache>>,
    views: HashMap<PathBuf, StickerView>,
    /// 播一遍的贴纸 / 插图单独一套 player（循环与播一遍不能共用播放器状态）。
    views_once: HashMap<PathBuf, StickerView>,
    failed: HashSet<PathBuf>,
    /// 上次空闲清扫的帧号（[VIEW_SWEEP_FRAMES] 节流）。
    swept_frame: u64,
}

/// 贴纸动画的生命周期。Telegram 的两种动态贴纸规则不同（见
/// docs/changes/2026-12-11-动态emoji贴纸循环与离屏卸载.md）：
///
/// - TGS：进入视口 / 首次加载只播一遍，播完停在末帧；离开视口再进入时重播；
/// - 动画 WebP / WebM：只要在视口内就无限循环，离开视口暂停（不推进）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StickerLifecycle {
    /// 无限循环（对话框插图 / 设置页装饰图，`asset`）。
    Loop,
    /// 进入视口播一遍、播完停末帧；离开视口再进入从头重播。
    /// 贴纸消息 / 自定义 emoji / 回应动画 / 表情面板的 TGS 格。
    OncePerEnter,
    /// 只播一遍、永不再播（登录页插图，`asset_once`）。
    Once,
    /// 只画当前帧（贴纸包详情网格）：不推进时钟、不要动画帧。
    Static,
}

struct StickerView {
    player: Player,
    texture: Option<TextureHandle>,
    uploaded_res: u32,
    /// 上次真正光栅化 + 上传的帧号（本帧渲染预算的公平轮转用它）。
    rendered_frame: u64,
    /// 上次推进时钟的帧号：同一帧里同一张贴纸可能被画多次（格子 + 胶囊封面），
    /// 每画一次就 advance 一次会让这张贴纸比别的跑得快，所以每帧只推进一次。
    advanced_frame: u64,
    /// 生命周期模式：决定循环 / 播一遍，以及离开视口再进入要不要重播。
    lifecycle: StickerLifecycle,
    /// 上一帧是否可见：false → true 就是「重新进入视口」。
    visible: bool,
    /// 上次可见时的帧号（0 = 还没可见过）。消息列表虚拟化后离屏的行整帧都不会
    /// 绘制，帧号出现缺口同样说明「中间派过帧但这一格不在视口里」。
    seen_frame: u64,
    /// 上次可见的 egui 时间（秒）：空闲卸载用。
    last_visible_at: f64,
    /// 播一遍的生命周期已经在本轮可见期播完（等下一次进入视口再重播）。
    played: bool,
}

impl Default for StickerRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl StickerRuntime {
    pub fn new() -> Self {
        Self {
            cache: Arc::new(Mutex::new(AnimCache::new(
                GlobalLimits {
                    max_fps: 60,
                    max_size: 512,
                },
                FRAME_CACHE_BYTES,
            ))),
            views: HashMap::new(),
            views_once: HashMap::new(),
            failed: HashSet::new(),
            swept_frame: 0,
        }
    }

    /// 画一张贴纸：`logical_px` 是逻辑边长，实际分辨率按 DPI 自动吸附。
    ///
    /// 载入失败（文件缺失 / 解析失败）时显示闪烁骨架，文件解析不再重试。
    /// 循环播放（插图）；贴纸消息用 [Self::ui_enter_once]。
    pub fn ui(&mut self, ui: &mut Ui, path: &Path, logical_px: f32) {
        self.ui_lifecycle(ui, path, logical_px, StickerLifecycle::Loop);
    }

    /// 只播放一遍的插图：播完停在最后一帧，之后永不再播（登录页）。
    pub fn ui_once(&mut self, ui: &mut Ui, path: &Path, logical_px: f32) {
        self.ui_lifecycle(ui, path, logical_px, StickerLifecycle::Once);
    }

    /// 进入视口播一遍、播完停末帧，离开视口再进入从头重播（TGS 贴纸消息）。
    pub fn ui_enter_once(&mut self, ui: &mut Ui, path: &Path, logical_px: f32) {
        self.ui_lifecycle(ui, path, logical_px, StickerLifecycle::OncePerEnter);
    }

    fn ui_lifecycle(
        &mut self,
        ui: &mut Ui,
        path: &Path,
        logical_px: f32,
        lifecycle: StickerLifecycle,
    ) {
        // 先按裁剪区判可见：消息滚出会话、插图滚出对话框后，这一格既不该推进
        // 时钟也不该光栅化。「离出显示范围不绘制」在这一条路径上同样成立。
        let rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(logical_px, logical_px));
        let visible = ui.is_rect_visible(rect);
        // 载入 / 再生 / 可见性门控都在 ensure_texture_gated 里完成：离屏且没加载过
        // 的格子不解析、不光栅化，空闲卸载掉的视图也不会因为「画到但不可见」复活。
        let Some(texture) = self.ensure_texture_gated(ui, path, logical_px, lifecycle, visible)
        else {
            placeholder(ui, logical_px);
            return;
        };
        let (slot, _) =
            ui.allocate_exact_size(egui::vec2(logical_px, logical_px), egui::Sense::hover());
        if !visible {
            return;
        }
        ui.painter().image(
            texture,
            slot,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }

    /// 确保某个贴纸文件的 Player 已建好（paint_at 不走 ui_mode，必须自己懒加载）。
    /// 载入失败记入 failed 并返回 false，后续帧不再重试。
    ///
    /// 解析要花每帧预算：超预算时返回 false（调用方画骨架），下一帧继续；
    /// 否则打开面板时十几个格子会在同一帧里连续解析，直接卡住 UI。
    fn ensure_loaded(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        lifecycle: StickerLifecycle,
    ) -> bool {
        if self.failed.contains(path) {
            return false;
        }
        // 播一遍的贴纸与循环插图各用一个池：播放器状态（循环 / 播完停末帧）不能共用。
        let pooled = lifecycle != StickerLifecycle::Loop;
        let loaded = if pooled {
            self.views_once.contains_key(path)
        } else {
            self.views.contains_key(path)
        };
        if loaded {
            return true;
        }
        if !reserve(ctx, Budget::Parse) {
            return false;
        }
        match self.load(ctx, path, lifecycle) {
            Ok(view) => {
                if pooled {
                    self.views_once.insert(path.to_path_buf(), view);
                } else {
                    self.views.insert(path.to_path_buf(), view);
                }
                true
            }
            Err(err) => {
                eprintln!("[sticker] {} 载入失败: {err}", path.display());
                self.failed.insert(path.to_path_buf());
                false
            }
        }
    }

    /// 这个文件是否已经有 Player（不触发解析）。
    fn is_loaded(&self, path: &Path, lifecycle: StickerLifecycle) -> bool {
        if lifecycle != StickerLifecycle::Loop {
            self.views_once.contains_key(path)
        } else {
            self.views.contains_key(path)
        }
    }

    /// 渲染（或复用缓存的）当前帧纹理。&Ui 版本，供 paint_at 与媒体格渲染器
    /// 复用；载入失败仍返回 None，由调用方画占位。
    /// `visible` = 本帧这个贴纸真的落在可见区域里。离屏（滚出面板 / 滚出会话
    /// 列表 / 被整片遮挡）的格子不推进时钟、不光栅化、不上传纹理，只沿用已有
    /// 的纹理——这就是「离出显示范围不绘制」。
    fn ensure_texture_gated(
        &mut self,
        ui: &Ui,
        path: &Path,
        logical_px: f32,
        lifecycle: StickerLifecycle,
        visible: bool,
    ) -> Option<egui::TextureId> {
        // 周期回收：空闲卸载 + 条数上限（每 VIEW_SWEEP_FRAMES 帧才真正扫表）。
        // 必须排在下面的懒加载之前：否则「刚被卸载 → 同一帧又被这份绘制请求载入」，
        // 空闲卸载永远不生效。
        self.prune_views(ui.ctx());
        // 离屏且没加载过：不解析、不光栅化（空闲卸载后不因「画到但不可见」复活）。
        if !visible && !self.is_loaded(path, lifecycle) {
            return None;
        }
        if !self.ensure_loaded(ui.ctx(), path, lifecycle) {
            return None;
        }
        let frame_nr = ui.ctx().cumulative_frame_nr();
        let now = ui.input(|input| input.time);
        let pooled = lifecycle != StickerLifecycle::Loop;
        let view = if pooled {
            self.views_once.get_mut(path)
        } else {
            self.views.get_mut(path)
        }?;
        // 进入视口 = 上一帧不可见，或者中间派过帧却整帧没画到这一格（虚拟化列表里
        // 离屏的行根本不会调用绘制）。后者和 clip 判定为不可见等价，都要重播。
        let skipped_frames = view.seen_frame != 0 && frame_nr > view.seen_frame.saturating_add(1);
        if visible {
            let entering = !view.visible || skipped_frames;
            if entering && view.lifecycle == StickerLifecycle::OncePerEnter && view.played {
                // 离开过视口并且已经播完：重新进入时从头再播一遍（TGS 贴纸规则）。
                view.player.play_from(0);
                view.played = false;
            }
            view.visible = true;
            view.seen_frame = frame_nr;
            view.last_visible_at = now;
        } else {
            view.visible = false;
        }
        let ppp = ui.ctx().pixels_per_point();
        let px = logical_px.max(16.0).round() as u32;
        view.player.set_display(px, px, ppp);
        // 离屏：不推进时钟。回到可见区时从上次的帧继续，
        // 而不是把离屏这段时间一次性快进掉。
        let dt = if visible
            && lifecycle != StickerLifecycle::Static
            && !animations_paused()
        {
            ui.input(|input| input.stable_dt).clamp(0.0, 0.1)
        } else {
            0.0
        };
        // 同一帧里同一张贴纸可能被画多次（格子 + 胶囊封面 / 同一文件复用），
        // 每画一次就 advance 一次会让这张比别的跑得快——「有的快有的慢」就在这里。
        // 时钟每帧只推进一次，后到的绘制复用已算出的帧。
        let tick = if view.advanced_frame == frame_nr {
            Tick {
                changed: false,
                frame: view.player.frame(),
                finished: false,
                stopped: false,
            }
        } else {
            view.advanced_frame = frame_nr;
            let tick = view.player.advance(Duration::from_secs_f32(dt));
            if view.lifecycle != StickerLifecycle::Loop && tick.finished {
                // 播一遍的生命周期：停在末帧（player 已经自己暂停），等下一次进入视口重播。
                view.played = true;
            }
            tick
        };
        let resolution = view.player.resolution();

        let first_paint = view.texture.is_none() || view.uploaded_res != resolution;
        let wants_frame = tick.changed || first_paint;
        // 需要新帧但本帧渲染预算已用完：保留旧纹理，下一帧再来（只降刷新率）。
        let budget_ok = wants_frame && reserve(ui.ctx(), Budget::Render);
        if visible && wants_frame && budget_ok {
            match view.player.render() {
                Ok(frame) => {
                    let image = ColorImage::from_rgba_premultiplied(
                        [frame.width as usize, frame.height as usize],
                        &frame.to_rgba_premultiplied8(),
                    );
                    if view.texture.is_none() || view.uploaded_res != resolution {
                        // 换分辨率时重建纹理：TextureHandle::set 不保证跨尺寸可用
                        view.texture = Some(ui.ctx().load_texture(
                            format!("sticker:{}", path.display()),
                            image,
                            TextureOptions::LINEAR,
                        ));
                    } else if let Some(texture) = &mut view.texture {
                        texture.set(image, TextureOptions::LINEAR);
                    }
                    view.uploaded_res = resolution;
                    view.rendered_frame = frame_nr;
                }
                Err(err) => eprintln!("[sticker] {} 渲染失败: {err}", path.display()),
            }
        }

        // 贴纸在播时持续要帧：egui 不会自己按动画帧率重绘（播完的 once 插图不必再要帧）。
        // 两处节流：
        // 1. 窗口失焦时不再要帧——动画在后台没人看，继续 60fps 只会把 UI 线程烤满；
        // 2. 小尺寸（名称后的自定义 emoji / 表情状态）按 30fps：TGS 源大多就是 30fps，
        //    20pt 的 emoji 提到 60fps 肉眼无差别，debug 构建下却直接吃满一个核。
        if visible && !animations_paused() && view.player.is_playing() {
            // 一屏几十张（表情面板 / 贴纸抽屉）统一 30fps；单张贴纸最高 60fps。
            let interval = if panel_paced() {
                PANEL_INTERVAL_MS
            } else {
                STICKER_INTERVAL_MS
            };
            note_playing(ui.ctx(), interval);
            if ui.ctx().input(|input| input.focused) {
                ui.ctx()
                    .request_repaint_after(Duration::from_millis(interval));
            }
        }
        view.texture.as_ref().map(|texture| texture.id())
    }

    /// 视图池回收：
    ///
    /// 1. 空闲卸载：离开视口超过 [VIEW_IDLE_SECS] 的 Player + 纹理直接丢掉，再次可见
    ///    时由 [Self::ensure_loaded] 懒加载重建（离屏不推进也不光栅化，留着只占内存）；
    /// 2. 条数上限：整目录滚过一遍后按「最久没进入视口」淘汰。
    fn prune_views(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|input| input.time);
        let frame_nr = ctx.cumulative_frame_nr();
        if frame_nr.saturating_sub(self.swept_frame) >= VIEW_SWEEP_FRAMES {
            self.swept_frame = frame_nr;
            self.views
                .retain(|_, view| now - view.last_visible_at <= VIEW_IDLE_SECS);
            self.views_once
                .retain(|_, view| now - view.last_visible_at <= VIEW_IDLE_SECS);
        }
        for pool in [&mut self.views, &mut self.views_once] {
            while pool.len() > MAX_VIEWS {
                let Some(oldest) = pool
                    .iter()
                    .min_by_key(|(_, view)| view.seen_frame)
                    .map(|(path, _)| path.clone())
                else {
                    break;
                };
                pool.remove(&oldest);
            }
        }
    }

    /// 只画已经缓存好的纹理：不推进时钟、不光栅化、不上传、不要帧。
    ///
    /// 滚动途中用它兜住「已加载的格子」：纹理还在就继续清晰显示，没加载过的
    /// 仍然由调用方画骨架，不会因为滚动把已下载的内容打回模糊占位。
    pub fn paint_cached_at(&self, ui: &Ui, path: &Path, rect: egui::Rect) -> bool {
        let Some(view) = self.views.get(path).or_else(|| self.views_once.get(path)) else {
            return false;
        };
        let Some(texture) = view.texture.as_ref() else {
            return false;
        };
        if !ui.is_rect_visible(rect) {
            return true;
        }
        let side = rect.width().min(rect.height());
        let square = egui::Rect::from_center_size(rect.center(), egui::vec2(side, side));
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        ui.painter()
            .image(texture.id(), square, uv, egui::Color32::WHITE);
        true
    }

    /// 把贴纸画进任意矩形（表情面板媒体格 / 内联 custom emoji 共用）：等比居中。
    pub fn paint_at(&mut self, ui: &Ui, path: &Path, logical_px: f32, rect: egui::Rect) -> bool {
        self.paint_at_lifecycle(
            ui,
            path,
            logical_px,
            rect,
            egui::Color32::WHITE,
            StickerLifecycle::Loop,
        )
    }

    /// 带 tint 的版本：资料页背景平铺用低透明度，alpha 走 tint 的 alpha 通道。
    pub fn paint_at_tinted(
        &mut self,
        ui: &Ui,
        path: &Path,
        logical_px: f32,
        rect: egui::Rect,
        tint: egui::Color32,
    ) -> bool {
        self.paint_at_lifecycle(ui, path, logical_px, rect, tint, StickerLifecycle::Loop)
    }

    /// 生命周期可指定的版本：表情面板 TGS 格 / 自定义 emoji / 回应动画传
    /// [StickerLifecycle::OncePerEnter]（进入视口播一遍、离开再进入重播）。
    pub fn paint_at_lifecycle(
        &mut self,
        ui: &Ui,
        path: &Path,
        logical_px: f32,
        rect: egui::Rect,
        tint: egui::Color32,
        lifecycle: StickerLifecycle,
    ) -> bool {
        // 离屏（滚出面板 / 被裁掉的格子）直接不画、不推进、不光栅化。
        let visible = ui.is_rect_visible(rect);
        let Some(texture) = self.ensure_texture_gated(ui, path, logical_px, lifecycle, visible)
        else {
            return false;
        };
        if !visible {
            return true;
        }
        let side = rect.width().min(rect.height());
        let square = egui::Rect::from_center_size(rect.center(), egui::vec2(side, side));
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        ui.painter().image(texture, square, uv, tint);
        true
    }

    /// 只画第一帧（贴纸包详情网格）：不推进时钟、不要动画帧。
    pub fn paint_static_at(
        &mut self,
        ui: &Ui,
        path: &Path,
        logical_px: f32,
        rect: egui::Rect,
    ) -> bool {
        self.paint_at_lifecycle(
            ui,
            path,
            logical_px,
            rect,
            egui::Color32::WHITE,
            StickerLifecycle::Static,
        )
    }

    fn load(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        lifecycle: StickerLifecycle,
    ) -> Result<StickerView, String> {
        // 发布包不再随附 assets/：工作目录里的同名文件优先（调试时可直接替换素材），
        // 找不到时用编进二进制的同一份 TGS。
        let bytes = match std::fs::read(path) {
            Ok(bytes) => Cow::Owned(bytes),
            Err(_) => Cow::Borrowed(
                embedded_art(path)
                    .ok_or_else(|| format!("{} 既不存在也不在内置资源里", path.display()))?,
            ),
        };
        let source = {
            let mut cache = self
                .cache
                .lock()
                .map_err(|_| "贴纸缓存锁已失效".to_owned())?;
            cache.load(bytes.as_ref()).map_err(|err| err.to_string())?
        };
        let mut player = Player::new(Arc::clone(&self.cache), source);
        // 循环插图一直播；播一遍的生命周期（登录页插图 / TGS 贴纸）关循环，停在末帧；
        // Static（贴纸包详情网格）停在第一帧，绝不申请动画帧。
        player.set_looping(lifecycle == StickerLifecycle::Loop);
        if lifecycle == StickerLifecycle::Static {
            player.pause();
            player.seek(0);
        } else {
            // 默认是暂停态：贴纸消息进来就自动播放，和 Telegram 一致
            player.play();
        }
        let now = ctx.input(|input| input.time);
        Ok(StickerView {
            player,
            texture: None,
            uploaded_res: 0,
            rendered_frame: 0,
            advanced_frame: u64::MAX,
            lifecycle,
            visible: false,
            seen_frame: 0,
            last_visible_at: now,
            played: false,
        })
    }
}

/// 轮廓源按 TDLib 文件 id 缓存；空字符串表示 TDLib 没有该贴纸的轮廓。
#[derive(Default)]
struct PlaceholderCache {
    paths: HashMap<i32, String>,
    requested: HashSet<i32>,
    pending: Vec<i32>,
    textures: HashMap<(i32, u32), TextureHandle>,
}

thread_local! {
    static PLACEHOLDERS: std::cell::RefCell<PlaceholderCache> = std::cell::RefCell::default();
}

pub fn register_outline(file_id: i32, svg_path: String) {
    PLACEHOLDERS.with(|cell| {
        let mut cache = cell.borrow_mut();
        if cache.paths.len() >= 2048 {
            cache.paths.clear();
            cache.requested.clear();
            cache.textures.clear();
        }
        cache.textures.retain(|(id, _), _| *id != file_id);
        cache.requested.insert(file_id);
        cache.paths.insert(file_id, svg_path);
    });
}

pub fn take_missing_outlines() -> Vec<i32> {
    PLACEHOLDERS.with(|cell| std::mem::take(&mut cell.borrow_mut().pending))
}

/// File ids belong to one TDLib client/account; discard them on runtime reset.
pub fn clear_outlines() {
    PLACEHOLDERS.with(|cell| *cell.borrow_mut() = PlaceholderCache::default());
}

/// 真实媒体未出首帧或无法解码时，优先闪烁轮廓，否则显示等边骨架。
pub fn paint_placeholder(ui: &Ui, rect: egui::Rect, sticker_file_id: Option<i32>) {
    if !ui.is_rect_visible(rect) || rect.width().min(rect.height()) <= 0.0 {
        return;
    }
    let side = rect.width().min(rect.height());
    let square = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(side));
    let phase = ui.input(|input| input.time) as f32 * std::f32::consts::TAU / 1.4;
    let tint = theme::text_faint().gamma_multiply(0.18 + 0.14 * (0.5 + 0.5 * phase.sin()));
    let texture = sticker_file_id.filter(|id| *id > 0).and_then(|id| {
        PLACEHOLDERS.with(|cell| {
            let mut cache = cell.borrow_mut();
            if cache.requested.insert(id) {
                cache.pending.push(id);
            }
            let px = (((side * ui.ctx().pixels_per_point()).ceil() as u32 + 31) / 32 * 32).clamp(32, 512);
            let key = (id, px);
            if let Some(texture) = cache.textures.get(&key) {
                return Some(texture.id());
            }
            let path = cache.paths.get(&id)?;
            if path.is_empty() {
                return None;
            }
            let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512"><path fill="#ffffff" d="{}"/></svg>"##, path);
            let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default()).ok()?;
            let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px)?;
            resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(px as f32 / 512.0, px as f32 / 512.0), &mut pixmap.as_mut());
            if !pixmap.data().chunks_exact(4).any(|pixel| pixel[3] != 0) {
                return None;
            }
            let image = ColorImage::from_rgba_premultiplied([px as usize, px as usize], pixmap.data());
            let texture = ui.ctx().load_texture(format!("sticker-outline:{id}:{px}"), image, TextureOptions::LINEAR);
            let texture_id = texture.id();
            if cache.textures.len() >= 256 {
                cache.textures.clear();
            }
            cache.textures.insert(key, texture);
            Some(texture_id)
        })
    });
    if let Some(texture) = texture {
        ui.painter().image(
            texture,
            square,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            tint,
        );
    } else {
        ui.painter()
            .rect_filled(square, egui::CornerRadius::same(8), tint);
    }
    ui.ctx().request_repaint_after(Duration::from_millis(40));
}

fn placeholder(ui: &mut Ui, logical_px: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(logical_px), egui::Sense::hover());
    paint_placeholder(ui, rect, None);
}

/// 内置 TGS 插图清单（资源随包放在 assets/，运行时由 src/assets.rs 读取）。
///
/// key 必须和调用方传的字符串完全一致（统一用 `/` 分隔）；新增插图先拷到
/// assets/animations/ 再在这里登记，否则会静默退回图标兜底。
fn art_list() -> [(&'static str, &'static [u8]); 14] {
    [
        (
            "assets/animations/AuthorizationStateWaitCode.tgs",
            crate::assets::bytes("assets/animations/AuthorizationStateWaitCode.tgs"),
        ),
        (
            "assets/animations/AuthorizationStateWaitEmailCode.tgs",
            crate::assets::bytes("assets/animations/AuthorizationStateWaitEmailCode.tgs"),
        ),
        (
            "assets/animations/AuthorizationStateWaitPassword.tgs",
            crate::assets::bytes("assets/animations/AuthorizationStateWaitPassword.tgs"),
        ),
        (
            "assets/animations/AuthorizationStateWaitRegistration.tgs",
            crate::assets::bytes("assets/animations/AuthorizationStateWaitRegistration.tgs"),
        ),
        (
            "assets/animations/AuthorizationStateWaitEmailAddress.tgs",
            crate::assets::bytes("assets/animations/AuthorizationStateWaitEmailAddress.tgs"),
        ),
        (
            "assets/animations/ChangeNumber.tgs",
            crate::assets::bytes("assets/animations/ChangeNumber.tgs"),
        ),
        (
            "assets/animations/BusinessLocation.tgs",
            crate::assets::bytes("assets/animations/BusinessLocation.tgs"),
        ),
        (
            "assets/animations/BusinessBots.tgs",
            crate::assets::bytes("assets/animations/BusinessBots.tgs"),
        ),
        // 设置页两步验证（步骤插图）
        (
            "assets/animations/TwoFactorSetupIntro.tgs",
            crate::assets::bytes("assets/animations/TwoFactorSetupIntro.tgs"),
        ),
        (
            "assets/animations/TwoFactorSetupHint.tgs",
            crate::assets::bytes("assets/animations/TwoFactorSetupHint.tgs"),
        ),
        (
            "assets/animations/TwoFactorSetupMail.tgs",
            crate::assets::bytes("assets/animations/TwoFactorSetupMail.tgs"),
        ),
        (
            "assets/animations/TwoFactorSetupCode.tgs",
            crate::assets::bytes("assets/animations/TwoFactorSetupCode.tgs"),
        ),
        // 设置页自动删除消息（横幅动画）
        (
            "assets/animations/AutoDelete.tgs",
            crate::assets::bytes("assets/animations/AutoDelete.tgs"),
        ),
        // 资料页「禁用 / 允许分享」确认弹窗（横幅动画）
        (
            "assets/animations/DisableSharing.tgs",
            crate::assets::bytes("assets/animations/DisableSharing.tgs"),
        ),
    ]
}

/// 按相对路径找内置 TGS；Windows 上传进来的 `\` 也归一化成 `/`。
fn embedded_art(path: &Path) -> Option<&'static [u8]> {
    let key = path.to_string_lossy().replace('\\', "/");
    let list = art_list();
    list.iter()
        .find(|(name, _)| *name == key)
        .map(|(_, bytes)| *bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 内置插图必须真的编进二进制：发布包不带 assets/ 目录，缺一张就只剩图标兜底。
    #[test]
    fn embedded_art_has_real_tgs_payloads() {
        assert_eq!(
            art_list().len(),
            14,
            "内置 TGS 数量变了，同步检查调用方路径"
        );
        for (name, bytes) in art_list() {
            assert!(bytes.len() > 100, "{name} 太小，可能不是真实素材");
            assert_eq!(&bytes[..2], &[0x1f, 0x8b], "{name} 不是 gzip 压缩的 TGS");
            assert!(
                embedded_art(Path::new(name)).is_some(),
                "{name} 无法按调用方使用的路径找到"
            );
        }
        // 调用方目前在用的 14 个路径（登录流程 5 个 + 设置页 8 个 + 资料页 1 个）
        for path in [
            "assets/animations/AuthorizationStateWaitCode.tgs",
            "assets/animations/AuthorizationStateWaitEmailCode.tgs",
            "assets/animations/AuthorizationStateWaitPassword.tgs",
            "assets/animations/AuthorizationStateWaitRegistration.tgs",
            "assets/animations/AuthorizationStateWaitEmailAddress.tgs",
            "assets/animations/ChangeNumber.tgs",
            "assets/animations/BusinessLocation.tgs",
            "assets/animations/BusinessBots.tgs",
            "assets/animations/TwoFactorSetupIntro.tgs",
            "assets/animations/TwoFactorSetupHint.tgs",
            "assets/animations/TwoFactorSetupMail.tgs",
            "assets/animations/TwoFactorSetupCode.tgs",
            "assets/animations/AutoDelete.tgs",
            "assets/animations/DisableSharing.tgs",
        ] {
            assert!(
                embedded_art(Path::new(path)).is_some(),
                "{path} 未编入二进制"
            );
        }
    }
}

/// 动画 WebP 的容器头信息（只读 RIFF 块，不解像素）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WebpAnimationInfo {
    /// 一个循环里的帧数（ANMF 块数量）。
    frames: u32,
    /// 循环次数：0 = 无限循环（ANIM 块的原生语义）。
    loop_count: u16,
}

/// 只读文件头判断「是不是动画 WebP」：扩展格式规定 VP8X 必须是第一个块，
/// 动画位是它 flags 字节的 bit 1（和 image-webp 的 read_extended_header 一致）。
/// 只要 21 字节，消息贴纸每帧判定也够便宜。
fn webp_header_is_animated(head: &[u8]) -> bool {
    head.len() >= 21
        && &head[0..4] == b"RIFF"
        && &head[8..12] == b"WEBP"
        && &head[12..16] == b"VP8X"
        && head[20] & 0x02 != 0
}

/// 读完整的 WebP 容器，拿到帧数与循环次数；不是动画返回 None。
///
/// 帧数 / 循环次数写在 ANIM / ANMF 块里，所以要拿整个文件；只有文件头时用
/// [webp_header_is_animated]。
fn webp_animation_info(bytes: &[u8]) -> Option<WebpAnimationInfo> {
    if !webp_header_is_animated(bytes) {
        return None;
    }
    let mut offset = 12; // 从 VP8X 块头开始走
    let mut frames = 0u32;
    let mut loop_count = 0u16;
    while offset + 8 <= bytes.len() {
        let fourcc = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let body = offset + 8;
        if fourcc == b"ANMF" {
            frames = frames.saturating_add(1);
        } else if fourcc == b"ANIM" && body + 6 <= bytes.len() {
            loop_count = u16::from_le_bytes([bytes[body + 4], bytes[body + 5]]);
        }
        // 块按 2 字节对齐；size 为 0 时也至少前进 8 字节，循环一定收敛。
        offset = body.saturating_add(size).saturating_add(size & 1);
    }
    if frames == 0 {
        return None;
    }
    Some(WebpAnimationInfo { frames, loop_count })
}

/// 动画 WebP 的循环策略。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum WebpLoopPolicy {
    /// 按文件 ANIM 块里写的循环次数（0 = 无限）。
    File,
    /// 只要在视口内就无限循环（贴纸 / 自定义 emoji / 表情面板，Telegram 规则）。
    Forever,
}

/// 一张正在播放的动画 WebP：解码器按需往前解帧，纹理按文件里的帧延迟推进。
///
/// 不预解码整个序列：一帧 512² 就 1MiB，十几张贴纸的完整帧序列会直接吃光内存；
/// image 的 Frames 迭代器正好是「解一帧才有下一帧」，按帧预算一次推一步。
struct WebpAnimation {
    /// 循环回片头要重建解码器（VP8 / VP8L 只能顺序往前，没有回到第一帧的接口）。
    bytes: Vec<u8>,
    /// 顺序帧迭代器。
    frames: image::Frames<'static>,
    /// 文件里写的循环次数：0 = 无限。
    loop_count: u16,
    /// 循环策略：贴纸一律「在视口内无限循环」，不受文件里写的有限次数限制。
    loop_policy: WebpLoopPolicy,
    /// 已经播完的循环次数。
    loops_done: u32,
    /// 刚重建解码器、还没解出第一帧：再拿到 None 就判定坏文件，避免空转。
    restarted: bool,
    texture: Option<TextureHandle>,
    /// 画布尺寸（像素）：淘汰估算与纹理换尺寸都用它。
    size: [usize; 2],
    /// 当前帧的显示时长（毫秒，来自 ANMF duration）。
    frame_ms: u64,
    /// 下一帧的到期时刻（egui 的 input.time 时间轴，秒）。
    next_due: f64,
    /// 循环次数用完 / 解帧出错：停在最后一帧，不再要帧。
    finished: bool,
    /// 上次真正解帧 + 上传的帧号（淘汰用）。
    rendered_frame: u64,
    /// 上次推进的帧号：同一帧里同一张图被画多次时只推进一次。
    advanced_frame: u64,
    /// 上次可见的帧号与 egui 时间：淘汰与空闲卸载按「最久没进视口」判定。
    seen_frame: u64,
    last_visible_at: f64,
    /// 估算占用：解码器画布 + 帧纹理，各 w×h×4。
    bytes_estimate: usize,
}

impl WebpAnimation {
    /// 打开动画并解出第一帧；不是动画 / 第一帧解不出来返回 None（调用方回退静态图）。
    fn open(
        ctx: &egui::Context,
        path: &Path,
        bytes: &[u8],
        loop_policy: WebpLoopPolicy,
    ) -> Option<Self> {
        let info = webp_animation_info(bytes)?;
        let frame_nr = ctx.cumulative_frame_nr();
        let now = ctx.input(|input| input.time);
        let mut anim = Self {
            bytes: bytes.to_vec(),
            frames: Self::decoder_frames(bytes)?,
            loop_count: info.loop_count,
            loop_policy,
            loops_done: 0,
            restarted: false,
            texture: None,
            size: [0, 0],
            frame_ms: WEBP_MIN_FRAME_MS,
            next_due: now,
            finished: false,
            rendered_frame: frame_nr,
            advanced_frame: frame_nr,
            seen_frame: frame_nr,
            last_visible_at: now,
            bytes_estimate: 0,
        };
        let (image, ms) = anim.next_image()?;
        let size = [image.width(), image.height()];
        anim.texture = Some(ctx.load_texture(
            format!("media-webp-anim:{}", path.display()),
            image,
            TextureOptions::LINEAR,
        ));
        anim.size = size;
        anim.frame_ms = ms;
        anim.next_due = now + ms as f64 / 1000.0;
        anim.bytes_estimate = size[0]
            .saturating_mul(size[1])
            .saturating_mul(4)
            .saturating_mul(2);
        Some(anim)
    }

    /// 从头建一个顺序帧迭代器（首次打开与循环回片头共用）。
    fn decoder_frames(bytes: &[u8]) -> Option<image::Frames<'static>> {
        use image::AnimationDecoder as _;
        let decoder =
            image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes.to_vec())).ok()?;
        if !decoder.has_animation() {
            return None;
        }
        let frames: image::Frames<'static> = decoder.into_frames();
        Some(frames)
    }

    /// 解下一帧：返回像素与这一帧的显示时长（毫秒）。
    /// None = 循环次数用完或解帧出错，调用方把动画停在最后一帧。
    fn next_image(&mut self) -> Option<(ColorImage, u64)> {
        loop {
            match self.frames.next() {
                Some(Ok(frame)) => {
                    let (numer, denom) = frame.delay().numer_denom_ms();
                    let ms = if denom == 0 {
                        0
                    } else {
                        (u64::from(numer) + u64::from(denom) / 2) / u64::from(denom)
                    };
                    let buffer = frame.into_buffer();
                    let size = [buffer.width() as usize, buffer.height() as usize];
                    self.size = size;
                    self.restarted = false;
                    return Some((
                        ColorImage::from_rgba_unmultiplied(size, buffer.as_raw()),
                        ms.max(WEBP_MIN_FRAME_MS),
                    ));
                }
                Some(Err(err)) => {
                    eprintln!("[sticker] 动画 WebP 解帧失败: {err}");
                    return None;
                }
                None => {
                    // 一轮播完：有限循环用完就停，否则重建解码器从头再播。
                    // 贴纸（Forever 策略）无视文件里的有限次数：只要还在视口内就一直播。
                    self.loops_done = self.loops_done.saturating_add(1);
                    let file_limited = self.loop_policy == WebpLoopPolicy::File
                        && self.loop_count != 0
                        && self.loops_done >= u32::from(self.loop_count);
                    if file_limited {
                        return None;
                    }
                    if self.restarted {
                        // 刚重建又立刻拿到 None：容器里 ANMF 数量和实际能解的帧对不上，
                        // 别在这里空转。
                        return None;
                    }
                    self.frames = Self::decoder_frames(&self.bytes)?;
                    self.restarted = true;
                }
            }
        }
    }
}

/// 一次媒体首次加载的结果。
enum MediaLoad {
    /// 静态图（PNG / JPEG / 静态 WebP / GIF 首帧）纹理。
    Static(TextureHandle),
    /// 动画 WebP 的帧播放器（已解出第一帧）。
    Animated(WebpAnimation),
    /// 读盘或解码失败：记进负缓存，后续帧不再重试。
    Failed,
}

/// 媒体格 / custom emoji 共用的本地资产渲染器（文件路径 → egui 纹理）。
///
/// picker 的贴纸格、GIF 格、custom emoji 都走这一份实现：
/// - TGS（gzip Magic）→ 复用 StickerRuntime 的 lottie-player 帧缓存，
///   进入视口播一遍、播完停末帧（[StickerLifecycle::OncePerEnter]）；
/// - 静态图片（WebP / PNG / JPEG / GIF 首帧）→ image 解码 + 按路径缓存纹理；
/// - 动画 WebP（VP8X 动画位）→ image-webp 的帧迭代器按帧延迟推进，纹理原地换帧；
///   在视口内无限循环，离屏不推进，空闲卸载；
/// - WebM 视频贴纸 → `media::sticker_video`（进程内 FFmpeg 预解码图集），在视口内
///   无限循环、离屏暂停；没有 libvpx-vp9 / 解不出来时返回 false，由调用方画缩略图。
///
/// 纹理缓存放在 RefCell 里，所以渲染器能以 &self 传给 picker 的只读
/// CustomEmojiRenderer / MediaTileRenderer 回调。
#[derive(Default)]
pub struct MediaAssetRenderer {
    tgs: std::cell::RefCell<StickerRuntime>,
    images: std::cell::RefCell<HashMap<PathBuf, Option<TextureHandle>>>,
    /// 动画 WebP：路径 → 帧播放器（纹理 + 帧时钟）。静态图仍走 images。
    webp_anims: std::cell::RefCell<HashMap<PathBuf, WebpAnimation>>,
}

/// 按文件内容判断本地媒体格式（不信任扩展名）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MediaKind {
    Tgs,
    Image,
    Video,
}

impl MediaAssetRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// 把本地文件画进 rect；成功返回 true。视频/未知格式/解码失败返回 false，
    /// 由调用方决定画缩略图还是占位（不在这里假装成功）。
    pub fn paint_path(&self, ui: &Ui, path: &Path, rect: egui::Rect) -> bool {
        self.paint_path_tinted(ui, path, rect, egui::Color32::WHITE)
    }

    /// 只画静态首帧（贴纸包详情网格）：TGS 停在第一帧，图片只解码一次，
    /// 动画 WebP/WebM 不建播放器、不申请动画帧。返回 false 由调用方画缩略图/骨架。
    pub fn paint_static_path(&self, ui: &Ui, path: &Path, rect: egui::Rect) -> bool {
        let Some(kind) = classify_media_path(path) else {
            return false;
        };
        match kind {
            MediaKind::Tgs => {
                let logical_px = rect.width().max(rect.height()).max(16.0);
                self.tgs.borrow_mut().paint_static_at(ui, path, logical_px, rect)
            }
            // 静态图 / 动画 WebP 都只取第一帧；详情网格不播放动画。
            MediaKind::Image => self.paint_still_image(ui, path, rect),
            // WebM 抽帧需要播放器；详情网格由缩略图兜底。
            MediaKind::Video => false,
        }
    }

    /// 带 tint 的版本（资料页背景平铺的低透明度 tile 用）。
    pub fn paint_path_tinted(
        &self,
        ui: &Ui,
        path: &Path,
        rect: egui::Rect,
        tint: egui::Color32,
    ) -> bool {
        let Some(kind) = classify_media_path(path) else {
            return false;
        };
        match kind {
            MediaKind::Tgs => {
                let logical_px = rect.width().max(rect.height()).max(16.0);
                // TGS 规则：进入视口播一遍、播完停末帧，离开再进入重播。
                self.tgs.borrow_mut().paint_at_lifecycle(
                    ui,
                    path,
                    logical_px,
                    rect,
                    tint,
                    StickerLifecycle::OncePerEnter,
                )
            }
            MediaKind::Image => self.paint_image(ui, path, rect, tint),
            // WebM 视频贴纸：在视口内无限循环，离屏暂停（由播放器自己管）。
            MediaKind::Video => crate::tdlib::media::sticker_video::paint(ui, path, rect, tint),
        }
    }

    /// 贴纸集详情网格：可见格循环播放（没有静态模式）。
    ///
    /// 缩略图只在该格的首帧 / 文件还没就绪时由调用方垫底；这里一旦画成功就
    /// 接管显示，保证 TGS 会动，而不是永远停在缩略图。
    pub fn paint_sticker_set_path(&self, ui: &Ui, path: &Path, rect: egui::Rect) -> bool {
        let Some(kind) = classify_media_path(path) else {
            return false;
        };
        match kind {
            MediaKind::Tgs => {
                let logical_px = rect.width().max(rect.height()).max(16.0);
                self.tgs.borrow_mut().paint_at_lifecycle(
                    ui,
                    path,
                    logical_px,
                    rect,
                    egui::Color32::WHITE,
                    StickerLifecycle::Loop,
                )
            }
            MediaKind::Image => self.paint_image(ui, path, rect, egui::Color32::WHITE),
            MediaKind::Video => crate::tdlib::media::sticker_video::paint(
                ui,
                path,
                rect,
                egui::Color32::WHITE,
            ),
        }
    }

    /// 只画已缓存纹理（滚动途中的「冻结帧」）：TGS 不推进动画、图片不解码。
    /// 未缓存 / 未加载过返回 false，由调用方继续画骨架。
    pub fn paint_cached(&self, ui: &Ui, path: &Path, rect: egui::Rect) -> bool {
        let Some(kind) = classify_media_path(path) else {
            return false;
        };
        match kind {
            MediaKind::Tgs => self.tgs.borrow().paint_cached_at(ui, path, rect),
            MediaKind::Image => {
                let cache = self.images.borrow();
                let Some(Some(texture)) = cache.get(path) else {
                    return false;
                };
                if !ui.is_rect_visible(rect) {
                    return true;
                }
                let uv = cover_uv(texture.resolution(), rect);
                ui.painter()
                    .image(texture.id(), rect, uv, egui::Color32::WHITE);
                true
            }
            MediaKind::Video => crate::tdlib::media::sticker_video::paint_cached(ui, path, rect),
        }
    }

    /// 只画静态首帧：话题列表这类密集小图标不要为每张 WEBM/TGS 常驻播放器。
    ///
    /// 动画 WebP 也只解码第一帧并缓存纹理，不创建帧播放器、不推进时钟、不要重绘。
    /// TGS / WEBM 不属于缩略图格式，直接返回 false 由调用方画占位。
    pub fn paint_still_image(&self, ui: &Ui, path: &Path, rect: egui::Rect) -> bool {
        if !ui.is_rect_visible(rect) {
            return self.images.borrow().get(path).is_some_and(Option::is_some);
        }
        if !self.images.borrow().contains_key(path) {
            if !reserve(ui.ctx(), Budget::Image) {
                return false;
            }
            let texture = Self::load_still_image(ui.ctx(), path);
            self.images.borrow_mut().insert(path.to_path_buf(), texture);
        }
        let cache = self.images.borrow();
        let Some(Some(texture)) = cache.get(path) else {
            return false;
        };
        let uv = cover_uv(texture.resolution(), rect);
        ui.painter()
            .image(texture.id(), rect, uv, egui::Color32::WHITE);
        true
    }

    /// 清掉图片纹理缓存（文件被替换/删除时由 host 调用）。
    pub fn forget(&self, path: &Path) {
        self.images.borrow_mut().remove(path);
        self.webp_anims.borrow_mut().remove(path);
        crate::tdlib::media::sticker_video::forget(path);
    }

    fn paint_image(&self, ui: &Ui, path: &Path, rect: egui::Rect, tint: egui::Color32) -> bool {
        // 动画 WebP：已加载就按帧时间戳推进（离屏不动时钟，见 paint_webp_animation）。
        if self.webp_anims.borrow().contains_key(path) {
            return self.paint_webp_animation(ui, path, rect, tint);
        }
        // 离屏不画也不解码：WebP 首帧解码一次要几毫秒，整目录同时解码会卡死滚动。
        if !ui.is_rect_visible(rect) {
            return self.images.borrow().get(path).is_some_and(Option::is_some);
        }
        if !self.images.borrow().contains_key(path) {
            // 本帧解码预算用完：先画骨架，下一帧继续（滚动优先）。
            if !reserve(ui.ctx(), Budget::Image) {
                return false;
            }
            match Self::load_media(ui.ctx(), path) {
                MediaLoad::Static(texture) => {
                    self.images
                        .borrow_mut()
                        .insert(path.to_path_buf(), Some(texture));
                }
                MediaLoad::Animated(anim) => {
                    self.webp_anims
                        .borrow_mut()
                        .insert(path.to_path_buf(), anim);
                    self.prune_webp_anims(ui.input(|input| input.time));
                    return self.paint_webp_animation(ui, path, rect, tint);
                }
                MediaLoad::Failed => {
                    self.images.borrow_mut().insert(path.to_path_buf(), None);
                }
            }
        }
        let cache = self.images.borrow();
        let Some(Some(texture)) = cache.get(path) else {
            return false;
        };
        let uv = cover_uv(texture.resolution(), rect);
        ui.painter().image(texture.id(), rect, uv, tint);
        true
    }

    /// 读一次文件，按容器头分流：动画 WebP 建帧播放器，其余走静态首帧解码。
    fn load_media(ctx: &egui::Context, path: &Path) -> MediaLoad {
        let Ok(bytes) = std::fs::read(path) else {
            return MediaLoad::Failed;
        };
        if webp_animation_info(&bytes).is_some() {
            // 贴纸 / 自定义 emoji / 表情面板：在视口内无限循环（Telegram 规则）。
            if let Some(anim) = WebpAnimation::open(ctx, path, &bytes, WebpLoopPolicy::Forever) {
                return MediaLoad::Animated(anim);
            }
            // 容器头说动画但解不出第一帧：落到下面的静态首帧，别让格子一直空着。
        }
        let Ok(image) = image::load_from_memory(&bytes) else {
            return MediaLoad::Failed;
        };
        let size = [image.width() as usize, image.height() as usize];
        let rgba = image.to_rgba8();
        let color = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        MediaLoad::Static(ctx.load_texture(
            format!("media-image:{}", path.display()),
            color,
            TextureOptions::LINEAR,
        ))
    }

    /// 静态缩略图只取第一帧；不识别动画 WebP，避免叠加播放。
    fn load_still_image(ctx: &egui::Context, path: &Path) -> Option<TextureHandle> {
        let bytes = std::fs::read(path).ok()?;
        let image = image::load_from_memory(&bytes).ok()?;
        let size = [image.width() as usize, image.height() as usize];
        let rgba = image.to_rgba8();
        let color = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        Some(ctx.load_texture(
            format!("media-still:{}", path.display()),
            color,
            TextureOptions::LINEAR,
        ))
    }

    /// 画动画 WebP 的当前帧：帧到期且本帧还有预算就解下一帧。
    ///
    /// 和 TGS 一样「可见才推进」：离屏 / 全局暂停（钱包大卡展开）时停在当前帧、
    /// 不要帧；同一帧里同一张图被画多次时只推进一次，否则它比别的贴纸跑得快。
    fn paint_webp_animation(
        &self,
        ui: &Ui,
        path: &Path,
        rect: egui::Rect,
        tint: egui::Color32,
    ) -> bool {
        let ctx = ui.ctx();
        let now = ui.input(|input| input.time);
        let frame_nr = ctx.cumulative_frame_nr();
        let paused = animations_paused();
        let visible = ui.is_rect_visible(rect);
        if visible {
            // 先记可见时刻 / 帧号：空闲卸载按「最久没进视口」判定，不能把当前这张
            // 正在画的当成空闲踢掉。
            if let Some(anim) = self.webp_anims.borrow_mut().get_mut(path) {
                anim.seen_frame = frame_nr;
                anim.last_visible_at = now;
            }
        }
        // 空闲卸载：离开视口超时的动画（解码画布 + 纹理）定期回收。
        if frame_nr % VIEW_SWEEP_FRAMES == 0 {
            self.prune_webp_anims(now);
        }
        let mut cache = self.webp_anims.borrow_mut();
        let Some(anim) = cache.get_mut(path) else {
            return false;
        };
        // 同一帧里同一张图可能被画多次（面板格 + 胶囊封面 / 消息贴纸 + 预览），
        // 每画一次解一帧会让这张比别的跑得快；每帧只推进一次。
        if visible
            && !paused
            && !anim.finished
            && anim.advanced_frame != frame_nr
            && now >= anim.next_due
        {
            anim.advanced_frame = frame_nr;
            if reserve(ctx, Budget::Anim) {
                match anim.next_image() {
                    Some((image, ms)) => {
                        // next_image 已经把这一帧的画布尺寸写进 self.size。
                        let size = anim.size;
                        match &mut anim.texture {
                            // 画布尺寸不变时原地换纹理；防御性处理尺寸变化。
                            Some(texture) if texture.resolution() == size => {
                                texture.set(image, TextureOptions::LINEAR);
                            }
                            slot => {
                                *slot = Some(ctx.load_texture(
                                    format!("media-webp-anim:{}", path.display()),
                                    image,
                                    TextureOptions::LINEAR,
                                ));
                            }
                        }
                        anim.frame_ms = ms;
                        // 时间线按「上一帧到期时刻 + 本帧时长」推，而不是「现在 + 时长」：
                        // 解帧被预算拖后时不会越播越慢。
                        anim.next_due =
                            (anim.next_due + anim.frame_ms as f64 / 1000.0).max(now + 0.001);
                        anim.rendered_frame = frame_nr;
                    }
                    None => anim.finished = true,
                }
            }
        }
        let Some(texture) = anim.texture.as_ref() else {
            return false;
        };
        // 离屏（滚出面板 / 消息滚出会话）：纹理还在就算画过，不画也不推进。
        if !visible {
            return true;
        }
        let playing = !anim.finished && !paused;
        // 一屏几十张（表情面板 / 贴纸抽屉）统一 30fps；单张贴纸最高 60fps。
        let interval = if panel_paced() {
            PANEL_INTERVAL_MS
        } else {
            STICKER_INTERVAL_MS
        };
        let uv = cover_uv(texture.resolution(), rect);
        ui.painter().image(texture.id(), rect, uv, tint);
        if playing {
            note_playing(ctx, interval);
            if ctx.input(|input| input.focused) {
                ctx.request_repaint_after(Duration::from_millis(interval));
            }
        }
        true
    }

    /// 动画 WebP 缓存淘汰：离开视口超时直接卸载；条数 / 字节超预算时按
    /// 「最久没进视口」逐个踢掉（重新可见再懒加载解码）。
    fn prune_webp_anims(&self, now: f64) {
        let mut cache = self.webp_anims.borrow_mut();
        cache.retain(|_, anim| now - anim.last_visible_at <= VIEW_IDLE_SECS);
        while !cache.is_empty() {
            let bytes: usize = cache.values().map(|anim| anim.bytes_estimate).sum();
            if cache.len() <= MAX_WEBP_ANIMS && bytes <= WEBP_ANIM_CACHE_BYTES {
                return;
            }
            let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, anim)| anim.seen_frame)
                .map(|(path, _)| path.clone())
            else {
                return;
            };
            cache.remove(&oldest);
        }
    }
}

/// 消息贴纸里的动画 WebP：独立渲染器 + 「这个文件是不是动画」的文件头判定缓存。
#[derive(Default)]
struct MessageWebpRuntime {
    renderer: MediaAssetRenderer,
    /// 路径 → 是否动画 WebP。判一次就够：静态 WebP 每帧重新 open + 读头是纯浪费。
    animated: HashMap<PathBuf, bool>,
}

thread_local! {
    /// 消息里的动画 WebP（贴纸消息 / 礼物卡）。和 picker 各用一份渲染器：
    /// 格子和消息贴纸的可见性、生命周期都不同，混在一份缓存里会互相淘汰。
    static MESSAGE_WEBP: std::cell::RefCell<MessageWebpRuntime> =
        std::cell::RefCell::new(MessageWebpRuntime::default());
}

/// 画消息里动画 WebP 贴纸的当前帧；文件不是动画 / 首帧还没解出来返回 false，
/// 调用方继续走静态媒体缓存（首帧缩略图）路径。
pub fn paint_animated_webp(ui: &Ui, path: &Path, rect: egui::Rect) -> bool {
    MESSAGE_WEBP.with(|cell| {
        let mut runtime = cell.borrow_mut();
        let runtime = &mut *runtime;
        let animated = match runtime.animated.get(path).copied() {
            Some(animated) => animated,
            None => {
                let animated = webp_file_is_animated(path);
                // 贴纸文件数量有限，超过上限整体清空（和轮廓缓存的策略一致）。
                if runtime.animated.len() >= 512 {
                    runtime.animated.clear();
                }
                runtime.animated.insert(path.to_path_buf(), animated);
                animated
            }
        };
        animated && runtime.renderer.paint_path(ui, path, rect)
    })
}

/// 只读文件头：动画 WebP 的 VP8X 一定是第一个块，读 32 字节就够判定。
fn webp_file_is_animated(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 32];
    let Ok(read) = file.read(&mut head) else {
        return false;
    };
    webp_header_is_animated(&head[..read])
}

/// object-fit: cover 的 uv 裁切（等比铺满、居中裁掉长边）。
pub(crate) fn cover_uv(image: [usize; 2], rect: egui::Rect) -> egui::Rect {
    let full = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return full;
    }
    let target = rect.width() / rect.height();
    let source = image[0].max(1) as f32 / image[1].max(1) as f32;
    if source > target {
        let visible = target / source;
        let x = (1.0 - visible) * 0.5;
        egui::Rect::from_min_max(egui::pos2(x, 0.0), egui::pos2(x + visible, 1.0))
    } else {
        let visible = source / target;
        let y = (1.0 - visible) * 0.5;
        egui::Rect::from_min_max(egui::pos2(0.0, y), egui::pos2(1.0, y + visible))
    }
}

/// 只用文件头判断格式，避免把整个视频读进内存。
pub(crate) fn classify_media_bytes(bytes: &[u8]) -> Option<MediaKind> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return Some(MediaKind::Tgs);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(MediaKind::Image);
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return Some(MediaKind::Image);
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some(MediaKind::Image);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(MediaKind::Image);
    }
    if bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        return Some(MediaKind::Video);
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        return Some(MediaKind::Video);
    }
    None
}

pub(crate) fn classify_media_path(path: &Path) -> Option<MediaKind> {
    if let Ok(mut file) = std::fs::File::open(path) {
        use std::io::Read;
        let mut head = [0u8; 16];
        if let Ok(read) = file.read(&mut head) {
            if let Some(kind) = classify_media_bytes(&head[..read]) {
                return Some(kind);
            }
        }
    }
    // 发布包不随附 assets/：内置 TGS 仍按路径命中。
    embedded_art(path).map(|_| MediaKind::Tgs)
}

#[cfg(test)]
mod media_asset_tests {
    use super::*;

    #[test]
    fn sniffs_tgs_image_and_video_magic() {
        assert_eq!(
            classify_media_bytes(&[0x1f, 0x8b, 0, 0]),
            Some(MediaKind::Tgs)
        );
        let mut webp = b"RIFF\x00\x00\x00\x00WEBP".to_vec();
        webp.resize(16, 0);
        assert_eq!(classify_media_bytes(&webp), Some(MediaKind::Image));
        assert_eq!(
            classify_media_bytes(b"\x89PNG\r\n\x1a\n"),
            Some(MediaKind::Image)
        );
        assert_eq!(
            classify_media_bytes(&[0xff, 0xd8, 0xff, 0xe0]),
            Some(MediaKind::Image)
        );
        assert_eq!(classify_media_bytes(b"GIF89a....."), Some(MediaKind::Image));
        assert_eq!(
            classify_media_bytes(&[0x1a, 0x45, 0xdf, 0xa3, 0, 0, 0, 0]),
            Some(MediaKind::Video)
        );
        assert_eq!(
            classify_media_bytes(b"\0\0\0\x18ftypmp42"),
            Some(MediaKind::Video)
        );
        assert_eq!(classify_media_bytes(b"hello"), None);
    }

    #[test]
    fn cover_uv_crops_long_side_and_keeps_center() {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
        let wide = cover_uv([200, 100], rect);
        assert!((wide.width() - 0.5).abs() < 1e-6);
        assert!((wide.center().x - 0.5).abs() < 1e-6);
        let tall = cover_uv([100, 200], rect);
        assert!((tall.height() - 0.5).abs() < 1e-6);
        assert!((tall.center().y - 0.5).abs() < 1e-6);
    }

    #[test]
    fn paint_at_loads_tgs_lazily_without_ui_mode() {
        // 导致 picker 媒体格 / 内联 custom emoji / 资料页平铺的 TGS 全部静默 false。
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let path = Path::new("assets/animations/AuthorizationStateWaitCode.tgs");
        let mut runtime = StickerRuntime::new();
        let mut first = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            first = runtime.paint_at(
                ui,
                path,
                64.0,
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(64.0, 64.0)),
            );
        });
        output.textures_delta.clear();
        assert!(first, "paint_at 首次调用必须懒加载 TGS 并渲染出纹理");
    }

    #[test]
    fn sticker_set_grid_path_loops_and_drives_animation_frames() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let path = Path::new("assets/animations/AuthorizationStateWaitCode.tgs");
        let renderer = MediaAssetRenderer::new();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(64.0, 64.0));
        let mut painted = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            painted = renderer.paint_sticker_set_path(ui, path, rect);
            assert!(
                wants_animation_frames(ui.ctx()),
                "详情网格里的 TGS 必须驱动动画帧"
            );
        });
        output.textures_delta.clear();
        assert!(painted, "详情网格首帧必须画出来");

        {
            let tgs = renderer.tgs.borrow();
            let view = tgs.views.get(path).expect("详情网格 TGS 必须进循环视图池");
            assert!(view.player.is_playing(), "详情网格 TGS 必须循环播放");
        }

        let before = renderer.tgs.borrow().views[path].advanced_frame;
        let mut input = egui::RawInput::default();
        input.predicted_dt = 0.05;
        let mut output = ctx.run_ui(input, |ui| {
            assert!(renderer.paint_sticker_set_path(ui, path, rect));
        });
        output.textures_delta.clear();
        assert_ne!(
            renderer.tgs.borrow().views[path].advanced_frame,
            before,
            "下一帧必须推进 TGS 时钟"
        );
    }

    #[test]
    fn offscreen_stickers_do_not_drive_frames() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let path = Path::new("assets/animations/AuthorizationStateWaitCode.tgs");
        let mut runtime = StickerRuntime::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            // visible = false：只解析/复用，不推进时钟也不要帧。
            let _ = runtime.ensure_texture_gated(ui, path, 64.0, StickerLifecycle::Loop, false);
            assert!(!wants_animation_frames(ui.ctx()), "离屏贴纸不能驱动动画帧");
        });
        output.textures_delta.clear();
        // visible = true：可见且在播的贴纸必须驱动动画帧。
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = runtime.ensure_texture_gated(ui, path, 64.0, StickerLifecycle::Loop, true);
            assert!(
                wants_animation_frames(ui.ctx()),
                "可见贴纸在播时要驱动动画帧"
            );
        });
        output.textures_delta.clear();
    }

    /// 时钟只能推进一次，否则画两次的那张比画一次的跑得快一倍。
    #[test]
    fn sticker_clock_advances_once_per_frame() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let path = Path::new("assets/animations/AuthorizationStateWaitCode.tgs");
        let mut runtime = StickerRuntime::new();
        let mut frames = Vec::new();
        let input = || {
            let mut input = egui::RawInput::default();
            input.predicted_dt = 0.1;
            input
        };
        // 第一帧：只画一次（建立纹理）。
        let mut output = ctx.run_ui(input(), |ui| {
            let _ = runtime.ensure_texture_gated(ui, path, 64.0, StickerLifecycle::Loop, true);
        });
        output.textures_delta.clear();
        for _ in 0..4 {
            let mut first = 0;
            let mut second = 0;
            let mut output = ctx.run_ui(input(), |ui| {
                let _ = runtime.ensure_texture_gated(ui, path, 64.0, StickerLifecycle::Loop, true);
                first = runtime.views[path].player.frame();
                // 同一帧内再画一次（格子 + 胶囊封面 / 消息贴纸复用同一文件）。
                let _ = runtime.ensure_texture_gated(ui, path, 64.0, StickerLifecycle::Loop, true);
                second = runtime.views[path].player.frame();
            });
            output.textures_delta.clear();
            assert_eq!(first, second, "同一帧内重复绘制不能重复推进时钟");
            frames.push(second);
        }
        assert!(
            frames.windows(2).all(|pair| pair[1] >= pair[0]),
            "同一帧重复绘制不能让播放倒退或跳帧"
        );
    }

    /// 离屏贴纸不推进时钟：滚出可视区再滚回来，不能一次性快进掉整段时间。
    #[test]
    fn offscreen_stickers_do_not_advance_their_clock() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let path = Path::new("assets/animations/AuthorizationStateWaitCode.tgs");
        let mut runtime = StickerRuntime::new();
        let input = || {
            let mut input = egui::RawInput::default();
            input.predicted_dt = 0.1;
            input
        };
        let mut output = ctx.run_ui(input(), |ui| {
            let _ = runtime.ensure_texture_gated(ui, path, 64.0, StickerLifecycle::Loop, true);
        });
        output.textures_delta.clear();
        let before = runtime.views[path].player.frame();
        for _ in 0..5 {
            let mut output = ctx.run_ui(input(), |ui| {
                let _ = runtime.ensure_texture_gated(ui, path, 64.0, StickerLifecycle::Loop, false);
            });
            output.textures_delta.clear();
        }
        assert_eq!(
            runtime.views[path].player.frame(),
            before,
            "离屏时时钟不能推进"
        );
    }

    /// 规则 1（用户需求）：TGS 进入视口只播一遍、播完停在末帧；离开视口再进入时
    /// 从头重播。贴纸消息 / 自定义 emoji / 回应动画 / 表情面板的 TGS 格都走这条通路。
    #[test]
    fn tgs_once_per_enter_plays_once_then_replays_after_leaving() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let path = Path::new("assets/animations/AuthorizationStateWaitCode.tgs");
        let mut runtime = StickerRuntime::new();
        let input = || {
            let mut input = egui::RawInput::default();
            input.predicted_dt = 0.1;
            input
        };
        // 进入视口一直画：播一遍的播放器会自己停在末帧。
        let mut played_in = None;
        for frame in 0..400 {
            let mut output = ctx.run_ui(input(), |ui| {
                let _ = runtime.ensure_texture_gated(
                    ui,
                    path,
                    64.0,
                    StickerLifecycle::OncePerEnter,
                    true,
                );
            });
            output.textures_delta.clear();
            if runtime.views_once[path].played {
                played_in = Some(frame);
                break;
            }
        }
        assert!(played_in.is_some(), "进入视口后 TGS 必须播完一遍并标记已播");
        let last = runtime.views_once[path].player.frame_count() - 1;
        let view = &runtime.views_once[path];
        assert!(!view.player.is_playing(), "播一遍结束后必须停住，不能循环");
        assert_eq!(view.player.frame(), last, "必须停在末帧");

        // 离开视口：不推进、不重播。
        for _ in 0..5 {
            let mut output = ctx.run_ui(input(), |ui| {
                let _ = runtime.ensure_texture_gated(
                    ui,
                    path,
                    64.0,
                    StickerLifecycle::OncePerEnter,
                    false,
                );
            });
            output.textures_delta.clear();
        }
        assert_eq!(
            runtime.views_once[path].player.frame(),
            last,
            "离屏时不能推进时钟"
        );

        // 重新进入视口：从头再播一遍。
        let mut output = ctx.run_ui(input(), |ui| {
            let _ =
                runtime.ensure_texture_gated(ui, path, 64.0, StickerLifecycle::OncePerEnter, true);
        });
        output.textures_delta.clear();
        let view = &runtime.views_once[path];
        assert!(view.player.is_playing(), "重新进入视口必须重播 TGS");
        assert!(!view.played, "重播后要清掉已播标记");
        // 重播这一帧还会按 dt 推进（0.1s × 源帧率 ≈ 个位数帧），所以只要求
        // 「明显回到片头附近」，不能是停在末帧。
        assert!(
            view.player.frame() < view.player.frame_count() / 2,
            "重播必须从片头开始，实际帧 {} / {}",
            view.player.frame(),
            view.player.frame_count()
        );
    }

    /// 规则补充：对话框插图 / 设置页装饰图（`asset` → Loop）仍无限循环，
    /// 不能被「TGS 播一遍」的规则带偏。
    #[test]
    fn loop_lifecycle_still_loops_past_the_end() {
        if !Path::new("assets/animations/AuthorizationStateWaitCode.tgs").is_file() {
            return;
        }
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let path = Path::new("assets/animations/AuthorizationStateWaitCode.tgs");
        let mut runtime = StickerRuntime::new();
        let input = || {
            let mut input = egui::RawInput::default();
            input.predicted_dt = 0.1;
            input
        };
        for _ in 0..400 {
            let mut output = ctx.run_ui(input(), |ui| {
                let _ = runtime.ensure_texture_gated(ui, path, 64.0, StickerLifecycle::Loop, true);
            });
            output.textures_delta.clear();
        }
        assert!(
            runtime.views[path].player.is_playing(),
            "循环插图必须一直在播"
        );
        assert!(!runtime.views[path].played, "循环插图没有「播完」状态");
    }

    /// 规则 2（用户需求）：动画 WebP 在视口内无限循环 —— 即使文件 ANIM 里写的是
    /// 有限循环次数，贴纸 / 自定义 emoji / 表情面板也必须继续播下去。
    #[test]
    fn webp_forever_policy_loops_past_file_loop_count() {
        let ctx = egui::Context::default();
        let once = two_frame_animated_webp(1);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut anim = WebpAnimation::open(
                ui.ctx(),
                Path::new("tdeeeg-anim-sticker.webp"),
                &once,
                WebpLoopPolicy::Forever,
            )
            .expect("两帧动画必须解得出来");
            // 两帧一轮 + 一轮结束：File 策略会在这里返回 None，Forever 必须继续给帧。
            for round in 0..6 {
                assert!(anim.next_image().is_some(), "Forever 策略第 {round} 帧断了");
            }
            assert!(!anim.finished, "Forever 策略不能标记播完");
        });
        output.textures_delta.clear();
    }

    /// 规则 3（性能）：离开视口超过空闲时长后卸载 Player + 纹理；离屏的绘制调用
    /// 不会把它重新解析回来（再次可见才懒加载）。
    #[test]
    fn idle_tgs_views_are_unloaded_after_leaving_viewport() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let path = Path::new("assets/animations/AuthorizationStateWaitCode.tgs");
        let mut runtime = StickerRuntime::new();
        let at = |time: f32| {
            let mut input = egui::RawInput::default();
            input.predicted_dt = 0.05;
            input.time = Some(f64::from(time));
            input
        };
        let mut output = ctx.run_ui(at(0.0), |ui| {
            let _ = runtime.ensure_texture_gated(ui, path, 64.0, StickerLifecycle::Loop, true);
        });
        output.textures_delta.clear();
        assert_eq!(runtime.views.len(), 1, "可见时要载入");

        // 离开视口，时间推过空闲阈值（清扫按帧数节流，多跑几帧让它扫一次；
        // 每帧推进 0.1s，120 帧 = 12s > VIEW_IDLE_SECS）。
        for frame in 0..(VIEW_SWEEP_FRAMES + 2) {
            let time = 0.1 + frame as f32 * 0.1;
            let mut output = ctx.run_ui(at(time), |ui| {
                let _ = runtime.ensure_texture_gated(ui, path, 64.0, StickerLifecycle::Loop, false);
            });
            output.textures_delta.clear();
        }
        assert!(
            runtime.views.is_empty(),
            "离开视口超过空闲时长后必须卸载 Player + 纹理，实际还剩 {}",
            runtime.views.len()
        );
    }

    /// RIFF 块：4 字节 fourcc + u32 小端块长 + 内容 + 奇数补齐。
    fn riff_chunk(fourcc: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(body.len() + 9);
        out.extend_from_slice(fourcc);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        if body.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    /// 拼一个 RIFF/WEBP 容器。
    fn riff_webp(parts: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = parts.concat();
        let mut file = Vec::with_capacity(body.len() + 12);
        file.extend_from_slice(b"RIFF");
        file.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
        file.extend_from_slice(b"WEBP");
        file.extend_from_slice(&body);
        file
    }

    /// 最小动画 WebP 容器：VP8X（动画位）+ ANIM + 两个 ANMF 空壳。
    /// 只验「容器头 → 识别为动画」，不要求帧能解（真解码见下面的两帧用例）。
    fn minimal_animated_webp() -> Vec<u8> {
        riff_webp(&[
            // VP8X：flags=0x02（动画）+ 3 字节保留 + 画布 1x1。
            riff_chunk(b"VP8X", &[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            // ANIM：背景色 4 字节 + 循环次数 0（无限）。
            riff_chunk(b"ANIM", &[0, 0, 0, 0, 0, 0]),
            riff_chunk(b"ANMF", &[0u8; 16]),
            riff_chunk(b"ANMF", &[0u8; 16]),
        ])
    }

    /// 从静态 WebP 里抠出 VP8L 块（含 fourcc / 块长 / 补齐），拼动画帧要用。
    fn vp8l_block(webp: &[u8]) -> Vec<u8> {
        let mut offset = 12;
        while offset + 8 <= webp.len() {
            let size = u32::from_le_bytes([
                webp[offset + 4],
                webp[offset + 5],
                webp[offset + 6],
                webp[offset + 7],
            ]) as usize;
            if &webp[offset..offset + 4] == b"VP8L" {
                return webp[offset..offset + 8 + size + (size & 1)].to_vec();
            }
            offset += 8 + size + (size & 1);
        }
        panic!("静态 WebP 里没有 VP8L 块");
    }

    /// 2x2 无损帧拼出的两帧动画 WebP；loop_count 是 ANIM 里写的循环次数（0 = 无限）。
    /// 测试素材在运行时生成，不往仓库塞二进制。
    fn two_frame_animated_webp(loop_count: u16) -> Vec<u8> {
        let mut still = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut still)
            .encode(&[255u8; 4 * 2 * 2], 2, 2, image::ExtendedColorType::Rgba8)
            .expect("编码 2x2 无损 WebP");
        let frame = vp8l_block(&still);
        // ANMF 帧头 16 字节：x/y = 0、宽高 - 1 = 1、时长 100ms、flags 0。
        let mut anmf = vec![0u8; 16];
        anmf[6] = 1;
        anmf[9] = 1;
        anmf[12] = 100;
        anmf.extend_from_slice(&frame);
        riff_webp(&[
            // VP8X：动画位 + alpha，画布 2x2。
            riff_chunk(b"VP8X", &[0x12, 0, 0, 0, 1, 0, 0, 1, 0, 0]),
            // ANIM：背景色 + 循环次数（低字节在前）。
            riff_chunk(
                b"ANIM",
                &[0, 0, 0, 0, loop_count as u8, (loop_count >> 8) as u8],
            ),
            riff_chunk(b"ANMF", &anmf),
            riff_chunk(b"ANMF", &anmf),
        ])
    }

    /// 静态 WebP 仍按图片分类（MediaKind 不变，动画与否由渲染器分流）。
    #[test]
    fn animated_webp_is_detected_as_animation() {
        let bytes = minimal_animated_webp();
        let info = webp_animation_info(&bytes).expect("动画 WebP 必须被识别为动画");
        assert_eq!(info.frames, 2, "两个 ANMF 块 = 两帧");
        assert_eq!(info.loop_count, 0, "ANIM 的 loop count 0 表示无限循环");
        assert!(webp_header_is_animated(&bytes), "只读文件头也要能判定动画");
        assert_eq!(classify_media_bytes(&bytes), Some(MediaKind::Image));

        // 没有动画位的 VP8X 与 PNG 都不能被误判成动画。
        let mut static_like = minimal_animated_webp();
        static_like[20] = 0;
        assert!(
            webp_animation_info(&static_like).is_none(),
            "VP8X 没设动画位就不是动画"
        );
        assert!(!webp_header_is_animated(b"\x89PNG\r\n\x1a\n"));
    }

    /// 静态 WebP 保持原样：不进动画表，仍走静态纹理路径。
    #[test]
    fn static_webp_stays_on_static_path() {
        let path =
            std::env::temp_dir().join(format!("tdeeeg-sticker-static-{}.webp", std::process::id()));
        let mut still = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut still)
            .encode(&[255u8; 4 * 8 * 8], 8, 8, image::ExtendedColorType::Rgba8)
            .expect("编码静态 WebP");
        std::fs::write(&path, &still).expect("写静态 WebP");

        assert!(
            webp_animation_info(&still).is_none(),
            "静态 WebP 不能被当成动画"
        );
        assert!(!webp_file_is_animated(&path));
        assert_eq!(classify_media_path(&path), Some(MediaKind::Image));

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let renderer = MediaAssetRenderer::new();
        let mut painted = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(48.0, 48.0));
            painted = renderer.paint_path(ui, &path, rect);
        });
        output.textures_delta.clear();

        assert!(painted, "静态 WebP 必须能画出来");
        assert!(
            renderer.images.borrow().contains_key(&path),
            "静态 WebP 必须进静态纹理表"
        );
        assert!(
            renderer.webp_anims.borrow().is_empty(),
            "静态 WebP 不能进动画表"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// 真解码：两帧按文件里的 100ms 推进；loop=0 一轮播完回片头，loop=1 播完就停。
    #[test]
    fn animated_webp_plays_frames_and_honours_loop_count() {
        let ctx = egui::Context::default();
        let forever = two_frame_animated_webp(0);
        let mut anim = None;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            anim = WebpAnimation::open(
                ui.ctx(),
                Path::new("tdeeeg-anim-forever.webp"),
                &forever,
                WebpLoopPolicy::File,
            );
            let Some(anim) = anim.as_mut() else {
                return;
            };
            assert_eq!(anim.size, [2, 2]);
            assert_eq!(anim.frame_ms, 100, "帧时长必须来自文件里的 ANMF duration");
            assert!(anim.texture.is_some(), "第一帧要上传成纹理");
            assert_eq!(anim.bytes_estimate, 2 * 2 * 4 * 2);
            assert!(anim.next_image().is_some(), "第二帧");
            assert!(anim.next_image().is_some(), "loop=0 时一轮播完要回到片头");
        });
        output.textures_delta.clear();
        assert!(anim.is_some(), "两帧动画必须解得出来");

        let once = two_frame_animated_webp(1);
        let mut finished = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut anim = WebpAnimation::open(
                ui.ctx(),
                Path::new("tdeeeg-anim-once.webp"),
                &once,
                WebpLoopPolicy::File,
            )
            .expect("两帧动画必须解得出来");
            assert!(anim.next_image().is_some(), "第二帧");
            finished = anim.next_image().is_none();
        });
        output.textures_delta.clear();
        assert!(finished, "loop=1 播完一轮必须停住，不能无限循环");
    }

    /// 渲染器真的走动画路径：首帧出纹理、进入动画表、并驱动动画帧。
    #[test]
    fn animated_webp_paints_through_animation_path() {
        let path =
            std::env::temp_dir().join(format!("tdeeeg-sticker-anim-{}.webp", std::process::id()));
        std::fs::write(&path, two_frame_animated_webp(0)).expect("写动画 WebP");

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let renderer = MediaAssetRenderer::new();
        let mut painted = false;
        let mut drives_frames = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(48.0, 48.0));
            painted = renderer.paint_path(ui, &path, rect);
            drives_frames = wants_animation_frames(ui.ctx());
        });
        output.textures_delta.clear();

        assert!(painted, "动画 WebP 第一帧必须画出来");
        assert!(drives_frames, "动画在播时要驱动动画帧（和 TGS 同一条通路）");
        assert!(
            renderer.webp_anims.borrow().contains_key(&path),
            "动画 WebP 必须进动画表"
        );
        assert!(
            renderer.images.borrow().is_empty(),
            "动画 WebP 不能进静态纹理表"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// 离屏不动时钟：滚出可视区的动画不推进、不要帧（和 TGS 的可见性门控一致）。
    #[test]
    fn offscreen_animated_webp_does_not_advance() {
        let path = std::env::temp_dir().join(format!(
            "tdeeeg-sticker-anim-offscreen-{}.webp",
            std::process::id()
        ));
        std::fs::write(&path, two_frame_animated_webp(0)).expect("写动画 WebP");

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let renderer = MediaAssetRenderer::new();
        let visible_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(48.0, 48.0));
        let offscreen =
            egui::Rect::from_min_size(egui::pos2(0.0, 100_000.0), egui::vec2(48.0, 48.0));
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert!(renderer.paint_path(ui, &path, visible_rect));
        });
        output.textures_delta.clear();
        let loaded_at = renderer.webp_anims.borrow()[&path].advanced_frame;

        // 第二帧已经过了 100ms（到期），但格子离屏：不许推进、不许要帧。
        let mut input = egui::RawInput::default();
        input.predicted_dt = 0.1;
        let mut output = ctx.run_ui(input, |ui| {
            assert!(renderer.paint_path(ui, &path, offscreen));
            assert!(!wants_animation_frames(ui.ctx()), "离屏动画不能驱动动画帧");
        });
        output.textures_delta.clear();
        assert_eq!(
            renderer.webp_anims.borrow()[&path].advanced_frame,
            loaded_at,
            "离屏时时钟不能推进"
        );
        let _ = std::fs::remove_file(&path);
    }
}

thread_local! {
    /// 对话框插图用的内置 TGS 运行时（assets/animations/*.tgs；文件缺失时返回 false 由调用方画图标兜底）。
    static ASSET_RUNTIME: std::cell::RefCell<Option<StickerRuntime>> = const { std::cell::RefCell::new(None) };
}

/// 画一张内置 TGS 插图（相对于工作目录的 assets 路径）。
///
/// 文件存在就用文件（调试），否则用编进二进制的同路径资源（发布包）；两者都没有
/// 缺失或解析失败时也保留插图尺寸，使用统一闪烁骨架兜底。
pub fn asset(ui: &mut Ui, path: &str, logical_px: f32) -> bool {
    with_asset_runtime(ui, path, logical_px, StickerLifecycle::Loop)
}

/// 只播放一遍的插图（登录流程使用；播完停在最后一帧，永不再播）。
pub fn asset_once(ui: &mut Ui, path: &str, logical_px: f32) -> bool {
    with_asset_runtime(ui, path, logical_px, StickerLifecycle::Once)
}

/// 进入视口播一遍的 TGS（消息里的 TGS 贴纸）：播完停末帧，滚出视口再进入重播。
///
/// 对话框插图 / 设置页装饰图仍用 [asset]（循环），登录页插图用 [asset_once]。
pub fn asset_enter_once(ui: &mut Ui, path: &str, logical_px: f32) -> bool {
    with_asset_runtime(ui, path, logical_px, StickerLifecycle::OncePerEnter)
}

fn with_asset_runtime(
    ui: &mut Ui,
    path: &str,
    logical_px: f32,
    lifecycle: StickerLifecycle,
) -> bool {
    let p = Path::new(path);
    if !p.is_file() && embedded_art(p).is_none() {
        placeholder(ui, logical_px);
        return true;
    }
    ASSET_RUNTIME.with(|cell| {
        let mut rt = cell.borrow_mut();
        if rt.is_none() {
            *rt = Some(StickerRuntime::new());
        }
        if let Some(rt) = rt.as_mut() {
            match lifecycle {
                StickerLifecycle::Loop => rt.ui(ui, p, logical_px),
                StickerLifecycle::Once => rt.ui_once(ui, p, logical_px),
                StickerLifecycle::OncePerEnter => rt.ui_enter_once(ui, p, logical_px),
                StickerLifecycle::Static => {
                    rt.ui_lifecycle(ui, p, logical_px, StickerLifecycle::Static)
                }
            }
        }
    });
    true
}

/// 全局暂停贴纸动画（资料页钱包大卡展开时用）：背景整片压在 50% 遮罩下，
/// 动画看不清，每帧渲染 + 上传贴纸纹理却会白烧 CPU，拖拽时帧预算本来就紧。
static ANIMATIONS_PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_animations_paused(paused: bool) {
    ANIMATIONS_PAUSED.store(paused, std::sync::atomic::Ordering::Relaxed);
}

fn animations_paused() -> bool {
    ANIMATIONS_PAUSED.load(std::sync::atomic::Ordering::Relaxed)
}
